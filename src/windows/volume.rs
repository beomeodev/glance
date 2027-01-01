//! One confirmed MX trial, on its calling thread. No callbacks or mute writes.
use crate::{
    input::Direction,
    mx_actions::levels::{self, Levels},
};
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::System::Com::{
        CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    },
    core::{GUID, HRESULT, IUnknown_Vtbl},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Com(HRESULT),
    MissingOutput,
    EndpointChanged,
    GuardRejected,
    Level(levels::Error),
}

impl From<levels::Error> for Error {
    fn from(value: levels::Error) -> Self {
        Self::Level(value)
    }
}

fn check(hr: HRESULT) -> Result<(), Error> {
    if hr < 0 { Err(Error::Com(hr)) } else { Ok(()) }
}

// SDK mmdeviceapi.h and endpointvolume.h. windows-sys exposes COM functions
// but not these interface definitions. Only use the vtable prefixes below.
const ENUMERATOR: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_ENUMERATOR: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
const IID_VOLUME: GUID = GUID::from_u128(0x5cdf2c82_841e_4546_9722_0cf74078229a);
const RENDER: i32 = 0;
const MULTIMEDIA: i32 = 1;

#[repr(C)]
struct Enumerator {
    base: IUnknown_Vtbl,
    _enum_audio_endpoints: usize,
    default_endpoint: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct Device {
    base: IUnknown_Vtbl,
    activate: unsafe extern "system" fn(
        *mut c_void,
        *const GUID,
        u32,
        *mut c_void,
        *mut *mut c_void,
    ) -> HRESULT,
    _open_property_store: usize,
    get_id: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HRESULT,
}

#[repr(C)]
struct Volume {
    base: IUnknown_Vtbl,
    _notifications_channels_set_db: [usize; 4],
    set_scalar: unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> HRESULT,
    _get_db: usize,
    get_scalar: unsafe extern "system" fn(*mut c_void, *mut f32) -> HRESULT,
    _channel_methods_set_mute: [usize; 5],
    get_mute: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
}

// Include the three IUnknown slots when checking the SDK method order.
const _: () = {
    use std::mem::offset_of;
    let slot = size_of::<usize>();
    assert!(offset_of!(Enumerator, default_endpoint) == 4 * slot);
    assert!(offset_of!(Device, activate) == 3 * slot);
    assert!(offset_of!(Device, get_id) == 5 * slot);
    assert!(offset_of!(Volume, set_scalar) == 7 * slot);
    assert!(offset_of!(Volume, get_scalar) == 9 * slot);
    assert!(offset_of!(Volume, get_mute) == 15 * slot);
};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balance one S_OK or S_FALSE on the same thread.
        unsafe { CoUninitialize() };
    }
}

struct Com<V>(*mut *const V);

impl<V> Com<V> {
    /// SAFETY: get must return an owned COM interface with vtable prefix V.
    unsafe fn acquire(get: impl FnOnce(*mut *mut c_void) -> HRESULT) -> Result<Self, Error> {
        let mut ptr = null_mut();
        check(get(&mut ptr))?;
        if ptr.is_null() {
            return Err(Error::MissingOutput);
        }
        Ok(Self(ptr.cast()))
    }

    fn table(&self) -> &V {
        // SAFETY: acquire established the vtable type and owns the reference.
        unsafe { &**self.0 }
    }
}

impl<V> Drop for Com<V> {
    fn drop(&mut self) {
        // SAFETY: every interface begins with IUnknown. Release once.
        unsafe { ((**self.0.cast::<*const IUnknown_Vtbl>()).Release)(self.0.cast()) };
    }
}

struct DeviceId(*mut u16);

impl DeviceId {
    fn matches(&self, other: &Self) -> bool {
        let mut i = 0;
        loop {
            // SAFETY: both GetId buffers are owned, NUL-terminated UTF-16.
            // Stop on either terminator. Compare opaque units, never log them.
            let (a, b) = unsafe { (*self.0.add(i), *other.0.add(i)) };
            if a != b || a == 0 {
                return a == b && i != 0;
            }
            i += 1;
        }
    }
}

impl Drop for DeviceId {
    fn drop(&mut self) {
        // SAFETY: GetId allocates one buffer with the COM task allocator.
        unsafe { CoTaskMemFree(self.0.cast()) };
    }
}

impl Com<Enumerator> {
    fn current(&self) -> Result<(Com<Device>, DeviceId), Error> {
        // SAFETY: GetDefaultAudioEndpoint returns an owned IMMDevice.
        let device: Com<Device> = unsafe {
            Com::acquire(|out| {
                (self.table().default_endpoint)(self.0.cast(), RENDER, MULTIMEDIA, out)
            })?
        };
        let mut id = null_mut();
        // SAFETY: the device is live and id is a writable LPWSTR output.
        check(unsafe { (device.table().get_id)(device.0.cast(), &mut id) })?;
        if id.is_null() {
            return Err(Error::MissingOutput);
        }
        Ok((device, DeviceId(id)))
    }
}

pub(super) struct EndpointVolume {
    trial: Levels,
    volume: Com<Volume>,
    id: DeviceId,
    enumerator: Com<Enumerator>,
    _apartment: Apartment, // Drop after COM references and allocations.
}

impl EndpointVolume {
    pub(super) fn open() -> Result<Self, Error> {
        let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        // SAFETY: reserved argument is null. Raw COM pointers keep this !Send.
        check(unsafe { CoInitializeEx(null(), flags) })?;
        let apartment = Apartment;
        // SAFETY: the CLSID and IID request an owned IMMDeviceEnumerator.
        let enumerator: Com<Enumerator> = unsafe {
            Com::acquire(|out| {
                CoCreateInstance(
                    &ENUMERATOR,
                    null_mut(),
                    CLSCTX_INPROC_SERVER,
                    &IID_ENUMERATOR,
                    out,
                )
            })?
        };
        let (device, id) = enumerator.current()?;
        // SAFETY: request IAudioEndpointVolume without activation parameters.
        let volume: Com<Volume> = unsafe {
            Com::acquire(|out| {
                (device.table().activate)(device.0.cast(), &IID_VOLUME, CLSCTX_ALL, null_mut(), out)
            })?
        };
        let (scalar, muted) = volume.sample()?;
        let trial = Levels::start(scalar, muted)?;
        Ok(Self {
            trial,
            volume,
            id,
            enumerator,
            _apartment: apartment,
        })
    }

    fn sample(&self) -> Result<(f32, bool), Error> {
        if !self.id.matches(&self.enumerator.current()?.1) {
            return Err(Error::EndpointChanged);
        }
        self.volume.sample()
    }

    /// Every successful readback rechecks this flag against the endpoint.
    pub(super) fn muted(&self) -> bool {
        self.trial.muted()
    }

    pub(super) fn read(&self) -> Result<u8, Error> {
        let (scalar, muted) = self.sample()?;
        self.trial.verify(scalar, muted).map_err(Error::Level)
    }

    pub(super) fn set(&self, value: u8, guard: impl FnOnce() -> bool) -> Result<u8, Error> {
        self.write(self.trial.target(value)?, guard)
    }

    /// One explicit side click can move either way from the current level.
    /// Acquire a fresh default device for each click. The write still checks
    /// the pinned endpoint, exact scalar and mute before and after changing it.
    /// The original limited trials keep their separate ceiling in set().
    pub(super) fn step(
        direction: Direction,
        guard: impl FnOnce() -> bool,
    ) -> Result<(u8, bool), Error> {
        let device = Self::open()?;
        let target = device.trial.click_target(direction)?;
        let level = device.write(target, guard)?;
        Ok((level, device.muted()))
    }

    pub(super) fn restore(&self, guard: impl FnOnce() -> bool) -> Result<u8, Error> {
        self.write(self.trial.initial, guard)
    }

    fn write(&self, target: f32, guard: impl FnOnce() -> bool) -> Result<u8, Error> {
        let current = self.read()?;
        // Default endpoint lookup may block. Recheck consent and lifetime
        // after the last COM call, immediately before acting.
        if !guard() {
            return Err(Error::GuardRejected);
        }
        if target == self.trial.expected() {
            return Ok(current);
        }
        // SAFETY: the interface stays pinned to the original device. The
        // scalar is validated and the optional event context may be null.
        let v = &self.volume;
        check(unsafe { (v.table().set_scalar)(v.0.cast(), target, null()) })?;
        let (scalar, muted) = self.sample()?;
        self.trial
            .accept(target, scalar, muted)
            .map_err(Error::Level)
    }
}

impl Com<Volume> {
    fn sample(&self) -> Result<(f32, bool), Error> {
        let mut muted = 0;
        let mut scalar = f32::NAN;
        // SAFETY: valid BOOL and FLOAT out pointers for this live interface.
        unsafe {
            check((self.table().get_mute)(self.0.cast(), &mut muted))?;
            check((self.table().get_scalar)(self.0.cast(), &mut scalar))?;
        }
        Ok((scalar, muted != 0))
    }
}
