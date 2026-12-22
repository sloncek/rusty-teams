#[cfg(windows)]
use std::cell::Cell;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

#[cfg(windows)]
use crate::i18n::tr;
#[cfg(windows)]
use crate::theme;
#[cfg(windows)]
use gpui_kit::component::{button::Button, v_flex};
#[cfg(windows)]
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
#[cfg(target_os = "macos")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(windows)]
use webview::EmbedBounds;
#[cfg(target_os = "macos")]
use webview::messenger_macos::MessengerView;
#[cfg(windows)]
use webview::messenger_windows::{MessengerView, MessengerViewFailure};

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum PreviewStatus {
    Idle,
    Active,
    Failed,
    UnsupportedRuntime,
}

/// One native view belongs to one Rusty Teams window and one organization.
#[derive(Clone)]
pub(super) struct MessengerPreview {
    view: Rc<RefCell<Option<MessengerView>>>,
    profile_dir: PathBuf,
    #[cfg(windows)]
    status: Rc<Cell<PreviewStatus>>,
    #[cfg(windows)]
    status_task: Rc<RefCell<Option<Task<()>>>>,
}

impl MessengerPreview {
    pub fn new(profile_dir: PathBuf) -> Self {
        Self {
            view: Rc::new(RefCell::new(None)),
            profile_dir,
            #[cfg(windows)]
            status: Rc::new(Cell::new(PreviewStatus::Idle)),
            #[cfg(windows)]
            status_task: Rc::new(RefCell::new(None)),
        }
    }

    pub fn close(&self) {
        #[cfg(target_os = "macos")]
        if let Some(mut view) = self.view.borrow_mut().take() {
            view.close();
        }
        #[cfg(windows)]
        {
            drop(self.status_task.borrow_mut().take());
            if self.status.get() != PreviewStatus::UnsupportedRuntime {
                self.status.set(PreviewStatus::Idle);
            }
            if let Some(view) = self.view.borrow_mut().as_mut() {
                view.close();
            }
        }
    }

    pub fn hide(&self) {
        #[cfg(target_os = "macos")]
        if let Some(view) = self.view.borrow().as_ref() {
            view.place(0.0, 0.0, 0.0, 0.0, false);
        }
        #[cfg(windows)]
        {
            if self.status.get() == PreviewStatus::Failed {
                self.status.set(PreviewStatus::Idle);
            }
            if let Some(view) = self.view.borrow().as_ref() {
                view.restore_parent_focus();
                view.place(
                    EmbedBounds {
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                    },
                    false,
                );
            }
        }
    }

    pub fn profile_dir(&self) -> &std::path::Path {
        &self.profile_dir
    }

    pub fn slot(&self) -> impl IntoElement {
        let view = self.view.clone();
        let profile_dir = self.profile_dir.clone();
        #[cfg(windows)]
        let status = self.status.clone();
        #[cfg(windows)]
        let status_task = self.status_task.clone();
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
                    if matches!(
                        status.get(),
                        PreviewStatus::Failed | PreviewStatus::UnsupportedRuntime
                    ) {
                        return;
                    }
                    let mut current = view.borrow_mut();
                    let current =
                        current.get_or_insert_with(|| MessengerView::new(profile_dir.clone()));
                    if status.get() == PreviewStatus::Idle {
                        let failure = crate::notify::platform::native_handle(window)
                            .and_then(|parent| current.open(parent));
                        let Some(failure) = failure else {
                            log::error!("Could not create the Messenger WebView2 view");
                            status.set(PreviewStatus::Failed);
                            window.defer(cx, |window, _| window.refresh());
                            return;
                        };
                        status.set(PreviewStatus::Active);
                        let status = status.clone();
                        let view = Rc::downgrade(&view);
                        let window_handle = window.window_handle();
                        *status_task.borrow_mut() = Some(cx.spawn(async move |cx| {
                            let next = match failure.await {
                                MessengerViewFailure::Failed => {
                                    log::error!("Messenger WebView2 closed unexpectedly");
                                    PreviewStatus::Failed
                                }
                                MessengerViewFailure::UnsupportedRuntime => {
                                    log::error!(
                                        "Could not enforce the Messenger WebView2 security policy; update Microsoft Edge WebView2 Runtime and restart Rusty Teams"
                                    );
                                    PreviewStatus::UnsupportedRuntime
                                }
                            };
                            let Some(view) = view.upgrade() else {
                                return;
                            };
                            if let Some(current) = view.borrow_mut().as_mut() {
                                current.close();
                            }
                            status.set(next);
                            let _ = cx
                                .update_window(window_handle, |_, window, _| window.refresh());
                        }));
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
            },
            |_, _, _, _| {},
        )
        .size_full();
        #[cfg(windows)]
        {
            let failed = self.status.get() == PreviewStatus::Failed;
            let message = match self.status.get() {
                PreviewStatus::Failed => Some("notice.messenger_start_failed"),
                PreviewStatus::UnsupportedRuntime => Some("notice.messenger_runtime_required"),
                _ => None,
            };
            div()
                .relative()
                .size_full()
                .child(content)
                .when_some(message, |this, key| {
                    let status = self.status.clone();
                    this.child(
                        v_flex()
                            .absolute()
                            .inset_0()
                            .items_center()
                            .justify_center()
                            .gap_3()
                            .p_6()
                            .bg(theme::background())
                            .text_color(theme::text())
                            .child(tr(key))
                            .when(failed, |panel| {
                                panel.child(
                                    Button::new("retry-messenger-start")
                                        .label(tr("common.retry"))
                                        .on_click(move |_, window, _| {
                                            status.set(PreviewStatus::Idle);
                                            window.refresh();
                                        }),
                                )
                            }),
                    )
                })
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
