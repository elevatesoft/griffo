use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use super::{SaveError, SaveGate};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::{copy_metadata, move_new, open_source, sync_folder};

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
        let mut source = open_source(&self.resolved)?;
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
        fs::rename(&temporary.0, &self.resolved).map_err(SaveError::Io)?;
        #[cfg(target_os = "linux")]
        sync_folder(&self.resolved);
        Ok(())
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

#[cfg(target_os = "macos")]
fn open_source(path: &Path) -> Result<File, SaveError> {
    File::open(path).map_err(|_| SaveError::SourceChanged)
}

#[cfg(target_os = "macos")]
fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    fs::hard_link(from, to)
}

#[cfg(target_os = "macos")]
fn copy_metadata(source: &File, destination: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;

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
    publish(&temporary, &staged, destination, mode)
}

fn publish(
    temporary: &TempFile,
    staged: &File,
    destination: &Path,
    mode: u32,
) -> Result<(), SaveError> {
    staged
        .set_permissions(fs::Permissions::from_mode(mode))
        .map_err(SaveError::Io)?;
    staged.sync_all().map_err(SaveError::Io)?;
    move_new(&temporary.0, destination).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => SaveError::Exists,
        _ => SaveError::Io(error),
    })?;
    #[cfg(target_os = "linux")]
    sync_folder(destination);
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn copy_unedited(source: &Path, destination: &Path) -> Result<(), SaveError> {
    check_destination(destination)?;
    let mut source = File::open(source).map_err(SaveError::Io)?;
    let mode = source.metadata().map_err(SaveError::Io)?.mode() & 0o777;
    let (temporary, mut staged) = stage(destination, &[])?;
    io::copy(&mut source, &mut staged).map_err(SaveError::Io)?;
    publish(&temporary, &staged, destination, mode | 0o200)
}

#[cfg(target_os = "linux")]
pub(crate) fn replace_existing(staged: &Path, target: &Path) -> Result<(), SaveError> {
    let target = fs::canonicalize(target).map_err(SaveError::Io)?;
    let existing = open_source(&target)?;
    let written = File::open(staged).map_err(SaveError::Io)?;
    written
        .set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(SaveError::Io)?;
    copy_metadata(&existing, &written).map_err(SaveError::Io)?;
    written.sync_all().map_err(SaveError::Io)?;
    fs::rename(staged, &target).map_err(SaveError::Io)?;
    sync_folder(&target);
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::FixedPdf;

    pub(super) struct Folder(pub PathBuf);

    impl Folder {
        pub fn new(name: &str) -> Self {
            let base = std::env::var_os("GRIFFO_SAVE_FOLDER")
                .map_or_else(std::env::temp_dir, PathBuf::from);
            let path = base.join(format!("griffo-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        pub fn pdf(&self) -> (PathBuf, Vec<u8>) {
            let path = self.0.join("made up.pdf");
            fs::write(&path, three_pages()).unwrap();
            (path, three_pages())
        }

        pub fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn three_pages() -> Vec<u8> {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 /MediaBox [0 0 200 300] >>",
            "<< /Type /Page /Parent 2 0 R >>",
            "<< /Type /Page /Parent 2 0 R >>",
            "<< /Type /Page /Parent 2 0 R >>",
        ];
        let mut file = String::from("%PDF-1.7\n");
        let mut table = String::from("0000000000 65535 f \n");
        for (index, object) in objects.iter().enumerate() {
            table += &format!("{:010} 00000 n \n", file.len());
            file += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
        }
        let start = file.len();
        file += &format!(
            "xref\n0 6\n{table}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"
        );
        file.into_bytes()
    }

    #[test]
    fn a_file_changed_moved_or_deleted_by_another_program_is_left_alone() {
        let folder = Folder::new("changed");
        let (path, bytes) = folder.pdf();
        let changed = |document: &FixedPdf| {
            assert!(matches!(
                document.save_in_place(&[0]),
                Err(SaveError::SourceChanged)
            ));
        };

        let document = FixedPdf::open(&path, None).unwrap();
        let mut edited = bytes.clone();
        edited[6] = b'6';
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&path, &edited).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        changed(&document);
        assert_eq!(fs::read(&path).unwrap(), edited);

        let document = FixedPdf::open(&path, None).unwrap();
        let moved = folder.0.join("moved.pdf");
        fs::rename(&path, &moved).unwrap();
        changed(&document);
        assert_eq!(folder.names(), ["moved.pdf"]);
        fs::write(&path, &edited).unwrap();
        changed(&document);
        assert_eq!(fs::read(&path).unwrap(), edited);
        assert_eq!(fs::read(&moved).unwrap(), edited);

        fs::remove_file(&path).unwrap();
        changed(&document);
        assert_eq!(folder.names(), ["moved.pdf"]);
    }

    #[test]
    fn a_read_only_folder_is_left_alone() {
        let folder = Folder::new("read-only");
        if fs::metadata(&folder.0).unwrap().uid() == 0 {
            return;
        }
        let (path, bytes) = folder.pdf();
        let document = FixedPdf::open(&path, None).unwrap();
        fs::set_permissions(&folder.0, fs::Permissions::from_mode(0o500)).unwrap();
        for result in [
            document.save_in_place(&[0]),
            document.save_copy(&folder.0.join("copy.pdf"), &[0]),
        ] {
            assert!(matches!(
                result,
                Err(SaveError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied
            ));
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(folder.names(), ["made up.pdf"]);
    }

    #[test]
    #[ignore = "needs GRIFFO_FULL_VOLUME, the path of a small volume it can fill"]
    fn a_full_disk_leaves_the_original_and_no_partial_file() {
        let volume = PathBuf::from(std::env::var_os("GRIFFO_FULL_VOLUME").unwrap());
        let folder = Folder(volume.join("griffo-full"));
        fs::create_dir(&folder.0).unwrap();
        let (path, bytes) = folder.pdf();
        let document = FixedPdf::open(&path, None).unwrap();
        let filler = folder.0.join("filler");
        let mut writer = File::create(&filler).unwrap();
        for size in [64 * 1024, 4096, 512] {
            while writer
                .write_all(&vec![1; size])
                .and_then(|()| writer.sync_all())
                .is_ok()
            {}
        }
        for result in [
            document.save_in_place(&[0]),
            document.save_copy(&folder.0.join("copy.pdf"), &[0]),
        ] {
            assert!(matches!(
                result,
                Err(SaveError::Io(error)) if error.kind() == io::ErrorKind::StorageFull
            ));
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(folder.names(), ["filler", "made up.pdf"]);

        drop(writer);
        fs::remove_file(&filler).unwrap();
        document.save_in_place(&[0]).unwrap();
        assert_eq!(FixedPdf::open(&path, None).unwrap().pages().len(), 1);
        assert_eq!(folder.names(), ["made up.pdf"]);
    }

    #[test]
    fn save_as_never_replaces_a_file() {
        let folder = Folder::new("save-as");
        let (path, bytes) = folder.pdf();
        let document = FixedPdf::open(&path, None).unwrap();
        let copy = folder.0.join("copy.pdf");
        document.save_copy(&copy, &[1]).unwrap();
        let saved = fs::read(&copy).unwrap();
        assert!(matches!(
            document.save_copy(&copy, &[0, 1]),
            Err(SaveError::Exists)
        ));
        assert!(matches!(
            publish_copy(&copy, b"new", 0o600),
            Err(SaveError::Exists)
        ));
        assert_eq!(fs::read(&copy).unwrap(), saved);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(folder.names(), ["copy.pdf", "made up.pdf"]);
    }
}
