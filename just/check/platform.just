# nano-ros gates: platform
#
# Per-platform and per-board rules -- Zephyr, NuttX, FreeRTOS,
# ThreadX, ESP32 -- plus the sched task and Kconfig plumbing.
#
# One of the topic files `just/check.just` imports. The names stay FLAT -- a
# gate is still `just check <name>` -- because `import` merges definitions
# rather than namespacing them, and ~350 references across docs, scripts and
# workflows spell them that way.
#
# Adding a gate here does not touch any other file, which is the point: for
# most of this repo's life every new gate appended to ONE file, and
# `just/check.just` became the worst conflict surface in the tree at 48 of
# 300 commits.

# phase-418 418.3 — an `[arch.*]` profile must be REACHABLE, UNIQUE and wired
# to the right float ABI. phase-385 W1's defect made a check: `[arch.cortex-r52]`
# was defined and never named in the platform's `arch = [..]`, which is the list
# the resolver walks, so the block existed and nothing could reach it. The
# S32Z270 board never noticed because its CMake lane passes `FREERTOS_CFLAGS`
# explicitly; it surfaced months later on the one lane that could not
# short-circuit.
#
# The rule that earns its keep is the third one. `target_match` is a SUBSTRING
# test, and float ABI is spelled twice with nothing joining the spellings — the
# triple's `eabi`/`eabihf` suffix on the Rust side, `-mfloat-abi=` in `cflags`
# on the C side. `hard` is AAPCS-VFP, `soft`/`softfp` is AAPCS base; disagree
# and ld refuses the pair at the END of a cross build with "uses VFP register
# arguments", naming an `rcgu.o` inside an rlib rather than the profile that
# chose the flags. `"armv7r-none-eabi"` is a substring of `"armv7r-none-eabihf"`,
# so the Orin SPE's softfp profile claims the hard-float triple unless it says
# otherwise — a profile that is perfectly well-formed and wired wrong, which is
# the mutation a structure-only gate passes.
#
# The last rule is that one's mirror, and it was found by review AFTER the other
# four were green: a profile must admit at least one PROVISIONED triple. Give
# `cortex-r5` `target_match = "armv8r"` and keep its `target_exclude = "eabihf"`
# and it matches nothing at all — its own veto kills its own match — so it is
# listed, defined, shadows nothing, and offers the ABI rule no pair to judge.
# phase-385 W1 was "a triple with no profile", which panics and is eventually
# found; this is "a profile with no triple", which is silently inert. The build
# resolves nothing either way. It found a third pre-existing instance,
# `config/bare-metal`'s `[arch.riscv32gc]`, deleted by issue 1154.
#
# Buildless: it reads the platform manifests and `config/rust-targets.txt`, and
# invokes no cargo. Self-test on the normal path.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1154")]
arch-profile-resolution:
    @python3 scripts/check-arch-profile-resolution.py

# RFC-0141 D3 (phase-582 W1a) -- the ONE wall-clock epoch store,
# `nros/clock_epoch.h`, against the POSIX port: unset reads 0; after a set the
# reading sits between offset + monotonic before and after; two readings 20 ms
# apart differ by at least 20 ms (a frozen clock fails, which the negative
# control proves); and a set in one translation unit is the read in another
# (the weak definition's one object). Compiles a small C program; ~1 s.
[private]
[group('needs:cc')]
[metadata("topic", "platforms")]
clock-epoch-store:
    @bash tests/clock-epoch-store-tests.sh

# RFC-0132 D3 (phase-560 W9.f, issue 2788) -- the CAN frame driver's weak
# fail-loud defaults on every board with no CAN backend: an entry on
# mps3-an536-freertos that calls the driver links and fails at `open` with
# "not supported" naming the board, a strong definition in another object
# wins, a host-stack board gets no defaults (negative control), and every
# in-tree board that is neither host nor Zephyr is covered on both roads.
# Three tiny cmake projects with the host compiler; seconds.
[private]
[group('needs:cmake')]
[group('needs:cc')]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2788")]
can-board-defaults:
    @bash tests/can-board-defaults-tests.sh

# RFC-0141 D1/D4 (phase-582 W1c) -- boot resolution of the wall-clock source,
# `nros/clock_resolve.h`, and the policy it latches into the epoch store,
# against a fake platform whose clock the test moves: one source; a fallback
# that waits each source's settle time; only the source being tried may
# install; `upgrade = never` refuses every other source; `monotonic` takes a
# source earlier in the list as one counted step, refuses one later, and holds
# a reading that would go backwards until the new source catches up;
# `unstamped` says so once and reads 0; `halt` stops through
# nros_platform_panic naming every source. Negative control: a frozen clock
# fails both "advances" cases. Compiles a small C program; ~1 s.
#
# Also (phase-582 W1d, RFC-0141 D2) the `board` source on the REAL POSIX port:
# a stub hook's instant is the wall clock (and advances); a `board,platform`
# fallback whose hook is unsynced latches `platform`; `unstamped` reads 0;
# `halt` aborts naming the knob; board with NO hook fails to LINK naming
# `nros_board_wall_clock_ns` in the selection-named object; unselected, the
# port names no hook. Negative control: a port with its lazy resolution call
# deleted fails the board-instant case. ~2 s.
#
# The settle window (manager ruling, 2026-11-22): `board` behaves like `sntp`,
# polled within `clock.fallback_settle_ms` and never after the verdict. A late
# hook is waited for, an unanswered one costs the window then `epoch_failure`.
# Negative controls: a selection TU that asks once, and a port that resolves on
# every read, each fail. ~3 s.
#
[private]
[group('needs:cc')]
[metadata("topic", "platforms")]
clock-resolve:
    @bash tests/clock-resolve-tests.sh
    @bash tests/clock-board-posix-tests.sh

# Issue 2934 -- a task that states a priority STARTS on a host that may not
# request real-time scheduling (`tests/posix-task-priority-tests.sh`). The real
# POSIX port, with RLIMIT_RTPRIO lowered to 0 and the refusal proved first (a
# process that can still get SCHED_FIFO is an unmet precondition, not a pass):
# band-priority tasks spawn and run, the refused priority is reported once, an
# inheriting task is unchanged. Negative control: the port without its EPERM
# retry fails to spawn. ~2 s.
[private]
[group('needs:cc')]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2934")]
posix-task-priority:
    @bash tests/posix-task-priority-tests.sh

# The CMake road's clock-selection reader answers the same case table as the
# Rust one (`tests/clock-selection-cmake-parity.sh`, and nros-zephyr-build's
# `the_shared_case_table`), so the two readers cannot drift apart. A rule
# removed from the CMake one fails 2 of its 6 rows.
[private]
[group('needs:cmake')]
[metadata("topic", "platforms")]
clock-selection-parity:
    @bash tests/clock-selection-cmake-parity.sh

# The FreeRTOS port's `board` source (`tests/clock-board-freertos-tests.sh`):
# the real kernel on its POSIX port and the real `nros-platform-freertos`,
# built through its CMakeLists, resolving at the boot point a board entry calls
# from a task after network bring-up (a read before it resolves nothing and
# spends no window): the board within the window, the halt, freertos-posix's
# `platform` (and default) answering the host's CLOCK_REALTIME, and the
# bare-metal arm's `platform` not answering.
# It needs the provisioned FreeRTOS kernel, which no lane claims: CI runs it in
# the job that provisions the kernel (gate.yml, after `workspace-all`). ~20 s.
[private]
[group('needs:cc')]
[group('needs:cmake')]
[group('needs:freertos-kernel')]
[metadata("topic", "platforms")]
clock-board-freertos:
    @bash tests/clock-board-freertos-tests.sh

# RFC-0135 D2 (phase-577 W8) -- a board's CMake module has ONE lookup,
# `nros_board_module_path()` (cmake/NanoRosBoardModule.cmake), so a board
# package outside nano-ros can ship its own and `nros build` can name it
# (`-DNROS_BOARD_MODULE`). Five platform files built the in-tree path by hand,
# which no outside board could satisfy. Refuses a sixth spelling; its selftest
# runs the lookup in script mode (used, in-tree fallback, outside board refused
# by name, OPTIONAL empty, missing module refused). Buildless.
[group('needs:cmake')]
[metadata("topic", "platforms")]
board-module-path:
    @bash scripts/check/check-board-module-path.sh

# A knob's environment rung is read once, at host configure, and baked into the
# build; cmake has no dependency edge on an environment variable. So a knob
# exported, changed or unset after a Zephyr build dir was configured used to be
# dropped silently (issue 2810). The configure now records each read and an
# always-run step refuses the build when the live environment disagrees. Refuses
# a bare `$ENV{}` read of a resolved knob (it bypasses the record) and a Zephyr
# module that stops installing the check; its selftest drives the real helper
# through cmake + ninja: moved, unset and newly exported knobs refuse, an
# unrelated variable and a re-configured dir pass, a no-change build re-runs
# only the check. Buildless, ~2 s.
[group('needs:cmake')]
[metadata("topic", "knobs")]
[metadata("family", "knob-readers")]
[metadata("issue", "docs-2810")]
knob-env-refusal:
    @bash scripts/check/check-knob-env-refusal.sh

# A C/C++ Zephyr image's platform heap scales with the nodes that serve the
# parameter services (issue 2780): each such node owns six request/reply
# buffer pairs there, and the flat 112 KiB arm was priced on one node. Refuses
# a Kconfig arm that is no longer the derive sentinel, a resolver that stops
# pricing from `_nros_zephyr_heap_floor` or loses the one-node fallback,
# and a CLI that stops publishing NROS_ENTITY_PARAM_SERVICE_NODES. Its selftest
# runs the real floor function in script mode: no count or zero nodes derive
# nothing, one node derives exactly 112 KiB, more nodes add 12 buffers each.
# Buildless, ~1 s.
[group('needs:cmake')]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2780")]
zephyr-heap-param-floor:
    @bash scripts/check/check-zephyr-heap-param-floor.sh

# phase-593 W2 -- on a rest-of-RAM Zephyr image the heap is the SRAM above the
# image's highest placement, so a section the link puts there would be handed
# out and overwritten. `scripts/nros-heap-end-check.py` runs after every such
# link (a Zephyr post-build command) and refuses it, naming the section. Its
# negative controls run here: a section at the top of RAM, one straddling
# `_end`, and s32z270's `.last_section` marker, which sits below the arena
# only while the load region ends past it. Buildless, ~0.1 s.
[metadata("topic", "zephyr")]
[metadata("family", "tool-tests")]
[metadata("guideline", "none", "phase-593 W2's heap-placement check; no guideline states it yet")]
zephyr-heap-end-of-ram:
    @python3 scripts/nros-heap-end-check.py --self-test

# The global C++ operators (`zephyr/nros_cxx_heap.cpp`) put every C++
# allocation on the nros heap. Under Zephyr's minimal C++ library (the 3.7
# default) the library defines them too, in `libzephyr.a`, linked whole, so a
# second definition fails every Zephyr C++ link; ours are reached with
# `--wrap` instead (`zephyr/nros_cxx_heap.wrap`). The only lane that caught
# the collision was an advisory cross-build, so this links the same way on the
# host, under both libraries, with a stand-in for Zephyr's definitions, and
# counts allocations reaching the nros heap. ~1 s.
[group('needs:cc')]
[metadata("topic", "zephyr")]
[metadata("issue", "#5705")]
[metadata("guideline", "none", "a link-compatibility probe for one file (#5705's regression), not a general rule")]
zephyr-cxx-heap-link:
    @bash scripts/zephyr/cxx-heap-link-probe.sh

# RFC-0135 D2 (phase-577 W8) -- a board KEY reaches its family through ONE
# CLI function, `orchestration::board_key::board_family`: nano-ros's
# compiled-in table first, then the board catalog, so a board package outside
# nano-ros is not "unknown". Refuses a new direct call to the table in
# nros-cli-core/src. Buildless; selftest on the normal path.
[metadata("topic", "platforms")]
board-key-family-sites:
    @bash scripts/check/check-board-key-family-sites.sh
# phase-575 W1 -- the hard-float Cortex-R5F profile, checked on real objects:
# C and C++ built through cmake/toolchain/arm-freertos-armcr5f.cmake and Rust
# built for `armv7r-none-eabihf` all carry `Tag_ABI_VFP_args: VFP registers`
# and link together; the toolchain file carries `[arch.cortex-r5f]`'s flags.
# Its selftest links a softfp C half against the hard-float Rust half and
# requires ld to refuse it. No board: the FreeRTOS images are W2's. The fast
# line: it builds three tiny objects from a pristine worktree in seconds, with
# whichever arm-none-eabi-gcc the lane has.
[group('needs:arm-gcc-any')]
[group('needs:cmake')]
[metadata("topic", "platforms")]
r5f-hard-float-abi:
    @bash scripts/check/check-r5f-hard-float-abi.sh

# A compact-log image linked without a GNU build-id is refused at link time:
# its records carry the build-id so the host can tell a board running another
# build. Links a two-symbol object through the mps2-an385 FreeRTOS scripts
# with and without a build-id, plus a text object as the negative control.
# The fast line: arm-none-eabi binutils only, under a second.
[group('needs:arm-gcc-any')]
[metadata("topic", "platforms")]
[metadata("guideline", "none", "RFC-0145/phase-578: a compact-log image without a GNU build-id is refused at link time; no guideline states it yet")]
compact-log-build-id:
    @bash scripts/check/check-compact-log-build-id.sh

# phase-575 W2 / phase-577 W8 (RFC-0135 D2) -- a board package kept OUTSIDE
# nano-ros builds hard-float FreeRTOS images in C, C++ and Rust with nothing
# patched. Copies the fixture board package and its vendor SDK stand-in to a
# scratch dir, reaches them only through NROS_EXTRA_BOARD_PATH and the
# package's own FIXTURE_R5F_SDK_ROOT, runs `nros build` in each example, and
# requires every ELF to say `Tag_ABI_VFP_args: VFP registers` and
# `Tag_FP_arch: VFPv3-D16`. Its selftest hands the same check a softfp object
# and requires a refusal. Then states `link_kind = "cmake"` on a copy of the
# board and requires the Rust example to come out of the CMake road (#6204).
# ~3 min warm: four cross builds.
[metadata("tier", "build")]
[group('needs:cli')]
[group('needs:arm-gcc')]
[group('needs:cmake')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "platforms")]
[metadata("issue", "#6204")]
out-of-tree-board-images:
    @bash scripts/check/check-out-of-tree-board-images.sh

# phase-578 W8 — a C image's sizes header and its Rust archive come from ONE
# cargo run. Builds the host C talker with Ninja and reads the build: no
# `_cargo-build_nros_c` in its graph, every C TU compiled the header the
# nros-cpp run placed (ninja's deps log), and the one runtime archive on the
# entry's link (`ninja -t query`) defines that header's variant symbol. Its
# selftest refuses a header from another run and an archive missing the
# variant. ~30 s warm.
[metadata("tier", "build")]
[group('needs:cli')]
[group('needs:cmake')]
[group('needs:cc')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "platforms")]
c-image-one-cargo-run:
    @bash scripts/check/check-c-image-one-cargo-run.sh

# phase-575 W3 — a FreeRTOS image built and linked by TI Arm Clang: the
# out-of-tree fixture board as `fixture-r5f-tiarmclang`, every C TU by
# tiarmclang, the Rust staticlib by rustc, linked by tiarmlnk. Asserts the C
# and C++ images' float ABI and C library, and how tiarmlnk resolves a weak
# board hook between the two compilers' objects (four cases, as GNU ld).
[metadata("tier", "build")]
[group('needs:cli')]
[group('needs:arm-gcc-any')]
[group('needs:cmake')]
[group('needs:tiarmclang')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "platforms")]
tiarmclang-image:
    @bash scripts/check/check-tiarmclang-image.sh

# phase-340 W4 — the artifact-identity budget: how many times one crate is
# COMPILED, and how many dirs one compilation is written into, for a single
# workspace at a single feature set. `examples/workspaces/mixed` is the fixture
# (Rust + C++ node packages over a shared `nros-core`), and today it answers 8
# identities for `nros-core` — three ×2 axes, zero sharing. The numbers and the
# reasoning live in the script; when W2/W3/W5 land, lower them there.
#
# `check-fast`, for two reasons. It is buildless in the strict sense — it reads
# FILENAMES under a build tree that already exists, never invoking cargo, rustc
# or workspace resolution — and it must not be able to fail a BUILD: a
# long-lived incremental tree accumulates rlibs from earlier builds, so an
# over-count from history alone is possible, and a gate that reds a build on
# that gets switched off. Failing a static check whose remedy is "wipe the tree
# and rebuild" is survivable. Consequence, stated rather than hidden: on the
# pristine per-push CI checkout there is no tree and this gate SKIPS (loudly,
# naming the build command); its live coverage is the developer who just built
# fixtures and then ran the tier their change earned.
# issue 0616 — at most ONE Rust archive per image defines the allocator.
#
# The companion to `check-feature-contract` clause (e), which counts
# `#[global_allocator]` DEFINITIONS IN SOURCE — there is exactly one, and there
# always will be. `packages/` has four `crate-type = ["staticlib"]` roots, each
# of which BAKES that one definition into its own `.a`; linking two gives an
# image two allocators while the source still has one. Source counting cannot
# see that, so this asks the artifacts.
#
# Needs built output, so it belongs with the lanes that produce it rather than
# in `check-fast`.
[private]
[metadata("tier", "post-build", "needs a built CMake image link line; `build-test-fixtures` (justfile) runs it after the build, so every fixture lane reaches it (issue 1739: \"no caller found\" was stale)")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-0616")]
archive-lang-items:
    @bash scripts/check-archive-lang-items.sh

# issue 0440's `board-cargo-config-applied` (renamed `board-projections` in
# phase-341 W4) stood here: it asked `nros ws check-board-projections` whether
# every committed `.cargo/nros-board.toml` still matched a fresh render of its
# descriptor.
#
# RETIRED by phase-445 W6 with the projection itself (RFC-0098 D1). A board's
# `cargo_config` now reaches a leaf through `build/<image>/nros-cargo.toml`,
# which `nros configure` and `nros build` rewrite from the descriptor every time, so
# there is no committed mirror left that CAN drift — and the gate's own
# enumeration would have gone empty, printing `board projections OK (0
# leaf/leaves)` forever, which is what a check that can never fail looks like.
# `check-example-cargo-dirs` is what stops the file coming back.

[private]
[metadata("topic", "platforms")]
board-facts-delivery:
    @python3 scripts/check-board-facts-delivery.py

# Phase 215.F.2 — board-crate manifest drift gate. For every
# `packages/boards/nros-board-*` carrying BOTH a `board.cmake` sidecar
# and a `[package.metadata.nros.board]` table, run `nros board info
# <name> --check-drift` and fail on any field-by-field drift between the
# cmake face and the Cargo face. Skips when the in-tree `nros` CLI isn't

# RFC-0064 R5 D4 / phase-375 W7 — a board states its facts ONCE.
#
# The two retired faces: a `board.cmake` sidecar (14 `NROS_BOARD_*` variables)
# and a `[package.metadata.nros.board]` mirror in Cargo.toml. cmake now reads a
# mechanical projection of `nros-board.toml` instead (`nros dev board cmake-vars`,
# written into the build dir per configure), so there is nothing to write twice.
#
# A gate rather than a note because the pressure is real: cmake cannot read
# TOML, and the shortest path from that to a working build is to write the
# values again in a language cmake speaks. That is how the first face appeared,
# and its drift audit then examined zero boards for two independent reasons
# while reporting OK.
[private]
[metadata("topic", "platforms")]
board-descriptor-single-source:
    @python3 scripts/check-board-descriptor-single-source.py

# phase-375 W6 — every Zephyr board this tree BUILDS is one it DECLARES.
#
# The fourth board-addition route, and the one with no record at all: a raw
# Zephyr board id as a string in `examples/fixtures.toml`, with no package,
# descriptor, announcement or registry row. Three ids were built on 2026-09-06
# and one was declared — and that one only because its id had been wedged into
# the `zephyr` descriptor's `names` array for want of anywhere else to put it.
#
# An undeclared board cannot be given a sched task, an owner or a demotion, and
# `check-board-tiers` cannot see it. `qemu_cortex_a53` took this route for
# months.
[private]
[metadata("topic", "platforms")]
fixture-boards-declared:
    @python3 scripts/check-fixture-boards-declared.py

# phase-375 W8 — a board's `cargo_config` is a TOML document inside a TOML
# document, and nothing checked the inner one. A typo (`runnner`, `[targets.x]`)
# travels into a generated `.cargo/config.toml` where cargo silently ignores it,
# and the leaf then builds for the wrong target or links without its flags.
#
# The wave asked for the blob to be DECOMPOSED into fields instead. Measured
# across the seven blobs: they also carry `[unstable]`, `[env]` compiler vars
# and `[patch.crates-io]`, so four fields would cover part of every blob and all
# of none — leaving each board with both fields AND a blob, which is worse than
# the problem. The blob stays and gets the schema check it was missing.
[private]
[metadata("topic", "platforms")]
board-cargo-config-shape:
    @python3 scripts/check-board-cargo-config-shape.py

# phase-445 W2 (RFC-0098 D4) — a board with a Rust triple states `[build]
# target` in its descriptor. The two mps2 boards and both armv8r FreeRTOS boards
# did not, so 19 mps2 leaves carried the triple in the leaf config RFC-0098
# deletes. Hosted and Zephyr boards are exempt by kind, and reported as such.
[private]
[metadata("topic", "platforms")]
board-build-target:
    @python3 scripts/check-board-build-target.py

# phase-522 W3 (RFC-0114 D12) — the board support registry is the only place a
# board fact is typed, and this is its one gate. It regenerates every view
# `scripts/gen-board-support.py` writes and requires each byte for byte, runs
# the registry's predicates (the support levels of RFC-0114 D10/D11, and the
# tiers until phase-522 W4 retires them, via scripts/check-board-tiers.py),
# requires every board row's book run/flash section
# (scripts/check-book-board-run-sections.py), and refuses a board fact typed
# outside the registry where the layout shows one: a `cell(...)` in matrix.rs,
# a hand track list in weekly.yml or the probe harness, a hand ROWS
# tuple in issue 2169's test, a `just probe` recipe with no track, a QEMU run
# block no track covers, a fixture row naming an undeclared board. It replaced
# the `board-tiers` and `book-board-run-sections` recipes, and keeps their
# negative controls as its self-test. Prints its known gaps every run.
# Buildless, ~0.1 s.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2169")]
board-registry:
    @python3 scripts/check-board-registry.py

# RFC-0119 D10 (phase-528 W3): every in-tree board whose registry row says
# `runs = "host"` or `"emulator"` resolves, through the RunPlan resolver, to
# a runner package on the provider search path that announces that runner,
# implements `run` and needs nothing the board's plan leaves empty. A Rust
# test, because the runner choice is `run_plan::resolve`'s and a second
# derivation in a script would drift from it; `cli-tests` runs it with the
# rest of the CLI suite, and this recipe runs it alone.
[group("checks")]
[metadata("tier", "verb", "compiles the CLI test target; its test is one of `cli-tests`' (a `build-serial` gate), which runs on every event that lane does, so a second build-tier entry would only build it twice")]
[metadata("topic", "platforms")]
board-runner-resolves:
    bash scripts/test/gate-nextest.sh board-runner-resolves --manifest-path packages/cli/Cargo.toml -p nros-cli-core --test board_runner_resolves

# A Kconfig line that a later CONF_FILE fragment overrides is a line that does
# nothing, and nothing said so (issue 0876). A RATCHET, not a prohibition —
# shared board fragments are legitimately an override layer. Refresh with
# `python3 scripts/check-kconfig-overridden-values.py --update`, and say why.
# Every `[prereq.*]` key declares who may NAME it (RFC-0062 amendment 3).
# The Rust field defaults to `unclassified` so it could land incrementally;
# without this gate a new key inherits that default and `nros setup --workspace`
# reports a toolchain as a content dependency — the conflation `role` removes.
# phase-422 W7 — every `deploy=`/`board=` a package.xml exports must resolve.
# `nros setup --workspace` turns those values into a provisioning command, so a
# value meaning nothing becomes a remedy that fails. Five namespaces exist for
# the concept; this does not unify them, it stops a value in none of them.
[group("checks")]
[metadata("topic", "spellings")]
[metadata("issue", "docs-0876")]
board-vocabulary:
    @python3 scripts/check-board-vocabulary.py

# phase-447 F1 (issue 1275, RFC-0099 D10) — the west manifests' module
# allowlists must be exactly what `[zephyr_module.*]` declares, per Zephyr line.
# The set used to live ONLY in west.yml, so `west update` fetched 2.5 GB of
# vendor HALs for silicon no board here targets and `nros setup zephyr
# --dry-run` could not price a byte of it. Checked both directions: a module the
# index prices but west never fetches is a fiction, and a module west fetches
# that the index never declares is the original defect.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-1275")]
[metadata("guideline", "GL-0120")]
zephyr-module-allowlist:
    @python3 scripts/check-zephyr-module-allowlist.py

# A board's downstream west fragment (`west-downstream.yml`) holds the projects
# a consumer imports instead of pinning by hand. Its `zephyr-lang-rust` must be
# the line manifest's, each Zephyr module the Zephyr tree's own pin, and every
# west row naming `zephyr_modules` must have its board's fragment declare them
# (the module-fixtures job fetches through it).
[group("checks")]
[metadata("topic", "zephyr")]
zephyr-west-downstream:
    @python3 scripts/check-zephyr-west-downstream.py

# issue 2831 — every patch script a Zephyr patch set runs has a CHECK mode
# (`nros_patch_would_apply` before each write). `check-zephyr-pin-drift` asks a
# shared workspace whether it carries this checkout's edits by running the set
# under `NROS_PATCH_CHECK=1`, and a script without the call would WRITE there.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2831")]
zephyr-patch-check-mode:
    @python3 scripts/check-zephyr-patch-check-mode.py

# issue 2867 — the Zephyr patch scripts that carry a `--self-test` pass it, and
# each self-test still fails with its defect put back. `cargo-features-patch.sh`'s
# had failed at main for an unknown time, because no lane ran it. Buildless.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2867")]
zephyr-patch-self-tests:
    @bash scripts/check-zephyr-patch-self-tests.sh

# issue 2804 — every Zephyr board descriptor STATES `[board.zephyr] lines`
# (the fixture build and the test lane skip a leaf off the run's line from it),
# and the `[zephyr_module.*]` rows naming the board agree: each is on one of its
# lines and in that line's allowlist. A board that stated nothing would mean
# "every line", which reported a 3.7-only board UNMET on 4.4.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2804")]
zephyr-board-lines:
    @python3 scripts/check-zephyr-board-lines.py

# issue 2764 — every script that runs `west update` re-applies the line's patch
# set through `nros_zephyr_apply_patchset`, the one helper that reads the
# workspace's line and runs `patches/<line>.sh`. Two writers had each chosen
# what to re-apply: the sync relied on its caller, and a standalone
# `scripts/zephyr/setup.sh` applied two of ~20 patches.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2764")]
west-update-patchset:
    @python3 scripts/check-west-update-patchset.py

# issue 1254 -- the legacy in-checkout Zephyr SDK path is ASKED of
# `scripts/lib/zephyr-sdk.sh`, never constructed. A fifth hand-built copy
# (issue 1279's registration step) outlived the sweep that moved the other four,
# and on a store-provisioned host it registered nothing, silently.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-1254")]
zephyr-sdk-path-asked:
    @python3 scripts/check/check-zephyr-sdk-path-asked.py

# phase-478 I2 -- the Zephyr module's two checkout refusals (an application,
# and now the SDK, from another nano-ros checkout), run row by row under
# `cmake -P`. No lane has two checkouts, so nothing else ever reaches them.
[group("checks")]
[metadata("topic", "zephyr")]
zephyr-checkout-guard:
    @bash scripts/check/check-zephyr-checkout-guard.sh

# #6351 -- an image's package must configure as the platform its board
# declares: a Zephyr image's owned entry without `find_package(Zephyr)` used
# to configure as a host build, with no error. One row per road, `cmake -P`.
[group("checks")]
[metadata("topic", "knobs")]
[metadata("issue", "#6351")]
[metadata("guideline", "none", "a configure-time refusal's own rows (#6351); no guideline states the rule yet")]
declared-platform:
    @bash scripts/check/check-declared-platform.sh

# #6000 -- several programs from one Zephyr owned-entry package, one sysbuild
# image each: the program selector, the module's sysbuild hook (a strict no-op
# without a programs list) and the per-image carrier import (no leak between
# images, no stale entry), under `cmake -P` with Zephyr's entry points stubbed.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "#6000")]
[metadata("guideline", "none", "the rows of one cmake module's rules (#6000); no guideline states them")]
zephyr-programs:
    @bash scripts/check/check-zephyr-programs.sh

# The Zephyr patch sets against synthetic workspaces: a C-only one (no
# zephyr-lang-rust) is set up with every Rust-module patch SAYING it skipped,
# `zephyr/` stays a hard requirement, and a RELATIVE workspace argument keeps
# the caller's cwd rather than the SDK root the sets `cd` to. ~1 s, tmpdir,
# no Zephyr checkout needed. And GitHub #6837: the host's SHARED workspace
# takes main's patch set only (a branch's is refused, naming the files and the
# private-copy remedy), every apply records the set it leaves, and every
# recipe and per-line set asks that guard before patching.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "#6837")]
zephyr-patch-set-workspace:
    @bash tests/zephyr-patch-set-workspace-tests.sh
    @bash tests/zephyr-shared-workspace-patch-set-tests.sh

# Issue 2878 -- the out-of-tree tracing backend patch against synthetic 3.7 and
# 4.4 `subsys/tracing/` trees: check mode, apply, idempotent, half-applied and
# anchorless trees refused, both patch sets run it. ~1 s, tmpdir, no Zephyr
# checkout needed; the live image is `just zephyr test-tracing-custom-backend`.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2878")]
zephyr-tracing-custom-backend-patch:
    @bash tests/zephyr-tracing-custom-backend-patch-tests.sh

# GitHub #6881 -- N concurrent applies of a new patch set to one workspace:
# locked, all succeed and each edit lands once; unlocked with plain writes
# (the negative control), the race shows. Also: atomic writes keep a file
# whole when a write fails, and every patch body and per-line set uses both.
# ~2 s, tmpdir, no Zephyr checkout needed.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "#6881")]
[metadata("guideline", "none", "a regression test for one race in the patch scripts (#6881), not a general rule")]
zephyr-patch-concurrent-apply:
    @bash tests/zephyr-patch-concurrent-apply-tests.sh

# phase-460 W6 -- the Zephyr stack-slot pool gives back what it hands out.
#
# `zephyr/nros_platform_zephyr_shims.c` owns the ENTIRE task pool of the Zephyr
# platform: `nros_claim_thread_slot` is the only way to a thread and
# `_z_task_join` is the only way back. The counter that pairing replaced only
# rose, so a reconnecting image walked out of slots and could not reopen at all
# (issue 0839). The fix landed with nothing asserting it, and its failure mode
# on target is quiet for minutes -- the image boots, declares, transmits and
# never receives -- so a regression would be found again from a session-expiry
# log rather than from a test.
#
# This compiles the REAL shims source against the stub Zephyr tree in
# `tests/zephyr/host-shims/` and drives it with host pthreads: N concurrent
# claims, a refusal at N+1, N joins, then two more creates and a full refill.
# The negative control detaches one task instead of joining it and asserts the
# slot is NOT returned, which is the documented rule (handing a live thread's
# stack to the next task is the worse bug). A third run compiles the shims with
# the release defused and asserts the gate FAILS, so its teeth are measured
# rather than claimed.
#
# Fast lane, not the build tier: `cc` and pthreads are the whole prerequisite.
# No west, no Zephyr SDK, no board -- which is the point, since nothing else
# under `tests/zephyr/` can run without a provisioned workspace.
[group("checks")]
[group('needs:cc')]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-0839")]
zephyr-thread-slots:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cc >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zephyr-thread-slots "missing host tool(s): cc"
        exit 0
    fi
    ./tests/zephyr/run-thread-slots.sh

# phase-460 W7 -- an exhausted platform heap reaches a hook, not only a printk.
#
# `nros_platform_alloc` printed "HEAP EXHAUSTED" and returned NULL. A returned
# NULL is only ever handled by code WRITTEN to handle it, and on the board class
# this port exists for (the MR-CANHUBK344: console UART not wired, second UART
# carrying the zenoh serial transport) the line goes nowhere. So an exhausted
# heap produced an image that kept running and quietly did less -- the worst
# shape a safety image can fail in, and the one issue 1425 names.
#
# This compiles the REAL `platform.c` against the stub Zephyr tree in
# `tests/zephyr/host-platform/` and drives the allocation path with a fake arena
# that refuses. It asserts the ORDER as well as the events: the record is
# written BEFORE the halt, because the record is what a halted board is read
# through and a write afterwards never happens. The negative control is the
# knob-OFF build, which must keep NULL-and-log; a fourth run puts the gate's own
# assertions against that build and requires them to FAIL, so the teeth are
# measured rather than claimed.
#
# Fast lane, not the build tier, and NOT native_sim: `cc` and pthreads are the
# whole prerequisite. The phase doc writes this half as a native_sim test, which
# would need a provisioned Zephyr workspace and `west` -- and the phase's own
# gate table already says W7's native_sim half does not run in the fast tier.
# The same trade `zephyr-thread-slots` above made, for the same reason.
[group("checks")]
[group('needs:cc')]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-1425")]
zephyr-heap-exhaustion:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cc >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zephyr-heap-exhaustion "missing host tool(s): cc"
        exit 0
    fi
    ./tests/zephyr/run-heap-exhaustion.sh

# issue 1143 — a `when.capability` row must DECIDE something, and decide it the
# right way. Six rules over the platform manifests plus the two Rust wires:
#
#   1. the capability a `when` names must be DECLARED, or RFC-0086's
#      absent-is-not-false rule drops BOTH arms and the build gets neither;
#   2. `defines_conditional` arms on one capability must partition — exactly
#      one platform header, never two and never none;
#   3. the string `LinkPolicy::for_board` keys on (`policy::IP_STACK`) must be
#      a capability some platform actually declares;
#   4. the arms must not be CROSSED. Read out of zenoh-pico's own headers, not
#      a table written here: the define chosen when a board says it has no IP
#      stack must resolve to a placeholder `_z_sys_net_socket_t`, and the one
#      chosen when it has an IP stack must not. Swapping the two `when` values
#      parses, links, and hands `_z_open_tcp` a one-byte struct — issue 0135,
#      reached by an edit that looks like a rename;
#   5. a block that compiles a netstack `system/**/network.c` must declare the
#      fact, so a board that cannot reach one has somewhere to say so;
#   6. something must CALL the board rung. 1143's actual finding was not a
#      missing policy — `ivc_only()` was written, correct, and carried
#      `#[allow(dead_code)]` because no caller existed.
#
# Buildless, and its negative control runs first on every invocation.
[group("check")]
[group('needs:submodules')]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1143")]
capability-conditionals:
    @python3 scripts/check-capability-conditionals.py

# issue 0942 — the C++ twin of the rule above. `std::fprintf` in a TU that is
# cross-compiled for a board's own toolchain depends on a guarantee freestanding
# libstdc++ does not make; it built on every hosted target and failed only on
# threadx-riscv64.
[group("check")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-0942")]
cpp-no-std-stdio:
    @python3 scripts/check-cpp-no-std-stdio.py

[private]
[metadata("topic", "platforms")]
deploy-board-resolves:
    @python3 scripts/check-deploy-board-resolves.py

# issue 0835 — an example leaf must not overrule the platform its own build
# passes. Six threadx rust leaves carried a plain `set(NROS_PLATFORM
# threadx)`, a NORMAL variable that shadows the cache entry
# `-DNROS_PLATFORM=threadx_riscv64` wrote — so each leaf and its own
# CMakeCache disagreed, written in the same second. Visible cost: four shared
# corrosion cargo groups where the configuration space has two, 2.8 GB of
# duplicate output. Quieter cost: two `stdc++` link decisions had come to depend
# on the wrong label, so making the leaves honest would have stopped them
# matching, silently. Buildless, reads the manifest and the leaves.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-0835")]
example-platform-not-shadowed:
    @python3 scripts/check-example-platform-not-shadowed.py

# Issue 0961 — `Executor::open_in` builds the executor as a VALUE in its own
# frame and `nros_cpp_init` moves it again, so an image whose main thread is
# smaller overflows in a function PROLOGUE, before any statement runs and so
# before any check written inside those functions could execute. Four bring-up
# sessions went into finding that once. The answer is a compile-time guard in
# the CALLER's translation unit; it exists in all four producers and nothing
# kept it there. Source-level by necessity: the generated headers are build
# artifacts and an affordability sched task may not resolve one, but "does every
# producer still emit the define AND still compare against it" is exactly the
# regression that would silently disarm it.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-0961")]
executor-stack-floor:
    @python3 scripts/check-executor-stack-floor.py

# phase-500 W1 — the host board is `linux` (it builds on Linux only): no
# descriptor, selector, deploy list, cmake DEPLOY or sdk-index key names it
# `native` (every general-purpose host) or `posix` (the platform). See
# CLAUDE.md "Naming".
[private]
[metadata("topic", "spellings")]
host-platform-vocabulary:
    @python3 scripts/check-host-platform-vocabulary.py

# Issue 1145 / 1362 / phase-468 W1 — every platform name a BOARD declares must
# be answered by some `nros-platform.toml`'s `names`. An unanswered name IS
# fatal at build time now: `BuildRungs::require_rungs` panics instead of
# warning and falling through to the BUILTIN knobs, which was right for a typo
# and wrong for a platform that never declared its own name. `threadx-linux`
# fell through, took builtin executor knobs below
# `EXECUTOR_BACKING_DEFAULT_U64S`, and stopped COMPILING in a nightly with an
# error naming neither the descriptor nor the name; a `cargo:warning` is the
# shape nobody reads. This gate is what keeps that panic unreachable in a green
# tree, and the panic is what makes this gate's verdict mean something — either
# alone is the shape phase-400 W6 tried. Buildless; NO baseline and no ratchet
# (phase-468 W1 emptied it), so an unanswered name can only be answered.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1145")]
platform-name-answered:
    @python3 scripts/check-platform-name-answered.py

# phase-366 M6 / RFC-0077 — every image declares exactly one ending, and what it
# declares matches what it supplies. `check-archive-lang-items` counts per LINK
# LINE, which catches duplication and is blind to ABSENCE (an image with no
# provider has no archive to count — issue 0617). Buildless, source-level.
[metadata("topic", "platforms")]
[metadata("issue", "docs-0617")]
image-panic-policy:
    @python3 scripts/check-image-panic-policy.py

# phase-513 R7 / issue 2010 — the C/C++ half `image-panic-policy` cannot see, on
# Zephyr: every cargo build in `zephyr/CMakeLists.txt` appends
# `_nros_panic_suffix`. The mixed workspace's umbrella did not, so once nros-c
# lost `std` the one archive a mixed image links had no `#[panic_handler]`.
# Buildless; self-tests on every run.
[private]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2010")]
zephyr-panic-suffix:
    @python3 scripts/check/check-zephyr-panic-suffix.py


# issue 0460 — a knob Kconfig forwards must be read by the Rust lane too. The
# cmake `set(ENV{...})` exports reach the C lane's re-baked command and NOT
# zephyr-lang-rust's `rust_cargo_application`, so every Zephyr Rust image
# compiled its crates' defaults whatever Kconfig said — silently, for every
# knob at once.
[private]
[metadata("topic", "knobs")]
[metadata("family", "knob-readers")]
[metadata("issue", "docs-0460")]
kconfig-knob-forwarding:
    @bash scripts/check-kconfig-knob-forwarding.sh

# phase-484 W5a (RFC-0103 D2b) — the knob registry is the ONE list of knob
# spellings: `knobs.toml` is authored, the Rust table every build-script reader
# resolves through is generated from it, and the two must agree. A hand edit to
# the generated side is a second list, which is what the registry replaced.
[private]
[metadata("topic", "knobs")]
[metadata("family", "knob-readers")]
[metadata("guideline", "GL-0022, GL-0140")]
knob-registry:
    @python3 scripts/gen-knob-registry.py --check

# Every `int` / `hex` Kconfig symbol nano-ros defines (the module's Kconfig
# files, merged across files, and every registry row the configure renders)
# has an unconditional default. Kconfig emits an int with no value EMPTY, and
# Zephyr's configs.c then fails to assemble in EVERY image; no host gate builds
# one, so a retired int that lost its default passed a green `ci gate`.
# Buildless, ~0.3 s; self-test on the normal path.
[private]
[metadata("topic", "zephyr")]
kconfig-number-defaults:
    @python3 scripts/check/check-kconfig-number-defaults.py

# phase-581 W4 (RFC-0140 D3, D13 G1) — every configuration name follows the
# naming rule N1-N8: a two-segment key under an owner word, spellings
# mechanical from it, a unit in the name, no build name that is a run name, one
# NROS_ prefix, no reused retired spelling, no resource variable. Over every
# in-tree contributor (the merged registry, the fixtures' package files, hand
# zephyr/Kconfig symbols); the baseline is RFC-0140 Appendix A in
# `packages/tooling/nros-knob-catalog/config-names.toml` and only shrinks. The
# catalog loader enforces the same rules on every package it loads. Buildless;
# self-tests one planted violation per rule on each run.
[private]
[metadata("topic", "spellings")]
config-names:
    @python3 scripts/check/check-config-names.py

# phase-484 W8 (RFC-0103 D2b) — the 32 `legacy` spellings in `knobs.toml` are
# RETIRED: every reader refuses one that is set. This keeps any ENV reader or
# writer (a Rust literal / `knob()` / `rerun-if-env-changed`, a cargo `[env]` or
# `[image] env` row, cmake `ENV{}` / `_nros_knob_env(`, a shell `export` or
# `X=` prefix, a workflow `env:` row, Python `os.environ`, a documented command)
# from naming one. The same words stay legal as the shim's C MACRO names, which
# is why the rule is about env USE and not about the word. Buildless, ~1 s;
# self-tests every shape both ways on each run.
[private]
[metadata("topic", "spellings")]
[metadata("family", "retired-spellings")]
retired-knob-spellings:
    @python3 scripts/check/check-retired-knob-spellings.py

# phase-484 W5a (RFC-0103 D2b) — the module `zephyr/Kconfig`'s knob section is
# RENDERED from the same registry (`type`/`prompt`/`kconfig_if`/`kconfig_attrs`/
# `help` on each row), so a knob's Kconfig definition has one home. This holds
# the committed section equal to the render and refuses a registry knob's symbol
# defined anywhere else in the file. Its negative controls (an edited section, a
# second definition, a stray one, a missing marker) run on every call.
[private]
[metadata("topic", "knobs")]
[metadata("family", "knob-readers")]
zephyr-kconfig-knobs:
    @python3 scripts/gen-knob-registry.py --check-kconfig

# phase-581 W8 (RFC-0140 D6, amending RFC-0071 D18) — the in-tree members of
# the Zephyr module's `choice NROS_RMW_BACKEND` and of the NuttX RMW choice are
# RENDERED from each backend's `nros-rmw.toml` (`[rmw.<os>.kconfig]`), so a
# member has one definition, beside the rest of what the backend declares. This
# holds the committed blocks equal to the render, refuses a member defined
# outside its block and a choice `default` naming no member. Buildless; its
# five negative controls run on every call. `leaf_kconfig`'s unit test
# `the_derived_members_are_the_rendered_choice` holds the members the scan
# derives equal to the Zephyr block.
[private]
[metadata("topic", "rmw")]
rmw-choice:
    @python3 scripts/gen-rmw-choice.py --check

# phase-581 W9 (RFC-0140 D7, D13 G4) — no configuration name lives in a
# hand-kept list. Every `config` / named `choice` outside a generated block of
# zephyr/Kconfig and integrations/nuttx/Kconfig, every typed tenant field of
# platform_config.rs, every user-settable cmake `NROS_*` cache entry or option,
# and every nano-ros-shaped `rerun-if-env-changed=` in a build script is a
# registry row or an entry of
# `packages/tooling/nros-knob-catalog/config-exemptions.toml` with its reason.
# Its `[[pending]]` entries (classified rows not yet folded) only shrink.
# Buildless; the self-test plants a hand `config NROS_X` and a typed field and
# requires both named.
[private]
[metadata("topic", "platforms")]
[metadata("guideline", "GL-0140")]
hand-kept-config-lists:
    @python3 scripts/check/check-hand-kept-config-lists.py

# phase-581 W11 (RFC-0140 D2, D11, D13 G3) — every environment read names a
# registry row, a resource row, an exemption or a cargo/toolchain variable;
# hand-written core code reads no package-owned name; an `env` row is read
# through `nros-env` only. Reads are `getenv` / `env::var` / `env::var_os` /
# `env_lookup` / `option_env!` / `env!`, every call of a helper that forwards a
# name, `rerun-if-env-changed=` directives and the names a descriptor hands a
# build script. No baseline since phase-581 W15: every bypass fails, and a
# name that is no setting is a `read` exemption, with its reason, in
# `packages/tooling/nros-knob-catalog/config-exemptions.toml`. Buildless; the
# self-test plants a bypassing `getenv`, an unknown watch, a core
# `NROS_ZENOH_*` read and a stale exemption and requires each named.
[private]
[metadata("topic", "knobs")]
[metadata("guideline", "GL-0140")]
config-reads-through-registry:
    @python3 scripts/check/check-config-reads-through-registry.py

[group("checks")]
[metadata("topic", "zephyr")]
[metadata("guideline", "GL-0121")]
kconfig-overridden-values:
    @python3 scripts/check-kconfig-overridden-values.py

# Issue 2847 — a test reads its evidence off the console, and on a deferred-log
# Zephyr image every console line is a log-buffer message that a full buffer
# drops. `zephyr/Kconfig` makes a thread's message wait for room instead; this
# holds both defaults there and refuses a tracked `.conf` that turns them back.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2847")]
zephyr-log-markers-lossless:
    @python3 scripts/check/check-zephyr-log-markers-lossless.py

# issue 0997 — a FreeRTOS board on an FPU-optional port (ARM_CRx/CR5/CA9/AArch64)
# sets `configUSE_TASK_FPU_SUPPORT 2` in its FreeRTOSConfig.h and states
# `configFPU_D32` as a compile definition portASM.S can see. Without the first,
# hard-float tasks clobber each other's d-registers; mps3-an536's Cyclone
# participant went silent after discovery for exactly that reason.
[group("checks")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-0997")]
[metadata("guideline", "GL-0132")]
freertos-fpu-context:
    @python3 scripts/check-freertos-fpu-context.py

# phase-481 W2 (RFC-0098 D10/D11) — a tracked `examples/**/*.conf` may not
# assign a nano-ros knob (the RMW choice, the language API, the deploy endpoint,
# or any `CONFIG_NROS_*` an `[image.<id>] env` row renders to): the module's
# `module_ext_root` hook renders them from `system.toml`, and a second statement
# is a second source. A shrink-only RATCHET until W3 migrates the examples.
[group("checks")]
[metadata("topic", "knobs")]
[metadata("guideline", "GL-0022")]
leaf-conf-nros-knobs:
    @python3 scripts/check-leaf-conf-nros-knobs.py

# A zenoh image's POSIX mutex/cond pools are derived by the module from its
# subscribers and queryables, so no conf an image with a `system.toml` merges
# (its leaf or bringup files, or a board package's) may hand-set
# CONFIG_MAX_PTHREAD_{COND,MUTEX}_COUNT: an assignment beats the derived
# default and pins the pool below the next entity.
[group("checks")]
[metadata("topic", "knobs")]
zenoh-pthread-pools-derived:
    @python3 scripts/check-zenoh-pthread-pools-derived.py

# issue 2779 — every platform port's TCP read reports a peer's close as
# end-of-stream (`NROS_PLATFORM_NET_SOCKET_EOF`), so zenoh-pico closes the
# session and reconnects; one port left returning 0 is the never-reopen on that
# target. It also reads zenoh-pico's TCP links, so it needs the submodule and is
# deselected on a lane that claims none (the pristine checkout).
[group("checks")]
[group('needs:submodules')]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2779")]
platform-tcp-eof:
    @python3 scripts/check-platform-tcp-eof.py

# issue 2799 — a host BSD send() to a peer that has reset raises SIGPIPE, which
# ends the process with no message; threadx-linux's NSOS shim died that way when
# its router was killed. Every host send()/sendto() in our C passes MSG_NOSIGNAL
# or states why it cannot raise SIGPIPE (a datagram socket).
[group("checks")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2799")]
host-send-nosignal:
    @python3 scripts/check-host-send-nosignal.py

# issue 2157 — native_sim's network (NSOS) has ONE source, the module's
# `nros-nsos` snippet, which a board package names: no tracked conf elsewhere
# enables it or names a line-specific TAP-driver symbol.
[group("checks")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2157")]
[metadata("guideline", "GL-0121")]
nsos-single-source:
    @python3 scripts/check-nsos-single-source.py

# issue 3014 -- `nros run` on the west road boots Zephyr's own run line, whose
# network is one Kconfig choice: a west-road QEMU board with networking states
# CONFIG_NET_QEMU_USER=y (QEMU's user network) or an explicit
# CONFIG_NET_QEMU_ETHERNET=y TAP opt-in, never Zephyr's default (on
# qemu_cortex_a53 a TAP that needs root).
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-3014")]
[metadata("guideline", "none", "a per-board configuration fact (issue 3014), not a general rule")]
west-qemu-user-net:
    @python3 scripts/check-west-qemu-user-net.py

# issue 2359 -- a Rust entry registers its nodes on Zephyr's main thread, and a
# Rust talker peaked at 28,280 bytes there: every Rust-capable, non-native_sim
# Zephyr board package must give main at least its board's measured floor
# (`nros-stack-floor.py --board-floor`, phase-557 W10), or the overflow halts
# the image silently.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2359")]
zephyr-rust-main-stack:
    @python3 scripts/check-zephyr-rust-main-stack.py

# issue 2400 -- a stack floor in config/stack-floors.toml is DERIVED: every
# cut, external and stated frame carries a reason, every indirect allowance
# names the issue that retires it, and every floor equals
# ceil8(max(static + allowances, measured) * (100 + margin) / 100). Offline;
# `--validate-table` runs the walker's self-test first, so a broken formula
# cannot pass the table.
# Its `[[frame_allow]]` rows are symbol substrings, so each must still name
# tracked source and carry a reason (`check-max-frame.py --check-allow`); a
# row whose name left the tree would exempt any later symbol containing it.
[group("checks")]
[metadata("topic", "platforms")]
[metadata("issue", "#5740")]
stack-floor-table:
    @python3 scripts/nros-stack-floor.py --validate-table config/stack-floors.toml
    @python3 scripts/stack-floor-drift.py --self-test
    @python3 scripts/check-max-frame.py --check-allow

# issue 2815 -- no stack frame in nano-ros's own code is over the table's
# `max_frame` (4096 B) unless the shrink-only `config/max-frame-baseline.json`
# already holds it: one `sub sp` past an MPU guard writes off the stack with no
# fault. Reads the `big_frames` each fixture build's stack-floor report records
# (32-bit ARM images); no report at all FAILS, never OK. Needs built fixtures,
# so it is a step after the fixture build of `just ci` matrix/nightly/full --
# tier 1 builds no ARM image.
# It is a MEASUREMENT (`lane-step`): a lane runs it even after an earlier step
# went red, because a red `test-all` is when the frame data is wanted most, and
# run-matrix 48001059811 and 48068636267 both withdrew it that way.
[metadata("tier", "post-build", "needs built 32-bit ARM fixtures; a step of `just ci` matrix/matrix-nightly/full after the fixture build (issue 2815)")]
[metadata("lane-step", "measurement", "frame sizes of the images the lane built; read them whatever test-all said")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2815")]
max-frame:
    @python3 scripts/check-max-frame.py

# A script a USER build runs (every `.py` a tracked CMake file names, and the
# repo modules it imports) needs only Python 3.10's standard library: that is
# Ubuntu 22.04's system Python, and it has no `tomllib`. The stack-floor CHECK
# once imported `tomli` and stopped a stock 22.04 user's Zephyr build.
[group("checks")]
[metadata("topic", "platforms")]
build-python-stdlib:
    @python3 scripts/check-build-python-stdlib.py

# issue 2365 — nano-ros's Zephyr task stacks have their own default and never
# follow CONFIG_MAIN_STACK_SIZE: 2359's 16 -> 32 KiB main raise used to double
# both zenoh stacks too, which overflowed the nucleo C talker's RAM.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2365")]
zephyr-task-stack-decoupled:
    @python3 scripts/check-zephyr-task-stack-decoupled.py

# issue 1512 — bare metal is the one platform whose `nros-platform/platform-*`
# feature is BOARD-specific, so one platform needs THREE arms plus a CMake row
# instead of one name in each file. Nobody was checking, and the measured state
# was that `nros-c`/`nros-cpp` had no bare-metal arm at all while
# `nros_feature_set()`'s ladder had no bare-metal branch — a C leaf fell into the
# `_cross` catch-all and asked cargo for `platform-baremetal`, a feature no crate
# has. Derived from `nros-platform`'s own manifest, so a fourth bare-metal board
# is asked for without editing the gate.
[group("checks")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1512")]
baremetal-platform-arms:
    @python3 scripts/check-baremetal-platform-arms.py

# phase-513 R6 / issue 2032 — every arm of a platform port's `#if`/`#else`
# defines the same `nros_platform_*` functions. Zephyr's kernel arm was eight
# functions short of its POSIX arm from issue 0566 on, and it surfaced only when
# a new caller made the linker fetch the POSIX port's `platform.o` instead: 56
# duplicate symbols in a different file. Buildless; self-tests on every run.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2032")]
platform-port-arms:
    @python3 scripts/check/check-platform-port-arms.py

# Every platform port says how the C library's `malloc` is locked. newlib's
# default lock does nothing, so a port that forgets it links, runs, and corrupts
# the heap later in some other task: ThreadX was fixed for it (issue 0680),
# FreeRTOS was not. Buildless; self-tests on every run.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "#6730")]
[metadata("guideline", "none", "one defect class (#6730), stated per port in the script")]
libc-heap-lock:
    @python3 scripts/check/check-libc-heap-lock.py

# Issue 2032's second route — a `nros_posix_*` name (the POSIX port's own, not
# `<nros/platform.h>`) reached from code gated only on `cfg(unix)`. Zephyr
# native_sim and the RTOS host sched tasks are `unix` without that port, so the
# linker fetched the POSIX `platform.o` again, four minutes after the first fix.
# Rust extern blocks must carry `feature = "platform-posix"`. Buildless; it
# self-tests on every run.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2032")]
posix-port-private-symbols:
    @python3 scripts/check/check-posix-port-private-symbols.py

# issue 1122 — the OTHER road a derived number takes into cargo. `NROS_DERIVED_*`
# is the Zephyr one (`nros_resolve_knobs()` -> `NROS_RESOLVED_*`, gated by
# `check-knob-delivery`); `NROS_DECLARED_*` is the lane-independent one, carried
# by `corrosion_set_env_vars` and read as a DEFAULT by a build script. Before
# 1122 the second road carried two facts and every derived POOL knob had only
# the first, so a FreeRTOS image linked 131,072 B of `LARGE_PAYLOADS` while its
# own build dir held `set(NROS_DERIVED_MAX_LARGE_SUBSCRIBERS 0)`.
#
# Produced / consumed / WATCHED, and the third is the one with history:
# `resolve_queryable_default` read two declared facts without declaring either,
# so cargo never re-ran when a declaration changed and the sizing read as
# applied while being stale.
# phase-418 418.2 — the IVC driver's `fsp` configuration, which reaches the Orin
# safety island and which no lane compiled. Skip-capable by design: its build
# script REFUSES without `NV_SPE_FSP_DIR`, so on an unprovisioned host this is a
# LEDGERED skip rather than a silent pass (issue 1184's rule). The default stub
# and `unix-mock` are covered elsewhere -- see the script's header.
#
# Exempt, not fast (GitHub #7180): no lane claims `fsp` and none can — the FSP
# tree is NVIDIA's and no runner carries it — so as a fast gate it was listed in
# every lane and run by none. Say so on the recipe; run it by hand where
# NV_SPE_FSP_DIR names a tree.
[group("checks")]
[group('needs:fsp')]
[metadata("tier", "manual", "needs the NVIDIA Orin SPE FSP tree (NV_SPE_FSP_DIR), which no runner carries; run by hand on a host that has it")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1122")]
ivc-fsp:
    @bash scripts/check-ivc-fsp-compile.sh

#
# phase-412 #7 — it also owns `FACT_DISPOSITION`: every PUBLISHED `NROS_DERIVED_*`
# fact states what each of the three roads does with it. Carried, with the names
# it is delivered under; or deliberately not, QUOTING a comment that already
# exists in the tree (the gate re-reads the cited file, so deleting the comment
# fails the gate); or an `OpenGap`, printed on every successful run and carrying
# a tracked issue id, because a gap nobody has justified must not be invented and
# must not be silent. Three registries used to describe three different subsets
# of this and all three were green.
[group("checks")]
[metadata("topic", "knobs")]
declared-fact-carriers:
    @python3 scripts/check-declared-fact-carriers.py

# phase-412 W4 — the value that reaches the COMPILE is the value the resolver
# produced. The knob gates beside this one check whether the derived number is
# RIGHT; this one checks whether it ARRIVED, which is a different question and
# the one that kept going wrong. W1 shipped six delivery failures in one wave
# with every other gate green: a second consumer reading raw CONFIG_*, a name
# that resolved to empty, a C consumer with no default under rung 4, a loader
# whitelist that dropped symbols at a function boundary, and a knob resolved
# twice where the second call won with the DERIVE sentinel. Two of those were
# live in pushed work, and one built the zenoh session with 8 subscriber slots
# for 10 subscriptions — a runtime failure, invisible at link.
#
# Self-test only here: the end-to-end assertion needs a CONFIGURED build dir,
# which the fast tier does not have. Point it at one by hand:
#     python3 scripts/check-knob-delivery.py <build-dir>
#
# phase-412 #7 — the STATIC half runs here too, deliberately. `DERIVED_PAIRS` is
# an authored map and an authored map drifts (the rmw-api-parity lesson), so
# `check_registry_against_source` harvests the `_nros_resolve_derivable_knob`
# call sites out of `nros_cargo_build.cmake` and requires the map to match them
# in both directions. It reads one cmake file, so it is affordable on this lane;
# putting it behind the build-dir argument would mean no lane ever ran it. The
# map also stopped being 1:1 — one fact feeds two resolved knobs twice over, and
# a value that arrived at one and was dropped at the other used to be green.
[private]
[metadata("topic", "knobs")]
[metadata("family", "tool-tests")]
knob-delivery:
    @python3 scripts/check-knob-delivery.py --self-test

# phase-530 W7 (RFC-0120 D5) — a configure takes ONE pass. Issue 1002's
# fixpoint gate configured until nothing moved; the fixed point that made
# several passes necessary is deleted, so this asks the stronger question: a
# second configure with nothing changed moves no resolved knob.
#
# Self-test only in the fast tier: the real assertion needs a configured build
# dir. Point it at one by hand:
#     python3 scripts/check-knob-one-pass.py <build-dir> --configure "<cmd>"
[private]
[metadata("topic", "knobs")]
[metadata("family", "knob-readers")]
[metadata("issue", "docs-1002")]
knob-one-pass:
    @python3 scripts/check-knob-one-pass.py --self-test

# Issue 1015 — a knob that SIZES A FIXED C ARRAY states its smallest legal
# value, and the floor is applied by the CONSUMER that names the knob.
#
# `MAX_QUERYABLES` derived 0 on an image declaring no service servers, and the
# board then transmitted 0 bytes in 15 s: no panic, no log, core in WFI. Every
# knob gate stayed green — `check-knob-delivery` confirms the value ARRIVED
# (it did) and `check-knob-one-pass` holds (0 is stable). None asked
# whether the number was USABLE.
#
# "Pools are positive" would be the wrong rule: issue 1033 lowered the XRCE
# minima to 0 on purpose, worth 33,296 bytes of heap a subscriber slot. So the
# gate requires a DECISION per knob — a `#if X < 1 / #error` beside the array,
# or a ZERO_LEGAL entry naming what measured it — and holds the two producers
# of the guarded knobs to flooring at the pool rather than in the shared
# derivation, which is where the first fix put it and where it silently
# defeated 1033 the day before that landed.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-1015")]
[metadata("guideline", "GL-0141")]
c-array-pool-floors:
    @python3 scripts/check-c-array-pool-floors.py

# issue 1657 — a FreeRTOS `config*` macro has ONE carrier, FreeRTOSConfig.h.
# `configUSE_TRACE_FACILITY=1` as a `-D` on the cmake `freertos_kernel` target
# never reached the cargo-built zenoh-pico, so the two disagreed on the size of
# `StaticSemaphore_t` (72 vs 80) and, once issue 1598 embedded kernel objects
# in caller memory, every cmake-built zenoh C/C++ FreeRTOS image deadlocked in
# session open. Refuses any `-Dconfig*` / `.define("config*")` /
# `*_compile_definitions(... config*)` in a tracked build file.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1657")]
freertos-config-single-carrier:
    @python3 scripts/check-freertos-config-single-carrier.py

# Issue 3034 -- the same rule's second carrier: a config header that DEFINES a
# layout-changing `config*` macro under a branch on (or with a value from) a
# macro the headers never define, i.e. a build file's -D under another name.
# "Layout-changing" is derived from the pinned FreeRTOS.h, so this needs the
# provisioned kernel, which no lane claims: gate.yml runs it in the job that
# provisions it (after `clock-board-freertos`).
[private]
[group('needs:freertos-kernel')]
[metadata("topic", "platforms")]
[metadata("issue", "docs-3034")]
freertos-config-branch-carriers:
    @python3 scripts/check-freertos-config-single-carrier.py --branches

# issue 1125 — the small/large payload split is a number TWO derivations
# classify against and a THIRD routes on, in three files no build reads
# together. cmake cannot read a Rust `const`, so agreement is checked here
# rather than made structural.
#
# A ceiling above the runtime's `min(threshold, SUBSCRIBER_BUFFER_SIZE)`
# classifies a subscribed type `small` and routes it `large` — into a class the
# derivation may have just declared empty, which `alloc_payload_block` refuses
# at `create_subscription`. Issue 0841 one class up, and invisible to every
# other knob gate: each number is derived correctly and delivered faithfully,
# and they disagree about what they MEAN.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1125")]
payload-class-ceiling:
    @python3 scripts/check-payload-class-ceiling.py

# issue 1167 — the guard 1015 added must come AFTER the knob's default. The C
# preprocessor reads an UNDEFINED identifier in `#if` as 0, so a `#if KNOB < 1`
# placed above the knob's `#ifndef`/`#define` does not protect the array: it
# refuses every build that does not pass a `-D` for that knob.
#
# Nine of the ten guards were safe because the defaults block sits above them.
# The tenth, `ZPICO_MAX_SESSIONS`, is the one guarded knob with no Kconfig row
# and no cmake bridge, so the in-file default was the ONLY definition the TU
# would get and it came ~100 lines too late. Both facts are correct alone and
# wrong together, which is why reading the diff does not catch it — and no
# merge-gating event builds Zephyr, so it reached `main`.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-1167")]
c-knob-guard-order:
    @python3 scripts/check-c-knob-guard-order.py

# issue 1171 — the picolibc arena and the executor backing are ONE decision, and
# 1145 wrote half of it as a literal copied out of `nm`.
#
# phase-392 W6 made the executor's storage a named `.bss` static. On Zephyr the
# Rust allocator is picolibc malloc, whose arena is itself a fixed static that
# the backing used to be leaked out of, so an image must lower the arena by what
# it now reserves or reserve the same bytes twice. 1145 did that on one leaf with
# `1048576 - 87256`, where 87256 is `ExecutorSizing::DEFAULT.u64_len() * 8` —
# knob-derived, so any of `MAX_CBS` / the arena / the rx buffer moving makes it
# stale in silence. It was already wrong on the second board that conf builds
# for, whose derived size is 88,328.
#
# `CONFIG_NROS_EXECUTOR_BACKING_BYTES` lets the image STATE the reservation, so
# it is `8 * words` on every target and the crate refuses to compile below what
# the executor needs. This gate is the other half: a conf that states it must
# record the arena it lowered FROM and hold to `arena + 8 * words == base`.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1171")]
[metadata("guideline", "GL-0133")]
executor-backing-arena-pairing:
    @python3 scripts/check-executor-backing-arena-pairing.py

# A knob is resolved EXACTLY ONCE. phase-412 hit this three times: a knob
# gained a derivable resolution and kept its old plain one, the second call
# won, and what it passed was the raw Kconfig value — which for a derivable
# knob is the `-1` DERIVE SENTINEL, resolved as though someone had stated it.
# Invisible to every other gate, because the derived value was right and the
# resolver did run.
#
# Branch-aware: two arms of one conditional are not duplicates. Its first real
# run said they were, and a checker that flags a correct idiom trains people to
# ignore it.
[private]
[metadata("topic", "knobs")]
[metadata("family", "knob-readers")]
knob-resolved-once:
    @python3 scripts/check-knob-resolved-once.py

# phase-400 W8 — a knob migrated into the RFC-0049 ladder has exactly one
# reader. Retirement is a wave, not a side effect: a mechanism that still
# resolves is one people still use, and a fallback that silently wins is how
# issues 0135 and 0316 happened.
[private]
[metadata("topic", "knobs")]
[metadata("family", "knob-readers")]
[metadata("issue", "docs-0135")]
[metadata("guideline", "GL-0022, GL-0140")]
knob-single-reader:
    @python3 scripts/check/check-knob-single-reader.py

[group("main")]
[metadata("topic", "platforms")]
[metadata("guideline", "GL-0067")]
literal-domain-id:
    @python3 scripts/check-literal-domain-id.py

# Phase 313 W6 — forbid the retired `nros_board_common::board_init` API from
# creeping back (boards use `nros_platform::board::*` or the C ABI). Buildless.
[private]
[metadata("topic", "platforms")]
no-board-init:
    @bash scripts/check-no-board-init.sh

# Phase 230.0.2 (RFC-0034) — no crate may call the host kernel allocator
# directly except a platform port; everything routes through
# nros_platform_alloc. Advisory until Wave 1 migrates the inventory
# (set NROS_ALLOC_GATE_HARD=1 to enforce).
[private]
[metadata("topic", "platforms")]
no-direct-kernel-alloc:
    @bash scripts/check-no-direct-kernel-alloc.sh

# Issue 0589 — no `std::`-qualified stdio in a `#![no_std]` crate's `src/`.
#
# On Zephyr `native_sim` a Rust `std::eprintln!` does not print, it SIGSEGVs the
# image: `zvfs_write(1, …)` re-enters itself through `stdinout_write_vmeth` and
# `k_mutex` is recursive, so the stack runs out. The print that found this was a
# diagnostic — so an error path got LESS informative the more it said. The Kconfig
# is identical in cells that pass, which makes it latent in every native_sim image
# rather than a bug in any one of them; a gate is the only thing that keeps the
# next `eprintln!` out.
#
# Buildless. `--self-test` drives 16 synthetic trees, including the two false
# readings this gate shipped with and had to fix: a `cfg_attr(not(feature =
# "std"), no_std)` crate read as hosted, and two calls on one line counted once.
[group("ci")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-0589")]
[metadata("guideline", "GL-0131")]
no-std-stdio:
    @python3 scripts/check-no-std-stdio.py

# phase-521 W6 (RFC-0113 D2) — an entry loop asks the executor for its spin
# budget instead of passing a literal. The literal was 10 ms in every entry, so
# an idle sched task woke 100 times a second whatever its park could do. Buildless;
# `--self-test` runs the matcher over synthetic calls, single- and multi-line.
[group("ci")]
[metadata("topic", "platforms")]
entry-spin-budget:
    @python3 scripts/check-entry-spin-budget.py

# Issue 1381 — the same rule one level up: no `std` path in Rust entry code an
# nros producer EMITS.
#
# `no-std-stdio` scans a crate's own `src/` and says so in its own comment: a
# proc macro links libstd by definition, and its emitted `::std::println!` "is
# that crate's business, checked there". 1381 is the hole in "there" — the
# caller's source is the single line `nros::main!(…)`, so a source-scanning gate
# sees nothing, and `nros::main!` emitted nine `::std::` paths into a
# `#![no_std]` bare-metal leaf. All nine sat under `#[cfg(not(any(target_os =
# "none", target_os = "nuttx")))]`, which answers "is the TARGET hosted" — the
# wrong question, because a `#![no_std]` crate built with no `--target` compiles
# for the host and still has no `std` in its crate root.
#
# A mirror rather than an extension: that rule is about libstd STDIO on Zephyr
# native_sim (issue 0589) in authored source; this is about ANY `std` path in
# emitted tokens. Scope is emission-only — `main_macro.rs` reads files and the
# environment and names `std::fs` / `std::env` dozens of times in its own body.
#
# Buildless. `--self-test` drives 10 synthetic producers, including the two
# readings that would make it useless: host-side `std::` outside a `quote!`, and
# a second function borrowing the hosted emitter's licence.
[group("ci")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1381")]
no-std-entry-emission:
    @python3 scripts/check-no-std-entry-emission.py

# Its sibling on the other half of the same claim. `no-std-stdio` checks that a
# `#![no_std]` crate does not reach for `std` stdio; this checks that the core
# crates SAY `#![no_std]` in the first place, unconditionally.
#
# The conditional spelling -- `cfg_attr(not(feature = "std"), no_std)` -- is
# what makes the first gate's target move: it compiles a different crate per
# feature, and the configuration an embedded image uses is the one every
# merge-gating lane skips, because those lanes build with `std`. `nros-log`
# carried that form until 2026-09-06 while its `std` feature did nothing but
# alias `alloc`, so the second configuration existed and bought nothing.
#
# Buildless, and NOT about the alloc axis: a core crate may still use `alloc`
# behind its own feature. That axis is issue 1177.
[group("ci")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1177")]
core-crates-are-no-std:
    @python3 scripts/check-core-crates-are-no-std.py

# issue 0488 residue 4 follow-up — what a static read of the NuttX integration
# Makefile settles. The build itself is `just nuttx build-make-road`, run daily
# by `nightly.yml` (phase-550 W1).
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-0488")]
nuttx-integration-makefile:
    @bash scripts/check-nuttx-integration-makefile.sh

# phase-550 W4 (issue 2236 Q11 b) — the make road's ONE Rust target triple
# (`integrations/nuttx/RustTriple.mk`: upstream's `RUST_TARGET_TRIPLE`, then an
# armv7a fallback) agrees with upstream's table for every arch that table
# knows, answers only armv7a beyond it, and refuses the rest naming
# LLVM_ARCHTYPE. When the nuttx-apps pin gains its own armv7a branch, this
# goes red and says to delete the fallback. Reads upstream's `tools/Rust.mk`
# from the nuttx-apps submodule, which a `[[provision.submodule]]` row of
# .config/gate-lanes.toml lists, so every lane claiming `submodules` provisions it and runs this
# (a lane without it leaves the gate out of scope). Self-tests first. ~1 s.
[private]
[group('needs:submodules')]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2236")]
nuttx-rust-triple:
    #!/usr/bin/env bash
    set -euo pipefail
    rc=0
    out="$(python3 scripts/check-nuttx-rust-triple.py)" || rc=$?
    if [ "$rc" -eq 78 ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip nuttx-rust-triple "$out"
        exit 0
    fi
    printf '%s\n' "$out"
    exit "$rc"

# phase-339 W3 / issue 0433 — no NuttX consumer may link the SHARED live kernel
# tree. Both arches build in one in-tree checkout, so `staging/` belongs to
# whichever built last; a consumer that links it silently stales the OTHER
# architecture's fixtures. Consumers resolve the per-arch export snapshot
# through `nros_board_build::nuttx_export` instead. Source grep, buildless.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-0433")]
nuttx-links-snapshot:
    @bash scripts/check-nuttx-links-snapshot.sh

# Issues 2773 / 2807 — `build-nuttx.sh` refuses to record (or keep) a NuttX
# export whose archives hold another machine's object; `ar` checks no machine
# type, so an arch switch whose clean stopped part-way archived the previous
# arch's objects and the export key kept them "current". This runs the
# checker's self-test (a planted foreign member in a synthetic archive, long
# GNU member names, a non-ELF member). Buildless, <1 s.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2773")]
nuttx-export-machine:
    @python3 scripts/nuttx/check-export-machine.py

# #6443 -- the guard above refuses a poisoned export; this keeps the clean
# that should prevent one from being skipped. `nros_nuttx_distclean` ran only
# when Make.defs was a regular file, and a configured tree's Make.defs is a
# link into build/nuttx-configure/, so clearing build/ made an arch switch skip
# the distclean and export the old arch's objects. Drives the distclean and
# `nros_nuttx_own_makedefs` over a fake tree. Buildless, about 1 s.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "#6443")]
[metadata("guideline", "none", "a NuttX build-script behaviour (#6443), not a code convention")]
nuttx-distclean:
    @bash tests/nuttx-distclean-tests.sh

# GitHub #6532 -- every NuttX kernel make takes its source archives (dtc, ...)
# from the store: a script that uses a kernel-tree helper (own-tree.sh,
# kconfig-frontend.sh) and runs a building make must call
# `nros_nuttx_kernel_archives_env`. The first fix missed the nuttx-env-probe
# fixture, whose offline build then tried to reach github.com. Self-test
# first (the probe's pre-fix shape is refused). Buildless, <1 s.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "#6532")]
[metadata("guideline", "none", "a NuttX build-script behaviour (#6532), not a code convention")]
nuttx-kernel-make-archives:
    @python3 scripts/check-nuttx-kernel-make-archives.py

# Issues 2914 / 2915 — `build-nuttx.sh` takes the board Make.defs from the
# defconfig's CONFIG_ARCH/CHIP/BOARD (an override for another arch is refused;
# it used to default to qemu-arm whatever the defconfig said), and reads a
# relative NUTTX_DEFCONFIG from the caller's cwd, not from inside the NuttX
# tree. Self-test of the helpers it sources, with a negative control per case.
# Buildless, <1 s.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2914")]
nuttx-build-inputs:
    @bash scripts/nuttx/check-build-inputs.sh

# Issue 0525 — NuttX is built IN PLACE and one checkout serves both arches, so
# `$NUTTX_DIR/include/nuttx/config.h` belongs to whichever arch was configured
# LAST. A compile input taken from there silently gets the other arch (issue
# 0511: the ARM image linked with the RISC-V memory map). Buildless.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-0525")]
nuttx-shared-tree-headers:
    @python3 scripts/check-nuttx-shared-tree-headers.py

# phase-413 W2 — RFC-0090's version guard is fail-closed, so a producer of
# `nros_config_generated.h` that does not define the two version macros stops
# the build of every generated message header that includes it. Phase-429 W1
# taught three producers and missed the hand-maintained NuttX fallback; the
# nightly `nuttx` cell was red for two days on the resulting `#error`. A
# producer is identified by what makes it one (it defines
# NROS_EXECUTOR_STORAGE_SIZE), so producer number five is covered too, and the
# fallback's LITERAL values are compared against the runtime's constants —
# exact, not an upper bound like every size macro beside them. Buildless.
[private]
[metadata("topic", "knobs")]
config-header-producers:
    @python3 scripts/check-config-header-producers.py

# RFC-0093 / phase-437 W1 — a board name is a CLAIM about where its artifact
# runs, and the claim must be true. `riscv64-qemu` reads "riscv64 under QEMU"
# and is ONE machine: UART 0x10000000, CLINT 0x02000000, virtio-MMIO
# 0x10001000, and a write to QEMU's test-finisher at 0x100000 — a device no
# silicon has. A user reads that name to decide whether their board is
# supported.
#
# The reach is MEASURED from the overlay (a linker script, a board defconfig),
# never declared, and the vendor exemption is HARVESTED (`CONFIG_ARCH_BOARD`)
# rather than listed. A ratchet: `.config/board-name-reach-baseline.txt` holds
# the nine names phase-437 W4-W6 retire, and may only shrink. Buildless.
[private]
[metadata("topic", "platforms")]
board-name-reach:
    @python3 scripts/check-board-name-reach.py

# `nros-platform-posix` is named for a standard — keep it holding to one, so
# the board layer stays the only place that is Linux-only (phase-401 W4).
[private]
[metadata("topic", "platforms")]
posix-platform-purity:
    @python3 scripts/check-posix-platform-purity.py

# phase-379 W5 — `nros::prelude` is the rclrs-shaped API, `nros::embedded` is
# the RTOS machinery. Membership is a LEDGER QUERY (a name may sit in the
# prelude only if the parity ledger does not call it an `extension`), plus an
# argued allow-list for the extensions a node cannot start without.
[private]
[metadata("topic", "platforms")]
prelude-tiers:
    @python3 scripts/check-prelude-tiers.py

# phase-483 — the Rust facade has ONE node type, `nros::Node`, and the
# component trait is `nros::Component`. Refuses a `pub trait Node` and any
# re-export of the node-shaped names phase-483 retired from `nros::`
# (`NodeHandle`, `NodeCtx`, `StandaloneNode`, `DeclaredNode`, ...). The
# Rust half of the acceptance; `cpp-no-nros-namespace` is the C++ half.
[private]
[metadata("topic", "platforms")]
rust-one-node-type:
    @python3 scripts/check-rust-one-node-type.py

# A PX4 module compiles against a per-build generated header and links a
# separately-built `libnros_cpp.a`. The two are independent files that each
# outlive the build that wrote them, so nothing made them agree — issue 1050's
# link wall (`undefined reference to nros_cpp_config_variant_...`) is that
# disagreement, found ~1100 targets into a ten-minute build. Issue 1046 is why
# the guard is on CONTENT: the predicate it replaced asserted a DIRECTORY, which
# survives the build it stood for, so it passed on exactly the tree it existed to
# reject. This gate runs the real cmake predicate against fixtures in BOTH
# directions; a guard nobody has seen fail is the bug it is guarding against.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1050")]
px4-archive-header-pairing:
    @bash scripts/check-px4-archive-header-pairing.sh

# Issue 2398 -- a generated PX4 entry opens its executors on the module's main
# task and runs them on PX4 work queues, and on NuttX both stock sizes
# (STACK_MAIN 2048 B, `wq:rate_ctrl` 3150 B) are below the executor's stack
# floor. `nros_px4_add_module` refuses that at configure time by knob name; this
# runs the real cmake functions in both directions, with the stock numbers.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2398")]
px4-thread-stacks:
    @bash scripts/check-px4-thread-stacks.sh

# Issue 0555 — `nros_platform_clock_{ms,us}` are `static inline` wrappers in
# `nros/platform.h` now (RFC-0073), so the header IS the definition. The rename
# broke four consumers in a row, each visible only after the previous cleared
# (#541, upstream 5dc2fa869, #547, #548), and #548 asked for this gate by name.
# Two arms: a use with the header out of scope, and a hand-written `extern`
# declaration — which compiles and then fails at link. Buildless.
[metadata("topic", "spellings")]
[metadata("family", "retired-spellings")]
[metadata("issue", "docs-0555")]
retired-platform-clock-symbols:
    @python3 scripts/check-retired-platform-clock-symbols.py

# Issue 2760 -- a duration never reads the WALL clock. Elapsed time, timeouts
# and deadlines read `nros_platform_clock_ns`; the wall clock is 0 on a port
# without one and steps when the host's clock is set. Seven readers timed
# durations on it (smoltcp, zpico, the zenoh shim's deadline QoS), and two
# boards returned uptime as wall time to keep them moving. Every file that
# reads the wall clock is named with why; a new one fails until it is.
# Buildless.
[metadata("topic", "platforms")]
[metadata("issue", "docs-2760")]
wall-clock-readers:
    @python3 scripts/check-wall-clock-readers.py

# Issue 2760 -- the two bare-metal Rust ports with no RTC answer 0 from the
# wall clock, as every port without one does; they used to answer UPTIME, a
# stamp that looks real and is not. Both crates sit outside the host workspace
# (their own lock and target dir), so no other lane runs their host tests.
# stm32f4's advances its uptime counter first, so an uptime answer fails it.
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default", "two small cargo test builds, each a parallel build; knee not measured")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2760")]
bare-metal-wall-clock:
    bash scripts/test/gate-nextest.sh wall-clock-stm32f4 --manifest-path packages/platform/nros-platform-stm32f4/Cargo.toml --lib wall_clock
    bash scripts/test/gate-nextest.sh wall-clock-mps2 --manifest-path packages/platform/nros-platform-mps2-an385/Cargo.toml --lib wall_clock

# Issue 1717 — an allocator never waits. ThreadX's `nros_platform_alloc` passed
# `TX_WAIT_FOREVER` to `tx_byte_allocate`, so an exhausted pool SUSPENDED the
# executor instead of returning NULL and every fallible-allocation path
# (`try_box`, the parameter store's refusal) was unreachable there — a silent
# hang. Every call of an allocation primitive that takes a wait option
# (ThreadX/NetX/Zephyr) must pass the kernel's no-wait token. Buildless,
# self-testing (planted violations in its own self-test, run every time).
[metadata("topic", "platforms")]
[metadata("issue", "docs-1717")]
allocator-never-waits:
    @python3 scripts/check-allocator-never-waits.py

# Issue 1196 / phase-436 D2 — the unbounded `nros_platform_condvar_wait` was
# removed from the platform ABI; this keeps it from coming back in any form
# (definition, declaration, call, or a Rust `fn condvar_wait(`). The script
# once existed and self-tested while no recipe ran it, so no lane did (found
# while doing issue 1717, the same "no unbounded wait" class one primitive
# over).
[metadata("topic", "platforms")]
[metadata("issue", "docs-1196")]
no-unbounded-condvar-wait:
    @bash scripts/check-no-unbounded-condvar-wait.sh

# Issue 1028 — "is this hosted?" and "does `target_os` have a value?" are
# different questions. NuttX answers the second (`target_os = "nuttx"`,
# `target_family = "unix"`) while being an RTOS on a fixed-RAM part, so
# `target_os != "none"` handed it the 32-slot Linux queryable budget: 142,336 B
# of `.bss` on an image with ZERO queryables, 106,752 B of it waste. Two rules:
# every triple this tree names resolves to a `target_os` that is accounted for,
# and every `cfg` mentioning `target_os = "none"` either names the reachable
# RTOSes beside it or is classified in the script with the OTHER question it
# asks. Buildless.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1028")]
rtos-target-os:
    @python3 scripts/check/check-rtos-target-os.py

# Issue 0589 — `std::println!`/`eprintln!` from a crate Zephyr links does not
# print on native_sim, it recurses in `zvfs_write` until the stack is gone. Go
# through `cpp_diag!`, which uses std stdio only where that is safe.
[private]
[metadata("topic", "platforms")]
[metadata("issue", "docs-0589")]
rust-stdio-on-zephyr:
    @python3 scripts/check-rust-stdio-on-zephyr.py

# RFC-0079 — a sched task priority pin must respect its port's declared address plan.
# Scheduling priority is ONE space shared by application sched tasks and system tasks;
# pins were hand-chosen into it with no record of what was already there, and
# 34 of 38 in the tree were colliding, preempting, or on a port that declares
# nothing. A pin landing ON a reserved band FAILS; one that merely outranks a
# band warns until `above = "<band>"` exists to make it a stated choice. Also
# cross-references each plan against the code it describes, so the plan cannot
# drift into a second spelling of the same fact. Buildless.
[private]
[metadata("topic", "platforms")]
sched-task-priority-plan:
    @python3 scripts/check-sched-task-priority-plan.py

# RFC-0079 §4.1 — finish the check `check-sched-task-priority-plan` DEFERS.
#
# Zephyr's reserved band is computed per IMAGE from Kconfig, so the static gate
# cannot judge its pins and says so instead of pretending. This resolves the
# band from every built `.config` and checks the pins against each. With no
# argument it examines EVERY image in the tree: a derived band is a property of
# an image, so letting the caller pick which one to prove is how a green comes
# to mean less than it looks.
#
# SKIPS loudly on a host with no built Zephyr image, rather than passing —
# issue 0599's rule. Buildless (reads `.config`, builds nothing).
sched-task-priority-plan-image config="":
    @python3 scripts/check-sched-task-priority-plan-image.py {{config}}

# Issue 1583 — the image gate's buildless half, on the FAST line. The gate above
# runs only where Zephyr images are built (the tier-2 nightly and the platform
# sweep), so its rules had no per-push verdict. This one needs no image: the
# band arithmetic against the real zephyr/Kconfig, and the ATTRIBUTION — every
# bringup that authors a `[tasks.*.zephyr]` pin is built by a Zephyr row in
# examples/fixtures.toml, so no pin can drift into "judged against nothing".
[private]
[metadata("topic", "platforms")]
[metadata("family", "tool-tests")]
[metadata("issue", "docs-1583")]
sched-task-priority-plan-image-selftest:
    @python3 scripts/check-sched-task-priority-plan-image.py --selftest

# Issue 0636 option 3 — every sched task spin loop reaches a scheduling point.
[group("check")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-0636")]
sched-task-spin-gap:
    @python3 scripts/check-sched-task-spin-gap.py

# Issue 0654 — the router takes NO command-line configuration, so a `zenohd
# --listen …` line is not merely a stale name: the flags are UNREAD rather than
# rejected, and the reader gets a default-configured router with no diagnostic.
# Gated because the class regenerates by copy-paste from a neighbouring example
# header — which is how it reached ~95 files.
# Issue 1039 — a port may declare its own platform to zenoh-pico, never
# somebody else's. `nros-platform-nuttx` defined ZENOH_LINUX to reach the
# `getrandom()` arm; the arm was right and the name was not, and the claim
# then became load-bearing in three unrelated guards. Scans BOTH producers
# (the platform manifests and `runner.rs`'s `build.define`), and runs its own
# negative control first.
[metadata("topic", "rmw")]
[metadata("issue", "docs-0654")]
zenoh-platform-macros:
    @python3 scripts/check-zenoh-platform-macros.py

# issue 0651 — every Zephyr symbol `zephyr/Kconfig` names must EXIST on BOTH
# supported lines (3.7 LTS + the 4.4 rolling line). Kconfig answers an undefined
# symbol with a WARNING, so a `select` that is right on 3.7 and misspelled on
# 4.4 silently drops what it would have enabled — and 4.4 builds only in the
# nightly, so that surfaces a day later against whatever else moved.
#
# Needs SOURCE, not a build, and not a west workspace. Off the fast line because
# it has a real precondition (a tree must be present); it FAILS rather than
# passes when it can check nothing (issue 0702).
#
#   3.7:  just zephyr setup
#   4.4:  just zephyr kconfig-trees      (two shallow clones, no west workspace)
#
# Issue 0651 second half: an unchecked supported line is now a FAILURE, not an
# OK with a footnote. It used to fail only when NO line was present, so the
# ordinary dev host — 3.7 present, 4.4 nowhere — went green having measured
# nothing about the line the gate exists for.
[metadata("tier", "live", "needs the 3.7 and 4.4 Zephyr trees (~600 MB); nightly.yml's dual-line Zephyr job, which provisions both, runs it")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-0651")]
zephyr-kconfig-symbols:
    @python3 scripts/check-zephyr-kconfig-symbols.py

# issue 0529 — Zephyr's zenoh tx knobs have TWO sources: `zephyr/Kconfig`
# defaults (forwarded to the C lane by nros_rmw_zenoh.cmake) and
# `packages/platform/nros-platform-zephyr/nros-platform.toml`'s
# [knobs.zenoh.tx] (the RFC-0049 ladder, Rust lane). They agree today only by coincidence; this compares them so a
# divergence is loud. Buildless.
[private]
[metadata("topic", "knobs")]
[metadata("family", "knob-readers")]
[metadata("issue", "docs-0529")]
zephyr-knob-agreement:
    @python3 scripts/check-zephyr-knob-agreement.py

# phase-440 W1 / RFC-0095 D4 — the Zephyr workspace chain has ONE spelling,
# `scripts/lib/zephyr-workspace.sh`. It had three, and they disagreed: on the
# 4.4 line `just zephyr` named the 4.4 sibling, `west-fixtures.sh` resolved the
# 3.7 in-tree workspace, and `check-tier-preconditions.sh` reported no workspace
# at all. Nothing failed loudly — three answers to one question is exactly the
# drift that stays invisible until a lane dies on it.
#
# A ratchet, `.config/zephyr-workspace-resolvers.txt`, and like
# `check-cli-source-dirs` it names the DIRECTION: a file that GAINED the ladder
# is a fourth spelling, a listed file that LOST it is a stale licence to delete.
[private]
[metadata("topic", "zephyr")]
zephyr-workspace-resolvers:
    @python3 scripts/check-zephyr-workspace-resolvers.py

# Issue 2308 -- "is a west workspace provisioned" is answered by the ONE
# resolver, and a Zephyr SOURCE tree (CI's sparse header clone at
# `zephyr-workspace/zephyr`, no `.west/`) is not one. Rows: nothing, the sparse
# tree, the same tree after `west init`, the override. Buildless, tmpdir.
[private]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2308")]
zephyr-workspace-resolve:
    @bash tests/zephyr-workspace-resolve-tests.sh

# Issue 1379 — a `west build` that configures a nano-ros image must name THIS
# checkout's `nros` module. The workspace supplies one otherwise, and since
# phase-440 W4 that workspace is shared by every checkout on the host: the
# reported build linked one worktree's Rust half against another clone's C half
# and said nothing. phase-449 W1 fixed three of the seven call sites; this gate
# is what keeps the eighth from being written without it.
[private]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-1379")]
zephyr-module-binding:
    @python3 scripts/check-zephyr-module-binding.py

# Issue 1016 — `require_west_leaf_in_lane` fails OPEN on a build-dir name the
# manifest does not model, so such a name is a leaf every lane's RUN demands and
# no lane's BUILD produces. The verdict is a STALE message nobody can tell from a
# cell that ran and failed; issue 0968 read six of them as failures. 18 existed.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "docs-1016")]
[metadata("guideline", "GL-0112")]
west-leaf-vocabulary:
    @python3 scripts/check-west-leaf-vocabulary.py

# Issue 1117 — a cross build must SAY which compiler it picked and where from.
# The pin is `[tool.arm-none-eabi-gcc] upstream = "13.2.rel1"`; a host whose SDK
# store had never been provisioned built with Ubuntu's /usr/bin 10.3.1 and said
# nothing, and the resulting compile error was diagnosed twice as a codegen bug
# (issue 1113, retracted). The system-toolchain fallback stays — activate.sh
# documents it on purpose — but it is now recorded, the way issue 0500 made
# `Corrosion <ver> via <origin>` the evidence. Self-testing: the mutants that
# matter keep the SHAPE valid (report() naming a different tool than resolve()
# configures still prints a provenance line, about the wrong compiler).
[group("check")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-1117")]
cross-toolchain-provenance:
    @python3 scripts/check-cross-toolchain-provenance.py

# Issue 1387 — a Zephyr west workspace inside one checkout can NAME ANOTHER,
# so every image built there is half of each and nothing says so. Measured: a
# box checkout's `zephyr-workspace/nano-ros` was a symlink to a different tree,
# so `west build` took the application from one and the nano-ros module — zpico
# C shim, platform/board headers, RMW dispatch, knob inventory — from another,
# on another branch, for a month. A mixed image BUILDS, links and runs.
#
# Issue 1280's rule, applied to workspace DATA rather than to `$ENV`: outside
# any checkout KEEP, this checkout KEEP, a DIFFERENT checkout FAIL — with
# "which checkout" answered by the marker walk, never `.git` (issue 1336). The
# marker is READ from `scripts/lib/checkout-paths.sh`, not restated, because
# 1280's gate refuses a fourth spelling of it.
#
# Buildless (0.4 s: one config file, a glob of `CMakeCache.txt`, a directory of
# first lines) and it runs no west command, so it sits here rather than in the
# build tier. With nothing provisioned it is a RECORDED skip, never an OK — a
# gate that passes silently when its subject is absent is the failure mode this
# repo keeps filing (issue 0650). The manifest half is also reached from
# `check-zephyr-workspace-checkout.sh --manifest-only`, which front-runs the
# ownership guard for `check-tier-preconditions`; one implementation, two
# callers.
[private]
[group('needs:zephyr')]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-1387")]
zephyr-workspace-foreign-checkout:
    #!/usr/bin/env bash
    set -euo pipefail
    rc=0
    out="$(python3 scripts/check-zephyr-workspace-foreign-checkout.py)" || rc=$?
    if [ "$rc" -eq 78 ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zephyr-workspace-foreign-checkout "$out"
        exit 0
    fi
    printf '%s\n' "$out"
    exit "$rc"

# phase-468 W3 — a board that compiles C routes through `nros-board-common`.
#
# That crate is the shared build-script layer: the per-RTOS-family builders
# (`freertos_build`, `nuttx_platform_build`, `threadx_sources`) over shared
# `arch_flags` / `base_config` / `policy` / `host_probe`. A board reaching for
# `cc::Build` alone is choosing its own compiler flags, include set and
# vendored-source resolution — the three things those modules exist to make
# ONE answer.
#
# Measured before it was written: eight board build scripts compile C and all
# eight already comply, so this is a REGRESSION gate, not a repair. It keys on
# "compiles C", never on "has a build.rs" — three board crates emit only a
# linker script, which is a different job and a phase-468 non-goal.
#
# An exemption is stated at the site (`// nros-board-common-exempt: <reason>`),
# next to the code it excuses rather than in a distant list. There are none.
[private]
[metadata("topic", "platforms")]
board-build-wiring:
    @python3 scripts/check-board-build-wiring.py

# Issue 1779 — one `nros_platform_*` provider per linked graph. Every build-time
# compile of a platform port asks `nros-platform-cffi` (which STATES the provider
# it compiled, through its `links` key) before compiling a second one. Without
# the ask, `cargo test --workspace` linked the POSIX and ThreadX ports into one
# host test binary wherever the ThreadX submodule was initialised.
[metadata("topic", "platforms")]
[metadata("issue", "docs-1779")]
platform-port-single-provider:
    @python3 scripts/check-platform-port-single-provider.py

# Every `Driver` variant is a road the build-wiring map knows, both directions
# (issue-0196 shape: an authored structure beside a live enum drifts, and this
# repo has measured that drift three times in the safe-looking direction).
[metadata("topic", "platforms")]
build-wiring-roads:
    @python3 scripts/check-build-wiring-roads.py

# Issue 3150 -- every (road, language) pair the wiring map derives (`ROADS` x
# each road's `languages`) names a fixture row whose built sizing descriptor is
# checked against what the image declares, or a refusal naming an open issue.
# The STATIC half: config/census-road-coverage.toml is total over the derived
# pairs and its rows exist on the road and language they claim. The runtime
# half is nros-tests' `census_road_coverage`, over the built rows.
[metadata("topic", "knobs")]
[metadata("issue", "#5794")]
[metadata("guideline", "none", "GL-0160 states this rule and lands in PR #5693; the later of the two links them")]
census-road-coverage:
    @python3 scripts/check-census-road-coverage.py

# phase-471 W3 — issue 1280's BUILD-SCRIPT half. `check-inherited-checkout-paths`
# holds the shell exports to the re-root wrapper and names no `build.rs` at all;
# that reach gap is how issue 1527's five sites drifted with every gate green.
[metadata("topic", "platforms")]
[metadata("issue", "docs-1280")]
build-script-path-resolution:
    @python3 scripts/check-build-script-path-resolution.py

# issue 1588 — the THIRD subject of RFC-0101 D3. `build-script-path-resolution`
# keys on a variable having a ROW (`sdk-env.just` or a board descriptor), so a
# path-valued input with no row — and two can have none — is outside its subject
# by construction. This asks the decidable question instead: a FOREIGN name (no
# row, not cargo's own, nothing here sets it) is CLASSIFIED, because what the
# value is, is known at the call site and by no probe. A ratchet; it falls only.
[metadata("topic", "shell-hygiene")]
[metadata("issue", "docs-1588")]
foreign-env-path-inputs:
    @python3 scripts/check-foreign-env-path-inputs.py

# phase-463 W5 I3(a) (issue 1419) -- no RTOS umbrella resolves an analysis mode.
# ASKS `nros_feature_set` for every crate x platform x cross combination and
# holds the OUTPUT to one rule: `metadata-mode` iff cpp + posix + native,
# `profile-mode` iff cpp + posix + native. Planted FreeRTOS sets carrying either are its
# negative control, every run.
[metadata("topic", "platforms")]
[metadata("issue", "docs-1419")]
rtos-feature-set-excludes-analysis:
    @cmake -P scripts/check/rtos-feature-set-excludes-analysis.cmake

# GitHub #7073 -- the CMake road turns `trace.callbacks` / `trace.ring_bytes`
# into nros-c / nros-cpp's `trace-callbacks` / `trace-ring`. ASKS
# `nros_feature_set` for every crate x platform with the knob rows set, and
# holds the output to the rule; a planted set missing the ring is the
# negative control, every run. Buildless, under a second.
[metadata("topic", "knobs")]
[metadata("issue", "#7073")]
[metadata("guideline", "none", "a feature-assembly rule with one owner, no guideline covers it")]
feature-set-trace-knobs:
    @cmake -P scripts/check/feature-set-trace-knobs.cmake

# Issue 1753 — a crt-free (`-nostartfiles`) board image must define what crt0 /
# crtbegin would have: a linker script owning `.init_array` owns `.preinit_array`
# and `.fini_array` with their bounds too (newlib names all three), and every
# never-exiting board build compiles `nros-board-common/c/cxx_static_abi.c`
# (`__dso_handle` / `__cxa_atexit` / `_fini`), hosted ones must not. The
# rv-virt-threadx TYPED carrier failed to link on both.
[metadata("topic", "platforms")]
[metadata("issue", "docs-1753")]
crt-free-runtime-symbols:
    @python3 scripts/check-crt-free-runtime-symbols.py

# Issue 1795 — a build road is chosen per RTOS FAMILY. The recipes pass the
# variant spelling (`threadx_riscv64`); the three typed-entry carriers compared
# the raw value with `"threadx"`, so no lane-built carrier ever fired. The
# dispatchers compare `nros_platform_family()`, the one normaliser.
[metadata("topic", "platforms")]
[metadata("issue", "docs-1795")]
road-dispatch-platform-family:
    @python3 scripts/check-road-dispatch-platform-family.py

# Issue 1811 -- an SDK board builds with the SDK its Zephyr tree pins, or is
# REFUSED, never handed whatever the CMake registry holds. Hermetic (throwaway
# HOME, fake SDK roots), and it checks that every caller of
# `nros_zephyr_sdk_env` tests the status, since a swallowed refusal is the
# silent fall-through that let live-peer build `mps2_an385` with the CI
# image's 0.17.4.
[metadata("topic", "zephyr")]
[metadata("issue", "docs-1811")]
zephyr-sdk-env:
    @bash scripts/check-zephyr-sdk-env.sh

# phase-550 W3b — NuttX states its CPU flags once (the export Make.defs
# ARCHCPUFLAGS); a NuttX build file that restates one is refused.
[metadata("topic", "platforms")]
nuttx-cpu-flag-copies:
    @python3 scripts/check/check-nuttx-cpu-flag-copies.py

# phase-561 W4 — NuttX images take no `libc` crate, patched or plain: NuttX
# sizes opaque C types from Kconfig, and two fixed-size mirrors smashed stack
# frames (issues 0167, 0570). Static half: no tracked `[patch]` row for `libc`,
# no `nuttx-libc` source.
[metadata("topic", "spellings")]
[metadata("issue", "docs-0167")]
nuttx-libc-retired:
    @python3 scripts/check/check-nuttx-libc-retired.py

# phase-561 W4 graph half — `cargo tree -i libc` for the NuttX target over every
# NuttX cargo root. The workspace entries exist only after a NuttX fixture
# build, so `just nuttx build-fixtures` runs it at its end.
[private]
[metadata("tier", "post-build", "resolves the NuttX workspace entries a NuttX fixture build generates; `just nuttx build-fixtures` runs it after building them")]
[metadata("topic", "platforms")]
nuttx-libc-graph:
    @python3 scripts/check/check-nuttx-libc-retired.py --graph

# The FreeRTOS heap and the ThreadX byte pool grow with the nodes that serve
# the parameter services and the lifecycle machines (issue 2812): both
# defaults were measured on one node, and each further node puts its servers'
# buffer pairs on the allocator. Refuses a board build (cargo road) or
# `nano_ros_entry` (cmake road) that stops adding the term, and C defaults that
# stop carrying it. Its selftest runs the real cmake function in script mode,
# first included inside a function frame: no fragment or one node adds nothing,
# more nodes add 12 buffers each, more machines 10. Buildless, ~1 s.
[group('needs:cmake')]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2812")]
rtos-service-heap:
    @bash scripts/check/check-rtos-service-heap.sh

# Issue 2932 -- a host build never exports a libc name. A bare-metal platform
# crate's `no_mangle` `malloc`/`memcpy`/... stand in for a libc the IMAGE lacks;
# built for the host (its unit tests, host tooling, clippy) they REPLACED glibc's
# for the whole process, and mps2-an385's single-threaded arena aborted a full
# gate. Derives the names (every `libc_stubs.rs` + the allocator four), the
# crates that export them, and each crate's host build, then `nm`s it. Its
# negative control (a C object defining `malloc`) runs on every invocation.
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default", "four small host cargo builds of bare-metal crates; knee not measured")]
[metadata("topic", "platforms")]
[metadata("issue", "docs-2932")]
host-libc-symbols:
    @python3 scripts/check/check-host-libc-symbols.py
