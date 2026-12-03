#!/usr/bin/env bash
# Migrates a previous FreeDNS install (data, logs, LaunchAgents, NM manifests, legacy app) to Saetgil.
# Source this file, then call:
#   state_file="$(migrate_install <home> <app_path>)"
#   rollback_migration <state_file>
#   cleanup_migration_state <state_file>
# migrate_install is idempotent and prints only the state file path on stdout.

_SAETGIL_EXT_ORIGIN="chrome-extension://ifilhpkeceknadgajjlnfppdbjpjpdmh/"
_SAETGIL_NM_APP_SUPPORT_PATHS=(
  "Aside"
  "Google/Chrome"
  "BraveSoftware/Brave-Browser"
  "Arc/User Data"
  "Microsoft Edge"
  "Vivaldi"
  "Chromium"
)

_saetgil_json_escape() {
  local s="$1"
  s="${s//\\/\\\\}"
  s="${s//\"/\\\"}"
  printf '%s' "$s"
}

_saetgil_render_nm_manifest() {
  local host_name="$1" program_path="$2" description="$3"
  local escaped_path
  escaped_path="$(_saetgil_json_escape "$program_path")"
  cat <<EOF
{
  "name": "$host_name",
  "description": "$description",
  "path": "$escaped_path",
  "type": "stdio",
  "allowed_origins": [
    "$_SAETGIL_EXT_ORIGIN"
  ]
}
EOF
}

_saetgil_plist_set() {
  local plist="$1" key_path="$2" key_type="$3" value="$4"
  /usr/libexec/PlistBuddy -c "Set :$key_path \"$value\"" "$plist" >/dev/null 2>&1 \
    || /usr/libexec/PlistBuddy -c "Add :$key_path $key_type \"$value\"" "$plist" >/dev/null 2>&1
}

_saetgil_bootstrap_with_retry() {
  local uid="$1" plist="$2" attempt
  for attempt in 1 2 3 4 5; do
    if launchctl bootstrap "gui/$uid" "$plist" >/dev/null 2>&1; then
      return 0
    fi
    (( attempt == 5 )) || sleep 0.2
  done
  return 1
}

_saetgil_write_state_env() {
  local state_file="$1" state_dir="$2" home="$3" uid="$4" data_migrated="$5" logs_migrated="$6" logs_dir_created="$7" logs_parent_created="$8"
  {
    printf 'STATE_DIR=%q\n' "$state_dir"
    printf 'HOME_DIR=%q\n' "$home"
    printf 'UID_NUM=%q\n' "$uid"
    printf 'DATA_MIGRATED=%q\n' "$data_migrated"
    printf 'LOGS_MIGRATED=%q\n' "$logs_migrated"
    printf 'LOGS_DIR_CREATED=%q\n' "$logs_dir_created"
    printf 'LOGS_PARENT_CREATED=%q\n' "$logs_parent_created"
  } > "$state_file"
}

migrate_install() {
  local home="${1%/}" app_path="${2%/}"
  local uid new_program agents_dir old_data new_data old_logs new_logs
  local state_dir state_file backup_dir old_plists_tsv new_plists_tsv manifests_tsv
  local data_migrated=0 logs_migrated=0 logs_dir_created=0 logs_parent_created=0 had_old_agent=0

  uid="$(id -u)"
  new_program="$app_path/Contents/MacOS/saetgild"
  agents_dir="$home/Library/LaunchAgents"
  old_data="$home/Library/Application Support/FreeDNS"
  new_data="$home/Library/Application Support/Saetgil"
  old_logs="$home/Library/Logs/FreeDNS"
  new_logs="$home/Library/Logs/Saetgil"

  state_dir="$(mktemp -d "${TMPDIR:-/tmp}/saetgil-migrate.XXXXXX")" || return 1
  state_file="$state_dir/state.env"
  backup_dir="$state_dir/backup"
  old_plists_tsv="$state_dir/old_plists.tsv"
  new_plists_tsv="$state_dir/new_plists.tsv"
  manifests_tsv="$state_dir/manifests.tsv"
  mkdir -p "$backup_dir/LaunchAgents" "$backup_dir/nm"
  : > "$old_plists_tsv"
  : > "$new_plists_tsv"
  : > "$manifests_tsv"

  _saetgil_abort_migration() {
    _saetgil_write_state_env "$state_file" "$state_dir" "$home" "$uid" "$data_migrated" "$logs_migrated" "$logs_dir_created" "$logs_parent_created"
    rollback_migration "$state_file" || true
    return 1
  }

  # 1. Boot out and remove old LaunchAgents (watchdog first so it does not kickstart the old daemon).
  local old_label plist loaded exists backup
  for old_label in dev.hyeonm9.freedns.watchdog dev.hyeonm9.freedns.daemon; do
    plist="$agents_dir/$old_label.plist"
    loaded=0
    exists=0
    launchctl print "gui/$uid/$old_label" >/dev/null 2>&1 && loaded=1 || true
    [[ -e "$plist" ]] && exists=1
    if (( loaded || exists )); then
      had_old_agent=1
    else
      continue
    fi
    if (( loaded )); then
      launchctl bootout "gui/$uid/$old_label" >/dev/null 2>&1 || true
    fi
    backup="-"
    if (( exists )); then
      backup="$backup_dir/LaunchAgents/$old_label.plist"
      cp -p "$plist" "$backup" || { _saetgil_abort_migration; return 1; }
      rm -f "$plist" || { _saetgil_abort_migration; return 1; }
    fi
    printf '%s\t%s\t%s\t%s\n' "$old_label" "$plist" "$backup" "$loaded" >> "$old_plists_tsv"
  done

  # 2. Data folder: move FreeDNS -> Saetgil if Saetgil does not exist, and leave a FreeDNS symlink.
  if [[ -d "$old_data" && ! -L "$old_data" && ! -e "$new_data" && ! -L "$new_data" ]]; then
    mkdir -p "$(dirname "$new_data")" || { _saetgil_abort_migration; return 1; }
    mv "$old_data" "$new_data" || { _saetgil_abort_migration; return 1; }
    data_migrated=1
    ln -s "Saetgil" "$old_data" || { _saetgil_abort_migration; return 1; }
  fi

  # 3. Log folder: move FreeDNS -> Saetgil if Saetgil does not exist (no symlink).
  if [[ -d "$old_logs" && ! -L "$old_logs" && ! -e "$new_logs" && ! -L "$new_logs" ]]; then
    mkdir -p "$(dirname "$new_logs")" || { _saetgil_abort_migration; return 1; }
    mv "$old_logs" "$new_logs" || { _saetgil_abort_migration; return 1; }
    logs_migrated=1
  fi

  # 4. Native messaging manifests: install new manifest and keep/repoint old manifest where a browser already has one.
  local idx=0 base nm_dir old_manifest new_manifest tmp_new tmp_old
  tmp_new="$state_dir/new_manifest.json"
  tmp_old="$state_dir/old_manifest.json"
  _saetgil_render_nm_manifest "dev.hyeonm9.saetgil" "$new_program" "Saetgil Native Messaging Host" > "$tmp_new"
  _saetgil_render_nm_manifest "dev.hyeonm9.freedns" "$new_program" "Saetgil Native Messaging Host" > "$tmp_old"

  for base in "${_SAETGIL_NM_APP_SUPPORT_PATHS[@]}"; do
    idx=$((idx + 1))
    nm_dir="$home/Library/Application Support/$base/NativeMessagingHosts"
    old_manifest="$nm_dir/dev.hyeonm9.freedns.json"
    new_manifest="$nm_dir/dev.hyeonm9.saetgil.json"
    [[ -e "$old_manifest" || -e "$new_manifest" ]] || continue

    if [[ ! -e "$new_manifest" ]]; then
      cp "$tmp_new" "$new_manifest" || { _saetgil_abort_migration; return 1; }
      printf 'CREATED\t%s\t-\n' "$new_manifest" >> "$manifests_tsv"
    elif ! cmp -s "$tmp_new" "$new_manifest"; then
      backup="$backup_dir/nm/${idx}-new.json"
      cp -p "$new_manifest" "$backup" || { _saetgil_abort_migration; return 1; }
      cp "$tmp_new" "$new_manifest" || { _saetgil_abort_migration; return 1; }
      printf 'MODIFIED\t%s\t%s\n' "$new_manifest" "$backup" >> "$manifests_tsv"
    fi

    if [[ -e "$old_manifest" ]] && ! cmp -s "$tmp_old" "$old_manifest"; then
      backup="$backup_dir/nm/${idx}-old.json"
      cp -p "$old_manifest" "$backup" || { _saetgil_abort_migration; return 1; }
      cp "$tmp_old" "$old_manifest" || { _saetgil_abort_migration; return 1; }
      printf 'MODIFIED\t%s\t%s\n' "$old_manifest" "$backup" >> "$manifests_tsv"
    fi
  done
  rm -f "$tmp_new" "$tmp_old"

  # 5. Install and bootstrap new LaunchAgents if either old LaunchAgent existed.
  if (( had_old_agent )); then
    mkdir -p "$agents_dir" || { _saetgil_abort_migration; return 1; }
    if [[ ! -d "$new_logs" ]]; then
      [[ ! -e "$(dirname "$new_logs")" ]] && logs_parent_created=1
      mkdir -p -m 0700 "$new_logs" || { _saetgil_abort_migration; return 1; }
      logs_dir_created=1
    fi
    local new_label template dst tmp_plist log_file action prev_loaded
    for new_label in dev.hyeonm9.saetgil.daemon dev.hyeonm9.saetgil.watchdog; do
      template="$app_path/Contents/Resources/$new_label.plist"
      [[ -f "$template" ]] || { _saetgil_abort_migration; return 1; }
      dst="$agents_dir/$new_label.plist"
      log_file="$new_logs/daemon.log"
      [[ "$new_label" == *.watchdog ]] && log_file="$new_logs/watchdog.log"

      tmp_plist="$state_dir/$new_label.plist.tmp"
      cp "$template" "$tmp_plist" || { _saetgil_abort_migration; return 1; }
      _saetgil_plist_set "$tmp_plist" "ProgramArguments:0" "string" "$new_program" || { _saetgil_abort_migration; return 1; }
      _saetgil_plist_set "$tmp_plist" "StandardOutPath" "string" "$log_file" || { _saetgil_abort_migration; return 1; }
      _saetgil_plist_set "$tmp_plist" "StandardErrorPath" "string" "$log_file" || { _saetgil_abort_migration; return 1; }

      prev_loaded=0
      launchctl print "gui/$uid/$new_label" >/dev/null 2>&1 && prev_loaded=1 || true

      if [[ -e "$dst" ]]; then
        backup="$backup_dir/LaunchAgents/$new_label.plist"
        cp -p "$dst" "$backup" || { _saetgil_abort_migration; return 1; }
        action="MODIFIED"
      else
        backup="-"
        action="CREATED"
      fi

      mv "$tmp_plist" "$dst" || { _saetgil_abort_migration; return 1; }
      printf '%s\t%s\t%s\t%s\t1\t%s\n' "$new_label" "$dst" "$backup" "$action" "$prev_loaded" >> "$new_plists_tsv"
      launchctl bootout "gui/$uid/$new_label" >/dev/null 2>&1 || true
      _saetgil_bootstrap_with_retry "$uid" "$dst" || { _saetgil_abort_migration; return 1; }
    done
  fi

  _saetgil_write_state_env "$state_file" "$state_dir" "$home" "$uid" "$data_migrated" "$logs_migrated" "$logs_dir_created" "$logs_parent_created"
  printf '%s\n' "$state_file"
}

rollback_migration() {
  local state_file="$1"
  [[ -n "$state_file" && -f "$state_file" ]] || return 0

  local STATE_DIR HOME_DIR UID_NUM DATA_MIGRATED LOGS_MIGRATED LOGS_DIR_CREATED LOGS_PARENT_CREATED=0
  # shellcheck disable=SC1090
  source "$state_file"

  local old_plists_tsv="$STATE_DIR/old_plists.tsv"
  local new_plists_tsv="$STATE_DIR/new_plists.tsv"
  local manifests_tsv="$STATE_DIR/manifests.tsv"

  # 1. Undo new LaunchAgents in reverse order (watchdog before daemon).
  if [[ -s "$new_plists_tsv" ]]; then
    local -a new_lines=()
    local line i label dst backup action bootstrapped prev_loaded
    while IFS= read -r line; do
      [[ -n "$line" ]] && new_lines+=("$line")
    done < "$new_plists_tsv"
    if (( ${#new_lines[@]} > 0 )); then
      for (( i=${#new_lines[@]}-1; i>=0; i-- )); do
        IFS=$'\t' read -r label dst backup action bootstrapped prev_loaded <<<"${new_lines[$i]}"
        if [[ "$bootstrapped" == "1" ]]; then
          launchctl bootout "gui/$UID_NUM/$label" >/dev/null 2>&1 || true
        fi
        if [[ "$action" == "CREATED" ]]; then
          rm -f "$dst" || true
        elif [[ "$action" == "MODIFIED" && "$backup" != "-" && -e "$backup" ]]; then
          cp -p "$backup" "$dst" || true
        fi
      done
      for (( i=0; i<${#new_lines[@]}; i++ )); do
        IFS=$'\t' read -r label dst backup action bootstrapped prev_loaded <<<"${new_lines[$i]}"
        if [[ "${prev_loaded:-0}" == "1" && -e "$dst" ]]; then
          _saetgil_bootstrap_with_retry "$UID_NUM" "$dst" || true
        fi
      done
    fi
  fi

  # 2. Undo native messaging manifest edits.
  if [[ -s "$manifests_tsv" ]]; then
    local action target backup
    while IFS=$'\t' read -r action target backup; do
      [[ -n "$action" ]] || continue
      if [[ "$action" == "CREATED" ]]; then
        rm -f "$target" || true
      elif [[ "$action" == "MODIFIED" && "$backup" != "-" && -e "$backup" ]]; then
        cp -p "$backup" "$target" || true
      fi
    done < "$manifests_tsv"
  fi

  # 3. Undo log directory move or creation.
  local old_logs="$HOME_DIR/Library/Logs/FreeDNS"
  local new_logs="$HOME_DIR/Library/Logs/Saetgil"
  if [[ "$LOGS_MIGRATED" == "1" ]]; then
    if [[ -d "$new_logs" && ! -e "$old_logs" ]]; then
      mv "$new_logs" "$old_logs" || true
    fi
  elif [[ "$LOGS_DIR_CREATED" == "1" ]]; then
    rmdir "$new_logs" >/dev/null 2>&1 || true
    if [[ "$LOGS_PARENT_CREATED" == "1" ]]; then
      rmdir "$(dirname "$new_logs")" >/dev/null 2>&1 || true
    fi
  fi

  # 4. Undo data directory move and symlink.
  local old_data="$HOME_DIR/Library/Application Support/FreeDNS"
  local new_data="$HOME_DIR/Library/Application Support/Saetgil"
  if [[ "$DATA_MIGRATED" == "1" ]]; then
    if [[ -L "$old_data" ]]; then
      rm -f "$old_data" || true
    fi
    if [[ -d "$new_data" && ! -e "$old_data" && ! -L "$old_data" ]]; then
      mv "$new_data" "$old_data" || true
    fi
  fi

  # 5. Restore old LaunchAgents (copy plists back first, then bootstrap daemon before watchdog).
  if [[ -s "$old_plists_tsv" ]]; then
    local -a old_lines=()
    local line i label plist backup loaded
    while IFS= read -r line; do
      [[ -n "$line" ]] && old_lines+=("$line")
    done < "$old_plists_tsv"
    if (( ${#old_lines[@]} > 0 )); then
      for line in "${old_lines[@]}"; do
        IFS=$'\t' read -r label plist backup loaded <<<"$line"
        if [[ "$backup" != "-" && -e "$backup" ]]; then
          mkdir -p "$(dirname "$plist")" || true
          cp -p "$backup" "$plist" || true
        fi
      done
      for (( i=${#old_lines[@]}-1; i>=0; i-- )); do
        IFS=$'\t' read -r label plist backup loaded <<<"${old_lines[$i]}"
        if [[ "$loaded" == "1" && -e "$plist" ]]; then
          _saetgil_bootstrap_with_retry "$UID_NUM" "$plist" || true
        fi
      done
    fi
  fi

  rm -rf "$STATE_DIR"
}

cleanup_migration_state() {
  local state_file="${1:-}"
  [[ -n "$state_file" ]] || return 0
  local state_dir
  state_dir="$(dirname "$state_file")"
  if [[ -n "$state_dir" && "$state_dir" != "/" ]]; then
    rm -rf "$state_dir"
  fi
  return 0
}
