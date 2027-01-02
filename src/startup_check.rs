//! One uncommitted exercise of a single, fixed Run value. No command
//! obtained from the registry is ever interpreted or executed.

pub(crate) const MAX_UNITS: usize = 260;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Skipped(Reason),
    Failed(Reason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reason {
    UnsupportedPath,
    CommandTooLong,
    Transaction(u32),
    Open(u32),
    Query(u32),
    ExistingValue,
    Write(u32),
    Readback(u32),
    Mismatch,
    Remove(u32),
    StillPresent,
    Rollback(u32),
    FinalQuery(u32),
    FinalConflict,
}

fn command(path: &str) -> Result<Vec<u16>, Reason> {
    use Reason::UnsupportedPath;
    let [drive, b':', b'\\', ..] = path.as_bytes() else {
        return Err(UnsupportedPath);
    };
    if !drive.is_ascii_alphabetic()
        || path[3..].split('\\').any(|part| {
            part.is_empty()
                || part.ends_with(['.', ' '])
                || part.contains(['"', ':', '/', '*', '?', '<', '>', '|'])
                || part.chars().any(char::is_control)
        })
    {
        return Err(UnsupportedPath);
    }
    let file = path.rsplit('\\').next().ok_or(UnsupportedPath)?;
    if !matches!(file.rsplit_once('.'), Some((stem, ext)) if !stem.is_empty() && ext.eq_ignore_ascii_case("exe"))
    {
        return Err(UnsupportedPath);
    }
    let mut units: Vec<_> = format!("\"{path}\" startup-check-request")
        .encode_utf16()
        .collect();
    if units.len() > MAX_UNITS {
        return Err(Reason::CommandTooLong);
    }
    units.push(0);
    Ok(units)
}

pub(crate) fn exact_text(data: &[u16], bytes: usize, expected: &[u16]) -> bool {
    bytes == size_of_val(expected) && data.get(..expected.len()) == Some(expected)
}

/// There is deliberately no commit operation. The adapter must also
/// roll back on drop if the caller unwinds before explicit rollback.
pub(crate) trait Trial {
    fn absent(&mut self) -> Result<bool, u32>;
    fn write(&mut self, text: &[u16]) -> Result<(), u32>;
    fn exact(&mut self, text: &[u16]) -> Result<bool, u32>;
    fn remove(&mut self) -> Result<(), u32>;
    fn rollback(self) -> Result<(), u32>;
}

pub(crate) fn check<T: Trial>(
    executable: &str,
    open: impl FnOnce() -> Result<T, Reason>,
    final_absent: impl FnOnce() -> Result<bool, u32>,
) -> Result<(), Error> {
    use Error::{Failed, Skipped};
    let text = command(executable).map_err(Skipped)?;
    let mut slot = open().map_err(Skipped)?;
    let result = (|| {
        if !slot.absent().map_err(|e| Skipped(Reason::Query(e)))? {
            return Err(Skipped(Reason::ExistingValue));
        }
        slot.write(&text).map_err(|e| Failed(Reason::Write(e)))?;
        if !slot.exact(&text).map_err(|e| Failed(Reason::Readback(e)))? {
            return Err(Failed(Reason::Mismatch));
        }
        slot.remove().map_err(|e| Failed(Reason::Remove(e)))?;
        if !slot.absent().map_err(|e| Failed(Reason::Query(e)))? {
            return Err(Failed(Reason::StillPresent));
        }
        Ok(())
    })();
    // Release the transaction before checking the live view. A conflict
    // found before writing is someone else's value and must stay intact.
    let rollback = slot.rollback().map_err(|e| Failed(Reason::Rollback(e)));
    if matches!(result, Err(Skipped(_))) {
        return rollback.and(result);
    }
    let absent = final_absent().map_err(|e| Failed(Reason::FinalQuery(e)));
    rollback?;
    if !absent? {
        return Err(Failed(Reason::FinalConflict));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use Error::{Failed, Skipped};

    const EXE: &str = r"C:\로컬 시험\Glance.EXE";

    #[test]
    fn quoted_local_executable_and_one_fixed_argument() {
        let data = command(EXE).unwrap();
        assert_eq!(
            String::from_utf16(&data).unwrap(),
            "\"C:\\로컬 시험\\Glance.EXE\" startup-check-request\0"
        );
        let bytes = size_of_val(data.as_slice());
        assert!(exact_text(&data, bytes, &data));
        for n in [bytes - 2, bytes - 1, bytes + 2] {
            assert!(!exact_text(&data, n, &data));
        }
        let mut changed = data.clone();
        *changed.last_mut().unwrap() = 1;
        assert!(!exact_text(&changed, bytes, &data));
        let room = MAX_UNITS - command(r"C:\a.exe").unwrap().len() + 1;
        let path = format!(r"C:\a{}.exe", "한".repeat(room));
        assert_eq!(command(&path).unwrap().len(), MAX_UNITS + 1);
        assert_eq!(
            command(&path.replace('한', "🟢")),
            Err(Reason::CommandTooLong)
        );
    }

    #[test]
    fn unsupported_paths_and_unavailable_transactions_never_write() {
        for path in [
            "glance.exe",
            r"C:glance.exe",
            r"\\server\share\glance.exe",
            r"\\?\C:\glance.exe",
            r"C:\..\glance.exe",
            r"C:\bad.\glance.exe",
            r"C:\a.exe:glance.exe",
            r#"C:\a.exe" extra "b.exe"#,
            "C:\\bad\0name.exe",
            r"C:\glance.cmd",
        ] {
            assert_eq!(
                check::<&mut Fake>(path, || panic!("opened registry"), || unreachable!()),
                Err(Skipped(Reason::UnsupportedPath))
            );
        }
        for reason in [Reason::Transaction(50), Reason::Open(5)] {
            assert_eq!(
                check::<&mut Fake>(EXE, || Err(reason), || unreachable!()),
                Err(Skipped(reason))
            );
        }
    }

    #[derive(Default)]
    struct Fake {
        fault: Option<Reason>,
        staged: Option<Vec<u16>>,
        calls: Vec<&'static str>,
    }

    impl Trial for &mut Fake {
        fn absent(&mut self) -> Result<bool, u32> {
            self.calls.push("absent");
            match self.fault {
                Some(Reason::ExistingValue) => Ok(false),
                Some(Reason::Query(code)) => Err(code),
                _ => Ok(self.staged.is_none()),
            }
        }

        fn write(&mut self, text: &[u16]) -> Result<(), u32> {
            self.calls.push("write");
            assert!(self.staged.replace(text.to_vec()).is_none());
            if let Some(Reason::Write(code)) = self.fault {
                return Err(code);
            }
            Ok(())
        }

        fn exact(&mut self, text: &[u16]) -> Result<bool, u32> {
            self.calls.push("read");
            match self.fault {
                Some(Reason::Readback(code)) => Err(code),
                Some(Reason::Mismatch) => Ok(false),
                _ => Ok(self.staged.as_deref() == Some(text)),
            }
        }

        fn remove(&mut self) -> Result<(), u32> {
            self.calls.push("remove");
            match self.fault {
                Some(Reason::Remove(code)) => return Err(code),
                Some(Reason::StillPresent) => {}
                _ => self.staged = None,
            }
            Ok(())
        }

        fn rollback(self) -> Result<(), u32> {
            self.calls.push("rollback");
            self.staged = None;
            if let Some(Reason::Rollback(code)) = self.fault {
                return Err(code);
            }
            Ok(())
        }
    }

    #[test]
    fn existing_or_unreadable_slot_is_left_alone() {
        for fault in [Reason::ExistingValue, Reason::Query(5)] {
            let mut trial = Fake {
                fault: Some(fault),
                ..Fake::default()
            };
            assert_eq!(
                check(EXE, || Ok(&mut trial), || unreachable!()),
                Err(Skipped(fault))
            );
            assert_eq!(trial.calls, ["absent", "rollback"]);
        }
    }

    #[test]
    fn every_write_attempt_ends_in_rollback_and_a_read_only_check() {
        for fault in [
            None,
            Some(Reason::Write(5)),
            Some(Reason::Readback(5)),
            Some(Reason::Mismatch),
            Some(Reason::Remove(5)),
            Some(Reason::StillPresent),
            Some(Reason::Rollback(5)),
            Some(Reason::FinalConflict),
            Some(Reason::FinalQuery(5)),
        ] {
            let mut trial = Fake {
                fault,
                ..Fake::default()
            };
            let mut checked = false;
            let result = check(
                EXE,
                || Ok(&mut trial),
                || {
                    checked = true;
                    match fault {
                        Some(Reason::FinalConflict) => Ok(false),
                        Some(Reason::FinalQuery(code)) => Err(code),
                        _ => Ok(true),
                    }
                },
            );
            assert_eq!(result, fault.map_or(Ok(()), |e| Err(Failed(e))));
            assert!(checked && trial.staged.is_none());
            assert_eq!(trial.calls.last(), Some(&"rollback"));
            if matches!(
                fault,
                Some(Reason::Write(_) | Reason::Readback(_) | Reason::Mismatch)
            ) {
                assert!(!trial.calls.contains(&"remove"));
            } else if matches!(fault, Some(Reason::Remove(_))) {
                assert_eq!(
                    trial.calls,
                    ["absent", "write", "read", "remove", "rollback"]
                );
            } else {
                assert_eq!(
                    trial.calls,
                    ["absent", "write", "read", "remove", "absent", "rollback"]
                );
            }
        }
    }
}
