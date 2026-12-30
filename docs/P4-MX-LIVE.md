# Glance · MX Master 3S 연결, 잔량과 버튼 정보 조회

Windows 11 x64용 서명되지 않은 시험 빌드다. **설정 변경 없이 현재 연결과 배터리, 세 버튼의 지원 정보와 현재 설정을 읽는다.** macOS 모의 시험과 Windows 교차 빌드는 실기 측정과 구분한다.

## 한 번 실행하기

1. 수신기, 마우스 채널과 충전 케이블은 그대로 둔다. iCUE와 Logi Options+를 정상 종료한다. 이미 꺼져 있으면 다시 켤 필요 없다. G HUB는 이번 시험을 위해 종료할 필요가 없다.
2. 기존 **Glance-Test.cmd**를 더블클릭한다. 공용 실행기의 K100 사전 검사를 통과하면 `mx-live-test`의 **1/2 · 수신기 확인**에서 예를 누른다. 이 단계의 HID 송신은 0건이다.
3. **등록 정보 조회 전 중단** 창이 뜨면 해당 앱을 정상 종료한 뒤 **다시 시도**를 누른다. 이미 종료했거나 종료할 메뉴가 없으면 **취소**를 누르고 출력만 확인한다. 프로세스와 서비스를 강제로 종료하지 않는다.
4. **2/2 · MX 연결과 배터리·버튼 조회**가 나오면 마우스를 살짝 움직여 깨우고 예를 누른다. 다른 버튼이나 휠은 조작하지 않고 결과를 기다린다. 수신기 등록 조회 최대 6회, 조건을 만족하면 마우스 연결 확인과 정보 조회 최대 22회다. 통신 작업은 10초로 제한한다.
5. `P4 MX live`부터 `ExitCode`까지 확인한다. 잔량 비교, 키보드 복구, 재페어링은 필요 없다. 원시 응답, 일련번호, 장치 경로와 일반 입력은 출력하지 않는다. 기기 설정과 음량, 키보드 조명은 변경하지 않는다.

실행기를 거치지 않고 이 빌드 폴더에서 직접 실행할 때는 아래 한 줄을 사용한다. 기존 실행기 호환용 인자는 마우스 조회에 대한 동의를 대신하지 않는다.

~~~powershell
.\glance.exe mx-live-test --confirm-1b7c; "ExitCode=$LASTEXITCODE"
~~~

## 실기에서 확인한 범위

`9d3574d`의 [수신기 시험](https://github.com/beomeodev/glance/blob/master/docs/P4-BOLT.md)에서 C548 1대의 6칸 중 2번에 마우스 B034가 하나 있었고, 다른 5건은 08(UnknownDevice)이었다. 최초 제어 앱 검사에서 Options+의 agent와 appbroker 이름이 감지됐고 재검사를 통과한 뒤 수신기 GET 6건을 마쳤다. 트레이에서 G HUB가 보였다는 관측만으로 어떤 앱이 수신기를 점유했는지는 알 수 없다.

이번에는 매번 등록 정보를 다시 읽는다. B034 마우스 한 대와 08 응답 다섯 건이라는 조건을 충족할 때만 해당 칸에 연결을 확인한다. 등록 칸과 기능 인덱스는 고정하지 않는다. `8c22084` 실기에서 수신기 6회와 마우스 17회를 합쳐 23회 조회를 시도했고 종료 코드 0을 확인했다. 마우스는 HID++ 4.5, 1004 인덱스 8 버전 3, 1B04 인덱스 9 버전 5로 응답했다. 잔량은 100%, 상태 0, 외부 전원 0이었다. 충전 중의 응답은 아직 확인하지 않았다.

8개 컨트롤 중 뒤로(0053), 앞으로(0056), 엄지 받침(00C3)의 기능 플래그는 모두 0531이었다. 현재 보고 설정은 각각 0101, 0101, 0111이었고 대상 번호는 자기 자신이었다. 다음 [버튼 신호 시험](P4-MX-BUTTONS.md)은 이 설정을 변경하지 않는다.

## 결과 읽기

| 출력 | 의미 |
|---|---|
| `Bolt controller match` | 검사 시점에 제어 앱 목록과 일치한 실행 파일명이다. `Clear before consent`는 조회 동의 직전에 다시 확인해 통과했다는 뜻이다. |
| `Glance HID write attempts` | 수신기 GET, 마우스 ping과 읽기 요청을 모두 센다. 오류로 중단되면 실제 쓰기 시도 수가 조회를 시작한 건수보다 적을 수 있다. |
| `MX pairing=Candidate` | 수신기의 등록 기록이다. 마우스가 현재 응답 중인지는 `Ping OK`로 확인한다. |
| `Feature` | 해당 기능의 이번 인덱스와 버전이다. 인덱스 0은 기능을 찾지 못한 경우다. 1004가 없다고 명시적으로 응답했을 때만 1000을 조회한다. |
| `Battery` | `percent`는 지원이 확인된 유효한 백분율이다. 미상은 Unknown으로 표시한다. 단계값으로 잔량을 추정하지 않는다. `status`와 `externalPower`는 숫자 관측값, `hint`는 해당 기능의 코드 해석이다. 케이블 탈착과 완충 검증 전에는 충전 표시를 켜지 않는다. |
| `Controls count` | 1B04에서 보고한 항목 수다. 12개를 넘으면 중단한다. |
| `CID` | 0053 뒤, 0056 앞, 00C3 엄지 받침 후보만 출력한다. `divertable`은 일시적으로 버튼 입력을 별도로 받을 수 있다는 기능 비트다. `reporting`은 현재 보고 설정, `mapped`는 현재 대상 번호다. 다른 프로그램의 설정을 덮어쓰지 않는다. |
| 코드 0 | 연결 응답, 배터리 백분율과 세 버튼의 현재 설정을 모두 읽었다. 충전 상태의 정확성, 재지정 가능 여부와 실제 버튼 동작은 별도 검증한다. |
| 코드 3 | 등록 조건 불충족, 기능 미확인, 응답 형식이나 순서 불일치, 기기 오류 등으로 결과 확인이 필요하다. |
| 코드 1 또는 2 | 1은 취소·제어 앱 감지·통신 오류·시간 초과 등의 중단이다. 2는 명령 형식 오류다. |

## 통신 근거와 한계

- [Logitech HID++ 규격](https://github.com/Logitech/cpg-docs/blob/1a5ee1c423a603de58eee5e40812ba4aa3a9a924/hidpp20/README.rst#L24-L95)과 [IRoot](https://github.com/Logitech/cpg-docs/blob/dd34ed1ca5531260d4b3d5aab9feb6f5567dc437/hidpp20/features/0x0000-IRoot.rst#L32-L122)에 따라 ping의 반향 값과 주 버전 2·4를 확인하고 기능을 찾는다. 숨김·폐기 기능, 비정상 인덱스와 인덱스 중복은 거부한다.
- [C548과 B034의 외부 관측](https://github.com/pwr-Solaar/Solaar/issues/2556)에 맞춰 7바이트 ping 뒤 20바이트로 기능 정보를 요청한다. [Solaar 응답 대조](https://github.com/pwr-Solaar/Solaar/blob/e7304c4c451cc9bb4f206a914844525e67856a28/lib/logitech_receiver/base.py#L729-L762)와 [소프트웨어 ID 설명](https://github.com/pwr-Solaar/Solaar/blob/e7304c4c451cc9bb4f206a914844525e67856a28/lib/logitech_receiver/base.py#L897-L910)을 참고했다. 두 HID 경로를 독점으로 연 뒤 한 번에 한 건만 요청한다. 매번 제어 앱을 검사하고 주소·인덱스·명령·소프트웨어 ID를 대조한다. 응답이 섞이거나 시간이 초과되면 재시도하지 않는다.
- Linux v6.18의 [1004](https://github.com/torvalds/linux/blob/v6.18/drivers/hid/hid-logitech-hidpp.c#L1548-L1683)와 [1000](https://github.com/torvalds/linux/blob/v6.18/drivers/hid/hid-logitech-hidpp.c#L1168-L1295) 해석을 참고했다. 1004는 백분율 지원 비트가 필요하다. 1000은 지원 비트와 단계 수를 확인하고 방전 중에만 백분율을 사용한다. 완충 표시만 보고 100%로 바꾸지 않는다.
- [quietmouse의 버튼 기능](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/crates/hidpp/src/features/reprog.rs#L89-L113)과 [Solaar의 현재 설정 읽기](https://github.com/pwr-Solaar/Solaar/blob/e7304c4c451cc9bb4f206a914844525e67856a28/lib/logitech_receiver/hidpp20.py#L529-L548)를 참고했다. 1B04의 함수 0·1·2만 사용한다. 설정 쓰기, 입력 가로채기와 키 입력 전송은 없다.
- Linux HID++ 드라이버(GPL-2.0), Solaar(GPL-2.0), quietmouse(GPL-3.0-or-later)는 동작과 관측값을 대조한 참고 자료다. Rust로 독립 구현했으며 외부 소스나 실행 의존성을 추가하지 않았다.
