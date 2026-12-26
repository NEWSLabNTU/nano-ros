//! The C entry points of the executor's timing probe: give it a cycle
//! counter, and print its table on demand.
//!
//! `nros_node::executor::pass_probe` is Rust, so a C or C++ application
//! cannot call it. Like `rclc_set_trace_sink`, the symbols are unconditional
//! and the bodies are gated: an image built without `pass-timing-probe`
//! still links, and each call answers 0.

/// Install `reader` as the counter the executor's timing probe reads,
/// counting at `clock_hz` and `bits` wide; `NULL` goes back to the platform
/// clock.
///
/// Without a reader the probe reads the platform clock
/// (`nros_platform_clock_ns`). On a port whose clock is the kernel tick, such
/// as FreeRTOS at 1 kHz, every reading is then 0 or one tick, so install the
/// CPU's cycle counter instead, before the executor spins. On a Cortex-R52 the
/// counter is PMCCNTR, 32 bits, counting at the CPU clock:
///
/// ```c
/// static uint64_t read_pmccntr(void) {
///     uint32_t c;
///     __asm__ volatile("mrc p15, 0, %0, c9, c13, 0" : "=r"(c)); // PMCCNTR
///     return c;
/// }
///
/// static void enable_pmccntr(void) {
///     uint32_t v;
///     __asm__ volatile("mrc p15, 0, %0, c9, c12, 0" : "=r"(v)); // PMCR
///     __asm__ volatile("mcr p15, 0, %0, c9, c12, 0" :: "r"(v | 1u)); // PMCR.E
///     __asm__ volatile("mcr p15, 0, %0, c9, c12, 1" :: "r"(1u << 31)); // PMCNTENSET.C
/// }
///
/// enable_pmccntr();
/// rclc_set_timing_cycle_reader(read_pmccntr, 800000000u, 32); // Hz, bits
/// ```
///
/// A reader returns its raw count: the probe takes each difference modulo
/// `2^bits`, so a 32-bit counter needs no extension in software (`bits` of 0
/// or 64 and above mean 64). That is correct only while a reading spans
/// less than one wrap (`2^bits / clock_hz`; a 32-bit PMCCNTR wraps about
/// every 5.4 s at 800 MHz), since a longer one reads as a short one. The
/// report states the counter's width, and `wrap_safe 0` when a reading
/// passes half a wrap, which the profile writer refuses.
///
/// Returns 1 when the probe is built in (`pass-timing-probe`), 0 when it is
/// not, in which case the call does nothing.
///
/// # Safety
/// `reader` must be a valid function pointer with this C ABI, or `NULL`. It
/// is called on every pass of every executor, from each executor's own
/// task, so it must be re-entrant, must not block and must not unwind. It
/// must remain valid until it is replaced or cleared.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_set_timing_cycle_reader(
    reader: Option<unsafe extern "C" fn() -> u64>,
    clock_hz: u64,
    bits: u32,
) -> i32 {
    #[cfg(all(feature = "pass-timing-probe", feature = "rmw-cffi"))]
    {
        nros_node::executor::pass_probe::set_cycle_reader(reader.map(|f| (f, clock_hz, bits)));
        1
    }
    #[cfg(not(all(feature = "pass-timing-probe", feature = "rmw-cffi")))]
    {
        let _ = (reader, clock_hz, bits);
        0
    }
}

/// Print the timing probe's table now, through the `nros` logger, as the
/// `NROS_TIMING_V1` lines `scripts/bench/timing-log-to-profile.py` reads.
///
/// The table also prints when the first executor closes; this is for an
/// image that never stops its executor. Safe to call from any task: it only
/// reads the probe's counters, and it does not reset them, so readings stay
/// high-water marks over the whole run and the report at close still prints.
/// Prints nothing while nothing has been measured.
///
/// Returns 1 when the probe is built in (`pass-timing-probe`), 0 when it is
/// not, in which case the call does nothing.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_print_timing_report() -> i32 {
    #[cfg(all(feature = "pass-timing-probe", feature = "rmw-cffi"))]
    {
        nros_node::executor::pass_probe::log_report();
        1
    }
    #[cfg(not(all(feature = "pass-timing-probe", feature = "rmw-cffi")))]
    {
        0
    }
}
