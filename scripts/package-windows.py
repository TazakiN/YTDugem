#!/usr/bin/env python3
"""Build a portable Windows ZIP with pinned, checksum-verified audio tools.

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


def fetch(url, digest):
    path = CACHE / url.rsplit("/", 1)[1]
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


def part_of(arcname, owners):
    """The part a package file goes in: its tool's name for a file in tools, else "app"."""
    parts = Path(arcname).parts
    if parts[1] == "tools":
        return owners.get(parts[2].lower(), "app")
    return "app"


def write_zip(output, entries):
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as bundle:
        for file, arcname in entries:
            bundle.write(file, arcname)


def write_parts(entries, owners, out_dir):
    """Split the package into one ZIP per part, so the in-app updater downloads only the parts
    whose files changed, and write the list it reads (src/update.rs `Parts`)."""
    groups = {}
    for file, arcname in entries:
        groups.setdefault(part_of(arcname, owners), []).append((file, arcname))
    listed = []
    for name in sorted(groups):
        asset = f"{PACKAGE}-part-{name}.zip"
        write_zip(out_dir / asset, groups[name])
        listed.append({
            "asset": asset,
            "sha256": sha256_file(out_dir / asset),
            "size": (out_dir / asset).stat().st_size,
            "files": {Path(arcname).relative_to("YTDugem").as_posix(): sha256_file(file) for file, arcname in groups[name]},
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
    TOOLS.mkdir(parents=True, exist_ok=True)
    tools = load_tools()
    manifest = {}
    # Which tool each file in tools came from, by lower-case file name.
    owners = {}
    for name, entry in tools.items():
        url, digest = asset_url(entry), entry["sha256"]
        archive = fetch(url, digest)
        manifest[name] = {"url": url, "sha256": digest}
        if archive.suffix == ".exe":
            shutil.copy2(archive, TOOLS / archive.name)
            owners[archive.name.lower()] = name
            continue
        extracted = CACHE / (archive.stem + "-extracted")
        extracted.mkdir(exist_ok=True)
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
                owners[path.name.lower()] = name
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
        "Extract the ENTIRE ZIP, then double-click YTDugem.exe.\n"
        "Keep the tools folder beside YTDugem.exe. No PATH changes or admin installation needed.\n"
        "Audio and download tools are bundled; online playback still requires internet access.\n"
        "Runtime versions/checksums: runtime-sources.json. YTDugem source: source/.\n"
        + source_lines(tools)
    )
    entries = []
    for item in ("YTDugem.exe", "LICENSE", "NOTICE", "START-HERE.txt", "runtime-sources.json", "tools", "third-party"):
        path = DIST / item
        for file in ([path] if path.is_file() else path.rglob("*")):
            if file.is_file():
                if item == "tools" and file.suffix.lower() == ".exe" and file.name.lower() not in EXECUTABLES:
                    continue
                entries.append((file, (Path("YTDugem") / file.relative_to(DIST)).as_posix()))
    for item in ("Cargo.toml", "Cargo.lock", "build.rs", "README.md", "AGENTS.md", "LICENSE", "docs", "src", "assets", "scripts", "packaging", "xtask", ".cargo", "NOTICE", "CONTRIBUTING.md"):
        path = ROOT / item
        for file in ([path] if path.is_file() else path.rglob("*")):
            if file.is_file() and not {"__pycache__", "target"} & set(file.relative_to(ROOT).parts):
                entries.append((file, (Path("YTDugem/source") / file.relative_to(ROOT)).as_posix()))
    output = DIST / f"{PACKAGE}.zip"
    write_zip(output, entries)
    for stale in DIST.glob(f"{PACKAGE}-part-*.zip"):
        stale.unlink()
    for part in write_parts(entries, owners, DIST):
        print(f"Update part: {part['asset']} ({part['size'] / 1e6:.1f} MB)", flush=True)
    print("Portable package:", output, flush=True)
    print("Bundled tools:", ", ".join(EXECUTABLES), flush=True)


if __name__ == "__main__":
    main()
