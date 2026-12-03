#!/usr/bin/env bash
set -euo pipefail
trap '' HUP

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
DEFAULT_APP_PATH="/Applications/Saetgil.app"
APP_PATH="${APP_PATH:-$DEFAULT_APP_PATH}"
RELAUNCH=0
SRC_BUNDLE=""

DAEMON_LABEL="dev.hyeonm9.saetgil.daemon"
WATCHDOG_LABEL="dev.hyeonm9.saetgil.watchdog"
LEGACY_DAEMON_LABEL="dev.hyeonm9.freedns.daemon"
LEGACY_WATCHDOG_LABEL="dev.hyeonm9.freedns.watchdog"

# shellcheck source=lib/migrate.sh
source "$SCRIPT_DIR/lib/migrate.sh"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dest)
      [[ $# -ge 2 ]] || { echo "Missing argument for --dest" >&2; exit 2; }
      APP_PATH="$2"
      shift 2
      ;;
    --relaunch)
      RELAUNCH=1
      shift
      ;;
    -*)
      echo "Unknown argument: $1" >&2
      exit 2
      ;;
    *)
      if [[ -n "$SRC_BUNDLE" ]]; then
        echo "Unexpected extra argument: $1" >&2
        exit 2
      fi
      SRC_BUNDLE="$1"
      shift
      ;;
  esac
done

[[ -n "$SRC_BUNDLE" ]] || { echo "Usage: install-app.sh [--dest <app_path>] [--relaunch] <source_bundle>" >&2; exit 2; }
SRC_BUNDLE="${SRC_BUNDLE%/}"
APP_PATH="${APP_PATH%/}"

[[ -d "$SRC_BUNDLE" && -f "$SRC_BUNDLE/Contents/Info.plist" ]] || {
  echo "Invalid source bundle: $SRC_BUNDLE" >&2
  exit 1
}

LIVE_INSTALL=0
if [[ "$APP_PATH" == "$DEFAULT_APP_PATH" || "${SAETGIL_INSTALL_FULL:-0}" == "1" ]]; then
  LIVE_INSTALL=1
fi
LEGACY_APP_PATH="$(dirname "$APP_PATH")/FreeDNS.app"

DEST_PARENT="$(dirname "$APP_PATH")"
mkdir -p "$DEST_PARENT"

# Copy the source bundle into a hidden sibling on the destination volume before stopping anything,
# so cross-volume installs work and permission errors fail before disrupting the running app.
STAGE_ROOT="$DEST_PARENT/.saetgil-install-staging.$$"
STAGE_PATH="$STAGE_ROOT/$(basename "$APP_PATH")"
BACKUP_ROOT="$DEST_PARENT/.saetgil-backup.$$"
BACKUP_PATH=""
EXT_BACKUP_ROOT="$DEST_PARENT/.saetgil-ext-backup.$$"
EXT_BACKUP_PATH=""
EXT_CREATED=0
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
  if [[ -e "$APP_PATH" ]]; then
    rm -rf "$BACKUP_ROOT" "$EXT_BACKUP_ROOT" || true
  fi
}
trap cleanup EXIT

rm -rf "$STAGE_ROOT"
mkdir -p "$STAGE_ROOT"
ditto "$SRC_BUNDLE" "$STAGE_PATH"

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
uid="$(id -u)"

if (( LIVE_INSTALL )); then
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

if (( RELAUNCH )); then
  APP_WAS_RUNNING=1
fi

# Brings back whatever was running before the stop above, on whatever bundle is now installed.
restart_previous() {
  local d_loaded=0 target_app="$APP_PATH"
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
    launchctl kickstart -k "gui/$uid/$WATCHDOG_LABEL" || true
  elif launchctl print "gui/$uid/$LEGACY_WATCHDOG_LABEL" >/dev/null 2>&1; then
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

EXT_DST="$HOME/Library/Application Support/Saetgil/Extension"

# Restores the previous bundle (if there was one), rolls back Extension + migrate_install,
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
  if [[ -n "$EXT_BACKUP_PATH" && -e "$EXT_BACKUP_PATH" ]]; then
    rm -rf "$EXT_DST" || true
    mv "$EXT_BACKUP_PATH" "$EXT_DST" || true
    EXT_BACKUP_PATH=""
  elif (( EXT_CREATED )); then
    rm -rf "$EXT_DST" || true
    EXT_CREATED=0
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
echo "Installed: $APP_PATH"

if (( LIVE_INSTALL )); then
  if ! MIGRATION_STATE="$(migrate_install "$HOME" "$APP_PATH")"; then
    echo "Install failed: migration failed; rolling back" >&2
    roll_back
  fi
  # A pre-1.0 native host runs the old freednsd, which no longer exists after the rename. It
  # only exits on its own when its binary is replaced, not removed, so it would keep the
  # extension disconnected. Ending it makes the extension reconnect through the manifest,
  # which now points at saetgild.
  pkill -TERM -f "/Contents/MacOS/freednsd chrome-extension://" || true

  EXT_SRC="$APP_PATH/Contents/Resources/Extension"
  if [[ -f "$EXT_SRC/manifest.json" ]]; then
    if [[ ! -d "$EXT_DST" ]] || ! diff -rq "$EXT_SRC" "$EXT_DST" >/dev/null 2>&1; then
      if [[ -e "$EXT_DST" ]]; then
        rm -rf "$EXT_BACKUP_ROOT"
        mkdir -p "$EXT_BACKUP_ROOT"
        EXT_BACKUP_PATH="$EXT_BACKUP_ROOT/Extension"
        if ! mv "$EXT_DST" "$EXT_BACKUP_PATH"; then
          EXT_BACKUP_PATH=""
          echo "Install failed: could not back up Extension folder" >&2
          roll_back
        fi
      else
        EXT_CREATED=1
      fi
      if ! mkdir -p "$(dirname "$EXT_DST")" || ! cp -R "$EXT_SRC" "$EXT_DST"; then
        echo "Install failed: could not sync Extension folder" >&2
        roll_back
      fi
    fi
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
elif (( RELAUNCH )); then
  echo "Relaunching $APP_PATH..."
  open "$APP_PATH" || true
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
rm -rf "$BACKUP_ROOT" "$EXT_BACKUP_ROOT" || echo "Warning: could not remove backup directory" >&2
BACKUP_PATH=""
EXT_BACKUP_PATH=""
