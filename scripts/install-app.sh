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

SRC_VERSION="$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$SRC_BUNDLE/Contents/Info.plist" 2>/dev/null | tr -cd '0-9A-Za-z._-' || true)"
[[ -n "$SRC_VERSION" ]] || SRC_VERSION="unknown"
UPDATES_CACHE_DIR="$HOME/Library/Caches/Saetgil/Updates"
ROLLBACK_REASON=""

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
EXT_DST="$HOME/Library/Application Support/Saetgil/Extension"
EXT_BACKUP_ROOT="$(dirname "$EXT_DST")/.saetgil-ext-backup.$$"
EXT_BACKUP_PATH=""
EXT_CREATED=0
MIGRATION_STATE=""

INSTALL_COMMITTED=0
STATE_MUTATED=0
ROLLBACK_RUNNING=0
APP_BACKED_UP=0
APP_SWAPPED=0

APP_WAS_RUNNING=0
DAEMON_WAS_RUNNING=0
LAUNCHAGENT_LOADED=0
WATCHDOG_LOADED=0
uid="$(id -u)"

APP_BIN="$APP_PATH/Contents/MacOS/Saetgil"
DAEMON_BIN="$APP_PATH/Contents/MacOS/saetgild"
PRE_V1_APP_BIN="$APP_PATH/Contents/MacOS/FreeDNS"
PRE_V1_DAEMON_BIN="$APP_PATH/Contents/MacOS/freednsd"
LEGACY_APP_BIN="$LEGACY_APP_PATH/Contents/MacOS/FreeDNS"
LEGACY_DAEMON_BIN="$LEGACY_APP_PATH/Contents/MacOS/freednsd"

# Escapes ERE metacharacters so pgrep/pkill -f matches an exact executable path prefix.
regex_escape() {
  printf '%s' "$1" | sed -e 's/[][\.*^$+(){}|?]/\\&/g'
}

proc_prefix_pattern() {
  printf '^%s( |$)' "$(regex_escape "$1")"
}

# Waits up to 5s for no process to match `pgrep <args>`; returns 1 if one is still running.
# -a everywhere: BSD pgrep/pkill skip their own ancestors, and an in-app update runs this script
# as a child of the very app it has to stop.
wait_gone() {
  for _ in $(seq 1 50); do
    pgrep -a -u "$uid" "$@" >/dev/null || return 0
    sleep 0.1
  done
  return 1
}

# Stops the menu bar app behind the given executable; returns 1 if it is still running.
stop_app_at() {
  local app_bin="$1" bundle_id="${2:-dev.hyeonm9.saetgil}"
  local pat
  pat="$(proc_prefix_pattern "$app_bin")"
  osascript -e "tell application id \"$bundle_id\" to quit" >/dev/null 2>&1 || true
  if ! wait_gone -f "$pat"; then
    pkill -TERM -a -u "$uid" -f "$pat" || true
    wait_gone -f "$pat" || return 1
  fi
  return 0
}

# Stops the daemon behind the given executable; returns 1 if it is still running.
stop_daemon_at() {
  local daemon_bin="$1"
  local pat
  pat="$(proc_prefix_pattern "$daemon_bin daemon")"
  # Both a clean quit and SIGTERM exit 0, so a LaunchAgent (SuccessfulExit=false) stays stopped
  # until a kickstart restarts it.
  "$daemon_bin" ctl quit >/dev/null 2>&1 || true
  if ! wait_gone -f "$pat"; then
    pkill -TERM -a -u "$uid" -f "$pat" || true
    wait_gone -f "$pat" || return 1
  fi
  return 0
}

stop_daemon() { stop_daemon_at "$DAEMON_BIN"; }

# Starts a loaded LaunchAgent on the binary now installed. A kickstart is not enough: macOS pins
# an ad-hoc signed agent it loaded at login to that binary's cdhash and kills the replacement
# ("Launch Constraint Violation"). Loading the agent again drops the pin.
reload_agent() {
  local label="$1" plist="$HOME/Library/LaunchAgents/$1.plist"
  if [[ ! -f "$plist" ]]; then
    launchctl kickstart -k "gui/$uid/$label" || true
    return 0
  fi
  launchctl bootout "gui/$uid/$label" >/dev/null 2>&1 || true
  # bootstrap can fail for a moment while launchd finishes unloading the old job.
  for _ in $(seq 1 25); do
    launchctl bootstrap "gui/$uid" "$plist" >/dev/null 2>&1 && return 0
    sleep 0.2
  done
  echo "Could not load $plist" >&2
  return 0
}

# Brings back whatever was running before the stop, on whatever bundle is now installed.
restart_previous() {
  local d_loaded=0 target_app="$APP_PATH"
  if (( LIVE_INSTALL )); then
    if launchctl print "gui/$uid/$DAEMON_LABEL" >/dev/null 2>&1; then
      d_loaded=1
    elif launchctl print "gui/$uid/$LEGACY_DAEMON_LABEL" >/dev/null 2>&1; then
      d_loaded=1
      if (( DAEMON_WAS_RUNNING )); then
        launchctl kickstart -k "gui/$uid/$LEGACY_DAEMON_LABEL" || true
      fi
    fi
    if (( d_loaded )) && launchctl print "gui/$uid/$DAEMON_LABEL" >/dev/null 2>&1 && (( DAEMON_WAS_RUNNING )); then
      reload_agent "$DAEMON_LABEL"
    fi

    if launchctl print "gui/$uid/$WATCHDOG_LABEL" >/dev/null 2>&1; then
      reload_agent "$WATCHDOG_LABEL"
    elif launchctl print "gui/$uid/$LEGACY_WATCHDOG_LABEL" >/dev/null 2>&1; then
      launchctl kickstart -k "gui/$uid/$LEGACY_WATCHDOG_LABEL" || true
    fi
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

write_rollback_marker() {
  (( LIVE_INSTALL || RELAUNCH )) || return 0
  local reason="${ROLLBACK_REASON:-install failed}"
  mkdir -p "$UPDATES_CACHE_DIR" 2>/dev/null || return 0
  printf '%s\n' "$reason" > "$UPDATES_CACHE_DIR/install-failed-$SRC_VERSION" 2>/dev/null || true
}

# Restores mutated state (only when this run actually swapped/backed up or modified files)
# and restarts whatever was running before. Safe to call from EXIT trap once.
roll_back_state() {
  if (( ROLLBACK_RUNNING )); then
    return 0
  fi
  ROLLBACK_RUNNING=1

  if (( APP_SWAPPED )); then
    rm -rf "$APP_PATH" || true
  fi
  if (( APP_BACKED_UP )) && [[ -n "$BACKUP_PATH" && -e "$BACKUP_PATH" ]]; then
    if ! mv "$BACKUP_PATH" "$APP_PATH"; then
      echo "Rollback failed: the previous bundle is at $BACKUP_PATH" >&2
      return 1
    fi
    BACKUP_PATH=""
    APP_BACKED_UP=0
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
  write_rollback_marker
  restart_previous
  return 0
}

roll_back() {
  if [[ -n "${1:-}" ]]; then
    ROLLBACK_REASON="$1"
  fi
  roll_back_state || true
  exit 1
}

cleanup() {
  local rc=$?
  set +e
  if (( ! INSTALL_COMMITTED && STATE_MUTATED )); then
    roll_back_state || true
  fi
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
  return "$rc"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

rm -rf "$STAGE_ROOT"
mkdir -p "$STAGE_ROOT"
ditto "$SRC_BUNDLE" "$STAGE_PATH"

if (( LIVE_INSTALL )); then
  # Installing over the live app: stop the old app and daemon so nothing keeps running the
  # replaced binaries (the daemon refuses native hosts whose code no longer matches). Both
  # pre-1.0 Saetgil.app (FreeDNS/freednsd) and legacy FreeDNS.app are handled.
  HAS_LEGACY=0
  if [[ -e "$LEGACY_APP_PATH" ]] \
    || pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$PRE_V1_APP_BIN")" >/dev/null \
    || pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$LEGACY_APP_BIN")" >/dev/null \
    || pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$PRE_V1_DAEMON_BIN daemon")" >/dev/null \
    || pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$LEGACY_DAEMON_BIN daemon")" >/dev/null; then
    HAS_LEGACY=1
  fi
  if (( HAS_LEGACY )); then
    echo "[6/6] Stopping the running Saetgil/FreeDNS and installing..."
  else
    echo "[6/6] Stopping the running Saetgil and installing..."
  fi

  launchctl print "gui/$uid/$DAEMON_LABEL" >/dev/null 2>&1 && LAUNCHAGENT_LOADED=1 || true
  launchctl print "gui/$uid/$WATCHDOG_LABEL" >/dev/null 2>&1 && WATCHDOG_LOADED=1 || true
  if pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$APP_BIN")" >/dev/null; then
    APP_WAS_RUNNING=1
    STATE_MUTATED=1
    stop_app_at "$APP_BIN" "dev.hyeonm9.saetgil" || { ROLLBACK_REASON="Saetgil app did not quit"; echo "Saetgil app did not quit; aborting before install" >&2; exit 1; }
  fi
  if pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$PRE_V1_APP_BIN")" >/dev/null; then
    APP_WAS_RUNNING=1
    STATE_MUTATED=1
    stop_app_at "$PRE_V1_APP_BIN" "dev.hyeonm9.freedns" || { ROLLBACK_REASON="Saetgil (FreeDNS) app did not quit"; echo "Saetgil (FreeDNS) app did not quit; aborting before install" >&2; exit 1; }
  fi
  if pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$LEGACY_APP_BIN")" >/dev/null; then
    APP_WAS_RUNNING=1
    STATE_MUTATED=1
    stop_app_at "$LEGACY_APP_BIN" "dev.hyeonm9.freedns" || { ROLLBACK_REASON="FreeDNS app did not quit"; echo "FreeDNS app did not quit; aborting before install" >&2; exit 1; }
  fi
  if pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$DAEMON_BIN daemon")" >/dev/null; then
    DAEMON_WAS_RUNNING=1
    STATE_MUTATED=1
    stop_daemon || { ROLLBACK_REASON="saetgild did not stop"; echo "saetgild did not stop; aborting before install" >&2; exit 1; }
  fi
  if pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$PRE_V1_DAEMON_BIN daemon")" >/dev/null; then
    DAEMON_WAS_RUNNING=1
    STATE_MUTATED=1
    stop_daemon_at "$PRE_V1_DAEMON_BIN" || { ROLLBACK_REASON="freednsd did not stop"; echo "freednsd did not stop; aborting before install" >&2; exit 1; }
  fi
  if pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$LEGACY_DAEMON_BIN daemon")" >/dev/null; then
    DAEMON_WAS_RUNNING=1
    STATE_MUTATED=1
    stop_daemon_at "$LEGACY_DAEMON_BIN" || { ROLLBACK_REASON="FreeDNS freednsd did not stop"; echo "FreeDNS freednsd did not stop; aborting before install" >&2; exit 1; }
  fi
else
  echo "[6/6] Installing..."
  if (( RELAUNCH )); then
    if pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$APP_BIN")" >/dev/null; then
      APP_WAS_RUNNING=1
      STATE_MUTATED=1
      stop_app_at "$APP_BIN" "dev.hyeonm9.saetgil" || { ROLLBACK_REASON="Saetgil app did not quit"; echo "Saetgil app did not quit; aborting before install" >&2; exit 1; }
    fi
    if pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$DAEMON_BIN daemon")" >/dev/null; then
      DAEMON_WAS_RUNNING=1
      STATE_MUTATED=1
      stop_daemon || { ROLLBACK_REASON="saetgild did not stop"; echo "saetgild did not stop; aborting before install" >&2; exit 1; }
    fi
  fi
fi

# Move the old bundle aside before swapping in the staged one, so a failed swap or a new daemon
# that never answers can be undone instead of leaving $APP_PATH empty or broken.
if [[ -e "$APP_PATH" ]]; then
  rm -rf "$BACKUP_ROOT"
  mkdir -p "$BACKUP_ROOT"
  BACKUP_PATH="$BACKUP_ROOT/$(basename "$APP_PATH")"
  STATE_MUTATED=1
  if ! mv "$APP_PATH" "$BACKUP_PATH"; then
    BACKUP_PATH=""
    echo "Install failed: cannot back up $APP_PATH" >&2
    roll_back "cannot back up $APP_PATH"
  fi
  APP_BACKED_UP=1
fi
STATE_MUTATED=1
if ! mv "$STAGE_PATH" "$APP_PATH"; then
  echo "Install failed: cannot move $STAGE_PATH into $APP_PATH" >&2
  roll_back "cannot move new bundle into $APP_PATH"
fi
APP_SWAPPED=1
echo "Installed: $APP_PATH"

if (( LIVE_INSTALL )); then
  if ! MIGRATION_STATE="$(migrate_install "$HOME" "$APP_PATH")"; then
    echo "Install failed: migration failed; rolling back" >&2
    roll_back "migration failed"
  fi
  # A pre-1.0 native host runs the old freednsd, which no longer exists after the rename. It
  # only exits on its own when its binary is replaced, not removed, so it would keep the
  # extension disconnected. Ending it makes the extension reconnect through the manifest,
  # which now points at saetgild.
  pkill -TERM -a -u "$uid" -f "/Contents/MacOS/freednsd chrome-extension://" || true

  EXT_SRC="$APP_PATH/Contents/Resources/Extension"
  if [[ -f "$EXT_SRC/manifest.json" ]]; then
    if [[ ! -d "$EXT_DST" ]] || ! diff -rq "$EXT_SRC" "$EXT_DST" >/dev/null 2>&1; then
      if [[ -e "$EXT_DST" ]]; then
        rm -rf "$EXT_BACKUP_ROOT"
        if ! mkdir -p "$EXT_BACKUP_ROOT"; then
          echo "Install failed: could not create Extension backup directory" >&2
          roll_back "could not create Extension backup directory"
        fi
        EXT_BACKUP_PATH="$EXT_BACKUP_ROOT/Extension"
        if ! mv "$EXT_DST" "$EXT_BACKUP_PATH"; then
          EXT_BACKUP_PATH=""
          echo "Install failed: could not back up Extension folder" >&2
          roll_back "could not back up Extension folder"
        fi
      else
        EXT_CREATED=1
      fi
      if ! mkdir -p "$(dirname "$EXT_DST")" || ! cp -R "$EXT_SRC" "$EXT_DST"; then
        echo "Install failed: could not sync Extension folder" >&2
        roll_back "could not sync Extension folder"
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
  reload_agent "$DAEMON_LABEL"
  # The watchdog is restarted too, or it keeps watching the deleted old binary's process.
  if (( WATCHDOG_LOADED )); then
    reload_agent "$WATCHDOG_LABEL"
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
    roll_back "saetgild did not answer ctl status"
  fi
  if (( APP_WAS_RUNNING || RELAUNCH )); then
    echo "Relaunching $APP_PATH..."
    open "$APP_PATH" || true
  fi
elif (( LIVE_INSTALL )); then
  if (( RELAUNCH )); then
    APP_WAS_RUNNING=1
  fi
  restart_previous
elif (( RELAUNCH )); then
  echo "Relaunching $APP_PATH..."
  open "$APP_PATH" || true
fi

if (( LIVE_INSTALL )) && [[ -e "$LEGACY_APP_PATH" ]]; then
  if pgrep -a -u "$uid" -f "$(proc_prefix_pattern "$LEGACY_DAEMON_BIN daemon")" >/dev/null; then
    stop_daemon_at "$LEGACY_DAEMON_BIN" || true
  fi
  echo "Removing the migrated $LEGACY_APP_PATH..."
  rm -rf "$LEGACY_APP_PATH" || echo "Warning: could not remove the migrated $LEGACY_APP_PATH" >&2
fi

if (( LIVE_INSTALL || RELAUNCH )) && [[ -d "$UPDATES_CACHE_DIR" ]]; then
  for marker in "$UPDATES_CACHE_DIR"/install-failed-*; do
    [[ -e "$marker" ]] && rm -f "$marker" || true
  done
fi

cleanup_migration_state "$MIGRATION_STATE"
MIGRATION_STATE=""
rm -rf "$BACKUP_ROOT" "$EXT_BACKUP_ROOT" || echo "Warning: could not remove backup directory" >&2
BACKUP_PATH=""
APP_BACKED_UP=0
EXT_BACKUP_PATH=""
INSTALL_COMMITTED=1
