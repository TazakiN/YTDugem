# Releasing YTDugem

YTDugem uses one branch, `main`. A **release** is a tagged commit on `main`. There are no
long-lived `stable` or `nightly` branches:

| Channel | Where it comes from | Who gets it |
|---|---|---|
| Stable | Tag `vX.Y.Z` → GitHub release | Everyone. The in-app update check offers it. |
| Pre-release (beta) | Tag `vX.Y.Z-beta1` → GitHub pre-release | Only people who download it by hand. The update check ignores it. |
| Development build | Every push to `main` → `YTDugem-windows-x86_64` artifact of the **Rust desktop** workflow | Testers. Artifacts expire; they are not releases. |

## One version, from one place

- `Cargo.toml` `version` is the app's version. The app reads it at build time
  (`env!("CARGO_PKG_VERSION")`) and shows it under **Settings → About**.
- The tag must be `v` + that version. The release workflow fails if they differ.
- Use [SemVer](https://semver.org): `0.2.0`, `0.2.1`, `1.0.0`; pre-releases add a dash suffix,
  `0.3.0-beta1`. The update check compares numbers part by part and treats `0.3.0-beta1` as older
  than `0.3.0` (`src/update.rs` `is_newer`).

## Cutting a release

1. Make sure `main` is green (the **Rust desktop** workflow) and run the Windows checks from
   `AGENTS.md` on the packaged ZIP if runtime, IPC, playback or packaging changed.
2. Bump the version on a branch and merge it:

   ```sh
   # edit Cargo.toml: version = "0.2.0"
   cargo check            # updates Cargo.lock
   git commit -am "chore: release 0.2.0"
   ```

3. Tag the merged commit on `main` and push the tag:

   ```sh
   git switch main && git pull
   git tag -a v0.2.0 -m "YTDugem 0.2.0"
   git push origin v0.2.0
   ```

4. `.github/workflows/release.yml` runs on the tag in three jobs:
   - **verify** checks that the tag is `v` + the `Cargo.toml` version and that it points at a
     commit on `main`;
   - **build** runs `.github/workflows/build.yml`, the same build CI uses: fmt, clippy, tests,
     the release build, the packaging checks, the packager, the playback smoke test (which
     downloads the tools as a first start does), and the installer test (install, start,
     uninstall). It has a read-only token;
   - **publish** is the only job that can write to the repository. It takes the build's files,
     writes the checksums and publishes a GitHub release with generated notes and these files:
   - `YTDugem-windows-x86_64-setup.exe`: the installer
   - `YTDugem-windows-x86_64.zip`: the portable package, the app alone (about 14 MB)
   - `YTDugem-windows-x86_64-full.zip`: the same with the tools, their licenses and
     `runtime-sources.json` (about 210 MB), for offline use. The updater never downloads it
   - a `.sha256` for each (`<hash>  <file>`, as `sha256sum` prints it)
   - `YTDugem-windows-x86_64-update.json`: the parts list the updater of 0.4.8 and earlier
     reads (see below)
5. Edit the release notes on GitHub if you want. The update dialog shows them.

If the workflow fails, fix the problem on `main`, delete the tag (`git push origin :v0.2.0`,
`git tag -d v0.2.0`), and tag again. Do not reuse a version that has already been published.

## Runtime tool updates

The installer and standard portable ZIP do not carry mpv, FFmpeg, yt-dlp or Deno (only the full ZIP bundles them for offline use). On Windows the app downloads them on first
start, from each project's own GitHub release, at the versions pinned in
`scripts/runtime-tools.json` (built into the app) and checked against their SHA-256
(`src/tools.rs`). It records the archive each came from in `runtime-sources.json` beside the
`tools` folder, and downloads a tool again when a release pins another version.
The **Runtime tools** workflow checks their latest upstream releases daily. When one is newer, it
rewrites the pin with the SHA-256 of the downloaded file and opens or updates a single
`runtime-tools/update` pull request, then runs the **Rust desktop** checks on it. If a scheduled run fails, it opens (or comments on) an issue titled "Runtime tools update is failing". The PR step needs the repository setting "Allow GitHub Actions to create and approve pull requests" (Settings → Actions → General). Merging that PR
ships nothing by itself: users get the new tools when they update to the next release. To bump by hand, run
`python scripts/update-runtime.py`.

## The installer

`packaging/windows/ytdugem.iss` (Inno Setup 6 or later) is built by
`scripts/build-installer.ps1`. That script extracts the portable ZIP and packages exactly those files,
so build the ZIP first. Like the ZIP, it holds no tools; the app downloads them on first start, and
the uninstaller removes them. Locally:

```powershell
cargo build --release --locked
python scripts/package-windows.py
powershell -NoProfile -File scripts/build-installer.ps1 -Test
```

- It installs per user into `%LOCALAPPDATA%\Programs\YTDugem`. There is no admin prompt and no
  folder choice. The folder stays writable, so the in-app updater works on installed copies too.
- **Never change `AppId`.** Upgrades, the uninstaller and `src/update.rs` (`INSTALL_KEY`, which
  updates the version shown in Apps & features after an in-app update) all depend on it.
- Running a newer setup over an installed copy upgrades it in place.
- The installer is unsigned, so Windows SmartScreen warns on first run until the app gains
  reputation or the files are code-signed.

## Rules the update check depends on

`src/update.rs` reads `https://api.github.com/repos/TazakiN/YTDugem/releases/latest`:

- GitHub's "latest" skips drafts and pre-releases. A release prompts users only once it is
  published as a normal release.
- The asset names above are matched exactly. Renaming them in `release.yml` or
  `scripts/package-windows.py` makes the dialog fall back to the release page.
- The ZIP (not the full one) must keep its single top folder `YTDugem/` with `YTDugem.exe`
  inside, and no `tools` folder. The updater refuses any other package, and leaves the installed `tools` folder alone.
- The updater of 0.4.8 and earlier refuses a package without `tools/mpv.exe` and
  `tools/yt-dlp.exe`, but reads `YTDugem-windows-x86_64-update.json` first. That list
  (`scripts/package-windows.py` `write_bridge`) names the portable ZIP as the app part and each
  tool as a part with the SHA-256 of its files. An install whose tools match takes them from its
  own folder, so it updates with the ZIP alone. The tool parts are never published: an install
  whose tools differ (an older pin) gets an error and updates from the release page instead. Keep
  publishing the list while such installs may remain; the publish job checks its app part
  against the ZIP.
- The `.sha256` is uploaded to the same release, so it guards against a damaged or truncated
  download, not against a compromised GitHub account. Signing releases (Authenticode or minisign)
  would be the next step if that matters.

## Testing the update path

To exercise a real update, run an older build against the published release:

1. Extract the ZIP of the previous release (or package a build with a lower `version`) into a
   folder you can write to, and start `YTDugem.exe`.
2. The **Update available** dialog appears. Choose **Update now**, wait for the download, then
   **Restart now**.
3. The app reopens with "YTDugem was updated to X" and **Settings → About** shows the new version.
   The `.update` folder is removed at that start.
