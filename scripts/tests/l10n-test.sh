#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/saetgil-l10n-test.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

INFO_PLIST="$ROOT_DIR/macos/Info.plist"
KO_INFO_STRINGS="$ROOT_DIR/macos/Resources/ko.lproj/InfoPlist.strings"
KO_STRINGS="$ROOT_DIR/macos/Resources/ko.lproj/Localizable.strings"
EN_INFO_STRINGS="$ROOT_DIR/macos/Resources/en.lproj/InfoPlist.strings"
EN_STRINGS="$ROOT_DIR/macos/Resources/en.lproj/Localizable.strings"
EN_STRINGSDICT="$ROOT_DIR/macos/Resources/en.lproj/Localizable.stringsdict"

for f in "$INFO_PLIST" "$KO_INFO_STRINGS" "$KO_STRINGS" "$EN_INFO_STRINGS" "$EN_STRINGS" "$EN_STRINGSDICT"; do
  [[ -f "$f" ]] || { echo "Missing localization file: $f" >&2; exit 1; }
  plutil -lint -s "$f"
done

python3 - "$ROOT_DIR" "$INFO_PLIST" "$EN_STRINGS" "$EN_STRINGSDICT" <<'PY'
import glob
import json
import os
import re
import subprocess
import sys

root_dir, info_plist_path, en_strings_path, en_stringsdict_path = sys.argv[1:5]
hangul_re = re.compile(r"[\uAC00-\uD7A3\u3130-\u318F]")

def plutil_json(path):
    out = subprocess.check_output(["plutil", "-convert", "json", "-o", "-", path], text=True)
    return json.loads(out)

info = plutil_json(info_plist_path)
if info.get("CFBundleDevelopmentRegion") != "en":
    raise SystemExit(f"CFBundleDevelopmentRegion must be 'en', got {info.get('CFBundleDevelopmentRegion')!r}")
locs = info.get("CFBundleLocalizations")
if not isinstance(locs, list) or "ko" not in locs or "en" not in locs:
    raise SystemExit(f"CFBundleLocalizations must include 'ko' and 'en', got {locs!r}")

en_strings = plutil_json(en_strings_path)
if not isinstance(en_strings, dict) or not en_strings:
    raise SystemExit("Localizable.strings must be a non-empty dictionary")
for k, v in en_strings.items():
    if not isinstance(v, str) or not v.strip():
        raise SystemExit(f"Empty or non-string value in Localizable.strings for key {k!r}")
    if hangul_re.search(v):
        raise SystemExit(f"Hangul found in English value for key {k!r}: {v!r}")

en_dict = plutil_json(en_stringsdict_path)
if not isinstance(en_dict, dict) or not en_dict:
    raise SystemExit("Localizable.stringsdict must be a non-empty dictionary")
for k, entry in en_dict.items():
    if not isinstance(entry, dict):
        raise SystemExit(f"Invalid stringsdict entry for key {k!r}")
    for subk, subv in entry.items():
        if isinstance(subv, dict):
            for rule, text in subv.items():
                if rule in ("zero", "one", "two", "few", "many", "other"):
                    if not isinstance(text, str) or not text.strip():
                        raise SystemExit(f"Empty plural rule {rule!r} in stringsdict for {k!r}")
                    if hangul_re.search(text):
                        raise SystemExit(f"Hangul in English plural rule {rule!r} for {k!r}: {text!r}")

all_keys = set(en_strings.keys()) | set(en_dict.keys())

def scan_swift_literals(src):
    literals = []
    i = 0
    n = len(src)
    while i < n:
        ch = src[i]
        # Line comment
        if ch == "/" and i + 1 < n and src[i + 1] == "/":
            nl = src.find("\n", i)
            i = n if nl == -1 else nl + 1
            continue
        # Block comment (Swift supports nested /* */)
        if ch == "/" and i + 1 < n and src[i + 1] == "*":
            depth = 1
            i += 2
            while i < n and depth > 0:
                if src[i] == "/" and i + 1 < n and src[i + 1] == "*":
                    depth += 1
                    i += 2
                elif src[i] == "*" and i + 1 < n and src[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    i += 1
            continue
        # Multiline string """..."""
        if src.startswith('"""', i):
            i += 3
            while i < n and not src.startswith('"""', i):
                if src[i] == "\\":
                    i += 2
                else:
                    i += 1
            i += 3
            continue
        # Standard string literal "..."
        if ch == '"':
            i += 1
            parts = []
            interps = []
            while i < n:
                c = src[i]
                if c == '"':
                    i += 1
                    break
                if c == "\\" and i + 1 < n:
                    nxt = src[i + 1]
                    if nxt == "(":
                        i += 2
                        depth = 1
                        expr_start = i
                        while i < n and depth > 0:
                            ec = src[i]
                            if ec == "(":
                                depth += 1
                            elif ec == ")":
                                depth -= 1
                                if depth == 0:
                                    break
                            elif ec == '"':
                                i += 1
                                while i < n and src[i] != '"':
                                    if src[i] == "\\":
                                        i += 2
                                    else:
                                        i += 1
                            i += 1
                        expr = src[expr_start:i]
                        i += 1
                        is_int = bool(re.search(r"\bInt\s*\(", expr))
                        placeholder = "%lld" if is_int else "%@"
                        parts.append(placeholder)
                        interps.append((expr, placeholder))
                        continue
                    elif nxt == "n":
                        parts.append("\n")
                        i += 2
                        continue
                    elif nxt == "t":
                        parts.append("\t")
                        i += 2
                        continue
                    elif nxt == "r":
                        parts.append("\r")
                        i += 2
                        continue
                    else:
                        parts.append(nxt)
                        i += 2
                        continue
                parts.append(c)
                i += 1
            literals.append(("".join(parts), interps))
            continue
        i += 1
    return literals

missing = []
swift_files = sorted(glob.glob(os.path.join(root_dir, "macos/SaetgilApp/*.swift")))
if not swift_files:
    raise SystemExit("No Swift files found under macos/SaetgilApp")

for path in swift_files:
    with open(path, encoding="utf-8") as fh:
        src = fh.read()
    for text, interps in scan_swift_literals(src):
        if not hangul_re.search(text):
            continue
        if text in all_keys:
            continue
        # If there are interpolations, verify exact %lld for Int(...) and allow %@/%lld check
        if text not in all_keys:
            missing.append((os.path.relpath(path, root_dir), text))

if missing:
    for rel, key in missing:
        print(f"Missing localization key from {rel}: {key!r}", file=sys.stderr)
    raise SystemExit(1)

print(f"Verified {len(swift_files)} Swift files against {len(en_strings)} strings + {len(en_dict)} stringsdict entries")
PY

# Runtime English bundle verification
APP_BUNDLE="$TMP_DIR/L10nProbe.app"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources/ko.lproj" "$APP_BUNDLE/Contents/Resources/en.lproj"
cp "$INFO_PLIST" "$APP_BUNDLE/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleExecutable L10nProbe" "$APP_BUNDLE/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier dev.hyeonm9.saetgil.l10nprobe" "$APP_BUNDLE/Contents/Info.plist"
cp "$KO_INFO_STRINGS" "$APP_BUNDLE/Contents/Resources/ko.lproj/"
cp "$KO_STRINGS" "$APP_BUNDLE/Contents/Resources/ko.lproj/"
cp "$EN_INFO_STRINGS" "$APP_BUNDLE/Contents/Resources/en.lproj/"
cp "$EN_STRINGS" "$APP_BUNDLE/Contents/Resources/en.lproj/"
cp "$EN_STRINGSDICT" "$APP_BUNDLE/Contents/Resources/en.lproj/"

cat > "$TMP_DIR/main.swift" <<'SWIFT'
import Foundation

let koMode = CommandLine.arguments.contains("--ko")

func checkEq(_ actual: String, _ expected: String, _ label: String) {
    if actual != expected {
        FileHandle.standardError.write(Data("FAIL \(label): expected \(expected), got \(actual)\n".utf8))
        exit(1)
    }
    if !koMode {
        let hasHangul = actual.unicodeScalars.contains { s in
            (0xAC00...0xD7A3).contains(s.value) || (0x3130...0x318F).contains(s.value)
        }
        if hasHangul {
            FileHandle.standardError.write(Data("FAIL \(label): Hangul leaked into English output: \(actual)\n".utf8))
            exit(1)
        }
    }
}

let sConnected = StatusLines(.connected)
let sExt = StatusLines(.extensionDisconnected)
let sOff = StatusLines(.off)
let sErr = StatusLines(.error)
let jp = WireGuardServerLabel(name: "JP-FREE#32", countryCode: "JP")
let extConn = String(localized: "연결됨")
let extDisc = String(localized: "연결 해제됨")
let ver = "1.0.0"
let nextVer = "1.1.0"

if koMode {
    checkEq(sConnected.primary, "연결됨", "ko.StatusLines.connected.primary")
    checkEq(sConnected.secondary, "직접 우회", "ko.StatusLines.connected.secondary")
    checkEq(sExt.primary, "연결됨", "ko.StatusLines.extensionDisconnected.primary")
    checkEq(sExt.secondary, "브라우저 확장 연결 해제됨", "ko.StatusLines.extensionDisconnected.secondary")
    checkEq(sOff.primary, "끔", "ko.StatusLines.off.primary")
    checkEq(sOff.secondary, "우회하지 않음", "ko.StatusLines.off.secondary")
    checkEq(sErr.primary, "응답 없음", "ko.StatusLines.error.primary")
    checkEq(sErr.secondary, "샛길을 다시 열어 주세요", "ko.StatusLines.error.secondary")
    checkEq(ServerChoice.wireGuard.menuTitle(wireGuard: jp), "WireGuard · 일본", "ko.menuTitle.wireGuard.JP")
    checkEq(ServerChoice.vpnGate.menuTitle(wireGuard: jp, vpnGate: VpnGateLabel(academic: true)), "VPN Gate · 일본 (대학)", "ko.menuTitle.vpnGate.academic")
    checkEq(ServerChoice.vpnGate.menuTitle(wireGuard: jp, vpnGate: VpnGateLabel(academic: false)), "VPN Gate · 일본 (개인 회선)", "ko.menuTitle.vpnGate.homeLine")
    checkEq(ServerChoice.vpnGate.menuTitle(wireGuard: jp, vpnGate: nil), "VPN Gate", "ko.menuTitle.vpnGate.nil")
    checkEq(String(localized: "VPN Gate를 쓸까요?"), "VPN Gate를 쓸까요?", "ko.vpngate.notice.title")
    checkEq(String(localized: "사용"), "사용", "ko.vpngate.notice.use")
    checkEq(String(localized: "서버 목록을 받지 못했습니다"), "서버 목록을 받지 못했습니다", "ko.vpngate.error.list")
    checkEq(String(localized: "사용할 수 있는 서버가 없습니다"), "사용할 수 있는 서버가 없습니다", "ko.vpngate.error.none")
    checkEq(String(localized: "브라우저 확장: \(extConn)"), "브라우저 확장: 연결됨", "ko.menu.ext.connected")
    checkEq(String(localized: "브라우저 확장: \(extDisc)"), "브라우저 확장: 연결 해제됨", "ko.menu.ext.disconnected")
    checkEq(String(localized: "\(0)건"), "0건", "ko.plural.0")
    checkEq(String(localized: "\(1)건"), "1건", "ko.plural.1")
    checkEq(String(localized: "\(5)건"), "5건", "ko.plural.5")
    checkEq(String(localized: "버전 \(ver)"), "버전 1.0.0", "ko.updater.current")
    checkEq(String(localized: "새 버전 \(nextVer)"), "새 버전 1.1.0", "ko.updater.available")
    print("Runtime Korean bundle checks passed")
} else {
    checkEq(sConnected.primary, "Connected", "StatusLines.connected.primary")
    checkEq(sConnected.secondary, "Direct Bypass", "StatusLines.connected.secondary")
    checkEq(sExt.primary, "Connected", "StatusLines.extensionDisconnected.primary")
    checkEq(sExt.secondary, "Browser Extension Disconnected", "StatusLines.extensionDisconnected.secondary")
    checkEq(sOff.primary, "Off", "StatusLines.off.primary")
    checkEq(sOff.secondary, "Not Bypassing", "StatusLines.off.secondary")
    checkEq(sErr.primary, "Not Responding", "StatusLines.error.primary")
    checkEq(sErr.secondary, "Reopen Saetgil", "StatusLines.error.secondary")
    checkEq(ServerChoice.wireGuard.menuTitle(wireGuard: jp), "WireGuard · Japan", "menuTitle.wireGuard.JP")
    checkEq(ServerChoice.vpnGate.menuTitle(wireGuard: jp, vpnGate: VpnGateLabel(academic: true)), "VPN Gate · Japan (university)", "menuTitle.vpnGate.academic")
    checkEq(ServerChoice.vpnGate.menuTitle(wireGuard: jp, vpnGate: VpnGateLabel(academic: false)), "VPN Gate · Japan (home line)", "menuTitle.vpnGate.homeLine")
    checkEq(ServerChoice.vpnGate.menuTitle(wireGuard: jp, vpnGate: nil), "VPN Gate", "menuTitle.vpnGate.nil")
    checkEq(String(localized: "VPN Gate를 쓸까요?"), "Use VPN Gate?", "vpngate.notice.title")
    checkEq(String(localized: "사용"), "Use", "vpngate.notice.use")
    checkEq(String(localized: "서버 목록을 받지 못했습니다"), "Couldn't get the server list", "vpngate.error.list")
    checkEq(String(localized: "사용할 수 있는 서버가 없습니다"), "No server is available", "vpngate.error.none")
    checkEq(String(localized: "브라우저 확장: \(extConn)"), "Browser Extension: Connected", "menu.ext.connected")
    checkEq(String(localized: "브라우저 확장: \(extDisc)"), "Browser Extension: Disconnected", "menu.ext.disconnected")
    checkEq(String(localized: "\(0)건"), "0", "plural.0")
    checkEq(String(localized: "\(1)건"), "1", "plural.1")
    checkEq(String(localized: "\(5)건"), "5", "plural.5")
    checkEq(String(localized: "버전 \(ver)"), "Version 1.0.0", "updater.current")
    checkEq(String(localized: "새 버전 \(nextVer)"), "Version 1.1.0 available", "updater.available")
    print("Runtime English bundle checks passed")
}
SWIFT

swiftc -target arm64-apple-macosx15.0 \
  "$ROOT_DIR/macos/SaetgilApp/Models.swift" \
  "$ROOT_DIR/macos/SaetgilApp/Presentation.swift" \
  "$TMP_DIR/main.swift" \
  -o "$APP_BUNDLE/Contents/MacOS/L10nProbe"

"$APP_BUNDLE/Contents/MacOS/L10nProbe" -AppleLanguages '(en)'
"$APP_BUNDLE/Contents/MacOS/L10nProbe" -AppleLanguages '(ja)'
"$APP_BUNDLE/Contents/MacOS/L10nProbe" --ko -AppleLanguages '(ko)'
