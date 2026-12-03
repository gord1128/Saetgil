#!/usr/bin/env bash
# Migrates the LaunchAgent plists of a previous /Applications/FreeDNS.app install.
# Source this file, then call:
#   migrate_legacy_launch_agents <home> <new_app_path>
# Every plist whose ProgramArguments.0 points into the legacy bundle is rewritten to
# <new_app_path>/Contents/MacOS/freednsd; other paths are left untouched. Prints the
# number of plists that were changed.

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
    plutil -replace ProgramArguments.0 -string "$new_program" "$plist" || return 1
    changed=$((changed + 1))
  done

  echo "$changed"
}