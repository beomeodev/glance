use super::{Cache, Descriptor, Discovery, Evidence, Hints, LOGITECH, MX_3S_BLE, Status};
use std::collections::BTreeMap;

const ID: u128 = 98987676545;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0, 0]).collect()
}

fn named(battery: Cache) -> Evidence {
    Evidence {
        ble: true,
        model_match: true,
        battery,
    }
}

fn hints() -> Hints {
    Hints {
        vid: Some(LOGITECH),
        pid: Some(MX_3S_BLE),
        page: Some(0xff43),
        usage: Some(0x0202),
    }
}

fn metadata(pid: u16) -> (u16, u16, Descriptor) {
    (
        LOGITECH,
        pid,
        Descriptor {
            page: 0xff43,
            usage: 0x0202,
            input: 20,
            output: 20,
            feature: 0,
        },
    )
}

#[test]
fn numeric_properties_and_parent_find_the_mouse_without_a_specific_hardware_id() {
    let mut scan = Discovery::new(Ok(BTreeMap::new()));
    scan.visit(
        &wide("HID_DEVICE"),
        hints(),
        Some(ID),
        |_| named(Cache::Level(99)),
        || Ok(metadata(MX_3S_BLE)),
    );
    let report = scan.finish();
    assert!(report.candidate() && report.model_match);
    assert_eq!(report.cached_percent, Some(99));
}

#[test]
fn ble_sibling_can_match_even_when_hid_ids_properties_and_parent_do_not() {
    let mut scan = Discovery::new(Ok(BTreeMap::from([(ID, named(Cache::Level(0)))])));
    scan.visit(
        &wide("private title"),
        Hints::default(),
        Some(ID),
        |_| Evidence::default(),
        || Ok(metadata(MX_3S_BLE)),
    );
    let report = scan.finish();
    assert!(report.candidate());
    assert_eq!(report.cached_percent, Some(0));
    let output = report.to_string();
    assert!(output.contains("MX-names=1"));
    assert!(!output.contains("private") && !output.contains(&ID.to_string()));
}

#[test]
fn hid_service_variants_are_hints_and_still_require_actual_attributes() {
    for suffix in [
        r"&Dev&VID_046d&PID_B034&Col01",
        r"_VID&0002046D_PID&B034",
        r"_Dev_VID&02046D_PID&B034",
    ] {
        let id = format!(r"HID\{{00001812-0000-1000-8000-00805F9B34FB}}{suffix}");
        let mut scan = Discovery::new(Ok(BTreeMap::new()));
        scan.visit(
            &wide(&id),
            Hints::default(),
            Some(ID),
            |_| Evidence::default(),
            || Ok(metadata(MX_3S_BLE)),
        );
        let report = scan.finish();
        assert!(report.candidate());
        assert_eq!(report.cached_percent, None);
    }
}

#[test]
fn other_products_are_review_only_even_with_exact_name_usage_and_length() {
    let mut scan = Discovery::new(Ok(BTreeMap::new()));
    scan.visit(
        &wide("HID_DEVICE_UP:FF43_U:0202"),
        Hints::default(),
        Some(ID),
        |_| named(Cache::Level(97)),
        || Ok(metadata(0xb043)),
    );
    let report = scan.finish();
    assert_eq!(report.status, Status::ReviewPid);
    assert!(!report.candidate());
    assert!(
        report
            .to_string()
            .contains("Review only 046D:B043 usage=FF43:0202 in=20 out=20")
    );
}

#[test]
fn ble_without_an_hid_collection_is_distinct_from_no_ble_device() {
    let scan = Discovery::new(Ok(BTreeMap::from([(ID, named(Cache::Level(98)))])));
    let report = scan.finish();
    assert_eq!(report.status, Status::BleOnly);
    assert!(report.to_string().contains("cache=98%"));
    assert_eq!(
        Discovery::new(Ok(BTreeMap::new())).finish().status,
        Status::NotFound
    );
}

#[test]
fn named_nodes_cannot_leak_a_battery_across_containers() {
    for id in [0, u128::MAX << 64, ID + 1] {
        let mut scan = Discovery::new(Ok(BTreeMap::from([(id, named(Cache::Level(56)))])));
        scan.visit(
            &[],
            hints(),
            Some(ID),
            |_| Evidence {
                ble: true,
                ..Default::default()
            },
            || Ok(metadata(MX_3S_BLE)),
        );
        let report = scan.finish();
        assert_eq!(report.cached_percent, None);
        if id == ID + 1 {
            assert_eq!(report.status, Status::Ambiguous);
        }
    }
    let report = Discovery::new(Ok(BTreeMap::from([
        (ID, named(Cache::Level(99))),
        (ID + 1, named(Cache::Level(88))),
    ])))
    .finish();
    assert_eq!(report.status, Status::Ambiguous);
    assert!(report.cached_percent.is_none());
}

#[test]
fn no_metadata_handle_for_unlinked_usb_classic_or_unrelated_keyboards() {
    let mut scan = Discovery::new(Ok(BTreeMap::new()));
    for id in [
        r"HID\VID_046D&PID_B034",
        r"HID\VID_1B1C&PID_1B7C",
        r"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002046D_PID&B034",
    ] {
        scan.visit(
            &wide(id),
            hints(),
            Some(ID),
            |_| Evidence::default(),
            || panic!("unlinked"),
        );
    }
    scan.visit(
        &wide("HID_DEVICE_UP:0001_U:0006"),
        Hints::default(),
        Some(ID),
        |_| Evidence::default(),
        || panic!("keyboard"),
    );
    let report = scan.finish();
    assert!(!report.candidate());
    assert!(
        report
            .to_string()
            .contains("No BLE link for Logitech PID=B034")
    );
}

#[test]
fn unreadable_or_changed_candidates_do_not_hide_other_results_or_pass() {
    for response in [
        Err(32),
        Ok(metadata(0xb035)),
        Ok((0x1b1c, MX_3S_BLE, metadata(MX_3S_BLE).2)),
    ] {
        let mut scan = Discovery::new(Ok(BTreeMap::new()));
        scan.visit(
            &[],
            hints(),
            Some(ID),
            |_| named(Cache::Level(98)),
            || response,
        );
        scan.visit(
            &[],
            hints(),
            Some(ID),
            |_| named(Cache::Level(100)),
            || Ok(metadata(MX_3S_BLE)),
        );
        let report = scan.finish();
        assert_eq!(report.status, Status::Incomplete);
        assert!(report.to_string().contains("usage=FF43:0202"));
        assert!(report.cached_percent.is_none());
    }
}

#[test]
fn independent_lists_preserve_results_even_if_one_scan_fails() {
    for fail_first in [true, false] {
        let mut scan = Discovery::new(Ok(BTreeMap::new()));
        if fail_first {
            scan.include(Err(5));
        }
        scan.include(Ok(BTreeMap::from([(ID, named(Cache::Level(97)))])));
        if !fail_first {
            scan.include(Err(5));
        }
        let report = scan.finish();
        assert_eq!(report.status, Status::Incomplete);
        assert_eq!(report.cached_percent, Some(97));
        assert!(report.to_string().contains("inventory error=5"));
    }
}
