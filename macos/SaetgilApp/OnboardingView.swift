import AppKit
import SwiftUI

struct OnboardingModel {
    var browsers: [ChromiumBrowser]
    var defaultBrowserID: String?
    var selectedID: String?
    var status: ExtensionStatus
    /// The folder the browser loads the unpacked extension from, shown when it needs a reload.
    var extensionFolderPath: String? = nil
}

struct OnboardingActions {
    var select: (ChromiumBrowser) -> Void
    var openExtensionsPage: (ChromiumBrowser) -> Void
    var revealFolder: () -> Void
    var copyFolderPath: () -> Void
    var copyExtensionsURL: () -> Void
    var close: () -> Void
}

struct OnboardingView: View {
    static let width: CGFloat = 360

    let model: OnboardingModel
    let actions: OnboardingActions

    @State private var showHelp = false
    @State private var pathCopied = false

    /// The row that actions target: the picked one, then the system default, then the first row.
    private var selectedBrowser: ChromiumBrowser? {
        if let selectedID = model.selectedID,
           let picked = model.browsers.first(where: { $0.bundleID == selectedID }) {
            return picked
        }
        if let defaultBrowserID = model.defaultBrowserID,
           let preferred = model.browsers.first(where: { $0.bundleID == defaultBrowserID }) {
            return preferred
        }
        return model.browsers.first
    }

    private var visibleBrowsers: [ChromiumBrowser] {
        model.status == .disconnected ? model.browsers : Array([selectedBrowser].compactMap { $0 })
    }

    private var title: String {
        switch model.status {
        case .connected: return String(localized: "브라우저 확장 연결됨")
        case .reloadNeeded: return String(localized: "브라우저 확장 새로고침 필요")
        case .disconnected: return String(localized: "브라우저 확장 설치 필요")
        }
    }

    private var message: String {
        switch model.status {
        case .connected: return String(localized: "이제 샛길이 브라우저에서 동작합니다.")
        case .reloadNeeded: return String(localized: "업데이트된 확장을 브라우저가 아직 불러오지 않았습니다.")
        case .disconnected:
            return String(localized: "샛길을 쓰려면 브라우저에 확장을 설치해야 합니다. 설치하기 전까지는 샛길이 동작하지 않습니다.")
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            Image(nsImage: NSApp.applicationIconImage)
                .resizable()
                .interpolation(.high)
                .frame(width: 64, height: 64)
                .accessibilityHidden(true)

            Text(title)
                .font(.system(size: 15, weight: .bold))
                .padding(.top, 14)

            Text(message)
                .font(.system(size: 13))
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: 280)
                .padding(.top, 8)

            if model.browsers.isEmpty {
                noBrowserNotice
                    .padding(.top, 15)
            } else {
                browserCard
                    .padding(.top, 15)
                switch model.status {
                case .disconnected:
                    hint
                        .padding(.top, 16)
                case .reloadNeeded:
                    reloadHint
                        .padding(.top, 16)
                case .connected:
                    EmptyView()
                }
            }

            Spacer(minLength: 12)

            footer
                .padding(.top, 10)
        }
        .padding(.horizontal, 24)
        .padding(.top, 26)
        .padding(.bottom, 24)
        .frame(width: Self.width)
        .background(Color(nsColor: .windowBackgroundColor))
        .overlay(alignment: .topTrailing) {
            helpButton
                .padding(.top, 25)
                .padding(.trailing, 16)
        }
    }

    // MARK: - Reload

    private var reloadHint: some View {
        VStack(spacing: 12) {
            Text("확장 관리 페이지에서 샛길의 새로고침 버튼을 누르세요.")
                .font(.system(size: 13))
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity)
            if let path = model.extensionFolderPath {
                folderRow(path)
            }
        }
    }

    /// The unpacked extension folder as a card row, like the browser row above it. Dragging the
    /// icon and name drags the folder itself, so it can be dropped straight onto the extensions page.
    private func folderRow(_ path: String) -> some View {
        let url = URL(fileURLWithPath: path)
        return HStack(spacing: 12) {
            HStack(spacing: 12) {
                Image(nsImage: NSWorkspace.shared.icon(forFile: path))
                    .resizable()
                    .frame(width: 24, height: 24)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(url.lastPathComponent)
                        .font(.system(size: 13, weight: .semibold))
                    Text((url.deletingLastPathComponent().path as NSString).abbreviatingWithTildeInPath)
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
            }
            .overlay(FileURLDragSource(url: url, help: String(localized: "확장 관리 페이지로 끌어다 놓으세요")))
            Button { actions.revealFolder() } label: {
                Image(systemName: "folder")
                    .frame(width: 18)
            }
            .help(String(localized: "Finder에서 보기"))
            .accessibilityLabel(Text("Finder에서 보기"))
            Button {
                actions.copyFolderPath()
                pathCopied = true
                DispatchQueue.main.asyncAfter(deadline: .now() + 1.8) {
                    pathCopied = false
                }
            } label: {
                Image(systemName: pathCopied ? "checkmark" : "doc.on.doc")
                    .frame(width: 18)
            }
            .help(pathCopied ? String(localized: "복사됨") : String(localized: "경로 복사"))
            .accessibilityLabel(pathCopied ? Text("복사됨") : Text("경로 복사"))
        }
        .buttonStyle(.borderless)
        .font(.system(size: 14))
        .padding(.horizontal, 16)
        .padding(.vertical, 9)
        .frame(minHeight: 50)
        .background(
            RoundedRectangle(cornerRadius: 12)
                .fill(Color.primary.opacity(0.05))
        )
    }

    // MARK: - Help

    private var helpButton: some View {
        Button {
            showHelp.toggle()
        } label: {
            Image(systemName: "questionmark.circle.fill")
                .font(.system(size: 20))
                .foregroundStyle(.tertiary)
        }
        .buttonStyle(.plain)
        .help("도움말")
        .accessibilityLabel("도움말")
        .popover(isPresented: $showHelp, arrowEdge: .top) {
            VStack(alignment: .leading, spacing: 8) {
                Text("끌어다 놓기가 안 되나요?")
                    .font(.system(size: 13, weight: .semibold))
                Text("‘압축해제된 확장 프로그램 로드’를 누르고 파일 창에서 ⌘⇧G로 경로를 붙여넣으세요.")
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                HStack {
                    Spacer()
                    Button(pathCopied ? String(localized: "복사됨") : String(localized: "경로 복사")) {
                        actions.copyFolderPath()
                        pathCopied = true
                        DispatchQueue.main.asyncAfter(deadline: .now() + 1.8) {
                            pathCopied = false
                        }
                    }
                    .controlSize(.small)
                }
            }
            .padding(14)
            .frame(width: 250)
        }
    }

    // MARK: - Browsers

    private var browserCard: some View {
        VStack(spacing: 0) {
            ForEach(Array(visibleBrowsers.enumerated()), id: \.element.id) { index, browser in
                if index > 0 {
                    Divider()
                        .padding(.leading, 52)
                }
                browserRow(browser)
            }
        }
        .background(
            RoundedRectangle(cornerRadius: 12)
                .fill(Color.primary.opacity(0.05))
        )
        .clipShape(RoundedRectangle(cornerRadius: 12))
    }

    private func browserRow(_ browser: ChromiumBrowser) -> some View {
        let isDefault = browser.bundleID == model.defaultBrowserID
        let isSelected = browser.bundleID == selectedBrowser?.bundleID
        let row = HStack(spacing: 12) {
            browserIcon(browser)
                .frame(width: 24, height: 24)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(browser.name)
                    .font(.system(size: 13, weight: .semibold))
                if isDefault {
                    Text("기본 브라우저")
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                }
            }
            Spacer(minLength: 8)
            switch model.status {
            case .connected:
                HStack(spacing: 5) {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 15))
                        .accessibilityHidden(true)
                    Text("연결됨")
                        .font(.system(size: 13))
                }
                .foregroundStyle(.green)
            case .reloadNeeded:
                Text(ExtensionStatus.reloadNeeded.label)
                    .font(.system(size: 13))
                    .foregroundStyle(.orange)
            case .disconnected:
                Text("연결 안 됨")
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
                if isSelected && model.browsers.count > 1 {
                    Image(systemName: "checkmark")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(Color.accentColor)
                }
            }
        }
        .padding(.horizontal, 16)
        .frame(height: 50)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)

        return Group {
            if model.status != .disconnected {
                row
            } else {
                Button {
                    actions.select(browser)
                } label: {
                    row
                }
                .buttonStyle(.plain)
            }
        }
    }

    private func browserIcon(_ browser: ChromiumBrowser) -> some View {
        Group {
            if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: browser.bundleID) {
                Image(nsImage: NSWorkspace.shared.icon(forFile: url.path))
                    .resizable()
                    .interpolation(.high)
            } else {
                RoundedRectangle(cornerRadius: 5)
                    .fill(Color.secondary.opacity(0.18))
                    .overlay(
                        Image(systemName: "globe")
                            .font(.system(size: 12))
                            .foregroundStyle(.secondary)
                    )
            }
        }
    }

    private var noBrowserNotice: some View {
        VStack(spacing: 10) {
            Text("지원하는 Chromium 브라우저를 찾지 못했습니다.")
                .font(.system(size: 13))
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            Button("주소 복사") {
                actions.copyExtensionsURL()
            }
            .controlSize(.small)
        }
        .frame(maxWidth: .infinity)
    }

    // MARK: - Hint

    private var hint: some View {
        VStack(spacing: 12) {
            Text("확장 관리 페이지에서 개발자 모드를 켜고, 아래 폴더를 페이지로 끌어다 놓으세요.")
                .font(.system(size: 13))
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity)
            if let path = model.extensionFolderPath {
                folderRow(path)
            } else {
                Button("Finder에서 확장 폴더 보기") {
                    actions.revealFolder()
                }
                .buttonStyle(.plain)
                .font(.system(size: 13))
                .foregroundStyle(Color.accentColor)
            }
        }
    }

    // MARK: - Footer

    private var footer: some View {
        HStack(spacing: 12) {
            if model.status == .connected {
                Button {
                    actions.close()
                } label: {
                    Text("완료")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
            } else {
                Button {
                    actions.close()
                } label: {
                    Text("나중에")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                Button {
                    if let browser = selectedBrowser {
                        actions.openExtensionsPage(browser)
                    }
                } label: {
                    Text("확장 페이지 열기")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(selectedBrowser == nil)
            }
        }
        .controlSize(.extraLarge)
        .buttonBorderShape(.roundedRectangle)
    }
}

/// Drags the folder itself as a `public.file-url`. SwiftUI's `.onDrag` hands file URLs to the
/// drop target as a copy under ~/Library/Caches/com.apple.SwiftUI.Drag-*, so the browser would
/// load that throwaway copy instead of the folder the app keeps in sync (and lose it when the
/// cache is purged).
private struct FileURLDragSource: NSViewRepresentable {
    let url: URL
    let help: String

    func makeNSView(context: Context) -> DragView {
        let view = DragView()
        updateNSView(view, context: context)
        return view
    }

    func updateNSView(_ view: DragView, context: Context) {
        view.url = url
        view.toolTip = help
    }

    final class DragView: NSView, NSDraggingSource {
        var url: URL?
        private var mouseDownEvent: NSEvent?
        private static let dragThreshold: CGFloat = 3

        // The sheet must start a drag here instead of moving the window.
        override var mouseDownCanMoveWindow: Bool { false }

        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

        // A cursor rect, unlike push/pop, cannot outlive the view when the sheet closes mid-hover.
        override func resetCursorRects() {
            addCursorRect(bounds, cursor: .openHand)
        }

        override func mouseDown(with event: NSEvent) {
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
    }
}
