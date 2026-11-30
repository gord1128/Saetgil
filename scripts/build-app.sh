#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_PATH="${APP_PATH:-/Applications/FreeDNS.app}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      APP_PATH="$2"
      shift 2
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

MACOS_DIR="$APP_PATH/Contents/MacOS"
RES_DIR="$APP_PATH/Contents/Resources"
FONTS_DIR="$RES_DIR/Fonts"
EXT_DIR="$RES_DIR/Extension"

echo "[1/5] Building freedns-core (release)..."
cargo build --release -p freedns-core --manifest-path "$ROOT_DIR/Cargo.toml"

echo "[2/5] Assembling $APP_PATH..."
rm -rf "$APP_PATH"
mkdir -p "$MACOS_DIR" "$FONTS_DIR" "$EXT_DIR"
cp "$ROOT_DIR/target/release/freednsd" "$MACOS_DIR/freednsd"
cp "$ROOT_DIR/macos/Info.plist" "$APP_PATH/Contents/Info.plist"

echo "[3/5] Copying resources (SUIT fonts, Extension, LaunchAgent & NM manifests)..."
cp "$ROOT_DIR"/macos/Resources/Fonts/*.ttf "$FONTS_DIR/"
cp "$ROOT_DIR/macos/Resources/Lucide-LICENSE.txt" "$RES_DIR/"
mkdir -p "$RES_DIR/RefractedGlass"
cp "$ROOT_DIR"/macos/Resources/RefractedGlass/*.png "$RES_DIR/RefractedGlass/"
cp "$ROOT_DIR"/extension/{manifest.json,background.js,popup.html,popup.js} "$EXT_DIR/"
mkdir -p "$EXT_DIR/icons"
cp "$ROOT_DIR"/extension/icons/icon-{16,32,48,128}.png "$EXT_DIR/icons/"
cp "$ROOT_DIR/macos/dev.hyeonm9.freedns.daemon.plist" "$RES_DIR/"
cp "$ROOT_DIR/macos/dev.hyeonm9.freedns.watchdog.plist" "$RES_DIR/"
cp "$ROOT_DIR/macos/dev.hyeonm9.freedns.json" "$RES_DIR/"

echo "[4/5] Compiling SwiftUI menu bar app..."
swiftc -O \
  -parse-as-library \
  -target arm64-apple-macosx26.0 \
  -framework SwiftUI \
  -framework AppKit \
  -framework Security \
  "$ROOT_DIR"/macos/FreeDNSApp/*.swift \
  -o "$MACOS_DIR/FreeDNS"

echo "[5/5] Ad-hoc signing & verifying..."
codesign --force --deep --sign - "$APP_PATH"
codesign --verify --verbose=2 "$APP_PATH"
echo "Built and signed: $APP_PATH"
