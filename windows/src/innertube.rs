//! YouTube Music's own web interface, asked the way its web player asks.
//!
//! Every page is requested in English because the parser reads a few English
//! words back; the listener's region still goes with the request.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha1::{Digest, Sha1};

use crate::http::{self, Error, Result, BROWSER};
use crate::json::{at, find, text};

const MUSIC: &str = "https://music.youtube.com";
const YOUTUBE: &str = "https://www.youtube.com";
const WEB_REMIX: &str = "1.20260707.12.00";
const TIMEOUT: Duration = Duration::from_secs(15);

/// Who is asking. Without a cookie it is a guest.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub cookie: Option<String>,
    pub auth_user: Option<String>,
    pub page_id: Option<String>,
    pub sync_id: Option<String>,
    pub visitor: Option<String>,
    pub version: Option<String>,
}

fn session_cell() -> &'static Mutex<Session> {
    static CELL: OnceLock<Mutex<Session>> = OnceLock::new();
    CELL.get_or_init(Mutex::default)
}

pub fn session() -> Session {
    session_cell().lock().unwrap().clone()
}

pub fn set_session(session: Session) {
    *session_cell().lock().unwrap() = session;
}

pub fn signed_in() -> bool {
    session_cell().lock().unwrap().cookie.is_some()
}

fn region_cell() -> &'static Mutex<String> {
    static CELL: OnceLock<Mutex<String>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new("US".into()))
}

pub fn set_region(code: &str) {
    if code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic()) {
        *region_cell().lock().unwrap() = code.to_ascii_uppercase();
    }
}

fn region() -> String {
    region_cell().lock().unwrap().clone()
}

fn api(origin: &str) -> String {
    // Lets the tests reach the same service where only its API host is open.
    match std::env::var("BITCHORD_API") {
        Ok(base) => base,
        Err(_) => format!("{origin}/youtubei/v1"),
    }
}

fn cookie_value<'a>(cookie: &'a str, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|name| {
        cookie
            .split(';')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, value)| key.trim() == *name && !value.trim().is_empty())
            .map(|(_, value)| value.trim())
    })
}

/// The cookie Google signs web requests with; without it there is no account.
pub fn can_sign(cookie: &str) -> bool {
    cookie_value(cookie, &["SAPISID", "__Secure-3PAPISID", "__Secure-1PAPISID"]).is_some()
}

fn signature(cookie: &str, origin: &str) -> Option<String> {
    let secret = cookie_value(cookie, &["SAPISID", "__Secure-3PAPISID", "__Secure-1PAPISID"])?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let digest = Sha1::digest(format!("{now} {secret} {origin}"));
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    Some(format!("SAPISIDHASH {now}_{hex}"))
}

/// How one request differs from an ordinary page of the web player.
#[derive(Clone, Copy)]
struct Ask<'a> {
    endpoint: &'a str,
    query: &'a [(&'a str, &'a str)],
    anonymous: bool,
    client: (&'a str, &'a str, Option<&'a str>),
    region: bool,
}

impl<'a> Ask<'a> {
    fn page(endpoint: &'a str) -> Self {
        Self { endpoint, query: &[], anonymous: false, client: ("WEB_REMIX", "", Some("67")), region: true }
    }
}

fn send(ask: Ask, extra: Value) -> Result<Value> {
    let who = session();
    let who = if ask.anonymous { Session { visitor: who.visitor, ..Session::default() } } else { who };
    let version = match ask.client.1 {
        "" => who.version.clone().unwrap_or_else(|| WEB_REMIX.into()),
        fixed => fixed.into(),
    };

    let mut client = json!({ "clientName": ask.client.0, "clientVersion": version, "hl": "en" });
    if ask.region {
        client["gl"] = region().into();
    }
    if let Some(visitor) = &who.visitor {
        client["visitorData"] = visitor.as_str().into();
    }
    let mut user = json!({ "lockedSafetyMode": false });
    if let Some(id) = &who.sync_id {
        user["onBehalfOfUser"] = id.as_str().into();
    }
    let mut body = json!({ "context": { "client": client, "user": user, "request": { "useSsl": true } } });
    if let (Value::Object(body), Value::Object(extra)) = (&mut body, extra) {
        body.extend(extra);
    }

    let mut headers = vec![
        // The app's own name: Google turns away a client that claims to be a
        // browser and does not connect like one.
        ("User-Agent".to_owned(), http::APP.to_owned()),
        ("Origin".to_owned(), MUSIC.to_owned()),
        ("X-Origin".to_owned(), MUSIC.to_owned()),
        ("Referer".to_owned(), format!("{MUSIC}/")),
    ];
    // The bare API host the tests use turns the web player's own names away.
    let testing = std::env::var("BITCHORD_API").is_ok();
    if testing {
        headers.retain(|(name, _)| name == "User-Agent");
    }
    if let Some(id) = ask.client.2.filter(|_| !testing) {
        headers.push(("X-YouTube-Client-Name".into(), id.into()));
        headers.push(("X-YouTube-Client-Version".into(), version));
    }
    if let Some(visitor) = &who.visitor {
        headers.push(("X-Goog-Visitor-Id".into(), visitor.clone()));
    }
    if let Some(cookie) = &who.cookie {
        headers.push(("Cookie".into(), cookie.clone()));
        headers.push(("X-Goog-AuthUser".into(), who.auth_user.clone().unwrap_or_else(|| "0".into())));
        if let Some(page) = &who.page_id {
            headers.push(("X-Goog-PageId".into(), page.clone()));
        }
        if let Some(signed) = signature(cookie, MUSIC) {
            headers.push(("Authorization".into(), signed));
        }
    }
    let headers: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

    let mut query = ask.query.to_vec();
    query.push(("prettyPrint", "false"));
    let url = http::with_query(&format!("{}/{}", api(MUSIC), ask.endpoint), &query);
    let answer = http::retry(|| http::post(&url, &headers, &body.to_string(), TIMEOUT))?;
    let answer: Value =
        serde_json::from_str(&answer).map_err(|_| Error::Refused("YouTube Music sent an unreadable answer.".into()))?;

    // A guest keeps the first visitor id it is given, so pages stay consistent.
    if let Some(visitor) = text(&answer, "responseContext.visitorData") {
        let mut cell = session_cell().lock().unwrap();
        if cell.visitor.is_none() {
            cell.visitor = Some(visitor.to_owned());
        }
    }
    Ok(answer)
}

fn write(endpoint: &str, extra: Value) -> Result<Value> {
    if !signed_in() {
        return Err(Error::Refused("Sign in to YouTube Music to do that.".into()));
    }
    let answer = send(Ask::page(endpoint), extra)?;
    if let Some(why) = text(&answer, "error.message") {
        return Err(Error::Refused(why.to_owned()));
    }
    match text(&answer, "status") {
        Some(status) if status != "STATUS_SUCCEEDED" => {
            Err(Error::Refused("YouTube Music refused the change.".into()))
        }
        _ => Ok(answer),
    }
}

pub fn browse(id: &str, params: Option<&str>) -> Result<Value> {
    let mut extra = json!({ "browseId": id });
    if let Some(params) = params {
        extra["params"] = params.into();
    }
    send(Ask::page("browse"), extra)
}

pub fn more(token: &str) -> Result<Value> {
    let query = [("ctoken", token), ("continuation", token), ("type", "next")];
    send(Ask { query: &query, ..Ask::page("browse") }, json!({ "continuation": token }))
}

pub fn search(query: &str, params: Option<&str>) -> Result<Value> {
    let mut extra = json!({ "query": query });
    if let Some(params) = params {
        extra["params"] = params.into();
    }
    send(Ask::page("search"), extra)
}

/// Results while typing: asked as nobody, so half-typed words never reach the
/// account's search history.
pub fn search_typing(query: &str, params: Option<&str>) -> Result<Value> {
    let mut extra = json!({ "query": query });
    if let Some(params) = params {
        extra["params"] = params.into();
    }
    send(Ask { anonymous: true, ..Ask::page("search") }, extra)
}

pub fn search_more(token: &str) -> Result<Value> {
    let query = [("ctoken", token), ("continuation", token), ("type", "next")];
    send(Ask { query: &query, ..Ask::page("search") }, json!({ "continuation": token }))
}

pub fn suggestions(input: &str) -> Result<Value> {
    send(Ask::page("music/get_search_suggestions"), json!({ "input": input }))
}

/// The radio that starts from a song, with its Lyrics tab.
pub fn next(video_id: &str) -> Result<Value> {
    watch(video_id, &format!("RDAMVM{video_id}"))
}

pub fn watch(video_id: &str, playlist_id: &str) -> Result<Value> {
    let mut extra = json!({
        "enablePersistentPlaylistPanel": true,
        "playlistId": playlist_id,
        "isAudioOnly": true,
        "tunerSettingValue": "AUTOMIX_SETTING_NORMAL",
        "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": {
            "hasPersistentPlaylistPanel": true, "musicVideoType": "MUSIC_VIDEO_TYPE_ATV" } }
    });
    if !video_id.is_empty() {
        extra["videoId"] = video_id.into();
    }
    send(Ask::page("next"), extra)
}

/// The timed lyrics page, which only the phone app's identity is given.
pub fn timed_lyrics(browse_id: &str) -> Result<Value> {
    let ask = Ask { client: ("ANDROID_MUSIC", "7.21.50", None), ..Ask::page("browse") };
    send(ask, json!({ "browseId": browse_id }))
}

pub fn account_menu() -> Result<Value> {
    if !signed_in() {
        return Err(Error::Refused("Sign in to YouTube Music first.".into()));
    }
    send(Ask::page("account/account_menu"), Value::Object(Map::new()))
}

pub fn like(video_id: &str, liked: bool) -> Result<()> {
    let endpoint = if liked { "like/like" } else { "like/removelike" };
    write(endpoint, json!({ "target": { "videoId": video_id } })).map(drop)
}

pub fn save_playlist(playlist_id: &str, saved: bool) -> Result<()> {
    let endpoint = if saved { "like/like" } else { "like/removelike" };
    write(endpoint, json!({ "target": { "playlistId": playlist_id } })).map(drop)
}

pub fn follow(channel_id: &str, following: bool) -> Result<()> {
    let endpoint = if following { "subscription/subscribe" } else { "subscription/unsubscribe" };
    write(endpoint, json!({ "channelIds": [channel_id] })).map(drop)
}

pub fn create_playlist(title: &str, video_ids: &[String]) -> Result<String> {
    let answer = write(
        "playlist/create",
        json!({ "title": title, "description": "", "privacyStatus": "PRIVATE", "videoIds": video_ids }),
    )?;
    text(&answer, "playlistId")
        .map(str::to_owned)
        .ok_or_else(|| Error::Refused("The playlist was made, but YouTube Music did not say where.".into()))
}

pub fn delete_playlist(playlist_id: &str) -> Result<()> {
    write("playlist/delete", json!({ "playlistId": bare(playlist_id) })).map(drop)
}

fn edit_playlist(playlist_id: &str, actions: Value) -> Result<()> {
    write("browse/edit_playlist", json!({ "playlistId": bare(playlist_id), "actions": actions })).map(drop)
}

pub fn add_to_playlist(playlist_id: &str, video_id: &str) -> Result<()> {
    edit_playlist(playlist_id, json!([{ "action": "ACTION_ADD_VIDEO", "addedVideoId": video_id }]))
}

pub fn remove_from_playlist(playlist_id: &str, entry_id: &str, video_id: &str) -> Result<()> {
    edit_playlist(
        playlist_id,
        json!([{ "action": "ACTION_REMOVE_VIDEO", "setVideoId": entry_id, "removedVideoId": video_id }]),
    )
}

fn bare(playlist_id: &str) -> &str {
    playlist_id.strip_prefix("VL").unwrap_or(playlist_id)
}

/// Reads who the cookie acts as from the web player's own first page.
pub fn sign_in(cookie: &str) -> Result<Session> {
    if !can_sign(cookie) {
        return Err(Error::Refused("The sign-in did not finish. Try again.".into()));
    }
    let signed = signature(cookie, MUSIC).unwrap_or_default();
    let headers = [("User-Agent", BROWSER), ("Cookie", cookie), ("Authorization", signed.as_str())];
    let page = http::get(&format!("{MUSIC}/"), &headers, TIMEOUT)?;
    session_from_page(&page, cookie)
        .ok_or_else(|| Error::Refused("Google did not accept the sign-in. Try again.".into()))
}

fn session_from_page(page: &str, cookie: &str) -> Option<Session> {
    let field = |name: &str| {
        let start = page.find(&format!("\"{name}\""))? + name.len() + 2;
        let rest = page[start..].trim_start().strip_prefix(':')?.trim_start();
        let value = match rest.strip_prefix('"') {
            Some(quoted) => &quoted[..quoted.find('"')?],
            None => &rest[..rest.find([',', '}'])?],
        };
        Some(value.trim().to_owned()).filter(|v| !v.is_empty() && v != "null")
    };
    if field("LOGGED_IN")? != "true" {
        return None;
    }
    Some(Session {
        cookie: Some(cookie.to_owned()),
        auth_user: field("SESSION_INDEX"),
        page_id: field("DELEGATED_SESSION_ID"),
        sync_id: field("DATASYNC_ID").and_then(|raw| match raw.split_once("||") {
            Some((account, "")) => Some(account.to_owned()),
            Some((_, channel)) => Some(channel.to_owned()),
            None => Some(raw),
        }),
        visitor: field("VISITOR_DATA"),
        version: field("INNERTUBE_CLIENT_VERSION"),
    })
}

/// A visitor id that belongs to nobody, for one round of song requests.
pub fn new_visitor() -> Result<String> {
    if std::env::var("BITCHORD_API").is_ok() {
        let answer = send(Ask { anonymous: true, ..Ask::page("music/get_search_suggestions") }, json!({ "input": "a" }))?;
        return text(&answer, "responseContext.visitorData")
            .map(str::to_owned)
            .ok_or_else(|| Error::Refused("No visitor id.".into()));
    }
    let page = http::get(&format!("{YOUTUBE}/sw.js_data"), &[("User-Agent", BROWSER)], TIMEOUT)?;
    let start = page.find('[').unwrap_or(0);
    let data: Value = serde_json::from_str(&page[start..])
        .map_err(|_| Error::Refused("YouTube sent an unreadable answer.".into()))?;
    visitor_in(&data).ok_or_else(|| Error::Refused("YouTube gave no visitor id.".into()))
}

fn visitor_in(node: &Value) -> Option<String> {
    match node {
        Value::Array(items) => items.iter().find_map(visitor_in),
        Value::String(s)
            if s.len() >= 42
                && s.starts_with("Cg")
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_%-".contains(&b)) =>
        {
            Some(s.clone())
        }
        _ => None,
    }
}

/// One player request as a device. `headers` carries the device's own names.
pub fn player(client: Value, headers: http::Headers, video_id: &str) -> Result<Value> {
    let body = json!({
        "context": { "client": client },
        "videoId": video_id,
        "contentCheckOk": true,
        "racyCheckOk": true
    });
    let url = format!("{}/player?prettyPrint=false", api(YOUTUBE));
    let answer = http::retry(|| http::post(&url, headers, &body.to_string(), Duration::from_secs(8)))?;
    serde_json::from_str(&answer).map_err(|_| Error::Refused("YouTube sent an unreadable answer.".into()))
}

/// Where a song's lyrics page is, from its `next` answer.
pub fn lyrics_page(next: &Value) -> Option<String> {
    crate::json::find_all(next, "tabRenderer").into_iter().find_map(|tab| {
        let endpoint = find(tab, "browseEndpoint")?;
        let kind = at(endpoint, "browseEndpointContextSupportedConfigs.browseEndpointContextMusicConfig.pageType")?;
        (kind == "MUSIC_PAGE_TYPE_TRACK_LYRICS").then(|| text(endpoint, "browseId").map(str::to_owned))?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_account_from_the_page() {
        let page = r#"ytcfg.set({"LOGGED_IN":true,"SESSION_INDEX":"1","DATASYNC_ID":"111||222",
            "VISITOR_DATA":"Cgabc","INNERTUBE_CLIENT_VERSION":"1.2026","DELEGATED_SESSION_ID":"222"});"#;
        let s = session_from_page(page, "SAPISID=x").unwrap();
        assert_eq!(s.auth_user.as_deref(), Some("1"));
        assert_eq!(s.sync_id.as_deref(), Some("222"));
        assert_eq!(s.version.as_deref(), Some("1.2026"));
        assert!(session_from_page(r#"{"LOGGED_IN":false}"#, "SAPISID=x").is_none());
        let plain = session_from_page(r#"{"LOGGED_IN": true, "DATASYNC_ID": "111||"}"#, "SAPISID=x").unwrap();
        assert_eq!(plain.sync_id.as_deref(), Some("111"));
    }

    #[test]
    fn only_the_named_cookie_signs() {
        assert!(can_sign("a=1; __Secure-3PAPISID=abc/def"));
        assert!(!can_sign("NOTSAPISID=abc; b=2"));
        assert!(signature("SAPISID=abc", MUSIC).unwrap().starts_with("SAPISIDHASH "));
    }
}
