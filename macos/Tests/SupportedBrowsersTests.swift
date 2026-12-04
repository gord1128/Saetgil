import Foundation

private func browser(named name: String) -> ChromiumBrowser {
    guard let browser = ChromiumBrowser.all.first(where: { $0.name == name }) else {
        fatalError("missing browser in contract table: \(name)")
    }
    return browser
}

func testSupportedBrowserChooser() {
    let aside = ChromiumBrowser.all[0]
    let chrome = browser(named: "Google Chrome")
    let brave = browser(named: "Brave")
    let chromium = browser(named: "Chromium")

    check(
        ChromiumBrowser.preferred(
            installed: [aside, chrome],
            defaultBrowserBundleID: "com.google.Chrome"
        )?.bundleID == "com.google.Chrome",
        "default browser wins when supported and installed"
    )

    check(
        ChromiumBrowser.preferred(
            installed: [aside, brave],
            defaultBrowserBundleID: "com.example.browser"
        )?.bundleID == aside.bundleID,
        "unsupported default browser falls back to the first table entry"
    )

    check(
        ChromiumBrowser.preferred(
            installed: [chromium, chrome],
            defaultBrowserBundleID: nil
        )?.bundleID == chrome.bundleID,
        "without the first table entry, first installed browser in table order wins"
    )

    check(
        ChromiumBrowser.preferred(installed: [], defaultBrowserBundleID: chrome.bundleID) == nil,
        "no installed browser yields nil"
    )
}

func testNativeMessagingManifestPath() {
    checkEqual(
        browser(named: "Arc").nativeMessagingManifestPath(home: "/Users/tester"),
        "/Users/tester/Library/Application Support/Arc/User Data/NativeMessagingHosts/dev.hyeonm9.saetgil.json",
        "Arc manifest path"
    )
    checkEqual(
        browser(named: "Microsoft Edge").nativeMessagingManifestPath(home: "/Users/tester"),
        "/Users/tester/Library/Application Support/Microsoft Edge/NativeMessagingHosts/dev.hyeonm9.saetgil.json",
        "Edge manifest path"
    )
}

func testAppPaths() {
    let home = FileManager.default.homeDirectoryForCurrentUser.path
    checkEqual(
        AppPaths.supportDirectory.path,
        "\(home)/Library/Application Support/Saetgil",
        "support directory path"
    )
    checkEqual(
        AppPaths.logsDirectory.path,
        "\(home)/Library/Logs/Saetgil",
        "logs directory path"
    )
    checkEqual(
        AppPaths.updatesCacheDirectory.path,
        "\(home)/Library/Caches/Saetgil/Updates",
        "updates cache directory path"
    )

    let fm = FileManager.default
    let tmp = fm.temporaryDirectory.appendingPathComponent("saetgil-app-path-\(UUID().uuidString)", isDirectory: true)
    let expectedDir = tmp.appendingPathComponent("Applications", isDirectory: true)
    let expectedApp = expectedDir.appendingPathComponent("Saetgil.app", isDirectory: true)
    let otherApp = tmp.appendingPathComponent("Downloads/Saetgil.app", isDirectory: true)
    let symlinkApp = tmp.appendingPathComponent("Symlink.app", isDirectory: true)
    try! fm.createDirectory(at: expectedApp, withIntermediateDirectories: true)
    try! fm.createDirectory(at: otherApp, withIntermediateDirectories: true)
    try! fm.createSymbolicLink(at: symlinkApp, withDestinationURL: expectedApp)
    defer { try? fm.removeItem(at: tmp) }

    check(
        AppPaths.isInstalledInApplications(bundleURL: expectedApp, expectedPath: expectedApp.path),
        "exact expected app path returns true"
    )
    check(
        !AppPaths.isInstalledInApplications(bundleURL: otherApp, expectedPath: expectedApp.path),
        "non-Applications path returns false"
    )
    check(
        AppPaths.isInstalledInApplications(bundleURL: symlinkApp, expectedPath: expectedApp.path),
        "symlink resolving to expected app path returns true"
    )
}