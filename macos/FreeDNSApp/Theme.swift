import AppKit
import SwiftUI

enum GlassTier {
    case background
    case primary
    case elevated
    case inset
}

/// Legacy presentation for the pre-redesign views; removed with them in Task 9.
extension ConnectionState {
    var label: String {
        switch self {
        case .connected: return "연결됨"
        case .connecting: return "연결 중..."
        case .off: return "연결 안 됨"
        case .extensionDisconnected: return "확장 대기"
        case .error: return "연결 오류"
        }
    }

    var dotColor: Color {
        switch self {
        case .connected: return FreeDNSTheme.statusGreen
        case .connecting, .extensionDisconnected: return FreeDNSTheme.statusAmber
        case .off: return FreeDNSTheme.textSecondary
        case .error: return FreeDNSTheme.statusRed
        }
    }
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
        light: NSColor(srgbRed: 0.235, green: 0.290, blue: 0.380, alpha: 0.90),
        dark: NSColor(srgbRed: 0.900, green: 0.930, blue: 0.980, alpha: 0.78)
    )
    static let accent = adaptive(
        light: NSColor(srgbRed: 0.000, green: 0.353, blue: 0.878, alpha: 1.0), // #005AE0
        dark: NSColor(srgbRed: 0.310, green: 0.610, blue: 1.000, alpha: 1.0)  // #4F9CFF
    )
    static let primaryButtonFill = adaptive(
        light: NSColor(srgbRed: 0.000, green: 0.353, blue: 0.878, alpha: 1.0), // #005AE0 (5.9:1 on white)
        dark: NSColor(srgbRed: 0.086, green: 0.408, blue: 0.910, alpha: 1.0)  // #1668E8 (5.0:1 on white)
    )
    static let oceanBlue = Color(red: 0.04, green: 0.44, blue: 0.98)
    static let tealGlow = Color(red: 0.00, green: 0.75, blue: 0.65)

    static let statusGreen = adaptive(
        light: NSColor(srgbRed: 0.000, green: 0.478, blue: 0.318, alpha: 1.0), // #007A51
        dark: NSColor(srgbRed: 0.141, green: 0.839, blue: 0.612, alpha: 1.0)   // #24D69C
    )
    static let statusAmber = adaptive(
        light: NSColor(srgbRed: 0.620, green: 0.329, blue: 0.000, alpha: 1.0), // #9E5400
        dark: NSColor(srgbRed: 1.000, green: 0.702, blue: 0.180, alpha: 1.0)   // #FFB32E
    )
    static let statusRed = adaptive(
        light: NSColor(srgbRed: 0.776, green: 0.157, blue: 0.157, alpha: 1.0), // #C62828
        dark: NSColor(srgbRed: 1.000, green: 0.420, blue: 0.439, alpha: 1.0)   // #FF6B70
    )

    static let hoverFill = adaptive(
        light: NSColor(white: 0.0, alpha: 0.06),
        dark: NSColor(white: 1.0, alpha: 0.10)
    )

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

// MARK: - Layer 0: Static Refracted-Tone Glass Backdrop

struct LuminousGlassBackground: View {
    let isOn: Bool
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack {
            VisualEffectBackground(material: .hudWindow)

            LinearGradient(
                colors: colorScheme == .dark
                    ? [
                        Color(red: 0.075, green: 0.102, blue: 0.153).opacity(0.92),
                        Color(red: 0.098, green: 0.141, blue: 0.220).opacity(0.88),
                        Color(red: 0.063, green: 0.086, blue: 0.133).opacity(0.94),
                    ]
                    : [
                        Color(red: 0.933, green: 0.957, blue: 0.988).opacity(0.92),
                        Color(red: 0.875, green: 0.918, blue: 0.976).opacity(0.88),
                        Color(red: 0.949, green: 0.961, blue: 0.984).opacity(0.92),
                    ],
                startPoint: .topLeading,
                endPoint: .bottomTrailing
            )

            // Soft static light pools echoing the Refracted Glass home backdrop
            Circle()
                .fill(
                    RadialGradient(
                        colors: [
                            FreeDNSTheme.oceanBlue.opacity(
                                colorScheme == .dark
                                    ? (isOn ? 0.32 : 0.16)
                                    : (isOn ? 0.22 : 0.10)
                            ),
                            FreeDNSTheme.oceanBlue.opacity(0.0),
                        ],
                        center: .center,
                        startRadius: 10,
                        endRadius: 165
                    )
                )
                .frame(width: 310, height: 310)
                .offset(x: -95, y: -110)

            Circle()
                .fill(
                    RadialGradient(
                        colors: [
                            FreeDNSTheme.tealGlow.opacity(
                                colorScheme == .dark
                                    ? (isOn ? 0.20 : 0.10)
                                    : (isOn ? 0.14 : 0.06)
                            ),
                            FreeDNSTheme.tealGlow.opacity(0.0),
                        ],
                        center: .center,
                        startRadius: 8,
                        endRadius: 150
                    )
                )
                .frame(width: 280, height: 280)
                .offset(x: 110, y: 120)
        }
        .ignoresSafeArea()
        .animation(reduceMotion ? nil : .easeOut(duration: 0.25), value: isOn)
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
        PrimaryPillButtonBody(configuration: configuration, compact: compact)
    }

    private struct PrimaryPillButtonBody: View {
        let configuration: Configuration
        let compact: Bool
        @Environment(\.isEnabled) private var isEnabled
        @State private var isHovered = false

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: compact ? 8 : 9, style: .continuous)
            configuration.label
                .font(FreeDNSTheme.suitMedium(compact ? 12 : 12.5))
                .foregroundColor(.white)
                .padding(.horizontal, compact ? 12 : 15)
                .padding(.vertical, compact ? 6 : 7.5)
                .background(
                    ZStack {
                        shape.fill(FreeDNSTheme.primaryButtonFill)
                        shape.fill(
                            LinearGradient(
                                colors: [Color.white.opacity(isHovered ? 0.12 : 0.06), Color.clear],
                                startPoint: .top,
                                endPoint: .bottom
                            )
                        )
                    }
                )
                .overlay(shape.strokeBorder(Color.white.opacity(0.24), lineWidth: 0.8))
                .shadow(color: FreeDNSTheme.primaryButtonFill.opacity(0.26), radius: 6, x: 0, y: 3)
                .opacity(!isEnabled ? 0.50 : (configuration.isPressed ? 0.85 : 1.0))
                .scaleEffect(configuration.isPressed ? 0.98 : 1.0)
                .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
                .onHover { isHovered = $0 }
        }
    }
}

struct SecondaryPillButtonStyle: ButtonStyle {
    var compact: Bool = false

    func makeBody(configuration: Configuration) -> some View {
        SecondaryPillButtonBody(configuration: configuration, compact: compact)
    }

    private struct SecondaryPillButtonBody: View {
        let configuration: Configuration
        let compact: Bool
        @Environment(\.isEnabled) private var isEnabled
        @Environment(\.colorScheme) private var colorScheme
        @State private var isHovered = false

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: compact ? 8 : 9, style: .continuous)
            configuration.label
                .font(FreeDNSTheme.suitMedium(compact ? 12 : 12.5))
                .foregroundColor(FreeDNSTheme.textPrimary)
                .padding(.horizontal, compact ? 11 : 13)
                .padding(.vertical, compact ? 5.5 : 7)
                .background(
                    ZStack {
                        shape.fill(.thinMaterial)
                        shape.fill(
                            colorScheme == .dark
                                ? Color.white.opacity(isHovered ? 0.18 : 0.12)
                                : Color.white.opacity(isHovered ? 0.56 : 0.36)
                        )
                    }
                )
                .overlay(
                    shape.strokeBorder(
                        colorScheme == .dark
                            ? Color.white.opacity(isHovered ? 0.34 : 0.24)
                            : Color.black.opacity(isHovered ? 0.16 : 0.10),
                        lineWidth: 0.8
                    )
                )
                .opacity(!isEnabled ? 0.50 : (configuration.isPressed ? 0.78 : 1.0))
                .scaleEffect(configuration.isPressed ? 0.98 : 1.0)
                .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
                .onHover { isHovered = $0 }
        }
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
