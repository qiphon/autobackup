"""Verify each required CI package before staging files for GitHub Releases."""

import os
import re
import hashlib
import json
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


FINE_MARKER = re.compile(rb"\x55[\xa8-\xaf]")


def blocks(data: bytes, fine=False):
    """Content-defined boundaries shared with Android's ApkBlocks."""
    result = []
    start = 0
    while start < len(data):
        limit = min(len(data), start + (65536 if fine else 524288))
        match = FINE_MARKER.search(data, start + 4096, limit) if fine else None
        marker = (match.start() if match else -1) if fine else data.find(b"\x55\xaa", start + 65536, limit)
        end = limit if marker < 0 else marker + 2
        result.append([end - start, hashlib.sha256(data[start:end]).hexdigest()])
        start = end
    return result


def manifest(output: Path, tag: str, run_id: str) -> None:
    assets = []
    for path in sorted(output.iterdir()):
        if path.name == "updates.json":
            continue
        with path.open("rb") as source:
            digest = hashlib.file_digest(source, "sha256").hexdigest()
        assets.append(dict(name=path.name, size=path.stat().st_size,
                           state="uploaded", digest="sha256:" + digest))
    for apk in output.glob("*.apk"):
        if apk.stat().st_size >= 65536:
            data = apk.read_bytes()
            index = dict(version=1, size=len(data), blocks=blocks(data))
            if len(data) <= 128 * 1024 * 1024:
                index["fine"] = blocks(data, fine=True)
            encoded = json.dumps(index, separators=(",", ":"))
            if len(encoded) >= 2 * 1024 * 1024:
                index.pop("fine", None)
                encoded = json.dumps(index, separators=(",", ":"))
            apk.with_suffix(".apk.blocks").write_text(encoded)
    release = dict(tag_name=tag, draft=False, assets=assets,
                   body=f"Build: https://github.com/qiphon/autobackup/actions/runs/{run_id}")
    if os.environ.get("CERTIFICATE"):
        release["body"] += " Android-SHA256=" + os.environ["CERTIFICATE"]
    (output / "updates.json").write_text(json.dumps(release))


if __name__ == "__main__":
    if sys.argv[1] == "--manifest":
        manifest(Path(sys.argv[2]), sys.argv[3], sys.argv[4])
    else:
        stage(Path(sys.argv[1]), Path(sys.argv[2]))
