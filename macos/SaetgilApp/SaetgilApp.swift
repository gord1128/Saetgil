import AppKit
import Combine
import SwiftUI

@main
struct SaetgilApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var appDelegate

    var body: some Scene {
        // The menu bar item is AppKit (StatusMenu) so its header can hold a real switch. An App
        // still needs a scene; this one is never shown because 설정… opens the app's own window.
        Settings { EmptyView() }
            .commands {
                CommandGroup(replacing: .appSettings) {
                    Button("설정…") {
                        WindowCoordinator.shared.showSettings(client: DaemonClient.shared)
                    }
                    .keyboardShortcut(",", modifiers: .command)
                }
            }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    private var statusMenu: StatusMenu?
    private var isInvalidLocation = false

    func applicationDidFinishLaunching(_ notification: Notification) {
        if !AppPaths.isInstalledInApplications(bundleURL: Bundle.main.bundleURL) {
            isInvalidLocation = true
            NSApp.activate(ignoringOtherApps: true)
            let alert = NSAlert()
            alert.alertStyle = .warning
            alert.messageText = String(localized: "샛길을 응용 프로그램 폴더로 옮기세요")
            alert.informativeText = String(localized: "응용 프로그램 폴더에서 열어야 브라우저 확장과 자동 실행이 동작합니다.")
            alert.addButton(withTitle: String(localized: "Finder에서 보기"))
            alert.addButton(withTitle: String(localized: "종료"))
            if alert.runModal() == .alertFirstButtonReturn {
                NSWorkspace.shared.activateFileViewerSelecting([Bundle.main.bundleURL])
            }
            NSApp.terminate(nil)
            return
        }
        AppAppearance.stored.apply()
        statusMenu = StatusMenu(client: DaemonClient.shared, updater: Updater.shared)
        DaemonClient.shared.reconcileMainAppLoginItem()
        Updater.shared.start()
        WindowCoordinator.shared.showMainWindow(client: DaemonClient.shared)
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if isInvalidLocation { return false }
        if !flag {
            WindowCoordinator.shared.showMainWindow(client: DaemonClient.shared)
        }
        return true
    }

    /// `saetgil://main` / `saetgil://settings[/tab]` from the native messaging host or a browser.
    func application(_ application: NSApplication, open urls: [URL]) {
        guard !isInvalidLocation else { return }
        for url in urls {
            guard let route = AppRoute(url: url) else { continue }
            switch route {
            case .main:
                WindowCoordinator.shared.showMainWindow(client: DaemonClient.shared)
            case .settings(let tab):
                WindowCoordinator.shared.showSettings(client: DaemonClient.shared, tab: tab)
            }
        }
    }
}

// MARK: - Appearance

extension AppAppearance {
    static var stored: AppAppearance {
        AppAppearance(rawValue: UserDefaults.standard.string(forKey: defaultsKey) ?? "") ?? .system
    }

    /// nil lets every window, the menu, and SwiftUI follow the system setting.
    func apply() {
        switch self {
        case .system: NSApp.appearance = nil
        case .light: NSApp.appearance = NSAppearance(named: .aqua)
        case .dark: NSApp.appearance = NSAppearance(named: .darkAqua)
        }
    }
}

// MARK: - Menu bar menu

/// The menu bar item and its menu, after Tailscale's: a header row with the state and a switch,
/// then the extension state, the server submenu, settings, open, and quit.
@MainActor
final class StatusMenu: NSObject {
    private let client: DaemonClient
    private let updater: Updater
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    private let extensionItem = NSMenuItem()
    private let serverItems: [(choice: ServerChoice, item: NSMenuItem)]
    private var updateItem = NSMenuItem()
    private var cancellables: Set<AnyCancellable> = []

    init(client: DaemonClient, updater: Updater) {
        self.client = client
        self.updater = updater
        serverItems = ServerChoice.allCases.map { ($0, NSMenuItem()) }
        super.init()

        let menu = NSMenu()
        menu.autoenablesItems = false

        let header = NSMenuItem()
        let headerView = NSHostingView(rootView: StatusMenuHeader(client: client))
        headerView.frame = NSRect(x: 0, y: 0, width: StatusMenuHeader.width, height: StatusMenuHeader.height)
        headerView.autoresizingMask = [.width]
        header.view = headerView
        menu.addItem(header)
        menu.addItem(.separator())

        extensionItem.isEnabled = false
        menu.addItem(extensionItem)
        let serverMenu = NSMenu()
        for entry in serverItems {
            entry.item.action = #selector(chooseServer(_:))
            entry.item.target = self
            entry.item.representedObject = entry.choice.rawValue
            serverMenu.addItem(entry.item)
        }
        let server = NSMenuItem(title: String(localized: "서버"), action: nil, keyEquivalent: "")
        server.submenu = serverMenu
        menu.addItem(server)
        menu.addItem(.separator())
        updateItem = command(String(localized: "업데이트 설치…"), key: "", #selector(openUpdateSettings))
        updateItem.isHidden = true
        menu.addItem(updateItem)
        let settings = command(String(localized: "설정…"), key: ",", #selector(openSettings))
        // macOS 27 adds a gear to Settings items. Set NSMenuItem.preferredImageVisibility (27.0+)
        // through the runtime, so the line works even when built with an older SDK (CI runners).
        let setVisibility = NSSelectorFromString("setPreferredImageVisibility:")
        if settings.responds(to: setVisibility) {
            settings.setValue(2, forKey: "preferredImageVisibility")  // NSMenuItemImageVisibilityHidden
        }
        menu.addItem(settings)
        menu.addItem(command(String(localized: "샛길 열기"), key: "", #selector(openMain)))
        menu.addItem(.separator())
        menu.addItem(command(String(localized: "샛길 종료"), key: "q", #selector(quit)))
        item.menu = menu

        // The main queue, not RunLoop.main: it also runs while the menu is open (event tracking).
        client.objectWillChange
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in MainActor.assumeIsolated { self?.refresh() } }
            .store(in: &cancellables)
        updater.objectWillChange
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in MainActor.assumeIsolated { self?.refresh() } }
            .store(in: &cancellables)
        refresh()
    }

    private func command(_ title: String, key: String, _ action: Selector) -> NSMenuItem {
        let entry = NSMenuItem(title: title, action: action, keyEquivalent: key)
        entry.target = self
        return entry
    }

    private func refresh() {
        let state = client.effectiveState
        if let button = item.button {
            button.image = MenuBarGlyphImage.image(for: MenuBarGlyph(state))
            button.setAccessibilityLabel(String(localized: "샛길: \(state.menuLabel)"))
        }
        extensionItem.title = String(localized: "브라우저 확장: \(client.extensionStatus.label)")
        let current = ServerChoice(config: client.config)
        for entry in serverItems {
            entry.item.title = entry.choice.menuTitle(wireGuard: client.wireGuardServer, vpnGate: client.vpnGateLabel)
            entry.item.state = entry.choice == current ? .on : .off
        }
        if case .available = updater.state {
            updateItem.isHidden = false
        } else {
            updateItem.isHidden = true
        }
    }

    @objc private func chooseServer(_ sender: NSMenuItem) {
        guard let raw = sender.representedObject as? String, let choice = ServerChoice(rawValue: raw) else { return }
        client.chooseServer(choice)
    }

    @objc private func openUpdateSettings() {
        WindowCoordinator.shared.showSettings(client: client, tab: .general)
    }

    @objc private func openSettings() {
        WindowCoordinator.shared.showSettings(client: client)
    }

    @objc private func openMain() {
        WindowCoordinator.shared.showMainWindow(client: client)
    }

    @objc private func quit() {
        WindowCoordinator.shared.confirmQuit(client: client)
    }
}

/// First menu row: name and state on the left, the on/off switch on the right.
private struct StatusMenuHeader: View {
    static let width: CGFloat = 250
    static let height: CGFloat = 40

    @ObservedObject var client: DaemonClient

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 0) {
                Text("샛길")
                    .font(.system(size: 13, weight: .bold))
                Text(client.effectiveState.menuLabel)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            Toggle("연결", isOn: Binding(get: { client.desiredEnabled }, set: { client.toggle($0) }))
                .labelsHidden()
                .accessibilityLabel(Text("연결"))
                .toggleStyle(.switch)
                .disabled(!client.reachable)
        }
        .padding(.leading, 16)
        .padding(.trailing, 20)
        // Fill the menu's width: a fixed width centers the row when longer items (English) widen the menu.
        .frame(minWidth: Self.width, maxWidth: .infinity, minHeight: Self.height, maxHeight: Self.height)
    }
}

/// Loads the 18pt template PDF for each connection state once.
private enum MenuBarGlyphImage {
    private static var cache: [MenuBarGlyph: NSImage] = [:]

    static func image(for glyph: MenuBarGlyph) -> NSImage? {
        if let cached = cache[glyph] {
            return cached
        }
        guard let url = Bundle.main.url(
            forResource: glyph.rawValue,
            withExtension: "pdf",
            subdirectory: "MenuBar"
        ), let image = NSImage(contentsOf: url) else {
            return nil
        }
        image.isTemplate = true
        image.size = NSSize(width: 18, height: 18)
        cache[glyph] = image
        return image
    }
}