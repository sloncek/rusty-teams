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
const PDB_NAME: &str = "teams.pdb";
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
    pub pdb: PathBuf,
    pub update_pdb: PathBuf,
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
            pdb: directory.join(PDB_NAME),
            update_pdb: update_directory.join(PDB_NAME),
        }
    }

    pub(crate) fn update_directory(&self) -> Result<&Path, String> {
        self.update_exe
            .parent()
            .ok_or_else(|| "no update directory".to_owned())
    }

    fn open_lock(&self) -> io::Result<File> {
        let directory = self.update_directory().map_err(io::Error::other)?;
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || is_link(&metadata) {
            return Err(io::Error::other(
                "update directory is not a regular directory",
            ));
        }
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
        open_regular_file(options, &directory.join(LOCK_FILE_NAME))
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileOperation {
    RemoveIfExists(PathBuf),
    Rename { from: PathBuf, to: PathBuf },
    ReplaceIfPresent { from: PathBuf, to: PathBuf },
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
        FileOperation::ReplaceIfPresent { from, to } => {
            if files.exists(from) {
                if files.exists(to) {
                    let _ = files.remove_file(to);
                }
                let _ = files.rename(from, to);
            }
            Ok(())
        }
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
    let tag = installable_tag(paths, running)?;
    let bytes = verify(&paths.update_exe, &tag)?;
    let directory = paths.update_directory()?;
    let mut temp = tempfile::Builder::new();
    temp.prefix(".install-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        temp.permissions(fs::Permissions::from_mode(0o700));
    }
    let work = temp
        .tempdir_in(directory)
        .map_err(|error| error.to_string())?;
    let verified_exe = work.path().join(EXE_NAME);
    let claimed_version = work.path().join(VERSION_FILE_NAME);
    // Promote the authenticated bytes, never reopen the shared staging path to promote it.
    let mut executable = File::create_new(&verified_exe).map_err(|error| error.to_string())?;
    write_executable(&mut executable, &bytes).map_err(|error| error.to_string())?;
    drop(executable); // Windows must be able to start the image after the rename.
    drop(bytes);

    let files = RealFileSystem;
    let completed = apply_plan(&files, &swap_plan(paths, &verified_exe, &claimed_version))?;
    if let Err(error) = launch(&paths.exe) {
        roll_back(&files, &completed);
        return Err(format!("Start: {error}"));
    }
    let _ = apply_operation(
        &files,
        &FileOperation::ReplaceIfPresent {
            from: paths.update_pdb.clone(),
            to: paths.pdb.clone(),
        },
    );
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
        let directory = tempfile::tempdir().unwrap();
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
        let directory = tempfile::tempdir().unwrap();
        let paths = install(directory.path());
        install_without_spawn(&paths, |exe| {
            assert_update_locked(&paths);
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
    fn swap_moves_the_symbols_along_and_works_without_them() {
        let directory = tempfile::tempdir().unwrap();
        let paths = install(directory.path());
        install_without_spawn(&paths, |_| Ok(())).unwrap();
        assert!(!paths.pdb.exists());
        let paths = install(directory.path());
        fs::write(&paths.pdb, "old symbols").unwrap();
        fs::write(&paths.update_pdb, "new symbols").unwrap();
        install_without_spawn(&paths, |_| Ok(())).unwrap();
        assert_eq!(fs::read_to_string(&paths.pdb).unwrap(), "new symbols");
        assert!(!paths.update_pdb.exists());
    }

    #[test]
    fn swap_replaces_a_leftover_old_exe() {
        let directory = tempfile::tempdir().unwrap();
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
        let directory = tempfile::tempdir().unwrap();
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
        let directory = tempfile::tempdir().unwrap();
        let paths = install(directory.path());
        fs::write(&paths.pdb, "old symbols").unwrap();
        fs::write(&paths.update_pdb, "new symbols").unwrap();
        let error =
            install_without_spawn(&paths, |_| Err(io::Error::other("start failed"))).unwrap_err();
        assert!(error.contains("start failed"));
        assert_eq!(fs::read(&paths.exe).unwrap(), b"old");
        assert_eq!(fs::read(&paths.update_exe).unwrap(), b"new");
        assert_eq!(fs::read(&paths.pdb).unwrap(), b"old symbols");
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
