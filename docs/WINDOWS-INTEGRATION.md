# Windows 연동 설계와 실기 검증

2026-12-27 · Windows 데스크톱 / K100 RGB / Bluetooth MX Master 3S / 맥미니의 대화형 zsh

이 문서는 공개 API 문서에 근거한 구현안이다. 사용자 PC의 IME 종류, 실제 SSH 접속 설정, 연결된 GPU·오디오 장치, 실제 부하는 아직 확인하지 않았다. macOS에서는 상태 변환, 경계값, 모의 장치와 셸 테스트까지 수행한다. Windows 실기 확인 전에는 아래의 성공 조건을 통과로 표시하지 않는다.

[기존 co 함수 조사와 ZLE 격리 시험](SHELL.md)에 맥미니에서 확인한 흐름과 미확인 조건을 구분해 기록했다.

## 1. 공통 규칙

- 측정값은 정상·미확인·오류를 구분한다. 조회 실패를 영문, 사용률 0%, 배터리 0%, 연결 성공으로 해석하지 않는다.
- 활성 창과 포커스가 바뀔 때 세대 번호를 올린다. 지연된 이전 조회 결과와 동작은 폐기한다. 이벤트 처리 중에 SSH 연결, 셸 실행, 긴 장치 I/O를 기다리지 않는다.
- 창 제목, 명령어, 키 입력 원문, 클립보드, SSH 출력은 기록하지 않는다. 오류 로그에는 기능명·오류 코드·발생 시각과 횟수 정도만 남긴다. 전역 키 입력 수집이나 프로세스 주입 없이 먼저 구현한다.
- 재연결·세션 잠금 해제 때 장치별 상태를 다시 읽는다. 절전 및 종료 시 반복 입력을 취소하고 프로그램이 눌렀던 키를 해제한다. 다른 사용자의 세션이나 보안 데스크톱으로 입력을 보내지 않는다.

## 2. 세벌식과 잠금 키

### 한글과 영어 판정

1. `SetWinEventHook`의 포그라운드 및 포커스 변경 이벤트를 받고 `GetForegroundWindow`와 `GetGUIThreadInfo`로 실제 포커스 창과 해당 GUI 스레드를 찾는다. 자체 트레이 스레드의 입력 언어를 읽으면 오류가 난다.
2. 해당 스레드의 `GetKeyboardLayout` 결과로 입력 언어를 분류한다. 영어 배열이면 영어로 표시한다. 한국어 배열 안에서도 ‘가’와 ‘A’가 바뀌므로 한국어 식별자만으로 파란색을 켜지 않는다. 미지원 언어는 미확인 처리한다.
3. 한국어 입력기에서는 같은 입력 컨텍스트에서 [열림 상태](https://learn.microsoft.com/en-us/windows/win32/api/imm/nf-imm-immgetopenstatus)와 변환 모드를 함께 조회한다. `ImmGetConversionStatus`의 성공 여부와 출력값을 확인한다. 자체 입력칸의 시험에서는 입력기가 열려 있고 `IME_CMODE_NATIVE`가 켜져 있을 때만 한글로 판정한다. 변환 모드가 0인 정상 응답과 API 실패는 구분한다. 다른 앱의 컨텍스트에 항상 접근할 수 있다고 가정하지 않는다.
4. 교차 프로세스에서는 `ImmGetDefaultIMEWnd`와 시간 제한이 있는 메시지 조회를 호환성 실험 대상으로 둔다. 제3자 세벌식 IME, TSF 전용 컨트롤, 권한이 더 높은 창에서는 무응답이나 고정값이 나올 수 있다. 실제 상태와 일치하는지 검증한 조합에만 적용한다. 불명확하면 17번 별도 색상으로 표시한다.
5. 같은 입력 칸에서 한/영 키와 작업 표시줄 클릭으로 전환했을 때도 갱신해야 한다. 포커스 이벤트만으로 부족하면 상태 전환 직후의 짧은 재조회와 제한된 주기 확인을 함께 측정한다. 절전 중에는 멈춘다.

한글은 문자부·상단 숫자열·기호·스페이스, 영어는 A~Z와 스페이스를 점등한다. 영어 상태의 상단 숫자열과 문자부 기호는 소등한다. 이 소등 지시를 기본 백색 조명이 덮어쓰지 않게 한다. 실제 세벌식 입력기와 물리적인 한글 배열의 기호 위치는 실기로 대조한다. 입력기 교체나 배열 변경은 하지 않는다.

### P3 첫 실험

[한영 조명 시험](P3-IME.md)에서는 Glance 안내 창의 표준 EDIT만 대상으로 한정했다. 이 입력칸을 만든 스레드에서 포커스와 전경 창을 확인한 뒤 입력 언어와 한국어 변환 플래그를 조회한다. [변환 모드 알림](https://learn.microsoft.com/en-us/windows/win32/intl/imn-setconversionmode) 등을 받으면 기본 처리가 끝난 뒤 다시 확인한다. 시험 창에서만 250ms마다 누락을 보완한다. 조회가 1.5초 넘게 갱신되지 않거나 창·입력 포커스가 바뀌면 중단한다. 전역 훅과 외부 프로세스 조회는 사용하지 않는다. 표시 지연은 미측정이다.

첫 실기 시험에서는 [열림 알림](https://learn.microsoft.com/en-us/windows/win32/intl/imn-setopenstatus)과 변환 모드 알림을 받아도 변환 플래그만 확인했다. Windows 표시가 영문으로 돌아왔을 때 Glance는 세 번째 색을 보내지 않았다. 당시 입력기의 실제 열림 값은 수집하지 않아 원인이 확정되지 않았다. 재시험에서는 변환 모드 조회 전후에 열림 값을 읽고 다르면 한 번만 새로 조회한다. 두 번째에도 다르거나 컨텍스트·변환 조회·해제에 실패하면 미확인으로 처리한다. 두 번째 실기에서 입력기 표시는 영문으로 돌아왔지만 IMM 기록은 OpenNative에서 끝났다. 한글 플래그만 남고 열림 값은 닫힘으로 바뀌었다는 가설을 이 결과로 뒷받침할 수 없다.

### P3 날개셋 세벌식 비교

[날개셋 구현체 설명](https://smlooking4u.mycafe24.com/ngs_imple.htm)과 [개발자의 Rich Edit 설명](https://smlooking4u.mycafe24.com/blog/?p=1855)에 따라 Glance 시험창에만 Windows [Rich Edit 4.1](https://learn.microsoft.com/en-us/windows/win32/controls/about-rich-edit-controls)의 일반 텍스트 입력칸을 사용한다. 창을 만드는 스레드에서 COM을 초기화하고 포커스를 주기 전에 [SES_USECTF](https://learn.microsoft.com/en-us/windows/win32/controls/em-geteditstyle)를 적용해 확인한다. 입력기를 교체하거나 사용자 옵션을 바꾸지 않는다.

- [TF_GetThreadMgr](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-tf_getthreadmgr)로 해당 스레드의 기존 관리자를 조회한다. 성공해도 포인터가 비어 있을 수 있다. 직접 관리자 생성이나 활성화를 하지 않는다.
- [스레드별 열림과 변환 상태](https://learn.microsoft.com/en-us/windows/win32/tsf/predefined-compartments)를 조회한다. [GetValue](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfcompartment-getvalue)의 S_OK와 VT_I4를 함께 확인하고 메모리를 해제한다. 최대 세 차례 안에 연속 두 쌍이 같아야 채택한다. 값이 비었거나 실패한 조회를 숫자 0으로 대체하지 않는다.
- IMM과 TSF를 같은 포커스와 배열에서 관측해 각각 압축한다. 한국어 배열에서 TSF의 완전한 첫 쌍을 얻기 전까지는 기존 IMM 판정을 사용한다. 그 뒤에는 TSF를 우선하고 일부 값이 빠지면 미확인으로 처리한다. 알림 횟수로 한영 전환을 추측하지 않는다. 입력기 자체의 표시와 대조하는 실기 시험까지 이 규칙을 다른 앱에 적용하지 않는다.

### 입력기 모드 표시 비교

날개셋 외부 모듈을 선택한 `888ebee` 실기에서는 A 표시로 복귀한 뒤에도 IMM과 TSF 모두 OpenNative가 마지막 관측값이었다. [Windows 입력기 표시](https://learn.microsoft.com/en-us/windows/apps/design/input/input-method-editor-requirements)의 모드 아이콘이 별도 신호가 되는지 시험한다. [현재 스레드의 관리자](https://learn.microsoft.com/en-us/windows/win32/api/ctfutb/nn-ctfutb-itflangbaritemmgr)에서 [GUID_LBI_INPUTMODE 항목](https://learn.microsoft.com/en-us/windows/win32/api/ctfutb/nf-ctfutb-itflangbaritemmgr-additem)만 조회한다.

- [GetIcon](https://learn.microsoft.com/en-us/windows/win32/api/ctfutb/nf-ctfutb-itflangbaritembutton-geticon)으로 받은 아이콘은 메모리 안의 24×24 비트맵에 검정과 흰색 배경으로 그린 뒤 RGB를 비교한다. 아이콘 핸들은 매번 해제한다. 화면·창·작업 표시줄을 캡처하지 않는다. [GetText](https://learn.microsoft.com/en-us/windows/win32/api/ctfutb/nf-ctfutb-itflangbaritembutton-gettext)의 응답은 정확히 A, 한, 가 한 글자인 경우만 분류하고 문자열을 폐기한다.
- 18초 시험창의 기존 알림과 타이머를 재사용한다. 표시 조회는 최소 200ms 간격이다. 처음 두 표시를 각각 두 차례 이상 같은 언어와 함께 확인한 경우에만 대응을 적용한다. 두 관측 사이에는 120ms 이상이 필요하다. 표시가 바뀔 때도 두 번 확인한다. 표시와 한 글자 분류가 일치하지 않으면 해당 대응을 만들지 않는다. 키 조작 횟수나 안내 시각으로 언어를 바꾸지 않는다.
- `bc5aeaa` 실기에서 영문 → 한글 → 영문 순으로 두 번 전환했을 때 마지막 A는 처음 두 표시와 달랐다. 한 글자 분류는 모두 Unknown이었다. 당시 Other는 세 번째 이후 모든 표시를 하나로 합쳤으므로 사용자 확인이 있어도 아이콘의 안정성이나 다른 입력기의 동작은 알 수 없다.
- **날개셋 영문 복귀 시험에 동의한 경우만** 별도 추정을 허용한다. 시험 시작 시 IMM ClosedAlpha와 TSF Unavailable로 첫 영문 아이콘을 확인해야 한다. 두 경로가 모두 OpenNative로 바뀌고 두 번째 아이콘이 한글로 확인된 뒤에도 같은 값이 계속될 때만 무표기 세 번째 아이콘을 비교한다. 두 경로가 서로 다른 알림에서 갱신될 수 있다. 압축된 출력 목록 대신 매번 두 경로의 실제 값을 비교한다.
- 세 번째 아이콘 하나가 200~750ms 간격으로 3회 연속 같을 때만 영문으로 추정한다. 확인 중에는 파랑을 유지한다. 표시 누락, 다른 미지의 아이콘, 한 글자 분류 충돌, 확인 중 간격 초과나 상태값 이탈은 추정을 취소한다. 일반 비교는 기존 두 표시만 사용한다. 입력 언어 변경 알림이나 포커스 이탈 시 시험을 중단한다. 아이콘 비교값은 창과 함께 폐기한다. 추가 타이머와 키 감시는 없다.
- 이 조건만으로 해당 입력기의 종류나 실제 언어를 증명할 수 없다. 제3의 입력 모드나 아이콘 모양 변경이 있으면 잘못 추정할 수 있다. 실제 A 표시 및 점등과 대조하고, 이 시험의 가정을 다른 입력기·앱·상주 판정에 적용하지 않는다.

### Lock 3종과 Insert

Caps·Num·Scroll은 Windows의 토글 상태와 하드웨어 표시를 대조한다. `GetKeyState`의 하위 비트는 호출 스레드의 입력 큐와 관련되므로 백그라운드에서 읽은 값의 동기화 여부를 확인한다. 키를 누른 횟수를 누적해 상태를 추측하지 않는다. 다른 키보드로 토글해도 일치해야 한다.

Insert의 목표는 현재 편집기의 덮어쓰기 상태다. VS Code처럼 메뉴 명령으로도 달라지는 상태는 전역 Insert 키만으로 알 수 없다. 앱이 상태를 신뢰할 수 있게 제공할 때만 활성 빨강·비활성 초록을 표시한다. **확인할 수 없는 앱은 미확인 표시가 기본 제안**이다. 지원 앱과 미지원 앱을 구현 보고서에 분리한다.

근거 · [한국어 IME](https://learn.microsoft.com/en-us/globalization/input/korean-ime) · [포커스 정보](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getguithreadinfo) · [스레드 입력 언어](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getkeyboardlayout) · [변환 모드](https://learn.microsoft.com/en-us/windows/win32/intl/ime-conversion-mode-values) · [IMM 상태 조회](https://learn.microsoft.com/en-us/windows/win32/api/imm/nf-imm-immgetconversionstatus) · [기본 IME 창](https://learn.microsoft.com/en-us/windows/win32/api/imm/nf-imm-immgetdefaultimewnd) · [토글 상태](https://learn.microsoft.com/ko-kr/windows/win32/api/winuser/nf-winuser-getkeystate) · [VS Code 덮어쓰기 모드](https://code.visualstudio.com/updates/v1_96)

## 3. G키와 맥미니

### 일반 프로필

G키를 누른 시점에 실제 포그라운드 프로세스를 확인한다. Windows Terminal의 실행 파일과 설치 경로 또는 패키지 식별자를 대조한다. 창 제목이나 백그라운드 프로세스 존재 여부는 판정 근거로 부족하다. 창을 확인할 수 없거나 실행 직전 포커스가 달라졌으면 그 입력은 버린다.

| 키 | 일반 환경 | Windows Terminal이 앞에 있을 때 |
|---|---|---|
| G1 | ChatGPT 데스크톱 | co1 |
| G2 | Windows Terminal | co2 |
| G3 | Win+Shift+S | co3 |
| G4 | Win+V | co4 |
| G5 | Win+H | co5 |
| G6 | 설치된 Crown PWA | 없음 |

- G1은 ChatGPT 데스크톱 창이 하나면 활성화를 요청하고 없으면 등록된 앱을 실행한다. 브라우저 탭은 제외한다. 일반 G2는 열린 창 수와 관계없이 Windows Terminal 기본 프로필로 새 창 하나만 요청한다. 관리자 확인과 SSH 접속은 사용자가 직접 한다. Glance는 승인을 대신하거나 셸 명령을 전달하지 않는다.
- 일반 G6은 설치된 Crown PWA의 바로가기에서 실행 정보를 확인한다. 사용자가 저장한 미할당은 그대로 둔다. 주소나 명령을 설정에 넣지 않는다. 상단 F6은 변경하지 않는다.
- G3~G5는 시스템 기능을 호출한다. 클립보드 기록이나 음성 입력이 꺼져 있더라도 Windows 설정을 임의로 변경하지 않는다. 주입한 키 조합은 누름과 해제를 쌍으로 보낸다. 사용자가 별도 보조 키를 누르고 있거나 더 높은 권한의 창에서 입력이 차단되면 중단한다.
- 터미널이 활성화된 동안 원격 접속 확인에 실패해도 일반 프로필로 대체 실행하지 않는다. 터미널 모드 G6은 항상 무동작이다.

근거 · [활성 창](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getforegroundwindow) · [창 활성화 제한](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setforegroundwindow) · [설치 앱 식별](https://learn.microsoft.com/en-us/windows/configuration/find-the-application-user-model-id-of-an-installed-app) · [입력 및 권한 제한](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput)

### 원격 co1~co5의 실행 조건

Windows Terminal은 PowerShell, 여러 SSH 세션, tmux, Codex, 편집기, 암호 입력 등을 한 창에 표시할 수 있다. 활성 창 확인은 프로필 선택까지만 담당한다. **터미널에 `co1` 같은 문자열과 Enter를 보내거나, 기존 입력을 지우거나, 클립보드로 명령어를 붙여 넣지 않는다.** 분할 창의 브로드캐스트 모드는 같은 입력을 여러 창에 전달할 수도 있다.

구현 순서와 실험할 설계는 다음과 같다.

1. 맥미니에서 기존 `copyssh`, `co1`~`co5`의 정의 위치와 종류, 현재 셸의 기록·tmux pane·클립보드 의존성을 읽기 전용으로 조사한다. 새 비대화형 SSH 셸에서 함수를 부르면 대상 셸의 직전 출력이 보장되지 않는다. 기존 설정과 명령은 보존한다.
2. 기존 SSH 흐름에 명시적으로 연동한 세션만 허용한다. 선택한 터미널 탭·pane과 실제 원격 TTY를 일대일로 연결하는 방법부터 검증한다. 초기 시험은 단일 창·단일 pane에서 한다. 탭 전환, 중첩 SSH 또는 tmux에서 대상 식별이 불명확하면 실행하지 않는다. 창 제목이나 색상만 믿지 않는다.
3. 권장 실험은 연결된 세션의 제어 채널로 **요청 번호 1~5와 현재 프롬프트 식별자**만 전달하는 방식이다. 별도 외부 수신 포트는 열지 않는다. 제어 채널은 기존 SSH 연결을 활용할 수 있는지 우선 확인한다. 프롬프트가 종료되면 요청을 폐기하고 새 프롬프트에 전달하지 않는다. 대상 셸, pane, 요청을 각각 식별하지 못하면 기능을 준비 중으로 표시한다.
4. 맥미니에서는 zsh의 `zle -N` 위젯과 `zle -F -w` 방식의 읽기 이벤트 처리기를 후보로 검증한다. 수신자도 기본 프롬프트(`CONTEXT=start`), 빈 `BUFFER`, 대기 입력 없음, 편집·검색·선택 모드 아님, 같은 프롬프트와 pane임을 재확인한다. 승인된 5개 동작만 명시적 분기로 호출한다. 임의 명령 문자열과 `eval`은 사용하지 않는다. 원래의 출력 복사 경로와 셸 이력은 보존한다.
5. 종료·접속 끊김 때 처리기와 연결을 정리한다. Codex, 비밀번호 입력, Vim, 셸 명령 실행 중 또는 연결이 모호한 경우는 모두 무동작이다. 재접속 후 이전 키 입력을 재생하지 않는다. 단순 키 시퀀스 전송은 다른 TUI에서 문자가 입력될 수 있으므로 위 조건을 만족하는지 검증 없이 채택하지 않는다.

이 제어 채널은 아직 설계 후보이며 기존 환경에서 작동이 입증된 구성은 아니다. 먼저 모의 전송과 테스트 셸에서 G1~G5 호출 횟수, 복사 범위, 오입력 0건을 검증한다. 그 뒤 실제 설정 적용 범위와 원복 방법을 기록한다.

근거 · [Windows Terminal의 sendInput과 브로드캐스트](https://learn.microsoft.com/en-us/windows/terminal/customize-settings/actions) · [Zsh Line Editor의 위젯·BUFFER·CONTEXT·파일 디스크립터 처리](https://zsh.sourceforge.io/Doc/Release/Zsh-Line-Editor.html)

### G키 조명과 원격 기능의 분리

지정한 맥미니 SSH 주소와 포트 한 곳의 TCP 접속 가능 여부만 검사한다. 30초 간격, 연속 두 번 실패 시 빨강, 한 번 성공 시 초록을 초기값으로 제안한다. 첫 판정 전과 주소 미설정 시 G키는 미확인 상태로 둔다. 비밀번호나 개인 키는 필요하지 않다. 이 표시는 로그인 성공, 셸 대기, CROWN 정상 여부를 보증하지 않는다. 연결 가능 표시만으로 co 동작을 허가하지 않는다.

## 4. 마우스 볼륨과 K100 다이얼

기본 출력 장치의 `IAudioEndpointVolume` 스칼라를 읽고 0~100 정수로 반올림한다. 아래 계산을 거친 후 목표값을 100으로 나누어 기록하고 장치의 실제 값을 확인한다. 현재 기본 출력이 변경되면 이전 장치에 대한 반복을 취소하고 새 장치를 찾는다.

| 동작 | 현재값 p | 다음 값 |
|---|---|---|
| 증가 | 0~9 | p + 1 |
| 증가 | 10~100 | min(100, p + 2) |
| 감소 | 0~10 | max(0, p − 1) |
| 감소 | 11~100 | max(10, p − 2) |

10에서 증가할 때 12로 이동하는 규칙은 v0.5 경계 예시를 따른다. 외부 슬라이더로 11이 된 경우 감소할 때 10으로 이동한다. 목표는 Windows 표시 볼륨의 퍼센트포인트다. 실제 음압 또는 각 하드웨어의 물리적 스텝과 다를 수 있다. 음소거 해제는 자동으로 수행하지 않는다. 시스템 볼륨 표시창이 반드시 뜬다고 가정하지 않는다.

`e2fb1ad` 실기에서 기본 출력 값은 34 → 32 → 34였고 Windows 하단 표시창은 보이지 않았다. [Microsoft의 Core Audio 화면 표시 예시](https://learn.microsoft.com/en-us/windows/win32/coreaudio/osd)처럼 앱이 실제 값을 표시한다. 표시를 유도하기 위해 추가 음량 키를 보내지 않는다. [레이어드 창의 마우스 통과](https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features#layered-windows)와 [SWP_NOACTIVATE](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos)를 사용한다. 별도 제어 앱, 상시 페인팅, 전역 입력 훅을 추가하지 않는다. `995486b`에서 사용자가 표시창을 확인했다. 다양한 배율과 클릭 통과는 추가 실기 검증 대상이다.

- 앞 버튼은 증가, 뒤 버튼은 감소다. 즉시 한 번 조절하고 길게 눌렀을 때만 반복한다. 놓음, 양쪽 동시 입력, 장치 해제, 잠금, 종료, 입력 경로 오류에서 반복을 즉시 취소한다. 브라우저 앞뒤 이동이 함께 발생하지 않도록 확인한다.
- 마우스 엄지 버튼은 짧은 클릭마다 Windows 셸의 바탕화면 전환을 한 번 요청한다. P4 동작 시험과 P6 통합 시험은 이 요청에 키 입력을 합성하지 않는다. 가로 휠은 원래 횡스크롤을 유지한다. 키보드 좌측 다이얼은 시계 방향으로 아래, 반시계 방향으로 위를 스크롤한다. 회전량 누적 시 과도한 이벤트를 합치고 중앙 버튼은 `VK_MEDIA_PLAY_PAUSE` 한 쌍만 전송한다. 우측 볼륨 롤러는 기존 동작을 보존한다. [ToggleDesktop](https://learn.microsoft.com/en-us/windows/win32/shell/ishelldispatch4-toggledesktop)
- 기본 볼륨 검증값은 0↓0, 0↑1, 9↑10, 10↑12, 10↓9, 11↓10, 12↓10, 99↑100, 100↑100이다. 실기에서 외부 조절 직후, 음소거 상태, 출력 장치 전환, Bluetooth 끊김도 시험한다.

근거 · [기본 오디오 장치](https://learn.microsoft.com/en-us/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-immdeviceenumerator-getdefaultaudioendpoint) · [볼륨 읽기](https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nf-endpointvolume-iaudioendpointvolume-getmastervolumelevelscalar) · [볼륨 쓰기](https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nf-endpointvolume-iaudioendpointvolume-setmastervolumelevelscalar) · [휠 이벤트](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-mouseinput) · [미디어 키](https://learn.microsoft.com/en-us/windows/win32/inputdev/virtual-key-codes)

## 5. F키 자원 표시

3초 간격의 초기 제안으로 시작하고, 측정값과 LED 변경 횟수를 분리해 확인한다. 샘플링 주기마다 PowerShell, WMI 프로세스나 별도 감시 도구를 실행하지 않는다.

| 영역 | 원천 | 처리 |
|---|---|---|
| F1~F4 | GetSystemTimes | 연속 두 샘플에서 총량 ΔKernel + ΔUser를 계산한다. Kernel에 Idle이 포함되므로 사용률은 100 × (총량 − ΔIdle) / 총량이다. |
| F5~F8 | GlobalMemoryStatusEx | 성공 시 dwMemoryLoad 사용. 물리 메모리의 근사 사용률이다. |
| F9~F12 | PDH의 GPU Engine 사용률 | 동일 물리 어댑터·엔진의 프로세스별 값을 합산한 후 가장 바쁜 엔진의 사용률을 고른다. 여러 GPU 중 표시 대상을 정하지 않은 경우 최댓값을 기본안으로 둔다. |

- 한국어 Windows에서는 영어 카운터 경로의 지역화를 처리한다. `PdhAddEnglishCounterW`의 와일드카드 확장 절차를 적용하고 동적으로 사라지는 인스턴스의 상태 코드를 검사한다. 어댑터 식별자·물리 번호·엔진 인덱스가 다른 값들을 무조건 더하지 않는다. 작업 관리자와 같은 시간 구간의 추세를 비교하되 수치 완전 일치를 전제하지 않는다.
- CPU 첫 샘플, 0인 분모, 절전 직후 역행한 시간, GPU 미지원, 전체 카운터 실패는 해당 네 키만 미확인으로 둔다. 처음부터 다시 샘플링하고 오류 반복 시 재시도 간격을 늘린다. GPU 카운터가 성능 예산을 넘으면 GPU 측정만 끄고 재측정한다.
- 유효값을 0~100으로 제한하고 **반올림 전에** 25·50·75 경계와 비교한다. 점등은 왼쪽부터 초록 1개, 초록 2개, 노랑 3개, 빨강 4개다. 나머지는 소등한다. 0%도 초록 1개다. 각 4키 영역의 출력 단계가 바뀔 때만 새 LED 상태를 요청한다. 하드웨어 프로토콜이 요구하는 연결 유지 신호는 별도다.

근거 · [CPU 누적 시간](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getsystemtimes) · [물리 메모리](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/ns-sysinfoapi-memorystatusex) · [GPU 엔진 해석](https://devblogs.microsoft.com/directx/gpus-in-the-task-manager/) · [카운터 지역화](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhaddenglishcounterw) · [샘플 수집](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhcollectquerydata)

## 6. 실기 통과 사례

| 시험 | 통과 조건 |
|---|---|
| 메모장·브라우저·ChatGPT·Terminal에서 한영 전환 | 한/영 키와 작업 표시줄 클릭, 창 전환 모두 실제 입력 상태와 일치한다. 실패 시 지정한 미확인색이 보인다. |
| 다른 키보드로 Lock 전환, 편집기 메뉴로 덮어쓰기 전환 | 지원 상태와 미지원 상태가 분리된다. 확인되지 않은 초록색이 남지 않는다. |
| 일반 창, 터미널 활성, 최소화, 탭 전환 | 프로필 두 개가 의도대로 갈린다. 한 번 누르면 한 번만 동작한다. |
| 빈 원격 셸에서 G1~G5 | 기존 co1~5와 명령·출력 범위가 일치하고 추가 명령이 이력에 남지 않는다. |
| 명령 입력 중, Codex, Vim, 암호 프롬프트, 다중 pane, 접속 단절 | 문자가 삽입되거나 줄이 제출되지 않는다. 복귀 후 뒤늦은 실행도 없다. |
| 한 손으로 마우스 볼륨 조절 중 연결 해제 | 반복이 멈추고 기본 장치가 바뀌어도 음량이 계속 변하지 않는다. |
| GPU 없는 환경, 성능 카운터 실패, 절전 복귀 | 해당 영역만 미확인 처리하고 입력·배터리·마우스는 계속 작동한다. |

## 상태 조명 일괄 시험의 측정 범위

[상태 조명 시험](P3-STATUS.md)은 K100을 제어하기 전에 약 3초간 한 구간만 측정한다. 측정 스레드의 결과 대기 한도는 10초다. CPU는 GetSystemTimes 두 표본, RAM은 GlobalMemoryStatusEx의 마지막 값, GPU는 시작 시 열거한 활성 엔진별 PDH 표본 두 개로 계산한다. 각 소스의 조회 실패는 해당 영역의 미확인 상태로 남긴다. 사용률 확인을 위해 별도 프로세스를 시작하지 않는다.

GPU는 [영문 카운터의 현지화 절차](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhaddenglishcounterw)와 [와일드카드 경로 확장](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhexpandwildcardpathw)을 따른다. 경로 목록은 최대 1MiB, 수집 대상은 4,096개까지다. [PowerToys의 GPU 인스턴스 표기](https://github.com/microsoft/PowerToys/blob/997649d1a9a3b01f0bad83d4f06e0de38f2cd53b/src/modules/cmdpal/ext/Microsoft.CmdPal.Ext.PerformanceMonitor/DevHome/Helpers/GPUStats.cs#L638-L675)와 [MIT 라이선스](https://github.com/microsoft/PowerToys/blob/997649d1a9a3b01f0bad83d4f06e0de38f2cd53b/LICENSE)를 확인하고 형식만 참고했다. 한국어 Windows의 실제 인스턴스 이름과 드라이버별 지원은 미확인이다. 장치·프로세스 식별값과 원시 경로는 출력하지 않는다.

마우스는 충전 케이블 시험에서 관측한 두 상태를 이용한다. Bolt 조회를 마치고 핸들을 놓은 뒤 K100을 연다. 안내창 스레드가 전경에 있을 때 [GetKeyState](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getkeystate)로 Caps·Num·Scroll의 토글 비트만 한 번 읽는다. Insert는 미확인이다. 조명 변화 시점과 프레임은 소프트웨어 모드 진입 전에 계산한다. 조명 시험 중 별도 성능 조회와 마우스 조회는 없다.

## 실시간 잠금 키와 유휴 조명 시험

[실시간 시험](P3-LIVE.md)은 포커스를 가진 안내창의 잠금 키 메시지에서 Caps·Num·Scroll 상태만 갱신한다. 창을 전환하거나 Esc를 누르면 중단한다. 글자 입력 원문과 마우스 좌표를 기록하지 않는다. Caps 전환 뒤 세 토글이 모두 처음 값으로 돌아오면 유휴 시간을 잰다. 다른 창으로 잠금 키 입력을 보내지 않는다.

- [GetLastInputInfo](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getlastinputinfo)의 시각은 현재 세션 기준이며 항상 증가한다고 가정할 수 없다. [LASTINPUTINFO](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-lastinputinfo)의 32비트 시각과 GetTickCount의 차이를 순환 연산으로 계산한다. 모호한 과거 시각은 대기 시간을 다시 세도록 하되 소등 후 새 입력 증거로 인정하지 않는다.
- 토글 복귀와 감광 경계부터 현재 입력 시각을 비교한다. 감광·소등 중에는 약 100ms마다 확인한다. 시험 한도는 35초이고 4초와 7초는 시험에서만 적용한다. 마우스를 움직여도 입력 종류나 기기까지 식별할 수는 없다.
- 별도 작업 스레드가 처음 연 PDH 쿼리를 유지하면서 약 3초마다 CPU·RAM·GPU를 갱신한다. 읽지 않은 중간 표본은 버리고 6초 이상 지난 표본은 새 값에 반영하지 않는다. 측정 스레드를 기다리느라 키보드 복귀가 지연되지 않도록 했다. 처음 연 GPU 인스턴스만 반영하므로 장기 상주용 목록 갱신은 별도 작업이다.
- 게이지 단계가 바뀌지 않으면 같은 사용률 프레임을 다시 만들지 않는다. 소등 중에는 최신 값만 보관하고 점멸도 멈춘다. 점등 시 현재 논리 프레임을 마지막 성공 프레임과 대조한다. 마우스 배터리는 시작 전 한 번만 읽으며, 새로운 알림이나 케이블 변화는 감시하지 않는다.

## 브라우저 한영 상태 비교

### 기존 기본 IME 창 조회 실험 (ab8162d)

[브라우저 시험](P3-FOCUS.md)은 공용 실행기가 연 로컬 시험 페이지 한 곳에서 전경 앱 관측을 검증한다. 기존 가로 휠 시험과 임시 파일 잠금·세션 감시·일회성 표식 대조를 공유한다. 창 클래스와 실행 파일명, 프로세스 생존, 포커스 창 및 스레드, 한국어 배열을 대조한다. IME 상태를 조회하는 동안에도 다시 확인한다. 시험 단계 변경과 입력기 모드 전환은 별개로 기록한다.

- [ImmGetDefaultIMEWnd](https://learn.microsoft.com/en-us/windows/win32/api/imm/nf-imm-immgetdefaultimewnd)로 포커스 창의 기본 입력기 창을 찾는다. 같은 브라우저 프로세스와 스레드에 속해야 한다. [SendMessageTimeoutW](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendmessagetimeoutw)의 호출별 제한 시간을 40ms로 두고 [WM_IME_CONTROL](https://learn.microsoft.com/en-us/windows/win32/intl/wm-ime-control)로 열림·변환·열림 순서로 조회한다. 전송 실패와 값 0을 구분한다.
- 두 레거시 GET 번호는 [ReactOS immdev.h](https://doxygen.reactos.org/d1/d7d/immdev_8h_source.html)의 정의와 대조했다. 번호만 확인했고 구현이나 의존성을 가져오지 않았다. Microsoft의 공개 메시지 설명은 이 두 조회의 동작을 보장하지 않는다. 응답이 0으로 고정되거나 과거 값이 남을 수 있다. 날개셋 표시와 눈으로 비교해야 한다.
- Glance 자체 시험창에서 관측한 세 번째 아이콘 규칙은 적용하지 않는다. 다른 스레드의 언어 표시 관리자 조회도 사용하지 않는다. Microsoft는 [GetThreadLangBarItemMgr](https://learn.microsoft.com/en-us/windows/win32/api/ctfutb/nf-ctfutb-itflangbarmgr-getthreadlangbaritemmgr) 사용을 권장하지 않는다.
- 같은 상태를 연속 두 번 확인한 뒤 바뀐 프레임만 보낸다. 약 250ms 간격이고 관측 공백이 1.5초를 넘거나 단계를 건너뛰면 중단한다. 페이지가 안내한 18초에 준비 지연 등을 고려해 대상 확인 후 관측 한도를 21초로 둔다. 프레임 전송과 모드 복귀를 분리한다. 실제 상주 앱의 지연 시간·부하·다른 포커스 지원은 미확인이다.

### 날개셋 작업 표시줄 아이콘 비교

`ab8162d`에서 날개셋 표시가 한글 → A → 한글로 바뀌어도 기본 IME 창 관측은 72회 모두 OpenNative였다. `f33c422`에서도 94회 모두 같은 분류였으므로 새 브라우저 시험에서는 이 조회를 제거했다. [날개셋의 입력 항목](https://smlooking4u.mycafe24.com/ngs_menu1.htm)은 여러 개일 수 있다. 사용자가 한글과 영문 두 모드만 전환한다고 확인한 짧은 시험에 범위를 한정한다.

- 사용자가 시작 표시를 선택하고 주 모니터 작업 표시줄의 상태 글자를 가리킨 뒤 Enter를 누른다. 브라우저 표식에는 선택한 언어와 안내 단계만 든다. 대상이 맞는지 확인하기 전에는 키보드 모드에 진입하지 않는다.
- [UI Automation의 스레드 지침](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-threading)과 [화면 배율](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-screenscaling)을 고려해 관련 스레드의 DPI 인식을 맞춘다. 별도 MTA 스레드에서 [ElementFromPoint](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomation-elementfrompoint)로 지정 위치와 상위 최대 4단계만 확인한다. Explorer 소유의 표시 중인 `SystemTrayIcon`과 [경계](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomationelement-get_currentboundingrectangle)가 일치해야 한다. 이 식별자는 여러 아이콘이 공유하며 Windows 버전에 따라 다를 수 있다.
- [Microsoft Q&A의 입력기 비교 사례](https://learn.microsoft.com/en-ca/answers/questions/5865217/how-to-get-current-ime-chinese-english-mode-from-w)는 제3자 입력기의 접근성 표시가 늦거나 고정될 수 있음을 지적한다. 문자열은 메모리에서 제한된 모드 명칭과 대조한 뒤 폐기한다. 비교 결과는 조명 판정과 분리한다. 경계와 명칭 조회는 동시 1건이며 900ms 초과 시 중단한다. 중단·복귀 경로는 작업자 종료를 기다리지 않는다.
- [WindowFromPhysicalPoint](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-windowfromphysicalpoint)로 작업 표시줄 소속을 확인한다. 마우스를 치운 뒤 [BitBlt](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-bitblt)로 아이콘 안쪽 중앙만 읽는다. 한 변은 16 논리 픽셀 이내로, 400%에서 최대 64 물리 픽셀이다. 전후 가림 확인은 화면 변경과 원자적으로 묶이지 않는다. 16×16 명암 표본에서 대비가 낮거나 모양이 불분명하면 미확인 처리한다.
- `f33c422`의 28초 시험은 약 250ms 간격으로 3회 확인했다. 사용자는 아이콘 전환과 조명의 일치를 관측했고 지연을 약 1초로 느꼈다. 첫 관측 이후 두 번의 대기만으로도 약 500ms가 소요된다. 이 시험의 기록으로 전체 지연을 분해할 수 없다.

### 한 번 왕복하는 조명 반응 시험

- [시험 절차](P3-RESPONSIVE.md)는 최대 2분 안에 지정하고 시작 Enter부터 최대 50초 안에 한 번 왕복한다. 완료 Enter가 감지된 뒤에는 추가 프레임을 보내지 않는다. 시각별 목표가 없으며 시작 언어와 두 모드 가정은 유지한다. 안정된 다른 모양이 처음 나타나면 반대 언어로 대응시킨다. 세 번째 모양 또는 불명확한 상태는 미확인으로 표시한다. 프레임 상한은 8개다.
- [변경 알림 등록](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomation-addpropertychangedeventhandlernativearray)은 선택한 요소 하나의 Name과 HelpText로 제한한다. [이벤트 처리 지침](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-eventsforclients)에 따라 별도 MTA 작업자가 등록·해제한다. 콜백은 값에 접근하지 않고 길이 1인 큐에 시각만 전달한다. 해제 전 수신을 끄고 늦은 호출은 COM 참조가 끝날 때까지 객체를 유지한다. HID 복귀는 알림 해제를 기다리지 않는다.
- 알림이 없어도 [GetLastInputInfo](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getlastinputinfo)의 세션 입력 시각 변화로 대기를 줄인다. 입력 종류는 알 수 없고 시각이 단조롭게 증가한다고 가정하지 않는다. 이 시각과 UIA 이벤트는 관측을 앞당기는 힌트다. 색은 실제 모양을 대조해 결정한다.
- 대기 중에는 40ms 이내 간격으로 세션 입력 시각만 확인하고 기본 아이콘 관측 간격은 240ms다. 알림 또는 입력 시각 변화 후 180ms 동안과 모양 확인 중에는 약 20ms 간격으로 관측한다. 새 모양은 최소 36ms에 걸쳐 3회, 이미 등록된 모양은 최소 16ms에 걸쳐 2회 같은 분류와 모양이 관측돼야 한다. 관측 공백이 1.5초를 넘으면 중단한다. 이 간격은 한시적 진단용이며 상주 비용과 실기 지연은 별도 검증한다.
- 첫 점등을 제외하고 모양을 처음 확인한 때부터 장치 응답까지의 밀리초를 기록한다. 최초 관측 시점의 세션 입력 경과 시간이 1초 이내이면 그 경과 시간도 더해 별도 표시한다. 입력기 표시 갱신, 키를 놓는 동작, 장치 응답과 가시적 점등 간 차이까지 구분할 수는 없다.

## P5 일반 입력 일괄 시험

[9개 항목을 한 번에 확인하는 절차](P5-KEYS.md)는 사용자가 직접 활성화한 Glance 안내창만 일반 프로필로 취급한다. 첫 중립 상태를 읽은 뒤 단독 누름과 해제가 같은 전경 세대에 속할 때만 해당 동작을 확정한다. 포커스 상실이나 전환, 중복·겹침, 오래된 입력은 버린다. 다른 앱에서 눌렀던 키는 복귀 후 재실행하지 않는다. 터미널에서는 어떤 입력도 보내지 않는다.

- G1과 G2를 놓았을 때만 기존 창을 열거한다. [GetPackageFamilyName](https://learn.microsoft.com/en-us/windows/win32/api/appmodel/nf-appmodel-getpackagefamilyname)과 실행 파일 기본 이름을 함께 대조한다. [ChatGPT 데스크톱 설치 사례](https://community.openai.com/t/windows-desktop-apps-sidebar-icons-vanish-conversations-empty-and-login-button-does-nothing-after-logout-browser-works-fine/1384963?page=3)와 [Windows Terminal 일반판 문서](https://github.com/microsoft/terminal/wiki/Frequently-Asked-Questions-%28FAQ%29)의 식별 정보만 참고했다. `OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0`과 `ChatGPT.exe`, `Microsoft.WindowsTerminal_8wekyb3d8bbwe`와 `WindowsTerminal.exe` 조합만 후보로 삼는다. [다른 패키지에서 같은 파일명을 쓰는 사례](https://github.com/openai/codex/issues/38713)가 있어 `OpenAI.Codex` 패키지와 Terminal Preview는 선택하지 않는다. 실제 사용자 환경은 미확인이다.
- 표시 중인 소유자 없는 최상위 창만 최대 256개 열거한다. 도구·팝업·비활성·숨김 창을 배제한다. 후보 한 곳의 프로세스 핸들을 유지하고 스레드·프로세스·창 및 안내창 포커스를 재확인한다. 최소화 상태면 [ShowWindowAsync](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-showwindowasync)로 복원을, 그 외에는 [SetForegroundWindow](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setforegroundwindow)로 전환을 한 번 요청한다. Windows가 거절할 수 있고 약 90ms의 확인 시간 이후에 전환될 수도 있다. 전경 강제 획득이나 재시도는 하지 않는다.
- 다이얼은 해당 방향에서 처음 허용된 한 칸만 전송한다. 안내창 전경과 포커스, 포인터의 본문 위치, 보조 키와 마우스 버튼, 장치 충돌 여부, 전송 직전 대기 중인 입력을 확인한다. [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput)으로 [세로 휠 ±120과 구분값](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-mouseinput)을 보내고 [GetMessageExtraInfo](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getmessageextrainfo)로 구분값이 일치하는 안내창 메시지만 집계한다. 이 값은 진단용이며 발신자 인증 수단이 아니다. 대상 확인과 전송은 원자적이지 않다. 실제 앱별 스크롤 줄 수와 속도는 평가하지 않는다.
- 단축키와 재생 요청을 보내지 않으며 G6은 기존 `2aa4e95`에서 미할당, 이후 버전의 `keys-test`에서 Crown 미리보기다. 조명 프레임과 프로필은 쓰지 않는다. 입력 읽기 실패나 중단 시에도 종료 전 모드 확인과 필요한 Hardware 복귀가 우선이다.

## P5 앱 실행 일괄 시험

[세 키만 시험하는 절차](P5-APPS.md)는 확인창에서 동의한 경우에만 설치 정보를 준비한다. K100 모드 전환 전에 현재 사용자 앱 등록과 PWA 바로가기를 별도 작업 스레드에서 조회한다. 실행 요청은 한 번에 하나씩 받는다. 안내창을 벗어나거나 눌렀던 키가 겹치면 그 입력을 무시한다. 실행 직전에도 안내창, 보조 키, 취소와 요청 경과 시간을 확인한다. 종료 시 대기 요청을 무효화한다.

- G1과 G2는 [등록된 앱 ID](https://learn.microsoft.com/en-us/windows/win32/api/appmodel/nf-appmodel-getpackageapplicationids)를 정확하게 대조하고 [ActivateApplication](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-iapplicationactivationmanager-activateapplication)으로 요청한다. G1만 전환 가능한 기존 창을 우선 사용한다. 실행 요청이 성공하고 기존 목록에 없던 해당 앱 창이 제한 시간 안에 전경에서 확인되어야 새 창으로 판정한다. G1은 10초, G2는 관리자 확인을 고려해 25초까지 관측하며 시험 전체의 55초 제한을 지킨다. 거절·지연 시 재요청하지 않는다.
- G1은 기존 ChatGPT 패키지를 우선한다. [새 ChatGPT 데스크톱 앱](https://help.openai.com/en/articles/20001276-moving-to-the-new-chatgpt-desktop-app)도 고려해 이 시험에서만 통합 패키지 후보를 추가했다. 창 대조에는 `ChatGPT.exe`가 필요하고, 신규 실행에는 `OpenAI.Codex_2p2nqsd0c76g0!App` 등록과 패키지 안의 `ChatGPT.exe`를 함께 확인한다. 사용자의 설치 형태와 일치하는지는 실기에서 확인한다.
- G2는 [Windows Terminal의 새 창 옵션](https://learn.microsoft.com/en-us/windows/terminal/command-line-arguments)인 `-w new new-tab`만 전달한다. 기본 프로필의 셸과 시작 동작은 사용자 설정을 따른다. Glance가 실행할 명령·프로필·권한을 지정하지 않는다. 기존 창에 키나 텍스트를 주입하지 않는다.
- 일반 G6은 바탕 화면과 시작 메뉴의 현재 사용자 프로그램 폴더, 해당 폴더의 한 단계 아래에서만 `Crown.lnk`를 확인한다. 로컬 표준 설치 경로의 Edge, Chrome, Whale 실행 파일 또는 해당 브라우저의 PWA 프록시만 허용한다. 앱 ID와 선택적 프로필을 검증한 뒤 인수를 새로 구성한다. 링크 자체를 실행하지 않으며 추가 인수는 전달하지 않는다. 동일한 대상은 한 건으로 처리하고 서로 다른 후보, 지원하지 않는 형식, 확인 실패는 실행하지 않는다.
- 브라우저가 기존 프로세스에 요청을 넘길 수 있다. G6은 프로세스 시작까지만 자동 판정하고 실제 Crown 표시 여부는 직접 확인한다. 앱 ID, 경로, 프로필 이름, 주소는 로그에 쓰지 않는다. 기기와 앱의 설정을 변경하지 않는다.

## P5 Windows 단축키·미디어 일괄 시험

[단축키 시험](P5-SHORTCUTS.md)에서 별도 확인창에 동의한 뒤, Glance가 소유한 입력란 없는 안내창에서만 실행한다. 기존 `keys-test`의 해당 키는 계속 미리보기이고 `apps-test`에서는 무시한다. 이번 시험의 G1·G2·G6과 양방향 다이얼 회전도 무시한다.

- 중립 상태를 확인하고 같은 안내창에서 단독으로 눌렀다 놓은 키만 받아들인다. 사용자 설정에서 가져온 임의 키 조합을 보내는 기능은 없다. 일반 프로필의 기본 동작과 물리 위치가 모두 일치해야 한다.
- 고정 조합은 G3 Win+Shift+S, G4 Win+V, G5 Win+H, 가운데 버튼은 미디어 재생·일시정지 키다. [음성 입력](https://support.microsoft.com/en-us/accessibility/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc)은 Windows 설정과 입력란에 따라 안내가 뜨거나 마이크와 온라인 서비스를 사용할 수 있다. 음성 인식이나 클립보드 읽기를 시험하지 않는다.
- 키를 놓으면 충돌, 다른 보조 키·대상 키·마우스 버튼, 현재 안내창의 전경과 포커스, 캡처와 메뉴, 입력 유효 시간을 확인한다. [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput) 한 번으로 누름과 역순 해제를 요청한다. 일부만 전송되면 대응하는 해제가 남은 키만 한 번 해제하고 시험을 중단한다. 입력을 다시 보내지 않는다. 전경 재확인과 전송은 원자적이지 않다.
- 전송 직후 안내창에 복귀 안내를 그린다. 이 안내가 표시된 후 안내창 본문에서 왼쪽 버튼을 눌렀다 놓고 K100의 대상 키가 모두 해제돼야 다음 항목을 받는다. 포커스 전환만으로 다시 활성화하지 않는다. 마지막 항목도 클릭이 필요하다. 표시 변경이 있을 때만 다시 그린다.
- 시스템 패널 취소에 쓸 Esc는 이 시험에서 종료 키로 쓰지 않는다. 안내창에서 Enter로 일찍 마치거나 닫기 버튼으로 중단한다. 전송 결과와 사용자가 본 실제 효과를 구분한다. Glance가 Windows 패널이나 미디어 재생을 자동으로 되돌리지는 않는다.

## P5 Windows Terminal 분류 시험

[터미널 시험](P5-TERMINAL.md)은 일반 프로필과 터미널 프로필의 선택, 미연결 상태의 무동작을 함께 확인한다. K100 시험 모드 전환 전 동의와 안내창 활성화를 거친다. 앱 실행과 키 전송을 담당하는 어댑터를 이 시험 경로에는 생성하지 않는다.

- 안내창 스레드에 [SetWinEventHook](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook)으로 포그라운드 전환 이벤트만 등록한다. 프로세스 외부 콜백은 횟수만 갱신한다. 시험 스레드가 메시지를 처리하고 종료 시 같은 스레드에서 [등록을 해제](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-unhookwinevent)한다. 시스템 키보드·마우스 후크는 설치하지 않는다.
- [GetGUIThreadInfo](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getguithreadinfo)로 전경과 포커스의 소유 관계를 확인한다. 창 전환 중 불일치, 캡처, 메뉴, 권한 부족과 미확인은 일반 프로필로 추정하지 않는다. 일반 프로필은 이 프로세스의 안내창에만 부여한다. 외부 창은 일반판 Windows Terminal의 패키지와 실행 파일, 유효한 최상위 창을 대조한다. Preview와 임의의 다른 콘솔은 이 시험의 대상이 아니다.
- 반복 조회 비용을 줄이기 위해 안내창 갱신 사이에는 같은 대상의 프로세스 핸들을 재사용한다. 입력 보고서에서는 패키지와 실행 파일을 다시 확인한다. 전환 알림, 안내창 포커스 세대, 전경 창·포커스와 소유자 변경을 관측하면 대기한 누름을 폐기한다. 알림과 표본 사이의 모든 전환을 감지한다고 보장할 수 없다.
- 시험 중 판정은 미연결 상태로 고정한다. 각 G키를 단독으로 눌렀다 놓으면 기존 키보드 정책이 동작을 반환하지 않아야 한다. 여섯 키를 모두 확인한 뒤 안내창의 새 G1 입력은 ChatGPT 동작을 선택해야 한다. 선택 결과만 대조하고 실행하지 않는다. 탭·pane과 실제 SSH 세션의 결합은 [별도 실험](SHELL.md)이다.
