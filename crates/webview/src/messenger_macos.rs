//! A standalone WebKit surface for the optional Messenger tab.
//! The Teams sign-in WebKit host and its script/cookie bridge are never used here.
use std::ffi::{CString, c_void};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use uuid::Uuid;

const PROFILE_MARKER: &str = "messenger-profile-id";

unsafe extern "C" {
    fn rusty_messenger_open(parent: *mut c_void, profile: *const std::ffi::c_char) -> *mut c_void;
    fn rusty_messenger_place(
        view: *mut c_void,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        visible: bool,
    );
    fn rusty_messenger_close(view: *mut c_void);
}

fn profile_id(directory: &Path) -> Option<Uuid> {
    std::fs::create_dir_all(directory).ok()?;
    let path = directory.join(PROFILE_MARKER);
    match read_profile_id(&path) {
        Ok(id) => return Some(id),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    let id = Uuid::new_v4();
    let mut temporary = tempfile::NamedTempFile::new_in(directory).ok()?;
    temporary.write_all(id.to_string().as_bytes()).ok()?;
    match temporary.persist_noclobber(&path) {
        Ok(_) => Some(id),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            read_profile_id(&path).ok()
        }
        Err(_) => None,
    }
}

fn read_profile_id(path: &Path) -> io::Result<Uuid> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() || metadata.mode() & 0o077 != 0 || metadata.nlink() != 1 {
        return Err(io::Error::other("untrusted Messenger profile marker"));
    }
    let text = std::fs::read_to_string(path)?;
    Uuid::parse_str(text.trim()).map_err(io::Error::other)
}

fn uuid_subdirs(path: &Path) -> io::Result<Vec<PathBuf>> {
    let mut directories = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| Uuid::parse_str(name).is_ok())
        {
            directories.push(entry.path());
        }
    }
    Ok(directories)
}

/// Remove the numbered WebKit stores before sign-out removes their on-disk markers.
/// The previous app process must have closed its Messenger views.
pub fn remove_profiles(root: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(io::Error::other("untrusted Messenger profile directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let mut failed = None;
    for org in uuid_subdirs(root)? {
        for user in uuid_subdirs(&org)? {
            let marker = user.join(PROFILE_MARKER);
            match read_profile_id(&marker) {
                Ok(id) => {
                    if let Err(error) = crate::webkit::remove_data_store(id)
                        .map_err(io::Error::other)
                        .and_then(|_| std::fs::remove_file(marker))
                    {
                        failed.get_or_insert(error);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    failed.get_or_insert(error);
                }
            }
        }
    }
    failed.map_or(Ok(()), Err)
}

pub struct MessengerView {
    pointer: *mut c_void,
}

impl MessengerView {
    /// The caller must pass a live NSView from the current AppKit thread and a
    /// directory scoped to the current account. The view must be dropped before
    /// its parent NSView is destroyed.
    pub unsafe fn open(parent_nsview: *mut c_void, profile_dir: &Path) -> Option<Self> {
        if parent_nsview.is_null() {
            return None;
        }
        let id = CString::new(profile_id(profile_dir)?.to_string()).ok()?;
        let pointer = unsafe { rusty_messenger_open(parent_nsview, id.as_ptr()) };
        (!pointer.is_null()).then_some(Self { pointer })
    }

    /// Coordinates are GPUI logical points measured from the parent's top left.
    pub fn place(&self, x: f64, y: f64, width: f64, height: f64, visible: bool) {
        unsafe { rusty_messenger_place(self.pointer, x, y, width, height, visible) };
    }

    pub fn close(&mut self) {
        if !self.pointer.is_null() {
            unsafe { rusty_messenger_close(self.pointer) };
            self.pointer = std::ptr::null_mut();
        }
    }
}

impl Drop for MessengerView {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_openers_share_one_complete_profile_marker() {
        let directory = tempfile::tempdir().unwrap();
        let start = std::sync::Barrier::new(4);
        let ids = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        profile_id(directory.path()).unwrap()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        let saved = read_profile_id(&directory.path().join(PROFILE_MARKER)).unwrap();
        assert!(ids.into_iter().all(|id| id == saved));
    }
}
