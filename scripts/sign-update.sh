#!/usr/bin/env bash
# Builds and runs scripts/sign-update/main.swift; see it for the commands.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/saetgil-sign-update.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

swiftc \
  "$ROOT_DIR/scripts/sign-update/main.swift" \
  "$ROOT_DIR/macos/SaetgilApp/UpdateLogic.swift" \
  -o "$TMP_DIR/sign-update"

"$TMP_DIR/sign-update" "$@"
