//! Whether a provider's lyrics belong to the song that is playing.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;

use super::Line;

/// A title without the credits and labels uploads add to it.
pub fn title(raw: &str, artist: &str) -> String {
    static NOISE: OnceLock<Vec<Regex>> = OnceLock::new();
    let noise = NOISE.get_or_init(|| {
        const OPEN: &str = r"[(\[（【「『〈《〔]";
        const CLOSE: &str = r"[)\]）】」』〉》〕]";
        [
            format!(r"(?i)\s*{OPEN}\s*(feat|ft|featuring|with)\b[^)\]）】」』〉》〕]*{CLOSE}"),
            r"(?i)\s+(feat|ft|featuring)\.?\s+.*$".into(),
            format!(
                r"(?i)\s*{OPEN}\s*(official\s*)?(music\s*)?(video|audio|visuali[sz]er|lyrics?\s*video|lyrics?|m/?v|hd|hq|4k|full\s*song|official)\s*{CLOSE}"
            ),
        ]
        .iter()
        .map(|p| Regex::new(p).expect("a valid pattern"))
        .collect()
    });
    let mut name = raw.to_owned();
    for pattern in noise {
        name = pattern.replace_all(&name, " ").into_owned();
    }
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = name.trim_end_matches([',', '-', '–', '—']).trim();
    // "Artist - Title" uploads.
    for prefix in [artist, artist.split(", ").next().unwrap_or_default()] {
        let head = name.get(..prefix.len()).filter(|_| !prefix.is_empty());
        if head.is_some_and(|h| h.eq_ignore_ascii_case(prefix)) {
            let rest = name[prefix.len()..].trim_start();
            if let Some(rest) = rest.strip_prefix(['-', '–', '—', ':', '|', '·']).map(str::trim) {
                if !rest.is_empty() {
                    return rest.to_owned();
                }
            }
        }
    }
    if name.is_empty() { raw.trim().to_owned() } else { name.to_owned() }
}

pub fn artist(raw: &str) -> String {
    raw.trim_end_matches(" - Topic").trim().to_owned()
}

fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

fn alike(a: &[String], b: &[String]) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let (a, b): (HashSet<_>, HashSet<_>) = (a.iter().collect(), b.iter().collect());
    a.intersection(&b).count() as f64 / a.union(&b).count() as f64 >= 0.85
}

fn artists(raw: &str) -> HashSet<String> {
    static SPLIT: OnceLock<Regex> = OnceLock::new();
    let split = SPLIT.get_or_init(|| {
        Regex::new(r"(?i)\s*(?:,|，|、|&|;|\s+feat(?:uring)?\.?\s+|\s+ft\.?\s+|\s+with\s+|\s+x\s+)\s*").expect("a valid pattern")
    });
    split
        .split(&artist(raw))
        .map(|part| tokens(part).into_iter().filter(|w| !matches!(w.as_str(), "a" | "an" | "the")).collect::<String>())
        .filter(|p| !p.is_empty())
        .collect()
}

pub struct Wanted<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub ms: u32,
}

impl Wanted<'_> {
    /// How well a candidate fits; `None` when it is another song.
    pub fn score(&self, title: &str, artist: &str, ms: u32) -> Option<u32> {
        let (want, have) = (tokens(self.title), tokens(&self::title(title, artist)));
        let same = want.concat() == have.concat();
        if !same && !alike(&want, &have) {
            return None;
        }
        if !self.artist.is_empty() {
            let (want, have) = (artists(self.artist), artists(artist));
            if want.is_disjoint(&have) && !alike(&tokens(self.artist), &tokens(artist)) {
                return None;
            }
        }
        let apart = if self.ms > 0 && ms > 0 { self.ms.abs_diff(ms) } else { 6_000 };
        if apart > 12_000 {
            return None;
        }
        let close = match apart {
            0..=2_000 => 20,
            2_001..=6_000 => 12,
            _ => 4,
        };
        Some(if same { 100 } else { 80 } + close)
    }
}

/// Lyrics that stop halfway or run far past the end belong to another version.
pub fn plausible(lines: &[Line], ms: u32) -> bool {
    if ms < 60_000 || lines.len() < 3 {
        return true;
    }
    let end = lines.iter().map(|l| l.end(Some(l.start))).max().unwrap_or(0);
    if !super::is_synced(lines) {
        return true;
    }
    end <= ms + 45_000 && !(end < ms / 2 && ms - end > 90_000)
}

/// Whether two sets of lyrics are the same words.
pub fn agree(a: &[Line], b: &[Line]) -> bool {
    let words = |lines: &[Line]| -> HashSet<String> {
        lines
            .iter()
            .flat_map(|l| tokens(&l.text).into_iter().chain(l.backing.iter().flat_map(|b| tokens(&b.text))))
            .collect()
    };
    let (a, b) = (words(a), words(b));
    let shared = a.intersection(&b).count() as f64;
    let smaller = a.len().min(b.len());
    smaller >= 12 && shared / a.union(&b).count() as f64 >= 0.55 && shared / smaller as f64 >= 0.78
}

/// Guards against lyrics in Chinese or Japanese for a song that is not.
pub fn script_fits(title: &str, artist: &str, lines: &[Line]) -> bool {
    let eastern = |c: char| {
        matches!(c, '\u{1100}'..='\u{11FF}' | '\u{3040}'..='\u{30FF}' | '\u{3130}'..='\u{318F}'
            | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}')
    };
    if title.chars().chain(artist.chars()).any(eastern) {
        return true;
    }
    let letters: Vec<char> = lines.iter().flat_map(|l| l.text.chars()).filter(|c| c.is_alphabetic()).collect();
    letters.is_empty() || (letters.iter().filter(|c| eastern(**c)).count() as f64 / letters.len() as f64) < 0.3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_lose_their_labels() {
        assert_eq!(title("Hello (Official Music Video)", "Adele"), "Hello");
        assert_eq!(title("Adele - Hello", "Adele"), "Hello");
        assert_eq!(title("Stay (feat. Mikky Ekko)", "Rihanna"), "Stay");
        assert_eq!(title("7 rings", "Ariana Grande"), "7 rings");
        assert_eq!(title("Hello [Live]", "Adele"), "Hello [Live]");
    }

    #[test]
    fn only_the_same_song_scores() {
        let wanted = Wanted { title: "Hello", artist: "Adele", ms: 295_000 };
        assert_eq!(wanted.score("Hello", "Adele", 296_000), Some(120));
        assert_eq!(wanted.score("Hello", "Lionel Richie", 251_000), None);
        assert_eq!(wanted.score("Hello", "Adele", 200_000), None);
        assert_eq!(wanted.score("Someone Like You", "Adele", 295_000), None);
        let duo = Wanted { title: "Shallow", artist: "Lady Gaga, Bradley Cooper", ms: 0 };
        assert!(duo.score("Shallow", "Bradley Cooper & Lady Gaga", 215_000).is_some());
    }
}
