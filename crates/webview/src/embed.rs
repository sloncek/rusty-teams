use session::trusted_url::{MESSENGER_HOSTS, MICROSOFT_HOSTS, is_trusted_https_url};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedNavigationPolicy {
    Microsoft,
    Messenger,
}

impl EmbedNavigationPolicy {
    pub(crate) fn allows(self, url: &str) -> bool {
        let hosts: &[session::trusted_url::HostRule] = match self {
            Self::Microsoft => &MICROSOFT_HOSTS,
            Self::Messenger => &MESSENGER_HOSTS,
        };
        is_trusted_https_url(url, hosts)
    }
}

#[derive(Debug, Clone)]
pub struct EmbedSpec {
    pub parent: isize,
    pub url: String,
    pub background: u32,
    pub navigation_policy: EmbedNavigationPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmbedEvent {
    Navigated(String),
    NewWindow(String),
    Loaded,
    Closed,
    UnsupportedRuntime,
}

#[cfg(test)]
mod tests {
    use super::EmbedNavigationPolicy;

    #[test]
    fn messenger_policy_is_separate_from_microsoft_hosts() {
        assert!(EmbedNavigationPolicy::Messenger.allows("https://www.messenger.com/"));
        assert!(!EmbedNavigationPolicy::Messenger.allows("https://teams.microsoft.com/"));
        assert!(EmbedNavigationPolicy::Microsoft.allows("https://teams.microsoft.com/"));
        assert!(!EmbedNavigationPolicy::Microsoft.allows("https://www.messenger.com/"));
    }

    #[test]
    fn messenger_documents_require_plain_https_on_allowlisted_hosts() {
        let policy = EmbedNavigationPolicy::Messenger;
        assert!(policy.allows("https://accountscenter.facebook.com/"));
        for url in [
            "http://www.messenger.com/",
            "https://www.messenger.com:8443/",
            "https://user@www.facebook.com/",
            "https://example.org/",
            "about:blank",
        ] {
            assert!(!policy.allows(url), "{url}");
        }
    }
}
