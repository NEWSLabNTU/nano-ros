# nano-ros gates: lanes
#
# The COMPILE and LINK lanes: each builds or resolves something, and
# these are most of the build tier (`[metadata("tier", "build")]`). Grouped by being a
# lane rather than by subject, because that is how they run and how
# they fail.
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

# Phase 379 W2 (landed 2026-08-25) — every item where the nano-ros user API does
# not correspond to rclc/rclcpp/rclrs carries a written verdict: one file per row
# (issue 1091), in 17 topic directories under docs/reference/api-parity-ledger/.
#
# It re-extracts OUR surface every run (clang for C/C++, nightly rustdoc for
# Rust) so an edit that moves us away from ROS 2 fails the gate instead of
# aging the ledger. The ROS 2 side is the recorded surface and needs no ROS
# install.
#
# ON THE FAST LANE since this commit, and the reason it was not is worth
# keeping. `.config/gate-lane-exempt.txt` excused it as "a REPORT, not a gate",
# which stopped being true: the recipe runs `--check`, which EXITS NON-ZERO on
# an unledgered row. It is a gate, and one that only `just ci gate` ran — so a
# report that had been wrong about 43 C symbols (issue 1188: our `rcl_*` /
# `rclc_*` exports were invisible to the correlator, and read as gaps we did
# not have) sat unnoticed until someone ran the full tier.
#
# Affordable, measured warm on this host: c 0.3 s, cpp 13.9 s, rust 11.2 s.
# It resolves NO build artifact — the C side is `-I` over source headers, and
# the Rust side points `CARGO_TARGET_DIR` at a fresh temp dir, so it is
# hermetic and its cost does not depend on what the tree has already built.
# That is what makes it lane-legal: `check-lane-contracts` bans a gate that
# RESOLVES an artifact its lane did not produce, and this produces its own.
#
# A new divergence fails this with the row's key and the bucket it landed in.
# Add the row as its own file in the matching topic directory (the failure
# prints each file name); `--topic <name>` shows the stage.
#
# Verify the user API still corresponds to rclc / rclcpp / rclrs.
[group("check")]
[metadata("tier", "compile")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-1091")]
api-parity:
    @python3 scripts/api-parity.py --edition all --check --require-disposition

# Borrowed-view runtime E2E (RFC-0033 / #0423) — link the C + C++ proof binaries at
# the build stage, then RUN them (they assert every borrowed view aliases the CDR
# buffer). The composite (cargo + codegen + a raw gcc/g++ link with a weak
# config-variant anchor) is the `borrowed_e2e` `fixture-script` row (issue 1656),
# so this builds exactly that row — the same stamp every fixture lane builds.
[private]
[metadata("tier", "build")]
[metadata("cpu-basis", "light", "median peak 1 over 9 build-tier runs on host 139 (max 6)")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0423")]
borrowed-e2e:
    #!/usr/bin/env bash
    set -e
    NROS_FIXTURE_ID=borrowed_e2e bash scripts/build/compile-check-fixtures.sh
    # Skip-capable: routed through the tolerant runner so an unmet
    # precondition reads as a SKIP rather than a red naming a test the
    # change never touched. Gated by `check-skippable-tests-tolerant`.
    just _nextest-tolerant -p nros-tests --no-fail-fast --test borrowed_e2e

# The host C LINK smoke (issue 2685, phase-567 W7): build `libnros_c.a` in the
# shape it SHIPS, link one C program against it and run it. The first half of
# `check c`, factored out so the merge-gating lanes can afford it: ~27 s cold,
# ~0.3 s warm, where `check c` as a whole is build tier.
#
# Why it exists: #4151 (48699e26c3) left five undefined `nros_platform_can_*`
# references in the shipped archive, and the PR's `CI` and the merge queue's
# both passed, because no job on either event LINKED a host C program. Only
# `check::build` did, daily, so every agent's `just ci gate` sat red for ~3 h
# on a cause outside its diff. A syntax check or a `cargo build` cannot see
# this class: an archive with an undefined symbol builds fine, and the error
# exists only at the final link.
#
# `check c` depends on this, so the build and the link have ONE spelling and
# share one target dir. Tier `exempt` rather than `build` for that reason: a
# build-tier row would run it AGAIN beside `check c` under the gate harness,
# two recipes placing into one dir at once. gate.yml's `check-c-link-smoke`
# job runs it by name on every event, unconditionally (never path-filtered,
# never excused as docs-only), and `ci-ok` fails on a skip of it.
[private]
[metadata("tier", "post-build", "a host C link: gate.yml's `check-c-link-smoke` job runs it by name on push, pull_request, merge_group and workflow_dispatch with no path filter; locally `check c` (build tier) depends on it, which `just ci gate` reaches (issue 2685)")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-2685")]
c-link-smoke:
    #!/usr/bin/env bash
    set -e
    source scripts/build/cargo.sh
    # issue 1354 — `check c`'s own Cargo target dir (see the long note there):
    # this IS `check c`'s first half, so it shares the dir and `check c` reuses
    # the archive and placed headers rather than building them twice.
    gen="$(nros_scoped_target_dir check-c)"
    export CARGO_TARGET_DIR="$gen"
    placed="$gen/placed"
    cgen="$(nros_locate_artifact c-include --placed-dir "$placed")"
    echo "C link smoke: libnros_c.a (shipped features) + one linked, RUN program"
    # issue 0400 follow-up — this build GENERATES the headers every C check
    # compiles against, so its failure must not be swallowed. It used to run
    # `--quiet 2>/dev/null || true`, which turned "the generator never ran" into
    # "your C headers are broken": every `*_OPAQUE_U64S` came back undeclared
    # from a `cc` line that says nothing about cargo. Diagnosing that cost four
    # wrong hypotheses; the build's own error names the cause in one line.
    nros_cargo_placed "$placed" nros-c -- build -p nros-c --no-default-features --features "{{C_API_SHIPPED_FEATURES}}" --quiet
    echo "  - RFC-0033 borrow views: stream alignment + checked count (issues 1148/1149)"
    # The link IS the smoke: an undefined symbol anywhere in the archive's
    # reachable closure fails here (#4151: `undefined reference to
    # nros_platform_can_open`). The program also pins two defects a syntax
    # check cannot see: `rclc_cdr_borrow_le_slice_*` returned 0 on every 8-byte
    # sequence while handing back padding as data, and a wire count of
    # 0x40000000 wrapped `(size_t)cnt * sizeof` to 0 on every 32-bit target. It
    # links the `libnros_c.a` the build above just produced (so `rclc_cdr_align`
    # is the Rust reader's own alignment, not a C copy of it) and exercises the
    # 32-bit wrap through `rclc_cdr_seq_byte_len`'s explicit limit, because this
    # host's `size_t` cannot. `test -f` first — a missing TU must not read as a
    # pass (issue 0196's class).
    test -f packages/api/nros-c/tests/run/cdr_borrow_le_slice.c || { \
        echo "ERROR: cdr_borrow_le_slice.c is MISSING -- this check passes on absence." >&2; exit 1; }
    mkdir -p tmp
    # profile-literal-ok: unprofiled: the archive is from the plain `cargo build`
    # above, so `target/debug/` IS its derived output dir.
    nros_c_lib="$gen/debug/libnros_c.a"
    cc -std=c11 -Wall -Wextra \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/run/cdr_borrow_le_slice.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/cdr_borrow_le_slice
    ./tmp/cdr_borrow_le_slice
    # issue 3023 -- two nodes of one C component get two instances, and a
    # third past `RCLC_C_COMPONENT_MAX_INSTANCES` is refused, never shared.
    # The program defines the three runtime calls the macro reaches (the node
    # bind and the two logging entry points), so the archive is linked only for
    # what the placed config header anchors.
    echo "  - RCLC_C_COMPONENT: one instance per node, refusal past the cap (issue 3023)"
    test -f packages/api/nros-c/tests/run/component_instances.c || { \
        echo "ERROR: component_instances.c is MISSING -- this check passes on absence." >&2; exit 1; }
    cc -std=c11 -Wall -Wextra -Werror \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/run/component_instances.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/component_instances
    ./tmp/component_instances
    # issue 3025 -- the cap is DERIVED from the per-build header's count, and a
    # stated cap below that count is a compile error. Preprocessed with the
    # header's includes stripped, so the count can be set per case; both
    # directions are asserted, since a refusal that never fires passes too.
    echo "  - RCLC_C_COMPONENT_MAX_INSTANCES: derived from the count, refused below it (issue 3025)"
    grep -v '^[[:space:]]*#[[:space:]]*include' packages/api/nros-c/include/rclc/component.h \
        > tmp/component_floor.h
    derived="$(cc -E -dM -x c -DRCLC_DERIVED_C_COMPONENT_INSTANCES=3 tmp/component_floor.h \
        | sed -n 's/^#define RCLC_C_COMPONENT_MAX_INSTANCES //p')"
    [ "$derived" = "RCLC_DERIVED_C_COMPONENT_INSTANCES" ] || { \
        echo "ERROR: with a derived count of 3 the cap reads '$derived', not the count" >&2; exit 1; }
    builtin="$(cc -E -dM -x c -DRCLC_DERIVED_C_COMPONENT_INSTANCES=0 tmp/component_floor.h \
        | sed -n 's/^#define RCLC_C_COMPONENT_MAX_INSTANCES //p')"
    [ "$builtin" = "2" ] || { \
        echo "ERROR: with no derived count the cap reads '$builtin', not the builtin 2" >&2; exit 1; }
    if cc -E -x c -DRCLC_DERIVED_C_COMPONENT_INSTANCES=3 -DRCLC_C_COMPONENT_MAX_INSTANCES=2 \
        tmp/component_floor.h -o /dev/null 2>tmp/component_floor.err; then
        echo "ERROR: a stated cap of 2 against a derived count of 3 compiled" >&2; exit 1
    fi
    source scripts/lib/grep-q.sh
    nros_grep_q 'stated below' tmp/component_floor.err; case $? in
        0) ;;
        1) echo "ERROR: the below-count refusal fired for another reason:" >&2
           cat tmp/component_floor.err >&2; exit 1 ;;
        *) echo "ERROR: could not read tmp/component_floor.err" >&2; exit 1 ;;
    esac
    cc -E -x c -DRCLC_DERIVED_C_COMPONENT_INSTANCES=3 -DRCLC_C_COMPONENT_MAX_INSTANCES=4 \
        tmp/component_floor.h -o /dev/null
    echo "    derived 3 -> cap 3; none -> 2; stated 2 < 3 refused; stated 4 >= 3 accepted"

# Check C code: formatting + nros-c umbrella header syntax. COMPILES nros-c
# (→ nros-macros → nros-build → nros-cli-core → the ros-launch-manifest submodule;
# issue 0083) to emit the OPAQUE_U64S macro header, so it needs sources/CLI
# submodule → build tier (check-build), NOT the source-free push lane.
# The build and the first link are `c-link-smoke` (issue 2685), which runs first.
[private]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0083")]
c: c-fmt c-link-smoke
    #!/usr/bin/env bash
    set -e
    source scripts/build/cargo.sh
    # issue 0726 / 1077 — `nros_grep_q` for the assertions further down: a bare
    # `grep -q` cannot tell a tool error from a non-match, and a pipeline into an
    # early-exiting matcher can report a match as a miss under load.
    source scripts/lib/grep-q.sh
    # issue 1354 — this lane's own Cargo target dir, so its generated config
    # header cannot be written by another lane's feature set.
    #
    # `target/nros-c-generated/` is a build-script BYPRODUCT with no feature in
    # its path, so the LAST cargo build of `nros-c` owns it. Under `just ci
    # gate` the build tier runs at -P48, so "last" is a race: this lane compiled
    # a TU against its own header and then linked against an archive another
    # gate had just re-probed, and the config-variant interlock caught it as an
    # undefined `nros_cpp_config_variant_*` symbol. The 40-byte executor
    # difference between the two was CORRECT — different features, different
    # layout — which is why the answer is a private dir and not one lane
    # yielding to the other. (Issue 1824 deleted that shared header path; the
    # private dir still keeps the ARCHIVE this lane links its own.)
    #
    # `nros_scoped_target_dir`'s doc warns it is for dirs with no consumer
    # reading a fixed relative path. That is honoured: every `-I` below is
    # derived from this same variable, so no fixed path escapes this recipe.
    # issue 2641 -- the `trace-callbacks` shape the trace-marker probe links;
    # derived BEFORE the export below (issue 1354: a call after it compounds).
    tr_dir="$(nros_scoped_target_dir check-c-trace)"
    # phase-579 W4 -- the `device-acceptance` shape the acceptance probe links;
    # derived BEFORE the export below, for the same reason.
    da_dir="$(nros_scoped_target_dir check-c-device-acceptance)"
    gen="$(nros_scoped_target_dir check-c)"
    export CARGO_TARGET_DIR="$gen"
    # issue 1852 — the per-build header dirs, ASKED (`nros locate artifact`),
    # never joined by hand: the names live in `nros_build_paths::artifact`.
    # Issue 1824 — under the dir THIS lane's cargo builds PLACE them in
    # (`nros_cargo_placed`), from each build's own `$OUT_DIR`. The two builds
    # below place into ONE dir on purpose: the C++ build re-places nros-c's
    # header from its own unit graph, which is the one its archive links.
    placed="$gen/placed"
    cgen="$(nros_locate_artifact c-include --placed-dir "$placed")"
    cppgen="$(nros_locate_artifact cpp-include --placed-dir "$placed")"
    echo "Checking C code (build + syntax)..."
    echo "  - syntax (nros-c umbrella header)"
    # The per-variant `<rclc/detail/nros_config_generated.h>` (defining the
    # OPAQUE_U64S macros referenced by `<rclc/detail/nros_generated.h>`) is
    # emitted by `nros-c`'s build.rs into its `$OUT_DIR` and placed into $placed
    # by `c-link-smoke`'s build, which ran first (this recipe's dependency);
    # without it the source-tree stub fires its `#error`.
    # Variant dir FIRST so its `nros_config_generated.h` (with the
    # real OPAQUE_U64S macros) wins over the source-tree stub.
    cc -fsyntax-only \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -include packages/api/nros-c/include/rclc/rclc.h \
        -x c /dev/null
    mkdir -p tmp
    # profile-literal-ok: unprofiled: the archive is from `c-link-smoke`'s plain
    # `cargo build` into this same dir, so `target/debug/` IS its output dir.
    nros_c_lib="$gen/debug/libnros_c.a"
    echo "  - issue 2641: rclc_trace_marker reaches the installed sink; an executor id is refused"
    # Run twice. WITH `trace-callbacks` (its own archive shape, in its own
    # target dir): the capturing sink gets exactly the in-range events. Against
    # the SHIPPED archive (`-DNROS_TEST_TRACE_OFF`): nothing reaches the sink
    # and the range check still refuses. `test -f` first (issue 0196's class).
    test -f packages/api/nros-c/tests/run/trace_marker.c || { \
        echo "ERROR: trace_marker.c is MISSING -- this check passes on absence." >&2; exit 1; }
    CARGO_TARGET_DIR="$tr_dir" \
        nros_cargo_placed "$tr_dir/placed" nros-c -- build -p nros-c --no-default-features \
        --features "{{C_API_SHIPPED_FEATURES}},trace-callbacks" --quiet
    # profile-literal-ok: unprofiled: a plain `cargo build`, so `<dir>/debug/` IS
    # its derived output dir.
    tr_lib="$tr_dir/debug/libnros_c.a"
    cc -std=c11 -Wall -Wextra -Werror -Wmissing-prototypes \
        -I"$(nros_locate_artifact c-include --placed-dir "$tr_dir/placed")" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/run/trace_marker.c \
        "$tr_lib" -lpthread -ldl -lm \
        -o tmp/trace_marker
    ./tmp/trace_marker
    cc -std=c11 -Wall -Wextra -Werror -Wmissing-prototypes -DNROS_TEST_TRACE_OFF \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/run/trace_marker.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/trace_marker_off
    ./tmp/trace_marker_off
    echo "  - issue 1531: the C surface forwards the BAKED RMW rung, and only when baked"
    # Three properties, with a NEGATIVE CONTROL, because "it compiles" is what
    # the pre-fix tree also did. `<rclc/detail/baked_rmw.h>` rewrites the two nameless
    # `rclc_support_init` spellings to `rclc_support_init_rmw(... NROS_ENTRY_RMW)`
    # when an entry baked one; the runtime half (does the selector reach the
    # backend) is measured on a two-backend image and cannot be a compile check.
    #
    # `test -f` first: a missing TU must not read as a pass (issue 0196's class).
    test -f packages/api/nros-c/tests/compile/baked_rmw_rung.c || { \
        echo "ERROR: baked_rmw_rung.c is MISSING -- this check passes on absence." >&2; exit 1; }
    for _bake in '-DNROS_ENTRY_RMW="cyclonedds"' ''; do \
        cc -fsyntax-only -std=c11 -Wall -Wextra -Wmissing-prototypes $_bake \
            -I"$cgen" \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            packages/api/nros-c/tests/compile/baked_rmw_rung.c \
        || { echo "ERROR: baked_rmw_rung.c must compile with the bake ($_bake) and without." >&2; \
             exit 1; }; \
    done
    # The forward itself, read off the preprocessor rather than assumed. WITH a
    # bake the nameless calls must gain the selector; WITHOUT
    # one it must NOT, because an image with no bake resolves namelessly exactly
    # as it always has and a macro that fired anyway would pass a nonexistent
    # token.
    _pp() { cc -E -std=c11 "$@" -I"$cgen" \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            packages/api/nros-c/tests/compile/baked_rmw_rung.c; }
    # Keyed on the STATEMENT the probe writes (`rc = rclc_support_init(...)`),
    # not on a whole-line match: the expansion spans several lines, so a
    # single-line grep for the selector reports a failure that is about the grep.
    #
    # CAPTURED first, then matched with a here-string, and through `nros_grep_q`:
    # `cmd | grep -q` under `set -o pipefail` can report a MATCH as a miss when
    # the early-exiting matcher SIGPIPEs the writer (issue 1077), and bare
    # `grep -q` cannot tell a tool error from a non-match (issue 0726). Both
    # failures are load-only, which is the direction that teaches people to
    # re-run a gate rather than believe it.
    _pp_baked="$(_pp '-DNROS_ENTRY_RMW="cyclonedds"')"
    _pp_bare="$(_pp)"
    # Joined, so the `[^;]*` window can span the expansion's own line breaks
    # while still being bounded to ONE statement — otherwise it would reach the
    # explicit-selector probe below, which passes a literal "cyclonedds" of its own.
    _pp_baked_joined="$(printf '%s' "$_pp_baked" | tr '\n' ' ')"
    _rung_assert() { \
        local _what="$1" _pat="$2" _txt="$3" _want="$4" _rc=0; \
        nros_grep_q "$_pat" <<<"$_txt" || _rc=$?; \
        case "$_rc" in \
            0) [ "$_want" = match ] || { echo "ERROR: $_what" >&2; exit 1; } ;; \
            1) [ "$_want" = miss ] || { echo "ERROR: $_what" >&2; exit 1; } ;; \
            *) echo "ERROR: grep failed (rc=$_rc) matching $_pat -- a tool failure, not a finding." >&2; \
               exit 1 ;; \
        esac; \
    }
    # phase-492 W1.b — two nameless spellings: rclc's `rclc_support_init(&s,
    # argc, argv, &allocator)` forwards to the seam that carries the selector,
    # and the (locator, domain) form to `rclc_support_init_rmw`.
    _rung_assert \
        "with NROS_ENTRY_RMW baked, rclc_support_init must forward to nros_c_support_init_baked -- the C surface is back to issue 1531." \
        'rc = nros_c_support_init_baked[^;]*"cyclonedds"' "$_pp_baked_joined" match
    _rung_assert \
        "with NROS_ENTRY_RMW baked, rclc_support_init_with_locator must forward to rclc_support_init_rmw -- issue 1531." \
        'rc_locator = rclc_support_init_rmw' "$_pp_baked" match
    _rung_assert \
        "the forward fired but did not carry NROS_ENTRY_RMW's value." \
        'rc_locator = rclc_support_init_rmw[^;]*"cyclonedds"' "$_pp_baked_joined" match
    # Negative control: with NO bake the nameless spelling must SURVIVE. An image
    # with no bake resolves namelessly exactly as it always has, and a macro that
    # fired anyway would pass a token that does not exist.
    # phase-499 W2 — rclc's form ALWAYS forwards now, because the baked
    # locator and domain are macros in the caller's TU that the Rust init
    # cannot see (bare-metal C dialled the backend default without this). With
    # no RMW bake the selector is NULL — nameless resolution, as before.
    _pp_bare_joined="$(printf '%s' "$_pp_bare" | tr '\n' ' ')"
    _rung_assert \
        "with NO RMW bake, rclc_support_init must forward a NULL selector (phase-499 W2)." \
        'rc = nros_c_support_init_baked[^;]*(const char\*)0' "$_pp_bare_joined" match
    _pp_loc_joined="$(_pp '-DNROS_ENTRY_LOCATOR="tcp/192.0.2.7:7447"' | tr '\n' ' ')"
    _rung_assert \
        "a baked NROS_ENTRY_LOCATOR must reach rclc_support_init's seam (phase-499 W2)." \
        'rc = nros_c_support_init_baked[^;]*"tcp/192.0.2.7:7447"' "$_pp_loc_joined" match
    _rung_assert \
        "with NO bake, rclc_support_init_with_locator must stay nameless (issue 1531)." \
        'rc_locator = rclc_support_init_with_locator(' "$_pp_bare" match
    echo "  - phase-430 W1: a C timer created on a ROS clock FOLLOWS that clock"
    # The second COMPILE+LINK+RUN TU, and for the same reason as the first: the
    # defect is a behaviour, not a signature. `rcl_timer_init` (then `rclc_timer_init_on_clock`) could
    # accept an `rcl_clock_t *`, store it, and schedule the timer on the wall
    # anyway — that compiles, links, and reads as a ROS-time timer, which is
    # RFC-0089's "compiles and differs". So the probe stops the simulated clock
    # and asserts the ROS-time timer goes quiet while the wall timer beside it
    # does not. Measured against the mutation it exists to catch (registering
    # through `register_timer` instead of `register_timer_on_clock`): 200 ROS
    # activations with /clock stopped, where 0 is correct.
    #
    # It links the same `libnros_c.a` built above plus a stub RMW backend, so it
    # needs no router, no agent and no network — an executor needs a session and
    # a session needs a registered backend, and that is the whole reason the
    # stub exists. `test -f` first on both: a missing TU must not read as a pass
    # (issue 0196's class).
    for _tu in timer_clock_source stub_rmw_backend; do \
        test -f "packages/api/nros-c/tests/run/$_tu.c" || { \
            echo "ERROR: $_tu.c is MISSING -- this check passes on absence." >&2; exit 1; }; \
    done
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/run/timer_clock_source.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/timer_clock_source
    ./tmp/timer_clock_source
    echo "  - GitHub #7731: a C timer keeps the file and line of its init call"
    # Compile+link+run for the same reason as the probes beside it: a macro
    # that stages nothing, or an init that drops the stage, compiles and links
    # all the same. Init alone fills the handle, so no backend is linked.
    test -f packages/api/nros-c/tests/run/timer_call_site.c || { \
        echo "ERROR: timer_call_site.c is MISSING -- this check passes on absence." >&2; exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/run/timer_call_site.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/timer_call_site
    ./tmp/timer_call_site
    echo "  - phase-417 W4.d: two C nodes log under DISTINCT names, with independent levels"
    # The THIRD compile+link+run TU, same reason again: every shape of this
    # defect compiles. Three of four logger accessors used to resolve through a
    # lookup-only `get_logger` that answers the catch-all for any unregistered
    # name, so every node in an image logged under `nros` and no record said
    # which one wrote it (phase-427 W5). Two handles and one handle have the
    # same TYPE, so no header check can tell them apart -- only a run can, and
    # only through an installed sink, because a `set_level`/`get_level` pair
    # over one shared cell agrees with itself while dropping the wrong records.
    #
    # It also pins the SHARED HELPER: `rclc_log_get_logger(name)` must return
    # the handle `rclc_node_get_logger` produced, so a future C-side named
    # logger surface cannot grow a second table beside `resolve_logger`
    # (RFC-0019). Same stub backend and same archive as the timer probe above.
    # `test -f` first -- a missing TU must not read as a pass (issue 0196).
    test -f packages/api/nros-c/tests/run/named_logger_levels.c || { \
        echo "ERROR: named_logger_levels.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/named_logger_levels.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/named_logger_levels
    ./tmp/named_logger_levels
    echo "  - a compact C call site places its entry and sends each argument as a value"
    # Another compile+link+run TU, because a walker that takes one `long` off
    # the va_list as an `int` compiles and links: only the frame it sends can
    # say. The TU states the compact format itself (this archive is a text
    # build; the call site and its walker are what is under test) and decodes
    # the record it captures. -no-pie: the frame's index is the entry's
    # address in 32 bits, which the TU reads back to check the entry.
    test -f packages/api/nros-c/tests/run/compact_log_walk.c || { \
        echo "ERROR: compact_log_walk.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE -no-pie \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/compact_log_walk.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/compact_log_walk
    ./tmp/compact_log_walk
    echo "  - phase-417 W4.e: a node-created C guard condition is REGISTERED, and a"
    echo "    cross-thread trigger reaches the executor"
    # The FOURTH compile+link+run TU, same reason as the three above: the shape
    # this replaced compiled and ran and did nothing. `nros_guard_condition_init`
    # + `_set_callback` left the object INERT — nothing reached the executor's
    # arena until a third call, `nros_executor_add_guard_condition`, which the
    # one in-tree C example never made — and every step answered RCL_RET_OK. So
    # a header check cannot tell the working shape from the broken one; only a
    # run can, and only by asserting registration (`handle_id != SIZE_MAX`), the
    # dispatch thread, the bound context, and the WAKE against a negative
    # control (an identical spin with nothing pending, which the stub backend
    # sleeps out). Same stub backend and same archive as the probes above.
    # `test -f` first — a missing TU must not read as a pass (issue 0196).
    test -f packages/api/nros-c/tests/run/node_guard_condition.c || { \
        echo "ERROR: node_guard_condition.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/node_guard_condition.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/node_guard_condition
    ./tmp/node_guard_condition
    echo "  - phase-579 W3a: a device completion signalled from a signal handler wakes the spin, at its bound priority"
    # The C device extension hook (<nros/device_hook.h>): registration, a
    # completion from a POSIX signal handler (the host's interrupt context)
    # waking a parked spin against an idle-spin control, and the device's
    # critical continuation running before a best-effort guard that was ready
    # first. `test -f` first -- a missing TU must not read as a pass.
    test -f packages/api/nros-c/tests/run/executor_device_hook.c || { \
        echo "ERROR: executor_device_hook.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/executor_device_hook.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/executor_device_hook
    ./tmp/executor_device_hook
    echo "  - phase-579 W4: the C device API drives a C worker and a C source through the Rust device logic"
    # <nros/device.h>: a worker opened once (a second open, another ABI version
    # and a table without take refused), a stage's result carrying the output
    # and both capture times, busy and port refusals, and a source draining
    # every ready item on one completion. `test -f` first -- a missing TU must
    # not read as a pass.
    test -f packages/api/nros-c/tests/run/device_stage_source.c || { \
        echo "ERROR: device_stage_source.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/device_stage_source.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/device_stage_source
    ./tmp/device_stage_source
    echo "  - phase-579 W4: the acceptance matrix's cross legs -- a C adapter driven by a Rust node, a Rust adapter by a C node"
    # Its own archive shape (`device-acceptance`, test-only: the Rust adapter
    # and the Rust node), in its own target dir, as the trace probe's above.
    test -f packages/api/nros-c/tests/run/device_acceptance.c || { \
        echo "ERROR: device_acceptance.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    CARGO_TARGET_DIR="$da_dir" \
        nros_cargo_placed "$da_dir/placed" nros-c -- build -p nros-c --no-default-features \
        --features "{{C_API_SHIPPED_FEATURES}},device-acceptance" --quiet
    # profile-literal-ok: unprofiled: a plain `cargo build`, so `<dir>/debug/` IS
    # its derived output dir.
    da_lib="$da_dir/debug/libnros_c.a"
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$(nros_locate_artifact c-include --placed-dir "$da_dir/placed")" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/device_acceptance.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$da_lib" -lpthread -ldl -lm \
        -o tmp/device_acceptance
    ./tmp/device_acceptance
    echo "  - the slot API and the device slot view against a SIZED pool (2 small, 1 large)"
    # The archive above has the default pool of 0 slots, so a claim can only
    # refuse there (device_stage_source.c pins that). This is a second build of
    # nros-c, in its own scoped target dir so it cannot replace that archive,
    # with NROS_SLOT_SMALL_COUNT=2 and NROS_SLOT_LARGE_COUNT=1: the only C
    # program in any lane linked against claimable slots. `test -f` first.
    test -f packages/api/nros-c/tests/run/slot_pool_sized.c || { \
        echo "ERROR: slot_pool_sized.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    # Scoped off the checkout, not off the exported check-c dir.
    slots_gen="$(CARGO_TARGET_DIR= nros_scoped_target_dir check-c-slots)"
    slots_placed="$slots_gen/placed"
    CARGO_TARGET_DIR="$slots_gen" NROS_SLOT_SMALL_COUNT=2 NROS_SLOT_LARGE_COUNT=1 \
        nros_cargo_placed "$slots_placed" nros-c -- build -p nros-c --no-default-features \
        --features "{{C_API_SHIPPED_FEATURES}}" --quiet
    slots_cgen="$(nros_locate_artifact c-include --placed-dir "$slots_placed")"
    # profile-literal-ok: unprofiled: the archive is from the plain `cargo build`
    # above, so `target/debug/` IS its derived output dir.
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE -pthread \
        -I"$slots_cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/slot_pool_sized.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$slots_gen/debug/libnros_c.a" -lpthread -ldl -lm \
        -o tmp/slot_pool_sized
    ./tmp/slot_pool_sized
    echo "  - issue 1385: a C executor INSTALLS the backend wake callback and HANDS IT BACK"
    # The FIFTH compile+link+run TU, and the first whose subject is a POINTER
    # the backend holds rather than a value a header states. Both halves of
    # issue 1385 are invisible to every static check: `rclc_executor_init`
    # installing nothing compiles, and `Executor::drop` not clearing what it
    # installed compiles — the second only becomes a use-after-free once the
    # first is fixed, which is why the fix landed in that order and why this
    # probe asserts the backend's own slot in BOTH directions
    # (`nros_stub_rmw_wake_cb_installed`) before it measures anything.
    #
    # The timing half carries a LOWER bound as well as an upper one: a
    # `spin_once` that never waited cuts every budget short and would pass an
    # upper-bound-only probe while doing none of the waiting. Same stub backend
    # and same archive as the probes above. `test -f` first — a missing TU must
    # not read as a pass (issue 0196).
    test -f packages/api/nros-c/tests/run/executor_backend_wake.c || {         echo "ERROR: executor_backend_wake.c is MISSING -- this check passes on absence." >&2;         exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE         -I"$cgen"         -Ipackages/api/nros-c/include         -Ipackages/core/nros-rmw-abi/include         -Ipackages/platform/nros-platform-api/include         -Ipackages/api/nros-c/tests/run         packages/api/nros-c/tests/run/executor_backend_wake.c         packages/api/nros-c/tests/run/stub_rmw_backend.c         "$nros_c_lib" -lpthread -ldl -lm         -o tmp/executor_backend_wake
    ./tmp/executor_backend_wake
    echo "  - issue 1384: an executor-bound node creates its EAGER entities from EITHER slot"
    # The FIFTH compile+link+run TU, same reason as the four above: the defect
    # is a behaviour every shape of which compiles. `is_multi_session()` read
    # `node_id != 0 && executor != NULL`, and the FIRST node an executor builds
    # takes slot 0 — so a correctly bound single-node C image (the commonest
    # shape in the tree) routed through the LEGACY arm, whose `support` pointer
    # `rclc_executor_node_init` sets to NULL on purpose. Every eager entity
    # create then answered RCL_RET_NOT_INIT without ever reaching the backend,
    # and the header, the prototypes and every compile check are identical
    # either way.
    #
    # It needs the stub backend for the same reason the guard-condition probe
    # does — an executor needs a session — and it needs TWO nodes, because the
    # assertion is a COMPARISON: the stub refuses every `create_*`, so "correct"
    # here is "reached the backend and got its refusal", which is exactly what
    # the second node (slot 1) always did and the primary node did not.
    # `test -f` first — a missing TU must not read as a pass (issue 0196).
    test -f packages/api/nros-c/tests/run/executor_bound_node.c || { \
        echo "ERROR: executor_bound_node.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/executor_bound_node.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/executor_bound_node
    ./tmp/executor_bound_node
    echo "  - issue 1405: an executor-registered entity lands on its NODE's session, from slot 0 too"
    # The sibling of 1384 one decision over: nine registration sites decoded
    # the node's slot as `node_id != 0`, so the PRIMARY node registered as a
    # legacy node — on session 0, even when its options named another backend
    # and the node lived on an extra session. Every call returned RCL_RET_OK.
    # The stub is registered under two names to get two sessions, and reports
    # which session each `create_*` was handed. The legacy half is the negative
    # control: a slot-0 node with no executor record must keep the executor's
    # own identity. `test -f` first (issue 0196).
    test -f packages/api/nros-c/tests/run/executor_primary_node_session.c || { \
        echo "ERROR: executor_primary_node_session.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/executor_primary_node_session.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/executor_primary_node_session
    ./tmp/executor_primary_node_session
    echo "  - issue 1609: a C action server/client is REMOVED from its executor, and a"
    echo "    create/remove loop runs past the handle table and the arena"
    # Compile+link+run, same reason as every probe above: `fini` returning
    # RCL_RET_OK while the arena entry stays registered (context = the C
    # struct, the action still on the graph, `handle_count` still raised) IS the
    # defect, and it compiles. 200 add/remove/fini cycles per kind, with the
    # arena's used bytes pinned at the first cycle (reuse, not mere headroom),
    # the backend's live-entity count back to baseline after every remove (the
    # action left the graph), and (phase-573 W5b) `fini` alone releasing the
    # entry on the same loop, server and client both. The stub runs
    # in ACCEPT mode here so its creates succeed and are counted.
    # `test -f` first -- a missing TU must not read as a pass (issue 0196).
    test -f packages/api/nros-c/tests/run/action_remove_cycles.c || { \
        echo "ERROR: action_remove_cycles.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/action_remove_cycles.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/action_remove_cycles
    ./tmp/action_remove_cycles
    # issue 2027 -- a staged action FEEDBACK frame reaches a C client as its
    # payload and goal id: `rclc_action_client_poll` hands the callback
    # `[header][fields]` (issue 2014 fixed it handing the bare fields, with no
    # runtime test), and the L1 polling client returns the whole frame with
    # the fields at RCLC_ACTION_FEEDBACK_PAYLOAD_OFFSET. Same stub + archive.
    test -f packages/api/nros-c/tests/run/action_feedback_decode.c || { \
        echo "ERROR: action_feedback_decode.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    echo "  - issue 2027: a staged feedback frame decodes on both C polling paths"
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/action_feedback_decode.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/action_feedback_decode
    ./tmp/action_feedback_decode
    # issue 2030 -- the C callback tier TAKES cancel replies: six
    # `rclc_action_cancel_goal` (past the sub-client's four request slots),
    # each answered, through `rclc_executor_spin_some` and through
    # `rclc_action_client_poll`, every send accepted and every reply handed to
    # the new cancel-response callback. Same stub + archive.
    test -f packages/api/nros-c/tests/run/action_cancel_replies.c || { \
        echo "ERROR: action_cancel_replies.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    echo "  - issue 2030: more than four C cancels, each reply taken"
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/action_cancel_replies.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/action_cancel_replies
    ./tmp/action_cancel_replies
    echo "  - issue 1631: a C subscription/timer/service/client is REMOVED from its"
    echo "    executor, and a create/remove loop of each runs past the arena twice"
    # The other four kinds, in 1609's shape: arena used pinned at cycle 0 over
    # enough cycles to claim the arena twice, live entities back to baseline,
    # a second remove NOT_FOUND, a remove on another executor NOT_FOUND, and
    # (phase-573 W5b) the same loop with fini ALONE releasing every entry, per
    # kind. That an executor can run out at all is the raw+info control.
    test -f packages/api/nros-c/tests/run/entity_remove_cycles.c || { \
        echo "ERROR: entity_remove_cycles.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/entity_remove_cycles.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/entity_remove_cycles
    ./tmp/entity_remove_cycles
    echo "  - phase-515 C6: rcl_*_get_options answers what each of the six entity"
    echo "    kinds was initialised with (zero without options, NULL when unusable)"
    test -f packages/api/nros-c/tests/run/entity_get_options.c || { \
        echo "ERROR: entity_get_options.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/entity_get_options.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/entity_get_options
    ./tmp/entity_get_options
    echo "  - issue 1376: a subscription's slot is sized from its type's bound, through"
    echo "    every rclc entry point that takes an rcl_subscription_t"
    # One bounded and one unbounded registration per entry point, arena delta
    # compared: before the fix the raw/info/group deltas were EQUAL, because
    # those entry points passed a hint of 0. `test -f` first (issue 0196).
    test -f packages/api/nros-c/tests/run/subscription_rx_bound.c || { \
        echo "ERROR: subscription_rx_bound.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/subscription_rx_bound.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/subscription_rx_bound
    ./tmp/subscription_rx_bound
    echo "  - issue 1940: a per-entity wake callback reaches the backend's"
    echo "    set_on_new_*_callback slot, and a backend without one is reported"
    test -f packages/api/nros-c/tests/run/entity_wake_callback.c || { \
        echo "ERROR: entity_wake_callback.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/entity_wake_callback.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/entity_wake_callback
    ./tmp/entity_wake_callback
    echo "  - issue 2009: C clients match a reply to its request by sequence number;"
    echo "    a stray or timed-out call's late reply is dropped, not delivered; the polled"
    echo "    action client names each reply's goal (issue 2011)"
    test -f packages/api/nros-c/tests/run/client_seq_correlation.c || { \
        echo "ERROR: client_seq_correlation.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/client_seq_correlation.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/client_seq_correlation
    ./tmp/client_seq_correlation
    echo "  - issue 1993: the five Tier-1 status-event setters register through the"
    echo "    slot table with their deadline, fire the user callback, refuse without"
    echo "    backend support, and a late fire after fini is a no-op"
    test -f packages/api/nros-c/tests/run/status_event_setters.c || { \
        echo "ERROR: status_event_setters.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/status_event_setters.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/status_event_setters
    ./tmp/status_event_setters
    echo "  - issue 2060: a pushed subscription with a status callback is asked every"
    echo "    pass, so an event about nothing arriving is delivered; one without is not"
    test -f packages/api/nros-c/tests/run/subscription_status_poll.c || { \
        echo "ERROR: subscription_status_poll.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/subscription_status_poll.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/subscription_status_poll
    ./tmp/subscription_status_poll
    # phase-515 C8 -- rcl's rcl_service_server_is_available, every return
    # path, against the stub's availability knob.
    echo "  - phase-515 C8: rcl_service_server_is_available (runtime)"
    test -f packages/api/nros-c/tests/run/service_server_is_available.c || { \
        echo "ERROR: service_server_is_available.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/service_server_is_available.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/service_server_is_available
    ./tmp/service_server_is_available
    echo "  - issue 2081: rclc_executor_add_service_raw_with_request_id hands the"
    echo "    callback the request's id from the backend's take_request_with_info slot"
    test -f packages/api/nros-c/tests/run/service_request_id.c || { \
        echo "ERROR: service_request_id.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/service_request_id.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/service_request_id
    ./tmp/service_request_id
    echo "  - issue 2712: rclc_executor_add_subscription_with_message_info hands the"
    echo "    callback the message's metadata from the backend's take_with_info slot"
    test -f packages/api/nros-c/tests/run/subscription_message_info.c || { \
        echo "ERROR: subscription_message_info.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/subscription_message_info.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/subscription_message_info
    ./tmp/subscription_message_info
    echo "  - rclc_node_get_rmw_implementation_identifier reads the backend's"
    echo "    get_implementation_identifier slot, per session, NULL slot = registered name"
    test -f packages/api/nros-c/tests/run/rmw_implementation_identifier.c || { \
        echo "ERROR: rmw_implementation_identifier.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/rmw_implementation_identifier.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/rmw_implementation_identifier
    ./tmp/rmw_implementation_identifier
    # phase-515 C3 -- rclc's typed service/client registrations deserialise
    # through the entity's descriptor into the caller's own messages.
    echo "  - phase-515 C3: rclc_executor_add_service[_with_request_id|_with_context]"
    echo "    and rclc_executor_add_client dispatch typed messages"
    test -f packages/api/nros-c/tests/run/typed_service_client.c || { \
        echo "ERROR: typed_service_client.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/typed_service_client.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/typed_service_client
    ./tmp/typed_service_client
    # phase-515 C5 -- rcl's error state: a refused argument records its name,
    # file and line, read back with rcl_get_error_string().
    echo "  - phase-515 C5: rcl_get_error_string / rcl_get_error_state / rcl_reset_error"
    test -f packages/api/nros-c/tests/run/rcl_error_state.c || { \
        echo "ERROR: rcl_error_state.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/rcl_error_state.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/rcl_error_state
    ./tmp/rcl_error_state
    # phase-515 C4b -- rclc's typed action server: goals into the caller's
    # SendGoal_Request array, feedback and results out of its envelopes.
    echo "  - phase-515 C4b: rclc_executor_add_action_server / rclc_action_send_result /"
    echo "    rclc_action_publish_feedback over goal handles"
    test -f packages/api/nros-c/tests/run/rclc_action_server.c || { \
        echo "ERROR: rclc_action_server.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/rclc_action_server.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/rclc_action_server
    ./tmp/rclc_action_server
    # phase-515 C2 -- rclc's context-less rclc_executor_add_subscription: a
    # staged sample reaches its own callback once, deserialised into the
    # caller's msg, through the arena entry's context slot.
    echo "  - phase-515 C2: rclc_executor_add_subscription (context-less) delivers"
    test -f packages/api/nros-c/tests/run/context_less_subscription.c || { \
        echo "ERROR: context_less_subscription.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/context_less_subscription.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/context_less_subscription
    ./tmp/context_less_subscription
    echo "  - phase-573 W5d: a sized subscription registration refuses an undersized msg"
    # rclc's forms take `msg` with no size; the sized forms check it against the
    # descriptor's `message_size` before registering. Undersized refused by both,
    # exact registered and delivered, a descriptor with no size refuses nothing.
    test -f packages/api/nros-c/tests/run/sized_subscription.c || { \
        echo "ERROR: sized_subscription.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        packages/api/nros-c/tests/run/sized_subscription.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/sized_subscription
    ./tmp/sized_subscription
    echo "  - entry seam links from C alone + the strong override wins (phase-432 W3.1)"
    # `nros_board_network_wait()` is the board hook the three RTOS
    # `run_sched_tasks.c` call `extern`. Its weak default used to live in
    # `<rclcpp/detail/main.hpp>`, so it reached an image only through the generated
    # `.cpp` entry: a pure C entry compiled and then failed at LINK. This is a
    # LINK probe because that is the only stage where the bug is visible —
    # `-fsyntax-only` is green either way, and so is `check-weak-symbols`,
    # which checks WHERE the attribute lives and not whether C can reach it.
    # No archive, no C++ header: the seam must resolve from the C headers a C
    # entry already includes. `test -f` first — a missing TU must not read as a
    # pass (issue 0196's class).
    for _tu in entry_seam_c_linkage entry_seam_c_override; do \
        test -f "packages/api/nros-c/tests/run/$_tu.c" || { \
            echo "ERROR: $_tu.c is MISSING -- this check passes on absence." >&2; exit 1; }; \
    done
    mkdir -p tmp
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes \
        -Ipackages/api/nros-c/include \
        packages/api/nros-c/tests/run/entry_seam_c_linkage.c \
        -o tmp/entry_seam_c_linkage
    ./tmp/entry_seam_c_linkage
    # The override is the reason the hook is weak; nothing else in tree
    # exercises it, so a regression would surface only in an out-of-tree image.
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes \
        -Ipackages/api/nros-c/include \
        packages/api/nros-c/tests/run/entry_seam_c_linkage.c \
        packages/api/nros-c/tests/run/entry_seam_c_override.c \
        -o tmp/entry_seam_c_override
    ./tmp/entry_seam_c_override > tmp/entry_seam_c_override.log
    # `nros_grep_q`, not `grep -q`: grep exits 1 for "no match" and >=2 for a
    # tool ERROR, and a bare `grep -q … || finding` reports the second as the
    # first (issue 0726). Here that would claim the override stopped working.
    # shellcheck source=scripts/lib/grep-q.sh
    source scripts/lib/grep-q.sh
    # `&& _rc=0 || _rc=$?`, not a bare call followed by `case $?`: this recipe
    # runs under `set -e`, which exits on the non-zero BEFORE the case is
    # reached, so the branch's diagnostic never prints and the lane fails
    # naming nothing. (`nros_grep_q` still `exit 2`s past this on a tool
    # failure — `||` cannot catch an exit.)
    nros_grep_q 'STRONG-OVERRIDE-RAN' tmp/entry_seam_c_override.log && _rc=0 || _rc=$?
    if [ "$_rc" -ne 0 ]; then \
        echo "ERROR: the strong nros_board_network_wait override did NOT win over" >&2; \
        echo "       the weak default in <rclc/detail/main.h>. A board can no longer take" >&2; \
        echo "       the hook. See tmp/entry_seam_c_override.log" >&2; \
        exit 1; \
    fi
    echo "  - VOID entry shim hands nros_app_main's status to the board (issue 1752)"
    # `NROS_APP_MAIN_REGISTER_VOID()` used to DISCARD the status, so a
    # host-process board (threadx-linux, freertos-posix) ended a failed app
    # with exit 0. A LINK+RUN probe, for the same reason as the seam above: the
    # hand-off is a weak default the board overrides, and only a link shows
    # which one won. The app half is built as C AND as C++ (the C++ examples
    # expand the same macro under `extern "C"`); the board half with a strong
    # recorder must see every status, and the weak-only link must still link.
    # Against the pre-fix header the board probe fails on its first case with
    # "the shim never called nros_app_main_returned" — measured.
    for _tu in app_main_status_app app_main_status_board app_main_status_weak; do \
        test -f "packages/api/nros-c/tests/run/$_tu.c" || { \
            echo "ERROR: $_tu.c is MISSING -- this check passes on absence." >&2; exit 1; }; \
    done
    cc -std=c11 -Wall -Wextra -Werror -Ipackages/api/nros-c/include \
        -c packages/api/nros-c/tests/run/app_main_status_app.c -o tmp/app_main_status_app_c.o
    c++ -std=c++17 -Wall -Wextra -Werror -Ipackages/api/nros-c/include -x c++ \
        -c packages/api/nros-c/tests/run/app_main_status_app.c -o tmp/app_main_status_app_cpp.o
    cc -std=c11 -Wall -Wextra -Werror -Wmissing-prototypes \
        -c packages/api/nros-c/tests/run/app_main_status_board.c -o tmp/app_main_status_board.o
    cc -std=c11 -Wall -Wextra -Werror -Wmissing-prototypes \
        -c packages/api/nros-c/tests/run/app_main_status_weak.c -o tmp/app_main_status_weak.o
    for _lang in c cpp; do \
        c++ tmp/app_main_status_app_$_lang.o tmp/app_main_status_board.o \
            -o tmp/app_main_status_board_$_lang; \
        ./tmp/app_main_status_board_$_lang; \
        c++ tmp/app_main_status_app_$_lang.o tmp/app_main_status_weak.o \
            -o tmp/app_main_status_weak_$_lang; \
        ./tmp/app_main_status_weak_$_lang; \
    done
    echo "  - executor verb spelling + deprecated aliases (issue 0338)"
    # The entity-registration family is `nros_executor_add_*` (rclc's spelling);
    # the old `register_*` names survive one release as macro aliases. The probe
    # takes function POINTERS, so an alias naming a symbol that does not exist
    # fails here rather than at some consumer's link step.
    cc -fsyntax-only -std=c11 \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/executor_verb_aliases.c
    echo "  - graph query entry points are DECLARED, not just defined (phase-381 W4)"
    # The first version of these five was macro-generated. It compiled, this
    # lane passed, and cbindgen emitted nothing for them — cbindgen does not
    # expand macros, so four of five had no header declaration and were
    # uncallable from C while the Rust side stayed green. The probe takes
    # function POINTERS, so a missing declaration is a build failure here.
    cc -fsyntax-only -std=c11 \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/graph_query_entry_points.c
    echo "  - matched / incompatible-type setters are DECLARED (issue 1972)"
    test -f packages/api/nros-c/tests/compile/matched_events_entry_points.c || { \
        echo "ERROR: matched_events_entry_points.c is MISSING -- issue 1972 is unpinned." >&2; \
        exit 1; \
    }
    cc -fsyntax-only -std=c11 \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/matched_events_entry_points.c
    echo "  - a message's serialization format matches the linked backend (RFC-0088 D5)"
    # phase-421 W6 — every generated C message header carries a
    # `_Static_assert` comparing its format id against the image's. The positive
    # TU proves the assertion is reachable and does not fire on a matching pair;
    # the probe below proves it fires on a mismatched one.
    cc -fsyntax-only -std=c11 \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/serialization_format.c
    # Expected-failure, and asserted-present first for the same reason the
    # parameter probe below is: a missing file is also a non-zero cc, and reads
    # as a pass.
    test -f packages/api/nros-c/tests/compile/serialization_format_mismatch_probe.c || { \
        echo "ERROR: serialization_format_mismatch_probe.c is MISSING -- the expected-failure" >&2; \
        echo "       check below would PASS on a missing file." >&2; \
        exit 1; \
    }
    if cc -fsyntax-only -std=c11 \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/serialization_format_mismatch_probe.c 2>/dev/null; then \
        echo "ERROR: a message declaring a format the linked backend does not speak compiled clean." >&2; \
        echo "       NROS_ASSERT_MESSAGE_FORMAT is not reaching callers, so a uORB-encoded" >&2; \
        echo "       message would publish through a CDR backend with no diagnostic." >&2; \
        exit 1; \
    fi
    echo "  - <rclc_parameter/rclc_parameter.h> refuses an image without param_services (issue 0865)"
    # The shipped feature set above carries no `param-services`, so this
    # archive's config header says `NROS_HAS_PARAM_SERVICES 0` and the header
    # must stop the build NAMING the capability -- not compile, and leave the
    # caller to meet `undefined reference` in `ld`. Both halves asserted: a
    # failure for some other reason (a missing include) would also be a
    # non-zero exit, and would prove nothing.
    if _p_out="$(printf '#include <rclc_parameter/rclc_parameter.h>\n' | cc -fsyntax-only -std=c11 \
        -I"$cgen" -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include -x c - 2>&1)"; then \
        echo "ERROR: <rclc_parameter/rclc_parameter.h> compiled in an image without param_services." >&2; \
        exit 1; \
    fi
    nros_grep_q "needs the param_services capability" <<<"$_p_out" || { \
        echo "ERROR: the param_services refusal did not name the capability:" >&2; \
        printf '%s\n' "$_p_out" >&2; exit 1; }
    echo "  - service-reply / receive-verb / action-count entry points"
    # phase-417 stage 6 step B RETIRED every NROS_DEPRECATED_MSG forwarder in
    # <nros/*.h>, so the four TUs below no longer have an old half to pin and
    # the five expected-failure deprecation probes that asserted the attribute
    # reached callers are DELETED with them. Deleting rather than keeping was
    # the only honest option: an expected-failure compile cannot tell "the
    # deprecation fired" from "the identifier does not exist", so each probe
    # would have gone on passing while asserting nothing.
    #
    # What survives is the half that was never about deprecation: every live
    # entry point, pinned by SIGNATURE. Function POINTERS again, so a
    # declaration whose argument list drifts from the Rust definition cbindgen
    # emitted fails here rather than at a consumer's call site.
    #
    # `test -f` first on every one: a syntax-only compile of a MISSING file is
    # a pass, and phase-379 W5 shipped two gates whose probes were never
    # committed (issue 0196's class).
    for probe in service_reply_entry_point \
                 receive_verb_entry_points action_goal_count_entry_point; do \
        test -f "packages/api/nros-c/tests/compile/$probe.c" || { \
            echo "ERROR: $probe.c is MISSING -- this check passes on absence." >&2; exit 1; }; \
        cc -fsyntax-only -std=c11 \
            -I"$cgen" \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            "packages/api/nros-c/tests/compile/$probe.c" || exit 1; \
    done

    # phase-417 stage 5 — the typed C surface a ported rclc file reaches, plus
    # the rcl spelling layer. `test -f` first on every one: a syntax-only
    # compile of a MISSING file is a pass, and this campaign has already shipped
    # one probe that never ran (issue 0196's class).
    #
    # `preset_constructors` (W5.d) carries its own
    # `#pragma GCC diagnostic error "-Wincompatible-pointer-types"`, because the
    # one preset it pins that has BEHAVIOUR is an argument SWAP, and C reports a
    # swapped pointer as a warning even under `-Wall -Wextra`. The pragma travels
    # with the probe rather than living in these flags: a check that only works
    # when the caller remembers a flag is one copy-paste away from decorative.
    echo "  - phase-417 stage 5: typed delivery, node/timer accessors, rcl spellings, rclc presets"
    for probe in typed_subscription_delivery node_timer_accessors rcl_compat_aliases \
                 preset_constructors upstream_include_paths; do \
        test -f "packages/api/nros-c/tests/compile/$probe.c" || { \
            echo "ERROR: $probe.c is MISSING -- this check passes on absence." >&2; exit 1; }; \
        cc -fsyntax-only -std=c11 -Wall -Wextra \
            -I"$cgen" \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            "packages/api/nros-c/tests/compile/$probe.c" || exit 1; \
    done

    # phase-492 W7/W8 — rosidl's message names and member shape, and the
    # typesupport pass-through, as a PORTED file writes them. Both TUs include
    # the committed codegen goldens of stock Humble interfaces, laid out as
    # rosidl lays them out (`expected/rosidl/std_msgs/msg/string.h`), so a pack
    # edit that changes the generated shape fails here in seconds. -Werror:
    # the manual-buffer idiom must compile UNCHANGED, warnings included. The
    # must-NOT-compile half is four `cxx-syntax-verdict` fixture rows
    # (`c_rosidl_*`, consumer `tests/c_rosidl_refusals.rs`, issue 1620's shape).
    echo "  - phase-492 W7/W8: micro-ROS manual-buffer idiom + ROSIDL_GET_MSG_TYPE_SUPPORT talker/listener"
    for probe in rosidl_manual_buffer_idiom rosidl_talker_listener; do \
        test -f "packages/api/nros-c/tests/compile/$probe.c" || { \
            echo "ERROR: $probe.c is MISSING -- this check passes on absence." >&2; exit 1; }; \
        cc -fsyntax-only -std=c11 -Wall -Wextra -Werror \
            -I"$cgen" \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            -Ipackages/cli/rosidl-codegen/tests/fixtures/fingerprint-corpus/expected/rosidl \
            "packages/api/nros-c/tests/compile/$probe.c" || exit 1; \
    done
    # Every committed C golden COMPILES, -Werror, as the tree a consumer gets:
    # the corpus's every field shape under both storage arms (`inline`,
    # `configured`) and the stock interfaces (`rosidl`). Replaces the C heap
    # compile check that phase-492 W7 retired with the C heap arm, and which no
    # lane ever ran (it was `#[ignore]`d).
    echo "  - phase-492 W7: every generated C golden compiles (-Werror)"
    _goldens=packages/cli/rosidl-codegen/tests/fixtures/fingerprint-corpus/expected
    _golden_n=0
    for _arm in inline configured rosidl; do \
        while IFS= read -r _tu; do \
            cc -fsyntax-only -std=c11 -Wall -Wextra -Werror \
                -I"$cgen" \
                -Ipackages/api/nros-c/include \
                -Ipackages/platform/nros-platform-api/include \
                -I"$_goldens/$_arm" "$_tu" || exit 1; \
            _golden_n=$((_golden_n + 1)); \
        done < <(git ls-files -- "$_goldens/$_arm/*.c"); \
    done
    [ "$_golden_n" -ge 16 ] || { echo "ERROR: compiled only $_golden_n C goldens -- the corpus" >&2; \
        echo "       lost its C arm, so this check asserts nothing." >&2; exit 1; }
    # The run half: a string past its `capacity` is refused with no byte
    # written past it, and `__init_in` + serialize + deserialize + `rcl_publish`
    # allocate NOTHING under an interposed counting allocator (with a control
    # proving the counter is live). Links the rosidl goldens' `.c`, this lane's
    # archive and the stub backend, whose accept mode records the published
    # bytes so the probe compares them with the serialiser's.
    echo "  - phase-492 W7/W8: capacity is a limit; nothing allocates (run)"
    test -f packages/api/nros-c/tests/run/rosidl_message_no_alloc.c || { \
        echo "ERROR: rosidl_message_no_alloc.c is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -I"$_goldens/rosidl" \
        packages/api/nros-c/tests/run/rosidl_message_no_alloc.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$_goldens/rosidl/std_msgs/msg/string.c" \
        "$_goldens/rosidl/std_msgs/msg/header.c" \
        "$_goldens/rosidl/builtin_interfaces/msg/time.c" \
        "$_goldens/rosidl/sensor_msgs/msg/laser_scan.c" \
        "$nros_c_lib" -lpthread -ldl -lm \
        -o tmp/rosidl_message_no_alloc
    ./tmp/rosidl_message_no_alloc
    # phase-454 W10 — the DECLARED QoS depth, C's half.
    #
    # Same shape as the C++ pair at the bottom of `check cpp`, and for the same
    # reason: a compile-time check is the easiest kind to leave vacuous, because
    # a table that never matches, an `#if` arm never selected and a topic
    # spelled differently all look exactly like "no mismatch here".
    #
    # The table is the SAME committed artifact the C++ probes read — one
    # generated descriptor, two languages, which is the claim W10 exists to
    # make. The positive TU is compiled FIRST so a missing include path or a
    # table that matches nothing shows up there rather than as a silent pass on
    # the expected-failure below.
    echo "  - declared QoS depth: the lookups and the three cases COMPILE (c11)"
    test -f packages/api/nros-c/tests/compile/declared_qos_depth.c || { \
        echo "ERROR: declared_qos_depth.c is MISSING -- this check passes on absence." >&2; \
        exit 1; \
    }
    cc -fsyntax-only -std=c11 -Wall -Wextra \
        -Ipackages/api/nros-cpp/tests/compile/declared-qos-fixture \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/declared_qos_depth.c
    test -f packages/api/nros-c/tests/compile/declared_qos_depth_probe.c || { \
        echo "ERROR: declared_qos_depth_probe.c is MISSING -- the expected-failure check" >&2; \
        echo "       below would PASS on a missing file, which is why this asserts first." >&2; \
        exit 1; \
    }
    echo "  - declared QoS depth: a MISMATCH fails the build (c11, expected failure)"
    _dqc_out="$(cc -fsyntax-only -std=c11 -Wall -Wextra \
        -Ipackages/api/nros-cpp/tests/compile/declared-qos-fixture \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/declared_qos_depth_probe.c 2>&1)" && { \
        echo "ERROR: declared_qos_depth_probe.c COMPILED. The fixture declares" >&2; \
        echo "       /chatter at depth 1 (declared_qos.yaml) and the call site passes 10;" >&2; \
        echo "       NROS_ASSERT_DECLARED_DEPTH's _Static_assert did not fire, so the" >&2; \
        echo "       declared depth is not reaching the C compiler and nothing is checked." >&2; \
        exit 1; \
    }
    # A rejection is not enough: it must be OUR rejection, naming the topic and
    # BOTH depths. The topic can only come from the macro (a _Static_assert
    # message is a string literal); the numbers can only come from a TYPE, which
    # is why the conflicting `char[N]` declarations exist beside it.
    for _want in '\"/chatter\"' 'char[1]' 'char[10]' 'rclc_declared_depth_vs_passed_at_line_'; do \
        case "$_dqc_out" in \
            *"$_want"*) ;; \
            *) echo "ERROR: the C declared-depth diagnostic does not contain: $_want" >&2; \
               echo "       It must name the TOPIC and BOTH depths, or a reader cannot tell" >&2; \
               echo "       which subscription is wrong or which of the two numbers to fix." >&2; \
               echo "--- compiler said ---" >&2; echo "$_dqc_out" >&2; \
               exit 1 ;; \
        esac; \
    done

    # The typed SERVICE probe includes the committed golden output of the
    # service codegen pack, so a pack edit that emits uncompilable C fails here
    # in seconds rather than during a fixture build.
    test -f packages/api/nros-c/tests/compile/typed_service_handler.c || { \
        echo "ERROR: typed_service_handler.c is MISSING." >&2; exit 1; }
    cc -fsyntax-only -std=c11 -Wall -Wextra \
        -Ipackages/cli/rosidl-codegen/tests/fixtures/fingerprint-corpus/expected/configured \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/typed_service_handler.c
    # ...and its NEGATIVE control must FAIL. Unlike the subscription's `void *`
    # msg slot, the service seam is typed on both sides -- the handler FUNCTION
    # and the handler BLOCK are generated types -- so a mismatch should already
    # be ill-typed. That is a claim, and this is what measures it. A service has
    # two payloads travelling in opposite directions, so the mistake it invites
    # is the two SWAPPED, which rclc's own
    # `void (*)(const void *, void *, void *)` could not diagnose at all.
    # -Werror because C reports both as warnings even under -Wall -Wextra.
    echo "  - phase-417 W5.e: the typed service seam REFUSES swapped payloads"
    test -f packages/api/nros-c/tests/compile/typed_service_storage_mismatch_probe.c || { \
        echo "ERROR: typed_service_storage_mismatch_probe.c is MISSING -- an" >&2; \
        echo "       expected-failure check passes on a missing file." >&2; exit 1; }
    if cc -fsyntax-only -std=c11 -Wall -Wextra -Werror \
        -Ipackages/cli/rosidl-codegen/tests/fixtures/fingerprint-corpus/expected/configured \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/typed_service_storage_mismatch_probe.c \
        2>tmp/typed-service-storage-mismatch.log; then \
        echo "ERROR: typed_service_storage_mismatch_probe.c COMPILED. The generated" >&2; \
        echo "       service seam is taking its handler or its storage block through" >&2; \
        echo "       an untyped pointer, so a request would be decoded into response" >&2; \
        echo "       storage with nothing to say so. See packs/c/service.h.jinja." >&2; exit 1; \
    fi
    # phase-417 stage 6 — the rename+reorder guards. Both carry their pragma
    # INSIDE the TU, so the wiring needs no flags; both are expected-FAILURE.
    #
    # The reorder one matters most and its guard is measured, not assumed:
    # WITHOUT `#pragma GCC diagnostic error "-Wincompatible-pointer-types"` the
    # same file compiles at rc=0, because C diagnoses an incompatible pointer
    # ARGUMENT as a warning even under -Wall -Wextra. That is why a C reorder
    # ships with a RENAME beside it (RFC-0089): a stale call must fail on the
    # identifier, which C does diagnose fatally.
    for probe in rcl_node_init_reorder_probe; do \
        f="packages/api/nros-c/tests/compile/$probe.c"; \
        test -f "$f" || { echo "ERROR: $f is MISSING -- an expected-failure check" >&2; \
                          echo "       passes on a missing file." >&2; exit 1; }; \
        if cc -fsyntax-only -std=c11 -Wall -Wextra \
            -I"$cgen" \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            "$f" 2>"tmp/rename-$probe.log"; then \
            echo "ERROR: $f COMPILED. The stage-6 guard for '$probe' is not firing;" >&2; \
            echo "       a stale call now binds silently. See RFC-0089." >&2; exit 1; \
        fi; \
    done

    # ...and the rcl collision guard must FIRE. nano-ros and the real rcl define
    # the same RCL_RET_* with DIFFERENT values, so a TU holding both compiles
    # and silently takes whichever won the include race.
    test -f packages/api/nros-c/tests/compile/rcl_compat_collision_probe.c || { \
        echo "ERROR: rcl_compat_collision_probe.c is MISSING -- the expected-failure" >&2; \
        echo "       check below would PASS on a missing file." >&2; exit 1; }
    if cc -fsyntax-only -std=c11 \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/rcl_compat_collision_probe.c 2>/dev/null; then \
        echo "ERROR: rcl_compat_collision_probe.c compiled clean. <rclc/detail/rcl_compat.h>'s" >&2; \
        echo "       guard against the real <rcl/types.h> is gone; a TU with both now" >&2; \
        echo "       silently takes one of two DIFFERENT numberings." >&2; exit 1; \
    fi
    echo "  - cross-include (nros_cpp_ffi.h + component.h in one TU)"
    # Issue 0160 — the C prototypes and struct typedefs component.h re-declares
    # must stay compatible with cbindgen's canonical nros_cpp_ffi.h (the
    # phase-273 callback_group arity drift class). Including BOTH headers in
    # one TU (ffi.h first, so component.h's hand mirrors are guarded out) makes
    # the compiler the drift gate: any divergence is a "conflicting types"
    # error. Field-level struct-mirror parity is the buildless
    # ffi-struct-mirrors gate (push lane).
    # issue 0400 follow-up — this build GENERATES the headers the checks below
    # compile against, so its failure must not be swallowed. It used to run
    # `--quiet 2>/dev/null || true`, which turned "the generator never ran" into
    # "your C headers are broken": every `*_OPAQUE_U64S` came back undeclared
    # from a `cc` line that says nothing about cargo. Diagnosing that cost four
    # wrong hypotheses; the build's own error names the cause in one line.
    nros_cargo_placed "$placed" nros-cpp nros-c -- build -p nros-cpp --no-default-features --features "{{C_API_SHIPPED_FEATURES}}" --quiet
    cc -fsyntax-only \
        -I"$cgen" \
        -I"$cppgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/api/nros-cpp/include \
        -include packages/api/nros-cpp/include/rclcpp/detail/nros_cpp_ffi.h \
        -include packages/api/nros-c/include/rclc/component.h \
        -x c /dev/null
    # Issue 1535's negative control (a short `NROS_C_PUBLISHER_STORAGE_SIZE`
    # must not compile) is retired with the buffer: phase-492 W4 moved C
    # components to the C API, whose `rcl_publisher_t` is a typed object, so
    # there is no caller-sized byte buffer left to under-size.
    echo "  - rmw ABI layout static-asserts (issue 0238/0239)"
    # The RMW C headers and their Rust `#[repr(C)]` mirrors are hand-kept
    # in lockstep. `abi_layout_check.c` is a `_Static_assert`-only TU that
    # pins the C-side widths (event-kind int-size, qos size, handle
    # alignment, vtable pointer-slot count); the Rust half is the
    # `abi_layout` const-assert block in nros-rmw-cffi/src/lib.rs. Either
    # side drifting fails exactly one guard. `-fsyntax-only` still
    # evaluates static asserts.
    cc -fsyntax-only \
        -Ipackages/core/nros-rmw-abi/include \
        packages/rmw/cffi/tests/c_stubs/abi_layout_check.c
    echo "  - rclc's parameter server over the executor's store (phase-491 / RFC-0105)"
    # COMPILE+LINK+RUN, and it has to be: the contract is a BEHAVIOUR. A callback
    # that fired on `rclc_add_parameter`, a local set that obeyed read-only, a
    # second node sharing the first node's table, a server accepting a node bound
    # to no executor -- each compiles and links, and only a run says it differs
    # from rclc.
    #
    # It needs a SECOND feature shape: `C_API_SHIPPED_FEATURES` does not carry
    # `param-services`, so the archive every step above links has none of these
    # symbols at all.
    #
    # It carries `sim-time` too: the stock node interfaces bring it with the
    # parameter services, and the runtime's seeded `use_sim_time` is a name on
    # every such node that rclc's `max_params` must not be charged for -- a
    # shape without it never meets that placeholder.
    #
    # That second shape gets its OWN target dir: `<dir>/debug/libnros_c.a` is
    # whichever shape last LINKED there, so sharing the shipped shape's dir
    # would link this TU against that archive. Its header is placed from THIS
    # build's `$OUT_DIR` (issue 1824), so header and archive are one build.
    # (Until 1824 the header came from a flat `$CARGO_TARGET_DIR/nros-c-generated/`
    # copy, which was also why this used `CARGO_TARGET_DIR` and not
    # `--target-dir`; the archive path below still reads it.)
    #
    # `NROS_PARAMS_MAX_CONSTRAINTS_BYTES=256` because the descriptor's
    # `additional_constraints` capacity DEFAULTS TO 0, and stating it here is
    # the only in-tree exercise of the knob's own ladder.
    #
    # No router and no network: the TU links the shared STUB backend, switched
    # to accept entities so the six parameter services can be created. `test -f`
    # first -- a missing TU must not read as a pass (issue 0196's class).
    for _tu in rclc_parameter_server stub_rmw_backend; do \
        test -f "packages/api/nros-c/tests/run/$_tu.c" || { \
            echo "ERROR: $_tu.c is MISSING -- this check passes on absence." >&2; exit 1; }; \
    done
    # profile-literal-ok: unprofiled: a plain `cargo build`, so `<dir>/debug/` IS
    # its derived output dir, and the mirrored header beside it is from this
    # same build.
    param_dir="$PWD/target/nros-c-param-services"
    NROS_PARAMS_MAX_CONSTRAINTS_BYTES=256 CARGO_TARGET_DIR="$param_dir" \
        nros_cargo_placed "$param_dir/placed" nros-c -- build -p nros-c --no-default-features \
        --features "{{C_API_SHIPPED_FEATURES}},param-services,sim-time" --quiet
    mkdir -p tmp
    cc -std=c11 -Wall -Wextra -D_GNU_SOURCE \
        -I"$(nros_locate_artifact c-include --placed-dir "$param_dir/placed")" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/run/rclc_parameter_server.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$param_dir/debug/libnros_c.a" -lpthread -ldl -lm \
        -o tmp/rclc_parameter_server
    ./tmp/rclc_parameter_server
    # rclc's DEFAULT server in a store smaller than rclc's default quota of 4:
    # the build sizes the store from what the image declares, so a node with
    # one parameter lives in a store of two. A third shape, its own target dir
    # for the same reason as the one above.
    test -f packages/api/nros-c/tests/run/rclc_parameter_default_quota.c || { \
        echo "ERROR: rclc_parameter_default_quota.c is MISSING -- this check passes on absence." >&2; exit 1; }
    # profile-literal-ok: unprofiled, as above.
    quota_dir="$PWD/target/nros-c-param-quota"
    NROS_PARAMS_MAX_PARAMETERS=2 CARGO_TARGET_DIR="$quota_dir" \
        nros_cargo_placed "$quota_dir/placed" nros-c -- build -p nros-c --no-default-features \
        --features "{{C_API_SHIPPED_FEATURES}},param-services,sim-time" --quiet
    cc -std=c11 -Wall -Wextra -D_GNU_SOURCE \
        -I"$(nros_locate_artifact c-include --placed-dir "$quota_dir/placed")" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/run/rclc_parameter_default_quota.c \
        packages/api/nros-c/tests/run/stub_rmw_backend.c \
        "$quota_dir/debug/libnros_c.a" -lpthread -ldl -lm \
        -o tmp/rclc_parameter_default_quota
    ./tmp/rclc_parameter_default_quota
    echo "All C checks passed!"

# issue 0379 — clippy gate for the CLI sub-workspace. No lane ran clippy on
# packages/cli, so ~107 warnings accreted unnoticed. Mirrors cli-tests
# (separate workspace, its own Cargo.toml/lock). Two deliberate deviations from
# a bare `--workspace` clippy:
#   * `--exclude ros-launch-manifest-{model,sched,types}` — these are vendored
#     submodule crates under third-party/, pulled in as path-dep members; their
#     lints are upstream's, out of scope here.
#   * `--locked` sits BEFORE `--`: after `--` it would reach clippy-driver
#     ("Unrecognized option: 'locked'", issue 0384).
[private]
[metadata("tier", "verb", "called by `check-cli-fmt`'s body, not run standalone")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0379")]
cli-clippy:
    #!/usr/bin/env bash
    set -e
    # Issue 2660 -- pin PYO3_PYTHON (scripts/build/pyo3-python.sh): unset, pyo3
    # makes PATH a rebuild trigger and any PATH change rebuilds every pyo3 crate.
    # shellcheck source=scripts/build/pyo3-python.sh
    source scripts/build/pyo3-python.sh
    nros_pin_pyo3_python
    cargo clippy --manifest-path packages/cli/Cargo.toml --workspace --all-targets \
        --exclude ros-launch-manifest-model \
        --exclude ros-launch-manifest-sched \
        --exclude ros-launch-manifest-types \
        --locked -- -D warnings
    echo "CLI clippy passed!"

# GitHub #6682 -- the CLI on an arm64 Linux host. Every other gate compiles the
# CLI for x86_64 only, so a type that follows the host's C ABI could merge
# broken for arm64: `c_char` is `i8` on x86_64 Linux and `u8` on aarch64, and
# a `cast_signed()` into `ifreq::ifr_name` took `just setup-cli`, and with it
# every gate, down on the aarch64 gate host. A `cargo check` for
# `aarch64-unknown-linux-gnu` sees it from an x86 host: the target's rust-std
# is in the pinned toolchain, and clang stands in as its C compiler for the
# few `cc` build scripts (psm, stacker). The gnu target, not musl: an arm64
# host here runs glibc, and musl's `ioctl` takes a `c_int` request where
# glibc's takes a `c_ulong`, which would fail code that is right for the
# hosts the CLI runs on. `colcon-nano-ros` is out: it links a Python, and
# pyo3 cannot configure a cross build without the target's interpreter.
# Measured on host 118: 28 s cold (rust-std download included), 13 s warm.
[private]
[metadata("tier", "verb", "called by `check-test-targets`'s body, not run standalone")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#6682")]
[metadata("guideline", "none", "a compile check of one workspace for one more target; no guideline names cross-host ABI checks")]
cli-aarch64:
    #!/usr/bin/env bash
    set -euo pipefail
    CC_aarch64_unknown_linux_gnu=clang \
    CFLAGS_aarch64_unknown_linux_gnu=--target=aarch64-linux-gnu \
    cargo check --quiet --manifest-path packages/cli/Cargo.toml --workspace \
        --target aarch64-unknown-linux-gnu \
        --exclude colcon-nano-ros \
        --exclude ros-launch-manifest-model \
        --exclude ros-launch-manifest-sched \
        --exclude ros-launch-manifest-types \
        --locked
    echo "CLI checks for aarch64-unknown-linux-gnu."

# Issue 0363 — a stale in-tree `nros` used to surface at `check-dep-chain`,
# minutes in, as nine failed cells whose printed cause was a cargo resolution
# error. Same predicate (it CALLS `nros_cli_bin`), better position. Buildless.
#
# Issue 0466 — that position is the head of `check-build`, NOT of `check-fast`.
# `check-dep-chain`, the gate this exists to front-run, is a build-tier gate; no
# fast-tier gate execs the CLI at all. Sitting in the fast tier it contradicted
# that tier's whole contract ("needs neither the nros CLI nor any provisioned
# source"): every buildless gate became unreachable on a tree whose CLI was
# merely out of date — which ANY pull, rebase or stash makes it, since the stamp
# covers CLI sources. Measured: `just check fast` failed in 0.77s having checked
# nothing. Four source-level reds sat on main behind exactly this.
#
# phase-395 W12 — `check-dep-chain` has since MOVED OUT of `check-build` to
# post-submit (158 s measured, an 8-cell board×rmw matrix that no single pull
# request changes), so this no longer front-runs it and must not be read as
# doing so. It stays at the head of `check-build` on its own merits: a stale CLI
# breaks codegen for every gate below it, and failing in 0.1 s with the real
# cause beats failing minutes in with a cargo resolution error. The post-submit
# lane runs this same predicate before its own dep-chain step.
[private]
[group('needs:cli')]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0363")]
cli-fresh:
    @bash scripts/check-cli-fresh.sh

# A second `cargo build` of the CLI, with nothing changed, compiles nothing.
# `cargo-nano-ros/build.rs` watched `packages/` as a DIRECTORY; cargo walks it
# recursively and `packages/cli/target/` is inside it, so every build re-ran
# for 61 s while `setup-cli` (which asks `source-stamp` first and runs no
# cargo) hid it. The gate checks the OUTCOME, so any other way to make a no-op
# build rebuild is caught too. Needs the CLI built, so it is a step of
# `ci gate`, right after `cli-fresh`.
[private]
[group('needs:cli')]
[metadata("tier", "post-build", "needs the CLI BUILT: a step of `ci gate`, right after `cli-fresh`, which is where a built CLI is guaranteed")]
[metadata("topic", "compile-lanes")]
cli-noop-build:
    @bash scripts/check/check-cli-noop-build.sh

# issue 1487 — the sibling of `cli-fresh`, and the asymmetry it closes.
#
# `nros` and `nros-launch-resolve` are built by SEPARATE recipes from
# overlapping inputs: both compile the `play_launch` submodule, so a pin move
# stales BOTH, and only one of them was guarded on this lane. A stale resolver
# then surfaced eleven minutes in, inside `check-template-copy-out`, as issue
# 0409's sync refusal — correct, load-bearing, and unable to name the recipe
# that fixes it. `check-tier-preconditions` knew, but only WARNS, and `ci gate`
# does not run it. Buildless; SKIPs when no resolver has been built yet.
[metadata("tier", "post-build", "needs the resolver BUILT: a step of `ci gate`, and gate.yml runs it right after `just setup-launch-resolve` on every event that builds it (issue 1739)")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-1487")]
launch-resolve-fresh:
    @bash scripts/check-launch-resolve-fresh.sh

# Issue 2660 -- a PATH change does not rebuild pyo3. Unset, PYO3_PYTHON makes
# pyo3-build-config register PATH as a rebuild trigger, so a consumer that put
# `nros` on PATH rebuilt the resolver (~30 s on CI) on every call. Builds
# pyo3-ffi from the resolver's lock in a scratch target: unpinned, a prepended
# PATH entry must dirty it (the control); pinned by scripts/build/pyo3-python.sh,
# it must stay Fresh. A cold pyo3-build-config compile: ~40 s at load 140.
[group('needs:submodules')]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-2660")]
pyo3-path-stable:
    @bash scripts/check-pyo3-path-stable.sh

# issue 1552 — the rosidl-codegen parity tests need a ROS 2 install. They used
# to `return` (a PASS over nothing) on a host without one; they are `#[ignore]`d
# now, so the plain run REPORTS them ignored, and this recipe runs them with
# `--ignored` wherever a ROS 2 install is found — the same rule as
# `parity_helpers::ros_share_root` ($ROS_DISTRO, else exactly one /opt/ros/<d>/share).
# Where none is, the ledger says so (`nros_check_unverified`, phase-472 F2).
#
# phase-559 — `cpu:4` and `--test-threads` are ONE number: the recipe reads
# its own attribute back (`check-gate-lists.py --weight cli-tests`, issue 2683),
# so it is written only in `cpu:4`. The
# gate harness gave this recipe one slot of its `--test-threads` (nproc), and
# libtest then ran nproc tests at once: `configure_verb`'s 22 tests each run a
# real `nros configure` with nested probe cargo builds, so the gate peaked at 18
# runnable against its weight of 1. On a loaded host the lane reached ~100
# runnable, and this gate hit the harness's 2400 s kill (3 gates on host 139 and
# one on 243, 2026-11-15). Measured on an idle 20-core host, the test run is
# 530 s at nproc threads, 523 s at 4 and 596 s at 2, about 1.5 CPUs on average:
# its tests mostly wait on the shared probe build dirs, so 4 is the knee. The
# weight now reserves what the run uses, and the cap keeps the run inside it.
# The compile half draws from the lane's token pool, independent of both
# (phase-489 W13).
[private]
[metadata("tier", "build")]
[group('needs:ros2')]
[group('needs:colcon')]
[group('needs:submodules')]
[group('cpu:4')]
[metadata("cpu-basis", "knee", "idle 20-core host: test run 530 s at nproc threads, 523 s at 4, 596 s at 2 (issue 2683)")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-1552")]
cli-tests:
    #!/usr/bin/env bash
    set -e
    # Issue 2660 -- pin PYO3_PYTHON (scripts/build/pyo3-python.sh): unset, pyo3
    # makes PATH a rebuild trigger and any PATH change rebuilds every pyo3 crate.
    # shellcheck source=scripts/build/pyo3-python.sh
    source scripts/build/pyo3-python.sh
    nros_pin_pyo3_python
    # Issue 2683 -- the declared weight above, read back rather than restated.
    if ! threads="$(python3 scripts/check/check-gate-lists.py --weight cli-tests)"; then
        echo "cli-tests: cannot read the recipe's declared weight" >&2
        exit 1
    fi
    # The gate runner itself, end to end against a scratch crate (~5 s): an
    # unquarantined failure is red and named, a quarantined one is demoted, a
    # build failure is red. Here because this is the merge-gating lane that
    # first depended on it.
    bash tests/gate-nextest-tests.sh
    # #5204 acceptance -- a planted start race is red in parallel, passes
    # solo, and the triage drafts the one quarantine entry the gate accepts.
    bash tests/flake-start-race-acceptance.sh
    # Issue 3149 -- the stamp's embedded-file list against the release `nros`'s
    # dep-info. The `check-cli-tests` job runs `setup-nros-cli` first (which
    # caches `nros.d` beside the binary), so it says VERIFIED there; a local
    # run without a fresh release build records NOT VERIFIED in the ledger.
    just check cli-embedded-files
    # #5204 follow-up -- under nextest with a junit, so a quarantined flake
    # (issue 3080) is demoted here too; doctests run separately, as nextest
    # runs none.
    bash scripts/test/gate-nextest.sh cli-tests-cli --manifest-path packages/cli/Cargo.toml --workspace --test-threads "$threads"
    cargo test --manifest-path packages/cli/Cargo.toml --workspace --doc --quiet
    # phase-527 W3 — the runner packages workspace (RFC-0119 D5) is a SEPARATE
    # cargo root, so the CLI run above compiles `nros-extension` as a path dep
    # but runs none of its tests. It is a host-tool root the CLI depends on,
    # which is why it rides this lane rather than one of its own; it is small
    # (one crate, serde only) and lints here too, since no clippy lane reaches
    # a root outside the main workspace.
    bash scripts/test/gate-nextest.sh cli-tests-runners --manifest-path packages/runners/Cargo.toml --workspace --test-threads "$threads"
    cargo test --manifest-path packages/runners/Cargo.toml --workspace --doc --quiet
    cargo clippy --manifest-path packages/runners/Cargo.toml --workspace --all-targets --quiet -- -D warnings
    ros_share=""
    if [ -n "${ROS_DISTRO:-}" ] && [ -d "/opt/ros/$ROS_DISTRO/share" ]; then
        ros_share="/opt/ros/$ROS_DISTRO/share"
    elif [ -d /opt/ros ]; then
        shares="$(find /opt/ros -mindepth 2 -maxdepth 2 -type d -name share 2>/dev/null)"
        [ "$(printf '%s\n' "$shares" | grep -c .)" = 1 ] && ros_share="$shares"
    fi
    if [ -n "$ros_share" ]; then
        echo "cli-tests: ROS 2 at $ros_share — running the ROS-dependent parity tests (--ignored)"
        # `--workspace` plus a filter, never `-p`: selecting one package
        # re-unifies features, so `-p` rebuilds the whole CLI dependency graph
        # in a second profile (6 min on a hosted runner for the colcon run
        # below). The same selection as the main run reuses its build.
        bash scripts/test/gate-nextest.sh cli-tests-parity --manifest-path packages/cli/Cargo.toml --workspace \
            -E 'binary_id(rosidl-codegen::parity_test) | binary_id(rosidl-codegen::comparison_test)' \
            --run-ignored only --test-threads "$threads"
    else
        source scripts/build/check-skip.sh
        nros_check_unverified cli-tests "no ROS 2 install: the rosidl-codegen parity tests stayed IGNORED (issue 1552)" || exit 1
    fi
    # phase-526 W3 -- `nros build` / `nros list` select what `colcon list`
    # selects. Needs colcon (not a ROS install: `colcon list` reads package.xml
    # alone) and the ros2_rust_examples submodule, so it is `#[ignore]`d and
    # run here where both are present; elsewhere the ledger says so.
    rre=packages/cli/testing_workspaces/ros2_rust_examples/rclrs/message_demo/package.xml
    if command -v colcon >/dev/null 2>&1 && [ -f "$rre" ]; then
        echo "cli-tests: colcon found -- running the colcon flag parity tests (--ignored)"
        bash scripts/test/gate-nextest.sh cli-tests-colcon --manifest-path packages/cli/Cargo.toml --workspace \
            -E 'binary_id(nros-cli::colcon_flag_parity)' --run-ignored only --test-threads "$threads"
    else
        source scripts/build/check-skip.sh
        nros_check_unverified cli-tests "no colcon on PATH, or ros2_rust_examples not checked out: the colcon flag parity tests stayed IGNORED (phase-526 W3)" || exit 1
    fi
    echo "CLI tests passed!"

# A COMPILE SMOKE TEST for the pull-request gate — phase-395.
#
# `check-build` compiles the workspace roughly ten times: six clippy feature
# combos, `--all-targets` with `-D warnings`, plus the C/C++/Cyclone/XRCE
# backend lanes. That is 587 s of an 878 s gate, and it is why the compile tier
# moved to the merge group.
#
# But moving it there means a plainly broken pull request is caught by the QUEUE
# rather than by its own gate, where it costs a batch slot and an ejection. This
# compiles the workspace ONCE — no lints, no feature matrix, no backends — to
# catch that class on the PR while leaving the expensive verification batched.
#
# `--all-targets` on purpose: tests and benches are where a signature change
# most often fails to propagate, and they are not built by a bare `cargo check`.
#
# It does NOT replace `check-build` and must never be confused for it: no
# clippy, so no `-D warnings`; no feature combinations, so a break that only
# appears under `--no-default-features` survives this and is caught in the
# queue. It is a smoke test, and the name says so.
[private]
[metadata("tier", "post-build", "gate.yml runs it by name on pull_request; needs a compile")]
[metadata("topic", "compile-lanes")]
compile-smoke:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    # The same exclusions `check-test-targets` uses: these crates are `no_std`
    # or build-only and cannot compile for the host — a bare `--workspace` dies
    # on `#[panic_handler] function required` and reports a defect that is not
    # one.
    cargo check --workspace --all-targets --quiet {{HOST_UNCHECKABLE}}
    # Issue 1163 — the two C-API crates in the shape they SHIP, not their
    # default. `nros-c` / `nros-cpp` are in `HOST_UNCHECKABLE` because their
    # LINK step needs a target, but a `cargo check` never links, and their
    # default feature (`panic-platform`) compiles almost none of the C surface:
    # a duplicate `#[no_mangle]` inside an `rmw-cffi` region reached main green
    # through this very smoke test, while `check-c` — the lane that compiles
    # `C_API_SHIPPED_FEATURES` — runs on schedule only. Measured 25 s warm.
    # A `check`, not a build: the header generation `check-c` needs from the
    # build stays where it is.
    cargo check -p nros-c -p nros-cpp --no-default-features --features "{{C_API_SHIPPED_FEATURES}}" --quiet
    # GitHub #7020 -- and nros-cpp in its DEFAULT shape, with no RMW. Every other
    # check here selects `rmw-cffi`, and nros-cpp is `HOST_UNCHECKABLE`, so no
    # merge-gating lane compiled it without one: an executor export that
    # exists only under nros-node's `has_rmw`, called ungated, reached main and
    # broke `ci quick`'s per-package clippy. nros-cpp ALONE: checked in one
    # command with nros-c, cargo unifies the two crates' features, an RMW
    # reaches nros-cpp's graph and the call compiles (measured: 0 errors
    # together, 1 for nros-cpp alone). nros-c's default shape is the test-target
    # build below (issue 1177).
    cargo check -p nros-cpp --all-targets --quiet
    # Issue 1260 -- and once more WITH `param-services`, the capability every
    # image that calls declare_parameter needs since phase-426 W4. Its arms in
    # the `nros` facade are `#[cfg(feature = "param-services")]`, and the only
    # lane that compiled them was `check-c`, on schedule, so phase-428 W6's
    # `#[must_use]` on `Executor::declare_parameter` landed with two callers
    # still discarding the result and every such image failed to compile.
    # Rustc's own lints DO apply to this check: `[workspace.lints.rust]
    # warnings = "deny"` reaches a plain `cargo check`, which is what lets this
    # line catch that class. Verified by reverting the fix: it fails on both
    # call sites. Measured 10 s cold, 2 s warm.
    #
    # ITS OWN TARGET DIR, and that is the whole of issue 1382. `nros-sizes-build`
    # keys its PROBE directory by (rustc, target, features) — correctly, so the
    # two shapes above probe two different executor layouts, 40 bytes apart. But
    # the header they emit was one shared path,
    # `target/nros-c-generated/rclc/detail/nros_config_generated.h`, so whichever shape
    # ran second hit `shared.rs`'s guard and aborted. Deleting the header did not
    # help: re-running only swapped which shape got there first and which lost.
    #
    # The guard is RIGHT — two feature shapes really do resolve different
    # layouts, and a C half sized from the C++ half's answer overflows its
    # `_opaque` storage silently at runtime. What was wrong is pointing two
    # shapes at one mirror. Issue 0616 settled the same rule one level up (a
    # cargo `--target-dir` serves exactly ONE workspace root); a generated-header
    # mirror serves exactly one FEATURE SHAPE, for the same reason.
    #
    # `nros_scoped_target_dir` is the one spelling for this (issue 0400 — it
    # respects `CARGO_TARGET_DIR` so a ROS distrobox redirect is not undone by a
    # relative override). The dir persists, so this is cold once and warm after.
    #
    # A required PR context that cannot converge is worse than one that fails:
    # whether it was green depended on whether cargo re-ran the second shape's
    # build script at all, which made it INTERMITTENT.
    # As CARGO_TARGET_DIR, not `--target-dir`, and that distinction is load
    # bearing. The mirror root is resolved by `nros_sizes_build::cargo_target_dir`,
    # whose FIRST branch reads this variable and whose second WALKS `$OUT_DIR`,
    # calling the component above the profile dir a target TRIPLE when its name
    # contains `-`. `nros_scoped_target_dir` yields `target-param-services`, which
    # contains `-`, so the walk would hand back that dir's PARENT and mirror the
    # header into the repo ROOT — untracked `nros-c-generated/` beside `packages/`.
    # Measured: the flag form produced exactly that. The env form never reaches
    # the heuristic. (The heuristic itself is wrong for any hyphenated target dir,
    # which the sanctioned helper always produces: issue 1383.)
    CARGO_TARGET_DIR="$(nros_scoped_target_dir param-services)" \
        cargo check -p nros-c -p nros-cpp --no-default-features --features "{{C_API_SHIPPED_FEATURES}},param-services" --quiet
    # Issue 1529 -- and nros-cpp with the parameter STORE and not the services,
    # the shape every Zephyr C++ image whose bringup declares no
    # `param_services` is now built in. The shim's store entry points gate on
    # `param-store` and `nros_cpp_register_parameter_services` alone on
    # `param-services`; no other lane compiles the first without the second.
    # Its own target dir, for issue 1382's reason above.
    CARGO_TARGET_DIR="$(nros_scoped_target_dir param-store)" \
        cargo check -p nros-cpp --no-default-features --features "{{C_API_SHIPPED_FEATURES}},param-store" --quiet
    # Issue 2115 -- and nros-cpp HEAP-FREE: no `alloc`, the parameter store
    # carved from the executor backing (`NROS_PARAMS_STORE=1`, issue 1812's
    # knob). Every nros-cpp row above has `alloc` (it is in
    # `C_API_SHIPPED_FEATURES`), so this shape compiled in no lane, and it rotted
    # on two sides at once: `nros`'s capability helpers went dead
    # (`-D warnings`), and nros-cpp itself reached `alloc`-only nros-node API
    # (`apply_ros_args_with_params`, `BandWaiter::platform`) and named a
    # `TransportError` variant that only exists with `nros-rmw/alloc`.
    # `panic-halt` because the staticlib needs a `#[panic_handler]` and
    # `panic-platform` is in the default this drops. Its own target dir
    # (issue 1382).
    CARGO_TARGET_DIR="$(nros_scoped_target_dir nros-cpp-heap-free)" NROS_PARAMS_STORE=1 \
        cargo check -p nros-cpp --no-default-features --features "panic-halt,rmw-cffi,platform-posix,param-store" --quiet
    # Issue 1468 -- and `nros-node` with each MODULE-GATING feature ALONE.
    # The workspace check above unifies features, so it builds that crate with
    # `param-services` AND `lifecycle-services` on and can never see a module
    # reaching across the gate between them. This crate's own target dir is
    # fine: a `cargo check -p nros-node` emits no generated-header mirror, so
    # issue 1382's hazard (which is `nros-sizes-build`'s, in nros-c/nros-cpp)
    # does not apply. The feature list is read out of `lib.rs`. ~12 s warm.
    bash scripts/check-feature-gated-modules.sh
    # Issue 1812 -- and `nros-node` with `param-services` and NO `alloc`: the
    # services are carved from the executor backing now, and only a build that
    # turns the heap OFF can say so. Every other build here has `alloc` on.
    # Positive row (store carved) + negative row (no store: refused by name).
    bash scripts/check-param-services-heap-free.sh
    # Issue 1177 -- and `nros-c` in the shape an EMBEDDED consumer links: no
    # `std`, no `alloc`, with `lending`. Every nros-c row above has `std` (it is
    # in `C_API_SHIPPED_FEATURES`), so before this the only lane that compiled
    # this shape was `workspace-features`, which runs in `check build` on
    # schedule. Twice a red in that lane reached `main` and was found by hand.
    # `panic-platform` is nros-c's own `default`, named because
    # `--no-default-features` drops it and the staticlib needs a
    # `#[panic_handler]`. Its own target dir: a different feature shape is a
    # different sizes-header mirror (issue 1382).
    CARGO_TARGET_DIR="$(nros_scoped_target_dir nros-c-no-alloc)" \
        cargo check -p nros-c --no-default-features --features "panic-platform,rmw-cffi,lending" --quiet
    # And nros-c's lib TEST target at its default features, the row that was red
    # at `f0f97de42` (issue 1177's second red, issue 0619's class). A
    # `--no-run` build, so nothing executes. Its own target dir for the same
    # reason.
    CARGO_TARGET_DIR="$(nros_scoped_target_dir nros-c-test-default)" \
        cargo test --no-run -p nros-c --quiet
    echo "compile smoke: workspace + all targets check clean (no lints; see check-build);"
    echo "  nros-c + nros-cpp check clean in the shipped shape ({{C_API_SHIPPED_FEATURES}}),"
    echo "  nros-cpp with no RMW (GitHub #7020),"
    echo "  with param-services (issue 1260), nros-cpp with param-store alone"
    echo "  (issue 1529), nros-cpp heap-free with a carved store (issue 2115), nros-node per module-gating"
    echo "  feature alone (issue 1468), nros-node param-services heap-free (issue 1812),"
    echo "  and nros-c with no std or alloc plus its default-feature test target (issue 1177)."

# The C++ surface on a target with NO C library: the heap-free C++ image
# (`heap-free-cpp-poc-mps2`, thumbv7m, `nros-cpp` + `nros-c` without `alloc`)
# must LINK. Its C++ reaches the printf-style C log path (`NROS_ERROR` in
# `report_component_failure`, called by a refused `declare_parameter`), so it
# needs the port's freestanding `libc-stubs`; without them `vsnprintf` is
# undefined. That broke on main with only the advisory queue L3 noticing. L3
# also runs the image's allocation gate; this one only links it.
#
# Needs the PINNED cross compiler (`arm-gcc`): the distro 10.3 is refused for
# nros-cpp's C++ (issue 2413). The `build` lane claims and provisions it for
# the FreeRTOS C++ copy-out units, so this costs no fetch there, and the
# merge queue runs it as a step of `check-template-copy-out` (gate.yml), whose
# job installs the same compiler; a `dev` worktree lists it as not run. The resolved pin goes first on PATH, so a
# distro copy also on PATH cannot answer instead.
[private]
[metadata("tier", "build")]
[group('needs:arm-gcc')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-2413")]
cpp-heap-free-image-link:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    if ! gcc="$(python3 scripts/lib/index_tool.py resolve arm-none-eabi-gcc arm-none-eabi-gcc)"; then
        echo "ERROR: the pinned arm-none-eabi-gcc is not installed (nros setup --tool arm-none-eabi-gcc)." >&2
        exit 1
    fi
    export PATH="$(dirname "$gcc"):$PATH"
    # read-a-one-line: `nros dev profile args` prints the flags on ONE line.
    read -r -a profile <<<"$(nros_cargo_profile_arg_string)"
    if ! (cd packages/testing/nros-tests/bins/heap-free-cpp-poc-mps2 \
            && env -u CARGO_TARGET_DIR cargo build "${profile[@]}" --quiet); then
        echo "ERROR: heap-free-cpp-poc-mps2 does not link -- a C or C++ symbol it reaches has no definition on a target without a C library (e.g. vsnprintf: the bin needs the port's libc-stubs)." >&2
        exit 1
    fi
    echo "OK: the heap-free C++ image links on a target with no C library"

# GitHub #7467 (RFC-0156 D10) -- magic_enum 0.9.5 from the store, reached the
# way a ported package reaches it: `find_package(magic_enum 0.9)` and
# `magic_enum::magic_enum` through nano-ros's find module, from a CMake project
# (packages/api/nros-cpp/tests/compile/magic-enum-find/). It must
#   - build and RUN the runtime test (Autoware's call sites, known answers),
#     with the host C++ compiler;
#   - REFUSE at configure time, naming the cause, for a minimal C++ library
#     (Zephyr's shim, `-nostdinc++`), where the headers cannot compile;
#   - leave no magic_enum source tracked in nano-ros.
[private]
[metadata("tier", "compile")]
[group('needs:cli')]
[group('needs:cmake')]
[group('needs:cc')]
[group('needs:sources')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#7467")]
[metadata("guideline", "none", "a find-and-build check of one ported library")]
magic-enum:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    if tracked="$(git ls-files 'magic_enum*.hpp' '*/magic_enum*.hpp')" && [ -n "$tracked" ]; then
        echo "ERROR: magic_enum sources are tracked in nano-ros; it comes from the store:" >&2
        echo "$tracked" >&2
        exit 1
    fi
    src="packages/api/nros-cpp/tests/compile/magic-enum-find"
    test -f "$src/CMakeLists.txt" || { echo "ERROR: $src/CMakeLists.txt is MISSING -- this check would pass on absence." >&2; exit 1; }
    out="$(nros_scoped_target_dir check-magic-enum)"
    rm -rf "$out/hosted" "$out/minimal"
    log="$out/configure.log"
    mkdir -p "$out"
    if ! cmake -S "$src" -B "$out/hosted" -G Ninja -DCMAKE_MODULE_PATH="$PWD/cmake/find" > "$log" 2>&1; then
        cat "$log" >&2
        echo "ERROR: find_package(magic_enum) failed with the host C++ compiler (above)." >&2
        exit 1
    fi
    cmake --build "$out/hosted" --target magic_enum_port_runtime
    "$out/hosted/magic_enum_port_runtime"
    rc=0
    cmake -S "$src" -B "$out/minimal" -G Ninja -DCMAKE_MODULE_PATH="$PWD/cmake/find" \
        "-DCMAKE_CXX_FLAGS=-nostdinc++ -isystem $PWD/zephyr/cxx-compat -fno-exceptions -fno-rtti" \
        > "$log" 2>&1 || rc=$?
    if [ "$rc" -eq 0 ]; then
        echo "ERROR: find_package(magic_enum) was found for a minimal C++ library, where its headers cannot compile." >&2
        exit 1
    fi
    source scripts/lib/grep-q.sh
    rc=0
    nros_grep_q 'magic_enum is not available for' "$log" || rc=$?
    if [ "$rc" -ne 0 ]; then
        cat "$log" >&2
        [ "$rc" -eq 1 ] || { echo "ERROR: could not read $log (grep exit $rc)." >&2; exit 1; }
        echo "ERROR: the minimal-library configure failed, but not with the find module's refusal (above)." >&2
        exit 1
    fi
    echo "OK: magic_enum 0.9.5 from the store builds and computes upstream's values, and a minimal C++ library is refused"

# GitHub #7074 (RFC-0156 D9) -- Eigen 3.4.0 (the submodule) through
# `find_package(Eigen3)` on the pinned arm-none-eabi-gcc the FreeRTOS and
# NuttX roads compile with, from a CMake project as a ported package reaches it
# (packages/api/nros-cpp/tests/compile/eigen-embedded/). For Cortex-M3, M4F and
# R5, -Werror:
#   - with nano-ros's embedded defaults the probe links neither the heap nor
#     newlib's `__assert_func` (measured: Eigen's assertions reach it, and its
#     stdio links `_malloc_r`);
#   - a target's own EIGEN_NO_DEBUG=7 reaches Eigen untouched (a static_assert
#     in the probe) with nothing redefined;
#   - `nros_eigen_defaults(<target> OFF)` leaves that target stock (its
#     assertions back: `__assert_func` linked);
#   - NROS_EIGEN_EMBEDDED_DEFAULTS=OFF (Cortex-M3) turns every default off.
# Prints each target's sizes.
[private]
[metadata("tier", "build")]
[group('needs:arm-gcc')]
[group('needs:cmake')]
[group('needs:submodules')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#7074")]
[metadata("guideline", "none", "a size and symbol check of one ported library on embedded toolchains")]
eigen-embedded:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    if ! gcc="$(python3 scripts/lib/index_tool.py resolve arm-none-eabi-gcc arm-none-eabi-gcc)"; then
        echo "ERROR: the pinned arm-none-eabi-gcc is not installed (nros setup --tool arm-none-eabi-gcc)." >&2
        exit 1
    fi
    bin="$(dirname "$gcc")"
    # GitHub #7863 -- `[source.eigen]` is store-first: the tree is located.
    _eigen="$(nros_locate_source eigen)" || _eigen=""
    test -n "$_eigen" && test -f "$_eigen/Eigen/Core" || { echo "ERROR: no Eigen source tree (nros setup --source eigen)." >&2; exit 1; }
    out="$(nros_scoped_target_dir check-eigen-embedded)"
    mkdir -p "$out"
    # `grep -c`, not `-q`: -q exits at the first match, nm takes SIGPIPE, and
    # pipefail turns a found symbol into "absent" (measured, intermittently).
    has() { [ "$("$bin/arm-none-eabi-nm" "$1" | awk '{print $NF}' | grep -cxE "$2")" -gt 0 ]; }
    build() { # <dir> <knob> <cpu flags>
        cmake -S packages/api/nros-cpp/tests/compile/eigen-embedded -B "$1" -G Ninja \
            -DCMAKE_SYSTEM_NAME=Generic -DCMAKE_CXX_COMPILER="$bin/arm-none-eabi-g++" \
            -DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY "-DCMAKE_CXX_FLAGS=$3" \
            -DNROS_EIGEN_EMBEDDED_DEFAULTS="$2" >"$1.log" 2>&1 \
            && ninja -C "$1" >>"$1.log" 2>&1 \
            || { cat "$1.log" >&2; echo "ERROR: the Eigen probe project does not build ($3, defaults $2)." >&2; exit 1; }
    }
    for target in "cortex-m3:-mcpu=cortex-m3 -mthumb" \
                  "cortex-m4f:-mcpu=cortex-m4 -mthumb -mfloat-abi=hard -mfpu=fpv4-sp-d16" \
                  "cortex-r5:-mcpu=cortex-r5 -mfloat-abi=hard -mfpu=vfpv3-d16"; do
        name="${target%%:*}"
        build "$out/$name" ON "${target#*:}"
        if has "$out/$name/probe_default.elf" '(malloc|_malloc_r|__assert_func)'; then
            echo "ERROR: Eigen on $name reaches the heap or newlib's assert with the embedded defaults:" >&2
            "$bin/arm-none-eabi-nm" "$out/$name/probe_default.elf" | grep -E ' (malloc|_malloc_r|__assert_func)$' >&2
            exit 1
        fi
        has "$out/$name/probe_override.elf" '__assert_func' || {
            echo "ERROR: on $name nros_eigen_defaults(<target> OFF) left the defaults on (no __assert_func linked)." >&2
            exit 1
        }
        if has "$out/$name/probe_own_def.elf" '__assert_func'; then
            echo "ERROR: on $name a target defining EIGEN_NO_DEBUG itself has Eigen's assertions linked." >&2
            exit 1
        fi
        sizes="$("$bin/arm-none-eabi-size" "$out/$name/probe_default.elf" | tail -1)"
        read -r text data bss _ <<<"$sizes"
        echo "  - Eigen 3.4.0 on $name: text $text, data $data, bss $bss bytes; no malloc, no __assert_func; a target's own definition and opt-out both hold"
    done
    # GitHub #7070 -- tf2_eigen compiles for a Cortex-M3 with the embedded
    # defaults, where Eigen does.
    "$bin/arm-none-eabi-g++" -std=c++17 -Os -fno-exceptions -fno-rtti -mcpu=cortex-m3 -mthumb \
        -include packages/api/nros-eigen3/config/nros_eigen_embedded_defaults.h \
        -Ipackages/api/nros-tf2/include -Ipackages/api/nros-tf2-eigen/include \
        -Ipackages/api/nros-cpp/tests/compile/tf2-msgs -isystem "$_eigen" \
        -c -o "$out/tf2_eigen_m3.o" packages/api/nros-cpp/tests/compile/tf2_eigen_port_runtime.cpp \
        || { echo "ERROR: tf2_eigen does not compile for Cortex-M3 with the embedded defaults." >&2; exit 1; }
    echo "  - tf2_eigen compiles for Cortex-M3 with the embedded defaults (GitHub #7070)"
    build "$out/defaults-off" OFF "-mcpu=cortex-m3 -mthumb"
    has "$out/defaults-off/probe_default.elf" '__assert_func' || {
        echo "ERROR: NROS_EIGEN_EMBEDDED_DEFAULTS=OFF left the defaults on (no __assert_func linked)." >&2
        exit 1
    }
    echo "OK: Eigen 3.4.0 links for Cortex-M3/M4F/R5 without the heap; a package's own definition, the per-target opt-out and the knob all hold"

# GitHub #7472 -- OSQP 0.6.2 from the store, through `find_package(osqp_vendor)`
# and `find_package(osqp)`, as autoware_osqp_interface reaches it
# (packages/api/nros-cpp/tests/compile/osqp-find/). It must
#   - build OSQP from the store and RUN the runtime test: OSQP's demo QP against
#     its known answer, `c_int` 64-bit as Humble builds it, and the stated
#     allocation behaviour (setup allocates; solve and the updates allocate
#     nothing with polishing off; polishing allocates on every solve), counted
#     through the linker's --wrap;
#   - link OSQP into a SHARED library, as Autoware builds it;
#   - build the BOARD configuration (packages/api/nros-cpp/tests/compile/
#     osqp-board/, on the host, against nano-ros's C runtime) and run it for a
#     50-step MPC horizon: `c_int` 32-bit; setup and twenty polished solves
#     with NO heap call, in the arena derived from the dimensions; the timer on
#     the platform clock, and `time_limit` stopping a solve; thirty random
#     sparsity patterns of the same dimensions fitting that arena; a measured
#     override at the printed peak working, with the configure reporting both
#     numbers; an arena a third that size failing setup, its error naming both
#     sizes; every allocation of a setup and a polished solve failing in turn,
#     under AddressSanitizer and UBSan, each failing cleanly (setup returns an
#     error, a solve finishes unpolished); a failed polish inside a time limit
#     ending within the limit; a board image stating no problem and no size,
#     refused; and an RTOS platform taking the board configuration;
#   - leave no OSQP or qdldl source tracked in nano-ros.
[private]
[metadata("tier", "compile")]
[group('needs:cli')]
[group('needs:cmake')]
[group('needs:cc')]
[group('needs:sources')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#7472")]
[metadata("guideline", "none", "a find-and-build check of one ported library")]
osqp:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    source scripts/lib/grep-q.sh
    if tracked="$(git ls-files 'osqp.h' '*/osqp.h' 'osqp.c' '*/osqp.c' 'qdldl.h' '*/qdldl.h' 'qdldl.c' '*/qdldl.c')" && [ -n "$tracked" ]; then
        echo "ERROR: OSQP sources are tracked in nano-ros; it comes from the store:" >&2
        echo "$tracked" >&2
        exit 1
    fi
    src="packages/api/nros-cpp/tests/compile/osqp-find"
    test -f "$src/CMakeLists.txt" || { echo "ERROR: $src/CMakeLists.txt is MISSING -- this check would pass on absence." >&2; exit 1; }
    out="$(nros_scoped_target_dir check-osqp)"
    rm -rf "$out/hosted" "$out/board"
    log="$out/configure.log"
    mkdir -p "$out"
    if ! cmake -S "$src" -B "$out/hosted" -G Ninja -DCMAKE_MODULE_PATH="$PWD/cmake/find" > "$log" 2>&1; then
        cat "$log" >&2
        echo "ERROR: find_package(osqp_vendor) / find_package(osqp) failed on the host (above)." >&2
        exit 1
    fi
    cmake --build "$out/hosted"
    "$out/hosted/osqp_port_runtime"
    # The board configuration, on the host: it logs through nano-ros's C
    # runtime and reads its platform clock, so the runtime is built first and
    # stands in for the image's runtime target.
    bsrc="packages/api/nros-cpp/tests/compile/osqp-board"
    test -f "$bsrc/CMakeLists.txt" || { echo "ERROR: $bsrc/CMakeLists.txt is MISSING -- this check would pass on absence." >&2; exit 1; }
    export CARGO_TARGET_DIR="$out"
    placed="$out/placed"
    cgen="$(nros_locate_artifact c-include --placed-dir "$placed")"
    cppgen="$(nros_locate_artifact cpp-include --placed-dir "$placed")"
    nros_cargo_placed "$placed" nros-cpp nros-c -- build -p nros-c -p nros-cpp --no-default-features --features "{{C_API_SHIPPED_FEATURES}}" --quiet
    # profile-literal-ok: unprofiled: the archive is from the plain `cargo build`
    # above, so `target/debug/` IS its derived output dir.
    rt="-DNROS_TEST_LIBRARIES=$out/debug/libnros_cpp.a;pthread;dl;m"
    incs="-DNROS_TEST_INCLUDE_DIRS=$cppgen;$cgen;$PWD/packages/api/nros-cpp/include;$PWD/packages/api/nros-c/include;$PWD/packages/core/nros-rmw-abi/include;$PWD/packages/platform/nros-platform-api/include"
    # A 50-step MPC horizon: n inputs, m = 2n input and rate bounds, P dense.
    n=50; m=100
    dims=(-DNROS_OSQP_N=$n -DNROS_OSQP_M=$m "-DNROS_OSQP_P_NNZ=$((n * (n + 1) / 2))" "-DNROS_OSQP_A_NNZ=$((3 * n - 1))")
    rm -rf "$out/board" "$out/board-measured" "$out/board-undersize" "$out/board-unsized" "$out/board-rtos" "$out/board-asan"
    bconf() {
        local dir="$1"; shift
        if ! cmake -S "$bsrc" -B "$out/$dir" -G Ninja -DCMAKE_MODULE_PATH="$PWD/cmake/find" "$incs" "$rt" "$@" > "$log" 2>&1; then
            cat "$log" >&2
            echo "ERROR: the board configuration's configure failed ($dir, above)." >&2
            exit 1
        fi
        cmake --build "$out/$dir" > /dev/null
    }
    bwant() {
        local want="$1" file="$2" what="$3" rc=0
        nros_grep_q "$want" "$file" || rc=$?
        if [ "$rc" -ne 0 ]; then
            cat "$file" >&2
            [ "$rc" -eq 1 ] || { echo "ERROR: could not read $file (grep exit $rc)." >&2; exit 1; }
            echo "ERROR: $what ('$want' missing, above)." >&2
            exit 1
        fi
    }
    # 1. The arena derived from the dimensions.
    bconf board "${dims[@]}"
    bwant 'sized for any problem of the stated dimensions' "$log" "the configure did not say the arena is derived"
    "$out/board/osqp_board_runtime" bound | tee "$out/board.txt"
    peak="$(sed -n 's/^bound: .* arena peak \([0-9][0-9]*\) of .*/\1/p' "$out/board.txt")"
    [ -n "$peak" ] || { echo "ERROR: the bound run printed no arena peak." >&2; exit 1; }
    # 2. A measured override at that peak: the configure prints both numbers.
    bconf board-measured "${dims[@]}" "-DNROS_OSQP_ARENA_BYTES=$peak"
    bwant 'holds only for the sparsity pattern it was measured on' "$log" "an override below the derived size was not reported with both numbers"
    "$out/board-measured/osqp_board_runtime" measured
    # 3. Too small: osqp_setup fails and the error names both sizes.
    bconf board-undersize "${dims[@]}" "-DNROS_OSQP_ARENA_BYTES=$((peak / 3))"
    "$out/board-undersize/osqp_board_runtime" undersize
    # 3b. Every allocation of a setup and a polished solve failing in turn, and a
    #     failed polish inside a time limit, under AddressSanitizer and UBSan.
    san="-fsanitize=address,undefined -fno-sanitize-recover=all -fno-omit-frame-pointer"
    bconf board-asan "${dims[@]}" "-DCMAKE_C_FLAGS=$san" "-DCMAKE_CXX_FLAGS=$san" \
        "-DCMAKE_EXE_LINKER_FLAGS=-fsanitize=address,undefined"
    ASAN_OPTIONS=detect_leaks=0 "$out/board-asan/osqp_board_runtime" sweep
    ASAN_OPTIONS=detect_leaks=0 "$out/board-asan/osqp_board_runtime" budget
    # 4. A board image that states neither is refused.
    rc=0
    cmake -S "$bsrc" -B "$out/board-unsized" -G Ninja -DCMAKE_MODULE_PATH="$PWD/cmake/find" "$incs" "$rt" > "$log" 2>&1 || rc=$?
    [ "$rc" -ne 0 ] || { echo "ERROR: a board configuration with no problem and no size configured." >&2; exit 1; }
    bwant 'NROS_OSQP_A_NNZ' "$log" "the unsized board configure failed, but not with the find module's refusal"
    # 5. An RTOS platform takes the board configuration: the hosted project,
    #    which defines no runtime target, gets that path's refusal.
    rc=0
    cmake -S "$src" -B "$out/board-rtos" -G Ninja -DCMAKE_MODULE_PATH="$PWD/cmake/find" \
        -DNROS_PLATFORM=freertos "${dims[@]}" > "$log" 2>&1 || rc=$?
    [ "$rc" -ne 0 ] || { echo "ERROR: a freertos configure with no runtime target found OSQP." >&2; exit 1; }
    bwant 'NanoRos::NanoRosCpp' "$log" "a freertos configure did not take the board configuration"
    echo "OK: OSQP 0.6.2 from the store builds, solves with the stated allocation behaviour and links into a shared library; its board configuration takes every byte from a fixed arena sized from the problem's dimensions (or a measured override), times with the platform clock, and refuses an arena that is too small, naming both sizes"

# GitHub #7477 (RFC-0159 D3) -- message_filters 4.3.20 from the store, through
# `find_package(message_filters)`, as a ported package reaches it
# (packages/api/nros-cpp/tests/compile/message-filters-find/), against nano-ros's
# own C and C++ libraries (built here, ~9 s warm). It must
#   - RUN the runtime test: approximate time pairs every message, exact time and
#     the time synchronizer only equal stamps, a disconnected callback stays
#     silent, and message_filters' rcutils warning reaches nano-ros's log at
#     WARN (read back through a log sink);
#   - pair EXACTLY what upstream pairs with nano-ros's board headers (RFC-0159
#     D4, packages/api/nros-cpp/message-filters-board/), built on the host in the
#     board configuration: one generated stream through five synchronizers in
#     both builds, outputs and warnings byte-identical, and no heap call while
#     the board build pairs;
#   - refuse, on a board image: a queue_size past NROS_MESSAGE_FILTERS_QUEUE_SIZE
#     and ExactTime's 0 (in the log, at setup), an unbounded input type, a
#     shared_ptr callback and a block past NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES
#     (compile errors), and an image stating no queue size (at configure);
#   - give a FreeRTOS image the board configuration unasked;
#   - leave no message_filters source tracked in nano-ros.
[private]
[metadata("tier", "compile")]
[group('needs:cli')]
[group('needs:cmake')]
[group('needs:cc')]
[group('needs:sources')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#7477")]
[metadata("guideline", "none", "a find-and-build check of one ported library")]
message-filters:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    source scripts/lib/grep-q.sh
    # The board headers (packages/api/nros-cpp/message-filters-board) are
    # nano-ros's own, at upstream's paths; upstream's sources stay in the store.
    if tracked="$(git ls-files 'synchronizer.h' '*/message_filters/synchronizer.h' '*/message_filters/connection.cpp' ':!packages/api/nros-cpp/message-filters-board/')" && [ -n "$tracked" ]; then
        echo "ERROR: message_filters sources are tracked in nano-ros; it comes from the store:" >&2
        echo "$tracked" >&2
        exit 1
    fi
    src="packages/api/nros-cpp/tests/compile/message-filters-find"
    test -f "$src/CMakeLists.txt" || { echo "ERROR: $src/CMakeLists.txt is MISSING -- this check would pass on absence." >&2; exit 1; }
    test -f packages/api/nros-cpp/tests/compile/message_filters_port_runtime.cpp || { echo "ERROR: message_filters_port_runtime.cpp is MISSING -- this check would pass on absence." >&2; exit 1; }
    gen="$(nros_scoped_target_dir check-message-filters)"
    export CARGO_TARGET_DIR="$gen"
    placed="$gen/placed"
    cgen="$(nros_locate_artifact c-include --placed-dir "$placed")"
    cppgen="$(nros_locate_artifact cpp-include --placed-dir "$placed")"
    nros_cargo_placed "$placed" nros-cpp nros-c -- build -p nros-c -p nros-cpp --no-default-features --features "{{C_API_SHIPPED_FEATURES}}" --quiet
    # profile-literal-ok: unprofiled: the archive is from the plain `cargo build`
    # above, so `target/debug/` IS its derived output dir.
    nros_cpp_lib="$gen/debug/libnros_cpp.a"
    incs="$cppgen;$cgen;$PWD/packages/api/nros-cpp/include;$PWD/packages/api/nros-c/include;$PWD/packages/core/nros-rmw-abi/include;$PWD/packages/platform/nros-platform-api/include"
    out="$gen/message-filters"
    rm -rf "$out/hosted"
    log="$gen/message-filters-configure.log"
    mkdir -p "$out"
    if ! cmake -S "$src" -B "$out/hosted" -G Ninja -DCMAKE_MODULE_PATH="$PWD/cmake/find" \
        "-DNROS_TEST_INCLUDE_DIRS=$incs" "-DNROS_TEST_LIBRARIES=$nros_cpp_lib;pthread;dl;m" > "$log" 2>&1; then
        cat "$log" >&2
        echo "ERROR: find_package(message_filters) failed on the host (above)." >&2
        exit 1
    fi
    cmake --build "$out/hosted"
    "$out/hosted/message_filters_port_runtime"
    # Board images (RFC-0159 D4): nano-ros's headers, measured on the host in
    # the board configuration. Same stream, same synchronizers: the pairings
    # must be byte-identical to upstream's.
    bsrc="packages/api/nros-cpp/tests/compile/message-filters-board"
    test -f "$bsrc/CMakeLists.txt" || { echo "ERROR: $bsrc/CMakeLists.txt is MISSING -- this check would pass on absence." >&2; exit 1; }
    rm -rf "$out/board" "$out/board-cap" "$out/board-unsized" "$out/board-rtos"
    if ! cmake -S "$bsrc" -B "$out/board" -G Ninja -DCMAKE_MODULE_PATH="$PWD/cmake/find" \
        -DNROS_MESSAGE_FILTERS_BOARD_CONFIGURATION=ON -DNROS_MESSAGE_FILTERS_QUEUE_SIZE=10 \
        "-DNROS_TEST_INCLUDE_DIRS=$incs" "-DNROS_TEST_LIBRARIES=$nros_cpp_lib;pthread;dl;m" > "$log" 2>&1; then
        cat "$log" >&2
        echo "ERROR: find_package(message_filters) failed in the board configuration (above)." >&2
        exit 1
    fi
    cmake --build "$out/board"
    "$out/hosted/message_filters_upstream_parity" > "$out/upstream-pairs.txt" 2> "$out/upstream-warnings.txt"
    "$out/board/message_filters_board_parity" > "$out/board-pairs.txt" 2> "$out/board-warnings.txt"
    pairs="$(grep -vc '^seed ' "$out/upstream-pairs.txt" || true)"
    if [ "${pairs:-0}" -lt 1000 ]; then
        echo "ERROR: upstream paired only ${pairs:-0} sets; the stream no longer exercises the synchronizers." >&2
        exit 1
    fi
    if ! cmp -s "$out/upstream-pairs.txt" "$out/board-pairs.txt"; then
        diff "$out/upstream-pairs.txt" "$out/board-pairs.txt" | head -40 >&2 || true
        echo "ERROR: the board synchronizers paired differently from upstream's (first differences above)." >&2
        exit 1
    fi
    # The log's timestamp is `[ 502.8396]` or `[1600630.1989]`: padded to a
    # width, so the pattern takes the spaces too.
    sed -E 's/\[ *[0-9.]+\] //' "$out/upstream-warnings.txt" > "$out/upstream-warnings.norm"
    grep -v '^board: ' "$out/board-warnings.txt" | sed -E 's/\[ *[0-9.]+\] //' > "$out/board-warnings.norm"
    if ! cmp -s "$out/upstream-warnings.norm" "$out/board-warnings.norm"; then
        diff "$out/upstream-warnings.norm" "$out/board-warnings.norm" >&2 || true
        echo "ERROR: the board synchronizers' warnings differ from upstream's (above)." >&2
        exit 1
    fi
    "$out/board/message_filters_board_parity" over-queue
    "$out/board/message_filters_board_parity" exact-zero
    # Must NOT compile: an unbounded input type, and a shared_ptr callback.
    for case in "unbounded:must have a bound" "shared_ptr_callback:takes each message as"; do
        target="message_filters_board_${case%%:*}"
        want="${case#*:}"
        rc=0
        cmake --build "$out/board" --target "$target" > "$out/$target.log" 2>&1 || rc=$?
        if [ "$rc" -eq 0 ]; then
            echo "ERROR: $target compiled; a board image must refuse it." >&2
            exit 1
        fi
        rc=0
        nros_grep_q "$want" "$out/$target.log" || rc=$?
        if [ "$rc" -ne 0 ]; then
            cat "$out/$target.log" >&2
            [ "$rc" -eq 1 ] || { echo "ERROR: could not read $out/$target.log (grep exit $rc)." >&2; exit 1; }
            echo "ERROR: $target failed to compile, but not with the board refusal ('$want' missing, above)." >&2
            exit 1
        fi
    done
    # A cap below the block: a compile error naming both numbers.
    cmake -S "$bsrc" -B "$out/board-cap" -G Ninja -DCMAKE_MODULE_PATH="$PWD/cmake/find" \
        -DNROS_MESSAGE_FILTERS_BOARD_CONFIGURATION=ON -DNROS_MESSAGE_FILTERS_QUEUE_SIZE=10 \
        -DNROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES=500 \
        "-DNROS_TEST_INCLUDE_DIRS=$incs" "-DNROS_TEST_LIBRARIES=$nros_cpp_lib;pthread;dl;m" > "$log" 2>&1
    rc=0
    cmake --build "$out/board-cap" --target message_filters_board_parity > "$out/board-cap.log" 2>&1 || rc=$?
    if [ "$rc" -eq 0 ]; then
        echo "ERROR: a synchronizer whose block is above NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES compiled." >&2
        exit 1
    fi
    rc=0
    nros_grep_q 'BlockCap<616' "$out/board-cap.log" || rc=$?
    if [ "$rc" -ne 0 ]; then
        cat "$out/board-cap.log" >&2
        [ "$rc" -eq 1 ] || { echo "ERROR: could not read $out/board-cap.log (grep exit $rc)." >&2; exit 1; }
        echo "ERROR: the cap refusal does not name the block's size (BlockCap<616, 500> missing, above)." >&2
        exit 1
    fi
    # Refused at configure: a board image that states no queue size.
    rc=0
    cmake -S "$bsrc" -B "$out/board-unsized" -G Ninja -DCMAKE_MODULE_PATH="$PWD/cmake/find" \
        -DNROS_MESSAGE_FILTERS_BOARD_CONFIGURATION=ON > "$log" 2>&1 || rc=$?
    if [ "$rc" -eq 0 ]; then
        echo "ERROR: a board image that states no NROS_MESSAGE_FILTERS_QUEUE_SIZE was configured." >&2
        exit 1
    fi
    rc=0
    nros_grep_q 'NROS_MESSAGE_FILTERS_QUEUE_SIZE' "$log" || rc=$?
    if [ "$rc" -ne 0 ]; then
        cat "$log" >&2
        [ "$rc" -eq 1 ] || { echo "ERROR: could not read $log (grep exit $rc)." >&2; exit 1; }
        echo "ERROR: the unsized board configure failed, but not naming NROS_MESSAGE_FILTERS_QUEUE_SIZE (above)." >&2
        exit 1
    fi
    # An RTOS platform takes the board configuration without being asked.
    if ! cmake -S "$src" -B "$out/board-rtos" -G Ninja -DCMAKE_MODULE_PATH="$PWD/cmake/find" \
        -DNROS_PLATFORM=freertos -DNROS_MESSAGE_FILTERS_QUEUE_SIZE=10 > "$log" 2>&1; then
        cat "$log" >&2
        echo "ERROR: find_package(message_filters) failed for a FreeRTOS image (above)." >&2
        exit 1
    fi
    rc=0
    nros_grep_q 'board configuration' "$log" || rc=$?
    if [ "$rc" -ne 0 ]; then
        cat "$log" >&2
        [ "$rc" -eq 1 ] || { echo "ERROR: could not read $log (grep exit $rc)." >&2; exit 1; }
        echo "ERROR: a FreeRTOS image did not take the board configuration (above)." >&2
        exit 1
    fi
    echo "OK: message_filters 4.3.20 from the store pairs messages as upstream does on nano-ros, its rcutils warning reaches the log, and the board headers pair exactly what upstream pairs ($pairs sets), with no heap call per message and every refusal in place"

# GitHub #7070 (RFC-0156 D7) -- parity with upstream: each ported library's
# runtime test, the file `cpp-runtime` builds against nano-ros's port, built
# unchanged against the ROS 2 install's OWN package (a CMake project that
# reaches it with `find_package`, packages/api/nros-cpp/tests/compile/
# upstream-parity/), and run. So the call sites and the expected values are
# checked against upstream's implementation, not only nano-ros's. A compile
# line that names a nano-ros port directory fails the gate: that run would be
# checking the port against itself.
#
# tf2 and tf2_eigen are in ros-base, which every image claiming `ros2` carries.
# angles and tl_expected are not; their parity moves with them to their own
# repositories (RFC-0157).
#
# Tier `compile`: two small CMake builds (~2 s cold), so not the source-only
# fast tier. It runs as a named step of gate.yml's `check-fast-compile` (every
# event), whose hosted image is ros-base. The self-hosted runner image carries
# neither package, so it is not a merge-group step.
[private]
[metadata("tier", "compile")]
[group('needs:ros2')]
[group('needs:cmake')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#7070")]
[metadata("guideline", "none", "parity of the ported libraries' runtime tests with the ROS 2 install's own packages")]
ported-upstream-parity:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    if [ -z "${AMENT_PREFIX_PATH:-}" ]; then
        echo "ERROR: no ROS 2 install is sourced (AMENT_PREFIX_PATH is empty): source /opt/ros/<distro>/setup.bash." >&2
        exit 1
    fi
    out="$(nros_scoped_target_dir check-ported-upstream-parity)"
    mkdir -p "$out"
    for port in tf2 tf2_eigen; do
        test -f "packages/api/nros-cpp/tests/compile/${port}_port_runtime.cpp" || { echo "ERROR: ${port}_port_runtime.cpp is MISSING -- this check would pass on absence." >&2; exit 1; }
        b="$out/$port"
        cmake -S packages/api/nros-cpp/tests/compile/upstream-parity -B "$b" -G Ninja \
            -DPORT="$port" "-DCMAKE_PREFIX_PATH=${AMENT_PREFIX_PATH//:/;}" >"$b.log" 2>&1 \
            && ninja -C "$b" >>"$b.log" 2>&1 \
            || { cat "$b.log" >&2; echo "ERROR: $port's runtime test does not build against the ROS 2 install's $port." >&2; exit 1; }
        ours="$(ninja -C "$b" -t commands | grep -c 'packages/api/nros-tf2' || true)"
        if [ "$ours" -ne 0 ]; then
            echo "ERROR: $port's upstream build reached a nano-ros port directory; it would check the port against itself." >&2
            exit 1
        fi
        echo "  - $port's runtime test, against the ROS 2 install's $port:"
        "$b/${port}_upstream_runtime"
    done
    echo "OK: the tf2 and tf2_eigen runtime tests pass against upstream's own packages"

# GitHub #7074 -- the same Eigen probe RUN on a Cortex-M3: QEMU's mps2-an385,
# newlib's semihosting C runtime (rdimon) and a two-word vector table
# (eigen_mps2_vectors.c). The probe's exit status is QEMU's. Needs the pinned
# QEMU, which no lane claims, so it runs where a host provisions one.
[private]
[metadata("tier", "build")]
[group('needs:arm-gcc')]
[group('needs:qemu')]
[group('needs:submodules')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#7074")]
[metadata("guideline", "none", "runs one ported library probe under QEMU")]
eigen-embedded-qemu:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    if ! gcc="$(python3 scripts/lib/index_tool.py resolve arm-none-eabi-gcc arm-none-eabi-gcc)"; then
        echo "ERROR: the pinned arm-none-eabi-gcc is not installed (nros setup --tool arm-none-eabi-gcc)." >&2
        exit 1
    fi
    # shellcheck source=scripts/lib/qemu-bin.sh
    . scripts/lib/qemu-bin.sh
    if ! qemu="$(nros_qemu_bin qemu-system-arm)" || [ -z "$qemu" ]; then
        echo "ERROR: the pinned QEMU is not installed (nros setup --tool qemu)." >&2
        exit 1
    fi
    # shellcheck source=scripts/lib/deadline.sh
    . scripts/lib/deadline.sh
    bin="$(dirname "$gcc")"
    # GitHub #7863 -- `[source.eigen]` is store-first: the tree is located.
    _eigen="$(nros_locate_source eigen)" || _eigen=""
    test -n "$_eigen" && test -f "$_eigen/Eigen/Core" || { echo "ERROR: no Eigen source tree (nros setup --source eigen)." >&2; exit 1; }
    out="$(nros_scoped_target_dir check-eigen-embedded)"
    mkdir -p "$out"
    "$bin/arm-none-eabi-gcc" -mcpu=cortex-m3 -mthumb -c -o "$out/vectors.o" \
        packages/api/nros-cpp/tests/compile/eigen_mps2_vectors.c
    "$bin/arm-none-eabi-g++" -std=c++17 -Os -fno-exceptions -fno-rtti -mcpu=cortex-m3 -mthumb \
        -include packages/api/nros-eigen3/config/nros_eigen_embedded_defaults.h \
        -isystem "$_eigen" -specs=rdimon.specs -Wl,--section-start=.vectors=0x0 \
        -o "$out/eigen-mps2.elf" packages/api/nros-cpp/tests/compile/eigen_port_runtime.cpp \
        "$out/vectors.o" -lm
    rc=0
    log="$("${NROS_DEADLINE[@]}" 120 "$qemu" -M mps2-an385 -cpu cortex-m3 -nographic -monitor none -serial none \
        -semihosting-config enable=on,target=native -kernel "$out/eigen-mps2.elf" 2>&1)" || rc=$?
    printf '%s\n' "$log"
    matched="$(grep -c 'eigen probe: every value matches' <<<"$log" || true)"
    if [ "$rc" -ne 0 ] || [ "$matched" -eq 0 ]; then
        echo "ERROR: the Eigen probe failed on QEMU mps2-an385 (exit $rc)." >&2
        exit 1
    fi
    echo "OK: Eigen 3.4.0 computes the expected values on a Cortex-M3"

# Check C++ headers: formatting + freestanding syntax + nros-cpp clippy. The
# clippy + syntax probe COMPILE nros-cpp/nros-c → build tier (check-build), NOT
# the source-free push lane. (The clippy took `rmw-zenoh-cffi` until phase-506
# W4d deleted it — RFC-0071 D9, the API crates name no backend — so it lints the
# `rmw-cffi` surface now; its target dir keeps its `-zenoh` name, which the
# root `.gitignore`'s `/target-*/` covers.)
#
# Issue 2683 -- SPLIT into four build gates, each its own gate test with its
# own timeout: one test of ~2,450 lines (a head cargo build, three more
# cargo builds, two clippy builds and ~100 compile-and-run probes) was the
# test the build tier's 2400 s ceiling killed whenever the host was starved
# of I/O. The steps were measured for what they share: every one needs the
# head build's placed headers; the runtime probes also its archive and the
# stub backend; the scoped probes their own feature-shape builds. Nothing
# else crosses a group (two variables did: `nros_cpp_lib` moved into the
# shared head, `_cyc_features` into `cpp-clippy`). Each gate repeats the head
# build, a no-op after the first (cargo's lock serialises the rest), and
# writes its probes into its own `nros-cpp-tests-<gate>` dir.
#
# `just check cpp` still runs everything, in order.
[private]
[metadata("tier", "verb", "lane verb: cpp-fmt and the four C++ build gates, each its own gate test")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#5763")]
cpp: cpp-fmt cpp-runtime cpp-runtime-scoped cpp-headers cpp-clippy
    @echo "All C++ checks passed!"

# The C++ runtime probes on the shipped-feature archive and the stub RMW
# backend: create/abort, logging, executors, clocks, clients, actions,
# components, the stock rclcpp examples. Split out of `cpp` (issue 2683).
# GitHub #7074 -- `needs:submodules`: the Eigen probe reads third-party/eigen/eigen,
# the [[provision.submodule]] row whose `reads` names this gate.
[private]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#5763")]
[group('needs:submodules')]
cpp-runtime:
    #!/usr/bin/env bash
    set -e
    # issue 3016 -- the C++ compiler, selectable so a clang lane runs the
    # same TUs (`NROS_CHECK_CXX=clang++`); `c++` when unset.
    _cxx="${NROS_CHECK_CXX:-c++}"
    # Writes only into the dir it creates, so a fresh tree holds (read from
    # the recipe, not the disk).
    python3 scripts/lib/cpp_gate_own_dirs.py cpp-runtime
    source scripts/build/cargo.sh
    # issue 1354 — this lane's own Cargo target dir. See the `c` lane above for
    # the measurement; this is the lane the race was found on, failing with
    #   undefined reference to `nros_cpp_config_variant_alloc_default_env_...'
    # while `just check cpp` alone exited 0 immediately before and after.
    # Captured BEFORE `CARGO_TARGET_DIR` is exported: `nros_scoped_target_dir`
    # roots at `$CARGO_TARGET_DIR` when it is set, so a second call made AFTER
    # the export compounds the prefix and yields
    # `target-check-cpp-check-cpp-clippy-zenoh` (issue 1354, fixed; issue 1503
    # measured the two directories it left at the repo root).
    #
    # issue 1503 — through `nros_scoped_target_dir`, not string concatenation on
    # a captured base: the one spelling, which always yields a root
    # `target-<suffix>/` that the root `.gitignore`'s `/target-*/` covers.
    gen_cyclone_embedded="$(nros_scoped_target_dir check-cpp-cyclone-embedded)"
    gen_clippy_zenoh="$(nros_scoped_target_dir check-cpp-clippy-zenoh)"
    # issue 2023 -- the `param-services` shape `parameter_events_runtime` links;
    # derived here, before the export below, for the same reason as the two above.
    pe_dir="$(nros_scoped_target_dir check-cpp-param-services)"
    # issue 2123 -- the `bridge` shape (`rclc_init_multi`) the C probe links;
    # derived here, before the export below, for the same reason as the three above.
    br_dir="$(nros_scoped_target_dir check-cpp-bridge)"
    # issue 2641 -- the `trace-callbacks` shape the trace-marker probe links.
    trc_dir="$(nros_scoped_target_dir check-cpp-trace)"
    gen="$(nros_scoped_target_dir check-cpp)"
    export CARGO_TARGET_DIR="$gen"
    # issue 1852 — the per-build header dirs, ASKED, never joined by hand.
    # Issue 1824 — placed by the build below from its own `$OUT_DIR`.
    placed="$gen/placed"
    cgen="$(nros_locate_artifact c-include --placed-dir "$placed")"
    cppgen="$(nros_locate_artifact cpp-include --placed-dir "$placed")"
    # The C++ headers include nros-c's `<rclc/types.h>`, so the syntax probe
    # needs nros-c on the include path too.
    # The per-variant `<rclcpp/detail/nros_cpp_config_generated.h>` (defining
    # `NROS_CPP_EXECUTOR_STORAGE_SIZE` and friends, referenced by
    # `executor.hpp`'s `uint8_t storage_[NROS_CPP_EXECUTOR_STORAGE_SIZE]`)
    # is emitted by `nros-cpp`'s build.rs into its `$OUT_DIR` and placed into
    # $placed. Same C-side header for nros-c.
    # Build both first; variant dirs go FIRST on the include path so
    # their real headers win over the source-tree stubs.
    # issue 0400 follow-up — this build GENERATES the headers the checks below
    # compile against, so its failure must not be swallowed. It used to run
    # `--quiet 2>/dev/null || true`, which turned "the generator never ran" into
    # "your C headers are broken": every `*_OPAQUE_U64S` came back undeclared
    # from a `cc` line that says nothing about cargo. Diagnosing that cost four
    # wrong hypotheses; the build's own error names the cause in one line.
    nros_cargo_placed "$placed" nros-cpp nros-c -- build -p nros-c -p nros-cpp --no-default-features --features "{{C_API_SHIPPED_FEATURES}}" --quiet
    # profile-literal-ok: unprofiled: the archive is from the plain `cargo build`
    # above, so `target/debug/` IS its derived output dir.
    nros_cpp_lib="$gen/debug/libnros_cpp.a"
    mkdir -p "$gen/nros-cpp-tests-runtime"
    echo "Checking C++ runtime probes..."
    # GitHub #7083 -- the shared publisher blocks' STATIC pool, which every
    # target but the native host uses: it holds exactly the declared count,
    # refuses the next block, and hands a block out again only once it is
    # FREED (its count reaching zero is not enough). Rust unit tests, run with
    # the pool forced on and three blocks declared, in their own target dir so
    # the feature flip does not rebuild the archive above.
    echo "  - the shared publisher-block pool: declared count, refusal, reuse only after free (unit)"
    CARGO_TARGET_DIR="$(nros_scoped_target_dir check-cpp-publisher-pool)" NROS_PUBSUB_MAX_PUBLISHER_BLOCKS=3 \
        bash scripts/test/gate-nextest.sh publisher-block-pool -p nros-cpp --lib --no-default-features \
        --features alloc,env,log,rmw-cffi,publisher-block-pool publisher_block
    # phase-428 W5 finding 9 — a failed `rclcpp::Node::create_*` must ABORT,
    # not hand back a shared_ptr to a dead entity. RUNTIME, and forking,
    # because the defect was that nothing happened: a compile probe cannot tell
    # "aborts" from "returns".
    #
    # Links NO nano-ros archive. What it exercises (`detail::require_created`)
    # is a header-only inline function over `nros::Result`; the two `nros_log`
    # entry points it says the refusal through are defined by
    # `nros_log_stderr_sink.hpp`, which also fails the probe if a record would
    # not fit `nros_log`'s buffer (issue 1303). So the only unresolved symbols
    # are the issue-0360 VARIANT ANCHORS the config headers plant —
    # `__attribute__((used))` data pointers nothing dereferences.
    # `--unresolved-symbols=ignore-all` is deliberate and does not weaken 0360:
    # the stamp exists to stop a TU linking an archive built with OTHER
    # features, and there is no archive here to mismatch. Linking one instead
    # was tried and was NOT reproducible while the header came from the shared
    # `target/nros-cpp-generated` (whichever unit last ran its build script —
    # the CLIPPY step's variant against this build's archive). Since issue 1824
    # the header is placed from this build, so that reason is gone; linking an
    # archive here is now possible and not yet done.
    echo "  - a failed create aborts (runtime, c++14)"
    "$_cxx" -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        -Wl,--unresolved-symbols=ignore-all \
        -o "$gen/nros-cpp-tests-runtime"/failed_create_aborts \
        packages/api/nros-cpp/tests/compile/failed_create_aborts.cpp
    "$gen/nros-cpp-tests-runtime"/failed_create_aborts
    # phase-488 — upstream's shared_ptr service handler, lent from the dispatch
    # frame: the handler's answer reaches the reply, and KEEPING a pointer past
    # the call aborts naming why. Same header-only link shape as above.
    test -f packages/api/nros-cpp/tests/compile/service_shared_ptr_handler_runtime.cpp || { \
        echo "ERROR: service_shared_ptr_handler_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - shared_ptr service handlers: answered from the frame, retention aborts (runtime, phase-488)"
    "$_cxx" -std=c++14 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        -Wl,--unresolved-symbols=ignore-all \
        -o "$gen/nros-cpp-tests-runtime"/service_shared_ptr_handler_runtime \
        packages/api/nros-cpp/tests/compile/service_shared_ptr_handler_runtime.cpp
    "$gen/nros-cpp-tests-runtime"/service_shared_ptr_handler_runtime
    # issue 1995 — upstream's pointer-shaped SUBSCRIPTION callbacks
    # (`M::UniquePtr`, `M::SharedPtr`, `M::ConstSharedPtr`, `std::bind` over a
    # ConstSharedPtr member): each classifies, sees the delivered message, and a
    # KEPT pointer is a live copy after the frame dies (copy, not the service
    # handler's loan). Same header-only link shape as above.
    test -f packages/api/nros-cpp/tests/compile/subscription_pointer_callback_runtime.cpp || { \
        echo "ERROR: subscription_pointer_callback_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - pointer-shaped subscription callbacks: heap copy per delivery, retention is legal (runtime, issue 1995)"
    "$_cxx" -std=c++14 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        -Wl,--unresolved-symbols=ignore-all \
        -o "$gen/nros-cpp-tests-runtime"/subscription_pointer_callback_runtime \
        packages/api/nros-cpp/tests/compile/subscription_pointer_callback_runtime.cpp
    "$gen/nros-cpp-tests-runtime"/subscription_pointer_callback_runtime
    # ...and WITHOUT the hosted surface they are refused, naming `const M&`:
    # no allocator on the delivery path. Grepped, because an include typo also
    # fails to compile.
    _spf=packages/api/nros-cpp/tests/compile/subscription_pointer_callback_freestanding_probe.cpp
    test -f "$_spf" || { echo "ERROR: $_spf is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - pointer-shaped subscription callbacks are REFUSED without NROS_CPP_STD (issue 1995)"
    # shellcheck source=scripts/lib/grep-q.sh
    source scripts/lib/grep-q.sh
    mkdir -p tmp
    if "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" -I"$cgen" \
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        "$_spf" 2>tmp/refuse-subscription-pointer-freestanding.log; then
        echo "ERROR: $_spf COMPILED -- a pointer-shaped callback was accepted with no allocator." >&2
        exit 1
    fi
    for _needle in "REFUSED by nano-ros" "const M&"; do
        nros_grep_q "$_needle" tmp/refuse-subscription-pointer-freestanding.log && _rc=0 || _rc=$?
        if [ "$_rc" -ne 0 ]; then
            echo "ERROR: $_spf failed WITHOUT '$_needle' -- it broke for another reason." >&2
            echo "       See tmp/refuse-subscription-pointer-freestanding.log" >&2
            exit 1
        fi
    done
    # phase-459 W6 — a node's callback groups and its registration's
    # CALLBACK_GROUPS must agree. RUNTIME for the reason the probe above gives:
    # the refusal is decided at boot, so a syntax-only sweep is green either
    # way. Same link shape (header-only inlines + the stderr log sink).
    # `test -f` first — a missing TU must not read as a pass (issue 0196).
    test -f packages/api/nros-cpp/tests/compile/declared_callback_groups.cpp || { \
        echo "ERROR: declared_callback_groups.cpp is MISSING -- this check would pass" >&2; \
        echo "       on absence." >&2; \
        exit 1; \
    }
    echo "  - callback groups agree with CALLBACK_GROUPS (runtime, c++14)"
    "$_cxx" -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        -Wl,--unresolved-symbols=ignore-all \
        -o "$gen/nros-cpp-tests-runtime"/declared_callback_groups \
        packages/api/nros-cpp/tests/compile/declared_callback_groups.cpp
    "$gen/nros-cpp-tests-runtime"/declared_callback_groups
    # phase-417 stage 3 — `Publisher::publish` must refuse an UNINITIALISED
    # publisher. RUNTIME for the same reason as the probe above: the defect was
    # that nothing stopped, and `-fsyntax-only` is green either way. It asserts
    # both halves — the return code AND that the runtime seam is never entered,
    # because a guard that returned the right code after already handing zeroed
    # storage to `nros_cpp_publish_raw` would satisfy the first and still be the
    # bug.
    #
    # The TU DEFINES the five `nros_cpp_publisher_*` entry points as recording
    # stubs, so no FUNCTION symbol is unresolved.
    # `--unresolved-symbols=ignore-all` covers only the issue-0360 variant
    # anchors (data); with a missing function the loader refuses the binary
    # outright (`unexpected PLT reloc type`), so the stubs are load-bearing.
    # `test -f` first — a missing TU must not read as a pass (issue 0196).
    test -f packages/api/nros-cpp/tests/compile/publisher_publish_guards_initialized.cpp || { \
        echo "ERROR: publisher_publish_guards_initialized.cpp is MISSING -- this check" >&2; \
        echo "       would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - publish refuses an uninitialised publisher (runtime, c++14)"
    "$_cxx" -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        -Wl,--unresolved-symbols=ignore-all \
        -o "$gen/nros-cpp-tests-runtime"/publisher_publish_guards_initialized \
        packages/api/nros-cpp/tests/compile/publisher_publish_guards_initialized.cpp
    "$gen/nros-cpp-tests-runtime"/publisher_publish_guards_initialized
    # GitHub #7303 -- publish_serialized refuses bytes past the type's stated
    # bound before the transport (stubbed here, so "not reached" is asserted),
    # and never refuses a type that states none.
    test -f packages/api/nros-cpp/tests/compile/publisher_refuses_past_type_bound.cpp || { \
        echo "ERROR: publisher_refuses_past_type_bound.cpp is MISSING -- this check" >&2; \
        echo "       would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - publish_serialized refuses past the type's bound (runtime, c++14)"
    "$_cxx" -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        -Wl,--unresolved-symbols=ignore-all \
        -o "$gen/nros-cpp-tests-runtime"/publisher_refuses_past_type_bound \
        packages/api/nros-cpp/tests/compile/publisher_refuses_past_type_bound.cpp
    "$gen/nros-cpp-tests-runtime"/publisher_refuses_past_type_bound
    # phase-467 Row 11, C++ half — `rclcpp::init(argc, argv)` and
    # `rclcpp::init_in(argc, argv)` honour `--ros-args`. RUNTIME, and
    # with the five FFI entry points stubbed in the TU (same reason as the probe
    # above): what is under test is ORDER — validate before a session opens,
    # install after it, close it again on a rule that does not fit — and that a
    # refusal ABORTS `rclcpp::init` but is RETURNED by `init_in`.
    test -f packages/api/nros-cpp/tests/compile/init_honours_ros_args.cpp || { \
        echo "ERROR: init_honours_ros_args.cpp is MISSING -- this check" >&2; \
        echo "       would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - init(argc, argv) honours --ros-args (runtime, c++14)"
    "$_cxx" -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        -Wl,--unresolved-symbols=ignore-all \
        -o "$gen/nros-cpp-tests-runtime"/init_honours_ros_args \
        packages/api/nros-cpp/tests/compile/init_honours_ros_args.cpp
    "$gen/nros-cpp-tests-runtime"/init_honours_ros_args
    # phase-417 stage 3 — the loudness a RUN is the only witness for: issue 1019
    # (the `RCLCPP_*` family reaching `nros_log` at the RIGHT SEVERITY, carrying
    # its message and its logger name) and the VALUE half of
    # `cpp:Executor::spin_once` (`-1` refused at the call instead of clamped to
    # a 0 ms poll).
    #
    # This one LINKS `libnros_cpp.a` — the archive the `cargo build` at the head
    # of this recipe produced — because a real sink installed through
    # `rclc_log_add_sink` is the only observer that can tell "the record reached
    # nros_log at FATAL" from "something printed to stderr", and that is exactly
    # the distinction issue 1019 is about. No session, no backend, no router.
    test -f packages/api/nros-cpp/tests/compile/ros2_loudness_runtime.cpp || { \
        echo "ERROR: ros2_loudness_runtime.cpp is MISSING -- this check would pass" >&2; \
        echo "       on absence." >&2; \
        exit 1; \
    }
    echo "  - RCLCPP_* reach nros_log at the right severity; spin_once(-1) is refused (runtime)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        -o "$gen/nros-cpp-tests-runtime"/ros2_loudness_runtime \
        packages/api/nros-cpp/tests/compile/ros2_loudness_runtime.cpp \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/ros2_loudness_runtime
    # phase-476 W4 — the `RCLCPP_*_STREAM` family on EVERY target: a fixed-size
    # formatter, one implementation. Built WITH and WITHOUT `NROS_CPP_STD` and
    # both runs assert the same builtin text; the hosted run also checks it
    # matches `std::ostringstream` and that user types still stream through the
    # hosted interop overload.
    test -f packages/api/nros-cpp/tests/compile/log_stream_runtime.cpp || { \
        echo "ERROR: log_stream_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - RCLCPP_*_STREAM formats builtins identically with and without NROS_CPP_STD (runtime, phase-476 W4)"
    for _std_arm in "-DNROS_CPP_STD=1" ""; do
        # shellcheck disable=SC2086
        "$_cxx" -std=c++17 $_std_arm -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            -o "$gen/nros-cpp-tests-runtime"/log_stream_runtime \
            packages/api/nros-cpp/tests/compile/log_stream_runtime.cpp \
            "$nros_cpp_lib" -lpthread -ldl -lm
        "$gen/nros-cpp-tests-runtime"/log_stream_runtime
    done
    # GitHub #6940 -- FixedSequence / HeapSequence answer std::vector's read API
    # (size, empty, at, front, back, clear) over an unchanged C layout, with and
    # without NROS_CPP_STD. `oob` reads past the end through at(), which must
    # stop the process (a trap), never return a value.
    _sva=packages/api/nros-cpp/tests/compile/sequence_vector_api_runtime.cpp
    test -f "$_sva" || { echo "ERROR: $_sva is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - FixedSequence / HeapSequence: std::vector's read API (runtime, GitHub #6940)"
    for _std_arm in "-DNROS_CPP_STD=1" ""; do
        # shellcheck disable=SC2086
        "$_cxx" -std=c++14 $_std_arm -Wall -Wextra -Werror -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            -o "$gen/nros-cpp-tests-runtime"/sequence_vector_api_runtime "$_sva" \
            "$nros_cpp_lib" -lpthread -ldl -lm
        "$gen/nros-cpp-tests-runtime"/sequence_vector_api_runtime
    done
    _sva_rc=0
    "$gen/nros-cpp-tests-runtime"/sequence_vector_api_runtime oob >/dev/null 2>&1 || _sva_rc=$?
    if [ "$_sva_rc" -le 128 ]; then
        echo "ERROR: at() past the end did not stop the process (exit $_sva_rc, want a signal)." >&2
        exit 1
    fi
    # GitHub #4010 -- `RCLCPP_*_THROTTLE` on the clock ARGUMENT (a simulated
    # clock the test drives, a real steady clock, a ROS clock on system time),
    # `_ONCE`, `_SKIPFIRST`, `_SKIPFIRST_THROTTLE` at every level, and the loud
    # refusal of an invalid clock. Built with and without `NROS_CPP_STD`: the
    # per-site state is function-local statics, so it must hold freestanding.
    test -f packages/api/nros-cpp/tests/compile/log_conditional_runtime.cpp || { \
        echo "ERROR: log_conditional_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - RCLCPP_*_THROTTLE / _ONCE / _SKIPFIRST per call site, on the clock argument (runtime)"
    for _std_arm in "-DNROS_CPP_STD=1" ""; do
        # shellcheck disable=SC2086
        "$_cxx" -std=c++14 $_std_arm -Wall -Wextra -Werror -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            -o "$gen/nros-cpp-tests-runtime"/log_conditional_runtime \
            packages/api/nros-cpp/tests/compile/log_conditional_runtime.cpp \
            "$nros_cpp_lib" -lpthread -ldl -lm
        "$gen/nros-cpp-tests-runtime"/log_conditional_runtime
    done
    # Issue 2881 -- the compile-time floor: below `RCLCPP_LOG_MIN_SEVERITY` /
    # `RCLC_LOG_MIN_SEVERITY` every family is compiled out (operands not
    # evaluated, no record); at or above it logs. One arm per floor, so the
    # unset default, an rclcpp floor, `NONE`, and the C floor are each held.
    test -f packages/api/nros-cpp/tests/compile/log_min_severity_runtime.cpp || { \
        echo "ERROR: log_min_severity_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - RCLCPP_LOG_MIN_SEVERITY / RCLC_LOG_MIN_SEVERITY compile a level out (runtime, issue 2881)"
    for _floor_arm in "" "-DRCLCPP_LOG_MIN_SEVERITY=RCLCPP_LOG_MIN_SEVERITY_INFO" \
        "-DRCLCPP_LOG_MIN_SEVERITY=RCLCPP_LOG_MIN_SEVERITY_NONE" \
        "-DRCLC_LOG_MIN_SEVERITY=RCLC_LOG_MIN_SEVERITY_WARN"; do
        for _std_arm in "-DNROS_CPP_STD=1" ""; do
            # shellcheck disable=SC2086
            "$_cxx" -std=c++14 $_std_arm $_floor_arm -Wall -Wextra -Werror -fno-exceptions -fno-rtti \
                -I"$cppgen" \
                -I"$cgen" \
                -Ipackages/api/nros-cpp/include \
                -Ipackages/api/nros-c/include \
                -Ipackages/platform/nros-platform-api/include \
                -o "$gen/nros-cpp-tests-runtime"/log_min_severity_runtime \
                packages/api/nros-cpp/tests/compile/log_min_severity_runtime.cpp \
                "$nros_cpp_lib" -lpthread -ldl -lm
            "$gen/nros-cpp-tests-runtime"/log_min_severity_runtime
        done
    done
    # phase-417 W4.c/W4.d — the two behaviours a C++ `static_assert` cannot
    # reach. Both link `libnros_cpp.a` AND the shared C stub RMW backend
    # (`nros-c/tests/run/stub_rmw_backend.c`), because both need a real
    # executor and an executor needs a session; nothing here touches the wire.
    #
    # The stub is compiled by `cc` into its own object and linked, NOT handed
    # to `c++`: the driver picks the language by EXTENSION, and `c++ foo.c`
    # compiles C as C++, which mangles `nros_stub_rmw_register` and fails to
    # link against the `extern "C"` declaration in the header.
    for _tu in executor_cancel_runtime executor_node_members_runtime logger_names_and_levels_runtime node_launch_identity_runtime node_qos_overrides_runtime node_unset_namespace_runtime node_destroy_releases_entries_runtime arena_capture_lifetime_runtime jazzy_small_accessors_runtime timer_call_info_runtime status_event_setters_runtime poll_subscription_rx_hint_runtime init_multi_session_properties_runtime; do \
        test -f "packages/api/nros-cpp/tests/compile/$_tu.cpp" || { \
            echo "ERROR: $_tu.cpp is MISSING -- this check would pass on absence." >&2; \
            exit 1; \
        }; \
    done
    test -f packages/api/nros-c/tests/run/stub_rmw_backend.c || { \
        echo "ERROR: stub_rmw_backend.c is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE -c \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -o "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        packages/api/nros-c/tests/run/stub_rmw_backend.c
    # W4.c — `cancel()` ends a real spin and the SESSION SURVIVES. The shape
    # probe (`executor_cancel.cpp`) cannot tell that apart from a loop that
    # returned because the session died, which is exactly the pair W4.c exists
    # to separate: before it, the only way out of `spin()` was `shutdown()`,
    # and that calls `nros_cpp_fini`. Negative controls, measured: cancel made
    # a no-op -> 1 failure plus a FATAL (the loop never returns); cancel made
    # to call `shutdown()` -> 6 failures.
    echo "  - cancel() stops a C++ spin and leaves the session open (runtime, phase-417 W4.c)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/executor_cancel_runtime \
        packages/api/nros-cpp/tests/compile/executor_cancel_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/executor_cancel_runtime
    # issue 3114 (W3a) -- create_client<S>(name, qos, group), as an Autoware
    # node on Humble spells it (rmw_qos_profile_services_default + an anonymous
    # group): hosted it binds Client<S>::SharedPtr and its callback gets the
    # reply; the future-style client held by value reads its reply on every
    # target (syntax-checked freestanding).
    _cgo=packages/api/nros-cpp/tests/compile/client_group_overload_runtime.cpp
    test -f "$_cgo" || { echo "ERROR: $_cgo is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - create_client with a callback group (runtime + freestanding, issue 3114)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/client_group_overload_runtime \
        "$_cgo" \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/client_group_overload_runtime
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" -I"$cgen" \
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        "$_cgo"
    # phase-515 P1/P2 -- rclcpp's executor members with upstream's signatures
    # on an explicit executor: spin_until_future_complete returns SUCCESS
    # without burning its timeout and TIMEOUT no earlier than the budget;
    # add_node / spin_node_some / spin_node_once on an own node; spin_all(0)
    # refused. Negative control, measured: the helper's loop condition made
    # `rclcpp::ok()` (false without rclcpp::init) -> 4 failures.
    echo "  - rclcpp::Executor spin_until_future_complete / add_node / spin_node_* / spin_all (runtime, phase-515 P1/P2)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/executor_node_members_runtime \
        packages/api/nros-cpp/tests/compile/executor_node_members_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/executor_node_members_runtime
    # phase-515 P5 -- rclcpp::Clock::sleep_until / sleep_for drive the executor
    # (callbacks run during the wait), hold a LOWER bound on a steady sleep, and
    # wake a ROS-time clock when SIMULATED time arrives.
    test -f packages/api/nros-cpp/tests/compile/clock_sleep_runtime.cpp || { \
        echo "ERROR: clock_sleep_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - rclcpp::Clock::sleep_until / sleep_for (runtime, phase-515 P5)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/clock_sleep_runtime \
        packages/api/nros-cpp/tests/compile/clock_sleep_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        -Wl,--gc-sections \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/clock_sleep_runtime
    # Issue 2623 -- the API anchors keep the surface in the ARCHIVE, never in the
    # image. This program calls `rcl_clock_init`, a C-API function the C++ FFI
    # never references, so it is the case the anchors exist for: linked with
    # `--gc-sections`, it must still find it. And it calls no action API, so
    # `nros_cpp_action_server_init_polling` must be gone: a `#[used]` anchor
    # (SHF_GNU_RETAIN) kept it, with the rest of the C and C++ API, in every image.
    clock_syms="$(nm "$gen/nros-cpp-tests-runtime"/clock_sleep_runtime)"
    _rc=0; nros_grep_q ' T rcl_clock_init$' <<<"$clock_syms" || _rc=$?
    if [ "$_rc" -ne 0 ]; then \
        echo "ERROR: clock_sleep_runtime links no rcl_clock_init (grep rc $_rc) -- a C++ program lost a C-API function the C++ FFI never calls (issue 2623)." >&2; \
        exit 1; \
    fi
    _rc=0; nros_grep_q ' T nros_cpp_action_server_init_polling$' <<<"$clock_syms" || _rc=$?
    if [ "$_rc" -ne 1 ]; then \
        echo "ERROR: clock_sleep_runtime keeps nros_cpp_action_server_init_polling (grep rc $_rc, 1 = absent) -- an API anchor is retained through --gc-sections again (issue 2623)." >&2; \
        exit 1; \
    fi
    echo "  - an image keeps the C-API function it calls and drops the API it does not (issue 2623)"
    # phase-515 P4 -- generic pub/sub keyed by a type name AND hash: both
    # entities reach the backend under the given type, the publisher puts the
    # caller's bytes on the wire, the subscription hands a staged sample's bytes
    # to its callback, and a released one receives nothing.
    test -f packages/api/nros-cpp/tests/compile/generic_pubsub_runtime.cpp || { \
        echo "ERROR: generic_pubsub_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - rclcpp generic publisher / subscription by name + hash (runtime, phase-515 P4)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/generic_pubsub_runtime \
        packages/api/nros-cpp/tests/compile/generic_pubsub_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/generic_pubsub_runtime
    # W4.d — two nodes in one image under DISTINCT logger names, independent
    # thresholds through `rclcpp::Logger::set_level`, and ONE resolve-or-create
    # helper behind both the node accessor and the named lookup. The C twin is
    # `named_logger_levels.c` on `just check c`; Rust's is
    # `nros-log/tests/named_loggers_levels_and_throttle.rs`. Negative control,
    # measured: a `set_level` that redirects a null handle to the catch-all ->
    # 2 failures.
    echo "  - two C++ nodes log under distinct names; set_level moves one (runtime, W4.d)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/logger_names_and_levels_runtime \
        packages/api/nros-cpp/tests/compile/logger_names_and_levels_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/logger_names_and_levels_runtime
    # GitHub #7080 -- `<rcutils/logging.h>` / `<rcutils/allocator.h>`: the rcutils
    # calls Autoware makes, by logger name, answer as Humble's librcutils does
    # (the test passes against it too, measured); then the two Autoware files
    # that make them (carried unchanged under rcutils-autoware/) compile, and
    # the headers parse as freestanding C11.
    for _rc_f in rcutils_logging_runtime.cpp rcutils-autoware/ros_log_writer.cpp \
                 rcutils-autoware/logger_level_configure_instantiation.cpp; do
        test -f "packages/api/nros-cpp/tests/compile/$_rc_f" || { echo "ERROR: $_rc_f is MISSING -- this check would pass on absence." >&2; exit 1; }
    done
    echo "  - rcutils logging by name answers as upstream's; Autoware's rcutils call sites compile (GitHub #7080)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/rcutils_logging_runtime \
        packages/api/nros-cpp/tests/compile/rcutils_logging_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/rcutils_logging_runtime
    for _rc_f in ros_log_writer.cpp logger_level_configure_instantiation.cpp; do
        "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -Wall -Wextra -Werror \
            -Ipackages/api/nros-cpp/tests/compile/rcutils-autoware \
            -I"$cppgen" -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/core/nros-rmw-abi/include \
            -Ipackages/platform/nros-platform-api/include \
            -c -o "$gen/nros-cpp-tests-runtime/rcutils_autoware_${_rc_f%.cpp}.o" \
            "packages/api/nros-cpp/tests/compile/rcutils-autoware/$_rc_f"
    done
    printf '#include <rcutils/allocator.h>\n#include <rcutils/logging.h>\n' \
        > "$gen/nros-cpp-tests-runtime/rcutils_c_parse.c"
    "${CC:-cc}" -std=c11 -ffreestanding -Wall -Wextra -Werror -pedantic \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -fsyntax-only "$gen/nros-cpp-tests-runtime/rcutils_c_parse.c"
    # issue 1975 -- the four accessors Jazzy's rclcpp added. A RUN because each
    # would compile as an inert stub (a `clock_type` nothing reads, a timer
    # `get_clock` answering the node's clock); the question is what a created
    # node, timer, publisher and logger ANSWER.
    echo "  - NodeOptions::clock_type reaches the node clock; Timer::get_clock answers the timer's clock (runtime, issue 1975)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/jazzy_small_accessors_runtime \
        packages/api/nros-cpp/tests/compile/jazzy_small_accessors_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/jazzy_small_accessors_runtime
    # issue 1974 -- Jazzy's TimerInfo callback and autostart flag. A RUN because
    # both compile as inert stubs (a zero-filled info, an `autostart` nobody
    # reads); the ROS-clock half asserts equalities on the time this test wrote,
    # the wall half the lower bound actual >= expected.
    echo "  - TimerInfo callbacks get expected/actual call time; autostart=false waits for reset() (runtime, issue 1974)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/timer_call_info_runtime \
        packages/api/nros-cpp/tests/compile/timer_call_info_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/timer_call_info_runtime
    # issue 1996 -- upstream's service-client FUTURE shape on the poll client:
    # `async_send_request(shared_ptr)`, `get()` -> `shared_ptr<Response>`,
    # `wait_for(duration)` -> `std::future_status`, `remove_pending_request`.
    # A RUN because each compiles as an inert stub; the stub backend serves a
    # reply the test stages, and `wait_for` is held to a LOWER bound.
    test -f packages/api/nros-cpp/tests/compile/client_future_shape_runtime.cpp || { \
        echo "ERROR: client_future_shape_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - client future shape: async_send_request(shared_ptr) / get() / wait_for / remove_pending_request (runtime, issue 1996)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/client_future_shape_runtime \
        packages/api/nros-cpp/tests/compile/client_future_shape_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/client_future_shape_runtime
    # issue 2009 -- the poll client's futures are keyed by their request's
    # SEQUENCE ID: replies staged out of order each reach their own future, a
    # reply after remove_pending_request (or a destroyed future) is dropped, the
    # transport's outstanding limit refuses the send, and an id-less backend gets
    # one request in flight. A RUN: every one of these is behaviour.
    test -f packages/api/nros-cpp/tests/compile/client_seq_correlation_runtime.cpp || { \
        echo "ERROR: client_seq_correlation_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - client futures keyed by sequence id: out-of-order replies, late replies dropped, full / id-less (runtime, issue 2009)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/client_seq_correlation_runtime \
        packages/api/nros-cpp/tests/compile/client_seq_correlation_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/client_seq_correlation_runtime
    # issue 2148 -- PollClient::take_response(response, request_header): the
    # next reply with the rmw_request_id_t the backend's take_response_with_info
    # reported (sequence number always, GUID when reported, zero otherwise).
    test -f packages/api/nros-cpp/tests/compile/client_take_response_runtime.cpp || { \
        echo "ERROR: client_take_response_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - PollClient::take_response hands out each reply's request header (runtime, issue 2148)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/client_take_response_runtime \
        packages/api/nros-cpp/tests/compile/client_take_response_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/client_take_response_runtime
    # issue 2037 -- upstream's FutureAndRequestId on what async_send_request
    # returns: .future / .request_id (structured bindings too), the id is the
    # one the reply is matched on, remove_pending_request by id or wrapper, and
    # share() -> a SharedFutureAndRequestId whose copies all get one response.
    test -f packages/api/nros-cpp/tests/compile/client_future_and_request_id_runtime.cpp || { \
        echo "ERROR: client_future_and_request_id_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - client FutureAndRequestId: .future / .request_id / share(), removal by id (runtime, issue 2037)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/client_future_and_request_id_runtime \
        packages/api/nros-cpp/tests/compile/client_future_and_request_id_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/client_future_and_request_id_runtime
    # issue 3113 -- the image entry constructs a stock `X(const NodeOptions&)`
    # component: its Node base opens on the entry's handle (launch name,
    # namespace, executor), the scope does not leak, a NodeHandle component
    # still works, and RCLCPP_COMPONENTS_REGISTER_NODE accepts both shapes.
    # Run hosted on the stub, and syntax-checked freestanding (the entry runs
    # on RTOS boards).
    _cnr=packages/api/nros-cpp/tests/compile/component_nodeoptions_runtime.cpp
    test -f "$_cnr" || { echo "ERROR: $_cnr is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - image entry constructs a stock NodeOptions component (runtime + freestanding, issue 3113)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/component_nodeoptions_runtime \
        "$_cnr" \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/component_nodeoptions_runtime
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" -I"$cgen" \
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        "$_cnr"
    # issue 2055 -- the client most rclcpp components write: a member
    # Client<S>::SharedPtr holding create_client<S>(name), and
    # async_send_request(request, callback) whose callback runs from the
    # executor with its own reply, may send again, and stays silent once its
    # request is removed; wait_for_service inside a callback does not re-enter.
    test -f packages/api/nros-cpp/tests/compile/client_per_request_callback_runtime.cpp || { \
        echo "ERROR: client_per_request_callback_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    # GitHub #6954 -- and again with `-DNROS_CPP_NO_GTHR_=1`: what a libstdc++
    # without threads (an RTOS toolchain's) gets, no `std::promise`, so the
    # promise-free SharedFuture. `cpp-headers` compiles the same file with
    # arm-none-eabi-g++, the toolchain L4's s32z270 image failed on.
    _cpr=packages/api/nros-cpp/tests/compile/client_per_request_callback_runtime.cpp
    for _cpr_arm in "" "-DNROS_CPP_NO_GTHR_=1"; do
        echo "  - client per-request callback: Client<S>::SharedPtr + async_send_request(req, cb) (runtime, issue 2055) ${_cpr_arm:-[std::promise]}"
        # shellcheck disable=SC2086
        "$_cxx" -std=c++17 -DNROS_CPP_STD=1 $_cpr_arm -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/core/nros-rmw-abi/include \
            -Ipackages/platform/nros-platform-api/include \
            -Ipackages/api/nros-c/tests/run \
            -o "$gen/nros-cpp-tests-runtime"/client_per_request_callback_runtime \
            "$_cpr" \
            "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
            "$nros_cpp_lib" -lpthread -ldl -lm
        "$gen/nros-cpp-tests-runtime"/client_per_request_callback_runtime
    done
    # issue 3112 -- inside a callback a C++ wait cannot drive the executor that
    # is dispatching it: an unbounded spin_until_future_complete returns
    # INTERRUPTED instead of spinning forever, the same-level recipe (send now,
    # take the reply on a later tick) receives its reply, and wait_for / get()
    # poll without driving the executor (user ruling 2026-12-04): a reply from
    # another thread is seen, a same-level wait times out and says so once.
    test -f packages/api/nros-cpp/tests/compile/client_wait_in_callback_runtime.cpp || { \
        echo "ERROR: client_wait_in_callback_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - client wait inside a callback: refused spin, next-tick recipe, polling wait_for/get (runtime, issue 3112)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/client_wait_in_callback_runtime \
        packages/api/nros-cpp/tests/compile/client_wait_in_callback_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/client_wait_in_callback_runtime
    # issue 2036 -- rclcpp::MessageInfo: the four upstream two-argument
    # subscription shapes ((const M&|shared_ptr<const M>|shared_ptr<M>|
    # unique_ptr<M>, const MessageInfo&)) each get the message AND what the
    # backend's take_with_info reported (timestamps, sequence numbers, gid);
    # a sample reported without metadata arrives all-zero.
    # Negative control, measured: `from_info(None)` in nros-cpp's
    # subscription.rs -> 4 failures.
    test -f packages/api/nros-cpp/tests/compile/subscription_message_info_runtime.cpp || { \
        echo "ERROR: subscription_message_info_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - subscription callbacks taking rclcpp::MessageInfo get the sample's metadata (runtime, issue 2036)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/subscription_message_info_runtime \
        packages/api/nros-cpp/tests/compile/subscription_message_info_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/subscription_message_info_runtime
    # issue 2074 -- the POLLING take with metadata, `PollSubscription<M>::take(M&,
    # MessageInfo&)`: plain data, so built hosted AND freestanding, and each run
    # twice -- with the stub's `take_with_info` slot and without it, where
    # `is_reported()` is what tells "nothing reported" from "zeros reported".
    test -f packages/api/nros-cpp/tests/compile/poll_take_message_info_runtime.cpp || { \
        echo "ERROR: poll_take_message_info_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - PollSubscription::take(M&, MessageInfo&), hosted + freestanding, with and without a metadata channel (runtime, issue 2074)"
    for _ptmi in hosted freestanding; do \
        if [ "$_ptmi" = hosted ]; then _ptmi_flags="-std=c++17 -DNROS_CPP_STD=1"; else _ptmi_flags="-std=c++14"; fi; \
        "$_cxx" $_ptmi_flags -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/core/nros-rmw-abi/include \
            -Ipackages/platform/nros-platform-api/include \
            -Ipackages/api/nros-c/tests/run \
            -o "$gen/nros-cpp-tests-runtime/poll_take_message_info_runtime_$_ptmi" \
            packages/api/nros-cpp/tests/compile/poll_take_message_info_runtime.cpp \
            "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
            "$nros_cpp_lib" -lpthread -ldl -lm; \
        "$gen/nros-cpp-tests-runtime/poll_take_message_info_runtime_$_ptmi"; \
        "$gen/nros-cpp-tests-runtime/poll_take_message_info_runtime_$_ptmi" no-info; \
    done
    # issue 2717 -- ...and WITHOUT the hosted surface the `const M&` +
    # MessageInfo shape is TAKEN: the callable lives in the arena, as the
    # one-argument callback's does. A compile of the old refusal probe (it must
    # now build) and a RUN, with and without the stub's metadata channel.
    _smi=packages/api/nros-cpp/tests/compile/subscription_message_info_freestanding_probe.cpp
    test -f "$_smi" || { echo "ERROR: $_smi is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - a (const M&, MessageInfo) subscription callback compiles WITHOUT NROS_CPP_STD (issue 2717)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" -I"$cgen" \
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        "$_smi"
    test -f packages/api/nros-cpp/tests/compile/subscription_message_info_freestanding_runtime.cpp || { \
        echo "ERROR: subscription_message_info_freestanding_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - ...and its callback gets the sample's metadata, freestanding (runtime, issue 2717)"
    "$_cxx" -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/subscription_message_info_freestanding_runtime \
        packages/api/nros-cpp/tests/compile/subscription_message_info_freestanding_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/subscription_message_info_freestanding_runtime
    "$gen/nros-cpp-tests-runtime"/subscription_message_info_freestanding_runtime no-info
    # issue 2015 -- upstream rclcpp_action spellings as HOSTED drop-ins:
    # create_server / create_client over the node interfaces, std::bind-ed
    # goal-handle callbacks, ServerGoalHandle's get_goal / publish_feedback /
    # succeed / is_canceling, SendGoalOptions' upstream fields, async_send_goal,
    # WrappedResult + ResultCode. A RUN: the stub stages requests for a named
    # server and samples for a named subscription, and keeps what each answered.
    test -f packages/api/nros-cpp/tests/compile/action_upstream_dropins_runtime.cpp || { \
        echo "ERROR: action_upstream_dropins_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - rclcpp_action upstream drop-ins: goal handles, create_server/client, SendGoalOptions (runtime, issue 2015)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/action_upstream_dropins_runtime \
        packages/api/nros-cpp/tests/compile/action_upstream_dropins_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/action_upstream_dropins_runtime
    # ...and WITHOUT the hosted surface each of those shapes is REFUSED, naming
    # the goal-id-keyed form. One probe per spelling; grepped for both the
    # refusal and its issue, because an include typo also fails to compile.
    # shellcheck source=scripts/lib/grep-q.sh
    source scripts/lib/grep-q.sh
    mkdir -p tmp
    _ap_n=0
    for _ap in packages/api/nros-cpp/tests/compile/action_*_freestanding_probe.cpp; do
        _ap_log="tmp/refuse-$(basename "$_ap" .cpp).log"
        if "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
            -I"$cppgen" -I"$cgen" \
            -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            "$_ap" 2>"$_ap_log"; then
            echo "ERROR: $_ap COMPILED -- a goal-handle shape was accepted with no allocator." >&2
            exit 1
        fi
        for _needle in "REFUSED by nano-ros" "goal-handle shapes"; do
            nros_grep_q "$_needle" "$_ap_log" && _rc=0 || _rc=$?
            if [ "$_rc" -ne 0 ]; then
                echo "ERROR: $_ap failed WITHOUT '$_needle' -- it broke for another reason. See $_ap_log" >&2
                exit 1
            fi
        done
        _ap_n=$((_ap_n + 1))
    done
    test "$_ap_n" -eq 7 || { echo "ERROR: expected 7 action freestanding probes, ran $_ap_n -- one went missing." >&2; exit 1; }
    echo "  - rclcpp_action goal-handle shapes are REFUSED without NROS_CPP_STD ($_ap_n probes, issues 2015 + 2027)"
    # issue 2011 -- the ACTION client's futures are keyed by their GOAL: two
    # goals' acceptances and results staged out of order each reach their own
    # future (on the future's own poll AND through the executor's dispatch),
    # two action clients in one process do not cross, a late result after a
    # cancel / destroy is dropped, a full table refuses, and the blocking calls
    # wait for their own goal while forwarding the rest. A RUN: all behaviour.
    test -f packages/api/nros-cpp/tests/compile/action_future_keying_runtime.cpp || { \
        echo "ERROR: action_future_keying_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - action futures keyed by goal: out-of-order, executor dispatch, two clients, late / full (runtime, issue 2011)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/action_future_keying_runtime \
        packages/api/nros-cpp/tests/compile/action_future_keying_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/action_future_keying_runtime
    # issue 2027 -- the rest of upstream's goal-handle API and the goal-slot
    # leak: async_get_result / async_cancel_goal (+ cancel_all / cancel_before)
    # return std::shared_futures that spin_until_future_complete + get()
    # complete; ServerGoalHandle::execute() after ACCEPT_AND_DEFER (and the
    # server executing ACCEPT_AND_EXECUTE itself); and more than
    # MAX_CONCURRENT_GOALS abandoned futures still leave the client able to send.
    # Negative control, measured: the future's forget hook made a no-op -> the
    # leak checks fail (the fifth goal is refused).
    # issue 2027 -- and a staged FEEDBACK frame decodes to its payload and goal
    # id on the C++ polling client and the callback client. Negative control,
    # measured: PollingActionClient decoding feedback from byte 0 (issue 2014's
    # defect) -> failures.
    # issue 2034 -- the EXECUTOR's spin takes the callback tier's cancel replies:
    # six cancels only spun for are all sent (slots freed), unclaimed codes are
    # kept for try_recv_cancel_response (oldest first, CANCEL_STASH_CAP), and an
    # async_cancel_goal callback + future complete inside the spin, unpolled.
    # Negative control, measured: `cancel_response_callback: None` restored in
    # nros-cpp's action.rs -> failures (the fifth cancel is refused).
    for _tu in action_goal_handle_api_runtime action_feedback_decode_runtime action_cancel_reply_spin_runtime; do
        test -f "packages/api/nros-cpp/tests/compile/$_tu.cpp" || { \
            echo "ERROR: $_tu.cpp is MISSING -- this check would pass on absence." >&2; \
            exit 1; \
        }
    done
    echo "  - rclcpp_action goal handles: async_get_result / async_cancel_*, execute(), no slot leak (runtime, issue 2027)"
    echo "  - action feedback decodes to payload + goal id on the polling and callback clients (runtime, issue 2027)"
    echo "  - action cancel replies taken by the spin: slots freed, futures + callbacks fed, stash kept (runtime, issue 2034)"
    for _tu in action_goal_handle_api_runtime action_feedback_decode_runtime action_cancel_reply_spin_runtime; do
        "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/core/nros-rmw-abi/include \
            -Ipackages/platform/nros-platform-api/include \
            -Ipackages/api/nros-c/tests/run \
            -o "$gen/nros-cpp-tests-runtime/$_tu" \
            "packages/api/nros-cpp/tests/compile/$_tu.cpp" \
            "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
            "$nros_cpp_lib" -lpthread -ldl -lm
        "$gen/nros-cpp-tests-runtime/$_tu"
    done
    # phase-579 W4 -- <nros/device.hpp>: a C++ node drives a worker and a
    # source with C tables through the C API executor its executor carries
    # (one owner per table, results with both capture times, busy refused,
    # items in order). Same stub backend and archive as the action probes.
    test -f packages/api/nros-cpp/tests/compile/device_stage_source_runtime.cpp || { \
        echo "ERROR: device_stage_source_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - the C++ device API drives a worker and a source through the Rust device logic (runtime, phase-579 W4)"
    "$_cxx" -std=c++14 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime/device_stage_source_runtime" \
        packages/api/nros-cpp/tests/compile/device_stage_source_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime/device_stage_source_runtime"
    # issue 2014 -- the POLLING action client decodes a get_result reply's
    # fields from byte 8 (`[encap][status][pad -> 8][fields]`), the offset every
    # dispatch path shares (`nros_node::action_frame`); it skipped 5. A RUN: the
    # property is the bytes that come back.
    test -f packages/api/nros-cpp/tests/compile/polling_action_result_offset_runtime.cpp || { \
        echo "ERROR: polling_action_result_offset_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - polling action client: get_result payload decoded from byte 8 (runtime, issue 2014)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/polling_action_result_offset_runtime \
        packages/api/nros-cpp/tests/compile/polling_action_result_offset_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/polling_action_result_offset_runtime
    # ...and WITHOUT the hosted surface `Future::get()` is refused, naming
    # `try_take` (no `<memory>`, no allocator). Grepped for both, because an
    # include typo also fails to compile.
    _cfg=packages/api/nros-cpp/tests/compile/client_future_get_freestanding_probe.cpp
    test -f "$_cfg" || { echo "ERROR: $_cfg is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - Future::get() is REFUSED without NROS_CPP_STD (issue 1996)"
    # shellcheck source=scripts/lib/grep-q.sh
    source scripts/lib/grep-q.sh
    mkdir -p tmp
    if "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" -I"$cgen" \
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        "$_cfg" 2>tmp/refuse-future-get-freestanding.log; then
        echo "ERROR: $_cfg COMPILED -- Future::get() was accepted with no allocator." >&2
        exit 1
    fi
    for _needle in "REFUSED by nano-ros" "try_take"; do
        nros_grep_q "$_needle" tmp/refuse-future-get-freestanding.log && _rc=0 || _rc=$?
        if [ "$_rc" -ne 0 ]; then
            echo "ERROR: $_cfg failed WITHOUT '$_needle' -- it broke for another reason." >&2
            echo "       See tmp/refuse-future-get-freestanding.log" >&2
            exit 1
        fi
    done
    # ...and FutureAndRequestId::share() is refused the same way (issue 2037):
    # a SharedFutureAndRequestId is a std::shared_future over a std::promise.
    _cfg=packages/api/nros-cpp/tests/compile/client_share_freestanding_probe.cpp
    test -f "$_cfg" || { echo "ERROR: $_cfg is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - FutureAndRequestId::share() is REFUSED without NROS_CPP_STD (issue 2037)"
    if "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" -I"$cgen" \
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        "$_cfg" 2>tmp/refuse-client-share-freestanding.log; then
        echo "ERROR: $_cfg COMPILED -- share() was accepted with no std::promise." >&2
        exit 1
    fi
    for _needle in "REFUSED by nano-ros" "FutureAndRequestId::share()"; do
        nros_grep_q "$_needle" tmp/refuse-client-share-freestanding.log && _rc=0 || _rc=$?
        if [ "$_rc" -ne 0 ]; then
            echo "ERROR: $_cfg failed WITHOUT '$_needle' -- it broke for another reason." >&2
            echo "       See tmp/refuse-client-share-freestanding.log" >&2
            exit 1
        fi
    done
    # phase-488 — the STOCK rclcpp examples (ros2/examples, humble + jazzy),
    # ported with the fewest edits and kept beside the verbatim originals, so a
    # header change that breaks a stock line shows as a count, not as a user's
    # bug report. Three checks: the per-example edit count still matches
    # `edits.json` (either direction fails), every ported file COMPILES and
    # LINKS against `libnros_cpp.a` + the stub backend, and every one BOOTS:
    # init, session, entity creation and its spin, still alive at 3 s (143, or 137) or
    # finished on its own (0). A failed create aborts (134), which is the
    # regression the run exists to catch. The message headers are the codegen
    # SHAPE with stub FFI bodies (`rclcpp-examples/msgs/`).
    _rx=packages/api/nros-cpp/tests/compile/rclcpp-examples
    echo "  - stock rclcpp examples: edit counts, compile + link + boot on the stub backend (phase-488)"
    python3 "$_rx/edit_count.py" --check
    mkdir -p "$gen/nros-cpp-tests-runtime/rclcpp-examples"
    "$_cxx" -std=c++17 -c \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime/rclcpp-examples/stub_backend_registration.o" \
        "$_rx/stub_backend_registration.cpp"
    _rx_n=0
    for _src in "$_rx"/ported/*.cpp; do
        _ex="$(basename "$_src" .cpp)"
        _bin="$gen/nros-cpp-tests-runtime/rclcpp-examples/$_ex"
        "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -I"$_rx/msgs" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            -o "$_bin" "$_src" \
            "$gen/nros-cpp-tests-runtime/rclcpp-examples/stub_backend_registration.o" \
            "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
            "$nros_cpp_lib" -lpthread -ldl -lm
        _rx_n=$((_rx_n + 1))
    done
    test "$_rx_n" -gt 0 || { echo "ERROR: no ported rclcpp example compiled -- this check would pass on absence." >&2; exit 1; }
    # Boot all of them, judged by one script with its own negative control.
    _rx_names=()
    for _src in "$_rx"/ported/*.cpp; do _rx_names+=("$(basename "$_src" .cpp)"); done
    scripts/check-rclcpp-examples-boot.sh "$gen/nros-cpp-tests-runtime/rclcpp-examples" "${_rx_names[@]}"
    # phase-488 W3 -- the hosted surface a stock ROS 2 package spells, found by
    # porting Autoware's `autoware_external_cmd_selector`: grouped four-argument
    # subscriptions, a stateful `std::bind` / capturing-lambda service handler
    # (its capture held by the entry, destroyed once), `rmw_qos_profile_*`, an
    # ignorable `publish()` under `-Werror`, `diagnostic_updater::Updater`'s own
    # timer, and the component factory. A RUN; then the generated component main
    # (`cmake/NanoRosComponentMain.cmake`, which declares the class without its
    # header) is LINKED against the same file built as a component only.
    _ps=packages/api/nros-cpp/tests/compile/ament_port_surface_runtime.cpp
    test -f "$_ps" || { echo "ERROR: $_ps is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - the hosted surface a stock ROS 2 package uses; the generated component main links (runtime, phase-488)"
    _ps_flags=(-std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti -Wall -Wextra -Werror
        -I"$cppgen" -I"$cgen"
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include
        -Ipackages/core/nros-rmw-abi/include -Ipackages/platform/nros-platform-api/include
        -Ipackages/api/nros-c/tests/run -Ipackages/api/nros-diagnostic-updater/include
        -Ipackages/api/nros-cpp/tests/compile/port-surface-msgs)
    "$_cxx" "${_ps_flags[@]}" -o "$gen/nros-cpp-tests-runtime"/ament_port_surface_runtime "$_ps" \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/ament_port_surface_runtime
    # GitHub #7083 -- Autoware's debug-utility publisher call sites, upstream's
    # text: `get_gid()` returning `const rmw_gid_t&` keyed in a map (two
    # publishers, two entries), and the zero-argument `get_subscription_count()`
    # answering the graph's count or 1 where the graph cannot be read. A RUN.
    _awp=packages/api/nros-cpp/tests/compile/autoware_publisher_call_sites_runtime.cpp
    test -f "$_awp" || { echo "ERROR: $_awp is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - Autoware's publisher call sites: get_gid() and get_subscription_count() (runtime, GitHub #7083)"
    "$_cxx" "${_ps_flags[@]}" -Ipackages/api/nros-cpp/tests/compile/autoware-utils-msgs \
        -o "$gen/nros-cpp-tests-runtime"/autoware_publisher_call_sites_runtime "$_awp" \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/autoware_publisher_call_sites_runtime
    # GitHub #7083 -- a publisher's `SharedPtr` copies (Autoware's TimeKeeper
    # keeps one): copies share one publisher, the last one destroys it, and a
    # count raced from four threads lands where it started. A RUN.
    _sp=packages/api/nros-cpp/tests/compile/shared_publisher_runtime.cpp
    test -f "$_sp" || { echo "ERROR: $_sp is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - a publisher's SharedPtr copies; the last copy destroys it; the count is thread-safe (runtime)"
    "$_cxx" "${_ps_flags[@]}" -o "$gen/nros-cpp-tests-runtime"/shared_publisher_runtime "$_sp" \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/shared_publisher_runtime
    # GitHub #6969 -- a subscription in a callback group not added to the
    # executor is one nothing dispatches, read with `sub->take(msg, info)`; a
    # take() on a dispatched one is false and said once at error level.
    _stu=packages/api/nros-cpp/tests/compile/subscription_take_unadded_group_runtime.cpp
    test -f "$_stu" || { echo "ERROR: $_stu is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - a subscription nothing dispatches is read with take() (runtime, GitHub #6969)"
    "$_cxx" "${_ps_flags[@]}" -o "$gen/nros-cpp-tests-runtime"/subscription_take_unadded_group_runtime "$_stu" \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/subscription_take_unadded_group_runtime
    # GitHub #6969 -- autoware_utils_rclcpp's polling_subscriber.hpp and
    # parameter.hpp, UNMODIFIED, driven through all three polling policies. With
    # exceptions, as an ament package builds: the header throws on depth > 1.
    # `-Wno-unused-lambda-capture` is for the upstream copy alone, which is never
    # edited: its InterProcessPollingSubscriber constructor passes
    # `[node](...) { assert(false); }`, a capture upstream itself never reads,
    # and clang's `-Wall` refuses it under `-Werror` (gcc has no such warning).
    _awu=packages/api/nros-cpp/tests/compile/autoware_utils_polling_runtime.cpp
    test -f "$_awu" || { echo "ERROR: $_awu is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - autoware_utils_rclcpp's polling subscriber, unmodified (runtime, GitHub #6969)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -Wall -Wextra -Werror -Wno-unused-lambda-capture \
        -I"$cppgen" -I"$cgen" \
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -Ipackages/api/nros-cpp/tests/compile/autoware-utils-upstream \
        -o "$gen/nros-cpp-tests-runtime"/autoware_utils_polling_runtime "$_awu" \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/autoware_utils_polling_runtime
    # GitHub #7067 (RFC-0156) -- nano-ros's tf2 port: upstream Autoware's tf2
    # call sites, as upstream writes them, built and RUN against known values
    # (the same checks pass against ROS Humble's own tf2, measured), then
    # parsed for a freestanding target: `-ffreestanding`, and `-nostdinc++`
    # against both minimal libcpp shims. First, the carried upstream files are
    # still upstream's.
    python3 scripts/check-ported-upstream.py
    _tf2_inc=(-Ipackages/api/nros-tf2/include -Ipackages/api/nros-tf2-geometry-msgs/include
        -Ipackages/api/nros-cpp/tests/compile/tf2-msgs -Ipackages/api/nros-cpp/tests/compile)
    for _tf2_f in tf2_port_runtime.cpp tf2_freestanding_probe.cpp tf2_upstream_call_sites.hpp; do
        test -f "packages/api/nros-cpp/tests/compile/$_tf2_f" || { echo "ERROR: $_tf2_f is MISSING -- this check would pass on absence." >&2; exit 1; }
    done
    echo "  - Autoware's tf2 call sites compute upstream's values on nano-ros's tf2 port (runtime, GitHub #7067)"
    "$_cxx" -std=c++17 -Wall -Wextra -Werror "${_tf2_inc[@]}" \
        -o "$gen/nros-cpp-tests-runtime"/tf2_port_runtime \
        packages/api/nros-cpp/tests/compile/tf2_port_runtime.cpp -lm
    "$gen/nros-cpp-tests-runtime"/tf2_port_runtime
    echo "  - nano-ros's tf2 port parses freestanding: -ffreestanding, and -nostdinc++ on the ThreadX and Zephyr shims (GitHub #7067)"
    for _tf2_arm in "" "packages/boards/nros-board-threadx-qemu-riscv64/cxx-compat" "zephyr/cxx-compat"; do
        _tf2_shim=()
        if [ -n "$_tf2_arm" ]; then _tf2_shim=(-nostdinc++ -isystem "$_tf2_arm"); fi
        "$_cxx" -std=c++14 -ffreestanding -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
            "${_tf2_shim[@]}" "${_tf2_inc[@]}" -fsyntax-only \
            packages/api/nros-cpp/tests/compile/tf2_freestanding_probe.cpp \
            || { echo "check-cpp: the tf2 port does not parse freestanding (${_tf2_arm:-host libstdc++})" >&2; exit 1; }
    done
    # GitHub #7069 / #7075 (RFC-0156 D5) -- `angles` and `tl_expected`, each
    # upstream's header mirrored without the non-freestanding includes. The
    # runtime checks pass against ROS Humble's own headers too (measured);
    # here they run against nano-ros's, then each header parses freestanding.
    _pl_inc=(-Ipackages/api/nros-angles/include -Ipackages/api/nros-tl-expected/include)
    for _pl in angles tl_expected; do
        for _pl_f in "${_pl}_port_runtime.cpp" "${_pl}_freestanding_probe.cpp"; do
            test -f "packages/api/nros-cpp/tests/compile/$_pl_f" || { echo "ERROR: $_pl_f is MISSING -- this check would pass on absence." >&2; exit 1; }
        done
        echo "  - nano-ros's $_pl computes upstream's values, and parses freestanding (GitHub #7069 / #7075)"
        "$_cxx" -std=c++17 -Wall -Wextra -Werror "${_pl_inc[@]}" \
            -o "$gen/nros-cpp-tests-runtime/${_pl}_port_runtime" \
            "packages/api/nros-cpp/tests/compile/${_pl}_port_runtime.cpp" -lm
        "$gen/nros-cpp-tests-runtime/${_pl}_port_runtime"
        for _pl_arm in "" "packages/boards/nros-board-threadx-qemu-riscv64/cxx-compat" "zephyr/cxx-compat"; do
            _pl_shim=()
            if [ -n "$_pl_arm" ]; then _pl_shim=(-nostdinc++ -isystem "$_pl_arm"); fi
            "$_cxx" -std=c++14 -ffreestanding -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
                "${_pl_shim[@]}" "${_pl_inc[@]}" -fsyntax-only \
                "packages/api/nros-cpp/tests/compile/${_pl}_freestanding_probe.cpp" \
                || { echo "check-cpp: $_pl does not parse freestanding (${_pl_arm:-host libstdc++})" >&2; exit 1; }
        done
    done
    # GitHub #7074 (RFC-0156) -- Eigen 3.4.0, the submodule at
    # third-party/eigen/eigen, as Autoware uses it. Run twice: upstream's
    # defaults, then the embedded configuration with assertions ON, where
    # EIGEN_NO_MALLOC turns any heap allocation into a failed assertion.
    test -f packages/api/nros-cpp/tests/compile/eigen_port_runtime.cpp || { echo "ERROR: eigen_port_runtime.cpp is MISSING -- this check would pass on absence." >&2; exit 1; }
    # GitHub #7863 -- `[source.eigen]` is store-first: the tree is located.
    _eigen="$(nros_locate_source eigen)" || _eigen=""
    test -n "$_eigen" && test -f "$_eigen/Eigen/Core" || { echo "ERROR: no Eigen source tree (nros setup --source eigen)." >&2; exit 1; }
    echo "  - Eigen 3.4.0 computes the expected values, and allocates nothing in fixed-size use (GitHub #7074)"
    for _e3_defs in "" "-DEIGEN_NO_MALLOC -DEIGEN_DONT_VECTORIZE -DEIGEN_NO_IO"; do
        # shellcheck disable=SC2086 # the defines are words
        "$_cxx" -std=c++17 -O2 -Wall -Wextra -Werror $_e3_defs -isystem "$_eigen" \
            -o "$gen/nros-cpp-tests-runtime/eigen_port_runtime" \
            packages/api/nros-cpp/tests/compile/eigen_port_runtime.cpp
        "$gen/nros-cpp-tests-runtime/eigen_port_runtime"
    done
    # GitHub #7070 (RFC-0156) -- tf2_eigen on that Eigen: Autoware's call sites
    # (transformToEigen(...).matrix().cast<float>(), fromMsg(Pose, Affine3d), ...)
    # and every kept conversion's round trip, in the same two configurations.
    # The checks pass against ROS Humble's own tf2_eigen too (measured).
    test -f packages/api/nros-cpp/tests/compile/tf2_eigen_port_runtime.cpp || { echo "ERROR: tf2_eigen_port_runtime.cpp is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - nano-ros's tf2_eigen computes upstream's values at Autoware's call sites (GitHub #7070)"
    _tfe_inc=(-Ipackages/api/nros-tf2/include -Ipackages/api/nros-tf2-eigen/include
        -Ipackages/api/nros-cpp/tests/compile/tf2-msgs -isystem "$_eigen")
    for _e3_defs in "" "-DEIGEN_NO_MALLOC -DEIGEN_DONT_VECTORIZE -DEIGEN_NO_IO"; do
        # shellcheck disable=SC2086 # the defines are words
        "$_cxx" -std=c++17 -O2 -Wall -Wextra -Werror $_e3_defs "${_tfe_inc[@]}" \
            -o "$gen/nros-cpp-tests-runtime/tf2_eigen_port_runtime" \
            packages/api/nros-cpp/tests/compile/tf2_eigen_port_runtime.cpp -lm
        "$gen/nros-cpp-tests-runtime/tf2_eigen_port_runtime"
    done
    # issue 2081 -- the three-argument handler's request header carries the
    # request id the backend's take_request_with_info slot reported (a frame-
    # lent function pointer and an arena-captured lambda), zero when none.
    # Negative control, measured: `serve_lent` ignoring its id fails the
    # header-only service_shared_ptr_handler_runtime above, which runs first.
    _rh=packages/api/nros-cpp/tests/compile/service_request_header_runtime.cpp
    test -f "$_rh" || { echo "ERROR: $_rh is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - rclcpp's three-argument service handler gets the request id (runtime, issue 2081)"
    "$_cxx" "${_ps_flags[@]}" -o "$gen/nros-cpp-tests-runtime"/service_request_header_runtime "$_rh" \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/service_request_header_runtime
    cmake -DPLUGIN=demo::Selector -DEXECUTABLE=selector \
        -DOUT="$gen/nros-cpp-tests-runtime/selector_component_main.cpp" -P cmake/NanoRosComponentMain.cmake
    "$_cxx" "${_ps_flags[@]}" -DNROS_PORT_SURFACE_COMPONENT_ONLY=1 \
        -o "$gen/nros-cpp-tests-runtime"/selector_component \
        "$gen/nros-cpp-tests-runtime/selector_component_main.cpp" "$_ps" \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o "$nros_cpp_lib" -lpthread -ldl -lm
    # issue 2053 -- `diagnostic_updater`'s task classes. A RUN: a
    # `FrequencyStatus` ticked by a timer reports OK inside its band and WARN
    # on either side of it, a `TimeStampStatus` judges a stale stamp, and
    # `Updater::add(DiagnosticTask&)` runs the task on a publish. Negative
    # controls, measured: the too-low branch made dead -> the under-band case
    # fails; `add(DiagnosticTask&)` made a no-op -> the updater case fails.
    _dt=packages/api/nros-cpp/tests/compile/diagnostic_tasks_runtime.cpp
    test -f "$_dt" || { echo "ERROR: $_dt is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - diagnostic_updater's FrequencyStatus / TimeStampStatus / Heartbeat report upstream's levels (runtime, issue 2053)"
    "$_cxx" "${_ps_flags[@]}" -o "$gen/nros-cpp-tests-runtime"/diagnostic_tasks_runtime "$_dt" \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/diagnostic_tasks_runtime
    # issue 2054 -- upstream's `rmw_qos_profile_t` on the std surface: named,
    # copied from a constant, edited field by field, turned into a `QoS` and
    # read back. Every value claim is a static_assert, so compiling is the check.
    _rq=packages/api/nros-cpp/tests/compile/rmw_qos_profile_type.cpp
    test -f "$_rq" || { echo "ERROR: $_rq is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - rmw_qos_profile_t has upstream's fields and values, and converts to and from QoS (issue 2054)"
    "$_cxx" "${_ps_flags[@]}" -fsyntax-only "$_rq"
    # GitHub #6930 -- every constructor shape `RCLCPP_COMPONENTS_REGISTER_NODE`
    # accepts: the macro defines the image entry's factory, a non-template
    # function compiled wherever the macro is used, so a shape it cannot
    # construct fails a plain hosted build that never builds an image. Hosted
    # (the four shapes, `Class(std::string)` included) and freestanding (three);
    # the negative control is a class with none, which must not compile.
    _cf=packages/api/nros-cpp/tests/compile/component_factory_shapes.cpp
    test -f "$_cf" || { echo "ERROR: $_cf is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - every constructor shape a registered component may have builds its image factory, hosted and freestanding"
    "$_cxx" "${_ps_flags[@]}" -fsyntax-only "$_cf"
    "$_cxx" -std=c++17 -ffreestanding -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
        -I"$cppgen" -I"$cgen" -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include -Ipackages/platform/nros-platform-api/include \
        -fsyntax-only "$_cf"
    # The control must fail with the factory's own refusal, hosted and
    # freestanding: an unrelated error would satisfy an exit code alone.
    _cf_free=(-std=c++17 -ffreestanding -fno-exceptions -fno-rtti
        -I"$cppgen" -I"$cgen" -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include
        -Ipackages/core/nros-rmw-abi/include -Ipackages/platform/nros-platform-api/include)
    for _mode in hosted freestanding; do
        if [ "$_mode" = hosted ]; then _cf_flags=("${_ps_flags[@]}"); else _cf_flags=("${_cf_free[@]}"); fi
        _cf_rc=0
        _cf_out="$("$_cxx" "${_cf_flags[@]}" -DNROS_PROBE_NO_SHAPE -fsyntax-only "$_cf" 2>&1)" || _cf_rc=$?
        if [ "$_cf_rc" -eq 0 ] || [[ "$_cf_out" != *"a component class needs a constructor the image entry can call"* ]]; then
            echo "ERROR: ($_mode) a component class with no constructor the entry can call was not refused by the factory's own static_assert:" >&2
            printf '%s\n' "$_cf_out" | head -20 >&2
            exit 1
        fi
    done
    # issue 1456 — an `rclcpp`-shape component's IDENTITY. The shape constructs
    # its own node, so the launch-declared name and namespace reach it only
    # through the `NodeHandle` the entry hands it; before the fix they reached
    # it not at all, and the component named itself at the root while a
    # `configure`-shape sibling in the same image sat under the launch
    # namespace. A RUN because every shape of that defect compiles: the
    # question is what the created node ANSWERS, which only a created node can
    # say. Same stub backend, same reason — a node needs an executor and an
    # executor needs a session; no router, no wire.
    echo "  - an rclcpp-shape component takes the launch identity, and keeps its class's default without one (runtime, issue 1456)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/node_launch_identity_runtime \
        packages/api/nros-cpp/tests/compile/node_launch_identity_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/node_launch_identity_runtime
    # issue 1854 -- the same shape's QoS override TABLE. The component creates
    # its entities in its constructor, so the entry has no gap to call
    # `set_qos_overrides` in; the table rides on the handle instead, and must
    # be on the node by the time the derived constructor body runs. A RUN for
    # 1456's reason: every shape of the defect compiles.
    echo "  - an rclcpp-shape component holds its handle's QoS override table before its constructor body runs (runtime, issue 1854)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/node_qos_overrides_runtime \
        packages/api/nros-cpp/tests/compile/node_qos_overrides_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/node_qos_overrides_runtime
    # issue 1473 — "the caller named no namespace" has ONE meaning across the
    # two C++ node-create entry points, and it is not "the root". A RUN on an
    # executor opened at a NON-ROOT namespace, because on a root executor
    # inherit and root are the same value and every shape of this defect
    # passes. Same stub backend, same reason.
    echo "  - an unset namespace inherits the executor's through BOTH node-create entry points, and an explicit \"/\" still reaches the root (runtime, issue 1473)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/node_unset_namespace_runtime \
        packages/api/nros-cpp/tests/compile/node_unset_namespace_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/node_unset_namespace_runtime
    # phase-476 W0 — destroying a C++ node releases the arena entries it
    # registered, and only those. A capture in the arena usually holds the
    # node's `this`, so an entry that outlived its node dispatched into freed
    # memory. Observed as the stub backend's live-entity count falling.
    echo "  - destroying a C++ node releases its own arena entries and no other node's (runtime, phase-476 W0)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/node_destroy_releases_entries_runtime \
        packages/api/nros-cpp/tests/compile/node_destroy_releases_entries_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/node_destroy_releases_entries_runtime
    # issue 1993 — the five Tier-1 C++ status-event setters register through
    # nros-c's slot table with their deadline, fire the user callback with the
    # entity's storage (the NEW storage after a move), refuse without backend
    # support, and a late fire after destroy is a no-op.
    echo "  - the five Tier-1 C++ status-event setters reach the backend (runtime, issue 1993)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/status_event_setters_runtime \
        packages/api/nros-cpp/tests/compile/status_event_setters_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/status_event_setters_runtime
    # #6589 — a C++ polling subscription tells the backend its receive
    # size at creation: M's bound through `PollSubscription<M>`, 0 for an
    # unbounded type, the caller's number through explicit options.
    echo "  - a polling subscription's receive hint reaches the backend (runtime, #6589)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/poll_subscription_rx_hint_runtime \
        packages/api/nros-cpp/tests/compile/poll_subscription_rx_hint_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/poll_subscription_rx_hint_runtime
    # issue 2123 — `nros_cpp_init_multi` hands EACH session its own RMW
    # properties (`NrosCppSessionSpec::properties`, a bridged domain's file
    # lowered on the host), read back from the stub's per-session record:
    # three specs, three different tables (one empty), plus the NULL-rows and
    # oversized refusals. Negative control, measured: the spec's rows dropped
    # (`properties: &[]` restored) -> 5 failures; every spec handed the FIRST
    # spec's rows -> 3 failures.
    echo "  - nros_cpp_init_multi gives each session its own RMW properties (runtime, issue 2123)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime"/init_multi_session_properties_runtime \
        packages/api/nros-cpp/tests/compile/init_multi_session_properties_runtime.cpp \
        "$gen/nros-cpp-tests-runtime"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime"/init_multi_session_properties_runtime
    # issue #6201 — `rclcpp::can::Bus` (rclcpp/can.hpp) over the CAN frame driver,
    # header-only and C++14, so it needs no nros-cpp archive: once against the
    # C mock backend (open, the C header's frame check deciding each send, a
    # batch stopping at its first bad frame, FD reopen, send after close), and
    # once against the board's weak fail-loud defaults (open reports ENOTSUP,
    # which `Status::no_backend()` names).
    echo "  - rclcpp::can::Bus over the CAN frame driver: mock and no-backend (runtime, issue #6201)"
    test -f packages/api/nros-cpp/tests/compile/can_bus_runtime.cpp || { \
        echo "ERROR: can_bus_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -c \
        -Ipackages/platform/nros-platform-api/include \
        -o "$gen/nros-cpp-tests-runtime"/can_census_mock.o \
        packages/drivers/can/nros-can-mock/c/census_mock.c
    cc -std=c11 -Wall -Wextra -c \
        -Ipackages/platform/nros-platform-api/include \
        -o "$gen/nros-cpp-tests-runtime"/can_unsupported.o \
        packages/boards/nros-board-common/c/nros_board_can_unsupported.c
    for _variant in mock none; do
        _obj="$gen/nros-cpp-tests-runtime"/can_census_mock.o
        _def=""
        if [ "$_variant" = none ]; then
            _obj="$gen/nros-cpp-tests-runtime"/can_unsupported.o
            _def="-DNROS_CAN_TEST_NO_BACKEND"
        fi
        "$_cxx" -std=c++14 -fno-exceptions -fno-rtti -Wall -Wextra -Werror $_def \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/platform/nros-platform-api/include \
            -o "$gen/nros-cpp-tests-runtime"/can_bus_runtime_$_variant \
            packages/api/nros-cpp/tests/compile/can_bus_runtime.cpp "$_obj"
        "$gen/nros-cpp-tests-runtime"/can_bus_runtime_$_variant
    done
    echo "cpp-runtime: OK"

# The C++ probes that need their own feature-shape archive (`bridge`,
# `trace-callbacks`, `param-services`), with the runtime probes that sit
# among them and the timer-arena probe. Split out of `cpp` (issue 2683).
[private]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#5763")]
cpp-runtime-scoped:
    #!/usr/bin/env bash
    set -e
    # issue 3016 -- the C++ compiler, selectable so a clang lane runs the
    # same TUs (`NROS_CHECK_CXX=clang++`); `c++` when unset.
    _cxx="${NROS_CHECK_CXX:-c++}"
    # Writes only into the dir it creates, so a fresh tree holds (read from
    # the recipe, not the disk).
    python3 scripts/lib/cpp_gate_own_dirs.py cpp-runtime-scoped
    # The shared head of the four `cpp-*` gates; its rationale is
    # written once, in `cpp-runtime`.
    source scripts/build/cargo.sh
    gen_cyclone_embedded="$(nros_scoped_target_dir check-cpp-cyclone-embedded)"
    gen_clippy_zenoh="$(nros_scoped_target_dir check-cpp-clippy-zenoh)"
    pe_dir="$(nros_scoped_target_dir check-cpp-param-services)"
    br_dir="$(nros_scoped_target_dir check-cpp-bridge)"
    trc_dir="$(nros_scoped_target_dir check-cpp-trace)"
    gen="$(nros_scoped_target_dir check-cpp)"
    export CARGO_TARGET_DIR="$gen"
    placed="$gen/placed"
    cgen="$(nros_locate_artifact c-include --placed-dir "$placed")"
    cppgen="$(nros_locate_artifact cpp-include --placed-dir "$placed")"
    nros_cargo_placed "$placed" nros-cpp nros-c -- build -p nros-c -p nros-cpp --no-default-features --features "{{C_API_SHIPPED_FEATURES}}" --quiet
    # profile-literal-ok: unprofiled: the archive is from the plain `cargo build`
    # above, so `target/debug/` IS its derived output dir.
    nros_cpp_lib="$gen/debug/libnros_cpp.a"
    mkdir -p "$gen/nros-cpp-tests-runtime-scoped"
    echo "Checking C++ runtime probes on their own feature shapes..."
    # The stub RMW backend the runtime probes link, compiled HERE: each `cpp-*`
    # gate owns its own test dir, so none reads an object another is writing.
    test -f packages/api/nros-c/tests/run/stub_rmw_backend.c || { \
        echo "ERROR: stub_rmw_backend.c is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    cc -std=c11 -Wall -Wextra -Wmissing-prototypes -D_GNU_SOURCE -c \
        -I"$cgen" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -o "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o \
        packages/api/nros-c/tests/run/stub_rmw_backend.c
    # issue 2123 -- the C reader of the same rows: `rclc_init_multi`, which
    # lives in `nros-bridge` and reaches a C or C++ binary only through
    # `nros-cpp`'s `bridge` feature, so it needs its own archive shape in its
    # own target dir (one dir per feature shape, as the `param-services` build
    # below). Same three cases as the C++ probe, compiled as C by `cc`.
    # Negative controls, measured: the spec's rows dropped
    # (`.properties(&[])`) -> 5 failures; every spec handed the FIRST spec's
    # rows (`&props[0]`) -> 3 failures.
    test -f packages/api/nros-cpp/tests/compile/rclc_init_multi_session_properties_runtime.c || { \
        echo "ERROR: rclc_init_multi_session_properties_runtime.c is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - rclc_init_multi gives each session its own RMW properties (runtime, issue 2123)"
    CARGO_TARGET_DIR="$br_dir" \
        nros_cargo_placed "$br_dir/placed" nros-cpp nros-c -- build -p nros-cpp \
        --no-default-features --features "{{C_API_SHIPPED_FEATURES}},bridge" --quiet
    # profile-literal-ok: unprofiled: a plain `cargo build`, so `<dir>/debug/` IS
    # its derived output dir.
    br_lib="$br_dir/debug/libnros_cpp.a"
    cc -std=c11 -Wall -Wextra -Werror \
        -I"$(nros_locate_artifact c-include --placed-dir "$br_dir/placed")" \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime-scoped"/rclc_init_multi_session_properties_runtime \
        packages/api/nros-cpp/tests/compile/rclc_init_multi_session_properties_runtime.c \
        "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o \
        "$br_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/rclc_init_multi_session_properties_runtime
    # issue 2641 -- rclcpp::trace_marker reaches the sink the C seam installed,
    # and an executor id (16-27) is refused. Its own archive shape
    # (`trace-callbacks`), in its own target dir, as the bridge build above.
    test -f packages/api/nros-cpp/tests/compile/trace_marker_runtime.cpp || { \
        echo "ERROR: trace_marker_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - rclcpp::trace_marker reaches the installed sink; an executor id is refused (runtime, issue 2641)"
    CARGO_TARGET_DIR="$trc_dir" \
        nros_cargo_placed "$trc_dir/placed" nros-cpp nros-c -- build -p nros-cpp \
        --no-default-features --features "{{C_API_SHIPPED_FEATURES}},trace-callbacks" --quiet
    # profile-literal-ok: unprofiled: a plain `cargo build`, so `<dir>/debug/` IS
    # its derived output dir.
    trc_lib="$trc_dir/debug/libnros_cpp.a"
    "$_cxx" -std=c++14 -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
        -I"$(nros_locate_artifact cpp-include --placed-dir "$trc_dir/placed")" \
        -I"$(nros_locate_artifact c-include --placed-dir "$trc_dir/placed")" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        -o "$gen/nros-cpp-tests-runtime-scoped"/trace_marker_runtime \
        packages/api/nros-cpp/tests/compile/trace_marker_runtime.cpp \
        "$trc_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/trace_marker_runtime
    # issue 2023 — a served C++ node PUBLISHES `/parameter_events`: the
    # start-up event, then one frame per set / declare / undeclare, each naming
    # the node's FQN, read back from the stub's last published payload. Needs a
    # SECOND `nros-cpp` shape (the shipped set has no parameter store), in its
    # OWN target dir for the reason the C lane's `param-services` build gives:
    # the per-build sizes headers are a build-script side effect, so one dir
    # per feature shape keeps header and archive one build. Negative control,
    # measured: `start_parameter_events_for_served_node` made a no-op -> 13
    # failures. phase-488: a 12-declare burst with no spin publishes 12;
    # measured, the shim's `flush_events` made a no-op -> that case fails.
    test -f packages/api/nros-cpp/tests/compile/parameter_events_runtime.cpp || { \
        echo "ERROR: parameter_events_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - a served C++ node publishes /parameter_events on start-up, set, declare, undeclare (runtime, issue 2023)"
    # Issue 1824 -- the config headers are placed from this build's own
    # `$OUT_DIR` and asked for by `--placed-dir`; there is no target-dir mirror
    # to read beside the archive any more (D4).
    CARGO_TARGET_DIR="$pe_dir" \
        nros_cargo_placed "$pe_dir/placed" nros-cpp nros-c -- build -p nros-cpp \
        --no-default-features --features "{{C_API_SHIPPED_FEATURES}},param-services" --quiet
    # profile-literal-ok: unprofiled: a plain `cargo build`, so `<dir>/debug/` IS
    # its derived output dir.
    pe_lib="$pe_dir/debug/libnros_cpp.a"
    "$_cxx" -std=c++17 -fno-exceptions -fno-rtti \
        -I"$(nros_locate_artifact cpp-include --placed-dir "$pe_dir/placed")" \
        -I"$(nros_locate_artifact c-include --placed-dir "$pe_dir/placed")" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime-scoped"/parameter_events_runtime \
        packages/api/nros-cpp/tests/compile/parameter_events_runtime.cpp \
        "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o \
        "$pe_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/parameter_events_runtime
    # issue 2056 -- upstream's value-object parameter surface on the one store:
    # declare through `ParameterValue` (vectors and a descriptor MESSAGE
    # included), read back a `Parameter`, and a `std::vector<Parameter>` on-set
    # callback that votes on a local write AND on a `~/set_parameters` request
    # staged on the stub backend, seeing the proposed array elements. Same
    # `param-services` archive. Negative controls, measured: the trampoline's
    # `double_array` left NULL -> 6 failures, "the proposed ELEMENTS" and both
    # refusals among them; the handle's destructor made a no-op -> the next
    # write calls the freed handle and the run dies (SIGBUS), so it cannot
    # report ok.
    test -f packages/api/nros-cpp/tests/compile/parameter_value_runtime.cpp || { \
        echo "ERROR: parameter_value_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - ParameterValue / Parameter / a vector on-set callback vote on local and remote writes (runtime, issue 2056)"
    "$_cxx" -std=c++17 -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
        -I"$(nros_locate_artifact cpp-include --placed-dir "$pe_dir/placed")" \
        -I"$(nros_locate_artifact c-include --placed-dir "$pe_dir/placed")" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime-scoped"/parameter_value_runtime \
        packages/api/nros-cpp/tests/compile/parameter_value_runtime.cpp \
        "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o \
        "$pe_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/parameter_value_runtime
    # GitHub #7083 -- the MPC controller's parameter callback in upstream's
    # shape (`rclcpp::Node::OnSetParametersCallbackHandle`, std::bind,
    # `SetParametersResult`): a rejecting callback blocks the write. A RUN.
    _awm=packages/api/nros-cpp/tests/compile/autoware_param_callback_runtime.cpp
    test -f "$_awm" || { echo "ERROR: $_awm is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - the MPC controller's parameter callback, upstream's shape (runtime, GitHub #7083)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
        -I"$(nros_locate_artifact cpp-include --placed-dir "$pe_dir/placed")" \
        -I"$(nros_locate_artifact c-include --placed-dir "$pe_dir/placed")" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -Ipackages/api/nros-cpp/tests/compile/autoware-utils-msgs \
        -o "$gen/nros-cpp-tests-runtime-scoped"/autoware_param_callback_runtime "$_awm" \
        "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o \
        "$pe_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/autoware_param_callback_runtime
    # GitHub #4018 -- a declaration past the store's capacity latches the
    # node's error (NROS_CPP_RET_FULL) and logs the node, the parameter, the
    # capacity and the knob, where it used to return the code default in
    # silence. Same `param-services` archive, filled to its default size.
    _psf=packages/api/nros-cpp/tests/compile/param_store_full_runtime.cpp
    test -f "$_psf" || { echo "ERROR: $_psf is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - declare_parameter past a full store refuses the boot, naming its knob (runtime, #4018)"
    "$_cxx" -std=c++17 -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
        -I"$(nros_locate_artifact cpp-include --placed-dir "$pe_dir/placed")" \
        -I"$(nros_locate_artifact c-include --placed-dir "$pe_dir/placed")" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime-scoped"/param_store_full_runtime "$_psf" \
        "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o \
        "$pe_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/param_store_full_runtime
    # phase-488 -- a generated message has rosidl's `operator==`: the committed
    # C++ golden of the corpus's every-field-shape message, compiled -Werror and
    # run. Negative control, measured: the FixedString overload of
    # `msg_field_eq` made to answer true -> "a fixed string differs" and the
    # string-sequence case fail (2 failures).
    _me=packages/api/nros-cpp/tests/compile/message_equality_runtime.cpp
    test -f "$_me" || { echo "ERROR: $_me is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - a generated message compares field-wise by value (runtime, phase-488)"
    "$_cxx" -std=c++17 -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
        -I"$cppgen" -I"$cgen" \
        -Ipackages/cli/rosidl-codegen/tests/fixtures/fingerprint-corpus/expected/configured \
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        -o "$gen/nros-cpp-tests-runtime-scoped"/message_equality_runtime "$_me" \
        "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/message_equality_runtime
    # phase-488 -- the ament verbs define NROS_AMENT_START_PARAMETER_SERVICES
    # when the runtime carries `param_services`, and the node constructor then
    # serves the parameters, as upstream's does. The port-surface TU again, on
    # this runtime. Negative control, measured: the constructor's call made
    # dead -> "the node serves its parameters with no call of ours" fails.
    echo "  - an ament-built node serves its parameters with no call of ours (runtime, phase-488)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -DNROS_AMENT_START_PARAMETER_SERVICES=1 \
        -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
        -I"$(nros_locate_artifact cpp-include --placed-dir "$pe_dir/placed")" \
        -I"$(nros_locate_artifact c-include --placed-dir "$pe_dir/placed")" \
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run -Ipackages/api/nros-diagnostic-updater/include \
        -Ipackages/api/nros-cpp/tests/compile/port-surface-msgs \
        -o "$gen/nros-cpp-tests-runtime-scoped"/ament_port_surface_param_services \
        packages/api/nros-cpp/tests/compile/ament_port_surface_runtime.cpp \
        "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o "$pe_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/ament_port_surface_param_services
    # GitHub #6934 / #6935 / #6936 -- Autoware's control_command_gate, as the
    # L4 port found it: std::optional / std::isfinite through the umbrella,
    # RCLCPP_ERROR_STREAM_THROTTLE with a std::string operand, and the
    # Updater's diagnostic_updater.period / use_fqn parameters. Upstream code
    # unmodified, inside marked blocks. On this runtime because the Updater
    # declares parameters, which needs the parameter store.
    _ccg=packages/api/nros-cpp/tests/compile/control_command_gate_port_runtime.cpp
    test -f "$_ccg" || { echo "ERROR: $_ccg is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - Autoware control_command_gate's rclcpp surface (runtime, GitHub #6934-#6936)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti -Wall -Wextra -Werror \
        -I"$(nros_locate_artifact cpp-include --placed-dir "$pe_dir/placed")" \
        -I"$(nros_locate_artifact c-include --placed-dir "$pe_dir/placed")" \
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run -Ipackages/api/nros-diagnostic-updater/include \
        -Ipackages/api/nros-cpp/tests/compile/port-surface-msgs \
        -o "$gen/nros-cpp-tests-runtime-scoped"/control_command_gate_port_runtime "$_ccg" \
        "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o "$pe_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/control_command_gate_port_runtime
    # issue 2035 -- NodeOptions().start_parameter_event_publisher(false) turns
    # ONE node's /parameter_events off (Executor::disable_parameter_events_on,
    # the switch C's notify_changed_over_dds reaches): its set publishes
    # nothing, a default node beside it still publishes. Same param-services
    # build. Negative control, measured: the opt-out call in Node's
    # apply_options_ removed -> failures.
    test -f packages/api/nros-cpp/tests/compile/node_options_param_events_runtime.cpp || { \
        echo "ERROR: node_options_param_events_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - NodeOptions::start_parameter_event_publisher(false) silences one node (runtime, issue 2035)"
    "$_cxx" -std=c++17 -fno-exceptions -fno-rtti \
        -I"$(nros_locate_artifact cpp-include --placed-dir "$pe_dir/placed")" \
        -I"$(nros_locate_artifact c-include --placed-dir "$pe_dir/placed")" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime-scoped"/node_options_param_events_runtime \
        packages/api/nros-cpp/tests/compile/node_options_param_events_runtime.cpp \
        "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o \
        "$pe_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/node_options_param_events_runtime
    # issue 2024 -- rclcpp::ParameterEventHandler, the subscribing half: per-
    # parameter callbacks (this node, a relative and an absolute node name; not
    # another node, not a deletion), an event callback decoded into the type it
    # takes, handles that unregister when dropped, a truncated frame dropped.
    # The shipped build: the handler needs no parameter store. Negative
    # control, measured: the node-name match in State::dispatch removed ->
    # failures.
    test -f packages/api/nros-cpp/tests/compile/parameter_event_handler_runtime.cpp || { \
        echo "ERROR: parameter_event_handler_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - rclcpp::ParameterEventHandler: parameter + event callbacks, handles, truncation (runtime, issue 2024)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime-scoped"/parameter_event_handler_runtime \
        packages/api/nros-cpp/tests/compile/parameter_event_handler_runtime.cpp \
        "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/parameter_event_handler_runtime
    # issue 2080 -- the static get_parameter(s)_from_event helpers, templates
    # over the caller's generated rcl_interfaces::msg::ParameterEvent (here a
    # codegen-shaped declaration, inline and heap string fields). Negative
    # control, measured: the node-name test in get_parameter_from_event
    # removed -> failures.
    test -f packages/api/nros-cpp/tests/compile/parameter_event_from_event_runtime.cpp || { \
        echo "ERROR: parameter_event_from_event_runtime.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - rclcpp::ParameterEventHandler::get_parameter(s)_from_event over a generated event (runtime, issue 2080)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -o "$gen/nros-cpp-tests-runtime-scoped"/parameter_event_from_event_runtime \
        packages/api/nros-cpp/tests/compile/parameter_event_from_event_runtime.cpp \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/parameter_event_from_event_runtime
    # ...and refused without the hosted surface, naming what works there.
    # shellcheck source=scripts/lib/grep-q.sh
    source scripts/lib/grep-q.sh
    mkdir -p tmp
    _peh=packages/api/nros-cpp/tests/compile/parameter_event_handler_freestanding_probe.cpp
    test -f "$_peh" || { echo "ERROR: $_peh is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - rclcpp::ParameterEventHandler is REFUSED without NROS_CPP_STD (issue 2024)"
    if "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" -I"$cgen" \
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        "$_peh" 2>tmp/refuse-parameter-event-handler.log; then
        echo "ERROR: $_peh COMPILED -- ParameterEventHandler was accepted with no allocator." >&2
        exit 1
    fi
    for _needle in "REFUSED by nano-ros" "rclcpp::ParameterEventHandler is REFUSED"; do
        nros_grep_q "$_needle" tmp/refuse-parameter-event-handler.log && _rc=0 || _rc=$?
        if [ "$_rc" -ne 0 ]; then
            echo "ERROR: $_peh failed WITHOUT '$_needle' -- it broke for another reason." >&2
            echo "       See tmp/refuse-parameter-event-handler.log" >&2
            exit 1
        fi
    done
    # phase-476 W2 — a C++ timer's callable lives in the executor arena: it
    # fires from the arena's copy, a capture that owns something is destroyed
    # exactly once (on `timer_.reset()` or node destruction), `timer_->reset()`
    # and `timer_.reset()` stay distinct, and a stale copy of a released handle
    # cannot reach the timer that took its slot.
    echo "  - a C++ timer's capture lives in the arena and is destroyed exactly once; stale handles are safe (runtime, phase-476 W2)"
    "$_cxx" -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/core/nros-rmw-abi/include \
        -Ipackages/platform/nros-platform-api/include \
        -Ipackages/api/nros-c/tests/run \
        -o "$gen/nros-cpp-tests-runtime-scoped"/arena_capture_lifetime_runtime \
        packages/api/nros-cpp/tests/compile/arena_capture_lifetime_runtime.cpp \
        "$gen/nros-cpp-tests-runtime-scoped"/stub_rmw_backend.o \
        "$nros_cpp_lib" -lpthread -ldl -lm
    "$gen/nros-cpp-tests-runtime-scoped"/arena_capture_lifetime_runtime
    echo "cpp-runtime-scoped: OK"

# The C++ header probes: freestanding syntax over every public header,
# typed-API instantiations, the refusal probes (expected failures), and the
# HeapSequence lifetime probe. Split out of `cpp` (issue 2683).
[private]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#5763")]
cpp-headers:
    #!/usr/bin/env bash
    set -e
    # issue 3016 -- the C++ compiler, selectable so a clang lane runs the
    # same TUs (`NROS_CHECK_CXX=clang++`); `c++` when unset.
    _cxx="${NROS_CHECK_CXX:-c++}"
    # Writes only into the dir it creates, so a fresh tree holds (read from
    # the recipe, not the disk).
    python3 scripts/lib/cpp_gate_own_dirs.py cpp-headers
    # The shared head of the four `cpp-*` gates; its rationale is
    # written once, in `cpp-runtime`.
    source scripts/build/cargo.sh
    gen_cyclone_embedded="$(nros_scoped_target_dir check-cpp-cyclone-embedded)"
    gen_clippy_zenoh="$(nros_scoped_target_dir check-cpp-clippy-zenoh)"
    pe_dir="$(nros_scoped_target_dir check-cpp-param-services)"
    br_dir="$(nros_scoped_target_dir check-cpp-bridge)"
    trc_dir="$(nros_scoped_target_dir check-cpp-trace)"
    gen="$(nros_scoped_target_dir check-cpp)"
    export CARGO_TARGET_DIR="$gen"
    placed="$gen/placed"
    cgen="$(nros_locate_artifact c-include --placed-dir "$placed")"
    cppgen="$(nros_locate_artifact cpp-include --placed-dir "$placed")"
    nros_cargo_placed "$placed" nros-cpp nros-c -- build -p nros-c -p nros-cpp --no-default-features --features "{{C_API_SHIPPED_FEATURES}}" --quiet
    # profile-literal-ok: unprofiled: the archive is from the plain `cargo build`
    # above, so `target/debug/` IS its derived output dir.
    nros_cpp_lib="$gen/debug/libnros_cpp.a"
    mkdir -p "$gen/nros-cpp-tests-headers"
    echo "Checking C++ headers (syntax + instantiation + refusals)..."
    for hdr in $(git ls-files 'packages/api/nros-cpp/include/*.hpp'); do
        # issue 0052 — `main.hpp` is the HOSTED entry runtime (LinuxBoard / NuttX):
        # its rtos_e2e readiness/sample banners call `::std::printf`, which
        # `-ffreestanding` is not required to expose from `<cstdio>` (only the global
        # `printf`). Probe it hosted so it keeps full syntax coverage; every other
        # header stays freestanding.
        free="-ffreestanding"
        case "$hdr" in *main.hpp) free="" ;; esac
        # issue 0052 — `nros-platform-api/include` carries `<nros/platform.h>`, pulled
        # by `heap_sequence.hpp` (Phase 229.5); without it the probe fails
        # `fatal error: nros/platform.h: No such file or directory`.
        # phase-579 W4 -- `nros-rmw-abi/include` carries `<nros/device_port.h>`,
        # which `<nros/device.hpp>` reaches; every consumer target puts it on
        # the path (the root and nros-c CMakeLists), so the probe does too.
        "$_cxx" -fsyntax-only -std=c++14 $free -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            -Ipackages/core/nros-rmw-abi/include \
            -include "$hdr" -x c++ /dev/null
    done
    # Issue 0089 gap-4 — typed-API INSTANTIATION probe (the header loop only
    # parses templates). Compiles a TU that instantiates `nros::bind_service`
    # against a generated-shape service type, so the template body is checked.
    echo "  - typed bind_service instantiation (c++14)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/bind_service.cpp
    echo "  - graph query entry points are DECLARED, not just defined (phase-381 W4)"
    # Same trap as the C side: the C++ FFI header is cbindgen-generated, and
    # cbindgen does not expand macros — a macro-generated `#[no_mangle]` gets no
    # declaration and is uncallable while the Rust side stays green. Method
    # POINTERS make that a build failure here.
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/graph_query_entry_points.cpp
    echo "  - matched / incompatible-type faces carry rclcpp's names (issue 1972)"
    test -f packages/api/nros-cpp/tests/compile/matched_events_entry_points.cpp || { \
        echo "ERROR: matched_events_entry_points.cpp is MISSING -- issue 1972 is unpinned." >&2; \
        exit 1; \
    }
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/matched_events_entry_points.cpp
    echo "  - lifecycle transition ids ARE lifecycle_msgs, in BOTH languages (issue 1099)"
    # `nros::LifecycleNode::trigger_transition(uint8_t)` has rclcpp's exact
    # signature, so its id space must be rclcpp's. It was not: four of eight
    # ids disagreed with `lifecycle_msgs/msg/Transition`, and a ported
    # `trigger_transition(2)` on an Inactive node ACTIVATED it and returned OK
    # where ROS 2 cleans it up. Nothing could catch it -- `correlate.py` never
    # compares enum VALUES, only names and arities.
    #
    # The TU also pins the C++ enum against the C `NROS_LIFECYCLE_TRANSITION_*`
    # macros: one id space per image, so a mixed C/C++ node cannot hold two.
    # And it pins `shutdown()` resolving from the CURRENT state -- it hardcoded
    # 5, whose only legal source state is Unconfigured.
    test -f packages/api/nros-cpp/tests/compile/lifecycle_transition_ids.cpp || { \
        echo "ERROR: lifecycle_transition_ids.cpp is MISSING -- issue 1099 is unpinned." >&2; \
        exit 1; \
    }
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/lifecycle_transition_ids.cpp
    echo "  - the lifecycle node carries rclcpp_lifecycle's surface (phase-417 W4.f)"
    # issue 3114 (W3c) -- a const method publishes through its handle
    # (`void f() const { pub_->publish(m); }`, the usual Autoware shape):
    # `Owned` is deep-const, so the send verbs are const. Freestanding and
    # hosted, because both surfaces carry `publish`.
    test -f packages/api/nros-cpp/tests/compile/const_publish_handle.cpp || { \
        echo "ERROR: const_publish_handle.cpp is MISSING -- this check would pass on absence." >&2; \
        exit 1; \
    }
    for _std in "-std=c++14" "-std=c++17 -DNROS_CPP_STD=1"; do
        # shellcheck disable=SC2086 # the flags are two words on purpose
        "$_cxx" -fsyntax-only $_std -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            packages/api/nros-cpp/tests/compile/const_publish_handle.cpp
    done
    echo "  - a const method publishes through its publisher handle (issue 3114)"
    # Fifteen ledger rows: `register_on_*` (C and Rust had it, C++ did not),
    # the clock, the transition graph as an OBJECT rather than an enum, the
    # managed-entity protocol, and the whole parameter surface forwarded to the
    # bound node. Every claim is pinned as a METHOD POINTER or an instantiation,
    # because a surface that quietly stops existing still compiles at any call
    # site that happens to match another overload -- which is how six of these
    # rows stayed open while the capability sat one layer down in the FFI.
    test -f packages/api/nros-cpp/tests/compile/lifecycle_surface.cpp || { \
        echo "ERROR: lifecycle_surface.cpp is MISSING -- phase-417 W4.f is unpinned." >&2; \
        exit 1; \
    }
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/lifecycle_surface.cpp
    # phase-482 W4 — a ported lifecycle node's CLASS BODY compiles unchanged
    # against `rclcpp_lifecycle::LifecycleNode`, in the ported flavour AND
    # freestanding (no NROS_CPP_STD). `-Werror=deprecated-declarations` so the
    # new type is proven not to lean on the deprecated `nros::LifecycleNode`.
    for _lc_std in "-DNROS_CPP_STD=1" ""; do \
        echo "  - phase-482 W4: a ported rclcpp_lifecycle node compiles unchanged (c++17 ${_lc_std:-freestanding})"; \
        test -f packages/api/nros-cpp/tests/compile/rclcpp_lifecycle_ported_node.cpp || { \
            echo "ERROR: rclcpp_lifecycle_ported_node.cpp is MISSING -- phase-482 W4 is unpinned." >&2; \
            exit 1; \
        }; \
        "$_cxx" -fsyntax-only -std=c++17 $_lc_std -Werror=deprecated-declarations -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            packages/api/nros-cpp/tests/compile/rclcpp_lifecycle_ported_node.cpp; \
    done
    echo "  - a module can NAME the backend it means (issue 1050 defect 3)"
    # `nros::init()` opens whichever backend registered FIRST, and on a hosted
    # target that order is decided before `main` by `.init_array` ctors. A PX4
    # uORB-only module linked against a zenoh-carrying archive was handed zenoh
    # and failed dialling a router nobody asked for. The capability existed on
    # `Executor::open_with_rmw` and `NodeBuilder().rmw(...)`; the one-liner the
    # examples use could not reach it. Surface probe, including the defaults
    # that make it a one-liner.
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/init_names_its_backend.cpp
    echo "  - a message's serialization format matches the linked backend (RFC-0088 D5)"
    # phase-421 W6 — codegen specialises `nros::format_of<M>` per message and the
    # typed creators `static_assert` on it. The positive TU proves the assertion
    # is reachable; the probe proves it fires.
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/serialization_format.cpp
    echo "  - an unbounded type cannot size a buffer (issue 0964)"
    # Expected-failure, and asserted-present first for the same reason every
    # other probe here is: a missing file is also a non-zero c++, and reads as a
    # pass.
    test -f packages/api/nros-cpp/tests/compile/unbounded_buffer_probe.cpp || { \
        echo "ERROR: unbounded_buffer_probe.cpp is MISSING -- the expected-failure" >&2; \
        echo "       check below would PASS on a missing file." >&2; \
        exit 1; \
    }
    if "$_cxx" -fsyntax-only -std=c++17 \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/unbounded_buffer_probe.cpp 2>/dev/null; then \
        echo "ERROR: a type with NO derived bound sized a buffer and compiled clean." >&2; \
        echo "       detail::buffer_bounds' unbounded arm has been disarmed, so an" >&2; \
        echo "       INVENTED number is back in a stack array -- and the estimate" >&2; \
        echo "       under-states as well as over-states, so the buffer can be too" >&2; \
        echo "       small for a message the user legitimately sends (issue 0964)." >&2; \
        exit 1; \
    fi
    # GitHub #6953 -- `ResultOf<bool>`'s bool conversion is REFUSED: it reads
    # the call's success where upstream's `bool` is the answer, so
    # `if (!client->service_is_ready())` used to test the wrong one. Expected
    # to fail with the static_assert's text, and to compile once spelled
    # `.ok()` / `.value()` (the control), so the refusal is the conversion's.
    _rbp=packages/api/nros-cpp/tests/compile/resultof_bool_conversion_probe.cpp
    test -f "$_rbp" || { echo "ERROR: $_rbp is MISSING -- the expected-failure check would PASS on absence." >&2; exit 1; }
    echo "  - ResultOf<bool> has no bool conversion: refused with its reason, compiles as .ok()/.value() (GitHub #6953)"
    _rbp_flags=(-fsyntax-only -std=c++14 -I"$cppgen" -I"$cgen" -Ipackages/api/nros-cpp/include
        -Ipackages/api/nros-c/include -Ipackages/platform/nros-platform-api/include)
    "$_cxx" "${_rbp_flags[@]}" -DNROS_RESULTOF_BOOL_CONTROL "$_rbp" || { \
        echo "ERROR: the control spelling of $_rbp does not compile -- the refusal below proves nothing." >&2; exit 1; }
    _rbp_rc=0
    _rbp_err="$("$_cxx" "${_rbp_flags[@]}" "$_rbp" 2>&1)" || _rbp_rc=$?
    if [ "$_rbp_rc" -eq 0 ] || [[ "$_rbp_err" != *"ResultOf<bool> has no bool conversion"* ]]; then \
        echo "ERROR: ResultOf<bool> converted to bool (rc $_rbp_rc), or was refused for another reason." >&2; \
        echo "       \`if (!x)\` on a ResultOf<bool> tests whether the call succeeded, not its answer." >&2; \
        printf '%s\n' "$_rbp_err" | head -20 >&2; \
        exit 1; \
    fi
    test -f packages/api/nros-cpp/tests/compile/serialization_format_mismatch_probe.cpp || { \
        echo "ERROR: serialization_format_mismatch_probe.cpp is MISSING -- the expected-failure" >&2; \
        echo "       check below would PASS on a missing file." >&2; \
        exit 1; \
    }
    if "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/serialization_format_mismatch_probe.cpp 2>/dev/null; then \
        echo "ERROR: a message declaring a format the linked backend does not speak compiled clean." >&2; \
        echo "       NROS_CPP_ASSERT_MESSAGE_FORMAT is not reaching the typed creators." >&2; \
        exit 1; \
    fi
    # issue 0338 — `spin` verb SHAPE probe: `spin()` blocks until shutdown
    # (rclcpp/C/Rust semantics) and the bounded verb is `spin_for(...)`. The
    # defect was the shape of the API, so a compile-time assertion on which
    # arities exist is what catches a regression.
    echo "  - spin verb shape (c++14)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/spin_verbs.cpp
    # issue 0278 — PollingSubscription<M> (latest-value polling subscriber)
    # instantiation: the wrapper bodies (drain/take_data/take_new_data/take)
    # and the create_polling_subscription factory path are type-checked against
    # a generated-shape message type.
    echo "  - PollingSubscription instantiation (c++14)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/polling_subscription.cpp
    # phase-456 W4 — `nros::Owned<Publisher<M>>` supports the ported publisher
    # member pattern, and a publisher carries nothing sized from the message
    # type. W4 decided that a publisher does NOT get an executor-arena slot (the
    # arena holds only what the executor dispatches to, and a slot would make the
    # C++ publisher's lifetime diverge from Rust's caller-owned
    # `EmbeddedPublisher<M>`; W4's other argument, that the arena had no removal
    # path, expired with `9768795b1d`). This TU is the consequence for W5: the alias it will flip to
    # already compiles. The size assertion inside is the tripwire for the reason
    # — if a transmit buffer ever appears in `Publisher<M>`, the arena question
    # is worth re-opening and this fails first.
    echo "  - Owned<Publisher<M>> ported shape + type-independent size (c++14)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/owned_publisher_ported_shape.cpp
    # phase-408 W1/W4 (issue 0896) — the receive-buffer hint a typed C++
    # subscription supplies is `nros::rx_size_bound<M>`, the type's own DERIVED
    # bound, and no longer `M::SERIALIZED_SIZE_MAX` (an estimate that
    # under-sizes a nested type over 512 B — issue 0964). That is a template
    # BODY, so the header parse loop above never type-checks it; this TU
    # instantiates `bind_subscription` and pins the three shapes the trait
    # distinguishes: derived-and-bounded, no-derivation (legacy fallback), and
    # derived-but-poisoned (which must be INCLUDABLE without error).
    # issue 0964 — the same TU also covers `nros::rx_buffer_capacity<M>`, which
    # is what the 13 RECEIVE buffers inside these headers now stack, and
    # instantiates every one of them for a BOUNDED and an UNBOUNDED type. The
    # second column is the point: a blanket switch to `rx_size_bound<M>` would
    # be a compile error for 81 of 120 stock Humble types.
    echo "  - rx_size_bound / rx_buffer_capacity / receive sites (c++14)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/rx_size_bound.cpp
    # issue 0278 Half B — Client<Svc>::call_polling (callback-safe bounded
    # service call, no executor spin) instantiation: the method body
    # (serialize -> nros_cpp_service_client_call_raw(..., timeout_ms) ->
    # deserialize) is type-checked against a generated-shape service type.
    echo "  - Client::call_polling instantiation (c++14)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/service_client_call_polling.cpp
    # issue 0796 — the action CALLBACK tier: the accepted-goal hook
    # (`set_accepted_callback`) and the client-side `cancel_goal`, both of
    # which C and Rust had and C++ did not. Template BODIES, so the header
    # parse loop above never type-checks them; this TU instantiates them and
    # static-asserts that the per-goal `CancelResponse` and the RPC
    # `CancelReturnCode` stay distinct types.
    echo "  - action callback tier instantiation (c++14)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/action_callback_tier.cpp
    # phase 536 W2 (RFC-0052 "Names") -- a scheduling tier is a sched task.
    # Both spellings build: the new one clean, the old one through the
    # one-release aliases, each use warning with the new name. The grep pins
    # the warnings, so an alias that stopped warning (or vanished) is red.
    echo "  - sched task names + deprecated tier aliases, C and C++ (phase 536)"
    cc -fsyntax-only -std=c11 -Wall -Werror -DNROS_NO_DEPRECATED_TIER_NAMES \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/sched_task_tier_aliases.c
    _w="$(cc -fsyntax-only -std=c11 \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-c/tests/compile/sched_task_tier_aliases.c 2>&1)"
    test "$(grep -c 'renamed nros_board_.*_run_sched_tasks' <<<"$_w")" -eq 6 \
        || { printf '%s\n' "$_w" >&2; echo "ERROR: the C tier aliases do not warn once per call" >&2; exit 1; }
    _w="$("$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/sched_task_tier_aliases.cpp 2>&1)"
    grep -q 'renamed run_sched_tasks' <<<"$_w" \
        && grep -q 'renamed NativeSchedTaskSpec' <<<"$_w" \
        || { printf '%s\n' "$_w" >&2; echo "ERROR: the C++ tier aliases do not warn" >&2; exit 1; }
    # phase-379 W5 — the QoS surface under its rclcpp names. The policy enums
    # are namespace-scope and public, the getters return them instead of `int`,
    # and the three time windows take/return `nros::Duration`. This TU asserts
    # the RETURN TYPES and the millisecond boundary, not just that the names
    # resolve: a `deadline()` that came back as `uint32_t` would pass a name
    # check and re-introduce the ledgered defect. It also static_asserts that
    # `nros_cpp_qos_t`'s `*_ms` FIELDS are still `uint32_t` milliseconds — the
    # same token is a struct field (ABI, must not move) and was a class method
    # (renamed), so a textual sweep is exactly what this catches (issue 0160).
    # (The old spellings were deleted by phase-482 W6.)
    # ----- the -nostdinc++ lane (phase-417) -----
    #
    # The probe ABOVE is host `c++ -ffreestanding` against the host's own,
    # COMPLETE libstdc++. That is a useful syntax check and it is NOT a
    # freestanding check: `__has_include(<memory>)` is true there, `<chrono>`'s
    # `duration_cast` is present, and `std::abort` always resolves. Every header
    # a real embedded lane cannot provide is still there.
    #
    # Two lanes actually build `-nostdinc++` against a minimal libcpp, and only
    # they answer the question the name above claims to:
    #
    #   ThreadX-RISCV64  packages/boards/nros-board-threadx-qemu-riscv64/cxx-compat
    #   Zephyr           zephyr/cxx-compat + zephyr's own 3-header minimal libcpp
    #
    # This lane found a live red on its first run, which is the argument for it:
    # RFC-0089 W3.b's refusal path calls `::std::abort()` (`nros.hpp:369`), the
    # ThreadX shim's `cstdlib` re-exported malloc/calloc/free/getenv/realloc and
    # NOT abort, and `examples/rv-virt-threadx/cpp/talker` includes
    # `<rclcpp/rclcpp.hpp>` — so every ThreadX C++ image stopped compiling the
    # moment `rclcpp::init` entered the umbrella header, and no gate could see
    # it.
    #
    # Host compiler, real shim: this checks HEADER PARSE, not codegen, so it
    # needs no cross toolchain and belongs on the same lane as its neighbours.
    # The C library headers still come from the host, which is the one thing
    # this probe does not model — a `<stdlib.h>` difference between glibc and
    # picolibc would slip through. Named here rather than papered over.
    # The capability-layout measurement USED to run here. It is its own gate now
    # (`just check cpp-capability-layout`), on the FAST lane, because this lane
    # is `build-serial` and no merge-gating event reaches it — so a gate whose
    # whole job is making a silent ABI split impossible was gating nothing.
    # Nothing it does needs this lane's cargo build: it parses and measures the
    # COMMITTED `_nuttx` sizes header. Issue 1225.
    echo "  - -nostdinc++ header parse (ThreadX shim)"
    _nostd_dir="$(mktemp -d)"
    # Removed on every exit, the failing ones included: the loop below
    # exits on the first header that does not parse.
    trap 'rm -rf "$_nostd_dir"' EXIT
    _nostd_tu="$_nostd_dir/nostdincxx_probe.cpp"
    _threadx_shim=packages/boards/nros-board-threadx-qemu-riscv64/cxx-compat
    test -d "$_threadx_shim" || { echo "check-cpp: $_threadx_shim is MISSING — this lane would pass on absence" >&2; exit 1; }
    for hdr in $(git ls-files 'packages/api/nros-cpp/include/*.hpp'); do
        # `main.hpp` is the HOSTED entry runtime, excluded for the same reason
        # it is excluded above.
        case "$hdr" in *main.hpp) continue ;; esac
        printf '#include <%s>\n' "${hdr#packages/api/nros-cpp/include/}" > "$_nostd_tu"
        "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti -ffreestanding \
            -nostdinc++ -isystem "$_threadx_shim" \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            -Ipackages/core/nros-rmw-abi/include \
            "$_nostd_tu" || { echo "check-cpp: $(basename "$hdr") does not parse -nostdinc++ against the ThreadX shim" >&2; exit 1; }
    done
    # phase-438 W4 — `rclcpp::Node`'s UNCONDITIONAL surface, INSTANTIATED.
    #
    # The loop above only PARSES, and every other ported-surface probe passes
    # `-DNROS_CPP_STD=1`, which is the configuration where the out-ref overloads
    # are the least interesting. Without this the additive half of W4 would be a
    # claim: declared, never compiled, green either way — the
    # `check-required-features-reachable` class one directory over.
    #
    # Two arms, and both are needed. Hosted-without-the-flag isolates the FLAG
    # (same compiler, same std, same headers as the ported probes); `-nostdinc++`
    # is the target that actually has no `<memory>`. The file names nothing from
    # the porting surface, so it fails exactly when something moves OFF the
    # unconditional half.
    _w4_probe=packages/api/nros-cpp/tests/compile/rclcpp_node_freestanding_surface.cpp
    test -f "$_w4_probe" || { echo "ERROR: $_w4_probe is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - phase-438 W4: rclcpp::Node's unconditional surface instantiates (no NROS_CPP_STD; hosted + -nostdinc++)"
    for _w4_arm in "" "-nostdinc++ -isystem $_threadx_shim"; do
        # shellcheck disable=SC2086
        "$_cxx" -fsyntax-only -std=c++14 -ffreestanding -fno-exceptions -fno-rtti $_w4_arm \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            "$_w4_probe" || {
            echo "check-cpp: rclcpp::Node's unconditional surface does not compile (arm: ${_w4_arm:-hosted, no -DNROS_CPP_STD})" >&2
            echo "  W4's contract is that the std-flavoured create_* are ADDITIVE over out-ref forms" >&2
            echo "  that exist on every target. A method that moved back behind a capability macro" >&2
            echo "  fails here; check-cpp-capability-layout only measures sizeof and would stay green." >&2
            exit 1
        }
    done
    # Zephyr layers `zephyr/cxx-compat` OVER zephyr's own minimal libcpp, so it
    # needs the workspace checked out. Skipped LOUDLY when absent rather than
    # silently: a skip that reads like a pass is how the synthesised-libcpp gap
    # survived in the first place.
    _zephyr_min=zephyr-workspace/zephyr/lib/cpp/minimal/include
    if [ -d "$_zephyr_min" ]; then
        echo "  - -nostdinc++ header parse (Zephyr minimal libcpp + cxx-compat)"
        for hdr in $(git ls-files 'packages/api/nros-cpp/include/*.hpp'); do
            case "$hdr" in *main.hpp) continue ;; esac
            printf '#include <%s>\n' "${hdr#packages/api/nros-cpp/include/}" > "$_nostd_tu"
            "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti -ffreestanding \
                -nostdinc++ -isystem zephyr/cxx-compat -isystem "$_zephyr_min" \
                -I"$cppgen" \
                -I"$cgen" \
                -Ipackages/api/nros-cpp/include \
                -Ipackages/api/nros-c/include \
                -Ipackages/platform/nros-platform-api/include \
                -Ipackages/core/nros-rmw-abi/include \
                "$_nostd_tu" || { echo "check-cpp: $(basename "$hdr") does not parse -nostdinc++ against Zephyr's minimal libcpp" >&2; exit 1; }
        done
    else
        echo "  - -nostdinc++ header parse (Zephyr): SKIP — $_zephyr_min absent (west workspace not initialised)"
    fi

    # phase-427 W1-W3 / W5 + phase-430 W6 — ONE NODE TYPE.
    #
    # Three probes, and the negative one is the item: a ported
    # `create_publisher<M>("chatter", 10)` must FAIL on a freestanding target
    # rather than silently gaining a heap allocation per publisher. The
    # positive freestanding probe is what keeps the merge honest in the other
    # direction — the hosted half now lives on the SAME class a freestanding
    # image instantiates, so a `std::shared_ptr` signature escaping its guard
    # would break every RTOS C++ image and no header-parse lane would see it
    # (a template body is not instantiated by `-include`).
    # `nros_grep_q` for the two diagnostic greps below — see the note at its
    # other use in this recipe, and issue 0726.
    # shellcheck source=scripts/lib/grep-q.sh
    source scripts/lib/grep-q.sh
    # `-DNROS_CPP_STD=1` since phase-438 W2: this probe is ABOUT the hosted
    # shape (the `shared_ptr` and `std::string` families, and the parameter
    # facade's `std::string` keys, behind `NROS_CPP_HAS_STD_STRING` since
    # phase-476 W3), and W2 made that shape a REQUEST
    # rather than something a hosted compiler is handed. Without the flag the TU
    # stops compiling at `declare_parameter`, which is W2 working, not a
    # regression. The freestanding half has its own probe below and correctly
    # takes no flag.
    echo "  - one node type: hosted shape + both create families (c++14, -DNROS_CPP_STD)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti -DNROS_CPP_STD=1 \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/one_node_type.cpp
    echo "  - one node type: FREESTANDING construct + create_publisher (-nostdinc++)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti -ffreestanding \
        -nostdinc++ -isystem "$_threadx_shim" \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/one_node_type_freestanding.cpp
    # issue 1303 — on a FREESTANDING target both runtime refusals reach
    # `nros_log`, the only sink an RTOS has. A guard for the route (a refusal
    # moved to a hosted-only `fprintf` or to the discard sink would go silent on
    # every RTOS, and every syntax-only sweep above would stay green); the
    # message LENGTH is `failed_create_aborts`'s assertion, above. A COMPILE plus
    # a symbol-table read, once per refusal: the object must call
    # `rclc_log_emit_fmt_at` (nros_log's C entry point, defined in nros-c's
    # `c-stubs/log_fmt.c` since phase-492 made `<rclc/log.h>` freestanding; it
    # forwards to `rclc_log_emit_at`). `test -f` first, so a missing TU cannot read as a pass
    # (issue 0196).
    test -f packages/api/nros-cpp/tests/compile/refusal_reaches_nros_log.cpp || { \
        echo "ERROR: refusal_reaches_nros_log.cpp is MISSING -- this check" >&2; \
        echo "       would pass on absence." >&2; \
        exit 1; \
    }
    echo "  - runtime refusals reach nros_log: FREESTANDING object (-nostdinc++)"
    source scripts/lib/grep-q.sh
    for _refusal in "1:failed create (abort_failed_create)" "2:--ros-args (apply_ros_args)"; do
        _obj="$gen/nros-cpp-tests-headers/refusal_reaches_nros_log_${_refusal%%:*}.o"
        "$_cxx" -c -std=c++14 -fno-exceptions -fno-rtti -ffreestanding \
            -nostdinc++ -isystem "$_threadx_shim" \
            -DREFUSAL="${_refusal%%:*}" \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            -o "$_obj" \
            packages/api/nros-cpp/tests/compile/refusal_reaches_nros_log.cpp
        # Captured first, then matched with a here-string through
        # `nros_grep_q` (issues 0726 / 1077): a tool error is not a miss.
        _undef="$(nm -u "$_obj")"
        _rc=0
        nros_grep_q '\brclc_log_emit_fmt_at$' <<<"$_undef" || _rc=$?
        case "$_rc" in
            0) ;;
            1)
                echo "check-cpp: the ${_refusal#*:} refusal does not reach nros_log on a" >&2
                echo "  freestanding target: its object never calls rclc_log_emit_fmt_at, so on an" >&2
                echo "  RTOS it aborts without a diagnostic (issue 1303)." >&2
                exit 1 ;;
            *) echo "check-cpp: grep failed (rc=$_rc) reading $_obj's symbols" >&2; exit 1 ;;
        esac
    done
    # phase-482 W2 — a `Node::SharedPtr` initialised from a TEMPORARY
    # `shared_ptr` must be a compile error (it would dangle), and it must fail
    # for THAT reason: a `deleted` diagnostic, not some other breakage.
    echo "  - phase-482 W2: Node::SharedPtr from a temporary shared_ptr is refused (expected failure)"
    _nh_out="$("$_cxx" -fsyntax-only -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/node_handle_from_temporary_refused.cpp 2>&1)" && { \
        echo "ERROR: node_handle_from_temporary_refused.cpp COMPILED. A Node::SharedPtr" >&2; \
        echo "       initialised from a temporary shared_ptr dangles at the end of the" >&2; \
        echo "       statement; the rvalue conversion in nros::Handle must stay deleted." >&2; \
        exit 1; \
    }
    . scripts/lib/grep-q.sh
    _nh_rc=0; nros_grep_q 'deleted' <<<"$_nh_out" || _nh_rc=$?
    if [ "$_nh_rc" -ne 0 ]; then \
        echo "ERROR: the temporary-handle probe failed, but not on the deleted conversion" >&2; \
        echo "       (nros_grep_q rc=$_nh_rc)." >&2; \
        echo "--- compiler said ---" >&2; echo "$_nh_out" >&2; \
        exit 1; \
    fi
    # phase-456 W5 — this probe INVERTED. It was an expected-FAILURE from
    # phase-427 W3 until 2026-09-21, and it is a positive compile now.
    #
    # The refusal was honest for the signature it refused: the hosted
    # `create_publisher` returned `std::shared_ptr<Publisher<M>>`, so on a
    # target with no allocator the only two answers were "fails to compile" and
    # "compiles and allocates", and RFC-0089 forbids the second. W5 removed the
    # premise rather than the rule — `Publisher<M>::SharedPtr` is
    # `nros::Owned<Publisher<M>>`, the publisher by value, no allocator and no
    # `<memory>` — and the ported overload is keyed on `const char*` so a
    # `std::string` parameter does not re-impose the gate through the argument.
    # With no hidden allocation left there is nothing to refuse, and refusing
    # anyway would be the platform-dependent API shape RFC-0096 D1 exists to
    # remove.
    #
    # Asserted-present first, same as every other probe here: a missing file is
    # also a zero-exit `test -f` away from reading as a pass.
    test -f packages/api/nros-cpp/tests/compile/ported_create_publisher_freestanding_probe.cpp || { \
        echo "ERROR: ported_create_publisher_freestanding_probe.cpp is MISSING -- the" >&2; \
        echo "       check below would then be checking nothing." >&2; \
        exit 1; \
    }
    echo "  - one node type: a ported create_publisher<M>(topic, depth) COMPILES freestanding"
    mkdir -p tmp
    if ! "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti -ffreestanding \
        -nostdinc++ -isystem "$_threadx_shim" \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/ported_create_publisher_freestanding_probe.cpp \
        > tmp/ported-create-publisher-freestanding.log 2>&1; then \
        echo "ERROR: create_publisher<M>(\"chatter\", 10) does NOT compile on a freestanding" >&2; \
        echo "       target. That line is the most copied one in the porting corpus, and" >&2; \
        echo "       RFC-0096 D1 says the API has ONE shape on every platform." >&2; \
        echo "       Two ways to break it, and the log says which: a std:: TYPE back in the" >&2; \
        echo "       return (Publisher<M>::SharedPtr must stay nros::Owned<Publisher<M>>), or" >&2; \
        echo "       a std::string back in the PARAMETER (the ported overload is keyed on" >&2; \
        echo "       const char*, and the std::string forwarders are hosted-only)." >&2; \
        echo "       See tmp/ported-create-publisher-freestanding.log." >&2; \
        exit 1; \
    fi

    # phase-427 W4 — the ours-only family answers to `_in` NAMES, and the
    # collision that forced the rename still reproduces.
    #
    # phase-427 follow-on: the file also pins the `_in` / `_in_group` SPLIT.
    # W4's `_in` collided with the one RFC-0047 had used since phase 273 for
    # "in a callback group", so one class carried two families under one name.
    # The rule is now mechanical — a creation verb whose FIRST parameter is a
    # callback group ends `_in_group` — and section (4) asserts both directions
    # by DETECTION (is the call well-formed?), which is the only way to assert
    # a spelling is gone. Each detector carries its own negative control: a
    # reconstructed pre-split type on which it must report TRUE, so a detector
    # that answers "absent" for the wrong reason cannot read as a green gate.
    #
    # Asserted with `decltype` on the call expression, which is the only way to
    # ask which overload the compiler PICKED. The file carries its own NEGATIVE
    # CONTROL: it reconstructs the pre-rename shape and asserts that shape binds
    # the WRONG overload, so the positive assertions cannot quietly become
    # vacuous if the collision ever stops reproducing.
    #
    # It also INSTANTIATES the ergonomic macros (`NROS_SUBSCRIBE`,
    # `NROS_CREATE_WALL_TIMER`), whose expansions changed verb in this item. A
    # macro whose expansion no longer names a member is an error only at a call
    # site — the same way the `bind_timer` retirement below rotted.
    test -f packages/api/nros-cpp/tests/compile/one_node_type_ours_only_names.cpp || { \
        echo "ERROR: one_node_type_ours_only_names.cpp is MISSING -- the rename this" >&2; \
        echo "       lane exists to pin would then be checked by nothing." >&2; \
        exit 1; \
    }
    #
    # `-DNROS_CPP_STD` is REQUIRED, not decoration. The assertions ask which
    # overload the compiler picks between ours and UPSTREAM's, and upstream's
    # `create_publisher(const std::string&, …)` lives behind
    # `NROS_CPP_HAS_STD_STRING`, which `std_detect.hpp` now grants on
    # `NROS_CPP_STD` and on nothing else (phase-438 W2 deleted the
    # `__has_include` discovery arm). Without the flag the hosted half of the
    # overload set is ABSENT, so the `decltype` calls do not resolve at all and
    # the lane reports a compile error instead of the collision it exists to
    # measure.
    echo "  - one node type: the ours-only family answers to _in names (c++17, -DNROS_CPP_STD)"
    "$_cxx" -fsyntax-only -std=c++17 -fno-exceptions -fno-rtti -DNROS_CPP_STD \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/one_node_type_ours_only_names.cpp

    # phase-427 W3 — the `bind_timer` retirement (the free function itself was
    # deleted by phase-482 W6).
    #
    # Every path that used to reach the free `nros::bind_timer` is a TEMPLATE
    # BODY, and the header parse loop instantiates none of them. That is how a
    # retirement rots: the free function keeps compiling because it is still
    # parsed, and the member its 22 call sites moved to is never built.
    echo "  - timer binding paths instantiate through the MEMBER overload (c++17)"
    "$_cxx" -fsyntax-only -std=c++17 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/timer_binding_paths.cpp

    # phase-430 W7 — `rclcpp::TimerBase` is a NAME, not a hierarchy, and both
    # halves of that need holding.
    #
    # The HIERARCHY is deleted (`ros2_one_dispatch_path.cpp` asserts
    # `!is_polymorphic<detail::WallTimer>` and the return type). The NAME is
    # KEPT and is load-bearing: `just colcon-parity` builds
    # `examples/templates/local-msg-package` against a REAL /opt/ros install and
    # `cpp-port-minimal-publisher` is vendored UNMODIFIED, both declare a timer
    # member, and upstream has no `rclcpp::Timer` — so without the alias the
    # intersection of "compiles under real ROS 2" and "compiles under nano-ros"
    # is empty for any ported node holding a timer. Deleting it outright is what
    # turned that gate red; this probe is what stops the name regrowing a base
    # underneath it instead.
    # `-DNROS_CPP_STD=1` since phase-438 W2, same reason as the ported-surface
    # probes below: `rclcpp::TimerBase` is a name on the PORTING surface (the
    # `shared_ptr`-returning `create_wall_timer(period, cb)` hands it out), and
    # W2 made that surface a request. Without the flag this TU fails on the
    # chrono overload, which says nothing about the hierarchy it probes.
    echo "  - rclcpp::TimerBase is a NAME for the flat rclcpp::Timer, not a hierarchy (c++17, -DNROS_CPP_STD)"
    "$_cxx" -fsyntax-only -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/timer_base_is_a_name_not_a_hierarchy.cpp

    echo "  - QoS policy accessors + ms boundary (c++14)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/qos_policy_accessors.cpp
    # phase-403 step 2 — the DECLARED `@depth=` reaches the compiler, and a
    # disagreement between it and the QoS at the call site FAILS THE BUILD.
    #
    # `-std=c++17` and not the c++14 of its neighbours: C++17 is what the
    # component lane actually compiles with, and the absence of `__VA_OPT__`
    # there is the reason `NROS_SUBSCRIBE` dispatches on argument count at all.
    # Checking the macro under a standard no component uses would test a
    # different preprocessor.
    #
    # The fixture dir carries `rclc/detail/nros_declared_qos_generated.h` — what
    # `nros dev image entity-inventory --output-header` renders, and the same bytes a
    # real component's configure puts on its own include path (issue 1084: the
    # register call claims the dir, a deferred render fills it from the
    # contract's model). Putting it on `-I` here exercises the same
    # `__has_include` pickup; `check-declared-qos-header` is the DELIVERY half
    # and drives the real configure. The header and its input are held together by
    # `the_committed_compile_fixture_is_what_this_emitter_renders` in
    # nros-cli-core, so this fixture cannot drift into a table that matches
    # nothing (which would leave every assertion below vacuous and green).
    # phase-417 stages 1 + 2b — the ROS 2 adoption surface. Two probes, both
    # POSITIVE: the facilities a ported rclcpp file reaches must exist and
    # type-check. `test -f` first, because a syntax-only compile of a missing
    # file is a pass, and six mechanisms in this campaign were right and never
    # ran (issue 0196's class).
    #
    # `ros2_api_adoption.cpp` is HOSTED deliberately — no -ffreestanding. It
    # reaches `rclcpp::Node`, which hands out `std::shared_ptr` in public
    # signatures, so a freestanding compile would fail for a reason that says
    # nothing about the surface. (It used to say `rclcpp_compat.hpp`; that
    # header was deleted in stage 6 step A and the class moved into
    # `nros.hpp`.)
    for probe in ros2_api_adoption node_graph_forwarders entity_name_accessors; do \
        test -f "packages/api/nros-cpp/tests/compile/$probe.cpp" || { \
            echo "ERROR: $probe.cpp is MISSING -- this check would pass on absence." >&2; \
            exit 1; \
        }; \
    done
    echo "  - phase-417: ported-file surface COMPILES (aliases, string interop, graph, actions, executor)"
    # `-DNROS_CPP_STD` since phase-438 W2. These probes exist to prove that a
    # PORTED rclcpp file compiles, and that is the surface the flag names — so
    # asking for it here is not a workaround, it is the probes stating what they
    # are. Before W2 they got the same surface without asking, because
    # `__has_include` found libstdc++ on the host; the flag makes the request
    # explicit and is what a real ported consumer now writes too
    # (`cmake/NanoRosAmentSurface.cmake` sets it for exactly these files).
    for probe in ros2_api_adoption node_graph_forwarders ros2_api_adoption_stage2 ros2_one_dispatch_path \
                 ros2_init_argv_refusal action_goal_uuid executor_cancel entity_name_accessors; do \
        "$_cxx" -fsyntax-only -std=c++14 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            "packages/api/nros-cpp/tests/compile/$probe.cpp" || exit 1; \
    done
    # c++17 alone: it enables NROS_SYSTEM_PARAM_SERVICES in-file. That macro
    # used to reach `ComponentNode::adopt_launch_seed_`'s `if constexpr`, which
    # no other probe compiled; phase-426 W4 deleted that helper (one store now,
    # nothing to adopt across), so what this pins today is the parameter surface
    # at the standard the component lane actually builds with.
    "$_cxx" -fsyntax-only -std=c++17 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/ros2_param_launch_seed.cpp

    # The HOSTED parameter overloads (`NROS_CPP_STD`) — `std::string` VALUES and
    # `std::vector<T>` on both node types. NOTHING compiled them before
    # phase-426 W4: the header sweep above is `-std=c++14 -ffreestanding`
    # WITHOUT the macro, the `-nostdinc++` probes are the opposite
    # configuration, and the only in-tree definer is one px4 bridge module no
    # gate builds. So `ComponentNode::declare_parameter<std::vector<double>>`
    # shipped unparsed. Its own TU because defining `NROS_CPP_STD` changes what
    # every nano-ros header does in that unit (issue 0135's flag-gated-field
    # hazard), which is exactly why it must not join the sweep.
    # phase-417 W4.a — the descriptor / undeclare / listing / hook surface, in
    # BOTH arms the W4 probe above uses. The `-nostdinc++` arm is the one that
    # catches an `#include <string>` or an `std::` creeping into
    # `node_parameters.hpp` (issue 0332's hazard), which is why this surface
    # has no descriptor struct with an inline text buffer. `test -f` first — a
    # missing file compiles to nothing and passes.
    _w4a_probe=packages/api/nros-cpp/tests/compile/param_descriptor_surface.cpp
    test -f "$_w4a_probe" || { echo "ERROR: $_w4a_probe is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - phase-417 W4.a: parameter descriptors, listing, undeclare and the on-set hook (hosted + -nostdinc++)"
    for _w4a_arm in "" "-nostdinc++ -isystem $_threadx_shim"; do
        # shellcheck disable=SC2086
        "$_cxx" -fsyntax-only -std=c++14 -ffreestanding -fno-exceptions -fno-rtti $_w4a_arm \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            "$_w4a_probe" || {
            echo "check-cpp: the W4.a parameter surface does not compile (arm: ${_w4a_arm:-hosted, no -DNROS_CPP_STD})" >&2
            exit 1
        }
    done
    echo "  - hosted parameter overloads: std::string + std::vector<T> on both node types (c++17)"
    "$_cxx" -fsyntax-only -std=c++17 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/param_hosted_overloads.cpp

    # Issue 1678 — every scalar type `node_param_type` classifies must bind to
    # a store call, on BOTH data models. `int64_t` is `long` on LP64 and
    # `long long` on ILP32, so an overload set keyed on `int64_t` compiles
    # `declare_parameter<long long>` on a Cortex-M and not on the host, and
    # `declare_parameter<long>` the other way round — a host-only arm cannot
    # see half of that. Hosted (with and without `NROS_CPP_STD`, for the
    # `std::vector<T>` forms), `-nostdinc++` against the ThreadX shim, and
    # ILP32 through the newlib cross, which is the one compiler here with a
    # 32-bit `long` AND a libc for `rclc/log.h`'s `<stdio.h>`.
    _w1678_probe=packages/api/nros-cpp/tests/compile/param_integer_widths.cpp
    test -f "$_w1678_probe" || { echo "ERROR: $_w1678_probe is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - issue 1678: every integer / floating parameter type binds (LP64 hosted + -nostdinc++, ILP32)"
    for _w1678_arm in "" "-DNROS_CPP_STD=1" "-ffreestanding -nostdinc++ -isystem $_threadx_shim"; do
        # shellcheck disable=SC2086
        "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti $_w1678_arm \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            "$_w1678_probe" || {
            echo "check-cpp: a parameter type the table classifies does not bind (arm: ${_w1678_arm:-hosted})" >&2
            exit 1
        }
    done
    if command -v arm-none-eabi-g++ >/dev/null 2>&1; then
        for _w1678_arm in "" "-DNROS_CPP_STD=1"; do
            # shellcheck disable=SC2086
            arm-none-eabi-g++ -mcpu=cortex-m3 -mthumb -fsyntax-only -std=c++14 -fno-exceptions \
                -fno-rtti $_w1678_arm \
                -I"$cppgen" \
                -I"$cgen" \
                -Ipackages/api/nros-cpp/include \
                -Ipackages/api/nros-c/include \
                -Ipackages/platform/nros-platform-api/include \
                "$_w1678_probe" || {
                echo "check-cpp: a parameter type does not bind on ILP32 (arm: ${_w1678_arm:-hosted})" >&2
                exit 1
            }
        done
    else
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cpp-param-integer-widths-ilp32 \
            "arm-none-eabi-g++ not on PATH (nros setup arm-none-eabi-gcc) -- the ILP32 half of issue 1678's probe did not run"
    fi

    # GitHub #6969 -- rclcpp::SyncParametersClient: a name that parses in an
    # uncalled template and REFUSES when used. Must fail with the refusal text;
    # the control (named, unused) must compile.
    _spc=packages/api/nros-cpp/tests/compile/sync_parameters_client_refusal_probe.cpp
    test -f "$_spc" || { echo "ERROR: $_spc is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - SyncParametersClient refuses when used, parses when not (GitHub #6969)"
    _spc_flags=(-fsyntax-only -std=c++17 -DNROS_CPP_STD=1 -I"$cppgen" -I"$cgen"
        -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include
        -Ipackages/platform/nros-platform-api/include)
    "$_cxx" "${_spc_flags[@]}" -DNROS_SYNC_PARAMS_CONTROL "$_spc"
    _spc_rc=0
    _spc_out="$("$_cxx" "${_spc_flags[@]}" "$_spc" 2>&1)" || _spc_rc=$?
    if [ "$_spc_rc" -eq 0 ] || [[ "$_spc_out" != *"SyncParametersClient is REFUSED by nano-ros"* ]]; then
        echo "ERROR: using rclcpp::SyncParametersClient did not fail with its refusal (rc=$_spc_rc)." >&2
        printf '%s\n' "$_spc_out" | tail -20 >&2
        exit 1
    fi

    # GitHub #6969 -- QoS stores upstream's rmw_qos_profile_t, so
    # get_rmw_qos_profile() writes through; every preset, every qos_table row
    # and a custom profile round-trip the C ABI, all as static_asserts, with
    # and without NROS_CPP_STD.
    _qsr=packages/api/nros-cpp/tests/compile/qos_storage_roundtrip.cpp
    test -f "$_qsr" || { echo "ERROR: $_qsr is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - QoS storage: round-trips and a write-through get_rmw_qos_profile() (GitHub #6969)"
    for _std_arm in "-DNROS_CPP_STD=1" ""; do
        # shellcheck disable=SC2086
        "$_cxx" -fsyntax-only -std=c++14 $_std_arm -Wall -Wextra -Werror -fno-exceptions -fno-rtti \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            "$_qsr"
    done

    # issue 3114 (W3b) -- upstream's `f.wait_for(10ms) == std::future_status::ready`
    # compiles on the ported surface of an RTOS toolchain: arm-none-eabi's
    # libstdc++ has no threads, so no `std::promise` (`share()` is refused), but
    # `<chrono>` and `std::future_status` are there, and that is all wait_for
    # needs. Hosted, and on arm-none-eabi with -DNROS_CPP_STD=1.
    _w3b_probe=packages/api/nros-cpp/tests/compile/future_wait_for_ported_rtos.cpp
    test -f "$_w3b_probe" || { echo "ERROR: $_w3b_probe is MISSING -- this check would pass on absence." >&2; exit 1; }
    echo "  - issue 3114: wait_for(10ms) on the ported surface, hosted and on arm-none-eabi (no std::promise)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti -DNROS_CPP_STD=1 \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        "$_w3b_probe"
    if command -v arm-none-eabi-g++ >/dev/null 2>&1; then
        arm-none-eabi-g++ -mcpu=cortex-m3 -mthumb -fsyntax-only -std=c++14 -fno-exceptions \
            -fno-rtti -DNROS_CPP_STD=1 \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            "$_w3b_probe" || {
            echo "check-cpp: wait_for does not compile on the RTOS ported surface (arm-none-eabi)" >&2
            exit 1
        }
    else
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cpp-future-wait-for-arm \
            "arm-none-eabi-g++ not on PATH (nros setup arm-none-eabi-gcc) -- the RTOS half of issue 3114's wait_for probe did not run"
    fi

    # GitHub #6954 -- the stock rclcpp client callback road (Client<S>::SharedPtr,
    # create_client<S>(name), async_send_request(req, cb)) compiles on an RTOS
    # toolchain with no std::promise. `cpp-runtime` runs it, both arms.
    _cpr=packages/api/nros-cpp/tests/compile/client_per_request_callback_runtime.cpp
    if command -v arm-none-eabi-g++ >/dev/null 2>&1; then
        echo "  - the stock client callback road on arm-none-eabi (no std::promise), GitHub #6954"
        arm-none-eabi-g++ -mcpu=cortex-m3 -mthumb -fsyntax-only -std=c++17 -fno-exceptions \
            -fno-rtti -DNROS_CPP_STD=1 \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/core/nros-rmw-abi/include \
            -Ipackages/platform/nros-platform-api/include \
            -Ipackages/api/nros-c/tests/run \
            "$_cpr" || {
            echo "check-cpp: Client<S>::SharedPtr + async_send_request(req, cb) does not compile on arm-none-eabi" >&2
            exit 1
        }
    else
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cpp-client-callback-arm \
            "arm-none-eabi-g++ not on PATH (nros setup arm-none-eabi-gcc) -- the RTOS half of the client-callback check did not run"
    fi

    # `nros_grep_q`, not `grep -q`: grep exits 1 for "no match" and >=2 for a
    # tool ERROR, and a bare `grep -q ... || finding` reports the second as the
    # first (issue 0726 — a forked grep that failed to start under a 32-way
    # fan-out was reported as a missing anchor, a false and specific claim).
    # shellcheck source=scripts/lib/grep-q.sh
    source scripts/lib/grep-q.sh
    # phase-417 stage 3 — the REFUSALS must FAIL, each with its OWN diagnostic.
    # Exit code alone is not enough: a typo in an include path also exits
    # non-zero and would read as "the refusal fired". So each is grepped for the
    # marker its message carries, and `test -f` runs first because a missing
    # file compiles to nothing and passes.
    #
    # `-DNROS_CPP_STD` since phase-438 W2, and the lane's own guard is why it is
    # here: without it `ros2_refuse_node_options_probe.cpp` still FAILED, but on
    # `'NodeOptions' is not a member of 'rclcpp'` rather than on the refusal —
    # the exact "broke for another reason, so this check proves nothing" case
    # the grep below exists to catch. A refusal probe must reach the refusal,
    # which means compiling in the flavour the refusal lives in.
    echo "  - phase-417 W4.e: the guard-condition surface INSTANTIATES (c++14 + -nostdinc++)"
    # `nros::GuardCondition`'s members are non-template methods on a
    # non-template class, so the header loop above PARSES them and compiles
    # none: a method nobody calls is never type-checked. This TU calls each —
    # `Node::create_guard_condition`, `trigger`, `is_valid`, and the polling
    # pair `is_triggered`/`clear` W4.e added so C++ can do what a polling C
    # caller always could. Built twice, hosted and freestanding, because the
    # polling pair must reach an image with no STL (issue 0332's lane).
    test -f packages/api/nros-cpp/tests/compile/guard_condition_surface.cpp || { \
        echo "ERROR: guard_condition_surface.cpp is MISSING -- this check passes on absence." >&2; \
        exit 1; }
    for _gc_arm in "" "-nostdinc++ -isystem $_threadx_shim"; do
        # shellcheck disable=SC2086
        "$_cxx" -fsyntax-only -std=c++14 -ffreestanding -fno-exceptions -fno-rtti $_gc_arm \
            -I"$cppgen" \
            -I"$cgen" \
            -Ipackages/api/nros-cpp/include \
            -Ipackages/api/nros-c/include \
            -Ipackages/platform/nros-platform-api/include \
            packages/api/nros-cpp/tests/compile/guard_condition_surface.cpp || {
            echo "check-cpp: the guard-condition surface does not compile (arm: ${_gc_arm:-hosted})" >&2
            exit 1
        }
    done
    echo "  - phase-417: the refusals FAIL, each naming its own constraint"
    # `unbounded_wait{,_dispatch,_handle}` are ONE concept at THREE sites since
    # the 2026-09-28 phase-456 W9 gap closure put `wait_for_service` back on the
    # dispatch client and its handle. Three TUs, not one, for the reason
    # phase-417 stated when it split the service and action halves: an
    # expected-failure compile proves only that a file does not build.
    for probe in node_options system_defaults_qos service_callback \
                 unbounded_spin unbounded_wait unbounded_wait_dispatch \
                 unbounded_wait_handle unbounded_action_wait multi_threaded_executor \
                 subscription_callback remove_node generic_by_name; do \
        f="packages/api/nros-cpp/tests/compile/ros2_refuse_${probe}_probe.cpp"; \
        test -f "$f" || { echo "ERROR: $f is MISSING -- this check passes on absence." >&2; exit 1; }; \
        if "$_cxx" -fsyntax-only -std=c++14 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
               -I"$cppgen" -I"$cgen" \
               -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
               -Ipackages/platform/nros-platform-api/include "$f" 2>"tmp/refuse-$probe.log"; then \
            echo "ERROR: $f COMPILED. The refusal for '$probe' is not firing." >&2; exit 1; \
        fi; \
        nros_grep_q "REFUSED by nano-ros" "tmp/refuse-$probe.log" && _rc=0 || _rc=$?; \
        if [ "$_rc" -ne 0 ]; then \
            echo "ERROR: $f failed WITHOUT the refusal diagnostic -- it broke for" >&2; \
            echo "       another reason, so this check proves nothing. See tmp/refuse-$probe.log" >&2; \
            exit 1; \
        fi; \
    done

    # #6840 -- an action Result type from codegen 21 or older (no
    # GetResult_Response codec) is refused ONCE, readably, naming `nros configure`,
    # and never as a missing member deep in a template.
    echo "  - an action Result from codegen 21 is REFUSED, naming nros configure"
    f="packages/api/nros-cpp/tests/compile/ros2_refuse_codegen21_action_result_probe.cpp"; \
    test -f "$f" || { echo "ERROR: $f is MISSING -- this check passes on absence." >&2; exit 1; }; \
    if "$_cxx" -fsyntax-only -std=c++14 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
           -I"$cppgen" -I"$cgen" \
           -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
           -Ipackages/platform/nros-platform-api/include "$f" 2>"tmp/refuse-codegen21-result.log"; then \
        echo "ERROR: $f COMPILED. A codegen-21 action Result was accepted." >&2; exit 1; \
    fi; \
    for _needle in "REFUSED by nano-ros" "nros configure"; do \
        nros_grep_q "$_needle" "tmp/refuse-codegen21-result.log" && _rc=0 || _rc=$?; \
        if [ "$_rc" -ne 0 ]; then \
            echo "ERROR: $f failed WITHOUT '$_needle' -- see tmp/refuse-codegen21-result.log" >&2; \
            exit 1; \
        fi; \
    done; \
    nros_grep_q -E "has no member|is not a member" "tmp/refuse-codegen21-result.log" && _rc=0 || _rc=$?; \
    if [ "$_rc" -eq 0 ]; then \
        echo "ERROR: $f also failed with a raw missing-member error; the refusal must be the only one." >&2; \
        echo "       See tmp/refuse-codegen21-result.log" >&2; \
        exit 1; \
    fi

    # issue 3003 -- `rclcpp::Executor` is NOT movable: its context points
    # into itself. C++14, the lowest standard a toolchain builds nros-cpp
    # with. The diagnostic is matched on the deleted move, in either
    # compiler's words (GCC "use of deleted function ...Executor(...&&)",
    # clang "call to deleted constructor of 'rclcpp::Executor'"), so a TU
    # broken for another reason fails this check rather than passing it.
    echo "  - rclcpp::Executor: a move FAILS, naming the deleted move"
    f="packages/api/nros-cpp/tests/compile/executor_move_probe.cpp"; \
    test -f "$f" || { echo "ERROR: $f is MISSING -- this check passes on absence." >&2; exit 1; }; \
    if "$_cxx" -fsyntax-only -std=c++14 -DNROS_CPP_STD=1 -fno-exceptions -fno-rtti \
           -I"$cppgen" -I"$cgen" \
           -Ipackages/api/nros-cpp/include -Ipackages/api/nros-c/include \
           -Ipackages/platform/nros-platform-api/include "$f" 2>"tmp/executor-move.log"; then \
        echo "ERROR: $f COMPILED. rclcpp::Executor is movable again." >&2; exit 1; \
    fi; \
    nros_grep_q -E "deleted (function|constructor).*Executor" "tmp/executor-move.log" && _rc=0 || _rc=$?; \
    if [ "$_rc" -ne 0 ]; then \
        echo "ERROR: $f failed WITHOUT naming the deleted move -- it broke for" >&2; \
        echo "       another reason, so this check proves nothing. See tmp/executor-move.log" >&2; \
        exit 1; \
    fi

    echo "  - declared QoS depth: the three cases COMPILE (c++17)"
    "$_cxx" -fsyntax-only -std=c++17 -fno-exceptions -fno-rtti \
        -Ipackages/api/nros-cpp/tests/compile/declared-qos-fixture \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/declared_qos_depth.cpp
    # ...and a DISAGREEMENT must not. NEGATIVE assertion, and the one that makes
    # the check reachable rather than merely correct: six mechanisms in this
    # campaign were right and never ran. The positive TU above is compiled FIRST
    # so a missing include path or a fixture that matches nothing shows up as a
    # failure there, not as a silent pass here — an expected-failure compile
    # cannot tell "the assertion fired" from "the file is not there".
    test -f packages/api/nros-cpp/tests/compile/declared_qos_depth_probe.cpp || { \
        echo "ERROR: declared_qos_depth_probe.cpp is MISSING -- the expected-failure check" >&2; \
        echo "       below would PASS on a missing file, which is why this asserts first." >&2; \
        exit 1; \
    }
    echo "  - declared QoS depth: a MISMATCH fails the build (c++17, expected failure)"
    _dq_out="$("$_cxx" -fsyntax-only -std=c++17 -fno-exceptions -fno-rtti \
        -Ipackages/api/nros-cpp/tests/compile/declared-qos-fixture \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/declared_qos_depth_probe.cpp 2>&1)" && { \
        echo "ERROR: declared_qos_depth_probe.cpp COMPILED. The fixture declares" >&2; \
        echo "       /chatter at depth 1 (declared_qos.yaml) and the call site passes" >&2; \
        echo "       nros::QoS(10); NROS_SUBSCRIBE's static_assert did not fire, so the" >&2; \
        echo "       declared depth is not reaching the compiler and nothing is checked." >&2; \
        exit 1; \
    }
    # A rejection is not enough: it must be OUR rejection, naming the topic and
    # BOTH depths. A typo or a missing header would also exit non-zero, and a
    # diagnostic the reader cannot act on is the same as no diagnostic.
    for _want in '"/chatter"' 'declared_depth_agrees<1, 10>' 'contract.yaml'; do \
        case "$_dq_out" in \
            *"$_want"*) ;; \
            *) echo "ERROR: the declared-depth diagnostic does not contain: $_want" >&2; \
               echo "       It must name the TOPIC and BOTH depths, or a reader cannot tell" >&2; \
               echo "       which subscription is wrong or which of the two numbers to fix." >&2; \
               echo "--- compiler said ---" >&2; echo "$_dq_out" >&2; \
               exit 1 ;; \
        esac; \
    done
    # phase-446 W6 -- the DECLARED parameters: every lookup `Node`'s
    # boot check makes is constexpr, so the TU asserts each answer against the
    # fixture table (and that the table was found at all).
    test -f packages/api/nros-cpp/tests/compile/declared-params-fixture/rclcpp/detail/nros_declared_params_generated.h || { \
        echo "ERROR: the declared-params fixture header is MISSING -- declared_params.cpp" >&2; \
        echo "       would compile against an empty table and assert nothing real." >&2; \
        exit 1; \
    }
    echo "  - declared parameters: the boot check's lookups agree with the table (c++17)"
    "$_cxx" -fsyntax-only -std=c++17 -fno-exceptions -fno-rtti \
        -Ipackages/api/nros-cpp/tests/compile/declared-params-fixture \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/declared_params.cpp
    # phase-379 W6 decision 1 — the receive verb under its rclcpp name.
    # `Subscription<M>::take` / `take_serialized` / `take_sequence` /
    # `take_validated` and `PollService<S>::take_request` (the `try_recv*`
    # forwarders were deleted by phase-482 W6). The header `-fsyntax-only`
    # loop above only PARSES the templates; this TU INSTANTIATES them.
    echo "  - receive verbs instantiate (c++14)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/receive_verb_aliases.cpp
    # phase-427 W8 — the error channel is ONE template, and neither half of it
    # may be silently discarded.
    #
    # POSITIVE FIRST, and it is not a formality here: the positive TU includes
    # the umbrella, so it also asserts that OUR OWN headers never drop a
    # `Result`. Writing it is what found `rclcpp::shutdown()` discarding
    # `nros::shutdown()` and returning `true` unconditionally.
    for probe in result_nodiscard result_nodiscard_probe; do \
        test -f "packages/api/nros-cpp/tests/compile/$probe.cpp" || { \
            echo "ERROR: $probe.cpp is MISSING -- the expected-failure checks below" >&2; \
            echo "       would PASS on a missing file, which is why this asserts first." >&2; \
            exit 1; \
        }; \
    done
    echo "  - phase-427 W8: a CHECKED result compiles clean (c++14, -Werror=unused-result)"
    "$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti \
        -Werror=unused-result -Werror=deprecated-declarations \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/result_nodiscard.cpp
    # ...and a DISCARDED one must not. Exit code alone would also be produced by
    # a typo in an include path, so the diagnostic is counted: BOTH halves of
    # the channel are discarded in that TU, `NROS_NODISCARD` sits on the
    # template and on its `void` specialization separately, and an attribute
    # lost from either one is exactly the silence this asserts against.
    echo "  - phase-427 W8: a DISCARDED result fails the build (expected failure, both halves)"
    _nd_out="$("$_cxx" -fsyntax-only -std=c++14 -fno-exceptions -fno-rtti -Werror=unused-result \
        -I"$cppgen" \
        -I"$cgen" \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/api/nros-c/include \
        -Ipackages/platform/nros-platform-api/include \
        packages/api/nros-cpp/tests/compile/result_nodiscard_probe.cpp 2>&1)" && { \
        echo "ERROR: result_nodiscard_probe.cpp COMPILED. A discarded nros::Result is" >&2; \
        echo "       not a diagnostic, so NROS_NODISCARD is reaching no caller and a" >&2; \
        echo "       failed operation can be dropped in silence." >&2; \
        exit 1; \
    }
    _nd_hits="$(printf '%s\n' "$_nd_out" | grep -c 'unused-result' || true)"
    if [ "${_nd_hits:-0}" -lt 2 ]; then \
        echo "ERROR: the discarded-result probe failed with $_nd_hits unused-result" >&2; \
        echo "       diagnostic(s), expected 2 (Result and ResultOf<int>). It broke for" >&2; \
        echo "       another reason, or one of the two attributes is not firing." >&2; \
        echo "--- compiler said ---" >&2; echo "$_nd_out" >&2; \
        exit 1; \
    fi
    # issue 0201 — HeapSequence element-destructor RUNTIME probe: compiled AND
    # executed (counting allocator in the TU; asserts zero live allocations
    # across dtor / move-assign / clear / reserve-relocation of a two-level
    # heap element shape).
    echo "  - HeapSequence element-lifetime runtime probe (c++14)"
    "$_cxx" -std=c++14 -fno-exceptions -fno-rtti \
        -Ipackages/api/nros-cpp/include \
        -Ipackages/platform/nros-platform-api/include \
        -o "$gen/nros-cpp-tests-headers"/heap_sequence_lifetime \
        packages/api/nros-cpp/tests/compile/heap_sequence_lifetime.cpp
    "$gen/nros-cpp-tests-headers"/heap_sequence_lifetime
    echo "cpp-headers: OK"

# nros-cpp clippy: the embedded cyclone coordinate (issue 0730) and the
# zenoh-cffi + posix + humble set, each in its own target dir (issue 1354).
# Split out of `cpp` (issue 2683).
[private]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0730")]
cpp-clippy:
    #!/usr/bin/env bash
    set -e
    # Writes only into the dir it creates, so a fresh tree holds (read from
    # the recipe, not the disk).
    python3 scripts/lib/cpp_gate_own_dirs.py cpp-clippy
    # The shared head of the four `cpp-*` gates; its rationale is
    # written once, in `cpp-runtime`.
    source scripts/build/cargo.sh
    gen_cyclone_embedded="$(nros_scoped_target_dir check-cpp-cyclone-embedded)"
    gen_clippy_zenoh="$(nros_scoped_target_dir check-cpp-clippy-zenoh)"
    pe_dir="$(nros_scoped_target_dir check-cpp-param-services)"
    br_dir="$(nros_scoped_target_dir check-cpp-bridge)"
    trc_dir="$(nros_scoped_target_dir check-cpp-trace)"
    gen="$(nros_scoped_target_dir check-cpp)"
    export CARGO_TARGET_DIR="$gen"
    placed="$gen/placed"
    cgen="$(nros_locate_artifact c-include --placed-dir "$placed")"
    cppgen="$(nros_locate_artifact cpp-include --placed-dir "$placed")"
    nros_cargo_placed "$placed" nros-cpp nros-c -- build -p nros-c -p nros-cpp --no-default-features --features "{{C_API_SHIPPED_FEATURES}}" --quiet
    # profile-literal-ok: unprofiled: the archive is from the plain `cargo build`
    # above, so `target/debug/` IS its derived output dir.
    nros_cpp_lib="$gen/debug/libnros_cpp.a"
    mkdir -p "$gen/nros-cpp-tests-clippy"
    echo "Checking nros-cpp clippy..."
    # issue 0730 — the (zephyr-embedded × C++ × cyclonedds) coordinate is a
    # pairwise-class gap no runtime tier covers (cyclone fixtures run on
    # native_sim, which appends `,std`), and it failed E0599 at COMPILE time:
    # the cyclone branch was the one bare-`rmw-cffi` composition, so
    # `TransportError::BackendDynamic` (alloc-gated) vanished under the
    # exhaustive mapper. Check that exact composition on an embedded target.
    # The feature string is READ FROM the zephyr module's cyclone branch, so
    # this gate follows the lane instead of being a second spelling of it.
    if grep -qx aarch64-unknown-none <<<"$(rustup target list --installed)"; then
        _cyc_features="$(sed -n '/CONFIG_NROS_RMW_CYCLONEDDS/,/endif()/ s/.*set(_nros_cpp_features "\([^"]*\)").*/\1/p' zephyr/CMakeLists.txt | head -1)"
        if [ -z "$_cyc_features" ]; then
            echo "check-cpp: could not extract the cyclone _nros_cpp_features line from zephyr/CMakeLists.txt" >&2
            exit 1
        fi
        # issue 1547 — the module spells the edition as `${_nros_edition_feature}`,
        # resolved by cmake from `cmake/NanoRosRosEdition.cmake`. This reads the
        # TEXT, so expand it the way a default configure does: from that file's
        # one default, not a literal here. Any other `${…}` left over is a
        # string this extraction cannot evaluate, and cargo would reject it as
        # an unknown feature — say so here instead.
        _cyc_edition="$(sed -n 's/^set(NROS_DEFAULT_ROS_EDITION "\([a-z]*\)".*/\1/p' cmake/NanoRosRosEdition.cmake)"
        if [ -z "$_cyc_edition" ]; then
            echo "check-cpp: could not read NROS_DEFAULT_ROS_EDITION from cmake/NanoRosRosEdition.cmake" >&2
            exit 1
        fi
        _cyc_features="${_cyc_features//'${_nros_edition_feature}'/ros-$_cyc_edition}"
        case "$_cyc_features" in
            *'${'*)
                echo "check-cpp: unexpanded cmake variable in the extracted cyclone features: $_cyc_features" >&2
                exit 1 ;;
        esac
        echo "  - embedded cyclone coordinate (issue 0730): ${_cyc_features},panic-platform @ aarch64-unknown-none"
        # issue 1354 — its own dir, same reason as the zenoh clippy below: a
        # different feature set writes a different config header.
        # Issue 2722 -- clippy, not check: same compile, and this set is
        # read from zephyr/CMakeLists.txt at run time, so the derived lint
        # lane (built-feature-sets-clippy) cannot spell it.
        CARGO_TARGET_DIR="$gen_cyclone_embedded" \
            cargo clippy -p nros-cpp --no-default-features \
            --features "${_cyc_features},panic-platform" \
            --target aarch64-unknown-none --quiet -- -D warnings
    else
        echo "  - embedded cyclone coordinate (issue 0730): SKIP — aarch64-unknown-none not installed"
    fi
    echo "  - nros-cpp clippy (zenoh-cffi + posix + humble)"
    # issue 1354 — a DIFFERENT feature set, so a different target dir.
    #
    # This is the same collision the lane-level dirs fix, one scale down and
    # across RUNS rather than across gates: `nros-cpp`'s build script writes
    # `nros_cpp_config_generated.h` per build with no feature in its path, so
    # this step used to leave a `rmw_zenoh_cffi` header behind in the lane's own
    # dir. The NEXT run then compiled a runtime probe against it while linking
    # the archive built at the top of the recipe from the shipped features, and
    # the config-variant interlock caught it:
    #   header  NROS_CPP_CONFIG_VARIANT "…_rmw_cffi_rmw_zenoh_cffi_ros_humble_std"
    #   archive nros_cpp_config_variant_…_rmw_cffi_ros_humble_std
    # Green on a fresh dir, red on the second run — which is why it read as a
    # race rather than as a lane that overwrites its own input.
    CARGO_TARGET_DIR="$gen_clippy_zenoh" \
        cargo clippy --quiet -p nros-cpp --no-default-features --features "alloc,env,log,panic-platform,rmw-cffi,platform-posix,ros-humble"
    echo "cpp-clippy: OK"

# `decoupling` is REWRITTEN, not retired (phase-444 W4.b, issue 1219, which
# asked for one or the other). Phase 104.A.4's guard asserted that `nros` +
# `nros-node` carry no concrete RMW *or platform* Cargo dep, and its header had
# said since 2026-06-09 that RFC-0031 reversed the goal, that it was EXPECTED TO
# FAIL, and that it was therefore un-wired. Measured on 2026-09-11: it PASSES.
# So what shipped was an un-wired gate nobody could read a verdict from.
#
# The RMW half IS gone by design (RFC-0031 restored `?/` forwarding and optional
# backend deps) — and is covered from the other side anyway: `rmw-agnostic`
# reads both of those manifests among 13 files and refuses a NEW backend name in
# either. The PLATFORM half is a live rule with no other gate, so that is what
# the script asserts now, and it is ON this lane instead of advisory in a
# workflow step no merge-gating event ran.
[group("check")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-1219")]
decoupling:
    @bash scripts/check-decoupling.sh

# Per-platform (board, rmw) dependency-chain resolution — proves each cell's dep
# chain resolves (nros setup --dry-run + codegen + cargo tree, no compile). The
# `check.yml` step (SSoT). Needs ROS 2 sourced (for std_msgs .msg defs) + the
# nros CLI; SKIPS cleanly when ROS isn't sourced so `just check` still runs
# everywhere (CI sources ROS).
[private]
[group('needs:ros2')]
[metadata("tier", "post-build", "post-submit.yml runs it by name; needs codegen output")]
[metadata("topic", "compile-lanes")]
dep-chain:
    #!/usr/bin/env bash
    set -e
    if [ -z "${AMENT_PREFIX_PATH:-}" ]; then
        if [ -f /opt/ros/humble/setup.bash ]; then
            source /opt/ros/humble/setup.bash
        else
            # shellcheck source=scripts/build/check-skip.sh
            source scripts/build/check-skip.sh
            nros_check_skip dep-chain "ROS 2 not sourced (AMENT_PREFIX_PATH unset)"; exit 0
        fi
    fi
    # `setup-launch-resolve` too, since phase-445 W3b, for the reason
    # `scaffold-journey` states: an example leaf carries a `system.toml`, so
    # `nros configure` — which step 2b of the script runs to write the leaf's
    # `[patch.crates-io]` table — resolves its SystemModel through
    # `nros-launch-resolve` and REFUSES to skip it. Without the resolver every
    # cell reported `no matching package named 'nros' found` from `cargo tree`,
    # three steps downstream of the actual refusal; post-submit was red on all
    # 8 cells from 2026-09-10 to 2026-09-11 with that as its only symptom.
    # Called from the BODY, not listed beside a dependency: a dependency list is
    # an ORDER to `check-lane-contracts` (issue 1030), and nothing here needs to
    # run before it.
    just setup-launch-resolve
    source scripts/build/cargo.sh
    NROS="$(nros_cli_bin)" scripts/ci/dep-chain-check.sh

# Embedded feature-unification guard — no `feature "std"` activation path may
# reach an embedded target's production-link view. The `check.yml` step (SSoT).
[private]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
embedded-feature-unification:
    #!/usr/bin/env bash
    set -e
    # shellcheck source=scripts/lib/grep-q.sh
    source scripts/lib/grep-q.sh
    tree=$(cargo tree -p nros-serdes --edges=normal,build \
        --target thumbv7em-none-eabihf --no-default-features --workspace 2>&1)
    # issue 0726/0732 — a `grep -q` that cannot start reports "no `std` here",
    # which is this gate's PASS. A pipe makes it likelier still: the writer sees
    # SIGPIPE when grep dies early. `nros_grep_q` exits 2 rather than verdicting.
    nros_grep_q 'feature "std"' <<<"$tree" && found=0 || found=$?
    if [ "$found" -eq 0 ]; then
        echo "feature std activation paths under embedded target:" >&2
        echo "$tree" | grep -B2 'feature "std"' | head -50 >&2
        echo "Move the offending dep under [target.'cfg(not(target_os = \"none\"))'.dependencies]." >&2
        exit 1
    fi
    echo "no feature std paths under embedded target."

# issue 0560 reason 2 — `setup-launch-resolve` was a dependency of
# `build-test-fixtures` and NOTHING else, so a compile regression in the resolver
# waited for whoever next ran the ~40-minute fixture lane rather than failing its
# author. #560 gated the LOCK drift (sub-second, in `check-fast`); this covers
# the compile, which needs a build tier.
#
# It invokes the REAL recipe rather than a second `cargo check` spelling: same
# profile, same flags, and it catches link errors a `cargo check` would miss —
# ~14 s warm against 6 s, which is the cheaper half of the trade. The artifact it
# leaves is the one `nros configure` wants anyway.
#
# SKIPS when the submodule is absent, so `just check` still runs on a bare clone.
# That is deliberately NOT what `setup-launch-resolve` itself does: issue 0409
# made that recipe FAIL there, because its job is to produce the binary and
# exiting 0 without one let `nros configure` run on a stale resolver. A verification
# lane answers a different question — "can this be checked?" — and the honest
# answer without the submodule is no.
[private]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0560")]
launch-resolve-builds:
    #!/usr/bin/env bash
    set -euo pipefail
    resolve="packages/cli/third-party/play_launch/src/ros-launch-resolve/resolve/Cargo.toml"
    if [ ! -f "$resolve" ]; then
        echo "[check-launch-resolve-builds] SKIP — play_launch submodule not initialised"
        echo "    git submodule update --init packages/cli/third-party/play_launch"
        exit 0
    fi
    just setup-launch-resolve

# Issue 0816 — the book promises no-alloc integrations and nothing verified the
# LINKED image; a Cargo feature gate is necessary and not sufficient, because a
# vendored C dependency or a weak-symbol fallback pulls an allocator in without
# any feature moving.
#
# Two halves, two lanes. The IMAGE half is `just ci l3`: it builds
# `heap-free-poc-mps2` (nros without `alloc`; executor open/install/spin plus
# the core ParameterServer) and runs `--tier heap-free` on the linked ELF. THIS
# recipe is the BOOK half and is buildless: `--claims` harvests every line of
# `book/src/**/*.md` with no-alloc wording and fails unless each is rostered —
# an `image` row must name an image the L3 recipe really checks (read from
# `just/ci.just`, so it cannot go stale toward OK), and every other row says
# why the sentence is not a promise about an image. It was in `build-serial`
# (schedule-only) while this comment said "fast line"; it is on the fast line
# now, because a book edit is exactly what a PR changes.
#
# The `--tier unified` object check is green on the zenoh funnel and red on a
# cyclone leaf (`operator new` in four TUs), so it waits on a fix or an
# `--allow` carrying a tracked issue id.
[private]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0816")]
no-alloc-image:
    @python3 scripts/check-no-alloc-image.py --claims

# no_std core-crate compile check across the embedded targets `gate.yml` runs on
# schedule/dispatch (`just check no-std`, .github/workflows/gate.yml:982). Bare
# portable crates only — no SDKs, no link.
[group("ci")]
[metadata("tier", "post-build", "gate.yml + `just ci` run it by name; cross-compiles riscv32")]
[metadata("topic", "compile-lanes")]
no-std:
    #!/usr/bin/env bash
    set -e
    # The CORE half is DERIVED (issue 1212): every crate under `packages/core`
    # that has not declared itself host-only. It used to be a literal, and the
    # literal was one of five disagreeing answers to "what is core" — it named 7
    # of the 9 core crates, missing `nros-serdes-packed` and
    # `nros-executor-layout`, the latter of which appeared in no core-crate list
    # anywhere in the repo. Both build clean on both targets; adding them is a
    # ratchet, not work. `check-core-crates-are-no-std` reads the same
    # derivation, so a crate cannot be in one and not the other.
    core_crates="$(python3 scripts/lib/core_crates.py --cargo-flags)"
    # Fail loudly on an EMPTY derivation. `set -e` already ends the recipe when
    # the deriver exits non-zero, but a deriver that succeeded over nothing
    # would leave `$crates` holding only the five extras below — a lane covering
    # less than it claims while printing "no-std OK.", which is the exact
    # failure this issue is about. Same reason `host-only-members.sh` refuses to
    # emit an empty list.
    if [ -z "$core_crates" ]; then
        echo "check-no-std: scripts/lib/core_crates.py derived NO core crates." >&2
        echo "  Refusing to run a lane that would silently cover only the extras." >&2
        exit 1
    fi
    # And the crates this lane covers BEYOND the core. These stay literal
    # because they are this lane's reach, not the definition: `nros` is the
    # façade, `nros-platform` and `nros-platform-critical-section` are the
    # portable slice of the platform layer, and `nros-platform-api` /
    # `nros-platform-cffi` are two of the three vtable seams. The third,
    # `nros-rmw-cffi`, is Cortex-M only (pointer atomics) and is added per
    # target below.
    crates="$core_crates -p nros-platform-api -p nros-platform-cffi \
        -p nros-platform-critical-section -p nros-platform -p nros"
    # phase-359 W1 — the four platform/façade crates joined 2026-08-15. This
    # lane covered 9 of the 32 crates that DECLARE `no_std`, and `nros-node` —
    # the one with 85 of the ~190 `cfg(feature = "std")` sites, i.e. the crate
    # where a `std::` slip is most likely — was not among them. Until now the
    # only thing catching such a slip was an embedded fixture build: a real
    # backstop, but a ~40-minute one that fails whoever runs it rather than its
    # author.
    #
    # `$rmw_crates` below is NOT redundant with `$crates`, and the reason is the
    # whole point of the work item. `nros-node`'s executor lives behind
    # `#[cfg(any(has_rmw, test))]` — `has_rmw` is set by build.rs only when an
    # RMW feature is on — so a bare `--no-default-features` check compiles the
    # crate SHELL and none of the 85 sites. Verified rather than assumed: a
    # `std::string::String` planted in `node_record.rs` passes the bare check
    # (0.06s, cached) and fails the RMW-enabled one with
    # `cannot find module or crate `std``. A lane that only ran the bare check
    # would have been decoration — the issue-0196 shape, in a gate written to
    # prevent it.
    #
    # Still NOT covered: the board/platform-specific crates (they need SDKs and
    # a linker, which this lane deliberately excludes).
    rmw_crates="-p nros-node -p nros"
    # issue 0814 — the LENDING slice, heap-free. `nros-rmw-cffi/lending` and
    # `nros-node/rmw-lending` are the whole zero-copy surface, and NOTHING
    # builds them: the feature is enabled by exactly one crate in the tree
    # (`packages/testing/nros-tests`, and it names `platform-posix` while doing
    # it), it appears zero times under `cmake/` and `zephyr/`, and
    # `nros-rmw-zenoh-staticlib` declares no forwarder. So the one surface
    # sold as "for RAM-tight embedded targets" was compiled for no embedded
    # target at all, and the C half of it had in fact stopped compiling
    # entirely when issue 0812 retyped the loan token — for months, silently,
    # because no lane looked.
    #
    # This is a RATCHET, not new work: both rows passed before they were
    # written (measured on thumbv7em-none-eabi and re-measured on this lane's
    # two targets). What it buys is that they cannot quietly stop.
    #
    # NO `alloc`, deliberately — that combination is the one issue 0814's
    # `try_lend_slot` fix is about, and it is the tier where a heap is denied
    # outright.
    #
    # Why not a QEMU lane, which issue 0814 originally proposed: it would not
    # prove what it appears to. zenoh-pico memcpys the payload into a
    # non-expandable wire buffer regardless of whether we aliased it
    # (`_z_buf_encode` takes its no-copy branch only for an expandable wbuf;
    # every transport builds its TX wbuf with `_z_wbuf_make(mtu, false)`), so a
    # green "zero-copy works on hardware" lane would be green while every byte
    # is still copied. This costs seconds and catches the class that actually
    # bit.
    #
    # NOT here: `nros-c --features rmw-cffi,lending`. Its build script needs
    # `arm-none-eabi-gcc` for the C anchor, and SDK-needing crates are what
    # this lane deliberately excludes (see the note above). Its host-target
    # row lives in `check::workspace-features` instead — same class, same
    # issue, a lane that can afford it.
    lending_feats="nros-rmw-cffi/lending,nros-node/rmw-cffi,nros-node/rmw-lending"
    # `rustup target add` FIRST, serially: two concurrent adds of different
    # targets touch the same toolchain dir.
    for target in thumbv7m-none-eabi riscv32imc-unknown-none-elf thumbv6m-none-eabi; do
        rustup target add "$target" >/dev/null 2>&1 || true
    done
    # issue 2206 — thumbv6m (Cortex-M0/M0+, a Zephyr Pico image) is the CAS-less
    # ARM target, and the one a CAS-only site breaks without anything else
    # noticing: riscv32imc is CAS-less too, but `log-compat` (the `log` facade
    # bridge every Zephyr C/C++ image installs) was checked on neither, which is
    # how `install_log_crate_bridge` stayed atomic-only. Both CAS-less targets
    # now check that slice; the C++ half (`nros-cpp`'s drop throttle) needs the
    # cross C compiler, so it lives in the feature sweep's CROSS table.
    logcompat="-p nros-log -p nros-platform-cffi --no-default-features --features nros-log/log-compat,nros-platform-cffi/log-compat"
    # Issue 2962 -- on a target with no atomic CAS, portable-atomic needs a
    # backend, and choosing it belongs to whatever stands in for the IMAGE: no
    # library chooses it (`check portable-atomic-backend`). This lane builds
    # libraries alone, so the lane is the image here and states the backend
    # itself, scoped to the target. riscv32imc already gets the same cfg from
    # the root `.cargo/config.toml` (single-hart ESP32-C3). Without this,
    # PR #4847's fix failed this lane on thumbv6m and was reverted for nros12.
    export CARGO_TARGET_THUMBV6M_NONE_EABI_RUSTFLAGS="--cfg=portable_atomic_unsafe_assume_single_core"
    # The targets are independent `cargo check`s, so run them under the
    # jobserver rather than back to back (phase-336 W7). nros-rmw-cffi needs ptr
    # atomics — Cortex-M only (riscv32imc lacks them; mirrors ci.yml's per-target
    # crate set).
    source scripts/build/jobserver-pool.sh
    printf '%s\n' \
        "echo '== check-no-std: thumbv7m-none-eabi ==' && cargo check $crates -p nros-rmw-cffi --no-default-features --target thumbv7m-none-eabi" \
        "echo '== check-no-std: riscv32imc-unknown-none-elf ==' && cargo check $crates --no-default-features --target riscv32imc-unknown-none-elf" \
        "echo '== check-no-std: executor slice (alloc+rmw-cffi), thumbv7m ==' && cargo check $rmw_crates --no-default-features --features alloc,rmw-cffi --target thumbv7m-none-eabi" \
        "echo '== check-no-std: executor slice (alloc+rmw-cffi), riscv32imc ==' && cargo check $rmw_crates --no-default-features --features alloc,rmw-cffi --target riscv32imc-unknown-none-elf" \
        "echo '== check-no-std: lending slice (NO alloc), thumbv7m ==' && cargo check -p nros-rmw-cffi -p nros-node --no-default-features --features $lending_feats --target thumbv7m-none-eabi" \
        "echo '== check-no-std: lending slice (NO alloc), riscv32imc ==' && cargo check -p nros-rmw-cffi -p nros-node --no-default-features --features $lending_feats --target riscv32imc-unknown-none-elf" \
        "echo '== check-no-std: thumbv6m-none-eabi ==' && cargo check $crates -p nros-rmw-cffi --no-default-features --target thumbv6m-none-eabi" \
        "echo '== check-no-std: executor slice (alloc+rmw-cffi), thumbv6m ==' && cargo check $rmw_crates --no-default-features --features alloc,rmw-cffi --target thumbv6m-none-eabi" \
        "echo '== check-no-std: lending slice (NO alloc), thumbv6m ==' && cargo check -p nros-rmw-cffi -p nros-node --no-default-features --features $lending_feats --target thumbv6m-none-eabi" \
        "echo '== check-no-std: log-compat slice, thumbv6m ==' && cargo check $logcompat --target thumbv6m-none-eabi" \
        "echo '== check-no-std: log-compat slice, riscv32imc ==' && cargo check $logcompat --target riscv32imc-unknown-none-elf" \
        | nros_pool_run no-std
    echo "no-std OK."

# nros-node's `std`-gated unit tests. `just test-all` runs `cargo nextest
# --workspace`, which builds each crate with its OWN default features — and
# `std` is not one of nros-node's — so seven `#[cfg(feature = "std")]` tests in
# `executor/tests.rs` existed in no lane at all. Confirmed against a full tier-1
# sweep: 152 `nros-node` cases ran and not one of those seven was among them.
#
# A test nothing runs is worse than no test, and this is what that costs:
# `violations_beyond_the_ring_are_counted` (issue 0514's overflow-counting
# proof) asked for `MAX_VIOLATIONS + 4` callback slots against a `MAX_CBS` whose
# default has been 4 since 2026-03, so it panicked `ExecutorFull` on the fifth
# `register_timer`. It had NEVER passed — it landed broken 2026-08-11 and no
# lane noticed for four days.
#
# Same shape as issue 0319 (a backend suite with no lane, red on main for two
# days) and the issue-0196 rule generally: a gate whose coverage is narrower
# than the thing it is supposed to enforce.
#
# issue 0687 added the second entry: `nros`'s `env` module — the tree's one
# reader of the process environment — is behind a non-default `env` feature for
# the same reason, so its 11 tests were in no lane the hour they were written.
# Same recipe, because it is the same defect class, not a new one.
# RFC-0108 D9 (issue 2675, phase-573 W2) -- a callback that calls back into the
# executor dispatching it, run under Miri with Tree Borrows. A C or C++ callback
# reaches the executor again from its handle, a raw pointer, so the dispatch
# path must hold no reference into the executor across a callback; only Miri
# can tell an aliased `&mut` from a sound one, and a normal `cargo test` of the
# same cases passes either way. The harness is `executor::tests::reentry`.
#
# `-Zmiri-ignore-leaks`: each case leaks its executor's backing on purpose (the
# static a callback reaches it through outlives the test). Measured: 11 s cold,
# 6 s warm on 32 cores.
#
# EXEMPT because it needs the pinned nightly's `miri` component, which the
# merge-gating images do not carry; host-tests.yml's daily `miri` job installs
# it and runs this by name.
[metadata("tier", "live", "needs the pinned nightly's `miri` component; host-tests.yml's daily `miri` job installs it and runs this by name (phase-573 W2)")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0514")]
miri-executor-reentry:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! cargo +{{NIGHTLY}} miri --version >/dev/null 2>&1; then
        echo "miri-executor-reentry: no \`miri\` for {{NIGHTLY}}." >&2
        echo "  rustup component add miri rust-src --toolchain {{NIGHTLY}}" >&2
        exit 1
    fi
    rc=0
    out="$(MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-ignore-leaks" \
        cargo +{{NIGHTLY}} miri test -p nros-node --lib \
        --features alloc,log,sim-time,param-services,lifecycle-services \
        executor::tests::reentry 2>&1)" || rc=$?
    printf '%s\n' "$out"
    [ "$rc" -eq 0 ] || exit "$rc"
    # Phase-573 W3 -- a borrowed executor over its owner's session.
    rc=0
    out2="$(MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-ignore-leaks" \
        cargo +{{NIGHTLY}} miri test -p nros-node --lib \
        --features alloc,log,sim-time,param-services,lifecycle-services \
        p274_w1_sched_task_executor_tests 2>&1)" || rc=$?
    printf '%s\n' "$out2"
    [ "$rc" -eq 0 ] || exit "$rc"
    case "$out2" in
        *"test result: ok. 0 passed;"*|*"running 0 tests"*)
            echo "miri-executor-reentry: the session filter matched no test." >&2
            exit 1 ;;
    esac
    # A filter that matches nothing exits 0 (see `node-std-tests`).
    case "$out" in
        *"test result: ok. 0 passed;"*|*"running 0 tests"*)
            echo "miri-executor-reentry: the filter matched no test -- renamed, or its cfg is off." >&2
            exit 1 ;;
    esac
    # Phase-573 W6 (issue 2845) -- an owned session carved outside its owner,
    # WITHOUT `alloc`: in the backing, and in a slot beside it reached by raw
    # field projection under a whole-context reborrow (the C++ `CtxRef` shape).
    rc=0
    out3="$(MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-ignore-leaks" \
        cargo +{{NIGHTLY}} miri test -p nros-node --lib \
        --features log,sim-time \
        w6_owned_session_tests 2>&1)" || rc=$?
    printf '%s\n' "$out3"
    [ "$rc" -eq 0 ] || exit "$rc"
    case "$out3" in
        *"test result: ok. 0 passed;"*|*"running 0 tests"*)
            echo "miri-executor-reentry: the W6 filter matched no test." >&2
            exit 1 ;;
    esac

# phase-573 W5e (issue 2728) -- a use-after-free that only AddressSanitizer
# sees. A read of freed memory with no assertion on the result passes every
# other lane: the freed bytes still hold the old value. The executor's C wake
# path is that shape -- a callback handed a raw context pointer -- and a
# guard condition triggered after its executor dropped did exactly that read
# until the handle owned its wake state.
#
# Two scopes, both instrumented, neither needing a router or a fixture:
# - the guard-condition lifetime test over a stub cffi backend, the shape that
#   was red (a probe of the old handle reads freed memory in the wake callback);
# - nros-node's own lib tests with `rmw-cffi`: the executor's FFI wake,
#   guard-condition and entity-wake paths, where C callbacks hold raw context
#   pointers. `--target <host>` keeps build scripts and proc macros
# uninstrumented, and the target dir is its own so instrumented objects never
# mix with a gate's. `detect_leaks=0`: the executor backings are leaked on
# purpose, so LeakSanitizer would report the design, not a defect.
#
# EXEMPT because `-Zsanitizer` needs the pinned NIGHTLY, which no merge-gating
# lane builds with; host-tests.yml's daily `asan` job runs this by name.
[metadata("tier", "live", "needs the pinned nightly for `-Zsanitizer=address`; host-tests.yml's daily `asan` job runs this by name (phase-573 W5e)")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-2728")]
address-sanitizer:
    #!/usr/bin/env bash
    set -euo pipefail
    host="$(rustc +{{NIGHTLY}} -vV | awk '/^host:/ {print $2}')"
    # #5204: through scripts/test/gate-nextest.sh, so the flake quarantine
    # reaches this lane too (issue 3080: a plain `cargo test` writes no junit,
    # and an entry for a test only it ran was inert). The nightly is named by
    # RUSTUP_TOOLCHAIN, which the cargo nextest drives inherits. A run that
    # matches no test is nextest's exit 4, which the script refuses, so the
    # old "0 passed" text match is no longer needed.
    asan() {
        local name="$1" what="$2"; shift 2
        local rc=0
        RUSTUP_TOOLCHAIN="{{NIGHTLY}}" RUSTFLAGS="-Zsanitizer=address" ASAN_OPTIONS="detect_leaks=0" \
            CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}/asan" \
            bash scripts/test/gate-nextest.sh "$name" --target "$host" "$@" || rc=$?
        [ "$rc" -eq 0 ] || { echo "address-sanitizer: $what is red." >&2; exit "$rc"; }
    }
    asan asan-guard-condition "the guard-condition lifetime test" \
        -p nros-tests --features trigger-test --test guard_condition_outlives_executor
    asan asan-node-lib "nros-node's lib tests" -p nros-node --lib --features alloc,rmw-cffi

[group('uses:root-target')]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
node-std-tests:
    #!/usr/bin/env bash
    set -e
    # phase-425 W3 added `sim-time` to the same list for the same reason: the
    # `/clock` time source is behind a non-default feature, so `--workspace`
    # builds it with `sim-time` off and its tests are in no lane at all. Note
    # `has_rmw` is false here and the module is `cfg(any(has_rmw, test))`, so it
    # compiles under `cargo test` exactly as its unit tests need.
    # `param-services` joined for W3b: `use_sim_time` is a PARAMETER, so its two
    # tests need the store — and `Executor::declare_parameter`, the seam W3b
    # hooks, lives in a `#[cfg(feature = "param-services")]` impl block.
    # phase-488 -- `lifecycle-services` joined: its mock-session tests (the
    # per-node naming one among them) were behind a feature no lane enabled.
    bash scripts/test/gate-nextest.sh node-std-lib -p nros-node --lib --features alloc,log,sim-time,param-services,lifecycle-services,rosout
    # Issue 2727 -- `GuardCondition`'s lifetime is its soundness: a handle that
    # outlives the backing its executor borrowed is a use-after-free in safe
    # code. The proof is a `compile_fail` doctest and its compiling twin, and no
    # other lane runs a doctest (nextest cannot). Both are counted, so a filter
    # that stops matching, or a `cfg` that hides `Executor::open_in`, fails here
    # rather than passing on zero tests.
    gc_out="$(cargo test -p nros-node --doc --features alloc,rmw-cffi -- 'executor::types::GuardCondition' 2>&1)" || { printf '%s\n' "$gc_out"; exit 1; }
    gc_fail="$(printf '%s\n' "$gc_out" | grep -c 'GuardCondition (line [0-9]*) - compile fail ... ok' || true)"
    gc_twin="$(printf '%s\n' "$gc_out" | grep -c 'GuardCondition (line [0-9]*) - compile ... ok' || true)"
    if [ "$gc_fail" != 1 ] || [ "$gc_twin" != 1 ]; then
        printf '%s\n' "$gc_out"
        echo "node-std-tests: expected GuardCondition's compile_fail doctest and its twin, saw $gc_fail and $gc_twin (issue 2727)." >&2
        exit 1
    fi
    # Lint the build this lane just compiled. `test-targets` clippies nros-node
    # with NO features (workspace) and its own DEFAULT features (per crate) —
    # both without `std` — so a test that only compiles under `std` was linted
    # by nothing: a constant `assert!` in `executor/tests.rs` sat red under
    # `cargo clippy -p nros-node --features std --tests -D warnings` on main
    # while every merge-gating lane stayed green. Same feature set as the line
    # above, so the two cannot drift apart.
    cargo clippy -p nros-node --lib --tests --features alloc,log,sim-time,param-services,lifecycle-services --quiet -- -D warnings
    # Issue 2651 -- and every feature at once: a lint that fires only in the
    # union (`RosoutWriter` under `rmw-cffi`) was linted by no gating lane.
    cargo clippy -p nros-node --lib --tests --all-features --quiet -- -D warnings
    # Issue 1036 — the boot self-report, third entry and the same defect class.
    # `boot_report` is behind a BUILD-TIME cfg set from an env var
    # (`NROS_BOOT_REPORT=1`, Zephyr `CONFIG_NROS_BOOT_REPORT=y`), and nothing in
    # `just` or `.github/` set it, so every test in `boot_report::tests` — the
    # ones issue 1036's resolution calls "unit-tested on the host" — had never
    # run. An env-var cfg is worse than a cargo feature here: `--workspace`
    # cannot even unify it in by accident.
    #
    # THREE INVOCATIONS, and that is not tidiness. The record is a process-global
    # static keeping only the FIRST allocation failure; `boot_report::tests` has
    # a `note_alloc_failed(100, 8)` case, and the link test asserts the record
    # is untouched before it writes. Sharing a binary means sharing a process
    # and the link test reads the other's numbers — measured, it failed with
    # `(100, 8)`. Separate cargo invocations are separate processes.
    #
    # ONE spelling for "did the filter actually match something". A cargo test
    # filter that matches nothing runs zero tests and EXITS 0 -- the silently
    # inert shape this file already guards against for `required-features`
    # targets, and the shape a renamed test takes here. The backing-latch check
    # below had this guard and the boot-report ones did not, which is a gate
    # whose reach is narrower than the rule it enforces (issue 0196).
    ran_tests() {
        local label="$1"; shift
        local out
        out="$("$@" 2>&1)" || { printf '%s\n' "$out"; return 1; }
        printf '%s\n' "$out"
        case "$out" in
            # `test result: ok. 0 passed;`, not `*"0 passed"*`: the bare
            # pattern also matches "10 passed" (issue 1550 took
            # boot_report::tests from 9 to 10 and this read it as zero).
            *"test result: ok. 0 passed;"*|*"running 0 tests"*)
                printf '%s\n' \
                    "node-std-tests: $label ran 0 tests." \
                    "  The filter matched nothing, so it was renamed or its cfg is off." \
                    "  A filter that matches nothing exits 0 -- fix the name here." >&2
                return 1 ;;
        esac
    }
    ran_tests "boot_report::tests" \
        env NROS_BOOT_REPORT=1 bash scripts/test/gate-nextest.sh node-std-boot-report -p nros-node --lib --features alloc,log \
        boot_report::tests
    ran_tests "the arena-to-record link test" \
        env NROS_BOOT_REPORT=1 bash scripts/test/gate-nextest.sh node-std-arena-record -p nros-node --lib --features alloc,log \
        -E 'test(=executor::tests::arena_exhaustion_reaches_the_boot_record)'
    # GitHub #7830 -- the executor's timing probe: process-global readings, so
    # a process of its own, and a feature no other run here enables.
    ran_tests "pass_probe::tests" \
        bash scripts/test/gate-nextest.sh node-std-pass-probe -p nros-node --lib --features alloc,log,pass-timing-probe \
        executor::pass_probe::tests
    # Issue 1856 -- the carved parameter home in a build without the services.
    # Issue 1897: that is the `param-store` feature now, not a knob, so the
    # whole store-only build runs (the full run above is the served branch).
    ran_tests "the store-only parameter build" \
        bash scripts/test/gate-nextest.sh node-std-param-store -p nros-node --lib --features alloc,log,sim-time,param-store
    # Issue 1938 -- the executor's byte budget is a ceiling plus NAMED
    # allowances, one per feature-gated header field. A field added under a
    # feature no lane enables went over it with nothing reporting it
    # (`signal-fd-wake`, the declared-parameter table), because every build
    # above enables a subset. `--all-features` is the build that holds every
    # such field at once, so it is the one this test must pass in.
    ran_tests "the executor byte budget under every feature" \
        bash scripts/test/gate-nextest.sh node-std-all-features -p nros-node --lib --all-features \
        -E 'test(=executor::storage::tests::the_executor_value_does_not_scale_with_the_knobs)'
    # Issue 1036 -- the same failure, taken all the way to the tool an operator
    # runs: the record resolved by SYMBOL out of the ELF, its bytes decoded by
    # the boot-report reader under `scripts/`, and the verdict asserted to name
    # the arena, the stage and the value to set. (Spelled without the script's
    # path on purpose: `check-gate-selftests` reads a recipe body for
    # `scripts/*.py` mentions to decide what is a GATE, and a decoder named in a
    # comment would be asked for a selftest it has no failure path to exercise.)
    # Its own process for the same reason as the line above (the record keeps
    # only the FIRST failure) plus a second one: `report_arena_exhausted` is
    # one-shot on a process-scoped latch, and this cell asserts the LOG channel
    # too.
    ran_tests "the boot-report decode cell" \
        env NROS_BOOT_REPORT=1 bash scripts/test/gate-nextest.sh node-std-boot-decode -p nros-node --lib --features alloc,log \
        -E 'test(=executor::tests::an_exhausted_arena_decodes_to_the_knob_an_operator_must_set)'
    # issues 1183/1186 — a THIRD process-global in this crate, found the same
    # way and answered the same way. `executor::backing::TAKEN` is a
    # process-scoped latch, and `spin.rs`'s `default_backing` claims it on every
    # `Executor::open` under `alloc` — so any of the other 365 tests in this
    # binary that opens an executor consumes the one handout, and
    # `the_static_is_handed_out_once_and_only_once` loses its positive control.
    # Measured: green alone, red in the full lane. It is `#[ignore]`d for that
    # reason and runs here, in its own process.
    #
    # The ran-tests assertion is not belt-and-braces. `--exact` against a
    # renamed test matches NOTHING and cargo exits 0 having run none — the
    # silently-inert shape this file already guards against for
    # `required-features` targets. A skip must be loud or it is not a lane.
    # It goes through the shared `ran_tests` above rather than a hand-written
    # `case` of its own: this check had two spellings for one rule, and a second
    # spelling is how a rule ends up enforced in one place and not the others.
    ran_tests "the executor-backing latch test" \
        bash scripts/test/gate-nextest.sh node-std-backing-latch -p nros-node --lib \
        --features alloc,log,sim-time,param-services --run-ignored only \
        -E 'test(=executor::backing::tests::the_static_is_handed_out_once_and_only_once)'
    # Issues 2579/2576 — a failed `Executor::open`, and a dropped one, give the
    # static back. Its own
    # process for the same latch reason, and `rmw-cffi` because `open` exists
    # only there (no backend is registered, so every open fails).
    ran_tests "the failed-open backing give-back test" \
        bash scripts/test/gate-nextest.sh node-std-backing-giveback -p nros-node --lib \
        --features alloc,log,sim-time,param-services,rmw-cffi --run-ignored only \
        -E 'test(=executor::backing::tests::the_static_comes_back_after_a_failed_open_or_a_drop)'
    # Issue 1284 — a STATED executor backing must MEET the executor's default.
    # `check-executor-backing-arena-pairing` (fast line) holds `arena + 8 *
    # words == base`, i.e. that the numbers SUM; whether `words` is ENOUGH was
    # only `executor::backing`'s const assertion, a compile error in an image
    # no merge-gating lane builds, so twelve Zephyr leaves drifted twice in a
    # week (11041 vs 11065, 11045 vs 11069) with every gate green.
    #
    # The conf side has one home: the pairing gate's `--claims` names every
    # (conf, board) claim, and refuses what nothing can vouch for. Two
    # measurements consume it:
    #   * a board of ANOTHER pointer width — compile nros-node for that board's
    #     own target with the stated value, so the crate's const assertion rules
    #     at that width (after a negative control proving it CAN fire there);
    #   * a board of the host's width — `executor_backing_claims`, which compares
    #     against `ExecutorSizing::DEFAULT` as compiled here and names the conf
    #     and both numbers. It refuses a cross-width claim this step did not list
    #     in NROS_BACKING_CROSS_VERIFIED, so a bare run fails closed.
    # `alloc,rmw-cffi` is what a Zephyr Rust image hands nros-node via `nros`,
    # and the backing's layout depends on both. The sizing knobs and rungs the
    # listing names are UNSET for the compile: the measurement is of an image
    # that sets none, and the gate has already refused any image that does.
    rc=0
    claims="$(python3 scripts/check-executor-backing-arena-pairing.py --claims)" || rc=$?
    if [ "$rc" -ne 0 ]; then
        printf '%s\n' "$claims" | awk -F'\t' '$1 == "refuse" { print "  " $2 ": " $3 }'
        echo "node-std-tests: the executor-backing claims listing refused (above) — issue 1284" >&2
        exit 1
    fi
    unset_args=()
    while IFS=$'\t' read -r _ name; do
        unset_args+=(-u "$name")
    done < <(printf '%s\n' "$claims" | awk -F'\t' '$1 == "knob" || $1 == "rung"')
    cross_verified=""
    while IFS=$'\t' read -r target words confs; do
        [ -n "$target" ] || continue
        backing_check() {
            env "${unset_args[@]}" NROS_EXECUTOR_BACKING_BYTES="$(( $1 * 8 ))" \
                cargo check -p nros-node --lib --target "$target" \
                --no-default-features --features alloc,rmw-cffi --quiet 2>&1
        }
        case ",$cross_verified," in
            *",$target,"*) ;;
            *)
                rc=0; out="$(backing_check 1)" || rc=$?
                if [ "$rc" -eq 0 ] || [[ "$out" != *"NROS_EXECUTOR_BACKING_BYTES is below"* ]]; then
                    printf '%s\n' "$out"
                    printf '%s\n' \
                        "node-std-tests: NEGATIVE CONTROL failed on $target — a backing of 1 word" \
                        "  compiled (rc=$rc) or failed for another reason, so a pass below would" \
                        "  say nothing about the stated claims (issue 1284)." >&2
                    exit 1
                fi ;;
        esac
        rc=0; out="$(backing_check "$words")" || rc=$?
        if [ "$rc" -ne 0 ]; then
            printf '%s\n' "$out"
            printf '%s\n' \
                "node-std-tests: CONFIG_NROS_EXECUTOR_BACKING_BYTES=$(( words * 8 )) is refused by nros-node" \
                "  compiled for $target, the target of: $confs" \
                "  The image will not compile. Restate the backing at or above the executor's" \
                "  default for that target and re-pair the arena (issue 1284)." >&2
            exit 1
        fi
        cross_verified="${cross_verified:+$cross_verified,}$target"
    done < <(printf '%s\n' "$claims" \
        | awk -F'\t' '$1 == "claim" && $6 != "-" { k = $6 "\t" $3; c[k] = c[k] " " $2 }
                      END { for (k in c) print k "\t" c[k] }' | sort)
    ran_tests "the executor-backing claims test" \
        env NROS_BACKING_CROSS_VERIFIED="$cross_verified" \
        bash scripts/test/gate-nextest.sh node-std-backing-claims -p nros-node --features alloc,log,rmw-cffi --test executor_backing_claims \
        --run-ignored only -E 'test(=every_stated_executor_backing_meets_the_measured_default)'

    # Issue 1370 — the PLATFORM arena's own counters, the same defect class one
    # crate over. `zpico-alloc`'s `stats` feature gates `request_spread`,
    # `peak`, the replay engine and every test of them, and no workspace member
    # turns it on (the crates that do — the Zephyr/bare-metal platforms — are
    # excluded or feature-gated), so `--workspace` ran none of them: measured,
    # `cargo tree -e features -i zpico-alloc --workspace` shows `default` only.
    # `--lib --tests`, not a bare `cargo test`: the crate's two doctests are
    # `ignore`d, and their `0 passed` line would trip the zero-tests guard.
    ran_tests "zpico-alloc stats tests (issue 1370)" \
        bash scripts/test/gate-nextest.sh zpico-alloc-stats -p zpico-alloc --features stats --lib --tests

    # Issue 1155 — the same class again: the board facts (`nros-board-facts`,
    # out of `nros-board-common` since GitHub #6842) are `no_std` unless `std` is
    # on, and their encoder and service-heap tests sit behind it. The build
    # helpers that issue named (`arch_flags`, the resolver every `[arch.*]`
    # profile goes through) are `nros-board-build` now, a host crate with no
    # feature, so `--workspace` runs them.
    ran_tests "nros-board-facts alloc tests (issue 1155)" \
        bash scripts/test/gate-nextest.sh board-facts-alloc -p nros-board-facts --features alloc --lib

    # phase-412 #4 — the arena's host oracle, seen to FIRE. `arena_oracle` holds
    # the default arena to the declared model in a `const` item, and a const
    # item nobody has watched fail reads exactly like one that passes. So: the
    # reference island's entity shape with the arena STATED short must not
    # build, and must say which knob and by how much; the same shape with the
    # arena left to the derivation must build. A BUILD, not a test, because the
    # refusal is a compile error -- and the numbers are read off the message,
    # never restated here (a second copy of the model is the drift this is for).
    oracle_env=(NROS_ENTITY_COUNT_SUBSCRIPTION=11 NROS_ENTITY_COUNT_TIMER=4
        NROS_ENTITY_COUNT_SERVICE_SERVER=2 NROS_ENTITY_COUNT_ACTION_CLIENT=0
        NROS_ENTITY_COUNT_ACTION_SERVER=0 NROS_ENTITY_COUNT_SERVICE_CLIENT=0
        NROS_ENTITY_COUNT_GUARD_CONDITION=0)
    rc=0
    out="$(env "${oracle_env[@]}" NROS_EXECUTOR_ARENA_BYTES=8192 \
        cargo check -p nros-node --quiet 2>&1)" || rc=$?
    if [ "$rc" -eq 0 ]; then
        printf '%s\n' "node-std-tests: the arena oracle did NOT fire on a stated" \
            "  8192-byte arena under a declared model. It is inert." >&2
        exit 1
    fi
    for want in "NROS_EXECUTOR_ARENA_BYTES" "= 8192 B" "modelled at " "B short"; do
        case "$out" in
            *"$want"*) ;;
            *) printf '%s\n' "$out" \
                   "node-std-tests: the build failed but not with the oracle's" \
                   "  refusal (no \"$want\") -- it failed for some other reason." >&2
               exit 1 ;;
        esac
    done
    env "${oracle_env[@]}" cargo check -p nros-node --quiet
    echo "arena oracle: refuses a short stated arena, builds at the derived one"

    # issue 1255 — each subscription priced at ITS OWN TYPE'S bound, MEASURED.
    #
    # The model is read off the oracle's own refusal ("modelled at N B") rather
    # than restated here, the same way the block above reads the knob and the
    # shortfall. The same stated 8,192-byte arena the block above uses is what
    # makes the build print its model -- it is below every number these three
    # runs produce, so the refusal always fires and always carries the figure.
    #
    # THREE runs over ONE shape (the island's: 11 subscriptions, every one
    # KEEP_LAST(1)), differing only in the bound table:
    #   * none        -- the pre-1255 number, because an absent table means every
    #                    subscription keeps the image-wide bound;
    #   * complete    -- ten small types and one at the class maximum;
    #   * partial     -- five of the ten named, to prove ABSENCE IS NOT ZERO. It
    #                    must land strictly between the other two; equal to the
    #                    complete run would mean a missing bound was read as 0
    #                    and priced a receive region at nothing.
    arena_model_of() {
        local rc=0 out=""
        out="$(env "${oracle_env[@]}" "$@" NROS_SUBSCRIBER_BUFFER_BYTES=880 \
            NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION=0 \
            NROS_ENTITY_DECLARED_DEPTHS="$island_depths" \
            NROS_EXECUTOR_ARENA_BYTES=8192 \
            cargo check -p nros-node --quiet 2>&1)" || rc=$?
        if [ "$rc" -eq 0 ]; then
            printf '%s\n' \
                "node-std-tests: an 8192-byte arena BUILT under a declared model." \
                "  The oracle is inert, so no number below means anything (issue 1255)." >&2
            return 1
        fi
        printf '%s\n' "$out" | sed -n 's/.*modelled at \([0-9]*\) B.*/\1/p' | head -1
    }
    island_depths=""
    island_bounds=""
    partial_bounds=""
    for i in 1 2 3 4 5 6 7 8 9 10; do
        island_depths="${island_depths}nros_probe/msg/Small${i}|/t${i}=1,"
        island_bounds="${island_bounds}nros_probe/msg/Small${i}=16,"
        if [ "$i" -le 5 ]; then
            partial_bounds="${partial_bounds}nros_probe/msg/Small${i}=16,"
        fi
    done
    island_depths="${island_depths}nros_probe/msg/Big|/t11=1"
    island_bounds="${island_bounds}nros_probe/msg/Big=880"
    partial_bounds="${partial_bounds}nros_probe/msg/Big=880"
    rc=0; flat="$(arena_model_of)" || rc=$?
    [ "$rc" -eq 0 ] || exit 1
    rc=0; typed="$(arena_model_of NROS_SUBSCRIBED_TYPE_BOUNDS="$island_bounds")" || rc=$?
    [ "$rc" -eq 0 ] || exit 1
    rc=0; part="$(arena_model_of NROS_SUBSCRIBED_TYPE_BOUNDS="$partial_bounds")" || rc=$?
    [ "$rc" -eq 0 ] || exit 1
    for n in "$flat" "$typed" "$part"; do
        case "$n" in
            ''|*[!0-9]*)
                printf '%s\n' \
                    "node-std-tests: could not read a model size out of the oracle's" \
                    "  refusal -- got \"$n\". The message shape changed (issue 1255)." >&2
                exit 1 ;;
        esac
    done
    if [ "$typed" -ge "$flat" ]; then
        printf '%s\n' \
            "node-std-tests: the per-type bound table changed nothing -- the model" \
            "  is $typed B with it and $flat B without. Either it is not reaching" \
            "  subs_arena or the join is not being made (issue 1255)." >&2
        exit 1
    fi
    if [ "$part" -le "$typed" ] || [ "$part" -ge "$flat" ]; then
        printf '%s\n' \
            "node-std-tests: a PARTIAL bound table modelled $part B against $typed B" \
            "  complete and $flat B absent. It must sit strictly between: equal to the" \
            "  complete run means an absent bound was priced at ZERO, which sizes a" \
            "  receive region at nothing (issue 1255)." >&2
        exit 1
    fi
    printf '%s\n' \
        "per-type arena: $flat B at one image-wide bound, $typed B per type," \
        "  $part B with half the table absent (absence keeps the image-wide bound)"

    # issue 1290 — `arena_size_for(cbs)` against the model, seen to MATTER.
    #
    # The test is `#[ignore]`d because it can only say anything in a build that
    # DECLARED, and `cargo test -p nros-node` declares nothing; this is the run
    # that declares. It asserts the old cbs/MAX_CBS scaling was SHORT of the
    # model before asserting the new arithmetic covers it, so a pass here is a
    # positive control and not an accident of the numbers.
    ran_tests "the per-entry arena model test" \
        env "${oracle_env[@]}" bash scripts/test/gate-nextest.sh node-std-arena-model -p nros-node --lib --features alloc,log \
        --run-ignored only \
        -E 'test(=config::arena_size_for_tests::the_scaling_this_replaced_was_short_of_the_declared_model)'
    # `env,std` and NOT `rmw-cffi`: the cffi flavour makes the wall clock an
    # extern the linker wants a platform port for, and this lane links none.
    bash scripts/test/gate-nextest.sh nros-env -p nros --lib --features alloc,env
    # phase-482 W5 — the same unit tests WITH a parameter store, so the `-p` /
    # `--params-file` path of `init_with_args` runs (without it they refuse).
    bash scripts/test/gate-nextest.sh nros-env-params -p nros --lib --features alloc,env,param-services
    # phase-359 W10 follow-up — `std` AND `platform-clock`, the combination where
    # "which wall clock wins" is observable. `platform_port_outranks_std_for_the
    # _wall_clock` DEFINES the port symbol itself, so this lane needs no port
    # linked; without the combination the test is in no lane at all, which is how
    # the `not(std)` gate on `platform_wall_clock` survived unnoticed.
    bash scripts/test/gate-nextest.sh core-platform-clock -p nros-core --lib --no-default-features --features alloc,platform-clock
    echo "non-default-feature unit tests passed (nros-node alloc,log + boot-report, nros env, nros-core clock)!"

# Phase 166.R.5 — guard `nros-log` on CAS-less ESP32-C3 /
# riscv32imc so portable-atomic fallback regressions surface in
# the standard check tier.
[private]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
nros-log-riscv32:
    @echo "Checking nros-log for riscv32imc..."
    cargo check -p nros-log --target riscv32imc-unknown-none-elf --no-default-features

# Issue 0652 — the `required-features` targets that were in NO lane.
#
# Cargo skips such a target SILENTLY: not reported as filtered, simply never
# built, so it reads as coverage while running nothing. Seven of them sat that
# way, and running them found three real defects that had rotted unobserved —
# a missing force-link anchor (`trigger_conditions` failed
# `Transport(InvalidConfig)`, which reads like a bad locator), an unused import
# fatal under `-D warnings` (`dispatch_strategy` did not compile at all), and a
# pre-phase-258 observable (`component_param` asserted the runtime's Vec where
# the seam moved to the executor's registry).
#
# `loan_e2e` is NOT here: it opens two in-process sessions and needs
# `NROS_ZENOH_MAX_SESSIONS=2`, which is a BUILD input — it belongs to
# `test-zpico-multisession`, which already owns that env and its own target dir.
# `custom_transport_loopback` is not here either; it needs a native fixture, so
# it wants a fixture-gated lane rather than this one.
#
# `signal_fd_wake` joined later (issue 0612), from `nros-node`, where it could
# not pass by construction: `NodeWake` is gated `all(alloc, rmw-cffi)` and
# `nros_node::mock` is gated `not(rmw-cffi)`, so the feature set that makes the
# wake path live is the one that removes the only session that crate can open.
# What it needed was a registered backend and a router fixture, which is what
# this crate has. Its first real execution failed outright — the signalfd worker
# asks for an 8192-byte stack against glibc's PTHREAD_STACK_MIN of 16384, so
# `Executor::signal_fd()` had been dead on every Linux host (issue 0667). Same
# thesis as the three above, one capability further out.
[group("test")]
[group('uses:root-target')]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0652")]
required-features-tests:
    #!/usr/bin/env bash
    set -e
    # phase-510 W1 — every lane is a row of `.config/feature-lanes.toml`, with its
    # reason beside it; the registry is the one place a feature-gated test target
    # is assigned a lane, and `just check required-features-reachable` fails any
    # gated target in none (RFC-0051 §7b).
    python3 scripts/feature-lanes.py run required-features-tests
    echo "required-features test targets passed!"

# The Cyclone RMW's own CMake/ctest suite (descriptor builder + registry).
#
# This used to be a dedicated `cyclonedds-ci` step on the top-level `ci` line —
# the only RMW with a named slot there. It is not special: it is one backend's
# native test suite, so it belongs with the other per-component lanes here.
#
# Moving it into `check` is also the fix for how issue 0319 survived: that red
# sat on main for two days because `cyclonedds-ci` ran only in `just ci`, and
# `just check` is the recipe people actually run. Warm cost is ~22s.
#
# Best-effort: skips cleanly when the pinned Cyclone submodule is not
# initialised (typical for contributors not touching the DDS backend). The
# `cyclonedds::ci` recipe itself fails hard on real test failures.
[private]
[metadata("tier", "build")]
[metadata("cpu-basis", "light", "median peak 1 over 9 build-tier runs on host 139")]
[metadata("topic", "rmw")]
[metadata("issue", "docs-0319")]
rmw-cyclonedds:
    #!/usr/bin/env bash
    set -e
    if [ ! -f third-party/dds/cyclonedds/CMakeLists.txt ]; then
        echo "Cyclone DDS skip: submodule not initialised"
        echo "  (run \`just cyclonedds setup\` to enable)"
        exit 0
    fi
    just cyclonedds ci

# The per-RMW capability page is derived from the two C vtables + the zenoh
# shim's trait overrides. Prose versions of this table drifted in BOTH
# directions (cyclone services documented unsupported after service.cpp landed;
# zenoh liveliness documented as a no-op while wired) — generated, not
# transcribed, same reasoning as check-pool-inventory.
[private]
[metadata("topic", "rmw")]
rmw-feature-matrix:
    @python3 scripts/gen-rmw-feature-matrix.py --check

# The platform API reference's "Backends in the tree" table is generated from
# the rmw providers `packages/rmw/` announces (`<nano_ros_provides kind="rmw">`
# plus `nros-rmw.toml`), the same root the CLI's provider scan reads (RFC-0071
# D14, phase-545 W4). A typed list named four backends in three places.
[private]
[metadata("topic", "rmw")]
rmw-backend-list:
    @python3 scripts/gen-rmw-backend-list.py --check

[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "rmw")]
rmw-uorb:
    #!/usr/bin/env bash
    set -e
    source scripts/build/build-root.sh
    BD="$(nros_build_dir "$NROS_KIND_UORB_CHECK")"
    # No skip arm: this backend needs nothing but a C++14 compiler. PX4 is
    # opt-in (`NROS_RMW_UORB_LINK_PX4`), and the default OFF build is exactly
    # the surface the RMW ABI changes touch.
    cmake -S packages/rmw/uorb/nros-rmw-uorb -B "$BD" -DCMAKE_BUILD_TYPE=Release
    cmake --build "$BD" --parallel
    bash scripts/build/ctest-keep-failed-log.sh "$BD"

# Issue 0787 — host lanes for the two C backends that had none.
#
# `check-rmw-cyclonedds` has compiled that backend on the fast line for
# phases; xrce and uORB were only ever built by tier 2 fixture builds, so five
# phase-376 signature changes crossed their C ABI seam with no compiler
# looking. Both turned out to be buildable on any host all along:
#
#   xrce  vendors micro-XRCE-DDS-Client + micro-CDR as submodules
#   uORB  defaults `NROS_RMW_UORB_LINK_PX4=OFF` precisely so it builds
#         without the PX4 SDK
#
# So the SDKs were never the blocker. Nobody had written the recipe.
#
# Each skips LOUDLY (counted by `scripts/build/check-skip.sh`) when its
# prerequisite is absent, so "not built here" can never read as "builds".
[metadata("tier", "build")]
[group('needs:submodules')]
[metadata("cpu-basis", "light", "peak 1 in every one of 9 build-tier runs on host 139")]
[metadata("topic", "rmw")]
[metadata("issue", "docs-0787")]
rmw-xrce:
    #!/usr/bin/env bash
    set -e
    source scripts/build/build-root.sh
    # RFC-0103 D5 — located (store copy, local edit or checkout).
    if ! python3 scripts/lib/source_locate.py micro-xrce-dds-client CMakeLists.txt >/dev/null; then
        source scripts/build/check-skip.sh
        nros_check_skip rmw-xrce \
            "micro-XRCE-DDS-Client submodule not initialised (git submodule update --init packages/rmw/xrce/xrce-sys/micro-xrce-dds-client)"
        exit 0
    fi
    BD="$(nros_build_dir "$NROS_KIND_XRCE_CHECK")"
    # Issue 1238 — the project links the archive the CARGO lane builds instead
    # of compiling the vendored sources twice, so the configure needs an OUT_DIR
    # only cargo can name, and it is fingerprint-named: it MOVES whenever the
    # crate's dependency closure changes. This lane passed no `-D` at all, so it
    # could only ever pass against a cache primed by hand, and a stale cache
    # names a directory cargo has replaced. Re-resolved on every run, and passed
    # explicitly so the cache cannot outlive the path.
    OUT="$(python3 scripts/build/xrce-cffi-out-dir.py)"
    cmake -S packages/rmw/xrce/nros-rmw-xrce -B "$BD" -DCMAKE_BUILD_TYPE=Release \
        -DNROS_XRCE_CFFI_OUT_DIR="$OUT"
    cmake --build "$BD" --parallel
    bash scripts/build/ctest-keep-failed-log.sh "$BD"

# Issue 0260 / phase-356 W3 — the sched-dim ACCEPT arms no build otherwise
# reaches. Syntax-only: it type-checks our `vTaskCoreAffinitySet` /
# `sched_setaffinity` / `tx_thread_smp_core_exclude` call sites against the
# vendored headers' REAL declarations, using a synthetic SMP config, because
# those arms sit behind macros no image defines — so an API misuse in them is
# invisible today.
#
# A green here is NOT an arm being observed ACCEPTING at runtime: that needs a
# real SMP board and is phase-356's separate, larger item.
#
# All THREE arms are covered — freertos (`vTaskCoreAffinitySet`), nuttx
# (`pthread_setaffinity_np`) and threadx (`tx_thread_smp_core_exclude`) — each
# against its own vendored headers. This comment previously said nuttx and
# threadx "are not yet" covered and pointed at the script's output for the
# truth; the script has covered all three since it landed, so the comment was
# describing a state that never shipped. Read the script, not this line, when
# they disagree: it prints one section per arm.
[group('units')]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0260")]
sched-dim-arms:
    @bash scripts/check-sched-dim-arms-compile.sh

# Issue 3034 -- a FreeRTOS TU that sees other kernel object sizes than the
# kernel must FAIL THE LINK. Compiles the kernel's layout TU and two consumer
# TUs against the pinned kernel's real headers and a real board config, on the
# host (GCC_POSIX port) and arm-none-eabi (ARM_CM3), and links them: agreeing
# TUs link with one shared record, and one TU with a layout macro flipped (a
# macro `scripts/lib/freertos_layout.py` derives from FreeRTOS.h) is refused
# with an undefined `nros_freertos_layout_*` symbol. It needs the provisioned
# kernel, which no lane claims, so gate.yml runs it by name in the job that
# provisions the kernel and the pinned arm-none-eabi-gcc.
[group('needs:cc')]
[group('needs:freertos-kernel')]
[group('needs:arm-gcc-any')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-3034")]
freertos-layout-link:
    @bash scripts/check-freertos-layout-link.sh

# GitHub #6948 -- a Rust FreeRTOS Cortex-M image, linked at cargo's debug AND
# release profiles, before a merge. Whether a link-order fault shows depends on
# the image: #6926's duplicate `__malloc_lock` broke this row's debug and
# release links and nothing else a merge-gating lane linked, so it reached main
# and the scheduled tier-2 nightly was the first to fail. The row
# (`orch_sched_tasks_freertos`, `profiles = ["debug", "release"]`) is the one
# that caught it. It needs the provisioned kernel, lwIP and arm-none-eabi-gcc,
# which no lane claims, so gate.yml runs it by name in the job that provisions
# them, on merge_group and workflow_dispatch only. A narrowing that leaves the
# row unbuilt is a failure here, never a quiet pass.
[group('needs:cc')]
[group('needs:freertos-kernel')]
[group('needs:arm-gcc-any')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#6948")]
[metadata("guideline", "none", "a build-and-link check of one image at two profiles")]
freertos-rust-link:
    #!/usr/bin/env bash
    set -euo pipefail
    row=orch_sched_tasks_freertos
    log="$(mktemp)"
    trap 'rm -f "$log"' EXIT
    # shellcheck source=scripts/lib/grep-q.sh
    source scripts/lib/grep-q.sh
    NROS_FIXTURE_ID="$row" bash scripts/build/compile-check-fixtures.sh 2>&1 | tee "$log"
    found=0
    nros_grep_q -E "^ +(built|reused) .*/compile-check-fixtures/$row" "$log" || found=$?
    case $found in
        0) ;;
        1)
            echo "freertos-rust-link: compile-check row \`$row\` was not built (narrowed out or skipped)" >&2
            echo "  this check passes only on a debug + release link of that image" >&2
            exit 1
            ;;
        *) echo "freertos-rust-link: could not read the build log $log" >&2; exit 2 ;;
    esac

# Scheduling wiring matrix — parsed from sched_caps_for() (the function the
# realizer executes) + SchedClass dispatch sites in spin.rs. Prose versions of
# this drifted three ways at once (scheduling-models said EDF unused while
# spin.rs dispatches it). Same reasoning as check-rmw-feature-matrix.
[private]
[metadata("topic", "compile-lanes")]
sched-matrix:
    @python3 scripts/gen-sched-matrix.py --check

# Compile-time SOURCE/precondition gates that ship as `nros-tests` test binaries
# (header-ABI mirror, two-libc precedence, zephyr prj.conf requirements). These
# are the `cargo test -p nros-tests --test …` steps `check.yml` runs inline;
# wrapped here so `just check` runs the identical set. Compiles nros-tests, so
# slower than the buildless gates but still a static/precondition check.
[private]
[group('uses:root-target')]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
source-gates:
    #!/usr/bin/env bash
    set -e
    # These tests assert a BUILD-STAGE stamp (`.compile-ok`), so this gate has
    # to PRODUCE it. Without this line the lane silently depends on
    # `build-test-fixtures`, which contradicts ci-l1's documented "NO FIXTURES"
    # contract and made the required CI check permanently red the moment it
    # became required: `BuildFailed("Test fixture binary not prebuilt")` on a
    # runner that builds no fixtures. It costs ~13 s — the snippets are small
    # `cargo check` template crates, which is the whole point of issue 0034's
    # design. The push lane never noticed because it runs `check-fast` only.
    # ONLY the lane this gate asserts. `platform_header_compile` consumes the
    # nine `platform_hdr_*` stamps, and ALL NINE are `cxx-syntax` records —
    # verified against `examples/fixtures.toml`, not inferred from the ids. An
    # earlier version of this line said `cargo-check` on exactly that inference
    # and excluded the only lane the test needs; it passed locally because the
    # stamps already existed from previous full builds, and failed in CI where
    # they do not.
    #
    # Building every lane instead is what this replaced: that also built
    # `freertos_firmware`, a `cargo-build` row needing the FreeRTOS KERNEL
    # SUBMODULE which CI does not provision.
    #
    # issue 1656 — plus the two C++ VERDICT builders: `platform_header_compile`'s
    # negative cell is a `cxx-syntax-verdict` row now and
    # `cross_libc_precedence_gate`'s three cross compiles are
    # `cxx-compile-verdict` rows. Neither needs anything `cxx-syntax` does not
    # (a C++ compiler; the cross one is RECORDED as absent, not required).
    NROS_COMPILE_CHECK_LANES=cxx-syntax,cxx-syntax-verdict,cxx-compile-verdict bash scripts/build/compile-check-fixtures.sh
    # Issue 0673 — through `_nextest-tolerant`, not bare `cargo test`.
    #
    # `cross_libc_precedence_gate` did the right thing for its time: it called
    # `nros_tests::skip!` when `arm-none-eabi-g++` has no usable libstdc++, with
    # a comment saying "Skip rather than false-fail". But `skip!` PANICS with a
    # `[SKIPPED]` marker, and a bare runner counts that as a FAILURE — only the
    # junit rewrite in `_nextest-tolerant` turns it back into a skip. So a
    # correct skip was reported as a red, and it made the merge group fail on an
    # ENVIRONMENT FACT rather than on anything in the change.
    #
    # That fact is not incidental either: this gate lives in `check-build` ->
    # `ci-l1`, which promises "no SDK, no QEMU and no cross toolchain". A C++
    # capable newlib cross is exactly a cross toolchain, so the skip is the lane
    # contract working, and swallowing it as a failure was the bug.
    #
    # A real failure still fails: the tolerance keys on the marker, and a
    # build/setup error (nextest exit != 100) is never absorbed.
    just _nextest-tolerant \
        -p nros-tests --no-fail-fast \
        --test platform_header_compile \
        --test cross_libc_precedence_gate \
        --test zephyr_prjconf_requirements

# Link-determinism gate (RFC-0042 D3) — build the host staticlib pair, then assert
# the `--allow-multiple-definition` masked dups are ONLY the shared Rust dep
# closure (no app ODR violation). The `check.yml` staticlib step (SSoT).
[private]
[group('uses:root-target')]
[metadata("tier", "build")]
[metadata("cpu-basis", "light", "median peak 1 over 9 build-tier runs on host 139 (max 9, once)")]
[metadata("topic", "compile-lanes")]
staticlib-symbols:
    #!/usr/bin/env bash
    set -e
    bash scripts/build/link-determinism-fixture.sh
    # Skip-capable: routed through the tolerant runner so an unmet
    # precondition reads as a SKIP rather than a red naming a test the
    # change never touched. Gated by `check-skippable-tests-tolerant`.
    just _nextest-tolerant -p nros-tests --no-fail-fast --test staticlib_duplicate_symbols

# Compile the TEST targets. Buildless gates never touch `#[cfg(test)]` code, and
# neither does `check-workspace`'s clippy (no `--all-targets`), so a field added
# to a shared struct can leave every test initializer broken while `check-fast`
# stays green. That happened twice in one session — `SchedTaskRtosSpec` gained four
# fields (phase-330 W1.a) and `ComponentConfig` gained `class` (issue 0392 B) —
# and both landed green with seven initializers unbuildable.
#
# `cargo check`, not `cargo test`: this is about COMPILING the test targets;
# running them belongs to `test-all`. Warm cost ~13s (root) + ~19s (CLI); the
# first run on a cold target dir is minutes, like any other compile here.
#
# Issue 0466 — this is a check-BUILD gate, and used to sit in `check-fast`.
# Compiling the workspace needs the `-sys` SOURCE submodules, which the push
# lane deliberately does not provision (gate.yml gates that on
# `event_name != 'push'`), so on every push it died:
#
#     error: failed to run custom build command for `zpico-sys`
#
# `just` stops at the first failed dependency, and 25 gates sat behind this one
# — every fmt gate, the FFI/sizes mirrors, doc-refs, string conventions. So its
# real per-push coverage was ZERO while it masked all of them. Four source-level
# reds reached main during exactly that window.
#
# Moving it costs no coverage anyone actually runs: `just check` is
# `check-fast` + `check-build`, so a local `just check` / `just ci` runs the
# identical set, and CI still runs it on PR + nightly. What changes is that the
# push lane can now finish — measured on a pristine, source-free, CLI-free
# checkout: `just check fast` green in 23s, two graceful skips, no failures.
#
# The reason it was written (a struct field breaking every test initializer
# while buildless gates stay green — twice in one session) is untouched: the
# gate still runs, in the tier that can actually compile.
[private]
[group('uses:root-target')]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0392")]
test-targets:
    #!/usr/bin/env bash
    set -euo pipefail
    # clippy, not `cargo check`: it COMPILES the same targets, so linting here
    # costs nothing extra over the compile this gate already needed, and it
    # closes the second half of the same blind spot — a lint in code you just
    # wrote could only be seen by the build tier. `-D warnings` on both, which
    # the host clippy did not previously enforce (the embedded one always did).
    cargo clippy --quiet --workspace --all-targets --no-default-features \
        {{HOST_UNCHECKABLE}} -- -D warnings
    # Then each crate ALONE, under its own default features. `--workspace`
    # UNIFIES features across members, so a crate's test target can compile
    # only because a SIBLING turned on a feature it needs. nros-node is
    # `#![no_std]` with empty defaults; its `cancel_tests` used `std` and
    # `alloc`-gated methods with neither in its gate, which the line above passed
    # (some member unifies `nros-node/std`) while `cargo test -p nros-node`
    # and `cargo clippy -p nros-node --all-targets` failed with 20 errors.
    # Same exclusions as above, for the same reason. Every failing crate is
    # named, not just the first.
    excl=" {{HOST_UNCHECKABLE}} "
    members="$(cargo metadata --no-deps --format-version 1 \
        | python3 -c 'import json,sys; print(" ".join(sorted(p["name"] for p in json.load(sys.stdin)["packages"])))')"
    failed=""
    for p in $members; do
        case "$excl" in *" --exclude $p "*) continue ;; esac
        cargo clippy --quiet -p "$p" --all-targets -- -D warnings || failed="$failed $p"
    done
    if [ -n "$failed" ]; then
        echo "per-crate clippy (own default features, --all-targets) failed:$failed"
        echo "  reproduce: cargo clippy -p <crate> --all-targets -- -D warnings"
        exit 1
    fi
    # GitHub #7595 -- the same lint under the PINNED NIGHTLY
    # (tools/rust-toolchain.toml), whose clippy disagrees with stable's: until
    # this ran, only the scheduled feature sweep's NuttX row used it, and three
    # nightly-only lints reached main. Four passes, each a feature set a stable
    # lane already names, then a REACH check: every host-member source must be
    # compiled by some pass or be listed, with a reason, in
    # config/nightly-clippy-unreached.txt. ~60 s cold, ~6 s warm on a 32-core
    # host; its own target subdir. A missing nightly or clippy is red, naming
    # the fix for an image and for a self-hosted runner.
    python3 scripts/nightly-clippy.py --check
    # The CLI is its own workspace (own manifest + lock) and its exclusions have
    # a single home in `check-cli-clippy` — call it rather than restate them.
    just check cli-clippy
    # GitHub #6682 -- and for an arm64 host, whose C ABI differs.
    just check cli-aarch64
    echo "clippy + test targets clean (root + cli)."

# Clippy every feature of the API and core crates, one feature at a time over
# each crate's base set (`scripts/check-feature-sweep.py` has the table, the
# reasoned SKIP list and the EXPECTED refusals). `test-targets` above lints each
# crate under its own defaults and the workspace under unified features; a
# feature neither names is linted nowhere, and the first sweeps found 20 such
# combinations red across nros-node, nros, nros-log, nros-c and nros-cpp — two
# of them did not compile. ~200 clippy runs, ~15 min warm, so it is SCHEDULED
# (host-tests.yml `feature-sweep`), never merge-gating, and not in `build`.
feature-sweep *args:
    #!/usr/bin/env bash
    set -euo pipefail
    NROS_C_API_SHIPPED_FEATURES="{{C_API_SHIPPED_FEATURES}}" \
        python3 scripts/check-feature-sweep.py {{args}}

# Check workspace: formatting and clippy (no_std, native)
# nros-c/nros-cpp/standalone RMW staticlib wrappers excluded from no_std
# check: staticlib/cdylib requires a platform-specific panic/runtime setup.
# nros-rmw-{zenoh,dds,xrce}-cffi excluded because their `*Rmw` type
# imports are platform-feature-gated by the underlying impl crate
# (e.g. `ZenohRmw` only exists when one of `platform-{posix,zephyr,…}`
# is on). `--no-default-features --workspace` strips every feature
# from every member at once, so the cffi shim's `RustBackendAdapter<R>`
# can't resolve its type parameter. Real consumers always specify
# a platform; the per-feature combinations are covered by
# `check-workspace-features` further down.
# Kept as a name others may invoke. Its former jobs moved: `fmt --check` ->
# `check-workspace-fmt` (fast tier), host clippy -> `check-test-targets`.
# That second move was to the fast tier, then (issue 0466) OUT of it into
# `build-serial`, which runs on schedule only — and this recipe kept echoing
# "clippy now run[s] in the fast tier". `workspace-all` called it as its HOST
# half, so from then until 2026-09-11 no merge-gating lane ran a host clippy at
# all: 20 errors in nros-node's own test target and a `needless_borrow` in
# nros-tests reached main. `workspace-all` now calls `test-targets` directly.
[private]
[metadata("tier", "verb", "aggregate: depends on `workspace-fmt`, echoes where its jobs went")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-0466")]
workspace: workspace-fmt
    @echo "check-workspace: fmt only; host clippy is check-test-targets."

# Run the embedded workspace clippy, then the host one, each with the whole
# `NROS_BUILD_JOBS` budget (same knob the build recipes thread — no hardcoded
# `-j`). They used to run CONCURRENTLY with half the budget each, but the
# halves are far apart in size: measured on main with 2 jobs each, embedded
# 49 s and host 597 s (the workspace, the per-crate loop, the CLI and its
# aarch64 check), so half the runner sat idle for nine minutes while the
# critical path ran at half width. The host clippy alone at 4 jobs: 301 s
# against 435 s at 2. Both still run standalone.
[private]
[group('uses:root-target')]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
workspace-all:
    #!/usr/bin/env bash
    set -uo pipefail
    jobs="${NROS_BUILD_JOBS:-$(nproc 2>/dev/null || echo 8)}"
    # Issue 1868: install the pinned toolchain ONCE, before forking. Each half's
    # first `cargo` goes through the rustup proxy, which installs whatever the
    # toolchain file names that is missing. Two halves doing that at once race
    # on rustup's shared downloads dir ("component download failed for
    # rust-std-<target>: could not rename 'downloaded' file"), which ejected
    # three merge-queue batches on 2026-10-13. The same rule `rustup target add`
    # follows further down: serially, first. Every pinned channel, through the
    # same installer `gate-lane.sh` uses (local check first, so the CI
    # image, which bakes the list, fetches nothing).
    scripts/lib/install-rust-toolchains.sh || {
        echo "workspace-all: [INFRA] could not complete the pinned Rust toolchains (issue 1868)" >&2
        exit 1
    }
    cargo --version >/dev/null
    # The HOST half is the real host clippy (`--workspace --all-targets`,
    # `-D warnings`, then per crate). It was `just check workspace`, an echo —
    # see that recipe for what that cost.
    # Embedded first: it is the short one, so a failure there reports in
    # under a minute.
    rc=0
    CARGO_BUILD_JOBS="$jobs" just check workspace-embedded || rc=1
    CARGO_BUILD_JOBS="$jobs" just check test-targets || rc=1
    # phase-567 W4 -- the island-shaped workspace, AFTER the clippy halves so
    # it does not split their job budget a third way. It builds images (a
    # census and a board build), so this is the merge-queue job it belongs to.
    just check island-shaped-workspace || rc=1
    # GitHub #6805 -- a host census build, so it sits with the other one.
    just check census-launch-change || rc=1
    exit "$rc"

# phase-567 W4 -- one in-tree workspace shaped like the safety island: param
# files in a sibling package loaded absolute and $(dirname)-relative, a C and a
# Rust component in one image, pools raised above their derived counts, a
# census and a board build, and check-knob-delivery over the committed snapshot
# of its Zephyr image's build dir. Every layout a downstream project reports
# that the tree did not cover is added to the workspace in the same PR as its
# fix. Needs the FreeRTOS cross toolchain and sources (gate.yml provisions
# them for `check-workspace-all`).
[private]
[metadata("tier", "post-build", "builds a census image and a FreeRTOS board image; minutes")]
[metadata("topic", "compile-lanes")]
island-shaped-workspace:
    ./tests/island-shaped-workspace-tests.sh

# GitHub #6805 -- a launch that gains a node makes the census stale, and
# `nros configure --census` takes it again; nothing changed, or a contract edit
# alone, keeps it. Builds one host census image, twice; no board toolchain.
[private]
[metadata("tier", "post-build", "builds a host census image twice; minutes")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#6805")]
[metadata("guideline", "none", "one command's behaviour, not a rule a contributor follows")]
census-launch-change:
    ./tests/census-launch-change-tests.sh

# phase-567 W4 -- the island-shaped workspace's Zephyr image, live: build it
# (native_sim, Zephyr 3.7), run check-knob-delivery over the real build dir,
# and fail when the committed snapshot the merge queue checks differs from it.
# DAILY (nightly.yml): the merge queue has no west workspace (user ruling
# 2026-11-13).
[private]
[metadata("tier", "live", "builds a Zephyr image; needs a west workspace")]
[metadata("topic", "compile-lanes")]
island-shaped-zephyr:
    ./tests/island-shaped-zephyr-tests.sh

# Issue 2957 -- the merge queue checks the island-shaped Zephyr image over a
# snapshot only the daily lane compares with a live configure. A branch that
# edits a file the configure reads (the snapshot's inputs.txt, written by the
# regen from build.ninja's RERUN_CMAKE edge) regenerates the snapshot or
# carries the `Island-Snapshot: checked <digest>` trailer that
# `island-shaped-zephyr` prints. Reads the branch from its merge base with
# origin/main; passes on merge_group and push. Buildless, ~1 s.
[private]
[group('needs:git-history')]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-2957")]
island-snapshot-inputs:
    @python3 scripts/check/check-island-snapshot-inputs.py

# phase-567 W4 -- rewrite the committed snapshot from a live build of the
# island-shaped Zephyr image. Run it when `island-shaped-zephyr` reports the
# snapshot stale, and commit the result.
[private]
[metadata("tier", "manual", "builds a Zephyr image; rewrites a tracked fixture")]
[metadata("topic", "compile-lanes")]
island-shaped-zephyr-regen:
    ./tests/island-shaped-zephyr-tests.sh --regen

# Issue 3030 -- the host metadata probe of nodes that link a device-only
# vendor library (`nano_ros_device_link_libraries`) against a committed
# stand-in sysroot: one probed with a host stub, one recorded un-probeable by
# the vendor function its constructor calls, and both un-probeable with no
# sysroot. Builds the probe project; minutes.
[private]
[metadata("tier", "post-build", "builds the metadata probe project; minutes")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#5785")]
[metadata("guideline", "none", "a live check of one fixture workspace")]
device-libs-probe:
    ./tests/device-libs-probe-tests.sh

# Check workspace for embedded target (Cortex-M4F)
# Excludes zpico-sys: requires native system headers for CMake build
# Excludes nros-tests: requires std (test framework dependencies)
# Excludes nros-c/nros-cpp/standalone RMW staticlib wrappers:
# staticlib/cdylib requires a platform-specific panic/runtime setup.
#
# Builds into a dedicated `target-embedded/` (CARGO_TARGET_DIR) so the
# thumbv7 artifacts never share cargo's per-target-dir build lock with the
# host clippy, and the two do not evict each other's units.
[private]
[metadata("tier", "post-build", "cross-compiles the workspace for thumbv7; minutes")]
[metadata("topic", "compile-lanes")]
workspace-embedded:
    #!/usr/bin/env bash
    set -euo pipefail
    # issue 0287 — the exclude list is DERIVED, not hand-written.
    #
    # cargo unifies features across every workspace member when this builds the
    # workspace for a thumb target, regardless of what firmware can reach. One
    # host-only member therefore turns `std` on for everything and the lane dies
    # in an unrelated crate (`can't find crate for `std`` in nros-serdes, which
    # is merely the first no_std crate cargo reaches). The 20-line hand list
    # that used to live here carried no reasons and nothing tied an entry to its
    # crate; each crate now declares `[package.metadata.nros] host-only = true`
    # with a reason, and the script below derives the flags.
    echo "Checking workspace for embedded target..."
    source scripts/build/cargo.sh
    excludes="$(bash scripts/build/host-only-members.sh)"
    # issue 0400: box-aware target dir — a relative `target-embedded` overrides
    # the ROS distrobox's CARGO_TARGET_DIR redirect and shares build-script
    # binaries with the host (GLIBC-mismatch crash + a misleading host-only hint).
    emb_target="$(nros_scoped_target_dir embedded)"
    if ! CARGO_TARGET_DIR="$emb_target" cargo clippy --quiet --workspace \
            --no-default-features --target thumbv7em-none-eabihf \
            $excludes -- -D warnings; then
        echo "" >&2
        echo "[hint] If this failed with \`can't find crate for \\\`std\\\`\` in a crate you did" >&2
        echo "       not touch, a NEW host-only member is leaking \`std\` through cargo" >&2
        echo "       feature unification (issue 0287). The named crate is a victim, not" >&2
        echo "       the cause. Declare the new crate host-only:" >&2
        echo "" >&2
        echo "         [package.metadata.nros]" >&2
        echo "         host-only = true" >&2
        echo "         host-only-reason = \"...\"" >&2
        exit 1
    fi

# Issue 1882 -- the native-example clippy fan-out, as a build-tier GATE.
# `check::build` runs `just check <gate>` for each build-tier gate and never
# the body of the old `build-serial:` list recipe, so the `@just linux check` that used to end
# that body went unreached from 2026-09-03 (#0993) and nothing linted
# `examples/` for six weeks. A call in the body is a second spelling that can
# rot unseen; a name on the list is the only thing the runner reads.
# A module cannot name another module's recipe as a dependency, hence the call.
# Needs the `nros` CLI on PATH (`just setup-cli`, `source ./activate.sh`):
# `lint-example-leaf.sh` renders each leaf with `nros configure` before linting it,
# decided by the leaf's shape, so no hand sync and no `just generate-bindings`
# (issue 1892).
#
# Issue 2380 -- one nextest unit per leaf (`NROS_GATE_LIST_UNITS` /
# `NROS_GATE_UNIT`, scripts/build/lint-examples.sh). As ONE test the lane took
# 62 to 87 % of the harness's 2400 s budget on a loaded host and timed out at
# load ~90: 32 cargo roots each compile the nros stack, and issue 0616 forbids
# them sharing a target dir, so the work is real and only its budget was
# wrong. Each unit is weighed as a parallel build beside the other gates. It
# declared `cpu:8` for that; across 9 build-tier runs on host 139 no unit ran
# more than 4 threads (median 1), so it takes the builder default until its
# knee is measured (issue 2625).
#
# Issue 2595 -- a one-node witness workspace's node packages are units too
# (`lint-example-witness.sh`, through the workspace's own configure). They had
# left the leaf list with no lane to take them, and the lane went from 32
# leaves to 1 while it passed. `example-lint-units` (fast line) fails when any
# tracked example package is in no unit and no named exclusion.
[private]
[group('units')]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-1882")]
linux-check:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -n "${NROS_GATE_UNIT:-}" ] || [ "${NROS_GATE_LIST_UNITS:-}" = 1 ]; then
        exec bash scripts/build/lint-examples.sh
    fi
    just linux check

# Issue 2602 -- `just ci gate` holds one `flock` per host. Six cases against a
# throwaway lock dir, each with a negative control: a second gate waits; kill -9
# of the holder frees it before the holder's command ends; an orphaned child
# holds nothing (without `-o` it would) and its gate returns while it runs
# (issue 2763); a hung holder times out red; the waiter's cap is red, names
# the holder and never runs; a zero wait refuses; the hang detector spares a
# busy silent gate and kills an idle one; the wall limit scales with nproc.
# Buildless, ~60 s.
[private]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-2602")]
gate-host-lock:
    @bash tests/gate-host-lock-tests.sh

# `just ci rebase-replay`: a head whose intermediate commit conflicts with the
# base is CONFLICT even though a one-step merge of it applies (the control), a
# commit already on the base is DUPLICATE where a plain rebase drops it (the
# control), a clean branch is CLEAN with its count, nothing is left in the
# repository, and no argument or an unknown ref is a setup failure, never a
# verdict. Throwaway repo, ~1 s.
[private]
[metadata("topic", "compile-lanes")]
[metadata("guideline", "none", "a self-test of one CI tool's verdict, not a general rule")]
queue-rebase-replay:
    @bash tests/queue-rebase-replay-tests.sh

# Issue 2595 -- every tracked example `Cargo.toml` is linted by a
# `linux-check` unit or named by an exclusion with its reason
# (`scripts/lib/example_lint_units.py`). A filter that drops a package with no
# unit to take it fails here, on every PR, not after it has hidden one. The
# self-test's negative control is that shape. Buildless.
[private]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-2595")]
example-lint-units:
    @python3 scripts/lib/example_lint_units.py list >/dev/null
    @echo "example-lint-units: OK (every tracked example package is in a lint unit or a named exclusion)"

# Check workspace with various feature combinations
[private]
[group('uses:root-target')]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
workspace-features:
    @echo "Checking feature combinations..."
    # Phase 128.C.3 — `nros/rmw-zenoh-cffi` feature deleted; the
    # umbrella now only carries `rmw-cffi`. Backend selection is
    # done by adding the matching `nros-rmw-<name>` dep.
    # Phase 248 C5c — the `nros` umbrella dropped its `platform-*` features
    # (platform now comes from `nros-platform`/board/RMW crates, not the umbrella),
    # so the combo lints `nros` without `platform-posix` (nros-c/nros-cpp still
    # carry it — see the nros-c combo below).
    @echo "  - nros: cffi + humble"
    cargo clippy --quiet -p nros --no-default-features --features "alloc,log,rmw-cffi,ros-humble"
    @echo "  - nros: cffi + iron"
    cargo clippy --quiet -p nros --no-default-features --features "alloc,log,rmw-cffi,ros-iron"
    @echo "  - nros-c: zenoh-cffi + posix + humble"
    cargo clippy --quiet -p nros-c --no-default-features --features "{{C_API_SHIPPED_FEATURES}}"
    @echo "  - nros: cffi (no_std)"
    cargo clippy --quiet -p nros --no-default-features --features "rmw-cffi"
    @echo "  - transport: sync-critical-section"
    cargo clippy --quiet -p nros-rmw --no-default-features --features "sync-critical-section" --target thumbv7em-none-eabihf
    @echo "  - nros-rmw (alloc,log)"
    cargo clippy --quiet -p nros-rmw --features "alloc,log"
    # Phase 214.G.2 — workspace-wide no-default-features smoke. Catches
    # the feature-unification regression class (Track F) at `just check`
    # time rather than waiting for `just test-unit`. `--no-run` compiles
    # all tests without executing — keeps the gate fast (no test runs)
    # while still exercising the trans-feature dep graph.
    #
    # `--exclude nros-c`: pre-existing latent test-compile bug in
    # `packages/api/nros-c/src/cdr.rs:565` references `std::ffi::CStr`
    # but the lib is no_std-by-default. Filed for separate fix; gate
    # remains valid for every other crate. Remove the exclude once the
    # nros-c lib-test gating lands.
    @echo "  - workspace: test-compile --no-default-features"
    cargo test --no-run --workspace --exclude nros-c --no-default-features --quiet
    # issue 0619 — the exclude above is what let nros-c's lib test rot unnoticed:
    # excluded from the ONLY test-compile gate, it was covered by nothing at all.
    # The exclude is about --no-default-features specifically (no panic handler,
    # no platform port), so the fix is not to drop it but to give nros-c its own
    # line with DEFAULT features, where it does link. Issue-0196 rule: a gate
    # must cover the class it claims to.
    @echo "  - nros-c: test-compile (default features)"
    cargo test --no-run -p nros-c --quiet
    # phase-418 418.2 — the IVC path, which reaches the Orin safety island and
    # is on no other lane.
    #
    # The DEFAULT-stub configuration of `nvidia-ivc` and `zpico-link-ivc` is
    # already covered: both are workspace members, so the
    # `--workspace --no-default-features` test-compile above builds them (this
    # was MEASURED before adding a row for it — 418.2's text says the stub still
    # needs one, and it does not). What that line cannot reach is the C half:
    # `link-ivc` is a zpico-sys FEATURE, so nothing off it compiles the vendored
    # `zenoh-pico/src/link/{unicast,config}/ivc.c`, and phase-415 could delete
    # or break either file with every lane still green.
    #
    # A clippy row, not a `cargo check`: the build script runs either way, which
    # is what emits `Z_FEATURE_LINK_IVC 1` and compiles the two `ivc.c` TUs, and
    # clippy is what this lane spells everywhere else.
    @echo "  - zpico-sys: link-ivc (compiles the vendored ivc.c)"
    cargo clippy --quiet -p zpico-sys --features link-ivc
    # issue 0814 — the loan/borrow surface, which had NOT COMPILED since issue
    # 0812 retyped the backend token (`*mut c_void` -> `*mut rmw_loan_token_t`)
    # and left these three FFI call sites behind. Seven errors, for months,
    # caught by nothing: no lane enables `lending`, so the crate's whole
    # zero-copy API was never built — while the committed cbindgen header went
    # on declaring all five symbols unconditionally.
    #
    # Both rows, because the two differ in what they even contain: without
    # `alloc` the receive half is `cfg`-ed out (it boxes a `RecvView` per
    # borrow — 0812's own open item), so the no-`alloc` row is the publish
    # surface and the `std` row is the whole thing. Checking one would leave
    # the other exactly as dark as before.
    #
    # The embedded-target twin of this is the lending slice in
    # `check::no-std`; `nros-c` cannot go there because its build script needs
    # a cross C toolchain.
    @echo "  - nros-c: lending (publish surface, no alloc)"
    # `panic-platform` is nros-c's own `default` and is named here for the
    # reason its manifest gives: `--no-default-features` builds this crate's
    # staticlib, which is a FINAL artifact and needs a `#[panic_handler]`.
    cargo clippy --quiet -p nros-c --no-default-features --features "panic-platform,rmw-cffi,lending" -- -D warnings
    @echo "  - nros-c: lending + hosted (publish AND borrow surface)"
    cargo clippy --quiet -p nros-c --no-default-features --features "alloc,env,log,panic-platform,rmw-cffi,lending,platform-posix" -- -D warnings
    @echo "All feature checks passed!"



# issue 1472 / phase-451 W4 — the tests of workspace-EXCLUDED crates.
#
# `cargo test --workspace` reaches members. A crate in the root `exclude` list
# is reached by nothing, so its tests do not fail or flake — they never run,
# and nothing says so. phase-451 W4 found it for one crate and called for "a
# per-crate test lane, not membership", membership being unavailable:
# `cortex-m`, `esp-hal` and `nros-platform-critical-section` each pick a
# different `critical-section` restore-state width and it refuses more than one.
#
# Measured, the phase understated it — 36 tests across three crates, all
# passing, one of which (`openeth-smoltcp`, 32 tests) is named nowhere in
# `just/`, `scripts/` or `.github/` at all.
#
# On the BUILD lane: it compiles three crates. 0.6 s warm.
[private]
[metadata("tier", "build")]
[metadata("cpu-basis", "light", "median peak 1 over 9 build-tier runs on host 139 (max 4)")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-1472")]
excluded-crate-tests:
    @bash scripts/run-excluded-crate-tests.sh

# Issue 2116 — every transport variant of a dual-transport board crate
# (`ethernet` + `serial`) builds clippy-clean for the board's own triple. Images
# and fixtures build the DEFAULT set, which carries `ethernet`, so the `serial`
# variant was compiled by nothing and `nros-board-esp32-qemu` stopped building
# with it. Subjects, triples and feature sets are derived; ~37 s cold.
[private]
[metadata("tier", "build")]
[metadata("cpu-basis", "light", "peak 1 runnable in every one of 9 build-tier runs on host 139, cold ones included")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-2116")]
board-transport-variants:
    @python3 scripts/check/check-board-transport-variants.py

# phase-467 Row 11, C++ half — the `rmw-cffi`-gated unit tests of nros-cpp's
# FFI edge (`nros_cpp_install_argv_remaps`: the NULL-handle validate path, the
# reason buffer, a bad argv), and `tests_wait_lock` (issues 2843/2848: a
# callback waiting for a service is refused at once and leaves the executor to
# other threads, driven over a stub backend with the executor lock installed),
# and `tests_level_lock` (#6077: a second level refuses a lock without thread
# identity). `test-unit` builds nros-cpp with its DEFAULT
# features, which carry no `rmw-cffi`, so without this recipe these tests are
# compiled by nothing and pass by not existing (issue 1226's shape).
#
# Its own target dir for issue 1354's reason: nros-cpp's build script writes a
# generated config header into a path with no feature in it, and the `cpp`
# lane's probes compile against that header under a DIFFERENT feature set.
[private]
[metadata("tier", "build")]
[metadata("cpu-basis", "light", "median peak 1 over 9 build-tier runs on host 139 (max 2)")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-2843")]
cpp-ffi-tests:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    export CARGO_TARGET_DIR="$(nros_scoped_target_dir check-cpp-ffi-tests)"
    bash scripts/test/gate-nextest.sh cpp-ffi-tests -p nros-cpp --lib --no-default-features --features alloc,env,log,rmw-cffi \
        install_argv_remaps_tests tests_wait_lock tests_level_lock

# Issue 1373 — the fast tier, run in a checkout with NO submodules (the shape
# `git worktree add` produces), must be green. A gate whose subject lives in a
# submodule reports NOT VERIFIED through the skip ledger there; it never fails.
# Behavioural, not a census: matching submodule paths in gate sources finds 17
# of 456 gates and misses both of the gates the issue was filed about.
# ~55 s (it IS the fast tier, in a `--local --shared` clone). Not a fast gate,
# because the tier would recurse; `just ci gate` runs it after `check::fast`.
[metadata("tier", "compile")]
[group('cpu:16')]
[metadata("cpu-basis", "knee", "NROS_GATE_JOBS against solo wall on host 142 (80 CPUs, load under 10): 200 s at 80, 228 s at 32, 282 s at 16, 396 s at 8, 625 s at 4, ~2,400 CPU-s each (phase-584 W4)")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-1373")]
pristine-checkout:
    @bash scripts/ci/pristine-checkout-fast.sh

# Issue 1355 — every `rtos_e2e` platform's own `just <module> test` selects its
# cells (`rtos_e2e` + `test(<Variant>)`). `threadx_riscv64` ran its side target
# alone, so its nightly job went green over four Cyclone/errno tests and never
# ran a `Platform__ThreadxRiscv64` cell. Platforms derived from `Platform`'s
# `Display` arms, modules from `check_just_sources`; ~0.1 s.
[private]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-1355")]
platform-lane-cells:
    @python3 scripts/check-platform-lane-cells.py

# Issue 2722 -- the lint list is DERIVED from what the lanes build, never
# written beside them: `cargo clippy -D warnings` over every `-p <crate>
# --features <set>` a recipe, a script or a feature lane builds and no clippy
# site already covers, test targets included when the site builds tests. The
# `nros-cpp` census set sat on `main` with two clippy errors because only
# `census-hooks-complete` built it, and with `cargo test`. A new set is linted
# the day a recipe starts building it.
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "docs-2722")]
built-feature-sets-clippy:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/cargo.sh
    python3 scripts/check-built-feature-sets-linted.py --run "$(nros_scoped_target_dir built-feature-sets)"

# GitHub #7782 -- the parameter store's text capacities reach the C++ API's
# per-build header, and the string read buffer is sized from them. One nros-cpp
# build with both capacities raised to values no default spells, then a
# `-fsyntax-only` TU over the real include chain. Its own target dir.
[private]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "compile-lanes")]
[metadata("issue", "#7782")]
[metadata("guideline", "none", "a store capacity reaching the C++ header; no guideline states that delivery")]
cpp-param-capacities:
    @NROS_CPP_PARAM_CAPACITY_FEATURES="{{C_API_SHIPPED_FEATURES}}" ./tests/cpp-param-capacity-header-tests.sh
