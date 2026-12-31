"""Exercise the release owner's setup offline with OpenSSL and a fake GitHub CLI."""
import base64
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SETUP = ROOT / "scripts/setup-macos-signing.sh"


class MacSigningTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.backup = self.home / ".autobackup-signing/macos"
        self.pin = self.home / "pin"
        self.password = self.home / "MACOS_SIGNING_PASSWORD"
        self.p12 = self.home / "MACOS_SIGNING_P12"
        self.build = self.home / "build"
        gh = self.home / "gh"
        gh.write_text("""#!/bin/bash
set -eu
case "$1 $2" in
  'secret list')
    [[ ! -e denied ]] || exit 1
    for file in MACOS_SIGNING_*; do if [[ -f "$file" ]]; then echo "$file"; fi; done ;;
  'variable list') if [[ -f pin ]]; then cat pin; fi ;;
  'variable set') [[ "$3" == MACOS_SIGNING_CERT_SHA256 && ! -e pin ]]; echo "${!#}" > pin ;;
  'secret set') [[ -s pin ]]; cat > "$3" ;;
  'api --paginate') printf '%s\\n' main release-1.0.9 release-1.0.10 release-1.0.11-rc ;;
  'workflow run') [[ -s MACOS_SIGNING_PASSWORD && -s MACOS_SIGNING_P12 ]]; echo "$*" > build ;;
  *) exit 2 ;;
esac
""")
        gh.chmod(0o700)

    def setup_signing(self, success=True):
        result = subprocess.run(
            ["bash", SETUP], cwd=self.home, env={"HOME": str(self.home), "PATH": f"{self.home}:{os.environ['PATH']}"},
            capture_output=True, timeout=20)
        self.assertEqual(result.returncode == 0, success, result.stderr)
        if not success:
            self.assertFalse(self.build.exists())
        for secret in (self.password, self.p12):
            if secret.exists():
                self.assertFalse(secret.read_bytes() in result.stdout + result.stderr)

    def test_create_and_reuse_code_signing_certificate(self):
        self.setup_signing()
        self.assertIn("ci.yml --repo qiphon/autobackup --ref release-1.0.10", self.build.read_text())
        self.assertEqual({p.name for p in self.backup.iterdir()}, {"signing.p12", "password"})
        for item in [self.backup, *self.backup.iterdir()]:
            self.assertEqual(item.stat().st_mode & 0o077, 0)
        original = (self.backup / "signing.p12").read_bytes()
        password = (self.backup / "password").read_bytes()
        self.assertTrue(base64.b64decode(self.p12.read_bytes(), validate=True) == original)
        self.assertTrue(self.password.read_bytes() == password)
        cert = subprocess.check_output(["openssl", "pkcs12", "-clcerts", "-nokeys", "-in", "signing.p12",
                                        "-passin", "file:password"], cwd=self.backup)
        der = subprocess.check_output(["openssl", "x509", "-outform", "DER"], input=cert)
        self.assertEqual(self.pin.read_text().strip(), hashlib.sha256(der).hexdigest())
        self.assertIn(b"Code Signing", subprocess.check_output(["openssl", "x509", "-text", "-noout"], input=cert))

        self.password.unlink()  # An interrupted upload can be repaired with the same identity.
        self.setup_signing()
        self.assertTrue(base64.b64decode(self.p12.read_bytes()) == original)
        self.assertTrue(self.password.read_bytes() == password)

    def test_no_generation_without_access_or_with_existing_credentials(self):
        for marker, value in [("denied", "403"), ("MACOS_SIGNING_P12", "existing"), ("pin", "a" * 64)]:
            with self.subTest(marker=marker):
                path = self.home / marker
                path.write_text(value)
                self.setup_signing(success=False)
                self.assertFalse(self.backup.exists())
                self.assertEqual(path.read_text(), value)
                path.unlink()

    def test_never_replace_another_identity_or_incomplete_backup(self):
        self.setup_signing()
        self.build.unlink()
        self.pin.write_text("b" * 64)
        self.p12.write_text("existing")
        self.setup_signing(success=False)
        self.assertEqual(self.p12.read_text(), "existing")
        (self.backup / "password").unlink()
        self.setup_signing(success=False)
        self.assertFalse((self.backup / "password").exists())

    def test_release_never_falls_back_with_partial_credentials_or_wrong_pin(self):
        self.setup_signing()
        npm = self.home / "npm"
        npm.write_text("#!/bin/sh\necho called > \"$RUNNER_TEMP/bundled\"\n")
        npm.chmod(0o700)
        env = dict(RUNNER_TEMP=str(self.home), PATH=f"{self.home}:{os.environ['PATH']}",
                   TAURI_BUILD_TARGET="universal-apple-darwin", TAURI_BUILD_BUNDLES="app,dmg")
        credentials = dict(MACOS_SIGNING_CERT_SHA256=self.pin.read_text().strip(),
                           MACOS_SIGNING_P12=self.p12.read_text(),
                           MACOS_SIGNING_PASSWORD=self.password.read_text())
        for missing in [*credentials, "wrong-pin"]:
            with self.subTest(missing=missing):
                values = credentials.copy()
                if missing == "wrong-pin":
                    values["MACOS_SIGNING_CERT_SHA256"] = "0" * 64
                else:
                    del values[missing]
                result = subprocess.run(["bash", ".github/scripts/bundle-macos.sh"], cwd=ROOT,
                                        env={**env, **values}, capture_output=True, timeout=10)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"does not match" if missing == "wrong-pin" else b"Missing macOS", result.stderr)
                self.assertFalse((self.home / "bundled").exists())
                self.assertFalse(any(self.home.glob("autobackup-sign.*")))
                self.assertFalse(self.password.read_bytes() in result.stdout + result.stderr)
                self.assertFalse(self.p12.read_bytes() in result.stdout + result.stderr)
