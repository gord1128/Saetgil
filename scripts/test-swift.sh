#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/freedns-swift-tests.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# Only the pure Foundation/Darwin logic file is compiled: no SwiftUI, AppKit, daemon, or app @main.
swiftc \
  "$ROOT_DIR/macos/FreeDNSApp/AdvancedNetworkInput.swift" \
  "$ROOT_DIR/macos/FreeDNSApp/SupportedBrowsers.swift" \
  "$ROOT_DIR/macos/FreeDNSApp/Models.swift" \
  "$ROOT_DIR/macos/FreeDNSApp/Presentation.swift" \
  "$ROOT_DIR"/macos/Tests/*.swift \
  -o "$TMP_DIR/freedns-swift-tests"

"$TMP_DIR/freedns-swift-tests"
