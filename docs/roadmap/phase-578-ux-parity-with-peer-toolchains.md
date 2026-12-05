# Phase 578 — what peer toolchains give a user that nano-ros does not yet

**Status (2026-11-18). OPEN: the user approved the phase on 2026-11-18; W1–W11
are assigned and nothing is built yet.** Filed from a survey the user asked for on 2026-11-18: how Rust/cargo,
Arduino, PlatformIO, ESP-IDF, Zephyr, Embassy/probe-rs and vendor tools (TI
SysConfig, STM32CubeMX, nRF Connect for VS Code, Segger SystemView, Percepio
Tracealyzer) deliver their user experience, and where nano-ros falls short.
Owners as the manager assigned them on 2026-11-18; each starts after its
owner's current batch. Items that need a design say so; the others are one
PR each.

## Why

Each item below is a habit a user brings from one of those tools, and each was
checked against nano-ros main on 2026-11-18:

- **After a build, Arduino, Zephyr and nRF Connect print flash and RAM used
  against the board's capacity.** `nros build` prints neither.
- **ESP-IDF's monitor turns a crash's addresses into source lines, and
  probe-rs prints a backtrace on panic.** Nothing in the CLI or the runner
  packages symbolizes an address.
- **cargo's `Cargo.toml` has a JSON Schema in SchemaStore, so any editor with
  a TOML language server completes and checks it.** `system.toml` and
  `nros-board.toml` have none.
- **rustc points at the line that is wrong, and `cargo fix` / clippy apply a
  suggested fix.** nano-ros errors carry a diagnostic code and `nros explain`
  (RFC-0129), but they name a file, not a line, and nothing applies a fix.
- **Arduino's File → Examples and Zephyr's samples list what runs on the
  chosen board.** nano-ros has no way to list examples per board (phase-577 W7
  adds one example per board key, not a way to find it).
- **PlatformIO's `pio test` and Zephyr's twister run a project's tests on the
  emulator or the board.** nano-ros's probes and `nros run` do this for the
  book, but a user has no verb for their own tests.
- **Zephyr's board catalog is a page a user filters by architecture, vendor
  and feature.** nano-ros generates a support-levels table, unfiltered.
- **An Arduino user's first blink takes about two minutes.** A cold first
  nano-ros build compiles zenoh-pico, lwIP and the RTOS from source, several
  minutes per image.
- **nRF Connect and PlatformIO put board choice, build, flash and monitor in
  the editor.** nano-ros writes `compile_commands.json` for FreeRTOS, NuttX
  and ThreadX C and C++ images (release 0.6.0) and Zephyr's build always has,
  and has no editor integration.
- **Embassy's defmt sends log arguments as indices and formats them on the
  host,** so small boards log cheaply. nano-ros formats on the target.
- **SystemView and Tracealyzer show tasks and deadlines on a timeline.**
  nano-ros has none, and phase-575 W5's deadline monitors will produce the
  events worth showing.

What nano-ros already does as well as any of them, and keeps: book pages
replayed by probes in clean containers; retired spellings refused with their
replacement named; `nros flash` picking the one attached device that matches
the board (`nros bench`); one-line board switching with every refusal reason
at once (RFC-0135, draft).

## Work items

### W1 — a size report after every build

- **Status:** DONE (2026-11-29). Both halves of the acceptance are met, below.
  The report itself:
  - `cmd::build_size` reads the linked ELF's allocated sections by the
    `size -B` split, and `nros build` prints flash (text + data) and RAM
    (data + bss) after the build.
  - A hosted program, one with an `.interp`, gets no report.
  - `render` takes a `Budget` and prints percentages and any overrun.
  - Measured on `examples/mps2-an385-freertos/c/talker`:
    text 528,444 / data 10,624 / bss 830,672 B, equal to
    `arm-none-eabi-size -B` on the same image.
  - The budget is the board's `[board.memory]` (RFC-0135 D8, landed with
    phase-577 W6): each figure the board states gets a percentage and any
    overrun, an image over either gets a warning line, and a figure it does
    not state stays absolute. This is the exact verdict the pre-build check's
    lower bound defers to.
  - The largest pools are not printed. The sizing descriptor records
    counts, not bytes, so it cannot rank a pool by size; the measured
    per-symbol view is `just mem-report <elf>`.
- **Owner:** nros 133, after its current batch

`nros build` ends with the image's flash and RAM use, from the ELF's section
sizes, and the largest pools from the sizing descriptor (RFC-0100). Against
the board's capacity once the board definition states one (RFC-0135 D8's
memory budget, phase-577 W6); in absolute numbers until then.

Acceptance: a FreeRTOS QEMU build prints flash and RAM used, and with a stated
budget the percentages; a test holds the numbers equal to the ELF's.

Met:
- **A test holds the numbers equal to the ELF's.**
  `the_split_equals_gnu_size_on_a_real_linked_elf` (`cmd/build_size.rs`) runs
  GNU `size -B` on the test's own binary, a real linker's output with every
  section kind an image has, and compares text, data and bss with the
  report's split. Mutation-checked: counting a NOBITS section as data fails it.
  The hand-built-ELF tests stay for the hosted refusal and the rendering.
- **A FreeRTOS QEMU build prints the percentages against a stated budget.**
  `nros build` in `examples/mps2-an385-freertos/c/talker`, whose board states
  `[board.memory] flash = ram = 4194304`, printed on 2026-11-29:

  ```
  nros build: size of `freertos_c_talker_bringup:mps2-an385-freertos`:
    flash   526.7 KiB  (539364 B) of 4096.0 KiB (12.9 %)
    RAM     733.6 KiB  (751184 B) of 4096.0 KiB (17.9 %)
    (text 528036 + data 11328 in flash; data 11328 + bss 739856 in RAM, at link time)
  ```

  `arm-none-eabi-size -B` (Arm GNU Toolchain 13.2.rel1) on the same ELF:
  text 528036, data 11328, bss 739856.

### W2 — crash addresses as source lines in `nros monitor`

- **Status:** OPEN
- **Owner:** nros 241, after its current batch
- **Needs:** a short design note: which fault formats (Cortex-M HardFault
  frame, Cortex-R abort, Rust panic location, a POSIX backtrace) and where the
  ELF comes from when the monitor did not build the image.

`nros monitor` recognises a fault dump or panic line in the console, looks
the addresses up in the image's ELF, and prints function, file and line under
it.

Acceptance: an injected fault on the FreeRTOS QEMU board prints the faulting
function and line.

### W3 — JSON Schemas for `system.toml` and `nros-board.toml`

- **Status:** OPEN
- **Owner:** nros 139 AUO book, after phase-569 W2, which it builds on

Generate a JSON Schema for each file from the sources the CLI already reads:
the knob catalog (phase-569 W2) for `[image.<id>.knobs]`, the board
definition's schema for `nros-board.toml`. Ship them with the SDK, and point
editors at them (a `#:schema` line in scaffolded files; a SchemaStore entry
once the URLs are stable).

Acceptance: a scaffolded project opened in an editor with a TOML language
server completes knob names and flags an unknown key; a gate holds the
schemas equal to their sources.

### W4 — errors that point at the line, and `nros fix`

- **Status:** OPEN — in progress; design accepted 2026-11-19 (user ruling): [RFC-0129](../design/0129-diagnostic-codes.md) "Amendment (phase-578 W4)" (D7 locations, D8 `nros fix`, D9 gates), with its four drafted answers
- **Owner:** nros 118, after its current batch
- **Needs:** a design (an RFC-0129 amendment): the span format, and which
  refusals carry a machine-applicable fix.

Configuration errors name the file, line and key, with the line shown, in the
style rustc uses. A refusal whose remedy is mechanical (a retired spelling, a
knob in the wrong table, RFC-0135 D8's `fix:` lines) is applied by
`nros fix`, which prints the diff first.

Acceptance: a retired knob spelling in `system.toml` is reported at its line,
and `nros fix` rewrites it.

**Slice 1 (2026-11-19): the acceptance shape, end to end.**
- `Location` and `Refusal::at` in `nros-diagnostic-codes` render rustc's span
  block (`-->`, gutter, carets) under the code line; `Refusal::fixable` adds
  the `fix: nros fix` line.
- `nros-cli-core::source_file::SourceFile::locate(key_path)` re-reads a
  file's own text with `toml_edit` and returns the key's span. No serde
  structure changed.
- `nros-cli-core::fix`: a `Finding` (refusal plus optional `Fix`), the
  `RenameKey` edit, and one collector both consumers share. It reads every
  file a workspace's `system.toml`s reach, includes too. NROS-0011
  `RetiredKnobSpelling` covers `[image.<id>] env` and `[image_defaults] env`;
  a knob retired outright gets no fix.
- `nros build` and `nros configure` run the collector as a preflight, so the
  refusal arrives at its line before any reader meets the row.
- `nros fix [PATH] [--apply]` prints a unified diff and writes only with
  `--apply`. It refuses two fixes on one span, or a rename onto a key the
  table already states, before writing anything. A file outside the
  workspace gets no fix.

**Slice 2 (2026-11-26): the other three edit kinds, a second location, and
groups.**
- `Edit` gains `MoveKey { to_table, to_key, scale, value }`,
  `ReplaceValue { from, to }` and `SetKey { table, key, value }`. A span edit
  (rename, replace) edits the file's text; a structural edit (move, set) goes
  through `toml_edit`. `nros fix` refuses, before writing anything, a key a
  move or set would state twice (in the file, or from two fixes).
- An `[image.<id>] env` or `[image_defaults] env` row naming a registry knob
  is refused at its line, NROS-0012 `ImageEnvNamesKnob`, and moves to the
  image's `knobs.<group>` table. A retired spelling there (NROS-0011) moves
  the same way instead of being renamed, with its unit converted: slice 1
  renamed `NROS_FREERTOS_HEAP_KB = "64"` to the bytes knob and kept `64`.
  A value the knob's row refuses is not moved; the refusal says why.
- `board = "native"` or `"posix"` is refused at its value, NROS-0013
  `RetiredBoardKey`, and `nros fix` writes `"linux"`.
- `note_at` renders a secondary location. NROS-0014 `ImageFrameworkRefused`
  (the three `image_framework` refusal sites) points at the image's
  `framework` and at the board definition's `frameworks` (or `platform`)
  line in its `nros-board.toml`, which `SourceFile::locate_board_value`
  finds in the `[[board]]` entry naming the board.
- Several refusals about one image render as one group, `RefusalGroup`;
  `nros fix` takes the fixes from every child.
- Each kind's test rewrites a `system.toml` and reads it back through the
  build's own reader (`leaf_system` and `app_rung`).

Left for W4:
- `SetKey`'s first producer: RFC-0135 D8's transport line (phase-577 W6).
  The edit and its apply are tested; no refusal carries one yet.
- D9's build fixture per fix kind (refused at its line, `nros fix --apply`,
  the rewritten image builds), on a host with build capacity;
- D9's `check-diagnostics` rule (an entry that declares a fix kind names
  `nros fix` in its explanation);
- the [RFC-0140](../design/0140-configuration-registry.md) D4 contract
  (agreed 2026-11-19, built by phase-581), in this order:
  - `RenameKey` gains `scale`, and `MoveKey` is
    `{ to_table, to_key, scale }`. The new value is the old value times the
    factor, and an edit whose result falls outside the new row's type or
    range is refused, naming the limit. (`MoveKey`'s half is slice 2, for
    the `env:` road; `RenameKey`'s `scale` comes with the `toml:` road.)
  - The edits cover the `toml:` and `env:` roads. A `kconfig:` or `cmake:`
    spelling is reported with its text and gets no edit.
  - The collector asks `retired_spelling(road, spelling)` over the merged
    catalog, which the loader builds in memory, because `nros fix` runs
    before configure and may run on a fresh clone. It never reads
    `<build>/nros/knobs/catalog.toml`.
  - Today it asks `nros_zephyr_build::retired_spelling_refusal`, which knows
    only core knobs. Until phase-581 lands the loader, that call stays the
    source, so switching to the merged catalog changes one call site.
  - One table-driven test runs every Appendix A rename through
    `nros fix`, so a rename added to the registry gets its fix with no
    hand-written case.

`app_rung`'s map-level refusal stays as the backstop for a road that reads
an image without the preflight.

### W5 — examples per board, from the CLI

- **Status:** OPEN. The CLI half is built (2026-11-29):
  `nros board show <key>` lists the examples, and `nros new <dir> --example
  <name> --board <key>` copies one, minus build output. Both are tested on
  the out-of-tree R5F fixture (`nros-cli/tests/board_examples.rs`), the one
  board package with examples today. The acceptance below waits for
  phase-577 W7, which gives every in-tree board key its example.
- **Owner:** nros 241, after its current batch
- **After:** phase-577 W7 (for the acceptance; the CLI half does not need it)
- **The rule** (one home, `nros-cli-core/src/cmd/board_examples.rs`): a board
  package's examples are the directories under `examples/` beside its
  `nros-board.toml`, and an example is for a board key when one of its
  `system.toml` files has an `[image.<id>]` whose `board` is that key or an
  alias of it. No table lists which example serves which board.

`nros new --example <name> --board <key>` copies a board package's example
into a new project, and `nros board show <key>` lists the examples. The
examples come from the board package (RFC-0135 D7).

Acceptance: every in-tree board key lists at least one example, and each
copies and builds.

### W6 — `nros test`

- **Status:** OPEN (designed and ruled 2026-11-29:
  [RFC-0146](../design/0146-nros-test.md); being built).
- **Owner:** nros 175
- **Work items** (RFC-0146's decisions, in order):
  - **W6.a — the table (D1, D2).** DONE. `[image.<id>.test]` on `ImageBlock`, the
    `leaf_system` walker refusing `[image_defaults.test]`, parsed into the
    `GradeArgs` `nros run` fills, and refused when it states neither an
    expectation nor `exit`. One type, `nros_orchestration_ir::image_test::ImageTest`,
    for both readers (the typed schema refuses the defaults table at parse);
    `GradeArgs::from_test` lowers it, and a test holds the table equal to
    the flags. Building it found the flags themselves could not mix
    `--expect` with `--expect-regex` (clap made the group exclusive), which
    D2 relies on; fixed with it.
  - **W6.b — the verb (D3, D4).** DONE. `nros test` selects, builds and runs the
    test images, grades each, prints one line per test and a summary
    (`--json` too), and exits non-zero on any failure. Hardware only under
    `--board`/`--all`; a named board that is not attached is a named FAIL.
    A local test runs `nros run`'s own planning (`run_plan::prepare`, which
    returns rather than exits) and execution (`run_exec::execute_report`,
    which returns the outcome with the target's exit code), in-process; a
    board runs `nros flash --monitor`. A table with no `timeout` waits 60 s
    (the RFC states no default; a test must end). Measured 2026-11-30 on a
    scaffolded talker: PASS on `linux` (host) and on `mps2-an385-freertos`
    (`qemu:mps2-an385`); an expectation the image never prints FAILs with
    its console tail and exits 1. Not measured: a real board under
    `--board` (none is attached here, and every hardware board in the
    catalog needs a vendor SDK this host lacks); the selection rules are
    unit-tested (`cmd::test::tests`).
  - **W6.c — the templates (D5).** DONE. The talker templates' image gains a test
    expecting the first `Publishing:` line (`nros new --template talker`,
    every language; other roles carry none).
  - **Follow-ups (OPEN).** (1) After issue 3041's fix lands: the talker
    template's test gains `forbid = ["[ERROR]"]`, so a fresh talker that logs
    an ERROR fails its own `nros test`. It waits for 3041 because, before that
    fix, every fresh linux talker logs one. (2) The board-example fixture rows
    (#5103) build the generated talkers but do not run them; with `nros test`
    they can run each one's test table, which is the end-to-end guard in CI.
    That waits on issue 3045: `nros test` reuses whatever router is on the
    image's default locator, so runs on one host cross-talk; the rows stay
    build-only until each run owns its router. (3) Hardware evidence: one
    `nros test --board` pass and one forced failure on a real board. DONE
    2026-11-30, below: the boot-line pass after issues 3047, 3048, 3052 and
    3053 landed (#5137).

Run a project's test images on their target (host, emulator, or an attached
board), grading each by its console output, with one summary.

Acceptance: a scaffolded project's test image passes on the FreeRTOS QEMU
board and on the host, and a failing one is reported with its output.

Met 2026-11-30 (host 175): fresh `nros new --template talker` projects,
nothing added, `nros test`: PASS for Rust and C on `linux` (host, 29.8 s and
21.5 s cold) and on `mps2-an385-freertos` (`qemu:mps2-an385`, 42.7 s and
44.4 s cold), each exiting 0. A test whose expectation the image never prints
FAILs with its console tail and log path, and `nros test` exits 1.

Hardware evidence (follow-up 3), 2026-11-30, NXP 175 on an MR-CANHUBK344
(mr_canhubk3/s32k344, Zephyr 3.7.2, MCU-LINK through pyocd, FT232 console at
115200), main 79cc597954, a C++ talker on an out-of-tree board descriptor
(`mr-canhubk3-zephyr`, `NROS_EXTRA_BOARD_PATH`):

```text
PASS  talker_cpp_node_bringup:zephyr   board mr-canhubk3-zephyr   48.4 s
1 test(s): 1 passed, 0 failed                                      (exit 0)

FAIL  talker_cpp_node_bringup:zephyr   board mr-canhubk3-zephyr   66.0 s  nros monitor: the console's last lines:
1 test(s): 0 passed, 1 failed                                      (exit 1)
```

The pass graded `nros: heap peak`, a line printed after boot: a boot-time
line cannot pass on that bench (issue 3047). The run found six more gaps,
each filed: the FAIL row's detail and the shared run directory (issue 3048), the
Rust entry shape on an out-of-tree Zephyr board (issue 3049), `nros materialize`
on the entry's `_ws` symlink (issue 3050), no route for an extra Zephyr module such
as hal_nxp (issue 3051), no flash runner in `[board.flash]` (issue 3052), and `nros bench
scan` needing `[board.console] usb`, which the book's example board states
none of (issue 3053). The build needed three workarounds that those issues retire:
`-DEXTRA_ZEPHYR_MODULES=…`, `-DBOARD_FLASH_RUNNER=pyocd`, and
`CONFIG_TEST_RANDOM_GENERATOR=y` in the board's `prj.conf`.

Second run, 2026-11-30, NXP 175 on the same bench, at #5137's head
3aec63c3c5 (the fixes for issues 3047, 3048, 3052 and 3053), a fresh C++ talker:

```text
PASS  ws_node_bringup:zephyr           board mr-canhubk3-zephyr   41.5 s
1 test(s): 1 passed, 0 failed                                      (exit 0)

FAIL  ws_node_bringup:zephyr           board mr-canhubk3-zephyr   40.9 s  nros monitor: timed out after 18.7 s without `this line is never printed` (console.log: …)
1 test(s): 0 passed, 1 failed                                      (exit 1)
```

- **The pass:** it expected `Booting Zephyr OS` and caught
  `*** Booting Zephyr OS build v3.7.2 ***`. With pyocd, the console opens
  before the flash (issue 3047).
- **The flash:** pyocd came from `runner = "pyocd"` in `[board.flash]`
  (`"args.runner" = "board"`), with no `-DBOARD_FLASH_RUNNER` anywhere
  (issue 3052).
- **The console:** the FT232 is in the bench file by its serial number
  (issue 3053).
- **The fail:** the row names its reason, and each run keeps its own
  `build/nros/test/run-*/` logs (issue 3048).
- **Re-enumeration:** the console log has no "reopened after", so this
  MCU-Link's console did not re-enumerate during the flash.

The run found three small things, all fixed in this follow-up:
- **Timeout message:** it counted time from when the console started
  ("18.7 s" for a 10 s timeout after an 8.6 s flash). It now counts from the
  end of the flash, the frame the timeout itself counts in.
- **Log path:** the row's `console.log:` named the shared run directory. It
  now names the run's own copy.
- **Post-build hint:** it said `flash (jlink)` from `runners.yaml`. Every
  flash-runner reader now goes through one function
  (`run_plan::flash_runner`), and a test refuses any other reader.

### W7 — a board catalog page a user can filter

- **Status:** OPEN
- **Owner:** nros 139 AUO book, after phase-569 W2

Generate a page from the board registry, with filters for architecture, RTOS,
RMW, emulator and support status, linking each board to its book chapter and
examples. The generated support-levels table stays the source.

Acceptance: the page lists exactly the registry's boards (a gate compares
them), and works without a server.

### W8 — a shorter first build

- **Status:** OPEN — design ruled 2026-11-26: [RFC-0137](../design/0137-prebuilt-board-libraries.md) is Stable (input-digest keys, exact-match use, reproducibility; all four questions ruled as drafted). The items below run in the ruled order.
- **Owner:** nros 118, after its current batch

Ship prebuilt, per-board libraries in the store, the way the PX4 POSIX
archives already ship (phase-541), so a first build compiles only the user's
code. Measured on newslab-118 (RFC-0137 "Problem"): first builds of the
tutorial's `mps2-an385-freertos` talker take 64 s (Rust), 84 s (C) and 60 s
(C++) on 48 cores.

- **W8.a — one cargo run for the C image (ruling Q2, first).** The C talker
  builds both the `nros-c` and the `nros-cpp` image crates and links the C++
  one (also seen linking the TI image, phase-575 W3). Build one. Its own
  change, needing no prebuilt. Acceptance: the C talker's first build runs
  cargo once, with the measured before and after times stated.
  **DONE.** The change is #4235 (2100f094ce, 2026-11-18): `nros_c-static`
  became an interface over the `nros-cpp` archive, held by
  `check-c-image-one-cargo-run`. Measured 2026-11-26 on newslab-118 (48
  cores, load 2.6 at the start): fresh `nros new fr_c --board
  mps2-an385-freertos --template talker --lang c`, then `nros build`, with
  sccache off. The two sides ran back to back, one sample each, so read the
  saving as about 8 s, not a precise figure.

  | | wall | cargo runs | crates compiled |
  | --- | --- | --- | --- |
  | before (2100f094ce^) | 81.2 s | 2: `nros_c` 19.5 s, `nros_cpp` 21.5 s | 181 |
  | after (d92c369a14) | 73.0 s | 1: `nros_cpp` 22.9 s | 114 |

  Cargo time summed over runs fell from 41 s to 23 s, but the wall time fell
  only 8.2 s (10 %): ninja ran the two cargo runs side by side, so the
  removed run mostly overlapped the one that stayed. RFC-0137's "about 20 s"
  was the run's own length, not its share of the wall.
- **W8.b — reproducible pieces, then the weekly comparison (ruling Q3).**
  Measure how far zenoh-pico's and the Rust image crate's builds are from
  reproducible, and close the gap (`-ffile-prefix-map`,
  `--remap-path-prefix`, a fixed `SOURCE_DATE_EPOCH`, `ar D`). Then the
  RFC-0137 D3 job: weekly, it rebuilds a sample of published pieces from
  source under the same digest and compares the bytes. Advisory until green
  for a release, then gating the release. No prebuilt ships before this job
  exists.
  **Measured 2026-11-26 (the gap, before any fix).** The same C talker was
  built three times at d92c369a14, sccache off: twice from one checkout in
  two project directories, and once from a second checkout of the same
  commit. Comparing the outputs:

  | piece | another project dir | another checkout | what differs |
  | --- | --- | --- | --- |
  | zenoh-pico (`libzenohpico.a`) | identical | identical | nothing here. It is built from the store (`~/.nros/sources/zenoh-pico/<pin>`), not the checkout, and the `cc` crate already writes deterministic archive headers. Each object's `STT_FILE` symbol holds the store's absolute path (34 strings), so another store location (another user or host) will differ. |
  | Rust image crate (`libnros_cpp.a`) | identical | differs | panic locations hold the checkout's absolute path (76 strings), plus `~/.cargo/registry`, `~/.rustup` and the store path. Cargo's `-C metadata` hash comes from the absolute path of the path dependencies, so object names and 10 of 3566 exported symbols differ too. `--remap-path-prefix` fixes the strings but not the hash. |
  | lwIP (`liblwip.a`) | differs | differs | archive member headers only (mtime, uid/gid). All 40 objects are byte-identical, so `ar D` (CMake's deterministic archive flags) closes it. |
  | the linked image | identical | differs | follows from the Rust crate. |

  So a different project directory already reproduces. The gap is the
  build's absolute paths, and for the Rust crate that is more than strings:
  the metadata hash means a published piece must be built at a fixed path
  (or the same checkout-relative layout), not only remapped. Not yet
  measured: another host or user (`$HOME`, toolchain paths), and
  `SOURCE_DATE_EPOCH`, which nothing compared here reads. One trap met on
  the way: a checkout whose zenoh-pico submodule sits off its pin builds
  from that checkout as a local edit (the store's ladder), not from the
  store. Such a build is not of the digest's sources, and D1's input digest
  has to see the difference.
  **Plan, agreed 2026-11-27.** The producer and the weekly comparison build
  inside the runner image at fixed paths: one canonical checkout path and
  one `$HOME`, so the store, cargo registry and rustup paths match too. That
  removes the Rust crate's path strings and its `-C metadata` hash with no
  code change. The in-tree fixes are the ones a fixed path cannot make:
  - `ar D` for the CMake road's archives (#4928). Measured: the talker built
    twice gave 8 of 8 CMake archives byte-identical, which lwIP was not
    before;
  - D1's digest covers the source tree actually compiled: the submodule
    commit and the ladder's local-edit verdict, not only the pin.

  Acceptance is the same piece built in that image on two hosts (118 and
  241), byte-identical.

  Tried and dropped: reaching the checkout through a link inside the image
  crate (`<root>/_nros`, the shape of issue 2322's `_ws`). Cargo then
  hashes the path dependencies relative to the root. With
  `exclude = ["_nros"]`, so that they keep nano-ros's workspace, two checkouts
  built one byte-exact staticlib in a scratch test. In the real build the
  link points at the checkout, and the build tree lies inside that checkout,
  so a recursive walk that follows links loops. `nros-stack-floor.py`'s
  `**` glob ran 7 h 42 min (fixed by #4927). A link to an
  ancestor of its own build dir is a hazard for every such walker, so the
  fixed path was chosen instead.
- **W8.c — input digests and the first two prebuilt pieces (ruling Q1).**
  zenoh-pico and nano-ros's Rust image crate: the input digest (D1), computed
  by the code that drives the build; exact-match use with the one-line reason
  on a miss (D2); `[prebuilt.<board>.<piece>]` rows produced by the release
  workflow for each board's default inputs (D3). Gates (D5): the
  default-image and changed-knob fixture, and the mutation-tested gate that
  every input reaching the compiler is in the digest. lwIP and the RTOS
  kernel come after these two.
- **W8.d — a prebuilt replaces its source download (ruling Q4).** `nros
  setup` skips the source of a piece it installs prebuilt; the source is
  fetched lazily when a build needs that piece from source.

Acceptance: from a clean store, the tutorial's first FreeRTOS QEMU build
completes in a stated time, measured by the probe.

### W9 — an editor integration

- **Status:** OPEN
- **Owner:** nros 243, after its current batch

First: `compile_commands.json` for every image kind (check which of the
POSIX and bare-metal C and C++ images lack one), and a `rust-project.json`
or rust-analyzer settings for Rust images, so an editor resolves symbols
without configuration. Later, and only with a user decision: a thin editor
extension for board choice, build, flash and monitor.

Acceptance: a scaffolded C, C++ and Rust project on each RTOS opens in an
editor with symbols resolved.

### W10 — compact logging for small boards

- **Status:** OPEN (RFC-0145 Stable, ruled 2026-11-29; being built).
- **Owner:** nros 139 (reassigned from nros 142, 2026-11-29)
- **Design:** [RFC-0145](../design/0145-compact-logging.md). Interned: every
  Rust `log_*!` and C/C++ `RCLC_LOG_*` / `RCLCPP_*` call with a literal format
  (D2). The table: a non-allocated `.nros_log` section, an entry's address its
  index (D3). Found by: `nros monitor` reading the run plan's ELF, checked
  against the GNU build-id prefix every frame carries (D5 as amended, D6).

Log arguments travel as indices into a string table in the ELF, formatted by
`nros monitor` on the host, on the pattern of defmt.

Acceptance: on the FreeRTOS QEMU board, an image logging through the compact
path is smaller and prints the same lines in `nros monitor`.
- The number: flash (text + data) and RAM (data + bss) of
  `logging-smoke-freertos-mps2` (Rust) and `examples/mps2-an385-freertos/c/talker`
  (C), each built `text` and `compact`, from `nros build`'s size line, plus
  `just mem-report` for the RAM split.
- Same lines: the `logging_smoke` test's expected lines match under
  `nros monitor` for both formats.
- The negative cases of RFC-0145 D7 each have a test: no ELF, a build-id
  mismatch, and a `rosout` named in a compact image's `features` refused.
- Same lines, as a fixture: `freertos-logging-smoke-mps2-compact` is the
  logging smoke's second image (`format = "compact"`).
  `logging_smoke_freertos_mps2_compact_decodes_to_every_severity` asserts each
  expected message is in the ELF's `.nros_log` and in no loaded section, then
  decodes the console against the ELF and asserts the text image's lines.
  Pointed at the text image it fails.
- An image with no build-id: `just check compact-log-build-id` links a probe
  object through the mps2-an385 FreeRTOS scripts. Compact without a build-id
  is refused with the script's message; with one it links, and so does a text
  object without one. Both mutants of the ASSERT (never fires, always fires)
  fail it.
- RFC-0145 D8 (user ruling 2026-12-01): a stock image that turns compact on
  builds without the stock `/rosout`, keeps the other stock node interfaces,
  and the build prints a note. Tested at the rule, in each `system.toml`
  reader, and end to end on the C talker (stock + compact builds, runs and
  decodes; the same image naming `rosout` is refused).

Measured 2026-12-01 (mps2-an385 FreeRTOS, both formats run under QEMU with
`nros run`; every compact record decoded to the text format's line and
`--expect` matched):

| Image | Flash (text + data), text | compact | Delta |
|---|---|---|---|
| `logging-smoke-freertos-mps2` (Rust) | 321,912 B | 317,952 B | -3,960 B (-1.2 %) |
| `examples/mps2-an385-freertos/c/talker` (C) | 454,508 B | 444,628 B | -9,880 B (-2.2 %) |

- RAM (data + bss) moves by at most 72 B either way: the frame and its
  base64 are built on the stack the text format already formatted on.
- The format strings leave the loaded image: `"warn payload"` occurs once in
  the text image's flash and zero times in the compact one's, and once in its
  9,406 B unloaded `.nros_log`.
- The C talker was built with `node_interfaces = "none"` and features
  `param_services` + `sim_time` for both formats, because the stock node
  interfaces then included `/rosout`, which a compact image refused (since
  RFC-0145 D8 a stock compact image drops it instead). Both formats were
  measured with the same features, so the delta is the format alone.
- A C call site keeps its format string in flash, to walk its va_list; the C
  saving comes from the log sites of the Rust runtime crates every C image
  links. (The talker itself still calls `snprintf`, so `vsnprintf` stays.)
- First measured, the C image was 2,992 B LARGER in compact: each call site
  carried its own copy of the frame encoder and a second `Debug`
  instantiation. Both are fixed in the branch; the table is after the fix.

### W11 — a timeline of tasks and deadlines

- **Status:** OPEN
- **Owner:** nros 133, after its current batch
- **After:** phase-575 W5
- **Design:** RFC-0142, ruled 2026-11-26 (Stable): the existing executor
  trace stream plus job and budget events 28..31 and the
  `budget-overrun-runtime` rule; Perfetto as the viewer format; acceptance
  queried with `trace_processor_shell`, provisioned by the SDK. No code before
  phase-575 W5 lands, since it writes the new events' emitters.

Record executor and scheduling events (task start and end, budget overrun,
deadline miss) and export them in a format an existing viewer opens.

Acceptance: a QEMU run's trace opens in the chosen viewer and shows an
injected deadline miss.

## Order

W1, W3, W5 and W7 are small and independent, and the most visible: start
there. W2, W4 and W6 each need their design note first. W11 needs an
RFC; W8's, RFC-0137, is ruled. W9's first half is small; its second half
waits for a user decision.

## Related

- RFC-0129 (diagnostic codes), RFC-0133 and phase-569 (discoverability),
  RFC-0135 and phase-577 (board packages), RFC-0100 (sizing), RFC-0102
  (logging), phase-575 W5 (deadline monitors), phase-541 (prebuilt PX4
  archives).

## Issues homed here

| issue | why it belongs here |
| --- | --- |
