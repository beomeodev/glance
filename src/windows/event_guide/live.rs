//! Shared by the foreground window and the owner of the K100 command handle.
//! Only the latest three toggle bits and the presentation phase cross threads.
use crate::{lights::Locks, live_trial::Stage};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    mpsc::{Receiver, SyncSender, sync_channel},
};

pub(super) struct Shared {
    locks: AtomicU8,
    stage: AtomicU8,
    changed: SyncSender<()>,
}

const UNKNOWN: u8 = u8::MAX;

fn encode(locks: Locks) -> u8 {
    match (locks.caps, locks.num, locks.scroll) {
        (Some(caps), Some(num), Some(scroll)) => {
            u8::from(caps) | (u8::from(num) << 1) | (u8::from(scroll) << 2)
        }
        _ => UNKNOWN,
    }
}

impl Shared {
    pub(super) fn new() -> (Self, Receiver<()>) {
        let (changed, receive) = sync_channel(1);
        (
            Self {
                locks: AtomicU8::new(UNKNOWN),
                stage: AtomicU8::new(Stage::Flip as u8),
                changed,
            },
            receive,
        )
    }

    pub(super) fn initial(&self, locks: Locks) {
        self.locks.store(encode(locks), Ordering::Release);
    }

    pub(super) fn update(&self, locks: Locks) {
        let bits = encode(locks);
        if self.locks.swap(bits, Ordering::AcqRel) != bits {
            self.notify();
        }
    }

    pub(super) fn locks(&self) -> Locks {
        match self.locks.load(Ordering::Acquire) {
            UNKNOWN => Locks::default(),
            bits => Locks {
                caps: Some(bits & 1 != 0),
                num: Some(bits & 2 != 0),
                scroll: Some(bits & 4 != 0),
            },
        }
    }

    // A full channel already holds the wakeup. The owner always rereads the
    // current state, even if a second transition happened before the wait.
    pub(super) fn notify(&self) {
        let _ = self.changed.try_send(());
    }

    pub(super) fn change_stage(&self, stage: Stage) -> bool {
        self.stage.swap(stage as u8, Ordering::AcqRel) != stage as u8
    }

    pub(super) fn stage(&self) -> Stage {
        let value = self.stage.load(Ordering::Acquire);
        use Stage::*;
        [Flip, Restore, Idle, Dim, Wake, Done]
            .into_iter()
            .find(|stage| *stage as u8 == value)
            .unwrap_or(Done)
    }
}

pub(super) fn instructions(stage: Stage, remaining: u64) -> String {
    let (title, detail) = match stage {
        Stage::Flip => (
            "1 / 5     Caps Lock 전환",
            "Caps Lock을 한 번만 누르고 떼세요.\r\n\
             켜지면 빨강, 꺼지면 초록으로 바뀝니다.\r\n\
             다음 안내가 뜰 때까지 기다리세요.",
        ),
        Stage::Restore => (
            "2 / 5     잠금 키 원상 복귀",
            "Caps Lock이 처음과 다르면 한 번 더 누르고 떼세요.\r\n\
             이미 돌아왔다면 다시 누르지 마세요.\r\n\
             Num Lock과 Scroll Lock도 바꿨다면 원래대로 맞추세요.",
        ),
        Stage::Idle => (
            "3 / 5     손을 떼고 기다리세요",
            "키보드와 마우스를 그대로 두세요.\r\n\
             마지막 입력 후 4초에 조명이 어두워지고\r\n\
             7초에 꺼집니다.",
        ),
        Stage::Dim => (
            "4 / 5     감광",
            "계속 손을 떼고 조명이 꺼질 때까지 기다리세요.\r\n\
             마우스는 다음 안내가 뜬 뒤 움직이세요.",
        ),
        Stage::Wake => (
            "5 / 5     조명 깨우기",
            "지금 마우스를 살짝 한 번 움직이세요. 클릭하지 마세요.\r\n\
             키보드 조명이 다시 밝아지는지 보세요.",
        ),
        Stage::Done => (
            "조명 복귀 확인",
            "원래 프로필로 돌아갈 때까지 잠시 기다리세요.",
        ),
    };
    format!(
        "{title}     ·     시험 종료까지 최대 {remaining}초\r\n\r\n{detail}\r\n\r\n창을 바꾸지 마세요. Esc를 누르면 중단됩니다."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_toggles_signal_and_a_pending_wake_keeps_the_latest_state() {
        let (shared, rx) = Shared::new();
        assert_eq!(shared.locks().caps, None);
        let base = Locks {
            caps: Some(false),
            num: Some(true),
            scroll: Some(false),
        };
        shared.initial(base);
        shared.update(base);
        assert!(rx.try_recv().is_err());
        shared.update(Locks {
            caps: Some(true),
            ..base
        });
        shared.update(Locks {
            num: Some(false),
            scroll: Some(true),
            ..base
        });
        rx.try_recv().unwrap();
        assert!(rx.try_recv().is_err());
        let now = shared.locks();
        assert_eq!(
            (now.caps, now.num, now.scroll),
            (Some(false), Some(false), Some(true))
        );
        shared.notify();
        rx.try_recv().unwrap();
    }

    #[test]
    fn phases_refresh_immediately_and_fit_the_existing_guide() {
        use Stage::*;
        let (shared, _) = Shared::new();
        assert_eq!(shared.stage(), Flip);
        for stage in [Flip, Restore, Idle, Dim, Wake, Done] {
            let previous = shared.stage();
            assert_eq!(shared.change_stage(stage), previous != stage);
            assert_eq!(shared.stage(), stage);
            assert!(!shared.change_stage(stage));
            let text = instructions(stage, 35);
            assert!(text.lines().count() <= 7);
            assert!(text.contains("최대 35초"));
            assert!(text.contains("Esc"));
        }
        assert!(instructions(Flip, 35).contains("한 번만"));
        assert!(instructions(Restore, 30).contains("이미 돌아왔다면"));
        assert!(instructions(Wake, 5).contains("클릭하지 마세요"));
    }
}
