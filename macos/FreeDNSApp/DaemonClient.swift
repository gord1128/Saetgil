import AppKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers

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
    var wg_exit_state: String = "off"
    var wg_last_handshake_secs_ago: UInt64? = nil
    var wg_exit_error: String = ""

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
        wg_exit_state = try c.decodeIfPresent(String.self, forKey: .wg_exit_state) ?? "off"
        wg_last_handshake_secs_ago = try c.decodeIfPresent(UInt64.self, forKey: .wg_last_handshake_secs_ago)
        wg_exit_error = try c.decodeIfPresent(String.self, forKey: .wg_exit_error) ?? ""
    }
}

struct IpcRequest: Encodable {
    let cmd: String
    var config: AppConfig? = nil
}

struct IpcResponse: Decodable {
    let ok: Bool
    let enabled: Bool
    let proxy_port: UInt16
    let generation: UInt64
    let metrics: MetricsSnapshot?
    let config: AppConfig?
    let message: String?
    let error: String?
}

enum EffectiveConnectionState {
    case connected
    case connecting
    case off
    case extensionDisconnected
    case error

    var label: String {
        switch self {
        case .connected: return "연결됨"
        case .connecting: return "연결 중..."
        case .off: return "연결 안 됨"
        case .extensionDisconnected: return "확장 대기"
        case .error: return "연결 오류"
        }
    }

    var dotColor: Color {
        switch self {
        case .connected: return FreeDNSTheme.statusGreen
        case .connecting, .extensionDisconnected: return FreeDNSTheme.statusAmber
        case .off: return FreeDNSTheme.textSecondary
        case .error: return FreeDNSTheme.statusRed
        }
    }
}

struct DaemonMessageError: Error {
    let message: String
}

private struct WireGuardImportError: Error {
    let message: String
}

final class WindowCoordinator: NSObject, NSWindowDelegate {
    static let shared = WindowCoordinator()
    private var mainWindow: NSWindow?
    private var onboardingWindow: NSWindow?
    private var pendingMainAfterOnboarding = false

    func showMainWindow(client: DaemonClient, showSettings: Bool? = nil) {
        pendingMainAfterOnboarding = false
        if let showSettings {
            client.showingSettings = showSettings
        }
        if let win = mainWindow {
            NSApp.setActivationPolicy(.regular)
            win.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }

        let view = MainWindowView(client: client)
        let host = NSHostingController(rootView: view)
        host.safeAreaRegions = []
        let win = NSWindow(contentViewController: host)
        win.title = "FreeDNS"
        win.styleMask = [.titled, .closable, .miniaturizable, .fullSizeContentView]
        win.titlebarAppearsTransparent = true
        win.titleVisibility = .hidden
        win.isMovableByWindowBackground = true
        win.backgroundColor = .clear
        win.isOpaque = false
        win.setContentSize(MainWindowView.windowSize)
        win.center()
        win.isReleasedWhenClosed = false
        win.delegate = self
        mainWindow = win

        NSApp.setActivationPolicy(.regular)
        win.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func showSettings(client: DaemonClient) {
        showMainWindow(client: client, showSettings: true)
    }

    func showOnboarding(client: DaemonClient, isFirstRun: Bool = false) {
        client.onboardingSessionID = UUID()
        if isFirstRun, let mainWin = mainWindow, mainWin.isVisible {
            mainWin.orderOut(nil)
            pendingMainAfterOnboarding = true
        }

        let view = OnboardingView(client: client) { [weak self] in
            self?.onboardingWindow?.close()
        }

        if let win = onboardingWindow {
            let host = NSHostingController(rootView: view)
            host.safeAreaRegions = []
            win.contentViewController = host
            win.setContentSize(NSSize(width: OnboardingView.windowSize.width, height: OnboardingView.windowSize.height))
            NSApp.setActivationPolicy(.regular)
            win.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }

        let host = NSHostingController(rootView: view)
        host.safeAreaRegions = []
        let win = NSWindow(contentViewController: host)
        win.title = "FreeDNS 시작하기"
        win.styleMask = [.titled, .closable, .fullSizeContentView]
        win.titlebarAppearsTransparent = true
        win.titleVisibility = .hidden
        win.isMovableByWindowBackground = true
        win.backgroundColor = .clear
        win.isOpaque = false
        win.setContentSize(NSSize(width: OnboardingView.windowSize.width, height: OnboardingView.windowSize.height))
        win.center()
        win.isReleasedWhenClosed = false
        win.delegate = self
        onboardingWindow = win

        NSApp.setActivationPolicy(.regular)
        win.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func windowWillClose(_ notification: Notification) {
        let closedWin = notification.object as? NSWindow
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
            guard let self else { return }
            if closedWin === self.onboardingWindow, self.pendingMainAfterOnboarding {
                self.pendingMainAfterOnboarding = false
                self.showMainWindow(client: DaemonClient.shared, showSettings: false)
                return
            }
            let mOpen = self.mainWindow?.isVisible ?? false
            let oOpen = self.onboardingWindow?.isVisible ?? false
            if !mOpen && !oOpen {
                NSApp.setActivationPolicy(.accessory)
            }
            self.reportVisibility()
        }
    }

    func windowDidChangeOcclusionState(_ notification: Notification) {
        reportVisibility()
    }

    func windowDidMiniaturize(_ notification: Notification) {
        reportVisibility()
    }

    func windowDidDeminiaturize(_ notification: Notification) {
        reportVisibility()
    }

    /// Drives DaemonClient's adaptive poll interval (fast while a FreeDNS window is on screen).
    private func reportVisibility() {
        let visible = [mainWindow, onboardingWindow].contains { win in
            guard let win else { return false }
            return win.isVisible && !win.isMiniaturized && win.occlusionState.contains(.visible)
        }
        DaemonClient.shared.setWindowsVisible(visible)
    }
}

final class DaemonClient: ObservableObject {
    static let shared = DaemonClient()

    @Published var desiredEnabled: Bool = false
    @Published var enabled: Bool = false
    @Published var proxyPort: UInt16 = 0
    @Published var generation: UInt64 = 0
    @Published var reachable: Bool = false
    @Published var hasCompletedInitialCheck: Bool = false
    @Published var isReconnecting: Bool = false
    /// True while setLaunchAtLogin swaps the daemon owner; the toggle is disabled meanwhile.
    @Published private(set) var isUpdatingLaunchAtLogin: Bool = false
    @Published var metrics = MetricsSnapshot()
    @Published var config = AppConfig()
    @Published var launchAtLogin: Bool = false
    @Published var proxyTestResult: String? = nil
    @Published var proxyTestSucceeded: Bool? = nil
    @Published var saveFeedback: String? = nil
    @Published var lastErrorMessage: String? = nil
    @Published var isTestingProxy: Bool = false
    @Published var showingSettings: Bool = false
    @Published var onboardingSessionID = UUID()
    /// True when ~/Library/Application Support/FreeDNS/wireguard/exit.conf exists.
    @Published var hasWireGuardExitConfig: Bool = false
    @Published var wireGuardImportFeedback: String? = nil
    @Published var wireGuardImportIsError: Bool = false

    private var timer: Timer?
    private let runDir: String
    /// Serializes state-changing/config IPC so requests reach the daemon in user order.
    private let ipcQueue = DispatchQueue(label: "dev.hyeonm9.freedns.app.ipc", qos: .userInitiated)
    /// Serializes launchctl/process lifecycle work. May hop to `ipcQueue` asynchronously;
    /// `ipcQueue` must never call into this queue synchronously.
    private let lifecycleQueue = DispatchQueue(label: "dev.hyeonm9.freedns.app.lifecycle", qos: .userInitiated)
    private var didCheckOnboarding = false
    private var didAutoStartDaemon = false
    private var toggleInFlightCount = 0
    private var pollInFlight = false
    private var pollRequestedWhileInFlight = false
    private var configLoaded = false
    private var configLoadInFlight = false
    private var reconnectInFlight = false
    private var reconnectRefreshRequested = false
    /// Bumped when a toggle starts or its reply is applied; polls dispatched under an older
    /// epoch must not overwrite enabled/proxy state.
    private var stateEpoch: UInt64 = 0
    private var windowsVisible = false
    private var menuVisible = false

    private static let daemonLabel = "dev.hyeonm9.freedns.daemon"
    private static let watchdogLabel = "dev.hyeonm9.freedns.watchdog"
    private static let visiblePollInterval: TimeInterval = 2
    private static let hiddenPollInterval: TimeInterval = 15

    private init() {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        self.runDir = "\(home)/Library/Application Support/FreeDNS/run"
        self.launchAtLogin = Self.isLaunchAgentInstalled()
        self.hasWireGuardExitConfig = Self.wireGuardExitConfigExists()
        installNativeMessagingManifestIfBundled()
        syncBundledExtensionFolder()
        refreshAll()
        schedulePollTimer()
        // With every window closed the next poll can be 15 s away; after sleep, ask right away.
        NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            self?.refreshStatusAndMetrics()
        }
    }

    deinit {
        timer?.invalidate()
    }

    private var isUIVisible: Bool { windowsVisible || menuVisible }

    /// Main thread. Reports whether any FreeDNS window (main/settings/onboarding) is on screen.
    func setWindowsVisible(_ visible: Bool) {
        let wasVisible = isUIVisible
        windowsVisible = visible
        uiVisibilityChanged(from: wasVisible)
    }

    /// Main thread. Reports whether the menu bar popover is on screen.
    func setMenuVisible(_ visible: Bool) {
        let wasVisible = isUIVisible
        menuVisible = visible
        uiVisibilityChanged(from: wasVisible)
    }

    private func uiVisibilityChanged(from wasVisible: Bool) {
        let visible = isUIVisible
        guard visible != wasVisible else { return }
        schedulePollTimer()
        if visible {
            refreshStatusAndMetrics()
        }
    }

    private func schedulePollTimer() {
        timer?.invalidate()
        let interval = isUIVisible ? Self.visiblePollInterval : Self.hiddenPollInterval
        let t = Timer(timeInterval: interval, repeats: true) { [weak self] _ in
            guard let self, !self.pollInFlight else { return }
            self.refreshStatusAndMetrics()
        }
        t.tolerance = interval * 0.2
        RunLoop.main.add(t, forMode: .common)
        timer = t
    }

    var effectiveState: EffectiveConnectionState {
        if !reachable {
            if !hasCompletedInitialCheck || isReconnecting {
                return .connecting
            }
            return .error
        }
        if desiredEnabled && !enabled {
            return .connecting
        }
        if !enabled {
            return .off
        }
        if !metrics.ext_connected {
            return .extensionDisconnected
        }
        return .connected
    }

    var todayRecoveryCount: UInt64 {
        metrics.doh_recover_ok + metrics.local_split_ok + metrics.http_https_upgrade + metrics.stage2_ok
            + metrics.http_451_ok
    }

    static func localizeDaemonError(_ raw: String) -> String {
        let msg = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if msg.isEmpty {
            return "알 수 없는 오류가 발생했습니다"
        }
        if msg.contains("proxy URL must start with https:// or http://") {
            return "프록시 주소는 https:// 또는 http://로 시작해야 합니다"
        }
        if msg.contains("missing proxy host") {
            return "프록시 서버 주소를 입력해 주세요"
        }
        if msg.contains("proxy URL must not contain credentials") {
            return "주소에 계정 정보를 넣지 말고 아래 계정·비밀번호 칸을 사용해 주세요"
        }
        if msg.contains("private or reserved external proxy IP") {
            return "사설·예약 IP는 외부 프록시로 사용할 수 없습니다 (Tailnet 제외)"
        }
        if msg.contains("public external proxy requires https://") {
            return "외부 공용 프록시는 https:// 주소만 지원합니다"
        }
        if msg.contains("invalid IPv6 host") || msg.contains("invalid port") {
            return "프록시 주소 또는 포트 형식이 올바르지 않습니다"
        }
        if msg.contains("double tunneling blocked") {
            return "Tailscale Exit Node가 켜져 있어 공용 외부 프록시를 사용할 수 없습니다"
        }
        if msg.contains("circuit open") {
            return "연속 실패로 외부 프록시가 잠시 대기 중입니다 (30초 후 재시도)"
        }
        if msg.contains("TLS handshake timeout")
            || msg.contains("CONNECT response timeout")
            || msg.contains("CONNECT read timeout") {
            return "외부 프록시 응답 시간이 초과되었습니다"
        }
        if msg.contains("rejected CONNECT: 407") {
            return "외부 프록시가 계정·비밀번호를 거부했습니다"
        }
        if msg.contains("not an HTTP CONNECT proxy") {
            return "이 주소는 HTTP CONNECT 프록시가 아닌 것 같습니다 (주소·포트 확인)"
        }
        if msg.contains("rejected CONNECT") {
            return "외부 프록시 인증 또는 연결이 거부되었습니다 (계정·비밀번호 확인)"
        }
        if msg.contains("did not resolve to a tailnet address") {
            return "Tailnet 프록시 주소가 Tailnet IP로 확인되지 않습니다 (Tailscale 연결 확인)"
        }
        if msg.contains("host lookup timeout") {
            return "프록시 서버 주소 조회 시간이 초과되었습니다"
        }
        if msg.contains("external proxy TLS error") {
            return "외부 프록시 TLS 연결에 실패했습니다 (인증서·주소 확인)"
        }
        if msg.contains("invalid TLS server name") {
            return "프록시 서버 호스트 이름이 올바르지 않습니다"
        }
        if msg.contains("external proxy closed before CONNECT response") {
            return "외부 프록시가 연결 응답 전에 종료되었습니다"
        }
        if msg.contains("external proxy CONNECT header too large") {
            return "외부 프록시 응답 헤더가 너무 큽니다"
        }
        if msg.contains("resolved to no usable addresses") {
            return "프록시 서버 주소를 확인할 수 없습니다"
        }
        return msg
    }

    func refreshAll() {
        refreshStatusAndMetrics()
        loadConfig()
    }

    func refreshStatusAndMetrics() {
        if pollInFlight {
            pollRequestedWhileInFlight = true
            return
        }
        pollInFlight = true
        let epoch = stateEpoch
        let completesReconnect = reconnectRefreshRequested
        reconnectRefreshRequested = false
        DispatchQueue.global(qos: .utility).async { [weak self] in
            guard let self else { return }
            let res = self.send(IpcRequest(cmd: "metrics"))
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.pollInFlight = false
                if completesReconnect {
                    self.reconnectInFlight = false
                }
                let isCurrent = epoch == self.stateEpoch
                switch res {
                case .success(let st):
                    self.reachable = true
                    self.hasCompletedInitialCheck = true
                    self.isReconnecting = false
                    if isCurrent {
                        self.enabled = st.enabled
                        if self.toggleInFlightCount == 0 {
                            self.desiredEnabled = st.enabled
                        }
                        self.proxyPort = st.proxy_port
                        self.generation = st.generation
                    }
                    if let snap = st.metrics {
                        self.metrics = snap
                    }
                    if self.lastErrorMessage == "프록시 서버에 연결할 수 없음" {
                        self.lastErrorMessage = nil
                    }
                    if !self.configLoaded {
                        self.loadConfig()
                    }
                case .failure:
                    self.reachable = false
                    if isCurrent {
                        self.enabled = false
                        self.proxyPort = 0
                    }
                    self.lastErrorMessage = "프록시 서버에 연결할 수 없음"
                    if self.isUpdatingLaunchAtLogin || self.reconnectInFlight {
                        // Daemon owner swap or reconnect in progress: keep showing "connecting",
                        // and never respawn here (it would steal the single-instance lock).
                        self.isReconnecting = true
                    } else if !self.didAutoStartDaemon {
                        self.didAutoStartDaemon = true
                        self.reconnectDaemon()
                    } else {
                        self.hasCompletedInitialCheck = true
                        self.isReconnecting = false
                    }
                }
                if self.pollRequestedWhileInFlight {
                    self.pollRequestedWhileInFlight = false
                    // During a reconnect only its own delayed refresh may run; others would just fail.
                    if !self.reconnectInFlight || self.reconnectRefreshRequested {
                        self.refreshStatusAndMetrics()
                    }
                }
            }
        }
    }

    func loadConfig() {
        guard !configLoadInFlight else { return }
        configLoadInFlight = true
        ipcQueue.async { [weak self] in
            guard let self else { return }
            let res = self.send(IpcRequest(cmd: "get_config"))
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.configLoadInFlight = false
                if case .success(let reply) = res, let cfg = reply.config {
                    self.configLoaded = true
                    self.config = cfg
                    self.hasWireGuardExitConfig = Self.wireGuardExitConfigExists()
                    if !self.didCheckOnboarding && !cfg.onboarding_done {
                        self.didCheckOnboarding = true
                        WindowCoordinator.shared.showOnboarding(client: self, isFirstRun: true)
                    }
                }
            }
        }
    }

    func saveConfig(
        _ newCfg: AppConfig,
        notifyUser: Bool = false,
        completion: ((Result<AppConfig, DaemonMessageError>) -> Void)? = nil
    ) {
        let previousConfig = self.config
        self.config = newCfg
        ipcQueue.async { [weak self] in
            guard let self else { return }
            let res = self.send(IpcRequest(cmd: "set_config", config: newCfg))
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                switch res {
                case .success(let reply):
                    if reply.ok, let saved = reply.config {
                        self.config = saved
                        self.lastErrorMessage = nil
                        if notifyUser {
                            self.saveFeedback = "저장됨"
                            DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) { [weak self] in
                                if self?.saveFeedback == "저장됨" {
                                    self?.saveFeedback = nil
                                }
                            }
                        }
                        completion?(.success(saved))
                    } else {
                        let msg = Self.localizeDaemonError(reply.error ?? "설정을 저장할 수 없음")
                        self.config = previousConfig
                        self.lastErrorMessage = msg
                        completion?(.failure(DaemonMessageError(message: msg)))
                    }
                case .failure:
                    let msg = "설정을 저장할 수 없음"
                    self.config = previousConfig
                    self.lastErrorMessage = msg
                    completion?(.failure(DaemonMessageError(message: msg)))
                }
            }
        }
    }

    func toggle(_ on: Bool) {
        desiredEnabled = on
        toggleInFlightCount += 1
        stateEpoch &+= 1
        let cmd = on ? "enable" : "disable"
        ipcQueue.async { [weak self] in
            guard let self else { return }
            let res = self.send(IpcRequest(cmd: cmd))
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.toggleInFlightCount = max(0, self.toggleInFlightCount - 1)
                self.stateEpoch &+= 1
                switch res {
                case .success(let st):
                    self.reachable = true
                    self.hasCompletedInitialCheck = true
                    self.isReconnecting = false
                    self.enabled = st.enabled
                    if self.toggleInFlightCount == 0 {
                        self.desiredEnabled = st.enabled
                    }
                    self.proxyPort = st.proxy_port
                    self.generation = st.generation
                    self.lastErrorMessage = st.error.map(Self.localizeDaemonError)
                case .failure:
                    self.reachable = false
                    if !self.reconnectInFlight {
                        self.hasCompletedInitialCheck = true
                        self.isReconnecting = false
                    }
                    self.lastErrorMessage = "프록시 서버에 연결할 수 없음"
                }
            }
        }
    }

    func reconnectDaemon() {
        guard !isUpdatingLaunchAtLogin, !reconnectInFlight else { return }
        reconnectInFlight = true
        isReconnecting = true
        ensureDaemonRunningIfBundled { [weak self] in
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) {
                guard let self else { return }
                // reconnectInFlight clears when the poll carrying this request completes.
                self.reconnectRefreshRequested = true
                self.refreshAll()
            }
        }
    }

    func testExternalProxy(url: String, username: String, password: String) {
        isTestingProxy = true
        proxyTestResult = nil
        proxyTestSucceeded = nil
        saveFeedback = nil
        var draft = config
        draft.external_proxy_enabled = true
        draft.external_proxy_url = url
        draft.external_proxy_username = username
        draft.external_proxy_password = password
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            // DoH + system DNS fallback + TLS + a real CONNECT can together exceed 20 s on a bad network.
            let res = self.send(IpcRequest(cmd: "test_proxy", config: draft), timeoutSecs: 35)
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.isTestingProxy = false
                switch res {
                case .success(let r):
                    self.proxyTestSucceeded = r.ok
                    if r.ok {
                        self.proxyTestResult = r.message ?? "연결 성공"
                    } else {
                        self.proxyTestResult = Self.localizeDaemonError(r.error ?? "연결 실패")
                    }
                case .failure:
                    self.proxyTestSucceeded = false
                    self.proxyTestResult = "프록시 서버에 연결할 수 없음"
                }
            }
        }
    }

    func resetSession(completion: ((Bool) -> Void)? = nil) {
        ipcQueue.async { [weak self] in
            guard let self else { return }
            let res = self.send(IpcRequest(cmd: "reset_session"))
            let ok = (try? res.get().ok) ?? false
            DispatchQueue.main.async { [weak self] in
                self?.refreshStatusAndMetrics()
                completion?(ok)
            }
        }
    }

    // MARK: - WireGuard 출구

    /// ~/Library/Application Support/FreeDNS/wireguard (directory 0700, exit.conf 0600).
    static let wireGuardExitDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Application Support/FreeDNS/wireguard", isDirectory: true)

    static var wireGuardExitConfigURL: URL {
        wireGuardExitDirectory.appendingPathComponent("exit.conf")
    }

    static func wireGuardExitConfigExists() -> Bool {
        FileManager.default.fileExists(atPath: wireGuardExitConfigURL.path)
    }

    /// Returns a Korean problem description when the text is not a WireGuard config.
    /// The file is treated as opaque text here: values are never logged or displayed.
    static func wireGuardConfigValidationError(_ text: String) -> String? {
        var section = ""
        var seenInterface = false
        var seenPeer = false
        var hasPrivateKey = false
        var hasPublicKey = false
        var hasAddress = false
        var endpointValue: String? = nil

        for rawLine in text.split(whereSeparator: \.isNewline) {
            let line = rawLine.trimmingCharacters(in: .whitespaces)
            if line.isEmpty || line.hasPrefix("#") || line.hasPrefix(";") {
                continue
            }
            if line.hasPrefix("["), line.hasSuffix("]") {
                section = line.dropFirst().dropLast()
                    .trimmingCharacters(in: .whitespaces)
                    .lowercased()
                if section == "interface" { seenInterface = true }
                if section == "peer" { seenPeer = true }
                continue
            }
            guard let eq = line.firstIndex(of: "=") else { continue }
            let key = line[..<eq].trimmingCharacters(in: .whitespaces).lowercased()
            let value = line[line.index(after: eq)...].trimmingCharacters(in: .whitespaces)
            guard !value.isEmpty else { continue }
            switch (section, key) {
            case ("interface", "privatekey"): hasPrivateKey = true
            case ("interface", "address"): hasAddress = true
            case ("peer", "publickey"): hasPublicKey = true
            case ("peer", "endpoint"): endpointValue = String(value)
            default: break
            }
        }

        if !seenInterface || !hasPrivateKey {
            return "WireGuard 설정 파일이 아닙니다 ([Interface]·PrivateKey 없음)"
        }
        if !hasAddress {
            return "WireGuard 설정 파일이 아닙니다 (Address 없음)"
        }
        if !seenPeer || !hasPublicKey || endpointValue == nil {
            return "WireGuard 설정 파일이 아닙니다 ([Peer]·PublicKey·Endpoint 없음)"
        }
        if let endpoint = endpointValue, !isNumericIPPort(endpoint) {
            return "Endpoint는 IP 주소여야 합니다"
        }
        return nil
    }

    /// True for `a.b.c.d:port` or `[v6]:port`; hostnames and bare IPs are rejected.
    private static func isNumericIPPort(_ value: String) -> Bool {
        let host: Substring
        let portText: Substring
        if value.hasPrefix("[") {
            guard let close = value.firstIndex(of: "]") else { return false }
            host = value[value.index(after: value.startIndex)..<close]
            let after = value[value.index(after: close)...]
            guard after.hasPrefix(":"), after.count > 1 else { return false }
            portText = after.dropFirst()
            guard isIPv6Literal(host) else { return false }
        } else {
            guard let colon = value.lastIndex(of: ":") else { return false }
            host = value[..<colon]
            portText = value[value.index(after: colon)...]
            guard isIPv4Literal(host) else { return false }
        }
        guard let port = UInt16(portText), port != 0 else { return false }
        return true
    }

    private static func isIPv4Literal(_ text: Substring) -> Bool {
        let parts = text.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return false }
        for part in parts {
            guard part.count <= 3, !part.isEmpty,
                  part.allSatisfy({ $0.isASCII && $0.isNumber }),
                  let octet = UInt16(part), octet <= 255 else { return false }
        }
        return true
    }

    private static func isIPv6Literal(_ text: Substring) -> Bool {
        // Compressed forms (`::`) are allowed, so only the character set and group widths are checked.
        guard !text.isEmpty, text.contains(":") else { return false }
        for scalar in text.unicodeScalars {
            let allowed = (scalar.value >= 0x30 && scalar.value <= 0x39)   // 0-9
                || (scalar.value >= 0x61 && scalar.value <= 0x66)          // a-f
                || (scalar.value >= 0x41 && scalar.value <= 0x46)          // A-F
                || scalar == ":"
            guard allowed else { return false }
        }
        let groups = text.split(separator: ":", omittingEmptySubsequences: false)
        guard groups.count <= 8 else { return false }
        var nonEmpty = 0
        for group in groups {
            if group.isEmpty { continue }
            guard group.count <= 4 else { return false }
            nonEmpty += 1
        }
        return nonEmpty >= 1
    }

    /// Imports one .conf through NSOpenPanel, stores it at exit.conf (0600) and enables the exit.
    func importWireGuardExitConfig() {
        wireGuardImportFeedback = nil
        wireGuardImportIsError = false

        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = false
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.canCreateDirectories = false
        panel.allowedContentTypes = [UTType(filenameExtension: "conf") ?? .data]
        panel.message = "WireGuard 설정 파일(.conf)을 선택하세요"
        panel.prompt = "가져오기"
        guard panel.runModal() == .OK, let url = panel.url else { return }

        guard let data = try? Data(contentsOf: url),
              let text = String(data: data, encoding: .utf8) else {
            showWireGuardImportFeedback("설정 파일을 UTF-8 텍스트로 읽을 수 없습니다", isError: true)
            return
        }
        if let problem = Self.wireGuardConfigValidationError(text) {
            showWireGuardImportFeedback(problem, isError: true)
            return
        }
        do {
            try Self.writeWireGuardExitConfig(text)
        } catch let err as WireGuardImportError {
            showWireGuardImportFeedback(err.message, isError: true)
            return
        } catch {
            showWireGuardImportFeedback("설정 파일을 저장할 수 없습니다", isError: true)
            return
        }

        hasWireGuardExitConfig = true
        showWireGuardImportFeedback("설정 파일을 가져왔습니다", isError: false)
        // Same path as the 외부 프록시 toggle: optimistic config + set_config IPC.
        var next = config
        next.wireguard_exit_enabled = true
        saveConfig(next)
    }

    /// Writes 0600 bytes to a fresh temp file in the same directory, then renames over exit.conf.
    private static func writeWireGuardExitConfig(_ text: String) throws {
        let fm = FileManager.default
        let dir = wireGuardExitDirectory
        do {
            try fm.createDirectory(
                at: dir,
                withIntermediateDirectories: true,
                attributes: [.posixPermissions: 0o700]
            )
        } catch {
            throw WireGuardImportError(message: "출구 설정 폴더를 만들 수 없습니다")
        }
        // An older install may have left the folder world-readable.
        try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path)

        let tmp = dir.appendingPathComponent(".exit.conf.\(UUID().uuidString).tmp").path
        let fd = tmp.withCString { open($0, O_CREAT | O_EXCL | O_WRONLY, 0o600) }
        guard fd >= 0 else {
            throw WireGuardImportError(message: "설정 파일을 쓸 수 없습니다")
        }

        let bytes = Array(text.utf8)
        var wrote = bytes.isEmpty
        if !bytes.isEmpty {
            wrote = bytes.withUnsafeBufferPointer { buf -> Bool in
                guard let base = buf.baseAddress else { return false }
                var offset = 0
                while offset < buf.count {
                    let n = write(fd, base + offset, buf.count - offset)
                    if n <= 0 { return false }
                    offset += n
                }
                return true
            }
        }
        close(fd)

        guard wrote, rename(tmp, wireGuardExitConfigURL.path) == 0 else {
            unlink(tmp)
            throw WireGuardImportError(message: "설정 파일을 저장할 수 없습니다")
        }
    }

    private func showWireGuardImportFeedback(_ message: String, isError: Bool) {
        wireGuardImportFeedback = message
        wireGuardImportIsError = isError
        guard !isError else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 3.0) { [weak self] in
            guard let self, self.wireGuardImportFeedback == message else { return }
            self.wireGuardImportFeedback = nil
        }
    }

    func setLaunchAtLogin(_ enabled: Bool) {
        guard !isUpdatingLaunchAtLogin else { return }
        isUpdatingLaunchAtLogin = true
        launchAtLogin = enabled
        let fm = FileManager.default
        let home = fm.homeDirectoryForCurrentUser.path
        let agentsDir = "\(home)/Library/LaunchAgents"
        let logsDir = "\(home)/Library/Logs/FreeDNS"
        let uid = getuid()
        let labels = [Self.daemonLabel, Self.watchdogLabel]

        lifecycleQueue.async { [weak self] in
            guard let self else { return }
            var allSucceeded = true
            var rolledBack = false
            if enabled {
                do {
                    try fm.createDirectory(atPath: agentsDir, withIntermediateDirectories: true)
                    try fm.createDirectory(
                        atPath: logsDir,
                        withIntermediateDirectories: true,
                        attributes: [.posixPermissions: 0o700]
                    )
                } catch {
                    allSucceeded = false
                }
                for label in labels where allSucceeded {
                    let dst = "\(agentsDir)/\(label).plist"
                    guard let srcURL = Bundle.main.url(forResource: label, withExtension: "plist"),
                          let raw = try? Data(contentsOf: srcURL),
                          var plist = try? PropertyListSerialization.propertyList(
                              from: raw,
                              options: [],
                              format: nil
                          ) as? [String: Any] else {
                        allSucceeded = false
                        continue
                    }
                    let logName = label.hasSuffix(".watchdog") ? "watchdog.log" : "daemon.log"
                    let logPath = "\(logsDir)/\(logName)"
                    plist["StandardOutPath"] = logPath
                    plist["StandardErrorPath"] = logPath
                    guard let outData = try? PropertyListSerialization.data(
                        fromPropertyList: plist,
                        format: .xml,
                        options: 0
                    ) else {
                        allSucceeded = false
                        continue
                    }
                    do {
                        if fm.fileExists(atPath: dst) {
                            try fm.removeItem(atPath: dst)
                        }
                        try outData.write(to: URL(fileURLWithPath: dst), options: .atomic)
                        _ = Self.runLaunchctl(["bootout", "gui/\(uid)/\(label)"])
                        if label == Self.daemonLabel {
                            // A daemon spawned by the app would keep the single-instance lock, so the
                            // launchd instance would exit 0 and never be restarted (SuccessfulExit=false).
                            self.stopReachableDaemon()
                        }
                        let rc = Self.bootstrapWithRetry(domain: "gui/\(uid)", plistPath: dst)
                        if rc != 0 {
                            allSucceeded = false
                        }
                    } catch {
                        allSucceeded = false
                    }
                }
                if allSucceeded && !self.waitForDaemon(answering: true, timeout: 5) {
                    allSucceeded = false
                }
                if !allSucceeded {
                    // A half-installed agent (daemon stopped, plist left behind) would keep protection
                    // off until the next login; go back to the app-owned daemon instead.
                    self.removeLaunchAgents(agentsDir: agentsDir, uid: uid)
                    rolledBack = true
                }
            } else if !self.removeLaunchAgents(agentsDir: agentsDir, uid: uid) {
                allSucceeded = false
            }
            if !self.waitForDaemon(answering: true) {
                allSucceeded = false
            }

            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.isUpdatingLaunchAtLogin = false
                if !self.reconnectInFlight {
                    self.isReconnecting = false
                }
                self.refreshStatusAndMetrics()
                let actual = Self.isLaunchAgentInstalled()
                self.launchAtLogin = actual
                if rolledBack {
                    self.lastErrorMessage = "로그인 시 자동 실행 설정에 실패해 이전 상태로 되돌렸습니다"
                } else if !allSucceeded || actual != enabled {
                    self.lastErrorMessage =
                        "로그인 시 자동 실행 설정에 실패했습니다 (앱을 /Applications에 설치했는지 확인)"
                } else if self.lastErrorMessage?.hasPrefix("로그인 시 자동 실행 설정에 실패") == true {
                    self.lastErrorMessage = nil
                }
            }
        }
    }

    /// Lifecycle queue only. Boots out and deletes both agents, then brings the protection back
    /// with an app-owned daemon. Returns false when a plist could not be removed.
    @discardableResult
    private func removeLaunchAgents(agentsDir: String, uid: uid_t) -> Bool {
        let fm = FileManager.default
        var removed = true
        // Watchdog first, or it can kickstart the daemon that is being booted out.
        for label in [Self.watchdogLabel, Self.daemonLabel] {
            let dst = "\(agentsDir)/\(label).plist"
            _ = Self.runLaunchctl(["bootout", "gui/\(uid)/\(label)"])
            if fm.fileExists(atPath: dst) {
                do {
                    try fm.removeItem(atPath: dst)
                } catch {
                    removed = false
                }
            }
        }
        // bootout killed the launchd-managed daemon; keep protection on with a bundled one. bootout
        // only sends SIGTERM: until the old process exits it holds daemon.lock and a new daemon
        // exits at once, so respawn until one answers.
        if waitForDaemon(answering: false) {
            for _ in 0..<5 {
                Self.spawnBundledDaemon()
                if waitForDaemon(answering: true, timeout: 1) { break }
            }
        }
        return removed
    }

    /// Supported browsers whose app is currently installed, in contract table order.
    var installedBrowsers: [ChromiumBrowser] {
        ChromiumBrowser.all.filter {
            NSWorkspace.shared.urlForApplication(withBundleIdentifier: $0.bundleID) != nil
        }
    }

    /// Bundle ID of the system default browser, when it can be resolved.
    var defaultBrowserBundleID: String? {
        guard let probe = URL(string: "https://example.com"),
              let appURL = NSWorkspace.shared.urlForApplication(toOpen: probe) else {
            return nil
        }
        return Bundle(url: appURL)?.bundleIdentifier
    }

    /// Default browser when supported and installed, else the first installed table entry.
    var preferredBrowser: ChromiumBrowser? {
        ChromiumBrowser.preferred(
            installed: installedBrowsers,
            defaultBrowserBundleID: defaultBrowserBundleID
        )
    }

    func copyExtensionsURL(_ url: String = "chrome://extensions/") {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(url, forType: .string)
    }

    /// Opens this browser's extension management page in that browser. Falls back to copying
    /// the page URL and reporting which browser failed. Returns true when the browser was asked
    /// to open the page.
    @discardableResult
    func openExtensionsPage(in browser: ChromiumBrowser) -> Bool {
        guard let appURL = NSWorkspace.shared.urlForApplication(withBundleIdentifier: browser.bundleID),
              let pageURL = URL(string: browser.extensionsURL) else {
            copyExtensionsURL(browser.extensionsURL)
            lastErrorMessage = "\(browser.name) 앱을 찾을 수 없어 주소를 복사했습니다"
            return false
        }
        let config = NSWorkspace.OpenConfiguration()
        config.activates = true
        NSWorkspace.shared.open([pageURL], withApplicationAt: appURL, configuration: config) { [weak self] _, error in
            if error != nil {
                DispatchQueue.main.async {
                    self?.copyExtensionsURL(browser.extensionsURL)
                    self?.lastErrorMessage = "\(browser.name) 앱을 열지 못해 주소를 복사했습니다"
                }
            }
        }
        return true
    }

    /// Stable location for the unpacked extension. Browsers keep loading from this path even
    /// when FreeDNS.app is rebuilt or replaced (build-app.sh wipes the bundle).
    private static var installedExtensionFolderURL: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/FreeDNS/Extension", isDirectory: true)
    }

    /// Mirrors the bundled extension into the stable folder when its contents changed.
    private func syncBundledExtensionFolder() {
        guard let src = Bundle.main.resourceURL?.appendingPathComponent("Extension", isDirectory: true),
              FileManager.default.fileExists(atPath: src.appendingPathComponent("manifest.json").path) else {
            return
        }
        let dst = Self.installedExtensionFolderURL
        if Self.directoryContentsEqual(src, dst) { return }
        let fm = FileManager.default
        let staging = dst.deletingLastPathComponent()
            .appendingPathComponent(".Extension-staging-\(UUID().uuidString)", isDirectory: true)
        do {
            try fm.createDirectory(at: dst.deletingLastPathComponent(), withIntermediateDirectories: true)
            try fm.copyItem(at: src, to: staging)
            if fm.fileExists(atPath: dst.path) {
                _ = try fm.replaceItemAt(dst, withItemAt: staging)
            } else {
                try fm.moveItem(at: staging, to: dst)
            }
        } catch {
            try? fm.removeItem(at: staging)
        }
    }

    private static func directoryContentsEqual(_ a: URL, _ b: URL) -> Bool {
        func files(_ root: URL) -> [String: Data]? {
            guard let e = FileManager.default.enumerator(
                at: root, includingPropertiesForKeys: [.isRegularFileKey]
            ) else { return nil }
            var out: [String: Data] = [:]
            let base = root.standardizedFileURL.path
            for case let url as URL in e {
                guard (try? url.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile == true,
                      let data = try? Data(contentsOf: url) else { continue }
                out[String(url.standardizedFileURL.path.dropFirst(base.count))] = data
            }
            return out
        }
        guard FileManager.default.fileExists(atPath: b.path),
              let fa = files(a), let fb = files(b) else { return false }
        return fa == fb
    }

    func resolvedExtensionFolderURL() -> URL? {
        let installed = Self.installedExtensionFolderURL
        if FileManager.default.fileExists(atPath: installed.appendingPathComponent("manifest.json").path) {
            return installed
        }
        if let resUrl = Bundle.main.resourceURL?.appendingPathComponent("Extension"),
           FileManager.default.fileExists(atPath: resUrl.path) {
            return resUrl
        }
        var probe = Bundle.main.bundleURL.deletingLastPathComponent()
        for _ in 0..<5 {
            let candidate = probe.appendingPathComponent("extension")
            if FileManager.default.fileExists(atPath: candidate.appendingPathComponent("manifest.json").path) {
                return candidate
            }
            let parent = probe.deletingLastPathComponent()
            if parent == probe { break }
            probe = parent
        }
        return nil
    }

    func openExtensionFolder() {
        guard let folder = resolvedExtensionFolderURL() else {
            lastErrorMessage = "Extension 폴더를 찾을 수 없습니다"
            return
        }
        NSWorkspace.shared.activateFileViewerSelecting([folder])
    }

    /// Opens recovery.log (one line per recovery: time, host, trigger, result) in the default
    /// log viewer, so "why didn't this site open?" has an answer without a terminal.
    func openRecoveryLog() {
        let dir = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Logs/FreeDNS")
        let log = dir.appendingPathComponent("recovery.log")
        if FileManager.default.fileExists(atPath: log.path) {
            NSWorkspace.shared.open(log)
        } else {
            // Nothing recovered yet: show the folder (created on first recovery, so make it now).
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            NSWorkspace.shared.open(dir)
        }
    }

    @discardableResult
    func copyExtensionFolderPath() -> Bool {
        guard let folder = resolvedExtensionFolderURL() else {
            lastErrorMessage = "Extension 폴더를 찾을 수 없습니다"
            return false
        }
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(folder.path, forType: .string)
        return true
    }

    func quitAll() {
        let shouldBootoutWatchdog = launchAtLogin
        let uid = getuid()
        lifecycleQueue.async { [weak self] in
            if shouldBootoutWatchdog {
                _ = Self.runLaunchctl(["bootout", "gui/\(uid)/\(Self.watchdogLabel)"])
            }
            // Hop to ipcQueue so pending config/toggle requests reach the daemon before quit.
            guard let self else { return }
            self.ipcQueue.async { [weak self] in
                _ = self?.send(IpcRequest(cmd: "quit"))
                DispatchQueue.main.async {
                    NSApplication.shared.terminate(nil)
                }
            }
        }
    }

    private func installNativeMessagingManifestIfBundled() {
        guard let srcURL = Bundle.main.url(forResource: "dev.hyeonm9.freedns", withExtension: "json"),
              let srcData = try? Data(contentsOf: srcURL) else {
            return
        }
        let fm = FileManager.default
        let home = fm.homeDirectoryForCurrentUser.path
        for browser in ChromiumBrowser.all {
            let installed = NSWorkspace.shared.urlForApplication(withBundleIdentifier: browser.bundleID) != nil
            let base = "\(home)/Library/Application Support/\(browser.appSupportPath)"
            // Plant a manifest only for a browser that is installed or already has a data
            // directory. Never create a data directory for an absent, unused browser.
            guard installed || fm.fileExists(atPath: base) else { continue }
            let dstURL = URL(fileURLWithPath: browser.nativeMessagingManifestPath(home: home))
            if let existing = try? Data(contentsOf: dstURL), existing == srcData {
                continue
            }
            try? fm.createDirectory(
                at: dstURL.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            try? srcData.write(to: dstURL, options: .atomic)
        }
    }

    /// Starts the daemon: through launchd when the LaunchAgent is loaded (so launchd stays the
    /// single owner), otherwise by spawning the bundled binary. Runs off the main thread.
    private func ensureDaemonRunningIfBundled(completion: @escaping () -> Void) {
        lifecycleQueue.async {
            let uid = getuid()
            let target = "gui/\(uid)/\(Self.daemonLabel)"
            if Self.runLaunchctl(["print", target]) == 0 {
                Self.runLaunchctl(["kickstart", "-k", target])
                // quitAll() boots the watchdog out but leaves its plist installed; bring it back
                // with the daemon, or hangs go unnoticed until the next login.
                let watchdogPlist = FileManager.default.homeDirectoryForCurrentUser
                    .appendingPathComponent("Library/LaunchAgents/\(Self.watchdogLabel).plist").path
                if FileManager.default.fileExists(atPath: watchdogPlist),
                   Self.runLaunchctl(["print", "gui/\(uid)/\(Self.watchdogLabel)"]) != 0 {
                    _ = Self.bootstrapWithRetry(domain: "gui/\(uid)", plistPath: watchdogPlist)
                }
            } else {
                Self.spawnBundledDaemon()
            }
            completion()
        }
    }

    private static func spawnBundledDaemon() {
        let daemonBin = Bundle.main.bundleURL
            .appendingPathComponent("Contents/MacOS/freednsd")
            .path
        guard FileManager.default.isExecutableFile(atPath: daemonBin) else { return }
        let task = Process()
        task.executableURL = URL(fileURLWithPath: daemonBin)
        task.arguments = ["daemon"]
        task.standardOutput = FileHandle.nullDevice
        task.standardError = FileHandle.nullDevice
        try? task.run()
    }

    /// Background thread only.
    private func daemonAnswers() -> Bool {
        if case .success = send(IpcRequest(cmd: "status"), timeoutSecs: 1) {
            return true
        }
        return false
    }

    /// Background thread only. Polls up to `timeout` until the socket's answering state matches.
    @discardableResult
    private func waitForDaemon(answering: Bool, timeout: TimeInterval = 3) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while true {
            if daemonAnswers() == answering { return true }
            if Date() >= deadline { return false }
            Thread.sleep(forTimeInterval: 0.1)
        }
    }

    /// Background thread only. Asks a reachable daemon to quit and waits for its socket to close.
    private func stopReachableDaemon() {
        guard daemonAnswers() else { return }
        _ = send(IpcRequest(cmd: "quit"), timeoutSecs: 2)
        waitForDaemon(answering: false)
    }

    private static func isLaunchAgentInstalled() -> Bool {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        return FileManager.default.fileExists(
            atPath: "\(home)/Library/LaunchAgents/\(daemonLabel).plist"
        )
    }

    /// `bootstrap` right after `bootout` can fail transiently (e.g. exit 5/37) while launchd
    /// finishes unloading the old job; retry up to 5 times, 200 ms apart.
    private static func bootstrapWithRetry(domain: String, plistPath: String) -> Int32 {
        var rc = runLaunchctl(["bootstrap", domain, plistPath])
        var retries = 0
        while rc != 0 && retries < 5 {
            retries += 1
            Thread.sleep(forTimeInterval: 0.2)
            rc = runLaunchctl(["bootstrap", domain, plistPath])
        }
        return rc
    }

    @discardableResult
    private static func runLaunchctl(_ args: [String]) -> Int32 {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/bin/launchctl")
        p.arguments = args
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        do {
            try p.run()
            p.waitUntilExit()
            return p.terminationStatus
        } catch {
            return -1
        }
    }

    private func send(_ request: IpcRequest, timeoutSecs: Int = 5) -> Result<IpcResponse, Error> {
        let sockPath = "\(runDir)/ui.sock"
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            return .failure(NSError(domain: NSPOSIXErrorDomain, code: Int(errno)))
        }
        defer { close(fd) }

        var tv = timeval(tv_sec: timeoutSecs, tv_usec: 0)
        _ = setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        _ = setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let bytes = sockPath.utf8CString
        let maxLen = MemoryLayout.size(ofValue: addr.sun_path)
        guard bytes.count <= maxLen else {
            return .failure(NSError(domain: "FreeDNS", code: -1))
        }
        withUnsafeMutablePointer(to: &addr.sun_path) { ptr in
            ptr.withMemoryRebound(to: CChar.self, capacity: maxLen) { dst in
                for i in 0..<bytes.count {
                    dst[i] = bytes[i]
                }
            }
        }

        let rc = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                connect(fd, sa, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard rc == 0 else {
            return .failure(NSError(domain: NSPOSIXErrorDomain, code: Int(errno)))
        }

        guard var payloadData = try? JSONEncoder().encode(request) else {
            return .failure(NSError(domain: "FreeDNS", code: -2))
        }
        payloadData.append(0x0A)
        let writeOk = payloadData.withUnsafeBytes { rawBuf -> Bool in
            guard let base = rawBuf.baseAddress else { return false }
            var sent = 0
            while sent < rawBuf.count {
                let written = write(fd, base.advanced(by: sent), rawBuf.count - sent)
                if written < 0 {
                    if errno == EINTR { continue }
                    return false
                }
                if written == 0 { return false }
                sent += written
            }
            return true
        }
        guard writeOk else {
            return .failure(NSError(domain: NSPOSIXErrorDomain, code: Int(errno)))
        }

        let maxBytes = 256 * 1024
        var collected = Data()
        var chunk = [UInt8](repeating: 0, count: 4096)
        while collected.count < maxBytes {
            let n = read(fd, &chunk, chunk.count)
            if n > 0 {
                collected.append(chunk, count: n)
                if collected.contains(0x0A) { break }
            } else if n == 0 {
                break
            } else {
                if errno == EINTR { continue }
                return .failure(NSError(domain: NSPOSIXErrorDomain, code: Int(errno)))
            }
        }
        if let newlineIdx = collected.firstIndex(of: 0x0A) {
            collected = Data(collected.prefix(upTo: newlineIdx))
        }
        guard !collected.isEmpty else {
            return .failure(NSError(domain: "FreeDNS", code: -3))
        }
        do {
            let decoded = try JSONDecoder().decode(IpcResponse.self, from: collected)
            return .success(decoded)
        } catch {
            return .failure(error)
        }
    }
}
