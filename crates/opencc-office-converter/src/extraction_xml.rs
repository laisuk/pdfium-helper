use quick_xml::escape::{resolve_xml_entity, unescape_with};
use quick_xml::events::{attributes::Attribute, BytesStart};
use std::borrow::Cow;

pub(crate) fn attr_any_string(element: &BytesStart<'_>, local: &str) -> Option<String> {
    for attr in element.attributes().with_checks(false) {
        let attr = attr.ok()?;
        if attr.key.local_name().as_ref() == local.as_bytes() {
            return xml_attribute_value(&attr).map(Cow::into_owned);
        }
    }
    None
}

pub(crate) fn xml_attribute_value<'a>(attr: &'a Attribute<'_>) -> Option<Cow<'a, str>> {
    let raw = std::str::from_utf8(&attr.value).ok()?;
    // Normalize literal XML 1.0 whitespace before expanding references so
    // character references to tabs and line endings preserve those characters.
    if raw.contains(['\r', '\n', '\t']) {
        let mut normalized = String::with_capacity(raw.len());
        let mut chars = raw.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            normalized.push(match ch {
                '\r' | '\n' | '\t' => ' ',
                ch => ch,
            });
        }
        return unescape_with(&normalized, resolve_xml_entity)
            .ok()
            .map(|value| Cow::Owned(value.into_owned()));
    }
    unescape_with(raw, resolve_xml_entity).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use quick_xml::{events::Event, Reader};

    #[test]
    fn xml_attributes_keep_xml_entity_rules() {
        let mut reader = Reader::from_str(
            "<p value=\"&amp;&#x20000;\" legacy=\"&nbsp;\" whitespace=\"a\r\n\tb&#x9;c\"/>",
        );
        let Event::Empty(element) = reader.read_event().unwrap() else {
            panic!("expected an empty element");
        };
        assert_eq!(attr_any_string(&element, "value").as_deref(), Some("&𠀀"));
        assert_eq!(attr_any_string(&element, "legacy"), None);
        assert_eq!(
            attr_any_string(&element, "whitespace").as_deref(),
            Some("a  b\tc")
        );
    }
}
