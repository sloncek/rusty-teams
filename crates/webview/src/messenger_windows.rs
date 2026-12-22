use std::path::PathBuf;

use crate::embed::{EmbedEvent, EmbedNavigationPolicy, EmbedSpec};
use crate::{EmbedBounds, EmbedHost, MainEmbed};

const MESSENGER_URL: &str = "https://www.messenger.com/";

pub enum MessengerViewFailure {
    Failed,
    UnsupportedRuntime,
}

pub struct MessengerView {
    host: EmbedHost,
    embed: Option<MainEmbed>,
}

impl MessengerView {
    pub fn new(profile_dir: PathBuf) -> Self {
        Self {
            host: EmbedHost::new(profile_dir, false),
            embed: None,
        }
    }

    /// The caller waits for failure until this specific embed is explicitly closed.
    pub fn open(
        &mut self,
        parent: isize,
    ) -> Option<impl Future<Output = MessengerViewFailure> + use<>> {
        let (embed, mut events) = self.host.open(EmbedSpec {
            parent,
            url: MESSENGER_URL.to_owned(),
            background: 0xffffff,
            navigation_policy: EmbedNavigationPolicy::Messenger,
        })?;
        self.embed = Some(embed);
        Some(async move {
            while let Some(event) = events.recv().await {
                match event {
                    EmbedEvent::Closed => break,
                    EmbedEvent::UnsupportedRuntime => {
                        return MessengerViewFailure::UnsupportedRuntime;
                    }
                    _ => {}
                }
            }
            MessengerViewFailure::Failed
        })
    }

    pub fn place(&self, bounds: EmbedBounds, visible: bool) {
        if let Some(embed) = &self.embed {
            embed.place(bounds, visible);
        }
    }

    pub fn restore_parent_focus(&self) {
        if let Some(embed) = &self.embed {
            embed.restore_parent_focus();
        }
    }

    pub fn close(&mut self) {
        if let Some(embed) = self.embed.take() {
            embed.close();
        }
    }
}

impl Drop for MessengerView {
    fn drop(&mut self) {
        self.close();
    }
}
