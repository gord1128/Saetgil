import Darwin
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
    nonisolated static var nonAdminPermissionErrorMessage: String {
        String(localized: "관리자 계정에서만 응용 프로그램 폴더를 업데이트할 수 있습니다")
    }

    @Published private(set) var state: UpdateState = .idle

    let currentVersionString: String
    private let currentVersion: AppVersion?
    private let launchDate = Date()
    private var operationGate = UpdateOperationGate()
    private var scheduleTask: Task<Void, Never>?
    private var checkTask: Task<Void, Never>?
    private var installTask: Task<Void, Never>?
    private var started = false

    private init() {
        let rawVersion = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
        self.currentVersionString = rawVersion
        self.currentVersion = AppVersion(rawVersion)
    }

    /// Prunes stale update artifacts and starts the automatic check schedule (10 s, then every 24 h).
    func start() {
        guard !started else { return }
        started = true
        let hadRollbackFailure = consumeInstallFailureMarker(in: AppPaths.updatesCacheDirectory) != nil
        if hadRollbackFailure {
            state = .failed(String(localized: "업데이트를 설치하지 못해 이전 버전으로 되돌렸습니다"))
        }
        let cutoff = launchDate
        Task.detached(priority: .utility) {
            pruneOldUpdateCache(in: AppPaths.updatesCacheDirectory, olderThan: cutoff)
        }
        guard currentVersion != nil else { return }
        scheduleTask = Task { [weak self] in
            if hadRollbackFailure {
                // Keep the rollback notice visible until the next 24-hour cycle or a manual check.
                try? await Task.sleep(for: .seconds(24 * 60 * 60))
            } else {
                try? await Task.sleep(for: .seconds(10))
            }
            while !Task.isCancelled {
                await self?.checkInBackground()
                try? await Task.sleep(for: .seconds(24 * 60 * 60))
            }
        }
    }

    /// Manual check triggered from Settings.
    func check() {
        guard !state.isBusy else { return }
        checkTask?.cancel()
        checkTask = nil
        let gen = operationGate.begin()
        guard let current = currentVersion else {
            state = .failed(String(localized: "업데이트를 확인할 수 없습니다"))
            return
        }
        state = .checking
        let userAgent = "Saetgil/\(currentVersionString)"

        checkTask = Task { [weak self] in
            do {
                let data = try await Self.fetchLatestReleaseJSON(userAgent: userAgent)
                guard !Task.isCancelled, let self, self.operationGate.isCurrent(gen) else { return }
                if let candidate = newerRelease(fromLatestJSON: data, current: current) {
                    self.state = .available(candidate)
                } else {
                    self.state = .upToDate
                }
            } catch {
                guard !Task.isCancelled, let self, self.operationGate.isCurrent(gen) else { return }
                self.state = .failed(String(localized: "업데이트를 확인할 수 없습니다"))
            }
        }
    }

    /// Downloads, verifies, and installs the currently available update via its bundled installer.
    func install() {
        guard case .available(let candidate) = state else { return }
        checkTask?.cancel()
        checkTask = nil
        let gen = operationGate.begin()
        state = .downloading(nil)
        let userAgent = "Saetgil/\(currentVersionString)"
        let updatesDir = AppPaths.updatesCacheDirectory
        let destAppURL = Bundle.main.bundleURL
        let logURL = updatesDir.appendingPathComponent("install-\(candidate.version.string).log")

        installTask = Task { [weak self] in
            guard let self else { return }
            do {
                try await Task.detached(priority: .userInitiated) {
                    try Self.probeAppManagementPermission(destAppURL: destAppURL)
                    try FileManager.default.createDirectory(at: updatesDir, withIntermediateDirectories: true)
                    Self.appendUpdateLog("download start version=\(candidate.version.string)", to: logURL, truncate: true)
                }.value

                let signatureText = try await Self.downloadText(from: candidate.signatureURL, userAgent: userAgent)
                let zipURL = updatesDir.appendingPathComponent("Saetgil-\(candidate.version.string).zip")
                try await Self.downloadFile(from: candidate.zipURL, to: zipURL, userAgent: userAgent) { [weak self] progress in
                    Task { @MainActor [weak self] in
                        guard let self, self.operationGate.isCurrent(gen), case .downloading = self.state else { return }
                        self.state = .downloading(progress)
                    }
                }
                let zipBytes = (try? FileManager.default.attributesOfItem(atPath: zipURL.path)[.size] as? NSNumber)?.int64Value ?? -1
                Self.appendUpdateLog("download end bytes=\(zipBytes)", to: logURL)

                guard self.operationGate.isCurrent(gen) else { return }
                self.state = .verifying

                let extracted = try await Task.detached(priority: .userInitiated) {
                    try Self.verifyAndExtractUpdate(
                        candidate: candidate,
                        zipURL: zipURL,
                        signatureText: signatureText,
                        updatesDir: updatesDir,
                        logURL: logURL
                    )
                }.value

                guard self.operationGate.isCurrent(gen) else {
                    try? FileManager.default.removeItem(at: extracted.workDir)
                    return
                }
                self.state = .installing

                try await Task.detached(priority: .userInitiated) { [weak self] in
                    try Self.launchInstaller(
                        workDir: extracted.workDir,
                        extractedApp: extracted.appURL,
                        installerScript: extracted.installerURL,
                        destPath: destAppURL.path,
                        logURL: logURL
                    ) { [weak self] status, logURL in
                        Task { @MainActor [weak self] in
                            guard let self, self.operationGate.isCurrent(gen) else { return }
                            if status != 0 {
                                let logText = (try? String(contentsOf: logURL, encoding: .utf8)) ?? ""
                                let message: String
                                if logText.contains("Operation not permitted") || logText.contains("Permission denied") {
                                    message = Self.permissionErrorMessage()
                                } else {
                                    message = String(localized: "업데이트 설치에 실패했습니다")
                                }
                                if case .installing = self.state {
                                    self.state = .failed(message)
                                }
                                return
                            }
                            // Installer exited 0, so this process should have been terminated and replaced.
                            // If it is still alive 5 seconds later, transition out of `.installing`.
                            try? await Task.sleep(for: .seconds(5))
                            guard self.operationGate.isCurrent(gen), case .installing = self.state else { return }
                            self.state = .failed(String(localized: "업데이트 설치에 실패했습니다"))
                        }
                    }
                }.value
            } catch UpdaterFailure.message(let message) {
                guard self.operationGate.isCurrent(gen) else { return }
                Self.appendUpdateLog("failed message=\(message)", to: logURL)
                self.state = .failed(message)
            } catch {
                guard self.operationGate.isCurrent(gen) else { return }
                Self.appendUpdateLog("failed error=\(error.localizedDescription)", to: logURL)
                self.state = .failed(String(localized: "업데이트 설치에 실패했습니다"))
            }
        }
    }

    private func checkInBackground() async {
        guard let current = currentVersion else { return }
        guard !state.isBusy else { return }
        checkTask?.cancel()
        let gen = operationGate.begin()
        let userAgent = "Saetgil/\(currentVersionString)"

        let task = Task { [weak self] in
            do {
                let data = try await Self.fetchLatestReleaseJSON(userAgent: userAgent)
                guard !Task.isCancelled, let self, self.operationGate.isCurrent(gen) else { return }
                guard !self.state.isBusy else { return }
                if let candidate = newerRelease(fromLatestJSON: data, current: current) {
                    self.state = .available(candidate)
                }
            } catch {
                // Background checks fail silently and retry on the next 24-hour cycle.
            }
        }
        checkTask = task
        await task.value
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

    private nonisolated static func appendUpdateLog(_ message: String, to logURL: URL, truncate: Bool = false) {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let line = "[\(formatter.string(from: Date()))] updater: \(message)\n"
        guard let data = line.data(using: .utf8) else { return }
        if truncate || !FileManager.default.fileExists(atPath: logURL.path) {
            try? data.write(to: logURL, options: .atomic)
            return
        }
        if let handle = try? FileHandle(forWritingTo: logURL) {
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: data)
        }
    }

    private final class DownloadDelegate: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
        private let destination: URL
        private let onProgress: @Sendable (Double?) -> Void
        private let lock = NSLock()
        private var continuation: CheckedContinuation<Void, Error>?
        private var didFinishMove = false
        private var failure: Error?
        private var hasEmittedProgress = false
        private var lastReportedFraction: Double?

        init(destination: URL, onProgress: @escaping @Sendable (Double?) -> Void) {
            self.destination = destination
            self.onProgress = onProgress
        }

        func setContinuation(_ continuation: CheckedContinuation<Void, Error>) {
            lock.lock()
            self.continuation = continuation
            lock.unlock()
        }

        private func finish(with error: Error?) {
            lock.lock()
            let cont = continuation
            continuation = nil
            lock.unlock()
            if let error {
                cont?.resume(throwing: error)
            } else {
                cont?.resume(returning: ())
            }
        }

        func urlSession(
            _ session: URLSession,
            downloadTask: URLSessionDownloadTask,
            didWriteData bytesWritten: Int64,
            totalBytesWritten: Int64,
            totalBytesExpectedToWrite: Int64
        ) {
            let next: Double?
            if totalBytesExpectedToWrite > 0 {
                next = min(max(Double(totalBytesWritten) / Double(totalBytesExpectedToWrite), 0), 1)
            } else {
                next = nil
            }
            lock.lock()
            let shouldEmit: Bool
            if !hasEmittedProgress {
                shouldEmit = true
            } else {
                switch (lastReportedFraction, next) {
                case (nil, nil):
                    shouldEmit = false
                case (nil, .some), (.some, nil):
                    shouldEmit = true
                case (.some(let prev), .some(let curr)):
                    shouldEmit = abs(curr - prev) >= 0.01 || curr >= 1.0
                }
            }
            if shouldEmit {
                hasEmittedProgress = true
                lastReportedFraction = next
            }
            lock.unlock()
            if shouldEmit {
                onProgress(next)
            }
        }

        func urlSession(
            _ session: URLSession,
            downloadTask: URLSessionDownloadTask,
            didFinishDownloadingTo location: URL
        ) {
            guard let http = downloadTask.response as? HTTPURLResponse, http.statusCode == 200 else {
                lock.lock()
                failure = UpdaterFailure.message(String(localized: "업데이트 파일을 내려받지 못했습니다"))
                lock.unlock()
                return
            }
            let fm = FileManager.default
            do {
                if fm.fileExists(atPath: destination.path) {
                    try? fm.removeItem(at: destination)
                }
                try fm.moveItem(at: location, to: destination)
                lock.lock()
                didFinishMove = true
                lock.unlock()
            } catch {
                lock.lock()
                failure = error
                lock.unlock()
            }
        }

        func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
            lock.lock()
            let recordedFailure = failure
            let moved = didFinishMove
            lock.unlock()

            if let error {
                finish(with: error)
            } else if let recordedFailure {
                finish(with: recordedFailure)
            } else if !moved {
                finish(with: UpdaterFailure.message(String(localized: "업데이트 파일을 내려받지 못했습니다")))
            } else {
                finish(with: nil)
            }
            session.finishTasksAndInvalidate()
        }
    }

    private nonisolated static func downloadFile(
        from url: URL,
        to destination: URL,
        userAgent: String,
        onProgress: @escaping @Sendable (Double?) -> Void
    ) async throws {
        var request = URLRequest(url: url)
        request.cachePolicy = .reloadIgnoringLocalCacheData
        request.timeoutInterval = 120
        request.setValue(userAgent, forHTTPHeaderField: "User-Agent")

        let delegate = DownloadDelegate(destination: destination, onProgress: onProgress)
        let session = URLSession(configuration: .ephemeral, delegate: delegate, delegateQueue: nil)
        let task = session.downloadTask(with: request)

        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                delegate.setContinuation(continuation)
                task.resume()
            }
        } onCancel: {
            task.cancel()
        }
    }

    private nonisolated static func verifyAndExtractUpdate(
        candidate: ReleaseCandidate,
        zipURL: URL,
        signatureText: String,
        updatesDir: URL,
        logURL: URL
    ) throws -> (workDir: URL, appURL: URL, installerURL: URL) {
        let fm = FileManager.default
        let workDir = updatesDir.appendingPathComponent("staging-\(UUID().uuidString)", isDirectory: true)
        var succeeded = false
        defer {
            if !succeeded {
                try? fm.removeItem(at: workDir)
            }
        }

        // The release key's public half ships in this app; a release that someone other than the
        // key holder uploaded (a taken-over account or CI) fails here, before anything runs.
        guard let publicKey = Bundle.main.object(forInfoDictionaryKey: "SaetgilUpdatePublicKey") as? String,
              updateSignatureIsValid(
                zipAt: zipURL,
                version: candidate.version,
                signatureText: signatureText,
                publicKeyBase64: publicKey
              ) else {
            try? fm.removeItem(at: zipURL)
            throw UpdaterFailure.message(String(localized: "업데이트 서명 확인에 실패했습니다"))
        }

        try fm.createDirectory(at: workDir, withIntermediateDirectories: true)
        let dittoStatus = runSync("/usr/bin/ditto", arguments: ["-x", "-k", zipURL.path, workDir.path])
        guard dittoStatus == 0 else {
            throw UpdaterFailure.message(String(localized: "업데이트 압축을 풀지 못했습니다"))
        }

        let extractedApp: URL
        let installerScript: URL
        do {
            (extractedApp, installerScript) = try validateExtractedUpdate(in: workDir)
        } catch ExtractedUpdateError.missingInstaller {
            throw UpdaterFailure.message(String(localized: "설치 스크립트를 찾을 수 없습니다"))
        } catch {
            throw UpdaterFailure.message(String(localized: "업데이트 앱 정보가 올바르지 않습니다"))
        }

        let infoPlistURL = extractedApp.appendingPathComponent("Contents/Info.plist")
        guard let infoData = try? Data(contentsOf: infoPlistURL),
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

        appendUpdateLog("verify end", to: logURL)
        succeeded = true
        return (workDir, extractedApp, installerScript)
    }

    private nonisolated static func launchInstaller(
        workDir: URL,
        extractedApp: URL,
        installerScript: URL,
        destPath: String,
        logURL: URL,
        onExit: @escaping @Sendable (Int32, URL) -> Void
    ) throws {
        var launchedInstaller = false
        defer {
            if !launchedInstaller {
                try? FileManager.default.removeItem(at: workDir)
            }
        }

        appendUpdateLog("installer spawn", to: logURL)
        guard let pid = spawnDetachedBash(
            arguments: [installerScript.path, "--dest", destPath, "--relaunch", extractedApp.path],
            logPath: logURL.path
        ) else {
            throw UpdaterFailure.message(String(localized: "업데이트 설치에 실패했습니다"))
        }
        launchedInstaller = true

        DispatchQueue.global(qos: .utility).async {
            var rawStatus: Int32 = 0
            while waitpid(pid, &rawStatus, 0) == -1 && errno == EINTR {}
            let exitCode: Int32
            if (rawStatus & 0x7f) == 0 {
                exitCode = (rawStatus >> 8) & 0xff
            } else {
                exitCode = 128 + (rawStatus & 0x7f)
            }
            onExit(exitCode, logURL)
        }
    }

    nonisolated static func probeAppManagementPermission(destAppURL: URL) throws {
        let fm = FileManager.default
        let probeParent = destAppURL.deletingLastPathComponent()
        let probeURL = probeParent.appendingPathComponent(".saetgil-update-probe-\(ProcessInfo.processInfo.processIdentifier)")
        do {
            try Data().write(to: probeURL, options: .atomic)
            try? fm.removeItem(at: probeURL)
        } catch let error as NSError {
            if isPermissionError(error) {
                throw UpdaterFailure.message(permissionErrorMessage())
            }
        }
    }

    nonisolated static func permissionErrorMessage() -> String {
        currentUserIsAdmin() ? appManagementErrorMessage : nonAdminPermissionErrorMessage
    }

    private nonisolated static func currentUserIsAdmin() -> Bool {
        if geteuid() == 0 {
            return true
        }
        var grp = group()
        var result: UnsafeMutablePointer<group>? = nil
        var buf = [CChar](repeating: 0, count: 4096)
        let rc = getgrnam_r("admin", &grp, &buf, buf.count, &result)
        guard rc == 0, result != nil else {
            return true
        }
        let adminGID = grp.gr_gid
        if getegid() == adminGID {
            return true
        }
        let count = getgroups(0, nil)
        guard count > 0 else { return false }
        var groups = [gid_t](repeating: 0, count: Int(count))
        let n = getgroups(count, &groups)
        guard n > 0 else { return false }
        return groups.prefix(Int(n)).contains(adminGID)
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

/// Spawns `/bin/bash <arguments…>` in its own session (`POSIX_SPAWN_SETSID`), so stopping
/// `Saetgil.app` cannot signal the script's process group, with stdin from /dev/null and
/// stdout/stderr appended to `logPath`. Returns nil when the spawn fails.
func spawnDetachedBash(arguments: [String], environment overrides: [String: String] = [:], logPath: String) -> pid_t? {
    var attr: posix_spawnattr_t?
    guard posix_spawnattr_init(&attr) == 0 else { return nil }
    defer { posix_spawnattr_destroy(&attr) }
    guard posix_spawnattr_setflags(&attr, Int16(POSIX_SPAWN_SETSID)) == 0 else { return nil }

    var actions: posix_spawn_file_actions_t?
    guard posix_spawn_file_actions_init(&actions) == 0 else { return nil }
    defer { posix_spawn_file_actions_destroy(&actions) }

    guard posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0) == 0,
          posix_spawn_file_actions_addopen(&actions, STDOUT_FILENO, logPath, O_WRONLY | O_CREAT | O_APPEND, 0o644) == 0,
          posix_spawn_file_actions_adddup2(&actions, STDOUT_FILENO, STDERR_FILENO) == 0 else {
        return nil
    }

    let argvStrings = ["/bin/bash"] + arguments
    var cArgv: [UnsafeMutablePointer<CChar>?] = argvStrings.map { strdup($0) } + [nil]
    defer { cArgv.compactMap { $0 }.forEach { free($0) } }

    var env = ProcessInfo.processInfo.environment
    if env["PATH"] == nil {
        env["PATH"] = "/usr/bin:/bin:/usr/sbin:/sbin"
    }
    env.merge(overrides) { _, new in new }
    let envStrings = env.map { "\($0.key)=\($0.value)" }
    var cEnv: [UnsafeMutablePointer<CChar>?] = envStrings.map { strdup($0) } + [nil]
    defer { cEnv.compactMap { $0 }.forEach { free($0) } }

    var pid: pid_t = 0
    guard posix_spawn(&pid, "/bin/bash", &actions, &attr, &cArgv, &cEnv) == 0 else { return nil }
    return pid
}
