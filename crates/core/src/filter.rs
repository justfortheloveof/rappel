//! Reusable filtering of the whole History into an ordered result list.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::HashMap;

use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    chars::{graphemes, to_lower_case},
    pattern::{Atom, AtomKind, CaseMatching, Normalization, Pattern},
};
use unicode_segmentation::UnicodeSegmentation;

use crate::commands::Navigation;
use crate::history::{EntryId, History};
use crate::settings::FilterMode;

/// Upper bound on the Matches recorded for one Entry.
///
/// A long Entry can contain very many occurrences of a short query, so the
/// passes that find them are bounded, which bounds the ranges the panes have to
/// render. A fuzzy position pass also costs a whole scan of the text, so its
/// pass count is further bounded per Entry by [`POSITION_BYTE_BUDGET`].
const MAX_MATCHES_PER_ENTRY: usize = 32;

/// Bytes of Display text one result may spend on fuzzy position passes.
///
/// A result's positions are computed the first time something shows it, so a
/// long Entry would otherwise stall the frame that scrolls it into view. Two
/// mebibytes per result keeps the passes cheap for the rows a viewport holds,
/// while a row up to 64 KiB still affords all [`MAX_MATCHES_PER_ENTRY`].
const POSITION_BYTE_BUDGET: usize = 2 * 1024 * 1024;

/// How many fuzzy position passes a result with `bytes` bytes of Display text
/// gets: a whole number of passes inside the byte budget, never fewer than one
/// and never more than [`MAX_MATCHES_PER_ENTRY`].
fn position_passes(bytes: usize) -> usize {
    (POSITION_BYTE_BUDGET / bytes.max(1)).clamp(1, MAX_MATCHES_PER_ENTRY)
}

/// A byte range into a result's CRLF-normalised text, for bold rendering.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MatchRange {
    pub start: usize,
    pub end: usize,
}

/// One Entry kept by a run, owning the Match ranges it exposes.
///
/// The ranges are computed on the first request rather than during the run, so
/// a query only pays for the results something actually shows. A cache is only
/// ever valid for the query, mode and History that filled it: every run
/// replaces the whole result list, so cached ranges cannot outlive them.
struct ResultEntry {
    entry_index: usize,
    ranges: RefCell<Option<Vec<MatchRange>>>,
}

impl ResultEntry {
    /// A result whose Match ranges are computed on the first request.
    fn new(entry_index: usize) -> Self {
        Self {
            entry_index,
            ranges: RefCell::new(None),
        }
    }
}

/// A borrowed view of one result: the Entry's position in the History the
/// Filter was last given, its Display text and the Match ranges it exposes.
///
/// The view borrows the Display text but owns the Match ranges, so a later
/// run cannot change them. The ranges are cloned from the result's cache,
/// which viewing the result for the first time fills.
pub(crate) struct ResultView<'a> {
    pub entry_index: usize,
    pub display_text: &'a str,
    pub ranges: Vec<MatchRange>,
}

/// One Entry's text prepared for matching, kept while that Entry stays in
/// the History so a refilter only prepares the Entries it has not seen.
///
/// Only the text and the Entry's identity are retained; graphemes, folded
/// text and offsets are derived per computation into the Filter's `Scratch`,
/// so a long Entry costs its text and nothing more. The byte-span fast path is
/// used only while every byte is a grapheme; text left with a CRLF grapheme
/// after normalisation takes the grapheme path instead.
struct PreparedEntry {
    id: EntryId,
    /// The CRLF-normalised Display text.
    haystack: String,
    /// Whether every byte is ASCII, computed once so checks stay O(1).
    ascii: bool,
    /// Whether every grapheme is exactly one byte, so byte spans are grapheme
    /// spans. True for ASCII text without a residual CRLF pair: a CR run such
    /// as `\r\r\n` normalises to `\r\n`, which is still one two-byte grapheme.
    byte_spans: bool,
}

impl PreparedEntry {
    /// nucleo treats CRLF as one grapheme, so an unnormalised haystack would
    /// shift every index after the line break by one. Normalising once here
    /// keeps a single index space: byte offsets into the text results show.
    fn new(id: EntryId, text: &str) -> Self {
        let haystack = text.replace("\r\n", "\n");
        let ascii = haystack.is_ascii();
        let byte_spans = ascii && !haystack.as_bytes().windows(2).any(|pair| pair == b"\r\n");
        Self {
            id,
            haystack,
            ascii,
            byte_spans,
        }
    }

    /// The CRLF-normalised Display text.
    fn text(&self) -> &str {
        &self.haystack
    }

    /// The CRLF-normalised Display text as bytes.
    fn bytes(&self) -> &[u8] {
        self.haystack.as_bytes()
    }

    fn is_ascii(&self) -> bool {
        self.ascii
    }

    fn byte_spans(&self) -> bool {
        self.byte_spans
    }
}

/// Reusable working buffers for matching.
///
/// Everything derived from an Entry's text lives here rather than on the
/// Entry, so the buffers are reused across Entries, runs and range
/// computations.
#[derive(Default)]
struct Scratch {
    /// One representative codepoint per grapheme, for match positions.
    chars: Vec<char>,
    /// Byte start of each grapheme, with the text length as the final entry.
    ///
    /// u32 is enough: a clipboard read is capped well below `u32::MAX` bytes,
    /// so no Display text can address past it.
    offsets: Vec<u32>,
    /// Lowercased graphemes of the non-ASCII Entry scanned in substring mode.
    ///
    /// ASCII Entries fold bytes on the fly, so they need no copy here.
    folded: Vec<char>,
    /// Grapheme ordinals collected for the Entry being matched.
    ordinals: Vec<usize>,
    /// Bytes replaced by the ASCII mask sentinel, and their original values.
    masked: Vec<(usize, u8)>,
    /// A copy of an ASCII Entry, masked across fuzzy position passes.
    ///
    /// Only a result that affords more than one pass fills it, so the copy
    /// never grows past the byte budget.
    ascii: Vec<u8>,
}

impl Scratch {
    /// Fills the grapheme representatives and their byte offsets.
    fn fill_graphemes(&mut self, display: &str) {
        debug_assert!(
            display.len() <= u32::MAX as usize,
            "grapheme offsets must fit u32"
        );
        self.chars.clear();
        self.offsets.clear();
        for (start, grapheme) in display.grapheme_indices(true) {
            self.chars
                .push(grapheme.chars().next().expect("graphemes are never empty"));
            self.offsets.push(start as u32);
        }
        self.offsets.push(display.len() as u32);
    }

    /// Fills only the grapheme byte offsets, for substring positions.
    fn fill_offsets(&mut self, display: &str) {
        debug_assert!(
            display.len() <= u32::MAX as usize,
            "grapheme offsets must fit u32"
        );
        self.offsets.clear();
        for (start, _) in display.grapheme_indices(true) {
            self.offsets.push(start as u32);
        }
        self.offsets.push(display.len() as u32);
    }
}

/// Masks matched bytes of the reusable ASCII copy, restoring them on drop.
///
/// A fuzzy result is scanned repeatedly to collect every Match, so the previous
/// pass's positions have to stop matching; hiding them behind a sentinel does
/// that without a further copy. The sentinel never matches the query, so a
/// masked position cannot be reported twice. Restoring on drop leaves the
/// scratch reusable even if a pass panics.
struct MaskedAscii<'a> {
    bytes: &'a mut Vec<u8>,
    restore: &'a mut Vec<(usize, u8)>,
    sentinel: u8,
}

impl<'a> MaskedAscii<'a> {
    fn new(bytes: &'a mut Vec<u8>, restore: &'a mut Vec<(usize, u8)>, sentinel: u8) -> Self {
        // Positions are handed to the matcher as bytes, so a sentinel outside
        // ASCII would break the byte-to-ordinal correspondence the ranges rely
        // on. Release builds assert it too, because the failure would be silent.
        assert!(sentinel.is_ascii(), "the ASCII mask must stay ASCII");
        restore.clear();
        Self {
            bytes,
            restore,
            sentinel,
        }
    }

    fn haystack(&self) -> Utf32Str<'_> {
        Utf32Str::Ascii(self.bytes)
    }

    fn mask(&mut self, ordinals: &[u32]) {
        for &ordinal in ordinals {
            let index = ordinal as usize;
            if index < self.bytes.len() {
                self.restore.push((index, self.bytes[index]));
                self.bytes[index] = self.sentinel;
            }
        }
    }
}

impl Drop for MaskedAscii<'_> {
    fn drop(&mut self) {
        // Reverse order, so an index masked by more than one pass ends up with
        // the copy's original byte rather than an earlier sentinel.
        for &(index, byte) in self.restore.iter().rev() {
            self.bytes[index] = byte;
        }
        self.restore.clear();
    }
}

/// How to turn a grapheme ordinal into the byte span it covers.
///
/// ASCII text has one byte per grapheme, so it only needs its length; other
/// text needs the grapheme byte offsets.
#[derive(Clone, Copy)]
enum OffsetTable<'a> {
    Ascii(usize),
    Unicode(&'a [u32]),
}

impl OffsetTable<'_> {
    fn span(self, ordinal: usize) -> Option<MatchRange> {
        match self {
            Self::Ascii(len) => {
                if ordinal < len {
                    Some(MatchRange {
                        start: ordinal,
                        end: ordinal + 1,
                    })
                } else {
                    None
                }
            }
            Self::Unicode(offsets) => {
                let start = *offsets.get(ordinal)? as usize;
                let end = *offsets.get(ordinal + 1)? as usize;
                Some(MatchRange { start, end })
            }
        }
    }
}

/// One literal fuzzy needle, whatever spaces and backslashes the query holds.
fn fuzzy_pattern(query: &str) -> Pattern {
    let mut pattern = Pattern::new(
        query,
        CaseMatching::Ignore,
        Normalization::Never,
        AtomKind::Fuzzy,
    );
    // Pattern::new splits on ASCII spaces and treats backslashes as space
    // escapes. The query is one literal needle, so keep exactly one unescaped
    // atom, reusing the Vec Pattern::new allocated for atoms.
    pattern.atoms.clear();
    pattern.atoms.push(Atom::new(
        query,
        CaseMatching::Ignore,
        Normalization::Never,
        AtomKind::Fuzzy,
        false,
    ));
    pattern
}

/// Folds the query's graphemes into `needle`, the form substring matching uses.
fn fold_query(query: &str, needle: &mut Vec<char>) {
    needle.clear();
    needle.extend(graphemes(query).map(to_lower_case));
}

/// The work arrays one range computation borrows.
///
/// Computing a result's ranges starts from a stored result and only takes the
/// Filter by shared reference, so the arrays it reuses live behind a `RefCell`
/// instead of being mutable state on the Filter.
struct Compute {
    scratch: Scratch,
    matcher: Matcher,
    indices: Vec<u32>,
    needle: Vec<char>,
}

impl Compute {
    fn new() -> Self {
        let mut config = Config::DEFAULT.clone();
        // Pin case and normalisation rather than inheriting nucleo's Smart
        // defaults, whose behaviour depends on the query's capitalisation.
        config.ignore_case = true;
        config.normalize = false;
        Self {
            scratch: Scratch::default(),
            matcher: Matcher::new(config),
            indices: Vec::new(),
            needle: Vec::new(),
        }
    }
}

/// Whether one ASCII Entry contains the folded ASCII needle, folding each
/// candidate byte on the fly instead of copying the text.
///
/// Only membership is needed, so the scan stops at the first occurrence.
fn contains_substring_ascii(needle: &[char], haystack: &[u8]) -> bool {
    let needle_len = needle.len();
    let mut start = 0;
    while start + needle_len <= haystack.len() {
        // Both sides are folded ASCII, and folding only maps 'A'..'Z' to 'a'..'z'.
        let found = haystack[start..start + needle_len]
            .iter()
            .zip(needle.iter())
            .all(|(&byte, &query_char)| byte.to_ascii_lowercase() == query_char as u8);
        if found {
            return true;
        }
        start += 1;
    }
    false
}

/// Whether one non-ASCII Entry contains the folded needle over its graphemes.
///
/// Only membership is needed, so the scan stops at the first occurrence.
fn contains_substring_unicode(scratch: &mut Scratch, needle: &[char], display: &str) -> bool {
    scratch.folded.clear();
    scratch.folded.extend(graphemes(display).map(to_lower_case));
    let needle_len = needle.len();
    let folded = &scratch.folded;
    let mut start = 0;
    while start + needle_len <= folded.len() {
        if folded[start..start + needle_len] == needle[..] {
            return true;
        }
        start += 1;
    }
    false
}

/// An owned, reusable filter over History entry texts.
///
/// This is the one place the low-level `nucleo-matcher` API is allowed in the
/// core: it is a pure matching library, and no nucleo type leaves this
/// module.
///
/// A run decides which Entries match and in what order; each result's Match
/// ranges are computed the first time a view asks for them, then cached until
/// the next run.
pub(crate) struct Filter {
    mode: FilterMode,
    query: String,
    /// One per Entry, in History order.
    prepared: Vec<PreparedEntry>,
    /// Entry index and score of each match, best first.
    ranked: Vec<(usize, u32)>,
    results: Vec<ResultEntry>,
    /// Buffers shared by every range computation.
    compute: RefCell<Compute>,
    highlight: Option<usize>,
}

impl Filter {
    pub fn new(mode: FilterMode) -> Self {
        Self {
            mode,
            query: String::new(),
            prepared: Vec::new(),
            ranked: Vec::new(),
            results: Vec::new(),
            compute: RefCell::new(Compute::new()),
            highlight: None,
        }
    }

    /// Takes the History's entries as whole-entry haystacks, normalising CRLF
    /// to LF and preparing only the Entries not already held. Re-runs the
    /// query and resets the highlight to the first result.
    pub fn set_history(&mut self, history: &History) {
        let mut previous: HashMap<EntryId, PreparedEntry> = self
            .prepared
            .drain(..)
            .map(|prepared| (prepared.id, prepared))
            .collect();
        self.prepared.extend(
            history
                .entries()
                .iter()
                .zip(history.ids())
                .map(|(entry, &id)| {
                    previous
                        .remove(&id)
                        .unwrap_or_else(|| PreparedEntry::new(id, entry.display_text()))
                }),
        );
        self.run();
    }

    /// Re-runs the filter and resets the highlight to the first result.
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.run();
    }

    pub fn mode(&self) -> FilterMode {
        self.mode
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Re-runs the filter and resets the highlight to the first result.
    pub fn set_mode(&mut self, mode: FilterMode) {
        self.mode = mode;
        self.run();
    }

    /// Re-runs the unchanged query in the other mode, resetting the highlight.
    pub fn toggle_mode(&mut self) {
        let next = match self.mode {
            FilterMode::Fuzzy => FilterMode::Substring,
            FilterMode::Substring => FilterMode::Fuzzy,
        };
        self.set_mode(next);
    }

    /// Index of the highlighted result, or None when there are no results.
    pub fn highlight(&self) -> Option<usize> {
        self.highlight
    }

    /// The highlighted result, if any.
    pub fn highlighted(&self) -> Option<ResultView<'_>> {
        let result = self.results.get(self.highlight?)?;
        Some(self.view(result))
    }

    /// The Entry index of the highlighted result, without its ranges.
    pub fn highlighted_entry_index(&self) -> Option<usize> {
        Some(self.results.get(self.highlight?)?.entry_index)
    }

    /// Clamps to the last result; an empty result list leaves no highlight.
    pub fn set_highlight(&mut self, index: usize) {
        self.highlight = match self.results.len() {
            0 => None,
            len => Some(index.min(len - 1)),
        };
    }

    /// Moves the highlight by one step or one viewport of `page_size` results.
    ///
    /// Clamps at both ends without wrapping and leaves the query and its
    /// results untouched. With no highlight or no results this is a no-op.
    pub fn move_highlight(&mut self, navigation: Navigation, page_size: usize) {
        let Some(current) = self.highlight else {
            return;
        };
        if self.results.is_empty() {
            return;
        }
        let last = self.results.len() - 1;
        self.highlight = Some(match navigation {
            Navigation::Previous => current.saturating_sub(1),
            Navigation::Next => current.saturating_add(1).min(last),
            Navigation::PageUp => current.saturating_sub(page_size),
            Navigation::PageDown => current.saturating_add(page_size).min(last),
        });
    }

    /// All results in display order, newest-first for an empty query.
    pub fn results(&self) -> impl Iterator<Item = ResultView<'_>> {
        self.results.iter().map(|result| self.view(result))
    }

    /// The Entry index of each result, in display order, without its ranges.
    pub fn entry_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.results.iter().map(|result| result.entry_index)
    }

    /// How many results the last run kept, in display order.
    pub fn result_count(&self) -> usize {
        self.results.len()
    }

    /// The result at `rank` in display order, or `None` past the last result.
    pub fn result_at(&self, rank: usize) -> Option<ResultView<'_>> {
        let result = self.results.get(rank)?;
        Some(self.view(result))
    }

    /// Builds a view of one stored result, cloning its cached ranges so the
    /// view owns the Matches it exposes. A scan bounds how many Matches it
    /// records, so the clone stays small.
    fn view(&self, result: &ResultEntry) -> ResultView<'_> {
        ResultView {
            entry_index: result.entry_index,
            display_text: self.prepared[result.entry_index].text(),
            ranges: self.ranges_of(result),
        }
    }

    /// The Match ranges of one result: a clone of the cached ranges once they
    /// exist, otherwise a fresh computation cached for the rest of this run.
    fn ranges_of(&self, result: &ResultEntry) -> Vec<MatchRange> {
        {
            let cached = result.ranges.borrow();
            if let Some(ranges) = cached.as_ref() {
                return ranges.clone();
            }
        }
        // The borrow above ends here, so computing may take the compute state.
        let ranges = self.compute_ranges(result.entry_index);
        *result.ranges.borrow_mut() = Some(ranges.clone());
        ranges
    }

    /// Computes the Match ranges of the Entry at `entry_index` for the current
    /// query, mode and History. A blank query matches everything without
    /// highlighting anything, so it costs nothing.
    fn compute_ranges(&self, entry_index: usize) -> Vec<MatchRange> {
        if self.query.trim().is_empty() {
            return Vec::new();
        }
        let mut compute = self.compute.borrow_mut();
        match self.mode {
            FilterMode::Fuzzy => self.fuzzy_ranges(&mut compute, entry_index),
            FilterMode::Substring => self.substring_ranges(&mut compute, entry_index),
        }
    }

    /// The byte ranges one Entry's fuzzy matches cover.
    fn fuzzy_ranges(&self, compute: &mut Compute, entry_index: usize) -> Vec<MatchRange> {
        let pattern = fuzzy_pattern(&self.query);
        let prepared = &self.prepared[entry_index];
        let passes = position_passes(prepared.bytes().len());
        match (prepared.byte_spans(), Self::ascii_sentinel(&self.query)) {
            (true, Some(sentinel)) => {
                Self::fuzzy_positions_ascii(compute, &pattern, prepared, sentinel, passes)
            }
            _ => Self::fuzzy_positions_unicode(
                compute,
                &pattern,
                prepared,
                Self::unicode_sentinel(&self.query),
                passes,
            ),
        }
    }

    /// The byte ranges the folded needle covers in one Entry.
    fn substring_ranges(&self, compute: &mut Compute, entry_index: usize) -> Vec<MatchRange> {
        fold_query(&self.query, &mut compute.needle);
        if compute.needle.is_empty() {
            return Vec::new();
        }
        let prepared = &self.prepared[entry_index];
        if !prepared.byte_spans() {
            Self::substring_ranges_unicode(compute, prepared)
        } else if compute
            .needle
            .iter()
            .all(|&query_char| query_char.is_ascii())
        {
            Self::substring_ranges_ascii(compute, prepared)
        } else {
            // A folded needle with a non-ASCII char can never match an ASCII
            // Entry.
            Vec::new()
        }
    }

    /// Sorts and deduplicates the collected grapheme ordinals in place, then
    /// maps them to byte ranges, merged where adjacent.
    fn ranges_from_ordinals(table: OffsetTable<'_>, ordinals: &mut Vec<usize>) -> Vec<MatchRange> {
        ordinals.sort_unstable();
        ordinals.dedup();
        let mut ranges: Vec<MatchRange> = Vec::with_capacity(ordinals.len());
        for &ordinal in ordinals.iter() {
            let Some(range) = table.span(ordinal) else {
                continue;
            };
            if let Some(last) = ranges.last_mut()
                && last.end == range.start
            {
                last.end = range.end;
                continue;
            }
            ranges.push(range);
        }
        ranges
    }

    /// A byte no query character equals under the matcher's case folding.
    ///
    /// Matching runs with `ignore_case`, so the sentinel must not fold to a
    /// query character. The candidates are ASCII control characters, so the
    /// sentinel stays outside word characters and cannot act as a boundary
    /// between them. `None` means every candidate is taken, so the caller has
    /// to use the Unicode path instead.
    fn ascii_sentinel(query: &str) -> Option<u8> {
        [0x00, 0x01, 0x02, 0x03, 0x1f, 0x7f]
            .into_iter()
            .find(|&candidate| {
                !query.chars().any(|query_char| {
                    to_lower_case(query_char) == to_lower_case(char::from(candidate))
                })
            })
    }

    /// A character that can stand in for a masked grapheme without matching.
    fn unicode_sentinel(query: &str) -> char {
        for candidate in ['\0', '\u{1}', '\u{2}', '\u{3}', char::MAX] {
            if !query.contains(candidate) {
                return candidate;
            }
        }
        (0..=char::MAX as u32)
            .filter_map(char::from_u32)
            .find(|&candidate| {
                !query
                    .chars()
                    .any(|query_char| to_lower_case(query_char) == to_lower_case(candidate))
            })
            .unwrap_or('\0')
    }

    /// Recomputes which Entries match and in what order. Result ranges are left
    /// for the first view of each result.
    fn run(&mut self) {
        self.results.clear();
        if self.query.trim().is_empty() {
            self.results
                .extend((0..self.prepared.len()).map(ResultEntry::new));
        } else {
            match self.mode {
                FilterMode::Fuzzy => self.run_fuzzy(),
                FilterMode::Substring => self.run_substring(),
            }
        }
        self.highlight = (!self.results.is_empty()).then_some(0);
    }

    /// Keeps the Entries the fuzzy pattern matches, best score first, and
    /// leaves every result's positions to be computed on demand.
    fn run_fuzzy(&mut self) {
        let pattern = fuzzy_pattern(&self.query);
        let Compute {
            scratch, matcher, ..
        } = self.compute.get_mut();
        // Ranking uses the unchanged whole-haystack score. A later position pass
        // only produces ranges; its score is deliberately ignored.
        self.ranked.clear();
        for (index, prepared) in self.prepared.iter().enumerate() {
            let haystack = if prepared.is_ascii() {
                // ASCII text needs no copy: score the stored bytes directly.
                Utf32Str::Ascii(prepared.bytes())
            } else {
                Utf32Str::new(prepared.text(), &mut scratch.chars)
            };
            if let Some(score) = pattern.score(haystack, &mut *matcher) {
                self.ranked.push((index, score));
            }
        }
        // A stable sort, so equal scores keep History order, exactly like the
        // Reverse(score) sort `Pattern::match_list` performed.
        self.ranked.sort_by_key(|&(_, score)| Reverse(score));

        self.results.extend(
            self.ranked
                .iter()
                .map(|&(entry_index, _)| ResultEntry::new(entry_index)),
        );
    }

    /// Collects the byte ranges covered by one ASCII Entry's positions.
    ///
    /// A single pass cannot report a position twice, so it runs straight
    /// against the stored text with no copy. More passes have to hide the
    /// previous ones, so they mask a reusable copy and leave the stored text
    /// untouched.
    fn fuzzy_positions_ascii(
        compute: &mut Compute,
        pattern: &Pattern,
        prepared: &PreparedEntry,
        sentinel: u8,
        passes: usize,
    ) -> Vec<MatchRange> {
        let Compute {
            scratch,
            matcher,
            indices,
            ..
        } = compute;
        scratch.ordinals.clear();
        // nucleo appends to `indices` without clearing it.
        indices.clear();
        if passes == 1 {
            // One pass cannot repeat a position, so the stored text is scanned
            // as it is, with no copy and no masking.
            let matched = pattern
                .indices(Utf32Str::Ascii(prepared.bytes()), matcher, indices)
                .is_some();
            if matched {
                scratch
                    .ordinals
                    .extend(indices.iter().map(|&index| index as usize));
            }
        } else {
            scratch.ascii.clear();
            scratch.ascii.extend_from_slice(prepared.bytes());
            let mut guard = MaskedAscii::new(&mut scratch.ascii, &mut scratch.masked, sentinel);
            for _ in 0..passes {
                indices.clear();
                let Some(_) = pattern.indices(guard.haystack(), matcher, indices) else {
                    break;
                };
                if indices.is_empty() {
                    break;
                }
                // Record the ordinals before masking: masking rewrites the copy
                // the next pass matches against.
                scratch
                    .ordinals
                    .extend(indices.iter().map(|&index| index as usize));
                guard.mask(indices);
            }
            // Restore the copy before any range is mapped or handed out.
            drop(guard);
        }
        let table = OffsetTable::Ascii(prepared.bytes().len());
        Self::ranges_from_ordinals(table, &mut scratch.ordinals)
    }

    /// Collects the byte ranges covered by one non-ASCII Entry's positions,
    /// over its graphemes.
    fn fuzzy_positions_unicode(
        compute: &mut Compute,
        pattern: &Pattern,
        prepared: &PreparedEntry,
        sentinel: char,
        passes: usize,
    ) -> Vec<MatchRange> {
        let Compute {
            scratch,
            matcher,
            indices,
            ..
        } = compute;
        scratch.fill_graphemes(prepared.text());
        scratch.ordinals.clear();
        for _ in 0..passes {
            indices.clear();
            let Some(_) = pattern.indices(Utf32Str::Unicode(&scratch.chars), matcher, indices)
            else {
                break;
            };
            if indices.is_empty() {
                break;
            }
            for &index in &*indices {
                let ordinal = index as usize;
                if ordinal < scratch.chars.len() {
                    scratch.chars[ordinal] = sentinel;
                }
            }
            scratch
                .ordinals
                .extend(indices.iter().map(|&index| index as usize));
        }
        let table = OffsetTable::Unicode(&scratch.offsets);
        Self::ranges_from_ordinals(table, &mut scratch.ordinals)
    }

    /// Keeps the Entries containing the folded query as a run of graphemes, in
    /// History order, and leaves every result's ranges to be computed on
    /// demand.
    fn run_substring(&mut self) {
        let Compute {
            scratch, needle, ..
        } = self.compute.get_mut();
        fold_query(&self.query, needle);
        if needle.is_empty() {
            return;
        }
        // A folded needle with a non-ASCII char can never match an ASCII
        // Entry, so those Entries need no scan at all.
        let needle_is_ascii = needle.iter().all(|&query_char| query_char.is_ascii());
        for (index, prepared) in self.prepared.iter().enumerate() {
            let contains = if !prepared.byte_spans() {
                contains_substring_unicode(scratch, needle, prepared.text())
            } else if needle_is_ascii {
                contains_substring_ascii(needle, prepared.bytes())
            } else {
                false
            };
            if contains {
                self.results.push(ResultEntry::new(index));
            }
        }
    }

    /// Finds the occurrences in one ASCII Entry, folding each candidate byte
    /// on the fly instead of copying the text, and returns the byte ranges
    /// they cover.
    fn substring_ranges_ascii(compute: &mut Compute, prepared: &PreparedEntry) -> Vec<MatchRange> {
        let Compute {
            scratch, needle, ..
        } = compute;
        let haystack = prepared.bytes();
        scratch.ordinals.clear();
        let needle_len = needle.len();
        let mut start = 0;
        while start + needle_len <= haystack.len()
            && scratch.ordinals.len() / needle_len < MAX_MATCHES_PER_ENTRY
        {
            // Both sides are folded ASCII, and folding only maps 'A'..'Z' to 'a'..'z'.
            let found = haystack[start..start + needle_len]
                .iter()
                .zip(needle.iter())
                .all(|(&byte, &query_char)| byte.to_ascii_lowercase() == query_char as u8);
            if found {
                scratch.ordinals.extend(start..start + needle_len);
                // Occurrences are non-overlapping, left to right.
                start += needle_len;
            } else {
                start += 1;
            }
        }
        if scratch.ordinals.is_empty() {
            return Vec::new();
        }
        let table = OffsetTable::Ascii(haystack.len());
        Self::ranges_from_ordinals(table, &mut scratch.ordinals)
    }

    /// Finds the occurrences in one non-ASCII Entry over its graphemes, and
    /// returns the byte ranges they cover.
    fn substring_ranges_unicode(
        compute: &mut Compute,
        prepared: &PreparedEntry,
    ) -> Vec<MatchRange> {
        let Compute {
            scratch, needle, ..
        } = compute;
        let display = prepared.text();
        scratch.folded.clear();
        scratch.folded.extend(graphemes(display).map(to_lower_case));
        scratch.fill_offsets(display);
        scratch.ordinals.clear();
        let needle_len = needle.len();
        let folded = &scratch.folded;
        let mut start = 0;
        while start + needle_len <= folded.len()
            && scratch.ordinals.len() / needle_len < MAX_MATCHES_PER_ENTRY
        {
            if folded[start..start + needle_len] == needle[..] {
                scratch.ordinals.extend(start..start + needle_len);
                // Occurrences are non-overlapping, left to right.
                start += needle_len;
            } else {
                start += 1;
            }
        }
        if scratch.ordinals.is_empty() {
            return Vec::new();
        }
        let table = OffsetTable::Unicode(&scratch.offsets);
        Self::ranges_from_ordinals(table, &mut scratch.ordinals)
    }
}
