import AppKit
import Foundation
import SwiftUI

struct AppConfig: Codable, Equatable {
    var auto_recover: Bool = true
    var external_proxy_enabled: Bool = false
    var external_proxy_url: String = ""
    var external_proxy_username: String = ""
    var external_proxy_password: String = ""
    var sinkhole_ips: [String] = []
    var extra_split_suffixes: [String] = []
    var onboarding_done: Bool = false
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
    var econnrefused: UInt64 = 0
    var tls_rst: UInt64 = 0
    var exit_node_active_events: UInt64 = 0
    var exit_unreachable: UInt64 = 0
    var recovery_total_ms: UInt64 = 0
    var exit_node_active: Bool = false
    var ext_connected: Bool = false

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
        econnrefused = try c.decodeIfPresent(UInt64.self, forKey: .econnrefused) ?? 0
        tls_rst = try c.decodeIfPresent(UInt64.self, forKey: .tls_rst) ?? 0
        exit_node_active_events = try c.decodeIfPresent(UInt64.self, forKey: .exit_node_active_events) ?? 0
        exit_unreachable = try c.decodeIfPresent(UInt64.self, forKey: .exit_unreachable) ?? 0
        recovery_total_ms = try c.decodeIfPresent(UInt64.self, forKey: .recovery_total_ms) ?? 0
        exit_node_active = try c.decodeIfPresent(Bool.self, forKey: .exit_node_active) ?? false
        ext_connected = try c.decodeIfPresent(Bool.self, forKey: .ext_connected) ?? false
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
        case .off: return "꺼짐"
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

final class WindowCoordinator: NSObject, NSWindowDelegate {
    static let shared = WindowCoordinator()
    private var mainWindow: NSWindow?
    private var onboardingWindow: NSWindow?

    func showMainWindow(client: DaemonClient, showSettings: Bool? = nil) {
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

    func showOnboarding(client: DaemonClient) {
        if let win = onboardingWindow {
            NSApp.setActivationPolicy(.regular)
            win.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }

        let view = OnboardingView(client: client) { [weak self] in
            self?.onboardingWindow?.close()
        }
        let host = NSHostingController(rootView: view)
        let win = NSWindow(contentViewController: host)
        win.title = "FreeDNS 시작하기"
        win.styleMask = [.titled, .closable, .fullSizeContentView]
        win.titlebarAppearsTransparent = true
        win.titleVisibility = .hidden
        win.isMovableByWindowBackground = true
        win.backgroundColor = .clear
        win.isOpaque = false
        win.setContentSize(NSSize(width: 380, height: 350))
        win.center()
        win.isReleasedWhenClosed = false
        win.delegate = self
        onboardingWindow = win

        NSApp.setActivationPolicy(.regular)
        win.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func windowWillClose(_ notification: Notification) {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
            let mOpen = self?.mainWindow?.isVisible ?? false
            let oOpen = self?.onboardingWindow?.isVisible ?? false
            if !mOpen && !oOpen {
                NSApp.setActivationPolicy(.accessory)
            }
        }
    }
}

final class DaemonClient: ObservableObject {
    static let shared = DaemonClient()

    @Published var desiredEnabled: Bool = false
    @Published var enabled: Bool = false
    @Published var proxyPort: UInt16 = 0
    @Published var generation: UInt64 = 0
    @Published var reachable: Bool = false
    @Published var metrics = MetricsSnapshot()
    @Published var config = AppConfig()
    @Published var launchAtLogin: Bool = false
    @Published var proxyTestResult: String? = nil
    @Published var saveFeedback: String? = nil
    @Published var lastErrorMessage: String? = nil
    @Published var isTestingProxy: Bool = false
    @Published var showingSettings: Bool = false

    private var timer: Timer?
    private let runDir: String
    private var activityToken: NSObjectProtocol?
    private var didCheckOnboarding = false
    private var didAutoStartDaemon = false

    private init() {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        self.runDir = "\(home)/Library/Application Support/FreeDNS/run"
        self.activityToken = ProcessInfo.processInfo.beginActivity(
            options: [.userInitiatedAllowingIdleSystemSleep, .latencyCritical],
            reason: "FreeDNS menu bar and main window control"
        )
        self.launchAtLogin = Self.isLaunchAgentInstalled()
        installNativeMessagingManifestIfBundled()
        refreshAll()
        timer = Timer.scheduledTimer(withTimeInterval: 2.0, repeats: true) { [weak self] _ in
            self?.refreshStatusAndMetrics()
        }
    }

    deinit {
        timer?.invalidate()
        if let token = activityToken {
            ProcessInfo.processInfo.endActivity(token)
        }
    }

    var effectiveState: EffectiveConnectionState {
        if !reachable {
            return desiredEnabled ? .error : .off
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
        metrics.doh_recover_ok + metrics.local_split_ok + metrics.stage2_ok + metrics.http_451_ok
    }

    func refreshAll() {
        refreshStatusAndMetrics()
        loadConfig()
    }

    func refreshStatusAndMetrics() {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            let stRes = self.send(IpcRequest(cmd: "status"))
            let mRes = self.send(IpcRequest(cmd: "metrics"))
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                switch stRes {
                case .success(let st):
                    self.reachable = true
                    self.enabled = st.enabled
                    self.desiredEnabled = st.enabled
                    self.proxyPort = st.proxy_port
                    self.generation = st.generation
                    self.lastErrorMessage = nil
                case .failure:
                    self.reachable = false
                    self.enabled = false
                    self.proxyPort = 0
                    self.lastErrorMessage = "프록시 서버에 연결할 수 없음"
                    if !self.didAutoStartDaemon {
                        self.didAutoStartDaemon = true
                        self.reconnectDaemon()
                    }
                }
                if case .success(let m) = mRes, let snap = m.metrics {
                    self.metrics = snap
                }
            }
        }
    }

    func loadConfig() {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            let res = self.send(IpcRequest(cmd: "get_config"))
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                if case .success(let reply) = res, let cfg = reply.config {
                    self.config = cfg
                    if !self.didCheckOnboarding && !cfg.onboarding_done {
                        self.didCheckOnboarding = true
                        WindowCoordinator.shared.showOnboarding(client: self)
                    }
                }
            }
        }
    }

    func saveConfig(_ newCfg: AppConfig, notifyUser: Bool = false) {
        self.config = newCfg
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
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
                    } else if let err = reply.error {
                        self.lastErrorMessage = err
                    }
                case .failure:
                    self.lastErrorMessage = "설정을 저장할 수 없음"
                }
            }
        }
    }

    func toggle(_ on: Bool) {
        desiredEnabled = on
        let cmd = on ? "enable" : "disable"
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            let res = self.send(IpcRequest(cmd: cmd))
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                switch res {
                case .success(let st):
                    self.reachable = true
                    self.enabled = st.enabled
                    self.desiredEnabled = st.enabled
                    self.proxyPort = st.proxy_port
                    self.generation = st.generation
                    self.lastErrorMessage = st.error
                case .failure:
                    self.reachable = false
                    self.lastErrorMessage = "프록시 서버에 연결할 수 없음"
                }
            }
        }
    }

    func reconnectDaemon() {
        ensureDaemonRunningIfBundled()
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in
            self?.refreshAll()
        }
    }

    func testExternalProxy() {
        isTestingProxy = true
        proxyTestResult = nil
        let cfgToSave = config
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            let saveRes = self.send(IpcRequest(cmd: "set_config", config: cfgToSave))
            if case .success(let sr) = saveRes, !sr.ok {
                DispatchQueue.main.async { [weak self] in
                    self?.isTestingProxy = false
                    self?.proxyTestResult = sr.error ?? "설정 오류"
                }
                return
            }
            let res = self.send(IpcRequest(cmd: "test_proxy"))
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.isTestingProxy = false
                switch res {
                case .success(let r):
                    self.proxyTestResult = r.ok ? (r.message ?? "연결 성공") : (r.error ?? "연결 실패")
                case .failure:
                    self.proxyTestResult = "프록시 서버에 연결할 수 없음"
                }
            }
        }
    }

    func resetSession() {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            _ = self.send(IpcRequest(cmd: "reset_session"))
            DispatchQueue.main.async { [weak self] in
                self?.refreshStatusAndMetrics()
            }
        }
    }

    func setLaunchAtLogin(_ enabled: Bool) {
        launchAtLogin = enabled
        let fm = FileManager.default
        let home = fm.homeDirectoryForCurrentUser.path
        let agentsDir = "\(home)/Library/LaunchAgents"
        let labels = ["dev.hyeonm9.freedns.daemon", "dev.hyeonm9.freedns.watchdog"]

        if enabled {
            try? fm.createDirectory(atPath: agentsDir, withIntermediateDirectories: true)
            for label in labels {
                let dst = "\(agentsDir)/\(label).plist"
                if let src = Bundle.main.url(forResource: label, withExtension: "plist")?.path {
                    try? fm.removeItem(atPath: dst)
                    try? fm.copyItem(atPath: src, toPath: dst)
                    Self.runLaunchctl(["bootstrap", "gui/\(getuid())", dst])
                }
            }
        } else {
            for label in labels {
                let dst = "\(agentsDir)/\(label).plist"
                Self.runLaunchctl(["bootout", "gui/\(getuid())/\(label)"])
                try? fm.removeItem(atPath: dst)
            }
        }
    }

    func copyExtensionsURL() {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString("chrome://extensions", forType: .string)
    }

    func openExtensionFolder() {
        if let resUrl = Bundle.main.resourceURL?.appendingPathComponent("Extension"),
           FileManager.default.fileExists(atPath: resUrl.path) {
            NSWorkspace.shared.activateFileViewerSelecting([resUrl])
            return
        }
        let fallback = URL(fileURLWithPath: "/Volumes/Hyeonssd/Developer/FreeDNS/extension")
        if FileManager.default.fileExists(atPath: fallback.path) {
            NSWorkspace.shared.activateFileViewerSelecting([fallback])
        }
    }

    func quitAll() {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            _ = self?.send(IpcRequest(cmd: "quit"))
            DispatchQueue.main.async {
                NSApplication.shared.terminate(nil)
            }
        }
    }

    private func installNativeMessagingManifestIfBundled() {
        let fm = FileManager.default
        let home = fm.homeDirectoryForCurrentUser.path
        let nmDir = "\(home)/Library/Application Support/Aside/NativeMessagingHosts"
        let dst = "\(nmDir)/dev.hyeonm9.freedns.json"
        if !fm.fileExists(atPath: dst),
           let src = Bundle.main.url(forResource: "dev.hyeonm9.freedns", withExtension: "json")?.path {
            try? fm.createDirectory(atPath: nmDir, withIntermediateDirectories: true)
            try? fm.copyItem(atPath: src, toPath: dst)
        }
    }

    private func ensureDaemonRunningIfBundled() {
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

    private static func isLaunchAgentInstalled() -> Bool {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        return FileManager.default.fileExists(
            atPath: "\(home)/Library/LaunchAgents/dev.hyeonm9.freedns.daemon.plist"
        )
    }

    private static func runLaunchctl(_ args: [String]) {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/bin/launchctl")
        p.arguments = args
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        try? p.run()
        p.waitUntilExit()
    }

    private func send(_ request: IpcRequest) -> Result<IpcResponse, Error> {
        let sockPath = "\(runDir)/ui.sock"
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            return .failure(NSError(domain: NSPOSIXErrorDomain, code: Int(errno)))
        }
        defer { close(fd) }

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

        guard let encoded = try? JSONEncoder().encode(request),
              var payload = String(data: encoded, encoding: .utf8) else {
            return .failure(NSError(domain: "FreeDNS", code: -2))
        }
        payload.append("\n")
        _ = payload.withCString { cstr in
            write(fd, cstr, strlen(cstr))
        }

        var buf = [UInt8](repeating: 0, count: 8192)
        let n = read(fd, &buf, buf.count)
        guard n > 0 else {
            return .failure(NSError(domain: "FreeDNS", code: -3))
        }
        do {
            let decoded = try JSONDecoder().decode(IpcResponse.self, from: Data(bytes: buf, count: n))
            return .success(decoded)
        } catch {
            return .failure(error)
        }
    }
}
