#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
INSTALL_SCRIPT="$ROOT_DIR/scripts/install-app.sh"
MIGRATE_LIB="$ROOT_DIR/scripts/lib/migrate.sh"
[[ -f "$INSTALL_SCRIPT" && -f "$MIGRATE_LIB" ]] || { echo "missing install scripts" >&2; exit 1; }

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
  kickstart)
    exit 0
    ;;
  *)
    exit 0
    ;;
esac
EOF

cat > "$STUB_BIN/open" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$STUB_STATE_DIR/open.log"
EOF

cat > "$STUB_BIN/osascript" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF

chmod +x "$STUB_BIN/launchctl" "$STUB_BIN/open" "$STUB_BIN/osascript"
export PATH="$STUB_BIN:$PATH"
export STUB_STATE_DIR

fail() { echo "FAIL: $*" >&2; exit 1; }

make_bundle() {
  local bundle="$1" version="$2" ext_marker="$3" status_rc="${4:-0}"
  rm -rf "$bundle"
  mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources/Extension" "$bundle/Contents/Resources/lib"
  cat > "$bundle/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>dev.hyeonm9.saetgil</string>
  <key>CFBundleShortVersionString</key>
  <string>$version</string>
</dict>
</plist>
EOF
  printf '#!/usr/bin/env bash\nexit 0\n' > "$bundle/Contents/MacOS/Saetgil"
  cat > "$bundle/Contents/MacOS/saetgild" <<EOF
#!/usr/bin/env bash
if [[ "\${1:-}" == "ctl" && "\${2:-}" == "status" ]]; then
  exit $status_rc
fi
exit 0
EOF
  chmod +x "$bundle/Contents/MacOS/Saetgil" "$bundle/Contents/MacOS/saetgild"

  cp "$ROOT_DIR/macos/dev.hyeonm9.saetgil.daemon.plist" "$bundle/Contents/Resources/"
  cp "$ROOT_DIR/macos/dev.hyeonm9.saetgil.watchdog.plist" "$bundle/Contents/Resources/"
  cp "$ROOT_DIR/macos/dev.hyeonm9.saetgil.json" "$bundle/Contents/Resources/"
  cp "$INSTALL_SCRIPT" "$bundle/Contents/Resources/install-app.sh"
  chmod +x "$bundle/Contents/Resources/install-app.sh"
  cp "$MIGRATE_LIB" "$bundle/Contents/Resources/lib/migrate.sh"

  printf '{"name":"Saetgil","version":"%s"}\n' "$version" > "$bundle/Contents/Resources/Extension/manifest.json"
  printf '%s\n' "$ext_marker" > "$bundle/Contents/Resources/Extension/popup.js"
}

# ---- Case 1: Fresh bundled install on a legacy FreeDNS home ----
H1="$ROOT/home1"
APPS1="$ROOT/apps1"
mkdir -p \
  "$H1/Library/LaunchAgents" \
  "$H1/Library/Application Support/FreeDNS/wireguard" \
  "$H1/Library/Logs/FreeDNS" \
  "$H1/Library/Application Support/Google/Chrome/NativeMessagingHosts" \
  "$APPS1/FreeDNS.app/Contents/MacOS"
printf 'wg-secret\n' > "$H1/Library/Application Support/FreeDNS/wireguard/exit.conf"
chmod 600 "$H1/Library/Application Support/FreeDNS/wireguard/exit.conf"
printf 'old-log\n' > "$H1/Library/Logs/FreeDNS/daemon.log"
printf '{"name":"dev.hyeonm9.freedns"}\n' > "$H1/Library/Application Support/Google/Chrome/NativeMessagingHosts/dev.hyeonm9.freedns.json"
cat > "$H1/Library/LaunchAgents/dev.hyeonm9.freedns.daemon.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Label</key><string>dev.hyeonm9.freedns.daemon</string></dict></plist>
EOF
printf 'dev.hyeonm9.freedns.daemon\n' > "$STUB_STATE_DIR/loaded.txt"
: > "$STUB_STATE_DIR/launchctl.log"
: > "$STUB_STATE_DIR/open.log"

SRC1="$ROOT/src1/Saetgil.app"
make_bundle "$SRC1" "1.0.0" "ext-v1" 0

CASE1_OUT="$ROOT/case1.out"
HOME="$H1" APP_PATH="$APPS1/Saetgil.app" SAETGIL_INSTALL_FULL=1 \
  bash "$SRC1/Contents/Resources/install-app.sh" --relaunch "$SRC1" > "$CASE1_OUT"

grep -Fq "[6/6] Stopping the running Saetgil/FreeDNS and installing..." "$CASE1_OUT" || fail "case 1 expected FreeDNS banner"

[[ "$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$APPS1/Saetgil.app/Contents/Info.plist")" == "1.0.0" ]] || fail "case 1 version mismatch"
[[ -L "$H1/Library/Application Support/FreeDNS" ]] || fail "case 1 FreeDNS symlink missing"
[[ "$(cat "$H1/Library/Application Support/Saetgil/wireguard/exit.conf")" == "wg-secret" ]] || fail "case 1 exit.conf lost"
[[ "$(cat "$H1/Library/Application Support/Saetgil/Extension/popup.js")" == "ext-v1" ]] || fail "case 1 Extension not synced"
[[ ! -e "$APPS1/FreeDNS.app" ]] || fail "case 1 legacy FreeDNS.app not removed"
grep -Fxq "$APPS1/Saetgil.app" "$STUB_STATE_DIR/open.log" || fail "case 1 --relaunch did not call open"

# ---- Case 2: Upgrade existing bundle + Extension (and clear stale rollback marker) ----
SRC2="$ROOT/src2/Saetgil.app"
make_bundle "$SRC2" "1.1.0" "ext-v2" 0
: > "$STUB_STATE_DIR/open.log"
mkdir -p "$H1/Library/Caches/Saetgil/Updates"
printf 'stale failure\n' > "$H1/Library/Caches/Saetgil/Updates/install-failed-1.0.5"

CASE2_OUT="$ROOT/case2.out"
HOME="$H1" SAETGIL_INSTALL_FULL=1 \
  bash "$SRC2/Contents/Resources/install-app.sh" --dest "$APPS1/Saetgil.app" --relaunch "$SRC2" > "$CASE2_OUT"

grep -Fq "[6/6] Stopping the running Saetgil and installing..." "$CASE2_OUT" || fail "case 2 expected Saetgil-only banner"
if grep -Fq "FreeDNS" "$CASE2_OUT"; then
  fail "case 2 unexpectedly mentioned FreeDNS"
fi

[[ "$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$APPS1/Saetgil.app/Contents/Info.plist")" == "1.1.0" ]] || fail "case 2 upgrade version mismatch"
[[ "$(cat "$H1/Library/Application Support/Saetgil/Extension/popup.js")" == "ext-v2" ]] || fail "case 2 Extension not updated"
[[ ! -e "$H1/Library/Caches/Saetgil/Updates/install-failed-1.0.5" ]] || fail "case 2 stale rollback marker not cleared"

# ---- Case 3: Failure rollback (new saetgild fails ctl status while daemon was running) ----
H3="$ROOT/home3"
APPS3="$ROOT/apps3"
mkdir -p "$H3/Library/LaunchAgents" "$H3/Library/Application Support/Saetgil/Extension" "$APPS3"
printf 'old-ext\n' > "$H3/Library/Application Support/Saetgil/Extension/popup.js"
printf '{"name":"Saetgil","version":"1.0.0"}\n' > "$H3/Library/Application Support/Saetgil/Extension/manifest.json"
make_bundle "$APPS3/Saetgil.app" "1.0.0" "old-ext" 0
cat > "$H3/Library/LaunchAgents/dev.hyeonm9.saetgil.daemon.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Label</key><string>dev.hyeonm9.saetgil.daemon</string></dict></plist>
EOF
printf 'dev.hyeonm9.saetgil.daemon\n' > "$STUB_STATE_DIR/loaded.txt"

cat > "$STUB_BIN/pgrep" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >> "$STUB_STATE_DIR/case3_pgrep.log"
[[ "\${1:-}" == "-a" && "\${2:-}" == "-u" && -n "\${3:-}" ]] || exit 1
shift 3
if [[ "\$*" == *"saetgild daemon"* && "\${SIMULATE_RUNNING_DAEMON:-0}" == "1" ]]; then
  if [[ ! -f "$STUB_STATE_DIR/daemon_stopped" ]]; then
    echo "99999"
    exit 0
  fi
fi
exit 1
EOF
chmod +x "$STUB_BIN/pgrep"
: > "$STUB_STATE_DIR/case3_pgrep.log"
# Make old saetgild touch daemon_stopped on ctl quit
cat > "$APPS3/Saetgil.app/Contents/MacOS/saetgild" <<EOF
#!/usr/bin/env bash
if [[ "\${1:-}" == "ctl" && "\${2:-}" == "quit" ]]; then
  touch "$STUB_STATE_DIR/daemon_stopped"
  exit 0
fi
exit 0
EOF
chmod +x "$APPS3/Saetgil.app/Contents/MacOS/saetgild"

SRC3_BAD="$ROOT/src3/Saetgil.app"
make_bundle "$SRC3_BAD" "2.0.0" "bad-ext" 1

if HOME="$H3" APP_PATH="$APPS3/Saetgil.app" SAETGIL_INSTALL_FULL=1 SIMULATE_RUNNING_DAEMON=1 \
  bash "$SRC3_BAD/Contents/Resources/install-app.sh" "$SRC3_BAD" >/dev/null 2>&1; then
  fail "case 3 expected install to fail and roll back"
fi
rm -f "$STUB_BIN/pgrep"

[[ "$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$APPS3/Saetgil.app/Contents/Info.plist")" == "1.0.0" ]] || fail "case 3 bundle not rolled back"
[[ "$(cat "$H3/Library/Application Support/Saetgil/Extension/popup.js")" == "old-ext" ]] || fail "case 3 Extension not rolled back"
MARKER3="$H3/Library/Caches/Saetgil/Updates/install-failed-2.0.0"
[[ -s "$MARKER3" ]] || fail "case 3 missing rollback marker"
[[ "$(wc -l < "$MARKER3" | tr -d ' ')" == "1" ]] || fail "case 3 rollback marker must be one line"
grep -q 'ctl status' "$MARKER3" || fail "case 3 unexpected rollback marker reason: $(cat "$MARKER3")"
grep -q -- "-a -u $(id -u) -f" "$STUB_STATE_DIR/case3_pgrep.log" || fail "case 3 pgrep not scoped to uid"

# ---- Case 4: Non-live sandbox mode does not touch HOME or launchctl ----
H4="$ROOT/home4"
APPS4="$ROOT/apps4"
mkdir -p "$H4" "$APPS4"
: > "$STUB_STATE_DIR/launchctl.log"

HOME="$H4" APP_PATH="$APPS4/Saetgil.app" bash "$INSTALL_SCRIPT" "$SRC2"
[[ "$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$APPS4/Saetgil.app/Contents/Info.plist")" == "1.1.0" ]] || fail "case 4 bundle missing"
[[ ! -e "$H4/Library" ]] || fail "case 4 touched HOME/Library"
[[ ! -s "$STUB_STATE_DIR/launchctl.log" ]] || fail "case 4 called launchctl"

# ---- Case 5: Failure after the app was stopped (app relaunched) ----
H5="$ROOT/home5"
APPS5="$ROOT/apps5"
STUB_BIN_5="$ROOT/bin5"
mkdir -p "$H5/Library/Application Support/Saetgil" "$APPS5" "$STUB_BIN_5"
make_bundle "$APPS5/Saetgil.app" "1.0.0" "ext-v1" 0
SRC5="$ROOT/src5/Saetgil.app"
make_bundle "$SRC5" "2.0.0" "ext-v2" 0

cat > "$STUB_BIN_5/osascript" <<EOF
#!/usr/bin/env bash
touch "$STUB_STATE_DIR/case5_app_stopped"
exit 0
EOF
cat > "$STUB_BIN_5/pgrep" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >> "$STUB_STATE_DIR/case5_pgrep.log"
[[ "\${1:-}" == "-a" && "\${2:-}" == "-u" && "\${3:-}" == "$(id -u)" ]] || exit 1
shift 3
if [[ "\${1:-}" != "-f" ]]; then
  exit 1
fi
pat="\${2:-}"
if [[ "\$pat" == ^*/Contents/MacOS/Saetgil'( |$)' ]]; then
  if [[ ! -f "$STUB_STATE_DIR/case5_app_stopped" ]]; then
    echo "11111"
    exit 0
  fi
  exit 1
fi
if [[ "\$pat" == ^*/Contents/MacOS/saetgild' daemon( |$)' ]]; then
  echo "22222"
  exit 0
fi
exit 1
EOF
cat > "$STUB_BIN_5/pkill" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >> "$STUB_STATE_DIR/case5_pkill.log"
exit 0
EOF
cat > "$STUB_BIN_5/sleep" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
chmod +x "$STUB_BIN_5"/*
: > "$STUB_STATE_DIR/open.log"
: > "$STUB_STATE_DIR/case5_pgrep.log"
: > "$STUB_STATE_DIR/case5_pkill.log"

if PATH="$STUB_BIN_5:$PATH" HOME="$H5" APP_PATH="$APPS5/Saetgil.app" SAETGIL_INSTALL_FULL=1 \
  bash "$SRC5/Contents/Resources/install-app.sh" "$SRC5" >/dev/null 2>&1; then
  fail "case 5 expected install to fail when daemon did not stop"
fi
[[ "$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$APPS5/Saetgil.app/Contents/Info.plist")" == "1.0.0" ]] || fail "case 5 bundle lost or overwritten"
grep -Fxq "$APPS5/Saetgil.app" "$STUB_STATE_DIR/open.log" || fail "case 5 did not relaunch stopped app"
MARKER5="$H5/Library/Caches/Saetgil/Updates/install-failed-2.0.0"
[[ -s "$MARKER5" ]] || fail "case 5 missing rollback marker"
[[ "$(wc -l < "$MARKER5" | tr -d ' ')" == "1" ]] || fail "case 5 rollback marker must be one line"
grep -q -- "-TERM -a -u $(id -u) -f" "$STUB_STATE_DIR/case5_pkill.log" || fail "case 5 pkill missing -TERM -a -u uid -f"

# ---- Case 6: Failure of backup mv (nothing lost, app relaunched) ----
H6="$ROOT/home6"
APPS6="$ROOT/apps6"
STUB_BIN_6="$ROOT/bin6"
mkdir -p "$H6/Library/Application Support/Saetgil" "$APPS6" "$STUB_BIN_6"
make_bundle "$APPS6/Saetgil.app" "1.0.0" "ext-v1" 0
SRC6="$ROOT/src6/Saetgil.app"
make_bundle "$SRC6" "2.0.0" "ext-v2" 0

cat > "$STUB_BIN_6/osascript" <<EOF
#!/usr/bin/env bash
touch "$STUB_STATE_DIR/case6_app_stopped"
exit 0
EOF
cat > "$STUB_BIN_6/pgrep" <<EOF
#!/usr/bin/env bash
[[ "\${1:-}" == "-a" && "\${2:-}" == "-u" && "\${3:-}" == "$(id -u)" ]] || exit 1
shift 3
if [[ "\${1:-}" == "-f" && "\${2:-}" == ^*/Contents/MacOS/Saetgil'( |$)' ]]; then
  if [[ ! -f "$STUB_STATE_DIR/case6_app_stopped" ]]; then
    echo "33333"
    exit 0
  fi
fi
exit 1
EOF
cat > "$STUB_BIN_6/mv" <<'EOF'
#!/usr/bin/env bash
exit 1
EOF
chmod +x "$STUB_BIN_6"/*
: > "$STUB_STATE_DIR/open.log"

if PATH="$STUB_BIN_6:$PATH" HOME="$H6" APP_PATH="$APPS6/Saetgil.app" SAETGIL_INSTALL_FULL=1 \
  bash "$SRC6/Contents/Resources/install-app.sh" "$SRC6" >/dev/null 2>&1; then
  fail "case 6 expected install to fail on backup mv"
fi
[[ "$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$APPS6/Saetgil.app/Contents/Info.plist")" == "1.0.0" ]] || fail "case 6 original bundle lost"
grep -Fxq "$APPS6/Saetgil.app" "$STUB_STATE_DIR/open.log" || fail "case 6 did not relaunch stopped app"
MARKER6="$H6/Library/Caches/Saetgil/Updates/install-failed-2.0.0"
[[ -s "$MARKER6" ]] || fail "case 6 missing rollback marker"
[[ "$(wc -l < "$MARKER6" | tr -d ' ')" == "1" ]] || fail "case 6 rollback marker must be one line"

# ---- Case 7: In-app update: the installer is a child of the app it must stop ----
# BSD pgrep/pkill skip their own ancestors unless given -a; without it the running app is never
# found, never stopped, and keeps running the replaced binary.
H7="$ROOT/home7"
APPS7="$ROOT/apps7"
mkdir -p "$H7/Library/Application Support" "$APPS7"
make_bundle "$APPS7/Saetgil.app" "1.0.0" "ext-v1" 0
SRC7="$ROOT/src7/Saetgil.app"
make_bundle "$SRC7" "2.0.0" "ext-v2" 0
APP7_BIN="$APPS7/Saetgil.app/Contents/MacOS/Saetgil"
LOG7="$ROOT/case7.log"
: > "$STUB_STATE_DIR/open.log"
# perl renames itself to the app's executable path, then runs the installer as its child.
HOME="$H7" SAETGIL_INSTALL_FULL=1 perl -e '$0 = shift; system(@ARGV); sleep 30' "$APP7_BIN" \
  bash "$SRC7/Contents/Resources/install-app.sh" --dest "$APPS7/Saetgil.app" --relaunch "$SRC7" \
  > "$LOG7" 2>&1 &
APP7_PID=$!
for _ in $(seq 1 150); do
  grep -q "Relaunching" "$LOG7" && break
  sleep 0.1
done
grep -q "Relaunching" "$LOG7" || { kill "$APP7_PID" 2>/dev/null || true; fail "case 7 installer did not finish"; }
if kill -0 "$APP7_PID" 2>/dev/null; then
  kill "$APP7_PID" 2>/dev/null || true
  fail "case 7 installer did not stop the app that launched it"
fi
wait "$APP7_PID" 2>/dev/null || true
[[ "$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$APPS7/Saetgil.app/Contents/Info.plist")" == "2.0.0" ]] || fail "case 7 bundle not updated"

# ---- Case 8: agents loaded at login are pinned to the old binary's code hash ----
# launchd kills a replaced ad-hoc binary until the agent is loaded again, so a kickstart alone never
# brings the daemon up. The rollback must load the old binary's agents again for the same reason.
STUB_BIN_8="$ROOT/bin8"
mkdir -p "$STUB_BIN_8"
cat > "$STUB_BIN_8/launchctl" <<'EOF'
#!/usr/bin/env bash
# up-<label> holds the version of the installed binary the agent runs; loaded.txt lists agents.
version() { /usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$CASE8_APP/Contents/Info.plist"; }
"$STUB_STATE_DIR/../bin/launchctl" "$@" || exit $?
case "$1" in
  bootout) rm -f "$STUB_STATE_DIR/up-${2##*/}" "$STUB_STATE_DIR/pin-${2##*/}" ;;
  bootstrap) label="$(basename "$3" .plist)"; version > "$STUB_STATE_DIR/up-$label"; version > "$STUB_STATE_DIR/pin-$label" ;;
  kickstart)
    label="${3##*/}"
    rm -f "$STUB_STATE_DIR/up-$label"
    [[ "$(cat "$STUB_STATE_DIR/pin-$label")" != "$(version)" ]] || version > "$STUB_STATE_DIR/up-$label"
    ;;
esac
EOF
cat > "$STUB_BIN_8/pgrep" <<'EOF'
#!/usr/bin/env bash
[[ "$*" == *"saetgild daemon"* && ! -f "$STUB_STATE_DIR/case8_stopped" ]]
EOF
printf '#!/usr/bin/env bash\nexit 0\n' > "$STUB_BIN_8/pkill"
chmod +x "$STUB_BIN_8"/*

# $1: version whose daemon never answers ("" for none). Leaves the outcome in $APPS8 and up-*.
run_case8() {
  local broken="$1" label
  H8="$ROOT/home8${broken:+-broken}"
  APPS8="$ROOT/apps8${broken:+-broken}"
  mkdir -p "$H8/Library/LaunchAgents" "$APPS8"
  rm -f "$STUB_STATE_DIR/case8_stopped"
  : > "$STUB_STATE_DIR/loaded.txt"
  make_bundle "$APPS8/Saetgil.app" "1.0.0" "ext-v1" 0
  make_bundle "$ROOT/src8/Saetgil.app" "2.0.0" "ext-v2" 0
  for bundle in "$APPS8/Saetgil.app" "$ROOT/src8/Saetgil.app"; do
    cat > "$bundle/Contents/MacOS/saetgild" <<EOF
#!/usr/bin/env bash
case "\$*" in
  "ctl quit") touch "$STUB_STATE_DIR/case8_stopped" ;;
  "ctl status") v="\$(cat "$STUB_STATE_DIR/up-dev.hyeonm9.saetgil.daemon")" && [[ "\$v" != "$broken" ]] ;;
esac
EOF
  done
  for label in dev.hyeonm9.saetgil.daemon dev.hyeonm9.saetgil.watchdog; do
    cp "$ROOT_DIR/macos/$label.plist" "$H8/Library/LaunchAgents/"
    printf '%s\n' "$label" >> "$STUB_STATE_DIR/loaded.txt"
    echo "1.0.0" | tee "$STUB_STATE_DIR/up-$label" > "$STUB_STATE_DIR/pin-$label"
  done
  PATH="$STUB_BIN_8:$PATH" CASE8_APP="$APPS8/Saetgil.app" HOME="$H8" SAETGIL_INSTALL_FULL=1 \
    bash "$ROOT/src8/Saetgil.app/Contents/Resources/install-app.sh" --dest "$APPS8/Saetgil.app" \
    "$ROOT/src8/Saetgil.app" > "$ROOT/case8.log" 2>&1
}
expect_case8() {
  local version="$1" label
  [[ "$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$APPS8/Saetgil.app/Contents/Info.plist")" == "$version" ]] || fail "case 8 expected $version installed"
  for label in dev.hyeonm9.saetgil.daemon dev.hyeonm9.saetgil.watchdog; do
    [[ "$(cat "$STUB_STATE_DIR/up-$label" 2>/dev/null)" == "$version" ]] || fail "case 8 $label is not running $version"
  done
}
run_case8 "" || { cat "$ROOT/case8.log" >&2; fail "case 8 update over pinned agents failed"; }
expect_case8 "2.0.0"
if run_case8 "2.0.0"; then
  fail "case 8 expected a silent daemon to roll back"
fi
expect_case8 "1.0.0"

echo "All install-app tests passed."
