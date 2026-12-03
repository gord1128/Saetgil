import AppKit
import SwiftUI

func onboardingView(browsers: [ChromiumBrowser], defaultBrowserID: String?,
                    selectedID: String?, status: ExtensionStatus) -> OnboardingView {
    OnboardingView(
        model: OnboardingModel(
            browsers: browsers,
            defaultBrowserID: defaultBrowserID,
            selectedID: selectedID,
            status: status,
            extensionFolderPath: NSHomeDirectory() + "/Library/Application Support/Saetgil/Extension"
        ),
        actions: OnboardingActions(
            select: { _ in },
            openExtensionsPage: { _ in },
            revealFolder: {},
            copyFolderPath: {},
            copyExtensionsURL: {},
            close: {}
        )
    )
}

let aside = ChromiumBrowser.all.first { $0.bundleID == "at.studio.AsideBrowser" }!
let chrome = ChromiumBrowser.all.first { $0.bundleID == "com.google.Chrome" }!

let variants: [(name: String, view: OnboardingView, appearance: NSAppearance.Name)] = [
    ("onboarding-single-light.png",
     onboardingView(browsers: [aside], defaultBrowserID: aside.bundleID,
                    selectedID: nil, status: .disconnected), .aqua),
    ("onboarding-multi-light.png",
     onboardingView(browsers: [aside, chrome], defaultBrowserID: aside.bundleID,
                    selectedID: nil, status: .disconnected), .aqua),
    ("onboarding-done-light.png",
     onboardingView(browsers: [aside], defaultBrowserID: aside.bundleID,
                    selectedID: aside.bundleID, status: .connected), .aqua),
    ("onboarding-reload-light.png",
     onboardingView(browsers: [aside, chrome], defaultBrowserID: aside.bundleID,
                    selectedID: nil, status: .reloadNeeded), .aqua),
    ("onboarding-single-dark.png",
     onboardingView(browsers: [aside], defaultBrowserID: aside.bundleID,
                    selectedID: nil, status: .disconnected), .darkAqua),
    ("onboarding-none-light.png",
     onboardingView(browsers: [], defaultBrowserID: nil, selectedID: nil, status: .disconnected), .aqua),
]

@MainActor
func fittingHeight(_ view: OnboardingView) -> CGFloat {
    let host = NSHostingView(rootView: view)
    host.frame = NSRect(x: 0, y: 0, width: OnboardingView.width, height: 1)
    host.layoutSubtreeIfNeeded()
    return host.fittingSize.height
}

do {
    let directory = try snapshotOutputDirectory()
    for variant in variants {
        let size = CGSize(width: OnboardingView.width,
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