//! Focused, same-thread TSF/IMM comparison. The edit's contents and key events
//! are never read by Glance.
use super::{event_guide::Guide, tsf};
pub(super) use crate::ime_trial::Indicator;
use crate::{
    ime_trial::{Comparison, Refresh, Sample, Trace},
    lights::Language,
};
use std::cell::{Cell, RefCell};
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
            ERROR_GEN_FAILURE, ERROR_NOT_READY, ERROR_NOT_SUPPORTED, FreeLibrary, GetLastError,
            HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, WPARAM,
        },
        Graphics::Gdi::HFONT,
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        },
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

// Richedit.h. The windows-sys bindings omit these control messages.
const EM_SETTEXTMODE: u32 = WM_USER + 89;
const TM_PLAINTEXT: usize = 1;
const EM_SETEDITSTYLE: u32 = WM_USER + 204;
const SES_USECTF: usize = 0x0001_0000;

/// Scoped to the IME guide thread, including window creation and destruction.
pub(super) struct Host(HMODULE);

impl Host {
    pub(super) fn load() -> Result<Self, u32> {
        // SAFETY: dedicated UI thread. Both successful HRESULTs (including
        // S_FALSE) require exactly one CoUninitialize on this same thread.
        unsafe {
            let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
            let hr = CoInitializeEx(null(), flags);
            if hr < 0 {
                return Err(hr as u32);
            }
            let library =
                LoadLibraryExW(w!("msftedit.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if library.is_null() {
                let code = GetLastError();
                CoUninitialize();
                return Err(code);
            }
            Ok(Self(library))
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // SAFETY: Window destroys its children and drops Edit before Host.
        unsafe {
            CoUninitialize();
            FreeLibrary(self.0);
        }
    }
}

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
    let action = match remaining {
        17.. => "A로 시작하는지 확인하세요. 키는 누르지 마세요.",
        12..=16 => "첫 번째   ·   한/영을 한 번 눌러 한글로 전환하세요.",
        7..=11 => "두 번째   ·   한/영을 한 번 눌러 A로 돌아가세요.",
        _ => "이제 키를 누르지 말고 종료까지 기다리세요.",
    };
    format!(
        "{status}      ·      {remaining}초 남음\r\n\r\n\
         {action}\r\n\
         A로 돌아오면 A 키는 주황, 상단 3은 꺼지는지 보세요.\r\n\
         색이 그대로여도 추가로 누르거나 창을 바꾸지 마세요."
    )
}

// Subclass only our Rich Edit. Defer the query until the IME and the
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
    tsf: Option<tsf::Reader>,
    comparison: RefCell<Comparison>,
    next_indicator_ms: Cell<u64>,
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
                w!("RICHEDIT50W"),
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
            // Configure only our empty control. No input mode, profile or
            // keyboard setting is changed. These messages precede SetFocus.
            if SendMessageW(hwnd, EM_SETTEXTMODE, TM_PLAINTEXT, 0) != 0
                || SendMessageW(hwnd, EM_SETEDITSTYLE, SES_USECTF, SES_USECTF as isize) as usize
                    & SES_USECTF
                    == 0
            {
                return Err(ERROR_NOT_SUPPORTED);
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
                tsf: tsf::Reader::new(),
                comparison: RefCell::new(Comparison::nalgaeset_trial()),
                next_indicator_ms: Cell::new(0),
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
            // Even two Korean layouts can have different mode icons.
            // Never carry a trial's calibration across an input switch.
            LAYOUT_CHANGED => return None,
            WM_NULL => Refresh::InitialOrLayout,
            OPEN_CHANGED => Refresh::Open,
            CONVERSION_CHANGED => Refresh::Conversion,
            WM_TIMER => Refresh::Timer,
            _ => return Some(self.observer.language()),
        };
        // SAFETY: thread 0 is the calling UI thread, owner of this edit.
        let layout = unsafe { GetKeyboardLayout(0) };
        let lang_id = layout as usize as u16;
        let (imm, tsf) = if lang_id == 0x0412 {
            let imm = self.korean();
            let (open, conversion) = self.tsf.as_ref().map(tsf::Reader::read).unwrap_or_default();
            (imm, Sample::tsf(open, conversion))
        } else {
            (Sample::read(lang_id, None, None), Sample::Unavailable)
        };
        // Reuse existing wakeups. In particular, a burst of conversion
        // notifications must not trigger an icon draw for every message.
        let now = self.observer.now_ms();
        let indicator = if lang_id == 0x0412 && now >= self.next_indicator_ms.get() {
            self.next_indicator_ms.set(now.saturating_add(200));
            Some(
                self.tsf
                    .as_ref()
                    .map_or_else(Indicator::missing, tsf::Reader::indicator),
            )
        } else {
            None
        };
        if !self.focused() || unsafe { GetKeyboardLayout(0) } != layout {
            return None;
        }
        let language = {
            let mut trace = self.observer.trace.lock().ok()?;
            if lang_id == 0x0412 {
                trace.observe(
                    &mut self.comparison.borrow_mut(),
                    imm,
                    tsf,
                    cause,
                    indicator,
                    now,
                )
            } else {
                self.comparison.replace(Comparison::default());
                self.next_indicator_ms.set(0);
                trace.record(imm, tsf, cause)
            }
        };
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
