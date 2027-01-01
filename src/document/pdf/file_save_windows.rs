use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, HANDLE},
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_READONLY, FILE_SHARE_DELETE,
            FILE_SHARE_READ, GetFileInformationByHandle, MOVEFILE_WRITE_THROUGH, MoveFileExW,
            REPLACE_FILE_FLAGS, ReplaceFileW,
        },
    },
    core::PCWSTR,
};

use super::{SaveError, SaveGate, VerifiedCopy};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    volume: u32,
    file: (u32, u32),
    len: (u32, u32),
    modified: (u32, u32),
}

impl Stamp {
    fn of(file: &File) -> io::Result<Self> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
            .map_err(system)?;
        Ok(Self {
            volume: info.dwVolumeSerialNumber,
            file: (info.nFileIndexHigh, info.nFileIndexLow),
            len: (info.nFileSizeHigh, info.nFileSizeLow),
            modified: (
                info.ftLastWriteTime.dwHighDateTime,
                info.ftLastWriteTime.dwLowDateTime,
            ),
        })
    }

    fn at(path: &Path) -> io::Result<Self> {
        Self::of(&File::open(path)?)
    }
}

pub(super) struct Source {
    requested: PathBuf,
    resolved: PathBuf,
    stamp: Stamp,
}

impl Source {
    pub(super) fn for_open(path: &Path, file: &File) -> io::Result<Self> {
        let requested = std::path::absolute(path)?;
        Ok(Self {
            resolved: resolve(&requested),
            requested,
            stamp: Stamp::of(file)?,
        })
    }

    pub(super) fn check(&self) -> Result<(), SaveError> {
        if resolve(&self.requested) != self.resolved {
            return Err(SaveError::SourceChanged);
        }
        match Stamp::at(&self.resolved) {
            Ok(stamp) if stamp == self.stamp => Ok(()),
            Err(error) if in_use(&error) => Err(SaveError::Io(error)),
            _ => Err(SaveError::SourceChanged),
        }
    }

    pub(super) fn replace(&self, copy: &VerifiedCopy, gate: &SaveGate) -> Result<(), SaveError> {
        self.check()?;
        let mut source = hold(&self.resolved).map_err(SaveError::Io)?;
        self.check_held(&source)?;
        let mut read = [0u8; 32 * 1024];
        for chunk in copy.original().chunks(read.len()) {
            let here = &mut read[..chunk.len()];
            source
                .read_exact(here)
                .map_err(|_| SaveError::SourceChanged)?;
            if here != chunk {
                return Err(SaveError::SourceChanged);
            }
        }
        let staged = stage(&self.resolved, copy.bytes())?;
        self.check_held(&source)?;
        self.check()?;
        gate.replace()?;
        exchange(&self.resolved, &staged.0, self.stamp)?;
        Ok(())
    }

    fn check_held(&self, source: &File) -> Result<(), SaveError> {
        match Stamp::of(source) {
            Ok(stamp) if stamp == self.stamp => Ok(()),
            _ => Err(SaveError::SourceChanged),
        }
    }
}

pub(super) fn check_destination(destination: &Path) -> Result<(), SaveError> {
    match destination.symlink_metadata() {
        Ok(_) => Err(SaveError::Exists),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(SaveError::Io(error)),
        Err(_) => Ok(()),
    }
}

pub(super) fn publish_copy(destination: &Path, copy: &VerifiedCopy) -> Result<(), SaveError> {
    let staged = stage(destination, copy.bytes())?;
    move_new(&staged.0, destination)
}

pub(crate) fn copy_unedited(source: &Path, destination: &Path) -> Result<(), SaveError> {
    check_destination(destination)?;
    let staged = TempFile(spare(destination));
    fs::copy(source, &staged.0).map_err(SaveError::Io)?;
    let mut permissions = fs::metadata(&staged.0)
        .map_err(SaveError::Io)?
        .permissions();
    if permissions.readonly() {
        permissions.set_readonly(false);
        fs::set_permissions(&staged.0, permissions).map_err(SaveError::Io)?;
    }
    OpenOptions::new()
        .write(true)
        .open(&staged.0)
        .and_then(|file| file.sync_all())
        .map_err(SaveError::Io)?;
    move_new(&staged.0, destination)
}

pub(crate) fn replace_existing(staged: &Path, target: &Path) -> Result<(), SaveError> {
    let target = resolve(target);
    let held = hold(&target).map_err(SaveError::Io)?;
    let stamp = Stamp::of(&held).map_err(SaveError::Io)?;
    exchange(&target, staged, stamp)
}

fn exchange(target: &Path, staged: &Path, expected: Stamp) -> Result<(), SaveError> {
    let backup = spare(target);
    if let Err(error) = replace_file(target, staged, &backup) {
        if backup.exists() && !target.exists() {
            move_new(&backup, target).map_err(|_| set_aside(&backup))?;
        }
        return Err(SaveError::Io(error));
    }
    settle(target, &backup, expected)
}

fn settle(target: &Path, backup: &Path, expected: Stamp) -> Result<(), SaveError> {
    let Some(found) = retry(|| Stamp::at(backup)) else {
        return Ok(());
    };
    if (found.len, found.modified) != (expected.len, expected.modified) {
        let discarded = TempFile(spare(target));
        replace_file(target, backup, &discarded.0).map_err(|_| set_aside(backup))?;
        return Err(SaveError::SourceChanged);
    }
    retry(|| fs::remove_file(backup));
    Ok(())
}

fn retry<T>(mut attempt: impl FnMut() -> io::Result<T>) -> Option<T> {
    for _ in 0..5 {
        if let Ok(value) = attempt() {
            return Some(value);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

fn in_use(error: &io::Error) -> bool {
    [ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION]
        .iter()
        .any(|code| error.raw_os_error() == Some(code.0 as i32))
}

fn set_aside(backup: &Path) -> SaveError {
    SaveError::Io(io::Error::other(format!(
        "the original is safe in the same folder, named {}",
        backup.file_name().unwrap_or_default().to_string_lossy()
    )))
}

fn hold(path: &Path) -> io::Result<File> {
    if fs::metadata(path)?.file_attributes() & FILE_ATTRIBUTE_READONLY.0 != 0 {
        return Err(io::Error::other("it is read-only"));
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0)
        .open(path)
}

fn replace_file(target: &Path, staged: &Path, backup: &Path) -> io::Result<()> {
    let (target, staged, backup) = (wide(target), wide(staged), wide(backup));
    unsafe {
        ReplaceFileW(
            PCWSTR(target.as_ptr()),
            PCWSTR(staged.as_ptr()),
            PCWSTR(backup.as_ptr()),
            REPLACE_FILE_FLAGS(0),
            None,
            None,
        )
    }
    .map_err(system)
}

fn move_new(from: &Path, to: &Path) -> Result<(), SaveError> {
    let (from, to) = (wide(from), wide(&beside(to)));
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|error| match system(error) {
        error if error.kind() == io::ErrorKind::AlreadyExists => SaveError::Exists,
        error => SaveError::Io(error),
    })
}

fn system(error: windows::core::Error) -> io::Error {
    let code = error.code().0;
    io::Error::from_raw_os_error(if code as u32 >> 16 == 0x8007 {
        code & 0xFFFF
    } else {
        code
    })
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn resolve(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

fn beside(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) => resolve(folder).join(name),
        _ => path.to_owned(),
    }
}

struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn spare(destination: &Path) -> PathBuf {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let destination = beside(destination);
    loop {
        let serial = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path =
            destination.with_file_name(format!(".griffo-{}-{serial}.tmp", std::process::id()));
        if path.symlink_metadata().is_err() {
            return path;
        }
    }
}

fn stage(destination: &Path, bytes: &[u8]) -> Result<TempFile, SaveError> {
    stage_reserving(destination, bytes, bytes.len() as u64)
}

fn stage_reserving(destination: &Path, bytes: &[u8], reserve: u64) -> Result<TempFile, SaveError> {
    let path = spare(destination);
    let mut writer = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .map_err(SaveError::Io)?;
    let staged = TempFile(path);
    let written = writer
        .set_len(reserve)
        .and_then(|()| writer.write_all(bytes))
        .and_then(|()| writer.sync_all());
    drop(writer);
    written.map_err(SaveError::Io)?;
    Ok(staged)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use crate::document::FixedPdf;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let base = std::env::var_os("GRIFFO_SAVE_FOLDER")
                .map_or_else(std::env::temp_dir, PathBuf::from);
            let path = base.join(format!("griffo-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn pdf(&self) -> (PathBuf, Vec<u8>) {
            let path = self.0.join("made up.pdf");
            fs::write(&path, three_pages()).unwrap();
            (path, three_pages())
        }

        fn names(&self) -> Vec<String> {
            fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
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

    fn permissions(path: &Path) -> String {
        let output = Command::new("icacls").arg(path).output().unwrap();
        assert!(output.status.success());
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[test]
    fn a_failure_before_exchange_does_not_claim_the_original() {
        let folder = Folder::new("gate");
        let (path, original) = folder.pdf();
        let pdf = FixedPdf::open(&path, None).unwrap();
        let held = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(&path)
            .unwrap();
        let gate = SaveGate::default();
        assert!(matches!(
            pdf.replace_original(&[0, 2], &gate),
            Err(SaveError::Io(_))
        ));
        assert!(gate.abandon());
        drop(held);
        assert!(matches!(
            pdf.replace_original(&[0, 2], &gate),
            Err(SaveError::Io(error)) if error.kind() == io::ErrorKind::Interrupted
        ));
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(folder.names(), ["made up.pdf"]);
    }

    #[test]
    fn saving_keeps_permissions_attributes_and_streams() {
        let folder = Folder::new("keeps");
        let (path, _) = folder.pdf();
        let stream = PathBuf::from(format!("{}:Zone.Identifier", path.display()));
        fs::write(&stream, "[ZoneTransfer]").unwrap();
        for command in [
            Command::new("icacls")
                .arg(&path)
                .args(["/grant", "*S-1-1-0:(R)"]),
            Command::new("attrib").arg("+h").arg(&path),
        ] {
            assert!(command.output().unwrap().status.success());
        }
        let before = fs::metadata(&path).unwrap();
        let allowed = permissions(&path);
        let document = FixedPdf::open(&path, None).unwrap();
        document.save_in_place(&[0, 2]).unwrap();

        let after = fs::metadata(&path).unwrap();
        assert_eq!(FixedPdf::open(&path, None).unwrap().pages().len(), 2);
        assert_eq!(after.file_attributes(), before.file_attributes());
        assert_eq!(after.creation_time(), before.creation_time());
        assert_eq!(permissions(&path), allowed);
        assert_eq!(fs::read_to_string(&stream).unwrap(), "[ZoneTransfer]");
        assert_eq!(folder.names(), ["made up.pdf"]);

        let saved = fs::read(&path).unwrap();
        assert!(matches!(
            document.save_in_place(&[0]),
            Err(SaveError::SourceChanged)
        ));
        assert_eq!(fs::read(&path).unwrap(), saved);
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
    fn a_read_only_or_locked_file_is_left_alone() {
        let folder = Folder::new("locked");
        let (path, bytes) = folder.pdf();
        let document = FixedPdf::open(&path, None).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions.clone()).unwrap();
        assert!(matches!(
            document.save_in_place(&[0]),
            Err(SaveError::Io(error)) if error.to_string() == "it is read-only"
        ));
        assert_eq!(folder.names(), ["made up.pdf"]);
        permissions.set_readonly(false);
        fs::set_permissions(&path, permissions).unwrap();

        for share in [0, FILE_SHARE_READ.0] {
            let other = OpenOptions::new()
                .read(true)
                .share_mode(share)
                .open(&path)
                .unwrap();
            assert!(matches!(
                document.save_in_place(&[0]),
                Err(SaveError::Io(error)) if in_use(&error)
            ));
            drop(other);
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert_eq!(folder.names(), ["made up.pdf"]);
        }
        document.save_in_place(&[0]).unwrap();
        assert_eq!(FixedPdf::open(&path, None).unwrap().pages().len(), 1);
    }

    #[test]
    fn a_full_disk_leaves_the_original_and_no_partial_file() {
        let folder = Folder::new("full");
        let (path, bytes) = folder.pdf();
        let result = stage_reserving(&path, &bytes, 8 << 40);
        assert!(matches!(
            result.map(|_| ()),
            Err(SaveError::Io(error)) if error.kind() == io::ErrorKind::StorageFull
        ));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(folder.names(), ["made up.pdf"]);
    }

    #[test]
    fn a_failed_or_mistaken_swap_puts_the_file_back() {
        let folder = Folder::new("swap");
        let (path, bytes) = folder.pdf();
        let stamp = Stamp::at(&path).unwrap();
        let staged = stage(&path, b"new").unwrap();
        let blocked = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&staged.0)
            .unwrap();
        assert!(matches!(
            exchange(&path, &staged.0, stamp),
            Err(SaveError::Io(_))
        ));
        drop(blocked);
        assert_eq!(fs::read(&path).unwrap(), bytes);

        fs::write(&path, "written by another program").unwrap();
        assert!(matches!(
            exchange(&path, &staged.0, stamp),
            Err(SaveError::SourceChanged)
        ));
        drop(staged);
        assert_eq!(fs::read(&path).unwrap(), b"written by another program");
        assert_eq!(folder.names(), ["made up.pdf"]);
    }

    #[test]
    fn a_backup_that_cannot_be_read_is_kept() {
        let folder = Folder::new("backup");
        let (path, bytes) = folder.pdf();
        let stamp = Stamp::at(&path).unwrap();
        let backup = spare(&path);
        fs::rename(&path, &backup).unwrap();
        fs::write(&path, b"new").unwrap();
        let blocked = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_DELETE.0)
            .open(&backup)
            .unwrap();
        settle(&path, &backup, stamp).unwrap();
        drop(blocked);
        assert_eq!(fs::read(&backup).unwrap(), bytes);
        assert_eq!(fs::read(&path).unwrap(), b"new");

        settle(&path, &backup, stamp).unwrap();
        assert_eq!(folder.names(), ["made up.pdf"]);
    }

    #[test]
    fn save_as_never_replaces_a_file_unless_asked() {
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
            copy_unedited(&path, &copy),
            Err(SaveError::Exists)
        ));
        assert!(matches!(move_new(&path, &copy), Err(SaveError::Exists)));
        assert_eq!(fs::read(&copy).unwrap(), saved);

        let staged = folder.0.join("staged");
        copy_unedited(&path, &staged).unwrap();
        replace_existing(&staged, &copy).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), bytes);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(folder.names().len(), 2);
    }
}
