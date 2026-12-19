# nano-ros gates: codegen
#
# Generated code and the headers that describe it -- codegen inputs,
# message emission, entry emitters, and the per-build sizes header.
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

# `--self-test` (issue 0661) drives both era verdicts over a synthetic tree,
# because the failure mode here is a wrong VERDICT rather than a wrong count:
# the early widening branch used to print "counts ALL … an accumulated tree can
# inflate it" and then, from an uninitialised flag, "accumulation is ruled out".
# A reader who believed the second one went looking for a regression that was
# not there, which is how 0661 spent its length on two ordinary host
# build-dependency artifacts.
#
# The self-test runs FIRST, on every invocation. Until issue 1922's follow-up
# this recipe ran only the reading, so every case above (0661's era verdicts,
# 1832's derived tree, 1922's cross-root copies) was a negative control that
# nothing ran.
[private]
[group('needs:build-tree')]
[metadata("topic", "knobs")]
[metadata("issue", "docs-0661")]
artifact-identity-budget:
    @bash scripts/check-artifact-identity-budget.sh --self-test >/dev/null
    @bash scripts/check-artifact-identity-budget.sh

# phase-412 -- the boot self-report is decoded POSITIONALLY out of a memory
# dump, so a field reordered on one side and not the other does not fail: it
# decodes, and prints an arena size that is really a callback count.
[private]
[metadata("topic", "codegen")]
boot-report-layout:
    @python3 scripts/check-boot-report-layout.py

# Canonical `nros dev codegen` invocation-shape guard. The `check.yml` step (SSoT).
[private]
[metadata("topic", "codegen")]
codegen-invocation:
    @scripts/ci/codegen-invocation-check.sh

# issue 0202 — run the CLI sub-workspace's test suite (unit tests across
# nros-cli-core / rosidl-* / nros-build + the plan-pipeline e2e). Before this
# lane existed NOTHING ran `cargo test` on packages/cli — the orchestration
# e2e suite sat 17/17 red for months without any lane noticing (the #181
# silent-lane class). The metadata-mode tests compile tiny probe crates at
# runtime BY DESIGN (the verb under test is a compile-driver; see
# nros-cli-core/tests/plan_pipeline_e2e.rs).
# Issue 0981 — the two codegen tests that pin the derived size bound, lifted out
# of `cli-tests` and onto the FAST line so they gate a merge.
#
# `cli-tests` below runs the whole `packages/cli` workspace, including a
# plan-pipeline e2e that compiles probe crates at runtime; it costs minutes and
# needs the play_launch submodule, so it lives on `check::build` — which is
# `schedule`/`workflow_dispatch` only in CI. No pull request and no merge group
# runs it. That is how `codegen_golden` sat red on `main` for a day: the
# required `CI` context is `check-fast` + `test-unit`, and both were green on
# the commit that broke it.
#
# These two need none of that. They are pure functions of the corpus and the
# emitters — measured 8.1 s from a COLD target dir, 0.1 s warm, inside the fast
# line's existing spread. So the narrow thing moves and the expensive suite
# stays put; promoting `cli-tests` wholesale would put a runtime-compiling e2e
# on the merge-gating lane, which `check-lane-contracts` exists to forbid.
[private]
[metadata("topic", "codegen")]
[metadata("issue", "docs-0202")]
codegen-size-bound-golden:
    @bash scripts/test/gate-nextest.sh codegen-size-bound-golden --manifest-path packages/cli/Cargo.toml -p rosidl-codegen \
        --test codegen_golden --test message_size_bound_parity
    @echo "codegen size-bound golden + C/C++/Rust parity: OK"

# Issue 1018 -- the `generated/` regeneration stamp keys on what the CLI EMITS.
#
# `scripts/build/codegen-stamp.sh` decides whether a leaf's cached `generated/`
# tree survives. It watched `nros-core/src/action.rs` and nothing about the
# emitters, so an edit to `rosidl-codegen` left the tree in place -- and in
# `just/zephyr-ci.just`, the one lane whose `nros configure` is conditional, the leaf
# then compiled message crates the PREVIOUS CLI emitted.
#
# The term added is `nros codegen-fingerprint`, not the binary: 168 distinct
# `nros` binaries on this host produced 11 distinct fingerprints, so a
# binary-keyed stamp would wipe every leaf on 157 rebuilds that emit identical
# code (phase-424's constraint). Both halves are asserted, because either alone
# has a trivial wrong implementation, and the pre-fix rule runs on the same
# trees as the negative control.
[private]
[metadata("topic", "codegen")]
[metadata("issue", "docs-1018")]
codegen-stamp-inputs:
    @./tests/codegen-stamp-tests.sh

# A codegen emitter must state every edge that can leave it museum code — two
# rules, one class.
#
# 1. A configure-time emitter must make a rebuilt `nros` re-run its configure
#    (issue 1018). The build-time generator says so in `DEPENDS`;
#    `execute_process` cannot, so the tool goes in `CMAKE_CONFIGURE_DEPENDS` via
#    `nros_codegen_tool_reconfigure()`. #182 registered it at ONE of four sites,
#    inline, so the other three kept museum generated code after a
#    `just setup-cli` unless the image also happened to call `nano_ros_entry()`.
# 2. A file that owns a generated interface tree must consult its EMITTED
#    CODEGEN VERSION (`nros_codegen_version_stale()`, issue 1360). Rule 1's edge
#    names the `nros` that build dir CACHED, and a persistent build dir — a
#    provisioned Zephyr workspace under $NROS_HOME, outside every checkout —
#    keeps whichever checkout's binary configured it, forever. Three nights of
#    tier 2 reached no cell: every mtime edge read current while the trees sat
#    below `NROS_CODEGEN_VERSION_MIN`.
[group("checks")]
[metadata("topic", "codegen")]
[metadata("issue", "docs-1018")]
[metadata("guideline", "GL-0146")]
codegen-tool-reconfigure:
    @python3 scripts/check-codegen-tool-reconfigure.py

# #6333 (RFC-0152 D2) -- every road asks one producer where an interface
# package is (`cargo_nano_ros::interface_paths`; CMake through
# `nros_interface_package()`), and every package lookup uses one walk
# (`nros_pkg_index::package_dirs`). Fails on a CMake file that reads
# AMENT_PREFIX_PATH or globs for package.xml itself, and on a Rust function
# that lists a directory looking for package.xml with no stated reason.
[group("checks")]
[metadata("topic", "codegen")]
[metadata("issue", "#6333")]
[metadata("guideline", "none", "RFC-0152's one-search-list rule (#6333); no guideline states it yet")]
package-lookup-sites:
    @python3 scripts/check-package-lookup-sites.py

# issue 2530 -- the PlatformIO hook gets the codegen version anchor, with the
# cmake bootstrap's contract (`_nros_bootstrap_codegen_assert_accepted`): ask
# the CLI `--codegen-version`, read the accepted range from the library's own
# `codegen_version.rs`, refuse a mismatch before the bake. A side that cannot
# answer continues, and the hook prints which (GL-0052). No lane runs
# PlatformIO, so this drives the hook's plain functions with a fake `nros` and
# fake trees, checks its parse is cmake's regex for regex, and that it asks
# before it bakes.
[group("checks")]
[metadata("topic", "codegen")]
[metadata("issue", "docs-2530")]
[metadata("guideline", "GL-0050")]
platformio-codegen-anchor:
    @python3 scripts/check-platformio-codegen-anchor.py

# issue 3148 -- the codegen accepted range is ONE file,
# `packages/core/nros-core/src/codegen_version.range` (`<min> <max>`), and every
# reader follows ONE contract: absent means "not checked", said in a printed
# line, and continue; malformed (not exactly two integers, or min > max) and out
# of range refuse; a CLI that cannot answer `--codegen-version` is "not
# checked", loudly. The case table
# `packages/core/nros-core/tests/codegen_range_cases.tsv` is run here through
# the Python reader (`scripts/lib/codegen_range.py`) and the cmake one
# (`cmake -P`, NanoRosCodegenRange.cmake), and by cli-tests through the Rust
# guard. No file parses `codegen_version.rs` as text (the dozen regexes that
# used to, and disagreed), and the `.rs` assigns no literal. Self-test plants
# each reader shape first.
[group("checks")]
[metadata("topic", "codegen")]
[metadata("issue", "docs-3148")]
[metadata("guideline", "GL-0050")]
codegen-range-readers:
    @python3 scripts/check-codegen-range-readers.py

# Issue 1857 -- a generator's outputs are its PREDICTED list, never a glob of
# its output dir: codegen never deletes an output it stopped writing, so a glob
# compiles every orphan beside its replacement (phase-306, phase-492).
[metadata("topic", "codegen")]
[metadata("issue", "docs-1857")]
generator-output-glob:
    @python3 scripts/check-generator-output-glob.py

# phase-413 W2 — phase-431 W1's workspace check ("is this binary foreign to the
# checkout my cwd is in") is meaningless for a verb the BUILD SYSTEM runs: cmake
# uses the tool path it was configured with, from a build output dir that on a
# runner may sit under a different nano-ros tree. That refusal took tier 2 red,
# was fixed for the three verbs whose symptom was visible, and left five `ws`
# subcommands of the same class — two of which swallow the refusal into
# `message(STATUS ...)` and build on with EMPTY board/entity facts. The exempt
# set is READ from `ws_cmd_name`, never restated here. Buildless.
[group("checks")]
[metadata("topic", "codegen")]
build-tool-verbs-exempt:
    @python3 scripts/check-build-tool-verbs-exempt.py

# RFC-0090 / phase-429 W5 — the codegen-version check must FIRE.
#
# `check-fast` proves the tree is green. Only a negative control proves the
# mechanism is armed, and this one guards the failure that stopped nano-ros
# shipping a prebuilt `nros`: a binary emitting code the runtime does not
# accept, which COMPILES and is wrong.
#
# Three arms, from the REAL emitted artifact rather than a hand-written
# imitation — the block is extracted verbatim from a committed golden header, so
# a template edit that dropped the check takes these with it. In range compiles;
# out of range is refused in both C and C++; a config header that defines
# neither bound is refused as MISSING rather than as out-of-range, because an
# undefined macro reads as 0 to `#if` and would otherwise produce a range error
# about a version nobody set.
#
# The Rust half is NOT covered here — see the script's header for why, and for
# the by-hand verification that stands in for it.
[private]
[group('needs:cli')]
[metadata("topic", "codegen")]
codegen-version-refusal:
    @./tests/codegen-version-refusal-tests.sh

# phase-478 I24 (GitHub #4067) -- a build dir's cached codegen tool. `nros
# build` names itself on every configure (asserted in Rust); this gates the
# cmake half: such a `-D` replaces the cached tool, a bare re-configure keeps a
# usable one, and a cached tool whose `--codegen-version` this tree does not
# accept is refused at the bootstrap instead of failing later as "in-tree nros
# CLI is STALE". The CLI is STUBBED, so this needs cmake and nothing else.
[group('needs:cmake')]
[metadata("topic", "codegen")]
[metadata("issue", "#4067")]
codegen-tool-cache:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip codegen-tool-cache "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-codegen-tool-cache-tests.sh

# Issue 0985 — the per-build sizes header must have ONE writer, the mirror
# script, which since issue 0978 knows that the leaf's own copy is present and
# arbitrarily old once leaves share a cargo target dir.
#
# A second writer does not merely duplicate that precedence, it DEFEATS it:
# `nros-cpp/CMakeLists.txt` healed the mirror at configure time with a plain
# `file(COPY_FILE)` from the leaf's binary dir, wrote a museum header over a
# correct one, and stamped it with a new mtime — so ninja found the mirror's
# OUTPUT newer than its trigger and skipped the command that would have fixed
# it. A repair for drift that caused drift and suppressed its own fix.
# Static, no build. The whole 0088 -> 0114 -> 0122 -> 0123 -> 0245 -> 0268 ->
# 0978 -> 0985 family is one shape: two ways to answer "which bytes are the
# current sizes header".
# Issue 1783 adds WHAT the build-time writer keys on (rules E1-E5): the mirror
# and its per-consumer stamp re-run every build instead of keying on the
# staticlib, which a codegen-version bump leaves byte-identical; and every
# consumer names BOTH crates' mirrors through one helper.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-0985")]
config-header-single-writer:
    @python3 scripts/check-config-header-single-writer.py

# Issue 1115 — a COMMITTED fallback config header must be a superset of what
# generated code reads.
#
# `_codegen_version.jinja` says of its two macros "neither side is authored and
# neither can drift", on the premise that both reach a TU through a header
# `nros-build-helpers` writes. On NuttX that premise is false: the stub
# dispatches to a committed snapshot and the per-build header is on no include
# path at all. phase-429 W1 paired the template and the artifacts correctly and
# missed the two snapshots, so from a CLEAN CLONE every NuttX C and C++ image
# failed to compile for two days — invisible to CI because nothing
# merge-gating builds NuttX, and easy to misread as build residue because the
# only visible symptom was in an old build dir.
#
# Names must be a superset (the class); the codegen-version pair must match the
# Rust constants EXACTLY (a version range has no safe upper bound, unlike every
# size in those files). Self-testing, buildless, ~0.1 s.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-1115")]
[metadata("guideline", "GL-0116")]
config-fallback-macros:
    @python3 scripts/check-config-fallback-macros.py

# A schema refusal must be able to name the READER that answered — issue 1389.
#
# tier 2 died configuring a leaf against the persistent Zephyr workspace:
# "states entity-inventory schema version 6; this reader understands 3", with
# no `3` anywhere in the checkout that drove the configure, and the advice
# "rebuild the `nros` CLI" — which could not have moved either number, since a
# newer CLI cannot have written an older fragment. The `3` came from a SECOND
# nano-ros checkout: the workspace's west MANIFEST PROJECT was still the
# runner's provisioning tree, so Zephyr's module lane loaded its copy too.
# `include_guard(GLOBAL)` keys on the RESOLVED PATH, so both copies run and the
# last one wins — constant and `function()` definitions alike.
#
# So: a declared `NROS_*_SCHEMA_SUPPORTED` records the file it came from in a
# `_FROM` partner, and every version comparison builds its message with
# `nros_schema_mismatch_diagnosis()`, which states that file AND the DIRECTION
# of the mismatch. NOT a ban on `CACHE INTERNAL`: that storage is correct here
# and re-forced every configure (measured — a module bump is picked up on the
# next configure of the same build dir, cache entry and all). Buildless,
# self-testing, whole-tree reach.
[group("checks")]
[metadata("topic", "codegen")]
[metadata("issue", "docs-1389")]
schema-reader-provenance:
    @python3 scripts/check-schema-reader-provenance.py

# `nros configure` skips the leaf with a count instead of a name. Buildless.
# RFC-0087 D4 / phase-420 W5 — a descriptor carries only what no convention can
# produce, so a field it DOES state must equal the value convention derives.
# Six of eleven rmw fields were convention written longhand; five are now gone
# and this keeps the rest honest. A ratchet: `crate` is grandfathered for
# `nros-rmw-xrce`, which ships no Cargo.toml and names a sibling — the
# measurement that showed D4's own table was wrong about `crate` being
# derivable. Buildless, ~0.2 s.
[private]
[metadata("topic", "codegen")]
derived-descriptor-fields:
    @python3 scripts/check-derived-descriptor-fields.py

# phase-457 W5 (issue 1522) -- the declarative registrar and the metadata probe
# read ONE classifier.
#
# phase-457 W3 made `registration_path`'s in-place row an OBSERVATION, because
# the CLI's old inference from the entry's LANGUAGE was wrong for nine of the
# executor's eleven registration entry points. The Rust probe observes nothing
# (it runs `register()` against a recorder and opens no executor), so W5 has
# its recorder state the row from `DeclaredSubscriptionShape` instead. That is
# a classifier, and a classifier is a second opinion unless it is the thing the
# registrar branches on -- this gate is that "unless". Everything it expects is
# harvested from the enum's own variants and doc comments, never authored here.
# Buildless, milliseconds, self-testing.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-1522")]
declared-subscription-shape:
    @python3 scripts/check-declared-subscription-shape.py

# A key the source-metadata emitter writes must be DECLARED by the reader.
#
# `SourceSubscriber` & co. are `deny_unknown_fields`, so an undeclared key is
# not ignored -- every parse of that sidecar fails outright, four frames from
# the writer and naming neither it nor the schema version. Twice now: issue
# 0518's `period_us`, and phase-457 W3's `in_place`, which reached
# `leaf_entity_env` and not this reader and went undetected for a fortnight
# because no producer that gets here emitted the key until issue 1522. The
# writer<->struct pairing is DERIVED from the writer's own name, and the reach
# (keys written directly, not through a shared helper) is stated in the
# script. Buildless, milliseconds, self-testing.
[private]
[metadata("topic", "codegen")]
[metadata("issue", "docs-1522")]
sidecar-endpoint-keys:
    @python3 scripts/check-sidecar-endpoint-keys.py

# Tool-emitted messages must not prescribe a bare `just` recipe — users do
# not have it; the front door covers both binaries. Found live: the exact
# error a fresh user hits first said `just setup-launch-resolve`, and a
# threadx board error named `just setup-threadx`, a recipe that does not
# exist. Same class as check-book-no-just, one layer down.
[private]
[metadata("topic", "spellings")]
emitter-just-spelling:
    @bash scripts/check-emitter-just-spelling.sh

# phase-463 W1 (issue 1419) -- the census hooks are complete, and they tell the
# whole truth.
#
# A C++ node cannot create an entity without crossing one `nros_cpp_*_create`
# or `nros_cpp_node_declare_param_*` entry point, so the phase-308 recorder
# sees everything BY CONSTRUCTION -- for as long as every entry point calls
# its hook and every hook records what it was handed. Measured on the safety
# island, neither held: the recording backend dropped `_qos` (two sidecars
# said `depth: 10` for a `QoS(1)` subscription), nothing observed
# `declare_parameter` (`parameters: []` stood for 21 declared), and a guard
# condition was a timer with period 0. The under-count is `ExecutorFull` on a
# board with no console.
#
# Two halves. The script reads the sources: every entry point calls its hook,
# every RMW seam records the QoS it receives, every hook reaches the recorder,
# and neither adapter spells JSON or a slot (the phase-308 layer rule) -- with
# seven in-memory mutations as its negative control, on the normal path. The
# cargo half is the fixture: a component that creates one of everything through
# the real ABI (one subscription at `QoS(1)`, one publisher at the default, one
# wall timer, one guard condition, two parameters) and the sidecar that must
# carry exactly those facts, plus the recorder's and the backend's own tests.
# `build-serial`, not the fast line: the fixture links `nros-cpp` with
# `metadata-mode` on.
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "knobs")]
[metadata("issue", "docs-1419")]
census-hooks-complete:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    # issue 1354 — its own Cargo target dir, because its feature set is its own.
    #
    # `nros-cpp`'s build script wrote `nros_config_generated.h` into
    # `$CARGO_TARGET_DIR/nros-c-generated/`, a byproduct with no feature in its
    # path, so the last build of a given crate owned it (gone since issue 1824;
    # the private dir still isolates this gate's archives). This gate builds with
    # `metadata-mode,param-services`, which no other gate does, and the
    # resulting executor layout genuinely differs — measured against the `cpp`
    # lane's: NROS_EXECUTOR_SIZE 90408 against 90448. Sharing the path made the
    # writer's divergence guard fire and fail whichever gate lost the race.
    gen="$(nros_scoped_target_dir check-census-hooks)"
    # issue 1679 -- captured BEFORE the export below, which would compound the
    # prefix (issue 1354). Its own dir for the reason above: a different feature
    # set writes a different generated header.
    gen_no_store="$(nros_scoped_target_dir check-census-hooks-no-store)"
    export CARGO_TARGET_DIR="$gen"
    python3 scripts/check-census-hooks-complete.py
    bash scripts/test/gate-nextest.sh census-metadata-mode -p nros-metadata --lib --features alloc,metadata-mode metadata_mode
    bash scripts/test/gate-nextest.sh census-rmw-metadata -p nros-rmw-metadata
    cargo test -p nros-rmw-metadata --doc --quiet
    # issue 1532 — `census`, not `census_fixture`. The narrower filter left
    # `census_funnel_tests` out of the only lane that builds this feature set, so
    # a test asserting the schema version drifted against the emitter and sat red
    # on `main` with nothing asking. The funnel IS this gate's subject: it decides
    # whether the comparison is ever reached with a document worth comparing.
    # `--test-threads=1` is not a flake workaround, it is this group's contract:
    # the MetadataRecorder is process-global by design (see `nros::metadata_mode`)
    # and the funnel tests drive the switch through `env::set_var`, which is
    # process-global too. Run concurrently they exhaust the recorder's capacity
    # and fail as `recorder rejected node` — measured, the first time the widened
    # filter put the funnel beside the fixture in one process.
    # phase-554 W2.b -- `lifecycle-services` too, for `census_lifecycle_tests`:
    # the lifecycle funnel's observation is compiled only with it, and this is
    # the one lane that builds `metadata-mode`. And `rosout`, for
    # `census_runtime_endpoint_tests`: the census creates each node's `/rosout`
    # writer before it writes, and that writer exists only with the feature.
    bash scripts/test/gate-nextest.sh census-cpp -p nros-cpp --lib --no-default-features \
        --features alloc,env,log,rmw-cffi,metadata-mode,param-services,lifecycle-services,rosout \
        census --test-threads 1
    # issue 1679 -- and WITHOUT the store: the census of a C++ image whose
    # bringup declares no `param_services`. Every declare answers UNSUPPORTED
    # there, and the census must still record each parameter the code declares.
    # The hook used to sit inside the `param-store` cfg arm, so this
    # configuration recorded none -- and no lane built it, so nothing said so.
    CARGO_TARGET_DIR="$gen_no_store" bash scripts/test/gate-nextest.sh census-cpp-no-store -p nros-cpp --lib --no-default-features \
        --features alloc,env,log,rmw-cffi,metadata-mode \
        census_without_store --test-threads 1

# phase-463 W4 (issue 1419) -- the census RUNS where it can still refuse, and
# it goes stale BY CONTENT.
#
# phase-463 W3 made the comparison; this gates the two properties that decide
# whether the comparison is ever reached with a document worth comparing. An
# RTOS image's configure asks `nros dev image entity-census check --require-fresh`
# before it builds anything, and `[census] on_missing` / `on_stale` in the
# bringup's `system.toml` decide whether the answer stops the build.
#
# The sequence is the phase doc's, in order: no census at all, a census of the
# code as it is, one component source EDITED (stale), re-run (fresh, and now
# `missing-in-contract`), the contract row added (it configures), and then the
# move the wave exists for -- a source file REWRITTEN WITH IDENTICAL BYTES and
# touched into the future, which must change nothing. Content-addressed and
# never mtime-keyed, for the reason `metadata_refresh` states: a rebase or a
# `git stash pop` rewrites tracked files without changing them, and a gate that
# reads STALE for the whole tree afterwards is a gate people turn off.
#
# FAST, not `build-serial`: 0.11 s measured, because it drives the real verbs
# over a fixture workspace and builds no image. The census producer is the
# entry's own native binary and W2's tests cover it through the real ABI; what
# is under test here is the freshness rule and the policy. With no in-tree CLI
# the gate SKIPS through the shared ledger, which is how the fast tier keeps
# its pristine-worktree property.
[group('needs:cli')]
[metadata("topic", "knobs")]
[metadata("issue", "docs-1419")]
entity-census:
    @bash scripts/check-entity-census.sh

# phase-559 W10 -- the metadata probe shares one cargo build-dir per key, and
# checks every build (`nros dev shared-build-dir-check`). This is that check's
# negative control on REAL cargo: a same-named-root collision (measured: the
# second build uplifted the first root's archive, no error) and issue 0616's
# two-spelling crate must both be REFUSED, and the shape NanoRosImageCrate.cmake
# emits must pass with each archive holding its own code. FAST: a few
# dependency-free rustc runs, ~4 s idle (11 s measured under two gates' load).
[group('needs:cli')]
[metadata("topic", "codegen")]
[metadata("issue", "docs-0616")]
shared-build-dir:
    @bash scripts/check-shared-build-dir.sh

# Issue 2043 (phase-518 W3) -- a ported ament package is sized from its own
# program: `bins/ament-census-port`'s bringup states `[system] entities =
# "census"` and no size, and this fails if a pool the census answers is left at
# its default. It builds the fixture twice (the census host build and the
# image), so it is a BUILD-tier gate (`build-serial`), and gate.yml runs it in
# the merge group beside `template-copy-out`.
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "knobs")]
[metadata("issue", "docs-2043")]
ament-census-sizing:
    @bash scripts/check-ament-census-sizing.sh

# Issue 2805 -- the census of an OWNED entry on a cross board is taken when the
# entry depends on its workspace's own message package. The census is a host
# build of the entry's package alone, which has to generate that package; this
# takes it for `bins/owned-census-local-msgs` and fails if the take refuses or
# the census misses the entry's publisher. It builds the entry for the host, so
# it is a BUILD-tier gate.
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "knobs")]
[metadata("issue", "docs-2805")]
owned-census-local-msgs:
    @bash scripts/check-owned-census-local-msgs.sh

# phase-403 W9 (issue 0965) -- the READER for the ENTITY inventory, the second
# source `NanoRosMessageBounds.cmake` says by name that it needs.
#
# The derivation itself is unit-tested in `nros_cli_core::entity_inventory`
# (`cargo test -p nros-cli-core`), including the island's 33-entities /
# 19-slots case. This gates what CMAKE owns: a refusal publishes NO number, an
# unknown schema FATALs rather than being read field-by-field, a missing input
# refuses rather than breaking a clean-tree configure, and a broken declaration
# is fatal and names the component. The CLI is STUBBED, so this needs cmake and
# nothing else -- no cargo build, which is what keeps it affordable on the fast
# line beside its sibling above.
[group('needs:cmake')]
[metadata("topic", "knobs")]
[metadata("issue", "docs-0965")]
entity-inventory-knobs:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip entity-inventory-knobs "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-entity-inventory-tests.sh

# phase-454 W4 (RFC-0100 D4) — the CMake reader for the sizing descriptor.
#
# Same shape and same argument as `entity-inventory-knobs` above: the schema,
# the per-field refusal and the CMake projection are unit-tested in Rust, and
# this gates what CMAKE owns. Four of the five assertions are failures this tree
# has already paid for once — publishing into the function frame instead of the
# caller's, a refused field leaving a value variable behind, a configure-time
# emitter with no `CMAKE_CONFIGURE_DEPENDS` edge (issue 1018), and a broken
# input that configures cleanly. The CLI is STUBBED, so this needs cmake and
# nothing else.
[group('needs:cmake')]
[metadata("topic", "knobs")]
[metadata("issue", "docs-1018")]
sizing-descriptor-reader:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip sizing-descriptor-reader "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-sizing-descriptor-tests.sh

# Issue 1663 -- Cyclone's `descriptors.cpp` table on the CMAKE road. Its single
# writer there is the register-TU generator, which records every registry key
# it generates; a deferred call sizes the table from the distinct keys (only
# ever above the header's 256), and a pin smaller than that is refused. Each
# case configures AND builds a one-TU stand-in that `static_assert`s the value
# it was compiled with, so this asks the compiler, not the cache. cmake only.
[group('needs:cmake')]
[metadata("topic", "rmw")]
[metadata("issue", "docs-1663")]
cyclonedds-descriptor-cap:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cyclonedds-descriptor-cap "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-cyclonedds-descriptor-cap-tests.sh

# issue 1436 — the parameter inventory is a PEER of the entity inventory, not a
# passenger on it.
#
# `EntityInventory::from_model`'s predicate asked "does this describe WIRING?",
# narrower than the question its own doc claims ("did anybody author a
# contract?"), so a contract declaring only `params:` answered `None` — and the
# cargo road, which nests the parameter attach inside that `Some` arm, dropped
# every parameter fact and failed the resolve naming wiring. The cmake road
# attaches unconditionally and was always correct. Buildless; the self-test is
# a negative control on both halves, on the normal path.
[metadata("topic", "codegen")]
[metadata("issue", "docs-1436")]
param-inventory-road-parity:
    @python3 scripts/check/check-param-inventory-road-parity.py

# phase-460 W4 (issue 1423) -- the system's domain and the image's domain agree,
# or the configure says so.
#
# `nros dev codegen system` bakes `system.toml`'s `domain_id` as
# `NROS_SYSTEM_DOMAIN_ID`; the Zephyr image runs on `CONFIG_NROS_DOMAIN_ID`. No
# layer compared the two, and the island shipped with 2 in one and 10 in the
# other until a person noticed. `nros_system_generate` now refuses the
# disagreement naming all three values; this gates that refusal and its negative
# control (equal values configure). Same shape as its two siblings above: the
# CLI is STUBBED (the ladder from `system.toml` to the define is unit-tested in
# `codegen_system.rs`), so this needs cmake and nothing else.
[group('needs:cmake')]
[metadata("topic", "codegen")]
[metadata("issue", "docs-1423")]
system-domain-agreement:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip system-domain-agreement "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-domain-agreement-tests.sh

# issue 1550 -- the same agreement on the ENTRY road. `nano_ros_add_executable`
# never reaches `nros_system_generate`, so its images were checked by nothing:
# the leaf's system.toml domain was printed and compared with no one, and a
# transport snippet that stated no domain left the image on Kconfig's 0.
# `cmake/NanoRosDomainAgreement.cmake` compares Kconfig, the entry's
# system.toml and every merged fragment that states the symbol; this gates the
# refusal, its three-value message, the snippet/command-line provenance the
# boot record carries, and the agreeing controls. cmake only.
[group('needs:cmake')]
[metadata("topic", "codegen")]
[metadata("issue", "docs-1550")]
entry-domain-agreement:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip entry-domain-agreement "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-entry-domain-agreement-tests.sh

# issue 1396 (class: issue 1312) — a build shim's `--target` must name an
# `[image.<id>]` / `[deploy.<id>]` block some bringup declares.
#
# `--target` selects that block, and an id naming NONE is not refused: the sched task
# resolver falls through to `BoardFamily::Linux`, so an embedded image silently
# bakes the HOST's `[tasks.*.posix]` priorities. Four shims had synthesised one;
# 1312 fixed two and left NuttX and PlatformIO with no tracked id in their
# comments, which is why it could add no gate. Buildless; `--self-test` drives
# both verdicts over synthetic files including the two real pre-fix shim bodies.
[metadata("topic", "codegen")]
[metadata("issue", "docs-1396")]
shim-codegen-target:
    @python3 scripts/check-shim-codegen-target.py

# issue 0946 — the connect locator has exactly ONE producer.
#
# `NROS_ENTRY_LOCATOR` (the address an embedded image dials) was computed by two
# independent per-platform ladders that DISAGREED on threadx and freertos, one of
# which carried the note "Mirrors NanoRosNodeRegister.cmake freertos branch; keep
# in sync" — a hand-sync instruction with nothing enforcing it. The invariant is
# ONE PRODUCER, not equal literals: the lanes cite different networks and may
# each be right, so the gate demands one table rather than one value. Drift is
# silent (a wrong locator builds and links; the image just connects nowhere), so
# this needs a check and not a convention. Buildless — pure source analysis.
[private]
[metadata("topic", "codegen")]
[metadata("issue", "docs-0946")]
entry-locator-ssot:
    @python3 scripts/check-entry-locator-ssot.py

# Issue 1003 / 1017 — every emitted `run_components` call must NAME a session.
#
# Ten CMake entry templates passed only the setup fn, which binds the overload
# that hard-codes `"node"`. Every image built through `nano_ros_add_node` then
# registered under that name, and the XRCE client key derives from it — a talker
# and a listener hashed to ONE client. It survived from 2026-06-13 to 2026-09-03
# with a CORRECT sibling producer beside it (`emit_cpp.rs` has passed the
# boot-config name since 2026-06-27): two spellings of one fact, uncompared.
#
# The check covers BOTH producers, and deliberately does NOT know the per-board
# overload sets — encoding those here would make this a third authored copy,
# which is the defect it guards. See the script's header.
[metadata("topic", "codegen")]
[metadata("issue", "docs-1003")]
entry-session-name:
    @python3 scripts/check-entry-session-name.py

# phase-432 W3.3 / phase-469 W1 — a codegen pack that is half-wired must fail
# LOUDLY rather than emit nothing. "Adding a language is cheap" is only good news
# if adding a BROKEN language is not equally cheap: a pack directory with no
# manifest, a language pack missing the fields its consumer needs to name its
# output, a `Language` variant nothing renders, or a language whose generated
# bytes are recorded in no golden. Each of those builds green today and fails on
# someone's board.
#
# BOTH pack families, one gate: the ENTRY packs and — since phase-469 W1 — the
# MESSAGE packs under `rosidl-codegen/packs/`. Same rule, so it grew an arm
# rather than acquiring a sibling script; a second gate over one rule is the
# defect phase-469 exists to remove, one level up. The name still says `entry`
# because it is one the growth-only gate-registry baseline carries and
# regenerating that is reserved for a RETIREMENT (issue 1071) — read it as
# "pack conformance".
[metadata("topic", "codegen")]
[metadata("issue", "docs-1071")]
entry-pack-conformance:
    @python3 scripts/check-entry-pack-conformance.py

# phase-469 — a language is a TYPE inside the CLI. A string compared against a
# language spelling (`"c" =>`, `lang != "c"`, `== Some("rs")`,
# `.unwrap_or("rust")`, `ends_with(".cpp")`) is a decision the compiler cannot
# see, so a fourth language falls off it silently. POSITIONAL, not a grep for
# the word `lang` — that predicate matched 53 lines it could not classify and
# was declined as an allowlist. This one flags zero lines with no exemption
# list, and run over the pre-S2 tree it finds the ~25 sites S2/S3/W2/W3 typed.
# Spellings are harvested from `nros-lang`, never authored here.
[metadata("topic", "spellings")]
cli-language-literals:
    @python3 scripts/check-cli-language-literals.py

# A leaf that consumes its own `generated/` must be visible to
# `scripts/regenerate-bindings.sh` (which globs tracked package.xml), or its
# bindings freeze silently — eight test bins had frozen several phases back.
[metadata("topic", "codegen")]
generated-leaf-regenerable:
    @bash scripts/check-generated-leaf-regenerable.sh

# phase-330 W7.e — committed SystemModels are BANNED: the model is a build
# artifact (generated into <ws>/build/nros/models by `nros configure`); tracking
# one re-opens the issue-0380 hand-edit/regeneration conflict. Supersedes
# check-model-dims (W5.b: the dim baseline protected committed files that no
# longer exist; `nros dev image model-dims` remains for inspection).
# issue 0571 — a matrix consumer must narrow its own cell list
# (`nros_tests::lane_scope::admits`). Several consumers are ONE generically-named
# test each over every platform's cells, so nothing outside the test can
# deselect a cell: a host lane boots whatever images exist, and the cells whose
# images do not exist vanish into a green. Issue 1900 retired the gate's other
# arm ("a platform token in the FILE name lets the lane filter exclude it") —
# no run is narrowed by name any more. Buildless.
# phase-351 W5 — every cargo target cmake creates must receive the resolved
# board facts + site config. The failure this guards is NOT a wrong value but no
# value, defaulted, with no diagnostic (issue 0529's shape) — which is how the
# board rung stayed dead from phase-290 to here. Buildless.
# issue 0606 — every `[deploy.*].board` resolves to exactly ONE descriptor. The
# field carries the DOWNSTREAM ecosystem's board id, so the descriptor covering
# it must claim that spelling; otherwise the deploy resolves to nothing and
# Phase 380 W0 — every COMMITTED generated message must carry `Message::FIELDS`.
#
# The schema is what `nros_serdes::size` computes a serialized-size bound from,
# and a missing one is SILENT: phase-380 W4's build-time buffer assertion has
# nothing to check and passes, so the subscription drops samples at runtime
# instead. Measured before W0: 27 of 64 structs had none, purely because three
# crates predated the schema emitter and nobody said so.
[private]
[metadata("topic", "codegen")]
[metadata("issue", "docs-0571")]
generated-schema-coverage:
    @python3 scripts/check-generated-schema-coverage.py

# phase-363 (W2's class) — `file(GLOB)` over `.msg`/`.srv`/`.action` captures the
# interface set at CONFIGURE time, so a newly added message is invisible until
# an unrelated reconfigure and the build ships the OLD generated sources. W2
# fixed the file it was looking at; the Zephyr COPY kept the bug until the
# phase's standing re-sweep found it. Gated so there is no third occurrence.
[metadata("topic", "codegen")]
interface-glob-configure-depends:
    @python3 scripts/check-interface-glob-configure-depends.py

# phase-403 W8 (issue 0940) -- the READER for the exported message-bound
# inventory must derive the four size knobs a bound inventory can answer, and
# must REFUSE loudly rather than derive over a closure holding an unbounded
# type. The second half is the one worth gating: deriving over the bounded
# subset yields a plausible number a real sample can exceed, and the drop is
# SILENT on the C++ arena dispatch path. `cmake -P` against hand-written
# fragments -- no build, no codegen, no toolchain, seconds -- so it belongs on the
# fast line beside its cmake sibling above.
[group('needs:cli')]
[metadata("topic", "knobs")]
[metadata("issue", "docs-0940")]
message-bound-knobs:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in cmake ninja; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip message-bound-knobs "missing host tool(s):$_missing"
        exit 0
    fi
    ./tests/cmake-message-bounds-tests.sh

# Issue 1647 -- the canonical generator's message-bound FRAGMENT must exist at the
# end of the CONFIGURE that reads it, not only after the build. As a build-time
# output only, every configure pass of a clean build dir's first build composed
# "N of N fragments have not been written yet", so the first `nros build` linked
# an image sized at the placeholder knobs and only the second was the fixed point.
# Configure-only (no compiler, no cargo); needs the in-tree CLI, so a pristine
# worktree SKIPS through the ledger rather than reporting a green it never earned.
[group('needs:cli')]
[group('needs:cmake')]
[metadata("topic", "codegen")]
[metadata("issue", "docs-1647")]
bounds-fragment-configure:
    #!/usr/bin/env bash
    set -euo pipefail
    # shellcheck source=scripts/build/check-skip.sh
    source scripts/build/check-skip.sh
    if ! command -v cmake >/dev/null 2>&1; then
        nros_check_skip bounds-fragment-configure "missing host tool: cmake"
        exit 0
    fi
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # issue 1850 — this checkout's CLI (or an explicit $NROS_CLI), never PATH.
    if ! _cli="$(nros_cli_bin --checkout-only)"; then
        nros_check_skip bounds-fragment-configure "no in-tree CLI -- run \`just setup-cli\`"
        exit 0
    fi
    NROS_CLI="$_cli" ./tests/cmake-bounds-fragment-configure-tests.sh

# Issue 1824 — the generated config header a leaf compiles against is the
# copy PLACED from the `$OUT_DIR` of the cargo run this build made, and nothing
# else. `mirror-generated-header.sh` used to CHOOSE between the leaf's corrosion
# copy and the shared `$CARGO_TARGET_DIR` side channel, and each rule of that
# choice was a fix for the last (0805 → 0978 → 0987 → 1904): a copy that is
# PRESENT is not one that is CURRENT. The self-test pins that the placed source
# is the only one, that a missing one is an error, that a pre-1824 command is
# refused, and the write-if-changed + run-marker semantics.
#
# The self-test is in the script so the rule and its cases live together; it
# stages temp dirs only (no cargo, no cmake, milliseconds), so it belongs on the
# fast line.
[private]
[metadata("topic", "codegen")]
[metadata("family", "tool-tests")]
[metadata("issue", "docs-1824")]
mirror-header-precedence:
    @bash scripts/build/mirror-generated-header.sh --self-test

# RFC-0067 D1 / phase-333 W2 — a generated message crate must be referenced as a
# PATH dep, never by registry name. Replaces the interim `check-msg-dep-redirect`,
# which could only assert that SOME `[patch.crates-io]` redirect existed up the
# config chain — a mitigation cargo ignores when it loads config from a different
# cwd (`--manifest-path` from the repo root), the hole issue 0378 called
# unclosable. A path dep has no registry in its resolution at all, from any cwd.
# Also fails on leftover retired message patch entries. Buildless.
[private]
[metadata("topic", "codegen")]
[metadata("issue", "docs-0378")]
msg-dep-is-path:
    @bash scripts/check-msg-dep-is-path.sh

# Issue 0320 — committed SystemModels must be portable: no absolute host paths in
# `meta.inputs[].path`. Buildless; regenerate with `nros configure`.
[private]
[metadata("topic", "codegen")]
[metadata("issue", "docs-0320")]
no-absolute-model-paths:
    @bash scripts/check-no-absolute-model-paths.sh

# Issue 0739 — every build-time sizing knob is enumerable, and the pools that
# declared their arithmetic carry a byte figure. Issue 0271 audited a 256 KB
# image that already tuned NINE of these and still inherited ~145 KB of defaults
# it did not know existed; four separate features had each added a static pool
# with a knob, silently. Generated, not transcribed — a hand-written list is the
# thing that goes stale the first time a feature lands.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-0739")]
pool-inventory:
    # WRITES the inventory rather than diffing a committed copy: the file is
    # generated and no longer tracked, so `--check` would report "stale" on
    # every fresh clone (a missing file compares unequal to the rendered text).
    # The assertion that mattered is `self_test()` + a scan that evaluates every
    # formula, and both still run here; the artifact the book needs falls out.
    @python3 scripts/gen-pool-inventory.py

# phase-432 W1.2 (RFC-0091) — the two packs that describe ONE memory agree.
#
# W1.1 deleted `TargetProfile`: codegen models no target. Removing a model of
# the target without adding a MEASUREMENT of it is worse than either, so this
# is the measurement. It cross-compiles size/alignment/field-offset probes from
# the C pack's `typedef struct` and the C++ pack's `#[repr(C)]` Rust glue for
# one 32-bit non-host target and compares the SYMBOL SIZES — no linking, no
# execution, and neither side ever reads the other's spelling.
#
# The idiomatic Rust pack is deliberately NOT in this pair: it carries no
# `repr(C)` and shares CDR (a wire format) rather than memory. Neither is the
# `rmw` pack, whose memory partner is upstream `rosidl_generator_c`. The header
# of the script has both arguments in full.
#
# Skips on a missing cross toolchain or an absent/stale in-tree CLI (the packs
# are `include_str!`-bundled, so a stale binary would answer for other sources).
# `--self-test` is its negative control and needs neither, so a skip still runs
# it; a full run gets it from the script's normal path, once (GitHub #7181).
[private]
[group('needs:cli')]
[metadata("topic", "codegen")]
[metadata("issue", "#7181")]
repr-memory-agreement:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in arm-none-eabi-g++ arm-none-eabi-nm rustc; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    if [ -z "$_missing" ] && [ ! -d "$(rustc --print target-libdir --target armv7a-none-eabi)" ]; then
        _missing=" rust-std for armv7a-none-eabi (rustup target add armv7a-none-eabi)"
    fi
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        python3 scripts/check-repr-memory-agreement.py --self-test
        nros_check_skip repr-memory-agreement "missing:$_missing"
        exit 0
    fi
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # issue 1850 — empty when unbuilt; `nros_cli_usable` then says so.
    nros="$(nros_cli_bin --checkout-only)" || nros=""
    # shellcheck source=scripts/build/cli-usable.sh
    source scripts/build/cli-usable.sh
    if ! nros_cli_usable "$nros"; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        python3 scripts/check-repr-memory-agreement.py --self-test
        nros_check_skip repr-memory-agreement "$nros_cli_unusable_reason"
        exit 0
    fi
    python3 scripts/check-repr-memory-agreement.py --nros "$nros"

# Issue 0268 — the per-build sizes headers (`nros_{,cpp_}config_generated.h`)
# mirrored onto the consumer include path must equal the copy build.rs wrote.
# A stale mirror sizes the C `_opaque` buffers from museum data while Rust
# placement-constructs the current object into them — silent corruption
# (0268: freertos C, 336 bytes; 0245: zephyr C++, 32 bytes). Scans whatever
# build trees exist locally; prints the tree count so a vacuous pass is visible.
# Issue 1792: the pairs come from each build.ninja's own mirror commands and the
# source from `mirror-generated-header.sh --resolve` — the old globs named
# `packages/core/`, matched nothing after the crates moved, and compared 0.
[private]
[group('needs:build-tree')]
[metadata("topic", "codegen")]
[metadata("issue", "docs-0268")]
sizes-header-mirrors:
    @python3 scripts/check-sizes-header-mirrors.py

# phase-484 W8 — the retired `NANO_ROS_*` names are refused: a `-D`, a `set()`
# or a stale cache entry of an old name is a configure error naming its `NROS_*`
# replacement, the retired `NANO_ROS_ROOT` keyword likewise, and the new names
# alone configure silently (tests/cmake-retired-names-tests.sh).
[private]
[group('needs:cmake')]
[metadata("topic", "spellings")]
cmake-retired-names:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cmake-retired-names "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-retired-names-tests.sh

# issue 0934 R1 — a leaf `system.toml` fact nano_rosConfig cached (rmw,
# platform, board) FOLLOWS the file on reconfigure, while a person's `-D` or a
# project's own `set()` still wins (tests/cmake-leaf-cache-tests.sh).
[private]
[group('needs:cmake')]
[metadata("topic", "codegen")]
[metadata("issue", "docs-0934")]
cmake-leaf-cache:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cmake-leaf-cache "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-leaf-cache-tests.sh

# The fixture builders' cache warm reads `nros build --dry-run`'s cargo line to
# learn which generated root to `cargo fetch`. That line is
# `Handoff::display()`, env first, so a `^cargo build` match found nothing once
# an image's handoff carried env (the stack-floor flags), the warm returned in
# silence, and the `--frozen` build failed on an unfetched crate
# (tests/leaf-cache-plan-parse-tests.sh). Buildless, well under a second.
[private]
[metadata("topic", "codegen")]
leaf-cache-plan-parse:
    @bash tests/leaf-cache-plan-parse-tests.sh

# A two-platform module (freertos, nuttx) skipping the platform the run did
# not select: with a sibling selected it is the run's scope and the lane
# flushes clean; with neither selected it is still SKIPPED (78), the negative
# control (tests/lane-sibling-scope-tests.sh). Buildless.
[private]
[metadata("topic", "gate-meta")]
lane-sibling-scope:
    @bash tests/lane-sibling-scope-tests.sh

# Issue 2893 -- both lane spellings, `tier2` and the `lane=tier2` a recipe
# forwards verbatim, through every lane-validating helper and the provisioned-
# roots recipe a scheduled tier 2 run died in. Negative control: a helper with
# its normaliser removed refuses `lane=linux` (tests/lane-arg-spelling-tests.sh).
# Buildless: the `linux` lane resolves its modules without cargo.
[private]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-2893")]
lane-arg-spelling:
    @bash tests/lane-arg-spelling-tests.sh

# phase-488 W3 — the ament verbs against a stock ROS 2 package's CMakeLists:
# `rclcpp_components_register_node(... EXECUTABLE ...)` generates a main that
# declares the component, `ament_auto_add_library(... SHARED ...)` builds STATIC,
# `ament_auto_add_*` take `include/` and the `package.xml` deps nano-ros answers
# for, and an AMENT message package gets a Find stub
# (tests/cmake-ament-surface-tests.sh).
[private]
[group('needs:cli')]
[group('needs:cmake')]
[metadata("topic", "codegen")]
cmake-ament-surface:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cmake-ament-surface "missing host tool(s): cmake"
        exit 0
    fi
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # issue 1850 — this checkout's CLI (or an explicit $NROS_CLI), never PATH:
    # the message resolver asks `nros dev profile`, and a host-installed `nros`
    # older than that subcommand fails every configure.
    if ! _cli="$(nros_cli_bin --checkout-only)"; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cmake-ament-surface "no in-tree CLI -- run \`just setup-cli\`"
        exit 0
    fi
    NROS_CLI="$_cli" ./tests/cmake-ament-surface-tests.sh

# issue 1990 — a build dir's `cargo` link whose target the runner sweep removed
# is re-created at BUILD time, before any cargo edge, so a swept cache costs a
# rebuild rather than `File exists (os error 17)`
# (tests/cmake-shared-cargo-link-tests.sh).
[private]
[group('needs:cmake')]
[metadata("topic", "codegen")]
[metadata("issue", "docs-1990")]
cmake-shared-cargo-link:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cmake-shared-cargo-link "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-shared-cargo-link-tests.sh

# issue 1894 — an entry's `DEPLOY`/`BOARD` keyword beside a leaf `system.toml`
# must agree with its `[image.<id>]`; a disagreeing one is a configure error
# naming both files, a guest project with no `system.toml` keeps the keyword
# (tests/cmake-entry-agreement-tests.sh).
[private]
[group('needs:cmake')]
[metadata("topic", "codegen")]
[metadata("issue", "docs-1894")]
cmake-entry-agreement:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cmake >/dev/null 2>&1; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cmake-entry-agreement "missing host tool(s): cmake"
        exit 0
    fi
    ./tests/cmake-entry-agreement-tests.sh

# phase-486 W3 — no nano-ros reader names a SystemModel field that is not the
# model's to carry: `execution.features` (the overlay holds the switches),
# `Deploy.extra`, `Deploy.target`, or a first-node-wins lifecycle read. rlm
# stops writing them at v0.1.55, so a reader that slips back works today and
# reads nothing after the pin bump (W7). Buildless; self-test first.
[group("check")]
[metadata("topic", "codegen")]
launch-model-boundary:
    @python3 scripts/check-launch-model-boundary.py

# Issue 2704 -- every road that generates per-message type support also
# generates the runtime's own interface types (`nros_runtime_interface_types`,
# the one helper), and the CLI's refusal table names the same packages per axis.
# The DERIVED axes (the contract reporter's types, on when the contract has
# monitor rows) are exercised in `cmake -P`, including the image that declares
# no feature at all. Buildless; self-test first.
[group("check")]
[metadata("topic", "codegen")]
[metadata("issue", "docs-2704")]
runtime-interface-types-roads:
    @python3 scripts/check-runtime-interface-types-roads.py
    @./tests/cmake-runtime-interface-derived-axes-tests.sh

# phase-556 W13 -- every reader of a bringup's or leaf's capability `features`
# goes through `node_interfaces::effective_features`, the one decision of which
# node interfaces (parameter services, `/rosout`) an image gets, so the
# `node_interfaces` switch reaches every road. Buildless; self-test first.
[group("check")]
[metadata("topic", "codegen")]
node-interface-readers:
    @python3 scripts/check-node-interface-readers.py

# Issue 2554 — the tracked, pre-generated message crates
# (`packages/interfaces/generated/<distro>`) were emitted by today's codegen:
# each one's NROS_EMITTED_CODEGEN_VERSION equals NROS_CODEGEN_VERSION. Enough,
# because `codegen-version-surface` refuses a template change that does not bump
# the version. Buildless, ~0.1 s.
[private]
[metadata("topic", "codegen")]
[metadata("issue", "docs-2554")]
tracked-generated-codegen-version:
    @python3 scripts/check/check-tracked-generated-codegen-version.py

# RFC-0151 D6 / M1 (#6326) -- no build road calls the real-time derivation
# directly: the C/C++ entry road, the system bake and `nros::main!` call
# `nros_rt_driver::compile` and only render its `Compilation`, so they cannot
# derive one image two ways. Buildless (`git ls-files` + a read), self-test on
# the normal path.
[metadata("topic", "codegen")]
[metadata("issue", "#6326")]
[metadata("guideline", "GL-0050")]
rt-driver-roads:
    @python3 scripts/check-rt-driver-roads.py
