#!/usr/bin/env bash
set -euo pipefail
umask 077
repo=qiphon/autobackup
branch=chore/android-bootstrap
secret=ANDROID_DEBUG_KEYSTORE_BASE64
command -v keytool >/dev/null || { echo "需要安装 JDK。"; exit 1; }
gh auth status --hostname github.com >/dev/null || gh auth login --hostname github.com --web
existing=$(gh secret list --repo "$repo" --json name --jq '.[].name')
if grep -Fxq "$secret" <<< "$existing"; then
  echo "已存在签名密钥，未覆盖。"
else
  dir="$HOME/.autobackup-signing"
  mkdir -p "$dir"
  key="$dir/android.keystore"
  if [[ ! -e "$key" ]]; then
    keytool -genkeypair -keystore "$key" -storetype JKS -storepass android -keypass android \
      -alias androiddebugkey -keyalg RSA -keysize 3072 -validity 10000 \
      -dname 'CN=AutoBackup Android Preview' -noprompt
  fi
  keytool -exportcert -keystore "$key" -storepass android -alias androiddebugkey >/dev/null
  base64 < "$key" | tr -d '\r\n' | gh secret set "$secret" --repo "$repo"
  echo "请将 $key 备份到安全位置，切勿分享或提交。"
fi
# The working branch can contain CI before the default branch has a workflow.
head=$(gh api "repos/$repo/commits/$branch" --jq .sha)
tree=$(gh api "repos/$repo/git/commits/$head" --jq .tree.sha)
commit=$(gh api --method POST "repos/$repo/git/commits" -f tree="$tree" -f "parents[]=$head" \
  -f message="ci: rebuild with persistent Android signing" --jq .sha)
gh api --method PATCH "repos/$repo/git/refs/heads/$branch" -f sha="$commit" -F force=false --silent
echo "已触发构建 https://github.com/$repo/actions"
