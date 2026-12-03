import AppKit
import SwiftUI

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        WindowCoordinator.shared.showMainWindow(client: DaemonClient.shared, showSettings: false)
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag {
            WindowCoordinator.shared.showMainWindow(client: DaemonClient.shared, showSettings: false)
        }
        return true
    }
}

struct MenuPopoverView: View {
    @ObservedObject var client: DaemonClient

    var body: some View {
        let state = client.effectiveState

        VStack(alignment: .leading, spacing: 0) {
            HStack {
                HStack(spacing: 8) {
                    StatusDot(
                        color: state.dotColor,
                        size: 7,
                        activeHalo: state == .connected || state == .connecting
                    )
                    Text(state.label)
                        .font(FreeDNSTheme.suitSemiBold(14.5))
                        .foregroundColor(FreeDNSTheme.textPrimary)
                }
                Spacer()
                Toggle("FreeDNS 연결", isOn: Binding(
                    get: { client.desiredEnabled },
                    set: { client.toggle($0) }
                ))
                .labelsHidden()
                .toggleStyle(.switch)
                .tint(FreeDNSTheme.accent)
                .disabled(!client.reachable)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 13)

            HairlineDivider()

            VStack(spacing: 8) {
                HStack {
                    Text("브라우저 확장")
                        .font(FreeDNSTheme.suitRegular(12.5))
                        .foregroundColor(FreeDNSTheme.textSecondary)
                    Spacer()
                    Text(!client.reachable ? "확인 불가" : client.metrics.ext_connected ? "연결됨" : "대기")
                        .font(FreeDNSTheme.suitMedium(12.5))
                        .foregroundColor(FreeDNSTheme.textPrimary)
                }

                HStack {
                    Text("세션 복구")
                        .font(FreeDNSTheme.suitRegular(12.5))
                        .foregroundColor(FreeDNSTheme.textSecondary)
                    Spacer()
                    Text("\(client.todayRecoveryCount)건")
                        .font(FreeDNSTheme.suitMedium(12.5).monospacedDigit())
                        .foregroundColor(FreeDNSTheme.textSecondary)
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 11)

            HairlineDivider()

            VStack(spacing: 2) {
                if !client.reachable {
                    HoverMenuRow(
                        title: client.isReconnecting ? "데몬 연결 중..." : "데몬에 다시 연결",
                        icon: "arrow.clockwise"
                    ) {
                        client.reconnectDaemon()
                    }
                    .disabled(client.isReconnecting)
                }

                HoverMenuRow(title: "FreeDNS 창 열기", icon: "macwindow", shortcut: "⌘O") {
                    WindowCoordinator.shared.showMainWindow(client: client, showSettings: false)
                }
                .keyboardShortcut("o", modifiers: .command)

                HoverMenuRow(title: "설정...", icon: "gearshape", shortcut: "⌘,") {
                    WindowCoordinator.shared.showSettings(client: client)
                }
                .keyboardShortcut(",", modifiers: .command)

                HoverMenuRow(title: "종료", icon: "power", shortcut: "⌘Q") {
                    client.quitAll()
                }
                .keyboardShortcut("q", modifiers: .command)
            }
            .padding(.horizontal, 6)
            .padding(.vertical, 6)
        }
        .frame(width: 268)
        .background(.ultraThinMaterial)
        .background(WindowVisibilityReporter { client.setMenuVisible($0) })
    }
}

/// Reports whether the hosting NSWindow (the MenuBarExtra panel) is on screen.
private struct WindowVisibilityReporter: NSViewRepresentable {
    let onChange: (Bool) -> Void

    func makeNSView(context: Context) -> ReporterView {
        let view = ReporterView()
        view.onChange = onChange
        return view
    }

    func updateNSView(_ nsView: ReporterView, context: Context) {
        nsView.onChange = onChange
    }

    final class ReporterView: NSView {
        var onChange: (Bool) -> Void = { _ in }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            let center = NotificationCenter.default
            center.removeObserver(self)
            if let window {
                for name in [
                    NSWindow.didChangeOcclusionStateNotification,
                    NSWindow.didBecomeKeyNotification,
                    NSWindow.didResignKeyNotification,
                    NSWindow.willCloseNotification,
                ] {
                    center.addObserver(self, selector: #selector(windowStateChanged), name: name, object: window)
                }
            }
            report()
        }

        @objc private func windowStateChanged(_ notification: Notification) {
            // Re-read after AppKit finishes ordering the panel in or out.
            DispatchQueue.main.async { [weak self] in
                self?.report()
            }
        }

        private func report() {
            guard let window else {
                onChange(false)
                return
            }
            onChange(window.isVisible && window.occlusionState.contains(.visible))
        }
    }
}

@main
struct FreeDNSApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var appDelegate
    @ObservedObject private var client = DaemonClient.shared

    var body: some Scene {
        MenuBarExtra {
            MenuPopoverView(client: client)
        } label: {
            let state = client.effectiveState
            let filled = (state == .connected || state == .connecting || state == .extensionDisconnected)
            let badgeDot = (state == .error || state == .extensionDisconnected || state == .connecting)
            Image(nsImage: FreeDNSTheme.menuBarTemplateIcon(filled: filled, badgeDot: badgeDot))
                .accessibilityLabel(Text("FreeDNS: \(state.label)"))
        }
        .menuBarExtraStyle(.window)
    }
}
