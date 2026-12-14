//! A manually-run release probe of the filter's retained memory and the
//! timings of setting a query plus painting one viewport.
//!
//! Run it with `cargo run -p rappel-core --release --example filter_probe`.
//! This is not a test: it measures allocations with a counting global
//! allocator, which needs its own process and a release build to mean
//! anything. It reports the bytes the Filter retains, the `set_query` plus
//! one-painted-viewport cost of the measured cases, a query that matches
//! nothing, and a rejected empty or repeated Capture over a full History,
//! which should allocate nothing and leave the results and highlight as they
//! were. Timings are printed against a frame target but are machine-dependent
//! evidence, so they never change the exit code. Pass `--check` to make a
//! failed budget, range or rejected-capture gate exit nonzero; without it the
//! probe always exits 0 after printing, so a casual invocation never fails a
//! shell script.

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rappel_core::{Capture, EntryId, FilterMode, Picker, RecencyTime, Settings};

const MIB: usize = 1024 * 1024;
const TEN_MIB: usize = 10 * MIB;
const ENTRY_BYTES: usize = 10 * 1024;
const ENTRY_COUNT: usize = 1_000;
const VIEWPORT_ROWS: usize = 40;

/// The frame budget a `set_query` plus one painted viewport is measured
/// against: about one 60 Hz frame. Only the PASS/FAIL line uses it; the exit
/// code never depends on a timing.
const FRAME_TARGET: Duration = Duration::from_millis(16);

/// Bytes allocated by the whole process and not yet freed.
static LIVE: AtomicUsize = AtomicUsize::new(0);

/// High-water mark of `LIVE`, reset at the start of each scenario.
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// A counting wrapper around `System`, so the probe can report the bytes the
/// History and Filter keep alive without asking either for private fields.
struct CountingAlloc;

impl CountingAlloc {
    fn gained(bytes: usize) {
        let live = LIVE.fetch_add(bytes, Ordering::Relaxed) + bytes;
        PEAK.fetch_max(live, Ordering::Relaxed);
    }

    fn lost(bytes: usize) {
        let _ = LIVE.try_update(Ordering::Relaxed, Ordering::Relaxed, |live| {
            Some(live.saturating_sub(bytes))
        });
    }
}

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            Self::gained(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            Self::gained(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        Self::lost(layout.size());
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !new_ptr.is_null() {
            if new_size >= layout.size() {
                Self::gained(new_size - layout.size());
            } else {
                Self::lost(layout.size() - new_size);
            }
        }
        new_ptr
    }
}

#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

fn live() -> usize {
    LIVE.load(Ordering::Relaxed)
}

fn peak() -> usize {
    PEAK.load(Ordering::Relaxed)
}

/// Lays the peak marker at the current live size and returns that size, so a
/// scenario's peak covers only the scenario's own allocations.
fn begin_scenario() -> usize {
    let baseline = live();
    PEAK.store(baseline, Ordering::Relaxed);
    baseline
}

fn at(seconds: u64) -> RecencyTime {
    RecencyTime::new(Duration::from_secs(seconds))
}

fn substring_settings() -> Settings {
    Settings {
        filter_mode: FilterMode::Substring,
        ..Settings::default()
    }
}

fn print_time(label: &str, elapsed: Duration) {
    println!("  {label:<22} {:>10.3} ms", elapsed.as_secs_f64() * 1e3);
}

fn print_bytes(label: &str, bytes: usize) {
    let mib = bytes as f64 / MIB as f64;
    println!("  {label:<22} {bytes:>12} B  {mib:>8.2} MiB");
}

/// Times requesting the ranges of one painted viewport, starting at `start`
/// and covering up to `rows` results that exist. Returns the elapsed time and
/// the number of Match ranges the painted results expose.
fn paint_viewport(picker: &Picker, start: usize, rows: usize) -> (Duration, usize) {
    let started = Instant::now();
    let mut painted = 0usize;
    for offset in 0..rows {
        let Some(result) = picker.result_at(start + offset) else {
            break;
        };
        painted = painted.wrapping_add(result.ranges().len());
    }
    black_box(painted);
    (started.elapsed(), painted)
}

/// A prose Entry of exactly `bytes` ASCII bytes, built once with a known
/// capacity and shrunk so the Entry holds no spare capacity.
fn prose_of(bytes: usize) -> String {
    const SENTENCE: &str =
        "The quick brown fox jumps over the lazy dog while the harbour lights blink. ";
    let mut prose = String::with_capacity(bytes + SENTENCE.len());
    while prose.len() < bytes {
        prose.push_str(SENTENCE);
    }
    prose.truncate(bytes);
    prose.shrink_to_fit();
    prose
}

/// One unique ~10 KiB Entry whose only "alpha gamma" is the leading one.
fn filler_entry(index: usize) -> String {
    const FILLER: &str = "lorem ipsum dolor sit amet consectetur adipiscing elit ";
    let mut text = String::with_capacity(ENTRY_BYTES);
    text.push_str(&format!("entry {index:04} alpha gamma "));
    while text.len() < ENTRY_BYTES {
        text.push_str(FILLER);
    }
    text.truncate(ENTRY_BYTES);
    text.shrink_to_fit();
    text
}

/// Scenario (a): one 10 MiB Entry made entirely of "a", with a query that
/// matches every position of it. Returns whether the Filter stayed inside
/// twice the Entry's text.
fn probe_one_huge_matching_entry() -> bool {
    let settings = substring_settings();
    let text_bytes = TEN_MIB;
    begin_scenario();

    let mut picker = Picker::new(&settings);
    // The baseline still holds any books the Picker allocates up front.
    let empty_live = live();

    let started = Instant::now();
    picker.capture(Capture::new("a".repeat(text_bytes), at(1)));
    let capture = started.elapsed();
    let after_capture_live = live();

    let started = Instant::now();
    picker.set_query("a");
    let query = started.elapsed();
    let after_query_live = live();

    let (paint, ranges) = paint_viewport(&picker, 0, VIEWPORT_ROWS);
    let after_paint_live = live();
    let scenario_peak = peak();
    let results = picker.result_count();

    // The Empty Picker baseline excludes both shares below. `entry_share` is
    // the prepared text the Filter retains per Entry while that Entry stays in
    // the History. `query_growth` is the scratch the run grew, which is
    // Filter-wide, plus the owned range list each painted result keeps, so it
    // is not charged to one Entry. For an ASCII Entry the scratch adds almost
    // nothing, because matching reads the prepared text in place.
    let entry_share_bytes = after_capture_live.saturating_sub(empty_live + text_bytes);
    let query_growth_bytes = after_paint_live.saturating_sub(after_capture_live);
    let filter_total_bytes = entry_share_bytes + query_growth_bytes;
    let entry_ratio = entry_share_bytes as f64 / text_bytes as f64;
    let total_ratio = filter_total_bytes as f64 / text_bytes as f64;
    let inside_budget = filter_total_bytes <= 2 * text_bytes;

    println!();
    println!("(a) one 10 MiB fully matching Entry, query \"a\"");
    print_time("capture", capture);
    print_time("query", query);
    print_time("paint viewport", paint);
    print_bytes("live empty picker", empty_live);
    print_bytes("live after capture", after_capture_live);
    print_bytes("live after query", after_query_live);
    print_bytes("live after paint", after_paint_live);
    print_bytes("peak", scenario_peak);
    print_bytes("text_bytes", text_bytes);
    print_bytes("entry share", entry_share_bytes);
    print_bytes("query growth", query_growth_bytes);
    print_bytes("filter total", filter_total_bytes);
    println!("  entry ratio            {entry_ratio:>10.2}x");
    println!("  total ratio            {total_ratio:>10.2}x");
    println!("  results               {results:>10}");
    println!("  ranges found          {ranges:>10}");
    println!(
        "  filter total <= 2 * text_bytes: {}",
        if inside_budget { "PASS" } else { "FAIL" }
    );

    inside_budget
}

/// Scenario (b): one 10 MiB English prose Entry whose query hits many times.
fn probe_one_huge_prose_entry() {
    let settings = substring_settings();
    begin_scenario();

    let mut picker = Picker::new(&settings);
    let empty_live = live();

    let started = Instant::now();
    picker.capture(Capture::new(prose_of(TEN_MIB), at(1)));
    let capture = started.elapsed();
    let after_capture_live = live();

    let started = Instant::now();
    picker.set_query("the");
    let query = started.elapsed();
    let after_query_live = live();

    let (paint, ranges) = paint_viewport(&picker, 0, VIEWPORT_ROWS);
    let frame = query + paint;
    let scenario_peak = peak();
    let results = picker.result_count();

    println!();
    println!("(b) one 10 MiB English prose Entry, query \"the\"");
    print_time("capture", capture);
    print_time("set_query", query);
    print_time("paint viewport", paint);
    print_time("set_query + viewport", frame);
    print_bytes("live empty picker", empty_live);
    print_bytes("live after capture", after_capture_live);
    print_bytes("live after query", after_query_live);
    print_bytes("peak", scenario_peak);
    print_bytes("text_bytes", TEN_MIB);
    println!("  results               {results:>10}");
    println!("  ranges found          {ranges:>10}");
}

/// Scenario (c): a full default History of 1000 unique ~10 KiB Entries.
/// Scenario (c): a full default History of 1000 unique ~10 KiB Entries.
///
/// Returns the Picker so scenario (d) can reuse the same History.
fn probe_many_small_entries() -> Picker {
    let settings = substring_settings();
    begin_scenario();

    let mut picker = Picker::new(&settings);
    let empty_live = live();

    let started = Instant::now();
    for index in 0..ENTRY_COUNT {
        picker.capture(Capture::new(filler_entry(index), at(index as u64 + 1)));
    }
    let capture = started.elapsed();
    let after_capture_live = live();

    let started = Instant::now();
    picker.set_query("alpha gamma");
    let query = started.elapsed();
    let after_query_live = live();

    let (paint, ranges) = paint_viewport(&picker, 400, VIEWPORT_ROWS);
    let frame = query + paint;
    let within_frame = frame <= FRAME_TARGET;
    let scenario_peak = peak();
    let after_paint_live = live();
    let results = picker.result_count();
    let text_bytes = ENTRY_COUNT * ENTRY_BYTES;
    let filter_total_bytes = after_query_live.saturating_sub(empty_live + text_bytes);

    println!();
    println!("(c) {ENTRY_COUNT} unique {ENTRY_BYTES} B Entries, query \"alpha gamma\"");
    print_time("capture all", capture);
    print_time("set_query", query);
    print_time("paint viewport", paint);
    print_time("set_query + viewport", frame);
    print_bytes("live empty picker", empty_live);
    print_bytes("live after captures", after_capture_live);
    print_bytes("live after query", after_query_live);
    print_bytes("live after paint", after_paint_live);
    print_bytes("peak", scenario_peak);
    print_bytes("text_bytes", text_bytes);
    print_bytes("filter total", filter_total_bytes);
    println!(
        "  filter bytes per entry {:>10} B",
        filter_total_bytes / ENTRY_COUNT
    );
    println!("  results               {results:>10}");
    println!("  ranges found          {ranges:>10}");
    print_frame(within_frame);

    picker
}

/// The observable state a rejected Capture must leave untouched.
#[derive(PartialEq)]
struct CaptureState {
    count: usize,
    ids: Vec<EntryId>,
    highlight: Option<usize>,
}

fn capture_state(picker: &Picker) -> CaptureState {
    CaptureState {
        count: picker.result_count(),
        ids: picker.results().map(|result| result.id()).collect(),
        highlight: picker.highlight(),
    }
}

/// Scenario (d): an empty Capture and a repeat of the newest Entry over the
/// full History of 1000 Entries.
///
/// The History rejects both, so neither may allocate or change the result
/// count, the display order or the Highlighted rank. The highlight is moved
/// off the first rank before measuring, so a refilter that reset it would show.
/// Both facts are deterministic and gate `--check`; the timings only report.
fn probe_rejected_captures(picker: &mut Picker) -> bool {
    let duplicate = Capture::new(filler_entry(ENTRY_COUNT - 1), at(ENTRY_COUNT as u64 + 1));
    let empty = Capture::new("", at(ENTRY_COUNT as u64 + 2));

    picker.highlight_rank(VIEWPORT_ROWS);
    let before = capture_state(picker);

    begin_scenario();
    let baseline = live();

    let started = Instant::now();
    picker.capture(duplicate);
    let duplicate_time = started.elapsed();

    let started = Instant::now();
    picker.capture(empty);
    let empty_time = started.elapsed();

    let allocated = peak().saturating_sub(baseline);
    let after = capture_state(picker);

    let no_allocation = allocated == 0;
    let unchanged = before == after;

    println!();
    println!(
        "(d) {ENTRY_COUNT} unique {ENTRY_BYTES} B Entries, one repeated and one empty Capture"
    );
    print_time("capture duplicate", duplicate_time);
    print_time("capture empty", empty_time);
    print_time("both captures", duplicate_time + empty_time);
    print_bytes("allocated", allocated);
    println!("  results before        {:>10}", before.count);
    println!("  results after         {:>10}", after.count);
    println!(
        "  rejected captures allocate nothing: {}",
        if no_allocation { "PASS" } else { "FAIL" }
    );
    println!(
        "  results, order and highlight unchanged: {}",
        if unchanged { "PASS" } else { "FAIL" }
    );
    println!(
        "  both captures <= 16 ms: {}",
        if duplicate_time + empty_time <= FRAME_TARGET {
            "PASS"
        } else {
            "FAIL"
        }
    );

    no_allocation && unchanged
}

/// Scenario (e): a query that matches none of the same History.
///
/// Nothing matches, so no rows are painted; only the query run is timed.
fn probe_non_matching_query(picker: &mut Picker) {
    begin_scenario();

    let started = Instant::now();
    picker.set_query("none of these words");
    let query = started.elapsed();
    let results = picker.result_count();

    println!();
    println!("(e) {ENTRY_COUNT} unique {ENTRY_BYTES} B Entries, query matching nothing");
    print_time("set_query", query);
    print_time("paint viewport", Duration::ZERO);
    print_time("set_query + viewport", query);
    println!("  results               {results:>10}");
    println!("  rows painted                        0");
    print_frame(query <= FRAME_TARGET);
}

/// Scenario (f): one 10 MiB Entry made entirely of "a" under fuzzy ranking.
///
/// The row earns one position pass, so it must still show a Match, and its
/// passes must fit a frame instead of the whole row being decorated up front.
/// The result and range counts are deterministic and gate `--check`; the timing
/// only reports.
fn probe_one_huge_fuzzy_entry() -> bool {
    let settings = Settings {
        filter_mode: FilterMode::Fuzzy,
        ..Settings::default()
    };
    begin_scenario();

    let mut picker = Picker::new(&settings);
    let started = Instant::now();
    picker.capture(Capture::new("a".repeat(TEN_MIB), at(1)));
    let capture = started.elapsed();

    let started = Instant::now();
    picker.set_query("a");
    let query = started.elapsed();

    let (paint, ranges) = paint_viewport(&picker, 0, 1);
    let results = picker.result_count();
    let exact = results == 1 && ranges == 1;

    println!();
    println!("(f) one 10 MiB all-match Entry, fuzzy query \"a\"");
    print_time("capture", capture);
    print_time("set_query", query);
    print_time("paint viewport", paint);
    print_time("set_query + viewport", query + paint);
    println!("  results               {results:>10}");
    println!("  ranges found          {ranges:>10}");
    println!(
        "  one result with one range: {}",
        if exact { "PASS" } else { "FAIL" }
    );
    print_frame(query + paint <= FRAME_TARGET);

    exact
}

/// Prints whether a measured filter frame fits the frame target. This never
/// changes the exit code: it is machine-dependent evidence.
fn print_frame(within_frame: bool) {
    println!(
        "  set_query + viewport <= 16 ms: {}",
        if within_frame { "PASS" } else { "FAIL" }
    );
}

fn main() -> ExitCode {
    let check = std::env::args()
        .skip(1)
        .any(|argument| argument == "--check");
    println!(
        "rappel-core filter probe ({} build)",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );

    // Only deterministic facts gate `--check`: the Filter's retained share for
    // one Entry, the ranges a huge fuzzy row keeps, and the rejected captures
    // leaving no allocation and no observable change. Timings are printed
    // against the frame target but are machine-dependent, so they never change
    // the exit code. (b) only reports.
    let inside_memory_budget = probe_one_huge_matching_entry();
    probe_one_huge_prose_entry();
    let mut many_small = probe_many_small_entries();
    let rejected_captures = probe_rejected_captures(&mut many_small);
    probe_non_matching_query(&mut many_small);
    let huge_fuzzy_ranges = probe_one_huge_fuzzy_entry();

    println!();
    if check && !(inside_memory_budget && huge_fuzzy_ranges && rejected_captures) {
        println!("--check: FAIL");
        ExitCode::FAILURE
    } else if check {
        println!("--check: PASS");
        ExitCode::SUCCESS
    } else {
        println!("probe finished (pass --check to fail on a failed gate)");
        ExitCode::SUCCESS
    }
}
