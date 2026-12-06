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

DAEMON_LABEL="dev.hyeonm9.saetgil.daemon"
WATCHDOG_LABEL="dev.hyeonm9.saetgil.watchdog"
LEGACY_DAEMON_LABEL="dev.hyeonm9.freedns.daemon"
LEGACY_WATCHDOG_LABEL="dev.hyeonm9.freedns.watchdog"
SUPPORT_DIR="$TEST_HOME/Library/Application Support/Saetgil"
LEGACY_SUPPORT_DIR="$TEST_HOME/Library/Application Support/FreeDNS"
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
assert_no_file() { [[ ! -e "$1" && ! -L "$1" ]] || fail "expected file to be absent: $1"; }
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
cat > "$STUB_BIN/defaults" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$TEST_LOG_DIR/defaults.log"
exit 0
EOF
cat > "$STUB_BIN/pgrep" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$TEST_LOG_DIR/pgrep.log"
if [[ "${1:-}" != "-a" ]]; then
  exit 1
fi
shift
if [[ "${1:-}" != "-u" || -z "${2:-}" ]]; then
  exit 1
fi
shift 2
# Both Saetgil and FreeDNS apps count as running until quit via osascript.
if [[ "${1:-}" == "-f" && "${2:-}" == ^*/Contents/MacOS/Saetgil'( |$)' ]] \
   && ! grep -q '"dev.hyeonm9.saetgil" to quit' "$TEST_LOG_DIR/osascript.log" 2>/dev/null; then
  exit 0
fi
if [[ "${1:-}" == "-f" && "${2:-}" == ^*/Contents/MacOS/FreeDNS'( |$)' ]] \
   && ! grep -q '"dev.hyeonm9.freedns" to quit' "$TEST_LOG_DIR/osascript.log" 2>/dev/null; then
  exit 0
fi
exit 1
EOF
chmod +x "$STUB_BIN"/*

cat > "$APP_PATH/Contents/MacOS/saetgild" <<'EOF'
#!/usr/bin/env bash
printf 'saetgild %s\n' "$*" >> "$TEST_LOG_DIR/daemon.log"
exit 0
EOF
cat > "$APP_PATH/Contents/MacOS/Saetgil" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
chmod +x "$APP_PATH/Contents/MacOS/saetgild" "$APP_PATH/Contents/MacOS/Saetgil"

cat > "$LEGACY_APP_PATH/Contents/MacOS/freednsd" <<'EOF'
#!/usr/bin/env bash
printf 'freednsd %s\n' "$*" >> "$TEST_LOG_DIR/daemon.log"
exit 0
EOF
cat > "$LEGACY_APP_PATH/Contents/MacOS/FreeDNS" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
chmod +x "$LEGACY_APP_PATH/Contents/MacOS/freednsd" "$LEGACY_APP_PATH/Contents/MacOS/FreeDNS"

# ---- sandbox state ----
for label in "$DAEMON_LABEL" "$WATCHDOG_LABEL" "$LEGACY_DAEMON_LABEL" "$LEGACY_WATCHDOG_LABEL"; do
  echo plist > "$TEST_HOME/Library/LaunchAgents/$label.plist"
done
for base in "${NM_BASES[@]}"; do
  mkdir -p "$base/NativeMessagingHosts"
  echo manifest > "$base/NativeMessagingHosts/dev.hyeonm9.saetgil.json"
  echo legacy_manifest > "$base/NativeMessagingHosts/dev.hyeonm9.freedns.json"
done
mkdir -p "$SUPPORT_DIR/Extension" "$SUPPORT_DIR/run" "$SUPPORT_DIR/vpngate" "$SUPPORT_DIR/.Extension-staging-123" \
  "$TEST_HOME/Library/Logs/Saetgil" "$TEST_HOME/Library/Logs/FreeDNS" \
  "$TEST_HOME/Library/Caches/Saetgil/Updates"
ln -s "Saetgil" "$LEGACY_SUPPORT_DIR"
echo '{"password":"secret"}' > "$SUPPORT_DIR/config.json"
echo 'csv' > "$SUPPORT_DIR/vpngate/servers.csv"
echo log > "$TEST_HOME/Library/Logs/Saetgil/saetgild.log"
echo oldlog > "$TEST_HOME/Library/Logs/FreeDNS/freednsd.log"
echo updatelog > "$TEST_HOME/Library/Caches/Saetgil/Updates/install-1.0.0.log"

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
    [[ -e "$base/NativeMessagingHosts/dev.hyeonm9.saetgil.json" ]] && n=$((n + 1))
    [[ -e "$base/NativeMessagingHosts/dev.hyeonm9.freedns.json" ]] && n=$((n + 1))
  done
  echo "$n"
}

# (a) --dry-run changes nothing and prints mutating commands as "+ " lines.
DRY_OUT="$LOG_DIR/dry.out"
run_uninstall --dry-run > "$DRY_OUT" 2>&1 || fail "--dry-run exited non-zero"
grep -q '^+ ' "$DRY_OUT" || fail "--dry-run printed no '+ ' lines"
assert_file "$APP_PATH/Contents/MacOS/saetgild"
assert_file "$LEGACY_APP_PATH/Contents/MacOS/freednsd"
for label in "$DAEMON_LABEL" "$WATCHDOG_LABEL" "$LEGACY_DAEMON_LABEL" "$LEGACY_WATCHDOG_LABEL"; do
  assert_file "$TEST_HOME/Library/LaunchAgents/$label.plist"
done
[[ "$(count_nm_manifests)" == "14" ]] || fail "--dry-run removed native-messaging manifests"
assert_file "$SUPPORT_DIR/config.json"
assert_file "$SUPPORT_DIR/Extension"
assert_file "$SUPPORT_DIR/run"
assert_file "$SUPPORT_DIR/vpngate/servers.csv"
assert_file "$SUPPORT_DIR/.Extension-staging-123"
[[ -L "$LEGACY_SUPPORT_DIR" ]] || fail "--dry-run removed FreeDNS symlink"
assert_file "$TEST_HOME/Library/Logs/Saetgil/saetgild.log"
assert_file "$TEST_HOME/Library/Logs/FreeDNS/freednsd.log"
assert_file "$TEST_HOME/Library/Caches/Saetgil/Updates/install-1.0.0.log"
assert_contains "$DRY_OUT" "defaults delete dev.hyeonm9.saetgil"
assert_contains "$DRY_OUT" "pkill -TERM -a -u $(id -u) -f"
[[ ! -s "$LOG_DIR/defaults.log" ]] || fail "--dry-run invoked defaults"
grep -q 'ctl quit' "$LOG_DIR/daemon.log" 2>/dev/null && fail "--dry-run ran ctl quit"

# (b) default run removes everything except config.json and logs (symlink is removed without deleting Saetgil/config.json).
: > "$LOG_DIR/launchctl.log"
: > "$LOG_DIR/daemon.log"
: > "$LOG_DIR/pgrep.log"
: > "$LOG_DIR/defaults.log"
DEFAULT_OUT="$LOG_DIR/default.out"
run_uninstall > "$DEFAULT_OUT" 2>&1 || fail "default run exited non-zero"

assert_no_file "$APP_PATH"
assert_no_file "$LEGACY_APP_PATH"
for label in "$DAEMON_LABEL" "$WATCHDOG_LABEL" "$LEGACY_DAEMON_LABEL" "$LEGACY_WATCHDOG_LABEL"; do
  assert_no_file "$TEST_HOME/Library/LaunchAgents/$label.plist"
done
[[ "$(count_nm_manifests)" == "0" ]] || fail "default run left native-messaging manifests"
assert_no_file "$SUPPORT_DIR/Extension"
assert_no_file "$SUPPORT_DIR/run"
assert_no_file "$SUPPORT_DIR/vpngate"
assert_no_file "$SUPPORT_DIR/.Extension-staging-123"
assert_no_file "$TEST_HOME/Library/Caches/Saetgil"
assert_no_file "$LEGACY_SUPPORT_DIR"
assert_file "$SUPPORT_DIR/config.json"
assert_file "$TEST_HOME/Library/Logs/Saetgil/saetgild.log"
assert_file "$TEST_HOME/Library/Logs/FreeDNS/freednsd.log"
assert_contains "$LOG_DIR/defaults.log" "delete dev.hyeonm9.saetgil"
assert_contains "$LOG_DIR/pgrep.log" "^-a -u $(id -u) "
assert_contains "$DEFAULT_OUT" "Login Items"

for pairs in "$WATCHDOG_LABEL:$DAEMON_LABEL" "$LEGACY_WATCHDOG_LABEL:$LEGACY_DAEMON_LABEL"; do
  w="${pairs%%:*}"
  d="${pairs##*:}"
  assert_contains "$LOG_DIR/launchctl.log" "bootout gui/[0-9]*/$w"
  assert_contains "$LOG_DIR/launchctl.log" "bootout gui/[0-9]*/$d"
  w_line="$(grep -n "bootout gui/[0-9]*/$w" "$LOG_DIR/launchctl.log" | head -1 | cut -d: -f1)"
  d_line="$(grep -n "bootout gui/[0-9]*/$d" "$LOG_DIR/launchctl.log" | head -1 | cut -d: -f1)"
  (( w_line < d_line )) || fail "$w was not booted out before $d"
done
assert_contains "$LOG_DIR/daemon.log" "saetgild ctl quit"
assert_contains "$LOG_DIR/daemon.log" "freednsd ctl quit"
assert_contains "$LOG_DIR/osascript.log" 'tell application id "dev.hyeonm9.saetgil" to quit'
assert_contains "$LOG_DIR/osascript.log" 'tell application id "dev.hyeonm9.freedns" to quit'
assert_contains "$DEFAULT_OUT" "extensions page"
grep -q '^+ ' "$DEFAULT_OUT" && fail "default run printed '+ ' commands"

# (c) --purge removes config and logs (both Saetgil and legacy FreeDNS).
run_uninstall --purge > "$LOG_DIR/purge.out" 2>&1 || fail "--purge exited non-zero"
assert_no_file "$SUPPORT_DIR"
assert_no_file "$LEGACY_SUPPORT_DIR"
assert_no_file "$TEST_HOME/Library/Logs/Saetgil"
assert_no_file "$TEST_HOME/Library/Logs/FreeDNS"

# (c2) when FreeDNS is a real dir (unmigrated), default run preserves its config.json, --purge removes it.
mkdir -p "$LEGACY_SUPPORT_DIR/Extension" "$LEGACY_SUPPORT_DIR/run"
echo '{"old":true}' > "$LEGACY_SUPPORT_DIR/config.json"
run_uninstall > "$LOG_DIR/legacy_default.out" 2>&1 || fail "legacy real-dir default run failed"
assert_no_file "$LEGACY_SUPPORT_DIR/Extension"
assert_no_file "$LEGACY_SUPPORT_DIR/run"
assert_file "$LEGACY_SUPPORT_DIR/config.json"
run_uninstall --purge > "$LOG_DIR/legacy_purge.out" 2>&1 || fail "legacy real-dir purge failed"
assert_no_file "$LEGACY_SUPPORT_DIR"

# (d) rerun on a clean system succeeds with nothing to do.
RERUN_OUT="$LOG_DIR/rerun.out"
run_uninstall --purge > "$RERUN_OUT" 2>&1 || fail "rerun after purge exited non-zero"
assert_no_file "$SUPPORT_DIR"
assert_no_file "$LEGACY_SUPPORT_DIR"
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
