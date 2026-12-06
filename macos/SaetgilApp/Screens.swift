import SwiftUI

// MARK: - Main window

/// Connects the pure MainWindowView to DaemonClient.
struct MainScreen: View {
    @ObservedObject var client: DaemonClient

    var body: some View {
        MainWindowView(
            model: model,
            onToggle: { client.toggle($0) },
            onChooseServer: { client.chooseServer($0) },
            onOpenSettings: { WindowCoordinator.shared.showSettings(client: client) },
            onConnectExtension: { WindowCoordinator.shared.showOnboarding(client: client) }
        )
    }

    private var model: MainWindowState {
        let choice = ServerChoice(config: client.config)
        return MainWindowState(
            state: client.effectiveState,
            isOn: client.desiredEnabled,
            toggleEnabled: client.reachable,
            server: ServerCardText(
                choice: choice,
                wireGuard: client.wireGuardServer,
                hasWireGuardConfig: client.hasWireGuardExitConfig,
                wireGuardState: client.metrics.wg_exit_state,
                wireGuardError: client.localizedWireGuardError,
                proxyURL: client.config.external_proxy_url,
                proxyError: client.proxyTestSucceeded == false ? client.proxyTestResult : nil,
                vpnGateState: client.metrics.vpngate_state,
                vpnGateServer: client.metrics.vpngate_server,
                vpnGateAcademic: client.metrics.vpngate_academic,
                vpnGateError: client.localizedVpnGateError
            ),
            serverChoice: choice,
            wireGuardServer: client.wireGuardServer,
            vpnGateServer: client.vpnGateLabel,
            extensionStatus: client.extensionStatus
        )
    }
}

// MARK: - Settings window

/// Connects the pure SettingsView tabs to DaemonClient.
struct SettingsScreen: View {
    @ObservedObject var client: DaemonClient
    @ObservedObject var updater: Updater = .shared
    let tab: SettingsTab
    @AppStorage(AppAppearance.defaultsKey) private var appearanceRaw = AppAppearance.system.rawValue

    @State private var advancedFeedback: String?
    @State private var advancedFeedbackIsError = false
    @State private var recoveryLogFeedback: String?
    @State private var recoveryLogFeedbackIsError = false
    @State private var diagnosticsFeedback: String?

    var body: some View {
        SettingsView(tab: tab, model: model, actions: actions)
    }

    private var model: SettingsModel {
        SettingsModel(
            launchAtLogin: client.launchAtLogin,
            launchAtLoginBusy: client.isUpdatingLaunchAtLogin,
            extensionStatus: client.extensionStatus,
            autoRecover: client.config.auto_recover,
            server: ServerChoice(config: client.config),
            wireGuard: client.wireGuardServer,
            hasWireGuardConfig: client.hasWireGuardExitConfig,
            wireGuardState: client.metrics.wg_exit_state,
            wireGuardError: client.localizedWireGuardError,
            wireGuardFeedback: client.wireGuardImportFeedback,
            wireGuardFeedbackIsError: client.wireGuardImportIsError,
            proxyURL: client.config.external_proxy_url,
            proxyUser: client.config.external_proxy_username,
            proxyPassword: client.config.external_proxy_password,
            proxyTesting: client.isTestingProxy,
            proxyResult: client.proxyTestResult,
            proxyResultOK: client.proxyTestSucceeded,
            splitSuffixes: client.config.extra_split_suffixes,
            sinkholeIPs: client.config.sinkhole_ips,
            advancedFeedback: advancedFeedback,
            advancedFeedbackIsError: advancedFeedbackIsError,
            counts: RecoveryCounts(client.metrics),
            errorMessage: client.lastErrorMessage,
            currentVersion: updater.currentVersionString,
            updateState: updater.state,
            appearance: AppAppearance(rawValue: appearanceRaw) ?? .system,
            recoveryLogEnabled: client.config.recovery_log_enabled,
            recoveryLogFeedback: recoveryLogFeedback,
            recoveryLogFeedbackIsError: recoveryLogFeedbackIsError,
            diagnosticsFeedback: diagnosticsFeedback,
            vpnGateState: client.metrics.vpngate_state,
            vpnGateServer: client.metrics.vpngate_server,
            vpnGateAcademic: client.metrics.vpngate_academic,
            vpnGateError: client.localizedVpnGateError,
            vpnGateSelectedServer: client.config.vpngate_server,
            vpnGateServers: client.vpnGateServers,
            vpnGateAcademicOnly: client.config.vpngate_academic_only,
            vpnGateRetrying: client.isRetryingVpnGate
        )
    }

    private var actions: SettingsActions {
        SettingsActions(
            setLaunchAtLogin: { client.setLaunchAtLogin($0) },
            showInstallGuide: { WindowCoordinator.shared.showOnboarding(client: client) },
            revealExtensionFolder: { client.openExtensionFolder() },
            setAutoRecover: { value in
                var next = client.config
                next.auto_recover = value
                client.saveConfig(next)
            },
            chooseServer: { client.chooseServer($0) },
            chooseVpnGateServer: { client.chooseVpnGateServer($0) },
            setVpnGateAcademicOnly: { client.setVpnGateAcademicOnly($0) },
            retryVpnGate: { client.retryVpnGate() },
            importWireGuard: { client.importWireGuardExitConfig() },
            testProxy: { url, username, password in
                client.testExternalProxy(
                    url: url.trimmingCharacters(in: .whitespacesAndNewlines),
                    username: username,
                    password: password
                )
            },
            saveProxy: { url, username, password in
                var next = client.config
                next.external_proxy_url = url.trimmingCharacters(in: .whitespacesAndNewlines)
                next.external_proxy_username = username
                next.external_proxy_password = password
                client.proxyTestResult = nil
                client.proxyTestSucceeded = nil
                client.saveConfig(next) { result in
                    switch result {
                    case .success:
                        client.proxyTestSucceeded = true
                        client.proxyTestResult = String(localized: "저장됨")
                        let shown = client.proxyResultGeneration
                        DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) {
                            if client.proxyResultGeneration == shown {
                                client.proxyTestResult = nil
                                client.proxyTestSucceeded = nil
                            }
                        }
                    case .failure(let error):
                        client.proxyTestSucceeded = false
                        client.proxyTestResult = error.message
                    }
                }
            },
            applyAdvanced: { suffixes, sinkholeIPs in
                applyAdvanced(suffixes, sinkholeIPs)
            },
            openRecoveryLog: { client.openRecoveryLog() },
            resetSession: {
                client.resetSession { ok in
                    let message = String(localized: "세션 초기화에 실패했습니다")
                    if ok {
                        if client.lastErrorMessage == message {
                            client.lastErrorMessage = nil
                        }
                    } else {
                        client.lastErrorMessage = message
                    }
                }
            },
            checkForUpdates: { updater.check() },
            installUpdate: { updater.install() },
            resizeContent: { WindowCoordinator.shared.resizeSettingsContent(by: $0) },
            setAppearance: { appearance in
                appearanceRaw = appearance.rawValue
                appearance.apply()
            },
            setRecoveryLogEnabled: { value in
                var next = client.config
                next.recovery_log_enabled = value
                client.saveConfig(next)
            },
            clearRecoveryLog: {
                client.clearRecoveryLog { ok in
                    recoveryLogFeedbackIsError = !ok
                    let message = ok ? String(localized: "복구 기록을 지웠습니다") : String(localized: "복구 기록을 지우지 못했습니다")
                    recoveryLogFeedback = message
                    DispatchQueue.main.asyncAfter(deadline: .now() + 3) {
                        if recoveryLogFeedback == message { recoveryLogFeedback = nil }
                    }
                }
            },
            copyDiagnostics: {
                client.copyDiagnostics(updateState: updater.state)
                let message = String(localized: "진단 정보를 복사했습니다")
                diagnosticsFeedback = message
                DispatchQueue.main.asyncAfter(deadline: .now() + 3) {
                    if diagnosticsFeedback == message { diagnosticsFeedback = nil }
                }
            },
            uninstall: { Uninstaller.confirmAndRun(client: client) }
        )
    }

    /// Same validation the legacy settings used: normalize domain suffixes, accept literal IPs only.
    private func applyAdvanced(_ suffixesDraft: String, _ sinkholeDraft: String) {
        let suffixes: [String]
        switch DomainSuffixes.normalize(suffixesDraft) {
        case .success(let normalized):
            suffixes = normalized
        case .failure(let error):
            advancedFeedbackIsError = true
            advancedFeedback = String(localized: "도메인 형식이 아닙니다: \(error.raw)")
            return
        }
        let ips = sinkholeDraft
            .split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        for ip in ips where !isValidIPAddress(ip) {
            advancedFeedbackIsError = true
            advancedFeedback = String(localized: "잘못된 IP 주소: \(ip)")
            return
        }

        var next = client.config
        next.extra_split_suffixes = suffixes
        next.sinkhole_ips = ips
        advancedFeedback = nil
        client.saveConfig(next) { result in
            switch result {
            case .success:
                let applied = String(localized: "적용됨")
                advancedFeedbackIsError = false
                advancedFeedback = applied
                DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) {
                    if advancedFeedback == applied {
                        advancedFeedback = nil
                    }
                }
            case .failure(let error):
                advancedFeedbackIsError = true
                advancedFeedback = error.message
            }
        }
    }
}

// MARK: - Onboarding sheet

/// Connects the pure OnboardingView to DaemonClient; the coordinator presents it as a sheet.
struct OnboardingScreen: View {
    @ObservedObject var client: DaemonClient
    let onClose: () -> Void

    @State private var selectedID: String?

    var body: some View {
        OnboardingView(model: model, actions: actions)
    }

    private var model: OnboardingModel {
        OnboardingModel(
            browsers: client.installedBrowsers,
            defaultBrowserID: client.defaultBrowserBundleID,
            selectedID: selectedID,
            status: client.extensionStatus,
            extensionFolderPath: client.resolvedExtensionFolderURL()?.path
        )
    }

    private var actions: OnboardingActions {
        OnboardingActions(
            select: { selectedID = $0.bundleID },
            openExtensionsPage: { client.openExtensionsPage(in: $0) },
            revealFolder: { client.openExtensionFolder() },
            copyFolderPath: { client.copyExtensionFolderPath() },
            copyExtensionsURL: { client.copyExtensionsURL() },
            close: { close() }
        )
    }

    /// Closing the sheet for any reason is the one-time onboarding acknowledgement.
    private func close() {
        if !client.config.onboarding_done {
            var next = client.config
            next.onboarding_done = true
            client.saveConfig(next)
        }
        onClose()
    }
}