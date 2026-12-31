"""Run the installer with stand-ins for macOS commands on Linux CI."""
import os
from pathlib import Path
import subprocess
import tempfile
import time
import unittest
import zipfile


CODESIGN = r"""
set -eu
bundle=${!#}
if [[ "$bundle" == */unpacked/AutoBackup.app ]]; then
    signer=$NEW_SIGNER
    which=new
else
    signer=$OLD_SIGNER
    which=old
fi
case "$1" in
    -dv)
        case "$signer" in
            unsigned) echo "$bundle: code object is not signed at all" >&2; exit 1 ;;
            unreadable) echo "$bundle: read failed" >&2; exit 1 ;;
            adhoc) echo "Signature=adhoc" >&2 ;;
            *) echo "Signature size=1234" >&2 ;;
        esac
        if [[ "$signer" == *:* ]]; then echo "TeamIdentifier=${signer%%:*}" >&2
        else echo "TeamIdentifier=not set" >&2; fi ;;
    --display)
        [[ "$2" == --extract-certificates=* ]] || exit 1
        [[ "$MODE" != "error-$which" ]] || exit 1
        if [[ "$signer" != adhoc && "$MODE" != "empty-$which" ]]; then
            echo "${signer#*:}" > "${2#*=}0"
        fi ;;
    -d)
        [[ "$2" == -r- && "$which" == old ]] || exit 1
        if [[ "$MODE" != no-requirement ]]; then
            echo 'designated => identifier "com.qiphon.autobackup" and anchor trusted'
        fi ;;
    --verify)
        [[ "$which" == new && "$MODE" != bad && "$signer" != unsigned ]] || exit 1
        if [[ "$2" == --deep ]]; then
            [[ "$3 $4" == "--strict --all-architectures" ]]
        else
            [[ "$2 $3" == "--strict --all-architectures" ]]
            [[ "$4" == '-R=identifier "com.qiphon.autobackup" and anchor trusted' ]]
            [[ "$MODE" != rejected-requirement ]]
        fi ;;
    *) exit 1 ;;
esac
"""


class MacUpdateTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.exe = self.root / "My App.app/Contents/MacOS/autobackup"
        self.exe.parent.mkdir(parents=True)
        self.exe.write_text("old")
        with zipfile.ZipFile(self.root / "update.zip", "w") as archive:
            entry = zipfile.ZipInfo("AutoBackup.app/Contents/MacOS/autobackup")
            entry.external_attr = 0o100755 << 16
            archive.writestr(entry, "new")
        self.log = self.root / "launch"
        for name, body in {
            "ditto": 'test "$1 $2" = "-x -k" && unzip -q "$3" -d "$4"',
            "PlistBuddy": 'case "$2" in *Identifier) echo com.qiphon.autobackup;; *) echo autobackup;; esac',
            "codesign": CODESIGN,
            "open": """test "$1" = -n || exit 1
version=$(cat "$2/Contents/MacOS/autobackup")
echo "$version" >> "$LOG"
test "$MODE" != rollback || test "$version" = old""",
        }.items():
            tool = self.root / name
            tool.write_text("#!/bin/bash\n" + body + "\n")
            tool.chmod(0o755)

    def install(self, mode, pid=99999999, *, old="adhoc", new="fixed"):
        path = Path(__file__).resolve().parents[1] / "src-tauri/src/macos-update.sh"
        script = path.read_text().replace("export PATH=", 'export PATH="$BIN":').replace(
            "/usr/libexec/PlistBuddy", "PlistBuddy")
        return subprocess.run(
            ["bash", "-c", script, "update", self.root / "update.zip", self.exe, str(pid)],
            env=dict(os.environ, BIN=str(self.root), LOG=str(self.log), MODE=mode,
                     OLD_SIGNER=old, NEW_SIGNER=new),
            capture_output=True, timeout=5)

    def wait_for_cleanup(self):
        deadline = time.monotonic() + 3
        while any(self.root.glob(".autobackup-update.*")) and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertFalse(any(self.root.glob(".autobackup-update.*")))

    def test_accepts_first_signature_same_leaf_or_renewed_team_certificate(self):
        for old, new in [("unsigned", "fixed"), ("adhoc", "fixed"), ("fixed", "fixed"),
                         ("TEAM:old-cert", "TEAM:renewed-cert")]:
            with self.subTest(old=old, new=new):
                self.log.unlink(missing_ok=True)
                self.exe.write_text("old")
                result = self.install("success", old=old, new=new)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.wait_for_cleanup()
                self.assertEqual(self.log.read_text().splitlines(), ["new"])
                self.assertEqual(self.exe.read_text(), "new")

    def test_rejects_identity_changes_and_unreadable_signatures_before_swap(self):
        for old, new, mode in [
            ("fixed", "other", "success"),
            ("fixed", "adhoc", "success"),
            ("fixed", "unsigned", "success"),
            ("unreadable", "fixed", "success"),
            ("TEAM:cert", "OTHER:cert", "success"),
            ("TEAM:cert", "adhoc", "success"),
            ("TEAM:cert", "TEAM:new", "rejected-requirement"),
            *(("fixed", "fixed", mode) for mode in (
                "error-old", "error-new", "empty-old", "empty-new",
                "no-requirement", "rejected-requirement")),
        ]:
            with self.subTest(old=old, new=new, mode=mode):
                result = self.install(mode, old=old, new=new)
                self.assertNotEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.exe.read_text(), "old")
                self.assertFalse(self.log.exists())
                self.assertFalse(any(self.root.glob(".autobackup-update.*")))

    def test_relaunch_waits_for_running_application(self):
        with subprocess.Popen(["sleep", "10"]) as running:
            try:
                result = self.install("success", running.pid)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.exe.read_text(), "new")
                self.assertFalse(self.log.exists())
            finally:
                running.terminate()
        self.wait_for_cleanup()
        self.assertEqual(self.log.read_text().splitlines(), ["new"])

    def test_restart_and_rollback(self):
        for mode, launches in [("rollback", ["new", "old"]), ("success", ["new"])]:
            with self.subTest(mode=mode):
                self.log.unlink(missing_ok=True)
                result = self.install(mode)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.wait_for_cleanup()
                self.assertEqual(self.log.read_text().splitlines(), launches)
                self.assertEqual(self.exe.read_text(), launches[-1])

    def test_invalid_signature_preserves_app(self):
        self.assertNotEqual(self.install("bad").returncode, 0)
        self.assertEqual(self.exe.read_text(), "old")
        self.assertFalse(self.log.exists())
