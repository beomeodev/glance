//! One short Terminal dry run. Window identity can select the Terminal
//! profile, but cannot prove which tab, pane or shell receives input.
use crate::input::Foreground;

// Local equality keys only. The UIA probe borrows a root and process
// for a single comparison. A notification also invalidates a round trip between reads.
#[derive(Clone, Copy, Eq, PartialEq)]
struct Stamp {
    root: usize,
    focus: usize,
    process: u32,
    thread: u32,
    focus_thread: u32,
    guide_epoch: u64,
    notices: u32,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Role {
    Guide,
    Terminal,
    Other,
}

#[derive(Default)]
struct History {
    last: Option<(Stamp, Role)>,
    generation: u64,
}

impl History {
    fn update(&mut self, next: Option<(Stamp, Role)>) -> Foreground {
        if self.last != next {
            self.generation = self.generation.wrapping_add(1).max(1);
            self.last = next;
        }
        match next {
            Some((_, Role::Guide)) => Foreground::Normal(self.generation),
            Some((_, Role::Terminal)) => Foreground::Terminal(self.generation, None),
            _ => Foreground::Unknown,
        }
    }
}

#[cfg(windows)]
pub(in crate::windows) use observer::ForegroundObserver;

#[cfg(windows)]
mod observer {
    use super::super::native::{Target, owner};
    use super::*;
    use std::{cell::Cell, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::{ERROR_BUSY, ERROR_HOOK_NOT_INSTALLED, HWND},
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            Input::KeyboardAndMouse::IsWindowEnabled,
            WindowsAndMessaging::{
                EVENT_SYSTEM_FOREGROUND, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE,
                GUI_SYSTEMMENUMODE, GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, IsChild,
                IsIconic, IsWindowVisible, WINEVENT_OUTOFCONTEXT,
            },
        },
    };

    // Out-of-context delivery runs on the installing thread during its
    // message pump. Never call window APIs or inspect foreign data here.
    thread_local! {
        static WATCH: Cell<(HWINEVENTHOOK, u32)> = const { Cell::new((null_mut(), 0)) };
    }

    unsafe extern "system" fn changed(
        hook: HWINEVENTHOOK,
        event: u32,
        _: HWND,
        _: i32,
        _: i32,
        _: u32,
        _: u32,
    ) {
        let _ = WATCH.try_with(|watch| {
            let (active, count) = watch.get();
            if active == hook && event == EVENT_SYSTEM_FOREGROUND {
                watch.set((active, count.wrapping_add(1)));
            }
        });
    }

    // The raw hook keeps this observer on its owning thread. The retained
    // process handle is dropped on a different, lost or invalid foreground.
    pub(in crate::windows) struct ForegroundObserver {
        hook: HWINEVENTHOOK,
        history: History,
        target: Option<Target>,
    }

    impl ForegroundObserver {
        pub(in crate::windows) fn start() -> Result<Self, u32> {
            if !WATCH.get().0.is_null() {
                return Err(ERROR_BUSY);
            }
            // SAFETY: static callback, no DLL or user pointer, one event
            // type only. Include the guide's own activation on the way back.
            let hook = unsafe {
                SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    null_mut(),
                    Some(changed),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                )
            };
            if hook.is_null() {
                return Err(ERROR_HOOK_NOT_INSTALLED);
            }
            WATCH.set((hook, 0));
            Ok(Self {
                hook,
                history: History::default(),
                target: None,
            })
        }

        pub(in crate::windows) fn notices(&self) -> u32 {
            WATCH.get().1
        }

        fn stamp(&self, front: HWND, guide_epoch: u64) -> Option<Stamp> {
            let mut gui = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: GUI thread zero selects the current foreground queue.
            // Reject transient, modal and captured input. A XAML focus child
            // must belong to the same process and actual window hierarchy.
            unsafe {
                if front.is_null()
                    || GetGUIThreadInfo(0, &mut gui) == 0
                    || gui.hwndActive != front
                    || gui.hwndFocus.is_null()
                    || !gui.hwndCapture.is_null()
                    || gui.flags
                        & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)
                        != 0
                    || IsWindowVisible(front) == 0
                    || IsWindowEnabled(front) == 0
                    || IsIconic(front) != 0
                    || (gui.hwndFocus != front && IsChild(front, gui.hwndFocus) == 0)
                {
                    return None;
                }
                let (process, thread) = owner(front)?;
                let (focus_process, focus_thread) = owner(gui.hwndFocus)?;
                if process != focus_process || GetForegroundWindow() != front {
                    return None;
                }
                Some(Stamp {
                    root: front.addr(),
                    focus: gui.hwndFocus.addr(),
                    process,
                    thread,
                    focus_thread,
                    guide_epoch,
                    notices: self.notices(),
                })
            }
        }

        /// Internal probe arguments only. Never log or persist them.
        pub(in crate::windows) fn terminal_target(&mut self) -> Option<crate::pane_trial::Target> {
            let Foreground::Terminal(generation, None) = self.observe(null_mut(), 0, true) else {
                return None;
            };
            let (stamp, Role::Terminal) = self.history.last? else {
                return None;
            };
            Some(crate::pane_trial::Target {
                root: stamp.root,
                pid: stamp.process,
                generation,
                focus: stamp.focus,
            })
        }

        pub(in crate::windows) fn observe(
            &mut self,
            guide: HWND,
            guide_epoch: u64,
            refresh: bool,
        ) -> Foreground {
            // SAFETY: borrow the foreground handle and recheck after lookup.
            let front = unsafe { GetForegroundWindow() };
            let Some(stamp) = self.stamp(front, guide_epoch) else {
                self.target = None;
                return self.history.update(None);
            };
            let role = if front == guide {
                self.target = None;
                if stamp.process == std::process::id() && stamp.focus == stamp.root {
                    Role::Guide
                } else {
                    Role::Other
                }
            } else {
                // Recheck the package and image on HID packets, not on every
                // idle guide repaint. Keep the old process alive for lookup.
                let previous = self.history.last;
                if refresh || previous.is_none_or(|(old, _)| old != stamp) {
                    self.target = Target::terminal(front);
                } else if self.target.as_ref().is_some_and(|t| !t.valid()) {
                    self.target = None;
                    return self.history.update(None);
                }
                if self.target.is_some() {
                    Role::Terminal
                } else {
                    Role::Other
                }
            };
            if self.stamp(front, guide_epoch) != Some(stamp) {
                self.target = None;
                return self.history.update(None);
            }
            self.history.update(Some((stamp, role)))
        }
    }

    impl Drop for ForegroundObserver {
        fn drop(&mut self) {
            WATCH.set((null_mut(), 0));
            // SAFETY: sole registration, same thread as start().
            unsafe {
                UnhookWinEvent(self.hook);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOCUS: Stamp = Stamp {
        root: 10,
        focus: 11,
        process: 12,
        thread: 13,
        focus_thread: 14,
        guide_epoch: 0,
        notices: 0,
    };

    #[test]
    fn only_the_guide_can_select_normal_and_terminal_is_never_enrolled() {
        let mut h = History::default();
        assert!(h.update(None) == Foreground::Unknown);
        assert!(h.update(Some((FOCUS, Role::Other))) == Foreground::Unknown);
        let terminal = h.update(Some((FOCUS, Role::Terminal)));
        assert!(matches!(terminal, Foreground::Terminal(n, None) if n != 0));
        assert!(h.update(Some((FOCUS, Role::Terminal))) == terminal);
        let guide = h.update(Some((FOCUS, Role::Guide)));
        assert!(matches!(guide, Foreground::Normal(n) if n != 0));
        assert!(h.update(Some((FOCUS, Role::Terminal))) != terminal);
        assert!(h.update(None) == Foreground::Unknown);
        assert!(h.update(Some((FOCUS, Role::Guide))) != guide);
    }

    #[test]
    fn same_class_changes_and_unseen_foreground_round_trips_invalidate_presses() {
        for next in [
            Stamp { root: 15, ..FOCUS },
            Stamp { focus: 15, ..FOCUS },
            Stamp {
                process: 15,
                ..FOCUS
            },
            Stamp {
                thread: 15,
                ..FOCUS
            },
            Stamp {
                focus_thread: 15,
                ..FOCUS
            },
            Stamp {
                guide_epoch: 2,
                ..FOCUS
            },
            Stamp {
                notices: 2,
                ..FOCUS
            },
        ] {
            let mut h = History::default();
            let before = h.update(Some((FOCUS, Role::Terminal)));
            let after = h.update(Some((next, Role::Terminal)));
            assert!(before != after);
            assert!(h.update(Some((FOCUS, Role::Terminal))) != before);
        }
    }
}
