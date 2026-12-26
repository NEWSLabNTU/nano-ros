//! The C entry point that gives the executor's timing probe a cycle counter.
//!
//! `nros_node::executor::pass_probe::set_cycle_reader` is a Rust `pub fn`,
//! so a C or C++ application cannot call it. Like `rclc_set_trace_sink`, the
//! symbol is unconditional and the body is gated: an image built without
//! `pass-timing-probe` still links, and the call answers 0.

/// Install `reader` as the counter the executor's timing probe reads, counting
/// at `clock_hz`; `NULL` goes back to the platform clock.
///
/// Without a reader the probe reads the platform clock
/// (`nros_platform_clock_ns`). On a port whose clock is the kernel tick, such
/// as FreeRTOS at 1 kHz, every reading is then 0 or one tick, so install the
/// CPU's cycle counter instead, before the executor spins. On a Cortex-R52 the
/// counter is PMCCNTR, counting at the CPU clock:
///
/// ```c
/// // Extend the 32-bit PMCCNTR to 64 bits: the probe subtracts 64-bit
/// // readings, so a reader must not wrap inside one bracket. Called only
/// // from the executor's thread; a wrap missed while idle shifts the high
/// // word between brackets, never inside one.
/// static uint64_t read_pmccntr(void) {
///     static uint32_t last, high;
///     uint32_t c;
///     __asm__ volatile("mrc p15, 0, %0, c9, c13, 0" : "=r"(c)); // PMCCNTR
///     if (c < last) {
///         high++;
///     }
///     last = c;
///     return ((uint64_t)high << 32) | c;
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
/// rclc_set_timing_cycle_reader(read_pmccntr, 800000000u); // the core's Hz
/// ```
///
/// The reader must return a count that does not wrap within one reading:
/// a 64-bit counter, or a narrower one extended in software as above. A
/// 32-bit PMCCNTR wraps about every 5 s at 800 MHz.
///
/// Returns 1 when the probe is built in (`pass-timing-probe`), 0 when it is
/// not, in which case the call does nothing.
///
/// # Safety
/// `reader` must be a valid function pointer with this C ABI, or `NULL`. It
/// is called on every pass of every executor, from each executor's own
/// thread, so it must be re-entrant, must not block and must not unwind. It
/// must remain valid until it is replaced or cleared.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_set_timing_cycle_reader(
    reader: Option<unsafe extern "C" fn() -> u64>,
    clock_hz: u64,
) -> i32 {
    #[cfg(all(feature = "pass-timing-probe", feature = "rmw-cffi"))]
    {
        nros_node::executor::pass_probe::set_cycle_reader(reader.map(|f| (f, clock_hz)));
        1
    }
    #[cfg(not(all(feature = "pass-timing-probe", feature = "rmw-cffi")))]
    {
        let _ = (reader, clock_hz);
        0
    }
}
