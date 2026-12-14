//! Notification-area icon and menu, as upstream `DesktopTrayMenu`: what is playing, Play/Pause,
//! Next, Previous, Open, Settings and Quit. Clicking the icon brings the window back.
//!
//! The menu is the system's own, drawn dark to match the app, with the app's Phosphor icons
//! rasterized beside each entry. Its tooltip names the track, as upstream's does.

use eframe::egui;
use egui_phosphor::{bytes, regular};
use std::sync::mpsc::{self, Receiver};
use tray_icon::{
    menu::{Icon, IconMenuItem, Menu, MenuEvent, PredefinedMenuItem},
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayAction {
    Toggle,
    Next,
    Previous,
    Open,
    Settings,
    Quit,
}

/// Icon ink on the dark menu, and the app's accent for the now-playing line.
const INK: [u8; 3] = [232, 232, 232];
const ACCENT: [u8; 3] = [178, 208, 158];
/// Menu text is capped well below Windows' limit so the menu stays a sensible width.
const MENU_CHARS: usize = 56;
/// `NOTIFYICONDATAW::szTip` holds 128 UTF-16 units, terminator included.
const TOOLTIP_CHARS: usize = 120;
/// Windows draws menu bitmaps at 16×16 whatever the display scale (muda's `to_hbitmap`).
const ICON_PX: u16 = 16;

/// What the menu last showed: the track (title, artist) and whether it plays.
type Shown = (Option<(String, String)>, bool);

pub struct Tray {
    icon: TrayIcon,
    now_playing: IconMenuItem,
    play: IconMenuItem,
    skips: [IconMenuItem; 2],
    /// Play, then Pause.
    play_icons: [Option<Icon>; 2],
    actions: Receiver<TrayAction>,
    shown: Option<Shown>,
}

impl Tray {
    /// Build the icon on the GUI thread (its hidden window lives on that thread's message loop).
    /// Clicks wake the app with a repaint; the app keeps running while in the tray (see
    /// [`hide_window`]) and restores the window itself.
    pub fn new(ctx: &egui::Context) -> Option<Self> {
        dark_menus();
        let item = |text: &str, font: &[u8], glyph: &str, ink| {
            IconMenuItem::new(text, true, menu_icon(font, glyph, ink), None)
        };
        let now_playing = item(
            "Nothing playing",
            bytes::fill::FONT,
            regular::MUSIC_NOTES,
            ACCENT,
        );
        now_playing.set_enabled(false);
        let play_icons =
            [regular::PLAY, regular::PAUSE].map(|g| menu_icon(bytes::fill::FONT, g, INK));
        let play = IconMenuItem::new("Play", true, play_icons[0].clone(), None);
        let next = item("Next", bytes::fill::FONT, regular::SKIP_FORWARD, INK);
        let previous = item("Previous", bytes::fill::FONT, regular::SKIP_BACK, INK);
        let open = item(
            "Open YTDugem",
            bytes::regular::FONT,
            regular::APP_WINDOW,
            INK,
        );
        let settings = item("Settings", bytes::regular::FONT, regular::GEAR_SIX, INK);
        let quit = item("Quit YTDugem", bytes::regular::FONT, regular::POWER, INK);
        let menu = Menu::new();
        menu.append_items(&[
            &now_playing,
            &PredefinedMenuItem::separator(),
            &play,
            &next,
            &previous,
            &PredefinedMenuItem::separator(),
            &open,
            &settings,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .ok()?;

        let image = image::load_from_memory(include_bytes!("../assets/icon.png"))
            .ok()?
            .resize(32, 32, image::imageops::FilterType::Triangle)
            .into_rgba8();
        let (width, height) = image.dimensions();
        let icon = tray_icon::Icon::from_rgba(image.into_raw(), width, height).ok()?;
        let tray = TrayIconBuilder::new()
            .with_tooltip("YTDugem")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;

        let (tx, actions) = mpsc::channel();
        let ids = [
            (now_playing.id().clone(), TrayAction::Open),
            (play.id().clone(), TrayAction::Toggle),
            (next.id().clone(), TrayAction::Next),
            (previous.id().clone(), TrayAction::Previous),
            (open.id().clone(), TrayAction::Open),
            (settings.id().clone(), TrayAction::Settings),
            (quit.id().clone(), TrayAction::Quit),
        ];
        let menu_tx = tx.clone();
        let menu_ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if let Some((_, action)) = ids.iter().find(|(id, _)| *id == event.id) {
                let _ = menu_tx.send(*action);
                menu_ctx.request_repaint();
            }
        }));
        let icon_ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = tx.send(TrayAction::Open);
                icon_ctx.request_repaint();
            }
        }));
        Some(Self {
            icon: tray,
            now_playing,
            play,
            skips: [next, previous],
            play_icons,
            actions,
            shown: None,
        })
    }

    pub fn poll(&self) -> Vec<TrayAction> {
        self.actions.try_iter().collect()
    }

    /// Keep the menu's track line, its Play/Pause entry and the tooltip in step with playback.
    /// With nothing loaded there is nothing to open, play or skip, so those entries grey out.
    pub fn update(&mut self, track: Option<(&str, &str)>, playing: bool) {
        let shown = (track.map(|(t, a)| (t.to_owned(), a.to_owned())), playing);
        if self.shown.as_ref() == Some(&shown) {
            return;
        }
        let line = track.map(|(title, artist)| match artist.trim() {
            "" => title.to_owned(),
            artist => format!("{title} · {artist}"),
        });
        let label = line
            .as_deref()
            .map_or("Nothing playing".into(), |l| clip(l, MENU_CHARS));
        // `&` marks a mnemonic in a Win32 menu label.
        self.now_playing.set_text(label.replace('&', "&&"));
        let tooltip = line.map_or("YTDugem".into(), |l| {
            clip(&format!("YTDugem\n{l}"), TOOLTIP_CHARS)
        });
        let _ = self.icon.set_tooltip(Some(tooltip));
        let loaded = track.is_some();
        // The player reports "not paused" before anything is loaded.
        let playing = playing && loaded;
        self.play.set_text(if playing { "Pause" } else { "Play" });
        self.play
            .set_icon(self.play_icons[usize::from(playing)].clone());
        // Windows greys a disabled entry's icon too, so the track line stays live: it opens the app.
        self.now_playing.set_enabled(loaded);
        self.play.set_enabled(loaded);
        for item in &self.skips {
            item.set_enabled(loaded);
        }
        self.shown = Some(shown);
    }
}

/// `text`, cut to `max` characters with an ellipsis when longer.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

/// Menus draw dark for this whole process, as the app itself is. `SetPreferredAppMode`
/// (`uxtheme` ordinal 135, Windows 10 1809+) is how Explorer and Windows Terminal do it; it
/// has no named export. The app draws all its other menus itself, so only the tray menu changes.
fn dark_menus() {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    const FORCE_DARK: i32 = 2;
    let name: Vec<u16> = "uxtheme.dll\0".encode_utf16().collect();
    // SAFETY: `uxtheme` stays loaded for the process; ordinals 135 and 136 are
    // `SetPreferredAppMode(i32) -> i32` and `FlushMenuThemes()` on every build that exports them.
    unsafe {
        let module = LoadLibraryW(name.as_ptr());
        if module.is_null() {
            return;
        }
        let ordinal = |n: usize| GetProcAddress(module, n as *const u8);
        let (Some(set_mode), Some(flush)) = (ordinal(135), ordinal(136)) else {
            return;
        };
        let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
        let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
        set_mode(FORCE_DARK);
        flush();
    }
}

/// One Phosphor glyph as a menu icon.
fn menu_icon(font: &[u8], glyph: &str, ink: [u8; 3]) -> Option<Icon> {
    let rgba = glyph_rgba(font, glyph.chars().next()?, ink)?;
    Icon::from_rgba(rgba, ICON_PX.into(), ICON_PX.into()).ok()
}

/// `glyph` filled in `ink`, centred in the icon square with a pixel of margin, as straight RGBA.
fn glyph_rgba(font: &[u8], glyph: char, [r, g, b]: [u8; 3]) -> Option<Vec<u8>> {
    use skrifa::{
        instance::{LocationRef, Size},
        outline::DrawSettings,
        MetadataProvider,
    };
    use vello_cpu::kurbo::{Affine, BezPath, Shape};

    let font = skrifa::FontRef::new(font).ok()?;
    let id = font.charmap().map(glyph)?;
    let mut path = BezPath::new();
    font.outline_glyphs()
        .get(id)?
        .draw(
            DrawSettings::unhinted(Size::new(f32::from(ICON_PX)), LocationRef::default()),
            &mut Pen(&mut path),
        )
        .ok()?;
    // Font outlines grow upwards: fit the glyph's box into the square, flipped.
    let bounds = path.bounding_box();
    let half = f64::from(ICON_PX) / 2.0;
    let scale = (half - 1.0) * 2.0 / bounds.width().max(bounds.height());
    if !scale.is_finite() {
        return None;
    }
    let fit = Affine::translate((half, half))
        * Affine::scale_non_uniform(scale, -scale)
        * Affine::translate(-bounds.center().to_vec2());

    let mut ctx = vello_cpu::RenderContext::new(ICON_PX, ICON_PX);
    ctx.set_transform(fit);
    ctx.set_paint(vello_cpu::color::OpaqueColor::<vello_cpu::color::Srgb>::WHITE);
    ctx.fill_path(&path);
    let mut pixmap = vello_cpu::Pixmap::new(ICON_PX, ICON_PX);
    ctx.render(&mut pixmap, &mut vello_cpu::Resources::new());
    // Painted white, so alpha is the coverage.
    Some(
        pixmap
            .data_as_u8_slice()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[.., a]| [r, g, b, a])
            .collect(),
    )
}

struct Pen<'a>(&'a mut vello_cpu::kurbo::BezPath);

impl skrifa::outline::OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((f64::from(x), f64::from(y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((f64::from(x), f64::from(y)));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0
            .quad_to((f64::from(cx), f64::from(cy)), (f64::from(x), f64::from(y)));
    }
    fn curve_to(&mut self, c0x: f32, c0y: f32, c1x: f32, c1y: f32, x: f32, y: f32) {
        self.0.curve_to(
            (f64::from(c0x), f64::from(c0y)),
            (f64::from(c1x), f64::from(c1y)),
            (f64::from(x), f64::from(y)),
        );
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}

/// Send the window to the tray. A hidden window gets no frames from eframe, which would stall
/// auto-next and crossfades, so it is minimized instead and loses its taskbar button by becoming
/// a tool window (Windows parks minimized windows off-screen).
pub fn hide_window(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let hwnd = hwnd as windows_sys::Win32::Foundation::HWND;
    // SAFETY: `hwnd` is this process's own top-level window, alive for the app's lifetime;
    // these calls only change its style and show state.
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(
            hwnd,
            GWL_EXSTYLE,
            (style | WS_EX_TOOLWINDOW as isize) & !(WS_EX_APPWINDOW as isize),
        );
        ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
    }
}

/// Bring the window back from the tray with its taskbar button.
pub fn restore_window(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let hwnd = hwnd as windows_sys::Win32::Foundation::HWND;
    // SAFETY: as in `hide_window`.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if style & WS_EX_TOOLWINDOW as isize != 0 {
            ShowWindow(hwnd, SW_HIDE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !(WS_EX_TOOLWINDOW as isize));
        }
        ShowWindow(hwnd, SW_RESTORE);
        SetForegroundWindow(hwnd);
    }
}

/// Set when a second launch asked this app to show its window; see [`take_show_request`].
static SHOW_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The event a second launch sets to bring this app's window back. One app runs per library, so
/// the name comes from the library path. It is hashed because event names cannot hold `\`.
fn show_event_name(library: &std::path::Path) -> Vec<u16> {
    let path = library.to_string_lossy().to_lowercase();
    let hash = path.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("Local\\YTDugem-show-{hash:016x}")
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

/// Wait in the background for a second launch of the app with this library.
pub fn listen_for_second_launch(library: &std::path::Path) {
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
    let _ = std::fs::remove_file(open_files_path(library));
    let name = show_event_name(library);
    // SAFETY: `name` is NUL-terminated; the auto-reset event lives as long as the app.
    let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
    if event.is_null() {
        return;
    }
    let event = event as isize;
    std::thread::spawn(move || loop {
        // SAFETY: the handle is never closed, so it stays valid for this thread.
        let woke = unsafe { WaitForSingleObject(event as _, INFINITE) };
        if woke != windows_sys::Win32::Foundation::WAIT_OBJECT_0 {
            return;
        }
        SHOW_REQUESTED.store(true, std::sync::atomic::Ordering::Release);
    });
}

fn open_files_path(library: &std::path::Path) -> std::path::PathBuf {
    library.with_file_name("open-files.json")
}

fn open_files_lock_path(library: &std::path::Path) -> std::path::PathBuf {
    library.with_file_name("open-files.lock")
}

/// Serialize handoff file read/modify/remove across concurrent Windows launches.
fn with_open_files_lock<T>(library: &std::path::Path, f: impl FnOnce() -> T) -> std::io::Result<T> {
    let lock_path = open_files_lock_path(library);
    if let Some(parent) = lock_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let lock_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    lock_file.lock()?;
    Ok(f())
}

fn append_open_files(
    library: &std::path::Path,
    open_files: &[std::path::PathBuf],
) -> std::io::Result<()> {
    let incoming: Vec<String> = open_files
        .iter()
        .filter_map(|p| p.to_str().map(str::to_owned))
        .collect();
    if incoming.is_empty() {
        return Ok(());
    }
    with_open_files_lock(library, || -> std::io::Result<()> {
        let path = open_files_path(library);
        let mut all: Vec<String> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        all.extend(incoming);
        let tmp = library.with_file_name("open-files.json.tmp");
        let bytes = serde_json::to_vec(&all).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    })?
}

/// Ask the app already running with this library to show its window. False when no app of this
/// version is listening, for example an older one.
#[allow(dead_code)]
pub fn show_running(library: &std::path::Path) -> bool {
    show_running_with_files(library, &[])
}

/// Ask the running app to show its window and open `open_files`, writing any paths to the
/// handoff file beside `library` before signaling the Win32 event.
pub fn show_running_with_files(
    library: &std::path::Path,
    open_files: &[std::path::PathBuf],
) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
    let name = show_event_name(library);
    // SAFETY: `name` is NUL-terminated; the handle is closed before returning.
    unsafe {
        let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if event.is_null() {
            return false;
        }
        if !open_files.is_empty() {
            if let Err(e) = append_open_files(library, open_files) {
                eprintln!("YTDugem: could not forward open files: {e}");
            }
        }
        // This launch came from the user, so it may hand the foreground to the running app.
        AllowSetForegroundWindow(ASFW_ANY);
        let set = SetEvent(event) != 0;
        CloseHandle(event);
        set
    }
}

/// Whether a second launch asked for the window since the last call.
pub fn take_show_request() -> bool {
    SHOW_REQUESTED.swap(false, std::sync::atomic::Ordering::Acquire)
}

/// Read and remove any file paths forwarded by a second launch beside `library`.
pub fn take_open_files(library: &std::path::Path) -> Vec<std::path::PathBuf> {
    let path = open_files_path(library);
    if !path.exists() {
        return Vec::new();
    }
    with_open_files_lock(library, || {
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(_) => return Vec::new(),
        };
        let _ = std::fs::remove_file(&path);
        serde_json::from_slice::<Vec<String>>(&bytes)
            .unwrap_or_default()
            .into_iter()
            .map(std::path::PathBuf::from)
            .collect()
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show_test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn a_second_launch_reaches_the_app_with_the_same_library() {
        let _guard = show_test_lock();
        let _ = take_show_request();
        let library = std::env::temp_dir().join(format!(
            "ytdugem-show-test-{}\\library.json",
            std::process::id()
        ));
        let other = library.with_file_name("other.json");
        assert!(!show_running(&library), "nothing listens yet");
        listen_for_second_launch(&library);
        assert!(!show_running(&other));
        assert!(show_running(&library));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !take_show_request() {
            assert!(
                std::time::Instant::now() < deadline,
                "request never arrived"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!take_show_request(), "one launch, one request");
        if let Some(dir) = library.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn show_running_with_files_delivers_paths_and_removes_handoff_file() {
        let _guard = show_test_lock();
        let _ = take_show_request();
        let dir =
            std::env::temp_dir().join(format!("ytdugem-open-files-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let library = dir.join("library.json");
        let handoff = open_files_path(&library);
        let first = std::path::PathBuf::from(r"C:\Music\01 - Track One.mp3");
        let second = std::path::PathBuf::from(r"C:\Music\日本語 & spaces\02.flac");

        assert!(
            !show_running_with_files(&library, std::slice::from_ref(&first)),
            "no handoff file should be written when nothing listens"
        );
        assert!(!handoff.exists());

        listen_for_second_launch(&library);
        let wait_for_request = || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !take_show_request() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "request never arrived"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        assert!(show_running_with_files(
            &library,
            std::slice::from_ref(&first)
        ));
        wait_for_request();
        assert!(show_running_with_files(
            &library,
            std::slice::from_ref(&second)
        ));
        wait_for_request();
        assert!(handoff.exists());

        let delivered = take_open_files(&library);
        assert_eq!(delivered, vec![first, second]);
        assert!(!handoff.exists(), "handoff file should be removed");
        assert!(take_open_files(&library).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clip_keeps_short_text_and_ellipsizes_long_text() {
        assert_eq!(clip("Pulang · For Revenge", 56), "Pulang · For Revenge");
        let long = clip(&"a ".repeat(40), 10);
        assert_eq!(long, "a a a a a…");
    }

    #[test]
    fn every_menu_glyph_rasterizes_inside_the_square() {
        let glyphs = [
            (bytes::fill::FONT, regular::MUSIC_NOTES),
            (bytes::fill::FONT, regular::PLAY),
            (bytes::fill::FONT, regular::PAUSE),
            (bytes::fill::FONT, regular::SKIP_FORWARD),
            (bytes::fill::FONT, regular::SKIP_BACK),
            (bytes::regular::FONT, regular::APP_WINDOW),
            (bytes::regular::FONT, regular::GEAR_SIX),
            (bytes::regular::FONT, regular::POWER),
        ];
        for (font, glyph) in glyphs {
            let rgba = glyph_rgba(font, glyph.chars().next().unwrap(), INK).unwrap();
            assert_eq!(rgba.len(), 16 * 16 * 4);
            let covered = rgba.chunks_exact(4).filter(|px| px[3] > 128).count();
            assert!(
                (10..200).contains(&covered),
                "{glyph:?} covers {covered} px"
            );
            // Nothing is cut off at the edge.
            let edge = |i: usize| i % 16 == 0 || i % 16 == 15 || i < 16 || i >= 240;
            let alpha = rgba.chunks_exact(4).map(|px| px[3]);
            assert!(alpha.enumerate().all(|(i, a)| !edge(i) || a < 64));
        }
    }
}
