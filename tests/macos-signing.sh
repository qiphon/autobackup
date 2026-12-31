#!/bin/bash
# Exercise real macOS codesign even on PRs with no release credentials.
set -euo pipefail
source scripts/setup-macos-signing.sh
source .github/scripts/bundle-macos.sh
work=$(mktemp -d "$RUNNER_TEMP/autobackup-smoke.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
create_signing_identity "$work"
MACOS_SIGNING_P12=$(base64 < "$work/signing.p12")
MACOS_SIGNING_PASSWORD=$(cat "$work/password")
MACOS_SIGNING_CERT_SHA256=$(signing_fingerprint "$work")

sign_versions() {
  for version in 1 2; do
    local app="$work/$version/AutoBackup.app"
    mkdir -p "$app/Contents/MacOS"
    cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>autobackup</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleIdentifier</key><string>com.qiphon.autobackup</string>
<key>CFBundleVersion</key><string>$version</string>
</dict></plist>
PLIST
    echo "int main(void) { return $version; }" > "$work/main.c"
    clang -arch arm64 -arch x86_64 "$work/main.c" -o "$app/Contents/MacOS/autobackup"
    codesign --force -s "$APPLE_SIGNING_IDENTITY" --options runtime "$app"
  done
}
with_macos_identity sign_versions
for version in 1 2; do verify_macos_signer "$work/$version/AutoBackup.app"; done

# The updater must accept a changed binary with the same designated requirement.
ditto -c -k --keepParent "$work/2/AutoBackup.app" "$work/upgrade.zip"
open() { return 0; }
( source src-tauri/src/macos-update.sh "$work/upgrade.zip" "$work/1/AutoBackup.app/Contents/MacOS/autobackup" 99999999 )
cmp "$work/1/AutoBackup.app/Contents/MacOS/autobackup" "$work/2/AutoBackup.app/Contents/MacOS/autobackup"
