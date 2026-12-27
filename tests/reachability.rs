use glance::{
    config::Config,
    reachability::{Reachability, Status::*},
};

#[test]
fn no_host_no_probes_then_debounce_and_recover() {
    let mut ssh = Config::default().ssh;
    let mut r = Reachability::default();
    r.configure(&ssh, 0);
    assert_eq!(r.wake_ms(), None);
    assert_eq!(
        (0..100)
            .filter_map(|i| r.tick(i * 30_000).map(|v| v.0))
            .count(),
        0
    );
    ssh.host = "fixture.invalid".into();
    r.configure(&ssh, 0);
    assert_eq!(r.status(), Unknown);
    for (t, success, expected) in [
        (0, true, Up),
        (30000, false, Up),
        (60000, false, Down),
        (90000, true, Up),
    ] {
        let (ticket, host, port) = r.tick(t).unwrap();
        assert_eq!((host, port), ("fixture.invalid", 22));
        assert!(r.tick(t + 1).is_none());
        r.finish(ticket, success, t + 10);
        r.finish(ticket, !success, t + 20);
        assert_eq!(r.status(), expected);
        assert_eq!(r.wake_ms(), Some(t + 30000));
        assert!(r.tick(t + 29999).is_none());
    }
}

#[test]
fn timeout_and_reconfigure_discard_old_results() {
    let mut ssh = Config::default().ssh;
    let mut r = Reachability::default();
    ssh.host = "a.invalid".into();
    r.configure(&ssh, 0);
    let old = r.tick(0).unwrap().0;
    ssh.host = "b.invalid".into();
    r.configure(&ssh, 0);
    let new = r.tick(0).unwrap().0;
    r.finish(old, true, 10);
    assert_eq!(r.status(), Unknown);
    assert_eq!(r.wake_ms(), Some(1500));
    assert!(r.tick(1500).is_none());
    r.finish(new, true, 1501);
    assert_eq!(r.status(), Unknown);
    let late = r.tick(30000).unwrap().0;
    r.finish(late, true, 31500);
    assert_eq!(r.status(), Down);
    ssh.host.clear();
    r.configure(&ssh, 32000);
    assert_eq!(r.status(), Unknown);
    assert_eq!(r.wake_ms(), None);
}
