//! Collision policy for the three stable per-user installation files.
//! The marker identifies our previous builds. It is not a signature.
use std::io;

pub(crate) const EXE: &str = "glance.exe";
pub(crate) const RECOVER: &str = "Glance-Recover.cmd";
pub(crate) const DISABLE: &str = "Glance-Disable-Login.cmd";
pub(crate) const DISABLE_TEXT: &[u8] = b"@echo off\r\nsetlocal DisableDelayedExpansion\r\n\"%~dp0glance.exe\" resident-disable-login\r\nset \"glance_code=%errorlevel%\"\r\necho ExitCode=%glance_code%\r\npause\r\nexit /b %glance_code%\r\n";
pub(crate) fn recover() -> String {
    include_str!("../../scripts/Glance-Recover.cmd")
        .replace("\r\n", "\n")
        .replace('\n', "\r\n")
}

const MARKER: &[u8] = b"beomeodev/glance:resident-app:win-x64:v1";

pub(crate) fn recognized(image: &[u8]) -> bool {
    if !image.starts_with(b"MZ") || image.len() < 64 {
        return false;
    }
    let pe = u32::from_le_bytes(image[60..64].try_into().unwrap()) as usize;
    // Keep the stable installation marker visible in optimized images.
    let marker = std::hint::black_box(MARKER);
    image
        .get(pe..)
        .is_some_and(|header| header.starts_with(b"PE\0\0\x64\x86"))
        && image.windows(marker.len()).any(|bytes| bytes == marker)
}

/// Validate all existing files before publishing even the first helper.
/// A previous install must have the same embedded helpers to be upgraded.
/// An interrupted first installation can safely add missing identical files.
pub(crate) fn check(
    source: &[u8],
    existing: Option<&[u8]>,
    recovery: Option<&[u8]>,
    disable: Option<&[u8]>,
) -> io::Result<()> {
    if !recognized(source) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if recovery.is_some_and(|v| v != recover().as_bytes())
        || disable.is_some_and(|v| v != DISABLE_TEXT)
        || existing.is_some_and(|v| {
            v != source && (recovery.is_none() || disable.is_none() || !recognized(v))
        })
    {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(build: u8) -> Vec<u8> {
        let mut bytes = vec![0; 64];
        bytes[0..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
        bytes.extend_from_slice(b"PE\0\0\x64\x86");
        bytes.extend_from_slice(MARKER);
        bytes.push(build);
        bytes
    }

    #[test]
    fn recognize_only_our_x64_image_and_exact_helpers_before_upgrade() {
        assert_eq!(
            (EXE, RECOVER, DISABLE),
            (
                "glance.exe",
                "Glance-Recover.cmd",
                "Glance-Disable-Login.cmd"
            )
        );
        let new = image(2);
        let old = image(1);
        let recover = recover();
        let helper = Some(recover.as_bytes());
        let disable = Some(DISABLE_TEXT);
        assert!(check(&new, None, None, None).is_ok());
        assert!(check(&new, None, helper, None).is_ok());
        assert!(check(&new, Some(&new), None, disable).is_ok());
        assert!(check(&new, Some(&old), helper, disable).is_ok());
        assert!(check(&new, Some(&old), None, disable).is_err());
        assert!(check(&new, Some(&old), helper, None).is_err());
        assert!(check(&new, None, Some(b"unrelated"), disable).is_err());
        assert!(check(&new, Some(&new), helper, Some(b"unrelated")).is_err());
        for at in [0, 60, 64, 68, 71] {
            let mut foreign = old.clone();
            foreign[at] ^= 1;
            assert!(check(&new, Some(&foreign), helper, disable).is_err());
            assert!(check(&foreign, None, None, None).is_err());
        }
    }

    #[test]
    fn cmd_files_use_crlf_and_only_the_fixed_local_commands() {
        for (bytes, args) in [
            (recover().as_bytes(), "recover --confirm-1b7c"),
            (DISABLE_TEXT, "resident-disable-login"),
        ] {
            let text = std::str::from_utf8(bytes).unwrap();
            assert!(text.ends_with("\r\n"));
            assert!(!text.replace("\r\n", "").contains(['\n', '\r']));
            assert_eq!(
                text.lines().nth(2),
                Some(format!("\"%~dp0glance.exe\" {args}").as_str())
            );
            assert_eq!(text.matches("glance.exe").count(), 1);
        }
    }
}
