//! Web pictures (thumbnails, artwork) cached on disk, so they survive restarts and a picture
//! forgotten to save memory comes back from disk instead of the network.
//!
//! A cache file is named after a hash of its URI and holds the URI on its first line, then the
//! downloaded bytes unchanged. Only successful downloads are written, so a failure is retried
//! the next time the picture is requested.

use eframe::egui::{
    self,
    load::{Bytes, BytesLoadResult, BytesLoader, BytesPoll, LoadError},
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    task::Poll,
    time::{Duration, SystemTime},
};

/// The cache stays under this many bytes: least recently used files go first.
const CAP_BYTES: u64 = 150 * 1024 * 1024;
const WORKERS: usize = 6;
/// A picture larger than this is refused rather than held in memory and on disk.
const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
/// The cache folder is pruned after this many writes, so a long session stays under the cap.
const PRUNE_EVERY: usize = 50;
/// A temporary file this old belongs to a write that never finished.
const STALE_TEMP: Duration = Duration::from_secs(600);

type Entry = Poll<Result<Arc<[u8]>, String>>;
type Download = fn(&str) -> Result<Vec<u8>, String>;

struct Job {
    ctx: egui::Context,
    uri: String,
}

pub struct DiskImageLoader {
    cache: Arc<Mutex<HashMap<String, Entry>>>,
    jobs: mpsc::Sender<Job>,
}

impl DiskImageLoader {
    pub const ID: &'static str = egui::generate_loader_id!(DiskImageLoader);

    fn new(dir: PathBuf, download: Download) -> Self {
        let cache: Arc<Mutex<HashMap<String, Entry>>> = Arc::default();
        let (jobs, queue) = mpsc::channel::<Job>();
        let queue = Arc::new(Mutex::new(queue));
        for i in 0..WORKERS {
            let (dir, cache, queue) = (dir.clone(), cache.clone(), queue.clone());
            let _ = std::thread::Builder::new()
                .name(format!("image-cache-{i}"))
                .spawn(move || loop {
                    let Ok(Job { ctx, uri }) = queue
                        .lock()
                        .map_err(drop)
                        .and_then(|q| q.recv().map_err(drop))
                    else {
                        return;
                    };
                    // Forgotten while queued: nobody is waiting for it any more.
                    if !cache.lock().is_ok_and(|c| c.contains_key(&uri)) {
                        continue;
                    }
                    let result = fetch(&dir, &uri, download).map(Arc::from);
                    let finished = match cache.lock() {
                        Ok(mut c) => match c.get_mut(&uri) {
                            Some(entry) => {
                                *entry = Poll::Ready(result);
                                true
                            }
                            None => false,
                        },
                        Err(_) => false,
                    };
                    // Never lock the context while holding the cache lock.
                    if finished {
                        ctx.request_repaint();
                    }
                });
        }
        Self { cache, jobs }
    }
}

impl BytesLoader for DiskImageLoader {
    fn id(&self) -> &str {
        Self::ID
    }

    fn load(&self, ctx: &egui::Context, uri: &str) -> BytesLoadResult {
        if !uri.starts_with("https://") {
            return Err(LoadError::NotSupported);
        }
        let mut cache = self.cache.lock().map_err(|_| LoadError::NotSupported)?;
        match cache.get(uri) {
            Some(Poll::Ready(Ok(bytes))) => Ok(BytesPoll::Ready {
                size: None,
                bytes: Bytes::Shared(bytes.clone()),
                // egui_extras' image loader guesses the format from the bytes.
                mime: None,
            }),
            Some(Poll::Ready(Err(err))) => Err(LoadError::Loading(err.clone())),
            Some(Poll::Pending) => Ok(BytesPoll::Pending { size: None }),
            None => {
                cache.insert(uri.to_owned(), Poll::Pending);
                drop(cache);
                let job = Job {
                    ctx: ctx.clone(),
                    uri: uri.to_owned(),
                };
                if self.jobs.send(job).is_err() {
                    let err = format!("Could not load {uri:?}: the image workers stopped");
                    if let Ok(mut c) = self.cache.lock() {
                        c.insert(uri.to_owned(), Poll::Ready(Err(err.clone())));
                    }
                    return Err(LoadError::Loading(err));
                }
                Ok(BytesPoll::Pending { size: None })
            }
        }
    }

    fn forget(&self, uri: &str) {
        if let Ok(mut c) = self.cache.lock() {
            c.remove(uri);
        }
    }

    fn forget_all(&self) {
        if let Ok(mut c) = self.cache.lock() {
            c.clear();
        }
    }

    fn byte_size(&self) -> usize {
        self.cache.lock().map_or(0, |c| {
            c.values()
                .map(|entry| match entry {
                    Poll::Ready(Ok(bytes)) => bytes.len(),
                    Poll::Ready(Err(err)) => err.len(),
                    Poll::Pending => 0,
                })
                .sum()
        })
    }

    fn has_pending(&self) -> bool {
        self.cache
            .lock()
            .is_ok_and(|c| c.values().any(Poll::is_pending))
    }
}

/// Registers the one disk-backed loader for `https://` pictures, shared by every context,
/// and on first use prunes the cache folder in the background.
pub fn install(ctx: &egui::Context) {
    static LOADER: OnceLock<Arc<DiskImageLoader>> = OnceLock::new();
    if ctx.is_loader_installed(DiskImageLoader::ID) {
        return;
    }
    let loader = LOADER.get_or_init(|| {
        let dir = cache_dir();
        let pruned = dir.clone();
        let _ = std::thread::Builder::new()
            .name("image-cache-prune".into())
            .spawn(move || prune(&pruned, CAP_BYTES));
        Arc::new(DiskImageLoader::new(dir, download))
    });
    ctx.add_bytes_loader(loader.clone());
}

/// `%LOCALAPPDATA%\YTDugem\cache\images` on Windows; `cache/images` inside the data folder
/// when `BITCHORD_DATA_DIR` overrides it, so tests and smoke runs leave the real profile alone.
fn cache_dir() -> PathBuf {
    if let Some(data) = crate::store::data_path().parent() {
        if std::env::var_os("BITCHORD_DATA_DIR").is_some() {
            return data.join("cache").join("images");
        }
    }
    directories::ProjectDirs::from("", "", "YTDugem")
        .map(|d| d.cache_dir().join("images"))
        .unwrap_or_else(|| std::env::temp_dir().join("YTDugem").join("images"))
}

fn file_name(uri: &str) -> String {
    let hash = Sha256::digest(uri.as_bytes());
    let hex: String = hash[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("{hex}.img")
}

/// The cached bytes of `uri`, else a fresh download that is then cached. Disk errors only
/// cost the cache, never the picture.
fn fetch(dir: &Path, uri: &str, download: Download) -> Result<Vec<u8>, String> {
    let path = dir.join(file_name(uri));
    if let Some(bytes) = read_cached(&path, uri) {
        // Pruning removes the oldest modification times first, so a hit counts as a use.
        if let Ok(file) = fs::File::options().write(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        return Ok(bytes);
    }
    let bytes = download(uri)?;
    if write_cached(dir, &path, uri, &bytes).is_ok() {
        static WRITES: AtomicUsize = AtomicUsize::new(0);
        if prune_due(&WRITES) {
            let dir = dir.to_owned();
            let _ = std::thread::Builder::new()
                .name("image-cache-prune".into())
                .spawn(move || prune(&dir, CAP_BYTES));
        }
    }
    Ok(bytes)
}

/// Counts one cache write; true on every [`PRUNE_EVERY`]th.
fn prune_due(writes: &AtomicUsize) -> bool {
    (writes.fetch_add(1, Ordering::Relaxed) + 1).is_multiple_of(PRUNE_EVERY)
}

/// The bytes stored for `uri`, or `None` when the file is missing, unreadable, or belongs to
/// another URI that hashed to the same name.
fn read_cached(path: &Path, uri: &str) -> Option<Vec<u8>> {
    let mut data = vec![];
    fs::File::open(path).ok()?.read_to_end(&mut data).ok()?;
    let newline = data.iter().position(|&b| b == b'\n')?;
    if &data[..newline] != uri.as_bytes() || newline + 1 == data.len() {
        return None;
    }
    data.drain(..=newline);
    Some(data)
}

/// Writes to a temporary file first and renames it into place, so a crash never leaves a
/// truncated picture under the final name.
fn write_cached(dir: &Path, path: &Path, uri: &str, bytes: &[u8]) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let temp = path.with_extension(format!(
        "{}.{:?}.tmp",
        std::process::id(),
        std::thread::current().id()
    ));
    let written = (|| {
        let mut file = fs::File::create(&temp)?;
        file.write_all(uri.as_bytes())?;
        file.write_all(b"\n")?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

fn download(uri: &str) -> Result<Vec<u8>, String> {
    static CLIENT: std::sync::LazyLock<reqwest::Result<reqwest::blocking::Client>> =
        std::sync::LazyLock::new(|| {
            reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(20))
                .user_agent(concat!("Mozilla/5.0 YTDugem/", env!("CARGO_PKG_VERSION")))
                .build()
        });
    let client = CLIENT
        .as_ref()
        .map_err(|e| format!("Could not start the HTTP client: {e}"))?;
    let response = client
        .get(uri)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|e| format!("Could not load {uri:?}: {e}"))?;
    let bytes = read_capped(response, MAX_IMAGE_BYTES)
        .map_err(|e| format!("Could not load {uri:?}: {e}"))?;
    if bytes.is_empty() {
        return Err(format!("Could not load {uri:?}: empty response"));
    }
    Ok(bytes)
}

/// All of `reader`, failing once it is longer than `max` bytes.
fn read_capped(reader: impl Read, max: u64) -> Result<Vec<u8>, String> {
    let mut bytes = vec![];
    reader
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max {
        return Err(format!("image is larger than {max} bytes"));
    }
    Ok(bytes)
}

/// Deletes the least recently used pictures until the folder holds at most `cap` bytes, and
/// temporary files left by interrupted writes.
fn prune(dir: &Path, cap: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut files = vec![];
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        match path.extension().and_then(|e| e.to_str()) {
            Some("img") => files.push((modified, meta.len(), path)),
            Some("tmp")
                if now
                    .duration_since(modified)
                    .is_ok_and(|age| age >= STALE_TEMP) =>
            {
                let _ = fs::remove_file(&path);
            }
            _ => {}
        }
    }
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, path) in files {
        if total <= cap {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ytdugem-image-cache-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn offline(uri: &str) -> Result<Vec<u8>, String> {
        Err(format!("offline: {uri}"))
    }

    #[test]
    fn cached_file_round_trips_and_rejects_another_uri() {
        let dir = temp_dir("round-trip");
        let uri = "https://lh3.googleusercontent.com/abc=w544-h544-l90-rj";
        let path = dir.join(file_name(uri));
        write_cached(&dir, &path, uri, b"\xff\xd8picture\nwith newline").unwrap();

        assert_eq!(
            read_cached(&path, uri).as_deref(),
            Some(&b"\xff\xd8picture\nwith newline"[..])
        );
        // A different URI landing on the same file name is a miss, not the wrong picture.
        assert_eq!(
            read_cached(&path, "https://i.ytimg.com/vi/x/hq.jpg?sqp=1"),
            None
        );
        assert_eq!(
            fetch(&dir, uri, offline).unwrap(),
            b"\xff\xd8picture\nwith newline"
        );
        assert!(fetch(&dir, "https://example.com/missing", offline).is_err());
        // A failed download leaves nothing behind.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_capped_refuses_oversized_images() {
        assert_eq!(read_capped(&b"abcd"[..], 4).unwrap(), b"abcd");
        assert!(read_capped(&b"abcde"[..], 4).is_err());
        assert!(read_capped(&b""[..], 4).unwrap().is_empty());
    }

    #[test]
    fn prune_is_due_every_fifty_writes() {
        let writes = AtomicUsize::new(0);
        let due: Vec<usize> = (1..=120).filter(|_| prune_due(&writes)).collect();
        assert_eq!(due, [50, 100]);
    }

    #[test]
    fn file_names_are_stable() {
        assert_eq!(file_name("https://a"), file_name("https://a"));
        assert_ne!(file_name("https://a"), file_name("https://b"));
        // Pinned so a dependency update cannot silently orphan everyone's cache.
        assert_eq!(
            file_name("https://a"),
            "44f833239a3830c06cd05a0469cc989d.img"
        );
    }

    #[test]
    fn prune_drops_least_recently_used_until_under_cap() {
        let dir = temp_dir("prune");
        let base = SystemTime::now() - Duration::from_secs(3600);
        for (i, name) in ["old", "mid", "new"].iter().enumerate() {
            let path = dir.join(format!("{name}.img"));
            fs::write(&path, vec![0u8; 100]).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(base + Duration::from_secs(60 * i as u64))
                .unwrap();
        }
        let stale = dir.join("x.img.1.tmp");
        fs::write(&stale, b"partial").unwrap();
        fs::File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(base)
            .unwrap();
        let fresh = dir.join("y.img.2.tmp");
        fs::write(&fresh, b"writing").unwrap();

        prune(&dir, 250);

        let mut left: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["mid.img", "new.img", "y.img.2.tmp"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loader_serves_a_cached_picture_without_the_network() {
        let dir = temp_dir("loader");
        let uri = "https://i.ytimg.com/vi/abc/hqdefault.jpg?sqp=xyz";
        write_cached(&dir, &dir.join(file_name(uri)), uri, b"bytes").unwrap();
        let loader = DiskImageLoader::new(dir.clone(), offline);
        let ctx = egui::Context::default();

        assert!(matches!(
            loader.load(&ctx, uri),
            Ok(BytesPoll::Pending { .. })
        ));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let bytes = loop {
            match loader.load(&ctx, uri) {
                Ok(BytesPoll::Ready { bytes, mime, .. }) => {
                    assert_eq!(mime, None);
                    break bytes;
                }
                Ok(BytesPoll::Pending { .. }) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                other => panic!("unexpected {:?}", other.err()),
            }
        };
        assert_eq!(&*bytes, b"bytes");
        assert!(!loader.has_pending());
        assert!(matches!(
            loader.load(&ctx, "file:///x.png"),
            Err(LoadError::NotSupported)
        ));
        let _ = fs::remove_dir_all(&dir);
    }
}
