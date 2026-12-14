//! Reusable filtering of the whole History into an ordered result list.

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
/// A long Entry can contain very many occurrences of a short query. Bounding
/// the passes keeps a filter run inside a frame budget and bounds the ranges
/// the panes have to render.
const MAX_MATCHES_PER_ENTRY: usize = 32;

/// A byte range into a result's CRLF-normalised text, for bold rendering.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MatchRange {
    pub start: usize,
    pub end: usize,
}

/// One Entry kept by a run, owning the Match ranges it exposes.
struct ResultEntry {
    entry_index: usize,
    ranges: Vec<MatchRange>,
}

/// A borrowed view of one result: the Entry's position in the History the
/// Filter was last given, its Display text and the Match ranges it exposes.
///
/// The view borrows the Display text but owns the Match ranges, so a later
/// run cannot change them.
pub(crate) struct ResultView<'a> {
    pub entry_index: usize,
    pub display_text: &'a str,
    pub ranges: Vec<MatchRange>,
}

/// One Entry's text prepared for matching, kept while that Entry stays in
/// the History so a refilter only prepares the Entries it has not seen.
///
/// Only the text and the Entry's identity are retained; graphemes, folded
/// text and offsets are derived per run into the Filter's `Scratch`, so a
/// long Entry costs its text and nothing more. The byte-span fast path is
/// used only while every byte is a grapheme; text left with a CRLF grapheme
/// after normalisation takes the grapheme path instead.
struct PreparedEntry {
    id: EntryId,
    /// The CRLF-normalised Display text, kept as bytes so the ASCII match
    /// path can mask positions in place. Always valid UTF-8.
    haystack: Vec<u8>,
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
        let haystack = text.replace("\r\n", "\n").into_bytes();
        let ascii = haystack.is_ascii();
        let byte_spans = ascii && !haystack.windows(2).any(|pair| pair == b"\r\n");
        Self {
            id,
            haystack,
            ascii,
            byte_spans,
        }
    }

    fn display_text(&self) -> &str {
        // SAFETY: the bytes came from a String's into_bytes, so they are valid
        // UTF-8. The only mutation, MaskedAscii, replaces a single ASCII byte
        // with an ASCII sentinel and restores it; multi-byte sequences are never
        // touched because masking is only used when `byte_spans` is true, which
        // implies `ascii`. MaskedAscii also debug-asserts that its sentinel is
        // ASCII.
        unsafe { std::str::from_utf8_unchecked(&self.haystack) }
    }

    fn is_ascii(&self) -> bool {
        self.ascii
    }

    fn byte_spans(&self) -> bool {
        self.byte_spans
    }
}

/// Reusable working buffers for one filter run.
///
/// Everything derived from an Entry's text lives here rather than on the
/// Entry, so the buffers are reused across Entries and only ever grow to the
/// longest text the History holds.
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

/// Masks matched bytes of an ASCII Entry in place, restoring them on drop.
///
/// Masking in place avoids a second full copy of a long Entry for every match
/// pass. Restoring on drop keeps the stored text intact even if a pass panics,
/// and the sentinel never matches the query, so a masked position cannot be
/// reported twice.
struct MaskedAscii<'a> {
    bytes: &'a mut Vec<u8>,
    restore: &'a mut Vec<(usize, u8)>,
    sentinel: u8,
}

impl<'a> MaskedAscii<'a> {
    fn new(bytes: &'a mut Vec<u8>, restore: &'a mut Vec<(usize, u8)>, sentinel: u8) -> Self {
        // The unchecked text view relies on every mask byte keeping the
        // buffer valid UTF-8, in release builds too.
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
        // the text's original byte rather than an earlier sentinel.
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

/// An owned, reusable filter over History entry texts.
///
/// This is the one place the low-level `nucleo-matcher` API is allowed in the
/// core: it is a pure matching library, and no nucleo type leaves this
/// module.
pub(crate) struct Filter {
    mode: FilterMode,
    query: String,
    /// One per Entry, in History order.
    prepared: Vec<PreparedEntry>,
    /// Work buffers shared by every Entry in a run.
    scratch: Scratch,
    needle: Vec<char>,
    indices: Vec<u32>,
    /// Entry index and score of each match, best first.
    ranked: Vec<(usize, u32)>,
    results: Vec<ResultEntry>,
    matcher: Matcher,
    highlight: Option<usize>,
}

impl Filter {
    pub fn new(mode: FilterMode) -> Self {
        let mut config = Config::DEFAULT.clone();
        // Pin case and normalisation rather than inheriting nucleo's Smart
        // defaults, whose behaviour depends on the query's capitalisation.
        config.ignore_case = true;
        config.normalize = false;
        Self {
            mode,
            query: String::new(),
            prepared: Vec::new(),
            scratch: Scratch::default(),
            needle: Vec::new(),
            indices: Vec::new(),
            ranked: Vec::new(),
            results: Vec::new(),
            matcher: Matcher::new(config),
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

    /// Builds a view of one stored result, cloning its ranges so the view
    /// owns the Matches it exposes. A scan bounds how many Matches it
    /// records, so the clone stays small.
    fn view(&self, result: &ResultEntry) -> ResultView<'_> {
        ResultView {
            entry_index: result.entry_index,
            display_text: self.prepared[result.entry_index].display_text(),
            ranges: result.ranges.clone(),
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

    fn run(&mut self) {
        self.results.clear();
        if self.query.trim().is_empty() {
            self.results
                .extend((0..self.prepared.len()).map(|entry_index| ResultEntry {
                    entry_index,
                    ranges: Vec::new(),
                }));
        } else {
            match self.mode {
                FilterMode::Fuzzy => self.run_fuzzy(),
                FilterMode::Substring => self.run_substring(),
            }
        }
        self.highlight = (!self.results.is_empty()).then_some(0);
    }

    fn run_fuzzy(&mut self) {
        let mut pattern = Pattern::new(
            &self.query,
            CaseMatching::Ignore,
            Normalization::Never,
            AtomKind::Fuzzy,
        );
        // Pattern::new splits on ASCII spaces and treats backslashes as space
        // escapes. The query is one literal needle, so keep exactly one
        // unescaped atom, reusing the Vec Pattern::new allocated for atoms.
        pattern.atoms.clear();
        pattern.atoms.push(Atom::new(
            &self.query,
            CaseMatching::Ignore,
            Normalization::Never,
            AtomKind::Fuzzy,
            false,
        ));
        // Ranking uses the unchanged whole-haystack score. The extra passes
        // below only produce positions; their scores are deliberately ignored.
        self.ranked.clear();
        for (index, prepared) in self.prepared.iter().enumerate() {
            let haystack = if prepared.is_ascii() {
                // ASCII text needs no copy: score the stored bytes directly.
                Utf32Str::Ascii(&prepared.haystack)
            } else {
                Utf32Str::new(prepared.display_text(), &mut self.scratch.chars)
            };
            if let Some(score) = pattern.score(haystack, &mut self.matcher) {
                self.ranked.push((index, score));
            }
        }
        // A stable sort, so equal scores keep History order, exactly like the
        // Reverse(score) sort `Pattern::match_list` performed.
        self.ranked.sort_by_key(|&(_, score)| Reverse(score));

        let ascii_sentinel = Self::ascii_sentinel(&self.query);
        let unicode_sentinel = Self::unicode_sentinel(&self.query);
        for rank in 0..self.ranked.len() {
            let entry_index = self.ranked[rank].0;
            let ranges = match (self.prepared[entry_index].byte_spans(), ascii_sentinel) {
                (true, Some(sentinel)) => {
                    self.fuzzy_positions_ascii(&pattern, entry_index, sentinel)
                }
                _ => self.fuzzy_positions_unicode(&pattern, entry_index, unicode_sentinel),
            };
            self.results.push(ResultEntry {
                entry_index,
                ranges,
            });
        }
    }

    /// Collects the byte ranges covered by one ASCII Entry's positions,
    /// masking them in place.
    fn fuzzy_positions_ascii(
        &mut self,
        pattern: &Pattern,
        entry_index: usize,
        sentinel: u8,
    ) -> Vec<MatchRange> {
        let Self {
            prepared,
            scratch,
            matcher,
            indices,
            ..
        } = self;
        scratch.ordinals.clear();
        let mut guard = MaskedAscii::new(
            &mut prepared[entry_index].haystack,
            &mut scratch.masked,
            sentinel,
        );
        for _ in 0..MAX_MATCHES_PER_ENTRY {
            indices.clear();
            let Some(_) = pattern.indices(guard.haystack(), matcher, indices) else {
                break;
            };
            if indices.is_empty() {
                break;
            }
            // Record the ordinals before masking: masking rewrites the text
            // the next pass matches against.
            scratch
                .ordinals
                .extend(indices.iter().map(|&index| index as usize));
            guard.mask(indices);
        }
        // Restore the text before any range is mapped or handed out.
        drop(guard);
        let table = OffsetTable::Ascii(prepared[entry_index].haystack.len());
        Self::ranges_from_ordinals(table, &mut scratch.ordinals)
    }

    /// Collects the byte ranges covered by one non-ASCII Entry's positions,
    /// over its graphemes.
    fn fuzzy_positions_unicode(
        &mut self,
        pattern: &Pattern,
        entry_index: usize,
        sentinel: char,
    ) -> Vec<MatchRange> {
        let Self {
            prepared,
            scratch,
            matcher,
            indices,
            ..
        } = self;
        scratch.fill_graphemes(prepared[entry_index].display_text());
        scratch.ordinals.clear();
        for _ in 0..MAX_MATCHES_PER_ENTRY {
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

    fn run_substring(&mut self) {
        self.needle.clear();
        self.needle
            .extend(graphemes(&self.query).map(to_lower_case));
        if self.needle.is_empty() {
            return;
        }
        // A folded needle with a non-ASCII char can never match an ASCII
        // Entry, so those Entries need no scan at all.
        let needle_is_ascii = self.needle.iter().all(|&query_char| query_char.is_ascii());
        for index in 0..self.prepared.len() {
            let ranges = if !self.prepared[index].byte_spans() {
                self.scan_substring_unicode(index)
            } else if needle_is_ascii {
                self.scan_substring_ascii(index)
            } else {
                None
            };
            if let Some(ranges) = ranges {
                self.results.push(ResultEntry {
                    entry_index: index,
                    ranges,
                });
            }
        }
    }

    /// Finds the occurrences in one ASCII Entry, folding each candidate byte
    /// on the fly instead of copying the text, and returns the byte ranges
    /// they cover.
    fn scan_substring_ascii(&mut self, entry_index: usize) -> Option<Vec<MatchRange>> {
        let Self {
            prepared,
            scratch,
            needle,
            ..
        } = self;
        let display = prepared[entry_index].display_text();
        let haystack = display.as_bytes();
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
            return None;
        }
        let table = OffsetTable::Ascii(display.len());
        Some(Self::ranges_from_ordinals(table, &mut scratch.ordinals))
    }

    /// Finds the occurrences in one non-ASCII Entry over its graphemes, and
    /// returns the byte ranges they cover.
    fn scan_substring_unicode(&mut self, entry_index: usize) -> Option<Vec<MatchRange>> {
        let Self {
            prepared,
            scratch,
            needle,
            ..
        } = self;
        let display = prepared[entry_index].display_text();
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
            return None;
        }
        let table = OffsetTable::Unicode(&scratch.offsets);
        Some(Self::ranges_from_ordinals(table, &mut scratch.ordinals))
    }
}
