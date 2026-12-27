use glance::events::Summary;

type Report = [u8; 65];

fn keys(pressed: &[usize]) -> Report {
    // Windows report ID, wired target, bitmap notification, then LSB-first bits.
    let mut report = [0; 65];
    report[2] = 2;
    for &key in pressed {
        report[3 + key / 8] |= 1 << (key % 8);
    }
    report
}

fn dial(delta: i16) -> Report {
    let mut report = [0; 65];
    report[..5].copy_from_slice(&[0, 0, 5, 0x60, 0]);
    report[5..7].copy_from_slice(&delta.to_le_bytes());
    report
}

fn sequence() -> Vec<Report> {
    let mut reports = vec![keys(&[106])]; // Shift establishes a neutral baseline.
    for key in 131..=137 {
        reports.extend([keys(&[key]), keys(&[])]);
    }
    reports.extend([dial(1), dial(-1)]);
    reports
}

fn replay(reports: &[Report]) -> Summary {
    let mut summary = Summary::default();
    for (i, report) in reports.iter().enumerate() {
        summary.observe(report, i as u64 * 100);
    }
    summary
}

#[test]
fn ordered_edges_and_single_steps_pass_with_or_without_vendor_roller_reports() {
    let mut summary = replay(&sequence());
    assert!(summary.matches_sequence());
    summary.observe(&keys(&[103]), 13_000);
    summary.observe(&keys(&[]), 14_000);
    summary.observe(&keys(&[104]), 16_000);
    summary.observe(&keys(&[]), 17_999);
    assert!(summary.matches_sequence());
}

#[test]
fn unrelated_key_bits_are_indistinguishable_in_the_summary() {
    let mut modified = sequence();
    for other in &mut modified {
        if other[2] == 2 {
            for key in [4, 30, 105, 130, 138] {
                other[3 + key / 8] ^= 1 << (key % 8);
            }
        }
    }
    let (a, b) = (replay(&sequence()), replay(&modified));
    assert!(a.matches_sequence() && b.matches_sequence());
    assert_eq!(a.to_string(), b.to_string());
}

#[test]
fn repeated_snapshots_and_unrelated_properties_are_ignored() {
    let mut reports = Vec::new();
    for report in sequence() {
        reports.push(report);
        if report[2] == 2 {
            reports.push(report);
        }
    }
    let mut other = dial(1);
    other[4] = 1; // Property 0x0160 is not the dial.
    reports.insert(2, other);
    let mut absolute = [0; 65];
    absolute[..6].copy_from_slice(&[0, 0, 1, 2, 0, 10]);
    reports.insert(3, absolute);
    assert!(replay(&reports).matches_sequence());
}

#[test]
fn no_missing_edge_or_preheld_control_can_pass() {
    let reports = sequence();
    for missing in 0..reports.len() {
        let mut incomplete = reports.clone();
        incomplete.remove(missing);
        assert!(!replay(&incomplete).matches_sequence(), "missing {missing}");
    }
    for key in [103, 104, 131, 136, 137] {
        let mut held = reports.clone();
        held.insert(0, keys(&[key]));
        assert!(!replay(&held).matches_sequence(), "held {key}");
    }
}

#[test]
fn ordering_and_isolation_matter_even_if_edge_totals_match() {
    let mut reversed = sequence();
    reversed.swap(1, 3);
    let mut combined = sequence();
    combined.splice(1..4, [keys(&[131, 132])]);
    let mut overlap = sequence();
    overlap[2] = keys(&[131, 132]);
    let mut extra = sequence();
    extra.extend([keys(&[131]), keys(&[])]);
    for invalid in [reversed, combined, overlap, extra] {
        assert!(!replay(&invalid).matches_sequence());
    }
}

#[test]
fn dial_requires_exactly_one_step_in_each_direction_in_order() {
    for pair in [[-1, 1], [1, 1], [2, -1], [1, -2], [i16::MAX, i16::MIN]] {
        let mut reports = sequence();
        reports.truncate(reports.len() - 2);
        reports.extend(pair.map(dial));
        assert!(!replay(&reports).matches_sequence());
    }
    let mut reports = sequence();
    reports.insert(reports.len() - 1, dial(0));
    assert!(!replay(&reports).matches_sequence());
    let mut summary = replay(&sequence());
    let extreme = dial(i16::MIN);
    // 2^17 reports of magnitude 2^15 exceed the u32 step counter.
    for _ in 0..(1 << 17) {
        summary.observe(&extreme, 12_999);
    }
    assert!(!summary.matches_sequence());
}

#[test]
fn roller_window_excludes_all_left_controls_including_the_boundary() {
    let mut reports = sequence();
    let last = reports.pop().unwrap();
    let mut on_time = replay(&reports);
    on_time.observe(&last, 12_999);
    assert!(on_time.matches_sequence());
    let mut late = replay(&reports);
    late.observe(&last, 13_000);
    assert!(!late.matches_sequence());
    for report in [keys(&[131]), keys(&[137]), dial(1), dial(-1)] {
        let mut summary = replay(&sequence());
        summary.observe(&report, 13_000);
        summary.observe(&keys(&[]), 17_999);
        assert!(!summary.matches_sequence());
    }
    let mut closed = replay(&sequence());
    closed.observe(&dial(1), 18_000);
    closed.observe(&keys(&[131]), u64::MAX);
    assert!(closed.matches_sequence());
}

#[test]
fn right_roller_during_the_left_trial_fails_even_if_released_before_boundary() {
    for key in [103, 104] {
        let mut summary = replay(&sequence());
        summary.observe(&keys(&[key]), 12_998);
        summary.observe(&keys(&[]), 12_999);
        assert!(!summary.matches_sequence());
    }
}

#[test]
fn malformed_input_invalidates_an_otherwise_complete_trial() {
    for length in [0, 1, 2, 3, 6, 20, 64, 66] {
        let mut summary = replay(&sequence());
        let mut report = keys(&[]).to_vec();
        report.resize(length, 0);
        summary.observe(&report, 12_000);
        assert!(!summary.matches_sequence(), "length {length}");
    }
    for offset in [0, 1] {
        let mut summary = replay(&sequence());
        let mut report = keys(&[]);
        report[offset] = 1;
        summary.observe(&report, 12_000);
        assert!(!summary.matches_sequence(), "offset {offset}");
    }
}

#[test]
fn full_volume_counts_belong_to_the_phase_of_each_rising_edge() {
    let mut summary = replay(&sequence());
    summary.observe(&keys(&[103]), 12_999);
    summary.observe(&keys(&[103]), 13_000); // Still held across the boundary.
    summary.observe(&keys(&[]), 13_001);
    assert!(!summary.matches_sequence());
    let text = summary.to_string();
    assert!(
        text.contains("Left phase: vendor volume up=1 down=0"),
        "{text}"
    );
    assert!(
        text.contains("Roller phase: dial steps=0 | vendor volume up=0 down=0"),
        "{text}"
    );
}

#[test]
fn repeated_volume_snapshots_are_distinct_from_a_burst_of_twenty_presses() {
    let mut held = replay(&sequence());
    let mut burst = replay(&sequence());
    for i in 0..20 {
        let t = 13_000 + i * 10;
        held.observe(&keys(&[103]), t);
        burst.observe(&keys(&[103]), t);
        burst.observe(&keys(&[]), t + 1);
    }
    held.observe(&keys(&[]), 14_000);
    held.observe(&keys(&[104]), 15_000);
    held.observe(&keys(&[]), 15_001);
    assert!(held.matches_sequence());
    assert!(held.to_string().contains("vendor volume up=1 down=1"));
    assert!(!burst.matches_sequence());
    let text = burst.to_string();
    assert!(
        text.contains("Roller phase: dial steps=0 | vendor volume up=20 down=0"),
        "{text}"
    );
    assert!(text.contains("sequence=CHECK"));
}

#[test]
fn partial_reversed_or_extra_vendor_volume_edges_require_review() {
    for edges in [&[103][..], &[104], &[104, 103], &[103, 104, 103]] {
        let mut summary = replay(&sequence());
        for (i, key) in edges.iter().enumerate() {
            let t = 13_000 + i as u64 * 10;
            summary.observe(&keys(&[*key]), t);
            summary.observe(&keys(&[]), t + 1);
        }
        assert!(!summary.matches_sequence(), "{edges:?}");
        assert!(
            summary
                .to_string()
                .contains("unexpected=true sequence=CHECK")
        );
    }
}

#[test]
fn extra_intentional_click_and_turn_preserve_totals_without_passing_fixed_script() {
    let mut reports = sequence();
    reports.splice(15..15, [keys(&[137]), keys(&[])]);
    reports.push(dial(-1));
    let summary = replay(&reports);
    assert!(!summary.matches_sequence());
    let text = summary.to_string();
    assert!(text.contains("Center=2/2"));
    assert!(text.contains("Left dial: CW=1 CCW=2"));
    assert!(text.contains("malformed=0 unexpected=true sequence=CHECK"));
}
