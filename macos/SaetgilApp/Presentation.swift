import Foundation

// MARK: - Connection state

enum ConnectionState: Equatable {
    case connected
    case connecting
    case off
    case extensionDisconnected
    case error

    /// Mirrors the daemon's reported state plus the app's local reachability knowledge.
    static func from(reachable: Bool, initialCheckDone: Bool, reconnecting: Bool,
                     desiredEnabled: Bool, enabled: Bool, extConnected: Bool) -> ConnectionState {
        if !reachable {
            return (!initialCheckDone || reconnecting) ? .connecting : .error
        }
        if desiredEnabled && !enabled {
            return .connecting
        }
        if !enabled {
            return .off
        }
        if !extConnected {
            return .extensionDisconnected
        }
        return .connected
    }

    var menuLabel: String {
        switch self {
        case .connected: return String(localized: "연결됨")
        case .connecting: return String(localized: "연결 중…")
        case .off: return String(localized: "연결 해제됨")
        case .extensionDisconnected: return String(localized: "브라우저 확장 연결 해제됨")
        case .error: return String(localized: "응답 없음")
        }
    }
}

// MARK: - Status lines

struct StatusLines: Equatable {
    let primary: String
    let secondary: String

    init(primary: String, secondary: String) {
        self.primary = primary
        self.secondary = secondary
    }

    init(_ state: ConnectionState) {
        switch state {
        case .connected:
            primary = String(localized: "연결됨")
            secondary = String(localized: "직접 우회")
        case .connecting:
            primary = String(localized: "연결 중…")
            secondary = ""
        case .off:
            primary = String(localized: "끔")
            secondary = String(localized: "우회하지 않음")
        case .extensionDisconnected:
            primary = String(localized: "연결됨")
            secondary = String(localized: "브라우저 확장 연결 해제됨")
        case .error:
            primary = String(localized: "응답 없음")
            secondary = String(localized: "샛길을 다시 열어 주세요")
        }
    }
}

// MARK: - Server choice

enum ServerChoice: String, CaseIterable, Equatable {
    case off
    case wireGuard
    case vpnGate
    case proxy

    init(config: AppConfig) {
        if config.wireguard_exit_enabled {
            self = .wireGuard
        } else if config.vpngate_exit_enabled {
            self = .vpnGate
        } else if config.external_proxy_enabled {
            self = .proxy
        } else {
            self = .off
        }
    }

    /// Expresses the choice through the config flags, turning off the other server kinds.
    func applied(to config: AppConfig) -> AppConfig {
        var config = config
        config.wireguard_exit_enabled = (self == .wireGuard)
        config.vpngate_exit_enabled = (self == .vpnGate)
        config.external_proxy_enabled = (self == .proxy)
        return config
    }

    var title: String {
        switch self {
        case .off: return String(localized: "끔")
        case .wireGuard: return "WireGuard"
        case .vpnGate: return "VPN Gate"
        case .proxy: return String(localized: "프록시")
        }
    }

    /// Server menu item title (menu bar and main window): WireGuard names the imported server's
    /// country, and VPN Gate shows university vs. home line while connected.
    func menuTitle(wireGuard: WireGuardServerLabel?, vpnGate: VpnGateLabel? = nil) -> String {
        switch self {
        case .wireGuard:
            guard let wireGuard else { return title }
            return "WireGuard · \(wireGuard.countryName ?? wireGuard.name)"
        case .vpnGate:
            guard let vpnGate else { return title }
            return "VPN Gate · \(vpnGate.locationLabel)"
        case .off, .proxy:
            return title
        }
    }

    /// Priority is WireGuard > VPN Gate > Proxy; returns nil when at most one flag is set.
    static func normalized(_ config: AppConfig) -> AppConfig? {
        let enabledCount = [
            config.wireguard_exit_enabled,
            config.vpngate_exit_enabled,
            config.external_proxy_enabled,
        ].filter { $0 }.count
        guard enabledCount > 1 else { return nil }
        return ServerChoice(config: config).applied(to: config)
    }
}

// MARK: - VPN Gate label

struct VpnGateLabel: Equatable {
    let academic: Bool

    init(academic: Bool) {
        self.academic = academic
    }

    /// Only yields a label when state == "up" so non-up states don't display a default "home line" tag.
    init?(state: String, academic: Bool) {
        guard state == "up" else { return nil }
        self.academic = academic
    }

    var locationLabel: String {
        academic
            ? String(localized: "일본 (대학)")
            : String(localized: "일본 (개인 회선)")
    }
}

// MARK: - VPN Gate server picker

enum VpnGateServerPicker {
    struct Option: Equatable, Identifiable {
        let value: String
        /// Menu item text.
        let label: String
        /// What the closed menu shows once this option is chosen: the server and its tier
        /// only, so a long item is not cut mid-number.
        let shortLabel: String
        var id: String { value }

        init(value: String, label: String, shortLabel: String? = nil) {
            self.value = value
            self.label = label
            self.shortLabel = shortLabel ?? label
        }
    }

    static func automaticTitle(academicOnly: Bool = false) -> String {
        academicOnly ? String(localized: "자동") : String(localized: "자동 (대학 우선)")
    }

    static func speedText(bps: UInt64) -> String {
        guard bps >= 1_000_000 else { return "<1 Mbps" }
        let mbps = bps / 1_000_000 + (bps % 1_000_000 >= 500_000 ? 1 : 0)
        return "\(mbps) Mbps"
    }

    static func serverLabel(
        _ server: VpnGateServerInfo,
        connectedHost: String,
        state: String
    ) -> String {
        let tier = tierText(server)
        let speed = speedText(bps: server.speed_bps)
        // Keep Int(...) in the interpolation so l10n-test.sh maps it to %lld.
        let users = String(localized: "접속 \(Int(clamping: server.sessions))명")
        var text = "\(server.host) · \(tier) · \(speed) · \(users)"
        if state == "up", !connectedHost.isEmpty, connectedHost == server.host {
            text += " · " + String(localized: "사용 중")
        }
        return text
    }

    static func tierText(_ server: VpnGateServerInfo) -> String {
        server.academic ? String(localized: "대학") : String(localized: "개인 회선")
    }

    static func unlistedLabel(host: String) -> String {
        String(localized: "\(host) (목록에 없음)")
    }

    static func options(
        servers: [VpnGateServerInfo],
        selectedHost: String,
        connectedHost: String,
        state: String,
        academicOnly: Bool = false
    ) -> [Option] {
        var result: [Option] = [Option(value: "", label: automaticTitle(academicOnly: academicOnly))]
        var seenHosts: Set<String> = [""]
        for server in servers where (!academicOnly || server.academic || server.host == selectedHost) && seenHosts.insert(server.host).inserted {
            result.append(Option(
                value: server.host,
                label: serverLabel(server, connectedHost: connectedHost, state: state),
                shortLabel: "\(server.host) · \(tierText(server))"
            ))
        }
        if !selectedHost.isEmpty, !seenHosts.contains(selectedHost) {
            result.append(Option(value: selectedHost, label: unlistedLabel(host: selectedHost)))
        }
        return result
    }

    static func fallbackNotice(
        selectedHost: String,
        connectedHost: String,
        state: String
    ) -> String? {
        guard !selectedHost.isEmpty,
              state == "up",
              !connectedHost.isEmpty,
              connectedHost != selectedHost else {
            return nil
        }
        return String(localized: "고른 서버를 쓸 수 없어 \(connectedHost) 서버로 연결했습니다.")
    }

    /// Whether "Try Again" can bring the pick back: the daemon only retries a listed server,
    /// and never a home-line one while university servers only is on.
    static func canRetry(selectedHost: String, servers: [VpnGateServerInfo], academicOnly: Bool) -> Bool {
        servers.contains { $0.host == selectedHost && (!academicOnly || $0.academic) }
    }
}

// MARK: - WireGuard server label

struct WireGuardServerLabel: Equatable {
    let name: String
    let countryCode: String?

    static func parse(_ conf: String) -> WireGuardServerLabel? {
        var inPeer = false
        var sawPeer = false
        var name: String?
        var endpoint: String?

        for rawLine in conf.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = String(rawLine).trimmingCharacters(in: .whitespaces)
            if line.hasPrefix("[") && line.hasSuffix("]") {
                let section = String(line.dropFirst().dropLast()).trimmingCharacters(in: .whitespaces)
                inPeer = section == "Peer"
                sawPeer = sawPeer || inPeer
                continue
            }
            guard inPeer else { continue }

            if line.hasPrefix("#") || line.hasPrefix(";") {
                let body = String(line.dropFirst()).trimmingCharacters(in: .whitespaces)
                if name == nil, !body.isEmpty, !body.contains("=") {
                    name = body
                }
                continue
            }

            if endpoint == nil, line.lowercased().hasPrefix("endpoint"),
               let equals = line.firstIndex(of: "=") {
                let value = String(line[line.index(after: equals)...]).trimmingCharacters(in: .whitespaces)
                if !value.isEmpty {
                    endpoint = value
                }
            }
        }

        guard sawPeer else { return nil }
        var resolvedName = name
        if resolvedName == nil, let endpoint {
            resolvedName = host(fromEndpoint: endpoint)
        }
        guard let resolvedName, !resolvedName.isEmpty else { return nil }
        return WireGuardServerLabel(name: resolvedName, countryCode: countryCode(for: resolvedName))
    }

    private static func host(fromEndpoint endpoint: String) -> String {
        let token = endpoint.split(whereSeparator: { $0 == " " || $0 == "\t" }).first.map(String.init) ?? endpoint
        if token.hasPrefix("[") {
            if let close = token.firstIndex(of: "]") {
                return String(token[token.index(after: token.startIndex)..<close])
            }
            return token
        }
        return String(token.split(separator: ":").first ?? Substring(token))
    }

    private static func countryCode(for name: String) -> String? {
        let prefix = name.prefix { $0 != "-" && $0 != "#" }
        guard prefix.count == 2, prefix.allSatisfy({ $0.isASCII && $0.isLetter }) else { return nil }
        return String(prefix).uppercased()
    }

    var countryName: String? {
        switch countryCode {
        case "JP": return String(localized: "일본")
        case "US": return String(localized: "미국")
        case "NL": return String(localized: "네덜란드")
        case "CH": return String(localized: "스위스")
        case "DE": return String(localized: "독일")
        case "SG": return String(localized: "싱가포르")
        case "GB": return String(localized: "영국")
        case "CA": return String(localized: "캐나다")
        case "FR": return String(localized: "프랑스")
        case "RO": return String(localized: "루마니아")
        case "PL": return String(localized: "폴란드")
        case "NO": return String(localized: "노르웨이")
        case "MX": return String(localized: "멕시코")
        case "SE": return String(localized: "스웨덴")
        case "HK": return String(localized: "홍콩")
        case "TW": return String(localized: "대만")
        case "AU": return String(localized: "호주")
        default: return nil
        }
    }

    var display: String {
        if let countryName {
            return "\(countryName) · \(name)"
        }
        return name
    }
}

// MARK: - Server card

struct ServerCardText: Equatable {
    let title: String
    let subtitle: String
    let isWarning: Bool

    init(title: String, subtitle: String, isWarning: Bool) {
        self.title = title
        self.subtitle = subtitle
        self.isWarning = isWarning
    }

    init(choice: ServerChoice, wireGuard: WireGuardServerLabel?, hasWireGuardConfig: Bool,
         wireGuardState: String = "off", wireGuardError: String, proxyURL: String, proxyError: String? = nil,
         vpnGateState: String = "off", vpnGateServer: String = "", vpnGateAcademic: Bool = false, vpnGateError: String = "") {
        switch choice {
        case .wireGuard:
            if let wireGuard {
                title = wireGuard.display
                if !wireGuardError.isEmpty {
                    subtitle = wireGuardError
                    isWarning = true
                } else if !hasWireGuardConfig {
                    subtitle = String(localized: "구성 파일 필요")
                    isWarning = true
                } else {
                    switch wireGuardState {
                    case "up":
                        subtitle = String(localized: "WireGuard 서버")
                        isWarning = false
                    case "connecting":
                        subtitle = String(localized: "연결 중…")
                        isWarning = false
                    case "error":
                        subtitle = String(localized: "오류")
                        isWarning = true
                    default:
                        subtitle = String(localized: "연결 안 됨")
                        isWarning = true
                    }
                }
            } else {
                title = "WireGuard"
                subtitle = String(localized: "구성 파일 필요")
                isWarning = true
            }
        case .vpnGate:
            title = "VPN Gate"
            if !vpnGateError.isEmpty {
                subtitle = vpnGateError
                isWarning = true
            } else {
                switch vpnGateState {
                case "up":
                    subtitle = VpnGateLabel(academic: vpnGateAcademic).locationLabel
                    isWarning = false
                case "connecting":
                    subtitle = String(localized: "연결 중…")
                    isWarning = false
                case "error":
                    subtitle = String(localized: "오류")
                    isWarning = true
                default:
                    subtitle = String(localized: "연결 안 됨")
                    isWarning = true
                }
            }
        case .proxy:
            let host = URL(string: proxyURL)?.host ?? proxyURL
            if let proxyError {
                title = host.isEmpty ? String(localized: "프록시") : host
                subtitle = proxyError
                isWarning = true
            } else if host.isEmpty {
                title = String(localized: "프록시")
                subtitle = String(localized: "서버 주소 필요")
                isWarning = true
            } else {
                title = host
                subtitle = String(localized: "프록시 서버")
                isWarning = false
            }
        case .off:
            title = String(localized: "서버 끔")
            subtitle = String(localized: "IP 차단 사이트는 열리지 않음")
            isWarning = false
        }
    }
}

// MARK: - Menu bar glyph

/// Raw value is the PDF resource name.
enum MenuBarGlyph: String, Equatable {
    case on
    case connecting
    case off

    init(_ state: ConnectionState) {
        switch state {
        case .connected:
            self = .on
        case .connecting, .extensionDisconnected:
            self = .connecting
        case .off, .error:
            self = .off
        }
    }
}

// MARK: - Routes

enum SettingsTab: String, CaseIterable {
    case general
    case connection
    case advanced
    case history

    var title: String {
        switch self {
        case .general: return String(localized: "일반")
        case .connection: return String(localized: "연결")
        case .advanced: return String(localized: "고급")
        case .history: return String(localized: "기록")
        }
    }

    var symbol: String {
        switch self {
        case .general: return "gearshape"
        case .connection: return "network"
        case .advanced: return "slider.horizontal.3"
        case .history: return "clock"
        }
    }
}

enum AppRoute: Equatable {
    case main
    case settings(SettingsTab? = nil)

    init?(url: URL) {
        guard url.scheme?.lowercased() == "saetgil" else { return nil }
        switch url.host?.lowercased() {
        case "main":
            self = .main
        case "settings":
            let segments = url.pathComponents.filter { $0 != "/" && !$0.isEmpty }
            let tab = segments.count == 1 ? SettingsTab(rawValue: segments[0].lowercased()) : nil
            self = .settings(tab)
        default:
            return nil
        }
    }
}

// MARK: - Recovery counters

struct RecoveryCounts: Equatable {
    let total: UInt64
    let doh: UInt64
    let local: UInt64
    let server: UInt64

    init(_ m: MetricsSnapshot) {
        doh = m.doh_recover_ok
        local = m.local_split_ok + m.http_https_upgrade
        server = m.stage2_ok + m.http_451_ok
        total = doh + local + server
    }
}

// MARK: - Extension version check

func parseExtensionManifestVersion(_ data: Data) -> String? {
    struct Manifest: Decodable { let version: String? }
    guard let decoded = try? JSONDecoder().decode(Manifest.self, from: data),
          let version = decoded.version?.trimmingCharacters(in: .whitespacesAndNewlines),
          !version.isEmpty else {
        return nil
    }
    return version
}

func parseExtensionBuildHash(_ data: Data) -> String? {
    struct Build: Decodable { let content_hash: String? }
    guard let decoded = try? JSONDecoder().decode(Build.self, from: data),
          let hash = decoded.content_hash?.trimmingCharacters(in: .whitespacesAndNewlines),
          !hash.isEmpty else {
        return nil
    }
    return hash
}

enum ExtensionStatus: Equatable {
    case disconnected
    case connected
    case reloadNeeded

    static func evaluate(connected: Bool, reportedVersion: String?, bundledVersion: String?) -> ExtensionStatus {
        guard connected else { return .disconnected }
        guard let bundled = bundledVersion?.trimmingCharacters(in: .whitespacesAndNewlines),
              !bundled.isEmpty else {
            return .connected
        }
        let reported = reportedVersion?.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let reported, !reported.isEmpty, reported == bundled else {
            return .reloadNeeded
        }
        return .connected
    }

    var label: String {
        switch self {
        case .disconnected: return String(localized: "연결 해제됨")
        case .connected: return String(localized: "연결됨")
        case .reloadNeeded: return String(localized: "새로고침 필요")
        }
    }

    var isWarning: Bool {
        self == .reloadNeeded
    }
}
// MARK: - Appearance

/// The app's 화면 모드 setting, stored in UserDefaults; `.system` follows macOS.
enum AppAppearance: String, CaseIterable, Equatable {
    case system
    case light
    case dark

    static let defaultsKey = "appearance"

    var title: String {
        switch self {
        case .system: return String(localized: "시스템")
        case .light: return String(localized: "라이트")
        case .dark: return String(localized: "다크")
        }
    }
}
