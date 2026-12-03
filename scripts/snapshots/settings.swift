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
           updateState: UpdateState = .idle) -> SettingsModel {
    SettingsModel(
        launchAtLogin: true,
        launchAtLoginBusy: false,
        extensionConnected: true,
        autoRecover: true,
        server: server,
        wireGuard: WireGuardServerLabel(name: "JP-FREE#32", countryCode: "JP"),
        hasWireGuardConfig: true,
        wireGuardState: "up",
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
        updateState: updateState
    )
}

func settingsView(_ tab: SettingsTab, server: ServerChoice = .wireGuard,
                  errorMessage: String? = nil, updateState: UpdateState = .idle) -> SettingsView {
    SettingsView(
        tab: tab,
        model: model(server: server, errorMessage: errorMessage, updateState: updateState),
        actions: actions()
    )
}

let sampleCandidate = ReleaseCandidate(
    version: AppVersion("1.1.0")!,
    zipURL: URL(string: "https://github.com/gord1128/Saetgil/releases/download/v1.1.0/Saetgil-1.1.0.zip")!,
    sha256URL: URL(string: "https://github.com/gord1128/Saetgil/releases/download/v1.1.0/Saetgil-1.1.0.zip.sha256")!
)

let variants: [(name: String, view: SettingsView, size: CGSize, appearance: NSAppearance.Name)] = [
    ("settings-general-light.png", settingsView(.general), CGSize(width: 480, height: 265), .aqua),
    ("settings-general-update-light.png", settingsView(.general, updateState: .available(sampleCandidate)), CGSize(width: 480, height: 265), .aqua),
    ("settings-connection-light.png", settingsView(.connection), CGSize(width: 480, height: 195), .aqua),
    ("settings-connection-dark.png", settingsView(.connection), CGSize(width: 480, height: 195), .darkAqua),
    ("settings-connection-proxy-light.png", settingsView(.connection, server: .proxy), CGSize(width: 480, height: 350), .aqua),
    ("settings-advanced-light.png", settingsView(.advanced), CGSize(width: 480, height: 300), .aqua),
    ("settings-history-light.png", settingsView(.history), CGSize(width: 480, height: 210), .aqua),
    ("settings-general-error-light.png",
     settingsView(.general, errorMessage: "로그인 항목 설정에 실패했습니다"),
     CGSize(width: 480, height: 300), .aqua),
]

do {
    let directory = try snapshotOutputDirectory()
    for variant in variants {
        try renderSnapshot(
            variant.view,
            size: variant.size,
            appearance: variant.appearance,
            to: directory.appendingPathComponent(variant.name)
        )
    }
} catch {
    FileHandle.standardError.write(Data("snapshot failed: \(error)\n".utf8))
    exit(1)
}