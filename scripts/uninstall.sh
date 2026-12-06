#!/usr/bin/env bash
set -euo pipefail
shopt -s nullglob

APP_PATH="${APP_PATH:-/Applications/Saetgil.app}"
LEGACY_APP_PATH="${LEGACY_APP_PATH:-/Applications/FreeDNS.app}"
APP_PATH="${APP_PATH%/}"
LEGACY_APP_PATH="${LEGACY_APP_PATH%/}"
DAEMON_LABEL="dev.hyeonm9.saetgil.daemon"
WATCHDOG_LABEL="dev.hyeonm9.saetgil.watchdog"
LEGACY_DAEMON_LABEL="dev.hyeonm9.freedns.daemon"
LEGACY_WATCHDOG_LABEL="dev.hyeonm9.freedns.watchdog"
SUPPORT_DIR="$HOME/Library/Application Support/Saetgil"
LEGACY_SUPPORT_DIR="$HOME/Library/Application Support/FreeDNS"
LOG_DIR="$HOME/Library/Logs/Saetgil"
LEGACY_LOG_DIR="$HOME/Library/Logs/FreeDNS"
CACHE_DIR="$HOME/Library/Caches/Saetgil"
uid="$(id -u)"

DRY_RUN=0
PURGE=0

usage() {
  cat <<EOF
Usage: $0 [--dry-run] [--purge]

Removes the Saetgil app (formerly FreeDNS), daemon, watchdog, LaunchAgents,
native-messaging manifests, cache directory ($CACHE_DIR), and app preferences
(UserDefaults) for the current user (app: $APP_PATH; a leftover
$LEGACY_APP_PATH is removed too).

  --dry-run   Print each mutating command as "+ cmd" and change nothing.
  --purge     Also delete "$SUPPORT_DIR" (config.json holds the
              plaintext external-proxy password, wireguard/exit.conf the
              WireGuard private key) and "$LOG_DIR" (plus legacy FreeDNS dirs).
  -h, --help  Show this help.

Note: macOS does not let a shell script unregister an SMAppService main-app
login item. If "Open at Login" was enabled, turn it off before uninstalling
or remove Saetgil in System Settings > General > Login Items & Extensions.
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

# Escapes BRE/ERE regex metacharacters for pgrep/pkill -f patterns.
regex_escape() {
  printf '%s' "$1" | sed -e 's/[][\.*^$+(){}|?]/\\&/g'
}

proc_prefix_pattern() {
  printf '^%s( |$)' "$(regex_escape "$1")"
}

# Waits up to 5s for no process to match `pgrep <args>`; returns 1 if one is still running.
# -a everywhere: BSD pgrep/pkill skip their own ancestors, and the in-app uninstall runs this
# script as a child of the very app it has to stop.
wait_gone() {
  for _ in $(seq 1 50); do
    pgrep -a -u "$uid" "$@" >/dev/null || return 0
    sleep 0.1
  done
  return 1
}

APP_BIN="$APP_PATH/Contents/MacOS/Saetgil"
DAEMON_BIN="$APP_PATH/Contents/MacOS/saetgild"
PRE_V1_APP_BIN="$APP_PATH/Contents/MacOS/FreeDNS"
PRE_V1_DAEMON_BIN="$APP_PATH/Contents/MacOS/freednsd"
LEGACY_APP_BIN="$LEGACY_APP_PATH/Contents/MacOS/FreeDNS"
LEGACY_DAEMON_BIN="$LEGACY_APP_PATH/Contents/MacOS/freednsd"

APP_BINS=("$APP_BIN" "$PRE_V1_APP_BIN")
DAEMON_BINS=("$DAEMON_BIN" "$PRE_V1_DAEMON_BIN")
BUNDLE_PATHS=("$APP_PATH")
if [[ "$LEGACY_APP_PATH" != "$APP_PATH" ]]; then
  APP_BINS+=("$LEGACY_APP_BIN")
  DAEMON_BINS+=("$LEGACY_DAEMON_BIN")
  BUNDLE_PATHS+=("$LEGACY_APP_PATH")
fi

# 1. The watchdog kickstarts the daemon, so it must go first.
WATCHDOG_UNLOADED=0
for label in "$WATCHDOG_LABEL" "$LEGACY_WATCHDOG_LABEL"; do
  if launchctl print "gui/$uid/$label" >/dev/null 2>&1; then
    echo "Unloading watchdog LaunchAgent ($label)..."
    run launchctl bootout "gui/$uid/$label" || true
    WATCHDOG_UNLOADED=1
  fi
done
(( WATCHDOG_UNLOADED )) || echo "Watchdog LaunchAgent not loaded."

# 2. Quit the app; it respawns the daemon, so stop it before the daemon. Only when running:
# telling a stopped app to quit can launch it first. Legacy FreeDNS processes are stopped too.
NEW_APP_RUNNING=0
OLD_APP_RUNNING=0
pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$APP_BIN")" >/dev/null && NEW_APP_RUNNING=1
pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$PRE_V1_APP_BIN")" >/dev/null && OLD_APP_RUNNING=1
if [[ "$LEGACY_APP_PATH" != "$APP_PATH" ]] && pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$LEGACY_APP_BIN")" >/dev/null; then
  OLD_APP_RUNNING=1
fi
if (( NEW_APP_RUNNING || OLD_APP_RUNNING )); then
  echo "Quitting the Saetgil app..."
  if (( DRY_RUN )); then
    (( NEW_APP_RUNNING )) && printf '+ %s\n' "osascript -e 'tell application id \"dev.hyeonm9.saetgil\" to quit'"
    (( OLD_APP_RUNNING )) && printf '+ %s\n' "osascript -e 'tell application id \"dev.hyeonm9.freedns\" to quit'"
  else
    (( NEW_APP_RUNNING )) && osascript -e 'tell application id "dev.hyeonm9.saetgil" to quit' >/dev/null 2>&1 || true
    (( OLD_APP_RUNNING )) && osascript -e 'tell application id "dev.hyeonm9.freedns" to quit' >/dev/null 2>&1 || true
    for bin in "${APP_BINS[@]}"; do
      app_pat="$(proc_prefix_pattern "$bin")"
      if ! wait_gone -f "$app_pat"; then
        pkill -TERM -a -u "$uid" -f "$app_pat" || true
        wait_gone -f "$app_pat" || true
      fi
    done
  fi
else
  echo "Saetgil app not running."
fi

# 3. Unload the daemon LaunchAgent.
DAEMON_UNLOADED=0
for label in "$DAEMON_LABEL" "$LEGACY_DAEMON_LABEL"; do
  if launchctl print "gui/$uid/$label" >/dev/null 2>&1; then
    echo "Unloading daemon LaunchAgent ($label)..."
    run launchctl bootout "gui/$uid/$label" || true
    DAEMON_UNLOADED=1
  fi
done
(( DAEMON_UNLOADED )) || echo "Daemon LaunchAgent not loaded."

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
  for name in dev.hyeonm9.saetgil.json dev.hyeonm9.freedns.json; do
    manifest="$base/NativeMessagingHosts/$name"
    [[ -e "$manifest" ]] || continue
    run rm -f "$manifest"
  done
done

# 5. Stop every saetgild/freednsd process: daemon, watchdog, and native-messaging host share the binary.
for bin in "${DAEMON_BINS[@]}"; do
  [[ -x "$bin" ]] || continue
  echo "Stopping daemon processes ($bin)..."
  daemon_pat="$(proc_prefix_pattern "$bin")"
  if (( DRY_RUN )); then
    printf '+ %s\n' "\"$bin\" ctl quit"
    printf '+ %s\n' "pkill -TERM -a -u $uid -f '$daemon_pat'"
  else
    "$bin" ctl quit >/dev/null 2>&1 || true
    if pgrep -a -u "$uid" -f "$daemon_pat" >/dev/null; then
      pkill -TERM -a -u "$uid" -f "$daemon_pat" || true
      wait_gone -f "$daemon_pat" || true
    fi
  fi
done

# 6. Remove the LaunchAgent plists.
echo "Removing LaunchAgent plists..."
for plist in "$HOME/Library/LaunchAgents/$DAEMON_LABEL.plist" \
             "$HOME/Library/LaunchAgents/$WATCHDOG_LABEL.plist" \
             "$HOME/Library/LaunchAgents/$LEGACY_DAEMON_LABEL.plist" \
             "$HOME/Library/LaunchAgents/$LEGACY_WATCHDOG_LABEL.plist"; do
  [[ -e "$plist" ]] || continue
  run rm -f "$plist"
done

# 7. Remove the extension copy, runtime state, caches, and UserDefaults; config and logs survive unless --purge.
echo "Removing extension copy, runtime state, and caches..."
run rm -rf "$SUPPORT_DIR/Extension" "$SUPPORT_DIR/run" "$SUPPORT_DIR/vpngate" "$CACHE_DIR"
for staging in "$SUPPORT_DIR"/.Extension-staging-*; do
  run rm -rf "$staging"
done
echo "Removing app preferences..."
if (( DRY_RUN )); then
  printf '+ %s\n' "defaults delete dev.hyeonm9.saetgil"
else
  defaults delete dev.hyeonm9.saetgil >/dev/null 2>&1 || true
fi
if [[ -L "$LEGACY_SUPPORT_DIR" ]]; then
  run rm -f "$LEGACY_SUPPORT_DIR"
elif [[ -d "$LEGACY_SUPPORT_DIR" ]]; then
  run rm -rf "$LEGACY_SUPPORT_DIR/Extension" "$LEGACY_SUPPORT_DIR/run"
  for staging in "$LEGACY_SUPPORT_DIR"/.Extension-staging-*; do
    run rm -rf "$staging"
  done
fi

if (( PURGE )); then
  echo "Purging config and logs..."
  run rm -rf "$SUPPORT_DIR" "$LEGACY_SUPPORT_DIR" "$LOG_DIR" "$LEGACY_LOG_DIR"
else
  for dir in "$SUPPORT_DIR" "$LEGACY_SUPPORT_DIR"; do
    [[ -d "$dir" && ! -L "$dir" ]] || continue
    if [[ -e "$dir/config.json" ]]; then
      echo "Kept $dir/config.json (contains the external-proxy password); use --purge to delete it."
    fi
    if [[ -e "$dir/wireguard/exit.conf" ]]; then
      echo "Kept $dir/wireguard/exit.conf (contains the WireGuard private key); use --purge to delete it."
    fi
  done
  for dir in "$LOG_DIR" "$LEGACY_LOG_DIR"; do
    if [[ -e "$dir" ]]; then
      echo "Kept logs in $dir; use --purge to delete them."
    fi
  done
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

# 9. The extension and SMAppService main-app login item cannot be removed by a shell script.
echo "Done. Remove the Saetgil extension manually at each browser's extensions page (for example chrome://extensions); this script cannot."
echo "If Open at Login was enabled, also check System Settings > General > Login Items & Extensions (this script cannot unregister SMAppService login items)."
