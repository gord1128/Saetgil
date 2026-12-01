#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DEFAULT_APP_PATH="/Applications/FreeDNS.app"
APP_PATH="${APP_PATH:-$DEFAULT_APP_PATH}"
DAEMON_LABEL="dev.hyeonm9.freedns.daemon"
WATCHDOG_LABEL="dev.hyeonm9.freedns.watchdog"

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
trap 'rm -rf "$STAGE_ROOT"' EXIT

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

echo "[3/6] Copying resources (SUIT fonts, Extension, LaunchAgent & NM manifests)..."
cp "$ROOT_DIR"/macos/Resources/Fonts/*.ttf "$FONTS_DIR/"
cp "$ROOT_DIR/macos/Resources/Lucide-LICENSE.txt" "$RES_DIR/"
mkdir -p "$RES_DIR/RefractedGlass"
cp "$ROOT_DIR"/macos/Resources/RefractedGlass/*.png "$RES_DIR/RefractedGlass/"
cp "$ROOT_DIR"/extension/{manifest.json,background.js,popup.html,popup.js} "$EXT_DIR/"
mkdir -p "$EXT_DIR/icons"
cp "$ROOT_DIR"/extension/icons/icon-{16,32,48,128}.png "$EXT_DIR/icons/"
cp "$ROOT_DIR/macos/dev.hyeonm9.freedns.daemon.plist" "$RES_DIR/"
cp "$ROOT_DIR/macos/dev.hyeonm9.freedns.watchdog.plist" "$RES_DIR/"
cp "$ROOT_DIR/macos/dev.hyeonm9.freedns.json" "$RES_DIR/"

echo "[4/6] Compiling SwiftUI menu bar app..."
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
APP_WAS_RUNNING=0
DAEMON_WAS_RUNNING=0
LAUNCHAGENT_LOADED=0
uid="$(id -u)"
if [[ "$APP_PATH" == "$DEFAULT_APP_PATH" ]]; then
  # Installing over the live app: stop the old app and daemon so nothing keeps running the
  # replaced binaries (the daemon refuses native hosts whose code no longer matches).
  echo "[6/6] Stopping the running FreeDNS and installing..."
  launchctl print "gui/$uid/$DAEMON_LABEL" >/dev/null 2>&1 && LAUNCHAGENT_LOADED=1
  if pgrep -fx "$APP_BIN" >/dev/null; then
    APP_WAS_RUNNING=1
    osascript -e 'tell application id "dev.hyeonm9.freedns" to quit' >/dev/null 2>&1 || true
    if ! wait_gone -fx "$APP_BIN"; then
      pkill -TERM -fx "$APP_BIN" || true
      wait_gone -fx "$APP_BIN" || { echo "FreeDNS app did not quit; aborting before install" >&2; exit 1; }
    fi
  fi
  if pgrep -f "$DAEMON_BIN daemon" >/dev/null; then
    DAEMON_WAS_RUNNING=1
    # Both a clean quit and SIGTERM exit 0, so a LaunchAgent (SuccessfulExit=false) stays stopped
    # until the kickstart below.
    "$DAEMON_BIN" ctl quit >/dev/null 2>&1 || true
    if ! wait_gone -f "$DAEMON_BIN daemon"; then
      pkill -TERM -f "$DAEMON_BIN daemon" || true
      wait_gone -f "$DAEMON_BIN daemon" || { echo "freednsd did not stop; aborting before install" >&2; exit 1; }
    fi
  fi
else
  echo "[6/6] Installing..."
fi

rm -rf "$APP_PATH"
mv "$STAGE_PATH" "$APP_PATH"
echo "Built and signed: $APP_PATH"

if (( DAEMON_WAS_RUNNING && LAUNCHAGENT_LOADED )); then
  echo "Restarting LaunchAgent daemon and watchdog on the new binaries..."
  launchctl kickstart -k "gui/$uid/$DAEMON_LABEL"
  if launchctl print "gui/$uid/$WATCHDOG_LABEL" >/dev/null 2>&1; then
    launchctl kickstart -k "gui/$uid/$WATCHDOG_LABEL"
  fi
  # Let the daemon answer before the app starts, or the app's reconnect would kickstart it again.
  for _ in $(seq 1 50); do
    "$DAEMON_BIN" ctl status >/dev/null 2>&1 && break
    sleep 0.1
  done
fi
# Without a LaunchAgent the app owns the daemon, so relaunching the app also respawns the daemon.
if (( APP_WAS_RUNNING || (DAEMON_WAS_RUNNING && !LAUNCHAGENT_LOADED) )); then
  echo "Relaunching $APP_PATH..."
  open "$APP_PATH"
fi
