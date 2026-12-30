# Glance · Logi Bolt 수신기의 MX Master 3S 등록 정보 확인

Windows 11 x64용 서명되지 않은 시험 빌드다. `50d56c8`에서 Logitech `046D:C548`을 관측했고 사용자가 USB 수신기 사용을 확인했다. 지금은 **수신기에 등록된 마우스 후보**를 찾는 단계다. 등록 기록은 전원이 꺼진 기기나 이전 연결에도 남을 수 있다. `16db145` 실기에서는 Windows가 수신기 컬렉션 8개를 반환했다. 두 제조사 경로는 FF00:0001 입출력 각 7바이트와 FF00:0002 각 20바이트로 일치했다. `Ready` 뒤 제어 앱 검사에서 멈춰 HID 쓰기 시도는 0건이었고 두 번째 확인창은 뜨지 않았다. 어떤 앱이 감지됐는지와 등록 정보 응답은 이 기록으로 알 수 없다.

## 9d3574d 실기 결과

제어 앱 검사에서 `logioptionsplus_agent.exe`와 `logioptionsplus_appbroker.exe` 이름이 감지됐다. 이후 재검사를 통과했고, 6회 조회로 2번 칸의 마우스 B034 한 건과 08 응답 다섯 건을 확인했다. 종료 코드 0이다. 트레이에는 G HUB가 보였고 Options+는 보이지 않았다는 관측이 있었다. 트레이 표시만으로 점유 앱이나 프로세스 종료 원인을 판단하지 않는다.

아래는 `bolt-test` 전용 절차다. 다음 단계는 [MX 연결과 배터리·버튼 조회](P4-MX-LIVE.md)다.

## 한 번 실행하기

1. iCUE와 Logi Options+를 정상 종료한다. 이미 꺼져 있으면 그대로 둔다. 수신기를 뽑거나 마우스 채널과 페어링을 바꾸지 않는다.
2. 보관한 **Glance-Test.cmd**를 더블클릭한다. 공용 실행기는 먼저 K100 사전 검사를 한다. `bolt-test`와 **Logi Bolt 1/2 · 수신기 확인** 창이 뜨면 대상을 확인하고 **예**를 누른다. Windows에 보이는 수신기 정보를 확인하는 단계라 HID 보고서 송신은 0건이다.
3. **등록 정보 조회 전 중단** 창이 나오면 표시된 앱을 트레이나 앱 메뉴에서 정상 종료하고 **다시 시도**를 누른다. 실행 중인 앱만 다시 검사한다. 이미 종료했거나 종료 메뉴가 없으면 **취소**를 누르고 결과를 확인한다. 프로세스나 서비스를 강제 종료하지 않는다.
4. 수신기 한 대의 두 통신 경로가 예상과 일치하고 알려진 제어 앱이 감지되지 않으면 **Logi Bolt 2/2 · 등록 정보 조회** 창이 뜬다. **예**를 누르면 수신기에만 최대 6회 조회 요청을 보낸다. **아니요** 또는 창 열기 실패 시 전송하지 않는다. 페어링, 버튼, 휠, 음량, 키보드 조명과 프로필은 변경하지 않는다. 키보드 복구 파일은 실행할 필요가 없다.
5. 2/2 창이 안 뜨거나 중간에 멈춰도 다시 실행하지 않고 `P4 Bolt`부터 `ExitCode`까지 확인한다. 장치 주소와 스크린샷, 별도의 배터리 확인은 필요 없다. 로그는 자동 전송하지 않는다.

### PowerShell로 개별 실행할 때

이 빌드의 압축을 푼 폴더에서 아래 둘 중 필요한 한 줄만 실행한다. 공용 실행기의 K100 사전 검사와 독립적이다.

Windows 메타데이터만 조회한다.

~~~powershell
.\glance.exe bolt-enumerate; "ExitCode=$LASTEXITCODE"
~~~

수신기 검사와 선택적 등록 정보 조회를 진행한다. `--confirm-1b7c`는 공용 실행기 호환용이다. 실제 등록 정보 조회는 별도 창에서 동의해야 한다.

~~~powershell
.\glance.exe bolt-test --confirm-1b7c; "ExitCode=$LASTEXITCODE"
~~~

## 결과 읽기

| 표시 | 의미 |
|---|---|
| `Ready` | 동일 수신기의 일반 마우스 입력과 두 제조사 컬렉션의 용도·길이가 맞는다. `bolt-enumerate`는 여기서 코드 0으로 끝난다. |
| `Bolt controller match` 또는 `Bolt controller check` | 마우스 제어 앱 목록과 실행 파일명이 일치한 경우만 고정된 이름으로 표시한다. 실제로 수신기를 사용 중인지는 확인하지 않는다. `incomplete scan`은 프로세스 검사가 불완전해 조회를 중단했다는 뜻이다. |
| `Glance HID write attempts` | 이 프로세스가 실제로 시도한 HID 송신 수다. GET도 송신에 포함된다. 0이면 장치에 요청을 보내지 않았다. |
| `Bolt slot requests` | 조회를 시작한 등록 칸 수다. 송신 전 차단되면 실제 송신 수보다 클 수 있다. `02`, `03`, `08`은 각 응답 코드의 횟수다. |
| `Mouse slot`과 `WPID` | MX 후보의 등록 위치와 무선 제품 번호다. 다른 기기 정보, 경로, 일련번호, 원시 응답은 표시하지 않는다. |
| `MX pairing=Candidate` | 6칸 조회 후 마우스 B034가 하나이고 B043과 미해결 주소·값 오류가 없다. `bolt-test`에서만 코드 0이다. 실시간 연결과 버튼 지원은 별도로 확인해야 한다. |
| 코드 3 | 후보가 없거나 여러 개, 미확인 제품 번호, 해석 보류, 예상과 다른 응답 또는 메타데이터 불일치다. 설정을 바꾸지 말고 출력을 확인한다. |
| 코드 1 또는 2 | 1은 취소·제어 앱 충돌·장치 변경·독점 열기 실패·통신 오류 등이다. 2는 명령 형식 오류다. `Controller(Conflict)`가 나와도 서비스를 강제 종료하지 않는다. |

## 조회 범위와 근거

- [Solaar의 수신기 목록](https://github.com/pwr-Solaar/Solaar/blob/e7304c4c451cc9bb4f206a914844525e67856a28/docs/devices.md#L73)에 따라 C548의 1~6번 등록 칸만 확인한다. [Windows의 두 HID 컬렉션 관측](https://github.com/abd3lraouf-studios/logitech-layout-auto-switcher/blob/d849195bef09c7e1b44d20459571809a2bf51aae/docs/PROTOCOL.md#L24-L37)은 다른 Bolt 기기에서 나온 값이다. Glance는 FF00:0001 입출력 각 7바이트, FF00:0002 각 20바이트를 요구한다. 보고서 ID를 포함한다.
- [등록 정보 형식](https://github.com/pwr-Solaar/Solaar/blob/e7304c4c451cc9bb4f206a914844525e67856a28/lib/logitech_receiver/receiver.py#L502-L511)과 [레지스터 번호](https://github.com/pwr-Solaar/Solaar/blob/e7304c4c451cc9bb4f206a914844525e67856a28/lib/logitech_receiver/hidpp10_constants.py#L185-L212)에 따라 `10 FF 83 B5 5n 00 00`만 순서대로 한 번씩 보낸다. 수신기 주소는 FF다. 장치별 명령, 페어링 모드 진입이나 설정 쓰기는 없다. [MX Master 3S의 외부 관측](https://github.com/pwr-Solaar/Solaar/issues/2556)에서 B034와 종류 02·42가 확인됐다. 종류의 하위 4비트를 사용한다. B043은 검토 대상으로만 남긴다.
- [오류 코드](https://github.com/pwr-Solaar/Solaar/blob/e7304c4c451cc9bb4f206a914844525e67856a28/lib/logitech_receiver/hidpp10_constants.py#L129-L141) 중 08은 UnknownDevice로 집계한다. 빈 칸을 [OpenLogi 모의 시험](https://github.com/AprilNEA/OpenLogi/blob/6e55f3773c7e629d7a81d270532466c16395574d/crates/openlogi-device/src/inventory/tests/bolt.rs#L183-L192)은 08로, [rigstats 모의 시험](https://github.com/dvalfrid/rigstats/blob/0cc3106d5a1cd444bad81a3bc97079f1e0797a4f/sensor-sidecar.Tests/LogitechReceiverTests.cs#L65-L72)은 02로 표현한다. 02·03은 판정 보류다. 어느 코드도 실기에서 빈 칸으로 확정하지 않았다. 다른 오류와 예상 밖 응답에는 후속 조회를 중단한다.
- 동의 후 다시 열거하고 독점 핸들을 연 상태에서도 수신기와 경로를 재확인한다. 매 요청 전 제어 앱과 대기열을 확인한다. 동시에 한 건만 보내고 응답 두 경로를 함께 기다린다. 요청당 550ms, 통신 작업 전체 4초로 제한한다. [취소 후에도 완료 전까지](https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-cancelioex) 작업 스레드가 버퍼와 핸들을 유지한다. HID 요청을 자동 재시도하지 않는다. 앱 재검사 창은 2/2 창 전에만 표시한다. 동의 후에는 매 조회 전 검사에서 제어 앱이 다시 나타나면 즉시 중단한다.
- Solaar(GPL-2.0), logitech-layout-auto-switcher(MIT), OpenLogi(Apache-2.0), rigstats(MIT)의 프로토콜 관측과 시험 방식을 참고했다. Rust로 독립 구현했으며 외부 코드나 런타임 의존성을 추가하지 않았다.

후속 시험은 등록 결과를 검토한 뒤 실제 연결과 모델, 배터리 및 버튼별 기능을 읽는 단계다. 버튼 재지정과 복구 시험은 별도 단계에서 진행한다.
