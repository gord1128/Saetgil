# VPN Gate 서버 (대학 서버 우선) Implementation Plan

> For agentic workers: REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

Goal: 가입 없이 쓰는 세 번째 서버 종류 "VPN Gate"를 추가한다. 쓰쿠바대 VPN Gate 실험의 대학 서버를 먼저 쓰고, 다 실패하면 일본 개인 회선 서버로 넘어가며, 사용자는 지금 어느 쪽인지 볼 수 있다.

Architecture: `ovpn.rs`(시제품, 커밋 4201771)의 OpenVPN 핸드셰이크·데이터 채널을 그대로 쓰고, `wg.rs`의 smoltcp Pump에서 전송 계층(boringtun+UDP)을 떼어 `Link`로 추상화해 OpenVPN도 같은 Pump를 탄다. 새 `vpngate.rs`가 서버 목록을 받아 순위를 매기고, 연결·상태 확인·실패 시 교체를 맡는 `VpnGateSlot`을 제공한다(`WgSlot`과 같은 자리). 사이트가 서버를 통해서도 451을 주면 확장이 `exit_blocked`를 보내 서버를 바꾼다.

Tech Stack: Rust (tokio, smoltcp 0.14, rustls 0.21, aes/cbc/hmac/sha1/md-5), SwiftUI/AppKit (`swiftc`, Xcode 프로젝트 없음), Chromium MV3 확장 (plain JS, `node --test`).

Spec: 별도 문서 없음. 근거는 `~/Desktop/FreeDNS-이어서-할-작업.md` 13차 항목과 2026-12-04 대화의 결정(아래 Global Constraints에 옮겨 적음).

## Global Constraints

- 관리자 권한·tun 없음. OpenVPN은 TCP만(`proto tcp*`). UDP 설정 서버는 건너뛴다.
- 나라는 일본만: `CountryShort == "JP"` (상수 `VPNGATE_COUNTRY = "JP"`, 설정 항목 아님).
- 대학 서버 = IP가 `219.100.36.0/22` 안 (whois `SoftEther-CIDR-BLK-JP`). 그 밖은 전부 "개인 회선 서버".
- 서버 목록 URL: `https://www.vpngate.net/api/iphone/` (HTTPS로 200 확인함). 캐시: config.json 옆 `vpngate/servers.csv`, 6시간 지나면 새로 받음. 받기 실패하면 오래된 캐시라도 쓴다.
- 접속 계정: 설정에 `auth-user-pass`가 있을 때만 `vpn`/`vpn`, 아니면 빈 문자열 (시제품에서 확인한 동작 유지). 옵션 문자열에 `comp-lzo` 넣지 않음.
- 서버 인증서: 체인을 `<ca>`로 검증, 이름은 무시 (시제품 `ChainOnlyVerifier` 유지).
- 서버 종류는 셋 중 하나만 켠다: WireGuard, 프록시, VPN Gate. 데몬 우선순위는 WireGuard > VPN Gate > 프록시.
- 문구 규칙: "출구" 쓰지 않고 "서버". 도박·예측 사이트 이름을 제품 문구에 쓰지 않음. README에 굵은 글씨 쓰지 않음. 설명용 힌트 줄 없음.
- `Cargo.lock`은 커밋에 포함 (CI가 `--locked`).
- Swift 타입 검사: `swiftc -parse-as-library -target arm64-apple-macosx26.0 -framework SwiftUI -framework AppKit macos/SaetgilApp/*.swift -o /tmp/x`.
- 검사 명령: `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace -- --skip test_live_`, `node --test "extension/tests/**/*.test.cjs"`, `bash scripts/test-swift.sh`, `bash scripts/tests/l10n-test.sh`.
- 실서버에 붙는 테스트는 이름을 `test_live_`로 시작 (CI에서 건너뜀). 설치된 `/Applications/Saetgil.app`은 태스크에서 건드리지 않는다.

## Review Focus

1. 처음 켰는데 오프라인이라 목록도 캐시도 없음: 상태 `error`, 문구 "서버 목록을 받지 못했습니다", 60초 뒤 재시도, 크래시·빈 루프 없음. Task 3 테스트.
2. 후보가 전부 실패: 상태 `error` "사용할 수 있는 서버가 없습니다", 60초 대기 후 쿨다운 끝난 서버부터 다시. Task 3 테스트.
3. 와이파이 전환으로 TCP가 끊김: 같은 서버에 먼저 다시 붙고, 실패하면 다음 후보. Task 3 테스트.
4. 탭 여러 개가 같은 사이트에서 동시에 451: 서버 교체는 30초에 한 번만, 나머지 `exit_blocked`는 `rotated: false`. Task 4 테스트.
5. 목록 CSV에 깨진 줄·base64 오류·UDP 전용 서버가 섞임: 그 줄만 건너뛰고 나머지는 쓴다. Task 1 테스트.

---

### Task 1: 서버 목록 파싱과 순위

Files:
- Create: `crates/saetgil-core/src/vpngate.rs`
- Modify: `crates/saetgil-core/src/main.rs` (`mod vpngate;`)

Interfaces:
- Produces:
  - `pub struct VpnGateServer { pub host_name: String, pub ip: Ipv4Addr, pub port: u16, pub score: u64, pub academic: bool, pub config_text: String }`
  - `pub fn parse_server_list(csv: &str) -> Vec<VpnGateServer>`: JP + TCP + `OvpnConfig::parse` 성공한 줄만. `port`는 설정의 `remote` 포트.
  - `pub fn is_academic(ip: Ipv4Addr) -> bool`: `219.100.36.0/22`.
  - `pub struct FailureBook` + `pub fn note_failure(&mut self, ip: Ipv4Addr, kind: FailureKind, now: Instant)`, `pub fn note_success(&mut self, ip: Ipv4Addr)`, `pub enum FailureKind { AuthFailed, Unreachable, NoTraffic, Blocked }`.
  - `pub fn rank(servers: &[VpnGateServer], book: &FailureBook, last_good: Option<Ipv4Addr>, now: Instant) -> Vec<VpnGateServer>`

순위 규칙 (테스트가 고정):
1. 쿨다운 중인 서버 제외. 쿨다운: `AuthFailed`·`Unreachable`·`NoTraffic` 30분, `Blocked` 6시간.
2. 대학 서버 전부가 개인 회선 서버보다 앞.
3. 같은 묶음 안에서는 `last_good`이 맨 앞, 나머지는 `score` 내림차순.
4. `Blocked`가 대학 서버에서 난 뒤 6시간 동안은 대학 서버 전체를 개인 회선 뒤로 보낸다 (사이트가 대학 대역을 통째로 막았을 가능성).

- [ ] Step 1: 실패하는 테스트 작성 (`vpngate.rs` 안 `#[cfg(test)]`). 테스트 CSV는 실제 형식(`*vpn_servers` 첫 줄, `#HostName,IP,Score,...,OpenVPN_ConfigData_Base64` 헤더, `*` 마지막 줄)으로 손으로 만든다. 설정 본문은 `proto tcp`, `remote <ip> <port>`, `cipher AES-128-CBC`, `auth SHA1`과 `<ca>`/`<cert>`/`<key>` 블록에 아무 base64나 넣은 최소 설정이면 된다 (`OvpnConfig::parse`는 PEM만 풀고 DER은 검증하지 않음).
  - `parse_skips_udp_bad_base64_and_non_jp`: 5줄(JP tcp 대학, JP tcp 개인, JP udp, KR tcp, base64 깨짐) → 2개, 첫째 `academic == true`.
  - `academic_range_is_219_100_36_slash_22`: `219.100.36.0`, `219.100.39.255` → true, `219.100.40.1`, `219.100.35.255` → false.
  - `rank_puts_academic_first_then_score`: 대학 score 10, 개인 score 900 → 대학이 먼저.
  - `rank_skips_cooldown_and_prefers_last_good`: 대학 A(score 5, last_good), B(score 50), C(AuthFailed 1분 전) → `[A, B, ...개인]`, C 없음; 31분 뒤엔 C 다시 나옴.
  - `blocked_on_academic_demotes_whole_academic_tier`: 대학 A에 `Blocked` → 결과에서 개인 회선이 대학보다 앞, 6시간 1분 뒤 원래 순서.
- [ ] Step 2: `cargo test --locked -p saetgil-core vpngate` → 컴파일 실패 확인.
- [ ] Step 3: 위 Interfaces 구현. CSV는 `split(',')`가 아니라 마지막 열(base64)이 쉼표를 안 품는다는 점을 써서 `splitn(15, ',')`로 자른다. 열 이름은 헤더에서 찾는다(순서 하드코딩 금지).
- [ ] Step 4: 같은 명령으로 통과 확인.
- [ ] Step 5: 커밋 "Parse and rank VPN Gate servers (academic first)".

### Task 2: 터널 Pump에서 전송 계층 분리, OpenVPN을 같은 Pump에

Files:
- Modify: `crates/saetgil-core/src/wg.rs` (Pump의 `tunn`/`udp`/`endpoint`/타이머/핸드셰이크 상태를 `WgLink`로 이동)
- Create: `crates/saetgil-core/src/tunnel.rs` (`Link` 열거형, `TunnelExit` 핸들, Pump·Stack·TunDevice·Conn·스트림을 wg.rs에서 이동)
- Modify: `crates/saetgil-core/src/ovpn.rs` (`OvpnLink` 추가, probe 전용 smoltcp 루프·`Queues`·`Net`·`fetch`의 TCP 부분 삭제)
- Modify: `crates/saetgil-core/src/egress.rs`, `proxy.rs`, `main.rs`, `netwatch.rs` (`WgExit`→`TunnelExit`, `Exit::Wg`→`Exit::Tunnel`)

Interfaces:
- Consumes: `ovpn::connect(&OvpnConfig, Duration) -> Result<OvpnTunnel, String>` (시제품 그대로).
- Produces:
  - `pub struct TunnelExit` (지금 `WgExit`의 메서드 그대로: `connect(dst, timeout) -> io::Result<TunnelStream>`, `status() -> TunnelStatus`, `supports_ip`, `initiate_handshake`, `shutdown`).
  - `TunnelExit::start_wg(cfg: WgConfig) -> Result<TunnelExit, String>` (기존 `WgExit::start`).
  - `TunnelExit::start_ovpn(tunnel: OvpnTunnel) -> Result<TunnelExit, String>`.
  - `pub struct TunnelStatus { pub state: &'static str, pub last_handshake_secs_ago: Option<u64>, pub error: Option<String> }` (`WgStatus` 이름만 변경, 직렬화 필드 동일 → 앱 쪽 변경 없음). OpenVPN은 `last_handshake_secs_ago` 자리에 마지막 수신 후 경과 초를 넣는다.
  - `pub enum Exit { Proxy(ParsedExternalProxy), Tunnel(TunnelExit) }`.
  - `pub type TunnelStream` (기존 `WgStream`), `ExitStream::Tunnel`.

`Link` 계약 (Pump가 `tokio::select!`에서 쓰므로 받기는 취소 안전해야 함):
- `enum Link { Wg(WgLink), Ovpn(OvpnLink) }`
- `async fn recv(&mut self, device: &mut TunDevice) -> Result<(), String>`: 전송 단위 하나를 받아 복호화된 IP 패킷을 `device.push_rx`로 넣는다. `WgLink`는 지금의 `udp.recv_from` + `decapsulate` 경로. `OvpnLink`는 생성 때 읽기 반쪽을 가진 리더 태스크를 띄우고(`read_exact`는 취소 안전하지 않음) 여기서는 `mpsc::Receiver::recv`만 기다린다.
- `async fn send_ip(&mut self, packet: &[u8]) -> Result<(), String>`: WG는 `encapsulate`+`send_to`, OpenVPN은 `Sealer::seal`+`write_frame`.
- `async fn on_tick(&mut self) -> Result<(), String>`: WG는 `update_timers`/핸드셰이크, OpenVPN은 서버가 준 `ping` 주기마다 `PING_MAGIC`.
- `fn status(&self) -> TunnelStatus`: OpenVPN은 마지막 수신이 `ping-restart`(기본 10초, PUSH_REPLY 값)보다 오래되면 `"error"`/"서버 응답 없음", 아니면 `"up"`.

- [ ] Step 1: 기존 `wg.rs` 테스트가 손대지 않고 통과하는지 기준선 기록: `cargo test --locked -p saetgil-core wg` (이름이 바뀌는 타입은 테스트에서도 같이 바뀌는 것만 허용).
- [ ] Step 2: 이동·이름 변경만 먼저 (동작 변경 없음): Pump·Stack·TunDevice·Conn·스트림을 `tunnel.rs`로, `WgExit`→`TunnelExit`, `WgStatus`→`TunnelStatus`, `Exit::Wg`→`Exit::Tunnel`. 모든 호출부를 한 번에 옮기고 별칭·재수출 남기지 않음.
- [ ] Step 3: `cargo clippy --locked --workspace --all-targets -- -D warnings`와 Step 1 테스트 통과 확인. 커밋 "Move the smoltcp tunnel pump out of wg.rs".
- [ ] Step 4: `Link`를 도입해 Pump에서 boringtun/UDP 필드를 `WgLink`로 옮긴다. Step 1 테스트 재통과 확인.
- [ ] Step 5: `OvpnLink`와 `TunnelExit::start_ovpn` 구현. `ovpn-probe`는 `TunnelExit::start_ovpn` 후 `TunnelExit::connect`로 받은 스트림 위에 `tokio_rustls`로 GET을 보내도록 바꾸고, 시제품의 `Queues`/`Net`/smoltcp 직접 구동 코드는 삭제.
- [ ] Step 6: 실서버 테스트 `test_live_vpngate_tunnel_fetches_cloudflare_trace`: 목록을 받아 Task 1의 `rank` 첫 5개에 차례로 붙고, 처음 붙은 서버로 `https://www.cloudflare.com/cdn-cgi/trace`를 받아 본문에 `loc=JP`가 있는지 확인. 실행: `cargo test --locked -p saetgil-core test_live_vpngate -- --nocapture`. 기대: PASS, `loc=JP`.
- [ ] Step 7: clippy·전체 테스트(`--skip test_live_`) 통과, 커밋 "Run OpenVPN through the shared tunnel pump".

### Task 3: VpnGateSlot (연결·상태 확인·교체)과 데몬 연결

Files:
- Modify: `crates/saetgil-core/src/vpngate.rs` (`VpnGateSlot`, 관리자 태스크)
- Modify: `crates/saetgil-core/src/config.rs` (`vpngate_exit_enabled: bool`, 기본 false)
- Modify: `crates/saetgil-core/src/proxy.rs` (`ProxyConfig`에 `vpngate: Arc<VpnGateSlot>`, `exit()` 우선순위)
- Modify: `crates/saetgil-core/src/main.rs` (생성·`set_config` 때 `sync`, 상태 스냅샷, `register_451`/`host_failure`의 "서버 없음" 판정)
- Modify: `crates/saetgil-core/src/metrics.rs` (스냅샷 필드)
- Modify: `crates/saetgil-core/src/netwatch.rs` (네트워크 바뀌면 `network_changed()`)

Interfaces:
- Consumes: Task 1 `parse_server_list`, `rank`, `FailureBook`, `FailureKind`; Task 2 `TunnelExit::start_ovpn`, `TunnelExit::connect`.
- Produces:
  - `pub struct VpnGateSlot`; `pub fn for_config(config_path: &Path) -> Self`; `pub fn sync(self: &Arc<Self>, enabled: bool)`; `pub fn current(&self) -> Option<TunnelExit>`; `pub fn rotate(&self, kind: FailureKind) -> bool` (교체를 시작했으면 true, 30초 안에 이미 교체했으면 false); `pub fn network_changed(&self)`; `pub fn status(&self) -> VpnGateStatus`.
  - `#[derive(Serialize)] pub struct VpnGateStatus { pub state: String, pub server: String, pub academic: bool, pub error: String }` (`state`: `"off" | "connecting" | "up" | "error"`).
  - 스냅샷 필드: `vpngate_state`, `vpngate_server`, `vpngate_academic`, `vpngate_error`.
  - 테스트용 순수 함수: `async fn connect_first<T, F, Fut>(candidates: Vec<VpnGateServer>, book: &mut FailureBook, now: Instant, connect: F) -> Result<(VpnGateServer, T), String> where F: FnMut(VpnGateServer) -> Fut, Fut: Future<Output = Result<T, FailureKind>>`.

관리자 태스크 동작:
1. 목록 확보: 캐시가 6시간 이내면 캐시, 아니면 HTTPS로 받아 캐시에 저장(`0600`), 실패하면 오래된 캐시, 둘 다 없으면 `error` "서버 목록을 받지 못했습니다" 후 60초 대기.
2. `rank` 결과에 `connect_first`: 서버마다 `ovpn::connect` 10초 → `TunnelExit::start_ovpn` → 상태 확인으로 `connect(1.1.1.1:443, 5초)`. 실패 종류: 핸드셰이크 `AUTH_FAILED` → `AuthFailed`, TCP 연결·핸드셰이크 시간초과 → `Unreachable`, 상태 확인 실패 → `NoTraffic`. 전부 실패 → `error` "사용할 수 있는 서버가 없습니다", 60초 대기.
3. 연결 중에는 1초마다 `TunnelExit::status()`를 본다. `"error"`면 그 서버 `NoTraffic` 기록 후 2번으로.
4. `network_changed()`: 현재 서버를 `last_good`으로 두고 2번부터 (같은 서버가 맨 앞).
5. `rotate(Blocked)`: 현재 서버에 `Blocked` 기록, 2번부터. 마지막 교체 후 30초 안이면 아무것도 안 하고 false.

- [ ] Step 1: 실패하는 테스트 작성:
  - `connect_first_records_failures_and_returns_first_success`: 후보 3개, 가짜 connect가 `AuthFailed`, `Unreachable`, `Ok(7)` → `(세 번째, 7)`, 장부에 앞 두 서버 쿨다운.
  - `connect_first_all_fail_reports_no_server`: 전부 실패 → `Err("사용할 수 있는 서버가 없습니다")`.
  - `slot_without_list_or_cache_reports_error`: 빈 임시 디렉터리 + 목록 URL을 닫힌 로컬 포트로 주입(`VpnGateSlot::for_config_with_url`, 테스트 전용 `#[cfg(test)]`) → 2초 안에 `status().state == "error"`, `error == "서버 목록을 받지 못했습니다"`.
  - `rotate_is_rate_limited_to_once_per_30s`: `rotate` 두 번 연속 → `true`, `false`.
  - `network_change_retries_same_server_first`: `last_good` 설정 후 `rank` 첫 원소가 그 서버.
  - `exit_prefers_wireguard_then_vpngate_then_proxy`: `ProxyConfig::exit()` 우선순위 (기존 proxy.rs 테스트 도우미 사용).
- [ ] Step 2: `cargo test --locked -p saetgil-core vpngate` 실패 확인.
- [ ] Step 3: 구현. `register_451`·`host_failure`의 `Exit::Tunnel(t) if t.status().state != "up"` 판정은 WireGuard와 VPN Gate에 똑같이 적용.
- [ ] Step 4: 테스트 통과 + clippy.
- [ ] Step 5: 두 번째 데몬으로 실동작 확인: `saetgild daemon --run-dir /tmp/vg --config /tmp/vg/config.json --status-port 43300` (config에 `vpngate_exit_enabled: true`), `ctl --json '{"cmd":"status"}'`에서 `vpngate_state == "up"`, `vpngate_academic == true` 확인, `register_451`로 451 사이트를 등록한 뒤 프록시 포트로 `curl -x` 요청 → 200.
- [ ] Step 6: 커밋 "Add VPN Gate server slot with academic-first failover".

### Task 4: 서버를 거쳐도 451이면 서버 교체 (`exit_blocked`)

Files:
- Modify: `crates/saetgil-core/src/main.rs` (IPC `exit_blocked`)
- Modify: `crates/saetgil-core/src/ipc.rs` (응답에 `rotated: Option<bool>`)
- Modify: `extension/background.js` (`retryViaExit`)
- Test: `extension/tests/background.test.cjs`

Interfaces:
- Consumes: Task 3 `VpnGateSlot::rotate(FailureKind::Blocked) -> bool`.
- Produces: IPC `{"cmd":"exit_blocked","host":"…"}` → `{ok: true, rotated: bool}`. VPN Gate가 현재 서버가 아니면 `rotated: false`. `rotated: true`면 새 서버가 `up`이 될 때까지 최대 15초 기다렸다가 답한다.

확장 동작: 지금은 같은 탭+URL에서 두 번째 451이면 포기(쿨다운+unregister). 바꾼 뒤: 두 번째 451에서 먼저 `exit_blocked`를 보내 `rotated: true`면 한 번 더 다시 불러오기, 호스트당 10분에 교체 2번까지. 그 뒤 451은 지금처럼 포기.

- [ ] Step 1: 실패하는 테스트:
  - Rust `exit_blocked_rotates_only_for_vpngate`: VPN Gate 꺼짐 → `rotated: false`.
  - JS `second 451 asks the daemon to switch servers before giving up`: 첫 451 → `register_451`; 둘째 451 → 마지막 전송이 `exit_blocked`; `{ok: true, rotated: true}` 응답 → `reloadCount()` 1 증가, `unregister_451` 안 보냄.
  - JS `rotation is capped at two per host`: 451 네 번 → `exit_blocked` 두 번 뒤 `unregister_451` + 쿨다운.
  - JS 기존 `repeated 451 failures trigger host cooldown and stop re-registering`은 `rotated: false` 응답을 받는 경우로 갱신 (포기 동작 유지).
- [ ] Step 2: `node --test "extension/tests/**/*.test.cjs"`와 `cargo test --locked -p saetgil-core exit_blocked` 실패 확인.
- [ ] Step 3: 구현.
- [ ] Step 4: 두 명령 통과 확인.
- [ ] Step 5: 커밋 "Switch VPN Gate servers when a site still answers 451".

### Task 5: 앱 (서버 선택·지금 쓰는 서버 표시·첫 사용 안내), README

Files:
- Modify: `macos/SaetgilApp/Models.swift` (`vpngate_exit_enabled`, `vpngate_state`/`vpngate_server`/`vpngate_academic`/`vpngate_error`)
- Modify: `macos/SaetgilApp/Presentation.swift` (`ServerChoice.vpnGate`, `applied`, `normalized`, `menuTitle`)
- Modify: 서버 선택 화면 (`Screens.swift`/`SettingsView.swift` 중 현재 `ServerChoice` 피커가 있는 곳)
- Modify: `macos/Resources/*/Localizable.strings` (en 포함)
- Test: `macos/Tests/PresentationTests.swift`
- Modify: `README.md` (서버 종류 설명에 VPN Gate 한 단락)

Interfaces:
- Consumes: Task 3 스냅샷 필드, `vpngate_exit_enabled`.
- Produces: `ServerChoice.vpnGate`, `func menuTitle(wireGuard: WireGuardServerLabel?, vpnGate: VpnGateLabel?) -> String`, `struct VpnGateLabel { let academic: Bool }`.

문구 (한국어 / 영어):
- 선택지: "VPN Gate" / "VPN Gate"
- 메뉴 제목: 대학 서버 "VPN Gate · 일본 (대학)" / "VPN Gate · Japan (university)", 개인 회선 "VPN Gate · 일본 (개인 회선)" / "VPN Gate · Japan (home line)"
- 첫 선택 때 확인 창 (한 번만, `UserDefaults` 키 `vpngateNoticeShown`): 제목 "VPN Gate를 쓸까요?" / "Use VPN Gate?", 본문 "쓰쿠바대 연구용 무료 서버를 씁니다. 서버 운영자는 접속 기록을 남기고, 개인 회선 서버의 운영자는 접속한 사이트 주소를 볼 수 있습니다." / "Saetgil will use free research servers run by the University of Tsukuba. Server operators keep connection logs, and home-line server operators can see which sites you visit.", 버튼 "사용" / "Use", "취소" / "Cancel".
- 오류 줄: Task 3의 두 오류 문구를 그대로 현지화.

- [ ] Step 1: 실패하는 테스트 (`PresentationTests.swift`):
  - `vpnGateChoiceTurnsOffOtherServers`: `.vpnGate.applied(to:)` → `vpngate_exit_enabled` true, `wireguard_exit_enabled`·`external_proxy_enabled` false.
  - `normalizedKeepsWireGuardOverVpnGate`: 둘 다 켜진 설정 → WireGuard만 남음.
  - `menuTitleShowsUniversityOrHomeLine`: `academic: true` → "VPN Gate · 일본 (대학)", false → "VPN Gate · 일본 (개인 회선)".
- [ ] Step 2: `bash scripts/test-swift.sh` 실패 확인.
- [ ] Step 3: 구현 + 현지화 문자열 + README 단락(굵은 글씨 없이: 무엇인지, 대학 서버 우선, 기록이 남는다는 점).
- [ ] Step 4: `bash scripts/test-swift.sh`, `bash scripts/tests/l10n-test.sh`, Swift 타입 검사 통과.
- [ ] Step 5: 임시 경로 빌드(`APP_PATH=/tmp/vg-app/Saetgil.app`)를 띄워 VPN Gate 선택 → 확인 창 → 메뉴 제목 "VPN Gate · 일본 (대학)"을 스크린샷으로 확인.
- [ ] Step 6: 커밋 "Add VPN Gate to the server picker".
