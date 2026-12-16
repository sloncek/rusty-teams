#[cfg(test)]
mod tests {
    use super::super::xml::{parse_calendar_query, parse_multistatus};

    #[test]
    fn parses_propfind_calendar_collection() {
        let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response>
    <d:href>/calendars/joe/personal/</d:href>
    <d:propstat>
      <d:prop>
        <d:displayname>Personal</d:displayname>
        <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
        <c:supported-calendar-component-set>
          <c:comp name="VEVENT"/>
        </c:supported-calendar-component-set>
        <d:current-user-privilege-set>
          <d:privilege><d:write/></d:privilege>
        </d:current-user-privilege-set>
      </d:prop>
    </d:propstat>
  </d:response>
</d:multistatus>"#;
        let responses = parse_multistatus(xml);
        assert_eq!(responses.len(), 1);
        assert!(responses[0].resource_type_calendar);
        assert!(responses[0].supports_vevent);
        assert!(responses[0].writable);
        assert_eq!(responses[0].displayname.as_deref(), Some("Personal"));
    }

    #[test]
    fn parses_calendar_query_data() {
        let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response>
    <d:href>/calendars/joe/personal/abc.ics</d:href>
    <d:propstat>
      <d:prop>
        <d:getetag>"etag1"</d:getetag>
        <c:calendar-data>BEGIN:VCALENDAR
BEGIN:VEVENT
UID:1
SUMMARY:Hi
DTSTART:20260101T100000Z
DTEND:20260101T110000Z
END:VEVENT
END:VCALENDAR</c:calendar-data>
      </d:prop>
    </d:propstat>
  </d:response>
</d:multistatus>"#;
        let items = parse_calendar_query(xml);
        assert_eq!(items.len(), 1);
        assert!(items[0].2.contains("UID:1"));
        assert_eq!(items[0].1.as_deref(), Some("etag1"));
    }
    #[test]
    fn decodes_entities_without_losing_surrounding_spaces() {
        let xml = r#"<multistatus><response>
            <href>/calendar?a=1&amp;b=2</href>
            <displayname>Work &amp; Personal &#x26; &#65;</displayname>
            <comp name="V&#69;VENT"/>
        </response></multistatus>"#;
        let responses = parse_multistatus(xml);
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0].href, "/calendar?a=1&b=2");
        assert_eq!(
            responses[0].displayname.as_deref(),
            Some("Work & Personal & A")
        );
        assert!(responses[0].supports_vevent);
    }

    #[test]
    fn calendar_data_preserves_entities_and_cdata() {
        let xml = r#"<multistatus><response><href>/a&amp;b</href>
            <getetag>&quot;v1&quot;</getetag>
            <calendar-data>SUMMARY:Work &amp; Home</calendar-data>
        </response><response><href>/c</href>
            <calendar-data>
            <![CDATA[SUMMARY:A & B]]>
            </calendar-data>
        </response></multistatus>"#;
        let items = parse_calendar_query(xml);
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0],
            (
                "/a&b".to_owned(),
                Some("v1".to_owned()),
                "SUMMARY:Work & Home".to_owned()
            )
        );
        assert_eq!(items[1].2, "SUMMARY:A & B");
    }

    #[test]
    fn calendar_data_preserves_whitespace_between_text_and_cdata() {
        let xml = "<multistatus><response><href>/a</href><calendar-data>BEGIN:VCALENDAR\n<![CDATA[VERSION:2.0\n]]>BEGIN:VEVENT\n<![CDATA[SUMMARY:A & B\n]]>END:VEVENT\nEND:VCALENDAR</calendar-data></response></multistatus>";
        let items = parse_calendar_query(xml);
        assert_eq!(
            items[0].2,
            "BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VEVENT\nSUMMARY:A & B\nEND:VEVENT\nEND:VCALENDAR"
        );
    }
}

