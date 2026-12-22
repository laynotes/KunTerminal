//! A download can spend a long time awaiting network or disk I/O. Keep
//! writes private until the request future itself commits the new file.
//! Cancelling the future drops the staging guard, even if its blocking worker
//! finishes later. A worker never renames, truncates or deletes the target.

use std::io::Write;
use std::path::Path;

use super::Result;

const FAILED: &str = "LOCAL_WRITE_FAILED";
const INVALID: &str = "INVALID_LOCAL_PATH";
const EXISTS: &str = "DESTINATION_EXISTS";
const CHANGED: &str = "DESTINATION_CHANGED";

pub(in crate::mcp) use platform::Download;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod platform {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::path::PathBuf;

    use rustix::fs::{
        AtFlags, FileType, Mode, OFlags, RenameFlags, Stat, fchmod, fstat, openat, renameat,
        renameat_with, statat, unlinkat,
    };
    use rustix::io::Errno;
    use uuid::Uuid;

    use super::*;
    use crate::mcp::upload::source::open_parent;

    pub(in crate::mcp) struct Download {
        parent: File,
        path: PathBuf,
        previous: Option<Stat>,
        name: String,
        file: File,
    }

    fn destination(parent: &File, name: &OsStr) -> Result<Option<Stat>> {
        match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => Ok(None),
            Err(_) => Err(FAILED),
            Ok(stat)
                if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
                    && stat.st_nlink == 1 =>
            {
                Ok(Some(stat))
            }
            Ok(_) => Err(INVALID),
        }
    }

    fn same_file(a: &Stat, b: &Stat) -> bool {
        a.st_dev == b.st_dev && a.st_ino == b.st_ino
    }

    impl Download {
        pub(in crate::mcp) fn new(path: &Path, overwrite: bool) -> Result<Self> {
            let parent = open_parent(path).map_err(|_| INVALID)?;
            let previous = destination(&parent, path.file_name().ok_or(INVALID)?)?;
            if previous.is_some() && !overwrite {
                return Err(EXISTS);
            }
            let name = format!(".kunterminal-{}.part", Uuid::new_v4());
            let flags =
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW;
            let file =
                openat(&parent, &name, flags, Mode::RUSR | Mode::WUSR).map_err(|_| FAILED)?;
            Ok(Self {
                parent,
                path: path.into(),
                previous,
                name,
                file: file.into(),
            })
        }

        pub(in crate::mcp) fn stage(mut self, bytes: &[u8]) -> Result<Self> {
            self.file.write_all(bytes).map_err(|_| FAILED)?;
            self.file.flush().map_err(|_| FAILED)?;
            Ok(self)
        }

        fn still_owns_part(&self) -> bool {
            let Ok(open) = fstat(&self.file) else {
                return false;
            };
            statat(&self.parent, &self.name, AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|current| same_file(&open, &current) && current.st_nlink == 1)
        }

        pub(in crate::mcp) fn commit(mut self, authorized: impl Fn() -> bool) -> Result<()> {
            let name = self.path.file_name().ok_or(INVALID)?;
            let parent = open_parent(&self.path).map_err(|_| INVALID)?;
            if !same_file(
                &fstat(parent).map_err(|_| FAILED)?,
                &fstat(&self.parent).map_err(|_| FAILED)?,
            ) || !self.still_owns_part()
            {
                return Err(CHANGED);
            }
            if !authorized() {
                return Err("NOT_AVAILABLE");
            }
            if let Some(old) = &self.previous {
                let current = destination(&self.parent, name)?.ok_or(CHANGED)?;
                if !same_file(old, &current)
                    || old.st_ctime != current.st_ctime
                    || old.st_ctime_nsec != current.st_ctime_nsec
                    || old.st_size != current.st_size
                {
                    return Err(CHANGED);
                }
                let staged = fstat(&self.file).map_err(|_| FAILED)?;
                if staged.st_uid != old.st_uid
                    || (old.st_mode & 0o070 != 0 && staged.st_gid != old.st_gid)
                {
                    return Err(INVALID);
                }
                // Preserve ordinary permissions only (no setuid/setgid).
                fchmod(&self.file, Mode::from_raw_mode(old.st_mode & 0o777)).map_err(|_| FAILED)?;
                renameat(&self.parent, &self.name, &self.parent, name).map_err(|_| FAILED)?;
            } else {
                renameat_with(
                    &self.parent,
                    &self.name,
                    &self.parent,
                    name,
                    RenameFlags::NOREPLACE,
                )
                .map_err(|err| if err == Errno::EXIST { EXISTS } else { FAILED })?;
            }
            self.name.clear();
            Ok(())
        }
    }

    impl Drop for Download {
        fn drop(&mut self) {
            if !self.name.is_empty() && self.still_owns_part() {
                let _ = unlinkat(&self.parent, &self.name, AtFlags::empty());
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::fs::File;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::PathBuf;
    use tempfile::NamedTempFile;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW, ReplaceFileW,
    };

    pub(in crate::mcp) struct Download {
        part: NamedTempFile,
        path: PathBuf,
        previous: Option<(u64, u64, u64)>,
        // Deny delete sharing on each ancestor until the temporary file goes away.
        _parents: Vec<File>,
    }

    fn destination(path: &Path) -> Result<Option<(u64, u64, u64)>> {
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(FAILED),
            Ok(m) if m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 => {
                Ok(Some((m.creation_time(), m.last_write_time(), m.len())))
            }
            Ok(_) => Err(INVALID),
        }
    }

    impl Download {
        pub(in crate::mcp) fn new(path: &Path, overwrite: bool) -> Result<Self> {
            let parent = path.parent().ok_or(INVALID)?;
            let drive = path.as_os_str().encode_wide().next().ok_or(INVALID)?;
            let root = [drive, b':' as u16, b'\\' as u16, 0];
            // SAFETY: root is a NUL-terminated drive root.
            if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3) {
                return Err(INVALID);
            }
            let mut parents = Vec::new();
            for dir in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
                let handle = File::options()
                    .read(true)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(dir)
                    .map_err(|_| INVALID)?;
                let meta = handle.metadata().map_err(|_| INVALID)?;
                if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    return Err(INVALID);
                }
                parents.push(handle);
            }
            let previous = destination(path)?;
            if previous.is_some() && !overwrite {
                return Err(EXISTS);
            }
            let part = NamedTempFile::new_in(parent).map_err(|_| FAILED)?;
            Ok(Self {
                part,
                path: path.into(),
                previous,
                _parents: parents,
            })
        }

        pub(in crate::mcp) fn stage(mut self, bytes: &[u8]) -> Result<Self> {
            self.part.write_all(bytes).map_err(|_| FAILED)?;
            self.part.flush().map_err(|_| FAILED)?;
            Ok(self)
        }

        pub(in crate::mcp) fn commit(self, authorized: impl Fn() -> bool) -> Result<()> {
            if !authorized() {
                return Err("NOT_AVAILABLE");
            }
            if self.previous.is_some() {
                if destination(&self.path)? != self.previous {
                    return Err(CHANGED);
                }
                let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
                let path = wide(&self.path);
                let part = self.part.into_temp_path();
                let source = wide(&part);
                // SAFETY: both paths are live, NUL-terminated strings. ReplaceFileW
                // keeps the destination's ACL and fails on metadata merge errors.
                if unsafe {
                    ReplaceFileW(
                        path.as_ptr(),
                        source.as_ptr(),
                        std::ptr::null(),
                        0,
                        std::ptr::null(),
                        std::ptr::null(),
                    )
                } == 0
                {
                    return Err(FAILED);
                }
            } else {
                self.part.persist_noclobber(&self.path).map_err(|e| {
                    if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                        EXISTS
                    } else {
                        FAILED
                    }
                })?;
            }
            Ok(())
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use super::*;
    pub(in crate::mcp) struct Download;
    impl Download {
        pub(in crate::mcp) fn new(_: &Path, _: bool) -> Result<Self> {
            Err(INVALID)
        }
        pub(in crate::mcp) fn stage(self, _: &[u8]) -> Result<Self> {
            Err(INVALID)
        }
        pub(in crate::mcp) fn commit(self, _: impl Fn() -> bool) -> Result<()> {
            Err(INVALID)
        }
    }
}
