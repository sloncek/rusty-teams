//! Sign out from the account menu, as in Teams.
//!
//! The session lives in the sign-in browser profile (ADR 0003), and the account's chats, drafts
//! and local settings live in the cache databases. Neither can be removed while this process
//! holds them, so signing out leaves a marker file and restarts. The next start removes the
//! profile and the account's files before it opens anything, then shows the sign-in as on a
//! first start. During a call the app hangs up first, like quitting does.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use app_base::ui_locale::{tr, tr_with};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::*;
use store::account::Account;

use crate::app_state::AppState;

/// Left in the data folder by a sign-out; the next start removes the account and then this file.
const MARKER_FILE: &str = "sign-out-pending";
#[cfg(any(target_os = "macos", windows))]
pub(crate) const MESSENGER_PROFILES: &str = "messenger-preview";
#[cfg(target_os = "macos")]
const DETACHED_MESSENGER_PREFIX: &str = "messenger-sign-out-";
/// Account files and folders in the data folder, besides the cache databases. Both contexts are
/// covered: a personal sign-in keeps its images and its `account-context.json` too.
const ACCOUNT_ENTRIES: [&str; 7] = [
    app_base::orgs::ORGS_FILE,
    app_base::account_context::CONTEXT_FILE,
    app_base::account_context::OS_SSO_REFUSED_FILE,
    "images",
    "images-personal",
    "banners",
    crate::views::image_viewer::PICTURE_FOLDER,
];
/// The WebView2 profiles of both contexts, in the data folder (Windows has no managed
/// Chromium profile). Must match `WEBVIEW_FOLDER` in `crates/app/src/main.rs`.
#[cfg(windows)]
const WEBVIEW_FOLDERS: [&str; 2] = ["WebView2", "WebView2-personal"];
/// Every org's cache: `cache.sqlite3`, `cache-<tenant id>.sqlite3` and their `-wal`/`-shm`.
const CACHE_PREFIX: &str = "cache";
const CACHE_EXTENSION: &str = ".sqlite3";
/// Start flags that point the app at a session or cache other than the default ones, which a
/// sign-out does not know how to remove.
const CUSTOM_SESSION_FLAGS: [&str; 2] = ["--database", "--endpoint"];
/// How long a sign-out waits for the call to end before it restarts anyway.
const HANG_UP_WAIT: Duration = Duration::from_secs(3);
const HANG_UP_POLL: Duration = Duration::from_millis(100);
/// Files of the previous process may stay locked a moment after it exits (WebView2 on Windows).
/// One budget for all files, so a locked folder cannot hold the start for long.
const REMOVE_WAIT: Duration = Duration::from_secs(10);
const REMOVE_POLL: Duration = Duration::from_millis(250);
/// The OS keyring may wait on an unlock prompt; the start does not wait longer than this.
const KEYRING_WAIT: Duration = Duration::from_secs(5);
/// The browser gets this long to close by itself before it is killed.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const BROWSER_CLOSE_WAIT: Duration = Duration::from_secs(4);
/// Close, kill, wait for the port and the profile lock: the whole stop.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const BROWSER_STOP_WAIT: Duration = Duration::from_secs(15);

/// Asks before signing out; the dialog says what goes away and that a call ends.
pub fn confirm(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let unavailable = if state.read(cx).mode.demo {
        Some("sign_out.demo")
    } else if custom_session(std::env::args()) {
        Some("sign_out.custom_session")
    } else {
        None
    };
    if let Some(key) = unavailable {
        state.update(cx, |state, cx| state.raise_notice(tr(key), None, cx));
        return;
    }
    let state = crate::loaded_orgs::call_or_shown(cx).unwrap_or_else(|| state.clone());
    let app = [("app", app_base::APP_NAME)];
    let mut description = tr_with("sign_out.body", &app);
    if state.read(cx).in_call() {
        description = format!("{description}\n\n{}", tr("sign_out.in_call"));
    }
    window.open_alert_dialog(cx, move |alert, _, _| {
        let state = state.clone();
        let cancel = Button::new("sign-out-cancel")
            .label(tr("common.cancel"))
            .on_click(|_, window, cx| window.close_dialog(cx));
        let sign_out = Button::new("sign-out-confirm")
            .label(tr("status_menu.sign_out"))
            .danger()
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                start(state.clone(), cx);
            });
        alert
            .title(tr("sign_out.title"))
            .description(description.clone())
            .footer(DialogFooter::new().child(cancel).child(sign_out))
            .on_ok(|_, _, _| false)
    });
}

fn custom_session(arguments: impl IntoIterator<Item = String>) -> bool {
    arguments
        .into_iter()
        .any(|argument| CUSTOM_SESSION_FLAGS.contains(&argument.as_str()))
}

/// Hangs up a running call and waits for it to end, then restarts into the sign-out.
fn start(state: Entity<AppState>, cx: &mut App) {
    if !state.read(cx).in_call() {
        restart(&state, cx);
        return;
    }
    state.update(cx, |state, cx| state.hang_up_all(cx));
    let started = Instant::now();
    cx.spawn(async move |cx| {
        loop {
            let waiting = cx.update(|cx| {
                let state = state.read(cx);
                state.in_call() || state.call_reports_awaiting_diagnostics()
            });
            if !waiting || started.elapsed() >= HANG_UP_WAIT {
                break;
            }
            cx.background_executor().timer(HANG_UP_POLL).await;
        }
        cx.update(|cx| restart(&state, cx));
    })
    .detach();
}

fn restart(state: &Entity<AppState>, cx: &mut App) {
    let result = marker_path(&state.read(cx).account)
        .ok_or_else(|| std::io::Error::other("no data folder"))
        .and_then(|marker| {
            if let Some(parent) = marker.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&marker, b"")?;
            let spawned = std::env::current_exe().and_then(|exe| {
                std::process::Command::new(exe)
                    .args(app_base::start_flags::current_restart_arguments())
                    .env(
                        app_base::updater::RELAUNCH_ENV,
                        std::process::id().to_string(),
                    )
                    .spawn()
            });
            // Without the new process nobody would finish the sign-out, and the next manual
            // start would remove the account unasked: take the marker back.
            if spawned.is_err() {
                let _ = std::fs::remove_file(&marker);
            }
            spawned.map(|_| ())
        });
    match result {
        Ok(()) => cx.quit(),
        Err(error) => {
            app_base::diagnostics::record(format!("sign-out: restart failed: {error}"));
            let text = tr("notice.generic_detail").replace("%{detail}", &error.to_string());
            state.update(cx, |state, cx| state.raise_notice(text, None, cx));
        }
    }
}

fn marker_path(account: &Account) -> Option<PathBuf> {
    account
        .data_local_dir()
        .map(|folder| folder.join(MARKER_FILE))
}

/// Runs at start, before the store, the orgs and the sign-in browser open: after a sign-out,
/// removes the session and the account's files of both contexts. Linux and macOS find their
/// sign-in browser profiles themselves, Windows the WebView2 folders.
///
/// An error prohibits opening the account. A warning only concerns already detached profiles.
pub fn finish_pending(
    account: &Account,
    owns_cleanup: bool,
) -> Result<Option<&'static str>, &'static str> {
    let Some(data_dir) = account.data_local_dir() else {
        return Ok(None);
    };
    let incomplete = "sign_out.incomplete";
    let marker = data_dir.join(MARKER_FILE);
    let pending = match std::fs::symlink_metadata(&marker) {
        Ok(metadata) if metadata.is_file() => true,
        Ok(_) => {
            app_base::diagnostics::record("sign-out: invalid pending marker");
            return Err(incomplete);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            app_base::diagnostics::record(format!(
                "sign-out: cannot check pending marker: {error}"
            ));
            return Err(incomplete);
        }
    };
    if !owns_cleanup {
        return if pending { Err(incomplete) } else { Ok(None) };
    }
    if pending {
        let failed = remove_account(account, &data_dir);
        if !failed.is_empty() {
            app_base::diagnostics::record(format!("sign-out: incomplete: {}", failed.join("; ")));
            return Err(incomplete);
        }
        std::fs::remove_file(&marker).map_err(|error| {
            app_base::diagnostics::record(format!(
                "sign-out: cannot clear pending marker: {error}"
            ));
            incomplete
        })?;
        app_base::diagnostics::record("sign-out: account removed from this device");
    }
    #[cfg(target_os = "macos")]
    if let Err(error) = clear_detached_messenger_profiles(&data_dir) {
        app_base::diagnostics::record(format!("sign-out: detached Messenger profiles: {error}"));
        return Ok(Some(incomplete));
    }
    Ok(None)
}

pub fn show_startup_blocked(key: &'static str) {
    let locale = app_base::ui_locale::effective_locale(app_base::ui_locale::LocalePreference::Auto);
    app_base::ui_locale::apply_locale(locale);
    eprintln!("{}", tr(key));
    Application::with_platform(gpui_kit::platform::current_platform(false)).run(move |cx| {
        gpui_kit::init(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(420.0), px(160.0)), cx);
        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..WindowOptions::default()
            },
            |_, cx| cx.new(|_| SignOutBlocked(key)),
        );
        if let Err(error) = result {
            eprintln!("{error}");
            cx.quit();
        } else {
            cx.activate(true);
        }
    });
}

struct SignOutBlocked(&'static str);

impl Render for SignOutBlocked {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap_3()
            .p_6()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(tr(self.0))
            .child(
                Button::new("sign-out-blocked-close")
                    .label(tr("common.close"))
                    .on_click(|_, _, cx| cx.quit()),
            )
    }
}

/// Removes the session and the account's files of both contexts. Returns what could not be
/// removed.
fn remove_account(account: &Account, data_dir: &Path) -> Vec<String> {
    let mut failures = Vec::new();
    #[cfg(windows)]
    let _ = account;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let running = stop_sign_in_browsers(account);
        if !running.is_empty() {
            // A running browser keeps the old session and signs the app back in, so removing
            // the caches now would only lose them again: leave everything for the next start.
            return running
                .into_iter()
                .map(|error| format!("sign-in browser still running: {error}"))
                .collect();
        }
    }
    #[cfg(target_os = "macos")]
    for context in [
        app_base::account_context::TeamsContext::Work,
        app_base::account_context::TeamsContext::Personal,
    ] {
        let profile = crate::account_session::webkit_profile_path(account, context, None);
        if let Err(error) = webview::webkit::WebKitTransport::remove_profile(&profile) {
            failures.push(format!("WebKit profile removal failed: {error}"));
        }
    }
    #[cfg(target_os = "macos")]
    if let Err(error) = detach_messenger_profiles(data_dir) {
        failures.push(format!("could not detach Messenger profiles: {error}"));
    }
    let paths = match account_paths(data_dir) {
        Ok(paths) => paths,
        Err(error) => {
            failures.push(format!("could not list account files: {error}"));
            return failures;
        }
    };
    remove_calendar_credentials(&paths);
    // Listed after the caches were read: opening one may have left its journal files.
    let mut targets = match account_paths(data_dir) {
        Ok(paths) => paths,
        Err(error) => {
            failures.push(format!("could not list account files: {error}"));
            return failures;
        }
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    targets.extend(browser_profiles(account));
    #[cfg(windows)]
    targets.extend(WEBVIEW_FOLDERS.map(|name| data_dir.join(name)));
    failures.extend(
        remove_all(&targets, Instant::now() + REMOVE_WAIT)
            .into_iter()
            .map(|(path, error)| format!("{}: {error}", path.display())),
    );
    failures
}

#[cfg(target_os = "macos")]
fn detach_messenger_profiles(data_dir: &Path) -> std::io::Result<()> {
    let active = data_dir.join(MESSENGER_PROFILES);
    let detached = data_dir.join(format!(
        "{DETACHED_MESSENGER_PREFIX}{}",
        uuid::Uuid::new_v4()
    ));
    match std::fs::rename(active, detached) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(target_os = "macos")]
fn clear_detached_messenger_profiles(data_dir: &Path) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(data_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut failed = None;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let is_detached = name
            .to_str()
            .and_then(|name| name.strip_prefix(DETACHED_MESSENGER_PREFIX))
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
        if !is_detached {
            continue;
        }
        let path = entry.path();
        let result = if entry.file_type()?.is_dir() {
            webview::messenger_macos::remove_profiles(&path).and_then(|_| remove(&path))
        } else {
            remove(&path)
        };
        if let Err(error) = result {
            failed.get_or_insert(error);
        }
    }
    failed.map_or(Ok(()), Err)
}

/// The account's files and folders in the data folder. Logs, crash reports and caches that
/// are not the account's (sounds, backgrounds) stay.
fn account_paths(data_dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(data_dir)? {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(is_account_entry) {
            paths.push(entry.path());
        }
    }
    paths.sort();
    Ok(paths)
}

fn is_account_entry(name: &str) -> bool {
    #[cfg(windows)]
    if name == MESSENGER_PROFILES {
        return true;
    }
    ACCOUNT_ENTRIES.contains(&name) || cache_suffix(name).is_some()
}

/// For an org cache file, what follows `.sqlite3`: empty for the database itself.
fn cache_suffix(name: &str) -> Option<&str> {
    let rest = name.strip_prefix(CACHE_PREFIX)?;
    let index = rest.find(CACHE_EXTENSION)?;
    let (org, suffix) = (&rest[..index], &rest[index + CACHE_EXTENSION.len()..]);
    ((org.is_empty() || org.starts_with('-'))
        && matches!(suffix, "" | "-wal" | "-shm" | "-journal"))
    .then_some(suffix)
}

/// Calendar credentials sit in the OS keyring, outside the files, for every org.
fn remove_calendar_credentials(targets: &[PathBuf]) {
    let accounts: Vec<store::CalendarAccounts> = targets
        .iter()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .and_then(cache_suffix)
                == Some("")
        })
        .filter_map(|path| store::Store::open(path).ok())
        .filter_map(|store| store.meta(store::CALENDAR_ACCOUNTS_KEY).ok().flatten())
        .filter_map(|json| store::CalendarAccounts::from_json(&json).ok())
        .collect();
    if accounts.is_empty() {
        return;
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for accounts in accounts {
            for account in accounts.caldav_accounts {
                if let Err(error) = crate::caldav_credentials::delete_password(&account.id) {
                    app_base::diagnostics::record(format!(
                        "sign-out: CalDAV password not removed: {error}"
                    ));
                }
            }
            for account in accounts.google_accounts {
                if let Err(error) = store::delete_google_refresh_token(&account.id) {
                    app_base::diagnostics::record(format!(
                        "sign-out: Google refresh token not removed: {error}"
                    ));
                }
            }
        }
        let _ = sender.send(());
    });
    if receiver.recv_timeout(KEYRING_WAIT).is_err() {
        app_base::diagnostics::record("sign-out: the keyring did not answer, passwords may stay");
    }
}

/// The managed sign-in browser profiles of both contexts (Chromium and Firefox), their mode
/// files and the MCAS marker of the old tenant. A Flatpak browser's profiles are in its own
/// data folder unless the app runs as a Flatpak too; every known one is cleared, since the user
/// may have switched browsers.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn browser_profiles(account: &Account) -> Vec<PathBuf> {
    let Some(config) = crate::linux_browser::account_browser_config(
        account,
        app_base::account_context::TeamsContext::Work,
    ) else {
        return Vec::new();
    };
    let Some(parent) = config.mode_file.parent() else {
        return Vec::new();
    };
    let flatpak_folders = directories::BaseDirs::new()
        .map(|base| browser::flatpak_profile_folders(base.home_dir()))
        .unwrap_or_default();
    profile_paths(account, parent, &flatpak_folders)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn profile_paths(account: &Account, parent: &Path, flatpak_folders: &[PathBuf]) -> Vec<PathBuf> {
    use app_base::account_context::TeamsContext;
    [
        TeamsContext::Work.chrome_profile_name(),
        TeamsContext::Work.firefox_profile_name(),
        TeamsContext::Personal.chrome_profile_name(),
        TeamsContext::Personal.firefox_profile_name(),
    ]
    .into_iter()
    .map(|name| account.scoped(name).into_owned())
    .flat_map(|name| {
        let mut paths = vec![
            parent.join(&name),
            parent.join(format!("{name}.mode")),
            parent.join(format!("{name}.mcas")),
        ];
        paths.extend(flatpak_folders.iter().map(|folder| folder.join(&name)));
        paths
    })
    .collect()
}

/// The previous process stops its browser when it quits. A browser still running on the
/// profile would keep the old session in memory and write it back, so it is stopped first,
/// and killed when it does not close.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn stop_sign_in_browsers(account: &Account) -> Vec<String> {
    use app_base::account_context::TeamsContext;
    let mut errors = Vec::new();
    for context in [TeamsContext::Work, TeamsContext::Personal] {
        let Some(config) = crate::linux_browser::account_browser_config(account, context) else {
            continue;
        };
        let launcher = std::sync::Arc::new(browser::SystemLauncher::new(config.clone()));
        let timeouts = browser::Timeouts {
            stop: BROWSER_CLOSE_WAIT,
            ..browser::Timeouts::default()
        };
        let browser = browser::Browser::with_launcher(config, launcher, timeouts);
        let result = app_base::runtime::handle().block_on(async move {
            match tokio::time::timeout(BROWSER_STOP_WAIT, browser.stop_or_kill()).await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(_) => Err("timed out".to_owned()),
            }
        });
        if let Err(error) = result {
            errors.push(error);
        }
    }
    errors
}

/// Removes every path, retrying the ones that fail until `deadline`. Returns what is left.
fn remove_all(targets: &[PathBuf], deadline: Instant) -> Vec<(PathBuf, std::io::Error)> {
    let mut remaining: Vec<PathBuf> = targets.to_vec();
    loop {
        let failed: Vec<(PathBuf, std::io::Error)> = remaining
            .into_iter()
            .filter_map(|path| remove(&path).err().map(|error| (path, error)))
            .collect();
        if failed.is_empty() || Instant::now() >= deadline {
            return failed;
        }
        std::thread::sleep(REMOVE_POLL);
        remaining = failed.into_iter().map(|(path, _)| path).collect();
    }
}

fn remove(path: &Path) -> std::io::Result<()> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) => Err(error),
    };
    match result {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::time::Instant;

    #[cfg(unix)]
    use super::remove_all;
    use super::{account_paths, custom_session, is_account_entry, remove};

    #[test]
    fn every_org_cache_and_its_journal_belong_to_the_account() {
        for name in [
            "cache.sqlite3",
            "cache.sqlite3-wal",
            "cache.sqlite3-shm",
            "cache-aaaa-01.sqlite3",
            "cache-aaaa-01.sqlite3-wal",
            "cache-personal.sqlite3",
            "cache-personal.sqlite3-shm",
            "cache-personal-work.sqlite3",
            "orgs.json",
            "account-context.json",
            "images",
            "images-personal",
            "banners",
            "opened-pictures",
        ] {
            assert!(is_account_entry(name), "{name}");
        }
    }

    #[test]
    fn logs_and_shared_caches_stay() {
        for name in [
            "diagnostics.log",
            "crash.log",
            "native-dumps",
            "call-reports",
            "backgrounds",
            "agent-mcp",
            "cachex.sqlite3",
            "cache.sqlite3.bak",
            "sign-out-pending",
            "cache.opened-pictures",
        ] {
            assert!(!is_account_entry(name), "{name}");
        }
    }

    #[test]
    fn lists_only_the_account_entries_of_the_folder() {
        let root = tempfile::tempdir().unwrap();
        for file in ["cache.sqlite3", "cache.sqlite3-wal", "diagnostics.log"] {
            std::fs::write(root.path().join(file), b"x").unwrap();
        }
        std::fs::create_dir(root.path().join("images")).unwrap();
        let names: Vec<String> = account_paths(root.path())
            .unwrap()
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["cache.sqlite3", "cache.sqlite3-wal", "images"]);
    }

    #[cfg(windows)]
    #[test]
    fn sign_out_cleans_messenger_for_only_the_current_account() {
        let root = tempfile::tempdir().unwrap();
        let account = root.path().join("account");
        let other = root.path().join("other-account");
        let profile_name = super::MESSENGER_PROFILES;
        std::fs::create_dir_all(account.join(profile_name)).unwrap();
        std::fs::create_dir_all(other.join(profile_name)).unwrap();
        let paths = account_paths(&account).unwrap();
        assert_eq!(paths, [account.join(profile_name)]);
        remove(&paths[0]).unwrap();
        assert!(!account.join(profile_name).exists());
        assert!(other.join(profile_name).is_dir());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_cleanup_can_only_retry_the_detached_messenger_profile() {
        let data = tempfile::tempdir().unwrap();
        let active = data.path().join(super::MESSENGER_PROFILES);
        let org = uuid::Uuid::new_v4().to_string();
        let user = uuid::Uuid::new_v4().to_string();
        let old_profile = active.join(&org).join(&user);
        std::fs::create_dir_all(&old_profile).unwrap();
        std::fs::write(old_profile.join("messenger-profile-id"), b"incomplete").unwrap();

        super::detach_messenger_profiles(data.path()).unwrap();
        assert!(!active.exists());
        assert!(super::clear_detached_messenger_profiles(data.path()).is_err());
        std::fs::create_dir_all(&old_profile).unwrap();
        let new_marker = old_profile.join("messenger-profile-id");
        std::fs::write(&new_marker, b"new profile marker").unwrap();
        assert!(super::clear_detached_messenger_profiles(data.path()).is_err());
        assert_eq!(std::fs::read(new_marker).unwrap(), b"new profile marker");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn messenger_webkit_cleanup_refuses_a_link_to_another_profile_root() {
        let root = tempfile::tempdir().unwrap();
        let other_profile = root.path().join("other-profile");
        let account_link = root.path().join(super::MESSENGER_PROFILES);
        std::fs::create_dir(&other_profile).unwrap();
        std::os::unix::fs::symlink(&other_profile, &account_link).unwrap();
        assert!(webview::messenger_macos::remove_profiles(&account_link).is_err());
        assert!(other_profile.is_dir());
    }

    #[test]
    fn a_custom_cache_or_session_cannot_sign_out() {
        let arguments = |values: &[&str]| -> Vec<String> {
            values.iter().map(|value| (*value).to_owned()).collect()
        };
        assert!(custom_session(arguments(&[
            "teams",
            "--database",
            "/tmp/x"
        ])));
        assert!(custom_session(arguments(&["teams", "--endpoint", "x"])));
        assert!(!custom_session(arguments(&["teams", "--channels-tab"])));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn both_contexts_go_with_their_browser_profiles_and_mode_and_tenant_files() {
        let names: Vec<String> = super::profile_paths(
            &store::account::Account::default(),
            std::path::Path::new("/data"),
            &[],
        )
        .iter()
        .map(|path| path.display().to_string())
        .collect();
        let mut expected = Vec::new();
        for name in [
            "rusty-teams-chrome",
            "rusty-teams-firefox",
            "rusty-teams-chrome-personal",
            "rusty-teams-firefox-personal",
        ] {
            expected.extend([
                format!("/data/{name}"),
                format!("/data/{name}.mode"),
                format!("/data/{name}.mcas"),
            ]);
        }
        assert_eq!(names, expected);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn flatpak_browser_profiles_go_too() {
        let folders = browser::flatpak_profile_folders(std::path::Path::new("/home/joe"));
        let paths = super::profile_paths(
            &store::account::Account::default(),
            std::path::Path::new("/data"),
            &folders,
        );
        for profile in [
            "/home/joe/.var/app/org.chromium.Chromium/data/rusty-teams-chrome",
            "/home/joe/.var/app/org.mozilla.firefox/data/rusty-teams-firefox",
            "/home/joe/.var/app/org.mozilla.firefox/data/rusty-teams-firefox-personal",
        ] {
            assert!(
                paths.contains(&std::path::PathBuf::from(profile)),
                "{profile} is not removed"
            );
        }
        assert!(
            !paths
                .iter()
                .any(|path| path.starts_with("/home/joe/.var") && path.extension().is_some()),
            "mode and MCAS files stay next to the host profiles"
        );
    }

    #[test]
    fn removes_folders_and_files_and_ignores_missing_ones() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("profile");
        std::fs::create_dir_all(folder.join("Default")).unwrap();
        std::fs::write(folder.join("Default/Cookies"), b"x").unwrap();
        let file = root.path().join("orgs.json");
        std::fs::write(&file, b"{}").unwrap();
        remove(&folder).unwrap();
        remove(&file).unwrap();
        remove(&root.path().join("missing")).unwrap();
        assert!(!folder.exists() && !file.exists());
    }

    #[cfg(unix)]
    #[test]
    fn reports_what_could_not_be_removed() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let locked = root.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let inside = locked.join("cache.sqlite3");
        std::fs::write(&inside, b"x").unwrap();
        let free = root.path().join("orgs.json");
        std::fs::write(&free, b"{}").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let left = remove_all(&[inside.clone(), free.clone()], Instant::now());
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!free.exists());
        let left: Vec<_> = left.into_iter().map(|(path, _)| path).collect();
        assert_eq!(left, [inside]);
    }
}
