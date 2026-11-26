//! Pure display formatting derived from core values.

use std::time::Duration;

use rappel_core::MatchRange;

/// A compact, human-readable age for a core `RecencyTime` difference.
pub(crate) fn age(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        format!("{seconds}s ago")
    } else if seconds < 60 * 60 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 24 * 60 * 60 {
        format!("{}h ago", seconds / (60 * 60))
    } else {
        format!("{}d ago", seconds / (24 * 60 * 60))
    }
}

/// Characters, not UTF-8 bytes: the unit shown in the pane headers.
pub(crate) fn char_count(text: &str) -> usize {
    text.chars().count()
}

/// Splits `text` into consecutive plain/bold segments for inline rendering.
///
/// Ranges come from the core and are byte offsets into this same text, already
/// merged where adjacent. Invalid or overlapping ranges are skipped so a stale
/// result can never panic on a character boundary.
pub(crate) fn bold_segments(text: &str, positions: &[MatchRange]) -> Vec<(String, bool)> {
    let mut segments: Vec<(String, bool)> = Vec::new();
    let mut cursor = 0;
    let mut trailing_bold: Option<usize> = None;
    for range in positions {
        let (start, end) = (range.start.min(text.len()), range.end.min(text.len()));
        if end <= cursor || start >= end {
            continue;
        }
        if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            continue;
        }
        if start > cursor {
            segments.push((text[cursor..start].to_owned(), false));
            trailing_bold = None;
        }
        let matched = text[start..end].to_owned();
        match trailing_bold {
            Some(index) => segments[index].0.push_str(&matched),
            None => {
                trailing_bold = Some(segments.len());
                segments.push((matched, true));
            }
        }
        cursor = end;
    }
    if cursor < text.len() {
        segments.push((text[cursor..].to_owned(), false));
    }
    if segments.is_empty() {
        segments.push((text.to_owned(), false));
    }
    segments
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rappel_core::MatchRange;

    use super::{age, bold_segments, char_count};

    #[test]
    fn age_uses_the_largest_whole_unit() {
        assert_eq!(age(Duration::from_secs(59)), "59s ago");
        assert_eq!(age(Duration::from_secs(60)), "1m ago");
        assert_eq!(age(Duration::from_secs(3599)), "59m ago");
        assert_eq!(age(Duration::from_secs(3600)), "1h ago");
        assert_eq!(age(Duration::from_secs(86_399)), "23h ago");
        assert_eq!(age(Duration::from_secs(86_400)), "1d ago");
    }

    #[test]
    fn char_count_counts_codepoints() {
        assert_eq!(char_count(""), 0);
        assert_eq!(char_count("abc"), 3);
        assert_eq!(char_count("a\u{0301}😀"), 3);
    }

    #[test]
    fn no_matches_is_one_plain_segment() {
        assert_eq!(bold_segments("abcdef", &[]), vec![("abcdef".into(), false)]);
        assert_eq!(bold_segments("", &[]), vec![("".into(), false)]);
    }

    #[test]
    fn a_match_splits_into_plain_bold_plain() {
        let positions = [MatchRange { start: 2, end: 4 }];
        assert_eq!(
            bold_segments("abcdef", &positions),
            vec![
                ("ab".into(), false),
                ("cd".into(), true),
                ("ef".into(), false),
            ]
        );
    }

    #[test]
    fn matches_at_both_ends_have_no_empty_segments() {
        let positions = [
            MatchRange { start: 0, end: 1 },
            MatchRange { start: 5, end: 6 },
        ];
        assert_eq!(
            bold_segments("abcdef", &positions),
            vec![
                ("a".into(), true),
                ("bcde".into(), false),
                ("f".into(), true),
            ]
        );
    }

    #[test]
    fn adjacent_ranges_render_as_one_bold_segment() {
        let positions = [
            MatchRange { start: 1, end: 2 },
            MatchRange { start: 2, end: 4 },
        ];
        assert_eq!(
            bold_segments("abcdef", &positions),
            vec![
                ("a".into(), false),
                ("bcd".into(), true),
                ("ef".into(), false),
            ]
        );
    }

    #[test]
    fn whole_text_match_is_one_bold_segment() {
        let positions = [MatchRange { start: 0, end: 3 }];
        assert_eq!(bold_segments("abc", &positions), vec![("abc".into(), true)]);
    }

    #[test]
    fn graphemes_and_emoji_are_kept_whole() {
        let text = "a\u{0301}b😀c";
        let combining = text.find('\u{0301}').unwrap() - 1;
        let emoji = text.find('😀').unwrap();
        let positions = [
            MatchRange {
                start: combining,
                end: combining + 'a'.len_utf8() + '\u{0301}'.len_utf8(),
            },
            MatchRange {
                start: emoji,
                end: emoji + '😀'.len_utf8(),
            },
        ];
        assert_eq!(
            bold_segments(text, &positions),
            vec![
                ("a\u{0301}".into(), true),
                ("b".into(), false),
                ("😀".into(), true),
                ("c".into(), false),
            ]
        );
    }

    #[test]
    fn normalised_line_breaks_are_preserved_in_segments() {
        let positions = [MatchRange { start: 3, end: 5 }];
        assert_eq!(
            bold_segments("ab\ncd", &positions),
            vec![("ab\n".into(), false), ("cd".into(), true),]
        );
    }

    #[test]
    fn out_of_range_and_splitting_ranges_are_ignored() {
        let positions = [
            MatchRange {
                start: 99,
                end: 100,
            },
            MatchRange { start: 1, end: 2 },
            MatchRange { start: 2, end: 3 },
            MatchRange { start: 3, end: 1 },
        ];
        assert_eq!(
            bold_segments("abc", &positions),
            vec![("a".into(), false), ("bc".into(), true),]
        );
    }
}
