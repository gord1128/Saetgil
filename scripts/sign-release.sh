#!/usr/bin/env bash
# Re-signs a published release with the offline recovery key, on the developer's Mac:
#
#   bash scripts/sign-release.sh <version>
#
# The Release workflow signs every release with the release key (the `release` environment's
# SAETGIL_UPDATE_SIGNING_KEY). Use this only to move to a new release key after the old one was
# lost or leaked: put the new public key first in SaetgilUpdatePublicKeys and the new private key
# in the environment secret, publish the release, then run this so installed apps (which do not
# trust the new key yet) accept it through the recovery key they already trust. The recovery key
# comes from the login keychain item "Saetgil update recovery key", or is asked for when absent.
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

key="$(security find-generic-password -s "Saetgil update recovery key" -w 2>/dev/null || true)"
if [[ -z "$key" ]]; then
  read -r -s -p "Recovery private key (base64): " key
  echo
fi
SAETGIL_UPDATE_SIGNING_KEY="$key" \
  bash "$ROOT_DIR/scripts/sign-update.sh" sign "$VERSION" "$TMP_DIR/$ZIP" > "$TMP_DIR/$ZIP.sig"
bash "$ROOT_DIR/scripts/sign-update.sh" verify "$VERSION" "$TMP_DIR/$ZIP" "$TMP_DIR/$ZIP.sig" "$PLIST"

gh release upload "v${VERSION}" -R "$REPO" --clobber "$TMP_DIR/$ZIP.sig"
echo "Uploaded $ZIP.sig signed with the recovery key"
