//! Authorization for the existing interactive shell, independent of SSH port status.
//! All IDs are ephemeral generations assigned by the integration, never OS handles,
//! addresses, window titles, or the actual contents of the command line.
//! Zero is reserved for a missing observation, even when both snapshots agree.

use crate::config::Ssh;
use std::{fmt, io::Write};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub terminal_pane: u64,
    pub ssh_connection: u64,
    pub tty: u64,
    pub tmux_pane: u64,
}

/// Empty requires primary ZLE context, a zero-length buffer and no queued input,
/// selection, search, or other editing mode. Never infer this from screen text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ShellState {
    EmptyPrompt,
    Typing,
    PendingInput,
    Editing,
    Codex,
    Vim,
    Password,
    Running,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Shell {
    /// Trusted binding enrolled for the configured target on this connection.
    pub enrolled: Route,
    pub active: Route,
    /// True only for one verified route, without split panes or broadcast.
    pub single_pane: bool,
    /// Strictly increase within a binding, including after a nonempty buffer.
    /// Reserve i64::MAX for an exhausted zsh counter, never wrap it.
    pub prompt: u64,
    pub state: ShellState,
}

impl Shell {
    fn ready(self, policy: &Ssh) -> bool {
        policy.allow_co
            && !policy.host.is_empty()
            && (1..i64::MAX as u64).contains(&self.prompt)
            && self.active.terminal_pane != 0
            && self.active.ssh_connection != 0
            && self.active.tty != 0
            && self.active.tmux_pane != 0
            && self.single_pane
            && self.enrolled == self.active
            && self.state == ShellState::EmptyPrompt
    }
}

/// The keyboard captures the original route, prompt and policy at key down.
/// Multiple presses can target one prompt. Only CopyChannel may dispatch one.
#[derive(PartialEq, Eq)]
pub struct CopyRequest {
    count: u8,
    target: Shell,
    // Local only. Never send settings or host information on the control channel.
    policy: Ssh,
}

impl fmt::Debug for CopyRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CopyRequest").field(&self.count).finish()
    }
}

impl CopyRequest {
    pub(crate) fn new(count: u8, target: Shell, policy: &Ssh) -> Option<Self> {
        ((1..=5).contains(&count) && target.ready(policy)).then(|| Self {
            count,
            target,
            policy: policy.clone(),
        })
    }

    pub(crate) fn authorized(&self, current: &Ssh) -> bool {
        self.policy == *current
    }
}

enum Slot {
    Ready,
    Pending { count: u8, queued_ms: u64 },
    Spent,
    Closed,
}

/// Local, deterministic half of a single authenticated route. No transport.
/// The adapter supplies trusted observations, including every loss of readiness.
/// A new connection must have a new Route and a new channel.
pub struct CopyChannel {
    shell: Shell,
    policy: Ssh,
    slot: Slot,
}

impl CopyChannel {
    /// Trial limit on local queueing only. A receiver must enforce freshness
    /// independently of this clock, even when the foreground never changes.
    pub const MAX_QUEUE_MS: u64 = 500;

    pub fn open(shell: Shell, policy: &Ssh) -> Option<Self> {
        shell.ready(policy).then(|| Self {
            shell,
            policy: policy.clone(),
            slot: Slot::Ready,
        })
    }

    /// Pass None for loss of focus, lock, disconnect or agent takeover.
    /// After even transient editing, the old prompt can never be reused.
    pub fn observe(&mut self, current: Option<Shell>, policy: &Ssh) {
        let Some(shell) = current else {
            self.slot = Slot::Closed;
            return;
        };
        if matches!(self.slot, Slot::Closed)
            || self.policy != *policy
            || shell.enrolled != self.shell.enrolled
            || shell.active != self.shell.active
            || !shell.single_pane
            || shell.prompt < self.shell.prompt
            || shell.state == ShellState::Codex
        {
            self.slot = Slot::Closed;
            return;
        }
        if !shell.ready(policy) {
            self.slot = Slot::Spent;
        } else if shell.prompt > self.shell.prompt {
            self.slot = Slot::Ready;
        }
        self.shell = shell;
    }

    /// Queue immediately after resolution. A second competing press cancels
    /// both. Observing the same prompt again cannot extend the deadline.
    pub fn queue(&mut self, request: CopyRequest, now_ms: u64) -> bool {
        // Late requests from another generation cannot consume the new slot.
        if matches!(self.slot, Slot::Closed)
            || request.target != self.shell
            || !request.authorized(&self.policy)
        {
            return false;
        }
        if !matches!(self.slot, Slot::Ready) {
            self.slot = Slot::Spent;
            return false;
        }
        self.slot = Slot::Pending {
            count: request.count,
            queued_ms: now_ms,
        };
        true
    }

    /// Consume before attempting delivery. Never retry a failed write. Only
    /// the zero-padded decimal prompt, separator, count and LF leave this API.
    pub fn take_frame(
        &mut self,
        current: Option<Shell>,
        policy: &Ssh,
        now_ms: u64,
    ) -> Option<[u8; 23]> {
        self.observe(current, policy);
        let Slot::Pending { count, queued_ms } = self.slot else {
            return None;
        };
        self.slot = Slot::Spent;
        if now_ms.checked_sub(queued_ms)? >= Self::MAX_QUEUE_MS {
            return None;
        }
        let mut frame = [0; 23];
        writeln!(&mut frame[..], "{:020}/{count}", self.shell.prompt).ok()?;
        Some(frame)
    }
}
