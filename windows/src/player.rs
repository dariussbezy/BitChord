//! Plays the queue: one thread owns every decision, workers do the waiting.
//!
//! The interface sends messages and reads a snapshot. Paused, the thread
//! sleeps; playing, it wakes once a second.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use native_core::{
    constrain_automix_plan_for_sources, EngineCallback, LoadRequest, LoudnessMode, PlaybackState, PlayerEngine,
    TrackEndReason, TrackInfoRec, TransitionPlanRec, TransitionStyleRec,
};

use crate::model::Song;
use crate::queue::{Dice, Queue};
use crate::store::{self, store, Play, Repeat, Resume, Settings};
use crate::{innertube, parser, stream, system};

#[derive(Clone, Debug, PartialEq)]
pub enum Sleep {
    Off,
    Minutes(u32),
    EndOfSong,
}

pub enum Msg {
    Play { songs: Vec<Song>, index: usize, context: String },
    /// A song and the radio that grows from it.
    Radio(Song),
    Toggle,
    Resume,
    Pause,
    Next,
    Previous,
    Seek(f64),
    Jump(usize),
    PlayNext(Vec<Song>),
    Add(Vec<Song>),
    Remove(usize),
    Move(usize, usize),
    ClearUpcoming,
    /// More songs of the list that is playing.
    Grow { context: String, songs: Vec<Song> },
    SetShuffle(bool),
    SetRepeat(Repeat),
    SettingsChanged,
    Sleep(Sleep),
    SortForMixing,
    Quit(Sender<()>),

    Loaded { turn: u64, result: Result<Loaded, String> },
    Armed { turn: u64, next: Next },
    Planned { turn: u64, plan: Box<TransitionPlanRec> },
    Handoff(String),
    Ended(String),
    Broken(String),
    Found { turn: u64, songs: Vec<Song> },
    Sorted { turn: u64, order: Vec<usize> },
}

#[derive(Clone, Debug)]
pub struct Loaded {
    id: String,
    path: String,
    seconds: f64,
}

#[derive(Clone, Debug)]
pub struct Next {
    index: usize,
    id: String,
    path: String,
}

/// What the interface shows. `revision` moves with every change of the queue.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub song: Option<Song>,
    pub playing: bool,
    pub loading: bool,
    pub queue: Vec<Song>,
    pub index: usize,
    pub context: String,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub seconds: f64,
    pub revision: u64,
    pub sleep: Option<SleepView>,
    pub sorting: bool,
    pub usb_dac: bool,
    /// Where the next mix will start and end, in seconds.
    pub mix: Option<(f64, f64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SleepView {
    At(u64),
    EndOfSong,
}

#[derive(Clone, Debug)]
pub enum Event {
    /// The song, its state or the queue changed.
    Changed,
    Notice(String),
}

pub struct Player {
    tx: Sender<Msg>,
    engine: Arc<PlayerEngine>,
    view: Arc<Mutex<View>>,
    waiting_at: Arc<Mutex<Option<f64>>>,
}

type Notify = Arc<dyn Fn(Event) + Send + Sync>;

struct Ears(Mutex<Sender<Msg>>);

impl EngineCallback for Ears {
    fn on_state_changed(&self, _: PlaybackState) {}
    fn on_track_ended(&self, reason: TrackEndReason, source: String) {
        if reason != TrackEndReason::Skipped {
            let _ = self.0.lock().unwrap().send(Msg::Ended(source));
        }
    }
    fn on_error(&self, message: String) {
        let _ = self.0.lock().unwrap().send(Msg::Broken(message));
    }
    fn on_handoff(&self, info: TrackInfoRec) {
        let _ = self.0.lock().unwrap().send(Msg::Handoff(info.source));
    }
    fn on_duration_changed(&self, _: f64) {}
}

impl Player {
    pub fn new(notify: impl Fn(Event) + Send + Sync + 'static) -> Arc<Self> {
        let (tx, rx) = channel();
        let engine = PlayerEngine::new();
        engine.register_callback(Box::new(Ears(Mutex::new(tx.clone()))));
        let view = Arc::new(Mutex::new(View::default()));
        let waiting_at = Arc::new(Mutex::new(None));
        let brain = Brain {
            engine: engine.clone(),
            tx: tx.clone(),
            view: view.clone(),
            waiting_at: waiting_at.clone(),
            notify: Arc::new(notify),
            settings: store::settings(),
            queue: Queue::default(),
            context: String::new(),
            wants: false,
            loading: false,
            loaded: None,
            next: None,
            mix: None,
            turn: Arc::new(AtomicU64::new(0)),
            arming: Arc::new(AtomicU64::new(0)),
            gate: Arc::new(Mutex::new(())),
            started: Arc::new(AtomicBool::new(false)),
            heard: 0.0,
            ticked: Instant::now(),
            failures: 0,
            sleep: Sleep::Off,
            sleep_at: None,
            searching: false,
            sorting: false,
            revision: 0,
            saved: Instant::now(),
            dice: Dice::new(store::now() ^ std::process::id() as u64),
        };
        thread::Builder::new().name("player".into()).spawn(move || brain.run(rx)).expect("the player thread");
        Arc::new(Self { tx, engine, view, waiting_at })
    }

    pub fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg);
    }

    pub fn view(&self) -> View {
        self.view.lock().unwrap().clone()
    }

    /// Where the listener is in the song.
    pub fn position(&self) -> f64 {
        match *self.waiting_at.lock().unwrap() {
            Some(at) => at,
            None => self.engine.heard_position_seconds(),
        }
    }

    /// How far a running mix is, 0 to 1.
    pub fn mixing(&self) -> Option<f32> {
        self.engine.mix_state().map(|m| m.progress as f32)
    }

    pub fn set_volume(&self, volume: f32) {
        set_volume(&self.engine, volume, self.view.lock().unwrap().usb_dac);
    }

    pub fn quit(&self) {
        let (done, wait) = channel();
        self.send(Msg::Quit(done));
        let _ = wait.recv_timeout(Duration::from_secs(2));
    }
}

struct Brain {
    engine: Arc<PlayerEngine>,
    tx: Sender<Msg>,
    view: Arc<Mutex<View>>,
    waiting_at: Arc<Mutex<Option<f64>>>,
    notify: Notify,
    settings: Settings,
    queue: Queue,
    context: String,
    /// The listener wants sound, whether or not there is any yet.
    wants: bool,
    loading: bool,
    loaded: Option<Loaded>,
    next: Option<Next>,
    mix: Option<(f64, f64)>,
    /// Moves with every song the listener picks; older answers are dropped.
    turn: Arc<AtomicU64>,
    /// Moves with every change of what follows.
    arming: Arc<AtomicU64>,
    /// One load at a time reaches the engine.
    gate: Arc<Mutex<()>>,
    started: Arc<AtomicBool>,
    heard: f64,
    ticked: Instant,
    failures: usize,
    sleep: Sleep,
    sleep_at: Option<u64>,
    searching: bool,
    sorting: bool,
    revision: u64,
    saved: Instant,
    dice: Dice,
}

/// Seconds a sleep timer takes to fade out.
const SLEEP_FADE: u64 = 15;

impl Brain {
    fn run(mut self, rx: Receiver<Msg>) {
        self.restore();
        loop {
            let msg = if self.wants || self.sleep_at.is_some() {
                rx.recv_timeout(Duration::from_secs(1))
            } else {
                rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            self.tick();
            match msg {
                Ok(Msg::Quit(done)) => {
                    self.count_play();
                    self.remember();
                    let _ = self.engine.stop();
                    let _ = done.send(());
                    return;
                }
                Ok(msg) => self.handle(msg),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn restore(&mut self) {
        let resume = store().resume.clone();
        if resume.queue.is_empty() {
            return;
        }
        self.queue = Queue::start(resume.queue, resume.index, None);
        self.context = resume.context;
        *self.waiting_at.lock().unwrap() = Some(resume.position);
        self.publish(true);
    }

    fn position(&self) -> f64 {
        self.waiting_at.lock().unwrap().unwrap_or_else(|| self.engine.heard_position_seconds())
    }

    fn seconds(&self) -> f64 {
        let engine = self.engine.duration_seconds();
        match (&self.loaded, self.queue.current()) {
            (Some(l), Some(s)) if l.id == s.id && l.seconds > 0.0 => l.seconds,
            (Some(l), Some(s)) if l.id == s.id && engine > 0.0 => engine,
            (_, Some(s)) => s.seconds as f64,
            _ => 0.0,
        }
    }

    fn publish(&mut self, queue_changed: bool) {
        self.revision += queue_changed as u64;
        let seconds = self.seconds();
        let mut view = self.view.lock().unwrap();
        if queue_changed {
            view.queue = self.queue.songs.clone();
        }
        view.song = self.queue.current().cloned();
        view.index = self.queue.index;
        view.playing = self.wants;
        view.loading = self.loading;
        view.context.clone_from(&self.context);
        view.shuffle = self.settings.shuffle;
        view.repeat = self.settings.repeat;
        view.seconds = seconds;
        view.revision = self.revision;
        view.sorting = self.sorting;
        view.usb_dac = self.settings.usb_dac;
        view.mix = self.mix;
        view.sleep = match self.sleep {
            Sleep::Off => None,
            Sleep::EndOfSong => Some(SleepView::EndOfSong),
            Sleep::Minutes(_) => self.sleep_at.map(SleepView::At),
        };
        drop(view);
        (self.notify)(Event::Changed);
    }

    fn notice(&self, text: impl Into<String>) {
        (self.notify)(Event::Notice(text.into()));
    }

    fn remember(&mut self) {
        self.saved = Instant::now();
        let mut store = store();
        store.resume = Resume {
            queue: self.queue.songs.clone(),
            index: self.queue.index,
            position: self.position(),
            context: self.context.clone(),
        };
        store.save_resume();
    }

    fn tick(&mut self) {
        let passed = self.ticked.elapsed().as_secs_f64();
        self.ticked = Instant::now();
        if self.wants && !self.loading {
            self.heard += passed;
        }
        if self.wants && self.saved.elapsed() > Duration::from_secs(20) {
            self.remember();
        }
        if let Some(at) = self.sleep_at {
            let left = at.saturating_sub(store::now());
            if left == 0 {
                self.pause();
                self.set_sleep(Sleep::Off);
            } else if left <= SLEEP_FADE {
                let _ = self.engine.set_sleep_gain(left as f32 / SLEEP_FADE as f32);
            }
        }
    }

    /// A listen counts after half a minute, or half of a short song.
    fn count_play(&mut self) {
        let heard = std::mem::take(&mut self.heard);
        let Some(song) = self.queue.current().cloned() else { return };
        let length = self.seconds();
        if heard >= 30.0 || (length > 0.0 && heard >= length / 2.0) {
            store().add_play(Play { song, at: store::now(), seconds: heard as u32 });
        }
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Play { songs, index, context } => {
                if songs.is_empty() {
                    return;
                }
                self.count_play();
                let shuffle = self.settings.shuffle;
                self.queue = Queue::start(songs, index, shuffle.then_some(&mut self.dice));
                self.context = context;
                self.play_current(0.0, true);
            }
            Msg::Radio(song) => {
                self.count_play();
                self.context = format!("{} Radio", song.title);
                self.queue = Queue::start(vec![song], 0, None);
                self.play_current(0.0, true);
                self.find_more(true);
            }
            Msg::Toggle if self.wants => self.pause(),
            Msg::Toggle | Msg::Resume => self.resume(),
            Msg::Pause => self.pause(),
            Msg::Next => self.skip(),
            Msg::Previous => {
                if self.position() > 4.0 || self.queue.index == 0 {
                    self.seek(0.0);
                } else {
                    self.count_play();
                    self.queue.go(self.queue.index - 1);
                    self.play_current(0.0, false);
                }
            }
            Msg::Seek(at) => self.seek(at),
            Msg::Jump(index) if index < self.queue.songs.len() => {
                self.count_play();
                self.queue.go(index);
                self.play_current(0.0, false);
            }
            Msg::Jump(_) => {}
            Msg::PlayNext(songs) => self.enqueue(songs, true),
            Msg::Add(songs) => self.enqueue(songs, false),
            Msg::Remove(at) => {
                if self.queue.remove(at) {
                    self.queue_changed();
                }
            }
            Msg::Move(from, to) => {
                if self.queue.shift(from, to) {
                    self.queue_changed();
                }
            }
            Msg::ClearUpcoming => {
                self.queue.clear_upcoming();
                self.queue_changed();
            }
            Msg::Grow { context, songs } => {
                if context == self.context {
                    let at = self.queue.songs.iter().position(|s| s.autoplay).unwrap_or(self.queue.songs.len());
                    let fresh: Vec<Song> =
                        songs.into_iter().filter(|n| !self.queue.songs.iter().any(|s| s.id == n.id)).collect();
                    self.queue.songs.splice(at..at, fresh);
                    self.queue_changed();
                }
            }
            Msg::SetShuffle(on) => {
                self.settings.shuffle = on;
                store::edit_settings(|s| s.shuffle = on);
                if on {
                    self.queue.shuffle(&mut self.dice);
                } else {
                    self.queue.unshuffle();
                }
                self.queue_changed();
            }
            Msg::SetRepeat(repeat) => {
                self.settings.repeat = repeat;
                store::edit_settings(|s| s.repeat = repeat);
                self.queue_changed();
            }
            Msg::SettingsChanged => {
                let old = std::mem::replace(&mut self.settings, store::settings());
                self.apply_settings();
                let new = &self.settings;
                if old.autoplay != new.autoplay && !new.autoplay {
                    self.queue.drop_autoplay();
                }
                if (old.automix, old.crossfade, old.autoplay, old.speed.to_bits())
                    != (new.automix, new.crossfade, new.autoplay, new.speed.to_bits())
                {
                    self.queue_changed();
                }
            }
            Msg::Sleep(sleep) => {
                self.set_sleep(sleep);
                self.arm();
                self.publish(false);
            }
            Msg::SortForMixing => self.sort_for_mixing(),
            Msg::Quit(_) => {}

            Msg::Loaded { turn, result } if turn == self.turn.load(SeqCst) => self.on_loaded(result),
            Msg::Loaded { .. } => {}
            Msg::Armed { turn, next } if turn == self.arming.load(SeqCst) => self.next = Some(next),
            Msg::Armed { .. } => {}
            Msg::Planned { turn, plan } if turn == self.arming.load(SeqCst) => {
                let end = if plan.transition_end_seconds > 0.0 { plan.transition_end_seconds } else { self.seconds() };
                self.mix = (plan.fade_seconds >= 1.0 && end > 0.0)
                    .then_some(((end - plan.fade_seconds).max(0.0), end));
                self.publish(false);
            }
            Msg::Planned { .. } => {}
            Msg::Handoff(source) => self.on_handoff(source),
            Msg::Ended(source) => self.on_ended(source),
            Msg::Broken(why) => eprintln!("engine: {why}"),
            Msg::Found { turn, songs } => {
                self.searching = false;
                if turn == self.turn.load(SeqCst) && self.settings.autoplay && self.queue.extend(songs) > 0 {
                    let stuck = self.wants && self.loaded.is_none() && !self.loading;
                    self.queue_changed();
                    if stuck {
                        self.skip();
                    }
                }
            }
            Msg::Sorted { turn, order } => {
                self.sorting = false;
                if turn == self.arming.load(SeqCst) {
                    self.queue.arrange(&order);
                    self.queue_changed();
                    self.notice("Sorted so each song mixes into the next");
                } else {
                    self.publish(false);
                }
            }
        }
    }

    fn enqueue(&mut self, songs: Vec<Song>, next: bool) {
        if songs.is_empty() {
            return;
        }
        if self.queue.songs.is_empty() {
            self.queue = Queue::start(songs, 0, None);
            self.context = "Queue".into();
            self.play_current(0.0, true);
            return;
        }
        if next {
            self.queue.play_next(songs);
        } else {
            self.queue.add(songs);
        }
        self.queue_changed();
    }

    fn queue_changed(&mut self) {
        self.arm();
        self.publish(true);
        self.remember();
    }

    fn pause(&mut self) {
        self.wants = false;
        if self.loaded.is_some() {
            let _ = self.engine.pause();
        }
        self.publish(false);
        self.remember();
    }

    fn resume(&mut self) {
        if self.queue.current().is_none() || self.wants {
            return;
        }
        self.wants = true;
        self.ticked = Instant::now();
        let current = self.queue.current().map(|s| s.id.clone());
        if self.loading {
            self.publish(false);
        } else if self.loaded.as_ref().map(|l| &l.id) == current.as_ref() {
            let _ = self.engine.play();
            self.publish(false);
        } else {
            let at = self.position();
            self.play_current(at, false);
        }
    }

    fn seek(&mut self, to: f64) {
        let to = to.clamp(0.0, (self.seconds() - 0.5).max(0.0));
        let Some(loaded) = self.loaded.clone().filter(|_| !self.loading) else {
            // Nothing is open yet: the song starts from there when it is.
            if self.queue.current().is_some() && self.waiting_at.lock().unwrap().is_some() {
                *self.waiting_at.lock().unwrap() = Some(to);
                if self.wants {
                    self.play_current(to, false);
                } else {
                    self.publish(false);
                }
            }
            return;
        };
        if Path::new(&format!("{}.grow", loaded.path)).exists() && to > self.position() {
            // Still arriving: open it again from there once it is all here.
            self.play_current(to, false);
            return;
        }
        self.engine.seek(to);
        self.publish(false);
    }

    fn skip(&mut self) {
        let Some(index) = self.queue.following(self.settings.repeat) else {
            if self.settings.autoplay && self.queue.current().is_some() {
                self.find_more(false);
                self.notice("Looking for more songs…");
            }
            return;
        };
        let armed = self.next.as_ref().is_some_and(|n| n.index == index) && self.wants && !self.loading;
        if armed && self.engine.skip_to_pending().is_ok() {
            // The engine reports the new song itself.
            return;
        }
        self.count_play();
        self.queue.go(index);
        self.play_current(0.0, false);
    }

    /// Opens the current song and plays it if the listener wants sound.
    fn play_current(&mut self, from: f64, queue_changed: bool) {
        let Some(song) = self.queue.current().cloned() else { return };
        let turn = self.turn.fetch_add(1, SeqCst) + 1;
        self.arming.fetch_add(1, SeqCst);
        self.next = None;
        self.mix = None;
        self.wants = true;
        self.loading = true;
        self.loaded = None;
        self.searching = false;
        self.ticked = Instant::now();
        *self.waiting_at.lock().unwrap() = Some(from);
        if self.started.load(SeqCst) {
            // Not stop(): the old song falls silent at once and its device
            // stays open for the new one.
            let _ = self.engine.pause();
        }
        self.publish(queue_changed || !self.view_is_current());

        let settings = self.settings.clone();
        let (engine, tx, turns) = (self.engine.clone(), self.tx.clone(), self.turn.clone());
        let (gate, started) = (self.gate.clone(), self.started.clone());
        worker("song-load", move || {
            let result = open(&song, &settings, from, || turns.load(SeqCst) == turn).and_then(|(path, info)| {
                let _one = gate.lock().unwrap();
                if turns.load(SeqCst) != turn {
                    return Err(String::new());
                }
                if !started.load(SeqCst) {
                    engine.start(None, None).map_err(|_| "No sound output was found.".to_owned())?;
                    apply(&engine, &settings);
                    started.store(true, SeqCst);
                }
                let request = request(&song, &path, &info, from, None);
                let opened = engine.load_track_paused(request).map_err(|e| e.to_string())?;
                let seconds = if opened.duration_seconds > 0.0 {
                    opened.duration_seconds
                } else {
                    info.seconds.unwrap_or(song.seconds as f64)
                };
                Ok(Loaded { id: song.id.clone(), path, seconds })
            });
            let _ = tx.send(Msg::Loaded { turn, result });
        });
    }

    fn view_is_current(&self) -> bool {
        self.view.lock().unwrap().queue.len() == self.queue.songs.len()
    }

    fn on_loaded(&mut self, result: Result<Loaded, String>) {
        self.loading = false;
        match result {
            Ok(loaded) => {
                self.failures = 0;
                self.heard = 0.0;
                self.loaded = Some(loaded);
                *self.waiting_at.lock().unwrap() = None;
                if self.wants {
                    let _ = self.engine.play();
                }
                self.arm();
                self.publish(false);
                self.remember();
                self.tidy();
            }
            Err(why) => {
                self.failures += 1;
                let title = self.queue.current().map(|s| s.title.clone()).unwrap_or_default();
                self.notice(if why.is_empty() { format!("Can't play “{title}”") } else { format!("“{title}”: {why}") });
                // Moving on helps when one song is gone, not when all of them are.
                match self.queue.following(Repeat::Off).filter(|_| self.failures < 3 && !why.contains("not a bot")) {
                    Some(index) => {
                        self.queue.go(index);
                        self.play_current(0.0, false);
                    }
                    None => {
                        self.wants = false;
                        self.publish(false);
                    }
                }
            }
        }
    }

    fn on_handoff(&mut self, source: String) {
        let Some(next) = self.next.take().filter(|n| n.path == source) else { return };
        self.count_play();
        if self.queue.songs.get(next.index).map(|s| &s.id) != Some(&next.id) {
            return;
        }
        self.queue.go(next.index);
        self.mix = None;
        let seconds = self.queue.current().map(|s| s.seconds as f64).unwrap_or(0.0);
        self.loaded = Some(Loaded { id: next.id, path: next.path, seconds });
        self.failures = 0;
        *self.waiting_at.lock().unwrap() = None;
        self.arm();
        self.publish(false);
        self.remember();
        self.tidy();
    }

    fn on_ended(&mut self, source: String) {
        if self.loading || self.loaded.as_ref().is_none_or(|l| l.path != source) {
            return;
        }
        self.count_play();
        if self.sleep == Sleep::EndOfSong {
            self.set_sleep(Sleep::Off);
            self.wants = false;
            self.loaded = None;
            *self.waiting_at.lock().unwrap() = Some(0.0);
            self.publish(false);
            return;
        }
        match self.queue.after(self.settings.repeat) {
            Some(index) => {
                self.queue.go(index);
                self.play_current(0.0, false);
            }
            None => {
                self.loaded = None;
                *self.waiting_at.lock().unwrap() = Some(0.0);
                if self.settings.autoplay {
                    self.find_more(false);
                } else {
                    self.wants = false;
                }
                self.publish(false);
            }
        }
    }

    fn set_sleep(&mut self, sleep: Sleep) {
        self.sleep_at = match sleep {
            Sleep::Minutes(minutes) => Some(store::now() + minutes as u64 * 60),
            _ => None,
        };
        self.sleep = sleep;
        let _ = self.engine.set_sleep_gain(1.0);
    }

    fn tidy(&self) {
        let around = self.queue.index.saturating_sub(1)..(self.queue.index + 2).min(self.queue.songs.len());
        let wanted: Vec<String> = self.queue.songs[around].iter().map(|s| s.id.clone()).collect();
        let limit = self.settings.cache_mb;
        worker("tidy", move || stream::tidy(&wanted, limit));
    }

    fn apply_settings(&self) {
        if self.started.load(SeqCst) {
            apply(&self.engine, &self.settings);
        }
    }

    /// Gets the following song ready, and where it mixes in.
    fn arm(&mut self) {
        let turn = self.arming.fetch_add(1, SeqCst) + 1;
        self.next = None;
        self.mix = None;
        let Some(current) = self.loaded.clone() else { return };
        if self.sleep == Sleep::EndOfSong {
            let _ = self.engine.hold_track_end(true);
            return;
        }
        let _ = self.engine.hold_track_end(false);
        let upcoming = self.queue.songs.len() - self.queue.index - 1;
        if self.settings.autoplay && self.settings.repeat == Repeat::Off && upcoming < 4 {
            self.find_more(false);
        }
        let Some(index) = self.queue.after(self.settings.repeat) else { return };
        let (Some(song), Some(playing)) = (self.queue.songs.get(index).cloned(), self.queue.current().cloned()) else {
            return;
        };
        let work = Arming {
            engine: self.engine.clone(),
            tx: self.tx.clone(),
            arming: self.arming.clone(),
            turn,
            settings: self.settings.clone(),
            outgoing_seconds: self.seconds(),
            current,
            playing,
            song,
            index,
        };
        worker("next-song", move || work.run());
    }

    fn find_more(&mut self, radio: bool) {
        let seed = if radio { self.queue.current() } else { self.queue.songs.last() };
        let Some(seed) = seed.filter(|s| !s.is_local() && !self.searching).map(|s| s.id.clone()) else { return };
        self.searching = true;
        let (tx, turn) = (self.tx.clone(), self.turn.load(SeqCst));
        worker("radio", move || {
            let songs = innertube::next(&seed).map(|page| parser::queue(&page)).unwrap_or_default();
            let _ = tx.send(Msg::Found { turn, songs });
        });
    }

    /// Puts the upcoming songs in an order where tempo and key flow.
    fn sort_for_mixing(&mut self) {
        let upcoming: Vec<Song> = self.queue.upcoming().iter().take(60).cloned().collect();
        let Some(current) = self.queue.current().cloned() else { return };
        if self.sorting || upcoming.len() < 2 {
            return;
        }
        self.sorting = true;
        self.publish(false);
        let (tx, arming, settings) = (self.tx.clone(), self.arming.clone(), self.settings.clone());
        let turn = arming.load(SeqCst);
        worker("sort", move || {
            let listen = |song: &Song| {
                let (path, info) = open(song, &settings, 1.0, || arming.load(SeqCst) == turn).ok()?;
                native_core::track_tempo_key(path, info.seconds.unwrap_or(song.seconds as f64))
            };
            let unknown = native_core::TempoKeyRec { bpm: 0.0, camelot_key: None };
            let tempos: Vec<_> =
                std::iter::once(&current).chain(&upcoming).map(|s| listen(s).unwrap_or(unknown.clone())).collect();
            let order = native_core::mix_friendly_order(tempos, true);
            let order = order.into_iter().filter(|at| *at > 0).map(|at| at as usize - 1).collect();
            let _ = tx.send(Msg::Sorted { turn, order });
        });
    }
}

fn worker(name: &str, work: impl FnOnce() + Send + 'static) {
    let _ = thread::Builder::new().name(name.into()).spawn(work);
}

/// The file to play and what is known about it. Starting inside a song needs
/// all of it on disk; starting at its beginning needs a moment's worth.
fn open(song: &Song, settings: &Settings, from: f64, wanted: impl Fn() -> bool) -> Result<(String, stream::Info), String> {
    if let Some(path) = &song.path {
        return match Path::new(path).exists() {
            true => Ok((path.clone(), stream::Info::default())),
            false => Err("The file is no longer there.".into()),
        };
    }
    let fetch = stream::open(&song.id, settings.quality);
    fetch.wait_playable()?;
    let deadline = Instant::now() + Duration::from_secs(60);
    while from > 0.0 && !fetch.is_done() {
        if !wanted() {
            return Err(String::new());
        }
        match fetch.wait_done(Duration::from_millis(500)) {
            Err(why) if fetch.has_failed() || Instant::now() > deadline => return Err(why),
            _ => {}
        }
    }
    let info = fetch.info.lock().unwrap().clone();
    Ok((fetch.path.to_string_lossy().into_owned(), info))
}

fn request(song: &Song, path: &str, info: &stream::Info, from: f64, plan: Option<TransitionPlanRec>) -> LoadRequest {
    LoadRequest {
        source: path.to_owned(),
        title: song.title.clone(),
        artist: song.artist.clone(),
        start_seconds: from,
        plan,
        headers: None,
        claimed_kbps: (info.kbps > 0).then_some(info.kbps),
        loudness_db: info.loudness_db,
        duration_seconds: info.seconds.or((song.seconds > 0).then_some(song.seconds as f64)),
    }
}

fn apply(engine: &PlayerEngine, settings: &Settings) {
    let loudness = if settings.normalize { LoudnessMode::Track } else { LoudnessMode::Off };
    let mut gains = settings.eq.to_vec();
    gains.resize(10, 0.0);
    let _ = engine.set_loudness_mode(loudness);
    let _ = engine.set_eq_tuning(settings.eq_on, gains, vec![1.0; 10], settings.balance);
    let _ = engine.set_playback_speed(settings.speed);
    let _ = engine.set_skip_silence(settings.skip_silence);
    let _ = engine.set_crossfade_window(if settings.automix { 0.0 } else { settings.crossfade as f64 });
    let _ = engine.set_prefer_usb_dac(settings.usb_dac);
    engine.set_skip_mix_enabled(settings.automix);
    engine.set_automix_performance("BALANCED".into());
    set_volume(engine, settings.volume, settings.usb_dac);
}

/// The volume lives in the mixer of Windows, so its slider and ours agree. A
/// chosen device is not the one that mixer answers for; there the engine does it.
fn set_volume(engine: &PlayerEngine, volume: f32, chosen_device: bool) {
    let own = chosen_device || !system::set_app_volume(volume);
    engine.set_volume(if own { volume * volume } else { 1.0 });
}

/// One thread's work: fetch the next song, queue a plain overlap, then study
/// both songs and queue the real mix.
struct Arming {
    engine: Arc<PlayerEngine>,
    tx: Sender<Msg>,
    arming: Arc<AtomicU64>,
    turn: u64,
    settings: Settings,
    outgoing_seconds: f64,
    current: Loaded,
    playing: Song,
    song: Song,
    index: usize,
}

impl Arming {
    fn wanted(&self) -> bool {
        self.arming.load(SeqCst) == self.turn
    }

    fn left(&self) -> f64 {
        self.outgoing_seconds - self.engine.position_seconds()
    }

    /// Waits while `busy` holds, unless the song is about to end.
    fn rest_while(&self, margin: f64, busy: impl Fn() -> bool) -> bool {
        while self.wanted() && busy() && self.left() > margin {
            thread::sleep(Duration::from_millis(1000));
        }
        self.wanted()
    }

    fn run(self) {
        // A listener looking for a song skips through several; the next one is
        // fetched only once this one has settled.
        if !self.rest_while(70.0, || self.engine.position_seconds() < 8.0) {
            return;
        }
        let same = self.song.id == self.playing.id;
        if same && !self.settings.automix {
            return;
        }
        let Ok((path, info)) = open(&self.song, &self.settings, 0.0, || self.wanted()) else { return };
        let album = !same && self.song.album_id.is_some() && self.song.album_id == self.playing.album_id && !self.settings.shuffle;
        let incoming = info.seconds.unwrap_or(self.song.seconds as f64);
        let plan = self.settings.automix.then(|| self.overlap(&path, album, incoming));
        if !self.queue(&path, &info, plan.clone()) {
            return;
        }
        let next = Next { index: self.index, id: self.song.id.clone(), path: path.clone() };
        let _ = self.tx.send(Msg::Armed { turn: self.turn, next });
        let Some(plan) = plan else { return };
        self.announce(plan.clone());

        // The study of both songs waits for whole files and stays out of the
        // opening. With a game in front nothing new is studied at all: songs
        // already known still mix on the beat, others keep the plain overlap.
        let arriving = |path: &str| Path::new(&format!("{path}.grow")).exists();
        let gaming = || self.settings.game_mode && system::game_running() && !self.known(&path, &plan, incoming);
        let ready = self.rest_while(plan.fade_seconds + 60.0, || {
            self.engine.position_seconds() < 20.0 || arriving(&path) || arriving(&self.current.path) || gaming()
        });
        if !ready || !crate::models::ready() || gaming() {
            return;
        }
        self.engine.set_automix_thread_cap(Some(2));
        self.engine.set_analysis_paced(true);
        system::background_thread();
        let mixed = self.engine.plan_automix(
            self.current.path.clone(),
            path.clone(),
            format!("{} {}", self.playing.title, self.playing.artist),
            format!("{} {}", self.song.title, self.song.artist),
            album,
            self.settings.crossfade as f64,
            self.outgoing_seconds,
            incoming,
            None,
            None,
            true,
        );
        let mixed = constrain_automix_plan_for_sources(
            mixed,
            self.current.path.clone(),
            path.clone(),
            self.outgoing_seconds,
            incoming,
        );
        // Too late to change once the overlap has begun.
        if self.wanted() && self.left() > plan.fade_seconds + 2.0 && self.queue(&path, &info, Some(mixed.clone())) {
            self.announce(mixed);
        }
    }

    /// Whether both songs were studied before, now or in another session.
    fn known(&self, path: &str, plan: &TransitionPlanRec, incoming: f64) -> bool {
        let pair = native_core::mix_pair_info(
            self.current.path.clone(),
            path.to_owned(),
            plan.clone(),
            self.outgoing_seconds,
            incoming,
            0.0,
        );
        pair.outgoing.analysed && pair.incoming.analysed
    }

    fn announce(&self, plan: TransitionPlanRec) {
        let _ = self.tx.send(Msg::Planned { turn: self.turn, plan: Box::new(plan) });
    }

    fn queue(&self, path: &str, info: &stream::Info, plan: Option<TransitionPlanRec>) -> bool {
        let request = request(&self.song, path, info, 0.0, plan);
        self.wanted() && self.engine.queue_next_if_current(request, self.current.path.clone()).is_ok()
    }

    /// An even overlap, heard if the study does not finish in time.
    fn overlap(&self, path: &str, album: bool, incoming: f64) -> TransitionPlanRec {
        let part = |seconds: f64| if seconds > 0.0 { seconds / 3.0 } else { 8.0 };
        let fade = if album { 0.0 } else { 8f64.min(part(self.outgoing_seconds)).min(part(incoming)) };
        let plan = TransitionPlanRec {
            style: if album { TransitionStyleRec::Gapless } else { TransitionStyleRec::EqualPower },
            bass_swap: false,
            bass_swap_fraction: 0.7,
            filter_sweep: 0.0,
            vocal_overlap: 0.0,
            fade_seconds: fade,
            outgoing_hold_seconds: 0.0,
            bridge_start_seconds: 0.0,
            bridge_seconds: 0.0,
            bridge_repeats: 0,
            loopmix_out_loop_start: 0.0,
            loopmix_out_loop_end: 0.0,
            loopmix_in_loop_start: 0.0,
            loopmix_in_loop_end: 0.0,
            loopmix_fold: 0.0,
            loopmix_enter_bars: 0,
            loopmix_ramp_bars: 0,
            loopmix_exit_bars: 0,
            loopmix_total_bars: 0,
            loopmix_out_bars: 0,
            loopmix_in_bars: 0,
            effect_seconds: 0.0,
            effect_start_seconds: 0.0,
            transition_end_seconds: 0.0,
            cue_seconds: 0.0,
            playback_rate: 1.0,
            bed_fraction: 0.0,
            bed_gain_db: 0.0,
            dip_depth: 0.0,
            dip_width: 0.0,
            post_glide_seconds: 0.0,
            outgoing_duration_seconds: self.outgoing_seconds,
            beat_seconds: 0.0,
            reason: "safety:".into(),
        };
        constrain_automix_plan_for_sources(
            plan,
            self.current.path.clone(),
            path.to_owned(),
            self.outgoing_seconds,
            incoming,
        )
    }
}
