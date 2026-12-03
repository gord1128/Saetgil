import AppKit
import SwiftUI

struct MainWindowState {
    var state: ConnectionState
    var isOn: Bool
    var toggleEnabled: Bool
    var server: ServerCardText
    var serverChoice: ServerChoice
    var wireGuardServer: WireGuardServerLabel? = nil
    var extensionStatus: ExtensionStatus
}

struct MainWindowView: View {
    static let windowSize = CGSize(width: 330, height: 296)

    let model: MainWindowState
    let onToggle: (Bool) -> Void
    let onChooseServer: (ServerChoice) -> Void
    let onOpenSettings: () -> Void
    let onConnectExtension: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            header
            Toggle("연결", isOn: Binding(get: { model.isOn }, set: { onToggle($0) }))
                .labelsHidden()
                .accessibilityLabel(Text("연결"))
                .toggleStyle(.switch)
                .controlSize(.large)
                .disabled(!model.toggleEnabled)
                .padding(.top, 31)
            statusLines
                .padding(.top, 9.5)
            Spacer(minLength: 0)
            VStack(spacing: 12) {
                serverCard
                extensionCard
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 12)
        }
        .frame(width: Self.windowSize.width, height: Self.windowSize.height)
        .background(Color(nsColor: .windowBackgroundColor))
        .ignoresSafeArea()
    }

    // MARK: - Title row

    private var header: some View {
        HStack(spacing: 8) {
            Image(nsImage: NSApp.applicationIconImage)
                .resizable()
                .interpolation(.high)
                .frame(width: 18, height: 18)
            Text("샛길")
                .font(.system(size: 13, weight: .semibold))
            Spacer(minLength: 8)
            Button(action: onOpenSettings) {
                Image(systemName: "gearshape")
                    .font(.system(size: 15))
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.plain)
            .help("설정")
            .accessibilityLabel("설정")
        }
        .padding(.leading, 78)
        .padding(.trailing, 14)
        .frame(height: 38)
    }

    // MARK: - Status

    private var statusLines: some View {
        let lines = StatusLines(model.state)
        return VStack(spacing: 1) {
            Text(lines.primary)
                .font(.system(size: 14))
            if !lines.secondary.isEmpty {
                Text(lines.secondary)
                    .font(.system(size: 14, weight: .medium))
            }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
    }

    // MARK: - Cards

    private var serverCard: some View {
        Menu {
            ForEach(ServerChoice.allCases, id: \.self) { choice in
                Toggle(isOn: Binding(
                    get: { choice == model.serverChoice },
                    set: { isOn in if isOn { onChooseServer(choice) } }
                )) {
                    Text(choice.menuTitle(wireGuard: model.wireGuardServer))
                }
            }
        } label: {
            cardLabel(
                icon: "globe.asia.australia",
                title: model.server.title,
                subtitle: model.server.subtitle,
                warning: model.server.isWarning
            ) {
                Image(systemName: "chevron.down")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(.secondary)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text("서버: \(model.server.title), \(model.server.subtitle)"))
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
    }

    private var extensionCard: some View {
        cardLabel(
            icon: "puzzlepiece.extension",
            title: String(localized: "브라우저 확장"),
            subtitle: model.extensionStatus.label,
            warning: model.extensionStatus.isWarning
        ) {
            switch model.extensionStatus {
            case .disconnected:
                Button("연결…") { onConnectExtension() }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
            case .reloadNeeded:
                Button("새로고침…") { onConnectExtension() }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
            case .connected:
                EmptyView()
            }
        }
    }

    private func cardLabel<Trailing: View>(
        icon: String,
        title: String,
        subtitle: String,
        warning: Bool,
        @ViewBuilder trailing: () -> Trailing
    ) -> some View {
        HStack(spacing: 14) {
            Image(systemName: icon)
                .font(.system(size: 17))
                .foregroundStyle(.secondary)
                .frame(width: 18)
            VStack(alignment: .leading, spacing: 1) {
                Text(title)
                    .font(.system(size: 13, weight: .semibold))
                Text(subtitle)
                    .font(.system(size: 12))
                    .foregroundStyle(warning ? Color.orange : Color.secondary)
            }
            Spacer(minLength: 8)
            trailing()
        }
        .padding(.leading, 14)
        .padding(.trailing, 12)
        .frame(height: 50)
        .background(
            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(Color(nsColor: .separatorColor))
        )
        .contentShape(RoundedRectangle(cornerRadius: 12))
    }
}