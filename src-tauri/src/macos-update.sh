#!/bin/bash
# Invoked by install_update only after the downloaded ZIP passes SHA-256.
set -eu
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
umask 077
archive=$1
exe=$2
pid=$3
fail() { echo "$1" >&2; exit 1; }
case "$exe" in
  *.app/Contents/MacOS/*) app=${exe%/Contents/MacOS/*} ;;
  *) fail "请先将 AutoBackup 安装到应用程序目录。" ;;
esac
case "$app" in
  /Volumes/*|*/AppTranslocation/*) fail "请先将 AutoBackup 拖到应用程序目录并从那里启动。" ;;
esac
parent=${app%/*}
work=$(mktemp -d "$parent/.autobackup-update.XXXXXXXX") || fail "安装目录不可写，请检查权限或将应用移至个人应用程序目录。"
new="$work/unpacked/AutoBackup.app"
old="$work/previous.app"
cleanup() {
  if [ -d "$old" ]; then
    [ -e "$app" ] || mv "$old" "$app" || true
    return 0
  fi
  rm -rf "$work"
}
trap cleanup EXIT
mkdir "$work/unpacked"
ditto -x -k "$archive" "$work/unpacked" || fail "解压新版失败，请检查磁盘空间。"
[ -d "$new" ] && [ ! -L "$new" ] || fail "更新包缺少 AutoBackup.app。"
identifier() { /usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$1/Contents/Info.plist"; }
for bundle in "$app" "$new"; do
  [ "$(identifier "$bundle")" = com.qiphon.autobackup ] || fail "应用标识不匹配，已取消升级。"
done
binary=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$new/Contents/Info.plist")
[ "$binary" = "${exe##*/}" ] && [ -x "$new/Contents/MacOS/$binary" ] || fail "新版应用程序不完整。"
codesign --verify --deep --strict --all-architectures "$new" || fail "新版应用签名校验失败。"

leaf_certificate() {
  codesign --display --extract-certificates="$2" "$1" 2>/dev/null && [ -s "${2}0" ] ||
    fail "无法读取应用签名证书，已取消升级。"
}

# Only an explicitly unsigned or ad-hoc installation may adopt a new signer.
if ! current=$(LC_ALL=C codesign -dv --verbose=4 "$app" 2>&1); then
  [ "$current" = "$app: code object is not signed at all" ] || fail "无法读取当前应用签名，已取消升级。"
elif ! grep -Fxq 'Signature=adhoc' <<< "$current"; then
  team=$(sed -n 's/^TeamIdentifier=//p' <<< "$current")
  if [ -n "$team" ] && [ "$team" != 'not set' ]; then
    # Developer ID certificates may be renewed by the same team.
    candidate=$(codesign -dv --verbose=4 "$new" 2>&1) || fail "无法读取新版应用签名。"
    [ "$(sed -n 's/^TeamIdentifier=//p' <<< "$candidate")" = "$team" ] || fail "新版签名团队不匹配。"
  else
    # A self-signed identity has no Apple Team ID. Pin the leaf certificate.
    leaf_certificate "$app" "$work/current-cert"
    leaf_certificate "$new" "$work/new-cert"
    cmp -s "$work/current-cert0" "$work/new-cert0" || fail "新版签名证书与当前应用不一致，已取消升级。"
  fi

  # Test the installed app's designated requirement against every new slice.
  requirements=$(codesign -d -r- "$app" 2>&1) || fail "无法读取当前应用的签名要求。"
  dr=$(sed -En 's/^(# )?designated => (.+)$/\2/p' <<< "$requirements")
  [[ -n "$dr" && "$dr" != *$'\n'* ]] || fail "无法确定当前应用的签名要求。"
  codesign --verify --strict --all-architectures -R="$dr" "$new" || fail "新版不符合当前应用的签名要求，已取消升级。"
fi
mv "$app" "$old" || fail "无法替换当前应用，请检查应用程序目录权限。"
mv "$new" "$app" || fail "安装失败，正在恢复旧版。"
# Return to Tauri before waiting for its graceful exit. Launch by path, not bundle ID.
(
  trap '' HUP
  # Slow shutdown must not silently cancel the relaunch.
  while kill -0 "$pid" 2>/dev/null; do
    sleep 0.2
  done
  if open -n "$app"; then
    rm -rf "$work"
  else
    mv "$app" "$new" && mv "$old" "$app" && open -n "$app" && rm -rf "$work"
  fi
) </dev/null >/dev/null 2>&1 &
trap - EXIT
