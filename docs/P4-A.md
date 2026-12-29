# Glance · MX Master 3S Bluetooth 연결 정보 확인

> 이 문서는 Bluetooth 직결 시험 기록이다. `50d56c8`에서 직결 후보는 없었고 Logitech 수신기 C548이 관측됐다. 사용자가 수신기 연결을 확인해 현재 시험은 [Logi Bolt](P4-BOLT.md)로 전환했다.

Windows 11 x64에서 **장치 정보와 Windows가 보관한 잔량을 한 번만 확인**한다. 마우스에 HID++ 요청을 보내지 않는다. 포인터, 버튼, 가로 휠, 볼륨, 키보드 조명과 프로필을 변경하지 않는다. 서명되지 않은 개발용 빌드로, macOS 모의 시험과 Windows 교차 빌드를 마쳤다. 새 탐색 방식은 실제 Windows에서 확인해야 한다.

첫 시험 `b26e4e5`는 `NotFound`로 끝났다. 출력의 `046D:B034`는 검색 기준이었다. 실제 장치 번호와 잔량은 확인되지 않았다. 이번에는 Bluetooth 장치 목록과 HID 인터페이스 속성을 따로 읽고 같은 장치인지 비교한다.

## 실행

1. MX Master 3S를 평소대로 Bluetooth로 연결한다. **Logi Options+는 그대로 둔다.** 공용 실행기는 K100 사전 검사를 먼저 하므로 K100을 연결하고 iCUE를 정상 종료한다.
2. 보관한 **Glance-Test.cmd**를 더블클릭한다. `mx-test`와 **MX Master 3S 읽기 전용 확인** 창이 나오면 **예**를 누른다. 시험 중 별도의 버튼 조작은 없다. 같이 열리는 키보드 복구 파일은 실행할 필요가 없다.
3. 결과에서 `P4 A`부터 `ExitCode`까지 전달한다. Logi Options+를 켜거나 잔량을 따로 확인할 필요는 없다. 장치 주소와 스크린샷도 필요 없다.

이미 이 빌드의 ZIP을 푼 폴더에 있다면 일반 PowerShell에서 아래 한 줄로 마우스만 조회할 수 있다. 이 경로는 K100과 iCUE 상태에 의존하지 않는다.

~~~powershell
.\glance.exe mx-enumerate; "ExitCode=$LASTEXITCODE"
~~~

## 읽는 방법

- `Glance HID write attempts=0`이 예상값이다. **장치 제어와 버튼 시험은 하지 않는다.** 공용 실행기가 붙이는 `--confirm-1b7c`는 기존 CMD와의 호환용 인자이며, 마우스 제어를 허용하지 않는다.
- `Scan`은 HID 인터페이스 수와 Logitech·BLE·FF43 및 기존 B034 형식에 해당하는 수를 요약한다. 항목은 서로 겹칠 수 있고 실제 마우스 대수와 다르다. `BLE groups`는 확인된 BLE 장치 그룹 수, `MX-names`는 알려진 제품명과 일치한 그룹 수다. `metadata`는 메타데이터 읽기 시도 횟수다.
- `Review only`는 BLE 근거가 있는 다른 Logitech 제품 번호와 사용 페이지·ID, 길이다. `No BLE link`는 해당 제품 번호를 BLE 노드와 연결할 근거가 부족한 경우다. 다른 제품 번호로 장치 제어를 시도하지 않는다.
- `target=046D:B034`는 찾는 제품 후보의 번호다. `Candidate`와 종료 코드 **0**은 Bluetooth LE 근거가 있는 장치 한 대에서 `FF43:0202` 컬렉션 한 개와 입출력 최대 길이 각 20바이트를 읽은 경우다. 길이는 보고서 ID 칸을 포함한다. 제품명, 현재 연결 상태, 실제 통신과 버튼 지원을 보장하지 않는다.
- `name-match=true`는 같은 기기의 Windows 제품명 중 알려진 이름과 일치한 값이 있다는 뜻이다. `false`는 일치 근거를 찾지 못한 경우다. 원문, 주소, 장치 경로, 컨테이너 ID와 원시 입력은 출력하지 않는다.
- `Windows battery cache`는 Windows가 저장한 값이라 늦게 갱신되거나 연결이 끊긴 뒤에도 남아 있을 수 있다. `Unknown`은 값이 없거나 판정할 수 없는 경우다. 0%와 구별한다. 충전 여부는 항상 미확인으로 둔다.
- 종료 코드 **3**이면 미발견(NotFound), BLE 이름만 확인(BleOnly), 다른 제품 번호 검토(ReviewPid), 일부 정보 누락·불일치 또는 목록 오류(Incomplete), 여러 장치(Ambiguous), 제조사 컬렉션 누락·중복(MissingHidpp·DuplicateHidpp), 예상 길이 불일치(UnexpectedLengths) 중 하나다. **1**은 취소나 Windows 조회 오류, **2**는 명령 형식 오류다. 결과가 다르면 장치를 재등록하거나 설정을 바꾸지 말고 출력만 확인한다.

## 다음 확인

실기 결과에 따라 기능 목록, 버튼별 현재 설정과 잔량을 읽는 시험을 준비한다. 버튼 변경은 지원 여부·기존 제어 앱과의 경합·원상복구 방법을 확인한 뒤 별도 동의하에 진행한다. [호환성 검토와 시험표](https://github.com/beomeodev/glance/blob/master/docs/MX-REVIEW.md)
