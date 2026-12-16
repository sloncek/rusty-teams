use quick_xml::Reader;
use quick_xml::events::Event;

#[derive(Debug, Clone, Default)]
pub struct PropfindResponse {
    pub href: String,
    pub displayname: Option<String>,
    pub calendar_color: Option<String>,
    pub resource_type_calendar: bool,
    pub supports_vevent: bool,
    pub writable: bool,
    pub current_user_principal: Option<String>,
    pub calendar_home_set: Option<String>,
    pub calendar_user_addresses: Vec<String>,
    pub schedule_outbox: Option<String>,
    pub getctag: Option<String>,
}

#[derive(Default)]
struct XmlText {
    value: String,
    invalid: bool,
    cdata: String,
    has_cdata: bool,
}

impl XmlText {
    fn push_text(&mut self, text: &quick_xml::events::BytesText<'_>) {
        match text.decode() {
            Ok(value) => self.value.push_str(&value),
            Err(_) => self.invalid = true,
        }
    }

    fn push_reference(&mut self, reference: &quick_xml::events::BytesRef<'_>) {
        match reference.resolve_char_ref() {
            Ok(Some(character)) => self.value.push(character),
            Ok(None) => match reference
                .decode()
                .ok()
                .and_then(|name| quick_xml::escape::resolve_predefined_entity(&name))
            {
                Some(entity) => self.value.push_str(entity),
                None => self.invalid = true,
            },
            Err(_) => self.invalid = true,
        }
    }

    fn push_cdata(&mut self, text: &quick_xml::events::BytesCData<'_>) {
        if self.has_cdata {
            self.cdata.push_str(&self.value);
        } else {
            self.cdata.push_str(self.value.trim_start());
        }
        self.has_cdata = true;
        self.value.clear();
        match text.decode() {
            Ok(value) => self.cdata.push_str(&value),
            Err(_) => self.invalid = true,
        }
    }

    fn take(&mut self) -> Option<String> {
        let text = std::mem::take(self);
        if text.invalid {
            None
        } else {
            let mut value = text.cdata;
            if text.has_cdata {
                value.push_str(text.value.trim_end());
            } else {
                value.push_str(text.value.trim());
            }
            Some(value)
        }
    }
}

pub fn parse_multistatus(xml: &str) -> Vec<PropfindResponse> {
    let mut reader = Reader::from_str(xml);
    let mut responses = Vec::new();
    let mut current = PropfindResponse::default();
    let mut in_response = false;
    let mut buf = Vec::new();
    let mut path: Vec<String> = Vec::new();
    let mut text = XmlText::default();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                text = XmlText::default();
                let local = local_name(&e.name().as_ref());
                path.push(local.clone());
                if local == "response" {
                    in_response = true;
                    current = PropfindResponse::default();
                }
                if local == "calendar" && path.iter().any(|p| p == "resourcetype") {
                    current.resource_type_calendar = true;
                }
                if local == "comp" {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == "name"
                            && attr
                                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .map(|v| v.eq_ignore_ascii_case("VEVENT"))
                                .unwrap_or(false)
                        {
                            current.supports_vevent = true;
                        }
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                text = XmlText::default();
                let local = local_name(&e.name().as_ref());
                if local == "calendar" && path.iter().any(|p| p == "resourcetype") {
                    current.resource_type_calendar = true;
                }
                if local == "comp" {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == "name"
                            && attr
                                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .map(|v| v.eq_ignore_ascii_case("VEVENT"))
                                .unwrap_or(false)
                        {
                            current.supports_vevent = true;
                        }
                    }
                }
                if local == "write" || local == "write-content" || local == "all" {
                    if path.iter().any(|p| p == "current-user-privilege-set") {
                        current.writable = true;
                    }
                }
            }
            Ok(Event::Text(t)) => text.push_text(&t),
            Ok(Event::GeneralRef(reference)) => text.push_reference(&reference),
            Ok(Event::CData(t)) => text.push_cdata(&t),
            Ok(Event::End(e)) => {
                let local = local_name(&e.name().as_ref());
                if in_response {
                    if let Some(value) = text.take().filter(|value| !value.is_empty()) {
                        match local.as_str() {
                            "href" => {
                                if path.iter().any(|p| p == "current-user-principal") {
                                    current.current_user_principal = Some(value);
                                } else if path.iter().any(|p| p == "calendar-home-set") {
                                    current.calendar_home_set = Some(value);
                                } else if path.iter().any(|p| p == "calendar-user-address-set") {
                                    current.calendar_user_addresses.push(value);
                                } else if path.iter().any(|p| p == "schedule-outbox-url") {
                                    current.schedule_outbox = Some(value);
                                } else if current.href.is_empty() {
                                    current.href = value;
                                }
                            }
                            "displayname" => current.displayname = Some(value),
                            "calendar-color" | "color" => current.calendar_color = Some(value),
                            "getctag" | "getetag" => {
                                current.getctag = Some(value.trim_matches('"').to_owned())
                            }
                            _ => {}
                        }
                    }
                } else {
                    text = XmlText::default();
                }
                if local == "response" && in_response {
                    responses.push(std::mem::take(&mut current));
                    in_response = false;
                }
                path.pop();
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    responses
}

pub fn parse_calendar_query(xml: &str) -> Vec<(String, Option<String>, String)> {
    let mut reader = Reader::from_str(xml);
    let mut out = Vec::new();
    let mut href = String::new();
    let mut etag = None;
    let mut data = String::new();
    let mut in_response = false;
    let mut path: Vec<String> = Vec::new();
    let mut buf = Vec::new();
    let mut text = XmlText::default();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                text = XmlText::default();
                let local = local_name(&e.name().as_ref());
                path.push(local.clone());
                if local == "response" {
                    in_response = true;
                    href.clear();
                    etag = None;
                    data.clear();
                }
            }
            Ok(Event::Empty(_)) => text = XmlText::default(),
            Ok(Event::Text(t)) => text.push_text(&t),
            Ok(Event::GeneralRef(reference)) => text.push_reference(&reference),
            Ok(Event::CData(t)) => text.push_cdata(&t),
            Ok(Event::End(e)) => {
                let local = local_name(&e.name().as_ref());
                if let Some(value) = text.take().filter(|value| !value.is_empty()) {
                    if in_response {
                        match local.as_str() {
                            "href" if href.is_empty() => href = value,
                            "getetag" => etag = Some(value.trim_matches('"').to_owned()),
                            "calendar-data" => data.push_str(&value),
                            _ => {}
                        }
                    }
                }
                if local == "response" && in_response {
                    if !data.is_empty() {
                        out.push((href.clone(), etag.clone(), data.clone()));
                    }
                    in_response = false;
                }
                path.pop();
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn local_name(name: &[u8]) -> String {
    let full = String::from_utf8_lossy(name);
    let after_ns = full.rsplit('}').next().unwrap_or(&full);
    after_ns
        .rsplit(':')
        .next()
        .unwrap_or(after_ns)
        .to_ascii_lowercase()
}

pub fn propfind_body(props: &[&str]) -> String {
    let mut body = String::from(
        r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/" xmlns:x="http://apple.com/ns/ical/">
  <d:prop>
"#,
    );
    for prop in props {
        body.push_str("    ");
        body.push_str(prop);
        body.push('\n');
    }
    body.push_str("  </d:prop>\n</d:propfind>");
    body
}

pub fn calendar_query_body(start: &str, end: &str, expand: bool) -> String {
    let expand_xml = if expand {
        format!(
            r#"      <c:expand start="{start}" end="{end}"/>
"#
        )
    } else {
        String::new()
    };
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:prop>
    <d:getetag/>
    <c:calendar-data>
{expand_xml}    </c:calendar-data>
  </d:prop>
  <c:filter>
    <c:comp-filter name="VCALENDAR">
      <c:comp-filter name="VEVENT">
        <c:time-range start="{start}" end="{end}"/>
      </c:comp-filter>
    </c:comp-filter>
  </c:filter>
</c:calendar-query>"#
    )
}
