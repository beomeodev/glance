use glance::{
    devices::{K100_OPX, mock_k100},
    properties::{Check, Clearance, Event, Failure, Property, Reply, Ticket},
};

fn request(event: Event, expected: Property) -> Ticket {
    let Event::Request(ticket) = event else {
        panic!("expected {expected:?}, got {event:?}")
    };
    assert_eq!(ticket.property(), expected);
    ticket
}

fn start(check: &mut Check) -> Ticket {
    request(
        check.start(&mock_k100().collections, Clearance::Clear, 0, 100),
        Property::ProductId,
    )
}

#[test]
fn unique_descriptor_and_explicit_clearance_are_required() {
    let mut check = Check::default();
    let mut bus = mock_k100();
    for clearance in [Clearance::Unknown, Clearance::Conflict] {
        assert_eq!(
            check.start(&bus.collections, clearance, 0, 100),
            Event::Stopped(Failure::NotClear)
        );
    }
    let old = start(&mut check);
    let mut other = bus.collections.clone();
    for c in &mut other {
        c.pid = 0x1bc5;
    }
    bus.collections.push(bus.collections[3]);
    for snapshot in [&other[..], &bus.collections, &bus.collections[..4], &[]] {
        assert_eq!(
            check.start(snapshot, Clearance::Clear, 0, 100),
            Event::Stopped(Failure::Descriptor)
        );
    }
    assert_eq!(
        check.reply(old, Reply::ProductId(K100_OPX), 1),
        Event::Ignored
    );
    assert_eq!(bus.sent_reports(), 0);
}

#[test]
fn only_matching_product_can_proceed_and_duplicates_do_not_advance() {
    let mut check = Check::default();
    let wrong = start(&mut check);
    assert_eq!(
        check.reply(wrong, Reply::ProductId(0x1bc5), 1),
        Event::Stopped(Failure::WrongProduct)
    );
    assert_eq!(check.deadline_ms(), None);
    let pid = start(&mut check);
    let firmware = request(
        check.reply(pid, Reply::ProductId(K100_OPX), 1),
        Property::Firmware,
    );
    assert_eq!(
        check.reply(pid, Reply::ProductId(K100_OPX), 2),
        Event::Ignored
    );
    let layout = request(check.reply(firmware, Reply::Firmware, 3), Property::Layout);
    assert_eq!(check.reply(layout, Reply::Layout, 99), Event::Complete);
    assert_eq!(check.reply(layout, Reply::Layout, 99), Event::Ignored);
    assert_eq!(check.deadline_ms(), None);
}

#[test]
fn stale_replies_and_missing_or_late_results_never_complete() {
    let mut check = Check::default();
    let old = start(&mut check);
    let pid = start(&mut check);
    assert_eq!(
        check.reply(old, Reply::ProductId(K100_OPX), 1),
        Event::Ignored
    );
    let firmware = request(
        check.reply(pid, Reply::ProductId(K100_OPX), 99),
        Property::Firmware,
    );
    assert_eq!(check.deadline_ms(), Some(100));
    assert_eq!(check.tick(99), Event::Ignored);
    assert_eq!(check.tick(100), Event::Stopped(Failure::Timeout));
    assert_eq!(check.reply(firmware, Reply::Firmware, 101), Event::Ignored);
    let pid = start(&mut check);
    assert_eq!(
        check.reply(pid, Reply::ProductId(K100_OPX), 100),
        Event::Stopped(Failure::Timeout)
    );
    let pid = start(&mut check);
    check.cancel();
    assert_eq!(
        check.reply(pid, Reply::ProductId(K100_OPX), 1),
        Event::Ignored
    );
    assert_eq!(check.deadline_ms(), None);
}

#[test]
fn incomplete_or_unexpected_reply_aborts_and_discards_partial_progress() {
    let mut check = Check::default();
    for (bad, reason) in [
        (Reply::Partial, Failure::Incomplete),
        (Reply::Error, Failure::DeviceError),
        (Reply::Layout, Failure::UnexpectedReply),
    ] {
        let pid = start(&mut check);
        let firmware = request(
            check.reply(pid, Reply::ProductId(K100_OPX), 1),
            Property::Firmware,
        );
        assert_eq!(check.reply(firmware, bad, 2), Event::Stopped(reason));
        assert_eq!(check.reply(firmware, Reply::Firmware, 3), Event::Ignored);
        assert_eq!(check.deadline_ms(), None);
    }
}
