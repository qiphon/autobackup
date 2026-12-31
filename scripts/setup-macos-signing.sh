#!/usr/bin/env bash
# Run once on the release owner's computer. The CI smoke test also uses the
# certificate generator with an isolated directory, never the owner's backup.
set +x
set -euo pipefail
umask 077

create_signing_identity() (
  cd "$1"
  openssl rand -hex 32 | tr -d '\r\n' > password
  [[ $(wc -c < password) -eq 64 ]]
  trap 'rm -f private.pem certificate.pem openssl.cnf' EXIT
  cat > openssl.cnf <<'CONFIG'
[req]
prompt = no
distinguished_name = name
x509_extensions = signing
[name]
CN = AutoBackup Personal Code Signing
[signing]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
subjectKeyIdentifier = hash
CONFIG
  openssl req -new -x509 -newkey rsa:3072 -sha256 -days 7300 -config openssl.cnf \
    -keyout private.pem -passout file:password -out certificate.pem
  # PKCS#12 parameters understood by both macOS security import and OpenSSL 3.
  openssl pkcs12 -export -in certificate.pem -inkey private.pem -passin file:password \
    -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 \
    -out signing.p12 -passout stdin < password
)

signing_fingerprint() {
  openssl pkcs12 -in "$1/signing.p12" -passin "file:$1/password" -clcerts -nokeys |
    openssl x509 -outform DER | shasum -a 256 | awk '{print $1}'
}

setup_macos_signing() {
  local repo=qiphon/autobackup dir="$HOME/.autobackup-signing/macos"
  local secrets pin fingerprint branch
  export GH_HOST=github.com
  unset GH_DEBUG
  command -v gh >/dev/null || { echo '请先安装 GitHub CLI 并运行 gh auth login。' >&2; return 1; }
  secrets=$(gh secret list --repo "$repo" --app actions --json name --jq '.[].name')
  pin=$(gh variable list --repo "$repo" --json name,value --jq '.[] | select(.name == "MACOS_SIGNING_CERT_SHA256") | .value')
  if [[ -z "$pin" ]] && grep -Eq '^MACOS_SIGNING_(P12|PASSWORD)$' <<< "$secrets"; then
    echo '已有签名凭据，但缺少证书指纹。请核实并恢复原指纹，未改动仓库。' >&2
    return 1
  fi
  if [[ ! -e "$dir" && -z "$pin" ]]; then
    mkdir -p "${dir%/*}"
    mkdir "$dir"
    create_signing_identity "$dir"
  fi
  if [[ ! -s "$dir/signing.p12" || ! -s "$dir/password" ]]; then
    echo "请将原始 signing.p12 和 password 一起恢复到 $dir，未生成替代证书。" >&2
    return 1
  fi
  fingerprint=$(signing_fingerprint "$dir")
  if [[ -n "$pin" && "$pin" != "$fingerprint" ]]; then
    echo '本地证书与仓库指纹不同，已停止以保留原有签名。' >&2
    return 1
  fi
  echo "请安全备份整个 $dir 目录，切勿分享或提交。证书 SHA-256 为 $fingerprint"
  # Reserve the identity first. An interrupted upload must never produce an
  # ad-hoc release. Re-running with the same backup repairs partial uploads.
  if [[ -z "$pin" ]]; then
    gh variable set MACOS_SIGNING_CERT_SHA256 --repo "$repo" --body "$fingerprint"
  fi
  base64 < "$dir/signing.p12" | tr -d '\r\n' | gh secret set MACOS_SIGNING_P12 --repo "$repo"
  gh secret set MACOS_SIGNING_PASSWORD --repo "$repo" < "$dir/password"

  branch=$(gh api --paginate "repos/$repo/branches?per_page=100" --jq '.[].name' |
    awk -F '[-.]' '/^release-[0-9]+\.[0-9]+\.[0-9]+$/ {print $2, $3, $4, $0}' |
    sort -k1,1nr -k2,2nr -k3,3nr | awk 'NR==1 { print $4 }')
  [[ -n "$branch" ]] || { echo '已保存签名，请手动运行最新发布分支的 AutoBackup CI。' >&2; return 1; }
  gh workflow run ci.yml --repo "$repo" --ref "$branch"
  echo "已触发 $branch 构建 https://github.com/$repo/actions/workflows/ci.yml"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  setup_macos_signing
fi
