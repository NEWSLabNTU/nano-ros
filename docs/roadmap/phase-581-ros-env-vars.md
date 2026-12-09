# Phase 581 - One configuration registry: knobs, Kconfig, carriers and environment variables

**Status (2026-11-19). Active: design accepted by the user 2026-11-19; W0 done, W1 next.**
Implements [RFC-0140](../design/0140-configuration-registry.md) as widened on
2026-11-19: one registry with three row kinds (knob, statement, env) and many
contributors; one naming rule with a lint; the 88 settings that break it
renamed, their old spellings refused on every road; an open RMW set, so a
board or RMW package declares its own knobs and environment variables without
editing a central file; and the environment-variable rule of RFC-0140 Part B
(env over statement, warned once; IGNORE with a notice; REFUSE where unsafe).

Each item is one PR, claimed with `just claim phase-581-wN`. Every rename
stage is its own item and lands with its refusals. W10 to W15 (Part B)
depend only on W1 and may run beside W4 to W9.

## Why

RFC-0140's census on `origin/main` (`365ad8d9e6`): 112 registry rows, of
which 30 have an env stem that is not the mechanical form of their TOML key
and 14 a Kconfig symbol that is not their stem; 68 hand-written Zephyr
Kconfig settings outside the registry; 56 typed tenant fields restating the
registry; about 25 run-time variables with no registry; units spelled five
ways; two names that mean one thing at build time and another at run time;
and no way for a package to declare a row. The user ruled on 2026-11-19 that
environment variables and knobs share one registry and one naming scheme,
that rule-breaking names are renamed now with the old name refused, and that
board and RMW packages are self-contained.

## Work items

### W0 - Measure

- **Status:** DONE (2026-11-19)
- **Result:** M5 green and M6 refusing on Zephyr 3.7 and 4.4; `native_sim`
  has no environment; Humble ignores `ROS_NAMESPACE`; `SERVICE_TIMEOUT_MS`
  is core and `LET_BUFFER_SIZE` has no reader; `NROS_NODE_NAME` is read but
  does not rename a component node (filed as issue 2739). Data:
  [`data/phase-581-w0-measure.md`](data/phase-581-w0-measure.md); RFC-0140
  carries the results (D3, D4, D6, D7, D9, D10, Appendix A and B, Decisions
  3, 8, 11). Not measured: Jazzy (no install or image), the `freertos-posix`
  Rust road at run time (no in-tree image), the Cyclone, XRCE and bridge
  rows (no such image built). These are OPEN, not settled: W12 to W15 measure
  each before relying on it.
- The first draft's run-time measurements: a Linux image per road (Rust, C,
  C++) and a `native_sim` image, each variable of RFC-0140 Appendix B set,
  recording whether the process acted on it (Decisions 8 and 11).
  `ROS_NAMESPACE` against stock rcl/rclcpp on Humble and Jazzy (Decision 3).
- **M5:** on Zephyr 3.7 and 4.4, does a member added from an `osource`d
  file join `choice NROS_RMW_BACKEND` (declared with its prompt in
  `zephyr/Kconfig`), select, and refuse a conf assignment of another member?
- **M6:** what Zephyr's Kconfig does with a `prj.conf` assignment to an
  undefined symbol, on 3.7 and 4.4 (the hook refuses retired symbols itself
  either way; this records what a guest sees without the hook).
- The census of the `NROS_MAX_*` demand carriers' readers (cmake,
  `nros_cargo_build.cmake`, `NanoRosMessageBounds.cmake`,
  `NanoRosCodegenCore.cmake`, Rust build scripts), for W7.
- The owner of `SERVICE_TIMEOUT_MS` (read by `nros-c` and the zenoh
  backend); confirmation that `ENTRY_SPIN_MS` has no build-time reader; the
  unit of the seven rows whose help states none; the user-settable cmake
  `NROS_*` entries classified as row, resource or plumbing.
- **Acceptance:** RFC-0140's Appendix B carries a "measured" mark per row and
  any row the run contradicts is corrected in the same PR; M5 and M6 are
  recorded in RFC-0140 D6/D4 with the configure logs under
  `docs/roadmap/data/`; the census lists every reader by file and line;
  Appendix A is corrected where a measurement changes an owner or a unit.

### W1 - Registry schema: kinds, keys, owners, retired spellings

- **Status:** DONE (knob/statement/env rows with `key`, `transitional` and road-tagged `retired`; cmake and Kconfig views byte-identical, `knob_registry.rs` changed only by `retired_spellings` and the `ENTRY_SPIN_MS` row leaving for `[[env]]`; `nros_cli_core::knob_catalog` builds the merged catalog and configure writes `build/nros/knobs/catalog.toml`)
- `knobs.toml` gains the `owner` line, an `[owners]` table, `[[statement]]`
  and `[[env]]` tables, and per-row `key` and `retired`. `id`, `toml` and
  `kconfig` become derived; the generator refuses a row that states one. The
  32 `legacy` spellings and `RETIRED_ENV_VARS` move into `retired` (the
  latter as the `retired` entries of the `NROS_LOCATOR` and
  `NROS_SESSION_MODE` env rows) and `RETIRED_ENV_VARS` becomes a generated
  view. Every env variable of Appendix B gets a row with its disposition.
  `ENTRY_SPIN_MS` becomes an `env` row.
- No rename and no behaviour change: during this item `key` may differ from
  the current spellings, and the generator carries the current spellings as
  an explicit transitional column that W5 to W7 empty.
- **Acceptance:** the four committed views render byte-identical;
  `just check knob-registry` covers the new tables; a row whose `stated` is
  neither a statement key nor a knob key fails generation; the retired-name
  tests of phase-484 W8 and `check-retired-runtime-aliases` pass unchanged.
  The `nros fix` contract (RFC-0140 D4): a retired entry states `factor`
  (positive integer, new = old x factor, absent = 1) and optional
  `from_unit`, or `instead`, never both (the generator refuses both); the
  generated `KnobRow` carries `retired_spellings: &[RetiredSpelling]`; the
  loader exposes the in-memory build of the merged catalog (core plus the
  workspace's package rows, from the same package scan configure uses) and
  `retired_spelling(road, spelling) -> Option<(&Row, &RetiredEntry)>` over
  it, and configure writes `<build>/nros/knobs/catalog.toml` from that same
  call (the file is a cache for cmake and Kconfig, never the only source).

### W2 - Contributors: in-tree packages declare their own rows

- **Status:** DONE (59 knob and 7 env rows moved to six package `nros-knobs.toml` files; every committed view regenerates identical, the render sorts the merged set; C1-C4 and shadowing enforced by the Python reader and by `nros_cli_core::knob_catalog::Catalog::build`, the one Rust loader, with a test holding the provider scan's in-tree set equal to the generated `IN_TREE_PACKAGES`; configure records each package file as a stamp input)
- One loader (`nros_knob_catalog::load`) merges core `knobs.toml` with every
  `nros-knobs.toml` found beside a descriptor by the existing scans (board
  catalog, platform search path, RMW provider scan), enforcing RFC-0140 D2's
  owner derivation and C1 to C4. The zenoh, xrce, cyclonedds, freertos,
  threadx and zephyr rows move to their packages' `nros-knobs.toml`. The
  generator renders the committed views from the merged in-tree set.
- **Acceptance:** the committed views are byte-identical except row order
  (or identical, if the render sorts); a test plants two packages with one
  owner word and asserts C1's message names both files; a package row under
  another owner fails C2; a duplicated spelling fails C3; the same package in
  two roots is reported as shadowed, not refused.

### W3 - Out-of-tree contributors and per-build views

- **Status:** DONE (2026-12-09; landed: the loader split into `nros-knob-catalog` + `nros-knob-build::emit`, `NROS_KNOB_CATALOG` on the cargo, cmake and Zephyr Rust lanes, the ladder's catalog fallthrough, `registry.cmake`, `Kconfig.packages` + `osource`, `<owner>_env.h`, `nros knob list/show` with package and root, `nros knob render --kconfig`, the unlinked-package refusal, and both fixtures' knob and env row. Superseded: the image's run-row table, because each package sweeps its own `run:` retirements where its session opens (RFC-0140 D11 amendment, W10). Landed since: a board descriptor states a package's knob as `[knobs.<owner>] <name>`; `Knobs::from_board_table` carries a group the compiled registry does not hold into `Knobs::registry` as an unchecked package key, the CLI's board rung checks it against the workspace's merged catalog (type, range, a package the image does not link) and delivers it as its env row on every road below the image's own rung, and a build script that meets a package key with no env row prints a `cargo:warning` that it is unvalidated outside `nros` (ruled 2026-12-04). Both G6 runs passed on built images 2026-12-09: `out_of_tree_rmw_zephyr_e2e` (the native_sim acme image's `<build>/zephyr/.config` holds `CONFIG_NROS_ACME_POOL_SLOTS=4`, and it publishes to a native listener) and `check-out-of-tree-board-images` (the board package's own knob reached its build script, in C, C++ and Rust images). The acme linux image was built with `nros build` and printed `acme rmw: pool_slots = 4`)
- `nros configure` writes `<build>/nros/knobs/catalog.toml` and names it as
  `NROS_KNOB_CATALOG` (cargo `[env]` `relative = true`, cmake `-D`); the
  ladder `nros_zephyr_build::knob()` falls through to it;
  `nros_knob_build::emit()` for a package's build script;
  `<build>/nros/knobs/registry.cmake`; `<build>/nros/Kconfig.packages`,
  `osource`d by the module `Kconfig`; `<build>/nros/knobs/<owner>_env.h`;
  the image's run-row table generated into the entry; `nros knob list` and
  `show` over the merged catalog with package and root columns;
  `nros knob render --kconfig <package>` for a package that is its own Zephyr
  module (the guest case). `Knobs::registry` becomes the parsed shape for
  platform and board files, validated against the catalog.
- **Acceptance (RFC-0140 G6):** the out-of-tree RMW fixture
  (`fixtures/out-of-tree-rmw/`, `acme`) and the outside board fixture
  (phase-577 W8) each declare one knob and one env row with no edit outside
  the fixture; the image states the knob in `[image.<id>.knobs.acme]` and the
  package's build script reads the stated value (asserted from its output);
  the `native_sim` variant of the acme image sees the knob in
  `<build>/zephyr/.config`; `nros knob show acme.<name>` prints it with its
  package; an image stating a knob of a package it does not link is refused
  naming the owner.

### W4 - The naming rule and its lint

- **Status:** DONE (`nros_knob_catalog::naming` refuses a row that breaks N1 to N8 at load, in `Catalog::build` and a build script's `parse_own_file`, naming row and rule; the gate `just check config-names` on the fast line over the merged registry, the fixtures' package files and the hand `zephyr/Kconfig` symbols; rule data, unit allowlist (each term with its reason), the five `[[framework]]` Kconfig exemptions and the baseline in `packages/tooling/nros-knob-catalog/config-names.toml`, whose `[[case]]` corpus both implementations run; N8 reads `nros-sdk-index.toml` through the generated `RESOURCE_ENV_VARS`. The baseline is Appendix A's 88 entries (the `locator` statement's Kconfig symbol added to A.2 by the 2026-11-20 ruling), 13 of them judgements held by a presence probe; the gate fails on a new violation, a fixed entry and a count that is not `baseline_entries`. The baseline is 86 since the clock rows retired `CONFIG_NROS_EPOCH_FROM_ZENOH` and its `_INTERVAL_MS` into `clock.source` and `clock.hlc_interval_ms`)
- N1 to N8 enforced by the loader (so a downstream package with a bad name
  fails to load), and the gate `config-names` (RFC-0140 G1) running it over
  every in-tree contributor, with a baseline equal to RFC-0140 Appendix A
  that may only shrink. The unit allowlist (`mtu`, `baud`, `frames`) lives in
  the lint with a reason per term. The lint reads `nros-sdk-index.toml` so a
  setting cannot take a resource's variable (N8).
- **Acceptance:** the self-test plants one violation of each rule in a
  temporary catalog and the gate names the row and the rule; the baseline has
  88 entries and the gate fails if a new violation appears or if an entry is
  fixed but not removed.

### W5 - Renames, batch 1: structure and units (registry rows)

- **Status:** DONE (2026-11-21, the `nros fix` table test ran in W15)
- The table test (`fix::tests::nros_fix_handles_every_retired_spelling_by_its_road`)
  covers every retired entry of the compiled registry, once phase-578 W4
  landed: [data](data/phase-581-w15-measure.md) section 8.
- The Appendix A.1 rows whose reasons are S, U or F: the 15 three-segment
  keys flattened (`zenoh.wire.*`, `zenoh.limits.*`, `zenoh.tx.*`), the `_size`
  / `_len` / `_buf_size` / `_kb` / `_u64s` rows to `_bytes`, and the four
  platform heap and stack carriers folded into `memory.heap_bytes` and
  `memory.app_stack_bytes` (one carrier each; each platform's build converts
  at the one place that writes its RTOS configuration;
  `memory_env_key_for` deleted). `NROS_THREADX_BYTE_POOL_KB` (PR #4355) becomes
  `threadx.byte_pool_bytes` (x 1024), its derived default unchanged. Every tracked use updated (the tracked
  `[knobs.zenoh.tx]` table in one platform file and two
  `[image.<id>.knobs.zenoh.limits]` tables, the other image tables, C/C++ readers of the
  Kconfig symbols, fixture drivers).
- **Acceptance:** each old spelling is refused on each road its tag names,
  with the message naming the new key and, for a unit change, the factor
  (RFC-0140 G5, generated cases); `nros fix`'s table-driven test over every
  retired entry passes (each renamed `toml:`/`env:` spelling is rewritten,
  its value scaled by the factor and range-checked against the new row; a
  `kconfig:`/`cmake:` spelling is reported, not edited; an `instead` entry
  offers no edit); `just ci gate` green; the W4 baseline
  shrinks by exactly the renamed rows; one Zephyr, one FreeRTOS and one
  ThreadX image built before and after have identical `.config` values and
  identical `nm` sizes of the affected pools (measured, numbers in the PR).

### W6 - Renames, batch 2: owners, hand Kconfig, run-time and carriers

- **Status:** DONE (2026-11-21; the `nros fix` table test ran in W15, as W5's)
- The Appendix A.1 rows whose only reason is P or K (the `params` family,
  the smoltcp rows to `net.*`, `zenoh.*` owner words); the 13 hand Kconfig
  symbols of A.2 (`CONFIG_NROS_ZENOH_LOCATOR` among them, retired as a
  `kconfig:` spelling of the `locator` statement); the 3 run-time renames of A.3 (the 6 retired `ZENOH_*` are
  W13's); the 6 build carriers of A.4, including the build-time
  `NROS_LOCATOR`/`NROS_DOMAIN_ID`/`NROS_NODE_NAME` reads moving to
  `NROS_ENTRY_*` (refusal for `NROS_DOMAIN_ID`, a build note for the two
  that stay run-time names).
- **Acceptance:** as W5 (refusals per road, `nros fix` table test, gate baseline shrinks, same
  `.config` before and after); a guest Zephyr project (no `system.toml`) with
  `CONFIG_NROS_CYCLONE_CONFIG_XML` in its `prj.conf` fails configure with the
  hook's message naming the new symbol; a FreeRTOS fixture build with
  `NROS_DOMAIN_ID` exported is refused naming `[system] domain_id`; a linux
  image built with `NROS_LOCATOR` exported builds, and runs with it.
- **Fallout:** [issue 2938](../issues/archived/2938-zephyr-fixture-locator-define-rename.md).
  The Zephyr fixture leaves' signature recorded the locator's value, not the
  renamed define, so persistent build dirs re-configured without it and every
  native_sim router cell dialled the wrong port.

### W7 - Renames, batch 3: the demand and pool split

- **Status:** DONE (2026-12-04; the last item, a Zephyr Rust image's pool sizes, measured: the Rust lane's zenoh pools equal the C lane's for the derived and a stated-0 demand, floor included; the `nros fix` table test ran in W15 and passes, as W5's; the config-names baseline is empty)
- **Result:** the six `entity.max_*` core rows and the zenoh pools as
  carriers with no Kconfig symbol; `transitional` and `KCONFIG_PAIRS`
  deleted; a stated demand reaches its pool through the floor (the module,
  the CLI's carried row, `Knob::from_demand`); stating a pool's key is
  refused naming the demand. The config-names baseline shrinks 12 -> 6, not
  to empty: the six left are A.3's invented `ZENOH_*` variables, retired by
  W13, so the file stays until then. Data:
  [`data/phase-581-w7-measure.md`](data/phase-581-w7-measure.md).
- The six demand facts become core `entity.max_*` rows
  (`CONFIG_NROS_ENTITY_MAX_*`, `NROS_ENTITY_MAX_*`), replacing
  `CONFIG_NROS_MAX_*` and the `NROS_MAX_*` cmake carriers; the zenoh pools
  stay `zenoh.max_*` as carrier rows with no Kconfig symbol, derived from the
  demand through the existing floor (`_nros_c_array_pool_floor`). The `kconfig`
  column is deleted from the generator.
- **Acceptance:** `nros fix`'s table test over every retired entry passes
  (as W5); the `nros fix` table test runs when phase-578 W4 lands; the generator has no per-row Kconfig override; the
  `check-c-array-pool-floors` and `check-c-array-guard-probe` gates pass
  unchanged; a Zephyr image whose declared demand is 0 publishers still gets
  a pool of 1 (issue 1015's case), measured from `.config` and the generated
  header; the W4 baseline is empty and deleted.

### W8 - The open RMW set

- **Status:** DONE (2026-11-20)
- **Result:** `[rmw.zephyr] module = "zephyr"` names the package directory
  holding its `module.yml` (refused with `module_backend` beside it, or when
  not a relative `zephyr` directory, or with no `module.yml`). The member set
  is derived (`RmwIndex::zephyr_module_backends`): in-tree descriptors whose
  `module_backend` names themselves, plus every scanned backend with a
  `module`; `ZEPHYR_MODULE_BACKENDS` is deleted and `module_backend` may name
  any member of the scan. The module hook re-runs Zephyr's own
  `zephyr_module.py` with the root added (it runs after module discovery, so
  setting `ZEPHYR_EXTRA_MODULES` there would be read by nothing),
  `Kconfig.packages` adds `NROS_RMW_<TOKEN>` to the choice, and the hook
  refuses a conf file or `-DCONFIG_*` that selects another member. The three
  in-tree members of the Zephyr and NuttX choices are rendered from
  `[rmw.<os>.kconfig]` in each descriptor by `scripts/gen-rmw-choice.py`
  (`just check rmw-choice`, five negative controls); the members are now in
  name order. Measured on Zephyr 3.7 `native_sim/native/64`: the
  `zephyr-module-rmw` fixture configured and built with no edit outside it,
  the configure printing `stub_rmw: the stub RMW package's own Zephyr module
  CMake runs (CONFIG_NROS_RMW_STUB=y, ...)`; both refusals fired; acme over
  zenoh built (159 s). Data:
  [`data/phase-581-w8-measure.md`](data/phase-581-w8-measure.md). Zephyr
  4.4 measured the same on a second host (build green, module added, both
  refusals). Not measured: the stub
  image is configure and build only, with no fixture row or run test (its
  transport carries nothing).
- `[rmw.zephyr] module = "<dir>"` in the descriptor; the hook adds the
  directory to `ZEPHYR_EXTRA_MODULES`; `Kconfig.packages` adds
  `NROS_RMW_<OWNER>` to the choice (W0's M5: green on 3.7 and 4.4); the
  hook refuses a conf member that disagrees with the image's `rmw`, because
  Kconfig takes the last assignment silently (M5);
  `ZEPHYR_MODULE_BACKENDS` derived from the in-tree members plus the scan;
  the in-tree members of the Zephyr and NuttX RMW choices rendered from the
  descriptors.
- **Acceptance:** a fixture RMW package that is its own Zephyr module
  (a stub transport is enough) configures a `native_sim` image with
  `rmw = "<it>"` and its module's CMake runs, with no edit outside the
  fixture; RFC-0071 D18's unit test compares the derived list with the
  rendered choice; `acme` (built over the zenoh member) still builds.

### W9 - Fold the hand-kept lists

- **Status:** DONE (2026-11-20, in three parts). Every hand setting of
  `zephyr/Kconfig` outside the exempted structure is generated: the 51 of
  the first part (56 on its first base, before the rebase over the clock
  rows took five; recounted in W16) (core `sntp`, `trace`, `console`, `fault`,
  `executor.max_levels`, `boot`, `heap`, `arena`, `violation`, `monitor`,
  `init`; the zenoh, zephyr and cyclonedds packages' rows) and the 10 of
  the second: the four `capability.*` axes and `params.store` (a generated
  west application states them as its image's `NROS_OVERRIDE_<ID>`; the
  store's build variable is `NROS_PARAMS_STORE`), `zenoh.link_serial` (a
  `serial/...` locator implies it; the three conf assignments are gone),
  `xrce.agent_addr`/`agent_port` (the harness passes the port as an
  override), and `NROS_LOCATOR`/`NROS_DOMAIN_ID` (a `[[statement]]` row
  carries its Kconfig definition, rendered into a generated section that
  keeps the prompt). The `[[kconfig]]` table is retired. Build carriers are
  rows (`declared.*` x4, `entity.app_queryables`,
  `entity.declared_depths`, `link.ip`, `freertos.trace`,
  `executor.backing_section`, the last a typed ladder field with an empty
  default and no Kconfig symbol, ruled 2026-11-20); 14 cmake names and the
  remaining build reads are exempt with a reason. The typed tenants are
  GENERATED: `scripts/gen-knob-registry.py` renders
  `nros-platform-config/src/tenants.rs` from the ladder rows (one struct
  per tenant, one field per row, with generated `NAMES`, `or`, `get`), so
  `platform_config.rs` holds no tenant struct and no per-field merge code;
  zenoh's tx/wire/limits split is flattened to its rows. Reading of
  "generated accessors over `Knobs::registry`": the accessors are generated
  FROM the registry's rows as typed fields, not read out of the
  `Knobs::registry` value map, which stays the board-only keys' carrier.
  `Knobs::backends` and `BackendKnobs` are deleted. Gate
  `hand-kept-config-lists` (fast line): 56 tenant fields, 0 hand-written
  (a hand tenant struct is refused even when its fields are rows);
  `packages/tooling/nros-knob-catalog/config-exemptions.toml` holds 66
  exemptions and 0 `[[pending]]`, and the gate holds it at 0. Two hand
  entries main gained after the third part were classified on the rebase:
  the board network file's VLAN tag is the carrier row `net.vlan_tag`, and
  Zephyr's own `LOG_BLOCK_IN_THREAD` pair (conditional defaults only) is
  exempt. Acceptance
  reading (ruled 2026-11-20): identical VALUES, not identical files,
  because a prompt-less bool that is off is not visible and Kconfig writes
  `# CONFIG_X is not set` only for a visible symbol. Measured on Zephyr
  3.7: six talker images and a guest, 0 value diffs against the W8 base
  and against each part (457 to 721 assignments each); the third part's
  `.config` files are byte-identical to the second's. `nros knob list`
  prints 175 rows, the folded settings among them. Data:
  [`data/phase-581-w9-measure.md`](data/phase-581-w9-measure.md). Not
  measured: Zephyr 4.4 (the box's Python is 3.10); the Nucleo serial image
  (its HAL is not in the box's workspace).
- The 68 hand settings of `zephyr/Kconfig` become rows (rendered through
  `kconfig_if` / `kconfig_attrs`); the 9 structural entries and the NuttX
  menus go into `config-exemptions.toml` with a reason each; the typed
  tenant structs of `platform_config.rs` are replaced by generated accessors
  over `Knobs::registry`; `Knobs::backends` is deleted; the 22 unregistered
  build-script names and the classified cmake entries become rows or
  exemptions. Gate `hand-kept-config-lists` (RFC-0140 G4). The native_sim
  kernel heap default becomes independent of the RMW member, so an RMW that
  is its own Zephyr module (W8) needs no heap `configdefault` of its own.
- **Acceptance:** the gate's self-test plants a hand `config NROS_X` outside
  the block and a new typed field and names both; `zephyr/Kconfig` outside
  the generated blocks holds only the exempted entries; `nros knob list`
  shows the folded settings; a Zephyr `native_sim` and an `mps2_an385` image
  have identical `.config` VALUES before and after (ruled 2026-11-20): every
  symbol keeps its value, but a folded bool that is off loses its
  `# CONFIG_X is not set` line in a `system.toml` image, because the knob
  section is prompt-less and Kconfig writes that line only for a visible
  symbol, so byte identity is not reachable.
- **Gap found after landing (2026-12-03):** the acceptance compared `.config`
  values and never ran the pre-build board check over every image a moved
  row reaches. W9 moved the serial link into
  `zephyr_talker_node_bringup:mps2_serial`'s `serial/uart@40005000` locator,
  and the board check refused it (NROS-0018) because `mps2-an385-zephyr`
  listed only `tcp` and `udp`; the tier-2 matrix caught it. Fixed by #5381
  (the board lists `serial`). A later fold's acceptance runs the board check
  over each image whose link or transport a moved row changes.

### W10 - The shared run-time reader, `nros-env`

- **Status:** DONE (2026-11-21)
- **Result:** every acceptance item ran. The NuttX one is a lasting test:
  fixture row `nuttx_env_probe` builds an NSH-entry NuttX QEMU arm-virt
  kernel on the make road, in the row's own clones of the pinned kernel and
  apps commits, with one builtin, `nros_env_probe`, that resolves
  `ROS_DOMAIN_ID` through `<nros/env.h>`; test
  `nuttx_nsh_env::nuttx_nsh_ros_domain_id_from_env` types NSH `set` / `unset`
  before each run and sees 42 from the environment, the default 0, and a
  refusal for `abc`. It passed, before and after a forced rebuild. The row is
  a `[[compile_check_fixture]]` (`fixture-script`, platform `nuttx`, the
  `cyclone_slirp_guest` precedent), so the test is a `NonCell::Probe` and not
  a matrix cell: no `[[fixture]]` builder builds a make-road kernel, and what
  it checks is one platform contract (NSH's environment reaching the reader),
  not a matrix workload. How to reproduce it, and a make-road `distclean` gap
  it found (fixed by issue 2781; the fixture now cleans with `make distclean`),
  are in [data](data/phase-581-w10-measure.md) section 4.
  Landed: the crate `packages/core/nros-env` with `get`, `resolve`,
  `notice_if_set`, `refuse_if_set`, `refuse_retired`, `sweep`, the
  once-per-row bitset and the C ABI behind `<nros/env.h>`; core's rows
  generated into `nros-env/src/rows.rs`; `nros::env` keeps its ladder and
  `report` on top of it, and issue 2714's two functions are per-row
  `nros_env::overrides` / `nros_env::resolve` calls; the reader is compiled
  for NuttX and the NuttX board resolves through it; the Cyclone and XRCE
  `run:` retirements moved out of `retired_env.rs` into each package's
  generated `<owner>_env.h`, refused where its session opens, and their two
  `check-rmw-agnostic` exemptions are deleted; `nros_knob_build::emit`
  renders a package's env rows as `nros_env::EnvRow` statics when the
  package depends on `nros-env`. The sweep's IGNORE notices are built but
  OFF (`nros_env::SWEEP_NOTICES`; W14 turned them on). Superseded: the
  image's generated run-row table of D5, because each package sweeps its own
  rows where its session opens (ruled 2026-11-21). Measured in
  [data](data/phase-581-w10-measure.md).
- RFC-0140 D11: `get`, `resolve`, `notice_if_set`, `refuse_if_set`, the
  once-per-row bitset, the startup sweep over the image's generated run-row
  table and every `run:` retired spelling, the C ABI and `<nros/env.h>`;
  package rows from `$OUT_DIR/nros_knobs.rs`. `nros::env` keeps its ladder and
  `report`; issue 2714's two functions become per-row calls with unchanged
  output. Compiled for Linux and NuttX (Decision 9). The package `run:`
  retirements W6 left in core's generated `retired_env.rs` (cyclonedds and
  xrce spellings) move to each package's own table, and the
  `check-rmw-agnostic` exemptions W6 added for them are deleted.
- **Acceptance:** issue 2714's `host_connect_facts` test passes unchanged; a
  unit test resolves one row twice in one process and sees one warning; a
  freestanding build of `<nros/env.h>` returns NULL without linking `getenv`;
  a NuttX QEMU image reads `ROS_DOMAIN_ID` set by NSH `set`.

### W11 - The gate `config-reads-through-registry`

- **Status:** DONE (2026-11-21)
- **Result:** `just check config-reads-through-registry` on the fast line
  (buildless, `scripts/check/check-config-reads-through-registry.py`). It
  reads every tracked Rust and C/C++ source except `nros-env`, the CLI, the
  test harness and test targets (1282 files): 651 read calls, including
  every call of 39 helpers that forward a name, and 131 watches, from build
  directives and from the names a descriptor hands a build script. Three
  verdicts are bypasses: a name no row, resource row, exemption or
  toolchain variable spells; a package-owned name read by core; an `env`
  row read outside `nros-env`. A name the scan cannot read needs a reasoned
  entry (31). Today's bypasses are the drop-only ratchet
  `.config/config-reads-baseline.toml`: 104 entries, 163 files, 230 reads
  (188 unregistered, 39 env-row, 2 package-owned: `nros-platform-config`
  resolving the zenoh connect budget, 1 dynamic: the six invented
  `ZENOH_*`). The self-test plants a bypassing `getenv`, an unknown
  `rerun-if-env-changed=NROS_X`, a forwarder call and a core file reading
  `NROS_ZENOH_*`, and names each with file and name. Measured in
  [data](data/phase-581-w11-measure.md).
- RFC-0140 G3: run-time reads outside `nros-env` and build-script reads
  (`rerun-if-env-changed=`, build-script `env::var`, `option_env!`) must name
  a registry row, a resource row or a cargo/toolchain variable; hand-written
  core code may not read a package-owned name. File set from `git ls-files`;
  ratchet baseline of today's bypasses.
- **Acceptance:** the self-test plants a bypassing `getenv` and an unknown
  `rerun-if-env-changed=NROS_X` and the gate names file and name; a core
  file reading `NROS_ZENOH_*` by hand fails.

### W12 - Batch: the identity rows

- **Status:** DONE (2026-11-21)
- **Result:** the six rows read through `nros-env`, and `NROS_RMW` and
  `NROS_SESSION_MODE` warn once when they override a stated value (the
  image's `rmw`, the session file's `mode`; `nros_env::resolve_from` names
  where a statement lives). Issue 2739 is fixed on main
  (`nros_node::executor::env_identity`, user ruling 2026-11-27):
  `NROS_NODE_NAMESPACE` replaces every node's namespace, `NROS_NODE_NAME`
  renames the node only in an image that states one node and is otherwise
  ignored with a notice, each warning once where it applies, and launch
  remaps stay keyed by the stated identity. W12 reconciled onto that rule
  (2026-11-29): its own rename-every-node override is gone, and what W12
  adds is that the C executor node's struct and the C++ node handle's name
  mirror the record `env_identity` resolved, so `rcl_node_get_name` answers
  what the graph shows. A set `NROS_SESSION_MODE` wins over the session file
  (its `mode` property is left out of the open; `nros_node::env_override`
  now holds only that). `NROS_RMW` is compared, never
  selected. The `freertos-posix` Rust road resolves through
  `nros::env::resolve_hosted` (Decision 11), without the warning, like
  `threadx-linux`. The three PX4 Rust companions read through
  `nros::env::resolve_hosted` (built here against PX4's `msg` tree), so
  W11's baseline loses the `ROS_DOMAIN_ID` entry and three of
  `NROS_LOCATOR`'s four files (103 to 102 entries, 165 to 159 files over the baseline W11 carries after its rebase); the
  uORB bridge's `NROS_LOCATOR` read stays, for W15 (it builds only in a PX4
  SITL tree).
  Acceptance ran per row on C, C++ and Rust `linux` images:
  `packages/testing/nros-tests/tests/host_connect_facts.rs` (a third image per language, `<lang>_identity`,
  and two new tests, one against a router reading the graph); the
  `freertos-posix` Rust road was measured once by hand, because a lasting
  fixture there needs a `(FreertosPosix, Rust)` matrix cell from the
  board-support registry (ruled 2026-11-21: W16, with that board-support
  row). Measured in [data](data/phase-581-w12-measure.md).
- Ruled 2026-11-21: `NROS_SESSION_MODE` over the file's `mode` (a
  behaviour change, stated as one), `NROS_RMW` compare-only, and the C
  `main.h` macro are accepted. The same ruling accepted renaming every node;
  main's fix for issue 2739 superseded that with the node-count rule (user
  ruling 2026-11-27), and W12 follows main.
- `ROS_DOMAIN_ID`, `NROS_LOCATOR`, `NROS_RMW`, `NROS_NODE_NAME`,
  `NROS_NODE_NAMESPACE`, `NROS_SESSION_MODE` through `nros-env`, with the
  mismatch warning for the four issue 2714 did not cover; the
  `freertos-posix` Rust road reads them (Decision 11).
- Fixes issue 2739: `NROS_NODE_NAME` / `NROS_NODE_NAMESPACE` are read on
  every Linux road today and silently change nothing for a component or
  application-named node (measured in W0); W12 must make the read act or make
  the row IGNORE with a notice.
- **Acceptance:** per row, on Rust, C and C++ images: env unset uses the
  stated value; env set uses the env value; the warning appears exactly when
  both are set and differ, once.

### W13 - Batch: the middleware files and the `ZENOH_*` retirement

- **Status:** DONE (2026-11-21)
- **Result:** the zenoh package reads its own rows through `nros-env`
  (`nros_knob_build::emit_env` renders its `nros-knobs.toml` env rows), in
  the Rust shim both roads link, and sweeps them where its session opens: the
  six `ZENOH_*` refuse the open, each naming its `ZENOH_CONFIG_OVERRIDE` key.
  `ZENOH_CONFIG_OVERRIDE` is read in `rmw_zenoh`'s syntax, each entry lowered
  by `nros-zenoh-session-config` as the same key of a file and applied over
  the baked table or the `ZENOH_SESSION_CONFIG_URI` file; it warns once
  naming the baked file's keys it changed, and `ZENOH_SESSION_CONFIG_URI`
  warns once that it replaces a baked file. `CYCLONEDDS_URI` warns once on an
  image with a baked Cyclone file that the two compose (the backend's own
  line; the read and the line move behind `<nros/env.h>` in W15).
  `NROS_BRIDGE_<N>_*` read through `nros_env::resolve_named_from`, compared
  with the `[[domain]]`; a domain that is not a number refuses. Acceptance
  ran on C, C++ and Rust `linux` images (`packages/testing/nros-tests/tests/host_connect_facts.rs`, four
  new tests, 7 of 7 PASS): the override acts (no `NROS_LOCATOR`, the node
  reaches a router's graph only through it), each of the six refuses (18
  runs), each file row warns exactly when a file was baked, and the Cyclone
  warning says the two compose. W11's baseline 102 to 98 entries (159 to 155
  files), the naming baseline 6 to 0. The `nano2nano` peer and TLS tests,
  moved from `ZENOH_LISTEN` / `ZENOH_TLS_ROOT_CA_CERTIFICATE` to
  `ZENOH_CONFIG_OVERRIDE` keys, pass. Ruled 2026-11-21: the Cyclone line on
  `stderr` until W15, "baked" as a non-empty baked table, the override's
  warning only over the baked file, `emit_env`, and a non-UTF-8 URI read as
  unset are accepted; the override's `mode` wins over `NROS_SESSION_MODE`,
  warned once naming both when they disagree (implemented and tested).
  Measured in
  [data](data/phase-581-w13-measure.md).
- `ZENOH_SESSION_CONFIG_URI`, `ZENOH_CONFIG_OVERRIDE` (RESPECT on both roads,
  lowered by the session-file reader), `CYCLONEDDS_URI` (compare and report
  only), the six invented `ZENOH_*` REFUSED naming their
  `ZENOH_CONFIG_OVERRIDE` key (Decision 4), `NROS_BRIDGE_<N>_*` against
  `[[domain]]`.
- **Acceptance:** a C/C++ Linux image acts on `ZENOH_CONFIG_OVERRIDE`
  (measured as in W0); each of the six refuses the boot naming its
  replacement key; each file row warns once when the image baked a file; the
  Cyclone warning says the two compose.

### W14 - Batch: IGNORE and REFUSE rows, logging

- **Status:** DONE (2026-11-21)
- **Result:** `nros_env::SWEEP_NOTICES` is on: every set IGNORE row prints
  `<VAR> is set, but nano-ros does not read it: <help>` once per process on
  logger `nros.env` (core's sweep at each hosted resolve, the zenoh
  package's at each session open). The sweep decides a REFUSE row's
  `condition` (`NAME=VALUE` clauses joined by `&&`): `ROS_SECURITY_ENABLE`
  refuses on `ROS_SECURITY_ENABLE=true && ROS_SECURITY_STRATEGY=Enforce`
  and is noticed as ignored when set otherwise. `RMW_IMPLEMENTATION` is
  compared at the hosted resolve with the implementation identifier of the
  backend the resolved config opens on (`nros_rmw_cffi::backend_identifier`;
  the library's stem, without `rmw_` and `_cpp`, contains the identifier, a
  derivation because a core crate names no backend) and noticed only when
  it does not; `Context.rmw`'s hint reads
  it through `nros_env::get` (W11's baseline 98 to 97 entries). The two
  `RCUTILS_*` console variables are read into `nros_log::console` by the
  hosted resolver (and the `linux` board and the C entry when they install
  the sink); the POSIX port's sink (every `nros_log` record, Rust, C and
  C++) and the `linux` board's stdout `log` bridge render rcutils' tokens and
  colour. Acceptance ran on a new C image opening two sessions
  (`bins/env-notice-probe-c`, `packages/testing/nros-tests/tests/host_env_notices.rs`) and on the C, C++
  and Rust identity images (`packages/testing/nros-tests/tests/host_connect_facts.rs`): each of the 14
  IGNORE cases noticed exactly once over two sessions with no other notice;
  `RMW_IMPLEMENTATION=rmw_zenoh_cpp` silent on all three roads,
  `rmw_cyclonedds_cpp` noticed once; enforced security refuses naming the
  row and what to do, before any session opens, on all three roads; the C
  image's line follows `RCUTILS_CONSOLE_OUTPUT_FORMAT='[{severity}]
  {message}'` and `RCUTILS_COLORIZED_OUTPUT`, and the C, C++ and Rust
  identity images' notice line follows a format. Rulings of 2026-11-21: an
  IGNORE row's `silent` values (stock ROS 2's defaults:
  `ROS_LOCALHOST_ONLY=0`, `ROS_AUTOMATIC_DISCOVERY_RANGE=SUBNET`,
  `ROS_DISABLE_LOANED_MESSAGES=0`) are not noticed, so a sourced Humble
  shell gains no boot line; `{time}` is the wall clock where the platform
  has one; D9's `RMW_IMPLEMENTATION` row says the match is derived.
  Measured in
  [data](data/phase-581-w14-measure.md).
- The notices of RFC-0140 D9 (discovery range, `RMW_IMPLEMENTATION` when it
  maps to another backend, `ROS_NAMESPACE` per W0, `ROS_LOG_DIR`, `ROS_HOME`,
  the two ignored `RCUTILS_*`, loans, `ZENOH_ROUTER_CONFIG_URI`, non-enforced
  security); the refusal for enforced security; `RCUTILS_COLORIZED_OUTPUT`
  and `RCUTILS_CONSOLE_OUTPUT_FORMAT` in the Linux console sink on every road
  with it (Decision 5).
- The startup sweep's IGNORE notices exist since W10 but are off
  (`nros_env::SWEEP_NOTICES = false`, ruled 2026-11-21: a sourced ROS shell
  must not gain boot lines before they are measured); W14 flips it.
- **Acceptance:** per IGNORE row, set it, boot an image with two sessions,
  find the notice exactly once; `RMW_IMPLEMENTATION=rmw_zenoh_cpp` on a zenoh
  image prints nothing; per REFUSE row, the boot fails naming the row and its
  replacement; a C image's console output follows
  `RCUTILS_CONSOLE_OUTPUT_FORMAT='[{severity}] {message}'`.

### W15 - Batch: operational rows and the embedded build note

- **Status:** DONE (2026-11-21)
- **Result:** every item ran. Each operational row has one reader in
  `nros-env` (`entry_spin` and its siblings, `path`, `is_on`; C:
  `nros_env_entry_spin_ms`, `nros_env_warn_once`), a direct dependency of
  `nros-c`, `nros-cpp` and the boards: `NROS_ENTRY_SPIN_MS`'s seven readers are one (the two C
  funnels through the nros-cpp FFI `nros_cpp_entry_spin_ms`); the step, the
  expected callbacks, census, profile, trace, dump, `RUST_LOG`, the XRCE
  baud and the Cyclone test controls read through it. `<nros/env.h>`
  answers "unset" inline on every target with no environment, so the
  Cyclone and XRCE backends call it on every road: their reads, their
  retired-spelling refusals (the generated
  `nros_<owner>_env_refuse_retired()`, both renderers) and the Cyclone
  compose warning, now on logger `nros.env`. W11's baseline is empty and
  deleted (98 entries, 152 files): 14 `env-row` names routed through
  `nros-env`, the 2 `package-owned` reads moved with the zenoh connect
  budget into the zenoh package (`build_connect_budget.rs`), and the 80
  `unregistered` names are `read` exemptions in `config-exemptions.toml`
  (82 on the old base, less the two retired heap and stack names main
  stopped reading),
  decided by one rule (a resource row only for a name that locates an index
  entry nano-ros provisions; none did, two candidates are named); the gate
  now fails every bypass. The PX4 uORB bridge reads `NROS_LOCATOR` through
  `<nros/env.h>`, built on the PX4 lane. The boot line names the backend the
  config opens on: `rmw zenoh (baked)` on all three roads. D10: the board
  fact `[board.capabilities] process_env` (inferred from the platform) and
  the note, printed where an image is planned; a CLI test configures an
  embedded image with `ROS_DOMAIN_ID=5` and finds it once, with nothing set
  none. Owed from W5 to W7: `nros fix` edits both editable roads, each a move to
  the knob's `[image.<id>.knobs]` key with its value scaled and
  range-checked (rebuilt 2026-11-29 over main's phase-578 W4 `MoveKey`,
  which moves an env name too rather than renaming it), and its table test
  over every retired entry passes (133 moved, 88 reported, 13 manual; on the
  old base, before main's rebuild, 131 rewritten, 95 reported, 6 manual). Measured in [data](data/phase-581-w15-measure.md).
- `NROS_ENTRY_SPIN_MS` (seven readers to one), `NROS_ENTRY_SPIN_STEP_MS`,
  `NROS_ENTRY_EXPECT_MESSAGE_CALLBACKS`, census, profile, trace, dump,
  `NROS_XRCE_SERIAL_BAUD`, the Cyclone test controls, `RUST_LOG` (Rust road)
  through `nros-env`; the board descriptor's `process_env` fact and RFC-0140
  D10's build note.
- From W13 (ruled 2026-11-21): the Cyclone backend's `CYCLONEDDS_URI`
  compose warning is its own `stderr` line beside its read
  (`src/session.cpp`); W15 moves the read behind `<nros/env.h>` and the line
  to logger `nros.env`.
- The Cyclone and XRCE backends refuse their retired `run:` spellings with
  their own environment read since W10 (ruled 2026-11-21); W15 moves those
  reads behind `<nros/env.h>` with the rest of the package's reads.
- W11's baseline (`.config/config-reads-baseline.toml`) is emptied here
  (ruled 2026-11-21): each of its 64 build-plumbing and resource-location
  entries becomes an exemption with its reason in `config-exemptions.toml`
  or a resource row in `nros-sdk-index.toml`, decided per name; and the
  zenoh connect-budget resolver (`resolve_zenoh_connect_timeout_ms`, today in
  core `nros-platform-config`) moves into the zenoh package, so core reads
  no package-owned name (RFC-0140 D2).
- `NROS_METADATA_OUT` (the staging file a metadata probe writes, which
  the CLI names and stamps into place) entered the baseline on W11's
  rebase (ruled 2026-11-29). It is the sibling of the `census.out` env row,
  but no `metadata` owner word existed, and adding one is a breaking
  registry change. Ruled 2026-11-29 (user): a new core owner word
  `metadata`, and `NROS_METADATA_OUT` is the `listed` env row
  `metadata.out`, read through `nros-env` like `census.out` (the variable
  keeps its name; the changelog names the owner word). Done in W15's
  rebase.
- From W12 (ruled 2026-11-21): the PX4 uORB bridge
  (`examples/px4/cpp/bridge/src/uorb_bridge_pkg/src/UorbBridge.cpp`) reads
  `NROS_LOCATOR` through `<nros/env.h>`, compiled on the PX4 lane
  (`just px4 build-bridge-example`); and the boot line names the backend
  the same way on every road (W12 measured `(unique) (default)` on Rust and
  `zenoh (baked)` on C/C++ for one stated `rmw`).
- **Acceptance:** W11's baseline is empty and deleted; `NROS_ENTRY_SPIN_MS`
  has one reader; a CLI test configures an embedded image with
  `ROS_DOMAIN_ID` set and finds the note once, and with nothing set finds
  nothing.

### W16 - Docs

- **Status:** DONE (2026-11-21; CLAUDE.md line proposed, cell moved to W18)
- The CLAUDE.md line is proposed, awaiting the maintainer; the
  `(FreertosPosix, Rust, Zenoh, Workspace)` cell moved to W18 by ruling of
  2026-11-21.
- **Result:** the book's configuration reference is generated by
  `scripts/gen-config-reference.py` from the merged in-tree catalog
  (`knob_registry.parse`, the set every committed view and
  `Catalog::core()` come from). A public knob has one reference page,
  `reference/configuration-surface` (phase-569 W2c, CLI-rendered and
  committed), which this page links to (241 ruling, 2026-12-03); this page
  lists the carrier, internal and retired knobs with what
  each carries, the six statements with the variable that overrides each,
  every `env` row with its disposition, the stated value it is compared
  with and the project that defines it, and every in-tree board's "has an
  environment" (the descriptor's `process_env`, else the platform; the
  generator's self-test holds its platform set to `has_process_env`'s). The
  page is gitignored and written by `just book`, `book-links` and the docs
  workflow (the configuration-surface page, which needs the CLI, is
  committed since phase-569 W2c); `just check
  config-reference` (fast line, buildless) runs the generator's check that
  every one of the catalog's 248 rows is on one page (178 public knobs on
  the surface page; 21 other knobs, 6 statements and 43 env rows here), and
  the self-test plants a public knob missing from the surface page, a
  dropped knob and a dropped env row. The `nros-knobs.toml` format is a reference page of its
  own (`extending/package-knobs`), and the board and RMW chapters each have
  a "Declaring knobs in your own package" section pointing at it (a full
  section put both how-to pages over the charter's 1500-word budget).
  RFC-0036 has an "Environment variables" table, one row per D12
  divergence, and its "Domain ID" section says what landed; RFC-0109 D6a is
  corrected (W0: `native_sim` has no environment; the `ZENOH_*` keys are
  retired for `ZENOH_CONFIG_OVERRIDE`); RFC-0103 D2b and D6, RFC-0049,
  RFC-0071 D18 and RFC-0133 D2 carry an "Amended by RFC-0140" note.
  RFC-0140 Appendix A.2's two epoch rows say what landed
  (`clock.source`, `clock.hlc_interval_ms`), and W9's "56 folded" is
  recounted from the registry: 51 on the branch as rebased over the clock
  rows, which had registered five of the first base's 56 (61 with the
  second part; [data](data/phase-581-w9-measure.md) section 3).
  The `cyclonedds.log` sweep: only one hosted image bakes a tracing
  `cyclonedds.xml` (`examples/workspaces/cpp` `linux_cyclonedds`; the
  embedded baseline sends a trace to `stderr`, issue 1634), and only W13's
  test runs it, in a temporary directory; the file stays as it is, because
  its `<Verbosity>`-only `<Tracing>` is the in-workspace case of issue 1634
  on FreeRTOS, and the hosted backend bakes no baseline (stock Cyclone
  writes the same file).
  W9's aliases are retired: `zephyr.max_tiers` and
  `zephyr.tier_stacks_in_dtcm` leave the zephyr package's rows and are
  `kconfig:`, `toml:`, `env:` and `cmake:` retired spellings of
  `zephyr.max_sched_tasks` and `zephyr.sched_task_stacks_in_dtcm` (default
  `zephyr.stacks_in_dtcm`, the value the alias passed through), refused by
  the module hook and covered by the `nros fix` table test; the module's
  phase-536 deprecation warning for the three old symbols is gone, since all
  three are now refused. The lists are one file: `config-names.toml`'s
  `[[framework]]` is gone (a table there is refused) and the naming rule
  reads `config-exemptions.toml`'s `kconfig` list, through one loader per
  language, `scripts/lib/config_exemptions.py` (both G3 and G4 and the
  naming lint) and `nros_knob_catalog::exemptions` (all five lists, `read`
  included). The provider scan stops at a nested `.colcon_workspace`, and
  the R5F board fixture's root carries `.nros-ignore` (it is a
  `NROS_EXTRA_BOARD_PATH` stand-in, found where it is a root), so `nros knob
  list` at the repository root lists no fixture row (it listed
  `acme.pool_slots` and `fixture_r5f_freertos.uart_rx_slots`);
  `the_checkout_catalog_holds_no_fixture_package` holds the checkout's
  catalog equal to `Catalog::core()`. `NROS_RUST_MAIN_STACK_FLOOR` stays in
  RFC-0140 D7, the W0 data and `config-exemptions.toml`: no per-board
  stack-floor change on main retires it yet.
- **Proposed CLAUDE.md line (awaiting the maintainer):** the knob-registry
  row of the "Where things live" table, replaced by:
  "| A setting's name, every spelling, its Kconfig symbol; a run-time
  variable | the configuration registry (RFC-0140): core rows in
  `packages/tooling/nros-zephyr-build/knobs.toml`, a package's own rows in
  `nros-knobs.toml` beside its `nros-board.toml` / `nros-platform.toml` /
  `nros-rmw.toml` (the format: `book/src/extending/package-knobs.md`),
  merged by one loader per language (`nros_knob_catalog`,
  `scripts/lib/knob_registry.py`); a name that is not a row is an entry
  with its reason in `packages/tooling/nros-knob-catalog/config-exemptions.toml`.
  Views are GENERATED (`scripts/gen-knob-registry.py`; the book page by
  `scripts/gen-config-reference.py`). Naming rule (RFC-0140 D3, `just check
  config-names`): key `<owner>.<name>`, the owner a core `[owners]` word or
  the package's own (its RMW or platform name, a board key with `-` as
  `_`); every spelling is mechanical (`NROS_<OWNER>_<NAME>`,
  `CONFIG_NROS_<OWNER>_<NAME>`, `[image.<id>.knobs.<owner>] <name>`); sizes
  end `_bytes`, durations `_ms`/`_us`; no build name is a run-time
  variable's name. An old spelling is a `retired` entry on the row that
  replaced it, refused on its road (`nros fix` rewrites it). A run-time
  variable is an `[[env]]` row, read only through `nros-env`. A board states
  knobs in a top-level `[knobs.<owner>]`; `[board.knobs]` is refused |"
- **Moved:** the `(FreertosPosix, Rust, Zenoh, Workspace)` cell and its
  lasting test went to W18 (ruled 2026-11-21):
  `packages/boards/board-support-cells.toml` on main has the board's C and
  C++ cells and no Rust one. phase-569 W2c's own items stay there (the gate comparing the page with `nros knob list`,
  `gen-config-surface.py` reading `class`, `config explain` as an alias).
- The book's configuration reference generated from the merged catalog (with
  phase-569 W2c), including the `env` rows and a "has an environment"
  column; a "Declaring knobs in your own package" section in the board- and
  RMW-package chapters; RFC-0036 rows for RFC-0140 D12; RFC-0109 D6a
  corrected if W0 says so; RFC-0103 D2b/D6, RFC-0049, RFC-0071 D18 and
  RFC-0133 carry an "Amended by RFC-0140" note; CLAUDE.md's knob-registry
  line names the contributor files and the naming rule.
- From W13 (done, #5565): a hosted Cyclone image whose baked
  `cyclonedds.xml` turns tracing on writes `cyclonedds.log` into its working
  directory, and a run without one left the file in
  `packages/testing/nros-tests/` on both runners. The harness now starts every
  `nros run` (host image, resolved plan, QEMU, Renode) in its own run
  directory unless the test names one, so the file goes with the run and a
  failing test keeps it with its other logs. The baked tracing stays, for the
  reason W13's sweep gave; `packages/testing/nros-tests/.gitignore` ignores
  the file as a backstop for a writer outside the harness.
- From W12 (ruled 2026-11-21): the `(FreertosPosix, Rust, Zenoh,
  Workspace)` cell, moved to W18.
- Cleanup left by W9 (ruled 2026-11-20): retire the two deprecated aliases
  W9 kept live so the `.config` acceptance held, `zephyr.tier_stacks_in_dtcm`
  (as a `kconfig:` spelling of `zephyr.sched_task_stacks_in_dtcm`) and
  `zephyr.max_tiers` (of `zephyr.max_sched_tasks`); and merge
  `config-names.toml`'s `[[framework]]` list into `config-exemptions.toml`,
  which repeats five of its symbols (the Rust catalog loader reads the
  former). From W15 (ruled 2026-11-21): that merge must also cover W15's
  fifth list, `config-exemptions.toml`'s `read` section (82 names, owned by
  `check-config-reads-through-registry`).
- **Acceptance:** the book's docs gates pass; every row of the in-tree merged
  catalog appears in the generated page (checked by the generator).

### W17 - Follow-up: the names W15 left exempt

- **Status:** DONE (2026-12-04). The two settings came first: issue 2918's
  fix made `NROS_HEAP_SIZE` and `NROS_BAREMETAL_STACK_KB` retired spellings of
  `memory.heap_bytes` and `memory.app_stack_bytes`, refused naming the
  replacement. The resource names were ruled 2026-12-04:
  - `NROS_RISCV64_PREFIX` is retired. A `[tool.*]` row gains `env` (an
    install root) and `retired_env`; `[tool.riscv-none-elf-gcc]` has
    `env = "RISCV_NONE_ELF_GCC_DIR"`. `nros locate tool`, the shell, cmake and
    Rust resolvers (and the test-side probe, a fourth copy that had drifted)
    read it first and search `<root>/bin/<triple>-gcc`; the old prefix is
    refused naming the root and the conversion. The real bug was that
    `nros locate tool` never read the old variable while the builds did.
    `check-cross-toolchain-provenance` R5 holds each cmake `ROOT_VAR` equal to
    its row's `env`.
  - `NV_SPE_FSP_DIR` stays a `read` exemption: Orin SPE is unsupported
    (phase-418 closed 418.4), so there is no version to pin, and a `[gated.*]`
    row would claim support. The `fsp` feature is not deleted here.
- W15 exempted four names in the `read` list that a later stage should
  revisit:
  - `NROS_HEAP_SIZE` and `NROS_BAREMETAL_STACK_KB` are SETTINGS (the
    bare-metal heap and application stack). Register them through a rename
    stage into `memory.heap_bytes` and `memory.app_stack_bytes` (the latter
    scaled x1024), with the old spellings refused on their road.
  - `NROS_RISCV64_PREFIX` is a resource-row candidate: an `env` on
    `[tool.riscv-none-elf-gcc]`. Measure what it changes in `nros locate`
    and setup first.
  - `NV_SPE_FSP_DIR` is a resource-row candidate: a `[gated.*]` row like
    the NXP and TI ones, once its pinned version is established.
- **Acceptance:** each name is a registry row or a resource row and leaves
  the `read` list; a retired spelling is refused naming its replacement.
  Amended by the 2026-12-04 ruling: `NV_SPE_FSP_DIR` stays in the `read`
  list, its reason naming the unsupported board.

### W18 - Follow-up: the `freertos-posix` Rust road's lasting test

- **Status:** DONE (2026-12-04). The board-support row was ruled 2026-12-04:
  the board claims a Rust road, runtime-tested. The rust workspace gains
  `[image.freertos_posix]` (locator `port_of(FreertosPosix, Rust,
  EntryPubsub)`), the row `workspace-rust-freertos-posix` builds it, and the
  `(FreertosPosix, Rust, Zenoh, EntryPubsub, Workspace)` cell, which was
  `BuildOnly` for the board package's own example pair, is `Runtime`.
  `freertos_posix.rs` boots it on a router for delivery, and with
  `ROS_DOMAIN_ID`/`NROS_LOCATOR` unset (both `baked`) and set (both `env`, and
  the session dials the environment's locator).
- Add the `(FreertosPosix, Rust, Zenoh, Workspace)` cell and a lasting test
  of the board's Rust road (the identity rows over the environment, as
  `packages/testing/nros-tests/tests/host_connect_facts.rs` checks on `linux`), once the board-support
  row that makes that cell evidence is ruled: `board-support-cells.toml`
  holds the board's C and C++ cells and no Rust one. W12 measured the road
  by hand ([data](data/phase-581-w12-measure.md) section 6).
- **Acceptance:** a fixture row at that coordinate, modeled by its
  `matrix::CELLS` cell, and a test that boots it with the environment set
  and unset.

## Acceptance for the phase

- One registry: every configuration name nano-ros defines or reads is a
  row, an exempted entry with a reason, or a resource row; G3 and G4 hold it.
- One naming rule: the W4 baseline is empty and deleted, and the loader
  refuses a new violation in-tree or downstream.
- Every renamed setting's old spelling is refused on its road, naming the
  new one (G5).
- An out-of-tree board package and an out-of-tree RMW package each declare a
  knob and an environment variable, and (W8) an RMW package brings its own
  Zephyr module, with no edit to a central file (G6).
- Every run-time variable has a disposition, a test and a row in the book; a
  user who sets one sees it take effect (and a warning if it disagrees with
  `system.toml`) or one line saying it does nothing and what to use instead.

## Related

- [RFC-0140](../design/0140-configuration-registry.md); RFC-0103 (D2b, D6), RFC-0049,
  RFC-0071 (D16, D18), RFC-0133 (phase-569 W2), RFC-0135 (phase-577),
  RFC-0045, RFC-0109.
- Issue 2714 and PR #4285; phase-484 W8 (the retired-spelling pattern).
