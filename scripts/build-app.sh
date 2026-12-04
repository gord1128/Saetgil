#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DEFAULT_APP_PATH="/Applications/Saetgil.app"
DEFAULT_DIST_PATH="$ROOT_DIR/target/dist/Saetgil.app"
EXPLICIT_APP_PATH=0
if [[ -n "${APP_PATH:-}" ]]; then
  EXPLICIT_APP_PATH=1
fi
APP_PATH="${APP_PATH:-$DEFAULT_APP_PATH}"
NO_INSTALL=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      [[ $# -ge 2 ]] || { echo "Missing argument for --out" >&2; exit 2; }
      APP_PATH="$2"
      EXPLICIT_APP_PATH=1
      shift 2
      ;;
    --no-install)
      NO_INSTALL=1
      shift
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 2
      ;;
  esac
done
APP_PATH="${APP_PATH%/}"

exec 3>&1
if (( NO_INSTALL )); then
  # When --no-install is used (e.g. CI/release), stdout must carry only the built bundle path.
  exec 1>&2
  if (( ! EXPLICIT_APP_PATH )); then
    APP_PATH="$DEFAULT_DIST_PATH"
  fi
fi

VERSION_FILE="$ROOT_DIR/VERSION"
[[ -f "$VERSION_FILE" ]] || { echo "Missing VERSION file at $VERSION_FILE" >&2; exit 1; }
APP_VERSION="$(tr -d '[:space:]' < "$VERSION_FILE")"
[[ -n "$APP_VERSION" ]] || { echo "VERSION file is empty" >&2; exit 1; }
BUILD_NUMBER="$(git -C "$ROOT_DIR" rev-list --count HEAD 2>/dev/null || echo 1)"

DEST_PARENT="$(dirname "$APP_PATH")"
mkdir -p "$DEST_PARENT"
STAGE_ROOT="$DEST_PARENT/.saetgil-staging.$$"
STAGE_PATH="$STAGE_ROOT/$(basename "$APP_PATH")"
cleanup() {
  rm -rf "$STAGE_ROOT"
}
trap cleanup EXIT

MACOS_DIR="$STAGE_PATH/Contents/MacOS"
RES_DIR="$STAGE_PATH/Contents/Resources"
EXT_DIR="$RES_DIR/Extension"

echo "[1/6] Building saetgil-core (release)..."
MACOSX_DEPLOYMENT_TARGET=15.0 cargo build --locked --release -p saetgil-core --manifest-path "$ROOT_DIR/Cargo.toml"

echo "[2/6] Assembling staging bundle..."
rm -rf "$STAGE_ROOT"
mkdir -p "$MACOS_DIR" "$EXT_DIR"
cp "$ROOT_DIR/target/release/saetgild" "$MACOS_DIR/saetgild"
cp "$ROOT_DIR/macos/Info.plist" "$STAGE_PATH/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $APP_VERSION" "$STAGE_PATH/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $BUILD_NUMBER" "$STAGE_PATH/Contents/Info.plist"

echo "[3/6] Copying resources (Extension, MenuBar glyphs, lproj, LaunchAgent, NM & installer)..."
cp "$ROOT_DIR"/extension/{manifest.json,popup.html} "$ROOT_DIR"/extension/*.js "$EXT_DIR/"
python3 - "$EXT_DIR/manifest.json" "$APP_VERSION" <<'PY'
import json, sys
path, version = sys.argv[1], sys.argv[2]
with open(path, "r", encoding="utf-8") as fh:
    data = json.load(fh)
data["version"] = version
with open(path, "w", encoding="utf-8") as fh:
    json.dump(data, fh, indent=2, ensure_ascii=False)
    fh.write("\n")
PY
cp -R "$ROOT_DIR/extension/_locales" "$EXT_DIR/_locales"
mkdir -p "$EXT_DIR/icons"
cp "$ROOT_DIR"/extension/icons/icon-{16,32,48,128}.png "$EXT_DIR/icons/"
# build.json: a hash of the extension's own content (manifest minus the stamped version), so the
# app can tell a browser that still runs an older extension build without flagging every
# app-only update.
python3 - "$EXT_DIR" <<'PY'
import hashlib, json, os, sys
root = sys.argv[1]
digest = hashlib.sha256()
for dirpath, dirnames, filenames in os.walk(root):
    dirnames.sort()
    for name in sorted(filenames):
        path = os.path.join(dirpath, name)
        rel = os.path.relpath(path, root)
        if rel == "build.json":
            continue
        with open(path, "rb") as fh:
            data = fh.read()
        if rel == "manifest.json":
            manifest = json.loads(data)
            manifest.pop("version", None)
            data = json.dumps(manifest, sort_keys=True, ensure_ascii=False).encode("utf-8")
        digest.update(rel.encode("utf-8") + b"\0" + data + b"\0")
with open(os.path.join(root, "build.json"), "w", encoding="utf-8") as fh:
    json.dump({"content_hash": digest.hexdigest()[:16]}, fh)
    fh.write("\n")
PY
mkdir -p "$RES_DIR/MenuBar"
cp "$ROOT_DIR"/macos/Resources/MenuBar/*.pdf "$RES_DIR/MenuBar/"
mkdir -p "$RES_DIR/ko.lproj" "$RES_DIR/en.lproj"
cp "$ROOT_DIR"/macos/Resources/ko.lproj/* "$RES_DIR/ko.lproj/"
cp "$ROOT_DIR"/macos/Resources/en.lproj/* "$RES_DIR/en.lproj/"
cp "$ROOT_DIR/macos/dev.hyeonm9.saetgil.daemon.plist" "$RES_DIR/"
cp "$ROOT_DIR/macos/dev.hyeonm9.saetgil.watchdog.plist" "$RES_DIR/"
cp "$ROOT_DIR/macos/dev.hyeonm9.saetgil.json" "$RES_DIR/"
cp "$ROOT_DIR/scripts/install-app.sh" "$RES_DIR/install-app.sh"
chmod +x "$RES_DIR/install-app.sh"
cp "$ROOT_DIR/scripts/uninstall.sh" "$RES_DIR/uninstall.sh"
chmod +x "$RES_DIR/uninstall.sh"
mkdir -p "$RES_DIR/lib"
cp "$ROOT_DIR/scripts/lib/migrate.sh" "$RES_DIR/lib/migrate.sh"

echo "[4/6] Compiling the app icon and SwiftUI menu bar app..."
xcrun actool "$ROOT_DIR/macos/Resources/Saetgil.icon" \
  --compile "$RES_DIR" \
  --app-icon Saetgil \
  --platform macosx \
  --minimum-deployment-target 15.0 \
  --target-device mac \
  --output-partial-info-plist "$STAGE_ROOT/icon-partial.plist" \
  --enable-on-demand-resources NO

swiftc -O \
  -parse-as-library \
  -target arm64-apple-macosx15.0 \
  -framework SwiftUI \
  -framework AppKit \
  "$ROOT_DIR"/macos/SaetgilApp/*.swift \
  -o "$MACOS_DIR/Saetgil"

echo "[5/6] Ad-hoc signing & verifying..."
codesign --force --deep --sign - "$STAGE_PATH"
codesign --verify --deep --strict "$STAGE_PATH"

if (( NO_INSTALL )); then
  rm -rf "$APP_PATH"
  mv "$STAGE_PATH" "$APP_PATH"
  rm -rf "$STAGE_ROOT"
  echo "Built and signed: $APP_PATH"
  printf '%s\n' "$APP_PATH" >&3
else
  APP_PATH="$APP_PATH" bash "$ROOT_DIR/scripts/install-app.sh" "$STAGE_PATH"
fi
