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
    case proxy

    init(config: AppConfig) {
        if config.wireguard_exit_enabled {
            self = .wireGuard
        } else if config.external_proxy_enabled {
            self = .proxy
        } else {
            self = .off
        }
    }

    /// Expresses the choice through the config flags, turning off the other server kind.
    func applied(to config: AppConfig) -> AppConfig {
        var config = config
        switch self {
        case .off:
            config.external_proxy_enabled = false
            config.wireguard_exit_enabled = false
        case .wireGuard:
            config.external_proxy_enabled = false
            config.wireguard_exit_enabled = true
        case .proxy:
            config.external_proxy_enabled = true
            config.wireguard_exit_enabled = false
        }
        return config
    }

    var title: String {
        switch self {
        case .off: return String(localized: "끔")
        case .wireGuard: return "WireGuard"
        case .proxy: return String(localized: "프록시")
        }
    }

    /// Server menu item title (menu bar and main window): WireGuard names the imported server's
    /// country, or the server itself when the country is unknown.
    func menuTitle(wireGuard: WireGuardServerLabel?) -> String {
        guard self == .wireGuard, let wireGuard else { return title }
        return "WireGuard · \(wireGuard.countryName ?? wireGuard.name)"
    }

    /// WireGuard wins when both flags are set; returns nil when there is nothing to fix.
    static func normalized(_ config: AppConfig) -> AppConfig? {
        guard config.external_proxy_enabled && config.wireguard_exit_enabled else { return nil }
        var config = config
        config.external_proxy_enabled = false
        return config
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
         wireGuardState: String = "off", wireGuardError: String, proxyURL: String, proxyError: String? = nil) {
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

enum AppRoute: Equatable {
    case main
    case settings

    init?(url: URL) {
        guard url.scheme?.lowercased() == "saetgil" else { return nil }
        switch url.host?.lowercased() {
        case "main": self = .main
        case "settings": self = .settings
        default: return nil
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
