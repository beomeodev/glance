//! One-shot, mouse-accessible prompts for the diagnostic commands.
use std::ptr::null_mut;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDRETRY, IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_RETRYCANCEL,
    MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE, MessageBoxW,
};
use windows_sys::w;

// Default to No. A failed dialog (zero) must never authorize a mode change.
const CONFIRM: MESSAGEBOX_STYLE = MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND;

pub(super) fn confirm_desktop() -> bool {
    // SAFETY: terminated static strings. Neither device is open.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!("작업 표시줄의 ‘바탕 화면 보기’ 버튼을 실행합니다.\r\n\
                창이 내려가고 바탕화면이 확인되면 복귀를 한 번 요청합니다.\r\n\
                돌아오지 않은 창은 작업 표시줄에서 직접 열어 주세요.\r\n\r\n\
                키보드와 마우스 설정, 음량은 바뀌지 않습니다.\r\n\
                키 입력을 보내지 않으며 엄지 버튼을 누를 필요가 없습니다.\r\n\r\n\
                작업을 저장한 후 시작하세요. 마우스를 움직이면 중단될 수 있습니다.\r\n\
                바탕화면 전환과 복원을 시험할까요?"),
            w!("Glance · 바탕화면 전환 확인"),
            CONFIRM,
        ) == IDYES
    }
}

pub fn confirm_mx() -> bool {
    // SAFETY: static NUL-terminated UTF-16. No handles are held.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "MX Master 3S가 Bluetooth로 연결된 상태에서 진행하세요.\r\n\r\n\
                Windows의 Bluetooth 목록과 HID 정보를 한 번 대조합니다.\r\n\
                제품 번호와 보고서 길이, 확인 가능한 배터리 잔량을 표시합니다.\r\n\
                장치 이름 원문과 주소는 출력하지 않습니다.\r\n\
                버튼 동작과 키보드 조명은 바뀌지 않습니다.\r\n\
                Logi Options+는 그대로 두세요. 복구 파일 실행은 필요 없습니다.\r\n\r\n\
                지금 마우스 정보를 확인할까요?"
            ),
            w!("Glance · MX Master 3S 읽기 전용 확인"),
            CONFIRM,
        ) == IDYES
    }
}

pub fn confirm_round_trip() -> bool {
    // SAFETY: no owner window, and w! supplies static NUL-terminated UTF-16.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "소프트웨어 모드로 잠시 전환한 뒤 즉시 하드웨어 모드로 돌아갑니다.\r\n\
                조명은 시험하지 않습니다. 시험 중 창을 닫거나 Ctrl+C를 누르지 마세요.\r\n\r\n\
                iCUE를 종료하고 현재 프로필을 확인하세요. 문자 입력, 한영 전환,\r\n\
                볼륨 롤러와 미디어 키가 정상일 때만 진행하세요.\r\n\r\n\
                복귀에 실패하면 Glance-Recover.cmd를 더블클릭하세요.\r\n\
                그래도 복구되지 않으면 키보드 USB를 다시 연결하세요.\r\n\r\n\
                모드 전환 시험을 시작할까요?"
            ),
            w!("Glance · K100 (1B7C) 모드 전환 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub fn confirm_lighting() -> bool {
    // SAFETY: both strings are static, terminated UTF-16. No device is held.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!("모드 왕복 시험을 통과한 K100에서만 진행하세요.\r\n\
                iCUE를 종료하고 Glance-Recover.cmd가 보이게 두세요.\r\n\r\n\
                약 9초 동안 한 곳씩 점등한 뒤 하드웨어 모드로 돌아갑니다.\r\n\
                1. 상단 3 빨강 → 2. 키패드 3 초록 → 3. G1 파랑\r\n\
                4. G6 빨강 → 5. 양쪽 측면 초록 → 6. 다이얼 링 파랑\r\n\r\n\
                창을 닫거나 키보드를 분리하지 마세요.\r\n\
                지금 조명 시험을 시작할까요?"),
            w!("Glance · K100 (1B7C) 조명 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub fn confirm_hold(check_mode: bool) -> bool {
    let schedule = if check_mode {
        "24초, 48초, 72초에 모드를 조회합니다. 이미 하드웨어 모드면 일찍 끝납니다."
    } else {
        "75초간 장치에 추가 요청을 보내지 않습니다."
    };
    let prompt: Vec<u16> = format!(
        "이전 조명 시험 후 기존 프로필과 일반 입력이 정상일 때만 진행하세요.\r\n\
        iCUE를 종료하고 Glance-Recover.cmd와 마우스를 준비하세요.\r\n\r\n\
        G1에만 파란색을 한 번 보내고 최대 75초 동안 관찰합니다.\r\n\
        {schedule}\r\n\
        키를 누르지 말고 안내 창을 앞에 두세요. 다른 창으로 전환하면 중단됩니다.\r\n\
        시험이 끝나거나 안내 창의 시험 중단 또는 ×를 누르면 복귀를 확인합니다.\r\n\r\n\
        PowerShell을 닫거나 키보드 USB를 분리하지 마세요.\r\n\
        지금 조명 유지 시험을 시작할까요?"
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: prompt is NUL-terminated and live for the synchronous call.
    unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            w!("Glance · K100 (1B7C) 조명 유지 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub fn confirm_ime() -> bool {
    // SAFETY: static, terminated UTF-16. Ask before opening any device.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!("iCUE를 종료하고 Glance-Recover.cmd가 보이게 두세요.\r\n\
                기존 프로필과 일반 입력이 정상일 때만 진행하세요.\r\n\r\n\
                날개셋 외부 모듈에서 A와 한글 두 상태만 전환할 때 진행하세요.\r\n\
                18초 동안 조명을 더 밝게 켭니다. 기기에 밝기를 저장하지 않습니다.\r\n\
                이 시험에서만 세 번째 표시가 안정되면 영문으로 추정합니다.\r\n\
                첫 번째와 두 번째 안내가 뜰 때 각각 한/영 키를 한 번만 누르세요.\r\n\
                A에서 시작해 주황 → 파랑 → 주황 순서와 밝기를 확인하세요.\r\n\r\n\
                다른 창으로 전환하거나 시험 중단을 누르면 복귀를 시도합니다.\r\n\
                터미널을 닫거나 USB를 분리하지 마세요. 시험을 시작할까요?"),
            w!("Glance · K100 (1B7C) 날개셋 영문 복귀 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub fn confirm_events() -> bool {
    // SAFETY: static, terminated UTF-16. Ask before opening any device.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "모드 왕복과 조명 시험 후 기존 프로필과 일반 입력이 정상일 때만 진행하세요.\r\n\
                iCUE를 종료하고 Glance-Recover.cmd와 마우스를 준비하세요.\r\n\
                기존 G키 매크로가 작동할 수 있습니다. 위험한 작업이 지정돼 있으면 취소하세요.\r\n\
                미디어 재생을 멈추고 헤드폰과 이어폰을 벗어 주세요.\r\n\r\n\
                안내가 뜨면 13초 동안 왼쪽 Shift → G1~G6 → 왼쪽 다이얼 가운데 →\r\n\
                시계 방향 한 칸 → 반시계 방향 한 칸 순으로 조작하세요.\r\n\
                음량이 튄 적이 있으면 오른쪽 롤러를 건드리지 말고 마지막 5초를 기다리세요.\r\n\
                정상일 때만 마지막 5초에 오른쪽 롤러를 위아래 한 칸씩 돌리세요.\r\n\r\n\
                안내 창의 시험 중단 버튼을 누르면 복귀를 시도합니다.\r\n\
                PowerShell을 닫지 마세요. 18초 입력 시험을 시작할까요?"
            ),
            w!("Glance · K100 (1B7C) 입력 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub fn confirm_recovery() -> bool {
    // SAFETY: no owner window, and w! supplies static NUL-terminated UTF-16.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!("Glance 시험 후 자동 복귀에 실패한 경우에만 사용하세요.\r\n\
                시험한 K100이 그대로 연결되어 있고 iCUE가 종료됐는지 확인하세요.\r\n\r\n\
                이 키보드를 하드웨어 모드로 되돌릴까요?"),
            w!("Glance · K100 (1B7C) 수동 복구"),
            CONFIRM,
        ) == IDYES
    }
}

pub fn recovery_warning() {
    // SAFETY: no owner window, and w! supplies static NUL-terminated UTF-16.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "하드웨어 모드 복귀를 확인하지 못했습니다. 추가 시험을 중단하세요.\r\n\r\n\
                이 창을 닫고 Glance 폴더에서 Glance-Recover.cmd를 더블클릭하세요.\r\n\
                수동 복구도 실패했거나 실행할 수 없으면 키보드 USB를 뽑았다가\r\n\
                다시 연결하고 기존 프로필과 입력이 돌아왔는지 확인하세요."
            ),
            w!("Glance · K100 (1B7C) 복구 필요"),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

pub fn confirm_bolt() -> bool {
    // SAFETY: static, terminated strings. No devices are held at either prompt.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "MX Master 3S를 평소 쓰는 Logi Bolt 수신기에 그대로 연결해 두세요.\r\n\r\n\
                Windows에 보이는 수신기 정보를 한 번 확인합니다.\r\n\
                수신기에 직접 조회하기 전에는 따로 동의를 받습니다.\r\n\
                이 단계에서는 버튼을 시험하거나 복구 파일을 실행할 필요가 없습니다.\r\n\r\n\
                수신기 정보를 확인할까요?"
            ),
            w!("Glance · Logi Bolt 1/2 · 수신기 확인"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn retry_bolt(blockers: &crate::conflict::BoltControllers) -> bool {
    println!("Bolt controller match: {blockers}");
    let prompt: Vec<u16> = format!(
        "마우스 제어 앱과 이름이 일치하는 프로세스를 찾았습니다.\r\n\r\n\
        {blockers}\r\n\r\n\
        수신기에 요청을 보내지 않았습니다.\r\n\
        트레이에 아이콘이 없어도 백그라운드에서 실행 중일 수 있습니다.\r\n\
        앱을 정상 종료한 뒤 ‘다시 시도’를 누르세요. 위 목록에 나온 항목이\r\n\
        계속 실행 중이면 ‘취소’를 누르세요. 강제 종료는 피하세요.\r\n\
        Logi Options+ Updater와 Windows 서비스는 그대로 두세요.\r\n\r\n\
        다시 시도하면 실행 중인 앱만 재검사합니다. 등록 정보 조회는 별도로 묻습니다."
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: only fixed diagnostic labels enter this terminated buffer,
    // live for the synchronous dialog. Cancel is the default; zero also stops.
    unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            w!("Glance · Logi Bolt · 등록 정보 조회 전 중단"),
            MB_RETRYCANCEL | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND,
        ) == IDRETRY
    }
}

pub(super) fn retry_bolt_access(
    failure: crate::pilot_trial::access::OpenFailure,
    context: &str,
) -> bool {
    let prompt: Vec<u16> = format!(
        "Bolt 수신기를 단독으로 열 수 없습니다. Open{:?}({})\r\n\
         키보드와 마우스에 아직 요청을 보내지 않았습니다.\r\n\r\n\
         {context}\r\n\
         위 표시는 실행 여부입니다. 어느 앱이 점유했는지는 알 수 없습니다.\r\n\r\n\
         실행 중인 G HUB와 Options+ 등 마우스 앱을 정상 종료한 뒤\r\n\
         ‘다시 시도’를 누르면 수신기 접근을 한 번 더 확인합니다.\r\n\
         수신기와 채널은 그대로 두고 서비스나 프로세스를 강제 종료하지 마세요.\r\n\r\n\
         접근이 가능하면 동의한 통합 시험이 이어집니다. 중단하려면 ‘취소’를 누르세요.",
        failure.role, failure.code
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: only our fixed labels and the numeric error enter this buffer.
    // All partial handles have been released. Cancel is the default.
    unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            w!("Glance · Logi Bolt 수신기 사용 중"),
            MB_RETRYCANCEL | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND,
        ) == IDRETRY
    }
}

pub(super) fn confirm_bolt_get() -> bool {
    // SAFETY: static, NUL-terminated UTF-16. Failure or No means zero requests.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!("Logi Bolt 수신기(C548) 한 대를 찾았습니다.\r\n\r\n\
                수신기에 최대 6회 조회 요청을 보내 등록된 마우스 후보의 제품 번호를 확인합니다.\r\n\
                일련번호와 응답 원문은 출력하거나 저장하지 않습니다.\r\n\
                페어링, 버튼 동작, 음량과 키보드 조명은 변경하지 않습니다.\r\n\r\n\
                Logi Options+를 종료한 상태에서 등록 정보를 조회할까요?"),
            w!("Glance · Logi Bolt 2/2 · 등록 정보 조회"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_mouse_get() -> bool {
    let prompt: Vec<u16> = format!(
        "마우스를 살짝 움직여 깨운 뒤 진행하세요.\r\n\r\n\
        Logi Bolt 수신기에 등록 정보를 최대 6회 조회합니다.\r\n\
        MX Master 3S 후보 한 대만 확인되면 마우스에 최대 {}회 요청을 보내\r\n\
        현재 연결, 배터리와 세 버튼의 지원 정보·현재 설정을 읽습니다.\r\n\r\n\
        버튼을 누르거나 충전 케이블을 바꿀 필요가 없습니다.\r\n\
        페어링, 버튼 동작, 음량과 조명은 변경하지 않습니다.\r\n\r\n\
        Logi Options+를 종료한 상태에서 조회할까요?",
        crate::mx_probe::MAX_REQUESTS,
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: terminated message kept live for this synchronous call.
    unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            w!("Glance · Logi Bolt 2/2 · MX 연결과 배터리·버튼 조회"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_mouse_buttons() -> bool {
    let prompt: Vec<u16> = format!(
        "Logi Options+를 종료하고 마우스를 살짝 움직여 깨워 주세요.\r\n\
        모든 버튼을 놓은 상태에서 시작하세요.\r\n\r\n\
        수신기에 최대 6회, 마우스에 최대 {}회 연결 및 정보 조회 요청을 보냅니다.\r\n\
        세 버튼의 입력 보고가 이미 켜진 경우에만 {}초간 신호를 확인합니다.\r\n\
        안내창이 뜬 뒤에만 뒤로 → 앞으로 → 엄지 받침을 한 번씩 눌렀다 떼세요.\r\n\r\n\
        Glance는 버튼을 재지정하거나 음량 조절, Win+D를 실행하지 않습니다.\r\n\
        기존 버튼 동작이 실행될 수 있으니 중요한 작업은 먼저 저장하세요.\r\n\r\n\
        버튼 신호 확인을 시작할까요?",
        crate::mx_probe::MAX_REQUESTS,
        super::mouse_guide::SECONDS,
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: prompt lives for this synchronous call. Only Yes authorizes
    // the reads and the single foreground observation window.
    unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            w!("Glance · Logi Bolt 2/2 · MX 버튼 신호 확인"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_mx_temp() -> bool {
    let prompt: Vec<u16> = format!(
        "Logi Options+를 종료하고 마우스 버튼을 모두 놓으세요.\r\n\
        시험이 끝날 때까지 Bolt 수신기(C548)는 꽂아 두고\r\n\
        MX Master 3S(B034)는 전원을 켜 둔 채 채널을 유지하세요.\r\n\r\n\
        뒤로·앞으로·엄지 받침 세 버튼만 잠시 Glance로 신호를 보냅니다.\r\n\
        그동안 원래 버튼 동작이 멈출 수 있습니다. 시험 후 복귀를 확인합니다.\r\n\
        버튼 연결 대상, 영구 설정, 포인터 이동 보고와 휠 설정은 바꾸지 않습니다.\r\n\
        Glance는 음량을 조절하거나 Windows에 키 입력을 보내지 않습니다.\r\n\r\n\
        자동 확인이 끝나고 안내창이 뜨면 {}초 안에 뒤로 → 앞으로 → 엄지 받침\r\n\
        순으로 한 번씩 눌렀다 떼세요. Esc로 중단할 수 있습니다.\r\n\
        복귀 경고가 뜨면 Glance 종료 후 마우스를 끄고 5초 뒤 다시 켜세요.\r\n\r\n\
        세 버튼의 신호를 임시로 전환하고 복귀를 시험할까요?",
        super::mouse_guide::SECONDS,
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: live, terminated text. Only an explicit Yes permits temporary
    // button changes. No and dialog creation failures both cancel the trial.
    unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            w!("Glance · MX Master 3S 버튼 임시 전환과 복귀"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn mx_temp_warning() {
    // SAFETY: static NUL-terminated strings. Restoration requires no action
    // on the keyboard, its USB connection or the Bolt receiver.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "마우스 버튼이 원래 상태로 돌아왔는지 확인하지 못했습니다.\r\n\
                일부 버튼이 평소처럼 작동하지 않을 수 있습니다.\r\n\r\n\
                이 창을 닫고 Glance가 종료되거나 연결 대기 상태가 될 때까지 기다리세요.\r\n\
                Bolt 수신기는 꽂아 두고 마우스 바닥 전원 스위치만 끄세요.\r\n\
                5초 뒤 다시 켜고 포인터와 버튼 동작을 확인하세요.\r\n\r\n\
                키보드용 Glance-Recover.cmd는 실행하지 마세요."
            ),
            w!("Glance · MX Master 3S 버튼 복귀 확인 필요"),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

pub(super) fn confirm_mouse_actions() -> bool {
    let prompt: Vec<u16> = format!(
        "작업을 저장하고 미디어 재생을 멈춘 뒤 Logi Options+를 종료하세요.\r\n\
        수신기 최대 6회, 마우스 최대 {}회 조회 후 기존 버튼 설정을 확인합니다.\r\n\
        마우스를 재설정하지 않으므로 기존 버튼 동작도 실행될 수 있습니다.\r\n\r\n\
        안내창이 뜨면 {}초 안에 한 번씩 짧게 눌렀다 떼세요.\r\n\
        1. 뒤로 → Windows 음량이 1~2 내려갑니다. 화면 하단 막대를 보세요.\r\n\
        시작 음량이 0이면 시험이 중단됩니다.\r\n\
        2. 앞으로 → 출력 장치, 음소거와 낮춘 음량이 그대로면 원래 값으로 돌립니다.\r\n\
        3. 엄지 받침 → Windows 셸의 바탕화면 보기를 실행합니다.\r\n\
        4. 바탕화면이 보이면 1초 후 엄지 받침 → 창을 복원합니다.\r\n\
        Glance는 이 시험에서 키보드 입력을 보내지 않습니다.\r\n\r\n\
        중단 시 낮아진 음량은 직접 조절하고 바탕화면이 남으면 Win+D를 누르세요.\r\n\
        실제로 Windows 음량과 창을 제어하는 시험을 시작할까요?",
        crate::mx_probe::MAX_REQUESTS,
        crate::mx_actions::SECONDS,
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: prompt lives through the synchronous dialog. Only an explicit
    // Yes authorizes this one trial, including the Windows actions.
    unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            w!("Glance · Logi Bolt 2/2 · MX 음량과 바탕화면 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_mouse_repeat() -> bool {
    let prompt: Vec<u16> = format!(
        "작업을 저장하고 미디어 재생을 멈춘 뒤 Logi Options+를 종료하세요.\r\n\
        Bolt C548 수신기 최대 6회, 마우스 최대 {}회로 버튼 설정과 가로 휠 기능 번호를 조회합니다.\r\n\
        Glance는 마우스 설정을 바꾸거나 Win+D를 보내지 않습니다.\r\n\
        기존 버튼 동작이 실행될 수 있습니다. 시작 음량이 2 미만이면 시험을 건너뜁니다.\r\n\r\n\
        {}초 안내창이 뜨면 다른 키나 버튼을 누르거나 음량을 따로 바꾸지 마세요.\r\n\
        1. 뒤로(손목 쪽)를 약 1초간 누른 뒤 떼세요. 음량이 최대 6 내려갑니다(최저 0).\r\n\
        2. ‘앞으로’ 안내가 나오면 앞으로(손끝 쪽)를 약 1초간 누른 뒤 떼세요.\r\n\
        시작 음량까지만 올립니다. 한 번 누를 때 최대 3단계까지 조절합니다.\r\n\
        누르는 즉시 한 번, 350ms 뒤부터 95ms 간격으로 반복합니다.\r\n\r\n\
        중단 후 음량이 낮아진 채라면 직접 원래 값으로 맞추세요.\r\n\
        실제 Windows 전체 음량을 조절하는 반복 시험을 시작할까요?",
        crate::mx_probe::MAX_REQUESTS,
        crate::mx_repeat::SECONDS,
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: prompt lives through the synchronous dialog. Consent applies
    // only to the bounded repeat trial and its receiver and mouse reads.
    unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            w!("Glance · Logi Bolt 2/2 · MX 음량 반복 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_mouse_input() -> bool {
    let prompt: Vec<u16> = format!(
        "작업을 저장하고 Logi Options+를 종료하세요.\r\n\
        Bolt C548 수신기에 최대 6회, 마우스에 최대 {}회 조회 요청을 보냅니다.\r\n\
        버튼 설정과 가로 휠 기능 번호(2150)를 확인합니다.\r\n\
        Glance는 마우스 설정과 음량을 바꾸거나 Win+D를 보내지 않습니다.\r\n\r\n\
        안내창이 뜨면 포인터를 창 가운데에 두고 {}초 안에 진행하세요.\r\n\
        1. 엄지 가로 휠과 위쪽 세로 휠을 각각 양방향으로 돌리세요.\r\n\
        2. 왼쪽, 오른쪽, 가운데(세로 휠) 버튼을 한 번씩 클릭하세요.\r\n\
        3. 뒤로(손목 쪽), 앞으로(손끝 쪽) 순서로 한 번씩 짧게 누르세요.\r\n\
        엄지 받침을 누르거나 다른 마우스·터치패드를 사용하지 마세요.\r\n\r\n\
        안내창과 수신기에 들어오는 입력을 확인할까요?",
        crate::mx_probe::MAX_REQUESTS,
        crate::mx_input::SECONDS,
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: the NUL-terminated prompt stays live until MessageBoxW returns.
    unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            w!("Glance · Logi Bolt 2/2 · MX 기본 입력 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_mouse_wheel() -> bool {
    let prompt: Vec<u16> = format!(
        "작업을 저장하고 Logi Options+를 종료하세요.\r\n\
        수신기 최대 6회, 마우스 최대 {}회 조회로 가로 휠의 해상도와 현재 보고 모드를 확인합니다.\r\n\
        마우스 설정을 변경하지 않고 다른 창으로 입력을 보내지 않습니다.\r\n\r\n\
        {}초 동안 안내창 가운데에 포인터를 두고 엄지 가로 휠만 천천히 양방향으로 돌리세요.\r\n\
        Windows 기본 입력 또는 HID++ 회전량으로 안내창의 숫자 띠가 움직입니다.\r\n\
        클릭이나 다른 휠 조작은 필요 없습니다. Esc로 중단할 수 있습니다.\r\n\r\n\
        가로 휠 시험을 시작할까요?",
        crate::mx_probe::MAX_REQUESTS,
        crate::mx_wheel::SECONDS,
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: The terminated buffer lives through the modal prompt.
    unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            w!("Glance · Logi Bolt 2/2 · MX 가로 휠 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_mouse_scroll() -> bool {
    let prompt: Vec<u16> = format!(
        "작업을 저장하고 민감한 창과 Logi Options+를 닫으세요.\r\n\
        수신기 최대 6회, 마우스 최대 {}회 조회 후 가로 휠이 앞서 확인한\r\n\
        HID++ 전용 모드(2150 Diverted)일 때만 시험합니다.\r\n\r\n\
        기본 브라우저의 새 탭에서 로컬 임시 HTML 파일을 엽니다.\r\n\
        엄지 휠을 돌리면 Glance가 Windows에 실제 가로 스크롤 입력을 보냅니다(SendInput).\r\n\
        좌우 1회씩만 보내며 장치 설정과 음량은 바꾸지 않습니다.\r\n\r\n\
        탭이 열리는 시간까지 최대 {}초입니다. 포인터를 표 가운데에 두세요.\r\n\
        한쪽 표시가 초록색이 될 때까지 엄지 휠을 천천히 돌린 뒤 반대로 돌리세요.\r\n\
        양쪽 표시가 켜지면 손을 떼고 탭을 그대로 두세요. Esc로 중단할 수 있습니다.\r\n\
        종료 시 Glance가 임시 파일을 삭제합니다. 결과는 콘솔에서 확인하고 탭은 직접 닫으세요.\r\n\r\n\
        브라우저 가로 스크롤 시험을 시작할까요?",
        crate::mx_probe::MAX_REQUESTS,
        crate::mx_scroll::SECONDS,
    )
    .encode_utf16()
    .chain([0])
    .collect();
    // SAFETY: the prompt remains live during this default-No modal dialog.
    unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            w!("Glance · Logi Bolt 2/2 · MX 브라우저 가로 스크롤 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_status() -> bool {
    // SAFETY: constant, terminated UTF-16 strings, no device handles held.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "MX Master 3S를 깨우고 iCUE와 Logi Options+를 종료하세요.\r\n\
                마우스 충전 케이블은 그대로 두세요.\r\n\
                기존 키보드 입력·프로필이 정상이고 복구 파일 Glance-Recover.cmd가\r\n\
                있는 폴더가 열려 있을 때만 진행하세요.\r\n\r\n\
                CPU·RAM·GPU를 약 3초 동안 측정합니다. Bolt C548에 6회,\r\n\
                마우스 B034에 4회까지 조회하고 마우스 설정은 바꾸지 않습니다.\r\n\r\n\
                K100 1B7C를 약 15초 동안 소프트웨어 모드로 전환합니다.\r\n\
                시작 시점의 상태와 충전 점멸·감광·소등 예시를 표시한 뒤\r\n\
                하드웨어 모드로 복귀합니다. 프로필에 저장하지 않습니다.\r\n\r\n\
                키를 누르거나 창을 바꾸지 말고 조명만 봐 주세요.\r\n\
                안내 중에는 Esc로 중단할 수 있습니다. 터미널을 닫거나\r\n\
                USB를 분리하지 마세요. 시작할까요?"
            ),
            w!("Glance · K100 + MX 상태 조명 일괄 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_live() -> bool {
    // SAFETY: only fixed NUL-terminated UTF-16 text. Default to No.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!("iCUE와 Logi Options+를 종료하고 마우스를 깨워 주세요.\r\n\
                키보드 입력과 기존 프로필이 정상이고 복구 파일 Glance-Recover.cmd가\r\n\
                있는 폴더가 열려 있을 때만 진행하세요.\r\n\r\n\
                Bolt C548은 최대 6회, MX Master 3S는 최대 4회 조회합니다.\r\n\
                CPU·RAM·GPU는 약 3초마다 읽습니다. K100 1B7C에서 최대 35초간\r\n\
                소프트웨어 모드로 조명을 표시하고 하드웨어 모드로 복귀합니다.\r\n\r\n\
                안내에 따라 Caps Lock을 두 번에 나누어 누른 뒤 손을 떼세요.\r\n\
                조명이 꺼지고 안내가 뜨면 마우스를 살짝 움직이세요.\r\n\
                잠금 키 상태와 마지막 입력 시각만 확인합니다. 중단하면 바뀐\r\n\
                잠금 키는 직접 원래대로 돌려 주세요. 입력을 대신 보내지 않습니다.\r\n\r\n\
                안내 중 Esc로 중단할 수 있습니다. USB를 분리하거나 터미널을 닫지\r\n\
                마세요. 지금 시작할까요?"),
            w!("Glance · K100 + MX 실시간 조명 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_focus() -> bool {
    // SAFETY: static NUL-terminated text, explicit consent with No as default.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "iCUE를 종료하고 원래 입력과 조명이 정상인지 확인하세요.\r\n\
                Glance-Recover.cmd가 있는 폴더와 터미널은 열어 두세요.\r\n\r\n\
                기본 브라우저의 로컬 페이지에서 현재 표시를 선택하세요. 기본 화면의\r\n\
                작업 표시줄에서 날개셋 한/A 표시 위에 마우스를 놓고 클릭 없이 Enter를\r\n\
                누르세요. 전체 화면이나 작업 표시줄 자동 숨김 상태에서는 중단하세요.\r\n\r\n\
                지정한 작은 아이콘과 접근성 표시를 메모리에서만 비교합니다. 변경\r\n\
                알림과 마지막 입력 시각을 참고합니다. 입력 내용은 읽지 않고 이미지와\r\n\
                좌표를 저장하거나 전송하지 않습니다. 한글과 영문만 사용해야 합니다.\r\n\r\n\
                첫 조명이 켜지면 한/영을 누르고, 색이 바뀌면 한 번 더 누르세요.\r\n\
                처음 색으로 돌아오면 Enter로 끝냅니다. 최대 50초이며 Esc로 중단할 수\r\n\
                있습니다. K100 1B7C 조명 시험 후 하드웨어 모드로 복귀합니다.\r\n\r\n\
                지금 시작할까요?"
            ),
            w!("Glance · K100 브라우저 한영 시험 · 조명 반응"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_keys() -> bool {
    // SAFETY: static UTF-16. Default No, before acquiring the keyboard.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "K100 1B7C를 최대 55초간 소프트웨어 모드로 바꾼 후 복귀합니다.\r\n\
                기존 G키에 위험한 매크로가 있으면 진행하지 마세요.\r\n\r\n\
                G1과 G2는 이미 열린 ChatGPT와 Windows Terminal 창이 하나씩 있을 때\r\n\
                해당 창으로 전환합니다. 전환되면 Glance 안내창 안을 다시 클릭하세요.\r\n\
                새 앱 실행이나 터미널 입력은 없습니다. G3~G5와 다이얼 가운데는\r\n\
                동작 이름만 확인합니다. G6는 Crown 미리보기입니다.\r\n\r\n\
                포인터를 안내창 안에 두세요. 왼쪽 다이얼을 양방향으로 돌리면\r\n\
                Windows 세로 스크롤을 위아래 한 번씩 보냅니다. 오른쪽 롤러는\r\n\
                사용하지 마세요. 안내창에서 Esc로 중단할 수 있습니다.\r\n\r\n\
                iCUE를 닫고 기존 입력과 복구 파일을 확인했다면 시작할까요?"
            ),
            w!("Glance · K100 G키와 왼쪽 다이얼"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_apps() -> bool {
    // SAFETY: fixed text and default No before package discovery or HID.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "K100 1B7C에서 G1·G2·G6을 확인합니다. G키에 위험한 매크로가 있으면\r\n\
                시작하지 마세요. iCUE를 닫고 기존 입력과 복구 파일을 확인하세요.\r\n\r\n\
                G1은 ChatGPT 데스크톱 창을 전환합니다. 창이 없으면 설치된 앱을\r\n\
                한 번 실행합니다. 브라우저 탭과 대화 내용은 확인하지 않습니다.\r\n\
                G2는 Windows Terminal 기본 프로필로 새 창을 하나 요청합니다.\r\n\
                관리자 확인창이 뜨면 직접 확인하세요. Glance는 명령을 전달하지 않습니다.\r\n\r\n\
                G6은 바탕 화면이나 시작 메뉴에 설치된 Crown PWA를 찾습니다.\r\n\
                확인된 브라우저의 앱 ID로만 실행합니다.\r\n\r\n\
                창이 바뀔 때마다 Glance 안내창 안을 클릭하세요. 시작한 앱과 창은\r\n\
                그대로 둡니다. SSH 접속과 키 입력 전송은 없습니다.\r\n\
                최대 55초 후 키보드를 복구합니다. 안내창에서 Esc로 중단할 수 있습니다.\r\n\r\n\
                지금 G1·G2·G6을 시험할까요?"
            ),
            w!("Glance · G1·G2·G6 앱 전환 및 실행"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_shortcuts() -> bool {
    // SAFETY: default-No prompt before acquiring any HID handles.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!("K100 1B7C에서 실제 Windows 단축키를 한 번씩 보냅니다.\r\n\
                iCUE를 닫고 기존 입력과 복구 파일을 확인하세요. G키에 위험한 매크로가\r\n\
                있거나 화면이 공유 중이면 시작하지 마세요.\r\n\r\n\
                G3 영역 캡처와 G4 클립보드 기록은 선택 없이 Esc로 닫으세요.\r\n\
                기록 내용이 화면에 보일 수 있습니다.\r\n\
                G5 음성 입력은 마이크와 온라인 음성 인식을 사용할 수 있습니다.\r\n\
                말하거나 설정을 켜지 말고 패널을 닫으세요. 입력란 안내만 뜰 수도 있습니다.\r\n\
                왼쪽 다이얼 가운데는 미디어 재생 또는 일시정지입니다. 음량을 확인하세요.\r\n\r\n\
                조작할 때마다 패널을 닫고 Glance 창 안을 클릭하세요.\r\n\
                원하지 않는 항목은 누르지 말고 안내창에서 Enter로 끝내세요.\r\n\
                최대 55초입니다. 안내창의 닫기 버튼으로 중단할 수 있습니다.\r\n\r\n\
                지금 단축키와 미디어 키를 시험할까요?"),
            w!("Glance · Windows 단축키와 미디어 키 확인"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_terminal() -> bool {
    // SAFETY: static strings and a default-No prompt before HID access.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "K100 1B7C와 Windows Terminal의 전경 전환을 최대 55초간 확인합니다.\r\n\
                iCUE를 닫고 기존 입력과 복구 파일을 확인하세요. G키에 위험한 매크로가\r\n\
                있으면 진행하지 마세요. 원격 세션이나 작업 중인 셸은 쓰지 마세요.\r\n\r\n\
                안내에 따라 로컬 Windows Terminal을 클릭하세요. 이 시험을 시작한\r\n\
                실행기 창도 됩니다. 안내창에 Windows Terminal 확인 표시가 나오면\r\n\
                거기서 G1~G6만 한 번씩 눌렀다 놓으세요. Enter는 누르지 마세요.\r\n\
                그다음 Glance 안내창 안을 클릭하고 G1을 한 번 더 누르세요.\r\n\r\n\
                Glance는 앱, 명령, 복사, 키 입력을 실행하지 않습니다. 창 제목이나\r\n\
                셸 내용은 읽지 않습니다. 키보드 모드는 잠시 바뀌었다가 복귀합니다.\r\n\
                중단하려면 Glance 안내창에서 Esc를 누르세요.\r\n\r\n\
                지금 터미널 프로필을 시험할까요?"
            ),
            w!("Glance · 터미널 프로필 확인"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_pane() -> bool {
    // SAFETY: static, terminated strings. No UIA or device access before Yes.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "Windows Terminal 창 하나에 빈 로컬 탭 두 개를 준비하세요.\r\n\
                새 창이나 분할 없이 같은 창 위쪽의 탭만 바꾸세요.\r\n\r\n\
                A 탭 → 같은 창의 B 탭 → 처음 A 탭\r\n\
                A와 B는 구분용입니다. 탭 이름은 그대로 두세요.\r\n\
                매번 탭 선택 → 본문 빈 곳 한 번 클릭 → Glance ‘현재 탭 확인’\r\n\
                키보드 입력은 필요 없어요.\r\n\r\n\
                확인을 누를 때만 해당 창과 내부 UI의 구조·포커스·탭 선택을 확인합니다.\r\n\
                창·탭 제목, 입력 내용, 클립보드는 읽지 않습니다.\r\n\
                SSH 접속과 키보드 제어도 없습니다.\r\n\r\n\
                최대 90초 동안 진행할까요?"
            ),
            w!("Glance · Windows Terminal 탭 구분 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_tray() -> bool {
    // SAFETY: static strings and default No before opening either device.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "iCUE를 종료하고 Glance-Recover.cmd와 실행 창을 열어 두세요.\r\n\
                이 시험은 K100의 G1에만 파란 조명을 켭니다. 키는 누르지 마세요.\r\n\r\n\
                작업 표시줄 오른쪽의 Glance G 아이콘을 클릭하세요.\r\n\
                안 보이면 숨겨진 아이콘(∧)을 열어 보세요.\r\n\r\n\
                1. 일시 중지 → 원래 조명 확인\r\n\
                2. 재개 → G1 파랑 확인\r\n\
                3. 종료 → 원래 조명 확인\r\n\r\n\
                최대 90초 후 복귀합니다. 터미널 실행, SSH 접속, 자동 시작 등록은 없습니다.\r\n\
                지금 시작할까요?"
            ),
            w!("Glance · 트레이와 K100 제어 반환"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_instance() -> bool {
    // SAFETY: fixed strings, default No before the listener or helpers start.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "Glance를 다시 실행했을 때 설정 창이 하나만 열리는지 확인합니다.\r\n\r\n\
                같은 Glance 실행 파일을 두 번 더 실행해 설정 창 열기만 요청합니다.\r\n\
                첫 요청으로 읽기 전용 설정 창이 열리고, 두 번째 요청으로 같은 창을 표시합니다.\r\n\
                설정 창은 확인 후 약 3초 뒤에 자동으로 닫힙니다.\r\n\r\n\
                설정 파일, 키보드, 마우스와 자동 시작은 변경하지 않습니다.\r\n\
                터미널을 열어 두세요. 추가 조작은 필요 없습니다.\r\n\r\n\
                지금 시작할까요?"
            ),
            w!("Glance · 중복 실행 확인"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_settings_cycle() -> bool {
    // SAFETY: fixed strings, default No before any trial window or helper starts.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!("시험용 설정 창을 자동으로 20회 열고 닫습니다.\r\n\
                매번 창 안에서만 밝기 값을 바꾸고 같은 Glance 실행 파일을 한 번 더 실행합니다.\r\n\
                같은 창이 다시 표시되고 저장하지 않은 값이 유지되는지 확인합니다.\r\n\r\n\
                설정은 메모리에서만 바뀌며 파일에 저장하지 않습니다.\r\n\
                실제 장치를 제어하거나 키보드·마우스 입력을 보내지 않습니다.\r\n\
                자동 시작도 등록하지 않습니다.\r\n\r\n\
                보통 10~30초, 최대 90초가 걸립니다. 터미널을 열어 두세요.\r\n\
                중단하려면 설정 창을 닫거나 트레이 G 메뉴에서 종료를 선택하세요.\r\n\r\n\
                지금 시작할까요?"),
            w!("Glance · 설정 창 20회 반복 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_settings() -> bool {
    // SAFETY: fixed strings, default No before accessing the preview file.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "시험용 설정을 저장하고 취소한 내용이 남지 않는지 확인합니다.\r\n\
                실제 조명, 마우스, G키 동작과 시작 프로그램은 바뀌지 않습니다.\r\n\r\n\
                1. 전체 밝기를 다른 값으로 바꾸고 저장하세요.\r\n\
                2. 시계 옆 파란 G → 설정 열기에서 저장한 값을 확인하세요.\r\n\
                3. 다시 다른 값으로 바꾸고 취소한 뒤 파란 G → 종료를 누르세요.\r\n\r\n\
                저장 위치는 %LOCALAPPDATA%\\Glance\\Tests\\settings-preview.toml입니다.\r\n\
                최대 5분 동안 진행합니다. 시작할까요?"
            ),
            w!("Glance · 설정 저장과 취소"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_apply() -> bool {
    // SAFETY: fixed, NUL-terminated strings. Only an explicit Yes opts in.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "iCUE를 종료하고 실행 창과 Glance-Recover.cmd가 있는 폴더를\r\n\
                열어 두세요. 기존 키보드 입력과 프로필이 정상일 때만 진행하세요.\r\n\r\n\
                앞서 저장한 시험 설정을 읽고 CPU·RAM·GPU를 약 3초간 측정합니다.\r\n\
                K100 1B7C를 소프트웨어 모드로 전환해 15초 동안 조명을 표시한 뒤\r\n\
                하드웨어 모드로 돌아갑니다. 설정 파일과 프로필은 바꾸지 않습니다.\r\n\r\n\
                한글과 영문 조명 예시가 자동으로 바뀝니다. 유휴 조명이 켜져 있으면\r\n\
                감광과 소등 후 처음 밝기로 돌아오는 과정도 보여 줍니다.\r\n\r\n\
                안내 창을 앞에 두고 조명만 지켜보세요. 키를 누를 필요는 없습니다.\r\n\
                중단하려면 Esc를 누르세요. 실행 창을 닫거나 USB를 분리하지 마세요.\r\n\
                지금 시작할까요?"
            ),
            w!("Glance · K100 저장 밝기 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_tune() -> bool {
    // SAFETY: fixed strings and default No before opening the keyboard.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "iCUE를 종료하고 기존 키보드 입력과 프로필이 정상인지 확인하세요.\r\n\
                실행 창과 Glance-Recover.cmd가 있는 폴더를 열어 두세요.\r\n\
                시험 중에는 USB를 분리하지 마세요.\r\n\r\n\
                K100 RGB OPX(1B1C:1B7C)에 한글 예시 조명을 켭니다.\r\n\
                1. 자동으로 열린 설정 창에서 전체 밝기를 바꾸세요. 예시 80% → 30%\r\n\
                2. 저장을 누르고 키보드 밝기가 바로 바뀌는지 확인하세요.\r\n\
                3. 시계 옆 파란 G에서 종료를 누르세요. 안 보이면 ∧를 눌러 보세요.\r\n\r\n\
                취소나 Esc는 설정 창만 닫습니다. 종료하거나 3분이 지나면\r\n\
                키보드를 하드웨어 모드로 돌려놓습니다.\r\n\r\n\
                시험용 설정 파일에만 저장합니다. 입력기와 MX 설정은 바꾸지 않습니다.\r\n\
                G키 동작, SSH 접속, 자동 시작 등록은 없습니다. 지금 시작할까요?"
            ),
            w!("Glance · K100 밝기 조절 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_desk() -> bool {
    // SAFETY: fixed strings, default No before opening either device.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!("iCUE와 Logi Options+를 종료한 상태에서 진행하세요.\r\n\
                실행 창과 Glance-Recover.cmd가 있는 폴더를 열어 두세요.\r\n\
                K100과 Bolt 수신기를 분리하지 마세요.\r\n\r\n\
                약 3초간 준비한 뒤 K100(1B1C:1B7C)에 저장한 시험 밝기로\r\n\
                한글 예시 조명을 켭니다. 실제 한영 전환은 감지하지 않습니다.\r\n\
                F키는 CPU·RAM·GPU 사용량을, 숫자패드는 MX Master 3S의\r\n\
                잔량 단계를 표시합니다. Bolt(C548)로 잔량을 조회하고 충전\r\n\
                알림이 오면 숫자패드가 녹색으로 깜박입니다.\r\n\r\n\
                조작은 필요 없습니다. 원하면 마우스 충전 케이블만 한 번\r\n\
                연결했다 빼고 숫자패드가 바뀌는지 살펴보세요.\r\n\
                시계 옆 파란 G에서 설정 열기·일시 중지·재개·종료가 가능합니다.\r\n\
                저장하면 시험 파일만 바뀝니다.\r\n\r\n\
                키 입력이나 버튼 재지정, SSH 접속과 자동 시작 등록은 없습니다.\r\n\
                45초 후 K100은 하드웨어 모드로 돌아갑니다. 시작할까요?"),
            w!("Glance · K100과 MX Master 3S 상태 표시"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_mix() -> bool {
    // SAFETY: fixed strings, default No before any device or volume change.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "iCUE와 Logi Options+를 종료하고 Windows 음량을 2 이상으로 맞추세요.\r\n\
                실행 창과 Glance-Recover.cmd가 있는 폴더는 열어 두세요.\r\n\r\n\
                K100(1B7C)에 한글 예시 조명이 켜지면 시작하세요.\r\n\
                F키는 CPU·RAM·GPU 사용량을, 숫자패드는 MX 배터리 잔량을 표시합니다.\r\n\r\n\
                1. MX 뒤로(손목 쪽)를 짧게 한 번 눌렀다 떼세요. 음량이 1~2 내려갑니다.\r\n\
                2. 주 모니터 하단에 음량 막대가 보이면 앞으로(손끝 쪽)를 짧게 한 번\r\n\
                눌렀다 떼세요. 출력 장치·음소거·음량이 그대로면 원래 음량으로 돌아갑니다.\r\n\r\n\
                다른 버튼과 음량, 케이블은 그대로 두세요. 길게 눌러도 반복되지 않습니다.\r\n\
                마우스 설정을 바꾸거나 단축키를 보내지 않습니다.\r\n\
                확인이 끝나거나 45초가 지나면 K100을 하드웨어 모드로 돌리고 종료합니다.\r\n\
                중단하려면 시계 옆 파란 G에서 종료하세요. 필요하면 음량을 직접 복원하세요.\r\n\r\n\
                조명과 실제 Windows 음량 조절을 함께 시험할까요?"
            ),
            w!("Glance · K100과 Bolt MX Master 3S 조명·음량 시험"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_pilot() -> bool {
    // SAFETY: static, terminated UTF-16. Only an explicit Yes authorizes
    // temporary device control and real Windows actions in this session.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "최대 2분 동안 K100과 MX를 함께 사용하며 밝기를 한 번 바꿉니다.\r\n\
                iCUE, G HUB와 Logi Options+를 종료하고 키와 버튼을 놓으세요.\r\n\
                터미널을 열어 두고 장치 연결과 채널을 유지하세요.\r\n\r\n\
                1. K100 조명이 켜지면 시계 옆 G 우클릭 → 밝기 조절을 선택하세요.\r\n\
                2. 현재와 다른 30% 또는 80%를 누르고 적용을 클릭하세요.\r\n\
                3. 밝기 변화를 확인하고 5초 뒤 G 우클릭 → 종료를 선택하세요.\r\n\
                밝기는 이번 실행에만 적용합니다. 일시 중지·마우스 버튼 시험은 필요 없습니다.\r\n\r\n\
                K100 RGB OPX(1B1C:1B7C)에 한글 예시, CPU·RAM·GPU와 MX 잔량을 표시합니다.\r\n\
                Bolt(C548) MX Master 3S(B034)의 세 버튼만 임시 전환합니다.\r\n\
                뒤로·앞으로는 실제 음량을 조절하고 엄지 받침은 바탕 화면을 전환합니다.\r\n\
                바뀐 음량과 창 상태는 남을 수 있습니다. 휠은 기본 모드로 둡니다.\r\n\
                일시 중지나 종료 시 장치를 반환하며 재개 시 다시 확인하고 제어합니다.\r\n\r\n\
                키 입력을 보내지 않으며 설정 저장이나 자동 시작 등록은 없습니다.\r\n\
                CPU·메모리와 시험 결과를 실행 폴더의 Glance-Pilot.txt에 덮어씁니다.\r\n\
                복귀 경고가 뜨면 종료 후 해당 장치만 복구하세요.\r\n\
                • 키보드 경고 시 Glance-Recover.cmd 실행\r\n\
                • 마우스 경고 시 바닥 전원 스위치를 끄고 5초 뒤 다시 켜기\r\n\r\n\
                이 조건으로 시작할까요?"
            ),
            w!("Glance · K100과 MX 사용 중 밝기 조절"),
            CONFIRM,
        ) == IDYES
    }
}

pub(super) fn confirm_stability() -> bool {
    // SAFETY: terminated static strings. Only an explicit Yes authorizes the batch.
    unsafe {
        MessageBoxW(
            null_mut(),
            w!(
                "K100과 MX 안정성을 한 번에 확인합니다. 약 14분, 최대 18분입니다.\r\n\
                iCUE, G HUB, Logi Options+를 종료하고 작업을 저장하세요.\r\n\
                터미널과 장치 연결을 유지하세요. 잠금·절전·USB 분리는 하지 마세요.\r\n\
                측정 중에만 Windows에 자동 절전 연기를 요청합니다.\r\n\r\n\
                자동 시작 등록·조회·해제를 현재 사용자 레지스트리의 격리된 트랜잭션에서\r\n\
                검사하고 되돌립니다. 로그인 등록은 남기지 않습니다.\r\n\
                동일한 Glance를 한 번 더 실행해 중복 실행 차단을 확인합니다.\r\n\r\n\
                K100 RGB OPX(1B7C) 조명과 Bolt(C548) MX Master 3S(B034) 버튼을\r\n\
                임시 제어하고 반환한 뒤 다시 연결하는 과정을 10회 반복합니다.\r\n\
                처음에는 조명이 여러 번 바뀝니다. 뒤로·앞으로·엄지 받침은 제어 중에\r\n\
                평소 기능이 멈춥니다. 음량·바탕 화면·휠 변경이나 키 입력 전송은 없습니다.\r\n\r\n\
                마지막 연결에서 2분 대기 후 CPU·메모리·핸들을 10분간 측정합니다.\r\n\
                추가 조작은 없습니다. 중단하려면 시계 옆 G 메뉴에서 종료하세요.\r\n\
                결과는 실행 폴더의 Glance-Stability.txt에 덮어씁니다.\r\n\
                복귀 경고가 뜨면 종료 후 해당 장치만 복구하세요.\r\n\
                • 키보드 경고 시 Glance-Recover.cmd 실행\r\n\
                • 마우스 경고 시 바닥 전원 스위치를 끄고 5초 뒤 다시 켜기\r\n\r\n\
                이 조건으로 시작할까요?"
            ),
            w!("Glance · K100과 MX 자동 안정성 시험"),
            CONFIRM,
        ) == IDYES
    }
}
