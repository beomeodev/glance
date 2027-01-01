//! Observe a single desktop round trip without a device session. A shell
//! return code and a visible transition are separate observations.
use std::fmt;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Scene {
    Guide,
    // Opaque comparison token only, never included in the result.
    Desktop(usize),
    Other,
}

pub(crate) trait Host {
    fn now_ms(&self) -> u64;
    fn observe(&mut self) -> Option<Scene>;
    fn wait(&mut self);
    // Recheck the exact foreground and all guards immediately before COM.
    fn toggle(&mut self, from: Scene) -> Option<i32>;
}

#[derive(Default)]
pub(crate) struct Report {
    show: Option<i32>,
    desktop: bool,
    restore: Option<i32>,
    returned: bool,
    interrupted: bool,
}

impl Report {
    pub(crate) fn passed(&self) -> bool {
        self.show == Some(0)
            && self.desktop
            && self.restore == Some(0)
            && self.returned
            && !self.interrupted
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = |v: Option<i32>| v.map_or_else(|| "none".into(), |hr| format!("0x{hr:08X}"));
        write!(
            f,
            "Explorer ToggleDesktop | showHR={} desktopObserved={} | restoreHR={} guideReturned={} | interrupted={} result={}",
            code(self.show),
            self.desktop,
            code(self.restore),
            self.returned,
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
    report.show = Some(host.toggle(Scene::Guide)?);
    let mut seen = None;
    let until = host.now_ms() + 3_500;
    // No further request after an ambiguous HRESULT, transient desktop,
    // lost focus, or replacement of the desktop window.
    while host.now_ms() < until {
        let scene = host.observe()?;
        let now = host.now_ms();
        if now >= until {
            break;
        }
        if let Some((desktop, since)) = seen {
            if scene != desktop {
                return None;
            }
            if now >= since + 900 {
                report.desktop = true;
                if report.show != Some(0) {
                    return Some(());
                }
                report.restore = Some(host.toggle(desktop)?);
                break;
            }
        } else if let Scene::Desktop(_) = scene {
            seen = Some((scene, now));
        }
        host.wait();
    }
    if report.restore.is_none() {
        return Some(());
    }
    let until = host.now_ms() + 2_500;
    let mut back = None;
    while host.now_ms() < until {
        if host.observe()? == Scene::Guide {
            let now = host.now_ms();
            if now < until && now >= *back.get_or_insert(now) + 250 {
                report.returned = true;
                break;
            }
        } else {
            back = None;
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
        results: [Option<i32>; 2],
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
                results: [Some(0); 2],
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
        fn toggle(&mut self, from: Scene) -> Option<i32> {
            let hr = self.results[self.calls.len()];
            self.calls.push(from);
            hr
        }
    }

    #[test]
    fn needs_stable_desktop_and_restored_guide_without_logging_window_tokens() {
        let mut host = Script::default();
        let report = run(&mut host);
        assert!(report.passed());
        assert_eq!(host.calls, [Scene::Guide, Scene::Desktop(12345)]);
        assert!(host.now >= 2450);
        assert!(!report.to_string().contains("12345"));
    }

    #[test]
    fn pilot_4037194_s_false_or_s_ok_without_transition_never_toggles_again() {
        for hr in [1, 0, -1] {
            let mut host = Script {
                scenes: |_| Some(Scene::Guide),
                results: [Some(hr), Some(0)],
                ..Default::default()
            };
            let report = run(&mut host);
            assert!(!report.passed() && !report.desktop && !report.returned);
            assert_eq!(host.calls, [Scene::Guide]);
            assert!(report.to_string().contains(&format!("showHR=0x{hr:08X}")));
            assert!(host.now <= 4500);
        }
    }

    #[test]
    fn ambiguous_show_or_restore_and_failed_guards_are_never_retried() {
        for (results, calls) in [
            ([Some(1), Some(0)], 1),
            ([None, Some(0)], 1),
            ([Some(0), Some(1)], 2),
            ([Some(0), None], 2),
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
    fn focus_change_cancellation_and_replacement_prevent_the_next_request() {
        for (change, calls) in [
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
        assert!(!report.passed() && report.desktop && !report.returned);
        assert_eq!(host.calls.len(), 2);
    }
}
