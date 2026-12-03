import Foundation

private enum UpdaterFailure: Error {
    case message(String)
}

@MainActor
final class Updater: ObservableObject {
    static let shared = Updater()

    nonisolated static let latestReleaseURL = URL(string: "https://api.github.com/repos/gord1128/Saetgil/releases/latest")!
    nonisolated static let expectedBundleID = "dev.hyeonm9.saetgil"
    nonisolated static var appManagementErrorMessage: String {
        String(localized: "시스템 설정 › 개인정보 보호 및 보안 › 앱 관리에서 샛길을 허용하세요")
    }

    @Published private(set) var state: UpdateState = .idle

    let currentVersionString: String
    private let currentVersion: AppVersion
    private var scheduleTask: Task<Void, Never>?
    private var activeTask: Task<Void, Never>?
    private var started = false

    private init() {
        let rawVersion = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.0.0"
        self.currentVersionString = rawVersion
        self.currentVersion = AppVersion(rawVersion) ?? AppVersion("0.0.0")!
    }

    /// Starts the automatic check schedule: 10 seconds after launch, then every 24 hours.
    func start() {
        guard !started else { return }
        started = true
        scheduleTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(10))
            while !Task.isCancelled {
                await self?.checkInBackground()
                try? await Task.sleep(for: .seconds(24 * 60 * 60))
            }
        }
    }

    /// Manual check triggered from Settings.
    func check() {
        guard state != .checking, state != .installing else { return }
        state = .checking
        let current = currentVersion
        let userAgent = "Saetgil/\(currentVersionString)"

        activeTask = Task { [weak self] in
            do {
                let data = try await Self.fetchLatestReleaseJSON(userAgent: userAgent)
                guard !Task.isCancelled, let self else { return }
                if let candidate = newerRelease(fromLatestJSON: data, current: current) {
                    self.state = .available(candidate)
                } else {
                    self.state = .upToDate
                }
            } catch {
                guard !Task.isCancelled, let self else { return }
                self.state = .failed(String(localized: "업데이트를 확인할 수 없습니다"))
            }
        }
    }

    /// Downloads, verifies, and installs the currently available update via its bundled installer.
    func install() {
        guard case .available(let candidate) = state else { return }
        state = .installing
        let userAgent = "Saetgil/\(currentVersionString)"
        let updatesDir = AppPaths.updatesCacheDirectory

        activeTask = Task { [weak self] in
            do {
                try await Task.detached(priority: .userInitiated) {
                    try Self.probeAppManagementPermission()
                    try FileManager.default.createDirectory(at: updatesDir, withIntermediateDirectories: true)
                }.value

                let shaLine = try await Self.downloadText(from: candidate.sha256URL, userAgent: userAgent)
                let zipURL = updatesDir.appendingPathComponent("Saetgil-\(candidate.version.string).zip")
                try await Self.downloadFile(from: candidate.zipURL, to: zipURL, userAgent: userAgent)

                let result = try await Task.detached(priority: .userInitiated) {
                    try Self.verifyExtractAndLaunchInstaller(
                        candidate: candidate,
                        zipURL: zipURL,
                        shaLine: shaLine,
                        updatesDir: updatesDir
                    )
                }.value

                guard let self else { return }
                let logURL = result.logURL
                let process = result.process
                process.terminationHandler = { [weak self] proc in
                    let status = proc.terminationStatus
                    guard status != 0 else { return }
                    let logText = (try? String(contentsOf: logURL, encoding: .utf8)) ?? ""
                    let message: String
                    if logText.contains("Operation not permitted") || logText.contains("Permission denied") {
                        message = Self.appManagementErrorMessage
                    } else {
                        message = String(localized: "업데이트 설치에 실패했습니다")
                    }
                    Task { @MainActor [weak self] in
                        guard let self else { return }
                        if case .installing = self.state {
                            self.state = .failed(message)
                        }
                    }
                }
            } catch UpdaterFailure.message(let message) {
                self?.state = .failed(message)
            } catch {
                self?.state = .failed(String(localized: "업데이트 설치에 실패했습니다"))
            }
        }
    }

    private func checkInBackground() async {
        guard state != .checking, state != .installing else { return }
        do {
            let data = try await Self.fetchLatestReleaseJSON(userAgent: "Saetgil/\(currentVersionString)")
            guard state != .checking, state != .installing else { return }
            if let candidate = newerRelease(fromLatestJSON: data, current: currentVersion) {
                state = .available(candidate)
            }
        } catch {
            // Background checks fail silently and retry on the next 24-hour cycle.
        }
    }

    private nonisolated static func fetchLatestReleaseJSON(userAgent: String) async throws -> Data {
        var request = URLRequest(url: latestReleaseURL)
        request.cachePolicy = .reloadIgnoringLocalCacheData
        request.timeoutInterval = 15
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        request.setValue(userAgent, forHTTPHeaderField: "User-Agent")

        let (data, response) = try await URLSession.shared.data(for: request)
        guard let http = response as? HTTPURLResponse, http.statusCode == 200 else {
            throw UpdaterFailure.message(String(localized: "업데이트를 확인할 수 없습니다"))
        }
        return data
    }

    private nonisolated static func downloadText(from url: URL, userAgent: String) async throws -> String {
        var request = URLRequest(url: url)
        request.cachePolicy = .reloadIgnoringLocalCacheData
        request.timeoutInterval = 30
        request.setValue(userAgent, forHTTPHeaderField: "User-Agent")

        let (data, response) = try await URLSession.shared.data(for: request)
        guard let http = response as? HTTPURLResponse, http.statusCode == 200,
              let text = String(data: data, encoding: .utf8) else {
            throw UpdaterFailure.message(String(localized: "업데이트 파일을 내려받지 못했습니다"))
        }
        return text
    }

    private nonisolated static func downloadFile(from url: URL, to destination: URL, userAgent: String) async throws {
        var request = URLRequest(url: url)
        request.cachePolicy = .reloadIgnoringLocalCacheData
        request.timeoutInterval = 120
        request.setValue(userAgent, forHTTPHeaderField: "User-Agent")

        let (tempURL, response) = try await URLSession.shared.download(for: request)
        guard let http = response as? HTTPURLResponse, http.statusCode == 200 else {
            try? FileManager.default.removeItem(at: tempURL)
            throw UpdaterFailure.message(String(localized: "업데이트 파일을 내려받지 못했습니다"))
        }
        let fm = FileManager.default
        if fm.fileExists(atPath: destination.path) {
            try? fm.removeItem(at: destination)
        }
        try fm.moveItem(at: tempURL, to: destination)
    }

    private nonisolated static func verifyExtractAndLaunchInstaller(
        candidate: ReleaseCandidate,
        zipURL: URL,
        shaLine: String,
        updatesDir: URL
    ) throws -> (process: Process, logURL: URL) {
        let fm = FileManager.default
        let workDir = updatesDir.appendingPathComponent("staging-\(UUID().uuidString)", isDirectory: true)
        var launchedInstaller = false
        defer {
            if !launchedInstaller {
                try? fm.removeItem(at: workDir)
            }
        }

        guard sha256Matches(fileAt: zipURL, expectedLine: shaLine) else {
            try? fm.removeItem(at: zipURL)
            throw UpdaterFailure.message(String(localized: "파일 무결성 확인에 실패했습니다"))
        }

        try fm.createDirectory(at: workDir, withIntermediateDirectories: true)
        let dittoStatus = runSync("/usr/bin/ditto", arguments: ["-x", "-k", zipURL.path, workDir.path])
        guard dittoStatus == 0 else {
            throw UpdaterFailure.message(String(localized: "업데이트 압축을 풀지 못했습니다"))
        }

        let extractedApp = workDir.appendingPathComponent("Saetgil.app", isDirectory: true)
        let infoPlistURL = extractedApp.appendingPathComponent("Contents/Info.plist")
        guard fm.fileExists(atPath: infoPlistURL.path),
              let infoData = try? Data(contentsOf: infoPlistURL),
              let plist = try? PropertyListSerialization.propertyList(from: infoData, format: nil) as? [String: Any],
              plist["CFBundleIdentifier"] as? String == expectedBundleID,
              let bundleShortVersion = plist["CFBundleShortVersionString"] as? String,
              AppVersion(bundleShortVersion) == candidate.version else {
            throw UpdaterFailure.message(String(localized: "업데이트 앱 정보가 올바르지 않습니다"))
        }

        let codesignStatus = runSync("/usr/bin/codesign", arguments: ["--verify", "--deep", "--strict", extractedApp.path])
        guard codesignStatus == 0 else {
            throw UpdaterFailure.message(String(localized: "업데이트 서명 확인에 실패했습니다"))
        }

        let installerScript = extractedApp.appendingPathComponent("Contents/Resources/install-app.sh")
        guard fm.fileExists(atPath: installerScript.path) else {
            throw UpdaterFailure.message(String(localized: "설치 스크립트를 찾을 수 없습니다"))
        }

        let logURL = updatesDir.appendingPathComponent("install-\(candidate.version.string).log")
        fm.createFile(atPath: logURL.path, contents: nil)
        let logHandle = try FileHandle(forWritingTo: logURL)

        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/bash")
        process.arguments = [installerScript.path, "--relaunch", extractedApp.path]
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = logHandle
        process.standardError = logHandle
        try process.run()
        try? logHandle.close()
        launchedInstaller = true
        return (process, logURL)
    }

    private nonisolated static func probeAppManagementPermission() throws {
        let fm = FileManager.default
        let installedApp = URL(fileURLWithPath: "/Applications/Saetgil.app", isDirectory: true)
        let probeParent = fm.fileExists(atPath: installedApp.path)
            ? installedApp
            : URL(fileURLWithPath: "/Applications", isDirectory: true)
        let probeURL = probeParent.appendingPathComponent(".saetgil-update-probe-\(ProcessInfo.processInfo.processIdentifier)")
        do {
            try Data().write(to: probeURL, options: .atomic)
            try? fm.removeItem(at: probeURL)
        } catch let error as NSError {
            if isPermissionError(error) {
                throw UpdaterFailure.message(appManagementErrorMessage)
            }
        }
    }

    private nonisolated static func isPermissionError(_ error: NSError) -> Bool {
        if error.domain == NSPOSIXErrorDomain && (error.code == Int(EPERM) || error.code == Int(EACCES)) {
            return true
        }
        if error.domain == NSCocoaErrorDomain && error.code == NSFileWriteNoPermissionError {
            return true
        }
        if let underlying = error.userInfo[NSUnderlyingErrorKey] as? NSError {
            return isPermissionError(underlying)
        }
        return false
    }

    private nonisolated static func runSync(_ executablePath: String, arguments: [String]) -> Int32 {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: executablePath)
        proc.arguments = arguments
        proc.standardInput = FileHandle.nullDevice
        proc.standardOutput = FileHandle.nullDevice
        proc.standardError = FileHandle.nullDevice
        do {
            try proc.run()
            proc.waitUntilExit()
            return proc.terminationStatus
        } catch {
            return -1
        }
    }
}
