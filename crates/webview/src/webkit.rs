//! A private WebKit process keeps AppKit on its main thread while GPUI owns the
//! application's main thread. The two processes exchange JSON over private pipes.
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};
use session::{
    App, BoxFuture, Diagnosis, Error, OpenedTab, Result, TabChannel, TabEvent, Transport,
    is_login_url,
};
use tokio::sync::{broadcast, oneshot, watch};
use uuid::Uuid;

unsafe extern "C" {
    fn rusty_teams_webkit_host(identifier: *const std::ffi::c_char) -> i32;
    fn rusty_teams_webkit_remove(identifier: *const std::ffi::c_char) -> i32;
}

/// Dispatch before initializing GPUI. Host modes never return to the application.
pub fn run_host_if_requested() -> bool {
    let mut args = std::env::args_os().skip(1);
    let Some(mode) = args.next() else {
        return false;
    };
    if mode != "--webkit-host" && mode != "--webkit-remove" {
        return false;
    }
    let identifier = args
        .next()
        .and_then(|value| value.into_string().ok())
        .and_then(|value| Uuid::parse_str(&value).ok())
        .and_then(|value| CString::new(value.to_string()).ok());
    let status = match identifier {
        Some(identifier) if mode == "--webkit-host" => unsafe {
            rusty_teams_webkit_host(identifier.as_ptr())
        },
        Some(identifier) => unsafe { rusty_teams_webkit_remove(identifier.as_ptr()) },
        None => 1,
    };
    std::process::exit(status)
}

fn failure() -> Error {
    Error::NoBrowser {
        endpoint: "WebKit".into(),
        reason: "The private WebKit host could not start or stopped".into(),
    }
}

pub(crate) fn remove_data_store(id: Uuid) -> Result<()> {
    let status = Command::new(std::env::current_exe().map_err(|_| failure())?)
        .arg("--webkit-remove")
        .arg(id.to_string())
        .status()
        .map_err(|_| failure())?;
    if !status.success() {
        return Err(failure());
    }
    Ok(())
}

fn profile_id(path: &Path) -> Result<Uuid> {
    std::fs::create_dir_all(path).map_err(|_| failure())?;
    let file = path.join("profile-id");
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)
    {
        Ok(mut output) => {
            let id = Uuid::new_v4();
            output
                .write_all(id.to_string().as_bytes())
                .map_err(|_| failure())?;
            Ok(id)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let value = std::fs::read_to_string(file).map_err(|_| failure())?;
            Uuid::parse_str(value.trim()).map_err(|_| failure())
        }
        Err(_) => Err(failure()),
    }
}

#[derive(Clone, Default)]
struct State {
    ready: bool,
    failed: bool,
    blocked: bool,
    urls: HashMap<App, String>,
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>;

struct PendingEntry(Pending, u64);

impl Drop for PendingEntry {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}

struct Inner {
    writer: mpsc::Sender<Value>,
    pending: Pending,
    next: AtomicU64,
    state: watch::Receiver<State>,
    events: broadcast::Sender<(App, TabEvent)>,
}

impl Inner {
    async fn call(&self, app: App, method: &str, params: Value) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, sender);
        let _entry = PendingEntry(self.pending.clone(), id);
        if self
            .writer
            .send(json!({"id":id,"app":app.to_string(),"method":method,"params":params}))
            .is_err()
        {
            return Err(failure());
        }
        if method == "Runtime.evaluate" {
            receiver.await.map_err(|_| failure())?
        } else {
            tokio::time::timeout(Duration::from_secs(40), receiver)
                .await
                .map_err(|_| Error::Cdp("WebKit command timed out".into()))?
                .map_err(|_| failure())?
        }
    }
}

pub struct WebKitTransport {
    inner: Option<Arc<Inner>>,
    child: Option<Mutex<Child>>,
    apps: HashSet<App>,
}

impl WebKitTransport {
    fn notify(&self, method: &str) {
        if let Some(inner) = &self.inner {
            // Notifications have no pending response. The host processes them in pipe order.
            let _ = inner
                .writer
                .send(json!({"id": 0, "app": "teams", "method": method}));
        }
    }

    pub fn open_login_window(&self) {
        self.notify("Login.show");
    }

    pub fn stop(&self) {
        if let Some(child) = &self.child {
            let mut child = child.lock().unwrap();
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn start(path: &Path, apps: &'static [App]) -> Arc<Self> {
        let apps = apps.iter().copied().collect();
        let host = Self::spawn(path);
        let (inner, child) = match host {
            Some((inner, child)) => (Some(inner), Some(Mutex::new(child))),
            None => (None, None),
        };
        Arc::new(Self { inner, child, apps })
    }

    fn spawn(path: &Path) -> Option<(Arc<Inner>, Child)> {
        let id = profile_id(path).ok()?;
        let mut child = Command::new(std::env::current_exe().ok()?)
            .arg("--webkit-host")
            .arg(id.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut input = child.stdin.take()?;
        let output = child.stdout.take()?;
        let (writer, writes) = mpsc::channel::<Value>();
        let (state_sender, state) = watch::channel(State::default());
        let pending: Pending = Arc::default();
        let (events, _) = broadcast::channel(4096);
        let reader_pending = pending.clone();
        let reader_events = events.clone();
        std::thread::spawn(move || {
            for value in writes {
                if serde_json::to_writer(&mut input, &value).is_err()
                    || input.write_all(b"\n").is_err()
                    || input.flush().is_err()
                {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(output)
                .lines()
                .map_while(std::result::Result::ok)
            {
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if let Some(id) = message["id"].as_u64() {
                    if let Some(sender) = reader_pending.lock().unwrap().remove(&id) {
                        let result = if message.get("error").is_some() {
                            Err(Error::Cdp(
                                "WebKit command failed or page is unavailable".into(),
                            ))
                        } else {
                            Ok(message["result"].clone())
                        };
                        let _ = sender.send(result);
                    }
                    continue;
                }
                if message["event"] == "ready" {
                    state_sender.send_modify(|state| state.ready = true);
                    continue;
                }
                let app = match message["app"].as_str() {
                    Some("teams") => App::Teams,
                    Some("teams-personal") => App::Personal,
                    _ => continue,
                };
                match message["event"].as_str() {
                    Some("navigation") => {
                        let url = message["url"].as_str().unwrap_or_default().to_owned();
                        state_sender.send_modify(|state| {
                            state.blocked = false;
                            state.urls.insert(app, url);
                        });
                        let _ = reader_events.send((
                            app,
                            TabEvent {
                                method: "Page.frameNavigated".into(),
                                params: json!({"frame":{"id":app.to_string()}}),
                            },
                        ));
                    }
                    Some("binding") => {
                        let _ = reader_events.send((app, TabEvent {
                            method: "Runtime.bindingCalled".into(),
                            params: json!({"name":message["name"],"payload":message["payload"]}),
                        }));
                    }
                    Some("blocked") => state_sender.send_modify(|state| state.blocked = true),
                    _ => {}
                }
            }
            state_sender.send_modify(|state| state.failed = true);
            reader_pending.lock().unwrap().clear();
        });
        Some((
            Arc::new(Inner {
                writer,
                pending,
                next: AtomicU64::new(1),
                state,
                events,
            }),
            child,
        ))
    }

    /// Call after dropping the host using this profile. WebKit owns its storage location.
    pub fn remove_profile(path: &Path) -> Result<()> {
        let file = path.join("profile-id");
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(failure()),
        };
        let id = Uuid::parse_str(text.trim()).map_err(|_| failure())?;
        remove_data_store(id)?;
        std::fs::remove_file(file).map_err(|_| failure())?;
        let _ = std::fs::remove_dir(path);
        Ok(())
    }
}

impl Drop for WebKitTransport {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Transport for WebKitTransport {
    fn login_verified(&self) {
        self.notify("Login.verified");
    }

    fn supports_cdp(&self) -> bool {
        false
    }

    fn supports_cookie_storage(&self) -> bool {
        self.apps.contains(&App::Teams)
    }

    fn check(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            let inner = self.inner.as_ref().ok_or_else(failure)?;
            let mut state = inner.state.clone();
            let settled = state.wait_for(|state| state.ready || state.failed);
            let failed = {
                let state = tokio::time::timeout(Duration::from_secs(30), settled)
                    .await
                    .map_err(|_| failure())?
                    .map_err(|_| failure())?;
                state.failed
            };
            if failed {
                return Err(failure());
            }
            for &app in &self.apps {
                inner.call(app, "ensure", json!({})).await?;
            }
            Ok(())
        })
    }

    fn open(&self, app: App, with_events: bool) -> BoxFuture<'_, Result<Option<OpenedTab>>> {
        Box::pin(async move {
            let inner = self.inner.as_ref().ok_or_else(failure)?;
            if !self.apps.contains(&app) {
                return Ok(None);
            }
            let state = inner.state.borrow().clone();
            if state.failed {
                return Err(failure());
            }
            if !state.urls.get(&app).is_some_and(|url| app.is_app_url(url)) {
                return Ok(None);
            }
            let channel = TabChannel::new(with_events);
            let inner = inner.clone();
            let mut commands = channel.commands;
            let sink = channel.event_sink;
            let mut events = inner.events.subscribe();
            app_base::runtime::handle().spawn(async move {
                loop {
                    tokio::select! {
                        command = commands.recv() => {
                            let Some(mut command) = command else { break };
                            if !command.begin_dispatch() {
                                continue;
                            }
                            let method = command.method.clone();
                            let params = command.params.clone();
                            let result = tokio::select! {
                                result = inner.call(app, &method, params) => result,
                                _ = command.cancelled() => continue,
                            };
                            command.respond(result);
                        }
                        event = events.recv(), if sink.is_some() => {
                            match event {
                                Ok((event_app, event)) if event_app == app => {
                                    if sink.as_ref().is_some_and(|sink| sink.send(event).is_err()) { break; }
                                }
                                Err(broadcast::error::RecvError::Lagged(_)) => {
                                    if let Some(sink) = &sink {
                                        let _ = sink.send(TabEvent { method:"Page.frameNavigated".into(), params:json!({}) });
                                    }
                                }
                                Err(broadcast::error::RecvError::Closed) => break,
                                _ => {}
                            }
                        }
                    }
                }
            });
            Ok(Some((channel.control, channel.events)))
        })
    }

    fn wake(&self, app: App) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            let inner = self.inner.as_ref().ok_or_else(failure)?;
            let url = inner
                .state
                .borrow()
                .urls
                .get(&app)
                .cloned()
                .unwrap_or_default();
            if app.is_app_url(&url) {
                inner
                    .call(
                        app,
                        "Page.navigate",
                        json!({"url":app.start_url_like(&url)}),
                    )
                    .await?;
            } else {
                inner.call(app, "ensure", json!({})).await?;
            }
            Ok(())
        })
    }

    fn diagnose(&self) -> BoxFuture<'_, Result<Diagnosis>> {
        Box::pin(async move {
            let inner = self.inner.as_ref().ok_or_else(failure)?;
            let state = inner.state.borrow();
            if state.failed {
                return Err(failure());
            }
            if state.blocked {
                return Err(Error::NoBrowser {
                    endpoint: "WebKit".into(),
                    reason: "An unsupported sign-in redirect was blocked. Your organization may require another identity provider or a system browser.".into(),
                });
            }
            Ok(Diagnosis {
                login_pending: state.urls.values().any(|url| is_login_url(url)),
                app_tab_open: state.urls.iter().any(|(app, url)| app.is_app_url(url)),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_identifier_is_stable_and_invalid_markers_are_rejected() {
        let path = std::env::temp_dir().join(format!("rusty-teams-webkit-test-{}", Uuid::new_v4()));
        let first = profile_id(&path).unwrap();
        assert_eq!(profile_id(&path).unwrap(), first);
        std::fs::write(path.join("profile-id"), "invalid").unwrap();
        assert!(profile_id(&path).is_err());
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn removing_an_absent_profile_does_not_create_it() {
        let path = std::env::temp_dir().join(format!("rusty-teams-webkit-test-{}", Uuid::new_v4()));
        WebKitTransport::remove_profile(&path).unwrap();
        assert!(!path.exists());
    }
}
