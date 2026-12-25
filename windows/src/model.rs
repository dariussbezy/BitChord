//! What the app knows about songs, albums and pages.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Song {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub picture: Option<String>,
    pub seconds: u32,
    pub artist_id: Option<String>,
    pub album_id: Option<String>,
    pub album: Option<String>,
    pub video: bool,
    pub explicit: bool,
    /// This row's own id inside a playlist, needed to move or remove it.
    pub entry_id: Option<String>,
    /// A file on this computer.
    pub path: Option<String>,
    /// Added by Autoplay, not by the listener.
    pub autoplay: bool,
}

impl Song {
    pub fn is_local(&self) -> bool {
        self.id.starts_with("file:")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Album,
    Artist,
    Playlist,
    #[default]
    Other,
}

impl Kind {
    pub fn of(browse_id: &str) -> Kind {
        match browse_id {
            id if id.starts_with("UC") || id.starts_with("MPLAUC") => Kind::Artist,
            id if id.starts_with("MPREb") || id.starts_with("OLAK") => Kind::Album,
            id if id.starts_with("VL") || id.starts_with("PL") => Kind::Playlist,
            _ => Kind::Other,
        }
    }

    pub fn of_page(page_type: &str, browse_id: &str) -> Kind {
        match page_type {
            p if p.contains("ALBUM") => Kind::Album,
            p if p.contains("ARTIST") => Kind::Artist,
            p if p.contains("PLAYLIST") => Kind::Playlist,
            _ => Kind::of(browse_id),
        }
    }
}

/// One card or row on a page: a song to play or a page to open.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub title: String,
    pub subtitle: String,
    pub picture: Option<String>,
    pub song: Option<Song>,
    pub browse_id: Option<String>,
    pub params: Option<String>,
    pub kind: Kind,
    pub explicit: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shelf {
    pub title: String,
    pub strapline: String,
    pub items: Vec<Item>,
    /// Rows of songs instead of cards.
    pub rows: bool,
    pub more_id: Option<String>,
    pub more_params: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Chip {
    pub title: String,
    pub params: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Feed {
    pub shelves: Vec<Shelf>,
    pub chips: Vec<Chip>,
    pub more: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Mood {
    pub title: String,
    pub browse_id: String,
    pub params: Option<String>,
    pub color: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub subtitle: String,
    pub detail: String,
    pub about: Option<String>,
    pub picture: Option<String>,
    pub songs: Vec<Song>,
    pub shelves: Vec<Shelf>,
    pub more: Option<String>,
    /// The playlist to like when the whole page is added to the library.
    pub library_id: Option<String>,
    pub saved: Option<bool>,
    pub channel_id: Option<String>,
    pub following: Option<bool>,
    pub owned: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    pub email: String,
    pub picture: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Songs,
    Albums,
    Artists,
    Playlists,
}

impl Filter {
    pub fn params(self) -> Option<&'static str> {
        match self {
            Filter::All => None,
            Filter::Songs => Some("EgWKAQIIAWoKEAkQChAFEAMQBA=="),
            Filter::Albums => Some("EgWKAQIYAWoKEAkQChAFEAMQBA=="),
            Filter::Artists => Some("EgWKAQIgAWoKEAkQChAFEAMQBA=="),
            Filter::Playlists => Some("EgWKAQIoAWoKEAkQChAFEAMQBA=="),
        }
    }
}

/// "3:07" or "1:02:03" in seconds; 0 when it is anything else.
pub fn seconds_of(text: &str) -> u32 {
    let parts: Option<Vec<u32>> = text.trim().split(':').map(|p| p.parse().ok()).collect();
    match parts.as_deref() {
        Some([m, s]) => m * 60 + s,
        Some([h, m, s]) => h * 3600 + m * 60 + s,
        _ => 0,
    }
}

pub fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    match total / 3600 {
        0 => format!("{}:{:02}", total / 60, total % 60),
        h => format!("{h}:{:02}:{:02}", total / 60 % 60, total % 60),
    }
}

/// The same picture asked for at `px` pixels, where the host can resize.
pub fn sized(url: &str, px: u32) -> String {
    if let Some(cut) = url.rfind("=w").filter(|_| url.contains("googleusercontent.com") || url.contains("ggpht.com")) {
        return format!("{}=w{px}-h{px}-l90-rj", &url[..cut]);
    }
    if let Some(cut) = url.rfind("=s").filter(|_| url.contains("googleusercontent.com") || url.contains("ggpht.com")) {
        return format!("{}=s{px}", &url[..cut]);
    }
    url.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(seconds_of("3:07"), 187);
        assert_eq!(seconds_of("1:00:01"), 3601);
        assert_eq!(seconds_of("Album"), 0);
        assert_eq!(clock(187.9), "3:07");
        assert_eq!(clock(3601.0), "1:00:01");
    }

    #[test]
    fn pictures_grow() {
        assert_eq!(
            sized("https://lh3.googleusercontent.com/abc=w60-h60-l90-rj", 544),
            "https://lh3.googleusercontent.com/abc=w544-h544-l90-rj"
        );
        assert_eq!(sized("https://i.ytimg.com/vi/x/hq.jpg", 544), "https://i.ytimg.com/vi/x/hq.jpg");
    }
}
