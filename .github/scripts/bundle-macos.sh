#!/usr/bin/env bash
# Called after compilation. Only the packaging step on a release ref has secrets.
set +x
set -euo pipefail

with_macos_identity() (
  source scripts/setup-macos-signing.sh
  local tmp keychain password fingerprint
  local -a previous
  tmp=$(mktemp -d "$RUNNER_TEMP/autobackup-sign.XXXXXXXX")
  keychain="$tmp/signing.keychain-db"
  cleanup() {
    if [[ -f "$keychain" ]]; then
      security delete-keychain "$keychain"
      security list-keychains -d user -s "${previous[@]}"
    fi
    rm -rf "$tmp"
  }
  trap cleanup EXIT

  printf '%s' "$MACOS_SIGNING_P12" | base64 --decode > "$tmp/signing.p12"
  printf '%s' "$MACOS_SIGNING_PASSWORD" > "$tmp/password"
  fingerprint=$(signing_fingerprint "$tmp")
  if [[ "$fingerprint" != "$MACOS_SIGNING_CERT_SHA256" ]]; then
    echo '::error::macOS signing certificate does not match MACOS_SIGNING_CERT_SHA256' >&2
    exit 1
  fi
  # codesign selects a keychain identity by SHA-1. The release pin is SHA-256.
  APPLE_SIGNING_IDENTITY=$(openssl pkcs12 -in "$tmp/signing.p12" -passin "file:$tmp/password" -clcerts -nokeys |
    openssl x509 -outform DER | shasum -a 1 | awk '{print toupper($1)}')
  export APPLE_SIGNING_IDENTITY
  unset APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD
  previous=()
  while IFS= read -r path; do
    [[ -z "$path" ]] || previous+=("$path")
  done < <(security list-keychains -d user | sed -E 's/^[[:space:]]*"//;s/"[[:space:]]*$//')
  [[ ${#previous[@]} -gt 0 ]] || { echo '::error::Could not read user keychain list' >&2; exit 1; }
  password=$(openssl rand -hex 32)
  security create-keychain -p "$password" "$keychain"
  security unlock-keychain -p "$password" "$keychain"
  security import "$tmp/signing.p12" -k "$keychain" -P "$MACOS_SIGNING_PASSWORD" -T /usr/bin/codesign
  unset MACOS_SIGNING_P12 MACOS_SIGNING_PASSWORD
  rm -f "$tmp/signing.p12" "$tmp/password"
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
  security list-keychains -d user -s "$keychain" "${previous[@]}"
  umask 022
  "$@"
)

verify_macos_signer() (
  local tmp digest
  tmp=$(mktemp -d "$RUNNER_TEMP/autobackup-verify.XXXXXXXX")
  trap 'rm -rf "$tmp"' EXIT
  codesign --display --extract-certificates="$tmp/cert" "$1"
  digest=$(shasum -a 256 "$tmp/cert0" | awk '{print $1}')
  [[ "$digest" == "$MACOS_SIGNING_CERT_SHA256" ]] || { echo '::error::Wrong macOS package certificate' >&2; exit 1; }
  # Verify both slices against the pinned identity after removing the keychain.
  local leaf
  leaf=$(shasum -a 1 "$tmp/cert0" | awk '{print $1}')
  codesign --verify --strict --all-architectures -R="identifier \"com.qiphon.autobackup\" and certificate leaf = H\"$leaf\"" "$1"
  codesign -d -r- "$1"
  echo "macOS signing certificate SHA-256 $digest"
)

bundle_macos() {
  local log attempt result
  log=$(mktemp "$RUNNER_TEMP/dmg-build.XXXXXX")
  for attempt in 1 2 3; do
    if npm run tauri bundle -- --target "$TAURI_BUILD_TARGET" --bundles "$TAURI_BUILD_BUNDLES" 2>&1 | tee "$log"; then
      rm -f "$log"
      return 0
    else
      result=$?
    fi
    if [[ "$attempt" == 3 ]] || ! grep -Fq 'hdiutil: create failed - Resource busy' "$log"; then
      return "$result"
    fi
    echo "::warning::DMG device busy, retrying after $((attempt * 10)) seconds"
    sleep "$((attempt * 10))"
  done
}

package_macos_release() {
  if [[ -n "${MACOS_SIGNING_CERT_SHA256:-}${MACOS_SIGNING_P12:-}${MACOS_SIGNING_PASSWORD:-}" ]]; then
    : "${MACOS_SIGNING_CERT_SHA256:?Missing macOS certificate pin}"
    : "${MACOS_SIGNING_P12:?Missing macOS signing certificate}"
    : "${MACOS_SIGNING_PASSWORD:?Missing macOS signing password}"
    export -n MACOS_SIGNING_P12 MACOS_SIGNING_PASSWORD
    with_macos_identity bundle_macos
    verify_macos_signer "src-tauri/target/$TAURI_BUILD_TARGET/release/bundle/macos/AutoBackup.app"
  else
    if [[ -z ${APPLE_SIGNING_IDENTITY+x} && -z ${APPLE_CERTIFICATE+x} ]]; then
      if [[ -z $(node -p 'require("./src-tauri/tauri.conf.json").bundle?.macOS?.signingIdentity ?? ""') ]]; then
        echo '::notice::Using ad-hoc macOS signing. For stable releases run bash scripts/setup-macos-signing.sh once.'
        export APPLE_SIGNING_IDENTITY=-
      fi
    fi
    bundle_macos
  fi
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  package_macos_release
fi
