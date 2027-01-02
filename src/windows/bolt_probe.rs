//! Read C548 metadata first. Only a new, explicit confirmation can open
//! the vendor collections. Temporary button writes are isolated in temp.
mod temp;
mod temp_capture;
use super::{
    Endpoint, Stage, attributes, confirm, conflict, console, events, io, mouse_guide,
    open_metadata, read_caps, visit_hid,
};
use crate::{
    bolt::{self, PID, Summary, Trial, VID},
    bolt_device::{self, Report, Role, Status},
    conflict::BoltControllers,
    devices::{Collection, Interface},
    mx_batch::{Batch, Kind},
    mx_input, mx_probe,
    mx_reports::Reports,
    mx_scroll,
    mx_signals::Capture,
    mx_wheel,
};
use std::collections::BTreeMap;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{SyncSender, sync_channel},
};
use std::time::{Duration, Instant};
pub use temp::run_mx_temp;
pub(super) use temp::{PilotIdentity, PilotListener, PilotReservation, PilotSession};
use windows_sys::Win32::{
    Devices::HumanInterfaceDevice::{
        DEVPKEY_DeviceInterface_HID_ProductId, DEVPKEY_DeviceInterface_HID_VendorId,
    },
    Foundation::{
        ERROR_INVALID_DATA, GENERIC_READ, GENERIC_WRITE, GetLastError, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING},
};

#[derive(Debug)]
pub enum BoltError {
    Enumeration(Stage, u32),
    Changed,
    RequestCount,
    Recheck(String),
    BatteryUnavailable,
    Temporary(&'static str),
    Mix(&'static str),
    Controller(BoltControllers),
    Cancelled,
    OpenShort(u32),
    OpenLong(u32),
    Console(u32),
    Io(io::Error),
    Worker,
    Guide(u32),
    Audio(super::volume::Error),
    VolumeBar(u32),
    Desktop(super::desktop::Error),
    Capture(events::Error),
    Deadline,
    Page(super::browser_page::Error),
    ScrollSession,
    ScrollTarget(super::scroll_target::Error),
    Partial(Box<BoltReport>, Box<BoltError>),
}

impl BoltError {
    pub(super) fn open_failure(&self) -> Option<crate::pilot_trial::access::OpenFailure> {
        let (role, code) = match *self {
            Self::OpenShort(code) => (Role::Short, code),
            Self::OpenLong(code) => (Role::Long, code),
            _ => return None,
        };
        Some(crate::pilot_trial::access::OpenFailure { role, code })
    }
}

#[derive(Debug)]
pub struct BoltReport {
    pub pairing: Summary,
    pub mouse: Option<mx_probe::Summary>,
    signals: Option<Capture>,
    actions: Option<crate::mx_actions::Trial>,
    repeat: Option<crate::mx_repeat::Trial>,
    input: Option<mx_input::Trial>,
    wheel: Option<mx_wheel::Trial>,
    scroll: Option<mx_scroll::Trial>,
}

impl BoltReport {
    pub fn buttons_passed(&self) -> Option<bool> {
        self.signals.as_ref().map(Capture::passed)
    }

    pub fn actions_passed(&self) -> Option<bool> {
        self.actions.as_ref().map(crate::mx_actions::Trial::passed)
    }

    pub fn repeat_passed(&self) -> Option<bool> {
        self.repeat.as_ref().map(crate::mx_repeat::Trial::passed)
    }

    pub fn input_passed(&self) -> Option<bool> {
        self.input.as_ref().map(mx_input::Trial::passed)
    }

    pub fn wheel_passed(&self) -> Option<bool> {
        self.wheel.as_ref().map(mx_wheel::Trial::passed)
    }

    pub fn scroll_passed(&self) -> Option<bool> {
        self.scroll.as_ref().map(mx_scroll::Trial::passed)
    }

    pub fn requests(&self) -> usize {
        self.pairing.requests() + self.mouse.as_ref().map_or(0, mx_probe::Summary::requests)
    }
}

impl std::fmt::Display for BoltReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.pairing)?;
        if let Some(mouse) = &self.mouse {
            write!(f, "\n{mouse}")?;
        }
        if let Some(signals) = &self.signals {
            write!(f, "\n{signals}")?;
        }
        if let Some(actions) = &self.actions {
            write!(f, "\n{actions}")?;
        }
        if let Some(repeat) = &self.repeat {
            write!(f, "\n{repeat}")?;
        }
        if let Some(input) = &self.input {
            write!(f, "\n{input}")?;
        }
        if let Some(wheel) = &self.wheel {
            write!(f, "\n{wheel}")?;
        }
        if let Some(scroll) = &self.scroll {
            write!(f, "\n{scroll}")?;
        }
        Ok(())
    }
}

pub struct BoltSnapshot {
    report: Report,
    short: Vec<Endpoint>,
    long: Vec<Endpoint>,
}

fn descriptor(handle: &OwnedHandle) -> Result<Interface, u32> {
    if attributes(handle)? != (VID, PID) {
        return Err(ERROR_INVALID_DATA);
    }
    let caps = read_caps(handle)?;
    Ok(Interface {
        mi: None,
        col: None,
        page: caps.UsagePage,
        usage: caps.Usage,
        input_bytes: caps.InputReportByteLength,
        output_bytes: caps.OutputReportByteLength,
    })
}

pub fn enumerate_bolt() -> Result<BoltSnapshot, BoltError> {
    snapshot(&[])
}

fn snapshot(held: &[(&Endpoint, &OwnedHandle)]) -> Result<BoltSnapshot, BoltError> {
    let mut groups = BTreeMap::new();
    let mut rows = Vec::new();
    let mut short = Vec::new();
    let mut long = Vec::new();
    visit_hid(|ids, entry| {
        let (mi, col) = match bolt_device::tags(ids) {
            Some(tags) => tags,
            None if entry.number(&DEVPKEY_DeviceInterface_HID_VendorId) == Some(VID)
                && entry.number(&DEVPKEY_DeviceInterface_HID_ProductId) == Some(PID) =>
            {
                (None, None)
            }
            None => return Ok(()),
        };
        let endpoint = Endpoint {
            path: entry.path()?,
            container: entry.container()?,
        };
        let next = groups.len() + 1;
        let container = *groups.entry(endpoint.container).or_insert(next);
        // Reuse our own exclusive handles during re-enumeration. Never turn
        // a sharing violation from another application into a skipped row.
        let held = held.iter().copied().find(|(e, _)| e.path == endpoint.path);
        let caps = endpoint
            .inspect(held, open_metadata, descriptor)
            .map_err(super::lookup_stage)?;
        let interface = Interface { mi, col, ..caps };
        match Role::of(interface) {
            Some(Role::Short) => short.push(endpoint),
            Some(Role::Long) => long.push(endpoint),
            None => {}
        }
        rows.push(Collection {
            vid: VID,
            pid: PID,
            container,
            interface,
        });
        Ok(())
    })
    .map_err(|(stage, code)| BoltError::Enumeration(stage, code))?;
    Ok(BoltSnapshot {
        report: bolt_device::inspect(&rows),
        short,
        long,
    })
}

fn exclusive(endpoint: &Endpoint, role: Role, live: bool) -> Result<OwnedHandle, BoltError> {
    let access = match role {
        Role::Long if !live => GENERIC_READ,
        _ => GENERIC_READ | GENERIC_WRITE,
    };
    // SAFETY: a terminated SetupAPI path and a single owner on success.
    // Never fall back to shared access or open the generic mouse for I/O.
    let handle = unsafe {
        let raw = CreateFileW(
            endpoint.path.as_ptr(),
            access,
            0,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            null_mut(),
        );
        if raw == INVALID_HANDLE_VALUE {
            let code = GetLastError();
            return Err(match role {
                Role::Short => BoltError::OpenShort(code),
                Role::Long => BoltError::OpenLong(code),
            });
        }
        OwnedHandle::from_raw_handle(raw)
    };
    if !role.matches(descriptor(&handle).map_err(|_| BoltError::Changed)?) {
        return Err(BoltError::Changed);
    }
    Ok(handle)
}

pub(super) fn check_controller() -> Result<(), BoltError> {
    conflict::scan_bolt()
        .require_clear()
        .map_err(BoltError::Controller)
}

pub(super) fn clear_before_prompt() -> Result<(), BoltError> {
    BoltControllers::before_prompt(conflict::scan_bolt, confirm::retry_bolt)
        .map_err(BoltError::Controller)
}

/// Called only after combined consent, before holding the K100 command handle.
pub(super) fn power_snapshot() -> Result<crate::status_trial::Power, BoltError> {
    let view = enumerate_bolt()?;
    view.pair()?;
    let before = io::report_write_attempts();
    let (report, receiver) =
        view.read_snapshot(true, mx_probe::WheelQuery::BatteryOnly, None, None)?;
    drop(receiver);
    check_controller()?;
    let attempts = io::report_write_attempts() - before;
    if attempts != report.requests() || attempts > 6 + mx_probe::POWER_REQUESTS {
        return Err(BoltError::RequestCount);
    }
    let reading = report
        .mouse
        .as_ref()
        .and_then(mx_probe::Summary::power_sample);
    reading.ok_or_else(|| {
        BoltError::Partial(Box::new(report), Box::new(BoltError::BatteryUnavailable))
    })
}

pub fn run_mx_batch() -> Result<bool, BoltError> {
    run_snapshots(Kind::Cable)
}

pub fn run_mx_cycle() -> Result<bool, BoltError> {
    run_snapshots(Kind::PowerCycle)
}

/// One consent, fresh read-only snapshots of one receiver. Release both
/// vendor collections before prompting for any cable or power change.
fn run_snapshots(kind: Kind) -> Result<bool, BoltError> {
    clear_before_prompt()?;
    let _guard = console::Guard::install().map_err(BoltError::Console)?;
    let mut guide = super::batch_guide::Guide::open().map_err(BoltError::Guide)?;
    let mut initial = None;
    let (batch, outcome) = Batch::collect(kind, |step, expected_slot| {
        if !guide.ready(kind, step).map_err(BoltError::Guide)? || console::interrupted() {
            return Err(BoltError::Cancelled);
        }
        if initial.is_none() {
            let view = enumerate_bolt()?;
            if view.report.status != Status::Ready {
                println!("Bolt metadata: {:?}", view.report.status);
                return Ok(None);
            }
            initial = Some(view);
        }
        let view = initial.as_ref().ok_or(BoltError::Changed)?;
        let before = io::report_write_attempts();
        let (report, receiver) =
            view.read_snapshot(true, mx_probe::WheelQuery::Batch, expected_slot, None)?;
        drop(receiver);
        let attempts = io::report_write_attempts() - before;
        if attempts != report.requests() || attempts > 6 + mx_probe::BATCH_REQUESTS {
            return Err(BoltError::RequestCount);
        }
        if console::interrupted() {
            return Err(BoltError::Cancelled);
        }
        check_controller()?;
        let reading = report.pairing.observed_slot().zip(
            report
                .mouse
                .as_ref()
                .and_then(mx_probe::Summary::batch_sample),
        );
        if reading.is_none() {
            println!("Step {step} incomplete. {report}");
        } else if attempts != 6 + mx_probe::BATCH_REQUESTS {
            return Err(BoltError::RequestCount);
        }
        Ok(reading)
    });
    println!("{batch}");
    outcome?;
    Ok(batch.passed())
}

// Both vendor handles live together. A partial open or failed validation
// drops every acquired handle before control returns to the caller.
struct ExclusivePair {
    short: OwnedHandle,
    long: OwnedHandle,
    live: bool,
}

impl BoltSnapshot {
    pub fn report(&self) -> &Report {
        &self.report
    }

    fn pair(&self) -> Result<(&Endpoint, &Endpoint), BoltError> {
        match (self.short.as_slice(), self.long.as_slice()) {
            ([short], [long])
                if self.report.status == Status::Ready
                    && short.container == long.container
                    && short.path != long.path =>
            {
                Ok((short, long))
            }
            _ => Err(BoltError::Changed),
        }
    }

    fn require_same_pair(&self, fresh: &Self) -> Result<(), BoltError> {
        if fresh.pair()? != self.pair()? {
            return Err(BoltError::Changed);
        }
        Ok(())
    }

    fn read_snapshot(
        &self,
        live: bool,
        wheel: mx_probe::WheelQuery,
        expected_slot: Option<u8>,
        session: Option<(Instant, Arc<AtomicBool>)>,
    ) -> Result<(BoltReport, Receiver), BoltError> {
        let opened = self.open_pair(live)?;
        self.read_pair(opened, wheel, expected_slot, session)
    }

    fn open_pair(&self, live: bool) -> Result<ExclusivePair, BoltError> {
        check_controller()?;
        let after = enumerate_bolt()?;
        self.require_same_pair(&after)?;
        let (a, b) = after.pair()?;
        let short = exclusive(a, Role::Short, live)?;
        let long = exclusive(b, Role::Long, live)?;
        Ok(ExclusivePair { short, long, live })
    }

    fn verify_pair(&self, opened: &ExclusivePair) -> Result<(), BoltError> {
        let (a, b) = self.pair()?;
        let held = snapshot(&[(a, &opened.short), (b, &opened.long)])?;
        self.require_same_pair(&held)
    }

    fn read_pair(
        &self,
        opened: ExclusivePair,
        wheel: mx_probe::WheelQuery,
        expected_slot: Option<u8>,
        session: Option<(Instant, Arc<AtomicBool>)>,
    ) -> Result<(BoltReport, Receiver), BoltError> {
        // The pilot may already have queried the keyboard. Revalidate the
        // original endpoints using the retained handles before any Bolt GET.
        self.verify_pair(&opened)?;
        let ExclusivePair { short, long, live } = opened;
        // The worker owns the handles, including while draining canceled I/O.
        // No retry, fallback or subsequent send after a timeout.
        let mut deadline = Instant::now() + Duration::from_secs(if live { 10 } else { 4 });
        let stopped = session.map(|(end, flag)| {
            deadline = deadline.min(end);
            flag
        });
        let (tx, rx) = sync_channel(1);
        std::thread::Builder::new()
            .spawn(move || {
                let mut receiver = Receiver {
                    cleanup: None,
                    stopped,
                    short,
                    long,
                    deadline,
                };
                let result = receiver
                    .run(live, wheel, expected_slot)
                    .map(|report| (report, receiver));
                let _ = tx.send(result);
            })
            .map_err(|_| BoltError::Worker)?;
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|err| match err {
                std::sync::mpsc::RecvTimeoutError::Timeout => BoltError::Deadline,
                std::sync::mpsc::RecvTimeoutError::Disconnected => BoltError::Worker,
            })?
    }

    pub fn query(self, trial: Trial) -> Result<BoltReport, BoltError> {
        if trial == Trial::Metadata {
            return Err(BoltError::Cancelled);
        }
        let live = matches!(
            trial,
            Trial::Mouse
                | Trial::Buttons
                | Trial::Actions
                | Trial::Repeat
                | Trial::Input
                | Trial::Wheel
                | Trial::Scroll
        );
        self.pair()?;
        clear_before_prompt()?;
        println!("Bolt controller check: Clear before consent");
        let confirmed = match trial {
            Trial::Pairing => confirm::confirm_bolt_get(),
            Trial::Mouse => confirm::confirm_mouse_get(),
            Trial::Buttons => confirm::confirm_mouse_buttons(),
            Trial::Actions => confirm::confirm_mouse_actions(),
            Trial::Repeat => confirm::confirm_mouse_repeat(),
            Trial::Input => confirm::confirm_mouse_input(),
            Trial::Wheel => confirm::confirm_mouse_wheel(),
            Trial::Scroll => confirm::confirm_mouse_scroll(),
            Trial::Metadata => false,
        };
        if !confirmed {
            return Err(BoltError::Cancelled);
        }
        let _guard = console::Guard::install().map_err(BoltError::Console)?;
        let wheel = match trial {
            Trial::Wheel | Trial::Scroll => mx_probe::WheelQuery::Details,
            Trial::Repeat | Trial::Input => mx_probe::WheelQuery::Index,
            _ => mx_probe::WheelQuery::None,
        };
        let (mut report, receiver) = self.read_snapshot(live, wheel, None, None)?;
        // Use the exact same two exclusive handles as the completed scan.
        // No additional HID sends during the input trials.
        if let Some(slot) = report.pairing.observed_slot()
            && let Some(mouse) = report.mouse.as_ref()
        {
            let outcome = match trial {
                Trial::Buttons if let Some(index) = mouse.passive_index() => {
                    let mut signals = Capture::new(slot, index);
                    let outcome = observe_buttons(&receiver.long, &mut signals);
                    report.signals = Some(signals);
                    outcome
                }
                Trial::Actions if let Some(index) = mouse.action_index() => {
                    super::mouse_actions::run(&receiver.long, slot, index, &mut report.actions)
                }
                Trial::Wheel | Trial::Scroll
                    if let Some((buttons, battery, Some(wheel))) = mouse.input_indices()
                        && let Some(info) = mouse.wheel_info() =>
                {
                    let reports = Reports::new(slot, buttons, battery, Some(wheel));
                    if trial == Trial::Scroll {
                        report.scroll = mx_scroll::Trial::new(reports, info);
                        match report.scroll.as_mut() {
                            Some(scroll) => super::mouse_scroll::run(&receiver.long, scroll),
                            None => Ok(()),
                        }
                    } else {
                        let wheel = report.wheel.insert(mx_wheel::Trial::new(reports, info));
                        observe_wheel(&receiver.long, wheel)
                    }
                }
                Trial::Repeat | Trial::Input
                    if let Some((buttons, battery, wheel)) = mouse.input_indices() =>
                {
                    let reports = Reports::new(slot, buttons, battery, wheel);
                    if trial == Trial::Input {
                        let input = report.input.insert(mx_input::Trial::new(reports));
                        observe_input(&receiver.long, input)
                    } else {
                        super::mouse_repeat::run(&receiver.long, reports, &mut report.repeat)
                    }
                }
                _ => Ok(()),
            };
            if let Err(error) = outcome {
                return Err(BoltError::Partial(Box::new(report), Box::new(error)));
            }
        }
        Ok(report)
    }
}

fn observe_wheel(handle: &OwnedHandle, trial: &mut mx_wheel::Trial) -> Result<(), BoltError> {
    check_controller()?;
    if console::interrupted() {
        return Err(BoltError::Cancelled);
    }
    let mut shown = trial.view();
    let guide = super::input_guide::InputGuide::open_wheel(shown).map_err(BoltError::Guide)?;
    let start = Instant::now();
    let mut next_paint = start;
    let mut error = None;
    let result = events::watch_scheduled::<20>(
        handle,
        start,
        Duration::from_secs(mx_wheel::SECONDS),
        |_| false,
        |packet, current| {
            let remaining = mx_wheel::SECONDS.saturating_sub(start.elapsed().as_secs());
            // Coalesce a burst of rotations, but keep draining the guide
            // messages for each report to catch cancellation and native input.
            if Instant::now() >= next_paint && shown != trial.view() {
                shown = trial.view();
                next_paint = Instant::now() + Duration::from_millis(20);
            }
            let native = match guide.update_wheel(remaining, shown) {
                Ok(native) => native,
                Err(code) => {
                    error = Some(code);
                    return None;
                }
            };
            trial.displayed(shown);
            let inside = guide.pointer_inside();
            let elapsed = start.elapsed().as_millis() as u64;
            if !trial.advance(elapsed, packet, native, inside, current()) {
                return None;
            }
            let now = Instant::now();
            Some(if shown != trial.view() {
                next_paint.max(now)
            } else {
                now + Duration::from_millis(40)
            })
        },
    );
    drop(guide);
    if let Some(code) = error {
        return Err(BoltError::Guide(code));
    }
    result.map_err(BoltError::Capture)?;
    trial.timeout();
    check_controller()
}

fn observe_input(handle: &OwnedHandle, trial: &mut mx_input::Trial) -> Result<(), BoltError> {
    check_controller()?;
    if console::interrupted() {
        return Err(BoltError::Cancelled);
    }
    let guide = super::input_guide::InputGuide::open().map_err(BoltError::Guide)?;
    let start = Instant::now();
    let mut error = None;
    let result = events::watch_scheduled::<20>(
        handle,
        start,
        Duration::from_secs(mx_input::SECONDS),
        |_| false,
        |packet, current| {
            let remaining = mx_input::SECONDS.saturating_sub(start.elapsed().as_secs());
            let native = match guide.update(remaining, trial.completed()) {
                Ok(native) => native,
                Err(code) => {
                    error = Some(code);
                    return None;
                }
            };
            let inside = packet.is_some() && guide.pointer_inside();
            let elapsed = start.elapsed().as_millis() as u64;
            trial
                .advance(elapsed, packet, native, inside, current())
                .then(|| Instant::now() + Duration::from_millis(50))
        },
    );
    drop(guide);
    if let Some(code) = error {
        return Err(BoltError::Guide(code));
    }
    result.map_err(BoltError::Capture)?;
    // The reader may reach its deadline without one more UI callback.
    trial.timeout();
    check_controller()
}

fn observe_buttons(handle: &OwnedHandle, signals: &mut Capture) -> Result<(), BoltError> {
    check_controller()?;
    if console::interrupted() {
        return Err(BoltError::Cancelled);
    }
    let guide = mouse_guide::MouseGuide::open(None).map_err(BoltError::Guide)?;
    let start = Instant::now();
    let completed = std::cell::Cell::new(0);
    let result = events::watch::<20>(
        handle,
        start,
        Duration::from_secs(mouse_guide::SECONDS),
        Duration::from_millis(50),
        || !guide.update(start.elapsed().as_millis() as u64, completed.get(), None),
        |packet, _| {
            let accepted = signals.feed(packet);
            completed.set(signals.completed());
            accepted
        },
    );
    drop(guide);
    result.map_err(BoltError::Capture)?;
    check_controller()
}

struct Receiver {
    // Only the temporary trial can enter this phase, after terminating all
    // observation. Ctrl+C cancels setup but must not cancel restoration.
    cleanup: Option<mx_probe::temporary::Cleanup>,
    stopped: Option<Arc<AtomicBool>>,
    short: OwnedHandle,
    long: OwnedHandle,
    deadline: Instant,
}

impl Receiver {
    fn run(
        &mut self,
        live: bool,
        wheel: mx_probe::WheelQuery,
        expected_slot: Option<u8>,
    ) -> Result<BoltReport, BoltError> {
        let pairing = bolt::scan(self).map_err(|(pairing, error)| {
            BoltError::Partial(
                Box::new(BoltReport {
                    pairing,
                    mouse: None,
                    signals: None,
                    actions: None,
                    repeat: None,
                    input: None,
                    wheel: None,
                    scroll: None,
                }),
                Box::new(error),
            )
        })?;
        let mut report = BoltReport {
            pairing,
            mouse: None,
            signals: None,
            actions: None,
            repeat: None,
            input: None,
            wheel: None,
            scroll: None,
        };
        // Do not ping a different pairing if the table changed between steps.
        if expected_slot.is_some() && report.pairing.observed_slot() != expected_slot {
            if self.cleanup.is_some() {
                return Err(BoltError::Partial(
                    Box::new(report),
                    Box::new(BoltError::Changed),
                ));
            }
            return Err(BoltError::Changed);
        }
        if live {
            // A per-trial nonzero echo marker to reject stale ping replies.
            let marker = (self
                .deadline
                .saturating_duration_since(Instant::now())
                .subsec_nanos()
                % 255
                + 1) as u8;
            match mx_probe::inspect(self, &report.pairing, marker, wheel) {
                Ok(mouse) => report.mouse = mouse,
                Err((partial, error)) => {
                    report.mouse = Some(partial);
                    return Err(BoltError::Partial(Box::new(report), Box::new(error)));
                }
            }
        }
        Ok(report)
    }

    fn check_live(&self) -> Result<Instant, BoltError> {
        check_controller()?;
        if self.cleanup.is_none()
            && (console::interrupted()
                || self
                    .stopped
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Acquire)))
        {
            return Err(BoltError::Cancelled);
        }
        let start = Instant::now();
        if start >= self.deadline {
            return Err(BoltError::Deadline);
        }
        Ok(start)
    }

    fn exchange_checked<T>(
        &self,
        timeout_ms: u64,
        exchange: impl FnOnce(Instant) -> Result<T, io::Error>,
    ) -> Result<T, BoltError> {
        let start = self.check_live()?;
        let deadline = (start + Duration::from_millis(timeout_ms)).min(self.deadline);
        let reply = exchange(deadline).map_err(BoltError::Io)?;
        if Instant::now() >= deadline {
            return Err(BoltError::Deadline);
        }
        Ok(reply)
    }
}

impl bolt::Transport for Receiver {
    type Error = BoltError;
    fn exchange(&mut self, request: &[u8; 7]) -> Result<bolt::Reply, BoltError> {
        self.exchange_checked(550, |deadline| {
            io::receiver_get(
                &self.short,
                &self.long,
                request,
                deadline,
                self.cleanup.as_ref(),
            )
        })
    }
}

impl mx_probe::Transport for Receiver {
    type Error = BoltError;
    fn get(&mut self, request: &mut mx_probe::Request) -> Result<mx_probe::Packet, BoltError> {
        self.exchange_checked(1200, |deadline| {
            io::mouse_get(
                &self.short,
                &self.long,
                request,
                deadline,
                self.cleanup.as_ref(),
            )
        })
    }
}

/// Revalidate both paths, the container, pairing slot and battery feature on
/// each resume. Only the long collection is read after the initial snapshot.
pub(super) struct PowerListener {
    _short: OwnedHandle,
    reader: events::Passive,
}

impl PowerListener {
    pub(super) fn check(&self) -> Result<(), BoltError> {
        self.reader.check().map_err(BoltError::Capture)?;
        check_controller()
    }

    pub(super) fn finish(self) -> Result<(), BoltError> {
        self.reader.finish().map_err(BoltError::Capture)
    }
}

impl BoltSnapshot {
    pub(super) fn listen_power(
        &self,
        previous_slot: &mut Option<u8>,
        deadline: Instant,
        stopped: Arc<AtomicBool>,
        input: Option<(super::mix::Clicks, SyncSender<crate::tray_trial::Event>)>,
        notify: impl Fn(crate::status_trial::Power) -> bool + Send + 'static,
    ) -> Result<(crate::status_trial::Power, PowerListener), BoltError> {
        // All Bolt requests precede K100 acquisition, so the write counter
        // here cannot include interleaved frame updates.
        let before = io::report_write_attempts();
        let (query, requests) = if input.is_some() {
            (
                mx_probe::WheelQuery::Index,
                crate::mix_trial::MOUSE_REQUESTS,
            )
        } else {
            (mx_probe::WheelQuery::BatteryOnly, mx_probe::POWER_REQUESTS)
        };
        let (report, receiver) =
            self.read_snapshot(true, query, *previous_slot, Some((deadline, stopped)))?;
        let count = io::report_write_attempts() - before;
        if count != report.requests() {
            return Err(BoltError::RequestCount);
        }
        let slot = report.pairing.observed_slot().ok_or(BoltError::Changed)?;
        let mouse = report.mouse.as_ref().ok_or(BoltError::BatteryUnavailable)?;
        // With diversion lost the probe stops before querying 2150. Report
        // that observation instead of treating a skipped GET as a lost write.
        let controls = if let Some((clicks, events)) = input {
            let Some(pair) = crate::mix_trial::Buttons::from_probe(slot, mouse) else {
                return Err(BoltError::Partial(
                    Box::new(report),
                    Box::new(BoltError::Mix(
                        "Unverified MX button reporting or features. Settings unchanged.",
                    )),
                ));
            };
            Some((clicks, events, pair))
        } else {
            None
        };
        if count != 6 + requests {
            return Err(BoltError::RequestCount);
        }
        let feed = mouse
            .power_feed(slot)
            .ok_or(BoltError::BatteryUnavailable)?;
        let initial = mouse.power_sample().ok_or(BoltError::BatteryUnavailable)?;
        check_controller()?;
        let battery = move |bytes: &[u8; 20]| {
            if let Some(power) = feed.observe(bytes).map_err(events::Error::PowerNotice)?
                && !notify(power)
            {
                return Err(events::Error::NotificationQueue);
            }
            Ok(())
        };
        let reader = if let Some((clicks, events, mut pair)) = controls {
            let start = Instant::now();
            let stop = clicks.clone();
            events::passive_with_stop(
                receiver.long,
                deadline,
                true,
                false,
                move |bytes| {
                    battery(bytes)?;
                    let generation = clicks.generation();
                    if let Some(action) = pair
                        .observe(bytes, start.elapsed().as_millis() as u64, generation)
                        .map_err(events::Error::Buttons)?
                    {
                        let token = generation.ok_or(events::Error::Cancelled)?;
                        if !clicks.send(action, token) {
                            return Err(events::Error::NotificationQueue);
                        }
                    }
                    Ok(())
                },
                move |failed| {
                    // Also close the audio gate on driver errors and disconnect,
                    // before the owner can block waiting for the next sample.
                    stop.cancel();
                    if failed {
                        let _ = events.try_send(crate::tray_trial::Event::Interrupted);
                    }
                },
            )
        } else {
            events::passive(receiver.long, deadline, battery)
        }
        .map_err(BoltError::Capture)?;
        *previous_slot = Some(slot);
        Ok((
            initial,
            PowerListener {
                _short: receiver.short,
                reader,
            },
        ))
    }
}
