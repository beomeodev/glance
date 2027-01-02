//! Observe a single desktop round trip without a device session. A shell
//! return code and a visible transition are separate observations.
use std::fmt;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Scene {
    Guide,
    // Opaque comparison tokens only, never included in the result.
    GuideBehind { window: usize, pid: u32 },
    Desktop(usize),
    Minimized,
    Other,
}

// Only static stage names and an Invoke HRESULT are reportable.
pub(crate) type Attempt = Result<i32, &'static str>;

pub(crate) trait Host {
    fn now_ms(&self) -> u64;
    fn observe(&mut self) -> Option<Scene>;
    fn wait(&mut self);
    // Recheck the exact foreground and all guards immediately before COM.
    fn toggle(&mut self, from: Scene) -> Attempt;
}

#[derive(Default)]
pub(crate) struct Report {
    show: Option<Attempt>,
    minimized: bool,
    desktop: bool,
    restore: Option<Attempt>,
    restored: bool,
    foreground: bool,
    interrupted: bool,
}

impl Report {
    pub(crate) fn passed(&self) -> bool {
        self.show == Some(Ok(0))
            && self.minimized
            && self.desktop
            && self.restore == Some(Ok(0))
            && self.restored
            && !self.interrupted
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = |v: Option<Attempt>| match v {
            Some(Ok(hr)) => format!("0x{hr:08X}"),
            Some(Err(stage)) => stage.into(),
            None => "none".into(),
        };
        write!(
            f,
            "Taskbar ShowDesktop | show={} guideMinimized={} desktopObserved={} | restore={} guideRestored={} guideForeground={} | interrupted={} result={}",
            code(self.show),
            self.minimized,
            self.desktop,
            code(self.restore),
            self.restored,
            self.foreground,
            self.interrupted,
            if self.passed() { "MATCH" } else { "CHECK" }
        )
    }
}

pub(crate) fn run(host: &mut impl Host) -> Report {
    let mut report = Report::default();
    report.interrupted = round_trip(host, &mut report).is_none();
    report
}

fn round_trip(host: &mut impl Host, report: &mut Report) -> Option<()> {
    let start = host.now_ms();
    loop {
        if host.observe()? != Scene::Guide || host.now_ms() >= start + 2_500 {
            return None;
        }
        if host.now_ms() >= start + 1_000 {
            break;
        }
        host.wait();
    }
    let show = host.toggle(Scene::Guide);
    report.show = Some(show);
    show.ok()?;
    let mut seen = None;
    let invoked = host.now_ms();
    let until = invoked + 3_500;
    // No further request after an ambiguous HRESULT, transient desktop,
    // lost focus, or replacement of the desktop window.
    while host.now_ms() < until {
        let scene = host.observe()?;
        let now = host.now_ms();
        if now >= until {
            break;
        }
        report.minimized |= matches!(scene, Scene::Minimized | Scene::Desktop(_));
        if let Some((desktop, since)) = seen {
            if scene != desktop {
                return None;
            }
            if now >= since + 900 {
                report.desktop = true;
                if report.show != Some(Ok(0)) {
                    return Some(());
                }
                let restore = host.toggle(desktop);
                report.restore = Some(restore);
                restore.ok()?;
                break;
            }
        } else if let Scene::Desktop(_) = scene {
            seen = Some((scene, now));
        } else if scene != Scene::Guide && now >= invoked + 500 {
            // Explorer can briefly activate another surface as it minimizes.
            // A sustained or late focus change cannot authorize a later return.
            return None;
        }
        host.wait();
    }
    if report.restore.is_none() {
        return Some(());
    }
    let until = host.now_ms() + 2_500;
    let mut back = None;
    while host.now_ms() < until {
        let scene = host.observe()?;
        let now = host.now_ms();
        if now >= until {
            break;
        }
        // Explorer may reactivate a different window in the restored set.
        // Observe one stable foreground without trying to change it again.
        match scene {
            Scene::Guide | Scene::GuideBehind { .. } => match back {
                Some((previous, since)) if previous == scene => {
                    if now >= since + 250 {
                        report.restored = true;
                        report.foreground = scene == Scene::Guide;
                        break;
                    }
                }
                _ => back = Some((scene, now)),
            },
            _ => back = None,
        }
        host.wait();
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Script {
        now: u64,
        scenes: fn(u64) -> Option<Scene>,
        results: [Attempt; 2],
        change: Option<(u64, Option<Scene>)>,
        calls: Vec<Scene>,
    }
    impl Default for Script {
        fn default() -> Self {
            Self {
                now: 0,
                scenes: |ms| {
                    Some(match ms {
                        0..=1_000 | 2_200.. => Scene::Guide,
                        1_100..=2_100 => Scene::Desktop(12345),
                        _ => Scene::Other,
                    })
                },
                results: [Ok(0); 2],
                change: None,
                calls: Vec::new(),
            }
        }
    }
    impl Host for Script {
        fn now_ms(&self) -> u64 {
            self.now
        }
        fn observe(&mut self) -> Option<Scene> {
            match self.change {
                Some((at, scene)) if self.now >= at => scene,
                _ => (self.scenes)(self.now),
            }
        }
        fn wait(&mut self) {
            self.now += 50;
        }
        fn toggle(&mut self, from: Scene) -> Attempt {
            let hr = self.results[self.calls.len()];
            self.calls.push(from);
            hr
        }
    }

    #[test]
    fn needs_stable_desktop_and_restored_guide_without_logging_window_tokens() {
        let mut host = Script::default();
        let report = run(&mut host);
        assert!(report.passed() && report.minimized);
        assert!(
            report
                .to_string()
                .contains("guideRestored=true guideForeground=true")
        );
        assert_eq!(host.calls, [Scene::Guide, Scene::Desktop(12345)]);
        assert!(host.now >= 2450);
        assert!(!report.to_string().contains("12345"));
    }

    #[test]
    fn desktop_9ecb824_windows_can_return_with_a_peer_in_front() {
        let peer = Scene::GuideBehind {
            window: 87654,
            pid: 65432,
        };
        let mut host = Script {
            change: Some((2_200, Some(peer))),
            ..Default::default()
        };
        let report = run(&mut host);
        assert!(report.passed() && report.minimized && report.desktop);
        assert_eq!(host.calls, [Scene::Guide, Scene::Desktop(12345)]);
        assert_eq!(host.now, 2_450);
        let line = report.to_string();
        assert!(line.contains("guideRestored=true guideForeground=false"));
        assert!(!line.contains("87654") && !line.contains("65432"));
    }

    #[test]
    fn restored_guide_requires_one_stable_foreground_after_minimization() {
        let mut host = Script {
            scenes: |ms| {
                Some(match ms {
                    ..=1000 => Scene::Guide,
                    1001..=2100 => Scene::Desktop(7),
                    _ => match (ms / 200) % 6 {
                        0 => Scene::GuideBehind { window: 8, pid: 1 },
                        1 => Scene::GuideBehind { window: 9, pid: 1 },
                        2 => Scene::GuideBehind { window: 9, pid: 2 },
                        3 => Scene::Guide,
                        4 => Scene::Other,
                        _ => Scene::Minimized,
                    },
                })
            },
            ..Default::default()
        };
        let report = run(&mut host);
        assert!(report.desktop && !report.passed() && !report.restored);
        assert_eq!(host.calls, [Scene::Guide, Scene::Desktop(7)]);
    }

    #[test]
    fn desktop_5ad3659_no_transition_never_toggles_again_even_on_success() {
        for hr in [1, 0, -1] {
            let mut host = Script {
                scenes: |_| Some(Scene::Guide),
                results: [Ok(hr), Ok(0)],
                ..Default::default()
            };
            let report = run(&mut host);
            assert!(!report.passed() && !report.desktop && !report.restored);
            assert_eq!(host.calls, [Scene::Guide]);
            assert!(report.to_string().contains(&format!("show=0x{hr:08X}")));
            assert!(host.now <= 4500);
        }
    }

    #[test]
    fn ambiguous_show_or_restore_and_failed_guards_are_never_retried() {
        for (results, calls) in [
            ([Ok(1), Ok(0)], 1),
            ([Err("Cancelled"), Ok(0)], 1),
            ([Ok(0), Ok(1)], 2),
            ([Ok(0), Err("Cancelled")], 2),
        ] {
            let mut host = Script {
                results,
                ..Default::default()
            };
            assert!(!run(&mut host).passed());
            assert_eq!(host.calls.len(), calls);
        }
    }

    #[test]
    fn missing_or_changed_button_reports_the_stage_and_stops() {
        for (results, field, calls) in [
            ([Err("NoButton"), Ok(0)], "show=NoButton", 1),
            ([Ok(0), Err("Disabled")], "restore=Disabled", 2),
        ] {
            let mut host = Script {
                results,
                ..Default::default()
            };
            let report = run(&mut host);
            assert!(report.interrupted && !report.passed());
            assert!(report.to_string().contains(field));
            assert_eq!(host.calls.len(), calls);
        }
    }

    #[test]
    fn minimized_guide_without_a_verified_desktop_never_authorizes_return() {
        let mut host = Script {
            change: Some((1_050, Some(Scene::Minimized))),
            ..Default::default()
        };
        let report = run(&mut host);
        assert!(report.minimized && !report.desktop && !report.passed());
        assert_eq!(host.calls, [Scene::Guide]);
        assert!(report.to_string().contains("restore=none"));
    }

    #[test]
    fn a_later_desktop_after_prolonged_focus_loss_cannot_trigger_restore() {
        let mut host = Script {
            scenes: |ms| {
                Some(match ms {
                    0..=1000 => Scene::Guide,
                    1001..=1700 => Scene::Minimized,
                    _ => Scene::Desktop(12),
                })
            },
            ..Default::default()
        };
        let report = run(&mut host);
        assert!(report.interrupted && report.minimized && !report.desktop);
        assert_eq!(host.calls, [Scene::Guide]);
    }

    #[test]
    fn focus_change_cancellation_and_replacement_prevent_the_next_request() {
        let peer = Scene::GuideBehind {
            window: 15,
            pid: 54,
        };
        for (change, calls) in [
            ((500, Some(peer)), 0),
            ((1_200, Some(peer)), 1),
            ((500, Some(Scene::Other)), 0),
            ((1_200, None), 1),
            ((1_200, Some(Scene::Guide)), 1),
            ((1_200, Some(Scene::Other)), 1),
            ((1_200, Some(Scene::Desktop(9))), 1),
        ] {
            let mut host = Script {
                change: Some(change),
                ..Default::default()
            };
            let report = run(&mut host);
            assert!(report.interrupted && !report.passed());
            assert_eq!(host.calls.len(), calls);
        }
    }

    #[test]
    fn accepted_restore_that_never_reopens_the_guide_is_not_a_match() {
        let mut host = Script {
            scenes: |ms| {
                Some(if ms <= 1000 {
                    Scene::Guide
                } else {
                    Scene::Desktop(2)
                })
            },
            ..Default::default()
        };
        let report = run(&mut host);
        assert!(!report.passed() && report.desktop && !report.restored);
        assert_eq!(host.calls.len(), 2);
    }
}
