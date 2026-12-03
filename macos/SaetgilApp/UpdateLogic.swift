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
    let sha256URL: URL
}

enum UpdateState: Equatable, Sendable {
    case idle
    case checking
    case upToDate
    case available(ReleaseCandidate)
    case installing
    case failed(String)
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

/// Removes stale `staging-*`, `Saetgil-*.zip`, and `install-*.log` entries older than `cutoff`.
func pruneOldUpdateCache(in updatesDir: URL, olderThan cutoff: Date) {
    let fm = FileManager.default
    guard let entries = try? fm.contentsOfDirectory(atPath: updatesDir.path) else { return }
    for name in entries {
        let isManagedArtifact = name.hasPrefix("staging-")
            || (name.hasPrefix("Saetgil-") && name.hasSuffix(".zip"))
            || (name.hasPrefix("install-") && name.hasSuffix(".log"))
        guard isManagedArtifact else { continue }
        let entryURL = updatesDir.appendingPathComponent(name)
        guard let attrs = try? fm.attributesOfItem(atPath: entryURL.path),
              let mtime = attrs[.modificationDate] as? Date,
              mtime < cutoff else {
            continue
        }
        try? fm.removeItem(at: entryURL)
    }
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
    let shaName = "\(zipName).sha256"
    guard let zipAsset = payload.assets.first(where: { $0.name == zipName }),
          let shaAsset = payload.assets.first(where: { $0.name == shaName }),
          zipAsset.browser_download_url.hasPrefix(allowedReleaseDownloadPrefix),
          shaAsset.browser_download_url.hasPrefix(allowedReleaseDownloadPrefix),
          let zipURL = URL(string: zipAsset.browser_download_url),
          let sha256URL = URL(string: shaAsset.browser_download_url),
          zipURL.scheme?.lowercased() == "https",
          sha256URL.scheme?.lowercased() == "https" else {
        return nil
    }
    return ReleaseCandidate(version: version, zipURL: zipURL, sha256URL: sha256URL)
}

func sha256Matches(fileAt url: URL, expectedLine: String) -> Bool {
    let trimmed = expectedLine.trimmingCharacters(in: .whitespacesAndNewlines)
    guard let token = trimmed.split(whereSeparator: { $0.isWhitespace }).first.map(String.init),
          token.count == 64,
          token.allSatisfy({ $0.isASCII && $0.isHexDigit }) else {
        return false
    }
    guard let handle = try? FileHandle(forReadingFrom: url) else {
        return false
    }
    defer { try? handle.close() }

    var hasher = SHA256()
    do {
        while let chunk = try handle.read(upToCount: 64 * 1024), !chunk.isEmpty {
            hasher.update(data: chunk)
        }
    } catch {
        return false
    }
    let digest = hasher.finalize()
    let actualHex = digest.map { String(format: "%02x", $0) }.joined()
    return actualHex == token.lowercased()
}
