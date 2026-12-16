use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::error::InstallError;

pub(super) fn read_if_exists(path: &Path) -> Result<Option<String>, InstallError> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(InstallError::io(path, error)),
    }
}

fn sibling(path: &Path, prefix: &str, suffix: &str) -> PathBuf {
    let mut name = OsString::from(prefix);
    name.push(path.file_name().unwrap_or_default());
    name.push(suffix);
    path.with_file_name(name)
}

pub(super) fn write_atomic(path: &Path, contents: &str) -> Result<(), InstallError> {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let path = resolved.as_path();
    let existing = fs::metadata(path).ok();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| InstallError::io(parent, error))?;
    }
    if existing.is_some() {
        let backup = sibling(path, "", ".bak-rusty-teams");
        backup_if_absent(path, &backup).map_err(|error| InstallError::io(&backup, error))?;
    }
    let temporary = sibling(
        path,
        ".",
        &format!(".{}.rusty-teams.tmp", uuid::Uuid::new_v4()),
    );
    write_temporary(&temporary, contents).map_err(|error| InstallError::io(path, error))?;
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(InstallError::io(path, error));
    }
    Ok(())
}

fn private_new_file(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn backup_if_absent(path: &Path, backup: &Path) -> io::Result<()> {
    let mut destination = match private_new_file(backup) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(backup)?;
            if !metadata.file_type().is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "backup is not a regular file",
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o077 != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "existing backup has unsafe permissions",
                    ));
                }
            }
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let result = (|| {
        io::copy(&mut fs::File::open(path)?, &mut destination)?;
        destination.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(backup);
    }
    result
}

fn write_temporary(temporary: &Path, contents: &str) -> io::Result<()> {
    let mut file = private_new_file(temporary)?;
    let result = file
        .write_all(contents.as_bytes())
        .and_then(|()| file.sync_all());
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_configuration_and_backup_are_private() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.json");
        fs::write(&path, "old").unwrap();
        write_atomic(&path, "new").unwrap();
        let backup = sibling(&path, "", ".bak-rusty-teams");
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(fs::read_to_string(&backup).unwrap(), "old");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for file in [&path, &backup] {
                assert_eq!(fs::metadata(file).unwrap().permissions().mode() & 0o077, 0);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn existing_symlinks_are_never_opened_for_writing() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target");
        let temporary = directory.path().join("temporary");
        let backup = directory.path().join("backup");
        let config = directory.path().join("config");
        fs::write(&target, "untouched").unwrap();
        fs::write(&config, "config").unwrap();
        symlink(&target, &temporary).unwrap();
        symlink(&target, &backup).unwrap();
        assert!(write_temporary(&temporary, "new").is_err());
        assert!(backup_if_absent(&config, &backup).is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), "untouched");
    }

    #[cfg(unix)]
    #[test]
    fn existing_public_backup_is_rejected() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config");
        let backup = sibling(&path, "", ".bak-rusty-teams");
        fs::write(&path, "old").unwrap();
        fs::write(&backup, "old backup").unwrap();
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(write_atomic(&path, "new").is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "old");
    }
}
