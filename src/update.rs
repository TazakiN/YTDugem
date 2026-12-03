//! Release check and in-place update of the portable ZIP.
//!
//! Upstream `DesktopUpdateChecker` asks GitHub for the latest release once per launch and opens
//! its installer in the browser. YTDugem ships a portable folder instead of an installer, so it
//! can also update that folder itself: download the release ZIP, verify its SHA-256, extract it
//! beside the app, swap the files and restart. The package holds only the app: the tools come
//! from their own projects (`crate::tools`), and the `tools` folder is left as it is.
//! Releases are made by `.github/workflows/release.yml` (see `docs/RELEASING.md`); the asset
//! names below must match it.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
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
/// Download, extraction and the replaced files, inside the app folder (same volume, so the swap
/// is a rename). Removed at the next start.
const STAGING: &str = ".update";
/// Written inside `.update` once `apply` finishes swapping every file, so a later cleanup knows
/// `.update/old` is no longer needed for rollback recovery.
const APPLIED_MARKER: &str = ".applied";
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

/// Download links of the portable ZIP and its `.sha256` file, only when both are fully uploaded.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub zip: String,
    pub checksum: String,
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

pub(crate) fn client(timeout: Duration) -> Result<reqwest::blocking::Client> {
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
    let asset = |name: &str| {
        release
            .assets
            .iter()
            .find(|a| {
                a.name == name
                    && a.state == "uploaded"
                    && a.browser_download_url.starts_with("https://github.com/")
            })
            .map(|a| a.browser_download_url.clone())
    };
    let package = asset(PACKAGE)
        .zip(asset(&format!("{PACKAGE}.sha256")))
        .map(|(zip, checksum)| Package { zip, checksum });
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
    prepare_staging(dir, &staging)?;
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
    let sums = client
        .get(&package.checksum)
        .send()?
        .error_for_status()?
        .text()?;
    let expected = parse_checksum(&sums).context("The release's checksum file is unreadable")?;
    let zip = staging.join(PACKAGE);
    fetch(&client, &package.zip, &zip, &expected, |n, total| {
        if let Some(total) = total {
            progress(n as f32 / total as f32);
        }
    })?;
    extract(&zip, &extracted)?;
    let _ = fs::remove_file(&zip);
    check_package(&root)?;
    Ok(root)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Downloads `url` to `path` and checks its SHA-256 against `expected`. `progress` gets the
/// bytes so far and the size, when the server tells it.
pub(crate) fn fetch(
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
        bail!(
            "The download of {} is damaged (SHA-256 mismatch); nothing was changed",
            url.rsplit('/').next().unwrap_or(url)
        );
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

/// The package is the app alone. One that carries `tools` would replace the downloaded ones
/// without updating their record (`crate::tools`), so it is refused.
fn check_package(root: &Path) -> Result<()> {
    if !root.join("YTDugem.exe").is_file() {
        bail!("The update package is missing YTDugem.exe; nothing was changed");
    }
    if root.join("tools").exists() {
        bail!("The update package carries a tools folder; nothing was changed");
    }
    Ok(())
}

/// Windows' own `tar` (bsdtar) reads ZIP and refuses paths that leave the destination.
pub(crate) fn extract(zip: &Path, destination: &Path) -> Result<()> {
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
/// Clears `.update` before a fresh download, but never deletes un-restored originals from an
/// earlier failed rollback: puts `.update/old` back first (or stops with [`NotRestored`]).
fn prepare_staging(dir: &Path, staging: &Path) -> Result<()> {
    if !staging.join(APPLIED_MARKER).is_file() {
        restore(dir, &staging.join("old"))?;
    }
    let _ = fs::remove_dir_all(staging);
    Ok(())
}

fn dir_has_entries(dir: &Path) -> bool {
    fs::read_dir(dir)
        .ok()
        .and_then(|mut entries| entries.next())
        .is_some()
}

/// Whether `.update` can be deleted safely on startup. When an earlier rollback failed (no
/// `.applied` marker and `.update/old` still holds original files), normal startup keeps it.
fn can_cleanup(staging: &Path, after_update: bool) -> bool {
    after_update || staging.join(APPLIED_MARKER).is_file() || !dir_has_entries(&staging.join("old"))
}

pub fn apply(dir: &Path, staged: &Path) -> Result<()> {
    let old = dir.join(STAGING).join("old");
    restore(dir, &old)?;
    check_package(staged)?;
    fs::create_dir_all(&old)?;
    let mut names: Vec<OsString> = fs::read_dir(staged)?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect::<std::io::Result<_>>()?;
    names.sort();
    swap(dir, staged, &old, names)?;
    let _ = fs::write(dir.join(STAGING).join(APPLIED_MARKER), b"");
    Ok(())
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
/// On a normal start, keeps `.update` if a failed rollback left un-restored originals in `.update/old`.
pub fn cleanup(after_update: bool) {
    let Some(staging) = portable_dir().map(|d| d.join(STAGING)) else {
        return;
    };
    if !staging.exists() || !can_cleanup(&staging, after_update) {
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
        fs::create_dir_all(root.join("source")).unwrap();
        for file in ["YTDugem.exe", "source/main.rs"] {
            fs::write(root.join(file), marker).unwrap();
        }
    }

    #[test]
    fn a_package_is_the_app_alone() {
        let root = std::env::temp_dir().join(format!("ytdugem-package-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        package(&root, "new");
        check_package(&root).unwrap();
        // The downloaded tools stay as they are, recorded in `runtime-sources.json`.
        fs::create_dir_all(root.join("tools")).unwrap();
        assert!(check_package(&root).is_err());
        fs::remove_dir_all(root.join("tools")).unwrap();
        fs::remove_file(root.join("YTDugem.exe")).unwrap();
        assert!(check_package(&root).is_err());
        fs::remove_dir_all(&root).unwrap();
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
            fs::read_to_string(app.join("source/main.rs")).unwrap(),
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
        // `missing` fails after the exe and source have moved, like a file still in use.
        let names = ["YTDugem.exe", "source", "missing"]
            .map(OsString::from)
            .to_vec();
        let error = swap(&app, &staged, &old, names).unwrap_err();
        assert!(error.downcast_ref::<NotRestored>().is_none());
        assert!(format!("{error:#}").contains("left unchanged"));
        assert_eq!(fs::read_to_string(app.join("YTDugem.exe")).unwrap(), "old");
        assert_eq!(
            fs::read_to_string(app.join("source/main.rs")).unwrap(),
            "old"
        );
        assert_eq!(
            fs::read_to_string(staged.join("YTDugem.exe")).unwrap(),
            "new"
        );
        assert_eq!(
            fs::read_to_string(staged.join("source/main.rs")).unwrap(),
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
        let names = ["YTDugem.exe", "source"].map(OsString::from).to_vec();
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

    #[test]
    fn cleanup_and_download_preserve_unrestored_originals() {
        let root = std::env::temp_dir().join(format!("ytdugem-preserve-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let app = root.join("app");
        let staging = app.join(STAGING);
        let old = staging.join("old");
        package(&app, "current");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("YTDugem.exe"), "original").unwrap();

        // Failed rollback left `.update/old` without `.applied`: normal startup must keep it,
        // and a fresh download must refuse rather than deleting `.update/old`.
        assert!(!can_cleanup(&staging, false));
        let err = prepare_staging(&app, &staging).unwrap_err();
        assert!(err.downcast_ref::<NotRestored>().is_some());
        assert_eq!(
            fs::read_to_string(old.join("YTDugem.exe")).unwrap(),
            "original"
        );

        // Once the update actually succeeded (`.applied` marker or `--after-update`), cleanup is safe.
        assert!(can_cleanup(&staging, true));
        fs::write(staging.join(APPLIED_MARKER), b"").unwrap();
        assert!(can_cleanup(&staging, false));
        prepare_staging(&app, &staging).unwrap();
        assert!(!staging.exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
