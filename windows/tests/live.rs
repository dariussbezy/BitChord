//! Asks the real YouTube Music. Run with
//! `BITCHORD_API=https://youtubei.googleapis.com/youtubei/v1 cargo test --test live -- --ignored`.

use bitchord::model::{Filter, Kind};
use bitchord::{innertube, parser};

#[test]
#[ignore]
fn search_and_suggestions() {
    let page = innertube::search("adele hello", None).unwrap();
    let (top, rows) = parser::search(&page);
    println!("TOP {top:?}");
    rows.iter().take(8).for_each(|r| println!("  {:?} | {} | {}", r.kind, r.title, r.subtitle));
    assert!(rows.len() > 5);
    let songs = parser::search(&innertube::search_typing("adele hello", Filter::Songs.params()).unwrap()).1;
    songs.iter().take(5).for_each(|r| println!("  song {:?}", r.song.as_ref().unwrap()));
    assert!(songs.iter().all(|s| s.song.is_some()));
    assert!(songs[0].song.as_ref().unwrap().seconds > 100);
    let words = parser::suggestions(&innertube::suggestions("ade").unwrap());
    println!("{words:?}");
    assert!(!words.is_empty());
}

#[test]
#[ignore]
fn home_moods_and_charts() {
    let home = parser::feed(&innertube::browse("FEmusic_home", None).unwrap());
    println!("chips {:?}", home.chips.iter().map(|c| &c.title).collect::<Vec<_>>());
    for s in &home.shelves {
        println!("{} rows={} {} more={:?}", s.title, s.rows, s.items.len(), s.more_id);
    }
    assert!(!home.shelves.is_empty());
    let next = parser::feed(&innertube::more(home.more.as_deref().unwrap()).unwrap());
    println!("next page: {} shelves", next.shelves.len());
    assert!(!next.shelves.is_empty());
    let moods = parser::moods(&innertube::browse("FEmusic_moods_and_genres", None).unwrap());
    moods.iter().for_each(|(t, m)| println!("{t}: {}", m.len()));
    assert!(!moods.is_empty());
    let shelves = parser::feed(&innertube::browse(&moods[0].1[0].browse_id, moods[0].1[0].params.as_deref()).unwrap());
    println!("{}: {} shelves", moods[0].1[0].title, shelves.shelves.len());
    assert!(!shelves.shelves.is_empty());
    for id in ["FEmusic_charts", "FEmusic_new_releases", "FEmusic_explore"] {
        let feed = parser::feed(&innertube::browse(id, None).unwrap());
        println!("{id}: {:?}", feed.shelves.iter().map(|s| (&s.title, s.items.len())).collect::<Vec<_>>());
        assert!(!feed.shelves.is_empty(), "{id}");
    }
}

#[test]
#[ignore]
fn album_artist_playlist_radio() {
    let albums = parser::search(&innertube::search("adele 25", Filter::Albums.params()).unwrap()).1;
    let id = albums[0].browse_id.clone().unwrap();
    let album = parser::collection(&innertube::browse(&id, None).unwrap(), &id).unwrap();
    println!("ALBUM {} / {} / {} / {} songs, lib {:?} saved {:?}", album.title, album.subtitle, album.detail, album.songs.len(), album.library_id, album.saved);
    println!("  {:?}", album.songs[0]);
    assert!(album.songs.len() > 5 && album.songs[0].artist.contains("Adele"));

    let artist_id = album.channel_id.clone().unwrap();
    let artist = parser::artist(&innertube::browse(&artist_id, None).unwrap(), &artist_id);
    println!("ARTIST {} / {} / songs {} more {:?}", artist.title, artist.subtitle, artist.songs.len(), artist.more);
    artist.shelves.iter().for_each(|s| println!("  {} {} {:?}", s.title, s.items.len(), s.more_id));
    assert!(artist.songs.len() >= 5 && !artist.shelves.is_empty());

    let lists = parser::search(&innertube::search("top 100 songs", Filter::Playlists.params()).unwrap()).1;
    let id = lists.iter().find(|l| l.kind == Kind::Playlist).unwrap().browse_id.clone().unwrap();
    let playlist = parser::collection(&innertube::browse(&id, None).unwrap(), &id).unwrap();
    println!("PLAYLIST {} / {} / {} / {} songs more {}", playlist.title, playlist.subtitle, playlist.detail, playlist.songs.len(), playlist.more.is_some());
    assert!(playlist.songs.len() > 10);
    // The charts' playlist is short; Liked-size lists come in pages.
    if let Some(token) = &playlist.more {
        let (songs, _) = parser::more_songs(&innertube::more(token).unwrap());
        println!("  then {} more", songs.len());
        assert!(!songs.is_empty());
    }

    let next = innertube::next(&album.songs[0].id).unwrap();
    let radio = parser::queue(&next);
    println!("RADIO {} lyrics page {:?}", radio.len(), innertube::lyrics_page(&next));
    radio.iter().take(4).for_each(|s| println!("  {} - {} {}s", s.title, s.artist, s.seconds));
    assert!(radio.len() > 10);
}

#[test]
#[ignore]
fn lyrics_for_a_known_song() {
    std::env::set_var("BITCHORD_HOME", std::env::temp_dir().join("bitchord-live"));
    let songs = parser::search(&innertube::search_typing("adele hello", Filter::Songs.params()).unwrap()).1;
    let song = songs[0].song.clone().unwrap();
    let found = bitchord::lyrics::find(&song).unwrap();
    println!("{} · {} lines, synced {}, words {}", found.source, found.lines.len(), bitchord::lyrics::is_synced(&found.lines), bitchord::lyrics::has_words(&found.lines));
    found.lines.iter().take(6).for_each(|l| println!("  {:>6} {:?} {}", l.start, l.until, l.text));
    assert!(found.lines.len() > 20);
}
