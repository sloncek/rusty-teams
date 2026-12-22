//! Safari automation uses Apple Events on dedicated, single-tab windows. Safari has no
//! Chromium debugging endpoint. Only windows created by this instance are ever addressed.
//! Safari's JavaScript-from-Apple-Events setting and macOS Automation permission are required.

use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use session::{
    App, BoxFuture, Diagnosis, Error, OpenedTab, TabChannel, TabCommand, TabEvent, Transport,
    is_login_url,
};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::{Mutex, mpsc};

use crate::error::BrowserError;
use crate::targets::{App as BrowserApp, Tab, tab_from_url};

const SCRIPT_TIMEOUT: Duration = Duration::from_secs(40);
const POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Default)]
pub struct Safari {
    /// Window IDs are scoped to a Safari process. Never restore them from disk.
    windows: Arc<Mutex<HashMap<String, Window>>>,
}

#[derive(Clone, Copy)]
struct Window {
    id: i64,
    safari_pid: u32,
}

fn automation_error() -> BrowserError {
    BrowserError::Cdp(
        "Safari automation failed. In Safari Settings > Advanced enable web developer features, \
         then Develop > Allow JavaScript from Apple Events. Allow Rusty Teams under \
         System Settings > Privacy & Security > Automation. \
         Check that the app's dedicated Safari window is still open."
            .into(),
    )
}

async fn safari_pid() -> Result<Option<u32>, BrowserError> {
    let output = tokio::time::timeout(
        Duration::from_secs(3),
        Command::new("/usr/bin/pgrep")
            .args(["-x", "Safari"])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| automation_error())?
    .map_err(|_| automation_error())?;
    let pids = String::from_utf8(output.stdout).map_err(|_| automation_error())?;
    let mut pids = pids.lines();
    let Some(pid) = pids.next() else {
        return if output.status.code() == Some(1) {
            Ok(None)
        } else {
            Err(automation_error())
        };
    };
    let pid = pid.trim().parse().map_err(|_| automation_error())?;
    if pids.next().is_some() {
        return Err(automation_error());
    }
    Ok(Some(pid))
}

fn apple_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Pass scripts on stdin. Page scripts and results never appear in process arguments or logs.
async fn applescript(source: String) -> Result<String, BrowserError> {
    applescript_within(source, SCRIPT_TIMEOUT).await
}

async fn applescript_within(source: String, timeout: Duration) -> Result<String, BrowserError> {
    let run = async {
        let mut child = Command::new("/usr/bin/osascript")
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| automation_error())?;
        let mut stdin = child.stdin.take().ok_or_else(automation_error)?;
        stdin
            .write_all(source.as_bytes())
            .await
            .map_err(|_| automation_error())?;
        drop(stdin);
        let output = child
            .wait_with_output()
            .await
            .map_err(|_| automation_error())?;
        if !output.status.success() {
            return Err(automation_error());
        }
        String::from_utf8(output.stdout)
            .map(|s| s.trim_end_matches(['\r', '\n']).to_owned())
            .map_err(|_| automation_error())
    };
    tokio::time::timeout(timeout, run)
        .await
        .map_err(|_| automation_error())?
}

fn trusted_app_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.port().is_none()
        && [App::Teams, App::Personal]
            .into_iter()
            .any(|app| app.is_app_url(url))
}

fn permitted_window_url(url: &str) -> bool {
    trusted_app_url(url)
        || is_login_url(url)
        || url == "about:blank"
        || url.starts_with("about:blank#")
}

fn single_tab_guard(id: i64) -> String {
    format!(
        "if not (exists window id {id}) then error \"Window closed\"\n\
         if (count of tabs of window id {id}) is not 1 then error \"Window changed\"\n"
    )
}

impl Safari {
    async fn window_id(&self, id: &str) -> Result<i64, BrowserError> {
        let window = self
            .windows
            .lock()
            .await
            .get(id)
            .copied()
            .ok_or_else(automation_error)?;
        if safari_pid().await? != Some(window.safari_pid) {
            return Err(automation_error());
        }
        Ok(window.id)
    }

    async fn tab_url(&self, id: i64) -> Result<String, BrowserError> {
        applescript(format!(
            "tell application \"Safari\"\n\
             if not (exists window id {id}) then return \"__RUSTY_WINDOW_GONE__\"\n\
             if (count of tabs of window id {id}) is not 1 then return \"__RUSTY_WINDOW_GONE__\"\n\
             return URL of tab 1 of window id {id}\nend tell"
        ))
        .await
    }

    /// Create a new window with a unique marker. Refuse to adopt the front window unless
    /// Safari confirms that it contains precisely the document we just created.
    pub async fn open_tab(&self, url: &str) -> Result<(), BrowserError> {
        if !permitted_window_url(url) {
            return Err(automation_error());
        }
        let marker = format!("about:blank#rusty-teams-{}", unique_id());
        let script = format!(
            "tell application \"Safari\"\n\
             make new document with properties {{URL:{marker}}}\n\
             set wid to id of window 1\n\
             if (count of tabs of window id wid) is not 1 then error \"Window changed\"\n\
             if (URL of tab 1 of window id wid) is not {marker} then error \"Window changed\"\n\
             try\n\
                 set probe to do JavaScript \"'rusty-teams-ready'\" in tab 1 of window id wid\n\
                 if probe is not \"rusty-teams-ready\" then error \"JavaScript unavailable\"\n\
             on error\n\
                 if (exists window id wid) and (count of tabs of window id wid) is 1 then\n\
                     if (URL of tab 1 of window id wid) is {marker} then close window id wid\n\
                 end if\n\
                 error \"Safari JavaScript unavailable\"\n\
             end try\n\
             if (URL of tab 1 of window id wid) is not {marker} then error \"Window changed\"\n\
             return wid\nend tell",
            marker = apple_string(&marker)
        );
        let wid: i64 = applescript(script)
            .await?
            .parse()
            .map_err(|_| automation_error())?;
        let process_id = safari_pid().await?.ok_or_else(automation_error)?;
        // The marker is checked again after recording the process identity, before navigating.
        applescript(format!(
            "tell application \"Safari\"\n{}if (URL of tab 1 of window id {wid}) is not {} then error \"Window changed\"\nset URL of tab 1 of window id {wid} to {}\nend tell",
            single_tab_guard(wid), apple_string(&marker), apple_string(url)
        )).await?;
        if safari_pid().await? != Some(process_id) {
            return Err(automation_error());
        }
        self.windows.lock().await.insert(
            format!("safari-{wid}"),
            Window {
                id: wid,
                safari_pid: process_id,
            },
        );
        Ok(())
    }

    pub async fn launch(&self, urls: Vec<String>) -> Result<(), BrowserError> {
        for url in urls {
            self.open_tab(&url).await?;
        }
        Ok(())
    }

    pub async fn tabs(&self) -> Result<Vec<Tab>, BrowserError> {
        let windows = self.windows.lock().await.clone();
        let mut tabs = Vec::new();
        if windows.is_empty() {
            return Ok(Vec::new());
        }
        let pid = safari_pid().await?;
        for (id, window) in windows {
            if pid != Some(window.safari_pid) {
                self.windows.lock().await.remove(&id);
                continue;
            }
            let url = self.tab_url(window.id).await?;
            if url == "__RUSTY_WINDOW_GONE__" {
                self.windows.lock().await.remove(&id);
                continue;
            }
            tabs.push(tab_from_url(id, &url));
        }
        Ok(tabs)
    }

    pub async fn navigate(&self, id: &str, url: &str) -> Result<(), BrowserError> {
        if !permitted_window_url(url) {
            return Err(automation_error());
        }
        let wid = self.window_id(id).await?;
        let current = self.tab_url(wid).await?;
        if !permitted_window_url(&current) {
            return Err(automation_error());
        }
        applescript(format!(
            "tell application \"Safari\"\n{}if (URL of tab 1 of window id {wid}) is not {} then error \"Window changed\"\nset URL of tab 1 of window id {wid} to {}\nend tell",
            single_tab_guard(wid), apple_string(&current), apple_string(url)
        )).await.map(drop)
    }

    pub async fn close_tab(&self, id: &str) -> Result<(), BrowserError> {
        let wid = self.window_id(id).await?;
        // Never close a window that the user has repurposed for another site.
        let current = self.tab_url(wid).await?;
        if permitted_window_url(&current) {
            applescript(format!(
                "tell application \"Safari\"\n{}if (URL of tab 1 of window id {wid}) is not {} then error \"Window changed\"\nclose window id {wid}\nend tell",
                single_tab_guard(wid), apple_string(&current)
            )).await?;
        }
        self.windows.lock().await.remove(id);
        Ok(())
    }

    pub async fn close(&self) -> Result<(), BrowserError> {
        let ids: Vec<_> = self.windows.lock().await.keys().cloned().collect();
        for id in ids {
            let _ = self.close_tab(&id).await;
            self.windows.lock().await.remove(&id);
        }
        Ok(())
    }

    /// Safari's do JavaScript returns synchronously. Store the result of a Promise in the
    /// page and collect it in a second Apple Event. The origin is checked in the page too.
    pub async fn evaluate(&self, id: &str, expression: &str) -> Result<Value, BrowserError> {
        let wid = self.window_id(id).await?;
        let url = self.tab_url(wid).await?;
        if !trusted_app_url(&url) {
            return Err(automation_error());
        }
        let origin = url::Url::parse(&url)
            .map_err(|_| automation_error())?
            .origin()
            .ascii_serialization();
        let key = format!("__rustyTeamsEval{}", unique_id());
        let script = format!(
            "(() => {{ if (location.origin !== {origin}) return 'wrong-origin'; \
             const key = {key}; globalThis[key] = null; \
             setTimeout(() => {{ delete globalThis[key]; }}, 600000); \
             const expire = () => setTimeout(() => {{ delete globalThis[key]; }}, 10000); \
             Promise.resolve().then(() => (\n{expression}\n)).then(\
             value => {{ if (!(key in globalThis)) return; expire(); try {{ globalThis[key] = JSON.stringify({{ok:true,value:value ?? null}}); }} \
             catch (_) {{ globalThis[key] = '{{\"ok\":false}}'; }} }}, \
             () => {{ if (key in globalThis) {{ expire(); globalThis[key] = '{{\"ok\":false}}'; }} }}); return 'started'; }})()",
            origin = json!(origin),
            key = json!(key),
            expression = expression.trim().trim_end_matches(';')
        );
        let poll = format!(
            "(() => {{ if (location.origin !== {}) return 'wrong-origin'; \
             const key = {}; const value = globalThis[key]; \
             if (value == null) return 'pending'; delete globalThis[key]; return value; }})()",
            json!(origin),
            json!(key)
        );
        let source = format!(
            "tell application \"Safari\"\n{}\
             set started to do JavaScript {} in tab 1 of window id {wid}\n\
             if started is not \"started\" then error \"Origin changed\"\n\
             repeat 6000 times\n\
             set answer to do JavaScript {} in tab 1 of window id {wid}\n\
             if answer is not \"pending\" then return answer\n\
             delay 0.1\n\
             end repeat\nerror \"Evaluation timed out\"\nend tell",
            single_tab_guard(wid),
            apple_string(&script),
            apple_string(&poll)
        );
        let answer = applescript_within(source, Duration::from_secs(605)).await?;
        let answer: Value = serde_json::from_str(&answer).map_err(|_| automation_error())?;
        if answer["ok"] != true {
            return Err(BrowserError::Cdp("Safari page script failed".into()));
        }
        Ok(answer.get("value").cloned().unwrap_or(Value::Null))
    }
}

fn unique_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos() as u64);
    time ^ (u64::from(std::process::id()) << 32) ^ NEXT.fetch_add(1, Ordering::Relaxed)
}

pub struct SafariTransport {
    safari: Safari,
}

impl SafariTransport {
    pub fn new(safari: Safari) -> Self {
        Self { safari }
    }

    async fn app_tab(&self, app: App) -> session::Result<Option<Tab>> {
        let browser_app = match app {
            App::Teams => BrowserApp::Teams,
            App::Personal => BrowserApp::Personal,
        };
        Ok(self
            .safari
            .tabs()
            .await
            .map_err(protocol)?
            .into_iter()
            .find(|tab| tab.app == Some(browser_app)))
    }
}

fn protocol(error: BrowserError) -> Error {
    Error::Cdp(error.to_string())
}

impl Transport for SafariTransport {
    fn supports_cdp(&self) -> bool {
        false
    }

    fn check(&self) -> BoxFuture<'_, session::Result<()>> {
        Box::pin(async move {
            let tabs = self.safari.tabs().await.map_err(protocol)?;
            if tabs.is_empty() {
                return Err(Error::NoBrowser {
                    endpoint: "Safari".into(),
                    reason: "no app-owned Safari window".into(),
                });
            }
            if let Some(tab) = tabs.iter().find(|tab| tab.app.is_some()) {
                self.safari.evaluate(&tab.id, "1").await.map_err(protocol)?;
            }
            Ok(())
        })
    }

    fn open(
        &self,
        app: App,
        with_events: bool,
    ) -> BoxFuture<'_, session::Result<Option<OpenedTab>>> {
        Box::pin(async move {
            let Some(tab) = self.app_tab(app).await? else {
                return Ok(None);
            };
            let channel = TabChannel::new(with_events);
            tokio::spawn(serve(
                self.safari.clone(),
                tab.id,
                channel.commands,
                channel.event_sink,
            ));
            Ok(Some((channel.control, channel.events)))
        })
    }

    fn wake(&self, app: App) -> BoxFuture<'_, session::Result<()>> {
        Box::pin(async move {
            if let Some(tab) = self.app_tab(app).await? {
                let wid = self.safari.window_id(&tab.id).await.map_err(protocol)?;
                let url = self.safari.tab_url(wid).await.map_err(protocol)?;
                let destination = if app.is_park_url(&url) {
                    app.start_url_like(&url)
                } else {
                    &url
                };
                self.safari
                    .navigate(&tab.id, destination)
                    .await
                    .map_err(protocol)?;
            }
            Ok(())
        })
    }

    fn diagnose(&self) -> BoxFuture<'_, session::Result<Diagnosis>> {
        Box::pin(async move {
            let tabs = self.safari.tabs().await.map_err(protocol)?;
            Ok(Diagnosis {
                login_pending: tabs.iter().any(|tab| tab.login),
                app_tab_open: tabs.iter().any(|tab| tab.app.is_some()),
            })
        })
    }
}

/// Safari cannot install a document-start script through Apple Events. Reinstall the
/// bindings and scripts after navigation by polling our own tab, and emit the same
/// events that the session and realtime layers consume from the other transports.
struct ChannelState {
    marker: String,
    queue: String,
    bindings: HashSet<String>,
    scripts: HashMap<String, String>,
}

impl ChannelState {
    fn new() -> Self {
        let id = unique_id();
        Self {
            marker: format!("__rustyTeamsDocument{id}"),
            queue: format!("__rustyTeamsEvents{id}"),
            bindings: HashSet::new(),
            scripts: HashMap::new(),
        }
    }

    fn binding(&self, name: &str) -> String {
        format!(
            "globalThis[{queue}] ||= []; globalThis[{name}] = payload => {{ \
             const q = globalThis[{queue}]; if (q.length < 4096) q.push([{name}, String(payload)]); }};",
            queue = json!(self.queue),
            name = json!(name)
        )
    }

    fn poll_script(&self) -> String {
        format!(
            "(() => {{ const marker = {marker}; const queue = {queue}; \
             return {{document:globalThis[marker] || null, events:(globalThis[queue] || []).splice(0)}}; }})()",
            marker = json!(self.marker),
            queue = json!(self.queue)
        )
    }

    /// The full worker is sent only when a new document needs it.
    fn install_script(&self) -> String {
        let mut install = String::new();
        for name in &self.bindings {
            install.push_str(&self.binding(name));
            install.push('\n');
        }
        for source in self.scripts.values() {
            install.push_str(source);
            install.push_str("\n;\n");
        }
        format!(
            "(() => {{ const marker = {marker}; if (!globalThis[marker]) {{ \
             {install} globalThis[marker] = Math.random().toString(36); }} return true; }})()",
            marker = json!(self.marker)
        )
    }
}

async fn serve(
    safari: Safari,
    tab: String,
    mut commands: mpsc::UnboundedReceiver<TabCommand>,
    sink: Option<mpsc::UnboundedSender<TabEvent>>,
) {
    let mut state = ChannelState::new();
    let mut poll = tokio::time::interval(POLL_INTERVAL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut document = None;
    let mut commands_open = true;
    loop {
        tokio::select! {
            command = commands.recv(), if commands_open => match command {
                Some(mut command) => {
                    if command.method == "Runtime.evaluate" {
                        let (safari, tab) = (safari.clone(), tab.clone());
                        tokio::spawn(async move {
                            if !command.begin_dispatch() {
                                return;
                            }
                            let expression = command.params["expression"].as_str().unwrap_or_default().to_owned();
                            tokio::select! {
                                _ = command.cancelled() => {}
                                result = safari.evaluate(&tab, &expression) => {
                                    command.respond(result.map(|value| json!({"result":{"value":value}})).map_err(protocol));
                                }
                            }
                        });
                        continue;
                    }
                    if !command.begin_dispatch() {
                        continue;
                    }
                    let result = translate(&safari, &tab, &mut state, &command.method, &command.params).await;
                    command.respond(result);
                }
                None if sink.is_none() => break,
                None => commands_open = false,
            },
            _ = poll.tick(), if sink.is_some() && (!state.bindings.is_empty() || !state.scripts.is_empty()) => {
                let Some(sink) = &sink else { break };
                if sink.is_closed() { break; }
                let Ok(mut value) = safari.evaluate(&tab, &state.poll_script()).await else { continue };
                if value["document"].is_null() {
                    if safari.evaluate(&tab, &state.install_script()).await.is_err() { continue; }
                    let Ok(installed) = safari.evaluate(&tab, &state.poll_script()).await else { continue };
                    value = installed;
                }
                let next = value["document"].as_str().map(str::to_owned);
                if document.is_some() && next != document {
                    let _ = sink.send(TabEvent { method: "Page.frameNavigated".into(), params: json!({"frame":{"id":tab}}) });
                }
                document = next;
                for event in value["events"].as_array().into_iter().flatten() {
                    let Some(name) = event[0].as_str().filter(|name| state.bindings.contains(*name)) else { continue };
                    let Some(payload) = event[1].as_str() else { continue };
                    if sink.send(TabEvent {
                        method: "Runtime.bindingCalled".into(),
                        params: json!({"name":name,"payload":payload}),
                    }).is_err() { return; }
                }
            },
            _ = sink_closed(&sink) => break,
        }
    }
}

async fn sink_closed(sink: &Option<mpsc::UnboundedSender<TabEvent>>) {
    match sink {
        Some(sink) => sink.closed().await,
        None => std::future::pending().await,
    }
}

async fn translate(
    safari: &Safari,
    tab: &str,
    state: &mut ChannelState,
    method: &str,
    params: &Value,
) -> session::Result<Value> {
    let text = |key: &str| params[key].as_str().unwrap_or_default();
    match method {
        "Runtime.enable" | "Runtime.disable" | "Page.enable" | "Page.disable" => Ok(json!({})),
        "Runtime.evaluate" => match safari.evaluate(tab, text("expression")).await {
            Ok(value) => Ok(json!({"result":{"value":value}})),
            Err(error) => Err(protocol(error)),
        },
        "Runtime.addBinding" => {
            let name = text("name").to_owned();
            let source = format!("(() => {{ {} return true; }})()", state.binding(&name));
            safari.evaluate(tab, &source).await.map_err(protocol)?;
            state.bindings.insert(name);
            Ok(json!({}))
        }
        "Page.addScriptToEvaluateOnNewDocument" => {
            let id = unique_id().to_string();
            state.scripts.insert(id.clone(), text("source").to_owned());
            Ok(json!({"identifier":id}))
        }
        "Page.removeScriptToEvaluateOnNewDocument" => {
            state.scripts.remove(text("identifier"));
            Ok(json!({}))
        }
        "Page.navigate" => safari
            .navigate(tab, text("url"))
            .await
            .map(|_| json!({}))
            .map_err(protocol),
        "Page.reload" => {
            let wid = safari.window_id(tab).await.map_err(protocol)?;
            let url = safari.tab_url(wid).await.map_err(protocol)?;
            safari
                .navigate(tab, &url)
                .await
                .map(|_| json!({}))
                .map_err(protocol)
        }
        other => Err(Error::Cdp(format!("{other} is not available in Safari"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_strings_escape_quotes_and_backslashes() {
        assert_eq!(apple_string("a\\b\"c"), "\"a\\\\b\\\"c\"");
    }

    #[test]
    fn refuses_lookalike_origins() {
        assert!(trusted_app_url("https://teams.cloud.microsoft/"));
        assert!(trusted_app_url("https://teams.cloud.microsoft.mcas.ms/"));
        assert!(!trusted_app_url(
            "https://teams.cloud.microsoft.evil.example/"
        ));
        assert!(!trusted_app_url("http://teams.cloud.microsoft/"));
        assert!(!trusted_app_url("https://teams.cloud.microsoft:8443/"));
        assert!(!trusted_app_url("https://user@teams.cloud.microsoft/"));
        assert!(!permitted_window_url("https://example.com/"));
    }

    #[test]
    fn poll_installs_bindings_before_scripts_and_drains_events() {
        let mut state = ChannelState::new();
        state.bindings.insert("myBinding".into());
        state.scripts.insert("1".into(), "myWorker()".into());
        let script = state.install_script();
        assert!(script.find("myBinding").unwrap() < script.find("myWorker()").unwrap());
        assert!(state.poll_script().contains(".splice(0)"));
        assert!(!state.poll_script().contains("myWorker()"));
    }
}
