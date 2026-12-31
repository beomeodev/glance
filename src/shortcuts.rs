//! Four fixed P5 actions. Sent means Windows accepted the input batch.
//! It says nothing about the resulting panel, microphone or playback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Shortcut {
    Snip,
    ClipboardHistory,
    Dictation,
    PlayPause,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Sent,
    Cancelled,
    Failed,
    ReleaseFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Key {
    Win,
    Shift,
    S,
    V,
    H,
    Media,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stroke {
    Down(Key),
    Up(Key),
}

impl Shortcut {
    // Every chord releases the same keys in reverse order.
    fn chord(self) -> &'static [Stroke] {
        use Key::*;
        use Stroke::*;
        match self {
            Self::Snip => &[Down(Win), Down(Shift), Down(S), Up(S), Up(Shift), Up(Win)],
            Self::ClipboardHistory => &[Down(Win), Down(V), Up(V), Up(Win)],
            Self::Dictation => &[Down(Win), Down(H), Up(H), Up(Win)],
            Self::PlayPause => &[Down(Media), Up(Media)],
        }
    }
}

fn dispatch(
    shortcut: Shortcut,
    held: impl Fn(Key) -> bool,
    permit: impl Fn() -> bool,
    mut write: impl FnMut(&[Stroke]) -> usize,
) -> Outcome {
    let chord = shortcut.chord();
    let Stroke::Down(target) = chord[chord.len() / 2 - 1] else {
        return Outcome::Failed;
    };
    if held(target) || !permit() {
        return Outcome::Cancelled;
    }
    let n = write(chord);
    if n == chord.len() {
        return Outcome::Sent;
    }
    if n == 0 || n > chord.len() {
        return Outcome::Failed;
    }
    // With a partial prefix, every still-down key has its matching Up in
    // this suffix. Never repeat a Down, even if the foreground changed.
    let unmatched = n.min(chord.len() - n);
    let release = &chord[chord.len() - unmatched..];
    if write(release) == unmatched {
        Outcome::Failed
    } else {
        Outcome::ReleaseFailed
    }
}

#[cfg(windows)]
pub(crate) fn send(shortcut: Shortcut, permit: impl Fn() -> bool) -> Outcome {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

    fn vk(key: Key) -> VIRTUAL_KEY {
        match key {
            Key::Win => VK_LWIN,
            Key::Shift => VK_SHIFT,
            Key::S => VK_S,
            Key::V => VK_V,
            Key::H => VK_H,
            Key::Media => VK_MEDIA_PLAY_PAUSE,
        }
    }

    let held = |target| {
        [
            VK_CONTROL,
            VK_MENU,
            VK_SHIFT,
            VK_LWIN,
            VK_RWIN,
            VK_ESCAPE,
            VK_LBUTTON,
            VK_RBUTTON,
            VK_MBUTTON,
            VK_XBUTTON1,
            VK_XBUTTON2,
            vk(target),
        ]
        .into_iter()
        // SAFETY: read only the current high bit for these specific keys.
        .any(|key| unsafe { GetAsyncKeyState(key.into()) } < 0)
    };
    dispatch(shortcut, held, permit, |strokes| {
        let mut inputs = [INPUT::default(); 6];
        for (input, &stroke) in inputs.iter_mut().zip(strokes) {
            let (key, mut flags) = match stroke {
                Stroke::Down(k) => (k, 0),
                Stroke::Up(k) => (k, KEYEVENTF_KEYUP),
            };
            if matches!(key, Key::Win | Key::Media) {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            *input = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk(key),
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            };
        }
        // SAFETY: pass only the initialized prefix and never more than the
        // stack buffer. SendInput cannot atomically bind it to the guide.
        let batch = &inputs[..strokes.len()];
        unsafe {
            SendInput(
                batch.len() as u32,
                batch.as_ptr(),
                size_of::<INPUT>() as i32,
            ) as usize
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Key::*;
    use Stroke::*;

    const CASES: [(Shortcut, &[Key]); 4] = [
        (Shortcut::Snip, &[Win, Shift, S]),
        (Shortcut::ClipboardHistory, &[Win, V]),
        (Shortcut::Dictation, &[Win, H]),
        (Shortcut::PlayPause, &[Media]),
    ];

    #[test]
    fn held_keys_and_lost_permission_cancel_before_any_input() {
        for (action, keys) in CASES {
            for (held, permitted) in [(true, true), (false, false)] {
                let result = dispatch(
                    action,
                    |target| {
                        assert_eq!(Some(&target), keys.last());
                        held
                    },
                    || permitted,
                    |_| panic!("cancelled"),
                );
                assert_eq!(result, Outcome::Cancelled);
            }
        }
    }

    #[test]
    fn each_prefix_releases_only_unmatched_keys_and_never_retries() {
        for (action, keys) in CASES {
            let full = keys.len() * 2;
            let expected: Vec<_> = keys
                .iter()
                .copied()
                .map(Down)
                .chain(keys.iter().rev().copied().map(Up))
                .collect();
            for prefix in 0..=full {
                let mut calls = 0;
                let mut down = Vec::new();
                let outcome = dispatch(
                    action,
                    |_| false,
                    || true,
                    |batch| {
                        calls += 1;
                        if calls == 1 {
                            assert_eq!(batch, expected);
                        } else {
                            assert!(batch.iter().all(|s| matches!(s, Up(_))));
                        }
                        let n = if calls == 1 { prefix } else { batch.len() };
                        for &stroke in &batch[..n] {
                            match stroke {
                                Down(k) => down.push(k),
                                Up(k) => assert_eq!(down.pop(), Some(k)),
                            }
                        }
                        n
                    },
                );
                assert!(down.is_empty());
                assert_eq!(calls, if prefix == 0 || prefix == full { 1 } else { 2 });
                assert_eq!(
                    outcome,
                    if prefix == full {
                        Outcome::Sent
                    } else {
                        Outcome::Failed
                    }
                );
            }
        }
    }

    #[test]
    fn incomplete_cleanup_is_reported_and_never_repeated() {
        for (action, keys) in CASES {
            let mut replies = [keys.len(), keys.len() - 1].into_iter();
            assert_eq!(
                dispatch(action, |_| false, || true, |_| replies.next().unwrap()),
                Outcome::ReleaseFailed
            );
            assert_eq!(replies.next(), None);
        }
    }
}
