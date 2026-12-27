//! Display only. Emits at most one pending TCP probe, never a shell capability.
use crate::config::Ssh;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    #[default]
    Unknown,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Probe {
    serial: u64,
    pub deadline_ms: u64,
}

#[derive(Default)]
pub struct Reachability {
    target: Option<Ssh>,
    next_ms: u64,
    serial: u64,
    pending: Option<Probe>,
    failures: u8,
    status: Status,
}

impl Reachability {
    /// Caller cancels any old transport work on reconfiguration.
    pub fn configure(&mut self, ssh: &Ssh, now: u64) {
        *self = Self {
            target: (!ssh.host.is_empty()).then(|| ssh.clone()),
            next_ms: now,
            serial: self.serial,
            ..Self::default()
        };
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn wake_ms(&self) -> Option<u64> {
        self.target.as_ref()?;
        Some(self.pending.map_or(self.next_ms, |p| p.deadline_ms))
    }

    /// One call per deadline, no catch-up bursts. The adapter owns DNS and TCP timeouts.
    pub fn tick(&mut self, now: u64) -> Option<(Probe, &str, u16)> {
        if now < self.wake_ms()? {
            return None;
        }
        if let Some(p) = self.pending {
            self.finish(p, false, now);
        }
        if now < self.next_ms {
            return None;
        }
        let cfg = self.target.as_ref()?;
        self.serial += 1;
        let probe = Probe {
            serial: self.serial,
            deadline_ms: now.saturating_add(cfg.timeout_ms),
        };
        self.next_ms = now.saturating_add(cfg.period_seconds * 1000);
        self.pending = Some(probe);
        Some((probe, &cfg.host, cfg.port))
    }

    pub fn finish(&mut self, probe: Probe, connected: bool, now: u64) {
        if self.pending != Some(probe) {
            return;
        }
        self.pending = None;
        if connected && now < probe.deadline_ms {
            self.status = Status::Up;
            self.failures = 0;
        } else {
            self.failures = self.failures.saturating_add(1);
            if self.failures >= self.target.as_ref().unwrap().failure_threshold {
                self.status = Status::Down;
            }
        }
    }
}
