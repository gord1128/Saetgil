import AppKit
import SwiftUI

struct OnboardingView: View {
    static let windowSize = CGSize(width: 400, height: 470)

    @ObservedObject var client: DaemonClient
    var onComplete: () -> Void

    @State private var step = 1
    @State private var openedPage = false
    @State private var pathCopied = false
    @State private var urlCopied = false
    @State private var selectedBrowserBundleID: String? = nil
    @State private var showManualHelp = false

    private var connected: Bool { client.metrics.ext_connected }

    private var installedBrowsers: [ChromiumBrowser] { client.installedBrowsers }

    /// The picked browser, or the chooser's preference while the user has not picked one.
    private var chosenBrowser: ChromiumBrowser? {
        if let selectedBrowserBundleID,
           let selected = installedBrowsers.first(where: { $0.bundleID == selectedBrowserBundleID }) {
            return selected
        }
        return client.preferredBrowser
    }

    private var chosenBrowserName: String { chosenBrowser?.name ?? "브라우저" }

    private var browserSelection: Binding<String> {
        Binding(
            get: { chosenBrowser?.bundleID ?? installedBrowsers.first?.bundleID ?? "" },
            set: { selectedBrowserBundleID = $0 }
        )
    }

    var body: some View {
        ZStack(alignment: .top) {
            LuminousGlassBackground(isOn: true)

            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 5) {
                    Capsule()
                        .fill(step == 1 ? FreeDNSTheme.accent : Color.primary.opacity(0.20))
                        .frame(width: step == 1 ? 18 : 6, height: 4)
                    Capsule()
                        .fill(step == 2 ? FreeDNSTheme.accent : Color.primary.opacity(0.20))
                        .frame(width: step == 2 ? 18 : 6, height: 4)
                }
                .animation(.easeInOut(duration: 0.2), value: step)
                .padding(.top, 40)

                if step == 1 {
                    connectStep
                } else {
                    readyStep
                }

                Spacer(minLength: 0)

                footer
            }
            .padding(.horizontal, 22)
            .padding(.bottom, 20)
        }
        .frame(width: Self.windowSize.width, height: Self.windowSize.height)
        .foregroundColor(FreeDNSTheme.textPrimary)
        .onAppear(perform: reset)
        .onChange(of: client.onboardingSessionID) { reset() }
        .onChange(of: connected) { _, isConnected in
            guard isConnected, step == 1 else { return }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.9) {
                if client.metrics.ext_connected && step == 1 {
                    step = 2
                }
            }
        }
    }

    // MARK: - Step 1: connect extension

    private var connectStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .top) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("브라우저에 확장 추가")
                        .font(FreeDNSTheme.suitSemiBold(18))
                    Text("처음 한 번만 하면 됩니다.")
                        .font(FreeDNSTheme.suitRegular(12))
                        .foregroundColor(FreeDNSTheme.textSecondary)
                }
                Spacer(minLength: 10)
                if installedBrowsers.count > 1 {
                    Picker("브라우저", selection: browserSelection) {
                        ForEach(installedBrowsers) { browser in
                            Text(browser.name).tag(browser.bundleID)
                        }
                    }
                    .labelsHidden()
                    .pickerStyle(.menu)
                    .frame(width: 134)
                }
            }

            if installedBrowsers.isEmpty {
                noSupportedBrowser
            } else {
                GlassPanel(tier: .primary, cornerRadius: 16) {
                    stepRow(1, done: openedPage || connected,
                            title: "확장 관리 페이지 열기",
                            detail: "\(chosenBrowserName)에서 바로 열립니다") {
                        Button("열기") {
                            if let browser = chosenBrowser {
                                client.openExtensionsPage(in: browser)
                            } else {
                                client.copyExtensionsURL()
                            }
                            openedPage = true
                        }
                        .buttonStyle(SecondaryPillButtonStyle(compact: true))
                    }

                    HairlineDivider(inset: 50)

                    stepRow(2, done: connected,
                            title: "개발자 모드 켜기",
                            detail: "페이지 오른쪽 위 스위치") {
                        EmptyView()
                    }

                    HairlineDivider(inset: 50)

                    stepRow(3, done: connected,
                            title: "폴더를 페이지로 끌어다 놓기",
                            detail: "오른쪽 폴더를 \(chosenBrowserName) 창에 드롭") {
                        ExtensionDragTile(folderURL: client.resolvedExtensionFolderURL())
                    }
                }

                connectionStatus

                manualFallback
            }
        }
    }

    /// Shown when no supported Chromium browser is installed: point at the extension page
    /// address instead of an "open" action that cannot work.
    private var noSupportedBrowser: some View {
        GlassPanel(tier: .primary, cornerRadius: 16) {
            VStack(alignment: .leading, spacing: 8) {
                Text("지원하는 Chromium 브라우저를 찾지 못했습니다.")
                    .font(FreeDNSTheme.suitMedium(12.5))
                Text("확장 관리 페이지 주소를 복사해 브라우저 주소창에 붙여넣으세요.")
                    .font(FreeDNSTheme.suitRegular(11))
                    .foregroundColor(FreeDNSTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                HStack {
                    Spacer()
                    Button(urlCopied ? "복사됨" : "주소 복사") {
                        client.copyExtensionsURL()
                        urlCopied = true
                        DispatchQueue.main.asyncAfter(deadline: .now() + 1.8) {
                            urlCopied = false
                        }
                    }
                    .buttonStyle(SecondaryPillButtonStyle(compact: true))
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
        }
    }

    private var connectionStatus: some View {
        HStack(spacing: 8) {
            StatusDot(
                color: connected ? FreeDNSTheme.statusGreen : FreeDNSTheme.statusAmber,
                size: 6,
                activeHalo: true
            )
            Text(connected ? "브라우저 확장 연결됨" : "확장이 추가되면 자동으로 넘어갑니다")
                .font(FreeDNSTheme.suitMedium(12))
                .foregroundColor(connected ? FreeDNSTheme.statusGreen : FreeDNSTheme.textSecondary)
            Spacer()
        }
        .padding(.horizontal, 4)
        .animation(.easeInOut(duration: 0.2), value: connected)
    }

    private var manualFallback: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button {
                withAnimation(.easeInOut(duration: 0.18)) { showManualHelp.toggle() }
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: showManualHelp ? "chevron.down" : "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                    Text("끌어다 놓기가 안 되나요?")
                        .font(FreeDNSTheme.suitRegular(11.5))
                }
                .foregroundColor(FreeDNSTheme.textSecondary)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if showManualHelp {
                HStack(alignment: .center, spacing: 8) {
                    Text("‘압축해제된 확장 프로그램 로드’를 누르고 파일 창에서 ⌘⇧G로 경로를 붙여넣으세요.")
                        .font(FreeDNSTheme.suitRegular(11))
                        .foregroundColor(FreeDNSTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    Button(pathCopied ? "복사됨" : "경로 복사") {
                        if client.copyExtensionFolderPath() {
                            pathCopied = true
                            DispatchQueue.main.asyncAfter(deadline: .now() + 1.8) {
                                pathCopied = false
                            }
                        }
                    }
                    .buttonStyle(SecondaryPillButtonStyle(compact: true))
                }
                .padding(.leading, 13)
                .transition(.opacity)
            }
        }
        .padding(.horizontal, 4)
    }

    // MARK: - Step 2: ready

    private var readyStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("시작할 준비가 되었습니다")
                .font(FreeDNSTheme.suitSemiBold(18))

            GlassPanel(tier: .primary, cornerRadius: 16) {
                promiseRow("정상 사이트 직통")
                HairlineDivider(inset: 14)
                promiseRow("방문 기록·URL 비저장")
                HairlineDivider(inset: 14)
                promiseRow("다른 맥 앱 인터넷 영향 없음")
            }
        }
    }

    // MARK: - Footer

    private var footer: some View {
        HStack {
            if step == 1 {
                Button("나중에 하기") {
                    finishOnboarding()
                }
                .buttonStyle(.plain)
                .font(FreeDNSTheme.suitRegular(12))
                .foregroundColor(FreeDNSTheme.textSecondary)
            } else {
                Button("이전") {
                    step = 1
                }
                .buttonStyle(SecondaryPillButtonStyle())
            }
            Spacer()
            if step == 1 {
                Button("다음") {
                    step = 2
                }
                .buttonStyle(PrimaryPillButtonStyle())
                .keyboardShortcut(.defaultAction)
            } else {
                Button("시작하기") {
                    finishOnboarding()
                }
                .buttonStyle(PrimaryPillButtonStyle())
                .keyboardShortcut(.defaultAction)
            }
        }
    }

    // MARK: - Helpers

    private func reset() {
        step = 1
        openedPage = false
        pathCopied = false
        urlCopied = false
        selectedBrowserBundleID = client.preferredBrowser?.bundleID
        showManualHelp = false
    }

    private func finishOnboarding() {
        var next = client.config
        next.onboarding_done = true
        client.saveConfig(next)
        onComplete()
    }

    private func stepRow<Trailing: View>(
        _ number: Int,
        done: Bool,
        title: String,
        detail: String,
        @ViewBuilder trailing: () -> Trailing
    ) -> some View {
        HStack(spacing: 12) {
            StepBadge(number: number, done: done)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(FreeDNSTheme.suitMedium(13))
                Text(detail)
                    .font(FreeDNSTheme.suitRegular(11))
                    .foregroundColor(FreeDNSTheme.textSecondary)
            }
            Spacer(minLength: 6)
            trailing()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
    }

    private func promiseRow(_ title: String) -> some View {
        HStack(spacing: 10) {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 13.5))
                .foregroundColor(FreeDNSTheme.statusGreen)
            Text(title)
                .font(FreeDNSTheme.suitRegular(13))
            Spacer()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
    }
}

private struct StepBadge: View {
    let number: Int
    let done: Bool

    var body: some View {
        ZStack {
            Circle()
                .fill(done ? FreeDNSTheme.statusGreen : Color.primary.opacity(0.08))
            Circle()
                .strokeBorder(done ? Color.clear : Color.primary.opacity(0.14), lineWidth: 0.8)
            if done {
                Image(systemName: "checkmark")
                    .font(.system(size: 10, weight: .bold))
                    .foregroundColor(.white)
            } else {
                Text("\(number)")
                    .font(FreeDNSTheme.suitSemiBold(11.5).monospacedDigit())
                    .foregroundColor(FreeDNSTheme.textSecondary)
            }
        }
        .frame(width: 24, height: 24)
        .animation(.easeInOut(duration: 0.2), value: done)
    }
}

/// A Finder-style folder chip that can be dragged straight onto a supported browser's
/// extensions page (developer mode loads dropped folders as unpacked).
private struct ExtensionDragTile: View {
    let folderURL: URL?
    @State private var isHovered = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        HStack(spacing: 6) {
            if let folderURL {
                Image(nsImage: NSWorkspace.shared.icon(forFile: folderURL.path))
                    .resizable()
                    .frame(width: 22, height: 22)
            } else {
                Image(systemName: "folder.badge.questionmark")
                    .font(.system(size: 15))
            }
            Text("FreeDNS")
                .font(FreeDNSTheme.suitMedium(11.5))
        }
        .padding(.horizontal, 9)
        .padding(.vertical, 5)
        .background(shape.fill(Color.primary.opacity(isHovered ? 0.10 : 0.06)))
        .overlay(
            shape.strokeBorder(
                FreeDNSTheme.accent.opacity(isHovered ? 0.7 : 0.45),
                style: StrokeStyle(lineWidth: 1, dash: [3, 2.5])
            )
        )
        .contentShape(shape)
        // Hover and tooltip live in the AppKit drag view: it sits on top and receives the mouse.
        .overlay(FileURLDragSource(
            url: folderURL,
            help: folderURL?.path ?? "확장 폴더를 찾을 수 없습니다",
            onHover: { isHovered = $0 }
        ))
        .opacity(folderURL == nil ? 0.5 : 1)
    }
}

/// Drags the folder itself as a `public.file-url`. SwiftUI's `.onDrag` hands file URLs to the
/// drop target as a copy under ~/Library/Caches/com.apple.SwiftUI.Drag-*, so the browser would load
/// that throwaway copy instead of the folder the app keeps in sync.
private struct FileURLDragSource: NSViewRepresentable {
    let url: URL?
    let help: String
    let onHover: (Bool) -> Void

    func makeNSView(context: Context) -> DragView {
        let view = DragView()
        updateNSView(view, context: context)
        return view
    }

    func updateNSView(_ view: DragView, context: Context) {
        view.url = url
        view.toolTip = help
        view.onHover = onHover
    }

    final class DragView: NSView, NSDraggingSource {
        var url: URL?
        var onHover: (Bool) -> Void = { _ in }
        private var mouseDownEvent: NSEvent?
        private static let dragThreshold: CGFloat = 3

        // The onboarding window moves by its background; the tile must start a drag instead.
        override var mouseDownCanMoveWindow: Bool { url == nil }

        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { url != nil }

        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            trackingAreas.forEach(removeTrackingArea)
            addTrackingArea(NSTrackingArea(
                rect: .zero,
                options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
                owner: self
            ))
        }

        override func mouseEntered(with event: NSEvent) { onHover(true) }
        override func mouseExited(with event: NSEvent) { onHover(false) }

        override func mouseDown(with event: NSEvent) {
            guard url != nil else {
                super.mouseDown(with: event)
                return
            }
            mouseDownEvent = event
        }

        override func mouseUp(with event: NSEvent) {
            mouseDownEvent = nil
        }

        override func mouseDragged(with event: NSEvent) {
            guard let url, let down = mouseDownEvent else { return }
            let dx = event.locationInWindow.x - down.locationInWindow.x
            let dy = event.locationInWindow.y - down.locationInWindow.y
            guard hypot(dx, dy) >= Self.dragThreshold else { return }
            mouseDownEvent = nil
            let item = NSDraggingItem(pasteboardWriter: url as NSURL)
            let side = min(bounds.height, 32)
            let origin = convert(down.locationInWindow, from: nil)
            item.setDraggingFrame(
                NSRect(x: origin.x - side / 2, y: origin.y - side / 2, width: side, height: side),
                contents: NSWorkspace.shared.icon(forFile: url.path)
            )
            beginDraggingSession(with: [item], event: down, source: self)
        }

        func draggingSession(
            _ session: NSDraggingSession,
            sourceOperationMaskFor context: NSDraggingContext
        ) -> NSDragOperation {
            context == .outsideApplication ? [.copy, .link, .generic] : []
        }

        func draggingSession(
            _ session: NSDraggingSession,
            endedAt screenPoint: NSPoint,
            operation: NSDragOperation
        ) {
            // The pointer usually ends outside the tile; mouseExited is not delivered during a drag.
            onHover(false)
        }
    }
}
