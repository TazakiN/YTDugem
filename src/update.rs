//! Release check and in-place update of the portable ZIP.
//!
//! Upstream `DesktopUpdateChecker` asks GitHub for the latest release once per launch and opens
//! its installer in the browser. YTDugem ships a portable folder instead of an installer, so it
//! can also update that folder itself: download the release ZIP, verify its SHA-256, extract it
//! beside the app, swap the files and restart. Most releases change only the app, not the
//! bundled tools, so a release also carries its package split into parts (the app, and each
//! tool); the updater downloads only the parts whose files differ from the installed ones.
//! Releases are made by `.github/workflows/release.yml` (see `docs/RELEASING.md`); the asset
//! names below must match it.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// GitHub's "latest" skips drafts and pre-releases, so only stable releases prompt anyone.
const LATEST: &str = "https://api.github.com/repos/TazakiN/YTDugem/releases/latest";
pub const PACKAGE: &str = "YTDugem-windows-x86_64.zip";
/// The list of the package's parts, written by `scripts/package-windows.py`.
pub const PARTS: &str = "YTDugem-windows-x86_64-update.json";
/// Download, extraction and the replaced files, inside the app folder (same volume, so the swap
/// is a rename). Removed at the next start.
const STAGING: &str = ".update";
/// Passed to the restarted app: wait for the old one to release the library lock.
pub const AFTER_UPDATE: &str = "--after-update";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// The release page, for notes and a manual download.
    pub page: String,
    pub notes: String,
    /// What an in-app update downloads; `None` when the release lacks the portable ZIP or its
    /// `.sha256`, and only the release page is offered.
    pub package: Option<Package>,
}

/// Download links of one release, by asset name and only for fully uploaded assets.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    /// The portable ZIP and its `.sha256` file, used when the release has no parts list.
    pub zip: String,
    pub checksum: String,
    /// The parts list (`PARTS`), and every asset, among them the parts it names.
    pub parts: Option<String>,
    pub assets: BTreeMap<String, String>,
}

/// `PARTS`: the package split into ZIPs that together hold exactly the full package's files.
#[derive(Debug, Deserialize)]
struct Parts {
    parts: Vec<Part>,
}

#[derive(Debug, Deserialize)]
struct Part {
    /// The release asset: a ZIP with the same `YTDugem/` top folder as the full package.
    asset: String,
    sha256: String,
    size: u64,
    /// Each file it holds, by path under `YTDugem/` with `/` separators, and its SHA-256.
    files: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    state: String,
}

fn client(timeout: Duration) -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(timeout)
        .user_agent(concat!("YTDugem/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

/// The latest release when it is newer than this build; `None` when up to date or none exists.
pub fn check() -> Result<Option<Release>> {
    let response = client(Duration::from_secs(20))?
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .send()
        .context("Could not reach GitHub")?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let release: GitHubRelease = response.error_for_status()?.json()?;
    Ok(newer_release(release, CURRENT))
}

fn newer_release(release: GitHubRelease, current: &str) -> Option<Release> {
    if release.draft || release.prerelease {
        return None;
    }
    let version = release.tag_name.trim_start_matches('v').to_owned();
    if !is_newer(&version, current) {
        return None;
    }
    let assets: BTreeMap<String, String> = release
        .assets
        .into_iter()
        .filter(|a| {
            a.state == "uploaded" && a.browser_download_url.starts_with("https://github.com/")
        })
        .map(|a| (a.name, a.browser_download_url))
        .collect();
    let asset = |name: &str| assets.get(name).cloned();
    let package = asset(PACKAGE)
        .zip(asset(&format!("{PACKAGE}.sha256")))
        .map(|(zip, checksum)| Package {
            zip,
            checksum,
            parts: asset(PARTS),
            assets: assets.clone(),
        });
    Some(Release {
        version,
        page: release.html_url,
        notes: release.body.unwrap_or_default(),
        package,
    })
}

/// Numeric, part by part; a `-beta1` build counts as older than the release it leads up to
/// (upstream `DesktopUpdateChecker.isNewer`).
pub fn is_newer(latest: &str, current: &str) -> bool {
    let parse = |raw: &str| {
        let (base, pre) = match raw.split_once('-') {
            Some((base, _)) => (base, true),
            None => (raw, false),
        };
        let parts: Vec<u64> = base.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        (parts, pre)
    };
    let (l, l_pre) = parse(latest);
    let (c, c_pre) = parse(current);
    for i in 0..l.len().max(c.len()) {
        let (a, b) = (l.get(i).unwrap_or(&0), c.get(i).unwrap_or(&0));
        if a != b {
            return a > b;
        }
    }
    c_pre && !l_pre
}

/// The folder of a portable install this build can replace: `YTDugem.exe` with its `tools`
/// beside it. A build run from `target/`, a renamed exe, or another OS is updated by hand.
pub fn portable_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let named = exe.file_name()?.eq_ignore_ascii_case("YTDugem.exe");
    (named && dir.join("tools").join("mpv.exe").is_file()).then(|| dir.to_path_buf())
}

/// Downloads and verifies the package into `dir/.update`, then extracts it. Returns the extracted
/// `YTDugem` folder, the whole new package. Nothing outside `.update` is touched.
pub fn download(package: &Package, dir: &Path, progress: impl Fn(f32)) -> Result<PathBuf> {
    let staging = dir.join(STAGING);
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).with_context(|| {
        format!(
            "Cannot write to {}; download the update from its release page instead",
            dir.display()
        )
    })?;
    let client = client(Duration::from_secs(30 * 60))?;
    let extracted = staging.join("new");
    let root = extracted.join("YTDugem");
    fs::create_dir_all(&root)?;
    match &package.parts {
        Some(url) => {
            let parts: Parts = client
                .get(url)
                .send()?
                .error_for_status()?
                .json()
                .context("The release's parts list is unreadable")?;
            let mut done = 0;
            stage_parts(&parts, dir, &root, |part, total| {
                let url = package
                    .assets
                    .get(&part.asset)
                    .with_context(|| format!("The release is missing {}", part.asset))?;
                let zip = staging.join(&part.asset);
                fetch(&client, url, &zip, &part.sha256, |n, _| {
                    progress((done + n) as f32 / total as f32)
                })?;
                done += part.size;
                extract(&zip, &extracted)?;
                let _ = fs::remove_file(&zip);
                Ok(())
            })?;
        }
        None => {
            let sums = client
                .get(&package.checksum)
                .send()?
                .error_for_status()?
                .text()?;
            let expected =
                parse_checksum(&sums).context("The release's checksum file is unreadable")?;
            let zip = staging.join(PACKAGE);
            fetch(&client, &package.zip, &zip, &expected, |n, total| {
                if let Some(total) = total {
                    progress(n as f32 / total as f32);
                }
            })?;
            extract(&zip, &extracted)?;
            let _ = fs::remove_file(&zip);
        }
    }
    check_package(&root)?;
    Ok(root)
}

/// Fills `root` with the new package. A part whose files are all installed in `dir` already is
/// linked (or copied) from there; every other part comes from `fetch`, which downloads it and
/// extracts it into `root`, and gets the bytes of all parts it will fetch. Fetched files are
/// checked against the list.
fn stage_parts(
    parts: &Parts,
    dir: &Path,
    root: &Path,
    mut fetch: impl FnMut(&Part, u64) -> Result<()>,
) -> Result<()> {
    if let Some(path) = parts
        .parts
        .iter()
        .flat_map(|p| p.files.keys())
        .find(|path| !is_plain_relative(path))
    {
        bail!("The release's parts list names an unsafe path {path:?}; nothing was changed");
    }
    let (installed, missing): (Vec<&Part>, Vec<&Part>) = parts.parts.iter().partition(|part| {
        part.files
            .iter()
            .all(|(path, sha)| sha256_file(&dir.join(path)).is_ok_and(|h| h == *sha))
    });
    // Downloads first: extracting over a file linked below would write into the installed copy.
    let total = missing.iter().map(|p| p.size).sum::<u64>().max(1);
    for part in missing {
        fetch(part, total)?;
        for (path, sha) in &part.files {
            if sha256_file(&root.join(path)).ok().as_ref() != Some(sha) {
                bail!(
                    "The update part {} does not match its list at {path}; nothing was changed",
                    part.asset
                );
            }
        }
    }
    for path in installed.iter().flat_map(|p| p.files.keys()) {
        let (from, to) = (dir.join(path), root.join(path));
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        // A hard link is instant and takes no space; where linking fails, copy.
        if fs::hard_link(&from, &to).is_err() {
            fs::copy(&from, &to).with_context(|| format!("Could not copy {}", from.display()))?;
        }
    }
    Ok(())
}

/// A relative path that stays inside the folder it is joined to. Drive
/// letters, stream names and backslashes are refused on every platform,
/// since the package is extracted on Windows.
fn is_plain_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.contains([':', '\\'])
        && Path::new(path)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(hex(&hasher.finalize())),
            n => hasher.update(&buffer[..n]),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Downloads `url` to `path` and checks its SHA-256 against `expected`. `progress` gets the
/// bytes so far and the size, when the server tells it.
fn fetch(
    client: &reqwest::blocking::Client,
    url: &str,
    path: &Path,
    expected: &str,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    let mut response = client.get(url).send()?.error_for_status()?;
    let total = response.content_length().filter(|&n| n > 0);
    // About a hundred progress reports per file, not one per read.
    let step = total.map_or(1 << 20, |t| (t / 100).max(1));
    let mut file = fs::File::create(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    let mut done = 0u64;
    loop {
        let n = response.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        file.write_all(&buffer[..n])?;
        let before = done;
        done += n as u64;
        if done / step != before / step {
            progress(done, total);
        }
    }
    file.sync_all()?;
    if hex(&hasher.finalize()) != expected {
        bail!("The downloaded update is damaged (SHA-256 mismatch); nothing was changed");
    }
    Ok(())
}

/// The first word of a `sha256sum`-style line, when it is a SHA-256 in hex.
fn parse_checksum(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?.to_ascii_lowercase();
    (word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit())).then_some(word)
}

/// An update attempt that could not put every replaced item back: some are still in
/// `.update/old`. Its text never says the app was left unchanged.
#[derive(Debug)]
pub struct NotRestored(pub String);

impl std::fmt::Display for NotRestored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotRestored {}

fn check_package(root: &Path) -> Result<()> {
    for required in ["YTDugem.exe", "tools/mpv.exe", "tools/yt-dlp.exe"] {
        if !root.join(required).is_file() {
            bail!("The update package is missing {required}; nothing was changed");
        }
    }
    Ok(())
}

/// Windows' own `tar` (bsdtar) reads ZIP and refuses paths that leave the destination.
fn extract(zip: &Path, destination: &Path) -> Result<()> {
    let mut command = Command::new(system_tool("tar.exe"));
    command.arg("-xf").arg(zip).arg("-C").arg(destination);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command
        .output()
        .context("Could not start tar to unpack the update")?;
    if !output.status.success() {
        bail!(
            "Could not unpack the update: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// A program from `System32` by full path: `PATH` starts with the bundled tools folder.
fn system_tool(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32").join(name)
}

/// Moves each top-level item of the extracted package into `dir`, keeping what it replaces in
/// `.update/old` until the next start. Windows lets a running exe be renamed, not overwritten;
/// a folder with a file in use (a tool still running) cannot be moved at all. On any failure
/// everything moved so far goes back, so the app folder is left as it was; when a rename back
/// fails, the error is [`NotRestored`]. What an earlier attempt left in `.update/old` is put back
/// first, never deleted.
pub fn apply(dir: &Path, staged: &Path) -> Result<()> {
    let old = dir.join(STAGING).join("old");
    restore(dir, &old)?;
    check_package(staged)?;
    fs::create_dir_all(&old)?;
    let mut names: Vec<OsString> = fs::read_dir(staged)?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect::<std::io::Result<_>>()?;
    names.sort();
    swap(dir, staged, &old, names)
}

/// Puts back what an earlier attempt, whose rollback failed, left in `old`. Nothing in `old`
/// is deleted here: while anything cannot go back, the update stops, so an original item is
/// never destroyed before an update succeeds.
fn restore(dir: &Path, old: &Path) -> Result<()> {
    let entries = match fs::read_dir(old) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let name = entry?.file_name();
        let current = dir.join(&name);
        if current.symlink_metadata().is_ok() || fs::rename(old.join(&name), &current).is_err() {
            return Err(NotRestored(format!(
                "An earlier update attempt left {} in {}. Nothing more was changed; \
                 if YTDugem is missing it, copy it back into {}",
                name.to_string_lossy(),
                old.display(),
                dir.display()
            ))
            .into());
        }
    }
    Ok(())
}

fn swap(dir: &Path, staged: &Path, old: &Path, names: Vec<OsString>) -> Result<()> {
    swap_with(dir, staged, old, names, &|from, to| fs::rename(from, to))
}

/// `swap` with its renames supplied, so tests can make chosen ones fail.
fn swap_with(
    dir: &Path,
    staged: &Path,
    old: &Path,
    names: Vec<OsString>,
    rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<()> {
    let mut moved: Vec<(OsString, bool)> = vec![];
    for name in names {
        let current = dir.join(&name);
        let had = current.symlink_metadata().is_ok();
        let mut restored = true;
        let mut step = || -> std::io::Result<()> {
            if had {
                rename(&current, &old.join(&name))?;
            }
            if let Err(e) = rename(&staged.join(&name), &current) {
                if had && rename(&old.join(&name), &current).is_err() {
                    restored = false;
                }
                return Err(e);
            }
            Ok(())
        };
        if let Err(e) = step() {
            for (name, had) in moved.iter().rev() {
                if rename(&dir.join(name), &staged.join(name)).is_err() {
                    restored = false;
                }
                if *had && rename(&old.join(name), &dir.join(name)).is_err() {
                    restored = false;
                }
            }
            if !restored {
                return Err(NotRestored(format!(
                    "Could not replace {} ({e}), and some replaced files could not be put back; \
                     they are in {}",
                    name.to_string_lossy(),
                    old.display()
                ))
                .into());
            }
            return Err(e).with_context(|| {
                format!(
                    "Could not replace {}; the app was left unchanged",
                    name.to_string_lossy()
                )
            });
        }
        moved.push((name, had));
    }
    Ok(())
}

/// The installer's uninstall entry (`packaging/windows/ytdugem.iss` AppId, plus Inno's `_is1`).
const INSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{C8AB3870-DAD2-4919-849F-1B729CD32A70}_is1";

/// In a copy the setup installed (its uninstaller sits beside the exe), keeps the version shown in
/// Apps & features in step with the files an in-app update swapped in. Best effort.
pub fn record_installed_version(dir: &Path, version: &str) {
    if !cfg!(windows) || version.is_empty() || !dir.join("unins000.exe").is_file() {
        return;
    }
    let mut command = Command::new(system_tool("reg.exe"));
    command.args([
        "add",
        INSTALL_KEY,
        "/v",
        "DisplayVersion",
        "/t",
        "REG_SZ",
        "/d",
        version,
        "/f",
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let _ = command.output();
}

/// Starts the updated app, which waits for this one to exit.
pub fn restart(dir: &Path) -> Result<()> {
    Command::new(dir.join("YTDugem.exe"))
        .arg(AFTER_UPDATE)
        .current_dir(dir)
        .spawn()
        .context("Updated, but could not start YTDugem again; open it yourself")?;
    Ok(())
}

/// Removes what the last update left behind. The old exe may still be exiting, so retry briefly.
pub fn cleanup() {
    let Some(staging) = portable_dir().map(|d| d.join(STAGING)) else {
        return;
    };
    if !staging.exists() {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..20 {
            if fs::remove_dir_all(&staging).is_ok() || !staging.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

/// Opens a GitHub page in the default browser.
pub fn open_page(url: &str) -> Result<()> {
    if !url.starts_with("https://github.com/") {
        bail!("Refusing to open {url}");
    }
    #[cfg(windows)]
    let mut command = {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let mut c = Command::new(PathBuf::from(root).join("explorer.exe"));
        c.arg(url);
        c
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    command.spawn().context("Could not open the browser")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_like_upstream() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(is_newer("0.2.0", "0.2.0-beta1"));
        assert!(!is_newer("0.2.0-beta1", "0.2.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(!is_newer("1.0.0", "1.0"));
    }

    fn release(tag: &str, assets: &[(&str, &str)]) -> GitHubRelease {
        GitHubRelease {
            tag_name: tag.into(),
            html_url: "https://github.com/TazakiN/YTDugem/releases/tag/x".into(),
            body: Some("notes".into()),
            draft: false,
            prerelease: false,
            assets: assets
                .iter()
                .map(|(name, state)| GitHubAsset {
                    name: (*name).into(),
                    browser_download_url: format!("https://github.com/dl/{name}"),
                    state: (*state).into(),
                })
                .collect(),
        }
    }

    #[test]
    fn picks_the_portable_zip_and_its_checksum() {
        let both = [
            (PACKAGE, "uploaded"),
            ("YTDugem-windows-x86_64.zip.sha256", "uploaded"),
        ];
        let found = newer_release(release("v0.2.0", &both), "0.1.0").unwrap();
        assert_eq!(found.version, "0.2.0");
        let package = found.package.unwrap();
        assert_eq!(package.zip, format!("https://github.com/dl/{PACKAGE}"));
        assert_eq!(
            package.checksum,
            format!("https://github.com/dl/{PACKAGE}.sha256")
        );
        // A release from before the parts list updates from the full ZIP.
        assert_eq!(package.parts, None);
        let with_parts = [both[0], both[1], (PARTS, "uploaded")];
        let package = newer_release(release("v0.2.0", &with_parts), "0.1.0")
            .and_then(|r| r.package)
            .unwrap();
        assert_eq!(
            package.parts,
            Some(format!("https://github.com/dl/{PARTS}"))
        );
        // Without a checksum, or mid-upload, only the release page is offered.
        let no_sum = newer_release(release("v0.2.0", &[(PACKAGE, "uploaded")]), "0.1.0");
        assert_eq!(no_sum.unwrap().package, None);
        let partial = [
            (PACKAGE, "new"),
            ("YTDugem-windows-x86_64.zip.sha256", "uploaded"),
        ];
        assert_eq!(
            newer_release(release("v0.2.0", &partial), "0.1.0")
                .unwrap()
                .package,
            None
        );
        assert_eq!(newer_release(release("v0.1.0", &both), "0.1.0"), None);
        let mut pre = release("v0.3.0-beta1", &both);
        pre.prerelease = true;
        assert_eq!(newer_release(pre, "0.1.0"), None);
    }

    fn sha(text: &str) -> String {
        hex(&Sha256::digest(text.as_bytes()))
    }

    /// Parts as `(asset, [(path, content)])`, with the hashes of those contents.
    fn parts(list: &[(&str, &[(&str, &str)])]) -> Parts {
        Parts {
            parts: list
                .iter()
                .map(|(asset, files)| Part {
                    asset: (*asset).into(),
                    sha256: String::new(),
                    size: 10,
                    files: files.iter().map(|(p, c)| ((*p).into(), sha(c))).collect(),
                })
                .collect(),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("ytdugem-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn downloads_only_the_parts_that_changed() {
        let root = scratch("parts");
        let (app, new) = (root.join("app"), root.join("new"));
        package(&app, "old");
        fs::write(app.join("tools/mpv.exe"), "mpv 1").unwrap();
        fs::write(app.join("tools/yt-dlp.exe"), "yt-dlp 1").unwrap();
        let list: &[(&str, &[(&str, &str)])] = &[
            ("app.zip", &[("YTDugem.exe", "app 2")]),
            ("mpv.zip", &[("tools/mpv.exe", "mpv 1")]),
            ("yt-dlp.zip", &[("tools/yt-dlp.exe", "yt-dlp 2")]),
        ];
        let mut fetched = vec![];
        stage_parts(&parts(list), &app, &new, |part, total| {
            fetched.push((part.asset.clone(), total));
            let (_, files) = list.iter().find(|(a, _)| *a == part.asset).unwrap();
            for (path, content) in files.iter() {
                fs::create_dir_all(new.join(path).parent().unwrap())?;
                fs::write(new.join(path), content)?;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(fetched, [("app.zip".into(), 20), ("yt-dlp.zip".into(), 20)]);
        for (path, content) in [
            ("YTDugem.exe", "app 2"),
            ("tools/mpv.exe", "mpv 1"),
            ("tools/yt-dlp.exe", "yt-dlp 2"),
        ] {
            assert_eq!(fs::read_to_string(new.join(path)).unwrap(), content);
        }
        // The installed copy is untouched until `apply`.
        assert_eq!(fs::read_to_string(app.join("YTDugem.exe")).unwrap(), "old");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_part_that_does_not_match_its_list_is_refused() {
        let root = scratch("parts-bad");
        let (app, new) = (root.join("app"), root.join("new"));
        package(&app, "old");
        fs::create_dir_all(&new).unwrap();
        let list = parts(&[("app.zip", &[("YTDugem.exe", "app 2")])]);
        let result = stage_parts(&list, &app, &new, |_, _| {
            fs::write(new.join("YTDugem.exe"), "tampered")?;
            Ok(())
        });
        assert!(result.unwrap_err().to_string().contains("does not match"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_path_leaving_the_package_is_refused_before_anything_is_fetched() {
        let root = scratch("parts-path");
        for path in [
            "../outside.exe",
            "C:/Windows/x.exe",
            "C:x.exe",
            "tools\\..\\..\\x",
            "/etc/x",
            "tools/../../x",
            "",
        ] {
            let list = parts(&[("app.zip", &[(path, "x")])]);
            let result = stage_parts(&list, &root, &root.join("new"), |_, _| {
                panic!("fetched despite the unsafe path {path:?}")
            });
            assert!(result.is_err(), "{path:?}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_the_parts_list_the_packager_writes() {
        let parts: Parts = serde_json::from_str(
            r#"{"parts": [{"asset": "YTDugem-windows-x86_64-part-app.zip", "sha256": "ab",
                "size": 12, "files": {"YTDugem.exe": "cd", "tools/x.dll": "ef"}}]}"#,
        )
        .unwrap();
        assert_eq!(parts.parts[0].files["tools/x.dll"], "ef");
        assert_eq!(parts.parts[0].size, 12);
    }

    #[test]
    fn reads_sha256sum_lines() {
        let hash = "AB".repeat(32);
        assert_eq!(
            parse_checksum(&format!("{hash}  {PACKAGE}\n")),
            Some("ab".repeat(32))
        );
        assert_eq!(parse_checksum("not-a-hash file"), None);
        assert_eq!(parse_checksum(""), None);
    }

    fn package(root: &Path, marker: &str) {
        fs::create_dir_all(root.join("tools")).unwrap();
        for file in ["YTDugem.exe", "tools/mpv.exe", "tools/yt-dlp.exe"] {
            fs::write(root.join(file), marker).unwrap();
        }
    }

    #[test]
    fn swaps_the_app_folder_and_keeps_the_old_one() {
        let root = std::env::temp_dir().join(format!("ytdugem-update-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let app = root.join("app");
        let staged = root.join("staged");
        package(&app, "old");
        fs::write(app.join("user-note.txt"), "kept").unwrap();
        package(&staged, "new");
        fs::write(staged.join("NOTICE"), "new").unwrap();
        apply(&app, &staged).unwrap();
        assert_eq!(fs::read_to_string(app.join("YTDugem.exe")).unwrap(), "new");
        assert_eq!(
            fs::read_to_string(app.join("tools/mpv.exe")).unwrap(),
            "new"
        );
        assert_eq!(fs::read_to_string(app.join("NOTICE")).unwrap(), "new");
        assert_eq!(
            fs::read_to_string(app.join("user-note.txt")).unwrap(),
            "kept"
        );
        let old = app.join(STAGING).join("old");
        assert_eq!(fs::read_to_string(old.join("YTDugem.exe")).unwrap(), "old");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_failed_swap_restores_the_app_folder() {
        let root = std::env::temp_dir().join(format!("ytdugem-rollback-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let app = root.join("app");
        let staged = root.join("staged");
        let old = root.join("old");
        package(&app, "old");
        package(&staged, "new");
        fs::create_dir_all(&old).unwrap();
        // `missing` fails after the exe and tools have moved, like a tool still in use.
        let names = ["YTDugem.exe", "tools", "missing"]
            .map(OsString::from)
            .to_vec();
        let error = swap(&app, &staged, &old, names).unwrap_err();
        assert!(error.downcast_ref::<NotRestored>().is_none());
        assert!(format!("{error:#}").contains("left unchanged"));
        assert_eq!(fs::read_to_string(app.join("YTDugem.exe")).unwrap(), "old");
        assert_eq!(
            fs::read_to_string(app.join("tools/mpv.exe")).unwrap(),
            "old"
        );
        assert_eq!(
            fs::read_to_string(staged.join("YTDugem.exe")).unwrap(),
            "new"
        );
        assert_eq!(
            fs::read_to_string(staged.join("tools/mpv.exe")).unwrap(),
            "new"
        );
        assert!(fs::read_dir(&old).unwrap().next().is_none());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_failed_rollback_is_not_reported_as_unchanged_and_the_retry_restores() {
        let root = std::env::temp_dir().join(format!("ytdugem-held-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let app = root.join("app");
        let staged = root.join("staged");
        let old = app.join(STAGING).join("old");
        package(&app, "old");
        package(&staged, "new");
        fs::create_dir_all(&old).unwrap();
        // A scanner holds the new exe, and then the original one as it is put back.
        let rename = |from: &Path, to: &Path| {
            if from == staged.join("YTDugem.exe") || from == old.join("YTDugem.exe") {
                Err(std::io::Error::other("held"))
            } else {
                fs::rename(from, to)
            }
        };
        let names = ["YTDugem.exe", "tools"].map(OsString::from).to_vec();
        let error = swap_with(&app, &staged, &old, names, &rename).unwrap_err();
        assert!(error.downcast_ref::<NotRestored>().is_some());
        assert!(!app.join("YTDugem.exe").exists());
        assert_eq!(fs::read_to_string(old.join("YTDugem.exe")).unwrap(), "old");
        // The retry puts the original back before swapping, instead of deleting it.
        apply(&app, &staged).unwrap();
        assert_eq!(fs::read_to_string(app.join("YTDugem.exe")).unwrap(), "new");
        assert_eq!(fs::read_to_string(old.join("YTDugem.exe")).unwrap(), "old");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn apply_refuses_and_deletes_nothing_when_a_leftover_cannot_go_back() {
        let root = std::env::temp_dir().join(format!("ytdugem-leftover-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let app = root.join("app");
        let staged = root.join("staged");
        let old = app.join(STAGING).join("old");
        package(&app, "current");
        package(&staged, "new");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("YTDugem.exe"), "original").unwrap();
        let error = apply(&app, &staged).unwrap_err();
        assert!(error.downcast_ref::<NotRestored>().is_some());
        assert_eq!(
            fs::read_to_string(old.join("YTDugem.exe")).unwrap(),
            "original"
        );
        assert_eq!(
            fs::read_to_string(app.join("YTDugem.exe")).unwrap(),
            "current"
        );
        assert_eq!(
            fs::read_to_string(staged.join("YTDugem.exe")).unwrap(),
            "new"
        );
        fs::remove_dir_all(&root).unwrap();
    }
}
