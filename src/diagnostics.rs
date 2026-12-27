//! Bounded, redacted error summaries. No free-form payloads or device identifiers.
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    Config,
    Enumeration,
    Keyboard,
    Mouse,
    Metrics,
    Reachability,
    Session,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record {
    pub area: Area,
    pub code: u32,
    pub last_ms: u64,
    pub count: u32,
}

pub const LIMIT: usize = 32;

#[derive(Default)]
pub struct Errors(VecDeque<Record>);

impl Errors {
    /// Keep the most recently seen distinct errors in chronological order.
    pub fn record(&mut self, area: Area, code: u32, now_ms: u64) {
        let mut count = 1;
        if let Some(i) = self.0.iter().position(|r| (r.area, r.code) == (area, code)) {
            count = self.0.remove(i).unwrap().count.saturating_add(1);
        } else if self.0.len() == LIMIT {
            self.0.pop_front();
        }
        self.0.push_back(Record {
            area,
            code,
            last_ms: now_ms,
            count,
        });
    }

    pub fn records(&self) -> impl Iterator<Item = &Record> {
        self.0.iter()
    }
}

#[test]
fn bounded_and_coalesced_by_area_and_code() {
    let mut errors = Errors::default();
    for i in 0..LIMIT as u32 {
        errors.record(Area::Mouse, i, i.into());
    }
    errors.record(Area::Mouse, 0, 100);
    errors.record(Area::Keyboard, 0, 101);
    assert_eq!(errors.records().count(), LIMIT);
    assert_eq!(errors.records().next().unwrap().code, 2);
    assert_eq!(
        errors.records().nth(LIMIT - 2),
        Some(&Record {
            area: Area::Mouse,
            code: 0,
            last_ms: 100,
            count: 2
        })
    );
    assert_eq!(errors.records().last().unwrap().count, 1);
}
