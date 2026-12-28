//! Focused, same-thread IMM diagnostic. The edit's contents and key events
//! are never read by Glance.
use super::event_guide::Guide;
use crate::{
    ime_trial::{Refresh, Sample, Trace},
    lights::Language,
};
use std::ptr::{null, null_mut};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, AtomicU64, Ordering},
};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_GEN_FAILURE, ERROR_NOT_READY, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT,
            WPARAM,
        },
        Graphics::Gdi::HFONT,
        UI::{
            Input::{
                Ime::{
                    IMN_SETCONVERSIONMODE, IMN_SETOPENSTATUS, ImmGetContext,
                    ImmGetConversionStatus, ImmGetOpenStatus, ImmReleaseContext,
                },
                KeyboardAndMouse::{GetFocus, GetKeyboardLayout, SetFocus},
            },
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    w,
};

const LAYOUT_CHANGED: u32 = WM_APP + 1;
const OPEN_CHANGED: u32 = WM_APP + 2;
const CONVERSION_CHANGED: u32 = WM_APP + 3;
const FALLBACK_MS: u32 = 250;
const STALE_MS: u64 = 1_500;

pub(super) struct ImeGuide {
    guide: Guide,
    observer: Arc<Observer>,
}

impl ImeGuide {
    pub(super) fn start() -> Result<Self, u32> {
        let observer = Arc::new(Observer {
            owner: thread::current(),
            epoch: Instant::now(),
            last_ms: AtomicU64::new(0),
            value: AtomicU8::new(Language::Unknown as u8),
            trace: Mutex::new(Trace::default()),
        });
        let guide = Guide::start_ime(observer.clone())?;
        Ok(Self { guide, observer })
    }

    pub(super) fn begin(&self) -> bool {
        !self.cancelled() && self.guide.begin().is_some()
    }

    pub(super) fn cancelled(&self) -> bool {
        let last = self.observer.last_ms.load(Ordering::Acquire);
        self.guide.cancelled() || self.observer.now_ms().saturating_sub(last) > STALE_MS
    }

    pub(super) fn language(&self) -> Language {
        self.observer.language()
    }

    pub(super) fn trace(&self) -> Trace {
        // The HID owner only takes this lock after mode cleanup.
        *self
            .observer
            .trace
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn wait_ms(&self, ms: u64) {
        // The single HID owner always rechecks state and its absolute deadline.
        // A change just before this call leaves a permit for the next park.
        thread::park_timeout(Duration::from_millis(ms));
    }
}

pub(super) struct Observer {
    owner: Thread,
    epoch: Instant,
    last_ms: AtomicU64,
    value: AtomicU8,
    trace: Mutex<Trace>,
}

impl Observer {
    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    fn language(&self) -> Language {
        match self.value.load(Ordering::Acquire) {
            n if n == Language::Korean as u8 => Language::Korean,
            n if n == Language::English as u8 => Language::English,
            _ => Language::Unknown,
        }
    }

    pub(super) fn wake(&self) {
        self.owner.unpark();
    }
}

pub(super) fn instructions(remaining: u64, language: Language) -> String {
    let status = match language {
        Language::Korean => "한글   ·   파랑 (숫자열과 기호 포함)",
        Language::English => "영문   ·   주황 (A~Z와 스페이스만)",
        Language::Unknown => "미확인   ·   보라",
    };
    format!(
        "{status}      ·      {remaining}초 남음\r\n\r\n\
         한/영 키를 2초 간격으로 두 번 누르세요.\r\n\
         작업 표시줄의 가/A와 키보드 색을 비교하세요.\r\n\
         아래 입력칸은 비워 두세요. 창을 바꾸면 중단됩니다."
    )
}

// Subclass only our standard EDIT. Defer the query until the IME and the
// default procedure have finished processing the notification.
unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    parent: usize,
) -> LRESULT {
    // SAFETY: the subclass is installed and removed on the owning UI thread.
    // The parent receives a wakeup only, never any input or a data pointer.
    unsafe {
        match msg {
            WM_INPUTLANGCHANGE => {
                PostMessageW(parent as HWND, LAYOUT_CHANGED, 0, 0);
            }
            WM_IME_NOTIFY if wp as u32 == IMN_SETOPENSTATUS => {
                PostMessageW(parent as HWND, OPEN_CHANGED, 0, 0);
            }
            WM_IME_NOTIFY if wp as u32 == IMN_SETCONVERSIONMODE => {
                PostMessageW(parent as HWND, CONVERSION_CHANGED, 0, 0);
            }
            WM_KILLFOCUS => PostQuitMessage(0),
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(edit_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

pub(super) struct Edit {
    parent: HWND,
    hwnd: HWND,
    observer: Arc<Observer>,
}

impl Edit {
    pub(super) fn open(
        parent: HWND,
        instance: HINSTANCE,
        font: HFONT,
        observer: Arc<Observer>,
    ) -> Result<Self, u32> {
        // SAFETY: parent owns the child and timer. The shared font outlives
        // both. Never request focus if another foreground window took over.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_CLIENTEDGE,
                w!("EDIT"),
                w!(""),
                WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32,
                26,
                171,
                530,
                34,
                parent,
                2usize as HMENU,
                instance,
                null(),
            );
            if hwnd.is_null() {
                return Err(GetLastError());
            }
            SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
            if SetWindowSubclass(hwnd, Some(edit_proc), 1, parent as usize) == 0
                || SetTimer(parent, 1, FALLBACK_MS, None) == 0
            {
                return Err(ERROR_GEN_FAILURE);
            }
            if GetForegroundWindow() != parent {
                return Err(ERROR_NOT_READY);
            }
            SetFocus(hwnd);
            let edit = Self {
                parent,
                hwnd,
                observer,
            };
            // Publish a real observation before the ready rendezvous. Never
            // prime the lighting with a synthetic Unknown or English frame.
            edit.refresh(WM_NULL).ok_or(ERROR_NOT_READY)?;
            Ok(edit)
        }
    }

    fn focused(&self) -> bool {
        // SAFETY: compare only, on this control's own UI thread.
        unsafe { GetForegroundWindow() == self.parent && GetFocus() == self.hwnd }
    }

    fn korean(&self) -> Sample {
        // SAFETY: borrow the focused edit's current context and release the
        // same pair immediately, even if the conversion query fails.
        unsafe {
            let context = ImmGetContext(self.hwnd);
            if context.is_null() {
                return Sample::Unavailable;
            }
            // An IME may not support conversion modes. Unwritten output
            // must not be mistaken for a valid zero (alphanumeric) reply.
            let sample = Sample::korean(
                || ImmGetOpenStatus(context) != 0,
                || {
                    let mut conversion = u32::MAX;
                    let ok = ImmGetConversionStatus(context, &mut conversion, null_mut()) != 0;
                    (ok && conversion != u32::MAX).then_some(conversion)
                },
            );
            if ImmReleaseContext(self.hwnd, context) == 0 {
                return Sample::Unavailable;
            }
            sample
        }
    }

    pub(super) fn refresh(&self, msg: u32) -> Option<Language> {
        if !self.focused() {
            return None;
        }
        let cause = match msg {
            LAYOUT_CHANGED | WM_NULL => Refresh::InitialOrLayout,
            OPEN_CHANGED => Refresh::Open,
            CONVERSION_CHANGED => Refresh::Conversion,
            WM_TIMER => Refresh::Timer,
            _ => return Some(self.observer.language()),
        };
        // SAFETY: thread 0 is the calling UI thread, owner of this edit.
        let layout = unsafe { GetKeyboardLayout(0) };
        let lang_id = layout as usize as u16;
        let sample = if lang_id == 0x0412 {
            self.korean()
        } else {
            Sample::read(lang_id, None, None)
        };
        if !self.focused() || unsafe { GetKeyboardLayout(0) } != layout {
            return None;
        }
        self.observer.trace.lock().ok()?.record(sample, cause);
        let language = sample.language();
        let previous = self.observer.value.swap(language as u8, Ordering::AcqRel);
        self.observer
            .last_ms
            .store(self.observer.now_ms(), Ordering::Release);
        if previous != language as u8 {
            self.observer.wake();
        }
        Some(language)
    }
}
