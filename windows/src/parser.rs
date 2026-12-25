//! Turns YouTube Music's page answers into songs, shelves and pages.
//!
//! A port of the iPhone app's `InnertubeParser`, for English pages only.

use std::collections::HashSet;

use serde_json::Value;

use crate::json::{at, find, find_all, list, not_square, picture, runs, text};
use crate::model::{seconds_of, Account, Chip, Feed, Item, Kind, Mood, Page, Shelf, Song};

const PAGE_TYPE: &str = "browseEndpointContextSupportedConfigs.browseEndpointContextMusicConfig.pageType";
const COLUMN: &str = "musicResponsiveListItemFlexColumnRenderer.text";
const ROW_PICTURE: &str = "thumbnail.musicThumbnailRenderer.thumbnail.thumbnails";
const PLAY: &str = "overlay.musicItemThumbnailOverlayRenderer.content.musicPlayButtonRenderer.playNavigationEndpoint";
const VIDEO_TYPE: &str = "watchEndpoint.watchEndpointMusicSupportedConfigs.watchEndpointMusicConfig.musicVideoType";

fn is_length(part: &str) -> bool {
    seconds_of(part) > 0 && part.contains(':')
}

fn kind_word(part: &str) -> bool {
    matches!(
        part.trim().to_lowercase().as_str(),
        "song" | "video" | "album" | "single" | "ep" | "artist" | "playlist" | "podcast" | "episode" | "profile"
    )
}

/// "1.2M plays", "12 songs", "45 minutes": a count, not a name.
fn is_tally(part: &str) -> bool {
    let part = part.trim().to_lowercase();
    part.starts_with(|c: char| c.is_ascii_digit())
        && part.split_whitespace().skip(1).any(|word| {
            let word = word.trim_end_matches(&['s', ',', '+'][..]);
            matches!(
                word,
                "play" | "view" | "like" | "song" | "track" | "subscriber" | "episode" | "monthly" | "listener"
                    | "hour" | "minute" | "second" | "year" | "day" | "week" | "month"
            )
        })
}

fn credited(parts: &[&str]) -> Option<String> {
    let skip = parts.first().is_some_and(|p| kind_word(p)) as usize;
    parts[skip..].iter().find(|p| !is_length(p) && !is_tally(p)).map(|p| p.trim().to_owned())
}

#[derive(Clone, Default)]
struct Credits {
    artist_id: Option<String>,
    artist: Option<String>,
    album_id: Option<String>,
    album: Option<String>,
}

fn credits<'a>(all_runs: impl IntoIterator<Item = &'a Value>) -> Credits {
    let mut found = Credits::default();
    for run in all_runs {
        let Some(endpoint) = at(run, "navigationEndpoint.browseEndpoint") else { continue };
        let Some(id) = text(endpoint, "browseId") else { continue };
        let page = text(endpoint, PAGE_TYPE).unwrap_or_default();
        let name = text(run, "text").map(str::to_owned);
        if page.contains("ARTIST") && found.artist_id.is_none() {
            (found.artist_id, found.artist) = (Some(id.to_owned()), name);
        } else if page.contains("ALBUM") && found.album_id.is_none() {
            (found.album_id, found.album) = (Some(id.to_owned()), name);
        }
    }
    found
}

/// Every artist credited in a subtitle, "A, B & C" kept as "A, B, C".
fn artists_in(subtitle: &[Value]) -> Option<String> {
    let is_dot = |run: &Value| text(run, "text").is_some_and(|t| t.trim() == "•");
    let group = subtitle.split(is_dot).find(|group| {
        group.iter().any(|run| {
            at(run, "navigationEndpoint.browseEndpoint")
                .and_then(|e| text(e, PAGE_TYPE))
                .is_some_and(|p| p.contains("ARTIST"))
        })
    })?;
    let mut names: Vec<&str> = Vec::new();
    for name in group.iter().step_by(2).filter_map(|run| text(run, "text")).map(str::trim) {
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    (!names.is_empty()).then(|| names.join(", "))
}

fn explicit(node: &Value) -> bool {
    list(node, "badges").iter().chain(list(node, "subtitleBadges")).any(|badge| {
        text(badge, "musicInlineBadgeRenderer.icon.iconType").is_some_and(|icon| icon.contains("EXPLICIT"))
    })
}

fn is_video(node: &Value) -> Option<bool> {
    let kind = text(node, &format!("navigationEndpoint.{VIDEO_TYPE}")).or_else(|| text(node, &format!("{PLAY}.{VIDEO_TYPE}")))?;
    match kind {
        "MUSIC_VIDEO_TYPE_ATV" => Some(false),
        "MUSIC_VIDEO_TYPE_OMV" | "MUSIC_VIDEO_TYPE_UGC" => Some(true),
        _ => None,
    }
}

/// One row of a list, when it is a song.
fn row_song(row: &Value, fallback: &Credits) -> Option<Song> {
    let id = text(row, "playlistItemData.videoId").or_else(|| text(row, &format!("{PLAY}.watchEndpoint.videoId")))?;
    let columns = list(row, "flexColumns");
    let title = runs(columns.first()?, COLUMN);
    if title.trim().is_empty() {
        return None;
    }
    let subtitle_runs = columns.get(1).map(|c| list(c, &format!("{COLUMN}.runs"))).unwrap_or_default();
    let subtitle: String = subtitle_runs.iter().filter_map(|r| text(r, "text")).collect();
    let parts: Vec<&str> = subtitle.split(" • ").filter(|p| !p.trim().is_empty()).collect();
    let fixed = list(row, "fixedColumns")
        .iter()
        .map(|c| runs(c, "musicResponsiveListItemFixedColumnRenderer.text"))
        .find(|t| is_length(t));
    let length = parts.last().filter(|p| is_length(p)).map(|p| p.to_string()).or(fixed).unwrap_or_default();
    let named = credits(columns.iter().flat_map(|c| list(c, &format!("{COLUMN}.runs"))));
    let typed_video = parts.first().is_some_and(|p| p.eq_ignore_ascii_case("video"));

    Some(Song {
        id: id.to_owned(),
        title,
        artist: artists_in(subtitle_runs)
            .or(named.artist.filter(|n| !n.trim().is_empty()))
            .or_else(|| credited(&parts))
            .or(fallback.artist.clone())
            .unwrap_or_else(|| "Unknown artist".into()),
        picture: picture(row, ROW_PICTURE),
        seconds: seconds_of(&length),
        artist_id: named.artist_id.or(fallback.artist_id.clone()),
        album_id: named.album_id.or(fallback.album_id.clone()),
        album: named.album.or(fallback.album.clone()),
        video: typed_video || is_video(row).unwrap_or_else(|| not_square(row, ROW_PICTURE)),
        explicit: explicit(row),
        entry_id: text(row, "playlistItemData.playlistSetVideoId").map(str::to_owned),
        ..Song::default()
    })
}

/// One row of a list, when it opens an album, an artist or a playlist.
fn row_page(row: &Value) -> Option<Item> {
    let endpoint = at(row, "navigationEndpoint.browseEndpoint")?;
    let id = text(endpoint, "browseId")?;
    let columns = list(row, "flexColumns");
    let title = runs(columns.first()?, COLUMN);
    if title.trim().is_empty() {
        return None;
    }
    Some(Item {
        title,
        subtitle: columns.get(1).map(|c| runs(c, COLUMN)).unwrap_or_default(),
        picture: picture(row, ROW_PICTURE),
        kind: Kind::of_page(text(endpoint, PAGE_TYPE).unwrap_or_default(), id),
        browse_id: Some(id.to_owned()),
        params: text(endpoint, "params").map(str::to_owned),
        explicit: explicit(row),
        song: None,
    })
}

fn song_item(song: Song) -> Item {
    Item {
        title: song.title.clone(),
        subtitle: song.artist.clone(),
        picture: song.picture.clone(),
        explicit: song.explicit,
        song: Some(song),
        ..Item::default()
    }
}

/// A card: a picture with two lines under it.
fn card(node: &Value) -> Option<Item> {
    let title = runs(node, "title");
    if title.trim().is_empty() {
        return None;
    }
    const PICTURE: &str = "thumbnailRenderer.musicThumbnailRenderer.thumbnail.thumbnails";
    let subtitle = runs(node, "subtitle");
    let art = picture(node, PICTURE);
    let browse = at(node, "navigationEndpoint.browseEndpoint");
    let browse_id = browse.and_then(|b| text(b, "browseId"));
    if let Some(id) = browse_id.filter(|id| !id.starts_with("MPED")) {
        let kind = Kind::of_page(browse.and_then(|b| text(b, PAGE_TYPE)).unwrap_or_default(), id);
        // Podcasts and other pages this app has no screen for.
        if kind == Kind::Other {
            return None;
        }
        return Some(Item {
            title,
            subtitle,
            picture: art,
            browse_id: Some(id.to_owned()),
            params: browse.and_then(|b| text(b, "params")).map(str::to_owned),
            kind,
            explicit: explicit(node),
            song: None,
        });
    }
    let id = text(node, "navigationEndpoint.watchEndpoint.videoId").or(browse_id.and_then(|b| b.strip_prefix("MPED")))?;
    let subtitle_runs = list(node, "subtitle.runs");
    let parts: Vec<&str> = subtitle.split(" • ").filter(|p| !p.trim().is_empty()).collect();
    let named = credits(subtitle_runs);
    let wide = not_square(node, PICTURE) || text(node, "aspectRatio").is_some_and(|a| a.contains("16_9"));
    let mut item = song_item(Song {
        id: id.to_owned(),
        title,
        artist: artists_in(subtitle_runs).or_else(|| credited(&parts)).unwrap_or_else(|| "Unknown artist".into()),
        picture: art,
        artist_id: named.artist_id,
        album_id: named.album_id,
        album: named.album,
        video: is_video(node).unwrap_or(wide),
        explicit: explicit(node),
        ..Song::default()
    });
    item.subtitle = subtitle;
    Some(item)
}

fn more_endpoint(header: &Value) -> Option<&Value> {
    list(header, "title.runs")
        .iter()
        .find_map(|run| at(run, "navigationEndpoint.browseEndpoint"))
        .or_else(|| at(header, "moreContentButton.buttonRenderer.navigationEndpoint.browseEndpoint"))
        .or_else(|| at(header, "navigationEndpoint.browseEndpoint"))
}

fn any_item(node: &Value) -> Option<Item> {
    if let Some(two) = at(node, "musicTwoRowItemRenderer") {
        return card(two);
    }
    let row = at(node, "musicResponsiveListItemRenderer")?;
    row_song(row, &Credits::default()).map(song_item).or_else(|| row_page(row).filter(|p| p.kind != Kind::Other))
}

fn carousel(node: &Value) -> Option<Shelf> {
    let header = at(node, "header.musicCarouselShelfBasicHeaderRenderer").unwrap_or(&Value::Null);
    let contents = list(node, "contents");
    let items: Vec<Item> = contents.iter().filter_map(any_item).filter(|i| !i.song.as_ref().is_some_and(|s| s.video)).collect();
    if items.is_empty() {
        return None;
    }
    let title = runs(header, "title");
    let more = more_endpoint(header);
    Some(Shelf {
        rows: at(&contents[0], "musicResponsiveListItemRenderer").is_some() && items[0].song.is_some(),
        title: if title.trim().is_empty() { "For You".into() } else { title },
        strapline: runs(header, "strapline"),
        more_id: more.and_then(|m| text(m, "browseId")).map(str::to_owned),
        more_params: more.and_then(|m| text(m, "params")).map(str::to_owned),
        items,
    })
}

fn plain_shelf(node: &Value) -> Option<Shelf> {
    let items: Vec<Item> = list(node, "contents").iter().filter_map(any_item).collect();
    if items.is_empty() {
        return None;
    }
    let more = more_endpoint(node).or_else(|| at(node, "bottomEndpoint.browseEndpoint"));
    Some(Shelf {
        title: runs(node, "title"),
        rows: items[0].song.is_some(),
        more_id: more.and_then(|m| text(m, "browseId")).map(str::to_owned),
        more_params: more.and_then(|m| text(m, "params")).map(str::to_owned),
        items,
        ..Shelf::default()
    })
}

fn shelves_in(root: &Value) -> Vec<Shelf> {
    fn walk(node: &Value, out: &mut Vec<Shelf>) {
        match node {
            Value::Object(map) => {
                for (key, value) in map {
                    match key.as_str() {
                        "musicCarouselShelfRenderer" => out.extend(carousel(value)),
                        "musicShelfRenderer" => out.extend(plain_shelf(value)),
                        "gridRenderer" => {
                            let items: Vec<Item> = list(value, "items").iter().filter_map(any_item).collect();
                            if !items.is_empty() {
                                out.push(Shelf {
                                    title: runs(value, "header.gridHeaderRenderer.title"),
                                    items,
                                    ..Shelf::default()
                                });
                            }
                        }
                        _ => walk(value, out),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

pub fn continuation(root: &Value) -> Option<String> {
    find(root, "continuationItemRenderer")
        .and_then(|node| find(node, "continuationCommand"))
        .and_then(|command| text(command, "token"))
        .or_else(|| find(root, "nextContinuationData").and_then(|d| text(d, "continuation")))
        .map(str::to_owned)
}

pub fn feed(root: &Value) -> Feed {
    let mut chips: Vec<Chip> = Vec::new();
    for chip in find_all(root, "chipCloudChipRenderer") {
        let title = runs(chip, "text").trim().to_owned();
        let endpoint = at(chip, "navigationEndpoint.browseEndpoint");
        let home = endpoint.and_then(|e| text(e, "browseId")) == Some("FEmusic_home");
        if let Some(params) = endpoint.and_then(|e| text(e, "params")).filter(|_| home && !title.is_empty()) {
            if title != "Podcasts" && !chips.iter().any(|c| c.title == title) {
                chips.push(Chip { title, params: params.to_owned() });
            }
        }
    }
    Feed { shelves: shelves_in(root), chips, more: continuation(root) }
}

pub fn moods(root: &Value) -> Vec<(String, Vec<Mood>)> {
    find_all(root, "gridRenderer")
        .into_iter()
        .filter_map(|grid| {
            let title = runs(grid, "header.gridHeaderRenderer.title");
            let items: Vec<Mood> = list(grid, "items")
                .iter()
                .filter_map(|item| {
                    let button = at(item, "musicNavigationButtonRenderer")?;
                    let endpoint = at(button, "clickCommand.browseEndpoint")?;
                    Some(Mood {
                        title: runs(button, "buttonText"),
                        browse_id: text(endpoint, "browseId")?.to_owned(),
                        params: text(endpoint, "params").map(str::to_owned),
                        color: at(button, "solid.leftStripeColor").and_then(Value::as_u64).unwrap_or(0xff55_5555) as u32,
                    })
                })
                .collect();
            (!items.is_empty() && title != "For you").then_some((title, items))
        })
        .collect()
}

pub fn suggestions(root: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for node in find_all(root, "searchSuggestionRenderer") {
        let query = text(node, "navigationEndpoint.searchEndpoint.query")
            .map(str::to_owned)
            .unwrap_or_else(|| runs(node, "suggestion"));
        if !query.trim().is_empty() && !out.contains(&query) {
            out.push(query);
        }
    }
    out
}

/// A page of search results: the top result first, then every row once.
pub fn search(root: &Value) -> (Option<Item>, Vec<Item>) {
    let mut seen = HashSet::new();
    let mut top = None;
    let mut rows = Vec::new();
    let mut card_artist = Credits::default();
    for card in find_all(root, "musicCardShelfRenderer") {
        let art = picture(card, ROW_PICTURE);
        let title = runs(card, "title");
        let subtitle = runs(card, "subtitle");
        if let Some(endpoint) = at(card, "onTap.browseEndpoint") {
            let Some(id) = text(endpoint, "browseId") else { continue };
            let kind = Kind::of_page(text(endpoint, PAGE_TYPE).unwrap_or_default(), id);
            if kind == Kind::Artist {
                card_artist = Credits { artist_id: Some(id.into()), artist: Some(title.clone()), ..Credits::default() };
            }
            if top.is_none() && kind != Kind::Other && seen.insert(id.to_owned()) {
                top = Some(Item { title, subtitle, picture: art, kind, browse_id: Some(id.into()), ..Item::default() });
            }
        } else if let Some(id) = text(card, "onTap.watchEndpoint.videoId") {
            let subtitle_runs = list(card, "subtitle.runs");
            let parts: Vec<&str> = subtitle.split(" • ").filter(|p| !p.trim().is_empty()).collect();
            let named = credits(subtitle_runs);
            let video = parts.first().is_some_and(|p| p.eq_ignore_ascii_case("video")) || not_square(card, ROW_PICTURE);
            let song = Song {
                id: id.to_owned(),
                title,
                artist: artists_in(subtitle_runs).or_else(|| credited(&parts)).unwrap_or_else(|| "Unknown artist".into()),
                picture: art,
                seconds: parts.last().map(|p| seconds_of(p)).unwrap_or(0),
                artist_id: named.artist_id,
                album_id: named.album_id,
                album: named.album,
                explicit: explicit(card),
                video,
                ..Song::default()
            };
            if top.is_none() && !video && seen.insert(song.id.clone()) {
                top = Some(song_item(song));
            }
        }
    }
    for row in find_all(root, "musicResponsiveListItemRenderer") {
        let item = match row_page(row) {
            Some(page) if page.kind != Kind::Other => page,
            Some(_) => continue,
            None => match row_song(row, &card_artist) {
                Some(song) if !song.video => song_item(song),
                _ => continue,
            },
        };
        let key = item.song.as_ref().map(|s| s.id.clone()).or(item.browse_id.clone()).unwrap_or_default();
        if seen.insert(key) {
            rows.push(item);
        }
    }
    (top, rows)
}

fn distinct(songs: impl IntoIterator<Item = Song>) -> Vec<Song> {
    let mut seen = HashSet::new();
    songs.into_iter().filter(|s| seen.insert((s.id.clone(), s.entry_id.clone()))).collect()
}

pub fn songs(root: &Value) -> Vec<Song> {
    distinct(find_all(root, "musicResponsiveListItemRenderer").into_iter().filter_map(|r| row_song(r, &Credits::default())))
}

/// Playlists, albums and artists of a library page.
pub fn library(root: &Value) -> Vec<Item> {
    let mut seen = HashSet::new();
    find_all(root, "musicTwoRowItemRenderer")
        .into_iter()
        .filter_map(card)
        .chain(find_all(root, "musicResponsiveListItemRenderer").into_iter().filter_map(row_page))
        .filter(|item| item.kind != Kind::Other)
        .filter(|item| item.browse_id.clone().is_some_and(|id| seen.insert(id)))
        .collect()
}

pub fn artist(root: &Value, id: &str) -> Page {
    let empty = Value::Null;
    let header = at(root, "header").unwrap_or(&empty);
    let main = find(header, "musicImmersiveHeaderRenderer")
        .or_else(|| find(header, "musicVisualHeaderRenderer"))
        .or_else(|| find(header, "musicHeaderRenderer"))
        .unwrap_or(&empty);
    let name = runs(main, "title");
    let me = Credits { artist: Some(name.clone()), artist_id: Some(id.to_owned()), ..Credits::default() };

    let mut songs = Vec::new();
    let mut shelves = Vec::new();
    let mut all_songs = None;
    let sections = list(
        root,
        "contents.singleColumnBrowseResultsRenderer.tabs.0.tabRenderer.content.sectionListRenderer.contents",
    );
    for section in sections {
        if let Some(shelf) = at(section, "musicShelfRenderer") {
            songs.extend(
                list(shelf, "contents")
                    .iter()
                    .filter_map(|r| row_song(at(r, "musicResponsiveListItemRenderer")?, &me)),
            );
            all_songs = all_songs.or_else(|| more_endpoint(shelf).and_then(|m| text(m, "browseId")).map(str::to_owned));
        }
        if let Some(shelf) = at(section, "musicCarouselShelfRenderer").and_then(carousel) {
            shelves.push(shelf);
        }
    }
    let button = find(main, "subscribeButtonRenderer").unwrap_or(&empty);
    let first = |path: &str| list(main, path).first().and_then(|r| text(r, "text")).unwrap_or_default().to_owned();
    Page {
        id: id.to_owned(),
        kind: Kind::Artist,
        title: name,
        subtitle: first("monthlyListenerCount.runs"),
        about: about(root),
        picture: find(header, "musicThumbnailRenderer").and_then(|t| picture(t, "thumbnail.thumbnails")),
        songs,
        shelves,
        more: all_songs,
        channel_id: text(button, "channelId").map(str::to_owned),
        following: at(button, "subscribed").and_then(Value::as_bool),
        ..Page::default()
    }
}

fn about(root: &Value) -> Option<String> {
    let shelf = find(root, "musicDescriptionShelfRenderer").map(|d| runs(d, "description"));
    shelf
        .filter(|t| !t.trim().is_empty())
        .or_else(|| find(root, "musicImmersiveHeaderRenderer").map(|h| runs(h, "description")))
        .filter(|t| !t.trim().is_empty())
}

/// An album or a playlist.
pub fn collection(root: &Value, id: &str) -> Option<Page> {
    let header = find(root, "musicResponsiveHeaderRenderer").or_else(|| find(root, "musicDetailHeaderRenderer"))?;
    let strapline = runs(header, "straplineTextOne");
    let subtitle = runs(header, "subtitle");
    let second = runs(header, "secondSubtitle");
    let art = find(header, "musicThumbnailRenderer").and_then(|t| picture(t, "thumbnail.thumbnails"));
    let kind = Kind::of(id);

    // An album's rows name neither the album nor, often, the artist.
    let mut credit = credits(list(header, "straplineTextOne.runs").iter().chain(list(header, "subtitle.runs")));
    if kind == Kind::Album {
        credit.artist = credit.artist.or(Some(strapline.clone())).filter(|a| !a.trim().is_empty());
        credit.album = Some(runs(header, "title"));
        credit.album_id = Some(id.to_owned());
    } else {
        credit = Credits::default();
    }

    let body = at(root, "contents.twoColumnBrowseResultsRenderer.secondaryContents").unwrap_or(root);
    let playlist = find(body, "musicPlaylistShelfRenderer");
    let rows = match playlist.or_else(|| find(body, "musicShelfRenderer")) {
        Some(shelf) => list(shelf, "contents"),
        None => &[],
    };
    let mut songs = distinct(
        rows.iter().filter_map(|r| row_song(at(r, "musicResponsiveListItemRenderer")?, &credit)),
    );
    for song in &mut songs {
        song.picture = song.picture.take().or_else(|| art.clone());
        // Album rows carry no picture, which must not read as a video.
        if kind == Kind::Album {
            song.video = false;
        }
    }

    let buttons = list(header, "buttons");
    let save = buttons.iter().find_map(|b| {
        let toggle = at(b, "toggleButtonRenderer")?;
        (text(toggle, "defaultIcon.iconType") == Some("BOOKMARK_BORDER")
            || text(toggle, "toggledIcon.iconType") == Some("BOOKMARK"))
        .then_some(toggle)
    });
    let play = buttons.iter().find_map(|b| at(b, "musicPlayButtonRenderer.playNavigationEndpoint"));
    let library_id = play
        .and_then(|p| text(p, "watchPlaylistEndpoint.playlistId").or_else(|| text(p, "watchEndpoint.playlistId")))
        .map(str::to_owned);
    let editable = find(root, "musicEditablePlaylistDetailHeaderRenderer").is_some()
        || find_all(header, "menuNavigationItemRenderer")
            .iter()
            .any(|i| matches!(text(i, "icon.iconType"), Some("DELETE" | "EDIT")));

    Some(Page {
        id: id.to_owned(),
        kind,
        title: runs(header, "title"),
        subtitle: if strapline.trim().is_empty() { subtitle.clone() } else { strapline },
        detail: match kind {
            Kind::Album => [subtitle, second].into_iter().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(" • "),
            _ => second,
        },
        about: about(root),
        picture: art,
        songs,
        shelves: shelves_in(root).into_iter().filter(|s| !s.rows && !s.title.is_empty()).collect(),
        // Only the list's own token: the page's leads to other playlists.
        more: playlist.and_then(continuation),
        library_id,
        saved: save.map(|s| at(s, "isToggled").and_then(Value::as_bool).unwrap_or(false)),
        channel_id: credit.artist_id,
        owned: editable,
        ..Page::default()
    })
}

/// More rows of a long playlist.
pub fn more_songs(root: &Value) -> (Vec<Song>, Option<String>) {
    (songs(root), continuation(root))
}

/// The songs of a radio, the seed first.
pub fn queue(root: &Value) -> Vec<Song> {
    let songs = find_all(root, "playlistPanelVideoRenderer").into_iter().filter_map(|row| {
        let title = runs(row, "title");
        let id = text(row, "videoId").filter(|_| !title.trim().is_empty())?;
        let byline = list(row, "longBylineText.runs");
        let named = credits(byline);
        let artist: String =
            byline.iter().filter_map(|r| text(r, "text")).take_while(|t| !t.contains('•')).collect::<String>();
        Some(Song {
            id: id.to_owned(),
            title,
            artist: if artist.trim().is_empty() { "Unknown artist".into() } else { artist.trim().to_owned() },
            picture: picture(row, "thumbnail.thumbnails"),
            seconds: seconds_of(&runs(row, "lengthText")),
            artist_id: named.artist_id,
            album_id: named.album_id,
            album: named.album,
            video: is_video(row).unwrap_or(false),
            explicit: explicit(row),
            ..Song::default()
        })
    });
    distinct(songs)
}

/// Whether the account already likes a song, from its `next` answer.
pub fn liked(root: &Value, video_id: &str) -> Option<bool> {
    let row = find_all(root, "playlistPanelVideoRenderer")
        .into_iter()
        .find(|r| text(r, "videoId") == Some(video_id))?;
    find(row, "likeButtonRenderer").and_then(|b| text(b, "likeStatus")).map(|s| s == "LIKE")
}

pub fn account(root: &Value) -> Option<Account> {
    let header = find(root, "activeAccountHeaderRenderer")?;
    let name = runs(header, "accountName");
    (!name.trim().is_empty()).then(|| Account {
        name,
        email: Some(runs(header, "email")).filter(|e| !e.is_empty()).unwrap_or_else(|| runs(header, "channelHandle")),
        picture: picture(header, "accountPhoto.thumbnails"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_not_names() {
        assert!(is_tally("1.2M plays"));
        assert!(is_tally("12 songs"));
        assert!(is_tally("45 minutes, 3 seconds"));
        assert!(!is_tally("50 Cent"));
        assert!(!is_tally("21 Savage"));
        assert!(!is_tally("Adele"));
        assert_eq!(credited(&["Song", "50 Cent", "3:13"]).as_deref(), Some("50 Cent"));
    }
}
