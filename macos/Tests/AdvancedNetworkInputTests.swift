import Foundation

private func normalizedSuffixes(_ draft: String) -> [String]? {
    switch DomainSuffixes.normalize(draft) {
    case .success(let suffixes): return suffixes
    case .failure: return nil
    }
}

private func normalizeError(_ draft: String) -> DomainSuffixError? {
    switch DomainSuffixes.normalize(draft) {
    case .success: return nil
    case .failure(let error): return error
    }
}

func testDomainSuffixes() {
    checkEqual(normalizedSuffixes("*.Corp.Internal"), ["corp.internal"], "wildcard prefix is stripped and lowercased")
    checkEqual(normalizedSuffixes("https://a.example.com/path"), ["a.example.com"], "scheme and path are stripped")
    checkEqual(normalizedSuffixes("a.com，b.com\nc.com"), ["a.com", "b.com", "c.com"], "full-width comma and newline split")
    checkEqual(normalizedSuffixes("a.com, a.com, A.COM"), ["a.com"], "duplicates are deduped in order")
    checkEqual(normalizedSuffixes(".x.com."), ["x.com"], "leading dot and trailing dot are stripped")
    checkEqual(normalizedSuffixes(""), [], "empty input yields no suffixes")
    checkEqual(normalizedSuffixes(" , ，\n "), [], "blank entries are skipped")

    checkEqual(normalizeError("bad domain")?.raw, "bad domain", "whitespace inside entry is rejected")
    checkEqual(normalizeError("  bad domain  ")?.raw, "bad domain", "reported entry is trimmed")
    checkEqual(normalizeError("a..b")?.raw, "a..b", "double dot is rejected")
    checkEqual(normalizeError("host:8080")?.raw, "host:8080", "port is rejected")
    checkEqual(normalizeError("*bad")?.raw, "*bad", "bare asterisk is rejected")
}

func testIPAddressValidation() {
    for address in ["1.2.3.4", "::1", "2001:db8::1"] {
        check(isValidIPAddress(address), "valid address accepted: \(address)")
    }
    for address in ["1.2.3", "999.1.1.1", "example.com", ""] {
        check(!isValidIPAddress(address), "invalid address rejected: \(address)")
    }
}
