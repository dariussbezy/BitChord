//! Opens the app, walks through it and saves a picture of every screen.
//! `SHOTS=<folder> cargo run --example shots -- [step…]`

use std::rc::Rc;
use std::time::Duration;

use bitchord::app::ui::{App as Page, Play, Prefs, Side};
use bitchord::app::App;
use slint::{ComponentHandle, Timer};

type Step = (&'static str, u64, fn(&Rc<App>));

fn steps() -> Vec<Step> {
    fn g(app: &Rc<App>, then: impl FnOnce(Page<'_>)) {
        if let Some(w) = app.window() {
            then(w.global::<Page>());
        }
    }
    fn p(app: &Rc<App>, then: impl FnOnce(Play<'_>)) {
        if let Some(w) = app.window() {
            then(w.global::<Play>());
        }
    }
    vec![
        ("home", 6000, |_| {}),
        ("search", 6000, |app| {
            app.go("search");
            g(app, |g| {
                g.set_search_text("adele".into());
                g.invoke_search_edited("adele".into());
            });
        }),
        ("album", 3000, |app| app.go("album:MPREb_5HsqbBKw813")),
        ("menu", 700, |app| g(app, |g| g.invoke_song_menu(2, 620.0, 380.0))),
        ("artist", 3500, |app| {
            g(app, |g| g.set_menu_open(false));
            app.go("artist:UCRw0x9_EfawqmgDI2IgQLLg");
        }),
        ("moods", 2500, |app| app.go("moods")),
        ("new", 5000, |app| app.go("new")),
        ("pc", 1500, |app| app.go("pc")),
        ("settings", 1000, |app| app.go("settings")),
        ("stats", 1000, |app| app.go("stats")),
        ("player", 4000, |app| {
            app.go("pc");
            Timer::single_shot(Duration::from_millis(900), || {
                bitchord::app::on_ui(|app| {
                    g(app, |g| g.invoke_play_song(0));
                    p(app, |p| {
                        p.set_side(Side::Lyrics);
                        p.set_open(true);
                        p.invoke_opened(true);
                    });
                })
            });
        }),
        ("sung", 3500, |app| p(app, |p| p.invoke_seek(12.0))),
        ("queue", 1200, |app| {
            p(app, |p| {
                p.set_side(Side::Queue);
                p.invoke_side_changed();
            })
        }),
        ("alone", 1200, |app| p(app, |p| p.set_side(Side::None))),
        ("floating", 3500, |app| {
            std::env::set_var("BITCHORD_AWAY", "1");
            if let Some(w) = app.window() {
                w.global::<Prefs>().invoke_flip("floating".into(), true);
            }
            p(app, |p| p.invoke_seek(17.5));
        }),
        ("ask", 900, |app| {
            p(app, |p| p.set_open(false));
            g(app, |g| g.invoke_act("new-playlist".into()));
        }),
        ("mini", 900, |app| g(app, |g| g.set_ask_open(false))),
    ]
}

fn save(app: &Rc<App>, name: &str) {
    let floating = app.floating_window().filter(|_| name == "floating");
    let Some(window) = app.window() else { return };
    let shot = match &floating {
        Some(floating) => floating.window().take_snapshot(),
        None => window.window().take_snapshot(),
    };
    match shot {
        Ok(shot) => {
            let folder = std::env::var("SHOTS").unwrap_or_else(|_| ".".into());
            let path = format!("{folder}/{name}.png");
            image::save_buffer(&path, shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8).unwrap();
            println!("{path}");
        }
        Err(why) => eprintln!("{name}: {why}"),
    }
}

fn walk(app: Rc<App>, mut left: std::vec::IntoIter<Step>) {
    let Some((name, wait, act)) = left.next() else {
        let _ = slint::quit_event_loop();
        return;
    };
    act(&app);
    Timer::single_shot(Duration::from_millis(wait), move || {
        save(&app, name);
        walk(app, left);
    });
}

fn main() {
    let wanted: Vec<String> = std::env::args().skip(1).collect();
    let steps: Vec<Step> =
        steps().into_iter().filter(|s| wanted.is_empty() || wanted.iter().any(|w| w == s.0)).collect();
    let app = App::new();
    app.show();
    if let (Some(window), Ok(size)) = (app.window(), std::env::var("SIZE")) {
        let (w, h) = size.split_once('x').expect("SIZE like 1240x800");
        window.window().set_size(slint::LogicalSize::new(w.parse().unwrap(), h.parse().unwrap()));
    }
    walk(app.clone(), steps.into_iter());
    slint::run_event_loop_until_quit().unwrap();
}
