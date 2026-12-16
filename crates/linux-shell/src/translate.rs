//! Pure Wayland-to-shell translations.
//!
//! No `wl-clipboard` types cross this boundary: the platform adapter hands in
//! bytes and advertised MIME types, and gets back domain-level text.

/// Strict UTF-8 decode. Invalid bytes and empty text are not captures.
pub(crate) fn decode_utf8(bytes: Vec<u8>) -> Option<String> {
    String::from_utf8(bytes)
        .ok()
        .filter(|text| !text.is_empty())
}

/// Picks the first offered MIME type that carries text, in protocol order.
///
/// Deliberately broad (`text/*`, json, xml, csv, scripts…): the shell records
/// what Wayland offers rather than restricting it to plain text.
#[cfg(target_os = "linux")]
pub(crate) fn select_text_mime(mime_types: &[String]) -> Option<&str> {
    mime_types
        .iter()
        .map(String::as_str)
        .find(|mime| wl_clipboard_rs::utils::is_text(mime))
}

#[cfg(test)]
mod tests {
    use super::decode_utf8;
    #[cfg(target_os = "linux")]
    use super::select_text_mime;

    #[test]
    fn valid_utf8_is_decoded_byte_for_byte() {
        assert_eq!(
            decode_utf8("héllo 世界\nsecond".as_bytes().to_vec()),
            Some("héllo 世界\nsecond".to_owned())
        );
    }

    #[test]
    fn invalid_utf8_and_empty_payloads_are_ignored() {
        assert_eq!(decode_utf8(vec![0xff, 0xfe]), None);
        assert_eq!(decode_utf8(vec![0x61, 0xc3]), None);
        assert_eq!(decode_utf8(Vec::new()), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn text_mimes_are_selected_in_protocol_order() {
        let mimes = [
            "image/png".to_owned(),
            "text/plain;charset=utf-8".to_owned(),
            "text/html".to_owned(),
        ];
        assert_eq!(select_text_mime(&mimes), Some("text/plain;charset=utf-8"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn common_text_ish_mimes_are_selected() {
        for mime in [
            "TEXT",
            "STRING",
            "UTF8_STRING",
            "text/csv",
            "application/json",
            "application/xml",
            "application/javascript",
            "application/x-yaml",
            "application/x-ini",
        ] {
            let mimes = [mime.to_owned()];
            assert_eq!(select_text_mime(&mimes), Some(mime), "{mime}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn non_text_mimes_and_an_empty_offer_select_nothing() {
        let mimes = [
            "image/png".to_owned(),
            "application/octet-stream".to_owned(),
        ];
        assert_eq!(select_text_mime(&mimes), None);
        assert_eq!(select_text_mime(&[]), None);
    }
}
