use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
#[cfg(windows)]
use std::fs::OpenOptions;
#[cfg(unix)]
use std::path::PathBuf;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const EQ_HZ: [u32; 7] = [60, 150, 400, 1000, 2500, 6000, 14000];
const MAX_IPC_FRAME: usize = 1024 * 1024;

/// A directly playable YouTube stream and the HTTP headers yt-dlp says it needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    url: String,
    headers: Vec<(String, String)>,
}

/// Per-play resolution options derived from persisted settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamOptions {
    pub premium_audio: bool,
    pub prefer_music_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StreamKey {
    id: String,
    options: StreamOptions,
    auth_generation: u64,
}

/// How long a resolved stream is reused (Meiro's `urlTTL`). YouTube's media URLs stay valid for
/// hours; half an hour keeps replays, Previous and re-picks instant without leaning on that.
const STREAM_TTL: Duration = Duration::from_secs(30 * 60);

/// How long a track whose fast-path `VISIONOS` stream failed (e.g. HTTP 403) bypasses `VISIONOS`
/// and resolves through `yt-dlp`'s default client (with Deno) instead.
const FAST_PATH_COOLDOWN: Duration = Duration::from_secs(10 * 60);

/// Resolved streams by `(video ID, options, auth generation)`, so playing a track again needs no
/// request at all while isolating Premium / music-only / account routes.
static STREAMS: std::sync::Mutex<Vec<(StreamKey, Stream, Instant)>> =
    std::sync::Mutex::new(Vec::new());

/// Video IDs whose fast-path `VISIONOS` URL failed to open in mpv recently.
static FAST_PATH_FAILED: std::sync::Mutex<Vec<(String, Instant)>> =
    std::sync::Mutex::new(Vec::new());

static WARM_LAST: std::sync::Mutex<Option<(String, StreamOptions, u64, Instant)>> =
    std::sync::Mutex::new(None);

fn stream_key(id: &str, options: StreamOptions) -> StreamKey {
    StreamKey {
        id: id.to_owned(),
        options,
        auth_generation: crate::auth::generation(),
    }
}

fn cache_stream(id: &str, options: StreamOptions, stream: &Stream) {
    if let Ok(mut cache) = STREAMS.lock() {
        let key = stream_key(id, options);
        cache.retain(|(k, _, at)| *k != key && at.elapsed() < STREAM_TTL);
        cache.push((key, stream.clone(), Instant::now()));
    }
}

/// The fast-path stream for a YouTube source; `None` for anything else or when it cannot be
/// resolved (playback then falls back to mpv's signed-in yt-dlp hook). Blocks; call off the GUI.
///
/// When `options.prefer_music_only` is true, resolves any official audio-only counterpart first
/// while caching under the requested video ID. When `options.premium_audio` is true and signed in,
/// tries authenticated `WEB_REMIX` `player` for high-bitrate (~256 kbps) audio, then signed-in
/// `yt-dlp`, falling back cleanly to the fast anonymous path if unavailable.
pub fn resolve_stream(source: &str, options: StreamOptions) -> Option<Stream> {
    let id = video_id(source)?;
    if let Some(stream) = cached_stream(&id, options) {
        return Some(stream);
    }
    let target_id = if options.prefer_music_only {
        crate::services::resolve_music_only_id(&id)
            .ok()
            .flatten()
            .unwrap_or_else(|| id.clone())
    } else {
        id.clone()
    };
    let target_source = if target_id == id {
        source.to_owned()
    } else {
        format!("https://music.youtube.com/watch?v={target_id}")
    };
    let skip_fast_path = fast_path_blocked(&id) || fast_path_blocked(&target_id);
    let stream = resolve_stream_for_target(
        &target_id,
        &target_source,
        options.premium_audio,
        skip_fast_path,
    )?;
    cache_stream(&id, options, &stream);
    Some(stream)
}

fn resolve_stream_for_target(
    target_id: &str,
    target_source: &str,
    premium_audio: bool,
    skip_fast_path: bool,
) -> Option<Stream> {
    if premium_audio {
        if let Some(session) = crate::auth::snapshot() {
            if !skip_fast_path {
                if let Ok((url, _)) = crate::services::audio_stream_premium(target_id, &session) {
                    return Some(Stream {
                        url,
                        headers: vec![
                            (
                                "User-Agent".into(),
                                crate::services::WEB_REMIX_USER_AGENT.into(),
                            ),
                            ("Origin".into(), "https://music.youtube.com".into()),
                            ("Referer".into(), "https://music.youtube.com/".into()),
                        ],
                    });
                }
            }
            if let Some(stream) = resolve_youtube_authenticated(target_source) {
                return Some(stream);
            }
        }
    }
    if skip_fast_path {
        return resolve_youtube_default(target_source);
    }
    match crate::services::audio_stream(target_id) {
        Ok((url, _)) => Some(Stream {
            url,
            headers: vec![(
                "User-Agent".into(),
                crate::services::BROWSER_USER_AGENT.into(),
            )],
        }),
        Err(_) => resolve_youtube(target_source).or_else(|| resolve_youtube_default(target_source)),
    }
}

/// Resolve `source` in the background, so choosing it soon after plays from the cache. One at a
/// time, and a source is tried at most once a minute: a pointer sweeping down a list, or a track
/// YouTube will not serve, must not turn into a stream of requests.
pub fn warm_stream(source: &str, options: StreamOptions) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    let Some(id) = video_id(source) else { return };
    if cached_stream(&id, options).is_some() {
        return;
    }
    let auth_gen = crate::auth::generation();
    {
        let Ok(mut last) = WARM_LAST.lock() else {
            return;
        };
        if last.as_ref().is_some_and(|(key, opts, gen, at)| {
            *key == id
                && *opts == options
                && *gen == auth_gen
                && at.elapsed() < Duration::from_secs(60)
        }) {
            return;
        }
        if BUSY.swap(true, Ordering::AcqRel) {
            return;
        }
        *last = Some((id, options, auth_gen, Instant::now()));
    }
    let source = source.to_owned();
    thread::spawn(move || {
        let _ = resolve_stream(&source, options);
        BUSY.store(false, Ordering::Release);
    });
}

/// Drop a cached stream that turned out not to play, and mark its video ID so the retry bypasses
/// the `VISIONOS` fast path (which YouTube occasionally rejects with HTTP 403) and falls back to
/// `yt-dlp`'s default client.
pub fn forget_stream(source: &str) {
    let Some(id) = video_id(source) else { return };
    if let Ok(mut cache) = STREAMS.lock() {
        cache.retain(|(key, _, _)| key.id != id);
    }
    if let Ok(mut failed) = FAST_PATH_FAILED.lock() {
        failed.retain(|(failed_id, at)| *failed_id != id && at.elapsed() < FAST_PATH_COOLDOWN);
        failed.push((id, Instant::now()));
    }
}

fn fast_path_blocked(id: &str) -> bool {
    let Ok(failed) = FAST_PATH_FAILED.lock() else {
        return false;
    };
    failed
        .iter()
        .any(|(failed_id, at)| failed_id == id && at.elapsed() < FAST_PATH_COOLDOWN)
}

/// Drops all cached streams and hover-warm cooldowns (e.g. when playback options or the active
/// account change).
pub fn clear_streams() {
    if let Ok(mut cache) = STREAMS.lock() {
        cache.clear();
    }
    if let Ok(mut failed) = FAST_PATH_FAILED.lock() {
        failed.clear();
    }
    if let Ok(mut last) = WARM_LAST.lock() {
        *last = None;
    }
}

fn cached_stream(id: &str, options: StreamOptions) -> Option<Stream> {
    let want = stream_key(id, options);
    let cache = STREAMS.lock().ok()?;
    cache
        .iter()
        .find(|(key, _, at)| *key == want && at.elapsed() < STREAM_TTL)
        .map(|(_, stream, _)| stream.clone())
}

/// The video ID of a YouTube Music or YouTube watch URL.
fn video_id(source: &str) -> Option<String> {
    let rest = source
        .strip_prefix("https://music.youtube.com/watch?")
        .or_else(|| source.strip_prefix("https://www.youtube.com/watch?"))?;
    rest.split('&')
        .find_map(|pair| pair.strip_prefix("v="))
        .filter(|id| id.len() == 11)
        .map(str::to_owned)
}

/// Fallback: yt-dlp's cookie-less `visionos` extraction. Letting mpv's yt-dlp hook extract with
/// the account cookies takes ~11 s to first audio: yt-dlp drops its quickest client (`visionos`
/// accepts no cookies), the remaining clients are slower, often only offer a 360p video
/// (format 18), and YouTube then refuses the stream until `available_at`. Anything this cannot
/// play (age-restricted, members-only, private) returns `None`, and the caller falls back to the
/// signed-in hook.
fn resolve_youtube(source: &str) -> Option<Stream> {
    resolve_youtube_with_cookies(source, None, true)
}

/// Cookie-less yt-dlp extraction using yt-dlp's default client (with Deno), used when the
/// `VISIONOS` fast path returns a URL that YouTube refuses with HTTP 403.
fn resolve_youtube_default(source: &str) -> Option<Stream> {
    resolve_youtube_with_cookies(source, None, false)
}

/// Signed-in yt-dlp extraction without the `visionos` client override so YouTube serves
/// Premium high-bitrate formats (itag 774 / 141) when the signed-in account holds Premium.
fn resolve_youtube_authenticated(source: &str) -> Option<Stream> {
    let cookies = crate::auth::cookie_file().ok()??;
    resolve_youtube_with_cookies(source, Some(cookies.path()), false)
}

fn resolve_youtube_with_cookies(
    source: &str,
    cookie_path: Option<&std::path::Path>,
    use_visionos: bool,
) -> Option<Stream> {
    let ytdlp = std::env::var_os("BITCHORD_YTDLP").unwrap_or_else(|| "yt-dlp".into());
    let mut cmd = Command::new(ytdlp);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args([
        "-J",
        "--no-playlist",
        "--no-warnings",
        "-f",
        "bestaudio/best",
    ]);
    if let Some(cookies) = cookie_path {
        cmd.arg("--cookies").arg(cookies);
    } else if use_visionos {
        cmd.args(["--extractor-args", "youtube:player_client=visionos"]);
    }
    let mut child = cmd
        .args(["--", source])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut body = Vec::new();
        stdout
            .by_ref()
            .take(16 * 1024 * 1024)
            .read_to_end(&mut body)
            .map(|_| body)
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            _ => return None,
        }
    }
    let info: Value = serde_json::from_slice(&reader.join().ok()?.ok()?).ok()?;
    let (stream, available_at) = parse_stream(&info)?;
    // YouTube answers 403 until `available_at`; this client rarely needs it, but honour it.
    if let Some(at) = available_at {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        if at > now {
            thread::sleep(Duration::from_secs((at - now).min(10)));
        }
    }
    Some(stream)
}

fn parse_stream(info: &Value) -> Option<(Stream, Option<u64>)> {
    let url = info["url"].as_str().filter(|u| u.starts_with("https://"))?;
    let headers = info["http_headers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| {
            let value = value.as_str()?;
            // One header per mpv list item; a newline would smuggle in another header.
            (!name.contains(['\r', '\n', ':']) && !value.contains(['\r', '\n']))
                .then(|| (name.clone(), value.to_owned()))
        })
        .collect();
    Some((
        Stream {
            url: url.to_owned(),
            headers,
        },
        info["available_at"].as_u64(),
    ))
}

/// Skip silence: drop leading silence (below -60 dB) and shorten any silent stretch longer than
/// 2 s, including trailing silence, to about 2.5 s (`stop_duration` + `stop_silence`, measured
/// with the bundled mpv). Musical pauses are shorter or louder, so they are left alone.
const SKIP_SILENCE_FILTER: &str = "silenceremove=start_periods=1:start_threshold=-60dB:\
stop_periods=-1:stop_duration=2:stop_threshold=-60dB:stop_silence=0.5";

/// Loudness normalization in one streaming pass. `loudnorm` needs two passes for its linear
/// mode (and resamples to 192 kHz), so this uses `dynaudnorm` with a long window instead:
/// 500 ms frames smoothed over 31 frames (~15 s) act as a slow gain rider that evens out
/// tracks without pumping inside them. Peaks stay below 0.9 and gain is capped at 10x.
const NORMALIZE_FILTER: &str = "dynaudnorm=f=500:g=31:p=0.9:m=10";

pub fn audio_filter(settings: &crate::store::AudioSettings) -> Option<String> {
    let mut settings = settings.clone();
    settings.sanitize();
    let mut filters = Vec::new();
    // Before normalization, so silence is judged at the original level.
    if settings.skip_silence {
        filters.push(SKIP_SILENCE_FILTER.to_owned());
    }
    if settings.equalizer_enabled {
        for (hz, gain) in EQ_HZ.into_iter().zip(settings.equalizer_bands) {
            if gain == 0.0 {
                continue;
            }
            // Match upstream: 60/14k shelves, five intermediate bell filters.
            let filter = match hz {
                60 => format!("bass=f={hz}:g={gain}:w=1"),
                14000 => format!("treble=f={hz}:g={gain}:w=1"),
                _ => format!("equalizer=f={hz}:t=q:w=1:g={gain}"),
            };
            filters.push(filter);
        }
    }
    if settings.loudness_normalization {
        filters.push(NORMALIZE_FILTER.to_owned());
    }
    if settings.stereo_balance != 0.0 {
        filters.push(format!(
            "stereotools=balance_out={}",
            settings.stereo_balance
        ));
    }
    (!filters.is_empty()).then(|| format!("lavfi=[{}]", filters.join(",")))
}

/// Return only devices mpv itself advertises; no guessed Windows endpoint labels.
pub fn audio_devices() -> Result<Vec<(String, String)>> {
    let executable = std::env::var_os("BITCHORD_MPV").unwrap_or_else(|| "mpv".into());
    let mut command = Command::new(executable);
    command.args(["--no-config", "--audio-device=help"]);
    let output = crate::services::run(&mut command, Duration::from_secs(10))
        .context("Enumerating audio devices with mpv")?;
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    let devices: Vec<_> = text.lines().filter_map(parse_device_line).collect();
    if !output.status.success() && devices.is_empty() {
        bail!("mpv did not provide audio devices: {}", text.trim());
    }
    Ok(devices)
}

/// Parse one `--audio-device=help` line, `  'id' (Label)`, into (id, label). Only the one
/// wrapping pair of parentheses is removed, so labels such as `Speakers (Realtek(R) Audio)`
/// keep their own closing parentheses.
fn parse_device_line(line: &str) -> Option<(String, String)> {
    let start = line.find('\'')? + 1;
    let end = line[start..].find('\'')? + start;
    let id = line[start..end].trim();
    if id.is_empty() || id == "auto" {
        return None;
    }
    let rest = line[end + 1..].trim();
    let label = rest
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(rest)
        .trim();
    let label = if label.is_empty() { id } else { label };
    Some((id.to_owned(), label.to_owned()))
}

/// How long a device list is trusted before mpv is asked again. Devices change rarely; a
/// device unplugged within this window is caught on the next load after it.
const DEVICE_LIST_TTL: Duration = Duration::from_secs(60);

/// The device list mpv last gave, as (id, label) pairs, and when.
type DeviceList = (Instant, Vec<(String, String)>);

static DEVICE_LIST: std::sync::Mutex<Option<DeviceList>> = std::sync::Mutex::new(None);

/// Whether `device` is one mpv currently offers; `None` when mpv cannot list devices.
/// A recent list that contains it is trusted; one that does not is checked again, so a
/// device plugged back in is used at once.
fn device_present(device: &str) -> Option<bool> {
    let cached = DEVICE_LIST.lock().ok().and_then(|c| {
        c.as_ref()
            .filter(|(at, _)| at.elapsed() < DEVICE_LIST_TTL)
            .map(|(_, list)| list.iter().any(|(id, _)| id == device))
    });
    if cached == Some(true) {
        return Some(true);
    }
    let list = audio_devices().ok()?;
    let present = list.iter().any(|(id, _)| id == device);
    if let Ok(mut c) = DEVICE_LIST.lock() {
        *c = Some((Instant::now(), list));
    }
    Some(present)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioTelemetry {
    pub codec: String,
    pub container: String,
    pub bitrate_kbps: Option<u32>,
    pub source_sample_rate: u32,
    pub source_format: String,
    pub source_channels: String,
    pub out_sample_rate: u32,
    pub out_format: String,
    pub out_channels: String,
    pub backend: String,
}

impl AudioTelemetry {
    /// Human-readable bit depth for an mpv sample format string (`s16`, `s24`, `floatp`, ...).
    pub fn bit_depth_label(fmt: &str) -> Option<&'static str> {
        match fmt.trim().to_ascii_lowercase().as_str() {
            "u8" | "u8p" => Some("8-bit"),
            "s16" | "s16p" => Some("16-bit"),
            "s24" | "s24p" => Some("24-bit"),
            "s32" | "s32p" => Some("32-bit"),
            "float" | "floatp" => Some("32-bit float"),
            "double" | "doublep" | "dbl" | "dblp" => Some("64-bit float"),
            _ => None,
        }
    }

    /// Concise source quality badge (e.g. `"FLAC 24-bit"`, `"OPUS 160k"`), or `None` before a codec
    /// is reported.
    pub fn quality_badge(&self) -> Option<String> {
        let raw = self.codec.trim().to_ascii_lowercase();
        if raw.is_empty() {
            return None;
        }
        let (label, lossless): (std::borrow::Cow<'static, str>, bool) = match raw.as_str() {
            "flac" => ("FLAC".into(), true),
            "alac" => ("ALAC".into(), true),
            "opus" => ("OPUS".into(), false),
            "aac" => ("AAC".into(), false),
            "mp3" | "mp3float" => ("MP3".into(), false),
            "vorbis" => ("VORBIS".into(), false),
            "wavpack" => ("WV".into(), true),
            "ape" => ("APE".into(), true),
            "tta" => ("TTA".into(), true),
            "eac3" | "ec3" => ("E-AC-3".into(), false),
            "ac3" => ("AC-3".into(), false),
            "dts" | "dca" => ("DTS".into(), false),
            s if s.starts_with("pcm_") => ("PCM".into(), true),
            s if s.starts_with("dsd_") => ("DSD".into(), true),
            _ => (raw.to_ascii_uppercase().into(), false),
        };
        if lossless {
            if let Some(depth) = Self::bit_depth_label(&self.source_format) {
                return Some(format!("{label} {depth}"));
            }
            return Some(label.into_owned());
        }
        match self.bitrate_kbps.filter(|&kbps| kbps > 0) {
            Some(kbps) => Some(format!("{label} {kbps}k")),
            None => Some(label.into_owned()),
        }
    }

    /// Formats a sample rate in Hz as a concise kHz string (e.g. `48000` -> `"48 kHz"`, `44100` -> `"44.1 kHz"`).
    pub fn format_sample_rate(hz: u32) -> String {
        if hz == 0 {
            return String::new();
        }
        if hz.is_multiple_of(1000) {
            format!("{} kHz", hz / 1000)
        } else if hz.is_multiple_of(100) {
            format!("{:.1} kHz", f64::from(hz) / 1000.0)
        } else {
            format!("{:.2} kHz", f64::from(hz) / 1000.0)
        }
    }

    pub fn source_format_summary(&self) -> Option<String> {
        format_audio_params(
            self.source_sample_rate,
            &self.source_format,
            &self.source_channels,
        )
    }

    pub fn out_format_summary(&self) -> Option<String> {
        format_audio_params(self.out_sample_rate, &self.out_format, &self.out_channels)
    }
}

fn format_audio_params(sample_rate: u32, format: &str, channels: &str) -> Option<String> {
    let mut parts = Vec::with_capacity(3);
    if sample_rate > 0 {
        parts.push(AudioTelemetry::format_sample_rate(sample_rate));
    }
    if let Some(depth) = AudioTelemetry::bit_depth_label(format) {
        parts.push(depth.to_owned());
    } else if !format.trim().is_empty() {
        parts.push(format.trim().to_owned());
    }
    if !channels.trim().is_empty() {
        parts.push(channels.trim().to_owned());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn parse_channels(data: &Value) -> String {
    if let Some(ch) = data["channels"].as_str().filter(|s| !s.trim().is_empty()) {
        return ch.trim().to_owned();
    }
    match data["channel-count"].as_u64() {
        Some(1) => "mono".into(),
        Some(2) => "stereo".into(),
        Some(n) if n > 0 => format!("{n} ch"),
        _ => String::new(),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerStatus {
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub ended: bool,
    pub errored: bool,
    pub audio_sample_rate: u32,
    pub volume: f64,
    pub speed: f64,
    pub audio_filter_count: usize,
    pub pending_commands: usize,
    pub telemetry: AudioTelemetry,
}

pub struct Player {
    child: Option<Child>,
    commands: Option<SyncSender<(u64, Value)>>,
    events: Option<Receiver<std::io::Result<Vec<u8>>>>,
    #[cfg(unix)]
    socket_dir: Option<PathBuf>,
    status: PlayerStatus,
    audio_backend: String,
    cookie_file: Option<crate::auth::CookieFile>,
    next_command_id: u64,
    last_error: Option<String>,
    missing_device: Option<String>,
    ipc_lost_at: Option<Instant>,
}

impl Player {
    pub fn new() -> Self {
        Self {
            child: None,
            commands: None,
            events: None,
            #[cfg(unix)]
            socket_dir: None,
            status: PlayerStatus::default(),
            audio_backend: String::new(),
            cookie_file: None,
            next_command_id: 1,
            last_error: None,
            missing_device: None,
            ipc_lost_at: None,
        }
    }

    #[allow(dead_code)] // Keep the original default-settings entry point for existing callers.
    pub fn load(&mut self, source: &str, volume: f64, speed: f64) -> Result<()> {
        self.load_with_audio(
            source,
            volume,
            speed,
            &crate::store::AudioSettings::default(),
        )
    }

    pub fn load_with_audio(
        &mut self,
        source: &str,
        volume: f64,
        speed: f64,
        audio: &crate::store::AudioSettings,
    ) -> Result<()> {
        self.load_prepared(source, None, volume, speed, audio, StreamOptions::default())
    }

    /// As [`Self::load_with_audio`], with a stream already resolved by [`resolve_stream`] (the
    /// upcoming track is prepared while the current one plays, so Next skips extraction).
    pub fn load_prepared(
        &mut self,
        source: &str,
        prepared: Option<Stream>,
        volume: f64,
        speed: f64,
        audio: &crate::store::AudioSettings,
        options: StreamOptions,
    ) -> Result<()> {
        self.stop();
        if source.trim().is_empty() {
            bail!("audio source is empty");
        }
        if !source.starts_with("https://") && !std::path::Path::new(source).is_file() {
            bail!("Audio source must be an existing local file or HTTPS URL");
        }
        let volume = valid_range(volume, 0.0, 100.0, "volume")?;
        let speed = valid_range(speed, 0.1, 10.0, "speed")?;
        let mut audio = audio.clone();
        audio.sanitize();
        let force_null_output = std::env::var("BITCHORD_AUDIO_OUTPUT").as_deref() == Ok("null");
        // A WASAPI device id changes with driver updates and vanishes with an unplugged
        // headset; mpv then opens no output and ends the track with an error. Play on the
        // default output instead, keeping the saved choice for when the device returns.
        // Checked below, while the stream resolves.
        let need_check = !force_null_output && !audio.output_device.is_empty();

        #[cfg(unix)]
        let (ipc_path, socket_dir) = {
            use std::{
                os::unix::fs::PermissionsExt,
                sync::atomic::{AtomicU64, Ordering},
            };
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "bitchord-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&dir)?;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
            (dir.join("mpv.sock"), Some(dir))
        };
        #[cfg(windows)]
        let ipc_path = pipe_name();
        #[cfg(unix)]
        let ipc_arg = ipc_path.to_string_lossy().into_owned();
        #[cfg(windows)]
        let ipc_arg = ipc_path.clone();
        #[cfg(unix)]
        {
            self.socket_dir = socket_dir;
        }

        let device = audio.output_device.clone();
        let (present, stream) = std::thread::scope(|s| {
            let check = need_check.then(|| s.spawn(|| device_present(&device)));
            let stream = prepared.or_else(|| resolve_stream(source, options));
            (check.and_then(|h| h.join().ok().flatten()), stream)
        });
        if present == Some(false) {
            self.missing_device = Some(std::mem::take(&mut audio.output_device));
        }
        #[cfg(windows)]
        if !force_null_output
            && audio.wasapi_exclusive
            && !audio.output_device.is_empty()
            && !audio
                .output_device
                .to_ascii_lowercase()
                .starts_with("wasapi/")
        {
            bail!(
                "WASAPI exclusive output requires a wasapi/ audio device; selected {}",
                audio.output_device
            );
        }

        // Exclusive output stays a launch option: it is not known to take effect when set on an
        // mpv that is already running.
        #[cfg(windows)]
        if let (Some(stream), false) = (&stream, audio.wasapi_exclusive && !force_null_output) {
            if let Some(spare) = take_spare(force_null_output) {
                return self.play_on_spare(spare, stream, volume, speed, &audio, force_null_output);
            }
        }

        let mut cmd = mpv_command();
        cmd.arg(format!("--input-ipc-server={ipc_arg}"))
            .arg(format!("--volume={volume}"))
            .arg(format!("--speed={speed}"));
        if !force_null_output && !audio.output_device.is_empty() {
            cmd.arg(format!("--audio-device={}", audio.output_device));
        }
        #[cfg(windows)]
        if !force_null_output && audio.wasapi_exclusive {
            cmd.arg("--audio-exclusive=yes");
        }
        if let Some(filter) = audio_filter(&audio) {
            cmd.arg(format!("--af={filter}"));
        }
        if let Some(ytdlp) = std::env::var_os("BITCHORD_YTDLP") {
            cmd.arg(format!(
                "--script-opt=ytdl_hook-ytdl_path={}",
                ytdlp.to_string_lossy()
            ));
        }
        let cookies = if stream.is_none() {
            crate::auth::cookie_file()?
        } else {
            None
        };
        if let Some(ref file) = cookies {
            cmd.arg(format!(
                "--ytdl-raw-options-append=cookies={}",
                file.path().to_string_lossy()
            ));
        }
        if let Some(ref stream) = stream {
            cmd.arg("--ytdl=no");
            for (name, value) in &stream.headers {
                cmd.arg(format!("--http-header-fields-append={name}: {value}"));
            }
        }
        if force_null_output {
            cmd.arg("--ao=null");
        }
        let child = cmd
            .arg("--")
            .arg(stream.as_ref().map_or(source, |s| s.url.as_str()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| {
                if cfg!(windows) {
                    crate::runtime::missing_tool_message("mpv")
                } else {
                    "starting mpv (install mpv or set BITCHORD_MPV)".into()
                }
            })?;
        #[cfg(windows)]
        end_with_this_process(&child);
        self.child = Some(child);
        self.cookie_file = cookies;
        // Fresh Windows runtime binaries may be scanned by antivirus before startup.
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            #[cfg(unix)]
            let connected = std::os::unix::net::UnixStream::connect(&ipc_path).and_then(|events| {
                std::os::unix::net::UnixStream::connect(&ipc_path)
                    .map(|commands| (events, commands))
            });
            #[cfg(windows)]
            let connected = open_pipe(&ipc_path, deadline);
            match connected {
                Ok((events, commands)) => {
                    self.attach(events, commands)?;
                    start_spare();
                    return Ok(());
                }
                Err(e) if Instant::now() < deadline => {
                    if let Some(child) = self.child.as_mut() {
                        if child.try_wait()?.is_some() {
                            self.stop();
                            bail!("mpv exited before IPC was available");
                        }
                    }
                    let _ = e;
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => {
                    self.stop();
                    bail!("mpv IPC did not become available: {error}");
                }
            }
        }
    }

    /// Take over a connected mpv: watch the properties the status reads, and start the threads
    /// that read its events and send it commands.
    fn attach(
        &mut self,
        mut events: impl Read + Write + Send + 'static,
        commands: impl Read + Write + Send + 'static,
    ) -> Result<()> {
        for (i, property) in [
            "time-pos",
            "duration",
            "pause",
            "audio-out-params",
            "current-ao",
            "volume",
            "speed",
            "audio-codec-name",
            "audio-params",
            "audio-bitrate",
            "file-format",
        ]
        .iter()
        .enumerate()
        {
            serde_json::to_writer(
                &mut events,
                &json!({"command":["observe_property",i+1,property]}),
            )?;
            events.write_all(b"\n")?;
        }
        let (tx, rx) = mpsc::channel();
        let event_tx = tx.clone();
        thread::spawn(move || read_events(events, event_tx));
        let (command_tx, command_rx) = mpsc::sync_channel(64);
        thread::spawn(move || run_commands(commands, command_rx, tx));
        self.commands = Some(command_tx);
        self.events = Some(rx);
        Ok(())
    }

    /// Play `stream` on the waiting spare mpv: the settings an mpv started for it would take
    /// as options are set first, then the stream is loaded.
    #[cfg(windows)]
    fn play_on_spare(
        &mut self,
        spare: Spare,
        stream: &Stream,
        volume: f64,
        speed: f64,
        audio: &crate::store::AudioSettings,
        force_null_output: bool,
    ) -> Result<()> {
        self.child = Some(spare.child);
        if let Err(error) = self.attach(spare.events, spare.commands) {
            self.stop();
            return Err(error);
        }
        let mut setup = vec![
            json!(["set_property", "volume", volume]),
            json!(["set_property", "speed", speed]),
        ];
        if !force_null_output && !audio.output_device.is_empty() {
            setup.push(json!(["set_property", "audio-device", audio.output_device]));
        }
        if let Some(filter) = audio_filter(audio) {
            setup.push(json!(["af", "set", filter]));
        }
        // Appended one at a time: a header such as the User-Agent holds commas, which a whole
        // list given at once would split on.
        for (name, value) in &stream.headers {
            setup.push(json!([
                "change-list",
                "http-header-fields",
                "append",
                format!("{name}: {value}")
            ]));
        }
        setup.push(json!(["loadfile", stream.url]));
        for command in setup {
            if let Err(error) = self.command(command) {
                self.stop();
                return Err(error);
            }
        }
        start_spare();
        Ok(())
    }

    pub fn toggle(&mut self) -> Result<()> {
        self.command(json!(["cycle", "pause"]))
    }

    pub fn is_active(&self) -> bool {
        self.child.is_some()
    }
    pub fn audio_backend(&self) -> &str {
        &self.audio_backend
    }
    pub fn seek(&mut self, seconds: f64) -> Result<()> {
        if !seconds.is_finite() || seconds < 0.0 {
            bail!("seek position must be a finite non-negative number");
        }
        self.command(json!(["set_property", "time-pos", seconds]))
    }
    pub fn volume(&mut self, value: f64) -> Result<()> {
        self.command(json!([
            "set_property",
            "volume",
            valid_range(value, 0.0, 100.0, "volume")?
        ]))
    }
    pub fn speed(&mut self, value: f64) -> Result<()> {
        self.command(json!([
            "set_property",
            "speed",
            valid_range(value, 0.1, 10.0, "speed")?
        ]))
    }
    /// Switch the output device of the running player; empty means `auto`. No-op when idle.
    /// The device applies as given: WASAPI exclusive is a load-time setting and is not re-checked.
    #[allow(dead_code)] // used by the player sheet (in progress)
    pub fn set_audio_device(&mut self, device: &str) -> Result<()> {
        if self.commands.is_none() {
            return Ok(());
        }
        let device = device.trim();
        let device = if device.is_empty() { "auto" } else { device };
        self.command(json!(["set_property", "audio-device", device]))
    }
    pub fn take_error(&mut self) -> Option<String> {
        self.last_error.take()
    }
    /// The saved output device this track was asked to use but mpv no longer lists, so it
    /// plays on the default output instead.
    pub fn missing_device(&self) -> Option<&str> {
        self.missing_device.as_deref()
    }

    /// Replace only the filter chain while playback continues. An empty `af set` bypasses it.
    pub fn set_audio_filter(&mut self, settings: &crate::store::AudioSettings) -> Result<()> {
        self.command(json!(["af", "set", ""]))?;
        if let Some(filter) = audio_filter(settings) {
            self.command(json!(["af", "add", filter]))?;
        }
        Ok(())
    }

    pub fn poll(&mut self) -> Option<PlayerStatus> {
        self.child.as_ref()?;
        loop {
            let event = self.events.as_ref().map(|events| events.try_recv());
            match event {
                Some(Ok(Ok(line))) => {
                    if let Ok(v) = serde_json::from_slice::<Value>(&line) {
                        self.apply_event(&v);
                    }
                }
                Some(Ok(Err(_))) | Some(Err(mpsc::TryRecvError::Disconnected)) => {
                    self.events = None;
                    self.ipc_lost_at.get_or_insert_with(Instant::now);
                    break;
                }
                Some(Err(mpsc::TryRecvError::Empty)) | None => break,
            }
        }
        if let Ok(Some(exit)) = self.child.as_mut()?.try_wait() {
            if !self.status.ended && !self.status.errored {
                if exit.success() {
                    self.status.ended = true;
                } else {
                    self.status.errored = true;
                }
            }
            self.child = None;
            self.cookie_file = None;
            self.commands = None;
            self.events = None;
            self.ipc_lost_at = None;
        } else if !self.status.ended
            && self
                .ipc_lost_at
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(2))
        {
            self.status.errored = true;
        }
        Some(self.status.clone())
    }

    pub fn stop(&mut self) {
        self.commands = None;
        self.events = None;
        self.ipc_lost_at = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.cookie_file = None;
        #[cfg(unix)]
        if let Some(dir) = self.socket_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
        self.status = PlayerStatus::default();
        self.audio_backend.clear();
        self.last_error = None;
        self.missing_device = None;
    }

    fn command(&mut self, command: Value) -> Result<()> {
        let request_id = self.next_command_id;
        self.next_command_id = self.next_command_id.wrapping_add(1).max(1);
        let commands = self
            .commands
            .as_ref()
            .ok_or_else(|| anyhow!("mpv is not playing"))?;
        commands
            .try_send((request_id, command))
            .map_err(|error| anyhow!("mpv command queue unavailable: {error}"))?;
        self.status.pending_commands = self.status.pending_commands.saturating_add(1);
        Ok(())
    }

    fn apply_event(&mut self, v: &Value) {
        if v["request_id"].is_number() && v["error"].as_str().is_some_and(|e| e != "success") {
            self.status.pending_commands = self.status.pending_commands.saturating_sub(1);
            let command = v["command"]
                .as_array()
                .map_or_else(String::new, |command| format!(" ({command:?})"));
            self.last_error = Some(format!(
                "mpv command rejected: {}{}",
                v["error"].as_str().unwrap_or("unknown error"),
                command
            ));
        }
        if v["request_id"].is_number() && v["error"] == "success" {
            self.status.pending_commands = self.status.pending_commands.saturating_sub(1);
        }
        if let Some(error) = v["transport_error"].as_str() {
            self.status.pending_commands = self.status.pending_commands.saturating_sub(1);
            self.last_error = Some(format!("mpv command transport failed: {error}"));
        }
        if v["event"] == "property-change" {
            match v["name"].as_str() {
                Some("time-pos") => {
                    if let Some(n) = v["data"].as_f64() {
                        self.status.position = n;
                    }
                }
                Some("duration") => {
                    if let Some(n) = v["data"].as_f64() {
                        self.status.duration = n;
                    }
                }
                Some("pause") => {
                    if let Some(b) = v["data"].as_bool() {
                        self.status.paused = b;
                    }
                }
                Some("audio-out-params") => {
                    let samplerate = v["data"]["samplerate"].as_u64().unwrap_or(0) as u32;
                    self.status.audio_sample_rate = samplerate;
                    self.status.telemetry.out_sample_rate = samplerate;
                    self.status.telemetry.out_format =
                        v["data"]["format"].as_str().unwrap_or("").to_owned();
                    self.status.telemetry.out_channels = parse_channels(&v["data"]);
                }
                Some("audio-params") => {
                    self.status.telemetry.source_sample_rate =
                        v["data"]["samplerate"].as_u64().unwrap_or(0) as u32;
                    self.status.telemetry.source_format =
                        v["data"]["format"].as_str().unwrap_or("").to_owned();
                    self.status.telemetry.source_channels = parse_channels(&v["data"]);
                }
                Some("audio-codec-name") => {
                    self.status.telemetry.codec = v["data"].as_str().unwrap_or("").to_owned();
                }
                Some("file-format") => {
                    self.status.telemetry.container = v["data"].as_str().unwrap_or("").to_owned();
                }
                Some("audio-bitrate") => {
                    self.status.telemetry.bitrate_kbps = v["data"]
                        .as_f64()
                        .filter(|b| b.is_finite() && *b > 0.0)
                        .map(|b| (b / 1000.0).round() as u32)
                        .filter(|&kbps| kbps > 0);
                }
                Some("current-ao") => {
                    let backend = v["data"].as_str().unwrap_or("").to_owned();
                    self.audio_backend = backend.clone();
                    self.status.telemetry.backend = backend;
                }
                Some("volume") => {
                    if let Some(n) = v["data"].as_f64() {
                        self.status.volume = n;
                    }
                }
                Some("speed") => {
                    if let Some(n) = v["data"].as_f64() {
                        self.status.speed = n;
                    }
                }
                Some("af") => {
                    self.status.audio_filter_count = v["data"]
                        .as_u64()
                        .map_or_else(|| v["data"].as_array().map_or(0, Vec::len), |n| n as usize);
                }
                _ => {}
            }
        } else if v["event"] == "end-file" {
            match v["reason"].as_str() {
                Some("eof") => self.status.ended = true,
                Some("error") => self.status.errored = true,
                _ => {}
            }
        }
    }
}

fn read_events(reader: impl Read, tx: mpsc::Sender<std::io::Result<Vec<u8>>>) {
    let mut reader = BufReader::new(reader);
    loop {
        match read_frame(&mut reader) {
            Ok(Some(line)) => {
                if tx.send(Ok(line)).is_err() {
                    return;
                }
            }
            Ok(None) => return,
            Err(error) => {
                let _ = tx.send(Err(error));
                return;
            }
        }
    }
}

fn read_frame(reader: &mut impl BufRead) -> std::io::Result<Option<Vec<u8>>> {
    let mut frame = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if frame.is_empty() {
                Ok(None)
            } else {
                Ok(Some(frame))
            };
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let count = newline.map_or(available.len(), |index| index + 1);
        if frame.len() + count > MAX_IPC_FRAME {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "mpv IPC frame exceeds 1 MiB",
            ));
        }
        frame.extend_from_slice(&available[..count]);
        reader.consume(count);
        if newline.is_some() {
            frame.pop();
            return Ok(Some(frame));
        }
    }
}

fn run_commands(
    stream: impl Read + Write,
    commands: mpsc::Receiver<(u64, Value)>,
    events: mpsc::Sender<std::io::Result<Vec<u8>>>,
) {
    let mut connection = BufReader::new(stream);
    while let Ok((request_id, command)) = commands.recv() {
        let result = (|| {
            serde_json::to_writer(
                connection.get_mut(),
                &json!({"command": command, "request_id": request_id}),
            )?;
            connection.get_mut().write_all(b"\n")?;
            connection.get_mut().flush()?;
            loop {
                let frame = read_frame(&mut connection)?.ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "mpv closed command IPC before replying",
                    )
                })?;
                let reply: Value = serde_json::from_slice(&frame)
                    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
                if reply["request_id"].is_null() && reply["event"].is_string() {
                    if events.send(Ok(frame)).is_err() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::BrokenPipe,
                            "event receiver closed",
                        ));
                    }
                    continue;
                }
                if reply["request_id"].as_u64() != Some(request_id)
                    || reply["error"].as_str().is_none()
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "mpv returned a missing or mismatched command reply",
                    ));
                }
                break Ok(frame);
            }
        })();
        let (frame, failed) = match result {
            Ok(frame) => {
                let success = serde_json::from_slice::<Value>(&frame)
                    .is_ok_and(|reply| reply["error"] == "success");
                if !success {
                    let rejected = serde_json::from_slice::<Value>(&frame).unwrap_or(Value::Null);
                    let frame = serde_json::to_vec(&json!({
                        "request_id": rejected["request_id"],
                        "error": rejected["error"],
                        "command": command
                    }))
                    .unwrap_or_default();
                    (frame, false)
                } else {
                    let af_count = match (success, command[0].as_str(), command[1].as_str()) {
                        (true, Some("af"), Some("set")) => Some(0),
                        (true, Some("af"), Some("add")) => Some(1),
                        _ => None,
                    };
                    let frame = af_count
                        .map(|count| {
                            serde_json::to_vec(&json!({
                                "event": "property-change",
                                "name": "af",
                                "data": count,
                                "request_id": request_id,
                                "error": "success"
                            }))
                            .unwrap_or(frame.clone())
                        })
                        .unwrap_or(frame);
                    (frame, false)
                }
            }
            Err(error) => (
                serde_json::to_vec(&json!({"transport_error": error.to_string()}))
                    .unwrap_or_default(),
                true,
            ),
        };
        if events.send(Ok(frame)).is_err() || failed {
            return;
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// mpv with the options every player here starts with, whatever it plays.
fn mpv_command() -> Command {
    let mpv = std::env::var_os("BITCHORD_MPV").unwrap_or_else(|| "mpv".into());
    let mut cmd = Command::new(mpv);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args([
        "--no-config",
        "--no-terminal",
        "--no-video",
        "--really-quiet",
    ])
    .arg("--network-timeout=20")
    // mpv buffers up to 150 MiB ahead and keeps 50 MiB behind by default, which holds a
    // whole long stream in memory; half an hour ahead and several minutes back is plenty.
    .args(["--demuxer-max-bytes=32MiB", "--demuxer-max-back-bytes=8MiB"]);
    // Each built-in Lua script runs its own interpreter, about 11 MiB together, and none of
    // them is used without a window. These options need a recent mpv, which only the
    // bundled Windows build guarantees; `ytdl_hook` stays for the yt-dlp fallback.
    #[cfg(windows)]
    cmd.args([
        "--osc=no",
        "--load-stats-overlay=no",
        "--load-console=no",
        "--load-auto-profiles=no",
        "--load-select=no",
        "--load-positioning=no",
        "--load-commands=no",
    ]);
    cmd
}

/// A named pipe no other mpv of this process uses.
#[cfg(windows)]
fn pipe_name() -> String {
    use std::sync::atomic::AtomicU64;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        r"\\.\pipe\bitchord-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Two clients of mpv's command pipe: one for events, one for commands.
#[cfg(windows)]
fn open_pipe(path: &str, deadline: Instant) -> std::io::Result<(std::fs::File, std::fs::File)> {
    let events = OpenOptions::new().read(true).write(true).open(path)?;
    // A blocking read on a duplicated Windows handle can block writes too.
    // Separate IPC clients keep controls responsive while events are read.
    loop {
        match OpenOptions::new().read(true).write(true).open(path) {
            Ok(commands) => return Ok((events, commands)),
            // Keep the first client connected while mpv creates another pipe instance.
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Err(error) => return Err(error),
        }
    }
}

/// An mpv started before it is needed, with nothing to play and its pipe connected, so a
/// stream does not wait for mpv to launch (about 0.1 s, several times that on a first launch
/// that antivirus scans). `--idle=once` makes it quit after the one file it is given, as an mpv
/// started on that file does.
#[cfg(windows)]
struct Spare {
    child: Child,
    events: std::fs::File,
    commands: std::fs::File,
    /// Started with `--ao=null` (`BITCHORD_AUDIO_OUTPUT=null`).
    null_output: bool,
}

#[cfg(windows)]
static SPARE: std::sync::Mutex<Option<Spare>> = std::sync::Mutex::new(None);

/// Start a spare mpv in the background, unless one is waiting or starting already.
pub fn start_spare() {
    #[cfg(windows)]
    {
        static STARTING: AtomicBool = AtomicBool::new(false);
        if SPARE.lock().map_or(true, |spare| spare.is_some())
            || STARTING.swap(true, Ordering::AcqRel)
        {
            return;
        }
        thread::spawn(|| {
            if let Ok(spare) = launch_spare() {
                if let Ok(mut slot) = SPARE.lock() {
                    slot.get_or_insert(spare);
                }
            }
            STARTING.store(false, Ordering::Release);
        });
    }
}

/// The waiting spare, if it is still running and plays to the output asked for.
#[cfg(windows)]
fn take_spare(null_output: bool) -> Option<Spare> {
    let mut spare = SPARE.lock().ok()?.take()?;
    if spare.null_output == null_output && matches!(spare.child.try_wait(), Ok(None)) {
        return Some(spare);
    }
    let _ = spare.child.kill();
    let _ = spare.child.wait();
    None
}

#[cfg(windows)]
fn launch_spare() -> Result<Spare> {
    let null_output = std::env::var("BITCHORD_AUDIO_OUTPUT").as_deref() == Ok("null");
    let ipc_path = pipe_name();
    let mut cmd = mpv_command();
    cmd.args(["--idle=once", "--ytdl=no"])
        .arg(format!("--input-ipc-server={ipc_path}"));
    if null_output {
        cmd.arg("--ao=null");
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    end_with_this_process(&child);
    // Fresh Windows runtime binaries may be scanned by antivirus before startup.
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match open_pipe(&ipc_path, deadline) {
            Ok((events, commands)) => {
                return Ok(Spare {
                    child,
                    events,
                    commands,
                    null_output,
                })
            }
            Err(_) if Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("the spare mpv did not open its pipe: {error}");
            }
        }
    }
}

/// Put `child` in a job that Windows ends when this process ends, however it ends: a spare
/// that is never used would otherwise outlive the app, waiting for a file forever.
#[cfg(windows)]
fn end_with_this_process(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    // The job's handle is never closed: it closes as this process exits, ending the job.
    static JOB: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return 0;
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        );
        job as usize
    });
    if *JOB != 0 {
        unsafe {
            AssignProcessToJobObject(*JOB as _, child.as_raw_handle() as _);
        }
    }
}

fn valid_range(n: f64, min: f64, max: f64, name: &str) -> Result<f64> {
    if !n.is_finite() || !(min..=max).contains(&n) {
        bail!("{name} must be between {min} and {max}");
    }
    Ok(n)
}

#[cfg(test)]
mod stream_tests {
    use super::{parse_stream, Stream};
    use serde_json::json;

    #[test]
    fn parses_direct_stream_from_yt_dlp_json() {
        let info = json!({
            "url": "https://rr1.googlevideo.com/videoplayback?id=1",
            "available_at": 1793710336u64,
            "http_headers": {"User-Agent": "UA", "Accept": "a/b,c/d", "Bad\nName": "x", "X-Evil": "a\r\nHost: y"}
        });
        let (stream, at) = parse_stream(&info).unwrap();
        assert_eq!(at, Some(1793710336));
        assert_eq!(
            stream,
            Stream {
                url: "https://rr1.googlevideo.com/videoplayback?id=1".into(),
                headers: vec![
                    ("Accept".into(), "a/b,c/d".into()),
                    ("User-Agent".into(), "UA".into())
                ],
            }
        );
        // Merged video+audio selections have no single URL: fall back to the mpv hook.
        assert!(parse_stream(&json!({"requested_formats": []})).is_none());
        assert!(parse_stream(&json!({"url": "file:///etc/passwd"})).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn device_labels_keep_their_own_closing_parentheses() {
        let parse = |line| parse_device_line(line).unwrap();
        assert_eq!(
            parse("  'wasapi/{abc}' (Speakers (Realtek(R) Audio))"),
            ("wasapi/{abc}".into(), "Speakers (Realtek(R) Audio)".into())
        );
        assert_eq!(
            parse("  'wasapi/{def}' (Headphones (EarFun Wave Pro))"),
            ("wasapi/{def}".into(), "Headphones (EarFun Wave Pro)".into())
        );
        assert_eq!(parse("  'null' (Null)"), ("null".into(), "Null".into()));
        assert_eq!(parse("  'pulse'"), ("pulse".into(), "pulse".into()));
        assert_eq!(parse_device_line("  'auto' (Autoselect device)"), None);
        assert_eq!(parse_device_line("List of detected audio devices:"), None);
    }

    #[test]
    fn a_recent_device_list_that_has_the_device_is_trusted_without_mpv() {
        *DEVICE_LIST.lock().unwrap() = Some((
            Instant::now(),
            vec![("wasapi/{test-device}".into(), "Test".into())],
        ));
        assert_eq!(device_present("wasapi/{test-device}"), Some(true));
    }

    #[test]
    fn protocol_eof_and_validation() {
        let (tx, rx) = mpsc::channel();
        read_events(
            Cursor::new(b"{\"event\":\"end-file\",\"reason\":\"eof\"}\n"),
            tx,
        );
        assert_eq!(
            rx.recv().unwrap().unwrap(),
            br#"{"event":"end-file","reason":"eof"}"#
        );
        assert!(rx.recv().is_err());
        let mut p = Player::new();
        p.apply_event(&json!({"event":"property-change","name":"current-ao","data":"wasapi"}));
        p.apply_event(&json!({"event":"property-change","name":"audio-out-params","data":{"samplerate":48000}}));
        p.apply_event(&json!({"event":"property-change","name":"volume","data":25.0}));
        p.apply_event(&json!({"event":"property-change","name":"speed","data":1.25}));
        assert_eq!(p.audio_backend(), "wasapi");
        assert_eq!(p.status.audio_sample_rate, 48000);
        assert_eq!(p.status.volume, 25.0);
        assert_eq!(p.status.speed, 1.25);
        p.apply_event(&json!({"event":"end-file","reason":"eof"}));
        assert!(p.status.ended);
        p.apply_event(&json!({"event":"end-file","reason":"error"}));
        assert!(p.status.errored);
        assert!(valid_range(1.0, 0.1, 10.0, "speed").is_ok());
        assert!(valid_range(f64::NAN, 0.1, 10.0, "speed").is_err());
        assert!(Player::new().seek(-1.0).is_err());
    }

    #[test]
    fn command_worker_receives_real_shaped_reply_on_its_connection() {
        use std::sync::{Arc, Mutex};
        struct MockConnection {
            reply: Cursor<Vec<u8>>,
            written: Arc<Mutex<Vec<u8>>>,
        }
        impl Read for MockConnection {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                self.reply.read(out)
            }
        }
        impl Write for MockConnection {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.written.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let written = Arc::new(Mutex::new(Vec::new()));
        let connection = MockConnection {
            reply: Cursor::new(br#"{"request_id":7,"error":"success"}"#.to_vec()),
            written: written.clone(),
        };
        let (commands_tx, commands_rx) = mpsc::channel();
        let (events_tx, events_rx) = mpsc::channel();
        commands_tx.send((7, json!(["cycle", "pause"]))).unwrap();
        drop(commands_tx);
        run_commands(connection, commands_rx, events_tx);
        let reply = events_rx.recv().unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).unwrap(),
            json!({"request_id":7,"error":"success"})
        );
        let sent: Value = serde_json::from_slice(
            written
                .lock()
                .unwrap()
                .split(|byte| *byte == b'\n')
                .next()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(sent["request_id"], 7);
        assert_eq!(sent["command"], json!(["cycle", "pause"]));
    }

    #[test]
    fn command_rejection_without_event_is_taken_as_error() {
        let mut player = Player::new();
        player.apply_event(&json!({"request_id": 8, "error": "property unavailable"}));
        assert_eq!(
            player.take_error().as_deref(),
            Some("mpv command rejected: property unavailable")
        );
    }

    #[test]
    fn command_worker_forwards_mpv_rejection_without_event_field() {
        use std::sync::{Arc, Mutex};
        struct MockConnection {
            reply: Cursor<Vec<u8>>,
            written: Arc<Mutex<Vec<u8>>>,
        }
        impl Read for MockConnection {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                self.reply.read(out)
            }
        }
        impl Write for MockConnection {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.written.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let connection = MockConnection {
            reply: Cursor::new(br#"{"request_id":9,"error":"invalid parameter"}"#.to_vec()),
            written: Default::default(),
        };
        let (commands_tx, commands_rx) = mpsc::channel();
        let (events_tx, events_rx) = mpsc::channel();
        commands_tx
            .send((9, json!(["af", "add", "invalid"])))
            .unwrap();
        drop(commands_tx);
        run_commands(connection, commands_rx, events_tx);
        let reply: Value = serde_json::from_slice(&events_rx.recv().unwrap().unwrap()).unwrap();
        assert_eq!(reply["request_id"], 9);
        assert_eq!(reply["error"], "invalid parameter");
        assert!(reply.get("event").is_none());
        let mut player = Player::new();
        player.apply_event(&reply);
        assert!(player.take_error().unwrap().contains("invalid parameter"));
    }

    #[test]
    fn ipc_frames_are_bounded() {
        let mut reader = Cursor::new(vec![b'x'; MAX_IPC_FRAME + 1]);
        assert_eq!(
            read_frame(&mut reader).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn filter_serialization_covers_enabled_bypass_balance_and_reset() {
        let mut settings = crate::store::AudioSettings::default();
        assert_eq!(audio_filter(&settings), None);
        settings.equalizer_enabled = true;
        settings.equalizer_bands[0] = 6.0;
        settings.equalizer_bands[3] = -2.5;
        settings.stereo_balance = 0.5;
        let filter = audio_filter(&settings).unwrap();
        assert!(filter.contains("bass=f=60:g=6"));
        assert!(filter.contains("equalizer=f=1000:t=q:w=1:g=-2.5"));
        assert!(filter.contains("stereotools=balance_out=0.5"));
        settings.equalizer_enabled = false;
        assert_eq!(
            audio_filter(&settings).unwrap(),
            "lavfi=[stereotools=balance_out=0.5]"
        );
        settings.stereo_balance = 0.0;
        assert_eq!(audio_filter(&settings), None);
    }

    #[test]
    fn filter_composition_covers_every_combination() {
        for mask in 0..16u8 {
            let mut settings = crate::store::AudioSettings::default();
            settings.equalizer_enabled = mask & 1 != 0;
            settings.equalizer_bands[3] = 3.0;
            settings.stereo_balance = if mask & 2 != 0 { -0.5 } else { 0.0 };
            settings.loudness_normalization = mask & 4 != 0;
            settings.skip_silence = mask & 8 != 0;
            let mut expected = Vec::new();
            if settings.skip_silence {
                expected.push(SKIP_SILENCE_FILTER);
            }
            if settings.equalizer_enabled {
                expected.push("equalizer=f=1000:t=q:w=1:g=3");
            }
            if settings.loudness_normalization {
                expected.push(NORMALIZE_FILTER);
            }
            if mask & 2 != 0 {
                expected.push("stereotools=balance_out=-0.5");
            }
            let expected =
                (!expected.is_empty()).then(|| format!("lavfi=[{}]", expected.join(",")));
            assert_eq!(audio_filter(&settings), expected, "mask {mask:04b}");
        }
        // The lavfi graph is bracketed inside an mpv option, so filter options must not
        // contain characters that end or split it.
        for filter in [SKIP_SILENCE_FILTER, NORMALIZE_FILTER] {
            assert!(
                !filter.contains(['[', ']', ' ', '\'', '"', '\\']),
                "{filter}"
            );
        }
    }

    /// A silent 44.1 kHz mono WAV of `seconds`, named after `name`.
    fn silent_wav(name: &str, seconds: u32) -> std::path::PathBuf {
        use std::{fs::File, io::Write};
        let path = std::env::temp_dir().join(format!("bitchord-{name}-{}.wav", std::process::id()));
        let mut f = File::create(&path).unwrap();
        let samples = 44_100u32 * seconds;
        f.write_all(b"RIFF").unwrap();
        f.write_all(&(36 + samples * 2).to_le_bytes()).unwrap();
        f.write_all(b"WAVEfmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&44_100u32.to_le_bytes()).unwrap();
        f.write_all(&88_200u32.to_le_bytes()).unwrap();
        f.write_all(&2u16.to_le_bytes()).unwrap();
        f.write_all(&16u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&(samples * 2).to_le_bytes()).unwrap();
        for _ in 0..samples {
            f.write_all(&0i16.to_le_bytes()).unwrap();
        }
        path
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "requires mpv and a real audio output (not BITCHORD_AUDIO_OUTPUT=null)"]
    fn plays_on_the_default_output_when_the_saved_device_is_gone() {
        let path = silent_wav("missing-device", 3);
        let mut audio = crate::store::AudioSettings::default();
        audio.output_device = "wasapi/{00000000-0000-0000-0000-000000000000}".into();
        let mut p = Player::new();
        p.load_with_audio(path.to_str().unwrap(), 0.0, 1.0, &audio)
            .unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let s = loop {
            let s = p.poll().expect("mpv quit before audio started");
            assert!(!s.errored, "playback failed on a missing audio device");
            if s.position > 0.1 && s.audio_sample_rate > 0 {
                break s;
            }
            assert!(Instant::now() < until, "timed out: {s:?}");
            thread::sleep(Duration::from_millis(25));
        };
        assert_eq!(p.missing_device(), Some(audio.output_device.as_str()));
        println!(
            "Played on {} at {:.2}s instead of the missing device",
            p.audio_backend(),
            s.position
        );
        p.stop();
        let _ = std::fs::remove_file(path);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires mpv"]
    fn a_stream_plays_to_its_end_on_the_spare_mpv() {
        std::env::set_var("BITCHORD_AUDIO_OUTPUT", "null");
        let path = silent_wav("spare", 2);
        let file = path.to_str().unwrap();
        start_spare();
        let until = Instant::now() + Duration::from_secs(15);
        while SPARE.lock().unwrap().is_none() {
            assert!(Instant::now() < until, "the spare mpv never became ready");
            thread::sleep(Duration::from_millis(10));
        }
        let stream = Stream {
            url: file.into(),
            headers: vec![("User-Agent".into(), "a, b".into())],
        };
        let mut p = Player::new();
        let started = Instant::now();
        p.load_prepared(
            file,
            Some(stream),
            37.0,
            1.5,
            &Default::default(),
            StreamOptions::default(),
        )
        .unwrap();
        let loaded = started.elapsed();
        assert!(
            SPARE.lock().unwrap().is_none(),
            "the waiting spare was not used"
        );
        let mut seen = PlayerStatus::default();
        let until = Instant::now() + Duration::from_secs(10);
        while let Some(s) = p.poll() {
            if let Some(error) = p.take_error() {
                panic!("mpv rejected a command: {error}");
            }
            assert!(!s.errored, "the spare could not play the stream");
            seen.position = seen.position.max(s.position);
            if s.volume > 0.0 {
                (seen.volume, seen.speed) = (s.volume, s.speed);
            }
            assert!(Instant::now() < until, "the stream never ended: {s:?}");
            thread::sleep(Duration::from_millis(20));
        }
        println!(
            "loaded on the spare in {:.1} ms",
            loaded.as_secs_f64() * 1e3
        );
        assert!(seen.position > 0.5, "it never played: {seen:?}");
        assert_eq!((seen.volume, seen.speed), (37.0, 1.5));
        // `--idle=once`: mpv quit after its one file, as a player started on it does.
        assert!(!p.is_active());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    #[ignore = "requires mpv; run with BITCHORD_AUDIO_OUTPUT=null"]
    fn plays_local_audio() {
        let path = silent_wav("test", 12);
        std::env::set_var("BITCHORD_AUDIO_OUTPUT", "null");
        let mut p = Player::new();
        p.load(path.to_str().unwrap(), 50.0, 1.0).unwrap();
        fn wait_for(p: &mut Player, condition: impl Fn(PlayerStatus) -> bool) -> PlayerStatus {
            let until = Instant::now() + Duration::from_secs(4);
            loop {
                let s = p.poll().expect("mpv quit before expected status");
                if let Some(error) = p.take_error() {
                    panic!("mpv rejected a test command: {error}");
                }
                assert!(!s.errored, "mpv could not decode test audio");
                if condition(s.clone()) && s.pending_commands == 0 {
                    return s;
                }
                assert!(
                    Instant::now() < until,
                    "timed out waiting for status: {s:?}"
                );
                thread::sleep(Duration::from_millis(25));
            }
        }
        let s = wait_for(&mut p, |s| s.duration > 11.9 && s.position > 0.05);
        println!(
            "Decoded WAV: duration={:.2}s position={:.2}s",
            s.duration, s.position
        );
        let mut eq = crate::store::AudioSettings::default();
        eq.equalizer_enabled = true;
        eq.equalizer_bands[0] = 4.0;
        eq.stereo_balance = 0.25;
        eq.loudness_normalization = true;
        eq.skip_silence = true;
        p.set_audio_filter(&eq).unwrap();
        assert!(wait_for(&mut p, |s| s.audio_filter_count > 0).audio_filter_count > 0);
        p.set_audio_filter(&crate::store::AudioSettings::default())
            .unwrap();
        assert_eq!(
            wait_for(&mut p, |s| s.audio_filter_count == 0).audio_filter_count,
            0
        );
        p.command(json!(["af", "add", "this-filter-does-not-exist"]))
            .unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while p.take_error().is_none() {
            p.poll().expect("mpv quit during rejected filter check");
            assert!(
                Instant::now() < until,
                "mpv command rejection was not received"
            );
            thread::sleep(Duration::from_millis(10));
        }
        println!("EQ/balance/normalize/skip-silence apply, bypass/reset and real command rejection passed");
        p.toggle().unwrap();
        assert!(wait_for(&mut p, |s| s.paused).paused);
        p.seek(1.5).unwrap();
        assert!(wait_for(&mut p, |s| s.position >= 1.4).paused);
        p.volume(30.0).unwrap();
        p.speed(1.2).unwrap();
        p.toggle().unwrap();
        p.seek(11.5).unwrap();
        assert!(wait_for(&mut p, |s| s.ended).ended);
        println!("Pause, seek, volume, speed, resume and natural EOF passed");
        p.stop();
        assert!(p.poll().is_none());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    #[ignore = "requires mpv, yt-dlp and internet access to YouTube Music"]
    fn prepared_streams_start_fast_and_overlap_for_crossfade() {
        std::env::set_var("BITCHORD_AUDIO_OUTPUT", "null");
        let audible = |p: &mut Player, until: Instant| loop {
            let s = p.poll().expect("mpv exited");
            assert!(!s.errored, "stream could not be opened");
            if s.position > 0.1 {
                return s;
            }
            assert!(Instant::now() < until, "stream did not start");
            thread::sleep(Duration::from_millis(20));
        };
        let a = "https://music.youtube.com/watch?v=4D7u5KF7SP8";
        let b = "https://music.youtube.com/watch?v=dQw4w9WgXcQ";
        let started = Instant::now();
        let stream =
            resolve_stream(b, StreamOptions::default()).expect("fast-path resolution failed");
        println!("prepare: {:.2}s", started.elapsed().as_secs_f32());

        let mut outgoing = Player::new();
        outgoing.load(a, 50.0, 1.0).unwrap();
        audible(&mut outgoing, Instant::now() + Duration::from_secs(45));

        // What the UI does at a crossfade: start the prepared track silent beside the old one.
        let started = Instant::now();
        let mut incoming = Player::new();
        incoming
            .load_prepared(
                b,
                Some(stream),
                0.0,
                1.0,
                &Default::default(),
                StreamOptions::default(),
            )
            .unwrap();
        audible(&mut incoming, Instant::now() + Duration::from_secs(20));
        let open = started.elapsed().as_secs_f32();
        println!("prepared stream audible after {open:.2}s");
        assert!(
            open < 2.5,
            "a prepared stream should skip extraction: {open:.2}s"
        );

        for t in [0.25_f32, 0.5, 1.0] {
            let (old, new) = crate::ui::fade_gains(t);
            outgoing.volume(50.0 * old).unwrap();
            incoming.volume(50.0 * new).unwrap();
        }
        thread::sleep(Duration::from_millis(400));
        let (o, i) = (outgoing.poll().unwrap(), incoming.poll().unwrap());
        println!(
            "volumes after blend: outgoing={:.1} incoming={:.1}",
            o.volume, i.volume
        );
        assert!(o.volume < 1.0 && (i.volume - 50.0).abs() < 0.5);
        assert!(!o.ended && !i.ended, "both players run during the blend");
        outgoing.stop();
        incoming.stop();
    }

    #[test]
    fn video_ids_come_from_watch_urls_only() {
        use super::video_id;
        assert_eq!(
            video_id("https://music.youtube.com/watch?v=dQw4w9WgXcQ").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            video_id("https://www.youtube.com/watch?list=PL1&v=dQw4w9WgXcQ&t=3").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(video_id("https://music.youtube.com/watch?v=short"), None);
        assert_eq!(video_id(r"C:\Music\song.mp3"), None);
    }

    #[test]
    #[ignore = "requires internet access to YouTube Music"]
    fn a_warmed_track_resolves_from_the_cache() {
        let source = "https://music.youtube.com/watch?v=dQw4w9WgXcQ";
        let options = StreamOptions::default();
        super::warm_stream(source, options);
        let until = Instant::now() + Duration::from_secs(20);
        while super::cached_stream("dQw4w9WgXcQ", options).is_none() {
            assert!(Instant::now() < until, "warming never cached the stream");
            thread::sleep(Duration::from_millis(20));
        }
        let started = Instant::now();
        assert!(resolve_stream(source, options).is_some());
        assert!(started.elapsed() < Duration::from_millis(5));
    }

    #[test]
    #[ignore = "requires mpv and internet access to YouTube Music"]
    fn selecting_a_track_to_audible_audio() {
        std::env::set_var("BITCHORD_AUDIO_OUTPUT", "null");
        let source = "https://music.youtube.com/watch?v=4D7u5KF7SP8";
        let options = StreamOptions::default();
        for label in ["cold", "cached"] {
            let started = Instant::now();
            let stream = resolve_stream(source, options).expect("resolve failed");
            let resolved = started.elapsed().as_secs_f32();
            let mut p = Player::new();
            p.load_prepared(
                source,
                Some(stream),
                50.0,
                1.0,
                &Default::default(),
                options,
            )
            .unwrap();
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                let s = p.poll().expect("mpv exited");
                assert!(!s.errored, "stream could not be opened");
                if s.position > 0.05 {
                    break;
                }
                assert!(Instant::now() < until, "no audio");
                thread::sleep(Duration::from_millis(10));
            }
            println!(
                "{label}: resolved {resolved:.2}s, audible {:.2}s after selection",
                started.elapsed().as_secs_f32()
            );
            p.stop();
        }
    }

    #[test]
    #[ignore = "requires mpv, yt-dlp and internet access to YouTube Music"]
    fn plays_youtube_audio() {
        std::env::set_var("BITCHORD_AUDIO_OUTPUT", "null");
        // Play the exact source string the UI passes for a provider search result.
        let track = crate::services::search("Get Lucky Daft Punk")
            .expect("YouTube Music search failed")
            .into_iter()
            .next()
            .expect("YouTube Music search returned no tracks");
        assert!(track
            .source
            .starts_with("https://music.youtube.com/watch?v="));
        println!(
            "Provider selection: {} by {} -> {}",
            track.title, track.artist, track.source
        );
        let mut p = Player::new();
        p.load(&track.source, 50.0, 1.0).unwrap();
        let until = Instant::now() + Duration::from_secs(45);
        loop {
            let status = p.poll().expect("mpv exited without streaming audio");
            assert!(!status.errored, "YouTube stream could not be opened");
            if status.position > 0.1 && status.duration > 30.0 {
                println!(
                    "YouTube audio decoded: position={:.2}s duration={:.2}s",
                    status.position, status.duration
                );
                break;
            }
            assert!(
                Instant::now() < until,
                "YouTube stream did not start: {status:?}"
            );
            thread::sleep(Duration::from_millis(100));
        }
        p.stop();
    }

    #[test]
    fn clean_exit_after_ipc_disconnect_is_ended_not_errored() {
        let mut p = Player::new();
        let (tx, rx) = mpsc::channel::<std::io::Result<Vec<u8>>>();
        drop(tx);
        p.events = Some(rx);
        #[cfg(windows)]
        let child = Command::new("cmd")
            .args(["/C", "exit", "0"])
            .spawn()
            .unwrap();
        #[cfg(not(windows))]
        let child = Command::new("true").spawn().unwrap();
        p.child = Some(child);
        let until = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(s) = p.poll() {
                if s.ended || s.errored {
                    break s;
                }
            }
            assert!(Instant::now() < until, "child did not exit");
            thread::sleep(Duration::from_millis(10));
        };
        assert!(status.ended);
        assert!(!status.errored);
    }

    #[test]
    fn attach_observes_audio_telemetry_properties() {
        use std::sync::{Arc, Mutex};
        #[derive(Clone)]
        struct Capture(Arc<Mutex<Vec<u8>>>);
        impl Read for Capture {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Ok(0)
            }
        }
        impl Write for Capture {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let buf = Arc::new(Mutex::new(Vec::new()));
        let mut player = Player::new();
        player
            .attach(
                Capture(buf.clone()),
                Capture(Arc::new(Mutex::new(Vec::new()))),
            )
            .unwrap();
        let sent = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
        for prop in [
            "audio-codec-name",
            "audio-params",
            "audio-out-params",
            "audio-bitrate",
            "file-format",
            "current-ao",
        ] {
            assert!(
                sent.contains(&format!("\"{prop}\"")),
                "missing observe_property for {prop}: {sent}"
            );
        }
    }

    #[test]
    fn apply_event_populates_audio_telemetry() {
        let mut p = Player::new();
        p.apply_event(&json!({
            "event": "property-change",
            "name": "audio-codec-name",
            "data": "opus"
        }));
        p.apply_event(&json!({
            "event": "property-change",
            "name": "file-format",
            "data": "matroska,webm"
        }));
        p.apply_event(&json!({
            "event": "property-change",
            "name": "audio-bitrate",
            "data": 159840.0
        }));
        p.apply_event(&json!({
            "event": "property-change",
            "name": "audio-params",
            "data": {"samplerate": 48000, "format": "floatp", "channels": "stereo", "channel-count": 2}
        }));
        p.apply_event(&json!({
            "event": "property-change",
            "name": "audio-out-params",
            "data": {"samplerate": 44100, "format": "s24", "channel-count": 2}
        }));
        p.apply_event(&json!({
            "event": "property-change",
            "name": "current-ao",
            "data": "wasapi"
        }));

        assert_eq!(p.status.audio_sample_rate, 44100);
        assert_eq!(p.audio_backend(), "wasapi");
        assert_eq!(
            p.status.telemetry,
            AudioTelemetry {
                codec: "opus".into(),
                container: "matroska,webm".into(),
                bitrate_kbps: Some(160),
                source_sample_rate: 48000,
                source_format: "floatp".into(),
                source_channels: "stereo".into(),
                out_sample_rate: 44100,
                out_format: "s24".into(),
                out_channels: "stereo".into(),
                backend: "wasapi".into(),
            }
        );

        // Null bitrate clears cleanly; VBR integer bps rounds properly.
        p.apply_event(&json!({
            "event": "property-change",
            "name": "audio-bitrate",
            "data": null
        }));
        assert_eq!(p.status.telemetry.bitrate_kbps, None);

        p.apply_event(&json!({
            "event": "property-change",
            "name": "audio-bitrate",
            "data": 319985
        }));
        assert_eq!(p.status.telemetry.bitrate_kbps, Some(320));
    }

    #[test]
    fn telemetry_bit_depth_and_quality_badge_variants() {
        assert_eq!(AudioTelemetry::bit_depth_label("s16"), Some("16-bit"));
        assert_eq!(AudioTelemetry::bit_depth_label("s16p"), Some("16-bit"));
        assert_eq!(AudioTelemetry::bit_depth_label("s24"), Some("24-bit"));
        assert_eq!(AudioTelemetry::bit_depth_label("s32"), Some("32-bit"));
        assert_eq!(AudioTelemetry::bit_depth_label("s32p"), Some("32-bit"));
        assert_eq!(
            AudioTelemetry::bit_depth_label("float"),
            Some("32-bit float")
        );
        assert_eq!(
            AudioTelemetry::bit_depth_label("floatp"),
            Some("32-bit float")
        );
        assert_eq!(AudioTelemetry::bit_depth_label(""), None);
        assert_eq!(AudioTelemetry::bit_depth_label("unknown"), None);

        assert_eq!(AudioTelemetry::default().quality_badge(), None);

        assert_eq!(
            AudioTelemetry {
                codec: "flac".into(),
                source_format: "s24".into(),
                bitrate_kbps: Some(1800),
                ..Default::default()
            }
            .quality_badge()
            .as_deref(),
            Some("FLAC 24-bit")
        );
        assert_eq!(
            AudioTelemetry {
                codec: "flac".into(),
                ..Default::default()
            }
            .quality_badge()
            .as_deref(),
            Some("FLAC")
        );
        assert_eq!(
            AudioTelemetry {
                codec: "alac".into(),
                ..Default::default()
            }
            .quality_badge()
            .as_deref(),
            Some("ALAC")
        );
        assert_eq!(
            AudioTelemetry {
                codec: "pcm_s16le".into(),
                ..Default::default()
            }
            .quality_badge()
            .as_deref(),
            Some("PCM")
        );
        assert_eq!(
            AudioTelemetry {
                codec: "opus".into(),
                source_format: "floatp".into(),
                bitrate_kbps: Some(256),
                ..Default::default()
            }
            .quality_badge()
            .as_deref(),
            Some("OPUS 256k")
        );
        assert_eq!(
            AudioTelemetry {
                codec: "opus".into(),
                bitrate_kbps: Some(160),
                ..Default::default()
            }
            .quality_badge()
            .as_deref(),
            Some("OPUS 160k")
        );
        assert_eq!(
            AudioTelemetry {
                codec: "aac".into(),
                bitrate_kbps: Some(128),
                ..Default::default()
            }
            .quality_badge()
            .as_deref(),
            Some("AAC 128k")
        );
        assert_eq!(
            AudioTelemetry {
                codec: "mp3".into(),
                bitrate_kbps: Some(320),
                ..Default::default()
            }
            .quality_badge()
            .as_deref(),
            Some("MP3 320k")
        );
        assert_eq!(
            AudioTelemetry {
                codec: "opus".into(),
                ..Default::default()
            }
            .quality_badge()
            .as_deref(),
            Some("OPUS")
        );

        let full = AudioTelemetry {
            source_sample_rate: 44100,
            source_format: "s16p".into(),
            source_channels: "stereo".into(),
            out_sample_rate: 48000,
            out_format: "floatp".into(),
            out_channels: "stereo".into(),
            ..Default::default()
        };
        assert_eq!(
            full.source_format_summary().as_deref(),
            Some("44.1 kHz · 16-bit · stereo")
        );
        assert_eq!(
            full.out_format_summary().as_deref(),
            Some("48 kHz · 32-bit float · stereo")
        );
    }

    #[test]
    fn stream_cache_isolates_options_and_clears_cleanly() {
        let id = "cacheIso001";
        let source = "https://music.youtube.com/watch?v=cacheIso001";
        let standard_opts = StreamOptions {
            premium_audio: false,
            prefer_music_only: false,
        };
        let premium_opts = StreamOptions {
            premium_audio: true,
            prefer_music_only: false,
        };
        let music_only_opts = StreamOptions {
            premium_audio: false,
            prefer_music_only: true,
        };
        let standard_stream = Stream {
            url: "https://example.invalid/standard".into(),
            headers: vec![],
        };
        let premium_stream = Stream {
            url: "https://example.invalid/premium".into(),
            headers: vec![],
        };

        super::clear_streams();
        super::cache_stream(id, standard_opts, &standard_stream);
        assert_eq!(
            super::cached_stream(id, standard_opts),
            Some(standard_stream.clone())
        );
        assert_eq!(super::cached_stream(id, premium_opts), None);
        assert_eq!(super::cached_stream(id, music_only_opts), None);

        super::cache_stream(id, premium_opts, &premium_stream);
        assert_eq!(
            super::cached_stream(id, standard_opts),
            Some(standard_stream)
        );
        assert_eq!(
            super::cached_stream(id, premium_opts),
            Some(premium_stream.clone())
        );

        super::forget_stream(source);
        assert_eq!(super::cached_stream(id, standard_opts), None);
        assert_eq!(super::cached_stream(id, premium_opts), None);
        assert!(super::fast_path_blocked(id));

        super::cache_stream(id, premium_opts, &premium_stream);
        super::clear_streams();
        assert_eq!(super::cached_stream(id, premium_opts), None);
        assert!(!super::fast_path_blocked(id));
    }
}
