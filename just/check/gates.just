# nano-ros gates: gates
#
# The gates about gates -- lane membership, self-tests, skip
# protocol, and whether a gate can fail at all.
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

# issue 1040 — `check-api-parity` sat in `just check`'s DEFAULT list and ran in
# NO workflow at all: not pull_request, not merge_group, not nightly, not
# dispatch. Its reds were therefore invisible between local full-tier runs, and
# three landed on main in a single day alongside four others.
#
# The bar is a DAILY signal, not a blocking one — `check-build` is
# schedule/dispatch-only for good reason and must stay that way.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
[metadata("issue", "docs-1040")]
[metadata("guideline", "GL-0057")]
default-gates-run-somewhere:
    @python3 scripts/check-default-gates-run-somewhere.py

# gate.yml's warm job must cache the SAME key+path as the job it warms.
# GitHub scopes a cache to the ref that created it, so only `main` writes a
# scope pull_request/merge_group can read — a drifted key means the warm job
# succeeds, uploads, and warms nothing, with no error anywhere.
[group("checks")]
[metadata("topic", "gate-meta")]
gate-cache-keys-agree:
    @python3 scripts/check-gate-cache-keys-agree.py

# GitHub #7182 -- every gate's record is on its recipe, and this holds all of
# it in one gate (the former `gate-lists` and `gate-needs`, whose scripts run
# here under their own names, so a red still names the rule):
#   * check-gate-lists: the tier classification (fast unless a `tier` says
#     build, compile or a laneless tier with a reason), the deletion ratchet
#     (issue 1071), each build gate's weight basis. The registries hold one
#     name per line (issues 0883/0884): a shared authored list is the merge
#     conflict, and no merge driver reaches GitHub's server-side rebase.
#   * check-gate-needs (phase-543 W3): a `needs:` names a capability
#     `.config/gate-lanes.toml` lists, a capability no lane claims is named,
#     and a recipe that can skip declares a `needs:`
#     (`.config/gate-needs-baseline.txt`).
#   * gate-catalog --check: every gate has a topic from the vocabulary, a
#     known tier, and a well-formed family, issue, guideline and budget.
# `just check list` prints the same records. Buildless.
[group("hygiene")]
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
[metadata("issue", "#7182")]
[metadata("guideline", "none", "a meta-gate over the gates' own records")]
gate-metadata:
    @python3 scripts/check/check-gate-lists.py
    @python3 scripts/check/check-gate-needs.py
    @python3 scripts/check/gate-catalog.py --check

# GitHub #7128 -- a fast-line gate's time budget is a ratchet: against the
# branch's base, an entry in .config/gate-time-budgets.toml may be removed or
# lowered, never added or raised, unless a commit that changes files says why
# (`Gate-Budget: <gate> <why>`). The budget itself is judged by
# `nextest-gates` from each gate's measured CPU. Both modes run the
# script's self-test first.
[private]
[metadata("topic", "gate-meta")]
[metadata("issue", "#7128")]
[metadata("guideline", "GL-0162")]
gate-time-budget-ratchet:
    @python3 scripts/check/check-gate-time-budget.py --ratchet

[private]
[metadata("topic", "gate-meta")]
[metadata("guideline", "GL-0057")]
gate-selftests:
    @python3 scripts/check-gate-selftests.py

# GitHub #7130: the two helpers check scripts share instead of hand-writing
# their own. `source_lex` is the one Rust/CMake lexer (nested block comments,
# raw strings with hashes, a lifetime vs a char literal, an identifier ending
# in `r`/`b` before a quote, doc comments, CMake bracket forms), each trap a
# seeded case. `nros_cli_json` asks a `nros ... --json` question once per run:
# a fake CLI counts its spawns, and a cached answer never outlives its run.
# Buildless, under a second.
[group("hygiene")]
[metadata("topic", "gate-meta")]
[metadata("issue", "#7130")]
[metadata("guideline", "none", "a helper's own self-test, not a code convention")]
script-lexer-and-cli-cache:
    @python3 scripts/lib/source_lex.py --self-test
    @python3 scripts/lib/nros_cli_json.py --self-test

# GitHub #7129: the slow shapes in the repository's own Python, as a rule
# table (`scripts/lib/lint_rules.py`): `re.match(p, s[i:])` in a loop (a copy
# of the rest of the buffer per position), a process spawned per file, and a
# regex looked up per character in a `while i < n` scanner. Walks are owned by
# `no-tracked-file-find` and `repo-root-walk-scope`, not here. Existing
# offenders are rows in `.config/script-antipatterns-baseline.toml` with a
# reason; a new one is refused, and so is a row that allows more than is left.
# Each rule's controls run first. Buildless, about a second.
[group("hygiene")]
[metadata("topic", "gate-meta")]
[metadata("issue", "#7129")]
[metadata("guideline", "none", "a speed rule over the gates' own scripts")]
script-antipatterns:
    @python3 scripts/lib/lint_rules.py --self-test
    @python3 scripts/check/check-script-antipatterns.py

# Issue 3062: a committed script mutates a Python source only through
# `scripts/mutant.py`, which disables bytecode and drops the module's .pyc,
# so a stale .pyc cannot run a mutant after the restore. Refuses `sed -i` on
# a .py, a backup copy of one and shutil.copy of one; runs the tool's
# stale-bytecode control. Buildless, under a second.
[group("hygiene")]
[metadata("topic", "test-source")]
[metadata("issue", "docs-3062")]
[metadata("guideline", "GL-0155")]
mutation-via-helper:
    @python3 scripts/check/check-mutation-via-helper.py

# Issue 1241's class, for EVERY ratchet baseline. A baseline's header is the
# part no gate reads, so a `sort` that scrambles it leaves every lane green —
# it did, twice (prose-issue-ref, then gate-selftest). Sorted comment blocks
# fail everywhere; a baseline whose writer declares `BASELINE_HEADER` must
# carry exactly that header. Buildless, milliseconds, self-testing.
[group("hygiene")]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-1241")]
baseline-shape:
    @python3 scripts/check-baseline-shape.py

# Issue 3016 -- a `check cpp` lane compiles with the compiler it was GIVEN
# (`NROS_CHECK_CXX`, bound to `_cxx`), never a literal `c++`: the merge
# queue runs those lanes with gcc AND clang, and a literal compile is gcc in
# both passes, so the clang pass would read green over a TU it never built.
# Also: every recipe a workflow runs under `NROS_CHECK_CXX` binds `_cxx`.
# Self-testing.
[private]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-3016")]
cpp-lane-compiler:
    @python3 scripts/check-cpp-lane-compiler.py

# Issue 3019 -- a configured build re-configures when what the locate ladder
# read moves: no cmake file asks the source ladder outside NanoRosLocate.cmake,
# and its one helper registers the CLI's stated inputs (self-test: a real cmake
# + ninja configure, moving each kind of input).
[private]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-3019")]
locate-configure-inputs:
    @python3 scripts/check/check-locate-configure-inputs.py

# Issue 3146 -- a codegen call sees the workspace's interface roots, then the
# user's exported NROS_INTERFACE_SEARCH_PATH, once: never the exported value
# instead of the roots (self-test: real cmake configures with a stand-in CLI
# that records the environment it ran with, and the ament witness's record).
[private]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-3146")]
[metadata("guideline", "GL-0053")]
codegen-search-path:
    @python3 scripts/check/check-codegen-search-path.py

# A tier's affordability claim must be TRUE. `ci-l1` says "NO FIXTURES"; it
# reached a fixture-resolving test for as long as anyone had written the claim
# down, and nothing noticed until that lane became a REQUIRED status check and
# CI went permanently red.
[private]
[metadata("topic", "gate-meta")]
[metadata("guideline", "GL-0036, GL-0057")]
lane-contracts:
    @python3 scripts/check-lane-contracts.py

# A fixture build must ask whose checkout its provisioned roots are BEFORE it
# compiles against them. The ownership guard (issue 1253) was correct and
# arrived one step late: its three callers were all downstream of the build,
# because CI runs `just build tier2` and `just ci matrix` as separate steps.
# Issue 1395 widened the reach through one shared recipe; this re-derives it, so
# the reach cannot narrow again silently — which is the only failure mode a gate
# of this shape has.
[private]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-1253")]
provisioned-root-guard-reach:
    @python3 scripts/check-provisioned-root-guard-reach.py

# GitHub #7184 -- the gates that read Rust test sources, as ONE process: each
# old gate is a rule of this family (scripts/check/families/rust-test-lint.py,
# run by scripts/check/gate_family.py), with its own verdict and nextest id
# `fast::check::rust-test-lint#<rule>`. One rule alone:
# `NROS_GATE_UNIT=<rule> just check rust-test-lint`. Each rule's own
# rationale follows, under its name.
#
# Rule `tests-can-fail`:
# issue 0702 — a test that cannot fail is worse than no test. Rejects an `Err`
# arm that prints a diagnosis and decides nothing, which is the shape eight
# separate tests had been wearing for months (see the script's docstring for the
# roll-call). Buildless: it reads tracked test sources, so it belongs on the
# fast line beside the other source gates.
#
# Rule `no-vacuous-tests`:
# A test whose body only PRINTS cannot fail, so it reports PASS on exactly the
# host it was supposed to warn about. The 2026-08-21 cleanup removed 17 of these
# (10 files, 2 of them literal cross-file duplicates); this keeps the shape from
# growing back. Self-testing: `--self-test` covers the delegating-helper and
# multi-line-print cases that a naive "has no assert!" rule gets wrong.
#
# Rule `test-precondition-guards`:
# Issue 1135 — the sibling of `no-vacuous-tests`, one level up. That gate reads a
# test BODY ("it only prints"); this one reads a test-local GUARD's SIGNATURE. A
# `require_*`/`ensure_*`/`need_*`/`maybe_*` helper that hands back a `bool` (or an
# `Option<()>`, a bool wearing a hat) has given the verdict to callers nobody
# checks, and four callers of one such helper wrote `if !guard() { return; }` — a
# bare `return` from a `#[test]` is a PASS, so four `ros2 param *` tests reported
# green on a host where our node never joined the graph, with the only evidence in
# an `eprintln!` that `--failure-output never` discards.
#
# It keys on the signature because the CALL SITE is not statically separable from
# its legitimate twin: `if !probe() { return; }` and `if check().is_ok() { return; }`
# are the same shape and only the meaning of the condition differs. A blanket
# "no bare `return;` in a test body" rule is decidable but flags 40 sites across
# the tree, mostly the legitimate form — an authored 40-entry allowlist, which is
# the map shape CLAUDE.md already records drifting. Self-tests its classifier on
# every run, not only behind `--self-test`.
#
# Rule `nros-tests-ignore-reasons`:
# An `#[ignore]` in nros-tests names the issue that decides its fate. Nothing
# runs those tests (`test-ignored` leaves nros-tests out: fixtures), so the
# reason string is the only tracker. Four had none and could no longer pass.
#
# Rule `test-capture-bounded`:
# Issue 1697 — a test read loop accumulates a child's output through
# `nros_tests::capture::append`, which bounds it. The raw
# `push_str(&String::from_utf8_lossy(&buf[..n]))` grew a test process to 91 GB
# when a Zephyr guest flooded its console (issue 1696).
#
# Rule `wait-evidence-discarded`:
# Issue 0670 — a timed-out wait's evidence must not be thrown away.
#
# `wait_for_output*` returns `Err` carrying what the process PRINTED;
# `.unwrap_or_default()` replaces it with `""`, so the assertion reports `got:`
# with nothing after it. `contract_monitor_parity` failed exactly that way, and
# the empty `got:` is why its real cause (issue 0671 — an unguarded
# `epoch_us_fn` clobber leaving the age monitor with no clock) took a separate
# investigation instead of being readable off the failure.
#
# A gate rather than a sweep, because the obvious mechanical fix is WRONG:
# `unwrap_or_else(|e| e.to_string())` folds in text that NAMES the pattern being
# waited for, so `seen.contains(<pattern>)` matches the complaint about the
# missing pattern and the test passes exactly when it should fail. Each site
# needs its assertion read. `collect_until_count` returns the two on separate
# channels for that reason.
#
# 87 sites are baselined as a SHRINKING backlog; what this buys today is that an
# eighty-eighth cannot arrive silently.
#
# Rule `test-tree-walkers`:
# issue 2422 — a recursive directory walk in nros-tests names the build-output
# predicate (`nros_tests::treewalk`) or carries a `treewalk-exempt:` reason.
# `collect_overlays` walked every built Zephyr tree and timed out a tier-2
# preflight at 60 s; it was the sixth private spelling of "is this build
# output". Self-tests against that pre-fix walker on every run.
#
# Rule `test-generated-dir-guards`:
# Issue 1430 — the third member of that family, keyed on the PATH a guard probes.
# `no-vacuous-tests` reads a test BODY, `test-precondition-guards` reads a
# helper's SIGNATURE; this reads what the condition is ABOUT.
#
# Issue 1411: `if !entry.is_dir()` stood in for "the entry package was
# generated", and was a fair stand-in until RFC-0098 D1 (phase-445 W4/W5) gave
# `build/<coord>/<entry>/` a SECOND producer — `cmd::build` writes the image's
# `nros-cargo.toml` there unconditionally, on the model-resolution FAILURE path
# too. From that commit the directory existed either way, the guard could not be
# false, its documented fallback became unreachable, and the `unwrap()` five
# lines down panicked on a file that was never generated. A directory is a
# CONTAINER: its existence is a claim about everyone who creates containers
# there, and that set grows.
#
# Narrow on purpose, and each narrowing MEASURED over the 336 test targets
# rather than chosen: only a condition whose false branch REPLACES the test (the
# probe is negated, or the `if` has an `else`) — a positive `if d.is_dir() {
# asserts }` is defensible and the one live site of it would have been flagged
# for nothing; `exists()`/`try_exists()` are in (zero of them are conditions on
# such a path anywhere, so including them flags nothing and closes a one-token
# bypass); and the path must be EVIDENCED as a directory by an `is_dir()` probe
# or a `join`/`read_dir` receiver, which keeps six extensionless BINARY paths
# under a build root out. NOT a case inside `no-vacuous-tests`: that gate's unit
# is a `#[test]` body, and 20 of the 79 generated-output path bindings in this
# corpus live in plain helper fns. Buildless, self-testing on the normal path,
# every test target. `--sweep` re-runs the measurement.
#
# Rule `ros2-daemon-queries`:
# Issue 1333 — the sibling of `ros-env-spelling`, one layer in. That one asks WHICH
# environment a `ros2` peer gets; this one asks whether a graph QUERY is allowed
# to answer from a daemon that does not share it.
#
# ros2cli keys its daemon on `ROS_DOMAIN_ID` alone (`11511 + ROS_DOMAIN_ID`) and
# reuses whatever is bound to that port. The discovery configuration is NOT in
# the key, so `CYCLONEDDS_URI` / `FASTRTPS_DEFAULT_PROFILES_FILE` /
# `ZENOH_SESSION_CONFIG_URI` — the very variables issue 1009 pins the interop bus
# with, per process, into a tempdir — are taken from whoever started the daemon.
# Measured on Humble: a daemon primed under an isolating profile answers
# `ros2 node list` with nothing and `ros2 param list` with `Node not found`, for
# a node that is live and that the same command finds with `--no-daemon`.
#
# The flag was already on 14 query helpers and missing from the 15th, which is
# the copy-paste failure the "fix the CLASS" rule names; `ros2_query_cmd` is now
# the one spelling and this gate keeps the next site from going around it.
# Buildless: greps tracked source, self-testing.
#
# Rule `zenohd-spawn-sites`:
# Issue 0573 — ZenohRouter must stay the only zenohd spawner.
#
# Rule `raw-payload-publishers`:
# GitHub #7460 -- a test program that sends hand-built bytes does it through a
# RAW publisher. A typed one refuses a sample past its type's bound (#7303), so
# four bench programs typed `Int32` published nothing, and only the nightly runs
# them. Buildless: reads tracked source, self-testing.
#
# Rule `vacuous-proofs`:
# GitHub #7800 -- a Kani harness or Verus proof that cannot fail is not
# evidence: `ensures true`, nothing stated, an `ensures` that restates its
# `requires`, `x == x`, or a Kani harness that calls no code. Exemptions name
# their reason in `scripts/check/vacuous-proofs-allow.txt`. Buildless: reads
# tracked source, self-testing.
[group("ci")]
[group('units')]
[metadata("topic", "test-source")]
[metadata("family", "rust-test-lint")]
[metadata("issue", "#7184")]
[metadata("guideline", "GL-0026, GL-0028, GL-0036, GL-0143")]
rust-test-lint:
    @python3 scripts/check/gate_family.py rust-test-lint

# Issue 1491 — `nros_scoped_target_dir <suffix>` puts a gate's cargo scratch at
# `target-<suffix>/`, a SIBLING of `target/` that the root `.gitignore`'s
# `/target/` line does not cover. A per-suffix list drifted (`target-excluded-
# tests` reached 329 MB, untracked, at the repo root), and a list derived from
# this tree's call sites could not cover a dir another branch left in a shared
# gate slot, which pristine-checkout's overlay then carried into its clean
# clone. So the root `.gitignore` holds ONE rule, `/target-*/`, and this gate
# asks git that any root `target-<x>/` is ignored and that nothing tracked
# starts with `target-` at the root. Buildless; self-tests on its normal path.
[private]
[metadata("topic", "shell-hygiene")]
[metadata("issue", "docs-1491")]
scoped-target-dirs-ignored:
    @python3 scripts/check-scoped-target-dirs-ignored.py

# Issue 1523 — `NROS_COMPONENT_LANG` was written LOWERCASE by one verb and
# UPPERCASE by another, against three case-sensitive `STREQUAL "C"` readers. So
# for every `nano_ros_auto_add_library` component `LINKER_LANGUAGE C` was never
# set, the C++ umbrella branch was always taken, and
# `nros_components_register_node`'s reader was dead code for one of its two
# producers — invisible, because the two wrong branches cancelled into the link
# line issue 0425 wants. CLAUDE.md has carried "case-normalize enum-ish cmake
# args" as a pitfall with no gate behind it since the ament verbs started
# passing lowercase `cpp` into a `STREQUAL "CPP"`. This is that gate, narrowed
# to what is checkable: the property has ONE writer (which refuses a
# non-canonical value at configure time), and every reader of a
# canonical-lowercase language variable compares a lowercase literal.
[private]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-1523")]
component-lang-vocabulary:
    @python3 scripts/check-component-lang-vocabulary.py

# phase-543 W1 — every gate as a nextest test, through the harness in
# `packages/testing/nros-gates` (`<tier>::<just target>`, from
# `check-gate-lists.py --list tests`). Not a lane yet: W5 puts the lane
# wrappers on it. The pinned cargo-nextest comes from the index's store path
# (`index_tool.py`), never PATH, and it needs no CLI and no submodule.
#   just check nextest-gates -E 'test(/^fast::/)'
#   just check nextest-gates --ignore-default-filter -E 'test(=manual::check::deny)'
[private]
[positional-arguments]
nextest-gates *args:
    #!/usr/bin/env bash
    set -euo pipefail
    nx_rc=0
    # The store copy, else a PATH copy that passes the pin's own smoke probe
    # (the ci-base image installs the pinned dist under /usr/local).
    nx="$(python3 scripts/lib/index_tool.py resolve cargo-nextest cargo-nextest)" || nx_rc=$?
    if [ "$nx_rc" -ne 0 ]; then
        echo "nextest-gates: the pinned cargo-nextest is not installed at $nx" >&2
        echo "  Remedy: just setup linux   (or: python3 scripts/lib/index_tool.py install cargo-nextest --prefix \"$(dirname "$(dirname "$nx")")\")" >&2
        exit 1
    fi
    export GIT_OPTIONAL_LOCKS=0
    # Disk preflight (W4): a build gate that runs out of space mid-link fails as
    # a compile error about something else. Refuse up front instead, naming the
    # filesystem. Two floors, because they are two filesystems with different
    # jobs. The checkout holds the build caches. TMPDIR holds the gates' fixtures
    # and the units' scratch trees (scripts/build/gate-scratch.sh), and is often
    # a RAM-backed tmpfs: 20 GiB on one contributor host, so one 30 GiB floor for
    # both refused every run there. How many units run at once scales to
    # TMPDIR's free space (the `scratch-tree` resource, issue 2356), so TMPDIR's
    # floor is only room for one unit (~5 GiB) and the fixtures. `=0` turns
    # either off.
    # #5201: one helper for every entry point's floor, whose refusal names
    # what to clean (scripts/build/disk-floor.sh).
    # shellcheck source=scripts/build/disk-floor.sh
    source scripts/build/disk-floor.sh
    nros_disk_floor nextest-gates "$PWD" 30 NROS_GATE_MIN_FREE_GIB
    nros_disk_floor nextest-gates "${TMPDIR:-/tmp}" 8 NROS_GATE_MIN_FREE_TMP_GIB
    just _check-skip-reset >/dev/null
    # The tool config (W4): resource groups, threads-required, and priority from
    # the previous run's junit. Generated per run from the recipe attributes.
    manifest=packages/testing/nros-gates/Cargo.toml
    tgt="$(cargo metadata --no-deps --offline --format-version 1 --manifest-path "$manifest" \
        | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
    cfg_dir="$PWD/build/gates"; mkdir -p "$cfg_dir"
    cfg_rc=0
    # `NROS_GATE_ORDER=asc|desc` starts the tests in name order instead of
    # slowest first: the order-independence check (check-gate-order.sh).
    order_args=(--junit "$tgt/nextest/default/junit.xml")
    if [ -n "${NROS_GATE_ORDER:-}" ]; then
        order_args=(--order "$NROS_GATE_ORDER")
    fi
    python3 scripts/check/check-gate-lists.py --list nextest-config \
        "${order_args[@]}" > "$cfg_dir/nextest-gates.toml.new" || cfg_rc=$?
    if [ "$cfg_rc" -ne 0 ]; then
        echo "nextest-gates: could not generate the tool config (rc=$cfg_rc)" >&2
        exit 1
    fi
    mv "$cfg_dir/nextest-gates.toml.new" "$cfg_dir/nextest-gates.toml"
    rc=0
    # Never a previous run's: the verdict below reads this file.
    rm -f "$tgt/nextest/default/junit.xml"
    # Each gate's wall and CPU time, written by the harness (GitHub #7128):
    # the time budget below and the timings file read them.
    export NROS_GATE_RUSAGE_DIR="$tgt/nextest/default/gate-usage"
    rm -rf "$NROS_GATE_RUSAGE_DIR"
    mkdir -p "$NROS_GATE_RUSAGE_DIR"
    # The proxy's toolchain, as `cargo nextest` would have had it (#5388).
    source scripts/lib/nextest-toolchain.sh
    nros_nextest_toolchain
    "$nx" nextest run --manifest-path "$manifest" \
        --tool-config-file "nros-gates:$cfg_dir/nextest-gates.toml" \
        --test-threads "${NROS_GATE_JOBS:-$(nproc)}" "$@" || rc=$?
    # Per-gate timings for whoever asked (`NROS_GATE_TIMINGS_FILE`, set by
    # the pre-push log), as `name rc wall_ms cpu_ms`; cpu is not measured
    # under nextest and is 0.
    if [ -n "${NROS_GATE_TIMINGS_FILE:-}" ]; then
        python3 scripts/check/check-gate-lists.py --junit-tsv "$tgt/nextest/default/junit.xml" \
            --usage "$NROS_GATE_RUSAGE_DIR" \
            > "$NROS_GATE_TIMINGS_FILE" || echo "nextest-gates: could not write $NROS_GATE_TIMINGS_FILE" >&2
    fi
    # GitHub #7128: a fast-line gate over its CPU budget, or its wall time far
    # over its hosted median, fails the run by name. Judged from the records
    # this run wrote, so it costs no second run; a red run is judged as well,
    # so a slow gate is named beside whatever else failed.
    budget_rc=0
    python3 scripts/check/check-gate-time-budget.py --records "$NROS_GATE_RUSAGE_DIR" || budget_rc=$?
    [ "$rc" -eq 0 ] && [ "$budget_rc" -ne 0 ] && exit "$budget_rc"
    # #5204 — the flake quarantine reaches the gates. A gate whose every
    # failure is in `.config/flake-quarantine.toml` stops blocking, still runs
    # and still reports; anything else keeps nextest's verdict. One decider,
    # `gate-nextest.sh`'s, the one every gate's own test run uses. Not under
    # `--fail-fast`: a quarantined first failure would cancel the gates after
    # it, and a junit missing them would read green.
    [ "$rc" -eq 0 ] && exit 0
    case " $* " in *" --fail-fast "*) exit "$rc" ;; esac
    scripts/test/gate-nextest.sh --verdict nextest-gates "$rc" "$tgt/nextest/default/junit.xml"

# phase-543 W5 — run one gate LANE (`.config/gate-lanes.toml`) through the
# nextest harness: claims preflight, the old runner's pre-steps, and a refusal
# of any tracked or untracked change a gate left in the source tree.
#   just check lane fast
#   just check lane build --partition slice:1/3
[positional-arguments]
lane name *args:
    @bash scripts/build/gate-lane.sh "$@"

# phase-543 — is every gate's verdict independent of the order gates run in?
# Runs one tier of this machine's lane twice, tests started in opposite name
# orders, and compares each test's verdict. Two runs of the tier, so it is on
# no lane: run it on demand (`just check gate-order [fast|build|gate|all]`;
# `NROS_GATE_SCOPE=ci just check gate-order all` is `just ci gate`'s shape).
[positional-arguments]
gate-order tier="fast":
    @bash scripts/check/check-gate-order.sh "$1"

# phase-543 W4 — the worktree cache trim (`scripts/build/trim-caches.py`,
# run at the end of `just ci gate`). `--self-test` runs the script's negative
# controls over a synthetic tree (unit boundaries, least-recently-used order,
# the budget winning over recency with only an in-use unit spared, and that its
# own scan does not refresh the access times it reads) and reads none of this
# host's caches: the report over the real areas cost what the host held, 24 s
# of CPU on a host with ~10k units, so a gate's cost scaled with the host
# rather than the code. `just trim-caches` is that report. GitHub #6849: then a real
# `cargo build` holds a scratch target dir while the report runs, which must
# spare that profile and name its lock (a hand-taken flock cannot show which
# lock cargo takes, or in which mode). GitHub #7584: `setup-cli`'s one repair
# of an incremental cache rustc left inconsistent (rust-lang/rust#81280) --
# the exact link-error shape, the named crates only, moved aside under a
# git-ignored target dir, one generation kept -- runs its controls here.
[private]
[metadata("topic", "gate-meta")]
[metadata("issue", "#6849")]
cache-trim:
    @python3 scripts/build/trim-caches.py --self-test
    @python3 scripts/build/incremental-poison.py --self-test
    @bash tests/trim-caches-live-cargo-tests.sh

# Issue 3123: a store tool held at a version other than this checkout's pin
# is off PATH, and the only notice was activate.sh's stderr, which gate
# runners discard. Runs its negative control (a fake store: a stranded
# `required` pin refuses, an `opt-in` one warns, a pinned store is silent),
# then reports this host. `ci gate` reaches the same report through
# `_require-worktree-provisioning`. Buildless, under a second.
[group("hygiene")]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-3123")]
[metadata("guideline", "none", "a host provisioning report, not a source-tree rule")]
store-pins:
    @bash scripts/check/check-store-pins.sh

# Issue 3133: WHICH sccache a recipe uses is `nros_sdk_tool_bin_or_path`'s one
# answer (the pinned store copy, else a host install, never a store copy off
# the pin), read by RUSTC_WRAPPER and the C/C++ launchers. It was `command -v
# sccache`, so a gate from a shell that never sourced activate.sh compiled
# everything uncached. Negative control over a fake store/index/PATH, then the
# justfile's own NROS_SCCACHE_REAL with no sccache on PATH. Buildless, ~1 s.
[group("hygiene")]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-3133")]
[metadata("guideline", "none", "a host provisioning resolver, not a source-tree rule")]
sccache-resolve:
    @bash scripts/check/check-sccache-resolve.sh

# GitHub #7184 -- the gates that read the gate and lane map itself
# (just/check, the lane tables, the workflows that run them) and check that
# every gate runs somewhere it can, as one family. Each old gate is a rule of
# this family (scripts/check/families/gate-map.py, run by
# scripts/check/gate_family.py), with its own verdict and nextest id
# `fast::check::gate-map#<rule>`. One rule alone: `NROS_GATE_UNIT=<rule> just
# check gate-map`. Each rule's own rationale follows, under its name.
#
# Rule `gate-lane-jobs`:
# phase-565 W4 — every gate lane runs somewhere, provisioned by its claims:
# each `[lane.<name>]` is some workflow job's NROS_GATE_SCOPE or names the
# `local` place it runs; each scoped job runs the provision-gate-lane action
# or says in NROS_GATE_PROVISIONED_BY what provides its claims; every
# NROS_GATE_SCOPE names a declared lane. Buildless; self-tests on its normal
# path.
#
# Rule `gate-lane-preflight`:
# phase-543 W5 — the lane preflight's probes cover every capability in
# `.config/gate-lanes.toml`, and every lane claims only listed ones. Asks no
# host state; self-tests on its normal path.
#
# Rule `gate-lane-provisioned`:
# issue 2382 — a CI job that runs a gate lane (`NROS_GATE_SCOPE`) whose
# `.config/gate-lanes.toml` claims include something the job must FETCH
# (submodules, git-history, zephyr-tree) runs `scripts/ci/provision-gate-lane.sh
# <lane>` before it. Without it the lane's preflight refuses and no gate runs
# (the build lane, three nights). Buildless; self-tests on its normal path.
#
# Rule `gate-visibility`:
# A gate must exercise its own failure path EVERY time it runs, not once behind
# a flag on the day it was written. A baseline ratchet: the debt may only
# shrink, and a script that gains a selftest must leave the baseline.
# Issue 0993 — a gate no pull_request or merge_group job runs is a gate that
# rots. `just check build` is invoked once, in `gate.yml`, behind a
# `schedule`/`workflow_dispatch` guard, so nothing in it gates a merge and a red
# there is invisible until somebody reads a nightly (issue 0981: a red sat on
# `main` for a day behind a green required `CI`, and two changes reached a green
# pull request while failing `just ci gate` locally).
#
# The ungated set is written down in `.config/ungated-gates.txt` and may only
# SHRINK — same ratchet as the selftest baseline. Membership is TESTED, not
# argued: a pristine worktree, then `just check <gate>`. Twenty gates passed
# that with no build artifacts and moved to this line; the nineteen that remain
# each fail it for a stated reason.
#
# Rule `interlock-visibility`:
# Every CI job gated on a `vars.*` interlock must have a job that reports
# whether it ran. A skipped job does not colour its run, so post-submit reported
# SUCCESS on runs where the tier-2 matrix — every fixture build and every E2E
# cell in that lane — had not executed at all.
#
# Rule `lane-claims-provisioned`:
# phase-565 W2 — every capability says how it is provided
# (`[provision.claim]` in .config/gate-lanes.toml): a provisioner, a
# `claim_<name>` in scripts/lib/claim-provision.sh that both `just
# setup-worktree` (the `dev` lane) and CI's provision-gate-lane.sh run, or a
# named HOST remedy. Refuses a capability with neither, a provisioner with no
# implementation or missing from `[provision] order`, and either caller no
# longer running the library. Buildless; self-tests on its normal path.
#
# Rule `lane-coverage-labels`:
# issue 1514 — a lane's LABEL must not claim an event its step does not run on.
#
# `just check build` is `schedule`/`workflow_dispatch` only, and the job it lives
# in was named "full on PR" while the header said the compile tier ran on pull
# requests. Issue 1226's rule in its REPORTING form: two sessions in one day
# chased `check::build` reds the PR lane would never have shown them, and the
# label is how a contributor decides whether a red is theirs. Events are MEASURED
# from the step's own `if:` and the claim is read from the file, so there is no
# table to drift. Buildless; self-tests both verdicts on the normal path.
#
# Rule `lane-provisioning-single-source`:
# phase-565 W1 — what the `submodules` claim provisions is ONE table,
# `[[provision.submodule]]` in .config/gate-lanes.toml, read only through
# scripts/lib/lane_provision.py. Refuses a code line that reads the retired
# `.config/worktree-provisioning.txt`, or that parses the table outside the
# helper; its negative control is a second reader. Buildless; self-tests on
# its normal path.
#
# Rule `merge-group-gates`:
# Issue 1453 — a gate the maintainers DECIDED must gate the merge queue
# (`template-copy-out`, 2026-10-17) still runs on `merge_group`, still feeds the
# required `CI` through a `sibling` line, and is not on `pull_request`.
# `default-gates-run-somewhere` is satisfied by a nightly placement, so moving
# the job back to `schedule` would undo the decision with every gate green —
# issue 1226's shape. The selftest mutates a synthetic workflow each way.
#
# Rule `preconditions-provisioned`:
# Every tier precondition must have a provisioner, and it must be reachable
# from `just setup <scope>`. `check-tier-preconditions` asserts host facts;
# `_setup-common` provisions them; nothing kept the two lists in agreement, so
# the gaps surfaced one 40-minute CI run at a time (issue: host-tests tier1 ->
# three unmet preconditions -> then clang-format one layer deeper).
#
# Classifies each precondition as setup / build / manual and checks the map in
# BOTH directions, because a map checked one way drifts silently.
#
# Rule `required-contexts-reportable`:
# Issue 0975 — a REQUIRED check that cannot report on a pull request freezes the
# repo, and it freezes it SILENTLY: no red check, no message, just PRs that never
# merge. Requiring `L3` (a merge_group-only job) did exactly that to seven PRs.
# Also rejects a required job gated on `vars.`/`secrets.`, which can be switched
# off in Settings with nothing in any diff to show it.
#
# Rule `tier-has-ci-owner`:
# Every tier RFC-0061 declares must be RUN by some workflow. Two of four were
# invoked by nothing at all, and a tier nobody runs cannot go red to say so
# (phase-411).
#
# Rule `workflow-just-provisioning`:
# phase-466 W2 — a job that runs a `just` recipe must OBTAIN `just`. `probe.yml`
# is the one lane that cannot run inside `nano-ros-ci` (it drives `docker run`
# itself), so it is on a bare `ubuntu-latest`, and its first scheduled run died
# in both jobs in under a second on `just: command not found`, exit 127.
#
# This is the one prerequisite the repo cannot assert at RUN time, which is why
# it is static: every precondition we own is written as a `just` recipe, so
# `just doctor` needs `just`. `activate.sh` does warn, one line before the fatal
# error, and calls itself harmless — correctly, since a sourced file cannot know
# whether a recipe follows.
#
# Sibling of `workflow-repo-env` and NOT implied by it: probe.yml DID source the
# environment. The two share one detector (`scripts/lib/workflow_commands.py`),
# so neither can drift toward green on a heredoc or a comment.
#
# Reach includes `.github/actions/*` — `setup-nros-cli` runs `just` and installs
# nothing. Pure YAML + Dockerfile text, no network, no build.
#
# Rule `workflow-steps-run-on-job-events`:
# GitHub #6775 -- a job enabled on an event runs at least one of its checking
# steps there. `test-lane-contracts` ran on every pull request with all its
# test steps conditioned to the merge group, so a PR got a green check that
# had run nothing (issue 1226's shape). Reads each `if:` for the event alone;
# a step that MIGHT run is never a finding.
[group('units')]
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
[metadata("issue", "#7184")]
[metadata("guideline", "GL-0035, GL-0036, GL-0057")]
gate-map:
    @python3 scripts/check/gate_family.py gate-map

# GitHub #7184 -- the gates that check the lane skip protocol (how a lane or a
# test reports a skip, and that a named lane fails rather than skips), as one
# family. Each old gate is a rule of this family (scripts/check/families/skip-
# protocol.py, run by scripts/check/gate_family.py), with its own verdict and
# nextest id `fast::check::skip-protocol#<rule>`. One rule alone:
# `NROS_GATE_UNIT=<rule> just check skip-protocol`. Each rule's own rationale
# follows, under its name.
#
# Rule `lane-skip-class`:
# Issue 0584 — an out-of-lane skip must SAY `lane`; the old plain `skip!` was
# read as `capability` (issue 1758 removed it; `lane_skip!` is the only skip), so a fixture the lane deliberately did not build gets counted as
# a missing capability and the sweep summary lies about which gap a run has.
#
# Rule `lane-skip-interpreters`:
# The lane-skip protocol is only a protocol where the CALLER reads it.
# `nros_lane_skip` exits 78 and one driver interprets that; a producer reached
# from anywhere else emits a skip nobody can hear, and 78 lands as a plain
# failure. `provision-zenohd` did exactly that from `native.just`'s `setup` the
# day the self-hosted runner stopped being root: an honest skip failed L3 and
# stalled the merge queue for every PR in the repo.
#
# Rule `lane-skip-protocol`:
# issue 0650 — a fixture lane that cannot run must report SKIPPED (rc 78), never
# build nothing and print "<platform> test fixtures built." with exit 0. That
# false OK is how six diverged riscv64 examples reached main: every host without
# the toolchain reported the lane green. Self-tests its own classifier.
#
# Rule `named-lane-fails`:
# phase-411 W2 — 0599/0650 gave a lane the SKIPPED verdict; this says WHO MAY
# HAVE IT. A platform reached by a preset or the broad default may skip and is
# reported; a platform the operator NAMED (`just zephyr build-fixtures`) must
# work, because naming it is the whole specification. Runs the protocol both
# directions on every invocation — a named skip regressing to a pass is
# invisible to a grep, so the gate makes the call instead of reading it.
#
# Rule `skip-marker-matching`:
# issue 0658 — `[SKIPPED:<class>]` does not contain `[SKIPPED]`, so a hand-rolled
# literal match reclassifies every CLASSED skip as a FAILURE. Five matrix
# aggregators had written that literal independently, turning five tier-2 lane
# skips into tier-2 reds. One helper per language now owns the match
# (`nros_tests::skip_marker`, `scripts/test/skip_marker.py`). Self-tests its own
# matcher against the actual pre-fix line on every run. Issue 1729 — and the
# Python helper's NESTED-marker reading, which must look inside the failure's
# own message, never at a matrix test's printed `[SKIPPED:lane]` summary.
#
# Rule `skippable-tests-tolerant`:
# A test that can SKIP must be run by a runner that understands skips.
# `nros_tests::lane_skip!` PANICS with a `[SKIPPED:lane]` marker (Rust's harness
# has no native skip), and only `_nextest-tolerant` rewrites it before tallying —
# so a bare runner turns an out-of-scope test into a red naming a test the
# change never touched.
[group('units')]
[metadata("topic", "gate-meta")]
[metadata("family", "skip-protocol")]
[metadata("issue", "#7184")]
[metadata("guideline", "GL-0035")]
skip-protocol:
    @python3 scripts/check/gate_family.py skip-protocol
