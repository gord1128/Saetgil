import AppKit
import ServiceManagement

/// Settings › General › "샛길 제거…": confirms, then hands off to the bundled uninstall.sh,
/// which quits this app before it removes the app, its agents, and its files.
@MainActor
enum Uninstaller {
    static func confirmAndRun(client: DaemonClient) {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = String(localized: "샛길을 제거할까요?")
        alert.informativeText = String(localized: "앱과 백그라운드 서비스, 브라우저 연결 파일을 지우고 샛길을 종료합니다. 브라우저에 설치한 샛길 확장은 확장 프로그램 페이지에서 직접 제거하세요.")
        // On macOS 27 the alert lays out a checkbox set as accessoryView but never draws it, so
        // the purge option uses the alert's own checkbox (normally "Don't ask again").
        alert.showsSuppressionButton = true
        let purge = alert.suppressionButton
        purge?.title = String(localized: "설정, WireGuard 구성, 기록도 지우기")
        purge?.state = .off
        alert.addButton(withTitle: String(localized: "제거")).hasDestructiveAction = true
        alert.addButton(withTitle: String(localized: "취소"))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        run(purge: purge?.state == .on, client: client)
    }

    private static func run(purge: Bool, client: DaemonClient) {
        guard let script = Bundle.main.url(forResource: "uninstall", withExtension: "sh") else {
            client.lastErrorMessage = String(localized: "샛길을 제거하지 못했습니다")
            return
        }
        // Fail before anything is stopped when macOS would refuse to delete the app bundle.
        do {
            try Updater.probeAppManagementPermission(destAppURL: Bundle.main.bundleURL)
        } catch {
            client.lastErrorMessage = Updater.permissionErrorMessage()
            return
        }
        // A shell script cannot unregister the SMAppService login item, so the app does it.
        if SMAppService.mainApp.status != .notRegistered {
            try? SMAppService.mainApp.unregister()
        }
        let log = FileManager.default.temporaryDirectory.appendingPathComponent("saetgil-uninstall.log")
        try? FileManager.default.removeItem(at: log)
        let arguments = [script.path] + (purge ? ["--purge"] : [])
        let spawned = spawnDetachedBash(
            arguments: arguments,
            environment: ["APP_PATH": Bundle.main.bundlePath],
            logPath: log.path
        )
        if spawned == nil {
            client.lastErrorMessage = String(localized: "샛길을 제거하지 못했습니다")
        }
    }
}
