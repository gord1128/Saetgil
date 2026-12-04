# 샛길 리디자인 설계

- 날짜: 2026-12-03
- 범위: macOS 앱 UI 전면 교체, 브라우저 확장 팝업, 앱·메뉴 막대 아이콘, 사용자에게 보이는 이름 FreeDNS → 샛길
- 시안 이미지: [`2026-12-03-saetgil-redesign/`](2026-12-03-saetgil-redesign/)

## 1. 목적과 성공 기준

지금 앱은 직접 만든 유리 효과, 슬라이드 전환, Lucide 아이콘, SUIT 글꼴, 직접 그린 캡슐 버튼으로 되어 있어 macOS 앱처럼 보이지 않는다. 이를 실제 앱(Tailscale, Hand Mirror, CleanMyMac, Mullvad, Little Snitch, Proton VPN)과 macOS 시스템 설정을 근거로 한 macOS 기본 스타일로 바꾼다.

성공 기준:

1. 앱의 모든 화면이 시스템 컨트롤(SwiftUI 기본 `Toggle`, `Button`, `Picker`, `Form`, `MenuBarExtra`, `Settings`)과 SF Symbols, 시스템 글꼴만으로 그려진다. 직접 그린 유리·그라데이션·캡슐 버튼·사용자 지정 전환 애니메이션이 없다.
2. 라이트/다크, 앞에 떠 있는 창/뒤에 있는 창, 리퀴드 글라스 설정(투명/색조)에서 시스템이 알아서 맞춘다.
3. 앱 아이콘은 Icon Composer 형식(`.icon`)이며 macOS의 6가지 아이콘 스타일(기본, 다크, 투명 라이트/다크, 색조 라이트/다크)에서 형태가 같게 보인다.
4. 메뉴 막대 아이콘은 단색 템플릿 이미지이며 연결 상태 3가지를 모양으로 구분한다.
5. 사용자에게 보이는 이름이 모두 "샛길"이다. 기존 설치본은 다시 설정하지 않고 그대로 이어진다.
6. 기능 회귀가 없다: 지금 앱에서 할 수 있는 설정·동작은 새 화면 어딘가에서 모두 할 수 있다(4.7 대응표).

## 2. 원칙

- **macOS 기본**: 리퀴드 글라스는 시스템이 처리한다. 앱이 유리·광택·그림자를 그리지 않는다. macOS 27도 리퀴드 글라스 강도를 낮췄다.
- **레퍼런스 근거**: 화면마다 따라간 실제 앱이 있다(각 절에 표기).
- **문구**: macOS 시스템 설정 한국어 문자열을 그대로 쓴다(VPN·로그인 항목·네트워크 패널 loctable에서 추출). 연결됨, 연결 해제됨, 연결 중…, 연결 해제, 로그인 시 열기, 제외된 도메인, 서버 주소, 사용자 이름, 암호, 고급, 끔, 프록시. "출구"는 쓰지 않고 "서버"라고 한다(한국어 VPN·프록시 UI 15개 조사: 서버 12, 출구 2).
- **버튼**: 시스템 버튼만 쓴다. 강조 버튼 `.borderedProminent`, 보조 버튼 `.bordered`, 모양 `.buttonBorderShape(.roundedRectangle)`. 큰 버튼이 필요한 곳(온보딩)은 `.controlSize(.extraLarge)`. 캡슐 버튼은 쓰지 않는다(HIG: macOS 표준은 push button. 레퍼런스 앱 4개 모두 둥근 사각형).
- **SF Symbols는 앱 안에서만**: 앱 아이콘·로고에는 쓰지 않는다(라이선스).

## 3. 이름: 샛길

브랜드 문장: "큰길이 막히면, 샛길로." 성격: 조용한 · 영리한 · 무던한.

이름은 6명 토론(브랜드 전략가, 아이콘 장인, 한국 사용자 대변인, 이름 전문가, 악마의 변호인, 아이콘 디자이너)에서 4명이 후보로 냈고 App Store·Play에 같은 이름 앱이 없다. FreeDNS는 afraid.org의 유명 무료 DNS 서비스와 겹친다.

### 3.1 바뀌는 것 (사용자에게 보이는 이름)

| 위치 | 지금 | 바뀐 뒤 |
|---|---|---|
| 앱 번들 파일 | `/Applications/FreeDNS.app` | `/Applications/Saetgil.app` |
| Finder·Dock·Spotlight 표시 이름 | FreeDNS | 샛길 (한국어), Saetgil (영어). `CFBundleDisplayName` + `ko.lproj/InfoPlist.strings`, `LSHasLocalizedDisplayName` |
| 앱 안 문구 | "FreeDNS 연결", "FreeDNS 종료" 등 | "샛길" (예: "샛길 종료") |
| 확장 이름·설명 | FreeDNS Connector | 샛길 (manifest `name`, `description`, `action.default_title`) |
| 확장 팝업·배지 문구 | "FreeDNS: …" | "샛길: …" |
| README | FreeDNS | 샛길 (영문 표기 Saetgil). 저장소 이름은 그대로 |

### 3.2 그대로 두는 것 (내부 식별자)

설치본 호환과 Native Messaging 등록 유지가 목적이다.

- 번들 ID `dev.hyeonm9.freedns`, launchd 라벨 `dev.hyeonm9.freedns.daemon` / `.watchdog`
- 데몬 실행 파일 `freednsd`, Rust 크레이트 이름 `freedns-core` / `freedns-bench`
- Native Messaging 호스트 이름 `dev.hyeonm9.freedns`, 확장 ID
- `~/Library/Application Support/FreeDNS/` (설정, WireGuard 구성, 기록)

### 3.3 이전(migration)

- `build-app.sh`는 기본 설치 경로를 `/Applications/Saetgil.app`로 바꾸고, `/Applications/FreeDNS.app`가 있으면 지운다.
- launchd plist 두 개와 Native Messaging 매니페스트(`dev.hyeonm9.freedns.json`)의 `freednsd` 경로를 새 번들 경로로 바꾼다. 설치 시 기존 launchd 작업을 내렸다 올리고(지금 설치 흐름과 같음), 브라우저별 NM 매니페스트를 다시 쓴다.
- `uninstall.sh`는 두 경로를 모두 지운다.
- `freedns-bench`의 앱 경로 상수와 SUIT 글꼴 검사(T3-4b)를 새 경로·새 리소스에 맞게 고친다.

## 4. 화면

### 4.1 메인 창 — 레퍼런스: Tailscale 미니 창

![메인 창 라이트](2026-12-03-saetgil-redesign/v4-on-light.png) ![다크](2026-12-03-saetgil-redesign/v4-on-dark.png) ![꺼짐](2026-12-03-saetgil-redesign/v4-off-light.png)

- 330×296pt 고정 크기 창. 제목 막대는 투명(`fullSizeContentView`), 같은 줄에 닫기 버튼(최소화·확대 버튼은 숨김, "이 Mac에 관하여"처럼) + 오른쪽 톱니(`gearshape`, 설정 창 열기). 앱 아이콘·이름은 두지 않는다(창 제목 "샛길"은 VoiceOver·윈도우 메뉴용으로만).
- 가운데: `.large` 크기 시스템 스위치. 아래 두 줄 상태.
  - 켜짐: "연결됨" / "직접 우회"
  - 연결 중: "연결 중…" / 비움
  - 꺼짐: "끔" / "우회하지 않음"
  - 켜졌지만 확장 연결 안 됨: "연결됨" / "브라우저 확장 연결 해제됨"
  - 데몬 응답 없음: "응답 없음" / "샛길을 다시 열어 주세요"
- 아래: 테두리 있는 50pt 카드 두 개(12pt 간격, 12pt 여백).
  - **서버 카드**: 아이콘 `globe.asia.australia`, 제목·부제, 오른쪽 `chevron.down`. 누르면 서버 메뉴(끔 / WireGuard / 프록시, 현재 항목에 체크)가 뜬다.
    - WireGuard: 제목 "일본 · JP-FREE#32"(국가 · 서버 이름), 부제 "WireGuard 서버"(연결 중 "연결 중…", 연결 끊김 "연결 안 됨")
    - 프록시: 제목 = 프록시 호스트 이름, 부제 "프록시 서버"
    - 끔: 제목 "서버 끔", 부제 "IP 차단 사이트는 열리지 않음"
  - **브라우저 확장 카드**: 아이콘 `puzzlepiece.extension`, 제목 "브라우저 확장", 부제 "연결됨" / "연결 해제됨" / "새로고침 필요"(경고 색). "새로고침 필요"는 브라우저가 돌리는 확장의 빌드(확장 파일 내용 해시, `build.json`)가 앱에 든 확장과 다를 때이며, 앱 버전만 바뀐 업데이트에는 뜨지 않는다. 연결 해제됨일 때 오른쪽에 작은 "연결…", 새로고침 필요일 때 "새로고침…" 버튼(온보딩 시트를 연다). 확장을 지우거나 끄면 네이티브 호스트가 끊기는 즉시 "연결 해제됨".
- 없어지는 것: 오늘 복구 수(설정 › 기록으로), 종료 버튼(메뉴로), 슬라이드 전환, 다이얼 이미지.

### 4.2 설정 창 — 레퍼런스: Hand Mirror(카드), CleanMyMac(도구 막대 탭)

![일반](2026-12-03-saetgil-redesign/s4-0-light.png) ![연결](2026-12-03-saetgil-redesign/s4-1-light.png) ![연결 다크](2026-12-03-saetgil-redesign/s4-1-dark.png) ![고급](2026-12-03-saetgil-redesign/s4-2-light.png) ![기록](2026-12-03-saetgil-redesign/s4-3-light.png)

- `NSToolbar` `.preference` 스타일 창(시스템 설정·Apple 앱의 `Settings` 장면과 같은 모양). 메뉴 막대 전용 앱의 창 활성화 규칙을 지금 `WindowCoordinator`가 관리하므로 같은 곳에서 연다. 너비 480pt, 높이는 탭 내용에 맞춤.
- 각 탭은 직접 그린 카드(`SettingsPage` / `SettingsSection` / `SettingsRow`): 회색 바탕(라이트 91%, 다크 11%) 위 불투명 카드(흰색 / 17%), 테두리 16%·행 구분선 14% 진하기. macOS 27의 `.formStyle(.grouped)` 카드는 반투명이라 라이트에서 바탕(#FFFFFF)과 카드(#F7F7F7)가 거의 구분되지 않고, 카드 색을 바꾸는 API가 없다(`listRowBackground`는 macOS에서 무시). 안의 토글·팝업·버튼은 시스템 컨트롤 그대로.
- 메인 창 톱니, 메뉴의 "설정…" (⌘,), 확장 팝업의 톱니가 이 창을 연다.

탭과 항목:

| 탭 (SF Symbol) | 항목 |
|---|---|
| 일반 (`gearshape`) | 로그인 시 열기(토글) · 화면 모드(팝업: 시스템 / 라이트 / 다크) · 브라우저 확장: 상태 + "설치 안내…"(온보딩 시트) · 확장 폴더: "Finder에서 보기" · 업데이트: 버전 + "업데이트 확인" |
| 연결 (`network`) | 자동 복구(토글 + 설명) · 서버(팝업: 끔 / WireGuard / 프록시 + 설명) · 서버가 WireGuard일 때: WireGuard 구성 "JP-FREE#32 · 연결됨" + "가져오기…" · 서버가 프록시일 때: 서버 주소, 사용자 이름, 암호, "연결 테스트", "저장" + 결과 한 줄 |
| 고급 (`slider.horizontal.3`) | 제외된 도메인 · 차단 IP (각각 목록 + `+`/`−`, 바뀌면 바로 저장) |
| 기록 (`clock`) | 이번 세션의 합계 / DoH 복구 / 로컬 우회 / 서버 경유 복구 수 · "복구 기록 열기…" · "세션 초기화" |

### 4.3 메뉴 막대 메뉴 — 레퍼런스: Tailscale

![켜짐](2026-12-03-saetgil-redesign/m-on-light.png) ![꺼짐 다크](2026-12-03-saetgil-redesign/m-off-dark.png) ![서버 하위 메뉴](2026-12-03-saetgil-redesign/m-exit-light.png)

`NSStatusItem` + `NSMenu`(시스템 메뉴). 첫 항목만 SwiftUI 뷰(`NSMenuItem.view`)로, Tailscale처럼 제목·상태와 시스템 스위치를 한 줄에 둔다. `MenuBarExtra(.menu)`로는 메뉴 안에 스위치를 둘 수 없어서 쓰지 않는다.

```
샛길                [스위치]   (굵은 제목, 아래 회색 상태; 스위치 = 연결/해제)
연결됨
─────────
브라우저 확장: 연결됨     (비활성)
서버 ▸   끔 / ✓ WireGuard · 일본 / 프록시
─────────
설정…               ⌘,
샛길 열기
─────────
샛길 종료           ⌘Q
```

"샛길 종료"는 지금처럼 데몬도 내린다. 확인 대화상자는 유지한다(문구: "샛길을 종료하면 우회가 중단됩니다." / "종료" / "취소").

### 4.4 온보딩 — 레퍼런스: Tailscale 시스템 확장 승인 창, Proton VPN 네트워크 확장 시트

![설치 필요](2026-12-03-saetgil-redesign/o4-single-light.png) ![브라우저 2개](2026-12-03-saetgil-redesign/o4-multi-light.png) ![연결됨](2026-12-03-saetgil-redesign/o4-done-light.png) ![다크](2026-12-03-saetgil-redesign/o4-single-dark.png)

- 360pt 폭 시트(메인 창 위). 첫 실행에 확장이 연결되지 않았으면 자동으로 뜬다. "연결…", "설치 안내…"로 다시 연다.
- 위 26pt, 아래 24pt 여백. 가운데 64pt 앱 아이콘, 굵은 제목 "브라우저 확장 설치 필요".
- 가운데 정렬 본문: "샛길을 쓰려면 브라우저에 확장을 설치해야 합니다. 설치하기 전까지는 샛길이 동작하지 않습니다."
- 둥근 카드 안에 감지된 브라우저 행(`SupportedBrowsers` 표): 브라우저 아이콘, 이름, 기본 브라우저면 "기본 브라우저", 오른쪽 "연결 안 됨" 또는 초록 체크 + "연결됨".
- 회색 안내 문구 "확장 관리 페이지에서 개발자 모드를 켜고, 샛길 확장 폴더를 페이지로 끌어다 놓으세요." + 링크 "Finder에서 확장 폴더 보기".
- 버튼 두 개, 같은 폭: "나중에"(`.bordered`) / "확장 페이지 열기"(`.borderedProminent`, 기본 동작). 둘 다 `.extraLarge`, 둥근 사각형, 12pt 간격. 연결되면 제목 "브라우저 확장 연결됨", 본문 "이제 샛길이 브라우저에서 동작합니다.", 버튼 "완료" 하나.
- 오른쪽 위 `?` 도움말 버튼(아이콘 위쪽 높이에 맞춤)은 팝오버로 지금 온보딩의 대체 안내를 보여 준다: "끌어다 놓기가 안 되나요?" 설명 + "경로 복사"(확장 폴더 경로).
- 감지된 브라우저가 없으면: 카드 대신 "지원하는 Chromium 브라우저를 찾지 못했습니다." + "주소 복사"(확장 관리 페이지 주소).
- "확장 페이지 열기"는 브라우저를 여러 개 감지했을 때 기본 브라우저(없으면 첫 행)를 연다. 각 행을 누르면 그 브라우저가 선택된다. 일부 브라우저가 `chrome://extensions` 열기를 조용히 무시하는 경우에 대비해 항상 확장 페이지 주소를 클립보드에도 복사한다.

### 4.5 브라우저 확장 팝업 — 레퍼런스: Mullvad Browser Extension

![팝업](2026-12-03-saetgil-redesign/extension-popup.png)

(시안 이미지의 "FreeDNS"는 "샛길"로 바뀐다.)

- 300px 폭. HTML이라 시스템 컨트롤을 쓸 수 없으므로 Mullvad 확장의 구조를 따르고, 색은 `prefers-color-scheme` 라이트/다크 두 벌.
- 머리글: 샛길 앱 아이콘(`icons/icon-32.png`, 20px) + "샛길" + 오른쪽 톱니(설정 열기).
- 블록 1 — 체크 아이콘 + "샛길 연결됨"(또는 "연결 해제됨", "응답 없음", "다른 프록시 확장과 충돌"). 아래 값 세 줄: 연결(네이티브 호스트 / HTTP 폴백), 포트, 제외(도메인 N개).
- 블록 2 — 지금 탭의 사이트:
  - 차단 감지 없음: 체크 + "이 사이트: 정상"
  - IP 차단: 주의 아이콘 + "이 사이트: IP 차단", 부제 "호스트 · 서버 경유 필요". (데몬은 서버가 꺼져 있을 때만 IP 차단을 알려 주므로, 서버가 켜져 있으면 이 상태가 나오지 않는다.)
  - 접속 제한(451 응답, 또는 같은 사이트의 지역 제한 안내 페이지로 리디렉션): 주의 아이콘 + "이 사이트: 접속 제한", 부제 "호스트 · 서버 경유 필요"
  - http/https가 아닌 탭, 또는 블록 1이 "샛길 연결됨"이 아닐 때(연결 해제됨·응답 없음·충돌): 블록 2를 숨긴다
- 아래 붙은 두 칸 버튼: "다시 동기화" / "샛길 열기".
- 지금 팝업의 파란 그라데이션 방패, 색 카드, "연결 상세" 접기, 큰 파란 버튼은 없앤다.

### 4.6 아이콘

**앱 아이콘 — A · Y자 갈림길.** 줄기가 둘로 갈라져, 흐린 큰길은 왼쪽 위로 계속 가고 진한 샛길은 오른쪽 위 주황 점으로 간다.

| 기본 | 다크 | 투명 라이트 | 투명 다크 | 색조 라이트 | 색조 다크 |
|---|---|---|---|---|---|
| ![](2026-12-03-saetgil-redesign/icon/Default.png) | ![](2026-12-03-saetgil-redesign/icon/Dark.png) | ![](2026-12-03-saetgil-redesign/icon/ClearLight.png) | ![](2026-12-03-saetgil-redesign/icon/ClearDark.png) | ![](2026-12-03-saetgil-redesign/icon/TintedLight.png) | ![](2026-12-03-saetgil-redesign/icon/TintedDark.png) |

- 원본: [`icon/Saetgil.icon`](2026-12-03-saetgil-redesign/icon/Saetgil.icon), 층 SVG 생성기 [`icon/generate-layers.swift`](2026-12-03-saetgil-redesign/icon/generate-layers.swift)(변형 A).
- 구성(HIG App icons 기준): 1024 정사각 SVG 3장, 모서리·그림자·광택 없음, 캔버스 밖으로 나가는 부분은 잘라 냄.
  - 그룹 "샛길"(조명 combined, 그림자 neutral 0.5, 투명도 0.3): 점(주황 `#D4603F`, 다크 `#E67350`), 샛길(잉크 `#17181A`, 다크 크림 `#EFE9DE`)
  - 그룹 "큰길"(그림자 neutral 0.3, 투명도 0.5): 큰길(잉크, 불투명도 26% / 다크 24%)
  - 바탕: Icon Composer 선형 그라데이션 크림 `#F7F3EB → #E7E1D5`, 다크 `#2C2A27 → #161513`
  - 색조(tinted) 지정: 세 층 모두 흰색. 투명·색조 스타일에서 형태가 유지된다.
- 빌드: 최소 배포 타깃 macOS 15.0(`LSMinimumSystemVersion` 15.0, `MACOSX_DEPLOYMENT_TARGET=15.0`, `swiftc -target arm64-apple-macosx15.0`, `actool --minimum-deployment-target 15.0`). `xcrun actool Saetgil.icon --compile … --app-icon Saetgil --platform macosx` → `Assets.car`(리퀴드 글라스 아이콘) + `Saetgil.icns`(macOS 15 폴백). Info.plist에 `CFBundleIconName`, `CFBundleIconFile` = `Saetgil`.

**메뉴 막대 아이콘.** 앱 아이콘과 같은 Y자, 18×18pt 템플릿 이미지(검정 + 투명도만). 상태는 모양으로 구분한다.

| 연결됨 | 연결 중… | 연결 해제됨 |
|---|---|---|
| ![](2026-12-03-saetgil-redesign/menubar/on.png) | ![](2026-12-03-saetgil-redesign/menubar/connecting.png) | ![](2026-12-03-saetgil-redesign/menubar/off.png) |
| 샛길 진하게, 점 채움 | 샛길 진하게, 점 빈 고리 | 샛길·점 38%, 줄기만 진함 |

- 획 1.9~2.2pt, 점 지름 5pt. 흐린 획들은 한 투명 층으로 합쳐 갈림 지점이 진해지지 않게 한다. 기준 도형은 [`menubar/render-glyph.swift`](2026-12-03-saetgil-redesign/menubar/render-glyph.swift).
- 에셋: 같은 도형을 벡터 PDF 3개로 내보내 `Template` 렌더링으로 넣고, `MenuBarExtra` 라벨 이미지를 상태에 따라 바꾼다.

**확장 아이콘.** `extension/icons/icon-{16,32,48,128}.png`를 앱 아이콘 기본 스타일 렌더(Apple `ictool`, 정사각 바탕 그대로)로 바꾼다. 툴바 배지(차단 알림)는 지금 동작을 유지한다.

**임시 아이콘 교체.** 메인 창 제목 줄, 온보딩, 확장 팝업 머리글의 임시 아이콘을 새 앱 아이콘으로 바꾼다(앱 안에서는 `NSApp.applicationIconImage`).

### 4.7 기능 대응표 (회귀 방지)

| 지금 위치 | 기능 | 새 위치 |
|---|---|---|
| 메인 다이얼 | 연결 켜기/끄기 | 메인 스위치, 메뉴 "연결/연결 해제" |
| 메인 | 브라우저 확장 연결 상태·다시 연결 | 메인 확장 카드, 메뉴, 설정 › 일반 |
| 메인 | 오늘 복구 수 | 설정 › 기록 |
| 설정 | 자동 복구 | 설정 › 연결 |
| 설정 | 외부 프록시 토글 + 주소/계정/비밀번호/테스트/저장 | 설정 › 연결 › 서버 "프록시" + 입력 항목 |
| 설정 | WireGuard 서버 토글 + `.conf` 가져오기 + 상태 | 설정 › 연결 › 서버 "WireGuard" + 구성 행, 메인 서버 카드 |
| 설정 | 제외 도메인, 차단 IP, 적용 | 설정 › 고급 |
| 설정 | 세션 초기화, 복구 기록 열기 | 설정 › 기록 |
| 설정 | 확장 폴더 / 설치 안내 | 설정 › 일반, 온보딩 |
| 설정 | 종료(확인 대화상자) | 메뉴 "샛길 종료" ⌘Q |
| 메뉴 팝오버 | 연결 토글, 확장 상태, 세션 복구 수 | 메뉴(복구 수는 설정 › 기록) |
| 설정 | 로그인 시 자동 실행(LaunchAgent) | 설정 › 일반 "로그인 시 열기" (LaunchAgent + `SMAppService.mainApp`) |

## 5. 동작 변경

1. **서버는 하나만 고른다.** 지금은 `external_proxy_enabled`와 `wireguard_exit_enabled`를 따로 켜고 둘 다 켜지면 WireGuard가 이긴다. 새 UI는 끔 / WireGuard / 프록시 중 하나만 고르게 한다. 고르면 두 값을 함께 저장한다(WireGuard → wg=true, proxy=false 등). 데몬 설정 형식은 그대로다. 앱을 처음 켤 때 둘 다 true면 WireGuard로 맞춰 저장한다.
2. **WireGuard 서버 이름 표시.** 앱이 `wireguard/exit.conf`를 읽어 `[Peer]`의 첫 주석(예: `# JP-FREE#32`)을 서버 이름으로 쓴다. 없으면 `Endpoint` 호스트. 이름 앞 두 글자 국가 코드를 한국어 국가 이름으로 바꾼다(모르면 생략). 데몬은 바꾸지 않는다.
3. **확장에서 앱 열기.** Native Messaging에 `{"cmd":"open_app","target":"main"|"settings"}`를 추가한다. NM 호스트(`freednsd nm`, 브라우저가 띄운 사용자 프로세스)가 데몬으로 넘기지 않고 직접 `/usr/bin/open "saetgil://<target>"`를 실행한다. 앱은 URL 스킴 `saetgil`을 등록하고 `main`이면 메인 창, `settings`면 설정 창을 앞으로 가져온다.
4. **로그인 시 열기.** 지금의 "로그인 시 자동 실행"(데몬·워치독 LaunchAgent)에 더해 `SMAppService.mainApp`으로 앱도 등록/해제한다. 켜면 로그인 때 메뉴 막대 아이콘도 뜬다.

## 6. 구조

```mermaid
flowchart LR
  subgraph App[Saetgil.app SwiftUI]
    A[SaetgilApp: MenuBarExtra + AppDelegate + WindowCoordinator]
    A --> M[MainWindowView]
    A --> S[SettingsView: 일반/연결/고급/기록]
    A --> B[MenuBarMenu]
    M --> O[OnboardingSheet]
    S --> O
    M & S & B --> D[DaemonClient]
  end
  D <-->|ctl socket| F[freednsd]
  E[확장 popup/background] <-->|Native Messaging| F
  F -->|open saetgil://| A
```

- `FreeDNSApp.swift` → 앱 진입점 `SaetgilApp`(`MenuBarExtra(.menu)`), `AppDelegate`(시작 시 메인 창, `saetgil://` 열기). 창은 `WindowCoordinator`가 연다: 메인 창(330×296 고정), 설정 창(`NSToolbar` `.preference`), 온보딩 시트(메인 창의 `beginSheet`).
- 화면 뷰는 `DaemonClient`를 모르는 순수 뷰(상태 구조체 + 클로저)이고, `Screens.swift`가 `DaemonClient`를 연결한다. 판단 로직(상태 문구, 서버 선택, 서버 이름, URL 라우팅)은 Foundation만 쓰는 `Presentation.swift`에 둔다.
- `MainWindowView.swift` 다시 작성(지금 1,024줄 → 메인 창만). 설정 내용은 새 `SettingsView.swift`(탭별 하위 뷰)로 나눈다.
- `OnboardingView.swift` 다시 작성(시트 하나, 단계 없음).
- `DaemonClient.swift`는 유지하고, 서버 선택(`chooseServer(_:)`), WireGuard 서버 이름(`wireGuardServer`), 로그인 항목(`SMAppService`), 메뉴 열림 추적을 추가한다.
- `SupportedBrowsers.swift`, `AdvancedNetworkInput.swift`는 그대로 쓴다.
- 지울 것: `LucideIcons.swift`, `Theme.swift`, `macos/Resources/RefractedGlass/`, `macos/Resources/Assets/dial_*`, `macos/Resources/Fonts/`(SUIT), `Lucide-LICENSE.txt`, `scripts/render-dial-assets.py`, Info.plist의 `ATSApplicationFontsPath`. `build-app.sh`에서 해당 복사 줄을 지우고 `actool` 단계와 `ko.lproj/InfoPlist.strings` 복사를 추가한다.
- 새 리소스: `macos/Resources/Saetgil.icon`, `macos/Resources/MenuBar/{on,connecting,off}.pdf`, `macos/Resources/ko.lproj/InfoPlist.strings`, `macos/Resources/en.lproj/InfoPlist.strings`.

## 7. 오류 처리

- 데몬 응답 없음: 메인 상태 "응답 없음" / "샛길을 다시 열어 주세요", 스위치 비활성. 메뉴 머리글도 "응답 없음". 지금 `DaemonClient`의 재연결 동작은 그대로.
- WireGuard 구성 없음에서 서버 "WireGuard"를 고르면: 설정 › 연결의 구성 행이 "구성 없음 · 가져오기…"를 보이고, 메인 서버 카드 부제는 "구성 파일 필요".
- 서버 오류(`wg_exit_error`, 프록시 테스트 실패): 서버 카드 부제와 설정 › 연결 행에 한 줄로, 시스템 경고 색(`.orange`)만 쓴다.
- 확장 충돌(다른 프록시 확장): 확장 팝업 블록 1 주의 아이콘 + "다른 프록시 확장과 충돌". (앱은 이 상태를 알 수 없다.)

## 8. 검증

- `scripts/test-swift.sh`(지금 Swift 테스트) + 상태 문구, 서버 선택, 서버 이름 파싱, URL 라우팅 테스트 추가.
- `extension/tests` + 팝업 사이트 상태 문구, `open_app` 메시지 테스트 추가.
- Rust: NM `open_app` 대상 검사 단위 테스트.
- `ictool`로 6가지 아이콘 스타일 렌더 확인, `actool` 컴파일 확인.
- 화면은 화면 밖 창 렌더(지금 시안 방식)로 라이트/다크 캡처해 시안과 나란히 비교한다. 사용자 화면·마우스는 쓰지 않는다.
- 설치 흐름: 기존 `/Applications/FreeDNS.app` 설치본 위에 새로 설치해 launchd 작업, NM 연결, 설정이 이어지는지 `freednsd ctl --json '{"cmd":"metrics"}'`와 확장 팝업으로 확인한다.
- `freedns-bench` 앱 관련 항목(T3-4b 등)을 새 경로·리소스로 고친 뒤 실행.

## 9. 범위 밖

- 데몬의 우회 동작, DoH, SNI 분할, WireGuard 연결 로직 변경
- 앱 아이콘 대체본, 위젯, 단축어
- 저장소·크레이트·번들 ID 이름 변경
- 영어 외 다른 언어 지원(문구는 한국어, Info.plist 표시 이름만 영어 병기)
