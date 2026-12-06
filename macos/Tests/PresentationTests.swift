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
    checkEqual(fixed?.vpngate_exit_enabled, false, "normalize keeps wg over vpngate")
    checkEqual(fixed?.external_proxy_enabled, false, "normalize drops proxy")
    checkEqual(ServerChoice.normalized(AppConfig()) == nil, true, "nothing to fix")
    let proxy = ServerChoice.proxy.applied(to: both)
    checkEqual([proxy.external_proxy_enabled, proxy.wireguard_exit_enabled, proxy.vpngate_exit_enabled], [true, false, false], "proxy")
    let off = ServerChoice.off.applied(to: both)
    checkEqual([off.external_proxy_enabled, off.wireguard_exit_enabled, off.vpngate_exit_enabled], [false, false, false], "off")
    checkEqual(ServerChoice.allCases.map(\.title), ["끔", "WireGuard", "VPN Gate", "프록시"], "titles")
    let jp = WireGuardServerLabel(name: "JP-FREE#32", countryCode: "JP")
    let bare = WireGuardServerLabel(name: "vpn.example.com", countryCode: nil)
    checkEqual(ServerChoice.wireGuard.menuTitle(wireGuard: jp), "WireGuard · 일본", "menu title country")
    checkEqual(ServerChoice.wireGuard.menuTitle(wireGuard: bare), "WireGuard · vpn.example.com", "menu title name")
    checkEqual(ServerChoice.wireGuard.menuTitle(wireGuard: nil), "WireGuard", "menu title no config")
    checkEqual(ServerChoice.proxy.menuTitle(wireGuard: jp), "프록시", "menu title proxy")
}

func vpnGateChoiceTurnsOffOtherServers() {
    var both = AppConfig()
    both.wireguard_exit_enabled = true
    both.external_proxy_enabled = true
    let vg = ServerChoice.vpnGate.applied(to: both)
    checkEqual([vg.vpngate_exit_enabled, vg.wireguard_exit_enabled, vg.external_proxy_enabled],
               [true, false, false], "vpnGate turns off wg and proxy")
    checkEqual(ServerChoice(config: vg), .vpnGate, "config reads back as vpnGate")
}

func normalizedKeepsWireGuardOverVpnGate() {
    var both = AppConfig()
    both.wireguard_exit_enabled = true
    both.vpngate_exit_enabled = true
    let fixed = ServerChoice.normalized(both)
    checkEqual(fixed?.wireguard_exit_enabled, true, "wg wins over vpngate")
    checkEqual(fixed?.vpngate_exit_enabled, false, "vpngate cleared when wg set")
    checkEqual(fixed?.external_proxy_enabled, false, "proxy stays false")

    var allThree = AppConfig()
    allThree.wireguard_exit_enabled = true
    allThree.vpngate_exit_enabled = true
    allThree.external_proxy_enabled = true
    let fixedThree = ServerChoice.normalized(allThree)
    checkEqual([fixedThree?.wireguard_exit_enabled, fixedThree?.vpngate_exit_enabled, fixedThree?.external_proxy_enabled],
               [true, false, false], "all three keeps only wg")

    var vgAndProxy = AppConfig()
    vgAndProxy.vpngate_exit_enabled = true
    vgAndProxy.external_proxy_enabled = true
    checkEqual(ServerChoice(config: vgAndProxy), .vpnGate, "vpngate wins over proxy")
    let fixedVgProxy = ServerChoice.normalized(vgAndProxy)
    checkEqual([fixedVgProxy?.wireguard_exit_enabled, fixedVgProxy?.vpngate_exit_enabled, fixedVgProxy?.external_proxy_enabled],
               [false, true, false], "normalize keeps vpngate over proxy")

    var onlyVg = AppConfig()
    onlyVg.vpngate_exit_enabled = true
    checkEqual(ServerChoice.normalized(onlyVg) == nil, true, "single vpngate flag needs no normalization")
}

func menuTitleShowsUniversityOrHomeLine() {
    checkEqual(ServerChoice.vpnGate.menuTitle(wireGuard: nil, vpnGate: VpnGateLabel(academic: true)),
               "VPN Gate · 일본 (대학)", "academic menu title")
    checkEqual(ServerChoice.vpnGate.menuTitle(wireGuard: nil, vpnGate: VpnGateLabel(academic: false)),
               "VPN Gate · 일본 (개인 회선)", "home line menu title")
    checkEqual(ServerChoice.vpnGate.menuTitle(wireGuard: nil, vpnGate: nil),
               "VPN Gate", "non-up menu title")
    checkEqual(VpnGateLabel(state: "up", academic: true), VpnGateLabel(academic: true), "label when up academic")
    checkEqual(VpnGateLabel(state: "up", academic: false), VpnGateLabel(academic: false), "label when up home line")
    checkEqual(VpnGateLabel(state: "off", academic: false) == nil, true, "no label when off")
    checkEqual(VpnGateLabel(state: "connecting", academic: false) == nil, true, "no label when connecting")
    checkEqual(VpnGateLabel(state: "error", academic: false) == nil, true, "no label when error")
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
    checkEqual(ServerCardText(choice: .vpnGate, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "", proxyURL: "",
                              vpnGateState: "up", vpnGateServer: "public-vpn-65", vpnGateAcademic: true, vpnGateError: ""),
               ServerCardText(title: "VPN Gate", subtitle: "일본 (대학)", isWarning: false), "vpngate up academic")
    checkEqual(ServerCardText(choice: .vpnGate, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "", proxyURL: "",
                              vpnGateState: "up", vpnGateServer: "public-vpn-102", vpnGateAcademic: false, vpnGateError: ""),
               ServerCardText(title: "VPN Gate", subtitle: "일본 (개인 회선)", isWarning: false), "vpngate up home line")
    checkEqual(ServerCardText(choice: .vpnGate, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "", proxyURL: "",
                              vpnGateState: "connecting", vpnGateServer: "", vpnGateAcademic: false, vpnGateError: ""),
               ServerCardText(title: "VPN Gate", subtitle: "연결 중…", isWarning: false), "vpngate connecting")
    checkEqual(ServerCardText(choice: .vpnGate, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "", proxyURL: "",
                              vpnGateState: "off", vpnGateServer: "", vpnGateAcademic: false, vpnGateError: ""),
               ServerCardText(title: "VPN Gate", subtitle: "연결 안 됨", isWarning: true), "vpngate off")
    checkEqual(ServerCardText(choice: .vpnGate, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "", proxyURL: "",
                              vpnGateState: "error", vpnGateServer: "", vpnGateAcademic: false, vpnGateError: ""),
               ServerCardText(title: "VPN Gate", subtitle: "오류", isWarning: true), "vpngate error state without message")
    checkEqual(ServerCardText(choice: .vpnGate, wireGuard: nil, hasWireGuardConfig: false, wireGuardError: "", proxyURL: "",
                              vpnGateState: "error", vpnGateServer: "", vpnGateAcademic: false, vpnGateError: "서버 목록을 받지 못했습니다"),
               ServerCardText(title: "VPN Gate", subtitle: "서버 목록을 받지 못했습니다", isWarning: true), "vpngate error text wins")
}

func testVpnGateModelDecoding() {
    let defaultCfg = AppConfig()
    checkEqual(defaultCfg.vpngate_academic_only, false, "AppConfig() default vpngate_academic_only")

    let emptyCfg = try! JSONDecoder().decode(AppConfig.self, from: Data("{}".utf8))
    checkEqual(emptyCfg.vpngate_exit_enabled, false, "default vpngate_exit_enabled")
    checkEqual(emptyCfg.vpngate_server, "", "default vpngate_server")
    checkEqual(emptyCfg.vpngate_academic_only, false, "default vpngate_academic_only")
    let enabledCfg = try! JSONDecoder().decode(AppConfig.self, from: Data(#"{"vpngate_exit_enabled":true,"vpngate_server":"public-vpn-65","vpngate_academic_only":true}"#.utf8))
    checkEqual(enabledCfg.vpngate_exit_enabled, true, "decodes vpngate_exit_enabled")
    checkEqual(enabledCfg.vpngate_server, "public-vpn-65", "decodes vpngate_server")
    checkEqual(enabledCfg.vpngate_academic_only, true, "decodes vpngate_academic_only")
    let roundTripped = try! JSONDecoder().decode(AppConfig.self, from: JSONEncoder().encode(enabledCfg))
    checkEqual(roundTripped.vpngate_academic_only, true, "round-trips vpngate_academic_only")

    // Switching server choice away from VPN Gate preserves vpngate_server and vpngate_academic_only.
    var withPicked = enabledCfg
    withPicked = ServerChoice.off.applied(to: withPicked)
    checkEqual(withPicked.vpngate_server, "public-vpn-65", "off preserves vpngate_server")
    checkEqual(withPicked.vpngate_academic_only, true, "off preserves vpngate_academic_only")
    withPicked = ServerChoice.wireGuard.applied(to: withPicked)
    checkEqual(withPicked.vpngate_server, "public-vpn-65", "wireGuard preserves vpngate_server")
    checkEqual(withPicked.vpngate_academic_only, true, "wireGuard preserves vpngate_academic_only")
    withPicked = ServerChoice.proxy.applied(to: withPicked)
    checkEqual(withPicked.vpngate_server, "public-vpn-65", "proxy preserves vpngate_server")
    checkEqual(withPicked.vpngate_academic_only, true, "proxy preserves vpngate_academic_only")
    withPicked = ServerChoice.vpnGate.applied(to: withPicked)
    checkEqual(withPicked.vpngate_academic_only, true, "vpnGate preserves vpngate_academic_only")

    let withPing = try! JSONDecoder().decode(
        VpnGateServerInfo.self,
        from: Data(#"{"host":"public-vpn-65","academic":true,"speed_bps":123456789,"sessions":40,"ping_ms":5}"#.utf8)
    )
    checkEqual(withPing, VpnGateServerInfo(host: "public-vpn-65", academic: true, speed_bps: 123_456_789, sessions: 40, ping_ms: 5), "decodes VpnGateServerInfo with ping")
    let nullPing = try! JSONDecoder().decode(
        VpnGateServerInfo.self,
        from: Data(#"{"host":"public-vpn-102","academic":false,"speed_bps":800000,"sessions":12,"ping_ms":null}"#.utf8)
    )
    checkEqual(nullPing, VpnGateServerInfo(host: "public-vpn-102", academic: false, speed_bps: 800_000, sessions: 12, ping_ms: nil), "decodes VpnGateServerInfo with null ping")
    let omittedPing = try! JSONDecoder().decode(
        VpnGateServerInfo.self,
        from: Data(#"{"host":"public-vpn-103","academic":false,"speed_bps":1000000,"sessions":1}"#.utf8)
    )
    checkEqual(omittedPing.ping_ms, nil, "decodes VpnGateServerInfo with omitted ping")

    let emptyMetrics = try! JSONDecoder().decode(MetricsSnapshot.self, from: Data("{}".utf8))
    checkEqual([emptyMetrics.vpngate_state, emptyMetrics.vpngate_server, emptyMetrics.vpngate_error],
               ["off", "", ""], "default vpngate metrics strings")
    checkEqual(emptyMetrics.vpngate_academic, false, "default vpngate_academic")

    let json = #"{"vpngate_state":"up","vpngate_server":"public-vpn-65","vpngate_academic":true,"vpngate_error":"no VPN Gate server available"}"#
    let decoded = try! JSONDecoder().decode(MetricsSnapshot.self, from: Data(json.utf8))
    checkEqual([decoded.vpngate_state, decoded.vpngate_server, decoded.vpngate_error],
               ["up", "public-vpn-65", "no VPN Gate server available"], "decodes vpngate metrics strings")
    checkEqual(decoded.vpngate_academic, true, "decodes vpngate_academic")
}

func testAppRoute() {
    checkEqual(AppRoute(url: URL(string: "saetgil://main")!), .main, "main")
    checkEqual(AppRoute(url: URL(string: "saetgil://settings")!), .settings(nil), "settings")
    checkEqual(AppRoute(url: URL(string: "saetgil://settings/")!), .settings(nil), "settings trailing slash")
    checkEqual(AppRoute(url: URL(string: "saetgil://settings/general")!), .settings(.general), "settings general")
    checkEqual(AppRoute(url: URL(string: "saetgil://settings/connection")!), .settings(.connection), "settings connection")
    checkEqual(AppRoute(url: URL(string: "saetgil://settings/CONNECTION")!), .settings(.connection), "settings connection case-insensitive")
    checkEqual(AppRoute(url: URL(string: "saetgil://settings/advanced")!), .settings(.advanced), "settings advanced")
    checkEqual(AppRoute(url: URL(string: "saetgil://settings/history")!), .settings(.history), "settings history")
    checkEqual(AppRoute(url: URL(string: "saetgil://settings/unknown")!), .settings(nil), "settings unknown tab")
    checkEqual(AppRoute(url: URL(string: "saetgil://settings/connection/extra")!), .settings(nil), "settings extra path")
    checkEqual(AppRoute(url: URL(string: "saetgil://quit")!) == nil, true, "unknown host")
    checkEqual(AppRoute(url: URL(string: "https://settings")!) == nil, true, "other scheme")
    checkEqual(AppRoute(url: URL(string: "https://settings/connection")!) == nil, true, "other scheme with tab")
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

func testVpnGateServerPicker() {
    // Speed formatting: <1 Mbps under 1_000_000, rounded integer Mbps otherwise.
    checkEqual(VpnGateServerPicker.speedText(bps: 0), "<1 Mbps", "speed 0")
    checkEqual(VpnGateServerPicker.speedText(bps: 499_999), "<1 Mbps", "speed <0.5M")
    checkEqual(VpnGateServerPicker.speedText(bps: 999_999), "<1 Mbps", "speed 999_999")
    checkEqual(VpnGateServerPicker.speedText(bps: 1_000_000), "1 Mbps", "speed 1M")
    checkEqual(VpnGateServerPicker.speedText(bps: 1_499_999), "1 Mbps", "speed rounds down")
    checkEqual(VpnGateServerPicker.speedText(bps: 1_500_000), "2 Mbps", "speed rounds up at .5")
    checkEqual(VpnGateServerPicker.speedText(bps: 12_400_000), "12 Mbps", "speed 12.4M")
    checkEqual(VpnGateServerPicker.speedText(bps: 12_500_000), "13 Mbps", "speed 12.5M")
    checkEqual(VpnGateServerPicker.speedText(bps: 123_456_789), "123 Mbps", "speed 123M")

    let academic = VpnGateServerInfo(host: "public-vpn-65", academic: true, speed_bps: 12_000_000, sessions: 40, ping_ms: 5)
    let homeLine = VpnGateServerInfo(host: "public-vpn-102", academic: false, speed_bps: 500_000, sessions: 3, ping_ms: nil)

    checkEqual(
        VpnGateServerPicker.serverLabel(academic, connectedHost: "", state: "off"),
        "public-vpn-65 · 대학 · 12 Mbps · 접속 40명",
        "academic server label"
    )
    checkEqual(
        VpnGateServerPicker.serverLabel(homeLine, connectedHost: "", state: "off"),
        "public-vpn-102 · 개인 회선 · <1 Mbps · 접속 3명",
        "home line <1 Mbps server label"
    )
    checkEqual(
        VpnGateServerPicker.serverLabel(academic, connectedHost: "public-vpn-65", state: "up"),
        "public-vpn-65 · 대학 · 12 Mbps · 접속 40명 · 사용 중",
        "in use suffix when up and host matches"
    )
    for nonUpState in ["off", "connecting", "error"] {
        checkEqual(
            VpnGateServerPicker.serverLabel(academic, connectedHost: "public-vpn-65", state: nonUpState),
            "public-vpn-65 · 대학 · 12 Mbps · 접속 40명",
            "no in-use suffix when state is \(nonUpState)"
        )
    }

    // Options list preserves daemon order and keeps unlisted chosen host selectable.
    let emptyWithUnlisted = VpnGateServerPicker.options(
        servers: [],
        selectedHost: "vpn123",
        connectedHost: "",
        state: "off"
    )
    checkEqual(emptyWithUnlisted, [
        VpnGateServerPicker.Option(value: "", label: "자동 (대학 우선)"),
        VpnGateServerPicker.Option(value: "vpn123", label: "vpn123 (목록에 없음)"),
    ], "empty list keeps selected unlisted host")

    let populatedWithUnlisted = VpnGateServerPicker.options(
        servers: [academic, homeLine],
        selectedHost: "vpn123",
        connectedHost: "public-vpn-65",
        state: "up"
    )
    checkEqual(populatedWithUnlisted, [
        VpnGateServerPicker.Option(value: "", label: "자동 (대학 우선)"),
        VpnGateServerPicker.Option(
            value: "public-vpn-65",
            label: "public-vpn-65 · 대학 · 12 Mbps · 접속 40명 · 사용 중",
            shortLabel: "public-vpn-65 · 대학"
        ),
        VpnGateServerPicker.Option(
            value: "public-vpn-102",
            label: "public-vpn-102 · 개인 회선 · <1 Mbps · 접속 3명",
            shortLabel: "public-vpn-102 · 개인 회선"
        ),
        VpnGateServerPicker.Option(value: "vpn123", label: "vpn123 (목록에 없음)"),
    ], "populated list order + in-use + unlisted")

    let populatedMatchingSelected = VpnGateServerPicker.options(
        servers: [academic, homeLine],
        selectedHost: "public-vpn-65",
        connectedHost: "public-vpn-65",
        state: "up"
    )
    checkEqual(populatedMatchingSelected.count, 3, "no duplicate unlisted entry when selected is in list")

    // academicOnly: automatic label changes, home-line servers are filtered unless selected.
    checkEqual(VpnGateServerPicker.automaticTitle(academicOnly: false), "자동 (대학 우선)", "automatic title default")
    checkEqual(VpnGateServerPicker.automaticTitle(academicOnly: true), "자동", "automatic title academicOnly")

    let otherHomeLine = VpnGateServerInfo(host: "public-vpn-204", academic: false, speed_bps: 2_000_000, sessions: 5, ping_ms: nil)
    let academicOnlyAuto = VpnGateServerPicker.options(
        servers: [academic, homeLine, otherHomeLine],
        selectedHost: "",
        connectedHost: "public-vpn-65",
        state: "up",
        academicOnly: true
    )
    checkEqual(academicOnlyAuto, [
        VpnGateServerPicker.Option(value: "", label: "자동"),
        VpnGateServerPicker.Option(
            value: "public-vpn-65",
            label: "public-vpn-65 · 대학 · 12 Mbps · 접속 40명 · 사용 중",
            shortLabel: "public-vpn-65 · 대학"
        ),
    ], "academicOnly excludes non-selected home-line servers")

    let academicOnlySelectedHome = VpnGateServerPicker.options(
        servers: [academic, homeLine, otherHomeLine],
        selectedHost: "public-vpn-102",
        connectedHost: "public-vpn-65",
        state: "up",
        academicOnly: true
    )
    checkEqual(academicOnlySelectedHome, [
        VpnGateServerPicker.Option(value: "", label: "자동"),
        VpnGateServerPicker.Option(
            value: "public-vpn-65",
            label: "public-vpn-65 · 대학 · 12 Mbps · 접속 40명 · 사용 중",
            shortLabel: "public-vpn-65 · 대학"
        ),
        VpnGateServerPicker.Option(
            value: "public-vpn-102",
            label: "public-vpn-102 · 개인 회선 · <1 Mbps · 접속 3명",
            shortLabel: "public-vpn-102 · 개인 회선"
        ),
    ], "academicOnly preserves selected home-line server and excludes other home-line servers")

    let academicOnlyUnlisted = VpnGateServerPicker.options(
        servers: [academic, homeLine],
        selectedHost: "vpn123",
        connectedHost: "public-vpn-65",
        state: "up",
        academicOnly: true
    )
    checkEqual(academicOnlyUnlisted.last, VpnGateServerPicker.Option(value: "vpn123", label: "vpn123 (목록에 없음)"), "academicOnly keeps unlisted selected host")

    // Fallback notice conditions.
    checkEqual(VpnGateServerPicker.fallbackNotice(selectedHost: "", connectedHost: "public-vpn-65", state: "up"), nil, "auto never shows fallback")
    checkEqual(VpnGateServerPicker.fallbackNotice(selectedHost: "public-vpn-65", connectedHost: "public-vpn-65", state: "up"), nil, "matching host never shows fallback")
    checkEqual(
        VpnGateServerPicker.fallbackNotice(selectedHost: "vpn123", connectedHost: "public-vpn-65", state: "up"),
        "고른 서버를 쓸 수 없어 public-vpn-65 서버로 연결했습니다.",
        "different host while up shows fallback"
    )
    for nonUpState in ["connecting", "off", "error"] {
        checkEqual(
            VpnGateServerPicker.fallbackNotice(selectedHost: "vpn123", connectedHost: "public-vpn-65", state: nonUpState),
            nil,
            "fallback hidden when state is \(nonUpState)"
        )
    }
    checkEqual(VpnGateServerPicker.fallbackNotice(selectedHost: "vpn123", connectedHost: "", state: "up"), nil, "fallback hidden when connected host empty")

    // "Try Again" only where the daemon would actually go back to the pick.
    checkEqual(VpnGateServerPicker.canRetry(selectedHost: "public-vpn-102", servers: [academic, homeLine], academicOnly: false), true, "listed pick can retry")
    checkEqual(VpnGateServerPicker.canRetry(selectedHost: "vpn123", servers: [academic, homeLine], academicOnly: false), false, "unlisted pick cannot retry")
    checkEqual(VpnGateServerPicker.canRetry(selectedHost: "public-vpn-102", servers: [academic, homeLine], academicOnly: true), false, "home-line pick cannot retry while university only")
    checkEqual(VpnGateServerPicker.canRetry(selectedHost: "public-vpn-65", servers: [academic, homeLine], academicOnly: true), true, "university pick can retry while university only")
}
