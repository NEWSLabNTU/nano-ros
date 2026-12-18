//! # nros-board-nuttx
//!
//! **Generic NuttX board scaffolding for nano-ros.**
//!
//! Layer-2 entry-point in the board / BSP abstraction described in
//! `docs/design/0012-board-bsp-integration-architecture.md`. Unlike the
//! `nros-board-{freertos, threadx}` siblings, this crate is THIN by
//! design — NuttX owns the kernel build through its own
//! `apps/external/nano-ros/` + `Make.defs` + `Kconfig` integration (see
//! `integrations/nuttx/`). The Cargo side only needs to ship the boot
//! driver plus the board-init hooks; there is no `build.rs` bundling
//! the NuttX kernel sources here.
//!
//! ## Overlays
//!
//! The `reference-qemu` feature is GONE: it named an optional dep on
//! `nros-board-nuttx-qemu`, which depends on this crate, so it formed a
//! package CYCLE and nothing ever enabled it. Overlays
//! (`nros-board-px4-fmu-v5-nuttx`, `nros-board-<vendor>-<board>-nuttx`) depend
//! on this crate name + can extend the `Config` shape + patch board-specific
//! init via `#[no_mangle]` hooks.
//!
//! A per-board crate implements [`nros_platform::BoardInit`] for its
//! board type (`nros-board-nuttx-qemu` does, for `NuttxQemu`) and may
//! still hand-roll its own `Config`.
//!
//! ## Public contract
//!
//! There is one entry shape: the config-carrying `run` /
//! ~~`run_generic`~~ pair is gone, and so is the `BoardInit` trait
//! `nros-board-common` once declared — it is
//! [`nros_platform::BoardInit`] now.
//!
//! ### `BoardEntry`-shaped `run_entry`
//!
//! - `run_entry` (free fn; `#[cfg(target_os = "nuttx")]`, which is why
//!   this is not a link — a host rustdoc pass does not compile it) —
//!   mirrors the [`nros_platform::BoardEntry::run`] signature so
//!   codegen-emitted `main.rs` can call it without owning a `Config`.
//!   Parameterised on a [`nros_platform::BoardInit`] impl `B` whose
//!   `init_hardware()` takes no argument (overlay state, if any, lives
//!   in `B`'s impl block or in a separate per-board `Config` the Entry
//!   pkg threads through the `setup` closure).
//! - Returns the [`Result`] the closure produces. NuttX is hosted +
//!   POSIX-shaped: `fn main` ends, libstd's runtime calls `exit(0)`.
//!   That is the only family where `run_entry` does not diverge — POSIX
//!   hands `exit_success` / `_failure` off to libc, FreeRTOS / ThreadX
//!   never let `main` return at all, but NuttX's shell dispatch
//!   reclaims the task on a normal return. Returning the `Result` keeps
//!   it observable to a hosted test harness.
//! - No transport-bringup / network-wait step. NuttX brings up
//!   `eth0` (virtio-net etc.) during kernel boot before `main`
//!   runs; `init_hardware` re-applies IP overrides (qemu-arm overlay
//!   uses `SIOCSIFADDR`) and the 5 s sleep at the top of `run_entry`
//!   covers the virtio-net link-up race documented in `node::run`.
//!
//! ## SDK env-var contract
//!
//! NuttX owns the kernel build; the Cargo side reads:
//!
//! | Var | Purpose |
//! |---|---|
//! | `NUTTX_DIR` | Source root for header discovery (used by `nros-platform-cffi`'s NuttX C port). |
//!
//! Compared to FreeRTOS / ThreadX scaffolds, no kernel-source /
//! port-dir / config-dir env vars are read here. NuttX's own
//! `make menuconfig` + `defconfig` flow drives all of that.

// phase-359 W7 — `no_std`, unconditionally.
//
// This used to read `cfg_attr(not(any(feature = "reference-qemu" [removed], target_os =
// "nuttx")), no_std)`: std when the target was NuttX, `no_std` otherwise. The
// predicate existed because the bodies below reached for `std::io::stdout`,
// `std::thread` and `std::process::exit`, so the crate's FLAVOUR had to follow
// whether those bodies were live. None of them reach for std any more — every
// facility they used is exported by `<nros/platform.h>` or NuttX's own libc,
// both of which this image already links — so the predicate has nothing left to
// decide and the crate is one flavour on every target.
//
// See `docs/roadmap/archived/phase-359-drop-std-campaign.md` W7 for what each std
// facility became.
#![no_std]

extern crate alloc;

/// The type of one spawned sched task's executor backing slot, so a board crate
/// that wraps this one's `run_sched_tasks` can name its parameter without
/// depending on `nros` itself. Gated like the `nros` dependency it names
/// (`cfg(not(target_os = "none"))` in this crate's manifest).
#[cfg(not(target_os = "none"))]
pub use ::nros::SchedTaskExecutorBackingSlot;

/// The NuttX system facilities this board used to reach through `std`.
///
/// Every one of them is a call NuttX already exports: the console and `exit`
/// come from its libc (which is what libstd called underneath), and `sleep`
/// comes from the canonical platform ABI this image links as
/// `libnros_platform_nuttx.a`. Nothing here is new capability — it is the same
/// syscall, reached without compiling the standard library to get to it.
#[doc(hidden)]
// issue 1309 / phase-451 W4 — `allow(dead_code)`, deliberately, and NOT a
// `cfg(target_os = "nuttx")` gate.
//
// Every item below is a declaration of, or a thin wrapper over, the NuttX/POSIX
// platform ABI, and the only callers are the `cfg(target_os = "nuttx")` paths
// further down. So on the host build that this crate's membership finally
// provides, they are dead — that is what promotion surfaced.
//
// Gating them to the target would silence the warning and COST the thing the
// promotion was for. This crate spent its whole life in `exclude`, compiled by
// no lane, which is issue 1309 itself; moving these behind a target the host
// lane cannot build puts them straight back where they were. Compiled-and-unused
// still type-checks every signature against `<nros/platform.h>` on every push,
// which is the property worth having — a wrong `-> u64` here is the silent
// garbage issue 1208 is about.
#[allow(dead_code)]
pub mod sys {
    use core::ffi::{c_char, c_int, c_void};

    unsafe extern "C" {
        /// The console. `println!` bottomed out here through libstd's
        /// `Stdout` -> `LineWriter` -> `write(2)`; this is the same fd and the
        /// same syscall with the two wrappers removed.
        fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
        /// What libstd's `process::exit` calls. Same status semantics, so a
        /// caller of `BoardExit::exit_failure` is unaffected.
        fn exit(code: c_int) -> !;
        /// `<nros/platform.h>` — the POSIX platform port NuttX already links.
        fn nros_platform_sleep_s(s: usize);
        /// Ditto — what `std::thread::yield_now` called.
        fn nros_platform_yield_now();
    }

    /// Write every byte of `bytes` to fd 1, tolerating short writes.
    fn write_all(bytes: &[u8]) {
        let mut off = 0usize;
        while off < bytes.len() {
            // SAFETY: `bytes[off..]` is a valid readable range for `len - off`.
            let n = unsafe {
                write(
                    1,
                    bytes.as_ptr().add(off) as *const c_void,
                    bytes.len() - off,
                )
            };
            if n <= 0 {
                // EOF or a hard error — a retry loop here would spin forever on
                // a closed console, and a diagnostic printer must never
                // out-live the thing it is diagnosing.
                return;
            }
            off += n as usize;
        }
    }

    /// A whole formatted line, assembled before it reaches the console.
    ///
    /// The buffer is not an optimisation, it is the ATOMICITY the std path
    /// provided: `println!` locked `Stdout` and its `LineWriter` emitted one
    /// `write(2)` per line, so two sched tasks printing concurrently could not
    /// interleave mid-line. Writing each `core::fmt` fragment straight to fd 1
    /// would have shredded exactly the multi-sched-task diagnostics that issues 0572
    /// and 0579 added — a sched task's identity line arrives interleaved with
    /// another's, and the console stops being readable at the moment it matters.
    ///
    /// A line longer than the buffer degrades to several writes rather than
    /// being truncated: losing atomicity on an over-long line is recoverable,
    /// losing its tail is not.
    struct LineBuf {
        buf: [u8; 512],
        len: usize,
    }

    impl LineBuf {
        const fn new() -> Self {
            Self {
                buf: [0; 512],
                len: 0,
            }
        }
        fn flush(&mut self) {
            if self.len > 0 {
                write_all(&self.buf[..self.len]);
                self.len = 0;
            }
        }
    }

    impl core::fmt::Write for LineBuf {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            for &b in s.as_bytes() {
                if self.len == self.buf.len() {
                    self.flush();
                }
                self.buf[self.len] = b;
                self.len += 1;
            }
            Ok(())
        }
    }

    /// `println!`'s body — format, append the newline, emit as one write.
    pub fn print_line(args: core::fmt::Arguments<'_>) {
        use core::fmt::Write as _;
        let mut line = LineBuf::new();
        let _ = line.write_fmt(args);
        let _ = line.write_str("\n");
        line.flush();
    }

    /// Terminate the task, exactly as `std::process::exit` did.
    pub fn exit_process(code: i32) -> ! {
        // SAFETY: libc `exit` is always callable and diverges.
        unsafe { exit(code as c_int) }
    }

    /// Sleep whole seconds via the platform ABI.
    pub(crate) fn sleep_secs(s: usize) {
        // SAFETY: documented, always callable.
        unsafe { nros_platform_sleep_s(s) }
    }

    /// Yield the CPU via the platform ABI.
    pub(crate) fn yield_now() {
        // SAFETY: documented, always callable.
        unsafe { nros_platform_yield_now() }
    }

    /// Spawn a detached sched task with an explicit stack size (issue 0246).
    ///
    /// phase-364 W3 — this now goes through the ABI's own `task_init`, with a
    /// `nros_platform_task_attr_t`. It used to call ~~`nros_nuttx_spawn_sched_task`~~, a
    /// bespoke C shim in `nuttx_run_sched_tasks.c`, written for one reason: the ABI
    /// had no portable way to ask for a stack size, and building a
    /// `pthread_attr_t` from Rust is issue 0570 (a 20-byte Rust mirror met
    /// NuttX's 56-byte struct and `pthread_attr_init` smashed 36 bytes of the
    /// caller's frame). The attribute struct is the ABI's now, so the shim has
    /// nothing left to do — and the layout that must not be mirrored stays
    /// inside the port, which is where it always belonged.
    ///
    /// Returns 0 on success, else the platform return code (`NOMEM` for a
    /// transient refusal — issue 0246's case — which the caller retries).
    ///
    /// `priority` is the sched task's DECLARED NuttX priority (0 = undeclared). It is
    /// passed in the attribute rather than left to the sched task's self-apply at
    /// entry, because those two are not equivalent under SCHED_FIFO: a task
    /// born with `INHERIT` starts at the SPAWNING sched task's priority, and the
    /// spawner here is the boot sched task — the highest-priority one. On a
    /// single-core guest an equal-priority FIFO peer does not preempt, so the
    /// new sched task ran only when the boot sched task's spin happened to block, and its
    /// self-apply (with the marker RFC-0052 requires) was reached late or not
    /// within the cell's window. Measured 1 of 5 runs passing before this,
    /// which read as a flake and was a priority inversion for the whole
    /// interval between spawn and self-apply.
    pub(crate) fn spawn_sched_task(
        name: &str,
        stack_bytes: usize,
        priority: i64,
        entry: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        arg: *mut c_void,
    ) -> i32 {
        /// `NROS_PLATFORM_PRIORITY_RAW(n)` from `<nros/platform.h>` — the band's
        /// escape hatch for "this number is already in the kernel's own units",
        /// which a `[tasks.<name>.nuttx] priority` is by construction.
        const fn raw(n: i32) -> i32 {
            -0x4000_0000 - n
        }
        // `SchedTaskSpec::priority` is `i64` (one field for every kernel's range);
        // NuttX's is 1..=255, so anything outside that is not a priority this
        // port can express and falls back to INHERIT rather than wrapping into
        // some other sched task's band.
        let priority = i32::try_from(priority)
            .ok()
            .filter(|p| (1..=255).contains(p));
        /// Mirrors `nros_platform_task_attr_t` from `<nros/platform.h>`.
        #[repr(C)]
        struct TaskAttr {
            name: *const c_char,
            stack_bytes: usize,
            stack_mem: *mut c_void,
            priority: i32,
            core: i8,
            flags: u8,
        }
        const DETACHED: u8 = 0x01;

        unsafe extern "C" {
            fn nros_platform_task_init(
                task: *mut c_void,
                attr: *mut c_void,
                entry: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
                arg: *mut c_void,
            ) -> i8;
            fn nros_platform_task_storage_size() -> usize;
            fn nros_platform_task_storage_align() -> usize;
        }

        // Same NUL-terminated stack copy the `apply_sched_task_*` shims use — a
        // `SchedTaskSpec` name is a `&str`, never a C string.
        let mut name_buf = [0u8; 64];
        let n = name.len().min(63);
        name_buf[..n].copy_from_slice(&name.as_bytes()[..n]);

        // Task storage is sized by the port, never guessed here.
        // SAFETY: documented pure probes, callable before any task exists.
        let (size, align) = unsafe {
            (
                nros_platform_task_storage_size(),
                nros_platform_task_storage_align(),
            )
        };
        let Ok(layout) = core::alloc::Layout::from_size_align(size.max(1), align.max(1)) else {
            return -7; // INVALID
        };
        // SAFETY: non-zero size.
        let storage = unsafe { alloc::alloc::alloc(layout) };
        if storage.is_null() {
            return -6; // NOMEM
        }

        let mut attr = TaskAttr {
            name: name_buf.as_ptr() as *const c_char,
            stack_bytes,
            stack_mem: core::ptr::null_mut(),
            // `i32::MIN` is `NROS_PLATFORM_PRIORITY_INHERIT`.
            priority: match priority {
                Some(p) => raw(p),
                None => i32::MIN,
            },
            core: -1,
            flags: DETACHED,
        };
        // SAFETY: `storage` is the size/alignment the port asked for; `attr`
        // and `name_buf` outlive the call (the port copies what it keeps);
        // `entry`/`arg` are the caller's contract.
        let rc = unsafe {
            nros_platform_task_init(
                storage as *mut c_void,
                (&raw mut attr) as *mut c_void,
                entry,
                arg,
            )
        };
        if rc != 0 {
            // SAFETY: no task took the storage.
            unsafe { alloc::alloc::dealloc(storage, layout) };
        }
        // The task is DETACHED and spins forever, so its storage is
        // deliberately leaked on success — there is no point at which freeing
        // it would be correct.
        rc as i32
    }
}

/// Console line printer.
///
/// Shadows `std::println!` for the rest of this crate, with the same surface
/// and the same bytes on the wire, so no call site below changed when the crate
/// left `std`. The three `no_std` sibling boards
/// (`nros-board-mps2-an385{,-freertos}`, `nros-board-threadx-qemu-riscv64`)
/// each define this same macro over their own console primitive; NuttX's
/// primitive is `write(2)`.
///
/// Unbuffered by construction: one line, one syscall. That retires the ~25
/// explicit `stdout().flush()` calls the std path needed — with `LineWriter`
/// gone there is no userspace buffer left to strand a diagnostic in, which is
/// the failure mode issue 0572 was chasing.
#[macro_export]
macro_rules! nros_nuttx_println {
    () => { $crate::sys::print_line(format_args!("")) };
    ($($arg:tt)*) => { $crate::sys::print_line(format_args!($($arg)*)) };
}

/// Crate-local spelling, so no call site below had to change.
///
/// Unused off-target: every caller sits behind the `target_os = "nuttx"` gate,
/// which a host build (e.g. `nros sync`'s source-metadata probe) does not
/// satisfy. (That gate read `any(feature = "reference-qemu", target_os =
/// "nuttx")` until the feature was removed; nothing enabled it, so the
/// disjunct was already dead.)
#[allow(unused_macros)]
macro_rules! println {
    ($($arg:tt)*) => { $crate::nros_nuttx_println!($($arg)*) };
}

// Phase 313 W-nuttx (#0243) — the legacy ~~`nros_board_common::board_init`~~ path is
// RETIRED for the NuttX family: the generic ~~`run_generic<B>`~~ shim, the
// `nros_board_common::BoardInit` re-export it consumed, and the (since removed) `reference-qemu`
// scaffolding re-export of the per-board free `run` are all gone. The live entries
// are the `nros_platform`-shaped `run_entry` / `run_sched_tasks` below (consumed by
// `nros::main!` via each board's `impl nros_platform::BoardEntry`).

/// `BoardEntry`-shaped NuttX entry point.
///
/// Mirrors the [`nros_platform::BoardEntry::run`] signature so the
/// codegen-emitted Entry pkg `main.rs` can call into the NuttX family
/// driver without owning a [`Config`]:
///
/// ```ignore
/// use nros_board_nuttx::run_entry;
/// use nros_board_nuttx_qemu::NuttxQemu;
///
/// fn main() -> Result<(), MyError> {
///     run_entry::<NuttxQemu, _, _>(|runtime| {
///         // codegen-emitted
///         run_plan(runtime)
///     })
/// }
/// ```
///
/// ## Lifecycle
///
/// 1. [`nros_platform::BoardInit::init_hardware`] (no-arg variant from
///    the `nros_platform` trait family — distinct from the legacy
///    [`nros_board_common::BoardInit::init_hardware`] which takes a
///    `&Config`). Per-board overlay state, if any, lives inside `B`'s
///    impl block.
/// 2. 5-second NuttX virtio-net warm-up — kernel `NETINIT_*` runs
///    synchronously before `main`, but link-up isn't atomic;
///    `connect_timeout` doesn't observe a partially-up interface.
///    Same magic number `run` uses.
/// 3. Flush stdout (NuttX line-buffers around `write(2)`).
/// 4. Build a [`nros_platform::RuntimeCtx`]. Today this is the
///    [`nros_platform::RuntimeCtx::with_runtime`] placeholder; the codegen
///    road populates `params` / `remaps` from the launch overlay, projected
///    into the generated entry at BUILD time. A board image reads no argv:
///    the `--ros-args` parse (`nros::init_with_args`) serves a HOSTED `main`
///    that builds its own `Context`, which this entry does not.
/// 5. Invoke `setup(&mut runtime)` and **return its result**.
///
/// ## Why this does not diverge
///
/// Sibling family drivers each diverge into `BoardExit::exit_*`:
///
/// - `nros-board-linux` calls `std::process::exit(0|1)` —
///   libstd's runtime hands the integer to `_exit(2)`.
/// - `nros-board-freertos` traps in an infinite loop — the FreeRTOS
///   scheduler never permits `main` to return.
/// - `nros-board-threadx` traps similarly — `tx_kernel_enter` never
///   returns.
///
/// NuttX is the carve-out: the shell's task-dispatch loop spawns the
/// application via `task_create` (or `nsh` builtin dispatch) and
/// reclaims the task when its entry returns, exactly like a normal
/// POSIX `main`. Returning the [`Result`] (rather than collapsing to
/// `!` via `exit`) keeps the application status observable to a
/// hosted test harness that wants to drive `run_entry` without
/// killing the test process.
///
/// Production NuttX targets typically pair `run_entry` with the
/// usual `fn main() -> Result<…>` shape; the libstd runtime's
/// `lang_start` then maps `Ok(())` → exit-status-0 and `Err(_)` →
/// exit-status-1 on return, so the user observes the same exit
/// semantics as the diverging siblings.
///
/// ## SDK availability
///
/// Compiled only when `std` is reachable — gated on the same
/// `target_os = "nuttx"` predicate as `run`, so a bare
/// `cargo check` without a NuttX target skips this body. The `run_entry`
/// symbol therefore only exists in builds that can actually call it.
/// Route panics to STDOUT, on both entry paths.
///
/// A panic on this guest is INVISIBLE otherwise: Rust prints the message and
/// location to stderr, and stderr does not reach the NuttX serial console here
/// — the same finding that hid every `eprintln!` diagnostic on this board. Its
/// own comment said "a boot sched task that panics after spawning its siblings
/// would look exactly like one that silently stopped scheduling", and it was
/// then installed on ONE of the two entry paths: `run_sched_tasks` — the
/// multi-sched-task path, the only one that HAS siblings to spawn — never
/// called it.
///
/// ## A hook became a handler
///
/// This was `std::panic::set_hook`, installed at the top of each entry. A
/// `no_std` image has no panic RUNTIME to hook, so the same job is now a
/// `#[panic_handler]`: it runs for every panic in the image without an entry
/// having to remember to install it, which structurally retires that class of
/// bug (an entry path that forgot the call). It also cannot be displaced by a
/// later `set_hook`, so a user crate cannot silently take these diagnostics
/// away.
///
/// The message text is deliberately byte-identical to the hook's
/// (`nros: PANIC <info>`) — the e2e harness greps for it.
///
/// Diverging is now the handler's job rather than the runtime's. The target
/// spec already says `panic-strategy: abort` (and the profiles set
/// `panic = "abort"`), so nothing unwinds past here either way; `exit(1)` keeps
/// the status a NuttX shell observes identical to what libstd produced when its
/// abort path ran.
///
/// ## Why gated
///
/// Exactly one `#[panic_handler]` may exist per image, and `nros-c` supplies
/// one for `no_std` C/C++ images (its own gate: `global-allocator`, not `std`,
/// not `panic-halt`). Both crates are linked into a C/C++ NuttX image, so the
/// two would be a duplicate-lang-item link error. Those images therefore take
/// this crate with `default-features = false` and let `nros-c` own the image
/// runtime; a pure-Rust image links no `nros-c` and takes this handler. See the
/// `image-runtime` feature in `Cargo.toml` for why the handler and the
/// allocator share one flag.
/// The board's fatal behaviour, as a STRONG `nros_platform_panic`, overriding
/// the weak default in `nros-platform-posix` (stderr + `abort()`). `exit(1)`
/// rather than `abort()` is the point: a NuttX shell sees the status libstd's
/// abort path produced, which is what the e2e harness expects.
///
/// The rendered line stays byte-identical — `nros: PANIC <info>` — because the
/// harness greps for it.
#[cfg(all(target_os = "nuttx", feature = "image-runtime"))]
#[unsafe(no_mangle)]
pub extern "C" fn nros_platform_panic(msg: *const u8, len: usize) -> ! {
    let text = if msg.is_null() || len == 0 {
        ""
    } else {
        // SAFETY: the ABI contract is `len` readable bytes at `msg`.
        core::str::from_utf8(unsafe { core::slice::from_raw_parts(msg, len) })
            .unwrap_or("<non-utf8>")
    };
    println!("nros: PANIC {text}");
    sys::exit_process(1)
}

// phase-366 W5.d — the `#[panic_handler]` that lived here is GONE.
//
// A library must not claim a singleton of the final artifact (RFC-0077). The
// BEHAVIOUR stays, above, as this board's strong `nros_platform_panic`; the lang
// item belongs to the image, which writes `nros::panic_to_platform!()` in its
// entry (or its own handler).
//
// This also retires the doc-comment rule that used to live here — "C/C++ images
// take this crate with `default-features = false` and let `nros-c` own the image
// runtime; a pure-Rust image links no `nros-c` and takes this handler". That was
// a composition rule in PROSE, correct only if every consumer knew which shape
// of image it was building. Nothing checked it. Now nobody has to know: the
// image says what it wants, once.

// phase-359 W7 — `run_entry` carries the same gate as `run_sched_tasks` and as every
// helper both of them call (`install_stdout_logger`, `nuttx_level_trampoline`,
// `nuttx_spin_sched_task_forever`, `NUTTX_SCHED_TASK_STACK_DEFAULT_BYTES`).
//
// It did not before, and the reason is issue 0579's class again: the gate ONE
// line above this fn belonged to ~~`install_stdout_panic_hook`~~, which sat between
// the two, so `run_entry` looked gated in context while being ungated in fact.
// Nothing noticed because a host build still had `std`, so the ungated body
// compiled; with the family on `no_std` it stops compiling off-target and its
// gated helpers vanish out from under it. The host build that surfaced this is
// `nros sync`'s source-metadata probe, which builds these leaves for the host.
#[cfg(target_os = "nuttx")]
pub fn run_entry<B, F, E>(
    boot_config: Option<&'static nros_platform::BakedBootConfig>,
    locator: &'static str,
    domain_id: u32,
    setup: F,
) -> Result<(), E>
where
    B: nros_platform::BoardInit,
    F: FnOnce(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E>,
    E: core::fmt::Debug,
{
    // issue 0708 — publish the nros_log sink list at the boot funnel.
    //
    // The board also installs a `log`-crate logger below, and that is a
    // DIFFERENT facade: an `log_error!` raised inside a LIBRARY (the zenoh
    // session-pool diagnostic of issue 0589, for one) dispatches through
    // nros_log, which drops every record until a sink list is published.
    // Measured before the fix: the threadx-linux logging fixture with its own
    // `init` removed booted fully and emitted 0 of 6 records.
    //
    // At the FUNNEL, not next to `install_uart_logger`/`install_stdout_logger`:
    // those live in inner helpers, and a first attempt that patched them left
    // `run_bare` — the funnel the fixture actually boots through — still
    // silent. Idempotent, so nesting funnels may each call it.
    ::nros_platform_cffi::log::init_default();
    <B as nros_platform::BoardInit>::init_hardware();

    // NuttX virtio-net needs a brief warm-up after kernel
    // `NETINIT_*` before `connect()` succeeds. Magic number matches
    // `run`; future work could probe link state
    // via `SIOCGIFFLAGS` instead.
    sys::sleep_secs(5);

    // Phase 212.N.7 step-3.5 — open the executor + wrap it in an
    // `ExecutorNodeRuntime` so the codegen-emitted `run_plan(runtime)`
    // body can register components against a live RMW session.
    //
    // Locator/domain are the BOARD's connect facts, handed in by the board
    // overlay (`nros-board-nuttx-qemu`): its `[board.net]` default, under a
    // build-time `NROS_ENTRY_LOCATOR` / `NROS_ENTRY_DOMAIN_ID`, under the image's own
    // `system.toml` (`DeployOverlay`, through `ApplyOverlay::apply_overlay` —
    // the merge every other embedded board already makes). Over all of them,
    // the NuttX task's environment (RFC-0140 Decision 9, `resolve_boot`): a
    // variable in it wins (NSH's `set` before starting an app it launches);
    // unset, the baked value stands (`from_env()` alone would fall back to
    // loopback and never leave the guest).
    //
    // Issue 1836 — this used to read the `NROS_LOCATOR` bake HERE and
    // nothing else, so the image's `[image.<id>] locator` reached the board
    // and was dropped. Phase-484 W4e then retired the fixture rows' env copy
    // on the strength of "every board applies the image's locator", and every
    // NuttX Rust image dialled the EMPTY locator: zenoh-pico scouted, found
    // nothing, and `Executor::open` reported `ConnectionFailed` without a
    // packet on the wire.
    // Issue 0098 / RFC-0045 — the node name comes from the baked boot config
    // `run_with_deploy` supplies; `"nros_app"` when called from `run`
    // (boot_config = None) or when the bake carries no name. It applies on
    // BOTH locator arms (W4d fix) — before that it was inside the match and a
    // guest with no baked locator lost its launch-declared name.
    // Issue 1434 — ONE spelling of the board rung, the same
    // `BootConfig::over_board_defaults` the other five embedded boards reach.
    //
    // This site did NOT say `namespace: None` — it built an `ExecutorConfig`
    // with the BUILDER and pulled exactly one field, `node_name`, out of the
    // bake. So it is the same defect wearing a different spelling, which is
    // why the issue's grep for `namespace: None` found six sites and not
    // eight, and why folding it into the shared function matters more than
    // adding a `.namespace(...)` call here would.
    //
    // Two things follow from the fold, both deliberate:
    //   * `rmw` now reaches the resolver from the bake, as it already did on
    //     every other board (issue 1050 defect (3) missed this spelling for
    //     the same reason 1434 did).
    //   * an out-of-range baked `NROS_ENTRY_DOMAIN_ID` is now a loud resolver error
    //     instead of a domain the DDS layer rejects later — `resolve` applies
    //     `DOMAIN_ID_MAX` for every caller, and this one was outside it.
    //
    // phase-359 W7 — the no-baked-locator arm is `""`, not `from_env()`:
    // `from_env` is std-only, this guest has NO populated environment (which
    // is why the locator is baked at all), and issue 0330 defines an unset
    // locator as EMPTY, which the backend then defaults.
    let baked = boot_config
        .map(::nros::BootConfig::from_baked)
        .unwrap_or_default();
    let exec_cfg = resolve_boot(baked.over_board_defaults(locator, domain_id, "nros_app"));

    // Explicitly register the zenoh RMW backend before opening the executor.
    // The unified-RMW `nros_rmw_register_backend!` macro is a no-op on NuttX
    // (linkme has no NuttX support) and the flat image does not run the
    // auto-register `.init_array` path, so without this the CFFI vtable has
    // no transport and `Executor::open` fails with `Transport(ConnectionFailed)`.
    #[cfg(feature = "rmw-zenoh")]
    if let Err(err) = ::nros_rmw_zenoh::register() {
        println!("nros: zenoh RMW backend register failed: {:?}", err);
    }

    let executor = match ::nros::Executor::open(&exec_cfg) {
        Ok(e) => e,
        Err(err) => {
            println!("Executor::open failed: {:?}", err);
            sys::exit_process(1);
        }
    };
    // #132 — install a stdout `log::Log` sink so the chatter examples'
    // `log::info!("Publishing:" / "I heard:")` reach the console. The facade is
    // otherwise dark on NuttX, so pub/sub delivery was invisible to the e2e
    // harness even when it worked. Idempotent + before the readiness marker.
    install_stdout_logger();

    // #132 — stable boot-readiness marker. A subscriber-only entry
    // (`listener-entry`) prints nothing until it receives, so the rtos_e2e
    // harness had no line to gate "session up, node registered" on (the C
    // examples' "Waiting for messages" is C-only). Emit one after the session
    // opens and before spin — greppable. The pattern is a test contract.
    println!("nros entry ready");

    let mut crt = ::nros::node_runtime::ExecutorNodeRuntime::from_executor(executor);
    // phase-436 — the single-executor entry parks like the sched task runners do.
    install_park(&mut crt);
    let mut runtime = nros_platform::RuntimeCtx::with_runtime(&mut crt);
    let setup_result = setup(&mut runtime);

    if let Err(ref e) = setup_result {
        println!("Application error: {:?}", e);
        return setup_result;
    }

    // Phase 212.N.7 step-3.5 — embedded RTOS spin loop. NuttX is a
    // shell-dispatched POSIX-style hosted env: returning would have
    // the shell reclaim the task, so the application would stop
    // dispatching component callbacks. Spin forever like the FreeRTOS
    // / ThreadX siblings; the user terminates via signal or shell.
    loop {
        let budget_ms = nros_platform::NodeDispatchRuntime::entry_spin_budget_ms(&crt);
        if let Err(err) = nros_platform::NodeDispatchRuntime::spin_once(&mut crt, budget_ms) {
            println!("spin_once error: {:?}", err);
            sys::exit_process(1);
        }
    }
}

/// The boot config of both funnels: the board and image rungs above, under
/// the NuttX task's environment (RFC-0140 Decision 9), read through the same
/// reader and ladder as a Linux image (`nros::env::resolve_hosted`): a
/// `ROS_DOMAIN_ID` in it (NSH's `set`, for an app NSH starts) picks the domain,
/// and the boot line says which rung answered.
#[cfg(target_os = "nuttx")]
fn resolve_boot<'a>(baked: ::nros::BootConfig<'a>) -> ::nros::ExecutorConfig<'a> {
    ::nros::env::resolve_hosted(baked)
}

// phase-296 W5.9 — NuttX kernel sporadic server, self-applied on the
// CALLING thread. Defined in the board seam C file (`nuttx_run_sched_tasks.c`,
// compiled by the board crate's build.rs) so `struct sched_param`'s
// config-gated sporadic fields are laid out per THIS kernel's config (the
// #131 layout-mirror trap avoided). Returns 1 when the kernel accepted
// SCHED_SPORADIC, 0 otherwise (no CONFIG_SCHED_SPORADIC / no policy
// declared / kernel rejection — the C side logs the marker or the loud
// fallback; the executor's cooperative Sporadic SchedContext remains the
// enforcement either way).
// The boot thread census, printed once every level is up (defined beside
// the runner in `nuttx_run_sched_tasks.c`).
#[cfg(target_os = "nuttx")]
unsafe extern "C" {
    fn nros_board_nuttx_report_task_census();
}

#[cfg(target_os = "nuttx")]
unsafe extern "C" {
    fn nros_nuttx_apply_current_sporadic(
        name: *const core::ffi::c_char,
        sched_task_class: *const core::ffi::c_char,
        budget_us: u64,
        period_us: u64,
        priority: i64,
    ) -> i32;
}

// phase-296 W5.11 — NuttX SMP core affinity (the placement dim), self-applied
// on the CALLING thread. Defined in the board seam C file (`nuttx_run_sched_tasks.c`)
// so `cpu_set_t` / `pthread_setaffinity_np` lay out per THIS kernel's config
// (config-gated on CONFIG_SMP — the #131 layout trap avoided; Rust never
// mirrors the set). Returns 1 when the kernel accepted the pin, 0 otherwise
// (unpinned sched task / no CONFIG_SMP / rejection — the C side logs the accept
// marker or the loud fallback note). The ABI carried `core_plus1` since W2 but
// had NO consumer before this — a declared `core` was silently dropped.
#[cfg(target_os = "nuttx")]
unsafe extern "C" {
    fn nros_nuttx_apply_current_affinity(name: *const core::ffi::c_char, core_plus1: u32) -> i32;
}

// phase-302 W3 (issue 0263) — the C shim that adopts the sched task's declared
// SCHED_FIFO priority on the calling thread (nuttx_run_sched_tasks.c, shared with
// the C arm's create-time path). std's Builder has no priority attr, so the
// Rust arm self-applies at sched task entry — without this a non-sporadic sched task ran
// at the parent's priority (invisible until contention).
//
// issue 1309 / phase-451 W4 — target-gated to match its SIBLING twelve lines
// up (`nros_nuttx_apply_current_affinity`). Both are defined in the same
// NuttX-only board seam, `nuttx_run_sched_tasks.c`, and both have only
// `cfg(target_os = "nuttx")` callers; one carried the gate and one did not.
// Nothing had noticed, because until this crate became a workspace member no
// lane compiled the file for the host, where the asymmetry is visible.
#[cfg(target_os = "nuttx")]
unsafe extern "C" {
    fn nros_nuttx_apply_current_priority(name: *const core::ffi::c_char, priority: u32) -> i32;
}

// phase-436 C2 — the POSIX port's microsecond park (`sem_clockwait` on an
// absolute CLOCK_MONOTONIC deadline) and its granularity, which is the
// monotonic clock's resolution: 1 us on a Linux host with hrtimers, one tick
// (CONFIG_USEC_PER_TICK) on NuttX, which compiles the same POSIX source. Without
// it every park here is floored at the `wake_wait_ms` ABI's millisecond.
//
// `//` not `///`: rustdoc documents nothing on an extern block. Gated like
// the sched task runners that call it.
#[cfg(target_os = "nuttx")]
unsafe extern "C" {
    fn nros_platform_wake_park_until_us(w: *mut core::ffi::c_void, deadline_us: u64) -> i8;
    fn nros_platform_wake_park_granularity_us() -> u64;
}

/// Install the park on `crt`'s executor. Advisory: a build with no wake object
/// keeps the path it had.
#[cfg(target_os = "nuttx")]
fn install_park(crt: &mut ::nros::node_runtime::ExecutorNodeRuntime) {
    let granularity = unsafe { nros_platform_wake_park_granularity_us() };
    let _ = ::nros::port_park::install_port_park(
        crt.executor_mut(),
        nros_platform_wake_park_until_us,
        granularity,
    );
}

/// Adopt the sched task's declared priority on the current thread (no-op
/// off-target and when the sched task declares none). Name crosses the FFI as a
/// NUL-terminated stack copy, mirroring [`apply_sched_task_affinity`].
#[cfg(target_os = "nuttx")]
fn apply_sched_task_priority(sched_task: &nros_platform::SchedTaskSpec<'_>) {
    if sched_task.priority <= 0 {
        return;
    }
    let mut name_buf = [0u8; 64];
    let n = sched_task.name.len().min(63);
    name_buf[..n].copy_from_slice(&sched_task.name.as_bytes()[..n]);
    unsafe {
        nros_nuttx_apply_current_priority(
            name_buf.as_ptr() as *const core::ffi::c_char,
            sched_task.priority as u32,
        );
    }
}

// Issue 0246.
/// Default per-sched-task pthread stack for spawned Rust sched tasks:
/// [`nros_board_common::NUTTX_SCHED_TASK_STACK_DEFAULT_BYTES`], the one value the
/// board's build also states to the stack-floor check.
#[cfg(target_os = "nuttx")]
const NUTTX_SCHED_TASK_STACK_DEFAULT_BYTES: usize =
    nros_board_common::NUTTX_SCHED_TASK_STACK_DEFAULT_BYTES;

/// Self-apply the sched task's kernel sporadic policy (no-op off-target and when
/// the sched task declares no budget/period). Name/class cross the FFI as
/// NUL-terminated stack copies (SchedTaskSpec strings are `&str`, not C strings).
/// `true` when the kernel accepted `SCHED_SPORADIC`: the kernel then enforces
/// the level's budget, and the executor must not enforce it again (issue
/// 2018, [`apply_level_policy`]).
#[cfg(target_os = "nuttx")]
fn apply_sched_task_sporadic(sched_task: &nros_platform::SchedTaskSpec<'_>) -> bool {
    let (Some(class), Some(budget), Some(period)) =
        (sched_task.class, sched_task.budget_us, sched_task.period_us)
    else {
        return false;
    };
    let mut name_buf = [0u8; 64];
    let n = sched_task.name.len().min(63);
    name_buf[..n].copy_from_slice(&sched_task.name.as_bytes()[..n]);
    let mut class_buf = [0u8; 32];
    let c = class.len().min(31);
    class_buf[..c].copy_from_slice(&class.as_bytes()[..c]);
    unsafe {
        nros_nuttx_apply_current_sporadic(
            name_buf.as_ptr() as *const core::ffi::c_char,
            class_buf.as_ptr() as *const core::ffi::c_char,
            budget,
            period,
            sched_task.priority,
        ) == 1
    }
}

/// Issue 2018 (RFC-0108 As-built) -- the level's own sched context, lowered
/// from its sched task's policy, so what its setup registers is charged to it and
/// not to the executor's default context, which every level shares. With
/// `kernel` (the kernel accepted `SCHED_SPORADIC` for this level's thread,
/// with the same budget and period) the executor does not enforce the budget
/// a second time; without it the executor's cooperative budget is the
/// enforcement. One enforcer per level. Call on the level's runtime, after the
/// level opened and before its setup.
#[cfg(target_os = "nuttx")]
fn apply_level_policy(
    crt: &mut ::nros::node_runtime::ExecutorNodeRuntime,
    sched_task: &nros_platform::SchedTaskSpec<'_>,
    budget: bool,
    kernel: bool,
) {
    let (period_us, budget_us) = if budget {
        (sched_task.period_us, sched_task.budget_us)
    } else {
        (None, None)
    };
    let sc = crt.apply_level_sched_policy(
        sched_task.class,
        period_us,
        budget_us,
        sched_task.deadline_us,
        sched_task.deadline_policy,
        kernel,
    );
    if let (Some(_), Some(b), Some(p)) = (sc, budget_us, period_us) {
        println!(
            "nros: level budget sched_task=`{}` {}us/{}us enforced by the {}",
            sched_task.name,
            b,
            p,
            if kernel { "KERNEL" } else { "EXECUTOR" }
        );
    }
}

/// phase-296 W5.11 — self-apply the sched task's SMP core pin (no-op off-target and
/// when the sched task declares no `core`). The `core + 1` encoding (0 = unpinned)
/// matches the C emit. Name crosses the FFI as a NUL-terminated stack copy.
/// Safe on the session-owning boot sched task too: a core pin does not budget-cap the
/// thread, so (unlike the sporadic server, #246) it never starves the shared
/// session flush.
#[cfg(target_os = "nuttx")]
fn apply_sched_task_affinity(sched_task: &nros_platform::SchedTaskSpec<'_>) {
    let Some(core) = sched_task.core else {
        return;
    };
    let mut name_buf = [0u8; 64];
    let n = sched_task.name.len().min(63);
    name_buf[..n].copy_from_slice(&sched_task.name.as_bytes()[..n]);
    unsafe {
        nros_nuttx_apply_current_affinity(
            name_buf.as_ptr() as *const core::ffi::c_char,
            core.saturating_add(1),
        );
    }
}

// issue 0579 / phase-358 W4 — this doc block and the `#[cfg]` below it were
// STRANDED ~150 lines above, before the `apply_sched_task_*` extern blocks that got
// inserted between them and this fn. Attributes bind to the NEXT item, so the
// cfg was guarding an `unsafe extern "C"` block and `run_sched_tasks` — which uses
// `println!` and threads — was compiled UNCONDITIONALLY. It has not bitten
// because this crate is workspace-excluded and only ever built for NuttX. The
// rustdoc `unused doc comment` error on those extern blocks was the symptom.
/// Per-sched-task multi-task NuttX entry.
///
/// The multi-sched-task sibling of [`run_entry`]: opens the ONE RMW session,
/// then runs each [`nros_platform::SchedTaskSpec`] as one LEVEL over the core's
/// ONE executor ([`nros::levels::LevelCore`]): the boot sched task owns the
/// session and runs on this task, every other sched task is a detached worker
/// pthread over the same executor (`sys::spawn_sched_task`), started once the
/// level before it has set up. NuttX's zenoh-pico build sets
/// `Z_FEATURE_MULTI_THREAD = 1` (`platforms/nuttx/nros-platform.toml`
/// `[platform.nuttx]`).
///
/// ## Ordering (the interest-handshake race)
///
/// zenoh-pico entity declares carry an interest handshake; two threads that
/// declare concurrently race it, and the losing publisher's write filter can
/// stay closed (every put silently dropped). To avoid it we run the **boot
/// sched task's `setup` FIRST on the boot task** (its declares finish before any
/// other sched task starts), THEN spawn the remaining sched tasks. A spawned sched task's `setup`
/// overlaps only the boot sched task's *spin* (keepalives / data, not declares) — the
/// two-sched-task demo is therefore race-free. (For the single-sched-task deploy the
/// byte-identical [`run_entry`] path is used instead.)
///
/// `setup` is `Fn` (invoked once per sched task) + `Sync` (spawned sched tasks share
/// `&setup`); it must register entities only — this fn owns each sched task's
/// `active_groups` filter + the spin loop. Blocks forever (the boot sched task's spin
/// never returns); returns only if the boot sched task's `setup` fails before spin.
#[cfg(target_os = "nuttx")]
pub fn run_sched_tasks<B, F, E>(
    boot_config: Option<&'static nros_platform::BakedBootConfig>,
    locator: &'static str,
    domain_id: u32,
    sched_tasks: &[nros_platform::SchedTaskSpec<'_>],
    sched_task_backing: &'static mut [::nros::SchedTaskExecutorBackingSlot],
    setup: F,
) -> Result<(), E>
where
    B: nros_platform::BoardInit,
    F: Fn(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E> + Sync,
    E: core::fmt::Debug,
{
    // issue 0708 — publish the nros_log sink list at the boot funnel.
    //
    // The board also installs a `log`-crate logger below, and that is a
    // DIFFERENT facade: an `log_error!` raised inside a LIBRARY (the zenoh
    // session-pool diagnostic of issue 0589, for one) dispatches through
    // nros_log, which drops every record until a sink list is published.
    // Measured before the fix: the threadx-linux logging fixture with its own
    // `init` removed booted fully and emitted 0 of 6 records.
    //
    // At the FUNNEL, not next to `install_uart_logger`/`install_stdout_logger`:
    // those live in inner helpers, and a first attempt that patched them left
    // `run_bare` — the funnel the fixture actually boots through — still
    // silent. Idempotent, so nesting funnels may each call it.
    ::nros_platform_cffi::log::init_default();

    <B as nros_platform::BoardInit>::init_hardware();

    // NuttX virtio-net warm-up — same magic number + rationale as `run_entry`.
    sys::sleep_secs(5);

    if sched_tasks.is_empty() {
        println!("nros: run_sched_tasks called with no sched tasks — nothing to run");
        sys::exit_process(1);
    }
    // issue 1571 — the one refusal, before the session opens: every spawned
    // sched task needs a slot of the entry's `.bss` backing.
    if let Err(short) =
        ::nros::check_sched_task_executor_backing(sched_tasks.len(), sched_task_backing)
    {
        println!("nros: {}", short);
        sys::exit_process(1);
    }

    // Locator / domain from the board overlay, node name from the bake —
    // identical to `run_entry`; see there (issue 1836).
    // Issue 1434 — the same board rung as `run_entry`, through the same
    // `BootConfig::over_board_defaults`. See there for why this spelling was
    // invisible to the issue's `namespace: None` grep, and for the two things
    // the fold changes (`rmw` from the bake, a loud out-of-range domain).
    let baked = boot_config
        .map(::nros::BootConfig::from_baked)
        .unwrap_or_default();
    let exec_cfg = resolve_boot(baked.over_board_defaults(locator, domain_id, "nros_app"));

    // NuttX has no linkme / `.init_array` auto-register, so the backend register
    // is explicit (mirrors `run_entry`).
    #[cfg(feature = "rmw-zenoh")]
    if let Err(err) = ::nros_rmw_zenoh::register() {
        println!("nros: zenoh RMW backend register failed: {:?}", err);
    }

    // The boot task opens the one session and owns it for the program's life
    // (the boot sched task's spin loop never returns).
    let boot_exec = match ::nros::Executor::open(&exec_cfg) {
        Ok(e) => e,
        Err(err) => {
            println!(
                "nros: Executor::open failed ({:?}); multi-sched-task entry needs a live session \
                 — aborting.",
                err
            );
            sys::exit_process(1);
        }
    };
    install_stdout_logger();
    // Boot-readiness marker (same contract as `run_entry`) + a multi-sched-task marker
    // an E2E can gate on ("this image entered the per-sched-task run with a live
    // session"); the single-sched-task `run_entry` never prints the latter.
    println!("nros entry ready");
    println!(
        "nros: multi-sched-task run — {} sched task(s) over one session",
        sched_tasks.len()
    );

    let mut boot_crt = ::nros::node_runtime::ExecutorNodeRuntime::from_executor(boot_exec);

    // issue 0144 — boot-sched-task declares FIRST, before spawning any other sched task.
    //
    // issue 0636 — the boot sched task is CHOSEN, not `sched_tasks[0]`. This board runs a
    // uniprocessor guest under SCHED_FIFO, and `resolve_sched_tasks` orders by raw
    // number descending without inverting per kernel, so `sched_tasks[0]` was the
    // MOST urgent sched task here. An owner that outranks its peers and then spins
    // starves them — measured at 1 of 5 runs before a spawned sched task reached its
    // first statement at all — and `sched_yield` cannot rescue it, because
    // under FIFO a yield rotates the caller within its OWN priority queue and
    // never lets a lower-priority thread run. `boot_sched_task_index` picks the sched task
    // that outranks nothing.
    let boot_index = nros_platform::boot_sched_task_index(
        sched_tasks,
        nros_platform::PriorityDirection::BiggerIsMoreUrgent,
    );
    let boot_sched_task = &sched_tasks[boot_index];
    // issue 0572 — say WHICH sched task is the session-owning boot sched task, and with what.
    // The boot sched task is the one that prints no priority marker (it keeps the
    // inherited FIFO priority by design), so the console showed the spawned
    // sched tasks only and the reader could not tell whether sched_tasks[0] was the sched task
    // they meant, nor whether its knobs survived the bake. On STDOUT with the
    // rest: this guest's stderr does not reach the serial console.
    println!(
        "nros: boot sched task `{}` (session owner) — groups {:?}, class {:?}, \
         budget {:?} us, period {:?} us, spin {} us, priority {}",
        boot_sched_task.name,
        boot_sched_task.groups,
        boot_sched_task.class,
        boot_sched_task.budget_us,
        boot_sched_task.period_us,
        boot_sched_task.spin_period_us,
        // issue 0579 — the EFFECTIVE priority, so "accepted and dropped" is
        // visible from the console instead of needing a crash dump's sched task
        // table to notice. `0` means the sched task declared none and the thread
        // keeps whatever the init task was started with.
        boot_sched_task.priority
    );
    // issue 1172 — `Err` means the filter did not fit, and
    // `set_active_groups` has already cleared it and left filtering ON,
    // so this sched task registers NOTHING rather than registering on a
    // quietly narrower set. Nothing here can return an error (the sched task
    // runner is `-> ()`), so the fail-closed state IS the report.
    let _ = boot_crt
        .executor_mut()
        .set_active_groups(boot_sched_task.groups);
    install_park(&mut boot_crt);
    // W5.4 — shared sched task→SchedContext lowering (Sporadic / EDF / TT). BUT the
    // boot sched task is the SESSION OWNER: `apply_sched_task_sched_policy` installs the
    // lowered context as the executor's *default* SchedContext, which gates
    // EVERY dispatch on this executor — including the spin loop that flushes
    // the one shared zenoh-pico session for all sched tasks. A budget/sporadic policy
    // there caps the session flush and starves delivery (issue 0246: the
    // high/ctrl publisher delivered exactly ONE sample). Unlike the Rust
    // default-SC model, the C++ path binds the lowered context per HANDLE, so
    // its boot-sched-task flush stays Fifo — which is exactly why the C/C++ siblings
    // pass with the same model. Mirror that: the session-owning boot sched task keeps
    // the default Fifo SchedContext (drop its budget/period), so only the EDF
    // deadline dim — which does not gate throughput — can still lower here.
    let boot_is_budgeted = boot_sched_task.class == Some("real_time")
        && boot_sched_task.budget_us.is_some()
        && boot_sched_task.period_us.is_some();
    // Issue 2018 -- lowered onto the boot LEVEL's own context below (after
    // the level core seats it, before its setup), not onto the executor's
    // default, which every level on the core shares.
    // phase-296 W5.9 / issue 0246 — likewise DON'T self-apply the kernel
    // SCHED_SPORADIC server to the boot sched task here (nor below): it would drop
    // this session-owning thread to `sched_ss_low_priority` when its budget is
    // spent, stalling the shared flush. Spawn every sched task at the boot sched task's
    // normal FIFO priority; spawned NON-owner sched tasks self-apply the budget dim's
    // kernel + cooperative realization in `nuttx_level_trampoline`.
    // issue 2016 (RFC-0108 "As built in P10") — every sched task is one LEVEL over
    // the core's ONE executor (`nros::levels::LevelCore`), the shape the C
    // runner (`nros_board_nuttx_run_levels_in`) and the Zephyr and ThreadX
    // Rust runners have. The boot sched task stays the session owner and runs on
    // this task; every other sched task is a worker pthread over the same executor.
    // The entry's sched task executor backing (issue 1571) was checked against the
    // table above, but one executor serves every level: the slots go unused.
    let _ = sched_task_backing;
    if sched_tasks.len() > ::nros::MAX_LEVELS {
        println!(
            "nros: {} sched tasks is past the {} levels a core holds",
            sched_tasks.len(),
            ::nros::MAX_LEVELS
        );
        sys::exit_process(1);
    }
    let n = sched_tasks.len();
    // The executor's lock, before a second thread can reach it: the POSIX
    // port's recursive `PTHREAD_PRIO_INHERIT` mutex and `pthread_self`, so
    // each pass releases it around its callbacks and its park. One level
    // needs none. The mutex lives for the image's life.
    let mutex: *mut core::ffi::c_void = if n > 1 {
        // SAFETY: a pure size query of the linked port.
        let words = unsafe { nros_platform_mutex_rec_storage_size() }
            .div_ceil(8)
            .max(1);
        let m: &'static mut [u64] =
            alloc::boxed::Box::leak(alloc::vec![0u64; words].into_boxed_slice());
        let mp = m.as_mut_ptr() as *mut core::ffi::c_void;
        // SAFETY: `mp` is `words` writable words, leaked for the image.
        if unsafe { nros_platform_mutex_rec_init(mp) } != 0 {
            println!("nros: nuttx run_levels: the executor lock was not installed; refused");
            sys::exit_process(1);
        }
        mp
    } else {
        core::ptr::null_mut()
    };
    // SAFETY: no second thread exists yet; the mutex was initialised above
    // (or is unused with one level); `pthread_self` names the calling thread.
    let core = match unsafe {
        ::nros::levels::LevelCore::new(
            boot_crt,
            u8::try_from(n).unwrap_or(u8::MAX),
            nuttx_level_of(sched_tasks, boot_index),
            mutex,
            nros_platform_mutex_rec_lock,
            nros_platform_mutex_rec_unlock,
            nuttx_thread_id,
        )
    } {
        Ok(c) => c,
        Err(e) => {
            println!("nros: nuttx run_levels: the level runtime refused: {:?}", e);
            sys::exit_process(1);
        }
    };
    // issue 0144 — the boot level's declares FIRST, before any other level
    // starts. SAFETY: the runtime reference lives inside the closure only.
    let rc = unsafe {
        core.with_runtime(|crt| {
            // Issue 2018 -- the session-owning boot level is never budgeted
            // (#246, above): neither the kernel nor the executor throttles
            // it, and only its deadline lowers.
            apply_level_policy(crt, boot_sched_task, !boot_is_budgeted, false);
            let mut ctx = nros_platform::RuntimeCtx::with_runtime(crt);
            setup(&mut ctx)
        })
    };
    if let Err(e) = rc {
        // issue 0572 — STDOUT. This guest's stderr does not reach the serial
        // console, so a `stderr` diagnostic here is invisible.
        println!(
            "nros: boot sched task `{}` setup FAILED: {:?}",
            boot_sched_task.name, e
        );
        return Err(e);
    }

    // The other levels, CHAINED: this task starts the first, and each starts
    // the next once its own setup has returned (issue 0144), so no two setups
    // overlap on the shared session (issue 1733 needed a gate for that when
    // every sched task was spawned at once). Spawn order is table order without the
    // boot sched task.
    //
    // phase-359 W7 — what the spawned tasks borrow (`sched_tasks`, `setup`) lives
    // in this frame, and `run_sched_tasks` never returns (the boot level's spin
    // below is infinite), so every borrow outlives every task spawned from
    // it. That is the same invariant the C arm relies on; the `'static`
    // spellings below restate it for a raw pointer that cannot carry it.
    let order: &'static [usize] = alloc::boxed::Box::leak(
        (0..n)
            .filter(|&i| i != boot_index)
            .collect::<alloc::vec::Vec<_>>()
            .into_boxed_slice(),
    );
    // SAFETY: the never-returns invariant above.
    let all: &'static [nros_platform::SchedTaskSpec<'static>] = unsafe {
        core::slice::from_raw_parts(
            sched_tasks.as_ptr() as *const nros_platform::SchedTaskSpec<'static>,
            n,
        )
    };
    let setup = &setup as *const F;
    if !nuttx_spawn_level::<F, E>(core, all, order, 0, setup) {
        println!("nros: a level did not start: failing the boot");
        sys::exit_process(1);
    }
    println!("nros: multi-level run — {} level(s) over one executor", n);
    // phase-296 W5.9 / issue 0246 — the boot sched task is the SESSION OWNER: its
    // passes drive the one shared zenoh-pico session's TX flush for EVERY
    // level. A kernel SCHED_SPORADIC server would drop this thread to
    // `sched_ss_low_priority` the moment its budget is spent, stalling the
    // whole session's flush. So the session-owning boot sched task stays
    // SCHED_FIFO — it is NEVER budget-capped. The budget dim's kernel-Native
    // realization applies to the other levels, which self-apply it in
    // `nuttx_level_trampoline`.
    if boot_is_budgeted {
        println!(
            "nros: sched task `{}` declares a sporadic budget but is the session-owning \
             boot sched task — kept SCHED_FIFO (a kernel/cooperative budget cap would \
             stall the shared session flush; non-owner sched tasks realize the budget)",
            boot_sched_task.name
        );
    }
    // phase-296 W5.11 — placement dim: the boot sched task self-pins to its
    // declared `core` (a core pin, unlike the sporadic budget above, does not
    // cap CPU so it cannot starve the shared flush).
    apply_sched_task_affinity(boot_sched_task);
    // issue 0579 / issue 0636 — and adopts its declared PRIORITY here, after
    // it has started the first level and before it spins: before that it
    // starved against the transport tasks (4 of 8), and never applying it
    // leaves the marker RFC-0052 requires unset. A plain priority caps
    // nothing, unlike the sporadic server kept off this sched task above.
    apply_sched_task_priority(boot_sched_task);
    // SAFETY: this is the boot level's thread.
    // Issue 2967 -- the boot level's pass judges release jitter against a
    // grid: declare its period in microseconds; the entry budget bounds each
    // park.
    // SAFETY: on the boot level's own thread, after every level's setup.
    unsafe { core.set_boot_cadence_us(boot_sched_task.spin_period_us) };
    // SAFETY: as above.
    let budget = unsafe { core.entry_spin_budget() };
    nuttx_spin_sched_task_forever(boot_sched_task, budget, |t| unsafe {
        core.spin_boot_once(t)
    });
}

// issue 2016 — the POSIX port's recursive priority-inheriting mutex, the level
// runner's executor lock, and the thread identity it is keyed by.
#[cfg(target_os = "nuttx")]
unsafe extern "C" {
    fn nros_platform_mutex_rec_storage_size() -> usize;
    fn nros_platform_mutex_rec_init(m: *mut core::ffi::c_void) -> i8;
    fn nros_platform_mutex_rec_lock(m: *mut core::ffi::c_void) -> i8;
    fn nros_platform_mutex_rec_unlock(m: *mut core::ffi::c_void) -> i8;
    /// NuttX `pthread_t` is `pid_t`, an `int`.
    fn pthread_self() -> core::ffi::c_int;
}

/// The executor lock's thread identity: the calling thread's `pthread_t`.
#[cfg(target_os = "nuttx")]
unsafe extern "C" fn nuttx_thread_id() -> usize {
    // SAFETY: `pthread_self` takes nothing and never fails.
    unsafe { pthread_self() as usize }
}

/// The level of sched task `index`: its urgency order among `sched_tasks`, NuttX's
/// bigger-is-urgent (the rule `NROS_ENTRY_LEVEL_OF_<node>` is generated by).
#[cfg(target_os = "nuttx")]
fn nuttx_level_of(sched_tasks: &[nros_platform::SchedTaskSpec<'_>], index: usize) -> u8 {
    ::nros::sched_task_level_by(sched_tasks.len(), index, false, |i| sched_tasks[i].priority)
        .unwrap_or(0)
}

/// issue 2016 — what a spawned level task receives: the core, the table, the
/// spawn order and its own place in it, and the shared `setup`.
///
/// Raw pointer for `setup` because the value crosses a C `void *` into a
/// detached task; soundness rests on the never-returns invariant stated in
/// [`run_sched_tasks`].
#[cfg(target_os = "nuttx")]
struct LevelCtx<F, E> {
    core: ::nros::levels::LevelCore,
    all: &'static [nros_platform::SchedTaskSpec<'static>],
    order: &'static [usize],
    pos: usize,
    setup: *const F,
    _e: core::marker::PhantomData<fn() -> E>,
}

/// Start the level at `order[pos]` (nothing past the end): one detached
/// pthread at the sched task's priority, retried on a transient refusal (issue
/// #246). `false` when it could not be started.
#[cfg(target_os = "nuttx")]
fn nuttx_spawn_level<F, E>(
    core: ::nros::levels::LevelCore,
    all: &'static [nros_platform::SchedTaskSpec<'static>],
    order: &'static [usize],
    pos: usize,
    setup: *const F,
) -> bool
where
    F: Fn(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E>,
    E: core::fmt::Debug,
{
    let Some(&index) = order.get(pos) else {
        // The chain's end: every level is up, so the image's thread set is
        // complete. Print it for the priority plan (`task census`).
        unsafe { nros_board_nuttx_report_task_census() };
        return true;
    };
    let sched_task = &all[index];
    // issue 0572 — the spawned level's identity + groups.
    println!(
        "nros: spawning sched task `{}` — groups {:?}, class {:?}, spin {} us",
        sched_task.name, sched_task.groups, sched_task.class, sched_task.spin_period_us
    );
    // issue 0246 — a sched task spawned with no explicit stack requested the std
    // default (2 MiB), which `pthread_create` cannot satisfy from NuttX's
    // small kernel heap. Honour `stack_bytes`, else a 64 KiB default
    // (== NuttX's own `CONFIG_PTHREAD_STACK_DEFAULT`).
    let stack_bytes = if sched_task.stack_bytes > 0 {
        sched_task.stack_bytes
    } else {
        NUTTX_SCHED_TASK_STACK_DEFAULT_BYTES
    };
    let ctx = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(LevelCtx::<F, E> {
        core,
        all,
        order,
        pos,
        setup,
        _e: core::marker::PhantomData,
    }));
    // issue 0246 — NuttX `pthread_create` can fail TRANSIENTLY under
    // host/QEMU load. Retry a few times with a yield between attempts.
    const SPAWN_ATTEMPTS: u32 = 5;
    for attempt in 1..=SPAWN_ATTEMPTS {
        let rc = sys::spawn_sched_task(
            sched_task.name,
            stack_bytes,
            sched_task.priority,
            nuttx_level_trampoline::<F, E>,
            ctx as *mut core::ffi::c_void,
        );
        if rc == 0 {
            return true;
        }
        println!(
            "nros: spawn sched task `{}` attempt {}/{} failed (stack {} B, errno {})",
            sched_task.name, attempt, SPAWN_ATTEMPTS, stack_bytes, rc
        );
        sys::yield_now();
    }
    // SAFETY: every attempt failed, so no task received `ctx` and this is the
    // only live pointer to that allocation.
    drop(unsafe { alloc::boxed::Box::from_raw(ctx) });
    println!(
        "nros: FAILED to spawn sched task `{}` after {} attempts",
        sched_task.name, SPAWN_ATTEMPTS
    );
    false
}

/// C-ABI entry for a spawned level: a worker over the core's one executor.
/// It adopts its sched task's kernel facts, opens its level, runs `setup` on the
/// shared runtime with its groups active (what registers is this level's),
/// starts the next level, then loops on its band's passes. A level that does
/// not open, whose setup fails or whose successor cannot start fails the
/// boot.
///
/// Generic, so each `(F, E)` pair gets its own monomorphised entry — the
/// closure type is what a `void *` cannot carry.
#[cfg(target_os = "nuttx")]
unsafe extern "C" fn nuttx_level_trampoline<F, E>(
    arg: *mut core::ffi::c_void,
) -> *mut core::ffi::c_void
where
    F: Fn(&mut nros_platform::RuntimeCtx<'_>) -> Result<(), E>,
    E: core::fmt::Debug,
{
    // SAFETY: `arg` is the `LevelCtx` `nuttx_spawn_level` handed this task.
    let ctx = unsafe { alloc::boxed::Box::from_raw(arg as *mut LevelCtx<F, E>) };
    let LevelCtx {
        core,
        all,
        order,
        pos,
        setup,
        ..
    } = *ctx;
    let index = order[pos];
    let sched_task = &all[index];
    let level = nuttx_level_of(all, index);
    // phase-302 W3 (issue 0263) — the declared SCHED_FIFO priority; phase-296
    // W5.9 — the kernel sporadic server, when declared; W5.11 — the core pin.
    apply_sched_task_priority(sched_task);
    let kernel_budget = apply_sched_task_sporadic(sched_task);
    apply_sched_task_affinity(sched_task);
    // SAFETY: once, on this level's own thread.
    let worker = match unsafe { core.open_level(level) } {
        Ok(w) => w,
        Err(e) => {
            println!(
                "nros: sched task `{}` did not open as level {} ({:?}): failing the boot",
                sched_task.name, level, e
            );
            sys::exit_process(1);
        }
    };
    // SAFETY: `setup` lives in `run_sched_tasks`' frame, which never returns; the
    // runtime reference lives inside the closure only.
    let rc = unsafe {
        core.with_runtime(|crt| {
            // issue 1172 — `Err` means the filter did not fit, and
            // `set_active_groups` has already cleared it and left filtering
            // ON, so this level registers NOTHING rather than registering on
            // a quietly narrower set.
            let _ = crt.executor_mut().set_active_groups(sched_task.groups);
            apply_level_policy(crt, sched_task, true, kernel_budget);
            let mut rctx = nros_platform::RuntimeCtx::with_runtime(crt);
            (*setup)(&mut rctx)
        })
    };
    if let Err(e) = rc {
        // issue 0572 — STDOUT; this guest's stderr never reaches the console.
        println!(
            "nros: sched task `{}` setup FAILED: {:?} — failing the boot",
            sched_task.name, e
        );
        sys::exit_process(1);
    }
    if !nuttx_spawn_level::<F, E>(core, all, order, pos + 1, setup) {
        println!("nros: a level did not start: failing the boot");
        sys::exit_process(1);
    }
    // Issue 2967 -- bounded by the entry budget, as on Linux (phase-521 W6):
    // the park ends at the band's next deadline or an arrival.
    // SAFETY: on this level's own thread, after its setup.
    let budget = unsafe { core.entry_spin_budget() };
    // SAFETY: `worker` is this thread's, from `open_level`.
    nuttx_spin_sched_task_forever(sched_task, budget, |t| unsafe {
        core.spin_level_once(worker, t)
    });
    core::ptr::null_mut()
}

/// Drive a level's passes (`pass`, one of `LevelCore`'s) forever, each park
/// bounded by `budget` (the entry spin budget, issue 2967).
#[cfg(target_os = "nuttx")]
fn nuttx_spin_sched_task_forever(
    sched_task: &nros_platform::SchedTaskSpec<'_>,
    budget: core::time::Duration,
    mut pass: impl FnMut(core::time::Duration) -> ::nros::SpinOnceResult,
) -> ! {
    // issue 0572 — which wait the executor's spin will take. The primary
    // (session-owning) executor sleeps in the wake primitive when the backend
    // installed a wake callback; a borrowed one polls. `nros_platform_wake_storage_size() == 0`
    // means no platform wake primitive is linked and the executor falls back to
    // a std `Condvar` — which on NuttX is the documented hang (this port's spin
    // is supposed to use `sem_timedwait`).
    unsafe extern "C" {
        fn nros_platform_wake_storage_size() -> usize;
    }
    // SAFETY: documented pure probe, callable before init.
    let wake_bytes = unsafe { nros_platform_wake_storage_size() };
    println!(
        "nros: sched task `{}` entering spin — wake primitive {} ({} byte(s))",
        sched_task.name,
        if wake_bytes == 0 {
            "ABSENT (std Condvar fallback)"
        } else {
            "available"
        },
        wake_bytes
    );

    // issue 0572 — a per-sched-task heartbeat carrying the counts `spin_once` used to
    // discard. A sched task that dispatches NOTHING and a sched task that is not running at
    // all look identical from outside the guest (a silent topic), and that
    // ambiguity is what left this cell undiagnosed. Once per ~5 s of spins, so
    // it costs one line per sched task per five seconds on the serial console.
    // ~1 s, not 5: the e2e kills the guest a couple of seconds after the slow
    // sched task's anchor, so a 5 s heartbeat never printed once.
    let heartbeat_every = (1_000_000 / sched_task.spin_period_us.max(1)).max(1);

    // issue 0736 — the discriminator the issue asks for, and it needs no host.
    //
    // The symptom is 1000 spins producing 7 fires of a 10 ms timer: the sched task IS
    // scheduled, and its sense of time is not keeping up. Two candidates fit
    // that equally from outside — `spin_once` returning early without waiting
    // its declared period, or the clock the timer compares against
    // under-reporting — and the spin count alone cannot separate them.
    //
    // Reading the PLATFORM MONOTONIC clock at each heartbeat does: print the
    // clock delta beside the time those spins ASKED for. If they agree, the
    // spins really did take that little and the wait is the defect; if the
    // clock is far behind what was asked, the wait happened and the clock is.
    //
    // Deliberately the same clock the executor's timers compare against
    // (`nros_platform_clock_ns`, the platform ABI's monotonic source) — a
    // second, healthier clock would prove only that two clocks disagree.
    unsafe extern "C" {
        fn nros_platform_clock_ns() -> u64;
    }
    // SAFETY: a bare monotonic read, no arguments, defined by whichever
    // platform port linked this image — the same contract `nros-node` uses.
    let clock_ns = || unsafe { nros_platform_clock_ns() };
    let spin_start_ns = clock_ns();

    let mut iters: u64 = 0;
    let (mut timers, mut subs, mut errs) = (0usize, 0usize, 0usize);
    let mut announced_first = false;
    // issue 0636 option 3 — every iteration reaches a scheduling point. The
    // executor's own wait is SKIPPED whenever a wake already fired
    // (`spin_once` drives I/O with a ZERO timeout on that arm), so under
    // sustained traffic this loop would otherwise never block — and under
    // SCHED_FIFO, which this guest runs, a thread that never blocks never lets
    // a lower-priority sched task run at all. `boot_sched_task_index` made the owner
    // outrank nothing, which is what fixed this issue; the gap is what makes
    // the guarantee hold without depending on that ordering being right.
    // Costs nothing while the spins do block.
    let mut gap = nros_platform::SchedTaskSpinGap::new(sched_task.spin_period_us);
    // Issue 2018 -- say when the kernel's sporadic server throttles this
    // level (it demoted the thread to the floor priority), as the C level
    // runner does after each pass: the C seam's one implementation.
    unsafe extern "C" {
        fn nros_nuttx_report_current_sporadic_throttle(
            name: *const core::ffi::c_char,
            priority: i64,
            already_reported: *mut i32,
        ) -> i32;
    }
    let mut name_buf = [0u8; 64];
    let n = sched_task.name.len().min(63);
    name_buf[..n].copy_from_slice(&sched_task.name.as_bytes()[..n]);
    let mut throttle_reported: i32 = 0;
    loop {
        let iter = gap.mark();
        let r = pass(budget);
        if sched_task.priority > 0 {
            // SAFETY: `name_buf` is NUL-terminated and outlives the call;
            // `throttle_reported` is this loop's.
            unsafe {
                nros_nuttx_report_current_sporadic_throttle(
                    name_buf.as_ptr() as *const core::ffi::c_char,
                    sched_task.priority,
                    &mut throttle_reported,
                );
            }
        }
        timers += r.timers_fired;
        subs += r.subscriptions_processed;
        errs += r.subscription_errors + r.service_errors;
        gap.after_spin(iter);
        iters += 1;
        if iters == 1 {
            // The loop is ALIVE. Distinguishes "spinning but never dispatching"
            // from "never reached the spin at all" — two very different bugs
            // that both present as a silent topic.
            println!("nros: sched task `{}` completed spin 1", sched_task.name);
        }
        // One-shot, and the datum that does not depend on how long the guest
        // lives: did this sched task EVER dispatch anything?
        if !announced_first && (timers > 0 || subs > 0) {
            announced_first = true;
            println!(
                "nros: sched task `{}` FIRST dispatch at spin {} — {} timer(s), {} sub callback(s)",
                sched_task.name, iters, timers, subs
            );
        }
        if iters % heartbeat_every == 0 {
            // issue 0736 — `clock` is what the platform monotonic source says
            // elapsed; `asked` is what those spins requested. A large gap
            // between them is the defect, and which side is wrong is the
            // question this line exists to answer.
            let clock_us = clock_ns().saturating_sub(spin_start_ns) / 1_000;
            let asked_us = iters.saturating_mul(sched_task.spin_period_us as u64);
            println!(
                "nros: sched task `{}` alive — {} spin(s), {} timer(s) fired, {} sub callback(s), \
                 {} error(s), {} gap(s), clock {} us vs asked {} us",
                sched_task.name,
                iters,
                timers,
                subs,
                errs,
                gap.gaps(),
                clock_us,
                asked_us
            );
        }
    }
}

/// #132 — process-wide `log::Log` sink that writes each record to stdout as
/// `<message>` (the examples pre-format the level/prefix into the message
/// text). Installed once by [`run_entry`] so `log::info!` from the chatter /
/// service / action examples reaches the NuttX serial console; without it the
/// `log` facade drops every record on the floor (there is no default sink),
/// and the rtos_e2e harness could not observe pub/sub delivery even though the
/// transport worked. Idempotent — the `log` crate ignores a second
/// `set_logger`, and the `Once` guard avoids the racey double-set path.
#[cfg(target_os = "nuttx")]
fn install_stdout_logger() {
    struct StdoutLogger;
    impl log::Log for StdoutLogger {
        // Issue 1949: nros-log's threshold for the record's target, not
        // `true` — `set_max_level(Trace)` below is the ceiling a later
        // `Logger::set_default_level` needs, not a filter.
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            nros_log::log_compat::admits(metadata)
        }
        fn log(&self, record: &log::Record<'_>) {
            // The `log` macros never call `enabled`.
            if !nros_log::log_compat::admits(record.metadata()) {
                return;
            }
            // The examples bake the full human line into the message
            // (`Publishing: '...'` / `I heard: [...]`), so emit it verbatim.
            // `[LEVEL]` prefix — parity with `nros_log`'s sink; see
            // nros-board-linux for why the tag is load-bearing.
            println!("[{}] {}", record.level(), record.args());
        }
        fn flush(&self) {}
    }
    static LOGGER: StdoutLogger = StdoutLogger;
    // phase-359 W7 — `std::sync::Once` became an atomic flag. `Once` is a
    // blocking primitive whose extra guarantee (a second caller WAITS for the
    // first to finish) buys nothing here: `log::set_logger` is itself atomic and
    // idempotent, so the guard's only job is to skip a redundant call. A
    // `compare_exchange` says exactly that and nothing more.
    static INIT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    if INIT
        .compare_exchange(
            false,
            true,
            core::sync::atomic::Ordering::AcqRel,
            core::sync::atomic::Ordering::Acquire,
        )
        .is_ok()
        && log::set_logger(&LOGGER).is_ok()
    {
        log::set_max_level(log::LevelFilter::Trace);
    }
}
