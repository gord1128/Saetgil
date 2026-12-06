import AppKit
import Foundation
import ServiceManagement
import SwiftUI
import UniformTypeIdentifiers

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
    let vpngate_servers: [VpnGateServerInfo]?
    let message: String?
    let error: String?
}

struct DaemonMessageError: Error {
    let message: String
}

private struct WireGuardImportError: Error {
    let message: String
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
    @Published var proxyTestResult: String? = nil {
        didSet { proxyResultGeneration += 1 }
    }
    /// Bumped on every proxyTestResult write, so a delayed clear can tell whether it is still current.
    private(set) var proxyResultGeneration = 0
    @Published var proxyTestSucceeded: Bool? = nil
    @Published var lastErrorMessage: String? = nil
    @Published var isTestingProxy: Bool = false
    /// True when ~/Library/Application Support/Saetgil/wireguard/exit.conf exists.
    @Published var hasWireGuardExitConfig: Bool = false
    /// Server named in exit.conf's [Peer] comment (or Endpoint host); nil until a config exists.
    @Published var wireGuardServer: WireGuardServerLabel? = nil
    @Published var wireGuardImportFeedback: String? = nil
    @Published var wireGuardImportIsError: Bool = false
    @Published var vpnGateServers: [VpnGateServerInfo] = []
    @Published private(set) var isRetryingVpnGate: Bool = false
    let bundledExtensionVersion: String?

    private var timer: Timer?
    private var vpnGateServersTimer: Timer?
    private var settingsConnectionVisible = false
    private var vpnGateServersInFlight = false
    private var vpnGateServersRefetchRequested = false
    private let runDir: String
    /// Serializes state-changing/config IPC so requests reach the daemon in user order.
    private let ipcQueue = DispatchQueue(label: "dev.hyeonm9.saetgil.app.ipc", qos: .userInitiated)
    /// Serializes launchctl/process lifecycle work. May hop to `ipcQueue` asynchronously;
    /// `ipcQueue` must never call into this queue synchronously.
    private let lifecycleQueue = DispatchQueue(label: "dev.hyeonm9.saetgil.app.lifecycle", qos: .userInitiated)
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
    /// The menu bar menu and any open submenu raise begin/end tracking; nested ones nest too.
    private var menuTrackingDepth = 0
    private var menuTrackingObservers: [NSObjectProtocol] = []
    /// Both server flags can be set in configs saved by the old UI; fix that once per launch.
    private var didNormalizeServerChoice = false
    private var lastLaunchAtLoginError: String? = nil

    private static let daemonLabel = "dev.hyeonm9.saetgil.daemon"
    private static let watchdogLabel = "dev.hyeonm9.saetgil.watchdog"
    private static let vpnGateNoticeShownKey = "vpngateNoticeShown"
    private static let visiblePollInterval: TimeInterval = 2
    private static let hiddenPollInterval: TimeInterval = 15
    private static let vpnGateServersPollInterval: TimeInterval = 30

    private init() {
        self.runDir = AppPaths.supportDirectory.appendingPathComponent("run", isDirectory: true).path
        self.launchAtLogin = Self.isLaunchAgentInstalled()
        self.hasWireGuardExitConfig = Self.wireGuardExitConfigExists()
        self.wireGuardServer = Self.loadWireGuardServerLabel()
        self.bundledExtensionVersion = Self.loadBundledExtensionVersion()
        installNativeMessagingManifestIfBundled()
        syncBundledExtensionFolder()
        refreshAll()
        schedulePollTimer()
        observeMenuTracking()
        // With every window closed the next poll can be 15 s away; after sleep, ask right away.
        NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            self?.refreshStatusAndMetrics()
        }
    }

    deinit {
        timer?.invalidate()
        vpnGateServersTimer?.invalidate()
        for observer in menuTrackingObservers {
            NotificationCenter.default.removeObserver(observer)
        }
    }

    /// The menu bar menu is a real NSMenu; tracking notifications are the only reliable signal
    /// that it (or a submenu) is on screen, which drives the fast poll interval.
    private func observeMenuTracking() {
        let center = NotificationCenter.default
        menuTrackingObservers.append(center.addObserver(
            forName: NSMenu.didBeginTrackingNotification, object: nil, queue: .main
        ) { [weak self] _ in
            guard let self else { return }
            self.menuTrackingDepth += 1
            self.setMenuVisible(true)
        })
        menuTrackingObservers.append(center.addObserver(
            forName: NSMenu.didEndTrackingNotification, object: nil, queue: .main
        ) { [weak self] _ in
            guard let self else { return }
            self.menuTrackingDepth = max(0, self.menuTrackingDepth - 1)
            if self.menuTrackingDepth == 0 {
                self.setMenuVisible(false)
            }
        })
    }

    private var isUIVisible: Bool { windowsVisible || menuVisible }

    /// Main thread. Reports whether any Saetgil window (main/settings/onboarding) is on screen.
    func setWindowsVisible(_ visible: Bool) {
        let wasVisible = isUIVisible
        windowsVisible = visible
        uiVisibilityChanged(from: wasVisible)
    }

    /// Main thread. Reports whether the menu bar menu (or one of its submenus) is on screen.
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

    private var shouldFetchVpnGateServers: Bool {
        settingsConnectionVisible && ServerChoice(config: config) == .vpnGate
    }

    /// Main thread. Reports whether the Settings › Connection tab is visible on screen.
    func setSettingsConnectionVisible(_ visible: Bool) {
        guard settingsConnectionVisible != visible else { return }
        settingsConnectionVisible = visible
        updateVpnGateServersPolling()
    }

    private func updateVpnGateServersPolling() {
        if shouldFetchVpnGateServers {
            if vpnGateServersTimer == nil {
                refreshVpnGateServers()
                let interval = Self.vpnGateServersPollInterval
                let t = Timer(timeInterval: interval, repeats: true) { [weak self] _ in
                    guard let self, !self.vpnGateServersInFlight else { return }
                    self.refreshVpnGateServers()
                }
                t.tolerance = interval * 0.2
                RunLoop.main.add(t, forMode: .common)
                vpnGateServersTimer = t
            }
        } else {
            vpnGateServersTimer?.invalidate()
            vpnGateServersTimer = nil
            vpnGateServersRefetchRequested = false
        }
    }

    func refreshVpnGateServers() {
        guard shouldFetchVpnGateServers else { return }
        if vpnGateServersInFlight {
            vpnGateServersRefetchRequested = true
            return
        }
        vpnGateServersInFlight = true
        ipcQueue.async { [weak self] in
            guard let self else { return }
            let res = self.send(IpcRequest(cmd: "vpngate_servers"))
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.vpnGateServersInFlight = false
                if case .success(let reply) = res, reply.ok, let servers = reply.vpngate_servers {
                    self.vpnGateServers = servers
                }
                if self.vpnGateServersRefetchRequested {
                    self.vpnGateServersRefetchRequested = false
                    if self.shouldFetchVpnGateServers {
                        self.refreshVpnGateServers()
                    }
                }
            }
        }
    }

    var effectiveState: ConnectionState {
        ConnectionState.from(
            reachable: reachable,
            initialCheckDone: hasCompletedInitialCheck,
            reconnecting: isReconnecting,
            desiredEnabled: desiredEnabled,
            enabled: enabled,
            extConnected: metrics.ext_connected
        )
    }

    var extensionStatus: ExtensionStatus {
        ExtensionStatus.evaluate(
            connected: reachable && metrics.ext_connected,
            reportedVersion: metrics.ext_version,
            bundledVersion: bundledExtensionVersion
        )
    }

    /// The bundled extension's build identity: the content hash in build.json, else the manifest
    /// version. The extension reports the same value with ext_ping.
    private static func loadBundledExtensionVersion() -> String? {
        guard let dir = Bundle.main.resourceURL?.appendingPathComponent("Extension", isDirectory: true) else {
            return nil
        }
        if let data = try? Data(contentsOf: dir.appendingPathComponent("build.json")),
           let hash = parseExtensionBuildHash(data) {
            return hash
        }
        guard let data = try? Data(contentsOf: dir.appendingPathComponent("manifest.json")) else {
            return nil
        }
        return parseExtensionManifestVersion(data)
    }

    private static var unreachableProxyMessage: String {
        String(localized: "프록시 서버에 연결할 수 없음")
    }

    var localizedWireGuardError: String {
        let raw = metrics.wg_exit_error.trimmingCharacters(in: .whitespacesAndNewlines)
        return raw.isEmpty ? "" : Self.localizeDaemonError(raw)
    }

    var vpnGateLabel: VpnGateLabel? {
        VpnGateLabel(state: metrics.vpngate_state, academic: metrics.vpngate_academic)
    }

    var localizedVpnGateError: String {
        let raw = metrics.vpngate_error.trimmingCharacters(in: .whitespacesAndNewlines)
        return raw.isEmpty ? "" : Self.localizeDaemonError(raw)
    }

    static func localizeDaemonError(_ raw: String) -> String {
        let msg = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if msg.isEmpty {
            return String(localized: "알 수 없는 오류가 발생했습니다")
        }
        if msg.contains("proxy URL must start with https:// or http://") {
            return String(localized: "프록시 주소는 https:// 또는 http://로 시작해야 합니다")
        }
        if msg.contains("missing proxy host") {
            return String(localized: "프록시 서버 주소를 입력해 주세요")
        }
        if msg.contains("proxy URL must not contain credentials") {
            return String(localized: "주소에 계정 정보를 넣지 말고 아래 계정·비밀번호 칸을 사용해 주세요")
        }
        if msg.contains("private or reserved external proxy IP") {
            return String(localized: "사설·예약 IP는 외부 프록시로 사용할 수 없습니다 (Tailnet 제외)")
        }
        if msg.contains("public external proxy requires https://") {
            return String(localized: "외부 공용 프록시는 https:// 주소만 지원합니다")
        }
        if msg.contains("invalid IPv6 host") || msg.contains("invalid port") {
            return String(localized: "프록시 주소 또는 포트 형식이 올바르지 않습니다")
        }
        if msg.contains("double tunneling blocked") {
            return String(localized: "Tailscale Exit Node가 켜져 있어 공용 외부 프록시를 사용할 수 없습니다")
        }
        if msg.contains("circuit open") {
            return String(localized: "연속 실패로 외부 프록시가 잠시 대기 중입니다 (30초 후 재시도)")
        }
        if msg.contains("TLS handshake timeout")
            || msg.contains("CONNECT response timeout")
            || msg.contains("CONNECT read timeout") {
            return String(localized: "외부 프록시 응답 시간이 초과되었습니다")
        }
        if msg.contains("rejected CONNECT: 407") {
            return String(localized: "외부 프록시가 계정·비밀번호를 거부했습니다")
        }
        if msg.contains("not an HTTP CONNECT proxy") {
            return String(localized: "이 주소는 HTTP CONNECT 프록시가 아닌 것 같습니다 (주소·포트 확인)")
        }
        if msg.contains("rejected CONNECT") {
            return String(localized: "외부 프록시 인증 또는 연결이 거부되었습니다 (계정·비밀번호 확인)")
        }
        if msg.contains("did not resolve to a tailnet address") {
            return String(localized: "Tailnet 프록시 주소가 Tailnet IP로 확인되지 않습니다 (Tailscale 연결 확인)")
        }
        if msg.contains("host lookup timeout") {
            return String(localized: "프록시 서버 주소 조회 시간이 초과되었습니다")
        }
        if msg.contains("external proxy TLS error") {
            return String(localized: "외부 프록시 TLS 연결에 실패했습니다 (인증서·주소 확인)")
        }
        if msg.contains("invalid TLS server name") {
            return String(localized: "프록시 서버 호스트 이름이 올바르지 않습니다")
        }
        if msg.contains("external proxy closed before CONNECT response") {
            return String(localized: "외부 프록시가 연결 응답 전에 종료되었습니다")
        }
        if msg.contains("external proxy CONNECT header too large") {
            return String(localized: "외부 프록시 응답 헤더가 너무 큽니다")
        }
        if msg.contains("resolved to no usable addresses") {
            return String(localized: "프록시 서버 주소를 확인할 수 없습니다")
        }
        if msg == "외부 프록시가 설정되지 않았습니다" {
            return String(localized: "외부 프록시가 설정되지 않았습니다")
        }
        if msg.contains("failed to read WireGuard config") {
            return String(localized: "WireGuard 설정 파일을 읽을 수 없습니다")
        }
        if msg.contains("settings saved, but failed to start WireGuard exit") {
            return String(localized: "설정은 저장했지만 WireGuard 서버를 시작하지 못했습니다")
        }
        if msg.contains("VPN Gate server list unavailable") {
            return String(localized: "서버 목록을 받지 못했습니다")
        }
        if msg.contains("no VPN Gate server available") {
            return String(localized: "사용할 수 있는 서버가 없습니다")
        }
        if msg.contains("proxy enabled, but failed to save settings") {
            return String(localized: "프록시는 켜졌지만 설정 저장에 실패했습니다 (재시작 후 꺼질 수 있음)")
        }
        if msg.contains("proxy disabled, but failed to save settings") {
            return String(localized: "프록시는 꺼졌지만 설정 저장에 실패했습니다 (재시작 후 다시 켜질 수 있음)")
        }
        return msg
    }

    static func localizeDaemonMessage(_ raw: String) -> String {
        let msg = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let prefixes = [
            "연결 성공",
            "인증 통과 (시험 대상 연결은 프록시가 거부)",
        ]
        for prefix in prefixes where msg.hasPrefix(prefix) {
            let localized = String(localized: String.LocalizationValue(prefix))
            let suffix = String(msg.dropFirst(prefix.count))
            return localized + suffix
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
                        let previousVpnGateState = self.metrics.vpngate_state
                        self.metrics = snap
                        if snap.vpngate_state != previousVpnGateState && self.shouldFetchVpnGateServers {
                            self.refreshVpnGateServers()
                        }
                    }
                    if self.lastErrorMessage == Self.unreachableProxyMessage {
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
                    self.lastErrorMessage = Self.unreachableProxyMessage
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
                    self.updateVpnGateServersPolling()
                    // The old UI allowed both servers; the new one picks exactly one. Save the
                    // corrected config once, the way the wireguard-wins rule reads it.
                    if let normalized = ServerChoice.normalized(cfg), !self.didNormalizeServerChoice {
                        self.didNormalizeServerChoice = true
                        self.saveConfig(normalized)
                    }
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
        completion: ((Result<AppConfig, DaemonMessageError>) -> Void)? = nil
    ) {
        let previousConfig = self.config
        self.config = newCfg
        self.updateVpnGateServersPolling()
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
                        self.updateVpnGateServersPolling()
                        completion?(.success(saved))
                    } else {
                        let msg = reply.error.map(Self.localizeDaemonError) ?? String(localized: "설정을 저장할 수 없음")
                        self.config = previousConfig
                        self.lastErrorMessage = msg
                        self.updateVpnGateServersPolling()
                        completion?(.failure(DaemonMessageError(message: msg)))
                    }
                case .failure:
                    let msg = String(localized: "설정을 저장할 수 없음")
                    self.config = previousConfig
                    self.lastErrorMessage = msg
                    self.updateVpnGateServersPolling()
                    completion?(.failure(DaemonMessageError(message: msg)))
                }
            }
        }
    }

    /// The new UI exposes one server at a time; this writes both flags together. WireGuard without
    /// a config would be rejected by the daemon, so the choice activates the settings connection
    /// tab and opens the import sheet instead; the server is saved only once the file lands.
    func chooseServer(_ choice: ServerChoice) {
        if choice == .wireGuard && !hasWireGuardExitConfig {
            let settingsWindow = WindowCoordinator.shared.showSettings(client: self, tab: .connection)
            importWireGuardExitConfig(presentedFrom: settingsWindow)
            return
        }
        if choice == .vpnGate && ServerChoice(config: config) != .vpnGate && !confirmVpnGateFirstUse() {
            objectWillChange.send()
            return
        }
        saveConfig(choice.applied(to: config))
    }

    func chooseVpnGateServer(_ host: String) {
        guard config.vpngate_server != host else { return }
        var next = config
        next.vpngate_server = host
        saveConfig(next) { [weak self] result in
            if case .success = result {
                self?.refreshStatusAndMetrics()
            }
        }
    }

    func setVpnGateAcademicOnly(_ academicOnly: Bool) {
        guard config.vpngate_academic_only != academicOnly else { return }
        var next = config
        next.vpngate_academic_only = academicOnly
        saveConfig(next) { [weak self] result in
            if case .success = result {
                self?.refreshStatusAndMetrics()
            }
        }
    }

    func retryVpnGate() {
        guard !isRetryingVpnGate else { return }
        isRetryingVpnGate = true
        ipcQueue.async { [weak self] in
            guard let self else { return }
            let res = self.send(IpcRequest(cmd: "vpngate_retry"))
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.isRetryingVpnGate = false
                switch res {
                case .success(let reply):
                    if reply.ok {
                        self.refreshStatusAndMetrics()
                    } else if let error = reply.error {
                        self.lastErrorMessage = Self.localizeDaemonError(error)
                    }
                case .failure:
                    self.lastErrorMessage = Self.unreachableProxyMessage
                }
            }
        }
    }

    private func confirmVpnGateFirstUse() -> Bool {
        if UserDefaults.standard.bool(forKey: Self.vpnGateNoticeShownKey) {
            return true
        }
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = String(localized: "VPN Gate를 쓸까요?")
        alert.informativeText = String(localized: "쓰쿠바대 연구용 무료 서버를 씁니다. 서버 운영자는 접속 기록을 남기고, 개인 회선 서버의 운영자는 접속한 사이트 주소를 볼 수 있습니다.")
        alert.addButton(withTitle: String(localized: "사용"))
        alert.addButton(withTitle: String(localized: "취소"))
        guard alert.runModal() == .alertFirstButtonReturn else {
            return false
        }
        UserDefaults.standard.set(true, forKey: Self.vpnGateNoticeShownKey)
        return true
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
                    self.lastErrorMessage = Self.unreachableProxyMessage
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
                        self.proxyTestResult = r.message.map(Self.localizeDaemonMessage) ?? String(localized: "연결 성공")
                    } else {
                        self.proxyTestResult = r.error.map(Self.localizeDaemonError) ?? String(localized: "연결 실패")
                    }
                case .failure:
                    self.proxyTestSucceeded = false
                    self.proxyTestResult = Self.unreachableProxyMessage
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

    /// The daemon holds recovery.log open, so it deletes the file itself.
    func clearRecoveryLog(completion: @escaping (Bool) -> Void) {
        ipcQueue.async { [weak self] in
            guard let self else { return }
            let ok = (try? self.send(IpcRequest(cmd: "clear_recovery_log")).get().ok) ?? false
            DispatchQueue.main.async { completion(ok) }
        }
    }

    // MARK: - WireGuard 터널

    /// ~/Library/Application Support/Saetgil/wireguard (directory 0700, exit.conf 0600).
    static let wireGuardExitDirectory: URL = AppPaths.supportDirectory
        .appendingPathComponent("wireguard", isDirectory: true)

    static var wireGuardExitConfigURL: URL {
        wireGuardExitDirectory.appendingPathComponent("exit.conf")
    }

    static var wireGuardExitBackupURL: URL {
        wireGuardExitDirectory.appendingPathComponent("exit.conf.bak")
    }

    static func wireGuardExitConfigExists() -> Bool {
        FileManager.default.fileExists(atPath: wireGuardExitConfigURL.path)
    }

    /// Reads exit.conf only to name the server; the contents are never displayed or logged.
    private static func loadWireGuardServerLabel() -> WireGuardServerLabel? {
        guard let data = try? Data(contentsOf: wireGuardExitConfigURL),
              let text = String(data: data, encoding: .utf8) else {
            return nil
        }
        return WireGuardServerLabel.parse(text)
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
            return String(localized: "WireGuard 설정 파일이 아닙니다 ([Interface]·PrivateKey 없음)")
        }
        if !hasAddress {
            return String(localized: "WireGuard 설정 파일이 아닙니다 (Address 없음)")
        }
        if !seenPeer || !hasPublicKey || endpointValue == nil {
            return String(localized: "WireGuard 설정 파일이 아닙니다 ([Peer]·PublicKey·Endpoint 없음)")
        }
        if let endpoint = endpointValue, !isNumericIPPort(endpoint) {
            return String(localized: "Endpoint는 IP 주소여야 합니다")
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

    /// Imports one .conf through NSOpenPanel (as a sheet when `window` is given), stores it at
    /// exit.conf (0600) and enables the exit.
    func importWireGuardExitConfig(presentedFrom window: NSWindow? = nil) {
        if let window, window.attachedSheet != nil { return }

        wireGuardImportFeedback = nil
        wireGuardImportIsError = false

        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = false
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.canCreateDirectories = false
        panel.allowedContentTypes = [UTType(filenameExtension: "conf") ?? .data]
        panel.message = String(localized: "WireGuard 설정 파일(.conf)을 선택하세요")
        panel.prompt = String(localized: "가져오기")
        if let window {
            panel.beginSheetModal(for: window) { [weak self] response in
                guard let self, response == .OK, let url = panel.url else { return }
                self.applyWireGuardExitConfig(from: url)
            }
        } else {
            guard panel.runModal() == .OK, let url = panel.url else { return }
            applyWireGuardExitConfig(from: url)
        }
    }

    private func applyWireGuardExitConfig(from url: URL) {
        guard let data = try? Data(contentsOf: url),
              let text = String(data: data, encoding: .utf8) else {
            showWireGuardImportFeedback(String(localized: "설정 파일을 UTF-8 텍스트로 읽을 수 없습니다"), isError: true)
            return
        }
        if let problem = Self.wireGuardConfigValidationError(text) {
            showWireGuardImportFeedback(problem, isError: true)
            return
        }
        let hadExisting = Self.wireGuardExitConfigExists()
        if hadExisting {
            guard let existingData = try? Data(contentsOf: Self.wireGuardExitConfigURL) else {
                showWireGuardImportFeedback(String(localized: "설정 파일을 저장할 수 없습니다"), isError: true)
                return
            }
            do {
                try Self.writeSecureFile(existingData, to: Self.wireGuardExitBackupURL)
            } catch let err as WireGuardImportError {
                showWireGuardImportFeedback(err.message, isError: true)
                return
            } catch {
                showWireGuardImportFeedback(String(localized: "설정 파일을 저장할 수 없습니다"), isError: true)
                return
            }
        }
        do {
            try Self.writeSecureFile(Data(text.utf8), to: Self.wireGuardExitConfigURL)
        } catch let err as WireGuardImportError {
            if hadExisting {
                try? FileManager.default.removeItem(at: Self.wireGuardExitBackupURL)
            }
            showWireGuardImportFeedback(err.message, isError: true)
            return
        } catch {
            if hadExisting {
                try? FileManager.default.removeItem(at: Self.wireGuardExitBackupURL)
            }
            showWireGuardImportFeedback(String(localized: "설정 파일을 저장할 수 없습니다"), isError: true)
            return
        }

        // Validate and load in the daemon before committing; restore the backup on failure.
        saveConfig(ServerChoice.wireGuard.applied(to: config)) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success:
                try? FileManager.default.removeItem(at: Self.wireGuardExitBackupURL)
                self.hasWireGuardExitConfig = Self.wireGuardExitConfigExists()
                self.wireGuardServer = Self.loadWireGuardServerLabel()
                self.showWireGuardImportFeedback(String(localized: "설정 파일을 가져왔습니다"), isError: false)
            case .failure(let error):
                Self.restoreWireGuardExitConfig(hadExisting: hadExisting)
                self.hasWireGuardExitConfig = Self.wireGuardExitConfigExists()
                self.wireGuardServer = Self.loadWireGuardServerLabel()
                self.showWireGuardImportFeedback(error.message, isError: true)
            }
        }
    }

    private static func restoreWireGuardExitConfig(hadExisting: Bool) {
        if hadExisting {
            if rename(wireGuardExitBackupURL.path, wireGuardExitConfigURL.path) != 0 {
                if let backupData = try? Data(contentsOf: wireGuardExitBackupURL) {
                    try? writeSecureFile(backupData, to: wireGuardExitConfigURL)
                }
                try? FileManager.default.removeItem(at: wireGuardExitBackupURL)
            }
        } else {
            try? FileManager.default.removeItem(at: wireGuardExitConfigURL)
            try? FileManager.default.removeItem(at: wireGuardExitBackupURL)
        }
    }

    /// Writes 0600 bytes to a fresh temp file in the same directory, then renames over `destination`.
    private static func writeSecureFile(_ data: Data, to destination: URL) throws {
        let fm = FileManager.default
        let dir = wireGuardExitDirectory
        do {
            try fm.createDirectory(
                at: dir,
                withIntermediateDirectories: true,
                attributes: [.posixPermissions: 0o700]
            )
        } catch {
            throw WireGuardImportError(message: String(localized: "WireGuard 설정 폴더를 만들 수 없습니다"))
        }
        // An older install may have left the folder world-readable.
        try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path)

        let tmp = dir.appendingPathComponent(".\(destination.lastPathComponent).\(UUID().uuidString).tmp").path
        let fd = tmp.withCString { open($0, O_CREAT | O_EXCL | O_WRONLY, 0o600) }
        guard fd >= 0 else {
            throw WireGuardImportError(message: String(localized: "설정 파일을 쓸 수 없습니다"))
        }

        let bytes = Array(data)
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

        guard wrote, rename(tmp, destination.path) == 0 else {
            unlink(tmp)
            throw WireGuardImportError(message: String(localized: "설정 파일을 저장할 수 없습니다"))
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
        let logsDir = AppPaths.logsDirectory.path
        let uid = getuid()
        let labels = [Self.daemonLabel, Self.watchdogLabel]

        lifecycleQueue.async { [weak self] in
            guard let self else { return }
            // The app's own login item is independent of the daemon/watchdog LaunchAgents.
            let loginItemError = Self.updateMainAppLoginItem(enabled: enabled)
            var allSucceeded = true
            var rolledBack = false
            if enabled {
                do {
                    try fm.createDirectory(atPath: agentsDir, withIntermediateDirectories: true)
                    try Self.ensureSecureLogsDirectory(create: true)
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
                var messages: [String] = []
                if rolledBack {
                    messages.append(String(localized: "로그인 시 자동 실행 설정에 실패해 이전 상태로 되돌렸습니다"))
                } else if !allSucceeded || actual != enabled {
                    messages.append(
                        String(localized: "로그인 시 자동 실행 설정에 실패했습니다 (앱을 /Applications에 설치했는지 확인)")
                    )
                }
                if let loginItemError {
                    messages.append(loginItemError)
                }
                if messages.isEmpty {
                    if let previous = self.lastLaunchAtLoginError, self.lastErrorMessage == previous {
                        self.lastErrorMessage = nil
                    }
                    self.lastLaunchAtLoginError = nil
                } else {
                    let combined = messages.joined(separator: " ")
                    self.lastLaunchAtLoginError = combined
                    self.lastErrorMessage = combined
                }
            }
        }
    }

    /// Migrated installs keep the daemon/watchdog LaunchAgents but the app itself was never
    /// registered, so the menu bar icon would not appear at login. Register it once at launch.
    /// Failures (e.g. the app is not in /Applications) stay silent; the toggle reports them when
    /// the user asks.
    func reconcileMainAppLoginItem() {
        try? Self.ensureSecureLogsDirectory(create: false)
        guard launchAtLogin, SMAppService.mainApp.status == .notRegistered else { return }
        try? SMAppService.mainApp.register()
    }

    private static func ensureSecureLogsDirectory(create: Bool) throws {
        let fm = FileManager.default
        let dir = AppPaths.logsDirectory
        if create {
            try fm.createDirectory(
                at: dir,
                withIntermediateDirectories: true,
                attributes: [.posixPermissions: 0o700]
            )
        } else if !fm.fileExists(atPath: dir.path) {
            return
        }
        try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path)
    }

    /// Registers/unregisters the app itself (menu bar icon at login) alongside the daemons.
    /// Returns a Korean description on failure; the caller reports it with the LaunchAgent result.
    private static func updateMainAppLoginItem(enabled: Bool) -> String? {
        let service = SMAppService.mainApp
        do {
            if enabled {
                if service.status == .notRegistered {
                    try service.register()
                }
            } else if service.status != .notRegistered {
                try service.unregister()
            }
            return nil
        } catch {
            return String(localized: "로그인 항목 설정에 실패했습니다 (\(error.localizedDescription))")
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
        let notFound = String(localized: "\(browser.name) 앱을 찾을 수 없어 주소를 복사했습니다")
        let openFailed = String(localized: "\(browser.name) 앱을 열지 못해 주소를 복사했습니다")
        // Opening chrome://extensions can fail silently in some Chromium browsers, so always copy too.
        copyExtensionsURL(browser.extensionsURL)
        guard let appURL = NSWorkspace.shared.urlForApplication(withBundleIdentifier: browser.bundleID),
              let pageURL = URL(string: browser.extensionsURL) else {
            lastErrorMessage = notFound
            return false
        }
        let config = NSWorkspace.OpenConfiguration()
        config.activates = true
        NSWorkspace.shared.open([pageURL], withApplicationAt: appURL, configuration: config) { [weak self] _, error in
            DispatchQueue.main.async {
                guard let self else { return }
                if error != nil {
                    self.copyExtensionsURL(browser.extensionsURL)
                    self.lastErrorMessage = openFailed
                } else if self.lastErrorMessage == notFound || self.lastErrorMessage == openFailed {
                    self.lastErrorMessage = nil
                }
            }
        }
        return true
    }

    /// Stable location for the unpacked extension. Browsers keep loading from this path even
    /// when Saetgil.app is rebuilt or replaced (build-app.sh wipes the bundle).
    private static var installedExtensionFolderURL: URL {
        AppPaths.supportDirectory
            .appendingPathComponent("Extension", isDirectory: true)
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

    private static var missingExtensionFolderMessage: String {
        String(localized: "Extension 폴더를 찾을 수 없습니다")
    }

    func openExtensionFolder() {
        guard let folder = resolvedExtensionFolderURL() else {
            lastErrorMessage = Self.missingExtensionFolderMessage
            return
        }
        NSWorkspace.shared.activateFileViewerSelecting([folder])
        if lastErrorMessage == Self.missingExtensionFolderMessage {
            lastErrorMessage = nil
        }
    }

    /// Opens recovery.log (one line per recovery: time, host, trigger, result) in the default
    /// log viewer, so "why didn't this site open?" has an answer without a terminal.
    func openRecoveryLog() {
        let dir = AppPaths.logsDirectory
        let log = dir.appendingPathComponent("recovery.log")
        if FileManager.default.fileExists(atPath: log.path) {
            try? Self.ensureSecureLogsDirectory(create: false)
            NSWorkspace.shared.open(log)
        } else {
            // Nothing recovered yet: show the folder (created on first recovery, so make it now).
            try? Self.ensureSecureLogsDirectory(create: true)
            NSWorkspace.shared.open(dir)
        }
    }

    @discardableResult
    func copyExtensionFolderPath() -> Bool {
        guard let folder = resolvedExtensionFolderURL() else {
            lastErrorMessage = Self.missingExtensionFolderMessage
            return false
        }
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(folder.path, forType: .string)
        if lastErrorMessage == Self.missingExtensionFolderMessage {
            lastErrorMessage = nil
        }
        return true
    }

    /// Copies a support report: versions, states, and counters only. Site hosts, server
    /// addresses, user names, passwords, and keys never go in, so it can be pasted publicly.
    func copyDiagnostics(updateState: UpdateState) {
        let info = Bundle.main.infoDictionary ?? [:]
        let m = metrics
        func onOff(_ value: Bool) -> String { value ? "on" : "off" }
        let ext: String
        switch extensionStatus {
        case .disconnected: ext = "disconnected"
        case .connected: ext = "connected"
        case .reloadNeeded: ext = "reload needed"
        }
        let update: String
        switch updateState {
        case .idle: update = "not checked"
        case .checking: update = "checking"
        case .upToDate: update = "up to date"
        case .available(let candidate): update = "available \(candidate.version.string)"
        case .downloading: update = "downloading"
        case .verifying: update = "verifying"
        case .installing: update = "installing"
        case .failed(let message): update = "failed: \(message)"
        }
        #if arch(arm64)
        let arch = "arm64"
        #else
        let arch = "x86_64"
        #endif
        let handshake = m.wg_last_handshake_secs_ago.map { "\($0)s ago" } ?? "-"
        let os = ProcessInfo.processInfo.operatingSystemVersion
        // Daemon errors may name files under the home folder; the user name stays out.
        let wgError = m.wg_exit_error.isEmpty ? "-" : m.wg_exit_error.replacingOccurrences(of: NSHomeDirectory(), with: "~")
        let vgError = m.vpngate_error.isEmpty ? "-" : m.vpngate_error.replacingOccurrences(of: NSHomeDirectory(), with: "~")
        let vgTier = m.vpngate_state == "up" ? (m.vpngate_academic ? "university" : "home line") : "-"
        let vgPick = config.vpngate_server.isEmpty ? "auto" : "chosen"
        let session: String = "session (ok/fail): connections \(m.proxy_total_conns)"
            + ", doh \(m.doh_recover_ok)/\(m.doh_recover_fail)"
            + ", local split \(m.local_split_ok)/\(m.local_split_fail)"
            + ", https upgrade \(m.http_https_upgrade)"
            + ", server \(m.stage2_ok)/\(m.stage2_fail)"
            + ", 451 \(m.http_451_ok)/\(m.http_451_fail)"
            + ", exit unreachable \(m.exit_unreachable), tls reset \(m.tls_rst), refused \(m.econnrefused)"
        let lines: [String] = [
            "Saetgil \(info["CFBundleShortVersionString"] as? String ?? "?") (\(info["CFBundleVersion"] as? String ?? "?"))",
            "macOS \(os.majorVersion).\(os.minorVersion).\(os.patchVersion), \(arch)",
            "daemon: \(reachable ? "reachable" : "unreachable"), proxy \(onOff(enabled))",
            "extension: \(ext), build \(m.ext_version ?? "-"), bundled \(bundledExtensionVersion ?? "-")",
            "server: \(ServerChoice(config: config).rawValue)",
            "wireguard: \(m.wg_exit_state), handshake \(handshake), error \(wgError)",
            "vpngate: \(m.vpngate_state), tier \(vgTier), error \(vgError)",
            "vpngate pick: \(vgPick)",
            "vpngate academic only: \(onOff(config.vpngate_academic_only))",
            "settings: auto recover \(onOff(config.auto_recover)), recovery log \(onOff(config.recovery_log_enabled)), open at login \(onOff(launchAtLogin))",
            session,
            "update: \(update)",
        ]
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(lines.joined(separator: "\n") + "\n", forType: .string)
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
        guard let srcURL = Bundle.main.url(forResource: "dev.hyeonm9.saetgil", withExtension: "json"),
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
            .appendingPathComponent("Contents/MacOS/saetgild")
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
            return .failure(NSError(domain: "Saetgil", code: -1))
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
            return .failure(NSError(domain: "Saetgil", code: -2))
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
            return .failure(NSError(domain: "Saetgil", code: -3))
        }
        do {
            let decoded = try JSONDecoder().decode(IpcResponse.self, from: collected)
            return .success(decoded)
        } catch {
            return .failure(error)
        }
    }
}
