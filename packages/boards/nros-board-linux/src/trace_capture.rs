// GitHub #7073; the file format is RFC-0142 D7's.
//! The capture of the trace ring on a Linux image.
//!
//! With `NROS_TRACE_OUT` naming a file, a drain thread streams the ring into
//! it (the `NRTR` capture file) every [`FLUSH_MS`], and the
//! process's exit drains what is left. `nros run --trace` sets the variable.
//! Without it, nothing is started and the ring is only a RAM recorder.
//!
//! The thread runs at the default `SCHED_OTHER` policy, below every
//! real-time tier the image runs, and each flush records its own cost (a
//! drain entry), so a reader can tell what capturing cost apart from what
//! it measured.

use std::{
    fs::File,
    io::Write as _,
    sync::{Mutex, OnceLock},
};

use nros::trace_ring;

/// How often the drain thread flushes.
pub const FLUSH_MS: u64 = 100;

/// The open capture file, once started.
static OUT: OnceLock<Mutex<File>> = OnceLock::new();

fn flush() {
    let Some(out) = OUT.get() else { return };
    let Ok(mut file) = out.lock() else { return };
    let mut failed = false;
    let _ = trace_ring::stream_drain(|bytes| {
        if !failed && file.write_all(bytes).is_err() {
            failed = true;
        }
    });
    let _ = file.flush();
}

extern "C" fn flush_at_exit() {
    flush();
}

/// Start the capture if `NROS_TRACE_OUT` names a file. Idempotent; called
/// from the boot funnel before the executor opens.
pub fn start() {
    let Some(path) = ::nros_env::path(&::nros_env::NROS_TRACE_OUT) else {
        return;
    };
    if OUT.get().is_some() {
        return;
    }
    let file = match File::create(&path) {
        Ok(f) => f,
        Err(e) => {
            std::eprintln!(
                "nros: trace capture: cannot create {}: {e}; the trace stays in RAM",
                std::path::Path::new(&path).display()
            );
            return;
        }
    };
    if OUT.set(Mutex::new(file)).is_err() {
        return;
    }
    // SAFETY: registers a plain `extern "C" fn()` with libc; it touches only
    // this module's state, which outlives the process's exit path.
    unsafe { libc::atexit(flush_at_exit) };
    let spawned = std::thread::Builder::new()
        .name("nros-trace".into())
        .spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(FLUSH_MS));
                flush();
            }
        });
    if let Err(e) = spawned {
        std::eprintln!("nros: trace capture: no drain thread ({e}); the file is written at exit");
    }
}
