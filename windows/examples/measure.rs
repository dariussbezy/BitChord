//! What the app costs in each state: processor time, memory, frames drawn.
//! Linux only, because it reads /proc. `cargo run --release --example measure`

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use bitchord::app::ui::{App as Page, Play, Side};
use bitchord::app::App;
use slint::platform::WindowEvent;
use slint::{ComponentHandle, RenderingState, Timer};

thread_local!(static FRAMES: Cell<u32> = const { Cell::new(0) });

fn processor() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let fields: Vec<&str> = stat.rsplit(')').next().unwrap().split_whitespace().collect();
    (fields[11].parse::<f64>().unwrap() + fields[12].parse::<f64>().unwrap()) / 100.0
}

/// Memory this process alone holds, in MB: what files and libraries share with
/// others is not counted.
fn memory() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("RssAnon")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<f64>().unwrap() / 1024.0
}

type Step = (&'static str, fn(&Rc<App>));

fn page(app: &Rc<App>, then: impl FnOnce(Page<'_>)) {
    if let Some(w) = app.window() {
        then(w.global::<Page>());
    }
}

fn play(app: &Rc<App>, then: impl FnOnce(Play<'_>)) {
    if let Some(w) = app.window() {
        then(w.global::<Play>());
    }
}

const STEPS: [Step; 7] = [
    ("window open, nothing playing", |_| {}),
    ("playing, looking at a page", |app| page(app, |g| g.invoke_play_song(0))),
    ("playing, lyrics word by word", |app| {
        play(app, |p| {
            p.set_side(Side::Lyrics);
            p.set_open(true);
            p.invoke_opened(true);
        })
    }),
    ("a full-screen game in front", |app| {
        std::env::set_var("BITCHORD_GAME", "1");
        play(app, |p| p.invoke_opened(true));
    }),
    ("playing, window closed", |app| {
        std::env::remove_var("BITCHORD_GAME");
        if let Some(w) = app.window() {
            w.window().dispatch_event(WindowEvent::CloseRequested);
        }
    }),
    ("opened again", |app| app.show()),
    ("paused", |app| play(app, |p| p.invoke_toggle())),
];

fn walk(app: Rc<App>, at: usize) {
    let Some((name, act)) = STEPS.get(at) else {
        let _ = slint::quit_event_loop();
        return;
    };
    act(&app);
    if at == 0 || at == 5 {
        if let Some(w) = app.window() {
            let _ = w.window().set_rendering_notifier(|state, _| {
                if matches!(state, RenderingState::AfterRendering) {
                    FRAMES.with(|f| f.set(f.get() + 1));
                }
            });
        }
    }
    // Two seconds to settle, then five that count.
    Timer::single_shot(Duration::from_secs(2), move || {
        let (start, before) = (Instant::now(), processor());
        FRAMES.with(|f| f.set(0));
        Timer::single_shot(Duration::from_secs(5), move || {
            let seconds = start.elapsed().as_secs_f64();
            println!(
                "{name:<32} {:>5.1}% of one core  {:>5.0} MB  {:>5.1} frames/s",
                (processor() - before) / seconds * 100.0,
                memory(),
                FRAMES.with(Cell::get) as f64 / seconds,
            );
            walk(app, at + 1);
        });
    });
}

fn main() {
    let app = App::new();
    app.show();
    app.go("pc");
    Timer::single_shot(Duration::from_secs(1), {
        let app = app.clone();
        move || walk(app, 0)
    });
    slint::run_event_loop_until_quit().unwrap();
}
