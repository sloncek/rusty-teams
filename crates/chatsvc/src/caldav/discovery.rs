use reqwest::Url;

use crate::error::{Error, Result};

use super::client::CalDavClient;
use super::xml::{parse_multistatus, propfind_body};

#[derive(Debug, Clone)]
pub struct DiscoverResult {
    pub principal: String,
    pub home_set: String,
    pub user_addresses: Vec<String>,
    pub schedule_outbox: Option<String>,
}

pub async fn discover(client: &CalDavClient, start_url: &str) -> Result<DiscoverResult> {
    let well_known = join_well_known(start_url)?;
    let principal_href = match current_user_principal(client, &well_known).await {
        Ok(href) => href,
        Err(_) => current_user_principal(client, start_url).await?,
    };
    let principal = resolve_url(start_url, &principal_href)?;
    let home_href = calendar_home_set(client, &principal).await?;
    let home_set = resolve_url(&principal, &home_href)?;
    let (user_addresses, schedule_outbox) = user_scheduling(client, &principal).await?;
    Ok(DiscoverResult {
        principal,
        home_set,
        user_addresses,
        schedule_outbox,
    })
}

fn join_well_known(url: &str) -> Result<String> {
    let parsed = Url::parse(url).map_err(|e| Error::UnexpectedAnswer(e.to_string()))?;
    let mut base = parsed.clone();
    base.set_path("/.well-known/caldav");
    base.set_query(None);
    base.set_fragment(None);
    Ok(base.to_string())
}

async fn current_user_principal(client: &CalDavClient, url: &str) -> Result<String> {
    let body = propfind_body(&["<d:current-user-principal/>"]);
    let xml = client.propfind(url, "0", &body).await?;
    parse_multistatus(&xml)
        .into_iter()
        .find_map(|r| r.current_user_principal)
        .ok_or_else(|| Error::UnexpectedAnswer("CalDAV current-user-principal missing".into()))
}

async fn calendar_home_set(client: &CalDavClient, principal: &str) -> Result<String> {
    let body = propfind_body(&["<c:calendar-home-set/>"]);
    let xml = client.propfind(principal, "0", &body).await?;
    parse_multistatus(&xml)
        .into_iter()
        .find_map(|r| r.calendar_home_set)
        .ok_or_else(|| Error::UnexpectedAnswer("CalDAV calendar-home-set missing".into()))
}

async fn user_scheduling(
    client: &CalDavClient,
    principal: &str,
) -> Result<(Vec<String>, Option<String>)> {
    let body = propfind_body(&["<c:calendar-user-address-set/>", "<c:schedule-outbox-URL/>"]);
    let xml = client.propfind(principal, "0", &body).await?;
    let mut addresses = Vec::new();
    let mut outbox = None;
    for response in parse_multistatus(&xml) {
        addresses.extend(response.calendar_user_addresses);
        if outbox.is_none() {
            outbox = response.schedule_outbox;
        }
    }
    Ok((addresses, outbox))
}

/// Resolves a server's `<d:href>` without trusting arbitrary sibling hosts.
pub fn resolve_url(base: &str, href: &str) -> Result<String> {
    let base = Url::parse(base).map_err(|e| Error::UnexpectedAnswer(e.to_string()))?;
    let resolved = base
        .join(href)
        .map_err(|e| Error::UnexpectedAnswer(e.to_string()))?;
    if !allows_credentials(&base, &resolved) {
        return Err(Error::UnexpectedAnswer(
            "CalDAV refused a link outside its server origin".into(),
        ));
    }
    Ok(resolved.to_string())
}

pub(super) fn allows_credentials(configured: &Url, target: &Url) -> bool {
    let supported = |url: &Url| {
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    };
    if !supported(configured) || !supported(target) {
        return false;
    }
    configured.origin() == target.origin()
        || (icloud_caldav_endpoint(configured) && icloud_caldav_endpoint(target))
}

// iCloud discovery can return a numbered CalDAV shard instead of the configured endpoint.
fn icloud_caldav_endpoint(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.host_str().is_some_and(|host| {
            host == "caldav.icloud.com"
                || host
                    .strip_prefix('p')
                    .and_then(|host| host.strip_suffix("-caldav.icloud.com"))
                    .is_some_and(|id| {
                        !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
                    })
        })
}

#[cfg(test)]
mod resolve_tests {
    use super::resolve_url;

    #[test]
    fn hrefs_stay_on_the_original_origin_or_an_icloud_calendar_shard() {
        let base = "https://caldav.icloud.com/dav/";
        assert_eq!(
            resolve_url(base, "/123/principal/").unwrap(),
            "https://caldav.icloud.com/123/principal/"
        );
        assert_eq!(
            resolve_url(base, "https://p52-caldav.icloud.com/123/calendars/").unwrap(),
            "https://p52-caldav.icloud.com/123/calendars/"
        );
        for foreign in [
            "http://other.example/calendar",
            "//other.example/calendar",
            "https://other.example/calendar",
            "http://caldav.icloud.com/dav/",
            "https://caldav.icloud.com:8443/dav/",
            "https://p52-caldav.icloud.com:8443/dav/",
            "https://www.icloud.com/dav/",
            "https://p52-caldav.icloud.com.example/dav/",
            "https://guest@caldav.icloud.com/dav/",
            "file:///tmp/calendar",
        ] {
            assert!(resolve_url(base, foreign).is_err(), "{foreign}");
        }
        assert!(resolve_url("https://dav.example.co.uk/", "https://calendar.co.uk/").is_err());
        assert!(
            resolve_url(
                "https://calendar.one.example/",
                "https://calendar.two.example/"
            )
            .is_err()
        );
    }
}
