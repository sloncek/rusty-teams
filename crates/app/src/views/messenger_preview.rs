use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use webview::messenger_macos::MessengerView;

/// One native view belongs to one Rusty Teams window and one organization.
#[derive(Clone)]
pub(super) struct MessengerPreview {
    view: Rc<RefCell<Option<MessengerView>>>,
    profile_dir: PathBuf,
}

impl MessengerPreview {
    pub fn new(profile_dir: PathBuf) -> Self {
        Self {
            view: Rc::new(RefCell::new(None)),
            profile_dir,
        }
    }

    pub fn close(&self) {
        if let Some(mut view) = self.view.borrow_mut().take() {
            view.close();
        }
    }

    pub fn hide(&self) {
        if let Some(view) = self.view.borrow().as_ref() {
            view.place(0.0, 0.0, 0.0, 0.0, false);
        }
    }

    pub fn profile_dir(&self) -> &std::path::Path {
        &self.profile_dir
    }

    pub fn slot(&self) -> impl IntoElement {
        let view = self.view.clone();
        let profile_dir = self.profile_dir.clone();
        canvas(
            move |bounds, window, _| {
                let Ok(native_handle) = HasWindowHandle::window_handle(window) else {
                    return;
                };
                let RawWindowHandle::AppKit(handle) = native_handle.as_raw() else {
                    return;
                };
                let mut current = view.borrow_mut();
                if current.is_none() {
                    // The GPUI window owns this NSView for the entire lifetime of this tab.
                    *current = unsafe {
                        MessengerView::open(handle.ns_view.as_ptr().cast(), &profile_dir)
                    };
                }
                if let Some(current) = current.as_ref() {
                    current.place(
                        f32::from(bounds.origin.x) as f64,
                        f32::from(bounds.origin.y) as f64,
                        f32::from(bounds.size.width) as f64,
                        f32::from(bounds.size.height) as f64,
                        true,
                    );
                }
            },
            |_, _, _, _| {},
        )
        .size_full()
    }
}

impl Drop for MessengerPreview {
    fn drop(&mut self) {
        if Rc::strong_count(&self.view) == 1 {
            self.close();
        }
    }
}
