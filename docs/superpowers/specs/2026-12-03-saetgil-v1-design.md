# 샛길 1.0 — 내부 이름 변경, 영어 UI, GitHub Release 업데이트

- 날짜: 2026-12-03
- 범위: 남아 있는 FreeDNS 내부 이름을 전부 Saetgil로, 앱·확장 영어 UI, 앱 안 업데이트(GitHub Release)
- 사용자 결정(12-03): 혼자 쓰는 앱이지만 세 가지는 한다. 업데이트는 GitHub Release 방식, 이름은 "전부", 저장소는 공개로 전환.

## 1. 내부 이름 변경

### 1.1 새 이름

| 무엇 | 지금 | 바꾼 뒤 |
|---|---|---|
| 번들 ID | `dev.hyeonm9.freedns` | `dev.hyeonm9.saetgil` |
| 앱 실행 파일(`CFBundleExecutable`) | `FreeDNS` | `Saetgil` |
| Swift 소스 폴더 | `macos/FreeDNSApp/` | `macos/SaetgilApp/` |
| 데몬 실행 파일 | `freednsd` | `saetgild` |
| Rust 크레이트 | `freedns-core`, `freedns-bench` | `saetgil-core`, `saetgil-bench` |
| NM 호스트 argv0 접미사 | `freedns-nm` | `saetgil-nm` |
| launchd 라벨·plist | `dev.hyeonm9.freedns.daemon`, `.watchdog` | `dev.hyeonm9.saetgil.daemon`, `.watchdog` |
| 네이티브 메시징 호스트 이름·매니페스트 | `dev.hyeonm9.freedns` / `dev.hyeonm9.freedns.json` | `dev.hyeonm9.saetgil` / `dev.hyeonm9.saetgil.json` |
| 큐·로그 라벨 | `dev.hyeonm9.freedns.netwatch`, `.custom`, `.app.lifecycle`, `.app.ipc` | `dev.hyeonm9.saetgil.…` |
| 데이터 폴더 | `~/Library/Application Support/FreeDNS` | `~/Library/Application Support/Saetgil` |
| 로그 폴더 | `~/Library/Logs/FreeDNS` | `~/Library/Logs/Saetgil` |
| 환경 변수 | `FREEDNS_WG_CONF`, `FREEDNS_BENCH_BIN`, `FREEDNS_BENCH_BROWSER` | `SAETGIL_…` |
| 확장 내부 메시지 | `freedns_status`, `freedns_site_status`, `freedns_open_app`, `freedns_sync` | `saetgil_…` |
| 스테이징·백업 폴더 | `.freedns-staging.*`, `.freedns-backup.*` | `.saetgil-staging.*`, `.saetgil-backup.*` |
| 벤치 테스트 호스트 | `*.freedns.test` | `*.saetgil.test` |
| 임시 파일 접두사(테스트) | `freedns-…` | `saetgil-…` |

- 확장 ID는 `manifest.json`의 `key`로 고정돼 있어 바뀌지 않는다(`ifilhpkeceknadgajjlnfppdbjpjpdmh`).
- `UserDefaults`는 쓰지 않으므로 옮길 설정값이 없다(코드 검색으로 확인).
- README·사양서 본문의 "FreeDNS"는 역사 기록이므로 그대로 두되, README의 설치·경로·명령은 새 이름으로 고친다.
- 그대로 두는 것: 로컬 작업 폴더 이름, 기존 커밋 메시지, 지난 사양서·계획 문서.

### 1.2 기존 설치 이전

설치 스크립트가 한 번 실행하는 이전 단계. 이미 이전된 상태에서 다시 실행해도 아무것도 바꾸지 않아야 한다(멱등).

1. 옛 라벨(`dev.hyeonm9.freedns.daemon`, `.watchdog`) job이 있으면 bootout하고 plist를 지운다. 둘 중 하나라도 있었으면 "자동 실행 켜짐"으로 기억해, 새 라벨 plist를 설치·bootstrap한다.
2. 데이터 폴더: `Saetgil`이 없고 `FreeDNS`가 실제 폴더면 `mv`로 옮긴다(권한·`wireguard/exit.conf` 0600 유지). 그다음 `FreeDNS` 자리에 `Saetgil`을 가리키는 심볼릭 링크를 둔다. 브라우저가 압축 해제된 확장을 옛 경로 `…/FreeDNS/Extension`에서 읽고 있으므로, 링크가 있어야 확장을 다시 로드하지 않아도 계속 동작한다.
3. 로그 폴더도 같은 방식(옮기고, 링크는 두지 않음).
4. NM 매니페스트: 브라우저마다 새 이름 매니페스트를 설치하고, 옛 이름 매니페스트도 같은 바이너리를 가리키도록 남겨 둔다. 브라우저가 확장을 다시 로드하기 전까지는 옛 확장 코드가 옛 호스트 이름으로 연결하기 때문이다. `uninstall.sh`는 둘 다 지운다.
5. 로그인 항목(`SMAppService.mainApp`): 번들 ID가 바뀌므로 앱 시작 시 기존 `reconcileMainAppLoginItem()`이 새 ID로 다시 등록한다. 옛 ID의 백그라운드 항목 기록은 시스템이 정리하며, 스크립트는 건드리지 않는다.
6. 되돌리기: 설치가 실패하면 이 단계에서 바꾼 것(옮긴 폴더, 링크, 라벨, 매니페스트)을 모두 원래대로 돌린다. 지금 `build-app.sh`는 LaunchAgent를 옮겼을 때(`AGENTS_MIGRATED`)만 되돌리는데, 그 조건을 없애고 "바꾼 것은 모두 되돌림"으로 바꾼다.

`scripts/lib/migrate-legacy.sh`(FreeDNS.app → Saetgil.app 이전)는 이 이전에 합친다. 옛 `/Applications/FreeDNS.app`이 남아 있으면 지금처럼 지운다.

## 2. 영어 UI

- 시스템 언어를 따른다. 한국어가 기본(개발 언어)이고 영어를 추가한다. 다른 언어는 영어로 표시된다.
- 문구 규칙은 한국어와 같다: 설명 줄을 덧붙이지 않고, macOS 시스템 설정의 영어 문구를 따른다. 예: "로그인 시 열기" → "Open at Login", "설정…" → "Settings…", "연결됨" → "Connected", "업데이트 확인" → "Check for Updates".
- 앱 이름은 영어에서도 "Saetgil"(`InfoPlist.strings`는 이미 있음).

### 2.1 macOS 앱

- `Info.plist`: `CFBundleDevelopmentRegion` = `ko`, `CFBundleLocalizations` = `ko`, `en`.
- 문자열 표: `macos/Resources/en.lproj/Localizable.strings`(한국어 원문이 키). 복수형이 필요한 문구(건수·개수)는 `en.lproj/Localizable.stringsdict`.
- SwiftUI `Text("…")` 리터럴은 자동으로 표를 찾는다. `String` 값으로 만드는 문구(상태 문구, 서버 카드 글, 메뉴 항목, 알림창, 도구 막대 탭 이름, 데몬 오류 번역)는 `String(localized:)`로 바꾼다.
- 도구 막대 탭: `SettingsTab.rawValue`를 화면 문구로 쓰지 않고, 따로 `title`(localized)을 둔다.
- 검사: `scripts/tests/l10n-test.sh` — Swift 소스의 한글 문자열 리터럴(보간 `\(…)`은 `%@`/`%lld`로 바꿔 비교)이 모두 `en.lproj/Localizable.strings` 또는 `.stringsdict`에 키로 있는지, 두 파일이 `plutil -lint`를 통과하는지. CI에 추가.

### 2.2 브라우저 확장

- `_locales/ko/messages.json`, `_locales/en/messages.json`, `manifest.json`에 `"default_locale": "ko"`, 이름·설명은 `__MSG_…__`.
- `popup.html`의 고정 문구는 `data-i18n` 속성으로 표시하고 `popup.js`가 채운다.
- `popup-text.js`는 번역 함수를 주입받는다(기본 `chrome.i18n.getMessage`). 테스트는 `_locales/ko/messages.json`을 읽는 대체 함수를 넣어, 지금의 한국어 기대값을 그대로 쓴다.
- `background.js`의 배지 제목·알림 문구도 `chrome.i18n.getMessage`.
- 검사: ko·en 두 파일의 키 집합이 같은지, 코드가 쓰는 키가 모두 있는지 확인하는 node 테스트.

## 3. 업데이트(GitHub Release)

### 3.1 버전

- 저장소 루트의 `VERSION` 파일 하나가 원본: `1.0.0`. 빌드가 `CFBundleShortVersionString`에 넣고, `CFBundleVersion`은 `git rev-list --count HEAD`.
- 태그 `v1.0.0`이 릴리스.

### 3.2 빌드와 설치 분리

- `scripts/build-app.sh`: 번들을 만들고 서명한다. `--no-install`이면 만든 번들 경로만 출력하고 끝. 아니면 `scripts/install-app.sh <번들>`을 부른다(지금처럼 한 번에 설치).
- `scripts/install-app.sh <번들>`: 지금 `build-app.sh`의 설치 부분 전부(앱·데몬 정지, 1.2 이전, 교체, LaunchAgent·NM 매니페스트·확장 폴더, 재실행, 실패 시 되돌리기). 번들 안 `Contents/Resources/install-app.sh`(+ 필요한 `lib/`)로도 복사돼, 업데이트할 때 새 번들이 자기 설치 스크립트로 설치된다.

### 3.3 릴리스 워크플로

- `.github/workflows/release.yml`: `v*` 태그 push에 `macos-latest`(arm64)에서 테스트 → `build-app.sh --no-install` → `ditto -c -k --keepParent Saetgil.app Saetgil-<버전>.zip` → `Saetgil-<버전>.zip.sha256` → `gh release create`.
- 태그 버전과 `VERSION`이 다르면 실패.

### 3.4 앱 안 업데이트

- 저장소: `gord1128/Saetgil`(공개 전환 때 저장소 이름도 바꾼다. GitHub가 옛 주소를 넘겨 준다).
- 확인: `GET https://api.github.com/repos/gord1128/Saetgil/releases/latest`(토큰 없음). `tag_name`의 버전이 지금 버전보다 크면 새 버전. 자산 `Saetgil-<버전>.zip`과 `.sha256`이 둘 다 있어야 한다.
- 자동 확인: 앱 시작 10초 뒤, 그 뒤 24시간마다. 실패는 조용히 넘기고 다음에 다시 한다.
- 앱이 `/Applications/Saetgil.app`이 아닌 위치에서 실행되면 시작 시 이동 안내 얼럿("샛길을 응용 프로그램 폴더로 옮기세요", Finder에서 보기/종료)을 띄우고 LaunchAgent·네이티브 메시징 매니페스트를 건드리지 않은 채 종료한다.
- 손상된 `config.json` 복구 시 읽기 불가 분기와 동일하게 `onboarding_done: true`로 시작해 온보딩 닫힘으로 설정이 덮어써지지 않게 한다.
- WireGuard `.conf` 가져오기 시 덮어쓰기 전 기존 `exit.conf`를 `exit.conf.bak`(0600)으로 보관하고 `set_config`/`wg_exit.load()` 실패 시 복원한다.
- `~/Library/Logs/Saetgil` 디렉터리는 생성 및 접근 시 `0700` 권한을 강제한다.
- 확장은 Native Messaging으로 `status_token`을 수신하기 전에는 `/status` HTTP 응답을 수용하지 않는다. 프록시는 제외 호스트를 포함해 모든 호스트에 `is_allowed_dest`를 적용한다(루프백·LAN·링크로컬 차단).
- `scripts/uninstall.sh`는 `~/Library/Caches/Saetgil`과 `UserDefaults`도 제거하며 `Contents/Resources/uninstall.sh`에 번들된다. `install-app.sh`·`uninstall.sh`의 `pgrep`/`pkill`은 `-u "$uid"`로 현재 사용자 프로세스만 대상으로 한다.

- 설치("지금 업데이트"): zip을 `~/Library/Caches/Saetgil/Updates/`에 내려받음 → SHA-256 확인 → `ditto -x -k`로 풂 → 번들 ID가 `dev.hyeonm9.saetgil`이고 버전이 태그와 같으며 `codesign --verify --deep --strict` 통과 → 새 번들의 `install-app.sh`를 분리된 프로세스로 실행(이 스크립트가 지금 앱을 끄고 새 앱을 띄운다). 어느 단계든 실패하면 지금 버전을 그대로 쓰고 오류 한 줄을 보인다. `install-app.sh`가 앱을 종료한 뒤 롤백이 일어나면 업데이트 캐시에 `install-failed-<버전>` 마커를 남기고, 재실행된 앱이 시작 시 이를 읽어 실패 메시지를 표시한 뒤 마커를 지운다.
- 화면:
  - 설정 › 일반에 "업데이트" 섹션: "버전 1.0.0" 줄과 "업데이트 확인" 버튼. 확인 중이면 "확인 중…", 최신이면 "최신 상태입니다", 새 버전이면 "새 버전 1.1.0"과 "지금 업데이트" 버튼, 설치 중이면 "업데이트 중…", 실패면 주황 한 줄.
  - 메뉴 막대 메뉴: 새 버전이 있을 때만 "설정…" 위에 "업데이트 설치…"(누르면 설정 › 일반을 연다).
- 서명: CI도 지금처럼 임시 서명(`codesign --sign -`). 앱이 직접 내려받은 파일에는 격리 속성이 붙지 않아 Gatekeeper가 막지 않는다. macOS "앱 관리" 보호가 교체를 막으면, 오류 줄에 "시스템 설정 › 개인정보 보호 및 보안 › 앱 관리에서 샛길을 허용하세요"를 보인다(비관리자 계정의 `/Applications` 쓰기 거부는 관리자 권한 안내 문구로 분리). 실제 동작은 끝에서 실기로 확인한다.

## 4. 검증

- 기존 검사 전부: `cargo test`, `cargo clippy -D warnings`, `node --test`, `test-swift.sh`, `migrate-test.sh`(새 이전 포함), `uninstall-test.sh`, bench T2.
- 이전 실기: 지금 설치(FreeDNS 이름들)에서 새 빌드를 설치 → 데몬·워치독이 새 라벨로 뜨고, 데이터가 `Saetgil`로 옮겨지고, 확장이 다시 로드 없이 연결(`ext_connected`), WireGuard up.
- 영어 실기: `open -a Saetgil --args -AppleLanguages '(en)'`로 메인 창·설정 탭 넷·온보딩·메뉴를 찍어 확인. 확장은 영어 브라우저 프로필에서 팝업을 그려 확인.
- 업데이트 실기: `v1.0.0` 릴리스 뒤, 이 Mac에 `VERSION` 0.9.9로 빌드한 앱을 설치하고 "지금 업데이트"로 1.0.0 릴리스가 내려받아져 설치되는지.
