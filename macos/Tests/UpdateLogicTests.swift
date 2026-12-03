import Foundation

func testUpdateLogic() {
    testAppVersionParsingAndOrdering()
    testNewerReleaseFromLatestJSON()
    testSha256Matches()
}

private func testAppVersionParsingAndOrdering() {
    let plain = AppVersion("1.2.3")
    checkEqual(plain?.major, 1, "plain major")
    checkEqual(plain?.minor, 2, "plain minor")
    checkEqual(plain?.patch, 3, "plain patch")
    checkEqual(plain?.string, "1.2.3", "plain string")

    let prefixed = AppVersion("v1.2.3")
    checkEqual(prefixed, plain, "v-prefix equals plain")
    checkEqual(prefixed?.string, "1.2.3", "v-prefix stripped in string")

    let invalid = [
        "v1.0.0-beta",
        "1.0.0-rc.1",
        "1.0.0+build",
        "1.0",
        "1.0.0.1",
        "vv1.0.0",
        "",
        "-1.0.0",
        "abc",
        "1.2.x",
    ]
    for sample in invalid {
        check(AppVersion(sample) == nil, "rejects invalid version '\(sample)'")
    }

    let v199 = AppVersion("v1.9.9")!
    let v1100 = AppVersion("v1.10.0")!
    let v19999 = AppVersion("1.99.99")!
    let v200 = AppVersion("2.0.0")!
    check(v1100 > v199, "1.10.0 > 1.9.9")
    check(v200 > v19999, "2.0.0 > 1.99.99")
    check(!(v199 < v199) && !(v199 > v199), "equal versions neither < nor >")
}

private func makeReleaseJSON(
    tag: String,
    draft: Bool? = nil,
    prerelease: Bool? = nil,
    assets: [(name: String, url: String)]
) -> Data {
    var obj: [String: Any] = [
        "tag_name": tag,
        "assets": assets.map { ["name": $0.name, "browser_download_url": $0.url] },
    ]
    if let draft { obj["draft"] = draft }
    if let prerelease { obj["prerelease"] = prerelease }
    return try! JSONSerialization.data(withJSONObject: obj)
}

private func testNewerReleaseFromLatestJSON() {
    let current = AppVersion("1.0.0")!
    let zipURL = "https://github.com/gord1128/Saetgil/releases/download/v1.1.0/Saetgil-1.1.0.zip"
    let shaURL = "https://github.com/gord1128/Saetgil/releases/download/v1.1.0/Saetgil-1.1.0.zip.sha256"

    let newerData = makeReleaseJSON(
        tag: "v1.1.0",
        draft: false,
        prerelease: false,
        assets: [
            ("Saetgil-1.1.0.zip", zipURL),
            ("Saetgil-1.1.0.zip.sha256", shaURL),
        ]
    )
    let expected = ReleaseCandidate(
        version: AppVersion("1.1.0")!,
        zipURL: URL(string: zipURL)!,
        sha256URL: URL(string: shaURL)!
    )
    checkEqual(newerRelease(fromLatestJSON: newerData, current: current), expected, "newer release with both assets")

    let sameData = makeReleaseJSON(
        tag: "v1.0.0",
        assets: [
            ("Saetgil-1.0.0.zip", "https://example.com/Saetgil-1.0.0.zip"),
            ("Saetgil-1.0.0.zip.sha256", "https://example.com/Saetgil-1.0.0.zip.sha256"),
        ]
    )
    check(newerRelease(fromLatestJSON: sameData, current: current) == nil, "same tag yields nil")

    let olderData = makeReleaseJSON(
        tag: "v0.9.9",
        assets: [
            ("Saetgil-0.9.9.zip", "https://example.com/Saetgil-0.9.9.zip"),
            ("Saetgil-0.9.9.zip.sha256", "https://example.com/Saetgil-0.9.9.zip.sha256"),
        ]
    )
    check(newerRelease(fromLatestJSON: olderData, current: current) == nil, "older tag yields nil")

    let missingSha = makeReleaseJSON(
        tag: "v1.1.0",
        assets: [("Saetgil-1.1.0.zip", zipURL)]
    )
    check(newerRelease(fromLatestJSON: missingSha, current: current) == nil, "missing sha256 asset yields nil")

    let missingZip = makeReleaseJSON(
        tag: "v1.1.0",
        assets: [("Saetgil-1.1.0.zip.sha256", shaURL)]
    )
    check(newerRelease(fromLatestJSON: missingZip, current: current) == nil, "missing zip asset yields nil")

    let betaTag = makeReleaseJSON(
        tag: "v1.1.0-beta",
        assets: [
            ("Saetgil-1.1.0-beta.zip", "https://example.com/Saetgil-1.1.0-beta.zip"),
            ("Saetgil-1.1.0-beta.zip.sha256", "https://example.com/Saetgil-1.1.0-beta.zip.sha256"),
        ]
    )
    check(newerRelease(fromLatestJSON: betaTag, current: current) == nil, "prerelease tag yields nil")

    let prereleaseFlag = makeReleaseJSON(
        tag: "v1.1.0",
        prerelease: true,
        assets: [
            ("Saetgil-1.1.0.zip", zipURL),
            ("Saetgil-1.1.0.zip.sha256", shaURL),
        ]
    )
    check(newerRelease(fromLatestJSON: prereleaseFlag, current: current) == nil, "prerelease flag yields nil")

    let draftFlag = makeReleaseJSON(
        tag: "v1.1.0",
        draft: true,
        assets: [
            ("Saetgil-1.1.0.zip", zipURL),
            ("Saetgil-1.1.0.zip.sha256", shaURL),
        ]
    )
    check(newerRelease(fromLatestJSON: draftFlag, current: current) == nil, "draft flag yields nil")

    check(newerRelease(fromLatestJSON: Data("not json".utf8), current: current) == nil, "malformed json yields nil")
}

private func testSha256Matches() {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("saetgil-sha-test-\(UUID().uuidString)", isDirectory: true)
    try! FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }

    let fileURL = dir.appendingPathComponent("Saetgil-1.0.0.zip")
    let payload = Data("hello saetgil\n".utf8)
    try! payload.write(to: fileURL)

    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: "/usr/bin/shasum")
    proc.arguments = ["-a", "256", fileURL.path]
    let pipe = Pipe()
    proc.standardOutput = pipe
    try! proc.run()
    proc.waitUntilExit()
    let shasumLine = String(data: pipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8)!
    let actualHex = shasumLine.split(whereSeparator: { $0.isWhitespace }).first.map(String.init) ?? ""

    check(actualHex.count == 64, "shasum produced 64 hex chars")
    check(sha256Matches(fileAt: fileURL, expectedLine: "\(actualHex)  Saetgil-1.0.0.zip\n"), "matches shasum line")
    check(sha256Matches(fileAt: fileURL, expectedLine: actualHex.uppercased()), "matches uppercase bare hex")

    let wrongHex = String(repeating: "0", count: 64)
    check(!sha256Matches(fileAt: fileURL, expectedLine: "\(wrongHex)  Saetgil-1.0.0.zip"), "wrong digest fails")
    check(!sha256Matches(fileAt: fileURL, expectedLine: "abcd  Saetgil-1.0.0.zip"), "short digest fails")
    check(!sha256Matches(fileAt: fileURL, expectedLine: ""), "empty line fails")
    check(!sha256Matches(fileAt: dir.appendingPathComponent("missing.zip"), expectedLine: actualHex), "missing file fails")
}
