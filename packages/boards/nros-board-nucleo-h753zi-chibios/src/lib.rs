//! ST Nucleo-H753ZI (STM32H743/H753, Cortex-M7F) on ChibiOS/RT, and its Renode
//! twin (Renode 1.17.0's `nucleo_h753zi` platform).
//!
//! ChibiOS's own startup calls the image's `main`, which hands control to
//! [`NucleoH753zi::run`]: that starts the HAL and the kernel (the main thread
//! is the kernel's from then on) and runs the image's body. The kernel config
//! is the board's (`config/chconf.h`), mirroring the options a host flight
//! firmware runs its ChibiOS with; the build refuses a config that drifts from
//! them.
//!
//! ChibiOS is fetched through the SDK index (`nros setup --source chibios`),
//! never committed, and an image linking it is an internal test result: it is
//! never published.

#![no_std]

use core::fmt;

unsafe extern "C" {
    fn nros_chibios_board_init();
    fn nros_chibios_board_init_at(start: u32);
    fn nros_chibios_raw_ticks() -> u32;
    fn nros_chibios_console_write(buf: *const u8, len: usize);
    fn nros_chibios_park() -> !;
}

/// The board.
pub struct NucleoH753zi;

impl NucleoH753zi {
    /// Start the HAL and the kernel, open the console, then run `body` on the
    /// kernel's main thread. When `body` returns, the main thread parks; the
    /// kernel keeps running whatever threads `body` left.
    pub fn run(body: impl FnOnce()) -> ! {
        // SAFETY: called once, from `main`, before anything touches the kernel.
        unsafe { nros_chibios_board_init() };
        body();
        // SAFETY: the kernel is running (above).
        unsafe { nros_chibios_park() }
    }

    /// [`NucleoH753zi::run`], with the kernel's system time starting at
    /// `start` ticks instead of 0, so an image can cross the 32-bit wrap
    /// (about 71 min at 1 MHz) seconds after boot. Test images only.
    pub fn run_from_systime(start: u32, body: impl FnOnce()) -> ! {
        // SAFETY: called once, from `main`, before anything touches the kernel.
        unsafe { nros_chibios_board_init_at(start) };
        body();
        // SAFETY: the kernel is running (above).
        unsafe { nros_chibios_park() }
    }

    /// The kernel's 32-bit system time, in ticks (1 MHz).
    #[must_use]
    pub fn raw_ticks() -> u32 {
        // SAFETY: reads the system timer; valid once the kernel runs.
        unsafe { nros_chibios_raw_ticks() }
    }
}

/// The board console (USART3, the ST-LINK virtual COM port).
pub struct Console;

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        // SAFETY: a valid buffer of `s.len()` bytes; the serial driver copies it.
        unsafe { nros_chibios_console_write(s.as_ptr(), s.len()) };
        Ok(())
    }
}

/// Write one line to the console.
pub fn console_line(args: fmt::Arguments<'_>) {
    use fmt::Write as _;
    let _ = Console.write_fmt(args);
    let _ = Console.write_str("\r\n");
}
