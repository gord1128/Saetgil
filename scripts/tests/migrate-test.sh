#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
LIB="$SCRIPT_DIR/../lib/migrate-legacy.sh"
[[ -f "$LIB" ]] || { echo "missing $LIB" >&2; exit 1; }

ROOT="$(mktemp -d)"
cleanup() { rm -rf "$ROOT"; }
trap cleanup EXIT

TEST_HOME="$ROOT/home"
LAUNCH_AGENTS="$TEST_HOME/Library/LaunchAgents"
NEW_APP="$ROOT/Applications/Saetgil.app"
NEW_PROGRAM="$NEW_APP/Contents/MacOS/freednsd"
OLD_PREFIX="/Applications/FreeDNS.app"
CUSTOM_PROGRAM="/opt/custom/freednsd"
mkdir -p "$LAUNCH_AGENTS"

DAEMON_LABEL="dev.hyeonm9.freedns.daemon"
WATCHDOG_LABEL="dev.hyeonm9.freedns.watchdog"
CUSTOM_LABEL="dev.hyeonm9.freedns.custom"

fail() { echo "FAIL: $*" >&2; exit 1; }
assert_program() {
  local plist="$1" expected="$2" actual expected_json
  # plutil's JSON serializer escapes '/' as '\/'; unescape so comparison and errors stay readable.
  actual="$(plutil -extract ProgramArguments json -o - "$plist" | sed 's|\\/|/|g')"
  expected_json="[\"$expected\",\"daemon\"]"
  [[ "$actual" == "$expected_json" ]] || fail "$plist ProgramArguments is '$actual', expected '$expected_json'"
}

write_plist() {
  local plist="$1" program="$2"
  cat > "$plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>$(basename "$plist" .plist)</string>
    <key>ProgramArguments</key>
    <array>
        <string>$program</string>
        <string>daemon</string>
    </array>
</dict>
</plist>
EOF
}

DAEMON_PLIST="$LAUNCH_AGENTS/$DAEMON_LABEL.plist"
WATCHDOG_PLIST="$LAUNCH_AGENTS/$WATCHDOG_LABEL.plist"
CUSTOM_PLIST="$LAUNCH_AGENTS/$CUSTOM_LABEL.plist"
write_plist "$DAEMON_PLIST" "$OLD_PREFIX/Contents/MacOS/freednsd"
write_plist "$WATCHDOG_PLIST" "$OLD_PREFIX/Contents/MacOS/freednsd"
write_plist "$CUSTOM_PLIST" "$CUSTOM_PROGRAM"

# The helper is sourced, not executed.
# shellcheck source=../lib/migrate-legacy.sh
source "$LIB"

FIRST_COUNT="$(migrate_legacy_launch_agents "$TEST_HOME" "$NEW_APP")"
[[ "$FIRST_COUNT" == "2" ]] || fail "migrated $FIRST_COUNT plists, expected 2"
assert_program "$DAEMON_PLIST" "$NEW_PROGRAM"
assert_program "$WATCHDOG_PLIST" "$NEW_PROGRAM"
assert_program "$CUSTOM_PLIST" "$CUSTOM_PROGRAM"

# Running it again is a no-op and reports nothing changed.
SECOND_COUNT="$(migrate_legacy_launch_agents "$TEST_HOME" "$NEW_APP")"
[[ "$SECOND_COUNT" == "0" ]] || fail "second run migrated $SECOND_COUNT plists, expected 0"
assert_program "$DAEMON_PLIST" "$NEW_PROGRAM"
assert_program "$WATCHDOG_PLIST" "$NEW_PROGRAM"
assert_program "$CUSTOM_PLIST" "$CUSTOM_PROGRAM"

# Restoring a rolled-back install puts both managed plists back on the legacy bundle.
RESTORE_COUNT="$(restore_legacy_launch_agents "$TEST_HOME" "$NEW_APP" "$OLD_PREFIX")"
[[ "$RESTORE_COUNT" == "2" ]] || fail "restored $RESTORE_COUNT plists, expected 2"
assert_program "$DAEMON_PLIST" "$OLD_PREFIX/Contents/MacOS/freednsd"
assert_program "$WATCHDOG_PLIST" "$OLD_PREFIX/Contents/MacOS/freednsd"
assert_program "$CUSTOM_PLIST" "$CUSTOM_PROGRAM"

# A managed label pointed at a custom build is never rewritten.
write_plist "$DAEMON_PLIST" "$CUSTOM_PROGRAM"
write_plist "$WATCHDOG_PLIST" "$CUSTOM_PROGRAM"
CUSTOM_COUNT="$(migrate_legacy_launch_agents "$TEST_HOME" "$NEW_APP")"
[[ "$CUSTOM_COUNT" == "0" ]] || fail "custom managed paths migrated ($CUSTOM_COUNT plists)"
assert_program "$DAEMON_PLIST" "$CUSTOM_PROGRAM"
assert_program "$WATCHDOG_PLIST" "$CUSTOM_PROGRAM"
assert_program "$CUSTOM_PLIST" "$CUSTOM_PROGRAM"

# Existing browser native-messaging manifests are repointed at the new bundle; missing ones stay absent.
BUNDLED_MANIFEST="$NEW_APP/Contents/Resources/dev.hyeonm9.freedns.json"
mkdir -p "$(dirname "$BUNDLED_MANIFEST")"
echo '{"path": "'"$NEW_PROGRAM"'"}' > "$BUNDLED_MANIFEST"
NM_BASES=("Google/Chrome" "Aside")
for base in "${NM_BASES[@]}"; do
  mkdir -p "$TEST_HOME/Library/Application Support/$base/NativeMessagingHosts"
  echo '{"path": "'"$OLD_PREFIX/Contents/MacOS/freednsd"'"}' \
    > "$TEST_HOME/Library/Application Support/$base/NativeMessagingHosts/dev.hyeonm9.freedns.json"
done
mkdir -p "$TEST_HOME/Library/Application Support/Chromium/NativeMessagingHosts"
NM_COUNT="$(repoint_native_messaging_manifests "$TEST_HOME" "$NEW_APP")"
[[ "$NM_COUNT" == "2" ]] || fail "repointed $NM_COUNT manifests, expected 2"
for base in "${NM_BASES[@]}"; do
  cmp -s "$BUNDLED_MANIFEST" \
    "$TEST_HOME/Library/Application Support/$base/NativeMessagingHosts/dev.hyeonm9.freedns.json" \
    || fail "manifest for $base was not repointed"
done
[[ ! -e "$TEST_HOME/Library/Application Support/Chromium/NativeMessagingHosts/dev.hyeonm9.freedns.json" ]] \
  || fail "repoint created a manifest that did not exist"

echo "All migrate tests passed."