import AppKit
import CoreGraphics

// Renders the Saetgil menu bar glyph PDFs and the extension icons.
//
// Usage: swift scripts/render-icons.swift
//
// Menu bar: one 18×18 pt vector PDF per state (on/connecting/off) with the geometry from
// docs/superpowers/specs/2026-12-03-saetgil-redesign/menubar/render-glyph.swift. Black + alpha
// only, so each PDF can be used as a template image.
//
// Extension icons: 16/32/48/128 px PNGs of the app icon's Default style, exported by Apple's
// Icon Composer tool (ictool).

enum GlyphState: String, CaseIterable {
    case on, connecting, off
}

enum Glyph {
    static let faint: CGFloat = 0.38
    static let fork = CGPoint(x: 8, y: 10.6)
    static let dot = CGPoint(x: 13.6, y: 4.4)

    static func dotRect(inset: CGFloat) -> CGRect {
        let r: CGFloat = 2.5
        return CGRect(x: dot.x - r, y: dot.y - r, width: r * 2, height: r * 2)
            .insetBy(dx: inset, dy: inset)
    }

    static func draw(_ state: GlyphState, in c: CGContext) {
        c.saveGState()
        // The reference draws in an 18×18 pt flipped (y-down) space; PDF pages are y-up.
        c.translateBy(x: 0, y: 18)
        c.scaleBy(x: 1, y: -1)
        c.setLineCap(.round)
        c.setLineJoin(.round)

        let road = {
            c.move(to: fork)
            c.addCurve(to: CGPoint(x: 3.6, y: 1.6),
                       control1: CGPoint(x: 8, y: 7),
                       control2: CGPoint(x: 3.6, y: 5.4))
        }
        // The side road runs into the dot. Connected keeps it whole; connecting/off knock its
        // terminal part out of the dot's clear disc. A PDF has no .clear blend mode, so the
        // knock-out is expressed as a clip (everything except the disc) instead of a fill.
        let side = { (knockOutDot: Bool) in
            c.saveGState()
            if knockOutDot {
                c.addRect(CGRect(x: -2, y: -2, width: 22, height: 22))
                c.addEllipse(in: dotRect(inset: -0.6))
                c.clip(using: .evenOdd)
            }
            c.move(to: fork)
            c.addCurve(to: dot,
                       control1: CGPoint(x: 8, y: 7.6),
                       control2: CGPoint(x: 11, y: 5.4))
            c.strokePath()
            c.restoreGState()
        }

        c.setStrokeColor(CGColor(gray: 0, alpha: 1))
        // Faint strokes go through one transparency layer so overlaps at the fork don't darken.
        c.setAlpha(faint)
        c.beginTransparencyLayer(auxiliaryInfo: nil)
        c.setLineWidth(1.9); road(); c.strokePath()
        if state == .off { c.setLineWidth(2.2); side(true) }
        c.endTransparencyLayer()
        c.setAlpha(1)

        // Trunk (always solid) + the side road when connected.
        c.setLineWidth(2.2)
        c.move(to: CGPoint(x: 8, y: 16.6))
        c.addLine(to: fork)
        c.strokePath()
        if state != .off { side(state != .on) }

        // Dot: filled when connected, ring while connecting, faint ring when off.
        let rect = dotRect(inset: 0)
        switch state {
        case .on:
            c.setFillColor(CGColor(gray: 0, alpha: 1))
            c.fillEllipse(in: rect)
        case .connecting:
            c.setStrokeColor(CGColor(gray: 0, alpha: 1))
            c.setLineWidth(1.4)
            c.strokeEllipse(in: rect.insetBy(dx: 0.7, dy: 0.7))
        case .off:
            c.setStrokeColor(CGColor(gray: 0, alpha: faint))
            c.setLineWidth(1.4)
            c.strokeEllipse(in: rect.insetBy(dx: 0.7, dy: 0.7))
        }
        c.restoreGState()
    }
}

let scriptURL = URL(fileURLWithPath: #filePath)
let repoRoot = scriptURL.deletingLastPathComponent().deletingLastPathComponent()
let fileManager = FileManager.default

func writePDF(_ state: GlyphState, to url: URL) throws {
    guard let consumer = CGDataConsumer(url: url as CFURL) else {
        throw NSError(domain: "render-icons", code: 1,
                      userInfo: [NSLocalizedDescriptionKey: "Cannot open \(url.path)"])
    }
    var mediaBox = CGRect(x: 0, y: 0, width: 18, height: 18)
    guard let context = CGContext(consumer: consumer, mediaBox: &mediaBox,
                                  [kCGPDFContextCreator: "render-icons.swift"] as CFDictionary) else {
        throw NSError(domain: "render-icons", code: 2,
                      userInfo: [NSLocalizedDescriptionKey: "Cannot create PDF context"])
    }
    context.beginPDFPage(nil)
    Glyph.draw(state, in: context)
    context.endPDFPage()
    context.closePDF()
}

let menuBarDir = repoRoot.appendingPathComponent("macos/Resources/MenuBar", isDirectory: true)
try fileManager.createDirectory(at: menuBarDir, withIntermediateDirectories: true)
for state in GlyphState.allCases {
    let url = menuBarDir.appendingPathComponent("\(state.rawValue).pdf")
    try writePDF(state, to: url)
    print("Wrote \(url.path)")
}

let ictool = "/Applications/Xcode.app/Contents/Applications/Icon Composer.app/Contents/Executables/ictool"
let iconDocument = repoRoot.appendingPathComponent("macos/Resources/Saetgil.icon").path
let iconsDir = repoRoot.appendingPathComponent("extension/icons", isDirectory: true)
try fileManager.createDirectory(at: iconsDir, withIntermediateDirectories: true)
for size in [16, 32, 48, 128] {
    let output = iconsDir.appendingPathComponent("icon-\(size).png").path
    let process = Process()
    process.executableURL = URL(fileURLWithPath: ictool)
    process.arguments = [
        iconDocument, "--export-image",
        "--output-file", output,
        "--platform", "macOS",
        "--rendition", "Default",
        "--width", "\(size)",
        "--height", "\(size)",
        "--scale", "1",
    ]
    try process.run()
    process.waitUntilExit()
    guard process.terminationStatus == 0 else {
        throw NSError(domain: "render-icons", code: 3,
                      userInfo: [NSLocalizedDescriptionKey: "ictool failed for \(size)px (status \(process.terminationStatus))"])
    }
    print("Wrote \(output)")
}