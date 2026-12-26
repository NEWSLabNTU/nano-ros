// Copyright (c) 2026, NEWSLab NTU.
// SPDX-License-Identifier: Apache-2.0

//! The executor's own timing probe: how long the contract-monitor check and
//! the end-of-pass chores take, measured on the board that runs them.
//!
//! The response-time analysis charges both from the board's timing profile
//! (`monitor_check_us`, `[pass_chores]`). Measuring them took a patched
//! `spin.rs`. With the `pass-timing-probe` feature, every pass brackets the two
//! with a cycle counter and keeps, per executor shape, the least and greatest
//! reading and how many it took. The probe prints the table when the executor
//! closes, as `NROS_TIMING_V1` lines that `scripts/bench/timing-log-to-profile.py`
//! turns into a profile.
//!
//! * The monitor check is keyed by the rows it walks (rate/latency rows plus
//!   age rows), because its cost grows with them.
//! * The chores are keyed by the executor's shape: entries in use and capacity
//!   (`max_cbs`). The profile states them as a line over that shape.
//!
//! The counter is the platform clock (`nros_platform_clock_ns`, counted at
//! 1 GHz) unless the board or the application installs a finer one with
//! [`set_cycle_reader`], such as a CPU cycle counter. What the low digits of
//! the platform clock are worth is per port: on a port whose clock is the
//! kernel tick, install a cycle counter, or every reading is 0 or one tick.
//!
//! A reading is a high-water mark over the passes the run made, not a bound.
//! Off by default: without the feature the hooks compile out.

#![cfg(feature = "pass-timing-probe")]

use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use portable_atomic::AtomicU64;

/// A board's cycle counter: monotonic, read in its own units.
pub type CycleReader = unsafe extern "C" fn() -> u64;

/// Monitor-check rows tracked one by one; more fold into the last bucket.
pub const MAX_ROWS: usize = 32;

/// Executor shapes the chores table holds. One image has one shape per
/// executor, so a handful is plenty; a shape past them is counted as dropped.
pub const MAX_SHAPES: usize = 8;

static READER: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static CLOCK_HZ: AtomicU64 = AtomicU64::new(0);
static REPORTED: AtomicBool = AtomicBool::new(false);
static DROPPED_SHAPES: AtomicU64 = AtomicU64::new(0);

struct Stat {
    min: AtomicU64,
    max: AtomicU64,
    n: AtomicU64,
}

impl Stat {
    const fn new() -> Self {
        Self {
            min: AtomicU64::new(u64::MAX),
            max: AtomicU64::new(0),
            n: AtomicU64::new(0),
        }
    }

    fn record(&self, v: u64) {
        self.min.fetch_min(v, Ordering::Relaxed);
        self.max.fetch_max(v, Ordering::Relaxed);
        self.n.fetch_add(1, Ordering::Relaxed);
    }

    fn read(&self) -> Option<(u64, u64, u64)> {
        let n = self.n.load(Ordering::Relaxed);
        (n > 0).then(|| {
            (
                self.min.load(Ordering::Relaxed),
                self.max.load(Ordering::Relaxed),
                n,
            )
        })
    }

    fn clear(&self) {
        self.min.store(u64::MAX, Ordering::Relaxed);
        self.max.store(0, Ordering::Relaxed);
        self.n.store(0, Ordering::Relaxed);
    }
}

static MONITOR: [Stat; MAX_ROWS + 1] = [const { Stat::new() }; MAX_ROWS + 1];

/// `(entries << 32 | capacity) + 1`; 0 marks a free slot.
static SHAPE_KEYS: [AtomicU64; MAX_SHAPES] = [const { AtomicU64::new(0) }; MAX_SHAPES];
static CHORES: [Stat; MAX_SHAPES] = [const { Stat::new() }; MAX_SHAPES];

/// Install a cycle counter counting at `clock_hz`, in place of the platform
/// clock. Call before the executor spins. `None` goes back to the platform
/// clock.
pub fn set_cycle_reader(reader: Option<(CycleReader, u64)>) {
    match reader {
        Some((f, hz)) => {
            CLOCK_HZ.store(hz, Ordering::Relaxed);
            READER.store(f as *mut (), Ordering::Release);
        }
        None => {
            READER.store(core::ptr::null_mut(), Ordering::Release);
            CLOCK_HZ.store(0, Ordering::Relaxed);
        }
    }
}

#[cfg(feature = "rmw-cffi")]
unsafe extern "C" {
    fn nros_platform_clock_ns() -> u64;
}

/// The counter's rate, Hz: the installed reader's, else the platform
/// clock's 1 GHz, else `None` (no counter in this build).
fn clock_hz() -> Option<u64> {
    if !READER.load(Ordering::Acquire).is_null() {
        return Some(CLOCK_HZ.load(Ordering::Relaxed));
    }
    if cfg!(feature = "rmw-cffi") {
        Some(1_000_000_000)
    } else {
        None
    }
}

/// One counter reading, or `None` when this build has no counter.
#[inline]
pub(crate) fn now() -> Option<u64> {
    let ptr = READER.load(Ordering::Acquire);
    if !ptr.is_null() {
        // SAFETY: installed by `set_cycle_reader` from a `CycleReader`; the
        // Release store pairs with this Acquire load.
        let f: CycleReader = unsafe { core::mem::transmute(ptr) };
        return Some(unsafe { f() });
    }
    #[cfg(feature = "rmw-cffi")]
    {
        // SAFETY: the platform port that linked the binary exports it (the
        // executor's own clock depends on the same symbol).
        Some(unsafe { nros_platform_clock_ns() })
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        None
    }
}

/// End a monitor-check bracket started at `t0`, walking `rows` rows.
#[inline]
pub(crate) fn monitor_done(t0: Option<u64>, rows: usize) {
    if let (Some(t0), Some(t1)) = (t0, now()) {
        MONITOR[rows.min(MAX_ROWS)].record(t1.wrapping_sub(t0));
    }
}

/// End a chores bracket started at `t0`, on an executor with `entries` in use
/// of `capacity`.
#[inline]
pub(crate) fn chores_done(t0: Option<u64>, entries: usize, capacity: usize) {
    let (Some(t0), Some(t1)) = (t0, now()) else {
        return;
    };
    let key = ((entries as u64) << 32 | (capacity as u64 & 0xffff_ffff)) + 1;
    for (slot, stat) in SHAPE_KEYS.iter().zip(CHORES.iter()) {
        let k = slot.load(Ordering::Acquire);
        if k == key {
            stat.record(t1.wrapping_sub(t0));
            return;
        }
        if k == 0 {
            match slot.compare_exchange(0, key, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    stat.record(t1.wrapping_sub(t0));
                    return;
                }
                Err(other) if other == key => {
                    stat.record(t1.wrapping_sub(t0));
                    return;
                }
                Err(_) => continue,
            }
        }
    }
    DROPPED_SHAPES.fetch_add(1, Ordering::Relaxed);
}

/// The marker every line starts with, as the timing suite prints it.
pub const MARKER: &str = "NROS_TIMING_V1";

/// Print the table, one `NROS_TIMING_V1` line per call of `emit`:
///
/// ```text
/// NROS_TIMING_V1  condition  clock_hz       <hz>
/// NROS_TIMING_V1  condition  counter_valid  0|1
/// NROS_TIMING_V1  term       monitor_check  <min> <max> <n>        (over every row count)
/// NROS_TIMING_V1  shape      monitor_check  <rows> <min> <max> <n>
/// NROS_TIMING_V1  shape      pass_chores    <entries> <capacity> <min> <max> <n>
/// ```
///
/// Fields are tab-separated, counts in counter units. `counter_valid` is 0
/// when the counter never moved across any bracket, so a dead counter cannot
/// read as free. Prints nothing when nothing was measured.
pub fn report(mut emit: impl FnMut(core::fmt::Arguments<'_>)) {
    let Some(hz) = clock_hz() else { return };
    let rows: heapless::Vec<(usize, (u64, u64, u64)), { MAX_ROWS + 1 }> = MONITOR
        .iter()
        .enumerate()
        .filter_map(|(r, s)| s.read().map(|v| (r, v)))
        .collect();
    let shapes: heapless::Vec<(u64, (u64, u64, u64)), MAX_SHAPES> = SHAPE_KEYS
        .iter()
        .zip(CHORES.iter())
        .filter_map(|(k, s)| {
            let k = k.load(Ordering::Acquire);
            (k != 0).then(|| s.read().map(|v| (k - 1, v))).flatten()
        })
        .collect();
    if rows.is_empty() && shapes.is_empty() {
        return;
    }
    let moved = rows.iter().any(|(_, v)| v.1 > 0) || shapes.iter().any(|(_, v)| v.1 > 0);
    emit(format_args!("{MARKER}\tcondition\tclock_hz\t{hz}"));
    emit(format_args!(
        "{MARKER}\tcondition\tcounter_valid\t{}",
        u8::from(moved)
    ));
    if let Some((mn, mx, n)) = rows
        .iter()
        .fold(None, |acc: Option<(u64, u64, u64)>, (_, v)| {
            Some(match acc {
                None => *v,
                Some(a) => (a.0.min(v.0), a.1.max(v.1), a.2 + v.2),
            })
        })
    {
        emit(format_args!(
            "{MARKER}\tterm\tmonitor_check\t{mn}\t{mx}\t{n}"
        ));
    }
    for (r, (mn, mx, n)) in &rows {
        emit(format_args!(
            "{MARKER}\tshape\tmonitor_check\t{r}\t{mn}\t{mx}\t{n}"
        ));
    }
    for (k, (mn, mx, n)) in &shapes {
        let (entries, capacity) = (k >> 32, k & 0xffff_ffff);
        emit(format_args!(
            "{MARKER}\tshape\tpass_chores\t{entries}\t{capacity}\t{mn}\t{mx}\t{n}"
        ));
    }
    let dropped = DROPPED_SHAPES.load(Ordering::Relaxed);
    if dropped > 0 {
        emit(format_args!(
            "pass-timing-probe: {dropped} chores reading(s) on more than {MAX_SHAPES} executor shapes were not kept"
        ));
    }
}

/// [`report`] through the `nros` logger, once per process: the first
/// executor to close prints, so an image with several does not print the
/// same table twice.
pub(crate) fn report_once() {
    if REPORTED.swap(true, Ordering::AcqRel) {
        return;
    }
    report(|line| {
        nros_log::log_info!(nros_log::get_logger("nros"), "{line}");
    });
}

/// Forget every reading and allow the next [`report_once`]. For tests.
#[doc(hidden)]
pub fn clear_for_test() {
    for s in MONITOR.iter().chain(CHORES.iter()) {
        s.clear();
    }
    for k in &SHAPE_KEYS {
        k.store(0, Ordering::Relaxed);
    }
    DROPPED_SHAPES.store(0, Ordering::Relaxed);
    REPORTED.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::AtomicU64 as StdAtomicU64;
    extern crate std;
    use std::{string::String, vec::Vec};

    static FAKE: StdAtomicU64 = StdAtomicU64::new(0);
    unsafe extern "C" fn fake() -> u64 {
        FAKE.load(Ordering::Relaxed)
    }

    fn bracket(cost: u64, f: impl FnOnce(Option<u64>)) {
        let t0 = now();
        FAKE.fetch_add(cost, Ordering::Relaxed);
        f(t0);
    }

    fn lines() -> Vec<String> {
        let mut out = Vec::new();
        report(|a| out.push(std::format!("{a}")));
        out
    }

    // One test: the probe's state is process-global, and the lane runs this
    // module in a process of its own.
    #[test]
    fn the_probe_keeps_each_shapes_least_and_greatest_reading_and_prints_them() {
        clear_for_test();
        set_cycle_reader(Some((fake, 25_000_000)));
        assert!(lines().is_empty(), "nothing measured prints nothing");

        for cost in [40, 90, 60] {
            bracket(cost, |t0| monitor_done(t0, 2));
        }
        bracket(500, |t0| monitor_done(t0, MAX_ROWS + 7));
        for cost in [700, 300] {
            bracket(cost, |t0| chores_done(t0, 3, 8));
        }
        bracket(1200, |t0| chores_done(t0, 5, 16));

        let out = lines();
        let want = [
            "NROS_TIMING_V1\tcondition\tclock_hz\t25000000",
            "NROS_TIMING_V1\tcondition\tcounter_valid\t1",
            "NROS_TIMING_V1\tterm\tmonitor_check\t40\t500\t4",
            "NROS_TIMING_V1\tshape\tmonitor_check\t2\t40\t90\t3",
            // Rows past the table fold into its last bucket.
            "NROS_TIMING_V1\tshape\tmonitor_check\t32\t500\t500\t1",
            "NROS_TIMING_V1\tshape\tpass_chores\t3\t8\t300\t700\t2",
            "NROS_TIMING_V1\tshape\tpass_chores\t5\t16\t1200\t1200\t1",
        ];
        assert_eq!(out, want);

        // A counter that never moved must not read as free.
        clear_for_test();
        bracket(0, |t0| chores_done(t0, 1, 1));
        assert!(
            lines().contains(&String::from("NROS_TIMING_V1\tcondition\tcounter_valid\t0")),
            "a dead counter is reported as one"
        );

        // More shapes than the table holds are counted, never silently lost.
        clear_for_test();
        for e in 0..(MAX_SHAPES + 2) {
            bracket(1, |t0| chores_done(t0, e, 64));
        }
        let out = lines();
        assert_eq!(
            out.iter().filter(|l| l.contains("\tpass_chores\t")).count(),
            MAX_SHAPES
        );
        assert!(
            out.last().unwrap().contains("2 chores reading(s)"),
            "{out:?}"
        );

        // `report_once` prints for the first executor to close only.
        clear_for_test();
        assert!(!REPORTED.load(Ordering::Relaxed));
        report_once();
        assert!(REPORTED.load(Ordering::Relaxed));
        set_cycle_reader(None);
    }
}
