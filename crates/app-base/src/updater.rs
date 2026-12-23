#![cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos")),
    allow(dead_code)
)]

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const POLL_INTERVAL: Duration = Duration::from_secs(15);

const UPDATE_DIRECTORY: &str = "update";
#[cfg(windows)]
const EXE_NAME: &str = "teams.exe";
#[cfg(windows)]
const OLD_EXE_NAME: &str = "teams.old.exe";
#[cfg(not(windows))]
const EXE_NAME: &str = "teams";
#[cfg(not(windows))]
const OLD_EXE_NAME: &str = "teams.old";
const VERSION_FILE_NAME: &str = "version.txt";
const LOCK_FILE_NAME: &str = "update.lock";
pub const RELAUNCH_ENV: &str = "RUSTY_TEAMS_RELAUNCH";
const CLEANUP_ATTEMPTS: u32 = 30;
const CLEANUP_INTERVAL: Duration = Duration::from_secs(1);
/// Long enough for the Linux stop after `run` to SIGTERM a hung Firefox (about 5.5 s) and
/// finish within `STOP_TIMEOUT` (6 s). The kill is only the backstop if stop hangs.
const QUIT_GRACE: Duration = Duration::from_secs(8);
const PREVIOUS_EXIT_TIMEOUT: Duration = Duration::from_secs(30);

pub fn running_version() -> &'static str {
    crate::version::build_version()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    UpToDate,
    Ready,
    Installing,
    Failed(String),
}

#[derive(Debug, Clone, Copy)]
pub struct IdleInputs {
    pub window_active: bool,
    pub composer_empty: bool,
    pub send_in_flight: bool,
    pub in_call: bool,
}

pub fn is_idle(inputs: IdleInputs) -> bool {
    !inputs.window_active && inputs.composer_empty && !inputs.send_in_flight && !inputs.in_call
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePaths {
    pub exe: PathBuf,
    pub old_exe: PathBuf,
    pub update_exe: PathBuf,
    pub version_file: PathBuf,
}

impl UpdatePaths {
    pub fn beside(exe: &Path) -> UpdatePaths {
        let directory = exe.parent().unwrap_or_else(|| Path::new("."));
        let update_directory = directory.join(UPDATE_DIRECTORY);
        UpdatePaths {
            exe: exe.to_owned(),
            old_exe: directory.join(OLD_EXE_NAME),
            update_exe: update_directory.join(EXE_NAME),
            version_file: update_directory.join(VERSION_FILE_NAME),
        }
    }

    fn install_directory(&self) -> io::Result<&Path> {
        self.exe
            .parent()
            .ok_or_else(|| io::Error::other("no installation directory"))
    }

    pub(crate) fn update_directory(&self) -> Result<&Path, String> {
        // Check before the feed can create the staging directory.
        install_security::Trust::current()
            .and_then(|trust| trust.install_directory(self.install_directory()?))
            .map_err(|error| format!("untrusted installation directory: {error}"))?;
        self.update_exe
            .parent()
            .ok_or_else(|| "no update directory".to_owned())
    }

    fn open_lock(&self) -> io::Result<File> {
        let trust = install_security::Trust::current()?;
        let install_directory = self.install_directory()?;
        trust.install_directory(install_directory)?;
        let directory = install_directory.join(UPDATE_DIRECTORY);
        trust.check_directory(&directory, false)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
            options.share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0);
        }
        // Keep this file in place: removing it could let two processes lock different files.
        let lock = open_regular_file(options, &directory.join(LOCK_FILE_NAME))?;
        trust.check_file(&lock)?;
        Ok(lock)
    }

    pub(crate) fn lock_update(&self) -> Result<File, String> {
        let file = self
            .open_lock()
            .map_err(|error| format!("open update lock: {error}"))?;
        file.lock()
            .map_err(|error| format!("lock update: {error}"))?;
        Ok(file)
    }
}

#[cfg(unix)]
mod install_security {
    use std::fs::{self, File, Metadata};
    use std::io;
    use std::os::unix::fs::MetadataExt as _;
    use std::path::Path;

    pub(super) struct Trust(u32);

    impl Trust {
        pub(super) fn current() -> io::Result<Self> {
            Ok(Self(unsafe { libc::geteuid() }))
        }

        pub(super) fn check_directory(&self, path: &Path, ancestor: bool) -> io::Result<()> {
            let metadata = fs::symlink_metadata(path)?;
            // A sticky ancestor (such as /tmp) protects the next, separately checked entry.
            if !metadata.is_dir() || !self.trusted(&metadata, ancestor) {
                return Err(io::Error::other("update path is not a private directory"));
            }
            Ok(())
        }

        pub(super) fn check_file(&self, file: &File) -> io::Result<()> {
            if !self.trusted(&file.metadata()?, false) {
                return Err(io::Error::other(
                    "update file has an untrusted owner or mode",
                ));
            }
            Ok(())
        }

        fn trusted(&self, metadata: &Metadata, ancestor: bool) -> bool {
            let mode = metadata.mode();
            (metadata.uid() == self.0 || metadata.uid() == 0)
                && (mode & 0o022 == 0 || (ancestor && mode & libc::S_ISVTX as u32 != 0))
        }
    }
}

#[cfg(windows)]
mod install_security {
    use std::ffi::c_void;
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::mem::{offset_of, size_of};
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use std::path::{Component, Path, Prefix};
    use std::ptr::null_mut;

    use windows::Win32::Foundation::{GENERIC_EXECUTE, GENERIC_READ, HANDLE};
    use windows::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
        GetKernelObjectSecurity, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
        GetTokenInformation, INHERIT_ONLY_ACE, IsValidAcl, IsValidSecurityDescriptor, IsValidSid,
        IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY,
        TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid, WinCreatorOwnerSid, WinLocalSystemSid,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
        FILE_READ_ATTRIBUTES, GetDriveTypeW, GetVolumeInformationByHandleW, READ_CONTROL,
    };
    use windows::Win32::System::SystemServices::{
        ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, FILE_PERSISTENT_ACLS,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{BOOL, PCWSTR};

    const DRIVE_FIXED: u32 = 3;

    // Windows owns some standard ancestors through NT SERVICE\TrustedInstaller.
    #[repr(C)]
    struct ServiceSid {
        header: [u8; 8],
        sub_authorities: [u32; 6],
    }

    static TRUSTED_INSTALLER: ServiceSid = ServiceSid {
        header: [1, 6, 0, 0, 0, 0, 0, 5],
        sub_authorities: [
            80, 956008885, 3418522649, 1831038044, 1853292631, 2271478464,
        ],
    };

    pub(super) struct Trust(Vec<u64>);

    impl Trust {
        pub(super) fn current() -> io::Result<Self> {
            let mut token = HANDLE::default();
            unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
                .map_err(io::Error::other)?;
            let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
            sized_query(|buffer, size, needed| unsafe {
                GetTokenInformation(
                    HANDLE(token.as_raw_handle()),
                    TokenUser,
                    (!buffer.is_null()).then_some(buffer),
                    size,
                    needed,
                )
            })
            .map(Self)
        }

        pub(super) fn check_directory(&self, path: &Path, ancestor: bool) -> io::Result<()> {
            if path.parent().is_none() {
                self.check_drive_root(path)?;
            }
            let directory = OpenOptions::new()
                .access_mode((READ_CONTROL | FILE_READ_ATTRIBUTES).0)
                .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
                .open(path)?;
            let metadata = directory.metadata()?;
            if !metadata.is_dir() || super::is_link(&metadata) {
                return Err(io::Error::other("update path is not a regular directory"));
            }
            let mut flags = 0;
            unsafe {
                GetVolumeInformationByHandleW(
                    HANDLE(directory.as_raw_handle()),
                    None,
                    None,
                    None,
                    Some(&mut flags),
                    None,
                )
            }
            .map_err(io::Error::other)?;
            if flags & FILE_PERSISTENT_ACLS == 0 {
                return Err(io::Error::other(
                    "update volume does not support persistent ACLs",
                ));
            }
            self.check_acl(&directory, ancestor)
        }

        fn check_drive_root(&self, root: &Path) -> io::Result<()> {
            let drive = |path: &Path| match path.components().next()? {
                Component::Prefix(prefix) => match prefix.kind() {
                    Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                        Some(letter.to_ascii_uppercase())
                    }
                    _ => None,
                },
                _ => None,
            };
            let error = || io::Error::other("update directory must be on a local fixed drive");
            let letter = drive(root).ok_or_else(error)?;
            let canonical = fs::canonicalize(root)?;
            let drive_name = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
            // Reject redirected drive roots below an unchecked directory.
            if canonical.parent().is_some()
                || drive(&canonical) != Some(letter)
                || unsafe { GetDriveTypeW(PCWSTR(drive_name.as_ptr())) } != DRIVE_FIXED
            {
                return Err(error());
            }
            Ok(())
        }

        pub(super) fn check_file(&self, file: &File) -> io::Result<()> {
            self.check_acl(file, false)
        }

        fn trusted_sid(&self, sid: PSID) -> bool {
            // Both the descriptor and token buffers are alive for these comparisons.
            unsafe {
                let user = (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid;
                let installer = PSID((&raw const TRUSTED_INSTALLER).cast_mut().cast());
                IsValidSid(sid).as_bool()
                    && (EqualSid(sid, user).is_ok()
                        || EqualSid(sid, installer).is_ok()
                        || IsWellKnownSid(sid, WinLocalSystemSid).as_bool()
                        || IsWellKnownSid(sid, WinBuiltinAdministratorsSid).as_bool())
            }
        }

        fn check_acl(&self, file: &File, ancestor: bool) -> io::Result<()> {
            let handle = HANDLE(file.as_raw_handle());
            let information = (OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION).0;
            let buffer = sized_query(|buffer, size, needed| unsafe {
                GetKernelObjectSecurity(
                    handle,
                    information,
                    (!buffer.is_null()).then_some(PSECURITY_DESCRIPTOR(buffer)),
                    size,
                    needed,
                )
            })?;
            let descriptor = PSECURITY_DESCRIPTOR(buffer.as_ptr().cast_mut().cast());
            let mut owner = PSID::default();
            let mut present = BOOL(0);
            let mut defaulted = BOOL(0);
            let mut acl = null_mut();
            let untrusted = || io::Error::other("update path has an untrusted owner or ACL");
            let mut allowed =
                (FILE_GENERIC_READ | FILE_GENERIC_EXECUTE).0 | (GENERIC_READ | GENERIC_EXECUTE).0;
            if ancestor {
                // Creating siblings does not permit modifying or removing an existing child.
                allowed |= (FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY).0;
            }
            // The checked descriptor owns the ACL and ACEs returned by these APIs.
            unsafe {
                if !IsValidSecurityDescriptor(descriptor).as_bool() {
                    return Err(untrusted());
                }
                GetSecurityDescriptorOwner(descriptor, &mut owner, &mut defaulted)
                    .map_err(io::Error::other)?;
                GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted)
                    .map_err(io::Error::other)?;
                if owner.0.is_null()
                    || !self.trusted_sid(owner)
                    || !present.as_bool()
                    || acl.is_null()
                    || !IsValidAcl(acl).as_bool()
                {
                    return Err(untrusted());
                }
                for index in 0..u32::from((*acl).AceCount) {
                    let mut entry = null_mut();
                    GetAce(acl, index, &mut entry).map_err(io::Error::other)?;
                    let header = &*entry.cast::<ACE_HEADER>();
                    let inherit_only = u32::from(header.AceFlags) & INHERIT_ONLY_ACE.0 != 0;
                    if (ancestor && inherit_only)
                        || u32::from(header.AceType) == ACCESS_DENIED_ACE_TYPE
                    {
                        continue;
                    }
                    let offset = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
                    let ace_size = usize::from(header.AceSize);
                    if u32::from(header.AceType) != ACCESS_ALLOWED_ACE_TYPE || ace_size < offset + 8
                    {
                        return Err(untrusted());
                    }
                    let sid = entry.cast::<u8>().add(offset);
                    let sid_size = 8 + 4 * usize::from(*sid.add(1));
                    if sid_size > ace_size - offset {
                        return Err(untrusted());
                    }
                    let sid = PSID(sid.cast());
                    if !IsValidSid(sid).as_bool() {
                        return Err(untrusted());
                    }
                    let mask = (*entry.cast::<ACCESS_ALLOWED_ACE>()).Mask;
                    // CREATOR OWNER resolves to the trusted creator of a child, not another user.
                    if mask & !allowed != 0
                        && !self.trusted_sid(sid)
                        && !(inherit_only && IsWellKnownSid(sid, WinCreatorOwnerSid).as_bool())
                    {
                        return Err(untrusted());
                    }
                }
            }
            Ok(())
        }
    }

    fn sized_query(
        mut query: impl FnMut(*mut c_void, u32, &mut u32) -> windows::core::Result<()>,
    ) -> io::Result<Vec<u64>> {
        let mut size = 0;
        let first = query(null_mut(), 0, &mut size);
        if size == 0 {
            return Err(first.err().map_or_else(
                || io::Error::other("missing Windows security information"),
                io::Error::other,
            ));
        }
        let mut buffer = vec![0_u64; (size as usize).div_ceil(size_of::<u64>())];
        query(buffer.as_mut_ptr().cast(), size, &mut size).map_err(io::Error::other)?;
        Ok(buffer)
    }
}

#[cfg(not(any(unix, windows)))]
mod install_security {
    use std::{fs::File, io, path::Path};

    pub(super) struct Trust;

    impl Trust {
        pub(super) fn current() -> io::Result<Self> {
            Err(io::Error::other(
                "cannot validate update directory permissions",
            ))
        }

        pub(super) fn check_directory(&self, _: &Path, _: bool) -> io::Result<()> {
            unreachable!()
        }

        pub(super) fn check_file(&self, _: &File) -> io::Result<()> {
            unreachable!()
        }
    }
}

impl install_security::Trust {
    fn install_directory(&self, directory: &Path) -> io::Result<()> {
        use std::path::Component;

        if !directory.is_absolute()
            || directory
                .components()
                .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(io::Error::other(
                "update directory must have an absolute, normal path",
            ));
        }
        let ancestors: Vec<_> = directory.ancestors().collect();
        for path in ancestors.into_iter().rev() {
            self.check_directory(path, path != directory)?;
        }
        Ok(())
    }
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn open_regular_file(mut options: OpenOptions, path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || is_link(&metadata) {
        return Err(io::Error::other("not a regular update file"));
    }
    Ok(file)
}

pub(crate) fn read_staged_file(path: &Path) -> io::Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true);
    let mut contents = Vec::new();
    open_regular_file(options, path)?.read_to_end(&mut contents)?;
    Ok(contents)
}

pub(crate) fn staged_tag(paths: &UpdatePaths) -> Result<String, String> {
    let contents = read_staged_file(&paths.version_file)
        .map_err(|error| format!("read staged update version: {error}"))?;
    let tag = String::from_utf8(contents)
        .map_err(|error| format!("read staged update version: {error}"))?;
    Ok(tag.trim().to_owned())
}

pub(crate) fn write_executable(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn private_transaction_directory(directory: &Path) -> io::Result<tempfile::TempDir> {
    let mut temp = tempfile::Builder::new();
    temp.prefix(".install-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        temp.permissions(fs::Permissions::from_mode(0o700));
    }
    temp.tempdir_in(directory)
}

#[cfg(test)]
pub(crate) fn private_update_test_directory() -> tempfile::TempDir {
    // Darwin's default temp path passes through /var, a symlink to /private/var.
    let directory = fs::canonicalize(std::env::temp_dir()).unwrap();
    private_transaction_directory(&directory).unwrap()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileOperation {
    RemoveIfExists(PathBuf),
    Rename { from: PathBuf, to: PathBuf },
}

pub trait FileSystem {
    fn exists(&self, path: &Path) -> bool;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
}

pub struct RealFileSystem;

impl FileSystem for RealFileSystem {
    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }
}

fn swap_plan(
    paths: &UpdatePaths,
    verified_exe: &Path,
    claimed_version: &Path,
) -> Vec<FileOperation> {
    vec![
        FileOperation::Rename {
            from: paths.version_file.clone(),
            to: claimed_version.to_owned(),
        },
        FileOperation::RemoveIfExists(paths.old_exe.clone()),
        FileOperation::Rename {
            from: paths.exe.clone(),
            to: paths.old_exe.clone(),
        },
        FileOperation::Rename {
            from: verified_exe.to_owned(),
            to: paths.exe.clone(),
        },
    ]
}

fn apply_operation(files: &dyn FileSystem, operation: &FileOperation) -> io::Result<()> {
    match operation {
        FileOperation::RemoveIfExists(path) => {
            if files.exists(path) {
                files.remove_file(path)?;
            }
            Ok(())
        }
        FileOperation::Rename { from, to } => files.rename(from, to),
    }
}

/// Runs the plan. On failure undoes the completed renames and returns the error.
pub fn apply_plan(
    files: &dyn FileSystem,
    plan: &[FileOperation],
) -> Result<Vec<FileOperation>, String> {
    let mut completed = Vec::new();
    for operation in plan {
        if let Err(error) = apply_operation(files, operation) {
            roll_back(files, &completed);
            return Err(format!("{operation:?}: {error}"));
        }
        completed.push(operation.clone());
    }
    Ok(completed)
}

pub fn roll_back(files: &dyn FileSystem, completed: &[FileOperation]) {
    for operation in completed.iter().rev() {
        if let FileOperation::Rename { from, to } = operation {
            let _ = files.rename(to, from);
        }
    }
}

const DISABLE_VARIABLE: &str = "RUSTY_TEAMS_DISABLE_UPDATES";

/// Set by IT to keep the installed version: no release checks, no downloads, no swaps.
pub fn updates_disabled() -> bool {
    std::env::var_os(DISABLE_VARIABLE).is_some_and(|value| !value.is_empty() && value != "0")
}

pub fn ready_version(paths: &UpdatePaths) -> Option<String> {
    let running = update_running_tag().ok()?;
    let lock = paths.open_lock().ok()?;
    // The UI poll can wait for its next tick instead of blocking on a staging process.
    lock.try_lock().ok()?;
    let tag = installable_tag(paths, running).ok()?;
    crate::release_signature::verify_file(&paths.update_exe, &tag).ok()?;
    Some(tag)
}

fn update_running_tag() -> Result<&'static str, String> {
    if updates_disabled() {
        return Err("updates are disabled".to_owned());
    }
    crate::version::release_tag()
        .ok_or_else(|| "this build has no release tag; install the release manually".to_owned())
}

fn installable_tag(paths: &UpdatePaths, running: &str) -> Result<String, String> {
    let tag = staged_tag(paths)?;
    if !crate::release_feed::can_install_tag(&tag, running) {
        return Err("staged update is not a newer release on this channel".to_owned());
    }
    Ok(tag)
}

pub fn current_paths() -> Option<UpdatePaths> {
    let paths = UpdatePaths::beside(&std::env::current_exe().ok()?);
    // On Linux the path of a still-running account can follow the old image after a swap.
    (paths.exe != paths.old_exe).then_some(paths)
}

pub fn install_and_relaunch(paths: &UpdatePaths, open_link: Option<&str>) -> Result<(), String> {
    install_verified(
        paths,
        update_running_tag()?,
        |file, tag| {
            #[cfg(target_os = "linux")]
            if !is_running_image(&paths.exe).map_err(|error| error.to_string())? {
                return Err("another account has already replaced this running version".to_owned());
            }
            crate::release_signature::verified_bytes(file, tag)
        },
        |exe| {
            Command::new(exe)
                .args(crate::start_flags::restart_arguments_with_link(open_link))
                .env(RELAUNCH_ENV, std::process::id().to_string())
                .spawn()
                .map(drop)
        },
    )
}

#[cfg(target_os = "linux")]
fn is_running_image(exe: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;

    let running = fs::metadata("/proc/self/exe")?;
    let installed = fs::symlink_metadata(exe)?;
    Ok((running.dev(), running.ino()) == (installed.dev(), installed.ino()))
}

fn install_verified(
    paths: &UpdatePaths,
    running: &str,
    verify: impl FnOnce(&Path, &str) -> Result<Vec<u8>, String>,
    launch: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<(), String> {
    let _lock = paths.lock_update()?;
    let trust = install_security::Trust::current().map_err(|error| error.to_string())?;
    for path in [&paths.exe, &paths.version_file] {
        let mut options = OpenOptions::new();
        options.read(true);
        let file = open_regular_file(options, path).map_err(|error| error.to_string())?;
        trust.check_file(&file).map_err(|error| error.to_string())?;
    }
    let tag = installable_tag(paths, running)?;
    let bytes = verify(&paths.update_exe, &tag)?;
    let directory = paths
        .install_directory()
        .map_err(|error| error.to_string())?;
    let work = private_transaction_directory(directory).map_err(|error| error.to_string())?;
    trust
        .check_directory(work.path(), false)
        .map_err(|error| error.to_string())?;
    let verified_exe = work.path().join(EXE_NAME);
    let claimed_version = work.path().join(VERSION_FILE_NAME);
    // Promote the authenticated bytes, never reopen the shared staging path to promote it.
    let mut executable = File::create_new(&verified_exe).map_err(|error| error.to_string())?;
    trust
        .check_file(&executable)
        .map_err(|error| error.to_string())?;
    write_executable(&mut executable, &bytes).map_err(|error| error.to_string())?;
    drop(executable); // Windows must be able to start the image after the rename.
    drop(bytes);

    let files = RealFileSystem;
    let completed = apply_plan(&files, &swap_plan(paths, &verified_exe, &claimed_version))?;
    if let Err(error) = launch(&paths.exe) {
        roll_back(&files, &completed);
        return Err(format!("Start: {error}"));
    }
    for path in [
        paths.update_exe.clone(),
        crate::release_signature::signature_path(&paths.update_exe),
        crate::release_signature::tag_signature_path(&paths.update_exe),
    ] {
        let _ = fs::remove_file(path);
    }
    Ok(())
}

pub fn previous_process_id(relaunch_value: &str) -> Option<u32> {
    relaunch_value.trim().parse().ok()
}

pub fn wait_for_previous_exit(relaunch_value: &str) {
    if let Some(process_id) = previous_process_id(relaunch_value) {
        platform::wait_for_exit(process_id, PREVIOUS_EXIT_TIMEOUT);
    }
}

pub fn exit_after_grace() {
    std::thread::spawn(|| {
        std::thread::sleep(QUIT_GRACE);
        exit_now();
    });
}

/// Skips DLL unload, which takes seconds with WebRTC and WebView2 loaded and keeps the database locked.
pub fn exit_now() -> ! {
    platform::terminate_current();
    std::process::exit(0)
}

#[cfg(windows)]
mod platform {
    use std::time::Duration;

    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, PROCESS_SYNCHRONIZE, TerminateProcess, WaitForSingleObject,
    };

    pub fn terminate_current() {
        let _ = unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    }

    pub fn wait_for_exit(process_id: u32, timeout: Duration) {
        let Ok(handle) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, process_id) }) else {
            return;
        };
        unsafe {
            WaitForSingleObject(handle, timeout.as_millis() as u32);
            let _ = CloseHandle(handle);
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::time::Duration;

    pub fn wait_for_exit(_process_id: u32, _timeout: Duration) {}

    pub fn terminate_current() {}
}

/// Whether this build may replace itself from GitHub releases. On Linux only the copy
/// installed in `~/.local/share/rusty-teams` updates; a binary run from a
/// build folder or a package location is left alone. macOS ships a `.app` and does not
/// swap its Mach-O in place.
pub fn self_update_allowed() -> bool {
    if !crate::release_signature::required() {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        return std::env::current_exe().is_ok_and(|executable| {
            crate::linux_desktop::Layout::current()
                .is_some_and(|layout| crate::linux_desktop::is_installed(&executable, &layout))
        });
    }
    #[cfg(windows)]
    {
        return true;
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

/// Reading the new exe once lets the virus scanner finish before the restart, which otherwise blocks process start for seconds.
pub fn prescan(update_exe: &Path) {
    let mut options = OpenOptions::new();
    options.read(true);
    if let Ok(mut file) = open_regular_file(options, update_exe) {
        let _ = io::copy(&mut file, &mut io::sink());
    }
}

pub fn clean_up_old_binary() {
    let Some(paths) = current_paths() else {
        return;
    };
    if !paths.old_exe.exists() {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..CLEANUP_ATTEMPTS {
            if let Ok(lock) = paths.open_lock()
                && lock.try_lock().is_ok()
                && (fs::remove_file(&paths.old_exe).is_ok() || !paths.old_exe.exists())
            {
                return;
            }
            std::thread::sleep(CLEANUP_INTERVAL);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn idle() -> IdleInputs {
        IdleInputs {
            window_active: false,
            composer_empty: true,
            send_in_flight: false,
            in_call: false,
        }
    }

    #[test]
    fn idle_needs_all_conditions_and_no_call() {
        assert!(is_idle(idle()));
        assert!(!is_idle(IdleInputs {
            window_active: true,
            ..idle()
        }));
        assert!(!is_idle(IdleInputs {
            composer_empty: false,
            ..idle()
        }));
        assert!(!is_idle(IdleInputs {
            send_in_flight: true,
            ..idle()
        }));
        assert!(!is_idle(IdleInputs {
            in_call: true,
            ..idle()
        }));
    }

    #[test]
    fn a_staged_update_must_be_newer_and_on_the_release_channel() {
        use crate::release_feed::can_install_tag;

        assert!(can_install_tag("v1.2.1\n", "v1.2.0"));
        assert!(can_install_tag("v1.2.1-rc.2", "v1.2.1-rc.1"));
        assert!(!can_install_tag("v1.2.0", "v1.2.0"));
        assert!(!can_install_tag("v1.1.1", "v1.2.0"));
        assert!(!can_install_tag("v1.2.1-rc.1", "v1.2.0"));
        assert!(!can_install_tag("not a release", "v1.2.0"));
    }

    #[test]
    fn plan_lists_the_operations_in_order() {
        let paths = UpdatePaths::beside(&Path::new("/app").join(EXE_NAME));
        assert_eq!(paths.update_exe, Path::new("/app/update").join(EXE_NAME));
        let claimed = Path::new("/app/update/claimed-version");
        let verified = Path::new("/app/update/verified-exe");
        let plan = swap_plan(&paths, verified, claimed);
        assert_eq!(plan.len(), 4);
        assert_eq!(
            plan[0],
            FileOperation::Rename {
                from: paths.version_file.clone(),
                to: claimed.to_owned()
            }
        );
        assert_eq!(
            plan[2],
            FileOperation::Rename {
                from: paths.exe.clone(),
                to: paths.old_exe.clone()
            }
        );
        assert_eq!(
            plan[3],
            FileOperation::Rename {
                from: verified.to_owned(),
                to: paths.exe.clone()
            }
        );
    }

    fn install(directory: &Path) -> UpdatePaths {
        let paths = UpdatePaths::beside(&directory.join(EXE_NAME));
        fs::create_dir_all(paths.update_exe.parent().unwrap()).unwrap();
        fs::write(&paths.exe, "old").unwrap();
        fs::write(&paths.update_exe, "new").unwrap();
        fs::write(&paths.version_file, "v1.2.1").unwrap();
        paths
    }

    fn install_without_spawn(
        paths: &UpdatePaths,
        launch: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<(), String> {
        install_verified(
            paths,
            "v1.2.0",
            |file, tag| {
                assert_eq!(tag, "v1.2.1");
                assert_update_locked(paths);
                fs::read(file).map_err(|error| error.to_string())
            },
            launch,
        )
    }

    fn assert_update_locked(paths: &UpdatePaths) {
        assert!(matches!(
            paths.open_lock().unwrap().try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_keyless_build_refuses_a_locally_staged_executable() {
        use std::os::unix::fs::PermissionsExt as _;

        assert!(!crate::release_signature::required());
        let directory = private_update_test_directory();
        let paths = install(directory.path());
        fs::write(&paths.update_exe, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&paths.update_exe, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ready_version(&paths).is_none());
        assert!(install_and_relaunch(&paths, None).is_err());
        assert_eq!(fs::read_to_string(&paths.exe).unwrap(), "old");
        assert!(!paths.old_exe.exists());
        assert!(paths.update_exe.exists());
        assert!(paths.version_file.exists());
    }

    #[test]
    fn swap_replaces_the_exe_and_keeps_the_old_one() {
        let directory = private_update_test_directory();
        let paths = install(directory.path());
        install_without_spawn(&paths, |exe| {
            assert_update_locked(&paths);
            assert!(fs::read_dir(exe.parent().unwrap())?.any(|entry| {
                entry
                    .is_ok_and(|entry| entry.file_name().to_string_lossy().starts_with(".install-"))
            }));
            assert_eq!(fs::read(exe)?, b"new");
            assert_eq!(fs::read(&paths.update_exe)?, b"new");
            Ok(())
        })
        .unwrap();
        assert_eq!(fs::read_to_string(&paths.exe).unwrap(), "new");
        assert_eq!(fs::read_to_string(&paths.old_exe).unwrap(), "old");
        assert!(!paths.update_exe.exists());
        assert!(!paths.version_file.exists());
    }

    #[test]
    fn swap_does_not_promote_unsigned_symbols() {
        let directory = private_update_test_directory();
        let paths = install(directory.path());
        let installed_symbols = directory.path().join("teams.pdb");
        let staged_symbols = paths.update_exe.with_extension("pdb");
        fs::write(&installed_symbols, "installed symbols").unwrap();
        fs::write(&staged_symbols, "unverified symbols").unwrap();
        install_without_spawn(&paths, |_| Ok(())).unwrap();
        assert_eq!(fs::read(&installed_symbols).unwrap(), b"installed symbols");
        assert_eq!(fs::read(&staged_symbols).unwrap(), b"unverified symbols");
    }

    #[cfg(unix)]
    #[test]
    fn install_refuses_shared_writable_directories() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = private_update_test_directory();
        let paths = install(directory.path());
        for path in [directory.path(), paths.update_exe.parent().unwrap()] {
            let original = fs::metadata(path).unwrap().permissions();
            fs::set_permissions(path, fs::Permissions::from_mode(0o770)).unwrap();
            let result = install_verified(
                &paths,
                "v1.2.0",
                |_, _| panic!("must refuse before verification"),
                |_| panic!("must refuse before relaunch"),
            );
            fs::set_permissions(path, original).unwrap();
            assert!(result.unwrap_err().contains("not a private directory"));
            assert_eq!(fs::read(&paths.exe).unwrap(), b"old");
            assert_eq!(staged_tag(&paths).unwrap(), "v1.2.1");
            assert!(!paths.old_exe.exists());
        }
    }

    #[test]
    fn swap_replaces_a_leftover_old_exe() {
        let directory = private_update_test_directory();
        let paths = install(directory.path());
        fs::write(&paths.old_exe, "stale").unwrap();
        install_without_spawn(&paths, |_| Ok(())).unwrap();
        assert_eq!(fs::read_to_string(&paths.old_exe).unwrap(), "old");
    }

    struct FailingRename {
        fail_on: PathBuf,
    }

    impl FileSystem for FailingRename {
        fn exists(&self, path: &Path) -> bool {
            path.exists()
        }

        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            if from == self.fail_on {
                return Err(io::Error::other("locked"));
            }
            std::fs::rename(from, to)
        }

        fn remove_file(&self, path: &Path) -> io::Result<()> {
            std::fs::remove_file(path)
        }
    }

    #[test]
    fn failed_step_rolls_back_so_teams_exe_survives() {
        let directory = private_update_test_directory();
        let paths = install(directory.path());
        let files = FailingRename {
            fail_on: paths.update_exe.clone(),
        };
        let claimed = directory.path().join("claimed-version");
        let error =
            apply_plan(&files, &swap_plan(&paths, &paths.update_exe, &claimed)).unwrap_err();
        assert!(error.contains("locked"));
        assert_eq!(fs::read_to_string(&paths.exe).unwrap(), "old");
        assert!(!paths.old_exe.exists());
        assert_eq!(fs::read_to_string(&paths.update_exe).unwrap(), "new");
        assert!(paths.version_file.exists());
    }

    #[test]
    fn failed_relaunch_restores_the_installed_image_and_staged_version() {
        let directory = private_update_test_directory();
        let paths = install(directory.path());
        let error =
            install_without_spawn(&paths, |_| Err(io::Error::other("start failed"))).unwrap_err();
        assert!(error.contains("start failed"));
        assert_eq!(fs::read(&paths.exe).unwrap(), b"old");
        assert_eq!(fs::read(&paths.update_exe).unwrap(), b"new");
        assert_eq!(staged_tag(&paths).unwrap(), "v1.2.1");
        install_without_spawn(&paths, |_| Ok(())).unwrap();
    }

    #[test]
    fn relaunch_value_carries_the_previous_process_id() {
        assert_eq!(previous_process_id("4242"), Some(4242));
        assert_eq!(previous_process_id(""), None);
    }

    #[test]
    fn running_version_is_set() {
        assert!(!running_version().is_empty());
    }
}
