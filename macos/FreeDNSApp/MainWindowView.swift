import AppKit
import SwiftUI

struct MainWindowView: View {
    // Figma 4:66: all four home variants share this canvas.
    static let windowSize = CGSize(width: 408, height: 390)
    @ObservedObject var client: DaemonClient
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    @State private var proxyUrlDraft: String = ""
    @State private var proxyUserDraft: String = ""
    @State private var proxyPassDraft: String = ""
    @State private var proxyDirty: Bool = false
    @State private var proxySaveFeedback: String? = nil
    @State private var proxySaveIsError: Bool = false

    @State private var splitSuffixesDraft: String = ""
    @State private var sinkholeIpsDraft: String = ""
    @State private var advancedDirty: Bool = false
    @State private var advancedFeedback: String? = nil
    @State private var advancedFeedbackIsError: Bool = false

    @State private var sessionResetFeedback: String? = nil
    @State private var showingQuitConfirm: Bool = false
    @State private var isSettingsHovered: Bool = false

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
        .background(keyboardShortcutsLayer)
        .frame(width: Self.windowSize.width, height: Self.windowSize.height)
        .foregroundColor(FreeDNSTheme.textPrimary)
        .animation(
            reduceMotion ? nil : .spring(response: 0.28, dampingFraction: 0.88),
            value: client.showingSettings
        )
        .onKeyPress(.escape) {
            if client.showingSettings {
                client.showingSettings = false
                return .handled
            }
            return .ignored
        }
        .confirmationDialog(
            "FreeDNS를 종료할까요?",
            isPresented: $showingQuitConfirm,
            titleVisibility: .visible
        ) {
            Button("종료", role: .destructive) {
                client.quitAll()
            }
            Button("취소", role: .cancel) {}
        } message: {
            Text("백그라운드 프록시 데몬도 함께 종료되어 우회 보호가 중단됩니다.")
        }
    }

    @ViewBuilder
    private var keyboardShortcutsLayer: some View {
        HStack(spacing: 0) {
            if client.showingSettings {
                Button("뒤로") {
                    client.showingSettings = false
                }
                .keyboardShortcut("[", modifiers: .command)
            } else {
                Button("설정") {
                    client.showingSettings = true
                }
                .keyboardShortcut(",", modifiers: .command)
            }
        }
        .frame(width: 0, height: 0)
        .opacity(0)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    // MARK: - 홈 화면 (Figma Refracted Glass)

    private var homeScreen: some View {
        let state = client.effectiveState
        let dark = colorScheme == .dark
        let art = RefractedGlassArt(dark: dark, isOn: client.reachable && client.desiredEnabled)

        return ZStack(alignment: .topLeading) {
            art.background
                .frame(width: Self.windowSize.width, height: Self.windowSize.height)

            Text("FreeDNS")
                .font(FreeDNSTheme.suitSemiBold(14))
                .position(x: 204, y: 24.5)
                .allowsHitTesting(false)

            Button {
                client.showingSettings = true
            } label: {
                ZStack {
                    Circle()
                        .fill(isSettingsHovered ? FreeDNSTheme.hoverFill : Color.clear)
                        .frame(width: 32, height: 32)
                    LucideIcon(kind: .settings2, size: 18, strokeWidth: 1.85)
                }
                .frame(width: 40, height: 40)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .onHover { isSettingsHovered = $0 }
            .accessibilityLabel(Text("설정"))
            .help("설정 (⌘,)")
            .position(x: 378, y: 26)

            ConnectionLensButton(
                state: state,
                isOn: client.desiredEnabled,
                reachable: client.reachable,
                isReconnecting: client.isReconnecting,
                art: art
            ) {
                if !client.reachable {
                    client.reconnectDaemon()
                } else {
                    client.toggle(!client.desiredEnabled)
                }
            }
            .position(x: 204, y: 181)

            Text(state.label)
                .font(FreeDNSTheme.suitSemiBold(21))
                .foregroundColor(state == .error ? FreeDNSTheme.statusRed : FreeDNSTheme.textPrimary)
                .position(x: 204, y: 294.5)
                .allowsHitTesting(false)

            if (client.hasCompletedInitialCheck || client.reachable),
               let errMsg = client.lastErrorMessage,
               !errMsg.isEmpty {
                Text(errMsg)
                    .font(FreeDNSTheme.suitMedium(11.5))
                    .foregroundColor(FreeDNSTheme.statusRed)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .frame(maxWidth: 348)
                    .help(errMsg)
                    .position(x: 204, y: 324)
            }

            // Keep the app's reconnect and extension actions below the Figma status area.
            bottomGlassCapsule(state: state)
                .position(x: 204, y: 357)
        }
        .foregroundStyle(FreeDNSTheme.textPrimary)
    }

    private func bottomGlassCapsule(state: EffectiveConnectionState) -> some View {
        HStack(spacing: 12) {
            if !client.reachable {
                Button {
                    client.reconnectDaemon()
                } label: {
                    HStack(spacing: 6) {
                        StatusDot(
                            color: client.isReconnecting ? FreeDNSTheme.statusAmber : FreeDNSTheme.statusRed,
                            size: 6,
                            activeHalo: client.isReconnecting
                        )
                        Text(client.isReconnecting ? "연결 중..." : "다시 연결")
                            .font(FreeDNSTheme.suitMedium(12))
                            .foregroundColor(FreeDNSTheme.accent)
                    }
                }
                .buttonStyle(.plain)
                .disabled(client.isReconnecting)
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
                        color: extLive ? FreeDNSTheme.statusGreen : FreeDNSTheme.textSecondary,
                        size: 6,
                        activeHalo: extLive
                    )
                    Text(!client.reachable ? "Aside 확인 불가" : client.metrics.ext_connected ? "Aside 연결됨" : "Aside 대기")
                        .font(FreeDNSTheme.suitMedium(12))
                }
            }

            Rectangle()
                .fill(Color.primary.opacity(0.18))
                .frame(width: 1, height: 11)

            Text("세션 복구 \(client.todayRecoveryCount)건")
                .font(FreeDNSTheme.suitMedium(12).monospacedDigit())
                .foregroundColor(FreeDNSTheme.textSecondary)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 9.5)
        .background(
            ZStack {
                Capsule().fill(.thinMaterial)
                Capsule().fill(Color.white.opacity(colorScheme == .dark ? 0.08 : 0.14))
            }
        )
        .overlay(
            Capsule().strokeBorder(
                LinearGradient(
                    colors: [
                        Color.white.opacity(colorScheme == .dark ? 0.36 : 0.55),
                        Color.white.opacity(0.12),
                        Color.white.opacity(0.24),
                    ],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                ),
                lineWidth: 1.0
            )
        )
        .shadow(color: Color(red: 0.02, green: 0.08, blue: 0.24).opacity(0.24), radius: 14, x: 0, y: 6)
    }

    // MARK: - 설정 화면 (Primary Glass Panels + Inset Glass Inputs)

    private var settingsScreen: some View {
        VStack(spacing: 0) {
            ZStack {
                Text("설정")
                    .font(FreeDNSTheme.suitSemiBold(14))

                HStack {
                    FloatingGlassIconButton(
                        systemName: "chevron.left",
                        accessibilityLabel: "뒤로"
                    ) {
                        client.showingSettings = false
                    }
                    .help("뒤로 (Esc)")
                    .padding(.leading, 82)
                    Spacer()
                }
            }
            .frame(height: 49)

            HairlineDivider()

            if let errMsg = client.lastErrorMessage, !errMsg.isEmpty {
                GlassPanel(tier: .primary, cornerRadius: 12) {
                    HStack(spacing: 8) {
                        StatusDot(color: FreeDNSTheme.statusRed, size: 6)
                        Text(errMsg)
                            .font(FreeDNSTheme.suitMedium(12))
                            .foregroundColor(FreeDNSTheme.statusRed)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        if !client.reachable {
                            Button(client.isReconnecting ? "연결 중" : "다시 연결") {
                                client.reconnectDaemon()
                            }
                            .buttonStyle(SecondaryPillButtonStyle(compact: true))
                            .disabled(client.isReconnecting)
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 9)
                }
                .padding(.horizontal, 16)
                .padding(.top, 10)
                .padding(.bottom, 2)
            }

            ScrollViewReader { scrollProxy in
                ScrollView(.vertical, showsIndicators: true) {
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
                            .disabled(client.isUpdatingLaunchAtLogin)
                            HairlineDivider(inset: 14)
                            HStack {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("Aside 확장")
                                        .font(FreeDNSTheme.suitMedium(13))
                                    Text(!client.reachable ? "확인 불가" : client.metrics.ext_connected ? "연결됨" : "연결 대기")
                                        .font(FreeDNSTheme.suitRegular(11))
                                        .foregroundColor(
                                            extLive
                                                ? FreeDNSTheme.statusGreen
                                                : FreeDNSTheme.textSecondary
                                        )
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
                                subtitle: "DNS 오염·SNI 차단을 감지하면 자동으로 우회합니다",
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
                                subtitle: "로컬 우회 실패나 HTTP 451 시 사용할 출구 서버",
                                isOn: Binding(
                                    get: { client.config.external_proxy_enabled },
                                    set: { val in
                                        var next = client.config
                                        next.external_proxy_enabled = val
                                        client.saveConfig(next)
                                        if val {
                                            DispatchQueue.main.asyncAfter(deadline: .now() + 0.08) {
                                                withAnimation(reduceMotion ? nil : .easeOut(duration: 0.22)) {
                                                    scrollProxy.scrollTo("externalProxyCard", anchor: .center)
                                                }
                                            }
                                        }
                                    }
                                )
                            )
                            HairlineDivider(inset: 14)
                            wireGuardExitRow()
                        }

                        if client.config.external_proxy_enabled {
                            GlassPanel(tier: .primary, cornerRadius: 16) {
                                VStack(alignment: .leading, spacing: 9) {
                                    GlassInsetField(
                                        placeholder: "서버 (https://...)",
                                        text: Binding(
                                            get: { proxyUrlDraft },
                                            set: {
                                                proxyUrlDraft = $0
                                                markProxyDraftChanged()
                                            }
                                        )
                                    )

                                    HStack(spacing: 8) {
                                        GlassInsetField(
                                            placeholder: "계정",
                                            text: Binding(
                                                get: { proxyUserDraft },
                                                set: {
                                                    proxyUserDraft = $0
                                                    markProxyDraftChanged()
                                                }
                                            )
                                        )
                                        GlassInsetField(
                                            placeholder: "비밀번호",
                                            text: Binding(
                                                get: { proxyPassDraft },
                                                set: {
                                                    proxyPassDraft = $0
                                                    markProxyDraftChanged()
                                                }
                                            ),
                                            secure: true
                                        )
                                    }

                                    HStack(spacing: 8) {
                                        Button(client.isTestingProxy ? "확인 중" : "테스트") {
                                            client.testExternalProxy(
                                                url: proxyUrlDraft.trimmingCharacters(in: .whitespacesAndNewlines),
                                                username: proxyUserDraft,
                                                password: proxyPassDraft
                                            )
                                        }
                                        .buttonStyle(SecondaryPillButtonStyle(compact: true))
                                        .disabled(client.isTestingProxy)

                                        Button("저장") {
                                            saveExternalProxyDraft()
                                        }
                                        .buttonStyle(PrimaryPillButtonStyle(compact: true))

                                        Spacer()
                                        // A passing test proves the draft works, not that it was saved.
                                        if proxyDirty && proxySaveFeedback == nil {
                                            Text("저장 필요")
                                                .font(FreeDNSTheme.suitMedium(11))
                                                .foregroundColor(FreeDNSTheme.statusAmber)
                                        }
                                    }

                                    if let msg = client.proxyTestResult {
                                        let ok = client.proxyTestSucceeded ?? false
                                        Text(msg)
                                            .font(FreeDNSTheme.suitMedium(11.5))
                                            .foregroundColor(ok ? FreeDNSTheme.statusGreen : FreeDNSTheme.statusRed)
                                            .lineLimit(2)
                                            .fixedSize(horizontal: false, vertical: true)
                                            .help(msg)
                                    } else if let msg = proxySaveFeedback {
                                        Text(msg)
                                            .font(FreeDNSTheme.suitMedium(11.5))
                                            .foregroundColor(proxySaveIsError ? FreeDNSTheme.statusRed : FreeDNSTheme.statusGreen)
                                            .lineLimit(2)
                                            .fixedSize(horizontal: false, vertical: true)
                                            .help(msg)
                                    }
                                }
                                .padding(12)
                            }
                            .id("externalProxyCard")
                        }

                        sectionTitle("고급 (DNS 제외 · 싱크홀 IP)")
                        GlassPanel(tier: .primary, cornerRadius: 16) {
                            VStack(alignment: .leading, spacing: 9) {
                                Text("사내·로컬 도메인 제외 및 통신사 차단 IP 직접 지정")
                                    .font(FreeDNSTheme.suitRegular(11))
                                    .foregroundColor(FreeDNSTheme.textSecondary)

                                GlassInsetField(
                                    placeholder: "제외 도메인 (쉼표 구분, 예: corp.internal, lan)",
                                    text: Binding(
                                        get: { splitSuffixesDraft },
                                        set: {
                                            splitSuffixesDraft = $0
                                            advancedDirty = true
                                            advancedFeedback = nil
                                        }
                                    )
                                )
                                GlassInsetField(
                                    placeholder: "싱크홀 IP (쉼표 구분, 예: 121.189.57.82)",
                                    text: Binding(
                                        get: { sinkholeIpsDraft },
                                        set: {
                                            sinkholeIpsDraft = $0
                                            advancedDirty = true
                                            advancedFeedback = nil
                                        }
                                    )
                                )
                                HStack(spacing: 8) {
                                    Button("적용") {
                                        applyAdvancedNetworkSettings()
                                    }
                                    .buttonStyle(PrimaryPillButtonStyle(compact: true))

                                    Spacer()
                                    if advancedDirty && advancedFeedback == nil {
                                        Text("적용 필요")
                                            .font(FreeDNSTheme.suitMedium(11))
                                            .foregroundColor(FreeDNSTheme.statusAmber)
                                    }
                                }

                                if let msg = advancedFeedback {
                                    Text(msg)
                                        .font(FreeDNSTheme.suitMedium(11.5))
                                        .foregroundColor(
                                            advancedFeedbackIsError ? FreeDNSTheme.statusRed : FreeDNSTheme.statusGreen
                                        )
                                        .lineLimit(2)
                                        .fixedSize(horizontal: false, vertical: true)
                                        .help(msg)
                                }
                            }
                            .padding(12)
                        }

                        sectionTitle("세션 요약")
                        GlassPanel(tier: .primary, cornerRadius: 16) {
                            statRow(
                                "Tailscale",
                                valueText: client.metrics.exit_node_active
                                    ? "Exit Node 활성 (공용 프록시 제한)"
                                    : "미사용 / 일반",
                                valueColor: client.metrics.exit_node_active
                                    ? FreeDNSTheme.statusAmber
                                    : FreeDNSTheme.textSecondary
                            )
                            HairlineDivider(inset: 14)
                            statRow("DoH 복구", valueText: "\(client.metrics.doh_recover_ok)건")
                            HairlineDivider(inset: 14)
                            statRow("로컬 우회", valueText: "\(client.metrics.local_split_ok + client.metrics.http_https_upgrade)건")
                            HairlineDivider(inset: 14)
                            statRow("외부 출구 복구", valueText: "\(client.metrics.stage2_ok + client.metrics.http_451_ok)건")
                        }

                        HStack(spacing: 8) {
                            Button("세션 초기화") {
                                client.resetSession { ok in
                                    sessionResetFeedback = ok ? "초기화됨" : "초기화 실패"
                                    DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) {
                                        sessionResetFeedback = nil
                                    }
                                }
                            }
                            .buttonStyle(.plain)
                            .font(FreeDNSTheme.suitRegular(12))
                            .foregroundColor(FreeDNSTheme.textSecondary)

                            Button("복구 기록 열기") {
                                client.openRecoveryLog()
                            }
                            .buttonStyle(.plain)
                            .font(FreeDNSTheme.suitRegular(12))
                            .foregroundColor(FreeDNSTheme.textSecondary)
                            if let resetMsg = sessionResetFeedback {
                                Text(resetMsg)
                                    .font(FreeDNSTheme.suitMedium(11))
                                    .foregroundColor(
                                        resetMsg == "초기화됨" ? FreeDNSTheme.statusGreen : FreeDNSTheme.statusRed
                                    )
                            }

                            Spacer()

                            Button("FreeDNS 종료") {
                                showingQuitConfirm = true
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
        .onAppear {
            syncProxyDrafts(force: true)
            syncAdvancedDrafts(force: true)
        }
        .onChange(of: client.config) {
            syncProxyDrafts(force: false)
            syncAdvancedDrafts(force: false)
        }
    }

    private func sectionTitle(_ title: String) -> some View {
        Text(title)
            .font(FreeDNSTheme.suitSemiBold(11.5))
            .foregroundColor(FreeDNSTheme.textSecondary)
            .padding(.leading, 4)
    }

    private func toggleRow(_ title: String, subtitle: String? = nil, isOn: Binding<Bool>) -> some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(FreeDNSTheme.suitMedium(13))
                if let subtitle {
                    Text(subtitle)
                        .font(FreeDNSTheme.suitRegular(11))
                        .foregroundColor(FreeDNSTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer()
            Toggle(title, isOn: isOn)
                .labelsHidden()
                .toggleStyle(.switch)
                .tint(FreeDNSTheme.accent)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    private func statRow(
        _ title: String,
        valueText: String,
        valueColor: Color = FreeDNSTheme.textSecondary
    ) -> some View {
        HStack {
            Text(title)
                .font(FreeDNSTheme.suitRegular(12.5))
            Spacer()
            Text(valueText)
                .font(FreeDNSTheme.suitMedium(12.5).monospacedDigit())
                .foregroundColor(valueColor)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9.5)
    }

    private func markProxyDraftChanged() {
        proxyDirty = true
        client.proxyTestResult = nil
        client.proxyTestSucceeded = nil
        proxySaveFeedback = nil
    }

    private func syncProxyDrafts(force: Bool) {
        guard force || !proxyDirty else { return }
        proxyUrlDraft = client.config.external_proxy_url
        proxyUserDraft = client.config.external_proxy_username
        proxyPassDraft = client.config.external_proxy_password
        proxyDirty = false
    }

    private func saveExternalProxyDraft() {
        var next = client.config
        next.external_proxy_url = proxyUrlDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        next.external_proxy_username = proxyUserDraft
        next.external_proxy_password = proxyPassDraft
        client.proxyTestResult = nil
        client.proxyTestSucceeded = nil
        proxySaveFeedback = nil
        client.saveConfig(next, notifyUser: true) { result in
            switch result {
            case .success:
                proxyDirty = false
                proxySaveIsError = false
                proxySaveFeedback = "저장됨"
                DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) {
                    if proxySaveFeedback == "저장됨" {
                        proxySaveFeedback = nil
                    }
                }
            case .failure(let err):
                proxySaveIsError = true
                proxySaveFeedback = err.message
            }
        }
    }

    private func syncAdvancedDrafts(force: Bool) {
        guard force || !advancedDirty else { return }
        splitSuffixesDraft = client.config.extra_split_suffixes.joined(separator: ", ")
        sinkholeIpsDraft = client.config.sinkhole_ips.joined(separator: ", ")
        advancedDirty = false
    }

    /// Last known extension state is meaningless once the daemon stopped answering.
    private var extLive: Bool { client.reachable && client.metrics.ext_connected }

    private var wireGuardExitStatus: (text: String, color: Color) {
        guard client.config.wireguard_exit_enabled else {
            return ("꺼짐", FreeDNSTheme.textSecondary)
        }
        switch client.metrics.wg_exit_state {
        case "up":
            if let secs = client.metrics.wg_last_handshake_secs_ago {
                return ("연결됨 · 핸드셰이크 \(secs)초 전", FreeDNSTheme.statusGreen)
            }
            return ("연결됨", FreeDNSTheme.statusGreen)
        case "connecting":
            return ("연결 중…", FreeDNSTheme.statusAmber)
        case "error":
            let err = client.metrics.wg_exit_error.trimmingCharacters(in: .whitespacesAndNewlines)
            return (err.isEmpty ? "오류" : "오류: \(err)", FreeDNSTheme.statusRed)
        default:
            return ("꺼짐", FreeDNSTheme.textSecondary)
        }
    }

    private func wireGuardExitRow() -> some View {
        let status = wireGuardExitStatus
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("WireGuard 출구")
                        .font(FreeDNSTheme.suitMedium(13))
                    Text(status.text)
                        .font(FreeDNSTheme.suitRegular(11))
                        .foregroundColor(status.color)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .help(status.text)
                }
                Spacer(minLength: 8)
                Toggle(
                    "WireGuard 출구",
                    isOn: Binding(
                        get: { client.config.wireguard_exit_enabled },
                        set: { val in
                            var next = client.config
                            next.wireguard_exit_enabled = val
                            client.saveConfig(next)
                        }
                    )
                )
                .labelsHidden()
                .toggleStyle(.switch)
                .tint(FreeDNSTheme.accent)
                .disabled(!client.hasWireGuardExitConfig && !client.config.wireguard_exit_enabled)
                .help(
                    client.hasWireGuardExitConfig
                        ? "WireGuard 출구 사용"
                        : "설정 파일을 먼저 가져오세요"
                )
            }

            Text("IP 차단·451로 막힌 사이트만 이 출구로 보냅니다. 나머지는 직접 연결.")
                .font(FreeDNSTheme.suitRegular(11))
                .foregroundColor(FreeDNSTheme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)

            HStack(spacing: 8) {
                Button("설정 파일 가져오기…") {
                    client.importWireGuardExitConfig()
                }
                .buttonStyle(SecondaryPillButtonStyle(compact: true))
                Spacer(minLength: 4)
            }

            if !client.hasWireGuardExitConfig {
                Text("설정 파일이 없습니다. Proton VPN 등에서 받은 .conf를 가져오세요.")
                    .font(FreeDNSTheme.suitRegular(11))
                    .foregroundColor(FreeDNSTheme.statusAmber)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let msg = client.wireGuardImportFeedback {
                Text(msg)
                    .font(FreeDNSTheme.suitMedium(11.5))
                    .foregroundColor(
                        client.wireGuardImportIsError ? FreeDNSTheme.statusRed : FreeDNSTheme.statusGreen
                    )
                    .fixedSize(horizontal: false, vertical: true)
                    .help(msg)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    private func applyAdvancedNetworkSettings() {
        let suffixes: [String]
        switch DomainSuffixes.normalize(splitSuffixesDraft) {
        case .success(let normalized):
            suffixes = normalized
        case .failure(let error):
            advancedFeedbackIsError = true
            advancedFeedback = "도메인 형식이 아닙니다: \(error.raw)"
            return
        }
        let ips = sinkholeIpsDraft
            .split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }

        for ip in ips where !isValidIPAddress(ip) {
            advancedFeedbackIsError = true
            advancedFeedback = "잘못된 IP 주소: \(ip)"
            return
        }

        var next = client.config
        next.extra_split_suffixes = suffixes
        next.sinkhole_ips = ips
        advancedFeedback = nil
        client.saveConfig(next, notifyUser: false) { result in
            switch result {
            case .success:
                advancedDirty = false
                advancedFeedbackIsError = false
                advancedFeedback = "적용됨"
                DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) {
                    if advancedFeedback == "적용됨" {
                        advancedFeedback = nil
                    }
                }
            case .failure(let err):
                advancedFeedbackIsError = true
                advancedFeedback = err.message
            }
        }
    }
}

// MARK: - Controls

private struct FloatingGlassIconButton: View {
    let systemName: String
    let accessibilityLabel: String
    let action: () -> Void
    @Environment(\.colorScheme) private var colorScheme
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
                        Circle().fill(
                            colorScheme == .dark
                                ? Color.white.opacity(isHovered ? 0.24 : 0.12)
                                : Color.white.opacity(isHovered ? 0.65 : 0.42)
                        )
                    }
                )
                .overlay(
                    Circle().strokeBorder(
                        LinearGradient(
                            colors: [
                                colorScheme == .dark
                                    ? Color.white.opacity(isHovered ? 0.65 : 0.45)
                                    : Color.black.opacity(isHovered ? 0.18 : 0.10),
                                Color.white.opacity(0.14),
                            ],
                            startPoint: .topLeading,
                            endPoint: .bottomTrailing
                        ),
                        lineWidth: 0.9
                    )
                )
                .shadow(color: Color.black.opacity(colorScheme == .dark ? 0.18 : 0.10), radius: 8, x: 0, y: 3)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(accessibilityLabel))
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
    let reachable: Bool
    let isReconnecting: Bool
    let art: RefractedGlassArt
    let action: () -> Void

    @State private var isHovered = false
    @FocusState private var isFocused: Bool

    private var helpText: String {
        if !reachable {
            return "데몬에 다시 연결"
        }
        return isOn ? "연결 해제" : "연결"
    }

    private var iconColor: Color {
        switch state {
        case .connected:
            return FreeDNSTheme.accent
        case .extensionDisconnected, .connecting:
            return FreeDNSTheme.statusAmber
        case .error:
            return FreeDNSTheme.statusRed
        case .off:
            return FreeDNSTheme.textPrimary.opacity(0.52)
        }
    }

    private var rimColors: [Color] {
        switch state {
        case .connected:
            return [
                FreeDNSTheme.accent.opacity(art.dark ? 0.60 : 0.45),
                FreeDNSTheme.tealGlow.opacity(0.28),
                FreeDNSTheme.accent.opacity(art.dark ? 0.46 : 0.34),
            ]
        case .extensionDisconnected, .connecting:
            return [
                FreeDNSTheme.statusAmber.opacity(art.dark ? 0.72 : 0.62),
                FreeDNSTheme.statusAmber.opacity(0.26),
                FreeDNSTheme.statusAmber.opacity(art.dark ? 0.52 : 0.44),
            ]
        case .error:
            return [
                FreeDNSTheme.statusRed.opacity(art.dark ? 0.75 : 0.65),
                FreeDNSTheme.statusRed.opacity(0.28),
                FreeDNSTheme.statusRed.opacity(art.dark ? 0.55 : 0.45),
            ]
        case .off:
            return isHovered
                ? [Color.primary.opacity(0.22), Color.primary.opacity(0.10)]
                : [Color.clear, Color.clear]
        }
    }

    private var rimWidth: CGFloat {
        switch state {
        case .off:
            return isHovered ? 1.2 : 0
        default:
            return isHovered ? 2.0 : 1.4
        }
    }

    var body: some View {
        Button(action: action) {
            ZStack {
                art.lens
                    .saturation(state == .off ? 0.72 : 1.0)
                    .opacity(state == .error ? 0.75 : 1.0)
                    .shadow(color: .black.opacity(art.dark ? 0.26 : 0.14), radius: 8, x: 0, y: 8)
                Circle()
                    .strokeBorder(
                        LinearGradient(
                            colors: rimColors,
                            startPoint: .topLeading,
                            endPoint: .bottomTrailing
                        ),
                        lineWidth: rimWidth
                    )
                if state == .connecting {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityHidden(true)
                } else {
                    LucideIcon(kind: art.isOn ? .link2 : .link2Off, size: 31, strokeWidth: 1.65)
                        .foregroundStyle(iconColor)
                }
            }
            .frame(width: 160, height: 160)
            .overlay(
                Circle()
                    .strokeBorder(FreeDNSTheme.accent, lineWidth: isFocused ? 2.0 : 0)
                    .padding(-3)
            )
            .scaleEffect(isHovered ? 1.015 : 1.0)
            .animation(.easeOut(duration: 0.16), value: isHovered)
            .contentShape(Circle())
        }
        .buttonStyle(OrbPressStyle())
        .focused($isFocused)
        .onHover { isHovered = $0 }
        .disabled(!reachable && isReconnecting)
        .help(helpText)
        .accessibilityLabel(Text(helpText))
    }
}

private struct OrbPressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.965 : 1.0)
            .animation(.spring(response: 0.24, dampingFraction: 0.76), value: configuration.isPressed)
    }
}
