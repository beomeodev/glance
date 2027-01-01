# MX Master 3S 연결 방식과 호환성 검토

**2026-12-29 연결 방식 정정** · 사용자가 Logi Bolt USB 수신기 사용을 확인했다. [Bolt 시험](P4-BOLT.md)에서 수신기와 연결된 마우스를 각각 식별한다. 아래 Bluetooth 직결 선행 사례의 지원 범위를 수신기 경유 연결에 그대로 적용하지 않는다.

**최초 검토** · 측면 두 버튼과 엄지 받침 버튼을 개별 제어할 선행 구현이 있다. 가로 휠은 기본 기능을 유지한다. 배터리 잔량과 충전 여부는 별도로 검증한다.

## 1. 확인한 근거

아래 파일은 2026-12-27 검토한 커밋에 고정했다. 프로젝트에서 발표한 검증 범위와 Glance가 직접 통과한 테스트는 구별한다.

| 근거 | 확인한 동작과 한계 |
|---|---|
| [quietmouse 실기 범위](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/README.md#L333-L337) · [라이선스](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/Cargo.toml#L8) | 개발자가 Windows와 macOS의 MX Master 3S 블루투스 연결에서 버튼 재할당, 탭·스와이프, 설정 조회, 종료 시 버튼 반환을 확인했다. 정확한 충전 감지나 Glance의 볼륨 규칙까지 검증했다는 의미는 없다. Rust, GPL-3.0-or-later. |
| [quietmouse 전송 계층](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/crates/quietmouse/src/hid.rs#L13-L111) · [기능 번호](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/crates/hidpp/src/features/mod.rs#L10-L26) | Bluetooth LE 후보는 HID++ 사용 페이지 0xFF43, 사용 ID 0x0202, 긴 보고서다. Windows는 같은 장치가 여러 컬렉션으로 보일 수 있다. USB 리시버의 0xFF00 경로와 구분한다. |
| [Mouser 기기 목록](https://github.com/TomBadash/Mouser/blob/7bd6737d872beeb4d21249edbc8e32960e5b0806/core/logi_device_catalog.py#L200-L212) · [라이선스](https://github.com/TomBadash/Mouser/blob/7bd6737d872beeb4d21249edbc8e32960e5b0806/LICENSE) | MX Master 3S 후보 PID는 0xB034와 0xB043이다. 실물의 제품명·전송 유형·지원 기능도 함께 확인한다. Python, MIT. |
| [Mouser Windows 처리](https://github.com/TomBadash/Mouser/blob/7bd6737d872beeb4d21249edbc8e32960e5b0806/core/mouse_hook_windows.py#L338-L393) · [충돌 안내](https://github.com/TomBadash/Mouser/blob/7bd6737d872beeb4d21249edbc8e32960e5b0806/README.md#L65-L80) | 전역 마우스 훅은 다른 마우스의 입력까지 받을 수 있다. Logi Options+ 동시 제어도 충돌 요인이다. Glance의 기본 경로는 특정 기기의 HID++ 기능만 사용한다. |

두 프로그램은 구현 방식과 테스트 항목을 조사하기 위한 참고 자료다. Glance에서 외부 프로그램을 실행하거나 소스를 복제하는 전제는 없다. 기본 계획은 독립 구현이며, 향후 코드 도입 시 해당 커밋의 라이선스와 배포 의무를 별도 기록한다.

## 2. 버튼과 휠

1. **발견 단계**에서 모델과 사용 페이지를 읽고 실제 지원 기능을 조회한다. 여러 후보가 있으면 임의로 하나를 선택하지 않는다. 버튼 목록을 확인하기 전에는 설정을 바꾸지 않는다.
2. **제어 단계**에서 HID++ 기능 0x1B04의 개별 버튼 지원 여부와 현재 보고 설정을 읽는다. 다른 앱이 이미 제어하는 버튼은 건드리지 않는다. 아래 3개 중 지원되는 버튼만 원래 동작 대신 눌림·해제 신호를 보내도록 일시 설정한다. 기본 클릭·포인터 이동·기울기·장치 전환은 그대로 둔다.
3. **동작 단계**에서 이전과 현재 눌림 목록의 차이만 처리한다. 같은 패킷이 반복돼도 단발 동작을 중복 실행하지 않는다. 두 측면 버튼이 동시에 눌리면 반복을 취소한다. 엄지 버튼은 스와이프를 사용하지 않으므로 원시 포인터 이동 보고도 켜지 않는다.
4. **해제 단계**에서 반복 타이머와 눌림 상태를 먼저 지우고, Glance가 실제 변경한 버튼만 이전 상태로 돌린다. 일부 버튼 설정 도중 통신이 끊기면 성공한 변경을 기록해 다음 연결에서 확인한다. 종료·일시정지·장치 전환·절전·읽기 오류 모두에 적용한다. 강제 종료 시 복원 코드는 실행되지 않을 수 있어 다음 실행의 복구와 장치 전원 재연결도 시험한다.

| 물리 입력 | 참조 제어 ID | 동작 |
|---|---|---|
| 측면 뒤 | 0x0053 | 기본 재생 장치 전체 볼륨 감소 |
| 측면 앞 | 0x0056 | 기본 재생 장치 전체 볼륨 증가 |
| 납작한 엄지 받침 | 0x00C3 | 한 번 누르면 Windows 셸의 바탕화면 보기, 다시 누르면 복원 |
| 엄지 가로 휠 | 0x2150 기능 | Windows 기본 가로 스크롤 유지. 휠 보고 모드를 변경하지 않는다. |

ID는 [quietmouse 제어 목록과 설정](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/crates/hidpp/src/features/reprog.rs#L9-L140)의 후보값이다. [장치별 버튼 확인](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/crates/quietmouse/src/worker.rs#L810-L848), [기존 입력과 비교](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/crates/quietmouse/src/worker.rs#L556-L584), [종료 처리](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/crates/quietmouse/src/worker.rs#L397-L427)를 참고한다. Windows [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput)은 높은 권한 창에서 제한될 수 있다. 실패를 알리고 같은 동작을 자동 재시도하지 않는다.

## 3. 볼륨 제어

[GetMasterVolumeLevelScalar](https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nf-endpointvolume-iaudioendpointvolume-getmastervolumelevelscalar)로 현재 값을 읽고 100을 곱해 반올림한 정수 p를 기준으로 [SetMasterVolumeLevelScalar](https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nf-endpointvolume-iaudioendpointvolume-setmastervolumelevelscalar)에 목표값을 100으로 나눠 전달한다. 이는 Windows 볼륨 표시 기준이다.

| 입력 | 다음 값 | 경계 예시 |
|---|---|---|
| 증가 | p < 10이면 +1, 그 외 +2. 상한 100 | 0→1, 9→10, 10→12, 11→13, 99→100 |
| 감소 | p ≤ 10이면 −1, 그 외 −2로 내리되 10 아래로 건너뛰지 않음. 하한 0 | 12→10, 11→10, 10→9, 1→0 |

최초 누름에서 한 번 적용하고 길게 누른 경우에만 반복한다. 해제 패킷 유실에 대비해 연속 반복에 시간 상한을 둔다. [기본 오디오 장치 변경 알림](https://learn.microsoft.com/en-us/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-immnotificationclient-ondefaultdevicechanged)이 오면 반복을 중지하고 새 장치에서 다시 읽는다. 별도 음소거 변경은 하지 않는다. 장치의 실제 반올림 동작과 기본 화면 표시 여부는 실기에서 확인한다.

## 4. 배터리와 충전 판정

- **측정값** — 마우스의 HID++ 0x1004 백분율 지원 여부를 먼저 확인하고 0x1000 지원 여부도 확인한다. Windows의 [Bluetooth BatteryLevel](https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.genericattributeprofile.gattcharacteristicuuids.batterylevel?view=winrt-28000)과 로지텍의 [Windows 설정 확인 방법](https://hub.sync.logitech.com/mx-master-3s/post/how-do-i-check-the-battery-level-on-my-mice-and-keyboard-WkcnD9dnohFqEyM)은 Bluetooth 직결 때만 비교한다. 출처와 마지막 수신 시각을 내부 상태에 보관한다.
- **0%와 미상** — [quietmouse의 배터리 해석](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/crates/hidpp/src/features/battery.rs#L32-L99)은 일부 0값을 대략적 단계 또는 미상으로 바꾼다. 진짜 0%인지, 미지원 필드인지 구분한다. 전압·단계만 보고한 장치를 임의의 정밀한 백분율로 표시하지 않는다.
- **충전 여부** — [Mouser의 파서](https://github.com/TomBadash/Mouser/blob/7bd6737d872beeb4d21249edbc8e32960e5b0806/core/hid_gesture.py#L2634-L2647)는 상태 3·4도 충전으로 묶지만 quietmouse는 0x1004의 3을 완충, 4를 오류로 분리한다. 이 차이 때문에 공급 전원 연결만으로 충전을 추정하지 않는다. 기능별 응답과 케이블 탈착·완충 시험으로 확인된 충전 중 상태만 초록 점멸에 쓴다. 충전을 판별하지 못하면 유효한 잔량만 표시한다.
- **키패드** — 유효한 0~100%에서 십의 자리를 내림하고 상한을 9로 제한한다. 0은 빨강, 1~3은 주황, 4~6은 노랑, 7~9는 파랑이다. 나머지 숫자키는 소등한다. 충전 중에는 0~9 전체가 함께 초록색으로 점멸한다. 완충 시 단일 표시로 복귀한다. 그 외 숫자패드 키와 Num Lock 상태는 보존한다.
- **예외 처리 제안** — 일시적 조회 실패와 절전은 직전 유효값을 유지하고, 확정된 연결 해제 또는 최초 미상은 소등한다. 연결·복귀와 상태 알림을 우선하고 누락 보완은 낮은 빈도로 수행한다. 동일한 표시 상태의 USB 재전송은 피한다.

## 5. Windows 실기 통과 조건

| 시험 | 통과 기준 |
|---|---|
| Logi Options+ 종료, Logi Bolt 수신기 연결 | 수신기와 연결된 MX Master 3S를 각각 식별하고 버튼별 지원 정보를 확인. 다른 마우스나 터치패드 입력은 유지 |
| 브라우저에서 앞·뒤 클릭, 엄지 두 번 | 브라우저 이동 없이 볼륨만 한 단계씩 변동. 보조 화면에서 조작해도 현재 음량을 Windows 주 디스플레이 하단 중앙에서 확인. 바탕화면 표시 후 창 복귀 |
| 스프레드시트에서 가로 휠 | 양방향 가로 스크롤이 기존과 동일. 세로 휠, 포인터, 가운데 클릭, 모드 버튼도 기존 동작 유지 |
| 볼륨 경계·길게 누르기·출력 장치 교체 | 표의 전이대로 동작. 해제·절전·연결 해제·장치 변경 뒤 잔류 반복 0회 |
| 가상 배터리 값과 실기 충전 | 0·9·10·39·40·69·70·89·90·100·미상과 충전·완충·오류를 가상 입력으로 검증. 실기 케이블 탈착 및 완충 관찰 결과는 분리 기록 |
| 재연결·종료·오류 | 재연결 후 한 번만 적용. 정상 종료 시 기존 동작 복구. 실패 시 장치별 미지원 사유를 확인할 수 있고 K100은 독립적으로 동작 |

**보류 기준** — 실물에서 측면 버튼의 개별 제어를 지원하지 않거나 기본 앞뒤 동작까지 발생하면 해당 기능은 미통과로 남긴다. 전역 훅으로 다른 마우스까지 바꾸는 대체는 자동 활성화하지 않는다.


## 6. P4 A 읽기 전용 구현

[첫 마우스 시험](P4-A.md)은 BLE 직결 후보만 대상으로 한다. 모델 목록의 두 PID는 연결 방식이 다를 수 있다. [OpenLogi의 모델 ID 비교](https://openlogi.org/hidpp/model-ids)에 따라 B034만 BLE 후보로 두고 수신기 경유로 알려진 B043을 제외했다. [Windows 공개 장치 ID 예](https://treexy.com/products/driver-fusion/database/human-interface-devices/logitech/download-assistant/)에서 확인한 1812 HID 서비스와 VID/PID 조합 또는 일반 VID/PID와 동일 컨테이너의 BLE 상위 노드가 필요하다. [SetupAPI 열거](https://learn.microsoft.com/en-us/windows-hardware/drivers/hid/finding-and-opening-a-hid-collection) 후 접근 권한 0인 핸들에서 VID/PID를 다시 검사한다. [quietmouse의 긴 보고서 길이](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/crates/hidpp/src/report.rs#L11-L20)를 [HIDP_CAPS 최대 길이](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidpi/ns-hidpi-_hidp_caps)와 비교한다. 실물에서 다른 값이 나와도 그것만으로 미지원 판정을 내리지 않는다.

[Configuration Manager 부모 조회](https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_parent)와 [속성 읽기](https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_devnode_propertyw)로 HID 노드부터 최대 네 단계 위까지 확인한다. 컨테이너가 다르거나 확인되지 않으면 멈춘다. BTHLE 또는 BTHLEDEVICE 노드에서만 제품명 일치 여부와 1바이트 잔량 후보를 읽는다. [BatteryDeck의 Windows 속성 표](https://github.com/nmkha16/battery-deck/blob/fab0eb02b06f2a10e2bdcee197770c3b8784eb4d/README.md#L286-L296)에서 참고한 잔량 속성은 비공식이며, 값이 충돌하거나 범위를 벗어나면 미확인이다. [BatteryDeck 라이선스](https://github.com/nmkha16/battery-deck/blob/fab0eb02b06f2a10e2bdcee197770c3b8784eb4d/LICENSE)는 GPL-3.0이다. 속성 정보만 참고해 구현했고 외부 코드나 패키지를 추가하지 않았다.

### 첫 실기 미발견 후 변경

`b26e4e5`는 알려진 문자열 형식을 먼저 요구했다. 이 단계에서 제외되면 Bluetooth 제품명이나 배터리를 확인할 기회가 없었다. 실제 제외 원인은 이 버전의 출력으로 구분할 수 없다.

- [SetupDiGetClassDevsW](https://learn.microsoft.com/en-us/windows/win32/api/setupapi/nf-setupapi-setupdigetclassdevsw)와 [SetupDiEnumDeviceInfo](https://learn.microsoft.com/en-us/windows/win32/api/setupapi/nf-setupapi-setupdienumdeviceinfo)로 현재 BTHLE·BTHLEDEVICE 목록을 각각 읽는다. [ContainerId](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/devpkey-device-containerid)가 같은 유효한 노드에서만 제품명과 캐시를 취합한다. 둘 중 한 목록이 실패하면 나머지 단서를 보존하고 판정을 보류한다.
- 각 HID의 [인터페이스 속성](https://learn.microsoft.com/en-us/windows/win32/api/setupapi/nf-setupapi-setupdigetdeviceinterfacepropertyw)에서 [Windows SDK에 정의된 숫자 속성](https://github.com/microsoft/win32metadata/blob/main/generation/WinSDK/RecompiledIdlHeaders/shared/hidclass.h#L41-L74) 네 가지를 독립적으로 확인한다. VID·PID·사용 페이지·사용 ID의 형식과 크기를 검사한다. 읽지 못한 값은 미상으로 둔다.
- 1812 서비스 또는 같은 장치의 BLE 근거가 있는 후보를 대상으로 접근 권한 0인 핸들의 [실제 VID·PID](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidsdi/nf-hidsdi-hidd_getattributes)와 사용 정보를 대조한다. B034 이외의 Logitech 후보는 제품 번호와 숫자 속성을 진단용으로만 표시한다. 실제 마우스 통신을 허가하는 결과는 없다. 이름·주소·경로·컨테이너 원문은 출력하지 않는다.

## 7. Logi Bolt 수신기 확인

`50d56c8` 실기에서 Logitech HID 9개가 관측됐고 BLE 연결 단서와 B034 식별자는 각각 0건이었다. 이때 나온 `046D:C548`은 수신기 번호다. BLE 미발견으로 마우스가 꺼져 있다거나 배터리 조회를 지원하지 않는다고 판단할 수 없다.

현재 연결을 유지한 채 [Bolt 시험](P4-BOLT.md)으로 진행한다. 메타데이터 열거에는 송신이 없고, 별도로 허용한 GET 요청은 HID 보고서를 보낸다. 이 단계에서는 페어링·버튼·휠 설정을 바꾸지 않는다.

## 8. 등록 정보 확인 후 연결 시험

`9d3574d`에서 C548의 등록 기록을 읽었다. 마우스 후보의 무선 제품 번호는 B034였다. BLE 직결 여부를 결정할 때와 수신기 등록 정보를 해석할 때 같은 번호가 나타날 수 있으므로 연결 경로를 먼저 확인한다. [P4 MX 연결 시험](P4-MX-LIVE.md)은 해당 등록 패턴을 매번 확인한 뒤 ping으로 현재 응답을 구분한다. 1004·1000·1B04의 기능 번호와 인덱스, 참고한 구현과 라이선스는 시험 문서에 기록했다. 실기에서 기존 보고 설정과 임시 재지정 지원 비트를 확인하기 전에는 버튼 제어를 시작하지 않는다.

## 9. MX Master 3S 실기 응답과 입력 보고 상태

`8c22084`의 [실제 응답](P4-MX-LIVE.md)에서 세 버튼 모두 전환을 지원하고 이미 임시 입력 보고가 설정돼 있었다. 엄지 받침에만 원시 이동 보고 비트가 추가로 켜져 있었다. Glance가 설정한 상태가 아니므로 함부로 초기화하지 않는다. [P4 버튼 신호 확인](P4-MX-BUTTONS.md)은 현재 보고 상태를 다시 읽고 설정 변경 없이 세 버튼의 눌림·해제만 확인한다. `e029ca3`에서 세 버튼이 순서대로 한 번씩 눌리고 해제됐다.

[음량과 바탕화면 시험](P4-MX-ACTIONS.md)은 위 관측과 현재 설정이 일치할 때만 짧은 클릭을 Windows에 연결한다. 알려진 제어 앱과 충돌하면 중단한다. 설정 주체와 절전 후 상태가 미확인이므로 이 경로에서 마우스 설정을 쓰거나 복원하지 않는다. 외부 앱에서의 중복 실행과 일반 입력 보존은 별도 확인 대상이다.

`e2fb1ad`에서는 뒤로 1/1, 앞으로 1/1, 엄지 받침 2/2와 음량 34 → 32 → 34를 확인했다. 첫 Win+D 뒤 바탕화면을 감지했고 사용자는 두 번째 Win+D 뒤 기존 창들이 돌아온 것을 확인했다. Glance는 다른 창이 먼저 활성화된 시점에 포커스 이탈로 판정해 종료 코드 3을 반환했다. 이때 Windows 기본 음량 표시는 보이지 않았다. [다음 빌드](P4-MX-ACTIONS.md)에서는 확인된 값으로 하단에 Glance 막대를 그린다. 이 표시 요구사항은 상주 사용에도 적용한다.

`995486b`에서 측면 버튼을 짧게 눌렀을 때 2 → 1 → 2, 사용자 확인으로 하단 막대 표시, 두 번의 Win+D와 안내창 복원 및 종료 코드 0을 확인했다. 배터리 1004의 조회값은 95%, 상태 0, 외부 전원 0이었다. 이전 100%와 다른 값이지만 충전 판정은 별개다. [반복 시험](P4-MX-REPEAT.md)은 방향별 최대 세 단계와 시작 음량 상한 안에서 길게 누르기와 해제를 검증한다.

## 10. 길게 누르는 동안의 HID++ 알림 처리

`14e9c33`에서 뒤로 버튼 해제 후 음량 정지는 확인했다. 앞으로 버튼을 누른 직후 다른 기능 인덱스가 들어와 중단됐다. 당시 보고서의 출처와 기능은 미상이다. 가로 휠이나 배터리 알림이 원인이었다고 단정하지 않는다.

- [Logitech HID++ 2.0 문서](https://github.com/Logitech/cpg-docs/blob/1a5ee1c423a603de58eee5e40812ba4aa3a9a924/hidpp20/README.rst#L10-L62)를 참고해 실행마다 기능 인덱스를 다시 조회한다. 동일한 등록 칸의 긴 보고서에서 소프트웨어 ID가 0인 알림만 분류한다. 1B04 v5의 버튼 목록은 비어 있어도 해제 판정으로 전달한다. 보조 알림 10·20(16진수)은 건수만 센다.
- 배터리 1004 v3의 상태 알림 처리는 [Linux HID++의 상태 필드](https://github.com/torvalds/linux/blob/v6.18/drivers/hid/hid-logitech-hidpp.c#L1431-L1445)와 [Solaar의 알림 구분](https://github.com/pwr-Solaar/Solaar/blob/e7304c4c451cc9bb4f206a914844525e67856a28/lib/logitech_receiver/notifications.py#L246-L250)을 대조했다. Linux와 Solaar의 GPL 코드는 가져오지 않았다.
- [OpenLogi의 2150 v0 알림 형식](https://openlogi.org/hidpp/features/x2150-thumbwheel#events)을 참고해 가로 휠 알림의 상태와 플래그 범위를 검사한다. 회전량이나 이동 좌표는 기록하지 않는다. 장치에서 응답한 버전과 인덱스가 확인된 경우만 허용한다. `012d761`에서 2150 v0과 인덱스 16을 확인했다. 가로 스크롤 보존은 별도로 확인한다.

기능 번호가 겹치거나 예약 범위에 해당하면 반복 시험을 시작하지 않는다. 입력 중 다른 등록 칸, 응답, 오류 또는 미확인 알림이 오면 반복을 중단한다. 기존 조회 상한과 관찰 시간, 보고서 수 제한을 유지한다. 추가 패키지와 설정 쓰기는 없다.

## 11. 가로 휠과 기본 입력의 확인 범위

`012d761` 실기에서 측면 버튼을 길게 누르는 동안 2150 알림 3건을 관찰했다. 의도한 회전과 Windows 가로 스크롤 전달 여부는 이 숫자로 알 수 없다. [기본 입력 시험](P4-MX-INPUT.md)은 두 휠의 양방향 Windows 메시지와 일반 클릭을 확인한다. 측면 버튼은 같은 Bolt 핸들에서 눌림과 해제를 확인하며, 안내창에 도착한 탐색 메시지는 따로 집계한다. 창 밖의 동작과 각 일반 메시지의 발신 장치는 별도 검증 대상이다.

## 12. 가로 휠 보고 모드와 회전량

`9ea909f`에서 2150 알림 388건과 Windows 가로 메시지 0건을 확인했다. 알림에는 회전량이 0인 상태 갱신도 있을 수 있다. [가로 휠 시험](P4-MX-WHEEL.md)은 2150 v0 함수 0과 1로 가로 휠 정보와 상태를 읽고 설정 함수 2는 보내지 않는다.

- [OpenLogi의 2150 형식](https://openlogi.org/hidpp/features/x2150-thumbwheel#wire-format)과 [logiops의 GET 해석](https://github.com/PixlOne/logiops/blob/d3a6685e67415657dba2183685abcdbefaf6e7be/src/logid/backend/hidpp20/features/ThumbWheel.cpp#L25-L50)을 대조했다. 두 해상도는 빅엔디언 16비트다. 장치의 모드가 0이면 Windows 기본 입력만, 1이면 HID++ 회전량만 안내창에 적용한다. 모드가 불명확하거나 두 종류가 섞이면 중단한다.
- [logiops의 방향 처리](https://github.com/PixlOne/logiops/blob/d3a6685e67415657dba2183685abcdbefaf6e7be/src/logid/features/ThumbWheel.cpp#L166-L189)를 참고했다. 알림에서 부호가 있는 16비트 회전량을 읽고 활성 회전의 기본 양수 방향만 한 번 적용한다. 반전 플래그는 표시만 한다. 실제로 장치가 반전을 적용하는지는 실기로 확인한다. GPL-3.0-or-later 소스나 의존성은 가져오지 않았다.
- [Windows 가로 휠 단위](https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-mousehwheel)에 맞춰 오른쪽을 양수로 두며 한 칸은 120이다. HID++에서는 회전량에 기본 해상도와 120을 곱하고 전용 해상도로 나눈다. 나머지는 다음 보고에 반영한다. 안내창 렌더링에만 한 칸당 48픽셀을 적용한다. 시스템 설정이나 상주 앱의 감도를 결정하는 값은 아니다.

전역 훅, 입력 합성, 다른 창으로의 전달은 없다. 안내창 결과가 좋아도 실제 외부 앱의 중복 방지와 스크롤 지원까지 통과한 것으로 기록하지 않는다.

## 13. 브라우저에서 가로 스크롤 관찰

`a053e41`에서 전용 모드와 해상도 18·120, 양쪽 방향 플래그 false를 관측했다. [브라우저 시험](P4-MX-SCROLL.md)은 같은 조건에서만 회전량을 누적해 [MOUSEEVENTF_HWHEEL](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-mouseinput) 입력을 방향마다 최대 한 번 보낸다. 첫 이동이 확인될 때까지 반대 방향의 입력을 예약하지 않는다. 방향 전환과 300ms를 넘는 공백에서는 이전 누적량을 버린다. 두 방향을 보낸 뒤에는 관찰만 한다. 원래 휠 설정은 유지한다.

표가 실제로 움직여야 각 방향의 확인 상태가 갱신된다. 750ms 정지는 페이지와 장치에서 각각 확인한다. 포커스가 바뀌거나 다른 스크롤이 섞였을 때의 중단, 속도·크기 보존, 스프레드시트와 절전 복귀 후 동작은 아직 Windows 실기에서 확인하지 않았다.

`161a654` 실기에서 2150 알림 68건에 대해 Windows 입력 좌우 각 1건, 로컬 표 양방향 이동, 표와 휠 각각 750ms 정지를 확인했다. 같은 방향의 중복 이벤트로 인한 중단은 없었다. 사용자가 익숙한 방향인지와 연속 입력의 감도는 미확인이다.

## 14. 충전 케이블과 설정 유지 일괄 확인

[일괄 시험](P4-MX-BATCH.md)은 충전 케이블 분리·연결·분리 상태마다 장치를 다시 열어 1004 v3 응답과 버튼 0053·0056·00C3의 보고 설정·매핑, 2150 v0의 모드·해상도·방향을 대조한다. 연결 전후뿐 아니라 중간 상태도 비교한다. 각 단계가 끝나면 통신 핸들을 닫고 다음 준비 신호를 기다린다. 수신기 경로나 등록 칸이 바뀌면 새 대상에 마우스 요청을 보내지 않는다.

[1004 상태 형식](https://openlogi.org/hidpp/features/x1004-unified-battery)과 [기존 비교 자료](P4-MX-LIVE.md)를 대조했다. 일부 상태 번호의 해석이 서로 달라 이번 시험은 0/1/0과 0/3/0만 각각 충전 중과 완충 신호 후보로 둔다. 전원 필드의 0/1/0은 이번 실기에서 관찰한 조합이다. 코드가 다르거나 짧은 응답으로 필드가 빠져도 원래 상태 번호와 백분율을 따로 남긴다. 완료한 조합에서 정밀 잔량이 유지되고 설정값도 같아야 통과한다.

충전 중과 완충은 각각 실제로 관찰한 경우만 기록한다. 이 시험으로 충전 점멸을 켜거나 마우스 설정 변경·복구 기능을 활성화하지 않는다. 통신 재개 검사는 물리적 분리와 무선 재연결을 포함하지 않는다.

`186a503`에서 잔량 95%, 단계 비트값 8이 세 시점에 걸쳐 유지됐다. 케이블을 연결할 때 상태와 외부 전원 값이 함께 0에서 1로, 분리할 때 1에서 0으로 전환됐다. 조회 78회와 핸들 재개 2회, 버튼·휠 설정 동일, 종료 코드 0이었다. B034의 HID++ 4.5, 1004 v3에서 (상태, 전원) = (1, 1)을 충전 중으로, (0, 0)을 방전 중으로 표시할 근거다. 나머지 조합은 충전을 단정하지 않는다. 특히 100%만으로 완충을 판정하지 않는다.

## 15. 전원 전환 뒤 세 버튼의 임시 보고와 복귀

[1d503ba 실기](P6-MX-CYCLE.md)에서 전원 재인가 뒤 뒤로·앞으로·엄지 받침이 모두 `0000/0000`으로 돌아갔다. 가로 휠은 Native였다. 기존 시험에서 동작한 조합이 전원 전환 뒤에도 남아 있다고 가정할 수 없다. 특히 이전 엄지 받침의 이동 보고나 세 버튼의 추가 플래그를 그대로 복제할 근거가 없다.

[1B04 규격의 함수 2와 3](https://lekensteyn.nl/files/logitech/x1b04_specialkeysmsebuttons.html), [quietmouse의 보고 설정](https://github.com/benjweaver/quietmouse/blob/21bc3046d73235b2a4d45f8291d1fe552bceef81/crates/hidpp/src/features/reprog.rs#L89-L127), [Solaar의 플래그 구분](https://github.com/pwr-Solaar/Solaar/blob/e7304c4c451cc9bb4f206a914844525e67856a28/lib/logitech_receiver/hidpp20.py#L109-L122)을 대조했다. 공개 규격은 v2이고 관측 장치는 v5다. quietmouse(GPL-3.0-or-later)와 Solaar(GPL-2.0)의 소스와 의존성은 가져오지 않았다. 아래 동작은 이번 장치의 응답을 확인할 때까지 가설이다.

- 별도 [mx-temp-test](P6-MX-TEMP.md)에서만 사용자 동의 후 설정을 쓴다. 기존 읽기 전용 명령은 그대로 둔다. 같은 C548 핸들에서 B034 한 대, HID++ 4.5, 1004 v3, 1B04 v5, 2150 v0, 제어 8개와 해당 세 버튼의 지원 플래그 0531, 휠 Native 18/120 및 방향 플래그 두 개가 모두 해제된 상태를 요구한다.
- 세 버튼이 모두 기본값이면 0053 → 0056 → 00C3 순서로 처리한다. 각 버튼 직전 조회, 임시 보고만 유효한 `0x03` 설정, 응답 대조와 재조회를 한다. 연결 대상 필드는 0으로 두어 변경을 요청하지 않는다. 읽은 보고 값은 0001이고 대상이 0 또는 자기 자신인 경우에만 입력 시험을 열 수 있다. 영구·이동·상위 플래그와 휠 설정은 건드리지 않는다.
- 취소와 응답 유실을 포함해 설정 송신을 시도한 버튼만 역순으로 확인한다. 알림 읽기가 끝난 뒤 등록과 기능을 다시 확인한다. 전환 상태와 일치하는 버튼만 `0x02`로 해제한다. 응답 유실 때 설정 명령을 반복하지 않는다. 마지막 조회값이 `0000/0000`이어야 복귀가 확인된다. 다른 연결 대상, 추가 플래그 또는 장치 불일치가 있으면 덮어쓰지 않는다.
- 등록 칸과 제품 번호, 조회 결과만으로 같은 모델의 다른 개체나 동일한 설정을 동시에 적용한 프로그램을 완전히 식별할 수는 없다. 충돌 앱 검사를 유지하고 시험 중 연결과 채널을 바꾸지 않는다. 응답이 불명확하면 추가 동작을 중단하고 복귀 미확인 시 수동 조치를 안내한다.
