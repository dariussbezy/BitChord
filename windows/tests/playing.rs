//! Plays real files on this machine's sound output. Run with `--ignored`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bitchord::model::Song;
use bitchord::player::{Event, Msg, Player, Sleep};
use bitchord::store::{edit_settings, store, Repeat};

fn songs() -> Vec<Song> {
    let dir = std::env::var("TONES").expect("TONES names a folder with t1..t3.flac");
    (1..=3)
        .map(|i| Song {
            id: format!("file:t{i}"),
            title: format!("Tone {i}"),
            artist: "Test".into(),
            path: Some(format!("{dir}/t{i}.flac")),
            seconds: 24,
            ..Song::default()
        })
        .collect()
}

fn until(what: &str, seconds: u64, check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(seconds), "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("{what}: {:?}", start.elapsed());
}

#[test]
#[ignore]
fn a_whole_session() {
    let home = std::env::temp_dir().join(format!("bitchord-play-{}", std::process::id()));
    std::env::set_var("BITCHORD_HOME", &home);
    edit_settings(|s| {
        s.autoplay = false;
        s.automix = false;
    });
    let notices = Arc::new(Mutex::new(Vec::new()));
    let heard = notices.clone();
    let player = Player::new(move |e| {
        if let Event::Notice(text) = e {
            heard.lock().unwrap().push(text);
        }
    });
    let title = || player.view().song.map(|s| s.title).unwrap_or_default();

    player.send(Msg::Play { songs: songs(), index: 0, context: "Tones".into() });
    until("first sound", 5, || player.position() > 0.3);
    assert_eq!((title().as_str(), player.view().seconds.round()), ("Tone 1", 24.0));

    player.send(Msg::Pause);
    until("paused", 2, || !player.view().playing);
    std::thread::sleep(Duration::from_millis(300));
    let at = player.position();
    std::thread::sleep(Duration::from_millis(700));
    assert!((player.position() - at).abs() < 0.05, "moved while paused");
    player.send(Msg::Toggle);
    until("goes on", 2, || player.position() > at + 0.3);

    player.send(Msg::Seek(10.0));
    until("seeks", 2, || (10.0..12.0).contains(&player.position()));
    until("runs into the second song by itself", 18, || title() == "Tone 2");
    assert!(player.position() < 2.0);
    // Heard for more than half its length, so it counts.
    until("the listen is kept", 2, || store().history.iter().any(|p| p.song.title == "Tone 1"));

    player.send(Msg::Next);
    until("next", 3, || title() == "Tone 3" && player.position() < 3.0 && player.position() > 0.2);
    player.send(Msg::Previous);
    until("previous", 3, || title() == "Tone 2" && player.position() > 0.2);

    // A mix: with Automix the songs overlap before the first one ends.
    edit_settings(|s| s.automix = true);
    player.send(Msg::SettingsChanged);
    player.send(Msg::Seek(10.0));
    until("the mix is planned", 6, || player.view().mix.is_some());
    let (start, end) = player.view().mix.unwrap();
    println!("mix from {start:.1} to {end:.1}");
    assert!(end - start > 3.0 && end <= 24.5);
    until("hands over while mixing", 16, || title() == "Tone 3");

    player.send(Msg::SetRepeat(Repeat::One));
    player.send(Msg::Sleep(Sleep::EndOfSong));
    player.send(Msg::Seek(22.0));
    until("stops at the end of the song", 8, || !player.view().playing);
    assert_eq!(title(), "Tone 3");
    assert!(notices.lock().unwrap().is_empty(), "{:?}", notices.lock().unwrap());

    player.quit();
    assert_eq!(store().resume.queue.len(), 3);
    std::fs::remove_dir_all(home).unwrap();
}
