//! Asks every provider at once and keeps the best answer.

use std::fs;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::matching::{self, agree, plausible, script_fits, Wanted};
use super::{has_words, is_synced, parse, tidy, with_gaps, Line, Word};
use crate::http::{self, APP};
use crate::innertube;
use crate::json::{at, find as find_node, find_all, list, runs, text};
use crate::model::Song;
use crate::store;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Found {
    pub source: String,
    pub lines: Vec<Line>,
}

type Ask = fn(&Query) -> Option<Vec<Line>>;

struct Query {
    id: String,
    title: String,
    artist: String,
    album: String,
    ms: u32,
}

impl Query {
    fn wanted(&self) -> Wanted<'_> {
        Wanted { title: &self.title, artist: &self.artist, ms: self.ms }
    }
}

/// In order of trust. The first three know the exact video.
const SOURCES: [(&str, Ask); 9] = [
    ("SimpMusic", simp),
    ("YouTube Music", youtube_timed),
    ("YouTube Music (not timed)", youtube_plain),
    ("lrc.red", lrc_red),
    ("LyricsPlus", lyrics_plus),
    ("BetterLyrics", better),
    ("LRCLIB", lrclib),
    ("Unison", unison),
    ("KuGou", kugou),
];
const EXACT: usize = 3;
const PATIENCE: Duration = Duration::from_secs(9);

/// The song's lyrics, from this computer if they were found before.
/// Blocking: call it off the interface thread.
pub fn find(song: &Song) -> Option<Found> {
    let file = store::cache_dir().join("lyrics").join(format!("{}.json", song.id.replace([':', '/', '\\'], "_")));
    if let Some(kept) = fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Found>(&b).ok()) {
        return Some(kept);
    }
    let artist = matching::artist(&song.artist);
    let query = Query {
        id: song.id.clone(),
        title: matching::title(&song.title, &artist),
        artist,
        album: song.album.clone().unwrap_or_default(),
        ms: song.seconds * 1000,
    };
    let found = race(query)?;
    if is_synced(&found.lines) {
        let _ = fs::create_dir_all(file.parent()?);
        let _ = fs::write(&file, serde_json::to_vec(&found).ok()?);
    }
    Some(found)
}

fn race(query: Query) -> Option<Found> {
    let (tx, rx) = channel();
    let query = std::sync::Arc::new(query);
    let local = query.id.starts_with("file:");
    let mut answers: Vec<Option<Option<Vec<Line>>>> = vec![None; SOURCES.len()];
    for (index, (name, ask)) in SOURCES.iter().enumerate() {
        if local && index < EXACT {
            answers[index] = Some(None);
            continue;
        }
        let (tx, query) = (tx.clone(), query.clone());
        let _ = std::thread::Builder::new().name(format!("lyrics {name}")).spawn(move || {
            let lines = ask(&query).filter(|l| l.iter().any(|l| !l.is_gap()) && plausible(l, query.ms));
            let _ = tx.send((index, lines));
        });
    }
    drop(tx);
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(index) = choose(&answers, false) {
            return take(answers, index);
        }
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((index, lines)) => answers[index] = Some(lines),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                let index = choose(&answers, true)?;
                return take(answers, index);
            }
        }
    }
}

fn take(mut answers: Vec<Option<Option<Vec<Line>>>>, index: usize) -> Option<Found> {
    Some(Found { source: SOURCES[index].0.trim_end_matches(" (not timed)").into(), lines: answers[index].take()?? })
}

/// The best answer so far, or `None` while a better one may still come.
fn choose(answers: &[Option<Option<Vec<Line>>>], late: bool) -> Option<usize> {
    let lines = |i: usize| answers[i].as_ref().and_then(Option::as_ref);
    let exact = (0..EXACT).filter_map(lines).next();
    // The exact video's words are what other providers are checked against, so
    // they are waited for first.
    let exact_known = answers[..EXACT].iter().all(Option::is_some);
    let fits = |i: usize| {
        let Some(found) = lines(i) else { return false };
        i < EXACT || exact.is_none_or(|e| agree(e, found) || found.len() < 6)
    };
    for (i, answer) in answers.iter().enumerate() {
        if answer.is_none() && !late {
            return None;
        }
        if lines(i).is_some_and(|l| has_words(l)) && fits(i) && (i < EXACT || exact_known || late) {
            return Some(i);
        }
    }
    let timed = (0..answers.len()).filter(|i| lines(*i).is_some_and(|l| is_synced(l)) && fits(*i));
    // Captions cut into scraps lose to whole lines saying the same.
    let mut timed: Vec<usize> = timed.collect();
    if let [first, rest @ ..] = &timed[..] {
        let whole = rest.iter().copied().find(|i| *first < EXACT && chopped(lines(*first), lines(*i)));
        if let Some(whole) = whole {
            timed = vec![whole];
        }
    }
    timed.first().copied().or_else(|| (0..answers.len()).find(|i| lines(*i).is_some()))
}

fn chopped(pieces: Option<&Vec<Line>>, whole: Option<&Vec<Line>>) -> bool {
    let measure = |lines: &Vec<Line>| {
        let sung: Vec<_> = lines.iter().filter(|l| !l.is_gap()).collect();
        (sung.len(), sung.iter().map(|l| l.text.len()).sum::<usize>())
    };
    let (Some((n, length)), Some((m, other))) = (pieces.map(measure), whole.map(measure)) else { return false };
    n > 0 && length <= n * 18 && m as f64 <= n as f64 * 0.7 && other as f64 >= length as f64 * 0.75
}

fn get(url: &str, query: &[(&str, &str)]) -> Option<String> {
    let headers = [("User-Agent", APP), ("Accept", "application/json")];
    http::get(&http::with_query(url, query), &headers, Duration::from_secs(6)).ok()
}

fn get_json(url: &str, query: &[(&str, &str)]) -> Option<Value> {
    serde_json::from_str(&get(url, query)?).ok()
}

fn some(lines: Vec<Line>) -> Option<Vec<Line>> {
    (!lines.is_empty()).then_some(lines)
}

fn number(value: &Value, key: &str) -> f64 {
    at(value, key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn simp(q: &Query) -> Option<Vec<Line>> {
    let answer = get_json(&format!("https://api-lyrics.simpmusic.org/v1/{}", q.id), &[])?;
    let seconds = |t: &Value| number(t, "durationSeconds").max(number(t, "duration"));
    let apart = |t: &Value| (seconds(t) - q.ms as f64 / 1000.0).abs();
    let track = list(&answer, "data")
        .iter()
        .filter(|t| q.ms == 0 || apart(t) <= 10.0)
        .min_by(|a, b| apart(a).total_cmp(&apart(b)))?;
    ["richSyncLyrics", "syncedLyrics"]
        .iter()
        .find_map(|key| some(parse::lrc(text(track, key)?)))
        .or_else(|| some(parse::plain(text(track, "plainLyric")?)))
}

fn youtube_timed(q: &Query) -> Option<Vec<Line>> {
    let page = innertube::lyrics_page(&innertube::next(&q.id).ok()?)?;
    let answer = innertube::timed_lyrics(&page).ok()?;
    let model = find_node(&answer, "timedLyricsModel")?;
    let time = |line: &Value, key: &str| -> Option<u32> { text(line, key)?.parse().ok() };
    let lines = list(model, "lyricsData.timedLyricsData")
        .iter()
        .filter_map(|line| {
            let start = time(line, "cueRange.startTimeMilliseconds")?;
            Some(Line {
                start,
                text: text(line, "lyricLine")?.trim().trim_matches('♪').trim().to_owned(),
                until: time(line, "cueRange.endTimeMilliseconds").filter(|e| *e > start),
                ..Line::default()
            })
        })
        .filter(|l| !l.is_gap())
        .collect();
    some(with_gaps(tidy(lines)))
}

fn youtube_plain(q: &Query) -> Option<Vec<Line>> {
    let page = innertube::lyrics_page(&innertube::next(&q.id).ok()?)?;
    let answer = innertube::browse(&page, None).ok()?;
    let shelf = find_all(&answer, "musicDescriptionShelfRenderer").into_iter().next()?;
    some(parse::plain(&runs(shelf, "description")))
}

fn lrc_red(q: &Query) -> Option<Vec<Line>> {
    let seconds = (q.ms / 1000).to_string();
    let mut query = vec![("track", q.title.as_str()), ("artist", q.artist.as_str())];
    if !q.album.is_empty() {
        query.push(("album", &q.album));
    }
    if q.ms > 0 {
        query.push(("duration", &seconds));
    }
    let answer = get_json("https://lrc.red/api/v1", &query)?;
    let wanted = q.wanted();
    let best = list(&answer, "results")
        .iter()
        .filter_map(|hit| {
            let length = number(hit, "duration");
            let ms = if length < 10_000.0 { length * 1000.0 } else { length } as u32;
            let score = wanted.score(text(hit, "track_name")?, text(hit, "artist_name")?, ms)?;
            Some((score, text(hit, "lyricsUrl")?))
        })
        .max_by_key(|(score, _)| *score)?;
    if !best.1.starts_with("https://") {
        return None;
    }
    some(parse::any(&get(best.1, &[])?))
}

fn lyrics_plus(q: &Query) -> Option<Vec<Line>> {
    const HOSTS: [&str; 4] = [
        "https://lyricsplus.prjktla.my.id",
        "https://lyricsplus.binimum.org",
        "https://lyricsplus.prjktla.workers.dev",
        "https://lyricsplus-seven.vercel.app",
    ];
    let seconds = (q.ms / 1000).to_string();
    let mut query = vec![("title", q.title.as_str()), ("artist", q.artist.as_str())];
    if q.ms > 0 {
        query.push(("duration", &seconds));
    }
    if !q.album.is_empty() {
        query.push(("album", &q.album));
    }
    HOSTS.iter().take(2).find_map(|host| {
        let answer = get_json(&format!("{host}/v2/lyrics/get"), &query)?;
        let lines = list(&answer, "lyrics").iter().filter_map(plus_line).collect();
        some(with_gaps(tidy(lines)))
    })
}

fn plus_line(line: &Value) -> Option<Line> {
    let start = at(line, "time")?.as_f64()? as u32;
    let mut words: Vec<Word> = Vec::new();
    let mut open = false;
    for syllable in list(line, "syllabus") {
        let raw = text(syllable, "text").unwrap_or_default();
        if raw.trim().is_empty() {
            continue;
        }
        let from = number(syllable, "time") as u32;
        let to = from + number(syllable, "duration") as u32;
        match words.last_mut().filter(|_| open) {
            Some(word) => {
                word.text.push_str(raw.trim());
                word.end = to;
            }
            None => words.push(Word { start: from, end: to, text: raw.trim().into() }),
        }
        open = !raw.ends_with(char::is_whitespace);
    }
    let whole = text(line, "text").unwrap_or_default().trim().to_owned();
    if words.is_empty() && whole.is_empty() {
        return None;
    }
    let length = number(line, "duration") as u32;
    Some(Line {
        start: words.first().map_or(start, |w| w.start.min(start)),
        text: if words.is_empty() { whole } else { words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ") },
        until: (words.is_empty() && length > 0).then_some(start + length),
        words,
        ..Line::default()
    })
}

fn better(q: &Query) -> Option<Vec<Line>> {
    let seconds = (q.ms / 1000).to_string();
    let mut query = vec![("s", q.title.as_str()), ("a", q.artist.as_str())];
    if q.ms > 0 {
        query.push(("d", &seconds));
    }
    if !q.album.is_empty() {
        query.push(("al", &q.album));
    }
    some(parse::any(&get("https://lyrics-api.boidu.dev/getLyrics", &query)?))
}

fn lrclib(q: &Query) -> Option<Vec<Line>> {
    let wanted = q.wanted();
    let score = |track: &Value| {
        text(track, "syncedLyrics").filter(|l| !l.trim().is_empty())?;
        let name = text(track, "trackName").or_else(|| text(track, "name"))?;
        wanted.score(name, text(track, "artistName")?, (number(track, "duration") * 1000.0) as u32)
    };
    let query = [("track_name", q.title.as_str()), ("artist_name", q.artist.as_str())];
    let answer = get_json("https://lrclib.net/api/search", &query)?;
    let best = answer.as_array()?.iter().filter_map(|t| Some((score(t)?, t))).max_by_key(|(s, _)| *s)?.1;
    some(parse::lrc(text(best, "syncedLyrics")?))
}

fn unison(q: &Query) -> Option<Vec<Line>> {
    let query = [("song", q.title.as_str()), ("artist", q.artist.as_str())];
    let answer = get_json("https://unison.boidu.dev/lyrics", &query)?;
    let body = at(&answer, "data").unwrap_or(&answer);
    some(parse::any(text(body, "lyrics")?))
}

fn kugou(q: &Query) -> Option<Vec<Line>> {
    let keyword = format!("{} - {}", q.title, q.artist);
    let wanted = q.wanted();
    let songs = get_json(
        "https://mobileservice.kugou.com/api/v3/search/song",
        &[("version", "9108"), ("plat", "0"), ("pagesize", "8"), ("showtype", "0"), ("keyword", &keyword)],
    )?;
    let hash = list(&songs, "data.info")
        .iter()
        .filter_map(|s| {
            let ms = (number(s, "duration") * 1000.0) as u32;
            Some((wanted.score(text(s, "songname")?, text(s, "singername")?, ms)?, text(s, "hash")?))
        })
        .max_by_key(|(score, _)| *score)?
        .1;
    let hits = get_json("https://lyrics.kugou.com/search", &[("ver", "1"), ("man", "yes"), ("client", "pc"), ("hash", hash)])?;
    let hit = list(&hits, "candidates").first()?;
    let answer = get_json(
        "https://lyrics.kugou.com/download",
        &[("fmt", "lrc"), ("charset", "utf8"), ("client", "pc"), ("ver", "1"), ("id", text(hit, "id")?), ("accesskey", text(hit, "accesskey")?)],
    )?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(text(&answer, "content")?).ok()?;
    let lines = parse::lrc(&String::from_utf8_lossy(&bytes));
    // The first lines are credits, "Lyrics by: …".
    let credits = lines.iter().take(30).rposition(|l| l.text.contains([':', '：'])).map_or(0, |i| i + 1);
    let lines: Vec<Line> = lines.into_iter().skip(credits).collect();
    some(with_gaps(lines)).filter(|l| script_fits(&q.title, &q.artist, l))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(words: bool, timed: bool, text: &str) -> Option<Option<Vec<Line>>> {
        let line = |i: u32, t: &str| Line {
            start: if timed { i * 3000 + 1 } else { 0 },
            text: t.into(),
            words: if words { vec![Word { start: 1, end: 2, text: t.into() }] } else { vec![] },
            ..Line::default()
        };
        Some(Some(text.lines().enumerate().map(|(i, t)| line(i as u32, t)).collect()))
    }

    const SONG: &str = "one two three four\nfive six seven eight\nnine ten eleven twelve\nthirteen fourteen\nfifteen sixteen\nseventeen\neighteen";
    const OTHER: &str = "alpha beta gamma delta\nepsilon zeta eta theta\niota kappa lambda mu\nnu xi omicron pi\nrho sigma tau\nupsilon\nphi";

    #[test]
    fn word_times_win_when_the_words_agree() {
        let mut answers = vec![None; SOURCES.len()];
        assert_eq!(choose(&answers, false), None);
        (answers[0], answers[1], answers[2]) = (Some(None), answer(false, true, SONG), Some(None));
        answers[4] = answer(true, true, SONG);
        assert_eq!(choose(&answers, false), None, "a more trusted one may still answer");
        answers[3] = answer(true, true, OTHER);
        assert_eq!(choose(&answers, false), Some(4), "another song's words are passed over");
        answers[4] = Some(None);
        answers[5..].fill(Some(None));
        assert_eq!(choose(&answers, false), Some(1));
    }

    #[test]
    fn late_answers_are_not_waited_for() {
        let mut answers = vec![None; SOURCES.len()];
        answers[2] = answer(false, false, SONG);
        assert_eq!(choose(&answers, true), Some(2));
        answers[6] = answer(false, true, SONG);
        assert_eq!(choose(&answers, true), Some(6));
    }
}
