//! Safe file writes for files the user may have edited by hand.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Write `bytes` to `path` via a temp file in the same folder + rename, so a
/// crash mid-write never leaves a truncated file. `mode` sets the Unix
/// permissions; when `None`, an existing file's mode is kept.
pub fn write_atomic(path: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::other("path has no parent folder"))?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = dir.join(format!(".{}.tmp-{}", name, uuid::Uuid::new_v4().simple()));
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        mode.or_else(|| fs::metadata(path).ok().map(|m| m.permissions().mode() & 0o7777))
    };
    let res = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        #[cfg(unix)]
        if let Some(m) = mode {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(m))?;
        }
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// `<path>.bak`
pub fn backup_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".bak");
    PathBuf::from(s)
}

/// Replace `path` with `bytes`. If a different file is already there, it is
/// first saved as `<path>.bak` (replacing an older backup), so a customised
/// Dockerfile or deploy script is never lost to a scaffold/reinstall.
/// Returns the backup path when one was written.
pub fn write_with_backup(path: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<Option<PathBuf>> {
    let mut backup = None;
    if let Ok(existing) = fs::read(path) {
        if existing != bytes {
            let b = backup_path(path);
            write_atomic(&b, &existing, None)?;
            backup = Some(b);
        }
    }
    write_atomic(path, bytes, mode)?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("bishop-fsutil-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn backs_up_only_when_content_differs() {
        let d = tmpdir();
        let p = d.join("Dockerfile");
        assert_eq!(write_with_backup(&p, b"one", None).unwrap(), None);
        assert_eq!(write_with_backup(&p, b"one", None).unwrap(), None);
        assert!(!backup_path(&p).exists());
        let b = write_with_backup(&p, b"two", None).unwrap().unwrap();
        assert_eq!(b, d.join("Dockerfile.bak"));
        assert_eq!(fs::read(&b).unwrap(), b"one");
        assert_eq!(fs::read(&p).unwrap(), b"two");
        // No temp files left behind.
        assert_eq!(fs::read_dir(&d).unwrap().count(), 2);
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn sets_or_keeps_mode() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmpdir();
        let p = d.join("deploy");
        write_with_backup(&p, b"#!/bin/bash\n", Some(0o755)).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o755);
        write_atomic(&p, b"#!/bin/bash\necho\n", None).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o755);
        fs::remove_dir_all(&d).unwrap();
    }
}
