# Glance · Windows Terminal 탭 왕복 시험

> 이 시험은 원격 복사 대상 식별용으로 보류했다. 일반 G2 실행에는 필요하지 않다. 최신 공용 실행기는 [현재 시험](WINDOWS-TEST.md)을 확인한다. 아래는 [9effb60 빌드](https://github.com/beomeodev/glance/releases/tag/win-test-9effb60)의 기록이다.

Windows 11 x64용 서명되지 않은 진단 빌드다. **같은 창 위쪽의 두 로컬 탭**을 차례로 선택하면서 활성 탭이 바뀌는지 확인한다. 탭 이름을 바꾸거나 새 창을 열지 않는다. 마우스로만 진행한다. 키보드 모드와 조명, 마우스 설정을 바꾸지 않는다. SSH 접속, 명령 실행, 키 전송, 복사, 창 제목·탭 이름·터미널 본문·클립보드 읽기가 없다.

## bd7c99e 실기 결과

사용자는 **같은 창의 서로 다른 탭**으로 진행했다. [Windows 결과](../tests/fixtures/pane-bd7c99e.txt)에 따르면 재시도 없이 3건을 확인했고 UIA 오류와 HID 송신은 0건이었다. 세 표본의 포커스 요소가 모두 같은 그룹이고 [종류가 50033(Pane)](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-controltype-ids)이었다. A → B → A를 구분하지 못해 `CHECK`와 종료 코드 3으로 끝났다. 이 결과는 같은 창에서 탭을 바꾸는 시험에 포커스 요소의 동일성만으로는 부족함을 보여 준다. 창 두 개를 따로 띄워 재시험할 필요는 없다.

## b1c27ea 실기 결과

[Windows 결과](../tests/fixtures/pane-b1c27ea.txt)에서 3회 모두 입력 포커스는 같은 Pane이었다. 전경 확인 재시도, 포커스 조회 오류와 HID 송신은 없었다. 창의 접근성 하위 요소에서 `TabItem`을 검색한 결과가 매번 비어 `NoTabs`와 종료 코드 3을 기록했다. 이 버전은 여기서 조기에 반환해 컨테이너의 선택 여부를 확인하지 못했다. `count=[0, 0, 0]`은 유효한 측정값이 없을 때의 출력이다. 실제 열린 탭 개수는 알 수 없다.

## 한 번에 확인하는 순서

1. Windows Terminal 일반판 **한 창**에 작업 없는 로컬 탭 두 개를 준비한다. 왼쪽을 A, 다른 하나를 B로 정한다. 이름을 바꿀 필요 없다. 평소 WSL을 쓴다면 접속 전의 WSL 탭을 사용해도 좋다. 분할 화면과 원격 세션은 사용하지 않는다.
2. 해당 빌드의 압축을 푼 폴더에서 아래 PowerShell 명령을 실행한다. `pane-test` 출력에 `tab discovery A-B-A in one window`가 보이고 확인창에 내부 UI 구조와 탭 선택 상태 조회 안내가 있으면 동의한다. 오른쪽 아래에 안내창이 뜬다.
3. **A의 본문 클릭 → 안내창의 ‘현재 탭 확인’**. 단계 번호가 바뀌면 **B의 본문 클릭 → ‘현재 탭 확인’**. 마지막으로 **처음 A의 본문 클릭 → ‘현재 탭 확인’**. 각 탭을 선택한 뒤 입력 영역의 빈 곳을 한 번 클릭한다. 드래그하거나 키를 누르지 않는다. ‘확인 중’에는 탭을 바꾸지 않는다.
4. 세 번 끝나면 안내창이 닫힌다. 실행기 창에서 `Terminal focus`부터 `ExitCode`까지 보내면 된다. `View`와 `Container` 줄도 포함한다. 화면 사진, 주소나 탭 이름은 필요 없다.

최대 90초다. ‘취소’ 또는 ×로 중단할 수 있다. 다른 창을 고르면 같은 단계에서 다시 시도한다. 이 시험 자체에는 키보드 복구 명령이 필요 없다.

직접 압축을 푼 경우에만 해당 빌드 폴더의 PowerShell에서 한 줄로 실행한다. 인자는 공용 실행기와의 호환용이다.

~~~powershell
.\glance.exe pane-test --confirm-1b7c; "ExitCode=$LASTEXITCODE"
~~~

## 탭 선택 판정

안내창의 확인 버튼을 누를 때만 전경의 Windows Terminal 일반판 패키지, 창과 입력 포커스를 확인한다. 탭 컨테이너가 보고하는 단일 선택 항목과 [TabItem](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-supporttabitemcontroltype) 목록의 [선택 여부](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomationselectionitempattern-get_currentisselected)를 각각 확인한다. 목록이 비어도 컨테이너의 응답을 별도로 기록한다. 이름·값·실제 식별자는 출력하지 않는다. 첫 목록은 항목이 서로 달라야 하고 이후 목록은 개수와 순서가 모두 일치해야 한다. 시험은 최대 32개 항목만 대조한다.

[Windows Terminal의 내부 창과 포커스 처리](https://github.com/microsoft/terminal/blob/main/src/cascadia/WindowsTerminal/IslandWindow.cpp#L501-L508)를 고려해, 최상위 창에서 항목을 찾지 못하면 같은 프로세스의 자식 창을 최대 8개까지 확인한다. 그래도 비어 있으면 그 창 안의 [UI Automation 원시 트리](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-treeoverview)에서 요소 종류를 확인한다. 깊이 20, 총 128개 요소로 제한하고 보조 탐색 시작 후 2.5초가 지나면 다음 요소에서 중단한다. 텍스트·편집·문서 요소 내부는 이 순회에서 제외한다. 프로세스 불일치, 경로 충돌이나 탐색 한도 초과 시 성공 처리하지 않는다.

| 출력 | 의미 |
| --- | --- |
| `Terminal focus` | 포커스된 접근성 요소를 대조한 결과다. 기존처럼 세 번 모두 같은 그룹이어도 된다. |
| `Tabs` | 각 표본의 탭 개수, 선택된 탭의 목록상 위치(1부터), 선택된 탭의 비교 그룹, 첫 목록과의 일치 여부다. 그룹은 시험 안에서 처음 본 순으로 붙인다. 위치와 그룹 번호가 다를 수 있다. |
| `Selection` | `Item`은 개별 항목, `Container`는 컨테이너와 사용 가능한 일부 항목, `Both`는 두 경로 모두에서 선택 상태를 확인했다는 뜻이다. `NoTabs`는 탭 항목을 발견하지 못한 경우다. `SelectionConflict`는 결과가 불일치했다는 뜻이다. |
| `View 1`~`3` | `Root`는 최상위 창, `Focus`는 입력 포커스를 가진 자식 창, `Child`는 다른 자식 창, `Raw`는 원시 트리다. `children`은 검사 대상 자식 창 수, `raw`는 순회한 요소 수다. `panes`와 `lists`는 순회 중 확인한 영역과 목록/목록 항목 수다. `tabs`는 탭 컨테이너/탭 항목 수, `selection`은 컨테이너가 알려 준 선택 그룹 또는 실패 사유다. 생략한 경로의 수치는 0이다. |
| `Container A-B-A` | 같은 경로의 컨테이너에서 선택 항목이 1 → 2 → 1로 관측되면 `OBSERVED`다. 목록을 확인하지 못했으면 이 경우에도 전체 판정은 `CHECK`다. 일반 목록이나 포커스만으로 탭을 추정하지 않는다. |
| `tab A-B-A` | 세 번 모두 동일한 조회 방식으로 선택 항목 하나를 확인하고, 처음과 마지막에 같은 탭, 중간에 다른 탭을 관측했는지 표시한다. |

예를 들어 탭이 3개이고 오른쪽 → 가운데 → 오른쪽을 고르면 `selected=[3, 2, 3] groups=[1, 2, 1]`이 기대된다. 이때 첫 목록이 유지되고 포커스 조회 오류가 없으며 완료되면 `tab A-B-A=MATCH`와 코드 0이다. `Glance HID write attempts=0`이어야 한다.

- 모호하거나 누락된 정보, 순서 변경, 중단 및 미완료는 `CHECK`와 코드 3이다. 0번 그룹은 관측하지 못한 표본이다. `retries`는 터미널이 확인되지 않거나 다른 창을 고른 횟수다. 측정 도중 포커스 변경, 한 번의 조회가 4초에 도달하는 경우, 세션 변경과 절전은 중단 사유다. 동의 거절·초기화 실패는 코드 1, 인자 오류는 코드 2다.
- 통과해도 특정 탭의 영구 식별, 분할 창과 브로드캐스트 상태, WSL 프로세스·SSH 연결·원격 TTY의 일치는 증명되지 않는다. 이 결과로 [셸 복사](SHELL.md)를 허용하지 않는다.
