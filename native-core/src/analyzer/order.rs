//! An order for a playlist in which each song mixes into the next.
//!
//! Two songs mix well when their beats are nearly the same speed and their
//! keys sit side by side on the Camelot wheel. The mixer may only ever slow a
//! song down, and only slightly, so the next song being a touch faster costs
//! nothing while a slower one has to be blended without matched beats.

/// The tempo a song is slowed by without anyone hearing it.
const FREE_SLOWING: f64 = 0.02;
/// How many passes of improvement a list gets at most.
const PASSES: usize = 12;

/// One song's figures. Either may be unknown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Song {
    pub(crate) bpm: f64,
    /// Camelot number 1…12 and whether it is the minor ring.
    pub(crate) key: Option<(u8, bool)>,
}

/// Reads "8A" into its number and ring.
pub(crate) fn parse_camelot(code: &str) -> Option<(u8, bool)> {
    let (number, ring) = code.split_at_checked(code.len().checked_sub(1)?)?;
    let number: u8 = number.parse().ok().filter(|n| (1..=12).contains(n))?;
    match ring {
        "A" => Some((number, true)),
        "B" => Some((number, false)),
        _ => None,
    }
}

fn tempo_cost(from: f64, to: f64) -> f64 {
    // 70 and 140 beats a minute are the same pulse.
    let mut ratio = to / from;
    while ratio > std::f64::consts::SQRT_2 {
        ratio /= 2.0;
    }
    while ratio < std::f64::consts::FRAC_1_SQRT_2 {
        ratio *= 2.0;
    }
    let halved = if (to / from - ratio).abs() > 0.2 { 0.15 } else { 0.0 };
    let change = ratio - 1.0;
    let gap = if change >= 0.0 {
        change * 0.25 + (change - FREE_SLOWING).max(0.0)
    } else {
        -change * 1.25
    };
    halved + (gap * 10.0).min(2.0)
}

fn key_cost(from: Option<(u8, bool)>, to: Option<(u8, bool)>) -> f64 {
    let (Some((a, a_minor)), Some((b, b_minor))) = (from, to) else {
        return 0.45;
    };
    let around = (a as i32 - b as i32).rem_euclid(12);
    let steps = around.min(12 - around) as f64;
    match (steps as i32, a_minor == b_minor) {
        (0, true) => 0.0,
        (0, false) | (1, true) => 0.1,
        (2, true) => 0.4,
        _ => (0.5 + steps * 0.08).min(1.0),
    }
}

/// What going from one song straight into the next costs; 0 is a perfect mix.
pub(crate) fn cost(from: &Song, to: &Song) -> f64 {
    tempo_cost(from.bpm, to.bpm) + key_cost(from.key, to.key)
}

/// The indices of `songs` in an order that mixes well. With `keep_first`, song
/// 0 stays where it is (it is playing); otherwise the calmest one opens. Songs
/// with no known tempo follow at the end, in the order they came.
pub(crate) fn order(songs: &[Song], keep_first: bool) -> Vec<u32> {
    let known = |i: &usize| songs[*i].bpm.is_finite() && songs[*i].bpm > 0.0;
    let mut rest: Vec<usize> = (0..songs.len()).filter(known).collect();
    let unknown = (0..songs.len()).filter(|i| !known(i) && !(keep_first && *i == 0));
    let mut path: Vec<usize> = Vec::with_capacity(songs.len());
    if keep_first && !songs.is_empty() {
        path.push(0);
        rest.retain(|i| *i != 0);
    }
    if !path.iter().any(known) {
        if let Some(slowest) = rest.iter().copied().min_by(|a, b| songs[*a].bpm.total_cmp(&songs[*b].bpm)) {
            path.push(slowest);
            rest.retain(|i| *i != slowest);
        }
    }
    while !rest.is_empty() {
        let last = songs[*path.last().unwrap_or(&rest[0])];
        let (at, _) = rest
            .iter()
            .enumerate()
            .map(|(at, i)| (at, cost(&last, &songs[*i])))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((0, 0.0));
        path.push(rest.remove(at));
    }
    let fixed = path.len().min(if keep_first && songs.first().is_some_and(|s| !(s.bpm > 0.0)) { 2 } else { 1 });
    improve(songs, &mut path, fixed);
    path.extend(unknown);
    path.into_iter().map(|i| i as u32).collect()
}

/// Taking the nearest song each time strands the odd ones out at the end;
/// this moves each run of up to three songs to where it fits best.
fn improve(songs: &[Song], path: &mut Vec<usize>, fixed: usize) {
    let step = |a: Option<&usize>, b: Option<&usize>| match (a, b) {
        (Some(a), Some(b)) => cost(&songs[*a], &songs[*b]),
        _ => 0.0,
    };
    for _ in 0..PASSES {
        let mut moved = false;
        for length in 1..=3usize {
            let mut from = fixed;
            while from + length <= path.len() {
                let (before, after) = (path.get(from.wrapping_sub(1)), path.get(from + length));
                let (head, tail) = (&path[from], &path[from + length - 1]);
                let saved = step(before, Some(head)) + step(Some(tail), after) - step(before, after);
                let mut best: Option<(usize, f64)> = None;
                for to in fixed..=path.len() {
                    if to >= from && to <= from + length {
                        continue;
                    }
                    let (left, right) = (path.get(to.wrapping_sub(1)), path.get(to));
                    let added = step(left, Some(head)) + step(Some(tail), right) - step(left, right);
                    if added < saved - 1e-9 && best.is_none_or(|(_, b)| added < b) {
                        best = Some((to, added));
                    }
                }
                if let Some((to, _)) = best {
                    let run: Vec<usize> = path.drain(from..from + length).collect();
                    let at = if to > from { to - length } else { to };
                    path.splice(at..at, run);
                    moved = true;
                }
                from += 1;
            }
        }
        if !moved {
            break;
        }
    }
}

/// Seconds of a song listened to for its tempo and key.
pub(crate) const STUDY_SECONDS: f64 = 75.0;

/// Tempo and key of one stretch of a song, from the signal alone.
pub(crate) fn study(samples: &[f32], rate: u32) -> Song {
    let heard = super::audio_analysis::analyze_audio(samples, rate as f64, 0.0);
    let trusted = heard.key_confidence >= 0.1;
    Song {
        bpm: if heard.bpm.is_finite() { heard.bpm.max(0.0) } else { 0.0 },
        key: trusted.then(|| super::camelot_code(&heard.key).and_then(|code| parse_camelot(&code))).flatten(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(bpm: f64, key: &str) -> Song {
        Song { bpm, key: parse_camelot(key) }
    }

    fn total(songs: &[Song], order: &[u32]) -> f64 {
        order.windows(2).map(|p| cost(&songs[p[0] as usize], &songs[p[1] as usize])).sum()
    }

    #[test]
    fn camelot_codes_read_back() {
        assert_eq!(parse_camelot("8A"), Some((8, true)));
        assert_eq!(parse_camelot("12B"), Some((12, false)));
        for bad in ["", "A", "13A", "0B", "8C", "8é"] {
            assert_eq!(parse_camelot(bad), None, "{bad}");
        }
    }

    #[test]
    fn neighbours_cost_less_than_strangers() {
        let from = song(120.0, "8A");
        assert_eq!(cost(&from, &from), 0.0);
        assert!(cost(&from, &song(121.0, "9A")) < cost(&from, &song(121.0, "2B")));
        assert!(cost(&from, &song(121.0, "8A")) < cost(&from, &song(135.0, "8A")));
        assert!(cost(&song(120.0, "1A"), &song(120.0, "12A")) < 0.2, "the wheel is round");
        // The next song may be slowed, never hurried.
        assert!(cost(&from, &song(122.0, "8A")) < cost(&from, &song(118.0, "8A")));
        // Half time is the same pulse, though not quite the same feel.
        assert!(cost(&from, &song(60.0, "8A")) < cost(&from, &song(90.0, "8A")));
    }

    #[test]
    fn a_shuffled_list_comes_out_as_a_set() {
        let songs = [
            song(128.0, "9A"), song(90.0, "4B"), song(126.0, "8A"), song(92.0, "5B"),
            song(127.0, "8B"), song(0.0, ""), song(91.0, "4A"), song(129.0, "10A"),
        ];
        let made = order(&songs, false);
        assert_eq!(made[0], 1, "the calmest opens: {made:?}");
        assert_eq!(*made.last().unwrap(), 5, "no tempo, no place: {made:?}");
        let mut all = made.clone();
        all.sort();
        assert_eq!(all, (0..8).collect::<Vec<u32>>());
        let known = &made[..7];
        assert!(total(&songs, known) < 0.6 * total(&songs, &[0, 1, 2, 3, 4, 6, 7]), "{made:?}");
        let slow: Vec<_> = known[..3].iter().map(|i| songs[*i as usize].bpm < 100.0).collect();
        assert_eq!(slow, [true; 3], "{made:?}");
    }

    #[test]
    fn the_playing_song_stays_first() {
        let songs = [song(128.0, "9A"), song(90.0, "4B"), song(129.0, "9A")];
        assert_eq!(order(&songs, true), [0, 2, 1]);
        let unknown = [song(0.0, ""), song(130.0, "4B"), song(90.0, "9A")];
        assert_eq!(order(&unknown, true), [0, 2, 1]);
    }

    #[test]
    fn small_and_empty_lists_are_left_whole() {
        assert!(order(&[], true).is_empty());
        assert!(order(&[], false).is_empty());
        assert_eq!(order(&[song(0.0, "")], true), [0]);
        assert_eq!(order(&[song(0.0, ""), song(0.0, "")], false), [0, 1]);
    }

    #[test]
    fn a_large_playlist_is_quick() {
        let songs: Vec<Song> = (0..1_000u32)
            .map(|i| Song {
                bpm: 80.0 + (i * 7_919 % 700) as f64 / 10.0,
                key: Some(((i * 31 % 12) as u8 + 1, i % 3 == 0)),
            })
            .collect();
        let started = std::time::Instant::now();
        let made = order(&songs, false);
        assert_eq!(made.len(), 1_000);
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }

    #[test]
    fn a_steady_beat_is_measured() {
        let rate = 22_050u32;
        let samples: Vec<f32> = (0..rate as usize * 40)
            .map(|i| {
                let t = i as f64 / rate as f64;
                let beat = t % 0.5; // 120 a minute
                let kick = (-beat * 30.0).exp() * (2.0 * std::f64::consts::PI * 60.0 * t).sin();
                let chord: f64 = [220.0, 261.63, 329.63].iter()
                    .map(|f| (2.0 * std::f64::consts::PI * f * t).sin()).sum();
                (0.6 * kick + 0.08 * chord) as f32
            })
            .collect();
        let heard = study(&samples, rate);
        assert!((heard.bpm - 120.0).abs() < 1.5, "{heard:?}");
    }
}
