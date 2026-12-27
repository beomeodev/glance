//! Authorization for the existing interactive shell, independent of SSH port status.
//! All IDs are ephemeral generations assigned by the integration, never OS handles,
//! addresses, window titles, or the actual contents of the command line.
//! Zero is reserved for a missing observation, even when both snapshots agree.

use crate::config::Ssh;
use std::fmt;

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
    /// Rotate on every prompt and on loss of readiness, including a nonempty buffer.
    pub prompt: u64,
    pub state: ShellState,
}

/// One-shot, bound request. The wire payload needs just the count and prompt ID.
/// A future transport must bind the route and discard expired or replayed messages.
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
        ((1..=5).contains(&count)
            && policy.allow_co
            && !policy.host.is_empty()
            && target.prompt != 0
            && target.active.terminal_pane != 0
            && target.active.ssh_connection != 0
            && target.active.tty != 0
            && target.active.tmux_pane != 0
            && target.single_pane
            && target.enrolled == target.active
            && target.state == ShellState::EmptyPrompt)
            .then(|| Self {
                count,
                target,
                policy: policy.clone(),
            })
    }

    pub(crate) fn authorized(&self, current: &Ssh) -> bool {
        self.policy == *current
    }

    /// Receiver-side recheck at the point of dispatch. None also covers disconnects.
    pub fn accept(self, current: Option<Shell>, policy: &Ssh) -> Option<u8> {
        (current == Some(self.target) && self.authorized(policy)).then_some(self.count)
    }
}
