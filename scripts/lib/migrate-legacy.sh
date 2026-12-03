#!/usr/bin/env bash
# Migrates a previous /Applications/FreeDNS.app install to a new app bundle.
# Source this file, then call:
#   migrate_legacy_launch_agents <home> <new_app_path>
#   restore_legacy_launch_agents <home> <new_app_path> <legacy_app_path>
#   repoint_native_messaging_manifests <home> <new_app_path>
# Each function prints the number of files it changed.

# Rewrites the daemon/watchdog plists from the legacy bundle to <new_app_path>/Contents/MacOS/freednsd.
# Other paths are left untouched.
migrate_legacy_launch_agents() {
  local home="$1" new_app_path="$2"
  local legacy_prefix="/Applications/FreeDNS.app/"
  local new_program="${new_app_path%/}/Contents/MacOS/freednsd"
  local label plist current changed=0

  for label in dev.hyeonm9.freedns.daemon dev.hyeonm9.freedns.watchdog; do
    plist="$home/Library/LaunchAgents/$label.plist"
    [[ -e "$plist" ]] || continue
    current="$(plutil -extract ProgramArguments.0 raw -o - "$plist" 2>/dev/null)" || continue
    [[ "$current" == "$legacy_prefix"* ]] || continue
    /usr/libexec/PlistBuddy -c "Set :ProgramArguments:0 \"$new_program\"" "$plist" || return 1
    changed=$((changed + 1))
  done

  echo "$changed"
}

# Reverses migrate_legacy_launch_agents for a rolled-back install: plists that point at
# <new_app_path>/Contents/MacOS/freednsd are rewritten to <legacy_app_path>/Contents/MacOS/freednsd.
# Other paths are left untouched.
restore_legacy_launch_agents() {
  local home="$1" new_app_path="$2" legacy_app_path="$3"
  local new_program="${new_app_path%/}/Contents/MacOS/freednsd"
  local legacy_program="${legacy_app_path%/}/Contents/MacOS/freednsd"
  local label plist current changed=0

  for label in dev.hyeonm9.freedns.daemon dev.hyeonm9.freedns.watchdog; do
    plist="$home/Library/LaunchAgents/$label.plist"
    [[ -e "$plist" ]] || continue
    current="$(plutil -extract ProgramArguments.0 raw -o - "$plist" 2>/dev/null)" || continue
    [[ "$current" == "$new_program" ]] || continue
    /usr/libexec/PlistBuddy -c "Set :ProgramArguments:0 \"$legacy_program\"" "$plist" || return 1
    changed=$((changed + 1))
  done

  echo "$changed"
}

# Replaces every browser native-messaging manifest that already exists with the one bundled in
# <new_app_path>, so the extension keeps reaching the daemon after the legacy bundle is removed.
# Browsers without an installed manifest are skipped.
repoint_native_messaging_manifests() {
  local home="$1" new_app_path="$2"
  local bundled="${new_app_path%/}/Contents/Resources/dev.hyeonm9.freedns.json"
  local changed=0
  local base manifest
  local -a app_support_paths=(
    "Aside"
    "Google/Chrome"
    "BraveSoftware/Brave-Browser"
    "Arc/User Data"
    "Microsoft Edge"
    "Vivaldi"
    "Chromium"
  )

  for base in "${app_support_paths[@]}"; do
    manifest="$home/Library/Application Support/$base/NativeMessagingHosts/dev.hyeonm9.freedns.json"
    [[ -e "$manifest" ]] || continue
    cp "$bundled" "$manifest" || return 1
    changed=$((changed + 1))
  done

  echo "$changed"
}