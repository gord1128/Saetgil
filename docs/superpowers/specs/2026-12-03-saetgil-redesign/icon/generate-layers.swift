import Foundation
import CoreGraphics

// Variants of the 샛길 layers. Each writes road.svg / saetgil.svg / dot.svg into <out>/<name>.icon/Assets.
struct Variant {
    var name: String
    var roadWidth: CGFloat
    var pathWidth: CGFloat
    var dot: CGPoint
    var dotR: CGFloat
    var road: (CGMutablePath) -> Void
    var side: (CGMutablePath) -> Void
}

func svgPath(_ p: CGPath) -> String {
    var d = ""
    func f(_ v: CGFloat) -> String { String(format: "%.2f", v) }
    p.applyWithBlock { e in
        let pts = e.pointee.points
        switch e.pointee.type {
        case .moveToPoint: d += "M\(f(pts[0].x)) \(f(pts[0].y))"
        case .addLineToPoint: d += "L\(f(pts[0].x)) \(f(pts[0].y))"
        case .addQuadCurveToPoint: d += "Q\(f(pts[0].x)) \(f(pts[0].y)) \(f(pts[1].x)) \(f(pts[1].y))"
        case .addCurveToPoint: d += "C\(f(pts[0].x)) \(f(pts[0].y)) \(f(pts[1].x)) \(f(pts[1].y)) \(f(pts[2].x)) \(f(pts[2].y))"
        case .closeSubpath: d += "Z"
        @unknown default: break
        }
    }
    return d
}
func svg(_ p: CGPath) -> String {
    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1024\" height=\"1024\" viewBox=\"0 0 1024 1024\">\n  <path d=\"\(svgPath(p))\" fill=\"#FFFFFF\"/>\n</svg>\n"
}
func stroked(_ build: (CGMutablePath) -> Void, _ w: CGFloat) -> CGPath {
    let p = CGMutablePath(); build(p)
    // Clip to the 1024 canvas: artwork outside it would draw past the system's icon mask.
    return p.copy(strokingWithWidth: w, lineCap: .round, lineJoin: .round, miterLimit: 10)
        .intersection(CGPath(rect: CGRect(x: 0, y: 0, width: 1024, height: 1024), transform: nil))
}
func P(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: x, y: y) }

let variants: [Variant] = [
    // A: Y fork — the trunk splits; the road carries on up-left (faint), 샛길 goes up-right to the dot.
    Variant(name: "A", roadWidth: 150, pathWidth: 110, dot: P(724, 300), dotR: 80,
            road: { p in p.move(to: P(470, 1110)); p.addLine(to: P(470, 640)); p.addCurve(to: P(250, -90), control1: P(470, 420), control2: P(250, 260)) },
            side: { p in p.move(to: P(470, 1110)); p.addLine(to: P(470, 640)); p.addCurve(to: P(724, 300), control1: P(470, 470), control2: P(600, 360)) }),
    // B: lane change — 샛길 peels off the road and runs alongside it, parallel, up to the dot.
    Variant(name: "B", roadWidth: 190, pathWidth: 104, dot: P(668, 250), dotR: 80,
            road: { p in p.move(to: P(400, 1110)); p.addLine(to: P(400, -90)) },
            side: { p in p.move(to: P(400, 1110)); p.addLine(to: P(400, 700)); p.addCurve(to: P(668, 470), control1: P(400, 590), control2: P(668, 590)); p.addLine(to: P(668, 250)) }),
    // C: diagonal road — the main road crosses the icon diagonally; 샛길 leaves it and turns upward.
    Variant(name: "C", roadWidth: 170, pathWidth: 104, dot: P(700, 262), dotR: 80,
            road: { p in p.move(to: P(130, 1110)); p.addLine(to: P(1110, 130)) },
            side: { p in p.move(to: P(130, 1110)); p.addLine(to: P(420, 820)); p.addCurve(to: P(700, 262), control1: P(560, 680), control2: P(700, 520)) }),
    // D: wide road, 샛길 drawn inside it then stepping out — road is the dominant shape.
    Variant(name: "D", roadWidth: 300, pathWidth: 96, dot: P(760, 300), dotR: 76,
            road: { p in p.move(to: P(380, 1110)); p.addLine(to: P(380, -90)) },
            side: { p in p.move(to: P(380, 1110)); p.addLine(to: P(380, 640)); p.addCurve(to: P(760, 300), control1: P(380, 430), control2: P(620, 300)) }),
    // E: shallow angle — 샛길 leaves at ~25° and runs nearly straight to the dot, road stays strong.
    Variant(name: "E", roadWidth: 160, pathWidth: 104, dot: P(760, 250), dotR: 78,
            road: { p in p.move(to: P(360, 1110)); p.addLine(to: P(360, -90)) },
            side: { p in p.move(to: P(360, 1110)); p.addLine(to: P(360, 760)); p.addCurve(to: P(760, 250), control1: P(360, 640), control2: P(560, 460)) }),
]

let out = URL(fileURLWithPath: CommandLine.arguments[1])
for v in variants {
    let assets = out.appendingPathComponent("\(v.name).icon/Assets")
    try FileManager.default.createDirectory(at: assets, withIntermediateDirectories: true)
    try svg(stroked(v.road, v.roadWidth)).write(to: assets.appendingPathComponent("road.svg"), atomically: true, encoding: .utf8)
    try svg(stroked(v.side, v.pathWidth)).write(to: assets.appendingPathComponent("saetgil.svg"), atomically: true, encoding: .utf8)
    let r = v.dotR
    try svg(CGPath(ellipseIn: CGRect(x: v.dot.x - r, y: v.dot.y - r, width: r * 2, height: r * 2), transform: nil))
        .write(to: assets.appendingPathComponent("dot.svg"), atomically: true, encoding: .utf8)
}
print("ok")
