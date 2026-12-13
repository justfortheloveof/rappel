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

/// One hint mark on displayed text: its character index, which is also the
/// galley cursor index, and the glyph to paint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HintMark {
    pub index: usize,
    pub glyph: char,
}

/// The marks whose characters come before `visible_chars`, the characters that
/// survive truncation.
pub(crate) fn marks_within(
    marks: &[HintMark],
    visible_chars: usize,
) -> impl Iterator<Item = &HintMark> {
    marks.iter().filter(move |mark| mark.index < visible_chars)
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
            segments: prepared_segments(result.display_text(), result.ranges()),
            marks: prepared_marks(result.display_text(), hints),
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

/// One Logical line's prepared shape: its borrowed segments over the result's
/// CRLF-normalised text, and its own White-space hint mark list, whose indices
/// restart at zero on this line. An empty line keeps an empty segment list,
/// not a sentinel segment, so the Details pane and the Line-number gutter
/// always have a line to draw.
#[derive(Debug)]
pub(crate) struct RenderedLine<'a> {
    segments: Vec<PreparedSegment<'a>>,
    marks: Vec<HintMark>,
}

impl<'a> RenderedLine<'a> {
    /// The line's bold/plain segments, in order; the line's break is not in
    /// them, because the row boundary replaces it.
    pub(crate) fn segments(&self) -> &[PreparedSegment<'a>] {
        &self.segments
    }

    /// The line's White-space hint marks, counted in characters from the start
    /// of the line, so the indices restart at zero on this line.
    pub(crate) fn marks(&self) -> &[HintMark] {
        &self.marks
    }
}

/// One result's per-Logical-line prepared shape for the Details pane and the
/// Line-number gutter: one line per line break, a final empty line after a
/// trailing break, and adjacent empty lines kept. Built from a prepared
/// `RenderedEntry` by re-slicing its segments and shifting its whole-text
/// marks; the result text is not walked again to start it.
///
/// The value borrows the result's text for the frame in which it is painted
/// and never escapes it; there is no cross-frame prepared cache.
#[derive(Debug)]
pub(crate) struct RenderedLines<'a> {
    lines: Vec<RenderedLine<'a>>,
    line_count: usize,
}

/// One whole-text mark shifted onto a line: its character index restarts at
/// the line's start. Line breaks are never hinted and carry no marks, so a
/// mark never falls behind the line it is shifted onto.
fn mark_on_line(mark: &HintMark, line_start: usize) -> HintMark {
    debug_assert!(mark.index >= line_start, "marks stay within their line");
    HintMark {
        index: mark.index - line_start,
        glyph: mark.glyph,
    }
}

impl<'a> RenderedLines<'a> {
    /// Splits one prepared result into Logical lines. The entry's segments are
    /// split at `\n` only: the result text is CRLF-normalised, so a lone `\r`
    /// is ordinary content and never splits a line. A bold run crossing a
    /// break stays bold on both sides, because the pieces keep their parent
    /// segment's boldness. Empty text keeps its single empty plain sentinel
    /// segment, which walks to one empty line: the empty segment list every
    /// empty line carries, not the sentinel segment.
    ///
    /// Each line takes the whole-text marks whose indices fall in its span and
    /// shifts them so the indices restart at zero. Marks are sorted ascending
    /// and line breaks are never hinted, so a break's index belongs to the
    /// preceding line's span and one forward cursor shifts every mark exactly
    /// once.
    pub(crate) fn new(entry: &RenderedEntry<'a>) -> Self {
        let mut lines: Vec<RenderedLine<'a>> = Vec::new();
        let mut line = RenderedLine {
            segments: Vec::new(),
            marks: Vec::new(),
        };
        // The whole-text character offset where the current line starts, and
        // where the next character lands. When a piece after the first begins,
        // the line break sits exactly at `offset`.
        let mut line_start = 0;
        let mut offset = 0;
        let mut marks = entry.marks().iter().peekable();

        for segment in entry.segments() {
            for (index, piece) in segment.text.split('\n').enumerate() {
                if index > 0 {
                    while marks.peek().is_some_and(|mark| mark.index < offset) {
                        let mark = marks.next().expect("the peek just matched");
                        line.marks.push(mark_on_line(mark, line_start));
                    }
                    lines.push(line);
                    line = RenderedLine {
                        segments: Vec::new(),
                        marks: Vec::new(),
                    };
                    offset += 1;
                    line_start = offset;
                }
                if !piece.is_empty() {
                    line.segments.push(PreparedSegment {
                        text: piece,
                        bold: segment.bold,
                    });
                    offset += piece.chars().count();
                }
            }
        }
        // The final line takes every mark from its start to the end of the
        // text; line breaks are never hinted, so none are left behind.
        for mark in marks {
            line.marks.push(mark_on_line(mark, line_start));
        }
        lines.push(line);
        debug_assert_eq!(
            lines.len(),
            entry.line_count,
            "one line per break, so the line list and the Line count always agree"
        );
        Self {
            lines,
            line_count: entry.line_count,
        }
    }

    /// The result's Logical lines, in order: one per line break, with a final
    /// empty line after a trailing break.
    pub(crate) fn lines(&self) -> &[RenderedLine<'a>] {
        &self.lines
    }

    /// The result's Line count, copied from the entry's cached count, which
    /// sets the Line-number gutter's digit width.
    pub(crate) fn line_count(&self) -> usize {
        self.line_count
    }
}

/// The Highlighted entry's two prepared shapes for one frame: the stretched
/// representation and the per-Logical-line shape built from it. The shell
/// prepares both once per frame, in this order, and passes references to
/// both panes; nothing survives the frame.
pub(crate) struct PreparedHighlightedEntry<'a> {
    pub entry: RenderedEntry<'a>,
    pub lines: RenderedLines<'a>,
}

impl<'a> PreparedHighlightedEntry<'a> {
    /// Prepares the stretched representation first, then the per-line shape.
    pub(crate) fn new(result: PickerResult<'a>, hints: WhiteSpaceHints) -> Self {
        let entry = RenderedEntry::new(result, hints);
        let lines = RenderedLines::new(&entry);
        Self { entry, lines }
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
        HINT_GLYPH, HintMark, PreparedSegment, RenderedEntry, RenderedLines, TAB_HINT_GLYPH, age,
        gutter_digit_count, marks_within, prepared_marks, prepared_segments,
    };

    #[test]
    fn age_uses_the_largest_whole_unit() {
        assert_eq!(age(Duration::from_secs(59)), "59s ago");
        assert_eq!(age(Duration::from_secs(60)), "1m ago");
        assert_eq!(age(Duration::from_secs(3599)), "59m ago");
        assert_eq!(age(Duration::from_secs(3600)), "1h ago");
        assert_eq!(age(Duration::from_secs(86_399)), "23h ago");
        assert_eq!(age(Duration::from_secs(86_400)), "1d ago");
    }

    fn mark(index: usize, glyph: char) -> HintMark {
        HintMark { index, glyph }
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

    fn rendered_lines_of(picker: &Picker, hints: WhiteSpaceHints) -> RenderedLines<'_> {
        RenderedLines::new(&rendered_of(picker, hints))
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

    #[test]
    fn prepared_metadata_always_shows_age_chars_and_lines() {
        // The Details pane always asks for all three values.
        let ab_picker = captured("ab");
        let ab = rendered_of(&ab_picker, WhiteSpaceHints::Hidden);
        assert_eq!(
            ab.metadata(LeftPaneMetadata::all(), at(3)),
            "2s ago · 2 chars · 1 lines"
        );
        let multiline_picker = captured("a\nb\n");
        let multiline = rendered_of(&multiline_picker, WhiteSpaceHints::Hidden);
        assert_eq!(
            multiline.metadata(LeftPaneMetadata::all(), at(3)),
            "2s ago · 4 chars · 3 lines"
        );
    }

    #[test]
    fn rendered_lines_keep_a_single_line_whole() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("ab cd", at(1)));
        picker.set_query("cd");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Hidden);
        assert_eq!(lines.line_count(), 1);
        assert_eq!(lines.lines().len(), 1);
        assert_eq!(
            lines.lines()[0].segments(),
            &[
                PreparedSegment {
                    text: "ab ",
                    bold: false
                },
                PreparedSegment {
                    text: "cd",
                    bold: true
                },
            ]
        );
        assert!(lines.lines()[0].marks().is_empty());
    }

    #[test]
    fn rendered_lines_keep_a_trailing_empty_line() {
        let picker = captured("ab\n");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Hidden);
        assert_eq!(lines.line_count(), 2);
        assert_eq!(lines.lines().len(), 2);
        assert_eq!(
            lines.lines()[0].segments(),
            &[PreparedSegment {
                text: "ab",
                bold: false
            }]
        );
        assert!(lines.lines()[1].segments().is_empty());
        assert!(lines.lines()[1].marks().is_empty());
    }

    #[test]
    fn rendered_lines_keep_adjacent_empty_lines() {
        let picker = captured("a\n\nb");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Hidden);
        assert_eq!(lines.line_count(), 3);
        assert_eq!(lines.lines().len(), 3);
        assert_eq!(
            lines.lines()[0].segments(),
            &[PreparedSegment {
                text: "a",
                bold: false
            }]
        );
        assert!(lines.lines()[1].segments().is_empty());
        assert!(lines.lines()[1].marks().is_empty());
        assert_eq!(
            lines.lines()[2].segments(),
            &[PreparedSegment {
                text: "b",
                bold: false
            }]
        );
    }

    #[test]
    fn rendered_lines_keep_a_bold_span_that_crosses_a_break() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("ab\ncd", at(1)));
        picker.set_query("b\nc");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Hidden);
        assert_eq!(
            lines.lines()[0].segments(),
            &[
                PreparedSegment {
                    text: "a",
                    bold: false
                },
                PreparedSegment {
                    text: "b",
                    bold: true
                },
            ]
        );
        assert_eq!(
            lines.lines()[1].segments(),
            &[
                PreparedSegment {
                    text: "c",
                    bold: true
                },
                PreparedSegment {
                    text: "d",
                    bold: false
                },
            ]
        );
    }

    #[test]
    fn rendered_lines_for_empty_text_prepare_one_empty_line() {
        // History drops empty captures, so this builds the same prepared
        // parts RenderedEntry::new makes for empty text: its empty plain
        // sentinel segment must normalise to one line with an empty segment
        // list, not a sentinel segment.
        let entry = RenderedEntry {
            segments: prepared_segments("", &[]),
            marks: prepared_marks("", WhiteSpaceHints::Visible),
            char_count: 0,
            line_count: 1,
            recency: at(1),
        };
        let lines = RenderedLines::new(&entry);
        assert_eq!(lines.line_count(), 1);
        assert_eq!(lines.lines().len(), 1);
        assert!(lines.lines()[0].segments().is_empty());
        assert!(lines.lines()[0].marks().is_empty());
    }

    #[test]
    fn rendered_lines_do_not_split_on_a_lone_carriage_return() {
        // Capture keeps the raw text and only `\r\n` folds to `\n`, so a lone
        // `\r` is ordinary content and never splits a line.
        let picker = captured("a\rb");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Visible);
        assert_eq!(lines.line_count(), 1);
        assert_eq!(lines.lines().len(), 1);
        assert_eq!(
            lines.lines()[0].segments(),
            &[PreparedSegment {
                text: "a\rb",
                bold: false
            }]
        );
        assert!(lines.lines()[0].marks().is_empty());
    }

    #[test]
    fn rendered_lines_carry_the_line_count_of_the_entry() {
        let trailing_picker = captured("a\n");
        let trailing = rendered_lines_of(&trailing_picker, WhiteSpaceHints::Hidden);
        assert_eq!(trailing.line_count(), 2);
        assert_eq!(trailing.lines().len(), 2);
        let windows_picker = captured("a\r\nb");
        let windows = rendered_lines_of(&windows_picker, WhiteSpaceHints::Hidden);
        assert_eq!(windows.line_count(), 2);
        assert_eq!(windows.lines().len(), 2);
        let single_picker = captured("ab");
        let single = rendered_lines_of(&single_picker, WhiteSpaceHints::Hidden);
        assert_eq!(single.line_count(), 1);
        assert_eq!(single.lines().len(), 1);
    }

    #[test]
    fn rendered_lines_reconstruct_the_normalised_text() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("a\r\nb cd", at(1)));
        picker.set_query("cd");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Visible);
        let rebuilt = lines
            .lines()
            .iter()
            .map(|line| {
                line.segments()
                    .iter()
                    .map(|segment| segment.text)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(rebuilt, "a\nb cd");
        assert_eq!(lines.line_count(), 2);
    }

    #[test]
    fn rendered_lines_keep_a_hinted_run_on_its_own_line() {
        let picker = captured(" a \n b");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Visible);
        assert_eq!(
            lines.lines()[0].marks(),
            &[mark(0, HINT_GLYPH), mark(2, HINT_GLYPH)]
        );
        assert_eq!(lines.lines()[1].marks(), &[mark(0, HINT_GLYPH)]);
    }

    #[test]
    fn rendered_lines_restart_their_mark_indices_on_each_line() {
        let picker = captured(" a\nb \nc\t");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Visible);
        assert_eq!(lines.lines()[0].marks(), &[mark(0, HINT_GLYPH)]);
        assert_eq!(lines.lines()[1].marks(), &[mark(1, HINT_GLYPH)]);
        assert_eq!(lines.lines()[2].marks(), &[mark(1, TAB_HINT_GLYPH)]);
    }

    #[test]
    fn rendered_lines_keep_a_whitespace_only_line_with_its_marks() {
        let picker = captured("a\n \t\nb");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Visible);
        assert!(lines.lines()[0].marks().is_empty());
        assert_eq!(
            lines.lines()[1].marks(),
            &[mark(0, HINT_GLYPH), mark(1, TAB_HINT_GLYPH)]
        );
        assert!(lines.lines()[2].marks().is_empty());
    }

    #[test]
    fn rendered_lines_keep_a_matched_hint_on_its_own_line() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("a\n b", at(1)));
        picker.set_query(" b");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Visible);
        assert!(lines.lines()[0].marks().is_empty());
        assert_eq!(lines.lines()[1].marks(), &[mark(0, HINT_GLYPH)]);
        assert_eq!(
            lines.lines()[1].segments(),
            &[PreparedSegment {
                text: " b",
                bold: true
            }]
        );
    }

    #[test]
    fn rendered_lines_mark_indices_count_characters_not_bytes() {
        let picker = captured("a\u{a0}\t😀\nb ");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Visible);
        assert_eq!(lines.line_count(), 2);
        assert_eq!(
            lines.lines()[0].marks(),
            &[mark(1, HINT_GLYPH), mark(2, TAB_HINT_GLYPH)]
        );
        assert_eq!(lines.lines()[1].marks(), &[mark(1, HINT_GLYPH)]);
    }

    #[test]
    fn rendered_lines_hidden_hints_have_no_marks() {
        let picker = captured(" a\tb\n\u{a0}");
        let lines = rendered_lines_of(&picker, WhiteSpaceHints::Hidden);
        assert_eq!(lines.lines().len(), 2);
        for line in lines.lines() {
            assert!(line.marks().is_empty());
        }
    }
}
