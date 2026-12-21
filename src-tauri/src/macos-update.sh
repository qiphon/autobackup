#!/bin/bash
# Invoked by install_update only after the downloaded DMG passes SHA-256.
set -eu
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
umask 077
image=$1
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
mount="$work/image"
new="$work/AutoBackup.app"
old="$work/previous.app"
mounted=0
cleanup() {
  if [ "$mounted" = 1 ]; then
    hdiutil detach "$mount" -quiet || return 0
  fi
  if [ -d "$old" ]; then
    [ -e "$app" ] || mv "$old" "$app" || true
    return 0
  fi
  rm -rf "$work"
}
trap cleanup EXIT
mkdir "$mount"
hdiutil attach -readonly -nobrowse -noautoopen -quiet -mountpoint "$mount" "$image" || fail "无法静默挂载更新包。"
mounted=1
source_app="$mount/AutoBackup.app"
[ -d "$source_app" ] && [ ! -L "$source_app" ] || fail "更新包缺少 AutoBackup.app。"
ditto "$source_app" "$new" || fail "复制新版失败，请检查磁盘空间。"
hdiutil detach "$mount" -quiet || fail "无法卸载更新镜像。"
mounted=0
rmdir "$mount" 2>/dev/null || true
identifier() { /usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$1/Contents/Info.plist"; }
for bundle in "$app" "$new"; do
  [ "$(identifier "$bundle")" = com.qiphon.autobackup ] || fail "应用标识不匹配，已取消升级。"
done
binary=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$new/Contents/Info.plist")
[ "$binary" = "${exe##*/}" ] && [ -x "$new/Contents/MacOS/$binary" ] || fail "新版应用程序不完整。"
team() { codesign -dv --verbose=4 "$1" 2>&1 | sed -n 's/^TeamIdentifier=//p'; }
current=$(team "$app")
if [ -n "$current" ] && [ "$current" != 'not set' ]; then
  [ "$(team "$new")" = "$current" ] || fail "新版签名团队不匹配。"
fi
if codesign -d "$new" 2>/dev/null || codesign -d "$app" 2>/dev/null; then
  codesign --verify --deep --strict "$new" || fail "新版应用签名校验失败。"
fi
mv "$app" "$old" || fail "无法替换当前应用，请检查应用程序目录权限。"
mv "$new" "$app" || fail "安装失败，正在恢复旧版。"
# Return to Tauri before waiting for its graceful exit. Launch by path, not bundle ID.
(
  trap '' HUP
  for ((i=0; i<300; i++)); do
    if ! kill -0 "$pid" 2>/dev/null; then
      if open "$app"; then
        rm -rf "$work"
      else
        mv "$app" "$new" && mv "$old" "$app" && open "$app" && rm -rf "$work"
      fi
      exit
    fi
    sleep 0.1
  done
) </dev/null >/dev/null 2>&1 &
trap - EXIT
