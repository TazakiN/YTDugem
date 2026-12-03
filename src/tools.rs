//! The audio and download tools: mpv, FFmpeg (with ffprobe), yt-dlp and Deno. Releases do not
//! carry them. On Windows the app downloads each one from its own project's GitHub release, at
//! the version pinned in `scripts/runtime-tools.json` and checked against its SHA-256, into the
//! `tools` folder (`crate::runtime::tools_dir`). A later release that pins another version
//! downloads that tool again; the others stay.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const PINS: &str = include_str!("../scripts/runtime-tools.json");
/// What each tool must provide. A file of a tool's archive is kept when it is one of these or
/// a DLL, as `scripts/package-windows.py` does.
const EXECUTABLES: [(&str, &[&str]); 4] = [
    ("mpv", &["mpv.exe"]),
    ("ffmpeg", &["ffmpeg.exe", "ffprobe.exe"]),
    ("yt-dlp", &["yt-dlp.exe"]),
    ("deno", &["deno.exe"]),
];
/// Beside the `tools` folder: the archive each installed tool came from. The portable ZIP of
/// 0.4.8 and earlier, which carried the tools, wrote the same file, so those tools are kept.
const INSTALLED: &str = "runtime-sources.json";
/// Downloads and unpacking, beside the `tools` folder. Removed when done.
const STAGING: &str = ".tools-download";

#[derive(Deserialize)]
struct Pin {
    repo: String,
    tag: String,
    asset: String,
    sha256: String,
}

impl Pin {
    fn url(&self) -> String {
        format!(
            "https://github.com/{}/releases/download/{}/{}",
            self.repo, self.tag, self.asset
        )
    }
}

#[derive(Serialize, Deserialize)]
struct Source {
    url: String,
    sha256: String,
}

fn pins() -> BTreeMap<String, Pin> {
    serde_json::from_str(PINS).expect("scripts/runtime-tools.json is valid")
}

fn executables(tool: &str) -> &'static [&'static str] {
    EXECUTABLES
        .iter()
        .find(|(name, _)| *name == tool)
        .map_or(&[], |(_, files)| files)
}

/// The tools to download before the app can play: none elsewhere than Windows, where the
/// system's own are used.
pub fn missing() -> Vec<String> {
    match crate::runtime::tools_dir() {
        Some(tools) if cfg!(windows) => missing_in(&tools),
        _ => vec![],
    }
}

/// A tool is already installed when its executables exist and came from the pinned archive.
fn is_installed(tools: &Path, installed: &BTreeMap<String, Source>, name: &str, pin: &Pin) -> bool {
    installed.get(name).map(|s| &s.sha256) == Some(&pin.sha256)
        && executables(name)
            .iter()
            .all(|file| tools.join(file).is_file())
}

/// A tool is missing when one of its files is, or it came from another archive than the pinned
/// one.
fn missing_in(tools: &Path) -> Vec<String> {
    let installed = read_installed(tools);
    pins()
        .into_iter()
        .filter(|(name, pin)| !is_installed(tools, &installed, name, pin))
        .map(|(name, _)| name)
        .collect()
}

fn record(tools: &Path) -> PathBuf {
    tools.parent().unwrap_or(tools).join(INSTALLED)
}

fn read_installed(tools: &Path) -> BTreeMap<String, Source> {
    fs::read(record(tools))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Downloads and installs `names`. `progress` gets the share done, 0 to 1. Blocks; call off
/// the GUI thread, and before mpv starts: Windows cannot replace a running exe.
pub fn install(names: &[String], progress: impl Fn(f32)) -> Result<()> {
    let tools = crate::runtime::tools_dir().context("Cannot find the application folder")?;
    let client = crate::update::client(Duration::from_secs(30 * 60))?;
    install_in(&tools, names, progress, |url, path, sha256, progress| {
        crate::update::fetch(&client, url, path, sha256, progress)
            .with_context(|| format!("Could not download {url}"))
    })
}

/// `install` with its download supplied: `download(url, path, sha256, progress)` saves the
/// verified file to `path`.
fn install_in(
    tools: &Path,
    names: &[String],
    progress: impl Fn(f32),
    mut download: impl FnMut(&str, &Path, &str, &mut dyn FnMut(u64, Option<u64>)) -> Result<()>,
) -> Result<()> {
    let pins = pins();
    let installed = read_installed(tools);
    let pending: Vec<(&String, &Pin)> = names
        .iter()
        .map(|name| {
            let pin = pins
                .get(name)
                .with_context(|| format!("No such tool: {name}"))?;
            Ok((name, pin))
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|(name, pin)| !is_installed(tools, &installed, name, pin))
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    let staging = tools.parent().unwrap_or(tools).join(STAGING);
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)
        .and_then(|()| fs::create_dir_all(tools))
        .with_context(|| format!("Cannot write to {}", tools.display()))?;
    let count = pending.len() as f32;
    for (i, (name, pin)) in pending.into_iter().enumerate() {
        let (url, archive) = (pin.url(), staging.join(&pin.asset));
        download(&url, &archive, &pin.sha256, &mut |done, total| {
            let share = total.map_or(0.0, |t| done as f32 / t as f32);
            progress((i as f32 + share) / count);
        })?;
        let unpacked = staging.join(name);
        fs::create_dir_all(&unpacked)?;
        unpack(&archive, &unpacked)?;
        let wanted = |file: &Path| {
            let lower = file
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            lower.ends_with(".dll") || executables(name).contains(&lower.as_str())
        };
        for file in files(&unpacked)?.into_iter().filter(|f| wanted(f)) {
            let to = tools.join(file.file_name().unwrap_or_default());
            fs::copy(&file, &to).with_context(|| {
                format!(
                    "Could not write {}; close any program using it and try again",
                    to.display()
                )
            })?;
        }
        if let Some(file) = executables(name).iter().find(|f| !tools.join(f).is_file()) {
            bail!("The {name} download has no {file}");
        }
        let mut installed = read_installed(tools);
        installed.insert(
            name.clone(),
            Source {
                url,
                sha256: pin.sha256.clone(),
            },
        );
        let temporary = staging.join(INSTALLED);
        fs::write(&temporary, serde_json::to_vec_pretty(&installed)?)?;
        fs::rename(&temporary, record(tools))?;
        progress((i + 1) as f32 / count);
    }
    let _ = fs::remove_dir_all(&staging);
    Ok(())
}

/// A single `.exe` is the tool itself; a `.zip` or `.7z` holds it.
fn unpack(archive: &Path, destination: &Path) -> Result<()> {
    let name = archive
        .file_name()
        .context("No file name")?
        .to_string_lossy()
        .to_lowercase();
    if name.ends_with(".exe") {
        fs::copy(archive, destination.join(&name))?;
    } else if name.ends_with(".7z") {
        // Windows 10's own tar cannot read 7z.
        sevenz_rust2::decompress_file(archive, destination)
            .with_context(|| format!("Could not unpack {name}"))?;
    } else {
        crate::update::extract(archive, destination)
            .with_context(|| format!("Could not unpack {name}"))?;
    }
    Ok(())
}

/// Every file under `dir`.
fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found = vec![];
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            found.extend(files(&path)?);
        } else {
            found.push(path);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("ytdugem-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn every_pinned_tool_names_what_it_provides() {
        let pins = pins();
        let mut names: Vec<_> = pins.keys().map(String::as_str).collect();
        let mut known: Vec<_> = EXECUTABLES.iter().map(|(name, _)| *name).collect();
        names.sort();
        known.sort();
        assert_eq!(names, known);
        for pin in pins.values() {
            assert!(pin.url().starts_with("https://github.com/"));
            assert_eq!(pin.sha256.len(), 64);
        }
    }

    #[test]
    fn a_tool_is_missing_until_its_pinned_archive_is_installed() {
        let root = scratch("tools-missing");
        let tools = root.join("tools");
        let mut all: Vec<String> = pins().into_keys().collect();
        all.sort();
        assert_eq!(missing_in(&tools), all, "nothing installed");
        fs::create_dir_all(&tools).unwrap();
        for (_, files) in EXECUTABLES {
            for file in files {
                fs::write(tools.join(file), "x").unwrap();
            }
        }
        assert_eq!(missing_in(&tools), all, "files without a record");
        // The record the 0.4.8 package wrote beside its bundled tools.
        let record: BTreeMap<_, _> = pins()
            .into_iter()
            .map(|(name, pin)| {
                let source = Source {
                    url: pin.url(),
                    sha256: pin.sha256,
                };
                (name, source)
            })
            .collect();
        fs::write(root.join(INSTALLED), serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(missing_in(&tools).is_empty());
        fs::remove_file(tools.join("ffprobe.exe")).unwrap();
        assert_eq!(missing_in(&tools), ["ffmpeg"]);
        let mut stale = record;
        stale.get_mut("ffmpeg").unwrap().sha256 = "0".repeat(64);
        stale.get_mut("mpv").unwrap().sha256 = "0".repeat(64);
        fs::write(tools.join("ffprobe.exe"), "x").unwrap();
        fs::write(root.join(INSTALLED), serde_json::to_vec(&stale).unwrap()).unwrap();
        assert_eq!(missing_in(&tools), ["ffmpeg", "mpv"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn installs_a_tool_and_records_its_archive() {
        let root = scratch("tools-install");
        let tools = root.join("tools");
        let shares = std::cell::RefCell::new(vec![]);
        let mut urls = vec![];
        install_in(
            &tools,
            &["yt-dlp".into()],
            |f| shares.borrow_mut().push(f),
            |url, path, _, progress| {
                urls.push(url.to_owned());
                fs::write(path, "yt-dlp")?;
                progress(3, Some(6));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(tools.join("yt-dlp.exe")).unwrap(),
            "yt-dlp"
        );
        assert_eq!(urls, [pins()["yt-dlp"].url()]);
        assert_eq!(*shares.borrow(), [0.5, 1.0]);
        assert_eq!(
            read_installed(&tools)["yt-dlp"].sha256,
            pins()["yt-dlp"].sha256
        );
        assert!(!missing_in(&tools).contains(&"yt-dlp".to_owned()));
        assert!(!root.join(STAGING).exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[ignore = "downloads about 200 MB from GitHub"]
    fn downloads_the_pinned_tools() {
        let root = scratch("tools-live");
        let tools = root.join("tools");
        let client = crate::update::client(Duration::from_secs(30 * 60)).unwrap();
        let all: Vec<String> = pins().into_keys().collect();
        install_in(
            &tools,
            &all,
            |_| (),
            |url, path, sha256, progress| {
                crate::update::fetch(&client, url, path, sha256, progress)
            },
        )
        .unwrap();
        assert!(missing_in(&tools).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_download_records_nothing() {
        let root = scratch("tools-failed");
        let tools = root.join("tools");
        let result = install_in(
            &tools,
            &["yt-dlp".into()],
            |_| (),
            |_, _, _, _| bail!("SHA-256 mismatch"),
        );
        assert!(result.is_err());
        assert!(read_installed(&tools).is_empty());
        assert!(!tools.join("yt-dlp.exe").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn retry_skips_tools_already_installed() {
        let root = scratch("tools-retry");
        let tools = root.join("tools");
        let first = install_in(
            &tools,
            &["yt-dlp".into(), "deno".into()],
            |_| (),
            |url, path, _, _| {
                if url == pins()["yt-dlp"].url() {
                    fs::write(path, "yt-dlp")?;
                    Ok(())
                } else {
                    Err(anyhow::anyhow!("offline"))
                }
            },
        );
        assert!(first.is_err());
        assert!(tools.join("yt-dlp.exe").is_file());
        assert!(read_installed(&tools).contains_key("yt-dlp"));

        let mut retried_urls = vec![];
        let second = install_in(
            &tools,
            &["yt-dlp".into(), "deno".into()],
            |_| (),
            |url, _, _, _| {
                retried_urls.push(url.to_owned());
                Err(anyhow::anyhow!("still offline"))
            },
        );
        assert!(second.is_err());
        assert_eq!(retried_urls, [pins()["deno"].url()]);

        let already = install_in(
            &tools,
            &["yt-dlp".into()],
            |_| (),
            |_, _, _, _| panic!("should not re-download"),
        );
        assert!(already.is_ok());
        let _ = fs::remove_dir_all(&root);
    }
}
