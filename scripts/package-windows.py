#!/usr/bin/env python3
"""Build the portable Windows ZIPs: the app alone, and the full one with its tools.

The app downloads its tools (mpv, FFmpeg, yt-dlp, Deno) from their own releases on
first start (src/tools.rs). This script fetches the same pinned, checksum-verified
tools into dist/tools, for the full ZIP (offline use), a build run from target/ and
the smoke tests.
Build YTDugem.exe, then run this script. Set SEVENZIP to override the archive
extractor. No machine-wide installation.
"""
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT / "target/windows-runtime"
DIST = ROOT / "dist"
TOOLS = DIST / "tools"
EXECUTABLES = ("mpv.exe", "yt-dlp.exe", "ffmpeg.exe", "ffprobe.exe", "deno.exe")
TOOLS_TABLE = Path(__file__).with_name("runtime-tools.json")
PACKAGE = "YTDugem-windows-x86_64"
FULL = f"{PACKAGE}-full.zip"


def load_tools(path=TOOLS_TABLE):
    return json.loads(path.read_text(encoding="utf-8"))


def asset_url(entry):
    return f"https://github.com/{entry['repo']}/releases/download/{entry['tag']}/{entry['asset']}"


def source_lines(tools):
    mpv = tools["mpv"]
    mpv_commit = re.search(r"-git-([0-9a-f]+)\.", mpv["asset"]).group(1)
    ffmpeg = tools["ffmpeg"]["tag"]
    return (
        f"mpv/FFmpeg build recipes and upstream source: https://github.com/{mpv['repo']}/tree/{mpv['tag']}\n"
        f"mpv source: https://github.com/mpv-player/mpv/tree/{mpv_commit}\n"
        f"FFmpeg source: https://github.com/FFmpeg/FFmpeg/tree/n{ffmpeg}\n"
        f"FFmpeg Windows build: https://github.com/{tools['ffmpeg']['repo']}/releases/tag/{ffmpeg}\n"
        f"yt-dlp source/license: https://github.com/{tools['yt-dlp']['repo']}/tree/{tools['yt-dlp']['tag']}\n"
        f"Deno source/license: https://github.com/{tools['deno']['repo']}/tree/{tools['deno']['tag']}\n"
    )


def cache_path(url, digest):
    name = url.rsplit("/", 1)[1]
    return CACHE / f"{digest[:12]}-{name}"


def fetch(url, digest):
    path = cache_path(url, digest)
    if not path.exists():
        partial = path.with_suffix(path.suffix + ".part")
        print("Downloading", path.name, flush=True)
        with urllib.request.urlopen(url, timeout=120) as response, partial.open("wb") as output:
            shutil.copyfileobj(response, output)
        partial.replace(path)
    actual = hashlib.sha256(path.read_bytes()).hexdigest()
    if actual != digest:
        raise RuntimeError(f"Checksum mismatch for {path}: {actual}")
    return path


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def write_zip(output, entries):
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as bundle:
        for file, arcname in entries:
            bundle.write(file, arcname)


def full_extras(dist):
    """What the full ZIP adds to the app: the tools, their record (so the app does not
    download them again, src/tools.rs) and their licenses."""
    extras = [(dist / "runtime-sources.json", "YTDugem/runtime-sources.json")]
    for item in ("tools", "third-party"):
        for file in sorted((dist / item).rglob("*")):
            if file.is_file():
                extras.append((file, (Path("YTDugem") / file.relative_to(dist)).as_posix()))
    return extras


def write_bridge(package_zip, entries, tool_files, out_dir):
    """Write the parts list the in-app updater of 0.4.8 and earlier reads, whose package
    carried the tools: the app is the portable ZIP, and each tool is a part it already has
    installed, at the same pinned version, so it links its own copy. The tool parts are never
    published; an install whose tools differ updates from the release page instead."""
    listed = [{
        "asset": package_zip.name,
        "sha256": sha256_file(package_zip),
        "size": package_zip.stat().st_size,
        "files": {Path(arcname).relative_to("YTDugem").as_posix(): sha256_file(file) for file, arcname in entries},
    }]
    for name in sorted(tool_files):
        listed.append({
            "asset": f"{PACKAGE}-part-{name}.zip",
            "sha256": "",
            "size": 0,
            "files": {f"tools/{file.name}": sha256_file(file) for file in sorted(tool_files[name])},
        })
    (out_dir / f"{PACKAGE}-update.json").write_text(json.dumps({"parts": listed}, indent=1) + "\n")
    return listed


def windows_binary(root, is_windows):
    release = root / "target/release/ytdugem.exe"
    cross = root / "target/x86_64-pc-windows-gnu/release/ytdugem.exe"
    candidates = (release, cross) if is_windows else (cross, release)
    return next((path for path in candidates if path.is_file()), None)


def extract_7z(archive, destination):
    sevenzip = os.environ.get("SEVENZIP") or shutil.which("7zz") or shutil.which("7z")
    if sevenzip:
        subprocess.run([sevenzip, "x", "-y", "-bso0", f"-o{destination}", str(archive)], check=True)
        return
    tar = shutil.which("tar")
    if tar:
        subprocess.run([tar, "-xf", str(archive), "-C", str(destination)], check=True)
        return
    raise RuntimeError("Install 7zip, set SEVENZIP, or install tar with 7z support")


def main():
    binary = windows_binary(ROOT, os.name == "nt")
    if binary is None:
        raise RuntimeError("Build the Windows release executable first")
    CACHE.mkdir(parents=True, exist_ok=True)
    if TOOLS.exists():
        shutil.rmtree(TOOLS)
    TOOLS.mkdir(parents=True, exist_ok=True)
    third_party = DIST / "third-party"
    if third_party.exists():
        shutil.rmtree(third_party)
    tools = load_tools()
    manifest = {}
    # The files in tools each tool provides.
    tool_files = {}
    for name, entry in tools.items():
        url, digest = asset_url(entry), entry["sha256"]
        archive = fetch(url, digest)
        manifest[name] = {"url": url, "sha256": digest}
        if archive.suffix == ".exe":
            target_name = entry["asset"]
            shutil.copy2(archive, TOOLS / target_name)
            tool_files.setdefault(name, []).append(TOOLS / target_name)
            continue
        extracted = CACHE / f"{archive.stem}-extracted"
        if extracted.exists():
            shutil.rmtree(extracted)
        extracted.mkdir()
        if archive.suffix == ".zip":
            with zipfile.ZipFile(archive) as source:
                source.extractall(extracted)
        else:
            extract_7z(archive, extracted)
        for path in extracted.rglob("*"):
            if not path.is_file():
                continue
            if path.name.lower() in EXECUTABLES or path.suffix.lower() == ".dll":
                shutil.copy2(path, TOOLS / path.name)
                tool_files.setdefault(name, []).append(TOOLS / path.name)
            elif path.suffix.lower() in (".txt", ".md") or "license" in path.name.lower() or "copyright" in path.name.lower():
                dest = DIST / "third-party" / name / path.relative_to(extracted)
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(path, dest)
    for name in EXECUTABLES:
        if not (TOOLS / name).is_file():
            raise RuntimeError(f"Package is missing tools/{name}")
    (DIST / "runtime-sources.json").write_text(json.dumps(manifest, indent=2) + "\n")
    temporary = DIST / "YTDugem.exe.new"
    shutil.copy2(binary, temporary)
    temporary.replace(DIST / "YTDugem.exe")
    shutil.copy2(ROOT / "LICENSE", DIST / "LICENSE")
    shutil.copy2(ROOT / "NOTICE", DIST / "NOTICE")
    (DIST / "START-HERE.txt").write_text(
        "Extract the ZIP, then double-click YTDugem.exe. No PATH changes or admin installation needed.\n"
        "YTDugem plays and saves music with mpv, FFmpeg, yt-dlp and Deno, kept in the tools folder\n"
        "beside it. The full ZIP already holds them (their licenses are in third-party/). Otherwise\n"
        "YTDugem downloads them on first start from each project's GitHub release, so it needs\n"
        "internet access once. Keep the tools folder beside YTDugem.exe.\n"
        "Pinned versions and checksums: source/scripts/runtime-tools.json. YTDugem source: source/.\n"
        + source_lines(tools)
    )
    entries = [(DIST / item, f"YTDugem/{item}") for item in ("YTDugem.exe", "LICENSE", "NOTICE", "START-HERE.txt")]
    for item in ("Cargo.toml", "Cargo.lock", "build.rs", "README.md", "AGENTS.md", "LICENSE", "docs", "src", "assets", "scripts", "packaging", "xtask", ".cargo", "NOTICE", "CONTRIBUTING.md"):
        path = ROOT / item
        for file in ([path] if path.is_file() else path.rglob("*")):
            if file.is_file() and not {"__pycache__", "target"} & set(file.relative_to(ROOT).parts):
                entries.append((file, (Path("YTDugem/source") / file.relative_to(ROOT)).as_posix()))
    output = DIST / f"{PACKAGE}.zip"
    write_zip(output, entries)
    for stale in DIST.glob(f"{PACKAGE}-part-*.zip"):
        stale.unlink()
    write_bridge(output, entries, tool_files, DIST)
    full = DIST / FULL
    write_zip(full, entries + full_extras(DIST))
    for package in (output, full):
        print(f"Portable package: {package} ({package.stat().st_size / 1e6:.1f} MB)", flush=True)


if __name__ == "__main__":
    main()
