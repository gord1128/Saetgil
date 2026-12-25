# 샛길 (Saetgil)

macOS에서 DNS 오염, SNI 차단, HTTP 451을 우회하는 로컬 프록시와 브라우저 확장입니다. 시스템 DNS 설정은 건드리지 않습니다.

## 요구 사항

- Apple Silicon Mac(M1 이상), macOS 15.0 이상
- Chromium 계열 브라우저(Aside, Google Chrome, Brave, Arc, Microsoft Edge, Vivaldi, Chromium). Safari와 Firefox는 지원하지 않습니다.

## 설치

터미널에 아래 명령을 붙여 넣으면 최신 릴리스를 `/Applications`에 설치하고 실행합니다.

```bash
v=$(curl -fsSL https://api.github.com/repos/gord1128/Saetgil/releases/latest | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p') \
  && curl -fL -o /tmp/Saetgil.zip "https://github.com/gord1128/Saetgil/releases/download/v$v/Saetgil-$v.zip" \
  && ditto -x -k /tmp/Saetgil.zip /Applications && rm /tmp/Saetgil.zip && open /Applications/Saetgil.app
```

샛길은 Apple 공증을 받지 않은 앱이지만, 터미널로 받은 파일에는 macOS 격리 속성이 붙지 않아서 "확인 없이 열기"를 거치지 않고 바로 열립니다. 이 명령은 처음 설치할 때만 쓰면 되고, 업데이트는 앱이 알아서 확인합니다(설정 › 일반 › 업데이트).

브라우저로 받고 싶다면 [Releases](https://github.com/gord1128/Saetgil/releases/latest)에서 `Saetgil-<버전>.zip`을 받아 압축을 풀고 `Saetgil.app`을 `/Applications`로 옮기세요. 다른 위치에서 실행하면 브라우저 확장과 로그인 시 열기가 동작하지 않습니다. 이렇게 받은 앱은 처음 열 때 macOS가 막습니다. 시스템 설정 › 개인정보 보호 및 보안에서 "확인 없이 열기"를 누르거나, 아래 명령을 실행한 뒤 여세요.

```bash
xattr -dr com.apple.quarantine /Applications/Saetgil.app
```

## 브라우저 확장 추가

1. 앱을 처음 열면 브라우저 확장 설치 안내가 뜹니다.
2. "확장 페이지 열기"를 누릅니다. 페이지가 안 열리는 브라우저도 있는데, 그럴 때는 주소가 클립보드에 복사되니 주소창에 붙여 넣으세요.
3. 확장 관리 페이지 오른쪽 위에서 개발자 모드를 켜고, 안내 창에 보이는 Extension 폴더를 페이지 위로 끌어다 놓습니다.

## 서버 설정 (선택)

DNS 오염, SNI 분할, 경고 페이지 우회는 서버 없이 이 Mac 안에서 처리합니다. 서버가 필요한 건 IP가 막혔거나 한국 접속을 제한하는 사이트(HTTP 451, "일본에서만 이용 가능" 안내, radiko·TVer 등)뿐입니다. 그런 사이트를 쓰려면 메뉴 막대나 설정 › 연결에서 VPN Gate를 고르거나, 본인의 WireGuard `.conf` 파일을 가져오거나 HTTPS/Tailnet 프록시를 등록하세요.

VPN Gate는 쓰쿠바대 연구용 무료 서버로, 가입이나 별도 설정 파일 없이 쓸 수 있습니다. 일본 대학 서버를 먼저 쓰고 모두 실패하면 일본 개인 회선 서버로 넘어가며, 지금 어느 쪽에 연결됐는지 앱 화면과 메뉴에 표시됩니다. 특정 서버를 쓰고 싶으면 설정 › 연결의 "VPN Gate 서버"에서 고르세요. 고른 서버에 연결할 수 없으면 다른 서버로 넘어가고 그 사실을 같은 곳에 표시하며, "다시 시도"로 고른 서버에 다시 붙어 볼 수 있습니다. 개인 회선 서버를 쓰고 싶지 않으면 "대학 서버만"을 켜세요. 이때 대학 서버가 모두 안 되면 서버 없이 지냅니다. 다만 VPN Gate 서버 운영자는 접속 기록을 남기고, 개인 회선 서버의 운영자는 접속한 사이트 주소를 볼 수 있습니다.

서버가 꺼져 있을 때 막힌 사이트에서 확장 아이콘을 누르면 "서버 켜기…" 버튼이 나오고, 누르면 이 설정 화면이 열립니다.

## 제거

설정 › 일반 › 샛길 제거…를 누르면 앱, 백그라운드 서비스, 브라우저 연결 파일, 로그인 항목을 지우고 종료합니다. 확인 창에서 "설정, WireGuard 구성, 기록도 지우기"를 켜면 설정과 WireGuard 키, 로그도 같이 지웁니다.

앱이 열리지 않으면 번들에 든 제거 스크립트를 실행하세요.

```bash
bash /Applications/Saetgil.app/Contents/Resources/uninstall.sh          # 설정·기록은 유지
bash /Applications/Saetgil.app/Contents/Resources/uninstall.sh --purge  # 설정·WireGuard 키·로그까지 모두 삭제
```

브라우저에 설치한 샛길 확장은 각 브라우저의 확장 페이지(`chrome://extensions`)에서 직접 지워야 합니다. 스크립트로 제거했고 로그인 시 열기를 켜 두었다면, 시스템 설정 › 일반 › 로그인 항목 및 확장 프로그램에서도 샛길을 빼 주세요.

## 기록과 진단 정보

샛길이 우회한 사이트 주소와 시각은 이 Mac의 `~/Library/Logs/Saetgil/recovery.log`에만 남습니다. 설정 › 기록에서 기록을 끄거나 지울 수 있습니다.

문제를 제보할 때는 같은 화면의 진단 정보 › 복사로 버전, 상태, 횟수를 붙여 주세요. 사이트 주소, 서버 주소, 키, 암호는 들어가지 않습니다.

## 주의

샛길은 VPN이나 익명화 도구가 아닙니다. 기본 우회(DoH, SNI 분할)를 쓸 때는 방문한 사이트에 실제 IP 주소가 그대로 보입니다. 샛길이 운영하는 서버는 없으니 IP 차단이나 451 우회에는 VPN Gate를 고르거나 본인의 WireGuard·프록시 서버를 쓰세요. VPN Gate 서버 운영자는 접속 기록을 남깁니다. 관련 법령을 지키는 범위에서 본인 책임으로 사용하세요.

---

## 개발자 문서

로컬 Rust 데몬(`saetgild`), Chromium MV3 확장(`extension/`), SwiftUI/AppKit 메뉴 막대 앱(`Saetgil.app`, 예전 이름 FreeDNS)으로 이뤄져 있습니다.

### 구성 요소

| 구성 | 경로 | 역할 |
|---|---|---|
| Rust 코어 데몬 | `crates/saetgil-core` | 로컬 HTTP/CONNECT 프록시, DNS 오염 판정, DoH 복구, ClientHello SNI 분할, 451 세션, IPC/상태 서버, 워치독 |
| 벤치마크/E2E | `crates/saetgil-bench` | 성능(A/A, 처리량), 목 DPI RST, 451, 워치독, 헤드리스 E2E(기본 Aside, `SAETGIL_BENCH_BROWSER`로 다른 Chromium 브라우저 지정) 검증 |
| 브라우저 확장 | `extension/` | Chromium 브라우저(Aside, Chrome, Brave, Arc, Edge, Vivaldi, Chromium) MV3. PAC 동적 적용, 원본 프록시 백업/복원, 451 감지/서킷브레이커, 상태 팝업 |
| macOS 앱 | `macos/SaetgilApp` | SwiftUI 메뉴 막대 앱(`Saetgil.app`)과 메인·설정·온보딩 창, LaunchAgent 관리 |
| 빌드 스크립트 | `scripts/build-app.sh` | `/Applications/Saetgil.app` 설치(기존 FreeDNS.app은 LaunchAgent 이전 후 제거), 릴리스 빌드 및 `.app` 조립/서명 (`--out` / `APP_PATH`로 staging 지원) |

### 연결 판정과 복구 순서

#### 1. 제외 대역 (Stage-0 직통)

`localhost`/`*.localhost`, 단일 레이블 호스트, `.local`, `.ts.net`, 사설·Tailnet 대역, `scutil --dns` 기본 섹션의 Supplemental/Scoped Split DNS 접미사, 사용자 제외 도메인은 PAC가 처음부터 `DIRECT`로 보냅니다. 프록시도 모든 호스트에 대해 루프백, `0.0.0.0`, 사설, 링크로컬 목적지를 403으로 거부합니다(Tailnet IP는 허용, `allow_test_loopback`은 테스트 전용). IP 리터럴은 DNS 검사만 건너뛰고 같은 목적지 정책을 따릅니다.

#### 2. 오염 판정과 DoH 복구

시스템 DNS 응답에 쓸 수 있는 공인 IP가 하나도 없거나(사설/예약 대역, Tailnet CGNAT 제외), A 레코드가 전부 사설이거나, 설정된 차단 IP가 섞여 있으면 `1.1.1.1`/`8.8.8.8`(실패하면 `9.9.9.9`, 둘 다 닿지 않으면 같은 서버의 IPv6 주소)에 IP 리터럴 DoH로 다시 물어 검증된 공인 IP로 연결합니다. 캐시는 정상 응답 60초, 일시 오류 30초, 반복해도 바뀌지 않는 응답 120초입니다.

업스트림마다 전송이 3번 연속 실패하면(시간 초과나 연결 불가, 업스트림당 5초 상한) 30초 동안 순서 맨 뒤로 밀리고, 네트워크가 바뀌면 초기화됩니다. 같은 계열의 공인 IP 옆에 섞인 `::`(IPv6 억제)나 사설 레코드는 걸러 내고 그대로 직통합니다. 응답이 전부 `0.0.0.0`/`::`이거나 `0.0.0.0` A 레코드에 공인 AAAA만 붙어 있으면(A만 거르는 차단 목록) 사용자가 일부러 막은 것으로 보고 DoH로 우회하지 않고 403을 돌려줍니다. 평문 HTTP도 CONNECT와 같은 판정(DoH 재시도, 아니면 403)을 따릅니다.

#### 3. ECONNREFUSED, TLS RST, 무응답 복구

연결을 시작할 때 ClientHello를 `tee_buf`에 담아 둡니다. RST가 오면 같은 IP에 SNI 기준 2-레코드 분할(`LOCAL_SPLIT`), DoH로 찾은 새 IP에 분할 ClientHello, 외부 서버(`Stage-2`, DoH 주소 우선) 순서로 복구합니다. 완전한 ClientHello에 4초 동안 응답이 없으면(blackhole) 원래 연결은 그대로 두고 같은 IP에 분할 ClientHello 연결을 하나 더 열어, 5초 안에 먼저 답하는 쪽을 씁니다. 원래 연결이 이기면 느린 서버였을 뿐이므로 분할 호스트로 기억하지 않습니다(`recovery.log` `blackhole origin`). 0-RTT `early_data`는 복구하지 않습니다.

분할로 열린 호스트는 `known_split_hosts`(최대 512개)에 기억해 다음 연결부터 처음부터 분할해 보냅니다. RST로 복구된 호스트는 6시간(진행 중 중복 RST 방지용 임시 표시는 30초), blackhole 레이스로 열린 호스트는 20분 기억하며, 같은 등록 도메인에서 서로 다른 호스트 2개 이상이 RST 분할을 쓰면(공용 CDN/호스팅과 `co.kr` 같은 다단 ccSLD 제외) 해당 도메인을 함께 승격해 하위 호스트도 첫 연결부터 분할합니다. 분할 연결이 실패하면 해당 호스트와 승격된 도메인 기억을 지우고, 네트워크가 바뀌거나 세션을 초기화하면 비웁니다.

후보 주소가 모두 ECONNREFUSED면(라우팅할 수 없는 주소 계열은 무시) DoH 재조회, Stage-2 순서로 복구합니다. 연결 시간 초과(IP 차단)는 외부 서버가 있으면 같은 IP로 서버를 거쳐 연결하고(서버 터널 연결 제한 5초), 서버로 열리면 10분 동안 기억해 그다음 연결은 시간 초과를 기다리지 않고 바로 서버로 보냅니다(`known_ip_block`, 80/443이 아닌 포트는 `호스트:포트`로 따로 기억). 서버 연결도 실패하면 같은 호스트는 30초 동안 Stage-2 재시도를 쉬어 원서버 장애 때 연결마다 길게 묶이지 않게 합니다. 서버가 없으면 502로 끝나고, 확장 팝업이 같은 기억을 써서 그 사이트에 "IP 차단, 외부 서버 필요"를 표시합니다(`host_failure` IPC).

복구할 때마다 `~/Library/Logs/Saetgil/recovery.log`에 `ts host trigger result ms` 한 줄을 남깁니다(0600, 512KB를 넘으면 `.1`로 한 세대만 보관). `config.json`의 `recovery_log_enabled`가 `false`면(설정 › 기록 › 복구 기록 남기기) 남기지 않고, `clear_recovery_log` IPC는 두 세대를 모두 지웁니다.

#### 4. HTTP 451 세션 테이블

확장이 `main_frame` GET 451을 보거나, 같은 사이트 안의 지역 제한 안내 페이지(`/unavailable`, `/geo-blocked`, `/region-restricted` 등)로 가는 `main_frame` GET 리디렉션을 보면 `register_451`을 보냅니다. 그러면 그 호스트를 기본 10분(600초, 쓸 때마다 연장) 동안 외부 서버로 보냅니다. 451이면 탭을 새로 고치고, 리디렉션이면 탭을 원래 주소로 다시 보냅니다. 다른 사이트로 가는 리디렉션은 무시합니다. 첫 복구 연결은 `recovery.log`에 남깁니다(`trigger=http_451 result=stage2`).

외부 서버가 없으면 등록을 거부하고(`no external proxy`, 5분 쿨다운), WireGuard 터널이 연결 중이거나 끊겨 있어도 거부하며(`exit unavailable`, 60초 쿨다운) 팝업에 "이 사이트: 접속 제한"을 표시합니다. 서버 경유 연결에 실패하면 `recovery.log`에 `trigger=http_451 result=fail`을 남기고, 서버를 거쳐도 다시 막히면(서버가 있는 나라도 막는 사이트) 등록을 풀고 5분 쉽니다.

451을 주지 않는 지역 제한은 세 가지로 잡습니다.

- 페이지는 200으로 열리고 뒤의 API가 나라를 가리는 서비스는 그 API 호스트(`GEO_GATE_HOSTS`: radiko `api.radiko.jp`, TVer·Locipo `playback.api.streaks.jp`, TELASA `www.telasa.jp`)만 처음부터 서버로 보냅니다. 음성·영상은 직통입니다. 서버가 없거나 연결에 실패하면 직통으로 넘어갑니다(`recovery.log` `trigger=geo_gate result=stage2`).
- `main_frame` GET이 403이나 412면 확장이 그 페이지의 제목과 본문 앞 4,000자를 읽어, 지역 제한 문구가 있으면 451과 같은 절차로 서버를 거쳐 다시 엽니다. 읽은 내용은 저장하거나 보내지 않습니다. `.jp` 사이트는 이유를 밝히지 않는 CloudFront 차단 페이지도 지역 제한으로 봅니다.
- radiko의 해외 안내 화면(`#!/out`)에 있는 탭은 서버가 켜져 있으면 첫 화면으로 다시 엽니다. 이미 일본 지역으로 인식된 탭은 쿨다운과 상관없이 바로 엽니다.

뒤의 두 경우는 VPN Gate가 아직 서버를 찾는 중이면 최대 1분 동안 5초마다 다시 확인하고, 연결되면 탭이 그대로일 때만 다시 엽니다.

VPN Gate는 일본 서버만 쓰므로 일본에서 열리는 사이트만 풀립니다. VPN을 따로 막는 서비스(예: ABEMA)는 열리지 않습니다.

#### 5. 평문 HTTP 경고 리다이렉트

ISP 필터는 차단 호스트의 평문 HTTP 응답에 경고 페이지 리다이렉트를 끼워 넣습니다(`warning.or.kr`, 저작권 차단 `warninge.kcopa.or.kr`·`warning.kcopa.or.kr`, 게임물 차단 `gracwarning.or.kr`). `Host`를 바꾸는 방법(끝 점, 대소문자, 분할)은 실제로 재 보니 거의 통하지 않았습니다. 그래서 GET/HEAD 응답이 이 리다이렉트면 같은 주소의 `https://`로 307을 돌려줘 3번의 SNI 분할 경로를 타게 합니다(`http_https_upgrade` 메트릭, `recovery.log` `trigger=http_warning result=https_upgrade`).

#### 6. 외부 서버 (Stage-2)

내장 WireGuard, VPN Gate(OpenVPN TCP), HTTP(S) 프록시 중 하나를 씁니다. WireGuard와 VPN Gate는 별도 프로세스나 시스템 VPN 없이 데몬 안에서 같은 smoltcp 사용자 공간 TCP 펌프로 돌며, 위 복구 경로가 고른 연결만 터널로 보내고 나머지는 계속 직통합니다. 앱의 "WireGuard 서버"에서 `.conf`(예: Proton VPN 무료 일본 서버)를 가져오면 `Application Support/Saetgil/wireguard/exit.conf`(`0600`, 디렉터리 `0700`)에 저장하고 `wireguard_exit_enabled`를 켭니다. VPN Gate를 고르면 `vpngate_exit_enabled`를 켜고, 서버 목록(`/usr/bin/curl`로 받아 `Application Support/Saetgil/vpngate/servers.csv`, `0600`에 6시간 캐시)에서 대학 서버를 먼저, 실패하면 개인 회선 서버를 씁니다. 서버를 거쳐도 451이면 확장이 `exit_blocked`로 다른 서버를 요청합니다(호스트당 10분에 두 번까지). 둘 이상 설정돼 있으면 데몬은 WireGuard, VPN Gate, 프록시 순서로 우선합니다. WireGuard 핸드셰이크가 5초 안에 맺어지지 않으면 서버 연결은 바로 실패합니다.

### 보안과 상태 처리

`ui.sock`과 `nm.sock`은 실행 디렉터리 `0700`, 소켓 `0600`으로 만들고, `daemon.lock`(`flock`)으로 데몬을 하나만 띄웁니다. 소켓에 붙는 프로세스는 `LOCAL_PEERTOKEN`과 `SecCodeCopySigningInformation`으로 CDHash와 번들을 확인합니다.

상태 서버(`/status`)는 `127.0.0.1:43127~43129`에서 돌고, `Host` 검증, 확장 Origin 고정, `X-Saetgil-Challenge`에 대한 `SHA-256(status_token:challenge)` 증명으로 다른 로컬 프로세스가 포트를 먼저 잡아 흉내 내는 것을 막습니다. 확장은 Native Messaging으로 `status_token`을 받기 전에는 HTTP `/status` 응답을 믿지 않습니다. 동시 연결은 32개, 요청 수신은 0.5초로 제한하고, 확장은 포트를 두 바퀴 돌며 시도합니다. 워치독은 이 포트가 아니라 소유자만 쓸 수 있는 `ui.sock`으로 데몬이 살아 있는지 확인하므로, 다른 로컬 사용자가 연결 슬롯을 차지해도 멀쩡한 데몬이 강제로 꺼지지 않습니다.

Split DNS가 바뀌면 `config_revision`만 올려 리스너를 그대로 두고, `boot_id`로 데몬 재시작과 늦게 도착한 옛 응답을 구분합니다(`generation`과 함께 씀).

`config.json`은 `0600`으로 atomic rename 저장하고(디렉터리 `0700`), 외부 프록시 비밀번호도 이 파일에 들어 있습니다. WireGuard 개인 키는 `wireguard/exit.conf`(`0600`)에만 있고 로그, 상태, 오류 메시지에 나오지 않습니다. 앱은 Keychain을 쓰지 않습니다. 설정 파일이 깨져 있으면 `.json.corrupt`로 백업한 뒤 꺼진 상태(`enabled_on_startup: false`)로 시작합니다.

### 업데이트 서명

앱은 GitHub 최신 릴리스의 `Saetgil-<버전>.zip.sig`가 `Info.plist`의 `SaetgilUpdatePublicKeys` 중 하나로 검증될 때만 설치 스크립트를 실행합니다. 서명은 Ed25519이고, 서명 대상은 `saetgil-update-v1\n<버전>\n<zip SHA-256>\n`입니다. 서명이 없는 릴리스는 업데이트로 띄우지 않습니다. 1.1.x는 `.sha256`만 확인합니다.

키는 두 개입니다. 목록 첫 번째는 릴리스 키로, `v*` 태그로 실행된 워크플로만 쓸 수 있는 GitHub `release` 환경의 `SAETGIL_UPDATE_SIGNING_KEY` 비밀값에 있습니다. 릴리스 워크플로가 태그마다 이 키로 서명하고, 패키지에 든 키 목록으로 다시 검증한 다음 올립니다.

두 번째는 복구 키입니다. GitHub에는 두지 않고 개발자가 따로 보관합니다. 릴리스 키를 잃어버리거나 유출되면 새 키를 만들어 목록 첫 번째와 환경 비밀값을 바꾸고 릴리스한 뒤, `bash scripts/sign-release.sh <버전>`으로 그 릴리스의 서명을 복구 키 서명으로 바꿔 올립니다. 이미 설치된 앱은 복구 키로 그 릴리스를 받고, 그 뒤로는 새 릴리스 키를 씁니다.

1.2.0과 1.2.1은 첫 번째 키만 압니다. GitHub 계정을 통째로 빼앗기면 릴리스 키로도 서명할 수 있으니 계정에 2단계 인증을 꼭 켜 두세요.

### 개발과 테스트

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

### 경로와 문제 해결

실행 중 파일은 `~/Library/Application Support/Saetgil/`에 있습니다(`config.json`, `run/ui.sock`, `run/nm.sock`, `run/daemon.pid`, `run/status.port`, `run/daemon.lock`). LaunchAgent 로그는 `~/Library/Logs/Saetgil/daemon.log`와 `~/Library/Logs/Saetgil/watchdog.log`입니다.

강제로 정리하려면 LaunchAgent를 내리고(`launchctl bootout gui/$(id -u)/dev.hyeonm9.saetgil.watchdog`, `dev.hyeonm9.saetgil.daemon`) `saetgild ctl quit`으로 데몬을 끄면 됩니다.

설정 › 일반 › 샛길 제거…는 `SMAppService` 로그인 항목을 해제한 다음, 번들의 `uninstall.sh`를 별도 세션으로 실행합니다(확인 창에서 고르면 `--purge`). `bash scripts/uninstall.sh`(앱 번들의 `Contents/Resources/uninstall.sh`와 같음)는 LaunchAgent, 앱(`Saetgil.app`, 남아 있으면 예전 `FreeDNS.app`도), 데몬, 네이티브 메시징 매니페스트(Aside, Chrome, Brave, Arc, Edge, Vivaldi, Chromium), 확장 사본, 런타임 파일, `vpngate` 캐시, 캐시(`~/Library/Caches/Saetgil`), `UserDefaults`(`dev.hyeonm9.saetgil`)를 지웁니다. `config.json`(외부 프록시 비밀번호 포함)과 로그는 남기고, `--purge`를 주면 함께 지웁니다. `--dry-run`으로 무엇을 지울지 먼저 볼 수 있습니다. 브라우저 확장은 사용자가 직접 지워야 하고, 스크립트만 실행했다면 `SMAppService` 로그인 항목도 직접 정리해야 합니다.
