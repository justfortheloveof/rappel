//! Reusable filtering of the whole History into an ordered result list.

use std::collections::HashMap;
use std::ops::Range;

use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    chars::{graphemes, to_lower_case},
    pattern::{Atom, AtomKind, CaseMatching, Normalization, Pattern},
};
use unicode_segmentation::UnicodeSegmentation;

use crate::commands::Navigation;
use crate::history::EntryId;
use crate::{FilterMode, History};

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

/// One haystack paired with its position in the History, newest first.
struct Haystack<'a> {
    index: usize,
    text: &'a str,
}

impl AsRef<str> for Haystack<'_> {
    fn as_ref(&self) -> &str {
        self.text
    }
}

/// One result of a filter run, in the order it should be displayed.
///
/// The text and ranges are borrowed from the run that produced this value, so
/// a result cannot outlive that run. This is the whole reason the interface is
/// safe: there is no handle into state a later query can invalidate.
///
/// ```compile_fail
/// use rappel_core::{Filter, FilterMode};
/// let mut filter = Filter::new(FilterMode::Fuzzy);
/// let result = filter.highlighted();
/// filter.set_query("x");
/// let _ = result.unwrap().text();
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FilterResult<'a> {
    entry_index: usize,
    text: &'a str,
    ranges: &'a [MatchRange],
}

impl<'a> FilterResult<'a> {
    /// Position of the matching Entry in the History.
    pub const fn entry_index(&self) -> usize {
        self.entry_index
    }

    /// The CRLF-normalised text these ranges index into.
    pub const fn text(&self) -> &'a str {
        self.text
    }

    /// Byte ranges to render in bold; empty when nothing was matched.
    pub const fn ranges(&self) -> &'a [MatchRange] {
        self.ranges
    }
}

/// One Entry's text prepared for matching, kept while that Entry stays in
/// the History so a refilter only prepares the Entries it has not seen.
struct PreparedEntry {
    id: EntryId,
    /// The CRLF-normalised text that results show and ranges index into.
    haystack: String,
    /// One representative codepoint per grapheme, used for match positions.
    chars: Vec<char>,
    /// Byte offset of each grapheme, with the text length as the final entry.
    offsets: Vec<usize>,
    folded: Vec<char>,
}

impl PreparedEntry {
    /// nucleo 0.3.1 treats CRLF as one grapheme, so an unnormalised haystack
    /// would shift every index after the line break by one. Positions are
    /// derived from one explicit grapheme buffer per entry, so there is a
    /// single index space: ordinals into that buffer.
    fn new(id: EntryId, text: &str) -> Self {
        let haystack = text.replace("\r\n", "\n");
        let chars: Vec<char> = graphemes(&haystack).collect();
        let mut offsets: Vec<usize> = haystack
            .grapheme_indices(true)
            .map(|(start, _)| start)
            .collect();
        offsets.push(haystack.len());
        let folded = chars.iter().copied().map(to_lower_case).collect();
        Self {
            id,
            haystack,
            chars,
            offsets,
            folded,
        }
    }
}

/// An owned, reusable filter over History entry texts.
///
/// This is the one place the low-level `nucleo-matcher` API is allowed in the
/// core: it is a pure matching library, and no nucleo type appears in this
/// module's public interface. Adapters see only plain core types.
pub struct Filter {
    mode: FilterMode,
    query: String,
    /// One per Entry, in History order.
    prepared: Vec<PreparedEntry>,
    needle: Vec<char>,
    indices: Vec<u32>,
    match_ranges: Vec<MatchRange>,
    ranked: Vec<usize>,
    results: Vec<(usize, Range<usize>)>,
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
            needle: Vec::new(),
            indices: Vec::new(),
            match_ranges: Vec::new(),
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
                        .unwrap_or_else(|| PreparedEntry::new(id, entry.text()))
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
    pub fn highlighted(&self) -> Option<FilterResult<'_>> {
        let rank = self.highlight?;
        let (entry_index, ranges) = self.results.get(rank)?;
        Some(self.result_of(*entry_index, ranges.clone()))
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
    pub fn results(&self) -> Vec<FilterResult<'_>> {
        self.iter_results().collect()
    }

    pub(crate) fn iter_results(&self) -> impl Iterator<Item = FilterResult<'_>> {
        self.results
            .iter()
            .map(|(entry_index, ranges)| self.result_of(*entry_index, ranges.clone()))
    }

    fn result_of(&self, entry_index: usize, ranges: Range<usize>) -> FilterResult<'_> {
        FilterResult {
            entry_index,
            text: &self.prepared[entry_index].haystack,
            ranges: &self.match_ranges[ranges],
        }
    }

    fn add_result(&mut self, entry_index: usize, ranges_start: usize) {
        self.results
            .push((entry_index, ranges_start..self.match_ranges.len()));
    }

    /// Maps grapheme ordinals to byte ranges, sorted and merged where adjacent.
    fn append_ranges(offsets: &[usize], ordinals: &mut Vec<usize>, out: &mut Vec<MatchRange>) {
        ordinals.sort_unstable();
        ordinals.dedup();
        let mut merged: Vec<MatchRange> = Vec::with_capacity(ordinals.len());
        for &ordinal in &*ordinals {
            if ordinal + 1 >= offsets.len() {
                continue;
            }
            let range = MatchRange {
                start: offsets[ordinal],
                end: offsets[ordinal + 1],
            };
            if let Some(last) = merged.last_mut()
                && last.end == range.start
            {
                last.end = range.end;
                continue;
            }
            merged.push(range);
        }
        out.extend(merged);
    }

    fn mask_char(query: &str) -> char {
        for candidate in ['\0', '\u{1}', '\u{2}', '\u{3}', char::MAX] {
            if !query.contains(candidate) {
                return candidate;
            }
        }
        (0..=char::MAX as u32)
            .filter_map(char::from_u32)
            .find(|candidate| !query.contains(*candidate))
            .unwrap_or('\0')
    }

    fn run(&mut self) {
        self.results.clear();
        self.match_ranges.clear();
        if self.query.trim().is_empty() {
            for index in 0..self.prepared.len() {
                self.add_result(index, self.match_ranges.len());
            }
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
        self.ranked.extend(
            pattern
                .match_list(
                    self.prepared
                        .iter()
                        .enumerate()
                        .map(|(index, prepared)| Haystack {
                            index,
                            text: &prepared.haystack,
                        }),
                    &mut self.matcher,
                )
                .into_iter()
                .map(|(haystack, _)| haystack.index),
        );

        let mask_char = Self::mask_char(&self.query);
        for rank in 0..self.ranked.len() {
            let entry_index = self.ranked[rank];
            let mut masked = self.prepared[entry_index].chars.clone();
            let mut ordinals: Vec<usize> = Vec::new();
            let ranges_start = self.match_ranges.len();
            for _ in 0..MAX_MATCHES_PER_ENTRY {
                self.indices.clear();
                let Some(_) = pattern.indices(
                    Utf32Str::Unicode(&masked),
                    &mut self.matcher,
                    &mut self.indices,
                ) else {
                    break;
                };
                if self.indices.is_empty() {
                    break;
                }
                for &index in &self.indices {
                    let ordinal = index as usize;
                    if ordinal < masked.len() {
                        masked[ordinal] = mask_char;
                    }
                    ordinals.push(ordinal);
                }
            }
            Self::append_ranges(
                &self.prepared[entry_index].offsets,
                &mut ordinals,
                &mut self.match_ranges,
            );
            self.add_result(entry_index, ranges_start);
        }
    }

    fn run_substring(&mut self) {
        self.needle.clear();
        self.needle
            .extend(graphemes(&self.query).map(to_lower_case));
        if self.needle.is_empty() {
            return;
        }
        for index in 0..self.prepared.len() {
            let folded = &self.prepared[index].folded;
            let mut ordinals: Vec<usize> = Vec::new();
            let mut start = 0;
            while start + self.needle.len() <= folded.len()
                && ordinals.len() / self.needle.len() < MAX_MATCHES_PER_ENTRY
            {
                if folded[start..start + self.needle.len()] == self.needle[..] {
                    ordinals.extend(start..start + self.needle.len());
                    // Occurrences are non-overlapping, left to right.
                    start += self.needle.len();
                } else {
                    start += 1;
                }
            }
            if ordinals.is_empty() {
                continue;
            }
            let ranges_start = self.match_ranges.len();
            Self::append_ranges(
                &self.prepared[index].offsets,
                &mut ordinals,
                &mut self.match_ranges,
            );
            self.add_result(index, ranges_start);
        }
    }
}
