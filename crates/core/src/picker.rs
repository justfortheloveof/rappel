//! The History together with the query, filter mode, results and Highlighted
//! entry that the normal view shows over it.

use crate::commands::Navigation;
use crate::content::CapturedContent;
use crate::filter::{Filter, MatchRange, ResultView};
use crate::history::{Capture, Entry, EntryId, History, HistoryLimits, Promotion, RecencyTime};
use crate::restore::RestoreOutcome;
use crate::settings::{ClearFilterField, FilterMode, Settings};

/// One result in display order, borrowed from the Picker that produced it.
///
/// A result cannot outlive the state it was read from, so no later query,
/// Capture or Selection can leave it pointing at another Entry. It owns the
/// Matches it exposes, so cloning it keeps them; it is not Copy.
///
/// The Matches are computed when the result is first read rather than when the
/// query runs, and are then cached until the query, mode or History changes.
///
/// ```compile_fail,E0502
/// use rappel_core::{Picker, Settings};
/// let mut picker = Picker::new(&Settings::default());
/// let result = picker.highlighted();
/// picker.set_query("x");
/// let _ = result.unwrap().display_text();
/// ```
///
/// ```compile_fail,E0382
/// use rappel_core::{Picker, Settings};
/// let picker = Picker::new(&Settings::default());
/// let result = picker.highlighted();
/// let moved = result;
/// let _ = moved.is_some();
/// let _ = result.is_some();
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PickerResult<'a> {
    id: EntryId,
    entry: &'a Entry,
    display_text: &'a str,
    ranges: Vec<MatchRange>,
}

impl<'a> PickerResult<'a> {
    pub const fn id(&self) -> EntryId {
        self.id
    }

    pub const fn entry(&self) -> &'a Entry {
        self.entry
    }

    /// The CRLF-normalised text these ranges index into.
    pub const fn display_text(&self) -> &'a str {
        self.display_text
    }

    /// The Matches to render in bold, owned by this result; empty when
    /// nothing was matched.
    pub fn ranges(&self) -> &[MatchRange] {
        &self.ranges
    }
}

/// A request to select the Highlighted entry, preserving its identity and
/// Captured content until a Restore outcome completes the Selection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectionRequest {
    id: EntryId,
    content: CapturedContent,
}

impl SelectionRequest {
    fn new(id: EntryId, content: CapturedContent) -> Self {
        Self { id, content }
    }

    pub const fn id(&self) -> EntryId {
        self.id
    }

    pub const fn content(&self) -> &CapturedContent {
        &self.content
    }
}

/// Owns the History and keeps its filtered results and Highlighted entry in
/// step with every change to it.
pub struct Picker {
    history: History,
    filter: Filter,
    clear_filter_field: ClearFilterField,
}

impl Picker {
    pub fn new(settings: &Settings) -> Self {
        let history = History::with_limits(HistoryLimits::from(settings));
        let mut filter = Filter::new(settings.filter_mode);
        filter.set_history(&history);
        Self {
            history,
            filter,
            clear_filter_field: settings.clear_filter_field,
        }
    }

    /// Adds a Capture. An empty or Duplicate Capture that History rejects
    /// leaves the query, results and Highlighted entry untouched, without
    /// re-running the query. A stored Capture refilters, and the Highlighted
    /// entry stays on its Entry at its new rank, or moves to the first result
    /// if that Entry was evicted.
    pub fn capture(&mut self, capture: Capture) {
        let followed = self.highlighted_entry_id();
        if !self.history.capture(capture) {
            return;
        }
        self.refilter_following(followed);
    }

    /// Enforces the limits when the window opens at `now`, keeping the query
    /// and moving the highlight to the first result.
    pub fn open_window(&mut self, now: RecencyTime) {
        self.history.open_window(now);
        self.filter.set_history(&self.history);
    }

    /// Whether History holds no Entries, independent of the query and Filter
    /// mode.
    pub fn is_history_empty(&self) -> bool {
        self.history.is_empty()
    }

    /// True under the Always choice, where hiding the window clears the query.
    pub fn clears_query_on_close(&self) -> bool {
        self.clear_filter_field == ClearFilterField::Always
    }

    /// Clears the query when the window hides under the Always choice, so the
    /// next opening shows the whole History.
    pub fn close_window(&mut self) {
        if self.clears_query_on_close() {
            self.set_query("");
        }
    }

    /// Applies the limits, filter mode and clear choice in `settings`, each only
    /// if it changed. New limits are enforced at `now` and the Highlighted entry
    /// stays on its Entry; a new mode moves it to the first result.
    pub fn apply_settings(&mut self, settings: &Settings, now: RecencyTime) {
        let limits = HistoryLimits::from(settings);
        if limits != self.history.limits() {
            self.change_history(|history| {
                history.set_limits(limits);
                history.open_window(now);
            });
        }
        if settings.filter_mode != self.filter.mode() {
            self.filter.set_mode(settings.filter_mode);
        }
        self.set_clear_filter_field(settings.clear_filter_field);
    }

    /// Takes the choice for the next hide. Unlike `apply_settings`, it leaves
    /// the limits and filter mode alone, so a change made in settings can take
    /// effect at once without applying a pending one early.
    pub fn set_clear_filter_field(&mut self, clear_filter_field: ClearFilterField) {
        self.clear_filter_field = clear_filter_field;
    }

    /// Re-runs the filter and moves the highlight to the first result, unless
    /// the query is unchanged.
    pub fn set_query(&mut self, query: &str) {
        if query != self.filter.query() {
            self.filter.set_query(query);
        }
    }

    pub fn mode(&self) -> FilterMode {
        self.filter.mode()
    }

    /// Re-runs the unchanged query in the other mode, moving the highlight to
    /// the first result, and returns the mode it ends up in.
    pub fn toggle_mode(&mut self) -> FilterMode {
        self.filter.toggle_mode();
        self.filter.mode()
    }

    /// Moves the highlight by one step or one page of `page_size` results,
    /// clamped at both ends without wrapping.
    pub fn move_highlight(&mut self, navigation: Navigation, page_size: usize) {
        self.filter.move_highlight(navigation, page_size);
    }

    /// Requests Selection of the Highlighted entry without changing History,
    /// the query or the highlight. A View-only entry or no Highlighted entry
    /// yields no request.
    pub fn request_selection(&self) -> Option<SelectionRequest> {
        let index = self.filter.highlighted_entry_index()?;
        let entry = &self.history.entries()[index];
        if !entry.is_restorable() {
            return None;
        }
        Some(SelectionRequest::new(
            self.id_at(index),
            entry.content().clone(),
        ))
    }

    /// Completes a Selection request with the Restore outcome at `now`.
    ///
    /// A rejected Restore changes nothing. An accepted Restore promotes the
    /// requested Entry to newest with `now` as its recency, clears the query
    /// and refilters so that Entry is highlighted first. If the Entry was
    /// evicted while the Restore was pending, its Captured content is
    /// reinserted as newest under the same identity and the current limits are
    /// enforced.
    pub fn complete_selection(
        &mut self,
        request: &SelectionRequest,
        outcome: RestoreOutcome,
        now: RecencyTime,
    ) -> Option<Promotion> {
        let promotion = match outcome {
            RestoreOutcome::Rejected => return None,
            RestoreOutcome::Accepted => {
                self.history
                    .promote_or_reinsert(request.id(), request.content().clone(), now)
            }
        };
        self.filter.set_history(&self.history);
        self.filter.set_query("");
        Some(promotion)
    }

    /// Highlights the result at `rank`, clamped to the last result.
    pub fn highlight_rank(&mut self, rank: usize) {
        self.filter.set_highlight(rank);
    }

    /// Rank of the Highlighted entry, or None when there are no results.
    pub fn highlight(&self) -> Option<usize> {
        self.filter.highlight()
    }

    pub fn highlighted(&self) -> Option<PickerResult<'_>> {
        self.filter.highlighted().map(|view| self.result_of(view))
    }

    /// All results in display order, newest first for an empty query.
    ///
    /// Each item computes its Matches when the walk yields it, so a caller
    /// that stops early leaves the rest of the list uncomputed.
    pub fn results(&self) -> impl Iterator<Item = PickerResult<'_>> {
        self.filter.results().map(|view| self.result_of(view))
    }

    /// How many results the current Filter has, in display order.
    pub fn result_count(&self) -> usize {
        self.filter.result_count()
    }

    /// The result at `rank` in display order, or `None` past the last result.
    pub fn result_at(&self, rank: usize) -> Option<PickerResult<'_>> {
        self.filter.result_at(rank).map(|view| self.result_of(view))
    }

    /// Applies a History change and refilters, keeping the Highlighted entry
    /// on its Entry when that Entry is still a result.
    fn change_history<T>(&mut self, change: impl FnOnce(&mut History) -> T) -> T {
        let followed = self.highlighted_entry_id();
        let outcome = change(&mut self.history);
        self.refilter_following(followed);
        outcome
    }

    /// Refilters and keeps the highlight on `followed` at its new rank, or on
    /// the first result when that Entry is no longer a result.
    fn refilter_following(&mut self, followed: Option<EntryId>) {
        self.filter.set_history(&self.history);
        if let Some(rank) = followed.and_then(|id| self.rank_of(id)) {
            self.filter.set_highlight(rank);
        }
    }

    /// The EntryId of the Highlighted entry, read before the History changes.
    fn highlighted_entry_id(&self) -> Option<EntryId> {
        self.filter
            .highlighted_entry_index()
            .map(|index| self.id_at(index))
    }

    fn rank_of(&self, id: EntryId) -> Option<usize> {
        self.filter
            .entry_indices()
            .position(|index| self.id_at(index) == id)
    }

    fn id_at(&self, index: usize) -> EntryId {
        self.history.entries()[index].id()
    }

    fn result_of<'a>(&'a self, view: ResultView<'a>) -> PickerResult<'a> {
        PickerResult {
            id: self.id_at(view.entry_index),
            entry: &self.history.entries()[view.entry_index],
            display_text: view.display_text,
            ranges: view.ranges,
        }
    }
}
