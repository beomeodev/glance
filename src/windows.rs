//! Windows 11 K100 and Bolt adapters. The installed tray and confirmed
//! diagnostic paths own report I/O. Enumeration and preflight read metadata only.

mod app_open;
mod batch_guide;
mod bolt_probe;
mod browser_page;
mod chat_package;
mod confirm;
mod conflict;
mod console;
use crate::crown_link;
mod desktop;
mod desktop_test;
pub use desktop_test::run as desktop_test;
mod event_guide;
mod events;
mod focus_guide;
mod ime_guide;
mod ime_icon;
mod input_guide;
mod instance_gate;
mod instance_test;
pub use instance_test::{
    instance_request, instance_test, settings_cycle_request, settings_cycle_test,
};
mod io;
mod key_apps;
mod key_guide;
mod key_input;
mod login;
mod mix;
mod resident;
pub use resident::{install_resident, resident_disable_login, resident_entry, resident_installed};
mod mouse_actions;
mod mouse_guide;
mod mouse_repeat;
mod mouse_scroll;
mod mx_cache;
mod pane_guide;
mod pane_test;
pub use pane_test::run_pane_test;
mod query;
mod scroll_target;
mod settings;
mod settings_resources;
mod settings_window;
pub use settings::settings_test;
mod startup_check;
mod status_metrics;
mod tray;
mod tray_access;
mod tray_panel;
mod tray_pixels;
mod tsf;
mod volume;
mod volume_osd;
pub use bolt_probe::{
    BoltError, BoltReport, BoltSnapshot, enumerate_bolt, run_mx_batch, run_mx_cycle, run_mx_temp,
};
pub use confirm::{confirm_bolt, confirm_mx};
pub use io::report_write_attempts;
pub use query::{
    ProbeError, apply_trial, desk_trial, event_trial, focus_trial, hold_trial, ime_trial,
    key_trial, light_trial, live_trial, mix_trial, mode_trial, pilot_trial, preflight, properties,
    recover, stability_trial, startup_check_request, status_trial, tray_trial, tune_trial,
};

use crate::devices::{CORSAIR, Collection, Interface, K100_OPX, device_container, k100_tags};
use crate::endpoint::{Endpoint, LookupError};
use crate::mx;
use std::collections::BTreeMap;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Devices::{
        DeviceAndDriverInstallation::{
            DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
            SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA, SetupDiDestroyDeviceInfoList,
            SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
            SetupDiGetDeviceInterfacePropertyW, SetupDiGetDevicePropertyW,
        },
        HumanInterfaceDevice::{
            DEVPKEY_DeviceInterface_HID_ProductId, DEVPKEY_DeviceInterface_HID_UsageId,
            DEVPKEY_DeviceInterface_HID_UsagePage, DEVPKEY_DeviceInterface_HID_VendorId,
            GUID_DEVINTERFACE_HID, HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS,
            HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetPreparsedData, HidP_GetCaps,
        },
        Properties::{
            DEVPKEY_Device_ContainerId, DEVPKEY_Device_HardwareIds, DEVPROP_TYPE_GUID,
            DEVPROP_TYPE_STRING_LIST, DEVPROP_TYPE_UINT16,
        },
    },
    Foundation::{
        DEVPROPKEY, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATA, ERROR_NO_MORE_ITEMS,
        GetLastError, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
};

struct DeviceSet(HDEVINFO);

impl Drop for DeviceSet {
    fn drop(&mut self) {
        // SAFETY: the unique owner of a successful SetupDiGetClassDevsW result.
        unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// Only a fixed stage and a numeric OS/parser code may leave the adapter.
#[derive(Debug)]
pub enum Stage {
    DeviceList,
    Interface,
    DetailSize,
    HardwareIds,
    Container,
    DevicePath,
    ChangedContainer,
    OpenMetadata,
    Capabilities,
    HeldCapabilities,
}

#[derive(Default)]
struct Snapshot {
    collections: Vec<Collection>,
    commands: Vec<Endpoint>,
    inputs: Vec<Endpoint>,
}

/// Returns only anonymized descriptors for 1B1C:1B7C. Abort on errors so an
/// incomplete scan can never appear to resolve duplicate collections.
pub fn enumerate() -> Result<Vec<Collection>, (Stage, u32)> {
    Ok(snapshot(None)?.collections)
}

fn lookup_stage(err: LookupError) -> (Stage, u32) {
    match err {
        LookupError::ChangedContainer => (Stage::ChangedContainer, ERROR_INVALID_DATA),
        LookupError::Open(code) => (Stage::OpenMetadata, code),
        LookupError::Read(code) => (Stage::Capabilities, code),
        LookupError::ReadHeld(code) => (Stage::HeldCapabilities, code),
    }
}

fn snapshot(held: Option<(&Endpoint, &OwnedHandle)>) -> Result<Snapshot, (Stage, u32)> {
    let mut containers = BTreeMap::new();
    let mut snapshot = Snapshot::default();
    visit_hid(|ids, entry| {
        let Some((mi, col)) = k100_tags(ids) else {
            return Ok(());
        };
        let guid = entry.container()?;
        let next = containers.len() + 1;
        let container = *containers.entry(guid).or_insert(next);
        let path = entry.path()?;
        let endpoint = Endpoint {
            path,
            container: guid,
        };
        let caps = endpoint
            .inspect(held, open_metadata, capabilities)
            .map_err(lookup_stage)?;
        match (caps.UsagePage, caps.Usage) {
            (0xff42, 1) => snapshot.commands.push(endpoint),
            (0xff42, 2) => snapshot.inputs.push(endpoint),
            _ => {}
        }
        snapshot.collections.push(Collection {
            vid: CORSAIR,
            pid: K100_OPX,
            container,
            interface: Interface {
                mi,
                col,
                page: caps.UsagePage,
                usage: caps.Usage,
                input_bytes: caps.InputReportByteLength,
                output_bytes: caps.OutputReportByteLength,
            },
        });
        Ok(())
    })?;
    Ok(snapshot)
}

/// The mouse scan has no path to a report reader, writer or control handle.
/// The keyboard launcher's compatibility flag grants no mouse permissions.
pub fn enumerate_mx() -> Result<mx::Report, (Stage, u32)> {
    let mut scan = mx_cache::inventory();
    visit_hid(|ids, entry| {
        let hints = mx::Hints {
            vid: entry.number(&DEVPKEY_DeviceInterface_HID_VendorId),
            pid: entry.number(&DEVPKEY_DeviceInterface_HID_ProductId),
            page: entry.number(&DEVPKEY_DeviceInterface_HID_UsagePage),
            usage: entry.number(&DEVPKEY_DeviceInterface_HID_UsageId),
        };
        scan.visit(
            ids,
            hints,
            entry.container().ok(),
            |container| mx_cache::observe(entry.info.DevInst, container),
            || {
                let path = entry.path().map_err(|(_, code)| code)?;
                let handle = open_metadata(&path)?;
                let (vid, pid) = attributes(&handle)?;
                let caps = read_caps(&handle)?;
                Ok((
                    vid,
                    pid,
                    mx::Descriptor {
                        page: caps.UsagePage,
                        usage: caps.Usage,
                        input: caps.InputReportByteLength,
                        output: caps.OutputReportByteLength,
                        feature: caps.FeatureReportByteLength,
                    },
                ))
            },
        );
        Ok(())
    })?;
    Ok(scan.finish())
}

struct HidEntry<'a> {
    set: &'a DeviceSet,
    item: &'a SP_DEVICE_INTERFACE_DATA,
    info: &'a SP_DEVINFO_DATA,
    bytes: u32,
}

impl HidEntry<'_> {
    // Optional interface metadata. A missing value is never a numeric zero.
    fn number(&self, key: &DEVPROPKEY) -> Option<u16> {
        let mut value = 0u16;
        let mut kind = 0;
        let mut bytes = 0;
        // SAFETY: the interface belongs to this live set, and hidclass.h
        // declares the four queried properties as DEVPROP_TYPE_UINT16.
        let ok = unsafe {
            SetupDiGetDeviceInterfacePropertyW(
                self.set.0,
                self.item,
                key,
                &mut kind,
                (&raw mut value).cast(),
                2,
                &mut bytes,
                0,
            )
        };
        (ok != 0 && kind == DEVPROP_TYPE_UINT16 && bytes == 2).then_some(value)
    }

    fn container(&self) -> Result<u128, (Stage, u32)> {
        container_id(self.set, self.info).map_err(|code| (Stage::Container, code))
    }

    fn path(&self) -> Result<Vec<u16>, (Stage, u32)> {
        device_path(self.set, self.item, self.bytes).map_err(|code| (Stage::DevicePath, code))
    }
}

fn visit_hid(
    mut visit: impl FnMut(&[u16], HidEntry<'_>) -> Result<(), (Stage, u32)>,
) -> Result<(), (Stage, u32)> {
    // SAFETY: local present HID devices only, no enumerator or owner window.
    let set = unsafe {
        SetupDiGetClassDevsW(
            &GUID_DEVINTERFACE_HID,
            null(),
            null_mut(),
            DIGCF_DEVICEINTERFACE | DIGCF_PRESENT,
        )
    };
    if set == INVALID_HANDLE_VALUE as isize {
        return Err((Stage::DeviceList, unsafe { GetLastError() }));
    }
    let set = DeviceSet(set);
    for index in 0.. {
        let mut item = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: live set, matching class and initialized output structure.
        if unsafe {
            SetupDiEnumDeviceInterfaces(set.0, null(), &GUID_DEVINTERFACE_HID, index, &mut item)
        } == 0
        {
            return match unsafe { GetLastError() } {
                ERROR_NO_MORE_ITEMS => Ok(()),
                error => Err((Stage::Interface, error)),
            };
        }
        let mut info = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        let mut bytes = 0;
        // SAFETY: documented sizing call fills the devnode even on
        // ERROR_INSUFFICIENT_BUFFER. Both outputs remain in this iteration.
        let ok = unsafe {
            SetupDiGetDeviceInterfaceDetailW(set.0, &item, null_mut(), 0, &mut bytes, &mut info)
        };
        if ok != 0 {
            return Err((Stage::DetailSize, ERROR_INVALID_DATA));
        }
        let error = unsafe { GetLastError() };
        if error != ERROR_INSUFFICIENT_BUFFER {
            return Err((Stage::DetailSize, error));
        }
        let ids = hardware_ids(&set, &info).map_err(|code| (Stage::HardwareIds, code))?;
        visit(
            &ids,
            HidEntry {
                set: &set,
                item: &item,
                info: &info,
                bytes,
            },
        )?;
    }
    unreachable!()
}

fn hardware_ids(set: &DeviceSet, info: &SP_DEVINFO_DATA) -> Result<Vec<u16>, u32> {
    let mut kind = 0;
    let mut bytes = 0;
    // SAFETY: bounded UTF-16 output, property buffer size specified in bytes.
    let mut ids = vec![0u16; 4096];
    if unsafe {
        SetupDiGetDevicePropertyW(
            set.0,
            info,
            &DEVPKEY_Device_HardwareIds,
            &mut kind,
            ids.as_mut_ptr().cast(),
            size_of_val(ids.as_slice()) as u32,
            &mut bytes,
            0,
        )
    } == 0
    {
        return Err(unsafe { GetLastError() });
    }
    if kind != DEVPROP_TYPE_STRING_LIST || !bytes.is_multiple_of(2) {
        return Err(ERROR_INVALID_DATA);
    }
    ids.truncate(bytes as usize / 2);
    if !ids.ends_with(&[0, 0]) {
        return Err(ERROR_INVALID_DATA);
    }
    Ok(ids)
}

fn container_id(set: &DeviceSet, info: &SP_DEVINFO_DATA) -> Result<u128, u32> {
    let mut guid = 0u128;
    let mut kind = 0;
    let mut bytes = 0;
    // SAFETY: u128 storage is aligned and sized for the 16-byte GUID.
    if unsafe {
        SetupDiGetDevicePropertyW(
            set.0,
            info,
            &DEVPKEY_Device_ContainerId,
            &mut kind,
            (&raw mut guid).cast(),
            size_of::<u128>() as u32,
            &mut bytes,
            0,
        )
    } == 0
    {
        return Err(unsafe { GetLastError() });
    }
    if kind != DEVPROP_TYPE_GUID || bytes != 16 || !device_container(guid) {
        return Err(ERROR_INVALID_DATA);
    }
    Ok(guid)
}

fn device_path(
    set: &DeviceSet,
    item: &SP_DEVICE_INTERFACE_DATA,
    bytes: u32,
) -> Result<Vec<u16>, u32> {
    type Detail = SP_DEVICE_INTERFACE_DETAIL_DATA_W;
    if (bytes as usize) < size_of::<Detail>() || bytes > 128 * 1024 {
        return Err(ERROR_INVALID_DATA);
    }
    // SAFETY: u32 storage supplies the alignment of Detail. Reserve the full
    // variable-size tail for Windows' terminated path and bound the copy.
    let mut buffer = vec![0u32; (bytes as usize).div_ceil(4)];
    let detail = buffer.as_mut_ptr().cast::<Detail>();
    unsafe {
        (*detail).cbSize = size_of::<Detail>() as u32;
        if SetupDiGetDeviceInterfaceDetailW(set.0, item, detail, bytes, null_mut(), null_mut()) == 0
        {
            return Err(GetLastError());
        }
        let offset = std::mem::offset_of!(Detail, DevicePath);
        let units = (bytes as usize - offset) / size_of::<u16>();
        let start = buffer.as_ptr().cast::<u8>().add(offset).cast::<u16>();
        let path = std::slice::from_raw_parts(start, units);
        let end = path
            .iter()
            .position(|&u| u == 0)
            .filter(|&n| n > 0)
            .ok_or(ERROR_INVALID_DATA)?;
        Ok(path[..=end].to_vec())
    }
}

fn open_metadata(path: &[u16]) -> Result<OwnedHandle, u32> {
    if path.last() != Some(&0) {
        return Err(ERROR_INVALID_DATA);
    }
    // SAFETY: the NUL-terminated path is live for this entire call.
    unsafe {
        // Desired access zero. Share flags permit other users to keep reading
        // and writing. They grant this handle no such access.
        let handle = CreateFileW(
            path.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return Err(GetLastError());
        }
        Ok(OwnedHandle::from_raw_handle(handle))
    }
}

fn capabilities(handle: &OwnedHandle) -> Result<HIDP_CAPS, u32> {
    if attributes(handle)? != (CORSAIR, K100_OPX) {
        return Err(ERROR_INVALID_DATA);
    }
    read_caps(handle)
}

fn attributes(handle: &OwnedHandle) -> Result<(u16, u16), u32> {
    let mut attrs = HIDD_ATTRIBUTES {
        Size: size_of::<HIDD_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    // SAFETY: live borrowed handle and correctly sized output.
    if !unsafe { HidD_GetAttributes(handle.as_raw_handle(), &mut attrs) } {
        return Err(unsafe { GetLastError() });
    }
    Ok((attrs.VendorID, attrs.ProductID))
}

fn read_caps(handle: &OwnedHandle) -> Result<HIDP_CAPS, u32> {
    let mut caps = HIDP_CAPS::default();
    let mut parsed = 0;
    // SAFETY: the borrowed handle stays live. On success the HID parser's
    // allocation is released exactly once, including when GetCaps fails.
    unsafe {
        if !HidD_GetPreparsedData(handle.as_raw_handle(), &mut parsed) {
            return Err(GetLastError());
        }
        let status = HidP_GetCaps(parsed, &mut caps);
        HidD_FreePreparsedData(parsed);
        if status != HIDP_STATUS_SUCCESS {
            return Err(status as u32);
        }
    }
    Ok(caps)
}
