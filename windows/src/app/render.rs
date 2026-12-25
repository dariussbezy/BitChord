//! Turns a page's sections into the rows on screen.

use std::collections::HashSet;
use std::rc::Rc;

use slint::{Color, Model};

use super::ui::*;
use super::{model, text, App};
use crate::model::{Item, Kind, Page, Song};
use crate::pages::{self, Loaded, Section};
use crate::store::store;

/// What the ids on screen stand for.
#[derive(Default)]
pub struct Shown {
    pub page: Option<Loaded>,
    pub context: String,
    pub items: Vec<Item>,
    pub songs: Vec<(Rc<Vec<Song>>, usize)>,
    pub tags: Vec<String>,
    pub hero: Option<Page>,
    /// Songs that start a radio instead of playing through their neighbours.
    pub loose: HashSet<i32>,
    pub has_grid: bool,
}

/// How many cards stand side by side; the same sum as in `parts.slint`.
pub fn columns(width: f32) -> usize {
    (((width - 60.0 + 18.0) / 190.0).floor() as usize).max(1)
}

fn color(argb: u32) -> Color {
    Color::from_argb_encoded(argb | 0xff00_0000)
}

fn block(kind: BlockKind) -> Block {
    Block { kind, more: -1, ..Block::default() }
}

struct Marks {
    liked: HashSet<String>,
    downloaded: HashSet<String>,
}

impl App {
    fn marks(&self) -> Marks {
        let downloaded = store().library.downloads.iter().map(|s| s.id.clone()).collect();
        Marks { liked: self.liked.borrow().clone(), downloaded }
    }

    pub(super) fn show_blocks(&self, blocks: Vec<Block>) {
        *self.shown.borrow_mut() = Shown::default();
        self.blocks.set_vec(blocks);
    }

    pub(super) fn show_page(&self, loaded: &Loaded) {
        let mut shown = Shown { context: loaded.context.clone(), ..Shown::default() };
        let mut blocks = self.blocks_of(&loaded.sections, &mut shown);
        blocks.push(block(if loaded.more.is_some() { BlockKind::Spinner } else { BlockKind::Space }));
        // Room for the bar that floats over the end of the page.
        blocks.extend((0..4).map(|_| block(BlockKind::Space)));
        shown.page = Some(loaded.clone());
        *self.shown.borrow_mut() = shown;
        self.blocks.set_vec(blocks);
    }

    /// Adds what came next to the end, leaving everything above in place.
    pub(super) fn append(&self, more: Loaded) {
        let mut shown = self.shown.borrow_mut();
        let ending = self.blocks.iter().position(|b| b.kind == BlockKind::Spinner);
        let ending = ending.unwrap_or(self.blocks.row_count());
        while self.blocks.row_count() > ending {
            self.blocks.remove(self.blocks.row_count() - 1);
        }
        let blocks = self.blocks_of(&more.sections, &mut shown);
        blocks.into_iter().for_each(|b| self.blocks.push(b));
        self.blocks.push(block(if more.more.is_some() { BlockKind::Spinner } else { BlockKind::Space }));
        (0..4).for_each(|_| self.blocks.push(block(BlockKind::Space)));
        let mut lists: Vec<Song> = Vec::new();
        if let Some(page) = &mut shown.page {
            page.more = more.more;
            for section in more.sections {
                match (section, page.sections.iter_mut().rev().find(|s| matches!(s, Section::Songs { .. }))) {
                    // Songs join the list they continue, so playing any of
                    // them plays through all of them.
                    (Section::Songs { songs, .. }, Some(Section::Songs { songs: list, .. })) => {
                        list.extend(songs);
                        lists.clone_from(list);
                    }
                    (section, _) => page.sections.push(section),
                }
            }
        }
        if !lists.is_empty() {
            let whole = Rc::new(lists);
            let count = shown.songs.len();
            if whole.len() == count {
                shown.songs = (0..count).map(|at| (whole.clone(), at)).collect();
            }
        }
    }

    fn cards(&self, items: &[Item], shown: &mut Shown) -> Vec<Card> {
        items
            .iter()
            .map(|item| {
                shown.items.push(item.clone());
                Card {
                    id: shown.items.len() as i32 - 1,
                    title: text(&item.title),
                    subtitle: text(&item.subtitle),
                    art: text(item.picture.as_deref().unwrap_or_default()),
                    round: item.kind == Kind::Artist,
                    explicit: item.explicit,
                }
            })
            .collect()
    }

    fn row(&self, song: &Song, id: i32, number: String, marks: &Marks) -> SongRow {
        SongRow {
            id,
            song: text(&song.id),
            number: number.into(),
            title: text(&song.title),
            artist: text(&song.artist),
            album: text(song.album.as_deref().unwrap_or_default()),
            length: pages::length(song).into(),
            art: text(song.picture.as_deref().unwrap_or_default()),
            explicit: song.explicit,
            liked: marks.liked.contains(&song.id),
            downloaded: marks.downloaded.contains(&song.id),
        }
    }

    fn blocks_of(&self, sections: &[Section], shown: &mut Shown) -> Vec<Block> {
        let marks = self.marks();
        let mut out = Vec::new();
        for section in sections {
            match section {
                Section::Title { text: title, button, action } => out.push(Block {
                    title: text(title),
                    strapline: text(button),
                    action: text(action),
                    ..block(BlockKind::Title)
                }),
                Section::Heading { title, strapline, more } => {
                    let more = more.as_ref().filter(|m| pages::target(m).is_some()).map_or(-1, |item| {
                        shown.items.push(item.clone());
                        shown.items.len() as i32 - 1
                    });
                    out.push(Block { title: text(title), strapline: text(strapline), more, ..block(BlockKind::Section) });
                }
                Section::Cards(items) => {
                    out.push(Block { cards: model(self.cards(items, shown)), ..block(BlockKind::Cards) });
                }
                Section::Grid(items) => {
                    shown.has_grid = true;
                    for row in items.chunks(columns(self.width.get())) {
                        out.push(Block { cards: model(self.cards(row, shown)), ..block(BlockKind::Grid) });
                    }
                }
                Section::Columns(songs) => {
                    let list = Rc::new(songs.clone());
                    let rows = songs.iter().enumerate().map(|(at, song)| {
                        let id = shown.songs.len() as i32;
                        shown.songs.push((list.clone(), at));
                        shown.loose.insert(id);
                        self.row(song, id, String::new(), &marks)
                    });
                    out.push(Block { songs: model(rows.collect()), ..block(BlockKind::Columns) });
                }
                Section::Songs { songs, numbered } => {
                    let list = Rc::new(songs.clone());
                    for (at, song) in songs.iter().enumerate() {
                        let id = shown.songs.len() as i32;
                        shown.songs.push((list.clone(), at));
                        let number = if *numbered { (at + 1).to_string() } else { String::new() };
                        let mut row = self.row(song, id, number, &marks);
                        if *numbered && shown.hero.is_some() {
                            // Everything on an album page is that album.
                            row.album = Default::default();
                        }
                        out.push(Block { song: row, ..block(BlockKind::Song) });
                    }
                }
                Section::Moods(moods) => {
                    for row in moods.chunks(4) {
                        let tags = row.iter().map(|mood| {
                            shown.tags.push(pages::mood_page(mood));
                            Tag {
                                id: shown.tags.len() as i32 - 1,
                                title: text(&mood.title),
                                color: color(mood.color),
                                on: false,
                            }
                        });
                        out.push(Block { tags: model(tags.collect()), ..block(BlockKind::Tags) });
                    }
                }
                Section::Chips(chips) => {
                    let tags = chips.iter().map(|(title, page, on)| {
                        shown.tags.push(page.clone());
                        Tag { id: shown.tags.len() as i32 - 1, title: text(title), color: Color::default(), on: *on }
                    });
                    out.push(Block { tags: model(tags.collect()), ..block(BlockKind::Chips) });
                }
                Section::Hero(page) => {
                    shown.hero = Some((**page).clone());
                    out.push(Block { hero: self.hero_of(page), ..block(BlockKind::Hero) });
                    if page.kind != Kind::Artist {
                        out.push(block(BlockKind::Space));
                    }
                }
                Section::Note { title, text: words, button, action } => out.push(Block {
                    title: text(title),
                    strapline: text(words),
                    action: text(action),
                    hero: Hero { title: text(button), ..Hero::default() },
                    ..block(BlockKind::Note)
                }),
                Section::Stats(numbers) => {
                    let tags = numbers
                        .iter()
                        .map(|(title, argb)| Tag { id: 0, title: text(title), color: color(*argb), on: false });
                    out.push(Block { tags: model(tags.collect()), ..block(BlockKind::Stat) });
                }
                Section::Text(words) => out.push(Block { title: text(words), ..block(BlockKind::Text) }),
            }
        }
        out
    }

    fn hero_of(&self, page: &Page) -> Hero {
        let store = store();
        let local = page.id.starts_with("local:");
        let waiting = self.downloading.borrow();
        let busy = page.songs.iter().filter(|s| waiting.contains(&s.id)).count();
        let total = page.songs.len().max(1);
        Hero {
            title: text(&page.title),
            subtitle: text(&page.subtitle),
            detail: text(&page.detail),
            about: text(page.about.as_deref().unwrap_or_default()),
            art: text(page.picture.as_deref().unwrap_or_default()),
            artist: page.kind == Kind::Artist,
            can_save: page.kind != Kind::Artist && !page.owned && !local,
            saved: page.saved.unwrap_or(false),
            can_follow: page.kind == Kind::Artist,
            following: page.following.unwrap_or(false),
            can_play: !page.songs.is_empty(),
            downloadable: page.kind != Kind::Artist && !page.songs.is_empty(),
            downloaded: !page.songs.is_empty() && page.songs.iter().all(|s| store.is_downloaded(&s.id)),
            busy: busy > 0,
            progress: 1.0 - busy as f32 / total as f32,
        }
    }

    /// Changes the page's head in place, here and in what is kept of it.
    pub(super) fn edit_hero(&self, change: impl FnOnce(&mut Page)) {
        let mut shown = self.shown.borrow_mut();
        let Some(page) = &mut shown.hero else { return };
        change(page);
        let page = page.clone();
        if let Some(loaded) = &mut shown.page {
            for section in &mut loaded.sections {
                if let Section::Hero(kept) = section {
                    **kept = page.clone();
                }
            }
            if let Some(kept) = self.pages.borrow_mut().get_mut(&self.page()) {
                kept.1 = loaded.clone();
            }
        }
        drop(shown);
        let row = self.blocks.iter().position(|b| b.kind == BlockKind::Hero);
        if let Some(row) = row {
            self.blocks.set_row_data(row, Block { hero: self.hero_of(&page), ..block(BlockKind::Hero) });
        }
    }

    /// Shows a song's new heart or download mark wherever it is on the page.
    pub(super) fn refresh_song(&self, id: &str) {
        let marks = self.marks();
        let mark = |mut row: SongRow| {
            row.liked = marks.liked.contains(id);
            row.downloaded = marks.downloaded.contains(id);
            row
        };
        for at in 0..self.blocks.row_count() {
            let Some(mut found) = self.blocks.row_data(at) else { continue };
            match found.kind {
                BlockKind::Song if found.song.song == id => {
                    found.song = mark(found.song);
                    self.blocks.set_row_data(at, found);
                }
                BlockKind::Columns => {
                    for i in 0..found.songs.row_count() {
                        if let Some(row) = found.songs.row_data(i).filter(|r| r.song == id) {
                            found.songs.set_row_data(i, mark(row));
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
