import CryptoKit
import Foundation

let allowedReleaseDownloadPrefix = "https://github.com/gord1128/Saetgil/releases/download/"

struct AppVersion: Comparable, Hashable, Sendable, CustomStringConvertible {
    let major: Int
    let minor: Int
    let patch: Int

    var string: String { "\(major).\(minor).\(patch)" }
    var description: String { string }

    init?(_ text: String) {
        var trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("v") {
            trimmed.removeFirst()
        }
        let parts = trimmed.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 3 else { return nil }
        var nums: [Int] = []
        nums.reserveCapacity(3)
        for part in parts {
            guard !part.isEmpty,
                  !(part.count > 1 && part.first == "0"),
                  part.allSatisfy({ $0.isASCII && $0.isNumber }),
                  let value = Int(part) else {
                return nil
            }
            nums.append(value)
        }
        self.major = nums[0]
        self.minor = nums[1]
        self.patch = nums[2]
    }

    static func < (lhs: AppVersion, rhs: AppVersion) -> Bool {
        (lhs.major, lhs.minor, lhs.patch) < (rhs.major, rhs.minor, rhs.patch)
    }
}

struct ReleaseCandidate: Equatable, Sendable {
    let version: AppVersion
    let zipURL: URL
    let signatureURL: URL
}

enum UpdateState: Equatable, Sendable {
    case idle
    case checking
    case upToDate
    case available(ReleaseCandidate)
    case downloading(Double?)
    case verifying
    case installing
    case failed(String)

    var isBusy: Bool {
        switch self {
        case .checking, .downloading, .verifying, .installing:
            return true
        case .idle, .upToDate, .available, .failed:
            return false
        }
    }
}

/// Monotonic generation token used by `Updater` to discard stale check/install replies.
struct UpdateOperationGate: Sendable {
    private(set) var current: UInt64 = 0

    mutating func begin() -> UInt64 {
        current &+= 1
        return current
    }

    func isCurrent(_ token: UInt64) -> Bool {
        token == current
    }
}

enum ExtractedUpdateError: Error, Equatable {
    case invalidStructure
    case missingInstaller
}

/// Validates that `workDir` contains only `Saetgil.app` (ignoring `__MACOSX`), that neither
/// `Saetgil.app` nor `Contents/Resources/install-app.sh` (nor intermediate dirs) is a symlink,
/// and that their resolved paths stay inside `workDir`.
func validateExtractedUpdate(in workDir: URL) throws -> (appURL: URL, installerURL: URL) {
    let fm = FileManager.default
    let entries: [String]
    do {
        entries = try fm.contentsOfDirectory(atPath: workDir.path)
    } catch {
        throw ExtractedUpdateError.invalidStructure
    }
    let significantEntries = entries.filter { $0 != "__MACOSX" }
    guard significantEntries == ["Saetgil.app"] else {
        throw ExtractedUpdateError.invalidStructure
    }

    let appURL = workDir.appendingPathComponent("Saetgil.app", isDirectory: true)
    let contentsURL = appURL.appendingPathComponent("Contents", isDirectory: true)
    let resourcesURL = contentsURL.appendingPathComponent("Resources", isDirectory: true)
    let infoPlistURL = contentsURL.appendingPathComponent("Info.plist", isDirectory: false)
    let installerURL = resourcesURL.appendingPathComponent("install-app.sh", isDirectory: false)

    for dirURL in [appURL, contentsURL, resourcesURL] {
        guard let attrs = try? fm.attributesOfItem(atPath: dirURL.path),
              (attrs[.type] as? FileAttributeType) == .typeDirectory else {
            throw ExtractedUpdateError.invalidStructure
        }
    }

    guard let infoAttrs = try? fm.attributesOfItem(atPath: infoPlistURL.path),
          (infoAttrs[.type] as? FileAttributeType) == .typeRegular else {
        throw ExtractedUpdateError.invalidStructure
    }

    let installerAttrs: [FileAttributeKey: Any]
    do {
        installerAttrs = try fm.attributesOfItem(atPath: installerURL.path)
    } catch {
        throw ExtractedUpdateError.missingInstaller
    }
    guard (installerAttrs[.type] as? FileAttributeType) == .typeRegular else {
        throw ExtractedUpdateError.invalidStructure
    }

    let resolvedWorkDir = workDir.resolvingSymlinksInPath().standardizedFileURL.path
    let workDirPrefix = resolvedWorkDir.hasSuffix("/") ? resolvedWorkDir : resolvedWorkDir + "/"
    let resolvedApp = appURL.resolvingSymlinksInPath().standardizedFileURL.path
    let resolvedInstaller = installerURL.resolvingSymlinksInPath().standardizedFileURL.path

    guard resolvedApp == workDirPrefix + "Saetgil.app",
          resolvedInstaller.hasPrefix(workDirPrefix),
          resolvedInstaller == resolvedApp + "/Contents/Resources/install-app.sh" else {
        throw ExtractedUpdateError.invalidStructure
    }

    return (appURL, installerURL)
}

/// Returns names of managed update-cache entries that should be deleted.
/// Keeps the newest `install-*.log` by modification date; older `install-*.log`,
/// `staging-*`, and `Saetgil-*.zip` entries older than `cutoff` are returned.
func staleUpdateCacheEntries(_ entries: [(name: String, modified: Date)], olderThan cutoff: Date) -> [String] {
    let newestInstallLog = entries
        .filter { $0.name.hasPrefix("install-") && $0.name.hasSuffix(".log") }
        .max { lhs, rhs in
            lhs.modified != rhs.modified ? lhs.modified < rhs.modified : lhs.name < rhs.name
        }?
        .name

    var stale: [String] = []
    for entry in entries {
        let name = entry.name
        let isInstallLog = name.hasPrefix("install-") && name.hasSuffix(".log")
        let isManaged = name.hasPrefix("staging-")
            || (name.hasPrefix("Saetgil-") && name.hasSuffix(".zip"))
            || isInstallLog
        guard isManaged else { continue }
        if isInstallLog && name == newestInstallLog {
            continue
        }
        if entry.modified < cutoff {
            stale.append(name)
        }
    }
    return stale
}

/// Removes stale `staging-*`, `Saetgil-*.zip`, and `install-*.log` entries older than `cutoff`,
/// preserving the most recent `install-*.log`.
func pruneOldUpdateCache(in updatesDir: URL, olderThan cutoff: Date) {
    let fm = FileManager.default
    guard let names = try? fm.contentsOfDirectory(atPath: updatesDir.path) else { return }
    let entries: [(name: String, modified: Date)] = names.compactMap { name in
        let entryURL = updatesDir.appendingPathComponent(name)
        guard let attrs = try? fm.attributesOfItem(atPath: entryURL.path),
              let mtime = attrs[.modificationDate] as? Date else {
            return nil
        }
        return (name, mtime)
    }
    for name in staleUpdateCacheEntries(entries, olderThan: cutoff) {
        try? fm.removeItem(at: updatesDir.appendingPathComponent(name))
    }
}

/// Reads and deletes any `install-failed-*` rollback marker in `updatesDir`.
/// Returns the trimmed first line of the newest marker when one was present, or `nil` if none existed.
func consumeInstallFailureMarker(in updatesDir: URL) -> String? {
    let fm = FileManager.default
    guard let names = try? fm.contentsOfDirectory(atPath: updatesDir.path) else { return nil }
    let markers = names.filter { $0.hasPrefix("install-failed-") }
    guard !markers.isEmpty else { return nil }

    let newestMarker = markers.max { lhs, rhs in
        let lDate = (try? fm.attributesOfItem(atPath: updatesDir.appendingPathComponent(lhs).path)[.modificationDate] as? Date) ?? .distantPast
        let rDate = (try? fm.attributesOfItem(atPath: updatesDir.appendingPathComponent(rhs).path)[.modificationDate] as? Date) ?? .distantPast
        return lDate != rDate ? lDate < rDate : lhs < rhs
    }

    var reason = ""
    if let newestMarker {
        let url = updatesDir.appendingPathComponent(newestMarker)
        if let text = try? String(contentsOf: url, encoding: .utf8) {
            let firstLine = text.split(whereSeparator: \.isNewline).first.map(String.init) ?? ""
            reason = firstLine.trimmingCharacters(in: .whitespacesAndNewlines)
        }
    }

    for name in markers {
        try? fm.removeItem(at: updatesDir.appendingPathComponent(name))
    }
    return reason
}

private struct GitHubReleaseAssetPayload: Decodable {
    let name: String
    let browser_download_url: String
}

private struct GitHubLatestReleasePayload: Decodable {
    let tag_name: String
    let draft: Bool?
    let prerelease: Bool?
    let assets: [GitHubReleaseAssetPayload]
}

func newerRelease(fromLatestJSON data: Data, current: AppVersion) -> ReleaseCandidate? {
    guard let payload = try? JSONDecoder().decode(GitHubLatestReleasePayload.self, from: data) else {
        return nil
    }
    guard payload.draft != true, payload.prerelease != true else {
        return nil
    }
    guard let version = AppVersion(payload.tag_name), version > current else {
        return nil
    }
    let zipName = "Saetgil-\(version.string).zip"
    let signatureName = "\(zipName).sig"
    guard let zipAsset = payload.assets.first(where: { $0.name == zipName }),
          let signatureAsset = payload.assets.first(where: { $0.name == signatureName }),
          zipAsset.browser_download_url.hasPrefix(allowedReleaseDownloadPrefix),
          signatureAsset.browser_download_url.hasPrefix(allowedReleaseDownloadPrefix),
          let zipURL = URL(string: zipAsset.browser_download_url),
          let signatureURL = URL(string: signatureAsset.browser_download_url),
          zipURL.scheme?.lowercased() == "https",
          signatureURL.scheme?.lowercased() == "https" else {
        return nil
    }
    return ReleaseCandidate(version: version, zipURL: zipURL, signatureURL: signatureURL)
}

/// Lowercase hex SHA-256 of the file, read in chunks; nil when it cannot be read.
func sha256Hex(fileAt url: URL) -> String? {
    guard let handle = try? FileHandle(forReadingFrom: url) else {
        return nil
    }
    defer { try? handle.close() }

    var hasher = SHA256()
    do {
        while let chunk = try handle.read(upToCount: 64 * 1024), !chunk.isEmpty {
            hasher.update(data: chunk)
        }
    } catch {
        return nil
    }
    return hasher.finalize().map { String(format: "%02x", $0) }.joined()
}

/// The bytes a release signature covers: the version and the archive's SHA-256, so a signature
/// cannot be moved to another version's archive. `scripts/sign-update.sh` signs the same bytes.
func updateSignatureMessage(version: AppVersion, zipSHA256Hex: String) -> Data {
    Data("saetgil-update-v1\n\(version.string)\n\(zipSHA256Hex.lowercased())\n".utf8)
}

/// The update keys an app trusts, from its Info.plist `SaetgilUpdatePublicKeys`: the release key
/// CI signs with, then the offline recovery key that can sign a release moving to a new
/// release key if that one is lost or leaked.
func updatePublicKeys(fromInfoDictionary info: [String: Any]) -> [String] {
    (info["SaetgilUpdatePublicKeys"] as? [String]) ?? []
}

/// Whether `signatureText` (a base64 Ed25519 signature; surrounding whitespace ignored) signs
/// `updateSignatureMessage` for the archive at `zipURL` under any of the raw 32-byte public keys.
func updateSignatureIsValid(
    zipAt zipURL: URL,
    version: AppVersion,
    signatureText: String,
    publicKeysBase64: [String]
) -> Bool {
    let publicKeys = publicKeysBase64.compactMap { key -> Curve25519.Signing.PublicKey? in
        guard let data = Data(base64Encoded: key.trimmingCharacters(in: .whitespacesAndNewlines)) else { return nil }
        return try? Curve25519.Signing.PublicKey(rawRepresentation: data)
    }
    guard !publicKeys.isEmpty,
          let signature = Data(base64Encoded: signatureText.trimmingCharacters(in: .whitespacesAndNewlines)),
          let digest = sha256Hex(fileAt: zipURL) else {
        return false
    }
    let message = updateSignatureMessage(version: version, zipSHA256Hex: digest)
    return publicKeys.contains { $0.isValidSignature(signature, for: message) }
}
