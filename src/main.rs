#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod auth;
mod discord;
mod image_cache;
mod integrations;
mod model;
mod playback_check;
mod player;
mod playlist_io;
mod runtime;
mod services;
mod stats;
mod store;
mod tools;
#[cfg(windows)]
mod tray;
mod ui;
mod update;
mod widgets;

fn main() -> eframe::Result {
    runtime::configure().map_err(|e| eframe::Error::AppCreation(e.into()))?;
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|s| s == "--check-playback") {
        if args.len() != 4 {
            return Err(eframe::Error::AppCreation(
                "Usage: YTDugem --check-playback SOURCE REPORT.json".into(),
            ));
        }
        return playback_check::run(&args[2].to_string_lossy(), std::path::Path::new(&args[3]))
            .map_err(|e| eframe::Error::AppCreation(e.into()));
    }
    let open_player = args.iter().any(|s| s == "--screenshot-player");
    let play = open_player || args.iter().any(|s| s == "--screenshot-playing");
    let open_artist = args
        .iter()
        .position(|s| s == "--screenshot-artist")
        .and_then(|i| args.get(i + 1))
        .map(|id| id.to_string_lossy().into_owned());
    let screenshot = match args.iter().position(|s| s == "--screenshot") {
        Some(i) => Some(std::path::PathBuf::from(args.get(i + 1).ok_or_else(
            || eframe::Error::AppCreation("Usage: YTDugem --screenshot FILE.png".into()),
        )?)),
        None => None,
    };
    #[cfg(target_os = "linux")]
    if std::env::var_os("WSL_DISTRO_NAME").is_some()
        && std::env::var("BITCHORD_WSL_COMPAT").as_deref() != Ok("0")
    {
        // ponytail: WSLg's GPU/Wayland path can create an invisible window; use Mesa's CPU renderer.
        std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
        std::env::set_var("GALLIUM_DRIVER", "llvmpipe");
        // wgpu tries Vulkan first; its GL backend is the one that honours the two above.
        if std::env::var_os("WGPU_BACKEND").is_none() {
            std::env::set_var("WGPU_BACKEND", "gl");
        }
        if std::env::var_os("DISPLAY").is_some() {
            std::env::remove_var("WAYLAND_DISPLAY");
        }
        eprintln!(
            "YTDugem: WSL compatibility rendering enabled (BITCHORD_WSL_COMPAT=0 to disable)"
        );
    }
    let after_update = args.iter().any(|s| s == update::AFTER_UPDATE);
    let open_files = collect_open_files(args.get(1..).unwrap_or(&[]));
    let (_instance, startup_warning) = match lock_instance(after_update) {
        Ok(locked) => locked,
        // Already running, perhaps hidden in the tray: show that window instead.
        #[cfg(windows)]
        Err(_)
            if !after_update && tray::show_running_with_files(&store::data_path(), &open_files) =>
        {
            return Ok(())
        }
        Err(e) => {
            show_fatal(&format!("{e:#}"));
            return Err(eframe::Error::AppCreation(e.into()));
        }
    };
    #[cfg(windows)]
    tray::listen_for_second_launch(&store::data_path());
    update::cleanup(after_update);
    auth::sweep_leftovers();
    // Windows cannot replace a running mpv, so a spare starts once the tools are all there.
    let missing_tools = tools::missing();
    if missing_tools.is_empty() {
        // So the first track played starts without waiting for mpv to launch.
        player::start_spare();
    }
    let icon = image::load_from_memory(include_bytes!("../assets/icon.png"))
        .ok()
        .map(|image| {
            let image = image.into_rgba8();
            eframe::egui::IconData {
                width: image.width(),
                height: image.height(),
                rgba: image.into_raw(),
            }
        });
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("YTDugem")
        .with_decorations(false)
        .with_app_id("in.ytdugem.desktop")
        // Upstream Main.kt: rememberWindowState(1220.dp x 780.dp), MIN_WINDOW_*_DP = 900 x 600.
        .with_inner_size([1220.0, 780.0])
        .with_min_inner_size([900.0, 600.0]);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    // Prefer the integrated GPU on dual-GPU laptops so a music player does not wake the dGPU.
    let mut wgpu_options = eframe::egui_wgpu::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(ref mut setup) = wgpu_options.wgpu_setup {
        setup.power_preference = eframe::wgpu::PowerPreference::LowPower;
    }
    let options = eframe::NativeOptions {
        viewport,
        // Liquid Glass draws its live blur through egui_glass's wgpu paint callbacks.
        renderer: eframe::Renderer::Wgpu,
        wgpu_options,
        ..Default::default()
    };
    eframe::run_native(
        "YTDugem",
        options,
        Box::new(move |cc| {
            Ok(Box::new(
                ui::YTDugem::new(cc)
                    .with_screenshot(screenshot)
                    .with_player_open(play, open_player)
                    .with_artist_open(open_artist)
                    .with_updated(after_update)
                    .with_startup_warning(startup_warning)
                    .with_tool_setup(missing_tools)
                    .with_open_files(open_files),
            ))
        }),
    )
}

/// Collect positional CLI arguments that name existing supported audio files, ignoring known
/// flags and flag values (`--screenshot`, `--screenshot-artist`). Relative paths are made absolute
/// so a second instance launched from another directory hands off reachable paths.
fn collect_open_files(args: &[std::ffi::OsString]) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let mut i = 0;
    let mut end_of_flags = false;
    while i < args.len() {
        let arg = &args[i];
        if !end_of_flags {
            if arg == "--" {
                end_of_flags = true;
                i += 1;
                continue;
            }
            if arg == "--screenshot" || arg == "--screenshot-artist" {
                i += 2;
                continue;
            }
            if arg == "--check-playback"
                || arg == "--screenshot-player"
                || arg == "--screenshot-playing"
                || arg == update::AFTER_UPDATE
            {
                i += 1;
                continue;
            }
        }
        let path = std::path::PathBuf::from(arg);
        if path.is_file() && services::is_audio(&path) {
            let resolved = if path.is_relative() {
                std::path::absolute(&path).unwrap_or(path)
            } else {
                path
            };
            files.push(resolved);
        }
        i += 1;
    }
    files
}

/// One app per library. Restarted by an update, the old app may still be closing: wait for it.
/// The first run after the rename copies the BitChord data folder, under that folder's lock.
/// If the copy fails, this session runs from the BitChord folder, still under its lock, and the
/// returned warning says why; the copy is tried again at the next start.
fn lock_instance(after_update: bool) -> anyhow::Result<(std::fs::File, Option<String>)> {
    use anyhow::Context as _;
    let path = store::data_path();
    if let Some(legacy) = store::legacy_data_path() {
        let legacy_lock = lock_retrying(&legacy, after_update).context(
            "An older BitChord or YTDugem version is still running; close it first, then start YTDugem again",
        )?;
        if let (Some(from), Some(to)) = (legacy.parent(), path.parent()) {
            auth::sweep_leftovers_in(from);
            if let Err(e) = store::migrate_data(from, to) {
                // Sound: main is still single-threaded here, and data_path() honours this
                // variable everywhere. Locking `path` would create the new folder and end the
                // migration for good, so the legacy lock stays the instance lock.
                std::env::set_var("BITCHORD_DATA_DIR", from);
                let warning = format!(
                    "Your BitChord data could not be copied to YTDugem's folder ({e:#}). This session uses the old folder; the copy is tried again next time."
                );
                return Ok((legacy_lock, Some(warning)));
            }
        }
    }
    Ok((lock_retrying(&path, after_update)?, None))
}

/// The window app has no console on Windows: show why it cannot start.
#[cfg(windows)]
fn show_fatal(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide("YTDugem"));
    // SAFETY: both strings are NUL-terminated and outlive the call; there is no owner window.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Elsewhere the error already reaches stderr.
#[cfg(not(windows))]
fn show_fatal(_text: &str) {}

fn lock_retrying(path: &std::path::Path, after_update: bool) -> anyhow::Result<std::fs::File> {
    let mut tries = if after_update { 50 } else { 1 };
    loop {
        match store::lock(path) {
            Err(_) if tries > 1 => {
                tries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn collect_open_files_filters_flags_and_non_audio_paths() {
        let dir = std::env::temp_dir().join(format!("ytdugem-cli-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder.mp3")).unwrap();

        let mp3 = dir.join("01 song.mp3");
        let flac = dir.join("02 track.FLAC");
        let after_marker = dir.join("--screenshot-player");
        let text = dir.join("notes.txt");
        let flag_value = dir.join("ignored.mp3");
        let missing = dir.join("missing.opus");
        for file in [&mp3, &flac, &after_marker, &text, &flag_value] {
            std::fs::write(file, b"x").unwrap();
        }

        let args = vec![
            OsString::from("--check-playback"),
            OsString::from("--screenshot"),
            flag_value.as_os_str().to_owned(),
            OsString::from("--screenshot-artist"),
            flag_value.as_os_str().to_owned(),
            OsString::from("--screenshot-player"),
            OsString::from("--screenshot-playing"),
            OsString::from(update::AFTER_UPDATE),
            mp3.as_os_str().to_owned(),
            text.as_os_str().to_owned(),
            dir.join("folder.mp3").as_os_str().to_owned(),
            missing.as_os_str().to_owned(),
            flac.as_os_str().to_owned(),
            OsString::from("--"),
            after_marker.as_os_str().to_owned(),
        ];

        assert_eq!(collect_open_files(&args), vec![mp3, flac]);

        // Dangling `--screenshot` at the end does not panic.
        assert!(collect_open_files(&[OsString::from("--screenshot")]).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_open_files_treats_post_double_dash_audio_as_file() {
        let dir = std::env::temp_dir().join(format!("ytdugem-cli-dd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let weird_audio = dir.join("--after-update.opus");
        std::fs::write(&weird_audio, b"x").unwrap();

        let args = vec![OsString::from("--"), weird_audio.as_os_str().to_owned()];
        assert_eq!(collect_open_files(&args), vec![weird_audio]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
