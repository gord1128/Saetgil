import AppKit

// 샛길 menu bar glyph, drawn as a template image (black + alpha) on an 18×18 pt canvas, y-down.
// Same geometry as app icon A: a trunk that forks; the faint left branch is the main road,
// the solid right branch is 샛길 ending in a dot.
enum State: String, CaseIterable { case on = "연결됨", connecting = "연결 중…", off = "연결 해제됨" }

func glyph(_ state: State) -> NSImage {
    let img = NSImage(size: NSSize(width: 18, height: 18), flipped: true) { _ in
        let c = NSGraphicsContext.current!.cgContext
        c.setLineCap(.round); c.setLineJoin(.round)
        let fork = CGPoint(x: 8, y: 10.6)
        let dot = CGPoint(x: 13.6, y: 4.4)
        let faint: CGFloat = 0.38
        let road = { c.move(to: fork); c.addCurve(to: CGPoint(x: 3.6, y: 1.6), control1: CGPoint(x: 8, y: 7), control2: CGPoint(x: 3.6, y: 5.4)) }
        let side = { c.move(to: fork); c.addCurve(to: dot, control1: CGPoint(x: 8, y: 7.6), control2: CGPoint(x: 11, y: 5.4)) }
        c.setStrokeColor(NSColor.black.cgColor)
        // Faint strokes go through one transparency layer so overlaps at the fork don't darken.
        c.setAlpha(faint); c.beginTransparencyLayer(auxiliaryInfo: nil)
        c.setLineWidth(1.9); road(); c.strokePath()
        if state == .off { c.setLineWidth(2.2); side(); c.strokePath() }
        c.endTransparencyLayer(); c.setAlpha(1)
        // trunk (always solid: FreeDNS is running) + 샛길 when connected
        c.setLineWidth(2.2)
        c.move(to: CGPoint(x: 8, y: 16.6)); c.addLine(to: fork); c.strokePath()
        if state != .off { side(); c.strokePath() }
        // dot: filled when connected, ring while connecting, faint ring when off
        let r: CGFloat = 2.5
        let rect = CGRect(x: dot.x - r, y: dot.y - r, width: r * 2, height: r * 2)
        switch state {
        case .on:
            c.setFillColor(NSColor.black.cgColor); c.fillEllipse(in: rect)
        case .connecting:
            c.setBlendMode(.clear); c.fillEllipse(in: rect.insetBy(dx: -0.6, dy: -0.6)); c.setBlendMode(.normal)
            c.setStrokeColor(NSColor.black.cgColor); c.setLineWidth(1.4); c.strokeEllipse(in: rect.insetBy(dx: 0.7, dy: 0.7))
        case .off:
            c.setBlendMode(.clear); c.fillEllipse(in: rect.insetBy(dx: -0.6, dy: -0.6)); c.setBlendMode(.normal)
            c.setStrokeColor(NSColor.black.withAlphaComponent(faint).cgColor); c.setLineWidth(1.4); c.strokeEllipse(in: rect.insetBy(dx: 0.7, dy: 0.7))
        }
        return true
    }
    img.isTemplate = true
    return img
}

// Tint a template the way the menu bar does: label colour × template alpha.
func tinted(_ img: NSImage, _ color: NSColor) -> NSImage {
    NSImage(size: img.size, flipped: false) { r in
        img.draw(in: r)
        color.set(); r.fill(using: .sourceAtop)
        return true
    }
}

func strip(dark: Bool, state: State) -> NSImage {
    let fg: NSColor = dark ? .white : .black
    let bg = dark ? NSColor(white: 0.13, alpha: 1) : NSColor(white: 0.94, alpha: 1)
    let font = NSFont.menuBarFont(ofSize: 0)
    let items: [Any] = [NSImage(systemSymbolName: "wifi", accessibilityDescription: nil)!, tinted(glyph(state), fg),
                        NSImage(systemSymbolName: "battery.100percent", accessibilityDescription: nil)!,
                        NSImage(systemSymbolName: "switch.2", accessibilityDescription: nil)!, "12월 3일 (수) 오후 3:20"]
    let w: CGFloat = 300, h: CGFloat = 24
    return NSImage(size: NSSize(width: w, height: h), flipped: false) { r in
        bg.setFill(); r.fill()
        var x: CGFloat = 12
        for it in items {
            if let s = it as? String {
                let a: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: fg]
                let sz = (s as NSString).size(withAttributes: a)
                (s as NSString).draw(at: NSPoint(x: x, y: (h - sz.height) / 2), withAttributes: a); x += sz.width + 14
            } else if let im = it as? NSImage {
                let isGlyph = im.size == NSSize(width: 18, height: 18) && !im.isTemplate
                let cfg = NSImage.SymbolConfiguration(pointSize: 14, weight: .regular)
                let draw = isGlyph ? im : tinted(im.withSymbolConfiguration(cfg)!, fg)
                let sz = isGlyph ? NSSize(width: 18, height: 18) : draw.size
                draw.draw(in: NSRect(x: x, y: (h - sz.height) / 2, width: sz.width, height: sz.height)); x += sz.width + 14
            }
        }
        return true
    }
}

func png(_ img: NSImage, scale: CGFloat, _ path: String) {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(img.size.width * scale), pixelsHigh: Int(img.size.height * scale), bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    rep.size = img.size
    NSGraphicsContext.saveGraphicsState(); NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    img.draw(in: NSRect(origin: .zero, size: img.size)); NSGraphicsContext.restoreGraphicsState()
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: path))
}

let dir = "/tmp/fdmock/saetgil/mb"
try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
for (i, s) in State.allCases.enumerated() {
    for dark in [false, true] {
        png(strip(dark: dark, state: s), scale: 2, "\(dir)/strip-\(i)-\(dark ? "dark" : "light").png")
        png(strip(dark: dark, state: s), scale: 1, "\(dir)/strip1x-\(i)-\(dark ? "dark" : "light").png")
    }
    // big zoom of the template on a pixel grid
    png(tinted(glyph(s), .black), scale: 12, "\(dir)/zoom-\(i).png")
}
print("ok")
