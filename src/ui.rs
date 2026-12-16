use crate::{
    auth::{self, Account},
    discord::Presence,
    integrations::{Integrations, MediaEvent},
    model::{clock, Track},
    player::{Player, PlayerStatus, Stream},
    services::translate::{self, Romanization, Translation},
    services::{self, Collection, HomeFeed, HomeShelf, LikeStatus, LyricLine, ShelfItem},
    store::{self, Library},
    widgets::{self, Icon},
};
use eframe::egui::{self, Align, Color32, FontId, Pos2, Rect, RichText, Stroke, Vec2};
use egui_notify::ToastLevel;
use rand::seq::SliceRandom;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

mod album;
mod artist;
mod explore;
mod floating_bar;
mod library_view;
mod live_glass;
mod playlist_files;
mod pull_refresh;
mod search_box;
mod search_page;
mod settings;
mod sheet;
mod sheet_lyrics;
mod sheet_menu;
mod sheet_output;
mod sheet_queue;
mod stats_page;
mod tool_setup;
#[cfg(test)]
mod ui_tests;
mod updater;

const BG: Color32 = Color32::from_rgb(29, 31, 27);
const SIDE: Color32 = Color32::from_rgb(21, 22, 19);
const MUTED: Color32 = Color32::from_rgb(150, 151, 147);
const WHITE: Color32 = Color32::from_rgb(244, 244, 242);
/// Calls to action and progress in dialogs.
const ACCENT: Color32 = Color32::from_rgb(178, 208, 158);
const ERROR: Color32 = Color32::from_rgb(232, 120, 110);
/// Width a toast's text wraps at; the toast adds its icon, close cross and padding.
const TOAST_TEXT_WIDTH: f32 = 280.0;
/// An error whose text was shown this recently is not shown again; each repeat restarts it.
const ERROR_REPEAT_QUIET: Duration = Duration::from_secs(60);
/// At most this many errors stay on screen until clicked; more of them hide on their own.
const MAX_STICKY_ERRORS: usize = 5;
/// Songs skipped for failing to play, one after another, before playback stops instead.
const MAX_FAILED_IN_A_ROW: u32 = 3;
const TOP_BAR_HEIGHT: f32 = 64.0;
/// The top bar's search field at its widest.
const SEARCH_WIDTH: f32 = 560.0;
/// Pages are centred and at most this wide.
const CONTENT_WIDTH: f32 = 1240.0;

#[derive(Clone, Debug, PartialEq, Hash)]
enum Page {
    Home,
    /// Explore's landing page or one of its sub-pages.
    Explore(explore::View),
    Library,
    /// The results of a submitted query.
    Search(String),
    History,
    Downloads,
    Local,
    Playlist(usize),
    Collection(CollectionKey),
    Artist(String),
    /// A "See all" grid of an artist shelf.
    ArtistGrid(services::artist::BrowseTarget),
    /// Listening stats and the yearly Wrapped card.
    Stats,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SettingsSection {
    #[default]
    Appearance,
    Playback,
    AudioOutput,
    Equalizer,
    Lyrics,
    Downloads,
    Integrations,
}

type SettingsEntry = (SettingsSection, &'static str, Icon);
type SettingsGroup = (&'static str, &'static [SettingsEntry]);

const SETTINGS_GROUPS: &[SettingsGroup] = &[
    (
        "General",
        &[(SettingsSection::Appearance, "Appearance", Icon::Settings)],
    ),
    (
        "Audio & Playback",
        &[
            (SettingsSection::Playback, "Playback", Icon::Play),
            (SettingsSection::AudioOutput, "Audio output", Icon::Speaker),
            (SettingsSection::Equalizer, "Equalizer", Icon::Waveform),
        ],
    ),
    (
        "Library & Media",
        &[
            (SettingsSection::Lyrics, "Lyrics", Icon::Lyrics),
            (SettingsSection::Downloads, "Downloads", Icon::Download),
        ],
    ),
    (
        "Connections",
        &[(SettingsSection::Integrations, "Integrations", Icon::Globe)],
    ),
];

impl SettingsSection {
    fn label(self) -> &'static str {
        SETTINGS_GROUPS
            .iter()
            .flat_map(|(_, entries)| entries.iter())
            .find(|(section, _, _)| *section == self)
            .map_or("Appearance", |(_, label, _)| label)
    }

    fn description(self) -> &'static str {
        match self {
            Self::Appearance => "Theme, privacy preferences, and app info",
            Self::Playback => "Queue behavior, crossfade, speed, and stream quality",
            Self::AudioOutput => "Output device routing and exclusive audio mode",
            Self::Equalizer => "Seven-band EQ, stereo balance, and loudness",
            Self::Lyrics => "Timed lyrics lookup, translation, and provider order",
            Self::Downloads => "Audio format and local download destination",
            Self::Integrations => "Discord Rich Presence and system media controls",
        }
    }
}
/// The browse request behind an album or playlist page.
#[derive(Clone, Debug, PartialEq, Hash)]
struct CollectionKey {
    browse_id: String,
    params: Option<String>,
}

/// A collection or search page as it was left, so Back shows it again without a fetch.
enum Shown {
    Collection(Box<Collection>),
    Search {
        results: Vec<Track>,
        artists: Vec<ShelfItem>,
        playlists: Vec<ShelfItem>,
    },
}

/// The top bar's tabs, in order.
const TABS: [(Page, Icon, &str); 3] = [
    (Page::Home, Icon::Home, "Home"),
    // Upstream `selectDestination` closes an open mood: the tab opens Explore's landing page.
    (Page::Explore(explore::View::Main), Icon::Explore, "Explore"),
    (Page::Library, Icon::Library, "Library"),
];

/// The tab a page is reached from, lit while it shows; `None` for pages outside the tabs.
fn owning_tab(page: &Page) -> Option<Page> {
    match page {
        Page::Home | Page::Library => Some(page.clone()),
        Page::Explore(_) => Some(Page::Explore(explore::View::Main)),
        Page::History | Page::Downloads | Page::Local | Page::Playlist(_) | Page::Stats => {
            Some(Page::Library)
        }
        Page::Search(_) | Page::Collection(_) | Page::Artist(_) | Page::ArtistGrid(_) => None,
    }
}

/// Recently played songs on Home, at most.
const RECENTS: usize = 12;

/// Rapid changes (a slider drag, a track change's two saves) become one write.
const LIBRARY_SAVE_AFTER: Duration = Duration::from_secs(1);

const SLEEP_FADE_DURATION: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq)]
enum SleepTimer {
    Off,
    EndOfTrack,
    Countdown {
        deadline: Instant,
        /// The user's volume before the 30-second fade-out began, restored once playback pauses.
        fading_from: Option<f64>,
    },
}

impl SleepTimer {
    /// Advances fade state for an active, unpaused player and returns the target volume to apply.
    fn step_fade(&mut self, now: Instant, user_volume: f64) -> Option<f64> {
        let Self::Countdown {
            deadline,
            fading_from,
        } = self
        else {
            return None;
        };
        let remaining = deadline.saturating_duration_since(now);
        if remaining >= SLEEP_FADE_DURATION {
            return None;
        }
        let base = *fading_from.get_or_insert(user_volume);
        Some(base * sleep_fade_gain(remaining))
    }
}

/// Fade multiplier over the final 30 seconds of a sleep countdown (`1.0` until then, `0.0` at expiry).
pub(crate) fn sleep_fade_gain(remaining: Duration) -> f64 {
    if remaining >= SLEEP_FADE_DURATION {
        1.0
    } else {
        (remaining.as_secs_f64() / SLEEP_FADE_DURATION.as_secs_f64()).clamp(0.0, 1.0)
    }
}

/// Parses custom sleep timer minutes in `5..=720` (5 minutes to 12 hours).
pub(crate) fn parse_custom_sleep_minutes(input: &str) -> Option<u64> {
    let trimmed = input.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed
        .parse::<u64>()
        .ok()
        .filter(|m| (5..=720).contains(m))
}

/// Shortest gap between two audio filter rebuilds while a slider moves.
const AUDIO_FILTER_EVERY: Duration = Duration::from_millis(100);
/// Shortest gap between two seeks sent while the seek bar is dragged.
const SEEK_DRAG_EVERY: Duration = Duration::from_millis(150);

/// Columns of the Home Recents grid in a page `width` wide: one per 320 px, up to three.
fn recent_columns(width: f32) -> usize {
    ((width / 320.0) as usize).clamp(1, 3)
}

/// The Library page's links to its sub-pages.
const LIBRARY_ENTRIES: [(Page, Icon, &str); 4] = [
    (Page::History, Icon::History, "History"),
    (Page::Downloads, Icon::Download, "Downloads"),
    (Page::Local, Icon::Music, "Local music"),
    (Page::Stats, Icon::Trending, "Listening stats"),
];

#[derive(Clone, Copy, PartialEq)]
enum PlayerPane {
    Main,
    Lyrics,
    Queue,
}
/// What the lyrics show under each line. One at a time, as upstream: turning on romanization
/// turns off the translation and the other way round.
#[derive(Clone, Copy, PartialEq, Default)]
enum LyricsMode {
    #[default]
    Original,
    Romanized,
    Translated,
}
// ponytail: low-volume worker events own their payloads; no shared mutable UI state.
#[allow(clippy::large_enum_variant)]
enum Event {
    Playing(u64, Track, Result<Player, String>),
    Prepared(u64, String, Option<Stream>),
    AccountPlaylists(u64, Result<Vec<ShelfItem>, String>),
    Suggestions(u64, String, Result<Vec<String>, String>),
    /// Typeahead suggestions for the top bar search box: (request, query, suggestions).
    SearchSuggestions(u64, String, Result<Vec<String>, String>),
    /// The top result and first songs for the search box's dropdown, under its request.
    SearchPreview(u64, search_box::SearchPreview),
    /// Writing `stats.json` failed in the background.
    StatsSaveFailed(String),
    /// Writing `library.json` failed in the background.
    LibrarySaveFailed(String),
    Translated(u64, Result<Translation, String>),
    Romanized(u64, String, Result<Romanization, String>),
    SongInfo(u64, String, Result<services::SongInfo, String>),
    SongDetails(u64, String, Result<services::SongDetails, String>),
    /// A song menu's Open album lookup (request), for the song it was asked for.
    AlbumLookup(u64, Track, Result<services::SongInfo, String>),
    /// A rating sent for a track under (account epoch); carries the rating it replaced, to
    /// restore on failure.
    Rated(
        u64,
        Track,
        LikeStatus,
        Option<LikeStatus>,
        Result<(), String>,
    ),
    /// The account's liked songs, fetched under (account epoch).
    LikedSongs(u64, Result<HashSet<String>, String>),
    /// An account-playlist change, made under (account epoch).
    PlaylistEdited(u64, Result<PlaylistEdit, String>),
    /// A single local playlist sync finished under (account epoch).
    PlaylistSynced(
        u64,
        Result<services::playlist_sync::PlaylistSyncOutcome, String>,
    ),
    /// A bulk sync of all local playlists finished under (account epoch).
    AllPlaylistsSynced(u64, Result<services::playlist_sync::SyncAllOutcome, String>),
    /// Background propagation of a local edit on a linked playlist to YouTube Music.
    LinkedPlaylistPropagated(u64, Result<(), String>),
    /// Every track of a playlist, fetched for a bulk action:
    /// (request, `play_request` when asked, action, origin, tracks).
    BulkTracks(u64, u64, PlaylistBulk, String, Result<Vec<Track>, String>),
    Results(u64, Result<Vec<Track>, String>),
    Home(u64, Result<HomeFeed, String>),
    Supplement(u64, Result<Vec<HomeShelf>, String>),
    Recents(u64, Result<Vec<Track>, String>),
    Collection(u64, Result<Collection, String>),
    Imported(Result<Vec<Track>, String>),
    OpenedFiles(u64, Result<Vec<Track>, String>),
    Lyrics(u64, String, Result<services::lyrics::Lyrics, String>),
    /// One provider's answer for the provider drawer: (probe generation, provider id, result).
    LyricsProbe(u64, &'static str, Result<services::lyrics::Lyrics, String>),
    /// A finished download (track key), already imported into local music.
    Downloaded(String, Result<Vec<Track>, String>),
    DownloadProgress(String, f32),
    /// A sign-in or channel switch finished.
    SignedIn(u64, Result<Account, String>),
    /// A browser's session and the accounts it can act as, for the account picker.
    BrowserImported(
        u64,
        &'static str,
        Result<(String, Vec<auth::Channel>), String>,
    ),
    /// The saved session was checked at start-up, under (account epoch); `true` with the error
    /// when YouTube retired it.
    Renewed(u64, Result<(Account, bool), (bool, String)>),
    AudioDevices(bool, Result<Vec<(String, String)>, String>),
    Artwork(String, Result<(egui::ColorImage, egui::ColorImage), String>),
    Radio(u64, String, Result<Vec<Track>, String>),
    /// Shelves for one Explore page, tagged with the request they answer.
    ExploreShelves(u64, explore::Feed, Result<Vec<HomeShelf>, String>),
    Moods(u64, Result<Vec<services::MoodGenreSection>, String>),
    /// A mood/genre tile's cover: (request, category key, url).
    MoodArtwork(u64, String, String),
    /// (account epoch when asked, browse id, page).
    Artist(u64, String, Result<services::artist::ArtistPage, String>),
    ArtistGrid(
        services::artist::BrowseTarget,
        Result<Vec<ShelfItem>, String>,
    ),
    /// The page of a credited name without a link: (request, name, browse id).
    ArtistLookup(u64, String, Result<Option<String>, String>),
    /// An artist's Shuffle or Mix queue: (request, `play_request` when asked, origin, tracks).
    ArtistQueue(u64, u64, String, Result<Vec<Track>, String>),
    /// A subscription change: (account epoch, artist page, subscribed, result).
    ArtistSubscribed(u64, String, bool, Result<(), String>),
    /// Artists matching a search, tagged with the song search's request.
    ArtistResults(u64, Result<Vec<ShelfItem>, String>),
    PlaylistResults(u64, Result<Vec<ShelfItem>, String>),
    Update(updater::UpdateEvent),
    Tools(tool_setup::ToolEvent),
    /// SponsorBlock non-music segments of (track key); an error means none are skipped.
    Segments(String, Result<Vec<services::sponsorblock::Segment>, String>),
    /// YouTube "Most replayed" heatmap for (request, track key).
    Heatmap(
        u64,
        String,
        Result<Option<services::best_part::Heatmap>, String>,
    ),
}

pub struct YTDugem {
    library: Library,
    path: PathBuf,
    read_only: bool,
    /// Bumped by every library change; the writer skips a snapshot older than what it wrote.
    library_revision: u64,
    /// Set by the first unsaved change; the library is written `LIBRARY_SAVE_AFTER` later.
    library_unsaved_since: Option<Instant>,
    /// The revision on disk. Shared with background writers, which run one at a time.
    library_written: Arc<Mutex<u64>>,
    /// The audio filter changed and mpv has not been told yet; sent by `audio_filter_step`.
    audio_filter_pending: bool,
    /// When the filter was last sent, so a slider drag rebuilds mpv's graph a few times a second.
    audio_filter_sent: Option<Instant>,
    /// The position the seek bar is dragged to, and when a seek was last sent during the drag.
    seek_drag: Option<(f64, Instant)>,
    player: Player,
    integrations: Integrations,
    status: PlayerStatus,
    current: Option<Track>,
    previous: Vec<Track>,
    play_request: u64,
    loading: bool,
    page: Page,
    nav: Vec<Page>,
    /// Snapshots of pages in `nav`, restored by Back.
    kept: Vec<(Page, Shown)>,
    query: String,
    submitted_query: String,
    results: Vec<Track>,
    request: u64,
    /// The search `request` names has not answered yet.
    search_busy: bool,
    /// Why the last search failed; its page shows it with Retry instead of empty results.
    search_error: Option<String>,
    home: Vec<HomeShelf>,
    home_request: u64,
    home_pending: usize,
    home_token: Option<String>,
    home_more: bool,
    /// The last "Load more music" request failed; its button stays for another try.
    home_more_failed: bool,
    recents: Vec<Track>,
    /// Pull to refresh on Home; see `pull_refresh`.
    home_pull: pull_refresh::Pull,
    /// The shelves and recents shown while a pull refresh loads their replacements.
    home_stale: Option<(Vec<HomeShelf>, Vec<Track>)>,
    /// Whether the page's scroll area was at its top last frame.
    page_at_top: bool,
    explore: explore::Explore,
    artists: artist::Artists,
    collection: Option<Collection>,
    collection_request: u64,
    /// The page `collection` holds or is loading.
    collection_key: Option<CollectionKey>,
    /// Why the collection page could not load; shown in place of the spinner.
    collection_error: Option<String>,
    /// The collection page or its next page is loading.
    collection_busy: bool,
    /// The last "Load more tracks" request failed; its button stays for another try.
    collection_more_failed: bool,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    /// Short results (signed in, downloaded, errors) shown as toasts instead of page text.
    toasts: egui_notify::Toasts,
    /// Toasts not yet handed to `toasts`; `show_toasts` wraps their text, which needs fonts.
    toast_queue: Vec<QueuedToast>,
    /// Errors shown recently, by text, and when each last occurred (see `toast_error`).
    recent_errors: Vec<(String, Instant)>,
    importing: bool,
    downloads: Vec<DownloadItem>,
    expanded: bool,
    tab: PlayerPane,
    shuffle: bool,
    repeat: u8,
    lyrics: Vec<LyricLine>,
    lyrics_message: String,
    /// Why the last lookup found nothing, provider by provider; shown on hover only.
    lyrics_detail: String,
    lyrics_provider: String,
    lyrics_override: Option<String>,
    lyrics_request: u64,
    /// Each provider's answer for the current song, for the provider drawer.
    lyrics_probe: sheet_lyrics::Probe,
    /// The "Choose lyrics provider" drawer over the player sheet.
    lyrics_sources_open: bool,
    /// When the lyrics were last scrolled by hand; following the song waits for a while after.
    lyrics_scrolled_at: Option<Instant>,
    active_lyric: Option<usize>,
    cover: Option<egui::TextureHandle>,
    backdrop: Option<live_glass::Backdrop>,
    /// The previous track's backdrop, kept on screen until the new one has faded in over it.
    backdrop_prev: Option<live_glass::Backdrop>,
    /// When the backdrop crossfade started; `None` while the next artwork is still loading.
    backdrop_fade: Option<Instant>,
    /// Liquid Glass's live backdrop; `None` without a wgpu renderer.
    glass: Option<live_glass::GlassGpu>,
    import_path: String,
    download_path: String,
    sleep_timer: SleepTimer,
    account: Option<Account>,
    /// The sign-in dialog while it is open.
    sign_in: SignIn,
    /// The Switch account dialog is open.
    switch_account: bool,
    account_request: u64,
    /// The accounts and channels the session can act as, and which one it does.
    channels: Vec<auth::Channel>,
    source: auth::Source,
    radio_request: u64,
    audio_devices: Vec<(String, String)>,
    audio_devices_loading: bool,
    audio_devices_loaded: bool,
    /// The missing output device last warned about, so each track does not warn again.
    missing_device_warned: Option<String>,
    last_poll: Instant,
    /// SponsorBlock non-music segments of the playing track.
    skipper: services::sponsorblock::Skipper,
    now_origin: String,
    radio_pending: bool,
    /// A user's Next asked for the radio: play its first song when it arrives, not before.
    radio_play_first: bool,
    /// Background AutoPlay prefetch: stay quiet if the network call fails.
    radio_silent: bool,
    discord: Presence,
    palette_open: bool,
    palette_query: String,
    palette_suggestions: Vec<String>,
    palette_selected: Option<usize>,
    palette_focus: bool,
    /// When the query last changed; suggestions wait for a short pause after typing.
    palette_edited: Option<Instant>,
    /// The query the last suggestion request was sent for.
    palette_asked: String,
    palette_request: u64,
    palette_loading: bool,
    #[cfg(windows)]
    tray: Option<crate::tray::Tray>,
    #[cfg(windows)]
    hwnd: Option<isize>,
    /// Play / pause pressed while the song was still opening: it starts paused.
    pause_when_ready: bool,
    /// Songs that failed to play one after another; see `playback_failed`.
    failed_in_a_row: u32,
    /// Sign out was chosen and waits for its confirmation.
    confirm_sign_out: bool,
    /// The songs the queue's Clear removed, until Undo puts them back or something is queued.
    cleared_queue: Vec<Track>,
    /// Where the floating bar's volume button was last drawn: the mouse wheel over it changes
    /// the volume. Taken before the page is drawn, so the page under the bar does not scroll.
    volume_wheel_rect: Option<Rect>,
    /// The volume before Mute, which Unmute goes back to.
    unmuted_volume: Option<f64>,
    /// Set by Quit (Ctrl+Q, the tray): a close that must not be turned into hide-to-tray.
    quitting: bool,
    /// `--screenshot FILE`: save the window after `SCREENSHOT_FRAMES` frames, then exit.
    screenshot: Option<PathBuf>,
    screenshot_requested: bool,
    /// Filled by the screenshot callback once the frame has been captured.
    screenshot_image: Arc<Mutex<Option<Arc<egui::ColorImage>>>>,
    frames: u32,
    /// The upcoming track's resolved stream (key, stream, when), prepared while this one plays.
    prepared: Option<(String, Stream, Instant)>,
    /// The track whose stream was last opened again after mpv could not open it, and when; a
    /// stream URL is no longer probed before playback, so a refused one gets one fresh retry.
    reopened: Option<(String, Instant)>,
    /// Key of the track being prepared now, so one resolution runs at a time.
    preparing: Option<String>,
    /// Bumped whenever cached streams are invalidated so stale `Prepared` events are ignored.
    prepare_generation: u64,
    /// The queue's keys before Shuffle reordered it, for turning Shuffle off.
    pre_shuffle: Vec<String>,
    /// The outgoing track during a crossfade.
    fade: Option<Fade>,
    /// Set while `play` runs for a crossfade: start silent and keep the outgoing player.
    crossfading: bool,
    /// The account's YouTube playlists; `None` until loaded.
    account_playlists: Option<Vec<ShelfItem>>,
    account_playlists_request: u64,
    account_playlists_loading: bool,
    /// Why the account's playlists could not be fetched (they are then `Some(vec![])`).
    account_playlists_error: Option<String>,
    playlist_dialog: Option<PlaylistDialog>,
    /// A download awaiting confirmation before its file is deleted from disk.
    delete_download: Option<Track>,
    /// One account-playlist change at a time.
    playlist_busy: bool,
    /// One local <-> YouTube playlist sync at a time.
    playlist_syncing: bool,
    /// Set when the open dialog started the running change; its result then closes the dialog or
    /// shows its error.
    playlist_pending: bool,
    playlist_error: String,
    /// A whole playlist is being fetched for Play, Shuffle, Add to queue or Download all.
    bulk_loading: bool,
    /// Tags a playlist fetch for a bulk action; bumped to drop it.
    bulk_request: u64,
    /// The lyrics translated for (track key, language), when asked for.
    translation: Option<(String, String, Translation)>,
    /// Romanized or translated sub-lines; stays on across songs, as upstream.
    lyrics_mode: LyricsMode,
    /// The lyrics romanized for (track key), when asked for.
    romanization: Option<(String, Romanization)>,
    romanizing: bool,
    romanization_request: u64,
    /// The Audio output dialog over the player sheet.
    output_open: bool,
    /// Rating and album/artist pages of (track key), for the sheet's like button and menu.
    song_info: Option<(String, services::SongInfo)>,
    song_info_request: u64,
    /// YouTube "Most replayed" heatmap of (track key); `None` until fetched.
    heatmap: Option<(String, Option<services::best_part::Heatmap>)>,
    heatmap_request: u64,
    song_details: SongDetailsDialog,
    album_lookup_request: u64,
    /// Bumped whenever the account changes, so ratings and liked songs of another account are
    /// dropped when they arrive.
    account_epoch: u64,
    /// Video ids the account liked (its Liked Music playlist), once fetched; for song-row menus.
    liked_songs: Option<HashSet<String>>,
    liked_songs_loading: bool,
    /// Ratings set in this session (video id), newer than any reading from YouTube.
    rated: HashMap<String, LikeStatus>,
    /// How far the player sheet is dragged down from fully open, in points.
    sheet_drag: f32,
    translating: bool,
    translation_request: u64,
    settings_open: bool,
    settings_section: SettingsSection,
    settings_query: String,
    /// `/` just focused the settings search; drop the `/` text that the same keystroke types.
    eat_slash: bool,
    playlist_files: playlist_files::PlaylistFiles,
    updates: updater::Updates,
    tool_setup: tool_setup::ToolSetup,
    pending_open_files: Vec<PathBuf>,
    open_files_request: u64,
    stats: stats_page::Stats,
    /// Registers plays in the signed-in account's YouTube Music history.
    history: services::history::Reporter,
    search_box: search_box::SearchBox,
}

const SCREENSHOT_FRAMES: u32 = 120;

/// Song Info & Stats for Nerds modal state (loaded lazily on demand).
#[derive(Default)]
struct SongDetailsDialog {
    open: bool,
    track_key: Option<String>,
    loading: bool,
    request: u64,
    details: Option<Result<services::SongDetails, String>>,
}

impl SongDetailsDialog {
    fn clear_cached(&mut self) {
        self.request += 1;
        self.track_key = None;
        self.loading = false;
        self.details = None;
    }
}

/// A toast waiting for `show_toasts`.
struct QueuedToast {
    level: ToastLevel,
    text: String,
    stays: bool,
}

/// `text` laid out as egui-notify lays out a caption, but wrapped at `TOAST_TEXT_WIDTH`;
/// a word longer than that (a URL) breaks mid-word.
fn toast_galley(ctx: &egui::Context, text: String) -> std::sync::Arc<egui::Galley> {
    egui::WidgetText::from(text).into_galley_impl(
        ctx,
        ctx.global_style().as_ref(),
        egui::text::TextWrapping::wrap_at_width(TOAST_TEXT_WIDTH),
        egui::FontSelection::Default,
        Align::LEFT,
    )
}

impl YTDugem {
    /// A start-up problem found before the window opened stays until closed, like `with_parts`.
    pub fn with_startup_warning(mut self, warning: Option<String>) -> Self {
        if let Some(warning) = warning {
            self.queue_toast(ToastLevel::Warning, warning, true);
        }
        self
    }
    pub fn with_screenshot(mut self, path: Option<PathBuf>) -> Self {
        self.screenshot = path;
        self
    }
    /// `--screenshot-artist ID`: open an artist page, for UI checks.
    pub fn with_artist_open(mut self, browse_id: Option<String>) -> Self {
        if let Some(id) = browse_id {
            self.open_artist(id);
        }
        self
    }
    /// `--screenshot-player`: open Now Playing on the most recent history track, and
    /// `--screenshot-playing`: just play it, under the player bar. For UI checks.
    pub fn with_player_open(mut self, play: bool, open: bool) -> Self {
        if let Some(t) = self.library.history.first().cloned().filter(|_| play) {
            self.now_origin = "History".into();
            self.expanded = open;
            self.play(t);
        }
        self
    }
    /// Audio files passed on the command line; waits for first-start tool downloads if needed.
    pub fn with_open_files(mut self, files: Vec<PathBuf>) -> Self {
        self.open_files(files);
        self
    }
    fn screenshot_step(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else {
            return;
        };
        self.frames += 1;
        // Frames come fast while spinners animate; also give artwork a few seconds to arrive.
        if self.frames >= SCREENSHOT_FRAMES
            && ctx.input(|i| i.time) >= 6.0
            && !self.screenshot_requested
        {
            self.screenshot_requested = true;
            let slot = self.screenshot_image.clone();
            let repaint = ctx.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                egui::ScreenshotCallback::new(move |image| {
                    if let Ok(mut slot) = slot.lock() {
                        *slot = Some(image);
                    }
                    repaint.request_repaint();
                }),
            ));
        }
        let image = self.screenshot_image.lock().ok().and_then(|mut s| s.take());
        if let Some(image) = image {
            let [w, h] = image.size;
            let rgba: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(e) = image::save_buffer(
                &path,
                &rgba,
                w as u32,
                h as u32,
                image::ExtendedColorType::Rgba8,
            ) {
                eprintln!("YTDugem: could not save screenshot: {e}");
            }
            self.screenshot = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let path = store::data_path();
        let (library, mut message, read_only) = open_library(&path);
        configure_style(&cc.egui_ctx, library.theme);
        let stats = stats_page::Stats::load(&path);
        if let Some(e) = stats.error() {
            message = if message.is_empty() {
                e.to_owned()
            } else {
                format!("{message} {e}")
            };
        }
        let account = match auth::restore() {
            Ok(a) => a,
            Err(_) => {
                message =
                    "The saved sign-in could not be opened. Sign in again from the account menu."
                        .into();
                None
            }
        };
        #[cfg(windows)]
        let hwnd = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            cc.window_handle().ok().and_then(|h| match h.as_raw() {
                RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
                _ => None,
            })
        };
        #[cfg(windows)]
        let integrations = Integrations::for_window(hwnd.map(|h| h as *mut std::ffi::c_void));
        #[cfg(not(windows))]
        let integrations = Integrations::new();
        let mut app = Self::with_parts(
            library,
            path,
            read_only,
            message,
            account,
            stats,
            integrations,
        );
        #[cfg(windows)]
        {
            app.tray = crate::tray::Tray::new(&cc.egui_ctx);
            app.hwnd = hwnd;
        }
        app.glass = cc.wgpu_render_state.as_ref().map(live_glass::GlassGpu::new);
        if app.account.is_some() {
            // The saved session is shown at once and checked with YouTube in the background;
            // one YouTube retired is read again from its browser or ends (Meiro `renewSession`).
            let tx = app.tx.clone();
            let epoch = app.account_epoch;
            std::thread::spawn(move || {
                let result = auth::renew().map_err(|e| (e.is::<auth::SessionGone>(), err(e)));
                let _ = tx.send(Event::Renewed(epoch, result));
            });
        }
        app.load_home();
        if std::env::var_os("YTDUGEM_NO_UPDATE_CHECK").is_none() {
            app.check_updates(false);
        }
        app
    }
    /// The app state around a loaded library, before any window, tray or network work starts.
    fn with_parts(
        library: Library,
        path: PathBuf,
        read_only: bool,
        message: String,
        account: Option<Account>,
        stats: stats_page::Stats,
        integrations: Integrations,
    ) -> Self {
        let download_path = library.download_dir.to_string_lossy().into_owned();
        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            library,
            path,
            read_only,
            library_revision: 0,
            library_unsaved_since: None,
            library_written: Arc::default(),
            player: Player::new(),
            integrations,
            status: PlayerStatus::default(),
            current: None,
            previous: vec![],
            play_request: 0,
            loading: false,
            page: Page::Home,
            nav: vec![],
            kept: vec![],
            query: String::new(),
            submitted_query: String::new(),
            results: vec![],
            request: 0,
            search_busy: false,
            search_error: None,
            home: vec![],
            home_request: 0,
            home_pending: 0,
            home_token: None,
            home_more: false,
            home_more_failed: false,
            recents: vec![],
            home_pull: Default::default(),
            home_stale: None,
            page_at_top: true,
            explore: Default::default(),
            artists: Default::default(),
            collection: None,
            collection_request: 0,
            collection_key: None,
            collection_error: None,
            collection_busy: false,
            collection_more_failed: false,
            tx,
            rx,
            // Top right, below the top bar so the account button stays clear.
            toasts: egui_notify::Toasts::new()
                .with_anchor(egui_notify::Anchor::TopRight)
                .with_margin(Vec2::new(16.0, TOP_BAR_HEIGHT + 14.0)),
            toast_queue: vec![],
            recent_errors: vec![],
            importing: false,
            downloads: vec![],
            expanded: false,
            tab: PlayerPane::Main,
            shuffle: false,
            repeat: 0,
            lyrics: vec![],
            lyrics_message: String::new(),
            lyrics_detail: String::new(),
            lyrics_provider: String::new(),
            lyrics_override: None,
            lyrics_request: 0,
            lyrics_probe: Default::default(),
            lyrics_sources_open: false,
            lyrics_scrolled_at: None,
            active_lyric: None,
            cover: None,
            backdrop: None,
            backdrop_prev: None,
            backdrop_fade: None,
            glass: None,
            import_path: String::new(),
            download_path,
            sleep_timer: SleepTimer::Off,
            account,
            sign_in: SignIn::default(),
            switch_account: false,
            account_request: 0,
            channels: vec![],
            source: auth::Source::default(),
            radio_request: 0,
            audio_devices: vec![],
            audio_devices_loading: false,
            audio_devices_loaded: false,
            missing_device_warned: None,
            last_poll: Instant::now(),
            skipper: Default::default(),
            now_origin: "Home".into(),
            radio_pending: false,
            radio_play_first: false,
            radio_silent: false,
            discord: Presence::new(),
            palette_open: false,
            palette_query: String::new(),
            palette_suggestions: vec![],
            palette_selected: None,
            palette_focus: false,
            palette_edited: None,
            palette_asked: String::new(),
            palette_request: 0,
            palette_loading: false,
            #[cfg(windows)]
            tray: None,
            #[cfg(windows)]
            hwnd: None,
            pause_when_ready: false,
            failed_in_a_row: 0,
            confirm_sign_out: false,
            cleared_queue: Vec::new(),
            volume_wheel_rect: None,
            unmuted_volume: None,
            quitting: false,
            screenshot: None,
            screenshot_requested: false,
            screenshot_image: Arc::default(),
            frames: 0,
            prepared: None,
            reopened: None,
            preparing: None,
            prepare_generation: 0,
            pre_shuffle: vec![],
            fade: None,
            crossfading: false,
            account_playlists: None,
            account_playlists_request: 0,
            account_playlists_loading: false,
            account_playlists_error: None,
            playlist_dialog: None,
            delete_download: None,
            playlist_busy: false,
            playlist_syncing: false,
            playlist_pending: false,
            playlist_error: String::new(),
            bulk_loading: false,
            bulk_request: 0,
            translation: None,
            lyrics_mode: LyricsMode::Original,
            romanization: None,
            romanizing: false,
            romanization_request: 0,
            output_open: false,
            song_info: None,
            song_info_request: 0,
            heatmap: None,
            heatmap_request: 0,
            song_details: SongDetailsDialog::default(),
            album_lookup_request: 0,
            account_epoch: 0,
            liked_songs: None,
            liked_songs_loading: false,
            rated: HashMap::new(),
            sheet_drag: 0.0,
            translating: false,
            translation_request: 0,
            settings_open: false,
            settings_section: SettingsSection::default(),
            settings_query: String::new(),
            eat_slash: false,
            playlist_files: Default::default(),
            updates: Default::default(),
            tool_setup: Default::default(),
            pending_open_files: vec![],
            open_files_request: 0,
            stats,
            history: Default::default(),
            search_box: Default::default(),
            audio_filter_pending: false,
            audio_filter_sent: None,
            seek_drag: None,
        };
        // A start-up problem (an unreadable library, saving turned off) stays until closed.
        if !message.is_empty() {
            app.queue_toast(ToastLevel::Warning, message, true);
        }
        app
    }
    /// Marks the library changed; `library_save_step` writes it within `LIBRARY_SAVE_AFTER`.
    fn save(&mut self) {
        if !self.read_only {
            self.library_revision += 1;
            self.library_unsaved_since.get_or_insert_with(Instant::now);
        }
    }
    fn library_save_step(&mut self) {
        if self
            .library_unsaved_since
            .is_some_and(|t| t.elapsed() >= LIBRARY_SAVE_AFTER)
        {
            self.write_library(false);
        }
    }
    /// Writes the library: in the background, or now (`wait`, on exit). Waiting writes whatever
    /// revision is not on disk yet, so a change handed to a background writer that failed, or
    /// that the exiting process would cut off, is not lost.
    fn write_library(&mut self, wait: bool) {
        let pending = self.library_unsaved_since.take().is_some();
        if self.read_only || !(pending || wait) {
            return;
        }
        let bytes = match serde_json::to_vec_pretty(&self.library) {
            Ok(b) => b,
            Err(e) => {
                self.toast_error(format!("Could not save library: {e:#}"));
                return;
            }
        };
        let (path, written, revision) = (
            self.path.clone(),
            self.library_written.clone(),
            self.library_revision,
        );
        let job = move || -> anyhow::Result<()> {
            let mut last = written
                .lock()
                .map_err(|_| anyhow::anyhow!("Library saver failed"))?;
            if *last >= revision {
                return Ok(());
            }
            store::save_bytes(&path, &bytes)?;
            *last = revision;
            Ok(())
        };
        if wait {
            if let Err(e) = job() {
                eprintln!("YTDugem: could not save library: {e:#}");
            }
        } else {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                if let Err(e) = job() {
                    let _ = tx.send(Event::LibrarySaveFailed(err(e)));
                }
            });
        }
    }
    /// Marks the audio filter changed; `audio_filter_step` sends it to mpv.
    fn apply_audio_settings(&mut self) {
        self.audio_filter_pending = true;
    }
    /// Sends the latest audio filter to mpv, at most every `AUDIO_FILTER_EVERY`.
    fn audio_filter_step(&mut self) {
        if !self.audio_filter_pending
            || self
                .audio_filter_sent
                .is_some_and(|t| t.elapsed() < AUDIO_FILTER_EVERY)
        {
            return;
        }
        self.audio_filter_pending = false;
        self.audio_filter_sent = Some(Instant::now());
        if self.player.is_active() {
            if let Err(error) = self.player.set_audio_filter(&self.library.audio) {
                self.toast_error(format!("Could not update audio filter: {error:#}"));
            }
        }
    }
    /// Whether a dialog that handles its own Esc is showing. The shell then leaves Esc to it.
    fn dialog_open(&self) -> bool {
        self.palette_open
            || self.settings_open
            || self.sign_in.open
            || self.switch_account
            || self.playlist_dialog.is_some()
            || self.delete_download.is_some()
            || self.stats.confirm_clear
            || self.confirm_sign_out
            || self.song_details.open
            || self.playlist_files.export.is_some()
            || (self.updates.available.is_some() && self.updates.prompt)
            || !self.tool_setup.missing.is_empty()
    }
    fn navigate(&mut self, page: Page) {
        const MAX_NAV_HISTORY: usize = 50;
        if self.page != page {
            self.keep_shown();
            self.nav.push(std::mem::replace(&mut self.page, page));
            if self.nav.len() > MAX_NAV_HISTORY {
                let excess = self.nav.len() - MAX_NAV_HISTORY;
                self.nav.drain(..excess);
                let nav = &self.nav;
                self.kept.retain(|(p, _)| nav.contains(p));
            }
        }
        self.expanded = false;
    }
    /// Top-bar Back: the previous page, showing what it showed when it was left.
    fn go_back(&mut self) {
        let Some(page) = self.nav.pop() else {
            return;
        };
        self.keep_shown();
        let kept = self.kept.iter().position(|(p, _)| *p == page);
        let kept = kept.map(|i| self.kept.swap_remove(i).1);
        match (&page, kept) {
            (Page::Collection(key), kept) if self.collection_key.as_ref() != Some(key) => {
                if let Some(Shown::Collection(c)) = kept {
                    self.collection_request += 1;
                    self.collection_busy = false;
                    self.collection = Some(*c);
                    self.collection_key = Some(key.clone());
                    self.collection_error = None;
                    self.collection_more_failed = false;
                } else {
                    self.load_collection(key.clone());
                }
            }
            (Page::Search(q), kept) if *q != self.submitted_query => {
                self.query = q.clone();
                if let Some(Shown::Search {
                    results,
                    artists,
                    playlists,
                }) = kept
                {
                    self.request += 1;
                    self.search_busy = false;
                    self.search_error = None;
                    self.submitted_query = q.clone();
                    self.results = results;
                    self.artists.results = artists;
                    self.artists.playlists = playlists;
                } else {
                    self.run_search(q.clone());
                }
            }
            _ => {}
        }
        self.page = page;
        let nav = &self.nav;
        self.kept.retain(|(p, _)| nav.contains(p));
    }
    /// Snapshots the open collection or search page as it is left.
    fn keep_shown(&mut self) {
        let shown = match &self.page {
            Page::Collection(key) if self.collection_key.as_ref() == Some(key) => self
                .collection
                .clone()
                .map(|c| Shown::Collection(Box::new(c))),
            Page::Search(q)
                if *q == self.submitted_query
                    && !self.search_busy
                    && self.search_error.is_none() =>
            {
                Some(Shown::Search {
                    results: self.results.clone(),
                    artists: self.artists.results.clone(),
                    playlists: self.artists.playlists.clone(),
                })
            }
            _ => None,
        };
        if let Some(shown) = shown {
            let page = self.page.clone();
            self.kept.retain(|(p, _)| *p != page);
            self.kept.push((page, shown));
        }
    }
    /// The mouse's Back button: like Esc while the player or one of its drawers is open,
    /// otherwise the previous page.
    fn mouse_back(&mut self, ctx: &egui::Context) {
        if self.expanded || self.output_open || self.lyrics_sources_open {
            self.sheet_back(ctx);
        } else {
            self.go_back();
        }
    }
    fn report(&mut self, r: anyhow::Result<()>) {
        if let Err(e) = r {
            self.toast_error(format!("{e:#}"));
        }
    }
    /// Each poll: tells the history reporter what is playing and where.
    fn report_history(&mut self) {
        let now = self
            .current
            .as_ref()
            .map(|t| (self.play_request, t.id.as_str()));
        let audible = !self.loading && !self.status.paused && !self.status.ended;
        self.history.step(now, audible, self.status.position);
    }
    fn load_home(&mut self) {
        self.home_stale = None;
        self.home_request += 1;
        let id = self.home_request;
        self.home.clear();
        self.recents.clear();
        self.home_token = None;
        self.home_more = false;
        self.home_more_failed = false;
        // Upstream loadHome: Home, signed-in Recently played, then HOME_SUPPLEMENT_BROWSE_IDS.
        self.home_pending =
            1 + services::HOME_SUPPLEMENT_BROWSE_IDS.len() + usize::from(self.account.is_some());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Home(id, services::home().map_err(err)));
        });
        for endpoint in services::HOME_SUPPLEMENT_BROWSE_IDS {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Event::Supplement(
                    id,
                    services::home_supplement(endpoint).map_err(err),
                ));
            });
        }
        if self.account.is_some() {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Event::Recents(id, services::recent().map_err(err)));
            });
        }
    }
    fn more_home(&mut self) {
        if self.home_more {
            return;
        }
        if let Some(token) = self.home_token.clone() {
            self.home_more = true;
            self.home_more_failed = false;
            let tx = self.tx.clone();
            let id = self.home_request;
            std::thread::spawn(move || {
                let _ = tx.send(Event::Home(id, services::home_more(&token).map_err(err)));
            });
        }
    }
    fn search(&mut self) {
        let q = self.query.trim().to_owned();
        if q.is_empty() {
            self.navigate(Page::Search(self.submitted_query.clone()));
            return;
        }
        store::remember_search(&mut self.library.recent_searches, &q);
        self.save();
        self.navigate(Page::Search(q.clone()));
        self.run_search(q);
    }
    fn run_search(&mut self, q: String) {
        self.request += 1;
        let id = self.request;
        self.search_busy = true;
        self.search_error = None;
        self.results.clear();
        self.submitted_query = q.clone();
        self.search_artists(id, q.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Results(id, services::search(&q).map_err(err)));
        });
    }
    fn open_item(&mut self, item: ShelfItem) {
        if let Some(t) = item.track() {
            self.start_tracks(vec![t], 0, "Home");
        } else if item.is_artist() {
            if let Some(id) = item.browse_id {
                self.open_artist(id);
            }
        } else if let Some(browse_id) = item.browse_id {
            let key = CollectionKey {
                browse_id,
                params: item.params,
            };
            self.navigate(Page::Collection(key.clone()));
            self.load_collection(key);
        }
    }
    fn load_collection(&mut self, key: CollectionKey) {
        self.collection_request += 1;
        let request = self.collection_request;
        self.collection_busy = true;
        self.collection = None;
        self.collection_key = Some(key.clone());
        self.collection_error = None;
        self.collection_more_failed = false;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Collection(
                request,
                services::collection(&key.browse_id, key.params.as_deref()).map_err(err),
            ));
        });
    }
    /// Ctrl+R / F5: fetches the open page again. Pages kept only on this computer have nothing
    /// to fetch.
    fn reload_page(&mut self) {
        match self.page.clone() {
            Page::Home => self.load_home(),
            Page::Explore(_) => self.explore.reset(),
            Page::Search(q) if !q.is_empty() => {
                self.query = q;
                self.search();
            }
            Page::Library => self.load_account_playlists(),
            Page::Collection(key) => self.load_collection(key),
            Page::Artist(id) => self.load_artist(id),
            Page::ArtistGrid(target) => self.reload_grid(target),
            _ => {}
        }
    }
    fn more_collection(&mut self) {
        if self.collection_busy {
            return;
        }
        if let Some(token) = self
            .collection
            .as_ref()
            .and_then(|c| c.continuation.clone())
        {
            self.collection_busy = true;
            self.collection_more_failed = false;
            let tx = self.tx.clone();
            let id = self.collection_request;
            std::thread::spawn(move || {
                let _ = tx.send(Event::Collection(
                    id,
                    services::collection_more(&token).map_err(err),
                ));
            });
        }
    }
    fn import(&mut self, p: PathBuf) {
        if self.importing {
            return;
        }
        self.importing = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Imported(services::import_local(&p).map_err(err)));
        });
    }
    fn open_files(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        if !self.tool_setup.missing.is_empty() {
            self.pending_open_files.extend(files);
            return;
        }
        self.open_files_request += 1;
        let id = self.open_files_request;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::OpenedFiles(id, load_open_files(&files).map_err(err)));
        });
    }
    fn start_tracks(&mut self, tracks: Vec<Track>, index: usize, origin: &str) {
        if let Some(track) = tracks.get(index).cloned() {
            self.library.queue = tracks.into_iter().skip(index + 1).collect();
            if self.shuffle {
                self.shuffle_queue();
            }
            self.previous.clear();
            self.now_origin = origin.into();
            self.play(track);
        }
    }
    fn play(&mut self, t: Track) {
        self.play_request += 1;
        let id = self.play_request;
        self.loading = true;
        self.pause_when_ready = false;
        self.player.stop();
        if !self.crossfading {
            // A track chosen by hand cuts any blend short.
            self.fade = None;
        }
        let prepared = self
            .prepared
            .take()
            .filter(|(key, _, at)| key == t.key() && at.elapsed() < Duration::from_secs(3600))
            .map(|(_, stream, _)| stream);
        self.status = PlayerStatus {
            paused: true,
            ..Default::default()
        };
        let (volume, speed, audio, stream_options) = (
            if self.crossfading {
                0.0
            } else {
                self.effective_player_volume(Instant::now())
            },
            self.library.speed,
            self.library.audio.clone(),
            self.stream_options(),
        );
        // Optimistic: the chosen track becomes the current one now, while the stream resolves,
        // so the player, rows and artwork react to the click instead of to mpv seconds later.
        if self.current.as_ref().map(Track::key) != Some(t.key()) {
            self.cover = None;
            // Keep what is on screen: the old backdrop stays until the new one fades in over it.
            if let Some(back) = self.backdrop.take() {
                self.backdrop_prev = Some(back);
            }
            // No artwork to wait for: fade the old backdrop straight out.
            self.backdrop_fade = (!t.thumbnail.starts_with("https://")).then(Instant::now);
            self.lyrics.clear();
            self.active_lyric = None;
            self.lyrics_override = None;
            self.radio_pending = false;
            self.radio_play_first = false;
            self.radio_silent = false;
            if t.thumbnail.starts_with("https://") {
                let tx = self.tx.clone();
                let song = t.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(Event::Artwork(
                        song.key().into(),
                        load_artwork(&song.thumbnail).map_err(err),
                    ));
                });
            }
            self.current = Some(t.clone());
            self.request_song_info();
            self.request_heatmap();
            self.song_details.clear_cached();
            if self.song_details.open {
                self.open_song_details();
            }
            if self.library.lyrics_enabled {
                self.request_lyrics(None);
            } else {
                self.lyrics_message = "Lyrics are disabled in Settings".into();
            }
        }
        self.request_segments(&t);
        self.maybe_fetch_autoplay();
        self.discord.clear();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let mut p = Player::new();
            let r = p
                .load_prepared(&t.source, prepared, volume, speed, &audio, stream_options)
                .map(|_| p)
                .map_err(err);
            let _ = tx.send(Event::Playing(id, t, r));
        });
    }
    /// Look up the non-music segments of a YouTube track when skipping them is enabled; a
    /// replay of the same track reuses them. Local files are never looked up.
    fn request_segments(&mut self, t: &Track) {
        if self.skipper.is_for(t.key()) {
            self.skipper.rearm();
            return;
        }
        self.skipper.clear();
        if !self.library.skip_non_music || !is_youtube_track(t) {
            return;
        }
        self.skipper.expect(t.key());
        let (key, video_id, tx) = (t.key().to_owned(), t.id.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let result = services::sponsorblock::fetch(&video_id).map_err(err);
            let _ = tx.send(Event::Segments(key, result));
        });
    }
    /// Seek past a non-music segment that playback just entered, or end the track when the
    /// segment runs to its end.
    fn skip_non_music(&mut self) {
        let s = &self.status;
        if !self.library.skip_non_music || self.loading || s.paused || s.ended {
            return;
        }
        let Some(key) = self.current.as_ref().map(|t| t.key().to_owned()) else {
            return;
        };
        let Some(target) = self.skipper.check(&key, s.position) else {
            return;
        };
        if s.duration > 0.0 && target >= s.duration - 1.0 {
            self.next(true);
        } else if self.player.seek(target).is_err() {
            return;
        }
        self.toast_info("Skipped non-music section");
    }
    fn request_lyrics(&mut self, only: Option<String>) {
        if !self.library.lyrics_enabled {
            self.lyrics_message = "Lyrics are disabled in Settings".into();
            return;
        }
        let Some(song) = self.current.clone() else {
            return;
        };
        self.lyrics_request += 1;
        let request = self.lyrics_request;
        let key = song.key().to_owned();
        // A reload or retry asks every provider afresh (keys or settings may have changed).
        self.lyrics_probe.clear(&key);
        self.lyrics.clear();
        self.lyrics_provider.clear();
        self.lyrics_message = "Finding lyrics…".into();
        self.lyrics_detail.clear();
        self.translation_request += 1;
        self.translation = None;
        self.translating = false;
        self.romanization_request += 1;
        self.romanization = None;
        self.romanizing = false;
        let (enabled, order) = (
            self.library.lyrics_sources.clone(),
            self.library.lyrics_order.clone(),
        );
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result =
                services::lyrics::lookup(&song, &enabled, &order, only.as_deref()).map_err(err);
            let _ = tx.send(Event::Lyrics(request, key, result));
        });
    }
    /// The current song's rating and album/artist pages, for the player sheet.
    fn request_song_info(&mut self) {
        self.song_info_request += 1;
        self.song_info = None;
        let Some(t) = self.current.clone().filter(is_youtube_track) else {
            return;
        };
        let (id, tx) = (self.song_info_request, self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Event::SongInfo(
                id,
                t.key().to_owned(),
                services::song_info(&t.id).map_err(err),
            ));
        });
    }
    /// YouTube "Most replayed" heatmap for the current track, fetched anonymously in the background.
    fn request_heatmap(&mut self) {
        self.heatmap_request += 1;
        self.heatmap = None;
        let Some(t) = self.current.clone().filter(is_youtube_track) else {
            return;
        };
        let (id, tx) = (self.heatmap_request, self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Event::Heatmap(
                id,
                t.key().to_owned(),
                services::fetch_heatmap(&t.id).map_err(err),
            ));
        });
    }
    /// Opens the Song Info & Stats for Nerds modal and lazily loads track credits on demand.
    pub(super) fn open_song_details(&mut self) {
        let Some(track) = self.current.clone() else {
            self.song_details.open = false;
            return;
        };
        self.song_details.open = true;
        let same_track = self.song_details.track_key.as_deref() == Some(track.key());
        if same_track
            && (self.song_details.loading || matches!(self.song_details.details, Some(Ok(_))))
        {
            return;
        }
        self.fetch_song_details(&track);
    }
    pub(super) fn fetch_song_details(&mut self, track: &Track) {
        self.song_details.request += 1;
        self.song_details.track_key = Some(track.key().to_owned());
        self.song_details.details = None;
        if !is_youtube_track(track) {
            self.song_details.loading = false;
            return;
        }
        self.song_details.loading = true;
        let (id, key, video_id, tx) = (
            self.song_details.request,
            track.key().to_owned(),
            track.id.clone(),
            self.tx.clone(),
        );
        std::thread::spawn(move || {
            let _ = tx.send(Event::SongDetails(
                id,
                key,
                services::song_details(&video_id).map_err(err),
            ));
        });
    }
    /// The current song's rating on the account, once known.
    fn like_status(&self) -> Option<LikeStatus> {
        self.rating_of(self.current.as_ref()?)
    }
    /// A song's rating on the account, once known: one set in this session, else YouTube's
    /// reading for the playing song, else whether it is among the fetched liked songs.
    fn rating_of(&self, track: &Track) -> Option<LikeStatus> {
        known_rating(
            self.rated.get(&track.id).copied(),
            self.song_info
                .as_ref()
                .filter(|(k, _)| k == track.key())
                .and_then(|(_, info)| info.like),
            self.liked_songs.as_ref().map(|l| l.contains(&track.id)),
        )
    }
    /// Fetch the account's liked songs once, so song-row menus can show their rating.
    fn ensure_liked_songs(&mut self) {
        if self.account.is_none() || self.liked_songs.is_some() || self.liked_songs_loading {
            return;
        }
        self.liked_songs_loading = true;
        let (epoch, tx) = (self.account_epoch, self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Event::LikedSongs(
                epoch,
                services::account::liked_song_ids().map_err(err),
            ));
        });
    }
    /// Rate the current song.
    fn rate(&mut self, status: LikeStatus) {
        if let Some(t) = self.current.clone() {
            self.rate_track(t, status);
        }
    }
    /// Rate a song on the account; shown at once, and put back if YouTube refuses it.
    fn rate_track(&mut self, t: Track, status: LikeStatus) {
        if !is_youtube_track(&t) {
            return;
        }
        if self.account.is_none() {
            self.toast_info("Sign in to YouTube Music to rate songs");
            return;
        }
        let previous = self.rating_of(&t);
        self.rated.insert(t.id.clone(), status);
        let (epoch, tx) = (self.account_epoch, self.tx.clone());
        std::thread::spawn(move || {
            let result = services::account::rate_song(&t.id, status).map_err(err);
            let _ = tx.send(Event::Rated(epoch, t, status, previous, result));
        });
    }
    /// A rating YouTube accepted: keep the liked songs and an open Liked Music page in step.
    fn rated(&mut self, track: Track, status: LikeStatus) {
        let liked = status == LikeStatus::Like;
        if let Some(set) = &mut self.liked_songs {
            if liked {
                set.insert(track.id.clone());
            } else {
                set.remove(&track.id);
            }
        }
        if let Some(c) = self
            .collection
            .as_mut()
            .filter(|c| c.playlist_id.as_deref() == Some("LM"))
        {
            let present = c.tracks.iter().any(|t| t.id == track.id);
            if liked && !present {
                c.tracks.insert(0, track.clone());
            } else if !liked && present {
                c.tracks.retain(|t| t.id != track.id);
            }
        }
        self.toast_success(match status {
            LikeStatus::Like => format!("Liked “{}”", track.title),
            LikeStatus::Dislike => format!("Disliked “{}”", track.title),
            LikeStatus::Indifferent => format!("Cleared the rating of “{}”", track.title),
        });
    }
    fn lyrics_settings_changed(&mut self, reload: bool) {
        self.lyrics_request += 1;
        self.lyrics.clear();
        self.lyrics_provider.clear();
        self.active_lyric = None;
        self.lyrics_message = if self.library.lyrics_enabled {
            String::new()
        } else {
            "Lyrics are disabled in Settings".into()
        };
        if reload && self.library.lyrics_enabled {
            self.request_lyrics(None);
        }
    }
    fn playing(&mut self, t: Track, result: Result<Player, String>) {
        self.loading = false;
        match result {
            // `play` already showed the track, its artwork and lyrics; only attach the engine.
            Ok(p) => {
                let missing = p.missing_device().map(str::to_owned);
                if missing.is_some() && missing != self.missing_device_warned {
                    self.toast_warning("The selected audio output is not connected, so music plays on the default output. Pick another one under Audio output.");
                }
                self.missing_device_warned = missing;
                self.player = p;
                self.library.remember(&t);
                self.status = PlayerStatus::default();
                if std::mem::take(&mut self.pause_when_ready) {
                    let r = self.player.toggle();
                    self.report(r);
                    self.status.paused = true;
                }
                if let Some(fade) = &mut self.fade {
                    fade.started = Some(Instant::now());
                } else if self
                    .player
                    .volume(self.effective_player_volume(Instant::now()))
                    .is_err()
                {
                    // Started silent for a blend that has already ended; restore it.
                    self.toast_error("Could not restore the volume after a crossfade");
                }
                self.save();
            }
            Err(e) => {
                self.status.paused = true;
                self.status.ended = true;
                self.fade = None;
                self.playback_failed(&format!("could not be played ({e})"));
            }
        }
    }
    /// The playing song failed, `why` saying how ("could not be opened"). One toast says so.
    /// With more queued, playback moves on, so one dead link does not end an unattended queue;
    /// after `MAX_FAILED_IN_A_ROW` failures in a row (offline, signed out) it stops instead.
    fn playback_failed(&mut self, why: &str) {
        self.failed_in_a_row += 1;
        let title = self
            .current
            .as_ref()
            .map_or_else(|| "The song".to_owned(), |t| format!("\"{}\"", t.title));
        if self.failed_in_a_row < MAX_FAILED_IN_A_ROW && !self.library.queue.is_empty() {
            self.toast_error(format!("Skipped {title}, which {why}."));
            self.next(false);
        } else {
            self.failed_in_a_row = 0;
            self.stop();
            self.toast_error(format!(
                "{title} {why}. Check your connection or sign-in, then try again."
            ));
        }
    }
    fn next(&mut self, automatic: bool) {
        self.play_request += 1;
        self.loading = false;
        if automatic && matches!(self.sleep_timer, SleepTimer::EndOfTrack) {
            self.sleep_timer = SleepTimer::Off;
            self.stop();
            return;
        }
        if automatic && self.repeat == 2 {
            if let Some(t) = self.current.clone() {
                self.play(t);
            }
            return;
        }
        if self.library.queue.is_empty() {
            if self.repeat == 1 {
                if let Some(t) = self.current.clone() {
                    self.play(t);
                    return;
                }
            }
            if self.autoplay_can_continue() {
                self.fetch_radio();
                self.player.stop();
                self.status.paused = true;
                self.status.ended = true;
                return;
            }
            self.stop();
            return;
        }
        let t = self.library.queue.remove(0);
        if let Some(old) = self.current.clone() {
            const MAX_PREVIOUS_TRACKS: usize = 200;
            self.previous.push(old.clone());
            if self.previous.len() > MAX_PREVIOUS_TRACKS {
                let excess = self.previous.len() - MAX_PREVIOUS_TRACKS;
                self.previous.drain(..excess);
            }
            if self.repeat == 1 {
                self.library.queue.push(old);
            }
        }
        self.play(t);
        self.save();
    }
    /// Whether AutoPlay can fetch more songs after this one (a radio needs a YouTube track).
    fn autoplay_can_continue(&self) -> bool {
        self.library.autoplay
            && self
                .current
                .as_ref()
                .is_some_and(|t| t.source.starts_with("https://"))
    }
    /// Whether a user's Next has anything to go to (upstream `playNext`): the queue, repeat-all
    /// replaying the current song, or AutoPlay's radio.
    fn can_skip_next(&self) -> bool {
        !self.library.queue.is_empty()
            || (self.repeat == 1 && self.current.is_some())
            || self.autoplay_can_continue()
    }
    /// Next pressed by the user (button, Alt+Right, media key, tray). With nothing queued it
    /// leaves the song playing, as upstream; with AutoPlay it fetches the radio and moves on only
    /// when that arrives.
    fn skip_next(&mut self) {
        if self.library.queue.is_empty() && !(self.repeat == 1 && self.current.is_some()) {
            if self.autoplay_can_continue() {
                self.radio_play_first = true;
                self.fetch_radio();
            }
            return;
        }
        self.next(false);
    }
    /// Tops up an empty queue with YouTube Music radio recommendations when AutoPlay is on
    /// (upstream `DesktopApp`: `loadAutoplaySongs` runs on track change, not only after the song
    /// ends).
    fn maybe_fetch_autoplay(&mut self) {
        if self.library.queue.is_empty() && self.repeat != 1 && self.autoplay_can_continue() {
            self.fetch_radio_inner(true);
        }
    }
    fn fetch_radio(&mut self) {
        self.fetch_radio_inner(false);
    }
    fn fetch_radio_inner(&mut self, silent: bool) {
        if !silent {
            self.radio_silent = false;
        }
        if self.radio_pending {
            return;
        }
        if let Some(t) = self.current.clone() {
            self.radio_pending = true;
            self.radio_silent = silent;
            self.radio_request += 1;
            let request = self.radio_request;
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Event::Radio(
                    request,
                    t.key().into(),
                    services::radio(&t.id).map_err(err),
                ));
            });
        }
    }
    fn invalidate_account_results(&mut self) {
        self.account_epoch += 1;
        self.liked_songs = None;
        self.liked_songs_loading = false;
        self.rated.clear();
        if let Some((_, info)) = &mut self.song_info {
            info.like = None;
        }
        self.account_playlists = None;
        self.account_playlists_request += 1;
        self.account_playlists_loading = false;
        self.account_playlists_error = None;
        self.request += 1;
        self.home_request += 1;
        self.collection_request += 1;
        self.lyrics_request += 1;
        self.radio_request += 1;
        self.search_busy = false;
        self.search_error = None;
        self.collection_busy = false;
        self.results.clear();
        self.submitted_query.clear();
        self.home.clear();
        self.recents.clear();
        self.home_token = None;
        self.home_more = false;
        self.home_more_failed = false;
        self.home_pending = 0;
        self.explore.reset();
        self.artists.reset();
        self.collection = None;
        self.collection_key = None;
        self.collection_error = None;
        self.collection_more_failed = false;
        self.kept.clear();
        self.lyrics.clear();
        self.lyrics_provider.clear();
        self.lyrics_message.clear();
        self.active_lyric = None;
        self.radio_pending = false;
        self.radio_play_first = false;
        self.bulk_request += 1;
        self.bulk_loading = false;
        // The previous account's change is dropped when it arrives (see `PlaylistEdited`).
        self.playlist_busy = false;
        self.playlist_syncing = false;
        if std::mem::take(&mut self.playlist_pending) {
            self.playlist_dialog = None;
            self.playlist_error.clear();
        }
        // The song's details still loading were read as the previous account.
        if self.song_info.is_none() {
            self.request_song_info();
        } else {
            self.song_info_request += 1;
        }
        self.song_details.clear_cached();
        if self.song_details.open {
            self.open_song_details();
        }
    }
    /// A translation still running is for the previous language: drop it, then ask again.
    fn set_translation_language(&mut self, language: String) {
        self.library.translation_language = language;
        self.save();
        self.translation_request += 1;
        self.translating = false;
        if self.lyrics_mode == LyricsMode::Translated {
            self.request_translation();
        }
    }
    pub(super) fn stream_options(&self) -> crate::player::StreamOptions {
        crate::player::StreamOptions {
            premium_audio: self.library.youtube_premium_audio,
            prefer_music_only: self.library.prefer_music_only,
        }
    }
    pub(super) fn invalidate_streams(&mut self) {
        crate::player::clear_streams();
        self.prepared = None;
        self.preparing = None;
        self.prepare_generation = self.prepare_generation.wrapping_add(1);
    }
    fn sync_account(&mut self) {
        self.invalidate_account_results();
        self.invalidate_streams();
        self.account = auth::current_account();
        (self.channels, self.source) = auth::current_channels();
        self.load_home();
        self.request_lyrics(self.lyrics_override.clone());
    }
    fn load_audio_devices(&mut self) {
        self.load_audio_devices_with(false);
    }
    pub(super) fn preload_audio_devices(&mut self) {
        self.load_audio_devices_with(true);
    }
    fn load_audio_devices_with(&mut self, silent: bool) {
        if self.audio_devices_loading || self.audio_devices_loaded {
            return;
        }
        self.audio_devices_loading = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::AudioDevices(
                silent,
                crate::player::audio_devices().map_err(err),
            ));
        });
    }
    fn previous(&mut self) {
        if self.status.position > 3.0 && self.player.is_active() {
            let r = self.player.seek(0.0);
            self.report(r);
        } else if let Some(t) = self.previous.pop() {
            if self.repeat == 1 {
                drop_repeat_copy(&mut self.library.queue, t.key());
            }
            if let Some(old) = self.current.clone() {
                self.library.queue.insert(0, old);
            }
            self.play(t);
        } else if let Some(t) = self.current.clone() {
            self.play(t);
        }
    }
    /// What Next would play, exactly (upstream `prepareNext`): nothing under repeat-one or when
    /// the queue is empty (AutoPlay's radio arrives later).
    fn upcoming(&self) -> Option<Track> {
        if self.repeat == 2 {
            return None;
        }
        self.library.queue.first().cloned()
    }
    /// Shuffle reorders the queue itself (upstream `setShuffle`), so the queue shown is the order
    /// that plays and Play next stays next. Turning it off puts back the order it had.
    fn set_shuffle(&mut self, on: bool) {
        self.shuffle = on;
        if on {
            self.shuffle_queue();
        } else {
            let original = std::mem::take(&mut self.pre_shuffle);
            restore_order(&mut self.library.queue, &original);
        }
        self.save();
    }
    /// Shuffles what is queued, remembering the order it had. Two or more tracks never come out
    /// in the same order, which would read as the button doing nothing (upstream
    /// `avoidIdentityShuffle`).
    fn shuffle_queue(&mut self) {
        let queue = &mut self.library.queue;
        self.pre_shuffle = queue.iter().map(|t| t.key().to_owned()).collect();
        queue.shuffle(&mut rand::rng());
        if queue
            .iter()
            .map(Track::key)
            .eq(self.pre_shuffle.iter().map(String::as_str))
        {
            queue.rotate_left(1);
        }
    }
    /// Resolve the upcoming YouTube track's stream in the background while this one plays, so
    /// Next and crossfades start without the ~3 s extraction.
    fn prepare_next(&mut self) {
        if self.loading || !self.player.is_active() || self.preparing.is_some() {
            return;
        }
        let Some(next) = self.upcoming().filter(|t| t.source.starts_with("https://")) else {
            return;
        };
        let fresh = self.prepared.as_ref().is_some_and(|(key, _, at)| {
            key == next.key() && at.elapsed() < Duration::from_secs(1800)
        });
        if fresh {
            return;
        }
        let key = next.key().to_owned();
        self.preparing = Some(key.clone());
        let stream_options = self.stream_options();
        let generation = self.prepare_generation;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Prepared(
                generation,
                key,
                crate::player::resolve_stream(&next.source, stream_options),
            ));
        });
    }
    /// Near the end of a track, hand it to a fading player and start the next one silently.
    fn maybe_crossfade(&mut self) {
        let seconds = f64::from(self.library.crossfade_seconds.min(12));
        let s = &self.status;
        let remaining = s.duration - s.position;
        // Half a second of lead covers mpv opening an already-prepared stream.
        if seconds <= 0.0
            || self.fade.is_some()
            || self.loading
            || !self.player.is_active()
            || s.paused
            || s.ended
            || s.duration < seconds * 3.0
            || remaining > seconds + 0.5
            || matches!(self.sleep_timer, SleepTimer::EndOfTrack)
        {
            return;
        }
        let Some(next) = self.upcoming() else { return };
        let ready = !next.source.starts_with("https://")
            || self
                .prepared
                .as_ref()
                .is_some_and(|(key, _, _)| key == next.key());
        if !ready {
            return;
        }
        let old = std::mem::replace(&mut self.player, Player::new());
        self.fade = Some(Fade {
            old,
            started: None,
            seconds: remaining.clamp(1.0, seconds) as f32,
        });
        self.crossfading = true;
        self.next(false);
        self.crossfading = false;
    }
    /// Equal-power blend: the outgoing track follows cos, the incoming one sin.
    fn step_fade(&mut self) {
        let volume = self.effective_player_volume(Instant::now());
        let Some(fade) = &mut self.fade else { return };
        let old_alive = fade.old.poll().is_some_and(|s| !s.ended && !s.errored);
        let t = fade.started.map_or(0.0, |at| {
            (at.elapsed().as_secs_f32() / fade.seconds).min(1.0)
        });
        if fade.started.is_some() && old_alive && t < 1.0 {
            let (old, new) = fade_gains(t);
            let _ = fade.old.volume(volume * old);
            let _ = self.player.volume(volume * new);
        } else if fade.started.is_some() || !old_alive {
            self.finish_fade();
        }
    }
    fn finish_fade(&mut self) {
        if self.fade.take().is_some() && self.player.is_active() {
            let r = self
                .player
                .volume(self.effective_player_volume(Instant::now()));
            self.report(r);
        }
    }
    fn toggle(&mut self) {
        if self.loading {
            // Not playing yet: remember the choice for when it starts.
            self.pause_when_ready = !self.pause_when_ready;
            return;
        }
        self.finish_fade();
        if self.player.is_active() {
            let r = self.player.toggle();
            self.report(r);
        } else if let Some(t) = self.current.clone() {
            self.play(t);
        } else if !self.library.queue.is_empty() {
            self.next(false);
        }
    }
    fn stop(&mut self) {
        self.play_request += 1;
        self.loading = false;
        self.fade = None;
        self.player.stop();
        self.status.paused = true;
        self.status.ended = true;
        self.discord.clear();
    }
    /// The current track, to open again on a fresh stream URL after mpv could not open it.
    fn reopen_target(&self, position: f64) -> Option<Track> {
        let t = self.current.as_ref()?;
        should_reopen(t, position, self.reopened.as_ref()).then(|| t.clone())
    }
    /// Queue `t` for download (upstream `DesktopDownloadQueue.enqueue`): a track already queued or
    /// running is not added twice; a failed one is retried.
    fn download(&mut self, t: Track) {
        match self.downloads.iter_mut().find(|d| d.track.key() == t.key()) {
            Some(d) if matches!(d.state, DownloadState::Failed(_)) => {
                d.state = DownloadState::Queued;
                d.cancel = Arc::new(AtomicBool::new(false));
            }
            Some(_) => {
                self.toast_info(format!("{} is already in Downloads", t.title));
                return;
            }
            None => self.downloads.push(DownloadItem {
                track: t,
                state: DownloadState::Queued,
                cancel: Arc::new(AtomicBool::new(false)),
            }),
        }
        self.pump_downloads();
    }
    /// Start queued downloads, [`DOWNLOAD_WORKERS`] at a time, in queue order.
    fn pump_downloads(&mut self) {
        let mut running = self
            .downloads
            .iter()
            .filter(|d| matches!(d.state, DownloadState::Running(_)))
            .count();
        for d in &mut self.downloads {
            if running >= DOWNLOAD_WORKERS {
                break;
            }
            if !matches!(d.state, DownloadState::Queued) {
                continue;
            }
            running += 1;
            d.state = DownloadState::Running(0.0);
            let (tx, track, cancel) = (self.tx.clone(), d.track.clone(), d.cancel.clone());
            let (dir, format) = (
                self.library.download_dir.clone(),
                self.library.download_format.clone(),
            );
            std::thread::spawn(move || {
                let key = track.key().to_owned();
                let mut last = -1.0_f32;
                let result = services::download_with(&track, &dir, &format, &cancel, &mut |f| {
                    if cancel.load(Ordering::SeqCst) {
                        return;
                    }
                    if f - last >= 0.01 || f >= 1.0 {
                        last = f;
                        let _ = tx.send(Event::DownloadProgress(key.clone(), f));
                    }
                })
                .and_then(|path| services::import_local(&path))
                .map(|mut tracks| {
                    // Tags carry title and artist; the artwork, and anything the tags lack,
                    // comes from where it was found.
                    for t in &mut tracks {
                        if t.thumbnail.is_empty() {
                            t.thumbnail = track.thumbnail.clone();
                        }
                        if t.artist.is_empty() {
                            t.artist = track.artist.clone();
                        }
                        if t.album.is_empty() {
                            t.album = track.album.clone();
                        }
                    }
                    tracks
                })
                .map_err(err);
                // A cancelled row is already gone, and the same song may have been queued again
                // under the same key; this worker's result must not land on that new row.
                if !cancel.load(Ordering::SeqCst) {
                    let _ = tx.send(Event::Downloaded(key, result));
                }
            });
        }
    }
    /// Upstream `DesktopDownloadManagerUi`: what is queued, running or failed, above the files.
    fn download_manager(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(heading("Downloads", 26.0));
            ui.add_space(12.0);
            ui.label(RichText::new(download_summary(&self.downloads)).color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let failed = self
                    .downloads
                    .iter()
                    .any(|d| matches!(d.state, DownloadState::Failed(_)));
                if failed && icon_action(ui, true, Icon::Broom, "Remove failed downloads").clicked()
                {
                    self.downloads
                        .retain(|d| !matches!(d.state, DownloadState::Failed(_)));
                }
                if !self.downloads.is_empty()
                    && icon_action(ui, true, Icon::Close, "Cancel all downloads").clicked()
                {
                    for d in self.downloads.drain(..) {
                        d.cancel.store(true, Ordering::SeqCst);
                    }
                }
            });
        });
        ui.add_space(8.0);
        let mut cancel = None;
        let mut retry = None;
        for d in &self.downloads {
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 8.0, widgets::white_alpha(6));
            let art = Rect::from_min_size(rect.min + Vec2::new(7.0, 7.0), Vec2::splat(44.0));
            draw_cover(ui, &d.track, art, None);
            let x = art.right() + 12.0;
            fit_text(
                ui.painter(),
                Pos2::new(x, rect.top() + 20.0),
                egui::Align2::LEFT_CENTER,
                &d.track.title,
                FontId::new(14.0, egui::FontFamily::Name("bold".into())),
                WHITE,
                rect.right() - 90.0 - x,
            );
            let (status, color) = match &d.state {
                DownloadState::Queued => ("Queued".to_owned(), MUTED),
                DownloadState::Running(f) if *f >= 1.0 => ("Converting…".to_owned(), MUTED),
                DownloadState::Running(f) if *f > 0.0 => {
                    (format!("Downloading · {}%", (f * 100.0) as u32), MUTED)
                }
                DownloadState::Running(_) => ("Downloading".to_owned(), MUTED),
                DownloadState::Failed(e) => {
                    (format!("Failed · {e}"), Color32::from_rgb(232, 120, 110))
                }
            };
            fit_text(
                ui.painter(),
                Pos2::new(x, rect.top() + 39.0),
                egui::Align2::LEFT_CENTER,
                &status,
                FontId::proportional(12.5),
                color,
                rect.right() - 90.0 - x,
            );
            if let DownloadState::Running(f) = d.state {
                let bar = Rect::from_min_size(
                    Pos2::new(x, rect.bottom() - 6.0),
                    Vec2::new(rect.right() - 90.0 - x, 3.0),
                );
                ui.painter().rect_filled(bar, 1.5, widgets::white_alpha(25));
                ui.painter().rect_filled(
                    Rect::from_min_size(bar.min, Vec2::new(bar.width() * f, 3.0)),
                    1.5,
                    WHITE,
                );
            }
            region(
                ui,
                Rect::from_min_size(
                    Pos2::new(rect.right() - 76.0, rect.center().y - 16.0),
                    Vec2::new(72.0, 32.0),
                ),
                |u| {
                    u.with_layout(egui::Layout::right_to_left(Align::Center), |u| {
                        if widgets::button(u, Icon::Close, 30.0, false, "Cancel").clicked() {
                            cancel = Some(d.track.key().to_owned());
                        }
                        if matches!(d.state, DownloadState::Failed(_))
                            && widgets::button(u, Icon::Repeat, 30.0, false, "Retry").clicked()
                        {
                            retry = Some(d.track.clone());
                        }
                    });
                },
            );
            ui.add_space(6.0);
        }
        if let Some(key) = cancel {
            self.cancel_download(&key);
        }
        if let Some(t) = retry {
            self.download(t);
        }
        ui.add_space(14.0);
        ui.label(heading("Downloaded", 20.0));
    }
    fn load_account_playlists(&mut self) {
        self.account_playlists_error = None;
        self.account_playlists_request += 1;
        let request = self.account_playlists_request;
        if self.account.is_none() {
            self.account_playlists = Some(vec![]);
            return;
        }
        self.account_playlists_loading = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::AccountPlaylists(
                request,
                services::library_playlists().map_err(err),
            ));
        });
    }
    fn open_playlist_dialog(&mut self, dialog: PlaylistDialog) {
        self.playlist_error.clear();
        self.playlist_pending = false;
        if matches!(dialog, PlaylistDialog::AddTo { .. })
            && self.account.is_some()
            && self.account_playlists.is_none()
            && !self.account_playlists_loading
        {
            self.load_account_playlists();
        }
        self.playlist_dialog = Some(dialog);
    }
    /// Run one account-playlist change off the GUI thread; its outcome arrives as `PlaylistEdit`.
    /// False when another change is still running.
    fn edit_account_playlist(
        &mut self,
        job: impl FnOnce() -> anyhow::Result<PlaylistEdit> + Send + 'static,
    ) -> bool {
        if self.playlist_busy {
            self.toast_info("Another playlist change is still being saved");
            return false;
        }
        self.playlist_busy = true;
        let (epoch, tx) = (self.account_epoch, self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Event::PlaylistEdited(epoch, job().map_err(err)));
        });
        true
    }
    /// Like `edit_account_playlist`, for a change the open dialog asked for.
    fn dialog_account_job(
        &mut self,
        job: impl FnOnce() -> anyhow::Result<PlaylistEdit> + Send + 'static,
    ) {
        if self.edit_account_playlist(job) {
            self.playlist_pending = true;
            self.playlist_error.clear();
        }
    }
    fn playlist_edited(&mut self, result: Result<PlaylistEdit, String>) {
        self.playlist_busy = false;
        let pending = std::mem::take(&mut self.playlist_pending);
        let edit = match result {
            Ok(edit) => edit,
            Err(e) => {
                if pending && self.playlist_dialog.is_some() {
                    self.playlist_error = e.clone();
                }
                if e == services::SIGN_IN_EXPIRED {
                    // The account menu already offers signing in again; don't outlive that.
                    self.toast_warning(e);
                } else {
                    self.toast_error(e);
                }
                return;
            }
        };
        if pending {
            self.playlist_dialog = None;
            self.playlist_error.clear();
        }
        let open = self.collection.as_ref().and_then(|c| c.playlist_id.clone());
        // A playlist left for another page reloads on Back instead of showing the old copy.
        self.kept
            .retain(|(_, shown)| !matches!(shown, Shown::Collection(_)));
        match edit {
            PlaylistEdit::Created { title, seeded } => {
                self.toast_success(if seeded {
                    format!("Created “{title}” with the song")
                } else {
                    format!("Created “{title}”")
                });
                self.load_account_playlists();
            }
            PlaylistEdit::Deleted { id } => {
                self.toast_success("Playlist deleted");
                let gone = format!("VL{id}");
                self.nav
                    .retain(|p| !matches!(p, Page::Collection(k) if k.browse_id == gone));
                if open.as_deref() == Some(id.as_str()) {
                    self.collection = None;
                    self.page = Page::Library;
                }
                if let Some(list) = &mut self.account_playlists {
                    list.retain(|p| p.browse_id.as_deref() != Some(&format!("VL{id}")));
                }
                if let Some(i) = self.library.playlist_index_by_youtube_id(&id) {
                    let local_id = self.library.playlists[i].id.clone();
                    if self.library.set_playlist_youtube_id(&local_id, None) {
                        self.save();
                    }
                }
            }
            PlaylistEdit::Renamed { id, name } => {
                self.toast_success(format!("Renamed to “{name}”"));
                if open.as_deref() == Some(id.as_str()) {
                    if let Some(c) = &mut self.collection {
                        c.title = name.clone();
                    }
                }
                if let Some(list) = &mut self.account_playlists {
                    for p in list {
                        if p.browse_id.as_deref() == Some(&format!("VL{id}")) {
                            p.title = name.clone();
                        }
                    }
                }
                if let Some(i) = self.library.playlist_index_by_youtube_id(&id) {
                    if self.library.rename_playlist(i, &name).is_ok() {
                        self.save();
                    }
                }
            }
            PlaylistEdit::Added { id, track, set_id } => {
                self.toast_success(format!("Added “{}”", track.title));
                if let Some(i) = self.library.playlist_index_by_youtube_id(&id) {
                    if self.library.add_to_playlist(i, track.clone()) {
                        self.save();
                    }
                }
                if open.as_deref() == Some(id.as_str()) {
                    if let Some(c) = &mut self.collection {
                        if let Some(set_id) = set_id {
                            c.set_ids.insert(track.id.clone(), set_id);
                        }
                        c.tracks.push(track);
                    }
                }
            }
            PlaylistEdit::Removed { id, video_id } => {
                self.toast_success("Removed from playlist");
                if let Some(i) = self.library.playlist_index_by_youtube_id(&id) {
                    if self.library.remove_from_playlist(i, &video_id) {
                        self.save();
                    }
                }
                if open.as_deref() == Some(id.as_str()) {
                    if let Some(c) = &mut self.collection {
                        if let Some(i) = c.tracks.iter().position(|t| t.id == video_id) {
                            c.tracks.remove(i);
                        }
                        c.set_ids.remove(&video_id);
                    }
                }
            }
            PlaylistEdit::Saved { id, saved } => {
                self.toast_success(if saved {
                    "Saved to your library"
                } else {
                    "Removed from your library"
                });
                if open.as_deref() == Some(id.as_str()) {
                    if let Some(c) = &mut self.collection {
                        c.saved = Some(saved);
                    }
                }
                self.load_account_playlists();
            }
            PlaylistEdit::Privacy { id, privacy } => {
                self.toast_success(format!("Playlist is now {}", privacy_label(&privacy)));
                if open.as_deref() == Some(id.as_str()) {
                    if let Some(c) = &mut self.collection {
                        c.privacy = Some(privacy);
                    }
                }
            }
            PlaylistEdit::Described { id, description } => {
                self.toast_success("Description saved");
                if open.as_deref() == Some(id.as_str()) {
                    if let Some(c) = &mut self.collection {
                        c.description = description;
                    }
                }
            }
            PlaylistEdit::Reordered(collection) => {
                self.toast_success("Playlist order saved");
                if collection.playlist_id.is_some() && collection.playlist_id == open {
                    self.collection = Some(*collection);
                }
            }
        }
    }
    /// Sync one local playlist with YouTube Music off the GUI thread.
    fn sync_local_playlist(&mut self, index: usize) {
        if self.account.is_none() {
            self.toast_info("Sign in to YouTube Music to sync playlists");
            return;
        }
        if self.playlist_syncing {
            self.toast_info("Playlist sync is already running");
            return;
        }
        let Some(local) = self.library.playlists.get(index).cloned() else {
            return;
        };
        let mut claimed: HashSet<String> = self
            .library
            .playlists
            .iter()
            .filter(|p| p.id != local.id)
            .filter_map(|p| {
                p.youtube_id
                    .as_deref()
                    .and_then(store::normalize_youtube_playlist_id)
            })
            .collect();
        let remotes = self.account_playlists.clone();
        self.playlist_syncing = true;
        let (epoch, tx) = (self.account_epoch, self.tx.clone());
        std::thread::spawn(move || {
            let result = services::playlist_sync::sync_playlist(
                &local,
                remotes.as_deref().filter(|r| !r.is_empty()),
                &mut claimed,
            )
            .map_err(err);
            let _ = tx.send(Event::PlaylistSynced(epoch, result));
        });
    }
    /// Sync all eligible local playlists with YouTube Music off the GUI thread.
    fn sync_all_local_playlists(&mut self) {
        if self.account.is_none() {
            self.toast_info("Sign in to YouTube Music to sync playlists");
            return;
        }
        if self.playlist_syncing {
            self.toast_info("Playlist sync is already running");
            return;
        }
        let locals = self.library.playlists.clone();
        if locals.is_empty() {
            return;
        }
        self.playlist_syncing = true;
        let (epoch, tx) = (self.account_epoch, self.tx.clone());
        std::thread::spawn(move || {
            let result = services::playlist_sync::sync_all_playlists(&locals).map_err(err);
            let _ = tx.send(Event::AllPlaylistsSynced(epoch, result));
        });
    }
    /// Propagate a local edit (add, remove, rename) on a linked playlist to YouTube Music.
    fn propagate_linked_playlist(&self, job: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
        if self.account.is_none() {
            return;
        }
        let (epoch, tx) = (self.account_epoch, self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Event::LinkedPlaylistPropagated(epoch, job().map_err(err)));
        });
    }
    /// Apply a sync outcome to the local library, returning whether anything changed.
    fn apply_sync_outcome(
        &mut self,
        outcome: &services::playlist_sync::PlaylistSyncOutcome,
    ) -> bool {
        let mut changed = self
            .library
            .set_playlist_youtube_id(&outcome.local_id, Some(&outcome.youtube_id));
        if let Some(idx) = self.library.playlist_index_by_id(&outcome.local_id) {
            for track in &outcome.added_tracks {
                changed |= self.library.add_to_playlist(idx, track.clone());
            }
            if let Some(remote_name) = &outcome.remote_name {
                if self.library.rename_playlist(idx, remote_name).is_ok() {
                    changed = true;
                }
            }
        }
        changed
    }
    fn playlist_synced(
        &mut self,
        result: Result<services::playlist_sync::PlaylistSyncOutcome, String>,
    ) {
        self.playlist_syncing = false;
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(e) => {
                if e == services::SIGN_IN_EXPIRED {
                    self.toast_warning(e);
                } else {
                    self.toast_error(format!("Playlist sync failed: {e}"));
                }
                return;
            }
        };
        if self.apply_sync_outcome(&outcome) {
            self.save();
        }
        self.toast_success(services::playlist_sync::format_outcome(&outcome));
        self.load_account_playlists();
    }
    fn all_playlists_synced(
        &mut self,
        result: Result<services::playlist_sync::SyncAllOutcome, String>,
    ) {
        self.playlist_syncing = false;
        let all = match result {
            Ok(all) => all,
            Err(e) => {
                if e == services::SIGN_IN_EXPIRED {
                    self.toast_warning(e);
                } else {
                    self.toast_error(format!("Playlist sync failed: {e}"));
                }
                return;
            }
        };
        let mut changed = false;
        let mut pushed = 0usize;
        let mut pulled = 0usize;
        for outcome in &all.synced {
            changed |= self.apply_sync_outcome(outcome);
            pushed += outcome.pushed;
            pulled += outcome.pulled;
        }
        if changed {
            self.save();
        }
        if !all.synced.is_empty() {
            self.load_account_playlists();
        }
        if all.synced.is_empty() && all.errors.is_empty() {
            self.toast_info(if all.skipped_playlists > 0 {
                "No local playlists with YouTube songs to sync"
            } else {
                "No local playlists to sync"
            });
            return;
        }
        let mut summary = format!(
            "Synced {} playlist{}",
            all.synced.len(),
            if all.synced.len() == 1 { "" } else { "s" }
        );
        if pushed > 0 || pulled > 0 {
            summary.push_str(&format!(" ({pushed} pushed, {pulled} pulled)"));
        }
        if !all.errors.is_empty() {
            summary.push_str(&format!(", {} failed", all.errors.len()));
            self.toast_warning(summary);
        } else {
            self.toast_success(summary);
        }
    }
    /// Account playlist `id`'s entry for `video_id` one step up or down, in the saved playlist.
    fn move_account_entry(&mut self, id: String, video_id: String, up: bool) {
        self.edit_account_playlist(move || {
            let mut all = services::playlist_all(&format!("VL{id}"))?;
            let from = all
                .tracks
                .iter()
                .position(|t| t.id == video_id)
                .ok_or_else(|| anyhow::anyhow!("That song is no longer in the playlist"))?;
            let to = step_target(all.tracks.len(), from, up).ok_or_else(|| {
                anyhow::anyhow!(if up {
                    "Already at the top"
                } else {
                    "Already at the bottom"
                })
            })?;
            let current = set_id_order(&all.tracks, &all.set_ids)
                .ok_or_else(|| anyhow::anyhow!("This playlist can't be reordered"))?;
            let target = moved(&current, from, to);
            services::reorder_playlist(&id, &current, &target)?;
            all.tracks = moved(&all.tracks, from, to);
            Ok(PlaylistEdit::Reordered(Box::new(all)))
        });
    }
    /// Run `action` over a playlist's tracks. `browse_id` is set when `tracks` is only the first
    /// page, so the whole playlist is fetched first, off the GUI thread.
    fn bulk(
        &mut self,
        action: PlaylistBulk,
        origin: &str,
        tracks: Vec<Track>,
        browse_id: Option<String>,
    ) {
        let Some(id) = browse_id else {
            self.apply_bulk(action, tracks, origin);
            return;
        };
        if self.bulk_loading {
            return;
        }
        self.bulk_loading = true;
        self.bulk_request += 1;
        let (request, played) = (self.bulk_request, self.play_request);
        let (tx, origin) = (self.tx.clone(), origin.to_owned());
        std::thread::spawn(move || {
            let r = services::playlist_all(&id).map(|c| c.tracks).map_err(err);
            let _ = tx.send(Event::BulkTracks(request, played, action, origin, r));
        });
    }
    fn apply_bulk(&mut self, action: PlaylistBulk, mut tracks: Vec<Track>, origin: &str) {
        if tracks.is_empty() {
            self.toast_info("This playlist is empty");
            return;
        }
        match action {
            PlaylistBulk::Play => self.start_tracks(tracks, 0, origin),
            PlaylistBulk::Shuffle => {
                tracks.shuffle(&mut rand::rng());
                self.start_tracks(tracks, 0, origin);
            }
            PlaylistBulk::Queue => {
                self.toast_success(format!("Added {} songs to the queue", tracks.len()));
                self.library.queue.extend(tracks);
                self.save();
            }
            PlaylistBulk::Download => {
                tracks.retain(is_youtube_track);
                if tracks.is_empty() {
                    self.toast_info("None of these songs can be downloaded");
                    return;
                }
                let n = tracks.len();
                for t in tracks {
                    self.download(t);
                }
                self.toast_success(format!("Downloading {n} songs"));
            }
        }
    }
    /// Play, Shuffle, Add to queue and Download all for a playlist page.
    fn bulk_buttons(
        &mut self,
        ui: &mut egui::Ui,
        origin: &str,
        tracks: &[Track],
        browse_id: Option<String>,
    ) {
        let enabled = !tracks.is_empty() && !self.bulk_loading;
        for (icon, label, action) in [
            (Icon::Play, "Play", PlaylistBulk::Play),
            (Icon::Shuffle, "Shuffle", PlaylistBulk::Shuffle),
            (Icon::AddToQueue, "Add to queue", PlaylistBulk::Queue),
            (Icon::Download, "Download all", PlaylistBulk::Download),
        ] {
            if icon_action(ui, enabled, icon, label).clicked() {
                self.bulk(action, origin, tracks.to_vec(), browse_id.clone());
            }
        }
        if self.bulk_loading {
            ui.spinner();
        }
    }
    /// A local playlist removed: forget it in the history and leave its page.
    fn local_playlist_deleted(&mut self) {
        self.nav.retain(|p| !matches!(p, Page::Playlist(_)));
        if matches!(self.page, Page::Playlist(_)) {
            self.page = Page::Library;
        }
    }
    /// Like and Dislike for a signed-in account's YouTube song (upstream `DesktopSongMenu`).
    fn rating_menu(&mut self, ui: &mut egui::Ui, track: &Track) {
        if self.account.is_none() || !is_youtube_track(track) {
            return;
        }
        self.ensure_liked_songs();
        let rating = self.rating_of(track).unwrap_or_default();
        let like = if rating == LikeStatus::Like {
            "Remove from liked"
        } else {
            "Like"
        };
        let dislike = if rating == LikeStatus::Dislike {
            "Remove dislike"
        } else {
            "Dislike"
        };
        let heart = if rating == LikeStatus::Like {
            Icon::HeartFill
        } else {
            Icon::Heart
        };
        for (icon, label, target) in [
            (heart, like, LikeStatus::Like),
            (Icon::Dislike, dislike, LikeStatus::Dislike),
        ] {
            if sheet_menu::menu_row(ui, icon, label, None, true) {
                self.rate_track(track.clone(), toggled_rating(rating, target));
                ui.close();
            }
        }
    }
    /// "Add to playlist", which opens the dialog that holds the choices.
    fn playlist_menu(&mut self, ui: &mut egui::Ui, track: &Track) {
        if sheet_menu::menu_row(ui, Icon::Playlist, "Add to playlist", None, true) {
            self.open_playlist_dialog(PlaylistDialog::AddTo {
                track: track.clone(),
            });
            ui.close();
        }
    }
    /// Entries that act on the playlist the row is in: remove and move.
    fn playlist_row_menu(&mut self, ui: &mut egui::Ui, track: &Track) {
        let owned = self
            .collection
            .as_ref()
            .filter(|c| matches!(self.page, Page::Collection(_)) && c.editable)
            .and_then(|c| {
                let position = c.tracks.iter().position(|t| t.id == track.id)?;
                let has_next = position + 1 < c.tracks.len() || c.continuation.is_some();
                Some((
                    c.playlist_id.clone()?,
                    c.set_ids.get(&track.id)?.clone(),
                    position > 0,
                    has_next,
                ))
            });
        if let Some((id, set_id, has_previous, has_next)) = owned {
            sheet_menu::separator(ui);
            if sheet_menu::menu_row(ui, Icon::Trash, "Remove from this playlist", None, true) {
                let video_id = track.id.clone();
                let id = id.clone();
                self.edit_account_playlist(move || {
                    services::remove_from_playlist(&id, &video_id, &set_id)?;
                    Ok(PlaylistEdit::Removed { id, video_id })
                });
                ui.close();
            }
            for (icon, label, enabled, up) in [
                (Icon::ArrowUp, "Move up", has_previous, true),
                (Icon::ArrowDown, "Move down", has_next, false),
            ] {
                if sheet_menu::menu_row(ui, icon, label, None, enabled && !self.playlist_busy) {
                    self.move_account_entry(id.clone(), track.id.clone(), up);
                    ui.close();
                }
            }
        }
        if let Page::Playlist(i) = self.page {
            let Some(p) = self.library.playlists.get(i) else {
                return;
            };
            let len = p.tracks.len();
            let Some(position) = p.tracks.iter().position(|t| t.key() == track.key()) else {
                return;
            };
            let mut changed = false;
            sheet_menu::separator(ui);
            for (icon, label, target) in [
                (Icon::ArrowUp, "Move up", step_target(len, position, true)),
                (
                    Icon::ArrowDown,
                    "Move down",
                    step_target(len, position, false),
                ),
            ] {
                if sheet_menu::menu_row(ui, icon, label, None, target.is_some()) {
                    if let Some(to) = target {
                        changed |= self.library.move_in_playlist(i, position, to);
                    }
                    ui.close();
                }
            }
            if sheet_menu::menu_row(ui, Icon::Trash, "Remove from playlist", None, true) {
                let linked_yt = self
                    .library
                    .playlists
                    .get(i)
                    .and_then(|p| p.youtube_id.clone());
                let removed = self.library.remove_from_playlist(i, track.key());
                changed |= removed;
                if removed {
                    if let Some(yt_id) = linked_yt.filter(|_| is_youtube_track(track)) {
                        let video_id = track.id.clone();
                        self.propagate_linked_playlist(move || {
                            services::playlist_sync::remove_video_by_id(&yt_id, &video_id)
                                .map(|_| ())
                        });
                    }
                }
                ui.close();
            }
            if changed {
                self.save();
            }
        }
    }
    /// The signed-in account's playlists, as cards on the Library page.
    fn account_playlists_view(&mut self, ui: &mut egui::Ui) {
        if self.account.is_none() {
            ui.label(
                RichText::new("Sign in to YouTube Music to see and edit your playlists.")
                    .color(MUTED),
            );
            return;
        }
        if self.account_playlists.is_none() && !self.account_playlists_loading {
            self.load_account_playlists();
        }
        ui.horizontal(|ui| {
            ui.label(heading("YouTube playlists", 20.0));
            ui.add_space(8.0);
            if icon_action(ui, !self.playlist_busy, Icon::Plus, "New playlist").clicked() {
                self.open_playlist_dialog(PlaylistDialog::Create {
                    name: String::new(),
                    privacy: "PRIVATE".into(),
                    seed: None,
                });
            }
            if icon_action(
                ui,
                !self.account_playlists_loading,
                Icon::Refresh,
                "Refresh playlists",
            )
            .clicked()
            {
                self.load_account_playlists();
            }
            if self.account_playlists_loading || self.playlist_busy {
                ui.spinner();
            }
        });
        ui.add_space(10.0);
        let Some(list) = self.account_playlists.clone() else {
            return;
        };
        if let Some(e) = self.account_playlists_error.clone() {
            ui.label("Could not load your YouTube playlists.");
            ui.label(RichText::new(e).color(MUTED));
            if ui.button("Retry").clicked() {
                self.load_account_playlists();
            }
            return;
        }
        if list.is_empty() {
            // A reload (Retry, Refresh) is not an answer yet; the spinner above says it runs.
            if !self.account_playlists_loading {
                ui.label(RichText::new("No playlists in your library yet").color(MUTED));
            }
            return;
        }
        let mut open = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(16.0, 16.0);
            for (i, p) in list.iter().enumerate() {
                ui.push_id(("account-playlist", i), |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::new(160.0, 212.0), egui::Sense::click());
                    let art = Rect::from_min_size(rect.min, Vec2::splat(160.0));
                    draw_image(ui, &p.thumbnail, art, None);
                    if response.hovered() {
                        ui.painter()
                            .rect_filled(art, 8.0, Color32::from_black_alpha(40));
                    }
                    fit_text(
                        ui.painter(),
                        Pos2::new(rect.left(), art.bottom() + 16.0),
                        egui::Align2::LEFT_CENTER,
                        &p.title,
                        FontId::new(14.0, egui::FontFamily::Name("bold".into())),
                        WHITE,
                        rect.width(),
                    );
                    fit_text(
                        ui.painter(),
                        Pos2::new(rect.left(), art.bottom() + 36.0),
                        egui::Align2::LEFT_CENTER,
                        &p.subtitle,
                        FontId::proportional(12.5),
                        MUTED,
                        rect.width(),
                    );
                    if response.clicked() {
                        open = Some(p.clone());
                    }
                });
            }
        });
        if let Some(p) = open {
            self.open_item(p);
        }
    }
    /// The playlist dialogs: add a track, create, rename, describe and confirm-delete.
    fn playlist_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.playlist_dialog.take() else {
            return;
        };
        let busy = self.playlist_busy;
        let signed_in = self.account.is_some();
        let account = self.account_playlists.clone();
        let account_error = self.account_playlists_error.is_some();
        let account_loading = self.account_playlists_loading;
        let mut retry_account = false;
        let locals: Vec<(String, usize)> = self
            .library
            .playlists
            .iter()
            .map(|p| (p.name.clone(), p.tracks.len()))
            .collect();
        let error = self.playlist_error.clone();
        let title = match &dialog {
            PlaylistDialog::AddTo { .. } => "Add to playlist",
            PlaylistDialog::Create { .. } => "New playlist",
            PlaylistDialog::Rename { .. } | PlaylistDialog::RenameLocal { .. } => "Rename playlist",
            PlaylistDialog::Description { .. } => "Edit description",
            PlaylistDialog::Delete { .. } | PlaylistDialog::DeleteLocal { .. } => "Delete playlist",
        };
        let mut act = DialogAct::None;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .frame(widgets::dialog_card())
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(340.0);
                match &mut dialog {
                    PlaylistDialog::AddTo { track } => {
                        let who = if track.artist.is_empty() {
                            track.title.clone()
                        } else {
                            format!("{} — {}", track.title, track.artist)
                        };
                        ui.label(RichText::new(who).color(MUTED));
                    }
                    PlaylistDialog::Create { seed, .. } => {
                        let to_account =
                            create_target(signed_in, seed.as_ref()) == CreateTarget::Account;
                        ui.label(
                            RichText::new(if to_account {
                                "Saved to your YouTube Music account"
                            } else {
                                "Saved on this computer"
                            })
                            .color(MUTED),
                        );
                    }
                    PlaylistDialog::Rename { current, .. }
                    | PlaylistDialog::RenameLocal { current, .. } => {
                        ui.label(RichText::new(current.as_str()).color(MUTED));
                    }
                    PlaylistDialog::Delete { title, .. } => {
                        ui.label(format!(
                            "“{title}” will be removed from your YouTube Music account, on every device. The songs in it are not deleted."
                        ));
                    }
                    PlaylistDialog::DeleteLocal { title, .. } => {
                        ui.label(format!(
                            "“{title}” will be removed from this computer. The songs in it are not deleted."
                        ));
                    }
                    PlaylistDialog::Description { .. } => {}
                }
                if !error.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(&error).color(ERROR));
                }
                ui.add_space(6.0);
                match &mut dialog {
                    PlaylistDialog::AddTo { track } => {
                        if ui
                            .add_enabled_ui(!busy, |ui| {
                                widgets::action(ui, widgets::Action::Secondary, "+  New playlist")
                            })
                            .inner
                            .clicked()
                        {
                            act = DialogAct::New(track.clone());
                        }
                        let can_use_account = signed_in && is_youtube_track(track);
                        if signed_in && !can_use_account {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("This track is not from YouTube Music, so it can only go in a playlist kept here.")
                                    .size(12.5)
                                    .color(MUTED),
                            );
                        }
                        if can_use_account && account_error {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Could not load your YouTube playlists.")
                                    .size(12.5)
                                    .color(MUTED),
                            );
                            if ui.small_button("Retry").clicked() {
                                retry_account = true;
                            }
                        }
                        let items: Vec<(String, String, String)> = if can_use_account {
                            account
                                .iter()
                                .flatten()
                                .filter_map(|p| {
                                    let id = p.browse_id.as_deref()?.strip_prefix("VL")?;
                                    Some((id.to_owned(), p.title.clone(), p.subtitle.clone()))
                                })
                                .collect()
                        } else {
                            vec![]
                        };
                        ui.add_space(4.0);
                        if items.is_empty() && locals.is_empty() {
                            if can_use_account && (account.is_none() || account_loading) {
                                ui.spinner();
                            } else if !(can_use_account && account_error) {
                                ui.label(
                                    RichText::new(if !signed_in {
                                        "No playlists on this computer yet. Sign in to see the ones on your account."
                                    } else if !can_use_account {
                                        "No playlists on this computer yet. Make one and this track goes straight into it."
                                    } else {
                                        "No playlists yet. Make one and this song goes straight into it."
                                    })
                                    .size(12.5)
                                    .color(MUTED),
                                );
                            }
                        } else {
                            egui::ScrollArea::vertical()
                                .max_height(320.0)
                                .show(ui, |ui| {
                                    let width = ui.available_width();
                                    let entry = |ui: &mut egui::Ui, name: &str, sub: &str| {
                                        let clicked = ui
                                            .add_enabled(
                                                !busy,
                                                egui::Button::new(truncate(name, 44))
                                                    .min_size(Vec2::new(width, 0.0)),
                                            )
                                            .clicked();
                                        ui.label(RichText::new(sub).size(12.0).color(MUTED));
                                        clicked
                                    };
                                    if !items.is_empty() {
                                        section_heading(ui, "On your account");
                                        for (id, name, sub) in &items {
                                            if entry(ui, name, sub) {
                                                act = DialogAct::PickAccount(
                                                    id.clone(),
                                                    track.clone(),
                                                );
                                            }
                                        }
                                    }
                                    if !locals.is_empty() {
                                        section_heading(ui, "On this computer");
                                        for (i, (name, count)) in locals.iter().enumerate() {
                                            if entry(ui, name, &format!("{count} songs")) {
                                                act = DialogAct::PickLocal(i, track.clone());
                                            }
                                        }
                                    }
                                });
                        }
                    }
                    PlaylistDialog::Create {
                        name,
                        privacy,
                        seed,
                    } => {
                        let r = ui.add(
                            egui::TextEdit::singleline(name).margin(TEXT_MARGIN)
                                .hint_text("Playlist name")
                                .desired_width(f32::INFINITY),
                        );
                        r.request_focus();
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            act = DialogAct::Submit;
                        }
                        if create_target(signed_in, seed.as_ref()) == CreateTarget::Account {
                            section_heading(ui, "Who can see it");
                            ui.horizontal(|ui| {
                                for (value, label) in services::PLAYLIST_PRIVACY {
                                    ui.radio_value(privacy, value.to_owned(), label);
                                }
                            });
                        }
                        if let Some(t) = seed {
                            ui.label(
                                RichText::new(format!("Starts with “{}”", t.title)).color(MUTED),
                            );
                        }
                    }
                    PlaylistDialog::Rename { name, .. }
                    | PlaylistDialog::RenameLocal { name, .. } => {
                        let r =
                            ui.add(egui::TextEdit::singleline(name).margin(TEXT_MARGIN).desired_width(f32::INFINITY));
                        r.request_focus();
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            act = DialogAct::Submit;
                        }
                    }
                    PlaylistDialog::Description { text, .. } => {
                        ui.add(
                            egui::TextEdit::multiline(text).margin(TEXT_MARGIN)
                                .hint_text("Description")
                                .desired_rows(4)
                                .desired_width(f32::INFINITY),
                        )
                        .request_focus();
                    }
                    PlaylistDialog::Delete { .. } | PlaylistDialog::DeleteLocal { .. } => {}
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let confirm = match &dialog {
                        PlaylistDialog::AddTo { .. } => None,
                        PlaylistDialog::Create { name, .. } => {
                            Some(("Create playlist", !name.trim().is_empty()))
                        }
                        PlaylistDialog::Rename { name, current, .. }
                        | PlaylistDialog::RenameLocal { name, current, .. } => Some((
                            "Rename",
                            !name.trim().is_empty() && name.trim() != current.trim(),
                        )),
                        PlaylistDialog::Description { .. } => Some(("Save", true)),
                        PlaylistDialog::Delete { .. } | PlaylistDialog::DeleteLocal { .. } => {
                            Some(("Delete", true))
                        }
                    };
                    if let Some((label, enabled)) = confirm {
                        let kind = if matches!(
                            dialog,
                            PlaylistDialog::Delete { .. } | PlaylistDialog::DeleteLocal { .. }
                        ) {
                            widgets::Action::Danger
                        } else {
                            widgets::Action::Primary
                        };
                        if ui
                            .add_enabled_ui(enabled && !busy, |ui| widgets::action(ui, kind, label))
                            .inner
                            .clicked()
                        {
                            act = DialogAct::Submit;
                        }
                    }
                    if let PlaylistDialog::Create {
                        seed: Some(track), ..
                    } = &dialog
                    {
                        if widgets::action(ui, widgets::Action::Ghost, "Back").clicked() {
                            act = DialogAct::Back(track.clone());
                        }
                    }
                    let close = if matches!(dialog, PlaylistDialog::AddTo { .. }) {
                        "Close"
                    } else {
                        "Cancel"
                    };
                    if widgets::action(ui, widgets::Action::Ghost, close).clicked() {
                        act = DialogAct::Cancel;
                    }
                    if busy {
                        ui.spinner();
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            act = DialogAct::Cancel;
        }
        if retry_account {
            self.load_account_playlists();
        }
        match act {
            DialogAct::None => {}
            DialogAct::Cancel => {
                self.playlist_pending = false;
                self.playlist_error.clear();
                return;
            }
            DialogAct::Back(track) => {
                self.playlist_error.clear();
                dialog = PlaylistDialog::AddTo { track };
            }
            DialogAct::New(track) => {
                self.playlist_error.clear();
                dialog = PlaylistDialog::Create {
                    name: String::new(),
                    privacy: "PRIVATE".into(),
                    seed: Some(track),
                };
            }
            DialogAct::PickAccount(id, track) => {
                self.dialog_account_job(move || {
                    let set_id = services::add_to_playlist(&id, &track.id)?;
                    Ok(PlaylistEdit::Added { id, track, set_id })
                });
            }
            DialogAct::PickLocal(index, track) => {
                if let Some((name, linked_yt)) = self
                    .library
                    .playlists
                    .get(index)
                    .map(|p| (p.name.clone(), p.youtube_id.clone()))
                {
                    let yt_video = is_youtube_track(&track).then(|| track.id.clone());
                    if self.library.add_to_playlist(index, track) {
                        self.toast_success(format!("Added to {name}"));
                        self.save();
                        if let (Some(yt_id), Some(video_id)) = (linked_yt, yt_video) {
                            self.propagate_linked_playlist(move || {
                                services::add_to_playlist(&yt_id, &video_id).map(|_| ())
                            });
                        }
                    } else {
                        self.toast_info(format!("Already in {name}"));
                    }
                }
                return;
            }
            DialogAct::Submit => match self.submit_playlist_dialog(dialog) {
                Some(keep) => dialog = keep,
                None => return,
            },
        }
        self.playlist_dialog = Some(dialog);
    }
    /// The dialog's confirm action. `Some` keeps it open (a failure, or an account change that is
    /// still running); `None` closes it.
    fn submit_playlist_dialog(&mut self, dialog: PlaylistDialog) -> Option<PlaylistDialog> {
        match dialog {
            PlaylistDialog::AddTo { .. } => Some(dialog),
            PlaylistDialog::Create {
                name,
                privacy,
                seed,
            } => {
                if name.trim().is_empty() {
                    self.playlist_error = "A playlist needs a name".into();
                } else if create_target(self.account.is_some(), seed.as_ref())
                    == CreateTarget::Account
                {
                    let (n, p, s) = (name.clone(), privacy.clone(), seed.clone());
                    self.dialog_account_job(move || {
                        let seeds: Vec<String> = s.iter().map(|t| t.id.clone()).collect();
                        services::create_playlist(&n, &p, &seeds)?;
                        Ok(PlaylistEdit::Created {
                            title: n.trim().to_owned(),
                            seeded: !seeds.is_empty(),
                        })
                    });
                } else {
                    match self.library.create_playlist(&name, seed.clone()) {
                        Ok(index) => {
                            self.save();
                            self.toast_success(format!("Created “{}”", name.trim()));
                            self.navigate(Page::Playlist(index));
                            return None;
                        }
                        Err(e) => self.playlist_error = format!("{e:#}"),
                    }
                }
                Some(PlaylistDialog::Create {
                    name,
                    privacy,
                    seed,
                })
            }
            PlaylistDialog::Rename { id, name, current } => {
                let (i, n) = (id.clone(), name.clone());
                self.dialog_account_job(move || {
                    services::rename_playlist(&i, &n)?;
                    Ok(PlaylistEdit::Renamed {
                        id: i,
                        name: n.trim().to_owned(),
                    })
                });
                Some(PlaylistDialog::Rename { id, name, current })
            }
            PlaylistDialog::RenameLocal {
                index,
                name,
                current,
            } => {
                let linked_yt = self
                    .library
                    .playlists
                    .get(index)
                    .and_then(|p| p.youtube_id.clone());
                match self.library.rename_playlist(index, &name) {
                    Ok(()) => {
                        let clean_name = name.trim().to_owned();
                        self.save();
                        self.toast_success(format!("Renamed to “{clean_name}”"));
                        if let Some(yt_id) = linked_yt {
                            self.propagate_linked_playlist(move || {
                                services::rename_playlist(&yt_id, &clean_name)
                            });
                        }
                        None
                    }
                    Err(e) => {
                        self.playlist_error = format!("{e:#}");
                        Some(PlaylistDialog::RenameLocal {
                            index,
                            name,
                            current,
                        })
                    }
                }
            }
            PlaylistDialog::Description { id, text } => {
                let (i, t) = (id.clone(), text.clone());
                self.dialog_account_job(move || {
                    services::set_playlist_description(&i, &t)?;
                    Ok(PlaylistEdit::Described {
                        id: i,
                        description: t,
                    })
                });
                Some(PlaylistDialog::Description { id, text })
            }
            PlaylistDialog::Delete { id, title } => {
                let i = id.clone();
                self.dialog_account_job(move || {
                    services::delete_playlist(&i)?;
                    Ok(PlaylistEdit::Deleted { id: i })
                });
                Some(PlaylistDialog::Delete { id, title })
            }
            PlaylistDialog::DeleteLocal { index, title } => {
                if self.library.delete_playlist(index).is_some() {
                    self.local_playlist_deleted();
                    self.save();
                    self.toast_success(format!("Deleted “{title}”"));
                }
                None
            }
        }
    }
    /// Tray menu actions, its labels, and close-to-tray.
    fn tray_step(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        {
            if crate::tray::take_show_request() {
                if let Some(hwnd) = self.hwnd {
                    crate::tray::restore_window(hwnd);
                }
                let files = crate::tray::take_open_files(&self.path);
                self.open_files(files);
            }
            let Some(tray) = self.tray.as_mut() else {
                return;
            };
            let playing = !self.status.paused && !self.status.ended;
            tray.update(
                self.current
                    .as_ref()
                    .map(|t| (t.title.as_str(), t.artist.as_str())),
                playing,
            );
            for action in tray.poll() {
                match action {
                    crate::tray::TrayAction::Toggle => self.toggle(),
                    crate::tray::TrayAction::Next => self.skip_next(),
                    crate::tray::TrayAction::Previous => self.previous(),
                    crate::tray::TrayAction::Open => {
                        if let Some(hwnd) = self.hwnd {
                            crate::tray::restore_window(hwnd);
                        }
                    }
                    crate::tray::TrayAction::Settings => {
                        if let Some(hwnd) = self.hwnd {
                            crate::tray::restore_window(hwnd);
                        }
                        self.expanded = false;
                        self.settings_open = true;
                    }
                    crate::tray::TrayAction::Quit => {
                        self.quitting = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
            if self.library.close_to_tray
                && !self.quitting
                && ctx.input(|i| i.viewport().close_requested())
            {
                // Playback carries on; the tray icon or its Open item brings the window back.
                if let Some(hwnd) = self.hwnd {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    crate::tray::hide_window(hwnd);
                }
            }
        }
        #[cfg(not(windows))]
        let _ = ctx;
    }
    /// Ctrl+K: open the search palette, or close it if it is already open.
    fn toggle_palette(&mut self) {
        if self.palette_open {
            self.palette_open = false;
            return;
        }
        self.palette_open = true;
        self.palette_focus = true;
        self.palette_query.clear();
        self.palette_suggestions.clear();
        self.palette_selected = None;
        self.palette_edited = None;
        self.palette_asked.clear();
        self.palette_loading = false;
        // Anything still in flight for an earlier query is now stale.
        self.palette_request += 1;
    }
    /// Search for `text` from the palette, as if typed into the search box.
    fn palette_submit(&mut self, text: String) {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.palette_open = false;
        self.query = text;
        self.search();
    }
    /// Suggestions follow typing after a short pause, so a fast typist sends one request per
    /// pause rather than one per letter.
    fn palette_debounce(&mut self, ctx: &egui::Context) {
        const PAUSE: Duration = Duration::from_millis(250);
        let Some(edited) = self.palette_edited else {
            return;
        };
        let waited = edited.elapsed();
        if waited < PAUSE {
            ctx.request_repaint_after(PAUSE - waited);
            return;
        }
        self.palette_edited = None;
        let query = self.palette_query.trim().to_owned();
        if query == self.palette_asked {
            return;
        }
        self.palette_asked = query.clone();
        self.palette_request += 1;
        if query.is_empty() {
            self.palette_suggestions.clear();
            self.palette_loading = false;
            return;
        }
        self.palette_loading = true;
        let (id, tx) = (self.palette_request, self.tx.clone());
        std::thread::spawn(move || {
            let result = services::search_suggestions(&query).map_err(err);
            let _ = tx.send(Event::Suggestions(id, query, result));
        });
    }
    /// The palette itself: a centred modal holding only the search field and the suggestions
    /// under it. Up/Down choose a suggestion, Enter searches (the chosen one, else what is typed),
    /// and Escape or a click outside closes it.
    fn palette(&mut self, ctx: &egui::Context) {
        if !self.palette_open {
            return;
        }
        self.palette_debounce(ctx);
        let len = self.palette_suggestions.len();
        let (down, up, enter) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        });
        if down && len > 0 {
            self.palette_selected = Some(self.palette_selected.map_or(0, |i| (i + 1).min(len - 1)));
        }
        if up {
            self.palette_selected = self.palette_selected.and_then(|i| i.checked_sub(1));
        }
        let mut submit = None;
        if enter {
            submit = Some(
                self.palette_selected
                    .and_then(|i| self.palette_suggestions.get(i).cloned())
                    .unwrap_or_else(|| self.palette_query.clone()),
            );
        }
        let modal = egui::Modal::new(egui::Id::unique("global-search"))
            .backdrop_color(Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                ui.set_width(560.0);
                egui::Frame::new()
                    .fill(Color32::from_rgb(30, 32, 28))
                    .stroke(Stroke::new(1.0_f32, Color32::from_gray(58)))
                    .corner_radius(14.0)
                    .inner_margin(egui::Margin::symmetric(16, 14))
                    .show(ui, |ui| {
                        let mut picked = None;
                        ui.horizontal(|ui| {
                            // The icon shares its centre line with the suggestion icons below, and
                            // the text starts where their text starts.
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.add_space(8.0);
                            let (r, _) =
                                ui.allocate_exact_size(Vec2::splat(20.0), egui::Sense::hover());
                            widgets::paint(
                                ui.painter(),
                                Icon::Search,
                                r.translate(Vec2::new(0.0, 2.0)),
                                MUTED,
                            );
                            let field = ui.add(
                                egui::TextEdit::singleline(&mut self.palette_query)
                                    .id(egui::Id::unique("palette-input"))
                                    .hint_text(RichText::new("Search YouTube Music").size(18.0).color(MUTED))
                                    .font(FontId::proportional(18.0))
                                    .frame(bare_text_frame())
                                    .margin(egui::Margin {
                                        left: 0,
                                        right: 4,
                                        top: 2,
                                        bottom: 2,
                                    })
                                    .desired_width(f32::INFINITY),
                            );
                            if self.palette_focus {
                                field.request_focus();
                                self.palette_focus = false;
                            }
                            if field.changed() {
                                self.palette_edited = Some(Instant::now());
                                self.palette_selected = None;
                            }
                        });
                        ui.add_space(10.0);
                        if self.palette_query.trim().is_empty() {
                            ui.label(
                                RichText::new(
                                    "Type to search · ↑ ↓ to choose · Enter to search · Esc to close",
                                )
                                .color(MUTED)
                                .size(12.0),
                            );
                        } else if self.palette_loading && self.palette_suggestions.is_empty() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new("Finding suggestions…").color(MUTED));
                            });
                        }
                        for (i, suggestion) in self.palette_suggestions.iter().enumerate() {
                            let (rect, response) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 34.0),
                                egui::Sense::click(),
                            );
                            response.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::Role::ListItem, true, suggestion)
                            });
                            let lit = self.palette_selected == Some(i) || response.hovered();
                            if lit {
                                ui.painter()
                                    .rect_filled(rect, 8.0, widgets::white_alpha(14));
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let icon = Rect::from_min_size(rect.min + Vec2::new(10.0, 9.0), Vec2::splat(16.0));
                            widgets::paint(ui.painter(), Icon::Search, icon, MUTED);
                            ui.painter().text(
                                Pos2::new(rect.left() + 38.0, rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                truncate(suggestion, 60),
                                FontId::proportional(15.0),
                                if lit { WHITE } else { Color32::from_gray(200) },
                            );
                            if response.clicked() {
                                picked = Some(suggestion.clone());
                            }
                        }
                        picked
                    })
                    .inner
            });
        let close = modal.should_close();
        if submit.is_none() {
            submit = modal.inner;
        }
        if let Some(text) = submit {
            self.palette_submit(text);
        } else if close {
            self.palette_open = false;
        }
    }
    fn cancel_download(&mut self, key: &str) {
        if let Some(i) = self.downloads.iter().position(|d| d.track.key() == key) {
            // A running worker sees the flag, kills yt-dlp and reports back; either way the row
            // leaves now, as upstream: a cancelled download needs no reminder.
            self.downloads[i].cancel.store(true, Ordering::SeqCst);
            self.downloads.remove(i);
        }
        self.pump_downloads();
    }
    /// Opens the sign-in dialog (Meiro `openSignIn`).
    fn open_sign_in(&mut self) {
        if self.sign_in.open {
            return;
        }
        self.sign_in = SignIn {
            open: true,
            ..Default::default()
        };
    }
    /// Closes the dialog and stops what it started; a session that check was about to save is
    /// not kept (Meiro `dismissSignIn`).
    fn dismiss_sign_in(&mut self) {
        if self.sign_in.busy {
            self.sign_in.cancel.store(true, Ordering::SeqCst);
            auth::cancel_sign_in();
        }
        self.account_request += 1;
        self.sign_in = SignIn::default();
    }
    /// Whether a click outside the sign-in dialog may close it: not while a sign-in runs, the
    /// browser window waits, or imported accounts wait to be chosen. Cancel and Esc still close.
    fn sign_in_closes_on_backdrop(&self) -> bool {
        !(self.sign_in.busy || self.sign_in.in_window || self.sign_in.accounts.is_some())
    }
    /// Starts one sign-in task; its outcome comes back as `Event::SignedIn`.
    fn start_sign_in(
        &mut self,
        job: impl FnOnce(&AtomicBool, u64) -> anyhow::Result<Account> + Send + 'static,
    ) {
        self.account_request += 1;
        let request = self.account_request;
        self.sign_in.busy = true;
        self.sign_in.err.clear();
        self.sign_in.import_failed.clear();
        self.sign_in.cancel = Arc::new(AtomicBool::new(false));
        let (cancel, tx) = (self.sign_in.cancel.clone(), self.tx.clone());
        let generation = auth::generation();
        std::thread::spawn(move || {
            let _ = tx.send(Event::SignedIn(
                request,
                job(&cancel, generation).map_err(err),
            ));
        });
    }
    /// The user signs in in a browser window of YTDugem's own (Meiro `windowSignIn`).
    fn window_sign_in(&mut self) {
        if self.sign_in.busy {
            return;
        }
        self.sign_in.in_window = true;
        self.start_sign_in(|cancel, generation| {
            let cookie = auth::window_sign_in(cancel)?;
            auth::sign_in(&cookie, &auth::Source::default(), generation)
        });
    }
    /// Tries the pasted Cookie header (Meiro `submitSignIn`).
    fn submit_sign_in(&mut self) {
        if self.sign_in.busy {
            return;
        }
        let cookie = match auth::pasted_cookie(&self.sign_in.cookie) {
            Ok(cookie) => cookie,
            Err(e) => {
                self.sign_in.err = e.to_string();
                return;
            }
        };
        self.start_sign_in(move |_, generation| {
            auth::sign_in(&cookie, &auth::Source::default(), generation)
        });
    }
    /// Reads a browser's accounts without choosing or saving one (Meiro `importSignIn`).
    fn import_sign_in(&mut self, browser: &'static str) {
        if self.sign_in.busy {
            return;
        }
        self.account_request += 1;
        let request = self.account_request;
        self.sign_in.busy = true;
        self.sign_in.err.clear();
        self.sign_in.import_failed.clear();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = auth::import_browser(browser).and_then(|cookie| {
                let accounts = auth::sign_in_accounts(&cookie)?;
                Ok((cookie, accounts))
            });
            let _ = tx.send(Event::BrowserImported(
                request,
                browser,
                result.map_err(err),
            ));
        });
    }
    /// Signs in as the account or channel picked from an imported browser session.
    fn pick_account(&mut self, channel: auth::Channel) {
        let cookie = self.sign_in.imported.clone();
        let source = auth::Source {
            account_index: channel.account_index,
            channel: channel.channel_id,
            browser: self.sign_in.source.to_owned(),
            email: channel.email,
        };
        self.start_sign_in(move |_, generation| auth::sign_in(&cookie, &source, generation));
    }
    fn signed_in(&mut self, request: u64, result: Result<Account, String>) {
        let ours = request == self.account_request;
        match result {
            Ok(account) => {
                self.sync_account();
                if ours {
                    self.sign_in = SignIn::default();
                }
                self.toast_success(format!("Signed in as {}", account.name));
            }
            Err(e) if ours => {
                self.sign_in.busy = false;
                self.sign_in.in_window = false;
                if self.sign_in.accounts.is_none() {
                    // A failed import or paste points at pasting instead.
                    self.sign_in.import_failed = self.sign_in.source.to_owned();
                }
                if self.sign_in.open {
                    self.sign_in.err = e;
                } else {
                    // A switch from the account menu has no dialog left to show it.
                    self.toast_error(format!("Could not switch account: {e}"));
                }
            }
            Err(_) => {}
        }
    }
    /// Acts as another of the session's accounts or channels (Meiro `switchChannel`).
    fn switch_channel(&mut self, channel: auth::Channel) {
        self.account_request += 1;
        let request = self.account_request;
        let tx = self.tx.clone();
        self.toast_info(format!("Switching to {}…", channel.label()));
        std::thread::spawn(move || {
            let _ = tx.send(Event::SignedIn(
                request,
                auth::switch_channel(&channel).map_err(err),
            ));
        });
    }
    fn sign_out(&mut self) {
        self.dismiss_sign_in();
        match auth::logout() {
            Ok(()) => {
                self.sync_account();
                self.toast_success("Signed out");
            }
            Err(e) => self.toast_error(format!("Sign out failed: {e:#}")),
        }
    }
    /// Signing out deletes the saved session, and signing back in takes the browser again, so
    /// Sign out asks first.
    fn sign_out_dialog(&mut self, ctx: &egui::Context) {
        if !self.confirm_sign_out {
            return;
        }
        if self.account.is_none() {
            self.confirm_sign_out = false;
            return;
        }
        let name = self.account.as_ref().map_or("", |a| a.name.as_str());
        let text = format!(
            "Sign out of {}? The saved sign-in is deleted from this computer, and you will need to sign in with your browser again.",
            if name.is_empty() { "YouTube Music" } else { name }
        );
        let (mut close, mut confirmed) = (false, false);
        egui::Window::new("Sign out")
            .collapsible(false)
            .resizable(false)
            .frame(widgets::dialog_card())
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.label(text);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    confirmed = widgets::action(ui, widgets::Action::Danger, "Sign out").clicked();
                    close = widgets::action(ui, widgets::Action::Ghost, "Cancel").clicked();
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if confirmed || close {
            self.confirm_sign_out = false;
        }
        if confirmed {
            self.sign_out();
        }
    }
    /// Shows a short result as a toast, as egui-notify draws it: green, blue, yellow or red.
    fn toast_success(&mut self, text: impl Into<String>) {
        self.queue_toast(ToastLevel::Success, text.into(), false);
    }
    fn toast_info(&mut self, text: impl Into<String>) {
        self.queue_toast(ToastLevel::Info, text.into(), false);
    }
    fn toast_warning(&mut self, text: impl Into<String>) {
        self.queue_toast(ToastLevel::Warning, text.into(), false);
    }
    /// A toast that `stays` has no time limit and goes only when its cross is clicked.
    fn queue_toast(&mut self, level: ToastLevel, text: String, stays: bool) {
        self.toast_queue.push(QueuedToast { level, text, stays });
    }
    /// Hands queued toasts to egui-notify and draws them. It lays a caption out on one
    /// line and sizes the toast to it, so the text goes in as a galley already wrapped.
    fn show_toasts(&mut self, ctx: &egui::Context) {
        for queued in self.toast_queue.drain(..) {
            let text = toast_galley(ctx, queued.text);
            let toast = match queued.level {
                ToastLevel::Success => self.toasts.success(text),
                ToastLevel::Warning => self.toasts.warning(text),
                // egui-notify's error icon is the full-width "！", which only CJK fonts have;
                // without one, egui draws an empty box (or, in tests, panics).
                ToastLevel::Error => self.toasts.custom(text, "!".into(), ERROR),
                _ => self.toasts.info(text),
            };
            // egui-notify makes errors without a cross, which left a lasting one unclosable.
            toast.closable(true);
            if queued.stays {
                toast.duration(None);
            }
        }
        self.toasts.show(ctx);
    }
    /// Whether an error toast is due for `text` at `now`, and whether it stays until clicked.
    /// A text already shown within `ERROR_REPEAT_QUIET` is skipped (and its quiet time
    /// restarts), so a failure that repeats every song or every frame shows once.
    fn error_toast_due(&mut self, text: &str, now: Instant) -> Option<bool> {
        self.recent_errors
            .retain(|(_, at)| now.saturating_duration_since(*at) < ERROR_REPEAT_QUIET);
        if let Some((_, at)) = self.recent_errors.iter_mut().find(|(t, _)| t == text) {
            *at = now;
            return None;
        }
        self.recent_errors.push((text.to_owned(), now));
        Some(self.recent_errors.len() <= MAX_STICKY_ERRORS)
    }
    /// Errors stay until clicked away, so none is missed while looking elsewhere; a repeat of
    /// one still showing is dropped, and past `MAX_STICKY_ERRORS` they hide on their own.
    fn toast_error(&mut self, text: impl Into<String>) {
        let text = text.into();
        let Some(sticky) = self.error_toast_due(&text, Instant::now()) else {
            return;
        };
        self.queue_toast(ToastLevel::Error, text, sticky);
    }
    /// The account's picture in the top bar, which opens a menu of the account, its channels,
    /// the settings and the sign-in (Meiro `accountButton`).
    fn account_button(&mut self, ui: &mut egui::Ui) {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(34.0), egui::Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Account"));
        let popup = ui.make_persistent_id("account-menu");
        let open = egui::Popup::is_id_open(ui.ctx(), popup);
        if response.hovered() || open {
            ui.painter()
                .circle_filled(rect.center(), 17.0, widgets::white_alpha(18));
        }
        let picture = Rect::from_center_size(rect.center(), Vec2::splat(28.0));
        match &self.account {
            Some(a) => avatar(ui, &a.thumbnail, &a.name, picture),
            None => {
                ui.painter()
                    .circle_filled(picture.center(), 14.0, widgets::white_alpha(22));
                widgets::paint(ui.painter(), Icon::User, picture.shrink(7.0), MUTED);
            }
        }
        let response = response.on_hover_text("Account");
        if response.clicked() {
            egui::Popup::toggle_id(ui.ctx(), popup);
        }
        let mut action = None;
        popup_below_widget(
            popup,
            &response,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_width(280.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                self.account_menu_header(ui);
                sheet_menu::separator(ui);
                if self.account.is_some() {
                    // Only when the cookies can act as more than one account or channel.
                    if self.channels.len() >= 2
                        && sheet_menu::menu_row(
                            ui,
                            Icon::SwitchAccount,
                            "Switch account",
                            Some(egui_phosphor::regular::CARET_RIGHT),
                            true,
                        )
                    {
                        action = Some(AccountAction::SwitchDialog);
                    }
                    if sheet_menu::menu_row(ui, Icon::Settings, "Settings", None, true) {
                        action = Some(AccountAction::Settings);
                    }
                    sheet_menu::separator(ui);
                    if sheet_menu::menu_row(ui, Icon::SignOut, "Sign out", None, true) {
                        action = Some(AccountAction::SignOut);
                    }
                } else {
                    if sheet_menu::menu_row(ui, Icon::SignIn, "Sign in", None, true) {
                        action = Some(AccountAction::SignIn);
                    }
                    if sheet_menu::menu_row(ui, Icon::Settings, "Settings", None, true) {
                        action = Some(AccountAction::Settings);
                    }
                }
            },
        );
        if let Some(action) = action {
            egui::Popup::close_id(ui.ctx(), popup);
            match action {
                AccountAction::SwitchDialog => self.switch_account = true,
                AccountAction::Settings => self.settings_open = true,
                AccountAction::SignOut => self.confirm_sign_out = true,
                AccountAction::SignIn => self.open_sign_in(),
            }
        }
    }
    /// The top of the account menu: the picture, name and email, or a hint to sign in.
    fn account_menu_header(&self, ui: &mut egui::Ui) {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 60.0), egui::Sense::hover());
        let picture = Rect::from_min_size(
            Pos2::new(rect.left() + 10.0, rect.center().y - 20.0),
            Vec2::splat(40.0),
        );
        let x = picture.right() + 12.0;
        let width = rect.right() - x - 10.0;
        let bold = FontId::new(15.0, egui::FontFamily::Name("bold".into()));
        let (title, detail) = match &self.account {
            Some(a) => {
                avatar(ui, &a.thumbnail, &a.name, picture);
                let detail = if a.email.is_empty() {
                    self.current_channel()
                        .map(|c| c.detail().to_owned())
                        .unwrap_or_default()
                } else {
                    a.email.clone()
                };
                (a.name.clone(), detail)
            }
            None => {
                ui.painter()
                    .circle_filled(picture.center(), 20.0, widgets::white_alpha(22));
                widgets::paint(ui.painter(), Icon::User, picture.shrink(10.0), MUTED);
                (
                    "Not signed in".to_owned(),
                    "Sign in for your library and mixes".to_owned(),
                )
            }
        };
        let y = if detail.is_empty() {
            rect.center().y
        } else {
            rect.center().y - 9.0
        };
        fit_text(
            ui.painter(),
            Pos2::new(x, y),
            egui::Align2::LEFT_CENTER,
            &title,
            bold,
            WHITE,
            width,
        );
        if !detail.is_empty() {
            fit_text(
                ui.painter(),
                Pos2::new(x, rect.center().y + 11.0),
                egui::Align2::LEFT_CENTER,
                &detail,
                FontId::proportional(12.5),
                MUTED,
                width,
            );
        }
    }
    /// Whether `channel` is the account or channel the session acts as now.
    fn is_current_channel(&self, channel: &auth::Channel) -> bool {
        let has_selected = self
            .channels
            .iter()
            .any(|c| c.selected && c.account_index == self.source.account_index);
        channel.account_index == self.source.account_index
            && if has_selected {
                channel.selected
            } else {
                !self.source.channel.is_empty() && channel.channel_id == self.source.channel
            }
    }
    fn current_channel(&self) -> Option<&auth::Channel> {
        self.channels.iter().find(|c| self.is_current_channel(c))
    }
    /// Lists the session's accounts and channels in the middle of the window, as the sign-in
    /// picker does, and switches to the one picked.
    fn switch_account_dialog(&mut self, ctx: &egui::Context) {
        if !self.switch_account {
            return;
        }
        if self.account.is_none() {
            self.switch_account = false;
            return;
        }
        let mut picked = None;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("switch-account"))
            .backdrop_color(Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                dialog_frame(ui, |ui| {
                    ui.label(heading("Switch account", 22.0));
                    ui.add_space(6.0);
                    muted(
                        ui,
                        "Choose the account or channel YTDugem uses. It remembers your choice.",
                    );
                    ui.add_space(10.0);
                    egui::ScrollArea::vertical()
                        .max_height(ui.ctx().content_rect().height() * 0.6)
                        .show(ui, |ui| {
                            for channel in &self.channels {
                                let current = self.is_current_channel(channel);
                                if account_row(ui, channel, !channel.disabled && !current, current)
                                {
                                    picked = Some(channel.clone());
                                }
                                ui.add_space(6.0);
                            }
                        });
                    ui.add_space(10.0);
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if widgets::action(ui, widgets::Action::Ghost, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            });
        if let Some(channel) = picked {
            self.switch_account = false;
            self.switch_channel(channel);
        } else if close || modal.should_close() {
            self.switch_account = false;
        }
    }
    /// The sign-in dialog (Meiro `signInDialog`): a browser window first, and under Advanced an
    /// import from a browser the user already uses, or a pasted Cookie header.
    fn sign_in_dialog(&mut self, ctx: &egui::Context) {
        if !self.sign_in.open {
            return;
        }
        if self.sign_in.accounts.is_some() {
            self.account_picker(ctx);
            return;
        }
        let busy = self.sign_in.busy;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("sign-in"))
            .backdrop_color(Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                dialog_frame(ui, |ui| {
                    let (badge, _) =
                        ui.allocate_exact_size(Vec2::splat(56.0), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(badge, 16.0, Color32::from_rgb(58, 64, 52));
                    widgets::paint(ui.painter(), Icon::User, badge.shrink(16.0), WHITE);
                    ui.add_space(12.0);
                    ui.label(heading("Sign in to YouTube Music", 22.0));
                    ui.add_space(6.0);
                    muted(ui, "YTDugem opens a separate browser window where you sign in to your Google account. YTDugem never sees your password. It keeps the session of that window, which gives it the same account access as a browser, and closes the window. Your own browser is not used.");
                    ui.add_space(12.0);
                    if ui
                        .add_enabled_ui(!busy, |ui| {
                            widgets::action(ui, widgets::Action::Primary, "Sign in with a browser window")
                        })
                        .inner
                        .clicked()
                    {
                        self.window_sign_in();
                    }
                    if self.sign_in.in_window {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Finish signing in in the window that opened. YTDugem closes it for you.",
                            )
                            .color(ACCENT),
                        );
                    }
                    ui.add_space(8.0);
                    let chevron = if self.sign_in.advanced {
                        egui_phosphor::regular::CARET_UP
                    } else {
                        egui_phosphor::regular::CARET_DOWN
                    };
                    if ui
                        .add(egui::Button::new(format!("Advanced {chevron}")).frame(false))
                        .clicked()
                    {
                        self.sign_in.advanced = !self.sign_in.advanced;
                    }
                    if self.sign_in.advanced {
                        self.sign_in_advanced(ui, busy);
                    }
                    ui.add_space(8.0);
                    muted(ui, "YTDugem saves the session in its data folder, encrypted with a key that Windows Credential Manager keeps for your user. Sign out to remove the saved copy.");
                    if !self.sign_in.err.is_empty() {
                        ui.add_space(6.0);
                        ui.label(RichText::new(&self.sign_in.err).color(ERROR));
                    }
                    ui.add_space(12.0);
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        // Only the pasted header needs a button of its own: the window and an
                        // import start as soon as they are picked.
                        if self.sign_in.advanced
                            && ui
                                .add_enabled_ui(
                                    !busy && !self.sign_in.cookie.trim().is_empty(),
                                    |ui| widgets::action(ui, widgets::Action::Primary, "Sign in"),
                                )
                                .inner
                                .clicked()
                        {
                            self.submit_sign_in();
                        }
                        if widgets::action(ui, widgets::Action::Ghost, "Cancel").clicked() {
                            close = true;
                        }
                        if busy {
                            ui.spinner();
                        }
                    });
                });
            });
        let backdrop = modal.backdrop_response.clicked();
        let closing = modal.should_close() && !(backdrop && !self.sign_in_closes_on_backdrop());
        if close || closing {
            self.dismiss_sign_in();
        }
    }
    fn sign_in_advanced(&mut self, ui: &mut egui::Ui, busy: bool) {
        muted(ui, "Or use a browser you are already signed in with. This copy can stop working when that browser renews its cookies. Sign in at https://music.youtube.com there first, then pick it:");
        ui.add_space(6.0);
        let picker = ui.add_enabled(
            !busy,
            egui::Button::new(format!(
                "Import from a browser  {}",
                egui_phosphor::regular::CARET_DOWN
            )),
        );
        let popup = ui.make_persistent_id("import-browsers");
        if picker.clicked() {
            egui::Popup::toggle_id(ui.ctx(), popup);
        }
        let mut chosen = None;
        popup_below_widget(
            popup,
            &picker,
            egui::PopupCloseBehavior::CloseOnClick,
            |ui| {
                ui.set_min_width(200.0);
                let browsers = auth::browsers();
                if browsers.is_empty() {
                    ui.label(RichText::new("No supported browser was found").color(MUTED));
                }
                for browser in browsers {
                    if ui
                        .add(egui::Button::new(browser.label).frame(false))
                        .clicked()
                    {
                        chosen = Some(browser.label);
                    }
                }
            },
        );
        if let Some(label) = chosen {
            self.sign_in.source = label;
            self.import_sign_in(label);
        }
        if !self.sign_in.import_failed.is_empty() {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Importing from {} did not work. Paste the Cookie header instead.",
                    self.sign_in.import_failed
                ))
                .strong()
                .color(ACCENT),
            );
        }
        ui.add_space(6.0);
        muted(ui, "To paste it: open music.youtube.com while signed in, open your browser's developer tools (F12) and go to the Network tab, reload, pick a request to music.youtube.com, and copy the value of its Cookie request header.");
        ui.add_space(6.0);
        egui::Frame::new()
            .fill(Color32::from_rgb(40, 42, 38))
            .stroke(Stroke::new(1.0_f32, Color32::from_gray(62)))
            .corner_radius(10.0)
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(96.0)
                    .id_salt("cookie-box")
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.sign_in.cookie)
                                .password(true)
                                .hint_text(RichText::new("Paste the Cookie header").color(MUTED))
                                .frame(bare_text_frame())
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                    });
            });
    }
    /// Keeps an imported browser session private until the user chooses the Google account and
    /// channel to act as (Meiro `signInAccountPicker`).
    fn account_picker(&mut self, ctx: &egui::Context) {
        let busy = self.sign_in.busy;
        let mut picked = None;
        let (mut back, mut close) = (false, false);
        let accounts = self.sign_in.accounts.clone().unwrap_or_default();
        let modal = egui::Modal::new(egui::Id::unique("sign-in-accounts"))
            .backdrop_color(Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                dialog_frame(ui, |ui| {
                    ui.label(heading("Choose your YouTube account", 22.0));
                    ui.add_space(6.0);
                    muted(ui, &format!(
                        "Choose the account or channel to use from {}. YTDugem remembers your choice.",
                        self.sign_in.source
                    ));
                    ui.add_space(10.0);
                    for (i, account) in accounts.iter().enumerate() {
                        if account_row(ui, account, !busy && !account.disabled, false) {
                            picked = Some(i);
                        }
                        ui.add_space(6.0);
                    }
                    if !self.sign_in.err.is_empty() {
                        ui.label(RichText::new(&self.sign_in.err).color(ERROR));
                    }
                    ui.add_space(10.0);
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new("Cancel").frame(false)).clicked() {
                            close = true;
                        }
                        if ui
                            .add_enabled(!busy, egui::Button::new("Back").frame(false))
                            .clicked()
                        {
                            back = true;
                        }
                        if busy {
                            ui.spinner();
                        }
                    });
                });
            });
        let backdrop = modal.backdrop_response.clicked();
        let closing = modal.should_close() && !(backdrop && !self.sign_in_closes_on_backdrop());
        if let Some(i) = picked {
            self.pick_account(accounts[i].clone());
        } else if back {
            self.sign_in.accounts = None;
            self.sign_in.imported.clear();
            self.sign_in.err.clear();
        } else if close || closing {
            self.dismiss_sign_in();
        }
    }
    fn events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Playing(id, t, r) if id == self.play_request => self.playing(t, r),
                Event::AccountPlaylists(id, r) if id == self.account_playlists_request => {
                    self.account_playlists_loading = false;
                    match r {
                        Ok(list) => {
                            self.account_playlists = Some(list);
                            self.account_playlists_error = None;
                        }
                        Err(e) => {
                            self.account_playlists = Some(vec![]);
                            self.account_playlists_error = Some(e);
                        }
                    }
                }
                Event::SearchSuggestions(id, query, r) => {
                    self.search_suggestions_arrived(id, query, r)
                }
                Event::SearchPreview(id, preview) => self.search_box.accept_preview(id, preview),
                Event::StatsSaveFailed(e) => {
                    self.toast_error(format!("Could not save listening stats: {e}"))
                }
                Event::LibrarySaveFailed(e) => {
                    self.toast_error(format!("Could not save library: {e}"))
                }
                Event::Suggestions(id, query, r)
                    if id == self.palette_request && query == self.palette_query.trim() =>
                {
                    self.palette_loading = false;
                    self.palette_suggestions = r.unwrap_or_default();
                    self.palette_selected = None;
                }
                // A change made under another account says nothing about this one's playlists.
                Event::PlaylistEdited(epoch, r) if epoch == self.account_epoch => {
                    self.playlist_edited(r)
                }
                Event::PlaylistSynced(epoch, r) if epoch == self.account_epoch => {
                    self.playlist_synced(r)
                }
                Event::AllPlaylistsSynced(epoch, r) if epoch == self.account_epoch => {
                    self.all_playlists_synced(r)
                }
                Event::LinkedPlaylistPropagated(epoch, Err(e)) if epoch == self.account_epoch => {
                    if e == services::SIGN_IN_EXPIRED {
                        self.toast_warning(e);
                    } else {
                        self.toast_warning(format!(
                            "Saved locally, but YouTube Music sync failed: {e}"
                        ));
                    }
                }
                Event::BulkTracks(id, played, action, origin, r) if id == self.bulk_request => {
                    self.bulk_loading = false;
                    match r {
                        // The user started something else while the playlist loaded.
                        Ok(_)
                            if matches!(action, PlaylistBulk::Play | PlaylistBulk::Shuffle)
                                && played != self.play_request => {}
                        Ok(tracks) => self.apply_bulk(action, tracks, &origin),
                        Err(e) => self.toast_error(e),
                    }
                }
                Event::Translated(id, r) if id == self.translation_request => {
                    self.translating = false;
                    match r {
                        Ok(t) => {
                            if let Some(key) = self.current.as_ref().map(|t| t.key().to_owned()) {
                                self.translation = Some((key, self.translation_target(), t));
                            }
                        }
                        Err(e) => self.toast_error(format!("Translation unavailable: {e}")),
                    }
                }
                Event::Romanized(id, key, r) if id == self.romanization_request => {
                    self.romanizing = false;
                    match r {
                        Ok(romanized) => self.romanization = Some((key, romanized)),
                        Err(e) => self.toast_error(format!("Romanization unavailable: {e}")),
                    }
                }
                // Quiet on failure: the like button and the album/artist entries just stay off.
                // A rating sent before the details arrived wins: `rated` is read first.
                Event::SongInfo(id, key, Ok(info)) if id == self.song_info_request => {
                    self.song_info = Some((key, info));
                }
                Event::Heatmap(id, key, Ok(heatmap))
                    if id == self.heatmap_request
                        && self.current.as_ref().is_some_and(|t| t.key() == key) =>
                {
                    self.heatmap = Some((key, heatmap));
                }
                Event::SongDetails(id, key, result) if id == self.song_details.request => {
                    self.song_details.loading = false;
                    if self.current.as_ref().map(Track::key) == Some(key.as_str()) {
                        self.song_details.details = Some(result);
                    }
                }
                Event::LikedSongs(epoch, r) if epoch == self.account_epoch => {
                    match r {
                        Ok(ids) => {
                            self.liked_songs_loading = false;
                            self.liked_songs = Some(ids);
                        }
                        // Left loading, so it is not retried until the account changes; the row
                        // menus still offer Like and Dislike, just without the known state.
                        Err(e) => self.toast_error(format!("Could not load your liked songs: {e}")),
                    }
                }
                Event::Rated(epoch, track, status, previous, r) if epoch == self.account_epoch => {
                    match r {
                        Ok(()) => self.rated(track, status),
                        Err(e) => {
                            // Only undo when no newer rating of the song replaced this one.
                            if self.rated.get(&track.id) == Some(&status) {
                                match previous {
                                    Some(p) => self.rated.insert(track.id.clone(), p),
                                    None => self.rated.remove(&track.id),
                                };
                            }
                            self.toast_error(format!("Could not save the rating: {e}"));
                        }
                    }
                }
                Event::Prepared(generation, key, stream)
                    if generation == self.prepare_generation =>
                {
                    if self.preparing.as_deref() == Some(key.as_str()) {
                        self.preparing = None;
                    }
                    self.prepared = stream.map(|s| (key, s, Instant::now()));
                }
                Event::Results(id, r) if id == self.request => {
                    self.search_busy = false;
                    match r {
                        Ok(t) => self.results = t,
                        // Said on the search page, with Retry, so it does not read as no matches.
                        Err(e) => self.search_error = Some(e),
                    }
                }
                Event::Home(id, r) if id == self.home_request => {
                    let first_page = !self.home_more;
                    if self.home_more {
                        self.home_more = false;
                    } else {
                        self.home_pending = self.home_pending.saturating_sub(1);
                    }
                    match r {
                        Ok(feed) => {
                            self.home_token = feed.continuation;
                            if first_page {
                                // Supplements may arrive first; Home's own shelves lead.
                                let supplements = std::mem::take(&mut self.home);
                                merge_shelves(&mut self.home, feed.shelves);
                                merge_shelves(&mut self.home, supplements);
                            } else {
                                merge_shelves(&mut self.home, feed.shelves);
                            }
                        }
                        Err(e) => {
                            if !first_page {
                                self.home_more_failed = true;
                            }
                            if self.home.is_empty() {
                                self.toast_error(e);
                            }
                        }
                    }
                }
                Event::Supplement(id, r) if id == self.home_request => {
                    self.home_pending = self.home_pending.saturating_sub(1);
                    if let Ok(s) = r {
                        merge_shelves(&mut self.home, s);
                    }
                }
                Event::Recents(id, r) if id == self.home_request => {
                    self.home_pending = self.home_pending.saturating_sub(1);
                    if let Ok(t) = r {
                        self.recents = t;
                    }
                }
                Event::ExploreShelves(id, feed, r) if id == self.explore.request_for(feed) => {
                    self.explore.shelves_loaded(feed, r);
                }
                Event::Moods(id, r) if id == self.explore.request => self.moods_loaded(r),
                Event::MoodArtwork(id, key, url) if id == self.explore.request => {
                    self.explore.artwork_loaded(&key, url);
                }
                Event::Artist(epoch, id, r) => self.artist_loaded(epoch, id, r),
                Event::ArtistGrid(target, r) => self.grid_loaded(target, r),
                Event::ArtistLookup(id, name, r) => self.artist_found(id, name, r),
                Event::AlbumLookup(id, track, r) => self.album_found(id, track, r),
                Event::ArtistQueue(id, played, origin, r) => {
                    self.artist_queue_loaded(id, played, origin, r)
                }
                Event::ArtistSubscribed(epoch, id, subscribed, r)
                    if epoch == self.account_epoch =>
                {
                    self.subscription_changed(id, subscribed, r)
                }
                Event::ArtistResults(id, r) if id == self.request => {
                    // A failed artist search leaves the songs alone; it is only a bonus row.
                    self.artists.results = r.unwrap_or_default();
                }
                Event::PlaylistResults(id, r) if id == self.request => {
                    self.artists.playlists = r.unwrap_or_default();
                }
                Event::Collection(id, r) if id == self.collection_request => {
                    self.collection_busy = false;
                    match r {
                        Ok(c) => {
                            if let Some(old) = self.collection.as_mut() {
                                let mut tracks = c.tracks;
                                // Continuation pages have no header: reuse the page's cover and album title.
                                for t in &mut tracks {
                                    if t.thumbnail.is_empty() {
                                        t.thumbnail = old.thumbnail.clone();
                                    }
                                    if old.is_album && t.album.is_empty() {
                                        t.album = old.title.clone();
                                    }
                                }
                                old.tracks.extend(tracks);
                                old.set_ids.extend(c.set_ids);
                                old.continuation = c.continuation;
                            } else {
                                self.collection = Some(c);
                            }
                        }
                        // The page itself failed: say so there, with Retry, instead of spinning.
                        Err(e) if self.collection.is_none() => self.collection_error = Some(e),
                        Err(_) => self.collection_more_failed = true,
                    }
                }
                Event::Imported(r) => {
                    self.importing = false;
                    match r {
                        Ok(ts) => {
                            let n = ts.len();
                            merge_local(&mut self.library.local, ts);
                            self.toast_success(format!("Imported {n} audio files"));
                            self.navigate(Page::Local);
                            self.save();
                        }
                        Err(e) => self.toast_error(e),
                    }
                }
                Event::OpenedFiles(id, r) if id == self.open_files_request => match r {
                    Ok(tracks) if !tracks.is_empty() => {
                        self.start_tracks(tracks, 0, "Local files");
                    }
                    Ok(_) => self.toast_error("Could not open any audio files"),
                    Err(e) => self.toast_error(e),
                },
                Event::DownloadProgress(key, f) => {
                    if let Some(d) = self.downloads.iter_mut().find(|d| d.track.key() == key) {
                        if matches!(d.state, DownloadState::Running(_)) {
                            d.state = DownloadState::Running(f);
                        }
                    }
                }
                Event::Downloaded(key, r) => {
                    let i = self.downloads.iter().position(|d| d.track.key() == key);
                    match (i, r) {
                        // Cancelled: the row is already gone.
                        (None, _) => {}
                        (Some(i), Ok(tracks)) => {
                            let d = self.downloads.remove(i);
                            self.toast_success(format!("Downloaded {}", d.track.title));
                            merge_local(&mut self.library.local, tracks);
                            self.save();
                        }
                        (Some(i), Err(e)) => self.downloads[i].state = DownloadState::Failed(e),
                    }
                    self.pump_downloads();
                }
                Event::Lyrics(id, key, r)
                    if id == self.lyrics_request
                        && self.current.as_ref().is_some_and(|t| t.key() == key) =>
                {
                    let provider = services::lyrics::PROVIDERS.iter().find(|p| match &r {
                        Ok(found) => p.label == found.provider,
                        Err(_) => self.lyrics_override.as_deref() == Some(p.id),
                    });
                    // The drawer reuses what this lookup learned: the hit, or a chosen
                    // provider's miss. An automatic miss says nothing about any one provider.
                    if let Some(p) = provider.filter(|_| self.lyrics_probe.key == key) {
                        self.lyrics_probe.record(p.id, r.as_ref().ok().cloned());
                    }
                    match r {
                        Ok(found) => self.show_lyrics(found),
                        // The providers' reasons are for whoever asks; the pane says it plainly.
                        Err(e) => {
                            self.lyrics_message = sheet_lyrics::no_lyrics_line().into();
                            self.lyrics_detail = e;
                        }
                    }
                }
                Event::LyricsProbe(generation, id, r) => self.lyrics_probed(generation, id, r),
                Event::Artwork(key, Ok((cover, back)))
                    if self.current.as_ref().is_some_and(|t| t.key() == key) =>
                {
                    self.cover = Some(ctx.load_texture(
                        format!("cover:{key}"),
                        cover,
                        // Mipmapped: the same 1200 px cover is also drawn at 52 px in the top bar.
                        egui::TextureOptions {
                            mipmap_mode: Some(egui::TextureFilter::Linear),
                            ..egui::TextureOptions::LINEAR
                        },
                    ));
                    self.backdrop = Some(live_glass::Backdrop {
                        native: self.glass.as_ref().map(|g| g.upload(&back)),
                        handle: ctx.load_texture(
                            format!("back:{key}"),
                            back,
                            egui::TextureOptions::LINEAR,
                        ),
                    });
                    self.backdrop_fade = Some(Instant::now());
                }
                // No artwork for this track: fade the previous backdrop out instead of keeping it.
                Event::Artwork(key, Err(_))
                    if self.current.as_ref().is_some_and(|t| t.key() == key) =>
                {
                    self.backdrop_fade = Some(Instant::now());
                }
                Event::SignedIn(id, r) => self.signed_in(id, r),
                Event::BrowserImported(id, browser, r) if id == self.account_request => {
                    self.sign_in.busy = false;
                    match r {
                        Ok((cookie, accounts)) => {
                            self.sign_in.imported = cookie;
                            self.sign_in.source = browser;
                            self.sign_in.accounts = Some(accounts);
                        }
                        Err(e) => {
                            self.sign_in.import_failed = browser.to_owned();
                            self.sign_in.err = e;
                        }
                    }
                }
                // Checked before a sign-out or account switch: that change already decided.
                Event::Renewed(epoch, r) if epoch == self.account_epoch => match r {
                    // The same account and session: only its channels were not known yet.
                    Ok((a, false)) if self.account.as_ref() == Some(&a) => {
                        (self.channels, self.source) = auth::current_channels();
                    }
                    // Another account, or the restored session was replaced (read again from
                    // its browser): playlists and Home fetched with the old one look signed out.
                    Ok(_) => {
                        // A refusal of the old session no longer applies.
                        services::take_sign_in_rejected();
                        self.sync_account();
                    }
                    // YouTube retired the session and no browser could replace it.
                    Err((true, e)) => {
                        self.sync_account();
                        self.toast_error(e);
                    }
                    // Offline or YouTube unreachable: keep the session and check next time.
                    Err((false, _)) => {}
                },
                Event::AudioDevices(silent, result) => {
                    self.audio_devices_loading = false;
                    match result {
                        Ok(devices) => {
                            self.audio_devices_loaded = true;
                            self.audio_devices = devices;
                        }
                        Err(error) if !silent => {
                            self.audio_devices_loaded = true;
                            self.toast_error(format!(
                                "Could not enumerate mpv audio devices: {error}"
                            ));
                        }
                        Err(_) => {}
                    }
                }
                Event::Radio(id, key, r)
                    if id == self.radio_request
                        && self.current.as_ref().is_some_and(|t| t.key() == key) =>
                {
                    self.radio_pending = false;
                    let silent = std::mem::take(&mut self.radio_silent);
                    match r {
                        Ok(mut ts) => {
                            ts.retain(|t| {
                                t.key() != key
                                    && !self.library.queue.iter().any(|q| q.key() == t.key())
                            });
                            self.library.queue.extend(ts);
                            let play_first = std::mem::take(&mut self.radio_play_first);
                            if (self.status.ended || play_first) && !self.library.queue.is_empty() {
                                self.next(false);
                            }
                            self.save();
                        }
                        Err(e) => {
                            self.radio_play_first = false;
                            if !silent {
                                self.toast_error(e);
                            }
                        }
                    }
                }
                Event::Update(e) => self.update_event(ctx, e),
                Event::Tools(e) => {
                    self.tool_event(e);
                    if self.tool_setup.missing.is_empty() && !self.pending_open_files.is_empty() {
                        let pending = std::mem::take(&mut self.pending_open_files);
                        self.open_files(pending);
                    }
                }
                // A failed lookup just means nothing is skipped.
                Event::Segments(key, Ok(segments)) => self.skipper.set(&key, segments),
                _ => {}
            }
        }
        let polled = self.last_poll.elapsed() > Duration::from_millis(100);
        if polled {
            self.last_poll = Instant::now();
            if let Some(s) = self.player.poll() {
                let (errored, ended, position) = (s.errored, s.ended, s.position);
                self.status = s;
                // Before a finished track moves on, so its last moments count.
                self.track_listen();
                // A failed open also rejects mpv's later commands; its own toast says enough.
                let error = self.player.take_error();
                if let Some(error) = error.filter(|_| !errored) {
                    self.toast_error(error);
                }
                if !errored && position > 1.0 {
                    self.failed_in_a_row = 0;
                }
                if errored {
                    // A cached stream URL that failed must not be reused on the next try.
                    if let Some(t) = &self.current {
                        crate::player::forget_stream(&t.source);
                    }
                    if let Some(t) = self.reopen_target(position) {
                        self.reopened = Some((t.key().to_owned(), Instant::now()));
                        self.play(t);
                    } else {
                        self.playback_failed("could not be opened");
                    }
                } else if ended {
                    self.next(true);
                } else {
                    self.skip_non_music();
                }
            }
            self.track_listen();
            self.report_history();
            self.step_fade();
            self.maybe_crossfade();
            self.prepare_next();
        }
        self.step_sleep_timer(Instant::now(), polled);
        if self.library.discord_enabled {
            if let Some(track) = self
                .current
                .as_ref()
                .filter(|_| !self.status.paused && !self.status.ended)
            {
                let mut track = track.clone();
                if self.status.duration > 0.0 {
                    track.duration = self.status.duration;
                }
                self.discord.publish(
                    &track,
                    self.status.position,
                    self.library.speed,
                    &self.library.discord,
                );
            } else {
                self.discord.clear();
            }
        }
        for event in self.integrations.poll() {
            match event {
                MediaEvent::Toggle => self.toggle(),
                // While a song opens, Play and Pause say how it starts.
                MediaEvent::Play if self.loading => self.pause_when_ready = false,
                MediaEvent::Pause if self.loading => self.pause_when_ready = true,
                MediaEvent::Play if self.status.paused => self.toggle(),
                MediaEvent::Pause if !self.status.paused => self.toggle(),
                MediaEvent::Next => self.skip_next(),
                MediaEvent::Previous => self.previous(),
                MediaEvent::Seek(s) => {
                    let r = self.player.seek(s);
                    self.report(r);
                }
                MediaEvent::SeekBy(s) => {
                    let r = self.player.seek((self.status.position + s).max(0.0));
                    self.report(r);
                }
                MediaEvent::Volume(v) if v.is_finite() => {
                    self.set_volume(v * 100.0);
                }
                MediaEvent::Stop => {
                    self.stop();
                    self.current = None;
                    self.heatmap = None;
                    self.heatmap_request += 1;
                    self.song_details.open = false;
                    self.song_details.clear_cached();
                }
                _ => {}
            }
        }
        self.integrations
            .update(self.current.as_ref(), &self.status);
    }
}

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

impl YTDugem {
    /// Liquid Glass only: what the glass surfaces sit on. The playing track's blurred artwork,
    /// or a cool gradient when nothing with artwork has played.
    /// Track changes cross-fade like the Now Playing sheet's, and a track without artwork fades
    /// back to the gradient instead of keeping the previous track's artwork.
    fn ambient_backdrop(&mut self, ui: &egui::Ui) {
        if !glass(ui) {
            return;
        }
        let rect = ui.max_rect();
        let eased = self.backdrop_progress(ui.ctx());
        let painter = ui.painter();
        let mut mesh = egui::Mesh::default();
        for (corner, color) in [
            (rect.left_top(), Color32::from_rgb(34, 44, 72)),
            (rect.right_top(), Color32::from_rgb(58, 36, 70)),
            (rect.right_bottom(), Color32::from_rgb(22, 52, 58)),
            (rect.left_bottom(), Color32::from_rgb(26, 28, 40)),
        ] {
            mesh.colored_vertex(corner, color);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(mesh);
        let size = self
            .backdrop
            .as_ref()
            .or(self.backdrop_prev.as_ref())
            .map_or(Vec2::splat(1.0), |b| b.handle.size_vec2());
        let coverage = self.paint_backdrop(painter, rect, cover_uv(size, rect.size()), eased);
        painter.rect_filled(
            rect,
            0.0,
            Color32::from_black_alpha((110.0 * coverage).round() as u8),
        );
    }

    /// Shuffle, previous, play/pause (a spinner while loading), next and repeat, or just the
    /// middle three without `extras`, for the player bar.
    fn transport_buttons(&mut self, ui: &mut egui::Ui, t: Transport) {
        if t.extras && widgets::button(ui, Icon::Shuffle, t.side, self.shuffle, "Shuffle").clicked()
        {
            self.set_shuffle(!self.shuffle);
        }
        if widgets::button(ui, t.previous, t.skip, false, "Previous · Alt+Left").clicked() {
            self.previous();
        }
        if self.loading {
            // Still opening: Play / pause chooses how it starts, shown by a play sign inside.
            let (r, response) = ui.allocate_exact_size(Vec2::splat(t.play), egui::Sense::click());
            let spinner = t.play - 14.0;
            egui::Spinner::new()
                .size(spinner)
                .color(WHITE)
                .paint_at(ui, Rect::from_center_size(r.center(), Vec2::splat(spinner)));
            if self.pause_when_ready {
                let sign = Rect::from_center_size(r.center(), Vec2::splat(spinner * 0.45));
                widgets::paint(ui.painter(), Icon::Play, sign, WHITE);
            }
            let label = if self.pause_when_ready {
                "Starts paused · Space to play"
            } else {
                "Opening · Space to start paused"
            };
            let response = response.on_hover_text(label);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
            if response.clicked() {
                self.toggle();
            }
        } else if widgets::button(
            ui,
            if self.status.paused || self.current.is_none() {
                Icon::Play
            } else {
                Icon::Pause
            },
            t.play,
            false,
            "Play / pause · Space",
        )
        .clicked()
        {
            self.toggle();
        }
        let can_next = self.can_skip_next();
        if ui
            .add_enabled_ui(can_next, |ui| {
                widgets::button(ui, t.next, t.skip, false, "Next · Alt+Right")
            })
            .inner
            .clicked()
        {
            self.skip_next();
        }
        if t.extras
            && widgets::button(
                ui,
                if self.repeat == 2 {
                    Icon::RepeatOnce
                } else {
                    Icon::Repeat
                },
                t.side,
                self.repeat > 0,
                if self.repeat == 2 {
                    "Repeat one"
                } else {
                    "Repeat"
                },
            )
            .clicked()
        {
            self.repeat = (self.repeat + 1) % 3;
        }
    }
    /// The audio output button (top bar).
    fn output_button(&mut self, ui: &mut egui::Ui) {
        if widgets::button(ui, Icon::Headphones, 30.0, self.output_open, "Audio output").clicked() {
            self.open_output();
        }
    }
    /// One row: Back, the app name and the tabs; the search field in the middle; audio output,
    /// Settings and the account on the right, before the window controls. Empty space drags
    /// the window and a double click maximizes it.
    fn topbar(&mut self, ui: &mut egui::Ui, rect: Rect) {
        ui.painter().rect_filled(rect, 0.0, surface(ui, SIDE, 120));
        ui.painter()
            .line_segment([rect.left_bottom(), rect.right_bottom()], divider(ui, 42));
        // Added first, so every control drawn over it takes its clicks.
        let drag = ui.interact(
            Rect::from_min_max(
                rect.min,
                Pos2::new(rect.right() - 3.0 * CAPTION.x, rect.bottom()),
            ),
            ui.make_persistent_id("window-drag"),
            egui::Sense::click_and_drag(),
        );
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            let m = ui.ctx().input(|s| s.viewport().maximized.unwrap_or(false));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Maximized(!m));
        }
        let row = |left: f32, right: f32| {
            Rect::from_min_max(
                Pos2::new(left, rect.center().y - 20.0),
                Pos2::new(right, rect.center().y + 20.0),
            )
        };
        let tabs_end = region(ui, row(rect.left() + 10.0, rect.center().x), |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if ui
                    .add_enabled_ui(!self.nav.is_empty(), |ui| {
                        widgets::button(ui, Icon::Back, 28.0, false, "Back")
                    })
                    .inner
                    .clicked()
                {
                    self.go_back();
                }
                let (logo, _) = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::hover());
                widgets::app_icon(ui, logo);
                ui.label(heading("YTDugem", 17.0));
                ui.add_space(14.0);
                let current = owning_tab(&self.page);
                for (page, icon, label) in TABS {
                    if widgets::button(ui, icon, 32.0, current.as_ref() == Some(&page), label)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.navigate(page);
                    }
                }
            })
            .response
            .rect
            .right()
        });
        let tools_right = rect.right() - 3.0 * CAPTION.x - 10.0;
        let tools_left = region(ui, row(tools_right - 110.0, tools_right), |ui| {
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                self.account_button(ui);
                if widgets::button(ui, Icon::Settings, 30.0, self.settings_open, "Settings")
                    .clicked()
                {
                    self.settings_open = !self.settings_open;
                }
                self.output_button(ui);
                ui.min_rect().left()
            })
            .inner
        });
        // As wide as fits between the tabs and the tools, centred on the window when it can be.
        let (free_left, free_right) = (tabs_end + 24.0, tools_left - 24.0);
        let width = (free_right - free_left).min(SEARCH_WIDTH);
        if width >= 120.0 {
            let center = rect
                .center()
                .x
                .clamp(free_left + width / 2.0, free_right - width / 2.0);
            self.search_field(ui, row(center - width / 2.0, center + width / 2.0));
        }
        window_controls(ui, rect);
    }
    /// The search box: typing shows the dropdown, Up/Down pick an entry and Enter searches.
    fn search_field(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let chosen = self.search_box_keys(ui.ctx());
        let (field, focused) = region(ui, rect, |ui| {
            let mut focused = false;
            let (fill, rim) = if glass(ui) {
                (Color32::from_black_alpha(60), widgets::white_alpha(20))
            } else {
                (Color32::from_rgb(36, 37, 34), Color32::from_gray(63))
            };
            let frame = egui::Frame::new()
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, rim))
                .corner_radius(rect.height() / 2.0)
                .inner_margin(egui::Margin {
                    left: 14,
                    right: 8,
                    top: 8,
                    bottom: 8,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let (r, _) =
                            ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
                        // Phosphor glyphs sit a little high in their box; the text reads lower.
                        widgets::paint(
                            ui.painter(),
                            Icon::Search,
                            r.translate(Vec2::new(0.0, 2.5)),
                            MUTED,
                        );
                        let response = ui.add(
                            egui::TextEdit::singleline(&mut self.query)
                                .id(search_box::input_id())
                                .desired_width(ui.available_width())
                                .hint_text("Search songs, artists, playlists")
                                .font(FontId::proportional(15.0))
                                .margin(egui::Margin {
                                    left: 0,
                                    right: 4,
                                    top: 2,
                                    bottom: 2,
                                })
                                .frame(bare_text_frame()),
                        );
                        if response.changed() {
                            self.search_box_edited();
                        }
                        focused = response.has_focus();
                        if response.lost_focus() && ui.input(|s| s.key_pressed(egui::Key::Enter)) {
                            // The entry picked with Up/Down, else what was typed.
                            if let Some(text) = chosen.clone() {
                                self.query = text;
                            }
                            self.search_box_done(ui.ctx());
                            self.search();
                        }
                    });
                });
            (frame.response.rect, focused)
        });
        self.search_dropdown(ui.ctx(), field, focused);
    }
    /// Over the artwork of the current track: a spinner while its stream opens, then a small
    /// equalizer that moves while it plays.
    fn now_playing_badge(&self, ui: &egui::Ui, art: Rect) {
        let p = ui.painter();
        p.rect_filled(art, 8.0, Color32::from_black_alpha(140));
        let size = (art.width() * 0.42).min(26.0);
        let r = Rect::from_center_size(art.center(), Vec2::splat(size));
        if self.loading {
            egui::Spinner::new().size(size).color(WHITE).paint_at(ui, r);
            return;
        }
        let t = ui.input(|i| i.time) as f32;
        let playing = !self.status.paused && !self.status.ended;
        let focused = ui.input(|i| i.focused);
        if playing && focused {
            ui.ctx().request_repaint_after(Duration::from_millis(120));
        }
        let bar = r.width() / 5.0;
        for i in 0..3 {
            let level = if playing {
                0.35 + 0.65 * ((t * 7.0 + i as f32 * 1.9).sin() * 0.5 + 0.5)
            } else {
                0.3
            };
            let x = r.left() + bar * (i as f32 * 2.0);
            p.rect_filled(
                Rect::from_min_max(
                    Pos2::new(x, r.bottom() - r.height() * level),
                    Pos2::new(x + bar, r.bottom()),
                ),
                1.0,
                WHITE,
            );
        }
    }
    fn duration(&self) -> f64 {
        self.status
            .duration
            .max(self.current.as_ref().map_or(0.0, |t| t.duration))
    }
    pub(super) fn best_part_start(&self) -> Option<services::best_part::BestPartStart> {
        let track = self.current.as_ref()?;
        let heatmap = self
            .heatmap
            .as_ref()
            .filter(|(k, _)| k == track.key())
            .and_then(|(_, h)| h.as_ref());
        let lyric_lines: Vec<(f64, &str)> = self
            .lyrics
            .iter()
            .map(|l| (l.time, l.text.as_str()))
            .collect();
        services::best_part::find_best_part(heatmap, &lyric_lines, self.duration())
    }
    fn effective_player_volume(&self, now: Instant) -> f64 {
        match self.sleep_timer {
            SleepTimer::Countdown {
                deadline,
                fading_from: Some(base),
            } => base * sleep_fade_gain(deadline.saturating_duration_since(now)),
            SleepTimer::Countdown { deadline, .. }
                if self.loading || (!self.status.paused && !self.status.ended) =>
            {
                self.library.volume * sleep_fade_gain(deadline.saturating_duration_since(now))
            }
            _ => self.library.volume,
        }
    }
    /// Replaces the active sleep timer, restoring the player's volume when leaving a fade-out.
    fn set_sleep_timer(&mut self, next: SleepTimer) {
        let prev = std::mem::replace(&mut self.sleep_timer, next);
        if let SleepTimer::Countdown {
            fading_from: Some(saved),
            ..
        } = prev
        {
            if !matches!(
                self.sleep_timer,
                SleepTimer::Countdown {
                    fading_from: Some(_),
                    ..
                }
            ) && self.player.is_active()
                && self.fade.is_none()
            {
                let r = self.player.volume(saved);
                self.report(r);
            }
        }
    }
    /// Keeps any active sleep fade anchored to the user's new volume and pushes it to the player.
    fn apply_manual_volume(&mut self) {
        if let SleepTimer::Countdown {
            fading_from: slot @ Some(_),
            ..
        } = &mut self.sleep_timer
        {
            *slot = Some(self.library.volume);
        }
        if self.player.is_active() && self.fade.is_none() {
            let volume = self.effective_player_volume(Instant::now());
            let result = self.player.volume(volume);
            self.report(result);
        }
    }
    fn step_sleep_timer(&mut self, now: Instant, apply_fade: bool) {
        if let SleepTimer::Countdown {
            deadline,
            fading_from,
        } = self.sleep_timer
        {
            if now >= deadline {
                let saved_volume = fading_from.unwrap_or(self.library.volume);
                self.sleep_timer = SleepTimer::Off;
                self.fade = None;
                if self.loading {
                    self.pause_when_ready = true;
                } else if self.player.is_active() && !self.status.paused && !self.status.ended {
                    let r = self.player.toggle();
                    self.report(r);
                }
                if self.player.is_active() {
                    let r = self.player.volume(saved_volume);
                    self.report(r);
                }
                self.toast_info("Sleep timer paused playback");
                return;
            }
        }
        if self.player.is_active() && !self.status.paused && !self.status.ended {
            if let Some(target) = self.sleep_timer.step_fade(now, self.library.volume) {
                if apply_fade && self.fade.is_none() {
                    let _ = self.player.volume(target);
                }
            }
        }
    }
    fn volume_slider(&mut self, ui: &mut egui::Ui, width: f32, id: &str) {
        let old = self.library.volume;
        let r = widgets::slider(ui, id, &mut self.library.volume, 100.0, width, "Volume");
        if (old - self.library.volume).abs() > 0.01 {
            self.apply_manual_volume();
        }
        if r.drag_stopped() || r.clicked() {
            self.save();
        }
    }
    /// Set the volume (0 to 100) from the wheel or Mute, and save it.
    fn set_volume(&mut self, volume: f64) {
        let volume = volume.clamp(0.0, 100.0);
        if (volume - self.library.volume).abs() < 0.01 {
            return;
        }
        self.library.volume = volume;
        self.apply_manual_volume();
        self.save();
    }
    /// Mute, or go back to the volume from before Mute (half volume if there is none).
    fn toggle_mute(&mut self) {
        if self.library.volume > 0.0 {
            self.unmuted_volume = Some(self.library.volume);
            self.set_volume(0.0);
        } else {
            let volume = self.unmuted_volume.take().unwrap_or(50.0);
            self.set_volume(volume);
        }
    }
    fn seekbar(&mut self, ui: &mut egui::Ui, width: f32, id: &str) {
        let duration = self.duration();
        // While dragging, the knob follows the pointer rather than mpv's lagging position.
        let mut position = self.seek_drag.map_or(self.status.position, |(p, _)| p);
        let response = widgets::slider(
            ui,
            id,
            &mut position,
            duration,
            width,
            "Seek playback position",
        );
        let moved = (position - self.status.position).abs() > 0.02;
        if response.dragged() && self.player.is_active() {
            let due = self
                .seek_drag
                .is_none_or(|(_, sent)| sent.elapsed() >= SEEK_DRAG_EVERY);
            if due && moved {
                let r = self.player.seek(position);
                self.report(r);
                self.seek_drag = Some((position, Instant::now()));
            } else if let Some((dragged_to, _)) = &mut self.seek_drag {
                *dragged_to = position;
            }
        }
        if response.drag_stopped() || response.clicked() {
            // A drag that already sent seeks always lands on the release position.
            let dragging = self.seek_drag.take().is_some();
            if (dragging || moved) && self.player.is_active() {
                let r = self.player.seek(position);
                self.report(r);
            }
        }
    }
    /// A song's menu entries, grouped and drawn like the player's menu (`sheet_menu`). Every
    /// surface that shows one song (rows, cards, the top result, top songs) opens this menu.
    fn track_menu(&mut self, ui: &mut egui::Ui, track: &Track) {
        let youtube = is_youtube_track(track);
        self.rating_menu(ui, track);
        self.playlist_menu(ui, track);
        sheet_menu::separator(ui);
        if sheet_menu::menu_row(ui, Icon::Download, "Download", None, true) {
            self.download(track.clone());
            ui.close();
        }
        if sheet_menu::menu_row(ui, Icon::Radio, "Start radio", None, youtube) {
            self.start_radio(track.clone());
            ui.close();
        }
        if sheet_menu::menu_row(ui, Icon::PlayNext, "Play next", None, true) {
            self.play_next(track.clone());
            ui.close();
        }
        if sheet_menu::menu_row(ui, Icon::AddToQueue, "Add to queue", None, true) {
            self.add_to_queue(track.clone());
            ui.close();
        }
        sheet_menu::separator(ui);
        if sheet_menu::menu_row(ui, Icon::Disc, "Open album", None, youtube) {
            self.open_track_album(track);
            ui.close();
        }
        let credited = artist::track_credit(track).into_iter().find_map(|(_, l)| l);
        if sheet_menu::menu_row(ui, Icon::Person, "Open artist", None, credited.is_some()) {
            if let Some(link) = credited {
                self.open_artist_link(link);
            }
            ui.close();
        }
        if self.page == Page::Downloads {
            sheet_menu::separator(ui);
            if sheet_menu::menu_row(ui, Icon::Trash, "Delete from computer", None, true) {
                self.delete_download = Some(track.clone());
                ui.close();
            }
        }
        self.playlist_row_menu(ui, track);
    }
    /// Confirm, then delete a downloaded file from disk (upstream has no equivalent: this is a
    /// YTDugem addition). The file must sit in the download folder.
    fn download_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(track) = self.delete_download.clone() else {
            return;
        };
        let mut close = false;
        let mut confirmed = false;
        egui::Window::new("Delete download")
            .collapsible(false)
            .resizable(false)
            .frame(widgets::dialog_card())
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.label(format!(
                    "“{}” will be deleted from this computer, and removed from your local music and playlists.",
                    track.title
                ));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if widgets::action(ui, widgets::Action::Danger, "Delete").clicked() {
                        confirmed = true;
                    }
                    if widgets::action(ui, widgets::Action::Ghost, "Cancel").clicked() {
                        close = true;
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if confirmed {
            self.delete_download_file(&track);
        }
        if confirmed || close {
            self.delete_download = None;
        }
    }
    fn delete_download_file(&mut self, track: &Track) {
        let path = match services::delete_download(&track.source, &self.library.download_dir) {
            Ok(path) => path,
            Err(e) => {
                self.toast_error(format!("Could not delete {}: {e}", track.title));
                return;
            }
        };
        // Drop every entry for this file, including ones saved before path cleanup.
        let gone = |t: &Track| services::plain_path(Path::new(&t.source)) == path;
        self.library.local.retain(|t| !gone(t));
        self.library.queue.retain(|t| !gone(t));
        for p in &mut self.library.playlists {
            p.tracks.retain(|t| !gone(t));
        }
        self.toast_success(format!("Deleted {}", track.title));
        self.save();
    }
    fn song_row(
        &mut self,
        ui: &mut egui::Ui,
        track: &Track,
        index: Option<usize>,
        width: f32,
    ) -> bool {
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 68.0), egui::Sense::click());
        // Rows scrolled out of view keep their height (so the scroll range is right) but draw
        // nothing: long lists would otherwise lay out thousands of hidden titles every frame.
        if !ui.is_rect_visible(rect) {
            return response.clicked();
        }
        warm_on_hover(ui, &response, track, self.stream_options());
        let active = self
            .current
            .as_ref()
            .is_some_and(|t| t.key() == track.key());
        if response.hovered() || active {
            row_highlight(ui, rect, 5.0, active);
        }
        let offset = if let Some(i) = index {
            ui.painter().text(
                Pos2::new(rect.left() + 16.0, rect.center().y),
                egui::Align2::CENTER_CENTER,
                format!("{}", i + 1),
                FontId::proportional(12.0),
                MUTED,
            );
            34.0
        } else {
            // Inset like the cover's top and bottom, so the hover highlight frames it.
            6.0
        };
        let art = Rect::from_min_size(rect.min + Vec2::new(offset, 5.0), Vec2::splat(56.0));
        draw_cover(ui, track, art, None);
        if active {
            self.now_playing_badge(ui, art);
        }
        let text_x = art.right() + 13.0;
        // Room for the "···" menu (and the duration, when numbered), plus a gap before it.
        let extra = if index.is_some() { 110.0 } else { 48.0 };
        let max = rect.right() - text_x - extra;
        fit_text(
            ui.painter(),
            Pos2::new(text_x, rect.top() + 23.0),
            egui::Align2::LEFT_CENTER,
            &track.title,
            FontId::new(15.0, egui::FontFamily::Name("bold".into())),
            WHITE,
            max,
        );
        // The row's own id: a track listed twice (queue, history) shares its key.
        let credit = response.id.with("credit");
        if let Some(link) = artist::credit_text(
            ui,
            credit,
            Pos2::new(text_x, rect.top() + 46.0),
            &artist::track_credit(track),
            FontId::proportional(14.0),
            MUTED,
            max,
        ) {
            self.open_artist_link(link);
        }
        if index.is_some() {
            ui.painter().text(
                Pos2::new(rect.right() - 65.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                clock(track.duration),
                FontId::proportional(12.0),
                MUTED,
            );
        }
        region(
            ui,
            Rect::from_min_size(
                Pos2::new(rect.right() - 35.0, rect.center().y - 16.0),
                Vec2::new(34.0, 32.0),
            ),
            |ui| {
                ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                // The 34 px slot is narrower than the padded label; wrapping split the dots.
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                ui.spacing_mut().button_padding = Vec2::new(6.0, 4.0);
                let more = ui.button("···");
                self.track_popup(egui::Popup::menu(&more), track);
            },
        );
        self.track_popup(egui::Popup::context_menu(&response), track);
        response.clicked()
    }
    /// Whether the open page itself is still loading, so its empty list reads as loading.
    fn page_loading(&self) -> bool {
        match self.page {
            Page::Search(_) => self.search_busy,
            Page::Collection(_) => self.collection_busy,
            _ => false,
        }
    }
    fn track_list(&mut self, ui: &mut egui::Ui, tracks: Vec<Track>, origin: &str) {
        self.track_list_with(ui, tracks, origin, true, 0);
    }
    /// The rows of a list from row `from` on; `header` adds Play all, Add all to queue and the
    /// count of the whole list above them.
    fn track_list_with(
        &mut self,
        ui: &mut egui::Ui,
        tracks: Vec<Track>,
        origin: &str,
        header: bool,
        from: usize,
    ) {
        if tracks.is_empty() {
            ui.add_space(28.0);
            ui.label(
                RichText::new(if self.page_loading() {
                    "Loading music…"
                } else {
                    "No music here yet"
                })
                .color(MUTED),
            );
            return;
        }
        if header {
            ui.horizontal(|ui| {
                if icon_action(ui, true, Icon::Play, "Play all").clicked() {
                    self.start_tracks(tracks.clone(), 0, origin);
                }
                if icon_action(ui, true, Icon::AddToQueue, "Add all to queue").clicked() {
                    self.library.queue.extend(tracks.clone());
                    self.save();
                }
                ui.label(RichText::new(format!("{} songs", tracks.len())).color(MUTED));
            });
            ui.add_space(12.0);
        }
        for (i, t) in tracks.iter().enumerate().skip(from) {
            ui.push_id((origin, i), |ui| {
                if self.song_row(ui, t, Some(i), ui.available_width()) {
                    self.start_tracks(tracks.clone(), i, origin);
                }
            });
        }
    }
    fn home_view(&mut self, ui: &mut egui::Ui) {
        self.settle_home_refresh(ui.ctx());
        self.home_pull_slot(ui);
        // While a pull refresh loads, the old shelves stay on screen.
        let refreshing = self.home_stale.is_some();
        let (shelves, recents) = match &self.home_stale {
            Some((shelves, recents)) => (shelves.clone(), recents.clone()),
            None => (self.home.clone(), self.recents.clone()),
        };
        // Upstream: the account's Recently played signed in, which plays here now reach; this
        // computer's history signed out.
        let recent = if recents.is_empty() {
            self.library.history.clone()
        } else {
            recents
        };
        if !recent.is_empty() {
            let recent: Vec<Track> = recent.into_iter().take(RECENTS).collect();
            ui.horizontal(|ui| {
                ui.label(heading("Recents", 24.0));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if artist::pill(ui, Icon::Play, "Play all", false, true).clicked() {
                        self.start_tracks(recent.clone(), 0, "Recents");
                    }
                });
            });
            ui.add_space(12.0);
            let columns = recent_columns(ui.available_width());
            let gap = 16.0;
            let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
            for (row, chunk) in recent.chunks(columns).enumerate() {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (j, t) in chunk.iter().enumerate() {
                        let i = row * columns + j;
                        ui.push_id(("recent", i), |ui| {
                            if self.song_row(ui, t, None, width) {
                                // Upstream `openShelfItem`: play only the picked song so AutoPlay
                                // fills the queue with recommendations for it, not the rest of
                                // Recents.
                                self.start_tracks(vec![t.clone()], 0, "Recents");
                            }
                        });
                    }
                });
            }
            ui.add_space(32.0);
        }
        self.shelf_rows(ui, &shelves, "home");
        if refreshing {
            return;
        }
        if self.home_pending > 0 || self.home_more {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Loading YouTube Music…").color(MUTED));
            });
        } else if self.home.is_empty() {
            ui.label("Could not load Home. Check your connection or account.");
            if ui.button("Retry Home").clicked() {
                self.load_home();
            }
        }
        if self.home_token.is_some() && !self.home_more {
            ui.horizontal(|ui| {
                if self.home_more_failed {
                    ui.label(RichText::new("Could not load more.").color(MUTED));
                }
                let label = if self.home_more_failed {
                    "Try again"
                } else {
                    "Load more music"
                };
                if ui.button(label).clicked() {
                    self.more_home();
                }
            });
        }
    }
    /// Titled rows of cards (Home and Explore shelves); a click opens or plays the card.
    fn shelf_rows(&mut self, ui: &mut egui::Ui, shelves: &[HomeShelf], salt: &str) {
        for (shelf_i, shelf) in shelves.iter().enumerate() {
            ui.label(heading(&shelf.title, 24.0));
            if !shelf.subtitle.is_empty() {
                ui.label(RichText::new(&shelf.subtitle).color(MUTED));
            }
            ui.add_space(10.0);
            if let Some(action) = artist::card_row(self, ui, &shelf.items, ("shelf", salt, shelf_i))
            {
                self.card_clicked(action);
            }
            ui.add_space(34.0);
        }
    }
    fn collection_view(&mut self, ui: &mut egui::Ui) {
        if let Some(c) = self.collection.clone() {
            if c.is_album {
                self.album_view(ui, c);
                return;
            }
            let playlist_id = c.playlist_id.clone();
            ui.horizontal_top(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(155.0), egui::Sense::hover());
                draw_image(ui, &c.thumbnail, r, None);
                ui.vertical(|ui| {
                    ui.label(heading(&c.title, 31.0));
                    if let Some(credit) = &c.credit {
                        let (line, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 22.0),
                            egui::Sense::hover(),
                        );
                        if let Some(link) = artist::credit_text(
                            ui,
                            ui.make_persistent_id("collection-credit"),
                            line.left_center(),
                            &artist::credit_segments(credit, &c.artists, false),
                            FontId::new(16.0, egui::FontFamily::Name("bold".into())),
                            ACCENT,
                            line.width(),
                        ) {
                            self.open_artist_link(link);
                        }
                    }
                    ui.label(RichText::new(&c.subtitle).color(MUTED));
                    let Some(id) = playlist_id.clone() else {
                        return;
                    };
                    if !c.description.is_empty() {
                        ui.set_max_width(ui.available_width().min(640.0));
                        ui.label(RichText::new(&c.description).color(MUTED));
                    }
                    ui.add_space(10.0);
                    let more = c.continuation.as_ref().map(|_| format!("VL{id}"));
                    // One row: what plays the playlist, a divider, then what manages it.
                    ui.horizontal_wrapped(|ui| {
                        self.bulk_buttons(ui, &c.title, &c.tracks, more);
                        if c.editable || c.saved.is_some() {
                            toolbar_divider(ui);
                        }
                        if c.editable {
                            if icon_action(ui, true, Icon::Edit, "Rename").clicked() {
                                self.open_playlist_dialog(PlaylistDialog::Rename {
                                    id: id.clone(),
                                    name: c.title.clone(),
                                    current: c.title.clone(),
                                });
                            }
                            if icon_action(ui, true, Icon::Description, "Edit description")
                                .clicked()
                            {
                                self.open_playlist_dialog(PlaylistDialog::Description {
                                    id: id.clone(),
                                    text: c.description.clone(),
                                });
                            }
                            let current = c.privacy.clone().unwrap_or_default();
                            let mut chosen = None;
                            ui.add_enabled_ui(!self.playlist_busy, |ui| {
                                egui::ComboBox::from_id_salt("playlist-privacy")
                                    .selected_text(if current.is_empty() {
                                        "Privacy"
                                    } else {
                                        privacy_label(&current)
                                    })
                                    .show_ui(ui, |ui| {
                                        for (value, label) in services::PLAYLIST_PRIVACY {
                                            if ui
                                                .selectable_label(current == value, label)
                                                .clicked()
                                                && current != value
                                            {
                                                chosen = Some(value.to_owned());
                                            }
                                        }
                                    });
                            });
                            if let Some(privacy) = chosen {
                                let id = id.clone();
                                self.edit_account_playlist(move || {
                                    services::set_playlist_privacy(&id, &privacy)?;
                                    Ok(PlaylistEdit::Privacy { id, privacy })
                                });
                            }
                            if icon_action(ui, true, Icon::Trash, "Delete playlist").clicked() {
                                self.open_playlist_dialog(PlaylistDialog::Delete {
                                    id: id.clone(),
                                    title: c.title.clone(),
                                });
                            }
                        } else if let Some(saved) = c.saved {
                            let (icon, label) = if saved {
                                (Icon::Check, "Remove from library")
                            } else {
                                (Icon::Plus, "Save to library")
                            };
                            if icon_action(ui, !self.playlist_busy, icon, label).clicked() {
                                let id = id.clone();
                                self.edit_account_playlist(move || {
                                    services::set_playlist_saved(&id, !saved)?;
                                    Ok(PlaylistEdit::Saved { id, saved: !saved })
                                });
                            }
                        }
                        if self.playlist_busy {
                            ui.spinner();
                        }
                    });
                });
            });
            ui.add_space(20.0);
            self.track_list_with(ui, c.tracks, &c.title, playlist_id.is_none(), 0);
            if c.continuation.is_some() {
                ui.horizontal(|ui| {
                    if self.collection_more_failed {
                        ui.label(RichText::new("Could not load more.").color(MUTED));
                    }
                    let label = if self.collection_more_failed {
                        "Try again"
                    } else {
                        "Load more tracks"
                    };
                    if ui
                        .add_enabled(!self.collection_busy, egui::Button::new(label))
                        .clicked()
                    {
                        self.more_collection();
                    }
                });
            }
        } else if let Some(e) = self.collection_error.clone() {
            ui.label("Could not load this page. Check your connection or account.");
            ui.label(RichText::new(e).color(MUTED));
            if ui.button("Retry").clicked() {
                if let Page::Collection(key) = self.page.clone() {
                    self.load_collection(key);
                }
            }
        } else {
            ui.spinner();
            ui.label("Loading collection…");
        }
    }
    fn content(&mut self, ui: &mut egui::Ui) {
        match self.page.clone() {
            Page::Home => self.home_view(ui),
            Page::Explore(view) => self.explore_view(ui, view),
            Page::Collection(_) => self.collection_view(ui),
            Page::Artist(id) => self.artist_view(ui, &id),
            Page::ArtistGrid(target) => self.artist_grid_view(ui, &target),
            Page::Search(_) => self.search_view(ui),
            Page::Library => {
                ui.label(heading("Your library", 26.0));
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    for (page, icon, label) in LIBRARY_ENTRIES {
                        if artist::pill(ui, icon, label, false, true).clicked() {
                            self.navigate(page);
                        }
                    }
                });
                ui.add_space(24.0);
                self.account_playlists_view(ui);
                ui.add_space(24.0);
                ui.horizontal(|ui| {
                    ui.label(heading("On this computer", 20.0));
                    if self.account.is_some() && !self.library.playlists.is_empty() {
                        ui.add_space(8.0);
                        if icon_action(
                            ui,
                            !self.playlist_syncing,
                            Icon::Refresh,
                            "Sync playlists with YouTube Music",
                        )
                        .clicked()
                        {
                            self.sync_all_local_playlists();
                        }
                        if self.playlist_syncing {
                            ui.spinner();
                        }
                    }
                });
                ui.add_space(8.0);
                self.playlist_import_row(ui);
                ui.add_space(8.0);
                let locals: Vec<(String, usize, bool)> = self
                    .library
                    .playlists
                    .iter()
                    .map(|p| (p.name.clone(), p.tracks.len(), p.youtube_id.is_some()))
                    .collect();
                if locals.is_empty() {
                    ui.label(RichText::new("No playlists on this computer yet").color(MUTED));
                }
                for (i, (name, count, synced)) in locals.iter().enumerate() {
                    let suffix = if *synced { "  ·  Synced" } else { "" };
                    let text = format!("{}  ·  {count} songs{suffix}", truncate(name, 60));
                    if ui
                        .add(egui::Button::new(text).frame(false))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.navigate(Page::Playlist(i));
                    }
                }
            }
            Page::History => {
                let history = self.library.history.clone();
                self.filtered_track_list(ui, &history, "History", true, true);
            }
            Page::Downloads => {
                self.download_manager(ui);
                let tracks: Vec<_> = self
                    .library
                    .local
                    .iter()
                    .filter(|t| {
                        services::plain_path(Path::new(&t.source))
                            .starts_with(&self.library.download_dir)
                    })
                    .cloned()
                    .collect();
                self.track_list(ui, tracks, "Downloads");
            }
            Page::Local => {
                ui.label(heading("Local music", 26.0));
                ui.horizontal(|ui| {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.import_path)
                            .margin(TEXT_MARGIN)
                            .desired_width(500.0)
                            .hint_text("Audio file or folder path")
                            .id(egui::Id::unique("local-import")),
                    );
                    if ui.button("Import").clicked()
                        || r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        let p = PathBuf::from(self.import_path.trim());
                        if !p.as_os_str().is_empty() {
                            self.import(p);
                        }
                    }
                    let local = &self.library.local;
                    if icon_action(ui, !local.is_empty(), Icon::Share, "Export library").clicked() {
                        self.open_export("Local music", local.clone());
                    }
                });
                ui.add_space(12.0);
                let local = self.library.local.clone();
                self.filtered_track_list(ui, &local, "Local music", true, false);
            }
            Page::Playlist(i) => {
                let Some(p) = self.library.playlists.get(i).cloned() else {
                    self.page = Page::Library;
                    return;
                };
                ui.label(heading(&p.name, 26.0));
                let subtitle = if p.youtube_id.is_some() {
                    format!("{} songs  ·  Synced with YouTube Music", p.tracks.len())
                } else {
                    format!("{} songs", p.tracks.len())
                };
                ui.label(RichText::new(subtitle).color(MUTED));
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    let shown = library_view::as_shown(ui.ctx(), &p.tracks, &p.name);
                    self.bulk_buttons(ui, &p.name, &shown, None);
                    toolbar_divider(ui);
                    if self.account.is_some() {
                        let sync_tip = if p.youtube_id.is_some() {
                            "Sync with YouTube Music"
                        } else {
                            "Sync to YouTube Music"
                        };
                        if icon_action(ui, !self.playlist_syncing, Icon::Refresh, sync_tip)
                            .clicked()
                        {
                            self.sync_local_playlist(i);
                        }
                        if self.playlist_syncing {
                            ui.spinner();
                        }
                    }
                    if icon_action(ui, true, Icon::Edit, "Rename").clicked() {
                        self.open_playlist_dialog(PlaylistDialog::RenameLocal {
                            index: i,
                            name: p.name.clone(),
                            current: p.name.clone(),
                        });
                    }
                    if icon_action(ui, true, Icon::Trash, "Delete playlist").clicked() {
                        self.open_playlist_dialog(PlaylistDialog::DeleteLocal {
                            index: i,
                            title: p.name.clone(),
                        });
                    }
                    let empty = p.tracks.is_empty();
                    if icon_action(ui, !empty, Icon::Share, "Export playlist").clicked() {
                        self.open_export(&p.name, p.tracks.clone());
                    }
                });
                ui.add_space(14.0);
                self.filtered_track_list(ui, &p.tracks, &p.name, false, false);
            }
            Page::Stats => self.stats_view(ui),
        }
    }
}

/// The outgoing side of a crossfade. Dropping it stops its mpv.
struct Fade {
    old: Player,
    /// When the incoming track became audible; the blend waits for it.
    started: Option<Instant>,
    seconds: f32,
}

/// Equal-power gains (outgoing, incoming) at blend progress `t` in 0..=1.
pub(crate) fn fade_gains(t: f32) -> (f64, f64) {
    let angle = f64::from(t.clamp(0.0, 1.0)) * std::f64::consts::FRAC_PI_2;
    (angle.cos(), angle.sin())
}

#[cfg(test)]
mod fade_tests {
    use super::fade_gains;

    #[test]
    fn crossfade_keeps_constant_power() {
        assert_eq!(fade_gains(0.0), (1.0, 0.0));
        let (old, new) = fade_gains(1.0);
        assert!(old.abs() < 1e-9 && (new - 1.0).abs() < 1e-9);
        for t in [0.1, 0.25, 0.5, 0.9, 2.0, -1.0] {
            let (old, new) = fade_gains(t);
            assert!((old * old + new * new - 1.0).abs() < 1e-9);
        }
    }
}

/// The library at `path`, the message to show, and whether saving must stay off. A library
/// that exists but cannot be read is kept as it is on disk: the app starts empty and read-only.
fn open_library(path: &Path) -> (Library, String, bool) {
    match Library::load(path) {
        Ok(l) => (l, String::new(), false),
        Err(e) => (
            Library::default(),
            format!("{e:#}. Saving disabled to preserve your library."),
            true,
        ),
    }
}

/// Probe opened local files via `services::import_local`, skipping unreadable entries unless
/// none could be opened.
fn load_open_files(files: &[PathBuf]) -> anyhow::Result<Vec<Track>> {
    let mut tracks = Vec::new();
    let mut first_error = None;
    for path in files {
        match services::import_local(path) {
            Ok(mut imported) => tracks.append(&mut imported),
            Err(e) if first_error.is_none() => first_error = Some(e),
            Err(_) => {}
        }
    }
    if tracks.is_empty() {
        return Err(
            first_error.unwrap_or_else(|| anyhow::anyhow!("Could not open any audio files"))
        );
    }
    Ok(tracks)
}

/// Add imported `tracks` to `local`. A file already there (matched by path, ignoring the Windows
/// `\\?\` prefix older imports stored) is refreshed in place, keeping its artwork if the new
/// entry has none, so re-importing repairs stale titles and artists.
fn merge_local(local: &mut Vec<Track>, tracks: Vec<Track>) {
    let path = |t: &Track| services::plain_path(Path::new(&t.source));
    for mut t in tracks {
        match local.iter_mut().find(|s| path(s) == path(&t)) {
            Some(old) => {
                if t.thumbnail.is_empty() {
                    t.thumbnail = std::mem::take(&mut old.thumbnail);
                }
                *old = t;
            }
            None => local.push(t),
        }
    }
}

/// Upstream `downloadSummary`.
fn download_summary(items: &[DownloadItem]) -> String {
    let failed = items
        .iter()
        .filter(|d| matches!(d.state, DownloadState::Failed(_)))
        .count();
    let busy = failed < items.len();
    match items.len() {
        0 => "Nothing downloading".into(),
        _ if failed > 0 && !busy => match failed {
            1 => "1 download failed".into(),
            n => format!("{n} downloads failed"),
        },
        1 => "1 track".into(),
        n => format!("{n} tracks"),
    }
}

enum PlaylistDialog {
    /// Pick where `track` goes: an account playlist, a local one, or a new one.
    AddTo {
        track: Track,
    },
    Create {
        name: String,
        privacy: String,
        seed: Option<Track>,
    },
    Rename {
        id: String,
        name: String,
        current: String,
    },
    RenameLocal {
        index: usize,
        name: String,
        current: String,
    },
    Description {
        id: String,
        text: String,
    },
    Delete {
        id: String,
        title: String,
    },
    DeleteLocal {
        index: usize,
        title: String,
    },
}

/// What a click in the open playlist dialog asks for.
enum DialogAct {
    None,
    Submit,
    Cancel,
    Back(Track),
    New(Track),
    PickAccount(String, Track),
    PickLocal(usize, Track),
}

#[derive(Clone, Copy)]
enum PlaylistBulk {
    Play,
    Shuffle,
    Queue,
    Download,
}

/// A finished account-playlist change, applied to what is on screen without refetching.
enum PlaylistEdit {
    Created {
        title: String,
        seeded: bool,
    },
    Deleted {
        id: String,
    },
    Renamed {
        id: String,
        name: String,
    },
    Added {
        id: String,
        track: Track,
        set_id: Option<String>,
    },
    Removed {
        id: String,
        video_id: String,
    },
    Saved {
        id: String,
        saved: bool,
    },
    Privacy {
        id: String,
        privacy: String,
    },
    Described {
        id: String,
        description: String,
    },
    /// The whole playlist in its new order.
    Reordered(Box<Collection>),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum CreateTarget {
    Account,
    Local,
}

/// YouTube can only hold tracks it knows: a video id and a web source, not a local file.
fn is_youtube_track(track: &Track) -> bool {
    !track.id.is_empty() && track.source.starts_with("https://")
}

/// A song's rating from what is known, newest first: set in this session, YouTube's reading of
/// the playing song, then membership of the fetched liked songs (None until they arrive).
fn known_rating(
    session: Option<LikeStatus>,
    song_info: Option<LikeStatus>,
    in_liked: Option<bool>,
) -> Option<LikeStatus> {
    session.or(song_info).or(in_liked.map(|liked| {
        if liked {
            LikeStatus::Like
        } else {
            LikeStatus::Indifferent
        }
    }))
}

/// Pressing Like or Dislike: sets that rating, or clears it when it is already set.
fn toggled_rating(current: LikeStatus, pressed: LikeStatus) -> LikeStatus {
    if current == pressed {
        LikeStatus::Indifferent
    } else {
        pressed
    }
}

/// A new playlist goes to the account when signed in and the seed (if any) is a YouTube track.
fn create_target(signed_in: bool, seed: Option<&Track>) -> CreateTarget {
    if signed_in && seed.is_none_or(is_youtube_track) {
        CreateTarget::Account
    } else {
        CreateTarget::Local
    }
}

/// Where an entry at `from` lands one step up or down; None at the end of the list.
fn step_target(len: usize, from: usize, up: bool) -> Option<usize> {
    if from >= len {
        return None;
    }
    if up {
        from.checked_sub(1)
    } else {
        (from + 1 < len).then_some(from + 1)
    }
}

/// `items` with the entry at `from` taken out and put back at `to`.
fn moved<T: Clone>(items: &[T], from: usize, to: usize) -> Vec<T> {
    let mut out = items.to_vec();
    if from < out.len() && to < out.len() {
        let item = out.remove(from);
        out.insert(to, item);
    }
    out
}

/// Puts `queue` back in the `original` order of keys (upstream `restoreOrder`). A track queued
/// since has no place in it and goes after the rest, in the order it stands in. Copies of one
/// track fill that track's places in the order they stand in.
fn restore_order(queue: &mut Vec<Track>, original: &[String]) {
    let mut places: HashMap<String, VecDeque<usize>> = HashMap::new();
    for (i, t) in queue.iter().enumerate() {
        places.entry(t.key().to_owned()).or_default().push_back(i);
    }
    let mut slots: Vec<Option<Track>> = std::mem::take(queue).into_iter().map(Some).collect();
    for key in original {
        if let Some(i) = places.get_mut(key).and_then(VecDeque::pop_front) {
            queue.extend(slots[i].take());
        }
    }
    queue.extend(slots.into_iter().flatten());
}

/// Repeat-all queues each finished track again at the end (`next`). Going back to that track
/// takes the copy out, so Previous then Next does not leave it queued twice.
fn drop_repeat_copy(queue: &mut Vec<Track>, key: &str) {
    if let Some(i) = queue.iter().rposition(|t| t.key() == key) {
        queue.remove(i);
    }
}

/// The playlist entry id of every track in order, when each one has one.
fn set_id_order(
    tracks: &[Track],
    set_ids: &std::collections::HashMap<String, String>,
) -> Option<Vec<String>> {
    tracks.iter().map(|t| set_ids.get(&t.id).cloned()).collect()
}

fn privacy_label(privacy: &str) -> &str {
    services::PLAYLIST_PRIVACY
        .iter()
        .find(|(value, _)| *value == privacy)
        .map_or(privacy, |(_, label)| *label)
}

fn section_heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text.to_uppercase()).size(11.0).color(MUTED));
}

#[cfg(test)]
mod playlist_tests {
    use super::*;

    fn track(id: &str, source: &str) -> Track {
        Track {
            id: id.into(),
            source: source.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_stream_that_fails_to_open_is_reopened_once() {
        let song = track("abc", "https://music.youtube.com/watch?v=abc");
        assert!(should_reopen(&song, 0.0, None));
        let just_now = ("abc".to_owned(), Instant::now());
        assert!(!should_reopen(&song, 0.0, Some(&just_now)));
        let other = ("xyz".to_owned(), Instant::now());
        assert!(should_reopen(&song, 0.0, Some(&other)));
        // Lost mid-song: starting over from the top would be worse than the error.
        assert!(!should_reopen(&song, 95.0, None));
        let file = track("", r"C:\Music\a.opus");
        assert!(!should_reopen(&file, 0.0, None));
    }

    #[test]
    fn merge_local_refreshes_stale_imports() {
        let mut old = track(r"\\?\C:\Music\a.opus", r"\\?\C:\Music\a.opus");
        old.title = "a".into();
        old.thumbnail = "art".into();
        let mut local = vec![old];
        let mut fresh = track(r"C:\Music\a.opus", r"C:\Music\a.opus");
        fresh.title = "Real title".into();
        fresh.artist = "Artist".into();
        merge_local(
            &mut local,
            vec![fresh, track(r"C:\Music\b.opus", r"C:\Music\b.opus")],
        );
        assert_eq!(local.len(), 2);
        assert_eq!(local[0].source, r"C:\Music\a.opus");
        assert_eq!(
            (&*local[0].title, &*local[0].artist),
            ("Real title", "Artist")
        );
        assert_eq!(local[0].thumbnail, "art");
    }

    #[test]
    fn create_target_follows_sign_in_and_seed() {
        let web = track("abc", "https://music.youtube.com/watch?v=abc");
        let file = track("", "C:/music/a.mp3");
        assert_eq!(create_target(true, None), CreateTarget::Account);
        assert_eq!(create_target(true, Some(&web)), CreateTarget::Account);
        assert_eq!(create_target(true, Some(&file)), CreateTarget::Local);
        assert_eq!(create_target(false, None), CreateTarget::Local);
        assert_eq!(create_target(false, Some(&web)), CreateTarget::Local);
    }

    #[test]
    fn ratings_prefer_the_newest_reading_and_toggle_off() {
        use LikeStatus::*;
        assert_eq!(known_rating(None, None, None), None);
        assert_eq!(known_rating(None, None, Some(false)), Some(Indifferent));
        assert_eq!(known_rating(None, None, Some(true)), Some(Like));
        // YouTube's reading of the playing song beats the (possibly partial) liked list.
        assert_eq!(
            known_rating(None, Some(Dislike), Some(false)),
            Some(Dislike)
        );
        // A rating set in this session beats both.
        assert_eq!(
            known_rating(Some(Indifferent), Some(Like), Some(true)),
            Some(Indifferent)
        );

        assert_eq!(toggled_rating(Indifferent, Like), Like);
        assert_eq!(toggled_rating(Like, Like), Indifferent);
        assert_eq!(toggled_rating(Like, Dislike), Dislike);
        assert_eq!(toggled_rating(Dislike, Dislike), Indifferent);
    }

    #[test]
    fn one_step_moves() {
        assert_eq!(step_target(3, 0, true), None);
        assert_eq!(step_target(3, 1, true), Some(0));
        assert_eq!(step_target(3, 1, false), Some(2));
        assert_eq!(step_target(3, 2, false), None);
        assert_eq!(step_target(3, 3, true), None);
        let ids = ["a", "b", "c"].map(String::from);
        assert_eq!(moved(&ids, 0, 1), ["b", "a", "c"].map(String::from));
        assert_eq!(moved(&ids, 2, 1), ["a", "c", "b"].map(String::from));
        assert_eq!(moved(&ids, 1, 9), ids);
    }

    #[test]
    fn repeat_all_previous_does_not_duplicate_the_track() {
        let ids = |q: &[Track]| q.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        let (a, b, c) = (track("a", "a"), track("b", "b"), track("c", "c"));
        // Next from A under repeat-all: B plays, A is queued again at the end.
        let mut queue = vec![c.clone(), a.clone()];
        // Previous back to A: its repeat copy goes, B returns to the front.
        drop_repeat_copy(&mut queue, a.key());
        queue.insert(0, b);
        assert_eq!(ids(&queue), ["b", "c"]);
        // An earlier copy the user queued themselves stays; only the last one goes.
        let mut queue = vec![a.clone(), c, a.clone()];
        drop_repeat_copy(&mut queue, a.key());
        assert_eq!(ids(&queue), ["a", "c"]);
        let mut empty = vec![];
        drop_repeat_copy(&mut empty, a.key());
        assert!(empty.is_empty());
    }

    #[test]
    fn reorder_needs_every_set_id() {
        let tracks = [track("a", ""), track("b", "")];
        let mut set_ids = std::collections::HashMap::new();
        set_ids.insert("a".to_owned(), "sa".to_owned());
        assert_eq!(set_id_order(&tracks, &set_ids), None);
        set_ids.insert("b".to_owned(), "sb".to_owned());
        assert_eq!(
            set_id_order(&tracks, &set_ids),
            Some(vec!["sa".to_owned(), "sb".to_owned()])
        );
    }

    #[test]
    fn privacy_labels() {
        assert_eq!(privacy_label("UNLISTED"), "Unlisted");
        assert_eq!(privacy_label("other"), "other");
    }
}

/// Transfers at once; upstream's `DesktopDownloadQueue.WORKERS`.
const DOWNLOAD_WORKERS: usize = 4;

struct DownloadItem {
    track: Track,
    state: DownloadState,
    cancel: Arc<AtomicBool>,
}

enum DownloadState {
    Queued,
    Running(f32),
    Failed(String),
}

/// The sign-in dialog, while it is open (Meiro `signInState`).
#[derive(Default)]
struct SignIn {
    open: bool,
    err: String,
    /// The pasted Cookie header.
    cookie: String,
    /// The browser a session could not be imported from, so the dialog points at pasting.
    import_failed: String,
    /// Set while the sign-in window waits for the user.
    in_window: bool,
    /// Shows the ways to sign in that copy a session from a browser the user keeps using.
    advanced: bool,
    /// The accounts an imported session can act as; the picker shows while this is set.
    accounts: Option<Vec<auth::Channel>>,
    /// The imported cookie, kept private until an account is chosen.
    imported: String,
    /// The browser it came from.
    source: &'static str,
    busy: bool,
    cancel: Arc<AtomicBool>,
}

enum AccountAction {
    SwitchDialog,
    Settings,
    SignOut,
    SignIn,
}

/// One account or channel in a picker: picture, name and detail. `current` marks the one in
/// use with a highlight and a check. Returns true when an enabled row is clicked.
fn account_row(ui: &mut egui::Ui, account: &auth::Channel, enabled: bool, current: bool) -> bool {
    let (rect, row) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 64.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    row.widget_info(|| {
        let name = format!("{} {}", account.label(), account.detail());
        egui::WidgetInfo::selected(egui::Role::Button, enabled, current, name.trim())
    });
    let fill = if current || (row.hovered() && enabled) {
        16
    } else {
        6
    };
    ui.painter()
        .rect_filled(rect, 12.0, widgets::white_alpha(fill));
    if current {
        ui.painter().rect_stroke(
            rect,
            12.0,
            Stroke::new(1.0, widgets::white_alpha(40)),
            egui::StrokeKind::Inside,
        );
    }
    let avatar_rect = Rect::from_min_size(rect.min + Vec2::new(12.0, 12.0), Vec2::splat(40.0));
    avatar(ui, &account.thumbnail, account.label(), avatar_rect);
    let x = avatar_rect.right() + 12.0;
    let mut right = rect.right() - 12.0;
    if current {
        let check = Rect::from_center_size(
            Pos2::new(rect.right() - 26.0, rect.center().y),
            Vec2::splat(20.0),
        );
        widgets::paint(ui.painter(), Icon::Check, check, ACCENT);
        right = check.left() - 8.0;
    }
    let width = right - x;
    let color = if enabled || current { WHITE } else { MUTED };
    fit_text(
        ui.painter(),
        Pos2::new(x, rect.top() + 22.0),
        egui::Align2::LEFT_CENTER,
        account.label(),
        FontId::new(15.0, egui::FontFamily::Name("bold".into())),
        color,
        width,
    );
    fit_text(
        ui.painter(),
        Pos2::new(x, rect.top() + 43.0),
        egui::Align2::LEFT_CENTER,
        account.detail(),
        FontId::proportional(12.5),
        MUTED,
        width,
    );
    enabled && row.clicked()
}

/// The body of a sign-in dialog, as wide as Meiro's.
fn dialog_frame(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    widgets::dialog_card().show(ui, |ui| {
        ui.set_width(520.0);
        ui.spacing_mut().item_spacing.y = 4.0;
        add(ui);
    });
}

/// A round picture, or the first letter of `name` on a disc when there is none.
fn avatar(ui: &egui::Ui, url: &str, name: &str, rect: Rect) {
    let radius = rect.width() / 2.0;
    if url.starts_with("https://") {
        web_image(url.to_owned())
            .fit_to_exact_size(rect.size())
            .corner_radius(radius)
            .paint_at(ui, rect);
        return;
    }
    ui.painter()
        .circle_filled(rect.center(), radius, Color32::from_rgb(78, 88, 70));
    let letter: String = name
        .chars()
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        letter,
        FontId::new(radius, egui::FontFamily::Name("bold".into())),
        WHITE,
    );
}

/// Explanatory text in a dialog.
/// A list popup that hangs below `anchor` while `popup_id` is open in egui's memory (the caller
/// toggles it). It never flips above the anchor, and closes on Escape or per `close`.
fn popup_below_widget(
    popup_id: egui::Id,
    anchor: &egui::Response,
    close: egui::PopupCloseBehavior,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    egui::Popup::from_response(anchor)
        .id(popup_id)
        .open_memory(None)
        .align_alternatives(&[])
        .close_behavior(close)
        .layout(egui::Layout::top_down_justified(Align::LEFT))
        .show(add_contents);
}

fn muted(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(MUTED).size(13.0)).wrap());
}

impl eframe::App for YTDugem {
    /// Runs before each `ui` and keeps ticking while the window is minimized or hidden in the
    /// tray (eframe then runs no UI pass), so playback events and tray actions are still handled.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.events(ctx);
        if services::take_sign_in_rejected() {
            self.toast_warning("Your YouTube sign-in has expired, so public music is shown. Open your account to sign in again.");
        }
        self.tray_step(ctx);
        self.stats_save_step();
        self.library_save_step();
        self.audio_filter_step();
        forget_idle_images(ctx, self.glass.as_ref().and_then(|g| g.twin()));
        let playing = !self.status.paused && !self.status.ended;
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let next_tick = if self.loading {
            Duration::from_millis(100)
        } else if playing {
            if minimized {
                Duration::from_millis(500)
            } else {
                Duration::from_millis(200)
            }
        } else {
            Duration::from_secs(2)
        };
        ctx.request_repaint_after(next_tick);
    }

    fn on_exit(&mut self) {
        self.write_library(true);
        self.stats_on_exit();
        self.history.finish();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

/// Whether `key` with `modifiers` went down this frame as a fresh press, not an OS key repeat.
/// Holding Alt+Right must skip one track, not one per repeat.
fn pressed_once(i: &egui::InputState, modifiers: egui::Modifiers, key: egui::Key) -> bool {
    i.events.iter().any(|e| {
        matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, modifiers: m, .. }
            if *k == key && m.matches_logically(modifiers))
    })
}

/// Volume change per mouse-wheel notch.
const VOLUME_WHEEL_STEP: f64 = 5.0;

/// Wheel notches (up is positive) turned while the pointer is over `rect`. They are taken out of
/// the input, so nothing under `rect` scrolls with them.
fn take_wheel_over(i: &mut egui::InputState, rect: Rect) -> f32 {
    if !i.pointer.hover_pos().is_some_and(|p| rect.contains(p)) {
        return 0.0;
    }
    let notches = i
        .events
        .iter()
        .map(|e| match e {
            egui::Event::MouseWheel { unit, delta, .. } => match unit {
                egui::MouseWheelUnit::Line => delta.y,
                egui::MouseWheelUnit::Point => delta.y / 50.0,
                egui::MouseWheelUnit::Page => delta.y * 10.0,
            },
            _ => 0.0,
        })
        .sum();
    i.events
        .retain(|e| !matches!(e, egui::Event::MouseWheel { .. }));
    i.smooth_scroll_delta = Vec2::ZERO;
    notches
}

impl YTDugem {
    /// One frame of the window; `eframe::App::ui` without the frame, so tests can drive it.
    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        if let Some(gpu) = &self.glass {
            gpu.free_retired();
        }
        let typing = ctx.egui_wants_keyboard_input();
        // Shortcuts that act on the page or playback stay out of text fields and dialogs.
        let blocked = typing || self.dialog_open();
        // A dialog, the palette, an open menu or the focused search box handles Escape itself;
        // the shell only takes it when none of them is showing.
        let escape_taken = self.dialog_open()
            || egui::Popup::is_any_open(ctx)
            || ctx.memory(|m| m.has_focus(search_box::input_id()));
        let (search, local, quit, escape, palette, settings, reload) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::CTRL, egui::Key::F),
                i.consume_key(egui::Modifiers::CTRL, egui::Key::L),
                i.consume_key(egui::Modifiers::CTRL, egui::Key::Q),
                !escape_taken && i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                i.consume_key(egui::Modifiers::CTRL, egui::Key::K),
                i.consume_key(egui::Modifiers::CTRL, egui::Key::Comma),
                !blocked
                    && (i.consume_key(egui::Modifiers::CTRL, egui::Key::R)
                        || i.consume_key(egui::Modifiers::NONE, egui::Key::F5)),
            )
        });
        if reload {
            self.reload_page();
        }
        if settings {
            self.expanded = false;
            self.settings_open = !self.settings_open;
        }
        // `/` jumps to the settings search, unless another field is being typed in.
        if self.settings_open
            && !self.expanded
            && !typing
            && !self.palette_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Slash))
        {
            self.eat_slash = true;
            ctx.memory_mut(|m| m.request_focus(settings_search_id()));
        }
        // The keystroke's text can come in this frame or a later one; the first text after it
        // is dropped if it is that `/`.
        if self.eat_slash {
            ctx.input_mut(|i| {
                let text = i
                    .events
                    .iter()
                    .position(|e| matches!(e, egui::Event::Text(_)));
                if let Some(at) = text {
                    if matches!(&i.events[at], egui::Event::Text(t) if t == "/") {
                        i.events.remove(at);
                    }
                    self.eat_slash = false;
                }
            });
        }
        if palette {
            self.toggle_palette();
        }
        if search {
            self.expanded = false;
            ctx.memory_mut(|m| m.request_focus(search_box::input_id()));
        }
        if local {
            self.navigate(Page::Local);
            ctx.memory_mut(|m| m.request_focus(egui::Id::unique("local-import")));
        }
        if quit {
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if escape {
            self.sheet_back(ctx);
        }
        if let Some(rect) = self.volume_wheel_rect.take() {
            let notches = ctx.input_mut(|i| take_wheel_over(i, rect));
            if notches != 0.0 && !self.dialog_open() {
                self.set_volume(self.library.volume + f64::from(notches) * VOLUME_WHEEL_STEP);
            }
        }
        if !self.dialog_open()
            && ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Extra1))
        {
            self.mouse_back(ctx);
        }
        let play_first = ctx.input_mut(|i| {
            let play = pressed_once(i, egui::Modifiers::CTRL, egui::Key::Enter);
            if !blocked && pressed_once(i, egui::Modifiers::NONE, egui::Key::F11) {
                self.expanded = !self.expanded;
            }
            i.consume_key(egui::Modifiers::CTRL, egui::Key::Enter) && play && !blocked
        });
        if play_first {
            let tracks = match self.page {
                Page::Local => library_view::as_shown(ctx, &self.library.local, "Local music"),
                Page::Search(_) => self.results.clone(),
                Page::Collection(_) => self
                    .collection
                    .as_ref()
                    .map(|c| c.tracks.clone())
                    .unwrap_or_default(),
                _ => vec![],
            };
            if !tracks.is_empty() {
                self.start_tracks(tracks, 0, "Selection");
            }
        }
        if self.expanded && !blocked {
            ctx.input(|i| {
                for (key, pane) in [
                    (egui::Key::L, PlayerPane::Lyrics),
                    (egui::Key::Q, PlayerPane::Queue),
                ] {
                    if !i.modifiers.any() && pressed_once(i, egui::Modifiers::NONE, key) {
                        self.tab = if self.tab == pane {
                            PlayerPane::Main
                        } else {
                            pane
                        };
                    }
                }
            });
        }
        if !blocked {
            ctx.input_mut(|i| {
                let back = pressed_once(i, egui::Modifiers::ALT, egui::Key::ArrowLeft);
                if i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft) && back {
                    self.previous();
                }
                let forward = pressed_once(i, egui::Modifiers::ALT, egui::Key::ArrowRight);
                if i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowRight) && forward {
                    self.skip_next();
                }
                if !i.modifiers.any() && pressed_once(i, egui::Modifiers::NONE, egui::Key::Space) {
                    self.toggle();
                }
                if !i.modifiers.any() && pressed_once(i, egui::Modifiers::NONE, egui::Key::M) {
                    self.toggle_mute();
                }
            });
        }
        // Upstream DesktopPlayerSheet: 360 ms up, 280 ms down, FastOutSlowIn.
        let shown = ctx.animate_bool_with_time_and_easing(
            egui::Id::unique("player-sheet-shown"),
            self.expanded,
            if self.expanded { 0.36 } else { 0.28 },
            egui::emath::easing::cubic_in_out,
        );
        // The page stays drawn while the sheet is dragged down, so it shows behind it.
        if shown < 1.0 || self.sheet_drag > 0.0 {
            if self.account.is_some()
                && self.account_playlists.is_none()
                && !self.account_playlists_loading
            {
                // Song menus offer them under "Add to playlist".
                self.load_account_playlists();
            }
            let page = self.page_under_glass(ui, shown);
            self.floating_bar(ui, page, shown);
        }
        if shown > 0.0 {
            self.expanded_view(ctx, shown);
        }
        self.output_overlay(ctx);
        self.settings_view(ctx);
        self.song_details_modal(ctx);
        self.palette(ctx);
        self.sign_in_dialog(ctx);
        self.switch_account_dialog(ctx);
        self.playlist_dialog(ctx);
        self.download_delete_dialog(ctx);
        self.stats_clear_dialog(ctx);
        self.sign_out_dialog(ctx);
        self.playlist_files_step(ctx);
        self.update_dialog(ctx);
        self.tool_setup_dialog(ctx);
        self.screenshot_step(ctx);
        self.show_toasts(ctx);
    }

    /// The ambient backdrop, the top bar and the page; returns the page's rect, margin included,
    /// for the player bar that floats over it.
    fn page_layers(&mut self, ui: &mut egui::Ui) -> Rect {
        self.ambient_backdrop(ui);
        egui::Panel::top("topbar")
            .exact_size(TOP_BAR_HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(surface(ui, SIDE, 0))
                    .inner_margin(0.0),
            )
            .show(ui, |ui| {
                // The glass never samples the top bar; its space is all the twin pass needs.
                if !live_glass::twin_pass(ui.ctx()) {
                    self.topbar(ui, ui.max_rect());
                }
            });
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(surface(ui, BG, 205))
                    .inner_margin(egui::Margin::same(28)),
            )
            .show(ui, |ui| {
                // The whole panel, margin included: the player bar is placed in it.
                let page = ui.max_rect().expand(28.0);
                // The pull spring advances once a frame, in the window's pass.
                if self.page == Page::Home && !live_glass::twin_pass(ui.ctx()) {
                    self.feed_home_pull(ui, page);
                }
                // One scroll position per page: opening Settings from a scrolled Home page
                // used to land halfway down it.
                let scrolled = egui::ScrollArea::vertical()
                    .id_salt(("page", self.page.clone()))
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        // Centred, at most CONTENT_WIDTH wide.
                        let width = ui.available_width().min(CONTENT_WIDTH);
                        let pad = (ui.available_width() - width) / 2.0;
                        ui.horizontal_top(|ui| {
                            ui.add_space(pad);
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                self.content(ui);
                                // Room to scroll the last row out from under the player bar.
                                ui.add_space(floating_bar::RESERVED);
                            });
                        });
                    });
                // A touchpad's rubber band pulls the offset below zero: still the top.
                self.page_at_top = scrolled.state.unclamped_offset().y <= 0.5;
                page
            })
            .inner
    }
}

/// Translucent pill buttons and combo boxes for controls drawn over the player's artwork backdrop.
/// The query a group's rows are filtered by, or `None` to hide the group. A group whose own
/// name matches shows whole (upstream `SettingsGroup`).
fn group_query(query: &str, group: &str, rows: &[&str]) -> Option<String> {
    if query.is_empty() || group.to_lowercase().contains(query) {
        Some(String::new())
    } else if rows.iter().any(|r| hit(query, r)) {
        Some(query.to_owned())
    } else {
        None
    }
}

fn settings_group_query(
    query: &str,
    active: SettingsSection,
    section: SettingsSection,
    group: &str,
    rows: &[&str],
) -> Option<String> {
    if query.is_empty() && active != section {
        None
    } else {
        group_query(query, group, rows)
    }
}

fn hit(query: &str, title: &str) -> bool {
    query.is_empty() || title.to_lowercase().contains(query)
}

fn settings_group(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.add_space(2.0);
        ui.label(
            RichText::new(title.to_uppercase())
                .size(11.0)
                .color(Color32::from_rgb(132, 136, 142))
                .strong(),
        );
    });
    ui.add_space(6.0);
    let (fill, rim, radius) = if glass(ui) {
        (
            Color32::from_rgb(29, 32, 38),
            Color32::from_rgb(44, 48, 56),
            11.0,
        )
    } else {
        (
            Color32::from_rgb(29, 31, 28),
            Color32::from_rgb(44, 47, 42),
            10.0,
        )
    };
    egui::Frame::new()
        .fill(fill)
        // Clear of the page scrollbar, which sits on the content's right edge.
        .outer_margin(egui::Margin {
            right: 12,
            ..Default::default()
        })
        .stroke(Stroke::new(1.0_f32, rim))
        .corner_radius(radius)
        .inner_margin(egui::Margin::symmetric(16, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            add(ui);
        });
    ui.add_space(20.0);
}

/// Title and explanation on the left, `control` right-aligned (added right to left).
fn setting_row(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    control: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    // Rows after the first are divided by a subtle hairline inside the group card.
    let first = ui.min_rect().height() < 1.0;
    if !first {
        let x = ui.max_rect().x_range();
        let y = ui.cursor().top();
        let divider = if glass(ui) {
            Color32::from_rgb(42, 46, 54)
        } else {
            Color32::from_rgb(41, 44, 39)
        };
        ui.painter().hline(x, y, Stroke::new(1.0_f32, divider));
    }
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(0, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let text = (ui.available_width() * 0.56).max(220.0);
                let label = ui
                    .allocate_ui_with_layout(
                        Vec2::new(text, 0.0),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(text);
                            ui.spacing_mut().item_spacing.y = 3.0;
                            let r = ui.add(
                                egui::Label::new(RichText::new(title).size(14.5).color(WHITE))
                                    .sense(egui::Sense::click()),
                            );
                            if !subtitle.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(subtitle)
                                            .size(12.5)
                                            .color(Color32::from_rgb(156, 158, 154)),
                                    )
                                    .wrap(),
                                );
                            }
                            r
                        },
                    )
                    .inner;
                ui.with_layout(egui::Layout::right_to_left(Align::Center), control);
                label
            })
            .inner
        })
        .inner
}

/// A row with a switch; clicking the title toggles it too. Returns whether it changed.
fn toggle_row(ui: &mut egui::Ui, title: &str, subtitle: &str, on: &mut bool) -> bool {
    let mut changed = false;
    let label = setting_row(ui, title, subtitle, |ui| {
        changed |= toggle_switch(ui, on, title).clicked();
    });
    if label.clicked() {
        *on = !*on;
        changed = true;
    }
    if label.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    changed
}

fn toggle_switch(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(38.0, 21.0), egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, label));
    let t = ui.ctx().animate_bool(response.id, *on);
    let track = if *on {
        if response.hovered() {
            Color32::from_rgb(192, 222, 172)
        } else {
            ACCENT
        }
    } else {
        widgets::white_alpha(if response.hovered() { 34 } else { 22 })
    };
    let stroke = if *on {
        Stroke::NONE
    } else {
        Stroke::new(1.0, widgets::white_alpha(28))
    };
    ui.painter()
        .rect(rect, 10.5, track, stroke, egui::StrokeKind::Inside);
    let knob = egui::pos2(
        egui::lerp((rect.left() + 10.5)..=(rect.right() - 10.5), t),
        rect.center().y,
    );
    ui.painter().circle_filled(
        knob,
        7.5,
        if *on {
            Color32::from_rgb(18, 22, 16)
        } else {
            Color32::from_gray(218)
        },
    );
    response
}

/// Size of one caption button.
const CAPTION: Vec2 = Vec2::new(44.0, 26.0);

/// Windows-style caption buttons at the top-right: flat, a light wash on hover and red behind
/// Close, 1 px glyphs, and the restore glyph while maximized.
fn window_controls(ui: &mut egui::Ui, bar: Rect) {
    let maximized = ui.ctx().input(|s| s.viewport().maximized.unwrap_or(false));
    let labels = [
        "Minimize",
        if maximized {
            "Restore down"
        } else {
            "Maximize"
        },
        "Close",
    ];
    for (i, label) in labels.into_iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(bar.right() - CAPTION.x * (3 - i) as f32, bar.top()),
            CAPTION,
        );
        let response = ui.interact(
            r,
            ui.make_persistent_id(("caption", i)),
            egui::Sense::click(),
        );
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        let close = i == 2;
        let pressed = response.is_pointer_button_down_on();
        if response.hovered() {
            let fill = match (close, pressed) {
                (true, false) => Color32::from_rgb(196, 43, 28),
                (true, true) => Color32::from_rgb(160, 32, 22),
                (false, false) => widgets::white_alpha(20),
                (false, true) => widgets::white_alpha(32),
            };
            ui.painter().rect_filled(r, 0.0, fill);
        }
        let color = if response.hovered() {
            Color32::WHITE
        } else {
            Color32::from_gray(200)
        };
        let stroke = Stroke::new(1.0_f32, color);
        let c = r.center();
        let s = 5.0;
        let p = ui.painter();
        match i {
            0 => {
                p.hline((c.x - s)..=(c.x + s), c.y, stroke);
            }
            1 if maximized => {
                let front = Rect::from_center_size(c + Vec2::new(-1.0, 1.0), Vec2::splat(8.0));
                p.rect_stroke(front, 1.0, stroke, egui::StrokeKind::Middle);
                // The back window shows only above and to the right of the front one.
                let (t, rgt) = (front.top() - 2.0, front.right() + 2.0);
                p.line_segment(
                    [Pos2::new(front.left() + 2.0, t), Pos2::new(rgt, t)],
                    stroke,
                );
                p.line_segment(
                    [Pos2::new(rgt, t), Pos2::new(rgt, front.bottom() - 2.0)],
                    stroke,
                );
            }
            1 => {
                let square = Rect::from_center_size(c, Vec2::splat(2.0 * s));
                p.rect_stroke(square, 1.0, stroke, egui::StrokeKind::Middle);
            }
            _ => {
                p.line_segment([c - Vec2::splat(s), c + Vec2::splat(s)], stroke);
                p.line_segment([c + Vec2::new(s, -s), c + Vec2::new(-s, s)], stroke);
            }
        }
        if response.clicked() {
            let ctx = ui.ctx();
            match i {
                0 => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                1 => ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized)),
                _ => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }
    }
}

fn soft_controls(ui: &mut egui::Ui) {
    let w = &mut ui.visuals_mut().widgets;
    for (state, alpha) in [
        (&mut w.inactive, 16),
        (&mut w.hovered, 30),
        (&mut w.active, 40),
        (&mut w.open, 30),
    ] {
        state.weak_bg_fill = widgets::white_alpha(alpha);
        state.bg_fill = widgets::white_alpha(alpha);
        state.bg_stroke = Stroke::NONE;
        state.corner_radius = egui::CornerRadius::same(14);
        state.fg_stroke.color = WHITE;
    }
    ui.spacing_mut().button_padding = Vec2::new(12.0, 5.0);
    // A switched-on toggle (Translate, AutoPlay) reads as a solid light pill.
    let selection = &mut ui.visuals_mut().selection;
    selection.bg_fill = Color32::from_gray(236);
    selection.stroke.color = Color32::from_rgb(20, 21, 19);
}
/// Sizes and glyphs of the transport row (see `YTDugem::transport_buttons`).
struct Transport {
    side: f32,
    skip: f32,
    play: f32,
    previous: Icon,
    next: Icon,
    extras: bool,
}
fn region<R>(ui: &mut egui::Ui, rect: Rect, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(Align::LEFT)),
    );
    f(&mut child)
}
/// Paint `text` on one line, ending in "…" where it would pass `max_width`. Measured, not
/// counted: a CJK title is about twice as wide per character as a Latin one, so cutting at a
/// character count let it run over the row's menu button.
fn fit_text(
    painter: &egui::Painter,
    pos: Pos2,
    anchor: egui::Align2,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> Rect {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(font, color),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max_width.max(8.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = painter.layout_job(job);
    let rect = anchor.anchor_size(pos, galley.size());
    painter.galley(rect.min, galley, color);
    rect
}
fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    } else {
        s.into()
    }
}
/// A round icon button whose label is its tooltip; disabled buttons dim instead of vanishing.
fn icon_action(ui: &mut egui::Ui, enabled: bool, icon: Icon, label: &str) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| widgets::button(ui, icon, 36.0, false, label))
        .inner
}
fn toolbar_divider(ui: &mut egui::Ui) {
    ui.add_space(6.0);
    let (sep, _) = ui.allocate_exact_size(Vec2::new(1.0, 22.0), egui::Sense::hover());
    ui.painter().rect_filled(sep, 0.0, Color32::from_gray(63));
    ui.add_space(6.0);
}
fn draw_cover(
    ui: &mut egui::Ui,
    t: &Track,
    r: Rect,
    texture: Option<Option<&egui::TextureHandle>>,
) {
    draw_image(ui, &t.thumbnail, r, texture.flatten());
}
/// Paints the Discord activity card as Discord's dark theme draws it on a profile, then the
/// member-list line that `lead_with_song` picks.
fn discord_preview(
    ui: &mut egui::Ui,
    card: &crate::discord::Card,
    track: &crate::model::Track,
    position: f64,
    duration: f64,
    cover: Option<&egui::TextureHandle>,
) {
    const SURFACE: Color32 = Color32::from_rgb(43, 45, 49);
    const TEXT: Color32 = Color32::from_rgb(242, 243, 245);
    const SOFT: Color32 = Color32::from_rgb(181, 186, 193);
    const CONTROL: Color32 = Color32::from_rgb(78, 80, 88);
    const PAD: f32 = 12.0;
    const ART: f32 = 64.0;
    const BUTTON: f32 = 32.0;
    let bold = |size| FontId::new(size, egui::FontFamily::Name("bold".into()));
    let regular = |size| FontId::proportional(size);
    let painter = ui.painter().clone();
    let text = |pos: Pos2, s: &str, font: FontId, color, width: f32, anchor: egui::Align2| {
        let mut job = egui::text::LayoutJob::simple_singleline(s.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let galley = painter.layout_job(job);
        let rect = anchor.anchor_size(pos, galley.size());
        painter.galley(rect.min, galley, color);
    };
    let clock = |s: f64| {
        let s = s.max(0.0) as u64;
        format!("{:02}:{:02}", s / 60, s % 60)
    };

    // As sent: the YouTube Music button only for YouTube Music tracks.
    let buttons: Vec<String> = (0..2)
        .filter(|&i| card.buttons[i])
        .filter(|&i| i == 1 || track.source.starts_with("https://music.youtube.com/"))
        .map(|i| card.button_label(i, track))
        .collect();
    let width = ui.available_width().min(340.0);
    let mut height = PAD + 16.0 + 10.0 + ART + PAD;
    if !buttons.is_empty() {
        height += 12.0 + buttons.len() as f32 * (BUTTON + 8.0) - 8.0;
    }
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    painter.rect_filled(rect, 8.0, SURFACE);
    let inner = rect.shrink(PAD);

    let name = card.name.trim();
    let name = if name.is_empty() {
        crate::discord::APP_NAME
    } else {
        name
    };
    let heading = format!("{} {}", card.activity.verb(), name);
    text(
        inner.left_top(),
        &heading,
        bold(13.0),
        TEXT,
        inner.width() - 28.0,
        egui::Align2::LEFT_TOP,
    );
    for i in 0..3 {
        let x = inner.right() - 2.0 - i as f32 * 6.0;
        painter.circle_filled(Pos2::new(x, inner.top() + 8.0), 1.6, SOFT);
    }

    let art = Rect::from_min_size(inner.left_top() + Vec2::new(0.0, 26.0), Vec2::splat(ART));
    draw_image(ui, &track.thumbnail, art, cover);
    let x = art.right() + 12.0;
    let column = inner.right() - x;
    let title = nonempty_or(&track.title, "Unknown title");
    let artist = nonempty_or(&track.artist, "Unknown artist");
    text(
        Pos2::new(x, art.top() + 4.0),
        title,
        bold(15.0),
        TEXT,
        column,
        egui::Align2::LEFT_TOP,
    );
    text(
        Pos2::new(x, art.top() + 24.0),
        artist,
        regular(13.0),
        SOFT,
        column,
        egui::Align2::LEFT_TOP,
    );
    if duration > 0.0 {
        let y = art.bottom() - 10.0;
        let mono = FontId::monospace(12.5);
        let elapsed = clock(position.min(duration));
        let total = clock(duration);
        text(
            Pos2::new(x, y),
            &elapsed,
            mono.clone(),
            TEXT,
            60.0,
            egui::Align2::LEFT_CENTER,
        );
        text(
            Pos2::new(inner.right(), y),
            &total,
            mono,
            TEXT,
            60.0,
            egui::Align2::RIGHT_CENTER,
        );
        let bar = Rect::from_min_max(
            Pos2::new(x + 48.0, y - 2.0),
            Pos2::new(inner.right() - 48.0, y + 2.0),
        );
        if bar.width() > 0.0 {
            painter.rect_filled(bar, 2.0, CONTROL);
            let done = (position / duration).clamp(0.0, 1.0) as f32;
            let mut fill = bar;
            fill.set_width(bar.width() * done);
            painter.rect_filled(fill, 2.0, TEXT);
        }
    }

    let mut y = art.bottom() + 12.0;
    for label in &buttons {
        let button =
            Rect::from_min_size(Pos2::new(inner.left(), y), Vec2::new(inner.width(), BUTTON));
        painter.rect_filled(button, 8.0, CONTROL);
        text(
            button.center(),
            label,
            bold(14.0),
            TEXT,
            button.width() - 16.0,
            egui::Align2::CENTER_CENTER,
        );
        y += BUTTON + 8.0;
    }

    // Members lists show one line, and `status_display_type` decides which.
    ui.add_space(10.0);
    let lead = if card.lead_with_song { title } else { artist };
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, 36.0), egui::Sense::hover());
    let avatar = Pos2::new(row.left() + 16.0, row.center().y);
    painter.circle_filled(avatar, 16.0, CONTROL);
    painter.circle_filled(
        avatar + Vec2::new(11.0, 11.0),
        5.0,
        Color32::from_rgb(35, 165, 90),
    );
    let x = row.left() + 42.0;
    text(
        Pos2::new(x, row.top() + 1.0),
        "You",
        bold(14.0),
        TEXT,
        width - 42.0,
        egui::Align2::LEFT_TOP,
    );
    text(
        Pos2::new(x, row.bottom() - 1.0),
        &format!("{} {}", card.activity.verb(), lead),
        regular(12.0),
        SOFT,
        width - 42.0,
        egui::Align2::LEFT_BOTTOM,
    );
}

fn nonempty_or<'a>(s: &'a str, fallback: &'a str) -> &'a str {
    let s = s.trim();
    if s.is_empty() {
        fallback
    } else {
        s
    }
}

fn draw_image(ui: &mut egui::Ui, url: &str, r: Rect, texture: Option<&egui::TextureHandle>) {
    // A few shared buckets so rows and cards reuse one cached download each.
    let web_uri = || {
        let px = r.width().max(r.height()) * ui.ctx().pixels_per_point();
        let px = if px <= 120.0 {
            120
        } else if px <= 240.0 {
            240
        } else {
            544
        };
        artwork_at(url, px)
    };
    // Off-screen cards (long shelves, scrolled lists) would otherwise all download at once, so
    // only pictures within a screen of the window start loading, and only shown ones are drawn.
    if !ui.is_rect_visible(r) {
        let near = ui.ctx().content_rect();
        let near = near.expand2(near.size());
        let textured = texture.is_some() && !live_glass::twin_pass(ui.ctx());
        if !textured && url.starts_with("https://") && near.intersects(r) {
            let _ = web_image(web_uri()).load_for_size(ui.ctx(), r.size());
        }
        return;
    }
    // The window's own textures are unknown to Liquid Glass's twin pass; it loads `url` instead.
    if let Some(tex) = texture.filter(|_| !live_glass::twin_pass(ui.ctx())) {
        egui::Image::new(tex)
            .uv(cover_uv(tex.size_vec2(), r.size()))
            .fit_to_exact_size(r.size())
            .corner_radius(8.0)
            .paint_at(ui, r);
    } else if url.starts_with("https://") {
        let image = web_image(web_uri())
            .fit_to_exact_size(r.size())
            .corner_radius(8.0);
        // egui paints a failed picture as a red warning sign; it gets the plain cover instead.
        match image.load_for_size(ui.ctx(), r.size()) {
            Err(_) => placeholder_cover(ui, r),
            Ok(egui::load::TexturePoll::Ready { texture }) => {
                image.uv(cover_uv(texture.size, r.size())).paint_at(ui, r);
            }
            Ok(egui::load::TexturePoll::Pending { .. }) => {
                image.paint_at(ui, r);
            }
        }
    } else {
        placeholder_cover(ui, r);
    }
}

/// The cover drawn where there is no picture: the app's logo on a dark tile.
fn placeholder_cover(ui: &egui::Ui, r: Rect) {
    ui.painter()
        .rect_filled(r, 8.0, Color32::from_rgb(51, 53, 48));
    // The shorter side: a 16:9 card shrunk by its width would turn inside out.
    let inset = r.width().min(r.height()) * 0.3;
    widgets::paint(ui.painter(), Icon::Logo, r.shrink(inset), MUTED);
}

/// How long a web picture stays loaded after it was last drawn.
const IMAGE_IDLE: Duration = Duration::from_secs(180);

/// When each web picture was last drawn, and when idle ones were last forgotten.
static DRAWN_IMAGES: Mutex<(BTreeMap<String, Instant>, Option<Instant>)> =
    Mutex::new((BTreeMap::new(), None));

/// A picture from the web. egui keeps every picture it loaded for the whole session, so this
/// notes when it was drawn and `forget_idle_images` releases the ones no longer shown.
fn web_image(uri: String) -> egui::Image<'static> {
    if let Ok(mut drawn) = DRAWN_IMAGES.lock() {
        match drawn.0.get_mut(&uri) {
            Some(at) => *at = Instant::now(),
            None => {
                drawn.0.insert(uri.clone(), Instant::now());
            }
        }
    }
    egui::Image::new(uri)
}

/// Releases the download, pixels and texture of web pictures not drawn for `IMAGE_IDLE`,
/// checking twice a minute. Pages left behind, and everything while the window sits in the
/// tray, then stop holding memory; they load again when shown. Liquid Glass's `twin` keeps its
/// own textures of them.
fn forget_idle_images(ctx: &egui::Context, twin: Option<&egui::Context>) {
    let now = Instant::now();
    let stale = match DRAWN_IMAGES.lock() {
        Ok(mut drawn) if drawn.1.is_none_or(|at| now - at >= Duration::from_secs(30)) => {
            drawn.1 = Some(now);
            take_idle(&mut drawn.0, now)
        }
        _ => return,
    };
    forget_images(ctx, twin, stale);
}

/// Releases every web picture drawn so far, so the next draw downloads it again. egui keeps a
/// failed download for the whole session, so without this a refresh would leave it blank.
fn forget_drawn_images(ctx: &egui::Context, twin: Option<&egui::Context>) {
    let drawn = match DRAWN_IMAGES.lock() {
        Ok(mut drawn) => std::mem::take(&mut drawn.0),
        Err(_) => return,
    };
    forget_images(ctx, twin, drawn.into_keys());
}

fn forget_images(
    ctx: &egui::Context,
    twin: Option<&egui::Context>,
    uris: impl IntoIterator<Item = String>,
) {
    for uri in uris {
        ctx.forget_image(&uri);
        if let Some(twin) = twin {
            twin.forget_image(&uri);
        }
    }
}

fn take_idle(drawn: &mut BTreeMap<String, Instant>, now: Instant) -> Vec<String> {
    let mut idle = vec![];
    drawn.retain(|uri, at| {
        let keep = now.saturating_duration_since(*at) < IMAGE_IDLE;
        if !keep {
            idle.push(uri.clone());
        }
        keep
    });
    idle
}

/// Upstream `artworkAt`: ask YouTube's image hosts for the size actually drawn instead of the
/// largest thumbnail, by rewriting `w<N>-h<N>` and, on Google image hosts, `=s<N>`.
fn artwork_at(url: &str, px: u32) -> String {
    fn digits(s: &str) -> usize {
        s.bytes().take_while(u8::is_ascii_digit).count()
    }
    let host = url
        .split("://")
        .nth(1)
        .unwrap_or("")
        .split(['/', ':', '?'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let google = ["ggpht.com", "googleusercontent.com"]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")));
    let mut out = String::with_capacity(url.len());
    let mut rest = url;
    while !rest.is_empty() {
        if let Some(tail) = rest.strip_prefix('w') {
            let w = digits(tail);
            if w > 0 && tail[w..].starts_with("-h") {
                let h = digits(&tail[w + 2..]);
                if h > 0 {
                    out.push_str(&format!("w{px}-h{px}"));
                    rest = &tail[w + 2 + h..];
                    continue;
                }
            }
        }
        if google {
            if let Some(tail) = rest.strip_prefix("=s") {
                let s = digits(tail);
                if s > 0 {
                    out.push_str(&format!("=s{px}"));
                    rest = &tail[s..];
                    continue;
                }
            }
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Inner margin of a text field. egui 0.37 derives it from `button_padding`, which this app sets
/// large for buttons. The sides clear the 12 px corner radius, so text never touches the curve.
const TEXT_MARGIN: egui::Margin = egui::Margin::symmetric(10, 2);

/// The Settings page's search field, focused by `/`.
fn settings_search_id() -> egui::Id {
    egui::Id::unique("settings_search")
}

/// A text field that paints no background or outline of its own, with the egui 0.31 margin.
/// Its container (a search pill) already pads it, so it keeps the narrow sides.
fn bare_text_frame() -> egui::Frame {
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2))
}

/// egui 0.32 to 0.37 changed several defaults (rounder, larger, slower widgets, a rubber-banding
/// trackpad scroll). The layout here was tuned against 0.31, so those values are kept.
fn legacy_look(style: &mut egui::Style) {
    use egui::style::{HandleShape, WidgetVisuals, Widgets};
    let gray = Color32::from_gray;
    let widget =
        |weak_bg: u8, bg: u8, bg_stroke: Stroke, fg_stroke: Stroke, radius: u8, expansion: f32| {
            WidgetVisuals {
                weak_bg_fill: gray(weak_bg),
                bg_fill: gray(bg),
                bg_stroke,
                fg_stroke,
                corner_radius: egui::CornerRadius::same(radius),
                expansion,
            }
        };
    style.animation_time = 1.0 / 12.0;
    style.spacing.interact_size = Vec2::new(40.0, 18.0);
    style.spacing.scroll.kinetic.rubber_band = false;
    style.visuals.handle_shape = HandleShape::Circle;
    // Placeholders are muted, as upstream's `DesktopSecondary`, so an empty field reads as empty.
    style.visuals.weak_text_color = Some(MUTED);
    style.visuals.widgets = Widgets {
        noninteractive: widget(
            27,
            27,
            Stroke::new(1.0_f32, gray(60)),
            Stroke::new(1.0_f32, gray(140)),
            2,
            0.0,
        ),
        inactive: widget(
            60,
            60,
            Stroke::NONE,
            Stroke::new(1.0_f32, gray(180)),
            2,
            0.0,
        ),
        hovered: widget(
            70,
            70,
            Stroke::new(1.0_f32, gray(150)),
            Stroke::new(1.5_f32, gray(240)),
            3,
            1.0,
        ),
        active: widget(
            55,
            55,
            Stroke::new(1.0_f32, Color32::WHITE),
            Stroke::new(2.0_f32, Color32::WHITE),
            2,
            1.0,
        ),
        open: widget(
            45,
            27,
            Stroke::new(1.0_f32, gray(60)),
            Stroke::new(1.0_f32, gray(210)),
            2,
            0.0,
        ),
    };
}

/// Downward shift, in em, that lines a fallback face's baseline up with the primary's.
/// epaint centers each face's row height inside the primary's, so faces whose
/// ascent/descent/leading balance differs (CJK vs Inter) otherwise sit on another baseline.
fn baseline_shift_em(primary: &[u8], fallback: &[u8]) -> Option<f32> {
    use skrifa::instance::{LocationRef, Size};
    use skrifa::MetadataProvider;
    let metrics = |bytes: &[u8]| {
        let m = skrifa::FontRef::from_index(bytes, 0)
            .ok()?
            .metrics(Size::unscaled(), LocationRef::default());
        let em = f32::from(m.units_per_em);
        (em > 0.0).then(|| (m.ascent / em, (m.ascent - m.descent + m.leading) / em))
    };
    let (ascent_p, height_p) = metrics(primary)?;
    let (ascent_f, height_f) = metrics(fallback)?;
    Some(ascent_p - (ascent_f + 0.5 * (height_p - height_f)))
}

/// The app's fonts, built once: the system fallback fonts are tens of megabytes, and the window
/// and Liquid Glass's twin context share the same `Arc`ed bytes.
fn font_definitions() -> egui::FontDefinitions {
    static FONTS: std::sync::LazyLock<egui::FontDefinitions> =
        std::sync::LazyLock::new(build_font_definitions);
    FONTS.clone()
}

fn build_font_definitions() -> egui::FontDefinitions {
    let inter_regular: &'static [u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "inter".into(),
        Arc::new(egui::FontData::from_static(inter_regular)),
    );
    fonts.font_data.insert(
        "inter-semibold".into(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/Inter-SemiBold.ttf"
        ))),
    );
    fonts
        .families
        .get_mut(&egui::FontFamily::Proportional)
        .unwrap()
        .insert(0, "inter".into());
    // Inter has no CJK glyphs, emoji or most symbols; fall back to fonts the system ships so
    // Japanese/Chinese/Korean titles and shelf titles like "Rain + Feels ☔" render instead of
    // empty boxes. One font per group, first one found wins. Emoji draw in one colour: epaint
    // is built without colour-font support and uses the outlines.
    let groups: [(&str, &[&str]); 5] = [
        (
            "cjk-0",
            &[
                r"C:\Windows\Fonts\YuGothM.ttc",
                r"C:\Windows\Fonts\meiryo.ttc",
                r"C:\Windows\Fonts\msgothic.ttc",
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            ],
        ),
        (
            "cjk-1",
            &[r"C:\Windows\Fonts\msyh.ttc", r"C:\Windows\Fonts\simsun.ttc"],
        ),
        ("cjk-2", &[r"C:\Windows\Fonts\malgun.ttf"]),
        (
            "emoji",
            &[
                r"C:\Windows\Fonts\seguiemj.ttf",
                "/usr/share/fonts/truetype/noto/NotoEmoji-Regular.ttf",
                "/usr/share/fonts/noto/NotoEmoji-Regular.ttf",
            ],
        ),
        ("symbols", &[r"C:\Windows\Fonts\seguisym.ttf"]),
    ];
    for (name, paths) in groups {
        if let Some(bytes) = paths.iter().find_map(|p| std::fs::read(p).ok()) {
            let name = name.to_owned();
            let y_offset_factor = baseline_shift_em(inter_regular, &bytes).unwrap_or(0.0);
            let data = egui::FontData::from_owned(bytes).tweak(egui::FontTweak {
                y_offset_factor,
                ..Default::default()
            });
            fonts.font_data.insert(name.clone(), Arc::new(data));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(family).or_default().push(name.clone());
            }
        }
    }
    widgets::install_icon_fonts(&mut fonts);
    let mut bold = vec!["inter-semibold".into()];
    bold.extend(fonts.families[&egui::FontFamily::Proportional].clone());
    fonts
        .families
        .insert(egui::FontFamily::Name("bold".into()), bold);
    fonts
}

fn configure_style(ctx: &egui::Context, theme: store::Theme) {
    egui_extras::install_image_loaders(ctx);
    crate::image_cache::install(ctx);
    // Once a picture is on the GPU, drop its downloaded bytes and decoded pixels.
    ctx.options_mut(|o| o.reduce_texture_memory = true);
    ctx.set_fonts(font_definitions());
    apply_theme(ctx, theme);
}

fn theme_id() -> egui::Id {
    egui::Id::unique("ytdugem-theme")
}

/// Whether the Liquid Glass theme is on; free drawing helpers read it from the context.
fn glass(ui: &egui::Ui) -> bool {
    ui.ctx()
        .data(|d| d.get_temp::<store::Theme>(theme_id()))
        .is_some_and(|t| t == store::Theme::LiquidGlass)
}

/// Rebuilds the global style for `theme` from scratch, so switching back leaves nothing behind.
fn apply_theme(ctx: &egui::Context, theme: store::Theme) {
    ctx.data_mut(|d| d.insert_temp(theme_id(), theme));
    let mut style = egui::Style {
        visuals: egui::Visuals::dark(),
        ..Default::default()
    };
    legacy_look(&mut style);
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = Color32::from_rgb(35, 36, 33);
    style.visuals.override_text_color = Some(WHITE);
    style.visuals.faint_bg_color = widgets::white_alpha(8);
    style.visuals.extreme_bg_color = Color32::from_rgb(31, 32, 29);
    style.visuals.selection.bg_fill = Color32::from_gray(65);
    style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(43, 44, 40);
    style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(43, 44, 40);
    style.visuals.widgets.hovered.bg_fill = Color32::from_gray(64);
    style.visuals.widgets.active.bg_fill = Color32::from_gray(75);
    style.spacing.item_spacing = Vec2::new(10.0, 10.0);
    style.spacing.button_padding = Vec2::new(12.0, 8.0);
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(15.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(15.0));
    if theme == store::Theme::LiquidGlass {
        liquid_glass_look(&mut style);
    }
    ctx.set_global_style(style);
}

/// Liquid Glass: translucent fills that let the ambient backdrop through, a bright hairline rim
/// on every control, and the larger, continuous corners of Apple's design language.
fn liquid_glass_look(style: &mut egui::Style) {
    let v = &mut style.visuals;
    v.panel_fill = Color32::TRANSPARENT;
    v.window_fill = Color32::from_rgba_unmultiplied(38, 42, 50, 222);
    v.window_stroke = Stroke::new(1.0_f32, widgets::white_alpha(46));
    v.window_corner_radius = egui::CornerRadius::same(20);
    v.menu_corner_radius = egui::CornerRadius::same(14);
    v.window_shadow = egui::epaint::Shadow {
        offset: [0, 14],
        blur: 40,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    v.popup_shadow = egui::epaint::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(100),
    };
    v.faint_bg_color = widgets::white_alpha(6);
    v.extreme_bg_color = Color32::from_black_alpha(70);
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(150, 190, 255, 70);
    v.selection.stroke.color = WHITE;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, widgets::white_alpha(18));
    v.widgets.noninteractive.corner_radius = egui::CornerRadius::same(12);
    for (state, fill, rim) in [
        (&mut v.widgets.inactive, 10, 0),
        (&mut v.widgets.hovered, 20, 60),
        (&mut v.widgets.active, 30, 100),
        (&mut v.widgets.open, 18, 60),
    ] {
        state.weak_bg_fill = widgets::white_alpha(fill);
        state.bg_fill = widgets::white_alpha(fill);
        state.bg_stroke = Stroke::new(1.0_f32, widgets::white_alpha(rim));
        state.corner_radius = egui::CornerRadius::same(12);
    }
}

/// The app's bold face at `size`.
fn bold(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("bold".into()))
}

/// The region of an `image`-sized texture that fills `target` without stretching: centered,
/// cropping whichever side is too long.
fn cover_uv(image: Vec2, target: Vec2) -> Rect {
    let (image_aspect, target_aspect) = (image.x / image.y, target.x / target.y);
    let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    if !(image_aspect.is_finite() && target_aspect.is_finite())
        || image_aspect <= 0.0
        || target_aspect <= 0.0
    {
        return full;
    }
    let size = if target_aspect > image_aspect {
        Vec2::new(1.0, image_aspect / target_aspect)
    } else {
        Vec2::new(target_aspect / image_aspect, 1.0)
    };
    Rect::from_center_size(Pos2::new(0.5, 0.5), size)
}

/// A list row's hover or now-playing tint. Liquid Glass rounds it concentric with the 8 px
/// corners of the artwork inset in the row.
/// Whether a YouTube track that mpv could not open gets one more try on a fresh stream URL:
/// YouTube's media server now and then refuses a URL its player request just gave. Only when it
/// failed to start (not a connection lost mid-song), and once a minute, so a track that cannot
/// play ends with an error instead of a loop.
fn should_reopen(t: &Track, position: f64, reopened: Option<&(String, Instant)>) -> bool {
    let recent =
        reopened.is_some_and(|(key, at)| key == t.key() && at.elapsed() < Duration::from_secs(60));
    is_youtube_track(t) && position < 1.0 && !recent
}

/// How long the pointer rests on a song row before its stream is resolved ahead of the click.
const WARM_DWELL: f32 = 0.15;

/// Resolve a song row's stream while the pointer rests on it or presses it, so the click that
/// follows plays from the cache instead of waiting on YouTube.
fn warm_on_hover(
    ui: &egui::Ui,
    response: &egui::Response,
    track: &Track,
    options: crate::player::StreamOptions,
) {
    if !response.hovered() || !track.source.starts_with("https://") {
        return;
    }
    let still = ui.input(|i| i.pointer.time_since_last_movement());
    if still >= WARM_DWELL || response.is_pointer_button_down_on() {
        crate::player::warm_stream(&track.source, options);
    } else {
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f32(WARM_DWELL - still));
    }
}

fn row_highlight(ui: &egui::Ui, rect: Rect, classic_radius: f32, active: bool) {
    // white_alpha is perceptual: over the darker glass page, Classic's tint reads as a grey slab.
    let (radius, alpha) = match (glass(ui), active) {
        (true, true) => (13.0, 9),
        (true, false) => (13.0, 5),
        (false, true) => (classic_radius, 15),
        (false, false) => (classic_radius, 8),
    };
    ui.painter()
        .rect_filled(rect, radius, widgets::white_alpha(alpha));
}

/// The page and top bar surfaces: opaque in Classic, tinted glass in Liquid Glass.
fn surface(ui: &egui::Ui, classic: Color32, alpha: u8) -> Color32 {
    if glass(ui) {
        Color32::from_rgba_unmultiplied(16, 18, 24, alpha)
    } else {
        classic
    }
}

/// The hairline between surfaces.
fn divider(ui: &egui::Ui, classic: u8) -> Stroke {
    if glass(ui) {
        Stroke::new(1.0_f32, widgets::white_alpha(14))
    } else {
        Stroke::new(1.0_f32, Color32::from_gray(classic))
    }
}

/// A floating glass slab: soft shadow, translucent body, a lighter upper half catching the light
/// and a bright rim.
fn glass_slab(painter: &egui::Painter, rect: Rect, radius: f32, alpha: u8) {
    painter.add(
        egui::epaint::Shadow {
            offset: [0, 10],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(100),
        }
        .as_shape(rect, radius),
    );
    painter.rect_filled(
        rect,
        radius,
        Color32::from_rgba_unmultiplied(34, 38, 46, alpha),
    );
    // The sheen fades from the top edge to nothing at the middle, inside the rounded outline.
    let mut outline = vec![];
    egui::epaint::tessellator::path::rounded_rectangle(
        &mut outline,
        egui::epaint::RoundedRect::new(rect, radius),
    );
    let mut sheen = egui::Mesh::default();
    sheen.colored_vertex(rect.center(), Color32::TRANSPARENT);
    for p in &outline {
        let t = ((rect.center().y - p.y) / (rect.height() / 2.0)).clamp(0.0, 1.0);
        sheen.colored_vertex(*p, widgets::white_alpha((t * 26.0) as u8));
    }
    let n = outline.len() as u32;
    for i in 0..n {
        sheen.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(sheen);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0_f32, widgets::white_alpha(64)),
        egui::StrokeKind::Inside,
    );
}

fn heading(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text)
        .font(FontId::new(size, egui::FontFamily::Name("bold".into())))
        .color(WHITE)
}
fn merge_shelves(existing: &mut Vec<HomeShelf>, incoming: Vec<HomeShelf>) {
    for shelf in incoming {
        if shelf.items.is_empty() {
            continue;
        }
        let keys: Vec<_> = shelf
            .items
            .iter()
            .filter_map(|i| i.browse_id.as_deref())
            .collect();
        let duplicate = existing.iter().any(|old| {
            old.title.eq_ignore_ascii_case(&shelf.title)
                || (!keys.is_empty()
                    && old
                        .items
                        .iter()
                        .filter_map(|i| i.browse_id.as_deref())
                        .filter(|k| keys.contains(k))
                        .count()
                        * 10
                        >= old.items.len().min(keys.len()) * 6)
        });
        if !duplicate {
            existing.push(shelf);
        }
    }
}

/// Where to fetch the player's artwork, best first. Library and search thumbnails are usually
/// 60–120 px (`=w120-h120`), which went blurry stretched over the Now Playing artwork, so the
/// image hosts are asked for a large copy; the stored URL stays as the fallback.
fn artwork_candidates(url: &str) -> Vec<String> {
    let mut out = vec![];
    let video = url
        .strip_prefix("https://i.ytimg.com/vi/")
        .and_then(|rest| rest.split_once('/'))
        .map(|(id, _)| id);
    if let Some(id) = video {
        out.push(format!("https://i.ytimg.com/vi/{id}/maxresdefault.jpg"));
    } else {
        out.push(artwork_at(url, 1200));
    }
    if !out.iter().any(|u| u == url) {
        out.push(url.to_owned());
    }
    out
}

fn artwork_client() -> anyhow::Result<reqwest::blocking::Client> {
    static CLIENT: std::sync::LazyLock<reqwest::Result<reqwest::blocking::Client>> =
        std::sync::LazyLock::new(|| {
            reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(15))
                .build()
        });
    CLIENT
        .as_ref()
        .map(Clone::clone)
        .map_err(|e| anyhow::anyhow!("Could not start the HTTP client: {e}"))
}

fn load_artwork(url: &str) -> anyhow::Result<(egui::ColorImage, egui::ColorImage)> {
    use std::io::Read;
    let client = artwork_client()?;
    let mut last = None;
    let mut bytes = vec![];
    for candidate in artwork_candidates(url) {
        match client
            .get(&candidate)
            .send()
            .and_then(|r| r.error_for_status())
        {
            Ok(response) => {
                bytes.clear();
                response.take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
                last = None;
                break;
            }
            Err(e) => last = Some(e),
        }
    }
    if let Some(e) = last {
        return Err(e.into());
    }
    anyhow::ensure!(bytes.len() <= 8 * 1024 * 1024, "Artwork is too large");
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let im = reader.decode()?;
    let cover = im
        .resize(1200, 1200, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    let blurred = image::imageops::blur(
        &im.resize_exact(96, 96, image::imageops::FilterType::Triangle)
            .into_rgba8(),
        9.0,
    );
    Ok((
        egui::ColorImage::from_rgba_unmultiplied(
            [cover.width() as usize, cover.height() as usize],
            &cover,
        ),
        egui::ColorImage::from_rgba_unmultiplied([96, 96], &blurred),
    ))
}

#[cfg(test)]
mod artwork_tests {
    use super::artwork_at;

    #[test]
    fn cover_uv_crops_the_long_side_and_keeps_the_aspect() {
        use super::cover_uv;
        use super::{Pos2, Rect, Vec2};
        let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        // A square image on a wide window: full width, the middle band of rows.
        let wide = cover_uv(Vec2::splat(96.0), Vec2::new(1600.0, 900.0));
        assert_eq!(wide.width(), 1.0);
        assert!((wide.height() - 900.0 / 1600.0).abs() < 1e-6);
        assert_eq!(wide.center(), Pos2::new(0.5, 0.5));
        // A tall window: full height, the middle band of columns.
        let tall = cover_uv(Vec2::splat(96.0), Vec2::new(400.0, 800.0));
        assert_eq!(tall.height(), 1.0);
        assert!((tall.width() - 0.5).abs() < 1e-6);
        // Same aspect, and degenerate sizes, use the whole image.
        assert_eq!(
            cover_uv(Vec2::new(200.0, 100.0), Vec2::new(400.0, 200.0)),
            full
        );
        assert_eq!(cover_uv(Vec2::ZERO, Vec2::new(400.0, 200.0)), full);
        assert_eq!(cover_uv(Vec2::splat(96.0), Vec2::ZERO), full);
    }

    #[test]
    fn idle_web_images_are_forgotten_and_recent_ones_kept() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut drawn = std::collections::BTreeMap::from([
            ("old".to_owned(), start),
            ("new".to_owned(), start + Duration::from_secs(100)),
        ]);
        let now = start + super::IMAGE_IDLE + Duration::from_secs(1);
        assert_eq!(super::take_idle(&mut drawn, now), ["old"]);
        assert_eq!(drawn.keys().collect::<Vec<_>>(), ["new"]);
        assert!(super::take_idle(&mut drawn, now).is_empty());
    }

    #[test]
    fn player_artwork_is_fetched_large_with_the_stored_url_as_fallback() {
        assert_eq!(
            super::artwork_candidates("https://yt3.googleusercontent.com/abc=w120-h120-l90-rj"),
            [
                "https://yt3.googleusercontent.com/abc=w1200-h1200-l90-rj",
                "https://yt3.googleusercontent.com/abc=w120-h120-l90-rj"
            ]
        );
        assert_eq!(
            super::artwork_candidates("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg?sqp=x"),
            [
                "https://i.ytimg.com/vi/dQw4w9WgXcQ/maxresdefault.jpg",
                "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg?sqp=x"
            ]
        );
    }

    #[test]
    fn artwork_is_requested_at_the_drawn_size() {
        assert_eq!(
            artwork_at(
                "https://lh3.googleusercontent.com/abc=w544-h544-l90-rj",
                120
            ),
            "https://lh3.googleusercontent.com/abc=w120-h120-l90-rj"
        );
        assert_eq!(
            artwork_at(
                "https://yt3.ggpht.com/ytc/AIdro_x123=s88-c-k-c0x00ffffff-no-rj",
                240
            ),
            "https://yt3.ggpht.com/ytc/AIdro_x123=s240-c-k-c0x00ffffff-no-rj"
        );
        // `=s<N>` only means size on Google image hosts; video thumbnails are left alone.
        assert_eq!(
            artwork_at("https://i.ytimg.com/vi/abc/hqdefault.jpg?sqp=s12", 120),
            "https://i.ytimg.com/vi/abc/hqdefault.jpg?sqp=s12"
        );
        assert_eq!(
            artwork_at("https://example.test/w720-h720.jpg", 544),
            "https://example.test/w544-h544.jpg"
        );
    }
}

#[cfg(test)]
mod font_baseline_tests {
    use super::*;

    const INTER: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");

    #[test]
    fn identical_faces_need_no_shift() {
        assert!(baseline_shift_em(INTER, INTER).unwrap().abs() < 1e-6);
        assert_eq!(baseline_shift_em(INTER, b"not a font"), None);
    }

    #[test]
    fn cjk_glyphs_share_the_latin_baseline() {
        let fonts = font_definitions();
        let mut factors: Vec<(String, f32)> = fonts
            .font_data
            .iter()
            .filter(|(name, _)| name.starts_with("cjk-"))
            .map(|(name, data)| (name.clone(), data.tweak.y_offset_factor))
            .collect();
        factors.sort_by(|a, b| a.0.cmp(&b.0));
        let Some(&(_, factor)) = factors.first() else {
            eprintln!("no CJK system font found; skipping");
            return;
        };
        eprintln!("cjk y_offset_factor values: {factors:?}");
        let size = 24.0;
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let mut baselines = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let galley = ui.painter().layout_no_wrap(
                "夕凪 Evening".into(),
                FontId::proportional(size),
                Color32::WHITE,
            );
            for glyph in &galley.rows[0].row.glyphs {
                // The tweak is applied at paint time, so add it to the layout baseline.
                let shift = if glyph.chr.is_ascii() {
                    0.0
                } else {
                    factor * size
                };
                baselines.push((glyph.chr, glyph.pos.y + shift));
            }
        });
        output.textures_delta.clear();
        eprintln!("effective baselines: {baselines:?}");
        let latin = baselines.iter().find(|(c, _)| *c == 'E').unwrap().1;
        for (chr, y) in baselines.iter().filter(|(c, _)| !c.is_whitespace()) {
            assert!(
                (y - latin).abs() < 1.5,
                "{chr:?} baseline {y} vs Latin {latin}"
            );
        }
    }

    #[test]
    fn font_definitions_share_font_bytes() {
        let (a, b) = (font_definitions(), font_definitions());
        assert!(Arc::ptr_eq(&a.font_data["inter"], &b.font_data["inter"]));
        if let (Some(x), Some(y)) = (a.font_data.get("emoji"), b.font_data.get("emoji")) {
            assert!(Arc::ptr_eq(x, y));
        }
    }

    #[test]
    fn hint_text_is_muted_in_both_themes() {
        for theme in [store::Theme::Classic, store::Theme::LiquidGlass] {
            let ctx = egui::Context::default();
            configure_style(&ctx, theme);
            assert_eq!(ctx.global_style().visuals.weak_text_color(), MUTED);
        }
    }
}

#[cfg(test)]
mod library_safety_tests {
    use super::*;

    /// A fresh temp dir for one test and the `library.json` path inside it.
    fn temp_library(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "ytdugem-library-safety-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.json");
        (dir, path)
    }

    #[test]
    fn a_corrupt_library_opens_read_only_and_untouched() {
        let (dir, path) = temp_library("a_corrupt_library_opens_read_only_and_untouched");
        std::fs::write(&path, b"{ not json").unwrap();
        let (lib, message, read_only) = open_library(&path);
        assert!(read_only);
        assert!(message.contains("Saving disabled"), "{message}");
        assert!(lib.history.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), b"{ not json");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_read_only_app_never_writes_the_library() {
        let (dir, path) = temp_library("a_read_only_app_never_writes_the_library");
        std::fs::write(&path, b"{ not json").unwrap();
        let mut app = YTDugem::with_parts(
            Library::default(),
            path.clone(),
            true,
            String::new(),
            None,
            stats_page::Stats::load(&path),
            Integrations::new(),
        );
        app.library.liked.push(Track {
            id: "x".into(),
            ..Default::default()
        });
        app.save();
        app.write_library(true);
        assert_eq!(std::fs::read(&path).unwrap(), b"{ not json");
        assert!(!path.with_extension("json.bak").exists());
        assert!(!path.with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn writable_app(path: &Path) -> YTDugem {
        YTDugem::with_parts(
            Library::default(),
            path.to_path_buf(),
            false,
            String::new(),
            None,
            stats_page::Stats::load(path),
            Integrations::new(),
        )
    }

    #[test]
    fn rapid_changes_are_written_once_by_the_flush() {
        let (dir, path) = temp_library("rapid_changes_are_written_once_by_the_flush");
        let mut app = writable_app(&path);
        for i in 0..50 {
            app.library.volume = i as f64;
            app.save();
        }
        assert!(!path.exists(), "a change must not be written synchronously");
        app.write_library(true);
        assert_eq!(Library::load(&path).unwrap().volume, 49.0);
        assert!(!path.with_extension("json.bak").exists(), "written once");
        app.write_library(true);
        assert!(
            !path.with_extension("json.bak").exists(),
            "a flush with nothing pending must not write"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_exit_flush_writes_a_change_no_writer_finished() {
        let (dir, path) = temp_library("the_exit_flush_writes_a_change_no_writer_finished");
        let mut app = writable_app(&path);
        app.library.volume = 33.0;
        app.save();
        // Handed to a background writer that failed, or was still queued when the app closed.
        app.library_unsaved_since = None;
        app.write_library(true);
        assert_eq!(Library::load(&path).unwrap().volume, 33.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_older_snapshot_never_replaces_a_newer_one() {
        let (dir, path) = temp_library("an_older_snapshot_never_replaces_a_newer_one");
        let mut app = writable_app(&path);
        app.library.volume = 20.0;
        app.save();
        app.save();
        app.write_library(true);
        app.library_revision = 1;
        app.library.volume = 10.0;
        app.library_unsaved_since = Some(Instant::now());
        app.write_library(true);
        assert_eq!(Library::load(&path).unwrap().volume, 20.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_library_opens_writable() {
        let (dir, path) = temp_library("a_missing_library_opens_writable");
        let (_, message, read_only) = open_library(&path);
        assert!(!read_only);
        assert!(message.is_empty(), "{message}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod stale_result_tests {
    use super::*;

    /// The app with an empty library, read-only so nothing is saved.
    fn app() -> YTDugem {
        let path = std::env::temp_dir()
            .join("ytdugem-stale-tests-no-data")
            .join("library.json");
        let stats = stats_page::Stats::load(&path);
        YTDugem::with_parts(
            Library::default(),
            path,
            true,
            String::new(),
            None,
            stats,
            Integrations::new(),
        )
    }

    fn deliver(app: &mut YTDugem, event: Event) {
        app.tx.send(event).unwrap();
        app.events(&egui::Context::default());
    }

    fn bulk(id: u64, played: u64, action: PlaylistBulk) -> Event {
        Event::BulkTracks(id, played, action, "x".into(), Ok(vec![Track::default()]))
    }

    fn youtube_track() -> Track {
        Track {
            id: "a".into(),
            source: "https://music.youtube.com/watch?v=a".into(),
            ..Default::default()
        }
    }

    /// Local tracks keyed by id, so `play` never reaches the network.
    fn local_tracks(ids: &[&str]) -> Vec<Track> {
        ids.iter()
            .map(|id| Track {
                id: (*id).into(),
                source: format!("/nonexistent/{id}.flac"),
                ..Default::default()
            })
            .collect()
    }

    fn queue_ids(app: &YTDugem) -> Vec<String> {
        app.library.queue.iter().map(|t| t.id.clone()).collect()
    }

    fn current_id(app: &YTDugem) -> String {
        app.current
            .as_ref()
            .map(|t| t.id.clone())
            .unwrap_or_default()
    }

    #[test]
    fn shuffle_plays_the_queue_in_the_order_shown() {
        let mut app = app();
        app.library.lyrics_enabled = false;
        app.start_tracks(
            local_tracks(&["a", "b", "c", "d", "e", "f", "g", "h"]),
            0,
            "x",
        );
        app.set_shuffle(true);
        let shown = queue_ids(&app);
        let mut sorted = shown.clone();
        sorted.sort();
        assert_eq!(sorted, ["b", "c", "d", "e", "f", "g", "h"]);
        assert_eq!(app.upcoming().map(|t| t.id), Some(shown[0].clone()));
        for id in &shown {
            app.next(false);
            assert_eq!(&current_id(&app), id);
        }
    }

    #[test]
    fn play_next_under_shuffle_plays_next() {
        let mut app = app();
        app.library.lyrics_enabled = false;
        app.start_tracks(
            local_tracks(&["a", "b", "c", "d", "e", "f", "g", "h"]),
            0,
            "x",
        );
        app.set_shuffle(true);
        app.play_next(local_tracks(&["z"]).remove(0));
        app.next(false);
        assert_eq!(current_id(&app), "z");
    }

    #[test]
    fn shuffle_always_moves_two_or_more_tracks() {
        let mut app = app();
        for _ in 0..20 {
            app.library.queue = local_tracks(&["a", "b"]);
            app.set_shuffle(true);
            assert_eq!(queue_ids(&app), ["b", "a"]);
            app.set_shuffle(false);
        }
    }

    #[test]
    fn shuffle_off_puts_the_order_back() {
        let mut app = app();
        app.library.lyrics_enabled = false;
        app.start_tracks(local_tracks(&["a", "b", "c", "d", "e", "f"]), 0, "x");
        app.set_shuffle(true);
        let played = queue_ids(&app)[0].clone();
        app.next(false);
        app.library.queue.push(local_tracks(&["z"]).remove(0));
        app.set_shuffle(false);
        let mut expected: Vec<&str> = vec!["b", "c", "d", "e", "f"];
        expected.retain(|id| *id != played);
        expected.push("z");
        assert_eq!(queue_ids(&app), expected);
    }

    #[test]
    fn starting_a_list_under_shuffle_shuffles_the_rest() {
        let mut app = app();
        app.library.lyrics_enabled = false;
        app.shuffle = true;
        app.start_tracks(local_tracks(&["a", "b", "c", "d", "e", "f"]), 2, "x");
        assert_eq!(current_id(&app), "c");
        assert_ne!(queue_ids(&app), ["d", "e", "f"]);
        app.set_shuffle(false);
        assert_eq!(queue_ids(&app), ["d", "e", "f"]);
    }

    #[test]
    fn restore_order_keeps_both_copies_of_a_track() {
        let mut queue = local_tracks(&["b", "a", "c", "a"]);
        let original = ["a", "b", "a", "c"].map(String::from);
        restore_order(&mut queue, &original);
        let ids: Vec<&str> = queue.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "a", "c"]);
    }

    fn local(name: &str) -> Track {
        Track {
            id: name.into(),
            title: name.into(),
            source: format!("/nonexistent-ytdugem-test/{name}.flac"),
            ..Default::default()
        }
    }

    fn fail_current(app: &mut YTDugem) {
        let t = app.current.clone().unwrap();
        deliver(app, Event::Playing(app.play_request, t, Err("gone".into())));
    }

    fn toasts(app: &YTDugem) -> Vec<&str> {
        app.toast_queue.iter().map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn queue_actions_say_where_the_song_went() {
        let mut app = app();
        app.library.queue = local_tracks(&["a"]);
        app.play_next(local_tracks(&["n"]).remove(0));
        app.add_to_queue(local_tracks(&["q"]).remove(0));
        assert_eq!(queue_ids(&app), ["n", "a", "q"]);
        assert_eq!(toasts(&app), ["Plays next", "Added to queue"]);
    }

    #[test]
    fn a_song_that_cannot_play_is_skipped_with_one_toast() {
        let mut app = app();
        app.current = Some(local("a"));
        app.library.queue = vec![local("b"), local("c")];
        fail_current(&mut app);
        assert_eq!(app.current.as_ref().map(|t| t.title.as_str()), Some("b"));
        assert_eq!(
            toasts(&app),
            ["Skipped \"a\", which could not be played (gone)."]
        );
    }

    #[test]
    fn failures_in_a_row_stop_instead_of_running_through_the_queue() {
        let mut app = app();
        app.current = Some(local("a"));
        app.library.queue = (0..5).map(|i| local(&format!("q{i}"))).collect();
        for _ in 0..MAX_FAILED_IN_A_ROW {
            fail_current(&mut app);
        }
        assert_eq!(app.library.queue.len(), 3, "two skipped, then it stopped");
        assert!(app.status.ended);
        assert_eq!(toasts(&app).len(), 3);
        assert!(toasts(&app)[2].ends_with("Check your connection or sign-in, then try again."));
    }

    #[test]
    fn a_failure_with_nothing_queued_stops_with_one_toast() {
        let mut app = app();
        app.current = Some(local("a"));
        fail_current(&mut app);
        assert!(app.status.ended);
        assert_eq!(
            toasts(&app),
            ["\"a\" could not be played (gone). Check your connection or sign-in, then try again."]
        );
    }

    #[test]
    fn skip_next_with_nothing_queued_keeps_the_song() {
        let mut app = app();
        app.current = Some(Track {
            source: "/music/a.flac".into(),
            ..Default::default()
        });
        app.library.autoplay = false;
        let before = app.play_request;
        app.skip_next();
        assert_eq!(app.play_request, before);
        assert!(!app.status.ended);
        assert!(app.current.is_some());
    }

    #[test]
    fn skip_next_rule_covers_queue_repeat_and_autoplay() {
        let mut app = app();
        app.library.autoplay = false;
        assert!(!app.can_skip_next(), "empty queue, nothing playing");

        app.library.queue.push(Track::default());
        assert!(app.can_skip_next(), "a queued track");
        app.library.queue.clear();

        app.current = Some(Track {
            source: "/music/a.flac".into(),
            ..Default::default()
        });
        app.repeat = 1;
        assert!(app.can_skip_next(), "repeat all replays the current song");
        app.repeat = 2;
        assert!(!app.can_skip_next(), "repeat one has nothing to go to");
        app.repeat = 0;

        app.library.autoplay = true;
        assert!(!app.can_skip_next(), "a local file can't start a radio");
        app.current = Some(youtube_track());
        assert!(app.can_skip_next(), "AutoPlay fetches a radio");
    }

    #[test]
    fn skip_next_radio_plays_first_only_when_asked() {
        let mut app = app();
        app.current = Some(youtube_track());
        let key: String = app.current.as_ref().unwrap().key().into();
        app.radio_request = 1;
        app.radio_play_first = false;
        app.status.ended = false;
        deliver(&mut app, Event::Radio(1, key.clone(), Ok(vec![])));
        assert!(!app.radio_play_first);
        assert_eq!(app.current.as_ref().map(Track::key), Some(key.as_str()));

        app.radio_play_first = true;
        deliver(&mut app, Event::Radio(1, key, Err("x".into())));
        assert!(!app.radio_play_first);
    }

    #[test]
    fn single_youtube_track_prefetches_autoplay_and_deduplicates_queue() {
        let mut app = app();
        app.library.autoplay = true;
        let seed = youtube_track();
        let rec1 = Track {
            id: "rec00000001".into(),
            title: "Recommended 1".into(),
            source: "https://music.youtube.com/watch?v=rec00000001".into(),
            ..Default::default()
        };
        let rec2 = Track {
            id: "rec00000002".into(),
            title: "Recommended 2".into(),
            source: "https://music.youtube.com/watch?v=rec00000002".into(),
            ..Default::default()
        };

        app.start_tracks(vec![seed.clone()], 0, "Recents");
        assert!(app.library.queue.is_empty());
        assert!(app.radio_pending, "empty queue prefetches AutoPlay radio");
        assert!(app.radio_silent);

        // A manually queued track that also appears in radio recommendations is not duplicated.
        app.library.queue.push(rec1.clone());
        let req = app.radio_request;
        deliver(
            &mut app,
            Event::Radio(
                req,
                seed.key().into(),
                Ok(vec![seed.clone(), rec1.clone(), rec2.clone()]),
            ),
        );
        assert!(!app.radio_pending);
        assert_eq!(app.current.as_ref().map(Track::key), Some(seed.key()));
        let keys: Vec<&str> = app.library.queue.iter().map(Track::key).collect();
        assert_eq!(keys, vec![rec1.key(), rec2.key()]);
    }

    #[test]
    fn autoplay_prefetch_respects_toggle_repeat_all_and_existing_queue() {
        let mut app = app();
        let seed = youtube_track();

        // AutoPlay off: no prefetch.
        app.library.autoplay = false;
        app.start_tracks(vec![seed.clone()], 0, "Recents");
        assert!(!app.radio_pending);

        // Repeat All on: no prefetch.
        app.library.autoplay = true;
        app.repeat = 1;
        app.maybe_fetch_autoplay();
        assert!(!app.radio_pending);

        // Non-empty queue: no prefetch.
        app.repeat = 0;
        app.library.queue.push(Track {
            id: "queued00001".into(),
            source: "https://music.youtube.com/watch?v=queued00001".into(),
            ..Default::default()
        });
        app.maybe_fetch_autoplay();
        assert!(!app.radio_pending);

        // Emptying queue and toggling AutoPlay on fetches silently; a silent error does not toast.
        app.library.queue.clear();
        app.maybe_fetch_autoplay();
        assert!(app.radio_pending);
        let req = app.radio_request;
        deliver(
            &mut app,
            Event::Radio(req, seed.key().into(), Err("offline".into())),
        );
        assert!(
            toasts(&app).is_empty(),
            "background prefetch errors stay quiet"
        );

        // An explicit Next error still toasts.
        app.skip_next();
        assert!(app.radio_pending && !app.radio_silent);
        let req = app.radio_request;
        deliver(
            &mut app,
            Event::Radio(req, seed.key().into(), Err("offline".into())),
        );
        assert_eq!(toasts(&app), ["offline"]);
    }

    #[test]
    fn a_repeating_save_error_toasts_once() {
        let mut app = app();
        for _ in 0..3 {
            deliver(&mut app, Event::LibrarySaveFailed("disk full".into()));
        }
        assert_eq!(app.recent_errors.len(), 1);
        // `show` never runs here, so `len` counts every toast added.
        assert_eq!(app.toast_queue.len(), 1);
    }

    #[test]
    fn a_long_toast_wraps_to_the_toast_width() {
        let ctx = egui::Context::default();
        let url = "https://docs.rs/rustls/latest/rustls/manual/_03_howto/index.html#unexpected-eof";
        let mut galley = None;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let text = format!("connection error: peer closed connection: {url}");
            galley = Some(toast_galley(ui.ctx(), text));
        });
        output.textures_delta.clear();
        let galley = galley.unwrap();
        assert!(galley.rows.len() > 1);
        assert!(galley.rect.width() <= TOAST_TEXT_WIDTH);
    }

    #[test]
    fn a_repeat_after_the_quiet_time_toasts_again() {
        let mut app = app();
        let t0 = Instant::now();
        let later = t0 + Duration::from_secs(10);
        assert_eq!(app.error_toast_due("x", t0), Some(true));
        assert_eq!(app.error_toast_due("x", later), None);
        // The quiet time restarted at +10 s, so this is past it.
        assert_eq!(
            app.error_toast_due("x", later + ERROR_REPEAT_QUIET),
            Some(true)
        );
    }

    #[test]
    fn only_the_first_errors_toast_sticky() {
        let mut app = app();
        let now = Instant::now();
        let due: Vec<_> = (0..7)
            .map(|i| app.error_toast_due(&format!("error {i}"), now))
            .collect();
        assert_eq!(due[..MAX_STICKY_ERRORS], [Some(true); MAX_STICKY_ERRORS]);
        assert_eq!(due[MAX_STICKY_ERRORS..], [Some(false), Some(false)]);
    }

    #[test]
    fn load_failure_of_a_collection_is_kept_for_its_page() {
        let mut app = app();
        app.collection_request = 1;
        app.collection = None;
        app.collection_busy = true;
        deliver(&mut app, Event::Collection(1, Err("offline".into())));
        assert_eq!(app.collection_error, Some("offline".into()));
        assert!(!app.collection_busy);
        assert!(app.toast_queue.is_empty());
    }

    #[test]
    fn load_failure_of_a_search_is_kept_for_its_page() {
        let mut app = app();
        app.request = 1;
        app.search_busy = true;
        deliver(&mut app, Event::Results(1, Err("offline".into())));
        assert_eq!(app.search_error, Some("offline".into()));
        assert!(!app.search_busy);
        assert!(app.toast_queue.is_empty());
    }

    #[test]
    fn load_failure_of_a_stale_search_is_ignored() {
        let mut app = app();
        app.request = 2;
        app.search_busy = true;
        deliver(&mut app, Event::Results(1, Err("offline".into())));
        assert!(app.search_error.is_none());
        assert!(app.search_busy);
    }

    #[test]
    fn back_does_not_keep_a_failed_search_as_empty_results() {
        let mut app = app();
        app.navigate(Page::Search("x".into()));
        app.submitted_query = "x".into();
        app.request = 1;
        deliver(&mut app, Event::Results(1, Err("offline".into())));
        app.navigate(Page::Library);
        app.keep_shown();
        assert!(app.kept.is_empty());
    }

    #[test]
    fn load_failure_of_a_stale_collection_is_ignored() {
        let mut app = app();
        app.collection_request = 2;
        deliver(&mut app, Event::Collection(1, Err("offline".into())));
        assert!(app.collection_error.is_none());
    }

    #[test]
    fn load_more_home_failure_keeps_the_token() {
        let mut app = app();
        app.home = vec![HomeShelf::default()];
        app.home_token = Some("t".into());
        // As if `more_home` had started; calling it would spawn a network request.
        app.home_more = true;
        let id = app.home_request;
        deliver(&mut app, Event::Home(id, Err("offline".into())));
        assert_eq!(app.home_token, Some("t".into()));
        assert!(!app.home_more);
        assert!(app.home_more_failed);
    }

    #[test]
    fn load_more_collection_failure_keeps_the_token() {
        let mut app = app();
        app.collection = Some(Collection {
            continuation: Some("c".into()),
            ..Default::default()
        });
        app.collection_request = 1;
        app.collection_busy = true;
        deliver(&mut app, Event::Collection(1, Err("offline".into())));
        assert_eq!(app.collection.unwrap().continuation, Some("c".into()));
        assert!(app.collection_more_failed);
        assert!(!app.collection_busy);
        assert!(app.collection_error.is_none());
    }

    #[test]
    fn load_failure_of_account_playlists_is_not_an_empty_library() {
        let mut app = app();
        app.account_playlists_request = 1;
        app.account_playlists_loading = true;
        deliver(&mut app, Event::AccountPlaylists(1, Err("expired".into())));
        // Still `Some`, so nothing refetches every frame.
        assert!(app.account_playlists.as_ref().is_some_and(Vec::is_empty));
        assert_eq!(app.account_playlists_error, Some("expired".into()));
        assert!(!app.account_playlists_loading);
    }

    #[test]
    fn playlist_sync_links_merges_and_propagates_remote_edits() {
        let mut app = app();
        let idx = app.library.create_playlist("Roadtrip", None).unwrap();
        let local_id = app.library.playlists[idx].id.clone();
        let epoch = app.account_epoch;
        app.playlist_syncing = true;

        let pulled = Track {
            id: "aaaaaaaaaaa".into(),
            title: "Pulled Song".into(),
            ..Default::default()
        };
        deliver(
            &mut app,
            Event::PlaylistSynced(
                epoch,
                Ok(services::playlist_sync::PlaylistSyncOutcome {
                    local_id: local_id.clone(),
                    local_name: "Roadtrip".into(),
                    youtube_id: "PLSYNC1".into(),
                    created_remote: false,
                    linked_existing: true,
                    pushed: 0,
                    pulled: 1,
                    skipped_local: 0,
                    added_tracks: vec![pulled.clone()],
                    remote_name: None,
                }),
            ),
        );
        assert!(!app.playlist_syncing);
        assert_eq!(
            app.library.playlists[idx].youtube_id.as_deref(),
            Some("PLSYNC1")
        );
        assert_eq!(app.library.playlists[idx].tracks, vec![pulled.clone()]);

        // Remote add, rename, remove, and delete propagate to the linked local playlist.
        let added = Track {
            id: "bbbbbbbbbbb".into(),
            title: "Added Remotely".into(),
            ..Default::default()
        };
        deliver(
            &mut app,
            Event::PlaylistEdited(
                epoch,
                Ok(PlaylistEdit::Added {
                    id: "PLSYNC1".into(),
                    track: added.clone(),
                    set_id: Some("SET1".into()),
                }),
            ),
        );
        assert_eq!(app.library.playlists[idx].tracks.len(), 2);

        deliver(
            &mut app,
            Event::PlaylistEdited(
                epoch,
                Ok(PlaylistEdit::Renamed {
                    id: "PLSYNC1".into(),
                    name: "Roadtrip 2026".into(),
                }),
            ),
        );
        assert_eq!(app.library.playlists[idx].name, "Roadtrip 2026");

        deliver(
            &mut app,
            Event::PlaylistEdited(
                epoch,
                Ok(PlaylistEdit::Removed {
                    id: "PLSYNC1".into(),
                    video_id: "aaaaaaaaaaa".into(),
                }),
            ),
        );
        assert_eq!(app.library.playlists[idx].tracks, vec![added]);

        deliver(
            &mut app,
            Event::PlaylistEdited(
                epoch,
                Ok(PlaylistEdit::Deleted {
                    id: "PLSYNC1".into(),
                }),
            ),
        );
        // Local playlist is kept safe, just unlinked.
        assert_eq!(app.library.playlists.len(), 1);
        assert_eq!(app.library.playlists[0].youtube_id, None);
    }

    #[test]
    fn stale_playlist_sync_from_old_account_epoch_is_ignored() {
        let mut app = app();
        let idx = app.library.create_playlist("Mix", None).unwrap();
        let local_id = app.library.playlists[idx].id.clone();
        let old_epoch = app.account_epoch;
        app.account_epoch += 1;
        deliver(
            &mut app,
            Event::PlaylistSynced(
                old_epoch,
                Ok(services::playlist_sync::PlaylistSyncOutcome {
                    local_id,
                    local_name: "Mix".into(),
                    youtube_id: "PLOLD".into(),
                    created_remote: true,
                    linked_existing: false,
                    pushed: 0,
                    pulled: 0,
                    skipped_local: 0,
                    added_tracks: vec![],
                    remote_name: None,
                }),
            ),
        );
        assert_eq!(app.library.playlists[idx].youtube_id, None);
    }

    #[test]
    fn a_bulk_result_from_an_old_request_is_ignored() {
        let mut app = app();
        app.bulk_request = 2;
        let played = app.play_request;
        deliver(&mut app, bulk(1, played, PlaylistBulk::Queue));
        assert!(app.library.queue.is_empty());
        deliver(&mut app, bulk(2, played, PlaylistBulk::Queue));
        assert_eq!(app.library.queue.len(), 1);
    }

    #[test]
    fn a_bulk_play_after_other_playback_is_ignored() {
        let mut app = app();
        app.bulk_request = 1;
        app.bulk_loading = true;
        let played = app.play_request;
        app.play_request += 1;
        deliver(&mut app, bulk(1, played, PlaylistBulk::Play));
        assert!(app.current.is_none());
        assert!(app.library.queue.is_empty());
        assert!(!app.bulk_loading);
    }

    #[test]
    fn an_account_switch_drops_bulk_and_artist_results() {
        let mut app = app();
        let (request, epoch) = (app.bulk_request, app.account_epoch);
        app.invalidate_account_results();
        let played = app.play_request;
        deliver(&mut app, bulk(request, played, PlaylistBulk::Queue));
        assert!(app.library.queue.is_empty());
        deliver(
            &mut app,
            Event::Artist(epoch, "UCold".into(), Err("x".into())),
        );
        assert!(!app.artists.pages.contains_key("UCold"));
        let epoch = app.account_epoch;
        deliver(
            &mut app,
            Event::Artist(epoch, "UCnew".into(), Err("x".into())),
        );
        assert!(app.artists.pages.contains_key("UCnew"));
    }

    #[test]
    fn changing_the_language_drops_a_running_translation() {
        let mut app = app();
        app.translation_request = 5;
        app.translating = true;
        app.set_translation_language("de".into());
        assert_eq!(app.translation_request, 6);
        assert!(!app.translating);
        deliver(&mut app, Event::Translated(5, Err("late".into())));
        assert!(app.toast_queue.is_empty());
    }

    #[test]
    fn account_switch_drops_stale_song_info_playlist_edit_subscribe_and_renew() {
        let mut app = app();
        let old_epoch = app.account_epoch;
        let old_song_info = app.song_info_request;
        let old_song_details = app.song_details.request;
        app.invalidate_account_results();
        assert!(app.song_info_request > old_song_info);
        assert!(app.song_details.request > old_song_details);

        deliver(
            &mut app,
            Event::SongInfo(old_song_info, "k".into(), Ok(services::SongInfo::default())),
        );
        assert!(app.song_info.is_none());

        deliver(
            &mut app,
            Event::SongDetails(
                old_song_details,
                "k".into(),
                Ok(services::SongDetails::default()),
            ),
        );
        assert!(app.song_details.details.is_none());

        app.page = Page::Library;
        deliver(
            &mut app,
            Event::PlaylistEdited(old_epoch, Err("stale".into())),
        );
        assert!(app.toast_queue.is_empty());

        deliver(
            &mut app,
            Event::ArtistSubscribed(old_epoch, "UC1".into(), true, Err("stale".into())),
        );
        assert!(app.toast_queue.is_empty());

        deliver(
            &mut app,
            Event::Renewed(old_epoch, Err((true, "stale".into()))),
        );
        assert!(app.toast_queue.is_empty());
    }

    #[test]
    fn stale_artist_queue_after_other_playback_is_ignored() {
        let mut app = app();
        let played = app.play_request;
        app.play_request += 1;
        deliver(
            &mut app,
            Event::ArtistQueue(
                0,
                played,
                "Artist · Mix".into(),
                Ok(vec![Track {
                    id: "late".into(),
                    ..Default::default()
                }]),
            ),
        );
        assert!(app.current.is_none());
        assert!(app.library.queue.is_empty());
    }

    #[test]
    fn nav_history_and_artist_cache_are_bounded() {
        let mut app = app();
        for i in 0..80 {
            app.navigate(Page::Artist(format!("UC{i}")));
            app.artists
                .insert_page(format!("UC{i}"), explore::Loadable::Failed("x".into()));
        }
        assert!(app.nav.len() <= 50);
        assert!(app.artists.pages.len() <= 20);
        assert!(!app.artists.pages.contains_key("UC0"));
        assert!(app.artists.pages.contains_key("UC79"));
    }

    #[test]
    fn stale_heatmap_events_are_ignored_and_current_track_resolves_best_part() {
        let mut app = app();
        app.current = Some(Track {
            id: "track_now_01".into(),
            duration: 240.0,
            source: "https://music.youtube.com/watch?v=track_now_01".into(),
            ..Default::default()
        });
        app.heatmap_request = 2;
        let sample = services::best_part::Heatmap {
            segment_ms: 2_400,
            intensity: (0..100)
                .map(|i| if (40..=50).contains(&i) { 0.85 } else { 0.4 })
                .collect(),
        };

        // Older request id for the same key is ignored.
        deliver(
            &mut app,
            Event::Heatmap(1, "track_now_01".into(), Ok(Some(sample.clone()))),
        );
        assert!(app.heatmap.is_none());

        // Matching request id but wrong track key is ignored.
        deliver(
            &mut app,
            Event::Heatmap(2, "other_track".into(), Ok(Some(sample.clone()))),
        );
        assert!(app.heatmap.is_none());

        // Matching request id and track key stores the heatmap and resolves best_part_start.
        deliver(
            &mut app,
            Event::Heatmap(2, "track_now_01".into(), Ok(Some(sample))),
        );
        let best = app.best_part_start().expect("best part from heatmap");
        assert_eq!(best.source, services::best_part::BestPartSource::Heatmap);

        // Failed heatmap fetch produces no toast.
        app.heatmap_request = 3;
        deliver(
            &mut app,
            Event::Heatmap(3, "track_now_01".into(), Err("offline".into())),
        );
        assert!(app.toast_queue.is_empty());
    }
}

#[cfg(test)]
mod cover_tests {
    use super::*;

    /// The text painted when drawing a cover from `url` that cannot load.
    fn painted_text(url: &str) -> String {
        let ctx = egui::Context::default();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let r = Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::splat(120.0));
            draw_image(ui, url, r, None);
        });
        let mut output = output;
        output.textures_delta.clear();
        let mut text = String::new();
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(t) = &clipped.shape {
                text.push_str(t.galley.text());
            }
        }
        text
    }

    #[test]
    fn a_cover_that_fails_to_load_shows_no_warning_sign() {
        let text = painted_text("https://example.invalid/cover.jpg");
        assert!(!text.contains('⚠'), "painted {text:?}");
    }
}

#[cfg(test)]
mod sleep_timer_tests {
    use super::*;

    fn app() -> YTDugem {
        let path = std::env::temp_dir()
            .join("ytdugem-sleep-tests-no-data")
            .join("library.json");
        let stats = stats_page::Stats::load(&path);
        YTDugem::with_parts(
            Library::default(),
            path,
            true,
            String::new(),
            None,
            stats,
            Integrations::new(),
        )
    }

    #[test]
    fn sleep_fade_gain_ramps_smoothly_over_final_30_seconds() {
        assert_eq!(sleep_fade_gain(Duration::from_secs(60)), 1.0);
        assert_eq!(sleep_fade_gain(Duration::from_secs(30)), 1.0);
        assert!((sleep_fade_gain(Duration::from_secs(15)) - 0.5).abs() < 1e-9);
        assert!((sleep_fade_gain(Duration::from_secs(6)) - 0.2).abs() < 1e-9);
        assert_eq!(sleep_fade_gain(Duration::ZERO), 0.0);
    }

    #[test]
    fn parse_custom_sleep_minutes_enforces_range_and_format() {
        assert_eq!(parse_custom_sleep_minutes("5"), Some(5));
        assert_eq!(parse_custom_sleep_minutes("720"), Some(720));
        assert_eq!(parse_custom_sleep_minutes(" 45 "), Some(45));

        assert_eq!(parse_custom_sleep_minutes("0"), None);
        assert_eq!(parse_custom_sleep_minutes("4"), None);
        assert_eq!(parse_custom_sleep_minutes("721"), None);
        assert_eq!(parse_custom_sleep_minutes("-5"), None);
        assert_eq!(parse_custom_sleep_minutes("+15"), None);
        assert_eq!(parse_custom_sleep_minutes("15.5"), None);
        assert_eq!(parse_custom_sleep_minutes("abc"), None);
        assert_eq!(parse_custom_sleep_minutes("15m"), None);
        assert_eq!(parse_custom_sleep_minutes(""), None);
        assert_eq!(parse_custom_sleep_minutes("   \t\n "), None);
    }

    #[test]
    fn countdown_records_fading_from_only_inside_final_30_seconds() {
        let start = Instant::now();
        let deadline = start + Duration::from_secs(60);
        let mut timer = SleepTimer::Countdown {
            deadline,
            fading_from: None,
        };

        assert_eq!(timer.step_fade(start + Duration::from_secs(10), 80.0), None);
        assert!(matches!(
            timer,
            SleepTimer::Countdown {
                fading_from: None,
                ..
            }
        ));

        let mid = timer
            .step_fade(start + Duration::from_secs(45), 80.0)
            .expect("should fade at 15s remaining");
        assert!((mid - 40.0).abs() < 1e-9);
        assert!(matches!(
            timer,
            SleepTimer::Countdown {
                fading_from: Some(v),
                ..
            } if (v - 80.0).abs() < 1e-9
        ));
    }

    #[test]
    fn manual_volume_change_while_fading_updates_target_and_library() {
        let mut app = app();
        let now = Instant::now();
        app.library.volume = 80.0;
        app.sleep_timer = SleepTimer::Countdown {
            deadline: now + Duration::from_secs(15),
            fading_from: Some(80.0),
        };
        assert!((app.effective_player_volume(now) - 40.0).abs() < 1e-9);

        app.set_volume(50.0);
        assert_eq!(app.library.volume, 50.0);
        assert!(matches!(
            app.sleep_timer,
            SleepTimer::Countdown {
                fading_from: Some(v),
                ..
            } if (v - 50.0).abs() < 1e-9
        ));
        assert!((app.effective_player_volume(now) - 25.0).abs() < 1e-6);
    }

    #[test]
    fn countdown_expiry_transitions_to_off_preserves_volume_and_toasts() {
        let mut app = app();
        let now = Instant::now();
        app.library.volume = 72.0;
        app.loading = true;
        app.sleep_timer = SleepTimer::Countdown {
            deadline: now,
            fading_from: Some(72.0),
        };

        app.step_sleep_timer(now, true);
        assert_eq!(app.sleep_timer, SleepTimer::Off);
        assert!(app.pause_when_ready);
        assert_eq!(app.library.volume, 72.0);
        assert!(app
            .toast_queue
            .iter()
            .any(|t| t.text == "Sleep timer paused playback"));
    }

    #[test]
    fn end_of_track_clears_and_stops_on_automatic_next() {
        let mut app = app();
        app.sleep_timer = SleepTimer::EndOfTrack;
        app.status.paused = false;
        app.status.ended = false;
        app.next(true);
        assert_eq!(app.sleep_timer, SleepTimer::Off);
        assert!(app.status.paused);
        assert!(app.status.ended);
    }
}

#[cfg(test)]
mod open_files_tests {
    use super::*;

    fn deliver(app: &mut YTDugem, event: Event) {
        app.tx.send(event).unwrap();
        app.events(&egui::Context::default());
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ytdugem-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn load_open_files_probes_valid_files_and_errors_when_none_open() {
        let dir = temp_dir("load-open-files");
        let first = dir.join("First Track.mp3");
        let second = dir.join("Second Track.flac");
        let missing = dir.join("Missing.mp3");
        let non_audio = dir.join("Notes.txt");
        std::fs::write(&first, b"x").unwrap();
        std::fs::write(&second, b"x").unwrap();
        std::fs::write(&non_audio, b"x").unwrap();

        let tracks = load_open_files(&[first, missing.clone(), second]).unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].title, "First Track");
        assert_eq!(tracks[1].title, "Second Track");

        assert!(load_open_files(&[missing, non_audio]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opened_files_play_first_queue_rest_and_respect_corrupt_library() {
        let dir = temp_dir("opened-files-corrupt");
        let path = dir.join("library.json");
        std::fs::write(&path, b"{ corrupt").unwrap();
        let (library, message, read_only) = open_library(&path);
        assert!(read_only);
        let mut app = YTDugem::with_parts(
            library,
            path.clone(),
            read_only,
            message,
            None,
            stats_page::Stats::load(&path),
            Integrations::new(),
        );
        app.library.lyrics_enabled = false;
        app.open_files_request = 1;

        // Stale response is dropped.
        deliver(
            &mut app,
            Event::OpenedFiles(
                0,
                Ok(vec![Track {
                    id: "stale".into(),
                    source: "/nonexistent/stale.mp3".into(),
                    ..Default::default()
                }]),
            ),
        );
        assert!(app.current.is_none());

        let tracks = vec![
            Track {
                id: "1".into(),
                title: "First".into(),
                source: "/nonexistent/1.mp3".into(),
                ..Default::default()
            },
            Track {
                id: "2".into(),
                title: "Second".into(),
                source: "/nonexistent/2.mp3".into(),
                ..Default::default()
            },
            Track {
                id: "3".into(),
                title: "Third".into(),
                source: "/nonexistent/3.mp3".into(),
                ..Default::default()
            },
        ];
        deliver(&mut app, Event::OpenedFiles(1, Ok(tracks)));

        assert_eq!(app.current.as_ref().map(|t| t.id.as_str()), Some("1"));
        assert_eq!(
            app.library
                .queue
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["2", "3"]
        );
        assert_eq!(app.now_origin, "Local files");

        app.write_library(true);
        assert_eq!(std::fs::read(&path).unwrap(), b"{ corrupt");

        app.open_files_request += 1;
        let err_id = app.open_files_request;
        deliver(
            &mut app,
            Event::OpenedFiles(err_id, Err("Not a supported audio file".into())),
        );
        assert!(app
            .toast_queue
            .iter()
            .any(|t| t.text == "Not a supported audio file"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opened_files_wait_for_tool_setup_before_probing() {
        let dir = temp_dir("opened-files-tools-wait");
        let path = dir.join("library.json");
        let song = dir.join("Pending.mp3");
        std::fs::write(&song, b"x").unwrap();

        let mut app = YTDugem::with_parts(
            Library::default(),
            path.clone(),
            true,
            String::new(),
            None,
            stats_page::Stats::load(&path),
            Integrations::new(),
        );
        app.library.lyrics_enabled = false;
        app.tool_setup.missing = vec!["mpv".into()];
        app = app.with_open_files(vec![song.clone()]);
        assert_eq!(app.pending_open_files, vec![song]);
        assert_eq!(app.open_files_request, 0);

        // Failed tool setup keeps pending files waiting.
        deliver(
            &mut app,
            Event::Tools(tool_setup::ToolEvent::Done(Err("offline".into()))),
        );
        assert_eq!(app.pending_open_files.len(), 1);
        assert_eq!(app.open_files_request, 0);

        // Completing tool setup drains pending files and dispatches the probe worker.
        deliver(&mut app, Event::Tools(tool_setup::ToolEvent::Done(Ok(()))));
        assert!(app.pending_open_files.is_empty());
        assert_eq!(app.open_files_request, 1);

        let deadline = Instant::now() + Duration::from_secs(5);
        while app.current.is_none() {
            assert!(
                Instant::now() < deadline,
                "pending opened file never arrived"
            );
            app.events(&egui::Context::default());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            app.current.as_ref().map(|t| t.title.as_str()),
            Some("Pending")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod stream_settings_tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    #[test]
    fn settings_toggles_update_stream_options_and_invalidate_streams() {
        let dir = std::env::temp_dir().join("ytdugem-stream-settings-test");
        let path = dir.join("library.json");
        let mut app = YTDugem::with_parts(
            Library::default(),
            path.clone(),
            true,
            String::new(),
            None,
            stats_page::Stats::load(&path),
            Integrations::new(),
        );
        app.audio_devices_loaded = true;
        app.settings_open = true;
        app.settings_query = "YouTube Premium audio".into();

        assert_eq!(
            app.stream_options(),
            crate::player::StreamOptions {
                premium_audio: false,
                prefer_music_only: false,
            }
        );

        let mut h = Harness::builder()
            .with_size(Vec2::new(1440.0, 900.0))
            .with_pixels_per_point(1.0)
            .with_context_setup(|ctx| configure_style(ctx, store::Theme::Classic))
            .build_ui_state(
                |ui, app: &mut YTDugem| {
                    let screen = ui.ctx().content_rect();
                    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(screen));
                    ui.set_clip_rect(screen);
                    app.draw(&mut ui);
                },
                app,
            );
        h.run_steps(2);

        let initial_gen = h.state().prepare_generation;
        h.get_by_role_and_label(egui::Role::CheckBox, "YouTube Premium audio")
            .click();
        h.run_steps(2);
        assert!(h.state().library.youtube_premium_audio);
        assert!(h.state().prepare_generation > initial_gen);

        let after_premium_gen = h.state().prepare_generation;
        h.state_mut().settings_query = "Prefer music-only version".into();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Prefer music-only version")
            .click();
        h.run_steps(2);
        assert!(h.state().library.prefer_music_only);
        assert!(h.state().prepare_generation > after_premium_gen);
        assert_eq!(
            h.state().stream_options(),
            crate::player::StreamOptions {
                premium_audio: true,
                prefer_music_only: true,
            }
        );

        // Stale Prepared event from before invalidation must not clear a newer in-flight key.
        let app = h.state_mut();
        app.preparing = Some("new-track".into());
        let current_gen = app.prepare_generation;
        app.tx
            .send(Event::Prepared(
                current_gen.saturating_sub(1),
                "new-track".into(),
                None,
            ))
            .unwrap();
        app.events(&egui::Context::default());
        assert_eq!(app.preparing.as_deref(), Some("new-track"));

        app.tx
            .send(Event::Prepared(current_gen, "new-track".into(), None))
            .unwrap();
        app.events(&egui::Context::default());
        assert_eq!(app.preparing, None);
    }
}
