# Glance · Windows 바탕화면 전환과 창 복귀

**이번 시험은 마우스 엄지 버튼을 누르지 않는다.** Glance가 작업 표시줄의 ‘바탕 화면 보기’ 버튼을 실행해 안내창이 내려갔다 돌아오는지 확인한다. 실제로 열린 창들이 잠시 내려갈 수 있다. 키보드 조명, 마우스 버튼 설정과 음량을 바꾸지 않는다. 키 입력을 합성하지 않는다. Windows 11 x64용 서명되지 않은 시험 빌드다.

## 9ecb824 단독 시험 결과

[9ecb824](https://github.com/beomeodev/glance/releases/tag/win-test-9ecb824)에서 작업 표시줄 버튼 호출은 두 번 모두 0을 반환했다. 안내창이 최소화되고 바탕화면이 전경에 나타났으며 **사용자가 열려 있던 창들이 자동으로 돌아왔다고 확인했다.** 중단 신호와 종료 시 Win 키 눌림은 감지되지 않았고 HID 송신은 0회였다.

당시에는 안내창이 0.25초 연속 전경에 있어야 복귀로 인정했다. 이 조건이 관찰되지 않아 `guideReturned=false`, `CHECK`, 종료 코드 3이 남았다. 이 기록으로 당시 안내창 자체가 어느 위치에 있었는지는 알 수 없다. 이후 빌드는 안내창의 최소화 해제와 전경 복귀를 따로 기록한다. 이 단독 시험은 반복하지 않는다. 이후 [엄지 받침 통합 시험](P6-PILOT.md#ab670a0-엄지-받침-통합-시험-완료)에서 두 번의 클릭으로 전환과 복귀를 확인했다.

## 단독 시험 절차 기록

1. 작업을 저장하고 화면 공유를 멈춘다. 기존 실행기의 K100 사전 검사를 위해 iCUE를 정상 종료한다. 마우스 전원과 Bolt 수신기는 그대로 둔다.
2. 당시 **Glance-Test.cmd**의 지정 명령은 `desktop-test`였다. 실행기는 복구 폴더를 자동으로 연다. 이 시험에는 복구 파일이 필요 없다.
3. 바탕화면 전환과 복원에 동의하면 **예**를 클릭하고 키보드와 마우스에서 손을 뗀다. 기본 선택은 아니요다. 약 1초 뒤부터 버튼을 찾는다. 바탕화면이 보이고 잠시 후 창들이 돌아오는지 본다. 마우스를 움직이거나 키를 누르면 복귀 요청이 취소될 수 있다. 중단하려면 Esc를 길게 누른다.
4. 원래 창이 보이지 않으면 시험 종료 후 작업 표시줄에서 직접 연다. 일반 타이핑을 확인하고 **`P6 desktop`부터 `ExitCode`까지**와 실제 화면 변화, 입력 상태를 전달한다. 실패해도 반복하지 않는다.

실행기는 먼저 K100 메타데이터를 확인한다. 사전 검사와 본 시험 모두 `Glance HID write attempts=0`이어야 한다. 이번 결과는 콘솔에만 표시한다. 이전 빌드의 `Glance-Pilot.txt`는 갱신하지 않는다. ZIP을 직접 푼 경우 해당 폴더의 PowerShell에서 다음 명령을 쓸 수 있다.

```powershell
.\glance.exe desktop-test --confirm-1b7c
```

## 결과 읽기

- `Taskbar ShowDesktop` 줄의 `show`와 `restore`는 각 버튼 실행 결과다. `none`은 해당 단계를 시작하지 않았다는 뜻이다. 두 값이 모두 `0x00000000`이고 아래 화면 변화가 확인돼야 `MATCH`가 가능하다.
- `NoButton`은 해당 버튼을 찾지 못했다는 뜻이다. `MultipleButtons`, `Disabled`, `Offscreen`, `ToggleOnly`, `NoInvoke`도 해당 단계에서 버튼을 실행하지 않고 중단한 경우다. 설정을 변경하거나 다른 방법으로 다시 시도하지 않는다.
- `guideMinimized=true`는 안내창 최소화가 관찰됐다는 뜻이다. `desktopObserved=true`는 안내창이 최소화된 채 같은 탐색기의 바탕화면이 0.9초간 전경으로 확인됐다는 뜻이다. 첫 요청이 성공하고 바탕화면이 확인되면 해당 버튼을 다시 검증한 뒤 복귀를 한 번 요청한다.
- `guideRestored=true`는 안내창의 최소화가 풀리고 [표시 상태](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-iswindowvisible)와 [DWM의 숨김 여부](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute)를 확인한 뒤 같은 앱 창이 0.25초간 전경에 유지됐다는 뜻이다. 이때 안내창 자체가 전경이면 `guideForeground=true`가 된다. 작업 표시줄, 바탕화면이나 전경 불명 상태는 인정하지 않는다. 창을 강제로 활성화하지 않는다. 개별 앱의 배치까지 판정하지 않는다.
- `interrupted=true`는 시험이 도중에 멈췄다는 뜻이다. 응답 대기는 동의 후 약 13초로 제한한다. 시간 초과나 중단 직전에 이미 요청한 전환은 뒤늦게 실행될 수 있다.
- 종료 코드 0은 위 관찰이 일치하고 종료 시 Win 키 눌림이 감지되지 않은 경우다. 1은 취소·초기화 오류·작업 시간 초과 등, 2는 명령 오류, 3은 버튼 확인 실패·관찰 불일치·시험 중단·종료 시 Win 키 눌림 감지 등이다. 이 시험은 마우스 입력과 MX 설정 복귀를 검증하지 않는다.

## 이전 실행과 변경점

[엄지 받침 시험](P6-PILOT.md#엄지-받침으로-바탕화면-전환-확인)과 [5ad3659 단독 시험](https://github.com/beomeodev/glance/releases/tag/win-test-5ad3659)에서 각각 Glance 내부와 실행 중인 탐색기에서 얻은 셸 객체에 [ToggleDesktop](https://learn.microsoft.com/en-us/windows/win32/shell/ishelldispatch4-toggledesktop)을 요청했다. 두 번 모두 1이 반환됐고 사용자가 화면 변화가 없었다고 확인했다. 단독 시험에서는 `desktopObserved=false`, `restoreHR=none`, `interrupted=false`, HID 송신 0회, 종료 코드 3을 기록했다. 반환값만으로 원인은 알 수 없다.

`desktop-test`는 기본 작업 표시줄 안에서 Windows 11에 [관찰된 버튼 클래스](https://meta.appinn.net/t/topic/84492/1)인 `SystemTray.ShowDesktopButton`을 찾는다. 탐색기 소유의 보이는 활성 버튼을 하나만 확인한 경우 [UI Automation의 Invoke](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomationinvokepattern-invoke)를 사용한다. 포인터를 옮기거나 클릭·키 입력을 합성하지 않는다. 마지막 입력 시각은 추가 입력 유무를 비교하는 데만 사용한다. 입력 내용, 창 제목, 파일명은 수집하지 않는다. 단독 시험의 자동 복귀 규칙은 통합 시험에 적용하지 않는다.
