//! Everything kept on this computer: settings, library, history and files.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::innertube::Session;
use crate::model::{Account, Item, Song};

fn base(variable: &str) -> PathBuf {
    if let Some(dir) = std::env::var_os("BITCHORD_HOME") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os(variable).or_else(|| std::env::var_os("HOME")).map(PathBuf::from);
    home.unwrap_or_else(std::env::temp_dir).join("BitChord")
}

pub fn data_dir() -> PathBuf {
    base("APPDATA").join("data")
}

pub fn cache_dir() -> PathBuf {
    base("LOCALAPPDATA").join("cache")
}

pub fn downloads_dir() -> PathBuf {
    base("LOCALAPPDATA").join("downloads")
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn load<T: DeserializeOwned + Default>(name: &str) -> T {
    let read = |path: PathBuf| serde_json::from_slice(&fs::read(path).ok()?).ok();
    let path = data_dir().join(name);
    read(path.clone()).or_else(|| read(path.with_extension("bak"))).unwrap_or_default()
}

/// Written beside and renamed over, so a crash never leaves half a file.
fn save<T: Serialize>(name: &str, value: &T) {
    let path = data_dir().join(name);
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(data_dir())?;
        let fresh = path.with_extension("new");
        fs::write(&fresh, serde_json::to_vec(value)?)?;
        if path.exists() {
            let _ = fs::copy(&path, path.with_extension("bak"));
        }
        fs::rename(&fresh, &path)
    };
    if let Err(why) = write() {
        eprintln!("could not save {name}: {why}");
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    #[default]
    High,
    Saver,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub volume: f32,
    pub quality: Quality,
    pub automix: bool,
    /// Seconds of plain crossfade when Automix is off; 0 is gapless.
    pub crossfade: u32,
    pub autoplay: bool,
    pub normalize: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub speed: f32,
    pub skip_silence: bool,
    pub eq_on: bool,
    pub eq_preset: String,
    /// The seven bands, in dB.
    pub eq: [f32; 7],
    pub balance: f32,
    pub usb_dac: bool,
    pub game_mode: bool,
    pub close_to_tray: bool,
    pub lyrics_size: u32,
    pub floating: Floating,
    pub music_folders: Vec<PathBuf>,
    pub cache_mb: u64,
    pub region: Option<String>,
    pub searches: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 1.0,
            quality: Quality::High,
            automix: true,
            crossfade: 0,
            autoplay: true,
            normalize: true,
            shuffle: false,
            repeat: Repeat::Off,
            speed: 1.0,
            skip_silence: false,
            eq_on: false,
            eq_preset: "Flat".into(),
            eq: [0.0; 7],
            balance: 0.0,
            usb_dac: false,
            game_mode: true,
            close_to_tray: true,
            lyrics_size: 34,
            floating: Floating::default(),
            music_folders: Vec::new(),
            cache_mb: 1024,
            region: None,
            searches: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Floating {
    pub on: bool,
    pub place: Option<(i32, i32)>,
}

/// A playlist made here, without an account.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalList {
    pub id: String,
    pub title: String,
    pub songs: Vec<Song>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub liked: Vec<Song>,
    pub saved: Vec<Item>,
    pub lists: Vec<LocalList>,
    pub downloads: Vec<Song>,
}

/// One listen, counted once a song has been heard for half a minute.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Play {
    pub song: Song,
    pub at: u64,
    pub seconds: u32,
}

/// What was playing when the app closed.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Resume {
    pub queue: Vec<Song>,
    pub index: usize,
    pub position: f64,
    pub context: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Login {
    pub session: Session,
    pub account: Option<Account>,
}

pub struct Store {
    pub settings: Settings,
    pub library: Library,
    pub history: Vec<Play>,
    pub resume: Resume,
    pub login: Login,
}

const HISTORY_KEPT: usize = 20_000;

impl Store {
    fn open() -> Self {
        let mut settings: Settings = load("settings.json");
        settings.volume = settings.volume.clamp(0.0, 1.0);
        settings.speed = settings.speed.clamp(0.5, 2.0);
        settings.crossfade = settings.crossfade.min(12);
        Self {
            settings,
            library: load("library.json"),
            history: load("history.json"),
            resume: load("resume.json"),
            login: load_login(),
        }
    }

    pub fn save_settings(&self) {
        save("settings.json", &self.settings);
    }

    pub fn save_library(&self) {
        save("library.json", &self.library);
    }

    pub fn save_resume(&self) {
        save("resume.json", &self.resume);
    }

    pub fn save_login(&self) {
        save_login(&self.login);
    }

    pub fn add_play(&mut self, play: Play) {
        self.history.push(play);
        let extra = self.history.len().saturating_sub(HISTORY_KEPT);
        self.history.drain(..extra);
        save("history.json", &self.history);
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        save("history.json", &self.history);
    }

    pub fn is_liked(&self, id: &str) -> bool {
        self.library.liked.iter().any(|s| s.id == id)
    }

    pub fn is_downloaded(&self, id: &str) -> bool {
        self.library.downloads.iter().any(|s| s.id == id)
    }

    pub fn is_saved(&self, browse_id: &str) -> bool {
        self.library.saved.iter().any(|i| i.browse_id.as_deref() == Some(browse_id))
    }

    pub fn note_search(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() {
            return;
        }
        self.settings.searches.retain(|q| !q.eq_ignore_ascii_case(query));
        self.settings.searches.insert(0, query.to_owned());
        self.settings.searches.truncate(12);
        self.save_settings();
    }

    /// Songs heard lately, newest first, each once.
    pub fn recent(&self, count: usize) -> Vec<Song> {
        let mut seen = HashSet::new();
        self.history.iter().rev().filter(|p| seen.insert(&p.song.id)).take(count).map(|p| p.song.clone()).collect()
    }

    pub fn stats(&self, since: u64) -> Stats {
        let mut stats = Stats::default();
        let mut songs: HashMap<&str, (u32, &Song)> = HashMap::new();
        let mut artists: HashMap<&str, (u32, &Song)> = HashMap::new();
        for play in self.history.iter().filter(|p| p.at >= since) {
            stats.plays += 1;
            stats.seconds += play.seconds as u64;
            songs.entry(&play.song.id).or_insert((0, &play.song)).0 += 1;
            // The first credited artist is the one a listener means.
            let artist = play.song.artist.split(", ").next().unwrap_or_default();
            artists.entry(artist).or_insert((0, &play.song)).0 += 1;
        }
        stats.artists = artists.len();
        let mut top: Vec<_> = songs.into_values().collect();
        top.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
        stats.top_songs = top.into_iter().take(20).map(|(n, s)| (n, s.clone())).collect();
        let mut top: Vec<_> = artists.into_iter().map(|(name, (n, song))| (n, name.to_owned(), song.clone())).collect();
        top.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        top.truncate(10);
        stats.top_artists = top;
        stats
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub plays: usize,
    pub seconds: u64,
    pub artists: usize,
    pub top_songs: Vec<(u32, Song)>,
    pub top_artists: Vec<(u32, String, Song)>,
}

pub fn store() -> std::sync::MutexGuard<'static, Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(Store::open())).lock().unwrap_or_else(|e| e.into_inner())
}

pub fn settings() -> Settings {
    store().settings.clone()
}

pub fn edit_settings(change: impl FnOnce(&mut Settings)) {
    let mut store = store();
    change(&mut store.settings);
    store.save_settings();
}

const LOGIN: &str = "login.bin";

/// The account cookie is a key to the account, so Windows encrypts it for this
/// user alone.
fn save_login(login: &Login) {
    let path = data_dir().join(LOGIN);
    if login.session.cookie.is_none() {
        let _ = fs::remove_file(path);
        return;
    }
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(data_dir())?;
        fs::write(&path, crate::system::protect(&serde_json::to_vec(login)?)?)
    };
    if let Err(why) = write() {
        eprintln!("could not keep the sign-in: {why}");
    }
}

fn load_login() -> Login {
    let read = || serde_json::from_slice(&crate::system::unprotect(&fs::read(data_dir().join(LOGIN)).ok()?).ok()?).ok();
    read().unwrap_or_default()
}

/// Notes kept beside a song; `.complete` is touched whenever the song is used.
const NOTES: [&str; 3] = ["complete", "info", "grow"];

/// Deletes the least recently used files until the folder fits `limit` bytes.
pub fn trim(dir: &Path, limit: u64, keep: &[String]) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let beside = |path: &Path, note: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{note}"));
        PathBuf::from(name)
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let (meta, path) = (e.metadata().ok().filter(|m| m.is_file())?, e.path());
            let note = path.extension().is_some_and(|x| NOTES.iter().any(|n| x == *n));
            if note && path.with_extension("").exists() {
                return None;
            }
            // The song's own date must stay: what Automix knows of it is filed
            // under that date.
            let used = fs::metadata(beside(&path, "complete")).and_then(|m| m.modified());
            Some((used.or_else(|_| meta.modified()).ok()?, meta.len(), path))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, size, path) in files {
        if total <= limit {
            break;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if keep.iter().any(|k| name.starts_with(k.as_str())) {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            total -= size;
            NOTES.iter().for_each(|note| drop(fs::remove_file(beside(&path, note))));
        }
    }
}

pub fn folder_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    entries.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(id: &str, artist: &str, at: u64) -> Play {
        let song = Song { id: id.into(), title: id.into(), artist: artist.into(), ..Song::default() };
        Play { song, at, seconds: 60 }
    }

    #[test]
    fn statistics_count_what_was_heard() {
        let store = Store {
            settings: Settings::default(),
            library: Library::default(),
            history: vec![play("a", "X, Y", 10), play("b", "Z", 20), play("a", "X, Y", 30), play("a", "X", 40)],
            resume: Resume::default(),
            login: Login::default(),
        };
        let stats = store.stats(15);
        assert_eq!((stats.plays, stats.seconds, stats.artists), (3, 180, 2));
        assert_eq!((stats.top_songs[0].0, stats.top_songs[0].1.id.as_str()), (2, "a"));
        assert_eq!(stats.top_artists[0].1, "X");
        assert_eq!(store.recent(5).iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn trimming_drops_the_oldest_first() {
        let dir = std::env::temp_dir().join(format!("bitchord-trim-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (i, name) in ["old", "kept", "new"].iter().enumerate() {
            fs::write(dir.join(name), vec![0; 100]).unwrap();
            let file = fs::File::options().write(true).open(dir.join(name)).unwrap();
            file.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1000 * (i as u64 + 1))).unwrap();
        }
        trim(&dir, 200, &["kept".into()]);
        assert!(!dir.join("old").exists() && dir.join("kept").exists() && dir.join("new").exists());
        // Used lately, though its own date is old; its note goes with it.
        fs::write(dir.join("used"), vec![0; 100]).unwrap();
        fs::File::options().write(true).open(dir.join("used")).unwrap().set_modified(UNIX_EPOCH).unwrap();
        fs::write(dir.join("used.complete"), "").unwrap();
        trim(&dir, 200, &["kept".into()]);
        assert!(dir.join("used").exists() && !dir.join("new").exists());
        trim(&dir, 0, &["kept".into()]);
        assert!(dir.join("kept").exists() && !dir.join("used").exists() && !dir.join("used.complete").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
