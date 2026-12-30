//! One reusable volume indicator. The app supplies verified endpoint readings
//! and a monotonic clock. No timer, painting or audio queries while idle.
use std::cell::Cell;

const DISPLAY_MS: u64 = 1600;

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
