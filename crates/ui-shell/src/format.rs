//! Pure display formatting derived from core values.

use std::time::Duration;

use rappel_core::{MatchRange, WhiteSpaceHints};

/// The glyph that marks a hinted space or other hintable whitespace.
pub(crate) const HINT_GLYPH: char = '\u{ec07}';

/// The glyph that marks a hinted tab.
pub(crate) const TAB_HINT_GLYPH: char = '\u{ea9f}';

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

/// One piece of the displayed text and the styling the panes must apply.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DisplaySegment {
    pub text: String,
    pub bold: bool,
    pub hint: bool,
}

fn is_hintable(ch: char) -> bool {
    ch.is_whitespace() && ch != '\r' && ch != '\n'
}

/// The glyph that marks a hintable character: an arrow for a tab, a circle for other whitespace.
fn mark_glyph(ch: char) -> char {
    if ch == '\t' {
        TAB_HINT_GLYPH
    } else {
        HINT_GLYPH
    }
}

/// The hint glyph each source character carries, or `None`, in `text.chars()` order.
pub(crate) fn hint_marks(text: &str, hints: WhiteSpaceHints) -> Vec<Option<char>> {
    text.chars()
        .map(|ch| match hints {
            WhiteSpaceHints::Visible if is_hintable(ch) => Some(mark_glyph(ch)),
            _ => None,
        })
        .collect()
}

/// One hint mark on displayed text: its character index, which is also the
/// galley cursor index, and the glyph to paint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HintMark {
    pub index: usize,
    pub glyph: char,
}

/// The marks on the characters of `segments`, counted across the whole list.
/// Line breaks are never hinted but still take an index, so a mark's index
/// matches the galley that lays out the same segments.
pub(crate) fn hint_mark_positions(segments: &[DisplaySegment]) -> Vec<HintMark> {
    segments
        .iter()
        .flat_map(|segment| segment.text.chars().map(move |ch| (ch, segment.hint)))
        .enumerate()
        .filter(|(_, (_, hint))| *hint)
        .map(|(index, (ch, _))| HintMark {
            index,
            glyph: mark_glyph(ch),
        })
        .collect()
}

/// The marks whose characters come before `visible_chars`, the characters that
/// survive truncation.
pub(crate) fn marks_within(
    marks: &[HintMark],
    visible_chars: usize,
) -> impl Iterator<Item = &HintMark> {
    marks.iter().filter(move |mark| mark.index < visible_chars)
}

/// Splits `text` into plain/bold and hint/plain segments. The ranges are
/// source byte offsets into `text`.
pub(crate) fn display_segments(
    text: &str,
    ranges: &[MatchRange],
    hints: WhiteSpaceHints,
) -> Vec<DisplaySegment> {
    let mut segments: Vec<DisplaySegment> = Vec::new();
    for ((offset, ch), mark) in text.char_indices().zip(hint_marks(text, hints)) {
        let bold = ranges
            .iter()
            .any(|range| range.start <= offset && offset < range.end);
        let hint = mark.is_some();
        if let Some(last) = segments.last_mut()
            && last.bold == bold
            && last.hint == hint
        {
            last.text.push(ch);
        } else {
            segments.push(DisplaySegment {
                text: ch.to_string(),
                bold,
                hint,
            });
        }
    }
    if segments.is_empty() {
        segments.push(DisplaySegment {
            text: String::new(),
            bold: false,
            hint: false,
        });
    }
    segments
}

/// One source newline becomes exactly one display space, keeping positions.
pub(crate) fn single_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

/// Splits display segments at each `\n` into one segment list per logical
/// line. The breaks are dropped because the row boundary replaces them. A line
/// with no text keeps one empty plain segment, so it still has a row to draw.
pub(crate) fn split_per_line(segments: &[DisplaySegment]) -> Vec<Vec<DisplaySegment>> {
    let mut lines: Vec<Vec<DisplaySegment>> = vec![Vec::new()];
    for segment in segments {
        for (index, piece) in segment.text.split('\n').enumerate() {
            if index > 0 {
                lines.push(Vec::new());
            }
            if !piece.is_empty() {
                lines
                    .last_mut()
                    .expect("the first line always exists")
                    .push(DisplaySegment {
                        text: piece.to_owned(),
                        bold: segment.bold,
                        hint: segment.hint,
                    });
            }
        }
    }
    for line in &mut lines {
        if line.is_empty() {
            line.push(DisplaySegment {
                text: String::new(),
                bold: false,
                hint: false,
            });
        }
    }
    lines
}

/// The number of decimal digits in a Line count, which sets the Line-number gutter's width.
pub(crate) fn gutter_digit_count(line_count: usize) -> usize {
    line_count.to_string().len()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rappel_core::{MatchRange, WhiteSpaceHints};

    use super::{
        HINT_GLYPH, HintMark, TAB_HINT_GLYPH, age, display_segments, gutter_digit_count,
        hint_mark_positions, hint_marks, marks_within, single_line, split_per_line,
    };

    fn shown(text: &str, hints: WhiteSpaceHints) -> String {
        display_segments(text, &[], hints)
            .into_iter()
            .map(|segment| segment.text)
            .collect()
    }

    fn styled(
        text: &str,
        ranges: &[MatchRange],
        hints: WhiteSpaceHints,
    ) -> Vec<(String, bool, bool)> {
        display_segments(text, ranges, hints)
            .into_iter()
            .map(|segment| (segment.text, segment.bold, segment.hint))
            .collect()
    }

    fn per_line(
        text: &str,
        ranges: &[MatchRange],
        hints: WhiteSpaceHints,
    ) -> Vec<Vec<(String, bool, bool)>> {
        split_per_line(&display_segments(text, ranges, hints))
            .into_iter()
            .map(|line| {
                line.into_iter()
                    .map(|segment| (segment.text, segment.bold, segment.hint))
                    .collect()
            })
            .collect()
    }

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
    fn no_matches_is_one_plain_segment() {
        assert_eq!(
            styled("abcdef", &[], WhiteSpaceHints::Hidden),
            vec![("abcdef".into(), false, false)]
        );
        assert_eq!(
            styled("", &[], WhiteSpaceHints::Hidden),
            vec![("".into(), false, false)]
        );
        assert_eq!(
            styled("", &[], WhiteSpaceHints::Visible),
            vec![("".into(), false, false)]
        );
    }

    #[test]
    fn a_match_splits_into_plain_bold_plain() {
        let positions = [MatchRange { start: 2, end: 4 }];
        assert_eq!(
            styled("abcdef", &positions, WhiteSpaceHints::Hidden),
            vec![
                ("ab".into(), false, false),
                ("cd".into(), true, false),
                ("ef".into(), false, false),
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
            styled("abcdef", &positions, WhiteSpaceHints::Hidden),
            vec![
                ("a".into(), true, false),
                ("bcde".into(), false, false),
                ("f".into(), true, false),
            ]
        );
    }

    #[test]
    fn whole_text_match_is_one_bold_segment() {
        let positions = [MatchRange { start: 0, end: 3 }];
        assert_eq!(
            styled("abc", &positions, WhiteSpaceHints::Hidden),
            vec![("abc".into(), true, false)]
        );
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
            styled(text, &positions, WhiteSpaceHints::Hidden),
            vec![
                ("a\u{0301}".into(), true, false),
                ("b".into(), false, false),
                ("😀".into(), true, false),
                ("c".into(), false, false),
            ]
        );
    }

    #[test]
    fn normalised_line_breaks_are_preserved_in_segments() {
        let positions = [MatchRange { start: 3, end: 5 }];
        assert_eq!(
            styled("ab\ncd", &positions, WhiteSpaceHints::Hidden),
            vec![("ab\n".into(), false, false), ("cd".into(), true, false)]
        );
    }

    #[test]
    fn hidden_hints_mark_no_characters() {
        assert_eq!(
            hint_marks(" a\tb\n\u{a0}", WhiteSpaceHints::Hidden),
            vec![None, None, None, None, None, None]
        );
    }

    #[test]
    fn visible_hints_mark_spaces_with_the_space_glyph() {
        assert_eq!(
            hint_marks(" a ", WhiteSpaceHints::Visible),
            vec![Some(HINT_GLYPH), None, Some(HINT_GLYPH)]
        );
    }

    #[test]
    fn visible_hints_mark_tabs_with_the_tab_glyph() {
        assert_eq!(
            hint_marks("\t a", WhiteSpaceHints::Visible),
            vec![Some(TAB_HINT_GLYPH), Some(HINT_GLYPH), None]
        );
    }

    #[test]
    fn visible_hints_mark_other_whitespace_with_the_space_glyph() {
        assert_eq!(
            hint_marks("a\u{a0}b", WhiteSpaceHints::Visible),
            vec![None, Some(HINT_GLYPH), None]
        );
    }

    #[test]
    fn visible_hints_mark_a_mixed_run_character_by_character() {
        assert_eq!(
            hint_marks(" a\tb\n\u{a0}", WhiteSpaceHints::Visible),
            vec![
                Some(HINT_GLYPH),
                None,
                Some(TAB_HINT_GLYPH),
                None,
                None,
                Some(HINT_GLYPH),
            ]
        );
    }

    #[test]
    fn line_breaks_are_never_marked_even_on_whitespace_only_lines() {
        assert_eq!(
            hint_marks("\n \n", WhiteSpaceHints::Visible),
            vec![None, Some(HINT_GLYPH), None]
        );
        assert_eq!(
            hint_marks("\r\n \r\n", WhiteSpaceHints::Visible),
            vec![None, None, Some(HINT_GLYPH), None, None]
        );
    }

    #[test]
    fn visible_hints_leave_the_displayed_text_as_the_source_text() {
        assert_eq!(
            shown(" a\tb\u{a0}\n  c ", WhiteSpaceHints::Visible),
            " a\tb\u{a0}\n  c "
        );
    }

    #[test]
    fn hidden_leaves_the_source_text_untouched() {
        let hidden = WhiteSpaceHints::Hidden;
        assert_eq!(
            styled("a  b", &[], hidden),
            vec![("a  b".into(), false, false)]
        );
        assert_eq!(shown("   ", hidden), "   ");
        assert_eq!(shown("  a  \n\tb\t", hidden), "  a  \n\tb\t");
        assert_eq!(shown("a b  c\t\td", hidden), "a b  c\t\td");
    }

    #[test]
    fn newlines_are_never_hinted_and_bound_runs() {
        let visible = WhiteSpaceHints::Visible;
        assert_eq!(
            styled("a\n \nb", &[], visible),
            vec![
                ("a\n".into(), false, false),
                (" ".into(), false, true),
                ("\nb".into(), false, false),
            ]
        );
        assert_eq!(
            styled("\r\n \r\n", &[], visible),
            vec![
                ("\r\n".into(), false, false),
                (" ".into(), false, true),
                ("\r\n".into(), false, false),
            ]
        );
    }

    #[test]
    fn a_matched_hinted_character_is_a_bold_hint() {
        let ranges = [MatchRange { start: 1, end: 2 }];
        assert_eq!(
            styled("a b", &ranges, WhiteSpaceHints::Visible),
            vec![
                ("a".into(), false, false),
                (" ".into(), true, true),
                ("b".into(), false, false),
            ]
        );
    }

    #[test]
    fn matches_bold_source_offsets_after_multibyte_whitespace() {
        let ranges = [
            MatchRange { start: 1, end: 3 },
            MatchRange { start: 4, end: 6 },
        ];
        assert_eq!(
            styled("a\u{a0}b\u{a0}c", &ranges, WhiteSpaceHints::Visible),
            vec![
                ("a".into(), false, false),
                ("\u{a0}".into(), true, true),
                ("b".into(), false, false),
                ("\u{a0}".into(), true, true),
                ("c".into(), false, false),
            ]
        );
    }

    #[test]
    fn a_match_after_multibyte_whitespace_bolds_the_source_character() {
        let ranges = [MatchRange { start: 3, end: 4 }];
        assert_eq!(
            styled("a\u{a0}b", &ranges, WhiteSpaceHints::Visible),
            vec![
                ("a".into(), false, false),
                ("\u{a0}".into(), false, true),
                ("b".into(), true, false),
            ]
        );
    }

    #[test]
    fn a_matched_newline_stays_a_break_while_its_spaces_are_bold() {
        let text = "a\n \nb";
        let ranges = [MatchRange { start: 1, end: 4 }];
        assert_eq!(
            styled(text, &ranges, WhiteSpaceHints::Visible),
            vec![
                ("a".into(), false, false),
                ("\n".into(), true, false),
                (" ".into(), true, true),
                ("\n".into(), true, false),
                ("b".into(), false, false),
            ]
        );
    }

    #[test]
    fn single_line_keeps_the_positions_of_the_displayed_text() {
        let text = "a\u{a0}\nb";
        let left = single_line(&shown(text, WhiteSpaceHints::Visible));
        assert_eq!(left.chars().count(), text.chars().count());
        assert_eq!(left, "a\u{a0} b");
    }

    #[test]
    fn per_line_split_keeps_a_single_line_whole() {
        let ranges = [MatchRange { start: 3, end: 5 }];
        assert_eq!(
            per_line("ab cd", &ranges, WhiteSpaceHints::Hidden),
            vec![vec![
                ("ab ".into(), false, false),
                ("cd".into(), true, false),
            ]]
        );
    }

    #[test]
    fn per_line_split_keeps_a_trailing_empty_line() {
        assert_eq!(
            per_line("ab\n", &[], WhiteSpaceHints::Hidden),
            vec![
                vec![("ab".into(), false, false)],
                vec![("".into(), false, false)],
            ]
        );
    }

    #[test]
    fn per_line_split_keeps_adjacent_empty_lines() {
        assert_eq!(
            per_line("a\n\nb", &[], WhiteSpaceHints::Hidden),
            vec![
                vec![("a".into(), false, false)],
                vec![("".into(), false, false)],
                vec![("b".into(), false, false)],
            ]
        );
    }

    #[test]
    fn per_line_split_keeps_a_bold_span_that_crosses_a_break() {
        let ranges = [MatchRange { start: 1, end: 4 }];
        assert_eq!(
            per_line("ab\ncd", &ranges, WhiteSpaceHints::Hidden),
            vec![
                vec![("a".into(), false, false), ("b".into(), true, false)],
                vec![("c".into(), true, false), ("d".into(), false, false)],
            ]
        );
    }

    #[test]
    fn per_line_split_keeps_a_hinted_run_on_its_own_line() {
        assert_eq!(
            per_line(" a \n b", &[], WhiteSpaceHints::Visible),
            vec![
                vec![
                    (" ".into(), false, true),
                    ("a".into(), false, false),
                    (" ".into(), false, true),
                ],
                vec![(" ".into(), false, true), ("b".into(), false, false)],
            ]
        );
    }

    fn hint_positions(text: &str, ranges: &[MatchRange], hints: WhiteSpaceHints) -> Vec<HintMark> {
        hint_mark_positions(&display_segments(text, ranges, hints))
    }

    #[test]
    fn hint_marks_are_indexed_by_character_with_their_glyphs() {
        assert_eq!(
            hint_positions(" \t a", &[], WhiteSpaceHints::Visible),
            vec![
                HintMark {
                    index: 0,
                    glyph: HINT_GLYPH,
                },
                HintMark {
                    index: 1,
                    glyph: TAB_HINT_GLYPH,
                },
                HintMark {
                    index: 2,
                    glyph: HINT_GLYPH,
                },
            ]
        );
    }

    #[test]
    fn hint_mark_indices_count_characters_not_bytes() {
        assert_eq!(
            hint_positions("a\u{a0}\tb ", &[], WhiteSpaceHints::Visible),
            vec![
                HintMark {
                    index: 1,
                    glyph: HINT_GLYPH,
                },
                HintMark {
                    index: 2,
                    glyph: TAB_HINT_GLYPH,
                },
                HintMark {
                    index: 4,
                    glyph: HINT_GLYPH,
                },
            ]
        );
    }

    #[test]
    fn line_breaks_are_unmarked_but_keep_their_index() {
        assert_eq!(
            hint_positions("a \nb ", &[], WhiteSpaceHints::Visible),
            vec![
                HintMark {
                    index: 1,
                    glyph: HINT_GLYPH,
                },
                HintMark {
                    index: 4,
                    glyph: HINT_GLYPH,
                },
            ]
        );
    }

    #[test]
    fn hidden_hints_have_no_marks() {
        assert_eq!(
            hint_positions(" a\t\n b", &[], WhiteSpaceHints::Hidden),
            Vec::new()
        );
    }

    #[test]
    fn a_matched_hint_keeps_its_mark() {
        let ranges = [MatchRange { start: 1, end: 2 }];
        assert_eq!(
            hint_positions("a b", &ranges, WhiteSpaceHints::Visible),
            vec![HintMark {
                index: 1,
                glyph: HINT_GLYPH,
            }]
        );
    }

    #[test]
    fn line_marks_restart_their_index_on_each_line() {
        let lines = split_per_line(&display_segments(" a \n b", &[], WhiteSpaceHints::Visible));
        assert_eq!(
            hint_mark_positions(&lines[0]),
            vec![
                HintMark {
                    index: 0,
                    glyph: HINT_GLYPH,
                },
                HintMark {
                    index: 2,
                    glyph: HINT_GLYPH,
                },
            ]
        );
        assert_eq!(
            hint_mark_positions(&lines[1]),
            vec![HintMark {
                index: 0,
                glyph: HINT_GLYPH,
            }]
        );
    }

    #[test]
    fn marks_beyond_the_visible_characters_are_dropped() {
        let marks = [
            HintMark {
                index: 0,
                glyph: HINT_GLYPH,
            },
            HintMark {
                index: 2,
                glyph: TAB_HINT_GLYPH,
            },
            HintMark {
                index: 3,
                glyph: HINT_GLYPH,
            },
        ];
        assert_eq!(
            marks_within(&marks, 2).copied().collect::<Vec<_>>(),
            &marks[..1]
        );
        assert_eq!(marks_within(&marks, 0).count(), 0);
        assert_eq!(marks_within(&marks, 4).count(), 3);
    }

    #[test]
    fn gutter_digits_follow_the_line_count() {
        assert_eq!(gutter_digit_count(1), 1);
        assert_eq!(gutter_digit_count(9), 1);
        assert_eq!(gutter_digit_count(10), 2);
        assert_eq!(gutter_digit_count(99), 2);
        assert_eq!(gutter_digit_count(100), 3);
    }
}
