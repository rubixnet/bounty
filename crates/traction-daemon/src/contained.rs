//! Open only ordinary files below a directory handle. Each open
//! starts from a directory handle and refuses filesystem redirects.

use std::fs::{File, Metadata};
use std::io;
use std::path::{Component, Path};

fn invalid_path() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid relative file path")
}

pub(crate) fn directory(root: &Path, relative: &Path) -> io::Result<File> {
    let base = platform::root(root)?;
    if relative.as_os_str().is_empty() {
        Ok(base)
    } else {
        open(&base, relative, true)
    }
}

pub(crate) fn log(root: &Path, relative: &Path) -> io::Result<File> {
    open(&platform::root(root)?, relative, false)
}

pub(crate) fn open(base: &File, relative: &Path, directory: bool) -> io::Result<File> {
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
        relative_with_access(base, path, directory, false)
    }

    pub(super) fn relative_with_access(
        base: &File,
        path: &Path,
        directory: bool,
        delete: bool,
    ) -> io::Result<File> {
        use windows_sys::Win32::Storage::FileSystem::DELETE;
        let mut name = Vec::<u16>::new();
        for part in path.iter() {
            if !name.is_empty() {
                name.push(u16::from(b'\\'));
            }
            for unit in part.encode_wide() {
                // Each component must remain one ordinary name in NT paths.
                if u8::try_from(unit).is_ok_and(|byte| b"\0:/\\".contains(&byte)) {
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
                FILE_GENERIC_READ | if delete { DELETE } else { 0 },
                &attributes,
                &mut status_block,
                null(),
                0,
                if delete { FILE_SHARE_READ } else { SHARE },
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

/// Inode + device.
#[cfg(unix)]
pub(crate) fn file_identity(_file: &File, meta: &Metadata) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt;
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}

/// Volume serial number + 64-bit file index.
#[cfg(windows)]
pub(crate) fn file_identity(file: &File, _meta: &Metadata) -> io::Result<String> {
    let info = information(file)?;
    Ok(format!(
        "{:08x}:{:08x}{:08x}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    ))
}

#[cfg(windows)]
fn information(
    file: &File,
) -> io::Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is a valid value of
    // this plain C struct, and the handle is open for the call's duration.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

pub(crate) fn single_link(file: &File) -> io::Result<bool> {
    #[cfg(windows)]
    {
        Ok(information(file)?.nNumberOfLinks == 1)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(file.metadata()?.nlink() == 1)
    }
}

/// Remove one verified leaf through its parent handle. Never resolve a
/// parent path a second time between verification and deletion.
pub(crate) fn remove(
    parent: &File,
    leaf: &Path,
    verify: impl Fn(&File) -> io::Result<()>,
) -> io::Result<()> {
    if leaf.file_name() != Some(leaf.as_os_str()) {
        return Err(invalid_path());
    }
    #[cfg(unix)]
    {
        let file = open(parent, leaf, false)?;
        verify(&file)?;
        staged::remove_verified(parent, leaf, &file, verify)?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
        };
        let file = platform::relative_with_access(parent, leaf, false, true)?;
        verify(&file)?;
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the verified handle and disposition live throughout the call.
        if unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                (&raw const disposition).cast(),
                std::mem::size_of_val(&disposition) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(unix)]
mod staged {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    // Neither staging nor rollback may overwrite a concurrent arrival.
    fn move_new(from: &File, src: &CStr, to: &File, dst: &CStr) -> io::Result<()> {
        let (a, b) = (from.as_raw_fd(), to.as_raw_fd());
        // SAFETY: both directory descriptors and single-component C strings
        // stay alive throughout the call.
        #[cfg(target_os = "macos")]
        let result =
            unsafe { libc::renameatx_np(a, src.as_ptr(), b, dst.as_ptr(), libc::RENAME_EXCL) };
        #[cfg(target_os = "linux")]
        let result =
            unsafe { libc::renameat2(a, src.as_ptr(), b, dst.as_ptr(), libc::RENAME_NOREPLACE) };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub(super) fn remove_verified(
        parent: &File,
        leaf: &Path,
        expected: &File,
        verify: impl Fn(&File) -> io::Result<()>,
    ) -> io::Result<()> {
        let name = CString::new(leaf.as_os_str().as_bytes()).map_err(|_| invalid_path())?;
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
        let nonce = u128::from_ne_bytes(bytes);
        let dir = format!(".traction-purge-{nonce:032x}");
        let stage = CString::new(dir.as_str()).map_err(|_| invalid_path())?;
        // SAFETY: parent is open and stage is a fresh, terminated leaf.
        if unsafe { libc::mkdirat(parent.as_raw_fd(), stage.as_ptr(), 0o700) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let private = open(parent, Path::new(&dir), true)?;
        let meta = private.metadata()?;
        // SAFETY: geteuid takes no arguments.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(io::Error::other("unsafe purge staging directory"));
        }

        // The only operation on the public name is a reversible move. Keep
        // the original descriptor alive so its inode cannot be recycled.
        let result = move_new(parent, &name, &private, &name).and_then(|()| {
            let unlink = || {
                let staged = open(&private, leaf, false)?;
                let before = expected.metadata()?;
                let after = staged.metadata()?;
                if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
                    return Err(io::Error::other("file changed before removal"));
                }
                verify(&staged)?;
                // SAFETY: only the private directory handle and staged leaf
                // are used here. Never unlink the public name.
                if unsafe { libc::unlinkat(private.as_raw_fd(), name.as_ptr(), 0) } != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            };
            unlink().map_err(|error| {
                if move_new(&private, &name, parent, &name).is_err() {
                    return io::Error::other(format!(
                        "{error}. Could not restore the file. Recover it from {dir}/"
                    ));
                }
                error
            })
        });
        // No recursive cleanup, even on failures. An occupied staging
        // directory holds a file the user must be able to recover.
        if open(parent, Path::new(&dir), true)
            .and_then(|file| file.metadata())
            .is_ok_and(|m| (m.dev(), m.ino()) == (meta.dev(), meta.ino()))
        {
            // SAFETY: the directory descriptor and name are still live.
            unsafe { libc::unlinkat(parent.as_raw_fd(), stage.as_ptr(), libc::AT_REMOVEDIR) };
        }
        result
    }

    #[test]
    fn a_new_arrival_at_the_public_name_survives_the_final_unlink() {
        let dir = tempfile::tempdir().unwrap();
        let parent = File::open(dir.path()).unwrap();
        let leaf = Path::new("state");
        let path = dir.path().join(leaf);
        std::fs::write(&path, b"owned").unwrap();
        let expected = open(&parent, leaf, false).unwrap();
        remove_verified(&parent, leaf, &expected, |file| {
            assert_eq!(file.metadata()?.ino(), expected.metadata()?.ino());
            std::fs::write(&path, b"concurrent replacement")
        })
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"concurrent replacement");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn replacement_at_removal_boundary_is_restored_even_with_identical_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let parent = File::open(dir.path()).unwrap();
        let leaf = Path::new("state");
        let path = dir.path().join(leaf);
        std::fs::write(&path, b"same").unwrap();
        let expected = open(&parent, leaf, false).unwrap();
        std::fs::rename(&path, dir.path().join("original")).unwrap();
        std::fs::write(&path, b"same").unwrap();
        let replacement = path.metadata().unwrap().ino();
        let result = remove_verified(&parent, leaf, &expected, |_| Ok(()));
        assert!(result.is_err());
        assert_eq!(path.metadata().unwrap().ino(), replacement);
        assert_eq!(std::fs::read(&path).unwrap(), b"same");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
