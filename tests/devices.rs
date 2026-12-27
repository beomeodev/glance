use glance::devices::{K100_OPX, MockBus, Status, inspect, mock_k100};

fn check(bus: &MockBus, expected: Status) {
    let reports = bus.inspect();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].status, expected);
    assert_eq!(bus.sent_reports(), 0);
}

#[test]
fn windows_1b7c_snapshot_matches_in_reported_order() {
    let mut bus = mock_k100();
    bus.collections = [4, 1, 2, 3, 0].map(|i| bus.collections[i]).into();
    check(&bus, Status::UnverifiedPair);
    let report = bus.inspect().pop().unwrap();
    assert_eq!(report.pid, K100_OPX);
    assert_eq!(report.interfaces.len(), 5);
    let text = report.to_string();
    let expected = [
        "MI_02 usage=FF42:0002 in=65 out=0",
        "MI_00 COL02 usage=000C:0001 in=3 out=0",
        "MI_00 COL03 usage=0001:0002 in=9 out=0",
        "MI_01 usage=FF42:0001 in=1025 out=1025",
        "MI_00 COL01 usage=0001:0006 in=16 out=2",
    ];
    assert_eq!(
        text.lines().skip(1).map(str::trim).collect::<Vec<_>>(),
        expected.map(|line| format!("{line} (incl. ID)"))
    );
}

#[test]
fn composite_roles_follow_usage_not_interface_numbers_or_order() {
    let mut bus = mock_k100();
    bus.collections[3].interface.mi = Some(2);
    bus.collections[4].interface.mi = Some(1);
    bus.collections.reverse();
    check(&bus, Status::UnverifiedPair);
    bus.collections[0].interface.page = 1;
    check(&bus, Status::MissingRole);
    bus.record_send();
    bus.inspect();
    assert_eq!(bus.sent_reports(), 1);
}

#[test]
fn missing_duplicate_unexpected_and_disconnected() {
    for index in 3..=4 {
        let mut bus = mock_k100();
        bus.collections.push(bus.collections[index]);
        check(&bus, Status::DuplicateRole);
        bus.collections.pop();
        bus.collections[index].interface.usage = 3;
        check(&bus, Status::UnexpectedUsage);
        bus.collections.remove(index);
        check(&bus, Status::MissingRole);
        bus.collections.clear();
        assert!(bus.inspect().is_empty());
        assert_eq!(bus.sent_reports(), 0);
    }
}

#[test]
fn reject_wrong_sizes_including_payload_only_lengths() {
    for (index, input, output) in [
        (3, 1024, 1025),
        (3, 1025, 1024),
        (3, 1025, 0),
        (4, 0, 0),
        (4, 64, 0),
        (4, 65, 1),
        (4, 66, 0),
    ] {
        let mut bus = mock_k100();
        let i = &mut bus.collections[index].interface;
        i.input_bytes = input;
        i.output_bytes = output;
        check(&bus, Status::UnexpectedLengths);
    }
}

#[test]
fn other_products_and_vendors_cannot_supply_missing_role() {
    let mut bus = mock_k100();
    bus.collections[4].vid = 0x046d;
    check(&bus, Status::MissingRole);
    for pid in [0x1bc5, 0x1b7d, 0xffff] {
        let mut bus = mock_k100();
        bus.collections[4].pid = pid;
        let reports = bus.inspect();
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].status, Status::MissingRole);
        assert_eq!(reports[1].status, Status::OtherProduct);
        for c in &mut bus.collections {
            c.pid = pid;
        }
        check(&bus, Status::OtherProduct);
    }
}

#[test]
fn containers_are_isolated_anonymous_and_required() {
    let mut bus = mock_k100();
    bus.collections[4].container = 123456789;
    let reports = bus.inspect();
    assert_eq!(reports.len(), 2);
    for r in reports {
        assert_eq!(r.status, Status::MissingRole);
        assert!(!format!("{r:?} {r}").contains("123456789"));
    }
    assert_eq!(bus.sent_reports(), 0);
    for c in &mut bus.collections {
        c.container = 0;
    }
    check(&bus, Status::MissingContainer);
    let mut both = mock_k100().collections;
    for c in &mut bus.collections {
        c.container = 2;
    }
    both.extend(bus.collections);
    let reports = inspect(&both);
    assert_eq!(reports.len(), 2);
    assert!(reports.iter().all(|r| r.status == Status::MultipleDevices));
}

#[test]
fn vendor_pair_alone_cannot_hide_missing_or_duplicate_standard_inputs() {
    for index in 0..3 {
        let mut bus = mock_k100();
        bus.collections.push(bus.collections[index]);
        check(&bus, Status::UnexpectedInputs);
        bus.collections.pop();
        bus.collections[index].interface.input_bytes = 0;
        check(&bus, Status::UnexpectedInputs);
        bus.collections.remove(index);
        check(&bus, Status::UnexpectedInputs);
    }
    let mut bus = mock_k100();
    bus.collections.drain(..3);
    check(&bus, Status::UnexpectedInputs);
}

#[test]
fn shared_vendor_interface_is_unexpected_but_mi_never_selects_roles() {
    let mut bus = mock_k100();
    bus.collections[4].interface.mi = Some(1);
    check(&bus, Status::SharedVendorInterface);
    for c in &mut bus.collections {
        c.interface.mi = None;
        c.interface.col = None;
    }
    check(&bus, Status::UnverifiedPair);
}
