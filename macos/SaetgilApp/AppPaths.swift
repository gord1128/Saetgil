import Foundation

enum AppPaths {
    static let supportDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Application Support/Saetgil", isDirectory: true)

    static let logsDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Logs/Saetgil", isDirectory: true)

    static let updatesCacheDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Caches/Saetgil/Updates", isDirectory: true)
}
