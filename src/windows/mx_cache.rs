//! Optional Windows PnP evidence only. A cached percentage says nothing
//! about current connectivity, charging or when the mouse last reported it.
use super::{DeviceSet, container_id};
use crate::mx::{Cache, Discovery, Evidence};
use std::{
    collections::BTreeMap,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_Get_DevNode_PropertyW, CM_Get_Parent, CR_SUCCESS, DIGCF_ALLCLASSES,
                DIGCF_PRESENT, SP_DEVINFO_DATA, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
            },
            Properties::{
                DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_ContainerId,
                DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_EnumeratorName,
                DEVPKEY_Device_FriendlyName, DEVPKEY_NAME, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID,
                DEVPROP_TYPE_STRING,
            },
        },
        Foundation::{DEVPROPKEY, ERROR_NO_MORE_ITEMS, GetLastError, INVALID_HANDLE_VALUE},
    },
    core::{GUID, PCWSTR},
    w,
};

// Undocumented candidate key. Never substitute zero for a missing value.
const BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
    pid: 2,
};

fn property(node: u32, key: &DEVPROPKEY, expected: u32, data: &mut [u8]) -> Option<usize> {
    let mut kind = 0;
    let mut bytes = data.len() as u32;
    // SAFETY: local devnode, fixed output buffers. The supplied capacity
    // and the returned size are both in bytes, including any string NUL.
    let result =
        unsafe { CM_Get_DevNode_PropertyW(node, key, &mut kind, data.as_mut_ptr(), &mut bytes, 0) };
    (result == CR_SUCCESS && kind == expected && bytes as usize <= data.len())
        .then_some(bytes as usize)
}

fn text(node: u32, key: &DEVPROPKEY) -> Option<Vec<u16>> {
    let mut data = [0; 256];
    let bytes = property(node, key, DEVPROP_TYPE_STRING, &mut data)?;
    let (pairs, tail) = data[..bytes].as_chunks::<2>();
    let chars = pairs.strip_suffix(&[[0, 0]])?;
    if !tail.is_empty() || chars.contains(&[0, 0]) {
        return None;
    }
    Some(chars.iter().copied().map(u16::from_le_bytes).collect())
}

/// The caller has established BLE membership and a valid container.
fn ble_node(node: u32) -> Evidence {
    let model_match = [
        DEVPKEY_Device_FriendlyName,
        DEVPKEY_Device_BusReportedDeviceDesc,
        DEVPKEY_NAME,
        DEVPKEY_Device_DeviceDesc,
    ]
    .iter()
    .any(|key| text(node, key).as_deref().is_some_and(crate::mx::is_model));
    let mut value = [0];
    let battery = if property(node, &BATTERY, DEVPROP_TYPE_BYTE, &mut value) == Some(1) {
        Cache::Level(value[0])
    } else {
        Cache::Missing
    };
    Evidence {
        ble: true,
        model_match,
        battery,
    }
}

/// Include sibling BLE services even when the HID ancestry lacks a name.
/// No radio discovery, device handles or instance IDs are needed here.
pub(super) fn inventory() -> Discovery {
    let mut scan = Discovery::new(nodes(w!("BTHLE")));
    scan.include(nodes(w!("BTHLEDEVICE")));
    scan
}

fn nodes(enumerator: PCWSTR) -> Result<BTreeMap<u128, Evidence>, u32> {
    let mut groups = BTreeMap::<u128, Evidence>::new();
    // SAFETY: static NUL-terminated enumerator, local present devnodes only.
    let set = unsafe {
        SetupDiGetClassDevsW(
            null(),
            enumerator,
            null_mut(),
            DIGCF_ALLCLASSES | DIGCF_PRESENT,
        )
    };
    if set == INVALID_HANDLE_VALUE as isize {
        return Err(unsafe { GetLastError() });
    }
    let set = DeviceSet(set);
    for index in 0.. {
        let mut info = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: live device set, correctly sized output for this iteration.
        if unsafe { SetupDiEnumDeviceInfo(set.0, index, &mut info) } == 0 {
            match unsafe { GetLastError() } {
                ERROR_NO_MORE_ITEMS => break,
                code => return Err(code),
            }
        }
        // Never pool unrelated nodes under a missing or system container.
        if let Ok(id) = container_id(&set, &info) {
            groups.entry(id).or_default().merge(ble_node(info.DevInst));
        }
    }
    Ok(groups)
}

/// Return BLE evidence, a possible cached level and an exact model match.
/// Never expose the name, address or device instance in the summary.
pub(super) fn observe(devinst: u32, container: u128) -> Evidence {
    let mut node = devinst;
    let mut evidence = Evidence::default();
    for depth in 0..=4 {
        if depth > 0 {
            let mut parent = 0;
            // SAFETY: a local node, valid output and zero reserved flags.
            if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS {
                break;
            }
            node = parent;
        }
        let mut id = [0; 16];
        if property(
            node,
            &DEVPKEY_Device_ContainerId,
            DEVPROP_TYPE_GUID,
            &mut id,
        ) != Some(16)
            || u128::from_le_bytes(id) != container
        {
            break;
        }
        if !text(node, &DEVPKEY_Device_EnumeratorName).is_some_and(|name| {
            let name = String::from_utf16_lossy(&name);
            name.eq_ignore_ascii_case("BTHLE") || name.eq_ignore_ascii_case("BTHLEDEVICE")
        }) {
            continue;
        }
        evidence.merge(ble_node(node));
    }
    evidence
}
