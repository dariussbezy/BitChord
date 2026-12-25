//! What is playing: the bar, the open player, its lyrics and queue.
//!
//! One timer moves everything that follows the song. It runs as fast as what
//! is on screen needs: with every frame while words light up, twice a second
//! for the time alone, and not at all when nothing shows or nothing plays.

use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, PhysicalPosition, TimerMode};

use super::ui::*;
use super::{here, model, text, work, App};
use crate::lyrics::{self, Found, Line};
use crate::model::{clock, Song};
use crate::player::{Msg, SleepView};
use crate::store::{self, store, Repeat};
use crate::{art, system};

#[derive(Default)]
pub struct Lyrics {
    /// The song they were asked for.
    song: String,
    pub found: Option<Found>,
    loading: bool,
    line: Option<usize>,
    looped: Option<usize>,
    ended: Option<f64>,
}

const FRAME: Duration = Duration::from_millis(16);
const LINES: Duration = Duration::from_millis(80);
const TIME: Duration = Duration::from_millis(500);
/// A game is in front: the time may lag, the game may not.
const RESTING: Duration = Duration::from_millis(2000);

/// A line lights up a touch before it is sung, the way a singer breathes in.
const LEAD: f64 = 0.12;

fn repeat_number(repeat: Repeat) -> i32 {
    match repeat {
        Repeat::Off => 0,
        Repeat::All => 1,
        Repeat::One => 2,
    }
}

impl App {
    pub(super) fn wire_player(self: &Rc<Self>, window: &MainWindow) {
        let p = window.global::<Play>();
        p.on_toggle(|| here(|app| app.player.send(Msg::Toggle)));
        p.on_next(|| here(|app| app.player.send(Msg::Next)));
        p.on_previous(|| here(|app| app.player.send(Msg::Previous)));
        p.on_seek(|to| here(|app| app.seek(to as f64)));
        p.on_set_volume(|v| here(|app| app.set_volume(v)));
        p.on_toggle_like(|| {
            here(|app| {
                let song = app.view.borrow().song.clone();
                if let Some(song) = song {
                    app.like(&song);
                }
            })
        });
        p.on_toggle_shuffle(|| here(|app| app.player.send(Msg::SetShuffle(!app.view.borrow().shuffle))));
        p.on_cycle_repeat(|| {
            here(|app| {
                let next = match app.view.borrow().repeat {
                    Repeat::Off => Repeat::All,
                    Repeat::All => Repeat::One,
                    Repeat::One => Repeat::Off,
                };
                app.player.send(Msg::SetRepeat(next));
            })
        });
        p.on_toggle_autoplay(|| here(|app| app.flip("autoplay", !store::settings().autoplay)));
        p.on_song_menu(|x, y| here(|app| app.playing_menu(x, y)));
        p.on_queue_play(|index| here(|app| app.player.send(Msg::Jump(index as usize))));
        p.on_queue_remove(|index| here(|app| app.player.send(Msg::Remove(index as usize))));
        p.on_queue_move(|from, to| here(|app| app.player.send(Msg::Move(from as usize, to as usize))));
        p.on_queue_menu(|index, x, y| here(|app| app.queue_menu(index as usize, x, y)));
        p.on_queue_clear(|| here(|app| app.player.send(Msg::ClearUpcoming)));
        p.on_queue_sort(|| {
            here(|app| {
                app.say("Listening to the songs to sort them…");
                app.player.send(Msg::SortForMixing);
            })
        });
        p.on_line_tapped(|at| here(|app| app.line_tapped(at as usize)));
        p.on_line_held(|at| here(|app| app.line_held(at as usize)));
        p.on_open_artist(|| here(|app| app.open_from_player(|s| s.artist_id.as_ref().map(|id| format!("artist:{id}")))));
        p.on_open_album(|| here(|app| app.open_from_player(|s| s.album_id.as_ref().map(|id| format!("album:{id}")))));
        p.on_opened(|_| here(|app| app.hurry()));
        p.on_side_changed(|| here(|app| app.hurry()));
    }

    fn open_from_player(self: &Rc<Self>, page: impl FnOnce(&Song) -> Option<String>) {
        let page = self.view.borrow().song.as_ref().and_then(page);
        if let Some(page) = page {
            self.go(&page);
        }
    }

    fn seek(self: &Rc<Self>, to: f64) {
        self.player.send(Msg::Seek(to));
        self.lyrics.borrow_mut().ended = None;
        self.with(|w| {
            let p = w.global::<Play>();
            p.set_position(to as f32);
            p.set_recenter(p.get_recenter() + 1);
        });
        self.hurry();
    }

    fn set_volume(self: &Rc<Self>, volume: f32) {
        self.player.set_volume(volume);
        self.with(|w| w.global::<Play>().set_volume(volume));
        // Written once the slider rests, not with every pixel it moves.
        store().settings.volume = volume;
        self.typing_volume();
    }

    fn typing_volume(self: &Rc<Self>) {
        thread_local!(static SAVE: slint::Timer = slint::Timer::default());
        SAVE.with(|t| t.start(TimerMode::SingleShot, Duration::from_millis(600), || store().save_settings()));
    }

    /// Something about the player changed.
    pub(super) fn on_player(self: &Rc<Self>) {
        let view = self.player.view();
        let (new_song, queue_changed) = {
            let old = self.view.borrow();
            let id = |s: &Option<Song>| s.as_ref().map(|s| s.id.clone());
            (id(&old.song) != id(&view.song), old.revision != view.revision || old.index != view.index)
        };
        *self.view.borrow_mut() = view;
        self.push_player(queue_changed || new_song);
        if new_song {
            self.lyrics.borrow_mut().looped = None;
            self.push_backdrop();
        }
        self.push_media(new_song);
        self.want_lyrics();
        self.hurry();
    }

    pub(super) fn push_liked(&self) {
        let liked = self.view.borrow().song.as_ref().is_some_and(|s| self.liked.borrow().contains(&s.id));
        self.with(|w| w.global::<Play>().set_liked(liked));
    }

    pub(super) fn push_player(self: &Rc<Self>, queue: bool) {
        let view = self.view.borrow();
        if let Some(tray) = &*self.tray.borrow() {
            tray.set_playing(view.playing);
            tray.set_has_song(view.song.is_some());
            tray.set_now(match &view.song {
                Some(song) => format!("{} – {}", song.title, song.artist).chars().take(120).collect::<String>().into(),
                None => "BitChord".into(),
            });
        }
        self.with(|w| {
            let p = w.global::<Play>();
            let song = view.song.clone().unwrap_or_default();
            p.set_has_song(view.song.is_some());
            p.set_song(text(&song.id));
            p.set_title(text(&song.title));
            p.set_artist(text(&song.artist));
            p.set_album(text(song.album.as_deref().unwrap_or_default()));
            p.set_art(text(song.picture.as_deref().unwrap_or_default()));
            p.set_explicit(song.explicit);
            p.set_playing(view.playing);
            p.set_loading(view.loading);
            p.set_shuffle(view.shuffle);
            p.set_repeat(repeat_number(view.repeat));
            p.set_length(view.seconds as f32);
            p.set_context(text(&view.context));
            p.set_sorting(view.sorting);
            let settings = store::settings();
            p.set_volume(settings.volume);
            p.set_autoplay(settings.autoplay);
            p.set_sleep(match &view.sleep {
                None => Default::default(),
                Some(SleepView::EndOfSong) => "Stops after this song".into(),
                Some(SleepView::At(at)) => {
                    format!("Stops in {} min", at.saturating_sub(store::now()).div_ceil(60)).into()
                }
            });
            let part = |at: f64| if view.seconds > 0.0 { (at / view.seconds) as f32 } else { 0.0 };
            let (from, to) = view.mix.unwrap_or_default();
            p.set_mix_from(part(from));
            p.set_mix_to(part(to));
            if queue {
                p.set_queue(model(self.queue_rows()));
            }
        });
        drop(view);
        self.push_liked();
        self.push_lyrics();
    }

    /// The song playing, what the listener asked for, the list, then Autoplay.
    fn queue_rows(&self) -> Vec<QueueRow> {
        let view = self.view.borrow();
        let heading = |title: String| QueueRow { index: -1, heading: title.into(), ..QueueRow::default() };
        let mut rows = Vec::new();
        let first = view.index.saturating_sub(20);
        let mut autoplay = false;
        for (index, song) in view.queue.iter().enumerate().skip(first).take(400) {
            if index == view.index {
                rows.push(heading("Now Playing".into()));
            } else if index == view.index + 1 && !song.autoplay {
                rows.push(heading(match view.context.as_str() {
                    "" => "Next".into(),
                    context => format!("Next from {context}"),
                }));
            }
            if index > view.index && song.autoplay && !autoplay {
                autoplay = true;
                rows.push(heading("Autoplay".into()));
            }
            rows.push(QueueRow {
                index: index as i32,
                heading: Default::default(),
                title: text(&song.title),
                artist: text(&song.artist),
                art: text(song.picture.as_deref().unwrap_or_default()),
                explicit: song.explicit,
                past: index < view.index,
                here: index == view.index,
            });
        }
        rows
    }

    fn push_backdrop(self: &Rc<Self>) {
        let url = self.view.borrow().song.as_ref().and_then(|s| s.picture.clone()).unwrap_or_default();
        if url.is_empty() || self.window.borrow().is_none() {
            return;
        }
        work(
            move || art::backdrop(&url),
            |app, pixels| {
                let Some(pixels) = pixels else { return };
                let turn = !app.backdrop_turn.get();
                app.backdrop_turn.set(turn);
                app.with(|w| {
                    let p = w.global::<Play>();
                    let picture = slint::Image::from_rgba8(pixels);
                    // Put where it cannot be seen yet, then faded in.
                    if turn {
                        p.set_backdrop_b(picture);
                    } else {
                        p.set_backdrop_a(picture);
                    }
                    p.set_backdrop_turn(turn);
                });
            },
        );
    }

    fn push_media(&self, new_song: bool) {
        if let Some(media) = &*self.media.borrow() {
            let view = self.view.borrow();
            media.show(view.song.as_ref(), view.playing, self.player.position(), view.seconds, new_song);
        }
    }

    // ---- Lyrics

    fn lyrics_open(&self) -> bool {
        self.with(|w| {
            let p = w.global::<Play>();
            p.get_open() && p.get_side() == Side::Lyrics
        })
        .unwrap_or(false)
    }

    /// Looks for the lyrics once someone could see them.
    fn want_lyrics(self: &Rc<Self>) {
        let Some(song) = self.view.borrow().song.clone() else { return };
        let seen = self.lyrics_open() || store::settings().floating.on;
        if !seen || self.lyrics.borrow().song == song.id {
            return;
        }
        *self.lyrics.borrow_mut() = Lyrics { song: song.id.clone(), loading: true, ..Lyrics::default() };
        self.push_lyrics_lines();
        work(
            {
                let song = song.clone();
                move || lyrics::find(&song)
            },
            move |app, found| {
                {
                    let mut lyrics = app.lyrics.borrow_mut();
                    if lyrics.song != song.id {
                        return;
                    }
                    (lyrics.found, lyrics.loading) = (found, false);
                }
                app.push_lyrics_lines();
                app.hurry();
            },
        );
    }

    fn push_lyrics(self: &Rc<Self>) {
        let size = store::settings().lyrics_size as f32;
        self.with(|w| w.global::<Play>().set_lyrics_size(size));
    }

    fn push_lyrics_lines(self: &Rc<Self>) {
        let state = self.lyrics.borrow();
        let empty = Vec::new();
        let lines = state.found.as_ref().map_or(&empty, |f| &f.lines);
        let rows: Vec<LyricLine> = lines
            .iter()
            .enumerate()
            .map(|(at, line)| line_row(line, lines.get(at + 1).map(|n| n.start)))
            .collect();
        self.with(|w| {
            let p = w.global::<Play>();
            p.set_line(-1);
            p.set_looped(-1);
            p.set_lyrics_loading(state.loading);
            p.set_lyrics_synced(lyrics::is_synced(lines));
            p.set_lyrics(model(rows));
            p.set_recenter(p.get_recenter() + 1);
        });
        if let Some(window) = &*self.floating.borrow() {
            let words = lines.iter().map(|l| if l.is_gap() { "· · ·".into() } else { text(&l.text) }).collect();
            window.set_lines(model(words));
            window.set_current(-1);
        }
        drop(state);
        self.lyrics.borrow_mut().line = None;
    }

    fn line_tapped(self: &Rc<Self>, at: usize) {
        let start = self.lyrics.borrow().found.as_ref().and_then(|f| f.lines.get(at)).map(|l| l.start);
        if let Some(start) = start {
            self.set_loop(None);
            self.seek(start as f64 / 1000.0);
            if !self.view.borrow().playing {
                self.player.send(Msg::Resume);
            }
        }
    }

    fn line_held(self: &Rc<Self>, at: usize) {
        let again = self.lyrics.borrow().looped == Some(at);
        self.set_loop((!again).then_some(at));
        if !again {
            let start = self.lyrics.borrow().found.as_ref().and_then(|f| f.lines.get(at)).map(|l| l.start);
            self.seek(start.unwrap_or(0) as f64 / 1000.0);
            self.say("Repeating this line");
        }
    }

    fn set_loop(&self, at: Option<usize>) {
        self.lyrics.borrow_mut().looped = at;
        self.with(|w| w.global::<Play>().set_looped(at.map_or(-1, |a| a as i32)));
    }

    // ---- The timer

    /// Shows the moment now, and sets the timer to the pace it needs.
    pub(super) fn hurry(self: &Rc<Self>) {
        self.want_lyrics();
        self.pace.set(Duration::ZERO);
        self.beat();
    }

    fn beat(self: &Rc<Self>) {
        self.look_around();
        self.follow();
        let pace = self.pace_needed();
        if self.pace.replace(pace) != pace || pace.is_zero() {
            if pace.is_zero() {
                self.ticker.stop();
            } else {
                self.ticker.start(TimerMode::Repeated, pace, || here(|app| app.beat()));
            }
        }
    }

    fn on_screen(&self) -> bool {
        self.with(|w| !w.window().is_minimized()).unwrap_or(false)
    }

    fn pace_needed(&self) -> Duration {
        let playing = {
            let view = self.view.borrow();
            view.playing && !view.loading
        };
        let floating = self.floating.borrow().is_some();
        let wants_floating = store::settings().floating.on;
        let lyrics = self.lyrics.borrow();
        if !playing {
            return Duration::ZERO;
        }
        if lyrics.looped.is_some() {
            return LINES;
        }
        if self.resting.get() {
            return if floating { LINES } else { RESTING };
        }
        let synced = lyrics.found.as_ref().is_some_and(|f| lyrics::is_synced(&f.lines));
        if self.on_screen() && synced && self.lyrics_open() {
            let line = lyrics.line.and_then(|at| lyrics.found.as_ref()?.lines.get(at));
            let moving = line.is_some_and(|l| l.is_gap() || !l.words.is_empty());
            return if moving { FRAME } else { LINES };
        }
        match (floating, self.on_screen(), wants_floating) {
            (true, ..) => LINES,
            (_, true, _) | (_, _, true) => TIME,
            // Minimized: only often enough to notice being opened again.
            _ if self.window.borrow().is_some() => RESTING,
            _ => Duration::ZERO,
        }
    }

    /// Whether a game is in front, and whether the floating lyrics are due.
    fn look_around(self: &Rc<Self>) {
        if self.away_checked.get().elapsed() < Duration::from_millis(900) && !self.pace.get().is_zero() {
            return;
        }
        self.away_checked.set(Instant::now());
        let settings = store::settings();
        let calm = settings.game_mode && system::game_running();
        self.resting.set(calm);
        self.with(|w| w.global::<Play>().set_calm(calm));
        if let Some(floating) = self.floating.borrow().as_ref() {
            floating.global::<Play>().set_calm(calm);
        }
        if let Some(volume) = system::app_volume().filter(|_| !settings.usb_dac) {
            // The volume mixer of Windows and this slider are one and the same.
            if (volume - settings.volume).abs() > 0.004 {
                store().settings.volume = volume;
                self.with(|w| w.global::<Play>().set_volume(volume));
                self.typing_volume();
            }
        }
        let synced = self.lyrics.borrow().found.as_ref().is_some_and(|f| lyrics::is_synced(&f.lines));
        let due = settings.floating.on && synced && self.view.borrow().playing && !system::in_front();
        if due != self.floating.borrow().is_some() {
            if due { self.float() } else { self.land() }
        }
    }

    fn float(self: &Rc<Self>) {
        let Ok(window) = FloatingLyrics::new() else { return };
        window.on_closed(|| {
            here(|app| {
                app.flip("floating", false);
                app.say("Floating lyrics off");
            })
        });
        let place = store::settings().floating.place.or_else(system::floating_place);
        if let Some((x, y)) = place {
            window.window().set_position(PhysicalPosition::new(x, y));
        }
        let _ = window.show();
        *self.floating.borrow_mut() = Some(window);
        slint::Timer::single_shot(Duration::from_millis(60), || system::polish_floating("BitChord Lyrics"));
        let line = self.lyrics.borrow().line;
        self.push_floating_lines();
        if let (Some(window), Some(line)) = (&*self.floating.borrow(), line) {
            window.set_current(line as i32);
        }
    }

    fn push_floating_lines(&self) {
        let lyrics = self.lyrics.borrow();
        let Some(found) = &lyrics.found else { return };
        let words = found.lines.iter().map(|l| if l.is_gap() { "· · ·".into() } else { text(&l.text) }).collect();
        if let Some(window) = &*self.floating.borrow() {
            window.set_lines(model(words));
        }
    }

    pub(super) fn land(self: &Rc<Self>) {
        let Some(window) = self.floating.borrow_mut().take() else { return };
        let at = window.window().position();
        store::edit_settings(|s| s.floating.place = Some((at.x, at.y)));
        let _ = window.hide();
    }

    fn follow(self: &Rc<Self>) {
        let at = self.player.position();
        self.loop_line(at);
        let ms = ((at + LEAD) * 1000.0).max(0.0);
        let line = {
            let lyrics = self.lyrics.borrow();
            let lines = lyrics.found.as_ref().map(|f| &f.lines).filter(|l| lyrics::is_synced(l));
            lines.and_then(|l| lyrics::current(l, ms as u32))
        };
        let turned = {
            let mut lyrics = self.lyrics.borrow_mut();
            let turned = lyrics.line != line;
            lyrics.line = line;
            turned
        };
        if turned {
            if let Some(window) = &*self.floating.borrow() {
                window.set_current(line.map_or(-1, |l| l as i32));
            }
        }
        if !self.on_screen() {
            return;
        }
        let length = self.view.borrow().seconds;
        let watched = self.lyrics_open();
        let mixing = self.view.borrow().playing && self.player.mixing().is_some();
        self.with(|w| {
            let p = w.global::<Play>();
            if watched {
                p.set_clock((ms - LEAD * 1000.0) as f32);
                if turned {
                    p.set_line(line.map_or(-1, |l| l as i32));
                }
            }
            // Each of these redraws, so each waits until it would show.
            if (p.get_position() as f64 - at).abs() >= 0.4 {
                p.set_position(at as f32);
            }
            let elapsed = clock(at);
            if p.get_elapsed() != elapsed.as_str() {
                p.set_elapsed(elapsed.into());
                p.set_remaining(format!("-{}", clock((length - at).max(0.0))).into());
            }
            if p.get_mixing() != mixing {
                p.set_mixing(mixing);
            }
        });
    }

    fn loop_line(&self, at: f64) {
        let lyrics = self.lyrics.borrow();
        let (Some(looped), Some(found)) = (lyrics.looped, &lyrics.found) else { return };
        let Some(line) = found.lines.get(looped) else { return };
        let next = found.lines.get(looped + 1).map(|l| l.start);
        let end = line.end(next).max(line.start + 400) as f64 / 1000.0;
        let start = line.start as f64 / 1000.0;
        if at >= end || at < start - 1.5 {
            self.player.send(Msg::Seek(start));
        }
    }
}

fn line_row(line: &Line, next: Option<u32>) -> LyricLine {
    LyricLine {
        text: text(&line.text),
        words: model(
            line.words
                .iter()
                .map(|w| LyricWord { text: text(&w.text), start: w.start as f32, end: w.end as f32 })
                .collect(),
        ),
        start: line.start as f32,
        end: line.end(next) as f32,
        gap: line.is_gap(),
        right: line.right,
        backing: text(line.backing.as_ref().map(|b| b.text.as_str()).unwrap_or_default()),
        backing_start: line.backing.as_ref().map(|b| b.start).unwrap_or(0) as f32,
    }
}
