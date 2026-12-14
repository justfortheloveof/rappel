//! The Details pane's Logical-line model: where each line sits in the Entry's
//! Display text, and how tall it paints. Pure geometry, with no framework
//! types, so the pane can place its visible window without laying out or
//! walking the lines it cannot show.

use rappel_core::EntryId;

/// The byte boundaries of one Entry's Logical lines in its CRLF-normalised
/// Display text: where each line starts and how many characters it holds
/// before its break. Line `i` spans `starts[i]..ends(i)`, where the end is the
/// next line's start minus its one-byte break, or the text's length for the
/// final line; a trailing break therefore leaves a final empty line.
///
/// Built by one walk of the text when the Highlighted entry changes, so the
/// pane can find a line's span without walking the text again each frame. The
/// byte offsets fit a `u32` because Display text is bounded by the Read
/// ceiling.
#[derive(Debug)]
pub(crate) struct LineIndex {
    starts: Vec<u32>,
    chars: Vec<u32>,
    text_len: u32,
}

impl LineIndex {
    /// Indexes `text` at its `\n` breaks only. The text is CRLF-normalised, so
    /// a lone `\r` is ordinary content and never starts a line.
    pub(crate) fn new(text: &str) -> Self {
        let mut starts = vec![0u32];
        let mut chars = Vec::new();
        let mut line_chars = 0u32;
        for (offset, ch) in text.char_indices() {
            if ch == '\n' {
                chars.push(line_chars);
                starts.push((offset + 1) as u32);
                line_chars = 0;
            } else {
                line_chars += 1;
            }
        }
        chars.push(line_chars);
        Self {
            starts,
            chars,
            text_len: text.len() as u32,
        }
    }

    /// The number of Logical lines: one per break, plus the final line.
    pub(crate) fn line_count(&self) -> usize {
        self.starts.len()
    }

    /// The byte span of `line` in `text`, without its break.
    pub(crate) fn span(&self, text: &str, line: usize) -> std::ops::Range<usize> {
        let start = self.starts[line] as usize;
        let end = if line + 1 < self.starts.len() {
            self.starts[line + 1] as usize - 1
        } else {
            self.text_len as usize
        };
        debug_assert!(
            end <= text.len(),
            "the index and the text it was built from agree"
        );
        start..end
    }

    /// The characters on `line`, without its break: the count that sets the
    /// line's character-grid height estimate.
    pub(crate) fn char_len(&self, line: usize) -> usize {
        self.chars[line] as usize
    }
}

/// The text metrics a line's height estimate needs: the width the text wraps
/// in, the face's painted line height, and its character pitch, all in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LineMetrics {
    pub(crate) width: f32,
    pub(crate) row_height: f32,
    pub(crate) char_advance: f32,
}

/// The Details pane's per-Logical-line geometry for one Highlighted entry at
/// one set of text metrics: the line index and every line's painted height. A
/// line keeps the height it took when it was last painted; until then its
/// height is estimated from its character count, packed into the monospaced
/// face's columns, which is the least it can take.
///
/// A Fenwick tree over the heights keeps three operations cheap for a huge
/// Entry: recording a painted line's height, the height of the lines above a
/// line, and finding the line under a scroll offset. The pane never walks
/// every line to place its window.
///
/// The model is rebuilt when the Highlighted entry or the text metrics change.
/// Nothing else depends on the frame: the pane records each painted line's
/// height and the next frame's window and scroll extent follow from it.
pub(crate) struct LineGeometry {
    entry: EntryId,
    metrics: LineMetrics,
    index: LineIndex,
    heights: HeightTree,
}

impl LineGeometry {
    /// Builds the model for `entry`'s Display text at `metrics`.
    pub(crate) fn new(entry: EntryId, text: &str, metrics: LineMetrics) -> Self {
        let index = LineIndex::new(text);
        let heights = (0..index.line_count())
            .map(|line| estimated_height(index.char_len(line), metrics))
            .collect();
        Self {
            entry,
            metrics,
            index,
            heights: HeightTree::new(heights),
        }
    }

    /// The model `slot` holds for `entry` at `metrics`, built or rebuilt when
    /// either changed: a new Entry has new lines, and new metrics re-wrap every
    /// line. The caller states the inputs once whether or not the model exists.
    pub(crate) fn in_slot<'a>(
        slot: &'a mut Option<Self>,
        entry: EntryId,
        text: &str,
        metrics: LineMetrics,
    ) -> &'a mut Self {
        let geometry = slot.get_or_insert_with(|| Self::new(entry, text, metrics));
        if geometry.entry != entry || geometry.metrics != metrics {
            *geometry = Self::new(entry, text, metrics);
        }
        geometry
    }

    /// The line count the model indexes. The pane draws it beside the Entry's
    /// cached Line count, and the two must agree.
    pub(crate) fn line_count(&self) -> usize {
        self.index.line_count()
    }

    /// The Entry's line boundaries.
    pub(crate) fn index(&self) -> &LineIndex {
        &self.index
    }

    /// The first line whose bottom edge is past `offset`, so the line the
    /// scroll viewport's top edge cuts, or the line count when the offset is
    /// past the whole text.
    pub(crate) fn first_line(&self, offset: f32) -> usize {
        self.heights.line_at(offset)
    }

    /// The height of the lines above `line`: where the line starts in the
    /// scroll content.
    pub(crate) fn offset_of(&self, line: usize) -> f32 {
        self.heights.prefix(line)
    }

    /// The whole text's estimated-plus-measured height.
    pub(crate) fn total(&self) -> f32 {
        self.heights.prefix(self.line_count())
    }

    /// Records the height `line` actually took when painted, replacing its
    /// estimate in the next frame's window and scroll extent.
    pub(crate) fn record(&mut self, line: usize, height: f32) {
        self.heights.set(line, height);
    }
}

/// Per-line heights in a Fenwick tree, so the pane finds the line under a
/// scroll offset, sums the heights above a line and replaces one line's height
/// in logarithmic time rather than walking every line each frame.
struct HeightTree {
    heights: Vec<f32>,
    tree: Vec<f32>,
}

impl HeightTree {
    /// Wraps `heights`, building the tree's partial sums in linear time.
    fn new(heights: Vec<f32>) -> Self {
        let mut tree = vec![0.0; heights.len() + 1];
        for (index, height) in heights.iter().enumerate() {
            tree[index + 1] += height;
            let parent = index + 1 + low_bit(index + 1);
            if parent < tree.len() {
                tree[parent] += tree[index + 1];
            }
        }
        Self { heights, tree }
    }

    /// The sum of the heights before `end`.
    fn prefix(&self, end: usize) -> f32 {
        let mut sum = 0.0;
        let mut index = end.min(self.heights.len());
        while index > 0 {
            sum += self.tree[index];
            index -= low_bit(index);
        }
        sum
    }

    /// The first line whose bottom edge is past `offset`.
    ///
    /// The tree's partial sums climb by binary lifting instead of a walk, so
    /// a viewport past a million unpainted lines costs the same as one past a
    /// dozen. An offset at or past the whole text yields the line count.
    fn line_at(&self, offset: f32) -> usize {
        let count = self.heights.len();
        if count == 0 || offset <= 0.0 {
            return 0;
        }
        let mut line = 0;
        let mut sum = 0.0;
        let mut step = 1usize << (usize::BITS - 1 - count.leading_zeros());
        while step > 0 {
            let next = line + step;
            if next <= count && sum + self.tree[next] <= offset {
                line = next;
                sum += self.tree[next];
            }
            step >>= 1;
        }
        line
    }

    /// Replaces one line's height.
    fn set(&mut self, line: usize, height: f32) {
        debug_assert!(line < self.heights.len(), "a painted line is indexed");
        let delta = height - self.heights[line];
        self.heights[line] = height;
        let mut index = line + 1;
        while index < self.tree.len() {
            self.tree[index] += delta;
            index += low_bit(index);
        }
    }
}

/// The largest power of two dividing `value`; `value` is never zero where the
/// tree calls this.
fn low_bit(value: usize) -> usize {
    value.isolate_lowest_one()
}

/// The least height a Logical line of `chars` characters can take at the
/// metrics' width: the characters packed into monospaced cells, never fewer
/// than one row. The face is monospaced, so this is the character-grid wrap;
/// egui's word wrap only ever adds rows to it, so the estimate is a lower
/// bound: a painted line is never shorter than its estimate, though it may be
/// taller. Tabs and wide fallback glyphs also paint wider than one cell, which
/// keeps the estimate on the low side; only zero-advance clusters can make it
/// high. Either way the estimate positions the window and sets the scroll
/// extent until the line is painted, when its real height replaces it.
///
/// A zero or non-finite pitch falls back to one point so the arithmetic cannot
/// divide by zero.
fn estimated_height(chars: usize, metrics: LineMetrics) -> f32 {
    let advance = if metrics.char_advance.is_finite() {
        metrics.char_advance.max(1.0)
    } else {
        1.0
    };
    let columns = (metrics.width.max(0.0) / advance).floor().max(1.0);
    let rows = (chars as f32 / columns).ceil();
    let rows = if rows.is_finite() { rows.max(1.0) } else { 1.0 };
    rows * metrics.row_height
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rappel_core::{Capture, Picker, RecencyTime, Settings};

    use super::{LineGeometry, LineIndex, LineMetrics, estimated_height};

    fn at(seconds: u64) -> RecencyTime {
        RecencyTime::new(Duration::from_secs(seconds))
    }

    fn captured(text: &str) -> Picker {
        let mut picker = Picker::new(&Settings::default());
        picker.capture(Capture::new(text, at(1)));
        picker
    }

    fn metrics(width: f32, row_height: f32, char_advance: f32) -> LineMetrics {
        LineMetrics {
            width,
            row_height,
            char_advance,
        }
    }

    fn geometry_of(picker: &Picker, metrics: LineMetrics) -> LineGeometry {
        let result = picker
            .highlighted()
            .expect("a captured entry is highlighted");
        LineGeometry::new(result.id(), result.display_text(), metrics)
    }

    #[test]
    fn line_index_counts_a_line_per_break_with_a_final_empty_line() {
        let picker = captured("a\r\nb\nc\n");
        let text = picker
            .highlighted()
            .expect("a captured entry is highlighted")
            .display_text();
        let index = LineIndex::new(text);
        assert_eq!(index.line_count(), 4);
        assert_eq!(index.span(text, 0), 0..1);
        assert_eq!(index.span(text, 1), 2..3);
        assert_eq!(index.span(text, 2), 4..5);
        assert_eq!(index.span(text, 3), 6..6);
        assert_eq!(index.char_len(0), 1);
        assert_eq!(index.char_len(2), 1);
        assert_eq!(index.char_len(3), 0);
    }

    #[test]
    fn line_index_keeps_a_lone_carriage_return_inside_its_line() {
        // Only `\n` starts a line: the Display text is CRLF-normalised, so a
        // lone `\r` is ordinary content.
        let picker = captured("a\rb\nc");
        let text = picker
            .highlighted()
            .expect("a captured entry is highlighted")
            .display_text();
        let index = LineIndex::new(text);
        assert_eq!(index.line_count(), 2);
        assert_eq!(index.span(text, 0), 0..3);
        assert_eq!(index.span(text, 1), 4..5);
        assert_eq!(index.char_len(0), 3);
    }

    #[test]
    fn line_index_models_empty_text_as_one_empty_line() {
        // History drops empty captures, so no pane paints empty text; the
        // index still has to model it as one empty line rather than no line.
        let index = LineIndex::new("");
        assert_eq!(index.line_count(), 1);
        assert_eq!(index.span("", 0), 0..0);
        assert_eq!(index.char_len(0), 0);
    }

    #[test]
    fn a_line_height_estimate_packs_characters_into_monospaced_columns() {
        // An 8-point pitch in 80 points holds 10 characters and every row is
        // 15 points: the eleventh character needs a second row, and an empty
        // line still takes one.
        let at_80 = metrics(80.0, 15.0, 8.0);
        assert_eq!(estimated_height(0, at_80), 15.0);
        assert_eq!(estimated_height(1, at_80), 15.0);
        assert_eq!(estimated_height(10, at_80), 15.0);
        assert_eq!(estimated_height(11, at_80), 30.0);
        assert_eq!(estimated_height(100, at_80), 150.0);
        // A partition narrower than one character still holds one column.
        assert_eq!(estimated_height(1, metrics(0.0, 15.0, 8.0)), 15.0);
        // A non-positive pitch falls back to one point rather than dividing by
        // zero, and a non-finite width saturates to one row.
        assert_eq!(estimated_height(81, metrics(80.0, 15.0, 0.0)), 30.0);
        assert_eq!(estimated_height(81, metrics(80.0, 15.0, -1.0)), 30.0);
        assert_eq!(estimated_height(5, metrics(f32::INFINITY, 15.0, 8.0)), 15.0);
    }

    #[test]
    fn line_geometry_finds_the_line_under_an_offset() {
        // Three one-row lines of 10 points each at 800 points of width.
        let picker = captured("aa\nbb\ncc");
        let geometry = geometry_of(&picker, metrics(800.0, 10.0, 8.0));
        assert_eq!(geometry.line_count(), 3);
        assert_eq!(geometry.total(), 30.0);
        assert_eq!(geometry.offset_of(0), 0.0);
        assert_eq!(geometry.offset_of(2), 20.0);
        assert_eq!(geometry.first_line(0.0), 0);
        assert_eq!(geometry.first_line(9.9), 0);
        assert_eq!(geometry.first_line(10.0), 1);
        assert_eq!(geometry.first_line(19.9), 1);
        assert_eq!(geometry.first_line(20.0), 2);
        assert_eq!(geometry.first_line(30.0), 3);
    }

    #[test]
    fn line_geometry_records_painted_heights_into_its_offsets_and_total() {
        let picker = captured("aa\nbb\ncc");
        let mut geometry = geometry_of(&picker, metrics(800.0, 10.0, 8.0));
        // A wrapped second line takes three rows instead of one.
        geometry.record(1, 30.0);
        assert_eq!(geometry.total(), 50.0);
        assert_eq!(geometry.offset_of(2), 40.0);
        assert_eq!(geometry.first_line(39.9), 1);
        assert_eq!(geometry.first_line(40.0), 2);
    }

    #[test]
    fn line_geometry_re_estimates_when_the_metrics_change_and_keeps_measurements_otherwise() {
        let long = "x".repeat(20);
        let text = format!("{long}\nshort");
        let picker = captured(&text);
        let result = picker
            .highlighted()
            .expect("a captured entry is highlighted");
        let wide = metrics(800.0, 10.0, 8.0);
        let mut slot = Some(geometry_of(&picker, wide));
        assert_eq!(
            LineGeometry::in_slot(&mut slot, result.id(), result.display_text(), wide).total(),
            20.0
        );
        LineGeometry::in_slot(&mut slot, result.id(), result.display_text(), wide).record(0, 40.0);
        // The same metrics keep the measured height.
        assert_eq!(
            LineGeometry::in_slot(&mut slot, result.id(), result.display_text(), wide).total(),
            50.0
        );
        // Narrower text re-wraps every line, so the estimate replaces the
        // measurement: 20 characters in 10 columns take two rows.
        assert_eq!(
            LineGeometry::in_slot(
                &mut slot,
                result.id(),
                result.display_text(),
                metrics(80.0, 10.0, 8.0)
            )
            .total(),
            30.0
        );
    }

    #[test]
    fn line_geometry_rebuilds_when_the_entry_changes() {
        let first = captured("aa\nbb");
        let second = captured("c\nd\ne");
        let mut slot = Some(geometry_of(&first, metrics(800.0, 10.0, 8.0)));
        let result = second
            .highlighted()
            .expect("a captured entry is highlighted");
        let geometry = LineGeometry::in_slot(
            &mut slot,
            result.id(),
            result.display_text(),
            metrics(800.0, 10.0, 8.0),
        );
        assert_eq!(geometry.line_count(), 3);
        assert_eq!(geometry.total(), 30.0);
    }

    #[test]
    fn line_geometry_finds_a_line_deep_in_a_long_entry() {
        const LINES: usize = 200_000;
        let text = (0..LINES).map(|_| "x").collect::<Vec<_>>().join("\n");
        let picker = captured(&text);
        let geometry = geometry_of(&picker, metrics(800.0, 10.0, 8.0));
        assert_eq!(geometry.total(), LINES as f32 * 10.0);
        let offset = 10.0 * 150_000.0;
        assert_eq!(geometry.first_line(offset), 150_000);
        assert_eq!(geometry.first_line(offset + 9.9), 150_000);
        assert_eq!(geometry.first_line(offset + 10.0), 150_001);
    }
}
