//! Pictures: fetched once, kept small, and only as many as are on screen.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use image::imageops::{self, FilterType};
use image::RgbaImage;
use sha1::{Digest, Sha1};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::{http, model, store};

type Pixels = SharedPixelBuffer<Rgba8Pixel>;
type Key = (String, u32);

struct Kept {
    picture: Image,
    bytes: usize,
    seen: i32,
}

/// Lives on the interface thread.
pub struct Art {
    kept: RefCell<HashMap<Key, Kept>>,
    asked: RefCell<HashSet<Key>>,
    /// Addresses that led nowhere; not asked again this session.
    broken: RefCell<HashSet<Key>>,
    now: Cell<i32>,
    work: Sender<Key>,
}

/// Memory for pictures that are not on screen any more.
const SPARE: usize = 24 * 1024 * 1024;
const WORKERS: usize = 4;

impl Art {
    /// `arrived` is called from a worker with each finished picture.
    pub fn new(arrived: impl Fn(Key, Option<Pixels>) + Send + Sync + 'static) -> Self {
        let (work, jobs) = channel();
        let jobs: Arc<Mutex<Receiver<Key>>> = Arc::new(Mutex::new(jobs));
        let arrived = Arc::new(arrived);
        for _ in 0..WORKERS {
            let (jobs, arrived) = (jobs.clone(), arrived.clone());
            let _ = std::thread::Builder::new().name("pictures".into()).spawn(move || loop {
                let Ok(key) = jobs.lock().unwrap().recv() else { return };
                let picture = load(&key.0, key.1).map(|p| pixels(&p));
                arrived(key, picture);
            });
        }
        Self {
            kept: RefCell::default(),
            asked: RefCell::default(),
            broken: RefCell::default(),
            now: Cell::new(0),
            work,
        }
    }

    /// The picture, or an empty one while it is on its way.
    pub fn get(&self, url: &str, px: i32) -> Image {
        if url.is_empty() {
            return Image::default();
        }
        let key = (url.to_owned(), px.clamp(16, 1600) as u32);
        if let Some(kept) = self.kept.borrow_mut().get_mut(&key) {
            kept.seen = self.now.get();
            return kept.picture.clone();
        }
        if !self.broken.borrow().contains(&key) && self.asked.borrow_mut().insert(key.clone()) {
            let _ = self.work.send(key);
        }
        Image::default()
    }

    pub fn put(&self, key: Key, picture: Option<Pixels>) {
        self.asked.borrow_mut().remove(&key);
        match picture {
            Some(pixels) => {
                let bytes = pixels.as_bytes().len();
                let kept = Kept { picture: Image::from_rgba8(pixels), bytes, seen: self.now.get() };
                self.kept.borrow_mut().insert(key, kept);
            }
            None => {
                self.broken.borrow_mut().insert(key);
            }
        }
    }

    /// Moves the clock everything on screen watches, and lets go of the oldest
    /// pictures nothing has asked for since it last moved.
    pub fn tick(&self) -> i32 {
        let now = self.now.get();
        let mut kept = self.kept.borrow_mut();
        let mut spare: Vec<(i32, usize, Key)> =
            kept.iter().filter(|(_, k)| k.seen < now).map(|(key, k)| (k.seen, k.bytes, key.clone())).collect();
        let mut total: usize = spare.iter().map(|s| s.1).sum();
        spare.sort();
        for (_, bytes, key) in spare {
            if total <= SPARE {
                break;
            }
            kept.remove(&key);
            total -= bytes;
        }
        self.now.set(now + 1);
        now + 1
    }

    pub fn clear(&self) {
        self.kept.borrow_mut().clear();
        self.broken.borrow_mut().clear();
    }
}

pub fn dir() -> PathBuf {
    store::cache_dir().join("pictures")
}

fn load(url: &str, px: u32) -> Option<RgbaImage> {
    let bytes = if let Some(path) = url.strip_prefix("file:") {
        embedded(path)?
    } else {
        let url = model::sized(url, px);
        let name: String = Sha1::digest(&url).iter().map(|b| format!("{b:02x}")).collect();
        let file = dir().join(name);
        match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(_) => {
                let reply = http::fetch(&url, &[("User-Agent", http::APP)], Duration::from_secs(15), 8 << 20).ok()?;
                if reply.status != 200 {
                    return None;
                }
                let _ = fs::create_dir_all(dir());
                let _ = fs::write(&file, &reply.body);
                reply.body
            }
        }
    };
    let picture = image::load_from_memory(&bytes).ok()?.into_rgba8();
    Some(fit(picture, px))
}

/// The cover inside an audio file.
fn embedded(path: &str) -> Option<Vec<u8>> {
    Some(native_core::read_track_metadata(path.to_owned())?.artwork).filter(|a| !a.is_empty())
}

/// Smaller than asked is left alone; larger is brought down to size.
fn fit(picture: RgbaImage, px: u32) -> RgbaImage {
    let small = picture.width().min(picture.height());
    if small <= px + px / 4 {
        return picture;
    }
    let scale = px as f64 / small as f64;
    let size = |side: u32| ((side as f64 * scale).round() as u32).max(1);
    imageops::resize(&picture, size(picture.width()), size(picture.height()), FilterType::Triangle)
}

fn pixels(picture: &RgbaImage) -> Pixels {
    SharedPixelBuffer::clone_from_slice(picture.as_raw(), picture.width(), picture.height())
}

/// The soft field of colour behind the player, made once per song so that
/// showing it costs no more than showing a picture.
pub fn backdrop(url: &str) -> Option<Pixels> {
    let cover = load(url, 96)?;
    Some(pixels(&soften(&cover)))
}

fn soften(cover: &RgbaImage) -> RgbaImage {
    let small = imageops::resize(cover, 28, 28, FilterType::Triangle);
    let soft = imageops::blur(&small, 3.6);
    // Cut away the edge, where the blur has nothing to mix with.
    let inner = imageops::crop_imm(&soft, 3, 3, 22, 22).to_image();
    let mut wide = imageops::resize(&inner, 512, 512, FilterType::CatmullRom);
    let mut grain = 0x9e37_79b9_u32;
    for pixel in wide.pixels_mut() {
        let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(|c| c as f32);
        let grey = 0.3 * r + 0.59 * g + 0.11 * b;
        // Bright covers are held down so white words stay readable on them.
        let hold = if grey > 118.0 { 118.0 / grey } else { 1.0 };
        grain ^= grain << 13;
        grain ^= grain >> 17;
        grain ^= grain << 5;
        // A speck of noise hides the steps a slow gradient shows on 8 bits.
        let speck = (grain & 255) as f32 / 255.0 - 0.5;
        for (channel, value) in [r, g, b].into_iter().enumerate() {
            let vivid = grey + (value - grey) * 1.35;
            pixel[channel] = (vivid * hold * 0.86 + speck).clamp(0.0, 255.0) as u8;
        }
        pixel[3] = 255;
    }
    wide
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn backdrops_are_dark_enough_for_white_words() {
        for color in [[255, 255, 255, 255], [250, 240, 40, 255], [10, 10, 12, 255]] {
            let soft = soften(&RgbaImage::from_pixel(96, 96, Rgba(color)));
            let p = soft.get_pixel(200, 300);
            let grey = 0.3 * p[0] as f32 + 0.59 * p[1] as f32 + 0.11 * p[2] as f32;
            assert!(grey <= 112.0, "{color:?} became {p:?}");
        }
    }

    #[test]
    fn pictures_shrink_to_what_is_shown() {
        assert_eq!(fit(RgbaImage::new(1000, 500), 100).dimensions(), (200, 100));
        assert_eq!(fit(RgbaImage::new(110, 110), 100).dimensions(), (110, 110));
    }
}
