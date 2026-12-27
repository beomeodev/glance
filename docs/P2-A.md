# Windows 11 x64 · P2 A 진단

실제 시험 대상은 Corsair K100 RGB OPX **1B1C:1B7C**다. 이 단계는 기준선 측정과 HID 메타데이터 확인까지만 진행한다. iCUE와 Logi Options+를 현재 상태로 유지한다. 펌웨어, 프로필, 서비스, 자동 시작, 셸 설정을 변경하지 않는다.

## 준비

일반 사용자 PowerShell을 사용한다. Windows에서 소스로 빌드할 경우 Rust stable MSVC와 C++ 빌드 도구, Windows SDK가 필요하다. 저장소 루트에서 다음 명령을 순서대로 실행하고 실패 시 중단한다.

~~~powershell
cargo test --workspace --locked
cargo build --release --locked
$exe = '.\target\release\glance.exe'
~~~

맥에서 만든 진단 ZIP을 쓴다면 압축을 풀고 해당 폴더에서 아래 한 줄만 실행해 경로를 설정한다. 이 개발용 파일은 서명하지 않았다. Windows에서 확인한 범위는 아래의 모의 실행과 한 기기의 메타데이터 열거까지다. 보안 정책 때문에 차단된다면 보안 설정을 변경하지 말고 위 소스 빌드 절차를 사용한다.

~~~powershell
$exe = '.\glance.exe'
~~~

두 경로 모두 다음 모의 실행에서 `enumeration sends=0`, `SSH probes=0`, `static writes=1`을 확인한다. 출력의 MI, 보고서 크기와 조명은 모의 값이다.

~~~powershell
& $exe mock
~~~

## A 기준선 측정

1. Windows 빌드와 전원 모드, 장치 및 제조사 앱 버전, 평소의 조명·절전 조건을 로컬에 기록한다. 문자·한영·우측 롤러·미디어 키와 온보드 동작도 확인한다.
2. 작업 관리자에서 iCUE, Logi Options+와 관련 자식·전용 서비스의 경로와 서명을 확인해 측정할 PID를 정한다. 공용 서비스·측정 PowerShell은 제외한다. 아래에서 쉼표로 구분한 숫자 목록을 입력한다. 입력값은 로컬에서만 사용한다.

~~~powershell
$ids = [int[]]((Read-Host 'Vendor process IDs, comma separated').Trim() -split '\s*,\s*')
.\scripts\Measure-Baseline.ps1 -ProcessIds $ids | ConvertTo-Json -Depth 3
~~~

3. 기본 120초 안정화 뒤 1초 간격 600회 동안 PC를 유휴 상태로 둔다. CPU 점유율은 논리 프로세서 기준 정규화, 메모리는 Working Set - Private 합계(MiB)다. 평균·p95·최댓값과 프로세스 수, 핸들·스레드 집계를 기록한다. 측정기는 고정된 PID 집합만 추적한다. 누락이나 시작 시각 변경 시 결과를 버린다. 중간에 새 관련 프로세스가 추가되었다면 목록을 다시 확인하고 재측정한다. 측정기가 파일을 저장하거나 외부로 전송하지 않는다.
4. 이 명령은 한 회차만 측정한다. 정식 비교는 [성능 시험 계획](https://github.com/beomeodev/glance/blob/master/docs/PLAN.md)의 조건·회차·동일 작업 기준을 별도로 따른다. CLI를 상주 앱으로 간주해 제조사 대비 절감률을 산출하지 않는다.

## K100 열거

~~~powershell
& $exe enumerate
$LASTEXITCODE
~~~

이 명령은 실제 장치를 열거한다. Windows가 제공하는 HID 속성과 기능 정보만 읽는다. 장치 보고서 송신 경로는 없으며, 실제 송신 0건은 Windows에서 별도로 확인한다. 일반 입력이 정상인지 다시 확인한다.

| 결과 | 다음 조치 |
| --- | --- |
| `UnverifiedPair`와 코드 0 | 후보 일치. 아래의 사용자 기기 관측값과 비교한다. 실기 통과나 제어 권한을 의미하지 않는다. |
| `UnexpectedInputs`, `SharedVendorInterface` | 일반 입력 누락·중복·길이 또는 제조사 인터페이스 중복 여부를 확인한다. |
| `UnexpectedLengths` | 보고서 ID 자리 포함 여부와 실제 in/out을 확인한다. 잠정 길이를 맞추려고 다른 PID 설정을 적용하지 않는다. |
| 그 밖의 코드 1 | 미발견·역할 중복·분리·복수 장치 또는 열거 오류다. 표시된 단계와 숫자 오류 코드를 기록하고 A에서 중단한다. |
| 코드 2 | 명령 인자를 확인한다. |

- 최초 관측은 MI_00 일반 키보드·소비자·마우스와 제조사 컬렉션 둘이다. 일반 마우스 컬렉션은 K100의 일부다. MI 번호만으로 역할을 정하지 않는다.
- 같은 물리 컨테이너에서 FF42 용도 1·2를 각각 확인한다. 비교용 길이는 ID 자리 포함 명령 1025/1025, 입력 65/0이다. [Windows 시스템 공용 컨테이너와 null GUID](https://learn.microsoft.com/en-us/windows-hardware/test/hlk/api/productinstancefindtargetfromcontainer-method)는 개별 기기 식별에 쓰지 않는다.
- 공유할 항목은 Glance의 익명 열거 결과, 종료 코드, 일반 입력 유지 여부와 트래픽 확인 여부다. 장치 경로·GUID·일련번호·PID 목록·원시 캡처는 공유하지 않는다. [시험 B](https://github.com/beomeodev/glance/blob/master/docs/K100-REVIEW.md) 속성 질의는 실제 송신이 필요하다. 기존 P2 A 빌드 `44875be`에는 없다. 이후 빌드에서는 [P2 B 사전 검사](P2-B.md)까지만 먼저 실행한다.

## 1B7C 첫 Windows 관측

사용자가 `44875be` 빌드로 실행한 `mock`은 예시 출력과 일치했다. 같은 빌드의 `enumerate`에서 한 기기가 `UnverifiedPair`로 표시됐다. 아래는 그 열거 순서와 보고서 ID 자리를 포함한 바이트 수다.

| 컬렉션 | 사용 페이지·용도 | 기존 모의 in/out | Windows 관측 in/out |
| --- | --- | --- | --- |
| MI_02 | FF42:0002 | 65/0 | 65/0 |
| MI_00 COL02 | 000C:0001 | 3/0 | 3/0 |
| MI_00 COL03 | 0001:0002 | 6/0 | 9/0 |
| MI_01 | FF42:0001 | 1025/1025 | 1025/1025 |
| MI_00 COL01 | 0001:0006 | 9/2 | 16/2 |

일반 키보드와 마우스의 모의 입력 길이를 이 관측에 맞춰 수정했다. 다른 기기의 입력 길이나 열거 순서를 강제하지 않는다. `enumeration sends=0`은 모의 실행의 수치다. 이후 [제조사 앱 4개 프로세스의 첫 기준선](PLAN.md#결과-기록-양식)을 기록했다. [후속 Windows 진단](P2-B.md#시험-b-결과)에서 iCUE 종료 후 사전 검사 통과와 Glance 쓰기 시도 0건을 확인했다. 수정본에서는 별도 속성 요청 3건도 성공했다.
