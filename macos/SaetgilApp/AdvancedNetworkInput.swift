import Darwin
import Foundation

/// Rejected entry from `DomainSuffixes.normalize`; `raw` is the entry trimmed of surrounding whitespace.
struct DomainSuffixError: Error, Equatable {
    let raw: String
}

enum DomainSuffixes {
    /// Accepts what people paste: `*.corp.internal`, `.corp.internal`, a URL, or a full-width comma all
    /// mean the domain itself; the matcher only compares plain suffixes.
    static func normalize(_ draft: String) -> Result<[String], DomainSuffixError> {
        var suffixes: [String] = []
        for raw in draft.split(whereSeparator: { $0 == "," || $0 == "，" || $0.isNewline }) {
            var s = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if let schemeEnd = s.range(of: "://") { s = String(s[schemeEnd.upperBound...]) }
            if let slash = s.firstIndex(of: "/") { s = String(s[..<slash]) }
            while s.hasPrefix("*.") || s.hasPrefix(".") { s.removeFirst(s.hasPrefix("*.") ? 2 : 1) }
            while s.hasSuffix(".") { s.removeLast() }
            if s.isEmpty { continue }
            if s.contains(where: { $0 == "*" || $0.isWhitespace || $0 == ":" }) || s.contains("..") {
                return .failure(DomainSuffixError(raw: raw.trimmingCharacters(in: .whitespaces)))
            }
            if !suffixes.contains(s) { suffixes.append(s) }
        }
        return .success(suffixes)
    }
}

/// True only for a literal IPv4 or IPv6 address; names, ports and partial octets are rejected.
func isValidIPAddress(_ s: String) -> Bool {
    var addr4 = in_addr()
    var addr6 = in6_addr()
    return s.withCString {
        inet_pton(AF_INET, $0, &addr4) == 1 || inet_pton(AF_INET6, $0, &addr6) == 1
    }
}
