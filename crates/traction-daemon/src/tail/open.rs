//! Open only ordinary files below the configured Harness root. Each open
//! starts from a directory handle and refuses filesystem redirects.

use std::fs::File;
use std::io;
use std::path::{Component, Path};

fn invalid_path() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid Harness log path")
}

pub(super) fn directory(root: &Path, relative: &Path) -> io::Result<File> {
    let base = platform::root(root)?;
    if relative.as_os_str().is_empty() {
        Ok(base)
    } else {
        open(&base, relative, true)
    }
}

pub(super) fn log(root: &Path, relative: &Path) -> io::Result<File> {
    open(&platform::root(root)?, relative, false)
}

fn open(base: &File, relative: &Path, directory: bool) -> io::Result<File> {
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(invalid_path());
    }
    platform::relative(base, relative, directory)
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;

    pub(super) fn root(path: &Path) -> io::Result<File> {
        let rest = path.strip_prefix("/").map_err(|_| invalid_path())?;
        let volume = File::open("/")?;
        if rest.as_os_str().is_empty() {
            Ok(volume)
        } else {
            open(&volume, rest, true)
        }
    }

    pub(super) fn relative(base: &File, path: &Path, directory: bool) -> io::Result<File> {
        let mut parts = path.iter().peekable();
        let mut parent = None::<File>;
        while let Some(name) = parts.next() {
            let name = CString::new(name.as_bytes()).map_err(|_| invalid_path())?;
            let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
            let flags = if directory || parts.peek().is_some() {
                flags | libc::O_DIRECTORY
            } else {
                flags
            };
            let parent_fd = parent.as_ref().unwrap_or(base).as_raw_fd();
            // SAFETY: parent_fd stays open for the call, name is terminated,
            // and no creation flags requiring a mode are set.
            let fd = unsafe { libc::openat(parent_fd, name.as_ptr(), flags) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: openat returned a new descriptor owned by this call.
            parent = Some(unsafe { File::from_raw_fd(fd) });
        }
        parent.ok_or_else(invalid_path)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};

    use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_SYNCHRONOUS_IO_NONALERT,
        NtCreateFile,
    };
    use windows_sys::Win32::Foundation::{
        OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, RtlNtStatusToDosError, UNICODE_STRING,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

    pub(super) fn root(path: &Path) -> io::Result<File> {
        let mut parts = path.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(invalid_path());
        };
        if !matches!(parts.next(), Some(Component::RootDir)) {
            return Err(invalid_path());
        }
        let mut volume = PathBuf::from(prefix.as_os_str());
        volume.push(r"\");
        let base = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(SHARE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(volume)?;
        let meta = base.metadata()?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid_path());
        }
        let rest = parts.as_path();
        if rest.as_os_str().is_empty() {
            Ok(base)
        } else {
            open(&base, rest, true)
        }
    }

    pub(super) fn relative(base: &File, path: &Path, directory: bool) -> io::Result<File> {
        let mut name = Vec::<u16>::new();
        for part in path.iter() {
            if !name.is_empty() {
                name.push(u16::from(b'\\'));
            }
            for unit in part.encode_wide() {
                // Each component must remain one ordinary name in NT paths.
                if unit == 0 || [b':', b'/', b'\\'].map(u16::from).contains(&unit) {
                    return Err(invalid_path());
                }
                name.push(unit);
            }
        }
        let bytes = u16::try_from(name.len().saturating_mul(2)).map_err(|_| invalid_path())?;
        let name = UNICODE_STRING {
            Length: bytes,
            MaximumLength: bytes,
            Buffer: name.as_mut_ptr(),
        };
        let attributes = OBJECT_ATTRIBUTES {
            Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: base.as_raw_handle(),
            ObjectName: &name,
            Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
            ..Default::default()
        };
        let mut handle = null_mut();
        let mut status_block = IO_STATUS_BLOCK::default();
        let kind = if directory {
            FILE_DIRECTORY_FILE
        } else {
            FILE_NON_DIRECTORY_FILE
        };
        // SAFETY: all pointers refer to live storage or optional null
        // arguments. The synchronous open uses the supplied directory handle.
        let status = unsafe {
            NtCreateFile(
                &mut handle,
                FILE_GENERIC_READ,
                &attributes,
                &mut status_block,
                null(),
                0,
                SHARE,
                FILE_OPEN,
                FILE_SYNCHRONOUS_IO_NONALERT | kind,
                null(),
                0,
            )
        };
        if status < 0 {
            // SAFETY: this converts an NTSTATUS value returned by NtCreateFile.
            return Err(io::Error::from_raw_os_error(
                unsafe { RtlNtStatusToDosError(status) } as i32,
            ));
        }
        // SAFETY: success creates an owned file handle.
        let file = unsafe { File::from_raw_handle(handle) };
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid_path());
        }
        Ok(file)
    }
}
