#!/bin/bash
# Exercise the real installer with fake macOS tools and disposable bundles.
set -eu
script="$PWD/src-tauri/src/macos-update.sh"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export root
cd "$root"
mkdir -p "Apps With Spaces" bin
app="$root/Apps With Spaces/AutoBackup.app"
exe="$app/Contents/MacOS/autobackup"
mkdir -p "${exe%/*}"
echo old > "$exe"
cat > bin/mock <<'MOCK'
#!/bin/bash
set -eu
case "${0##*/}" in
  hdiutil)
    if [ "$1" = attach ]; then
      dest="$7/AutoBackup.app/Contents/MacOS"
      mkdir -p "$dest"
      echo new > "$dest/autobackup"
      chmod +x "$dest/autobackup"
    fi ;;
  ditto) cp -R "$1" "$2" ;;
  PlistBuddy)
    if [[ "$2" = *Executable ]]; then echo autobackup
    elif [[ "$3" = *update.* ]]; then echo "${IDENTITY:-com.qiphon.autobackup}"
    else echo com.qiphon.autobackup; fi ;;
  codesign) if [[ "$1" = --verify ]]; then exit "${BAD_SIGNATURE:-0}"; fi ;;
  open)
    if [[ "${REJECT_NEW:-0}" = 1 ]] && grep -q new "$1/Contents/MacOS/autobackup"; then exit 1; fi
    cat "$1/Contents/MacOS/autobackup" > "$root/launched" ;;
esac
MOCK
chmod +x bin/mock
for tool in hdiutil ditto PlistBuddy codesign open; do ln -s mock "bin/$tool"; done
sed -e 's|^export PATH=|export PATH="$root/bin":|' -e 's|/usr/libexec/PlistBuddy|PlistBuddy|g' "$script" > install
for bad in IDENTITY=other BAD_SIGNATURE=1; do
  if env "$bad" bash install fake.dmg "$exe" 99999999; then exit 1; fi
  grep -q old "$exe"
  test ! -f launched
done
for expected in old new; do
  rm -f launched
  if [ "$expected" = old ]; then export REJECT_NEW=1; else unset REJECT_NEW; fi
  bash install fake.dmg "$exe" 99999999
  for ((i=0; i<100; i++)); do
    if [ -s launched ]; then break; fi
    sleep 0.05
  done
  grep -q "$expected" launched
  grep -q "$expected" "$exe"
done
