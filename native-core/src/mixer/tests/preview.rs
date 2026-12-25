//! The preview file: the blend the queue would play, in its place.

use super::*;
use crate::mixer::preview::{render, Preview};

/// Level of `freq` in one window of the left channel (Goertzel).
fn level(samples: &[f32], from: f64, freq: f64) -> f64 {
    let rate = 44_100.0;
    let start = (from * rate) as usize * 2;
    let window: Vec<f64> = samples[start..].iter().step_by(2).take(8_820).map(|s| *s as f64).collect();
    let w = 2.0 * std::f64::consts::PI * freq / rate;
    let (mut a, mut b) = (0.0, 0.0);
    for (i, s) in window.iter().enumerate() {
        a += s * (w * i as f64).cos();
        b += s * (w * i as f64).sin();
    }
    2.0 * (a * a + b * b).sqrt() / window.len() as f64
}

fn read(path: &std::path::Path) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[0..4], b"RIFF");
    let data = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
    assert_eq!(data + 44, bytes.len(), "the header names another length");
    bytes[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32_768.0).collect()
}

fn preview(tag: &str, plan: TransitionPlan) -> (Preview, Vec<f32>) {
    let dir = std::env::temp_dir().join(format!("bitchord-preview-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b, dest) = (dir.join("a.wav"), dir.join("b.wav"), dir.join("mix.wav"));
    level_wav(&a, 30.0, 440.0, 0.3);
    level_wav(&b, 30.0, 660.0, 0.3);
    let incoming = TrackSource { plan, ..transition_source(&b) };
    let made = render(
        transition_source(&a), incoming, 0.0, crate::sound::LoudnessMode::Off, 5.0, 4.0, dest.to_str().unwrap(),
    )
    .unwrap();
    let samples = read(&dest);
    let _ = std::fs::remove_dir_all(&dir);
    (made, samples)
}

#[test]
fn a_preview_plays_the_lead_the_blend_and_the_tail() {
    let (made, samples) = preview("fade", TransitionPlan {
        fade_seconds: 6.0,
        transition_end_seconds: 26.0,
        cue_seconds: 2.0,
        outgoing_duration_seconds: 30.0,
        ..TransitionPlan::default()
    });
    assert!((made.blend_start - 5.0).abs() < 0.3, "{made:?}");
    assert!((made.blend_end - 11.0).abs() < 0.4, "{made:?}");
    assert!((made.seconds - 15.0).abs() < 0.5, "{made:?}");
    assert!((samples.len() as f64 / 2.0 / 44_100.0 - made.seconds).abs() < 0.01);
    // Alone, together, alone.
    assert!(level(&samples, 2.0, 440.0) > 0.2 && level(&samples, 2.0, 660.0) < 0.01);
    assert!(level(&samples, 8.0, 440.0) > 0.08 && level(&samples, 8.0, 660.0) > 0.08);
    assert!(level(&samples, 13.0, 440.0) < 0.01 && level(&samples, 13.0, 660.0) > 0.2);
}

#[test]
fn a_gapless_pair_previews_its_join() {
    let (made, samples) = preview("gapless", TransitionPlan {
        style: TransitionStyle::Gapless,
        outgoing_duration_seconds: 30.0,
        ..TransitionPlan::default()
    });
    assert!((made.blend_end - made.blend_start) < 0.7, "{made:?}");
    assert!(level(&samples, 1.0, 440.0) > 0.2);
    assert!(level(&samples, made.seconds - 1.0, 660.0) > 0.2);
}

#[test]
fn a_missing_song_fails_and_leaves_no_file() {
    let dest = std::env::temp_dir().join(format!("bitchord-preview-none-{}.wav", std::process::id()));
    let missing = transition_source(std::path::Path::new("/nowhere/a.wav"));
    assert!(render(missing.clone(), missing, 0.0, crate::sound::LoudnessMode::Off, 5.0, 4.0, dest.to_str().unwrap()).is_err());
    assert!(!dest.exists());
}
