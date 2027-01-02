# Windows 11 x64에서 시험 시작하기

## 처음 한 번

[Glance-Test.cmd 다운로드](https://github.com/beomeodev/glance/releases/download/win-test-a34ec26/Glance-Test.cmd) · [GitHub 사전 릴리스](https://github.com/beomeodev/glance/releases/tag/win-test-a34ec26)

CMD 한 파일을 바탕 화면 등 찾기 쉬운 곳에 보관한다. ZIP은 실행기가 가져온다. Windows 기본 PowerShell을 사용하며 관리자 권한, Rust, Git, SSH 접속이 필요하지 않다. 서명하지 않은 개발용 파일이다. Windows 또는 브라우저가 차단하면 보안 설정을 변경하지 말고 차단 메시지를 확인한다.

## 현재 지정 빌드

**`Glance a5f4724 / resident-test`**는 [K100과 MX 첫 상주판](P6-RESIDENT.md)이다. [사전 릴리스](https://github.com/beomeodev/glance/releases/tag/win-test-a5f4724)와 기존 실행기에서 받을 수 있다. Windows 상주 실기 확인 전이다.

1. 작업을 저장하고 일반 입력을 확인한다. iCUE, G HUB와 Logi Options+를 정상 종료한다. K100과 Bolt 수신기는 연결한 채로 MX 채널을 유지한다.
2. **Glance-Test.cmd**를 한 번 실행한다. 설치와 장치 제어에 동의하면 **예**를 누른다. 현재 사용자의 `%LOCALAPPDATA%\Glance\App`에 앱과 복구·자동 시작 해제 도구를 설치한다. 로그인 자동 시작은 트레이에서 따로 동의해야 등록한다.
3. **`Resident | K100 first frame acknowledged + MX ready`**가 나오면 실행기 창을 닫아도 된다. 첫 실행의 코드 0은 장치 준비를 뜻한다. **트레이 G는 계속 실행된다.** 코드 3이면 다시 실행하기 전에 트레이와 안내를 확인한다.
4. G에서 조명을 설정·저장하고 제어를 일시 중지하거나 재개할 수 있다. MX 뒤로·앞으로 버튼은 음량 내림·올림, 엄지 받침은 바탕 화면 표시·복귀에 사용한다. 주황색 G는 연결 대기다. 복구 경고와 장치 상태를 확인한 다음 **다시 연결**을 선택한다.
5. 종료할 때 **G → Glance 폴더 열기**로 설치 폴더를 열고 **G → 종료**를 선택한다. 원래 조명과 일반 입력을 확인하고 다음 실행 전에 **Glance-Resident.txt**에서 최종 복귀 결과를 볼 수 있다. 이후에는 설치 폴더의 **glance.exe**를 실행한다.

직접 압축을 풀었다면 해당 폴더의 PowerShell에서 `.\glance.exe resident-test --confirm-1b7c`로 설치한다. [설치·문제 해결과 제거](P6-RESIDENT.md) 및 [이전 10분 안정성 시험 결과](P6-STABILITY.md#34fb7ab-실기-결과)를 참고한다.

## 장치 제어 시험의 중단과 복구

- `OpenShort(32)` 또는 `OpenLong(32)`는 수신기 단독 접근이 막힌 경우다. 처음 시작할 때는 장치로 요청을 보내기 전에 안내한다. 재개 시에는 재시도 없이 중단한다. 표시된 앱이 수신기를 점유했다고 확정할 수 없다. 마우스 제어 앱을 정상 종료하고 **다시 시도**를 누르면 한 번 재확인한 뒤 통과 시 동의한 통합 시험이 이어진다. 이미 종료했거나 앱이 계속 실행 중이면 **취소**를 선택한다.
- `pilot-test`, `stability-test` 또는 `resident-test`에서 `profile check`와 `no settings changed`가 나오면 MX 설정을 바꾸기 전에 중단한 것이다. 콘솔의 가로 휠이 `Diverted`이고 버튼 보고 값이 `0101`, `0101`, `0111`이면 [기존 설정 확인과 시험 준비](P6-PILOT.md#3ba10f2-통합-시험-시작-전-중단)를 참고한다. 키보드 복구는 필요 없다.
- `Controller(Conflict)`는 다른 제어 앱 감지다. K100 사전 검사에서 중단되면 iCUE 등 키보드 제어 앱을 확인한다. Bolt 조회에서 중단되면 Logi Options+ 등 마우스 제어 앱을 확인한다. 트레이에 아이콘이 없어도 Options+ agent와 appbroker가 남아 있을 수 있다. Updater 단독 실행은 충돌로 보지 않는다. 실행기는 다른 프로그램을 종료하거나 Windows 서비스 설정을 바꾸지 않는다.
- MX 버튼 복귀 경고가 뜨거나 MX 임시 전환 중 시험이 강제 종료되면 시험을 더 진행하지 않는다. Glance 종료 후 Bolt 수신기를 꽂아 둔 채 마우스 바닥 전원 스위치만 끄고 5초 뒤 다시 켠다. 포인터와 기본 동작을 확인한다. 마우스 복구에 키보드용 복구 CMD를 사용하지 않는다.
- 문자 입력이 막히거나 D만 눌러도 바탕화면이 전환되면 시험을 중단한다. Glance 종료 후 Win 키를 한 번 눌렀다 뗀다. 입력이 계속 막히면 작업을 저장한 뒤 마우스로 **시작 → 전원 → 다시 시작**을 누른다.
- K100 하드웨어 모드 복귀 경고나 조명 이상이 있으면 추가 시험을 중단한다. 시험 프로세스 종료 후 열려 있는 폴더에서 `Glance-Recover.cmd`를 더블클릭한다. 수동 복구도 실패하면 키보드 USB를 재연결한다.
- 네트워크 오류, 해시 불일치, 파일 누락 시 실행을 중단한다. 구버전으로 자동 대체하지 않는다. 버전별 파일은 `%LOCALAPPDATA%\Glance\Tests\<빌드>`에 남아 있다. 현재 버전 확인에는 인터넷 연결이 필요하다.

## 동작과 신뢰 범위

실행기는 시작할 때만 공개 저장소의 master에서 작은 JSON 파일을 읽는다. 다운로드 주소는 이 저장소의 GitHub 릴리스로 한정한다. 새 버전은 임시 폴더에서 ZIP의 SHA-256을 검사한 뒤 압축을 풀고 실행 파일과 복구 CMD의 SHA-256을 확인한다. 기존 버전도 실행 전 두 파일을 다시 확인한다. 해시는 내려받은 파일을 지정된 빌드와 대조하는 값이다. 게시자 신뢰는 이 저장소의 쓰기 권한과 배포 관리에 의존한다.

지정된 로컬 실행 파일에 `preflight`를 먼저 전달하고, 성공하면 시험 명령을 한 번 실행한다. `check-mode`는 `hold-test --confirm-1b7c --check-mode`로 고정한다. 일반 시험 이름은 영문 소문자로 시작하고 숫자와 하이픈만 추가할 수 있으며 `-test`로 끝난다. 일반 시험에는 고정 인자 `--confirm-1b7c`를 붙인다. `instance-test`, `settings-cycle-test`, `desktop-test`, `settings-test`, `pane-test`, `mx-test`, `bolt-test`, `mx-live-test`, `mx-buttons-test`, `mx-actions-test`, `mx-repeat-test`, `mx-input-test`, `mx-wheel-test`, `mx-scroll-test`, `mx-batch-test`, `mx-cycle-test`, `mx-temp-test`는 이 인자를 실행기 호환용으로만 받고 자체 확인창을 띄운다. `mx-batch-test`는 세 차례, `mx-cycle-test`는 두 차례 조회에 첫 화면에서 동의한다. `mx-temp-test`는 세 버튼의 임시 설정 변경과 복귀를 명시적으로 동의받고 기기의 기본 상태를 확인한 뒤에만 변경한다. `status-test`와 `live-test`는 한 창에서 마우스 조회와 K100 소프트웨어 모드 진입·복귀를 함께 안내하고 동의받는다. `focus-test`는 확인창 동의 후 기본 브라우저에서 해당 시험의 입력칸과 지정한 작업 표시줄 아이콘을 확인해야 K100 모드 진입 검사를 시작한다. `resident-test`는 사용자별 설치와 두 장치 상주 제어에 별도 동의를 받고 진행한다. 로그인 자동 시작은 설치 후 트레이에서 따로 확인받는다. `stability-test`는 격리된 자동 시작 시험과 두 장치의 반복 제어에 별도 동의를 받고 진행한다. `pilot-test`는 양쪽 기기와 실제 입력 동작에 함께 동의받고 실기와 일치하는 임시 전환 상태 및 K100 첫 프레임을 확인한 뒤 선택 입력을 허용한다. `mix-test`는 확인 후 Bolt 버튼 보고 상태와 음량을 검증하고 K100 첫 프레임 응답 뒤에만 실제 음량 변경을 허용한다. `desk-test`는 동의 후 Bolt 조회와 배터리 알림 수신을 준비하고 K100과 트레이를 연결한다. `tray-test`와 `tune-test`는 별도 확인 후 트레이가 준비되면 K100 제어를 시작한다. `keys-test`, `apps-test`, `shortcuts-test`, `terminal-test`는 별도 확인 후 안내창이 활성화돼야 키보드 모드 전환을 진행한다. 기존 개별 Bolt 시험은 기기 확인 후 2/2 창에서 요청에 동의한다. 원격 PowerShell 코드, 별도 프로그램 경로, 임의의 명령 인자를 받지 않는다. 실행기 자체는 레지스트리, 시작 프로그램, 셸 프로필과 실행 정책을 변경하지 않는다.

## 다음 시험 게시

- 공개가 허용된 시험만 게시한다. 대상 빌드의 확인창, 쓰기 제한, 사전 검사, 수동 복구, 라이선스 고지와 개인 정보 제외를 먼저 점검한다. Windows에서 실행해 보지 못한 범위를 표시한다.
- 빌드 커밋을 가리키는 `win-test-<빌드>` 태그에 `Glance-<이름>-win-x64-<빌드>.zip`을 GitHub 사전 릴리스로 게시한다. 빌드는 7~40자리 소문자 16진수 커밋 ID다. 기존 태그와 ZIP은 덮어쓰지 않는다.
- 공개 파일을 다시 받아 빌드와 해시를 대조한다. `scripts/windows-test.json`에 빌드 ID, ZIP 파일명, ZIP·EXE·복구 CMD의 SHA-256과 시험 이름을 반영한다. 압축 안의 실제 바이트를 기준으로 해시를 계산한다. 지원하는 실행 규칙과 맞지 않으면 지정하지 않는다.
- `pwsh -NoProfile -File tests/launcher.ps1`로 가상 네트워크·압축 파일·시험 프로세스를 검증한다. 이 검사는 CMD 구동과 Windows 실기 동작을 대신하지 않는다. 실행기 자체를 바꿔야 한다면 새 파일을 별도 공지한다. 보관한 CMD 자체를 자동 교체하지 않는다.
