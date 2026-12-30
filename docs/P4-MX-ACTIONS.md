# Glance · MX Master 3S 음량과 바탕화면 시험

Windows 11 x64용 서명되지 않은 시험 빌드다. **실제 Windows 전체 음량을 바꾸고 Win+D로 바탕화면을 표시한다.** 이전 시험에서 확인한 버튼 신호를 사용한다. 이번 빌드에서는 화면 하단의 Glance 음량 막대와 창 복귀 판정을 확인한다. `995486b`에서 Windows 하단 표시와 자동 판정이 확인됐다. 다음은 [길게 누르기와 해제](P4-MX-REPEAT.md)다.

`e2fb1ad` 실기에서 Windows 기본 출력 음량은 34 → 32 → 34였고, 사용자는 두 번째 Win+D 후 기존 창들이 돌아온 것을 확인했다. 이때 Windows 기본 음량 표시창은 보이지 않았다. 이전 자동 판정은 다른 창이 먼저 활성화된 순간 `stopped=Focus`로 끝나 종료 코드 3을 반환했다.

`995486b`에서 세 버튼이 1/1, 1/1, 2/2로 관측됐다. 음량은 2 → 1 → 2로 복원됐고 사용자가 하단 표시를 확인했다. Win+D 두 번, 바탕화면 감지, 최소화됐던 안내창 복귀, 종료 코드 0을 확인했다. 이때 안내창은 전경에 없었다.

## 네 번만 누르기

작업을 저장하고 미디어 재생과 화면 공유를 멈춘다. 음량이 1 이상인지 확인한다. iCUE와 Logi Options+는 정상 종료해 둔다. 이미 꺼져 있으면 그대로 둔다. 마우스를 살짝 움직여 깨운 뒤 모든 버튼과 키를 놓는다. 마우스 연결·전원 설정은 바꾸지 않는다.

1. 공용 실행기가 `mx-actions-test`를 지정한 경우 기존 **Glance-Test.cmd**를 더블클릭한다. 다른 시험이 지정됐다면 아래 PowerShell 명령을 사용한다. **Logi Bolt 1/2 · 수신기 확인**과 **2/2 · MX 음량과 바탕화면 시험**을 읽고 동의할 때만 예를 누른다.
2. **24초 안내창이 뜬 경우에만** 포인터를 창 안에 둔다. 버튼을 약 1초 간격으로 가볍게 한 번씩 눌렀다 뗀다. 다른 키와 휠, 키보드 롤러는 사용하지 않는다.

| 순서 | 버튼 | 눈으로 확인할 내용 |
|---|---|---|
| 1 | 뒤로, 손목 쪽 | 화면 하단 중앙에 Glance 음량 막대와 1~2 내려간 숫자가 보인다 |
| 2 | 앞으로, 손끝 쪽 | 막대와 숫자가 시작 음량으로 돌아온다 |
| 3 | 엄지 아래 납작한 받침 | 창이 사라지고 바탕화면이 보인다 |
| 4 | 바탕화면이 보인 뒤 1초 기다려 엄지 받침 한 번 더 | 창들이 돌아온다. 안내창은 확인 후 닫힌다 |

3. 하단 표시가 없어도 안내창에 음량이 내려간 것이 보이면 앞으로 버튼으로 한 번 복원한다. 같은 버튼을 반복해서 누르지 않는다. 다른 앱이 뜨면 조작을 멈춘다. 안내창이 활성 상태라면 Esc, 시험 중단 또는 닫기로 끝낼 수 있다.
4. **중단 후** 음량이 낮아진 채라면 직접 원래 값으로 맞춘다. 시험 시간이 지나도 바탕화면만 보이면 **Win+D를 한 번** 직접 누른다. 키보드 복구 파일은 사용하지 않는다.
5. `Down/up`부터 `ExitCode`까지와 하단 막대와 숫자가 바뀌었는지, 실제로 창이 돌아왔는지 확인한다. 중간에 멈췄다면 표시된 중단 이유도 확인한다. 자동 전송은 없다.

제어 앱이 감지되면 해당 앱에서 정상 종료한 뒤 다시 시도한다. 정상 종료 메뉴가 없거나 이미 종료했다면 취소한다. 서비스나 프로세스를 강제 종료하지 않는다. G HUB가 트레이에 보인다는 사실만으로 종료할 필요는 없다.

이 빌드를 푼 폴더에서 PowerShell로 직접 실행할 수도 있다. 실행기 호환용 인자와 별도로 확인창이 뜬다.

~~~powershell
.\glance.exe mx-actions-test --confirm-1b7c; "ExitCode=$LASTEXITCODE"
~~~

## 화면 하단 음량 표시

Glance는 Windows 기본 출력의 조절 결과를 다시 읽고 해당 값을 숫자와 막대로 표시한다. 음소거 중이면 음소거라고 표시하고 그 상태를 유지한다. 기본 표시창을 띄우기 위한 추가 음량 키 입력은 없다. 마지막 조절 후 약 1.6초가 지나거나 Win+D를 보내기 직전에 숨긴다. 새 표시에는 별도 프로세스나 설치가 필요 없다.

## 판정

- `Back(0053)=1/1 Forward(0056)=1/1 Thumb(00C3)=2/2`와 `sequence=MATCH`는 입력 순서와 눌림·해제 횟수를 뜻한다.
- `Volume readback`은 시작, 뒤로, 앞으로 순서로 다시 읽은 값이다. 예를 들어 70 → 68 → 70, 11 → 10 → 11이다. 시작 음량이 0이면 안내창을 열지 않고 `InitialVolume`으로 멈춘다. `?`는 확인하지 못한 값이다.
- `Win+D sent=2`는 두 번의 키 조합 전송이 수락됐다는 뜻이다. `desktop seen=true`와 `guide restored=true`가 모두 필요하다. 마지막 Win+D 뒤에는 추가 입력 없이 최대 2.5초 기다린다. 다른 창이 먼저 활성화될 수 있다.
- `guide foreground=true`는 원래 안내창이 최소화되지 않은 채 전경으로 돌아왔다는 뜻이다. `minimized before return=true`이며 같은 안내창이 다른 창 뒤에서 최소화가 풀린 상태로 200ms 이상 유지된 경우에도 복귀로 기록한다. 이때 `guide foreground=false`가 가능하다. 다른 창의 활성화만으로 통과하지 않는다. [최소화 상태](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-isiconic)와 [표시 속성](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-iswindowvisible)은 다른 창에 가려졌는지 보장하지 않는다. 다른 창의 제목과 내용은 수집하지 않는다.
- 종료 코드 0은 입력, 음량 왕복, 바탕화면과 안내창 복귀가 확인되고 표시 오류가 보고되지 않은 경우다. 실제로 막대가 잘 보였는지는 사용자가 확인한다. 3은 조건 불충족, 순서 오류, 시간 초과, 전경 미확인 등을 뜻한다. 1은 사용자 취소나 장치·Windows API 오류 등으로 중단한 경우다. 2는 명령 형식 오류다.

## 범위와 한계

- [세 버튼의 실제 입력 관측](https://github.com/beomeodev/glance/blob/master/docs/P4-MX-BUTTONS.md)과 같은 C548 수신기 한 대, B034 한 대와 나머지 다섯 칸의 08 응답, HID++ 4.5, 1B04 v5, 8개 항목을 요구한다. 세 버튼 모두 기능 플래그 0531과 원래 번호 매핑, 뒤로·앞으로 0101과 엄지 0111을 확인한다. 수신기 최대 6회와 마우스 최대 22회 조회에만 HID 송신이 있다. 등록 칸과 기능 인덱스는 매번 조회한다. 새 설정을 쓰거나 기존 임시 설정을 해제하지 않는다.
- 시험 중 동일한 두 독점 핸들을 유지한다. 긴 보고서의 버튼 상태 변화만 받는다. 한 버튼의 눌림과 해제가 순서대로 확인돼야 한 번 실행한다. 겹침, 1.5초 이상 누름, 순서 오류, 시간 초과, 마지막 Win+D 전의 예상 밖 창 전환은 중단 사유다. 전역 훅, 지속 실행, 길게 누르기 반복은 없다. 기존 설정에 따른 동작이나 다른 앱과의 중복은 별도 확인 대상이다.
- Windows [기본 멀티미디어 출력](https://learn.microsoft.com/en-us/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-immdeviceenumerator-getdefaultaudioendpoint)의 [전체 음량 값](https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nf-endpointvolume-iaudioendpointvolume-getmastervolumelevelscalar)을 보관한다. 뒤로는 P1의 감소 규칙을 적용한다. 앞으로는 이번 시험에 한해 [시작 값으로 복원](https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nf-endpointvolume-iaudioendpointvolume-setmastervolumelevelscalar)한다. 각 쓰기 직전과 직후에 기본 장치, 음소거와 음량을 확인한다. 예상과 다르면 중단한다. 음소거를 변경하지 않는다. 장치별 반올림으로 읽은 값이 달라지거나 검사와 적용 사이에 외부 변경이 생길 수 있다.
- [Win+D](https://support.microsoft.com/en-us/windows/keyboard-shortcuts-in-windows-dcc61a57-8ff0-cffe-9796-cb9706c75eec)는 [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput)으로 한 번에 보낸다. 보조 키나 D가 눌려 있으면 중단한다. 일부 입력만 수락되면 필요한 키 해제만 한 번 시도한다. Windows 권한이나 셸 차이로 실패할 수 있다. 전송 후 최대 2.5초 동안 [전경 창](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getforegroundwindow)을 확인한다. [셸 창](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getshellwindow)과 같은 프로세스의 Progman 본체 또는 데스크톱 뷰가 있는 WorkerW만 바탕화면 후보로 인정한다. 이 창 구조는 Windows 버전과 설정에 따라 다를 수 있다.
- 자동 재시도와 종료 시 자동 입력은 없다. 재연결 뒤 보고 설정 확보, 반복과 취소, 브라우저 탐색 중복, 횡스크롤 유지, 충전 상태 전환과 상주 동작은 이 시험으로 판정하지 않는다.
