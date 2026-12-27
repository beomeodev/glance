# Glance · Windows 11 x64 · K100 1B1C:1B7C

## 시험 B 결과

**사용자의 1B7C 한 대에서 속성 조회를 통과했다.** Windows에서 수정본 `31f83be`를 실행한 결과 Glance의 HID 쓰기 시도는 3건, 종료 코드는 0이다. 프로토콜의 제품 ID가 열거 결과 `1B7C`와 일치했고 펌웨어와 배열의 숫자 응답도 받았다. 이전 오류 32는 이 실행에서 재발하지 않았다. 원래 충돌의 원인과 USB 버스 트래픽은 별도로 확인하지 않았다.

상세 값은 로컬에만 기록한다. [OpenLinkHub의 K100 판독](https://github.com/jurkovic-nikola/OpenLinkHub/blob/4bf0a064de6a4540d3480e85c2b7d1e39951d601/src/devices/k100/k100.go#L640-L652)은 펌웨어 응답을 앞 두 바이트와 뒤 두 바이트의 리틀엔디언 정수로 해석한다. [ckb-next의 배열 구분](https://github.com/ckb-next/ckb-next/blob/ed70884da8c66c9ea9fb08c30f37fbcc67a250cb/src/daemon/structures.h#L196-L197)은 물리 형식의 참고값이다. iCUE 표시 및 실제 키캡과의 대조, 조회 직후 입력 유지와 모드 왕복은 별도 확인 대상이다.

## 다음 실기 시험

**입력 확인 기준**은 iCUE를 종료한 상태에서 다음 세 동작이 유지되는 것이다. 조명은 이 시험에서 제어하지 않으며 점등 여부는 따로 기록한다.

- 메모장에서 영어와 한글이 입력되고 한영 전환이 된다. 한 번 누른 글자가 중복되거나 계속 입력되지 않는다.
- 오른쪽 볼륨 롤러를 양방향으로 한 칸씩 돌리면 Windows 볼륨이 올라가고 내려간다.
- 재생 가능한 미디어에서 재생·일시정지 키를 누를 때마다 한 번씩 동작한다.

### 오류 32 수정본을 받은 경우

`92eece4`에서 사전 검사를 통과하고 속성 조회 전에 오류 32가 발생했던 기기용이다. 새 ZIP을 별도 폴더에 푼다. iCUE만 트레이에서 정상 종료하고 다른 키보드 제어 앱이 없을 때 위 동작을 확인한다. 이상이 있으면 진행하지 않는다.

수정본 ZIP의 `glance.exe`가 있는 폴더에서 일반 PowerShell로 다음 한 줄을 실행한다. 실행 파일의 SHA-256이 이 수정본과 일치할 때만 속성 조회를 시작한다. 장치와 경합 상태를 다시 확인한 뒤 최대 3건의 실제 요청을 보낸다. 별도 `OK` 입력은 없다.

~~~powershell
if ((Get-FileHash .\glance.exe).Hash -eq 'fdb4c51963c46b958ea360b40f0609a9e51af87a658cfcb38ba16586d6588a03') { .\glance.exe properties --confirm-1b7c; "ExitCode=$LASTEXITCODE" } else { '새 ZIP을 푼 폴더에서 실행하세요' }
~~~

종료 후 위 세 동작을 다시 확인하고 원래 쓰던 iCUE를 실행한다. 오류가 나면 반복하지 말고 종료 코드와 출력만 확인한다.

### 처음 속성을 조회하는 경우

아래는 1B7C 한 대의 열거와 iCUE 실행·종료 양쪽 사전 검사를 마친 기기용이다. 처음 검사하는 기기는 [시험 A](https://github.com/beomeodev/glance/blob/master/docs/P2-A.md)와 아래 첫 사전 검사부터 진행한다.

1. 새 ZIP을 별도 폴더에 푼다. iCUE는 트레이에서 정상 종료한 상태로 둔다. Logi Options+는 그대로 둔다. 다른 키보드 제어 앱이 실행 중이거나 입력이 이상하면 중단한다.
2. 메모장에서 문자·한영 전환, 오른쪽 볼륨 롤러, 미디어 키가 평소대로 작동하는지 확인한다. 새 폴더의 일반 PowerShell에서 아래 한 줄을 실행한다.

~~~powershell
& { $r = .\glance.exe preflight; $r; if ($LASTEXITCODE -eq 0 -and $r -ccontains 'Glance HID write attempts=0' -and (Read-Host '문자, 한영, 롤러, 미디어 키 정상이면 속성 조회에 OK 입력') -ceq 'OK') { .\glance.exe properties --confirm-1b7c; "ExitCode=$LASTEXITCODE" } else { 'STOP' } }
~~~

3. 사전 검사에서 단일 후보와 경합 검사 통과, Glance의 HID 쓰기 시도 0건을 확인해야 질문이 뜬다. 입력을 다시 확인한다. 모두 정상이고 **실제 속성 요청을 보내려는 경우에만** 대문자 `OK`를 입력한다. Enter만 누르면 중단한다. 기존 `4a776d9`에서는 이 한 줄이 `STOP`으로 끝난다.
4. 출력·종료 코드와 입력 유지 여부를 기록하고 시험을 종료한다. 오류가 나면 자동으로 반복하지 않는다. iCUE는 원래대로 다시 실행한다.

이 명령에서 `preflight`는 A와 같은 메타데이터 열거를 수행한다. 새 빌드의 `Glance HID write attempts`는 실행 중 Glance가 HID 보고서 전송을 위해 Windows `WriteFile`을 호출하기 직전에 집계한 횟수다. 요청 실패도 포함한다. 열거·사전 검사는 0건이어야 하고 속성 조회 성공은 3건이어야 한다. 각 명령은 별도 프로세스로 시작한다. USB 버스 트래픽이나 기기 수신 횟수를 측정하지 않는다.

## 첫 사전 검사

**iCUE와 Logi Options+는 켜 둔다.** P2 B ZIP을 새 폴더에 풀고 `glance.exe`가 보이는 위치에서 일반 PowerShell로 한 번 실행한다. 이전 P2 A 빌드에는 이 명령이 없다.

~~~powershell
.\glance.exe preflight
~~~

화면 출력과 문자 입력·한영 전환·오른쪽 볼륨 롤러·미디어 키가 평소와 같은지만 기록한다. 조명 변화는 예상하지 않는다. 서명하지 않은 개발용 빌드다. 보안 정책이 차단하면 설정을 바꾸지 않는다. 소스로 검사할 때는 저장소 루트에서 `cargo run --release --locked -- preflight`를 사용한다.

| 출력 | 의미 |
| --- | --- |
| `Blocked: Controller(Conflict)` | 종료 코드 1. iCUE가 실행 중이면 예상한 차단이다. 다른 제어 앱도 같은 결과를 낼 수 있다. |
| `Blocked: Controller(Unknown)` | 프로세스 목록을 판정할 수 없어 중단했다. |
| `Blocked: Descriptor` 또는 `Enumeration(...)` | 기기 수, 구성 또는 열거에 문제가 있다. 이전 열거와 대조한다. |
| `No known controller detected` | 종료 코드 0. 알려진 프로세스 이름을 발견하지 못했다. 실제 점유 여부는 미확인이다. iCUE가 실행 중이라면 감지 실패를 조사한다. |

이 명령은 HID 메타데이터와 프로세스 이름을 메모리에서만 검사한다. 구버전 `4a776d9`의 `Glance HID reports sent=0`은 이 경로가 장치에 보고서를 보내지 않는다는 고정 안내 문구였다. 앱이나 서비스를 종료하지 않으며 속성 조회로 자동 진행하지 않는다. 장치 경로, 일련번호, 프로세스 목록, 원시 캡처는 공유하지 않는다.

## 첫 Windows 관측과 재검사

사용자가 Windows에서 `4a776d9` 빌드로 실행한 첫 `preflight`에서 `Glance HID reports sent=0`과 `Blocked: Controller(Conflict`까지 확인했다. 단일 장치 후보 검사를 통과한 뒤 알려진 제어 프로세스 이름을 감지해 중단한 결과다. 출력만으로 어떤 프로세스가 감지됐는지, 실제로 장치를 점유했는지 알 수 없다. 종료 코드는 전달되지 않았다.

같은 빌드의 두 번째 검사에서 `Blocked: Controller(Conflict)`와 종료 코드 1을 확인했다. 직후 사용자가 차단 목록과 대조한 프로세스 이름은 `iCUE` 하나였다. 기존 프로세스가 계속 실행 중이었는지, 새 프로세스가 시작됐는지는 이 결과만으로 판단할 수 없다.

세 번째 검사에서는 사용자가 Enter를 누르고 5초 뒤 `iCUE=OFF`, `No known controller detected`, 종료 코드 0을 확인했다. 이름 기반 경합 검사가 통과했다.

### 첫 속성 진단과 오류 32

`92eece4`의 Windows 사전 검사에서 Glance의 HID 쓰기 시도 0건과 알려진 경합 후보 없음이 확인됐다. 사용자는 조명이 꺼진 상태에서 입력이 작동한다고 보고했다. 속성 진단은 `Enumeration(OpenMetadata, 32)`와 종료 코드 1로 중단됐다. 쓰기 시도 0건으로 속성 응답은 없었다. 물리 USB 트래픽이나 각 키별 동작을 별도로 측정한 결과는 없다.

[Windows 오류 32](https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--0-499-)는 공유 위반이다. 이 빌드에서는 최초 열거와 독점 접근 후 재열거가 같은 오류를 출력해 정확한 충돌 지점은 미확인이다. 재열거 시 Glance가 이미 독점으로 연 경로를 다시 여는 경우를 수정했다. 장치 경로와 컨테이너가 모두 일치하면 보유 중인 핸들로 VID·PID와 기능을 다시 확인한다. 다른 컬렉션은 계속 새로 검사한다. 수정본의 `Enumeration`은 최초 열거, `Reenumeration`은 독점 접근 후 재열거에서 발생한 오류다.

### 경합이 남을 때만 재검사

1. 문자·한영 전환·오른쪽 볼륨 롤러·미디어 키를 확인한다. 이상이 있으면 중단한다.
2. 같은 폴더에서 아래 한 줄을 실행한다. 안내가 뜨면 알림 영역에서 iCUE만 정상 종료한 뒤 PowerShell에서 Enter를 누른다. 종료 메뉴가 없으면 강제 종료하지 않고 Enter를 누른다. Logi Options+와 Windows 서비스는 그대로 둔다.

~~~powershell
& { $old = @(Get-Process -Name iCUE -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id); if ($old) { [void](Read-Host '트레이에서 iCUE 종료 후 Enter') }; Start-Sleep -Seconds 5; $now = Get-Process -Name iCUE -ErrorAction SilentlyContinue; if (!$now) { 'iCUE=OFF' } elseif ($now | Where-Object { $_.Id -in $old }) { 'iCUE=SAME' } else { 'iCUE=NEW' }; .\glance.exe preflight; "ExitCode=$LASTEXITCODE" }
~~~

5초 뒤 조회한 iCUE 프로세스 ID 중 기존과 같은 값이 있으면 `SAME`, 새 ID만 보이면 `NEW`, 조회 결과가 없으면 `OFF`로 표시한다. 실제 ID는 출력하지 않는다. 두 시점만 비교하므로 자동 재시작 여부는 확정할 수 없다.

재검사도 보고서를 보내지 않는다. 경합이 남아 있으면 중단한다. 입력을 다시 확인하고 시험이 끝나면 평소 사용하던 iCUE를 다시 실행한다.

## 후속 시험 B의 실행 조건

[시험 A](https://github.com/beomeodev/glance/blob/master/docs/P2-A.md)의 단일 후보와 송신 0건, 일반 입력 유지를 확인한 후에만 진행한다. 사용자가 별도로 시험을 진행할 때 K100과 경합하는 제어 앱을 정상 종료하고 `preflight`를 다시 확인한다. 서비스 중지·강제 종료·제거·자동 시작 변경은 하지 않는다. 경합 해소 여부가 불확실하면 중단한다.

`properties --confirm-1b7c`는 **실제 HID 보고서를 전송**하는 별도 명령이다. 첫 시험에서는 실행하지 않는다. 이전 검사 결과를 재사용하지 않는다.

- 한 컨테이너의 명령 후보 FF42:0001만 독점으로 열고 VID/PID, 보고서 길이, 경로와 컨테이너를 재확인한다. 공유 모드나 다른 컬렉션으로 재시도하지 않는다.
- 제품 ID → 펌웨어 → 물리 배열 순서로 한 번씩 최대 세 건을 질의한다. 열거와 독점 열기가 끝난 뒤 세 요청의 응답을 기다리는 시간은 합쳐서 3초다. 불일치·중복값·시간 초과·경합·통신 오류 시 재시도 없이 중단한다.
- 응답에 속성 번호가 없어 늦게 도착한 다른 응답을 완전히 구별할 수 없다. 세 응답을 받아도 펌웨어와 배열은 숫자 관측값으로만 취급한다. 기존 장치 정보와 별도로 대조한다.
- 소프트웨어 모드, 조명 제어, 프로필·펌웨어 쓰기, 마우스 접근 기능은 포함하지 않았다. 실행 전후 일반 입력과 미디어 키를 확인한다. 이상이 있으면 후속 시험을 중단하고 원래 사용 중이던 앱 상태로 돌아간다.

[실기 통과 기준과 복구](https://github.com/beomeodev/glance/blob/master/docs/K100-REVIEW.md) · [개발 기록](https://github.com/beomeodev/glance/blob/master/docs/DEVELOPMENT.md)
