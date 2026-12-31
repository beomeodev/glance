# Windows 11 x64에서 시험 시작하기

## 처음 한 번

[Glance-Test.cmd 다운로드](https://github.com/beomeodev/glance/releases/download/win-test-a34ec26/Glance-Test.cmd) · [GitHub 사전 릴리스](https://github.com/beomeodev/glance/releases/tag/win-test-a34ec26)

CMD 한 파일을 바탕 화면 등 찾기 쉬운 곳에 보관한다. ZIP은 실행기가 가져온다. Windows 기본 PowerShell을 사용하며 관리자 권한, Rust, Git, SSH 접속이 필요하지 않다. 서명하지 않은 개발용 파일이다. Windows 또는 브라우저가 차단하면 보안 설정을 변경하지 말고 차단 메시지를 확인한다.

## 시험할 때

1. 작업을 저장하고 iCUE를 트레이에서 정상 종료한다. 기본 입력과 기존 프로필을 확인한다.
2. **Glance-Test.cmd**를 더블클릭한다. 매번 실행할 때만 GitHub의 [지정 빌드와 시험](../scripts/windows-test.json)을 확인한다. 같은 파일이라도 다음번에는 시험 내용이 달라질 수 있다.
3. 사전 검사를 통과하면 복구 파일이 있는 폴더와 시험 확인창이 열린다. 목적과 대상 기기가 맞을 때만 동의한다. 시험 중에는 터미널을 닫지 않는다.
4. 결과 창에 표시된 시험 이름과 출력, 종료 코드, 눈으로 본 결과를 전달한다. 아무 키나 누르면 결과 창이 닫힌다. 출력과 클립보드는 자동 전송하지 않는다.

현재 지정한 시험은 [K100과 Windows Terminal 프로필 확인](P5-TERMINAL.md)이다. `Glance a994109 / terminal-test`가 표시된다. **기존 G키에 위험한 매크로가 있으면 진행하지 않는다.** 원격 셸과 작업 중인 터미널은 쓰지 않는다.

1. 안내창에서 Shift 안내가 보일 때만 Shift 하나를 눌렀다 놓는다. 실행기 터미널을 클릭하고 Glance 안내창에 **Windows Terminal 확인**이 뜨는지 본다. 미확인이면 키를 누르지 말고 Windows Terminal 일반판의 작업 없는 로컬 창을 클릭한다.
2. 터미널이 앞에 있는 상태에서 왼쪽 G1~G6을 각각 한 번씩 눌렀다 놓는다. **터미널에서는 Enter를 누르지 않는다.** 원치 않는 글자 입력이나 앱 실행이 없어야 한다.
3. 여섯 칸이 채워지면 **Glance 안내창 안을 클릭하고 G1을 한 번 더 누른다.** 일반 프로필의 미리보기만 표시되며 ChatGPT는 열리지 않아야 한다. 7개 확인 후 자동 종료한다. 최대 55초다. 중단하려면 Glance 안내창에서 Esc를 누른다.
4. 일반 입력과 조명 복귀를 확인한다. `Terminal detected`부터 `ExitCode`까지와 의도하지 않은 동작 여부만 전달한다. 명령어, 창 제목, 화면 사진은 필요 없다. 이번 시험은 SSH 접속과 복사 기능을 실행하지 않는다.

직접 실행하려면 이 빌드 폴더에서 `.\glance.exe terminal-test --confirm-1b7c`를 쓴다. 이전 단축키 시험은 반복할 필요가 없다.

## 중단되면

- `Controller(Conflict)`는 다른 제어 앱 감지다. K100 사전 검사에서 중단되면 iCUE 등 키보드 제어 앱을 확인한다. Bolt 조회에서 중단되면 Logi Options+ 등 마우스 제어 앱을 확인한다. 실행기는 다른 프로그램을 종료하거나 Windows 서비스 설정을 바꾸지 않는다.
- 키보드 모드 시험에서 복귀 경고나 입력 이상이 있으면 추가 시험을 중단한다. 시험 프로세스 종료 후 열려 있는 폴더에서 `Glance-Recover.cmd`를 더블클릭한다. 수동 복구도 실패하면 키보드 USB를 재연결한다.
- 네트워크 오류, 해시 불일치, 파일 누락 시 실행을 중단한다. 구버전으로 자동 대체하지 않는다. 버전별 파일은 `%LOCALAPPDATA%\Glance\Tests\<빌드>`에 남아 있다. 현재 버전 확인에는 인터넷 연결이 필요하다.

## 동작과 신뢰 범위

실행기는 시작할 때만 공개 저장소의 master에서 작은 JSON 파일을 읽는다. 다운로드 주소는 이 저장소의 GitHub 릴리스로 한정한다. 새 버전은 임시 폴더에서 ZIP의 SHA-256을 검사한 뒤 압축을 풀고 실행 파일과 복구 CMD의 SHA-256을 확인한다. 기존 버전도 실행 전 두 파일을 다시 확인한다. 해시는 내려받은 파일을 지정된 빌드와 대조하는 값이다. 게시자 신뢰는 이 저장소의 쓰기 권한과 배포 관리에 의존한다.

지정된 로컬 실행 파일에 `preflight`를 먼저 전달하고, 성공하면 시험 명령을 한 번 실행한다. `check-mode`는 `hold-test --confirm-1b7c --check-mode`로 고정한다. 일반 시험 이름은 영문 소문자로 시작하고 숫자와 하이픈만 추가할 수 있으며 `-test`로 끝난다. 일반 시험에는 고정 인자 `--confirm-1b7c`를 붙인다. `mx-test`, `bolt-test`, `mx-live-test`, `mx-buttons-test`, `mx-actions-test`, `mx-repeat-test`, `mx-input-test`, `mx-wheel-test`, `mx-scroll-test`, `mx-batch-test`는 이 인자를 실행기 호환용으로만 받고 자체 확인창을 띄운다. `mx-batch-test`는 첫 화면에서 세 차례 조회에 동의한다. `status-test`와 `live-test`는 한 창에서 마우스 조회와 K100 소프트웨어 모드 진입·복귀를 함께 안내하고 동의받는다. `focus-test`는 확인창 동의 후 기본 브라우저에서 해당 시험의 입력칸과 지정한 작업 표시줄 아이콘을 확인해야 K100 모드 진입 검사를 시작한다. `keys-test`, `apps-test`, `shortcuts-test`, `terminal-test`는 별도 확인 후 안내창이 활성화돼야 키보드 모드 전환을 진행한다. 기존 개별 Bolt 시험은 기기 확인 후 2/2 창에서 요청에 동의한다. 원격 PowerShell 코드, 별도 프로그램 경로, 임의의 명령 인자를 받지 않는다. 레지스트리, 시작 프로그램, 셸 프로필과 실행 정책을 변경하지 않는다.

## 다음 시험 게시

- 공개가 허용된 시험만 게시한다. 대상 빌드의 확인창, 쓰기 제한, 사전 검사, 수동 복구, 라이선스 고지와 개인 정보 제외를 먼저 점검한다. Windows에서 실행해 보지 못한 범위를 표시한다.
- 빌드 커밋을 가리키는 `win-test-<빌드>` 태그에 `Glance-<이름>-win-x64-<빌드>.zip`을 GitHub 사전 릴리스로 게시한다. 빌드는 7~40자리 소문자 16진수 커밋 ID다. 기존 태그와 ZIP은 덮어쓰지 않는다.
- 공개 파일을 다시 받아 빌드와 해시를 대조한다. `scripts/windows-test.json`에 빌드 ID, ZIP 파일명, ZIP·EXE·복구 CMD의 SHA-256과 시험 이름을 반영한다. 압축 안의 실제 바이트를 기준으로 해시를 계산한다. 지원하는 실행 규칙과 맞지 않으면 지정하지 않는다.
- `pwsh -NoProfile -File tests/launcher.ps1`로 가상 네트워크·압축 파일·시험 프로세스를 검증한다. 이 검사는 CMD 구동과 Windows 실기 동작을 대신하지 않는다. 실행기 자체를 바꿔야 한다면 새 파일을 별도 공지한다. 보관한 CMD 자체를 자동 교체하지 않는다.
