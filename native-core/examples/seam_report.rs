//! Compares where pairs are joined with where they were before joins were
//! searched for, on songs whose sung notes are written down.
//!
//! ```text
//! cargo run --release --example seam_report -- <beat.onnx> <vocals.onnx> <folder>
//! ```
//!
//! The folder holds one folder a song, with `audio.*` and an UltraStar `*.txt`
//! (github.com/UltraStar-Deluxe/songs). `SEAM_LYRICS=1` also tells the planner
//! when the lines are sung, as the player does for a song with timed lyrics.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use native_core::decode::{SourceKind, SymphoniaDecoder};
use native_core::mixer::TransitionPlan;

struct Song {
    name: String,
    path: String,
    seconds: f64,
    /// Every sung note.
    notes: Vec<(f64, f64)>,
    lines: Vec<(f64, f64)>,
}

fn decode(path: &str, start: f64, length: f64, mono: bool) -> Option<(Vec<f32>, u32, f64)> {
    let mut decoder = SymphoniaDecoder::open(&SourceKind::parse(path), &HashMap::new()).ok()?;
    if start > 0.0 { decoder.seek_seconds(start).ok()?; }
    let (at, rate) = (decoder.position_seconds(), decoder.sample_rate());
    let want = (length * rate as f64) as usize * 2;
    let mut samples = Vec::with_capacity(want);
    while samples.len() < want {
        let chunk = decoder.read_stereo(4096).ok()?;
        if chunk.is_empty() { break }
        samples.extend_from_slice(&chunk);
    }
    if mono { samples = samples.chunks_exact(2).map(|p| (p[0] + p[1]) * 0.5).collect() }
    Some((samples, rate, at))
}

fn song(folder: &Path) -> Option<Song> {
    let files: Vec<PathBuf> = std::fs::read_dir(folder).ok()?.flatten().map(|f| f.path()).collect();
    let audio = files.iter().find(|p| p.file_name().is_some_and(|n| n == "audio.mp3"))
        .or_else(|| files.iter().find(|p| p.file_name().is_some_and(|n| n == "audio.ogg")))?;
    let text = files.iter().filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .filter_map(|p| std::fs::read(p).ok()).map(|b| String::from_utf8_lossy(&b).into_owned())
        .find(|t| t.contains("#GAP"))?;
    let field = |name: &str| text.lines().find_map(|l| l.trim_start_matches('\u{feff}').strip_prefix(name))
        .and_then(|v| v.trim().replace(',', ".").parse::<f64>().ok());
    let (gap, beat) = (field("#GAP:").unwrap_or(0.0) / 1000.0, 15.0 / field("#BPM:")?);
    let (mut notes, mut lines, mut open) = (Vec::new(), Vec::new(), None::<(f64, f64)>);
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some(":" | "*" | "F" | "R" | "G") => {
                let (Some(at), Some(long)) = (words.next().and_then(|w| w.parse::<f64>().ok()), words.next().and_then(|w| w.parse::<f64>().ok())) else { continue };
                let note = (gap + at * beat, gap + (at + long) * beat);
                notes.push(note);
                open = Some(open.map_or(note, |o| (o.0, note.1)));
            }
            Some("-" | "E") => lines.extend(open.take()),
            _ => {}
        }
    }
    let path = audio.to_string_lossy().into_owned();
    let seconds = SymphoniaDecoder::open(&SourceKind::parse(&path), &HashMap::new()).ok()?.duration_seconds()?;
    (notes.len() > 30 && seconds > 100.0).then(|| Song { name: folder.file_name().unwrap().to_string_lossy().into_owned(), path, seconds, notes, lines })
}

/// What a listener hears of a join, from the written notes.
struct Heard { both: f64, cut: bool, into: bool, lost_sung: f64, left: f64, skipped: f64 }

fn heard(a: &Song, b: &Song, plan: &TransitionPlan) -> Heard {
    let end = if plan.transition_end_seconds > 0.0 { plan.transition_end_seconds } else { a.seconds };
    let start = (end - plan.fade_seconds).max(0.0);
    let on = |lines: &[(f64, f64)], t: f64| lines.iter().any(|l| l.0 <= t && t <= l.1);
    let steps = 200;
    let both = (0..steps).filter(|s| {
        let t = plan.fade_seconds * *s as f64 / steps as f64;
        on(&a.notes, start + t) && on(&b.notes, plan.cue_seconds + t * plan.playback_rate)
    }).count() as f64 / steps as f64;
    let inside = |lines: &[(f64, f64)], t: f64| lines.iter().any(|l| l.0 + 0.3 < t && t < l.1 - 0.3);
    let sung = |lines: &[(f64, f64)], from: f64, until: f64| lines.iter().map(|l| (l.1.min(until) - l.0.max(from)).max(0.0)).sum::<f64>();
    Heard {
        both, cut: inside(&a.lines, end - 0.15 * plan.fade_seconds), into: inside(&b.lines, plan.cue_seconds + 0.25 * plan.fade_seconds),
        lost_sung: sung(&a.notes, end, a.seconds) + sung(&b.notes, 0.0, plan.cue_seconds), left: a.seconds - end, skipped: plan.cue_seconds,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    println!("models: {:?}", native_core::configure_analyzer(args[0].clone(), args[1].clone()));
    let mut folders: Vec<PathBuf> = std::fs::read_dir(&args[2]).unwrap().flatten().map(|f| f.path()).collect();
    folders.sort();
    let songs: Vec<Song> = folders.iter().filter_map(|f| song(f)).collect();
    // Neighbours in the list are often one artist's: pair across it.
    let step = songs.len() / 3 + 1;
    let pairs: Vec<(usize, usize)> = (0..songs.len()).map(|i| (i, (i + step) % songs.len())).filter(|(a, b)| a != b).collect();
    if std::env::var("SEAM_LYRICS").is_ok() {
        for song in &songs { native_core::analyzer::seed_sung_lines(&song.path, song.lines.iter().flat_map(|l| [l.0, l.1]).collect()) }
    }
    let next = Mutex::new(pairs.iter());
    let done = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(2, |n| n.get()).min(6) {
            scope.spawn(|| loop {
                let Some(&(a, b)) = next.lock().unwrap().next() else { break };
                let (a, b) = (&songs[a], &songs[b]);
                if std::env::var("SEAM_LYRICS").is_ok() {
                    for song in [a, b] { native_core::analyzer::seed_sung_lines(&song.path, song.lines.iter().flat_map(|l| [l.0, l.1]).collect()) }
                }
                let plan = |until: f64| native_core::analyzer::plan_pair_with_phrase_bars(
                    &a.path, &b.path, "", "", false, 0.0, a.seconds, b.seconds, false, "BALANCED", false, 0, true,
                    move || until, decode, |_| 0.0,
                );
                let (before, after) = (plan(f64::INFINITY), plan(0.0));
                done.lock().unwrap().push((a.name.clone(), b.name.clone(), heard(a, b, &before), heard(a, b, &after), before, after));
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by(|x, y| x.0.cmp(&y.0));
    let short = |s: &str| s.chars().take(26).collect::<String>();
    for (a, b, was, is, old, new) in &done {
        let side = |h: &Heard, p: &TransitionPlan| format!(
            "-{:>4.1}s +{:>4.1}s fade {:>4.1} both {:>3.0}%{}{} lost {:>4.1}", h.left, h.skipped, p.fade_seconds, h.both * 100.0,
            if h.cut { " CUT" } else { "    " }, if h.into { " INTO" } else { "     " }, h.lost_sung);
        println!("{:<26} > {:<26} | {} | {}{}", short(a), short(b), side(was, old), side(is, new), if (old.transition_end_seconds - new.transition_end_seconds).abs() + (old.cue_seconds - new.cue_seconds).abs() > 0.5 { " *" } else { "" });
    }
    let n = done.len() as f64;
    for (label, pick) in [("before", 0), ("after", 1)] {
        let all = || done.iter().map(|d| if pick == 0 { &d.2 } else { &d.3 });
        println!("{label}: voices together {:.1}% of the blend, lines cut {}, entered mid-line {}, sung seconds lost {:.1}, left {:.1}s, skipped {:.1}s, of {n} pairs",
            all().map(|h| h.both).sum::<f64>() / n * 100.0, all().filter(|h| h.cut).count(), all().filter(|h| h.into).count(),
            all().map(|h| h.lost_sung).sum::<f64>() / n, all().map(|h| h.left).sum::<f64>() / n, all().map(|h| h.skipped).sum::<f64>() / n);
    }
}
