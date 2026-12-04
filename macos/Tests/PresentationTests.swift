import Foundation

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
    let jp = WireGuardServerLabel(name: "JP-FREE#32", countryCode: "JP")
    let bare = WireGuardServerLabel(name: "vpn.example.com", countryCode: nil)
    checkEqual(ServerChoice.wireGuard.menuTitle(wireGuard: jp), "WireGuard · 일본", "menu title country")
    checkEqual(ServerChoice.wireGuard.menuTitle(wireGuard: bare), "WireGuard · vpn.example.com", "menu title name")
    checkEqual(ServerChoice.wireGuard.menuTitle(wireGuard: nil), "WireGuard", "menu title no config")
    checkEqual(ServerChoice.proxy.menuTitle(wireGuard: jp), "프록시", "menu title proxy")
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
    checkEqual(ServerCardText(choice: .wireGuard, wireGuard: jp, hasWireGuardConfig: true, wireGuardState: "up", wireGuardError: "", proxyURL: ""),
               ServerCardText(title: "일본 · JP-FREE#32", subtitle: "WireGuard 서버", isWarning: false), "wg up")
    checkEqual(ServerCardText(choice: .wireGuard, wireGuard: jp, hasWireGuardConfig: true, wireGuardState: "connecting", wireGuardError: "", proxyURL: ""),
               ServerCardText(title: "일본 · JP-FREE#32", subtitle: "연결 중…", isWarning: false), "wg connecting")
    checkEqual(ServerCardText(choice: .wireGuard, wireGuard: jp, hasWireGuardConfig: true, wireGuardState: "off", wireGuardError: "", proxyURL: ""),
               ServerCardText(title: "일본 · JP-FREE#32", subtitle: "연결 안 됨", isWarning: true), "wg off")
    checkEqual(ServerCardText(choice: .wireGuard, wireGuard: jp, hasWireGuardConfig: true, wireGuardState: "down", wireGuardError: "", proxyURL: ""),
               ServerCardText(title: "일본 · JP-FREE#32", subtitle: "연결 안 됨", isWarning: true), "wg down")
    checkEqual(ServerCardText(choice: .wireGuard, wireGuard: jp, hasWireGuardConfig: true, wireGuardState: "error", wireGuardError: "", proxyURL: ""),
               ServerCardText(title: "일본 · JP-FREE#32", subtitle: "오류", isWarning: true), "wg error state without message")
    checkEqual(ServerCardText(choice: .wireGuard, wireGuard: nil, hasWireGuardConfig: false, wireGuardState: "off", wireGuardError: "", proxyURL: ""),
               ServerCardText(title: "WireGuard", subtitle: "구성 파일 필요", isWarning: true), "wg missing")
    checkEqual(ServerCardText(choice: .wireGuard, wireGuard: jp, hasWireGuardConfig: true, wireGuardState: "connecting", wireGuardError: "핸드셰이크 실패", proxyURL: ""),
               ServerCardText(title: "일본 · JP-FREE#32", subtitle: "핸드셰이크 실패", isWarning: true), "wg error text wins")
    checkEqual(ServerCardText(choice: .proxy, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "", proxyURL: "https://p.example.net:8443"),
               ServerCardText(title: "p.example.net", subtitle: "프록시 서버", isWarning: false), "proxy")
    checkEqual(ServerCardText(choice: .proxy, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "", proxyURL: ""),
               ServerCardText(title: "프록시", subtitle: "서버 주소 필요", isWarning: true), "proxy empty")
    checkEqual(ServerCardText(choice: .proxy, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "",
                              proxyURL: "https://p.example.net:8443", proxyError: "프록시 서버에 연결할 수 없음"),
               ServerCardText(title: "p.example.net", subtitle: "프록시 서버에 연결할 수 없음", isWarning: true),
               "proxy error")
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
    checkEqual([c.total, c.doh, c.local, c.server], [12, 3, 6, 3], "total = sum, local = split+upgrade, server = stage2+451")
}

func testExtensionStatus() {
    checkEqual(ExtensionStatus.evaluate(connected: false, reportedVersion: "1.0.4", bundledVersion: "1.0.4"),
               .disconnected, "disconnected ignores matching version")
    checkEqual(ExtensionStatus.evaluate(connected: true, reportedVersion: "1.0.4", bundledVersion: "1.0.4"),
               .connected, "matching version is connected")
    checkEqual(ExtensionStatus.evaluate(connected: true, reportedVersion: "1.0.3", bundledVersion: "1.0.4"),
               .reloadNeeded, "mismatched version needs reload")
    checkEqual(ExtensionStatus.evaluate(connected: true, reportedVersion: nil, bundledVersion: "1.0.4"),
               .reloadNeeded, "missing reported version while connected needs reload")
    checkEqual(ExtensionStatus.evaluate(connected: true, reportedVersion: " ", bundledVersion: "1.0.4"),
               .reloadNeeded, "empty reported version while connected needs reload")
    checkEqual(ExtensionStatus.evaluate(connected: true, reportedVersion: nil, bundledVersion: nil),
               .connected, "missing bundled version falls back to connected")

    checkEqual(ExtensionStatus.connected.label, "연결됨", "connected label")
    checkEqual(ExtensionStatus.disconnected.label, "연결 해제됨", "disconnected label")
    checkEqual(ExtensionStatus.reloadNeeded.label, "새로고침 필요", "reloadNeeded label")
    checkEqual([ExtensionStatus.disconnected.isWarning, ExtensionStatus.connected.isWarning, ExtensionStatus.reloadNeeded.isWarning],
               [false, false, true], "only reloadNeeded is warning")

    let manifest = Data(#"{"manifest_version":3,"version":"1.0.4"}"#.utf8)
    checkEqual(parseExtensionManifestVersion(manifest), "1.0.4", "parses manifest version")
    check(parseExtensionManifestVersion(Data("{}".utf8)) == nil, "missing version returns nil")
    check(parseExtensionManifestVersion(Data("not json".utf8)) == nil, "invalid json returns nil")

    checkEqual(parseExtensionBuildHash(Data(#"{"content_hash":"3f2a9c01b7e4d561"}"#.utf8)), "3f2a9c01b7e4d561", "parses build hash")
    check(parseExtensionBuildHash(Data(#"{"content_hash":""}"#.utf8)) == nil, "empty build hash returns nil")
    check(parseExtensionBuildHash(Data("{}".utf8)) == nil, "missing build hash returns nil")
}
func testAppAppearance() {
    checkEqual(AppAppearance.allCases.map(\.rawValue), ["system", "light", "dark"], "stored values")
    checkEqual(AppAppearance(rawValue: "dark"), .dark, "reads a stored choice")
    checkEqual(AppAppearance(rawValue: "sepia") == nil, true, "unknown stored value is rejected")
    checkEqual(AppAppearance.allCases.map(\.title), ["시스템", "라이트", "다크"], "titles")
}
