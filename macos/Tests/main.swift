import Foundation

var failures = 0
var checks = 0

func check(_ condition: @autoclosure () -> Bool, _ message: @autoclosure () -> String) {
    checks += 1
    guard condition() else {
        failures += 1
        FileHandle.standardError.write(Data("FAIL: \(message())\n".utf8))
        return
    }
}

func checkEqual<T: Equatable>(_ actual: @autoclosure () -> T, _ expected: T, _ label: String) {
    let value = actual()
    check(value == expected, "\(label): expected \(expected), got \(value)")
}

testDomainSuffixes()
testIPAddressValidation()
testSupportedBrowserChooser()
testNativeMessagingManifestPath()
testAppPaths()
testStatusLines()
testMenuBarGlyph()
testServerChoice()
vpnGateChoiceTurnsOffOtherServers()
normalizedKeepsWireGuardOverVpnGate()
menuTitleShowsUniversityOrHomeLine()
testWireGuardServerLabel()
testServerCardText()
testVpnGateModelDecoding()
testAppRoute()
testRecoveryCounts()
testExtensionStatus()
testUpdateLogic()
testStaleUpdateCacheEntries()
testAppAppearance()
testVpnGateServerPicker()

if failures > 0 {
    print("\(failures) of \(checks) checks failed")
    exit(1)
}
print("\(checks) checks passed")
