import SwiftUI

struct MainWindowView: View {
    @ObservedObject var client: DaemonClient

    var body: some View {
        ZStack(alignment: .top) {
            LuminousGlassBackground(isOn: client.desiredEnabled)

            if client.showingSettings {
                settingsScreen
                    .transition(.opacity.combined(with: .move(edge: .trailing)))
            } else {
                homeScreen
                    .transition(.opacity)
            }
        }
        .frame(width: 320, height: 440)
        .foregroundColor(FreeDNSTheme.textPrimary)
        .animation(.spring(response: 0.28, dampingFraction: 0.88), value: client.showingSettings)
    }

    // MARK: - 홈 화면 (3-Tier Apple Glassmorphism)

    private var homeScreen: some View {
        let state = client.effectiveState

        return VStack(spacing: 0) {
            HStack {
                Spacer()
                FloatingGlassIconButton(systemName: "gearshape") {
                    client.showingSettings = true
                }
            }
            .padding(.top, 11)
            .padding(.trailing, 14)

            Spacer()

            FrostedGlassOrbControl(
                state: state,
                isOn: client.desiredEnabled,
                disabled: !client.reachable
            ) {
                client.toggle(!client.desiredEnabled)
            }

            Spacer()

            bottomGlassCapsule(state: state)
                .padding(.bottom, 22)
        }
    }

    private func bottomGlassCapsule(state: EffectiveConnectionState) -> some View {
        HStack(spacing: 12) {
            if !client.reachable {
                Button {
                    client.reconnectDaemon()
                } label: {
                    HStack(spacing: 6) {
                        StatusDot(color: FreeDNSTheme.statusRed, size: 6)
                        Text("다시 연결")
                            .font(FreeDNSTheme.suitMedium(12))
                            .foregroundColor(FreeDNSTheme.accent)
                    }
                }
                .buttonStyle(.plain)
            } else if state == .extensionDisconnected {
                Button {
                    WindowCoordinator.shared.showOnboarding(client: client)
                } label: {
                    HStack(spacing: 6) {
                        StatusDot(color: FreeDNSTheme.statusAmber, size: 6, activeHalo: true)
                        Text("Aside 확장 연결")
                            .font(FreeDNSTheme.suitMedium(12))
                    }
                }
                .buttonStyle(.plain)
            } else {
                HStack(spacing: 6) {
                    StatusDot(
                        color: client.metrics.ext_connected ? FreeDNSTheme.statusGreen : FreeDNSTheme.textSecondary,
                        size: 6,
                        activeHalo: client.metrics.ext_connected
                    )
                    Text(client.metrics.ext_connected ? "Aside 연결됨" : "Aside 대기")
                        .font(FreeDNSTheme.suitMedium(12))
                }
            }

            Rectangle()
                .fill(Color.primary.opacity(0.18))
                .frame(width: 1, height: 11)

            Text("오늘 복구 \(client.todayRecoveryCount)건")
                .font(FreeDNSTheme.suitMedium(12).monospacedDigit())
                .foregroundColor(FreeDNSTheme.textSecondary)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 9.5)
        .background(
            ZStack {
                Capsule().fill(.thinMaterial)
                Capsule().fill(Color.white.opacity(0.10))
            }
        )
        .overlay(
            Capsule().strokeBorder(
                LinearGradient(
                    colors: [
                        Color.white.opacity(0.45),
                        Color.white.opacity(0.12),
                        Color.white.opacity(0.24),
                    ],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                ),
                lineWidth: 1.0
            )
        )
        .shadow(color: Color(red: 0.02, green: 0.08, blue: 0.24).opacity(0.28), radius: 14, x: 0, y: 6)
    }

    // MARK: - 설정 화면 (Primary Glass Panels + Inset Glass Inputs)

    private var settingsScreen: some View {
        VStack(spacing: 0) {
            ZStack {
                Text("설정")
                    .font(FreeDNSTheme.suitSemiBold(14.5))

                HStack {
                    FloatingGlassIconButton(systemName: "chevron.left") {
                        client.showingSettings = false
                    }
                    Spacer()
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 36)
            .padding(.bottom, 12)

            HairlineDivider()

            ScrollView(.vertical, showsIndicators: false) {
                VStack(alignment: .leading, spacing: 14) {
                    sectionTitle("일반")
                    GlassPanel(tier: .primary, cornerRadius: 16) {
                        toggleRow(
                            "로그인 시 자동 실행",
                            isOn: Binding(
                                get: { client.launchAtLogin },
                                set: { client.setLaunchAtLogin($0) }
                            )
                        )
                        HairlineDivider(inset: 14)
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Aside 확장")
                                    .font(FreeDNSTheme.suitMedium(13))
                                Text(client.metrics.ext_connected ? "연결됨" : "연결 대기")
                                    .font(FreeDNSTheme.suitRegular(11))
                                    .foregroundColor(FreeDNSTheme.textSecondary)
                            }
                            Spacer()
                            Button("폴더") {
                                client.openExtensionFolder()
                            }
                            .buttonStyle(SecondaryPillButtonStyle(compact: true))

                            Button("안내") {
                                WindowCoordinator.shared.showOnboarding(client: client)
                            }
                            .buttonStyle(SecondaryPillButtonStyle(compact: true))
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 11)
                    }

                    sectionTitle("복구")
                    GlassPanel(tier: .primary, cornerRadius: 16) {
                        toggleRow(
                            "자동 복구",
                            isOn: Binding(
                                get: { client.config.auto_recover },
                                set: { val in
                                    var next = client.config
                                    next.auto_recover = val
                                    client.saveConfig(next)
                                }
                            )
                        )
                        HairlineDivider(inset: 14)
                        toggleRow(
                            "외부 프록시",
                            isOn: Binding(
                                get: { client.config.external_proxy_enabled },
                                set: { val in
                                    var next = client.config
                                    next.external_proxy_enabled = val
                                    client.saveConfig(next)
                                }
                            )
                        )
                    }

                    if client.config.external_proxy_enabled {
                        GlassPanel(tier: .primary, cornerRadius: 16) {
                            VStack(alignment: .leading, spacing: 9) {
                                GlassInsetField(
                                    placeholder: "서버 (https://...)",
                                    text: Binding(
                                        get: { client.config.external_proxy_url },
                                        set: { client.config.external_proxy_url = $0 }
                                    )
                                )

                                HStack(spacing: 8) {
                                    GlassInsetField(
                                        placeholder: "계정",
                                        text: Binding(
                                            get: { client.config.external_proxy_username },
                                            set: { client.config.external_proxy_username = $0 }
                                        )
                                    )
                                    GlassInsetField(
                                        placeholder: "비밀번호",
                                        text: Binding(
                                            get: { client.config.external_proxy_password },
                                            set: { client.config.external_proxy_password = $0 }
                                        ),
                                        secure: true
                                    )
                                }

                                HStack(spacing: 8) {
                                    Button(client.isTestingProxy ? "확인 중" : "테스트") {
                                        client.testExternalProxy()
                                    }
                                    .buttonStyle(SecondaryPillButtonStyle(compact: true))
                                    .disabled(client.isTestingProxy)

                                    Button("저장") {
                                        client.saveConfig(client.config, notifyUser: true)
                                    }
                                    .buttonStyle(PrimaryPillButtonStyle(compact: true))

                                    Spacer()
                                    if let msg = client.proxyTestResult ?? client.saveFeedback {
                                        Text(msg)
                                            .font(FreeDNSTheme.suitRegular(11))
                                            .foregroundColor(FreeDNSTheme.textSecondary)
                                            .lineLimit(1)
                                    }
                                }
                            }
                            .padding(12)
                        }
                    }

                    sectionTitle("세션 요약")
                    GlassPanel(tier: .primary, cornerRadius: 16) {
                        statRow("Tailscale", valueText: client.metrics.exit_node_active ? "Exit Node" : "정상")
                        HairlineDivider(inset: 14)
                        statRow("DoH", valueText: "\(client.metrics.doh_recover_ok)건")
                        HairlineDivider(inset: 14)
                        statRow("로컬 분할", valueText: "\(client.metrics.local_split_ok)건")
                        HairlineDivider(inset: 14)
                        statRow("외부 출구 · 451", valueText: "\(client.metrics.stage2_ok + client.metrics.http_451_ok)건")
                    }

                    HStack {
                        Button("세션 초기화") {
                            client.resetSession()
                        }
                        .buttonStyle(.plain)
                        .font(FreeDNSTheme.suitRegular(12))
                        .foregroundColor(FreeDNSTheme.textSecondary)

                        Spacer()

                        Button("FreeDNS 종료") {
                            client.quitAll()
                        }
                        .buttonStyle(.plain)
                        .font(FreeDNSTheme.suitRegular(12))
                        .foregroundColor(FreeDNSTheme.statusRed)
                    }
                    .padding(.horizontal, 4)
                    .padding(.top, 2)
                }
                .padding(16)
            }
        }
    }

    private func sectionTitle(_ title: String) -> some View {
        Text(title)
            .font(FreeDNSTheme.suitSemiBold(11.5))
            .foregroundColor(FreeDNSTheme.textSecondary)
            .padding(.leading, 4)
    }

    private func toggleRow(_ title: String, isOn: Binding<Bool>) -> some View {
        HStack {
            Text(title)
                .font(FreeDNSTheme.suitMedium(13))
            Spacer()
            Toggle("", isOn: isOn)
                .labelsHidden()
                .toggleStyle(.switch)
                .tint(FreeDNSTheme.accent)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    private func statRow(_ title: String, valueText: String) -> some View {
        HStack {
            Text(title)
                .font(FreeDNSTheme.suitRegular(12.5))
            Spacer()
            Text(valueText)
                .font(FreeDNSTheme.suitMedium(12.5).monospacedDigit())
                .foregroundColor(FreeDNSTheme.textSecondary)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9.5)
    }
}

// MARK: - Elevated Translucent Frosted Glass Sphere + Luminous Rim

private struct FloatingGlassIconButton: View {
    let systemName: String
    let action: () -> Void
    @State private var isHovered = false

    var body: some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.system(size: 12.5, weight: .medium))
                .foregroundColor(FreeDNSTheme.textPrimary.opacity(0.92))
                .frame(width: 31, height: 31)
                .background(
                    ZStack {
                        Circle().fill(.thinMaterial)
                        Circle().fill(Color.white.opacity(isHovered ? 0.24 : 0.12))
                    }
                )
                .overlay(
                    Circle().strokeBorder(
                        LinearGradient(
                            colors: [
                                Color.white.opacity(isHovered ? 0.65 : 0.45),
                                Color.white.opacity(0.14),
                            ],
                            startPoint: .topLeading,
                            endPoint: .bottomTrailing
                        ),
                        lineWidth: 0.9
                    )
                )
                .shadow(color: Color.black.opacity(0.18), radius: 8, x: 0, y: 3)
        }
        .buttonStyle(.plain)
        .onHover { hovering in
            withAnimation(.easeOut(duration: 0.15)) {
                isHovered = hovering
            }
        }
    }
}

private struct FrostedGlassOrbControl: View {
    let state: EffectiveConnectionState
    let isOn: Bool
    let disabled: Bool
    let action: () -> Void

    @Environment(\.colorScheme) private var colorScheme
    @State private var isHovered = false

    var body: some View {
        Button(action: action) {
            ZStack {
                // Dedicated bright luminous core BEHIND the frosted glass orb so light glows through it!
                ZStack {
                    Circle()
                        .fill(
                            RadialGradient(
                                colors: isOn
                                    ? [
                                        Color(red: 0.14, green: 0.56, blue: 1.0).opacity(0.62),
                                        Color(red: 0.02, green: 0.25, blue: 0.65).opacity(0.28),
                                        Color.clear,
                                    ]
                                    : [
                                        Color.white.opacity(colorScheme == .dark ? 0.12 : 0.45),
                                        Color.clear,
                                    ],
                                center: UnitPoint(x: 0.42, y: 0.30),
                                startRadius: 6,
                                endRadius: 112
                            )
                        )
                        .frame(width: 215, height: 215)

                    if isOn {
                        Ellipse()
                            .fill(
                                RadialGradient(
                                    colors: [
                                        FreeDNSTheme.champagneGlow.opacity(0.70),
                                        FreeDNSTheme.tealGlow.opacity(0.22),
                                        Color.clear,
                                    ],
                                    center: .center,
                                    startRadius: 4,
                                    endRadius: 82
                                )
                            )
                            .frame(width: 158, height: 92)
                            .offset(y: 62)
                            .blur(radius: 14)
                    }
                }

                // True Frosted Glass Sphere refracting the glowing orbs behind it
                ZStack {
                    Circle()
                        .fill(isOn ? .ultraThinMaterial : .thinMaterial)

                    // Subtle inner vertical light gradient inside the glass lens
                    Circle()
                        .fill(
                            LinearGradient(
                                colors: [
                                    Color.white.opacity(isHovered ? 0.24 : (colorScheme == .dark ? 0.16 : 0.36)),
                                    Color.white.opacity(0.03),
                                    isOn
                                        ? FreeDNSTheme.champagneGlow.opacity(0.14)
                                        : Color.black.opacity(colorScheme == .dark ? 0.16 : 0.04),
                                ],
                                startPoint: .topLeading,
                                endPoint: .bottomTrailing
                            )
                        )

                    // Curved top-left glass lens reflection
                    Circle()
                        .fill(
                            RadialGradient(
                                colors: [
                                    Color.white.opacity(colorScheme == .dark ? 0.34 : 0.70),
                                    Color.white.opacity(0.06),
                                    Color.clear,
                                ],
                                center: UnitPoint(x: 0.26, y: 0.18),
                                startRadius: 2,
                                endRadius: 105
                            )
                        )

                    // Deep recessed lower inner refraction arc (Ref4 nod)
                    if isOn {
                        Ellipse()
                            .fill(
                                RadialGradient(
                                    colors: [
                                        Color(red: 0.02, green: 0.05, blue: 0.14).opacity(0.60),
                                        Color(red: 0.04, green: 0.10, blue: 0.25).opacity(0.28),
                                        Color.clear,
                                    ],
                                    center: .center,
                                    startRadius: 10,
                                    endRadius: 56
                                )
                            )
                            .frame(width: 126, height: 64)
                            .offset(y: 52)
                            .blur(radius: 8)
                    }
                }
                .frame(width: 186, height: 186)
                .clipShape(Circle())
                // Bright 1.25pt luminous glass perimeter rim
                .overlay(
                    Circle()
                        .strokeBorder(
                            LinearGradient(
                                colors: [
                                    Color.white.opacity(isHovered ? 0.85 : (colorScheme == .dark ? 0.58 : 0.90)),
                                    Color.white.opacity(0.14),
                                    (isOn ? FreeDNSTheme.champagneGlow : Color.white).opacity(isOn ? 0.65 : 0.30),
                                ],
                                startPoint: .topLeading,
                                endPoint: .bottomTrailing
                            ),
                            lineWidth: 1.25
                        )
                )
                .shadow(
                    color: (isOn ? FreeDNSTheme.oceanBlue : Color.black).opacity(colorScheme == .dark ? 0.36 : 0.18),
                    radius: 26,
                    x: 0,
                    y: 12
                )

                // Crisp status typography floating cleanly on the frosted lens
                VStack(spacing: 7) {
                    if state == .connecting {
                        TimelineView(.animation(minimumInterval: 1.0 / 24.0)) { tl in
                            DottedRingSpinner(time: tl.date.timeIntervalSinceReferenceDate)
                        }
                    } else {
                        StatusDot(color: orbIndicatorColor, size: 7, activeHalo: isOn)
                    }

                    Text(state.label)
                        .font(FreeDNSTheme.suitSemiBold(19))
                        .tracking(-0.3)
                        .shadow(color: Color.black.opacity(colorScheme == .dark ? 0.32 : 0.06), radius: 2, x: 0, y: 1)

                    Text(isHovered ? (isOn ? "클릭하여 끄기" : "클릭하여 켜기") : "FreeDNS")
                        .font(FreeDNSTheme.suitRegular(11.5))
                        .foregroundColor(FreeDNSTheme.textSecondary)
                }
                .offset(y: isOn ? -12 : 0)
            }
            .frame(width: 220, height: 220)
            .contentShape(Circle())
        }
        .buttonStyle(OrbPressStyle())
        .disabled(disabled)
        .onHover { hovering in
            withAnimation(.easeOut(duration: 0.16)) {
                isHovered = hovering
            }
        }
        .animation(.easeInOut(duration: 0.28), value: isOn)
    }

    private var orbIndicatorColor: Color {
        switch state {
        case .connected: return FreeDNSTheme.statusGreen
        case .connecting, .extensionDisconnected: return FreeDNSTheme.statusAmber
        case .error: return FreeDNSTheme.statusRed
        case .off: return FreeDNSTheme.textSecondary.opacity(0.65)
        }
    }
}

private struct DottedRingSpinner: View {
    let time: TimeInterval

    var body: some View {
        ZStack {
            ForEach(0..<8, id: \.self) { i in
                let angle = Double(i) * (.pi / 4.0) + time * 2.4
                let opacity = 0.28 + 0.72 * Double((i + Int(time * 8)) % 8 == 0 ? 1 : 0)
                Circle()
                    .fill(Color.white.opacity(opacity))
                    .frame(width: 2.2, height: 2.2)
                    .offset(x: cos(angle) * 6.5, y: sin(angle) * 6.5)
            }
        }
        .frame(width: 16, height: 16)
    }
}

private struct OrbPressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.965 : 1.0)
            .animation(.spring(response: 0.24, dampingFraction: 0.76), value: configuration.isPressed)
    }
}
