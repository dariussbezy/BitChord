use super::super::seam::{compare, Seam};
use super::*;

fn better_seam(out: &Analysis, inc: &Analysis, plan: &TransitionPlan, not_before: f64) -> Option<Seam> {
    compare(out, inc, plan, not_before)?.better(true)
}

/// A record at 120 BPM made of sections: seconds, level, and whether somebody
/// sings, in lines of six seconds with two between them.
fn record(sections: &[(f64, f64, bool)]) -> Analysis {
    let duration: f64 = sections.iter().map(|s| s.0).sum();
    let mut a = analysis(0.0, duration, (0..(duration / 2.0) as usize).map(|i| i as f64 * 2.0).collect());
    a.beat_confidence = 0.9;
    a.content_end = duration;
    a.voice_from_lyric = true;
    let mut from = 0.0;
    for &(long, level, sung) in sections {
        a.section_boundaries.push(from);
        for step in 0..(long * 4.0) as usize {
            let into = step as f64 / 4.0;
            a.energy_curve.push(audio_analysis::EnergyPoint { time: from + into, energy: level });
            a.low_energy_curve.push(audio_analysis::EnergyPoint { time: from + into, energy: level });
            a.vocal_activity_mask.push(if sung && into % 8.0 < 6.0 { 0.9 } else { 0.1 });
        }
        from += long;
    }
    a
}

fn at_the_edges(out: &Analysis, cue: f64, fade: f64) -> TransitionPlan {
    TransitionPlan { transition_end_seconds: out.duration, fade_seconds: fade, cue_seconds: cue, ..TransitionPlan::default() }
}

/// Forty seconds of the same bars after the last chorus, and a record that is
/// quiet for as long before its first line.
#[test]
fn a_long_ending_and_a_long_beginning_are_left_out() {
    let out = record(&[(16.0, 0.4, false), (64.0, 0.7, true), (64.0, 1.0, true), (48.0, 0.35, false)]);
    let inc = record(&[(40.0, 0.2, false), (64.0, 1.0, true), (64.0, 0.8, true), (32.0, 1.0, true)]);
    let seam = better_seam(&out, &inc, &at_the_edges(&out, 0.0, 8.0), 0.0).expect("a better join");
    assert!((140.0..=162.0).contains(&seam.end), "{seam:?}");
    assert!((20.0..=40.0).contains(&seam.entry), "{seam:?}");
    // What the incoming begins with comes in as the outgoing leaves.
    let arrival = seam.entry + seam.fade();
    assert!((36.0..=44.0).contains(&arrival), "{seam:?}");
}

/// A short unsung ending into a short unsung beginning is what a join is for.
#[test]
fn a_pair_that_fits_at_its_edges_stays_there() {
    let out = record(&[(16.0, 0.6, false), (64.0, 0.8, true), (64.0, 1.0, true), (64.0, 1.0, true), (16.0, 0.6, false)]);
    let inc = record(&[(16.0, 0.6, false), (64.0, 1.0, true), (64.0, 0.8, true), (64.0, 1.0, true)]);
    // Moved by a phrase at most: neither loses any of its singing.
    if let Some(seam) = better_seam(&out, &inc, &at_the_edges(&out, 0.0, 16.0), 0.0) {
        assert!(seam.end >= 206.0 && seam.entry <= 10.0, "{seam:?}");
    }
}

#[test]
fn a_line_is_neither_cut_nor_come_upon() {
    let out = record(&[(16.0, 0.4, false), (120.0, 1.0, true), (56.0, 0.3, false)]);
    let inc = record(&[(8.0, 0.2, false), (40.0, 0.3, true), (120.0, 1.0, true), (32.0, 0.6, false)]);
    if let Some(seam) = better_seam(&out, &inc, &at_the_edges(&out, 0.0, 8.0), 0.0) {
        for (a, t) in [(&out, seam.end), (&inc, seam.entry)] {
            let line = |t: f64| a.vocal_activity_mask[((t * 4.0) as usize).min(a.vocal_activity_mask.len() - 1)] > 0.5;
            assert!(!(line(t - 0.6) && line(t + 0.6)), "{seam:?}");
        }
    }
}

/// What the listener has already heard is not somewhere to leave from, and at
/// least half a record is always heard.
#[test]
fn a_record_is_not_left_before_where_it_has_got_to() {
    let out = record(&[(16.0, 0.4, false), (64.0, 0.9, true), (30.0, 1.0, true), (90.0, 0.3, false)]);
    let inc = record(&[(40.0, 0.2, false), (64.0, 1.0, true), (64.0, 0.8, true), (32.0, 1.0, true)]);
    let plan = at_the_edges(&out, 0.0, 8.0);
    let free = better_seam(&out, &inc, &plan, 0.0).expect("a better join");
    assert!(free.end >= 100.0, "{free:?}");
    if let Some(late) = better_seam(&out, &inc, &plan, 150.0) { assert!(late.start >= 150.0, "{late:?}") }
}

/// The whole plan keeps the join it was given, whatever style it is made in.
#[test]
fn the_plan_is_made_at_the_join() {
    let mut out = record(&[(16.0, 0.4, false), (64.0, 0.7, true), (64.0, 1.0, true), (48.0, 0.35, false)]);
    for bpm in [120.0, 97.0] {
        let mut inc = record(&[(40.0, 0.2, false), (64.0, 1.0, true), (64.0, 0.8, true), (32.0, 1.0, true)]);
        inc.bpm = bpm;
        out.leave_over = Some((136.0, 144.0));
        inc.enter_at = Some(32.0);
        let plan = plan_from(&out, &inc, 8.0, false);
        assert!((plan.transition_end_seconds - 144.0).abs() < 0.01, "{plan:?}");
        assert!((plan.cue_seconds - 32.0).abs() < 0.01, "{plan:?}");
        assert!((plan.fade_seconds - 8.0).abs() < 0.01, "{plan:?}");
    }
}
