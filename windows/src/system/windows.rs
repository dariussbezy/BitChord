//! Everything that asks Windows for something.

use std::cell::Cell;
use std::ffi::c_void;
use std::io::{Error, Read, Result};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

use windows::core::{w, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls, SystemMediaTransportControlsButton as Button,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::GetUserDefaultGeoName;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::Media::Audio::*;
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::model::Song;
use crate::player::Msg;

const APP_ID: PCWSTR = w!("BitChord.Desktop");
const NO_CONSOLE: u32 = 0x0800_0000;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

// ---- Secrets

fn crypt(data: &[u8], keep: bool) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the input is only read; the output is Windows' own memory, copied
    // and then freed with the call its documentation names.
    unsafe {
        let done = if keep {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        };
        done.map_err(Error::other)?;
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(bytes)
    }
}

/// Encrypted for this Windows user, on this computer.
pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
    crypt(data, true)
}

pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    crypt(data, false)
}

// ---- Volume

/// COM for the calling thread, once. A thread that already has it in another
/// form keeps that form, which serves as well.
fn com() {
    thread_local!(static READY: Cell<bool> = const { Cell::new(false) });
    if !READY.replace(true) {
        // SAFETY: no pointers; a refusal means COM is already there.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    }
}

/// Called first of all on the interface thread, which must hold COM the way
/// windows need it before anything else there asks for it differently.
pub fn interface_thread() {
    // SAFETY: as above.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
}

/// This app's slider in the volume mixer of Windows.
fn mixer() -> windows::core::Result<ISimpleAudioVolume> {
    com();
    // SAFETY: plain COM calls on interfaces owned here.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let sessions: IAudioSessionManager = device.Activate(CLSCTX_ALL, None)?;
        sessions.GetSimpleAudioVolume(None, 0)
    }
}

/// Sets this app's volume in Windows' own mixer; false when Windows won't.
pub fn set_app_volume(volume: f32) -> bool {
    // SAFETY: a COM call on an interface owned here.
    mixer().and_then(|m| unsafe { m.SetMasterVolume(volume.clamp(0.0, 1.0), std::ptr::null()) }).is_ok()
}

pub fn app_volume() -> Option<f32> {
    // SAFETY: as above.
    mixer().and_then(|m| unsafe { m.GetMasterVolume() }).ok()
}

// ---- Games

fn window_process(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: writes one integer.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

/// Whether something fills the screen, most likely a game.
pub fn game_running() -> bool {
    // SAFETY: questions about windows; a window that closes meanwhile makes
    // them fail, which reads as "no".
    unsafe {
        match SHQueryUserNotificationState() {
            Ok(QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_BUSY | QUNS_PRESENTATION_MODE) => {
                if window_process(GetForegroundWindow()) != std::process::id() {
                    return true;
                }
            }
            _ => {}
        }
        // Games in a borderless window do not always count as full screen.
        let front = GetForegroundWindow();
        if front.is_invalid() || window_process(front) == std::process::id() {
            return false;
        }
        let mut name = [0u16; 64];
        let length = GetClassNameW(front, &mut name) as usize;
        let name = String::from_utf16_lossy(&name[..length]);
        if matches!(name.as_str(), "WorkerW" | "Progman" | "Shell_TrayWnd" | "XamlExplorerHostIslandWindow") {
            return false;
        }
        let framed = GetWindowLongPtrW(front, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        let mut place = RECT::default();
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let known = GetWindowRect(front, &mut place).is_ok()
            && GetMonitorInfoW(MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST), &mut monitor).as_bool();
        let screen = monitor.rcMonitor;
        known
            && !framed
            && place.left <= screen.left
            && place.top <= screen.top
            && place.right >= screen.right
            && place.bottom >= screen.bottom
    }
}

/// Puts the calling thread behind everything the listener is doing.
pub fn background_thread() {
    // SAFETY: names the calling thread; a refusal changes nothing.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
}

/// Hands memory the window no longer needs back to Windows.
pub fn give_back_memory() {
    // SAFETY: the documented way to ask for a trim.
    let _ = unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

// ---- Windows of this app

const FLOATING: &str = "BitChord Lyrics";

fn title_of(window: HWND) -> String {
    let mut text = [0u16; 64];
    // SAFETY: writes at most the buffer's length.
    let length = unsafe { GetWindowTextW(window, &mut text) } as usize;
    String::from_utf16_lossy(&text[..length])
}

fn own_window(title: &str) -> Option<HWND> {
    let title = wide(title);
    let mut last = None;
    // Others may bear the same name, a folder open in Explorer for one.
    loop {
        // SAFETY: the title outlives the call; the rest are questions.
        let window = unsafe { FindWindowExW(None, last, None, PCWSTR(title.as_ptr())) }.ok()?;
        if window_process(window) == std::process::id() && unsafe { IsWindowVisible(window) }.as_bool() {
            return Some(window);
        }
        last = Some(window);
    }
}

/// Whether the listener is looking at this app. The floating line is this
/// app's too, but touching it does not mean having come back.
pub fn in_front() -> bool {
    // SAFETY: a question.
    let front = unsafe { GetForegroundWindow() };
    window_process(front) == std::process::id() && title_of(front) != FLOATING
}

/// A title bar the colour of the page, and the window in front.
/// Says whether the window was there yet.
pub fn polish_window(title: &str) -> bool {
    let Some(window) = own_window(title) else { return false };
    let dark = BOOL::from(true);
    let color = COLORREF(0x001f_1b1b);
    // SAFETY: each value outlives its call and has the size given.
    unsafe {
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of::<BOOL>() as u32,
        );
        let _ = DwmSetWindowAttribute(window, DWMWA_CAPTION_COLOR, (&raw const color).cast(), size_of::<COLORREF>() as u32);
        fit(window);
        let _ = SetForegroundWindow(window);
    }
    true
}

/// Brings a window that is larger than its screen back inside it.
///
/// # Safety
/// `window` is a window of this process.
unsafe fn fit(window: HWND) {
    let mut now = RECT::default();
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let known = GetWindowRect(window, &mut now).is_ok()
        && GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen).as_bool();
    if !known || IsZoomed(window).as_bool() {
        return;
    }
    let area = screen.rcWork;
    let inside = now.left >= area.left && now.top >= area.top && now.right <= area.right && now.bottom <= area.bottom;
    if !inside {
        let width = (now.right - now.left).min(area.right - area.left);
        let height = (now.bottom - now.top).min(area.bottom - area.top);
        let left = (area.left + area.right - width) / 2;
        let top = (area.top + area.bottom - height) / 2;
        let _ = SetWindowPos(window, None, left, top, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Keeps the floating lyrics out of the taskbar and never takes the keyboard.
pub fn polish_floating(title: &str) -> bool {
    let Some(window) = own_window(title) else { return false };
    // SAFETY: changes the style of a window of this process.
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
        let quiet = (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize;
        SetWindowLongPtrW(window, GWL_EXSTYLE, (style | quiet) & !(WS_EX_APPWINDOW.0 as isize));
    }
    true
}

/// Low on the main screen, above the taskbar.
pub fn floating_place() -> Option<(i32, i32)> {
    let mut area = RECT::default();
    // SAFETY: writes one rectangle.
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&raw mut area).cast()), Default::default()) }.ok()?;
    // SAFETY: a question.
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let (width, height) = ((620.0 * scale) as i32, (104.0 * scale) as i32);
    Some((area.left + (area.right - area.left - width) / 2, area.bottom - height - 48))
}

// ---- One BitChord at a time

const HELPER: PCWSTR = w!("BitChordHelper");
const WAKE: u32 = WM_APP + 1;

type Wake = Box<dyn Fn() + Send>;
static ON_WAKE: std::sync::Mutex<Option<Wake>> = std::sync::Mutex::new(None);

/// Whether this is the first BitChord running; a second one wakes the first.
pub fn first_instance(wake: impl Fn() + Send + 'static) -> bool {
    // SAFETY: the mutex is meant to live as long as the process.
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(APP_ID);
        let Ok(_mutex) = CreateMutexW(None, false, w!("Local\\BitChord.Running")) else { return true };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(window) = FindWindowW(HELPER, None) {
                let _ = AllowSetForegroundWindow(window_process(window));
                let _ = PostMessageW(Some(window), WAKE, WPARAM(0), LPARAM(0));
            }
            return false;
        }
    }
    *ON_WAKE.lock().unwrap() = Some(Box::new(wake));
    name_the_app();
    true
}

/// Windows shows this name and picture beside the song in its own controls.
fn name_the_app() {
    let icon = crate::store::data_dir().join("icon.png");
    if !icon.exists() {
        let _ = std::fs::create_dir_all(crate::store::data_dir());
        let _ = std::fs::write(&icon, include_bytes!("../../ui/icon.png"));
    }
    let key = w!("Software\\Classes\\AppUserModelId\\BitChord.Desktop");
    set_text(key, w!("DisplayName"), "BitChord");
    set_text(key, w!("IconUri"), &icon.to_string_lossy());
}

fn set_text(key: PCWSTR, name: PCWSTR, value: &str) {
    let value = wide(value);
    // SAFETY: the value outlives the call and its size is in bytes.
    let _ = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_SZ.0, Some(value.as_ptr().cast()), (value.len() * 2) as u32)
    };
}

// ---- The media controls of Windows

pub enum MediaCommand {
    Show,
    Player(Msg),
}

enum Now {
    Song { title: String, artist: String, album: String, picture: Option<String> },
    State { playing: bool, position: f64, length: f64 },
    Nothing,
}

/// The media keys, the volume flyout and the lock screen.
pub struct Media(Sender<Now>);

static HELPER_WINDOW: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn helper(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WAKE {
        if let Some(wake) = &*ON_WAKE.lock().unwrap() {
            wake();
        }
        return LRESULT(0);
    }
    // SAFETY: passes on exactly what it was given.
    unsafe { DefWindowProcW(window, message, w, l) }
}

fn span(seconds: f64) -> TimeSpan {
    TimeSpan { Duration: (seconds.max(0.0) * 10_000_000.0) as i64 }
}

impl Media {
    pub fn new(command: impl Fn(MediaCommand) + Send + Sync + 'static) -> Option<Self> {
        let (tx, rx) = channel::<Now>();
        let command = std::sync::Arc::new(command);
        // The controls belong to a window, and the main one comes and goes;
        // this one is never shown and stays.
        std::thread::Builder::new()
            .name("media controls".into())
            .spawn(move || {
                com();
                let window = make_helper()?;
                HELPER_WINDOW.store(window.0 as isize, Ordering::Release);
                let controls = connect(window, command);
                if let Err(why) = &controls {
                    eprintln!("no media controls: {why}");
                }
                // Whatever was said before the window was there.
                // SAFETY: the window is this thread's own.
                let _ = unsafe { PostMessageW(Some(window), WM_APP, WPARAM(0), LPARAM(0)) };
                let mut message = MSG::default();
                // SAFETY: the usual message loop of a thread with a window.
                unsafe {
                    while GetMessageW(&mut message, None, 0, 0).as_bool() {
                        while let Ok(now) = rx.try_recv() {
                            if let Ok(controls) = &controls {
                                let _ = tell(controls, now);
                            }
                        }
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                Some(())
            })
            .ok()?;
        Some(Self(tx))
    }

    pub fn show(&self, song: Option<&Song>, playing: bool, position: f64, length: f64, new_song: bool) {
        match song {
            None => drop(self.0.send(Now::Nothing)),
            Some(song) => {
                if new_song {
                    let _ = self.0.send(Now::Song {
                        title: song.title.clone(),
                        artist: song.artist.clone(),
                        album: song.album.clone().unwrap_or_default(),
                        picture: song.picture.as_ref().filter(|p| p.starts_with("https://")).map(|p| crate::model::sized(p, 300)),
                    });
                }
                let _ = self.0.send(Now::State { playing, position, length });
            }
        }
        let window = HWND(HELPER_WINDOW.load(Ordering::Acquire) as *mut c_void);
        // SAFETY: only wakes the helper's loop; an unknown window is refused.
        let _ = unsafe { PostMessageW(Some(window), WM_APP, WPARAM(0), LPARAM(0)) };
    }
}

fn make_helper() -> Option<HWND> {
    // SAFETY: registers a class with a valid procedure and makes one window of it.
    unsafe {
        let module: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let class = WNDCLASSW { lpfnWndProc: Some(helper), hInstance: module, lpszClassName: HELPER, ..Default::default() };
        RegisterClassW(&class);
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            HELPER,
            w!(""),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module),
            None,
        )
        .ok()
    }
}

fn connect(
    window: HWND,
    command: std::sync::Arc<dyn Fn(MediaCommand) + Send + Sync>,
) -> windows::core::Result<SystemMediaTransportControls> {
    let interop = windows::core::factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
    // SAFETY: the window lives as long as this thread.
    let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(window)? };
    controls.SetIsPlayEnabled(true)?;
    controls.SetIsPauseEnabled(true)?;
    controls.SetIsNextEnabled(true)?;
    controls.SetIsPreviousEnabled(true)?;
    let press = command.clone();
    controls.ButtonPressed(&TypedEventHandler::new(
        move |_, args: windows::core::Ref<windows::Media::SystemMediaTransportControlsButtonPressedEventArgs>| {
            let message = match args.ok()?.Button()? {
                Button::Play => Msg::Resume,
                Button::Pause | Button::Stop => Msg::Pause,
                Button::Next => Msg::Next,
                Button::Previous => Msg::Previous,
                _ => return Ok(()),
            };
            press(MediaCommand::Player(message));
            Ok(())
        },
    ))?;
    controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(
        move |_, args: windows::core::Ref<windows::Media::PlaybackPositionChangeRequestedEventArgs>| {
            let to = args.ok()?.RequestedPlaybackPosition()?.Duration as f64 / 10_000_000.0;
            command(MediaCommand::Player(Msg::Seek(to)));
            Ok(())
        },
    ))?;
    Ok(controls)
}

fn tell(controls: &SystemMediaTransportControls, now: Now) -> windows::core::Result<()> {
    match now {
        Now::Nothing => {
            controls.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
            controls.SetIsEnabled(false)
        }
        Now::Song { title, artist, album, picture } => {
            controls.SetIsEnabled(true)?;
            let shown = controls.DisplayUpdater()?;
            shown.ClearAll()?;
            shown.SetType(MediaPlaybackType::Music)?;
            let music = shown.MusicProperties()?;
            music.SetTitle(&HSTRING::from(title))?;
            music.SetArtist(&HSTRING::from(artist))?;
            music.SetAlbumTitle(&HSTRING::from(album))?;
            if let Some(url) = picture {
                let uri = Uri::CreateUri(&HSTRING::from(url))?;
                shown.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&uri)?)?;
            }
            shown.Update()
        }
        Now::State { playing, position, length } => {
            controls.SetPlaybackStatus(if playing { MediaPlaybackStatus::Playing } else { MediaPlaybackStatus::Paused })?;
            let time = SystemMediaTransportControlsTimelineProperties::new()?;
            time.SetStartTime(span(0.0))?;
            time.SetMinSeekTime(span(0.0))?;
            time.SetEndTime(span(length))?;
            time.SetMaxSeekTime(span(length))?;
            time.SetPosition(span(position.min(length)))?;
            controls.UpdateTimelineProperties(&time)
        }
    }
}

// ---- Small favours

pub fn region() -> Option<String> {
    let mut name = [0u16; 16];
    // SAFETY: writes at most the buffer's length.
    let length = unsafe { GetUserDefaultGeoName(&mut name) };
    let name = String::from_utf16_lossy(&name[..(length.max(1) - 1) as usize]);
    (name.len() == 2).then_some(name)
}

pub fn copy(text: &str) {
    if let Ok(mut clipboard) = arboard::Clipboard::new() {
        let _ = clipboard.set_text(text);
    }
}

pub fn show_file(path: &str) {
    // Explorer reads its own command line, so the quotes must reach it whole.
    let _ = Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn();
}

pub fn open_sound_settings() {
    let _ = Command::new("explorer.exe").arg("ms-settings:apps-volume").spawn();
}

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

pub fn starts_with_windows() -> bool {
    // SAFETY: asks only whether the value is there.
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, w!("BitChord"), RRF_RT_REG_SZ, None, None, None) }.is_ok()
}

pub fn start_with_windows(on: bool) {
    if !on {
        // SAFETY: deletes this app's own value.
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("BitChord")) };
    } else if let Ok(here) = std::env::current_exe() {
        set_text(RUN, w!("BitChord"), &format!("\"{}\" --hidden", here.display()));
    }
}

pub fn pick_folder() -> Option<PathBuf> {
    // SAFETY: a fresh thread of its own shows Windows' folder window; the path
    // it returns is copied and then freed.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let picker: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        picker.SetOptions(picker.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        picker.Show(own_window("BitChord")).ok()?;
        let path: PWSTR = picker.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let folder = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.0.cast()));
        folder
    }
}

// ---- Signing in

/// Opens Google's sign-in and returns the cookie, or an empty error when the
/// window was simply closed.
///
/// The browser runs in a second process, so none of it stays in memory once
/// the sign-in is done.
pub fn sign_in_window() -> std::result::Result<String, String> {
    let here = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(here)
        .arg("--sign-in")
        .stdout(Stdio::piped())
        .creation_flags(NO_CONSOLE)
        .spawn()
        .map_err(|e| format!("The sign-in window didn't open: {e}"))?;
    let mut answer = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut answer);
    }
    match child.wait().ok().and_then(|s| s.code()) {
        Some(0) if !answer.trim().is_empty() => Ok(answer.trim().to_owned()),
        Some(2) => Err("Signing in needs Microsoft Edge WebView2. Install it from Microsoft and try again.".into()),
        _ => Err(String::new()),
    }
}

const SIGN_IN: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube\
&prompt=select_account&continue=https%3A%2F%2Fmusic.youtube.com%2F";

/// The second process: one window with Google's own page in it. Prints the
/// cookie YouTube Music was given and leaves nothing on the disk.
pub fn sign_in_process() -> i32 {
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoop};
    use tao::platform::run_return::EventLoopExtRunReturn;
    use tao::window::WindowBuilder;
    use wry::{WebContext, WebViewBuilder};

    static LANDED: AtomicBool = AtomicBool::new(false);
    let folder = std::env::temp_dir().join(format!("bitchord-sign-in-{}", std::process::id()));
    let mut events = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("Sign in to YouTube Music")
        .with_inner_size(tao::dpi::LogicalSize::new(520.0, 720.0))
        .build(&events);
    let Ok(window) = window else { return 1 };
    let mut context = WebContext::new(Some(folder.clone()));
    let view = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(SIGN_IN)
        .with_on_page_load_handler(|_, url| {
            if url.starts_with("https://music.youtube.com/") {
                LANDED.store(true, Ordering::Relaxed);
            }
        })
        .build(&window);
    let Ok(view) = view else { return 2 };

    let mut cookie = None;
    events.run_return(|event, _, flow| {
        *flow = ControlFlow::WaitUntil(std::time::Instant::now() + Duration::from_millis(400));
        if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = event {
            *flow = ControlFlow::Exit;
        }
        if matches!(event, Event::NewEvents(_)) && LANDED.load(Ordering::Relaxed) {
            let jar = view.cookies_for_url("https://music.youtube.com").unwrap_or_default();
            let line: Vec<String> = jar.iter().map(|c| format!("{}={}", c.name(), c.value())).collect();
            let line = line.join("; ");
            if crate::innertube::can_sign(&line) {
                cookie = Some(line);
                *flow = ControlFlow::Exit;
            }
        }
    });
    drop(view);
    drop(context);
    // The browser lets go of its files a moment after its window is gone.
    for _ in 0..20 {
        if !folder.exists() || std::fs::remove_dir_all(&folder).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    match cookie {
        Some(line) => {
            println!("{line}");
            0
        }
        None => 1,
    }
}
