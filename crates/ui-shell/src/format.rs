//! Pure display formatting derived from core values.

use std::time::Duration;

use rappel_core::{MatchRange, WhiteSpaceHints};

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

/// Splits `text` into consecutive plain/bold segments for inline rendering.
///
/// Ranges come from the core: sorted, non-overlapping byte offsets into this
/// same text, already merged where adjacent and always on character boundaries.
pub(crate) fn bold_segments(text: &str, ranges: &[MatchRange]) -> Vec<(String, bool)> {
    let mut segments: Vec<(String, bool)> = Vec::new();
    let mut cursor = 0;
    for range in ranges {
        if range.start > cursor {
            segments.push((text[cursor..range.start].to_owned(), false));
        }
        segments.push((text[range.start..range.end].to_owned(), true));
        cursor = range.end;
    }
    if cursor < text.len() {
        segments.push((text[cursor..].to_owned(), false));
    }
    if segments.is_empty() {
        segments.push((text.to_owned(), false));
    }
    segments
}

/// One piece of the displayed text and the styling the panes must apply.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DisplaySegment {
    pub text: String,
    pub bold: bool,
    pub hint: bool,
}

/// Every source character maps to exactly one displayed character. Holding
/// both byte offsets lets matches be remapped without refiltering the text.
struct DisplayMap {
    source_offsets: Vec<usize>,
    display_offsets: Vec<usize>,
    display_chars: Vec<char>,
    hinted: Vec<bool>,
}

impl DisplayMap {
    fn display_offset(&self, source_offset: usize) -> usize {
        let ordinal = self
            .source_offsets
            .binary_search(&source_offset)
            .expect("match ranges lie on character boundaries");
        self.display_offsets[ordinal]
    }

    fn ranges(&self, ranges: &[MatchRange]) -> Vec<MatchRange> {
        ranges
            .iter()
            .map(|range| MatchRange {
                start: self.display_offset(range.start),
                end: self.display_offset(range.end),
            })
            .collect()
    }
}

fn is_hintable(ch: char) -> bool {
    ch.is_whitespace() && ch != '\r' && ch != '\n'
}

fn is_line_break(ch: char) -> bool {
    ch == '\r' || ch == '\n'
}

/// The hinted characters, indexed like the source text's characters.
fn hinted_chars(text: &str, hints: WhiteSpaceHints) -> Vec<bool> {
    let chars: Vec<char> = text.chars().collect();
    let mut hinted = vec![false; chars.len()];

    if hints == WhiteSpaceHints::all() {
        mark_hintable(&chars, &mut hinted);
        return hinted;
    }
    if hints.contains(WhiteSpaceHints::white_space_only()) && text.chars().all(char::is_whitespace)
    {
        mark_hintable(&chars, &mut hinted);
    }
    if hints.contains(WhiteSpaceHints::leading_white_space()) {
        mark_line_starts(&chars, &mut hinted);
    }
    if hints.contains(WhiteSpaceHints::trailing_white_space()) {
        mark_line_ends(&chars, &mut hinted);
    }
    if hints.contains(WhiteSpaceHints::consecutive_white_space()) {
        mark_consecutive_runs(&chars, &mut hinted);
    }
    hinted
}

fn mark_hintable(chars: &[char], hinted: &mut [bool]) {
    for (i, &ch) in chars.iter().enumerate() {
        hinted[i] = is_hintable(ch);
    }
}

fn mark_line_starts(chars: &[char], hinted: &mut [bool]) {
    let mut at_start = true;
    for (i, &ch) in chars.iter().enumerate() {
        if is_line_break(ch) {
            at_start = true;
        } else if at_start && is_hintable(ch) {
            hinted[i] = true;
        } else if !is_hintable(ch) {
            at_start = false;
        }
    }
}

fn mark_line_ends(chars: &[char], hinted: &mut [bool]) {
    let mut at_end = true;
    for (i, &ch) in chars.iter().enumerate().rev() {
        if is_line_break(ch) {
            at_end = true;
        } else if at_end && is_hintable(ch) {
            hinted[i] = true;
        } else if !is_hintable(ch) {
            at_end = false;
        }
    }
}

fn mark_consecutive_runs(chars: &[char], hinted: &mut [bool]) {
    let mut run_start = None;
    for (i, &ch) in chars.iter().enumerate() {
        if is_hintable(ch) {
            if run_start.is_none() {
                run_start = Some(i);
            }
        } else if let Some(start) = run_start.take()
            && i - start >= 2
        {
            for flag in &mut hinted[start..i] {
                *flag = true;
            }
        }
    }
    if let Some(start) = run_start
        && chars.len() - start >= 2
    {
        for flag in &mut hinted[start..] {
            *flag = true;
        }
    }
}

fn display_map(text: &str, hints: WhiteSpaceHints) -> DisplayMap {
    let source: Vec<(usize, char)> = text.char_indices().collect();
    let hinted = hinted_chars(text, hints);
    let mut display = String::with_capacity(text.len());
    let mut display_offsets = Vec::with_capacity(source.len() + 1);
    for (i, &(_, ch)) in source.iter().enumerate() {
        display_offsets.push(display.len());
        display.push(if hinted[i] { '-' } else { ch });
    }
    display_offsets.push(display.len());
    DisplayMap {
        source_offsets: source
            .into_iter()
            .map(|(start, _)| start)
            .chain(std::iter::once(text.len()))
            .collect(),
        display_offsets,
        display_chars: display.chars().collect(),
        hinted,
    }
}

/// Core match ranges rewritten to byte offsets in the hinted display text.
#[cfg(test)]
fn display_ranges(text: &str, ranges: &[MatchRange], hints: WhiteSpaceHints) -> Vec<MatchRange> {
    display_map(text, hints).ranges(ranges)
}

/// Splits the hinted display text into plain/bold and hint/plain segments.
pub(crate) fn display_segments(
    text: &str,
    ranges: &[MatchRange],
    hints: WhiteSpaceHints,
) -> Vec<DisplaySegment> {
    if hints == WhiteSpaceHints::none() {
        return bold_segments(text, ranges)
            .into_iter()
            .map(|(text, bold)| DisplaySegment {
                text,
                bold,
                hint: false,
            })
            .collect();
    }

    let map = display_map(text, hints);
    let ranges = map.ranges(ranges);
    let mut segments: Vec<DisplaySegment> = Vec::new();
    for (i, &ch) in map.display_chars.iter().enumerate() {
        let offset = map.display_offsets[i];
        let bold = ranges
            .iter()
            .any(|range| range.start <= offset && offset < range.end);
        let hint = map.hinted[i];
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
        age, bold_segments, display_ranges, display_segments, gutter_digit_count, single_line,
        split_per_line,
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
    fn all_hints_every_hintable_character_except_line_breaks() {
        assert_eq!(shown(" a\tb ", WhiteSpaceHints::all()), "-a-b-");
        assert_eq!(shown("a\n\tb", WhiteSpaceHints::all()), "a\n-b");
    }

    #[test]
    fn none_leaves_the_source_text_untouched() {
        assert_eq!(
            styled("a  b", &[], WhiteSpaceHints::none()),
            vec![("a  b".into(), false, false)]
        );
    }

    #[test]
    fn white_space_only_hints_only_a_fully_whitespace_entry() {
        let hints = WhiteSpaceHints::white_space_only();
        assert_eq!(shown("   ", hints), "---");
        assert_eq!(shown(" \t ", hints), "---");
        assert_eq!(shown("a  ", hints), "a  ");
        assert_eq!(shown("\n\n", hints), "\n\n");
        assert_eq!(shown(" \n ", hints), "-\n-");
    }

    #[test]
    fn leading_hints_each_lines_initial_run() {
        let hints = WhiteSpaceHints::leading_white_space();
        assert_eq!(shown("  a \n\tb\tc", hints), "--a \n-b\tc");
        assert_eq!(shown("a  ", hints), "a  ");
        assert_eq!(shown("   \n ", hints), "---\n-");
    }

    #[test]
    fn trailing_hints_each_lines_final_run_before_its_terminator() {
        let hints = WhiteSpaceHints::trailing_white_space();
        assert_eq!(shown("  a  \n\tb\t", hints), "  a--\n\tb-");
        assert_eq!(shown("  a", hints), "  a");
        assert_eq!(shown("   \r\n", hints), "---\r\n");
    }

    #[test]
    fn consecutive_hints_only_runs_of_two_or_more() {
        let hints = WhiteSpaceHints::consecutive_white_space();
        assert_eq!(shown("a b  c\t\td", hints), "a b--c--d");
        assert_eq!(shown("a \n b", hints), "a \n b");
        assert_eq!(shown("a   \n  b", hints), "a---\n--b");
    }

    #[test]
    fn a_union_hints_each_character_once() {
        let leading = WhiteSpaceHints::leading_white_space();
        let trailing = WhiteSpaceHints::trailing_white_space();
        let consecutive = WhiteSpaceHints::consecutive_white_space();
        assert_eq!(shown("  a  ", leading.union(trailing)), "--a--");
        assert_eq!(shown("  a  ", leading.union(consecutive)), "--a--");
        assert_eq!(shown(" a ", WhiteSpaceHints::all().union(leading)), "-a-");
    }

    #[test]
    fn newlines_are_never_hinted_and_bound_runs() {
        let all = WhiteSpaceHints::all();
        assert_eq!(shown("a\n \nb", all), "a\n-\nb");
        assert_eq!(shown("\r\n \r\n", all), "\r\n-\r\n");
        let segments = display_segments("a\n \nb", &[], all);
        assert!(
            segments
                .iter()
                .all(|segment| !segment.hint || !segment.text.contains('\n'))
        );
    }

    #[test]
    fn a_matched_hinted_character_is_a_bold_hint() {
        let ranges = [MatchRange { start: 1, end: 2 }];
        assert_eq!(
            styled("a b", &ranges, WhiteSpaceHints::all()),
            vec![
                ("a".into(), false, false),
                ("-".into(), true, true),
                ("b".into(), false, false),
            ]
        );
    }

    #[test]
    fn a_literal_hyphen_is_not_a_hint() {
        let all = WhiteSpaceHints::all();
        assert_eq!(styled("-", &[], all), vec![("-".into(), false, false)]);
        let ranges = [MatchRange { start: 1, end: 2 }];
        assert_eq!(
            styled("a-b", &ranges, all),
            vec![
                ("a".into(), false, false),
                ("-".into(), true, false),
                ("b".into(), false, false),
            ]
        );
    }

    #[test]
    fn display_ranges_are_remapped_through_multibyte_hints() {
        let text = "a\u{a0}b";
        let ranges = [
            MatchRange { start: 1, end: 3 },
            MatchRange { start: 3, end: 4 },
        ];
        assert_eq!(
            display_ranges(text, &ranges, WhiteSpaceHints::all()),
            vec![
                MatchRange { start: 1, end: 2 },
                MatchRange { start: 2, end: 3 },
            ]
        );
        let spanning = [MatchRange { start: 1, end: 4 }];
        assert_eq!(
            display_ranges("a\u{a0}\nb", &spanning, WhiteSpaceHints::all()),
            vec![MatchRange { start: 1, end: 3 }]
        );
    }

    #[test]
    fn a_matched_newline_stays_a_break_while_its_spaces_are_bold() {
        let text = "a\n \nb";
        let ranges = [MatchRange { start: 1, end: 4 }];
        assert_eq!(
            styled(text, &ranges, WhiteSpaceHints::all()),
            vec![
                ("a".into(), false, false),
                ("\n".into(), true, false),
                ("-".into(), true, true),
                ("\n".into(), true, false),
                ("b".into(), false, false),
            ]
        );
    }

    #[test]
    fn newline_to_space_substitution_preserves_display_positions() {
        let text = "a\u{a0}\nb";
        let ranges = [MatchRange { start: 4, end: 5 }];
        assert_eq!(
            display_ranges(text, &ranges, WhiteSpaceHints::all()),
            vec![MatchRange { start: 3, end: 4 }]
        );
        let shown: String = display_segments(text, &ranges, WhiteSpaceHints::all())
            .into_iter()
            .map(|segment| segment.text)
            .collect();
        let left = single_line(&shown);
        assert_eq!(left.chars().count(), text.chars().count());
        assert_eq!(&left[3..4], "b");
        assert_eq!(
            display_ranges(
                text,
                &[MatchRange { start: 3, end: 4 }],
                WhiteSpaceHints::all()
            ),
            vec![MatchRange { start: 2, end: 3 }]
        );
        assert_eq!(&left[2..3], " ");
    }

    #[test]
    fn per_line_split_keeps_a_single_line_whole() {
        let ranges = [MatchRange { start: 3, end: 5 }];
        assert_eq!(
            per_line("ab cd", &ranges, WhiteSpaceHints::none()),
            vec![vec![
                ("ab ".into(), false, false),
                ("cd".into(), true, false),
            ]]
        );
    }

    #[test]
    fn per_line_split_keeps_a_trailing_empty_line() {
        assert_eq!(
            per_line("ab\n", &[], WhiteSpaceHints::none()),
            vec![
                vec![("ab".into(), false, false)],
                vec![("".into(), false, false)],
            ]
        );
    }

    #[test]
    fn per_line_split_keeps_adjacent_empty_lines() {
        assert_eq!(
            per_line("a\n\nb", &[], WhiteSpaceHints::none()),
            vec![
                vec![("a".into(), false, false)],
                vec![("".into(), false, false)],
                vec![("b".into(), false, false)],
            ]
        );
    }

    #[test]
    fn per_line_split_keeps_a_match_range_that_spans_a_break() {
        let ranges = [MatchRange { start: 1, end: 4 }];
        assert_eq!(
            per_line("ab\ncd", &ranges, WhiteSpaceHints::none()),
            vec![
                vec![("a".into(), false, false), ("b".into(), true, false)],
                vec![("c".into(), true, false), ("d".into(), false, false)],
            ]
        );
    }

    #[test]
    fn per_line_split_keeps_a_hinted_run_on_its_own_line() {
        assert_eq!(
            per_line(" a \n b", &[], WhiteSpaceHints::all()),
            vec![
                vec![
                    ("-".into(), false, true),
                    ("a".into(), false, false),
                    ("-".into(), false, true),
                ],
                vec![("-".into(), false, true), ("b".into(), false, false)],
            ]
        );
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
