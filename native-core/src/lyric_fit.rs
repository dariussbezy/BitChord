//! Fits known lyrics to a song, letter by letter.
//!
//! The host runs an acoustic model that says, for every 20 ms of the song, how
//! much it sounds like each letter. Nothing here recognises words: the words
//! are given, and the one question is where along the song their letters fall.
//! That is why it works in any language the model knows letters for, over
//! music, and on singing no speech recogniser can transcribe.
//!
//! The fit is the best single path through the whole song that says every
//! letter in order, with silence allowed anywhere. It runs twice:
//!
//! 1. Freely. This finds how far the lyric's own line times are from this
//!    recording: providers time one edition, and the one playing often starts
//!    half a second earlier or later.
//! 2. Guided, each line kept near its own time after that correction, so a
//!    repeated chorus cannot be taken for the next one. Line times that do not
//!    belong to this recording are recognised by how badly they fit, and the
//!    free path stands. Where part of the song runs by another amount (a cut
//!    or an added break), or one line's time is simply wrong, the lines
//!    concerned are given the time the free path heard them at, and the guided
//!    path is taken again. It is kept only when those lines are then clearly
//!    better heard.
//!
//! Part of a song sings only some of the lyric. There the path may begin before
//! any line and end after any later one, and takes in just the lines that are
//! sung in it: one left out costs the letters heard in its place, and one put in
//! that is not there costs its own.

/// How much less likely silence is made. The model was trained on speech and
/// calls most singing over a band silence; it still ranks the letters well.
const SILENCE_PENALTY: f32 = 4.0;
/// How far from its line's own time a word may be sung.
const SLACK_MS: i64 = 1_200;
/// A line with nothing timed after it.
const LAST_LINE_MS: i64 = 15_000;
/// Line starts this close to one shared offset agree with it.
const AGREE_MS: i64 = 250;
/// The largest difference between two editions that is looked for.
const MAX_OFFSET_MS: i64 = 12_000;
/// The share of lines that must agree before line times are followed.
const MIN_SUPPORT: f32 = 0.2;
/// With this many lines agreeing on one offset the lyric is this song's.
const CLEAR_SUPPORT: f32 = 0.5;
/// How much worse, per letter, the guided path may fit and still be believed.
const GUIDE_COST: f32 = 0.45;
/// Past this many steps the free path costs more memory than a phone should
/// give it: about 60 MB.
const MAX_CELLS: usize = 240_000_000;
const OUTSIDE: f32 = -60.0;
const NEVER: f32 = -1e9;
/// A word is over this long after its last letter when nothing follows it.
const TAIL_MS: i64 = 260;
/// A pause at least this long separates a word from the next.
const PAUSE_MS: i64 = 700;
/// How many lines around one say how far off its part of the song is.
const NEIGHBOURS: usize = 9;
/// The furthest one line by itself is moved from where its neighbours put it.
const STRAY_MS: i64 = 6_000;
/// A line heard at least this well, per letter, was sung where it was heard.
const PLAIN: f32 = -2.5;
/// Lines given another time must be better heard by this much, per letter.
const BETTER: f32 = 1.0;
/// Below this, per letter, a word was not heard where it was put.
const FAINT: f32 = -5.0;
/// How long a letter lasts when the song does not say.
const LETTER_MS: f64 = 90.0;
/// A break nobody sings in is worth showing from this length.
const REST_MS: i64 = 5_000;
/// A last note rings on past its letter.
const RING_MS: i64 = 800;

/// The model's output for one song. Column 0 is silence, column 1 the gap
/// between words, the rest the letters the lyric uses.
pub struct Emissions {
    pub values: Vec<f32>,
    pub columns: usize,
    pub frame_ms: f64,
}

pub struct Lyric {
    /// Column of each letter, words one after another.
    pub letters: Vec<u32>,
    /// The word each letter belongs to.
    pub letter_words: Vec<u32>,
    /// The line each word belongs to.
    pub word_lines: Vec<u32>,
    /// When each line starts by its provider, or a negative number.
    pub line_starts_ms: Vec<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WordTime {
    pub start_ms: i64,
    pub end_ms: i64,
    /// Log likelihood of the word's letters where they were placed; zero is
    /// certain. NaN for a word with no letter the model knows.
    pub confidence: f32,
}

/// Which ends of the lyric may lie outside the audio.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Open {
    pub start: bool,
    pub end: bool,
}

pub struct Fit {
    /// A line outside the audio has words that start before zero.
    pub words: Vec<WordTime>,
    /// How much later this recording runs than the provider's line times.
    pub offset_ms: i64,
    /// The share of line times that agree on that offset.
    pub support: f32,
    /// Whether the line times were followed.
    pub guided: bool,
    /// Log likelihood per letter of the path taken.
    pub score: f32,
    /// How much better the words are heard than the same lyric with every line
    /// spelled backwards. Near zero, they are not the words being sung. None
    /// when the line times already show that they are, or nobody sings.
    pub gain: Option<f32>,
    /// `offset_ms` for each line, which differs where the recording was cut.
    pub line_offsets_ms: Vec<i64>,
    /// The breaks between lines in which nobody is heard, from and until.
    pub rests: Vec<(i64, i64)>,
}

#[derive(Clone, Copy)]
struct Step {
    /// None for the gap after a word.
    word: Option<u32>,
    line: u32,
    column: u32,
}

pub fn fit(emissions: &Emissions, lyric: &Lyric) -> Option<Fit> { fit_part(emissions, lyric, Open::default()) }

pub fn fit_part(emissions: &Emissions, lyric: &Lyric, open: Open) -> Option<Fit> {
    let columns = emissions.columns;
    if columns < 3 || lyric.letters.is_empty() || emissions.values.len() < columns { return None }
    if lyric.letters.len() != lyric.letter_words.len() { return None }
    let frames = emissions.values.len() / columns;
    let scores = normalised(&emissions.values, columns, frames);

    let mut steps: Vec<Step> = Vec::with_capacity(lyric.letters.len() * 5 / 4);
    for (index, (&column, &word)) in lyric.letters.iter().zip(&lyric.letter_words).enumerate() {
        let line = *lyric.word_lines.get(word as usize)?;
        if column as usize >= columns || line as usize >= lyric.line_starts_ms.len() { return None }
        steps.push(Step { word: Some(word), line, column });
        if lyric.letter_words.get(index + 1) != Some(&word) {
            steps.push(Step { word: None, line, column: 1 });
        }
    }
    // Every letter needs a frame of its own.
    if frames < lyric.letters.len() && !open.end { return None }

    let frame_ms = emissions.frame_ms;
    let free = (frames.saturating_mul(2 * steps.len() + 1) <= MAX_CELLS)
        .then(|| best_path(&scores, columns, frames, &steps, None, open))
        .flatten();
    // Part of a song in which nobody sings is best told by silence alone.
    if open.end {
        let silence: f32 = scores.chunks_exact(columns).map(|row| row[0]).sum();
        if free.as_ref().is_some_and(|path| path.score <= silence) { return None }
    }
    let (offset_ms, support) = free.as_ref()
        .map_or((0, 0.0), |path| shared_offset(path, &steps, lyric, frame_ms));

    let timed = lyric.line_starts_ms.iter().filter(|&&t| t >= 0).count();
    let mut line_offsets_ms = vec![offset_ms; lyric.line_starts_ms.len()];
    let mut chosen: Option<(Path, bool)> = None;
    if timed * 2 > lyric.line_starts_ms.len() && (free.is_none() || support >= MIN_SUPPORT) {
        let guide = |offsets: &[i64]| {
            let windows = windows(&lyric.line_starts_ms, offsets, frame_ms, frames);
            best_path(&scores, columns, frames, &steps, Some(&windows), open)
        };
        let mut guided = guide(&line_offsets_ms);
        if let Some(free) = &free {
            let moved = line_offsets(free, &steps, lyric, frame_ms, offset_ms);
            let changed = steps.iter()
                .zip(&free.spans)
                .filter(|(s, span)| s.word.is_some() && span.is_some() && moved[s.line as usize] != offset_ms)
                .count() as f32;
            if changed > 0.0 {
                if let Some(path) = guide(&moved) {
                    if guided.as_ref().map_or(true, |g| path.score - g.score >= BETTER * changed) {
                        line_offsets_ms = moved;
                        guided = Some(path);
                    }
                }
            }
        }
        if let Some(path) = guided {
            let believed = free.as_ref()
                .map_or(true, |f| (f.score - path.score) / placed(f, &steps) <= GUIDE_COST);
            if believed { chosen = Some((path, true)) }
        }
    }
    let gain = match (&chosen, &free) {
        (Some(_), _) if support >= CLEAR_SUPPORT => None,
        // Hardly any singing to compare with, as in a karaoke version.
        (_, Some(path)) if (letters_heard(&scores, columns) * 4) as f32 >= placed(path, &steps) => {
            let backwards = backwards(&steps);
            best_path(&scores, columns, frames, &backwards, None, open)
                .map(|other| heard(path, &steps) - heard(&other, &backwards))
        }
        _ => None,
    };
    let (path, guided) = match chosen { Some(found) => found, None => (free?, false) };
    let words = word_times(&path, &steps, lyric.word_lines.len(), &lyric.word_lines, frame_ms);
    let rests = rests(&words, &lyric.word_lines, &scores, columns, frame_ms);
    Some(Fit {
        words,
        line_offsets_ms,
        rests,
        offset_ms,
        support,
        guided,
        score: path.score / placed(&path, &steps),
        gain,
    })
}

/// How many letters the path says.
fn placed(path: &Path, steps: &[Step]) -> f32 {
    steps.iter().zip(&path.spans).filter(|(s, span)| s.word.is_some() && span.is_some()).count().max(1) as f32
}

/// How many letters stand out by themselves, whatever the lyric says.
fn letters_heard(scores: &[f32], columns: usize) -> usize {
    let mut before = 0;
    scores.chunks_exact(columns).filter(|row| {
        let top = (0..columns).max_by(|&a, &b| row[a].total_cmp(&row[b])).unwrap_or(0);
        let new = top != std::mem::replace(&mut before, top);
        new && top >= 2
    }).count()
}

/// The same letters with each line spelled from its end: as many sounds, as
/// common and as close together, and nothing anyone sings.
fn backwards(steps: &[Step]) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::with_capacity(steps.len());
    for line in steps.chunk_by(|a, b| a.line == b.line) {
        // The gap that ends a line stays at its end.
        let (last, rest) = match line.split_last() {
            Some((gap, rest)) if gap.word.is_none() => (Some(*gap), rest),
            _ => (None, line),
        };
        out.extend(rest.iter().rev().copied());
        out.extend(last);
    }
    out
}

/// How well the letters of a path were heard, every word counting the same.
fn heard(path: &Path, steps: &[Step]) -> f32 {
    let (mut total, mut words) = (0.0, 0);
    for word in steps.iter().zip(&path.spans).filter(|(s, _)| s.word.is_some()).collect::<Vec<_>>()
        .chunk_by(|a, b| a.0.word == b.0.word)
    {
        let values: Vec<f32> = word.iter().filter_map(|(_, span)| span.map(|s| s.2)).collect();
        if values.is_empty() { continue }
        total += values.iter().sum::<f32>() / values.len() as f32;
        words += 1;
    }
    total / words.max(1) as f32
}

/// Log probabilities over the columns given, silence held down.
fn normalised(values: &[f32], columns: usize, frames: usize) -> Vec<f32> {
    let mut out = values[..frames * columns].to_vec();
    for row in out.chunks_exact_mut(columns) {
        row[0] -= SILENCE_PENALTY;
        let top = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let total: f32 = row.iter().map(|v| (v - top).exp()).sum();
        let whole = top + total.ln();
        for value in row.iter_mut() { *value -= whole }
    }
    out
}

struct Path {
    /// First frame, last frame and summed score of every step, `None` for a
    /// step passed over (only word gaps can be).
    spans: Vec<Option<(u32, u32, f32)>>,
    score: f32,
}

/// Best path through the steps with silence between any two, as states
/// `silence, step, silence, step, …, silence`. `windows` holds each line's
/// first and one-past-last frame. With `open` ends the path may begin in the
/// silence before any line, or end after any, and the others have no spans.
///
/// With windows only the states that can be reached at a frame are worked on,
/// which turns a whole song into a narrow band.
fn best_path(
    scores: &[f32], columns: usize, frames: usize, steps: &[Step], windows: Option<&[(usize, usize)]>, open: Open,
) -> Option<Path> {
    let states = 2 * steps.len() + 1;
    let mut before = vec![NEVER; states];
    let mut now = vec![NEVER; states];
    // Two bits a state: stay, from the one before, from the letter before,
    // or over a word gap.
    let stride = states.div_ceil(4);
    let mut back = vec![0u8; stride * frames];

    // The steps whose line is open at a frame.
    let mut low = 0usize;
    let mut high = 0usize;
    let mut previous = (0usize, 0usize);
    for frame in 0..frames {
        if let Some(windows) = windows {
            // Lines open and close in order; the lowest open one and the
            // highest are enough.
            while low < steps.len() && windows[steps[low].line as usize].1 <= frame { low += 1 }
            while high < steps.len() && windows[steps[high].line as usize].0 <= frame { high += 1 }
        } else {
            low = 0;
            high = steps.len();
        }
        // The silences either side of the open steps stay reachable.
        let from = 2 * low.min(high);
        let to = 2 * high;
        let row = &scores[frame * columns..(frame + 1) * columns];
        if frame == 0 {
            for step in 0..steps.len() {
                let first = step == 0 || steps[step].line != steps[step - 1].line;
                if !first || step > 0 && (!open.start || 2 * step < from || 2 * step > to) { continue }
                now[2 * step] = row[0];
                if 2 * step < to { now[2 * step + 1] = row[steps[step].column as usize] }
            }
            std::mem::swap(&mut before, &mut now);
            now[..].fill(NEVER);
            previous = (0, to.max(1).min(states - 1));
            continue;
        }
        let trace = &mut back[stride * frame..stride * (frame + 1)];
        for state in from..=to {
            let mut best = before[state];
            let mut kind = 0u8;
            if state >= 1 && before[state - 1] > best { best = before[state - 1]; kind = 1 }
            let emission = if state % 2 == 1 {
                let at = state / 2;
                if state >= 3 {
                    // Straight from the letter before, unless it is the same
                    // letter twice: then a silence must part them.
                    if steps[at].column != steps[at - 1].column && before[state - 2] > best {
                        best = before[state - 2];
                        kind = 2;
                    }
                    // Words sung without a gap between them.
                    if state >= 5 && steps[at - 1].word.is_none() && before[state - 4] > best {
                        best = before[state - 4];
                        kind = 3;
                    }
                }
                row[steps[at].column as usize]
            } else {
                row[0]
            };
            let outside = state % 2 == 1 && windows.is_some_and(|w| {
                let (a, b) = w[steps[state / 2].line as usize];
                frame < a || frame >= b
            });
            now[state] = if best <= NEVER / 2.0 { NEVER } else { best + if outside { OUTSIDE } else { emission } };
            trace[state / 4] |= kind << (2 * (state % 4));
        }
        // What this frame did not touch is out of reach from here on.
        for state in previous.0..=previous.1 { before[state] = NEVER }
        std::mem::swap(&mut before, &mut now);
        previous = (from, to.min(states - 1));
    }

    let mut state = if before[states - 1] > before[states - 2] { states - 1 } else { states - 2 };
    if open.end {
        for step in 1..steps.len() {
            if steps[step].line == steps[step - 1].line { continue }
            // The line's last letter, the gap after it, and the silence after that.
            for end in [2 * step - 1, 2 * step] {
                if before[end] > before[state] { state = end }
            }
        }
    }
    let score = before[state];
    if score <= NEVER / 2.0 { return None }
    let mut spans = vec![None; steps.len()];
    for frame in (0..frames).rev() {
        if state % 2 == 1 {
            let at = state / 2;
            let value = scores[frame * columns + steps[at].column as usize];
            // The best frame of a held letter says how well it was heard.
            let span = spans[at].get_or_insert((frame as u32, frame as u32, value));
            span.0 = frame as u32;
            span.2 = span.2.max(value);
        }
        if frame == 0 { break }
        let kind = (back[stride * frame + state / 4] >> (2 * (state % 4))) & 3;
        state -= [0, 1, 2, 4][kind as usize];
    }
    // A path through nothing but silence says no line at all.
    spans.iter().any(Option::is_some).then_some(Path { spans, score })
}

/// How far from its given time each line was heard; None for one with no time
/// or too far off to be the same edition.
fn differences(path: &Path, steps: &[Step], lyric: &Lyric, frame_ms: f64) -> Vec<Option<i64>> {
    let mut seen = vec![false; lyric.line_starts_ms.len()];
    let mut out = vec![None; lyric.line_starts_ms.len()];
    for (step, span) in steps.iter().zip(&path.spans) {
        let line = step.line as usize;
        if seen[line] || step.word.is_none() { continue }
        seen[line] = true;
        let given = lyric.line_starts_ms[line];
        if given < 0 { continue }
        out[line] = span.map(|span| (span.0 as f64 * frame_ms) as i64 - given)
            .filter(|difference| difference.abs() <= MAX_OFFSET_MS);
    }
    out
}

/// The difference most line starts share, and how many share it.
fn shared_offset(path: &Path, steps: &[Step], lyric: &Lyric, frame_ms: f64) -> (i64, f32) {
    let mut sung = vec![false; lyric.line_starts_ms.len()];
    for (step, span) in steps.iter().zip(&path.spans) { sung[step.line as usize] |= step.word.is_some() && span.is_some() }
    let lines = sung.iter().zip(&lyric.line_starts_ms).filter(|(sung, &t)| **sung && t >= 0).count();
    let differences: Vec<i64> = differences(path, steps, lyric, frame_ms).into_iter().flatten().collect();
    if differences.is_empty() { return (0, 0.0) }
    let (middle, held) = densest(differences);
    (middle, held as f32 / lines as f32)
}

/// How far off each line's part of the song is: by what its neighbours agree
/// on when that is not what the whole song does, or by what the line itself was
/// plainly heard at when its own time is the one that is wrong.
fn line_offsets(path: &Path, steps: &[Step], lyric: &Lyric, frame_ms: f64, offset: i64) -> Vec<i64> {
    let differences = differences(path, steps, lyric, frame_ms);
    let known: Vec<(usize, i64)> = differences.iter().enumerate().filter_map(|(line, d)| Some((line, (*d)?))).collect();
    let mut out: Vec<i64> = (0..differences.len()).map(|line| {
        if known.len() < NEIGHBOURS { return offset }
        let at = known.partition_point(|&(l, _)| l < line);
        let from = at.saturating_sub(NEIGHBOURS / 2).min(known.len() - NEIGHBOURS);
        let around: Vec<i64> = known[from..from + NEIGHBOURS].iter().map(|k| k.1).collect();
        let (middle, held) = densest(around);
        if held * 10 >= NEIGHBOURS * 7 && (middle - offset).abs() > AGREE_MS { middle } else { offset }
    }).collect();
    let mut heard = vec![(0.0f32, 0u32); differences.len()];
    for (step, span) in steps.iter().zip(&path.spans) {
        if let (Some(_), Some(span)) = (step.word, span) {
            let line = &mut heard[step.line as usize];
            line.0 += span.2;
            line.1 += 1;
        }
    }
    for (line, difference) in differences.iter().enumerate() {
        let Some(difference) = *difference else { continue };
        let by = (difference - out[line]).abs();
        // Short of the slack a line is free to be sung where it is anyway.
        if (SLACK_MS * 3 / 4..=STRAY_MS).contains(&by) && heard[line].1 >= 6
            && heard[line].0 / heard[line].1 as f32 >= PLAIN
        {
            out[line] = difference;
        }
    }
    out
}

/// The middle of the densest stretch of differences, and how many it holds.
fn densest(mut differences: Vec<i64>) -> (i64, usize) {
    differences.sort_unstable();
    // The densest stretch of differences, then its middle.
    let (mut best, mut start) = ((0, 0), 0);
    for end in 0..differences.len() {
        while differences[end] - differences[start] > 2 * AGREE_MS { start += 1 }
        // Ties go to the smaller correction.
        let count = end + 1 - start;
        let held = best.1 - best.0;
        if count > held || (count == held && differences[(start + end) / 2].abs() < differences[(best.0 + best.1) / 2].abs()) {
            best = (start, end + 1);
        }
    }
    (differences[(best.0 + best.1 - 1) / 2], best.1 - best.0)
}

/// Where each line may be sung, in frames, never going backwards.
fn windows(given: &[i64], offsets: &[i64], frame_ms: f64, frames: usize) -> Vec<(usize, usize)> {
    // In this recording's time; a line may have started before it does.
    let starts: Vec<Option<i64>> = given.iter().zip(offsets)
        .map(|(&start, offset)| (start >= 0).then_some(start + offset))
        .collect();
    let count = starts.len();
    let to_frame = |ms: i64| ((ms.max(0) as f64 / frame_ms) as usize).min(frames);
    let mut out = vec![(0, frames); count];
    let mut opened = 0;
    for line in 0..count {
        if let Some(start) = starts[line] { opened = opened.max(to_frame(start - SLACK_MS)) }
        out[line].0 = opened;
    }
    let mut closes = frames;
    for line in (0..count).rev() {
        let next = starts[line + 1..].iter().copied().find_map(|t| t);
        if let Some(start) = starts[line] {
            // Two lines may share a start (a second voice); each still needs room.
            let end = next.map_or(start + LAST_LINE_MS, |next| next.max(start));
            closes = closes.min(to_frame(end + SLACK_MS));
        } else if let Some(next) = next {
            closes = closes.min(to_frame(next + SLACK_MS));
        }
        out[line].1 = closes;
    }
    // The last line may run to the end of the song.
    if let Some(last) = out.last_mut() { last.1 = frames }
    out
}

fn word_times(path: &Path, steps: &[Step], count: usize, lines: &[u32], frame_ms: f64) -> Vec<WordTime> {
    let ms = |frame: u32| (frame as f64 * frame_ms) as i64;
    let mut spans: Vec<Option<(u32, u32, f32, u32)>> = vec![None; count];
    for (step, span) in steps.iter().zip(&path.spans) {
        let (Some(word), Some(span)) = (step.word, span) else { continue };
        let held = spans[word as usize].get_or_insert((span.0, span.1, 0.0, 0));
        held.1 = span.1;
        held.2 += span.2;
        held.3 += 1;
    }
    let mut out: Vec<WordTime> = spans.iter().map(|span| match span {
        Some((from, to, sum, letters)) => WordTime {
            start_ms: ms(*from), end_ms: ms(*to + 1), confidence: sum / (*letters).max(1) as f32,
        },
        None => WordTime { start_ms: -1, end_ms: -1, confidence: f32::NAN },
    }).collect();
    let sizes: Vec<u32> = spans.iter().map(|span| span.map_or(0, |s| s.3)).collect();
    settle_faint(&mut out, &sizes, lines);

    // The model marks a letter where it begins, so a held note's end is not in
    // it. A word lasts until the next one unless a pause comes between.
    let mut next: Option<(i64, u32)> = None;
    for index in (0..count).rev() {
        if out[index].start_ms < 0 { continue }
        let spoken = out[index].end_ms;
        let end = match next {
            Some((start, line)) if line == lines[index] && start - spoken <= PAUSE_MS => start,
            Some((start, _)) => (spoken + TAIL_MS).min(start),
            None => spoken + TAIL_MS,
        };
        out[index].end_ms = end.max(out[index].start_ms + 40);
        next = Some((out[index].start_ms, lines[index]));
    }
    // A word with no letters the model knows (a number, a symbol) takes what
    // its neighbours on the line leave.
    let mut index = 0;
    while index < count {
        if out[index].start_ms >= 0 { index += 1; continue }
        let first = index;
        while index < count && out[index].start_ms < 0 && lines[index] == lines[first] { index += 1 }
        let before = first.checked_sub(1).filter(|&w| lines[w] == lines[first]).map(|w| out[w]);
        let after = out.get(index).filter(|w| w.start_ms >= 0 && lines[index] == lines[first]).copied();
        let room = (index - first) as i64;
        let (from, until) = match (before, after) {
            (Some(b), Some(a)) => {
                // It shares the word before it, whose end ran up to the next.
                let from = b.start_ms + (a.start_ms - b.start_ms) / (room + 1);
                out[first - 1].end_ms = out[first - 1].end_ms.min(from.max(b.start_ms + 40));
                (from, a.start_ms)
            }
            (Some(b), None) => (b.end_ms, b.end_ms + 300 * room),
            (None, Some(a)) => ((a.start_ms - 300 * room).max(0), a.start_ms),
            (None, None) => continue,
        };
        for (step, word) in (first..index).enumerate() {
            out[word].start_ms = from + (until - from) * step as i64 / room;
            out[word].end_ms = (from + (until - from) * (step as i64 + 1) / room).max(out[word].start_ms + 1);
        }
    }
    out
}

/// Moves words that were not heard to where the words around them leave them.
///
/// A word drowned by the band still has to be put somewhere, and the best place
/// for letters nobody can hear is as good as any: often seconds late, with the
/// line standing still until then, or bunched up against the next word. The
/// words either side that were heard say better where it belongs.
fn settle_faint(words: &mut [WordTime], sizes: &[u32], lines: &[u32]) {
    let faint: Vec<bool> = {
        let mut out = vec![false; words.len()];
        let mut from = 0;
        for line in lines.chunk_by(|a, b| a == b) {
            let range = from..from + line.len();
            from = range.end;
            let mut heard: Vec<f32> = words[range.clone()].iter().map(|w| w.confidence).filter(|c| !c.is_nan()).collect();
            if heard.is_empty() { continue }
            heard.sort_by(f32::total_cmp);
            // Beside the rest of its line: a whole line sung under a wall of
            // guitars scores low and is still where it was heard.
            let limit = FAINT.min(heard[heard.len() / 2] - 3.0);
            for word in range { out[word] = words[word].start_ms >= 0 && words[word].confidence < limit }
        }
        out
    };
    let mut paces: Vec<f64> = (1..words.len())
        .filter(|&w| lines[w] == lines[w - 1] && sizes[w - 1] > 0 && sizes[w] > 0 && !faint[w] && !faint[w - 1])
        .map(|w| (words[w].start_ms - words[w - 1].start_ms) as f64 / sizes[w - 1] as f64)
        .collect();
    paces.sort_by(f64::total_cmp);
    let pace = paces.get(paces.len() / 2).copied().unwrap_or(LETTER_MS).clamp(40.0, 250.0);

    let mut index = 0;
    while index < words.len() {
        if !faint[index] { index += 1; continue }
        let first = index;
        while index < words.len() && faint[index] && lines[index] == lines[first] { index += 1 }
        let heard = |w: usize| lines[w] == lines[first] && words[w].start_ms >= 0 && !faint[w];
        let before = first.checked_sub(1).filter(|&w| heard(w));
        let after = Some(index).filter(|&w| w < words.len() && heard(w));
        let letters: u32 = sizes[first..index].iter().sum();
        let own = letters as f64 * pace;
        let (mut at, each) = match (before, after) {
            (Some(b), Some(a)) => {
                let from = words[b].start_ms as f64;
                let each = (words[a].start_ms as f64 - from) / (letters + sizes[b]) as f64;
                // Too much time to share out: there is a pause in it, and
                // nothing to say on which side of these words.
                if each > 3.0 * pace { continue }
                (from + each * sizes[b] as f64, each)
            }
            (None, Some(a)) => {
                let until = words[a].start_ms as f64;
                if until - words[first].start_ms as f64 <= 2.0 * own { continue }
                ((until - own).max(0.0), pace)
            }
            (Some(b), None) => {
                let from = words[b].start_ms as f64 + sizes[b] as f64 * pace;
                if words[index - 1].end_ms as f64 - from <= 2.0 * own { continue }
                (from.max(words[b].end_ms as f64), pace)
            }
            (None, None) => continue,
        };
        for word in first..index {
            let until = at + each * sizes[word] as f64;
            words[word].start_ms = at as i64;
            words[word].end_ms = until as i64;
            at = until;
        }
    }
}

/// The breaks between one line and the next where nobody is heard. A note held
/// past the last word, or voices the lyric does not write down, are heard as
/// letters that stand out, and end or shorten a break.
fn rests(words: &[WordTime], lines: &[u32], scores: &[f32], columns: usize, frame_ms: f64) -> Vec<(i64, i64)> {
    let voiced: Vec<bool> = scores.chunks_exact(columns)
        .map(|row| (2..columns).any(|c| row[c] > row[0] && row[c] >= row[1]))
        .collect();
    let second = ((1_000.0 / frame_ms) as usize).max(1);
    // One letter by itself is a drum; three within a second are a voice.
    let mut marks: Vec<usize> = Vec::new();
    let at: Vec<usize> = (0..voiced.len()).filter(|&f| voiced[f]).collect();
    for three in at.windows(3) {
        if three[2] - three[0] <= second { marks.extend_from_slice(three) }
    }
    marks.dedup();
    let sung = |line: &[WordTime]| {
        let heard: Vec<f32> = line.iter().map(|w| w.confidence).filter(|c| !c.is_nan()).collect();
        !heard.is_empty() && heard.iter().sum::<f32>() / heard.len() as f32 >= FAINT
    };
    let mut out = Vec::new();
    let mut until = 0i64;
    // Whether what comes before the break is known to be over.
    let mut sure = true;
    let mut from = 0;
    for line in lines.chunk_by(|a, b| a == b) {
        let line = &words[from..from + line.len()];
        from += line.len();
        let Some(start) = line.iter().map(|w| w.start_ms).filter(|&t| t >= 0).min() else { sure = false; continue };
        let here = sung(line);
        if sure && here && start - until >= REST_MS {
            let frames = ((until as f64 / frame_ms) as usize)..((start as f64 / frame_ms) as usize);
            let mut edges = vec![until];
            edges.extend(marks.iter().filter(|m| frames.contains(m)).map(|&m| (m as f64 * frame_ms) as i64));
            edges.push(start);
            // The last break before the line, up to it: dots that count down
            // to nothing would say less than none.
            let last = edges.len() - 1;
            let began = edges[..last].iter().copied().filter(|&t| t < start - RING_MS).max().unwrap_or(until);
            let began = if began > 0 { began + RING_MS } else { 0 };
            if start - began >= REST_MS { out.push((began, start)) }
        }
        until = until.max(line.iter().map(|w| w.end_ms).max().unwrap_or(until));
        sure = here;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A song that "says" each word at the given frame, one letter every 5
    /// frames, over a model that mostly hears silence.
    fn song(frames: usize, columns: usize, said: &[(usize, &[u32])]) -> Emissions {
        let mut values = vec![-9.0f32; frames * columns];
        for row in values.chunks_exact_mut(columns) { row[0] = 3.0 }
        for (at, letters) in said {
            for (index, &letter) in letters.iter().enumerate() {
                values[(at + index * 5) * columns + letter as usize] = 1.0;
            }
        }
        Emissions { values, columns, frame_ms: 20.0 }
    }

    fn lyric(lines: &[&[&[u32]]], starts: &[i64]) -> Lyric {
        let mut out = Lyric { letters: vec![], letter_words: vec![], word_lines: vec![], line_starts_ms: starts.to_vec() };
        for (line, words) in lines.iter().enumerate() {
            for word in *words {
                for &letter in *word {
                    out.letters.push(letter);
                    out.letter_words.push(out.word_lines.len() as u32);
                }
                out.word_lines.push(line as u32);
            }
        }
        out
    }

    const A: &[u32] = &[2, 3, 4];
    const B: &[u32] = &[5, 6, 7];

    #[test]
    fn a_lyric_that_is_not_sung_is_no_better_than_its_letters_backwards() {
        let song = song(600, 8, &[(100, A), (150, B), (300, A), (400, B)]);
        let right = fit(&song, &lyric(&[&[A, B], &[A, B]], &[-1, -1])).unwrap();
        assert!(right.gain.unwrap() > 1.0, "{:?}", right.gain);
        let wrong = fit(&song, &lyric(&[&[&[4, 2, 7], &[3, 6]], &[&[6, 2, 5], &[3, 7]]], &[-1, -1])).unwrap();
        assert!(wrong.gain.unwrap() < right.gain.unwrap() / 2.0, "{:?} {:?}", wrong.gain, right.gain);
    }

    #[test]
    fn words_land_where_they_are_said() {
        let song = song(600, 8, &[(100, A), (150, B), (400, B)]);
        let fit = fit(&song, &lyric(&[&[A, B], &[B]], &[-1, -1])).unwrap();
        assert_eq!(fit.words.iter().map(|w| w.start_ms).collect::<Vec<_>>(), [2_000, 3_000, 8_000]);
        assert!(!fit.guided);
        assert!(fit.words[0].confidence > -1.0);
    }

    #[test]
    fn a_shifted_edition_is_measured_and_followed() {
        let said: Vec<(usize, &[u32])> = (0..8).map(|i| (100 + i * 150, if i % 2 == 0 { A } else { B })).collect();
        let song = song(1_500, 8, &said);
        let starts: Vec<i64> = said.iter().map(|(at, _)| *at as i64 * 20 - 640).collect();
        let lines: Vec<&[&[u32]]> = said.iter().map(|(_, w)| if *w == A { &[A][..] } else { &[B][..] }).collect();
        let fit = fit(&song, &lyric(&lines, &starts)).unwrap();
        assert!(fit.guided);
        assert_eq!(fit.offset_ms, 640);
        assert_eq!(fit.support, 1.0);
        assert!(fit.words.iter().zip(&said).all(|(w, (at, _))| w.start_ms == *at as i64 * 20));
    }

    /// The same words come round again; only the line times say which is which.
    #[test]
    fn a_missed_chorus_does_not_take_the_next_one() {
        // The third time round, the first line is drowned out.
        let song = song(2_000, 8, &[(100, A), (300, B), (900, B), (1_100, A), (1_300, B)]);
        let starts = [2_000, 6_000, 14_000, 18_000, 22_000, 26_000];
        let fit = fit(&song, &lyric(&[&[A], &[B], &[A], &[B], &[A], &[B]], &starts)).unwrap();
        assert!(fit.guided);
        assert_eq!(fit.words[3].start_ms, 18_000);
        assert_eq!(fit.words[4].start_ms, 22_000);
        assert!((12_800..18_000).contains(&fit.words[2].start_ms));
        assert!(fit.words[2].confidence < fit.words[3].confidence - 3.0);
    }

    #[test]
    fn line_times_of_another_song_are_not_followed() {
        let said: Vec<(usize, &[u32])> = (0..8).map(|i| (100 + i * 150, if i % 2 == 0 { A } else { B })).collect();
        let song = song(1_500, 8, &said);
        let starts = [1_000, 1_900, 9_000, 9_500, 17_000, 17_300, 25_100, 29_000];
        let lines: Vec<&[&[u32]]> = said.iter().map(|(_, w)| if *w == A { &[A][..] } else { &[B][..] }).collect();
        let fit = fit(&song, &lyric(&lines, &starts)).unwrap();
        assert!(!fit.guided);
        assert!(fit.words.iter().zip(&said).all(|(w, (at, _))| w.start_ms == *at as i64 * 20));
    }

    /// A break added half way through: the lines after it are all four seconds
    /// later than their times, those before it on theirs.
    #[test]
    fn a_recording_cut_half_way_is_followed_on_both_sides() {
        let frame = |i: usize| 100 + i * 150 + if i >= 12 { 200 } else { 0 };
        let said: Vec<(usize, &[u32])> = (0..24).map(|i| (frame(i), if i % 2 == 0 { A } else { B })).collect();
        let song = song(4_200, 8, &said);
        let starts: Vec<i64> = (0..24).map(|i| (100 + i * 150) * 20).collect();
        let lines: Vec<&[&[u32]]> = said.iter().map(|(_, w)| if *w == A { &[A][..] } else { &[B][..] }).collect();
        let fit = fit(&song, &lyric(&lines, &starts)).unwrap();
        assert!(fit.guided);
        assert_eq!((fit.line_offsets_ms[0], fit.line_offsets_ms[23]), (0, 4_000));
        for (word, (at, _)) in fit.words.iter().zip(&said) { assert_eq!(word.start_ms, *at as i64 * 20) }
    }

    /// One line's time is three seconds late; the others are right.
    #[test]
    fn a_line_with_a_wrong_time_is_sung_where_it_is_heard() {
        const BOTH: &[u32] = &[2, 3, 4, 5, 6, 7];
        const ONE: &[&[u32]] = &[BOTH];
        let said: Vec<(usize, &[u32])> = (0..10).map(|i| (100 + i * 250, BOTH)).collect();
        let song = song(2_800, 8, &said);
        let mut starts: Vec<i64> = said.iter().map(|(at, _)| *at as i64 * 20).collect();
        starts[4] += 3_000;
        let lines: Vec<&[&[u32]]> = said.iter().map(|_| ONE).collect();
        let fit = fit(&song, &lyric(&lines, &starts)).unwrap();
        assert!(fit.guided);
        for (word, (at, _)) in fit.words.iter().zip(&said) { assert_eq!(word.start_ms, *at as i64 * 20) }
    }

    /// The middle word is drowned and only something like it is heard, late.
    #[test]
    fn a_word_nobody_can_hear_does_not_hold_the_line_up() {
        let mut words = vec![
            WordTime { start_ms: 1_000, end_ms: 1_300, confidence: -0.5 },
            WordTime { start_ms: 2_400, end_ms: 2_480, confidence: -9.0 },
            WordTime { start_ms: 2_500, end_ms: 2_800, confidence: -0.5 },
            WordTime { start_ms: 2_900, end_ms: 3_200, confidence: -0.4 },
        ];
        settle_faint(&mut words, &[4, 4, 4, 4], &[0, 0, 0, 0]);
        assert_eq!(words[1].start_ms, 1_750);
        assert_eq!((words[0].start_ms, words[2].start_ms, words[3].start_ms), (1_000, 2_500, 2_900));
    }

    #[test]
    fn a_faint_word_first_or_last_stays_by_its_line() {
        let clear = |start: i64| WordTime { start_ms: start, end_ms: start + 300, confidence: -0.5 };
        let faint = |start: i64| WordTime { start_ms: start, end_ms: start + 60, confidence: -9.0 };
        let mut words = vec![faint(1_000), clear(6_000), clear(6_400), clear(6_800), faint(11_000)];
        settle_faint(&mut words, &[4; 5], &[0; 5]);
        assert_eq!(words[0].start_ms, 5_600);
        assert_eq!(words[4].start_ms, 7_200);
    }

    const BOTH_ENDS: Open = Open { start: true, end: true };

    /// Eight different lines, one every three seconds, and part of the song.
    fn verses() -> Vec<Vec<u32>> {
        (0..8u32).map(|i| (0..7).map(|k| 2 + (i * 3 + k * (i + 2)) % 9).collect()).collect()
    }

    fn part_of(verses: &[Vec<u32>], from: usize, until: usize) -> Emissions {
        let said: Vec<(usize, &[u32])> = verses.iter().enumerate()
            .map(|(i, v)| (50 + i * 150, v.as_slice()))
            .filter(|(at, _)| *at >= from && at + 40 <= until)
            .map(|(at, v)| (at - from, v)).collect();
        song(until - from, 11, &said)
    }

    /// The lyric's times are six seconds early, so by them lines are sung here
    /// that come only after this part ends.
    #[test]
    fn a_part_of_a_song_takes_only_the_lines_sung_in_it() {
        let verses = verses();
        let words: Vec<[&[u32]; 1]> = verses.iter().map(|v| [v.as_slice()]).collect();
        let lines: Vec<&[&[u32]]> = words.iter().map(|w| &w[..]).collect();
        let starts: Vec<i64> = (0..8).map(|i| 1_000 + i * 3_000 - 6_000 + 6_000 * (i == 0 || i == 1) as i64).collect();
        let song = part_of(&verses, 340, 940);
        let given: Vec<i64> = starts.iter().map(|t| t - 6_800).collect();
        let shifted: Vec<i64> = given.iter().map(|&t| t.max(0)).collect();
        for starts in [vec![-1; 8], shifted] {
            let fit = fit_part(&song, &lyric(&lines, &starts), BOTH_ENDS).unwrap();
            let sung: Vec<usize> = (0..8).filter(|&w| fit.words[w].start_ms >= 0).collect();
            assert_eq!(sung, [2, 3, 4, 5], "{starts:?}");
            for line in sung { assert_eq!(fit.words[line].start_ms, (50 + line as i64 * 150 - 340) * 20) }
        }
    }

    /// A lyric without times, and the song heard only as far as it has played.
    #[test]
    fn the_beginning_of_a_song_ends_the_lyric_where_it_has_come_to() {
        let verses = verses();
        let words: Vec<[&[u32]; 1]> = verses.iter().map(|v| [v.as_slice()]).collect();
        let lines: Vec<&[&[u32]]> = words.iter().map(|w| &w[..]).collect();
        let song = part_of(&verses, 0, 700);
        let fit = fit_part(&song, &lyric(&lines, &[-1; 8]), Open { start: false, end: true }).unwrap();
        assert_eq!((0..8).filter(|&w| fit.words[w].start_ms >= 0).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
        for line in 0..5 { assert_eq!(fit.words[line].start_ms, 1_000 + line as i64 * 3_000) }
        assert!(fit.gain.unwrap() > 1.0, "{:?}", fit.gain);
        assert!(fit_part(&part_of(&verses, 0, 40), &lyric(&lines, &[-1; 8]), Open { start: false, end: true }).is_none());
    }

    #[test]
    fn a_break_nobody_sings_in_is_found() {
        let song = song(1_200, 8, &[(400, A), (430, B), (900, A)]);
        let fit = fit(&song, &lyric(&[&[A, B], &[A]], &[-1, -1])).unwrap();
        assert_eq!(fit.rests.len(), 2, "{:?}", fit.rests);
        assert_eq!(fit.rests[0], (0, 8_000));
        assert!((8_800..10_500).contains(&fit.rests[1].0), "{:?}", fit.rests);
        assert_eq!(fit.rests[1].1, 18_000);
    }

    /// Voices the lyric leaves out, up to the next line, leave no break.
    #[test]
    fn a_break_with_voices_in_it_is_not_one() {
        let mut said: Vec<(usize, &[u32])> = vec![(100, A), (800, A)];
        for at in (150..790).step_by(40) { said.push((at, &[6, 5, 6])) }
        let song = song(1_000, 8, &said);
        let fit = fit(&song, &lyric(&[&[A], &[A]], &[2_000, 16_000])).unwrap();
        assert!(fit.rests.is_empty(), "{:?}", fit.rests);
    }

    #[test]
    fn a_repeated_letter_is_said_twice() {
        let twice: &[u32] = &[2, 2];
        let song = song(200, 8, &[(50, twice)]);
        let fit = fit(&song, &lyric(&[&[twice]], &[-1])).unwrap();
        assert_eq!(fit.words[0].start_ms, 1_000);
        assert!(fit.words[0].end_ms >= 1_120);
    }

    #[test]
    fn an_unknown_word_sits_between_its_neighbours() {
        let song = song(400, 8, &[(100, A), (200, B)]);
        let fit = fit(&song, &lyric(&[&[A, &[], B]], &[-1])).unwrap();
        assert!(fit.words[1].confidence.is_nan());
        assert!(fit.words[0].start_ms < fit.words[1].start_ms && fit.words[1].start_ms < fit.words[2].start_ms);
        assert!(fit.words[0].end_ms <= fit.words[1].start_ms);
    }

    #[test]
    fn nothing_to_say_is_no_fit() {
        let song = song(10, 8, &[]);
        assert!(fit(&song, &lyric(&[&[&[]]], &[-1])).is_none());
        assert!(fit(&song, &lyric(&[&[A, B, A, B]], &[-1])).is_none());
    }
}
