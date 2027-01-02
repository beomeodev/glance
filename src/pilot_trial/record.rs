//! One local result per build folder. Only the consenting pilot writes it.
use super::Summary;
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(crate) struct Record {
    path: PathBuf,
    header: String,
}

impl Record {
    pub(crate) fn begin(exe: &Path) -> io::Result<Self> {
        Self::create(exe, "Glance-Pilot.txt", "pilot")
    }

    #[cfg(windows)]
    pub(crate) fn resident(exe: &Path) -> io::Result<Self> {
        Self::create(exe, "Glance-Resident.txt", "resident")
    }

    pub(crate) fn stability(exe: &Path) -> io::Result<Self> {
        Self::create(exe, "Glance-Stability.txt", "stability")
    }

    fn create(exe: &Path, filename: &str, trial: &str) -> io::Result<Self> {
        let build = option_env!("GLANCE_BUILD")
            .filter(|id| (7..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit()))
            .unwrap_or("dev");
        let started = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let record = Self {
            path: exe.with_file_name(filename),
            header: format!(
                "Glance {build} / {trial}-test\nP6 {trial} | K100 + MX | startedUnix={started}"
            ),
        };
        // A forced exit or reboot leaves this marker in place of the previous result.
        record.replace("INCOMPLETE | No final result or verified return recorded.")?;
        Ok(record)
    }

    pub(crate) fn finish(
        self,
        result: Result<&Summary, (String, bool)>,
        attempts: usize,
    ) -> io::Result<()> {
        let text = match result {
            Ok(report) => summary_text(report, attempts),
            Err((reason, win_down)) => {
                format!(
                    "Stopped | {reason}\nWin key down detected at exit={win_down}\nGlance HID write attempts={attempts}\nExitCode=1"
                )
            }
        };
        self.replace(&text)
    }

    pub(crate) fn replace(&self, body: &str) -> io::Result<()> {
        let staged = self
            .path
            .with_extension(format!("{}.tmp", std::process::id()));
        let mut file = File::create_new(&staged)?;
        let result = (|| {
            writeln!(file, "{}\n{body}", self.header)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&staged, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(staged);
        }
        result
    }
}

pub(crate) fn mx_setup_failure(
    pairing_requests: usize,
    mouse: Option<&crate::mx_probe::Summary>,
) -> String {
    let mut diagnostic = match mouse {
        Some(scan) => scan.scan_diagnostic(),
        None => format!("Bolt pairing requests={pairing_requests}"),
    };
    // Only record a complete, validated set of GET replies. A recognized
    // configuration identifies neither its owner nor permission to change it.
    if pairing_requests == 6
        && let Some(scan) = mouse
        && scan.requests() == crate::mx_probe::BATCH_REQUESTS
        && let Some(sample) = scan.batch_sample()
    {
        let profile = if sample.observed_settings() {
            "KnownNonNative"
        } else {
            "Other"
        };
        let [back, forward, thumb] = sample
            .buttons
            .map(|(_, flags, mapped)| format!("{flags:04X}/{mapped:04X}"));
        diagnostic.push_str(&format!(
            " | profile={profile} | wheel={:?} | reporting/mapped Back={back} Forward={forward} Thumb={thumb}",
            sample.wheel.mode
        ));
    }
    format!("MX setup | {diagnostic} | no settings changed")
}

pub(crate) fn failure_details(
    mut reason: String,
    action: Option<String>,
    lifecycle: Option<String>,
    hardware_verified: bool,
) -> String {
    if let Some(detail) = action
        && detail != reason
    {
        reason.push_str("\nAction | ");
        reason.push_str(&detail);
    }
    if hardware_verified {
        reason.push_str("\nK100 hardware return verified");
    }
    if let Some(mx) = lifecycle {
        reason.push('\n');
        reason.push_str(&mx);
    }
    reason
}

pub(crate) fn exit_code(report: &Summary, attempts: usize) -> u8 {
    if attempts != report.expected_attempts() {
        1
    } else if report.passed() {
        0
    } else {
        3
    }
}

pub(crate) fn summary_text(report: &Summary, attempts: usize) -> String {
    let expected = report.expected_attempts();
    // Cancellation can precede acquisition. A completed session only yields
    // a Summary when all three temporary button settings were restored.
    let restored = 3 * report.desk.sessions();
    let mx = if restored == 0 {
        "not started".into()
    } else {
        format!("restored={restored}/{restored}")
    };
    let code = exit_code(report, attempts);
    format!(
        "MX lifecycle | {mx}\n{report}\nExpected HID write attempts={expected}\nGlance HID write attempts={attempts}\nExitCode={code}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_failure_and_mx_cleanup_are_retained_in_either_error_order() {
        let action = "Shell desktop toggle | Toggle(1)";
        let mx = "MX lifecycle | enabled=3/3 | restored=0/3 | result=CHECK\nCleanup | RequestCount";
        for primary in [action, "MX session", "K100 hardware return unverified"] {
            let verified = primary != "K100 hardware return unverified";
            let details = failure_details(
                primary.into(),
                Some(action.into()),
                Some(mx.into()),
                verified,
            );
            assert!(details.starts_with(primary));
            assert_eq!(details.matches(action).count(), 1);
            assert_eq!(details.contains("K100 hardware return verified"), verified);
            assert!(details.ends_with(mx));
        }
    }

    #[test]
    fn setup_failure_identifies_pairing_or_mouse_scan_in_one_line() {
        assert_eq!(
            mx_setup_failure(3, None),
            "MX setup | Bolt pairing requests=3 | no settings changed"
        );
        let scan = crate::mx_probe::Summary::default();
        let failure = mx_setup_failure(6, Some(&scan));
        assert_eq!(
            failure,
            format!(
                "MX setup | {} | no settings changed",
                scan.scan_diagnostic()
            )
        );
        assert!(!failure.contains(['\r', '\n']));
    }

    #[test]
    fn consent_replaces_stale_success_even_if_the_pilot_never_finishes() {
        let dir = std::env::temp_dir().join(format!("glance-pilot-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("glance.exe");
        let path = dir.join("Glance-Pilot.txt");
        fs::write(&path, "ExitCode=0").unwrap();
        let stability = Record::stability(&exe).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "ExitCode=0");
        let other = dir.join("Glance-Stability.txt");
        let marker = fs::read_to_string(&other).unwrap();
        assert!(marker.contains(" / stability-test\nP6 stability |"));
        assert!(marker.contains("INCOMPLETE"));
        stability.replace("Stopped | Startup\nExitCode=1").unwrap();
        assert!(!fs::read_to_string(&other).unwrap().contains("INCOMPLETE"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_file(other).unwrap();
        let record = Record::begin(&exe).unwrap();
        let marker = fs::read_to_string(&path).unwrap();
        assert!(marker.contains("INCOMPLETE"));
        assert!(!marker.contains("ExitCode"));
        record.finish(Err(("Cancelled".into(), true)), 5).unwrap();
        let stopped = fs::read_to_string(&path).unwrap();
        assert!(stopped.starts_with(marker.lines().next().unwrap()));
        assert!(
            stopped.ends_with("Stopped | Cancelled\nWin key down detected at exit=true\nGlance HID write attempts=5\nExitCode=1\n")
        );

        let report = Summary {
            require_brightness: true,
            desk: Default::default(),
            actions: Default::default(),
            setup_notices: 0,
            resources: Default::default(),
            win_down_at_end: false,
        };
        Record::begin(&exe).unwrap().finish(Ok(&report), 0).unwrap();
        let interrupted = fs::read_to_string(&path).unwrap();
        assert!(interrupted.contains("MX lifecycle | not started"));
        assert!(
            interrupted
                .contains("Pilot | sessions=0 pausesVerified=0 resumes=0 MX returns verified=0")
        );
        assert!(interrupted.contains(
            "Optional actions | volume down=0 up=0 Taskbar.Invoke=0 \
             fromDesktop=0 expired=0 blocked=0 | wheel=Native (no injection)"
        ));
        assert!(interrupted.ends_with("ExitCode=3\n"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

        // A failed replacement must leave neither a partial report nor a
        // temporary file that could block the next attempt.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(Record::begin(&exe).is_err());
        assert!(path.is_dir());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
}
