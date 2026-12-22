use std::path::PathBuf;

use tokio::sync::mpsc::UnboundedReceiver;

use crate::embed::{EmbedEvent, EmbedNavigationPolicy, EmbedSpec};
use crate::{EmbedBounds, EmbedHost, MainEmbed};

const MESSENGER_URL: &str = "https://www.messenger.com/";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MessengerViewStatus {
    Open,
    Closed,
    Failed,
    UnsupportedRuntime,
}

struct ActiveEmbed {
    embed: MainEmbed,
    events: UnboundedReceiver<EmbedEvent>,
}

pub struct MessengerView {
    host: EmbedHost,
    embed: Option<ActiveEmbed>,
    unsupported_runtime: bool,
}

impl MessengerView {
    pub fn new(profile_dir: PathBuf) -> Self {
        Self {
            host: EmbedHost::new(profile_dir, false),
            embed: None,
            unsupported_runtime: false,
        }
    }

    pub fn status(&mut self) -> MessengerViewStatus {
        if self.unsupported_runtime {
            return MessengerViewStatus::UnsupportedRuntime;
        }
        let Some(active) = self.embed.as_mut() else {
            return MessengerViewStatus::Closed;
        };
        let (failed, unsupported_runtime) = {
            let mut failed = false;
            let mut unsupported_runtime = false;
            while let Ok(event) = active.events.try_recv() {
                match event {
                    EmbedEvent::Closed => failed = true,
                    EmbedEvent::UnsupportedRuntime => unsupported_runtime = true,
                    _ => {}
                }
            }
            (failed, unsupported_runtime)
        };
        if unsupported_runtime {
            self.unsupported_runtime = true;
            self.close();
            return MessengerViewStatus::UnsupportedRuntime;
        }
        if failed {
            self.close();
            MessengerViewStatus::Failed
        } else {
            MessengerViewStatus::Open
        }
    }

    pub fn open(&mut self, parent: isize) -> bool {
        match self.status() {
            MessengerViewStatus::Open => return true,
            MessengerViewStatus::UnsupportedRuntime => return false,
            MessengerViewStatus::Closed | MessengerViewStatus::Failed => {}
        }
        let Some((embed, events)) = self.host.open(EmbedSpec {
            parent,
            url: MESSENGER_URL.to_owned(),
            background: 0xffffff,
            navigation_policy: EmbedNavigationPolicy::Messenger,
        }) else {
            return false;
        };
        self.embed = Some(ActiveEmbed { embed, events });
        true
    }

    pub fn place(&self, bounds: EmbedBounds, visible: bool) {
        if let Some(active) = &self.embed {
            active.embed.place(bounds, visible);
        }
    }

    pub fn restore_parent_focus(&self) {
        if let Some(active) = &self.embed {
            active.embed.restore_parent_focus();
        }
    }

    pub fn close(&mut self) {
        if let Some(active) = self.embed.take() {
            active.embed.close();
        }
    }
}

impl Drop for MessengerView {
    fn drop(&mut self) {
        self.close();
    }
}
