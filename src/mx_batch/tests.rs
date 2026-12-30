use super::*;
use crate::mx_probe::{WheelInfo, WheelMode};

fn cycle() -> [BatchSample; STEPS] {
    let unplugged = BatchSample {
        percent: Some(95),
        status: 0,
        external: Some(0),
        level_mask: 8,
        buttons: [
            (0x531, 0x101, 0x53),
            (0x531, 0x101, 0x56),
            (0x531, 0x111, 0xc3),
        ],
        wheel: WheelInfo {
            native: 18,
            diverted: 120,
            positive_right: false,
            inverted: false,
            mode: WheelMode::Diverted,
        },
    };
    [
        unplugged,
        BatchSample {
            status: 1,
            external: Some(1),
            ..unplugged
        },
        unplugged,
    ]
}

fn run(samples: [BatchSample; STEPS]) -> Batch {
    let (batch, result) = Batch::collect::<()>(|step, expected| {
        assert_eq!(expected, (step > 1).then_some(2));
        Ok(Some((2, samples[step - 1])))
    });
    result.unwrap();
    batch
}

#[test]
fn observed_cable_cycle_does_not_require_a_percent_increase() {
    let mut samples = cycle();
    let batch = run(samples);
    assert!(batch.passed());
    assert_eq!(
        batch.to_string(),
        "MX batch 3/3 | status=Charging | percent=95/95/95 | code=0/1/0 | external=0/1/0 | level=8/8/8 | reopened=2/2 | buttons=SAME wheel=SAME | result=MATCH"
    );
    // Full and empty are synthetic. The observed cable run stayed at 95%.
    samples[1].status = 3;
    samples[1].percent = Some(100);
    let full = run(samples);
    assert!(full.passed());
    assert_eq!(full.status(), "Full");
    samples[1].status = 0;
    assert!(!run(samples).passed());
    samples = cycle();
    samples[0].percent = Some(0);
    samples[0].level_mask = 1;
    assert!(run(samples).passed());
}

#[test]
fn neither_cable_nor_status_alone_is_enough() {
    for status in 0..=u8::MAX {
        let mut samples = cycle();
        samples[1].status = status;
        assert_eq!(run(samples).passed(), matches!(status, 1 | 3));
    }
    for i in 0..STEPS {
        let mut samples = cycle();
        samples[i].external = None;
        assert!(!run(samples).passed());
        assert!(run(samples).to_string().contains('?'));
        samples[i].external = Some(u8::from(i != 1));
        assert!(!run(samples).passed());
        samples = cycle();
        samples[i].percent = None;
        assert!(!run(samples).passed());
        samples = cycle();
        samples[i].status = 4;
        assert!(!run(samples).passed());
    }
}

#[test]
fn temporary_changes_also_fail_even_if_the_last_snapshot_matches_the_first() {
    for i in 0..3 {
        let mut samples = cycle();
        samples[1].buttons[i].1 ^= 1;
        let batch = run(samples);
        assert!(!batch.passed());
        assert!(batch.to_string().contains("buttons=CHANGED wheel=SAME"));
        samples = cycle();
        samples[2].buttons[i].2 = 0;
        assert!(!run(samples).passed());
    }
    for field in 0..5 {
        let mut samples = cycle();
        let wheel = &mut samples[1].wheel;
        match field {
            0 => wheel.mode = WheelMode::Native,
            1 => wheel.inverted = true,
            2 => wheel.positive_right = true,
            3 => wheel.native += 1,
            _ => wheel.diverted += 1,
        }
        let batch = run(samples);
        assert!(!batch.passed());
        assert!(batch.to_string().contains("buttons=SAME wheel=CHANGED"));
    }
}

#[test]
fn abort_and_missing_or_changed_pairing_never_offer_the_next_step_or_pass() {
    for stop in 1..=STEPS {
        for cancel in [false, true] {
            let (batch, result) = Batch::collect(|step, _| {
                assert!(step <= stop);
                if step == stop {
                    if cancel { Err("stop") } else { Ok(None) }
                } else {
                    Ok(Some((2, cycle()[step - 1])))
                }
            });
            assert_eq!(result.is_err(), cancel);
            assert_eq!(batch.samples.len(), stop - 1);
            assert!(!batch.passed());
            assert!(
                batch
                    .to_string()
                    .contains("buttons=INCOMPLETE wheel=INCOMPLETE")
            );
        }
    }
    let (batch, _) = Batch::collect::<()>(|step, _| {
        assert!(step <= 2);
        Ok(Some((step as u8, cycle()[step - 1])))
    });
    assert_eq!(batch.samples.len(), 1);
    assert!(!batch.passed());
}
