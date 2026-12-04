import CryptoKit
import Foundation

func testUpdateLogic() {
    testAppVersionParsingAndOrdering()
    testNewerReleaseFromLatestJSON()
    testUpdateSignature()
    testValidateExtractedUpdate()
    testUpdateOperationGate()
    testPruneOldUpdateCache()
    testConsumeInstallFailureMarker()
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

    let zeroVersion = AppVersion("0.0.0")
    checkEqual(zeroVersion?.string, "0.0.0", "single zero component allowed")
    let zeroMinor = AppVersion("0.9.9")
    checkEqual(zeroMinor?.string, "0.9.9", "single leading zero major allowed")

    let invalid = [
        "v1.0.0-beta",
        "1.0.0-rc.1",
        "1.0.0+build",
        "1.0",
        "1.0.0.1",
        "vv1.0.0",
        "v01.02.03",
        "01.0.0",
        "1.02.0",
        "1.0.00",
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
    let sigURL = "https://github.com/gord1128/Saetgil/releases/download/v1.1.0/Saetgil-1.1.0.zip.sig"

    let newerData = makeReleaseJSON(
        tag: "v1.1.0",
        draft: false,
        prerelease: false,
        assets: [
            ("Saetgil-1.1.0.zip", zipURL),
            ("Saetgil-1.1.0.zip.sha256", "https://github.com/gord1128/Saetgil/releases/download/v1.1.0/Saetgil-1.1.0.zip.sha256"),
            ("Saetgil-1.1.0.zip.sig", sigURL),
        ]
    )
    let expected = ReleaseCandidate(
        version: AppVersion("1.1.0")!,
        zipURL: URL(string: zipURL)!,
        signatureURL: URL(string: sigURL)!
    )
    checkEqual(newerRelease(fromLatestJSON: newerData, current: current), expected, "newer release with zip and signature")

    let evilZip = makeReleaseJSON(
        tag: "v1.1.0",
        assets: [
            ("Saetgil-1.1.0.zip", "https://evil.example/Saetgil-1.1.0.zip"),
            ("Saetgil-1.1.0.zip.sig", sigURL),
        ]
    )
    check(newerRelease(fromLatestJSON: evilZip, current: current) == nil, "rejects non-GitHub zip URL")

    let otherRepo = makeReleaseJSON(
        tag: "v1.1.0",
        assets: [
            ("Saetgil-1.1.0.zip", "https://github.com/other/Saetgil/releases/download/v1.1.0/Saetgil-1.1.0.zip"),
            ("Saetgil-1.1.0.zip.sig", "https://github.com/other/Saetgil/releases/download/v1.1.0/Saetgil-1.1.0.zip.sig"),
        ]
    )
    check(newerRelease(fromLatestJSON: otherRepo, current: current) == nil, "rejects other GitHub repo URL")

    let badSigHost = makeReleaseJSON(
        tag: "v1.1.0",
        assets: [
            ("Saetgil-1.1.0.zip", zipURL),
            ("Saetgil-1.1.0.zip.sig", "https://evil.example/Saetgil-1.1.0.zip.sig"),
        ]
    )
    check(newerRelease(fromLatestJSON: badSigHost, current: current) == nil, "rejects non-GitHub signature URL")

    let sameData = makeReleaseJSON(
        tag: "v1.0.0",
        assets: [
            ("Saetgil-1.0.0.zip", "https://github.com/gord1128/Saetgil/releases/download/v1.0.0/Saetgil-1.0.0.zip"),
            ("Saetgil-1.0.0.zip.sig", "https://github.com/gord1128/Saetgil/releases/download/v1.0.0/Saetgil-1.0.0.zip.sig"),
        ]
    )
    check(newerRelease(fromLatestJSON: sameData, current: current) == nil, "same tag yields nil")

    let olderData = makeReleaseJSON(
        tag: "v0.9.9",
        assets: [
            ("Saetgil-0.9.9.zip", "https://github.com/gord1128/Saetgil/releases/download/v0.9.9/Saetgil-0.9.9.zip"),
            ("Saetgil-0.9.9.zip.sig", "https://github.com/gord1128/Saetgil/releases/download/v0.9.9/Saetgil-0.9.9.zip.sig"),
        ]
    )
    check(newerRelease(fromLatestJSON: olderData, current: current) == nil, "older tag yields nil")

    // Releases from before update signing carry only a .sha256; they are never offered.
    let unsigned = makeReleaseJSON(
        tag: "v1.1.0",
        assets: [
            ("Saetgil-1.1.0.zip", zipURL),
            ("Saetgil-1.1.0.zip.sha256", "https://github.com/gord1128/Saetgil/releases/download/v1.1.0/Saetgil-1.1.0.zip.sha256"),
        ]
    )
    check(newerRelease(fromLatestJSON: unsigned, current: current) == nil, "missing signature asset yields nil")

    let missingZip = makeReleaseJSON(
        tag: "v1.1.0",
        assets: [("Saetgil-1.1.0.zip.sig", sigURL)]
    )
    check(newerRelease(fromLatestJSON: missingZip, current: current) == nil, "missing zip asset yields nil")

    let betaTag = makeReleaseJSON(
        tag: "v1.1.0-beta",
        assets: [
            ("Saetgil-1.1.0-beta.zip", "https://github.com/gord1128/Saetgil/releases/download/v1.1.0-beta/Saetgil-1.1.0-beta.zip"),
            ("Saetgil-1.1.0-beta.zip.sig", "https://github.com/gord1128/Saetgil/releases/download/v1.1.0-beta/Saetgil-1.1.0-beta.zip.sig"),
        ]
    )
    check(newerRelease(fromLatestJSON: betaTag, current: current) == nil, "prerelease tag yields nil")

    let prereleaseFlag = makeReleaseJSON(
        tag: "v1.1.0",
        prerelease: true,
        assets: [
            ("Saetgil-1.1.0.zip", zipURL),
            ("Saetgil-1.1.0.zip.sig", sigURL),
        ]
    )
    check(newerRelease(fromLatestJSON: prereleaseFlag, current: current) == nil, "prerelease flag yields nil")

    let draftFlag = makeReleaseJSON(
        tag: "v1.1.0",
        draft: true,
        assets: [
            ("Saetgil-1.1.0.zip", zipURL),
            ("Saetgil-1.1.0.zip.sig", sigURL),
        ]
    )
    check(newerRelease(fromLatestJSON: draftFlag, current: current) == nil, "draft flag yields nil")

    check(newerRelease(fromLatestJSON: Data("not json".utf8), current: current) == nil, "malformed json yields nil")
}

private func testUpdateSignature() {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("saetgil-sig-test-\(UUID().uuidString)", isDirectory: true)
    try! FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }

    let zipURL = dir.appendingPathComponent("Saetgil-1.1.0.zip")
    try! Data("release archive\n".utf8).write(to: zipURL)
    let version = AppVersion("1.1.0")!
    let releaseKey = Curve25519.Signing.PrivateKey()
    let recoveryKey = Curve25519.Signing.PrivateKey()
    let trusted = updatePublicKeys(fromInfoDictionary: [
        "SaetgilUpdatePublicKeys": [
            releaseKey.publicKey.rawRepresentation.base64EncodedString(),
            recoveryKey.publicKey.rawRepresentation.base64EncodedString(),
        ],
    ])
    let message = updateSignatureMessage(version: version, zipSHA256Hex: sha256Hex(fileAt: zipURL)!)
    let signature = try! releaseKey.signature(for: message).base64EncodedString()
    let recoverySignature = try! recoveryKey.signature(for: message).base64EncodedString()

    check(updateSignatureIsValid(zipAt: zipURL, version: version, signatureText: signature + "\n", publicKeysBase64: trusted),
          "release key signature verifies")
    check(updateSignatureIsValid(zipAt: zipURL, version: version, signatureText: recoverySignature, publicKeysBase64: trusted),
          "recovery key signature verifies")

    let strangerSignature = try! Curve25519.Signing.PrivateKey().signature(for: message).base64EncodedString()
    check(!updateSignatureIsValid(zipAt: zipURL, version: version, signatureText: strangerSignature, publicKeysBase64: trusted),
          "signature from an untrusted key fails")
    check(!updateSignatureIsValid(zipAt: zipURL, version: AppVersion("1.1.1")!, signatureText: signature, publicKeysBase64: trusted),
          "signature moved to another version fails")

    let tamperedURL = dir.appendingPathComponent("tampered.zip")
    try! Data("release archive!\n".utf8).write(to: tamperedURL)
    check(!updateSignatureIsValid(zipAt: tamperedURL, version: version, signatureText: signature, publicKeysBase64: trusted),
          "changed archive fails")
    check(!updateSignatureIsValid(zipAt: zipURL, version: version, signatureText: "not base64", publicKeysBase64: trusted),
          "garbage signature fails")
    check(!updateSignatureIsValid(zipAt: zipURL, version: version, signatureText: signature,
                                  publicKeysBase64: updatePublicKeys(fromInfoDictionary: [:])),
          "app without trusted keys fails")
    check(!updateSignatureIsValid(zipAt: dir.appendingPathComponent("missing.zip"), version: version,
                                  signatureText: signature, publicKeysBase64: trusted),
          "missing archive fails")
}

private func testValidateExtractedUpdate() {
    let fm = FileManager.default
    let root = fm.temporaryDirectory.appendingPathComponent("saetgil-extract-test-\(UUID().uuidString)", isDirectory: true)
    try! fm.createDirectory(at: root, withIntermediateDirectories: true)
    defer { try? fm.removeItem(at: root) }

    func makeValidWorkDir(_ name: String) -> URL {
        let dir = root.appendingPathComponent(name, isDirectory: true)
        let res = dir.appendingPathComponent("Saetgil.app/Contents/Resources", isDirectory: true)
        try! fm.createDirectory(at: res, withIntermediateDirectories: true)
        try! Data("<plist/>".utf8).write(to: dir.appendingPathComponent("Saetgil.app/Contents/Info.plist"))
        try! Data("#!/bin/bash\n".utf8).write(to: res.appendingPathComponent("install-app.sh"))
        return dir
    }

    // Valid layout with __MACOSX ignored
    let validDir = makeValidWorkDir("valid")
    try! fm.createDirectory(at: validDir.appendingPathComponent("__MACOSX", isDirectory: true), withIntermediateDirectories: true)
    let validated = try? validateExtractedUpdate(in: validDir)
    check(validated != nil, "valid extracted layout passes even with __MACOSX")

    // Extra top-level entry rejected
    let extraDir = makeValidWorkDir("extra")
    try! Data("oops".utf8).write(to: extraDir.appendingPathComponent("README.txt"))
    do {
        _ = try validateExtractedUpdate(in: extraDir)
        check(false, "extra top-level entry should fail")
    } catch let err as ExtractedUpdateError {
        checkEqual(err, .invalidStructure, "extra top-level entry throws invalidStructure")
    } catch {
        check(false, "unexpected error for extra entry: \(error)")
    }

    // Symlinked Saetgil.app rejected
    let outsideApp = makeValidWorkDir("outside-source").appendingPathComponent("Saetgil.app")
    let symlinkAppDir = root.appendingPathComponent("symlink-app", isDirectory: true)
    try! fm.createDirectory(at: symlinkAppDir, withIntermediateDirectories: true)
    try! fm.createSymbolicLink(at: symlinkAppDir.appendingPathComponent("Saetgil.app"), withDestinationURL: outsideApp)
    do {
        _ = try validateExtractedUpdate(in: symlinkAppDir)
        check(false, "symlinked Saetgil.app should fail")
    } catch let err as ExtractedUpdateError {
        checkEqual(err, .invalidStructure, "symlinked Saetgil.app throws invalidStructure")
    } catch {
        check(false, "unexpected error for symlink app: \(error)")
    }

    // Symlinked install-app.sh rejected
    let evilScript = root.appendingPathComponent("evil.sh")
    try! Data("#!/bin/bash\n".utf8).write(to: evilScript)
    let symlinkInstallerDir = makeValidWorkDir("symlink-installer")
    let installerPath = symlinkInstallerDir.appendingPathComponent("Saetgil.app/Contents/Resources/install-app.sh")
    try! fm.removeItem(at: installerPath)
    try! fm.createSymbolicLink(at: installerPath, withDestinationURL: evilScript)
    do {
        _ = try validateExtractedUpdate(in: symlinkInstallerDir)
        check(false, "symlinked install-app.sh should fail")
    } catch let err as ExtractedUpdateError {
        checkEqual(err, .invalidStructure, "symlinked install-app.sh throws invalidStructure")
    } catch {
        check(false, "unexpected error for symlink installer: \(error)")
    }

    // Symlinked Contents/Resources escaping workDir rejected
    let symlinkResourcesDir = makeValidWorkDir("symlink-resources")
    let resDir = symlinkResourcesDir.appendingPathComponent("Saetgil.app/Contents/Resources")
    let escapedRes = root.appendingPathComponent("escaped-res", isDirectory: true)
    try! fm.createDirectory(at: escapedRes, withIntermediateDirectories: true)
    try! Data("#!/bin/bash\n".utf8).write(to: escapedRes.appendingPathComponent("install-app.sh"))
    try! fm.removeItem(at: resDir)
    try! fm.createSymbolicLink(at: resDir, withDestinationURL: escapedRes)
    do {
        _ = try validateExtractedUpdate(in: symlinkResourcesDir)
        check(false, "symlinked Contents/Resources should fail")
    } catch let err as ExtractedUpdateError {
        checkEqual(err, .invalidStructure, "symlinked Contents/Resources throws invalidStructure")
    } catch {
        check(false, "unexpected error for symlink resources: \(error)")
    }

    // Missing install-app.sh throws missingInstaller
    let missingInstallerDir = makeValidWorkDir("missing-installer")
    try! fm.removeItem(at: missingInstallerDir.appendingPathComponent("Saetgil.app/Contents/Resources/install-app.sh"))
    do {
        _ = try validateExtractedUpdate(in: missingInstallerDir)
        check(false, "missing install-app.sh should fail")
    } catch let err as ExtractedUpdateError {
        checkEqual(err, .missingInstaller, "missing install-app.sh throws missingInstaller")
    } catch {
        check(false, "unexpected error for missing installer: \(error)")
    }
}

private func testUpdateOperationGate() {
    var gate = UpdateOperationGate()
    let bg = gate.begin()
    check(gate.isCurrent(bg), "initial background token is current")
    let manual = gate.begin()
    check(manual > bg, "generation increases monotonically")
    check(!gate.isCurrent(bg), "background token invalidated by manual check")
    check(gate.isCurrent(manual), "manual token is current")
    let install = gate.begin()
    check(!gate.isCurrent(manual), "manual token invalidated by install")
    check(gate.isCurrent(install), "install token is current")
}

private func testPruneOldUpdateCache() {
    let fm = FileManager.default
    let dir = fm.temporaryDirectory.appendingPathComponent("saetgil-prune-test-\(UUID().uuidString)", isDirectory: true)
    try! fm.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? fm.removeItem(at: dir) }

    let now = Date()
    let oldDate = now.addingTimeInterval(-120)
    let newDate = now.addingTimeInterval(10)

    let oldStaging = dir.appendingPathComponent("staging-old", isDirectory: true)
    let oldZip = dir.appendingPathComponent("Saetgil-1.0.0.zip")
    let olderLog = dir.appendingPathComponent("install-1.0.0.log")
    let newestLog = dir.appendingPathComponent("install-1.0.1.log")
    let newStaging = dir.appendingPathComponent("staging-new", isDirectory: true)
    let newZip = dir.appendingPathComponent("Saetgil-1.1.0.zip")
    let unrelated = dir.appendingPathComponent("notes.txt")

    try! fm.createDirectory(at: oldStaging, withIntermediateDirectories: true)
    try! fm.createDirectory(at: newStaging, withIntermediateDirectories: true)
    try! Data("zip".utf8).write(to: oldZip)
    try! Data("older log".utf8).write(to: olderLog)
    try! Data("newest log".utf8).write(to: newestLog)
    try! Data("zip".utf8).write(to: newZip)
    try! Data("keep".utf8).write(to: unrelated)

    let olderDate = now.addingTimeInterval(-240)
    for url in [oldStaging, oldZip, newestLog, unrelated] {
        try! fm.setAttributes([.modificationDate: oldDate], ofItemAtPath: url.path)
    }
    try! fm.setAttributes([.modificationDate: olderDate], ofItemAtPath: olderLog.path)
    for url in [newStaging, newZip] {
        try! fm.setAttributes([.modificationDate: newDate], ofItemAtPath: url.path)
    }

    pruneOldUpdateCache(in: dir, olderThan: now)

    check(!fm.fileExists(atPath: oldStaging.path), "old staging folder removed")
    check(!fm.fileExists(atPath: oldZip.path), "old zip removed")
    check(!fm.fileExists(atPath: olderLog.path), "older install log removed")
    check(fm.fileExists(atPath: newestLog.path), "newest install log kept even when older than cutoff")
    check(fm.fileExists(atPath: newStaging.path), "new staging folder kept")
    check(fm.fileExists(atPath: newZip.path), "new zip kept")
    check(fm.fileExists(atPath: unrelated.path), "unrelated file kept")
}

func testStaleUpdateCacheEntries() {
    let now = Date()
    let t1 = now.addingTimeInterval(-300)
    let t2 = now.addingTimeInterval(-100)
    let t3 = now.addingTimeInterval(30)

    let entries: [(name: String, modified: Date)] = [
        ("install-1.0.0.log", t1),
        ("install-1.0.2.log", t2),
        ("staging-old", t1),
        ("staging-new", t3),
        ("Saetgil-1.0.0.zip", t2),
        ("Saetgil-1.0.3.zip", t3),
        ("other.log", t1),
    ]
    let stale = Set(staleUpdateCacheEntries(entries, olderThan: now))
    checkEqual(stale, Set(["install-1.0.0.log", "staging-old", "Saetgil-1.0.0.zip"]), "keeps newest install log and non-managed files")

    let singleOldLog = staleUpdateCacheEntries([("install-1.0.0.log", t1)], olderThan: now)
    checkEqual(singleOldLog, [], "single install log kept even when older than cutoff")
}

private func testConsumeInstallFailureMarker() {
    let fm = FileManager.default
    let dir = fm.temporaryDirectory.appendingPathComponent("saetgil-marker-test-\(UUID().uuidString)", isDirectory: true)
    defer { try? fm.removeItem(at: dir) }

    // Missing directory returns nil.
    check(consumeInstallFailureMarker(in: dir) == nil, "missing updates dir yields nil")

    try! fm.createDirectory(at: dir, withIntermediateDirectories: true)
    check(consumeInstallFailureMarker(in: dir) == nil, "empty updates dir yields nil")

    // Marker is read and deleted while install-*.log is preserved.
    let logURL = dir.appendingPathComponent("install-1.1.0.log")
    let markerURL = dir.appendingPathComponent("install-failed-1.1.0")
    try! Data("log contents\n".utf8).write(to: logURL)
    try! Data("saetgild did not answer\nextra line\n".utf8).write(to: markerURL)

    let reason = consumeInstallFailureMarker(in: dir)
    checkEqual(reason, "saetgild did not answer", "returns trimmed first line of marker")
    check(!fm.fileExists(atPath: markerURL.path), "marker deleted after consumption")
    check(fm.fileExists(atPath: logURL.path), "install log preserved")
    check(consumeInstallFailureMarker(in: dir) == nil, "second consume yields nil")

    // Multiple markers: picks newest by mtime and removes all of them.
    let olderMarker = dir.appendingPathComponent("install-failed-1.0.9")
    let newerMarker = dir.appendingPathComponent("install-failed-1.1.0")
    try! Data("older failure\n".utf8).write(to: olderMarker)
    try! Data("newer failure\n".utf8).write(to: newerMarker)
    let now = Date()
    try! fm.setAttributes([.modificationDate: now.addingTimeInterval(-60)], ofItemAtPath: olderMarker.path)
    try! fm.setAttributes([.modificationDate: now], ofItemAtPath: newerMarker.path)

    checkEqual(consumeInstallFailureMarker(in: dir), "newer failure", "picks newest marker")
    check(!fm.fileExists(atPath: olderMarker.path) && !fm.fileExists(atPath: newerMarker.path), "all markers deleted")

    // Empty marker still returns non-nil empty string and deletes the file.
    let emptyMarker = dir.appendingPathComponent("install-failed-1.1.1")
    try! Data().write(to: emptyMarker)
    checkEqual(consumeInstallFailureMarker(in: dir), "", "empty marker returns empty string")
    check(!fm.fileExists(atPath: emptyMarker.path), "empty marker deleted")
}
