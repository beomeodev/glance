//! Stage only the installed executable and its two local helpers. Publishing
//! the executable last ensures an interrupted first copy can be resumed.
use crate::{
    login::{
        self,
        install::{self, DISABLE, DISABLE_TEXT, EXE, RECOVER},
    },
    windows::{login::app_dir, startup_check::local_file},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

// Keep the two directory handles open without delete sharing until all
// comparisons and same-directory moves have completed. Never follow links.
fn directory(path: &Path) -> io::Result<File> {
    if let Err(error) = fs::create_dir(path)
        && error.kind() != ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    let dir = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = dir.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(dir)
}

const MAX_IMAGE: u64 = 64 * 1024 * 1024;

fn contents(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.len() > limit
    {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut data = Vec::with_capacity(meta.len() as usize);
    file.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 != meta.len() {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(Some(data))
}

fn verify(path: &Path, expected: &[u8]) -> io::Result<()> {
    if contents(path, expected.len() as u64)?.as_deref() != Some(expected) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn publish(path: &Path, previous: Option<&[u8]>, data: &[u8]) -> io::Result<()> {
    if previous == Some(data) {
        return verify(path, data);
    }
    // create_new refuses an occupied name, including a stale link. Never
    // touch such a file or fall back to an in-place write.
    let temp = path.with_file_name(format!(".glance-{}.tmp", std::process::id()));
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(&temp)?;
    let moved = (|| {
        writer.write_all(data)?;
        writer.sync_all()?;
        drop(writer);
        verify(&temp, data)?;
        let mut flags = MOVEFILE_WRITE_THROUGH;
        if let Some(old) = previous {
            // Only a verified previous Glance executable may be replaced.
            verify(path, old)?;
            flags |= MOVEFILE_REPLACE_EXISTING;
        }
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let from = wide(&temp);
        let to = wide(path);
        // SAFETY: both buffers are live and terminated. Same directory,
        // no cross-volume copy or delayed move.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })();
    if moved.is_err() {
        let _ = fs::remove_file(&temp);
    }
    moved?;
    verify(path, data)
}

pub(super) fn stage() -> io::Result<PathBuf> {
    let source = std::env::current_exe()?;
    if !source.to_str().is_some_and(login::local_path) {
        return Err(ErrorKind::InvalidInput.into());
    }
    local_file(&source).map_err(|_| ErrorKind::InvalidInput)?;
    let image = contents(&source, MAX_IMAGE)?.ok_or(ErrorKind::NotFound)?;
    let dir = app_dir().map_err(|e| io::Error::from_raw_os_error(e as i32))?;
    let exe = dir.join(EXE);
    // Ensure all install paths and the quoted login command fit Win32 limits.
    if login::command(
        exe.to_str().ok_or(ErrorKind::InvalidInput)?,
        dir.to_str().ok_or(ErrorKind::InvalidInput)?,
    )
    .is_none()
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    let _root = directory(dir.parent().ok_or(ErrorKind::InvalidInput)?)?;
    let _app = directory(&dir)?;
    let recover = dir.join(RECOVER);
    let disable = dir.join(DISABLE);
    let old = contents(&exe, MAX_IMAGE)?;
    let old_recover = contents(&recover, 4096)?;
    let old_disable = contents(&disable, 4096)?;
    install::check(
        &image,
        old.as_deref(),
        old_recover.as_deref(),
        old_disable.as_deref(),
    )?;
    publish(
        &recover,
        old_recover.as_deref(),
        install::recover().as_bytes(),
    )?;
    publish(&disable, old_disable.as_deref(), DISABLE_TEXT)?;
    publish(&exe, old.as_deref(), &image)?;
    Ok(exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_refuses_changed_destinations_and_occupied_temp_files() -> io::Result<()> {
        // Scratch files only. Do not consult AppData, Run, or the live image.
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("glance-stage-test-{pid}"));
        fs::create_dir(&dir)?;
        let guard = directory(&dir)?;
        let path = dir.join("image.bin");
        let temp = dir.join(format!(".glance-{pid}.tmp"));
        fs::write(&temp, b"occupied")?;
        assert!(publish(&path, None, b"one").is_err());
        assert!(!path.exists());
        verify(&temp, b"occupied")?;
        fs::remove_file(&temp)?;
        publish(&path, None, b"one")?;
        publish(&path, Some(b"one"), b"one")?;
        assert!(publish(&path, None, b"two").is_err());
        assert!(publish(&path, Some(b"changed"), b"two").is_err());
        verify(&path, b"one")?;
        publish(&path, Some(b"one"), b"two")?;
        verify(&path, b"two")?;
        assert!(!temp.exists());
        fs::remove_file(path)?;
        drop(guard);
        fs::remove_dir(dir)
    }
}
