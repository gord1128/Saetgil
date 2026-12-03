#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DEFAULT_APP_PATH="/Applications/Saetgil.app"
LEGACY_APP_PATH="/Applications/FreeDNS.app"
APP_PATH="${APP_PATH:-$DEFAULT_APP_PATH}"
DAEMON_LABEL="dev.hyeonm9.freedns.daemon"
WATCHDOG_LABEL="dev.hyeonm9.freedns.watchdog"

# shellcheck source=lib/migrate-legacy.sh
source "$ROOT_DIR/scripts/lib/migrate-legacy.sh"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      APP_PATH="$2"
      shift 2
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 2
      ;;
  esac
done
APP_PATH="${APP_PATH%/}"

# Assemble and sign next to the destination (same volume), then swap it in, so the final path
# only ever holds a complete, signed bundle and a failed build leaves the old install intact.
STAGE_ROOT="$(dirname "$APP_PATH")/.freedns-staging.$$"
STAGE_PATH="$STAGE_ROOT/$(basename "$APP_PATH")"
# Hidden sibling (same volume) holding the previous bundle while the new one is swapped in.
BACKUP_ROOT="$(dirname "$APP_PATH")/.freedns-backup.$$"
BACKUP_PATH=""
cleanup() {
  rm -rf "$STAGE_ROOT"
  # Interrupted mid-swap: never leave the destination empty when the old bundle still exists.
  if [[ -n "$BACKUP_PATH" && -e "$BACKUP_PATH" && ! -e "$APP_PATH" ]]; then
    mv "$BACKUP_PATH" "$APP_PATH" || echo "Restore failed: the previous bundle is at $BACKUP_PATH" >&2
  fi
  [[ -e "$APP_PATH" ]] && rm -rf "$BACKUP_ROOT" || true
}
trap cleanup EXIT

MACOS_DIR="$STAGE_PATH/Contents/MacOS"
RES_DIR="$STAGE_PATH/Contents/Resources"
FONTS_DIR="$RES_DIR/Fonts"
EXT_DIR="$RES_DIR/Extension"

echo "[1/6] Building freedns-core (release)..."
cargo build --release -p freedns-core --manifest-path "$ROOT_DIR/Cargo.toml"

echo "[2/6] Assembling staging bundle..."
rm -rf "$STAGE_ROOT"
mkdir -p "$MACOS_DIR" "$FONTS_DIR" "$EXT_DIR"
cp "$ROOT_DIR/target/release/freednsd" "$MACOS_DIR/freednsd"
cp "$ROOT_DIR/macos/Info.plist" "$STAGE_PATH/Contents/Info.plist"

echo "[3/6] Copying resources (SUIT fonts, Extension, MenuBar glyphs, lproj, LaunchAgent & NM manifests)..."
cp "$ROOT_DIR"/macos/Resources/Fonts/*.ttf "$FONTS_DIR/"
cp "$ROOT_DIR/macos/Resources/Lucide-LICENSE.txt" "$RES_DIR/"
mkdir -p "$RES_DIR/RefractedGlass"
cp "$ROOT_DIR"/macos/Resources/RefractedGlass/*.png "$RES_DIR/RefractedGlass/"
cp "$ROOT_DIR"/extension/{manifest.json,popup.html} "$ROOT_DIR"/extension/*.js "$EXT_DIR/"
mkdir -p "$EXT_DIR/icons"
cp "$ROOT_DIR"/extension/icons/icon-{16,32,48,128}.png "$EXT_DIR/icons/"
mkdir -p "$RES_DIR/MenuBar"
cp "$ROOT_DIR"/macos/Resources/MenuBar/*.pdf "$RES_DIR/MenuBar/"
mkdir -p "$RES_DIR/ko.lproj" "$RES_DIR/en.lproj"
cp "$ROOT_DIR"/macos/Resources/ko.lproj/InfoPlist.strings "$RES_DIR/ko.lproj/"
cp "$ROOT_DIR"/macos/Resources/en.lproj/InfoPlist.strings "$RES_DIR/en.lproj/"
cp "$ROOT_DIR/macos/dev.hyeonm9.freedns.daemon.plist" "$RES_DIR/"
cp "$ROOT_DIR/macos/dev.hyeonm9.freedns.watchdog.plist" "$RES_DIR/"
cp "$ROOT_DIR/macos/dev.hyeonm9.freedns.json" "$RES_DIR/"

echo "[4/6] Compiling the app icon and SwiftUI menu bar app..."
xcrun actool "$ROOT_DIR/macos/Resources/Saetgil.icon" \
  --compile "$RES_DIR" \
  --app-icon Saetgil \
  --platform macosx \
  --minimum-deployment-target 26.0 \
  --target-device mac \
  --output-partial-info-plist "$STAGE_ROOT/icon-partial.plist" \
  --enable-on-demand-resources NO

swiftc -O \
  -parse-as-library \
  -target arm64-apple-macosx26.0 \
  -framework SwiftUI \
  -framework AppKit \
  "$ROOT_DIR"/macos/FreeDNSApp/*.swift \
  -o "$MACOS_DIR/FreeDNS"

echo "[5/6] Ad-hoc signing & verifying..."
codesign --force --deep --sign - "$STAGE_PATH"
codesign --verify --verbose=2 "$STAGE_PATH"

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

# Stops the menu bar app behind the given executable; returns 1 if it is still running.
stop_app_at() {
  local app_bin="$1"
  osascript -e 'tell application id "dev.hyeonm9.freedns" to quit' >/dev/null 2>&1 || true
  if ! wait_gone -fx "$app_bin"; then
    pkill -TERM -fx "$app_bin" || true
    wait_gone -fx "$app_bin" || return 1
  fi
  return 0
}

# Stops the daemon behind the given executable; returns 1 if it is still running.
stop_daemon_at() {
  local daemon_bin="$1"
  # Both a clean quit and SIGTERM exit 0, so a LaunchAgent (SuccessfulExit=false) stays stopped
  # until a kickstart restarts it.
  "$daemon_bin" ctl quit >/dev/null 2>&1 || true
  if ! wait_gone -f "$daemon_bin daemon"; then
    pkill -TERM -f "$daemon_bin daemon" || true
    wait_gone -f "$daemon_bin daemon" || return 1
  fi
  return 0
}

# Stops the app or daemon at APP_PATH; returns 1 if it is still running. Callers that must abort
# check the result, since a live process would keep the replaced binaries mapped.
stop_app() { stop_app_at "$APP_BIN"; }
stop_daemon() { stop_daemon_at "$DAEMON_BIN"; }

APP_WAS_RUNNING=0
DAEMON_WAS_RUNNING=0
LAUNCHAGENT_LOADED=0
WATCHDOG_LOADED=0
LEGACY_INSTALL=0
AGENTS_MIGRATED=0
uid="$(id -u)"
if [[ "$APP_PATH" == "$DEFAULT_APP_PATH" ]]; then
  LEGACY_INSTALL=1
  # Installing over the live app: stop the old app and daemon so nothing keeps running the
  # replaced binaries (the daemon refuses native hosts whose code no longer matches). The
  # previous FreeDNS.app install counts too; it is migrated and removed after the swap.
  echo "[6/6] Stopping the running Saetgil/FreeDNS and installing..."
  launchctl print "gui/$uid/$DAEMON_LABEL" >/dev/null 2>&1 && LAUNCHAGENT_LOADED=1
  launchctl print "gui/$uid/$WATCHDOG_LABEL" >/dev/null 2>&1 && WATCHDOG_LOADED=1
  if pgrep -fx "$APP_BIN" >/dev/null; then
    APP_WAS_RUNNING=1
    stop_app || { echo "Saetgil app did not quit; aborting before install" >&2; exit 1; }
  fi
  if pgrep -fx "$LEGACY_APP_BIN" >/dev/null; then
    APP_WAS_RUNNING=1
    stop_app_at "$LEGACY_APP_BIN" || { echo "FreeDNS app did not quit; aborting before install" >&2; exit 1; }
  fi
  if pgrep -f "$DAEMON_BIN daemon" >/dev/null; then
    DAEMON_WAS_RUNNING=1
    stop_daemon || { echo "freednsd did not stop; aborting before install" >&2; exit 1; }
  fi
  if pgrep -f "$LEGACY_DAEMON_BIN daemon" >/dev/null; then
    DAEMON_WAS_RUNNING=1
    stop_daemon_at "$LEGACY_DAEMON_BIN" || { echo "FreeDNS freednsd did not stop; aborting before install" >&2; exit 1; }
  fi
else
  echo "[6/6] Installing..."
fi

# Brings back whatever was running before the stop above, on whatever bundle is now installed.
restart_previous() {
  if (( DAEMON_WAS_RUNNING && LAUNCHAGENT_LOADED )); then
    launchctl kickstart -k "gui/$uid/$DAEMON_LABEL" || true
  fi
  if (( WATCHDOG_LOADED )); then
    launchctl kickstart -k "gui/$uid/$WATCHDOG_LABEL" || true
  fi
  # Without a LaunchAgent the app owns the daemon, so relaunching the app also respawns it.
  if (( APP_WAS_RUNNING || (DAEMON_WAS_RUNNING && !LAUNCHAGENT_LOADED) )); then
    echo "Relaunching $APP_PATH..."
    open "$APP_PATH" || true
  fi
}

# Puts the previous bundle back (if there was one) and restarts what was running. A legacy-only
# install has no previous bundle: put the migrated plists back on the legacy bundle instead, so a
# failed install leaves the previous FreeDNS.app usable.
roll_back() {
  rm -rf "$APP_PATH" || true
  if [[ -n "$BACKUP_PATH" ]]; then
    if ! mv "$BACKUP_PATH" "$APP_PATH"; then
      echo "Rollback failed: the previous bundle is at $BACKUP_PATH" >&2
      exit 1
    fi
    BACKUP_PATH=""
    restart_previous
  elif (( LEGACY_INSTALL && AGENTS_MIGRATED )); then
    local restored
    restored="$(restore_legacy_launch_agents "$HOME" "$APP_PATH" "$LEGACY_APP_PATH" 2>/dev/null || echo 0)"
    echo "Restored $restored LaunchAgent plist(s) to $LEGACY_APP_PATH" >&2
    reload_agent "$WATCHDOG_LABEL" "$WATCHDOG_LOADED" "$LEGACY_DAEMON_BIN"
    reload_agent "$DAEMON_LABEL" "$LAUNCHAGENT_LOADED" "$LEGACY_DAEMON_BIN"
    if (( APP_WAS_RUNNING )); then
      echo "Relaunching $LEGACY_APP_PATH..."
      open "$LEGACY_APP_PATH" || true
    fi
  fi
  exit 1
}

# Reloads a loaded LaunchAgent whose plist points at `expected`, so launchd picks up a migrated
# ProgramArguments. bootstrap can fail transiently right after bootout (exit 5/37), so retry like
# DaemonClient.bootstrapWithRetry does.
reload_agent() {
  local label="$1" loaded="$2" expected="$3" plist current attempt
  (( loaded )) || return 0
  plist="$HOME/Library/LaunchAgents/$label.plist"
  [[ -e "$plist" ]] || return 0
  current="$(plutil -extract ProgramArguments.0 raw -o - "$plist" 2>/dev/null)" || return 0
  [[ "$current" == "$expected" ]] || return 0
  launchctl bootout "gui/$uid/$label" >/dev/null 2>&1 || true
  for attempt in $(seq 1 5); do
    launchctl bootstrap "gui/$uid" "$plist" >/dev/null 2>&1 && break
    (( attempt == 5 )) || sleep 0.2
  done
}

# Move the old bundle aside before swapping in the staged one, so a failed swap or a new daemon
# that never answers can be undone instead of leaving $APP_PATH empty or broken.
if [[ -e "$APP_PATH" ]]; then
  rm -rf "$BACKUP_ROOT"
  mkdir -p "$BACKUP_ROOT"
  BACKUP_PATH="$BACKUP_ROOT/$(basename "$APP_PATH")"
  mv "$APP_PATH" "$BACKUP_PATH"
fi
if ! mv "$STAGE_PATH" "$APP_PATH"; then
  echo "Install failed: cannot move $STAGE_PATH into $APP_PATH" >&2
  roll_back
fi
echo "Built and signed: $APP_PATH"

# Switching from a legacy FreeDNS.app install: retarget the LaunchAgents before launchd is asked
# to restart anything, so it never boots the path that is removed below.
if (( LEGACY_INSTALL )); then
  echo "Migrating LaunchAgents from $LEGACY_APP_PATH..."
  MIGRATED_AGENTS="$(migrate_legacy_launch_agents "$HOME" "$APP_PATH")"
  if (( MIGRATED_AGENTS > 0 )); then
    AGENTS_MIGRATED=1
  fi
  echo "Migrated $MIGRATED_AGENTS LaunchAgent plist(s)."
  reload_agent "$WATCHDOG_LABEL" "$WATCHDOG_LOADED" "$DAEMON_BIN"
  reload_agent "$DAEMON_LABEL" "$LAUNCHAGENT_LOADED" "$DAEMON_BIN"
fi

# Only a LaunchAgent restart brings the daemon up before the app relaunch (an app-owned daemon
# starts with the app), so that is the case that must answer before we commit to the new build.
if (( DAEMON_WAS_RUNNING && LAUNCHAGENT_LOADED )); then
  echo "Restarting LaunchAgent daemon and watchdog on the new binaries..."
  launchctl kickstart -k "gui/$uid/$DAEMON_LABEL" || true
  # The watchdog is restarted too, or it keeps watching the deleted old binary's process.
  if (( WATCHDOG_LOADED )); then
    launchctl kickstart -k "gui/$uid/$WATCHDOG_LABEL" || true
  fi
  # Let the daemon answer before the app starts, or the app's reconnect would kickstart it again.
  STATUS_OK=0
  for _ in $(seq 1 50); do
    "$DAEMON_BIN" ctl status >/dev/null 2>&1 && { STATUS_OK=1; break; }
    sleep 0.1
  done
  if (( STATUS_OK == 0 )); then
    echo "freednsd did not answer ctl status on the new binaries; rolling back" >&2
    stop_daemon || true
    roll_back
  fi
  if (( APP_WAS_RUNNING )); then
    echo "Relaunching $APP_PATH..."
    open "$APP_PATH" || true
  fi
else
  restart_previous
fi

if (( LEGACY_INSTALL )) && [[ -e "$LEGACY_APP_PATH" ]]; then
  # A watchdog that was loaded before the migration may have restarted the old daemon; stop it
  # so removing the old bundle cannot pull the binary out from under a live process.
  if pgrep -f "$LEGACY_DAEMON_BIN daemon" >/dev/null; then
    stop_daemon_at "$LEGACY_DAEMON_BIN" || true
  fi
  # Point every installed native-messaging manifest at the new bundle before the old one goes,
  # so the extension keeps reaching the daemon even when the app is not relaunched.
  REPOINTED_MANIFESTS="$(repoint_native_messaging_manifests "$HOME" "$APP_PATH")"
  echo "Repointed $REPOINTED_MANIFESTS native-messaging manifest(s)."
  echo "Removing the migrated $LEGACY_APP_PATH..."
  rm -rf "$LEGACY_APP_PATH" || echo "Warning: could not remove the migrated $LEGACY_APP_PATH" >&2
fi

rm -rf "$BACKUP_ROOT" || echo "Warning: could not remove the previous bundle at $BACKUP_ROOT" >&2
BACKUP_PATH=""
