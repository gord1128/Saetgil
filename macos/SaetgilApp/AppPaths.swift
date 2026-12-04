import Foundation

enum AppPaths {
    static let supportDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Application Support/Saetgil", isDirectory: true)

    static let logsDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Logs/Saetgil", isDirectory: true)

    static let updatesCacheDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Caches/Saetgil/Updates", isDirectory: true)

    static let expectedAppBundlePath = "/Applications/Saetgil.app"

    static func isInstalledInApplications(
        bundleURL: URL,
        expectedPath: String = expectedAppBundlePath
    ) -> Bool {
        let resolvedBundle = bundleURL.resolvingSymlinksInPath().standardizedFileURL.path
        let resolvedExpected = URL(fileURLWithPath: expectedPath)
            .resolvingSymlinksInPath()
            .standardizedFileURL
            .path
        return resolvedBundle == resolvedExpected
    }
}
