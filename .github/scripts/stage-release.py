"""Verify each required CI package before staging files for GitHub Releases."""

import shutil
import sys
from pathlib import Path

PACKAGES = {
    "android-arm64-preview": (".apk",),
    "android-arm64-debug": (".apk",),
    "android-arm64-debug-aab": (".aab",),
    "ios-arm64-simulator": (".zip",),
    "ios-arm64-unsigned-ipa": (".ipa",),
    "macos-universal": (".dmg",),
    "windows-x64": (".msi", ".exe"),
    "linux-x64": (".deb", ".rpm", ".AppImage"),
}


def stage(downloads: Path, output: Path) -> None:
    packages = []
    for platform, extensions in PACKAGES.items():
        source_dir = downloads / f"autobackup-{platform}"
        for extension in extensions:
            matches = [p for p in source_dir.rglob(f"*{extension}") if p.is_file()]
            if len(matches) != 1 or matches[0].stat().st_size == 0:
                raise SystemExit(f"Expected one nonempty {extension} in {source_dir}, found {matches}")
            packages.append((matches[0], f"autobackup-{platform}{extension}"))

    output.mkdir()
    for source, name in packages:
        shutil.copyfile(source, output / name)


if __name__ == "__main__":
    stage(Path(sys.argv[1]), Path(sys.argv[2]))
