# 샛길 리디자인 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** FreeDNS macOS 앱·확장을 macOS 기본 스타일의 "샛길"로 바꾼다: 새 메인 창·설정 창·메뉴·온보딩·확장 팝업, Icon Composer 앱 아이콘, 템플릿 메뉴 막대 아이콘, 사용자에게 보이는 이름 변경.

**Architecture:** 화면 뷰는 `DaemonClient`를 모르는 순수 SwiftUI 뷰(상태 구조체 + 클로저)로 쓰고, `Screens.swift`의 컨테이너가 `DaemonClient`를 연결한다. 그래서 같은 뷰를 화면 밖 스냅샷 도구로 렌더해 시안과 비교할 수 있다. 창 관리는 지금처럼 AppKit `WindowCoordinator`가 하고(메뉴 막대 전용 앱의 활성화 정책 전환을 유지), 설정 창은 `NSToolbar` `.preference` 스타일 창이다. 판단 로직(상태 문구, 서버 선택, WireGuard 서버 이름, URL 라우팅)은 Foundation만 쓰는 `Presentation.swift`에 모아 단위 테스트한다.

**Tech Stack:** Swift 6 / SwiftUI / AppKit (macOS 26+, `swiftc` 직접 빌드), Rust (`freedns-core` NM 호스트), Chromium MV3 확장(JS, `node --test`), Xcode `actool`·Icon Composer `ictool`.

**Spec:** `docs/superpowers/specs/2026-12-03-saetgil-redesign-design.md` (시안 이미지는 같은 이름 폴더)

## Global Constraints

- 최소 macOS: `LSMinimumSystemVersion` 26.0, `swiftc -target arm64-apple-macosx26.0` (지금과 같음).
- 시스템 컨트롤·SF Symbols·시스템 글꼴만. 직접 그린 유리·그라데이션·캡슐 버튼·사용자 지정 전환 애니메이션 금지. `FreeDNSTheme`, `Lucide`, SUIT 글꼴은 Task 9 이후 저장소에 없다.
- 버튼: 강조 `.borderedProminent`, 보조 `.bordered`, 모양 `.buttonBorderShape(.roundedRectangle)`. 온보딩 큰 버튼만 `.controlSize(.extraLarge)`.
- 문구는 스펙 그대로(아래 Task마다 정확한 문자열). "출구" 금지, "서버"를 쓴다. 사용자에게 보이는 "FreeDNS"는 모두 "샛길".
- 내부 식별자는 그대로: 번들 ID `dev.hyeonm9.freedns`, launchd 라벨 `dev.hyeonm9.freedns.daemon`/`.watchdog`, NM 호스트 `dev.hyeonm9.freedns`, 실행 파일 `freednsd`, 앱 실행 파일 이름 `FreeDNS`(번들 안), `~/Library/Application Support/FreeDNS/`, 확장 `key`, 헤더 `X-FreeDNS-Challenge`.
- 새 앱 경로: `/Applications/Saetgil.app`. 표시 이름: ko "샛길", en "Saetgil".
- 커밋은 eval `commit` 네임스페이스(`d = await commit.draft(repo=...)`, `await d.take(path)`, `await d.commit(subject, body)`)로 한다. `git add/commit` 금지.
- 사용자 화면·마우스를 쓰는 검증 금지. 화면 밖 창 렌더만 쓴다.

## Review Focus

1. **기존 설치본 위 설치**: `~/Library/LaunchAgents`의 plist가 `/Applications/FreeDNS.app/...freednsd`를 가리키는 상태에서 `build-app.sh`를 돌리면, 데몬이 새 경로로 다시 떠야 하고 옛 번들은 사라져야 한다 → Task 4 `scripts/tests/migrate-test.sh`.
2. **두 서버가 모두 켜진 기존 설정**(`external_proxy_enabled`와 `wireguard_exit_enabled` 둘 다 true): 앱이 WireGuard 하나로 맞춰 한 번 저장한다 → Task 1 `testServerChoice`.
3. **실제 Proton 구성 파일**: `[Peer]` 안에 `# JP-FREE#32` 뒤로 `# Uncomment the following line ...`, `# Endpoint = [...]` 주석이 더 있다. 이름은 첫 주석 `JP-FREE#32`여야 한다 → Task 1 `testWireGuardServerLabel`.
4. **데몬 응답 없음**: 메인 상태·메뉴 머리글·메뉴 막대 아이콘 어디에도 "연결됨"이 나오면 안 된다 → Task 1 `testStatusLines`, `testMenuBarGlyph`.
5. **잘못된 URL·대상**: `saetgil://` 뒤 알 수 없는 호스트나 다른 스킴은 무시하고, NM `open_app`의 대상이 `main`/`settings`가 아니면 프로세스를 띄우지 않고 오류를 돌려준다 → Task 1 `testAppRoute`, Task 2 `open_app_url_rejects_unknown_targets`.

---

## File Structure

| 파일 | 책임 |
|---|---|
| `macos/FreeDNSApp/Models.swift` (새, `DaemonClient.swift`에서 이동) | `AppConfig`, `MetricsSnapshot` (Foundation만) |
| `macos/FreeDNSApp/Presentation.swift` (새) | `ConnectionState`, `StatusLines`, `ServerChoice`, `WireGuardServerLabel`, `ServerCardText`, `MenuBarGlyph`, `AppRoute`, `RecoveryCounts` (Foundation만) |
| `macos/FreeDNSApp/MainWindowView.swift` (다시 씀) | 순수 메인 창 뷰 |
| `macos/FreeDNSApp/SettingsView.swift` (새) | 순수 설정 탭 뷰 4개 + `SettingsTab` |
| `macos/FreeDNSApp/OnboardingView.swift` (다시 씀) | 순수 온보딩 시트 뷰 |
| `macos/FreeDNSApp/Screens.swift` (새) | `DaemonClient` ↔ 순수 뷰 연결 컨테이너 |
| `macos/FreeDNSApp/WindowCoordinator.swift` (새, `DaemonClient.swift`에서 이동·수정) | 메인 창, 설정 창(NSToolbar), 온보딩 시트, 종료 확인 |
| `macos/FreeDNSApp/FreeDNSApp.swift` (다시 씀) | `@main SaetgilApp`, `AppDelegate`(URL 열기), `MenuBarExtra(.menu)` |
| `macos/FreeDNSApp/DaemonClient.swift` (수정) | 서버 선택, WG 서버 이름, 로그인 항목, 메뉴 추적 |
| `macos/Resources/Saetgil.icon/` (새, 스펙 폴더에서 복사) | 앱 아이콘 원본 |
| `macos/Resources/MenuBar/{on,connecting,off}.pdf` (새, 생성물) | 메뉴 막대 템플릿 |
| `macos/Resources/{ko,en}.lproj/InfoPlist.strings` (새) | 표시 이름 |
| `scripts/render-icons.swift` (새) | 메뉴 막대 PDF·확장 아이콘 생성 |
| `scripts/snapshot-ui.sh`, `scripts/snapshots/main.swift` (새) | 화면 밖 UI 스냅샷 |
| `scripts/tests/migrate-test.sh` (새) | 옛 설치본 이전 테스트 |
| `extension/popup-text.js` (새) | 팝업 문구 결정(순수 함수) |
| `extension/tests/popup-text.test.cjs` (새) | 그 테스트 |

---

### Task 1: 순수 모델과 표시 로직

**Files:**
- Create: `macos/FreeDNSApp/Models.swift`, `macos/FreeDNSApp/Presentation.swift`, `macos/Tests/PresentationTests.swift`
- Modify: `macos/FreeDNSApp/DaemonClient.swift:6-84` (두 구조체를 `Models.swift`로 옮김), `macos/FreeDNSApp/DaemonClient.swift:102-127` (`EffectiveConnectionState` 삭제, `ConnectionState` 사용), `macos/Tests/main.swift`, `scripts/test-swift.sh`

**Interfaces:**
- Produces (모두 `Presentation.swift`, `Equatable`):
  - `enum ConnectionState { case connected, connecting, off, extensionDisconnected, error }` + `static func from(reachable: Bool, initialCheckDone: Bool, reconnecting: Bool, desiredEnabled: Bool, enabled: Bool, extConnected: Bool) -> ConnectionState` (지금 `effectiveState` 규칙 그대로) + `var menuLabel: String`
  - `struct StatusLines { let primary: String; let secondary: String }` + `init(_ state: ConnectionState)`
  - `enum ServerChoice: String, CaseIterable { case off, wireGuard, proxy }` + `init(config: AppConfig)` + `func applied(to: AppConfig) -> AppConfig` + `var title: String` + `static func normalized(_ config: AppConfig) -> AppConfig?` (바꿀 게 없으면 nil)
  - `struct WireGuardServerLabel { let name: String; let countryCode: String? }` + `static func parse(_ conf: String) -> WireGuardServerLabel?` + `var countryName: String?` + `var display: String`
  - `struct ServerCardText { let title: String; let subtitle: String; let isWarning: Bool }` + `init(choice: ServerChoice, wireGuard: WireGuardServerLabel?, hasWireGuardConfig: Bool, wireGuardError: String, proxyURL: String)`
  - `enum MenuBarGlyph: String { case on, connecting, off }` + `init(_ state: ConnectionState)` (rawValue = PDF 리소스 이름)
  - `enum AppRoute { case main, settings }` + `init?(url: URL)`
  - `struct RecoveryCounts { let today, doh, local, server: UInt64 }` + `init(_ m: MetricsSnapshot)`
- `DaemonClient.effectiveState`는 `ConnectionState`를 돌려준다(이름 유지). 옛 뷰(`MainWindowView`, `MenuPopoverView`, `OnboardingView`)가 쓰는 `.label`/`.dotColor`는 `Theme.swift` 안의 `extension ConnectionState`로 옮긴다(옛 값 그대로). Task 9에서 `Theme.swift`·옛 뷰와 함께 사라진다.

- [ ] **Step 1: 실패하는 테스트 작성** — `macos/Tests/PresentationTests.swift`에 아래 함수들, `main.swift`에서 호출 추가

```swift
func testStatusLines() {
    checkEqual(StatusLines(.connected), StatusLines(primary: "연결됨", secondary: "직접 우회"), "connected")
    checkEqual(StatusLines(.connecting), StatusLines(primary: "연결 중…", secondary: ""), "connecting")
    checkEqual(StatusLines(.off), StatusLines(primary: "끔", secondary: "우회하지 않음"), "off")
    checkEqual(StatusLines(.extensionDisconnected), StatusLines(primary: "연결됨", secondary: "브라우저 확장 연결 해제됨"), "ext")
    checkEqual(StatusLines(.error), StatusLines(primary: "응답 없음", secondary: "샛길을 다시 열어 주세요"), "error")
    checkEqual(ConnectionState.error.menuLabel, "응답 없음", "menu error")
    checkEqual(ConnectionState.off.menuLabel, "연결 해제됨", "menu off")
    checkEqual(ConnectionState.from(reachable: false, initialCheckDone: true, reconnecting: false,
        desiredEnabled: true, enabled: true, extConnected: true), .error, "unreachable never reads connected")
}

func testMenuBarGlyph() {
    checkEqual(MenuBarGlyph(.connected), .on, "on")
    checkEqual(MenuBarGlyph(.connecting), .connecting, "connecting")
    checkEqual(MenuBarGlyph(.extensionDisconnected), .connecting, "ext waits")
    checkEqual(MenuBarGlyph(.off), .off, "off")
    checkEqual(MenuBarGlyph(.error), .off, "error")
}

func testServerChoice() {
    var both = AppConfig(); both.external_proxy_enabled = true; both.wireguard_exit_enabled = true
    checkEqual(ServerChoice(config: both), .wireGuard, "WireGuard wins")
    let fixed = ServerChoice.normalized(both)
    checkEqual(fixed?.wireguard_exit_enabled, true, "normalize keeps wg")
    checkEqual(fixed?.external_proxy_enabled, false, "normalize drops proxy")
    checkEqual(ServerChoice.normalized(AppConfig()) == nil, true, "nothing to fix")
    let proxy = ServerChoice.proxy.applied(to: both)
    checkEqual([proxy.external_proxy_enabled, proxy.wireguard_exit_enabled], [true, false], "proxy")
    let off = ServerChoice.off.applied(to: both)
    checkEqual([off.external_proxy_enabled, off.wireguard_exit_enabled], [false, false], "off")
    checkEqual(ServerChoice.allCases.map(\.title), ["끔", "WireGuard", "프록시"], "titles")
}

func testWireGuardServerLabel() {
    let proton = """
    [Interface]
    # Bouncing = 2
    PrivateKey = x
    [Peer]
    # JP-FREE#32
    PublicKey = y
    Endpoint = 149.88.103.163:51820
    # Uncomment the following line (delete the # symbol) to connect to Proton VPN using IPv6.
    # Endpoint = [2a02:6ea0:d33b:6280::10]:51820
    """
    let label = WireGuardServerLabel.parse(proton)
    checkEqual(label?.name, "JP-FREE#32", "first peer comment")
    checkEqual(label?.countryCode, "JP", "country code")
    checkEqual(label?.display, "일본 · JP-FREE#32", "display")
    let bare = WireGuardServerLabel.parse("[Peer]\nEndpoint = vpn.example.com:51820\n")
    checkEqual(bare?.name, "vpn.example.com", "endpoint host fallback")
    checkEqual(bare?.display, "vpn.example.com", "no country")
    checkEqual(WireGuardServerLabel.parse("[Interface]\nPrivateKey = x\n") == nil, true, "no peer")
}

func testServerCardText() {
    let jp = WireGuardServerLabel(name: "JP-FREE#32", countryCode: "JP")
    checkEqual(ServerCardText(choice: .wireGuard, wireGuard: jp, hasWireGuardConfig: true, wireGuardError: "", proxyURL: ""),
               ServerCardText(title: "일본 · JP-FREE#32", subtitle: "WireGuard 서버", isWarning: false), "wg")
    checkEqual(ServerCardText(choice: .wireGuard, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "", proxyURL: ""),
               ServerCardText(title: "WireGuard", subtitle: "구성 파일 필요", isWarning: true), "wg missing")
    checkEqual(ServerCardText(choice: .wireGuard, wireGuard: jp, hasWireGuardConfig: true, wireGuardError: "핸드셰이크 실패", proxyURL: ""),
               ServerCardText(title: "일본 · JP-FREE#32", subtitle: "핸드셰이크 실패", isWarning: true), "wg error")
    checkEqual(ServerCardText(choice: .proxy, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "", proxyURL: "https://p.example.net:8443"),
               ServerCardText(title: "p.example.net", subtitle: "프록시 서버", isWarning: false), "proxy")
    checkEqual(ServerCardText(choice: .proxy, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "", proxyURL: ""),
               ServerCardText(title: "프록시", subtitle: "서버 주소 필요", isWarning: true), "proxy empty")
    checkEqual(ServerCardText(choice: .off, wireGuard: jp, hasWireGuardConfig: true, wireGuardError: "", proxyURL: ""),
               ServerCardText(title: "서버 끔", subtitle: "IP 차단 사이트는 열리지 않음", isWarning: false), "off")
}

func testAppRoute() {
    checkEqual(AppRoute(url: URL(string: "saetgil://main")!), .main, "main")
    checkEqual(AppRoute(url: URL(string: "saetgil://settings")!), .settings, "settings")
    checkEqual(AppRoute(url: URL(string: "saetgil://quit")!) == nil, true, "unknown host")
    checkEqual(AppRoute(url: URL(string: "https://settings")!) == nil, true, "other scheme")
}

func testRecoveryCounts() {
    var m = MetricsSnapshot()
    m.doh_recover_ok = 3; m.local_split_ok = 5; m.http_https_upgrade = 1; m.stage2_ok = 2; m.http_451_ok = 1
    let c = RecoveryCounts(m)
    checkEqual([c.today, c.doh, c.local, c.server], [12, 3, 6, 3], "today = sum, local = split+upgrade, server = stage2+451")
}
```

- [ ] **Step 2: 실패 확인** — `scripts/test-swift.sh`에 `Models.swift`, `Presentation.swift`를 컴파일 목록에 추가한 뒤 `bash scripts/test-swift.sh` → 컴파일 오류(타입 없음).

- [ ] **Step 3: 구현** — 위 Interfaces 그대로. 정해진 값:
  - `menuLabel`: connected "연결됨", connecting "연결 중…", off "연결 해제됨", extensionDisconnected "브라우저 확장 연결 해제됨", error "응답 없음".
  - `WireGuardServerLabel.parse`: `[Peer]` 섹션 안에서 처음 나오는 `#`/`;` 주석 중 내용이 비어 있지 않고 `=`가 없는 것이 이름. 없으면 `Endpoint` 값에서 포트를 뺀 호스트(IPv6 대괄호 제거). `[Peer]`가 없으면 nil. 국가 코드: 이름에서 첫 `-` 또는 `#` 앞 부분이 ASCII 글자 2개면 대문자로.
  - `countryName` 표: JP 일본, US 미국, NL 네덜란드, CH 스위스, DE 독일, SG 싱가포르, GB 영국, CA 캐나다, FR 프랑스, RO 루마니아, PL 폴란드, NO 노르웨이, MX 멕시코, SE 스웨덴, HK 홍콩, TW 대만, AU 호주. `display` = 국가 이름이 있으면 "국가 · 이름", 없으면 이름.
  - 프록시 제목: `URL(string:)?.host`, 실패하면 원문.
  - `AppRoute`: 스킴 `saetgil`, 호스트 `main`/`settings`만.
- [ ] **Step 4: 통과 확인** — `bash scripts/test-swift.sh` → `N checks passed`. 앱 전체 컴파일 확인: `swiftc -parse-as-library -target arm64-apple-macosx26.0 -framework SwiftUI -framework AppKit macos/FreeDNSApp/*.swift -o /tmp/saetgil-typecheck` 성공.
- [ ] **Step 5: 커밋** — "Move app models to pure files and add presentation logic"

### Task 2: 확장에서 앱 열기 (NM `open_app`)

**Files:**
- Modify: `crates/freedns-core/src/nm.rs` (`NmIncoming`에 `target: Option<String>`, 메시지 루프에서 `open_app`을 데몬으로 넘기지 않고 직접 처리, 테스트 모듈)

**Interfaces:**
- Produces: `pub fn open_app_url(target: Option<&str>) -> Option<&'static str>` — `Some("main")` → `"saetgil://main"`, `Some("settings")` → `"saetgil://settings"`, 그 밖은 `None`.
- NM 응답: 성공 `{"ok":true,"enabled":false}`, 대상 오류 `{"ok":false,"enabled":false,"error":"unknown target"}`, 실행 실패 `"error":"open failed"`. 요청 `id`는 그대로 붙인다(지금 `NmReply` 사용).

- [ ] **Step 1: 실패하는 테스트** — `nm.rs` `#[cfg(test)] mod tests`:
  - `open_app_url_maps_known_targets`: `assert_eq!(open_app_url(Some("main")), Some("saetgil://main"))`, settings도.
  - `open_app_url_rejects_unknown_targets`: `None`, `Some("")`, `Some("quit")`, `Some("main; rm")` 모두 `None`.
- [ ] **Step 2: 실패 확인** — `cargo test -p freedns-core open_app_url` → 컴파일 오류.
- [ ] **Step 3: 구현** — 루프에서 `req.cmd == "open_app"`이면 `open_app_url`로 URL을 얻고 `std::process::Command::new("/usr/bin/open").arg(url).status()`, 결과로 위 응답을 쓴다. 다른 명령은 지금처럼 데몬으로 넘긴다(데몬 nm.sock 허용 목록은 바꾸지 않는다).
- [ ] **Step 4: 통과 확인** — `cargo test -p freedns-core open_app_url` PASS, `cargo clippy -p freedns-core -- -D warnings` 깨끗.
- [ ] **Step 5: 커밋** — "Let the extension open the app through the native host"

### Task 3: 아이콘 리소스와 Info.plist

**Files:**
- Create: `macos/Resources/Saetgil.icon/` (스펙 폴더 `icon/Saetgil.icon` 복사), `scripts/render-icons.swift`, `macos/Resources/MenuBar/{on,connecting,off}.pdf`(생성), `macos/Resources/ko.lproj/InfoPlist.strings`, `macos/Resources/en.lproj/InfoPlist.strings`
- Modify: `macos/Info.plist`, `scripts/build-app.sh` (actool·lproj·MenuBar 복사), `extension/icons/icon-{16,32,48,128}.png`(생성)

**Interfaces:**
- Produces: 번들 리소스 `Assets.car`, `Saetgil.icns`, `MenuBar/on.pdf`, `MenuBar/connecting.pdf`, `MenuBar/off.pdf` (Task 8이 `Bundle.main.url(forResource: glyph.rawValue, withExtension: "pdf", subdirectory: "MenuBar")`로 읽는다).

- [ ] **Step 1: `scripts/render-icons.swift` 작성** — `swift scripts/render-icons.swift`로 실행.
  - 메뉴 막대: 스펙 폴더 `menubar/render-glyph.swift`의 `glyph(_:)` 도형을 그대로 18×18pt PDF(`CGContext(consumer:mediaBox:)`)로 세 장. 흐린 획 투명 층 처리 유지.
  - 확장 아이콘: `ictool macos/Resources/Saetgil.icon --export-image --platform macOS --rendition Default --width N --height N --scale 1`로 16/32/48/128 PNG. `ictool` 경로: `/Applications/Xcode.app/Contents/Applications/Icon Composer.app/Contents/Executables/ictool`.
- [ ] **Step 2: Info.plist** — `CFBundleDisplayName`/`CFBundleName` "Saetgil", `LSHasLocalizedDisplayName` true, `CFBundleIconName`/`CFBundleIconFile` "Saetgil", `CFBundleURLTypes` = [{`CFBundleURLName` "dev.hyeonm9.freedns", `CFBundleURLSchemes` ["saetgil"]}], `ATSApplicationFontsPath` 삭제. `ko.lproj/InfoPlist.strings`: `CFBundleDisplayName = "샛길"; CFBundleName = "샛길";`, en은 "Saetgil".
- [ ] **Step 3: build-app.sh** — `[3/6]`에서 lproj 두 폴더와 `MenuBar/*.pdf` 복사, `[4/6]` 앞에 `xcrun actool "$ROOT_DIR/macos/Resources/Saetgil.icon" --compile "$RES_DIR" --app-icon Saetgil --platform macosx --minimum-deployment-target 26.0 --target-device mac --output-partial-info-plist "$STAGE_ROOT/icon-partial.plist" --enable-on-demand-resources NO`.
- [ ] **Step 4: 확인** — `swift scripts/render-icons.swift` 후 PDF 3개·PNG 4개 생성. `APP_PATH="$PWD/target/staging-qa/Saetgil.app" bash scripts/build-app.sh` 후 `ls target/staging-qa/Saetgil.app/Contents/Resources/{Assets.car,Saetgil.icns,MenuBar,ko.lproj}` 모두 있음, `plutil -extract CFBundleIconName raw target/staging-qa/Saetgil.app/Contents/Info.plist` → `Saetgil`.
- [ ] **Step 5: 커밋** — "Add the Saetgil app icon, menu bar glyphs and display names"

### Task 4: 이름 변경과 옛 설치본 이전

**Files:**
- Modify: `scripts/build-app.sh` (기본 경로, 이전 함수), `macos/dev.hyeonm9.freedns.daemon.plist`, `macos/dev.hyeonm9.freedns.watchdog.plist`, `macos/dev.hyeonm9.freedns.json` (경로 `/Applications/Saetgil.app/Contents/MacOS/freednsd`), `scripts/uninstall.sh`, `scripts/tests/uninstall-test.sh`, `crates/freedns-bench/src/main.rs:2559-2569,4062`, `README.md`
- Create: `scripts/lib/migrate-legacy.sh`, `scripts/tests/migrate-test.sh`; `.github/workflows/ci.yml`에 migrate-test 단계 추가

**Interfaces:**
- Produces: `scripts/lib/migrate-legacy.sh`의 `migrate_legacy_launch_agents <home> <new_app_path>` — `<home>/Library/LaunchAgents/dev.hyeonm9.freedns.{daemon,watchdog}.plist`의 `ProgramArguments.0`이 `/Applications/FreeDNS.app/`로 시작하면 `plutil -replace ProgramArguments.0 -string "<new_app_path>/Contents/MacOS/freednsd"`로 바꾼다. 다른 경로는 건드리지 않는다. 바꾼 개수를 출력.

- [ ] **Step 1: 실패하는 테스트 `scripts/tests/migrate-test.sh`** — 임시 HOME에 두 plist(옛 경로)와 다른 경로를 가리키는 plist 하나를 만들고 함수를 실행. 단언: 두 plist의 `ProgramArguments.0` == `$NEW/Contents/MacOS/freednsd`, 세 번째(예: `/opt/custom/freednsd`)는 그대로, 두 번 실행해도 결과 같음.
- [ ] **Step 2: 실패 확인** — `bash scripts/tests/migrate-test.sh` → 함수 없음으로 실패.
- [ ] **Step 3: 구현**
  - `migrate-legacy.sh` 함수.
  - `build-app.sh`: `DEFAULT_APP_PATH="/Applications/Saetgil.app"`, `LEGACY_APP_PATH="/Applications/FreeDNS.app"`. 기본 경로 설치일 때 `[6/6]` 정지 단계에서 옛 번들의 앱(`$LEGACY_APP_PATH/Contents/MacOS/FreeDNS`)과 데몬(`$LEGACY_APP_PATH/Contents/MacOS/freednsd daemon`)도 같은 방식으로 멈추고 `*_WAS_RUNNING`에 반영, 새 번들을 넣은 뒤 데몬 재시작 전에 `migrate_legacy_launch_agents "$HOME" "$APP_PATH"`와 `launchctl bootout`/`bootstrap`(로드돼 있던 라벨만), 성공 후 `rm -rf "$LEGACY_APP_PATH"`. 롤백 경로에서는 옛 번들을 지우지 않는다.
  - `uninstall.sh`: `APP_PATH` 기본값 `/Applications/Saetgil.app`, `/Applications/FreeDNS.app`도 있으면 지운다. `uninstall-test.sh`는 두 번들을 모두 만들고 둘 다 사라지는지 단언.
  - bench: 기본 바이너리 경로 `/Applications/Saetgil.app/Contents/MacOS/freednsd`. T3-4b의 SUIT 글꼴 검사를 "`/Applications/Saetgil.app/Contents/Resources/Assets.car` 존재 + Info.plist `CFBundleIconName` == `Saetgil`" 검사로 바꾸고 출력 문구도 바꾼다.
  - README: 사용자에게 보이는 FreeDNS → 샛길(Saetgil), 경로 예시 `Saetgil.app`.
- [ ] **Step 4: 확인** — `bash scripts/tests/migrate-test.sh`, `bash scripts/tests/uninstall-test.sh` PASS. `cargo build -p freedns-bench` 성공.
- [ ] **Step 5: 커밋** — "Install as Saetgil.app and migrate the FreeDNS.app install"

### Task 5: 메인 창 뷰

**Files:**
- Modify: `macos/FreeDNSApp/MainWindowView.swift` (전체 다시 씀, 순수 뷰)
- Create: `scripts/snapshots/main.swift`, `scripts/snapshot-ui.sh`

**Interfaces:**
- Consumes: Task 1 `StatusLines`, `ServerCardText`, `ServerChoice`, `ConnectionState`.
- Produces:
  ```swift
  struct MainWindowState { var state: ConnectionState; var isOn: Bool; var toggleEnabled: Bool
      var server: ServerCardText; var serverChoice: ServerChoice; var extensionConnected: Bool }
  struct MainWindowView: View { static let windowSize = CGSize(width: 330, height: 296)
      let model: MainWindowState; let onToggle: (Bool) -> Void; let onChooseServer: (ServerChoice) -> Void
      let onOpenSettings: () -> Void; let onConnectExtension: () -> Void }
  ```
  - `scripts/snapshot-ui.sh <out-dir>`: `swiftc`로 `Models.swift Presentation.swift SupportedBrowsers.swift MainWindowView.swift SettingsView.swift OnboardingView.swift scripts/snapshots/main.swift`를 묶어 실행. `SettingsView.swift`/`OnboardingView.swift`가 아직 없으면 그 파일만 빼도록 `[[ -f ]]` 검사. main.swift는 화면 밖 창(-6000,-6000, alpha 0, `cacheDisplay`)에 `.environment(\.controlActiveState, .key)`를 걸어 라이트/다크 PNG를 쓴다(시안 `onb4.swift` 방식).

- [ ] **Step 1: 뷰 구현** — 스펙 4.1 그대로: 제목 줄(왼쪽 78pt 비우고 `NSApp.applicationIconImage` 18pt + "샛길" 13pt semibold, 오른쪽 `gearshape` borderless 버튼, 높이 38), `Toggle` `.switch` `.large`, 상태 두 줄 14pt(둘째 줄 medium), 카드 두 개(50pt, `RoundedRectangle(cornerRadius: 12).strokeBorder(Color(nsColor: .separatorColor))`, 아이콘 17pt secondary). 서버 카드는 `Menu`로 `ServerChoice.allCases`(현재 항목 체크), 경고면 부제 `.orange`. 확장 카드: 부제 "연결됨"/"연결 해제됨", 해제면 `Button("연결…")` `.controlSize(.small)`. `.frame(330, 296)`, `.ignoresSafeArea()`.
- [ ] **Step 2: 스냅샷 도구 작성 후 실행** — `bash scripts/snapshot-ui.sh /tmp/saetgil-snap` → `main-on-light.png`, `main-on-dark.png`, `main-off-light.png` 생성.
- [ ] **Step 3: 시안과 비교** — 스펙 폴더 `v4-on-light.png`, `v4-on-dark.png`, `v4-off-light.png`와 나란히 열어(Read 도구로 이미지 보기) 배치·문구·크기가 같은지 확인. 다른 점은 고친다(차이: 앱 아이콘과 이름 "샛길"만 허용).
- [ ] **Step 4: 옛 뷰 보존과 앱 전체 컴파일** — 이 Task 시작 전에 옛 파일을 `macos/FreeDNSApp/LegacyMainWindowView.swift`로 옮기고 타입 이름을 `LegacyMainWindowView`로 바꾼 뒤(`WindowCoordinator`의 호출과 `windowSize` 참조도 함께), 새 `MainWindowView.swift`를 만든다. Task 8이 `WindowCoordinator`를 새 뷰로 바꾸고 Task 9가 Legacy 파일을 지운다. Task 1 Step 4의 `swiftc` 명령 성공.
- [ ] **Step 5: 커밋** — "Rewrite the main window as a plain macOS view"

### Task 6: 설정 창 뷰

**Files:**
- Create: `macos/FreeDNSApp/SettingsView.swift`
- Modify: `scripts/snapshots/main.swift` (설정 탭 4개 렌더)

**Interfaces:**
- Consumes: Task 1 `ServerChoice`, `WireGuardServerLabel`, `RecoveryCounts`; `AdvancedNetworkInput`의 지금 검증 함수.
- Produces:
  ```swift
  enum SettingsTab: String, CaseIterable { case general = "일반", connection = "연결", advanced = "고급", history = "기록"
      var symbol: String }   // gearshape, network, slider.horizontal.3, clock
  struct SettingsModel { var launchAtLogin: Bool; var launchAtLoginBusy: Bool; var extensionConnected: Bool
      var autoRecover: Bool; var server: ServerChoice; var wireGuard: WireGuardServerLabel?; var hasWireGuardConfig: Bool
      var wireGuardState: String; var wireGuardFeedback: String?; var wireGuardFeedbackIsError: Bool
      var proxyURL: String; var proxyUser: String; var proxyPassword: String
      var proxyTesting: Bool; var proxyResult: String?; var proxyResultOK: Bool?
      var splitSuffixes: [String]; var sinkholeIPs: [String]; var advancedFeedback: String?; var advancedFeedbackIsError: Bool
      var counts: RecoveryCounts }
  struct SettingsActions { var setLaunchAtLogin: (Bool) -> Void; var showInstallGuide: () -> Void; var revealExtensionFolder: () -> Void
      var setAutoRecover: (Bool) -> Void; var chooseServer: (ServerChoice) -> Void; var importWireGuard: () -> Void
      var testProxy: (String, String, String) -> Void; var saveProxy: (String, String, String) -> Void
      var applyAdvanced: (String, String) -> Void; var openRecoveryLog: () -> Void; var resetSession: () -> Void }
  struct SettingsView: View { let tab: SettingsTab; let model: SettingsModel; let actions: SettingsActions }
  ```
- [ ] **Step 1: 뷰 구현** — 각 탭 `Form { Section { … } }.formStyle(.grouped)`, 폭 480. 문구는 스펙 4.2 표 그대로:
  - 일반: `Toggle("로그인 시 열기")`(busy면 disabled), "브라우저 확장" 행 = 설명 "Aside, Chrome 등 Chromium 브라우저" + 상태 텍스트("연결됨"/"연결 해제됨") + `Button("설치 안내…")` `.controlSize(.small)`, "확장 폴더" 행 = `Button("Finder에서 보기")`.
  - 연결: `Toggle("자동 복구")` + 설명 "DNS 오염·SNI 차단을 감지하면 우회", `Picker("서버", selection:)` `.menu` + 설명 "IP 차단·451로 막힌 사이트에만 사용", WireGuard일 때 "WireGuard 구성" 행 = `wireGuard?.name ?? "구성 없음"` + " · " + 상태(`wg_exit_state` up→"연결됨", connecting→"연결 중…", error→"오류", 그 밖→"끔") + `Button("가져오기…")`, 프록시일 때 `TextField("서버 주소")`, `TextField("사용자 이름")`, `SecureField("암호")`, `Button("연결 테스트")`(testing이면 "확인 중…", disabled), `Button("저장")` `.borderedProminent`, 결과 한 줄(성공 `.green`, 실패 `.orange`). 입력 초안은 `@State`, 모델 값으로 초기화.
  - 고급: `TextField("제외된 도메인", prompt: Text("쉼표로 구분"))`, `TextField("싱크홀 IP", prompt: Text("쉼표로 구분"))`, `Button("적용")`, 피드백 한 줄.
  - 기록: 섹션 "오늘" — "복구" `\(today)건`; 섹션 "이번 세션" — "DoH 복구", "로컬 우회", "서버 경유 복구" 각 `건`; `Button("복구 기록 열기…")`, `Button("세션 초기화")`.
- [ ] **Step 2: 스냅샷** — `bash scripts/snapshot-ui.sh /tmp/saetgil-snap` → `settings-{general,connection,advanced,history}-light.png`, `settings-connection-dark.png`. 스펙 폴더 `s4-0..3-light.png`, `s4-1-dark.png`와 비교(설정 창 자체 크롬은 Task 8에서 확인).
- [ ] **Step 3: 앱 전체 컴파일** — Task 1 Step 4 명령.
- [ ] **Step 4: 커밋** — "Add the settings tabs"

### Task 7: 온보딩 시트 뷰

**Files:**
- Modify: `macos/FreeDNSApp/OnboardingView.swift` (다시 씀; 옛 본문은 Task 9까지 `LegacyOnboardingView.swift`로 이름만 바꿔 유지, `FileURLDragSource`는 새 파일에서 재사용)
- Modify: `scripts/snapshots/main.swift`

**Interfaces:**
- Consumes: `ChromiumBrowser`(지금 표).
- Produces:
  ```swift
  struct OnboardingModel { var browsers: [ChromiumBrowser]; var defaultBrowserID: String?; var selectedID: String?
      var connected: Bool; var extensionFolder: URL? }
  struct OnboardingActions { var select: (ChromiumBrowser) -> Void; var openExtensionsPage: (ChromiumBrowser) -> Void
      var revealFolder: () -> Void; var copyFolderPath: () -> Void; var copyExtensionsURL: () -> Void; var close: () -> Void }
  struct OnboardingView: View { static let width: CGFloat = 360; let model: OnboardingModel; let actions: OnboardingActions }
  ```
- [ ] **Step 1: 뷰 구현** — 스펙 4.4 그대로(위 26/아래 24, 아이콘 64pt, 제목·본문·회색 안내·링크 문구, 카드 행, `?` 팝오버 "끌어다 놓기가 안 되나요?" + "경로 복사"). 버튼: 같은 폭 HStack(spacing 12), "나중에" `.bordered`, "확장 페이지 열기" `.borderedProminent` + `.keyboardShortcut(.defaultAction)`, 둘 다 `.buttonBorderShape(.roundedRectangle)` `.controlSize(.extraLarge)`. 열 브라우저 = 선택 행 → 기본 브라우저 → 첫 행. 연결됨 상태: 제목 "브라우저 확장 연결됨", 본문 "이제 샛길이 브라우저에서 동작합니다.", 카드에는 선택 브라우저 한 행만(초록 `checkmark.circle.fill` + "연결됨"), 버튼 "완료" 하나. 브라우저 없음: 카드 대신 "지원하는 Chromium 브라우저를 찾지 못했습니다." + `Button("주소 복사")`.
- [ ] **Step 2: 스냅샷** — `onboarding-single-light.png`, `onboarding-multi-light.png`, `onboarding-done-light.png`, `onboarding-single-dark.png`, `onboarding-none-light.png`. 스펙 `o4-*.png`와 비교.
- [ ] **Step 3: 앱 전체 컴파일** — Task 1 Step 4 명령.
- [ ] **Step 4: 커밋** — "Rewrite onboarding as a single sheet"

### Task 8: 앱 셸 — 창 관리, 메뉴, URL, 로그인 항목

**Files:**
- Create: `macos/FreeDNSApp/Screens.swift`, `macos/FreeDNSApp/WindowCoordinator.swift`
- Modify: `macos/FreeDNSApp/FreeDNSApp.swift` (다시 씀), `macos/FreeDNSApp/DaemonClient.swift` (`WindowCoordinator` 클래스를 새 파일로 이동 후 수정, 아래 API 추가)

**Interfaces:**
- Consumes: Task 1~7 전부, Task 3 리소스.
- Produces (DaemonClient):
  - `@Published var wireGuardServer: WireGuardServerLabel?` — init과 `.conf` 가져오기 성공 뒤 `exit.conf`를 읽어 `WireGuardServerLabel.parse`.
  - `func chooseServer(_ choice: ServerChoice)` — `saveConfig(choice.applied(to: config))`.
  - `loadConfig` 성공 시 `ServerChoice.normalized(cfg)`가 nil이 아니면 그 값을 한 번 저장.
  - `setLaunchAtLogin(_:)`: 지금 LaunchAgent 처리에 더해 `SMAppService.mainApp.register()`/`unregister()`(실패는 `lastErrorMessage`에 기록, LaunchAgent 결과와 별개로 무시하지 않는다).
  - 메뉴 추적: `NSMenu.didBeginTrackingNotification`/`didEndTrackingNotification`을 구독해 `setMenuVisible(true/false)`.
- Produces (WindowCoordinator): `showMainWindow(client:)`, `showSettings(client:tab: SettingsTab? = nil)`, `showOnboarding(client:isFirstRun:)`(메인 창에 `beginSheet`), `confirmQuit(client:)`.
- Produces (App): `AppDelegate.application(_:open:)`이 `AppRoute`로 메인/설정을 연다.

- [ ] **Step 1: Screens.swift** — `MainScreen`, `SettingsScreen(tab:)`, `OnboardingScreen` 컨테이너: `@ObservedObject var client: DaemonClient`로 Task 5~7의 모델·액션을 만든다(액션은 지금 `DaemonClient` 메서드에 연결: `toggle`, `chooseServer`, `testExternalProxy`, 프록시 저장은 지금 `saveExternalProxyDraft`가 하던 `saveConfig`, `importWireGuardExitConfig`, 고급 적용은 지금 `AdvancedNetworkInput` 파싱 + `saveConfig`, `openRecoveryLog`, `resetSession`, `openExtensionFolder`, `copyExtensionFolderPath`, `copyExtensionsURL`, `openExtensionsPage(in:)`, `setLaunchAtLogin`).
- [ ] **Step 2: WindowCoordinator.swift**
  - 메인 창: 스타일·투명 제목 막대·`isMovableByWindowBackground`는 지금과 같고, `backgroundColor`/`isOpaque`는 기본값(시스템 창 배경), 제목 "샛길", 크기 `MainWindowView.windowSize`, 크기 조절 불가.
  - 설정 창: `NSWindow` + `NSToolbar(identifier: "settings")`, 델리게이트가 `SettingsTab.allCases`를 선택 가능 항목으로(`NSToolbarItem` 이미지 `NSImage(systemSymbolName: tab.symbol)`, 라벨 rawValue), `toolbarStyle = .preference`, 제목 = 탭 이름. 탭 전환 시 `NSHostingController(rootView: SettingsScreen(tab:))`로 교체하고 `sizingOptions = .preferredContentSize`로 높이를 맞춘다(`animate: true`). 닫기·최소화만.
  - 온보딩: 메인 창을 띄운 뒤 `mainWindow.beginSheet(sheet)`. 시트 폭 360, 높이는 내용.
  - `confirmQuit`: `NSAlert` messageText "샛길을 종료하면 우회가 중단됩니다.", 버튼 "종료"(첫 번째, `hasDestructiveAction`), "취소" → 종료면 `client.quitAll()`.
  - 활성화 정책 전환·`reportVisibility()`는 지금 규칙 그대로(설정 창도 포함).
- [ ] **Step 3: FreeDNSApp.swift**
  - `@main struct SaetgilApp: App`, `MenuBarExtra { MenuBarMenu(client:) } label: { Image(nsImage: glyph) }.menuBarExtraStyle(.menu)`. 라벨 이미지: `MenuBarGlyph(client.effectiveState)` PDF를 `NSImage(contentsOf:)`로 읽고 `isTemplate = true`, 접근성 라벨 "샛길: \(state.menuLabel)".
  - `MenuBarMenu` 항목은 스펙 4.3 그대로: 비활성 `Text("샛길")`, `Text(state.menuLabel)`, `Divider`, `Button(on ? "연결 해제" : "연결")`, 비활성 "브라우저 확장: 연결됨/연결 해제됨", `Menu("서버")` 안에 `Picker`(inline) — WireGuard 항목 제목은 `"WireGuard · \(wireGuardServer?.countryName ?? wireGuardServer?.name ?? "")"`(값 없으면 "WireGuard"), `Divider`, "샛길 열기", "설정…" ⌘,, `Divider`, "샛길 종료" ⌘Q → `confirmQuit`.
  - `AppDelegate`: 지금처럼 시작 시 메인 창, `application(_:open:)`에서 `AppRoute`.
  - `MenuPopoverView`, `WindowVisibilityReporter` 삭제.
- [ ] **Step 4: 설치해 확인** — `/usr/bin/env -i HOME="$HOME" USER="$USER" LOGNAME="$USER" PATH="/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin" /bin/bash scripts/build-app.sh` 성공. 확인(사용자 화면을 쓰지 않는 것만):
  - `open "saetgil://settings"` 후 `osascript -e 'tell application "System Events" to get name of every window of (first process whose bundle identifier is "dev.hyeonm9.freedns")'`에 "연결"/"일반" 등 설정 창 제목이 보임.
  - `/Applications/Saetgil.app/Contents/MacOS/freednsd ctl --json '{"cmd":"metrics"}'` 응답 `ok:true`.
  - 메뉴 막대 아이콘 리소스: `ls /Applications/Saetgil.app/Contents/Resources/MenuBar`.
- [ ] **Step 5: 커밋** — "Wire the new windows, menu bar menu and saetgil:// links"

### Task 9: 옛 UI 정리

**Files:**
- Delete: `macos/FreeDNSApp/LucideIcons.swift`, `macos/FreeDNSApp/Theme.swift`, `macos/FreeDNSApp/LegacyMainWindowView.swift`, `macos/FreeDNSApp/LegacyOnboardingView.swift`, `macos/Resources/RefractedGlass/`, `macos/Resources/Assets/` (dial), `macos/Resources/Fonts/`, `macos/Resources/Lucide-LICENSE.txt`, `scripts/render-dial-assets.py`
- Modify: `scripts/build-app.sh` (글꼴·Lucide·RefractedGlass 복사 줄과 `FONTS_DIR` 삭제)

- [ ] **Step 1: 삭제 후 참조 검사** — `rg -n "FreeDNSTheme|Lucide|SUIT|RefractedGlass|dial_|Legacy(Main|Onboarding)" macos scripts` → 결과 없음.
- [ ] **Step 2: 문구 검사** — `rg -n '"[^"]*FreeDNS[^"]*"' macos/FreeDNSApp` → 사용자에게 보이는 문자열 없음(남는 것은 경로 `Application Support/FreeDNS`, 큐 라벨 같은 내부 식별자뿐). `rg -n "출구" macos extension` → 없음.
- [ ] **Step 3: 빌드·테스트** — Task 8 Step 4 설치 명령, `bash scripts/test-swift.sh`, `bash scripts/snapshot-ui.sh /tmp/saetgil-snap` 성공.
- [ ] **Step 4: 커밋** — "Remove the custom glass theme, Lucide icons and SUIT fonts"

### Task 10: 확장 팝업과 문구

**Files:**
- Create: `extension/popup-text.js`, `extension/tests/popup-text.test.cjs`
- Modify: `extension/popup.html`, `extension/popup.js`, `extension/manifest.json` (`name` "샛길", `description` "샛길 브라우저 연결 확장", `action.default_title` "샛길"), `extension/background.js:157-158` (배지 문구), `extension/background.js` onMessage(`freedns_open_app`), `extension/tests/background.test.cjs` (제목 기대값), `scripts/build-app.sh` (`popup-text.js` 복사), `.github/workflows/ci.yml` (새 테스트 실행)

**Interfaces:**
- Produces (`popup-text.js`, `globalThis.SaetgilPopupText`):
  - `connectionBlock(status) -> { tone: "ok"|"warn"|"err"|"off", title, rows: [[label, value]] }`
  - `siteBlock(host, site) -> { tone: "ok"|"warn", title, subtitle } | null`
- 백그라운드 메시지: `{ type: "freedns_open_app", target: "main"|"settings" }` → `sendNmRequest({ cmd: "open_app", target })`, 응답 `{ ok }`.

- [ ] **Step 1: 실패하는 테스트 `popup-text.test.cjs`** (vm으로 `popup-text.js` 로드):
  - 정상: `connectionBlock({active:true, daemonReachable:true, proxyConflict:false, nmConnected:true, statusPort:43127, bypassCount:3})` → `{tone:"ok", title:"샛길 연결됨", rows:[["연결","네이티브 호스트"],["포트","43127"],["제외","도메인 3개"]]}`.
  - `nmConnected:false` → 연결 "HTTP 폴백"; `statusPort:0` → 포트 "-".
  - `proxyConflict:true` → `tone:"warn"`, title "다른 프록시 확장과 충돌"; `daemonReachable:false` → `"err"`, "응답 없음"; `active:false`(그 밖 정상) → `"off"`, "연결 해제됨"; `null` → `"err"`, "응답 없음".
  - `siteBlock("libgen.is", {ipBlock:true, geo451:false})` → `{tone:"warn", title:"이 사이트: IP 차단", subtitle:"libgen.is · 서버 경유 필요"}`; geo451 → title "이 사이트: 접속 제한(451)" 같은 부제; 둘 다 false → `{tone:"ok", title:"이 사이트: 정상", subtitle:"example.com"}`; host 없음 → `null`.
  - `background.test.cjs`: 배지 제목 기대값을 "샛길: 이 사이트는 IP 차단으로 연결되지 않습니다 (서버 필요)", "샛길: 이 사이트가 한국 접속을 막고 있습니다 (451, 서버 필요)"로, 전역 제목 'FreeDNS Connector' → '샛길'. 새 테스트 `freedns_open_app forwards a settings target to the native host`: 메시지 후 `sentPayloads`에 `{cmd:"open_app", target:"settings"}`가 있고 응답 `ok:true`(nmReply로 `{ok:true}`), 대상이 `"quit"`이면 NM으로 보내지 않고 `{ok:false}`.
- [ ] **Step 2: 실패 확인** — `node --test extension/tests/` → 실패.
- [ ] **Step 3: 구현**
  - `popup-text.js` 순수 함수.
  - `popup.html`: 스펙 4.5 구조(머리글 = `icons/icon-32.png` 20px + "샛길" + 톱니 버튼, 블록 1, 블록 2, 아래 붙은 두 버튼 "다시 동기화" / "샛길 열기"), 300px, `prefers-color-scheme` 두 벌, 시안 `extension-popup.png`의 색·간격(흰/`#1e1e1f` 바탕, 보조 글자 `#6e6e73`/`#a1a1a6`, 체크 아이콘 원 `#1f9d55`/`#32d74b`, 주의 `#b25e00`/`#ff9f0a`, 강조 버튼 `#0a66ff`/`#0a84ff`, 버튼 모서리 6px). 아이콘(체크·느낌표·톱니)은 인라인 SVG.
  - `popup.js`: 기존 상태·사이트 조회 흐름은 유지하고 표시를 `SaetgilPopupText`로, 톱니 → `freedns_open_app` settings, "샛길 열기" → main(보낸 뒤 `window.close()`).
- [ ] **Step 4: 통과 확인** — `node --test extension/tests/` PASS. 시각 확인: `extension/popup.html`을 화면 밖 WKWebView로 스냅샷(시안 때 쓴 `snap` 방식, `chrome.*` 없는 상태라 기본 문구) 후 `extension-popup.png`와 비교.
- [ ] **Step 5: 커밋** — "Redesign the extension popup and rename it to 샛길"

### Task 11: 마무리 검증

- [ ] **Step 1: 전체 테스트** — `cargo test --locked --workspace -- --skip test_live_`, `bash scripts/test-swift.sh`, `node --test extension/tests/`, `bash scripts/tests/uninstall-test.sh`, `bash scripts/tests/migrate-test.sh` 모두 PASS.
- [ ] **Step 2: 실제 설치 이전** — 지금 `/Applications/FreeDNS.app` 설치본 위에 Task 8 Step 4 설치 명령 실행. 확인: `/Applications/FreeDNS.app` 없음, `plutil -extract ProgramArguments.0 raw ~/Library/LaunchAgents/dev.hyeonm9.freedns.daemon.plist` → `/Applications/Saetgil.app/Contents/MacOS/freednsd`, `freednsd ctl --json '{"cmd":"metrics"}'`의 `ext_connected:true`, `wg_exit_state:"up"`.
- [ ] **Step 3: 확장 다시 불러오기** — Aside `chrome://extensions`에서 확장 새로고침(`mcp__aside_repl`), 확장 이름이 "샛길"인지 확인.
- [ ] **Step 4: 아이콘 확인** — `ictool`로 설치된 `Saetgil.icon` 6가지 스타일 렌더, `NSWorkspace.shared.icon(forFile: "/Applications/Saetgil.app")`를 화면 밖에서 그려 지금 아이콘 스타일(투명 라이트)에서 Y자 아이콘이 보이는지 확인.
- [ ] **Step 5: bench** — `cargo run -p freedns-bench --release`의 앱 관련 항목(T3-4b 포함) PASS.
- [ ] **Step 6: 핸드오프 문서** — `~/Desktop/FreeDNS-이어서-할-작업.md`에 8차 섹션(샛길 리디자인 완료, 새 경로, 남은 일) 추가.
