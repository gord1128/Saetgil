# 샛길 (Saetgil)

macOS에서 시스템 DNS 설정을 바꾸지 않고 DNS 오염·SNI 차단·HTTP 451을 우회하는 로컬 프록시·브라우저 확장 도구입니다.

## 요구 사항

- **Apple Silicon Mac** (M1 이상), **macOS 15.0 이상**
- **Chromium 계열 브라우저**: Aside, Google Chrome, Brave, Arc, Microsoft Edge, Vivaldi, Chromium  
  *(Safari와 Firefox는 지원하지 않습니다.)*

## 설치

### 터미널로 설치 (권장)

터미널에 아래 명령을 붙여 넣으면 최신 릴리스를 응용 프로그램 폴더에 설치하고 엽니다. 터미널로 내려받은 파일에는 macOS의 격리 속성이 붙지 않아서, 미공증 앱이어도 “확인 없이 열기” 단계 없이 바로 열립니다.

```bash
v=$(curl -fsSL https://api.github.com/repos/gord1128/Saetgil/releases/latest | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p') \
  && curl -fL -o /tmp/Saetgil.zip "https://github.com/gord1128/Saetgil/releases/download/v$v/Saetgil-$v.zip" \
  && ditto -x -k /tmp/Saetgil.zip /Applications && rm /tmp/Saetgil.zip && open /Applications/Saetgil.app
```

처음 설치할 때만 쓰면 됩니다. 이후 업데이트는 앱이 알아서 확인합니다(설정 › 일반 › 업데이트).

### 브라우저로 내려받아 설치

1. [GitHub Releases](https://github.com/gord1128/Saetgil/releases/latest)에서 `Saetgil-<버전>.zip`을 내려받아 압축을 풉니다.
2. `Saetgil.app`을 **응용 프로그램(`/Applications`)** 폴더로 옮깁니다. *(다른 위치에서 실행하면 브라우저 확장과 로그인 시 열기가 동작하지 않습니다.)*
3. 미공증 앱이므로 처음 열 때 macOS가 실행을 막습니다. **시스템 설정 › 개인정보 보호 및 보안 › “확인 없이 열기”**를 누르거나, 터미널에서 아래 명령으로 격리 속성을 제거한 뒤 여세요.

```bash
xattr -dr com.apple.quarantine /Applications/Saetgil.app
```

## 브라우저 확장 추가

1. 앱을 처음 열면 **브라우저 확장 설치 안내** 시트가 뜹니다.
2. **확장 페이지 열기**를 누릅니다(일부 브라우저에서 열리지 않으면 주소가 클립보드에 복사되니 주소창에 붙여넣으세요).
3. 확장 관리 페이지 오른쪽 위의 **개발자 모드**를 켠 뒤, 시트에 보이는 **Extension** 폴더를 페이지 위로 끌어다 놓습니다.

## 서버 설정 (선택)

- **기본 우회는 서버가 필요 없습니다.** DNS 오염·SNI 분할·경고 페이지 우회는 외부 서버 없이 로컬에서 동작합니다.
- IP 차단이나 HTTP 451(한국 접속 제한) 사이트를 열 때만 **설정 › 연결**에서 본인의 WireGuard `.conf` 파일을 가져오거나 외부 HTTPS/Tailnet 프록시를 등록하세요.

## 제거

**설정 › 일반 › 샛길 제거…**를 누르면 앱·백그라운드 서비스·브라우저 연결 파일·로그인 항목을 지우고 샛길이 종료됩니다. 확인 창에서 **설정, WireGuard 구성, 기록도 지우기**를 켜면 설정·WireGuard 키·로그까지 지웁니다. 앱을 열 수 없을 때는 번들에 포함된 제거 스크립트를 터미널에서 실행하세요.

```bash
bash /Applications/Saetgil.app/Contents/Resources/uninstall.sh          # 설정·기록은 유지
bash /Applications/Saetgil.app/Contents/Resources/uninstall.sh --purge  # 설정·WireGuard 키·로그까지 모두 삭제
```

그다음 각 브라우저의 확장 페이지(`chrome://extensions`)에서 샛길 확장을 삭제하세요. 스크립트로 제거했고 **로그인 시 열기**를 켰었다면 **시스템 설정 › 일반 › 로그인 항목 및 확장 프로그램**에서 샛길 항목도 정리하세요.

## 기록과 진단 정보

- 복구한 사이트 주소와 시각은 이 Mac의 `~/Library/Logs/Saetgil/recovery.log`에만 남습니다. **설정 › 기록**에서 기록을 끄거나 지울 수 있습니다.
- 문제를 알릴 때는 **설정 › 기록 › 진단 정보 › 복사**로 버전·상태·횟수를 붙여 넣으세요. 사이트 주소·서버 주소·키·암호는 들어가지 않습니다.

## 안내 및 주의 사항

- **VPN이나 익명 도구가 아닙니다.** 기본 우회(DoH·SNI 분할) 사용 시 **사용자의 실제 IP 주소가 방문 사이트에 그대로 보입니다.**
- **공용 서버를 제공하지 않습니다.** IP 차단·451 우회용 WireGuard·프록시 서버는 사용자가 직접 준비해야 합니다(BYO).
- 관련 법령을 준수하는 범위에서 **사용자 본인의 책임**으로 사용하세요.

---

## 개발자 문서

로컬 Rust 데몬(`saetgild`), Chromium MV3 확장(`extension/`), SwiftUI/AppKit 메뉴바 앱(`Saetgil.app`, 예전 이름 FreeDNS)으로 구성됩니다.

## 구성 요소

| 구성 | 경로 | 역할 |
|---|---|---|
| Rust 코어 데몬 | `crates/saetgil-core` | 로컬 HTTP/CONNECT 프록시, DNS 오염 판정, DoH 복구, ClientHello SNI 분할, 451 세션, IPC/상태 서버, 워치독 |
| 벤치마크/E2E | `crates/saetgil-bench` | 성능(A/A, 처리량), 목 DPI RST, 451, 워치독, 헤드리스 E2E(기본 Aside, `SAETGIL_BENCH_BROWSER`로 다른 Chromium 브라우저 지정) 검증 |
| 브라우저 확장 | `extension/` | Chromium 브라우저(Aside, Chrome, Brave, Arc, Edge, Vivaldi, Chromium) MV3. PAC 동적 적용, 원본 프록시 백업/복원, 451 감지/서킷브레이커, 상태 팝업 |
| macOS 앱 | `macos/SaetgilApp` | SwiftUI 메뉴바(`Saetgil.app`) + 시스템 스타일 메인·설정·온보딩 창, LaunchAgent 관리 |
| 빌드 스크립트 | `scripts/build-app.sh` | `/Applications/Saetgil.app` 설치(기존 FreeDNS.app은 LaunchAgent 이전 후 제거), 릴리스 빌드 및 `.app` 조립/서명 (`--out` / `APP_PATH`로 staging 지원) |

## 연결 판정·복구 사다리

1. **제외 대역(Stage-0 직통)**: `localhost`/`*.localhost`, 단일 레이블 호스트, `.local`, `.ts.net`, 사설·Tailnet 대역, `scutil --dns` 기본 섹션의 Supplemental/Scoped Split DNS 접미사 및 사용자 제외 도메인은 PAC가 애초에 `DIRECT`로 보내며, 프록시 자체도 모든 호스트에 대해 루프백·`0.0.0.0`·사설·링크로컬 목적지를 403으로 거부합니다(Tailnet IP는 허용; `allow_test_loopback`는 테스트 전용). IP 리터럴은 DNS 검사만 건너뛰고 목적지 정책을 따릅니다.
2. **오염 판정 및 DoH 복구**: 시스템 DNS 응답에 쓸 수 있는 공인 IP가 하나도 없거나(사설/예약 대역, Tailnet CGNAT 제외), A 레코드가 전부 사설이거나, 설정된 차단 IP가 섞여 있으면 `1.1.1.1`/`8.8.8.8`(실패 시 `9.9.9.9`, 둘 다 닿지 않으면 같은 서버의 IPv6 주소) IP-literal DoH로 재조회해 검증된 공인 IP로 연결합니다(긍정 캐시 60s, 일시 오류 30s, 반복 무변화 120s). 업스트림마다 연속 3회 전송 실패(시간 초과·연결 불가, 업스트림당 5초 상한)면 30초간 순서 맨 뒤로 밀리고, 네트워크가 바뀌면 초기화됩니다. 같은 계열의 공인 IP 옆에 섞인 `::`(IPv6 억제)나 사설 레코드는 걸러내고 그대로 직통합니다. 응답이 전부 `0.0.0.0`/`::`이거나 `0.0.0.0` A 레코드에 공인 AAAA만 붙어 있으면(A만 거르는 차단 목록) 사용자 DNS 차단으로 보고 DoH로 우회하지 않고 403을 돌려줍니다. 평문 HTTP도 CONNECT와 같은 판정(DoH 재시도, 아니면 403)을 따릅니다.
3. **ECONNREFUSED / TLS RST·무응답 복구**:
   - 연결 시작 시 `tee_buf`에 ClientHello를 적재합니다. RST가 오면 같은 IP에 SNI 기준 2-레코드 분할(`LOCAL_SPLIT`) → DoH로 찾은 새 IP에 분할 ClientHello → 외부 서버(`Stage-2`, DoH 주소 우선) 순으로 복구합니다. 완전한 ClientHello에 4초간 응답이 없으면(blackhole) 원래 연결은 그대로 두고 같은 IP에 분할 ClientHello 연결을 하나 더 열어 5초 동안 먼저 답하는 쪽을 씁니다. 원래 연결이 이기면 느린 서버일 뿐이므로 분할 호스트로 기억하지 않습니다(`recovery.log` `blackhole origin`). 0-RTT `early_data`는 복구하지 않습니다.
   - 분할이 통한 호스트는 20분간 기억(`known_split_hosts`, 최대 512개)해 다음 연결부터 처음부터 분할해 보냅니다. 네트워크 변경·세션 초기화 시 비웁니다.
   - 모든 후보가 ECONNREFUSED이면(라우팅 불가한 주소 계열은 무시) DoH 재조회 → Stage-2 순으로 복구합니다. 연결 시간 초과(IP 차단)는 외부 서버가 있으면 같은 IP로 서버를 거쳐 연결하고, 서버가 열리면 10분간 기억해 이후 연결은 시간 초과를 기다리지 않고 바로 서버로 보냅니다(`known_ip_block`; 80/443 외 포트는 `호스트:포트`로 따로 기억). 서버가 없으면 502로 끝나며, 같은 기억으로 확장 팝업이 해당 사이트에서 "IP 차단, 외부 서버 필요"를 표시합니다(`host_failure` IPC).
   - 복구 사건은 `~/Library/Logs/Saetgil/recovery.log`에 `ts host trigger result ms` 한 줄씩 남습니다(0600, 512KB 넘으면 `.1` 1세대 회전). `config.json`의 `recovery_log_enabled: false`(설정 › 기록 › 복구 기록 남기기)면 남기지 않으며, `clear_recovery_log` IPC가 두 세대를 모두 지웁니다.
4. **HTTP 451 세션 테이블**: 브라우저 확장이 `main_frame` GET 451을 감지하거나, 같은 사이트 안의 지역 제한 안내 페이지(`/unavailable`, `/geo-blocked`, `/region-restricted` 등)로 가는 `main_frame` GET 리디렉션을 감지하면 `register_451`을 보내 기본 10분(600초, 슬라이딩 갱신) TTL 동안 해당 호스트를 외부 서버로 우회합니다. 451은 탭을 새로고침하고, 리디렉션은 탭을 원래 주소로 다시 보냅니다. 다른 사이트로 가는 리디렉션은 무시합니다. 첫 복구 연결을 `recovery.log`에 기록합니다(`trigger=http_451 result=stage2`). 외부 서버가 설정돼 있지 않으면 등록을 거부(`no external proxy`, 5분 쿨다운)하고, WireGuard 터널이 연결 중이거나 끊어져 있으면 거부(`exit unavailable`, 60초 쿨다운)하며 팝업에 "이 사이트: 접속 제한"을 표시합니다. 서버를 거쳐도 다시 막히면(서버 나라도 막는 사이트) 등록을 풀고 5분 쉽니다.
5. **평문 HTTP 경고 리다이렉트**: ISP 필터는 차단 호스트의 평문 HTTP에 경고 페이지 리다이렉트를 끼워 넣습니다(`warning.or.kr`, 저작권 차단 `warninge.kcopa.or.kr`·`warning.kcopa.or.kr`, 게임물 차단 `gracwarning.or.kr`). `Host` 변형(끝 점·대소문자·분할)은 실측상 거의 통과하지 못하므로, GET/HEAD 응답이 이 리다이렉트면 같은 주소의 `https://`로 307을 돌려줘 3번의 SNI 분할 경로로 보냅니다(`http_https_upgrade` 메트릭, `recovery.log` `trigger=http_warning result=https_upgrade`).
6. **외부 서버 (Stage-2)**: 내장 WireGuard 서버 또는 HTTP(S) 프록시. WireGuard는 별도 프로세스나 시스템 VPN 없이 데몬 안에서 돌며(boringtun + smoltcp 사용자 공간 TCP), 위 복구 경로가 고른 연결만 터널로 보내고 나머지는 계속 직통합니다. 앱의 "WireGuard 서버"에서 `.conf`(예: Proton VPN 무료 일본 서버)를 가져오면 `Application Support/Saetgil/wireguard/exit.conf`(`0600`, 디렉터리 `0700`)에 저장되고 `wireguard_exit_enabled`가 켜집니다. 둘 다 설정돼 있으면 WireGuard가 우선합니다. 핸드셰이크가 5초 안에 성립하지 않으면 서버 연결은 바로 실패합니다.

## 보안 및 상태 계약

- **IPC (`ui.sock` / `nm.sock`)**: 실행 디렉터리 `0700`, 소켓 `0600`, `daemon.lock`(`flock`)으로 단일 인스턴스를 보장하고 `LOCAL_PEERTOKEN` + `SecCodeCopySigningInformation` CDHash/번들로 피어를 검증합니다.
- **상태 서버 (`/status`)**: `127.0.0.1:43127~43129`, `Host` 검증 + 확장 Origin 고정 + `X-Saetgil-Challenge`에 대한 `SHA-256(status_token:challenge)` 증명으로 로컬 포트 선점 스푸핑을 차단합니다. 확장은 Native Messaging으로 `status_token`을 받기 전에는 HTTP `/status` 응답을 수용하지 않습니다. 동시 연결 32개, 요청 수신 0.5초 제한이며 확장은 포트를 두 바퀴 시도합니다. 워치독은 이 포트가 아니라 소유자 전용 `ui.sock`으로 생존을 확인하므로, 다른 로컬 사용자가 연결 슬롯을 점유해도 정상 데몬이 강제 종료되지 않습니다.
- **에폭(`boot_id`) + `generation` + `config_revision`**: Split DNS 변화는 `config_revision`만 올려 리스너를 유지하고, `boot_id`로 데몬 재시작과 낡은 응답 역행을 구분합니다.
- **설정·비밀번호**: `config.json`은 `0600` atomic rename으로 저장하며(디렉터리 `0700`), 외부 프록시 비밀번호도 이 파일에 함께 보관합니다. WireGuard 개인 키는 `wireguard/exit.conf`(`0600`)에만 있고 로그·상태·오류 메시지에 나오지 않습니다. Keychain은 사용하지 않습니다. 손상된 설정은 `.json.corrupt`로 백업한 뒤 비활성(`enabled_on_startup: false`) 상태로 기동합니다.
- **업데이트**: 앱은 GitHub 최신 릴리스의 `Saetgil-<버전>.zip.sig`(Ed25519 서명, `saetgil-update-v1\n<버전>\n<zip SHA-256>\n`)가 `Info.plist`의 `SaetgilUpdatePublicKeys` 중 하나로 검증될 때만 설치 스크립트를 실행합니다. 서명 없는 릴리스는 업데이트로 제안하지 않습니다(1.1.x는 `.sha256`만 확인). 키는 두 개입니다.
  - **릴리스 키**(목록 첫 번째): `v*` 태그 실행만 쓸 수 있는 GitHub `release` 환경의 `SAETGIL_UPDATE_SIGNING_KEY` 비밀값. 릴리스 워크플로가 태그마다 자동 서명하고, 패키지 안 키 목록으로 다시 검증한 뒤 올립니다.
  - **복구 키**(두 번째): GitHub에 두지 않고 개발자만 오프라인으로 보관합니다. 릴리스 키를 잃거나 유출되면 새 키를 만들어 목록 첫 번째와 환경 비밀값을 바꾸고, 그 릴리스를 `bash scripts/sign-release.sh <버전>`으로 복구 키 서명으로 바꿔 올립니다. 이미 설치된 앱은 복구 키로 그 릴리스를 받고, 그다음부터는 새 릴리스 키를 씁니다.
  - 1.2.0·1.2.1은 첫 번째 키 하나만 압니다. GitHub 계정 전체를 빼앗기면 릴리스 키로 서명할 수 있으므로 계정 2단계 인증이 전제입니다.

## 개발·테스트·staging 빌드

```bash
# 확장 테스트
node --test extension/tests/background.test.cjs

# Rust 워크스페이스 테스트
cargo test --locked --offline --workspace

# Swift 순수 로직 테스트, 제거 스크립트 테스트(가짜 HOME·launchctl)
bash scripts/test-swift.sh
bash scripts/tests/uninstall-test.sh

# 비파괴 staging 앱 빌드 (설치본 /Applications/Saetgil.app 무변경)
APP_PATH="$PWD/target/staging-qa/Saetgil.app" bash scripts/build-app.sh
codesign --verify --deep --strict "$PWD/target/staging-qa/Saetgil.app"
```

## LaunchAgent·로그·문제 해결

- **실행 파일/런타임 경로**: `~/Library/Application Support/Saetgil/` (`config.json`, `run/ui.sock`, `run/nm.sock`, `run/daemon.pid`, `run/status.port`, `run/daemon.lock`)
- **LaunchAgent 로그 경로**: `~/Library/Logs/Saetgil/daemon.log`, `~/Library/Logs/Saetgil/watchdog.log`
- **강제 정리**: LaunchAgent 해제(`launchctl bootout gui/$(id -u)/dev.hyeonm9.saetgil.watchdog` 및 `dev.hyeonm9.saetgil.daemon`) 후 `saetgild ctl quit`으로 정상 종료할 수 있습니다.
- **제거**: 설정 › 일반 › 샛길 제거…는 `SMAppService` 로그인 항목을 해제한 뒤 번들의 `uninstall.sh`(확인 창에서 고르면 `--purge`)를 별도 세션으로 실행합니다. `bash scripts/uninstall.sh`(앱 번들 `Contents/Resources/uninstall.sh`에도 포함)는 LaunchAgent·앱(`Saetgil.app`, 남아 있으면 예전 `FreeDNS.app`도)·데몬·네이티브 메시징 매니페스트(Chromium 브라우저(Aside, Chrome, Brave, Arc, Edge, Vivaldi, Chromium))·확장 사본·런타임 파일·캐시(`~/Library/Caches/Saetgil`)·`UserDefaults`(`dev.hyeonm9.saetgil`)를 지웁니다. `config.json`(외부 프록시 비밀번호 포함)과 로그는 남기며, `--purge`면 함께 지웁니다. `--dry-run`으로 먼저 확인할 수 있습니다. 브라우저 확장은 사용자가 직접 정리해야 하고, 스크립트만 실행했다면 `SMAppService` 로그인 항목도 직접 정리해야 합니다.
