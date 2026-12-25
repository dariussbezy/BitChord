//! The interface: what is on screen, and what a click does.
//!
//! Everything here lives on the interface thread. Anything that may wait goes
//! to a worker and comes back through `work`. Closing the window drops it with
//! all its pictures; the music and this state stay, and opening it again
//! builds it anew.

mod menus;
mod playing;
mod prefs;
mod render;

#[allow(clippy::all)]
pub mod ui {
    slint::include_modules!();
}

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::art::Art;
use crate::model::{Filter, Item, Kind, Page, Song};
use crate::pages::{self, Loaded, Section};
use crate::player::{Event, Msg, Player, View};
use crate::store::{self, store};
use crate::{innertube, models, parser, stream, system};
use render::Shown;
use ui::*;

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn here(then: impl FnOnce(&Rc<App>)) {
    if let Some(app) = APP.with(|a| a.borrow().clone()) {
        then(&app);
    }
}

/// Runs on the interface thread, from any thread.
pub fn on_ui(then: impl FnOnce(&Rc<App>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || here(then));
}

/// Does something slow elsewhere, then shows what came of it.
fn work<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(&Rc<App>, T) + Send + 'static) {
    let _ = std::thread::Builder::new().name("work".into()).spawn(move || {
        let result = job();
        on_ui(move |app| then(app, result));
    });
}

#[derive(Clone, Debug)]
struct Visit {
    page: String,
    scroll: f32,
}

#[derive(Default)]
struct Search {
    text: String,
    filter: usize,
    /// Moves with every keystroke; answers to older ones are dropped.
    serial: u64,
    mixed: pages::Mixed,
    found: Option<Loaded>,
    suggestions: Vec<String>,
    trouble: Option<String>,
}

impl Search {
    /// Takes one half of a mixed answer. A half that failed counts as empty
    /// unless both did.
    fn part<T: Default>(
        &mut self,
        place: impl FnOnce(&mut pages::Mixed, Option<T>),
        result: crate::http::Result<T>,
    ) {
        let trouble = result.as_ref().err().map(|why| why.to_string());
        place(&mut self.mixed, Some(result.unwrap_or_default()));
        let page = self.mixed.page(self.text.trim());
        let whole = self.mixed.songs.is_some() && self.mixed.rest.is_some();
        let empty = self.mixed.songs.iter().all(Vec::is_empty) && self.mixed.rest.iter().all(|r| r.1.is_empty());
        if !page.sections.is_empty() && !(empty && trouble.is_some()) {
            self.found = Some(page);
        } else if whole {
            self.trouble = trouble;
        }
    }
}

type Answer = Box<dyn FnOnce(&Rc<App>, String)>;

pub struct App {
    player: Arc<Player>,
    window: RefCell<Option<MainWindow>>,
    floating: RefCell<Option<FloatingLyrics>>,
    tray: RefCell<Option<Tray>>,
    media: RefCell<Option<system::Media>>,
    art: Art,
    art_waiting: Timer,

    visits: RefCell<Vec<Visit>>,
    pages: RefCell<HashMap<String, (Instant, Loaded)>>,
    shown: RefCell<Shown>,
    blocks: Rc<VecModel<Block>>,
    width: Cell<f32>,
    growing: Cell<bool>,
    search: RefCell<Search>,
    typing: Timer,
    playlists: RefCell<Vec<Item>>,
    liked: RefCell<HashSet<String>>,

    menu: RefCell<Vec<menus::Act>>,
    menu_at: Cell<(f32, f32)>,
    ask: RefCell<Option<Answer>>,
    toast: Timer,

    view: RefCell<View>,
    lyrics: RefCell<playing::Lyrics>,
    ticker: Timer,
    pace: Cell<Duration>,
    away_checked: Cell<Instant>,
    resting: Cell<bool>,
    backdrop_turn: Cell<bool>,
    downloads: std::sync::mpsc::Sender<Song>,
    downloading: RefCell<HashSet<String>>,
}

const FRESH: Duration = Duration::from_secs(20 * 60);

pub fn run(hidden: bool) -> Result<(), slint::PlatformError> {
    let app = App::new();
    app.start(hidden);
    slint::run_event_loop_until_quit()?;
    app.player.quit();
    APP.with(|a| a.borrow_mut().take());
    Ok(())
}

impl App {
    /// The app without a window, wired up and ready.
    pub fn new() -> Rc<Self> {
        system::interface_thread();
        let login = store().login.clone();
        innertube::set_session(login.session);
        let region = store::settings().region.or_else(system::region);
        if let Some(region) = region {
            innertube::set_region(&region);
        }
        let player = Player::new(|event| {
            on_ui(move |app| match event {
                Event::Changed => app.on_player(),
                Event::Notice(text) => app.say(&text),
            })
        });
        let art = Art::new(|key, picture| {
            on_ui(move |app| {
                app.art.put(key, picture);
                app.art_arrived();
            })
        });
        let liked = store().library.liked.iter().map(|s| s.id.clone()).collect();
        let app = Rc::new(Self {
            player,
            window: RefCell::default(),
            floating: RefCell::default(),
            tray: RefCell::default(),
            media: RefCell::default(),
            art,
            art_waiting: Timer::default(),
            visits: RefCell::new(vec![Visit { page: "home".into(), scroll: 0.0 }]),
            pages: RefCell::default(),
            shown: RefCell::default(),
            blocks: Rc::default(),
            width: Cell::new(1000.0),
            growing: Cell::new(false),
            search: RefCell::default(),
            typing: Timer::default(),
            playlists: RefCell::default(),
            liked: RefCell::new(liked),
            menu: RefCell::default(),
            menu_at: Cell::default(),
            ask: RefCell::default(),
            toast: Timer::default(),
            view: RefCell::default(),
            lyrics: RefCell::default(),
            ticker: Timer::default(),
            pace: Cell::new(Duration::ZERO),
            away_checked: Cell::new(Instant::now()),
            resting: Cell::new(false),
            backdrop_turn: Cell::new(false),
            downloads: menus::downloader(),
            downloading: RefCell::default(),
        });
        APP.with(|a| *a.borrow_mut() = Some(app.clone()));
        app
    }

    fn start(self: &Rc<Self>, hidden: bool) {
        stream::sweep();
        self.make_tray();
        *self.media.borrow_mut() = system::Media::new(|command| {
            on_ui(move |app| match command {
                system::MediaCommand::Show => app.show(),
                system::MediaCommand::Player(msg) => app.player.send(msg),
            })
        });
        if !hidden {
            self.show();
        }
        if store::settings().automix {
            models::prepare(|| on_ui(|app| app.push_prefs()));
        }
        self.load_playlists();
        self.on_player();
    }

    fn make_tray(self: &Rc<Self>) {
        let Ok(tray) = Tray::new() else { return };
        tray.on_show(|| here(|app| app.show()));
        tray.on_toggle(|| here(|app| app.player.send(Msg::Toggle)));
        tray.on_next(|| here(|app| app.player.send(Msg::Next)));
        tray.on_previous(|| here(|app| app.player.send(Msg::Previous)));
        tray.on_lyrics(|| here(|app| app.flip("floating", !store::settings().floating.on)));
        tray.on_quit(|| {
            let _ = slint::quit_event_loop();
        });
        *self.tray.borrow_mut() = Some(tray);
    }

    /// Opens the window, or brings it forward.
    pub fn show(self: &Rc<Self>) {
        if self.window.borrow().is_none() {
            let window = match MainWindow::new() {
                Ok(window) => window,
                Err(why) => {
                    eprintln!("no window: {why}");
                    return;
                }
            };
            self.wire(&window);
            window.window().on_close_requested(|| {
                here(|app| app.closed());
                slint::CloseRequestResponse::HideWindow
            });
            *self.window.borrow_mut() = Some(window);
            self.push_prefs();
            self.push_account();
            self.push_playlists();
            self.push_player(true);
            self.open_page();
        }
        self.with(|w| {
            let _ = w.show();
            w.window().set_minimized(false);
        });
        polish_soon(40, || system::polish_window("BitChord"));
        self.hurry();
    }

    fn closed(self: &Rc<Self>) {
        if !store::settings().close_to_tray {
            let _ = slint::quit_event_loop();
            return;
        }
        // Dropped after this callback has returned: it is the window's own.
        Timer::single_shot(Duration::ZERO, || {
            here(|app| {
                app.remember_scroll();
                app.window.borrow_mut().take();
                app.blocks.clear();
                app.art.clear();
                app.hurry();
                system::give_back_memory();
            })
        });
    }

    fn with<T>(&self, then: impl FnOnce(&MainWindow) -> T) -> Option<T> {
        self.window.borrow().as_ref().map(then)
    }

    /// The window itself, for screenshots in tests.
    #[doc(hidden)]
    pub fn window(&self) -> Option<MainWindow> {
        self.with(|w| w.clone_strong())
    }

    #[doc(hidden)]
    pub fn floating_window(&self) -> Option<FloatingLyrics> {
        self.floating.borrow().as_ref().map(|w| w.clone_strong())
    }

    fn wire(self: &Rc<Self>, window: &MainWindow) {
        let g = window.global::<ui::App>();
        g.on_art(|url, px, _| APP.with(|a| a.borrow().as_ref().map(|a| a.art.get(&url, px)).unwrap_or_default()));
        g.set_blocks(self.blocks.clone().into());
        g.on_go(|page| here(|app| app.go(&page)));
        g.on_back(|| here(|app| app.back()));
        g.on_refresh(|| here(|app| app.refresh()));
        g.on_open(|id| here(|app| app.open(id)));
        g.on_more(|id| here(|app| app.open_more(id)));
        g.on_act(|act| here(|app| app.act(&act)));
        g.on_play_song(|id| here(|app| app.play_row(id)));
        g.on_like_song(|id| here(|app| app.with_row(id, |app, song| app.like(&song))));
        g.on_song_menu(|id, x, y| here(|app| app.row_menu(id, x, y)));
        g.on_card_menu(|id, x, y| here(|app| app.card_menu(id, x, y)));
        g.on_side_menu(|page, x, y| here(|app| app.side_menu(&page, x, y)));
        g.on_card_play(|id| here(|app| app.play_card(id)));
        g.on_pick_tag(|id| here(|app| app.pick_tag(id)));
        g.on_width_changed(|width| {
            // Inside a layout pass; the page is laid out again after it.
            Timer::single_shot(Duration::ZERO, move || here(|app| app.resized(width)));
        });
        g.on_search_edited(|text| here(|app| app.search_edited(&text)));
        g.on_search_accepted(|text| here(|app| app.search_accepted(&text)));
        g.on_search_filtered(|filter| here(|app| app.search_filtered(filter as usize)));
        g.on_menu_picked(|id| here(|app| app.menu_picked(id)));
        g.on_ask_done(|yes| here(|app| app.answered(yes)));
        self.wire_player(window);
        self.wire_prefs(window);
    }

    fn say(self: &Rc<Self>, text: &str) {
        self.with(|w| {
            let g = w.global::<ui::App>();
            g.set_toast(text.into());
            g.set_toast_on(true);
        });
        self.toast.start(TimerMode::SingleShot, Duration::from_millis(2600), || {
            here(|app| {
                app.with(|w| w.global::<ui::App>().set_toast_on(false));
            })
        });
    }

    fn question(&self, title: &str, text: &str, button: &str, input: Option<&str>, then: impl FnOnce(&Rc<App>, String) + 'static) {
        *self.ask.borrow_mut() = Some(Box::new(then));
        self.with(|w| {
            let g = w.global::<ui::App>();
            g.set_ask_title(title.into());
            g.set_ask_text(text.into());
            g.set_ask_button(button.into());
            g.set_ask_input(input.is_some());
            g.set_ask_value(input.unwrap_or_default().into());
            g.set_ask_open(true);
        });
    }

    fn answered(self: &Rc<Self>, yes: bool) {
        let then = self.ask.borrow_mut().take();
        let value = self.with(|w| w.global::<ui::App>().get_ask_value().to_string()).unwrap_or_default();
        if let Some(then) = then.filter(|_| yes) {
            then(self, value);
        }
    }

    // ---- Pictures

    /// Pictures come in bursts; one tick shows a whole burst.
    fn art_arrived(self: &Rc<Self>) {
        if self.art_waiting.running() {
            return;
        }
        self.art_waiting.start(TimerMode::SingleShot, Duration::from_millis(50), || {
            here(|app| {
                let now = app.art.tick();
                app.with(|w| w.global::<ui::App>().set_art_tick(now));
            })
        });
    }

    // ---- Getting around

    fn page(&self) -> String {
        self.visits.borrow().last().map(|v| v.page.clone()).unwrap_or_else(|| "home".into())
    }

    fn remember_scroll(&self) {
        let at = self.with(|w| w.global::<ui::App>().get_scroll()).unwrap_or(0.0);
        if let Some(visit) = self.visits.borrow_mut().last_mut() {
            visit.scroll = at;
        }
    }

    pub fn go(self: &Rc<Self>, page: &str) {
        self.with(|w| {
            let p = w.global::<Play>();
            if p.get_open() {
                p.set_open(false);
            }
        });
        self.remember_scroll();
        let same = self.page() == page;
        {
            let mut visits = self.visits.borrow_mut();
            if same {
                visits.last_mut().expect("a page is always open").scroll = 0.0;
            } else {
                // Pages from the side start over; pages opened from a page stack.
                if !page.contains(':') {
                    visits.clear();
                }
                visits.push(Visit { page: page.to_owned(), scroll: 0.0 });
                let extra = visits.len().saturating_sub(40);
                visits.drain(..extra);
            }
        }
        if same {
            self.pages.borrow_mut().remove(page);
        }
        self.open_page();
        self.hurry();
    }

    fn back(self: &Rc<Self>) {
        if self.visits.borrow().len() < 2 {
            return;
        }
        self.visits.borrow_mut().pop();
        self.open_page();
    }

    fn refresh(self: &Rc<Self>) {
        self.pages.borrow_mut().remove(&self.page());
        self.open_page();
    }

    /// Pages whose content changes on this computer are never kept.
    fn keeps(page: &str) -> bool {
        !["recent", "songs", "albums", "artists", "downloads", "pc", "stats", "local", "search", "settings"]
            .iter()
            .any(|p| page == *p || page.strip_prefix(p).is_some_and(|r| r.starts_with(':')))
    }

    fn open_page(self: &Rc<Self>) {
        let Some(visit) = self.visits.borrow().last().cloned() else { return };
        let page = visit.page;
        self.with(|w| {
            let g = w.global::<ui::App>();
            // A list opened from the side keeps its own row lit.
            let side = page.split(':').next().filter(|p| matches!(*p, "home" | "stats")).unwrap_or(&page);
            g.set_page(side.into());
            g.set_can_go_back(self.visits.borrow().len() > 1);
        });
        match page.as_str() {
            "settings" => {
                self.blocks.clear();
                self.push_prefs();
                return;
            }
            "search" => {
                self.show_search();
                self.with(|w| w.invoke_focus_search());
                return;
            }
            _ => {}
        }
        let kept = self.pages.borrow().get(&page).filter(|(at, _)| at.elapsed() < FRESH).map(|(_, l)| l.clone());
        if let Some(loaded) = kept {
            self.show_page(&loaded);
            self.scroll_to(visit.scroll);
            return;
        }
        self.show_blocks(vec![Block { kind: BlockKind::Space, ..Block::default() }]);
        let waiting = page.clone();
        // A page from this computer is there at once; only a slow one spins.
        Timer::single_shot(Duration::from_millis(180), move || {
            here(|app| {
                if app.page() == waiting && app.blocks.row_count() == 1 {
                    app.blocks.push(Block { kind: BlockKind::Spinner, ..Block::default() });
                }
            })
        });
        let asked = page.clone();
        work(
            move || pages::load(&asked),
            move |app, result| {
                match result {
                    Ok(loaded) => {
                        if Self::keeps(&page) {
                            let mut pages = app.pages.borrow_mut();
                            pages.retain(|_, (at, _)| at.elapsed() < FRESH);
                            pages.insert(page.clone(), (Instant::now(), loaded.clone()));
                        }
                        if app.page() == page {
                            app.show_page(&loaded);
                            app.scroll_to(visit.scroll);
                        }
                    }
                    Err(why) if app.page() == page => app.show_trouble(&why.to_string()),
                    Err(_) => {}
                }
            },
        );
    }

    fn scroll_to(&self, at: f32) {
        // The rows must exist before the page can stand among them.
        Timer::single_shot(Duration::ZERO, move || here(|app| {
                app.with(|w| w.global::<ui::App>().set_scroll(at));
            }));
    }

    fn show_trouble(self: &Rc<Self>, why: &str) {
        self.show_blocks(vec![
            Block { kind: BlockKind::Space, ..Block::default() },
            Block {
                kind: BlockKind::Note,
                title: "This page didn't load".into(),
                strapline: why.into(),
                action: "refresh".into(),
                hero: Hero { title: "Try Again".into(), ..Hero::default() },
                ..Block::default()
            },
        ]);
    }

    fn resized(self: &Rc<Self>, width: f32) {
        let before = render::columns(self.width.replace(width));
        if before != render::columns(width) && self.shown.borrow().has_grid {
            let page = self.shown.borrow().page.clone();
            if let Some(loaded) = page {
                self.show_page(&loaded);
            }
        }
    }

    /// The end of the page came near.
    fn load_more(self: &Rc<Self>) {
        let page = self.page();
        let token = self.shown.borrow().page.as_ref().and_then(|p| p.more.clone());
        let Some(token) = token.filter(|_| !self.growing.replace(true)) else { return };
        let asked = page.clone();
        work(
            move || pages::load_more(&asked, &token),
            move |app, result| {
                app.growing.set(false);
                if app.page() != page {
                    return;
                }
                let more = result.unwrap_or_default();
                app.append(more);
                let loaded = app.shown.borrow().page.clone();
                if let Some(loaded) = loaded.filter(|_| Self::keeps(&page)) {
                    app.pages.borrow_mut().insert(page, (Instant::now(), loaded));
                }
            },
        );
    }

    // ---- Search

    fn show_search(self: &Rc<Self>) {
        let mut waiting = false;
        let (sections, context) = {
            let search = self.search.borrow();
            let chips = |words: &[String]| Section::Chips(words.iter().map(|w| (w.clone(), format!("q:{w}"), false)).collect());
            let heading = |t: &str| Section::Heading { title: t.into(), strapline: String::new(), more: None };
            let mut sections = Vec::new();
            if let Some(why) = &search.trouble {
                let text = why.clone();
                sections.push(Section::Note { title: "Search didn't work".into(), text, button: "Try Again".into(), action: "refresh".into() });
            } else if search.text.trim().is_empty() {
                let recent = store().settings.searches.clone();
                if !recent.is_empty() {
                    sections.push(heading("Recent Searches"));
                    sections.push(chips(&recent));
                }
            } else if let Some(found) = &search.found {
                // Songs first, ways to finish the words after them.
                sections.extend(found.sections.iter().cloned());
                if !search.suggestions.is_empty() {
                    sections.push(heading("Suggestions"));
                    sections.push(chips(&search.suggestions));
                }
            } else {
                waiting = true;
            }
            let context = search.found.as_ref().map(|f| f.context.clone()).unwrap_or_default();
            (sections, context)
        };
        self.show_page(&Loaded { sections, more: None, context });
        if waiting {
            self.blocks.insert(0, Block { kind: BlockKind::Spinner, ..Block::default() });
        }
    }

    fn search_edited(self: &Rc<Self>, text: &str) {
        {
            let mut search = self.search.borrow_mut();
            search.serial += 1;
            search.text = text.to_owned();
            if text.trim().is_empty() {
                search.found = None;
                search.suggestions.clear();
                search.trouble = None;
            }
        }
        if text.trim().is_empty() {
            self.typing.stop();
            self.show_search();
            return;
        }
        // Old results stay until the new ones come; the first ones are waited for.
        if self.search.borrow().found.is_none() {
            self.show_search();
        }
        self.typing.start(TimerMode::SingleShot, Duration::from_millis(260), || here(|app| app.ask_search(true)));
    }

    fn search_accepted(self: &Rc<Self>, text: &str) {
        self.typing.stop();
        self.search.borrow_mut().text = text.to_owned();
        if !text.trim().is_empty() {
            store().note_search(text);
            self.ask_search(false);
        }
    }

    fn search_filtered(self: &Rc<Self>, filter: usize) {
        self.with(|w| w.global::<ui::App>().set_search_filter(filter as i32));
        {
            let mut search = self.search.borrow_mut();
            search.filter = filter;
            search.found = None;
        }
        self.show_search();
        self.ask_search(true);
    }

    fn ask_search(self: &Rc<Self>, typing: bool) {
        let (text, filter, serial) = {
            let mut search = self.search.borrow_mut();
            search.serial += 1;
            (search.text.trim().to_owned(), search.filter, search.serial)
        };
        if text.is_empty() {
            return;
        }
        let filter = [Filter::All, Filter::Songs, Filter::Albums, Filter::Artists, Filter::Playlists][filter.min(4)];
        let words = text.clone();
        work(
            move || innertube::suggestions(&words).map(|a| parser::suggestions(&a)).unwrap_or_default(),
            move |app, words| {
                if app.search.borrow().serial == serial {
                    app.search.borrow_mut().suggestions = words;
                    if app.search.borrow().found.is_some() && app.page() == "search" {
                        app.show_search();
                    }
                }
            },
        );
        if filter != Filter::All {
            work(
                move || pages::search(&text, filter, typing),
                move |app, result| app.search_came(serial, |search| {
                    match result {
                        Ok(found) => search.found = Some(found),
                        Err(why) => search.trouble = Some(why.to_string()),
                    }
                }),
            );
            return;
        }
        // The new words' answers replace the old page together, not in turns.
        self.search.borrow_mut().mixed = pages::Mixed::default();
        let words = text.clone();
        work(
            move || pages::Mixed::ask_songs(&words, typing),
            move |app, result| app.search_came(serial, |search| search.part(|m, r| m.songs = r, result)),
        );
        work(
            move || pages::Mixed::ask_rest(&text, typing),
            move |app, result| app.search_came(serial, |search| search.part(|m, r| m.rest = r, result)),
        );
    }

    fn search_came(self: &Rc<Self>, serial: u64, take: impl FnOnce(&mut Search)) {
        if self.search.borrow().serial != serial {
            return;
        }
        let first = {
            let mut search = self.search.borrow_mut();
            search.trouble = None;
            take(&mut search);
            search.mixed.songs.is_none() || search.mixed.rest.is_none()
        };
        if self.page() == "search" {
            self.show_search();
            if first {
                self.scroll_to(0.0);
            }
        }
    }

    fn search_for(self: &Rc<Self>, words: &str) {
        self.with(|w| w.global::<ui::App>().set_search_text(words.into()));
        self.search_accepted(words);
    }

    // ---- What a click does

    fn item(&self, id: i32) -> Option<Item> {
        self.shown.borrow().items.get(id as usize).cloned()
    }

    fn with_row(self: &Rc<Self>, id: i32, then: impl FnOnce(&Rc<Self>, Song)) {
        let song = self.shown.borrow().songs.get(id as usize).map(|(list, at)| list[*at].clone());
        if let Some(song) = song {
            then(self, song);
        }
    }

    fn open(self: &Rc<Self>, id: i32) {
        let Some(item) = self.item(id) else { return };
        match (&item.song, pages::target(&item)) {
            (Some(song), _) => self.player.send(Msg::Radio(song.clone())),
            (None, Some(page)) => self.go(&page),
            _ => {}
        }
    }

    fn open_more(self: &Rc<Self>, id: i32) {
        if let Some(page) = self.item(id).and_then(|i| pages::target(&i)) {
            self.go(&page);
        }
    }

    fn play_row(self: &Rc<Self>, id: i32) {
        let row = self.shown.borrow().songs.get(id as usize).cloned();
        let Some((list, at)) = row else { return };
        let song = &list[at];
        let current = self.view.borrow().song.as_ref().is_some_and(|s| s.id == song.id);
        if current {
            self.player.send(Msg::Toggle);
            return;
        }
        let (loose, context, more) = {
            let shown = self.shown.borrow();
            let more = shown.page.as_ref().and_then(|p| p.more.clone());
            // Search results and picks are not a list to play through: the
            // song starts a radio of its own.
            (shown.loose.contains(&id) || self.page() == "search", shown.context.clone(), more)
        };
        if self.page() == "search" {
            let text = self.search.borrow().text.clone();
            store().note_search(&text);
        }
        if loose {
            self.player.send(Msg::Radio(song.clone()));
            return;
        }
        self.player.send(Msg::Play { songs: list.to_vec(), index: at, context: context.clone() });
        if let Some(token) = more {
            self.play_the_rest(context, token);
        }
    }

    /// A long playlist arrives a hundred songs at a time; the queue gets them all.
    fn play_the_rest(&self, context: String, token: String) {
        let (page, player) = (self.page(), self.player.clone());
        let _ = std::thread::Builder::new().name("playlist".into()).spawn(move || {
            let mut next = Some(token);
            while let Some(token) = next.take() {
                let Ok(loaded) = pages::load_more(&page, &token) else { return };
                let songs = pages::songs_in(&loaded.sections);
                if songs.is_empty() || player.view().context != context {
                    return;
                }
                player.send(Msg::Grow { context: context.clone(), songs });
                next = loaded.more;
            }
        });
    }

    fn play_card(self: &Rc<Self>, id: i32) {
        if let Some(item) = self.item(id) {
            self.with_songs_of(item, |app, context, songs| app.player.send(Msg::Play { songs, index: 0, context }));
        }
    }

    fn with_songs_of(self: &Rc<Self>, item: Item, then: impl FnOnce(&Rc<Self>, String, Vec<Song>) + Send + 'static) {
        if let Some(song) = item.song {
            self.player.send(Msg::Radio(song));
            return;
        }
        work(
            move || pages::songs_of(&item),
            move |app, result| match result {
                Ok((_, songs)) if songs.is_empty() => app.say("There are no songs here"),
                Ok((context, songs)) => then(app, context, songs),
                Err(why) => app.say(&why.to_string()),
            },
        );
    }

    fn pick_tag(self: &Rc<Self>, id: i32) {
        let Some(page) = self.shown.borrow().tags.get(id as usize).cloned() else { return };
        if let Some(words) = page.strip_prefix("q:") {
            self.search_for(words);
        } else if page.starts_with("list:") {
            self.go(&page);
        } else {
            // A chip changes the page it is on rather than opening another.
            if let Some(visit) = self.visits.borrow_mut().last_mut() {
                *visit = Visit { page, scroll: 0.0 };
            }
            self.open_page();
        }
    }

    fn page_songs(&self) -> Vec<Song> {
        self.shown.borrow().page.as_ref().map(|p| pages::songs_in(&p.sections)).unwrap_or_default()
    }

    fn hero(&self) -> Option<Page> {
        self.shown.borrow().hero.clone()
    }

    fn act(self: &Rc<Self>, act: &str) {
        let (act, rest) = act.split_once(':').unwrap_or((act, ""));
        match act {
            "more" => self.load_more(),
            "refresh" if self.page() == "search" => self.ask_search(false),
            "refresh" => self.refresh(),
            "play" | "shuffle" => {
                let songs = self.page_songs();
                if songs.is_empty() {
                    return;
                }
                let shuffle = act == "shuffle";
                if self.view.borrow().shuffle != shuffle {
                    self.player.send(Msg::SetShuffle(shuffle));
                }
                let index = if shuffle { store::now() as usize % songs.len() } else { 0 };
                let (context, more) = {
                    let shown = self.shown.borrow();
                    (shown.context.clone(), shown.page.as_ref().and_then(|p| p.more.clone()))
                };
                self.player.send(Msg::Play { songs, index, context: context.clone() });
                if let Some(token) = more {
                    self.play_the_rest(context, token);
                }
            }
            "artist-radio" => {
                if let Some(song) = self.page_songs().first() {
                    self.player.send(Msg::Radio(song.clone()));
                }
            }
            "open-artist" => {
                if let Some(id) = self.hero().and_then(|h| h.channel_id) {
                    self.go(&format!("artist:{id}"));
                }
            }
            "save" | "follow" => self.save_hero(),
            "download" => self.download(self.page_songs()),
            "menu" => {
                let at: Vec<f32> = rest.split(':').filter_map(|p| p.parse().ok()).collect();
                if let ([x, y], Some(page)) = (&at[..], self.hero()) {
                    self.hero_menu(page, *x, *y);
                }
            }
            "new-playlist" => self.new_playlist(Vec::new()),
            "add-folder" => self.add_folder(),
            _ => {}
        }
    }

    fn save_hero(self: &Rc<Self>) {
        let Some(page) = self.hero() else { return };
        let artist = page.kind == Kind::Artist;
        let on = !(if artist { page.following } else { page.saved }).unwrap_or(false);
        let item = Item {
            title: page.title.clone(),
            subtitle: page.subtitle.clone(),
            picture: page.picture.clone(),
            kind: page.kind,
            browse_id: Some(page.id.clone()),
            ..Item::default()
        };
        self.keep(item, on);
        if innertube::signed_in() {
            let (channel, list) = (page.channel_id.clone(), page.library_id.clone());
            work(
                move || match (artist, channel, list) {
                    (true, Some(id), _) => innertube::follow(&id, on),
                    (false, _, Some(id)) => innertube::save_playlist(&id, on),
                    _ => Ok(()),
                },
                |app, result| {
                    if let Err(why) = result {
                        app.say(&why.to_string());
                    }
                },
            );
        }
        self.edit_hero(|p| if artist { p.following = Some(on) } else { p.saved = Some(on) });
        self.say(match (artist, on) {
            (true, true) => "Following",
            (true, false) => "No longer following",
            (false, true) => "Added to your library",
            (false, false) => "Removed from your library",
        });
    }

    fn keep(self: &Rc<Self>, item: Item, on: bool) {
        {
            let mut store = store();
            store.library.saved.retain(|i| i.browse_id != item.browse_id);
            if on {
                store.library.saved.push(item);
            }
            store.save_library();
        }
        self.load_playlists();
    }

    fn load_playlists(self: &Rc<Self>) {
        work(pages::playlists, |app, lists| {
            *app.playlists.borrow_mut() = lists;
            app.push_playlists();
        });
    }

    fn push_playlists(&self) {
        let rows: Vec<SideItem> = self
            .playlists
            .borrow()
            .iter()
            .filter_map(|p| {
                Some(SideItem {
                    id: pages::target(p)?.into(),
                    title: p.title.as_str().into(),
                    art: p.picture.as_deref().unwrap_or_default().into(),
                })
            })
            .collect();
        self.with(|w| w.global::<ui::App>().set_playlists(model(rows)));
    }

    fn push_account(&self) {
        let login = store().login.clone();
        self.with(|w| {
            let g = w.global::<ui::App>();
            g.set_signed_in(login.session.cookie.is_some());
            let account = login.account.unwrap_or_default();
            g.set_account_name(if account.name.is_empty() { "Your account".into() } else { account.name.into() });
            g.set_account_art(account.picture.unwrap_or_default().into());
        });
    }
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(rows)).into()
}

fn text(value: &str) -> SharedString {
    value.into()
}

/// Windows has a window a moment after it is asked for, on a slow computer a
/// long one: tries until the window is there.
fn polish_soon(tries: u32, polish: fn() -> bool) {
    Timer::single_shot(Duration::from_millis(50), move || {
        if !polish() && tries > 0 {
            polish_soon(tries - 1, polish);
        }
    });
}
