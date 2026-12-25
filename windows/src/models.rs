//! The two small models Automix listens with: beats, and singing.
//!
//! Fetched once from the project's own releases and trusted only after their
//! digest matches. Without them songs still overlap, just not on the beat.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::http;
use crate::store;

struct Model {
    file: &'static str,
    url: &'static str,
    bytes: u64,
    digest: &'static str,
}

const BEATS: Model = Model {
    file: "beat_this.onnx",
    url: "https://github.com/bagumamartin/BitChord/releases/download/model-beat-this-final0-v1/beat_this_full_int8.onnx",
    bytes: 23_478_460,
    digest: "9f10e5efa37d3e120da2121141825fe54b23b487b32dd25a54f89039fd8f85cb",
};
const VOICES: Model = Model {
    file: "vocals_umxhq_int8.onnx",
    url: "https://github.com/bagumamartin/BitChord/releases/download/model-umxhq-vocals-v1/vocals_umxhq_int8.onnx",
    bytes: 23_209_009,
    digest: "7eba6bebce0cc2e2d3b5c0e490a8074e66ce27f64170c6802b245740dcaf21ef",
};

const NONE: u8 = 0;
const BUSY: u8 = 1;
const READY: u8 = 2;
static STATE: AtomicU8 = AtomicU8::new(NONE);

pub fn ready() -> bool {
    STATE.load(Ordering::Acquire) == READY
}

fn path(model: &Model) -> PathBuf {
    store::data_dir().join("models").join(model.file)
}

fn have(model: &Model) -> bool {
    fs::metadata(path(model)).is_ok_and(|m| m.len() == model.bytes)
}

fn bring(model: &Model) -> Result<(), String> {
    if have(model) {
        return Ok(());
    }
    let reply = http::fetch(model.url, &[("User-Agent", http::APP)], Duration::from_secs(300), model.bytes + 1)
        .map_err(|e| e.to_string())?;
    let digest: String = Sha256::digest(&reply.body).iter().map(|b| format!("{b:02x}")).collect();
    if reply.status != 200 || digest != model.digest {
        return Err(format!("{} did not arrive whole", model.file));
    }
    let target = path(model);
    let part = target.with_extension("part");
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(target.parent().unwrap_or(&target))?;
        let mut file = fs::File::create(&part)?;
        file.write_all(&reply.body)?;
        file.sync_data()?;
        fs::rename(&part, &target)
    };
    write().map_err(|e| e.to_string())
}

/// Gets the models ready in the background, then calls `done`. Safe to call at
/// any time.
pub fn prepare(done: impl FnOnce() + Send + 'static) {
    if STATE.compare_exchange(NONE, BUSY, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("models".into()).spawn(move || {
        crate::system::background_thread();
        let result = bring(&BEATS).and_then(|()| bring(&VOICES));
        let loaded = result.is_ok()
            && native_core::configure_analyzer(
                path(&BEATS).to_string_lossy().into_owned(),
                path(&VOICES).to_string_lossy().into_owned(),
            );
        if let Err(why) = result {
            eprintln!("automix models: {why}");
        }
        STATE.store(if loaded { READY } else { NONE }, Ordering::Release);
        done();
    });
}
