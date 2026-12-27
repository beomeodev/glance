use glance::{
    bragi::REPORT_LEN,
    devices::mock_k100,
    probe::{BUDGET_MS, Error, Info, Transport, run},
    properties::{Clearance, Failure, Property},
};

#[derive(Default)]
struct Fake {
    sent: Vec<u8>,
    blocked_after: Option<usize>,
    break_at: Option<usize>,
    wrong_pid: bool,
    slow: bool,
    bad_status: bool,
    duplicate: Option<(u8, u32)>,
}

impl Transport for Fake {
    type Error = ();
    fn elapsed_ms(&self) -> u64 {
        if self.slow && !self.sent.is_empty() {
            BUDGET_MS
        } else {
            0
        }
    }
    fn clearance(&self) -> Clearance {
        if self.blocked_after == Some(self.sent.len()) {
            Clearance::Conflict
        } else {
            Clearance::Clear
        }
    }
    fn exchange(&mut self, request: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], ()> {
        assert_eq!(&request[..3], &[0, 8, 2]);
        assert!(request[4..].iter().all(|&b| b == 0));
        self.sent.push(request[3]);
        if self.break_at == Some(self.sent.len()) {
            return Err(());
        }
        let value: u32 = match request[3] {
            key if self.duplicate.is_some_and(|(when, _)| key == when) => self.duplicate.unwrap().1,
            0x12 if self.wrong_pid => 0x1bc5,
            0x12 => 0x1b7c,
            0x13 => 0x123456,
            0x41 => 1,
            _ => panic!("not a P2 B property"),
        };
        let mut response = [0; REPORT_LEN];
        response[2] = 2;
        response[3] = u8::from(self.bad_status);
        response[4..8].copy_from_slice(&value.to_le_bytes());
        Ok(response)
    }
}

#[test]
fn only_three_serial_property_reads_no_mode_change() {
    let mut io = Fake::default();
    let info = run(&mock_k100().collections, &mut io).unwrap();
    assert_eq!(
        info,
        Info {
            pid: 0x1b7c,
            firmware: 0x123456,
            layout: 1
        }
    );
    assert_eq!(io.sent, [0x12, 0x13, 0x41]);
}

#[test]
fn fail_before_first_send_and_recheck_between_requests() {
    let mut bus = mock_k100();
    for n in 0..=3 {
        let mut io = Fake {
            blocked_after: Some(n),
            ..Fake::default()
        };
        assert!(run(&bus.collections, &mut io).is_err());
        assert_eq!(io.sent.len(), n);
    }
    let mut io = Fake::default();
    bus.collections.pop();
    assert!(matches!(
        run(&bus.collections, &mut io),
        Err(Error::Policy(Failure::Descriptor))
    ));
    assert!(io.sent.is_empty());
}

#[test]
fn repeated_get_payload_cannot_be_published_as_another_property() {
    for (key, payload, stop, expected) in [
        (0x13, 0x1b7c, 2, Property::Firmware),
        (0x41, 0x1b7c, 3, Property::Layout),
        (0x41, 0x123456, 3, Property::Layout),
    ] {
        let mut io = Fake {
            duplicate: Some((key, payload)),
            ..Fake::default()
        };
        assert!(matches!(
            run(&mock_k100().collections, &mut io),
            Err(Error::Ambiguous(property)) if property == expected
        ));
        assert_eq!(io.sent.len(), stop);
    }
}

#[test]
fn stop_on_wrong_pid_deadline_or_rejected_command() {
    let bus = mock_k100();
    let mut wrong = Fake {
        wrong_pid: true,
        ..Fake::default()
    };
    assert!(matches!(
        run(&bus.collections, &mut wrong),
        Err(Error::Policy(Failure::WrongProduct))
    ));
    let mut slow = Fake {
        slow: true,
        ..Fake::default()
    };
    assert!(matches!(
        run(&bus.collections, &mut slow),
        Err(Error::Policy(Failure::Timeout))
    ));
    let mut bad = Fake {
        bad_status: true,
        ..Fake::default()
    };
    assert!(matches!(
        run(&bus.collections, &mut bad),
        Err(Error::Response(Property::ProductId, _))
    ));
    for io in [wrong, slow, bad] {
        assert_eq!(io.sent, [0x12]);
    }
}

#[test]
fn failed_exchange_has_no_retry_or_partial_success() {
    for n in 1..=3 {
        let mut io = Fake {
            break_at: Some(n),
            ..Fake::default()
        };
        assert!(matches!(
            run(&mock_k100().collections, &mut io),
            Err(Error::Transport(_, ()))
        ));
        assert_eq!(io.sent.len(), n);
    }
}
