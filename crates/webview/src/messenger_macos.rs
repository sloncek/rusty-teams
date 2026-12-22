//! A standalone WebKit surface for the optional Messenger tab.
//! The Teams sign-in WebKit host and its script/cookie bridge are never used here.
use std::ffi::{CString, c_void};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use uuid::Uuid;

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
    let path = directory.join("messenger-profile-id");
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
    {
        Ok(mut file) => {
            let id = Uuid::new_v4();
            file.write_all(id.to_string().as_bytes()).ok()?;
            Some(id)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let metadata = std::fs::symlink_metadata(&path).ok()?;
            if !metadata.file_type().is_file()
                || metadata.mode() & 0o077 != 0
                || metadata.nlink() != 1
            {
                return None;
            }
            let text = std::fs::read_to_string(path).ok()?;
            Uuid::parse_str(text.trim()).ok()
        }
        Err(_) => None,
    }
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
