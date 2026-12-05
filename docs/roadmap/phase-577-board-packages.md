# Phase 577 — Board packages: one line switches the board

**Status (2026-11-18). OPEN: design in review; no item started. Owner: nros
241.** Opened by the user's approval on 2026-11-18 of an Arduino-like board
experience: switch boards with one line, and let a board package carry
everything needed to build, link, configure, flash, run and monitor. Implements
[RFC-0135](../design/0135-board-packages.md).

Each item is one PR, claimed with a `/claim` comment on its work-item issue before it starts.
No item starts before the user accepts RFC-0135.

## Why

Most of the machinery exists: the board definition already has run, flash and
console tables; `nros run`, `nros flash` and `nros monitor` exist; and a board
is already a package. What is missing is measured in RFC-0135's Motivation:

- an installed board package cannot be found;
- `nros board list` does not list most boards;
- a board package cannot bring its own architecture profile;
- no nano-ros version range exists;
- there is no single pre-build check;
- three common flash methods have no runner;
- examples are not per board.

## Work items

### W1 — Every board, listed

- **Owner:** nros 133 (claimed 2026-11-27).
- **Status:** DONE (2026-11-27, with the root column and the key-equality test)
  - Columns since phase-569 W5b (#4527, c80f3de04d): key, crate, platform,
    status, cadence. This change adds ROOT (`in-tree`, an
    `$NROS_EXTRA_BOARD_PATH` root's path, or `workspace`; the JSON gains a
    `root` key, an addition the v1 schema allows), and lists from the same
    catalog `nros build` resolves against, so a workspace's own board
    packages appear when run inside it.
  - One row per descriptor, keyed by its first name; its other names are the
    `aliases` column of the JSON.
  - Test: `the_listing_has_every_catalog_key_from_every_root` builds a
    catalog over the in-tree root, an extra root and a workspace package and
    asserts the listing's keys equal the catalog's, each row's root, and
    that `linux` and `zephyr` (no crate) are listed.
  - The ament-index root is W2's.
- `nros board list` lists every board key from every root (workspace,
  `$NROS_EXTRA_BOARD_PATH`, in-tree), one row per key, with its package, root,
  platform and support status. This is RFC-0133 D1's shape. Crate-less boards
  (`linux`, `zephyr`) appear.
- **Acceptance:** the listing's keys equal `BoardCatalog`'s keys for the same
  roots, checked by a test.

### W2 — Discovery through the ament index

- **Owner:** unassigned.
- **Status:** OPEN
- RFC-0135 D5:
  - the `nano_ros_boards` resource-index marker, and the install rule that
    writes it;
  - `$AMENT_PREFIX_PATH` as the lowest-precedence board root, also on the
    platform search path for D4;
  - shadowing reported.
- Amend RFC-0087 D8's text in the same PR.
- **Acceptance:** a board package installed into a prefix, with no source
  checkout and no `$NROS_EXTRA_BOARD_PATH`, appears in `nros board list` and
  builds an image. A workspace copy of the same package shadows it, and the
  shadowing is reported.

### W3 — Version range

- **Owner:** unassigned.
- **Status:** OPEN
- The `<nano_ros_requires nano_ros="…"/>` export tag (RFC-0135 D6): parsed,
  shown in `nros board list`, and enforced through W6. A package without the
  tag warns. In-tree packages are exempt.
- **Acceptance:** a package whose range excludes the running version is
  listed as incompatible and refused at build, naming both versions.

### W4 — Architecture profiles from a board package

- **Owner:** unassigned.
- **Status:** OPEN
- A `nros-platform.toml` in a board package contributes `[arch.*]` profiles
  through the platform search path. A name that collides with one already
  loaded is refused, naming both sources (RFC-0135 D4).
- **Acceptance:** an out-of-tree board package with its own profile builds
  an image using it. A package that redefines an in-tree profile name is
  refused.

### W5 — Flash methods as runner packages

- **Owner:** unassigned.
- **Status:** OPEN
- Add the runner packages `nros_runner_openocd`, `nros_runner_probe_rs` and
  `nros_runner_picotool` (RFC-0119 shape). Give each in-tree hardware board
  definition a `[board.flash]` and a `[board.console]`.
- **Acceptance:**
  - each runner's command line is checked with `nros flash --dry-run` against
    a board definition that names it;
  - one hardware flash per runner is recorded where hardware is available,
    otherwise marked manual in the registry (RFC-0114).

### W6 — The pre-build compatibility check

- **Owner:** nros 133 (claimed 2026-11-26).
- **Status:** DONE (2026-11-28). The check landed in #4922 (c675afb8c8,
  2026-11-26), built on phase-578 W4's `RefusalGroup` and framework refusal;
  the exact memory verdict after the link followed with phase-578 W1's
  budget, and the near-match listing below with its own change. What is
  left is the deferred rows, each owned by the item that lands its
  authority.
  - Landed in #4922: the two new facts (`[board.memory]` on the four
    boards whose linker script states it, `[rmw.needs]` on Cyclone and
    zenoh); a collecting check on all three roads (workspace, cargo leaf,
    CMake leaf) between board resolution and stage 3, so nothing is
    generated first; `nros check --board <key>`; codes NROS-0015 (the
    header) and 0016 to 0021; one unit test per reason class and an
    end-to-end test through the preflight query.
  - Rows reported today: framework (NROS-0014, the existing refusal), build
    road (0016), RMW needs (0017), links and network (0018: the board's
    `links`, the network checks, the RMW port arms), toolchain (0019, the
    preflight), vendor SDK root (0020, a new `[board.sdk] root_env`), memory
    lower bound (0021).
  - Only missing tools still stay the preflight's own refusal, unchanged:
    `nros configure` reads that type as a refusal of the host (it skips the
    image) and anything else as a refusal of the image.
  - DEFERRED, each to the item that lands its authority: nano-ros version
    (W3), runner package and host tool (W5), library needs (W12), and the
    package-knob row (RFC-0140; its check exists and still stops first).
  - Memory (NROS-0021), per the user's ruling of 2026-11-26 (option b,
    recorded in RFC-0135's Changelog): before the build, the bytes the
    sizing descriptor states (spawned task stacks, configured heap,
    transient-local retention) are a lower bound against `[board.memory]
    ram`, worded "needs at least N"; the exact verdict is phase-578 W1's size
    report after the link, against the same budget (its own PR). No cost
    model.
  - A key found in no root lists its nearest keys and every root searched
    (`BoardCatalog::unknown_board`, NROS-0002), instead of every name.
- RFC-0135 D8: one check, run by `nros build` before any build step and by
  `nros check --board <key>` alone. It calls the existing checks and collects
  every verdict, then adds:
  - a memory budget in the board definition;
  - RMW providers' capability needs, stated as facts.
- Each reason carries a diagnostic code (RFC-0129).
- **Acceptance:**
  - switching a working image to an incompatible board prints every reason
    at once, before any compile;
  - a test covers each reason class in RFC-0135 D8's table.

### W7 — One example per board key

- **Owner:** nros 241 (2026-11-29), with phase-578 W5, whose CLI half
  (`nros board show` lists a board's examples, `nros new --example` copies
  one) is #5088.
- **Status:** OPEN. Host boards done (2026-11-29): `linux`,
  `linux-aarch64-musl`, `freertos-posix` and `threadx-linux` carry their
  pair, written by `scripts/gen-board-examples.py`, and gate `just check
  board-examples` holds both halves below, with the other 15 keys in its
  `PENDING` ratchet. Measured: the `linux` pair copies and builds with
  `nros build`. Derived fixture rows done (2026-11-29): `fixtures-manifest.py`
  derives one `[[workspace_fixture]]` row per example (6 today), on the lane
  `[board_example_lanes]` in `examples/fixtures.toml` names, with
  `[board_example_no_lane]` giving the reason for a board no lane builds yet.
  `linux-aarch64-musl` joined the `linux` lane (2026-11-30): each scope's
  `just setup` runs `nros setup <board>` for the boards its fixture build
  reaches (`fixtures-manifest.py lane-boards`), so the linux lane gets zig
  from the board's own declaration. Its rows are BuildOnly: no lane has an
  aarch64 user-mode QEMU.
  FreeRTOS and bare metal done (2026-11-30): `freertos` and
  `mps2-an385-baremetal` carry Rust pairs on their lanes; `mps3-an536-freertos`
  and `s32z270-freertos` carry C++ pairs (no Rust entry, issue 3040), measured
  to build with zenoh, and since the follow-up below are rows on the
  `freertos` lane too; `s32z270-freertos-rtd` has no lane (gated NXP SDK). The
  example's language is the CLI's answer (`nros board show --json` `entries`,
  the check `nros new` refuses with). Zephyr done (2026-11-30): all five Zephyr
  keys carry Rust pairs; `zephyr`, `mps2-an385-zephyr` and
  `nucleo-f767zi-zephyr` are derived west rows on their lanes, BUILD-ONLY: they
  take no isolation values and bake the image's own default (what a user who
  copies the example builds), and the run side refuses to run one
  (`lane::refuse_build_only_leaf`, reached from `require_west_leaf_in_lane`).
  The `west-leaves` record layout is defined once, in
  `scripts/lib/west_leaf_fields.py`, and every reader takes its columns from
  it. `rpi-pico-w-zephyr` (no lane provisions the RP2040 target) and
  `s32z270-rtu0-zephyr` (needs `hal_nxp`, which the default west manifest does
  not fetch) have no lane. Still to come: NuttX and ThreadX on QEMU, and the
  `nros check` examples step.
- **Follow-up DONE (2026-11-30): every generated cmake row's build dir is
  the CLI's answer.** A C/C++ image row builds into the directory `nros build`
  picks, `build/<coordinate>/cmake`, where the coordinate carries a hash of the
  image's configuration (`-cfg<hash>`). The 248 authored rows used to copy that
  path in by hand (a CLI unit test held each copy to the planner), and a
  derived row could not, so derived rows were Rust-only.
  - **The query:** `nros dev image facts --all --json` plans every image of a
    workspace through `plan_query`, which writes nothing and needs no
    configure, and prints each one's `cmake_build_dir`, the planner's own
    `cmake_build_dir_for`. `the_build_dir_query_is_the_planners_derivation`
    (nros-cli-core) holds the printed value to that function for every
    generated cmake row, and fails when the printed value is mutated.
  - **The manifest derives:** `fixtures-manifest.py`
    `derive_cmake_build_dirs` asks it through `scripts/lib/cmake_build_dirs.py`
    (one query per workspace, ~1.7 s for all 51, cached in the ignored
    `build/fixture-cmake-build-dirs.json` keyed on the CLI's source stamp and
    the tracked inputs' size and mtime), and refuses a hand-written
    `build_subdir` on such a row. The fixture build, `coords`, the inventory
    and the test resolver all read that one value, before any build.
  - **No CLI is UNKNOWN, never a guess:** with no in-tree CLI, or a stale one,
    such a row's artifact root is empty, the lane filter never omits it, the
    run never skips it (`skip_reason_for_workspace_row`), its resolver refuses
    with the remedy, and `coords` and the inventory say so on stderr.
  - **Gate:** `just check fixture-cmake-build-dirs`, whose self-test (no CLI:
    unknown, never omitted; a planted hand-written dir; a non-cmake answer) runs
    on every call and fails under each of its mutations.
  - The two C++ boards above are on the `freertos` lane.
  - Not covered: the 62 Zephyr rows, which build on the west road and keep
    their own artifact roots, and `[[compile_check_fixture]]` outputs inside a
    cmake build dir (issue 2702's own check).
- Every in-tree board key gains at least one example. On main
  (2026-11-29) none of the 17 in-tree board packages has an `examples/`
  directory, so all 19 keys need one, not only the five named when this item
  was filed (`mps3-an536`, `s32z270`, `rpi-pico-w`, `qemu-cortex-a53`,
  `freertos-posix`).
- `nros check <board-package>` (the existing verb, which dispatches by
  package kind) also builds each example, and runs it where the board
  definition names a host or an emulator.
- **Acceptance:** a gate holds that every in-tree board key has an example.
  `nros check` passes on every in-tree board package.

**The shape of a board example** (written before any package gains one, so
each package is mechanical and the gate checks a rule rather than a list):

- **Where.** `examples/<name>/` beside the package's `nros-board.toml`.
  Every in-tree descriptor directory is also its package root (it holds the
  `package.xml`), so a family package with board bundles
  (`nros-board-zephyr/boards/<key>/`) keeps its examples in each bundle.
- **Which board it is for.** An example is for a board key when one of its
  `system.toml` files has an `[image.<id>]` whose `board` is that key or an
  alias of it. Nothing else records it: no table maps examples to boards.
  This is the rule `nros board show` and `nros new --example` already read
  (`nros-cli-core/src/cmd/board_examples.rs`), so the CLI and the gate
  cannot disagree.
- **What it is.** A standalone colcon workspace: `.colcon_workspace`,
  `.gitignore`, and `src/` holding one node package and its bringup. Each
  key gets the template's talker/listener pair (RFC-0135 D7): two examples
  whose content is exactly what `nros new talker --board <key>` and `nros
  new listener --board <key> --template listener` write (Rust, zenoh, with
  each template's stack floor). A lone talker runs and proves nothing about
  delivery; the pair is what `nros run` on a host or emulator board shows
  exchanging messages. Measured on 2026-11-29: the talker scaffold succeeds
  for all 19 in-tree keys and writes the same 8 files for each.
- **Naming.** `examples/talker/` and `examples/listener/` when the package
  provides one board key. A package with several `[[board]]` entries
  (`nros-board-nuttx-qemu`, `nros-board-s32z270-freertos`) has one pair per
  key, named `talker-<key>` and `listener-<key>`, because each image names
  one board.
- **Generated, then committed.** One script writes every in-tree example by
  running the scaffold, so a template change is one regeneration rather than
  19 hand edits. The examples are committed because a user copies them from
  an installed package, where no scaffold has run.
- **The gate** (on the fast line) has two halves, both derived:
  - every in-tree board key has a talker and a listener for it, by the rule
    above (keys from the board catalog, examples from the packages);
  - every generated example equals what the scaffold writes now, so the
    committed copy cannot drift from the template.
- **What `nros check <board-package>` adds.** An `examples` step listing
  each example and the keys it is for. With `--build` it copies each into a
  temporary directory (as `nros new --example` does) and runs `nros build`
  there, then `nros run` where `[board.run]` names a host or an emulator.
  The copy keeps the build out of the package tree. A board whose SDK is not
  installed reports that example as not built, naming the missing SDK, and
  never as passed.
- **Built again, not measured once.** The build half is measured per
  platform PR on host 241, outside the merge lanes. To keep it from rotting
  after that, the fixture manifest DERIVES one build row per example from the
  packages (by the same rule, `scripts/lib/board_examples.py`), rather than
  listing them, so the tier-2 and nightly lanes rebuild each example on its
  coordinate and a broken one surfaces there. The one fact it cannot derive is
  the LANE: a descriptor's `platform` is the software platform, not the
  matrix coordinate whose lane provides the SDK, and which CI lane builds a
  board is about this repository's CI, not the board. So
  `[board_example_lanes]` in `examples/fixtures.toml` states it, and a board
  no lane builds is listed in `[board_example_no_lane]` with its reason. A
  row's lane provides its SDK, so a missing SDK there FAILS the row, as for
  every other row; "not built" is only the `nros check` user path's report.
- **PRs, by platform:** host boards (`linux`, `linux-aarch64-musl`,
  `freertos-posix`, `threadx-linux`) with the script and the gate; then
  FreeRTOS and bare metal; then Zephyr; then NuttX and ThreadX on QEMU. The
  gate's first half lands with the first PR as a ratchet over the keys still
  waiting, and the ratchet reaches zero with the last.

### W8 — First consumer: the out-of-tree TI R5F board package

- **Owner:** nros 118 (phase-575 W2).
- **Status:** OPEN. The "Until then" column landed in #4186 (a39e750033,
  2026-11-17): fixture `nros-tests/fixtures/out-of-tree-r5f` and gate
  `just check out-of-tree-board-images`, extended by #4706 (b683709323).
  Each row tightens with its item (W2, W3, W5, W6, W7, W10), none of which
  has landed (audited 2026-11-26).
- Phase-575 W2's fixture board is built as a board package in RFC-0135's
  shape:
  - a version range;
  - run, flash and console tables;
  - one example;
  - the vendor SDK through its own variable.

  It is found first through `$NROS_EXTRA_BOARD_PATH`, then through the ament
  index once W2 lands.
- **Staged against the items it depends on.** W8 does not wait for them. It
  lands first with what exists, and each check tightens when its item lands:

  | W8 asserts | Until then | Tightens when |
  | --- | --- | --- |
  | the version range refuses an out-of-range nano-ros, and a missing tag warns | the tag parses and is ignored | W3 (parse and listing) and W6 (refusal at build) |
  | `nros setup <key>` provisions it from its `[board.provisioning] tools` | provisioning by hand | W10 |
| the example builds, and runs where `[board.run]` names an emulator, through `nros check <board-package>` | `nros build` and `nros run --dry-run` directly | W7 |
  | `[board.flash] method = "openocd"`, checked with `nros flash --dry-run` | only `[board.run]` and `[board.console]` are stated | W5 |
  | found through the ament index from an installed prefix | found through `$NROS_EXTRA_BOARD_PATH` | W2 |

- The BSP stand-in is a "released SDK root" built from public sources (linker
  script, startup code, UART driver), named by the package's own variable,
  so CI needs no vendor download. The core profile is the in-tree
  `cortex-r5f`.
- **Acceptance:**
  - phase-575 W2's acceptance;
  - every row of the table above at its tightened form;
  - W2's installed-prefix test, passed by this package.

### W9 — Terminology sweep

- **Owner:** unassigned.
- **Status:** OPEN
- Apply RFC-0135 D1 across code identifiers where they are user-reachable, CLI
  help, diagnostics and the book. Measured on 2026-11-18:
  - "board crate": 564 occurrences in `packages/`, 30 in the book;
  - "board descriptor": 162 in `packages/`, 19 in the book;
  - "board package": 106 in `packages/`, 34 in the book;
  - "BSP": 56 in `packages/`, 2 in the book.

  "Board descriptor" becomes "board definition". "Board crate" stays only for
  the optional crate. "BSP" is kept only for the vendor SDK layer. "Board
  support" is kept only for the status.
- Book wording goes through the book owner.
- **Acceptance:** a gate refuses the retired terms in CLI help, diagnostics and
  the book, with an allowlist for historical documents.

### W10 — `nros setup` through the board catalog

- **Owner:** nros 139 AUO (2026-12-06, the manager's assignment; review by nros 175).
- **Status:** OPEN (in review: a board with no index row is provisioned from its
  `[board.provisioning] tools`)
- Found by the AUO J784S4 board's installed-CLI trial (2026-12-06): `nros setup
  j784s4-r5f-freertos` refused with "reaches no index board key", so the store had no
  FreeRTOS, lwIP or mbedtls sources and `nros build` failed in the metadata probe.
- `nros setup <key>` resolves the key through the board catalog (every root),
  taking packages from the in-tree index row where one exists, and otherwise
  from the board definition's `[board.provisioning] tools` (RFC-0135 D2). An
  unknown key is refused with near matches and the roots searched, never with
  "add an index row".
- Landed scope: the catalog read is the SDK root's `packages/boards` plus
  `$NROS_EXTRA_BOARD_PATH` (the trial set it). A board kept only in a
  project workspace's `src/` reaches `nros setup` once W2's discovery does.
  A declared tool the index lacks is refused by name on both roads, `nros
  setup` and the lazy setup before a build. The near-match refusal is still
  to do.
- **Acceptance:** an out-of-tree board package with no index row is
  provisioned by `nros setup <key>`. This is W8's first dependency.

### W11 — Installing a board package compiles nothing

- **Owner:** unassigned.
- **Status:** OPEN
- For a package that announces `kind="board"`, the `nros_cargo` build type's
  colcon install step copies the package, writes the `nano_ros_boards`
  marker, and does not build the board crate (RFC-0135 D5).
- **Acceptance:** `colcon build` on a workspace holding a board package with
  a crate installs it with no compile, and W2's listing finds it.

### W12 — What a library needs from a board

- **Owner:** unassigned.
- **Status:** OPEN
- RFC-0135 D9:
  - a library package declares its needs (hosted C++, heap, threads,
    atomics, minimum RAM) in D8's capability vocabulary;
  - W6's check refuses an image whose libraries a board cannot satisfy,
    before any build.
- **Acceptance:** an image using Eigen, switched to a board without hosted
  C++ (ThreadX RISC-V), is refused before configure, naming the library and
  the missing capability.

### W13 — The book's board pages

- **Owner:** nros 139 AUO book (taken over from nros 139 on 2026-11-26, by
  the manager's assignment).
- **Status:** OPEN. Prose drafted ahead of the CLI; each command is fenced
  with a probe as W2, W6 and W10 land. Builds on #4906's "Add a board"
  step 4.
- Write RFC-0135's User flow as the book's getting-started page for board
  packages, and rewrite "Add a board" around RFC-0135 D2. Fence the commands
  with probes once W2, W6 and W10 have landed.
- **Acceptance:** the flow runs, probe-fenced, from `nros board list` to
  `nros flash --monitor`, with a board switch and an added library.

### W14 — A project and a board package each start in the right shape

- **Owner:** unassigned.
- **Status:** OPEN
- Three changes:
  - `nros new <name> --board <key>` writes the image's `board =`, and the
    scaffold writes nothing platform-specific;
  - `nros board new` emits RFC-0135 D2's shape;
  - `nros board show <key>` becomes the one-board page that RFC-0135 D5
    describes.
- **Acceptance:** a project made with `--board A` builds for board B after
  one line changes, where B's platform differs. A scaffolded board package
  passes `nros check`.

## Acceptance for the phase

- **Switching takes one line.** A user switches a working project to another
  board by changing one line. The result either builds or is refused with
  every reason (W6).
- **Installed packages work from anywhere.** An installed board package is
  listed and usable from any project with no path configuration (W2).
- **The package carries everything.** The first out-of-tree board package
  holds everything needed to build, flash and monitor its board (W8).

## Review

- The user flow was reviewed by the book owner on 2026-11-18, against main's
  CLI. That review found `nros setup`'s index-only lookup (now W10), and its
  notes are folded into RFC-0135.

## Related

- RFC-0064 (board organisation), RFC-0087 (package identity and discovery),
  RFC-0114 (support status), RFC-0115 (emulator-first boards), RFC-0119
  (runner packages), RFC-0133 (discoverability), RFC-0129 (diagnostic codes),
  RFC-0100 (sizing).
- Phase-575 W2: the first consumer.

## Issues homed here

| issue | why it belongs here |
| --- | --- |
| issue 2687 | An out-of-tree FreeRTOS board package had to copy the family's FreeRTOSConfig.h, lwipopts.h and arch/cc.h; found by W8's fixture board. **Resolved 2026-11-23** (ruled shape (a)): the family dir is on every FreeRTOS C build's include path on both roads, its headers named , and W8's fixture board states only its facts. |
| issue 3040 | Found by W7 building each board's talker: `nros new --board <b>` wrote a Rust node for a board `nros::main!` does not know (`mps3-an536-freertos`, `s32z270-freertos`), so the first build failed. The scaffold now refuses it, naming `--lang cpp`, and W7 gives those two boards C++ examples. |
