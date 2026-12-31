//! IUIAutomationPropertyChangedEventHandler. Every COM reference, including
//! late delivery after Remove, keeps one Arc count. No UIA or HID calls here.
use std::{
    ffi::c_void,
    mem::ManuallyDrop,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
    time::Instant,
};
use windows_sys::{
    Win32::{
        Foundation::{E_FAIL, E_NOINTERFACE, E_POINTER, S_OK},
        System::Variant::VARIANT,
    },
    core::{GUID, HRESULT, IID_IUnknown, IUnknown_Vtbl},
};

// uiautomationclient.h: UIA_NamePropertyId and UIA_HelpTextPropertyId.
pub(super) const PROPERTIES: [i32; 2] = [30005, 30013];
const IID_CHANGED: GUID = GUID::from_u128(0x40cd37d4_c756_4b0c_8c6f_bddfeeb13b50);
type Ptr = *mut c_void;

#[repr(C)]
struct Table {
    base: IUnknown_Vtbl,
    changed: unsafe extern "system" fn(Ptr, Ptr, i32, VARIANT) -> HRESULT,
}

const _: () = assert!(std::mem::offset_of!(Table, changed) == 3 * size_of::<usize>());

static TABLE: Table = Table {
    base: IUnknown_Vtbl {
        QueryInterface: query,
        AddRef: retain,
        Release: release,
    },
    changed,
};

#[repr(C)]
struct Handler {
    table: &'static Table,
    enabled: AtomicBool,
    wake: SyncSender<Instant>,
}

// The registering worker's reference. The COM pointer addresses the first
// field of Handler. UIA owns any further references acquired via AddRef.
pub(super) struct Sink(*const Handler);

impl Sink {
    pub(super) fn new(wake: SyncSender<Instant>) -> Self {
        Self(Arc::into_raw(Arc::new(Handler {
            table: &TABLE,
            enabled: AtomicBool::new(false),
            wake,
        })))
    }

    pub(super) fn ptr(&self) -> Ptr {
        self.0.cast_mut().cast()
    }

    pub(super) fn enable(&self, enabled: bool) {
        // SAFETY: this sink owns an Arc count for the entire borrow.
        unsafe { (*self.0).enabled.store(enabled, Ordering::Release) }
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        // SAFETY: consume exactly the count from new, independent of UIA.
        unsafe { drop(Arc::from_raw(self.0)) }
    }
}

unsafe extern "system" fn query(this: Ptr, iid: *const GUID, out: *mut Ptr) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM supplies a writable interface output even for a failed query.
    unsafe { out.write(null_mut()) };
    if this.is_null() || iid.is_null() {
        return E_POINTER;
    }
    // SAFETY: the IID is borrowed from the caller for this invocation.
    let id = unsafe { &*iid };
    let matches = |other: GUID| {
        id.data1 == other.data1
            && id.data2 == other.data2
            && id.data3 == other.data3
            && id.data4 == other.data4
    };
    if !matches(IID_IUnknown) && !matches(IID_CHANGED) {
        return E_NOINTERFACE;
    }
    // SAFETY: a single object with one interface and its IUnknown prefix.
    unsafe {
        retain(this);
        out.write(this);
    }
    S_OK
}

unsafe extern "system" fn retain(this: Ptr) -> u32 {
    // SAFETY: the caller holds a live COM reference to this Arc allocation.
    // Leave the new count with the caller. The result is diagnostic only.
    let ptr = this.cast::<Handler>();
    let added = unsafe {
        Arc::increment_strong_count(ptr);
        ManuallyDrop::new(Arc::from_raw(ptr))
    };
    Arc::strong_count(&added) as u32
}

unsafe extern "system" fn release(this: Ptr) -> u32 {
    // SAFETY: consume exactly one AddRef. The local Arc drops on return.
    let owned = unsafe { Arc::from_raw(this.cast::<Handler>()) };
    Arc::strong_count(&owned).saturating_sub(1) as u32
}

unsafe extern "system" fn changed(
    this: Ptr,
    _sender: Ptr,
    property: i32,
    _value: VARIANT,
) -> HRESULT {
    // The sender and by-value VARIANT are borrowed inputs. Never retain,
    // inspect, clear or forward their contents. No waiting on a full channel.
    if this.is_null() {
        return E_POINTER;
    }
    // SAFETY: UIA holds a reference across the callback, possibly after
    // the worker disarmed and released the original sink.
    let handler = unsafe { &*this.cast::<Handler>() };
    if PROPERTIES.contains(&property)
        && handler.enabled.load(Ordering::Acquire)
        && catch_unwind(AssertUnwindSafe(|| {
            let _ = handler.wake.try_send(Instant::now());
        }))
        .is_err()
    {
        return E_FAIL;
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{TryRecvError, sync_channel};

    #[test]
    fn query_returns_one_identity_and_late_notifications_do_not_touch_worker() {
        let (tx, rx) = sync_channel(1);
        let sink = Sink::new(tx);
        sink.enable(true);
        let ptr = sink.ptr();
        let mut out = ptr;
        // SAFETY: use the owned sink and balance both successful queries.
        unsafe {
            assert_eq!(query(ptr, &GUID::default(), &mut out), E_NOINTERFACE);
            assert!(out.is_null());
            assert_eq!(query(ptr, &IID_IUnknown, &mut out), S_OK);
            assert_eq!(out, ptr);
            assert_eq!(query(ptr, &IID_CHANGED, &mut out), S_OK);
            assert_eq!(out, ptr);
            assert_eq!(release(ptr), 2);
            sink.enable(false);
            drop(sink);
            assert_eq!(
                changed(out, null_mut(), PROPERTIES[0], VARIANT::default()),
                S_OK
            );
            assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
            assert_eq!(release(out), 0);
            assert_eq!(rx.try_recv(), Err(TryRecvError::Disconnected));
        }
    }

    #[test]
    fn only_subscribed_properties_can_wake_and_notifications_coalesce() {
        let (tx, rx) = sync_channel(1);
        let sink = Sink::new(tx);
        // SAFETY: hold the sink, pass no real data, emulate UIA notifications.
        let event = |id| unsafe { changed(sink.ptr(), null_mut(), id, VARIANT::default()) };
        assert_eq!(event(PROPERTIES[0]), S_OK);
        sink.enable(true);
        assert_eq!(event(30000), S_OK);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
        for id in PROPERTIES {
            let before = Instant::now();
            assert_eq!(event(id), S_OK);
            assert_eq!(event(id), S_OK);
            assert!(rx.try_recv().unwrap() >= before);
            assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
        }
        drop(rx);
        assert_eq!(event(PROPERTIES[1]), S_OK);
    }
}
