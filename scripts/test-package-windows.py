import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile


SCRIPT = Path(__file__).with_name("package-windows.py")
SPEC = importlib.util.spec_from_file_location("package_windows", SCRIPT)
package = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(package)


class PackageWindowsTests(unittest.TestCase):
    def test_native_windows_binary_beats_stale_cross_build(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            native = root / "target/release/ytdugem.exe"
            cross = root / "target/x86_64-pc-windows-gnu/release/ytdugem.exe"
            native.parent.mkdir(parents=True)
            cross.parent.mkdir(parents=True)
            native.touch()
            cross.touch()
            self.assertEqual(package.windows_binary(root, True), native)
            self.assertEqual(package.windows_binary(root, False), cross)

    def test_tar_fallback_uses_libarchive_syntax(self):
        with tempfile.TemporaryDirectory() as directory:
            archive = Path(directory) / "fixture.7z"
            destination = Path(directory) / "out"
            destination.mkdir()
            with patch.dict("os.environ", {}, clear=True), patch.object(package.shutil, "which", side_effect=lambda name: "tar.exe" if name == "tar" else None), patch.object(package.subprocess, "run") as run:
                package.extract_7z(archive, destination)
            run.assert_called_once_with(["tar.exe", "-xf", str(archive), "-C", str(destination)], check=True)

    def test_start_here_sources_follow_the_pins(self):
        tools = {
            "mpv": {"repo": "shinchiro/mpv-winbuild-cmake", "tag": "20261021", "asset": "mpv-x86_64-20261021-git-e471496c56.7z"},
            "ffmpeg": {"repo": "GyanD/codexffmpeg", "tag": "9.0.2", "asset": "ffmpeg-9.0.2-essentials_build.7z"},
            "yt-dlp": {"repo": "yt-dlp/yt-dlp", "tag": "2026.10.26", "asset": "yt-dlp.exe"},
            "deno": {"repo": "denoland/deno", "tag": "v2.9.8", "asset": "deno-x86_64-pc-windows-msvc.zip"},
        }
        self.assertEqual(
            package.source_lines(tools),
            "mpv/FFmpeg build recipes and upstream source: https://github.com/shinchiro/mpv-winbuild-cmake/tree/20261021\n"
            "mpv source: https://github.com/mpv-player/mpv/tree/e471496c56\n"
            "FFmpeg source: https://github.com/FFmpeg/FFmpeg/tree/n9.0.2\n"
            "FFmpeg Windows build: https://github.com/GyanD/codexffmpeg/releases/tag/9.0.2\n"
            "yt-dlp source/license: https://github.com/yt-dlp/yt-dlp/tree/2026.10.26\n"
            "Deno source/license: https://github.com/denoland/deno/tree/v2.9.8\n",
        )
        self.assertEqual(
            package.asset_url(tools["mpv"]),
            "https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261021/mpv-x86_64-20261021-git-e471496c56.7z",
        )

    def test_bridge_lists_the_app_zip_and_the_installed_tools(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            entries = []
            for name in ["YTDugem.exe", "source/src/main.rs"]:
                file = root / "in" / name
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text(name)
                entries.append((file, f"YTDugem/{name}"))
            tools = root / "tools"
            tools.mkdir()
            for name in ["mpv.exe", "d3dcompiler_43.dll", "yt-dlp.exe"]:
                (tools / name).write_text(name)
            tool_files = {"mpv": [tools / "mpv.exe", tools / "d3dcompiler_43.dll"], "yt-dlp": [tools / "yt-dlp.exe"]}
            out = root / "out"
            out.mkdir()
            package_zip = out / "YTDugem-windows-x86_64.zip"
            package.write_zip(package_zip, entries)
            package.write_bridge(package_zip, entries, tool_files, out)
            listed = json.loads((out / "YTDugem-windows-x86_64-update.json").read_text())["parts"]
            self.assertEqual([part["asset"] for part in listed], [
                "YTDugem-windows-x86_64.zip",
                "YTDugem-windows-x86_64-part-mpv.zip",
                "YTDugem-windows-x86_64-part-yt-dlp.zip",
            ])
            app = listed[0]
            self.assertEqual(app["size"], package_zip.stat().st_size)
            self.assertEqual(app["sha256"], hashlib.sha256(package_zip.read_bytes()).hexdigest())
            with zipfile.ZipFile(package_zip) as bundle:
                self.assertEqual(sorted(bundle.namelist()), sorted(f"YTDugem/{f}" for f in app["files"]))
            # The old updater links these from its own tools folder; they are never published.
            self.assertEqual(listed[1]["files"], {
                "tools/d3dcompiler_43.dll": hashlib.sha256(b"d3dcompiler_43.dll").hexdigest(),
                "tools/mpv.exe": hashlib.sha256(b"mpv.exe").hexdigest(),
            })
            self.assertFalse((out / "YTDugem-windows-x86_64-part-mpv.zip").exists())

    def test_full_zip_adds_the_tools_their_record_and_licenses(self):
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            for name in ["runtime-sources.json", "tools/mpv.exe", "tools/d3dcompiler_43.dll", "third-party/mpv/LICENSE.txt"]:
                (dist / name).parent.mkdir(parents=True, exist_ok=True)
                (dist / name).write_text(name)
            self.assertEqual(sorted(arcname for _, arcname in package.full_extras(dist)), [
                "YTDugem/runtime-sources.json",
                "YTDugem/third-party/mpv/LICENSE.txt",
                "YTDugem/tools/d3dcompiler_43.dll",
                "YTDugem/tools/mpv.exe",
            ])

    def test_committed_table_is_valid(self):
        tools = package.load_tools()
        self.assertEqual(list(tools), ["mpv", "ffmpeg", "yt-dlp", "deno"])
        for entry in tools.values():
            self.assertRegex(entry["sha256"], "^[0-9a-f]{64}$")
            self.assertRegex(entry["asset"], f"^{entry['asset_pattern']}$")
        package.source_lines(tools)

    def test_cache_path_includes_digest_so_unversioned_assets_do_not_collide(self):
        a = package.cache_path("https://github.com/yt-dlp/yt-dlp/releases/download/1/yt-dlp.exe", "a" * 64)
        b = package.cache_path("https://github.com/yt-dlp/yt-dlp/releases/download/2/yt-dlp.exe", "b" * 64)
        self.assertNotEqual(a, b)
        self.assertTrue(a.name.endswith("-yt-dlp.exe"))


if __name__ == "__main__":
    unittest.main()
