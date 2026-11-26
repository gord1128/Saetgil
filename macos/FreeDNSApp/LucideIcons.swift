import SwiftUI

// Official Lucide icon geometry, embedded locally (no runtime network access).
// Source: https://github.com/lucide-icons/lucide
// Icons: settings-2, link-2, link-2-off (viewBox 0 0 24 24).
//
// Licensing: Lucide is ISC; link-2 is derived from Feather (MIT).
// The full upstream LICENSE is packaged with the app as
// Resources/Lucide-LICENSE.txt (see macos/Resources/Lucide-LICENSE.txt).

enum LucideIconKind {
    case settings2
    case link2
    case link2Off
}

struct LucideIcon: View {
    let kind: LucideIconKind
    var size: CGFloat
    var strokeWidth: CGFloat = 2.0

    var body: some View {
        LucideIconShape(kind: kind)
            .stroke(
                style: StrokeStyle(
                    lineWidth: strokeWidth * size / 24.0,
                    lineCap: .round,
                    lineJoin: .round
                )
            )
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

private struct LucideIconShape: Shape {
    let kind: LucideIconKind

    func path(in rect: CGRect) -> Path {
        var p = Path()

        switch kind {
        case .settings2:
            // <path d="M14 17H5" />
            addLine(&p, 14, 17, 5, 17)
            // <path d="M19 7h-9" />
            addLine(&p, 19, 7, 10, 7)
            // <circle cx="17" cy="17" r="3" />
            p.addEllipse(in: CGRect(x: 14, y: 14, width: 6, height: 6))
            // <circle cx="7" cy="7" r="3" />
            p.addEllipse(in: CGRect(x: 4, y: 4, width: 6, height: 6))

        case .link2:
            // <path d="M9 17H7A5 5 0 0 1 7 7h2" />
            p.move(to: CGPoint(x: 9, y: 17))
            p.addLine(to: CGPoint(x: 7, y: 17))
            addArc(&p, center: CGPoint(x: 7, y: 12), radius: 5, from: 90, to: 270)
            p.addLine(to: CGPoint(x: 9, y: 7))
            // <path d="M15 7h2a5 5 0 1 1 0 10h-2" />
            p.move(to: CGPoint(x: 15, y: 7))
            p.addLine(to: CGPoint(x: 17, y: 7))
            addArc(&p, center: CGPoint(x: 17, y: 12), radius: 5, from: -90, to: 90)
            p.addLine(to: CGPoint(x: 15, y: 17))
            // <line x1="8" x2="16" y1="12" y2="12" />
            addLine(&p, 8, 12, 16, 12)

        case .link2Off:
            // <path d="M9 17H7A5 5 0 0 1 7 7" />
            p.move(to: CGPoint(x: 9, y: 17))
            p.addLine(to: CGPoint(x: 7, y: 17))
            addArc(&p, center: CGPoint(x: 7, y: 12), radius: 5, from: 90, to: 270)
            // <path d="M15 7h2a5 5 0 0 1 4 8" />
            p.move(to: CGPoint(x: 15, y: 7))
            p.addLine(to: CGPoint(x: 17, y: 7))
            addArc(&p, center: CGPoint(x: 17, y: 12), radius: 5, from: -90, to: 36.869898)
            // <line x1="8" x2="12" y1="12" y2="12" />
            addLine(&p, 8, 12, 12, 12)
            // <line x1="2" x2="22" y1="2" y2="22" />
            addLine(&p, 2, 2, 22, 22)
        }

        let scale = min(rect.width, rect.height) / 24.0
        var transform = CGAffineTransform(scaleX: scale, y: scale)
        transform = transform.concatenating(
            CGAffineTransform(
                translationX: rect.minX + (rect.width - 24.0 * scale) / 2.0,
                y: rect.minY + (rect.height - 24.0 * scale) / 2.0
            )
        )
        return p.applying(transform)
    }

    private func addLine(_ p: inout Path, _ x1: CGFloat, _ y1: CGFloat, _ x2: CGFloat, _ y2: CGFloat) {
        p.move(to: CGPoint(x: x1, y: y1))
        p.addLine(to: CGPoint(x: x2, y: y2))
    }

    /// SVG circular arc, sampled densely so the rendered edge matches the official path.
    private func addArc(
        _ p: inout Path,
        center: CGPoint,
        radius: CGFloat,
        from startDegrees: CGFloat,
        to endDegrees: CGFloat
    ) {
        let steps = 96
        for i in 0...steps {
            let t = CGFloat(i) / CGFloat(steps)
            let angle = (startDegrees + (endDegrees - startDegrees) * t) * .pi / 180.0
            p.addLine(
                to: CGPoint(
                    x: center.x + radius * cos(angle),
                    y: center.y + radius * sin(angle)
                )
            )
        }
    }
}