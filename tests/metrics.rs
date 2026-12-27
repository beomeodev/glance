use glance::metrics::{CpuMeter, CpuTimes, GpuEngine, gpu_percent, ram_percent};

fn times(kernel: u64, user: u64, idle: u64) -> CpuTimes {
    CpuTimes { kernel, user, idle }
}

#[test]
fn cpu_uses_deltas_including_idle_without_rounding() {
    let mut cpu = CpuMeter::default();
    assert_eq!(cpu.observe(Some(times(30, 40, 20))), None);
    assert_eq!(cpu.observe(Some(times(8030, 2040, 7521))), Some(24.99));
    assert_eq!(cpu.observe(Some(times(8031, 2040, 7522))), Some(0.0));
    assert_eq!(cpu.observe(Some(times(8031, 2041, 7522))), Some(100.0));
}

#[test]
fn cpu_rebaselines_after_reset_and_failure() {
    for invalid in [
        times(8, 4, 3), // no elapsed time
        times(0, 5, 4),
        times(9, 0, 4),
        times(9, 5, 0),
        times(9, 8, 5),         // idle delta exceeds kernel delta
        times(u64::MAX, 50, 4), // total overflow
    ] {
        let mut cpu = CpuMeter::default();
        cpu.observe(Some(times(8, 4, 3)));
        assert_eq!(cpu.observe(Some(invalid)), None);
    }
    let mut cpu = CpuMeter::default();
    cpu.observe(Some(times(u64::MAX, 10, 9)));
    assert_eq!(cpu.observe(Some(times(0, 0, 0))), None);
    assert_eq!(cpu.observe(Some(times(2, 2, 1))), Some(75.0));
    assert_eq!(cpu.observe(None), None);
    assert_eq!(cpu.observe(Some(times(4, 4, 2))), None);
    assert_eq!(cpu.observe(Some(times(6, 6, 4))), Some(50.0));
}

#[test]
fn memory_requires_valid_dw_memory_load() {
    for p in 0..=100 {
        assert_eq!(ram_percent(Some(p)), Some(f64::from(p)));
    }
    assert_eq!(ram_percent(Some(101)), None);
    assert_eq!(ram_percent(None), None);
}

const GPU: GpuEngine = GpuEngine {
    adapter_luid: 0,
    physical: 0,
    engine: 0,
};

#[test]
fn gpu_sums_processes_per_engine_then_selects_busiest() {
    let counters = [
        (GPU, Some(30.0)),
        (
            GpuEngine {
                adapter_luid: 1,
                ..GPU
            },
            Some(45.0),
        ),
        (GpuEngine { physical: 1, ..GPU }, Some(40.0)),
        (GpuEngine { engine: 1, ..GPU }, Some(35.0)),
        (GPU, Some(19.5)),
        (GPU, None),
    ];
    assert_eq!(gpu_percent(true, counters), Some(49.5));
    assert_eq!(gpu_percent(true, [(GPU, Some(60.0)); 2]), Some(100.0));
}

#[test]
fn gpu_missing_invalid_and_disabled_are_not_zero() {
    assert_eq!(gpu_percent(true, []), None);
    for value in [
        None,
        Some(f64::NAN),
        Some(f64::INFINITY),
        Some(-1.0),
        Some(101.0),
    ] {
        assert_eq!(gpu_percent(true, [(GPU, value)]), None);
    }
    assert_eq!(gpu_percent(true, [(GPU, Some(0.0))]), Some(0.0));
    let unqueried = std::iter::from_fn(|| panic!("GPU is disabled"));
    assert_eq!(gpu_percent(false, unqueried), None);
}
