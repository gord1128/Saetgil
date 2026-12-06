import SwiftUI

// MARK: - Model and actions

struct SettingsModel: Equatable {
    var launchAtLogin: Bool
    var launchAtLoginBusy: Bool
    var extensionStatus: ExtensionStatus

    var autoRecover: Bool
    var server: ServerChoice
    var wireGuard: WireGuardServerLabel?
    var hasWireGuardConfig: Bool
    var wireGuardState: String
    var wireGuardError: String
    var wireGuardFeedback: String?
    var wireGuardFeedbackIsError: Bool

    var proxyURL: String
    var proxyUser: String
    var proxyPassword: String
    var proxyTesting: Bool
    var proxyResult: String?
    var proxyResultOK: Bool?

    var splitSuffixes: [String]
    var sinkholeIPs: [String]
    var advancedFeedback: String?
    var advancedFeedbackIsError: Bool

    var counts: RecoveryCounts
    var errorMessage: String?

    var currentVersion: String
    var updateState: UpdateState
    var appearance: AppAppearance = .system

    var recoveryLogEnabled: Bool = true
    var recoveryLogFeedback: String? = nil
    var recoveryLogFeedbackIsError: Bool = false
    var diagnosticsFeedback: String? = nil

    var vpnGateState: String = "off"
    var vpnGateServer: String = ""
    var vpnGateAcademic: Bool = false
    var vpnGateError: String = ""
    var vpnGateSelectedServer: String = ""
    var vpnGateServers: [VpnGateServerInfo] = []
    var vpnGateAcademicOnly: Bool = false
    var vpnGateRetrying: Bool = false
}

struct SettingsActions {
    var setLaunchAtLogin: (Bool) -> Void
    var showInstallGuide: () -> Void
    var revealExtensionFolder: () -> Void

    var setAutoRecover: (Bool) -> Void
    var chooseServer: (ServerChoice) -> Void
    var chooseVpnGateServer: (String) -> Void = { _ in }
    var setVpnGateAcademicOnly: (Bool) -> Void = { _ in }
    var retryVpnGate: () -> Void = {}
    var importWireGuard: () -> Void
    var testProxy: (String, String, String) -> Void
    var saveProxy: (String, String, String) -> Void

    var applyAdvanced: (String, String) -> Void
    var openRecoveryLog: () -> Void
    var resetSession: () -> Void
    var checkForUpdates: () -> Void
    var installUpdate: () -> Void
    /// Content grew (positive) or shrank (negative) by this many points inside the current tab.
    var resizeContent: (CGFloat) -> Void = { _ in }
    var setAppearance: (AppAppearance) -> Void = { _ in }
    var setRecoveryLogEnabled: (Bool) -> Void = { _ in }
    var clearRecoveryLog: () -> Void = {}
    var copyDiagnostics: () -> Void = {}
    var uninstall: () -> Void = {}
}

// MARK: - View

struct SettingsView: View {
    static let contentWidth: CGFloat = 480

    let tab: SettingsTab
    let model: SettingsModel
    let actions: SettingsActions

    @Environment(\.colorScheme) private var colorScheme
    @State private var proxyURLDraft: String
    @State private var proxyUserDraft: String
    @State private var proxyPasswordDraft: String

    init(tab: SettingsTab, model: SettingsModel, actions: SettingsActions) {
        self.tab = tab
        self.model = model
        self.actions = actions
        _proxyURLDraft = State(initialValue: model.proxyURL)
        _proxyUserDraft = State(initialValue: model.proxyUser)
        _proxyPasswordDraft = State(initialValue: model.proxyPassword)
    }

    var body: some View {
        VStack(spacing: 0) {
            content
            if let errorMessage = model.errorMessage {
                Text(errorMessage)
                    .font(.caption)
                    .foregroundStyle(Color.orange)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 20)
                    .padding(.top, 8)
                    .padding(.bottom, 12)
            }
        }
        .frame(width: Self.contentWidth)
        .background(SettingsPalette(colorScheme).background)
        .onChange(of: model) { old, new in
            if !proxyDirty(against: old) {
                proxyURLDraft = new.proxyURL
                proxyUserDraft = new.proxyUser
                proxyPasswordDraft = new.proxyPassword
            }
        }
    }

    private func proxyDirty(against baseline: SettingsModel) -> Bool {
        proxyURLDraft.trimmingCharacters(in: .whitespacesAndNewlines) != baseline.proxyURL
            || proxyUserDraft != baseline.proxyUser
            || proxyPasswordDraft != baseline.proxyPassword
    }

    @ViewBuilder
    private var content: some View {
        Group {
            switch tab {
            case .general: generalTab
            case .connection: connectionTab
            case .advanced: advancedTab
            case .history: historyTab
            }
        }
        // The window is sized per tab from a measurement; rows added or removed inside a tab
        // (list items, proxy fields, error lines) report the difference so the window follows.
        .onScrollGeometryChange(for: CGFloat.self) { geometry in
            geometry.contentSize.height + geometry.contentInsets.top + geometry.contentInsets.bottom
                - geometry.containerSize.height
        } action: { _, overflow in
            if abs(overflow) > 1 { actions.resizeContent(overflow) }
        }
    }

    // MARK: - 일반

    private var generalTab: some View {
        SettingsPage {
            SettingsSection {
                SettingsRow("로그인 시 열기") {
                    Toggle("로그인 시 열기", isOn: Binding(
                        get: { model.launchAtLogin },
                        set: { actions.setLaunchAtLogin($0) }
                    ))
                    .toggleStyle(.switch)
                    .labelsHidden()
                    .disabled(model.launchAtLoginBusy)
                }

                SettingsRow("화면 모드") {
                    Picker("화면 모드", selection: Binding(
                        get: { model.appearance },
                        set: { actions.setAppearance($0) }
                    )) {
                        ForEach(AppAppearance.allCases, id: \.self) { appearance in
                            Text(appearance.title).tag(appearance)
                        }
                    }
                    .pickerStyle(.menu)
                    .labelsHidden()
                    .fixedSize()
                }
            }

            SettingsSection {
                HStack(alignment: .center, spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("브라우저 확장")
                        Text("Aside, Chrome 등 Chromium 브라우저")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 12)
                    Text(model.extensionStatus.label)
                        .foregroundStyle(model.extensionStatus.isWarning ? Color.orange : Color.primary)
                    Button("설치 안내…") { actions.showInstallGuide() }
                        .controlSize(.small)
                }

                HStack {
                    Text("확장 폴더")
                    Spacer(minLength: 12)
                    Button("Finder에서 보기") { actions.revealExtensionFolder() }
                        .controlSize(.small)
                }
            }

            SettingsSection("업데이트") {
                HStack(spacing: 8) {
                    Text("버전 \(model.currentVersion)")
                    Spacer(minLength: 12)
                    updateStatusTrailing
                }

                if case .failed(let message) = model.updateState {
                    Text(message)
                        .font(.caption)
                        .foregroundStyle(Color.orange)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }

            SettingsSection {
                SettingsRow("샛길 제거", subtitle: "앱과 백그라운드 서비스, 브라우저 연결 파일을 지웁니다") {
                    Button("제거…") { actions.uninstall() }
                        .controlSize(.small)
                        .accessibilityLabel(Text("샛길 제거…"))
                }
            }
        }
    }

    @ViewBuilder
    private var updateStatusTrailing: some View {
        switch model.updateState {
        case .idle, .failed:
            Button("업데이트 확인") { actions.checkForUpdates() }
                .controlSize(.small)
        case .checking:
            Text("확인 중…")
                .foregroundStyle(.secondary)
            Button("업데이트 확인") { actions.checkForUpdates() }
                .controlSize(.small)
                .disabled(true)
        case .upToDate:
            Text("최신 상태입니다")
                .foregroundStyle(.secondary)
            Button("업데이트 확인") { actions.checkForUpdates() }
                .controlSize(.small)
        case .available(let candidate):
            Text("새 버전 \(candidate.version.string)")
                .foregroundStyle(.secondary)
            Button("지금 업데이트") { actions.installUpdate() }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
        case .downloading(let progress):
            if let progress {
                ProgressView(value: progress)
                    .progressViewStyle(.linear)
                    .controlSize(.small)
                    .frame(width: 120)
            } else {
                ProgressView()
                    .progressViewStyle(.linear)
                    .controlSize(.small)
                    .frame(width: 120)
            }
            Text("내려받는 중…")
                .foregroundStyle(.secondary)
        case .verifying:
            Text("확인 중…")
                .foregroundStyle(.secondary)
        case .installing:
            Text("업데이트 중…")
                .foregroundStyle(.secondary)
        }
    }

    // MARK: - 연결

    private var connectionTab: some View {
        SettingsPage {
            SettingsSection {
                SettingsRow("자동 복구", subtitle: "DNS 오염·SNI 차단을 감지하면 우회") {
                    Toggle("자동 복구", isOn: Binding(
                        get: { model.autoRecover },
                        set: { actions.setAutoRecover($0) }
                    ))
                    .toggleStyle(.switch)
                    .labelsHidden()
                }
            }

            SettingsSection {
                SettingsRow("서버", subtitle: "IP 차단·451로 막힌 사이트에만 사용") {
                    Picker("서버", selection: Binding(
                        get: { model.server },
                        set: { actions.chooseServer($0) }
                    )) {
                        ForEach(ServerChoice.allCases, id: \.self) { choice in
                            Text(choice.title).tag(choice)
                        }
                    }
                    .pickerStyle(.menu)
                    .labelsHidden()
                    .fixedSize()
                }

                if model.server == .wireGuard || (model.server == .off && !model.hasWireGuardConfig) {
                    HStack(spacing: 8) {
                        Text("WireGuard 구성")
                        Spacer(minLength: 12)
                        Text(wireGuardRowText)
                            .lineLimit(1)
                        Button("가져오기…") { actions.importWireGuard() }
                            .controlSize(.small)
                    }
                    if !model.wireGuardError.isEmpty {
                        Text(model.wireGuardError)
                            .font(.caption)
                            .foregroundStyle(Color.orange)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }

                if model.server == .vpnGate {
                    HStack(spacing: 8) {
                        Text("VPN Gate")
                        Spacer(minLength: 12)
                        Text(vpnGateRowText)
                            .foregroundStyle(model.vpnGateState == "error" ? Color.orange : Color.primary)
                            .lineLimit(1)
                    }
                    if !model.vpnGateError.isEmpty {
                        Text(model.vpnGateError)
                            .font(.caption)
                            .foregroundStyle(Color.orange)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        SettingsRow("VPN Gate 서버") {
                            Picker(selection: Binding(
                                get: { model.vpnGateSelectedServer },
                                set: { actions.chooseVpnGateServer($0) }
                            )) {
                                ForEach(vpnGateServerOptions) { option in
                                    Text(option.label).tag(option.value)
                                }
                            } label: {
                                Text("VPN Gate 서버")
                            } currentValueLabel: {
                                Text(vpnGateServerOptions.first { $0.value == model.vpnGateSelectedServer }?.shortLabel ?? "")
                            }
                            .pickerStyle(.menu)
                            .labelsHidden()
                            .fixedSize(horizontal: false, vertical: true)
                        }
                        if let fallback = vpnGateFallbackNotice {
                            HStack(alignment: .center, spacing: 8) {
                                Text(fallback)
                                    .font(.caption)
                                    .foregroundStyle(Color.orange)
                                    .fixedSize(horizontal: false, vertical: true)
                                Spacer(minLength: 8)
                                if vpnGateCanRetry {
                                    Button("다시 시도") { actions.retryVpnGate() }
                                        .controlSize(.small)
                                        .fixedSize()
                                        .disabled(model.vpnGateRetrying)
                                }
                            }
                        }
                    }
                    SettingsRow("대학 서버만") {
                        Toggle("대학 서버만", isOn: Binding(
                            get: { model.vpnGateAcademicOnly },
                            set: { actions.setVpnGateAcademicOnly($0) }
                        ))
                        .toggleStyle(.switch)
                        .labelsHidden()
                    }
                }

                if model.server == .proxy {
                    HStack(spacing: 12) {
                        Text("서버 주소")
                        Spacer(minLength: 12)
                        TextField("", text: $proxyURLDraft, prompt: Text("https://example.com:8080"))
                            .labelsHidden()
                            .textFieldStyle(.roundedBorder)
                            .multilineTextAlignment(.leading)
                            .frame(width: 240)
                            .accessibilityLabel(Text("서버 주소"))
                    }
                    HStack(spacing: 12) {
                        Text("사용자 이름")
                        Spacer(minLength: 12)
                        TextField("", text: $proxyUserDraft)
                            .labelsHidden()
                            .textFieldStyle(.roundedBorder)
                            .multilineTextAlignment(.leading)
                            .frame(width: 240)
                            .accessibilityLabel(Text("사용자 이름"))
                    }
                    HStack(spacing: 12) {
                        Text("암호")
                        Spacer(minLength: 12)
                        SecureField("", text: $proxyPasswordDraft)
                            .labelsHidden()
                            .textFieldStyle(.roundedBorder)
                            .frame(width: 240)
                            .accessibilityLabel(Text("암호"))
                    }
                    HStack(spacing: 8) {
                        Spacer(minLength: 12)
                        Button(model.proxyTesting ? String(localized: "확인 중…") : String(localized: "연결 테스트")) {
                            actions.testProxy(proxyURLDraft, proxyUserDraft, proxyPasswordDraft)
                        }
                        .disabled(model.proxyTesting)
                        Button("저장") {
                            actions.saveProxy(proxyURLDraft, proxyUserDraft, proxyPasswordDraft)
                        }
                        .buttonStyle(.borderedProminent)
                    }
                }
            } footer: {
                if model.server == .wireGuard || (model.server == .off && !model.hasWireGuardConfig),
                   let feedback = model.wireGuardFeedback {
                    Text(feedback)
                        .foregroundStyle(model.wireGuardFeedbackIsError ? Color.orange : Color.green)
                }
                if model.server == .proxy, let result = model.proxyResult {
                    Text(result)
                        .foregroundStyle(proxyResultColor)
                }
            }
        }
    }

    private var wireGuardRowText: String {
        guard model.hasWireGuardConfig, let name = model.wireGuard?.name else { return String(localized: "구성 없음") }
        return "\(name) · \(wireGuardStateText)"
    }

    private var wireGuardStateText: String {
        switch model.wireGuardState {
        case "up": return String(localized: "연결됨")
        case "connecting": return String(localized: "연결 중…")
        case "error": return String(localized: "오류")
        default: return String(localized: "끔")
        }
    }

    private var vpnGateRowText: String {
        switch model.vpnGateState {
        case "up":
            let location = VpnGateLabel(academic: model.vpnGateAcademic).locationLabel
            return model.vpnGateServer.isEmpty ? location : "\(location) · \(model.vpnGateServer)"
        case "connecting":
            return String(localized: "연결 중…")
        case "error":
            return String(localized: "오류")
        default:
            return String(localized: "끔")
        }
    }

    private var vpnGateServerOptions: [VpnGateServerPicker.Option] {
        VpnGateServerPicker.options(
            servers: model.vpnGateServers,
            selectedHost: model.vpnGateSelectedServer,
            connectedHost: model.vpnGateServer,
            state: model.vpnGateState,
            academicOnly: model.vpnGateAcademicOnly
        )
    }

    private var vpnGateFallbackNotice: String? {
        VpnGateServerPicker.fallbackNotice(
            selectedHost: model.vpnGateSelectedServer,
            connectedHost: model.vpnGateServer,
            state: model.vpnGateState
        )
    }

    private var vpnGateCanRetry: Bool {
        VpnGateServerPicker.canRetry(
            selectedHost: model.vpnGateSelectedServer,
            servers: model.vpnGateServers,
            academicOnly: model.vpnGateAcademicOnly
        )
    }

    private var proxyResultColor: Color {
        switch model.proxyResultOK {
        case true?: return .green
        case false?: return .orange
        case nil: return .secondary
        }
    }

    // MARK: - 고급

    private var advancedTab: some View {
        SettingsPage {
            SettingsSection("제외된 도메인", insetRows: false) {
                StringListEditor(title: String(localized: "제외된 도메인"), items: model.splitSuffixes) { next in
                    actions.applyAdvanced(next.joined(separator: ", "), model.sinkholeIPs.joined(separator: ", "))
                }
            }
            SettingsSection("차단 IP", insetRows: false) {
                StringListEditor(title: String(localized: "차단 IP"), items: model.sinkholeIPs) { next in
                    actions.applyAdvanced(model.splitSuffixes.joined(separator: ", "), next.joined(separator: ", "))
                }
            } footer: {
                if let feedback = model.advancedFeedback {
                    Text(feedback)
                        .font(.caption)
                        .foregroundStyle(model.advancedFeedbackIsError ? Color.orange : Color.green)
                }
            }
        }
    }

    // MARK: - 기록

    private var historyTab: some View {
        SettingsPage {
            SettingsSection("이번 세션") {
                countRow("합계", model.counts.total)
                countRow("DoH 복구", model.counts.doh)
                countRow("로컬 우회", model.counts.local)
                countRow("서버 경유 복구", model.counts.server)
            } footer: {
                Button("세션 초기화") { actions.resetSession() }
            }

            SettingsSection("복구 기록") {
                SettingsRow("복구 기록 남기기", subtitle: "복구한 사이트 주소와 시각을 이 Mac에만 저장") {
                    Toggle("복구 기록 남기기", isOn: Binding(
                        get: { model.recoveryLogEnabled },
                        set: { actions.setRecoveryLogEnabled($0) }
                    ))
                    .toggleStyle(.switch)
                    .labelsHidden()
                }
            } footer: {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        Button("복구 기록 열기…") { actions.openRecoveryLog() }
                        Button("기록 지우기") { actions.clearRecoveryLog() }
                    }
                    if let feedback = model.recoveryLogFeedback {
                        Text(feedback)
                            .font(.caption)
                            .foregroundStyle(model.recoveryLogFeedbackIsError ? Color.orange : Color.green)
                    }
                }
            }

            SettingsSection {
                SettingsRow("진단 정보", subtitle: "버전과 상태, 횟수만 복사합니다. 사이트 주소와 키, 암호는 넣지 않습니다") {
                    Button("복사") { actions.copyDiagnostics() }
                        .controlSize(.small)
                        .accessibilityLabel(Text("진단 정보 복사"))
                }
            } footer: {
                if let feedback = model.diagnosticsFeedback {
                    Text(feedback)
                        .font(.caption)
                        .foregroundStyle(Color.green)
                }
            }
        }
    }

    private func countRow(_ title: LocalizedStringKey, _ value: UInt64) -> some View {
        HStack {
            Text(title)
            Spacer(minLength: 12)
            Text(String(localized: "\(Int(clamping: value))건"))
                .foregroundStyle(.secondary)
        }
    }
}

// MARK: - Grouped layout

/// macOS 27's grouped Form draws translucent cards that barely stand apart from the window in
/// light mode (#F7F7F7 on #FFFFFF) and has no API to change them, so the settings pages draw
/// their own: opaque cards with a border on a tinted page. Controls inside stay system controls.
private struct SettingsPalette {
    let background: Color
    let card: Color
    let border: Color
    let divider: Color

    init(_ scheme: ColorScheme) {
        let dark = scheme == .dark
        let ink = dark ? Color.white : Color.black
        background = Color(white: dark ? 0.11 : 0.91)
        card = dark ? Color(white: 0.17) : .white
        border = ink.opacity(0.16)
        divider = ink.opacity(0.14)
    }
}

private struct SettingsPage<Content: View>: View {
    @ViewBuilder var content: Content
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                content
            }
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(SettingsPalette(colorScheme).background)
    }
}

/// One card. Each top-level view inside is a row; rows get a separator line between them.
private struct SettingsSection<Content: View, Footer: View>: View {
    private let title: LocalizedStringKey?
    private let insetRows: Bool
    private let content: Content
    private let footer: Footer
    @Environment(\.colorScheme) private var colorScheme

    private static var radius: CGFloat { 12 }

    init(
        _ title: LocalizedStringKey? = nil,
        insetRows: Bool = true,
        @ViewBuilder content: () -> Content,
        @ViewBuilder footer: () -> Footer = { EmptyView() }
    ) {
        self.title = title
        self.insetRows = insetRows
        self.content = content()
        self.footer = footer()
    }

    var body: some View {
        let palette = SettingsPalette(colorScheme)
        let shape = RoundedRectangle(cornerRadius: Self.radius)
        VStack(alignment: .leading, spacing: 6) {
            if let title {
                Text(title)
                    .font(.headline)
                    .padding(.horizontal, 12)
                    .padding(.top, 6)
                    .accessibilityAddTraits(.isHeader)
            }
            VStack(spacing: 0) {
                Group(subviews: content) { rows in
                    ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                        if index > 0 {
                            Rectangle()
                                .fill(palette.divider)
                                .frame(height: 1)
                                .padding(.horizontal, insetRows ? 12 : 0)
                        }
                        if insetRows {
                            row
                                .frame(maxWidth: .infinity, minHeight: 22, alignment: .leading)
                                .padding(.vertical, 8)
                                .padding(.horizontal, 12)
                        } else {
                            row.frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
            }
            .background(shape.fill(palette.card))
            .clipShape(shape)
            .overlay(shape.strokeBorder(palette.border, lineWidth: 1))
            footer
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 12)
        }
    }
}

/// A title (and optional subtitle) with a control at the trailing edge. VoiceOver reads the
/// control's own label, so the visible title is hidden from it and the subtitle becomes a hint.
private struct SettingsRow<Control: View>: View {
    private let title: LocalizedStringKey
    private let subtitle: LocalizedStringKey?
    private let control: Control

    init(_ title: LocalizedStringKey, subtitle: LocalizedStringKey? = nil, @ViewBuilder control: () -> Control) {
        self.title = title
        self.subtitle = subtitle
        self.control = control()
    }

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                if let subtitle {
                    Text(subtitle)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
            }
            .layoutPriority(1)
            .accessibilityHidden(true)
            Spacer(minLength: 12)
            if let subtitle {
                control.accessibilityHint(Text(subtitle))
            } else {
                control
            }
        }
    }
}

/// One editable list in the style of System Settings: a bordered table with + / − below it.
/// Each change is saved right away through `save`; the rows always show what is saved.
private struct StringListEditor: View {
    let title: String
    let items: [String]
    let save: ([String]) -> Void

    @State private var selection: String?
    @State private var isAdding = false
    @State private var draft = ""
    @FocusState private var draftFocused: Bool

    private static let rowHeight: CGFloat = 24

    private var rowCount: Int { items.count + (isAdding ? 1 : 0) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if rowCount > 0 {
                List(selection: $selection) {
                    ForEach(items, id: \.self) { item in
                        Text(item).tag(item)
                    }
                    if isAdding {
                        TextField(title, text: $draft)
                            .labelsHidden()
                            .textFieldStyle(.plain)
                            .focused($draftFocused)
                            .onSubmit(commit)
                            .onExitCommand(perform: cancel)
                    }
                }
                .listStyle(.plain)
                .alternatingRowBackgrounds()
                .scrollContentBackground(.hidden)
                .scrollDisabled(true)
                .frame(height: CGFloat(rowCount) * Self.rowHeight)

                Divider()
            }

            HStack(spacing: 0) {
                Button(action: startAdding) {
                    Image(systemName: "plus").frame(width: 24, height: 22)
                }
                .accessibilityLabel(Text("\(title) 추가"))
                Divider().frame(height: 14)
                Button(action: removeSelected) {
                    Image(systemName: "minus").frame(width: 24, height: 22)
                }
                .disabled(selection == nil)
                .accessibilityLabel(Text("\(title) 제거"))
            }
            .buttonStyle(.borderless)
            .padding(.horizontal, 6)
            .padding(.vertical, 3)
        }
        .onChange(of: items) { _, new in
            if let selected = selection, !new.contains(selected) { selection = nil }
        }
        .onChange(of: draftFocused) { _, focused in
            if !focused && isAdding { commit() }
        }
    }

    private func startAdding() {
        selection = nil
        draft = ""
        isAdding = true
        DispatchQueue.main.async { draftFocused = true }
    }

    private func commit() {
        let value = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        isAdding = false
        draft = ""
        if !value.isEmpty, !items.contains(value) {
            save(items + [value])
        }
    }

    private func cancel() {
        isAdding = false
        draft = ""
    }

    private func removeSelected() {
        guard let selected = selection else { return }
        selection = nil
        save(items.filter { $0 != selected })
    }
}
