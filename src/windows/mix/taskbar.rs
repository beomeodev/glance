//! Keep UI Automation off both device threads and the window-owning audio
//! thread. No timer, synthetic keystroke, pointer movement or automatic return.
use super::{
    Actions, Arc, BoltError, Click, Duration, Gate, Receiver, SyncSender, TryRecvError,
    check_controller,
    desktop::{self, Foreground, Taskbar},
    sync_channel,
};
use crate::windows::tray_access::DesktopButton;
use std::time::Instant;
use windows_sys::Win32::Foundation::S_OK;

// Preserve the pilot's original maximum age even after the UIA lookup.
const AGE: Duration = Duration::from_millis(160);
type Request = Click<Foreground>;

enum ResultKind {
    Invoked { from_desktop: bool },
    Expired,
    Blocked,
}

fn error(reason: &'static str) -> BoltError {
    BoltError::Desktop(desktop::Error::Taskbar(reason))
}

fn open() -> Result<(Taskbar, DesktopButton), BoltError> {
    let target = Taskbar::capture().ok_or_else(|| error("ExplorerTaskbar"))?;
    let button = DesktopButton::open(target.window as _, target.pid).map_err(error)?;
    if Taskbar::capture() != Some(target) {
        return Err(BoltError::Desktop(desktop::Error::ShellChanged));
    }
    Ok((target, button))
}

fn invoke(
    gate: &Gate,
    target: Taskbar,
    button: &DesktopButton,
    (focus, generation, at): Request,
) -> Result<ResultKind, BoltError> {
    if gate.generation() != Some(generation) || at.elapsed() >= AGE {
        return Ok(if at.elapsed() >= AGE {
            ResultKind::Expired
        } else {
            ResultKind::Blocked
        });
    }
    let mut from_desktop = false;
    let mut conflict = None;
    let result = button.invoke(|| {
        // Discovery and controller checks may both block. Verify freshness
        // and the original foreground again at the last possible point.
        conflict = check_controller().err();
        if conflict.is_some() {
            return false;
        }
        if Taskbar::capture() != Some(target) {
            conflict = Some(BoltError::Desktop(desktop::Error::ShellChanged));
            return false;
        }
        from_desktop =
            desktop::desktop_foreground().is_some_and(|hwnd| hwnd as usize == focus.window());
        Foreground::capture() == Some(focus)
            && gate.generation() == Some(generation)
            && at.elapsed() < AGE
    });
    if let Some(reason) = conflict {
        return Err(reason);
    }
    match result {
        Ok(S_OK) => Ok(ResultKind::Invoked { from_desktop }),
        Ok(hr) => Err(BoltError::Desktop(desktop::Error::Invoke(hr))),
        Err("Cancelled") if at.elapsed() >= AGE => Ok(ResultKind::Expired),
        Err("Cancelled") => Ok(ResultKind::Blocked),
        Err(stage) => Err(error(stage)),
    }
}

pub(super) struct ButtonThread {
    requests: SyncSender<Request>,
    replies: Receiver<Result<ResultKind, BoltError>>,
}

impl ButtonThread {
    pub(super) fn start(gate: Arc<Gate>) -> Result<Self, BoltError> {
        let (requests, incoming) = sync_channel(1);
        let (reply, replies) = sync_channel(1);
        let (ready, started) = sync_channel(1);
        std::thread::Builder::new()
            .spawn(move || {
                let (target, button) = match open() {
                    Ok(pair) => pair,
                    Err(reason) => {
                        let _ = ready.send(Err(reason));
                        return;
                    }
                };
                if ready.send(Ok(())).is_err() {
                    return;
                }
                // Dropping the owning audio loop closes this channel. COM is
                // released here, on the MTA that acquired the client.
                while let Ok(request) = incoming.recv() {
                    let result = invoke(&gate, target, &button, request);
                    let failed = result.is_err();
                    if reply.send(result).is_err() || !gate.signal() || failed {
                        break;
                    }
                }
            })
            .map_err(|_| BoltError::Worker)?;
        started
            .recv_timeout(Duration::from_millis(1500))
            .map_err(|_| error("PreflightTimeout"))??;
        Ok(Self { requests, replies })
    }

    pub(super) fn dispatch(
        &self,
        gate: &Gate,
        request: Request,
        counts: &mut Actions,
    ) -> Result<(), BoltError> {
        // Only one request may be outstanding. A timeout ends the run and
        // never requeues the click, even if Explorer might already have acted.
        let until = Instant::now() + Duration::from_millis(1200);
        self.requests
            .try_send(request)
            .map_err(|_| error("Worker"))?;
        let result = loop {
            match self.replies.try_recv() {
                Ok(result) => break result?,
                Err(TryRecvError::Disconnected) => return Err(error("Worker")),
                Err(TryRecvError::Empty) if Instant::now() >= until => {
                    return Err(error("Timeout"));
                }
                Err(TryRecvError::Empty) => gate.wait(until)?,
            }
        };
        match result {
            ResultKind::Invoked { from_desktop } => {
                counts.taskbar += 1;
                counts.from_desktop += usize::from(from_desktop);
            }
            ResultKind::Expired => counts.expired += 1,
            ResultKind::Blocked => counts.blocked += 1,
        }
        Ok(())
    }
}
