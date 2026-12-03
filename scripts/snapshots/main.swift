import AppKit
import SwiftUI

func mainView(state: ConnectionState, isOn: Bool, toggleEnabled: Bool,
              server: ServerCardText, choice: ServerChoice,
              extensionStatus: ExtensionStatus) -> MainWindowView {
    MainWindowView(
        model: MainWindowState(
            state: state,
            isOn: isOn,
            toggleEnabled: toggleEnabled,
            server: server,
            serverChoice: choice,
            extensionStatus: extensionStatus
        ),
        onToggle: { _ in },
        onChooseServer: { _ in },
        onOpenSettings: {},
        onConnectExtension: {}
    )
}

let onServer = ServerCardText(title: "일본 · JP-FREE#32", subtitle: "WireGuard 서버", isWarning: false)
let offServer = ServerCardText(choice: .off, wireGuard: nil, hasWireGuardConfig: false,
                               wireGuardState: "off", wireGuardError: "", proxyURL: "")

let variants: [(name: String, view: MainWindowView, appearance: NSAppearance.Name)] = [
    ("main-on-light.png",
     mainView(state: .connected, isOn: true, toggleEnabled: true,
              server: onServer, choice: .wireGuard, extensionStatus: .connected),
     .aqua),
    ("main-on-dark.png",
     mainView(state: .connected, isOn: true, toggleEnabled: true,
              server: onServer, choice: .wireGuard, extensionStatus: .connected),
     .darkAqua),
    ("main-off-light.png",
     mainView(state: .off, isOn: false, toggleEnabled: true,
              server: offServer, choice: .off, extensionStatus: .disconnected),
     .aqua),
]

do {
    let directory = try snapshotOutputDirectory()
    for variant in variants {
        try renderSnapshot(
            variant.view,
            size: MainWindowView.windowSize,
            appearance: variant.appearance,
            to: directory.appendingPathComponent(variant.name)
        )
    }
} catch {
    FileHandle.standardError.write(Data("snapshot failed: \(error)\n".utf8))
    exit(1)
}