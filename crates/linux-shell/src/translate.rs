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
/// Plain-text representations win over broad text-ish fallbacks (`text/*`,
/// json, xml, csv, scripts…) so owners listing markup or URIs before plain text
/// still yield readable text. Broad fallbacks are used only when no plain-text
/// representation is offered.
#[cfg(target_os = "linux")]
pub(crate) fn select_text_mime(mime_types: &[String]) -> Option<&str> {
    find_mime(mime_types, is_preferred_text_mime)
        .or_else(|| find_mime(mime_types, wl_clipboard_rs::utils::is_text))
}

/// Matches `text/plain` on its media type alone, ignoring parameters, media
/// type case and surrounding whitespace, plus the exact legacy text atoms.
#[cfg(target_os = "linux")]
fn is_preferred_text_mime(mime: &str) -> bool {
    matches!(mime, "UTF8_STRING" | "STRING" | "TEXT")
        || mime
            .split_once(';')
            .map_or(mime, |(media_type, _)| media_type)
            .trim()
            .eq_ignore_ascii_case("text/plain")
}

#[cfg(target_os = "linux")]
fn find_mime(mime_types: &[String], accepts: impl Fn(&str) -> bool) -> Option<&str> {
    mime_types
        .iter()
        .map(String::as_str)
        .find(|mime| accepts(mime))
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

    #[cfg(target_os = "linux")]
    fn selected_text_mime(mimes: &[&str]) -> Option<String> {
        let offered: Vec<String> = mimes.iter().map(|mime| (*mime).to_owned()).collect();
        select_text_mime(&offered).map(str::to_owned)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn plain_text_wins_over_preceding_markup_and_uri_offers() {
        assert_eq!(
            selected_text_mime(&["text/html", "text/plain"]),
            Some("text/plain".to_owned())
        );
        assert_eq!(
            selected_text_mime(&["text/uri-list", "text/plain"]),
            Some("text/plain".to_owned())
        );
        assert_eq!(
            selected_text_mime(&["text/html", "text/uri-list", "text/plain;charset=utf-8"]),
            Some("text/plain;charset=utf-8".to_owned())
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parameterized_and_case_varied_plain_text_mimes_are_preferred() {
        for mime in [
            "text/plain",
            "text/plain;charset=utf-8",
            "TEXT/PLAIN",
            "text/plain; charset=utf-8",
            " text/plain ; charset=utf-8",
            "TEXT/PLAIN;CHARSET=UTF-8",
        ] {
            assert_eq!(
                selected_text_mime(&["text/html", mime]),
                Some(mime.to_owned()),
                "{mime}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn legacy_text_atoms_are_preferred_over_markup_and_uri_offers() {
        for atom in ["UTF8_STRING", "STRING", "TEXT"] {
            assert_eq!(
                selected_text_mime(&["text/html", "text/uri-list", atom]),
                Some(atom.to_owned()),
                "{atom}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn protocol_order_is_preserved_within_the_preferred_tier() {
        assert_eq!(
            selected_text_mime(&[
                "text/html",
                "text/plain;charset=utf-8",
                "UTF8_STRING",
                "STRING"
            ]),
            Some("text/plain;charset=utf-8".to_owned())
        );
        assert_eq!(
            selected_text_mime(&["text/html", "UTF8_STRING", "text/plain"]),
            Some("UTF8_STRING".to_owned())
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn protocol_order_is_preserved_within_the_broad_fallback_tier() {
        assert_eq!(
            selected_text_mime(&["text/html", "text/uri-list", "application/json"]),
            Some("text/html".to_owned())
        );
        assert_eq!(
            selected_text_mime(&["text/csv", "application/json"]),
            Some("text/csv".to_owned())
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn broad_text_ish_mimes_are_selected_when_no_plain_text_is_offered() {
        for mime in [
            "text/html",
            "text/uri-list",
            "application/json",
            "application/xml",
            "text/csv",
            "application/x-ini",
            "application/javascript",
            "application/x-shellscript",
        ] {
            assert_eq!(selected_text_mime(&[mime]), Some(mime.to_owned()), "{mime}");
        }
    }
}
