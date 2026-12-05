# Phase 582 — Wall-clock source

**Status (2026-12-02). DONE: W1 to W4 are on main, and the issues found on
the way (2839, 2897, 2846, 2866) are resolved. Owner: nros 139.** Implements [RFC-0141](../../design/0141-wall-clock-source.md): one selected
wall-clock source per image, behind the one wall-clock symbol. A board can
supply its clock, every source that can fail falls under one stated policy,
and the libc shims answer from the same symbol.

Each item is one PR, claimed with a `/claim` comment on its work-item issue before it starts.
No item starts before the user accepts RFC-0141.

## Why

Wall-clock time has one symbol and several unchosen answers:
- POSIX reads `CLOCK_REALTIME`.
- Zephyr reads an offset set once by SNTP or repeatedly by the zenoh HLC.
- FreeRTOS and ThreadX say "none", while FreeRTOS's libc shims say "ticks
  since boot" (issue 2691).

Also, no board can supply a clock (issue 0758 D4, phase-478 gap 5.4), and
SNTP never re-acquires. A consumer's board hook papers over that with
`std::exit(1)` (issue 0758, "Consumer requirement").

## Work items

### W1 — The seam: source knob, board hook, one offset store

- **Status:** DONE (2026-12-02, W1a to W1d on main; issue 2846's 64-bit Arm stack row with them)
- **Owner:** nros 139
- Landed in four PRs, in order:
  - **W1a:** the one offset store, `nros/clock_epoch.h` (RFC-0141 D3), and
    Zephyr's per-port store retired onto it. Gate `check clock-epoch-store`.
  - **W1b:** the state query: `nros_platform_wall_clock_state()`, a
    platform-ABI symbol every port DEFINES (no default, so a missing port is a
    link error), and its faces `rclc_wall_clock_state()` (C),
    `rclcpp::Clock::wall_clock_state()` (C++) and
    `nros_core::wall_clock_state()` (Rust). The store keeps which source
    installed the offset and counts source changes. The `unstamped` default
    holds already (an unsynced clock reads 0, and the query says so).
    Re-split 2026-11-20 (manager ruling): the `halt` policy moved to W1c,
    because it needs W1c's `epoch_failure` knob and its end-of-boot
    resolution point.
  - **W1c:** `[knobs.clock]`: one source or an ordered fallback, boot-time
    resolution and latch, the opt-in monotonic upgrade, and a test per source.
    Also D4's `epoch_failure`: at the end of resolution, `unstamped` (the
    default) logs once and runs on; `halt` stops the image with one message
    naming the source(s). The halt test lands here.
    Split 2026-11-20 (manager ruling) into **W1c-1**: the registry's `enum`
    and `enum_list` kinds and the `[knobs.clock]` rows, the retired Zephyr
    switches, `nros/clock_resolve.h` (resolution, latch, the store's
    admission rule and monotonic floor, `epoch_failure`), host-tested with a
    fake clock (`check clock-resolve`); and **W1c-2**: the Zephyr wiring, the
    resolve point moved after registration, and native_sim cells (sntp,
    `["sntp", "platform"]` with no server, zenoh-hlc). W1c-2 must show the HLC
    sample is observable at the resolve point without the executor
    dispatching; if zenoh-pico surfaces it only through a dispatched
    callback, the wait gets a bounded pump that runs no user callbacks, and
    the doc says so. The shape refinements are recorded in RFC-0141 D1.
    W1c-2 as built: the clock gate (both runners, one primitive in
    `zephyr/nros_platform_zephyr_shims.c`), the single-executor entries
    resolving after registration (C, C++, and both Rust ones, `nros::main!`'s
    generated entry and `zephyr_component_main!`, which never resolved at
    all before), `Executor::restart_timing` (and
    `nros_cpp_executor_restart_timing`) when the gate opens. The native_sim
    cells are the configured `(ZephyrNativeSim, Rust, Zenoh, Pubsub, Example)`
    cells `+ [ClockHlc]` and `+ [ClockSntp]`, answered by
    `tests/zephyr_clock_resolve.rs`. W1c-2 also shipped a pump for
    ZPICO_DRIVE_CALLER builds, which issue 2791 found unreachable: the Zephyr
    port defines no `ZPICO_SERIAL`, so a serial image keeps its read thread,
    and a single-thread build boots into an executor refusal (no readiness
    form). The pump is deleted, and `CONFIG_NROS_ZENOH_MULTI_THREAD=n` is
    refused at configure time with that reason.
  - **W1d:** the board hook, its link rule and the selection-named TU, and
    the linux stub-board stamp test in Rust, C and C++. Built under the user's
    2026-11-22 ruling, which amends RFC-0141 D2. The hook is an object of the
    image or an archive linked after nano-ros (no link group exists for
    zenoh or XRCE), and `board` is a resolution source through the one
    setter.
    - The POSIX port resolves lazily on the first wall-clock read.
    - Host tests (`check clock-resolve`): the stub clock, the fallback, an
      unanswered `board` reading 0, `halt`, the link error naming the hook,
      and an unselected build referencing nothing.
    - Image cells `(Linux, Rust|C|Cpp, Zenoh, Pubsub, Example) + [ClockBoard]`
      (`tests/linux_board_clock.rs`): the board image's public wall clock and
      its zenoh source stamps sit in the stub instant's window, and its state
      reads synced, `board`. The ordinary sibling stamps host time and links
      no hook.
    - **C is covered (issue 2841, resolved 2026-11-23):** a workspace
      configure that exists for an image's configuration builds the image
      only, never a component's own executable, so the C image builds. The
      configure-time refusal stays for a standalone leaf, whose own carrier
      is its program, and its verdict cell still covers it.
    - **The settle window (manager ruling, 2026-11-22):** `board` behaves
      like `sntp`. While nothing is latched it is asked every 10 ms within
      `clock.fallback_settle_ms`. The first answer latches `board`; a window
      that runs out moves on to the next source, then `epoch_failure`. The
      hook is never called after resolution. The poll is the one
      selection-named TU (`nros-platform-api/c/`), shared by every port, and
      the policy defaults are `nros/clock_resolve.h`'s
      (`nros_clock_policy_from_build`). A test holds the C settle default
      equal to the registry's. Host tests: a hook that answers after 200 ms
      is waited for, an unanswered one costs the window then reads 0 or
      halts, and later reads ask nothing. Mutation controls: a TU that asks
      once fails, and a port that resolves on every read fails.
    - **FreeRTOS resolves `board`** the same lazy way, once, from the first
      wall-clock read in a running task. The once is the port's critical
      section and a phase flag, and a read before the scheduler runs reads 0.
      The verdict goes through the board's log writer. Bare-metal `platform`
      does not answer. On the freertos-posix board (the FreeRTOS POSIX port)
      `platform` is the host's `CLOCK_REALTIME`, with no list stated too, so
      that board's default moves from 0 to host time. Every copy of the port's
      `platform.c` gets the same selection: the family and freertos-posix
      board crates from `clock_selection`, and the CMake library from
      `nros_clock_selection_apply` (`cmake/NanoRosClockSelection.cmake`, the
      CMake mirror of the same rules, reading the value the image's cargo
      commands see). Host test `tests/clock-board-freertos-tests.sh`: the real
      kernel on its POSIX port and the real port, built through its
      CMakeLists.
    - **Follow-up (2026-11-23, issue 2865): FreeRTOS resolves at a boot
      point, not lazily.** The first read on a FreeRTOS image is a static
      constructor: Cyclone's `ddsrt_random_init` reads the wall clock from
      the entry's `.init_array` walk, before `nros_freertos_init_network`. So
      the window ran with the network down, a board hook behind an lwIP SNTP
      task latched "unanswered", and the verdict printed before the log
      writer existed. Seen on mps3-an536 with Cyclone; s32z270 has the same
      shape. The port now resolves at `nros_platform_freertos_clock_resolve_point()`
      (`nros/platform_freertos.h`). Before it, reads read 0 and resolve
      nothing. Every FreeRTOS entry calls it from the app task after network
      bring-up and log-writer registration: `freertos_c_entry.c` (every C/C++
      FreeRTOS board, including the out-of-tree r5f fixture),
      `freertos_posix_entry.c`, and the Rust `freertos_boot_bringup` (both
      ports, so every Rust entry flavour). POSIX keeps its lazy
      `pthread_once`. The host test adds a hook that answers only once a
      "network up" flag is set, before the point and after a read longer
      than the window. A lazy-on-first-read mutant fails both cases.
- RFC-0141 D1–D4:
  - the `[knobs.clock]` group: `source` (one, or an ordered fallback),
    `fallback_settle_ms`, `upgrade`, `sntp_attempts`, `epoch_failure`
    (default `unstamped`);
  - the state query `rclc_wall_clock_state()` in C, C++ and Rust;
  - the board descriptor's default;
  - `bool nros_board_wall_clock_ns(uint64_t *)`, referenced only with
    `source = "board"`, and with NO default compiled then;
  - the board archive inside nano-ros's link group, with a `LINK_DEPENDS`
    edge;
  - one shared offset store and setter.
- Zephyr's per-port offset code is deleted in the same PR, as its own commit.
- **Acceptance:**
  - A linux stub board whose hook returns a fixed instant: `header.stamp`
    carries it through `Clock::system()` in Rust, C and C++.
  - `source = "board"` on a board without the hook fails to LINK, naming the
    symbol and the knob.
  - A board that does not select `board` is byte-for-byte unchanged in what
    it links.
  - The existing Zephyr SNTP and zenoh-HLC tests pass on the shared store.
  - `epoch_failure`: the default `unstamped` publishes a zero stamp and the
    state query says unsynced; `halt` stops the image. Each has a test.
  - A fallback `["sntp", "platform"]` with no SNTP server resolves to
    `platform` before the first stamp, and with `upgrade = "never"` stays
    there when the server appears.
  - With `upgrade = "monotonic"`, a source that arrives behind the current
    clock never makes a reading go backwards, and the step is counted in the
    state query.
  - Every clock test asserts a LOWER bound as well as an upper one. The
    latched and the monotonic-step cases must also show the clock ADVANCING
    (a later reading is at least the elapsed monotonic time past an earlier
    one), so a clock that never moves fails "never goes backwards" instead
    of passing it. Each such test is mutation-checked against a frozen
    clock.

### W2 — The FreeRTOS libc shims answer from the symbol

- **Status:** DONE (2026-11-22, the issue 2691 PR)
- **Owner:** sai (claim `issue-2691`), assigned by nros 139
- RFC-0141 D6, issue 2691:
  - `_gettimeofday` answers from `nros_platform_time_now_ns`;
  - `clock_gettime` honours `clock_id` (`CLOCK_REALTIME` from the symbol,
    `CLOCK_MONOTONIC` from the monotonic clock).
- **Acceptance:** on the MPS2 FreeRTOS QEMU image:
  - with no source synced, `gettimeofday` reads 0 s and `CLOCK_MONOTONIC`
    still advances;
  - with a stub board clock, both wall-clock paths read it.
- **As built:**
  - The class: every definition of a libc time entry point in the boards
    and platform ports, found by the sweep below (and its Rust twin,
    `rg -n -e 'fn (_gettimeofday|gettimeofday|clock_gettime|_times|time)\b' -g '*.rs' packages/boards packages/platform`,
    which finds none). It finds two, both FreeRTOS, both fixed.

    ```
    rg -n -e '^\s*(__attribute__\(\(weak\)\)\s*)?[A-Za-z_][A-Za-z0-9_ ]*\**\s*\b(_gettimeofday|gettimeofday|_gettimeofday_r|clock_gettime|clock_getres|clock_settime|settimeofday|_times|_times_r|time|clock|timespec_get)\s*\(' \
       -g '*.c' -g '*.cpp' -g '*.h' packages/boards packages/platform
    ```

    `_gettimeofday` (`nros-board-freertos/c/freertos_c_entry.c`) reads
    `nros_platform_time_now_ns`; newlib's `gettimeofday` and `time()` reach it.
    `clock_gettime` (`nros-platform-freertos/src/cyclonedds_compat.c`) reads
    that symbol for `CLOCK_REALTIME`, `nros_platform_clock_ns` for
    `CLOCK_MONOTONIC`, and refuses any other clock with `EINVAL`. `_times` is
    libnosys's failing stub, so `clock()` reports -1 rather than a time. The
    Rust lane links neither shim; zenoh-pico already reads the symbol through
    `zpico-sys`'s platform aliases.
  - `steady_clock` keeps a monotonic clock. This libstdc++ builds both
    `steady_clock::now` and `system_clock::now` over `gettimeofday`, so a
    wall `gettimeofday` alone would have frozen `steady_clock` at 0 and broken
    every ported node's rate limit and liveness age (issue 2691, "Why it is
    not a one-line fix"). The board defines both libstdc++ clocks beside the
    shim, `steady_clock` from `nros_platform_clock_ns` and `system_clock` from
    `nros_platform_time_now_ns`; both, because they share one archive member.
  - The stub board clock in the test is a link-time `--wrap` of
    `nros_platform_time_now_ns` in the probe image, since W1d's FreeRTOS hook
    is not built yet; the shims under test are the shipped ones.
  - Measured on the MPS2-AN385 QEMU image (`tests/freertos_libc_clock.rs`,
    fixture `freertos-cpp-zenoh-libc-clock`): unsynced, `gettimeofday`,
    `CLOCK_REALTIME`, `time()` and `system_clock` read 0, and
    `CLOCK_MONOTONIC`, `steady_clock` and the platform clock each advance at
    least the probe's 1.5 s sleep; with the stub, all four wall paths read the
    stub's instant to its last kept digit, and the monotonic clocks run on
    unstepped. On main the test fails at its first wall assertion
    (`gettimeofday` read ticks). Not measured: mps3-an536 and s32z270 build
    the same two shims, and freertos-posix has neither (glibc answers, and
    there `gettimeofday` and the platform symbol still disagree).
  - With the wall clock reading 0, the DDS and zenoh stacks still discover and
    deliver:
    - Cyclone: `freertos_qemu`'s
      `an536_cyclonedds_cpp_entry_delivers_within_the_dds_heap_default` (the
      `(FreertosMps2, Cpp, Cyclonedds, EntryPubsub, Workspace)` cell, booted
      on mps3-an536 and linking this `clock_gettime`) passes.
    - zenoh: `rtos_e2e`'s FreeRTOS C++ pubsub cell passes.
    - XRCE has no FreeRTOS cell (carved out). By reading, it is unaffected:
      an embedded build compiles neither of upstream's `util/time.c` arms,
      and `uxr_millis`/`uxr_nanos` come from the backend's
      `platform_aliases.c` over `nros_platform_clock_ns`.
  - No FreeRTOS-reachable code waits on the wall clock (no
    `std::chrono::system_clock` deadline, no `wait_until`/`sleep_until` on
    it), so RFC-0141 D6 now states that wall-clock deadlines are not
    supported before sync.

### W3 — SNTP re-acquires

- **Status:** DONE (2026-11-22, #4609)
- **Owner:** nros 139
- RFC-0141 D5: `sntp_resync_interval_ms` (default 0, one-shot), re-setting
  the offset through W1's setter. It is issue 0758's consumer requirement.
- **Acceptance:** on Zephyr native_sim with a local SNTP server whose time
  is stepped mid-run, stamps follow the step within one interval, and with 0
  they do not.
- **Done:**
  - **Knob.** `clock.sntp_resync_interval_ms` (image, default 0, range 0 to
    one day) in the knob registry, generated into Kconfig as
    `CONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS`.
  - **Thread.** `zephyr/nros_platform_zephyr_shims.c` defines one static,
    not-yet-started, lowest-application-priority thread, built only when
    `CONFIG_SNTP` is set and the interval is above 0. Resolution starts it when
    the image lists `sntp` among its sources. Every interval it re-runs the
    boot exchange and installs through the store's one setter, so the image's
    `upgrade` policy decides whether the install is admitted, with no second
    rule. A failed query keeps the installed offset and is reported once per
    failing streak. It runs on its own thread because `sntp_simple` blocks
    for up to `sntp.timeout_ms`.
  - **Cells.** `+ [ClockSntpResync]` and `+ [ClockSntpOnce]` on
    `(ZephyrNativeSim, Rust, Zenoh, Pubsub, Example)`. They are the Rust
    workspace's `zephyr_talker_clock_sntp_{resync,once}` images, each with its
    own loopback port, answered by two new cases in
    `tests/zephyr_clock_resolve.rs`:
    - the test runs an SNTP server and a message-info observer;
    - it checks the source stamps start at the server's time;
    - it steps the server +1000 s;
    - with 500 ms the stamps follow within one interval plus one publish
      period, and with 0 they stay unstepped over eight intervals.
  - **Acceptance met** (host 241, at #4609's gated head): both cases pass on Zephyr
    3.7 (10.4 s and 12.0 s) and 4.4 (8.4 s and 12.1 s).
  - **Fix found on the way.** The workspace image parser took the FIRST
    config token prefixing an image name, so `clock_sntp` swallowed
    `clock_sntp_resync`. It now takes the longest.
- **Follow-up (2026-11-23, issue 2846).** The thread shipped with a fixed
  2,048 B stack, and a consumer measured 7,024 B around `sntp_simple()` on a
  64-bit Arm Zephyr 3.7 image (4,096 B overflowed). The stack is now the knob
  `clock.sntp_resync_stack_bytes` (default 8,192 B: that peak plus the
  stack-floor margin, rounded up), and the thread is the stack-floor walk's
  `SNTP_RESYNC` role, rooted at its entry and checked against the knob
  (unmeasured, so it warns). The interval is documented as the image's
  monotonic, on a simulator guest, time (RFC-0141 D5, amended). Open in 2846:
  the role's static walk on a 64-bit and a 32-bit board, a 32-bit run-time
  peak, and `[[drift]]` rows to hold them.

### W4 — Board guidance and the per-backend stamp table

- **Status:** DONE (2026-11-26). The table (W4a) and the how-to (W4b, #4635)
  are on main, and the board-package guide
  ([Add a board](../../../book/src/extending/add-a-board.md), step 4) now names
  the hook, the platforms that accept `board` and how to select it, and
  points at the how-to for the hook's contract and its link rule (the
  guide's word budget leaves room for a pointer only).
  Acceptance is met per backend: zenoh, cyclonedds and xrce each have a row
  checked against a built image with a stamp read back (Linux; zenoh also on
  Zephyr), and `just check source-timestamp-table` holds it. uorb is the one
  backend with no stamp to read (no take-with-info entry).
  **Not measured, each needing a built image with a stamp observer** (beyond
  this acceptance, which asks per backend, not per platform): zenoh on
  FreeRTOS, ThreadX and NuttX; cyclonedds on Zephyr, FreeRTOS and ThreadX;
  xrce on Zephyr and FreeRTOS; uorb on PX4. Their rows say `not measured`
  with the reason, and claim no verdict.
- **Owner:** nros 139
- The board-package guidance states:
  - board hooks are linked inside nano-ros's link group, after its library;
  - a board archive placed elsewhere is the documented failure;
  - how to select `board`.

  It also gets the table RFC-0141 D7 asks for: where each RMW backend stamps
  its samples from, per platform.
- **Acceptance:** the table is checked against a built image per backend
  (a stamp read back), not written from reading code.
- **Notes (W4a, 2026-11-22): the table, measured.** It lives in
  `docs/reference/source-timestamps.md`. Each backend was measured on Linux
  with a Rust talker whose wall clock is the stub board's instant
  (1 700 000 000 000 000 000 ns), observed by the MessageInfo observer built
  for the same backend. The talker printed the board's clock in every run.
  - **zenoh**: every stamp in the board's window. It follows the selected
    clock (`linux_board_clock::board_clock_reaches_the_wall_clock_and_the_source_stamp`,
    Rust and C++).
  - **cyclonedds**: stamps 1 795 356 135 300 244 223 .. 137 300 270 276, i.e.
    host `CLOCK_REALTIME` inside the host reads that bracket the run. It does
    not follow the selected clock.
  - **xrce**: every stamp 0. The client delivers no source stamp, so D7's
    "through the agent's time sync" does not describe what a subscriber gets.
  - The last two are `linux_board_clock::board_clock_source_stamp_per_backend`,
    on the cells `(Linux, Rust, {Cyclonedds, Xrce}, Pubsub, Example) +
    [ClockBoard]`. The images are `linux_talker_{cyclonedds,xrce}_clock_board`
    and the observer's `linux_{cyclonedds,xrce}`.
  - Every other (backend, platform) row says `not measured`, with its reason,
    and claims no verdict. That covers Zephyr, FreeRTOS, ThreadX and NuttX,
    plus uorb on PX4, which has no take-with-info entry. The Zephyr SNTP
    re-sync cell on main measures zenoh on Zephyr, and its row can cite that
    cell once this branch carries it.
  - Gate `just check source-timestamp-table` enforces three things:
    - every row cites an existing `#[test]`/`#[rstest]` function that names
      its backend, or says `not measured` with follows `unknown`;
    - every registered backend has a row;
    - every registered backend except uorb has a measured row.

    It self-tests ten planted tables on each run.
  - Still open: the board-package guidance bullets above.
- **Notes (W4b, 2026-11-23): the board guidance, in the book.** The how-to
  [Set the wall clock from the board](../../../book/src/guide/deploy/set-the-wall-clock-from-the-board.md)
  states the three bullets above: selecting `board` (and a fallback list),
  the hook's contract in Rust, C and C++ tabs with the link rule
  (`LINK_DEPENDS` for an archive under CMake), the settle window and both
  `epoch_failure` lines as the image prints them, `wall_clock_state()`, and
  the per-backend stamp caution from the W4a table. It names no SNTP
  re-sync knob.

## Links

- [Issue 0758](../../issues/archived/0758-platform-sntp-epoch-source.md): SNTP, re-acquire, failure
  policy, and the board-time section (D4). W1, W3.
- [Issue 2691](../../issues/archived/2691-freertos-tick-count-answers-as-wall-clock.md):
  W2.
- phase-478 gap 5.4 (no board time source over serial).
- [Issue 2866](../../issues/archived/2866-board-clock-resync-interval.md)
  (resolved): `board` is re-asked on `clock.board_resync_interval_ms`, on a
  task whose stack is `clock.board_resync_stack_bytes`, through the shared
  helper `nros/clock_resync.h` (RFC-0141 D2).
- [Issue 2841](../../issues/archived/2841-c-configure-builds-component-exes-against-image-runtime.md)
  (resolved): W1d's C stub-board image now builds and runs.
- [Issue 2875](../../issues/archived/2875-sntp-dns-socket-service-stack-64bit.md)
  (resolved): the SNTP source's `select DNS_RESOLVER` pulls in Zephyr's
  socket service thread; the module now sizes its stack on 64-bit, so an
  image that names `sntp` configures.
- [Issue 2839](../../issues/archived/2839-zephyr-platform-clock-source-always-answers.md)
  (resolved): three W1 gaps from the ASI validation; Zephyr's `platform` no
  longer answers with no clock behind it, so `epoch_failure = halt` can halt.
  The three Zephyr clock cells pass on 3.7 and 4.4.

- [Issue 2883](../../issues/archived/2883-zephyr-clock-halt-unreachable-after-platform.md)
  (resolved, superseded): `halt` after a list ending in `platform` was
  unreachable on a port with no wall clock. RFC-0141 D1's 2026-11-22
  amendment (issue 2839) made `platform` stop answering there, so `halt`
  halts, and the ClockHalt cell checks it. Found by the island (phase-478 I43).
- [Issue 2884](../../issues/archived/2884-sntp-resync-paced-on-guest-time.md): the SNTP
  re-sync interval ran on guest time, so on an FVP racing an idle guest a
  10 s interval re-queried several times a real second. Ruled 2026-11-24: it
  is paced on the server's clock (D5). Resolved 2026-11-28 on the island's
  FVP lane: the interval holds from the third answer on, apart from a server
  step (the acceptance as amended by the user; phase-478 I44).
- [Issue 2897](../../issues/archived/2897-a53-stack-walk-refuses-aarch64-builtins.md):
  the stack-floor walk refuses every root on a 64-bit Arm Zephyr image (no
  aarch64 libgcc builtins row, no arm64 arch-entry frames), so W3's SNTP
  re-sync thread has no measured 64-bit floor yet; its 8,192 B default rests
  on the consumer's measured peak (in flight on #4632).

- [Issue 2935](../../issues/archived/2935-freertos-board-late-tick-lower-bound-flake.md):
  `clock-board-freertos`'s `board-late` holds a tick-measured duration to a
  lower bound, which fails under host load. Resolved: the bound moved to the
  host clock.

- phase-575 W6: the shape was first agreed there; the design moved here.
