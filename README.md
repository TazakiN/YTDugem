<div align="center">

<img src="docs/images/banner.png" alt="YTDugem: a native YouTube Music player for the desktop, written in Rust" width="100%" />

<br />

[![Latest release](https://img.shields.io/github/v/release/TazakiN/YTDugem?style=flat-square&color=3fe0c5&labelColor=0b0d0e)](https://github.com/TazakiN/YTDugem/releases/latest)
[![Build](https://img.shields.io/github/actions/workflow/status/TazakiN/YTDugem/check.yml?branch=main&style=flat-square&label=build&labelColor=0b0d0e)](https://github.com/TazakiN/YTDugem/actions/workflows/check.yml)
[![Downloads](https://img.shields.io/github/downloads/TazakiN/YTDugem/total?style=flat-square&color=9b4dff&labelColor=0b0d0e)](https://github.com/TazakiN/YTDugem/releases)
[![License: GPL-3.0](https://img.shields.io/github/license/TazakiN/YTDugem?style=flat-square&color=3fe0c5&labelColor=0b0d0e)](LICENSE)
[![Platform: Windows](https://img.shields.io/badge/platform-Windows%2010%2F11-9b4dff?style=flat-square&labelColor=0b0d0e)](#download)
[![Made with Rust](https://img.shields.io/badge/made%20with-Rust-3fe0c5?style=flat-square&logo=rust&labelColor=0b0d0e)](https://www.rust-lang.org)

**A native YouTube Music player for the desktop.**<br />
A Rust rewrite of [BitChord](https://github.com/kushagrasinghx/BitChord): drawn with egui, played through mpv.<br />
No JVM, no embedded browser, no web frontend.

[**Download**](#download) · [Website](https://tazakin.github.io/YTDugem/) · [Features](#features) · [Screenshots](#screenshots) · [Build from source](#build-from-source) · [User guide](docs/USAGE.md) · [Contributing](#contributing)

</div>

<br />
<!--
<p align="center">
  <img src="docs/images/home.jpg" alt="YTDugem Home playing Sunny by Yorushika: the top bar with Home, Explore and Library, Recents, playlist shelves, and the floating player bar" width="90%" />
</p>-->

> [!NOTE]
> YTDugem is a working rewrite, **not yet at feature parity** with upstream BitChord. Windows comes first, and Linux is kept working where practical. See [what has not been ported](#not-yet-ported).

> **Author's note.** I really like [BitChord](https://github.com/BitChord), but I prefer to control the player from my laptop rather than from my phone. So I built YTDugem for my own use.
>
> YTDugem is a **vibe-coded app**. Part of the reason for this project was to see what Opus 5.5 can do (and didn't want to leave my subs tokens unused lol)
>
> — [TazakiN](https://github.com/TazakiN)

## Features

<table>
<tr>
<td width="50%" valign="top">

🏠 **Home, Explore and search**<br />
Real YouTube Music shelves, Recents, new releases, charts, and moods & genres. Search suggests as you type and previews the top result and songs. Public browsing needs no account.

🎤 **Synced lyrics**<br />
Line- and word-timed lyrics from eleven providers. Reorder them or turn them off, and switch sources for a song from the lyrics panel.

👤 **Artist pages**<br />
Banner, top songs, albums, singles, related artists and the biography. Click any artist name to open one.

🎚️ **Sound you control**<br />
Seven-band equalizer with presets, stereo balance, loudness normalization, skip silence, crossfade, 0.5–2× speed and output-device choice.

📊 **Listening stats**<br />
Top songs, artists and albums, listening by hour and day, and a yearly Wrapped card. Kept only on your computer.

</td>
<td width="50%" valign="top">

🪟 **Clean desktop layout**<br />
One top bar, centred pages, and a player bar floating over the page. Choose the **Classic** theme or translucent **Liquid Glass**.

📚 **Your library, your way**<br />
Liked songs, history, local playlists, and local files with drag-and-drop import. Playlists import and export as M3U8 or CSV.

🔐 **Optional Google sign-in**<br />
Personalized Home, account playlists, likes and ratings. Saved sessions are encrypted with Windows DPAPI.

🎮 **Discord, media keys and tray**<br />
Opt-in Discord Rich Presence through the local Discord app, Windows media controls, and playback from the tray.

⬇️ **Downloads, SponsorBlock and updates**<br />
Save audio with embedded metadata, optionally skip the talking parts of music videos, and update in place with a checked download.

</td>
</tr>
</table>

The [user guide](docs/USAGE.md#features) describes each feature in detail, including its limits.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/images/lyrics.jpg" alt="Full-screen player with word-synced lyrics" /></td>
    <td width="50%"><img src="docs/images/now-playing.jpg" alt="Full-screen player with artwork, current lyric line, seek bar and volume" /></td>
  </tr>
  <tr>
    <td align="center"><sub><b>Word-synced lyrics</b></sub></td>
    <td align="center"><sub><b>Full-screen player</b></sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/search.jpg" alt="Search box with suggestions, a top-result artist and song previews" /></td>
    <td><img src="docs/images/artist.jpg" alt="Artist page with banner, Play, Shuffle and Mix buttons, and top songs" /></td>
  </tr>
  <tr>
    <td align="center"><sub><b>Search</b></sub></td>
    <td align="center"><sub><b>Artist pages</b></sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/explore.jpg" alt="Explore page with new releases, charts, moods and trending shelves" /></td>
    <td><img src="docs/images/liquid-glass.jpg" alt="Home in the Liquid Glass theme, tinted by the playing song's artwork" /></td>
  </tr>
  <tr>
    <td align="center"><sub><b>Explore</b></sub></td>
    <td align="center"><sub><b>Liquid Glass theme</b></sub></td>
  </tr>
</table>

<p align="center">
  <img src="docs/images/equalizer.jpg" alt="Settings with the seven-band equalizer on the Acoustic preset, balance, loudness normalization and skip silence" width="70%" /><br />
  <sub><b>Equalizer and audio settings</b></sub>
</p>

## Download

| Package | Best for |
|---|---|
| [**`YTDugem-windows-x86_64-setup.exe`**](https://github.com/TazakiN/YTDugem/releases/latest) | Most people. Installs for your user without admin rights and adds a Start menu entry. |
| [`YTDugem-windows-x86_64.zip`](https://github.com/TazakiN/YTDugem/releases/latest) | Portable use. Extract the archive and run `YTDugem/YTDugem.exe`. |
| [`YTDugem-windows-x86_64-full.zip`](https://github.com/TazakiN/YTDugem/releases/latest) | Portable use offline. The same, with the tools already inside (about 210 MB). |

The installer and the smaller ZIP hold only the app. On first start it downloads what it needs, **mpv, yt-dlp, FFmpeg/ffprobe and Deno** (about 200 MB), straight from each project's GitHub release into the `tools` folder beside the executable, at pinned versions checked by SHA-256. You don't have to install anything or change `PATH`. Each release also has a `.sha256` file for checking the download, and the app offers new stable releases itself.

> [!IMPORTANT]
> The first start needs internet access to download the tools. Keep the `tools` folder beside `YTDugem.exe`, or they are downloaded again.

Untested builds of every `main` commit are attached to the [CI runs](https://github.com/TazakiN/YTDugem/actions). For Linux and WSL, see the [user guide](docs/USAGE.md#linux).

## Keyboard shortcuts

| Keys | Action | Keys | Action |
|---|---|---|---|
| <kbd>Space</kbd> | Play / pause | <kbd>Ctrl</kbd>+<kbd>F</kbd> | Search |
| <kbd>Alt</kbd>+<kbd>←</kbd> / <kbd>→</kbd> | Previous / next | <kbd>Ctrl</kbd>+<kbd>K</kbd> | Command palette |
| <kbd>F11</kbd> | Full-screen player | <kbd>Ctrl</kbd>+<kbd>L</kbd> | Import local files |
| <kbd>L</kbd> / <kbd>Q</kbd> | Lyrics / queue (full-screen player) | <kbd>Ctrl</kbd>+<kbd>,</kbd> | Settings |
| <kbd>Esc</kbd> | Close | <kbd>Ctrl</kbd>+<kbd>Q</kbd> | Quit |

[All shortcuts](docs/USAGE.md#keyboard-shortcuts)

## Build from source

You need [Rust](https://rustup.rs) 1.95 or newer (MSVC toolchain on Windows), plus **mpv**, **yt-dlp** and **FFmpeg** on `PATH`.

```sh
git clone https://github.com/TazakiN/YTDugem.git
cd YTDugem
cargo run --release --locked
```

To build the same portable ZIP that releases ship, and fetch the pinned, SHA-256-checked tools into `dist/tools`, run:

```sh
cargo xtask package   # build and package dist/YTDugem-windows-x86_64.zip
cargo xtask smoke     # test the extracted ZIP in a clean folder (it downloads its tools)
```

<details>
<summary><b>Project layout</b></summary>

| Path | Contents |
|---|---|
| `src/ui.rs`, `src/ui/` | egui interface: pages, search, full-screen player, stats, Liquid Glass, updater |
| `src/player.rs` | mpv process, IPC and playback controls |
| `src/services.rs`, `src/services/` | YouTube Music search and browse, lyrics, downloads, local import |
| `src/auth.rs` | Browser sign-in and encrypted session storage |
| `src/store.rs`, `src/stats.rs` | Library persistence, backups and locking; listening stats |
| `src/integrations.rs`, `src/discord.rs`, `src/tray.rs` | Media controls, Discord Rich Presence, tray icon |
| `src/runtime.rs` | Finding the `tools` folder |
| `src/tools.rs` | Downloading the pinned tools from their own releases |
| `xtask/` | `cargo xtask ci`, `package` and `smoke` |
| `scripts/` | Packaging, installer and Windows smoke tests |

</details>

## Not yet ported

YTDugem does not have these upstream BitChord features yet: syncing local playlists to your account, brand-channel discovery, Spotify and other source modules, Last.fm and ListenBrainz, listen-together, canvas video, Automix, and the dynamic equalizer. Android, TV, Wear OS and web targets are out of scope.

Account playlist editing and ratings are unit tested against made-up fixtures but **still need verification with a real Google account**. The [user guide](docs/USAGE.md) tracks every gap.

## Contributing

Bug reports and pull requests are welcome. Before you open a pull request, run the same checks as CI:

```sh
cargo ci   # fmt, clippy -D warnings, tests and a release build
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for tests that need network access or audio, and [SECURITY.md](SECURITY.md) for reporting vulnerabilities. Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).

## Acknowledgements

- [**BitChord**](https://github.com/kushagrasinghx/BitChord) by kushagrasinghx and contributors: the original app whose design and behavior YTDugem follows.
- [egui](https://github.com/emilk/egui), [mpv](https://mpv.io), [yt-dlp](https://github.com/yt-dlp/yt-dlp), [FFmpeg](https://ffmpeg.org) and [Deno](https://deno.com), which do most of the heavy lifting.
- The lyrics providers, [SponsorBlock](https://sponsor.ajay.app) and the [Inter](https://rsms.me/inter/) typeface.

## License

YTDugem is free software under the [GNU General Public License v3.0 only](LICENSE). It is based on BitChord; see [NOTICE](NOTICE) for attribution and bundled third-party software.

<sub>YTDugem is an independent client. It is not affiliated with, endorsed by, or sponsored by YouTube or Google. Artwork in the screenshots belongs to its respective owners. Only download media you are authorized to save.</sub>
