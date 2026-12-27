//! Metadata lookup shared by the Windows adapter and device-free tests.

// No Debug or Display: these identifiers must never reach diagnostics.
#[derive(PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub path: Vec<u16>,
    pub container: u128,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LookupError {
    ChangedContainer,
    Open(u32),
    Read(u32),
    ReadHeld(u32),
}

impl Endpoint {
    /// Re-read the capabilities of the live command handle during the second
    /// scan. Opening the same path again can conflict with our exclusive open.
    pub fn inspect<H, T>(
        &self,
        held: Option<(&Self, &H)>,
        open_metadata: impl FnOnce(&[u16]) -> Result<H, u32>,
        capabilities: impl FnOnce(&H) -> Result<T, u32>,
    ) -> Result<T, LookupError> {
        if let Some((command, handle)) = held
            && self.path == command.path
        {
            if self.container != command.container {
                return Err(LookupError::ChangedContainer);
            }
            return capabilities(handle).map_err(LookupError::ReadHeld);
        }
        let handle = open_metadata(&self.path).map_err(LookupError::Open)?;
        capabilities(&handle).map_err(LookupError::Read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(path: u16, container: u128) -> Endpoint {
        Endpoint {
            path: vec![path, 0],
            container,
        }
    }

    #[test]
    fn recheck_reads_the_exclusive_handle_without_a_second_open() {
        let command = endpoint(1, 7);
        let scan = endpoint(1, 7);
        let busy = |_: &[u16]| Err::<u32, _>(32);
        // Model the sharing violation if a second open is attempted.
        assert_eq!(
            scan.inspect(None, busy, |h| Ok(*h)),
            Err(LookupError::Open(32))
        );
        assert_eq!(
            scan.inspect(Some((&command, &42)), busy, |h| Ok(*h)),
            Ok(42)
        );
    }

    #[test]
    fn other_collections_still_require_fresh_metadata() {
        let command = endpoint(1, 7);
        for other in [endpoint(2, 7), endpoint(3, 8)] {
            let result = other.inspect(Some((&command, &42)), |path| Ok(path[0]), |h| Ok(*h));
            assert_eq!(result, Ok(other.path[0]));
            assert_eq!(
                other.inspect(Some((&command, &42)), |_| Err(32), |h| Ok(*h)),
                Err(LookupError::Open(32))
            );
        }
    }

    #[test]
    fn changed_container_or_stale_handle_stops_without_fallback() {
        let command = endpoint(1, 7);
        let held = Some((&command, &42));
        let never_open = |_: &[u16]| -> Result<i32, u32> { panic!("unexpected reopen") };
        assert_eq!(
            endpoint(1, 8).inspect(held, never_open, |_| -> Result<(), u32> {
                panic!("stale handle")
            }),
            Err(LookupError::ChangedContainer)
        );
        assert_eq!(
            command.inspect(held, never_open, |_| Err::<(), _>(1167)),
            Err(LookupError::ReadHeld(1167))
        );
    }
}
