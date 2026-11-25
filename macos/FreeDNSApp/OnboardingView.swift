import SwiftUI

struct OnboardingView: View {
    @ObservedObject var client: DaemonClient
    var onComplete: () -> Void

    @State private var step = 1
    @State private var urlCopied = false

    var body: some View {
        ZStack(alignment: .top) {
            LuminousGlassBackground(isOn: true)

            VStack(alignment: .leading, spacing: 16) {
                HStack(spacing: 5) {
                    Capsule()
                        .fill(step == 1 ? FreeDNSTheme.accent : Color.white.opacity(0.32))
                        .frame(width: step == 1 ? 18 : 6, height: 4)
                    Capsule()
                        .fill(step == 2 ? FreeDNSTheme.accent : Color.white.opacity(0.32))
                        .frame(width: step == 2 ? 18 : 6, height: 4)
                }
                .animation(.easeInOut(duration: 0.2), value: step)
                .padding(.top, 26)

                if step == 1 {
                    Text("Aside 확장 연결")
                        .font(FreeDNSTheme.suitSemiBold(18))

                    GlassPanel(tier: .primary, cornerRadius: 16) {
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("1. 확장 관리 열기")
                                    .font(FreeDNSTheme.suitMedium(13))
                                Text("chrome://extensions · 개발자 모드")
                                    .font(FreeDNSTheme.suitRegular(11))
                                    .foregroundColor(FreeDNSTheme.textSecondary)
                            }
                            Spacer()
                            Button(urlCopied ? "복사됨" : "복사") {
                                client.copyExtensionsURL()
                                urlCopied = true
                                DispatchQueue.main.asyncAfter(deadline: .now() + 1.8) {
                                    urlCopied = false
                                }
                            }
                            .buttonStyle(SecondaryPillButtonStyle(compact: true))
                        }
                        .padding(14)

                        HairlineDivider(inset: 14)

                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("2. Extension 폴더 선택")
                                    .font(FreeDNSTheme.suitMedium(13))
                                Text("압축해제된 확장 프로그램 로드")
                                    .font(FreeDNSTheme.suitRegular(11))
                                    .foregroundColor(FreeDNSTheme.textSecondary)
                            }
                            Spacer()
                            Button("열기") {
                                client.openExtensionFolder()
                            }
                            .buttonStyle(SecondaryPillButtonStyle(compact: true))
                        }
                        .padding(14)
                    }
                } else {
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

                Spacer()

                HStack {
                    if step == 2 {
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
                            var next = client.config
                            next.onboarding_done = true
                            client.saveConfig(next)
                            onComplete()
                        }
                        .buttonStyle(PrimaryPillButtonStyle())
                        .keyboardShortcut(.defaultAction)
                    }
                }
            }
            .padding(.horizontal, 22)
            .padding(.bottom, 20)
        }
        .frame(width: 380, height: 350)
        .foregroundColor(FreeDNSTheme.textPrimary)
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
