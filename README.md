<div align="center">
  <img src="assets/icon/icon.png" alt="YTDugem app icon" width="96">
  <h1>YTDugem</h1>
  <p><strong>YouTube Music in a fast, native desktop app.</strong></p>
  <p>Built in Rust with <code>egui</code> and <code>rodio</code>, based on <a href="https://github.com/grapedjuice/ytm-rs">ytm-rs (Aeri)</a>. No Electron, no embedded browser player, and ~130 MB of RAM while playing.</p>

  <p>
    <a href="https://github.com/TazakiN/YTDugem/releases/latest"><img src="https://img.shields.io/github/v/release/TazakiN/YTDugem?style=flat-square&color=ff4e45" alt="Latest release"></a>
    <a href="https://github.com/TazakiN/YTDugem/releases"><img src="https://img.shields.io/github/downloads/TazakiN/YTDugem/total?style=flat-square&color=ff4e45" alt="Downloads"></a>
    <img src="https://img.shields.io/badge/platform-Windows-333?style=flat-square" alt="Platform: Windows">
    <a href="LICENSE"><img src="https://img.shields.io/github/license/TazakiN/YTDugem?style=flat-square&color=333" alt="License: GPL-3.0"></a>
  </p>

  <p>
    <a href="https://github.com/TazakiN/YTDugem/releases/latest">Download</a> ·
    <a href="#features">Features</a> ·
    <a href="#installation">Installation</a> ·
    <a href="#usage">Usage</a> ·
    <a href="#building-from-source">Build from source</a> ·
    <a href="https://github.com/TazakiN/YTDugem/issues">Issues</a>
  </p>
</div>

## Why YTDugem

Most YouTube Music desktop apps wrap the website inside Electron or a hidden browser. **YTDugem** renders natively in Rust (`egui` + `rodio`), so it launches fast, keeps memory usage low, and stays responsive even on modest hardware.

| | YTDugem | YouTube Music in Chrome | Electron-based clients |
| --- | --- | --- | --- |
| Memory with a song playing | **~130–160 MB** | ~500 MB | ~400–650 MB |
| Runs a web browser inside | **No** | Yes | Yes |
| Built-in audio engine | **Native (`rodio`)** | Browser | Browser |

> **Upgrading from YTDugem `0.5.1` or earlier?**
> Starting with **`v0.6.0`**, YTDugem is rebased on [`grapedjuice/ytm-rs`](https://github.com/grapedjuice/ytm-rs) (the previous BitChord-based codebase is archived on the [`legacy/bitchord`](https://github.com/TazakiN/YTDugem/tree/legacy/bitchord) branch). Existing `0.5.1` installs update automatically and clean up the old `tools/` folder on first launch, **but you will need to sign in to YouTube Music again** after updating.

## Features

**Listening & Library**
- **Music feed & Explore:** Listen again, Quick picks, personalized mixes, charts, new releases, and mood filters.
- **Library & Uploads:** Liked songs, saved albums/playlists, history, podcasts, and drag-and-drop music uploads.
- **Playback:** Queue, song radio, shuffle & Smart shuffle, repeat, autoplay, gapless playback, crossfade, A-B repeat, sleep timer, and Skip silence.
- **Sound shaping:** 10-band equalizer with presets, volume normalization, playback speed (pitch-preserving or turntable-style), transpose, and AirPlay / Chromecast output.
- **Offline downloads:** Save songs as tagged `.m4a`, `.opus`, or `.mp3` with embedded cover art and synced lyrics.
- **Skip non-music parts:** SponsorBlock integration for skipping intros, talking, and sponsor breaks in music videos.
- **Recognize song:** Identify tracks playing in other apps directly from the search bar.

**Lyrics & Visuals**
- **Synced karaoke lyrics:** Word-by-word lyrics with automatic fallback sources, romanization, translations, and per-song timing offsets.
- **Sing mode:** Vocal reduction / removal running locally on your PC.
- **Animated backdrop & themes:** Reactive album-art shader background, full-screen Now Playing, light/dark modes, frosted glass / Mica / Acrylic on Windows 11, custom fonts, and dozens of installable community themes.

**Social & Desktop**
- **Listen together:** Host or join synchronized jam sessions (up to 16 listeners).
- **Spotify transfer:** Migrate playlists and Liked Songs to YouTube Music.
- **Integrations:** Discord Rich Presence, Last.fm, and ListenBrainz scrobbling.
- **Desktop ergonomics:** System media controls, taskbar thumbnail buttons, close-to-tray, global media shortcuts, Command Palette (`Ctrl+K`), mini player (`Ctrl+M`), and automatic background updates.

## Installation

Grab the latest Windows build from the [Releases page](https://github.com/TazakiN/YTDugem/releases/latest). Once installed, YTDugem checks for updates automatically in the background.

### Windows Installer (Recommended)
1. Download **`YTDugem-windows-x86_64-setup.exe`**.
2. Run the setup — it installs per-user into `%LOCALAPPDATA%\Programs\YTDugem` (no administrator prompt required) and adds Start menu & *Apps & features* entries.

### Windows Portable
1. Download **`YTDugem-windows-x86_64.zip`**.
2. Extract the `YTDugem` folder anywhere writable and run **`YTDugem.exe`**.
3. Settings and cache stay in a local `data` folder beside `YTDugem.exe`, and in-app updates replace `YTDugem.exe` in place.

<sub>Update checks use GitHub's API (60 unauthenticated requests/hour per IP). On a shared network or VPN, you can set `YTM_GITHUB_TOKEN` to a read-only GitHub personal access token.</sub>

## Usage

| To… | Do this |
| --- | --- |
| **Sign in** | **Settings › Account › Sign in with Google** to unlock your feed, library, likes, and history. |
| **Change themes** | **Settings › Themes** to switch built-in looks, import a theme JSON, or install community themes. |
| **Shape audio** | **Settings › Equalizer**, **Settings › Sound**, and **Settings › Playback**. |
| **Tune lyrics** | **Settings › Lyrics** for source priority, translations, romanization, and timing offset. |
| **Listen together** | Open **Listen together** in the sidebar to start or join a jam session. |
| **Scrobble / RPC** | **Settings › Connections** for Discord Rich Presence, Last.fm, ListenBrainz, and Spotify transfer. |

## Building from source

Install the [Rust toolchain](https://rustup.rs/) (MSVC C++ build tools on Windows):

```powershell
git clone https://github.com/TazakiN/YTDugem.git
cd YTDugem
cargo build --release --locked
```

The compiled executable is at `target\release\YTDugem.exe`.

To run tests and lints:

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

## License

YTDugem is licensed under the [GNU General Public License v3.0](LICENSE).

## Acknowledgements

- **[ytm-rs / Aeri](https://github.com/grapedjuice/ytm-rs)** by `grapedjuice` and contributors — YTDugem `0.6.0+` is built directly on top of `ytm-rs` under GPL-3.0.
- **[egui](https://github.com/emilk/egui)**, **[rodio](https://github.com/RustAudio/rodio)**, and **Symphonia** for native UI and audio playback.
- **[Better Lyrics](https://github.com/better-lyrics)** for Kawarp background inspiration and community theme compatibility.
- **[yt-dlp EJS](https://github.com/yt-dlp/ejs)** and **[SongRec](https://github.com/marin-m/SongRec)** (GPL-3.0).
