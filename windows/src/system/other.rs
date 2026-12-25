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
