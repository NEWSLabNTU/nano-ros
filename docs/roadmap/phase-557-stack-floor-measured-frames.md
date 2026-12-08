# Phase 557 — Stack floors from measured frames, delivered per build

**Status (2026-11-26). OPEN: W1, W2, W2b, W3, W4, W5, W6, W7, W8 and W10
are done, and so is W5b; W7f is dropped at its checkpoints; W3b and W9 are open.** This phase tracks the implementation of
[issue 2400](../issues/2400-stack-floor-from-measured-frames.md): one producer
per target computes the floor of a thread's stack from the frames that thread
runs, and every gate reads that producer instead of holding its own number.
The design and every ruling are recorded in the issue; this doc tracks the
work items and their acceptance. Each item is claimed with
`just claim issue-2400-wN` before it starts.

Rulings in force (issue 2400 "Rulings"):

- Every build measures the floor:
  `floor = ceil8((static + allowance) x (100 + margin) / 100)`.
- The build CHECKs by default. A MEASURED image (one whose key has an
  `[[allowance]]` row) fails when its floor exceeds its stated stack, or when
  its walk cannot run. An UNMEASURED image warns and is never refused.
- Nothing lowers a stack. Raising one automatically is opt-in (W2b).
- Allowances are per image key and may be negative. The key is (c): `nros new`
  stamps `[image.<id>] stack_floor_image = "<template>/<lang>/<rmw>@<board>"`.
- The 32 KiB `NROS_RUST_MAIN_STACK_FLOOR` is RETIRED (W10, ruled
  2026-11-21): an unmeasured Rust Zephyr image is held to its board's measured
  floor, or the table's `fallback_rust_main_stack` on a board with no row.
- No message a user can see names an issue, phase or RFC id.

Related: [issue 2402](../issues/archived/2402-rmw-vtable-slot-binding-stack-walk.md)
(the allowance exists because a static walk cannot bind a vtable call to its
slot), [issue 2414](../issues/archived/2414-stack-floor-walk-search-doubles-a-warm-build.md)
(the deferred bitcode store),
[issue 2460](../issues/archived/2460-stack-floor-mps2-zephyr-walk-refused.md),
[issue 2496](../issues/archived/2496-freertos-cmake-app-stack-no-system-toml.md), and the
resolved [2506](../issues/archived/2506-stack-floor-walk-machine-outliner.md),
[2461](../issues/archived/2461-stack-floor-freertos-stated-key.md),
[2466](../issues/archived/2466-stack-floor-ci-image-missing-c-frames.md)
and [2473](../issues/archived/2473-stack-floor-table-needs-toml-parser.md).

---

## Work items

### W1 — The walker, the allowance table and strict mode

- **Status:** DONE (2026-11-10, #3479; rows re-measured after issue 2401 in #3499)

`scripts/nros-stack-floor.py` walks a role's deepest path from stable
`-C save-temps` bitcode through the pinned `llc`, GCC `.su` and `.ci` files,
and link-map inputs. `config/stack-floors.toml` holds the allowances, the
walk policy and the margin, and no floors. `--validate-table` (fast line,
`check stack-floor-table`) checks the table offline.

Acceptance: the walk reproduces issue 2398's direct-call measurement on
nros-cpp (15,728 B against 15,788 B), and each nucleo row's static figure.

### W2 — The cmake road CHECKs the FreeRTOS carrier

- **Status:** DONE (2026-11-11, #3556)

`cmake/NanoRosStackFloor.cmake` measures every Corrosion import and C/C++
target in the link closure, and checks `app_stack_bytes` post-build.

Acceptance: a 4,096 B stack with a test allowance row fails with the knob in
its own unit; without the row it only warns.

### W2b — Raise the stack automatically, opt-in

- **Status:** DONE (2026-11-13, #3728)

**No pre-link edge is possible.** heap_4 hands out the task stack, and
`configTOTAL_HEAP_SIZE` is fixed at configure, before anything is linked
that could be walked. So the raise is a SECOND build. An image opts in with
`[image.<id>] stack_floor = "raise"` (`"check"`, the default, is the only
other word; a typo is refused). Its walk (`nros-stack-floor.py --raise`)
records a measured shortfall in the report instead of failing. `nros build`
reads that report and builds the image once more at the floor:

- **cmake road** — re-runs the configure and the build with
  `NROS_STACK_FLOOR_RAISE=NAME=VALUE` in the environment.
  `_nros_freertos_entry_app_stack` takes the larger of the stated value and
  the raise. The heap grows by the same amount
  (`NROS_FREERTOS_HEAP_RAISE_KB`).
- **cargo road** — rebuilds with the knob itself
  (`NROS_FREERTOS_APP_STACK_KB`) in the environment, then re-walks the
  image. The generated `[env]` rows are never `force`d, so the raise beats a
  stated value. The board's build script sizes the heap from the stack.

The raise is derived again by every build and stored nowhere: a cached
value is state that `system.toml` does not show. The build prints the value
it used and how to pin it:

- **cargo road** — prints the `[image.<id>.knobs.freertos] app_stack_kb`
  line to pin it.
- **cmake road** — has no `system.toml` spelling for this knob yet, so it
  says so and names the configure flag
  ([issue 2496](../issues/archived/2496-freertos-cmake-app-stack-no-system-toml.md)).

If a raise still persists after the rebuild, that is a bug in the raise,
and the build fails.

The cmake road's check now keys by the `nros new` stamp
(`-DNROS_IMAGE_STACK_FLOOR_IMAGE`, passed on every configure by `nros
build`), which resolves
[issue 2461](../issues/archived/2461-stack-floor-freertos-stated-key.md).

Acceptance, measured (2026-11-13). Each image was given a temporary
allowance row:

- **C talker on mps2-an385-freertos (cmake), configured at 8 KiB.**
  - Opted in, it builds with 15 KiB (`.app_stack_bytes = 15360u`, heap +7 KiB).
  - Without the opt-in it fails with "Raise it: NROS_FREERTOS_APP_STACK_KB=15".
- **Rust talker (cargo), `app_stack_kb = 16`.**
  - Opted in, it builds with 26 KiB, and the re-walk reads "OPEN stack 26624 B holds the floor 26096 B".
  - Pinned with the printed line, it builds once with no raise.
  - Without the opt-in it fails with "Raise it: NROS_FREERTOS_APP_STACK_KB=26".

### W3 — PX4

- **Status:** DONE (2026-11-13, #3736). SITL is covered. The NuttX half was
  measured once and has no lane; that is W3b.

The placer runs the walk. `scripts/build/cargo-out-dir-headers.py --stack-floor
px4-uorb` arms the cargo command for the walk: target-scoped `-Csave-temps`,
`-fstack-usage` for cc-rs, and no `RUSTC_WRAPPER`. Neither flag changes the
code. After cargo, the placer walks the archive that cargo reported for
`nros-cpp`. It writes `NROS_STACK_FLOOR_OPEN/_SPIN` and their `_MEASURED`
into the placed `nros_cpp_config_generated.h`, inside the include guard. The
header keeps its mtime when the floors are unchanged.

The preset names both roles:

- **OPEN** = `nros_cpp_init`, `nros_cpp_executor_open_over_session`. The
  main task's `start` opens the session and borrows it for every other sched
  task.
- **SPIN** = `nros_cpp_spin_once`. One pass per work-queue `Run()`.

All three placers of the uORB archive spell `--stack-floor px4-uorb`: the
module's remedy text, `just px4 build-sitl-example`, and
`scripts/stage-px4-posix-archives.sh` (the release). The walker finds the
build's intermediates from cargo's messages (`--cargo-messages`, with
`--untargeted` when the command names no `--target`). It skips `--sysroot`
under `-Zbuild-std`.

At configure, `nros_px4_read_walked_floors` reads the header.
`nros_px4_check_thread_stacks` then checks STACK_MAIN against OPEN and each
work queue against SPIN:

- **Measured floor:** enforced like the executor's minimum. The minimum is
  still always enforced.
- **Unmeasured floor:** a WARNING, never a refusal.
- **Header with no walk:** a STATUS line saying only the minimum was checked.
- **The remedy** names the CONFIGURED value, inverting PX4's scaling. On
  64-bit SITL a 37,576 B floor is `CONFIG_WQ_RATE_CTRL_STACKSIZE=6500`, not
  37,576.
- **Configure dependency:** the header is now one, so a re-placed floor is
  checked again.
- **No issue id** appears in the user text any more.

Gate `check-px4-thread-stacks` has 33 checks. Eight are new:

- measured refusal on each thread;
- measured held;
- unmeasured warns;
- unmeasured never lowers the minimum;
- no-walk STATUS;
- the SITL remedy's configured value, both ways.

It also checks the wiring of all three placers. Mutations caught: the
measured branch disabled, and the unmeasured warning dropped. The gate holds
no floor of its own: its synthetic headers are shaped like the placer's
output.

Acceptance (SITL, measured 2026-11-13, `just px4 build-sitl-example`, PX4
1.17.0 at our pin):

| run | archive floors | result |
| --- | --- | --- |
| stock | OPEN 10,712 B (static 9,736), SPIN 4,576 B (static 4,160), both unmeasured | configure and build pass; `wq:rate_ctrl` is 30,876 B on SITL |
| test row: SPIN +30,000 B, measured | SPIN 37,576 B, measured | **refused at PX4's configure**, naming `wq:rate_ctrl` (30,876 B) and the measured floor |
| row removed | as stock | passes again; a further run keeps the header's mtime |

**NuttX fmu-v6x: measured once, no lane (evidence, not coverage).** The
recipe was phase-547's `31-nros-cross.sh`, re-run from that doc's text
against a stock `px4_fmu-v6x_default` configure of PX4 1.17.0 in this
worktree:

- `cargo +nightly-2026-04-11 build -p nros-cpp --target thumbv7em-nuttx-eabihf`
  with `-Zbuild-std=core,alloc,panic_abort`;
- features `alloc,log,panic-platform,rmw-cffi,platform-nuttx`;
- `NUTTX_DIR` = PX4's configured NuttX tree, Arm GNU 13.2.1;
- under `cargo-out-dir-headers.py --stack-floor px4-uorb`.

| profile | OPEN static (floor) | SPIN static (floor) |
| --- | --- | --- |
| release, `opt-level=3` | 7,528 B (8,288) | 3,672 B (4,040) |
| spike, `opt-level="z"`, fat LTO, 1 CGU | 77,240 B | 69,680 B: wrong, [issue 2506](../issues/archived/2506-stack-floor-walk-machine-outliner.md) (fixed, not re-walked) |

The O3 numbers agree with issue 2398's frames: SPIN 3,624 B. OPEN is lower
only because issue 2401 shrank `open_marshalling_properties` from 8,472 B to
240 B. Both floors are above PX4's stock sizes: OPEN's 8,288 B is above
the 2,048 B STACK_MAIN, and SPIN's 4,040 B is above `wq:rate_ctrl`'s 3,150 B.
The executor's 3,808 B minimum already refuses both stock sizes. A measured
row would name the walked floor instead. The `z` numbers come from the machine outliner's shared `OUTLINED_FUNCTION_*`
bodies conflating callers. They are a false HIGH, so an unmeasured image
only warns.

### W3b — A NuttX PX4 placer recipe and a lane that builds it

- **Status:** OPEN (blocked on
  [phase-542](phase-542-px4-supported-platform.md) W8.b)

W3 checks the NuttX threads wherever an archive is placed with
`--stack-floor px4-uorb`. But no in-repo recipe cross-builds the NuttX
archive: the one above is an out-of-tree spike script, re-run by hand. Per
"no road without a lane that builds it", the NuttX case is not covered until
a recipe and a lane exist.

Phase-542 W8.b already owns "prebuilt NuttX archives for one `px4_fmu-*`
target". It is deferred pending a maintainer ruling on hardware. So W3b is
not a second recipe: when W8.b lands, its placer passes `--stack-floor
px4-uorb`, and its lane asserts the floors are in the placed header. The
`opt-level="z"` walk it would have needed is fixed
([issue 2506](../issues/archived/2506-stack-floor-walk-machine-outliner.md)).

Acceptance: a lane builds the fmu-v6x archive through the placer, and the
placed header carries `NROS_STACK_FLOOR_OPEN/_SPIN`. A configure with a
test allowance row refuses stock STACK_MAIN by the measured floor.

### W4 — Zephyr CHECKs the main stack; key (c)

- **Status:** DONE (2026-11-12, #3586)

A `zephyr_final` post-build command checks `CONFIG_MAIN_STACK_SIZE`. `nros new`
stamps the template key and, when the template's floor is above the board
default, writes `stack.conf`. The fold refusal goes through the same
measured/unmeasured rule as a role's refusal.

Acceptance: the three nucleo projects reproduce their rows' static figures;
the action server fails until its `os_config` raises the stack, then holds.

### W5 — The cargo leaf CHECKs the board's stated stack

- **Status:** DONE (2026-11-13, #3686)

`nros build` of a single-package cargo leaf walks the image after cargo and
checks the board's stated stack, with the same measured/unmeasured rule.

Acceptance: a measured cargo-leaf image below its floor fails naming the
board's knob; an unmeasured one warns.

Scope (2026-11-13): the walk after cargo, plus FreeRTOS. On the cargo
road, FreeRTOS and (since W5b) bare-metal boards state a stack. ThreadX and
NuttX are W5b's remaining platforms.

How it works (`packages/cli/nros-cli-core/src/cmd/stack_floor.rs`):

- **The stated stack.** The board's build script is the one place that
  resolves the stack knob's whole ladder, so it writes the number it
  resolved into its own `OUT_DIR`, as `nros-stack-stated.json`
  (`nros_board_common::stack_stated`). Every cross FreeRTOS board writes it
  through `freertos_build::run_overlay`: role OPEN, root `~app_task_entry_`,
  `app_stack_bytes`, knob `NROS_FREERTOS_APP_STACK_KB`.
- **Arming.** `nros build` gives the image's cargo command the walk's inputs:
  target-scoped `-C save-temps` and an LLD `-Map`, joined with the board's
  config rustflags; `-fstack-usage` for cc-rs; and an empty `RUSTC_WRAPPER`.
- **Finding the file.** After cargo links, `nros build` asks cargo again with
  `--message-format=json`, which rebuilds nothing. That names the build
  scripts that ran for this image, so a sibling feature set's `OUT_DIR` is
  never read.
- **Not checked.** A board that writes no file, or a platform outside the
  list, prints "not checked: the board states no stack". It is never a pass.
- **Off switch.** `NROS_STACK_FLOOR=OFF` skips the walk.

The walker gained three inputs for this road:

- **`~text` roots.** The FreeRTOS app task is a generic Rust function, one
  instance per board and runtime shape. A `~` root that matches nothing is
  refused.
- **LLD maps.** `rust-lld` writes no `LOAD` lines. The C members of each rlib
  are taken from the map and extracted with `llvm-ar`; Rust codegen units
  come from their own bitcode.
- **`--cfi-elf`.** The board rlib bundles newlib's `libc.a`, which has no
  `.su`. Its frames come from the linked image's `.debug_frame`. An FDE whose
  CFA leaves SP is not trusted.

Two hand-assembly rows were added to the table: `__aeabi_cdcmple`, and the
diverging `__assert_func` cut.

Measured on `examples/mps2-an385-freertos/rust/talker` (thumbv7m, zenoh):

| stack | allowance row | result |
| --- | --- | --- |
| 131,072 B (default) | none | holds the unmeasured floor 26,096 B (static 23,720 B) |
| 16,384 B | none | warns and builds: unmeasured, never enforced |
| 16,384 B | test row (not committed) | fails: "Raise it: NROS_FREERTOS_APP_STACK_KB=26" |
| 131,072 B | test row | holds the measured floor |

The bare-metal example prints "not checked: the bare-metal board
`mps2-an385-baremetal` states no stack on this road".

**Fix forward (2026-11-13, #3717): a caller-named `--target-dir`.** The
first L3 run after #3686 went red in `rust-rtos-link-check`, which builds the
talker with `nros build -- --profile nros-minsizerel --target-dir
target-link-check`. A caller-named target dir gets a cargo `build.build-dir`
per configuration (`<d>/nros-class/<key>/build`, RFC-0100 D13). The binary
is still uplifted to `<d>/<triple>/<profile>/`, but its intermediates are
not. The walk looked for `deps/` and `build/` beside the binary, found none
of the map's inputs there, and refused: "names no input under the link
directory".

The intermediates now come from cargo's own messages
(`--intermediates-from-build`): `<build dir>/<triple>/<profile>`, read off
the `out_dir` cargo reports for each target build script. That covers a build
dir set by `nros build`, by the caller or by a config file, so the walk is
never handed a dir derived from the target dir again.

Two more defects sat behind the first:

- **The json rerun rebuilt the image.** The `--message-format=json` rerun
  was cloned from the cargo command BEFORE the walk's flags were merged
  into it. So cargo rebuilt the whole image a second time without them,
  relinked over the ELF the walk reads, and doubled every walked build.
  The rerun is now the armed command plus `--message-format=json`.
- **Release profiles strip the frames.** A profile with no debuginfo
  (`nros-minsizerel`, `release`) makes cargo pass `-C strip=debuginfo`,
  which drops the `.debug_frame` that newlib's frames are read from, so
  `__assert_func` had no frame. The walk now sets the profile's own
  `CARGO_PROFILE_<P>_STRIP=none`, unless the caller set it. Those
  sections are not loaded, so the image's bytes on the target are
  unchanged.

Measured with the lane's command: the walk reads 104 CFI frames, and the
OPEN stack of 131,072 B holds the unmeasured floor of 25,824 B. The LTO
build's static walk is 23,476 B, against 23,720 B for debug. Alternating
`NROS_STACK_FLOOR` on, off, on, on, off, off in one target dir relinks
nothing after the first build of each kind, because cargo keeps both
variants of each unit. So the walk's flags do not thrash a shared dir.

### W5b — The other cargo-road platforms state a stack

- **Status:** DONE (2026-11-22). Every cargo-road platform now has a checked
  floor or a stated reason it has none. Bare metal is DONE (2026-11-14,
  #3757); NuttX is DONE (2026-11-21); ThreadX on riscv64 walks (2026-11-21, PR
  #4531, for issue 2514). ThreadX on Linux is reported
  not checked, with its reason (2026-11-22). Its threads now run on their
  stated stacks
  ([issue 2800](../issues/archived/2800-threadx-linux-threads-run-on-host-pthread-stacks.md)),
  but a host image's paths run through the host libc, whose frames the walk
  does not size
  ([issue 2834](../issues/archived/2834-host-image-stack-floor-walk.md)).

On the cargo road, ThreadX, NuttX and bare metal stated no stack, so W5
reports their images as not checked. Each joins when its board build script
calls `stack_stated::emit` and its platform is added to `STATING_PLATFORMS`:

- **ThreadX (riscv64).** The board states its app-thread stack since
  2026-11-14 (#3770). The stack is the `[knobs.memory] app_stack_bytes` rung
  under a ThreadX env front-end, `NROS_THREADX_APP_STACK_KB` (512 KiB by
  default). The board's build script resolves it, passes it to the C getter as
  `-DNROS_THREADX_APP_STACK_BYTES`, and writes `nros-stack-stated.json` (root
  `~app_task_entry_`).
  - **Class fix.** `memory_env_key_for` used to hand every platform the
    FreeRTOS spellings, so `NROS_FREERTOS_APP_STACK_KB` silently sized a
    ThreadX stack. Each platform now has its own arm, and a platform with no
    spelling answers none.
  - **Still not checked.** `threadx-riscv64` is not in `STATING_PLATFORMS`
    yet: the walk refuses, because the board's bundled libc objects carry no
    frame and no CFI ([issue 2514](../issues/archived/2514-stack-floor-walk-riscv-libc-no-frames.md)).
- **NuttX (DONE 2026-11-21).** Not the sched-task stack this line first
  named: NuttX starts the image as its init task (`CONFIG_INIT_ENTRYPOINT =
  nros_nuttx_entry`), which runs board bringup and then the image's `main`, so
  registration, `Executor::open` and the spin loop run on the INIT task's
  stack. The board states that, as role `OPEN` rooted at `nros_nuttx_entry`,
  sized by the linked kernel's `CONFIG_INIT_STACKSIZE`, read from its own
  `include/nuttx/config.h` (`nuttx_export::emit_init_stack_stated`), never
  from the board's defconfig, since a user's kernel may set its own. A sched
  task (`[tasks.*.nuttx].stack_bytes`, else
  `NROS_NUTTX_SCHED_TASK_STACK_BYTES`) is a pthread with its own stack: one
  more role, unchecked, as on FreeRTOS. `nuttx` joined `STATING_PLATFORMS`.
  - **The link map flag follows the linker flavor.** NuttX links through
    `arm-none-eabi-gcc`, a compiler driver, which rejected the walk's
    `-Clink-arg=-Map=` and failed the image's link. The flag is now
    `-Wl,-Map=` when the image's `[target.<triple>] linker` is a gcc, cc or
    clang driver, and `-Map=` for a direct linker, as before.
  - **Measured** on `examples/qemu-armv7a-nuttx/rust/talker`: the image
    links; the kernel's frames come from the image's `.debug_frame` (1,385
    functions); the walk from `nros_nuttx_entry` is 101,488 B, a floor of
    111,640 B, which the 512 KiB init stack holds. It is reported as
    UNMEASURED (no observed row), never enforced.
- **Bare metal (mps2-an385).** The board states its main stack since
  phase-553 W7 ([issue 2494](../issues/archived/2494-mps2-baremetal-stack-unbounded.md)):
  `NROS_BAREMETAL_STACK_KB`, 256 KiB by default, written to
  `nros-stack-stated.json` with root `main`. W5b turned the platform on in
  `nros build`'s `STATING_PLATFORMS` (`bare-metal`). Measured on
  `examples/mps2-an385-baremetal/rust/talker`:
  - **Static walk.** From `main` it is 23,968 B, which gave an unmeasured
    floor of 26,368 B.
  - **The run disagreed.** Booted in QEMU at that floor (26 KiB), the image
    tripped the board's MPU guard ("nros: stack overflow") right after the
    network came up. Bisected over `NROS_BAREMETAL_STACK_KB`: 31 KiB overflows
    and 32 KiB publishes, both deterministic over three or more runs. The
    walk is 7.8 to 8.8 KB under the run, the RMW vtable gap issue 2402 names.
  - **Now a measured row.** `config/stack-floors.toml` holds the image's OPEN
    allowance: peak 32,768 B (the passing bound) minus static 23,968 B, so
    8,800 B. The floor is 36,048 B. A 26 KiB build now fails with "Raise it:
    NROS_BAREMETAL_STACK_KB=36", and 36 KiB and the default 256 KiB build and
    publish.
  - **Superseded by W7 (2026-11-14).** The walk now binds every indirect call
    and reads 51,240 B, so the row became an `[[observed]]` row (peak
    32,768 B) and the floor is 56,368 B. A 26 KiB build fails with "Raise it:
    NROS_BAREMETAL_STACK_KB=56", and the 256 KiB default holds.
  - **Rebuilds.** An unchanged rebuild compiles nothing.
  - **Interrupt handlers.** They also run on the main stack (MSP), so their
    frames are inside the measured peak but not on the static walk.
  - **Coverage.** The row is keyed to the in-tree example
    (`qemu_bsp_talker_bringup@mps2-an385-baremetal`). An `nros new` project on
    this board is keyed by its template and stays unmeasured until it gets a
    row of its own.

The FreeRTOS sched tasks (`[tasks.*.freertos] stack_bytes`) are one more
role: W5 checks the boot app task only. No RTOS checks a sched task's stack
(FreeRTOS, NuttX, Zephyr or ThreadX): tracked as
[issue 2784](../issues/archived/2784-sched-task-stacks-unchecked.md).

Acceptance: each platform's image is walked after cargo and checked against
its board's stated stack, with the same measured/unmeasured rule as W5.

### W6 — The twin lane: a stale allowance is detected

- **Status:** DONE (2026-11-13, #3663)

An allowance is the twin's peak minus the static walk at the time it was
measured. When a frame on the walk shrinks and the row stays, the floor falls
below the peak and every build still says "holds". Only a run can see it.

`scripts/stack-floor-twin.py` (`just zephyr stack-floor-twin`) re-measures
every row whose key is a template key on a board with a Renode twin. It runs
`nros new` for the template, then builds the image with the thread analyzer
and a 64 KiB main stack. It runs the image in the twin and reads the main
thread's peak. The build's own static walk comes from
`nros/stack-floor/report.json`, which the walker now writes (`--report`).
The lane fails when the peak is above the floor, and when
`bytes != peak - static`. Its message names the direction and prints the
re-measured row.

The build walks only when the image relinks, so the lane re-runs the build's
generated `check.cmake` before it reads the report. A table edit alone then
reaches the verdict. Measured: a JSON row set to −4,300 B failed as
"under-states by 64 B".

Acceptance: the lane runs every nucleo row and its verdicts are recorded
below. A row it finds stale is re-measured in the same change. The
self-test runs on the fast line, inside `check stack-floor-table`.

First run (2026-11-13). Renode is deterministic: the C talker's main thread
read the same peak on all 14 rounds, and at both its own 16 KiB stack and the
lane's 64 KiB.

| row | twin peak | static | row bytes | peak − static | verdict |
| --- | ---: | ---: | ---: | ---: | --- |
| `action-server/rust/zenoh@nucleo-f767zi-zephyr` | 30,256 | 21,780 | +8,476 | +8,476 | exact |
| `talker/rust/zenoh@nucleo-f767zi-zephyr` | 28,888 | 22,212 | +6,676 | +6,676 | exact |
| `talker/c/zenoh@nucleo-f767zi-zephyr` | 11,876 | 16,112 | −4,416 | −4,236 | **stale, unsafe by 180 B** |

The C talker's peak rose 180 B since 2026-11-10 while its walk did not move,
so the growth is on an indirect path the walk charges rather than follows
(issue 2402). Its old floor, 12,872 B, still held the peak, but only through
the margin. The row is re-measured to −4,236 B (floor 13,064 B, still under
the image's 16 KiB default, so `nros new` writes no `stack.conf`), and the
lane then reads it exact.

### W7 — Every indirect call is bound, and peaks are observations (issue 2402)

- **Status:** DONE (2026-11-14, #3788)

**Why.** Booted at its 26 KiB static floor, the mps2 bare-metal talker
overflowed the board's MPU guard. A gdb watchpoint found the peak path: four
indirect calls deep, at 31,848 B. `fold1` had charged the first of them a flat
9,520 B and walked nothing behind it.

**What changed** (`scripts/nros-stack-floor.py`, issue 2402's resolution has
the detail):

- **`--indirect bind`.** Every indirect site becomes call edges: by vtable
  slot, then by LLVM function type (the Rust codegen IR, via `llvm-dis`), then
  to every function C can hold. `[indirect.zenoh]` is `bind`.
- **`[[observed]]` rows replace `[[allowance]]`** under `bind`. A row makes
  the image measured, adds nothing to the floor, refuses a walk below its
  peak, and records the `static` that `nros new` stamps from
  (`recorded_floor`). `--validate-table` refuses an allowance under a `bind`
  rmw.
- **The twin lane** (`scripts/stack-floor-twin.py`) checks an observed row: it
  fails when the run is above the static walk or the floor.
- **The cmake roads pass `--cfi-elf`.** A frameless function the linked image
  does not define (dropped at link) is a named 0-byte leaf.

**Measured** (bind static, observed peak, floor = static + 10 %):

| image | static | peak | floor | stack |
| --- | ---: | ---: | ---: | ---: |
| mps2 bare-metal Rust talker | 51,240 | 31-32 KiB (MPU guard bisect) | 56,368 | 256 KiB default |
| nucleo Rust action server | 64,712 | 30,256 | 71,184 | `nros new` stamps 71,184 |
| nucleo Rust talker | 63,272 | 28,888 | 69,600 | `nros new` stamps 69,600 |
| nucleo C talker | 123,412 | 11,876 | 135,760 | `nros new` stamps 135,760 |

Each raised nucleo image fits the 384 KB RAM region (at most 81 % used). The C
talker's 10x comes from untyped C call sites (issue 2516). The 25 KB
action-client frame is counted in every image, even one that declares no
action client (issue 2517).

Acceptance: the mps2 walk is at or above its 32 KiB guard peak with no
allowance row; every nucleo row is an `[[observed]]` row whose static covers
its peak; `nros new` stamps the bind floor.

### W7b — The bound walk closes three holes in what it binds

- **Status:** DONE (2026-11-14, #3799)

**Why.** Review of W7's `bind` found three ways a site could reach a target
the walk never charged it with. Each makes the static walk LOWER than the
code can run, so the floor is not an upper bound.

- **(a) Rust calls to untyped C pointers.** A Rust site narrowed by function
  type dropped every function with no IR type: the C functions. A Rust site
  that calls a pointer C handed it (a zenoh-pico callback) could reach them.
  Untyped functions in the candidate set now join every slot-tier and
  type-tier target list.
- **(b) Copied table slots.** A vtable slot loaded and then stored, passed or
  returned as a value leaves the table. The slot's functions now count as
  escaped, so a site that calls the copy reaches them. A GEP the parser cannot
  resolve (a variable index, a global base) gives its load no slot.
- **(c) Nested tables.** A vtable inside a larger constant was recorded only
  at its offset in the outer aggregate. Slots are now recorded relative to
  every enclosing aggregate.

**Measured** (bind static, floor = static + 10 %):

| image | W7 static | W7b static | W7b floor | peak |
| --- | ---: | ---: | ---: | ---: |
| mps2 bare-metal Rust talker | 51,240 | 90,200 | 99,224 | 31-32 KiB |
| nucleo Rust action server | 64,712 | 76,624 | 84,288 | 30,256 |
| nucleo Rust talker | 63,272 | 72,528 | 79,784 | 28,888 |
| nucleo C talker | 123,412 | 127,948 | 140,744 | 11,876 |

Fresh `nros new` + `nros build` of each nucleo template stamps the floor and
holds it as measured; RAM is 84 % (action server), 79 % (Rust talker) and
78 % (C talker) of the 384 KB region. Two C talker projects walked 127,852 B
and 127,948 B: the walk reads unlinked copies of `nros_c`, and which one a
site reaches varies with the project path (issue 2521). The row records the
higher.

Acceptance: the self-test catches a mutation of the untyped rule and of the
leak rule; every `[[observed]]` static is the fixed walk's; `nros new` stamps
the fixed floor and each nucleo image fits its RAM.

### W7c — The walk reads only the bitcode the link used (issue 2521)

- **Status:** DONE (2026-11-14, #3808)

**Why.** Two `nros new` C talkers from one template walked 127,852 B and
127,948 B, and the stamp records one walk, so a project could fail its own
build by a few bytes depending only on its path. The walk read every Rust
module under `--bitcode-dir`: another cargo lane's build of the same crate,
an rlib beside a staticlib. Which unlinked copy a site reached depended on
the crate hashes.

**What changed** (`scripts/nros-stack-floor.py`):

- The link map's Rust codegen units (`<unit>.rcgu.o`, member or loose) pick
  the bitcode: a module whose unit the link did not load is left out, and a
  unit found twice with the same bytes is walked once. A fat-LTO dir's merged
  module is always kept.
- `--sysroot` takes the rlibs the link used, by crate hash, across the
  installed toolchains, for the crates no `--bitcode-dir` supplies. A fresh
  Zephyr Rust project links `stable`'s sysroot, not the pin (issue 2546); the
  walk had read the pinned toolchain's bitcode for it.

**Measured** (three projects per template at three paths walk identical
bytes; floor = static + 10 %):

| image | W7b static | W7c static | W7c floor | peak |
| --- | ---: | ---: | ---: | ---: |
| mps2 bare-metal Rust talker | 90,200 | 90,200 | 99,224 | 31-32 KiB |
| nucleo Rust action server | 76,624 | 76,000 | 83,600 | 30,256 |
| nucleo Rust talker | 72,528 | 72,240 | 79,464 | 28,888 |
| nucleo C talker | 127,948 | 104,180 | 114,600 | 11,876 |

A fourth fresh `nros new` + `nros build` of each nucleo template stamps the
new floor and holds it as measured; RAM is 84 % (action server), 79 % (Rust
talker) and 72 % (C talker) of the 384 KB region.

Acceptance: two `nros new` projects from one template at different paths
walk to the same bytes; every `[[observed]]` static is the new walk's.

### W7d — C call sites are typed, and the walk is a deterministic heuristic (issues 2516, 2550)

- **Status:** DONE (2026-11-14, #3825)

**Why.** A C indirect call went to every function C can hold (issue 2516).
While measuring the fix, the walk's depth turned out to depend on callee
order: the bound graph has one large cycle, and `worst_path`'s cache
under-states there (issue 2550). Ruled 2026-11-14: the floors stay; docs say
"heuristic floor"; the walk is deterministic and takes the deepest of a
fixed set of orders until an exact search lands.

**What changed** (`scripts/nros-stack-floor.py`, `cmake/NanoRosStackFloor.cmake`):

- **C call-site types.** `--compile-commands` (the cmake road passes the
  build's `compile_commands.json`): each linked C TU is compiled again by
  clang to bitcode, using the build's defines, forced includes, target flags
  and GCC's own ordered include search. Clang's builtin headers replace GCC's.
  - A C function's machine sites bind to the functions C can hold whose
    coarse type (per-argument class) matches a site in its own body or in a
    same-TU function it reaches (what GCC may inline). Typed C functions join
    a typed Rust site by coarse type.
  - A TU clang cannot compile leaves every function its GCC object defines
    bound as before. That is zpico.c, because clang 14 refuses
    `__atomic_store_n` on `_Atomic(bool)*`.
  - A host with no clang at all has no C IR, so every C site keeps every
    function C can hold and the walk comes out about 45 KB high. Ruled
    2026-11-15 (follow-up): such an image is UNMEASURED, never refused. The
    build warns "unmeasured: install clang to check this image's stack" and
    passes, and the book's apt lines and the starter image install clang.
- **Two holes closed.**
  - A function the Rust IR only DECLARES (a C function Rust calls) kept no
    machine sites.
  - An inline-asm branch (Zephyr `arch_switch_to_main_thread`'s `blx r3`) was
    not a site.

  Both now bind as C sites.
- **Deterministic order, deepest of 8.** Callees are ordered by name with
  Rust crate hashes removed. The reported depth is the deepest over
  `WALK_ORDERS` (0 = sorted, 1-7 = seeded hashes).

**Measured** (four `nros new` projects per template at four paths walk
identical bytes; floor = static + 10 %):

| image | W7c static | W7d static | W7d floor | peak |
| --- | ---: | ---: | ---: | ---: |
| mps2 bare-metal Rust talker (no compile commands) | 90,200 | 96,680 | 106,352 | 31-32 KiB |
| nucleo Rust action server | 76,000 | 71,352 | 78,488 | 30,256 |
| nucleo Rust talker | 72,240 | 69,776 | 76,760 | 28,888 |
| nucleo C talker | 104,180 | 104,840 | 115,328 | 11,876 |

Without C types, the same 8-order walk reads 85,208 / 81,960 / 140,252 on
the three nucleo images, so the C types are what keep these floors in RAM.

A fresh `nros new` + `nros build` of each nucleo template, through the cmake
road with `--compile-commands`, stamps the new floor and holds it as
measured; RAM is 82 % (action server), 78 % (Rust talker) and 72 % (C
talker) of the 384 KB region.

Acceptance: same graph, same bytes, at every project path; the self-test
pins the case where sorted order under-states (112 vs 121 B); every
`[[observed]]` static is the new walk's; each nucleo image fits its RAM.

### W7e — zpico.c is typed too, and the SCC step is parked (issue 2550)

- **Status:** DONE (2026-11-15, #3869)

**Why.** W7d left zpico.c's 96 functions untyped, because clang 14 refuses
GCC's `__atomic_*_n` on an `_Atomic bool`. Untyped functions join every
site, and zpico.c's handlers (`sample_handler`, `query_handler`, ...) were
the targets that all 243 bound callers inside the SCC shared.

**What changed:**

- `zpico.c` accesses its `_Atomic bool` fields with C11
  `atomic_load_explicit` / `atomic_store_explicit`. The semantics are the
  same (seq-cst), and clang accepts it.
- The walker dedupes `--compile-commands`. The cmake road passes one, and a
  second copy compiled every TU twice.

**Measured** (floor = static + 10 %):

| image | W7d static | W7e static | W7e floor | peak |
| --- | ---: | ---: | ---: | ---: |
| mps2 bare-metal Rust talker | 96,680 | 95,420 | 104,968 | 31-32 KiB |
| nucleo Rust action server | 71,352 | 68,608 | 75,472 | 30,256 |
| nucleo Rust talker | 69,776 | 67,672 | 74,440 | 28,888 |
| nucleo C talker | 104,840 | 99,140 | 109,056 | 11,876 |

A fresh `nros new` + `nros build` of each nucleo template stamps the new
floor and holds it as measured; RAM is 82 % (action server), 78 % (Rust
talker) and 70 % (C talker) of the 384 KB region.

**Parked (ruled 2026-11-14, option (c)).** Typing every C TU does not
break the SCC: it stays at 962 / 970 / 2,037 functions, against 24 on
direct edges alone (issue 2550 has the numbers). So the exact search
waits for field- and parameter-sensitive binding. That is a new item,
designed in this doc before any code. The 8-order heuristic stays the
floor.

Acceptance: every linked C TU compiles with clang; every `[[observed]]`
static is the new walk's; each nucleo image fits its RAM.

### W7f — Field- and parameter-sensitive binding (issue 2550 step 3)

- **Status:** DROPPED (2026-11-22), at Checkpoint 2 (see "Checkpoint 2
  result" below). It was first DROPPED (2026-11-16) at checkpoint 1, before
  any solver work, because under half of the indirect sites bound through a
  trusted channel. It reopened on 2026-11-22 as W7f.0-W7f.3 and
  Checkpoint 2. W7f.0-W7f.2 raised the resolved share to 67-71 % of C
  sites, but binding them leaves the reachable SCC at about 2,000
  functions, so no exact search is affordable. The classifier and the
  measurement mode stay in the tree; the floors stay the accepted
  heuristic.

**Why.** Typing every call site does not break the walk's cycle: the bound
graph's SCC stays at 962 / 970 / 2,037 functions against 24 on direct edges
alone (issue 2550). A coarse type such as `void(ptr)` matches hundreds of
functions, so a container's `elem_clear` call reaches every destructor-shaped
function in the image, and those reach the API, which reaches the containers
again. The exact, order-independent search (issue 2550 step 3) needs a graph
whose cycles are real, so the binding must say WHICH functions a site can
hold, not only which shape.

**Idea.** A function pointer reaches a call site through one of two
channels. Track both, per site, from the IR the walk already reads (Rust
bitcode, clang IR of the C):

1. **A struct field.** The site loads its callee from field F of struct type
   T (`load ptr, gep %T, 0, F`). The site can hold only the functions some
   code STORES into (T, F): a `store ptr @fn, gep %T, 0, F`, or a constant
   initializer of a T whose field F is `@fn`. Example: zenoh-pico's
   `_z_closure_sample_t.call` is stored `sample_handler` and
   `pending_get_reply_handler` in one place each, so a site calling
   `closure->call` reaches those, not every `void(ptr,ptr)`.
2. **A parameter.** The site calls a value that is the function's own
   parameter P. The site can hold what each direct caller passes at
   position P: a `@fn` argument directly, the caller's own parameter
   (followed transitively), or a field load (rule 1).
   Example: `_z_svec_clear(v, _z_foo_elem_clear)`.

Each (T, F) and each (function, P) becomes a node in a small points-to
problem, solved to a fixed point (sets only grow).

**Which IR form the parameter channel reads.** The walk reads two IR
forms, and the channel handles both:

- **SSA parameters.** Rust bitcode is optimised, so the call's callee
  operand is the function argument `%P` itself. That counts as the
  parameter. A `phi` or `select` counts only when every incoming value is
  trusted.
- **-O0 allocas.** The C IR is clang `-O0`, so `%P` is first stored to an
  alloca and the call loads it back. That load counts as the parameter
  only if:
  - the alloca has exactly one store, of `%P`, in the entry block;
  - every other use of the alloca is a plain load;
  - the alloca's address never escapes (it is not passed, stored, cast or
    GEP'd).

  An alloca that fails any of these is untrusted, because a second write
  could hold anything.

The field channel's loads are the same in both forms: a `gep %T, 0, F`
followed by a load.

**The fallback rule (what keeps it sound).** A channel is TRUSTED only if
every way a value enters it is one of the forms above. Any other entry makes
the channel UNTRUSTED, and its sites keep today's binding (coarse type, then
everything C can hold). An entry is anything that writes the slot or passes
the argument:

- a store of a value that is not `@fn`, a trusted field load or a trusted
  parameter (a value loaded from memory of another type, a phi/select of
  mixed origins, an integer-to-pointer cast, an `inttoptr`);
- a write through a pointer whose static type is not T at that offset: a
  `memcpy`/`memmove`/`memset` whose destination is a T or contains a T (a
  memcpy from another T is allowed: it copies trusted fields), a store
  through an `i8` GEP, or a store through a pointer cast from another type;
- the address of field F (or of the whole T) ESCAPING: passed to a function
  the walk has no IR for, stored somewhere, or returned. Whatever receives it
  can write the field.
- for a parameter: an indirect call to the function (its callers are then
  not all direct), or the function's address escaping at all.

Rust is handled the same way, with one more trusted form: the RMW and `dyn`
vtables are already bound by slot (W7), so a field that is itself a vtable
pointer keeps its slot binding.

**What it does not try.** No flow sensitivity (a field holds the union of
everything ever stored), no heap shape, no context sensitivity beyond the
direct-caller step. A channel the rules cannot prove stays at today's
binding, so the result is never looser than now.

**Measure in this order, and stop early.**

1. **First, before the solver exists:** the share of indirect sites that
   become trusted. The channel classification above needs no fixed point,
   so this is a cheap pass.
   - Report it per image (the three nucleo templates and the mps2 talker),
     for the sites inside the reachable SCC.
   - Break it down by the zenoh-pico containers that pass `void*`-cast
     callbacks (`_z_svec`, `_z_list`, `_z_slist`, `_z_hashmap` and the
     closure types), since those are expected to be the hard cases.
   - If the share is low, stop there and report, before building the
     solver. "Low" means under half of the SCC's sites. That threshold is
     this item's call, and the review may move it.
2. The reachable SCC with and without the new binding, on the same images.
3. The exact search's node count once the SCC is small, against a budget.

**Cost and fallback.** This is multi-day work: the IR pass, the solver,
the self-test mutations and the measurements. The fallback is the floor
accepted on 2026-11-14 and in force today, the deepest of 8 fixed orders.
A shortfall at any step therefore ships nothing worse than now: the binding
lands only where it is proven, and the floors stay as recorded until an
exact search finishes under its budget.

**Checkpoint 1 (2026-11-16): the trusted share, measured.** A throwaway
prototype classified every indirect call site in the IR the walk reads, on
the four measured images built from main. The prototype was deleted after
the measurement.

- **IR form.** Rust is rustc's optimized bitcode. There is no choice there:
  it is already SSA, and fields are byte-offset GEPs on opaque pointers, so
  only the parameter channel applies to Rust. C is clang `-O0` with
  `optnone` stripped, then `mem2reg`. That keeps struct-typed GEPs (clang 14
  emits typed pointers) for the field channel and turns parameters into SSA
  values for the parameter channel. It does no inlining, so the IR's
  functions stay one-to-one with GCC's. `-O1` and above would inline and
  rewrite the GEPs. The parameter forwarding `mem2reg` does is simple enough
  to do in the walker, so no `opt` dependency is needed.
- **Share.** A site counts as trusted when its channel is trusted and holds
  at least one known function. Rust sites at a vtable slot are already bound
  by W7 (663 of 733, 377 of 411 and 1,007 of 1,107) and are left out:

  | image | C sites | Rust sites not at a vtable slot | combined |
  | --- | --- | --- | --- |
  | nucleo C talker | 138 / 332 (41.6 %) | 11 / 70 | 149 / 402 (37 %) |
  | nucleo Rust talker | 165 / 361 (45.7 %) | 6 / 34 | 171 / 395 (43 %) |
  | nucleo action server | 165 / 361 (45.7 %) | 6 / 35 | 171 / 396 (43 %) |
  | mps2 bare-metal talker | no C IR | 0 / 100 | about 0 % |

  Where a site is trusted, its target set is small: a median of 1 function,
  17 at most.
- **Where the misses go** (nucleo C talker):
  - 109 sites have a trusted channel with no store found. Most are the
    prototype skipping nested constant initializers, which is how Zephyr's
    device-API tables (`gpio_driver_api`, `fs_file_system_t`, `init_entry`)
    are filled. A few channels have no direct caller in the IR at all (the
    output callback of `z_cbvprintf_impl`).
  - 77 sites are untrusted. 46 of them are two zenoh-pico structs,
    `_z_delete_context_t` (35) and `subscriber_entry_t` (11), copied whole
    through ABI-coerced struct returns (a `[2 x i32]` store onto the struct),
    which the rules count as an opaque write.
  - The mps2 bare-metal image has no C IR: its zenoh-pico is built by cc-rs,
    which writes no compile database, so every C site there keeps today's
    binding whatever this item does.
- **Why it stopped.** The two extensions below could lift C to an upper bound
  of about 75 % (about 60 % combined), at roughly 2-3 days before the next
  checkpoint. The share does not decide the outcome, though: one untrusted
  coarse-type C site on the cycle (`void(ptr)`) can keep the SCC large, and
  the SCC is what the exact search needs small. Against an accepted floor that
  no longer moves with the checkout's path or the project's name, that payoff
  is too uncertain.
- **Reopening conditions.** All three:
  1. the field channel reads nested constant initializers;
  2. a return-value channel, so a whole-struct copy of a T that a function
     returns stays trusted through ABI coercion;
  3. C IR for cc-rs builds, so a bare-metal image's C is typed at all.

  Then re-measure the share and the SCC before any solver work.

**Checkpoint 2's bar, set 2026-11-22 BEFORE measuring.** Written here first,
so the result cannot move it. The measurement mode binds each RESOLVED site
(W7f.0-W7f.2's classifier, `--level 2`) to its channel's set and leaves
every other site at today's binding. It changes no shipped floor.

- **Images:** the nucleo C talker and the nucleo Rust talker (the mps2
  bare-metal image has no C IR until W7f.3).
- **Size:** the largest strongly connected component reachable from the
  root, after the binding, is at most **300 functions** on each image
  (against 962 / 970 / 2,037 on direct plus type binding, issue 2550).
- **Search cost:** the exact search (the deepest SIMPLE path from the root,
  exhaustive inside each SCC) finishes within **10^7 node expansions and
  120 s** on this host, on each image. Both are reported, measured, before
  and after the binding.
- **Verdict:** either bound failing on either image STOPS W7f before any
  solver work. W7f.3 is then not built, and the floors stay the accepted
  heuristic, the deepest of 8 fixed orders. Passing both on both images
  reopens the solver item, with W7f.3 for the bare-metal image.

**Checkpoint 2 result (2026-11-22): STOP.** Both bounds fail on both images.

| image (root) | largest reachable SCC: today | with resolved sites bound | bar | exact search |
| --- | ---: | ---: | ---: | --- |
| nucleo C talker (`main`) | 2,255 | 2,155 | 300 | budget out at 10^7 expansions, before and after (8.8 / 9.6 s) |
| nucleo Rust talker (`rust_main`) | 1,093 | 994 | 300 | budget out at 10^7 expansions, before and after (12.8 / 10.3 s) |

- **What was bound.** Every RESOLVED site (W7f.0-W7f.2's classifier at
  level 2) was bound to its channel's set, an empty set included. A caller
  keeps today's edges if ANY of its sites is unresolved, so the bound graph
  is never looser than today's. That re-bound 102 of the 724 callers with
  indirect sites on the C talker, and 93 of 400 on the Rust talker.
- **Why it falls short.** The share is 67-71 % of C sites (W7f.2), but the
  roughly 30 % left keep their coarse type binding. Since one unresolved
  site keeps its whole caller's edges, the cycle stays at about 2,000
  functions. Shrinking it 7x would take more than the channel rules can
  read: the unresolved sites are loads from memory the rules do not place,
  phi/select merges, structs reachable across Rust<->C, and copies from
  untyped memory.
- **Verdict, as set before the run.** W7f stops here. W7f.3 is not built,
  and the floors stay the accepted heuristic, the deepest of 8 fixed orders.
  Read them as what they are: lower bounds on the worst order, held safe by
  the measured peaks.
- **What is kept.** The classifier (`--classify-sites`, `--level 0-2`) and
  the exact search with its budget (`NROS_STACK_W7F_CHECKPOINT`). Both are
  self-tested in the walker's `--self-test`, so a later reopening
  re-measures in one run.

**Acceptance.**

- Every site is either bound through a trusted channel or keeps today's
  binding.
- A self-test catches mutations of each untrusting rule (a memcpy into T, an
  escaping field address, an unknown store).
- Every observed peak stays covered.
- The SCC shrinks enough for the exact search to finish under its budget.
  If it does not, this item reports by how much it fell short.

### W8 — A recorded static that drifts is caught, not found by accident

- **Status:** DONE (2026-11-20)

**Why.** The mps2 bare-metal talker's row said 95,420 B while its walk read
100,660 B. Two board commits on main (phase-553 W6, issue 2555) moved it,
and nothing noticed. It turned up only because issue 2546 re-measured every
row by hand. Its build still said "holds": the board's 256 KiB default is far
above either number, and CHECK refuses only a stack below the floor. A floor
table nobody re-measures records the tree as it was, not as it is.

The existing lanes cannot see this:

- The twin lane (W6) compares the run's peak with the walk. For an
  `[[observed]]` row it never compares the fresh walk with the row's
  `static`.
- It covers only rows with a Renode twin, so the mps2 row (QEMU) is outside
  it.
- No workflow runs it; `just zephyr stack-floor-twin` is manual.

**What.** A walk-only drift check. It runs no twin: it builds each
`[[observed]]` image and compares `nros/stack-floor/report.json`'s depth
with the row's `static`.

- **Rows.** Every `[[observed]]` row. A template key gets a fresh
  `nros new` + `nros build` outside the checkout (the user's road, which is
  how issue 2546 was found). A bringup key gets `nros build` of the in-tree
  example that declares it, located through the fixtures manifest, never a
  hand-written path.
- **Verdict.** The walk is deterministic (the max over 8 seeded orders, the
  same bytes at every project path, W7c/W7d), so equality is checkable.
  - Up by any amount: FAIL. A template's stamped stack is then below its
    walk, so a fresh project refuses to build (the state 2546 found on both
    Rust templates).
  - Down by more than 2 %: FAIL. The floor wastes RAM and no longer
    describes the tree.
  - Down by less: a note.
  - The message names the row, the direction, both numbers and the commands
    that re-measure it (edit the row, `--sync-json`, `--validate-table`).
  - **Superseded by W9d** (issue 2400 Ruling (C), 2026-11-18): only a rise
    of more than `drift_rise_pct` over the recorded max fails, any fall is a
    note, and a template's stamp carries the tolerance.
- **Where it runs.** A nightly step on a Zephyr-provisioned runner: the
  three nucleo images need the Zephyr SDK, and the mps2 image needs only
  the cargo road. Not the merge lane: four image builds cost minutes, and a day
  is soon enough to catch a drift. The step is a CI-owned gate, so
  `check-default-gates-run-somewhere` sees it.
- **Self-test** on the fast line, inside `check stack-floor-table`. A row
  edited up, edited down by 3 %, and edited down by 1 % give FAIL, FAIL
  and note.
- **The twin lane follows.** W6's observed-row verdict
  (`verdict_observed` in `scripts/stack-floor-twin.py`) also compares the
  build's walk with the row's `static`, by this rule and the same helper,
  so the two lanes cannot disagree about one row. The lane is not retired
  in favour of W8: only a run sees a peak that rises past a walk that did
  not move, which is how W6 found the C talker's 180 B.

Acceptance:

- Run against today's main, the check reads every row exact, or names the
  row that drifted and the change re-measures it.
- A row edited by hand in a branch turns the step red, naming that row.
- The nightly's first run is linked here.

**Landed (2026-11-15), nightly run pending.** `scripts/stack-floor-drift.py`
(`just zephyr stack-floor-drift`), the `stack-floor-drift` job in
`nightly.yml`, `static_drift` in the walker (the twin lane's
`verdict_observed` uses it too), and both self-tests inside `check
stack-floor-table`. A build that refuses still walked, so its fresh report is
the answer: a stack below the floor is the refusal this check predicts.

First run against main (2026-11-15) named three drifted rows. The nucleo C
talker's walk had ROSEN past its row (99,140 -> 100,956 B), so a fresh `nros
new` C talker refused to build: the template stamped 109,056 B under a
111,056 B floor. The cause was not a commit. One C talker build just before
and one at the zenoh-pico bump a5e0439885 walked 99,188 and 99,196 B, and
both already refused, so the bump moved the walk 8 B. What moved it was the
project's NAME: the walk is a heuristic on a cyclic graph (issue 2550), its
callee order was keyed on symbol names, and the project's name reaches them
(`__nros_c_component_<name>_node_configure`). One tree, four names: 100,956 B
for three, 106,884 B for `c_after`.

So W8 also masks the project's name out of the order key (`--name-token`,
the workspace directory's name, on the cmake and cargo roads; self-test: three
names, one walk, and the mask removed as a control). Every name now walks the
same. The cut is still arbitrary, so an `[[observed]]` row gains `walk_floor`,
the largest walk the image was seen to have, and its floor never drops below
it (ruled 2026-11-15).

Re-measured on the masked walk:

| row | recorded | walk | `walk_floor` | floor |
| --- | --- | --- | --- | --- |
| nucleo C talker | 99,140 | 99,196 | 106,884 (`c_after`) | 117,576 |
| nucleo Rust action server | 68,752 | 68,776 | | 75,656 |
| nucleo Rust talker | 67,688 | 65,856 | 67,320 (`drift_talker_rust`) | 74,056 |
| mps2 bare-metal talker | 100,660 | 99,340 | | 109,280 |

With the mps2 row edited by hand to 97,056 B (in a copy of the table) the
check failed naming that row.

**The merge-lane gap.** No merge lane builds an image the table records, so
a change that moves a walk (a pin move, a board commit) lands green. The lane
that would catch one is the merge queue (`merge_group`) running this check's
mps2 row alone: the cargo road, no Zephyr SDK, 15-77 s measured here. It
would have caught the mps2 row's own drift (100,660 -> 97,064 B) the day it
landed. It cannot see a nucleo template's walk; the full check (four rows,
Zephyr SDK, ~5 min warm, more cold in a fresh container) stays nightly. Built
in the follow-up below.

**Follow-up (2026-11-15): the checkout path, and the merge queue.** Building
the merge-queue step found the walk still moved with the checkout's PATH: one
commit walked the mps2 talker 99,340 B in one worktree and 96,368 B in another.
A Rust v0 symbol's back-reference (`B<base62>_`) is a byte offset into the
symbol, so it shifts when a crate hash before its target changes length, and
the order key still carried it after the hash strip (`...KB1H_` in one tree,
`...KB1I_` in the other). The order key now reads each v0 name with every
back-reference inlined and every crate disambiguator and the instantiating
crate dropped (`_canon_v0`). A name it cannot parse falls back to the hash
strip. It reads all 2,615 v0 symbols of both images. Names that are still equal
after that (copies of one generic, numbered `.276` and `.278` by LLVM in one
checkout and the other way round in the next) are ordered by their frame and
their callees' canonical names, never by the raw name.

At one commit in two worktrees, three rows then walk identically. The
fourth does not, and the walker is not the cause: the nucleo action server's
`install_in_with_launch_params<FibonacciServer>` compiles to a 7,728 B frame in
one checkout and 7,736 B in the other. So the drift rule was amended (ruled
2026-11-15): a rise FAILS only above max(`static`, `walk_floor`), which is
what the stack is sized from. A rise within `walk_floor` is a note naming both
numbers. A row whose walk differed between checkouts records the larger walk as
`walk_floor`, with reason "codegen differs by checkout path". The fall rule
(more than 2 % fails) is unchanged, and no floor drops.

Re-measured on the inlined order key:

| row | recorded | walk | `walk_floor` | floor |
| --- | --- | --- | --- | --- |
| nucleo C talker | 99,196 | 99,464 | 106,884 (`c_after`) | 117,576 |
| nucleo Rust action server | 68,776 | 69,264 | 69,272 (checkout path) | 76,200 |
| nucleo Rust talker | 65,856 | 66,568 | 67,320 (`drift_talker_rust`) | 74,056 |
| mps2 bare-metal talker | 99,340 | 103,252 | | 113,584 |

The mps2 floor fits the board's default 256 KiB stack.

The merge queue (`merge_group`, gate.yml `check-template-copy-out`, shard 2)
now runs `just zephyr stack-floor-drift --only
qemu_bsp_talker_bringup@mps2-an385-baremetal` in its own `run:` block, with a
10-minute timeout. That job already provisions the CLI, the resolver,
zenoh-pico and the board's pinned arm-none-eabi-gcc, so the step resolves only
what its job builds (`check-lane-contracts` and
`check-default-gates-run-somewhere` both pass). The four-row check stays
nightly. The job sets `CARGO_PROFILE_*_DEBUG=0` to save disk, and debuginfo
moves the walk (103,252 B with it, 101,368 B without, measured here), so the
step builds the row as a user does, with those unset. Measured on the hosted
runner (`workflow_dispatch` run 43709402120, ubuntu-22.04, the CI image, Ubuntu
clang 14.0.0): the step took 138 s and walked 103,252 B, the number the two
local worktrees walked. The run before it, still at debuginfo 0, walked
100,684 B and failed on the fall rule.

**Done (2026-11-20): the first green nightly.** Nightly run
[44678975217](https://github.com/NEWSLabNTU/nano-ros/actions/runs/44678975217),
job "stack-floor drift (observed + drift rows)": `5 row(s), 0 failed,
5 note(s)`. It walked all five rows, including the two nucleo Rust rows
that #4137 provisioned the targets for:

- `action-server/rust/zenoh@nucleo-f767zi-zephyr`
- `talker/rust/zenoh@nucleo-f767zi-zephyr`
- `qemu_bsp_talker_bringup@mps2-an385-baremetal`
- `talker/c/zenoh@nucleo-f767zi-zephyr`
- `talker/c/zenoh@mps2-an385-freertos` (`[[drift]]`)

### W9 — One stack tool for four gaps: frames from the compiler, builtins by toolchain, edges from the objects, and a band (issues 2460, 2550, 2688, 2693)

- **Status:** OPEN (designed 2026-11-18; issue 2400 Ruling (C), which changes
  W8's drift rule, was ruled by the user on 2026-11-18)
- **Issue:** [issue 2693](../issues/2693-stack-floor-check-off-on-tiarmclang.md)

**Why.** Four open issues are one defect: the walk takes a number from
somewhere other than the build it is measuring, so it is right only for the
build where that number was read.

- **Hand-read frames are a fact about flags, not targets** (issue 2460).
  `zpico-sys`'s `platform_aliases.c` is built by cc-rs with no
  `-fstack-usage`, so its five functions carry `[[policy]] kind = "frame"`
  rows read off one Cortex-M7 build. On thumbv7m the same source costs 4 B
  more (the frame pointer is kept), so a row keyed by `target` is silently
  low under other flags.
- **Builtins have no frame at all** (issue 2460). `__aeabi_mem*`, `memcpy`,
  `memset`, `memmove`, `memcmp` and `strlen` come from a `compiler_builtins`
  or `libgcc`/newlib that carries no `.su` and, for the prebuilt rlib, no
  bitcode. The walk refuses, correctly, but nothing can make it measure.
- **One toolchain has no call graph** (issue 2693). TI Arm Clang writes
  GCC-format `.su` frames and rejects `-fcallgraph-info`, so its images run
  with the check OFF.
- **The walk's number is one cut of a band** (issues 2550, 2688). Under the
  bound graph's large SCC, depth depends on callee order. The C talker's SCC
  holds about 2,000 functions and 310 KB of frames, so an unrelated change
  that moves names moves the walk by about ±4 KB. Issue 2688 measured main
  walking 130,000 B in CI and 134,824 B on a developer host, against a
  recorded 130,424 B. Both are honest walks; they are different cuts.

**Design.** One rule for each of the walk's inputs.

1. **Frames: the compiler that built the code states them.**
   - Rust: `llc --stack-sizes` over the linked bitcode, as now.
   - C and C++, every compiler (GCC, clang, tiarmclang): `-fstack-usage`
     `.su`, for EVERY C/C++ compile in the link closure. That includes cc-rs
     builds (`zpico-sys`): the build scripts add the flag when the stack
     floor is on, through the same helper that W7d's `--compile-commands`
     path uses, never per crate. Issue 2692 (cc-rs builds skip the arch
     profile) is the same seam and lands first or together.
   - `.debug_frame` CFI of the linked image stays as the last source, for a
     function no object states.
   - The `[[policy]] kind = "frame"` rows retire. `--validate-table` refuses
     a new one.
2. **Builtins: measured once per toolchain identity, from that toolchain's
   own objects.** A committed table, `config/stack-builtins.toml`, whose key
   is the toolchain IDENTITY: the compiler's exact version string, the target
   triple, and the flags that change frames (opt level, frame pointer,
   thumb/arm, float ABI). It is never keyed by target alone. Its rows come
   from a recipe (a new recipe, named in W9b) that reads the
   toolchain's own archive (`libcompiler_builtins-*.rlib` from the pinned
   sysroot, `libgcc.a`/`libc.a` from the pinned GCC), by CFI where the
   objects carry it, and by prologue decoding otherwise. A row is never
   typed by hand: `--validate-table` checks each row's `source` names the
   archive and its hash.
   - A key the table does not hold is a REFUSAL naming the key and the
     recipe that adds it. It never falls back to a near key.
   - A link whose builtins came from an archive no installed toolchain holds
     (issue 2460's note) is the same refusal, naming the archive.
3. **Edges: the linked objects, on every road.** Direct edges come from
   disassembling the objects the link used (`llvm-objdump -d`, as
   `load_object` does now). That works on any ELF the pinned LLVM can read,
   tiarmclang's included, so GCC's `.ci` becomes a cross-check, not an input.
   Indirect sites keep W7's binding from IR: Rust bitcode, and clang IR of
   the C. A C TU with no IR (tiarmclang, until it can emit IR, or a host with
   no clang) binds its sites to every function C can hold, as W7d rules. The
   image is then UNMEASURED, so it warns and is never refused.
4. **Missing input is a named refusal, never a 0.** The refusal already
   names each function with no frame. It now also names, per function, the
   sources tried (`.su`, llc, CFI, builtins key) so the remedy is readable.
5. **The walk reports a band, and a row records its top.** The walk runs N
   callee orders (W7d's 8 today). It reports `min`, `max` and the order that
   gave each. `static` is the band's max. W8's `walk_floor`, "the largest
   walk the image was seen to have", folds into the same field: a row records
   the largest max it has been seen to walk, with each environment that
   produced it.
   - **N is measured, not chosen.** Checkpoint 1 below walks each
     `[[observed]]` row at 8 and at 64 orders, at main and at five unrelated
     merged PRs. It records how far each tree's max moves between PRs at each
     N. If 64 orders still leaves a tree-to-tree spread over 2 %, the item
     stops and reports that, instead of picking an N.
   - **The environment is part of the walk.** A row records the toolchain
     identity (point 2's key) it was walked under. A walk under a different
     identity is reported beside the row and is never compared with it. That
     is issue 2688's host-vs-CI split: different `clang`, different
     debuginfo, different bytes.
6. **The drift rule follows the band** (issue 2400 Ruling (C), which
   supersedes W8's rule):
   - the new max more than 2 % above the recorded max: FAIL, naming the row,
     both numbers and the re-measure commands;
   - a rise of 2 % or less: a NOTE;
   - any fall: a NOTE, never a failure, so a change that shrinks frames is
     never ejected from the queue. The row is lowered only by a re-measure
     someone commits.

   CHECK still refuses any stack below the floor, whatever drift says. So a
   template's stamped stack carries the tolerance: `nros new` stamps
   `ceil8(ceil(max × 102 / 100) × (100 + margin) / 100)`, not the row's floor
   exactly. Otherwise a 1–2 % rise that drift only notes would make a fresh
   template project refuse to build (issue 2546's state).

**Steps, each its own pull request, in this order.**

- **W9a — Frames from the compiler.** `-fstack-usage` on cc-rs builds; the
  five `kind = "frame"` rows retire. Acceptance: issue 2460's four
  mps2-an385 Zephyr leaves walk with no `z_*` in the refusal; the nucleo rows
  walk within their recorded band on thumbv7em, where the hand rows were right.
  - **Status: DONE (2026-11-21).** `nros_stack_floor_zephyr_cc_env`
    (`cmake/NanoRosStackFloor.cmake`) joins `-fstack-usage` (and, on GCC,
    `-fcallgraph-info=su`) into the target-scoped `CFLAGS_<triple>` /
    `CXXFLAGS_<triple>` rows `nros_cross_cc_env` already writes, on BOTH
    Zephyr cargo lanes (zephyr-lang-rust's, through `NROS_BOARD_FACTS_ENV`,
    and the C lane's `nros_cargo_build`). The five `z_*` frame rows are
    gone. Measured on the same builds with the change toggled (cc-rs `.su`
    hidden and the old table restored): nucleo `talker/c` walks 109,136 B
    against 109,132 B (+4 B, the real frames against the hand rows),
    `talker/rust` 69,616 B both ways. Rebuilt `cpp-port-minimal-publisher`
    on mps2-an385 (thumbv7m): no `z_*` in the refusal; what remains is
    libgcc's `__aeabi_dadd`/`dsub`/`l2d`, compiler_builtins' `mem*` and one
    C++ FFI function, which is W9b's. The drift run also found two reds
    already on main, both from phase-556 W13 and neither from this item:
    the nucleo `action-server/rust` image no longer fits RAM (handed to its
    owner), and `talker/rust` reaches libgcc's f64 helpers (W9b).
- **W9b — The builtins table.** The key, the recipe, the refusal, and rows
  for each pinned toolchain the `[[observed]]` rows use. Acceptance: issue
  2460's leaves print an UNMEASURED floor (walk + margin) instead of a
  refusal; a build with one flag changed (frame pointer) refuses, naming the
  key.
  - **Status: DONE (2026-11-21).** As built:
    - **The key is the archive's CODE KEY**, not a version string plus
      flags: a sha256 over each member's executable and relocation
      sections, by member and section name, so a different GCC, multilib or
      build is a different key by construction.
      - **Not the whole file's sha256, which W9b first used.** The toolchain
        store is built per host arch, so one library is different bytes on an
        x86_64 and an aarch64 host. arm-none-eabi 13.2's v7-m libgcc hashed
        c6a3bf92... and 8001f36d... with the same code and identical
        measured frames, and `check fast` went red on every aarch64 host
        (2026-11-21). The code key is one key for both.
      - The rows are arm-none-eabi-gcc 13.2 `thumb/v7-m/nofp` and the pinned
        Zephyr SDK 0.16.9's `thumb/v7e-m/nofp` and `thumb/v7-m/nofp` libgcc.
        0.16.8's two have the same code keys as 0.16.9's.
      - `--validate-table` checks the code key of an archive the host has,
        and skips one it does not.
    - **The recipe** is `just zephyr stack-builtins <archive>`
      (`scripts/lib/stack_builtins.py`): Thumb prologue decoding, the SUM of
      a body's stack decrements (an upper bound), plus the deepest chain of
      calls inside the archive, with jump-connected bodies (shared float
      tails, fall-through) one component. 202 of each libgcc's 235
      non-fixed-point functions are measured; the other 33 record why (a
      call through a register, or out to `abort`). GCC's fixed-point runtime
      (about 1,000 functions) is skipped, and a walk that reaches one says
      so. `__aeabi_cdcmple` measures 12 B, the hand-read row it replaces.
    - **The refusal** names, per function, the archive that defines it, its
      hash and the recipe. The "one flag changed" case is that refusal: a
      table without the link's archive refuses `talker/rust`'s
      `__aeabi_dadd`, naming `thumb/v7e-m/nofp/libgcc.a` and its hash.
    - **`kind = "frame"` rows are refused** by `--validate-table`; none is
      left.
    - Two more frame sources issue 2460's leaves needed: the Zephyr C++ FFI
      image staticlib now gets the stack-floor cargo rows (its bitcode was
      missing), and `compiler_builtins`' `#[naked]` routines that the link
      PLACED from the image's staticlib take their frames from those linked
      objects, by the same decoder.
    - Acceptance: `cpp-port-minimal-publisher` on mps2-an385 prints the
      UNMEASURED floor (170,284 B + margin). nucleo `talker/rust` walks again
      (69,648 B; re-recorded, the reach the stock node interfaces added);
      `talker/c` stays within its band.
- **W9c — The toolchain check (was: the band).** DONE (2026-11-22).
  - Checkpoint 1 (below): the spread across trees is 0.00 %, so no band is
    built and N stays 8 (ruling below).
  - **No per-row key.** Measured first: issue 2688's split no longer
    reproduces. At CI's commit `b28c0fbaca`, this host walked both C rows to
    the byte of CI's (112,064 and 112,184 B), with the same pinned GCC. A row
    key would guard a case that does not happen on a pinned toolchain.
  - **What was built instead (the manager's ruling):** `stack-floor-drift`
    compares what each image's build resolved with the index and west pins:
    the C compiler's and the Zephyr SDK's store versions, and the Zephyr
    tree's tag. A mismatch makes the row NOT VERIFIED through the skip
    ledger, naming both, and withholds PASS or FAIL. Each row prints its
    toolchain. No schema change.
  - Acceptance met: issue 2688's case, a host on another toolchain than the
    pins, reads NOT VERIFIED rather than FAIL. Measured on a host whose
    shared Zephyr workspace was at v3.7.0 against a v3.7.2 pin (so SDK 0.16.8
    against 0.16.9): both nucleo rows read NOT VERIFIED, naming the tag and
    the SDK; the FreeRTOS row, on the pinned GCC, was verified.
- **W7f — reopened (2026-11-22), in this order.** Each step re-measures and
  can stop with nothing shipped worse (W7f's fallback rule).
  - **W7f.0 — The site classifier, kept.** DONE (2026-11-22):
    `--classify-sites`, self-tested. On the C talker (C sites):

    | | Checkpoint 1 (2026-11-16) | W7f.0 |
    | --- | ---: | ---: |
    | trusted | 138/332 | 113/336 |
    | no store found | 109 | 107 |
    | untrusted | 77 | 116 |

    The difference is the memset/memcpy rule: W7f.0 counts an untyped mem
    op into a T as an untrusted write, which the prototype did not.
    Checkpoint 1's prototype was
    deleted, so its 37-43 % cannot be re-measured. Rebuild it as a
    self-tested pass of the walker (`--classify-sites`): the trusted share
    per image, and the misses broken down as Checkpoint 1's were.
    Acceptance: it reproduces Checkpoint 1's table on today's images, with
    any difference explained.
  - **W7f.1 — Reopening condition 1.** DONE (2026-11-22), `--level 1`,
    with the closed-world guards (Rust<->C reach, unseen externs, inline
    asm, untyped registration): resolved 62.8 % (C talker) and 66.6 %
    (Rust talker). The field channel reads nested
    constant initializers (Zephyr's device-API tables, `init_entry`: 109 of
    the C talker's misses). Acceptance: the share re-measured, and the
    stores found per struct.
  - **W7f.2 — Reopening condition 2.** DONE (2026-11-22), `--level 2`:
    resolved 67.3 % and 70.7 %. A return-value channel, so a whole T
    returned through ABI coercion (a `[2 x i32]` store onto the struct)
    stays trusted: zenoh-pico's `_z_delete_context_t` and
    `subscriber_entry_t`, 46 sites. Acceptance: the share re-measured.
  - **W7f.3 — Reopening condition 3, independent of .1 and .2.** DROPPED
    (2026-11-22) by Checkpoint 2's verdict, not built. C IR for
    cc-rs builds, so a bare-metal image's C is typed at all (cc-rs writes no
    compile database). Acceptance: the mps2 bare-metal image's C sites are
    classified.
  - **Checkpoint 2.** DONE (2026-11-22): STOP. The SCC goes 2,255 -> 2,155
    (C talker) and 1,093 -> 994 (Rust talker), against a bar of 300; the
    exact search runs out of its 10^7-expansion budget before and after.
    The 8-order walk on the re-bound graph moves 7.7 % and 3.9 %. What it measured: the share, AND the reachable SCC with the binding, on
    the same images. Stop and report before any solver if the SCC is not
    small enough for an exact search under a budget (the threshold is set at
    that checkpoint).
- **W9d — The drift rule (Ruling (C)).** DONE (2026-11-18).
  `static_drift` and its self-tests
  (up 3 %: FAIL; up 1 %: note; down 10 %: note); W8's nightly and
  merge-queue steps read the same helper. The stamp moves with it in the same
  pull request: `recorded_floor` in `nros new` (and its tests) stamps the
  tolerance. ONE number: the tolerance is a key in `config/stack-floors.toml`
  (`drift_rise_pct = 2`, beside `margin_pct`), read by both the walker's
  `static_drift` and the CLI's `recorded_floor`; neither holds a literal.
  W9d needs no band and can land before W9c, on today's single `static` and
  `walk_floor`. Added acceptance: a project stamped from a row still builds
  when the walk is the row's max + 2 %, and refuses at + 2.1 %, with the
  same table read by both sides (`a_stamp_holds_every_walk_the_drift_check_passes`,
  mutation-checked), and a row edited by hand to 3 % below the walk turns the
  step red. Issue 2688's host-vs-CI case moves to W9c, which adds the
  toolchain identity to a row.
- **W9e — The TI road** (issue 2693, home phase-575 W3). The TI toolchain
  file stops forcing `NROS_STACK_FLOOR OFF`; tiarmclang `.su` frames, object
  edges, builtins rows for its version string. Acceptance: an R5F image built
  with tiarmclang prints a floor, MEASURED or UNMEASURED by the rules above,
  instead of no check.

  An UNMEASURED TI image (warn, never refuse) is the intended end state,
  not a gap. The user ruled on 2026-11-17 that the TI board package is
  user-side, an out-of-tree board (phase-575). So no nano-ros lane runs a TI
  image, and nothing here can record the measured peak that would make one
  MEASURED. The board's owner can add that `[[observed]]` row for their own
  image.

**Checkpoint 1 (W9c), before any code.** For each `[[observed]]` row: the
walk at 8 and at 64 orders on several trees that differ from main only in
code the image links. The output is a table of max per tree per N, and the
spread across trees at each N. Stop and report if 64 orders leaves a spread
over 2 %. That would mean the band is not converging, and a gate cannot be
built on it until the SCC is cut (W7f's reopening conditions).

- **Corrected 2026-11-21, before measuring.** The first wording asked for
  five merged PRs "none touching `packages/`, `cmake/` or the table". Such a
  tree leaves every walk input byte-identical, so the walk is
  deterministically main's and the spread is 0 by construction: it would
  pass and measure nothing. The band exists because unrelated CODE moves
  names and so callee order (issues 2550, 2688).
- **The trees.** No commit has landed since the walk's inputs last changed,
  and an older tree predates them (W9a, W9b), which changes inputs and not
  only code. So each tree is main with ONE commit REVERTED, and the walk
  inputs stay main's: the walker, `config/stack-*`,
  `cmake/NanoRosStackFloor.cmake`, the CLI's `stack_floor.rs` and the
  Zephyr FFI hook.
- **The pick is mechanical.** The last five commits on main that change a
  `.rs`, `.c` or `.h` under `packages/{core,api,rmw,platform,boards,drivers}`
  outside `tests/`, touch none of those inputs, and revert cleanly. "Touches
  `packages/`" alone picked CLI and docs churn that cannot move an image.
- **One build per tree and row.** The walker's `NROS_STACK_WALK_ORDERS=64`
  and `NROS_STACK_WALK_PER_ORDER=1` print every order's depth, so one walk
  gives the max at 8 (orders 0-7) and at 64. Each image's ELF hash is
  recorded, so the table says how many trees changed the image at all.
- **The environment is this host's.** The host-vs-CI split (issue 2688) is
  the toolchain-identity measurement below, not this one.

**Checkpoint 1 result (2026-11-22).** Run on this host (x86_64, Zephyr SDK
0.16.8, arm-none-eabi 13.2-nros5). Base `86c9dd9d8f`, plus the nucleo board's
DTCM placement from issue 2790, without which the base's nucleo Rust template
does not link. Placement does not change the code the walk reads.

- **The five trees.** Main with one commit reverted each: `89779d8567`,
  `c82f9ebe77`, `2eea1cbbc4`, `498a175fce`, `9fecdfd146`. `66a6a73575` and
  `819174552a` were eligible but conflicted on revert, so the rule skipped
  them.
- **The spread across trees is 0.00 %, at N=8 and at N=64, on all four
  rows.** All six trees give byte-identical per-order depths. The test had
  power on at least one tree: reverting `9fecdfd146` (the parameter store
  sizing) changed both nucleo images (other ELF hashes), and the walk still
  did not move. The Rust image's ELF hash also differs between trees that
  share their code, so an image hash alone is not evidence of a code change.

  | row | max, N=8 | max, N=64 | rise | min of 64 |
  | --- | ---: | ---: | ---: | ---: |
  | `talker/rust/zenoh@nucleo-f767zi-zephyr` | 68,560 | 72,764 | +6.1 % | 53,896 |
  | `talker/c/zenoh@nucleo-f767zi-zephyr` | 108,792 | 112,612 | +3.5 % | 66,308 |
  | `qemu_bsp_talker_bringup@mps2-an385-baremetal` | 156,128 | 158,708 | +1.7 % | 107,416 |
  | `talker/c/zenoh@mps2-an385-freertos` | 118,048 | 120,816 | +2.3 % | 81,748 |

  Unrelated code no longer moves the walk. That is W8's follow-up: callee
  order comes from inlined v0 back-references, not from names that move with
  the checkout. Across trees there is no band left to gate on.
- **But the max has not converged in N.** The running max over the first n
  orders, on main:

  | row | 1 | 4 | 8 | 16 | 32 | 40 | 48 | 64 | deepest at order |
  | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
  | Rust talker, nucleo | 68,560 | 68,560 | 68,560 | 68,560 | 69,316 | 72,016 | 72,764 | 72,764 | 44 |
  | C talker, nucleo | 93,752 | 103,284 | 108,792 | 111,116 | 111,116 | 112,612 | 112,612 | 112,612 | 39 |
  | bare-metal bringup, mps2 | 115,440 | 156,128 | 156,128 | 156,128 | 156,128 | 156,128 | 158,708 | 158,708 | 46 |
  | C talker, FreeRTOS mps2 | 81,748 | 102,452 | 118,048 | 118,048 | 120,816 | 120,816 | 120,816 | 120,816 | 17 |

  Three of the four rows find their deepest order after order 39. Within one
  tree, one row's 64 orders range by 30-50 % from min to max.

**Ruling (2026-11-22, the manager, on this result).**

- **The tree band is not built.** The measurement retired its premise: a
  0.00 % spread from a test that had power. W9c keeps only the per-row
  toolchain/environment key, which answers issue 2688's host-vs-CI split,
  the one question left.
- **N stays 8.** Re-recording every row at N=64 would spend RAM (+1.7 to
  +6.1 % on every floor and stamp) on a bound that is deeper and still not
  sound.
- **The current floors are not upper bounds on the worst order.** A floor
  is the deepest of a fixed set of callee orders: a LOWER bound on the
  worst order, and more orders only raise it. Do not read a floor as sound.
  What keeps an image safe today is the measured peak, which every
  `[[observed]]` row holds under the walk. The N-curve above is issue 2550's
  evidence.
- **The exact search is the next floor work after the 2688 key.** It is
  the only thing that bounds the worst order (issue 2550 step 3), and it
  needs a small SCC first, which is W7f's binding (step 2). So the next item
  is W7f's reopening conditions, then the search.

### W10 — An unmeasured Rust Zephyr image gets its board's measured floor, not a literal

- **Status:** DONE (2026-11-21, #4572 at ee02c58931). This line read OPEN
  after the merge. Acceptance re-checked on main 2026-11-26:
  - `nros-stack-floor.py --board-floor` gives nucleo-f767zi-zephyr and
    mps2-an385-zephyr 33,368 B from their rows (both boards' largest
    template peak is now 30,328 B, the action server). It gives rpi-pico-w-zephyr
    32,768 B with basis `fallback`, and the configure WARNS naming it.
    A measured image (`talker/rust/zenoh@nucleo-f767zi-zephyr`) gets basis
    `own-row`, and the board floor does not apply to it.
  - The floor follows the rows: on a scratch copy of the table, raising
    mps2's action-server peak from 30,328 to 40,000 moved mps2's floor to
    44,000 B and left nucleo's at 33,368.
  - `check-zephyr-rust-main-stack` is OK over 6 board packages, its self-test
    passes, and the producer's self-test passes (307 checks).
  - Outside `docs/`, `git grep NROS_RUST_MAIN_STACK_FLOOR` finds only a
    historical mention in `nros-stack-floor.py`'s docstring, with no number.

**Ruling (user, 2026-11-21).** An unmeasured Rust Zephyr image gets a
PER-BOARD MEASURED floor: the largest measured template peak on that board,
plus a margin. A board with no twin keeps a fallback. This retires the 32 KiB
`NROS_RUST_MAIN_STACK_FLOOR` literal as a number anyone states (issue 2400
"What is left").

**Why the literal is the problem.** The walk check refuses only an image
whose key has a measured row (ruling (A)). An image a user wrote or edited
has none, so `zephyr/CMakeLists.txt`'s 32,768 B is all that keeps it off
issue 2359's silent overflow, and that number was one image's peak (28,280 B)
plus headroom, on one board. The board's own measured rows are a better
answer, and they are already in the table.

**Design.**

- **Which rows feed it.** Every `[[observed]]` row that is:
  - role `OPEN` (the main thread, which a Rust entry registers on);
  - keyed by a `nros new` TEMPLATE key `<template>/rust/<rmw>@<board>`,
    for any template and any RMW. A bringup key is one image, not
    what a user starts from, so it is not a measure of the board.

  The board's floor uses each row's `peak` (the twin's analyzer reading),
  never its `static`: the walk over-asks 3-10x (issue 2658), and the peak is
  what the image ran. Today:

  | board | template rows | largest peak | per-board floor |
  | --- | --- | ---: | ---: |
  | nucleo-f767zi-zephyr | talker, action-server (Renode) | 30,256 B | 33,288 B |
  | mps2-an385-zephyr | none yet (QEMU twin, this item) | — | fallback |

- **The margin.** The table's `margin_pct` (10), the same number the walk
  floor uses, rounded up to 8 bytes the same way:
  `ceil8(max_peak * (100 + margin_pct) / 100)`. One number, already gated.
  A user's image may go deeper than any template, which is the margin's
  job, and the margin is no stronger than it is for a measured image.
- **The fallback.** A board with no template row gets
  `fallback_rust_main_stack`, a new key in `config/stack-floors.toml`
  (32,768, today's value, with its basis: issue 2359's measurement). The
  configure prints a WARNING naming the fallback and why: "no measured
  Rust template row for board `<b>`, so the fallback 32768 B applies". The
  refusal's text names which basis it used, the board's rows or the
  fallback, never a bare number.
- **An image with its own row** keeps its own measured check (W4), and the
  per-board floor does not apply to it. Its own peak is a better measure
  than the board's worst template, and applying both would refuse a
  measured talker (28,888 B) below the action server's 33,288 B.
- **Where it is computed.** One producer, `nros-stack-floor.py
  --board-floor <board>` over the JSON twin, which the cmake road
  (`cmake/NanoRosStackFloor.cmake`, configure time, beside the key it
  already resolves) and the gate both call. Neither holds a number.
  `zephyr/CMakeLists.txt`'s literal and its `NROS_RUST_MAIN_STACK_FLOOR`
  cache override go. An image that measured its own peak has a row (above),
  which replaces the override.
- **The default main stack moves with it.** The module's Kconfig
  `configdefault MAIN_STACK_SIZE ... default 32768 if NROS_RUST_API` is
  BELOW nucleo's 33,288 B. Left alone, every unmeasured Rust nucleo image
  would be refused at its own default. So a board whose derived floor is
  above the module default states its floor in its `prj.conf`, and
  `check-zephyr-rust-main-stack` holds each Rust-capable board's effective
  main stack (its `prj.conf`, else the module default) to that board's
  derived floor instead of to the literal. Raising the module default
  instead would give every board the worst board's stack.
- **Rows that move it.** A new template row, or a re-measured peak, moves
  a board's floor, and so its `prj.conf`'s stated stack. The gate catches a
  `prj.conf` left below, in the same pull request.

**Work.**

- **W10a — The QEMU twin.** DONE (2026-11-21). Measured with `--measure`,
  twice each, the same peak both times:

  | image | peak | static | rounds per run |
  | --- | ---: | ---: | ---: |
  | `talker/rust/zenoh@mps2-an385-zephyr` | 29,016 B | 74,220 B | 6,587 / 6,682 |
  | `action-server/rust/zenoh@mps2-an385-zephyr` | 30,328 B | 117,828 B | 1,367 / 1,373 |

  Icount skips idle virtual time, so a 75 s run covers hours of analyzer
  rounds. With the rows in, the normal lane (`--only`) builds each image as
  measured and verifies it: the walk is as recorded, and the static covers
  the run. One fix was needed on the way. The twin's 64 KiB conf went BELOW
  the board's own 131,072 B, so a measured image was refused at its floor.
  That is issue 2790's class, reached through the board instead of the
  stamp, and the twin now never lowers the image's stack.

  `stack-floor-twin.py` boots a board whose
  `[board.run] emulator` is `qemu:<machine>` under `-icount` (the board's
  `nros_tests::qemu` facts), and reads the analyzer from its UART, as it
  does from Renode's. Then `talker/rust/zenoh` and
  `action-server/rust/zenoh` rows for `mps2-an385-zephyr`. Acceptance: two
  runs read the same peak (icount makes it deterministic), and the rows land
  with their method.
- **W10b — The derivation.** DONE (2026-11-21). `--board-floor BOARD
  [--image KEY]` prints the floor, its basis (`rows`, `fallback` or
  `own-row`) and the rows it read. Both `nros_stack_floor_zephyr_rust_main`
  (the configure refusal that replaced the literal; it WARNS on a fallback
  board) and `check-zephyr-rust-main-stack` call it, so the number has one
  spelling. A negative control holds: with nucleo's line removed, the gate
  refuses it. Today: nucleo 33,288 B and mps2 33,368 B from rows; the
  others 32,768 B from the fallback. Its self-tests: (max over the
  feeding rows only; margin; fallback; a bringup row and a C row ignored),
  `fallback_rust_main_stack` in the table, and the cmake road AND
  `check-zephyr-rust-main-stack` reading it. The gate calls `--board-floor`
  itself, so the number has one spelling. The literal goes.
- **W10c — The boards.** DONE (2026-11-21), and NOT through `prj.conf`. A
  board conf is one number for every language, so a stated 33,288 B reaches
  the C image too (issue 2365, which removed exactly that). Instead, the
  module's Kconfig has a RUST-ONLY line per board, in both RMW blocks:
  `default 33288 if NROS_RUST_API && !ARCH_POSIX && BOARD_NUCLEO_F767ZI`.
  The gate reads each board's line (by its hwmv2 symbol, from
  `west_board`) and holds it to `--board-floor`; `nros new`'s default
  derivation reads it the same way. Measured on Zephyr 3.7, unmeasured
  nucleo images, merged `.config`: Rust 33,288, C 16,384.
  `check-kconfig-overridden-values` is green, and no tracked conf sets
  `CONFIG_MAIN_STACK_SIZE` after it. (Superseded plan text follows.)
  Each Rust-capable board's `prj.conf` states the
  derived floor where it is above the module default (nucleo: 33,288 B
  against 32,768 B, ruled 2026-11-21: per board, never a raised module
  default). pico-w and s32z270 (no twin) take the fallback, and so does
  fvp-aemv8r-smp while how FVP boards fit the board-support model awaits a
  user decision.

**Not behind the off switch (#5348, decided 2026-12-03).**
`NROS_STACK_FLOOR=OFF` skips the walk and the post-link check, and NOT this
configure refusal. The switch turns off the measurement, while this floor
measures nothing and guards a halt with no message. Its way past is the
image's own row ("replaces the override", above) or a larger main stack.
The header, the switch's help and the refusal say so, and
`check-zephyr-rust-main-stack` refuses a function that reads the switch.

Acceptance: an unmeasured Rust image on nucleo is refused below 33,288 B,
naming the board's rows. On pico-w it is refused below 32,768 B, naming the
fallback, with a warning. A measured talker is not refused by the board
floor. `git grep NROS_RUST_MAIN_STACK_FLOOR` finds no number.

### W11 — Every stock template is built as `nros new` writes it (issue 2837)

- **Status:** DONE (2026-12-01; stage A #5166, stage B the PR that archives issue 2837)

Nothing built what `nros new` writes for each stock template and board. So the
floor table's action-server image on nucleo-f767zi-zephyr failed its link, and
the first build it got was a user's (issue 2837).

**Route (ruled by the manager 2026-12-01; replaces the 2026-11-27 copy-out
design).** Each scaffold is a derived `[[workspace_fixture]]` row, not a step of
`check-template-copy-out`. That way it gets the lane machinery, the
`lane-boards` provisioning and the stale checks with no second spelling, and
nothing generated is committed.

- **The set has one reader**, `scripts/lib/template_scaffolds.py`. It takes:
  - every template image the floor table names (`[[observed]]` and
    `[[drift]]`);
  - every board scaffold a book chapter shows, with `nros new`'s defaults;
  - every role × language on `linux`.

  Measured on main: 57 scaffolds.
- **Refusals** (`config/template-scaffold-refusals.toml`): a scaffold that
  cannot build is listed with its reason and an issue. Today there are 10: the
  book's `my-board` placeholder, and 9 on the NuttX and riscv64 ThreadX boards,
  which no lane builds.
- **Gate `template-scaffolds`** (fast tier) holds the list both ways: every
  scaffold has a lane or a refusal, and every refusal names a scaffold that
  still exists.
- **Rows**: `scaffold_rows` in `fixtures-manifest.py` derives the rows, with the
  lane taken from `[board_example_lanes]`.
- **Scaffolding**: `scripts/build/scaffold-fixtures.py` runs `nros new` into
  each row's ignored `build/scaffolds/<name>` before the builder lists its
  rows. It copies only the files that changed, so an unchanged template keeps
  the row fresh and a template edit re-stales it.
- **Build dirs**: until the step has run, a C/C++ row's build dir is a named
  unknown, never a default.
- **Matrix**: four new `BuildOnly(TEMPLATE_SCAFFOLD_BUILD)` cells model the
  coordinates the board examples had not already opened.

**Stage A, measured 2026-12-01** (one host, each row built alone through
`workspace-fixtures-build.sh`):

- **Host:** all 21 host rows build, 25–50 s each. As 18 role × language
  scaffolds built by hand, the total was 598 s cold.
- **Other lanes:** all 15 rows on freertos-posix, baremetal, freertos and
  threadx-linux build, 16–56 s each, 567 s in all.
- **Nothing to fix.** No stock template is broken on these lanes today; the rows
  guard against regressions.
- **Off the merge queue.** Fixture rows are built only by the fixture lanes
  (tier 1, tier 2, the nightly), never by the PR or merge-queue `ci gate`, so
  they add nothing to its latency.

**Stage B, measured 2026-12-01**: the 11 Zephyr west rows (native_sim,
mps2-an385 and nucleo-f767zi; Rust, C and C++) are build-only west rows,
shaped as the board examples'. Each builds through `just build zephyr` from a
clean `build/scaffolds`, in 231–278 s including the lane's pre-pass. That
includes the acceptance image `action-server/rust/zenoh@nucleo-f767zi-zephyr`,
which issue 2772's fix (#4843) made fit.

The first run found four defects, all fixed in the scaffold step:

- it reverted `nros sync`'s edit to the node's `Cargo.toml`, staling the
  probe;
- it left a workspace that had never been synced;
- it ran after the census pre-pass, which needs the rows;
- two checks required a generated bringup on disk.

Issue 2837 is archived with stage B.

## Issues homed here (2026-11-15)

Rehomed from [phase-548](archived/phase-548-three-languages-every-board.md) when it closed.

| issue | why it belongs here |
| --- | --- |
| [#2400](../issues/2400-stack-floor-from-measured-frames.md) | The design and rulings this phase implements. |
| [#2360](../issues/archived/2360-zephyr-rust-registration-stack-frames.md) | A Rust Zephyr entry's registration frames outgrow 32 KiB of main stack for an action server (measured 63,776 B): the floor this phase derives, and the input of issue 2400. |
| [#2414](../issues/archived/2414-stack-floor-walk-search-doubles-a-warm-build.md) | RESOLVED 2026-11-21 (walk 45 s -> 8.7 s on 8 tokens; a cache hit costs nothing). Re-scoped the same day. A walked warm build is about 2x, and the cost is the 8-order walk search (41 s of 76 s on the riscv64 ThreadX bin), not the sccache bypass (1-3 s). Fix: orders in parallel on the token pool, then a walk-result cache keyed by every input. |
| [#2803](../issues/archived/2803-stack-floor-off-switch-not-on-cmake-road.md) | RESOLVED 2026-11-21: one carrier (the environment, which cmake now reads too) and one vocabulary on both roads. |
| [#2818](../issues/archived/2818-stack-floor-unmeasured-walk-refused-ships-silently.md) | RESOLVED 2026-11-22: every backend binds (`[indirect.default]`), the `-fstack-usage` closure follows a library named inside a link flag, the FreeRTOS Cortex-R port assembly is stated, and a refused walk keeps its lower bound. |
| [#2658](../issues/2658-stack-floor-walk-over-estimates-graph-and-param-images.md) | The walk refuses an image that queries the graph or declares a parameter: 122,120 B against a measured 12,844 B (C), 76,816 B against 27,388 B (Rust), on the Renode Nucleo twin. |
| [#2653](../issues/archived/2653-cmake-c-stack-walk-untyped-sites.md) | The FreeRTOS C tutorial's walk types 73 of 242 indirect C sites (W7d's typing, on the cmake road); the 169 left keep its walk at twice the stack it ships, so its row is a `[[drift]]` row (phase-567 W5a). |
| [#2460](../issues/archived/2460-stack-floor-mps2-zephyr-walk-refused.md) | The mps2-an385 Zephyr walk is refused: hand-read frames are right for one set of flags, and builtins have no frame. W9a and W9b. |
| [#2550](../issues/archived/2550-stack-walk-order-dependent-under-cycles.md) | The walk's depth depends on callee order under the large SCC. W9c measures the band and W9d gates on its top. |
| [#2688](../issues/archived/2688-stack-floor-drift-host-repro.md) | One tree walks differently in CI and on a host. W9c records the environment with each row. |
| [#2693](../issues/2693-stack-floor-check-off-on-tiarmclang.md) | The check is OFF for TI Arm Clang images. W9e; its home stays phase-575 W3. |
| [#2834](../issues/archived/2834-host-image-stack-floor-walk.md) | WONTFIX 2026-11-28: a host image is checked against its measured peak, never walked. The host libc cannot be walked soundly: NSS modules (`getaddrinfo`) are unboundable, and stdio's jump tables, `printf`'s alloca and the port's signal frames are outside a static bound. |
| [#2836](../issues/archived/2836-link-overflow-unexplained.md) | A link that overflows a region fails with the linker's bare line: `nros build` hands the terminal to the tool, so it cannot say what the image reserves (the main stack and its floor row, the heap) or which knob to move. Capture once on every road, then explain from the log. |
| [#2837](../issues/archived/2837-stock-templates-unbuilt-on-merge.md) | RESOLVED 2026-12-01 (W11): every stock template, as `nros new` writes it, is a fixture row on its board's lane. No check builds `nros new` for each stock template and board this phase's floor table names: the merge queue scaffolds only the talker on two boards, and the nightly Zephyr part drops scaffolds, so a stock Rust action-server on nucleo-f767zi-zephyr that fails to link went unseen. |
| [#2968](../issues/2968-nros-frames-over-max-frame-cap.md) | nano-ros frames over the 4 KiB cap that `check-max-frame` holds in its baseline (release blocker B34): the lifecycle registration's on-stack state machine, `install_in_with_launch_params`, the raw action client, NuttX `Executor::pass`, and the board entries that inline the user's closure beside their own boot code. |
| [#2963](../issues/archived/2963-stack-floor-twin-measures-only-main-thread.md) | RESOLVED 2026-11-25: the twin takes bringup keys, reads the role's own thread (`--role-thread`), and starts a row's `twin_peers`; issue 2846's `SNTP_RESYNC` row re-measures at its recorded 1,160 B. |
