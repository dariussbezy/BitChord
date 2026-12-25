//! Entering a record past a long intro, and never playing one faster than it is.

use super::*;

/// A four-minute record at 120 BPM with a bar line every two seconds, sung
/// from `voice` on, at the energy given.
fn sung_from(voice: f64, energy: impl Fn(f64) -> f64) -> Analysis {
    let mut track = analysis(0.0, 240.0, (0..118).map(|bar| bar as f64 * 2.0).collect());
    track.beat_confidence = 0.9;
    track.content_end = 238.0;
    track.key = "C major".into();
    track.key_confidence = 0.9;
    with_energy(&mut track, 240.0, energy);
    for (index, point) in track.energy_curve.iter().enumerate() {
        if point.time >= voice {
            track.vocal_activity_mask[index] = 0.9;
        }
    }
    track
}

#[test]
fn a_long_intro_is_entered_eight_bars_before_the_voice() {
    let entry = incoming_entry(&sung_from(32.0, |_| 0.8));
    assert!((entry - 16.0).abs() < 1e-6, "entry {entry}");
}

#[test]
fn a_voice_just_ahead_of_its_bar_belongs_to_that_bar() {
    let entry = incoming_entry(&sung_from(31.4, |_| 0.8));
    assert!((entry - 16.0).abs() < 1e-6, "entry {entry}");
}

#[test]
fn a_short_intro_or_an_early_voice_plays_from_the_top() {
    for voice in [0.0, 1.0, 8.0, 16.0] {
        let entry = incoming_entry(&sung_from(voice, |_| 0.8));
        assert_eq!(entry, 0.0, "voice at {voice}");
    }
}

/// Whatever the intro is like, nothing sung is ever skipped, and what is
/// skipped stays inside what the mixer will open the track at.
#[test]
fn no_intro_skips_a_sung_line_or_reaches_too_deep() {
    for tenths in 0..900 {
        let voice = tenths as f64 / 10.0;
        let track = sung_from(voice, |t| if t < 12.0 { 0.2 } else { 0.8 });
        let entry = incoming_entry(&track);
        assert!(entry == 0.0 || entry <= voice - MIN_LEAD_IN_SECONDS, "{entry} for {voice}");
        assert!(entry <= MAX_INTRO_SKIP_SECONDS, "{entry} for {voice}");
        assert!(entry <= crate::mixer::max_mix_in_depth(track.duration));
        assert!((entry / 2.0).fract().abs() < 1e-9, "{entry} is off the bar");
    }
}

/// A quiet opening leads into the beat, not only into the voice.
#[test]
fn a_quiet_intro_is_entered_before_the_beat_arrives() {
    let track = sung_from(60.0, |t| if t < 24.0 { 0.3 } else { 0.9 });
    let entry = incoming_entry(&track);
    assert!((entry - 8.0).abs() < 1e-6, "entry {entry}");
}

/// Near-silent bars are no way in: the lead moves closer to the arrival.
#[test]
fn a_nearly_silent_opening_is_passed_over() {
    let track = sung_from(60.0, |t| match t {
        t if t < 14.0 => 0.02,
        t if t < 24.0 => 0.4,
        _ => 0.9,
    });
    let entry = incoming_entry(&track);
    assert!((entry - 16.0).abs() < 1e-6, "entry {entry}");
}

#[test]
fn without_a_vocal_mask_the_record_plays_from_the_top() {
    let mut track = sung_from(32.0, |_| 0.8);
    track.vocal_activity_mask.clear();
    assert_eq!(incoming_entry(&track), 0.0);
}

#[test]
fn a_finished_plan_keeps_the_later_entry_and_the_mixer_accepts_it() {
    let out = sung_from(10.0, |_| 0.8);
    let inc = sung_from(32.0, |_| 0.8);
    let mut plan = phrase_switch(&out, &inc).unwrap_or_else(|| plan_from(&out, &inc, 8.0, true));
    respect_music_edges(&out, &inc, &mut plan);
    bound_cue(&inc, &mut plan);
    assert!(plan.cue_seconds >= 16.0 - 1e-6, "cue {}", plan.cue_seconds);
    assert!(plan.cue_seconds <= 32.0, "cue {}", plan.cue_seconds);
    assert!(plan.cue_seconds <= crate::mixer::max_mix_in_depth(inc.duration));
}

/// The incoming is slowed a little or left alone, whatever the tempos.
#[test]
fn no_pair_of_tempos_plays_a_song_faster() {
    let out = sung_from(10.0, |_| 0.8);
    for tenths in 600..1900 {
        let bpm = tenths as f64 / 10.0;
        let mut inc = sung_from(32.0, |_| 0.8);
        inc.bpm = bpm;
        inc.beat_interval = 60.0 / bpm;
        inc.downbeats = (0..50).map(|bar| bar as f64 * 240.0 / bpm).collect();
        for effects in [false, true] {
            let plan =
                phrase_switch(&out, &inc).unwrap_or_else(|| plan_from(&out, &inc, 8.0, effects));
            assert!(
                plan.playback_rate <= 1.0 && plan.playback_rate >= 1.0 - MAX_BEATMATCH_STRETCH,
                "{bpm} BPM plays at {}",
                plan.playback_rate
            );
            if let Some(clock) = plan.loopmix_clock() {
                let rate = clock.plan.out.bpm / clock.plan.target_bpm();
                assert!(
                    rate <= 1.0 + NEGLIGIBLE_STRETCH && rate >= 1.0 - MAX_LOOPMIX_STRETCH - 1e-3,
                    "{bpm} BPM loops at {rate}"
                );
            }
        }
    }
}

/// A pair that could only meet by speeding the incoming up is kept short.
#[test]
fn a_slower_record_is_filtered_in_rather_than_sped_up() {
    let out = sung_from(10.0, |_| 0.8);
    let mut inc = sung_from(32.0, |_| 0.8);
    inc.bpm = 117.0;
    inc.beat_interval = 60.0 / 117.0;
    let plan = phrase_switch(&out, &inc).unwrap_or_else(|| plan_from(&out, &inc, 8.0, false));
    assert_eq!(plan.style, TransitionStyle::DjFilter);
    assert_eq!(plan.playback_rate, 1.0);
    assert!(plan.filter_sweep > 0.0);
    assert!(plan.fade_seconds <= AUTO_TRANSITION_MAX_SECONDS + 1e-6);
}
