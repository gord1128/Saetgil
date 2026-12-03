#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/saetgil-swift-tests.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# Only the pure Foundation/Darwin logic file is compiled: no SwiftUI, AppKit, daemon, or app @main.
swiftc \
  "$ROOT_DIR/macos/SaetgilApp/AppPaths.swift" \
  "$ROOT_DIR/macos/SaetgilApp/AdvancedNetworkInput.swift" \
  "$ROOT_DIR/macos/SaetgilApp/SupportedBrowsers.swift" \
  "$ROOT_DIR/macos/SaetgilApp/Models.swift" \
  "$ROOT_DIR/macos/SaetgilApp/Presentation.swift" \
  "$ROOT_DIR/macos/SaetgilApp/UpdateLogic.swift" \
  "$ROOT_DIR"/macos/Tests/*.swift \
  -o "$TMP_DIR/saetgil-swift-tests"

"$TMP_DIR/saetgil-swift-tests"
