//! Check the account in Safari's shared profile before handing a tab to the app.
use std::sync::Arc;

use session::{App, BoxFuture, Diagnosis, Error, Method, OpenedTab, Result, Scope, Transport};
use tokio::sync::Mutex;

use super::{META_USER_ID, TypedEmail};

pub(crate) struct SafariIdentity {
    inner: Arc<dyn Transport>,
    store: Arc<store::Store>,
    typed_email: Arc<TypedEmail>,
    /// Serialize checks and remember the first identity before the store records it.
    identity: Mutex<Option<String>>,
}

impl SafariIdentity {
    pub(crate) fn new(
        inner: Arc<dyn Transport>,
        store: Arc<store::Store>,
        typed_email: Arc<TypedEmail>,
    ) -> Self {
        Self {
            inner,
            store,
            typed_email,
            identity: Mutex::new(None),
        }
    }

    async fn verify(&self) -> Result<()> {
        let mut identity = self.identity.lock().await;
        let cached = self
            .store
            .meta(META_USER_ID)
            .map_err(|_| identity_error())?
            .filter(|id| !id.is_empty());
        let config = session::SessionConfig::default();
        // This temporary session uses the underlying transport directly. It performs only
        // a read of /me and never exposes its connection to the application.
        let session = session::Session::with_transport(self.inner.clone(), config).await?;
        let response = session
            .request(
                Method::Get,
                "https://graph.microsoft.com/v1.0/me?$select=id,mail,userPrincipalName",
                &Scope::graph("User.ReadBasic.All"),
                None,
            )
            .await;
        session.close().await;
        let body = response?.body;
        let actual = body["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(identity_error)?;
        if !matches_identity(
            &body,
            cached.as_deref(),
            identity.as_deref(),
            self.typed_email.get().as_deref(),
        ) {
            return Err(identity_error());
        }
        *identity = Some(actual.to_owned());
        self.inner.login_verified();
        Ok(())
    }
}

fn identity_error() -> Error {
    Error::LoginRequired(
        "The signed-in Microsoft account differs from the intended account or could not be verified. Sign in with the intended account.".into(),
    )
}

impl Transport for SafariIdentity {
    fn login_verified(&self) {
        self.inner.login_verified();
    }
    fn supports_cdp(&self) -> bool {
        false
    }

    fn supports_cookie_storage(&self) -> bool {
        self.inner.supports_cookie_storage()
    }

    fn hold(&self, app: App, held: bool) {
        self.inner.hold(app, held);
    }

    fn check(&self) -> BoxFuture<'_, Result<()>> {
        self.inner.check()
    }

    fn open(&self, app: App, with_events: bool) -> BoxFuture<'_, Result<Option<OpenedTab>>> {
        Box::pin(async move {
            self.verify().await?;
            self.inner.open(app, with_events).await
        })
    }

    fn wake(&self, app: App) -> BoxFuture<'_, Result<()>> {
        self.inner.wake(app)
    }

    fn diagnose(&self) -> BoxFuture<'_, Result<Diagnosis>> {
        self.inner.diagnose()
    }
}

fn matches_identity(
    body: &serde_json::Value,
    cached: Option<&str>,
    previous: Option<&str>,
    email: Option<&str>,
) -> bool {
    let Some(actual) = body["id"].as_str().filter(|id| !id.is_empty()) else {
        return false;
    };
    if cached.is_some_and(|expected| actual != expected)
        || previous.is_some_and(|expected| actual != expected)
    {
        return false;
    }
    email.is_none_or(|email| {
        ["mail", "userPrincipalName"].iter().any(|key| {
            body[key]
                .as_str()
                .is_some_and(|value| value.eq_ignore_ascii_case(email))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn checks_cached_id_and_typed_email() {
        let me = json!({"id": "id-1", "mail": "Ada@example.com", "userPrincipalName": "ada@tenant.example"});
        assert!(matches_identity(
            &me,
            Some("id-1"),
            None,
            Some("ada@example.com")
        ));
        assert!(!matches_identity(&me, Some("id-2"), None, None));
        assert!(!matches_identity(&me, None, Some("id-2"), None));
        assert!(!matches_identity(
            &me,
            Some("id-1"),
            None,
            Some("other@example.com")
        ));
        assert!(!matches_identity(&json!({}), None, None, None));
    }
}
