import AppKit
import SwiftUI

enum GlassTier {
    case background
    case primary
    case elevated
    case inset
}

enum FreeDNSTheme {
    static func adaptive(light: NSColor, dark: NSColor) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            let match = appearance.bestMatch(from: [.darkAqua, .aqua])
            return match == .darkAqua ? dark : light
        })
    }

    static let textPrimary = adaptive(
        light: NSColor(srgbRed: 0.086, green: 0.110, blue: 0.165, alpha: 1.0), // #161C2A
        dark: NSColor(srgbRed: 1.000, green: 1.000, blue: 1.000, alpha: 0.96)
    )
    static let textSecondary = adaptive(
        light: NSColor(srgbRed: 0.255, green: 0.310, blue: 0.400, alpha: 0.88),
        dark: NSColor(srgbRed: 0.900, green: 0.930, blue: 0.980, alpha: 0.70)
    )
    static let accent = adaptive(
        light: NSColor(srgbRed: 0.000, green: 0.392, blue: 1.000, alpha: 1.0), // #0064FF
        dark: NSColor(srgbRed: 0.220, green: 0.545, blue: 1.000, alpha: 1.0)
    )
    static let oceanBlue = Color(red: 0.04, green: 0.44, blue: 0.98)
    static let tealGlow = Color(red: 0.00, green: 0.75, blue: 0.65)
    static let champagneGlow = Color(red: 0.94, green: 0.64, blue: 0.45)

    static let statusGreen = Color(red: 0.000, green: 0.780, blue: 0.560)
    static let statusAmber = Color(red: 0.980, green: 0.660, blue: 0.140)
    static let statusRed = Color(red: 0.950, green: 0.320, blue: 0.350)

    static let divider = Color.white.opacity(0.16)
    static let hoverFill = Color.white.opacity(0.10)

    static func suitRegular(_ size: CGFloat) -> Font {
        Font.custom("SUIT-Regular", size: size)
    }

    static func suitMedium(_ size: CGFloat) -> Font {
        Font.custom("SUIT-Medium", size: size)
    }

    static func suitSemiBold(_ size: CGFloat) -> Font {
        Font.custom("SUIT-SemiBold", size: size)
    }

    static func menuBarTemplateIcon(filled: Bool, badgeDot: Bool) -> NSImage {
        let size = NSSize(width: 18, height: 18)
        let image = NSImage(size: size, flipped: false) { _ in
            NSColor.black.setStroke()
            NSColor.black.setFill()

            let shield = NSBezierPath()
            shield.move(to: NSPoint(x: 9.0, y: 15.8))
            shield.line(to: NSPoint(x: 3.4, y: 13.4))
            shield.line(to: NSPoint(x: 3.4, y: 8.4))
            shield.curve(
                to: NSPoint(x: 9.0, y: 2.2),
                controlPoint1: NSPoint(x: 3.4, y: 5.1),
                controlPoint2: NSPoint(x: 6.1, y: 3.0)
            )
            shield.curve(
                to: NSPoint(x: 14.6, y: 8.4),
                controlPoint1: NSPoint(x: 11.9, y: 3.0),
                controlPoint2: NSPoint(x: 14.6, y: 5.1)
            )
            shield.line(to: NSPoint(x: 14.6, y: 13.4))
            shield.close()
            shield.lineWidth = 1.45
            shield.lineJoinStyle = .round

            if filled {
                shield.fill()
                NSGraphicsContext.current?.compositingOperation = .destinationOut
                let check = NSBezierPath()
                check.move(to: NSPoint(x: 6.4, y: 9.1))
                check.line(to: NSPoint(x: 8.3, y: 7.2))
                check.line(to: NSPoint(x: 11.8, y: 10.9))
                check.lineWidth = 1.65
                check.lineCapStyle = .round
                check.lineJoinStyle = .round
                check.stroke()
                NSGraphicsContext.current?.compositingOperation = .sourceOver
            } else {
                shield.stroke()
            }

            if badgeDot {
                let dotRect = NSRect(x: 12.6, y: 12.4, width: 4.0, height: 4.0)
                let dot = NSBezierPath(ovalIn: dotRect)
                dot.fill()
            }
            return true
        }
        image.isTemplate = true
        return image
    }
}

struct VisualEffectBackground: NSViewRepresentable {
    var material: NSVisualEffectView.Material = .hudWindow

    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.blendingMode = .behindWindow
        view.state = .active
        view.material = material
        return view
    }

    func updateNSView(_ nsView: NSVisualEffectView, context: Context) {
        nsView.material = material
    }
}

// MARK: - Layer 0: Luminous Atmospheric Gradient + Floating Color Orbs

struct LuminousGlassBackground: View {
    let isOn: Bool
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 30.0)) { timeline in
            let t = timeline.date.timeIntervalSinceReferenceDate
            let dx1 = cos(t * 0.42) * 18.0
            let dy1 = sin(t * 0.35) * 14.0
            let dx2 = sin(t * 0.38) * 20.0
            let dy2 = cos(t * 0.31) * 16.0

            ZStack {
                VisualEffectBackground(material: .hudWindow)

                LinearGradient(
                    colors: colorScheme == .dark
                        ? [
                            Color(red: 0.03, green: 0.06, blue: 0.14).opacity(0.86),
                            Color(red: 0.05, green: 0.13, blue: 0.28).opacity(0.82),
                            Color(red: 0.03, green: 0.07, blue: 0.13).opacity(0.88),
                        ]
                        : [
                            Color(red: 0.85, green: 0.92, blue: 0.99).opacity(0.86),
                            Color(red: 0.77, green: 0.87, blue: 0.98).opacity(0.82),
                            Color(red: 0.95, green: 0.91, blue: 0.87).opacity(0.86),
                        ],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                )

                // Orb 1: Ocean Blue
                Circle()
                    .fill(
                        RadialGradient(
                            colors: [
                                FreeDNSTheme.oceanBlue.opacity(isOn ? 0.62 : 0.28),
                                FreeDNSTheme.oceanBlue.opacity(0.0),
                            ],
                            center: .center,
                            startRadius: 10,
                            endRadius: 135
                        )
                    )
                    .frame(width: 260, height: 260)
                    .offset(x: -75 + dx1, y: -120 + dy1)
                    .blur(radius: 42)

                // Orb 2: Luminous Teal
                Circle()
                    .fill(
                        RadialGradient(
                            colors: [
                                FreeDNSTheme.tealGlow.opacity(isOn ? 0.45 : 0.20),
                                FreeDNSTheme.tealGlow.opacity(0.0),
                            ],
                            center: .center,
                            startRadius: 8,
                            endRadius: 120
                        )
                    )
                    .frame(width: 230, height: 230)
                    .offset(x: 92 + dx2, y: -20 + dy2)
                    .blur(radius: 48)

                // Orb 3: Warm Champagne Horizon (echoing Ref4 lower luminescence)
                Circle()
                    .fill(
                        RadialGradient(
                            colors: [
                                FreeDNSTheme.champagneGlow.opacity(isOn ? 0.52 : 0.22),
                                FreeDNSTheme.champagneGlow.opacity(0.0),
                            ],
                            center: .center,
                            startRadius: 8,
                            endRadius: 115
                        )
                    )
                    .frame(width: 220, height: 220)
                    .offset(x: -18 - dx1 * 0.7, y: 115 - dy2 * 0.6)
                    .blur(radius: 46)
            }
            .ignoresSafeArea()
        }
    }
}

// MARK: - 3-Tier Frosted Glass Panel Modifier & Containers

struct GlassPanel<Content: View>: View {
    var tier: GlassTier = .primary
    var cornerRadius: CGFloat = 16
    @Environment(\.colorScheme) private var colorScheme
    @State private var isHovered = false
    @ViewBuilder let content: () -> Content

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        VStack(alignment: .leading, spacing: 0) {
            content()
        }
        .background(
            ZStack {
                shape.fill(materialForTier)
                shape.fill(fillOverlayForTier)
            }
        )
        .clipShape(shape)
        .overlay(
            // Subtle top-edge highlight + crisp 1px luminous border catching light
            shape.strokeBorder(
                LinearGradient(
                    colors: [
                        Color.white.opacity(topBorderAlpha),
                        Color.white.opacity(midBorderAlpha),
                        Color.white.opacity(bottomBorderAlpha),
                    ],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                ),
                lineWidth: 1.0
            )
        )
        .shadow(
            color: shadowColorForTier,
            radius: tier == .elevated ? 16 : 12,
            x: 0,
            y: tier == .elevated ? 8 : 5
        )
        .onHover { hovering in
            if tier == .elevated {
                withAnimation(.easeOut(duration: 0.16)) {
                    isHovered = hovering
                }
            }
        }
    }

    private var materialForTier: Material {
        switch tier {
        case .background, .primary, .inset: return .ultraThinMaterial
        case .elevated: return .thinMaterial
        }
    }

    private var fillOverlayForTier: Color {
        let boost = isHovered ? 0.06 : 0.0
        if colorScheme == .dark {
            switch tier {
            case .background: return Color.white.opacity(0.06 + boost)
            case .primary: return Color.white.opacity(0.09 + boost)
            case .elevated: return Color.white.opacity(0.14 + boost)
            case .inset: return Color.black.opacity(0.28)
            }
        } else {
            switch tier {
            case .background: return Color.white.opacity(0.16 + boost)
            case .primary: return Color.white.opacity(0.24 + boost)
            case .elevated: return Color.white.opacity(0.32 + boost)
            case .inset: return Color.black.opacity(0.05)
            }
        }
    }

    private var topBorderAlpha: Double {
        let boost = isHovered ? 0.12 : 0.0
        switch tier {
        case .background: return 0.22 + boost
        case .primary: return (colorScheme == .dark ? 0.30 : 0.62) + boost
        case .elevated: return (colorScheme == .dark ? 0.44 : 0.78) + boost
        case .inset: return 0.10
        }
    }

    private var midBorderAlpha: Double {
        colorScheme == .dark ? 0.10 : 0.22
    }

    private var bottomBorderAlpha: Double {
        switch tier {
        case .inset: return 0.24
        default: return colorScheme == .dark ? 0.18 : 0.40
        }
    }

    private var shadowColorForTier: Color {
        colorScheme == .dark
            ? Color(red: 0.01, green: 0.04, blue: 0.12).opacity(0.42)
            : Color(red: 0.08, green: 0.20, blue: 0.42).opacity(0.14)
    }
}

struct GlassInsetField: View {
    let placeholder: String
    @Binding var text: String
    var secure: Bool = false
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 8.5, style: .continuous)
        Group {
            if secure {
                SecureField(placeholder, text: $text)
            } else {
                TextField(placeholder, text: $text)
            }
        }
        .textFieldStyle(.plain)
        .font(FreeDNSTheme.suitRegular(12))
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(
            shape.fill(
                colorScheme == .dark
                    ? Color.black.opacity(0.28)
                    : Color.white.opacity(0.45)
            )
        )
        .overlay(
            shape.strokeBorder(
                LinearGradient(
                    colors: [
                        Color.black.opacity(colorScheme == .dark ? 0.35 : 0.10),
                        Color.white.opacity(colorScheme == .dark ? 0.18 : 0.65),
                    ],
                    startPoint: .top,
                    endPoint: .bottom
                ),
                lineWidth: 0.8
            )
        )
    }
}

struct HairlineDivider: View {
    var inset: CGFloat = 0

    var body: some View {
        Rectangle()
            .fill(Color.primary.opacity(0.10))
            .frame(height: 0.5)
            .padding(.leading, inset)
    }
}

struct StatusDot: View {
    let color: Color
    var size: CGFloat = 7
    var activeHalo: Bool = false

    var body: some View {
        ZStack {
            if activeHalo {
                Circle()
                    .fill(color.opacity(0.26))
                    .frame(width: size + 7, height: size + 7)
            }
            Circle()
                .fill(color)
                .frame(width: size, height: size)
        }
    }
}

struct PrimaryPillButtonStyle: ButtonStyle {
    var compact: Bool = false

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: compact ? 8 : 9, style: .continuous)
        configuration.label
            .font(FreeDNSTheme.suitMedium(compact ? 12 : 12.5))
            .foregroundColor(.white)
            .padding(.horizontal, compact ? 12 : 15)
            .padding(.vertical, compact ? 6 : 7.5)
            .background(
                ZStack {
                    shape.fill(FreeDNSTheme.accent.opacity(0.88))
                    shape.fill(
                        LinearGradient(
                            colors: [Color.white.opacity(0.22), Color.clear],
                            startPoint: .top,
                            endPoint: .bottom
                        )
                    )
                }
            )
            .overlay(shape.strokeBorder(Color.white.opacity(0.32), lineWidth: 0.8))
            .shadow(color: FreeDNSTheme.accent.opacity(0.35), radius: 8, x: 0, y: 4)
            .opacity(configuration.isPressed ? 0.85 : 1.0)
            .scaleEffect(configuration.isPressed ? 0.98 : 1.0)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

struct SecondaryPillButtonStyle: ButtonStyle {
    var compact: Bool = false

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: compact ? 8 : 9, style: .continuous)
        configuration.label
            .font(FreeDNSTheme.suitMedium(compact ? 12 : 12.5))
            .foregroundColor(FreeDNSTheme.textPrimary)
            .padding(.horizontal, compact ? 11 : 13)
            .padding(.vertical, compact ? 5.5 : 7)
            .background(
                ZStack {
                    shape.fill(.thinMaterial)
                    shape.fill(Color.white.opacity(0.14))
                }
            )
            .overlay(shape.strokeBorder(Color.white.opacity(0.28), lineWidth: 0.8))
            .opacity(configuration.isPressed ? 0.78 : 1.0)
            .scaleEffect(configuration.isPressed ? 0.98 : 1.0)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

struct HoverMenuRow: View {
    let title: String
    var icon: String? = nil
    var shortcut: String? = nil
    let action: () -> Void

    @State private var isHovered = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                if let icon {
                    Image(systemName: icon)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundColor(FreeDNSTheme.textSecondary)
                        .frame(width: 15)
                }
                Text(title)
                    .font(FreeDNSTheme.suitMedium(12.5))
                    .foregroundColor(FreeDNSTheme.textPrimary)
                Spacer()
                if let shortcut {
                    Text(shortcut)
                        .font(.system(size: 11, weight: .regular))
                        .foregroundColor(FreeDNSTheme.textSecondary.opacity(0.75))
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6.5)
            .background(
                RoundedRectangle(cornerRadius: 6.5, style: .continuous)
                    .fill(isHovered ? FreeDNSTheme.hoverFill : Color.clear)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering in
            isHovered = hovering
        }
    }
}
