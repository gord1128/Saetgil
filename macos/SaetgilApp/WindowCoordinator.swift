import AppKit
import SwiftUI

/// Owns the app's real NSWindows: the fixed main window, the settings window with its
/// preference toolbar, and the onboarding sheet. Also keeps the app's activation policy and
/// DaemonClient's poll interval in sync with what is on screen.
final class WindowCoordinator: NSObject, NSWindowDelegate, NSToolbarDelegate {
    static let shared = WindowCoordinator()

    private var mainWindow: NSWindow?
    private var settingsWindow: NSWindow?
    private var onboardingSheet: NSWindow?
    private weak var client: DaemonClient?
    private let settingsSelection = SettingsSelection()
    private var settingsHost: NSView?
    private var settingsTab: SettingsTab {
        get { settingsSelection.tab }
        set { settingsSelection.tab = newValue }
    }

    // MARK: - Main window

    func showMainWindow(client: DaemonClient) {
        self.client = client
        if let win = mainWindow {
            activate(win)
            reportVisibility()
            return
        }

        let host = NSHostingController(rootView: MainScreen(client: client))
        host.safeAreaRegions = []
        let win = NSWindow(contentViewController: host)
        win.title = String(localized: "샛길")
        win.styleMask = [.titled, .closable, .fullSizeContentView]
        win.titlebarAppearsTransparent = true
        win.titleVisibility = .hidden
        // A fixed-size utility window: only the close button, like About This Mac.
        win.standardWindowButton(.miniaturizeButton)?.isHidden = true
        win.standardWindowButton(.zoomButton)?.isHidden = true
        win.isMovableByWindowBackground = true
        win.setContentSize(MainWindowView.windowSize)
        win.center()
        win.isReleasedWhenClosed = false
        win.delegate = self
        mainWindow = win
        activate(win)
    }

    // MARK: - Settings window

    @discardableResult
    func showSettings(client: DaemonClient, tab: SettingsTab? = nil) -> NSWindow {
        self.client = client
        let target = tab ?? settingsTab

        if let win = settingsWindow {
            if target != settingsTab {
                setSettingsContent(target, client: client, animate: win.isVisible)
            }
            activate(win)
            return win
        }

        settingsTab = target
        let size = settingsContentSize(tab: target, client: client)
        let host = NSHostingView(rootView: SettingsRoot(client: client, selection: settingsSelection))
        host.safeAreaRegions = []
        host.sizingOptions = []
        host.frame = NSRect(origin: .zero, size: size)
        host.autoresizingMask = [.width, .minYMargin]
        let container = NSView(frame: host.frame)
        container.clipsToBounds = true
        container.addSubview(host)
        settingsHost = host
        let win = NSWindow(
            contentRect: host.frame,
            styleMask: [.titled, .closable, .miniaturizable],
            backing: .buffered,
            defer: false
        )
        win.contentView = container
        win.title = target.title
        win.isReleasedWhenClosed = false
        win.delegate = self
        win.toolbarStyle = .preference

        let toolbar = NSToolbar(identifier: "settings")
        toolbar.delegate = self
        toolbar.allowsUserCustomization = false
        toolbar.displayMode = .iconAndLabel
        win.toolbar = toolbar
        win.toolbar?.selectedItemIdentifier = Self.identifier(for: target)
        win.center()
        settingsWindow = win
        activate(win)
        return win
    }

    /// The settings page scrolls and fills whatever height it is offered, so the window must never
    /// follow the SwiftUI size: with `.preferredContentSize` the two keep resizing each other until
    /// AppKit aborts ("needing another Update Constraints in Window pass"). The window is sized once
    /// per tab from a throwaway measuring view instead; taller content scrolls inside the page.
    private func settingsContentSize(tab: SettingsTab, client: DaemonClient) -> NSSize {
        let updater = MainActor.assumeIsolated { Updater.shared }
        let fitting = NSHostingView(rootView: SettingsScreen(client: client, updater: updater, tab: tab)).fittingSize
        return NSSize(width: max(fitting.width, 480), height: max(fitting.height, 1))
    }

    /// Switches the tab inside the one hosted view (no new view, so nothing blanks out) and
    /// resizes the window around it with the top edge held still.
    private func setSettingsContent(_ tab: SettingsTab, client: DaemonClient, animate: Bool) {
        guard let win = settingsWindow else { return }
        let contentHeight = settingsContentSize(tab: tab, client: client).height
        settingsTab = tab
        win.title = tab.title
        win.toolbar?.selectedItemIdentifier = Self.identifier(for: tab)
        fitSettings(contentHeight: contentHeight, animate: animate)
        reportVisibility()
    }

    /// Content inside the current tab grew or shrank (rows added or removed); follow it.
    func resizeSettingsContent(by delta: CGFloat) {
        guard let host = settingsHost else { return }
        // Reported from a layout pass; resizing inside it would re-enter AppKit's constraint pass.
        DispatchQueue.main.async { [weak self] in
            self?.fitSettings(contentHeight: host.frame.height + delta, animate: true)
        }
    }

    /// The hosted view takes its final height first and stays pinned to the top, so the window
    /// animation only reveals or covers its bottom; the page never relayouts or scrolls mid-way.
    private func fitSettings(contentHeight: CGFloat, animate: Bool) {
        guard let win = settingsWindow, let host = settingsHost, let container = host.superview else { return }
        let height = max(contentHeight, 1)
        host.frame = NSRect(x: 0, y: container.bounds.height - height, width: container.bounds.width, height: height)
        let chromeHeight = max(0, win.frame.height - win.contentLayoutRect.height)
        var target = win.frame
        target.size.height = height + chromeHeight
        target.origin.y = win.frame.maxY - target.height
        guard target != win.frame else { return }
        win.setFrame(target, display: true, animate: animate && win.isVisible)
    }

    // MARK: - Onboarding sheet

    func showOnboarding(client: DaemonClient, isFirstRun: Bool = false) {
        self.client = client
        showMainWindow(client: client)
        guard let main = mainWindow else { return }
        if onboardingSheet?.isVisible == true { return }

        let host = NSHostingController(
            rootView: OnboardingScreen(client: client) { [weak self] in
                self?.dismissOnboarding()
            }
        )
        host.safeAreaRegions = []
        host.sizingOptions = [.preferredContentSize]
        let height = max(host.view.fittingSize.height, 1)

        let sheet = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: OnboardingView.width, height: height),
            styleMask: [.titled],
            backing: .buffered,
            defer: false
        )
        sheet.contentViewController = host
        sheet.title = String(localized: "브라우저 확장")
        sheet.titlebarAppearsTransparent = true
        sheet.titleVisibility = .hidden
        sheet.isReleasedWhenClosed = false
        onboardingSheet = sheet

        NSApp.setActivationPolicy(.regular)
        main.beginSheet(sheet) { [weak self] _ in
            guard let self else { return }
            if self.onboardingSheet === sheet {
                self.onboardingSheet = nil
            }
            self.reportVisibility()
        }
        reportVisibility()
    }

    private func dismissOnboarding() {
        guard let sheet = onboardingSheet, let main = mainWindow else { return }
        onboardingSheet = nil
        main.endSheet(sheet)
        reportVisibility()
    }

    // MARK: - Quit

    func confirmQuit(client: DaemonClient) {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = String(localized: "샛길을 종료하면 우회가 중단됩니다.")
        alert.addButton(withTitle: String(localized: "종료"))
        alert.addButton(withTitle: String(localized: "취소"))
        alert.buttons.first?.hasDestructiveAction = true
        if alert.runModal() == .alertFirstButtonReturn {
            client.quitAll()
        }
    }

    // MARK: - NSToolbarDelegate

    private static func identifier(for tab: SettingsTab) -> NSToolbarItem.Identifier {
        NSToolbarItem.Identifier("settings.\(tab.rawValue)")
    }

    private static func tab(for identifier: NSToolbarItem.Identifier) -> SettingsTab? {
        SettingsTab.allCases.first { Self.identifier(for: $0) == identifier }
    }

    func toolbarDefaultItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
        SettingsTab.allCases.map(Self.identifier(for:))
    }

    func toolbarAllowedItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
        toolbarDefaultItemIdentifiers(toolbar)
    }

    func toolbarSelectableItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
        toolbarDefaultItemIdentifiers(toolbar)
    }

    func toolbar(
        _ toolbar: NSToolbar,
        itemForItemIdentifier itemIdentifier: NSToolbarItem.Identifier,
        willBeInsertedIntoToolbar flag: Bool
    ) -> NSToolbarItem? {
        guard let tab = Self.tab(for: itemIdentifier) else { return nil }
        let item = NSToolbarItem(itemIdentifier: itemIdentifier)
        item.label = tab.title
        item.paletteLabel = tab.title
        item.toolTip = tab.title
        item.image = NSImage(systemSymbolName: tab.symbol, accessibilityDescription: tab.title)
        item.target = self
        item.action = #selector(selectSettingsTab(_:))
        return item
    }

    @objc private func selectSettingsTab(_ sender: NSToolbarItem) {
        guard let tab = Self.tab(for: sender.itemIdentifier), let client else { return }
        setSettingsContent(tab, client: client, animate: settingsWindow?.isVisible ?? false)
    }

    // MARK: - Window lifecycle

    func windowWillClose(_ notification: Notification) {
        let closedWindow = notification.object as? NSWindow
        if closedWindow === self.settingsWindow {
            DaemonClient.shared.setSettingsConnectionVisible(false)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
            guard let self else { return }
            if closedWindow === self.mainWindow {
                self.onboardingSheet = nil
            }
            let windows = [self.mainWindow, self.settingsWindow, self.onboardingSheet]
            if !windows.contains(where: { $0?.isVisible == true }) {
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

    // MARK: - Helpers

    private func activate(_ window: NSWindow) {
        NSApp.setActivationPolicy(.regular)
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        reportVisibility()
    }

    /// Drives DaemonClient's adaptive poll interval (fast while any app window is on screen).
    private func reportVisibility() {
        let windows = [mainWindow, settingsWindow, onboardingSheet]
        let visible = windows.contains { window in
            guard let window else { return false }
            return window.isVisible && !window.isMiniaturized && window.occlusionState.contains(.visible)
        }
        DaemonClient.shared.setWindowsVisible(visible)
        let settingsConnectionVisible: Bool = {
            guard settingsTab == .connection, let win = settingsWindow else { return false }
            return win.isVisible && !win.isMiniaturized && win.occlusionState.contains(.visible)
        }()
        DaemonClient.shared.setSettingsConnectionVisible(settingsConnectionVisible)
    }
}
/// The settings tab shown inside the one settings hosting view.
final class SettingsSelection: ObservableObject {
    @Published var tab: SettingsTab = .general
}

/// Settings window content: a single SwiftUI view whose tab changes in place.
struct SettingsRoot: View {
    @ObservedObject var client: DaemonClient
    @ObservedObject var updater: Updater = .shared
    @ObservedObject var selection: SettingsSelection

    var body: some View {
        SettingsScreen(client: client, updater: updater, tab: selection.tab)
    }
}
