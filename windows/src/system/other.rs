//! Stand-ins, so the app can be run and tested away from Windows.

use std::io::Result;

pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.to_vec())
}

pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.to_vec())
}

/// Whether Windows keeps this app's volume itself. Not here.
pub fn set_app_volume(_: f32) -> bool {
    false
}

pub fn app_volume() -> Option<f32> {
    None
}

/// Whether something fills the screen, most likely a game.
pub fn game_running() -> bool {
    std::env::var_os("BITCHORD_GAME").is_some()
}

/// Puts the calling thread behind everything the listener is doing.
pub fn background_thread() {}

pub enum MediaCommand {
    Show,
    Player(crate::player::Msg),
}

/// The system's own media controls.
pub struct Media;

impl Media {
    pub fn new(_: impl Fn(MediaCommand) + Send + Sync + 'static) -> Option<Self> {
        None
    }

    pub fn show(&self, _: Option<&crate::model::Song>, _: bool, _: f64, _: f64, _: bool) {}
}

pub fn region() -> Option<String> {
    None
}

/// Whether one of this app's own windows is the one being used.
pub fn in_front() -> bool {
    std::env::var_os("BITCHORD_AWAY").is_none()
}

pub fn polish_window(_: &str) -> bool {
    true
}
pub fn polish_floating(_: &str) -> bool {
    true
}

pub fn floating_place() -> Option<(i32, i32)> {
    None
}

pub fn give_back_memory() {}

pub fn copy(_: &str) {}
pub fn show_file(_: &str) {}
pub fn open_sound_settings() {}

pub fn starts_with_windows() -> bool {
    false
}

pub fn start_with_windows(_: bool) {}

pub fn pick_folder() -> Option<std::path::PathBuf> {
    None
}

/// Opens Google's sign-in and returns the cookie, or an empty error when the
/// window was simply closed.
pub fn sign_in_window() -> std::result::Result<String, String> {
    Err("Signing in works on Windows only.".into())
}

/// Whether this is the first BitChord running; a second one wakes the first.
pub fn first_instance(_: impl Fn() + Send + 'static) -> bool {
    true
}

pub fn sign_in_process() -> i32 {
    1
}

pub fn interface_thread() {}
