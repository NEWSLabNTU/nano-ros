# nano-ros gates: rmw
#
# The RMW backends: zenoh, cyclonedds, XRCE, uORB, and the entity
# budgets they share.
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

# issue 0460 — a capability's service count must match the slots the executor
# sizing reserves for it. The counts live in `executor_sizing` (only a crate the
# proc-macro depends on can supply a const at expansion time) while the services
# live in `nros-node`, which does not depend on it — so nothing in the type
# system ties them together.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-0460")]
capability-slot-counts:
    @bash scripts/check-capability-slot-counts.sh

# Issue 0984 — `libnros_rmw_cyclonedds.a` is built from TWO authored source
# lists (the cmake target, and `let cpp_files` in the sys crate's build.rs), and
# #0970 added `nros_sertype.cpp` to only one. The cmake path kept linking, so
# nothing looked wrong; every RUST fixture that reached the link stage died on
# an undefined `create_nros_sertype` referenced from inside the archive.
#
# `build.rs` already carried a comment warning about this exact drift. A comment
# is not a check.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-0984")]
cyclone-backend-sources:
    @python3 scripts/check-cyclone-backend-sources.py

# Issue 1577 — every RMW backend crate DECLARES how it delivers a subscription
# (`nros-rmw/in-place-dispatch` or `nros-rmw/buffered-dispatch`), and
# `nros-node/build.rs` honours a sizing descriptor's `in_place` row only when the
# linked backends claim in-place and none buffers. One descriptor serves builds
# that link different backends by cargo feature, so the descriptor alone cannot
# answer it.
#
# Holds: every `packages/rmw/` crate classified (both directions); each backend
# enables exactly its feature on a non-optional dep; nothing else enables one;
# the CLI producer's `backend_dispatch()` table agrees; the `links` carrier's
# three ends exist. Buildless, self-test on the normal path.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-1577")]
backend-dispatch-declared:
    @python3 scripts/check/check-backend-dispatch-declared.py

# issue 0974 — `CONFIG_NROS_CYCLONEDDS_DOMAIN_ID` defaults to `NROS_DOMAIN_ID` so
# the two knobs cannot split; pinning a literal breaks that link silently, which
# is phase-180's split-brain (issue 0161). Both `nros new`'s template and the
# Zephyr getting-started page were emitting the pin, so every generated
# cyclonedds project started split-brained and the book taught the pattern.
[group("check")]
[metadata("topic", "rmw")]
[metadata("issue", "docs-0974")]
[metadata("guideline", "GL-0067")]
cyclone-domain-not-pinned:
    @python3 scripts/check-cyclone-domain-not-pinned.py

# RESTORED (2026-09-04). This recipe and its fast-lane list entry were deleted
# by `e569d9a55`, a commit about which Zephyr SDK the CI image bakes, whose
# message does not mention them -- an accidental loss in a rebase, not a
# decision. For a day the test script sat tracked with NO caller anywhere in
# `just/`, `justfile` or `.github/`: a gate that runs nowhere, guarding the
# delivery half of phase-403 step 2, which had merged hours earlier.
#
# `check-test-scripts-have-callers` now catches that class -- it was written
# from this incident and fires on exactly this state.
# phase-403 step 2 -- does the declared `@depth=` REACH A COMPILER?
#
# `just check cpp` proves the CHECK: it compiles a TU whose declared depth and
# passed QoS disagree and asserts the build is rejected, with the topic and both
# numbers in the diagnostic. It hands the table to the compiler with a `-I` of
# its own, so it says nothing about DELIVERY.
#
# This is the delivery half, and it is the half that goes wrong silently: a
# component whose generated table never lands on its include path compiles with
# every declared-depth assertion disabled, and looks exactly like a component
# whose depths all agree. Six mechanisms in this campaign have been correct and
# unreachable for precisely that reason.
#
# Drives the PRODUCTION seam in a real configure with the real CLI: the
# register call's `_nros_declared_qos_arm()`, the entry's
# `_nros_declared_qos_record_model()`, and the deferred render between them --
# then COMPILES a disagreeing call site against the header that configure just
# wrote and requires the build to fail (issue 1084's negative control). Needs
# cmake, a C and a C++ compiler and a built `nros` -- and SKIPS rather than
# passing when any is missing, because a gate that examined nothing must not
# read as a pass.
[group('needs:cli')]
[metadata("topic", "knobs")]
[metadata("issue", "docs-1084")]
declared-qos-header:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    command -v cmake >/dev/null 2>&1 || _missing="$_missing cmake"
    command -v cc >/dev/null 2>&1 || command -v gcc >/dev/null 2>&1 \
        || _missing="$_missing cc"
    command -v c++ >/dev/null 2>&1 || command -v g++ >/dev/null 2>&1 \
        || _missing="$_missing c++"
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # issue 1850 — $NROS_CLI, else this checkout's CLI; never PATH.
    _cli="$(nros_cli_bin --checkout-only)" || _missing="$_missing nros(just setup-cli)"
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip declared-qos-header "missing:$_missing"
        exit 0
    fi
    export NROS_CLI="$_cli"
    ./tests/cmake-declared-qos-header-tests.sh

# phase-454 W10 — the RUST half of the declared-QoS depth check, end to end.
#
# The C and C++ halves are compile-time, so a gate can put a disagreeing call
# site in front of a compiler and read the verdict. Rust's half cannot be: a
# RUST component is an empty cmake INTERFACE library with no preprocessor in
# its lane, there is no macro seam at the subscribe site, and the topic is a
# runtime `&str`. Its check therefore runs at REGISTRATION, and the thing a
# gate has to prove is DELIVERY: that `NROS_ENTITY_DECLARED_DEPTHS` reaches
# `nros-node/build.rs`, that the parse keeps the rows, that both type
# spellings are emitted, and that a disagreement is actually refused.
#
# Every one of those can fail silently. A carrier cmake never forwards, a
# parse that drops every row and a table keyed on a spelling no call site
# writes all look exactly like "no mismatch here" — which is the shape six
# mechanisms in this campaign have already had.
#
# So the lane builds nros-node THREE times and asserts the differences:
#
#   1. WITH the cmake road's variable, the `nros_declared_qos_table` cfg is on,
#      both declared-image tests exist and must PASS — the REFUSAL (a depth 10
#      registered against a declared 1 on the C/C++ seams' `check`) and the
#      TAKE (an unstated Rust call site's `QoSProfile::default()` coming back
#      at the declared 1).
#   2. WITH the cargo LEAF road's carrier instead — a sizing descriptor and NO
#      variable — the same two tests must pass over the same table, PLUS a third
#      (issue 1256): the descriptor is the only carrier of a declared reliability
#      or durability, and the policy test is compiled only where one arrived, so
#      exactly 3 here and exactly 2 on the depth-only variable -- and (issue
#      1608) a FOURTH, a declared PUBLISHER, which only the descriptor carries
#      and which is compiled only where a publisher row arrived, so 4 here --
#      and (phase-519 W3b) a FIFTH, a declared arrival rate, so 5.
#      phase-454 W13:
#      `NROS_ENTITY_DECLARED_DEPTHS` is written by the cmake entity inventory
#      and by nothing on the leaf road, so for two waves `DECLARED_QOS_ROWS`
#      was `None` on exactly the road W12 taught to read a contract, and the
#      check had nothing to compare. A carrier that reaches one road and not
#      the other reads, from inside the crate, exactly like a carrier that
#      works.
#   3. WITHOUT either, the same filter must match NOTHING. Otherwise a cfg that
#      was always on would make steps 1 and 2 green while proving nothing about
#      delivery.
#
# CARGO_TARGET_DIRs OUTSIDE the tree's, because a carrier is a build input:
# sharing the tree's would rebuild nros-node and everything above it on every
# subsequent command.
#
# And ONE PER CARRIER, which is not tidiness. `NROS_SIZING_DESCRIPTOR` names a
# PATH, so by issue 0491's rule the build script watches the descriptor's
# CONTENT and deliberately does NOT declare the variable a fingerprint input —
# so going from "descriptor set" to "nothing set" leaves cargo up to date, and
# the no-carrier step would re-run the PREVIOUS step's binary and report its
# table as proof that no table exists. Measured: the third step passed 2 tests
# that step 2 had built. A `touch` on build.rs would also force it and would
# re-stale every prebuilt fixture in the tree; a second directory costs ~4 s.
#
# TWO directories, not three. The descriptor's needs its own for the reason
# above. The variable and no carrier can share one, because
# `NROS_ENTITY_DECLARED_DEPTHS` IS a fingerprint input (`rerun-if-env-changed`):
# going from it to nothing, or back, reruns the build script and rebuilds
# nros-node alone, so each step runs its own table. A third directory was a
# third cold build of every dependency, and on a loaded fast lane most of this
# gate's wall time was spent waiting for those builds. The descriptor's
# directory builds in the background while the shared one runs.
#
# Tier `gate`, not fast (GitHub #7180): it runs `cargo test -p nros-node`, and
# the fast tier is the source-only lane. gate.yml's `check-fast-compile` runs it
# by name on every event, beside `api-parity`; `just ci gate` runs it locally.
[metadata("tier", "compile")]
[metadata("topic", "knobs")]
[metadata("issue", "docs-1256")]
declared-qos-registration:
    #!/usr/bin/env bash
    set -euo pipefail
    echo "Checking the Rust declared-QoS registration check (phase-454 W10/W13)..."
    _dqr_dir="tmp/declared-qos-registration"
    mkdir -p "$_dqr_dir"
    _filter="declared_qos::tests::declared_image"
    _dqr_desc="$PWD/packages/core/nros-node/tests/fixtures/declared-qos-descriptor.toml"
    [ -f "$_dqr_desc" ] || { echo "ERROR: missing descriptor fixture $_dqr_desc" >&2; exit 1; }
    # The descriptor's directory, built while the shared one runs; its own
    # steps below wait for it and then find it up to date.
    _dqr_pre="$_dqr_dir/descriptor.prebuild.log"
    NROS_SIZING_DESCRIPTOR="$_dqr_desc" CARGO_TARGET_DIR="$_dqr_dir/descriptor" \
        cargo test -p nros-node --lib --no-run >"$_dqr_pre" 2>&1 &
    _dqr_pre_pid=$!
    echo "  - carrier 1/2, the cmake road: NROS_ENTITY_DECLARED_DEPTHS"
    _dqr_rc=0
    _dqr_with="$(NROS_ENTITY_DECLARED_DEPTHS='std_msgs/msg/Int32|/chatter=1' \
        CARGO_TARGET_DIR="$_dqr_dir/shared" \
        cargo test -p nros-node --lib "$_filter" 2>&1)" || _dqr_rc=$?
    [ "$_dqr_rc" -eq 0 ] || _dqr_with="cargo exited $_dqr_rc"$'\n'"$_dqr_with"
    case "$_dqr_with" in \
        *"test result: ok. 2 passed;"*) ;; \
        *) echo "ERROR: the declared-image tests did not both run and pass." >&2; \
           echo "       Either NROS_ENTITY_DECLARED_DEPTHS is not reaching" >&2; \
           echo "       nros-node/build.rs, or the rows were dropped by the parse --" >&2; \
           echo "       in which case every Rust subscription registers unchecked" >&2; \
           echo "       and none takes the depth its build reserved for." >&2; \
           echo "--- cargo said ---" >&2; echo "$_dqr_with" >&2; exit 1 ;; \
    esac
    echo "  - carrier 2/2, the cargo leaf road: a sizing descriptor, no variable"
    # Its build's status is not judged here: a build that failed fails the
    # step below, which builds again and says why.
    wait "$_dqr_pre_pid" || true
    _dqr_rc=0
    _dqr_desc_out="$(NROS_SIZING_DESCRIPTOR="$_dqr_desc" \
        CARGO_TARGET_DIR="$_dqr_dir/descriptor" \
        cargo test -p nros-node --lib "$_filter" 2>&1)" || _dqr_rc=$?
    [ "$_dqr_rc" -eq 0 ] || _dqr_desc_out="cargo exited $_dqr_rc"$'\n'"$_dqr_desc_out"
    case "$_dqr_desc_out" in \
        *"test result: ok. 5 passed;"*) ;; \
        *) echo "ERROR: a sizing descriptor's declared endpoints did not reach" >&2; \
           echo "       DECLARED_QOS_ROWS. That is the ONLY carrier the" >&2; \
           echo "       single-package cargo leaf road has -- nothing there sets" >&2; \
           echo "       NROS_ENTITY_DECLARED_DEPTHS -- so a Rust image built from" >&2; \
           echo "       a contract would register a depth its build never" >&2; \
           echo "       reserved for, silently (phase-454 W13). It is also the ONLY" >&2; \
           echo "       carrier of a declared reliability/durability on ANY road" >&2; \
           echo "       (issue 1256): THREE tests must pass here, the third being the" >&2; \
           echo "       policy one, which exists only when a policy row arrived." >&2; \
           echo "       And a FOURTH (issue 1608): a declared PUBLISHER, which only" >&2; \
           echo "       the descriptor carries and which a publisher registration" >&2; \
           echo "       is held to by declared_qos::honour_publisher." >&2; \
           echo "       And a FIFTH (phase-519 W3b): a declared arrival rate, which" >&2; \
           echo "       the registration hands the backend in arrival_rate_mhz." >&2; \
           echo "--- cargo said ---" >&2; echo "$_dqr_desc_out" >&2; exit 1 ;; \
    esac
    echo "  - WITHOUT either: those tests do not exist, so the cfg is load-bearing"
    _dqr_rc=0
    _dqr_without="$(CARGO_TARGET_DIR="$_dqr_dir/shared" \
        cargo test -p nros-node --lib "$_filter" 2>&1)" || _dqr_rc=$?
    [ "$_dqr_rc" -eq 0 ] || _dqr_without="cargo exited $_dqr_rc"$'\n'"$_dqr_without"
    case "$_dqr_without" in \
        *"test result: ok. 0 passed;"*) ;; \
        *) echo "ERROR: the declared-image tests ran WITHOUT a declared table." >&2; \
           echo "       Their cfg is then always on, the steps above prove nothing" >&2; \
           echo "       about delivery, and this lane is a gate that cannot fail." >&2; \
           echo "--- cargo said ---" >&2; echo "$_dqr_without" >&2; exit 1 ;; \
    esac
    # The endpoint INVENTORY: complete ONLY where the descriptor states one.
    # Its five declared-image tests exist on the descriptor step alone (one
    # holds a registration to the generated table); the
    # depth-only variable must never make the table complete, and neither must
    # nothing at all. Same two target dirs, so these reuse the builds above.
    _inv_filter="declared_inventory::tests::declared_image"
    # `none` first: the shared directory was left with no carrier, so the
    # inventory reuses that build and switches it once, to the variable.
    for _inv_step in "none:0" "descriptor:5" "env:0"; do
        _inv_dir="${_inv_step%%:*}"; _inv_want="${_inv_step##*:}"
        echo "  - endpoint inventory, $_inv_dir: expect $_inv_want declared-image test(s)"
        _inv_rc=0
        case "$_inv_dir" in \
            env) _inv_out="$(NROS_ENTITY_DECLARED_DEPTHS='std_msgs/msg/Int32|/chatter=1' \
                     CARGO_TARGET_DIR="$_dqr_dir/shared" \
                     cargo test -p nros-node --lib "$_inv_filter" 2>&1)" || _inv_rc=$? ;; \
            descriptor) _inv_out="$(NROS_SIZING_DESCRIPTOR="$_dqr_desc" \
                     CARGO_TARGET_DIR="$_dqr_dir/descriptor" \
                     cargo test -p nros-node --lib "$_inv_filter" 2>&1)" || _inv_rc=$? ;; \
            *) _inv_out="$(CARGO_TARGET_DIR="$_dqr_dir/shared" \
                     cargo test -p nros-node --lib "$_inv_filter" 2>&1)" || _inv_rc=$? ;; \
        esac
        [ "$_inv_rc" -eq 0 ] || _inv_out="cargo exited $_inv_rc"$'\n'"$_inv_out"
        case "$_inv_out" in \
            *"test result: ok. $_inv_want passed;"*) ;; \
            *) echo "ERROR: the endpoint inventory's declared-image tests ran $_inv_dir" >&2; \
               echo "       with the wrong count (want $_inv_want). The table must be" >&2; \
               echo "       complete exactly when the sizing descriptor states an" >&2; \
               echo "       [[inventory]]: never from the depth-only variable, never" >&2; \
               echo "       from nothing, and always from the fixture." >&2; \
               echo "--- cargo said ---" >&2; echo "$_inv_out" >&2; exit 1 ;; \
        esac
    done
    echo "Rust declared-QoS registration check OK"

# phase-428 W10 — the named QoS presets are upstream's, field by field.
#
# `QOS_PROFILE_PARAMETER_EVENTS` was KEEP_ALL/0 where upstream is
# KEEP_LAST/1000, under a comment claiming parity and above a test asserting
# the wrong value, in one of FOUR hand-transcribed copies of the same seven
# profiles. This binds the SSoT table in `nros-rmw/src/traits.rs` to
# `docs/reference/rmw-qos-profiles.txt`, which is extracted from a real ROS
# install; where one is present it re-extracts and checks the record too.
#
# phase-454 W1 (issue 1256) — and the SIX OTHER SITES. W10 bound the table to
# upstream and left every transcription of it hanging off nothing: a Kconfig
# `default`, the `NROS_RMW_QOS_PROFILE_*` macros, the C component default,
# `nros-c`'s statics, the C++ `qos_table` and XRCE's own no-QoS fallback all
# restated `rmw_qos_profile_default`'s KEEP_LAST(10) independently. The Rust
# ones now READ `QoSProfile::QOS_PROFILE_*` and the rest are compared here,
# field by field, with divergences declared in the mirroring file.
#
# Buildless and 0.2 s, so it belongs on the fast line — no ROS, no cargo, no
# fixtures, and it does NOT degrade to a pass when ROS is absent.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-1256")]
qos-profile-ssot:
    @python3 scripts/check-qos-profile-ssot.py

# phase-428 W9 — a backend may only advertise a QoS policy its code honours.
#
# `supported_qos_policies()` was a hand-written constant per backend, so it
# claimed whatever it had claimed when it was written. Measured:
# `LIVELINESS_MANUAL_BY_NODE` was advertised by the zenoh shim AND the cffi
# route and implemented by neither (cyclonedds folds it onto MANUAL_BY_TOPIC in
# as many words; xrce lowers no liveliness field), and the zenoh shim's four
# CORE policies were read in exactly one place — the DISCOVERY keyexpr — under
# a comment saying all four were honoured at the subscriber buffer.
#
# Every subject list is derived: the policy vocabulary from `QoSPolicyMask`,
# what each bit MEANS from `QoSProfile::required_policies`, the backend list
# from every `impl Session for` under packages/**/src. The negative control
# mutates the REAL sources in memory (delete the depth read, delete a claim,
# move a claim into the discovery-only file, re-advertise the withdrawn bit)
# and requires a red each time, on the normal path.
#
# Buildless and ~0.4 s — it reads sources, nothing else.
[private]
[metadata("topic", "knobs")]
qos-mask-derivation:
    @python3 scripts/check-qos-mask-derivation.py

# phase-403 W9 (issue 0965) — the per-kind CALLBACK SLOT cost has ONE
# definition, tied to the registration sites that actually claim a slot.
#
# `nros dev image entity-inventory` derives NROS_EXECUTOR_MAX_CBS by summing
# `EntityKind::callback_slots()`, and that function is a MIRROR: the CLI is a
# host binary and nros-node is no_std and built for the target, so it restates
# what `Executor::next_entry_slot()` decides. Same rule as the queryable counts
# above — a mirror is acceptable only while something holds it to the
# definition. The specific claim it defends is that a PUBLISHER claims no slot,
# which is why the island's 33 declared entities want 19 and why the bring-up's
# hand-count of "33 handles" over-sized by 14.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-0965")]
entity-slot-costs:
    @python3 scripts/check-entity-slot-costs.py

# Issue 1050 defect (3) — `NROS_ENTRY_RMW` may only name a backend that
# registers under that name.
#
# The RMW selector gained a BAKED rung, so `nano_ros_entry()` /
# `nros_px4_add_module()` now put a NAME on the target and the core resolves it
# through `nros_rmw_cffi::resolve_backend`. That is a LOOKUP, and a miss is
# `Unknown` — a hard error, not a fallback to the registry default — so a rename
# on either side turns every image built for that RMW into one that dies at
# `nros::init()`.
#
# The two vocabularies (cmake's `NROS_RMW_KNOWN`, and the string each backend
# passes to `nros_rmw_cffi_register_named`) agreed by convention and nothing
# held them there. Buildless: both are read out of the sources.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "docs-1050")]
entry-rmw-vocabulary:
    @python3 scripts/check-entry-rmw-vocabulary.py

# issue 1531 — a baked BOOT-CONFIG rung must reach EVERY language surface.
#
# `entry-rmw-vocabulary` above holds the two ends of the SELECTOR's name
# together. This holds the two ends of the LADDER: `nano_ros_entry()` bakes
# `NROS_ENTRY_*` onto the entry target whatever the entry's language, so a rung
# is available to C and C++ alike — and consuming it is a separate act that, for
# `NROS_ENTRY_RMW`, only C++ ever performed.
#
# The asymmetry was invisible for three weeks and was not harmless: issue 1050
# added the rung and in the same commit made a selector-less open with more than
# one registered backend a hard refusal, so C got the new failure mode and not
# the new capability. Issue 1530 is the bill — every native C example failed
# `rclc_support_init` with `RCL_RET_INVALID_ARGUMENT` for eighteen days, behind
# an absorbing stale verdict that reported a `.stamp` file instead.
#
# Scope is DERIVED on both sides (the cmake bakes, intersected with
# `nros_node::BootConfig`'s fields), never authored: plain symmetry over every
# `NROS_ENTRY_*` fires on `MAX_NODES`/`MAX_ENTITIES`, which are legitimately
# C++-only, and an exemption list for those is the "only as complete as whoever
# wrote it" problem this gate exists to answer. Buildless.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-1531")]
entry-rung-consumers:
    @python3 scripts/check-entry-rung-consumers.py

# RFC-0071 D16 (phase-545 W3, issue 2295) — no CLI site answers an RMW name from
# the table `cargo-nano-ros/build.rs` bakes from one checkout. `nros build` read
# it, so a workspace provider (`rmw = "acme"`) was refused as unknown while the
# provider scan found it. Refuses the free `resolve_rmw(`, `RMW_ROWS` and the
# static capability helpers in `nros-cli-core/` and `cargo-nano-ros/src/`; the
# only exceptions are structural (`build.rs`, and the resolver's own
# `#[cfg(test)]` items) and there is no allowlist. Buildless; self-tests on its
# normal path.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-2295")]
rmw-resolve-sites:
    @python3 scripts/check/check-rmw-resolve-sites.py

# Issue 0827 — the infrastructure-queryable counts have ONE definition each,
# tied to the number of servers actually created. A service server IS a zenoh
# queryable, so these are a term in every service-buffer pool the RMW sizes;
# they had SEVEN spellings and no definition, two of them already wrong.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-0827")]
infra-queryable-counts:
    @python3 scripts/check-infra-queryable-counts.py

# Issue 1461 — the C and C++ roads must resolve `nros-c` to ONE feature set.
#
# Every mixed-image road runs cargo twice into one `--target-dir`, and both
# `nros-c` units write `nros-c-generated/rclc/detail/nros_config_generated.h`. Whether
# that is fatal depends on WHICH features differ, and the cheap-looking case is
# the one nobody sees: a back-compat alias spelling on one side gives two
# headers that differ in one informational line, so every probed size agrees,
# nothing fails, and the shared file's mtime moves on every build — which the
# fixture staleness probe reads as an edited source. Three C pubsub coordinates
# produced no runtime result for 18 days behind that.
#
# The same split has also been fatal twice (1100's divergence panic, 1354's
# undefined `config_variant`), each fixed at its own site. This is the class.
# Buildless: two manifests, the rmw descriptors, and a scan of the build glue.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-1461")]
nros-c-feature-agreement:
    @python3 scripts/check-nros-c-feature-agreement.py

# Issue 0737 — an example's message callback may not drop a sample silently.
# From outside the process a silent `return` and a message that never arrived
# are the SAME observation; that ambiguity cost two hosts an investigation each.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-0737")]
no-silent-sample-drop:
    @python3 scripts/check-no-silent-sample-drop.py

# Issue 2410 (found by issue 2403) — the RMW C shim may not fold a backend
# status into a data flag by hand (`rc == NROS_RMW_RET_OK && has`): a failing
# backend then reads as a quiet one. One spelling, `status_report::status_ok`,
# which reports the first error per site. Buildless; self-test on every run.
[metadata("topic", "rmw")]
[metadata("issue", "docs-2410")]
cffi-swallowed-status:
    @python3 scripts/check-cffi-swallowed-status.py

# issue 0777 — seven ABI deviations were justified by "pools are baked", a claim
# true of one backend in five. The conclusion held; the reason did not. This is
# the re-run: every allocation site in a backend, split by whether it is on the
# per-message path or at entity creation. `--check` fails on a steady-state
# allocation with no declared reason, so a new one is argued for rather than
# merged. Source-only, no ROS install, fast line.
[metadata("topic", "rmw")]
[metadata("issue", "docs-0777")]
[metadata("guideline", "GL-0169")]
rmw-alloc-sites:
    @python3 scripts/rmw-alloc-sites.py --check

# Issue 0330 (class of 0155/0163) — a Zephyr Rust example whose `rmw-*` feature
# forwards to a real backend dep must invoke `nros::force_link_backend!`, or
# rustc's staticlib DCE drops the backend's `#[no_mangle]` register export and
# the image boots with NO backend registered. Mutation-verified silent: removing
# the anchor still builds AND links. The anchor used to be emitted by
# `zephyr_component_main!` (so it could not go missing); 0330 moved it to the
# app crate, which is what makes this gate necessary. Buildless.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-0330")]
rmw-force-link-anchor:
    @bash scripts/check-rmw-force-link-anchor.sh

# Issues 0332 + 0349 — the RMW vtable's required-slot list and its
# `.expect("rmw vtable: …")` dispatch sites must be the SAME set. A slot
# expect-ed but not required panics mid-spin on no_std (0332); a slot required
# but not expect-ed refuses working backends (0349 — how xrce became
# unregistrable). Checked both directions. Buildless.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-0332")]
rmw-required-slots:
    @bash scripts/check-rmw-required-slots.sh

# phase-348 W4 — build order derived from package.xml `<depend>`, not from the
# order a SUBDIRS list happens to be written in. Every workspace CMakeLists
# carries "Node pkgs BEFORE entries so the entry codegen sees their metadata";
# the entry packages already state that as <exec_depend>. Covers the cycle and
# bad-subdir rejections and the cmake seam. Needs `just setup-cli`.
# Issue 1068 / RFC-0087's mirror class — micro-XRCE-DDS is compiled by TWO
# lanes from one vendored tree, and the two source lists drifted: `build.rs`
# honoured `NROS_LINK_IP=0` and dropped the UDP transports while the CMakeLists
# compiled them unconditionally, so a serial-only node built from C/C++ carried
# an IP transport the user had removed — a larger image, not an error.
#
# `packages/rmw/xrce/xrce-sources.txt` is now the one list, and this asserts
# that neither lane names a `.c` of its own, that both answer exactly the
# manifest's condition tokens (both directions — a token only one lane answers
# IS 1068, one conditional over), and that no backend source is compiled by
# nobody. Buildless, ~40 ms.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-1068")]
xrce-source-manifest:
    @python3 scripts/check-xrce-source-manifest.py

[private]
[metadata("topic", "rmw")]
zenoh-config-template:
    @python3 scripts/check-zenoh-config-template.py

# Issue 1021 — zenoh-pico 1.8.0 did not COMPILE with `Z_FEATURE_MATCHING=0`,
# which is what the Zephyr lane passes, and no lane but a Zephyr build could
# see it: every other lane compiles MATCHING=1. This syntax-checks every TU the
# shared manifest compiles unconditionally, on the host, in each configuration
# the Zephyr lane's `zephyr_compile_definitions` really passes (derived, not
# restated), with implicit declarations as errors. Its self-test undoes the
# fork's fix (`0343ad1b`) and requires the issue's diagnostic back.
#
# Needs the zenoh-pico source and a C compiler, so on the source-free push lane
# it is a RECORDED skip, not an OK; `gate.yml` provisions zenoh-pico before
# `check fast` on pull_request / merge_group, where it runs. ~5 s at 4 jobs.
[private]
[group('needs:submodules')]
[metadata("topic", "rmw")]
[metadata("issue", "docs-1021")]
zenoh-feature-off-compile:
    #!/usr/bin/env bash
    set -euo pipefail
    rc=0
    out="$(python3 scripts/check-zenoh-feature-off-compile.py)" || rc=$?
    if [ "$rc" -eq 78 ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zenoh-feature-off-compile "$out"
        exit 0
    fi
    printf '%s\n' "$out"
    exit "$rc"

# B46 -- a signal is not a failed connect. Compiles the zenoh-pico fork's shared
# BSD-socket connect helper with `connect()` and `poll()` wrapped to report one
# EINTR each (the real call still runs) and connects to a loopback listener.
# Before the fix the FreeRTOS POSIX tick (SIGALRM, no SA_RESTART) failed a
# one-attempt open this way: on that helper 4 of the 7 cases fail. A refused
# port must still fail. Needs the zenoh-pico source and a C compiler: a
# recorded skip where neither is provisioned, as `zenoh-feature-off-compile`.
[private]
[group('needs:submodules')]
[metadata("topic", "rmw")]
zpico-connect-eintr:
    #!/usr/bin/env bash
    set -euo pipefail
    rc=0
    out="$(bash tests/zpico-connect-eintr-tests.sh 2>&1)" || rc=$?
    if [ "$rc" -eq 78 ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zpico-connect-eintr "$out"
        exit 0
    fi
    printf '%s\n' "$out"
    exit "$rc"

# GitHub #6679 -- the zenoh-pico fork's split-lock ordering test
# (`tests/z_tx_split_lock_order_test.c`: issue 2575's cases and #6679's
# keep-alive case) was run only by hand. Built here with
# `Z_FEATURE_TX_SPLIT_LOCK` on, the way every nano-ros image builds the fork.
# The define goes in CMAKE_C_FLAGS: the fork's CMake has no cache variable for
# it, so a `-D` of the bare name reaches no compile. Without it the test
# compiles to a stub printing `NOT RUN:` and exiting 77 (it exited 0 until
# #7298), so this gate refuses that exit and that output (and anything short of
# `all checks passed`) as a failure: a green
# here means every case ran. Recorded skip only where the source, cmake or a
# C compiler is missing. Host build of the library plus one test, ~5 s cold.
[private]
[group('needs:submodules')]
[group('needs:cmake')]
[group('needs:cc')]
[metadata("topic", "rmw")]
[metadata("issue", "#6679")]
[metadata("guideline", "none", "the fork's tx lock ordering (#6679, issue 2575); no guideline states it")]
zpico-tx-split-lock:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/build-root.sh
    # RFC-0103 D5 — located (store copy, local edit or checkout).
    _missing=""
    zp="$(python3 scripts/lib/source_locate.py zenoh-pico tests/z_tx_split_lock_order_test.c)" \
        || _missing="$_missing zenoh-pico-source"
    for _t in cmake "${CC:-cc}"; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zpico-tx-split-lock \
            "missing:$_missing (\`nros locate zenoh-pico --why\`; git submodule update --init packages/rmw/zenoh/zpico-sys/zenoh-pico)"
        exit 0
    fi
    # Keyed by the located tree: the ladder can move between runs (a store
    # copy appears after `nros setup`) and cmake refuses a foreign cache.
    BD="$(nros_located_source_build_dir "$NROS_KIND_ZPICO_SPLIT_LOCK_CHECK" "$zp")"
    cmake -S "$zp" -B "$BD" -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTING=ON \
        -DBUILD_EXAMPLES=OFF -DCMAKE_C_FLAGS="-DZ_FEATURE_TX_SPLIT_LOCK=1" >/dev/null
    cmake --build "$BD" --parallel --target z_tx_split_lock_order_test >/dev/null
    rc=0
    out="$("$BD/tests/z_tx_split_lock_order_test" 2>&1)" || rc=$?
    printf '%s\n' "$out"
    if [ "$rc" -ne 0 ]; then
        echo "FAIL: z_tx_split_lock_order_test exited $rc" >&2
        exit 1
    fi
    # Matched in the shell, no pipeline: a match cannot be lost to SIGPIPE,
    # nor a tool error read as a miss.
    _nl=$'\n'
    case "$_nl$out$_nl" in
        *"${_nl}z_tx_split_lock_order_test: NOT RUN:"*) _ran=no ;;
        *"${_nl}all checks passed${_nl}"*) _ran=yes ;;
        *) _ran=no ;;
    esac
    if [ "$_ran" != yes ]; then
        echo "FAIL: the test did not run its cases (Z_FEATURE_TX_SPLIT_LOCK did not reach the compile?); NOT VERIFIED" >&2
        exit 1
    fi

# GitHub #7298 -- the zenoh-pico fork's own tests for nano-ros's patches, BUILT
# AND RUN with the features they exercise. Every test a patch adds or extends
# carries the ctest label `nano-ros` on the fork's patch line; this runs
# `ctest -L nano-ros` and fails on any failure, any skip (a test that cannot
# run returns 77, which ctest reports as skipped, never passed) and an empty
# set, then checks that every test source the patches touch is labelled.
# z_can_link_test needs a vcan0 interface, so it is its own unit below.
# Tier `compile`, not fast: it configures and builds zenoh-pico and nine test
# binaries (~14 s cold), compile work in the source-only lane. It runs as a
# named step of gate.yml's `check-fast-compile` (every event) and of
# `warm-cache`, and in `default:`, as `cpp-capability-layout` does.
[private]
[group('needs:submodules')]
[group('needs:cmake')]
[group('needs:cc')]
[metadata("topic", "rmw")]
[metadata("tier", "compile")]
[metadata("issue", "#7298")]
[metadata("guideline", "none", "the fork's own tests (#7298); no guideline states it")]
zenoh-pico-fork-tests:
    @bash scripts/check/check-zenoh-pico-fork-tests.sh

# GitHub #7298 -- the fork's CAN link test, which needs a `vcan0` SocketCAN
# interface; only root can create one, so no lane claims it.
[private]
[group('needs:submodules')]
[group('needs:cmake')]
[group('needs:cc')]
[group('needs:vcan')]
[metadata("topic", "rmw")]
[metadata("issue", "#7298")]
[metadata("guideline", "none", "the fork's own tests (#7298); no guideline states it")]
zenoh-pico-fork-can-test:
    @bash scripts/check/check-zenoh-pico-fork-tests.sh --can

[metadata("topic", "rmw")]
[metadata("guideline", "GL-0065")]
zenohd-flag-invocations:
    @python3 scripts/check-zenohd-flag-invocations.py

# issue 2344 — the three router launchers (zenohd.sh, nros-tests'
# zenohd_router.rs, `nros run`'s run_exec.rs) decide "is this ROS prefix
# sourced?" in three spellings no shared helper reaches. They must all test
# BOTH `<prefix>/lib` on LD_LIBRARY_PATH and AMENT_PREFIX_PATH naming the
# prefix (GitHub #6919): the ament half alone is issue 2344's image, the
# loader half alone starts a router that aborts on a missing AMENT_PREFIX_PATH.
# The shell twin's behaviour in each environment shape:
# tests/router-sourced-env-tests.sh.
[metadata("topic", "rmw")]
[metadata("issue", "docs-2344")]
[metadata("guideline", "GL-0118")]
router-sourced-twins:
    @python3 scripts/check-router-sourced-twins.py
    @bash tests/router-sourced-env-tests.sh

# Issue 2973 — "the router is still running" is `nros_router_alive_after`'s
# answer (present at the deadline AND a clean exit on SIGTERM), never
# `timeout`'s 124, which a router still dumping core also earns. Stand-ins for
# each verdict, plus the negative control that 124 passes the crashing one.
[metadata("topic", "rmw")]
[metadata("issue", "docs-2973")]
router-alive-probe:
    @bash tests/router-alive-probe-tests.sh

# GitHub #6916 -- a router started from the shell loads ITS OWN libzenohc:
# `nros_router_env_exec` puts `<prefix>/opt/zenoh_cpp_vendor/lib` first,
# whatever the caller inherited, like the test fixture's
# `paired_zenoh_library_dir`. A partial ROS environment (`<prefix>/lib` but not
# the vendor dir) used to skip `setup.bash` and die on `libzenohc.so: cannot
# open`. Stand-in router plus a negative control against main's function; the
# real router is checked with `ldd` where a ROS install has one. Starts no
# router on a port.
[metadata("topic", "rmw")]
[metadata("issue", "#6916")]
[metadata("guideline", "none", "a regression test for one launcher defect (#6916), not a general rule")]
router-zenohc-pairing:
    @bash tests/router-zenohc-pairing-tests.sh

# phase-519 W4 — the XRCE agent's sibling: no doc or example starts
# `MicroXRCEAgent <transport>` by hand; `just xrce agent <locator>` is the door.
[metadata("topic", "rmw")]
xrce-agent-invocations:
    @python3 scripts/check-xrce-agent-invocations.py

# phase-519 W4 — the agent door's locator -> argv translation, as a table.
[metadata("topic", "rmw")]
xrce-agent-door:
    @bash tests/xrce-agent-door-tests.sh

# Issue 0653 — the shell and Rust router resolvers must resolve the SAME router.
#
# `just <plat> zenohd` is shell and the test harness is Rust; neither can call
# the other, so `zenohd.sh` carried "the two must agree" as a comment and they
# drifted regardless — both searching only `/opt/ros` while `AMENT_PREFIX_PATH`
# is what a sourced ROS actually announces. On a ROS built from source, or this
# repo's own Arch/Fedora/NixOS distrobox route, that is not `/opt/ros`: you could
# source a working ROS and be told there is no router.
#
# The answer to two implementations is one TABLE
# (`scripts/dev/zenohd-resolution-cases.tsv`), answered here for the shell and by
# `zenohd_resolution_matches_the_shared_table` for the Rust — behaviour on both
# sides, not a diff of two languages.
[metadata("topic", "rmw")]
[metadata("issue", "docs-0653")]
zenohd-resolution-parity:
    @bash scripts/check-zenohd-resolution-parity.sh

# issue 0804 — `ZenohRouter::start*(...).expect(...)` turns "this host has no ROS
# router" into an anonymous test failure. `fixtures::or_unmet` is the one
# reading of `RouterUnavailable` (an `unmet!` naming the missing router; it was
# `or_skip` and a skip until issue 1758), and it keeps every other router error
# a plain failure.
# 31 sites went around it, which is why tier 2 reported 7 real failures on a
# host whose ROS lives in a distrobox. Source-only, fast line.
[metadata("topic", "rmw")]
[metadata("family", "rust-test-lint")]
[metadata("issue", "docs-0804")]
zenohd-router-skips:
    @python3 scripts/check-zenohd-router-skips.py

# GitHub #7143 — every router we start takes the shared router config
# (`router-overrides.txt`), so a new starter cannot come up without the drop
# deadline that keeps a zenoh-pico session delivering under load.
[metadata("topic", "rmw")]
[metadata("issue", "#7143")]
[metadata("guideline", "GL-0065")]
zenohd-router-overrides:
    @python3 scripts/check-zenohd-router-overrides.py

# phase-206 W3 — the zpico run-time config-key table vs zenoh-pico's config.h.
#
# `zp_config_insert(config, Z_CONFIG_<X>_KEY, value)` is zenoh-pico's PRIMARY
# configuration method and its only one — the pico client has no config-file
# format (JSON5/YAML belongs to `zenohd`). So the name -> key map in `zpico.c`
# is the entire configuration surface, and it was a HAND-WRITTEN closed list
# covering 10 of the 23 keys upstream defines, with the other 13 unreachable
# and an unknown name silently dropped. The list is derived from config.h now;
# this gate is what keeps it derived across an upstream bump.
#
# Skips rather than fails when the zenoh-pico submodule is absent: `check-fast`
# must stay green on a pristine detached worktree (issue 0650).
[private]
[group('needs:submodules')]
[metadata("topic", "rmw")]
[metadata("issue", "docs-0650")]
zpico-config-keys:
    #!/usr/bin/env bash
    set -euo pipefail
    # RFC-0103 D5 — located (store copy, local edit or checkout), never assumed
    # to be the checkout's submodule.
    if ! python3 scripts/lib/source_locate.py zenoh-pico include/zenoh-pico/config.h >/dev/null; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip zpico-config-keys \
            "zenoh-pico submodule not checked out (git submodule update --init packages/rmw/zenoh/zpico-sys/zenoh-pico)"
        exit 0
    fi
    python3 scripts/gen-zpico-config-keys.py --check

# phase-420 W9 / the mirror class issue 1068 fixed for micro-XRCE, one vendored
# tree over. zenoh-pico is compiled TWICE — by `nros-zpico-build` for the cargo
# lane and by `zephyr/cmake/nros_rmw_zenoh.cmake` for the west lane — and each
# lane held its own copy of the selection: the same nine directory globs,
# written out twice, with nothing checking they agreed.
#
# `packages/rmw/zenoh/zpico-sys/zenoh-sources.txt` is now the one list. Unlike
# the XRCE manifest it names DIRECTORIES, because zenoh-pico's selection is a
# RULE ("the whole core") on a rebased patch line, not a subset; the safety a
# file list would buy is bought instead by asserting every `.c` in the tree is
# covered by a record, left to the per-platform axis, or on a documented
# not-compiled list. Also asserts that neither lane names a vendored path (pure
# text, so it holds without the submodule) and that both answer exactly the
# manifest's condition tokens, both directions.
#
# And one check that is NOT about shape, because every other one is: PLATFORM-
# CONDITIONAL COMPILATION IS LEGITIMATE ONLY FOR THE PLATFORM TREES — a path
# under `src/system/<platform>/` must be in a conditional group, the core must
# be in an unconditional one. Moving a record between two legitimately-declared
# groups breaks no shape: `dir core … utils` → `dir zephyr_system … utils`
# leaves every count identical and drops nine `.c` from every non-Zephyr build,
# under the reader's "selected no sources" guard because 125 is not 0.
# Buildless, ~40 ms.
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-1068")]
zenoh-source-manifest:
    @python3 scripts/check-zenoh-source-manifest.py

# Phase-560 W9.d -- `[port.<platform>] links` in the zenoh descriptor is an
# authored list of the default-off links (`can`, `isotp`) whose platform arm
# the port compiles, and `nros configure` refuses an image dialling a link its
# row does not list. The arms are zenoh-pico's (`_z_open_<link>` under a
# `ZENOH_LINUX` / `ZENOH_ZEPHYR` guard), so this DERIVES the armed links per
# port from the sources and fails when a row disagrees in either direction.
# Buildless; NOT VERIFIED when zenoh-pico is not checked out. Self-tests.
[private]
[group('needs:submodules')]
[metadata("topic", "rmw")]
zenoh-port-links:
    @python3 scripts/check/check-zenoh-port-links.py

# Issue 1069 — the same mirror class as `xrce-source-manifest`, one fact over.
# `MICROCDR_VERSION_STR` compiled as "2.4.1" under CMake and "2.0.2" under
# cargo, for a tree that is 2.0.2; the client said 2.4.1 in BOTH lanes against a
# 3.0.1 checkout, disarming upstream's own `#if UXR_CLIENT_VERSION_MAJOR >= 4`
# tripwire by a major version. Both lanes now read `project(<name> VERSION …)`
# out of the vendored CMakeLists.
#
# It checks WIRING, not shape. The first version checked only "no literals, a
# derivation block exists, sdk-index agrees" and a review mutation walked through
# it: point micro-CDR's derivation at the CLIENT's tree and every shape check
# still passes while the configure emits `MICROCDR_VERSION_STR "3.0.1"` — 1069
# verbatim. So the invariant is stated per hop, both lanes (cmake: dir var →
# derivation site → prefix → configure_file; cargo: let root → generator arg →
# in-body derivation + template read), plus the client's expected micro-CDR and
# the authored `nros-sdk-index.toml` rows. Buildless, ~30 ms.
[private]
[group('needs:submodules')]
[metadata("topic", "rmw")]
[metadata("issue", "docs-1069")]
xrce-vendored-versions:
    @python3 scripts/check-xrce-vendored-versions.py

# phase-348 W4 — build order derived from package.xml `<depend>`, not from the
# order a SUBDIRS list happens to be written in. Every workspace CMakeLists
# carries "Node pkgs BEFORE entries so the entry codegen sees their metadata";
# the entry packages already state that as <exec_depend>. Covers the cycle and
# bad-subdir rejections and the cmake seam. Needs `just setup-cli`.
# phase-420 W9 — the sibling of `xrce-source-manifest`, one axis over: that one
# keeps the two XRCE lanes from re-growing a source list each, this one keeps
# them from re-growing a CONFIGURATION each. Every `@TOKEN@` in the two upstream
# `config.h.in` templates was written twice, and the six `CONFIG_NROS_XRCE_*`
# Kconfig options reached the Rust lane and NOT the CMake one (a `grep -c` of
# zero), so a stated MTU compiled in one lane and the default in the other.
#
# It checks WIRING, not just shape: Kconfig's per-option `Maps to <SYMBOL>.`
# line must name exactly the symbols `xrce-config.txt` binds that knob to, so a
# row whose columns are perfect and whose env name points at the wrong knob
# fails. Buildless, ~40 ms.
[private]
[metadata("topic", "rmw")]
xrce-config-manifest:
    @python3 scripts/check-xrce-config-manifest.py

# phase-420 W9 — EXACTLY ONE LANE COMPILES THE VENDORED ZENOH-PICO TREE PER
# PLATFORM. Measured 2026-09-05, because W9's zenoh bullet asked and the answer
# decided the work: can one Zephyr image hold zenoh-pico TUs from BOTH lanes?
# NO. Zephyr's zenoh port row (`[port.zephyr]` in the zenoh nros-rmw.toml since
# phase-349 W2b) says `compiled_by = "platform"` and `runner.rs` skips `build_zenoh_pico_unified` on it (issue
# 0534/0541 — the cargo lane cannot compile those TUs on Zephyr at all, they
# include a `version.h` only the west build generates). The one C TU cargo emits
# into a Zephyr image is the in-repo alias TU, which includes no vendored
# header. So the "duplicate compile" W9 names is a per-platform SPLIT, and
# "one build consumed by both" is not the shape the evidence supports.
#
# What it does support is this gate. The split rests on three statements that
# have to agree — a TOML field, a Rust guard, and which lane answers a manifest
# condition token — and a Zephyr C/C++ image links with
# `-Wl,--allow-multiple-definition`, so if both lanes ever did compile the tree
# the duplicate symbols would NOT stop the link: one lane's objects would
# silently win, with the two lanes' independently-resolved `Z_FEATURE_*`
# deciding flag-gated struct layouts inside it (issue 0135).
#
# The check that is not about shape, since `check-zenoh-source-manifest` covers
# shape: A PLATFORM TOKEN IS ANSWERED TRUE-CAPABLE BY EXACTLY ITS OWNER. That
# gate asserts both lanes answer the same token SET and says nothing about which
# WAY. `set(_zenoh_cond_zephyr FALSE)` keeps the set identical and drops
# `system/zephyr/network.c` from every Zephyr image (phase 160.C —
# `Transport(ConnectionFailed)` at session open); `"zephyr" => true` keeps it
# identical and compiles that Zephyr-only TU into every other platform. Both are
# reported here, as is a record whose group token names a DIFFERENT platform
# than its `system/<dir>/` path.
#
# And check (7), which found something on its first run: the tree is compiled
# THREE times, not two. `scripts/qemu/build-zenoh-pico.sh` has its own
# nine-directory loop, its own config header and its own slot defaults (issue
# 1096), so `check-zenoh-source-manifest`'s "neither lane names a vendored path"
# was true of the two lanes it knows and false of the repository. Every tracked
# file naming the vendored SOURCE root must now be a declared lane or carry a
# TRACKED ISSUE ID — a fourth copy fails while the third is visible debt.
#
# Checks 8 and 9 close a hole review found after the first version: SWAPPING the
# two groups' conditions (`zephyr_system zephyr` ⇄ `zephyr_isotp zephyr_isotp`)
# leaves every token declared, used, answered and counted as before — sibling
# green, checks 5 and 6 green, both tokens naming zephyr — while
# `system/zephyr/network.c` starts compiling only under ISO-TP, which is the
# phase-160.C ABI break on every non-ISO-TP Zephyr image. So: a group's NAME
# must agree with its CONDITION on platform and feature (the name is what a
# reader trusts, so `zephyr_system` gated on an ISO-TP feature is a lie in the
# file), and its MIRROR — a feature-gated group holds the TUs that IMPLEMENT
# that feature, which catches the records trading groups instead. Both rules are
# stated in words in `zenoh-sources.txt`'s header too.
# Buildless, ~1.1 s measured (check 7 reads every tracked build-ish file; the
# other eight are a handful of files and are instant).
[private]
[metadata("topic", "rmw")]
[metadata("issue", "docs-0135")]
zenoh-lane-ownership:
    @python3 scripts/check-zenoh-lane-ownership.py

# phase-420 W9 step 4 — the third XRCE mirror gate, one axis over. Its siblings
# ask WHICH FILES (`xrce-source-manifest`) and WITH WHAT VALUES
# (`xrce-config-manifest`); this one asks WHO COMPILES THEM.
#
# micro-XRCE-DDS-Client and micro-CDR were compiled twice from the same manifest
# rows — cc-rs for six target families on one side, `add_library(… STATIC …)` on
# the other — with each lane choosing its own flags. The CMake copy reached NO
# image (dispatch maps `xrce` to the cargo crate everywhere, the Zephyr hook is a
# no-op, nothing add_subdirectory()s the project), so `just check rmw-xrce` was
# validating objects no image contains. That project now LINKS the cargo lane's
# archive, and this asserts the arrangement holds: each lane declares the trees
# it compiles and USES that declaration as its filter, the shipping lane declares
# all of them, the CMake lane declares no vendored one and cannot even name their
# source roots, and the pointer file the two exchange has one statement of its
# name and keys on each side. Direction is checked, not just the count: swapping
# the two declarations leaves every tree compiled exactly once and ships an
# archive with no XRCE in it. Buildless, ~0.05 s.
[metadata("topic", "rmw")]
xrce-one-vendored-compile:
    @python3 scripts/check-xrce-one-vendored-compile.py

# RFC-0071 § Verification, written at last (issue 1219): `packages/core/**`,
# `packages/api/nros{,-c,-cpp}/**` and `cmake/NanoRosRmwDispatch.cmake` name no
# backend outside prose/comments. The RFC said the design is "falsifiable by
# grep, which is how it should be gated", and then the gate was not written —
# so while its other waves landed the closed backend lists grew from three to
# five, two of them in neither Rust nor a manifest, which is why this reads
# every language in the reach rather than Cargo files (the retired
# `check-decoupling.sh` read two manifests and could not have caught them).
#
# The calibration is what killed the first attempt (1219 measured 93 files, 39
# on the build surface, ~40 % noise): names come from
# `check-entry-rmw-vocabulary.cmake_known()` and match as token PARTS but never
# inside another word; comments, PROSE strings (a literal with whitespace) and
# TEST code (`tests/`, `#[cfg(test)]` items) are not code. Debt is a per-file
# ratchet whose every row names an OPEN issue and may only fall; an exemption
# is per `(path, name)` and fails if it matches nothing.
#
# Buildless (`git ls-files` + a read), ~0.4 s, self-test on the normal path.
[metadata("topic", "rmw")]
[metadata("issue", "docs-1219")]
rmw-agnostic:
    @python3 scripts/check-rmw-agnostic.py

# Issue 2419 — the uORB backend and its PX4 push-wake glue compile the way PX4
# compiles a NuttX module. Issue 2403's fix reached main with three files that
# did not: `<atomic>` does not exist under PX4's `-nostdinc++`, and
# `-Wcast-align -Werror` refused the glue's slot cast. `check rmw-uorb` is a host
# build of the mock-ABI half and nothing merge-gating compiled the glue at all.
#
# PX4's options and headers come from a COMMITTED snapshot generated from the
# PINNED PX4 (`packages/testing/nros-px4-nuttx-compile/`,
# `scripts/gen-px4-nuttx-compile-snapshot.py`); the gate holds it to the pin and
# to its hashes, compiles every TU `nros_px4_add_module(BACKENDS uorb)` does, and
# runs its negative controls (`<atomic>` missing, the old cast refused) first.
# ~0.3 s with the cross compiler, which is its one capability.
[group('needs:arm-gcc-any')]
[group('needs:cmake')]
[metadata("topic", "rmw")]
[metadata("issue", "docs-2419")]
px4-uorb-nuttx-compile:
    @python3 scripts/check/check-px4-uorb-nuttx-compile.py

# Issue 3159 — every `uart_fifo_fill(` in the zenoh-pico source nano-ros builds
# takes its length from `_z_serial_fill_len(...)`, capped at
# `_Z_ZEPHYR_SERIAL_FIFO_FILL_MAX` (<= 255). Zephyr 3.7's `uart_stm32` counts a
# fill in a `uint8_t` and loops while TXE stays set with interrupts locked, so
# a longer chunk never returns where TXE re-asserts at once (Renode's USART):
# the Nucleo twin locked up in the TX ISR on a 367-byte frame. Scans all of
# `src/`, fails on a tree with no call at all, and records NOT VERIFIED where
# the source is not provisioned. `needs:submodules`: a submodule-free clone
# (pristine-checkout) has no zenoh-pico source, so the gate's lane must
# provide it. Buildless; self-tests.
[private]
[group('needs:submodules')]
[metadata("topic", "zephyr")]
[metadata("issue", "#5797")]
[metadata("guideline", "none", "issue 3159's regression guard for one driver defect; no guideline states it")]
zephyr-uart-fill-cap:
    @python3 scripts/check/check-zephyr-uart-fill-cap.py
