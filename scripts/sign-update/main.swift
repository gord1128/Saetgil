// Release-archive signing for the in-app updater. Built by scripts/sign-update.sh together with
// macos/SaetgilApp/UpdateLogic.swift, so signing and verification share one message format.
import CryptoKit
import Foundation

func fail(_ message: String, code: Int32 = 1) -> Never {
    FileHandle.standardError.write(Data("sign-update: \(message)\n".utf8))
    exit(code)
}

let usage = """
    usage:
      sign-update keygen
      sign-update sign <version> <zip>                 (private key: SAETGIL_UPDATE_SIGNING_KEY)
      sign-update verify <version> <zip> <sig-file> <Info.plist>   (keys: SaetgilUpdatePublicKeys)
    """

let args = Array(CommandLine.arguments.dropFirst())
switch args.first {
case "keygen" where args.count == 1:
    let key = Curve25519.Signing.PrivateKey()
    print("private \(key.rawRepresentation.base64EncodedString())")
    print("public \(key.publicKey.rawRepresentation.base64EncodedString())")

case "sign" where args.count == 3:
    guard let version = AppVersion(args[1]) else { fail("invalid version \(args[1])") }
    let secret = ProcessInfo.processInfo.environment["SAETGIL_UPDATE_SIGNING_KEY"] ?? ""
    guard let raw = Data(base64Encoded: secret.trimmingCharacters(in: .whitespacesAndNewlines)),
          let key = try? Curve25519.Signing.PrivateKey(rawRepresentation: raw) else {
        fail("SAETGIL_UPDATE_SIGNING_KEY is missing or not a base64 Ed25519 private key")
    }
    guard let digest = sha256Hex(fileAt: URL(fileURLWithPath: args[2])) else { fail("cannot read \(args[2])") }
    guard let signature = try? key.signature(for: updateSignatureMessage(version: version, zipSHA256Hex: digest)) else {
        fail("signing failed")
    }
    print(signature.base64EncodedString())

case "verify" where args.count == 5:
    guard let version = AppVersion(args[1]) else { fail("invalid version \(args[1])") }
    guard let signatureText = try? String(contentsOfFile: args[3], encoding: .utf8) else { fail("cannot read \(args[3])") }
    guard let plistData = FileManager.default.contents(atPath: args[4]),
          let info = try? PropertyListSerialization.propertyList(from: plistData, format: nil) as? [String: Any] else {
        fail("cannot read \(args[4])")
    }
    guard updateSignatureIsValid(
        zipAt: URL(fileURLWithPath: args[2]),
        version: version,
        signatureText: signatureText,
        publicKeysBase64: updatePublicKeys(fromInfoDictionary: info)
    ) else {
        fail("signature does not verify")
    }
    print("signature OK")

default:
    fail(usage, code: 2)
}
