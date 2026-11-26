//! Reusable filtering of the whole History into an ordered result list.

use std::ops::Range;

use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    chars::{graphemes, to_lower_case},
    pattern::{Atom, AtomKind, CaseMatching, Normalization, Pattern},
};
use unicode_segmentation::UnicodeSegmentation;

use crate::commands::Navigation;
use crate::{FilterMode, History};

/// A byte range into a result's CRLF-normalised text, for bold rendering.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MatchRange {
    pub start: usize,
    pub end: usize,
}

/// The two index spaces nucleo 0.3.1 can report for a haystack.
///
/// Its `Utf32Str::new` takes an ASCII fast path that indexes raw UTF-8 bytes
/// whenever every grapheme starts with an ASCII codepoint; otherwise it
/// builds a buffer of grapheme-first codepoints and indices are ordinals into
/// that buffer. Both must be mapped back onto whole graphemes for rendering.
#[derive(Clone, Copy)]
enum MatchIndexSpace {
    Grapheme,
    Utf8Byte,
}

impl MatchIndexSpace {
    fn of(text: &str) -> Self {
        if text
            .graphemes(true)
            .all(|grapheme| grapheme.chars().next().is_some_and(|c| c.is_ascii()))
        {
            Self::Utf8Byte
        } else {
            Self::Grapheme
        }
    }

    fn grapheme_range(self, text: &str, index: usize) -> Option<MatchRange> {
        let mut graphemes = text.grapheme_indices(true);
        let (start, grapheme) = match self {
            Self::Grapheme => graphemes.nth(index)?,
            Self::Utf8Byte => graphemes
                .find(|(start, grapheme)| *start <= index && index < start + grapheme.len())?,
        };
        Some(MatchRange {
            start,
            end: start + grapheme.len(),
        })
    }
}

/// Converts matcher indices into byte ranges covering whole graphemes, so a
/// combining mark or emoji sequence is rendered bold as one character.
fn record_graphemes(
    text: &str,
    indices: impl Iterator<Item = usize>,
    positions: &mut Vec<MatchRange>,
    space: MatchIndexSpace,
) {
    let mut pending: Option<MatchRange> = None;
    for index in indices {
        let Some(range) = space.grapheme_range(text, index) else {
            continue;
        };
        match pending {
            Some(previous) if previous.end == range.start => {
                pending = Some(MatchRange {
                    start: previous.start,
                    end: range.end,
                });
            }
            Some(previous) => {
                positions.push(previous);
                pending = Some(range);
            }
            None => pending = Some(range),
        }
    }
    if let Some(range) = pending {
        positions.push(range);
    }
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
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FilterResult {
    entry_index: usize,
    positions: Range<usize>,
}

impl FilterResult {
    /// Position of the matching Entry in the History.
    pub const fn entry_index(&self) -> usize {
        self.entry_index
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
    haystacks: Vec<String>,
    folded: Vec<Vec<char>>,
    needle: Vec<char>,
    codepoints: Vec<char>,
    indices: Vec<u32>,
    ranked: Vec<usize>,
    results: Vec<FilterResult>,
    positions: Vec<MatchRange>,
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
            haystacks: Vec::new(),
            folded: Vec::new(),
            needle: Vec::new(),
            codepoints: Vec::new(),
            indices: Vec::new(),
            ranked: Vec::new(),
            results: Vec::new(),
            positions: Vec::new(),
            matcher: Matcher::new(config),
            highlight: None,
        }
    }

    /// Snapshots the History as whole-entry haystacks, normalising CRLF to LF.
    ///
    /// Verified against nucleo-matcher 0.3.1, the current release: its grapheme
    /// workaround is built in (only the first codepoint of a grapheme is
    /// matched), but CRLF is not folded. Because `\r\n` is one grapheme, an
    /// unnormalised haystack would shift every index after the line break by
    /// one. The normalisation is therefore still required for correct bold
    /// ranges; it is done here, on History changes, not during a query edit.
    /// Re-runs the current query and resets the highlight to the first result.
    pub fn set_history(&mut self, history: &History) {
        self.haystacks.clear();
        self.folded.clear();
        for entry in history.entries() {
            let haystack = entry.text().replace("\r\n", "\n");
            self.folded
                .push(graphemes(&haystack).map(to_lower_case).collect());
            self.haystacks.push(haystack);
        }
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

    pub fn highlighted(&self) -> Option<&FilterResult> {
        self.highlight.and_then(|index| self.results.get(index))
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

    pub fn results(&self) -> &[FilterResult] {
        &self.results
    }

    /// The CRLF-normalised text the result's match positions refer to.
    ///
    /// Results belong to the Filter and run that produced them; using one
    /// after a later `set_query`, `set_mode` or `set_history` is a caller bug.
    pub fn text(&self, result: &FilterResult) -> &str {
        &self.haystacks[result.entry_index]
    }

    /// Byte ranges to render in bold; empty when nothing was matched.
    ///
    /// Results belong to the Filter and run that produced them; using one
    /// after a later `set_query`, `set_mode` or `set_history` is a caller bug.
    pub fn positions(&self, result: &FilterResult) -> &[MatchRange] {
        &self.positions[result.positions.clone()]
    }

    fn add_result(&mut self, entry_index: usize, positions_start: usize) {
        self.results.push(FilterResult {
            entry_index,
            positions: positions_start..self.positions.len(),
        });
    }

    fn run(&mut self) {
        self.results.clear();
        self.positions.clear();
        if self.query.trim().is_empty() {
            for index in 0..self.haystacks.len() {
                self.add_result(index, self.positions.len());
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
        self.ranked.clear();
        self.ranked.extend(
            pattern
                .match_list(
                    self.haystacks
                        .iter()
                        .enumerate()
                        .map(|(index, text)| Haystack { index, text }),
                    &mut self.matcher,
                )
                .into_iter()
                .map(|(haystack, _)| haystack.index),
        );
        for rank in 0..self.ranked.len() {
            let entry_index = self.ranked[rank];
            let text = &self.haystacks[entry_index];
            self.indices.clear();
            pattern.indices(
                Utf32Str::new(text, &mut self.codepoints),
                &mut self.matcher,
                &mut self.indices,
            );
            self.indices.sort_unstable();
            self.indices.dedup();
            let start = self.positions.len();
            record_graphemes(
                text,
                self.indices.iter().map(|&index| index as usize),
                &mut self.positions,
                MatchIndexSpace::of(text),
            );
            self.add_result(entry_index, start);
        }
    }

    fn run_substring(&mut self) {
        self.needle.clear();
        self.needle
            .extend(graphemes(&self.query).map(to_lower_case));
        for index in 0..self.folded.len() {
            let Some(match_start) = self.folded[index]
                .windows(self.needle.len())
                .position(|window| window == self.needle)
            else {
                continue;
            };
            let start = self.positions.len();
            let text = &self.haystacks[index];
            record_graphemes(
                text,
                match_start..match_start + self.needle.len(),
                &mut self.positions,
                MatchIndexSpace::Grapheme,
            );
            self.add_result(index, start);
        }
    }
}
