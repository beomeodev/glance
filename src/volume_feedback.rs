//! One reusable volume indicator. The app supplies verified endpoint readings
//! and a monotonic clock. No timer, painting or audio queries while idle.
use std::cell::Cell;

const DISPLAY_MS: u64 = 1600;
pub(crate) const WIDTH: i32 = 332;
pub(crate) const HEIGHT: i32 = 70;

/// Center the indicator above the taskbar. Only the Windows primary flag
/// authorizes a target, regardless of display numbering or focus.
pub(crate) fn primary_placement(
    primary: bool,
    [left, top, right, bottom]: [i32; 4],
    dpi: i32,
) -> Option<(i32, i32, i32, i32)> {
    if !primary || right <= left || bottom <= top {
        return None;
    }
    let scale = |v| (v * dpi.clamp(96, 480) + 48) / 96;
    let width = scale(WIDTH)
        .min(right - left)
        .min((bottom - top) * WIDTH / HEIGHT);
    let height = width * HEIGHT / WIDTH;
    let x = left + (right - left - width) / 2;
    let y = (bottom - scale(24) - height).max(top);
    (height > 0).then_some((x, y, width, height))
}

pub(crate) trait View {
    type Error;
    fn show(&self, percent: u8, muted: bool) -> Result<(), Self::Error>;
    fn hide(&self);
    fn pump(&self);
}

#[derive(Clone, Copy)]
struct Visible {
    percent: u8,
    muted: bool,
    until: u64,
}

pub(crate) struct Feedback<V: View> {
    view: V,
    visible: Cell<Option<Visible>>,
}

impl<V: View> Feedback<V> {
    pub(crate) fn new(view: V) -> Self {
        Self {
            view,
            visible: Cell::new(None),
        }
    }

    /// Call only after a successful write and readback, never on intent.
    pub(crate) fn confirmed(&self, now_ms: u64, percent: u8, muted: bool) -> Result<(), V::Error> {
        let previous = self.visible.get();
        if !previous.is_some_and(|v| v.percent == percent && v.muted == muted)
            && let Err(error) = self.view.show(percent, muted)
        {
            // A failed show may have partially updated a native window.
            self.visible.set(None);
            self.view.hide();
            return Err(error);
        }
        self.visible.set(Some(Visible {
            percent,
            muted,
            until: now_ms.saturating_add(DISPLAY_MS),
        }));
        Ok(())
    }

    pub(crate) fn deadline_ms(&self) -> Option<u64> {
        self.visible.get().map(|v| v.until)
    }

    /// May run on an existing UI wakeup. Stale deadlines cannot hide a
    /// more recent update, and a late wakeup never starts a new display.
    pub(crate) fn update(&self, now_ms: u64) {
        if let Some(until) = self.deadline_ms() {
            if now_ms >= until {
                self.dismiss();
            } else {
                self.view.pump();
            }
        }
    }

    pub(crate) fn dismiss(&self) {
        if self.visible.take().is_some() {
            self.view.hide();
        }
    }
}

impl<V: View> Drop for Feedback<V> {
    fn drop(&mut self) {
        self.dismiss();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_secondary_display_cannot_host_the_indicator_even_with_a_valid_work_area() {
        // Display 1 is to the left. Display 2 is the Windows primary.
        let left = [-1920, 0, 0, 1040];
        let main = [0, 0, 2560, 1400];
        assert_eq!(primary_placement(false, left, 96), None);
        assert_eq!(primary_placement(false, main, 144), None);
        assert_eq!(
            primary_placement(true, main, 144),
            Some((1031, 1259, 498, 105))
        );
    }

    #[test]
    fn bottom_center_respects_scaling_taskbar_offsets_and_narrow_work_areas() {
        let offset = [-1920, -20, 0, 1000];
        assert_eq!(
            primary_placement(true, offset, 96),
            Some((-1126, 906, 332, 70))
        );
        assert_eq!(
            primary_placement(true, offset, 144),
            Some((-1209, 859, 498, 105))
        );
        let work = [48, 0, 1920, 1040];
        assert_eq!(primary_placement(true, work, 96), Some((818, 946, 332, 70)));
        assert_eq!(
            primary_placement(true, work, 0),
            primary_placement(true, work, 96)
        );
        assert_eq!(
            primary_placement(true, [32, 0, 332, 200], 192),
            Some((32, 89, 300, 63))
        );
        assert_eq!(primary_placement(true, [0, 0, 1920, 0], 96), None);
    }

    #[derive(Debug, PartialEq)]
    enum Event {
        Show(u8, bool),
        Pump,
        Hide,
    }

    #[derive(Default)]
    struct Screen {
        events: RefCell<Vec<Event>>,
        fail: Cell<bool>,
    }

    impl View for &Screen {
        type Error = ();
        fn show(&self, p: u8, muted: bool) -> Result<(), ()> {
            self.events.borrow_mut().push(Event::Show(p, muted));
            if self.fail.get() { Err(()) } else { Ok(()) }
        }
        fn hide(&self) {
            self.events.borrow_mut().push(Event::Hide);
        }
        fn pump(&self) {
            self.events.borrow_mut().push(Event::Pump);
        }
    }

    #[test]
    fn readbacks_refresh_one_deadline_without_idle_work_or_redrawing_duplicates() {
        use Event::*;
        let screen = Screen::default();
        let bar = Feedback::new(&screen);
        bar.update(0);
        assert_eq!(bar.deadline_ms(), None);
        assert!(screen.events.borrow().is_empty());
        bar.confirmed(10, 32, false).unwrap();
        bar.confirmed(500, 34, false).unwrap();
        bar.confirmed(600, 34, false).unwrap();
        assert_eq!(bar.deadline_ms(), Some(600 + DISPLAY_MS));
        bar.update(500 + DISPLAY_MS);
        bar.update(600 + DISPLAY_MS);
        bar.update(u64::MAX);
        assert_eq!(bar.deadline_ms(), None);
        assert_eq!(
            *screen.events.borrow(),
            [Show(32, false), Show(34, false), Pump, Hide]
        );
    }

    #[test]
    fn mute_is_independent_and_desktop_or_exit_dismisses_immediately() {
        use Event::*;
        let screen = Screen::default();
        {
            let bar = Feedback::new(&screen);
            bar.confirmed(0, 0, false).unwrap();
            bar.confirmed(1, 0, true).unwrap();
            bar.dismiss();
            bar.dismiss();
            bar.update(DISPLAY_MS + 1);
            assert_eq!(bar.deadline_ms(), None);
            bar.confirmed(3000, 100, true).unwrap();
        }
        assert_eq!(
            *screen.events.borrow(),
            [Show(0, false), Show(0, true), Hide, Show(100, true), Hide]
        );
    }

    #[test]
    fn display_failure_removes_stale_feedback_and_never_retries_on_a_timer() {
        use Event::*;
        let screen = Screen::default();
        let bar = Feedback::new(&screen);
        bar.confirmed(0, 50, false).unwrap();
        screen.fail.set(true);
        assert_eq!(bar.confirmed(100, 52, false), Err(()));
        assert_eq!(bar.deadline_ms(), None);
        bar.update(200);
        assert_eq!(
            *screen.events.borrow(),
            [Show(50, false), Show(52, false), Hide]
        );
    }
}
