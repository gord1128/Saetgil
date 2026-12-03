#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
LIB="$SCRIPT_DIR/../lib/migrate.sh"
[[ -f "$LIB" ]] || { echo "missing $LIB" >&2; exit 1; }

ROOT="$(mktemp -d)"
cleanup() { rm -rf "$ROOT"; }
trap cleanup EXIT

STUB_BIN="$ROOT/bin"
STUB_STATE_DIR="$ROOT/stub_state"
mkdir -p "$STUB_BIN" "$STUB_STATE_DIR"

cat > "$STUB_BIN/launchctl" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "$STUB_STATE_DIR/launchctl.log"
cmd="${1:-}"
loaded_file="$STUB_STATE_DIR/loaded.txt"
touch "$loaded_file"
case "$cmd" in
  print)
    target="${2:-}"
    label="${target##*/}"
    grep -Fxq "$label" "$loaded_file"
    ;;
  bootout)
    target="${2:-}"
    label="${target##*/}"
    tmp="$(mktemp)"
    grep -Fxv "$label" "$loaded_file" > "$tmp" || true
    mv "$tmp" "$loaded_file"
    exit 0
    ;;
  bootstrap)
    plist="${3:-}"
    label="$(/usr/bin/plutil -extract Label raw -o - "$plist")"
    if ! grep -Fxq "$label" "$loaded_file"; then
      printf '%s\n' "$label" >> "$loaded_file"
    fi
    exit 0
    ;;
  *)
    exit 0
    ;;
esac
EOF
chmod +x "$STUB_BIN/launchctl"

export PATH="$STUB_BIN:$PATH"
export STUB_STATE_DIR

fail() { echo "FAIL: $*" >&2; exit 1; }
assert_file() { [[ -e "$1" && ! -L "$1" ]] || fail "expected real file/dir to exist: $1"; }
assert_dir() { [[ -d "$1" && ! -L "$1" ]] || fail "expected real directory: $1"; }
assert_no_file() { [[ ! -e "$1" && ! -L "$1" ]] || fail "expected path to be absent: $1"; }
assert_symlink() {
  local path="$1" target="$2" actual
  [[ -L "$path" ]] || fail "expected symlink: $path"
  actual="$(readlink "$path")"
  [[ "$actual" == "$target" ]] || fail "symlink $path -> '$actual', expected '$target'"
}
assert_mode() {
  local path="$1" expected="$2" actual
  actual="$(stat -f '%Lp' "$path")"
  [[ "$actual" == "$expected" ]] || fail "mode of $path is $actual, expected $expected"
}
assert_plist_program() {
  local plist="$1" expected="$2" actual
  actual="$(/usr/bin/plutil -extract ProgramArguments.0 raw -o - "$plist")"
  [[ "$actual" == "$expected" ]] || fail "$plist ProgramArguments[0] is '$actual', expected '$expected'"
}
assert_plist_logs() {
  local plist="$1" expected_log="$2" out err
  out="$(/usr/bin/plutil -extract StandardOutPath raw -o - "$plist")"
  err="$(/usr/bin/plutil -extract StandardErrorPath raw -o - "$plist")"
  [[ "$out" == "$expected_log" ]] || fail "$plist StandardOutPath is '$out', expected '$expected_log'"
  [[ "$err" == "$expected_log" ]] || fail "$plist StandardErrorPath is '$err', expected '$expected_log'"
}
assert_json_field() {
  local json_file="$1" key="$2" expected="$3" actual
  actual="$(/usr/bin/plutil -extract "$key" raw -o - "$json_file")"
  [[ "$actual" == "$expected" ]] || fail "$json_file .$key is '$actual', expected '$expected'"
}
assert_loaded() {
  local label="$1"
  grep -Fxq "$label" "$STUB_STATE_DIR/loaded.txt" || fail "expected label loaded: $label"
}
assert_not_loaded() {
  local label="$1"
  if grep -Fxq "$label" "$STUB_STATE_DIR/loaded.txt"; then
    fail "expected label not loaded: $label"
  fi
}

snapshot_tree() {
  local dir="$1"
  (
    cd "$dir"
    find . -print | LC_ALL=C sort | while IFS= read -r p; do
      if [[ -L "$p" ]]; then
        printf 'L %s -> %s\n' "$p" "$(readlink "$p")"
      elif [[ -d "$p" ]]; then
        printf 'D %s %s\n' "$p" "$(stat -f '%Lp' "$p")"
      elif [[ -f "$p" ]]; then
        printf 'F %s %s %s\n' "$p" "$(stat -f '%Lp' "$p")" "$(shasum -a 256 "$p" | awk '{print $1}')"
      fi
    done
  )
}

write_old_plist() {
  local plist="$1" label="$2" program="$3" subcmd="$4"
  cat > "$plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>$label</string>
    <key>ProgramArguments</key>
    <array>
        <string>$program</string>
        <string>$subcmd</string>
    </array>
</dict>
</plist>
EOF
}

build_fake_app() {
  local app="$1"
  mkdir -p "$app/Contents/Resources" "$app/Contents/MacOS"
  cat > "$app/Contents/Resources/dev.hyeonm9.saetgil.daemon.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>dev.hyeonm9.saetgil.daemon</string>
    <key>ProgramArguments</key>
    <array>
        <string>/Applications/Saetgil.app/Contents/MacOS/saetgild</string>
        <string>daemon</string>
    </array>
    <key>ProcessType</key>
    <string>Standard</string>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
</dict>
</plist>
EOF
  cat > "$app/Contents/Resources/dev.hyeonm9.saetgil.watchdog.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>dev.hyeonm9.saetgil.watchdog</string>
    <key>ProgramArguments</key>
    <array>
        <string>/Applications/Saetgil.app/Contents/MacOS/saetgild</string>
        <string>watchdog</string>
        <string>--interval-ms</string>
        <string>2000</string>
        <string>--timeout-ms</string>
        <string>2000</string>
        <string>--max-failures</string>
        <string>2</string>
        <string>--kickstart-label</string>
        <string>dev.hyeonm9.saetgil.daemon</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
</dict>
</plist>
EOF
  cat > "$app/Contents/Resources/dev.hyeonm9.saetgil.json" <<'EOF'
{
  "name": "dev.hyeonm9.saetgil",
  "description": "Saetgil Native Messaging Host",
  "path": "/Applications/Saetgil.app/Contents/MacOS/saetgild",
  "type": "stdio",
  "allowed_origins": [
    "chrome-extension://ifilhpkeceknadgajjlnfppdbjpjpdmh/"
  ]
}
EOF
}

# shellcheck source=../lib/migrate.sh
source "$LIB"

NEW_APP="$ROOT/Applications/Saetgil.app"
NEW_PROGRAM="$NEW_APP/Contents/MacOS/saetgild"
build_fake_app "$NEW_APP"

OLD_DAEMON_LABEL="dev.hyeonm9.freedns.daemon"
OLD_WATCHDOG_LABEL="dev.hyeonm9.freedns.watchdog"
NEW_DAEMON_LABEL="dev.hyeonm9.saetgil.daemon"
NEW_WATCHDOG_LABEL="dev.hyeonm9.saetgil.watchdog"

# ---- Case (a): old layout -> new layout ----
TEST_HOME="$ROOT/home_a"
mkdir -p \
  "$TEST_HOME/Library/LaunchAgents" \
  "$TEST_HOME/Library/Application Support/FreeDNS/wireguard" \
  "$TEST_HOME/Library/Logs/FreeDNS" \
  "$TEST_HOME/Library/Application Support/Google/Chrome/NativeMessagingHosts" \
  "$TEST_HOME/Library/Application Support/Aside/NativeMessagingHosts" \
  "$TEST_HOME/Library/Application Support/Chromium/NativeMessagingHosts"

chmod 700 "$TEST_HOME/Library/Application Support/FreeDNS/wireguard"
printf '[Interface]\nPrivateKey = secret-wg-key\n' > "$TEST_HOME/Library/Application Support/FreeDNS/wireguard/exit.conf"
chmod 600 "$TEST_HOME/Library/Application Support/FreeDNS/wireguard/exit.conf"
printf '{"auto_recover":true}\n' > "$TEST_HOME/Library/Application Support/FreeDNS/config.json"
printf 'old daemon log line\n' > "$TEST_HOME/Library/Logs/FreeDNS/daemon.log"

write_old_plist "$TEST_HOME/Library/LaunchAgents/$OLD_DAEMON_LABEL.plist" "$OLD_DAEMON_LABEL" "/Applications/FreeDNS.app/Contents/MacOS/freednsd" "daemon"
write_old_plist "$TEST_HOME/Library/LaunchAgents/$OLD_WATCHDOG_LABEL.plist" "$OLD_WATCHDOG_LABEL" "/Applications/FreeDNS.app/Contents/MacOS/freednsd" "watchdog"
printf '%s\n%s\n' "$OLD_DAEMON_LABEL" "$OLD_WATCHDOG_LABEL" > "$STUB_STATE_DIR/loaded.txt"
: > "$STUB_STATE_DIR/launchctl.log"

for base in "Google/Chrome" "Aside"; do
  cat > "$TEST_HOME/Library/Application Support/$base/NativeMessagingHosts/dev.hyeonm9.freedns.json" <<'EOF'
{
  "name": "dev.hyeonm9.freedns",
  "description": "FreeDNS Native Messaging Host",
  "path": "/Applications/FreeDNS.app/Contents/MacOS/freednsd",
  "type": "stdio",
  "allowed_origins": [
    "chrome-extension://ifilhpkeceknadgajjlnfppdbjpjpdmh/"
  ]
}
EOF
done

PRE_A_SNAPSHOT="$(snapshot_tree "$TEST_HOME")"

STATE_FILE="$(migrate_install "$TEST_HOME" "$NEW_APP")"
[[ -f "$STATE_FILE" ]] || fail "migrate_install did not print a valid state file path: '$STATE_FILE'"

NEW_DATA="$TEST_HOME/Library/Application Support/Saetgil"
OLD_DATA="$TEST_HOME/Library/Application Support/FreeDNS"
assert_dir "$NEW_DATA"
assert_file "$NEW_DATA/wireguard/exit.conf"
assert_mode "$NEW_DATA/wireguard/exit.conf" "600"
[[ "$(cat "$NEW_DATA/wireguard/exit.conf")" == $'[Interface]\nPrivateKey = secret-wg-key' ]] || fail "exit.conf bytes changed"
[[ "$(cat "$NEW_DATA/config.json")" == '{"auto_recover":true}' ]] || fail "config.json bytes changed"
assert_symlink "$OLD_DATA" "Saetgil"
[[ "$(cat "$OLD_DATA/wireguard/exit.conf")" == $'[Interface]\nPrivateKey = secret-wg-key' ]] || fail "exit.conf unreachable through FreeDNS symlink"

NEW_LOGS="$TEST_HOME/Library/Logs/Saetgil"
OLD_LOGS="$TEST_HOME/Library/Logs/FreeDNS"
assert_dir "$NEW_LOGS"
assert_file "$NEW_LOGS/daemon.log"
[[ "$(cat "$NEW_LOGS/daemon.log")" == "old daemon log line" ]] || fail "daemon.log bytes changed"
assert_no_file "$OLD_LOGS"

assert_no_file "$TEST_HOME/Library/LaunchAgents/$OLD_DAEMON_LABEL.plist"
assert_no_file "$TEST_HOME/Library/LaunchAgents/$OLD_WATCHDOG_LABEL.plist"
assert_file "$TEST_HOME/Library/LaunchAgents/$NEW_DAEMON_LABEL.plist"
assert_file "$TEST_HOME/Library/LaunchAgents/$NEW_WATCHDOG_LABEL.plist"
assert_plist_program "$TEST_HOME/Library/LaunchAgents/$NEW_DAEMON_LABEL.plist" "$NEW_PROGRAM"
assert_plist_program "$TEST_HOME/Library/LaunchAgents/$NEW_WATCHDOG_LABEL.plist" "$NEW_PROGRAM"
assert_plist_logs "$TEST_HOME/Library/LaunchAgents/$NEW_DAEMON_LABEL.plist" "$NEW_LOGS/daemon.log"
assert_plist_logs "$TEST_HOME/Library/LaunchAgents/$NEW_WATCHDOG_LABEL.plist" "$NEW_LOGS/watchdog.log"

assert_not_loaded "$OLD_DAEMON_LABEL"
assert_not_loaded "$OLD_WATCHDOG_LABEL"
assert_loaded "$NEW_DAEMON_LABEL"
assert_loaded "$NEW_WATCHDOG_LABEL"

WD_BOOTOUT_LINE="$(grep -n "bootout gui/[0-9]*/$OLD_WATCHDOG_LABEL" "$STUB_STATE_DIR/launchctl.log" | head -1 | cut -d: -f1)"
DM_BOOTOUT_LINE="$(grep -n "bootout gui/[0-9]*/$OLD_DAEMON_LABEL" "$STUB_STATE_DIR/launchctl.log" | head -1 | cut -d: -f1)"
[[ -n "$WD_BOOTOUT_LINE" && -n "$DM_BOOTOUT_LINE" ]] || fail "expected old bootouts in launchctl.log"
(( WD_BOOTOUT_LINE < DM_BOOTOUT_LINE )) || fail "watchdog must bootout before daemon"

for base in "Google/Chrome" "Aside"; do
  nm_dir="$TEST_HOME/Library/Application Support/$base/NativeMessagingHosts"
  assert_file "$nm_dir/dev.hyeonm9.saetgil.json"
  assert_file "$nm_dir/dev.hyeonm9.freedns.json"
  assert_json_field "$nm_dir/dev.hyeonm9.saetgil.json" "name" "dev.hyeonm9.saetgil"
  assert_json_field "$nm_dir/dev.hyeonm9.saetgil.json" "path" "$NEW_PROGRAM"
  assert_json_field "$nm_dir/dev.hyeonm9.freedns.json" "name" "dev.hyeonm9.freedns"
  assert_json_field "$nm_dir/dev.hyeonm9.freedns.json" "path" "$NEW_PROGRAM"
done
assert_no_file "$TEST_HOME/Library/Application Support/Chromium/NativeMessagingHosts/dev.hyeonm9.saetgil.json"
assert_no_file "$TEST_HOME/Library/Application Support/Chromium/NativeMessagingHosts/dev.hyeonm9.freedns.json"

# ---- Case (b): second run on already-migrated home changes nothing ----
BEFORE_B_LS="$(ls -lR "$TEST_HOME")"
BEFORE_B_SNAP="$(snapshot_tree "$TEST_HOME")"
LOG_LINES_BEFORE_B="$(wc -l < "$STUB_STATE_DIR/launchctl.log" | tr -d ' ')"

STATE_FILE_2="$(migrate_install "$TEST_HOME" "$NEW_APP")"
AFTER_B_LS="$(ls -lR "$TEST_HOME")"
AFTER_B_SNAP="$(snapshot_tree "$TEST_HOME")"
[[ "$BEFORE_B_LS" == "$AFTER_B_LS" ]] || fail "second run changed directory listing"
[[ "$BEFORE_B_SNAP" == "$AFTER_B_SNAP" ]] || fail "second run changed filesystem snapshot"
[[ ! -e "$NEW_DATA/Saetgil" ]] || fail "second run created nested Saetgil/Saetgil"
if tail -n +"$((LOG_LINES_BEFORE_B + 1))" "$STUB_STATE_DIR/launchctl.log" | grep -qE '^(bootout|bootstrap) '; then
  fail "second run called bootout or bootstrap"
fi
cleanup_migration_state "$STATE_FILE_2"

# ---- Case (d): rollback_migration after (a) restores exact original tree ----
rollback_migration "$STATE_FILE"

POST_ROLLBACK_SNAPSHOT="$(snapshot_tree "$TEST_HOME")"
[[ "$POST_ROLLBACK_SNAPSHOT" == "$PRE_A_SNAPSHOT" ]] || {
  diff -u <(printf '%s\n' "$PRE_A_SNAPSHOT") <(printf '%s\n' "$POST_ROLLBACK_SNAPSHOT") >&2 || true
  fail "rollback_migration did not restore exact original tree"
}
assert_dir "$OLD_DATA"
assert_no_file "$NEW_DATA"
assert_dir "$OLD_LOGS"
assert_no_file "$NEW_LOGS"
assert_loaded "$OLD_DAEMON_LABEL"
assert_loaded "$OLD_WATCHDOG_LABEL"
assert_not_loaded "$NEW_DAEMON_LABEL"
assert_not_loaded "$NEW_WATCHDOG_LABEL"

# ---- Case (c): both FreeDNS and Saetgil real folders exist ----
: > "$STUB_STATE_DIR/loaded.txt"
TEST_HOME_C="$ROOT/home_c"
mkdir -p \
  "$TEST_HOME_C/Library/Application Support/FreeDNS" \
  "$TEST_HOME_C/Library/Application Support/Saetgil" \
  "$TEST_HOME_C/Library/Logs/FreeDNS" \
  "$TEST_HOME_C/Library/Logs/Saetgil"
printf 'old data\n' > "$TEST_HOME_C/Library/Application Support/FreeDNS/old.txt"
printf 'new data\n' > "$TEST_HOME_C/Library/Application Support/Saetgil/new.txt"
printf 'old log\n' > "$TEST_HOME_C/Library/Logs/FreeDNS/old.log"
printf 'new log\n' > "$TEST_HOME_C/Library/Logs/Saetgil/new.log"

PRE_C_SNAP="$(snapshot_tree "$TEST_HOME_C")"
STATE_FILE_C="$(migrate_install "$TEST_HOME_C" "$NEW_APP")"
POST_C_SNAP="$(snapshot_tree "$TEST_HOME_C")"
[[ "$PRE_C_SNAP" == "$POST_C_SNAP" ]] || fail "case (c) modified files when both real dirs exist"
assert_dir "$TEST_HOME_C/Library/Application Support/FreeDNS"
assert_dir "$TEST_HOME_C/Library/Application Support/Saetgil"
assert_dir "$TEST_HOME_C/Library/Logs/FreeDNS"
assert_dir "$TEST_HOME_C/Library/Logs/Saetgil"
cleanup_migration_state "$STATE_FILE_C"

# ---- Case (e): only one old LaunchAgent existed -> installs both new ones, rollback removes both ----
TEST_HOME_E="$ROOT/home_e"
mkdir -p "$TEST_HOME_E/Library/LaunchAgents"
write_old_plist "$TEST_HOME_E/Library/LaunchAgents/$OLD_DAEMON_LABEL.plist" "$OLD_DAEMON_LABEL" "/Applications/FreeDNS.app/Contents/MacOS/freednsd" "daemon"
printf '%s\n' "$OLD_DAEMON_LABEL" > "$STUB_STATE_DIR/loaded.txt"

PRE_E_SNAP="$(snapshot_tree "$TEST_HOME_E")"
STATE_FILE_E="$(migrate_install "$TEST_HOME_E" "$NEW_APP")"
assert_file "$TEST_HOME_E/Library/LaunchAgents/$NEW_DAEMON_LABEL.plist"
assert_file "$TEST_HOME_E/Library/LaunchAgents/$NEW_WATCHDOG_LABEL.plist"
assert_loaded "$NEW_DAEMON_LABEL"
assert_loaded "$NEW_WATCHDOG_LABEL"
assert_not_loaded "$OLD_DAEMON_LABEL"

rollback_migration "$STATE_FILE_E"
POST_E_SNAP="$(snapshot_tree "$TEST_HOME_E")"
[[ "$PRE_E_SNAP" == "$POST_E_SNAP" ]] || fail "case (e) rollback did not restore exact single-agent state"
assert_loaded "$OLD_DAEMON_LABEL"
assert_not_loaded "$OLD_WATCHDOG_LABEL"
assert_not_loaded "$NEW_DAEMON_LABEL"
assert_not_loaded "$NEW_WATCHDOG_LABEL"

# ---- Case (f): mixed machine (old freedns + existing saetgil agent) rollback re-bootstraps saetgil ----
TEST_HOME_F="$ROOT/home_f"
mkdir -p "$TEST_HOME_F/Library/LaunchAgents"
write_old_plist "$TEST_HOME_F/Library/LaunchAgents/$OLD_DAEMON_LABEL.plist" "$OLD_DAEMON_LABEL" "/Applications/FreeDNS.app/Contents/MacOS/freednsd" "daemon"
write_old_plist "$TEST_HOME_F/Library/LaunchAgents/$NEW_DAEMON_LABEL.plist" "$NEW_DAEMON_LABEL" "/Old/Saetgil.app/Contents/MacOS/saetgild" "daemon"
printf '%s\n%s\n' "$OLD_DAEMON_LABEL" "$NEW_DAEMON_LABEL" > "$STUB_STATE_DIR/loaded.txt"

PRE_F_SNAP="$(snapshot_tree "$TEST_HOME_F")"
STATE_FILE_F="$(migrate_install "$TEST_HOME_F" "$NEW_APP")"
assert_plist_program "$TEST_HOME_F/Library/LaunchAgents/$NEW_DAEMON_LABEL.plist" "$NEW_PROGRAM"
assert_plist_program "$TEST_HOME_F/Library/LaunchAgents/$NEW_WATCHDOG_LABEL.plist" "$NEW_PROGRAM"
assert_loaded "$NEW_DAEMON_LABEL"
assert_loaded "$NEW_WATCHDOG_LABEL"
assert_not_loaded "$OLD_DAEMON_LABEL"

rollback_migration "$STATE_FILE_F"
POST_F_SNAP="$(snapshot_tree "$TEST_HOME_F")"
[[ "$PRE_F_SNAP" == "$POST_F_SNAP" ]] || {
  diff -u <(printf '%s\n' "$PRE_F_SNAP") <(printf '%s\n' "$POST_F_SNAP") >&2 || true
  fail "case (f) rollback did not restore mixed-machine state"
}
assert_loaded "$OLD_DAEMON_LABEL"
assert_loaded "$NEW_DAEMON_LABEL"
assert_not_loaded "$NEW_WATCHDOG_LABEL"
assert_not_loaded "$OLD_WATCHDOG_LABEL"

# cleanup_migration_state returns 0 even when dirname is "/"
cleanup_migration_state "/state.env"

echo "All migrate tests passed."
