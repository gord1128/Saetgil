#!/usr/bin/env bash
# Render an offscreen PNG snapshot of a Saetgil screen.
#
#   bash scripts/snapshot-ui.sh <main|settings|onboarding> <out-dir>
#
# The screen file lives in scripts/snapshots/<screen>.swift and is compiled as
# main.swift so it can hold top-level entry code.
set -euo pipefail

if [[ $# -ne 2 ]]; then
    echo "usage: snapshot-ui.sh <screen> <out-dir>" >&2
    exit 2
fi

screen="$1"
out_dir="$2"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
app_dir="$root/macos/SaetgilApp"
entry="$root/scripts/snapshots/$screen.swift"

if [[ ! -f "$entry" ]]; then
    echo "snapshot-ui.sh: no such screen '$screen' ($entry)" >&2
    exit 2
fi

files=(
    "$app_dir/Models.swift"
    "$app_dir/Presentation.swift"
    "$app_dir/SupportedBrowsers.swift"
    "$app_dir/MainWindowView.swift"
    "$app_dir/AdvancedNetworkInput.swift"
    "$app_dir/UpdateLogic.swift"
)

# Include the settings/onboarding screens only once they are the pure views: the
# current ones still depend on DaemonClient and cannot compile into the snapshot tool.
for extra in SettingsView OnboardingView; do
    path="$app_dir/$extra.swift"
    if [[ -f "$path" ]] && ! grep -q "DaemonClient" "$path"; then
        files+=("$path")
    fi
done

work_dir="$(mktemp -d "${TMPDIR:-/tmp}/saetgil-snapshot.XXXXXX")"
trap 'rm -rf "$work_dir"' EXIT

cp "$entry" "$work_dir/main.swift"
mkdir -p "$out_dir"

swiftc \
    -target arm64-apple-macosx15.0 \
    -framework SwiftUI \
    -framework AppKit \
    "${files[@]}" \
    "$root/scripts/snapshots/render.swift" \
    "$work_dir/main.swift" \
    -o "$work_dir/snapshot"

"$work_dir/snapshot" "$out_dir"