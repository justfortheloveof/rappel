//! Pure display formatting derived from core values.

use std::time::Duration;

use rappel_core::{LeftPaneMetadata, MatchRange, PickerResult, RecencyTime, WhiteSpaceHints};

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

/// One piece of a painted Entry's displayed text: a borrowed slice of the
/// result's CRLF-normalised text, plus whether it is a Match.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PreparedSegment<'a> {
    pub text: &'a str,
    pub bold: bool,
}

/// Splits `text` into borrowed plain/bold segments, one per run of equal
/// boldness, by walking the characters with one cursor into `ranges`.
///
/// `ranges` are the Filter's Match ranges over `text`, which it emits sorted
/// by start, deduplicated, disjoint and merged where adjacent. The builder
/// relies on sortedness and disjointness for the forward cursor, and keeps a
/// run bold across an adjacent pair, so it is correct for the Filter's exact
/// output and for adjacency it merges away. A character is bold when the
/// current range satisfies `start <= offset < end`. Empty text keeps one
/// empty plain segment, the same sentinel the displayed segments use.
/// Byte-offset slicing is safe because the Filter builds its ranges from
/// grapheme boundaries.
fn prepared_segments<'a>(text: &'a str, ranges: &[MatchRange]) -> Vec<PreparedSegment<'a>> {
    debug_assert!(
        ranges.windows(2).all(|pair| pair[0].end <= pair[1].start),
        "Match ranges must be sorted and disjoint"
    );
    if text.is_empty() {
        return vec![PreparedSegment {
            text: "",
            bold: false,
        }];
    }
    let mut segments: Vec<PreparedSegment<'_>> = Vec::new();
    let mut start = 0;
    let mut bold = false;
    let mut next = 0;
    for (offset, _) in text.char_indices() {
        while ranges.get(next).is_some_and(|range| range.end <= offset) {
            next += 1;
        }
        let char_bold = ranges.get(next).is_some_and(|range| range.start <= offset);
        if char_bold != bold {
            // `offset == start` holds only for the first character: a Match
            // opened at byte 0 must not emit an empty leading segment.
            if offset != start {
                segments.push(PreparedSegment {
                    text: &text[start..offset],
                    bold,
                });
            }
            start = offset;
            bold = char_bold;
        }
    }
    segments.push(PreparedSegment {
        text: &text[start..],
        bold,
    });
    segments
}

/// The White-space hint marks over the whole text, counted in characters.
/// Line breaks are never hinted but still take an index, so a mark's index
/// matches the galley that lays out the same text.
fn prepared_marks(text: &str, hints: WhiteSpaceHints) -> Vec<HintMark> {
    text.chars()
        .enumerate()
        .filter_map(|(index, ch)| match hints {
            WhiteSpaceHints::Visible if is_hintable(ch) => Some((index, mark_glyph(ch))),
            _ => None,
        })
        .map(|(index, glyph)| HintMark { index, glyph })
        .collect()
}

/// One result's stretched prepared representation: the History pane's view of
/// a painted Entry. It carries the borrowed bold/plain segments over the
/// result's CRLF-normalised text, one whole-text White-space hint mark list
/// prepared with the current hint setting, the Entry's cached character and
/// Line count, and the Entry's recency.
///
/// The value borrows the result's text for the frame in which it is painted
/// and never escapes it; there is no cross-frame prepared cache.
#[derive(Debug)]
pub(crate) struct RenderedEntry<'a> {
    segments: Vec<PreparedSegment<'a>>,
    marks: Vec<HintMark>,
    char_count: usize,
    line_count: usize,
    recency: RecencyTime,
}

impl<'a> RenderedEntry<'a> {
    /// Prepares one result for painting with the given hint setting. The
    /// segments and marks are built once, over the result's text, here.
    pub(crate) fn new(result: PickerResult<'a>, hints: WhiteSpaceHints) -> Self {
        let entry = result.entry();
        Self {
            segments: prepared_segments(result.text(), result.ranges()),
            marks: prepared_marks(result.text(), hints),
            char_count: entry.char_count(),
            line_count: entry.line_count(),
            recency: entry.recency(),
        }
    }

    /// The painted Entry's bold/plain segments, in order, over the whole
    /// CRLF-normalised text. Line breaks stay in the segments; the History
    /// pane replaces each with one space when it builds its label.
    pub(crate) fn segments(&self) -> &[PreparedSegment<'a>] {
        &self.segments
    }

    /// The White-space hint marks over the whole text, counted in characters.
    pub(crate) fn marks(&self) -> &[HintMark] {
        &self.marks
    }

    /// The Entry metadata line for the chosen flag set at the frame's time
    /// `now`: the age first when its flag is set, then the character count,
    /// then the Line count, joined with " · ". Empty when no flag is set.
    /// The age is not cached, so the caller supplies the frame's time.
    pub(crate) fn metadata(&self, flags: LeftPaneMetadata, now: RecencyTime) -> String {
        let mut details = Vec::new();
        if flags.contains(LeftPaneMetadata::age()) {
            details.push(age(now.get().saturating_sub(self.recency.get())));
        }
        if flags.contains(LeftPaneMetadata::char_count()) {
            details.push(format!("{} chars", self.char_count));
        }
        if flags.contains(LeftPaneMetadata::line_count()) {
            details.push(format!("{} lines", self.line_count));
        }
        details.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rappel_core::{
        Capture, FilterMode, LeftPaneMetadata, MatchRange, Picker, RecencyTime, Settings,
        WhiteSpaceHints,
    };

    use super::{
        HINT_GLYPH, HintMark, PreparedSegment, RenderedEntry, TAB_HINT_GLYPH, age,
        display_segments, gutter_digit_count, hint_mark_positions, hint_marks, marks_within,
        prepared_segments, split_per_line,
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

    fn mark(index: usize, glyph: char) -> HintMark {
        HintMark { index, glyph }
    }

    fn hint_positions(text: &str, ranges: &[MatchRange], hints: WhiteSpaceHints) -> Vec<HintMark> {
        hint_mark_positions(&display_segments(text, ranges, hints))
    }

    #[test]
    fn hint_marks_are_indexed_by_character_with_their_glyphs() {
        assert_eq!(
            hint_positions(" \t a", &[], WhiteSpaceHints::Visible),
            vec![
                mark(0, HINT_GLYPH),
                mark(1, TAB_HINT_GLYPH),
                mark(2, HINT_GLYPH),
            ]
        );
    }

    #[test]
    fn hint_mark_indices_count_characters_not_bytes() {
        assert_eq!(
            hint_positions("a\u{a0}\tb ", &[], WhiteSpaceHints::Visible),
            vec![
                mark(1, HINT_GLYPH),
                mark(2, TAB_HINT_GLYPH),
                mark(4, HINT_GLYPH),
            ]
        );
    }

    #[test]
    fn line_breaks_are_unmarked_but_keep_their_index() {
        assert_eq!(
            hint_positions("a \nb ", &[], WhiteSpaceHints::Visible),
            vec![mark(1, HINT_GLYPH), mark(4, HINT_GLYPH)]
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
            vec![mark(1, HINT_GLYPH)]
        );
    }

    #[test]
    fn line_marks_restart_their_index_on_each_line() {
        let lines = split_per_line(&display_segments(" a \n b", &[], WhiteSpaceHints::Visible));
        assert_eq!(
            hint_mark_positions(&lines[0]),
            vec![mark(0, HINT_GLYPH), mark(2, HINT_GLYPH)]
        );
        assert_eq!(hint_mark_positions(&lines[1]), vec![mark(0, HINT_GLYPH)]);
    }

    #[test]
    fn a_whitespace_only_line_keeps_its_marks() {
        let lines = split_per_line(&display_segments(
            "a\n \t\nb",
            &[],
            WhiteSpaceHints::Visible,
        ));
        assert_eq!(hint_mark_positions(&lines[0]), Vec::new());
        assert_eq!(
            hint_mark_positions(&lines[1]),
            vec![mark(0, HINT_GLYPH), mark(1, TAB_HINT_GLYPH)]
        );
        assert_eq!(hint_mark_positions(&lines[2]), Vec::new());
    }

    #[test]
    fn a_matched_hint_keeps_its_mark_on_its_own_line() {
        let ranges = [MatchRange { start: 2, end: 3 }];
        let lines = split_per_line(&display_segments(
            "a\n b",
            &ranges,
            WhiteSpaceHints::Visible,
        ));
        assert_eq!(hint_mark_positions(&lines[0]), Vec::new());
        assert_eq!(hint_mark_positions(&lines[1]), vec![mark(0, HINT_GLYPH)]);
    }

    #[test]
    fn marks_beyond_the_visible_characters_are_dropped() {
        let marks = [
            mark(0, HINT_GLYPH),
            mark(2, TAB_HINT_GLYPH),
            mark(3, HINT_GLYPH),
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

    fn prepared<'a>(text: &'a str, ranges: &[MatchRange]) -> Vec<(&'a str, bool)> {
        prepared_segments(text, ranges)
            .into_iter()
            .map(|segment| (segment.text, segment.bold))
            .collect()
    }

    #[test]
    fn prepared_plain_text_is_one_plain_segment() {
        assert_eq!(prepared("abcdef", &[]), vec![("abcdef", false)]);
    }

    #[test]
    fn prepared_empty_text_is_one_empty_plain_segment() {
        assert_eq!(prepared("", &[]), vec![("", false)]);
    }

    #[test]
    fn prepared_a_match_splits_into_plain_bold_plain() {
        let positions = [MatchRange { start: 2, end: 4 }];
        assert_eq!(
            prepared("abcdef", &positions),
            vec![("ab", false), ("cd", true), ("ef", false)]
        );
    }

    #[test]
    fn prepared_adjacent_matches_merge_into_one_bold_segment() {
        let positions = [
            MatchRange { start: 1, end: 3 },
            MatchRange { start: 3, end: 5 },
        ];
        assert_eq!(
            prepared("abcdef", &positions),
            vec![("a", false), ("bcde", true), ("f", false)]
        );
    }

    #[test]
    fn prepared_matches_at_both_ends_have_no_empty_segments() {
        let positions = [
            MatchRange { start: 0, end: 1 },
            MatchRange { start: 5, end: 6 },
        ];
        assert_eq!(
            prepared("abcdef", &positions),
            vec![("a", true), ("bcde", false), ("f", true)]
        );
    }

    #[test]
    fn prepared_whole_text_match_is_one_bold_segment() {
        let positions = [MatchRange { start: 0, end: 3 }];
        assert_eq!(prepared("abc", &positions), vec![("abc", true)]);
    }

    #[test]
    fn prepared_graphemes_and_emoji_are_kept_whole() {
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
            prepared(text, &positions),
            vec![
                ("a\u{0301}", true),
                ("b", false),
                ("😀", true),
                ("c", false)
            ]
        );
    }

    #[test]
    fn prepared_matches_bold_source_offsets_after_multibyte_whitespace() {
        let positions = [
            MatchRange { start: 1, end: 3 },
            MatchRange { start: 4, end: 6 },
        ];
        assert_eq!(
            prepared("a\u{a0}b\u{a0}c", &positions),
            vec![
                ("a", false),
                ("\u{a0}", true),
                ("b", false),
                ("\u{a0}", true),
                ("c", false),
            ]
        );
    }

    #[test]
    fn prepared_a_match_after_multibyte_whitespace_bolds_the_source_character() {
        let positions = [MatchRange { start: 3, end: 4 }];
        assert_eq!(
            prepared("a\u{a0}b", &positions),
            vec![("a\u{a0}", false), ("b", true)]
        );
    }

    #[test]
    fn prepared_a_match_crossing_a_line_break_stays_bold_on_both_sides() {
        let positions = [MatchRange { start: 1, end: 4 }];
        assert_eq!(
            prepared("a\n \nb", &positions),
            vec![("a", false), ("\n \n", true), ("b", false)]
        );
    }

    #[test]
    fn prepared_normalised_line_breaks_are_preserved_in_segments() {
        let positions = [MatchRange { start: 3, end: 5 }];
        assert_eq!(
            prepared("ab\ncd", &positions),
            vec![("ab\n", false), ("cd", true)]
        );
    }

    fn at(seconds: u64) -> RecencyTime {
        RecencyTime::new(Duration::from_secs(seconds))
    }

    fn captured(text: &str) -> Picker {
        let mut picker = Picker::new(&Settings::default());
        picker.capture(Capture::new(text, at(1)));
        picker
    }

    fn rendered_of(picker: &Picker, hints: WhiteSpaceHints) -> RenderedEntry<'_> {
        let result = picker
            .highlighted()
            .expect("a captured entry is highlighted");
        RenderedEntry::new(result, hints)
    }

    #[test]
    fn prepared_segments_carry_the_filters_matches() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("abcdef", at(1)));
        picker.set_query("cd");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Hidden);
        assert_eq!(
            rendered.segments(),
            &[
                PreparedSegment {
                    text: "ab",
                    bold: false
                },
                PreparedSegment {
                    text: "cd",
                    bold: true
                },
                PreparedSegment {
                    text: "ef",
                    bold: false
                },
            ]
        );
    }

    #[test]
    fn prepared_segments_reconstruct_the_normalised_text() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("a\r\nb cd", at(1)));
        picker.set_query("cd");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Visible);
        let rebuilt: String = rendered
            .segments()
            .iter()
            .map(|segment| segment.text)
            .collect();
        assert_eq!(rebuilt, "a\nb cd");
    }

    #[test]
    fn prepared_hidden_hints_have_no_marks() {
        let picker = captured(" a\tb\n\u{a0}");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Hidden);
        assert!(rendered.marks().is_empty());
    }

    #[test]
    fn prepared_visible_hints_mark_spaces_with_the_space_glyph() {
        let picker = captured(" a ");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Visible);
        assert_eq!(
            rendered.marks(),
            &[mark(0, HINT_GLYPH), mark(2, HINT_GLYPH)]
        );
    }

    #[test]
    fn prepared_visible_hints_mark_tabs_with_the_tab_glyph() {
        let picker = captured("\t a");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Visible);
        assert_eq!(
            rendered.marks(),
            &[mark(0, TAB_HINT_GLYPH), mark(1, HINT_GLYPH)]
        );
    }

    #[test]
    fn prepared_visible_hints_mark_other_whitespace_with_the_space_glyph() {
        let picker = captured("a\u{a0}b");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Visible);
        assert_eq!(rendered.marks(), &[mark(1, HINT_GLYPH)]);
    }

    #[test]
    fn prepared_visible_hints_mark_a_mixed_run_character_by_character() {
        let picker = captured(" a\tb\n\u{a0}");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Visible);
        assert_eq!(
            rendered.marks(),
            &[
                mark(0, HINT_GLYPH),
                mark(2, TAB_HINT_GLYPH),
                mark(5, HINT_GLYPH)
            ]
        );
    }

    #[test]
    fn prepared_line_breaks_are_unmarked_but_keep_their_index() {
        let picker = captured("a \nb ");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Visible);
        assert_eq!(
            rendered.marks(),
            &[mark(1, HINT_GLYPH), mark(4, HINT_GLYPH)]
        );
    }

    #[test]
    fn prepared_mark_indices_count_characters_not_bytes() {
        let picker = captured("a\u{a0}\tb ");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Visible);
        assert_eq!(
            rendered.marks(),
            &[
                mark(1, HINT_GLYPH),
                mark(2, TAB_HINT_GLYPH),
                mark(4, HINT_GLYPH)
            ]
        );
    }

    #[test]
    fn prepared_a_matched_hint_keeps_its_mark() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("a b", at(1)));
        picker.set_query("a ");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Visible);
        assert_eq!(rendered.marks(), &[mark(1, HINT_GLYPH)]);
    }

    #[test]
    fn prepared_carries_the_counts_and_recency_of_the_entry() {
        let picker = captured("a\r\nb");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Hidden);
        // A Windows line break counts as one character and one line break.
        assert_eq!(
            rendered.metadata(LeftPaneMetadata::char_count(), at(3)),
            "3 chars"
        );
        assert_eq!(
            rendered.metadata(LeftPaneMetadata::line_count(), at(3)),
            "2 lines"
        );
        assert_eq!(rendered.metadata(LeftPaneMetadata::age(), at(3)), "2s ago");
    }

    #[test]
    fn prepared_a_trailing_break_adds_a_final_empty_line() {
        let picker = captured("a\n");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Hidden);
        assert_eq!(
            rendered.metadata(LeftPaneMetadata::line_count(), at(3)),
            "2 lines"
        );
    }

    #[test]
    fn prepared_metadata_is_empty_when_no_flag_is_set() {
        let picker = captured("a\nb");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Hidden);
        assert_eq!(rendered.metadata(LeftPaneMetadata::none(), at(3)), "");
    }

    #[test]
    fn prepared_metadata_joins_selected_values_in_pill_order() {
        let age_flag = LeftPaneMetadata::age();
        let char_count = LeftPaneMetadata::char_count();
        let line_count = LeftPaneMetadata::line_count();
        let picker = captured("a\nb");
        let rendered = rendered_of(&picker, WhiteSpaceHints::Hidden);
        let cases = [
            (LeftPaneMetadata::none(), LeftPaneMetadata::none(), ""),
            (age_flag, age_flag, "2s ago"),
            (char_count, char_count, "3 chars"),
            (line_count, line_count, "2 lines"),
            (
                age_flag.union(char_count),
                char_count.union(age_flag),
                "2s ago · 3 chars",
            ),
            (
                age_flag.union(line_count),
                line_count.union(age_flag),
                "2s ago · 2 lines",
            ),
            (
                char_count.union(line_count),
                line_count.union(char_count),
                "3 chars · 2 lines",
            ),
            (
                age_flag.union(char_count).union(line_count),
                line_count.union(char_count).union(age_flag),
                "2s ago · 3 chars · 2 lines",
            ),
        ];

        for (forward, reverse, expected) in cases {
            assert_eq!(
                rendered.metadata(forward, at(3)),
                expected,
                "forward {expected}"
            );
            assert_eq!(
                rendered.metadata(reverse, at(3)),
                expected,
                "reverse {expected}"
            );
        }
        let ab_picker = captured("ab");
        let ab = rendered_of(&ab_picker, WhiteSpaceHints::Hidden);
        assert_eq!(ab.metadata(line_count, at(3)), "1 lines");
    }
}
