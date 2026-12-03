import AppKit
import SwiftUI

@main
struct SaetgilApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var appDelegate
    @ObservedObject private var client = DaemonClient.shared

    var body: some Scene {
        MenuBarExtra {
            MenuBarMenu(client: client)
        } label: {
            let state = client.effectiveState
            MenuBarGlyphLabel(glyph: MenuBarGlyph(state))
                .accessibilityLabel(Text("샛길: \(state.menuLabel)"))
        }
        .menuBarExtraStyle(.menu)
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        DaemonClient.shared.reconcileMainAppLoginItem()
        WindowCoordinator.shared.showMainWindow(client: DaemonClient.shared)
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag {
            WindowCoordinator.shared.showMainWindow(client: DaemonClient.shared)
        }
        return true
    }

    /// `saetgil://main` / `saetgil://settings` from the native messaging host or a browser.
    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls {
            guard let route = AppRoute(url: url) else { continue }
            switch route {
            case .main:
                WindowCoordinator.shared.showMainWindow(client: DaemonClient.shared)
            case .settings:
                WindowCoordinator.shared.showSettings(client: DaemonClient.shared)
            }
        }
    }
}

// MARK: - Menu bar menu

struct MenuBarMenu: View {
    @ObservedObject var client: DaemonClient

    var body: some View {
        let state = client.effectiveState
        Button {
            WindowCoordinator.shared.showMainWindow(client: client)
        } label: {
            Text("샛길").bold()
            Text(state.menuLabel)
        }
        Divider()
        Button(isOn ? "연결 해제" : "연결") {
            client.toggle(!isOn)
        }
        Divider()
        Text("브라우저 확장: \(extensionLabel)")
        Menu("서버") {
            Picker("서버", selection: Binding(
                get: { ServerChoice(config: client.config) },
                set: { client.chooseServer($0) }
            )) {
                ForEach(ServerChoice.allCases, id: \.self) { choice in
                    Text(serverTitle(choice)).tag(choice)
                }
            }
            .pickerStyle(.inline)
        }
        Divider()
        Button("샛길 열기") {
            WindowCoordinator.shared.showMainWindow(client: client)
        }
        Button("설정…") {
            WindowCoordinator.shared.showSettings(client: client)
        }
        .keyboardShortcut(",", modifiers: .command)
        Divider()
        Button("샛길 종료") {
            WindowCoordinator.shared.confirmQuit(client: client)
        }
        .keyboardShortcut("q", modifiers: .command)
    }

    private var isOn: Bool { client.desiredEnabled }

    private var extensionLabel: String {
        client.reachable && client.metrics.ext_connected ? "연결됨" : "연결 해제됨"
    }

    private func serverTitle(_ choice: ServerChoice) -> String {
        guard choice == .wireGuard else { return choice.title }
        guard let server = client.wireGuardServer else { return "WireGuard" }
        return "WireGuard · \(server.countryName ?? server.name)"
    }
}

// MARK: - Menu bar glyph

private struct MenuBarGlyphLabel: View {
    let glyph: MenuBarGlyph

    var body: some View {
        if let image = MenuBarGlyphImage.image(for: glyph) {
            Image(nsImage: image)
        } else {
            Image(systemName: "arrow.triangle.branch")
        }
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