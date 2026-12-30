# Glance 개발 기록 · 2026-12-27

기획 기준 `47766e4` · macOS arm64 · Rust 1.101.0 · Node 25.9.0 · zsh 5.9

## 구현과 시험 범위

| 단계 | 코드와 커밋 | 근거와 남은 경계 |
| --- | --- | --- |
| P0 | `4d957c6` 진단, `ba96515` 설정, `30e6229` 장치, `9a7f0b4` CLI | 장치 경로와 원문 없이 오류 영역·코드별 시각 및 횟수 최대 32개. tests/devices.rs는 MI 변경, 일반 입력, 중복, 누락, 가상 길이 오류, 타 PID, 컨테이너 혼합, 분리와 송신 0건을 확인한다. 디스크 오류 로그와 복구 UI는 P6이다. |
| P1 | `db19e18` SSH, `7752a7b` 입력, `5f08c6d` 조명, `8432673` 미확인 처리, `7e7fab4` 설정 변경 시 취소 | [최소 시험표 8행](PLAN.md#p1-자동-테스트의-최소-범위) 통과. 입력은 실행 의도만 생성한다. 합성 색은 논리 키 기준이다. 네트워크 요청은 생성·시한·판정만 구현했다. |
| P2 A 일부 | `3ed6893` Windows 열거, `9a7f0b4` 명령 | MSVC 대상 타입 검사와 GNU LLVM 대상 교차 링크 완료. 사용자 제공 [Windows 실행 결과](P2-A.md#1b7c-첫-windows-관측)로 `44875be`의 모의 실행과 1B7C 한 대의 보고서 크기를 확인했다. 실기 트래픽과 입력 보존은 미확인이다. |
| P2 B 속성 조회 | `a8c3306` GET 코덱·순서·경합, `cd9f509` 중복 거부, `94766d4` Windows 진단 CLI, `5d0eaf5` 쓰기 시도 집계, `e15f59c` 재열거 수정 | [Windows 시험 B](P2-B.md#시험-b-결과)에서 `31f83be`로 1B7C 한 대의 속성 3개를 확인했다. 제어 모드는 시험하지 않았다. |
| P2 C 왕복 통과 | `fbb6da3` 비동기 통신 직렬화, `1739d13` 모드 왕복, `f2ef068` Windows 확인창·복구 | [시험 C](P2-C.md)는 `ef67690`에서 쓰기 시도 9건, 하드웨어→소프트웨어→하드웨어, 종료 코드 0을 확인했다. 사용자가 입력·프로필 복귀를 확인했다. |
| P2 D 점등 확인 | `1bc0fbc` RGB 패킷·순서·복구, `cd0a210` 확인창과 CLI | [시험 D](P2-D.md)에서 사용자가 실제 여섯 위치와 색상·순서를 확인했다. 이번 시험 직후의 일반 입력과 프로필 복귀 여부는 별도 확인 대상이다. |
| P2 E 부분 확인 | `ed13fe0` 이벤트 판정, `085822f` Windows 입력·안내창·복귀, `dca7344` 구간별 음량 집계 | [시험 E](P2-E.md)에서 G키·왼쪽 다이얼 수신과 하드웨어 모드 복귀 확인. 조작 횟수 차이로 종료 코드 3. 기존 오른쪽 롤러의 급등락도 재현됐다. |
| P2 조명 유지 부분 확인 | `d6ed797` 정적 점등과 종료 전 모드 확인, `370c869` Windows 안내·중단과 CLI | [G1 유지 시험](P2-HOLD.md)에서 75초 점등과 기본 입력 복귀를 확인했다. 종료 직전 모드는 Hardware였다. `ef69106` [모드 조회 비교](P2-CHECK-MODE.md)는 중간 3회와 종료 직전 모두 Software였다. |
| P3 일부 | `1edccb2` CPU·RAM·GPU 계산 | tests/metrics.rs에서 첫 샘플·역행·결측·엔진 집계 검사. 실제 Win32·PDH 호출과 부하 측정은 남았다. |
| P4·P5 일부 | `7752a7b` 버튼·다이얼 순수 정책, `c261878` [기존 셸 조사와 격리 시험](SHELL.md) | BLE HID++·Core Audio·Windows 입력·실제 원격 복사 및 반환은 미구현이다. |
| P6·P7 | 대기 | 트레이·설정 창·자동 시작·장시간 복구·리소스 비교는 아직 수행할 수 없다. |

[README의 검사 명령](../README.md#개발과-검증)으로 fmt, Clippy, Rust **39건**(첫 세션 macOS), Node 데모, 격리 ZLE 시험을 통과했다. `cargo run --release --locked -- mock`에서 열거 송신 0, 무설정 SSH 요청 0, 동일 화면 쓰기 1, 볼륨 10→14와 해제 후 타이머 없음, 소등 중 다음 조명 타이머 없음, 복귀까지 모의 쓰기 총 6회를 확인했다. Windows에서는 비 Windows 전용 CLI 거부 시험이 제외된다.

맥에서 실행한 Windows 검사에는 `x86_64-pc-windows-msvc` Rust 표준 라이브러리가 필요하다. MSVC 링크 및 Windows 실행은 별도다.

~~~sh
cargo check --workspace --all-targets --target x86_64-pc-windows-msvc --locked
cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings
~~~

## P3 한영 조명 진단 · 2026-12-28

- `ec75f19`에서 논리 색상 규칙을 공유하고 48개 후보에 대한 시험 프레임을 추가했다. `694b3a8`은 입력 언어와 변환 상태를 판정하고 18초 동안 상태가 바뀔 때만 조명을 전송한다. `1a79e5c`는 [Glance 자체 입력칸과 확인창](P3-IME.md)을 기존 장치 검사·복구 경로에 연결한다. windows-sys의 기능만 추가했고 새 패키지 의존성은 없다.
- macOS에서 Rust 123건, fmt·Clippy, Node 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 11건과 기준선 모의 시험을 통과했다. MSVC 대상 check·Clippy, Windows x64 GNU LLVM Release·테스트 교차 링크도 통과했다. tests/ime_trial.rs에서 양방향 두 번 전환, 중복 억제, 미확인, 마감 시각, 중단·경합과 복구 실패를 검사한다.
- `f699d4e` 실기에서 작업 표시줄은 A → 가 → A로 바뀌었지만 Glance는 English → Korean 두 상태만 전송했다. 조명 응답 2건, 쓰기 시도 14건, 정리 전 Software, Hardware 복귀 확인, 종료 코드 3이었다. 사용자는 영문색이 빨강으로 보였고 영문 복귀 시 파랑이 유지됐다고 확인했다. 이 기록으로 당시 열림 플래그나 물리 키별 위치는 알 수 없다.
- `cad8f59`는 동일 컨텍스트에서 변환 조회 전후의 열림 값을 대조한다. `87aa636`은 시험용 영문색만 [48, 16, 0]에서 [48, 29, 0]으로 변경했다. `bb979dc`는 최대 12개 관측 상태와 알림별 조회 횟수를 실제 조명 응답과 분리해 출력한다. 원시 입력이나 창 제목을 기록하지 않는다.
- macOS Rust 129건, fmt·Clippy, Node 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 11건과 기준선 모의 시험, MSVC 대상 check·Clippy 및 Windows x64 GNU LLVM Release·테스트 교차 링크를 통과했다. 닫힘과 동시에 한글 플래그가 남는 경우는 모의 시험이다. 다른 앱과의 포커스 전환, 장시간 유지와 상주 리소스 검사는 별도로 남는다.
- `254b360`의 날개셋 세벌식 실기에서 입력기 표시는 영문으로 복귀했으나 IMM은 ClosedAlpha → OpenNative만 관측했다. 조명 응답 2건과 하드웨어 모드 복귀를 확인했다. 사용자가 변화가 없어 중단하거나 창을 바꾸었고 종료 코드 3이었다. 한글에서 켜진 숫자는 알파벳 위의 숫자열이었다. 이 시험만으로 날개셋의 결함이나 모든 기호 위치를 확정하지 않는다.
- `8f78c7f`는 [TSF 지원 Rich Edit](WINDOWS-INTEGRATION.md#p3-날개셋-세벌식-비교)으로 바꾼 시험 입력칸에서 IMM과 TSF를 함께 읽는다. 한 경로의 열림 값과 다른 경로의 변환 값을 결합하지 않는다. 별도 패키지 의존성은 추가하지 않았다.
- macOS Rust 133건, fmt·Clippy, Node 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 11건과 기준선 모의 시험, MSVC 대상 check·Clippy 및 Windows x64 GNU LLVM Release·테스트 교차 링크를 통과했다. 전체 또는 일부 TSF 값 누락, IMM이 고정된 채 TSF만 영문으로 복귀하는 경우와 두 경로 모두 고정된 경우는 모의 시험이다. 실제 TSF 값과 물리 점등, 시간 지연은 Windows에서 확인해야 한다.

## P3 입력기 모드 표시 비교 · 2026-12-28

- `888ebee`에서 날개셋 외부 모듈의 표시가 A로 돌아온 뒤에도 파랑이 유지됐다. 18초가 끝났고 중단 신호는 없었다. IMM은 ClosedAlpha → OpenNative, TSF는 Unavailable → OpenNative였다. 두 조명 응답과 쓰기 시도 14건, 정리 전 Software, Hardware 복귀 및 종료 코드 3을 확인했다. 입력기 결함으로 단정하지 않는다.
- `89bc1b9`에서 한 시험 안에서만 두 표시를 구별하는 규칙을 추가했다. `b11638e`는 [모드 표시 비교](WINDOWS-INTEGRATION.md#입력기-모드-표시-비교)와 두 번의 안내를 연결한다. 새 패키지 의존성이나 별도 프로세스는 추가하지 않았다.
- macOS Rust 138건, fmt·Clippy, Node 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 11건과 기준선 모의 시험, MSVC 대상 check·Clippy 및 Windows x64 GNU LLVM Release·테스트 교차 링크를 통과했다. 두 API가 고정된 상태에서 모드 표시만 돌아오는 경우와 순간 변화·누락·제3의 표시를 모의 시험했다. 실제 날개셋의 표시 제공 여부, 조명 복귀 및 지연은 미검증이다.

## Windows 시험 실행기 · 2026-12-28

- `30a953d`의 [Windows 시험 실행기](WINDOWS-TEST.md)는 지정된 공개 사전 릴리스만 내려받아 검증한다. 첫 대상은 `a34ec26`이었다. ZIP과 실행 파일을 변경하지 않았다.
- macOS PowerShell 모의 시험 11건으로 다운로드, 재사용, 손상·누락·오프라인 차단, 사전 검사와 종료 코드 전달을 확인했다. Rust 110건, fmt, Clippy, Node 데모와 격리 ZLE 시험도 통과했다. 이후 사용자가 Windows에서 실행기를 사용해 아래 비교 시험을 마쳤다.

## P2 조명 유지 진단 빌드 · 2026-12-28

- [조명 유지 시험](P2-HOLD.md)의 75초 대기 중에는 장치에 추가 요청을 보내지 않는다. 시험이 진행되는 동안에만 200ms 이내 간격으로 중단 신호를 확인하고, 5초 간격으로 제어 앱 경합을 점검한다. 안내 창은 경과 초가 바뀔 때만 갱신한다. 상주 프로세스의 부하를 측정하는 시험은 아니다.
- 맥미니에서 Rust **104건**, fmt·Clippy, Node 데모, 격리 ZLE, Release 모의 실행, MSVC 대상 check·Clippy와 Windows x64 GNU LLVM Release·테스트 교차 링크를 통과했다. tests/hold.rs에서 1회 점등, 대기 중 전송 없음, 시각 오차, 중단·경합, 자동 복귀, 핸들 해제와 복귀 실패를 모의 시험했다.
- `4e8f6f1`의 Windows 실기에서 사용자는 75초간 G1 점등과 종료 후 기존 프로필·조명, 문자 입력과 한영 전환 복귀를 확인했다. 대기 직후 조회 결과는 Hardware였다. 쓰기 시도 10건과 종료 코드 3을 기록했다. 중간 모드나 복귀 원인은 미확인이다.
- `ef69106`은 기존 시험을 유지하고 명시적인 `--check-mode` 옵션에만 24·48·72초 모드 조회를 추가한다. 75초 관찰 시간은 조명 응답부터 누적한다. 조회 예정 시각을 1초 이상 넘기면 지연된 요청을 몰아서 보내지 않고 정리한다. 모드 응답이 불명확하면 기존 조명 핸들을 사용하지 않고 같은 장치의 하드웨어 모드 복귀를 시도한다.
- 맥미니에서 Rust **110건**, fmt·Clippy, Node 데모, 격리 ZLE, Release 모의 실행, MSVC 대상 check·Clippy 및 Windows x64 GNU LLVM Release·테스트 교차 링크를 통과했다. tests/hold.rs는 첫 Hardware 응답 위치별 중단, 조회 시각, 취소, 지연, 통신과 복귀 실패를 검사한다. 중단·장시간·절전·재연결·수동 복구는 Windows 실기 확인이 남아 있다.
- `a34ec26`의 Windows 실기 한 대에서 중간 Software 응답 3/3, 75초 정리 전 Software, 종료 코드 0을 확인했다. 사용자가 G1과 복귀도 정상이라고 확인했다. 두 시험만으로 원인이나 최소 유지 주기를 단정하지 않는다.

## P2 E 진단 빌드

- `2178b68`에서 여섯 위치의 점등을 확인했다. [시험 E](P2-E.md)는 기존 입력·프로필이 정상일 때만 진행한다. 두 제조사 컬렉션의 경로와 컨테이너를 재확인하고 입력 핸들의 실제 VID·PID, 용도, 입출력 길이를 다시 검사한다.
- 맥미니에서 Rust **90건**, fmt와 Clippy, Node 데모, 격리 ZLE, Release 모의 실행을 통과했다. tests/events.rs에서 순서, 누락·중복, 이미 누른 키, 다른 키의 무시, 구간 경계와 회전량을 검사했다. src/mode.rs에서 초기 조회 중 취소와 수집 오류 뒤 복귀, 복귀 실패의 우선 처리를 모의 시험했다.
- MSVC 대상 check·Clippy와 Windows x64 GNU LLVM Release·테스트 교차 링크를 통과했다. Windows 전용 읽기·취소 시험은 빌드만 했다. 첫 빌드 시점에는 안내 창의 표시·포커스와 실제 신호가 미확인이었다.
- 한 프로세스 안에서 시험 중에만 입력 읽기와 화면 안내를 별도 스레드로 처리한다. 같은 단조 시계로 13초와 18초 경계를 정한다. 입력이 없을 때도 200ms마다 취소를 확인하고 최대 4,096건에서 읽기를 중단한다. 입력 드라이버 취소 완료를 기다리느라 모드 반환을 늦추지 않는다.
- `6f52eb3`의 [실기 관찰](P2-E.md)은 왼쪽 입력과 사용자의 실제 조작이 일치한다. 고정 순서 검사 결과는 CHECK로 남긴다. 당시 음량 건수는 시험 전체 합계였고 음량 급등락은 Glance 사용 전에도 있었다. 재현을 위해 추가 롤러 조작을 요청하지 않는다.
- `dca7344`에서 음량 비트의 눌림 횟수를 구간별로 분리하고 음량 급등락 이력이 있으면 조작을 건너뛰도록 안내했다. 맥미니 Rust **94건**, fmt·Clippy, 데모, 격리 ZLE, Release 모의 실행, Windows MSVC 대상 check·Clippy와 x64 GNU LLVM 교차 링크를 통과했다. 변경한 안내와 집계는 Windows 실기 미검증이다.
- 다음은 롤러 입력을 변경하지 않고 일반 입력·프로필 유지와 중단 시 복귀, 재연결·절전·장시간 유지·수동 복구를 별도로 검증하는 일이다. 마우스 볼륨 정책을 키보드에 적용하지 않는다.

## P2 D 진단 빌드

- 사용자 기기에서 `ef67690`의 모드 왕복과 입력·프로필 복귀가 확인됐다. 강제 종료나 수동 복구 시험으로 확대 해석하지 않는다.
- Rust **79건**, fmt, Clippy, Node 데모, 격리 ZLE, Release 모의 실행, Windows MSVC 대상 check·Clippy와 Windows x64 GNU LLVM 교차 링크를 통과했다. src/rgb.rs에서 RGB 인덱스·바이트·응답을 검사하고 tests/light_trial.rs에서 순서, 대기, 실패·시간 초과·경합 시 중단과 자동 복귀를 모의 시험했다. 이후 `2178b68`의 점등을 사용자가 확인했다.

## P2 C 진단 빌드

- `31f83be`의 Windows 실기에서 속성 조회 3건과 종료 코드 0을 확인했다. 공개 기록에는 펌웨어·배열 원본을 제외했다. 다음은 [1B7C 모드 왕복과 수동 복구](P2-C.md)다.
- 맥미니 Rust **70건**, fmt, Clippy, Node 데모, 격리 ZLE, Release 모의 실행, MSVC 대상 check·Clippy 및 Windows x64 GNU LLVM Release·테스트 교차 링크를 통과했다. tests/mode.rs는 PID 불일치, 경합, 전환 실패, 중복 모드, 시간 초과, 복귀 실패와 수동 복구를 합성 응답으로 시험한다.
- Windows 정상 경로는 한 대에서 확인했다. 중단 신호, 취소 지연, 복구 CMD와 USB 재연결은 실기 미검증이다. 모드 변경 중 강제 종료되면 자동 원상 복구를 보장할 수 없다. 소스로 빌드하는 경우 scripts/Glance-Recover.cmd를 해당 glance.exe와 같은 폴더에 둔다.

## P2 B 진단 빌드

- `01dc051`에 1B7C 첫 열거의 일반 키보드·마우스 길이를 반영했다. `df48dfd`에 사용자가 측정한 [제조사 앱 예비 기준선](PLAN.md#결과-기록-양식)을 기록했다. 600개 표본을 정상 집계했다. Windows PowerShell의 정확한 버전은 미확인이다.
- 맥미니에서 Rust **59건**, fmt, Clippy, 데모, 격리 ZLE, Release 모의 실행 및 Windows MSVC 대상 check·Clippy를 통과했다. 아래와 같은 도구로 Windows x64 Release PE와 전체 테스트를 교차 링크했다. Windows 임시 파일 기반 비동기 I/O 시험도 빌드만 했다.
- PE 가져오기 표에 HID 메타데이터 함수와 HidD_FlushQueue, Toolhelp, 비동기 I/O 함수가 있다. `preflight`는 열거와 프로세스 검사에서 끝난다. `properties`는 별도 명시적 인자가 있어야 실행된다.
- 두 번째 사전 검사에서 경합 차단과 종료 코드 1을 확인했다. 이후 차단 목록에 해당하는 프로세스는 iCUE 하나였다. [정상 종료 전후 비교 명령](P2-B.md#첫-windows-관측과-재검사)의 PowerShell 분기 6건을 macOS에서 모의 시험했다. 사용자가 Windows에서 실행한 세 번째 사전 검사에서 `iCUE=OFF`와 종료 코드 0을 확인했다.
- `5d0eaf5`는 기존 고정 안내 문구를 보고서 쓰기 시도 횟수로 교체한다. macOS에서 Rust **60건**, fmt·Clippy, 데모, 격리 ZLE, Release 모의 실행, Windows MSVC 대상 check·Clippy 및 Windows x64 교차 링크를 통과했다. [속성 확인 한 줄 명령](P2-B.md#다음-실기-시험)은 macOS PowerShell과 가짜 실행 파일로 11건을 확인했다. 구버전·0이 아닌 시도 횟수·사전 검사 실패·확인 입력 불일치에서 중단했다. Windows 빌드에서의 실행과 키보드 응답, 물리 USB 트래픽은 미검증이다.

- `e15f59c`는 명령 컬렉션의 독점 핸들을 재열거 중 재사용한다. macOS에서 재열기 실패, 다른 경로의 새 검사, 컨테이너 교체·핸들 무효화를 모의 시험했다. Rust **63건**, fmt·Clippy, 데모, ZLE, Release 모의 실행, Windows MSVC 대상 check·Clippy 및 Windows x64 교차 링크를 통과했다. 수정본 해시 검사와 모의 실행 종료 코드 분기 4건을 macOS PowerShell에서 확인했다. [다음 실기 시험](P2-B.md#오류-32-수정본을-받은-경우)에서 실제 속성 응답과 입력 유지를 확인한다.

## P2 A 빌드 당시 기록 · 맥미니

- `516f817`은 표준 입력 컬렉션의 누락·중복·입력 길이 0, 알려진 동일 제조사 MI, 시스템 공용 컨테이너를 거부하고 열거 오류에 단계명을 붙인다. 실제 Windows 관측이 다르면 [진단 절차](P2-A.md)에 따라 차이를 확인한다.
- `daf6788`의 tests/properties.rs는 P2 B에서 단일 후보·경합 없음·일치한 PID·펌웨어·물리 배열 순서를 모의 시험한다. 중복·오류·일부 응답·기한 만료·취소·이전 세대는 완료로 처리하지 않는다. 펌웨어·배열은 완전한 응답을 나타내는 합성 표식만 썼다. 실제 패킷 해석, 질의 명령과 소프트웨어 모드 전환은 없다.
- `9b9c22a`의 기준선 스크립트는 macOS PowerShell 7.7.1에서 `./tests/baseline.ps1`로 정상 집계 및 11개 오류 사례를 확인했다. Windows PowerShell 5.1과 실시간 CIM 카운터는 미검증이다.
- Rust **46건**, fmt, Clippy, HTML 데모, ZLE, Release 모의 실행과 Windows MSVC 대상 check·Clippy 통과. [LLVM-MinGW 20261215 UCRT](https://github.com/mstorsjo/llvm-mingw/releases/tag/20261215)와 Rust `x86_64-pc-windows-gnullvm`을 사용해 Windows x64 Release 실행 파일과 테스트 바이너리를 링크했다. PE 가져오기 표에서 HID 함수는 속성·사전 처리 데이터 조회와 해제·GetCaps만 확인했다. Windows에서 테스트 바이너리를 실행한 결과는 없다.

맥에서 해당 LLVM-MinGW의 bin 디렉터리를 PATH에 넣은 뒤 재현하는 명령은 다음과 같다.

~~~sh
rustup target add x86_64-pc-windows-gnullvm
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-clang
export RUSTFLAGS="--remap-path-prefix=$HOME=/build"
cargo build --release --target x86_64-pc-windows-gnullvm --locked
cargo test --workspace --locked --no-run --target x86_64-pc-windows-gnullvm
~~~

## 구현 선택과 운영 제약

- v1은 [예시](../config.example.toml) 전체가 기본값이다. 일부가 누락된 파일은 거부한다. `Config::reload`는 성공한 경우에만 교체하고 `save`는 기존 디렉터리에 임시 파일을 만들어 검증 후 교체한다. 현재 CLI는 사용자 파일을 자동 생성·적용하지 않는다.
- 비율 0~100%, 감광과 소등 각각 1~86,400초(감광 먼저), 점멸 반주기 100~60,000ms, 자원 측정 1~3,600초, 배터리 보완 1~86,400초, 다이얼 1~100줄로 제한했다. SSH는 빈 값 또는 ASCII 호스트명·IP 하나, 포트 1~65,535, 주기 1~86,400초, 제한 100~60,000ms이면서 주기 미만, 연속 실패 1~255회다. 처음 반복 대기 100~5,000ms, 간격 30~2,000ms다. 해제 유실 방지용 연속 반복 상한은 10초로 정했다. 실기 조정 후보이다.
- 상시 루프 없이 상태가 바뀌거나 충전·절전·반복·조회 시한이 올 때만 계산한다. 통신 작업자는 한 번에 한 프레임만 처리하고 완료 시 최신 상태를 다시 확인해야 한다. 실패 재시도에는 대기를 둔다. 절전·잠금·큐 손실 시 입력 장치를 disconnect하고 복귀 시 새 세대의 첫 보고를 기준으로 삼는다. 오디오 장치 변경은 반복을 취소한다. 대상 설정이나 셸 준비 상태가 바뀌면 이전 등록과 대기 요청을 무효화해야 한다.
- [K100 검토](K100-REVIEW.md)의 고정 소스에서 Garulf의 모델·열거·세션 진입(MIT 또는 Apache-2.0), ckb-next의 LED 수([GPL v2 라이선스 문서](https://github.com/ckb-next/ckb-next/blob/ed70884da8c66c9ea9fb08c30f37fbcc67a250cb/LICENSE))를 재확인했다. [MX 검토](MX-REVIEW.md)의 quietmouse(GPL-3.0-or-later)와 Mouser(MIT)는 충전 코드 3·4 해석이 달라 검증된 충전 신호만 사용한다. 외부 소스나 데몬은 포함하지 않았다. 직접 의존성은 serde, toml, Windows 전용 windows-sys다. 배포 전 Cargo.lock의 전이 의존성까지 고지를 점검한다.

## Windows 11 x64에서 P2 A 시작

1. 일반 사용자 PowerShell에서 이 저장소의 깨끗한 master와 원격을 확인한다. Rust stable MSVC, Visual Studio C++ 빌드 도구와 Windows SDK를 준비한다. [비교 실험](PLAN.md#리소스-비교-실험)에 따라 **iCUE·Logi Options+가 평소대로 실행 중인 A 기준선**을 먼저 기록한다. 일반 문자·한영·우측 롤러·미디어 키·기존 프로필 동작도 확인한다. 시작 프로그램이나 서비스는 변경하지 않는다.
2. 루트에서 `cargo test --workspace --locked`, `cargo run --release --locked -- mock`을 각각 실행한다. 성공 후 다음 한 줄로 실제 열거만 수행한다.

~~~powershell
cargo run --release --locked -- enumerate
~~~

3. SetupAPI의 현재 HIDClass 하드웨어 ID에서 정확한 1B1C:1B7C를 선별하고 컨테이너별로 묶는다. 접근 권한 0으로 열어 속성과 HIDP_CAPS를 읽는다. 실제 경로·GUID·일련번호는 출력하지 않는다. `enumerate` 경로에 HID 보고서 송신 호출이 없지만 **실제 송신 0건은 Windows에서 확인**해야 한다. [HIDP_CAPS 길이](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidpi/ns-hidpi-_hidp_caps)는 ID 자리 포함이다.
4. MI_00의 일반 컬렉션과 FF42의 용도 1·2를 확인한다. MI 번호로 역할을 정하지 않는다. 첫 관측의 제조사 컬렉션 길이는 명령 후보 in/out 1025/1025, 입력 후보 65/0이다. `UnverifiedPair`와 종료 코드 0도 후보 일치만 뜻한다. 미발견·중복·크기 불일치·오류는 중단하고 실제 관측과 명세를 대조한다. 다른 PID 값을 대입하지 않는다.
5. [시험 A~E](K100-REVIEW.md#1b7c-최초-시험-순서)를 각각 판정한다. A를 확인한 뒤에만 B를 실기에서 실행한다. B의 속성 질의는 실제 송신이다. C 이후에는 먼저 경합 해소, 시간 제한과 수동 반환 경로, 일반 입력 복구 절차를 갖춘다. 원본 측정은 로컬에만 보관한다. Windows 상주 프로세스 1개·개인 작업 집합 30MiB 이하·유휴 CPU 0.1% 이하는 모두 미측정이다.

## P3 날개셋 영문 복귀 시험 · 2026-12-29

- `bc5aeaa`에서 한/영을 두 번 누른 시험은 영문 → 한글 → 미확인으로 끝났다. 마지막 날개셋 표시는 A, 실제 조명은 보라였다. IMM과 TSF의 마지막 값은 모두 OpenNative였다. 처음 두 표시와 다른 아이콘을 관측했다. 응답 3건, 쓰기 시도 15건, 정리 전 Software, Hardware 복귀와 종료 코드 3을 확인했다. 이전에 여러 번 전환한 시험에서도 추가 표시가 있었으나 동일 아이콘이 반복됐는지는 알 수 없다.
- `e1c07dd`는 [날개셋 두 상태 시험](P3-IME.md)에서만 첫 영문과 한글을 확인한 뒤 세 번째 아이콘을 별도로 비교한다. 동일한 아이콘 세 번을 확인한 경우의 영문 판정은 추정으로 명시한다. 실제 아이콘과 입력 내용은 기록하지 않는다. 관측 수와 간격, 입력기 변경, 추가 아이콘과 신호 누락은 [입력기 모드 표시 비교](WINDOWS-INTEGRATION.md#입력기-모드-표시-비교)에 정리했다.
- macOS Rust 145건, fmt·Clippy, Node 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 11건 및 기준선 모의 시험, MSVC 대상 check·Clippy, Windows x64 GNU LLVM Release 및 테스트 교차 링크를 통과했다. 가상 아이콘과 시각으로 이전 결과와 새 판정의 차이, 알림만 반복되는 경우와 추정 취소 조건을 시험했다. 다음은 Windows에서 A → 한글 → A와 실제 점등, 프로필·기본 입력 복귀를 대조한다. 상주 동작, 다른 앱의 입력 감지, 지연과 자원 사용량은 미검증이다.

## P3 한영 시험 밝기 · 2026-12-29

- `ac47640`의 1B7C 실기에서 영문 → 한글 → 영문 전환과 조명 응답 3건, 쓰기 시도 15건, 정리 전 Software, Hardware 복귀와 종료 코드 0을 확인했다. IMM·TSF는 모두 OpenNative로 남았고 세 번째 표시를 영문으로 추정했다. 사용자가 전환은 정상이나 모든 색이 흐리다고 보고했다. 다른 앱이나 다중 입력 상태는 확인하지 않았다.
- `930aefd`는 18초 한영 시험 프레임만 기획 기본 밝기 80%에 맞췄다. 주황은 [204, 123, 0], 파랑은 [0, 0, 204], 미확인 보라는 [136, 0, 204]다. 기존 최대 채널 48을 204로 키우고 가장 가까운 정수로 반올림했다. P2 위치 및 유지 시험의 채널값 48, 입력기 판정, 소등 영역, 전송 횟수와 복구 절차를 유지한다. 기기의 밝기 속성과 온보드 프로필에 쓰지 않는다.
- macOS Rust 145건, fmt·Clippy, Node 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 11건 및 기준선 모의 시험, MSVC 대상 check·Clippy, Windows x64 GNU LLVM Release 및 테스트 교차 링크를 통과했다. 세 상태의 193개 LED별 RGB와 패딩을 검사했다. 체감 밝기와 색감, 실제 프로필·일반 입력 복귀는 Windows에서 확인한다.

## P4 A · MX Master 3S Bluetooth 정보 확인 · 2026-12-29

- P3 `69f96ed` 실기에서 사용자가 밝기와 색감을 모두 확인했다. 한영 시험의 최대 채널값 204를 유지한다. 이 실행의 종료 코드와 HID 응답 수는 미보고다.
- `1986044`에서 [P4 A](P4-A.md)를 구현했다. K100과 SetupAPI의 열거 부분만 공유하고 대상 필터와 결과를 분리했다. BLE 근거, 한 컨테이너, 사용 페이지·ID와 길이를 확인한다. 기존 CMD는 K100 사전 검사를 유지한다. 직접 실행하는 `mx-enumerate`는 키보드 상태와 독립적이다. 두 경로 모두 마우스 제어 핸들을 열지 않는다.
- macOS Rust 151건, fmt·Clippy, Node 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 12건과 기준선 모의 시험, MSVC 대상 check·Clippy, Windows x64 GNU LLVM Release·테스트 교차 링크 통과. 모의 마우스 6건은 BLE와 수신기 분리, 다중 후보, 보고서 길이, 출력 제한, 잔량 0~255 및 충돌을 검사한다. 실제 Windows에서 기기 식별, 잔량, HID++ 기능·버튼·충전은 미검증이다.

## P4 A · Bluetooth 목록과 HID 대조 · 2026-12-29

- `b26e4e5` 실기는 K100 사전 검사 통과 후 MX 검색에서 NotFound, HID 쓰기 시도 0건, 종료 코드 3이었다. 실제 마우스 PID, 배터리 잔량이나 충전 여부는 확인되지 않았다. 연결 해제 또는 기능 미지원으로 단정하지 않는다.
- `31274cf`에서 [별도 BLE 목록과 숫자 속성 대조](MX-REVIEW.md#첫-실기-미발견-후-변경)를 구현했다. 이전에 버리던 다른 PID의 Logitech BLE 단서와 일부 조회 오류를 구분한다. 이번 시험도 보고서 송신과 버튼 변경은 없다.
- macOS Rust 160건, fmt·Clippy, 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 12건 및 기준선 모의 시험, Windows MSVC 대상 check·Clippy와 x64 GNU LLVM Release·테스트 교차 링크 통과. 새 모의 시험 9건은 문자열 형식 차이, BLE만 확인된 경우, 다른 PID, 캐시 분리, 일부 조회 실패 등을 다룬다. 다음은 [P4 A](P4-A.md) 실기에서 검색 단계별 결과를 확인한다.

## P4 · Logi Bolt 수신기 연결 확인 · 2026-12-29

- `50d56c8` 실기에서 HID 21개 중 Logitech 9개, BLE·FF43·B034 식별자 각각 0개, Logitech PID C548을 관측했다. BLE 결과는 NotFound, HID 쓰기 시도는 0건, 종료 코드는 3이었다. 사용자가 USB 수신기 사용을 확인했다.
- 새 설정의 `devices.transport`는 `logi_bolt`다. 기존 `bluetooth_le` 설정도 그대로 읽고 저장한다. 장치 제어는 둘 다 기본으로 꺼져 있다. macOS에서 설정 6건과 제어 앱 충돌 판정 5건을 통과했다.
- 다음 실기는 [Bolt 수신기 열거와 조회](P4-BOLT.md)다. 수신기 번호만으로 마우스 식별, 잔량·충전 또는 버튼 지원을 확정하지 않는다.
- `d2b5ff3`에서 수신기별 용도·길이 검사와 등록 기록 판정을, `9719095`에서 두 번의 확인과 Windows 독점 조회를 추가했다. 실제 수신기에서 응답을 받기 전까지 자동 제어는 하지 않는다.
- macOS Rust 173건, fmt·Clippy, 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 13건 및 기준선 모의 12건 통과. Windows MSVC 대상 check·Clippy와 x64 GNU LLVM Release·테스트 교차 링크 통과. Windows에서의 프로세스 검사, 두 HID 응답 경로와 장치 동작은 미검증이다.

### C548 메타데이터 실기 결과와 앱 충돌 안내

- `16db145`에서 K100 사전 검사와 C548의 8개 컬렉션 검사를 통과했다. 제어 앱 이름 검사에서 충돌이 감지돼 등록 정보 확인창 전에 종료됐다. 쓰기 시도 0건, 종료 코드 1이다. 구체적인 프로세스와 수신기 사용 여부는 확인하지 못했다.
- 관측한 8개 컬렉션을 회귀 시험에 반영했다. 이제 고정된 마우스 제어 앱 목록에 해당하는 이름만 표시한다. 중복은 제거하며 다른 앱의 이름, 경로와 PID는 남기지 않는다. 2/2 동의 전 사용자가 원하면 앱만 다시 검사한다. 이후 충돌과 불완전한 검사는 중단한다. 앱 자동 종료와 서비스 설정 변경은 없다.
- macOS Rust 178건, fmt·Clippy, 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 13건과 기준선 12건 통과. Windows MSVC 대상 check·Clippy와 x64 GNU LLVM Release·테스트 교차 링크 통과. 다음은 [Bolt 시험](P4-BOLT.md)에서 감지된 이름 또는 등록 정보 응답을 확인한다. 새 창·재검사 및 실제 GET은 실기 미검증이다.

## P4 · Bolt 등록 결과와 MX 연결 조회 · 2026-12-30

- `9d3574d` Windows 실기에서 C548의 6개 등록 칸 중 2번의 마우스 B034와 다른 다섯 건의 08 응답을 확인했다. HID 쓰기 시도 6건, 종료 코드 0이다. Options+의 agent·appbroker 이름이 최초 감지됐다. 재검사 통과와 트레이에서 보인 G HUB 사이의 인과관계는 확인되지 않았다.
- `a11f21a`에서는 매번 새로 읽은 등록 기록으로 조회 대상을 정한다. `8ac3005`에서 [연결, 배터리와 세 버튼 읽기](P4-MX-LIVE.md)를 추가했다. 초기 제어 앱 검사를 통과하면 확인창 직전 검사 결과도 출력한다. 기존 수신기 전용 시험에는 마우스 요청을 추가하지 않았다.
- macOS에서 Rust 194건, fmt·Clippy, 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 14건과 기준선 모의 시험 12건 통과. Windows MSVC 대상 check·Clippy와 x64 GNU LLVM Release·테스트 교차 링크 통과. 다음은 Windows에서 `mx-live-test`의 실제 응답을 확인한다. 충전 정확도와 버튼 제어·복원은 별도 실기 검증 대상이다.

### MX Master 3S 실제 응답과 버튼 신호 시험

- `8c22084`에서 C548 2번 칸의 B034가 HID++ 4.5로 응답했다. 조회 23회와 종료 코드 0을 확인했다. 배터리 1004는 100%, 상태 0, 외부 전원 0이었다. 1B04는 8개 컨트롤을 보고했다. 뒤로·앞으로·엄지 받침은 모두 임시 입력 보고가 켜져 있었다. 설정 주체나 지속성, 충전 중의 정확도는 미확인이다.
- `388f7ec`에서 제한 시간과 취소 처리기가 있는 HID 읽기를 보고서 크기별로 공유했다. `ba5f88e`에서 기존 설정을 건드리지 않는 [세 버튼 관찰 시험](P4-MX-BUTTONS.md)을 추가했다. 다음은 12초 동안 세 버튼의 눌림·해제를 실제 조작과 대조하는 단계다.
- macOS Rust 203건, fmt·Clippy, 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 15건과 기준선 모의 시험 12건 통과. Windows MSVC 대상 check·Clippy 및 x64 GNU LLVM Release·테스트 교차 링크 통과. 새 Windows 창과 실제 입력 신호는 미검증이다. 실제 볼륨·Win+D와 버튼 복구 시험은 남아 있다.

### MX Master 3S 버튼 실기 결과와 Windows 동작 시험

- `e029ca3` Windows 실기에서 수신기 6회와 마우스 17회 조회 후 뒤로·앞으로·엄지 받침의 눌림과 해제를 각각 1/1로 관측했다. 순서 일치와 종료 코드 0을 확인했다. Glance는 이때 음량과 Win+D를 실행하지 않았다.
- `40c21cf`에서 [24초 Windows 동작 시험](P4-MX-ACTIONS.md)을 추가했다. 기존 설정을 다시 확인하고 눌림·해제 한 쌍마다 한 번만 실행한다. 음량을 내린 뒤 원래 값으로 복원한다. 엄지 받침은 두 번에 걸쳐 바탕화면과 안내창 전환을 확인한다. 중단 시 자동 입력은 없다. 마우스 재설정과 새로운 의존성도 없다.
- macOS에서 Rust 215건, fmt·Clippy, 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 16건과 기준선 모의 시험 12건 통과. Windows MSVC 대상 check·Clippy와 x64 GNU LLVM Release·테스트 교차 링크 통과. 다음은 Windows에서 음량과 창 복귀를 대조하는 단계다. 실제 Core Audio, Win+D, 중복 동작, 길게 누르기와 재연결·복구는 미검증이다.

### MX 음량 표시와 Win+D 복귀 판정

- `e2fb1ad` 실기에서 Windows 기본 출력의 34 → 32 → 34와 버튼 순서 일치를 확인했다. Win+D 두 번, 바탕화면 감지, 사용자 확인으로 기존 창 복귀를 기록했다. 안내창의 전경 복귀는 확인하지 못했고 `stopped=Focus`, 종료 코드 3이었다. Windows 기본 음량 표시창은 보이지 않았다.
- `02122f6`은 마지막 Win+D 후에만 다른 창의 일시적인 활성화를 허용한다. 같은 안내창의 전경 복귀와 최소화 후 복원을 구분한다. 전송 전 검사와 2.5초 제한은 유지한다. 추가 입력이나 강제 활성화는 없다.
- `8501bc1`은 음량을 쓰고 검증한 수치로 네이티브 하단 표시를 갱신한다. 표시 시한과 음소거, 실패·취소 처리는 시험과 독립된 모듈에 두었다. 일상 사용 요구사항을 PRD와 M02에 반영했다. 현재 실행 경로는 [P4 음량 시험](P4-MX-ACTIONS.md)이며 P6 상주 루프 연결은 남아 있다.
- macOS에서 Rust 222건, fmt·Clippy, 데모, 격리 ZLE, Release 모의 실행과 PowerShell 모의 시험 28건 통과. Windows MSVC 대상 check·Clippy와 x64 GNU LLVM Release·테스트 교차 링크 통과. 새 표시의 실제 렌더링·포커스·클릭 통과와 창 복귀 판정은 Windows 실기 미검증이다.

### MX 하단 표시 실기 결과와 측면 버튼 반복 시험

- `995486b` 실기에서 2 → 1 → 2, 하단 막대에 대한 사용자 확인, 바탕화면과 최소화된 안내창의 복귀, 종료 코드 0을 기록했다. 안내창은 전경으로 오지 않았다. 마우스 배터리 95%가 관측됐다. 충전 상태 전환과 브라우저 중복 동작 여부는 미확인이다.
- `f9c7245`에서 [두 번 길게 누르기](P4-MX-REPEAT.md)를 추가했다. P1의 350ms·95ms 반복 규칙과 실제 음량 상한을 분리했다. 읽기 스레드가 새 입력이나 종료를 알리면 보류 중인 쓰기를 막는다. 각 해제 시 예약 취소와 450ms 후 음량을 확인한다. Windows 세션 알림을 위해 기존 windows-sys의 Win32_System_RemoteDesktop 기능을 활성화했다. 새 패키지와 원격 연결은 없다.
- macOS Rust 230건, fmt·Clippy, 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 17건과 기준선 12건 통과. Windows MSVC 대상 check·Clippy와 x64 GNU LLVM Release·테스트 교차 링크 통과. 다음은 Windows 실기 길게 누르기 시험이다. 각 방향 세 단계 제한 이후의 실제 쓰기, 잠금·절전·분리·장치 변경에 따른 중단과 복구는 별도 검증한다.

### MX 반복 시험 중 다른 기능 보고서 수신

- [`14e9c33` 실기](P4-MX-REPEAT.md)에서 뒤로 765ms, 첫 반복 355ms, 450ms 후 음량 유지가 확인됐다. 앞으로 첫 누름 직후 48 → 46 → 44 → 42 → 44에서 `UnexpectedFeature`로 중단됐다. 해당 보고서의 정체와 앞으로 해제 여부는 알 수 없다.
- `b1f13dd`는 반복 시험에서만 2150 인덱스를 추가 조회하고 확인된 1004·2150·1B04 보조 알림을 분리한다. 미확인 입력은 중단 사유를 출력한다. 같은 음량 경로에 모의 알림을 넣어 48 복귀, 반복 예정 시각의 해제 우선과 미확인 입력 후 추가 쓰기 금지를 검사했다. [근거와 범위](MX-REVIEW.md#10-길게-누르는-동안의-hid-알림-처리)를 기록했다.
- macOS Rust 237건, fmt·Clippy, 데모, 격리 ZLE, Release 모의 실행, PowerShell 실행기 17건과 기준선 12건 통과. Windows MSVC 대상 check·Clippy와 x64 GNU LLVM Release·테스트 교차 링크 통과. 다음은 Windows에서 같은 두 버튼을 한 번씩 길게 눌러 양방향 반복·정지와 시작 음량 복귀를 확인하는 것이다. `Background events`와 중단 시 `blocked`를 함께 확인한다.

### MX 양방향 반복 실기 통과

- [`012d761` 재시험](P4-MX-REPEAT.md)에서 가로 휠 알림 3건과 버튼 보조 알림 4건을 구분했다. 양쪽 버튼 각각 1/1, 첫 반복 351·361ms, 양쪽 해제 450ms 후 정지와 44 → 38 → 44 복귀를 확인했다. 종료 코드 0이었다. 이전 중단 원인은 여전히 미상이다.
- 관측한 눌림 시간과 보고서 건수를 회귀 시험에 반영했다. 개별 알림 시각과 순서는 합성했다. 장기 반복, 출력 전환·절전·무선 단절, 설정 복구와 Windows 가로 스크롤은 별도 확인한다.
