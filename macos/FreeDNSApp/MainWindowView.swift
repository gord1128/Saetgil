import AppKit
import SwiftUI

struct MainWindowView: View {
    // Figma 4:66: all four home variants share this canvas.
    static let windowSize = CGSize(width: 408, height: 390)
    @ObservedObject var client: DaemonClient
    @Environment(\.colorScheme) private var colorScheme
    @State private var splitSuffixesDraft: String = ""
    @State private var sinkholeIpsDraft: String = ""
    @State private var advancedFeedback: String? = nil

    var body: some View {
        ZStack(alignment: .top) {
            if client.showingSettings {
                LuminousGlassBackground(isOn: client.desiredEnabled)
                settingsScreen
                    .transition(.opacity.combined(with: .move(edge: .trailing)))
            } else {
                homeScreen
                    .transition(.opacity)
            }
        }
        .frame(width: Self.windowSize.width, height: Self.windowSize.height)
        .foregroundColor(FreeDNSTheme.textPrimary)
        .animation(.spring(response: 0.28, dampingFraction: 0.88), value: client.showingSettings)
    }

    // MARK: - 홈 화면 (Figma Refracted Glass)

    private var homeScreen: some View {
        let state = client.effectiveState
        let dark = colorScheme == .dark
        let art = RefractedGlassArt(dark: dark, isOn: client.reachable && client.desiredEnabled)
        let ink = dark ? Color(red: 240.0 / 255, green: 244.0 / 255, blue: 250.0 / 255)
            : Color(red: 29.0 / 255, green: 39.0 / 255, blue: 55.0 / 255)

        return ZStack(alignment: .topLeading) {
            art.background
                .frame(width: Self.windowSize.width, height: Self.windowSize.height)

            Text("FreeDNS")
                .font(.system(size: 14, weight: .semibold))
                .position(x: 204, y: 24.5)
                .allowsHitTesting(false)

            Button {
                client.showingSettings = true
            } label: {
                LucideIcon(kind: .settings2, size: 18, strokeWidth: 1.85)
                    .frame(width: 40, height: 40)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Text("설정"))
            .help("설정")
            .position(x: 378, y: 26)

            ConnectionLensButton(
                state: state,
                isOn: client.desiredEnabled,
                disabled: !client.reachable,
                art: art
            ) {
                client.toggle(!client.desiredEnabled)
            }
            .position(x: 204, y: 181)

            Text(state == .off ? "연결 안 됨" : state.label)
                .font(.system(size: 21, weight: .semibold))
                .position(x: 204, y: 294.5)
                .allowsHitTesting(false)

            if client.reachable, let errMsg = client.lastErrorMessage, !errMsg.isEmpty {
                Text(errMsg)
                    .font(FreeDNSTheme.suitMedium(11))
                    .foregroundColor(FreeDNSTheme.statusRed)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .frame(maxWidth: 340)
                    .help(errMsg)
                    .position(x: 204, y: 324)
            }

            // Keep the app's reconnect and extension actions below the Figma status area.
            bottomGlassCapsule(state: state)
                .position(x: 204, y: 357)
        }
        .foregroundStyle(ink)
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
                    if let errMsg = client.lastErrorMessage, !errMsg.isEmpty {
                        GlassPanel(tier: .primary, cornerRadius: 12) {
                            HStack(spacing: 8) {
                                StatusDot(color: FreeDNSTheme.statusRed, size: 6)
                                Text(errMsg)
                                    .font(FreeDNSTheme.suitMedium(12))
                                    .foregroundColor(FreeDNSTheme.statusRed)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            .padding(.horizontal, 12)
                            .padding(.vertical, 9)
                        }
                    }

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
                                        set: {
                                            client.config.external_proxy_url = $0
                                            client.proxyTestResult = nil
                                        }
                                    )
                                )

                                HStack(spacing: 8) {
                                    GlassInsetField(
                                        placeholder: "계정",
                                        text: Binding(
                                            get: { client.config.external_proxy_username },
                                            set: {
                                                client.config.external_proxy_username = $0
                                                client.proxyTestResult = nil
                                            }
                                        )
                                    )
                                    GlassInsetField(
                                        placeholder: "비밀번호",
                                        text: Binding(
                                            get: { client.config.external_proxy_password },
                                            set: {
                                                client.config.external_proxy_password = $0
                                                client.proxyTestResult = nil
                                            }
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

                    sectionTitle("고급 (DNS 제외 · 싱크홀 IP)")
                    GlassPanel(tier: .primary, cornerRadius: 16) {
                        VStack(alignment: .leading, spacing: 9) {
                            GlassInsetField(
                                placeholder: "제외 도메인 (쉼표 구분, 예: corp.internal, lan)",
                                text: $splitSuffixesDraft
                            )
                            GlassInsetField(
                                placeholder: "싱크홀 IP (쉼표 구분, 예: 121.189.57.82)",
                                text: $sinkholeIpsDraft
                            )
                            HStack(spacing: 8) {
                                Button("적용") {
                                    applyAdvancedNetworkSettings()
                                }
                                .buttonStyle(PrimaryPillButtonStyle(compact: true))

                                Spacer()
                                if let msg = advancedFeedback {
                                    Text(msg)
                                        .font(FreeDNSTheme.suitRegular(11))
                                        .foregroundColor(FreeDNSTheme.textSecondary)
                                        .lineLimit(1)
                                }
                            }
                        }
                        .padding(12)
                    }
                    .onAppear {
                        syncAdvancedDrafts()
                    }
                    .onChange(of: client.config) {
                        syncAdvancedDrafts()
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

    private func syncAdvancedDrafts() {
        splitSuffixesDraft = client.config.extra_split_suffixes.joined(separator: ", ")
        sinkholeIpsDraft = client.config.sinkhole_ips.joined(separator: ", ")
    }

    private func isValidIPAddress(_ s: String) -> Bool {
        var addr4 = in_addr()
        var addr6 = in6_addr()
        return s.withCString {
            inet_pton(AF_INET, $0, &addr4) == 1 || inet_pton(AF_INET6, $0, &addr6) == 1
        }
    }

    private func applyAdvancedNetworkSettings() {
        let suffixes = splitSuffixesDraft
            .split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
            .filter { !$0.isEmpty }
        let ips = sinkholeIpsDraft
            .split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }

        for ip in ips where !isValidIPAddress(ip) {
            advancedFeedback = "잘못된 IP: \(ip)"
            return
        }

        var next = client.config
        next.extra_split_suffixes = suffixes
        next.sinkhole_ips = ips
        advancedFeedback = "적용됨"
        client.saveConfig(next, notifyUser: false)
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) {
            if advancedFeedback == "적용됨" {
                advancedFeedback = nil
            }
        }
    }
}

// MARK: - Controls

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

// These transparent lens overlays and their matching fixed backdrops are Figma
// layer exports, not flattened screens; the button, text and icons remain native.
private struct RefractedGlassArt {
    let dark: Bool
    let isOn: Bool

    private var name: String { "\(dark ? "dark" : "light")-\(isOn ? "on" : "off")" }
    private static let images: [String: NSImage] = {
        let names = ["light-off", "light-on", "dark-off", "dark-on"]
        return Dictionary(uniqueKeysWithValues: names.flatMap { name in
            ["bg", "lens"].compactMap { layer -> (String, NSImage)? in
                let key = "\(name)-\(layer)"
                guard let url = Bundle.main.url(forResource: key, withExtension: "png", subdirectory: "RefractedGlass"),
                      let image = NSImage(contentsOf: url) else { return nil }
                return (key, image)
            }
        })
    }()

    var background: some View {
        Group {
            if let image = Self.images["\(name)-bg"] {
                Image(nsImage: image).resizable()
            } else {
                Color(nsColor: .windowBackgroundColor)
            }
        }
        .accessibilityHidden(true)
        .allowsHitTesting(false)
    }

    var lens: some View {
        Group {
            if let image = Self.images["\(name)-lens"] {
                Image(nsImage: image).resizable()
            } else {
                Circle().fill(.regularMaterial)
            }
        }
        .accessibilityHidden(true)
    }
}

private struct ConnectionLensButton: View {
    let state: EffectiveConnectionState
    let isOn: Bool
    let disabled: Bool
    let art: RefractedGlassArt
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            ZStack {
                art.lens
                    .shadow(color: .black.opacity(art.dark ? 0.26 : 0.14), radius: 8, x: 0, y: 8)
                if state == .connecting {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityHidden(true)
                } else {
                    LucideIcon(kind: art.isOn ? .link2 : .link2Off, size: 31, strokeWidth: 1.6)
                }
            }
            .frame(width: 160, height: 160)
            .contentShape(Circle())
        }
        .buttonStyle(OrbPressStyle())
        .disabled(disabled)
        .help(isOn ? "연결 해제" : "연결")
        .accessibilityLabel(Text(isOn ? "연결 해제" : "연결"))
    }
}

private struct OrbPressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.965 : 1.0)
            .animation(.spring(response: 0.24, dampingFraction: 0.76), value: configuration.isPressed)
    }
}
