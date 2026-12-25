//! Settings: showing them, changing them, and the account.

use std::rc::Rc;

use slint::ComponentHandle;

use super::ui::{Band, MainWindow, Prefs};
use super::{here, model, on_ui, work, App};
use crate::pages::megabytes;
use crate::player::Msg;
use crate::store::{self, store, Login, Quality};
use crate::{art, innertube, models, parser, system};

const BANDS: [&str; 7] = ["60", "150", "400", "1k", "2.5k", "6k", "14k"];

const PRESETS: [(&str, [f32; 7]); 16] = [
    ("Flat", [0.0; 7]),
    ("Acoustic", [3.0, 1.5, 0.0, 1.5, 2.5, 2.0, 1.0]),
    ("Bass Boost", [6.0, 4.0, 1.5, 0.0, 0.0, 0.0, 0.0]),
    ("Bass Cut", [-6.0, -4.0, -1.5, 0.0, 0.0, 0.0, 0.0]),
    ("Vocal", [-3.0, -1.5, 1.0, 3.5, 3.0, 1.0, -1.0]),
    ("Treble Boost", [0.0, 0.0, 0.0, 0.0, 1.5, 3.5, 5.0]),
    ("Treble Cut", [0.0, 0.0, 0.0, 0.0, -1.5, -3.5, -5.0]),
    ("Loudness", [6.0, 3.5, 0.0, -1.5, -1.0, 2.0, 5.0]),
    ("Spoken Word", [-5.0, -2.5, 1.5, 4.0, 3.5, 1.5, -2.0]),
    ("Electronic", [5.0, 3.0, -1.0, 0.0, 1.0, 3.0, 4.0]),
    ("Rock", [4.0, 2.5, -1.0, -1.5, 1.0, 3.0, 3.5]),
    ("Hip Hop", [6.0, 4.0, 0.5, -1.0, 0.5, 2.0, 2.5]),
    ("Jazz", [3.0, 1.5, 0.0, 1.0, 1.5, 2.0, 2.5]),
    ("Classical", [3.0, 2.0, 0.0, 0.0, 1.0, 2.5, 3.0]),
    ("Small Speakers", [5.0, 4.0, 2.0, 0.5, 0.0, -1.0, -2.0]),
    ("Late Night", [3.0, 1.0, 0.0, 1.5, 1.0, -1.0, -3.0]),
];

fn preset_of(bands: &[f32; 7]) -> &'static str {
    PRESETS
        .iter()
        .find(|(_, gains)| gains.iter().zip(bands).all(|(a, b)| (a - b).abs() < 0.05))
        .map_or("Custom", |(name, _)| name)
}

impl App {
    pub(super) fn wire_prefs(self: &Rc<Self>, window: &MainWindow) {
        let p = window.global::<Prefs>();
        p.on_flip(|key, on| here(|app| app.flip(&key, on)));
        p.on_number(|key, value| here(|app| app.number(&key, value)));
        p.on_band(|band, value| here(|app| app.band(band as usize, value)));
        p.on_preset(|name| here(|app| app.preset(&name)));
        p.on_act(|act| here(|app| app.pref_act(&act)));
    }

    pub(super) fn push_prefs(&self) {
        let s = store::settings();
        self.with(|w| {
            let p = w.global::<Prefs>();
            p.set_automix(s.automix);
            p.set_models(match (s.automix, models::ready()) {
                (true, false) => "Mixes each song into the next. Getting ready…".into(),
                _ => "Mixes each song into the next, on the beat".into(),
            });
            p.set_crossfade(s.crossfade as i32);
            p.set_autoplay(s.autoplay);
            p.set_normalize(s.normalize);
            p.set_saver(s.quality == Quality::Saver);
            p.set_game_mode(s.game_mode);
            p.set_close_to_tray(s.close_to_tray);
            p.set_start_with_windows(system::starts_with_windows());
            p.set_usb_dac(s.usb_dac);
            p.set_floating(s.floating.on);
            p.set_skip_silence(s.skip_silence);
            p.set_speed(s.speed);
            p.set_lyrics_size(s.lyrics_size as i32);
            p.set_eq_on(s.eq_on);
            p.set_eq_preset(s.eq_preset.as_str().into());
            p.set_eq_presets(model(PRESETS.iter().map(|(name, _)| (*name).into()).collect()));
            p.set_eq(model(s.eq.iter().zip(BANDS).map(|(v, name)| Band { name: name.into(), value: *v }).collect()));
            p.set_balance(s.balance);
            p.set_folders(model(s.music_folders.iter().map(|f| f.to_string_lossy().as_ref().into()).collect()));
            p.set_version(concat!("BitChord ", env!("CARGO_PKG_VERSION")).into());
        });
        if self.page() == "settings" {
            work(
                || store::folder_size(&store::cache_dir().join("songs")) + store::folder_size(&art::dir()),
                |app, size| {
                    app.with(|w| w.global::<Prefs>().set_cache(megabytes(size).into()));
                },
            );
        }
    }

    fn changed(self: &Rc<Self>) {
        self.player.send(Msg::SettingsChanged);
        self.push_prefs();
        self.push_player(false);
    }

    pub(super) fn flip(self: &Rc<Self>, key: &str, on: bool) {
        if key == "start-with-windows" {
            system::start_with_windows(on);
            self.push_prefs();
            return;
        }
        store::edit_settings(|s| match key {
            "automix" => s.automix = on,
            "autoplay" => s.autoplay = on,
            "normalize" => s.normalize = on,
            "skip-silence" => s.skip_silence = on,
            "saver" => s.quality = if on { Quality::Saver } else { Quality::High },
            "eq" => s.eq_on = on,
            "game-mode" => s.game_mode = on,
            "floating" => s.floating.on = on,
            "usb-dac" => s.usb_dac = on,
            "close-to-tray" => s.close_to_tray = on,
            _ => {}
        });
        if key == "automix" && on {
            models::prepare(|| on_ui(|app| app.push_prefs()));
        }
        if key == "floating" && !on {
            self.land();
        }
        self.changed();
        self.hurry();
    }

    fn number(self: &Rc<Self>, key: &str, value: f32) {
        store::edit_settings(|s| match key {
            "crossfade" => s.crossfade = value.round() as u32,
            "speed" => s.speed = value.clamp(0.5, 2.0),
            "balance" => s.balance = if value.abs() < 0.04 { 0.0 } else { value.clamp(-1.0, 1.0) },
            "lyrics-size" => s.lyrics_size = value.round() as u32,
            _ => {}
        });
        self.changed();
    }

    fn band(self: &Rc<Self>, band: usize, value: f32) {
        store::edit_settings(|s| {
            if let Some(gain) = s.eq.get_mut(band) {
                *gain = value.clamp(-12.0, 12.0);
            }
            s.eq_preset = preset_of(&s.eq).into();
        });
        self.changed();
    }

    fn preset(self: &Rc<Self>, name: &str) {
        if let Some((name, gains)) = PRESETS.iter().find(|(n, _)| *n == name) {
            store::edit_settings(|s| (s.eq, s.eq_preset) = (*gains, (*name).into()));
            self.changed();
        }
    }

    fn pref_act(self: &Rc<Self>, act: &str) {
        let (act, rest) = act.split_once(':').unwrap_or((act, ""));
        match act {
            "sign-in" => self.sign_in(),
            "sign-out" => self.question(
                "Sign out?",
                "Your playlists and likes stay on YouTube Music.",
                "Sign Out",
                None,
                |app, _| app.use_login(Login::default()),
            ),
            "sound" => system::open_sound_settings(),
            "add-folder" => self.add_folder(),
            "remove-folder" => {
                let at: usize = rest.parse().unwrap_or(usize::MAX);
                store::edit_settings(|s| {
                    if at < s.music_folders.len() {
                        s.music_folders.remove(at);
                    }
                });
                self.push_prefs();
            }
            "clear-cache" => {
                let playing = self.view.borrow().song.as_ref().map(|s| s.id.clone()).into_iter().collect::<Vec<_>>();
                work(
                    move || {
                        store::trim(&store::cache_dir().join("songs"), 0, &playing);
                        store::trim(&art::dir(), 0, &[]);
                        store::trim(&store::cache_dir().join("lyrics"), 0, &[]);
                    },
                    |app, ()| {
                        app.say("Cleared");
                        app.push_prefs();
                    },
                );
            }
            "clear-history" => self.question(
                "Clear your listening history?",
                "Your statistics start again from nothing. This cannot be undone.",
                "Clear",
                None,
                |app, _| {
                    store().clear_history();
                    app.say("History cleared");
                },
            ),
            _ => {}
        }
    }

    pub(super) fn add_folder(self: &Rc<Self>) {
        let _ = std::thread::Builder::new().name("folder".into()).spawn(|| {
            let Some(folder) = system::pick_folder() else { return };
            on_ui(move |app| {
                store::edit_settings(|s| {
                    if !s.music_folders.contains(&folder) {
                        s.music_folders.push(folder);
                    }
                });
                app.push_prefs();
                if app.page() == "pc" {
                    app.refresh();
                }
            });
        });
    }

    fn sign_in(self: &Rc<Self>) {
        self.say("Sign in with Google in the window that opens");
        work(
            || {
                let cookie = system::sign_in_window()?;
                let session = innertube::sign_in(&cookie).map_err(|e| e.to_string())?;
                innertube::set_session(session.clone());
                let account = innertube::account_menu().ok().and_then(|a| parser::account(&a));
                Ok::<_, String>(Login { session, account })
            },
            |app, result| match result {
                Ok(login) => {
                    let name = login.account.as_ref().map(|a| a.name.clone()).unwrap_or_default();
                    app.use_login(login);
                    app.say(&if name.is_empty() { "Signed in".to_owned() } else { format!("Hello, {name}") });
                }
                Err(why) if why.is_empty() => {}
                Err(why) => app.say(&why),
            },
        );
    }

    fn use_login(self: &Rc<Self>, login: Login) {
        innertube::set_session(login.session.clone());
        {
            let mut store = store();
            store.login = login;
            store.save_login();
        }
        self.pages.borrow_mut().clear();
        self.push_account();
        self.push_prefs();
        self.load_playlists();
        if self.page() != "settings" {
            self.refresh();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_recognised() {
        assert_eq!(preset_of(&[0.0; 7]), "Flat");
        assert_eq!(preset_of(&[4.0, 2.5, -1.0, -1.5, 1.0, 3.0, 3.5]), "Rock");
        assert_eq!(preset_of(&[4.0, 2.5, -1.0, -1.5, 1.0, 3.0, 9.0]), "Custom");
    }
}
