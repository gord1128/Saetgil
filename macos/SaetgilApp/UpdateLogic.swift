import CryptoKit
import Foundation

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
