#!/usr/bin/env bash
set -euo pipefail

KEEP_HELPER=0
for arg in "$@"; do
  case "$arg" in
    --keep-helper) KEEP_HELPER=1 ;;
    -h|--help)
      echo "Usage: $0 [--keep-helper]"
      echo "  Resets Aurelix Desktop caches, preferences, credentials, and helper service on Linux"
      echo "  to simulate a first-time launch."
      echo "  --keep-helper   Skip removing the systemd aurelix-helper service."
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 1
      ;;
  esac
done

APP_ID="link.aurelixes.desktop"
XDG_DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
XDG_CACHE_HOME="${XDG_CACHE_HOME:-$HOME/.cache}"
XDG_CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"

echo "[reset:linux] Stopping running Aurelix / core processes..."
pkill -x aurelix-desktop 2>/dev/null || true
pkill -x aurelix-core 2>/dev/null || true
pkill -f "$XDG_DATA_HOME/$APP_ID/runtime.yaml" 2>/dev/null || true

if [[ "$KEEP_HELPER" -eq 0 ]]; then
  echo "[reset:linux] Removing privileged aurelix-helper service and state (sudo may prompt)..."
  sudo systemctl disable --now aurelix-helper.service 2>/dev/null || true
  sudo rm -f \
    /etc/systemd/system/aurelix-helper.service \
    /usr/local/bin/aurelix-helper \
    /run/aurelix-helper.sock
  sudo rm -rf \
    /usr/local/lib/aurelix-helper \
    /var/lib/aurelix-helper \
    /run/aurelix-private
  sudo systemctl daemon-reload 2>/dev/null || true
else
  echo "[reset:linux] Keeping aurelix-helper service (--keep-helper)."
fi

echo "[reset:linux] Checking and restoring system proxy & TUN DNS..."
if command -v gsettings >/dev/null 2>&1; then
  PROXY_MODE="$(gsettings get org.gnome.system.proxy mode 2>/dev/null || true)"
  HTTP_HOST="$(gsettings get org.gnome.system.proxy.http host 2>/dev/null || true)"
  if [[ "$PROXY_MODE" == "'manual'" && "$HTTP_HOST" == "'127.0.0.1'" ]]; then
    gsettings set org.gnome.system.proxy mode 'none' 2>/dev/null || true
    echo "[reset:linux] Restored GNOME system proxy to 'none'."
  fi
fi

if command -v resolvectl >/dev/null 2>&1; then
  link_re='\(([^)]+)\)'
  while IFS= read -r line; do
    if [[ "$line" == *"198.18.0.2"* && "$line" =~ $link_re ]]; then
      link="${BASH_REMATCH[1]}"
      sudo resolvectl revert "$link" 2>/dev/null || true
      echo "[reset:linux] Reverted stale TUN DNS on link: $link"
    fi
  done < <(resolvectl dns 2>/dev/null || true)
  resolvectl flush-caches 2>/dev/null || sudo resolvectl flush-caches 2>/dev/null || true
fi

echo "[reset:linux] Clearing stored keyring session credentials..."
if command -v secret-tool >/dev/null 2>&1; then
  secret-tool clear service "$APP_ID" username session 2>/dev/null || true
  secret-tool clear service "$APP_ID" account session 2>/dev/null || true
else
  echo "[reset:linux] Note: 'secret-tool' not found; skipped GNOME Keyring cleanup (install libsecret-tools to clear keyring automatically)."
fi

echo "[reset:linux] Removing user data, WebKit caches, runtime socket, and autostart entry..."
rm -rf \
  "$XDG_DATA_HOME/$APP_ID" \
  "$XDG_CACHE_HOME/$APP_ID" \
  "$XDG_CONFIG_HOME/$APP_ID" \
  "$RUNTIME_DIR/aurelix" \
  "$XDG_CONFIG_HOME/autostart/Aurelix.desktop"

echo "[reset:linux] Done. Aurelix Desktop is reset to first-launch state."
