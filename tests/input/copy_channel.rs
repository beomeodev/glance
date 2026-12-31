use super::*;

fn request(shell: Shell, key: usize) -> CopyRequest {
    let fg = terminal(shell);
    let Some(Action::Copy(req)) = press(&enabled(), key - 1, fg, fg) else {
        panic!("no copy request for G{key}");
    };
    req
}

#[test]
fn one_frame_per_generation_even_for_independent_presses() {
    let cfg = enabled();
    let mut channel = CopyChannel::open(READY, &cfg.ssh).unwrap();
    for prompt in [READY.prompt, 51, i64::MAX as u64 - 1] {
        let shell = Shell { prompt, ..READY };
        channel.observe(Some(shell), &cfg.ssh);
        assert!(channel.queue(request(shell, 1), 0));
        let frame = channel.take_frame(Some(shell), &cfg.ssh, 1).unwrap();
        assert_eq!(frame, format!("{prompt:020}/1\n").as_bytes());
        channel.observe(Some(shell), &cfg.ssh);
        assert!(!channel.queue(request(shell, 2), 2));
        assert_eq!(channel.take_frame(Some(shell), &cfg.ssh, 3), None);
    }
}

#[test]
fn a_delayed_request_cannot_spend_a_newer_prompt() {
    let policy = enabled().ssh;
    for prompt in [0, i64::MAX as u64, u64::MAX] {
        let invalid = Shell { prompt, ..READY };
        assert!(CopyChannel::open(invalid, &policy).is_none());
        assert!(press(&enabled(), 0, terminal(invalid), terminal(invalid)).is_none());
    }
    let next = Shell {
        prompt: 51,
        ..READY
    };
    let mut channel = CopyChannel::open(READY, &policy).unwrap();
    assert!(channel.queue(request(READY, 1), 0));
    channel.observe(Some(next), &policy);
    assert!(channel.take_frame(Some(next), &policy, 1).is_none());
    assert!(!channel.queue(request(READY, 3), 2));
    assert!(channel.queue(request(next, 5), 3));
    assert!(!channel.queue(request(READY, 2), 4));
    assert_eq!(
        channel.take_frame(Some(next), &policy, 5),
        Some(*b"00000000000000000051/5\n")
    );
}

#[test]
fn expiry_clock_reversal_and_competing_keys_discard_the_slot() {
    let policy = enabled().ssh;
    for (now, ok) in [
        (9, false),
        (10, true),
        (509, true),
        (510, false),
        (u64::MAX, false),
    ] {
        let mut channel = CopyChannel::open(READY, &policy).unwrap();
        assert!(channel.queue(request(READY, 1), 10));
        channel.observe(Some(READY), &policy);
        assert_eq!(channel.take_frame(Some(READY), &policy, now).is_some(), ok);
        assert!(!channel.queue(request(READY, 1), now));
    }
    for second in [1, 5] {
        let mut channel = CopyChannel::open(READY, &policy).unwrap();
        assert!(channel.queue(request(READY, 1), 10));
        assert!(!channel.queue(request(READY, second), 11));
        assert!(channel.take_frame(Some(READY), &policy, 12).is_none());
    }
}

#[test]
fn editing_and_returning_to_empty_requires_a_fresh_prompt() {
    let policy = enabled().ssh;
    for state in [
        ShellState::Typing,
        ShellState::PendingInput,
        ShellState::Editing,
        ShellState::Running,
        ShellState::Vim,
        ShellState::Password,
        ShellState::Unknown,
    ] {
        let busy = Shell { state, ..READY };
        assert!(CopyChannel::open(busy, &policy).is_none());
        let mut channel = CopyChannel::open(READY, &policy).unwrap();
        assert!(channel.queue(request(READY, 3), 1));
        channel.observe(Some(busy), &policy);
        assert!(channel.take_frame(Some(READY), &policy, 2).is_none());
        assert!(!channel.queue(request(READY, 3), 2));
        let next = Shell {
            prompt: 51,
            ..READY
        };
        channel.observe(Some(next), &policy);
        assert!(channel.queue(request(next, 5), 3));
        assert!(channel.take_frame(Some(next), &policy, 4).is_some());
    }
}

#[test]
fn an_interrupted_binding_cannot_be_revived_by_prompt_updates() {
    let policy = enabled().ssh;
    let mut revoked = policy.clone();
    revoked.allow_co = false;
    assert!(CopyChannel::open(READY, &revoked).is_none());
    for (route, config) in [
        (None, &policy),
        (Some(READY), &revoked),
        (
            Some(Shell {
                state: ShellState::Codex,
                ..READY
            }),
            &policy,
        ),
        (
            Some(Shell {
                prompt: 49,
                ..READY
            }),
            &policy,
        ),
        (
            Some(Shell {
                single_pane: false,
                ..READY
            }),
            &policy,
        ),
        (
            Some(Shell {
                active: Route { tty: 301, ..ROUTE },
                ..READY
            }),
            &policy,
        ),
    ] {
        let mut channel = CopyChannel::open(READY, &policy).unwrap();
        assert!(channel.queue(request(READY, 1), 10));
        channel.observe(route, config);
        assert!(channel.take_frame(Some(READY), &policy, 11).is_none());
        let next = Shell {
            prompt: 51,
            ..READY
        };
        channel.observe(Some(next), &policy);
        assert!(!channel.queue(request(next, 1), 12));
    }
}

#[test]
fn valid_requests_from_a_different_binding_are_rejected() {
    let policy = enabled().ssh;
    let other = Route {
        ssh_connection: 21,
        ..ROUTE
    };
    let foreign = Shell {
        enrolled: other,
        active: other,
        ..READY
    };
    let mut changed = policy.clone();
    changed.port += 1;
    for (shell, settings) in [(foreign, &policy), (READY, &changed)] {
        let mut channel = CopyChannel::open(shell, settings).unwrap();
        assert!(!channel.queue(request(READY, 1), 0));
        assert!(channel.take_frame(Some(shell), settings, 1).is_none());
    }
}

#[test]
fn a_chord_in_a_linked_terminal_never_generates_copy_frames() {
    let cfg = enabled();
    let fg = terminal(READY);
    for other in 1..=6 {
        let mut keyboard = Keyboard::default();
        let generation = keyboard.connect();
        keyboard.keys(generation, Keys::default(), fg, &cfg.ssh);
        let mut keys = Keys::default();
        keys.g[0] = true;
        if other == 6 {
            keys.dial = true;
        } else {
            keys.g[other] = true;
        }
        let mut actions = keyboard
            .keys(generation, keys, fg, &cfg.ssh)
            .into_iter()
            .filter_map(|edge| keyboard.resolve(edge, fg, &cfg));
        assert!(!actions.any(|action| matches!(action, Action::Copy(_))));
    }
}
#[test]
fn keyboard_to_copy_frames() {
    let cfg = enabled();
    let mut keyboard = Keyboard::default();
    let generation = keyboard.connect();
    let mut shell = Shell {
        prompt: 101,
        ..READY
    };
    let mut channel = CopyChannel::open(shell, &cfg.ssh).unwrap();
    let mut bytes = Vec::new();
    keyboard.keys(generation, Keys::default(), terminal(shell), &cfg.ssh);
    for (tick, n) in [4, 2, 5, 1, 3].into_iter().enumerate() {
        let fg = terminal(shell);
        let mut down = Keys::default();
        down.g[n - 1] = true;
        let mut edges = keyboard.keys(generation, down, fg, &cfg.ssh);
        assert_eq!(edges.len(), 1);
        assert!(keyboard.keys(generation, down, fg, &cfg.ssh).is_empty());
        assert!(
            keyboard
                .keys(generation, Keys::default(), fg, &cfg.ssh)
                .is_empty()
        );
        let Some(Action::Copy(req)) = keyboard.resolve(edges.pop().unwrap(), fg, &cfg) else {
            panic!("expected a single copy action");
        };
        let now = tick as u64 * 1000;
        assert!(channel.queue(req, now));
        let frame = channel.take_frame(Some(shell), &cfg.ssh, now + 1).unwrap();
        assert_eq!(frame, format!("{:020}/{n}\n", shell.prompt).as_bytes());
        bytes.extend_from_slice(&frame);
        shell.prompt += 1;
        channel.observe(Some(shell), &cfg.ssh);
    }
    assert_eq!(bytes.len(), 115);
    #[cfg(unix)]
    if std::env::var_os("GLANCE_TEST_ZLE").as_deref() == Some(std::ffi::OsStr::new("1")) {
        run_fixture("tests/zle_smoke.py", &bytes, None);
        if let Some(source) = std::env::var_os("GLANCE_TEST_COPYOUT_SOURCE") {
            run_fixture("tests/copyout_tmux.py", &bytes, Some(source));
        }
    }
}

#[cfg(unix)]
fn run_fixture(script: &str, frames: &[u8], source: Option<std::ffi::OsString>) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut python = Command::new("python3");
    python.args([script, "--rust-frames"]).stdin(Stdio::piped());
    if let Some(path) = source {
        python.arg("--source").arg(path);
    }
    let mut child = python.spawn().unwrap();
    child.stdin.take().unwrap().write_all(frames).unwrap();
    assert!(child.wait().unwrap().success(), "{script} failed");
}
