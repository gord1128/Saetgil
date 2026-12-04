#!/usr/bin/env bash
# Signs a published release for the in-app updater, on the developer's Mac:
#
#   bash scripts/sign-release.sh <version>
#
# The private key never leaves this Mac's login keychain ("Saetgil update signing key"), so a
# release that someone else uploads (a taken-over account or CI) has no valid signature, and
# apps from 1.2.0 on never offer it. Run this right after the Release workflow publishes your
# own tag; until the .sig is uploaded, 1.2.0+ apps do not see the release.
set -euo pipefail

[[ $# -eq 1 ]] || { echo "usage: sign-release.sh <version>" >&2; exit 2; }
VERSION="$1"
REPO="gord1128/Saetgil"
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
ZIP="Saetgil-${VERSION}.zip"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/saetgil-sign-release.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

gh release download "v${VERSION}" -R "$REPO" -p "$ZIP" -p "$ZIP.sha256" -D "$TMP_DIR"
(cd "$TMP_DIR" && shasum -a 256 -c "$ZIP.sha256")

ditto -x -k "$TMP_DIR/$ZIP" "$TMP_DIR/extracted"
PLIST="$TMP_DIR/extracted/Saetgil.app/Contents/Info.plist"
shipped_version="$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$PLIST")"
[[ "$shipped_version" == "$VERSION" ]] || { echo "archive holds $shipped_version, not $VERSION" >&2; exit 1; }
public_key="$(/usr/libexec/PlistBuddy -c "Print :SaetgilUpdatePublicKey" "$PLIST")"

SAETGIL_UPDATE_SIGNING_KEY="$(security find-generic-password -s "Saetgil update signing key" -w)" \
  bash "$ROOT_DIR/scripts/sign-update.sh" sign "$VERSION" "$TMP_DIR/$ZIP" > "$TMP_DIR/$ZIP.sig"
# The key in the released app checks the next update, so this release must verify under it too.
bash "$ROOT_DIR/scripts/sign-update.sh" verify "$VERSION" "$TMP_DIR/$ZIP" "$TMP_DIR/$ZIP.sig" "$public_key"

gh release upload "v${VERSION}" -R "$REPO" "$TMP_DIR/$ZIP.sig"
echo "Uploaded $ZIP.sig"
