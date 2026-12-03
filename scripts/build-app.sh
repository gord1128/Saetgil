#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DEFAULT_APP_PATH="/Applications/Saetgil.app"
LEGACY_APP_PATH="/Applications/FreeDNS.app"
APP_PATH="${APP_PATH:-$DEFAULT_APP_PATH}"
DAEMON_LABEL="dev.hyeonm9.saetgil.daemon"
WATCHDOG_LABEL="dev.hyeonm9.saetgil.watchdog"
LEGACY_DAEMON_LABEL="dev.hyeonm9.freedns.daemon"
LEGACY_WATCHDOG_LABEL="dev.hyeonm9.freedns.watchdog"

# shellcheck source=lib/migrate.sh
source "$ROOT_DIR/scripts/lib/migrate.sh"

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
STAGE_ROOT="$(dirname "$APP_PATH")/.saetgil-staging.$$"
STAGE_PATH="$STAGE_ROOT/$(basename "$APP_PATH")"
# Hidden sibling (same volume) holding the previous bundle while the new one is swapped in.
BACKUP_ROOT="$(dirname "$APP_PATH")/.saetgil-backup.$$"
BACKUP_PATH=""
MIGRATION_STATE=""
cleanup() {
  rm -rf "$STAGE_ROOT"
  # Interrupted mid-swap: never leave the destination empty when the old bundle still exists.
  if [[ -n "$BACKUP_PATH" && -e "$BACKUP_PATH" && ! -e "$APP_PATH" ]]; then
    mv "$BACKUP_PATH" "$APP_PATH" || echo "Restore failed: the previous bundle is at $BACKUP_PATH" >&2
  fi
  if [[ -n "$MIGRATION_STATE" ]]; then
    cleanup_migration_state "$MIGRATION_STATE" || true
  fi
  [[ -e "$APP_PATH" ]] && rm -rf "$BACKUP_ROOT" || true
}
trap cleanup EXIT

MACOS_DIR="$STAGE_PATH/Contents/MacOS"
RES_DIR="$STAGE_PATH/Contents/Resources"
EXT_DIR="$RES_DIR/Extension"

echo "[1/6] Building saetgil-core (release)..."
cargo build --release -p saetgil-core --manifest-path "$ROOT_DIR/Cargo.toml"

echo "[2/6] Assembling staging bundle..."
rm -rf "$STAGE_ROOT"
mkdir -p "$MACOS_DIR" "$EXT_DIR"
cp "$ROOT_DIR/target/release/saetgild" "$MACOS_DIR/saetgild"
cp "$ROOT_DIR/macos/Info.plist" "$STAGE_PATH/Contents/Info.plist"

echo "[3/6] Copying resources (Extension, MenuBar glyphs, lproj, LaunchAgent & NM manifests)..."
cp "$ROOT_DIR"/extension/{manifest.json,popup.html} "$ROOT_DIR"/extension/*.js "$EXT_DIR/"
mkdir -p "$EXT_DIR/icons"
cp "$ROOT_DIR"/extension/icons/icon-{16,32,48,128}.png "$EXT_DIR/icons/"
mkdir -p "$RES_DIR/MenuBar"
cp "$ROOT_DIR"/macos/Resources/MenuBar/*.pdf "$RES_DIR/MenuBar/"
mkdir -p "$RES_DIR/ko.lproj" "$RES_DIR/en.lproj"
cp "$ROOT_DIR"/macos/Resources/ko.lproj/InfoPlist.strings "$RES_DIR/ko.lproj/"
cp "$ROOT_DIR"/macos/Resources/en.lproj/InfoPlist.strings "$RES_DIR/en.lproj/"
cp "$ROOT_DIR/macos/dev.hyeonm9.saetgil.daemon.plist" "$RES_DIR/"
cp "$ROOT_DIR/macos/dev.hyeonm9.saetgil.watchdog.plist" "$RES_DIR/"
cp "$ROOT_DIR/macos/dev.hyeonm9.saetgil.json" "$RES_DIR/"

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
  "$ROOT_DIR"/macos/SaetgilApp/*.swift \
  -o "$MACOS_DIR/Saetgil"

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

APP_BIN="$APP_PATH/Contents/MacOS/Saetgil"
DAEMON_BIN="$APP_PATH/Contents/MacOS/saetgild"
PRE_V1_APP_BIN="$APP_PATH/Contents/MacOS/FreeDNS"
PRE_V1_DAEMON_BIN="$APP_PATH/Contents/MacOS/freednsd"
LEGACY_APP_BIN="$LEGACY_APP_PATH/Contents/MacOS/FreeDNS"
LEGACY_DAEMON_BIN="$LEGACY_APP_PATH/Contents/MacOS/freednsd"

# Stops the menu bar app behind the given executable; returns 1 if it is still running.
stop_app_at() {
  local app_bin="$1" bundle_id="${2:-dev.hyeonm9.saetgil}"
  osascript -e "tell application id \"$bundle_id\" to quit" >/dev/null 2>&1 || true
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

stop_daemon() { stop_daemon_at "$DAEMON_BIN"; }

APP_WAS_RUNNING=0
DAEMON_WAS_RUNNING=0
LAUNCHAGENT_LOADED=0
WATCHDOG_LOADED=0
LIVE_INSTALL=0
uid="$(id -u)"
if [[ "$APP_PATH" == "$DEFAULT_APP_PATH" ]]; then
  LIVE_INSTALL=1
  # Installing over the live app: stop the old app and daemon so nothing keeps running the
  # replaced binaries (the daemon refuses native hosts whose code no longer matches). Both
  # pre-1.0 Saetgil.app (FreeDNS/freednsd) and legacy FreeDNS.app are handled.
  echo "[6/6] Stopping the running Saetgil/FreeDNS and installing..."
  launchctl print "gui/$uid/$DAEMON_LABEL" >/dev/null 2>&1 && LAUNCHAGENT_LOADED=1 || true
  launchctl print "gui/$uid/$WATCHDOG_LABEL" >/dev/null 2>&1 && WATCHDOG_LOADED=1 || true
  if pgrep -fx "$APP_BIN" >/dev/null; then
    APP_WAS_RUNNING=1
    stop_app_at "$APP_BIN" "dev.hyeonm9.saetgil" || { echo "Saetgil app did not quit; aborting before install" >&2; exit 1; }
  fi
  if pgrep -fx "$PRE_V1_APP_BIN" >/dev/null; then
    APP_WAS_RUNNING=1
    stop_app_at "$PRE_V1_APP_BIN" "dev.hyeonm9.freedns" || { echo "Saetgil (FreeDNS) app did not quit; aborting before install" >&2; exit 1; }
  fi
  if pgrep -fx "$LEGACY_APP_BIN" >/dev/null; then
    APP_WAS_RUNNING=1
    stop_app_at "$LEGACY_APP_BIN" "dev.hyeonm9.freedns" || { echo "FreeDNS app did not quit; aborting before install" >&2; exit 1; }
  fi
  if pgrep -f "$DAEMON_BIN daemon" >/dev/null; then
    DAEMON_WAS_RUNNING=1
    stop_daemon || { echo "saetgild did not stop; aborting before install" >&2; exit 1; }
  fi
  if pgrep -f "$PRE_V1_DAEMON_BIN daemon" >/dev/null; then
    DAEMON_WAS_RUNNING=1
    stop_daemon_at "$PRE_V1_DAEMON_BIN" || { echo "freednsd did not stop; aborting before install" >&2; exit 1; }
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
  local d_loaded=0 w_loaded=0 target_app="$APP_PATH"
  if launchctl print "gui/$uid/$DAEMON_LABEL" >/dev/null 2>&1; then
    d_loaded=1
  elif launchctl print "gui/$uid/$LEGACY_DAEMON_LABEL" >/dev/null 2>&1; then
    d_loaded=1
    if (( DAEMON_WAS_RUNNING )); then
      launchctl kickstart -k "gui/$uid/$LEGACY_DAEMON_LABEL" || true
    fi
  fi
  if (( d_loaded )) && launchctl print "gui/$uid/$DAEMON_LABEL" >/dev/null 2>&1 && (( DAEMON_WAS_RUNNING )); then
    launchctl kickstart -k "gui/$uid/$DAEMON_LABEL" || true
  fi

  if launchctl print "gui/$uid/$WATCHDOG_LABEL" >/dev/null 2>&1; then
    w_loaded=1
    launchctl kickstart -k "gui/$uid/$WATCHDOG_LABEL" || true
  elif launchctl print "gui/$uid/$LEGACY_WATCHDOG_LABEL" >/dev/null 2>&1; then
    w_loaded=1
    launchctl kickstart -k "gui/$uid/$LEGACY_WATCHDOG_LABEL" || true
  fi

  if [[ ! -e "$target_app" && -e "$LEGACY_APP_PATH" ]]; then
    target_app="$LEGACY_APP_PATH"
  fi
  # Without a LaunchAgent the app owns the daemon, so relaunching the app also respawns it.
  if [[ -e "$target_app" ]] && (( APP_WAS_RUNNING || (DAEMON_WAS_RUNNING && !d_loaded) )); then
    echo "Relaunching $target_app..."
    open "$target_app" || true
  fi
}

# Restores the previous bundle (if there was one), rolls back everything migrate_install changed,
# and restarts whatever was running before.
roll_back() {
  rm -rf "$APP_PATH" || true
  if [[ -n "$BACKUP_PATH" && -e "$BACKUP_PATH" ]]; then
    if ! mv "$BACKUP_PATH" "$APP_PATH"; then
      echo "Rollback failed: the previous bundle is at $BACKUP_PATH" >&2
      exit 1
    fi
    BACKUP_PATH=""
  fi
  if [[ -n "$MIGRATION_STATE" ]]; then
    rollback_migration "$MIGRATION_STATE" || true
    MIGRATION_STATE=""
  fi
  restart_previous
  exit 1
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

if (( LIVE_INSTALL )); then
  if ! MIGRATION_STATE="$(migrate_install "$HOME" "$APP_PATH")"; then
    echo "Install failed: migration failed; rolling back" >&2
    roll_back
  fi
  LAUNCHAGENT_LOADED=0
  WATCHDOG_LOADED=0
  launchctl print "gui/$uid/$DAEMON_LABEL" >/dev/null 2>&1 && LAUNCHAGENT_LOADED=1 || true
  launchctl print "gui/$uid/$WATCHDOG_LABEL" >/dev/null 2>&1 && WATCHDOG_LOADED=1 || true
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
    echo "saetgild did not answer ctl status on the new binaries; rolling back" >&2
    stop_daemon || true
    roll_back
  fi
  if (( APP_WAS_RUNNING )); then
    echo "Relaunching $APP_PATH..."
    open "$APP_PATH" || true
  fi
elif (( LIVE_INSTALL )); then
  restart_previous
fi

if (( LIVE_INSTALL )) && [[ -e "$LEGACY_APP_PATH" ]]; then
  if pgrep -f "$LEGACY_DAEMON_BIN daemon" >/dev/null; then
    stop_daemon_at "$LEGACY_DAEMON_BIN" || true
  fi
  echo "Removing the migrated $LEGACY_APP_PATH..."
  rm -rf "$LEGACY_APP_PATH" || echo "Warning: could not remove the migrated $LEGACY_APP_PATH" >&2
fi

cleanup_migration_state "$MIGRATION_STATE"
MIGRATION_STATE=""
rm -rf "$BACKUP_ROOT" || echo "Warning: could not remove the previous bundle at $BACKUP_ROOT" >&2
BACKUP_PATH=""
