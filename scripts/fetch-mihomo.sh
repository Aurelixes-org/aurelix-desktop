#!/usr/bin/env bash
set -euo pipefail

FILTER_TARGET=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      FILTER_TARGET="${2:-}"
      shift 2
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 1
      ;;
  esac
done

dest="$(cd "$(dirname "$0")/.." && pwd)/src-tauri/binaries"
mkdir -p "$dest"
tmp=$(mktemp -d "$dest/.download.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
release=https://github.com/MetaCubeX/mihomo/releases/download/v1.19.35

while read -r platform triple format checksum; do
  if [[ -n "$FILTER_TARGET" && "$triple" != "$FILTER_TARGET" && "$triple" != "${FILTER_TARGET}.exe" ]]; then
    continue
  fi
  if [[ -s "$dest/aurelix-core-$triple" ]]; then
    echo "[fetch-mihomo] Cached $dest/aurelix-core-$triple, skipping download."
    continue
  fi
  asset="mihomo-${platform}-v1.19.35"
  curl --fail --location --retry 3 "$release/$asset.$format" -o "$tmp/archive"
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$tmp" && echo "$checksum  archive" | sha256sum -c -)
  else
    (cd "$tmp" && echo "$checksum  archive" | shasum -a 256 -c -)
  fi
  if [[ $format == gz ]]; then
    gzip -dc "$tmp/archive" > "$tmp/binary"
  elif command -v unzip >/dev/null 2>&1; then
    member=$(unzip -Z1 "$tmp/archive" | awk 'tolower($0) ~ /[.]exe$/ {print}')
    [[ -n "$member" && "$member" != *$'\n'* ]]
    unzip -p "$tmp/archive" "$member" > "$tmp/binary"
  else
    python - "$tmp/archive" "$tmp/binary" <<'PY'
import shutil
import sys
import zipfile

with zipfile.ZipFile(sys.argv[1]) as archive:
    members = [item for item in archive.infolist() if item.filename.lower().endswith(".exe")]
    if len(members) != 1:
        raise SystemExit("Expected one executable in the Mihomo archive")
    with archive.open(members[0]) as source, open(sys.argv[2], "wb") as dest:
        shutil.copyfileobj(source, dest)
PY
  fi
  test -s "$tmp/binary"
  chmod 755 "$tmp/binary"
  mv "$tmp/binary" "$dest/aurelix-core-$triple"
done <<'ASSETS'
linux-amd64-compatible x86_64-unknown-linux-gnu gz 798912cbd19709af3851cfa774870c60750f6475d78dbf3379b56c68cd81ed6f
linux-arm64 aarch64-unknown-linux-gnu gz c905e5b269be631c0b0335ea23e26693d168f01ffc6bedcd818f6e7fa86fcf94
windows-amd64-compatible x86_64-pc-windows-msvc.exe zip ef7dd4dfd66a3c0f89325b6a69a946ca0962f5419c2e35df70d64647cde5dc6a
windows-arm64 aarch64-pc-windows-msvc.exe zip 1c97ca17a867bad9a5052cb3a3e2773c7ae6da814acb662c6047549ed7c243d2
ASSETS
