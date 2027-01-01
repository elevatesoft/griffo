use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_void},
    fs::{self, File, OpenOptions, Permissions},
    io,
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, PermissionsExt, fchown},
        },
    },
    path::Path,
};

use super::SaveError;

unsafe extern "C" {
    fn flistxattr(file: c_int, names: *mut c_char, size: usize) -> isize;
    fn fgetxattr(file: c_int, name: *const c_char, value: *mut c_void, size: usize) -> isize;
    fn fsetxattr(
        file: c_int,
        name: *const c_char,
        value: *const c_void,
        size: usize,
        flags: c_int,
    ) -> c_int;
    fn fremovexattr(file: c_int, name: *const c_char) -> c_int;
    fn renameat2(
        from_folder: c_int,
        from: *const c_char,
        to_folder: c_int,
        to: *const c_char,
        flags: c_uint,
    ) -> c_int;
}

type Attributes = Vec<(CString, Vec<u8>)>;

pub(super) fn open_source(path: &Path) -> Result<File, SaveError> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => SaveError::SourceChanged,
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                SaveError::Io(io::Error::other("it is read-only"))
            }
            _ => SaveError::Io(error),
        })
}

pub(super) fn copy_metadata(source: &File, destination: &File) -> io::Result<()> {
    let wanted = source.metadata()?;
    let staged = destination.metadata()?;
    if (wanted.uid(), wanted.gid()) != (staged.uid(), staged.gid()) {
        fchown(destination, Some(wanted.uid()), Some(wanted.gid())).map_err(|_| not_kept())?;
    }
    let attributes = attributes(source)?;
    match_attributes(destination, &attributes, false)?;
    if destination.metadata()?.mode() != wanted.mode() {
        destination
            .set_permissions(Permissions::from_mode(wanted.mode() & 0o7777))
            .map_err(|_| not_kept())?;
    }
    match_attributes(destination, &attributes, true)?;

    let kept = destination.metadata()?;
    if (wanted.mode(), wanted.uid(), wanted.gid()) != (kept.mode(), kept.uid(), kept.gid())
        || self::attributes(destination)? != attributes
    {
        return Err(not_kept());
    }
    Ok(())
}

pub(super) fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    const CURRENT_FOLDER: c_int = -100;
    const NO_REPLACE: c_uint = 1;
    let from_name = CString::new(from.as_os_str().as_bytes())?;
    let to_name = CString::new(to.as_os_str().as_bytes())?;
    let moved = unsafe {
        renameat2(
            CURRENT_FOLDER,
            from_name.as_ptr(),
            CURRENT_FOLDER,
            to_name.as_ptr(),
            NO_REPLACE,
        )
    };
    match done(moved) {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
            ) =>
        {
            fs::hard_link(from, to)
        }
        result => result,
    }
}

pub(super) fn sync_folder(file: &Path) {
    if let Some(folder) = file.parent() {
        let _ = File::open(folder).and_then(|folder| folder.sync_all());
    }
}

fn not_kept() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "its permissions couldn’t be kept",
    )
}

fn match_attributes(file: &File, wanted: &Attributes, access_rules: bool) -> io::Result<()> {
    let in_turn = |name: &CStr| name.to_bytes().starts_with(b"system.") == access_rules;
    let present = attributes(file)?;
    for (name, _) in &present {
        if in_turn(name) && !wanted.iter().any(|(other, _)| other == name) {
            done(unsafe { fremovexattr(file.as_raw_fd(), name.as_ptr()) })
                .map_err(|_| not_kept())?;
        }
    }
    for attribute in wanted {
        let (name, value) = attribute;
        if in_turn(name) && !present.contains(attribute) {
            done(unsafe {
                fsetxattr(
                    file.as_raw_fd(),
                    name.as_ptr(),
                    value.as_ptr().cast(),
                    value.len(),
                    0,
                )
            })
            .map_err(|error| match error.kind() {
                io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => error,
                _ => not_kept(),
            })?;
        }
    }
    Ok(())
}

fn attributes(file: &File) -> io::Result<Attributes> {
    let names = match read_sized(|buffer, size| unsafe {
        flistxattr(file.as_raw_fd(), buffer.cast(), size)
    }) {
        Err(error) if error.kind() == io::ErrorKind::Unsupported => return Ok(Vec::new()),
        names => names?,
    };
    let mut attributes = Vec::new();
    for name in names.split(|&byte| byte == 0) {
        if name.is_empty() || matches!(name, b"security.ima" | b"security.evm") {
            continue;
        }
        let name = CString::new(name)?;
        let value = read_sized(|buffer, size| unsafe {
            fgetxattr(file.as_raw_fd(), name.as_ptr(), buffer.cast(), size)
        })?;
        attributes.push((name, value));
    }
    attributes.sort();
    Ok(attributes)
}

fn read_sized(mut read: impl FnMut(*mut u8, usize) -> isize) -> io::Result<Vec<u8>> {
    const GREW: i32 = 34;
    loop {
        let Ok(size) = usize::try_from(read(std::ptr::null_mut(), 0)) else {
            return Err(io::Error::last_os_error());
        };
        let mut bytes = vec![0; size];
        if size == 0 {
            return Ok(bytes);
        }
        if let Ok(size) = usize::try_from(read(bytes.as_mut_ptr(), size)) {
            bytes.truncate(size);
            return Ok(bytes);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(GREW) {
            return Err(error);
        }
    }
}

fn done(result: c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{
        super::{copy_unedited, replace_existing, tests::Folder},
        *,
    };
    use crate::document::FixedPdf;

    const RULES: &CStr = c"system.posix_acl_access";

    fn set(path: &Path, name: &CStr, value: &[u8]) {
        let file = File::open(path).unwrap();
        done(unsafe {
            fsetxattr(
                file.as_raw_fd(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            )
        })
        .unwrap();
    }

    fn found(path: &Path) -> Attributes {
        attributes(&File::open(path).unwrap()).unwrap()
    }

    fn rules_for(reader: u32) -> Vec<u8> {
        let mut rules = 2u32.to_le_bytes().to_vec();
        for (kind, allowed, who) in [
            (1u16, 6u16, u32::MAX),
            (2, 4, reader),
            (4, 0, u32::MAX),
            (16, 4, u32::MAX),
            (32, 0, u32::MAX),
        ] {
            rules.extend(kind.to_le_bytes());
            rules.extend(allowed.to_le_bytes());
            rules.extend(who.to_le_bytes());
        }
        rules
    }

    fn read_only(result: Result<(), SaveError>) {
        assert!(matches!(
            result,
            Err(SaveError::Io(error)) if error.to_string() == "it is read-only"
        ));
    }

    #[test]
    fn saving_keeps_mode_attributes_and_access_rules() {
        let folder = Folder::new("keeps");
        let (path, _) = folder.pdf();
        set(&path, c"user.xdg.tags", b"blue");
        set(&path, RULES, &rules_for(12345));
        let before = fs::metadata(&path).unwrap();
        let kept = found(&path);
        assert!(kept.iter().any(|(name, _)| name.as_c_str() == RULES));

        let document = FixedPdf::open(&path, None).unwrap();
        document.save_in_place(&[0, 2]).unwrap();
        let after = fs::metadata(&path).unwrap();
        assert_ne!(after.ino(), before.ino());
        assert_eq!(
            (after.mode(), after.uid(), after.gid()),
            (before.mode(), before.uid(), before.gid())
        );
        assert_eq!(found(&path), kept);
        assert_eq!(FixedPdf::open(&path, None).unwrap().pages().len(), 2);
        assert_eq!(folder.names(), ["made up.pdf"]);
    }

    #[test]
    fn saving_does_not_pick_up_the_folder_access_rules() {
        let folder = Folder::new("inherits");
        let (path, _) = folder.pdf();
        fs::set_permissions(&path, Permissions::from_mode(0o640)).unwrap();
        let kept = found(&path);
        set(&folder.0, c"system.posix_acl_default", &rules_for(12345));
        let document = FixedPdf::open(&path, None).unwrap();
        document.save_in_place(&[0]).unwrap();
        assert_eq!(found(&path), kept);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o640);
    }

    #[test]
    fn a_read_only_file_is_left_alone() {
        let folder = Folder::new("read-only-file");
        if fs::metadata(&folder.0).unwrap().uid() == 0 {
            return;
        }
        let (path, bytes) = folder.pdf();
        let document = FixedPdf::open(&path, None).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o444)).unwrap();
        read_only(document.save_in_place(&[0]));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(folder.names(), ["made up.pdf"]);
    }

    #[test]
    fn an_owner_that_cannot_be_kept_refuses_the_save() {
        let folder = Folder::new("owner");
        if fs::metadata(&folder.0).unwrap().uid() == 0 {
            return;
        }
        let (path, _) = folder.pdf();
        let system = File::open("/etc/passwd").unwrap();
        let staged = File::options().write(true).open(&path).unwrap();
        assert_eq!(
            copy_metadata(&system, &staged).unwrap_err().to_string(),
            not_kept().to_string()
        );
    }

    #[test]
    fn save_as_over_a_file_keeps_its_permissions() {
        let folder = Folder::new("save-over");
        let (path, bytes) = folder.pdf();
        let document = FixedPdf::open(&path, None).unwrap();
        let target = folder.0.join("target.pdf");
        fs::write(&target, "old").unwrap();
        fs::set_permissions(&target, Permissions::from_mode(0o640)).unwrap();
        set(&target, c"user.xdg.tags", b"blue");
        let kept = found(&target);
        let staged: PathBuf = folder.0.join("staged");
        document.save_copy(&staged, &[1]).unwrap();

        if fs::metadata(&folder.0).unwrap().uid() != 0 {
            fs::set_permissions(&target, Permissions::from_mode(0o440)).unwrap();
            read_only(replace_existing(&staged, &target));
            assert_eq!(fs::read(&target).unwrap(), b"old");
            fs::set_permissions(&target, Permissions::from_mode(0o640)).unwrap();
        }
        replace_existing(&staged, &target).unwrap();
        assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, 0o640);
        assert_eq!(found(&target), kept);
        assert_eq!(FixedPdf::open(&target, None).unwrap().pages().len(), 1);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(folder.names(), ["made up.pdf", "target.pdf"]);
    }

    #[test]
    fn save_as_on_an_unedited_file_copies_its_bytes_and_never_replaces() {
        let folder = Folder::new("unedited");
        let (path, bytes) = folder.pdf();
        fs::set_permissions(&path, Permissions::from_mode(0o440)).unwrap();
        let copy = folder.0.join("copy.pdf");
        copy_unedited(&path, &copy).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), bytes);
        assert_eq!(fs::metadata(&copy).unwrap().mode() & 0o777, 0o640);
        fs::write(&copy, "another file").unwrap();
        assert!(matches!(
            copy_unedited(&path, &copy),
            Err(SaveError::Exists)
        ));
        assert_eq!(fs::read(&copy).unwrap(), b"another file");
        assert_eq!(folder.names(), ["copy.pdf", "made up.pdf"]);
    }
}
