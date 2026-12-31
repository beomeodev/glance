use glance::config::{Config, NormalAction};
use glance::input::{
    Action, Direction, Foreground, Keyboard, Keys, MAX_HOLD_MS, Mouse, MouseButtons, volume,
};
use glance::session::{CopyChannel, CopyRequest, Route, Shell, ShellState};

const NORMAL: Foreground = Foreground::Normal(1);
const ROUTE: Route = Route {
    terminal_pane: 10,
    ssh_connection: 20,
    tty: 30,
    tmux_pane: 40,
};
const READY: Shell = Shell {
    enrolled: ROUTE,
    active: ROUTE,
    single_pane: true,
    prompt: 50,
    state: ShellState::EmptyPrompt,
};

fn terminal(shell: Shell) -> Foreground {
    Foreground::Terminal(2, Some(shell))
}

fn enabled() -> Config {
    let mut cfg = Config::default();
    cfg.ssh.host = "mock.invalid".into();
    cfg.ssh.allow_co = true;
    cfg
}

fn press(cfg: &Config, i: usize, at_down: Foreground, before_action: Foreground) -> Option<Action> {
    let mut k = Keyboard::default();
    let id = k.connect();
    k.keys(id, Keys::default(), at_down, &cfg.ssh);
    let mut keys = Keys::default();
    keys.g[i] = true;
    let edge = k.keys(id, keys, at_down, &cfg.ssh).pop().unwrap();
    k.resolve(edge, before_action, cfg)
}

fn dispatch(request: CopyRequest, current: Option<Shell>, cfg: &Config) -> Option<u8> {
    let mut channel = CopyChannel::open(READY, &enabled().ssh).unwrap();
    assert!(channel.queue(request, 10));
    channel
        .take_frame(current, &cfg.ssh, 11)
        .map(|frame| frame[21] - b'0')
}

#[test]
fn profiles_and_unassigned() {
    use NormalAction::*;
    let mut cfg = enabled();
    let actions = [Chatgpt, Terminal, Snip, ClipboardHistory, Dictation];
    let fg = terminal(READY);
    for (i, action) in actions.into_iter().enumerate() {
        // A background terminal must not change the Normal mapping.
        assert_eq!(press(&cfg, i, NORMAL, NORMAL), Some(Action::Normal(action)));
        let Some(Action::Copy(request)) = press(&cfg, i, fg, fg) else {
            panic!()
        };
        assert_eq!(dispatch(request, Some(READY), &cfg), Some(i as u8 + 1));
    }
    assert_eq!(press(&cfg, 5, NORMAL, NORMAL), Some(Action::Normal(Crown)));
    assert!(press(&cfg, 5, fg, fg).is_none());
    cfg.actions.normal[5] = None;
    assert!(press(&cfg, 5, NORMAL, NORMAL).is_none());
    cfg.actions.normal[5] = Snip;
    cfg.actions.normal[0] = None;
    assert_eq!(press(&cfg, 5, NORMAL, NORMAL), Some(Action::Normal(Snip)));
    assert!(press(&cfg, 5, fg, fg).is_none());
    assert!(press(&cfg, 0, NORMAL, NORMAL).is_none());
}

#[test]
fn ambiguous_or_changed_focus_and_unlinked_sessions_do_nothing() {
    let fg = terminal(READY);
    let mut cfg = Config::default();
    assert!(press(&cfg, 0, fg, fg).is_none());
    cfg.ssh.allow_co = true;
    assert!(press(&cfg, 0, fg, fg).is_none());
    cfg.ssh.allow_co = false;
    cfg.ssh.host = "mock.invalid".into();
    assert!(press(&cfg, 0, fg, fg).is_none());
    cfg.ssh.allow_co = true;
    let unknown = Foreground::Unknown;
    let local = Foreground::Terminal(2, None);
    for (down, dispatch) in [
        (NORMAL, Foreground::Normal(2)),
        (NORMAL, fg),
        (fg, NORMAL),
        (NORMAL, local),
        (local, NORMAL),
        (unknown, unknown),
        (unknown, NORMAL),
        (NORMAL, unknown),
        (local, local),
        (local, fg),
        (fg, local),
        (fg, Foreground::Terminal(3, Some(READY))),
    ] {
        for i in 0..6 {
            assert_eq!(press(&cfg, i, down, dispatch), None);
        }
    }
}

#[test]
fn copy_rechecks_shell_at_down_resolution_and_frame_creation() {
    let cfg = enabled();
    let fg = terminal(READY);
    let mut blocked = vec![Shell {
        single_pane: false,
        ..READY
    }];
    blocked.push(Shell { prompt: 0, ..READY });
    for missing in [
        Route {
            terminal_pane: 0,
            ..ROUTE
        },
        Route {
            ssh_connection: 0,
            ..ROUTE
        },
        Route { tty: 0, ..ROUTE },
        Route {
            tmux_pane: 0,
            ..ROUTE
        },
    ] {
        blocked.push(Shell {
            enrolled: missing,
            active: missing,
            ..READY
        });
    }
    for active in [
        Route {
            terminal_pane: 11,
            ..ROUTE
        },
        Route {
            ssh_connection: 21,
            ..ROUTE
        },
        Route { tty: 31, ..ROUTE },
        Route {
            tmux_pane: 41,
            ..ROUTE
        },
    ] {
        blocked.push(Shell { active, ..READY });
    }
    for state in [
        ShellState::Typing,
        ShellState::PendingInput,
        ShellState::Editing,
        ShellState::Codex,
        ShellState::Vim,
        ShellState::Password,
        ShellState::Running,
        ShellState::Unknown,
    ] {
        blocked.push(Shell { state, ..READY });
    }

    for shell in blocked {
        let other = terminal(shell);
        for i in 0..5 {
            assert_eq!(press(&cfg, i, other, other), None);
            assert_eq!(press(&cfg, i, other, fg), None);
            assert_eq!(press(&cfg, i, fg, other), None);
            let Some(Action::Copy(request)) = press(&cfg, i, fg, fg) else {
                panic!()
            };
            assert_eq!(dispatch(request, Some(shell), &cfg), None);
        }
    }
    let next = Shell {
        prompt: 51,
        ..READY
    };
    assert_eq!(press(&cfg, 0, fg, terminal(next)), None);
    for current in [Some(next), None] {
        let Some(Action::Copy(request)) = press(&cfg, 0, fg, fg) else {
            panic!()
        };
        assert_eq!(dispatch(request, current, &cfg), None);
    }
}

#[test]
fn keyboard_edges_and_device_generation() {
    let cfg = Config::default();
    let mut k = Keyboard::default();
    let id = k.connect();
    let released = Keys::default();
    let mut down = released;
    down.g[0] = true;
    down.dial = true;
    assert!(k.keys(id, down, NORMAL, &cfg.ssh).is_empty());
    assert!(k.keys(id, released, NORMAL, &cfg.ssh).is_empty());
    let edges = k.keys(id, down, NORMAL, &cfg.ssh);
    assert!(k.keys(id, down, NORMAL, &cfg.ssh).is_empty());
    assert!(k.keys(id, down, terminal(READY), &cfg.ssh).is_empty());
    let actions: Vec<_> = edges
        .into_iter()
        .filter_map(|p| k.resolve(p, NORMAL, &cfg))
        .collect();
    assert_eq!(
        actions,
        [Action::Normal(NormalAction::Chatgpt), Action::PlayPause]
    );

    k.keys(id, released, NORMAL, &cfg.ssh);
    let pending = k.keys(id, down, NORMAL, &cfg.ssh).pop().unwrap();
    k.disconnect();
    assert!(k.keys(id, released, NORMAL, &cfg.ssh).is_empty());
    let next = k.connect();
    assert_eq!(k.resolve(pending, NORMAL, &cfg), None);
    assert!(k.keys(next, down, NORMAL, &cfg.ssh).is_empty());
    assert!(k.keys(id, released, NORMAL, &cfg.ssh).is_empty());
    assert!(k.keys(next, down, NORMAL, &cfg.ssh).is_empty());
    k.keys(next, released, NORMAL, &cfg.ssh);
    assert_eq!(k.keys(next, down, NORMAL, &cfg.ssh).len(), 2);
}

#[test]
fn dial_direction_zero_and_stale_turn() {
    let a = Config::default().actions;
    let mut k = Keyboard::default();
    let id = k.connect();
    assert_eq!(k.turn(id, 1, &a), Some(Action::Scroll(-3)));
    assert_eq!(k.turn(id, -2, &a), Some(Action::Scroll(6)));
    assert_eq!(k.turn(id, 0, &a), None);
    k.disconnect();
    assert_eq!(k.turn(id, 1, &a), None);
    k.connect();
    assert_eq!(k.turn(id, 1, &a), None);
}

#[test]
fn volume_ladder_all_integer_inputs() {
    for p in 0..=100 {
        let up = match p {
            0..=9 => p + 1,
            10..=98 => p + 2,
            _ => 100,
        };
        let down = match p {
            0 => 0,
            1..=11 => p - 1,
            _ => p - 2,
        };
        assert_eq!(volume(p, Direction::Up), up);
        assert_eq!(volume(p, Direction::Down), down);
    }
}

const RELEASED: MouseButtons = MouseButtons {
    front: false,
    back: false,
    thumb: false,
};
const FRONT: MouseButtons = MouseButtons {
    front: true,
    ..RELEASED
};
const BACK: MouseButtons = MouseButtons {
    back: true,
    ..RELEASED
};
const BOTH: MouseButtons = MouseButtons {
    front: true,
    back: true,
    ..RELEASED
};

#[test]
fn mouse_repeat_boundaries_and_thumb_are_independent() {
    let settings = Config::default().mouse;
    let mut m = Mouse::default();
    let id = m.connect();
    assert!(m.buttons(id, RELEASED, 0, &settings).is_empty());
    assert_eq!(
        m.buttons(id, FRONT, 1, &settings),
        [Action::Volume(Direction::Up)]
    );
    let thumb = MouseButtons {
        thumb: true,
        ..FRONT
    };
    assert_eq!(m.buttons(id, thumb, 2, &settings), [Action::Desktop]);
    assert!(m.buttons(id, thumb, 3, &settings).is_empty());
    assert!(m.buttons(id, FRONT, 4, &settings).is_empty());
    assert_eq!(m.buttons(id, thumb, 5, &settings), [Action::Desktop]);
    assert_eq!(m.deadline_ms(), Some(351));
    assert_eq!(m.tick(id, 350), None);
    assert_eq!(m.tick(id, 351), Some(Action::Volume(Direction::Up)));
    assert_eq!(m.tick(id, 445), None);
    assert_eq!(m.tick(id, 446), Some(Action::Volume(Direction::Up)));
    assert_eq!(m.tick(id, 1000), Some(Action::Volume(Direction::Up)));
    assert_eq!(m.tick(id, 1000), None);
    assert_eq!(m.deadline_ms(), Some(1095));
    m.buttons(id, RELEASED, 1094, &settings);
    assert_eq!(m.tick(id, 1095), None);
    assert_eq!(m.deadline_ms(), None);
    assert_eq!(
        m.buttons(id, BACK, 1100, &settings),
        [Action::Volume(Direction::Down)]
    );
    assert_eq!(m.tick(id, 1450), Some(Action::Volume(Direction::Down)));
}

#[test]
fn simultaneous_buttons_error_or_output_switch_require_new_press() {
    let settings = Config::default().mouse;
    let mut m = Mouse::default();
    let id = m.connect();
    m.buttons(id, RELEASED, 0, &settings);
    for (t, first, expected) in [
        (10, BOTH, vec![]),
        (510, FRONT, vec![Action::Volume(Direction::Up)]),
    ] {
        let effects = m.buttons(id, first, t, &settings);
        assert_eq!(effects, expected);
        assert!(m.buttons(id, BOTH, t + 1, &settings).is_empty());
        assert_eq!(m.deadline_ms(), None);
        assert!(m.buttons(id, BACK, t + 2, &settings).is_empty());
        assert_eq!(m.tick(id, t + 400), None);
        m.buttons(id, RELEASED, t + 401, &settings);
    }
    m.buttons(id, FRONT, 1000, &settings);
    assert!(m.deadline_ms().is_some());
    m.cancel_repeat(); // output change or audio error
    assert!(m.buttons(id, FRONT, 1001, &settings).is_empty());
    assert_eq!(m.tick(id, 1350), None);
    assert_eq!(m.deadline_ms(), None);
}

#[test]
fn lost_release_timeout_and_reconnect_after_lock_or_disconnect() {
    let settings = Config::default().mouse;
    let mut m = Mouse::default();
    let id = m.connect();
    m.buttons(id, RELEASED, 0, &settings);
    m.buttons(id, BACK, 0, &settings);
    assert_eq!(
        m.tick(id, MAX_HOLD_MS - 1),
        Some(Action::Volume(Direction::Down))
    );
    assert_eq!(m.deadline_ms(), Some(MAX_HOLD_MS));
    assert_eq!(m.tick(id, MAX_HOLD_MS), None);
    assert_eq!(m.deadline_ms(), None);

    let t = MAX_HOLD_MS + 1;
    m.buttons(id, RELEASED, t, &settings);
    m.buttons(id, FRONT, t + 1, &settings);
    m.disconnect();
    assert_eq!(m.tick(id, t + 351), None);
    let next = m.connect();
    assert!(m.buttons(next, FRONT, t + 400, &settings).is_empty());
    assert!(m.buttons(id, RELEASED, t + 401, &settings).is_empty());
    assert!(m.buttons(next, FRONT, t + 402, &settings).is_empty());
    assert_eq!(m.tick(next, t + 750), None);
    m.buttons(next, RELEASED, t + 751, &settings);
    m.buttons(next, FRONT, t + 752, &settings);
    assert_eq!(m.tick(id, t + 1102), None);
    assert_eq!(m.tick(next, t + 1102), Some(Action::Volume(Direction::Up)));
}

#[test]
fn queued_copy_is_invalidated_by_policy_changes() {
    let original = enabled();
    let fg = terminal(READY);
    let mut revoked = original.clone();
    revoked.ssh.allow_co = false;
    let mut redirected = original.clone();
    redirected.ssh.host = "other.invalid".into();
    let mut port = original.clone();
    port.ssh.port += 1;
    for changed in [revoked, redirected, port] {
        let mut k = Keyboard::default();
        let id = k.connect();
        k.keys(id, Keys::default(), fg, &original.ssh);
        let mut down = Keys::default();
        down.g[0] = true;
        let edge = k.keys(id, down, fg, &original.ssh).pop().unwrap();
        assert_eq!(k.resolve(edge, fg, &changed), None);
        let Some(Action::Copy(request)) = press(&original, 0, fg, fg) else {
            panic!()
        };
        assert!(!format!("{request:?}").contains("invalid"));
        assert_eq!(dispatch(request, Some(READY), &changed), None);
    }
}

#[path = "input/copy_channel.rs"]
mod copy_channel;
