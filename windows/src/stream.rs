//! Finds a song's audio on YouTube and brings it to a file.
//!
//! The visionOS player identity answers ordinary songs with plain addresses:
//! no script to run, no token to mint, and every byte range is served. It is
//! asked as nobody, so the account never takes part in it. Two phone-like
//! identities follow for the few songs it declines.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::http::{self, Error, Result};
use crate::innertube;
use crate::json::{at, list, text};
use crate::store::{self, Quality};

const SAFARI: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 \
(KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const VISITOR_LIFETIME: Duration = Duration::from_secs(6 * 3600);

#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub url: String,
    pub kbps: u32,
    pub opus: bool,
    pub length: Option<u64>,
    pub loudness_db: Option<f64>,
    pub seconds: Option<f64>,
    /// The largest range this identity is served at full speed.
    pub chunk: u64,
}

struct Identity {
    client: fn(&str) -> Value,
    agent: &'static str,
    number: &'static str,
    version: &'static str,
    chunk: u64,
}

const IDENTITIES: [Identity; 3] = [
    Identity {
        client: |visitor| {
            json!({ "clientName": "VISIONOS", "clientVersion": "1.02", "deviceMake": "Apple",
                "deviceModel": "RealityDevice17,1", "userAgent": SAFARI, "osName": "visionOS",
                "osVersion": "26.5.23O471", "hl": "en", "gl": "US", "visitorData": visitor })
        },
        agent: SAFARI,
        number: "101",
        version: "1.02",
        chunk: 1 << 20,
    },
    Identity {
        client: |visitor| {
            json!({ "clientName": "ANDROID_VR", "clientVersion": "1.65.10", "deviceMake": "Oculus",
                "deviceModel": "Quest 3", "osName": "Android", "osVersion": "12L", "androidSdkVersion": 32,
                "hl": "en", "gl": "US", "visitorData": visitor })
        },
        agent: "com.google.android.apps.youtube.vr.oculus/1.65.10 \
(Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
        number: "28",
        version: "1.65.10",
        chunk: 512 << 10,
    },
    Identity {
        client: |visitor| {
            json!({ "clientName": "IOS", "clientVersion": "21.29.1", "deviceMake": "Apple",
                "deviceModel": "iPhone16,2", "osName": "iPhone", "osVersion": "18.5.22F70",
                "hl": "en", "gl": "US", "visitorData": visitor })
        },
        agent: "com.google.ios.youtube/21.29.1 (iPhone16,2; U; CPU iOS 18_5 like Mac OS X;)",
        number: "5",
        version: "21.29.1",
        chunk: 1 << 20,
    },
];

fn visitor(fresh: bool) -> Result<String> {
    static KEPT: Mutex<Option<(String, Instant)>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap();
    if let Some((id, at)) = kept.as_ref().filter(|_| !fresh) {
        if at.elapsed() < VISITOR_LIFETIME {
            return Ok(id.clone());
        }
    }
    let id = innertube::new_visitor()?;
    *kept = Some((id.clone(), Instant::now()));
    Ok(id)
}

/// After "confirm you're not a bot" nothing helps but leaving YouTube alone.
fn challenged_until() -> &'static Mutex<Option<Instant>> {
    static UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
    &UNTIL
}

fn bot_check() -> Error {
    Error::Refused("YouTube asks this network to confirm it is not a bot. Try again in a few minutes.".into())
}

pub fn resolve(video_id: &str, quality: Quality, skip: usize) -> Result<Stream> {
    if challenged_until().lock().unwrap().is_some_and(|until| Instant::now() < until) {
        return Err(bot_check());
    }
    let mut refusal = Error::Refused("This song can't be played right now.".into());
    let mut challenges = 0;
    for (index, identity) in IDENTITIES.iter().enumerate().skip(skip) {
        let id = visitor(index > skip)?;
        let headers = [
            ("User-Agent", identity.agent),
            ("X-YouTube-Client-Name", identity.number),
            ("X-YouTube-Client-Version", identity.version),
            ("X-Goog-Visitor-Id", id.as_str()),
        ];
        let answer = match innertube::player((identity.client)(&id), &headers, video_id) {
            Ok(answer) => answer,
            Err(why @ Error::Transport(_)) => return Err(why),
            Err(why) => {
                refusal = why;
                continue;
            }
        };
        match pick(&answer, quality, identity.chunk) {
            Ok(stream) => return Ok(stream),
            Err(why) => {
                challenges += why.contains("not a bot") as usize;
                if !why.is_empty() {
                    refusal = Error::Refused(why);
                }
            }
        }
    }
    if challenges >= IDENTITIES.len() - skip.min(IDENTITIES.len()) && challenges > 0 {
        *challenged_until().lock().unwrap() = Some(Instant::now() + Duration::from_secs(120));
        return Err(bot_check());
    }
    Err(refusal)
}

/// The best ready audio of a player answer, or why there is none.
fn pick(answer: &Value, quality: Quality, chunk: u64) -> std::result::Result<Stream, String> {
    if text(answer, "playabilityStatus.status") != Some("OK") {
        return Err(text(answer, "playabilityStatus.reason").unwrap_or_default().replace('’', "'"));
    }
    let number = |node: &Value, key: &str| {
        at(node, key).and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
    };
    let mut formats: Vec<Stream> = list(answer, "streamingData.adaptiveFormats")
        .iter()
        .filter_map(|format| {
            let mime = text(format, "mimeType").filter(|m| m.starts_with("audio/"))?;
            let url = text(format, "url").filter(|u| ready(u))?;
            Some(Stream {
                url: url.to_owned(),
                kbps: (number(format, "bitrate").unwrap_or(0) / 1000) as u32,
                opus: mime.contains("opus"),
                length: number(format, "contentLength"),
                loudness_db: at(answer, "playerConfig.audioConfig.loudnessDb").and_then(Value::as_f64),
                seconds: number(answer, "videoDetails.lengthSeconds").map(|s| s as f64).filter(|s| *s > 0.0),
                chunk,
            })
        })
        .collect();
    formats.sort_by_key(|f| (f.kbps, f.opus));
    let chosen = match quality {
        Quality::High => formats.pop(),
        Quality::Saver => formats.iter().rev().find(|f| f.kbps <= 80).cloned().or_else(|| formats.into_iter().next()),
    };
    chosen.ok_or_default()
}

trait OrDefault<T> {
    fn ok_or_default(self) -> std::result::Result<T, String>;
}

impl<T> OrDefault<T> for Option<T> {
    fn ok_or_default(self) -> std::result::Result<T, String> {
        self.ok_or_else(String::new)
    }
}

/// An address that can be read as it is: Google's media host, nothing left to
/// unscramble.
fn ready(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let Some((host, path)) = rest.split_once('/') else { return false };
    (host == "googlevideo.com" || host.ends_with(".googlevideo.com"))
        && path.starts_with("videoplayback?")
        && !path["videoplayback?".len()..].split('&').any(|p| p.starts_with("n="))
}

/// A song on its way to a file, or already there.
///
/// The sound engine reads the file while it grows: `<path>.grow` marks it as
/// arriving and `<path>.complete` as finished.
pub struct Fetch {
    pub path: PathBuf,
    pub info: Mutex<Info>,
    state: Mutex<State>,
    changed: Condvar,
    cancel: AtomicBool,
}

#[derive(Clone, Debug, Default)]
pub struct Info {
    pub kbps: u32,
    pub loudness_db: Option<f64>,
    pub seconds: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    Starting,
    Playable,
    Done,
    Failed(String),
}

fn mark(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

impl Fetch {
    fn set(&self, state: State) {
        *self.state.lock().unwrap() = state;
        self.changed.notify_all();
    }

    fn wait(&self, until: impl Fn(&State) -> bool, limit: Duration) -> std::result::Result<(), String> {
        let deadline = Instant::now() + limit;
        let mut state = self.state.lock().unwrap();
        loop {
            match &*state {
                State::Failed(why) => return Err(why.clone()),
                now if until(now) => return Ok(()),
                _ => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("The song is taking too long to load.".into());
            }
            state = self.changed.wait_timeout(state, left).unwrap().0;
        }
    }

    /// Returns once enough has arrived to start playing.
    pub fn wait_playable(&self) -> std::result::Result<(), String> {
        self.wait(|s| matches!(s, State::Playable | State::Done), Duration::from_secs(30))
    }

    pub fn wait_done(&self, limit: Duration) -> std::result::Result<(), String> {
        self.wait(|s| *s == State::Done, limit)
    }

    pub fn is_done(&self) -> bool {
        *self.state.lock().unwrap() == State::Done
    }

    pub fn has_failed(&self) -> bool {
        matches!(*self.state.lock().unwrap(), State::Failed(_))
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

fn active() -> &'static Mutex<HashMap<String, Arc<Fetch>>> {
    static ACTIVE: OnceLock<Mutex<HashMap<String, Arc<Fetch>>>> = OnceLock::new();
    ACTIVE.get_or_init(Mutex::default)
}

fn songs_dir() -> PathBuf {
    store::cache_dir().join("songs")
}

fn file_name(video_id: &str, quality: Quality) -> String {
    match quality {
        Quality::High => format!("{video_id}.audio"),
        Quality::Saver => format!("{video_id}.s.audio"),
    }
}

/// What was learned about a kept song, beside its file.
fn read_info(path: &Path) -> Info {
    let value: Option<Value> = fs::read(mark(path, ".info")).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let value = value.unwrap_or_default();
    Info {
        kbps: value["kbps"].as_u64().unwrap_or(0) as u32,
        loudness_db: value["loudness"].as_f64(),
        seconds: value["seconds"].as_f64(),
    }
}

/// The song's file: the download, the kept copy, or a new fetch, in that order.
pub fn open(video_id: &str, quality: Quality) -> Arc<Fetch> {
    let ready_file = |path: PathBuf| {
        let info = read_info(&path);
        Arc::new(Fetch {
            path,
            info: Mutex::new(info),
            state: Mutex::new(State::Done),
            changed: Condvar::new(),
            cancel: AtomicBool::new(false),
        })
    };
    let downloaded = store::downloads_dir().join(file_name(video_id, Quality::High));
    if downloaded.exists() {
        return ready_file(downloaded);
    }
    let mut active = active().lock().unwrap();
    active.retain(|_, fetch| !fetch.has_failed() && !fetch.cancelled());
    let path = songs_dir().join(file_name(video_id, quality));
    let key = path.to_string_lossy().into_owned();
    if let Some(fetch) = active.get(&key) {
        return fetch.clone();
    }
    if path.exists() && !mark(&path, ".grow").exists() {
        let _ = fs::write(mark(&path, ".complete"), b"1");
        return ready_file(path);
    }
    let fetch = Arc::new(Fetch {
        path,
        info: Mutex::default(),
        state: Mutex::new(State::Starting),
        changed: Condvar::new(),
        cancel: AtomicBool::new(false),
    });
    active.insert(key.clone(), fetch.clone());
    drop(active);
    let id = video_id.to_owned();
    let task = fetch.clone();
    std::thread::Builder::new()
        .name("song-fetch".into())
        .spawn(move || {
            match bring(&task, |skip| resolve(&id, quality, skip)) {
                Ok(()) => task.set(State::Done),
                Err(why) => {
                    clean(&task.path);
                    task.set(State::Failed(why.to_string()));
                }
            }
            self::active().lock().unwrap().remove(&key);
        })
        .expect("a thread for the download");
    fetch
}

fn clean(path: &Path) {
    for file in [path.to_owned(), mark(path, ".grow"), mark(path, ".complete"), mark(path, ".info")] {
        let _ = fs::remove_file(file);
    }
}

fn disk(error: std::io::Error) -> Error {
    match error.raw_os_error() {
        Some(28 | 112) => Error::Refused("The disk is full.".into()),
        _ => Error::Refused(format!("Can't write to the disk: {error}")),
    }
}

/// Enough for the engine to read the header and start.
const PLAYABLE: u64 = 192 * 1024;

/// `find` names the song's address; its argument skips identities that failed.
fn bring(fetch: &Fetch, find: impl Fn(usize) -> Result<Stream>) -> Result<()> {
    if let Some(folder) = fetch.path.parent() {
        fs::create_dir_all(folder).map_err(disk)?;
    }
    clean(&fetch.path);
    let mut stream = find(0)?;
    fs::write(mark(&fetch.path, ".grow"), b"").map_err(disk)?;
    let mut file = File::create(&fetch.path).map_err(disk)?;
    let (mut have, mut tries) = (0u64, 0usize);
    let mut total = stream.length;
    note_info(fetch, &stream);

    while total.is_none_or(|t| have < t) {
        if fetch.cancelled() {
            return Err(Error::Refused("Stopped.".into()));
        }
        let end = total.map_or(have + stream.chunk, |t| (have + stream.chunk).min(t)) - 1;
        let range = format!("bytes={have}-{end}");
        let reply = http::fetch(&stream.url, &[("Range", &range)], Duration::from_secs(20), stream.chunk + 1);
        match reply {
            Ok(reply) if reply.status == 206 && media(&reply.content_type) && !reply.body.is_empty() => {
                file.write_all(&reply.body).map_err(disk)?;
                have += reply.body.len() as u64;
                tries = 0;
                if total.is_none() && (reply.body.len() as u64) < stream.chunk {
                    total = Some(have);
                }
                if have >= PLAYABLE || total.is_some_and(|t| have >= t) {
                    let mut state = fetch.state.lock().unwrap();
                    if *state == State::Starting {
                        *state = State::Playable;
                        fetch.changed.notify_all();
                    }
                }
            }
            Ok(reply) if reply.status == 416 && have > 0 => total = Some(have),
            Ok(_) | Err(Error::Status(_)) if tries < 3 => {
                // The address was refused or ran out. A new one continues the
                // same file only when it is the very same recording.
                tries += 1;
                let fresh = find(tries.min(IDENTITIES.len() - 1))?;
                if have > 0 && (fresh.length != stream.length || fresh.opus != stream.opus) {
                    return Err(Error::Refused("The song stopped arriving.".into()));
                }
                total = fresh.length;
                stream = fresh;
                note_info(fetch, &stream);
            }
            Err(Error::Transport(_)) if tries < 5 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(500 << tries));
            }
            Ok(_) => return Err(Error::Refused("YouTube refused this song.".into())),
            Err(why) => return Err(why),
        }
    }
    file.sync_data().map_err(disk)?;
    drop(file);
    let info = fetch.info.lock().unwrap().clone();
    let note = json!({ "kbps": info.kbps, "loudness": info.loudness_db, "seconds": info.seconds });
    let _ = fs::write(mark(&fetch.path, ".info"), note.to_string());
    // `.complete` stays: a reader that opened the file while it grew looks for
    // it at the last byte, and would otherwise wait there for more.
    fs::write(mark(&fetch.path, ".complete"), b"").map_err(disk)?;
    fs::remove_file(mark(&fetch.path, ".grow")).map_err(disk)
}

fn media(content_type: &str) -> bool {
    ["audio/", "video/", "application/octet-stream"].iter().any(|kind| content_type.starts_with(kind))
}

fn note_info(fetch: &Fetch, stream: &Stream) {
    *fetch.info.lock().unwrap() =
        Info { kbps: stream.kbps, loudness_db: stream.loudness_db, seconds: stream.seconds };
}

/// Keeps a song for good, outside the cache that empties itself.
pub fn download(video_id: &str, progress: impl Fn(f32)) -> std::result::Result<(), String> {
    let target = store::downloads_dir().join(file_name(video_id, Quality::High));
    if target.exists() {
        return Ok(());
    }
    let fetch = open(video_id, Quality::High);
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        match fetch.wait_done(Duration::from_millis(400)) {
            Ok(()) => break,
            Err(why) if fetch.has_failed() || Instant::now() > deadline => return Err(why),
            Err(_) => {
                let info = fetch.info.lock().unwrap().clone();
                let expected = info.kbps as f64 * 125.0 * info.seconds.unwrap_or(200.0);
                let have = fs::metadata(&fetch.path).map(|m| m.len()).unwrap_or(0) as f64;
                progress((have / expected.max(1.0)).min(0.99) as f32);
            }
        }
    }
    let copy = || -> std::io::Result<()> {
        fs::create_dir_all(store::downloads_dir())?;
        let part = mark(&target, ".part");
        fs::copy(&fetch.path, &part)?;
        let _ = fs::copy(mark(&fetch.path, ".info"), mark(&target, ".info"));
        fs::rename(part, &target)
    };
    copy().map_err(|e| disk(e).to_string())
}

pub fn remove_download(video_id: &str) {
    let path = store::downloads_dir().join(file_name(video_id, Quality::High));
    let _ = fs::remove_file(mark(&path, ".info"));
    let _ = fs::remove_file(path);
}

/// Stops fetching songs nobody is waiting for any more and keeps the cache to
/// its size. `wanted` are the songs playing now and next.
pub fn tidy(wanted: &[String], limit_mb: u64) {
    for (path, fetch) in active().lock().unwrap().iter() {
        let name = Path::new(path).file_name().unwrap_or_default().to_string_lossy();
        if !wanted.iter().any(|id| name.starts_with(id.as_str())) {
            fetch.cancel();
        }
    }
    store::trim(&songs_dir(), limit_mb * 1024 * 1024, wanted);
}

/// Half-written songs left by a crash.
pub fn sweep() {
    let Ok(entries) = fs::read_dir(songs_dir()) else { return };
    for path in entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "grow")) {
        clean(&path.with_extension(""));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer() -> Value {
        let url = |n: &str| format!("https://rr1---sn-x.googlevideo.com/videoplayback?itag={n}&c=VISIONOS");
        json!({
            "playabilityStatus": { "status": "OK" },
            "videoDetails": { "lengthSeconds": "215" },
            "playerConfig": { "audioConfig": { "loudnessDb": -3.5 } },
            "streamingData": { "adaptiveFormats": [
                { "mimeType": "video/mp4; codecs=\"avc1\"", "bitrate": 900000, "url": url("137") },
                { "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 65000, "url": url("250"), "contentLength": "900" },
                { "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 130000, "url": url("140"), "contentLength": "3000" },
                { "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 141000, "url": url("251"), "contentLength": "3100" },
                { "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 999000, "url": url("9&n=scrambled") }
            ] }
        })
    }

    #[test]
    fn picks_the_best_ready_audio() {
        let best = pick(&answer(), Quality::High, 1).unwrap();
        assert_eq!((best.kbps, best.opus, best.length), (141, true, Some(3100)));
        assert_eq!((best.loudness_db, best.seconds), (Some(-3.5), Some(215.0)));
        assert_eq!(pick(&answer(), Quality::Saver, 1).unwrap().kbps, 65);
    }

    /// Serves `song` in ranges and refuses the requests `refuse` names.
    fn server(song: Vec<u8>, refuse: &'static [usize]) -> String {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/song", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for (count, socket) in listener.incoming().enumerate() {
                let mut socket = socket.unwrap();
                let mut range = (0, 0);
                for line in BufReader::new(socket.try_clone().unwrap()).lines() {
                    let line = line.unwrap().to_lowercase();
                    if let Some(asked) = line.strip_prefix("range: bytes=") {
                        let (from, to) = asked.split_once('-').unwrap();
                        range = (from.parse::<usize>().unwrap(), to.parse::<usize>().unwrap());
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                let answer = if refuse.contains(&count) {
                    b"HTTP/1.1 403 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                } else {
                    let part = &song[range.0..(range.1 + 1).min(song.len())];
                    let head = format!(
                        "HTTP/1.1 206 Part\r\nContent-Type: audio/webm\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        part.len()
                    );
                    [head.as_bytes(), part].concat()
                };
                let _ = socket.write_all(&answer);
            }
        });
        url
    }

    fn new_fetch(name: &str) -> Fetch {
        let path = std::env::temp_dir().join(format!("bitchord-fetch-{}-{name}", std::process::id())).join("song.audio");
        Fetch {
            path,
            info: Mutex::default(),
            state: Mutex::new(State::Starting),
            changed: Condvar::new(),
            cancel: AtomicBool::new(false),
        }
    }

    fn stream(url: &str, length: Option<u64>) -> Stream {
        Stream { url: url.into(), kbps: 128, opus: true, length, loudness_db: Some(-2.0), seconds: Some(9.0), chunk: 100_000 }
    }

    #[test]
    fn a_song_arrives_whole_even_when_a_part_is_refused() {
        let song: Vec<u8> = (0..450_321u32).map(|i| (i * 7 % 251) as u8).collect();
        let url = server(song.clone(), &[2]);
        let fetch = new_fetch("whole");
        let asked = Mutex::new(Vec::new());
        bring(&fetch, |skip| {
            asked.lock().unwrap().push(skip);
            Ok(stream(&url, Some(450_321)))
        })
        .unwrap();
        assert_eq!(fs::read(&fetch.path).unwrap(), song);
        assert_eq!(*asked.lock().unwrap(), [0, 1], "a refusal moves on to the next identity");
        assert_eq!(*fetch.state.lock().unwrap(), State::Playable);
        assert!(mark(&fetch.path, ".complete").exists() && !mark(&fetch.path, ".grow").exists());
        assert_eq!(read_info(&fetch.path).loudness_db, Some(-2.0));
        fs::remove_dir_all(fetch.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_song_of_unknown_length_ends_where_it_ends() {
        let song = vec![7u8; 230_000];
        let url = server(song.clone(), &[]);
        let fetch = new_fetch("unknown");
        bring(&fetch, |_| Ok(stream(&url, None))).unwrap();
        assert_eq!(fs::read(&fetch.path).unwrap(), song);
        fs::remove_dir_all(fetch.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn another_recording_never_continues_a_song() {
        let url = server(vec![1; 400_000], &[1]);
        let fetch = new_fetch("other");
        let result = bring(&fetch, |skip| Ok(stream(&url, Some(400_000 + skip as u64))));
        assert!(result.is_err());
        fs::remove_dir_all(fetch.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn says_why_there_is_nothing() {
        let no = json!({ "playabilityStatus": { "status": "UNPLAYABLE", "reason": "Sign in to confirm you’re not a bot" } });
        assert!(pick(&no, Quality::High, 1).unwrap_err().contains("not a bot"));
        assert!(!ready("https://evil.com/videoplayback?a=1"));
        assert!(!ready("http://a.googlevideo.com/videoplayback?a=1"));
    }
}
