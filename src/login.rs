//! Policy for the resident's optional current-user login registration.
//! Only the exact installed command is ours. Never execute registry contents.
use crate::startup_check::MAX_UNITS;

pub(crate) mod install;

pub(crate) fn local_path(path: &str) -> bool {
    matches!(
        path.as_bytes(),
        [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\', ..]
    ) && path[3..].split('\\').all(|part| {
        !part.is_empty()
            && !part.ends_with(['.', ' '])
            && !part.contains(['"', ':', '/', '*', '?', '<', '>', '|'])
            && !part.chars().any(char::is_control)
    })
}

/// The caller supplies the current user's trusted installation directory.
/// Compare the names before inspecting the file on disk.
pub(crate) fn command(exe: &str, app_dir: &str) -> Option<Vec<u16>> {
    if !local_path(app_dir.strip_suffix(r"\Glance\App")?)
        || exe.strip_suffix(r"\glance.exe") != Some(app_dir)
    {
        return None;
    }
    let mut text = format!("\"{exe}\" resident-login")
        .encode_utf16()
        .collect::<Vec<_>>();
    if text.len() > MAX_UNITS {
        return None;
    }
    text.push(0);
    Some(text)
}

/// Implementations distinguish absent (false) from an exact match (true)
/// and return an error on any other value. Drop discards uncommitted edits.
pub(crate) trait Transaction {
    type Error;
    fn read(&self) -> Result<bool, Self::Error>;
    fn stage(&self, enabled: bool) -> Result<(), Self::Error>;
    fn commit(self) -> Result<(), Self::Error>;
}

pub(crate) fn change<T: Transaction>(
    tx: T,
    enable: bool,
    verify: impl FnOnce() -> Result<bool, T::Error>,
    mismatch: T::Error,
) -> Result<(), T::Error> {
    if tx.read()? != enable {
        tx.stage(enable)?;
        if tx.read()? != enable {
            return Err(mismatch);
        }
        tx.commit()?;
    } else {
        drop(tx);
    }
    if verify()? != enable {
        return Err(mismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const DIR: &str = r"C:\사용자 이름\AppData\Local\Glance\App";
    const EXE: &str = r"C:\사용자 이름\AppData\Local\Glance\App\glance.exe";

    #[test]
    fn fixed_quoted_login_command_and_utf16_bound() {
        let text = command(EXE, DIR).unwrap();
        assert_eq!(
            String::from_utf16(&text).unwrap(),
            format!("\"{EXE}\" resident-login\0")
        );
        let padding = "한".repeat(MAX_UNITS + 1 - text.len());
        let path = DIR.replace("Local", &format!("Local{padding}"));
        assert_eq!(
            command(&format!(r"{path}\glance.exe"), &path)
                .unwrap()
                .len(),
            MAX_UNITS + 1
        );
        let path = path.replace('한', "🌑");
        assert!(command(&format!(r"{path}\glance.exe"), &path).is_none());
    }

    #[test]
    fn no_other_executable_or_argument_can_be_registered() {
        for exe in [
            EXE.replace("AppData", "AppData2"),
            EXE.replace("App\\glance.exe", "Tests\\glance.exe"),
            EXE.replace("glance.exe", "other.exe"),
            format!("{EXE} --extra"),
            format!("{EXE}\0"),
        ] {
            assert!(command(&exe, DIR).is_none());
        }
        for root in [
            "",
            "C:",
            r"\\server\share",
            r"\\?\C:\folder",
            r"C:\A\..",
            r"C:\dir.",
            r"C:\dir ",
            r"C:\dir\.",
            r"C:\a:b",
            r"C:\dir/other",
            "C:\\dir\0name",
            "C:\\dir\"name",
            r"C:\\folder",
        ] {
            let dir = format!(r"{root}\Glance\App");
            assert!(command(&format!(r"{dir}\glance.exe"), &dir).is_none());
        }
    }

    struct Fake {
        value: Cell<Result<bool, u32>>,
        stage_error: Option<u32>,
        readback: Option<Result<bool, u32>>,
        commit_error: Option<u32>,
        writes: Cell<usize>,
        committed: Cell<bool>,
    }

    impl Fake {
        fn new(state: Result<bool, u32>) -> Self {
            Self {
                value: Cell::new(state),
                stage_error: None,
                readback: None,
                commit_error: None,
                writes: Cell::new(0),
                committed: Cell::new(false),
            }
        }
    }

    impl Transaction for &Fake {
        type Error = u32;
        fn read(&self) -> Result<bool, Self::Error> {
            self.value.get()
        }
        fn stage(&self, enabled: bool) -> Result<(), Self::Error> {
            self.writes.set(self.writes.get() + 1);
            if let Some(e) = self.stage_error {
                return Err(e);
            }
            self.value.set(self.readback.unwrap_or(Ok(enabled)));
            Ok(())
        }
        fn commit(self) -> Result<(), Self::Error> {
            if let Some(e) = self.commit_error {
                return Err(e);
            }
            self.committed.set(true);
            Ok(())
        }
    }

    #[test]
    fn enable_and_disable_recheck_before_and_after_commit() {
        for enable in [true, false] {
            let tx = Fake::new(Ok(!enable));
            assert_eq!(
                change(
                    &tx,
                    enable,
                    || {
                        assert!(tx.committed.get());
                        tx.value.get()
                    },
                    13
                ),
                Ok(())
            );
            assert_eq!(tx.writes.get(), 1);
            let tx = Fake::new(Ok(enable));
            assert_eq!(change(&tx, enable, || tx.value.get(), 13), Ok(()));
            assert_eq!(tx.writes.get(), 0);
            assert!(!tx.committed.get());
            let tx = Fake::new(Ok(!enable));
            assert_eq!(change(&tx, enable, || Ok(!enable), 13), Err(13));
            assert!(tx.committed.get());
            assert_eq!(tx.writes.get(), 1);
        }
    }

    #[test]
    fn foreign_entries_and_transaction_errors_never_commit() {
        for enable in [true, false] {
            let tx = Fake::new(Err(183));
            assert_eq!(change(&tx, enable, || unreachable!(), 13), Err(183));
            assert_eq!(tx.writes.get(), 0);
            for (fault, expected) in [(0, 5), (1, 13), (2, 183), (3, 6800)] {
                let mut tx = Fake::new(Ok(!enable));
                match fault {
                    0 => tx.stage_error = Some(5),
                    1 => tx.readback = Some(Ok(!enable)),
                    2 => tx.readback = Some(Err(183)),
                    _ => tx.commit_error = Some(6800),
                }
                assert_eq!(change(&tx, enable, || unreachable!(), 13), Err(expected));
                assert!(!tx.committed.get());
            }
        }
    }
}
