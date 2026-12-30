# Glance

**키보드를 내려다보면 입력 언어, PC 부하, 마우스 잔량과 원격 접속 상태를 알 수 있다.**

Windows에서 Corsair K100 RGB OPX(USB `1B1C:1B7C`)와 Logi Bolt USB 수신기로 연결한 Logitech MX Master 3S를 함께 관리하는 경량 도구. 세벌식으로 입력할 때는 숫자열까지 파란색, 영어로 입력할 때는 알파벳과 스페이스바만 주황색으로 표시한다.

> P0·P1의 Rust 코어와 모의 CLI를 구현했다. 사용자의 [Windows 시험](docs/P2-A.md#1b7c-첫-windows-관측)에서 모의 실행과 K100 1B7C 한 대의 읽기 전용 열거 결과를 확인했다. 제조사 앱 4개 프로세스의 [첫 기준선](docs/PLAN.md#결과-기록-양식)을 기록했다. Glance 상주 앱과 리소스 실측, 실제 장치 제어 검증은 남아 있다. 실제 환경에서 검증을 마칠 때까지 제조사 앱은 제거하지 않는다.

[설정 데모 원본](demo/glance.html) · [제품 명세](PRD.md) · [기능별 인수 조건](FEATUREMAP.md) · [구조와 데이터 흐름](ARCHITECTURE.md) · [개발·성능 검증 계획](docs/PLAN.md)

## Windows 시험 실행기

[Glance-Test.cmd 받기](https://github.com/beomeodev/glance/releases/download/win-test-a34ec26/Glance-Test.cmd) · [시험 방법과 복구](docs/WINDOWS-TEST.md)

처음 한 번만 CMD를 받아 둔다. 이후에는 iCUE를 정상 종료하고 같은 파일을 더블클릭한다. 실행기가 지정된 시험 빌드를 받아 검증하고 키보드 사전 검사를 실행한다. [Bolt 수신기 조회](docs/P4-BOLT.md) 때도 이 검사를 거치며 Logi Options+도 종료해 둔다. 서명되지 않은 Windows 11 x64 개발용 시험이다.

## 개발과 검증

저장소 루트에서 Rust stable(2024 에디션, 시험 버전 1.101.0), rustfmt와 Clippy를 사용한다. Node.js는 기존 데모 검사에만 필요하다. macOS에서 rustup 설치 후 현재 셸에 Cargo 경로가 없으면 `. "$HOME/.cargo/env"`를 먼저 실행한다.

~~~sh
cargo run --locked -- mock
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
node tests/demo.test.mjs
node tests/mx-scroll.test.mjs
~~~

`mock`은 빌드에 포함된 [기본값](config.example.toml)을 읽고 합성 장치, 가상 시계와 출력 기록기로 한 번 실행한 뒤 종료한다. 실제 입력·장치·네트워크·로그인 설정에 접근하지 않는다. `enumeration sends=0`, `SSH probes=0`, `static writes=1`을 확인한다. macOS에서는 `python3 tests/zle_smoke.py`로 [격리된 셸 실험](docs/SHELL.md)도 실행할 수 있다.

### Windows 11 x64 첫 실행

[P2 A 진단 절차와 기준선 측정 방법](docs/P2-A.md)를 읽고 기존 제조사 앱 상태에서 기준선을 남긴 다음, Rust MSVC와 C++ 빌드 도구가 있는 PowerShell에서 실행한다.

~~~powershell
cargo run --release --locked -- enumerate
~~~

이 명령은 **1B1C:1B7C의 HID 메타데이터만** 표시한다. `UnverifiedPair`는 관측된 컬렉션 구성과 제조사 보고서 길이가 후보 조건에 맞는다는 뜻이다. 다른 OS에서는 오류로 종료한다.

다음 단계는 [P2 B 사전 검사](docs/P2-B.md)다. iCUE를 켠 채 `cargo run --release --locked -- preflight`로 경합 차단을 확인한다. 열거와 사전 검사에서는 HID 보고서를 보내지 않는다. 별도 확인 인자를 받는 속성 진단은 실제 USB 송신이 필요하다. 1B7C 한 대에서 제품 ID·펌웨어·배열 조회를 확인했다.

[P2 C 모드 왕복](docs/P2-C.md)은 B를 통과한 기기에서 복구 경로와 기존 입력을 확인한 뒤에만 진행한다. Windows 실기 한 대에서 모드 전환, 기존 프로필 복귀와 입력 유지를 확인했다.

[P2 D 조명 시험](docs/P2-D.md)은 C를 통과한 1B7C에서 여섯 영역을 한 번씩 점등하고 복귀한다. 한 대에서 여섯 위치와 색상, 순서를 확인했다.

[P2 E 입력 시험](docs/P2-E.md)은 기존 프로필과 일반 입력이 정상인지 확인한 뒤 진행한다. 13초간 G1~G6와 왼쪽 다이얼, 5초간 오른쪽 롤러를 구분한다. 앱 실행과 키 재할당은 하지 않는다. Windows 실기 한 대에서 G키 6개와 왼쪽 다이얼의 클릭·회전량이 실제 조작과 일치했다. 고정 시험 순서와는 달라 종료 코드 3이 나왔다. 기존 오른쪽 롤러의 음량 급등락은 시험 중에도 나타났다. 이 증상이 있으면 롤러를 다시 조작하지 않는다.

[P2 정적 조명 유지 시험](docs/P2-HOLD.md)에서 사용자의 1B7C는 G1 파란색을 75초간 유지했다. 종료 직전 조회 결과는 이미 하드웨어 모드였으며 기존 프로필과 일반 입력이 정상으로 돌아왔다. 조명을 재전송하지 않고 [모드만 세 번 더 조회한 비교 시험](docs/P2-CHECK-MODE.md)에서는 세 번 모두, 그리고 75초 뒤 정리 직전에도 소프트웨어 모드였다. G1 점등과 복귀도 정상이었다.

[P3 한영 조명 시험](docs/P3-IME.md)에서 날개셋 세벌식의 영문 → 한글 → 영문 조명 전환과 하드웨어 모드 복귀를 확인했다. Glance 시험 입력칸에서 두 상태만 전환하는 경우에 한정한 결과다. RGB 채널 최댓값을 204로 높인 시험에서 밝기와 색감도 확인했다. 다른 앱의 입력 상태 감지는 미검증이다.

[P4 A 마우스 정보 확인](docs/P4-A.md)에서 Bluetooth 직결 후보는 없었고 Logitech `046D:C548`이 관측됐다. 사용자가 USB 수신기 연결을 확인했다. 이 번호로는 수신기에 연결된 마우스 모델까지 알 수 없다.

[P4 Bolt 시험](docs/P4-BOLT.md)에서 수신기 등록 정보 6건을 읽었다. 2번 칸에 B034 마우스 후보가 있었고 나머지 다섯 칸은 08로 응답했다. 등록 기록만으로 현재 연결 여부를 판단하지 않는다.

[P4 MX 연결과 배터리·버튼 조회](docs/P4-MX-LIVE.md)에서 B034의 HID++ 4.5 응답, 잔량 100%와 세 버튼의 임시 보고 설정을 확인했다. 충전 전환과 실제 버튼 동작은 별도 검증 대상이다.

[P4 MX 버튼 신호 확인](docs/P4-MX-BUTTONS.md)에서 뒤로·앞으로·엄지 받침의 눌림과 해제를 각각 한 번씩 순서대로 확인했다.

[P4 MX 음량과 바탕화면 시험](docs/P4-MX-ACTIONS.md)은 별도 동의 후 24초 동안 측면 버튼으로 Windows 전체 음량을 내리고 복원하며 엄지 받침 두 번으로 Win+D 왕복을 시도한다. 마우스 설정을 바꾸지 않는다. Windows에서 34 → 32 → 34를 다시 읽었고 사용자는 창 복귀를 확인했다. 기존 빌드는 안내창이 먼저 활성화되지 않아 확인을 중단했다. `995486b`에서 2 → 1 → 2로 조절했고 사용자가 화면 하단 막대를 확인했다. 안내창은 다른 창 뒤에서 복원됐고 종료 코드 0이었다.

[P4 MX 측면 버튼 길게 누르기](docs/P4-MX-REPEAT.md)는 실제 음량을 방향별 최대 세 단계 조절하며 두 번의 해제 후 정지와 원래 음량 복원을 확인한다. `012d761` 실기에서 양쪽 첫 반복 351ms·361ms, 각 해제 450ms 후 음량 유지, 시작값 44 복귀를 확인했다.

[P4 MX 기본 입력 시험](docs/P4-MX-INPUT.md)에서 세로 휠, 일반 클릭 세 가지, 측면 버튼을 확인했다. `9ea909f`의 안내창에 탐색 메시지는 없었다. 가로 휠은 2150 알림이 388건이었지만 Windows 좌우 메시지가 모두 0건이었다.

[P4 MX 가로 휠 시험](docs/P4-MX-WHEEL.md)에서 `a053e41`로 HID++ 전용 보고 모드와 안내창의 양방향 이동을 확인했다. 시간 제한으로 마지막 정지 판정은 미완료다.

[P4 MX 브라우저 가로 스크롤 시험](docs/P4-MX-SCROLL.md)은 기본 브라우저로 로컬 표를 열고 실제 Windows 가로 입력을 좌우 한 번씩 보낸다. 표의 이동, 중복 입력 및 750ms 정지를 함께 확인한다. Windows 실기 검증과 일반 앱 상주 지원은 남아 있다.

## 미리보기

![Glance 데모에서 생성한 K100 키별 조명 예시](demo/keyboard.svg)

저장소를 받은 뒤 `demo/glance.html`을 브라우저로 연다. 별도 설치와 네트워크 연결이 필요 없다. GitHub에서는 HTML 코드가 보이므로 파일을 다운로드한 뒤 연다. macOS에서는 프로젝트 루트에서 `open demo/glance.html`로 실행할 수 있다.

1. 한글과 영어를 바꿔 숫자열과 스페이스바를 본다.
2. CPU를 24%에서 25%로, 배터리를 9%에서 10%로 바꾼다.
3. 충전을 켜고 G키를 눌러 본다. 프로필을 바꿔도 G키의 연결 표시는 유지된다.
4. 설정 화면에서 색과 밝기를 바꿔 본다. 저장은 해당 브라우저의 로컬 저장소에만 적용된다.

데모의 장치 상태는 모두 모의 값이다. 미리보기의 버튼은 실제 프로그램을 실행하거나 키 입력을 전송하지 않는다.

## 설계와 검증 자료

| 문서 | 확인할 내용 |
| --- | --- |
| [K100 코드 검토](docs/K100-REVIEW.md) | 제품별 검증 범위, 키와 LED 주소, 다이얼, 복구 |
| [MX Master 3S 코드 검토](docs/MX-REVIEW.md) | Bolt 수신기와 Bluetooth 직결, HID++ 버튼과 충전 신호, 라이선스 |
| [Windows 연동 검토](docs/WINDOWS-INTEGRATION.md) | 한영·잠금 상태, 성능 카운터, 볼륨, SSH 오입력 방지 |
| [설정 예시](config.example.toml) | 초기 기본값과 로컬에서 정할 항목 |
| [Codex 인수인계](docs/CODEX-START.md) | 맥미니에서 시작하는 첫 구현 작업과 Windows 검증 경계 |
| [데모 검증](docs/DEMO-TESTS.md) | 로컬 테스트 방법과 확인한 범위 |

## 작업 환경

맥미니에서 플랫폼 독립 로직과 모의 장치 테스트를 구현할 수 있다. 실제 USB·Bluetooth 통신, Windows 입력기와 장치 복구, 리소스 비교는 장치가 연결된 Windows PC에서 진행한다. 소스 검토와 장치 검증을 구분해서 기록한다.

이 저장소에는 실제 호스트 주소, 장치 일련번호, 개인 설정, 키 입력 기록을 넣지 않는다. 참고 프로젝트의 소스와 바이너리를 포함하지 않는다. 각 프로젝트의 라이선스와 사용 조건은 장치별 검토 문서를 확인한다.
