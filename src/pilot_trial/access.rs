//! One explicit recheck of unopened Bolt access, before any HID reports.
//! No retry for a controller conflict, an identity change or a failed GET.
use crate::bolt_device::Role;

// WinError.h, ERROR_SHARING_VIOLATION. Also used in device-free tests.
const SHARING_VIOLATION: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OpenFailure {
    pub(crate) role: Role,
    pub(crate) code: u32,
}

impl OpenFailure {
    pub(crate) fn busy(self) -> bool {
        self.code == SHARING_VIOLATION
    }

    pub(crate) fn diagnostic(self) -> String {
        let cause = if self.busy() {
            " | sharing violation, owner unknown"
        } else {
            ""
        };
        format!(
            "Bolt access | Open{:?}({}){cause} | no settings changed",
            self.role, self.code
        )
    }
}

/// The caller opens the entire pair or drops all partially opened handles.
/// The second result is final, even if the same endpoint is still busy.
pub(crate) fn reserve<T, E>(
    mut open: impl FnMut() -> Result<T, E>,
    failed_open: impl FnOnce(&E) -> Option<OpenFailure>,
    recheck: impl FnOnce(OpenFailure) -> bool,
) -> Result<T, E> {
    let error = match open() {
        Ok(pair) => return Ok(pair),
        Err(error) => error,
    };
    if let Some(failure) = failed_open(&error)
        && failure.busy()
        && recheck(failure)
    {
        return open();
    }
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy(role: Role) -> OpenFailure {
        OpenFailure { role, code: 32 }
    }

    #[test]
    fn pilot_3ba10f2_open_short_does_not_name_an_owner_or_trigger_a_send() {
        let mut attempts = 0;
        let result = reserve(
            || {
                attempts += 1;
                Err::<u8, _>(busy(Role::Short))
            },
            |e| Some(*e),
            |e| {
                assert_eq!(
                    e.diagnostic(),
                    "Bolt access | OpenShort(32) | sharing violation, owner unknown | no settings changed"
                );
                false
            },
        );
        assert_eq!(result, Err(busy(Role::Short)));
        assert_eq!(attempts, 1);
    }

    #[test]
    fn only_one_explicit_recheck_and_the_second_result_is_final() {
        for second in [Ok(42), Err(busy(Role::Long)), Err(busy(Role::Short))] {
            let mut attempts = [Err(busy(Role::Long)), second].into_iter();
            let result = reserve(
                || attempts.next().unwrap(),
                |e| Some(*e),
                |e| {
                    assert_eq!(e.role, Role::Long);
                    true
                },
            );
            assert_eq!(result, second);
            assert!(attempts.next().is_none());
        }
    }

    #[test]
    fn no_prompt_for_success_other_errors_or_unverified_endpoints() {
        for expected in [
            Ok(12),
            Err(None),
            Err(Some(OpenFailure {
                role: Role::Short,
                code: 5,
            })),
            Err(Some(OpenFailure {
                role: Role::Long,
                code: 1167,
            })),
        ] {
            let result = reserve(|| expected, |e| *e, |_| panic!("unexpected recheck"));
            assert_eq!(result, expected);
        }
    }
}
