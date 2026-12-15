use crate::model::Track;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Playlist {
    /// Stable identifier; libraries saved before ids existed get one on load.
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub tracks: Vec<Track>,
    /// Linked YouTube Music playlist id (without the `VL` prefix), when synced with an account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub youtube_id: Option<String>,
}

pub fn normalize_youtube_playlist_id(id: &str) -> Option<String> {
    let clean = id.trim().trim_start_matches("VL").trim();
    (!clean.is_empty()).then(|| clean.to_owned())
}

fn new_playlist_id(playlists: &[Playlist]) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let mut index = playlists.len();
    loop {
        let id = format!("local-{nanos}-{index}");
        if !playlists.iter().any(|p| p.id == id) {
            return id;
        }
        index += 1;
    }
}

/// Give blank or duplicated playlist ids a fresh, unique value and normalize YouTube links.
fn assign_playlist_ids(playlists: &mut [Playlist]) {
    for i in 0..playlists.len() {
        let duplicate = playlists[..i].iter().any(|p| p.id == playlists[i].id);
        if playlists[i].id.trim().is_empty() || duplicate {
            playlists[i].id = new_playlist_id(playlists);
        }
        playlists[i].youtube_id = playlists[i]
            .youtube_id
            .as_deref()
            .and_then(normalize_youtube_playlist_id);
    }
}

fn clean_playlist_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        anyhow::bail!("A playlist needs a name");
    }
    Ok(name.to_owned())
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    /// No longer shown (YouTube Music's own Liked Music playlist replaces it), but still saved
    /// so songs liked in earlier versions are not erased from the library file.
    pub liked: Vec<Track>,
    pub local: Vec<Track>,
    pub history: Vec<Track>,
    pub playlists: Vec<Playlist>,
    pub queue: Vec<Track>,
    pub volume: f64,
    pub speed: f64,
    pub download_dir: PathBuf,
    pub autoplay: bool,
    #[serde(default = "lyrics_enabled_default")]
    pub lyrics_enabled: bool,
    #[serde(default = "lyrics_order_default")]
    pub lyrics_order: Vec<String>,
    #[serde(default = "lyrics_sources_default")]
    pub lyrics_sources: Vec<String>,
    #[serde(default)]
    pub lyrics_sources_seen: Vec<String>,
    #[serde(default)]
    pub audio: AudioSettings,
    #[serde(default)]
    pub discord_enabled: bool,
    #[serde(flatten)]
    pub discord: crate::discord::Card,
    /// Upstream `crossfade_seconds`: 0 (off) to 12, blended equal-power between tracks.
    #[serde(default)]
    pub crossfade_seconds: u8,
    /// Upstream `keepRunningWhenClosed`: closing the window hides it to the tray instead.
    #[serde(default)]
    pub close_to_tray: bool,
    /// Lyrics translation destination tag; blank follows the Windows display language.
    #[serde(default)]
    pub translation_language: String,
    /// One of `services::DOWNLOAD_FORMATS`; unknown values fall back to `best`.
    #[serde(default = "download_format_default")]
    pub download_format: String,
    /// How surfaces and controls are drawn: the original flat look, or translucent glass.
    #[serde(default, deserialize_with = "deserialize_lenient")]
    pub theme: Theme,
    /// Skip SponsorBlock `music_offtopic` segments of YouTube tracks. Off by default: it
    /// contacts a third-party service.
    #[serde(default)]
    pub skip_non_music: bool,
    /// Prefer higher-bitrate (~256 kbps) authenticated audio when signed in with YouTube Premium.
    #[serde(default)]
    pub youtube_premium_audio: bool,
    /// Play the official audio-only counterpart instead of the music video when YouTube Music
    /// offers one.
    #[serde(default)]
    pub prefer_music_only: bool,
    /// Record plays in `stats.json` for the Stats page (local only). On by default.
    #[serde(default = "record_stats_default")]
    pub record_stats: bool,
    /// Submitted searches, most recent first; see `remember_search`.
    #[serde(default)]
    pub recent_searches: Vec<String>,
}

fn record_stats_default() -> bool {
    true
}

/// How many submitted searches are remembered.
pub const MAX_RECENT_SEARCHES: usize = 20;

/// Put a submitted query first, trimmed, dropping an earlier copy that differs only in case.
pub fn remember_search(list: &mut Vec<String>, query: &str) {
    let query = query.trim();
    if query.is_empty() {
        return;
    }
    forget_search(list, query);
    list.insert(0, query.to_owned());
    list.truncate(MAX_RECENT_SEARCHES);
}

/// Remove a remembered query, ignoring case.
pub fn forget_search(list: &mut Vec<String>, query: &str) {
    let query = query.trim().to_lowercase();
    list.retain(|q| q.to_lowercase() != query);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Classic,
    /// Translucent, rim-lit surfaces over a blurred artwork backdrop, after Apple's Liquid Glass.
    LiquidGlass,
}

/// Unknown or malformed values fall back to the default instead of failing the whole library.
pub(crate) fn deserialize_lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    serde_json::Value::deserialize(d).map(|value| serde_json::from_value(value).unwrap_or_default())
}

fn download_format_default() -> String {
    "best".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    pub equalizer_enabled: bool,
    #[serde(deserialize_with = "deserialize_audio_bands")]
    pub equalizer_bands: Vec<f64>,
    #[serde(deserialize_with = "deserialize_audio_number")]
    pub stereo_balance: f64,
    pub output_device: String,
    pub wasapi_exclusive: bool,
    /// Even out loudness between tracks (FFmpeg `dynaudnorm`); see `player::audio_filter`.
    pub loudness_normalization: bool,
    /// Trim leading silence and long silent gaps (FFmpeg `silenceremove`).
    pub skip_silence: bool,
}

fn audio_number(value: &serde_json::Value) -> f64 {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0.0)
}

fn deserialize_audio_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    serde_json::Value::deserialize(d).map(|value| audio_number(&value))
}

fn deserialize_audio_bands<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<f64>, D::Error> {
    serde_json::Value::deserialize(d).map(|value| {
        value
            .as_array()
            .into_iter()
            .flatten()
            .map(audio_number)
            .collect()
    })
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            equalizer_enabled: false,
            equalizer_bands: vec![0.0; 7],
            stereo_balance: 0.0,
            output_device: String::new(),
            wasapi_exclusive: false,
            loudness_normalization: false,
            skip_silence: false,
        }
    }
}

impl AudioSettings {
    pub fn sanitize(&mut self) {
        self.equalizer_bands = (0..7)
            .map(|i| {
                self.equalizer_bands
                    .get(i)
                    .copied()
                    .filter(|n| n.is_finite())
                    .unwrap_or(0.0)
                    .clamp(-12.0, 12.0)
            })
            .collect();
        self.stereo_balance = if self.stereo_balance.is_finite() {
            self.stereo_balance.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        if self.output_device.len() > 1024 || self.output_device.contains(['\r', '\n', '\0']) {
            self.output_device.clear();
        }
    }
}

pub fn audio_presets() -> &'static [(&'static str, [f64; 7])] {
    &[
        ("Flat", [0., 0., 0., 0., 0., 0., 0.]),
        ("Acoustic", [3., 1.5, 0., 1.5, 2.5, 2., 1.]),
        ("Bass Boost", [6., 4., 1.5, 0., 0., 0., 0.]),
        ("Bass Cut", [-6., -4., -1.5, 0., 0., 0., 0.]),
        ("Vocal", [-3., -1.5, 1., 3.5, 3., 1., -1.]),
        ("Treble Boost", [0., 0., 0., 0., 1.5, 3.5, 5.]),
        ("Treble Cut", [0., 0., 0., 0., -1.5, -3.5, -5.]),
        ("Loudness", [6., 3.5, 0., -1.5, -1., 2., 5.]),
        ("Spoken Word", [-5., -2.5, 1.5, 4., 3.5, 1.5, -2.]),
        ("Electronic", [5., 3., -1., 0., 1., 3., 4.]),
        ("Rock", [4., 2.5, -1., -1.5, 1., 3., 3.5]),
        ("Hip-Hop", [6., 4., 0.5, -1., 0.5, 2., 2.5]),
        ("Jazz", [3., 1.5, 0., 1., 1.5, 2., 2.5]),
        ("Classical", [3., 2., 0., 0., 1., 2.5, 3.]),
        ("Small Speakers", [5., 4., 2., 0.5, 0., -1., -2.]),
        ("Late Night", [3., 1., 0., 1.5, 1., -1., -3.]),
    ]
}

pub fn lyrics_order_default() -> Vec<String> {
    [
        "lrc_red",
        "bini_lyrics",
        "betterlyrics",
        "betterlyrics_portato",
        "lyrics_plus",
        "unison",
        "youtube_captions",
        "youtube_music",
        "kugou",
        "lrclib",
        "genius",
    ]
    .map(str::to_owned)
    .to_vec()
}
fn lyrics_sources_default() -> Vec<String> {
    lyrics_order_default()
}
fn lyrics_enabled_default() -> bool {
    true
}

/// Deletes the provider key store (`auth/lyrics-keys.json`) that only the PaxSenix providers
/// used. They were removed after Musixmatch's legal notice, as upstream did in v1.10.1, so the
/// key has no use left; nothing can read it back. Run with the instance lock held.
pub fn remove_retired_lyric_keys(data_dir: &Path) {
    let auth = data_dir.join("auth");
    for name in ["lyrics-keys.json", "lyrics-keys.tmp"] {
        let _ = std::fs::remove_file(auth.join(name));
    }
}

impl Default for Library {
    fn default() -> Self {
        Self {
            liked: vec![],
            local: vec![],
            history: vec![],
            playlists: vec![],
            queue: vec![],
            volume: 70.0,
            speed: 1.0,
            autoplay: true,
            lyrics_enabled: true,
            lyrics_order: lyrics_order_default(),
            lyrics_sources: lyrics_sources_default(),
            lyrics_sources_seen: lyrics_order_default(),
            audio: AudioSettings::default(),
            discord_enabled: false,
            discord: crate::discord::Card::default(),
            crossfade_seconds: 0,
            close_to_tray: false,
            translation_language: String::new(),
            download_format: download_format_default(),
            theme: Theme::default(),
            skip_non_music: false,
            youtube_premium_audio: false,
            prefer_music_only: false,
            record_stats: true,
            recent_searches: vec![],
            download_dir: directories::UserDirs::new()
                .and_then(|d| d.audio_dir().map(Path::to_path_buf))
                .unwrap_or_else(|| PathBuf::from("."))
                .join("YTDugem"),
        }
    }
}

pub fn data_path() -> PathBuf {
    if let Some(path) = std::env::var_os("BITCHORD_DATA_DIR") {
        return PathBuf::from(path).join("library.json");
    }
    directories::ProjectDirs::from("", "", "YTDugem")
        .expect("Home directory unavailable")
        .data_dir()
        .join("library.json")
}

/// `library.json` in the data folder used before the rename (`%APPDATA%\BitChord\BitChord\data`),
/// when it still holds a library, sign-in or stats that [`migrate_data`] has not yet copied.
pub fn legacy_data_path() -> Option<PathBuf> {
    if std::env::var_os("BITCHORD_DATA_DIR").is_some() {
        return None;
    }
    let path = directories::ProjectDirs::from("in", "BitChord", "BitChord")?
        .data_dir()
        .join("library.json");
    let new = data_path();
    (path.parent()?.is_dir() && !new.parent()?.exists()).then_some(path)
}

/// Copy the data folder `from` to `to` once, the first time `to` is missing. The copy is
/// staged beside `to` and renamed into place, so an interrupted copy is redone, never half-used.
/// `from` is left untouched: an older version still finds its library there. The caller holds
/// `from`'s lock so nothing writes to it during the copy.
pub fn migrate_data(from: &Path, to: &Path) -> Result<bool> {
    if to.exists() || !from.is_dir() {
        return Ok(false);
    }
    let staging = to.with_extension("migrating");
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    copy_dir(from, &staging).context("Cannot copy the BitChord data folder")?;
    std::fs::rename(&staging, to).context("Cannot move the copied data folder into place")?;
    Ok(true)
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        // Plaintext sign-in leftovers are never copied, even one created after the sweep.
        if name == "library.lock" || crate::auth::is_sign_in_leftover(&name.to_string_lossy()) {
            continue;
        }
        let target = to.join(&name);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), target)?;
        } else {
            // A symlink or junction: copy a linked file through its link, never skip silently.
            // Linked folders are refused, since following them could loop.
            let path = entry.path();
            let linked = std::fs::metadata(&path)
                .with_context(|| format!("{} is a broken link", path.display()))?;
            if linked.is_dir() {
                anyhow::bail!("{} is a linked folder; copy it by hand", path.display());
            }
            std::fs::copy(&path, target)?;
        }
    }
    Ok(())
}

/// Writes serialized library bytes the way `Library::save` always has: a synced temp file, the
/// previous file kept as `.bak`, then an atomic rename. Safe to call from a worker thread.
pub fn save_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("json.tmp");
    let mut file = std::fs::File::create(&temp)?;
    use std::io::Write;
    file.write_all(bytes)?;
    file.sync_all()?;
    // Keep a last-known-good copy; rename replaces files atomically on Windows too.
    if path.exists() {
        std::fs::copy(path, path.with_extension("json.bak"))?;
    }
    std::fs::rename(temp, path).context("Cannot commit library")
}

pub fn lock(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    file.try_lock()
        .context("YTDugem is already running, or its library cannot be locked")?;
    Ok(file)
}

impl Library {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let bytes = std::fs::read(path).context("Cannot read library")?;
        let mut value: Self =
            serde_json::from_slice(&bytes).context("Invalid library; original file preserved")?;
        // Forget sources this build no longer offers, then enable sources it offers for the
        // first time once, like the desktop settings store.
        let offered = lyrics_order_default();
        for ids in [
            &mut value.lyrics_order,
            &mut value.lyrics_sources,
            &mut value.lyrics_sources_seen,
        ] {
            ids.retain(|id| offered.contains(id));
        }
        for id in offered {
            if !value.lyrics_sources_seen.contains(&id) {
                if !value.lyrics_sources.contains(&id) {
                    value.lyrics_sources.push(id.clone());
                }
                value.lyrics_sources_seen.push(id);
            }
        }
        value.volume = if value.volume.is_finite() {
            value.volume.clamp(0.0, 100.0)
        } else {
            70.0
        };
        value.speed = if value.speed.is_finite() {
            value.speed.clamp(0.5, 2.0)
        } else {
            1.0
        };
        value.audio.sanitize();
        // Hand-edited or older files: trimmed, deduplicated and bounded like new entries.
        let searches = std::mem::take(&mut value.recent_searches);
        for query in searches.iter().rev().filter(|q| q.len() <= 500) {
            remember_search(&mut value.recent_searches, query);
        }
        assign_playlist_ids(&mut value.playlists);
        Ok(value)
    }

    /// The app writes through `save_bytes` off the GUI thread; tests save directly.
    #[cfg(test)]
    pub fn save(&self, path: &Path) -> Result<()> {
        save_bytes(path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn remember(&mut self, track: &Track) {
        self.history.retain(|t| t.key() != track.key());
        self.history.insert(0, track.clone());
        self.history.truncate(100);
    }

    /// Create a playlist, optionally seeded with one track, and return its index.
    pub fn create_playlist(&mut self, name: &str, seed: Option<Track>) -> Result<usize> {
        let name = clean_playlist_name(name)?;
        let id = new_playlist_id(&self.playlists);
        self.playlists.push(Playlist {
            id,
            name,
            tracks: seed.into_iter().collect(),
            youtube_id: None,
        });
        Ok(self.playlists.len() - 1)
    }

    pub fn rename_playlist(&mut self, index: usize, name: &str) -> Result<()> {
        let name = clean_playlist_name(name)?;
        let playlist = self
            .playlists
            .get_mut(index)
            .context("Playlist not found")?;
        playlist.name = name;
        Ok(())
    }

    pub fn delete_playlist(&mut self, index: usize) -> Option<Playlist> {
        (index < self.playlists.len()).then(|| self.playlists.remove(index))
    }

    /// Returns false for an invalid index or when a track with the same key is already present.
    pub fn add_to_playlist(&mut self, index: usize, track: Track) -> bool {
        let Some(playlist) = self.playlists.get_mut(index) else {
            return false;
        };
        if playlist.tracks.iter().any(|t| t.key() == track.key()) {
            return false;
        }
        playlist.tracks.push(track);
        true
    }

    pub fn remove_from_playlist(&mut self, index: usize, key: &str) -> bool {
        let Some(playlist) = self.playlists.get_mut(index) else {
            return false;
        };
        match playlist.tracks.iter().position(|t| t.key() == key) {
            Some(position) => {
                playlist.tracks.remove(position);
                true
            }
            None => false,
        }
    }

    /// Moves the track at `from` so it ends up at `to`; false if either position is out of range.
    pub fn move_in_playlist(&mut self, index: usize, from: usize, to: usize) -> bool {
        let Some(playlist) = self.playlists.get_mut(index) else {
            return false;
        };
        let len = playlist.tracks.len();
        if from >= len || to >= len {
            return false;
        }
        let track = playlist.tracks.remove(from);
        playlist.tracks.insert(to, track);
        true
    }

    pub fn playlist_index_by_id(&self, local_id: &str) -> Option<usize> {
        self.playlists.iter().position(|p| p.id == local_id)
    }

    pub fn playlist_index_by_youtube_id(&self, youtube_id: &str) -> Option<usize> {
        let clean = normalize_youtube_playlist_id(youtube_id)?;
        self.playlists
            .iter()
            .position(|p| p.youtube_id.as_deref() == Some(clean.as_str()))
    }

    pub fn set_playlist_youtube_id(&mut self, local_id: &str, youtube_id: Option<&str>) -> bool {
        let Some(playlist) = self.playlists.iter_mut().find(|p| p.id == local_id) else {
            return false;
        };
        let normalized = youtube_id.and_then(normalize_youtube_playlist_id);
        if playlist.youtube_id == normalized {
            return false;
        }
        playlist.youtube_id = normalized;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_data_copies_once_without_the_lock() {
        let root = std::env::temp_dir().join(format!("ytdugem-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root.join("BitChord").join("data");
        let to = root.join("YTDugem").join("data");
        std::fs::create_dir_all(from.join("auth")).unwrap();
        std::fs::write(from.join("library.json"), b"{}").unwrap();
        std::fs::write(from.join("library.lock"), b"").unwrap();
        std::fs::write(from.join("auth").join("session.json"), b"sealed").unwrap();
        // A copy interrupted before its rename is redone from scratch.
        std::fs::create_dir_all(to.with_extension("migrating").join("stale")).unwrap();

        assert!(migrate_data(&from, &to).unwrap());
        assert_eq!(std::fs::read(to.join("library.json")).unwrap(), b"{}");
        assert_eq!(
            std::fs::read(to.join("auth").join("session.json")).unwrap(),
            b"sealed"
        );
        assert!(!to.join("library.lock").exists() && !to.join("stale").exists());
        assert!(!to.with_extension("migrating").exists() && from.join("library.json").exists());

        // Once the new folder exists, it is never overwritten from the old one.
        std::fs::write(from.join("library.json"), b"old").unwrap();
        assert!(!migrate_data(&from, &to).unwrap());
        assert_eq!(std::fs::read(to.join("library.json")).unwrap(), b"{}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn migrate_data_skips_sign_in_leftovers() {
        let root =
            std::env::temp_dir().join(format!("ytdugem-migrate-left-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root.join("BitChord").join("data");
        let to = root.join("YTDugem").join("data");
        let auth = from.join("auth");
        std::fs::create_dir_all(auth.join("signin-abc").join("Default")).unwrap();
        std::fs::write(auth.join("session.json"), b"sealed").unwrap();
        std::fs::write(auth.join("cookies-1.txt"), b"plaintext").unwrap();
        std::fs::write(auth.join("signin-abc").join("Default").join("x"), b"").unwrap();

        assert!(migrate_data(&from, &to).unwrap());
        let mut copied: Vec<_> = std::fs::read_dir(to.join("auth"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        copied.sort();
        assert_eq!(copied, ["session.json"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn migrate_data_copies_linked_files() {
        let root =
            std::env::temp_dir().join(format!("ytdugem-migrate-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root.join("BitChord").join("data");
        let to = root.join("YTDugem").join("data");
        std::fs::create_dir_all(&from).unwrap();
        let elsewhere = root.join("library-elsewhere.json");
        std::fs::write(&elsewhere, b"{\"linked\":true}").unwrap();
        std::os::unix::fs::symlink(&elsewhere, from.join("library.json")).unwrap();

        assert!(migrate_data(&from, &to).unwrap());
        assert_eq!(
            std::fs::read(to.join("library.json")).unwrap(),
            b"{\"linked\":true}"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn migrate_data_reports_a_dangling_link() {
        let root =
            std::env::temp_dir().join(format!("ytdugem-migrate-dangling-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root.join("BitChord").join("data");
        let to = root.join("YTDugem").join("data");
        std::fs::create_dir_all(&from).unwrap();
        std::os::unix::fs::symlink(root.join("missing.json"), from.join("library.json")).unwrap();

        assert!(migrate_data(&from, &to).is_err());
        assert!(!to.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn libraries_saved_with_the_old_player_bar_setting_still_load() {
        for value in [r#""top_bar""#, r#""floating""#, "42"] {
            let lib: Library =
                serde_json::from_str(&format!(r#"{{"volume":55.0,"player_bar":{value}}}"#))
                    .unwrap();
            assert_eq!(lib.volume, 55.0);
            assert!(!serde_json::to_string(&lib).unwrap().contains("player_bar"));
        }
    }

    #[test]
    fn recent_searches_are_trimmed_deduplicated_and_bounded() {
        let mut list = vec![];
        remember_search(&mut list, "  ");
        assert!(list.is_empty());
        remember_search(&mut list, " Dewa 19 ");
        remember_search(&mut list, "noah");
        remember_search(&mut list, "dewa 19");
        assert_eq!(
            list,
            ["dewa 19", "noah"],
            "case-insensitive, most recent first"
        );
        for i in 0..30 {
            remember_search(&mut list, &format!("q{i}"));
        }
        assert_eq!(list.len(), MAX_RECENT_SEARCHES);
        assert_eq!(list[0], "q29");
        forget_search(&mut list, "Q29");
        assert_eq!(list[0], "q28");
        assert_eq!(list.len(), MAX_RECENT_SEARCHES - 1);

        let old: Library = serde_json::from_str(r#"{"volume":70.0}"#).unwrap();
        assert!(old.record_stats && old.recent_searches.is_empty());
        let path = std::env::temp_dir().join(format!(
            "ytdugem-recent-searches-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{"record_stats":false,"recent_searches":[" a ","A","","b"]}"#,
        )
        .unwrap();
        let loaded = Library::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(!loaded.record_stats);
        assert_eq!(loaded.recent_searches, ["a", "b"]);
    }

    #[test]
    fn theme_defaults_roundtrips_and_tolerates_unknown_values() {
        assert_eq!(Library::default().theme, Theme::Classic);
        let old: Library = serde_json::from_str(r#"{"volume":70.0}"#).unwrap();
        assert_eq!(old.theme, Theme::Classic);
        let mut library = Library::default();
        library.theme = Theme::LiquidGlass;
        let json = serde_json::to_string(&library).unwrap();
        assert!(json.contains(r#""theme":"liquid_glass""#));
        let read: Library = serde_json::from_str(&json).unwrap();
        assert_eq!(read.theme, Theme::LiquidGlass);
        for bad in [r#""neon""#, "7", "null", "[]"] {
            let lib: Library =
                serde_json::from_str(&format!(r#"{{"volume":55.0,"theme":{bad}}}"#)).unwrap();
            assert_eq!(lib.theme, Theme::Classic);
            assert_eq!(lib.volume, 55.0);
        }
    }

    #[test]
    fn library_roundtrip_and_corruption_is_not_silently_discarded() {
        let dir = std::env::temp_dir().join(format!("bitchord-store-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.json");
        let guard = lock(&path).unwrap();
        assert!(
            lock(&path).is_err(),
            "two app instances must not overwrite each other's library"
        );
        let t = Track {
            id: "abc".into(),
            title: "A song".into(),
            ..Default::default()
        };
        let mut library = Library::default();
        library.liked.push(t.clone());
        library.remember(&t);
        library.remember(&t);
        library.save(&path).unwrap();
        let read = Library::load(&path).unwrap();
        assert_eq!(read.liked, vec![t]);
        assert_eq!(read.history.len(), 1);
        library.save(&path).unwrap();
        assert!(path.with_extension("json.bak").exists());
        std::fs::write(&path, "broken").unwrap();
        assert!(Library::load(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken");
        drop(guard);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn backup_holds_the_previous_save() {
        let dir =
            std::env::temp_dir().join(format!("ytdugem-store-backup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.json");
        let first = Library {
            volume: 10.0,
            ..Default::default()
        };
        first.save(&path).unwrap();
        let a = std::fs::read(&path).unwrap();
        let second = Library {
            volume: 20.0,
            ..Default::default()
        };
        second.save(&path).unwrap();
        let b = std::fs::read(&path).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(path.with_extension("json.bak")).unwrap(), a);
        assert_eq!(Library::load(&path).unwrap().volume, 20.0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lyrics_preferences_roundtrip_and_old_libraries_get_defaults() {
        let old: Library = serde_json::from_str(r#"{"volume":70.0}"#).unwrap();
        assert!(old.lyrics_enabled);
        assert_eq!(old.lyrics_order, lyrics_order_default());
        assert!(!old.discord_enabled);
        assert_eq!(old.discord.buttons, [true, true]);
        // Keys written before the card was customizable still load; an unknown activity
        // falls back instead of failing the library.
        let earlier: Library = serde_json::from_str(
            r#"{"discord_activity_name":"Old","discord_buttons":[false,true],"discord_activity_type":"dancing"}"#,
        )
        .unwrap();
        assert_eq!(earlier.discord.name, "Old");
        assert_eq!(earlier.discord.buttons, [false, true]);
        assert_eq!(
            earlier.discord.activity,
            crate::discord::Activity::Listening
        );
        let dir =
            std::env::temp_dir().join(format!("bitchord-lyrics-migration-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.json");
        std::fs::write(
            &path,
            r#"{"lyrics_sources":["betterlyrics","youtube_music","lrclib","unison"]}"#,
        )
        .unwrap();
        let prior = Library::load(&path).unwrap();
        assert!(prior.lyrics_sources.contains(&"lrc_red".to_owned()));
        assert_eq!(prior.lyrics_sources_seen, lyrics_order_default());
        // Sources removed from this build are dropped from saved settings.
        std::fs::write(
            &path,
            r#"{"lyrics_order":["musixmatch","lrclib","paxsenix"],"lyrics_sources":["paxsenix_spotify","lrclib"],"lyrics_sources_seen":["paxsenix_musixmatch","lrclib"]}"#,
        )
        .unwrap();
        let retired = Library::load(&path).unwrap();
        let removed = [
            "musixmatch",
            "paxsenix",
            "paxsenix_spotify",
            "paxsenix_musixmatch",
        ];
        for ids in [
            &retired.lyrics_order,
            &retired.lyrics_sources,
            &retired.lyrics_sources_seen,
        ] {
            assert!(!ids.iter().any(|id| removed.contains(&id.as_str())));
        }
        assert_eq!(retired.lyrics_order, ["lrclib"]);
        std::fs::remove_dir_all(dir).unwrap();
        let mut configured = old;
        configured.lyrics_enabled = false;
        configured.lyrics_order.reverse();
        configured.lyrics_sources = vec!["lrclib".into()];
        configured.discord_enabled = true;
        configured.discord.name = "My music".into();
        configured.discord.buttons = [false, true];
        configured.discord.activity = crate::discord::Activity::Playing;
        configured.discord.lead_with_song = true;
        configured.discord.button_text[0] = "Hear {song_name}".into();
        let restored: Library =
            serde_json::from_slice(&serde_json::to_vec(&configured).unwrap()).unwrap();
        assert!(!restored.lyrics_enabled);
        assert_eq!(restored.lyrics_order, configured.lyrics_order);
        assert_eq!(restored.lyrics_sources, ["lrclib"]);
        assert!(restored.discord_enabled);
        assert_eq!(restored.discord.name, "My music");
        assert_eq!(restored.discord, configured.discord);
    }

    #[test]
    fn audio_settings_are_backward_compatible_sanitized_and_persistent() {
        let mut old: Library = serde_json::from_str(r#"{"volume":70.0}"#).unwrap();
        assert_eq!(old.audio.equalizer_bands, vec![0.0; 7]);
        assert!(!old.audio.loudness_normalization && !old.audio.skip_silence);
        old.audio.equalizer_enabled = true;
        old.audio.loudness_normalization = true;
        old.audio.skip_silence = true;
        old.audio.equalizer_bands = vec![14.0, f64::NAN, -20.0];
        old.audio.stereo_balance = f64::INFINITY;
        old.audio.output_device = "wasapi/{device}".into();
        old.audio.sanitize();
        assert_eq!(
            old.audio.equalizer_bands,
            [12.0, 0.0, -12.0, 0.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(old.audio.stereo_balance, 0.0);
        let restored: Library = serde_json::from_slice(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(restored.audio.equalizer_enabled);
        assert!(restored.audio.loudness_normalization && restored.audio.skip_silence);
        assert_eq!(restored.audio.output_device, "wasapi/{device}");
        assert_eq!(restored.audio.equalizer_bands, old.audio.equalizer_bands);
        assert_eq!(audio_presets().len(), 16);
        let path = std::env::temp_dir().join(format!(
            "bitchord-audio-sanitize-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{"audio":{"equalizer_bands":["NaN",99,-99],"stereo_balance":"Infinity"}}"#,
        )
        .unwrap();
        let malformed = Library::load(&path).unwrap();
        assert_eq!(
            malformed.audio.equalizer_bands,
            [0.0, 12.0, -12.0, 0.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(malformed.audio.stereo_balance, 0.0);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn tracks_without_artist_links_stay_backward_compatible() {
        let old: Library = serde_json::from_str(
            r#"{"liked":[{"id":"abc","title":"Song","artist":"A, B","album":"","duration":1.0,"thumbnail":"","source":"abc"}]}"#,
        )
        .unwrap();
        assert_eq!(old.liked[0].artist, "A, B");
        assert!(old.liked[0].artists.is_empty());
        let saved = serde_json::to_value(&old.liked[0]).unwrap();
        assert!(saved.get("artists").is_none());
        let linked = Track {
            artists: vec![crate::model::ArtistRef {
                name: "A".into(),
                browse_id: "UC1".into(),
            }],
            ..test_track("x")
        };
        let restored: Track =
            serde_json::from_value(serde_json::to_value(&linked).unwrap()).unwrap();
        assert_eq!(restored, linked);
    }

    fn test_track(id: &str) -> Track {
        Track {
            id: id.into(),
            title: format!("Track {id}"),
            ..Default::default()
        }
    }

    #[test]
    fn local_playlist_edits_validate_names_indexes_and_duplicates() {
        let mut library = Library::default();
        assert!(library.create_playlist("   ", None).is_err());
        assert!(library.create_playlist("", None).is_err());
        let first = library
            .create_playlist("  Mix  ", Some(test_track("a")))
            .unwrap();
        let second = library.create_playlist("Other", None).unwrap();
        assert_eq!((first, second), (0, 1));
        assert_eq!(library.playlists[0].name, "Mix");
        assert_eq!(library.playlists[0].tracks.len(), 1);
        assert_ne!(library.playlists[0].id, library.playlists[1].id);
        assert!(!library.playlists[0].id.is_empty());

        assert!(library.rename_playlist(0, "  Renamed ").is_ok());
        assert_eq!(library.playlists[0].name, "Renamed");
        assert!(library.rename_playlist(0, " \t ").is_err());
        assert_eq!(library.playlists[0].name, "Renamed");
        assert!(library.rename_playlist(9, "Nope").is_err());

        assert!(library.add_to_playlist(1, test_track("b")));
        assert!(library.add_to_playlist(1, test_track("c")));
        assert!(
            !library.add_to_playlist(1, test_track("b")),
            "dedupe by key"
        );
        assert!(!library.add_to_playlist(9, test_track("d")));
        assert_eq!(library.playlists[1].tracks.len(), 2);

        assert!(library.move_in_playlist(1, 0, 1));
        let keys: Vec<&str> = library.playlists[1]
            .tracks
            .iter()
            .map(|t| t.key())
            .collect();
        assert_eq!(keys, ["c", "b"]);
        assert!(!library.move_in_playlist(1, 0, 2), "target out of range");
        assert!(!library.move_in_playlist(1, 2, 0), "source out of range");
        assert!(!library.move_in_playlist(9, 0, 0));

        assert!(library.remove_from_playlist(1, "c"));
        assert!(!library.remove_from_playlist(1, "c"));
        assert!(!library.remove_from_playlist(9, "b"));
        assert_eq!(library.playlists[1].tracks, vec![test_track("b")]);

        assert!(library.delete_playlist(9).is_none());
        let removed = library.delete_playlist(0).unwrap();
        assert_eq!(removed.name, "Renamed");
        assert_eq!(library.playlists.len(), 1);
        assert_eq!(library.playlists[0].name, "Other");
    }

    #[test]
    fn old_playlists_without_ids_load_with_unique_ids() {
        let dir =
            std::env::temp_dir().join(format!("bitchord-playlist-ids-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.json");
        std::fs::write(
            &path,
            r#"{"playlists":[{"name":"Old","tracks":[]},{"name":"Older","tracks":[]},{"id":"keep","name":"Kept","tracks":[]},{"id":"keep","name":"Dup","tracks":[]}]}"#,
        )
        .unwrap();
        let loaded = Library::load(&path).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        let ids: Vec<&str> = loaded.playlists.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(loaded.playlists[0].name, "Old");
        assert_eq!(ids[2], "keep");
        assert!(ids.iter().all(|id| !id.is_empty()));
        let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "ids must be unique: {ids:?}");
    }

    #[test]
    fn retired_lyric_key_store_is_deleted() {
        let dir = std::env::temp_dir().join(format!("bitchord-keys-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("auth")).unwrap();
        std::fs::write(dir.join("auth/lyrics-keys.json"), b"sealed").unwrap();
        std::fs::write(dir.join("auth/session.json"), b"kept").unwrap();
        remove_retired_lyric_keys(&dir);
        assert!(!dir.join("auth/lyrics-keys.json").exists());
        assert!(dir.join("auth/session.json").exists());
        remove_retired_lyric_keys(&dir);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn premium_audio_and_music_only_default_to_false_and_roundtrip() {
        let legacy: Library = serde_json::from_str(r#"{"volume":70.0}"#).unwrap();
        assert!(!legacy.youtube_premium_audio);
        assert!(!legacy.prefer_music_only);

        let dir =
            std::env::temp_dir().join(format!("ytdugem-premium-music-only-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.json");
        std::fs::write(&path, r#"{"volume":55.0}"#).unwrap();
        let loaded = Library::load(&path).unwrap();
        assert!(!loaded.youtube_premium_audio);
        assert!(!loaded.prefer_music_only);
        std::fs::remove_dir_all(dir).unwrap();

        for (premium, music_only) in [(true, false), (false, true), (true, true)] {
            let configured = Library {
                youtube_premium_audio: premium,
                prefer_music_only: music_only,
                ..Default::default()
            };
            let restored: Library =
                serde_json::from_slice(&serde_json::to_vec(&configured).unwrap()).unwrap();
            assert_eq!(restored.youtube_premium_audio, premium);
            assert_eq!(restored.prefer_music_only, music_only);
        }
    }

    #[test]
    fn playlist_youtube_id_normalizes_and_roundtrips() {
        let mut lib = Library::default();
        let idx = lib.create_playlist("Roadtrip", None).unwrap();
        let local_id = lib.playlists[idx].id.clone();
        assert_eq!(lib.playlists[idx].youtube_id, None);

        assert!(lib.set_playlist_youtube_id(&local_id, Some("VLPL12345")));
        assert_eq!(lib.playlists[idx].youtube_id.as_deref(), Some("PL12345"));
        assert_eq!(lib.playlist_index_by_youtube_id("PL12345"), Some(idx));
        assert_eq!(lib.playlist_index_by_youtube_id("VLPL12345"), Some(idx));
        assert!(!lib.set_playlist_youtube_id(&local_id, Some("PL12345")));

        let raw = serde_json::to_string(&lib).unwrap();
        assert!(raw.contains("\"youtube_id\":\"PL12345\""));
        let restored: Library = serde_json::from_str(&raw).unwrap();
        assert_eq!(restored.playlists[0].youtube_id.as_deref(), Some("PL12345"));

        assert!(lib.set_playlist_youtube_id(&local_id, None));
        assert_eq!(lib.playlist_index_by_youtube_id("PL12345"), None);
    }
}
