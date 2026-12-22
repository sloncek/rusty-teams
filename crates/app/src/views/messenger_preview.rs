#[cfg(windows)]
use std::cell::Cell;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use crate::i18n::tr;
#[cfg(windows)]
use crate::theme;
use gpui_kit::*;
#[cfg(target_os = "macos")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(windows)]
use webview::EmbedBounds;
#[cfg(target_os = "macos")]
use webview::messenger_macos::MessengerView;
#[cfg(windows)]
use webview::messenger_windows::{MessengerView, MessengerViewStatus};

/// One native view belongs to one Rusty Teams window and one organization.
#[derive(Clone)]
pub(super) struct MessengerPreview {
    view: Rc<RefCell<Option<MessengerView>>>,
    profile_dir: PathBuf,
    #[cfg(windows)]
    open_error_logged: Rc<Cell<bool>>,
    #[cfg(windows)]
    unsupported_runtime: Rc<Cell<bool>>,
    #[cfg(windows)]
    status_poll_started: Rc<Cell<bool>>,
}

impl MessengerPreview {
    pub fn new(profile_dir: PathBuf) -> Self {
        Self {
            view: Rc::new(RefCell::new(None)),
            profile_dir,
            #[cfg(windows)]
            open_error_logged: Rc::new(Cell::new(false)),
            #[cfg(windows)]
            unsupported_runtime: Rc::new(Cell::new(false)),
            #[cfg(windows)]
            status_poll_started: Rc::new(Cell::new(false)),
        }
    }

    pub fn close(&self) {
        #[cfg(target_os = "macos")]
        if let Some(mut view) = self.view.borrow_mut().take() {
            view.close();
        }
        #[cfg(windows)]
        if let Some(view) = self.view.borrow_mut().as_mut() {
            view.close();
        }
    }

    pub fn hide(&self) {
        #[cfg(target_os = "macos")]
        if let Some(view) = self.view.borrow().as_ref() {
            view.place(0.0, 0.0, 0.0, 0.0, false);
        }
        #[cfg(windows)]
        if let Some(view) = self.view.borrow().as_ref() {
            view.place(
                EmbedBounds {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
                false,
            );
            view.restore_parent_focus();
        }
    }

    pub fn profile_dir(&self) -> &std::path::Path {
        &self.profile_dir
    }

    pub fn slot(&self) -> impl IntoElement {
        let view = self.view.clone();
        let profile_dir = self.profile_dir.clone();
        #[cfg(windows)]
        let open_error_logged = self.open_error_logged.clone();
        #[cfg(windows)]
        let unsupported_runtime = self.unsupported_runtime.clone();
        #[cfg(windows)]
        let status_poll_started = self.status_poll_started.clone();
        let content = canvas(
            move |bounds, window, cx| {
                #[cfg(target_os = "macos")]
                {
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
                }
                #[cfg(windows)]
                {
                    let Some(parent) = crate::notify::platform::native_handle(window) else {
                        return;
                    };
                    let mut current = view.borrow_mut();
                    if current.is_none() {
                        *current = Some(MessengerView::new(profile_dir.clone()));
                    }
                    if let Some(current) = current.as_mut() {
                        let status = current.status();
                        if status == MessengerViewStatus::UnsupportedRuntime {
                            unsupported_runtime.set(true);
                            window.refresh();
                        }
                        if !open_error_logged.get() {
                            match status {
                                MessengerViewStatus::Failed => {
                                    log::error!(
                                        "Messenger WebView2 closed unexpectedly; reopening it"
                                    );
                                    open_error_logged.set(true);
                                }
                                MessengerViewStatus::UnsupportedRuntime => {
                                    log::error!(
                                        "Could not enable Messenger download blocking in WebView2; update Microsoft Edge WebView2 Runtime and restart Rusty Teams"
                                    );
                                    open_error_logged.set(true);
                                }
                                MessengerViewStatus::Open | MessengerViewStatus::Closed => {}
                            }
                        }
                        if matches!(
                            status,
                            MessengerViewStatus::Closed | MessengerViewStatus::Failed
                        ) {
                            if current.open(parent) {
                                open_error_logged.set(false);
                                if !status_poll_started.replace(true) {
                                    let unsupported_runtime = unsupported_runtime.clone();
                                    let window_handle = window.window_handle();
                                    cx.spawn(async move |cx| {
                                        for _ in 0..40 {
                                            cx.background_executor()
                                                .timer(Duration::from_millis(250))
                                                .await;
                                            if unsupported_runtime.get()
                                                || cx
                                                    .update_window(window_handle, |_, window, _| {
                                                        window.refresh()
                                                    })
                                                    .is_err()
                                            {
                                                break;
                                            }
                                        }
                                    })
                                    .detach();
                                }
                            } else if !open_error_logged.replace(true) {
                                log::error!("Could not create the Messenger WebView2 view");
                            }
                        }
                        current.place(
                            EmbedBounds::from_logical(
                                f32::from(bounds.origin.x),
                                f32::from(bounds.origin.y),
                                f32::from(bounds.size.width),
                                f32::from(bounds.size.height),
                                window.scale_factor(),
                            ),
                            true,
                        );
                    }
                }
            },
            |_, _, _, _| {},
        )
        .size_full();
        #[cfg(windows)]
        {
            div().relative().size_full().child(content).when(
                self.unsupported_runtime.get(),
                |this| {
                    this.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(theme::background())
                            .child(
                                div()
                                    .p_6()
                                    .text_color(theme::text())
                                    .child(tr("notice.messenger_runtime_required")),
                            ),
                    )
                },
            )
        }
        #[cfg(not(windows))]
        {
            content
        }
    }
}

impl Drop for MessengerPreview {
    fn drop(&mut self) {
        if Rc::strong_count(&self.view) == 1 {
            self.close();
        }
    }
}
