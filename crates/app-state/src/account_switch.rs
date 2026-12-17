//! Routes macOS account switches to isolated existing account scopes.
//! An email is a routing hint only. The WebKit transport still verifies /me before use.
use std::io::{self, Write};
use std::path::Path;

use sha2::{Digest, Sha256};
use store::account::Account;

pub(crate) const PROMPT_ENV: &str = "RUSTY_TEAMS_SWITCH_ACCOUNT_PROMPT";

fn email_hash(email: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(email.trim().to_ascii_lowercase().as_bytes())
    )
}

fn registry() -> io::Result<std::path::PathBuf> {
    Account::default()
        .data_local_dir()
        .map(|path| path.join("account-switch"))
        .ok_or_else(|| io::Error::other("account data directory unavailable"))
}

// Store the existing scope without moving its database or WebKit store. A complete
// temporary file is linked into place so concurrent writers cannot replace a mapping.
fn remember_in(root: &Path, email: &str, account: &Account) -> io::Result<()> {
    std::fs::create_dir_all(root)?;
    let target = root.join(email_hash(email));
    if target.exists() {
        return Ok(());
    }
    let temp = root.join(format!(".{}", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&temp)?;
        file.write_all(account.name().unwrap_or("").as_bytes())?;
        file.sync_all()?;
        match std::fs::hard_link(&temp, &target) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error),
        }
    })();
    let _ = std::fs::remove_file(temp);
    result
}

fn resolve_in(root: &Path, email: &str) -> io::Result<Account> {
    match std::fs::read_to_string(root.join(email_hash(email))) {
        Ok(name) if name.is_empty() => Ok(Account::default()),
        Ok(name) => Account::named(&name).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let hash = email_hash(email);
            Account::named(&format!("auto-{}", &hash[..27])).map_err(io::Error::other)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn remember(account: &Account, store: &store::Store) -> io::Result<()> {
    // Metadata is written after the authenticated Graph identity is established.
    if store
        .meta("me_user_id")
        .map_err(io::Error::other)?
        .is_none_or(|id| id.is_empty())
    {
        return Ok(());
    }
    let root = registry()?;
    let mut found = false;
    for key in ["me_email", "me_upn"] {
        if let Some(email) = store.meta(key).map_err(io::Error::other)?
            && email.contains('@')
        {
            remember_in(&root, &email, account)?;
            found = true;
        }
    }
    if !found {
        // The original scope remains available through its existing launcher.
        return Ok(());
    }
    Ok(())
}

pub(crate) fn resolve(email: &str) -> io::Result<Account> {
    resolve_in(&registry()?, email)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_existing_default_named_and_new_accounts_without_moving_data() {
        let root = tempfile::tempdir().unwrap();
        let default = Account::default();
        remember_in(root.path(), "A@example.test", &default).unwrap();
        assert_eq!(
            resolve_in(root.path(), " a@example.test ").unwrap(),
            default
        );
        let named = Account::named("work").unwrap();
        remember_in(root.path(), "b@example.test", &named).unwrap();
        assert_eq!(resolve_in(root.path(), "B@example.test").unwrap(), named);
        let fresh = resolve_in(root.path(), "c@example.test").unwrap();
        assert_ne!(fresh, default);
        assert_ne!(fresh, named);
        assert_eq!(fresh, resolve_in(root.path(), "C@example.test").unwrap());
        remember_in(root.path(), "a@example.test", &named).unwrap();
        assert_eq!(resolve_in(root.path(), "a@example.test").unwrap(), default);
    }

    #[test]
    fn rejects_invalid_registry_entries() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(email_hash("a@example.test")), "../other").unwrap();
        assert!(resolve_in(root.path(), "a@example.test").is_err());
    }
}

/// Adopt only a profile that has passed the authenticated identity check. Keep the
/// previous identifier so the old WebKit data store remains recoverable.
pub(crate) fn promote_profile(account: &Account, attempt: &str) -> io::Result<()> {
    uuid::Uuid::parse_str(attempt).map_err(io::Error::other)?;
    let source = app_base::account_context::switch_profile_path(account, attempt)
        .ok_or_else(|| io::Error::other("invalid switch profile"))?;
    let id = std::fs::read_to_string(source.join("profile-id"))?;
    uuid::Uuid::parse_str(id.trim()).map_err(io::Error::other)?;
    let destination = account
        .data_local_dir()
        .ok_or_else(|| io::Error::other("account data directory unavailable"))?
        .join("WebKit-work");
    promote_profile_in(&destination, id.trim())
}

fn promote_profile_in(destination: &Path, id: &str) -> io::Result<()> {
    std::fs::create_dir_all(destination)?;
    let current = destination.join("profile-id");
    let temp = destination.join(format!(".profile-{}", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&temp)?;
        file.write_all(id.as_bytes())?;
        file.sync_all()?;
        if current.exists() {
            let backup = destination.join(format!("profile-id.previous-{}", uuid::Uuid::new_v4()));
            std::fs::hard_link(&current, backup)?;
        }
        std::fs::rename(&temp, current)
    })();
    let _ = std::fs::remove_file(temp);
    result
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    #[test]
    fn promotion_preserves_previous_profile_identifier() {
        let root = tempfile::tempdir().unwrap();
        let old = uuid::Uuid::new_v4().to_string();
        let new = uuid::Uuid::new_v4().to_string();
        promote_profile_in(root.path(), &old).unwrap();
        promote_profile_in(root.path(), &new).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.path().join("profile-id")).unwrap(),
            new
        );
        let backups: Vec<_> = std::fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("profile-id.previous-")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), old);
    }
}
