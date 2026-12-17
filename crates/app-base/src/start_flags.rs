//! Start flags that act once at start. A restart (update, sign-out, sign-in browser change)
//! keeps the other flags of the process but must not repeat these.
use std::ffi::OsString;

use crate::orgs::{OPEN_CONVERSATION_FLAG, REFUSED_ORG_FLAG};

pub const JOIN_FLAG: &str = "--join";
pub const HANG_UP_FLAG: &str = "--hang-up";
pub const ADMIT_ALL_FLAG: &str = "--admit-all";
pub const UNMUTE_FLAG: &str = "--unmute";
pub const CALL_FLAG: &str = "--call";

const ONE_SHOT_WITH_VALUE: [&str; 8] = [
    "--query",
    "--type",
    "--open",
    "--open-channel",
    OPEN_CONVERSATION_FLAG,
    REFUSED_ORG_FLAG,
    JOIN_FLAG,
    CALL_FLAG,
];
const ONE_SHOT: [&str; 5] = [
    "--switcher",
    "--reply-last",
    HANG_UP_FLAG,
    ADMIT_ALL_FLAG,
    UNMUTE_FLAG,
];

/// `current` without its one-shot flags.
pub fn restart_arguments(current: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    let mut arguments = Vec::new();
    let mut current = current.into_iter();
    while let Some(argument) = current.next() {
        if ONE_SHOT_WITH_VALUE.iter().any(|flag| argument == *flag) {
            current.next();
            continue;
        }
        if ONE_SHOT.iter().any(|flag| argument == *flag) {
            continue;
        }
        arguments.push(argument);
    }
    arguments
}

/// This process's own arguments for the process that replaces it.
pub fn current_restart_arguments() -> Vec<OsString> {
    let arguments = restart_arguments(std::env::args_os().skip(1));
    #[cfg(target_os = "macos")]
    let arguments = with_effective_account(arguments, store::account::process().name());
    arguments
}

#[cfg(any(target_os = "macos", test))]
fn with_effective_account(mut arguments: Vec<OsString>, account: Option<&str>) -> Vec<OsString> {
    let explicit = arguments
        .iter()
        .any(|arg| arg == "--account" || arg.to_string_lossy().starts_with("--account="));
    if !explicit && let Some(account) = account {
        arguments.push("--account".into());
        arguments.push(account.into());
    }
    arguments
}

/// Propagate default-launch lineage through update, sign-out and settings restarts.
#[cfg(target_os = "macos")]
pub fn configure_restart_lineage(command: &mut std::process::Command) {
    use crate::account_context::DEFAULT_LAUNCH_LINEAGE_ENV;
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let explicit = arguments
        .iter()
        .any(|arg| arg == "--account" || arg.to_string_lossy().starts_with("--account="));
    let relaunch = std::env::var_os(crate::updater::RELAUNCH_ENV).is_some();
    let inherited =
        std::env::var_os(DEFAULT_LAUNCH_LINEAGE_ENV).as_deref() == Some(std::ffi::OsStr::new("1"));
    let lineage = if relaunch { inherited } else { !explicit };
    command.env_remove(DEFAULT_LAUNCH_LINEAGE_ENV);
    if lineage {
        command.env(DEFAULT_LAUNCH_LINEAGE_ENV, "1");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_restart_drops_every_one_shot_flag() {
        let current = arguments(&[
            "--demo",
            REFUSED_ORG_FLAG,
            "bbbb-02",
            JOIN_FLAG,
            "https://teams.microsoft.com/l/meetup-join/x",
            "--switcher",
            "--query",
            "standup",
            HANG_UP_FLAG,
            "--database",
            "cache.sqlite3",
            "--autostart",
        ]);
        assert_eq!(
            restart_arguments(current),
            arguments(&["--demo", "--database", "cache.sqlite3", "--autostart"])
        );
    }
}

#[cfg(test)]
mod effective_account_tests {
    use super::*;

    #[test]
    fn restart_preserves_selected_scope_without_overriding_explicit_scope() {
        let arguments = vec![OsString::from("--read-only")];
        assert_eq!(
            with_effective_account(arguments.clone(), Some("auto-test")),
            vec![
                OsString::from("--read-only"),
                OsString::from("--account"),
                OsString::from("auto-test")
            ]
        );
        assert_eq!(with_effective_account(arguments.clone(), None), arguments);
        let explicit = vec![OsString::from("--account=work")];
        assert_eq!(
            with_effective_account(explicit.clone(), Some("other")),
            explicit
        );
    }
}
