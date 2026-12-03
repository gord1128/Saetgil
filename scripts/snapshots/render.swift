import AppKit
import SwiftUI

// Shared offscreen renderer for the UI snapshot tools. Each screen file is compiled
// as `main.swift` next to this file and calls `snapshotOutputDirectory()` plus
// `renderSnapshot(...)` for every variant it wants to write.

enum SnapshotFailure: Error, CustomStringConvertible {
    case missingOutputDirectory
    case cannotCreateDirectory(String)
    case bitmapUnavailable
    case pngUnavailable

    var description: String {
        switch self {
        case .missingOutputDirectory: return "usage: snapshot <out-dir>"
        case .cannotCreateDirectory(let path): return "cannot create output directory at \(path)"
        case .bitmapUnavailable: return "could not create a bitmap for the rendered view"
        case .pngUnavailable: return "could not encode the rendered view as PNG"
        }
    }
}

func snapshotOutputDirectory() throws -> URL {
    guard CommandLine.arguments.count >= 2 else { throw SnapshotFailure.missingOutputDirectory }
    let url = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
    try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}

/// Renders one view in an offscreen window and writes it as a 2x PNG.
/// The window never appears on screen: it sits far offscreen, is fully transparent,
/// and the bitmap is captured with `cacheDisplay(in:to:)`.
func renderSnapshot<V: View>(
    _ view: V,
    size: CGSize,
    appearance: NSAppearance.Name,
    to url: URL
) throws {
    try MainActor.assumeIsolated {
        try renderSnapshotOnMain(view, size: size, appearance: appearance, to: url)
    }
}

@MainActor
private func renderSnapshotOnMain<V: View>(
    _ view: V,
    size: CGSize,
    appearance: NSAppearance.Name,
    to url: URL
) throws {
    _ = NSApplication.shared
    // The harness has no bundle, so NSApp's icon is a generic folder; borrow the installed one.
    if let icon = NSImage(contentsOfFile: "/Applications/Saetgil.app/Contents/Resources/Saetgil.icns") {
        NSApp.applicationIconImage = icon
    }
    let isDark = appearance == .darkAqua
    let root = view
        .frame(width: size.width, height: size.height)
        .environment(\.controlActiveState, .key)
        .environment(\.colorScheme, isDark ? .dark : .light)

    let host = NSHostingView(rootView: root)
    host.frame = NSRect(origin: .zero, size: size)

    let window = NSWindow(
        contentRect: NSRect(x: -6000, y: -6000, width: size.width, height: size.height),
        styleMask: [.borderless],
        backing: .buffered,
        defer: false
    )
    window.appearance = NSAppearance(named: appearance)
    window.isOpaque = false
    window.backgroundColor = .clear
    window.alphaValue = 0
    window.contentView = host
    window.orderFront(nil)

    // Give SwiftUI a run-loop turn to build and lay out the hierarchy before capture.
    host.layoutSubtreeIfNeeded()
    window.displayIfNeeded()
    RunLoop.current.run(until: Date().addingTimeInterval(0.2))
    host.layoutSubtreeIfNeeded()
    window.displayIfNeeded()

    guard let bitmap = host.bitmapImageRepForCachingDisplay(in: host.bounds) else {
        throw SnapshotFailure.bitmapUnavailable
    }
    host.cacheDisplay(in: host.bounds, to: bitmap)
    guard let data = bitmap.representation(using: .png, properties: [:]) else {
        throw SnapshotFailure.pngUnavailable
    }
    try data.write(to: url)

    window.orderOut(nil)
    print("wrote \(url.path) (\(bitmap.pixelsWide)x\(bitmap.pixelsHigh))")
}