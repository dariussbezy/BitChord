//! The ways lyrics are written down: LRC, LRC with word times, and TTML.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;

use super::{tidy, with_gaps, Line, Word, GAP};

macro_rules! pattern {
    ($name:ident, $text:expr) => {
        fn $name() -> &'static Regex {
            static CELL: OnceLock<Regex> = OnceLock::new();
            CELL.get_or_init(|| Regex::new($text).expect("a valid pattern"))
        }
    };
}

pattern!(stamp, r"\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]");
pattern!(word_stamp, r"<(\d{1,3}):(\d{2})[.:](\d{1,3})>");
pattern!(offset, r"(?i)\[offset:\s*([+-]?\d+)\s*\]");
pattern!(paragraph, r"(?is)<p\b([^>]*)>(.*?)</p>");
pattern!(tag, r#"(?is)<!--.*?-->|<(/?)([a-z][\w:.-]*)\b((?:"[^"]*"|'[^']*'|[^'">])*)>"#);
pattern!(agent, r"(?i)<\s*(?:ttm:)?agent\b([^>]*)>");

pub fn entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    [("&#x27;", "'"), ("&#39;", "'"), ("&apos;", "'"), ("&quot;", "\""), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")]
        .iter()
        .fold(text.to_owned(), |text, (from, to)| text.replace(from, to))
}

fn milliseconds(captures: &regex::Captures) -> i64 {
    let part = |i: usize| captures.get(i).map_or(0, |m| m.as_str().parse::<i64>().unwrap_or(0));
    let fraction = match captures.get(3).map(|m| m.as_str().len()) {
        Some(1) => part(3) * 100,
        Some(2) => part(3) * 10,
        _ => part(3),
    };
    part(1) * 60_000 + part(2) * 1_000 + fraction
}

fn shifted(time: i64, by: i64) -> u32 {
    (time + by).max(0) as u32
}

/// A piece of a line with its own time; spaces around it separate words.
struct Run {
    start: u32,
    end: u32,
    raw: String,
}

/// Scripts written without spaces: every piece is its own word.
fn unspaced(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9FFF}' | '\u{3040}'..='\u{30FF}' | '\u{3000}'..='\u{303F}'
        | '\u{FF00}'..='\u{FFEF}' | '\u{0E00}'..='\u{0E7F}')
}

/// Joins syllables into words where the file spaces them out.
fn words(runs: &[Run]) -> Vec<Word> {
    let spaced = runs.iter().any(|r| r.raw.contains(char::is_whitespace));
    let mut out: Vec<Word> = Vec::new();
    let mut open = false;
    for run in runs {
        let text = run.raw.trim();
        let (Some(first), Some(last)) = (text.chars().next(), run.raw.chars().last()) else {
            open = false;
            continue;
        };
        let joins = open
            && spaced
            && !run.raw.starts_with(char::is_whitespace)
            && !unspaced(first)
            && !out.last().and_then(|w| w.text.chars().last()).is_some_and(unspaced);
        match out.last_mut().filter(|_| joins) {
            Some(word) => {
                word.text.push_str(text);
                word.end = word.end.max(run.end);
            }
            None => out.push(Word { start: run.start, end: run.end.max(run.start), text: text.to_owned() }),
        }
        open = !last.is_whitespace();
    }
    out
}

fn joined(words: &[Word]) -> String {
    words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
}

/// LRC, with or without `<mm:ss.xx>` word times.
pub fn lrc(text: &str) -> Vec<Line> {
    let mut by = 0;
    let mut lines: Vec<Line> = Vec::new();
    for raw in text.lines() {
        if let Some(found) = offset().captures(raw) {
            by = found[1].parse().unwrap_or(0);
            continue;
        }
        let stamps: Vec<i64> = stamp().captures_iter(raw).map(|c| milliseconds(&c)).collect();
        if stamps.is_empty() {
            continue;
        }
        let body = stamp().replace_all(raw, "");
        let body = body.trim();
        let marks: Vec<(usize, usize, u32)> = word_stamp()
            .captures_iter(body)
            .map(|c| {
                let whole = c.get(0).expect("the whole match");
                (whole.start(), whole.end(), shifted(milliseconds(&c), by))
            })
            .collect();
        let runs: Vec<Run> = marks
            .iter()
            .enumerate()
            .map(|(i, (_, from, start))| {
                let next = marks.get(i + 1);
                let raw = entities(&body[*from..next.map_or(body.len(), |n| n.0)]);
                Run { start: *start, end: next.map_or(0, |n| n.2), raw }
            })
            .collect();
        let words = words(&runs);
        let text = if words.is_empty() { entities(word_stamp().replace_all(body, "").trim()) } else { joined(&words) };
        for time in stamps {
            lines.push(Line { start: shifted(time, by), text: text.clone(), words: words.clone(), ..Line::default() });
        }
    }
    lines.sort_by_key(|l| l.start);
    // An empty line is a pause only when it lasts.
    let starts: Vec<u32> = lines.iter().map(|l| l.start).collect();
    let mut at = 0;
    lines.retain(|line| {
        at += 1;
        !line.is_gap() || starts.get(at).is_none_or(|next| next - line.start >= GAP)
    });
    while lines.last().is_some_and(Line::is_gap) {
        lines.pop();
    }
    with_gaps(tidy(lines))
}

fn attribute<'a>(attributes: &'a str, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|name| {
        attributes.match_indices(name).find_map(|(at, _)| {
            let before = attributes[..at].chars().last();
            if before.is_some_and(|c| !c.is_whitespace()) {
                return None;
            }
            let rest = attributes[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
            let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let rest = &rest[1..];
            Some(&rest[..rest.find(quote)?]).filter(|v| !v.is_empty())
        })
    })
}

fn clock(value: Option<&str>) -> Option<u32> {
    let value = value?.trim();
    if let Some(ms) = value.strip_suffix("ms") {
        return ms.parse::<f64>().ok().map(|v| v as u32);
    }
    let parts: Option<Vec<f64>> = value.trim_end_matches('s').split(':').map(|p| p.parse().ok()).collect();
    let seconds = match parts?.as_slice() {
        [s] => *s,
        [m, s] => m * 60.0 + s,
        [h, m, s] => h * 3600.0 + m * 60.0 + s,
        _ => return None,
    };
    Some((seconds * 1000.0).round() as u32)
}

#[derive(Clone, Copy, Default)]
struct Span {
    time: Option<(usize, u32, u32)>,
    backing: bool,
    hidden: bool,
}

#[derive(Default)]
struct Voice {
    runs: Vec<Run>,
    leading: String,
    last: Option<usize>,
}

impl Voice {
    fn add(&mut self, text: &str, time: Option<(usize, u32, u32)>) {
        match (self.runs.last_mut(), time) {
            (Some(run), None) => run.raw.push_str(text),
            (Some(run), Some((id, ..))) if self.last == Some(id) => run.raw.push_str(text),
            (_, Some((id, start, end))) => {
                self.runs.push(Run { start, end, raw: std::mem::take(&mut self.leading) + text });
                self.last = Some(id);
            }
            (None, None) => self.leading.push_str(text),
        }
    }
}

/// Apple's own format: a time for every syllable, singers and backing voices.
pub fn ttml(text: &str) -> Vec<Line> {
    let kinds: HashMap<&str, String> = agent()
        .captures_iter(text)
        .filter_map(|c| {
            let attributes = c.get(1)?.as_str();
            Some((attribute(attributes, &["xml:id", "id"])?, attribute(attributes, &["type"])?.to_lowercase()))
        })
        .collect();
    let mut lines: Vec<(Line, Option<String>)> = Vec::new();
    for p in paragraph().captures_iter(text) {
        let (Some(attributes), Some(inner)) = (p.get(1).map(|m| m.as_str()), p.get(2).map(|m| m.as_str())) else {
            continue;
        };
        if matches!(attribute(attributes, &["ttm:role"]), Some("x-translation" | "x-roman")) {
            continue;
        }
        let (lead, backing, plain) = voices(inner);
        let begin = clock(attribute(attributes, &["begin"]));
        let end = clock(attribute(attributes, &["end"]));
        let backing = words(&backing.runs);
        let backing = (!backing.is_empty()).then(|| {
            Box::new(Line { start: backing[0].start, text: joined(&backing), words: backing, ..Line::default() })
        });
        let words = words(&lead.runs);
        let line = if let Some(first) = words.first().map(|w| w.start) {
            Line { start: begin.map_or(first, |b| b.min(first)), text: joined(&words), words, backing, ..Line::default() }
        } else {
            let Some(start) = begin.filter(|_| !plain.trim().is_empty()) else { continue };
            Line { start, text: plain.trim().to_owned(), until: end.filter(|e| *e > start), backing, ..Line::default() }
        };
        lines.push((line, attribute(attributes, &["ttm:agent", "agent"]).map(str::to_owned)));
    }
    lines.sort_by_key(|(line, _)| line.start);
    let sides = sides(&lines.iter().map(|(_, singer)| singer.as_deref()).collect::<Vec<_>>(), &kinds);
    let lines = lines.into_iter().zip(sides).map(|((line, _), right)| Line { right, ..line }).collect();
    with_gaps(tidy(lines))
}

fn voices(inner: &str) -> (Voice, Voice, String) {
    let (mut lead, mut backing, mut plain) = (Voice::default(), Voice::default(), String::new());
    let mut stack: Vec<Span> = Vec::new();
    let mut from = 0;
    let mut add = |raw: &str, span: Span| {
        if span.hidden || raw.is_empty() {
            return;
        }
        let text = entities(raw);
        if span.backing {
            backing.add(&text, span.time);
        } else {
            plain.push_str(&text);
            lead.add(&text, span.time);
        }
    };
    for found in tag().captures_iter(inner) {
        let whole = found.get(0).expect("the whole match");
        add(&inner[from..whole.start()], stack.last().copied().unwrap_or_default());
        from = whole.end();
        let closing = found.get(1).is_some_and(|m| !m.as_str().is_empty());
        match found.get(2).map(|m| m.as_str().to_lowercase()).as_deref() {
            Some("span") if closing => {
                stack.pop();
            }
            Some("span") => {
                let attributes = found.get(3).map_or("", |m| m.as_str());
                let parent = stack.last().copied().unwrap_or_default();
                let role = attribute(attributes, &["ttm:role"]);
                let end = clock(attribute(attributes, &["end"]));
                let time = clock(attribute(attributes, &["begin"]))
                    .map(|b| (whole.start(), b, end.or(parent.time.map(|t| t.2)).unwrap_or(b + 200)))
                    .or(parent.time);
                if !attributes.trim_end().ends_with('/') {
                    stack.push(Span {
                        time,
                        backing: parent.backing || role == Some("x-bg"),
                        hidden: parent.hidden || matches!(role, Some("x-translation" | "x-roman")),
                    });
                }
            }
            Some("br") if !closing => add("\n", stack.last().copied().unwrap_or_default()),
            _ => {}
        }
    }
    add(&inner[from..], stack.last().copied().unwrap_or_default());
    (lead, backing, plain)
}

/// Which lines go on the right: the side changes with the singer.
fn sides(singers: &[Option<&str>], kinds: &HashMap<&str, String>) -> Vec<bool> {
    let (mut right, mut last, mut placed, mut on_right) = (false, None, 0, 0);
    let sides: Vec<bool> = singers
        .iter()
        .map(|singer| {
            let Some(singer) = singer.filter(|s| !s.is_empty()) else { return false };
            let kind = kinds.get(singer).map(String::as_str).unwrap_or(match singer {
                "v1000" => "group",
                "v2000" => "other",
                _ => "person",
            });
            placed += 1;
            if kind == "group" {
                return false;
            }
            match last {
                None => right = kind == "other",
                Some(before) if before != singer => right = !right,
                _ => {}
            }
            last = Some(singer);
            on_right += right as usize;
            right
        })
        .collect();
    // A song sung almost wholly by the "second" voice has one singer.
    match placed > 0 && on_right as f32 / placed as f32 >= 0.85 {
        true => sides.into_iter().map(|r| !r).collect(),
        false => sides,
    }
}

pub fn plain(text: &str) -> Vec<Line> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| Line { text: l.to_owned(), ..Line::default() })
        .collect()
}

/// Whatever a provider sent: TTML or LRC, bare or wrapped in JSON.
pub fn any(raw: &str) -> Vec<Line> {
    fn inside(value: &serde_json::Value) -> Option<String> {
        match value {
            serde_json::Value::String(s) => match serde_json::from_str(s) {
                Ok(nested @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) => inside(&nested),
                _ => Some(s.clone()).filter(|s| !s.trim().is_empty()),
            },
            serde_json::Value::Object(map) => ["ttml", "lyrics", "lrc", "syncedLyrics", "content", "data"]
                .iter()
                .find_map(|key| map.get(*key).and_then(inside)),
            _ => None,
        }
    }
    let raw = raw.trim_start_matches('\u{feff}').trim();
    let content = match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(value) => match inside(&value) {
            Some(text) => text,
            None => return Vec::new(),
        },
        Err(_) => raw.to_owned(),
    };
    if content.contains("<tt") || content.contains("www.w3.org/ns/ttml") {
        return ttml(&content);
    }
    if content.contains("&lt;tt") {
        return ttml(&entities(&content));
    }
    lrc(&content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_lrc_with_offset_and_pauses() {
        let lines = lrc("[ti:x]\n[offset:+500]\n[00:10.00]One\n[00:12.5]\n[00:13.00]Two &amp; three\n[00:20.000]\n[00:30.00]Four\n[00:33.00]");
        let shape: Vec<(u32, &str)> = lines.iter().map(|l| (l.start, l.text.as_str())).collect();
        assert_eq!(shape, [(0, ""), (10_500, "One"), (13_500, "Two & three"), (20_500, ""), (30_500, "Four")]);
    }

    #[test]
    fn word_times_make_words() {
        let lines = lrc("[00:01.00]<00:01.00>Hel<00:01.20>lo <00:01.50>you\n[00:03.00]<00:03.00>Bye<00:03.40>");
        assert_eq!(lines[0].text, "Hello you");
        let words: Vec<_> = lines[0].words.iter().map(|w| (w.start, w.end, w.text.as_str())).collect();
        assert_eq!(words, [(1_000, 1_500, "Hello"), (1_500, 3_000, "you")]);
        assert_eq!((lines[1].words[0].end, lines[1].words.len()), (3_400, 1));
    }

    #[test]
    fn ttml_with_two_singers_and_a_backing_voice() {
        let lines = ttml(
            r#"<tt><head><ttm:agent type="person" xml:id="v1"/><ttm:agent type="person" xml:id="v2"/></head><body>
            <p begin="1.0" end="3.0" ttm:agent="v1"><span begin="1.0" end="1.4">Some</span><span begin="1.4" end="1.8">thing</span> <span begin="2.0" end="2.4">new</span><span ttm:role="x-bg"><span begin="2.5" end="2.9">(ooh)</span></span></p>
            <p begin="0:04.000" end="5s" ttm:agent="v2"><span ttm:role="x-translation">Altceva</span>Whole line</p>
            <p begin="6" end="7" ttm:agent="v1">Back</p></body></tt>"#,
        );
        assert_eq!(lines.len(), 3);
        assert_eq!((lines[0].text.as_str(), lines[0].words.len(), lines[0].right), ("Something new", 2, false));
        assert_eq!(lines[0].backing.as_ref().unwrap().text, "(ooh)");
        assert_eq!((lines[1].text.as_str(), lines[1].start, lines[1].until, lines[1].right), ("Whole line", 4_000, Some(5_000), true));
        assert!(!lines[2].right);
    }

    #[test]
    fn unwraps_answers() {
        assert_eq!(any(r#"{"ttml":"<tt><p begin=\"1\" end=\"2\">Hi</p></tt>"}"#)[0].text, "Hi");
        assert_eq!(any(r#"{"lyrics":"[00:01.00]Hey"}"#)[0].text, "Hey");
        assert!(any(r#"{"error":"not found"}"#).is_empty());
        assert!(any("lyrics not found").is_empty());
    }
}
