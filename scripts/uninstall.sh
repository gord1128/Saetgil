#!/usr/bin/env bash
set -euo pipefail
shopt -s nullglob

APP_PATH="${APP_PATH:-/Applications/Saetgil.app}"
LEGACY_APP_PATH="${LEGACY_APP_PATH:-/Applications/FreeDNS.app}"
APP_PATH="${APP_PATH%/}"
LEGACY_APP_PATH="${LEGACY_APP_PATH%/}"
DAEMON_LABEL="dev.hyeonm9.freedns.daemon"
WATCHDOG_LABEL="dev.hyeonm9.freedns.watchdog"
SUPPORT_DIR="$HOME/Library/Application Support/FreeDNS"
LOG_DIR="$HOME/Library/Logs/FreeDNS"
uid="$(id -u)"

DRY_RUN=0
PURGE=0

usage() {
  cat <<EOF
Usage: $0 [--dry-run] [--purge]

Removes the Saetgil app (formerly FreeDNS), daemon, watchdog, LaunchAgents, and
native-messaging manifests for the current user (app: $APP_PATH; a leftover
$LEGACY_APP_PATH is removed too).

  --dry-run   Print each mutating command as "+ cmd" and change nothing.
  --purge     Also delete "$SUPPORT_DIR" (config.json holds the
              plaintext external-proxy password, wireguard/exit.conf the
              WireGuard private key) and "$LOG_DIR".
  -h, --help  Show this help.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) DRY_RUN=1 ;;
    --purge) PURGE=1 ;;
    -h|--help) usage; exit 0 ;;
    *)
      echo "Unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

run() {
  if (( DRY_RUN )); then
    printf '+ %s\n' "$*"
  else
    "$@"
  fi
}

# Waits up to 5s for no process to match `pgrep <args>`; returns 1 if one is still running.
wait_gone() {
  for _ in $(seq 1 50); do
    pgrep "$@" >/dev/null || return 0
    sleep 0.1
  done
  return 1
}

APP_BIN="$APP_PATH/Contents/MacOS/FreeDNS"
DAEMON_BIN="$APP_PATH/Contents/MacOS/freednsd"
LEGACY_APP_BIN="$LEGACY_APP_PATH/Contents/MacOS/FreeDNS"
LEGACY_DAEMON_BIN="$LEGACY_APP_PATH/Contents/MacOS/freednsd"

APP_BINS=("$APP_BIN")
DAEMON_BINS=("$DAEMON_BIN")
BUNDLE_PATHS=("$APP_PATH")
if [[ "$LEGACY_APP_PATH" != "$APP_PATH" ]]; then
  APP_BINS+=("$LEGACY_APP_BIN")
  DAEMON_BINS+=("$LEGACY_DAEMON_BIN")
  BUNDLE_PATHS+=("$LEGACY_APP_PATH")
fi

# 1. The watchdog kickstarts the daemon, so it must go first.
if launchctl print "gui/$uid/$WATCHDOG_LABEL" >/dev/null 2>&1; then
  echo "Unloading watchdog LaunchAgent..."
  run launchctl bootout "gui/$uid/$WATCHDOG_LABEL" || true
else
  echo "Watchdog LaunchAgent not loaded."
fi

# 2. Quit the app; it respawns the daemon, so stop it before the daemon. Only when running:
# telling a stopped app to quit can launch it first. A leftover FreeDNS.app is stopped too.
APP_RUNNING=0
for bin in "${APP_BINS[@]}"; do
  if pgrep -fx "$bin" >/dev/null; then
    APP_RUNNING=1
  fi
done
if (( APP_RUNNING )); then
  echo "Quitting the Saetgil app..."
  if (( DRY_RUN )); then
    printf '+ %s\n' "osascript -e 'tell application id \"dev.hyeonm9.freedns\" to quit'"
  else
    osascript -e 'tell application id "dev.hyeonm9.freedns" to quit' >/dev/null 2>&1 || true
    for bin in "${APP_BINS[@]}"; do
      if ! wait_gone -fx "$bin"; then
        pkill -TERM -fx "$bin" || true
        wait_gone -fx "$bin" || true
      fi
    done
  fi
else
  echo "Saetgil app not running."
fi

# 3. Unload the daemon LaunchAgent.
if launchctl print "gui/$uid/$DAEMON_LABEL" >/dev/null 2>&1; then
  echo "Unloading daemon LaunchAgent..."
  run launchctl bootout "gui/$uid/$DAEMON_LABEL" || true
else
  echo "Daemon LaunchAgent not loaded."
fi

# 4. Remove native-messaging manifests first, so a browser reconnecting in the meantime cannot
# start a new host after the processes below are stopped.
echo "Removing native-messaging manifests..."
for base in "$HOME/Library/Application Support/Aside" \
            "$HOME/Library/Application Support/Google/Chrome" \
            "$HOME/Library/Application Support/BraveSoftware/Brave-Browser" \
            "$HOME/Library/Application Support/Arc/User Data" \
            "$HOME/Library/Application Support/Microsoft Edge" \
            "$HOME/Library/Application Support/Vivaldi" \
            "$HOME/Library/Application Support/Chromium"; do
  manifest="$base/NativeMessagingHosts/dev.hyeonm9.freedns.json"
  [[ -e "$manifest" ]] || continue
  run rm -f "$manifest"
done

# 5. Stop every freednsd process: daemon, watchdog, and native-messaging host share the binary.
for bin in "${DAEMON_BINS[@]}"; do
  [[ -x "$bin" ]] || continue
  echo "Stopping freednsd processes ($bin)..."
  if (( DRY_RUN )); then
    printf '+ %s\n' "\"$bin\" ctl quit"
    printf '+ %s\n' "pkill -TERM -f '^$bin( |$)'"
  else
    "$bin" ctl quit >/dev/null 2>&1 || true
    if pgrep -f "^$bin( |$)" >/dev/null; then
      pkill -TERM -f "^$bin( |$)" || true
      wait_gone -f "^$bin( |$)" || true
    fi
  fi
done

# 6. Remove the LaunchAgent plists.
echo "Removing LaunchAgent plists..."
for plist in "$HOME/Library/LaunchAgents/$DAEMON_LABEL.plist" \
             "$HOME/Library/LaunchAgents/$WATCHDOG_LABEL.plist"; do
  [[ -e "$plist" ]] || continue
  run rm -f "$plist"
done

# 7. Remove the extension copy and runtime state; config and logs survive unless --purge.
echo "Removing extension copy and runtime state..."
run rm -rf "$SUPPORT_DIR/Extension" "$SUPPORT_DIR/run"
for staging in "$SUPPORT_DIR"/.Extension-staging-*; do
  run rm -rf "$staging"
done

if (( PURGE )); then
  echo "Purging config and logs..."
  run rm -rf "$SUPPORT_DIR" "$LOG_DIR"
else
  if [[ -e "$SUPPORT_DIR/config.json" ]]; then
    echo "Kept $SUPPORT_DIR/config.json (contains the external-proxy password); use --purge to delete it."
  fi
  if [[ -e "$SUPPORT_DIR/wireguard/exit.conf" ]]; then
    echo "Kept $SUPPORT_DIR/wireguard/exit.conf (contains the WireGuard private key); use --purge to delete it."
  fi
  if [[ -e "$LOG_DIR" ]]; then
    echo "Kept logs in $LOG_DIR; use --purge to delete them."
  fi
fi

# 8. Remove the app bundle(s), including a leftover FreeDNS.app from a previous install.
REMOVED_ANY=0
for path in "${BUNDLE_PATHS[@]}"; do
  [[ -e "$path" ]] || continue
  REMOVED_ANY=1
  echo "Removing $path..."
  run rm -rf "$path"
done
(( REMOVED_ANY )) || echo "App bundle not present."

# 9. The extension itself lives in the browser profile; only the user can remove it.
echo "Done. Remove the Saetgil extension manually at each browser's extensions page (for example chrome://extensions); this script cannot."