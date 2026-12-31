# K100 RGB 하드웨어 호환성 및 소스 검토

2026-12-27 · Windows용 Glance 설계 근거 · **1B7C 한 대에서 속성·모드 왕복 확인 및 여섯 곳 점등 관찰**

**우선 대상은 K100 RGB OPX(USB `1B1C:1B7C`)로 확정했다.** 사용자가 제공한 Windows 장치 열거 결과에서 이 ID를 확인했다. 첫 번째 실기 관문은 해당 키보드가 소프트웨어 모드에서 문자 입력, 오른쪽 볼륨 롤러와 미디어 키를 유지하면서 G키와 왼쪽 다이얼 이벤트를 개별로 전달하는지 확인하는 것이다. iCUE 삭제와 자동 시작 등록은 이 판정을 얻기 위한 선행 조건이 아니다.

## 1. 참조 범위

- [Garulf/corsair-keyboard @ fcc89b7](https://github.com/Garulf/corsair-keyboard/tree/fcc89b73f249077b7d7a42931e8a85c29e879844)의 [Cargo.toml](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/Cargo.toml#L5-L10) 기준 버전은 `0.1.0`, Rust 2024, `rust-version = 1.95`다. 이는 참조 프로젝트의 빌드 요건이다. 해당 저장소의 코드 링크를 이 커밋에 고정했다.
- [커세어 기계식 설명서](https://assets.corsair.com/image/upload/corsairmedia/sys_master/productcontent/NA_K100_RGB_Mechanical_QSG_AC.pdf)와 [광축 설명서](https://assets.corsair.com/image/upload/corsairmedia/sys_master/productcontent/AP_K100_RGB_Optical_Mechanical_QSG_Web_AD.pdf)는 자체 프로필 재생과 소프트웨어 제어를 구분한다. 외부 프로그램이 조명 제어권을 얻은 후에도 온보드 매크로가 그대로 동작한다고 가정하지 않는다.
- 상류의 [라이선스 선택지](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/Cargo.toml#L8)는 MIT 또는 Apache-2.0이다. 직접 코드를 가져올 때는 선택한 조건과 포함 범위를 기록한다. MIT를 선택하면 [저작권 및 허가 고지 전문](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/LICENSE-MIT)을 해당 코드와 배포물에 함께 둔다. 이 문서는 코드 재배포 없이 동작과 차이점을 기록한다.
- 소스, 문서 및 사용자가 제공한 [Windows 속성 확인 결과](P2-B.md#시험-b-결과)와 [모드 왕복 결과](P2-C.md)를 검토했다. 장시간 제어, 펌웨어별 호환성, 나머지 물리 LED 위치 및 Glance 상주 CPU·메모리 측정은 남아 있다.

## 2. Windows에서 가장 먼저 확인할 사항

[장치 목록](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/model.rs#L1-L23)에는 공통 VID `1B1C`와 다음 PID가 있다.

| PID | 상류 모델명 | 상류 tested | Glance 초기 취급 |
|---|---|---|---|
| **`1B7C`** | **K100 RGB Optical-Mechanical (OPX)** | **false** | **실제 대상. 한 대에서 모드 왕복, 여섯 곳 점등, G키·왼쪽 다이얼 수신 관찰** |
| `1BC5` | K100 RGB Optical-Mechanical | true | 비교 자료에 한정 |
| `1B7D` | K100 RGB Mechanical | false | 후순위 변형, 자동 제어 제외 |
| 기타 | 확인 불가 | — | 자동 제어하지 않고 식별 정보만 표시 |

상류의 `tested`는 해당 개발자의 표시다. `1BC5` 시험 결과를 `1B7C`에 적용할 수 없다.

### 관찰한 인터페이스와 검증할 역할

| Windows 열거 결과 | Glance의 처리 |
|---|---|
| `MI_00`의 `COL01` 키보드, `COL02` 소비자 제어, `COL03` 마우스 | 일반 입력을 그대로 둔다. 이 마우스 컬렉션은 K100의 일부이므로 Logitech MX Master 3S로 분류하지 않는다. |
| `MI_01`, `MI_02` 제조사 전용 HID | 두 인터페이스의 명령·입력 역할은 아직 미확인이다. 번호와 용도 코드가 우연히 같아도 번호로 역할을 추정하지 않는다. |

### `1B7C`의 교차 근거

- ckb-next의 [제품 코드 정의](https://github.com/ckb-next/ckb-next/blob/ed70884da8c66c9ea9fb08c30f37fbcc67a250cb/src/daemon/usb.h#L107-L108), [Bragi Jumbo 분기](https://github.com/ckb-next/ckb-next/blob/ed70884da8c66c9ea9fb08c30f37fbcc67a250cb/src/daemon/usb.h#L298), [LED 개수](https://github.com/ckb-next/ckb-next/blob/ed70884da8c66c9ea9fb08c30f37fbcc67a250cb/src/daemon/led_bragi.c#L44-L45)도 광축 `1B7C`에 대형 Bragi 보고서와 193개 LED를 사용한다. Glance가 검증할 형식을 좁혀 주지만 Windows HID 보고서 길이와 키별 위치는 실제 기기에서 대조해야 한다.
- [ckb-next #651의 G키 재할당·매크로 성공 사례](https://github.com/ckb-next/ckb-next/issues/651#issuecomment-954674313)와 [같은 이슈의 다이얼·측면 LED·숫자 3 키 색상 문제](https://github.com/ckb-next/ckb-next/issues/651#issuecomment-1031268530)가 함께 있다. 과거 Linux 시험 브랜치 사용자 경험으로, 모든 댓글에 개별 기기의 PID가 명시되지는 않는다. Windows의 입력 경로, 사용자의 펌웨어, 한국어 배열과 중앙 클릭의 독립 동작은 이 사례만으로 판단할 수 없다.

### 재현 및 읽기 전용 검사

다음 **Windows PowerShell** 명령은 장치를 바꿨거나 재현할 때만 사용한다. 현재 커세어 제품의 PID만 출력하며 설정을 바꾸지 않는다.

```powershell
Get-PnpDevice -PresentOnly | ForEach-Object { if ($_.InstanceId -match 'VID_1B1C&PID_([0-9A-F]{4})') { $Matches[1] } } | Sort-Object -Unique
```

1. 초기 진단에서는 PnP 및 HID 열거 정보만 수집한다. [상류 열거 코드](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/hid.rs#L23-L60)의 대상은 사용 페이지 `0xFF42`에서 명령 `0x01`, 입력 `0x02` 두 인터페이스다. PID가 같은 두 장치를 섞지 않도록 Windows 컨테이너 ID로 묶는다. 두 제조사 인터페이스의 HID 기능 정보에서 사용 페이지·용도·입출력 보고서 크기를 조회한다. 보고서 ID 포함 여부를 구분해 상류 전송 길이와 대조한다. 짝이 빠지거나 중복되거나 길이가 맞지 않으면 쓰지 않고 중단한다.
2. **진단에서 `Session::start`를 호출하면 이미 쓰기가 발생한다.** [세션 생성](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/session.rs#L31-L47)은 속성 조회 뒤 즉시 소프트웨어 모드로 전환한다. [종료 처리](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/session.rs#L110-L145)도 장치에 명령을 보낸다. 펌웨어 및 물리 배열에 대한 프로토콜 질의는 단순 열거와 별개로 구분한다.
3. 제어 시험 시 [충돌 후보](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/daemon/src/conflict.rs#L3-L13)를 확인한다. iCUE 창이 닫혀 있어도 관련 서비스가 남아 있을 수 있다. 점유가 의심되면 사용자에게 경합 원인을 표시하고 키보드 쓰기를 보류한다. 프로세스 강제 종료, 서비스 변경, 장치 초기화는 자동으로 수행하지 않는다.

## 3. 재사용할 부분과 바꿀 부분

| 주제 | 확인한 동작 | Glance 설계 |
|---|---|---|
| 통신 | [패킷](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/bragi/src/packet.rs#L1-L8) 본문 1,024바이트. [HID 전송](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/hid.rs)은 출력 앞에 보고서 ID 바이트를 더하고 입력 인터페이스는 최대 64바이트를 읽는다. | 명령·응답을 한 작업자에서 직렬화한다. [요청 대기](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/device.rs#L32-L67)가 입력이나 설정 UI를 막지 않게 한다. |
| 조명 | [일반 프레임](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/leds.rs#L1-L74)은 193개의 RGB와 2바이트 헤더로 총 581바이트다. 별도 표시등 데이터와 구분된다. | 영역별 상태를 합쳐 전체 프레임을 구성한다. **마지막으로 전송에 성공한 프레임**과 동일하면 쓰기를 건너뛴다. 연결 세대가 바뀌면 캐시를 비운다. |
| 자원 | [상류 루프](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/daemon/src/runtime.rs#L100-L141)와 [제어기](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/daemon/src/controller.rs#L363-L396)는 매 주기 렌더링 및 장치 쓰기를 시도한다. [동일 프레임 생략](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/daemon/src/runtime.rs#L201-L211)은 구독자 전송 경로에 있다. | 프레임 단위 반복을 없애고 상태 변화·충전 점멸·유휴 전환·통신 유지에 필요한 시점만 깨운다. [상류 유지 신호 24초](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/session.rs#L10-L15)를 별도로 관리하고 장시간 정적 화면을 검증한다. |
| G키 | [입력 비트맵](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/input.rs#L16-L48)의 이전 상태와 비교해 눌림과 해제를 분리한다. [키맵](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/actions/src/config.rs#L295-L304)은 명시한 키의 기본 보고를 선택적으로 억제한다. | G1~G5만 눌림당 한 번 실행한다. G6은 두 프로필 모두 아무 동작도 없어야 한다. 기본 숫자·매크로 이벤트가 중복되는지도 검사한다. 원시 입력 비트맵과 입력 문자열은 저장하지 않는다. |
| 다이얼 | [상류 다이얼](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/actions/src/dial.rs#L50-L141)은 짧게 눌러 모드를 바꾸고 사용자 정의 press를 길게 눌렀을 때 처리한다. [일반 키 재매핑](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/actions/src/config.rs#L1-L7)에서도 중앙 버튼을 보호한다. | **Glance 전용 처리 필요.** 회전 변화량으로 시계 방향 아래, 반시계 방향 위를 전송한다. 중앙 버튼은 한 번 눌러 재생·일시정지를 한 번만 전송한다. 모드 순환과 길게 누르기를 넣지 않는다. |
| 포커스 | [상류 포커스 추적](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/daemon/src/focus.rs#L1-L27)은 250ms마다 활성 앱을 확인한다. | G키를 누르는 시점에 활성 창을 판별한다. 터미널 프로세스가 떠 있는 것만으로 터미널 동작을 선택하지 않는다. SSH 접속 가능 여부도 셸 입력 준비의 증거가 될 수 없다. |
| 부가 기능 | [상류 README](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/README.md#L163-L188)에 SDK 호환 프로세스와 ANSI 화면의 한계가 기록돼 있다. | `bragi`와 `k100`의 필요한 동작을 참고한다. 상류 데몬 전체, SDK 호환 프로세스, 녹화기, 오디오 캡처, 온보드 편집, 폴링률·디바운스 변경은 제외한다. |

## 4. 물리 키 검증표

[키 정의](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/actions/src/keys.rs#L54-L190)와 [LED 상수](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/leds.rs#L22-L51)에서 얻은 **0 기준 물리 인덱스 후보**다. Windows 가상 키 코드와 다르다. 입력 맵에는 138개 자리가 있으며 RGB 프레임은 장식 조명까지 포함한다.

| 키 또는 영역 | 인덱스 후보 | 검증 포인트 |
|---|---|---|
| A~Z, 위 숫자열 1~0 | 4~29, 30~39 | 세벌식에서 숫자열을 보조 키패드와 구분 |
| Space, 기호 | 44, 45~56 | 한글·영문 모두 Space 연동. 역슬래시·원화 기호 위치와 배열 변형 확인 |
| Caps / Scroll / Insert / Num | 57 / 71 / 73 / 83 | 각각의 키 조명만 변경. Insert를 키패드 0과 분리 |
| F1~F4 / F5~F8 / F9~F12 | 58~61 / 62~65 / 66~69 | 각 묶음 왼쪽부터 1~4개, 남은 칸은 소등 |
| 키패드 1~9, 0 | 89~97, 98 | 0번은 맨 마지막. 소수점·연산자·Num Lock은 충전 점멸에서 제외 |
| 오른쪽 볼륨·미디어 | 102~104, 123~126 | 원래 기능 유지, 중복 입력 검사 |
| G1~G6, 좌측 다이얼 클릭 | 131~136, 137 | G키 LED 여섯 개는 공통 연결 상태. 클릭과 회전은 별도 이벤트 |
| 상단 바, 양측, 다이얼 링, 로고 | 138~159, 160~181, 182~189, 190~192 | 미할당 영역용 기본 조명. 다이얼 색은 기능 변경에 쓰지 않음 |

첫 시험에서 한 영역씩 짧게 점등해 실제 키캡과 대조한다. 특히 물리 배열, 한/영·한자 전용 키 유무, 오른쪽 Alt·Ctrl 위치와 세벌식 기호 범위를 기록한다. 한국어 입력기의 상태와 물리 키의 배치는 각각 검증한다. 한영 변환을 검출하기 위해 문자 키 자체를 재매핑하지 않는다.

[P3 한영 조명 시험](P3-IME.md)은 위 후보 중 4~29와 44, 30~39와 45~49·51~56만 사용한다. [상류 키 정의](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/actions/src/keys.rs#L50-L102)의 역슬래시 후보 49를 사용하고 배열에 따라 달라질 수 있는 50과 100은 끈다. 이 48개 위치 중 상단 3번만 P2 D에서 확인했다. 실제 원화 기호와 인접 키의 점등을 대조해야 한다.

### 상태 조명 일괄 시험의 표시 범위

[Garulf의 키 정의](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/actions/src/keys.rs#L103-L145)와 [ckb-next의 Bragi 키맵](https://github.com/ckb-next/ckb-next/blob/ed70884da8c66c9ea9fb08c30f37fbcc67a250cb/src/daemon/keymap.c#L372-L414)을 대조했다. F1~F12, Caps Lock·Num Lock·Scroll Lock·Insert, 키패드 숫자 10개의 후보 위치가 두 자료에서 일치한다. 이 26곳 중 [1B7C 실기 시험 D](P2-D.md)에서 개별 위치를 확인한 키는 키패드 3(91)뿐이다. 다른 PID의 결과나 전송 응답만으로 나머지 위치를 확정하지 않는다.

상태 조명 시험은 이 26곳에만 논리 프레임의 색을 옮긴다. 충전 점멸은 키패드 1~9와 0(89~98)에만 적용하고 Num Lock(83)은 독립적으로 표시한다. 키패드 연산자·Enter(84~88), 소수점(99), 위 숫자열과 나머지 영역은 소등한다. Insert는 덮어쓰기 상태를 알 수 없을 때 미확인색으로 표시한다.

[`1cd92c3` 실기](P3-STATUS.md)에서 MX 95%의 키패드 9 표시, F키 사용률 1·2·1칸, Caps·Num·Scroll 꺼짐·켜짐·꺼짐과 점멸·감광·소등·복원 미리 보기를 함께 시험했다. 사용자는 정상 동작을 확인했다. 조명 응답은 10/10이었고 하드웨어 모드로 복귀했다. 각 LED를 따로 시험하지 않아 같은 색으로 함께 켜진 키의 개별 배선 순서와 이번에 켜지지 않은 F키의 위치는 미확인이다.

## 5. 실기 통과 조건과 복구

### P2 B 속성 질의의 근거와 한계

Garulf의 [패킷 형식](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/bragi/src/packet.rs), [속성 번호](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/bragi/src/property.rs), [K100 조회](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/device.rs)를 참고했다. 외부 소스나 의존성을 추가하지 않고 GET(`02`)의 제품 ID(`12`), 펌웨어(`13`), 물리 배열(`41`)만 구현했다. 번호는 16진수다. [1B7C에서 관측한 명령 보고서 길이](P2-A.md#1b7c-첫-windows-관측) 이외에 응답 헤더, 여백, 숫자 인코딩은 미검증 가정이다.

[사전 검사](P2-B.md)는 메타데이터와 알려진 경합 후보만 검사한다. 별도 속성 명령에서는 독점으로 연 명령 컬렉션에 한해 [HidD_FlushQueue](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidsdi/nf-hidsdi-hidd_flushqueue)로 수신 대기 보고서를 비우고 하나씩 요청한다. GET 응답에는 속성 번호가 없다. 동일 값은 정상일 가능성이 있어도 중복과 구별할 수 없어 중단한다. 값이 서로 달라도 순서만으로 출처를 보증할 수 없으므로 장치 표시와 대조한다.

### P2 C 모드 전환과 반환

[시험 C](P2-C.md)는 [모드 속성 정의](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/bragi/src/property.rs), [패킷 구성](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/bragi/src/packet.rs#L28-L36), [ckb-next의 현재 모드 조회](https://github.com/ckb-next/ckb-next/blob/ed70884da8c66c9ea9fb08c30f37fbcc67a250cb/src/daemon/device_bragi.c#L152-L162)를 참고했다. SET 명령은 동작 모드 속성 `0x03`의 하드웨어(1)와 소프트웨어(2)만 생성한다. 응답 코드 확인 후 GET으로 각 전환 결과를 다시 확인한다. 기존 키맵, 버퍼, 프로필, LED 데이터는 건드리지 않는다. [상류 세션](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/session.rs)과 1BC5 모의 결과는 1B7C 성공의 근거로 사용하지 않는다.

진입 시도 중 통신이 끊기면 소프트웨어 모드에 진입했을 가능성을 고려해 같은 연결에서만 제한 시간 내에 복귀를 시도한다. [콘솔 처리기](https://learn.microsoft.com/en-us/windows/console/setconsolectrlhandler)는 해당 Glance 프로세스의 전환 구간에만 등록한다. 시스템이나 셸의 단축키 설정을 바꾸지 않는다.

### P2 D 일반 조명 시험

[시험 D](P2-D.md)는 [Garulf의 버퍼 구분](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/bragi/src/command.rs)과 [패킷 구성](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/bragi/src/packet.rs), [ckb-next의 RGB 전송](https://github.com/ckb-next/ckb-next/blob/ed70884da8c66c9ea9fb08c30f37fbcc67a250cb/src/daemon/led_bragi.c#L116-L147)을 참고했다. 일반 실시간 조명 버퍼 `0x22`에만 핸들 0으로 접근한다. [ckb-next의 보조 조명 간섭 기록](https://github.com/ckb-next/ckb-next/blob/ed70884da8c66c9ea9fb08c30f37fbcc67a250cb/src/daemon/device_bragi.c#L94-L119)을 고려해 보조 버퍼는 열지 않는다. 외부 코드는 포함하지 않았다.

상단 3, 키패드 3, G1, G6, 양측, 다이얼 링의 인덱스는 32, 91, 131, 136, 160~181, 182~189다. 사용자의 1B7C에서 [점등 위치와 색상](P2-D.md)을 눈으로 확인했다. 양측과 링은 각 영역을 일괄 점등했으므로 그 안의 개별 LED 순서는 미검증이다. 명령·상태가 일치하고 추가 응답 데이터가 없는 경우에만 다음 단계로 진행한다. 같은 쓰기 명령의 지연 응답을 구분하기 어려우므로 응답 수를 점등 검증 결과로 사용하지 않는다.

### P2 E 입력 알림 시험

[시험 E](P2-E.md)는 한 대의 FF42:0002에서 읽은 65바이트 보고서에 Windows의 보고서 ID 자리 1바이트가 포함된다고 가정한다. [알림 형식](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/bragi/src/notification.rs#L13-L31)과 [상태 변화 해석](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/input.rs#L16-L48)을 대조했다. ID 자리 바로 다음 바이트가 0일 때 알림 0x02는 하위 비트부터 읽고 0x05의 속성 0x60은 부호 있는 16비트 회전량으로 읽는다. 양수는 시계 방향이라는 가설을 한 칸씩 시험한다.

[키 인덱스](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/actions/src/keys.rs#L148-L178)에서 G1~G6와 중앙 버튼은 131~137, 음량은 103·104가 후보다. 눌린 대상이 없는 첫 보고로 기준을 잡는다. 저장하거나 표시하는 값은 선택한 버튼의 변화 횟수, 다이얼 회전량과 진단 판정뿐이다. 오른쪽 롤러가 Windows에서 독립적으로 동작하는지 사용자가 확인해야 한다.

상류의 [알림 속성](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/bragi/src/property.rs#L16-L20)과 [진단 명령](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/cli/src/diag.rs#L254-L272)을 검토했다. 1B7C에서 설정이 유지되는지와 원래 값으로 복구하는 방법이 미확인이라 0x92를 쓰지 않는다. 이 빌드는 키 매핑을 변경하지 않으며 알림이 없을 때 다른 PID의 설정이나 일반 키보드 수집으로 대체하지 않는다.

[첫 시험 E](P2-E.md)에서 G키와 왼쪽 다이얼 입력 합계는 사용자가 확인한 조작과 일치했다. 롤러 구간에서 왼쪽 다이얼 회전은 관측되지 않았다. 103·104는 [ckb-next의 정의](https://github.com/ckb-next/ckb-next/blob/ed70884da8c66c9ea9fb08c30f37fbcc67a250cb/src/daemon/keymap.c#L418-L419)와도 일치하지만 사용자 기기에서 오른쪽 롤러의 양방향 신호와 실제 Windows 음량이 일대일로 대응하는지는 미확인이다. 기존 급등락의 원인은 단정하지 않는다. 포착한 제조사 이벤트로 Windows 음량을 다시 변경하지 않는다.

### `1B7C` 최초 시험 순서

| 단계 | 실행 범위 | 통과 기준 |
|---|---|---|
| A · 식별 | 위 표의 제조사 컬렉션과 보고서 길이를 확인한다. 일반 입력을 건드리지 않는다. | 동일 장치의 명령·입력 역할이 유일하게 정해진다. 이때 장치로 보낸 보고서는 0건이다. |
| B · 속성 확인 | 경합이 없을 때 별도 진단으로 제품 ID, 펌웨어와 물리 배열만 요청한다. 속성 요청은 USB 송신이 발생한다. | HID 열거 결과와 프로토콜의 제품 ID가 모두 `1B7C`다. 응답 오류 시 소프트웨어 모드 진입을 생략한다. |
| C · 짧은 모드 왕복 | 복구 경로를 준비한 뒤 소프트웨어 모드에 짧게 진입하고 다른 설정을 변경하지 않고 즉시 반환한다. | 전후 모두 한영 입력과 일반 키, 미디어 제어가 정상이고 종료 시 장치가 기존 프로필로 돌아간다. |
| D · 조명만 | 키 할당을 바꾸기 전에 낮은 밝기로 상단 숫자 3, 키패드 3, G1·G6, 양측·다이얼 링을 순차 점등한다. | 인접 키 오점등, 색 채널 뒤바뀜, 문자·미디어 입력 손실이 없다. 장식 영역만 불일치하면 해당 영역 제어를 보류한다. |
| E · 이벤트만 | 실행 동작을 끈 채 G1~G6, 좌우 각 한 칸, 다이얼 중앙 클릭, 우측 볼륨 롤러를 따로 시험한다. 음량 급등락 이력이 있으면 롤러는 생략한다. | 각 G키와 중앙 클릭은 누름·해제 한 쌍, 회전은 방향과 칸 수가 일치한다. 오른쪽 볼륨 입력은 왼쪽 다이얼 동작과 섞이지 않는다. |

각 단계가 실패하면 임시 제어를 해제하고 기본 입력을 먼저 확인한다. 입력이 손실된 상태에서도 종료할 수 있도록 클릭 가능한 해제 동작과 자동 반환 제한 시간을 준비한다. 다른 PID 설정을 추측해서 재시도하지 않는다.

### P2 정적 조명 유지 시험

[75초 관찰](P2-HOLD.md)은 실기에서 위치와 색을 확인한 G1 프레임만 한 번 보낸다. 24초는 참조 구현의 유지 주기다. 1B7C의 자동 복귀 시각은 미확인이다. 첫 프레임 응답 뒤에는 유지 요청을 보내지 않고, 대기 종료 시점에 모드를 조회한다. 이미 하드웨어 모드라면 기존 핸들 해제와 추가 모드 변경을 생략한다. 조회 실패 시에는 같은 명령 핸들로 하드웨어 모드 복귀와 확인을 시도한다. 점등 시간은 사용자의 관찰로 판정한다.

[실기 관찰](P2-HOLD.md)에서 75초간 G1 점등이 유지됐으나 대기 직후 응답은 Hardware였다. 이에 따라 [비교 시험](P2-CHECK-MODE.md)에서는 동일한 한 프레임과 관찰 시간을 두고 24·48·72초에만 GET OPERATING_MODE를 추가한다. 같은 기기에서 응답을 확인한 읽기 요청으로 제어 상태를 확인하는 실험이다. 조회 자체가 모드 유지에 영향을 줄 수 있으므로 첫 시험의 전환 시각을 역산할 수 없다.

같은 1B7C의 비교 시험에서 사용자는 중간 Software 응답 3/3, 정리 전 Software, 종료 코드 0과 G1 점등·복귀 정상을 확인했다. 75초 관찰 구간에 한정한 결과다.

참조 구현은 [24초 간격](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/session.rs#L10-L15)으로 [Ping](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/daemon/src/controller.rs#L368-L371)을 보낸다. [별도 명령 0x12](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/bragi/src/command.rs#L13)는 이번 시험에서 전송하지 않는다. 간격만 실험값으로 채택했다. 제조사 모드 조회가 같은 효과를 내는지, 1B7C에 필요한 최소 통신 빈도는 미검증이다.

### 회귀 시험

1. **연결 전**에 하드웨어 모드에서 문자, 한영, 볼륨·미디어 키, 기존 온보드 동작을 기록한다. 강제 종료 시에도 접근 가능한 제어 해제 경로를 먼저 준비한다.
2. **제어 중**에 텍스트 입력, G키 기본·터미널 전환, 일반 G6의 Crown 실행과 터미널 G6 무동작, 세로 스크롤 양방향과 중앙 클릭을 시험한다. 키를 누른 채 연결을 끊고 재연결해 유령 입력이나 자동 재실행이 없는지 확인한다. 재접속 후 처음 받은 눌림 상태는 기준으로 잡고 해제 후 새로 눌러야 실행한다.
3. **절전·재연결** 시 명령 핸들과 입력 핸들을 함께 폐기해 이전 이벤트가 남지 않게 한다. 새 세션에서 최신 상태 한 프레임만 재전송한다. 24초를 여러 번 초과하는 정적 화면에서 조명 유지와 USB 쓰기 횟수를 확인한다.
4. **정상 종료** 시 [상류 복구 순서](https://github.com/Garulf/corsair-keyboard/blob/fcc89b73f249077b7d7a42931e8a85c29e879844/crates/k100/src/session.rs#L111-L135)를 참조해 임시 키맵의 일반 입력 복귀, 핸들 해제, 하드웨어 모드 복귀를 각각 시도하고 결과를 확인한다. 이는 이전 소프트웨어의 모든 매핑을 복원하는 기능과 구분한다. 저장 프로필·펌웨어에는 쓰지 않는다.
5. **비정상 종료** 시 소멸자 실행을 보장할 수 없다. 동일 장치에 대한 명시적 제어 해제 동작을 제공하고 장치 응답이 없으면 USB 재연결 후 하드웨어 모드부터 확인한다. 자동 공장 초기화는 금지한다.
6. **로컬 시험 기록**에는 PID, 펌웨어, 물리 배열 값, Windows 빌드, 시험별 성공·실패·미검증, 실패 복구 결과와 시간만 남긴다. 공개 저장소에는 일반 모델·인터페이스 정보와 익명화한 시험 판정만 올린다. 장치 경로, 일련번호, 컨테이너 ID, 원시 입력, 창 제목 및 진단 원본은 제외한다. 모델별 검증이 끝날 때까지 호환성 표의 상류 표시를 Glance의 성공으로 집계하지 않는다.
