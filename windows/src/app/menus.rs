//! The menus under a right click and the three dots, and what they do.

use std::rc::Rc;
use std::sync::mpsc::{channel, Sender};

use slint::{ComponentHandle, Image};

use super::ui::{self, MainWindow, MenuItem};
use super::{model, on_ui, work, App};
use crate::model::{Item, Kind, Page, Song};
use crate::pages;
use crate::player::{Msg, Sleep, SleepView};
use crate::store::{self, store, LocalList};
use crate::{innertube, stream, system};

#[derive(Clone, Debug)]
pub enum Act {
    None,
    Next(Vec<Song>),
    Queue(Vec<Song>),
    Radio(Song),
    Like(Song),
    ChooseList(Vec<Song>),
    AddTo(String, String, Vec<Song>),
    NewList(Vec<Song>),
    RemoveFrom(String, Song),
    Page(String),
    Download(Vec<Song>),
    Undownload(Vec<Song>),
    Copy(String),
    ShowFile(String),
    CardNext(Item),
    CardQueue(Item),
    CardDownload(Item),
    CardAddTo(Item),
    Keep(Item, bool),
    DeleteList(String, String),
    RenameList(String, String),
    SleepMenu,
    Sleep(Sleep),
    Floating,
    ReloadLyrics,
}

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        fn icon(name: &str) -> Image {
            let data: &[u8] = match name {
                $($name => include_bytes!(concat!("../../ui/icons/", $name, ".svg")),)*
                _ => return Image::default(),
            };
            Image::load_from_svg_data(data).unwrap_or_default()
        }
    };
}

icons!(
    "next", "queue", "radio", "heart", "heart-fill", "playlist", "add-playlist", "plus", "album", "artist", "download",
    "downloaded", "trash", "link", "folder", "moon", "lyrics", "pin", "check", "close", "loop", "clock", "gear",
);

struct Row {
    title: String,
    icon: &'static str,
    act: Act,
    danger: bool,
    checked: bool,
}

fn row(title: impl Into<String>, icon: &'static str, act: Act) -> Row {
    Row { title: title.into(), icon, act, danger: false, checked: false }
}

fn danger(title: &str, act: Act) -> Row {
    Row { danger: true, ..row(title, "trash", act) }
}

fn line() -> Row {
    row("", "", Act::None)
}

fn link(song: &Song) -> String {
    format!("https://music.youtube.com/watch?v={}", song.id)
}

fn card_link(item: &Item) -> Option<String> {
    let id = item.browse_id.as_deref()?;
    Some(match item.kind {
        Kind::Playlist => format!("https://music.youtube.com/playlist?list={}", id.strip_prefix("VL").unwrap_or(id)),
        _ => format!("https://music.youtube.com/browse/{id}"),
    })
}

/// Fetches songs one after another, away from everything else.
pub fn downloader() -> Sender<Song> {
    let (tx, rx) = channel::<Song>();
    let _ = std::thread::Builder::new().name("downloads".into()).spawn(move || {
        for song in rx {
            system::background_thread();
            let result = stream::download(&song.id, |_| {});
            on_ui(move |app| app.downloaded(song, result));
        }
    });
    tx
}

impl App {
    fn open_menu(self: &Rc<Self>, head: Option<(&str, &str, &str)>, rows: Vec<Row>, x: f32, y: f32) {
        let items = rows.iter().enumerate().map(|(id, row)| MenuItem {
            id: id as i32,
            title: row.title.as_str().into(),
            icon: icon(row.icon),
            danger: row.danger,
            separator: row.title.is_empty(),
            checked: row.checked,
        });
        let items = model(items.collect());
        *self.menu.borrow_mut() = rows.into_iter().map(|r| r.act).collect();
        self.menu_at.set((x, y));
        self.with(|w: &MainWindow| {
            let g = w.global::<ui::App>();
            let (title, subtitle, art) = head.unwrap_or_default();
            g.set_menu_title(title.into());
            g.set_menu_subtitle(subtitle.into());
            g.set_menu_art(art.into());
            g.set_menu_x(x);
            g.set_menu_y(y);
            g.set_menu(items);
            g.set_menu_open(true);
        });
    }

    fn song_rows(&self, song: &Song) -> Vec<Row> {
        let one = vec![song.clone()];
        let liked = self.liked.borrow().contains(&song.id);
        let mut rows = vec![
            row("Play Next", "next", Act::Next(one.clone())),
            row("Add to Queue", "queue", Act::Queue(one.clone())),
        ];
        if !song.is_local() {
            rows.push(row("Start Radio", "radio", Act::Radio(song.clone())));
        }
        rows.push(line());
        rows.push(match liked {
            true => row("Remove Like", "heart-fill", Act::Like(song.clone())),
            false => row("Like", "heart", Act::Like(song.clone())),
        });
        rows.push(row("Add to Playlist…", "add-playlist", Act::ChooseList(one.clone())));
        if let Some(path) = &song.path {
            rows.push(row("Show in Folder", "folder", Act::ShowFile(path.clone())));
        } else if store().is_downloaded(&song.id) {
            rows.push(row("Remove Download", "downloaded", Act::Undownload(one)));
        } else if !self.downloading.borrow().contains(&song.id) {
            rows.push(row("Download", "download", Act::Download(one)));
        }
        rows.push(line());
        if let Some(id) = &song.album_id {
            rows.push(row("Go to Album", "album", Act::Page(format!("album:{id}"))));
        }
        if let Some(id) = &song.artist_id {
            rows.push(row("Go to Artist", "artist", Act::Page(format!("artist:{id}"))));
        }
        if !song.is_local() {
            rows.push(row("Copy Link", "link", Act::Copy(link(song))));
        }
        if rows.last().is_some_and(|r| r.title.is_empty()) {
            rows.pop();
        }
        rows
    }

    fn song_menu(self: &Rc<Self>, song: &Song, rows: Vec<Row>, x: f32, y: f32) {
        let head = (song.title.as_str(), song.artist.as_str(), song.picture.as_deref().unwrap_or_default());
        self.open_menu(Some(head), rows, x, y);
    }

    pub(super) fn row_menu(self: &Rc<Self>, id: i32, x: f32, y: f32) {
        self.with_row(id, |app, song| {
            let mut rows = app.song_rows(&song);
            let owned = app.hero().filter(|h| h.owned && h.kind == Kind::Playlist);
            if let Some(list) = owned.filter(|h| h.id.starts_with("local:") || song.entry_id.is_some()) {
                rows.push(line());
                rows.push(danger("Remove from Playlist", Act::RemoveFrom(list.id, song.clone())));
            }
            app.song_menu(&song, rows, x, y);
        });
    }

    /// The three dots of the song that is playing.
    pub(super) fn playing_menu(self: &Rc<Self>, x: f32, y: f32) {
        let view = self.view.borrow().clone();
        let Some(song) = view.song else { return };
        let mut rows = self.song_rows(&song);
        rows.push(line());
        let sleep = match view.sleep {
            None => "Sleep Timer…".to_owned(),
            Some(SleepView::EndOfSong) => "Sleep Timer: End of Song".into(),
            Some(SleepView::At(at)) => {
                format!("Sleep Timer: {} min", at.saturating_sub(store::now()).div_ceil(60))
            }
        };
        rows.push(row(sleep, "moon", Act::SleepMenu));
        let floating = store::settings().floating.on;
        rows.push(Row { checked: floating, ..row("Floating Lyrics", "pin", Act::Floating) });
        let source = self.lyrics.borrow().found.as_ref().map(|f| f.source.clone());
        if let Some(source) = source {
            rows.push(row(format!("Lyrics by {source}"), "lyrics", Act::ReloadLyrics));
        }
        self.song_menu(&song, rows, x, y);
    }

    pub(super) fn queue_menu(self: &Rc<Self>, index: usize, x: f32, y: f32) {
        let song = self.view.borrow().queue.get(index).cloned();
        if let Some(song) = song {
            let rows = self.song_rows(&song);
            self.song_menu(&song, rows, x, y);
        }
    }

    pub(super) fn card_menu(self: &Rc<Self>, id: i32, x: f32, y: f32) {
        let Some(item) = self.item(id) else { return };
        if let Some(song) = &item.song {
            let rows = self.song_rows(song);
            self.song_menu(song, rows, x, y);
            return;
        }
        let rows = self.item_rows(&item);
        let head = (item.title.as_str(), item.subtitle.as_str(), item.picture.as_deref().unwrap_or_default());
        self.open_menu(Some(head), rows, x, y);
    }

    fn item_rows(&self, item: &Item) -> Vec<Row> {
        let mut rows = Vec::new();
        let local = item.browse_id.as_deref().unwrap_or_default().starts_with("local:");
        if item.kind != Kind::Artist {
            rows.extend([
                row("Play Next", "next", Act::CardNext(item.clone())),
                row("Add to Queue", "queue", Act::CardQueue(item.clone())),
                line(),
                row("Add to Playlist…", "add-playlist", Act::CardAddTo(item.clone())),
                row("Download", "download", Act::CardDownload(item.clone())),
            ]);
        }
        if !local {
            let kept = store().is_saved(item.browse_id.as_deref().unwrap_or_default());
            rows.push(match kept {
                true => row("Remove from Library", "check", Act::Keep(item.clone(), false)),
                false => row("Add to Library", "plus", Act::Keep(item.clone(), true)),
            });
            rows.extend(card_link(item).map(|url| row("Copy Link", "link", Act::Copy(url))));
        }
        rows
    }

    pub(super) fn hero_menu(self: &Rc<Self>, page: Page, x: f32, y: f32) {
        let item = Item {
            title: page.title.clone(),
            subtitle: page.subtitle.clone(),
            picture: page.picture.clone(),
            kind: page.kind,
            browse_id: Some(page.id.clone()),
            ..Item::default()
        };
        let mut rows = self.item_rows(&item);
        if page.owned {
            rows.extend(self.list_rows(&page.id, &page.title));
        }
        self.open_menu(None, rows, x, y);
    }

    fn list_rows(&self, id: &str, title: &str) -> Vec<Row> {
        let mut rows = vec![line()];
        if id.starts_with("local:") {
            rows.push(row("Rename…", "gear", Act::RenameList(id.into(), title.into())));
        }
        rows.push(danger("Delete Playlist…", Act::DeleteList(id.into(), title.into())));
        rows
    }

    pub(super) fn side_menu(self: &Rc<Self>, page: &str, x: f32, y: f32) {
        let item = self.playlists.borrow().iter().find(|p| pages::target(p).as_deref() == Some(page)).cloned();
        let Some(item) = item else { return };
        let mut rows = self.item_rows(&item);
        if let Some(id) = item.browse_id.as_deref().filter(|id| id.starts_with("local:")) {
            rows.extend(self.list_rows(id, &item.title));
        }
        self.open_menu(None, rows, x, y);
    }

    pub(super) fn menu_picked(self: &Rc<Self>, id: i32) {
        let Some(act) = self.menu.borrow().get(id as usize).cloned() else { return };
        let (x, y) = self.menu_at.get();
        match act {
            Act::None => {}
            Act::Next(songs) => self.enqueue(songs, true),
            Act::Queue(songs) => self.enqueue(songs, false),
            Act::Radio(song) => self.player.send(Msg::Radio(song)),
            Act::Like(song) => self.like(&song),
            Act::ChooseList(songs) => self.choose_list(songs, x, y),
            Act::AddTo(list, name, songs) => self.add_to(list, name, songs),
            Act::NewList(songs) => self.new_playlist(songs),
            Act::RemoveFrom(list, song) => self.remove_from(list, song),
            Act::Page(page) => self.go(&page),
            Act::Download(songs) => self.download(songs),
            Act::Undownload(songs) => self.undownload(songs),
            Act::Copy(url) => {
                system::copy(&url);
                self.say("Link copied");
            }
            Act::ShowFile(path) => system::show_file(&path),
            Act::CardNext(item) => self.with_songs_of(item, |app, _, songs| app.enqueue(songs, true)),
            Act::CardQueue(item) => self.with_songs_of(item, |app, _, songs| app.enqueue(songs, false)),
            Act::CardDownload(item) => self.with_songs_of(item, |app, _, songs| app.download(songs)),
            Act::CardAddTo(item) => self.with_songs_of(item, move |app, _, songs| app.choose_list(songs, x, y)),
            Act::Keep(item, on) => {
                self.keep(item, on);
                self.say(if on { "Added to your library" } else { "Removed from your library" });
            }
            Act::DeleteList(id, title) => {
                let text = format!("“{title}” will be gone for good. Its songs stay in your library.");
                self.question("Delete this playlist?", &text, "Delete", None, move |app, _| app.delete_list(id));
            }
            Act::RenameList(id, title) => {
                self.question("Rename playlist", "", "Rename", Some(&title), move |app, name| {
                    let id = id.trim_start_matches("local:");
                    let name = name.trim().to_owned();
                    if !name.is_empty() {
                        app.edit_lists(|lists| {
                            if let Some(list) = lists.iter_mut().find(|l| l.id == id) {
                                list.title = name;
                            }
                        });
                        app.refresh();
                    }
                });
            }
            Act::SleepMenu => {
                let mut rows: Vec<Row> = [15, 30, 45, 60, 90]
                    .map(|m| row(format!("{m} Minutes"), "clock", Act::Sleep(Sleep::Minutes(m))))
                    .into();
                rows.push(row("End of Song", "moon", Act::Sleep(Sleep::EndOfSong)));
                if self.view.borrow().sleep.is_some() {
                    rows.push(line());
                    rows.push(row("Turn Off", "close", Act::Sleep(Sleep::Off)));
                }
                self.open_menu(None, rows, x, y);
            }
            Act::Sleep(sleep) => {
                self.say(&match &sleep {
                    Sleep::Off => "Sleep timer off".to_owned(),
                    Sleep::Minutes(m) => format!("Music stops in {m} minutes"),
                    Sleep::EndOfSong => "Music stops after this song".into(),
                });
                self.player.send(Msg::Sleep(sleep));
            }
            Act::Floating => {
                let on = !store::settings().floating.on;
                self.flip("floating", on);
                self.say(if on { "The lyrics float over other apps when you leave BitChord" } else { "Floating lyrics off" });
            }
            Act::ReloadLyrics => {}
        }
    }

    fn enqueue(self: &Rc<Self>, songs: Vec<Song>, next: bool) {
        self.say(&match (&songs[..], next) {
            ([song], true) => format!("Playing next: {}", song.title),
            ([song], false) => format!("Added to queue: {}", song.title),
            (_, true) => format!("Playing {} songs next", songs.len()),
            (_, false) => format!("{} songs added to queue", songs.len()),
        });
        self.player.send(if next { Msg::PlayNext(songs) } else { Msg::Add(songs) });
    }

    pub(super) fn like(self: &Rc<Self>, song: &Song) {
        let on = !self.liked.borrow().contains(&song.id);
        if on {
            self.liked.borrow_mut().insert(song.id.clone());
        } else {
            self.liked.borrow_mut().remove(&song.id);
        }
        {
            let mut store = store();
            store.library.liked.retain(|s| s.id != song.id);
            if on {
                store.library.liked.push(Song { autoplay: false, entry_id: None, ..song.clone() });
            }
            store.save_library();
        }
        self.refresh_song(&song.id);
        self.push_liked();
        if innertube::signed_in() && !song.is_local() {
            let id = song.id.clone();
            work(
                move || innertube::like(&id, on),
                |app, result| {
                    if let Err(why) = result {
                        app.say(&why.to_string());
                    }
                },
            );
        }
    }

    // ---- Playlists

    fn choose_list(self: &Rc<Self>, songs: Vec<Song>, x: f32, y: f32) {
        let mut rows = vec![row("New Playlist…", "plus", Act::NewList(songs.clone())), line()];
        for list in self.playlists.borrow().iter() {
            let Some(id) = list.browse_id.clone() else { continue };
            // Mixes and liked songs are made by YouTube Music; nothing can be added.
            let fixed = ["VLLM", "VLRD", "VLSE", "RD", "LM"].iter().any(|f| id.starts_with(f));
            if !fixed && (id.starts_with("local:") || songs.iter().all(|s| !s.is_local())) {
                rows.push(row(list.title.clone(), "playlist", Act::AddTo(id, list.title.clone(), songs.clone())));
            }
        }
        rows.truncate(14);
        self.open_menu(None, rows, x, y);
    }

    fn edit_lists(self: &Rc<Self>, change: impl FnOnce(&mut Vec<LocalList>)) {
        {
            let mut store = store();
            change(&mut store.library.lists);
            store.save_library();
        }
        self.load_playlists();
    }

    fn add_to(self: &Rc<Self>, list: String, name: String, songs: Vec<Song>) {
        if let Some(id) = list.strip_prefix("local:") {
            let mut added = 0;
            self.edit_lists(|lists| {
                if let Some(list) = lists.iter_mut().find(|l| l.id == id) {
                    for song in songs {
                        if !list.songs.iter().any(|s| s.id == song.id) {
                            list.songs.push(song);
                            added += 1;
                        }
                    }
                }
            });
            self.say(&if added > 0 { format!("Added to {name}") } else { "Already in the playlist".into() });
            return;
        }
        work(
            move || songs.iter().try_for_each(|s| innertube::add_to_playlist(&list, &s.id)),
            move |app, result| match result {
                Ok(()) => app.say(&format!("Added to {name}")),
                Err(why) => app.say(&why.to_string()),
            },
        );
    }

    pub(super) fn new_playlist(self: &Rc<Self>, songs: Vec<Song>) {
        self.question("New playlist", "", "Create", Some(""), move |app, name| {
            let name = name.trim().to_owned();
            if name.is_empty() {
                return;
            }
            // With an account the playlist belongs there, unless it holds files
            // only this computer has.
            if innertube::signed_in() && songs.iter().all(|s| !s.is_local()) {
                let title = name.clone();
                work(
                    move || innertube::create_playlist(&title, &songs.iter().map(|s| s.id.clone()).collect::<Vec<_>>()),
                    move |app, result| match result {
                        Ok(_) => {
                            app.say(&format!("Created {name}"));
                            app.load_playlists();
                        }
                        Err(why) => app.say(&why.to_string()),
                    },
                );
                return;
            }
            let list = LocalList { id: format!("{:x}", store::now()), title: name.clone(), songs };
            app.edit_lists(|lists| lists.push(list));
            app.say(&format!("Created {name}"));
        });
    }

    fn remove_from(self: &Rc<Self>, list: String, song: Song) {
        if let Some(id) = list.strip_prefix("local:") {
            self.edit_lists(|lists| {
                lists.iter_mut().filter(|l| l.id == id).for_each(|l| l.songs.retain(|s| s.id != song.id))
            });
            self.refresh();
            return;
        }
        let entry = song.entry_id.clone().unwrap_or_default();
        work(
            move || innertube::remove_from_playlist(&list, &entry, &song.id),
            |app, result| match result {
                Ok(()) => app.refresh(),
                Err(why) => app.say(&why.to_string()),
            },
        );
    }

    fn delete_list(self: &Rc<Self>, id: String) {
        let done = |app: &Rc<Self>| {
            app.load_playlists();
            app.visits.borrow_mut().clear();
            app.go("home");
        };
        if let Some(local) = id.strip_prefix("local:") {
            self.edit_lists(|lists| lists.retain(|l| l.id != local));
            done(self);
            return;
        }
        work(
            move || innertube::delete_playlist(&id),
            move |app, result| match result {
                Ok(()) => done(app),
                Err(why) => app.say(&why.to_string()),
            },
        );
    }

    // ---- Downloads

    pub(super) fn download(self: &Rc<Self>, songs: Vec<Song>) {
        let mut count = 0;
        for song in songs {
            let new = !song.is_local() && !store().is_downloaded(&song.id);
            if new && self.downloading.borrow_mut().insert(song.id.clone()) {
                let _ = self.downloads.send(song);
                count += 1;
            }
        }
        self.say(&match count {
            0 => "Already downloaded".to_owned(),
            1 => "Downloading 1 song".into(),
            n => format!("Downloading {n} songs"),
        });
        self.edit_hero(|_| {});
    }

    fn downloaded(self: &Rc<Self>, song: Song, result: Result<(), String>) {
        self.downloading.borrow_mut().remove(&song.id);
        match result {
            Ok(()) => {
                let mut store = store();
                if !store.is_downloaded(&song.id) {
                    store.library.downloads.push(Song { autoplay: false, entry_id: None, ..song.clone() });
                    store.save_library();
                }
            }
            Err(why) => self.say(&format!("Couldn't download “{}”: {why}", song.title)),
        }
        if self.downloading.borrow().is_empty() {
            self.say("Downloads finished");
        }
        self.refresh_song(&song.id);
        self.edit_hero(|_| {});
        if self.page() == "downloads" {
            self.refresh();
        }
    }

    fn undownload(self: &Rc<Self>, songs: Vec<Song>) {
        {
            let mut store = store();
            store.library.downloads.retain(|d| !songs.iter().any(|s| s.id == d.id));
            store.save_library();
        }
        for song in &songs {
            stream::remove_download(&song.id);
            self.refresh_song(&song.id);
        }
        self.edit_hero(|_| {});
        if self.page() == "downloads" {
            self.refresh();
        }
        self.say("Download removed");
    }
}
