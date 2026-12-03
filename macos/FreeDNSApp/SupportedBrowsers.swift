import Foundation

/// The Chromium browsers FreeDNS can attach its extension to. This table is the single source
/// of truth for bundle IDs, per-user data directories, and extension pages; UI and daemon setup
/// both read it.
struct ChromiumBrowser: Identifiable, Equatable, Hashable {
    let name: String
    let bundleID: String
    /// Directory under ~/Library/Application Support, e.g. "Google/Chrome".
    let appSupportPath: String
    let extensionsURL: String

    var id: String { bundleID }

    static let all: [ChromiumBrowser] = [
        ChromiumBrowser(
            name: "Aside",
            bundleID: "at.studio.AsideBrowser",
            appSupportPath: "Aside",
            extensionsURL: "chrome://extensions/"
        ),
        ChromiumBrowser(
            name: "Google Chrome",
            bundleID: "com.google.Chrome",
            appSupportPath: "Google/Chrome",
            extensionsURL: "chrome://extensions/"
        ),
        ChromiumBrowser(
            name: "Brave",
            bundleID: "com.brave.Browser",
            appSupportPath: "BraveSoftware/Brave-Browser",
            extensionsURL: "brave://extensions/"
        ),
        ChromiumBrowser(
            name: "Arc",
            bundleID: "company.thebrowser.Browser",
            appSupportPath: "Arc/User Data",
            extensionsURL: "chrome://extensions/"
        ),
        ChromiumBrowser(
            name: "Microsoft Edge",
            bundleID: "com.microsoft.edgemac",
            appSupportPath: "Microsoft Edge",
            extensionsURL: "edge://extensions/"
        ),
        ChromiumBrowser(
            name: "Vivaldi",
            bundleID: "com.vivaldi.Vivaldi",
            appSupportPath: "Vivaldi",
            extensionsURL: "vivaldi://extensions/"
        ),
        ChromiumBrowser(
            name: "Chromium",
            bundleID: "org.chromium.Chromium",
            appSupportPath: "Chromium",
            extensionsURL: "chrome://extensions/"
        ),
    ]

    /// Native messaging manifest the browser reads for host `dev.hyeonm9.freedns`.
    func nativeMessagingManifestPath(home: String) -> String {
        "\(home)/Library/Application Support/\(appSupportPath)/NativeMessagingHosts/dev.hyeonm9.freedns.json"
    }

    /// The system default browser when FreeDNS supports it and it is installed, otherwise the
    /// first table entry when installed, otherwise the first installed browser in table order.
    static func preferred(
        installed: [ChromiumBrowser],
        defaultBrowserBundleID: String?
    ) -> ChromiumBrowser? {
        if let defaultBrowserBundleID,
           let match = installed.first(where: { $0.bundleID == defaultBrowserBundleID }) {
            return match
        }
        // Table order is the preference order: the first installed browser wins.
        let installedIDs = Set(installed.map(\.bundleID))
        return all.first(where: { installedIDs.contains($0.bundleID) })
    }
}