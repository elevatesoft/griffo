use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use super::{SaveError, SaveGate};

#[derive(PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    len: u64,
    modified: (i64, i64),
}

impl From<&Metadata> for Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
        }
    }
}

pub(super) struct Source {
    requested: PathBuf,
    resolved: PathBuf,
    stamp: Stamp,
    copy_mode: u32,
}

impl Source {
    pub(super) fn for_open(requested: PathBuf, resolved: PathBuf, meta: &Metadata) -> Self {
        Self {
            requested,
            resolved,
            stamp: meta.into(),
            copy_mode: meta.mode() & 0o777,
        }
    }

    fn path_still_matches(&self) -> Result<(), SaveError> {
        let resolved = fs::canonicalize(&self.requested).map_err(|_| SaveError::SourceChanged)?;
        let meta = resolved
            .symlink_metadata()
            .map_err(|_| SaveError::SourceChanged)?;
        if resolved != self.resolved || !meta.is_file() || Stamp::from(&meta) != self.stamp {
            return Err(SaveError::SourceChanged);
        }
        Ok(())
    }

    pub(super) fn check(&self) -> Result<(), SaveError> {
        self.path_still_matches()
    }

    pub(super) fn copy_mode(&self) -> u32 {
        fs::metadata(&self.resolved)
            .ok()
            .filter(|meta| Stamp::from(meta) == self.stamp)
            .map_or(self.copy_mode, |meta| meta.mode() & 0o777)
    }

    pub(super) fn replace(
        &self,
        original: &[u8],
        bytes: &[u8],
        gate: &SaveGate,
    ) -> Result<(), SaveError> {
        self.path_still_matches()?;
        let mut source = File::open(&self.resolved).map_err(|_| SaveError::SourceChanged)?;
        self.check_fd(&source)?;

        let mut read = [0u8; 32 * 1024];
        for chunk in original.chunks(read.len()) {
            let here = &mut read[..chunk.len()];
            source
                .read_exact(here)
                .map_err(|_| SaveError::SourceChanged)?;
            if here != chunk {
                return Err(SaveError::SourceChanged);
            }
        }
        self.check_fd(&source)?;

        let (temporary, staged) = stage(&self.resolved, bytes)?;
        loop {
            let before = change_time(&source)?;
            copy_metadata(&source, &staged).map_err(SaveError::Io)?;
            staged.sync_all().map_err(SaveError::Io)?;
            if change_time(&source)? == before {
                break;
            }
        }
        self.check_fd(&source)?;
        self.path_still_matches()?;
        gate.replace()?;
        fs::rename(&temporary.0, &self.resolved).map_err(SaveError::Io)
    }

    fn check_fd(&self, source: &File) -> Result<(), SaveError> {
        let meta = source.metadata().map_err(|_| SaveError::SourceChanged)?;
        if Stamp::from(&meta) != self.stamp {
            return Err(SaveError::SourceChanged);
        }
        Ok(())
    }
}

fn change_time(file: &File) -> Result<(i64, i64), SaveError> {
    let meta = file.metadata().map_err(|_| SaveError::SourceChanged)?;
    Ok((meta.ctime(), meta.ctime_nsec()))
}

fn copy_metadata(source: &File, destination: &File) -> io::Result<()> {
    unsafe extern "C" {
        fn fcopyfile(from: i32, to: i32, state: *mut std::ffi::c_void, flags: u32) -> i32;
    }
    const COPYFILE_METADATA: u32 = 0b111;
    let result = unsafe {
        fcopyfile(
            source.as_raw_fd(),
            destination.as_raw_fd(),
            std::ptr::null_mut(),
            COPYFILE_METADATA,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    let from = source.metadata()?;
    let to = destination.metadata()?;
    if (from.mode(), from.uid(), from.gid()) != (to.mode(), to.uid(), to.gid()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The PDF’s original file permissions could not be preserved.",
        ));
    }
    destination.set_modified(std::time::SystemTime::now())
}

pub(super) fn check_destination(destination: &Path) -> Result<(), SaveError> {
    match destination.symlink_metadata() {
        Ok(_) => Err(SaveError::Exists),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(SaveError::Io(error)),
        Err(_) => Ok(()),
    }
}

pub(super) fn publish_copy(destination: &Path, bytes: &[u8], mode: u32) -> Result<(), SaveError> {
    let (temporary, staged) = stage(destination, bytes)?;
    staged
        .set_permissions(fs::Permissions::from_mode(mode))
        .map_err(SaveError::Io)?;
    staged.sync_all().map_err(SaveError::Io)?;
    fs::hard_link(&temporary.0, destination).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => SaveError::Exists,
        _ => SaveError::Io(error),
    })
}

struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn stage(destination: &Path, bytes: &[u8]) -> Result<(TempFile, File), SaveError> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let mut options = OpenOptions::new();
    options.mode(0o600).create_new(true).write(true);
    loop {
        let serial = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path =
            destination.with_file_name(format!(".griffo-{}-{serial}.tmp", std::process::id()));
        match options.open(&path) {
            Ok(mut writer) => {
                let temp = TempFile(path);
                writer.write_all(bytes).map_err(SaveError::Io)?;
                return Ok((temp, writer));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(SaveError::Io(error)),
        }
    }
}
