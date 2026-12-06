import Foundation

struct AppConfig: Codable, Equatable {
    var config_version: UInt32 = 1
    var auto_recover: Bool = true
    var external_proxy_enabled: Bool = false
    var external_proxy_url: String = ""
    var external_proxy_username: String = ""
    var external_proxy_password: String = ""
    var sinkhole_ips: [String] = []
    var extra_split_suffixes: [String] = []
    var onboarding_done: Bool = false
    var wireguard_exit_enabled: Bool = false
    var vpngate_exit_enabled: Bool = false
    var vpngate_server: String = ""
    var vpngate_academic_only: Bool = false
    var recovery_log_enabled: Bool = true

    init() {}

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        config_version = try c.decodeIfPresent(UInt32.self, forKey: .config_version) ?? 1
        auto_recover = try c.decodeIfPresent(Bool.self, forKey: .auto_recover) ?? true
        external_proxy_enabled = try c.decodeIfPresent(Bool.self, forKey: .external_proxy_enabled) ?? false
        external_proxy_url = try c.decodeIfPresent(String.self, forKey: .external_proxy_url) ?? ""
        external_proxy_username = try c.decodeIfPresent(String.self, forKey: .external_proxy_username) ?? ""
        external_proxy_password = try c.decodeIfPresent(String.self, forKey: .external_proxy_password) ?? ""
        sinkhole_ips = try c.decodeIfPresent([String].self, forKey: .sinkhole_ips) ?? []
        extra_split_suffixes = try c.decodeIfPresent([String].self, forKey: .extra_split_suffixes) ?? []
        onboarding_done = try c.decodeIfPresent(Bool.self, forKey: .onboarding_done) ?? false
        wireguard_exit_enabled = try c.decodeIfPresent(Bool.self, forKey: .wireguard_exit_enabled) ?? false
        vpngate_exit_enabled = try c.decodeIfPresent(Bool.self, forKey: .vpngate_exit_enabled) ?? false
        vpngate_server = try c.decodeIfPresent(String.self, forKey: .vpngate_server) ?? ""
        vpngate_academic_only = try c.decodeIfPresent(Bool.self, forKey: .vpngate_academic_only) ?? false
        recovery_log_enabled = try c.decodeIfPresent(Bool.self, forKey: .recovery_log_enabled) ?? true
    }
}

struct VpnGateServerInfo: Codable, Equatable, Identifiable {
    var host: String
    var academic: Bool
    var speed_bps: UInt64
    var sessions: UInt64
    var ping_ms: UInt64?

    var id: String { host }

    init(host: String, academic: Bool, speed_bps: UInt64, sessions: UInt64, ping_ms: UInt64? = nil) {
        self.host = host
        self.academic = academic
        self.speed_bps = speed_bps
        self.sessions = sessions
        self.ping_ms = ping_ms
    }
}

struct MetricsSnapshot: Codable, Equatable {
    var proxy_total_conns: UInt64 = 0
    var doh_queries: UInt64 = 0
    var doh_recover_ok: UInt64 = 0
    var doh_recover_fail: UInt64 = 0
    var local_split_ok: UInt64 = 0
    var local_split_fail: UInt64 = 0
    var stage2_ok: UInt64 = 0
    var stage2_fail: UInt64 = 0
    var http_451_ok: UInt64 = 0
    var http_451_fail: UInt64 = 0
    var http_https_upgrade: UInt64 = 0
    var econnrefused: UInt64 = 0
    var tls_rst: UInt64 = 0
    var exit_node_active_events: UInt64 = 0
    var exit_unreachable: UInt64 = 0
    var recovery_total_ms: UInt64 = 0
    var exit_node_active: Bool = false
    var ext_connected: Bool = false
    var ext_version: String? = nil
    var wg_exit_state: String = "off"
    var wg_last_handshake_secs_ago: UInt64? = nil
    var wg_exit_error: String = ""
    var vpngate_state: String = "off"
    var vpngate_server: String = ""
    var vpngate_academic: Bool = false
    var vpngate_error: String = ""

    init() {}

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        proxy_total_conns = try c.decodeIfPresent(UInt64.self, forKey: .proxy_total_conns) ?? 0
        doh_queries = try c.decodeIfPresent(UInt64.self, forKey: .doh_queries) ?? 0
        doh_recover_ok = try c.decodeIfPresent(UInt64.self, forKey: .doh_recover_ok) ?? 0
        doh_recover_fail = try c.decodeIfPresent(UInt64.self, forKey: .doh_recover_fail) ?? 0
        local_split_ok = try c.decodeIfPresent(UInt64.self, forKey: .local_split_ok) ?? 0
        local_split_fail = try c.decodeIfPresent(UInt64.self, forKey: .local_split_fail) ?? 0
        stage2_ok = try c.decodeIfPresent(UInt64.self, forKey: .stage2_ok) ?? 0
        stage2_fail = try c.decodeIfPresent(UInt64.self, forKey: .stage2_fail) ?? 0
        http_451_ok = try c.decodeIfPresent(UInt64.self, forKey: .http_451_ok) ?? 0
        http_451_fail = try c.decodeIfPresent(UInt64.self, forKey: .http_451_fail) ?? 0
        http_https_upgrade = try c.decodeIfPresent(UInt64.self, forKey: .http_https_upgrade) ?? 0
        econnrefused = try c.decodeIfPresent(UInt64.self, forKey: .econnrefused) ?? 0
        tls_rst = try c.decodeIfPresent(UInt64.self, forKey: .tls_rst) ?? 0
        exit_node_active_events = try c.decodeIfPresent(UInt64.self, forKey: .exit_node_active_events) ?? 0
        exit_unreachable = try c.decodeIfPresent(UInt64.self, forKey: .exit_unreachable) ?? 0
        recovery_total_ms = try c.decodeIfPresent(UInt64.self, forKey: .recovery_total_ms) ?? 0
        exit_node_active = try c.decodeIfPresent(Bool.self, forKey: .exit_node_active) ?? false
        ext_connected = try c.decodeIfPresent(Bool.self, forKey: .ext_connected) ?? false
        ext_version = try c.decodeIfPresent(String.self, forKey: .ext_version)
        wg_exit_state = try c.decodeIfPresent(String.self, forKey: .wg_exit_state) ?? "off"
        wg_last_handshake_secs_ago = try c.decodeIfPresent(UInt64.self, forKey: .wg_last_handshake_secs_ago)
        wg_exit_error = try c.decodeIfPresent(String.self, forKey: .wg_exit_error) ?? ""
        vpngate_state = try c.decodeIfPresent(String.self, forKey: .vpngate_state) ?? "off"
        vpngate_server = try c.decodeIfPresent(String.self, forKey: .vpngate_server) ?? ""
        vpngate_academic = try c.decodeIfPresent(Bool.self, forKey: .vpngate_academic) ?? false
        vpngate_error = try c.decodeIfPresent(String.self, forKey: .vpngate_error) ?? ""
    }
}