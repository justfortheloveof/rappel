//! Pure display formatting derived from core values.

use std::time::Duration;

use rappel_core::{Entry, EntryId, Kind, MatchRange, PickerResult, RecencyTime};

use crate::line_window::LineIndex;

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

/// A compact IEC byte size: plain bytes below one KiB, otherwise the largest
/// whole unit with one decimal place and a zero fraction dropped, capped at
/// GiB. Kept in one place so the metadata line and the Details inventory can
/// never report the same bytes differently.
pub(crate) fn format_size(bytes: u64) -> String {
    const UNITS: [(&str, u64); 3] = [
        ("KiB", 1024),
        ("MiB", 1024 * 1024),
        ("GiB", 1024 * 1024 * 1024),
    ];
    if bytes < UNITS[0].1 {
        return format!("{bytes} B");
    }
    let mut unit = 0;
    while unit + 1 < UNITS.len() && bytes >= UNITS[unit + 1].1 {
        unit += 1;
    }
    let mut value = rounded_tenths(bytes, UNITS[unit].1);
    // A value just below the next unit can round up to 1024.0 of the one
    // below; report it as the next unit instead of "1024 KiB".
    if value >= 1024.0 && unit + 1 < UNITS.len() {
        unit += 1;
        value = rounded_tenths(bytes, UNITS[unit].1);
    }
    let value = format!("{value:.1}");
    let value = value.strip_suffix(".0").unwrap_or(&value);
    format!("{value} {}", UNITS[unit].0)
}

/// `bytes` in units of `scale`, rounded to one decimal place.
fn rounded_tenths(bytes: u64, scale: u64) -> f64 {
    (bytes as f64 * 10.0 / scale as f64).round() / 10.0
}

/// One count with its noun, pluralised by adding `s` to anything but one.
fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// The Entry metadata line at the frame's time `now`: the age, then the facts
/// this Entry's content supports, joined with " · ", using the core Held size.
/// The age is not cached, so the caller supplies the frame's time.
pub(crate) fn metadata(entry: &Entry, now: RecencyTime) -> String {
    let mut parts = vec![age(now.get().saturating_sub(entry.recency().get()))];
    if entry.kind() == Kind::Text {
        parts.push(counted(entry.line_count(), "line"));
        parts.push(counted(entry.char_count(), "char"));
    }
    if entry.kind() == Kind::Files
        && let Some(file_count) = entry.file_count()
    {
        parts.push(counted(file_count, "file"));
    }
    if entry.format_count() > 0 {
        parts.push(counted(entry.format_count(), "format"));
    }
    parts.push(format_size(entry.held_size() as u64));
    if !entry.is_restorable() {
        parts.push("view only".to_owned());
    }
    parts.join(" · ")
}

/// One inventory row: the three columns the Details pane paints for a
/// Representation, kept apart so the pane can align them across the Entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct InventoryRow {
    /// The Representation's Format label, verbatim.
    pub(crate) label: String,
    /// The recorded byte length through the shared IEC formatter, or
    /// `size unknown` when the platform reported none.
    pub(crate) size: String,
    /// Exactly `retained` or `not retained`.
    pub(crate) state: String,
}

/// One inventory row per recorded Representation, in recorded order. The size
/// is the recorded byte length through the shared IEC formatter, or
/// `size unknown` when the platform reported none; the state is exactly
/// `retained` or `not retained`. An Entry with an empty Bundle yields an empty
/// Vec, with no placeholder row, and the inventory never guesses a size.
pub(crate) fn inventory(entry: &Entry) -> Vec<InventoryRow> {
    entry
        .bundle()
        .iter()
        .map(|representation| InventoryRow {
            label: representation.label().to_owned(),
            size: representation
                .size()
                .map_or_else(|| "size unknown".to_owned(), format_size),
            state: if representation.is_retained() {
                "retained"
            } else {
                "not retained"
            }
            .to_owned(),
        })
        .collect()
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

/// The character window a History row prepares from one Display text: as many
/// characters as `char_advance` points of pitch fit in `available_width`, plus
/// one of slack.
///
/// The History row's face is monospaced, and `char_advance` is its measured
/// pitch in points. The label is single-line and truncated, so it can only
/// ever paint a prefix of its Entry's Display text: no more characters fit
/// than `available_width / char_advance`, and the extra character covers one
/// straddling the row's right edge.
///
/// A non-positive advance is floored to one point, so a zero or absurd
/// measurement still yields a finite window instead of dividing by zero; a
/// real monospaced pitch is far larger than that floor, so the floor never
/// changes a measured window, and the window stays an over-approximation of
/// the painted characters. Zero-advance characters are the pathological case
/// the window cannot bound: a run of combining marks paints inside the width
/// of the glyph it follows, so the row could paint more characters than this
/// window prepares, and truncation would land earlier than the entire text
/// would allow. The window is a preparation bound, not the truncation itself;
/// the galley still elides the prepared text at the painted width.
pub(crate) fn history_window_chars(available_width: f32, char_advance: f32) -> usize {
    let advance = char_advance.max(1.0);
    // A non-finite width saturates to `usize::MAX` in the cast; the slack is
    // added with saturation so that bound cannot overflow either.
    ((available_width.max(0.0) / advance).ceil() as usize).saturating_add(1)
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
/// `ranges` are the result's Match ranges over `text`, which the Filter emits
/// sorted by start, deduplicated, disjoint and merged where adjacent. The
/// builder relies on sortedness and disjointness for the forward cursor, and
/// keeps a run bold across an adjacent pair, so it is correct for the Filter's
/// exact output and for adjacency it merges away. A character is bold when the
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

/// Whether White-Space Hints paint for `entry`: only while the White-Space
/// Hints setting is on and the Entry's Kind is Text.
fn white_space_hints_enabled(entry: &Entry, hints_setting: bool) -> bool {
    hints_setting && entry.kind() == Kind::Text
}

/// The White-space hint marks over the whole text, counted in characters.
/// Line breaks are never hinted but still take an index, so a mark's index
/// matches the galley that lays out the same text.
fn prepared_marks(text: &str, hints: bool) -> Vec<HintMark> {
    if !hints {
        return Vec::new();
    }
    text.chars()
        .enumerate()
        .filter(|(_, ch)| is_hintable(*ch))
        .map(|(index, ch)| HintMark {
            index,
            glyph: mark_glyph(ch),
        })
        .collect()
}

/// One result's stretched prepared representation: the whole Display text's
/// bold/plain segments and whole-text White-space hint marks, prepared with the
/// current hint setting. The Details pane paints it as one label when the
/// Line-number gutter is off.
///
/// The value borrows the result's text for the frame in which it is painted
/// and never escapes it; there is no cross-frame prepared cache.
#[derive(Debug)]
pub(crate) struct RenderedEntry<'a> {
    segments: Vec<PreparedSegment<'a>>,
    marks: Vec<HintMark>,
}

impl<'a> RenderedEntry<'a> {
    /// The painted Entry's bold/plain segments, in order, over the whole
    /// CRLF-normalised text. Line breaks stay in the segments, where the
    /// Details pane paints them as its line breaks.
    pub(crate) fn segments(&self) -> &[PreparedSegment<'a>] {
        &self.segments
    }

    /// The White-space hint marks over the whole text, counted in characters.
    pub(crate) fn marks(&self) -> &[HintMark] {
        &self.marks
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

/// The Match ranges that overlap one Logical line, rebased so their byte
/// offsets start at the line. `ranges` must be the Filter's own output —
/// sorted by start and disjoint — because the search for the first overlap
/// relies on both. A range crossing a break keeps its bold on both sides
/// because each line takes its own clipped piece.
fn ranges_on_line(ranges: &[MatchRange], span: std::ops::Range<usize>) -> Vec<MatchRange> {
    let start = span.start;
    let end = span.end;
    let first = ranges.partition_point(|range| range.end <= start);
    ranges[first..]
        .iter()
        .take_while(|range| range.start < end)
        .map(|range| MatchRange {
            start: range.start.max(start) - start,
            end: range.end.min(end) - start,
        })
        .collect()
}

/// One result's prepared shape for the Details pane: the borrowed result, with
/// its Entry, CRLF-normalised Display text and Match ranges, plus the current
/// hint setting. The pane asks it for either the stretched representation of
/// the whole text or one Logical line at a time; nothing is prepared until it
/// is asked for, and nothing survives the frame.
#[derive(Debug)]
pub(crate) struct HighlightedEntry<'a> {
    result: PickerResult<'a>,
    hints: bool,
}

impl<'a> HighlightedEntry<'a> {
    /// Borrows one result for the frame in which it is painted.
    pub(crate) fn new(result: PickerResult<'a>, hints: bool) -> Self {
        Self { result, hints }
    }

    /// The identity of the borrowed Entry: a new entry or a new text is a new
    /// prepared line model.
    pub(crate) fn id(&self) -> EntryId {
        self.result.id()
    }

    /// The borrowed Entry.
    pub(crate) fn entry(&self) -> &'a Entry {
        self.result.entry()
    }

    /// The Entry's CRLF-normalised Display text.
    pub(crate) fn text(&self) -> &'a str {
        self.result.display_text()
    }

    /// The result's Line count, copied from the entry's cached count, which
    /// sets the Line-number gutter's digit width.
    pub(crate) fn line_count(&self) -> usize {
        self.result.entry().line_count()
    }

    /// The stretched representation of the whole text: one bold/plain segment
    /// list and one whole-text mark list. The Details pane uses it only when
    /// it paints the text as one label, with the Line-number gutter off.
    pub(crate) fn rendered(&self) -> RenderedEntry<'a> {
        let show_hints = white_space_hints_enabled(self.result.entry(), self.hints);
        RenderedEntry {
            segments: prepared_segments(self.result.display_text(), self.result.ranges()),
            marks: prepared_marks(self.result.display_text(), show_hints),
        }
    }

    /// One Logical line's prepared shape, sliced from the Entry's text by
    /// `index`. A bold span crossing the line's break keeps its bold on this
    /// side, and the line's marks restart at zero. An empty line gets an empty
    /// segment list, not the sentinel segment.
    ///
    /// The line is prepared whole: the window bounds how many lines a frame
    /// prepares, while a single line taller than the viewport is still one
    /// visible line.
    pub(crate) fn line(&self, index: &LineIndex, line: usize) -> RenderedLine<'a> {
        let text = self.result.display_text();
        let span = index.span(text, line);
        let line_text = &text[span.clone()];
        if line_text.is_empty() {
            return RenderedLine {
                segments: Vec::new(),
                marks: Vec::new(),
            };
        }
        let show_hints = white_space_hints_enabled(self.result.entry(), self.hints);
        RenderedLine {
            segments: prepared_segments(line_text, &ranges_on_line(self.result.ranges(), span)),
            marks: prepared_marks(line_text, show_hints),
        }
    }

    /// The Entry metadata line at the frame's time `now`.
    pub(crate) fn metadata(&self, now: RecencyTime) -> String {
        metadata(self.result.entry(), now)
    }

    /// Whether the Details pane numbers this Entry's lines: only a Kind Text
    /// Entry is numbered.
    pub(crate) fn numbers_lines(&self) -> bool {
        self.result.entry().kind() == Kind::Text
    }

    /// The Details pane's Representation inventory for this Entry.
    pub(crate) fn inventory(&self) -> Vec<InventoryRow> {
        inventory(self.result.entry())
    }

    /// Whether the Entry's content can be pasted back. The Details pane adds
    /// its View-only explanation when it cannot.
    pub(crate) fn is_restorable(&self) -> bool {
        self.result.entry().is_restorable()
    }
}

/// The first `chars` characters of `text`, stopping at their boundary. A text
/// with no more than `chars` characters is kept whole.
fn char_window(text: &str, chars: usize) -> &str {
    match text.char_indices().nth(chars) {
        Some((offset, _)) => &text[..offset],
        None => text,
    }
}

/// One result's prepared History row: the borrowed bold/plain segments and the
/// White-space hint marks over only the prefix of the result's
/// CRLF-normalised text that the row can paint, and the Entry it paints,
/// whose metadata line is composed beside it.
///
/// The window is what bounds the work: the row is single-line and truncated,
/// so preparing the whole Display text would walk characters no pixel can
/// show. The marks are still whole-text indices, which is what the painted
/// galley counts, and the label's galley filter drops any mark past what it
/// shows.
///
/// The value borrows the result's text for the frame in which it is painted
/// and never escapes it; there is no cross-frame prepared cache.
#[derive(Debug)]
pub(crate) struct HistoryRow<'a> {
    entry: &'a Entry,
    segments: Vec<PreparedSegment<'a>>,
    marks: Vec<HintMark>,
}

impl<'a> HistoryRow<'a> {
    /// Prepares one result for the History pane, over the first `window_chars`
    /// characters of its text. The segments and marks are built once, here.
    pub(crate) fn new(result: PickerResult<'a>, hints: bool, window_chars: usize) -> Self {
        let show_hints = white_space_hints_enabled(result.entry(), hints);
        let window = char_window(result.display_text(), window_chars);
        Self {
            entry: result.entry(),
            segments: prepared_segments(window, result.ranges()),
            marks: prepared_marks(window, show_hints),
        }
    }

    /// The row's bold/plain segments, in order, over the painted prefix of the
    /// CRLF-normalised text. Line breaks stay in the segments; the row
    /// replaces each with one space when it builds its label.
    pub(crate) fn segments(&self) -> &[PreparedSegment<'a>] {
        &self.segments
    }

    /// The White-space hint marks over the painted prefix, counted in
    /// characters from the start of the text.
    pub(crate) fn marks(&self) -> &[HintMark] {
        &self.marks
    }

    /// The Entry metadata line at the frame's time `now`.
    pub(crate) fn metadata(&self, now: RecencyTime) -> String {
        metadata(self.entry, now)
    }

    /// Whether the Entry's content can be pasted back, which picks the
    /// Highlight band's tone.
    pub(crate) fn is_restorable(&self) -> bool {
        self.entry.is_restorable()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use rappel_core::{
        Bundle, Capture, CapturedContent, ContentFingerprint, Entry, FilterMode, FormatRole, Kind,
        MatchRange, Picker, RecencyTime, Representation, Settings,
    };

    use crate::line_window::LineIndex;

    use super::{
        HINT_GLYPH, HighlightedEntry, HintMark, HistoryRow, InventoryRow, PreparedSegment,
        RenderedEntry, RenderedLine, TAB_HINT_GLYPH, age, format_size, gutter_digit_count,
        history_window_chars, inventory, marks_within, metadata, prepared_segments,
    };

    #[test]
    fn size_uses_binary_units_to_one_decimal_and_drops_a_zero_fraction() {
        // Each pinned value is the unit's own multiple, not the formatter's
        // arithmetic: 1 KiB = 1024, 1.5 KiB = 1536, 45 KiB = 46080,
        // 1.5 MiB = 1.5 × 1024² = 1572864 and 1 GiB = 1024³ = 1073741824.
        // The last two pins are one byte below a unit and round up to it.
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1024), "1 KiB");
        assert_eq!(format_size(1536), "1.5 KiB");
        assert_eq!(format_size(46080), "45 KiB");
        assert_eq!(format_size(1_048_575), "1 MiB");
        assert_eq!(format_size(1572864), "1.5 MiB");
        assert_eq!(format_size(1073741824), "1 GiB");
        assert_eq!(format_size(1_073_741_823), "1 GiB");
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

    /// The one Entry a capture left in History. Non-text Entries are built
    /// through the public capture surface: the Display text, Kind, Bundle and
    /// File count are what a platform adapter hands the core.
    fn captured_content(
        display: &str,
        kind: Kind,
        bundle: Bundle,
        file_count: Option<usize>,
    ) -> Picker {
        let mut picker = Picker::new(&Settings::default());
        picker.capture(Capture::from_content(
            CapturedContent::new(
                display,
                kind,
                bundle,
                file_count,
                ContentFingerprint::of_display_text(display),
            ),
            at(1),
        ));
        picker
    }

    fn entry_of(picker: &Picker) -> &Entry {
        picker
            .highlighted()
            .expect("a captured entry is highlighted")
            .entry()
    }

    #[test]
    fn metadata_records_a_text_entrys_format_count() {
        // "ab\ncd" is 5 bytes. The one recorded format holds no retained block
        // but is charged its 14-byte label, so the Entry holds 5 + 14 = 19.
        let picker = captured_content(
            "ab\ncd",
            Kind::Text,
            Bundle::new(vec![Representation::with_role(
                13,
                "CF_UNICODETEXT",
                Some(5),
                None,
                FormatRole::Content,
            )]),
            None,
        );
        let entry = entry_of(&picker);
        assert_eq!(entry.held_size(), 19);
        assert_eq!(
            metadata(entry, at(121)),
            "2m ago · 2 lines · 5 chars · 1 format · 19 B"
        );
    }

    #[test]
    fn metadata_ends_with_a_view_only_marker_and_leaves_out_retained_bytes() {
        // A marker makes the Entry View-only even though it retains its 4-byte
        // DWORD. The label and the Display text are 28 bytes each, so the line
        // reports 28 + 28 = 56, not the 56 + 4 = 60 that `byte_len` charges.
        let marker = "CanIncludeInClipboardHistory";
        let picker = captured_content(
            marker,
            Kind::Other,
            Bundle::new(vec![Representation::with_role(
                1,
                marker,
                Some(4),
                Some(Arc::from(vec![0u8, 0, 0, 0])),
                FormatRole::Marker,
            )]),
            None,
        );
        let entry = entry_of(&picker);
        assert_eq!(
            entry.held_size(),
            56,
            "the retained marker block is excluded"
        );
        assert_eq!(entry.byte_len(), 60, "the retained DWORD is still charged");
        assert_eq!(
            metadata(entry, at(121)),
            "2m ago · 1 format · 56 B · view only"
        );
    }

    #[test]
    fn metadata_composes_an_image_entrys_format_count_and_size() {
        // "\u{f4e5} Image: 32×32, PNG" is 22 bytes: the 3-byte glyph plus
        // 1-byte space prefix, then 6 (Image:) + 1 (space) + 2 (32) +
        // 2 (×) + 2 (32) + 1 (,) + 1 (space) + 3 (PNG). The first format
        // takes its 3-byte "PNG" label plus 1536 retained bytes; the other two
        // take their 6-byte and 9-byte labels only:
        // 22 + 1539 + 6 + 9 = 1576, which one decimal place reports as
        // "1.5 KiB".
        let picker = captured_content(
            "\u{f4e5} Image: 32×32, PNG",
            Kind::Image,
            Bundle::new(vec![
                Representation::with_role(
                    49354,
                    "PNG",
                    Some(1536),
                    Some(Arc::from(vec![0u8; 1536])),
                    FormatRole::Content,
                ),
                Representation::with_role(8, "CF_DIB", None, None, FormatRole::Content),
                Representation::with_role(49355, "image/png", None, None, FormatRole::Content),
            ]),
            None,
        );
        assert_eq!(
            metadata(entry_of(&picker), at(121)),
            "2m ago · 3 formats · 1.5 KiB"
        );
    }

    #[test]
    fn metadata_composes_an_other_entrys_format_count_and_size() {
        // The Display text is 11 bytes. The first format takes its 11-byte
        // label plus 51 retained bytes; the second takes its 14-byte label
        // only: 11 + (11 + 51) + 14 = 87.
        let picker = captured_content(
            "SomeAppData",
            Kind::Other,
            Bundle::new(vec![
                Representation::with_role(
                    49152,
                    "SomeAppData",
                    Some(51),
                    Some(Arc::from(vec![0u8; 51])),
                    FormatRole::Content,
                ),
                Representation::with_role(49153, "AnotherAppData", None, None, FormatRole::Content),
            ]),
            None,
        );
        assert_eq!(
            metadata(entry_of(&picker), at(121)),
            "2m ago · 2 formats · 87 B"
        );
    }

    #[test]
    fn metadata_pluralises_every_count() {
        // One line, one character and one format: "a" is 1 byte and its
        // 7-byte "CF_TEXT" label is charged, so the Entry holds 8.
        let one = captured_content(
            "a",
            Kind::Text,
            Bundle::new(vec![Representation::with_role(
                1,
                "CF_TEXT",
                Some(1),
                None,
                FormatRole::Content,
            )]),
            None,
        );
        assert_eq!(
            metadata(entry_of(&one), at(121)),
            "2m ago · 1 line · 1 char · 1 format · 8 B"
        );
        // Two lines and two characters: "a\n" is 2 bytes.
        let two = captured("a\n");
        assert_eq!(
            metadata(entry_of(&two), at(121)),
            "2m ago · 2 lines · 2 chars · 2 B"
        );
        // Two formats: the 1-byte "a" with its 7-byte and 10-byte labels is
        // 1 + 7 + 10 = 18.
        let two_formats = captured_content(
            "a",
            Kind::Text,
            Bundle::new(vec![
                Representation::with_role(1, "CF_TEXT", Some(1), None, FormatRole::Content),
                Representation::with_role(7, "CF_OEMTEXT", Some(1), None, FormatRole::Content),
            ]),
            None,
        );
        assert_eq!(
            metadata(entry_of(&two_formats), at(121)),
            "2m ago · 1 line · 1 char · 2 formats · 18 B"
        );
        // One file: "\u{f4a5} File:\n/tmp/a.txt" is 20 bytes (the 3-byte glyph
        // plus 1-byte space prefix, then "File:" 5, break 1, path 10), and its
        // 8-byte label with the same 10 retained bytes follows:
        // 20 + 8 + 10 = 38.
        let one_file = captured_content(
            "\u{f4a5} File:\n/tmp/a.txt",
            Kind::Files,
            Bundle::new(vec![Representation::with_role(
                15,
                "CF_HDROP",
                Some(10),
                Some(Arc::from(vec![0u8; 10])),
                FormatRole::Content,
            )]),
            Some(1),
        );
        assert_eq!(
            metadata(entry_of(&one_file), at(121)),
            "2m ago · 1 file · 1 format · 38 B"
        );
        // Two files: "\u{f4a5} Files:\n/tmp/a.txt\n/tmp/b.txt" is 32 bytes (the
        // 3-byte glyph plus 1-byte space prefix, then "Files:" 6, break 1, the
        // first path 10, break 1 and the second path 10), and its 8-byte label
        // with the same 24 retained bytes follows: 32 + 8 + 24 = 64.
        let two_files = captured_content(
            "\u{f4a5} Files:\n/tmp/a.txt\n/tmp/b.txt",
            Kind::Files,
            Bundle::new(vec![Representation::with_role(
                15,
                "CF_HDROP",
                Some(24),
                Some(Arc::from(vec![0u8; 24])),
                FormatRole::Content,
            )]),
            Some(2),
        );
        assert_eq!(
            metadata(entry_of(&two_files), at(121)),
            "2m ago · 2 files · 1 format · 64 B"
        );
    }

    #[test]
    fn metadata_is_composed_beside_the_display_text_not_inside_it() {
        // A View-only Image: "\u{f4e5} Image: CF_BITMAP" is 20 bytes: the
        // 3-byte glyph plus 1-byte space prefix and 6 + 1 + 9 = 16. The 9-byte
        // label is charged, so the line reports 29. The Display text stays the
        // identity a filter searches and a copy takes: no size, no count and no
        // View-only marker enters it.
        let picker = captured_content(
            "\u{f4e5} Image: CF_BITMAP",
            Kind::Image,
            Bundle::new(vec![Representation::with_role(
                2,
                "CF_BITMAP",
                None,
                None,
                FormatRole::Content,
            )]),
            None,
        );
        let entry = entry_of(&picker);
        assert_eq!(entry.display_text(), "\u{f4e5} Image: CF_BITMAP");
        assert!(!entry.display_text().contains("29 B"));
        assert!(!entry.display_text().contains("format"));
        assert!(!entry.display_text().contains("view only"));
        assert_eq!(
            metadata(entry, at(121)),
            "2m ago · 1 format · 29 B · view only"
        );
    }

    #[test]
    fn metadata_shows_no_line_or_character_counts_for_a_rich_text_entry() {
        // The Display text "HTML Format" is 11 bytes. The first format takes
        // its 11-byte label plus a retained 1024-byte block; the second takes
        // its 16-byte label and retains nothing: 11 + (11 + 1024) + 16 = 1062.
        // 1062 / 1024 is 1.037, which one decimal place reports as "1 KiB".
        let picker = captured_content(
            "HTML Format",
            Kind::RichText,
            Bundle::new(vec![
                Representation::with_role(
                    49328,
                    "HTML Format",
                    Some(1035),
                    Some(Arc::from(vec![0u8; 1024])),
                    FormatRole::Content,
                ),
                Representation::with_role(
                    49330,
                    "Rich Text Format",
                    Some(32),
                    None,
                    FormatRole::Content,
                ),
            ]),
            None,
        );
        assert_eq!(
            metadata(entry_of(&picker), at(121)),
            "2m ago · 2 formats · 1 KiB"
        );
    }

    #[test]
    fn metadata_omits_a_zero_format_count_for_a_non_text_entry() {
        // A View-only Image with no recorded format has nothing to count, so
        // the line carries no format segment. "Image" is 5 bytes and no label
        // is held, so the size is 5 B and the marker still comes last.
        let picker = captured_content("Image", Kind::Image, Bundle::default(), None);
        assert_eq!(
            metadata(entry_of(&picker), at(121)),
            "2m ago · 5 B · view only"
        );
    }

    #[test]
    fn metadata_omits_the_file_count_when_the_adapter_parsed_no_list() {
        // "\u{f4a5} File:\n/tmp/a.txt" is 20 bytes (the 3-byte glyph plus
        // 1-byte space prefix, then "File:" 5, break 1, path 10), and its
        // format is charged an 8-byte "CF_HDROP" label plus the same 10
        // retained bytes: 20 + 8 + 10 = 38. No File count was recorded, so the
        // line has no file segment.
        let picker = captured_content(
            "\u{f4a5} File:\n/tmp/a.txt",
            Kind::Files,
            Bundle::new(vec![Representation::with_role(
                15,
                "CF_HDROP",
                Some(10),
                Some(Arc::from(vec![0u8; 10])),
                FormatRole::Content,
            )]),
            None,
        );
        assert_eq!(
            metadata(entry_of(&picker), at(121)),
            "2m ago · 1 format · 38 B"
        );
    }

    #[test]
    fn metadata_of_a_bundleless_text_capture_has_no_format_or_file_count() {
        // A text-only capture records no format and no file list, so its line
        // carries the age, the Line and character counts and the held bytes;
        // the exact line proves neither a format nor a file count appears.
        let picker = captured("hello");
        assert_eq!(
            metadata(entry_of(&picker), at(121)),
            "2m ago · 1 line · 5 chars · 5 B"
        );
    }

    #[test]
    fn metadata_composes_the_age_the_line_count_and_the_character_count() {
        let ab_picker = captured("ab");
        assert_eq!(
            metadata(entry_of(&ab_picker), at(3)),
            "2s ago · 1 line · 2 chars · 2 B"
        );
        // A Windows line break counts as one character and one line break, so
        // "a\r\nb" is three characters and two lines, held as four bytes.
        let windows_picker = captured("a\r\nb");
        assert_eq!(
            metadata(entry_of(&windows_picker), at(3)),
            "2s ago · 2 lines · 3 chars · 4 B"
        );
        let multiline_picker = captured("a\nb\n");
        assert_eq!(
            metadata(entry_of(&multiline_picker), at(3)),
            "2s ago · 3 lines · 4 chars · 4 B"
        );
    }

    #[test]
    fn metadata_counts_a_trailing_break_as_a_final_empty_line() {
        let picker = captured("a\n");
        assert_eq!(
            metadata(entry_of(&picker), at(3)),
            "2s ago · 2 lines · 2 chars · 2 B"
        );
    }

    /// The three column strings of one inventory line, so the assertions read
    /// as the painted columns rather than as a joined string.
    fn row(label: &str, size: &str, state: &str) -> InventoryRow {
        InventoryRow {
            label: label.to_owned(),
            size: size.to_owned(),
            state: state.to_owned(),
        }
    }

    #[test]
    fn inventory_lists_every_representation_in_recorded_order_with_its_state() {
        // Three recorded formats in recorded order, with two states: the first
        // and last retain their blocks, the middle one was never read. Each
        // row's size is the recorded byte length, through the same IEC
        // formatter the metadata line uses: 1024 is one KiB, 45 000 bytes is
        // 43.9 KiB at one decimal place and 1023 below one KiB stays plain.
        let picker = captured_content(
            "Image: 32×32, PNG",
            Kind::Image,
            Bundle::new(vec![
                Representation::with_role(
                    49354,
                    "PNG",
                    Some(1024),
                    Some(Arc::from(vec![0u8; 1024])),
                    FormatRole::Content,
                ),
                Representation::with_role(8, "CF_DIB", Some(45_000), None, FormatRole::Content),
                Representation::with_role(
                    2,
                    "CF_BITMAP",
                    Some(1023),
                    Some(Arc::from(vec![0u8; 1023])),
                    FormatRole::Content,
                ),
            ]),
            None,
        );
        assert_eq!(
            inventory(entry_of(&picker)),
            vec![
                row("PNG", "1 KiB", "retained"),
                row("CF_DIB", "43.9 KiB", "not retained"),
                row("CF_BITMAP", "1023 B", "retained"),
            ]
        );
    }

    #[test]
    fn inventory_reports_an_unknown_size_instead_of_guessing() {
        // The first format reported no size and holds no block, so its size
        // column says so rather than guessing from anything else. The second
        // retains its block and reports the size the platform recorded for it.
        let picker = captured_content(
            "Image: CF_BITMAP",
            Kind::Image,
            Bundle::new(vec![
                Representation::with_role(2, "CF_BITMAP", None, None, FormatRole::Content),
                Representation::with_role(
                    49354,
                    "PNG",
                    Some(1024),
                    Some(Arc::from(vec![0u8; 1024])),
                    FormatRole::Content,
                ),
            ]),
            None,
        );
        assert_eq!(
            inventory(entry_of(&picker)),
            vec![
                row("CF_BITMAP", "size unknown", "not retained"),
                row("PNG", "1 KiB", "retained"),
            ]
        );
    }

    #[test]
    fn inventory_of_an_entry_with_an_empty_bundle_is_empty() {
        // A text-only capture, as on Linux, records no format, so the
        // inventory has no line at all: no placeholder stands in for a Bundle
        // that is not there.
        let picker = captured("ab");
        assert!(entry_of(&picker).bundle().is_empty());
        assert!(inventory(entry_of(&picker)).is_empty());
    }

    #[test]
    fn inventory_lists_a_dataobject_reference_like_any_other_representation() {
        // DataObject is the OLE clipboard reference that content identity
        // ignores, but only identity does: its Representation is still a
        // normal inventory row with its recorded label, size and state.
        let picker = captured_content(
            "PNG, DataObject",
            Kind::Other,
            Bundle::new(vec![
                Representation::with_role(
                    0xC000,
                    "PNG",
                    Some(1024),
                    Some(Arc::from(vec![0u8; 1024])),
                    FormatRole::Content,
                ),
                Representation::with_role(
                    0xC001,
                    "DataObject",
                    Some(8),
                    Some(Arc::from([1u8, 2, 3, 4, 5, 6, 7, 8])),
                    FormatRole::Content,
                )
                .with_process_local_reference(),
            ]),
            None,
        );
        let entry = entry_of(&picker);
        assert_eq!(
            inventory(entry),
            vec![
                row("PNG", "1 KiB", "retained"),
                row("DataObject", "8 B", "retained"),
            ]
        );
    }

    fn rendered_of(picker: &Picker, hints: bool) -> RenderedEntry<'_> {
        highlighted_of(picker, hints).rendered()
    }

    fn highlighted_of(picker: &Picker, hints: bool) -> HighlightedEntry<'_> {
        let result = picker
            .highlighted()
            .expect("a captured entry is highlighted");
        HighlightedEntry::new(result, hints)
    }

    /// The Logical lines a picker's highlighted Entry holds, prepared one by
    /// one as the Details pane would prepare its window.
    struct PreparedLines<'a> {
        lines: Vec<RenderedLine<'a>>,
        line_count: usize,
    }

    impl<'a> std::ops::Deref for PreparedLines<'a> {
        type Target = Vec<RenderedLine<'a>>;

        fn deref(&self) -> &Self::Target {
            &self.lines
        }
    }

    impl PreparedLines<'_> {
        fn line_count(&self) -> usize {
            self.line_count
        }
    }

    fn rendered_lines_of(picker: &Picker, hints: bool) -> PreparedLines<'_> {
        let highlighted = highlighted_of(picker, hints);
        let index = LineIndex::new(highlighted.text());
        PreparedLines {
            lines: (0..index.line_count())
                .map(|line| highlighted.line(&index, line))
                .collect(),
            line_count: highlighted.line_count(),
        }
    }

    fn history_row_of(picker: &Picker, hints: bool, window_chars: usize) -> HistoryRow<'_> {
        let result = picker
            .highlighted()
            .expect("a captured entry is highlighted");
        HistoryRow::new(result, hints, window_chars)
    }

    /// The characters the row's segments prepare.
    fn prepared_chars(segments: &[PreparedSegment<'_>]) -> usize {
        segments
            .iter()
            .map(|segment| segment.text.chars().count())
            .sum()
    }

    /// The text the row's segments prepare, concatenated: the characters its
    /// label is built from.
    fn painted_text(row: &HistoryRow<'_>) -> String {
        row.segments().iter().map(|segment| segment.text).collect()
    }

    #[test]
    fn the_history_window_is_measured_in_the_faces_character_pitch() {
        // The bundled face is monospaced with a pitch of roughly 0.6 em, which
        // is about 7.8 points at the row's Body size. 230 / 7.8 is 29.487, so
        // 30 characters fit, plus one of slack; 320 / 7.8 is 41.02, so 42 fit,
        // plus one.
        assert_eq!(history_window_chars(230.0, 7.8), 31);
        assert_eq!(history_window_chars(320.0, 7.8), 43);
        // A partition narrower than one character still prepares the first
        // character rather than nothing.
        assert_eq!(history_window_chars(0.0, 7.8), 1);
        assert_eq!(history_window_chars(-12.0, 7.8), 1);
        // A non-finite width saturates instead of panicking on the slack.
        assert_eq!(history_window_chars(f32::INFINITY, 7.8), usize::MAX);
    }

    #[test]
    fn a_non_positive_advance_falls_back_to_one_point_without_dividing_by_zero() {
        // A measured face always has a positive pitch, but a zero or inverted
        // measurement must still yield a finite window. One-point cells paint
        // 230 characters here; the slack keeps the window above them.
        assert_eq!(history_window_chars(230.0, 0.0), 231);
        assert_eq!(history_window_chars(230.0, -1.0), 231);
    }

    #[test]
    fn a_huge_history_row_prepares_only_the_window_it_can_paint() {
        let window = history_window_chars(320.0, 7.8);
        let text = "a".repeat(100_000);
        let picker = captured(&text);
        let row = history_row_of(&picker, true, window);
        assert!(!row.segments().is_empty(), "the row prepared no segments");
        let painted = prepared_chars(row.segments());
        assert!(
            painted <= window,
            "the row prepared {painted} characters, past its {window}-character window"
        );
        assert!(
            painted < 100_000,
            "the row prepared the whole {painted}-character text"
        );
        // One character per pitch of the window, plus the slack character.
        assert_eq!(painted, window);
    }

    #[test]
    fn a_huge_whitespace_history_row_prepares_only_the_window_of_marks() {
        let window = history_window_chars(320.0, 7.8);
        let text = " ".repeat(100_000);
        let picker = captured(&text);
        let row = history_row_of(&picker, true, window);
        assert!(!row.marks().is_empty(), "the row prepared no marks");
        assert!(
            row.marks().len() <= window,
            "the row prepared {} marks, past its {window}-character window",
            row.marks().len()
        );
        assert!(
            marks_within(row.marks(), window).eq(row.marks()),
            "a prepared mark falls outside the window"
        );
    }

    #[test]
    fn the_history_window_stops_on_a_character_boundary() {
        // A window of one character must keep the whole first character, never
        // a partial UTF-8 sequence: the emoji is four bytes on its own.
        let emoji = captured("😀ab");
        let row = history_row_of(&emoji, true, 1);
        assert_eq!(painted_text(&row), "😀");
        // The same slice for a combining sequence keeps its base character
        // whole; the mark is a character of its own, past the window.
        let combining = captured("e\u{0301}ab");
        let row = history_row_of(&combining, true, 1);
        assert_eq!(painted_text(&row), "e");
        // A window past the whole text keeps all of it.
        let row = history_row_of(&emoji, true, 99);
        assert_eq!(painted_text(&row), "😀ab");
    }

    #[test]
    fn a_normal_history_row_prepares_what_the_stretched_rendering_does() {
        // A window wider than the text leaves the whole text in view, so the
        // History row must prepare exactly the stretched rendering's segments
        // and marks: normal rows paint as they always did.
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("a\r\nb cd\te", at(1)));
        picker.set_query("cd");
        let stretched = rendered_of(&picker, true);
        let row = history_row_of(&picker, true, history_window_chars(1024.0, 7.8));
        assert_eq!(row.segments(), stretched.segments());
        assert_eq!(row.marks(), stretched.marks());
    }

    #[test]
    fn rendered_entry_numbers_lines_for_text_entries_only() {
        // Only a Kind Text Entry is numbered. A non-text Entry stays unnumbered
        // even when its Display text spans lines, as a multi-path Files copy
        // does.
        let text = captured("alpha");
        assert!(highlighted_of(&text, false).numbers_lines());
        for kind in [Kind::RichText, Kind::Image, Kind::Other] {
            let picker = captured_content("summary", kind, Bundle::default(), None);
            assert!(
                !highlighted_of(&picker, false).numbers_lines(),
                "{kind:?} is numbered like a text Entry"
            );
        }
        let files = captured_content(
            "Files:\na.txt\nb.txt",
            Kind::Files,
            Bundle::default(),
            Some(2),
        );
        assert!(
            !highlighted_of(&files, false).numbers_lines(),
            "a multi-line Files Entry is numbered like a text Entry"
        );
    }

    fn non_text_hint_fixtures() -> Vec<(&'static str, Picker)> {
        vec![
            (
                "RichText",
                captured_content("HTML Format", Kind::RichText, Bundle::default(), None),
            ),
            (
                "Image",
                captured_content("Image: 800×600, PNG", Kind::Image, Bundle::default(), None),
            ),
            (
                "Files",
                captured_content(
                    "Files:\na.txt\nb.txt",
                    Kind::Files,
                    Bundle::default(),
                    Some(2),
                ),
            ),
            (
                "Other",
                captured_content("Some App Data", Kind::Other, Bundle::default(), None),
            ),
        ]
    }

    fn all_kind_hint_fixtures() -> Vec<(&'static str, Picker)> {
        let mut fixtures = vec![("Text", captured(" a\tb\n "))];
        fixtures.extend(non_text_hint_fixtures());
        fixtures
    }

    fn assert_no_formatting_hint_marks(picker: &Picker, hints: bool, label: &str) {
        let rendered = rendered_of(picker, hints);
        assert!(
            rendered.marks().is_empty(),
            "{label}: rendered Details entry produced {:?}",
            rendered.marks()
        );
        let lines = rendered_lines_of(picker, hints);
        for (index, line) in lines.iter().enumerate() {
            assert!(
                line.marks().is_empty(),
                "{label}: rendered Details line {index} produced {:?}",
                line.marks()
            );
        }
        let row = history_row_of(picker, hints, history_window_chars(1024.0, 7.8));
        assert!(
            row.marks().is_empty(),
            "{label}: History row produced {:?}",
            row.marks()
        );
    }

    fn assert_hint_marks_on_every_path(
        picker: &Picker,
        expected_rendered: &[HintMark],
        expected_lines: &[&[HintMark]],
    ) {
        let rendered = rendered_of(picker, true);
        assert_eq!(rendered.marks(), expected_rendered);
        let lines = rendered_lines_of(picker, true);
        assert_eq!(lines.len(), expected_lines.len());
        for (index, (line, expected_line)) in lines.iter().zip(expected_lines).enumerate() {
            assert_eq!(
                line.marks(),
                *expected_line,
                "Details line {index} marks differ"
            );
        }
        let row = history_row_of(picker, true, history_window_chars(1024.0, 7.8));
        assert_eq!(row.marks(), expected_rendered);
    }

    #[test]
    fn white_space_hints_mark_text_entries_with_spaces_tabs_and_edges() {
        let picker = captured(" a  \tb ");
        let expected: &[HintMark] = &[
            mark(0, HINT_GLYPH),
            mark(2, HINT_GLYPH),
            mark(3, HINT_GLYPH),
            mark(4, TAB_HINT_GLYPH),
            mark(6, HINT_GLYPH),
        ];
        assert_hint_marks_on_every_path(&picker, expected, &[expected]);
    }

    #[test]
    fn white_space_hints_mark_whitespace_only_text_entries() {
        let picker = captured(" \t ");
        let expected: &[HintMark] = &[
            mark(0, HINT_GLYPH),
            mark(1, TAB_HINT_GLYPH),
            mark(2, HINT_GLYPH),
        ];
        assert_hint_marks_on_every_path(&picker, expected, &[expected]);
    }

    #[test]
    fn white_space_hints_mark_text_line_content_but_not_line_breaks() {
        let picker = captured("a \nb ");
        let expected: &[HintMark] = &[mark(1, HINT_GLYPH), mark(4, HINT_GLYPH)];
        let first_line: &[HintMark] = &[mark(1, HINT_GLYPH)];
        let second_line: &[HintMark] = &[mark(1, HINT_GLYPH)];
        assert_hint_marks_on_every_path(&picker, expected, &[first_line, second_line]);
    }

    #[test]
    fn white_space_hints_do_not_mark_non_text_entries() {
        for (label, picker) in non_text_hint_fixtures() {
            assert_no_formatting_hint_marks(&picker, true, label);
        }
    }

    #[test]
    fn disabled_white_space_hints_leave_every_kind_unmarked() {
        for (label, picker) in all_kind_hint_fixtures() {
            assert_no_formatting_hint_marks(&picker, false, label);
        }
    }

    #[test]
    fn prepared_segments_carry_the_filters_matches() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("abcdef", at(1)));
        picker.set_query("cd");
        let rendered = rendered_of(&picker, false);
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
        let rendered = rendered_of(&picker, true);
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
        let rendered = rendered_of(&picker, false);
        assert!(rendered.marks().is_empty());
    }

    #[test]
    fn prepared_visible_hints_mark_spaces_with_the_space_glyph() {
        let picker = captured(" a ");
        let rendered = rendered_of(&picker, true);
        assert_eq!(
            rendered.marks(),
            &[mark(0, HINT_GLYPH), mark(2, HINT_GLYPH)]
        );
    }

    #[test]
    fn prepared_visible_hints_mark_tabs_with_the_tab_glyph() {
        let picker = captured("\t a");
        let rendered = rendered_of(&picker, true);
        assert_eq!(
            rendered.marks(),
            &[mark(0, TAB_HINT_GLYPH), mark(1, HINT_GLYPH)]
        );
    }

    #[test]
    fn prepared_visible_hints_mark_other_whitespace_with_the_space_glyph() {
        let picker = captured("a\u{a0}b");
        let rendered = rendered_of(&picker, true);
        assert_eq!(rendered.marks(), &[mark(1, HINT_GLYPH)]);
    }

    #[test]
    fn prepared_visible_hints_mark_a_mixed_run_character_by_character() {
        let picker = captured(" a\tb\n\u{a0}");
        let rendered = rendered_of(&picker, true);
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
        let rendered = rendered_of(&picker, true);
        assert_eq!(
            rendered.marks(),
            &[mark(1, HINT_GLYPH), mark(4, HINT_GLYPH)]
        );
    }

    #[test]
    fn prepared_mark_indices_count_characters_not_bytes() {
        let picker = captured("a\u{a0}\tb ");
        let rendered = rendered_of(&picker, true);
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
        let rendered = rendered_of(&picker, true);
        assert_eq!(rendered.marks(), &[mark(1, HINT_GLYPH)]);
    }

    #[test]
    fn rendered_lines_keep_a_single_line_whole() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("ab cd", at(1)));
        picker.set_query("cd");
        let lines = rendered_lines_of(&picker, false);
        assert_eq!(lines.line_count(), 1);
        assert_eq!(lines.len(), 1);
        assert_eq!(
            lines[0].segments(),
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
        assert!(lines[0].marks().is_empty());
    }

    #[test]
    fn rendered_lines_keep_a_trailing_empty_line() {
        let picker = captured("ab\n");
        let lines = rendered_lines_of(&picker, false);
        assert_eq!(lines.line_count(), 2);
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0].segments(),
            &[PreparedSegment {
                text: "ab",
                bold: false
            }]
        );
        assert!(lines[1].segments().is_empty());
        assert!(lines[1].marks().is_empty());
    }

    #[test]
    fn rendered_lines_keep_adjacent_empty_lines() {
        let picker = captured("a\n\nb");
        let lines = rendered_lines_of(&picker, false);
        assert_eq!(lines.line_count(), 3);
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[0].segments(),
            &[PreparedSegment {
                text: "a",
                bold: false
            }]
        );
        assert!(lines[1].segments().is_empty());
        assert!(lines[1].marks().is_empty());
        assert_eq!(
            lines[2].segments(),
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
        let lines = rendered_lines_of(&picker, false);
        assert_eq!(
            lines[0].segments(),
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
            lines[1].segments(),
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
    fn rendered_lines_do_not_split_on_a_lone_carriage_return() {
        // Capture keeps the raw text and only `\r\n` folds to `\n`, so a lone
        // `\r` is ordinary content and never splits a line.
        let picker = captured("a\rb");
        let lines = rendered_lines_of(&picker, true);
        assert_eq!(lines.line_count(), 1);
        assert_eq!(lines.len(), 1);
        assert_eq!(
            lines[0].segments(),
            &[PreparedSegment {
                text: "a\rb",
                bold: false
            }]
        );
        assert!(lines[0].marks().is_empty());
    }

    #[test]
    fn rendered_lines_carry_the_line_count_of_the_entry() {
        let trailing_picker = captured("a\n");
        let trailing = rendered_lines_of(&trailing_picker, false);
        assert_eq!(trailing.line_count(), 2);
        assert_eq!(trailing.len(), 2);
        let windows_picker = captured("a\r\nb");
        let windows = rendered_lines_of(&windows_picker, false);
        assert_eq!(windows.line_count(), 2);
        assert_eq!(windows.len(), 2);
        let single_picker = captured("ab");
        let single = rendered_lines_of(&single_picker, false);
        assert_eq!(single.line_count(), 1);
        assert_eq!(single.len(), 1);
    }

    #[test]
    fn rendered_lines_reconstruct_the_normalised_text() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("a\r\nb cd", at(1)));
        picker.set_query("cd");
        let lines = rendered_lines_of(&picker, true);
        let rebuilt = lines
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
        let lines = rendered_lines_of(&picker, true);
        assert_eq!(
            lines[0].marks(),
            &[mark(0, HINT_GLYPH), mark(2, HINT_GLYPH)]
        );
        assert_eq!(lines[1].marks(), &[mark(0, HINT_GLYPH)]);
    }

    #[test]
    fn rendered_lines_restart_their_mark_indices_on_each_line() {
        let picker = captured(" a\nb \nc\t");
        let lines = rendered_lines_of(&picker, true);
        assert_eq!(lines[0].marks(), &[mark(0, HINT_GLYPH)]);
        assert_eq!(lines[1].marks(), &[mark(1, HINT_GLYPH)]);
        assert_eq!(lines[2].marks(), &[mark(1, TAB_HINT_GLYPH)]);
    }

    #[test]
    fn rendered_lines_keep_a_whitespace_only_line_with_its_marks() {
        let picker = captured("a\n \t\nb");
        let lines = rendered_lines_of(&picker, true);
        assert!(lines[0].marks().is_empty());
        assert_eq!(
            lines[1].marks(),
            &[mark(0, HINT_GLYPH), mark(1, TAB_HINT_GLYPH)]
        );
        assert!(lines[2].marks().is_empty());
    }

    #[test]
    fn rendered_lines_keep_a_matched_hint_on_its_own_line() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("a\n b", at(1)));
        picker.set_query(" b");
        let lines = rendered_lines_of(&picker, true);
        assert!(lines[0].marks().is_empty());
        assert_eq!(lines[1].marks(), &[mark(0, HINT_GLYPH)]);
        assert_eq!(
            lines[1].segments(),
            &[PreparedSegment {
                text: " b",
                bold: true
            }]
        );
    }

    #[test]
    fn rendered_lines_mark_indices_count_characters_not_bytes() {
        let picker = captured("a\u{a0}\t😀\nb ");
        let lines = rendered_lines_of(&picker, true);
        assert_eq!(lines.line_count(), 2);
        assert_eq!(
            lines[0].marks(),
            &[mark(1, HINT_GLYPH), mark(2, TAB_HINT_GLYPH)]
        );
        assert_eq!(lines[1].marks(), &[mark(1, HINT_GLYPH)]);
    }

    #[test]
    fn rendered_lines_hidden_hints_have_no_marks() {
        let picker = captured(" a\tb\n\u{a0}");
        let lines = rendered_lines_of(&picker, false);
        assert_eq!(lines.len(), 2);
        for line in lines.iter() {
            assert!(line.marks().is_empty());
        }
    }

    #[test]
    fn a_line_prepares_only_its_own_text() {
        const LINES: usize = 1_000;
        let text = (0..LINES)
            .map(|number| format!("line{number:04}"))
            .collect::<Vec<_>>()
            .join("\n");
        let picker = captured(&text);
        let highlighted = highlighted_of(&picker, false);
        let index = LineIndex::new(highlighted.text());
        let painted: String = highlighted
            .line(&index, 700)
            .segments()
            .iter()
            .map(|segment| segment.text)
            .collect();
        assert_eq!(painted, "line0700");
    }

    #[test]
    fn a_match_on_a_line_bolds_only_that_line() {
        // The whole-text ranges are byte offsets into the Entry's text, so a
        // line's segments must take only the ranges clipped to its own span.
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("aa\nbb\ncc", at(1)));
        picker.set_query("bb");
        let highlighted = highlighted_of(&picker, false);
        let index = LineIndex::new(highlighted.text());
        let first = highlighted.line(&index, 0);
        assert!(
            first.segments().iter().all(|segment| !segment.bold),
            "a Match on the second line bolded the first: {:?}",
            first.segments()
        );
        assert_eq!(
            highlighted.line(&index, 1).segments(),
            &[PreparedSegment {
                text: "bb",
                bold: true
            }]
        );
    }

    #[test]
    fn a_match_crossing_a_break_keeps_its_bold_on_both_lines() {
        let mut picker = Picker::new(&Settings {
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        });
        picker.capture(Capture::new("ab\ncd", at(1)));
        picker.set_query("b\nc");
        let highlighted = highlighted_of(&picker, false);
        let index = LineIndex::new(highlighted.text());
        assert_eq!(
            highlighted.line(&index, 0).segments(),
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
            highlighted.line(&index, 1).segments(),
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
}
