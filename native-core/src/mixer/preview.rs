//! A transition heard before its time: the two decks, the plan and the
//! mixer's own render loop, run into a file instead of the sound card.
//!
//! Nothing here re-implements a blend. The states and commands are the ones
//! playback uses, so what the preview says is what the queue will do.

use super::commands::handle_command;
use super::render::render_available;
use super::state::Phase;
use super::types::{Command, EngineEvents, TrackInfo, TrackSource};
use super::{idle_state, MixStateCell, NerdSnapshot};
use crate::sound::LoudnessMode;
use std::io::{Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const RATE: u32 = 44_100;
/// The longest preview written, whatever the plan asks for.
const LONGEST_SECONDS: f64 = 120.0;

/// What a finished preview holds, in seconds of the file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Preview {
    pub(crate) seconds: f64,
    pub(crate) blend_start: f64,
    pub(crate) blend_end: f64,
}

#[derive(Default)]
struct Listener {
    error: Mutex<Option<String>>,
}

impl EngineEvents for Listener {
    fn state_changed(&self, _: crate::PlaybackState) {}
    fn track_ended(&self, _: crate::TrackEndReason, _: String) {}
    fn error(&self, message: String) {
        self.error.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert(message);
    }
    fn handoff(&self, _: TrackInfo) {}
    fn duration_changed(&self, _: f64) {}
}

/// Writes the transition from `outgoing` into `incoming` (which carries the
/// plan) to `dest` as a stereo WAV: `lead` seconds before the blend, the
/// blend, and `tail` seconds after it.
pub(crate) fn render(
    outgoing: TrackSource,
    incoming: TrackSource,
    crossfade_seconds: f64,
    loudness: LoudnessMode,
    lead: f64,
    tail: f64,
    dest: &str,
) -> Result<Preview, String> {
    let listener = Arc::new(Listener::default());
    let buffered = Arc::new(AtomicU64::new(0));
    let flush = Arc::new(AtomicBool::new(false));
    let mut state = idle_state(
        RATE,
        buffered.clone(),
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicU64::new(0)),
        listener.clone(),
        flush.clone(),
        Arc::new(AtomicBool::new(false)),
        Arc::new(Mutex::new(NerdSnapshot::default())),
        Arc::new(MixStateCell::new()),
    );
    let (mut producer, mut consumer) = rtrb::RingBuffer::<f32>::new(RATE as usize);
    // Small steps, so the moment the blend starts is known to a few hundredths.
    state.queue_target_ms = 20;
    let failure = |fallback: &str| {
        let heard = listener.error.lock().unwrap_or_else(|p| p.into_inner()).take();
        heard.unwrap_or_else(|| fallback.to_string())
    };

    handle_command(&mut state, Command::SetLoudnessMode(loudness), &mut producer);
    handle_command(&mut state, Command::SetCrossfadeWindow(crossfade_seconds), &mut producer);
    let declared = outgoing.duration_seconds;
    let (out_source, in_source) = (outgoing.source.clone(), incoming.source.clone());
    let (reply, loaded) = crossbeam_channel::bounded(1);
    handle_command(
        &mut state,
        Command::Load { request: TrackSource { start_seconds: 0.0, ..outgoing }, reply },
        &mut producer,
    );
    loaded.try_recv().map_err(|_| "the first song did not open".to_string())??;
    let duration = state.current.as_ref().and_then(|v| v.known_duration).unwrap_or(declared);
    if !(duration > 2.0) {
        return Err("the first song's length is unknown".into());
    }
    let geometry = super::mixview::pair_geometry(
        &incoming.plan, duration, &out_source, &in_source, crossfade_seconds,
    );
    let from = (geometry.out_start - lead.max(0.0)).max(0.0);
    handle_command(&mut state, Command::QueueNext { request: incoming }, &mut producer);
    handle_command(&mut state, Command::Seek { seconds: from }, &mut producer);
    handle_command(&mut state, Command::Play, &mut producer);
    flush.store(false, Ordering::Release);

    let limit = (LONGEST_SECONDS * RATE as f64) as u64;
    let seconds = |frames: u64| frames as f64 / RATE as f64;
    let mut wav = Wav::create(dest)?;
    let mut blend: (Option<f64>, Option<f64>) = (None, None);
    let mut quiet = 0;
    let outcome = loop {
        render_available(&mut state, &mut producer);
        let before = wav.frames;
        while let Ok(sample) = consumer.pop() {
            wav.push(sample);
        }
        buffered.store(0, Ordering::Relaxed);
        if let Err(error) = wav.flush() {
            break Err(error);
        }
        let now = seconds(wav.frames);
        let fading = state.transition.as_ref().is_some_and(|t| t.phase == Phase::Fading);
        if fading && blend.0.is_none() {
            blend.0 = Some(seconds(before));
        }
        // Gapless pairs never fade: the join is where the second song took over.
        let joined = state.transition.is_none()
            && state.current.as_ref().is_some_and(|v| v.info.source == in_source);
        if blend.1.is_none() && !fading && (blend.0.is_some() || joined) {
            blend.1 = Some(now);
        }
        if blend.1.is_some_and(|end| now >= end + tail.max(0.0)) || wav.frames >= limit {
            break Ok(());
        }
        quiet = if wav.frames == before { quiet + 1 } else { 0 };
        if quiet > 50 || !state.playing {
            // A short second song may end inside the tail; that is a preview too.
            break if blend.1.is_some() { Ok(()) } else { Err(failure("the mix could not be rendered")) };
        }
    };
    let outcome = outcome.and_then(|()| match blend {
        (start, Some(end)) => Ok((start.unwrap_or(end), end)),
        _ => Err(failure("the mix never started")),
    });
    match outcome.and_then(|marks| wav.finish().map(|frames| (marks, frames))) {
        Ok(((blend_start, blend_end), frames)) => {
            Ok(Preview { seconds: seconds(frames), blend_start, blend_end })
        }
        Err(error) => {
            let _ = std::fs::remove_file(dest);
            Err(error)
        }
    }
}

/// A 16-bit stereo WAV written as it is rendered.
struct Wav {
    out: std::io::BufWriter<std::fs::File>,
    bytes: Vec<u8>,
    frames: u64,
    samples: u64,
}

impl Wav {
    fn create(dest: &str) -> Result<Self, String> {
        let file = std::fs::File::create(dest).map_err(|e| e.to_string())?;
        let mut out = std::io::BufWriter::with_capacity(256 * 1024, file);
        out.write_all(&[0u8; 44]).map_err(|e| e.to_string())?;
        Ok(Self { out, bytes: Vec::with_capacity(16 * 1024), frames: 0, samples: 0 })
    }

    fn push(&mut self, sample: f32) {
        let value = (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
        self.bytes.extend_from_slice(&value.to_le_bytes());
        self.samples += 1;
        self.frames = self.samples / 2;
    }

    fn flush(&mut self) -> Result<(), String> {
        let written = self.out.write_all(&self.bytes).map_err(|e| e.to_string());
        self.bytes.clear();
        written
    }

    fn finish(mut self) -> Result<u64, String> {
        let data = u32::try_from(self.samples * 2).map_err(|_| "preview too large")?;
        let mut header = Vec::with_capacity(44);
        header.extend_from_slice(b"RIFF");
        header.extend_from_slice(&(36 + data).to_le_bytes());
        header.extend_from_slice(b"WAVEfmt ");
        header.extend_from_slice(&16u32.to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes()); // PCM
        header.extend_from_slice(&2u16.to_le_bytes()); // stereo
        header.extend_from_slice(&RATE.to_le_bytes());
        header.extend_from_slice(&(RATE * 4).to_le_bytes());
        header.extend_from_slice(&4u16.to_le_bytes());
        header.extend_from_slice(&16u16.to_le_bytes());
        header.extend_from_slice(b"data");
        header.extend_from_slice(&data.to_le_bytes());
        self.out.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        self.out.write_all(&header).map_err(|e| e.to_string())?;
        self.out.flush().map_err(|e| e.to_string())?;
        Ok(self.frames)
    }
}
