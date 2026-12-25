//! Synced lyrics: what a line is, how files spell it, and who has them.

mod matching;
mod parse;
mod sources;

use serde::{Deserialize, Serialize};

pub use sources::{find, Found};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub start: u32,
    pub end: u32,
    pub text: String,
}

/// One line; an empty `text` is a stretch where nobody sings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    pub start: u32,
    pub text: String,
    pub words: Vec<Word>,
    /// When the line is known to stop being sung.
    pub until: Option<u32>,
    pub backing: Option<Box<Line>>,
    /// Sung by the second voice, shown on the right.
    pub right: bool,
}

/// A silence this long gets its own three dots.
pub const GAP: u32 = 4_000;

impl Line {
    pub fn is_gap(&self) -> bool {
        self.text.is_empty()
    }

    fn known_end(&self) -> Option<u32> {
        let lead = self.words.last().map(|w| w.end).or(self.until)?;
        Some(self.backing.as_ref().and_then(|b| b.known_end()).map_or(lead, |b| b.max(lead)))
    }

    /// When the line is over, `next` being the start of the one after it.
    pub fn end(&self, next: Option<u32>) -> u32 {
        let end = self.known_end().or(next).unwrap_or(self.start + 5_000);
        end.max(self.start + 1)
    }

    fn timed(&self) -> bool {
        self.start > 0 || self.words.iter().any(|w| w.end > 0)
    }
}

pub fn is_synced(lines: &[Line]) -> bool {
    lines.iter().any(Line::timed)
}

pub fn has_words(lines: &[Line]) -> bool {
    lines.iter().any(|l| !l.words.is_empty())
}

/// The line being sung at `at` milliseconds, if the song has reached one.
pub fn current(lines: &[Line], at: u32) -> Option<usize> {
    lines.partition_point(|l| l.start <= at).checked_sub(1)
}

/// Adds an empty line wherever nobody sings for a while.
fn with_gaps(lines: Vec<Line>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::with_capacity(lines.len() + 4);
    if lines.first().is_some_and(|l| !l.is_gap() && l.start >= GAP) {
        out.push(Line::default());
    }
    let starts: Vec<u32> = lines.iter().skip(1).map(|l| l.start).collect();
    for (line, next) in lines.into_iter().zip(starts.into_iter().map(Some).chain([None])) {
        let end = line.known_end().filter(|end| *end > line.start && !line.is_gap());
        out.push(line);
        if let (Some(end), Some(next)) = (end, next) {
            if next.saturating_sub(end) >= GAP {
                out.push(Line { start: end, ..Line::default() });
            }
        }
    }
    out
}

/// Orders the lines, mends missing ends and moves a closing "(ooh)" to the
/// backing voice.
fn tidy(lines: Vec<Line>) -> Vec<Line> {
    let mut lines: Vec<Line> = lines.into_iter().map(split_backing).collect();
    if is_synced(&lines) {
        for line in &mut lines {
            if line.start == 0 {
                line.start = line.words.first().map_or(0, |w| w.start);
            }
        }
        lines.sort_by_key(|l| l.start);
        lines.dedup_by(|b, a| a.start == b.start && a.text == b.text && a.words.len() == b.words.len());
    }
    let starts: Vec<Option<u32>> = lines.iter().skip(1).map(|l| Some(l.start)).chain([None]).collect();
    for (line, next) in lines.iter_mut().zip(starts) {
        mend(line, next);
    }
    lines
}

fn mend(line: &mut Line, next: Option<u32>) {
    line.words.retain(|w| !w.text.trim().is_empty());
    line.words.sort_by_key(|w| w.start);
    let until = line.until.filter(|u| *u > line.start);
    let starts: Vec<Option<u32>> = line.words.iter().skip(1).map(|w| Some(w.start)).chain([None]).collect();
    for (word, following) in line.words.iter_mut().zip(starts) {
        let later = |t: &u32| *t > word.start;
        if word.end <= word.start {
            word.end = following.filter(later).or(until.filter(later)).or(next.filter(later)).unwrap_or(word.start + 800);
        }
        if let Some(limit) = following.filter(later).or(until.filter(later)) {
            word.end = word.end.min(limit);
        }
    }
    if let Some(backing) = &mut line.backing {
        mend(backing, next);
    }
}

fn split_backing(mut line: Line) -> Line {
    if line.backing.is_some() || !line.text.ends_with(')') {
        return line;
    }
    let mut depth = 0;
    let open = line.text.char_indices().rev().find_map(|(at, c)| {
        depth += (c == ')') as i32 - (c == '(') as i32;
        (c == '(' && depth == 0).then_some(at)
    });
    let Some(open) = open.filter(|at| *at > 0) else { return line };
    let lead = line.text[..open].trim_end().to_owned();
    let backing = line.text[open..].trim().to_owned();
    if lead.is_empty() || !backing.chars().any(char::is_alphanumeric) {
        return line;
    }
    if line.words.is_empty() {
        line.backing =
            Some(Box::new(Line { start: line.start, text: backing, until: line.until, ..Line::default() }));
    } else {
        let mut at = 0;
        let split = line.words.iter().position(|w| {
            let here = at == open;
            at += w.text.len() + 1;
            here
        });
        let Some(split) = split.filter(|s| *s > 0) else { return line };
        let words = line.words.split_off(split);
        line.backing = Some(Box::new(Line { start: words[0].start, text: backing, words, ..Line::default() }));
    }
    line.text = lead;
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closing_bracket_is_the_backing_voice() {
        let line = split_backing(Line { start: 5, text: "Hello there (ooh yeah)".into(), ..Line::default() });
        assert_eq!((line.text.as_str(), line.backing.unwrap().text.as_str()), ("Hello there", "(ooh yeah)"));
        let whole = split_backing(Line { text: "(Instrumental)".into(), ..Line::default() });
        assert!(whole.backing.is_none());
    }

    #[test]
    fn silences_become_lines() {
        let line = |start, until| Line { start, text: "x".into(), until: Some(until), ..Line::default() };
        let lines = with_gaps(vec![line(6_000, 8_000), line(8_500, 9_000), line(20_000, 21_000)]);
        let shape: Vec<(u32, bool)> = lines.iter().map(|l| (l.start, l.is_gap())).collect();
        assert_eq!(shape, [(0, true), (6_000, false), (8_500, false), (9_000, true), (20_000, false)]);
        assert_eq!(current(&lines, 8_700), Some(2));
        assert_eq!(current(&lines[1..], 100), None);
    }
}
