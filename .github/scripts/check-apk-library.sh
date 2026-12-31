#!/usr/bin/env bash
set -euo pipefail
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
for abi in arm64-v8a armeabi-v7a; do
  unzip -p "$1" "lib/$abi/libautobackup_lib.so" > "$dir/app.so"
  readelf -SW "$dir/app.so" > "$dir/sections"
  if grep -Eq '[[:space:]]\.(z?debug_[^[:space:]]*|symtab|strtab)[[:space:]]' "$dir/sections"; then
    echo "::error::Android APK still contains Rust debug data or static symbols"
    exit 1
  fi
  grep -Eq '[[:space:]]\.dynsym[[:space:]]' "$dir/sections"
  echo "$abi APK bytes: $(stat -c %s "$1"), native library bytes: $(stat -c %s "$dir/app.so")"
done
