#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
UNINSTALL="$SCRIPT_DIR/../uninstall.sh"
[[ -f "$UNINSTALL" ]] || { echo "missing $UNINSTALL" >&2; exit 1; }

ROOT="$(mktemp -d)"
cleanup() { rm -rf "$ROOT"; }
trap cleanup EXIT

TEST_HOME="$ROOT/home"
APP_PATH="$ROOT/Applications/Saetgil.app"
LEGACY_APP_PATH="$ROOT/Applications/FreeDNS.app"
STUB_BIN="$ROOT/bin"
LOG_DIR="$ROOT/logs"
mkdir -p "$TEST_HOME/Library/LaunchAgents" "$STUB_BIN" "$LOG_DIR" \
  "$APP_PATH/Contents/MacOS" "$LEGACY_APP_PATH/Contents/MacOS"

DAEMON_LABEL="dev.hyeonm9.freedns.daemon"
WATCHDOG_LABEL="dev.hyeonm9.freedns.watchdog"
SUPPORT_DIR="$TEST_HOME/Library/Application Support/FreeDNS"
NM_BASES=(
  "$TEST_HOME/Library/Application Support/Aside"
  "$TEST_HOME/Library/Application Support/Google/Chrome"
  "$TEST_HOME/Library/Application Support/BraveSoftware/Brave-Browser"
  "$TEST_HOME/Library/Application Support/Arc/User Data"
  "$TEST_HOME/Library/Application Support/Microsoft Edge"
  "$TEST_HOME/Library/Application Support/Vivaldi"
  "$TEST_HOME/Library/Application Support/Chromium"
)

fail() { echo "FAIL: $*" >&2; exit 1; }
assert_file() { [[ -e "$1" ]] || fail "expected file to exist: $1"; }
assert_no_file() { [[ ! -e "$1" ]] || fail "expected file to be absent: $1"; }
assert_contains() { grep -q -- "$2" "$1" || fail "expected '$2' in $1"; }

# ---- stubs (PATH shadows the real launchctl/osascript/pkill/pgrep) ----
cat > "$STUB_BIN/launchctl" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$TEST_LOG_DIR/launchctl.log"
if [[ "${1:-}" == "print" ]]; then
  exit 0
fi
exit 0
EOF
cat > "$STUB_BIN/osascript" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$TEST_LOG_DIR/osascript.log"
exit 0
EOF
cat > "$STUB_BIN/pkill" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$TEST_LOG_DIR/pkill.log"
exit 0
EOF
cat > "$STUB_BIN/pgrep" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$TEST_LOG_DIR/pgrep.log"
# The app counts as running until it has been told to quit; nothing else ever runs.
if [[ "${1:-}" == "-fx" && "${2:-}" == */Contents/MacOS/FreeDNS ]] \
   && ! grep -q 'to quit' "$TEST_LOG_DIR/osascript.log" 2>/dev/null; then
  exit 0
fi
exit 1
EOF
chmod +x "$STUB_BIN"/*

for bundle in "$APP_PATH" "$LEGACY_APP_PATH"; do
  cat > "$bundle/Contents/MacOS/freednsd" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$TEST_LOG_DIR/freednsd.log"
exit 0
EOF
  cat > "$bundle/Contents/MacOS/FreeDNS" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
  chmod +x "$bundle/Contents/MacOS/freednsd" "$bundle/Contents/MacOS/FreeDNS"
done

# ---- sandbox state ----
for label in "$DAEMON_LABEL" "$WATCHDOG_LABEL"; do
  echo plist > "$TEST_HOME/Library/LaunchAgents/$label.plist"
done
for base in "${NM_BASES[@]}"; do
  mkdir -p "$base/NativeMessagingHosts"
  echo manifest > "$base/NativeMessagingHosts/dev.hyeonm9.freedns.json"
done
mkdir -p "$SUPPORT_DIR/Extension" "$SUPPORT_DIR/run" "$SUPPORT_DIR/.Extension-staging-123" \
  "$TEST_HOME/Library/Logs/FreeDNS"
echo '{"password":"secret"}' > "$SUPPORT_DIR/config.json"
echo log > "$TEST_HOME/Library/Logs/FreeDNS/freednsd.log"

run_uninstall() {
  # Absolute paths: a shell with its own pgrep/pkill builtins would bypass the PATH stubs.
  /usr/bin/env -i \
    PATH="$STUB_BIN:/usr/bin:/bin:/usr/sbin:/sbin" \
    HOME="$TEST_HOME" \
    APP_PATH="$APP_PATH" \
    LEGACY_APP_PATH="$LEGACY_APP_PATH" \
    TEST_LOG_DIR="$LOG_DIR" \
    /bin/bash "$UNINSTALL" "$@"
}

count_nm_manifests() {
  local n=0 base
  for base in "${NM_BASES[@]}"; do
    [[ -e "$base/NativeMessagingHosts/dev.hyeonm9.freedns.json" ]] && n=$((n + 1))
  done
  echo "$n"
}

# (a) --dry-run changes nothing and prints mutating commands as "+ " lines.
DRY_OUT="$LOG_DIR/dry.out"
run_uninstall --dry-run > "$DRY_OUT" 2>&1 || fail "--dry-run exited non-zero"
grep -q '^+ ' "$DRY_OUT" || fail "--dry-run printed no '+ ' lines"
assert_file "$APP_PATH/Contents/MacOS/freednsd"
assert_file "$LEGACY_APP_PATH/Contents/MacOS/freednsd"
for label in "$DAEMON_LABEL" "$WATCHDOG_LABEL"; do
  assert_file "$TEST_HOME/Library/LaunchAgents/$label.plist"
done
[[ "$(count_nm_manifests)" == "7" ]] || fail "--dry-run removed native-messaging manifests"
assert_file "$SUPPORT_DIR/config.json"
assert_file "$SUPPORT_DIR/Extension"
assert_file "$SUPPORT_DIR/run"
assert_file "$SUPPORT_DIR/.Extension-staging-123"
assert_file "$TEST_HOME/Library/Logs/FreeDNS/freednsd.log"
grep -q '^ctl quit' "$LOG_DIR/freednsd.log" 2>/dev/null && fail "--dry-run ran freednsd ctl quit"

# (b) default run removes everything except config.json and logs.
: > "$LOG_DIR/launchctl.log"
: > "$LOG_DIR/freednsd.log"
DEFAULT_OUT="$LOG_DIR/default.out"
run_uninstall > "$DEFAULT_OUT" 2>&1 || fail "default run exited non-zero"

assert_no_file "$APP_PATH"
assert_no_file "$LEGACY_APP_PATH"
for label in "$DAEMON_LABEL" "$WATCHDOG_LABEL"; do
  assert_no_file "$TEST_HOME/Library/LaunchAgents/$label.plist"
done
[[ "$(count_nm_manifests)" == "0" ]] || fail "default run left native-messaging manifests"
assert_no_file "$SUPPORT_DIR/Extension"
assert_no_file "$SUPPORT_DIR/run"
assert_no_file "$SUPPORT_DIR/.Extension-staging-123"
assert_file "$SUPPORT_DIR/config.json"
assert_file "$TEST_HOME/Library/Logs/FreeDNS/freednsd.log"

assert_contains "$LOG_DIR/launchctl.log" "bootout gui/[0-9]*/$WATCHDOG_LABEL"
assert_contains "$LOG_DIR/launchctl.log" "bootout gui/[0-9]*/$DAEMON_LABEL"
WATCHDOG_LINE="$(grep -n "bootout gui/[0-9]*/$WATCHDOG_LABEL" "$LOG_DIR/launchctl.log" | head -1 | cut -d: -f1)"
DAEMON_LINE="$(grep -n "bootout gui/[0-9]*/$DAEMON_LABEL" "$LOG_DIR/launchctl.log" | head -1 | cut -d: -f1)"
[[ -n "$WATCHDOG_LINE" && -n "$DAEMON_LINE" ]] || fail "missing bootout lines in launchctl log"
(( WATCHDOG_LINE < DAEMON_LINE )) || fail "watchdog was not booted out before the daemon"
assert_contains "$LOG_DIR/freednsd.log" "ctl quit"
assert_contains "$LOG_DIR/osascript.log" 'tell application id "dev.hyeonm9.freedns" to quit'
assert_contains "$DEFAULT_OUT" "extensions page"
grep -q '^+ ' "$DEFAULT_OUT" && fail "default run printed '+ ' commands"

# (c) --purge removes config and logs.
run_uninstall --purge > "$LOG_DIR/purge.out" 2>&1 || fail "--purge exited non-zero"
assert_no_file "$SUPPORT_DIR"
assert_no_file "$TEST_HOME/Library/Logs/FreeDNS"

# (d) rerun on a clean system succeeds with nothing to do.
RERUN_OUT="$LOG_DIR/rerun.out"
run_uninstall --purge > "$RERUN_OUT" 2>&1 || fail "rerun after purge exited non-zero"
assert_no_file "$SUPPORT_DIR"
assert_no_file "$APP_PATH"
assert_no_file "$LEGACY_APP_PATH"

# (e) unknown flag exits 2 with usage on stderr.
set +e
UNKNOWN_OUT="$(run_uninstall --bogus 2>&1)"
UNKNOWN_STATUS=$?
set -e
[[ "$UNKNOWN_STATUS" == "2" ]] || fail "unknown flag exited $UNKNOWN_STATUS, expected 2"
grep -q 'Usage:' <<<"$UNKNOWN_OUT" || fail "unknown flag printed no usage"

# The stub launchctl handled every call; the real one never ran (its log is the proof).
[[ -s "$LOG_DIR/launchctl.log" ]] || fail "stub launchctl was never invoked"
assert_contains "$LOG_DIR/launchctl.log" "print gui/[0-9]*/$WATCHDOG_LABEL"

echo "All uninstall tests passed."