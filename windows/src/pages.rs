//! What each page holds. Everything here may block; it runs on workers.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http::{Error, Result};
use crate::innertube;
use crate::model::{clock, Filter, Item, Kind, Mood, Page, Shelf, Song};
use crate::parser;
use crate::store::{self, store, Stats};

#[derive(Clone, Debug)]
pub enum Section {
    Title { text: String, button: String, action: String },
    Heading { title: String, strapline: String, more: Option<Item> },
    Cards(Vec<Item>),
    Columns(Vec<Song>),
    Songs { songs: Vec<Song>, numbered: bool },
    Grid(Vec<Item>),
    Moods(Vec<Mood>),
    /// (name, where it leads, chosen)
    Chips(Vec<(String, String, bool)>),
    Hero(Box<Page>),
    Note { title: String, text: String, button: String, action: String },
    Stats(Vec<(String, u32)>),
    Text(String),
}

/// A page and the token for what comes after it.
#[derive(Clone, Debug, Default)]
pub struct Loaded {
    pub sections: Vec<Section>,
    pub more: Option<String>,
    /// The name a queue started from this page goes by.
    pub context: String,
}

fn title(text: &str) -> Section {
    Section::Title { text: text.into(), button: String::new(), action: String::new() }
}

fn heading(text: &str) -> Section {
    Section::Heading { title: text.into(), strapline: String::new(), more: None }
}

fn note(title: &str, text: &str) -> Section {
    Section::Note { title: title.into(), text: text.into(), button: String::new(), action: String::new() }
}

fn button(title: &str, text: &str, button: &str, action: &str) -> Section {
    Section::Note { title: title.into(), text: text.into(), button: button.into(), action: action.into() }
}

fn song_card(song: &Song) -> Item {
    Item {
        title: song.title.clone(),
        subtitle: song.artist.clone(),
        picture: song.picture.clone(),
        explicit: song.explicit,
        song: Some(song.clone()),
        ..Item::default()
    }
}

/// The page a card opens.
pub fn target(item: &Item) -> Option<String> {
    let id = item.browse_id.as_deref()?;
    if id == "recent" {
        return Some(id.into());
    }
    Some(match item.kind {
        Kind::Album => format!("album:{id}"),
        Kind::Playlist => match id.strip_prefix("local:") {
            Some(local) => format!("local:{local}"),
            None => format!("playlist:{id}"),
        },
        Kind::Artist => format!("artist:{id}"),
        Kind::Other => list_page(id, item.params.as_deref(), &item.title),
    })
}

fn list_page(id: &str, params: Option<&str>, title: &str) -> String {
    format!("list:{id}|{}|{title}", params.unwrap_or_default())
}

fn push_shelf(out: &mut Vec<Section>, shelf: Shelf) {
    if shelf.items.is_empty() {
        return;
    }
    let more = shelf.more_id.map(|id| Item {
        title: shelf.title.clone(),
        kind: Kind::of(&id),
        browse_id: Some(id),
        params: shelf.more_params,
        ..Item::default()
    });
    out.push(Section::Heading { title: shelf.title, strapline: shelf.strapline, more });
    if shelf.rows {
        out.push(Section::Columns(shelf.items.into_iter().filter_map(|i| i.song).collect()));
    } else {
        out.push(Section::Cards(shelf.items));
    }
}

fn shelves(list: Vec<Shelf>) -> Vec<Section> {
    let mut out = Vec::new();
    list.into_iter().for_each(|shelf| push_shelf(&mut out, shelf));
    out
}

pub fn load(page: &str) -> Result<Loaded> {
    let (kind, rest) = page.split_once(':').unwrap_or((page, ""));
    match kind {
        "home" => home(rest),
        "new" => new(),
        "moods" => moods(),
        "list" => list(rest),
        "album" | "playlist" => collection(rest),
        "artist" => artist(rest),
        "local" => local_list(rest),
        "recent" => Ok(recent()),
        "songs" => songs(),
        "albums" => library("Albums", "FEmusic_liked_albums", Kind::Album),
        "artists" => library("Artists", "FEmusic_library_corpus_track_artists", Kind::Artist),
        "downloads" => Ok(downloads()),
        "pc" => Ok(this_pc()),
        "stats" => Ok(stats(rest)),
        _ => Err(Error::Refused("There is no such page.".into())),
    }
}

/// The rest of a page: more shelves, or more songs of its list.
pub fn load_more(page: &str, token: &str) -> Result<Loaded> {
    let ask = || -> Result<Loaded> {
        let answer = innertube::more(token)?;
        if page.starts_with("playlist:") || page == "songs" {
            let (songs, more) = parser::more_songs(&answer);
            let sections = if songs.is_empty() { Vec::new() } else { vec![Section::Songs { songs, numbered: false }] };
            return Ok(Loaded { sections, more, ..Loaded::default() });
        }
        let feed = parser::feed(&answer);
        Ok(Loaded { sections: shelves(feed.shelves), more: feed.more, ..Loaded::default() })
    };
    // Now and then YouTube Music answers with nothing; asked again, it has the page.
    match ask()? {
        empty if empty.sections.is_empty() => ask(),
        page => Ok(page),
    }
}

fn home(params: &str) -> Result<Loaded> {
    let answer = innertube::browse("FEmusic_home", Some(params).filter(|p| !p.is_empty()))?;
    let feed = parser::feed(&answer);
    let mut sections = vec![title("Home")];
    // The answer to a chip has no chips of its own; the page keeps the ones it had.
    let chips = if feed.chips.is_empty() { Vec::new() } else { feed.chips };
    if !chips.is_empty() {
        let chosen = |p: &str| !params.is_empty() && p == params;
        let mut row = vec![("All".to_owned(), "home".to_owned(), params.is_empty())];
        row.extend(chips.into_iter().map(|c| (c.title, format!("home:{}", c.params), chosen(&c.params))));
        sections.push(Section::Chips(row));
    }
    if params.is_empty() {
        let recent = store().recent(16);
        if !recent.is_empty() {
            let more = Some(Item { browse_id: Some("recent".into()), ..Item::default() });
            sections.push(Section::Heading { title: "Recently Played".into(), strapline: String::new(), more });
            sections.push(Section::Columns(recent));
        }
    }
    sections.extend(shelves(feed.shelves));
    Ok(Loaded { sections, more: feed.more, context: "Home".into() })
}

fn new() -> Result<Loaded> {
    // Three pages of YouTube Music make one here; any two may fail.
    let pages: Vec<Result<Value>> = std::thread::scope(|scope| {
        let asked: Vec<_> = ["FEmusic_new_releases", "FEmusic_explore", "FEmusic_charts"]
            .map(|id| scope.spawn(move || innertube::browse(id, None)))
            .into_iter()
            .collect();
        asked.into_iter().map(|t| t.join().unwrap_or(Err(Error::Refused(String::new())))).collect()
    });
    let mut sections = vec![title("New")];
    let mut seen: Vec<String> = Vec::new();
    let mut trouble = None;
    for page in pages {
        match page {
            Ok(answer) => {
                for shelf in parser::feed(&answer).shelves {
                    let name = shelf.title.to_lowercase().replace("new albums & singles", "albums & singles");
                    let video = name.contains("video") || name == "genres";
                    if !name.is_empty() && !video && !seen.contains(&name) {
                        seen.push(name);
                        push_shelf(&mut sections, shelf);
                    }
                }
            }
            Err(why) => trouble = Some(why),
        }
    }
    match trouble {
        Some(why) if sections.len() == 1 => Err(why),
        _ => Ok(Loaded { sections, context: "New".into(), ..Loaded::default() }),
    }
}

fn moods() -> Result<Loaded> {
    let mut sections = vec![title("Moods & Genres")];
    for (name, moods) in parser::moods(&innertube::browse("FEmusic_moods_and_genres", None)?) {
        sections.push(heading(&name));
        sections.push(Section::Moods(moods));
    }
    Ok(Loaded { sections, ..Loaded::default() })
}

pub fn mood_page(mood: &Mood) -> String {
    list_page(&mood.browse_id, mood.params.as_deref(), &mood.title)
}

fn list(rest: &str) -> Result<Loaded> {
    let mut parts = rest.splitn(3, '|');
    let (id, params, name) =
        (parts.next().unwrap_or_default(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    let answer = innertube::browse(id, Some(params).filter(|p| !p.is_empty()))?;
    let feed = parser::feed(&answer);
    let mut sections = vec![title(name)];
    // One nameless shelf is a plain list of everything.
    let single = feed.shelves.len() == 1;
    for shelf in feed.shelves {
        if single && !shelf.rows {
            sections.push(Section::Grid(shelf.items));
        } else if single {
            let songs = shelf.items.into_iter().filter_map(|i| i.song).collect();
            sections.push(Section::Songs { songs, numbered: false });
        } else {
            push_shelf(&mut sections, shelf);
        }
    }
    if sections.len() == 1 {
        sections.push(note("Nothing here yet", ""));
    }
    Ok(Loaded { sections, more: feed.more, context: name.into() })
}

fn collection(id: &str) -> Result<Loaded> {
    // A bare playlist id opens as its page.
    let id = if id.starts_with("PL") || id.starts_with("RD") || id.starts_with("OLAK") || id == "LM" {
        format!("VL{id}")
    } else {
        id.to_owned()
    };
    let answer = innertube::browse(&id, None)?;
    let page = parser::collection(&answer, &id)
        .ok_or_else(|| Error::Refused("YouTube Music has nothing at this address.".into()))?;
    Ok(collection_page(page))
}

fn collection_page(mut page: Page) -> Loaded {
    if page.saved.is_none() || !innertube::signed_in() {
        page.saved = Some(store().is_saved(&page.id));
    }
    let songs = page.songs.clone();
    let numbered = page.kind == Kind::Album;
    let (more, context) = (page.more.clone(), page.title.clone());
    let extra = std::mem::take(&mut page.shelves);
    let minutes = songs.iter().map(|s| s.seconds).sum::<u32>() / 60;
    let mut sections = vec![Section::Hero(Box::new(page))];
    if songs.is_empty() {
        sections.push(note("No songs here", "Songs you add will show up here."));
    } else {
        let count = songs.len();
        sections.push(Section::Songs { songs, numbered });
        if more.is_none() {
            sections.push(Section::Text(format!("{count} songs, {minutes} minutes")));
        }
    }
    sections.extend(shelves(extra));
    Loaded { sections, more, context }
}

fn artist(id: &str) -> Result<Loaded> {
    let mut page = parser::artist(&innertube::browse(id, None)?, id);
    if page.title.trim().is_empty() {
        return Err(Error::Refused("YouTube Music has no page for this artist.".into()));
    }
    if !innertube::signed_in() {
        page.following = Some(store().is_saved(id));
    }
    let songs = std::mem::take(&mut page.songs);
    let extra = std::mem::take(&mut page.shelves);
    let all = page.more.clone();
    let context = page.title.clone();
    page.songs = songs.clone();
    let mut sections = vec![Section::Hero(Box::new(page))];
    if !songs.is_empty() {
        let more = all.map(|id| Item { title: "Songs".into(), kind: Kind::Playlist, browse_id: Some(id), ..Item::default() });
        sections.push(Section::Heading { title: "Top Songs".into(), strapline: String::new(), more });
        sections.push(Section::Songs { songs, numbered: false });
    }
    sections.extend(shelves(extra));
    Ok(Loaded { sections, more: None, context })
}

fn local_list(id: &str) -> Result<Loaded> {
    let list = store().library.lists.iter().find(|l| l.id == id).cloned();
    let list = list.ok_or_else(|| Error::Refused("This playlist was deleted.".into()))?;
    let page = Page {
        id: format!("local:{id}"),
        kind: Kind::Playlist,
        title: list.title,
        subtitle: "On this PC".into(),
        picture: list.songs.iter().find_map(|s| s.picture.clone()),
        songs: list.songs,
        owned: true,
        ..Page::default()
    };
    Ok(collection_page(page))
}

fn recent() -> Loaded {
    let songs = store().recent(200);
    let mut sections = vec![title("Recently Played")];
    sections.push(match songs.is_empty() {
        true => note("Nothing played yet", "Songs you listen to will show up here."),
        false => Section::Songs { songs, numbered: false },
    });
    Loaded { sections, context: "Recently Played".into(), ..Loaded::default() }
}

fn songs() -> Result<Loaded> {
    let mut more = None;
    let songs = if innertube::signed_in() {
        let answer = innertube::browse("VLLM", None)?;
        let page = parser::collection(&answer, "VLLM");
        more = page.as_ref().and_then(|p| p.more.clone());
        page.map(|p| p.songs).unwrap_or_default()
    } else {
        store().library.liked.iter().rev().cloned().collect()
    };
    let mut sections = vec![match songs.is_empty() {
        true => title("Songs"),
        false => Section::Title { text: "Songs".into(), button: "Shuffle".into(), action: "shuffle".into() },
    }];
    sections.push(match songs.is_empty() {
        true => note("No songs yet", "Press the heart on a song to keep it here."),
        false => Section::Songs { songs, numbered: false },
    });
    Ok(Loaded { sections, more, context: "Songs".into() })
}

fn library(name: &str, id: &str, kind: Kind) -> Result<Loaded> {
    let mut items: Vec<Item> = store().library.saved.iter().rev().filter(|i| i.kind == kind).cloned().collect();
    if innertube::signed_in() {
        for item in parser::library(&innertube::browse(id, None)?) {
            if !items.iter().any(|i| i.browse_id == item.browse_id) {
                items.push(item);
            }
        }
    }
    let mut sections = vec![title(name)];
    sections.push(match (items.is_empty(), kind) {
        (false, _) => Section::Grid(items),
        (true, Kind::Artist) => note("No artists yet", "Follow an artist to find them here."),
        (true, _) => note("No albums yet", "Add an album to find it here."),
    });
    Ok(Loaded { sections, context: name.into(), ..Loaded::default() })
}

/// The account's playlists and the ones made on this PC.
pub fn playlists() -> Vec<Item> {
    let (local, saved): (Vec<Item>, Vec<Item>) = {
        let store = store();
        let local = store.library.lists.iter().map(|l| Item {
            title: l.title.clone(),
            picture: l.songs.iter().find_map(|s| s.picture.clone()),
            browse_id: Some(format!("local:{}", l.id)),
            kind: Kind::Playlist,
            ..Item::default()
        });
        (local.collect(), store.library.saved.iter().filter(|i| i.kind == Kind::Playlist).cloned().collect())
    };
    let mut all = local;
    if innertube::signed_in() {
        if let Ok(answer) = innertube::browse("FEmusic_liked_playlists", None) {
            all.extend(parser::library(&answer).into_iter().filter(|i| i.kind == Kind::Playlist));
        }
    }
    for item in saved {
        if !all.iter().any(|i| i.browse_id == item.browse_id) {
            all.push(item);
        }
    }
    all
}

fn downloads() -> Loaded {
    let songs: Vec<Song> = store().library.downloads.iter().rev().cloned().collect();
    let size = store::folder_size(&store::downloads_dir());
    let mut sections = vec![title("Downloads")];
    if songs.is_empty() {
        sections.push(note("No downloads yet", "Downloaded songs play without internet."));
    } else {
        let text = format!("{} songs, {}", songs.len(), megabytes(size));
        sections.push(Section::Songs { songs, numbered: false });
        sections.push(Section::Text(text));
    }
    Loaded { sections, context: "Downloads".into(), ..Loaded::default() }
}

pub fn megabytes(bytes: u64) -> String {
    match bytes as f64 / 1_048_576.0 {
        mb if mb >= 1024.0 => format!("{:.1} GB", mb / 1024.0),
        mb => format!("{mb:.0} MB"),
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Known {
    size: u64,
    changed: u64,
    song: Song,
}

const AUDIO: [&str; 10] = ["mp3", "flac", "m4a", "aac", "ogg", "opus", "wav", "aiff", "aif", "webm"];

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        // The entry's own kind: links are not followed, so nothing loops.
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && depth < 12 => walk(&path, depth + 1, out),
            Ok(kind) if kind.is_file() => {
                let ending = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                if AUDIO.contains(&ending.as_str()) {
                    out.push(path);
                }
            }
            _ => {}
        }
    }
}

/// Every song in the chosen folders. Tags are read once per file.
pub fn scan(folders: &[PathBuf]) -> Vec<Song> {
    let index = store::data_dir().join("this-pc.json");
    let mut known: BTreeMap<String, Known> =
        fs::read(&index).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut files = Vec::new();
    folders.iter().for_each(|dir| walk(dir, 0, &mut files));
    let mut fresh = BTreeMap::new();
    let mut changed = false;
    for file in files {
        let Ok(meta) = fs::metadata(&file) else { continue };
        let stamp = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        let path = file.to_string_lossy().into_owned();
        let kept = known.remove(&path).filter(|k| k.size == meta.len() && k.changed == stamp);
        changed |= kept.is_none();
        let entry = kept.unwrap_or_else(|| Known { size: meta.len(), changed: stamp, song: read_tags(&file, &path) });
        fresh.insert(path, entry);
    }
    if changed || !known.is_empty() {
        let _ = fs::create_dir_all(store::data_dir());
        let _ = fs::write(&index, serde_json::to_vec(&fresh).unwrap_or_default());
    }
    let mut songs: Vec<Song> = fresh.into_values().map(|k| k.song).collect();
    songs.sort_by_key(|s| (s.title.to_lowercase(), s.artist.to_lowercase()));
    songs
}

fn read_tags(file: &Path, path: &str) -> Song {
    let tags = native_core::read_track_metadata_summary(path.to_owned());
    let name = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let text = |value: Option<String>| value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    Song {
        id: format!("file:{path}"),
        title: text(tags.as_ref().map(|t| t.title.clone())).unwrap_or(name),
        artist: text(tags.as_ref().map(|t| t.artist.clone())).unwrap_or_else(|| "Unknown artist".into()),
        album: text(tags.as_ref().map(|t| t.album.clone())),
        seconds: tags.map(|t| t.duration_seconds.round() as u32).unwrap_or(0),
        picture: Some(format!("file:{path}")),
        path: Some(path.to_owned()),
        ..Song::default()
    }
}

fn this_pc() -> Loaded {
    let folders = store().settings.music_folders.clone();
    let mut sections = vec![title("This PC")];
    if folders.is_empty() {
        sections.push(button("Your own music files", "Pick a folder and its songs show up here.", "Add Folder", "add-folder"));
        return Loaded { sections, ..Loaded::default() };
    }
    let songs = scan(&folders);
    sections.push(match songs.is_empty() {
        true => button("No songs in your folders", "Add another folder, or put some music in these.", "Add Folder", "add-folder"),
        false => Section::Songs { songs, numbered: false },
    });
    Loaded { sections, context: "This PC".into(), ..Loaded::default() }
}

const DAY: u64 = 86_400;

fn stats(range: &str) -> Loaded {
    let ranges = [("", "Last 4 Weeks", 28 * DAY), ("year", "Last 12 Months", 365 * DAY), ("all", "All Time", u64::MAX)];
    let span = ranges.iter().find(|r| r.0 == range).unwrap_or(&ranges[0]).2;
    let stats: Stats = store().stats(store::now().saturating_sub(span));
    let page = |key: &str| if key.is_empty() { "stats".to_owned() } else { format!("stats:{key}") };
    let mut sections = vec![
        title("Statistics"),
        Section::Chips(ranges.iter().map(|r| (r.1.to_owned(), page(r.0), r.0 == range)).collect()),
    ];
    if stats.plays == 0 {
        sections.push(note("Nothing to count yet", "Listen to some music and come back."));
        return Loaded { sections, ..Loaded::default() };
    }
    let plural = |n: u64, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
    sections.push(Section::Stats(vec![
        (plural(stats.seconds.div_ceil(60), "minute"), 0xfffa_2d57),
        (plural(stats.plays as u64, "play"), 0xff7a_5cff),
        (plural(stats.artists as u64, "artist"), 0xff1f_9bff),
    ]));
    sections.push(heading("Top Artists"));
    let cards = stats.top_artists.into_iter().map(|(plays, name, song)| Item {
        title: name,
        subtitle: plural(plays as u64, "play"),
        picture: song.picture,
        kind: Kind::Artist,
        browse_id: song.artist_id,
        ..Item::default()
    });
    sections.push(Section::Cards(cards.collect()));
    sections.push(heading("Top Songs"));
    let songs = stats.top_songs.into_iter().map(|(_, song)| song).collect();
    sections.push(Section::Songs { songs, numbered: true });
    Loaded { sections, context: "Your Top Songs".into(), ..Loaded::default() }
}

fn ask_search(query: &str, filter: Filter, typing: bool) -> Result<(Option<Item>, Vec<Item>)> {
    let ask = if typing { innertube::search_typing } else { innertube::search };
    Ok(parser::search(&ask(query, filter.params())?))
}

fn results(query: &str, sections: Vec<Section>) -> Loaded {
    Loaded { sections, context: format!("“{query}”"), ..Loaded::default() }
}

/// Search results of one kind.
pub fn search(query: &str, filter: Filter, typing: bool) -> Result<Loaded> {
    let (_, rows) = ask_search(query, filter, typing)?;
    let sections = match (rows.is_empty(), filter) {
        (true, _) => vec![note("No results", "Try different words.")],
        (false, Filter::Songs) => {
            vec![Section::Songs { songs: rows.into_iter().filter_map(|r| r.song).collect(), numbered: false }]
        }
        _ => vec![Section::Grid(rows.into_iter().filter(|r| r.song.is_none()).collect())],
    };
    Ok(results(query, sections))
}

/// The two answers a mixed search is made of. They are asked for apart, so the
/// songs show without waiting for the rest.
#[derive(Clone, Default)]
pub struct Mixed {
    pub songs: Option<Vec<Song>>,
    pub rest: Option<(Option<Item>, Vec<Item>)>,
}

impl Mixed {
    pub fn ask_songs(query: &str, typing: bool) -> Result<Vec<Song>> {
        Ok(ask_search(query, Filter::Songs, typing)?.1.into_iter().filter_map(|r| r.song).collect())
    }

    pub fn ask_rest(query: &str, typing: bool) -> Result<(Option<Item>, Vec<Item>)> {
        ask_search(query, Filter::All, typing)
    }

    /// The page as far as it is known. Songs come first.
    pub fn page(&self, query: &str) -> Loaded {
        let (top, rows) = self.rest.clone().unwrap_or_default();
        let mut sections = arrange(top, rows, self.songs.clone().unwrap_or_default());
        if sections.is_empty() && self.songs.is_some() && self.rest.is_some() {
            sections.push(note("No results", "Try different words."));
        }
        results(query, sections)
    }
}

fn arrange(top: Option<Item>, rows: Vec<Item>, songs: Vec<Song>) -> Vec<Section> {
    let mut first: Vec<Song> = top.iter().filter_map(|t| t.song.clone()).collect();
    for song in songs.into_iter().chain(rows.iter().filter_map(|r| r.song.clone())) {
        if !first.iter().any(|s| s.id == song.id) {
            first.push(song);
        }
    }
    first.truncate(8);
    let mut sections = Vec::new();
    if !first.is_empty() {
        sections.push(heading("Songs"));
        sections.push(Section::Songs { songs: first, numbered: false });
    }
    let pages: Vec<Item> = top.into_iter().chain(rows).filter(|r| r.song.is_none()).collect();
    for (kind, name) in [(Kind::Artist, "Artists"), (Kind::Album, "Albums"), (Kind::Playlist, "Playlists")] {
        let cards: Vec<Item> = pages.iter().filter(|p| p.kind == kind).cloned().collect();
        if !cards.is_empty() {
            sections.push(heading(name));
            sections.push(Section::Cards(cards));
        }
    }
    sections
}

/// Every song of a card's page, for playing or downloading it without opening it.
pub fn songs_of(item: &Item) -> Result<(String, Vec<Song>)> {
    if let Some(song) = &item.song {
        return Ok((song.title.clone(), vec![song.clone()]));
    }
    let page = target(item).ok_or_else(|| Error::Refused("There is nothing to play here.".into()))?;
    let loaded = load(&page)?;
    let mut songs = songs_in(&loaded.sections);
    let mut more = loaded.more;
    while let Some(token) = more.take().filter(|_| songs.len() < 1000) {
        let next = load_more(&page, &token)?;
        songs.extend(songs_in(&next.sections));
        more = next.more;
    }
    Ok((loaded.context, songs))
}

pub fn songs_in(sections: &[Section]) -> Vec<Song> {
    sections
        .iter()
        .filter_map(|s| match s {
            Section::Songs { songs, .. } => Some(songs.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

pub fn length(song: &Song) -> String {
    if song.seconds > 0 { clock(song.seconds as f64) } else { String::new() }
}

pub fn as_card(song: &Song) -> Item {
    song_card(song)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songs_lead_the_results() {
        let song = |id: &str| Song { id: id.into(), title: id.into(), ..Song::default() };
        let page = |kind, id: &str| Item { kind, title: id.into(), browse_id: Some(id.into()), ..Item::default() };
        let rows = vec![page(Kind::Album, "al"), song_card(&song("b")), page(Kind::Artist, "ar")];
        let out = arrange(Some(song_card(&song("a"))), rows, vec![song("b"), song("c")]);
        let Section::Songs { songs, .. } = &out[1] else { panic!("{out:?}") };
        assert_eq!(songs.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        let names: Vec<&str> = out
            .iter()
            .filter_map(|s| match s {
                Section::Heading { title, .. } => Some(title.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["Songs", "Artists", "Albums"]);
    }

    #[test]
    fn cards_know_their_page() {
        let item = |kind, id: &str| Item { kind, browse_id: Some(id.into()), title: "T".into(), ..Item::default() };
        assert_eq!(target(&item(Kind::Album, "MPREb_1")).unwrap(), "album:MPREb_1");
        assert_eq!(target(&item(Kind::Playlist, "local:7")).unwrap(), "local:7");
        assert_eq!(target(&item(Kind::Other, "FEx")).unwrap(), "list:FEx||T");
    }
}
