//! Every launch needs both the owner's settings request and the helper's
//! successful exit. Either one can be observed first.
use std::time::{Duration, Instant};

pub(crate) const REQUEST_LIMIT: Duration = Duration::from_secs(6);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Pending,
    Received,
    Failed,
    Interrupted,
    Expired,
}

pub(crate) struct Exchange {
    deadline: Instant,
    received: bool,
    exited: bool,
}

impl Exchange {
    pub(crate) fn new(start: Instant) -> Self {
        Self {
            deadline: start + REQUEST_LIMIT,
            received: false,
            exited: false,
        }
    }

    pub(crate) fn update(
        &mut self,
        now: Instant,
        interrupted: bool,
        received: bool,
        exit: Option<bool>,
    ) -> Status {
        if interrupted {
            return Status::Interrupted;
        }
        if now >= self.deadline {
            return Status::Expired;
        }
        if exit == Some(false) {
            return Status::Failed;
        }
        self.received |= received;
        self.exited |= exit == Some(true);
        if self.received && self.exited {
            Status::Received
        } else {
            Status::Pending
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_exit_and_delivery_are_independent_in_either_order() {
        let start = Instant::now();
        for delivered in [true, false] {
            let mut launch = Exchange::new(start);
            assert_eq!(
                launch.update(start, false, delivered, (!delivered).then_some(true)),
                Status::Pending
            );
            assert_eq!(
                launch.update(start, false, !delivered, delivered.then_some(true)),
                Status::Received
            );
        }
    }

    #[test]
    fn late_delivery_and_failed_children_cannot_pass_even_with_a_signal() {
        let start = Instant::now();
        for (at, stopped, code, expected) in [
            (start, false, Some(false), Status::Failed),
            (start + REQUEST_LIMIT, false, Some(true), Status::Expired),
            (start, true, Some(true), Status::Interrupted),
            (start + REQUEST_LIMIT, true, None, Status::Interrupted),
        ] {
            let mut launch = Exchange::new(start);
            assert_eq!(launch.update(at, stopped, true, code), expected);
        }
    }

    #[test]
    fn repeated_open_notifications_cannot_complete_a_second_launch() {
        let now = Instant::now();
        let mut first = Exchange::new(now);
        for _ in 0..3 {
            assert_eq!(first.update(now, false, true, None), Status::Pending);
        }
        assert_eq!(
            first.update(now, false, false, Some(true)),
            Status::Received
        );
        let mut second = Exchange::new(now);
        assert_eq!(
            second.update(now, false, false, Some(true)),
            Status::Pending
        );
        assert_eq!(
            second.update(now + REQUEST_LIMIT, false, false, None),
            Status::Expired
        );
    }
}
