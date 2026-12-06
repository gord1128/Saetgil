import AppKit
import SwiftUI

func metrics() -> MetricsSnapshot {
    var metrics = MetricsSnapshot()
    metrics.doh_recover_ok = 3
    metrics.local_split_ok = 7
    metrics.http_https_upgrade = 1
    metrics.stage2_ok = 1
    return metrics
}

func actions() -> SettingsActions {
    SettingsActions(
        setLaunchAtLogin: { _ in },
        showInstallGuide: {},
        revealExtensionFolder: {},
        setAutoRecover: { _ in },
        chooseServer: { _ in },
        importWireGuard: {},
        testProxy: { _, _, _ in },
        saveProxy: { _, _, _ in },
        applyAdvanced: { _, _ in },
        openRecoveryLog: {},
        resetSession: {},
        checkForUpdates: {},
        installUpdate: {}
    )
}

func model(server: ServerChoice = .wireGuard, errorMessage: String? = nil,
           updateState: UpdateState = .idle, hasWireGuardConfig: Bool = true,
           vpnGateState: String = "off", vpnGateServer: String = "",
           vpnGateAcademic: Bool = false, vpnGateError: String = "",
           vpnGateSelectedServer: String = "",
           vpnGateServers: [VpnGateServerInfo] = [],
           vpnGateAcademicOnly: Bool = false,
           vpnGateRetrying: Bool = false) -> SettingsModel {
    SettingsModel(
        launchAtLogin: true,
        launchAtLoginBusy: false,
        extensionStatus: .connected,
        autoRecover: true,
        server: server,
        wireGuard: hasWireGuardConfig ? WireGuardServerLabel(name: "JP-FREE#32", countryCode: "JP") : nil,
        hasWireGuardConfig: hasWireGuardConfig,
        wireGuardState: hasWireGuardConfig ? "up" : "off",
        wireGuardError: "",
        wireGuardFeedback: nil,
        wireGuardFeedbackIsError: false,
        proxyURL: "https://proxy.example.com:8080",
        proxyUser: "saetgil",
        proxyPassword: "password",
        proxyTesting: false,
        proxyResult: "연결됨",
        proxyResultOK: true,
        splitSuffixes: ["corp.internal", "lan"],
        sinkholeIPs: ["121.189.57.82"],
        advancedFeedback: nil,
        advancedFeedbackIsError: false,
        counts: RecoveryCounts(metrics()),
        errorMessage: errorMessage,
        currentVersion: "1.0.0",
        updateState: updateState,
        vpnGateState: vpnGateState,
        vpnGateServer: vpnGateServer,
        vpnGateAcademic: vpnGateAcademic,
        vpnGateError: vpnGateError,
        vpnGateSelectedServer: vpnGateSelectedServer,
        vpnGateServers: vpnGateServers,
        vpnGateAcademicOnly: vpnGateAcademicOnly,
        vpnGateRetrying: vpnGateRetrying
    )
}

func settingsView(_ tab: SettingsTab, server: ServerChoice = .wireGuard,
                  errorMessage: String? = nil, updateState: UpdateState = .idle,
                  hasWireGuardConfig: Bool = true, vpnGateState: String = "off",
                  vpnGateServer: String = "", vpnGateAcademic: Bool = false,
                  vpnGateError: String = "", vpnGateSelectedServer: String = "",
                  vpnGateServers: [VpnGateServerInfo] = [],
                  vpnGateAcademicOnly: Bool = false,
                  vpnGateRetrying: Bool = false) -> SettingsView {
    SettingsView(
        tab: tab,
        model: model(
            server: server,
            errorMessage: errorMessage,
            updateState: updateState,
            hasWireGuardConfig: hasWireGuardConfig,
            vpnGateState: vpnGateState,
            vpnGateServer: vpnGateServer,
            vpnGateAcademic: vpnGateAcademic,
            vpnGateError: vpnGateError,
            vpnGateSelectedServer: vpnGateSelectedServer,
            vpnGateServers: vpnGateServers,
            vpnGateAcademicOnly: vpnGateAcademicOnly,
            vpnGateRetrying: vpnGateRetrying
        ),
        actions: actions()
    )
}

let sampleCandidate = ReleaseCandidate(
    version: AppVersion("1.1.0")!,
    zipURL: URL(string: "https://github.com/gord1128/Saetgil/releases/download/v1.1.0/Saetgil-1.1.0.zip")!,
    signatureURL: URL(string: "https://github.com/gord1128/Saetgil/releases/download/v1.1.0/Saetgil-1.1.0.zip.sig")!
)

let sampleVpnGateServers: [VpnGateServerInfo] = [
    VpnGateServerInfo(host: "public-vpn-65", academic: true, speed_bps: 12_345_678, sessions: 40, ping_ms: 5),
    VpnGateServerInfo(host: "public-vpn-102", academic: false, speed_bps: 800_000, sessions: 12, ping_ms: nil),
]

let variants: [(name: String, view: SettingsView, appearance: NSAppearance.Name)] = [
    ("settings-general-light.png", settingsView(.general), .aqua),
    ("settings-general-dark.png", settingsView(.general), .darkAqua),
    ("settings-general-update-light.png", settingsView(.general, updateState: .available(sampleCandidate)), .aqua),
    ("settings-general-downloading-light.png", settingsView(.general, updateState: .downloading(0.6)), .aqua),
    ("settings-connection-light.png", settingsView(.connection), .aqua),
    ("settings-connection-dark.png", settingsView(.connection), .darkAqua),
    ("settings-connection-proxy-light.png", settingsView(.connection, server: .proxy), .aqua),
    ("settings-connection-vpngate-light.png",
     settingsView(.connection, server: .vpnGate, hasWireGuardConfig: false,
                  vpnGateState: "up", vpnGateServer: "public-vpn-65", vpnGateAcademic: true),
     .aqua),
    ("settings-connection-vpngate-dark.png",
     settingsView(.connection, server: .vpnGate, hasWireGuardConfig: false,
                  vpnGateState: "up", vpnGateServer: "public-vpn-102", vpnGateAcademic: false),
     .darkAqua),
    ("settings-connection-vpngate-error-light.png",
     settingsView(.connection, server: .vpnGate, hasWireGuardConfig: false,
                  vpnGateState: "error", vpnGateError: "사용할 수 있는 서버가 없습니다"),
     .aqua),
    ("settings-connection-vpngate-auto-light.png",
     settingsView(.connection, server: .vpnGate, hasWireGuardConfig: false,
                  vpnGateState: "up", vpnGateServer: "public-vpn-65", vpnGateAcademic: true,
                  vpnGateSelectedServer: "", vpnGateServers: sampleVpnGateServers),
     .aqua),
    ("settings-connection-vpngate-picked-light.png",
     settingsView(.connection, server: .vpnGate, hasWireGuardConfig: false,
                  vpnGateState: "up", vpnGateServer: "public-vpn-65", vpnGateAcademic: true,
                  vpnGateSelectedServer: "public-vpn-65", vpnGateServers: sampleVpnGateServers),
     .aqua),
    ("settings-connection-vpngate-fallback-light.png",
     settingsView(.connection, server: .vpnGate, hasWireGuardConfig: false,
                  vpnGateState: "up", vpnGateServer: "public-vpn-65", vpnGateAcademic: true,
                  vpnGateSelectedServer: "public-vpn-102", vpnGateServers: sampleVpnGateServers),
     .aqua),
    ("settings-connection-vpngate-fallback-retrying-light.png",
     settingsView(.connection, server: .vpnGate, hasWireGuardConfig: false,
                  vpnGateState: "up", vpnGateServer: "public-vpn-65", vpnGateAcademic: true,
                  vpnGateSelectedServer: "public-vpn-102", vpnGateServers: sampleVpnGateServers,
                  vpnGateRetrying: true),
     .aqua),
    ("settings-connection-vpngate-academic-only-light.png",
     settingsView(.connection, server: .vpnGate, hasWireGuardConfig: false,
                  vpnGateState: "up", vpnGateServer: "public-vpn-65", vpnGateAcademic: true,
                  vpnGateSelectedServer: "", vpnGateServers: sampleVpnGateServers,
                  vpnGateAcademicOnly: true),
     .aqua),
    ("settings-advanced-light.png", settingsView(.advanced), .aqua),
    ("settings-history-light.png", settingsView(.history), .aqua),
    ("settings-general-error-light.png", settingsView(.general, errorMessage: "로그인 항목 설정에 실패했습니다"), .aqua),
]

/// The settings window is sized the same way (`WindowCoordinator.settingsContentSize`).
@MainActor
func fittingHeight(_ view: SettingsView) -> CGFloat {
    NSHostingView(rootView: view).fittingSize.height
}

do {
    let directory = try snapshotOutputDirectory()
    for variant in variants {
        let size = CGSize(width: SettingsView.contentWidth,
                          height: MainActor.assumeIsolated { fittingHeight(variant.view) })
        print("\(variant.name): \(size)")
        try renderSnapshot(
            variant.view,
            size: size,
            appearance: variant.appearance,
            to: directory.appendingPathComponent(variant.name)
        )
    }
} catch {
    FileHandle.standardError.write(Data("snapshot failed: \(error)\n".utf8))
    exit(1)
}