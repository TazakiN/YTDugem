# Using YTDugem

## Install

### Windows installer

Run `YTDugem-windows-x86_64-setup.exe` from the [latest release](https://github.com/TazakiN/YTDugem/releases/latest). It installs for the current user into `%LOCALAPPDATA%\Programs\YTDugem` without administrator access, and adds a Start menu entry (and, optionally, a desktop shortcut). It contains the same files as the portable ZIP, and downloads the audio tools on first start the same way. Uninstall it from **Settings → Apps**. Your library and sign-in are kept.

### Windows portable ZIP

Extract `YTDugem-windows-x86_64.zip`, then double-click `YTDugem/YTDugem.exe`. The ZIP holds only the app (about 14 MB). On first start, a **Getting the audio tools** dialog downloads mpv, yt-dlp, FFmpeg/ffprobe and Deno, about 200 MB, straight from each project's GitHub release into a `tools` folder beside the executable. Each download is the version pinned in `scripts/runtime-tools.json` and is checked against its SHA-256. The app cannot be used until the download finishes; if it fails, the dialog shows why and offers **Retry**. This needs internet access once, and again only when a later release pins another version of a tool. You do not need to install audio tools, use administrator access, or change the system `PATH`. The app prepends its own `tools` folder to the environment inherited by its audio processes. Copies from 0.4.8 and earlier, whose ZIP carried the tools, keep theirs.

For a computer without internet access, use `YTDugem-windows-x86_64-full.zip` instead (about 210 MB). It already holds the same pinned tools in `tools`, with their licenses in `third-party`, so nothing is downloaded. Extract all of it and keep the `tools` folder and `runtime-sources.json` beside `YTDugem.exe`. Updates still need internet access, and keep the tools you have.

#### Updates

At startup, YTDugem checks the [latest release](https://github.com/TazakiN/YTDugem/releases/latest) on GitHub. **Settings → About → Check for updates** runs the same check. When a newer stable release exists, a dialog offers **Update now**. The app downloads the release ZIP into a `.update` folder beside `YTDugem.exe` and checks it against its `.sha256` file. The ZIP holds only the app, so the `tools` folder is kept; a tool whose pinned version changed is downloaded again at the next start. When you choose **Restart now**, it stops playback, swaps in the new files and restarts. Your library and sign-in live in the application-data directory and are not touched. If any file cannot be replaced, the folder is restored and an error is shown. Pre-releases are never offered.

Installed and portable copies update the same way. In-place updates need a folder you can write to, with `YTDugem.exe` and `tools/mpv.exe` beside it. The installer's folder qualifies, and for an installed copy the update also changes the version shown in Apps & features. Elsewhere (a build from `target/`, a renamed exe, Linux), the dialog opens the release page instead. Set `YTDUGEM_NO_UPDATE_CHECK=1` to skip the startup check. This differs from upstream, whose dialog only opens the installer in the browser.

### From source

Install [Rust](https://rustup.rs), **mpv**, **yt-dlp**, and **FFmpeg** (including ffprobe), then:

```sh
cargo run --release --locked
```

On Windows, use Rust with the MSVC build tools. Build the portable ZIP with `cargo xtask package`. It needs Python, plus 7-Zip or native Windows `tar` with 7z support; set `SEVENZIP` to override the 7-Zip path. The packager also fetches the same pinned, SHA-256-checked tools into `dist/tools`, which a build run from `target/` uses. Without them, a Windows build downloads its tools on first start like a release; elsewhere, install mpv, yt-dlp and FFmpeg yourself or use the executable overrides below.

### Linux

On Debian/Ubuntu: `sudo apt install mpv yt-dlp ffmpeg libxkbcommon0 libgl1`. A graphical X11/Wayland session is required. Keep yt-dlp current when YouTube changes its player.

For a user-local installation, run `sh scripts/install-linux.sh`. The resulting executable is `~/.local/bin/ytdugem`, so add `~/.local/bin` to `PATH`. The script also installs the desktop launcher and icon.

### WSL/WSLg

YTDugem automatically uses X11 and Mesa's software renderer to work around EGL/Zink driver initialization failures. Run it from your WSL terminal, not a separate Windows shell.

- Set `BITCHORD_WSL_COMPAT=0` to opt back into the default graphics path if your WSL GPU driver works.
- To apply the workaround to an older build, run `env -u WAYLAND_DISPLAY LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe cargo run --release --locked`.
- If WSLg still fails to present the window, use the native Windows executable instead. It does not depend on WSLg, Mesa or the WSL display server.

## Features

- **Home and search:** Desktop Home with real YouTube Music shelves, browsable albums and collections, live search (the **Top result**, the best matching artist or else the first song, with **Open** or **Play**, beside the first four songs on wide windows and above them on narrow ones; then the other artists and the playlists; then the remaining songs with **Play all**; a playlist card opens the playlist; a search that fails says why, with **Retry** to run it again, instead of showing no results) and Explore, artwork, and a local audio library. Selecting a Home song starts playback. Home opens with **Recents**, up to 12 recently played songs (your account's YouTube Music history when signed in, otherwise this computer's) in a grid of up to three columns with **Play all**; each shelf below fits as many cards as the width allows and stretches them to fill it, and the arrows over a shelf's ends scroll it a page at a time. Search and album or playlist pages each show their own loading state, so one page loading does not mark another as loading.
- **Pull to refresh Home:** with Home already scrolled to the top, keep scrolling up (about three mouse-wheel notches, or a touchpad swipe) and a ring fills above the shelves; when it is full, Home reloads. The shelves on screen stay until the new ones arrive, and are kept if the reload fails. Once the new shelves arrive, artwork is downloaded again, so covers that failed to load get another try. A scroll that only brings the page back up to the top does not refresh it: the pull has to start at the top. A YTDugem addition, after the web's pull-to-refresh.
- **Explore:** New releases, Charts and Moods & genres buttons, YouTube Music's Explore shelves, and mood and genre tiles that open their playlists. Each sub-page has Back to Explore, and the top bar's Back also steps through the sub-pages you opened; the refresh button reloads everything.
- **Artist pages:** artist banner, top songs, releases and related artists, opened from a song's artist name, an artist card or search results. See [Artist pages](#artist-pages).
- **Expanded player:** artwork view with a blurred background, controls, synchronized lyrics and queue views.
- **Google sign-in:** sign-in runs in a normal isolated Chrome/Edge/Chromium window. After that window closes, the session is captured securely in a headless browser. You can also enter cookies manually in a masked field (Cookie header, Netscape or JSON).
  - Encrypted saved accounts support adding, switching and removing sessions.
  - Authenticated Home, history and library requests are implemented, and so are playback and download cookies.
  - Signed in, songs you play are registered in your YouTube Music history as upstream does (the `playback`, `atr` and `watchtime` stats pings), so they show in Recents after a refresh and on your other devices. Local files are not registered. Failures are written to standard error as `YTDugem: history: …` (debug builds only show them; the Windows release has no console). A real account has not yet confirmed it in automated tests.
  - Real-account sign-in and personalized results still require user verification. Brand-channel discovery is not yet ported.
- **Playback:** real local and online playback through mpv, with play/pause, seeking, previous/next, volume, speed (0.5–2×), shuffle and repeat. A song that cannot be played is skipped, with one message naming it, when more are queued; after three failures in a row (offline, or signed out) playback stops instead. The mouse wheel over the player bar's volume button changes the volume, and its popup has a Mute button (also **M**) that goes back to the earlier volume.
  - Shuffle reorders the queue itself, as upstream does, so the queue shown is the order that plays. Turning it on shuffles what is queued, and a list started while it is on plays the chosen song first and the rest shuffled. **Play next** still puts a song next. Turning Shuffle off puts the queue back in the order it had; songs added in between go after the rest. Upstream keeps your hand-queued songs and AutoPlay's apart while shuffling. YTDugem keeps one flat queue, so Shuffle mixes everything queued.
- **Layout:** one top bar holds the app name, the **Home**, **Explore** and **Library** tabs, the search field, audio output, Settings and your account; empty space in it moves the window and a double click maximizes it. Its Back button returns to the page you came from as you left it: the same album or playlist, search results or Explore sub-page. History, Downloads, Local music and Listening stats open from the top of the Library page. Pages are centred and at most 1240 px wide. The playback controls are a bar floating over the bottom of the page: the transport, what is playing with a seekable progress line, the track menu, lyrics, queue and a volume popup. This layout is a YTDugem addition, not an upstream BitChord one. The earlier sidebar and the **Playback controls** setting are gone; a `player_bar` value left in `library.json` is ignored.
- **Theme:** **Settings → Appearance → Theme** switches between **Classic** (default) and **Liquid Glass**, a YTDugem addition inspired by Apple's Liquid Glass: the playing track's blurred artwork (or a cool gradient when nothing with artwork has played) shows through the top bar and the player bar, which become translucent, rim-lit glass. As in Apple's guidance, glass stays on these controls: the page and settings groups are plain, darker surfaces, and buttons show a rim only while hovered or pressed. List highlights are rounded to match. egui cannot blur what is behind a surface, so the glass is tinted rather than frosted; the Now Playing sheet keeps its own artwork-backed look.
- **Skip non-music sections:** **Settings → Playback → Skip non-music sections (SponsorBlock)** (off by default) skips the intros, outros and talking parts of music videos that SponsorBlock users marked as `music_offtopic`. A section is skipped once, when playback reaches it. Seeking back into it plays it, and a section that runs to the end moves on to the next track. A failed or slow lookup just means nothing is skipped. See [Configuration and data](#configuration-and-data) for what is sent. This is a YTDugem addition, not an upstream BitChord feature.
- **Queue:** an editable queue with play-next, remove, reorder, clear and play-all. After **Clear**, **Undo** in its place puts the songs back until something new is queued (a YTDugem addition).
- **Song menu:** every place that shows one song opens the same menu: the "···" button or a right-click on a song row, and a right-click on a song card on Home and Explore, on the search page's top result when it is a song, or on a Listening stats top song. It offers Like and Dislike (signed in, YouTube songs), Add to playlist, Download, Start radio, Play next, Add to queue, Open album and Open artist; the player's own menu adds Sleep timer and Share. **Play next** and **Add to queue** confirm with a short message. **Start radio** plays the song, if it is not already playing, and replaces the queue with its radio. **Open album** asks YouTube for the song's album unless it is the playing song, and says so when it has none. Albums, playlists and artists keep their own click behaviour and have no song menu.
- **Library:** persistent liked songs, recently played tracks, local playlists and settings, with atomic saves and a backup. A corrupt library is preserved and saving is disabled rather than silently overwriting it.
- **YouTube Music account playlists and ratings** (signed in only): the Library lists your account playlists next to your local ones. "Add to playlist" offers both, and it can create a new account playlist seeded with the song. Owned account playlists support removing and reordering songs, renaming, editing the description and privacy, and deleting, and you can save or remove other playlists in your library. Like and Dislike are in the player menu, the full player's heart and every YouTube song row's menu. Row menus read the rating from your Liked Music playlist (up to its first 10 pages) and the playing song's rating from YouTube. Signed out, or for local files, only the local playlists are used, and local playlists are never changed by account edits. The request building and response parsing are unit tested against made-up fixtures; **real Google-account verification of these edits is still pending.**
- **Local import:** recursive import with metadata, plus file and folder drag-and-drop. Nothing is uploaded.
- **Recent searches and suggestions:** clicking the search box in the top bar (or Ctrl+F) while it is empty lists your last 10 searches, most recent first (20 are remembered); click one to run it again, its **×** to remove it, or **Clear recent searches** (also in **Settings → Privacy → Recent searches**). While you type, matching recent searches come first, followed by YouTube Music's search suggestions, fetched about 250 ms after you stop typing without your sign-in, so typing does not enter your account's search history. If suggestions cannot be fetched, only your recent searches are listed. Under them, a preview shows the **Top result** (the best matching artist, else the first song) with **Open** or **Play**, and the first three songs; it is searched at the same pause, also signed out, and only once a preview for exactly the typed text has arrived. Clicking a song plays it, clicking the top result opens or plays it, and **See all results** opens the results page. Up/Down choose an entry, Enter searches for it (or for what you typed), and Esc closes the list, then leaves the box. Searches are remembered when submitted, ignoring case and surrounding spaces, and are stored in `library.json`. A YTDugem addition.
- **Listening stats:** **Library → Listening stats** (or **Settings → Privacy → Listening stats → Open**) shows your listening for the last 7 days, the last 30 days, this year or all time: total listening time, plays, distinct songs and artists, top songs, artists and albums with play counts and artwork, and listening by hour of day and by day of week, plus a **Wrapped** card for the current year. Clicking a top song plays it; clicking an artist opens their page (or looks the name up). A play counts once you have heard 30 seconds of a song, or half of a song shorter than a minute. Listening time follows the playback position, so pauses and seeks do not add to it. Hours and days use the computer's current time zone (on Linux, UTC). **Settings → Privacy → Record listening stats** (on by default) pauses recording, and **Clear listening stats** deletes every recorded play after a confirmation. Stats stay on this computer: see [Configuration and data](#configuration-and-data). A YTDugem addition.
- **Filter and sort:** Local music, History and local playlists have a filter box (case-insensitive over title, artist and album) and a sort menu: the list's own order, recently added (Local music and playlists), title, artist or duration (unknown durations last). Play all and the queue use the filtered, sorted list. A YTDugem addition.
- **Playlist sync:** when signed in, local playlists under **Library → On this computer** (or on an individual local playlist page) can be synced with your Google YouTube Music account using the **Sync** button. Sync uses a safe additive merge: YouTube tracks unique to the local playlist are added to YouTube Music (linking to an existing account playlist with the same name, or creating a new private one), tracks unique to YouTube Music are pulled locally, and local audio files stay on this computer untouched. Once linked, adding, removing, or renaming songs/playlists on either side in YTDugem propagates to the other. Deleting a local playlist only removes the local copy. A YTDugem addition.
- **Playlist files:** a local playlist page has **Export playlist** and Local music has **Export library**: type the path of a new file and choose **M3U8** (extended M3U with `#EXTINF`; local songs as file paths, online songs as `https://music.youtube.com/watch?v=` links) or **CSV** (`title,artist,album,duration,url`). An existing file is never replaced. **Library → On this computer → Import playlist file** reads an `.m3u` or `.m3u8` file into a new local playlist named after the file: paths (relative ones from the playlist's folder) become local tracks when a supported audio file exists there, YouTube and YouTube Music video links become online tracks, and missing files, other links and duplicates are skipped and counted. Network paths (`\\server\share\…`) are skipped without being opened, so a downloaded playlist cannot make Windows contact another computer. There is no file picker: paste a path (Explorer's "Copy as path" quotes are accepted). A YTDugem addition.
- **Downloads:** audio downloads with embedded metadata through yt-dlp/FFmpeg. Downloaded files become available in the local library.
- **Lyrics:** fifteen upstream lyrics-provider handlers, with ordered enable/disable/reset settings, manual provider selection and retry, source attribution, line and word timing, and a plain-text fallback. Embedded local lyrics are supported. Availability and catalogue coverage depend on external providers; parser tests are not proof that each live service works.
- **Audio:** a persisted seven-band manual equalizer, upstream presets and stereo balance through mpv/FFmpeg filters. Two optional toggles, both off by default, use the same filter chain and apply to the song that is playing: **Loudness normalization** (FFmpeg `dynaudnorm`, a single-pass gain rider over a ~15 s window, peak target 0.9, at most 10x gain; it evens out volume between songs but is not ReplayGain or EBU R128 two-pass normalization) and **Skip silence** (FFmpeg `silenceremove`: leading silence below -60 dB is dropped, and any silent stretch below -60 dB longer than 2 s, including trailing silence, is shortened to about 2.5 s; shorter or louder musical pauses are kept). With Skip silence on, the elapsed time runs behind the track length by the amount trimmed, so a song ends that much before its displayed duration; a crossfade is shortened by the same amount, or replaced by a normal track change when more than the crossfade length was trimmed. You can select an audio device reported by mpv and set a Windows exclusive-output preference. This is not upstream's custom DSP or dynamic tone-pad EQ, and it does not guarantee bit-perfect output.
- **Timers:** sleep timer, stop-after-track, and keyboard shortcuts.
- **One window:** YTDugem runs once per library. Starting it again while it runs, even hidden in the tray by **Keep playing in the tray**, brings the open window back instead of showing an error. A YTDugem addition.
- **System media controls:** Linux MPRIS and Windows system media-control integration, when available in the desktop session.
- **Discord Rich Presence:** opt-in, through the local Windows Discord IPC pipe, with no account token.
  - It shows title and artist, artwork, and a playback countdown.
  - As in upstream, you can customize the card: the activity verb (Listening, Playing, Watching, Competing), the name after it, whether the song or the artist leads in member lists, and each button's visibility and label. Labels can use `{song_name}`, `{artist_name}` and `{album_name}`. Settings previews the profile card and the member-list line.
  - Upstream's online/idle/do-not-disturb status choice is not ported. It needs upstream's account-token route, and YTDugem only uses the local IPC pipe.
  - Pausing, stopping or disabling it clears the presence.
  - Background IPC uses bounded I/O, coalesced updates and reconnects.
  - Real named-pipe fake-server tests pass. Real Discord profile rendering still needs [interactive verification](VERIFYING_WINDOWS.md#discord-presence-interactive-verification).

This is a working desktop rewrite, **not yet feature parity with every upstream desktop integration or a pixel-identical UI**. The following have not been ported:

- syncing local liked songs to the account
- brand-channel discovery
- Spotify and other music source modules
- Last.fm and ListenBrainz
- listen-together
- canvas video
- Automix
- dynamic equalizer
- MSI package (the release has an Inno Setup `setup.exe` instead)

Android, TV, watch, backend and web targets are deliberately excluded.

## Artist pages

To open an artist, click the artist name wherever it is shown: song rows, the player bar, the full player, the queue, an album page header, or the subtitle of a card. You can also choose "Open artist" in any song's menu, click an artist card (for example in "Fans might also like"), or use the Artists row at the top of search results.

An artist page shows the banner image and name, the subscriber count and monthly audience, and Play, Shuffle, Mix (artist radio) and, when you are signed in, Subscribe. Below these are a Latest release card, Top songs, and the shelves YouTube Music provides (Albums, Singles & EPs, Videos, Live performances, Featured on, Playlists, Fans might also like), with "See all" where YouTube Music offers one. About shows the artist's biography.

When a song credits several artists, each linked name opens its own page. Tracks saved before artist pages were added, and downloaded or imported files, carry no artist links. Clicking their artist name searches for an artist with exactly that name and opens the page only on an exact match; otherwise a message is shown. Local audio files without a YouTube match have no artist page.

Known gaps compared with the Apple Music-style design:

- Latest release is chosen by year only, because YouTube gives no release date. Among releases from the same year, the first one listed wins.
- YouTube Music does not provide upcoming concerts, editorial "Essential albums" quotes, radio shows and interviews ("More to hear", "More to see"), or structured artist facts such as hometown, birth date and genre, so these are not shown. About shows only the biography text.
- "Compilations" is approximated by YouTube's "Featured on" shelf.
- Artist names in the tray tooltip, Discord status and Windows media controls are not clickable.

## Lyrics providers

Settings lists the implemented upstream sources in priority order: lrc.red, BiniLyrics, BetterLyrics, BetterLyrics Portato, LyricsPlus, Unison, YouTube captions, YouTube Music, KuGou, LRCLIB, and Genius. You can enable or disable individual sources, reorder them with the buttons, or reset to defaults. The expanded player's lyrics panel shows the source that actually answered; clicking "Lyrics by …" opens the Choose lyrics provider drawer (upstream `LyricsProviderSheet`). The drawer asks every source about the song at once, whether or not it is enabled in Settings, and marks each row as fetching, found, or not found. A source that found lyrics switches at once without asking again; a source that is still looking is applied when it answers; a source with no lyrics, or the one already shown, cannot be picked. Unlike upstream, which asks an unchecked source only when you tap it, opening the drawer queries all of them. Line and word highlighting and seeking depend on the timing data available. Scrolling the lyrics by hand stops them following the song for 5 seconds, so you can read ahead; clicking a line follows again at once. Background (answering) vocals get their own smaller line under the lyric they answer, shown only while they are sung: read from TTML's `ttm:role="x-bg"` spans, or split off a trailing bracket for other sources, as upstream. Not yet ported: the backing line is not translated or romanized, and it does not scale in as upstream does.

Musixmatch and PaxSenix (including its Spotify and Musixmatch routes) are no longer offered: upstream removed them in v1.10.1 after a legal notice from Musixmatch, and YTDugem follows. Saved settings drop them on the next start, and a PaxSenix API key saved by an earlier version is deleted. No lyrics source needs an API key.

HTTP errors, geoblocks and rate limits can stop any individual source from working, and a fallback result from another provider does not verify that source. See [Windows verification](VERIFYING_WINDOWS.md) for manual and live checks.

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| Ctrl+F | Search |
| Ctrl+L | Local import |
| Ctrl+K | Command palette (search YouTube Music) |
| Ctrl+, | Settings |
| / | On the Settings page: focus the settings search |
| Ctrl+R / F5 | Reload the open page (Home, Explore, search, library, album/playlist, artist) |
| Enter | Submit |
| Up / Down, Enter, Esc | In the search box: choose a recent search or suggestion, search for it, close the list |
| Ctrl+Enter | Play the first local, search or collection result |
| Space | Play/pause (not while typing or in a dialog); while a song is still opening, it starts paused |
| Alt+Left / Alt+Right | Previous / next |
| M | Mute / unmute (not while typing or in a dialog) |
| Mouse wheel over the volume button | Volume up or down, 5 per notch |
| Mouse Back button | Back to the previous page; closes the expanded player (or its open pane) first |
| F11 | Open or close the expanded player |
| L / Q | Lyrics / queue in expanded mode |
| Esc | Close |
| Ctrl+Q | Quit |

## Configuration and data

Public search needs no account credentials or API keys. Online playback depends on YouTube availability, authentication restrictions, network policy, and yt-dlp support. Failures are displayed rather than treated as successful playback. Only download media you are authorized to save.

**Skip non-music sections** is off by default because it contacts a third-party service, [SponsorBlock](https://sponsor.ajay.app). When it is on, YTDugem sends only the first four hex digits of the SHA-256 hash of each YouTube video ID it plays. The response covers many videos, and YTDugem picks out the one it is playing locally. No account or other data is sent, and local files are never looked up.

| Variable | Purpose |
|---|---|
| `BITCHORD_MPV` | mpv executable override |
| `BITCHORD_YTDLP` | yt-dlp executable override (also passed to mpv) |
| `BITCHORD_DATA_DIR` | Override the directory containing `library.json` |
| `BITCHORD_AUDIO_OUTPUT=null` | Null audio output for headless tests |
| `BITCHORD_WSL_COMPAT=0` | Disable the WSL graphics workaround |
| `YTDUGEM_NO_UPDATE_CHECK=1` | Skip the update check at startup |

If the output device chosen under **Audio output** is no longer connected (an unplugged headset, or a driver update that changed its Windows id), music plays on the default output and a warning says so once. The choice stays saved and applies again when the device returns.

The library, credentials and stats live in YTDugem's own application-data folder (`%APPDATA%\YTDugem\data` on Windows, `~/.local/share/ytdugem` on Linux; **Settings → Privacy → Data folder** shows the exact path, and its **Open** button opens it). The first time a version with this folder starts, it copies the legacy BitChord folder (`%APPDATA%\BitChord\BitChord\data`, `~/.local/share/bitchord`) into it, sign-in included, and leaves the old folder untouched for older versions (only crash leftovers of temporary sign-in files are deleted there, and never copied). If the copy fails, that session uses the old folder, a warning says why, and the copy is tried again at the next start. The old folder can be deleted once no older version is used. The `BITCHORD_*` environment variables also remain compatible. New libraries download to `Music/YTDugem` by default, and existing libraries keep their configured download directory.

Thumbnails and artwork are cached on disk in `%LOCALAPPDATA%\YTDugem\cache\images` (`~/.cache/ytdugem/images` on Linux; `cache/images` inside `BITCHORD_DATA_DIR` when it is set), so they are not downloaded again at every start. At each start the least recently used pictures beyond 150 MB are deleted. The folder can be deleted at any time. Pictures start loading when they come within one screen of the window.

Listening stats are kept in `stats.json` beside `library.json`, never in the library file, and are never sent anywhere. Each play stores the song (id, title, artist, album, artwork link), when it started (UTC) and how many seconds were heard. Plays older than two years, and the oldest beyond 40,000 plays, are dropped. New plays are saved in the background about 30 seconds after they are recorded and when YTDugem exits. The save is atomic with a `stats.json.bak` copy, and a `stats.json` that cannot be read is left untouched: recording pauses and an error is shown instead of overwriting it.

Account credentials are stored separately in `auth/` beside the library. They are protected with Windows DPAPI on Windows and with 0700/0600 directory and file permissions on Unix. Manual cookies grant account access, so never share them.

Sign-in uses a separate temporary browser profile, not the cookies from your normal browser. Chrome, Edge or Chromium must be installed for browser sign-in, and Google may restrict automated browser login. Logging out removes the saved session, after a confirmation. Playback that is already running may keep its private temporary cookie file until the player stops.

A playback diagnostic for a local file or HTTPS stream is built in:

```powershell
.\YTDugem.exe --check-playback "C:\Music\track.flac" "C:\Temp\playback-report.json"
```
