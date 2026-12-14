//! A manually-run release probe of the filter's memory footprint.
//!
//! Run it with `cargo run -p rappel-core --release --example filter_probe`.
//! This is not a test: it measures allocations with a counting global
//! allocator, which needs its own process and a release build to mean
//! anything. Pass `--check` to make a failed budget exit nonzero; without it
//! the probe always exits 0 after printing, so a casual invocation never
//! fails a shell script.

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rappel_core::{Capture, FilterMode, Picker, RecencyTime, Settings};

const MIB: usize = 1024 * 1024;
const TEN_MIB: usize = 10 * MIB;
const ENTRY_BYTES: usize = 10 * 1024;
const ENTRY_COUNT: usize = 1_000;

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

    let started = Instant::now();
    let mut visited = 0usize;
    for result in picker.results() {
        for range in result.ranges() {
            visited = visited.wrapping_add(range.start ^ range.end);
        }
    }
    black_box(visited);
    let walk = started.elapsed();
    let after_walk_live = live();
    let scenario_peak = peak();
    let results = picker.result_count();

    // The Empty Picker baseline excludes both shares below. `entry_share` is
    // the prepared text the Filter retains per Entry while that Entry stays in
    // the History. `query_growth` is the scratch and range buffers the run
    // grew, which are Filter-wide: they grow to the largest text and are
    // reused across Entries and runs, so they are not charged to one Entry.
    // For an ASCII Entry the run adds almost nothing, because matching reads
    // the prepared text in place.
    let entry_share_bytes = after_capture_live.saturating_sub(empty_live + text_bytes);
    let query_growth_bytes = after_walk_live.saturating_sub(after_capture_live);
    let filter_total_bytes = entry_share_bytes + query_growth_bytes;
    let entry_ratio = entry_share_bytes as f64 / text_bytes as f64;
    let total_ratio = filter_total_bytes as f64 / text_bytes as f64;
    let inside_budget = filter_total_bytes <= 2 * text_bytes;

    println!();
    println!("(a) one 10 MiB fully matching Entry, query \"a\"");
    print_time("capture", capture);
    print_time("query", query);
    print_time("walk ranges", walk);
    print_bytes("live empty picker", empty_live);
    print_bytes("live after capture", after_capture_live);
    print_bytes("live after query", after_query_live);
    print_bytes("live after walk", after_walk_live);
    print_bytes("peak", scenario_peak);
    print_bytes("text_bytes", text_bytes);
    print_bytes("entry share", entry_share_bytes);
    print_bytes("query growth", query_growth_bytes);
    print_bytes("filter total", filter_total_bytes);
    println!("  entry ratio            {entry_ratio:>10.2}x");
    println!("  total ratio            {total_ratio:>10.2}x");
    println!("  results               {results:>10}");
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
    let scenario_peak = peak();
    let results = picker.result_count();
    let ranges: usize = picker.results().map(|result| result.ranges().len()).sum();

    println!();
    println!("(b) one 10 MiB English prose Entry, query \"the\"");
    print_time("capture", capture);
    print_time("query", query);
    print_bytes("live empty picker", empty_live);
    print_bytes("live after capture", after_capture_live);
    print_bytes("live after query", after_query_live);
    print_bytes("peak", scenario_peak);
    print_bytes("text_bytes", TEN_MIB);
    println!("  results               {results:>10}");
    println!("  ranges kept           {ranges:>10}");
}

/// Scenario (c): a full default History of 1000 unique ~10 KiB Entries.
fn probe_many_small_entries() {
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
    let scenario_peak = peak();
    let results = picker.result_count();
    let text_bytes = ENTRY_COUNT * ENTRY_BYTES;
    let filter_total_bytes = after_query_live.saturating_sub(empty_live + text_bytes);

    println!();
    println!("(c) {ENTRY_COUNT} unique {ENTRY_BYTES} B Entries, query \"alpha gamma\"");
    print_time("capture all", capture);
    print_time("query", query);
    print_bytes("live empty picker", empty_live);
    print_bytes("live after captures", after_capture_live);
    print_bytes("live after query", after_query_live);
    print_bytes("peak", scenario_peak);
    print_bytes("text_bytes", text_bytes);
    print_bytes("filter total", filter_total_bytes);
    println!(
        "  filter bytes per entry {:>10} B",
        filter_total_bytes / ENTRY_COUNT
    );
    println!("  results               {results:>10}");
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

    // Only (a) is gated: it measures the Filter's representation budget for
    // one Entry. (b) and (c) add timing and memory evidence, so they only
    // report.
    let inside_budget = probe_one_huge_matching_entry();
    probe_one_huge_prose_entry();
    probe_many_small_entries();

    println!();
    if check && !inside_budget {
        println!("--check: FAIL");
        ExitCode::FAILURE
    } else if check {
        println!("--check: PASS");
        ExitCode::SUCCESS
    } else {
        println!("probe finished (pass --check to fail on an over-budget Filter)");
        ExitCode::SUCCESS
    }
}
