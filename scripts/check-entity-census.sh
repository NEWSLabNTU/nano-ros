#!/usr/bin/env bash
# phase-463 W4 (issue 1419) -- the census RUNS, and it goes stale BY CONTENT.
#
# The four moves the phase doc names, in order, over one fixture workspace:
#
#   1. STALE SOURCE  a component gains a subscription; the configure's
#                    `--require-fresh` check refuses, naming the tree that
#                    changed and the digest it expected.
#   2. RE-RUN        take a census of the code as it is now. The freshness
#                    refusal is gone and the COMPARISON refuses instead, with
#                    `missing-in-contract`: the code creates an endpoint the
#                    contract does not declare. That is the safety island's
#                    E3a, one build before `ExecutorFull` on a board with no
#                    wired console.
#   3. ADD ROW       declare it. The check passes.
#   4. TOUCH ONLY    rewrite a source file with identical bytes. NOTHING is
#                    stale.
#  4c. CAPABILITIES  drop the `node_interfaces = "none"` opt-out and declare
#                    `param_services` in `system.toml`: STALE, because
#                    the axes decide what the census binary is built with
#                    (issue 1680); restore them and it is fresh with no re-run.
#
# Move 4 is the point of the whole wave and the reason staleness is
# content-addressed rather than mtime-keyed. A `git pull`, a rebase or a
# `git stash pop` rewrites tracked files without changing them; an mtime-keyed
# census would read STALE for the whole tree afterwards, and a gate that cries
# stale on every rebase is a gate people turn off. The asymmetry that has to
# hold is: touching a file is not a change, ADDING AN ENTITY is.
#
# WHY A FIXTURE AND NOT AN IMAGE. The census producer is the entry's own native
# binary (phase-463 W2), and building one needs a workspace, a toolchain and
# minutes. What this gate is about is not the producer -- W2's own tests cover
# the ABI -- it is the FRESHNESS RULE and the POLICY, both of which are
# properties of the recorded provenance and the sources beside it. So the
# fixture's "entry binary" is a script that reports what its component source
# declares, which is exactly the relation a real entry has to its code, and the
# four moves are then the real verb, the real provenance walk and the real
# check.
#
# Usage: check-entity-census.sh
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root" || exit 2

# phase-457 W3 — the recorder's schema version, READ rather than restated.
#
# The stub probe below emits a census document, and the freshness check compares
# its `version` against `RECORDER_SCHEMA_VERSION`. A literal here goes stale the
# next time the recorder gains a field: v2 -> v3 turned this gate red for a
# reason that was about the fixture rather than about the census. Same SSoT and
# the same grep as `the_recorder_schema_version_matches_the_recorder` one layer
# over, and a version this cannot read is fatal — a fixture that claimed the
# wrong schema would assert the opposite of what it exists to assert.
recorder_schema="$(sed -n \
    's/^pub const SOURCE_METADATA_SCHEMA_VERSION: u32 = \([0-9]*\);/\1/p' \
    packages/core/nros-metadata/src/node_metadata.rs)"
if [ -z "$recorder_schema" ]; then
    echo "check-entity-census: cannot read SOURCE_METADATA_SCHEMA_VERSION out of" \
        "packages/core/nros-metadata/src/node_metadata.rs" >&2
    exit 2
fi
# EXPORTED, because the stub probe below is written by a QUOTED heredoc (so the
# name survives verbatim into it) and expands it in its own environment when the
# census run spawns it. Substituting at write time instead would make the stub's
# source lie about where the number came from.
export recorder_schema

# issue 0726 / issue 1077. Every assertion below is a `grep`, and a gate is the
# one place where "the tool did not run" must never be read as "the thing is
# not there": `grep` exits 1 for a non-match and >=2 for an error, and under a
# 32-way gate fan-out on a loaded host a grep that fails to fork would make
# this script report a confident, specific, false claim about the fixture.
# `nros_grep_q` exits 2 instead of returning a finding, and takes a
# HERE-STRING rather than a pipe so an early-exiting matcher cannot kill the
# writer and have SIGPIPE read as a miss.
# shellcheck source=scripts/lib/grep-q.sh
. "$repo_root/scripts/lib/grep-q.sh"
# shellcheck source=scripts/build/cargo.sh
. "$repo_root/scripts/build/cargo.sh"   # nros_cli_bin (issue 1850)

fail() { echo "check-entity-census: FAIL -- $*" >&2; exit 1; }

# ---------------------------------------------------------------------------
# The CLI
# ---------------------------------------------------------------------------
# Resolution order, then a VERIFICATION. An `nros` on PATH may predate this
# wave, and a gate that runs a museum binary reports on a tree nobody has.
# `--require-fresh` is the flag this wave adds, so its presence IS the test.
# Sets `$nros`, rather than echoing it. An `exit` inside a command
# substitution ends only the SUBSHELL, so `nros="$(nros_bin)"` would swallow
# `nros_grep_q`'s fatal path and leave the caller with an empty string -- the
# gate would then SKIP on a tool failure, reporting nothing where it meant to
# report a refusal. The helper's own header says this; it is repeated here
# because the wrong spelling is the natural one.
nros=""
# `$NROS_CLI` is asked of `nros_cli_bin`, never read raw: the resolver
# re-roots an inherited value naming ANOTHER checkout (issue 1928).
resolve_nros() {
    local c help
    for c in \
        "$(if [ -n "${NROS_CLI:-}" ]; then nros_cli_bin 2>/dev/null; fi || true)" \
        "${CARGO_TARGET_DIR:-}/release/nros" \
        "${CARGO_TARGET_DIR:-}/debug/nros" \
        "$(nros_cli_bin --checkout-only 2>/dev/null || true)" \
        "$repo_root/packages/cli/target/debug/nros" \
        "$(nros_cli_bin 2>/dev/null || true)"
    do
        [ -n "$c" ] && [ -x "$c" ] || continue
        # A CLI that predates this wave has no such subcommand and exits
        # non-zero; that is a candidate rejected, not a tool failure.
        help="$("$c" dev image entity-census check --help 2>&1)" || continue
        # Issue 1419 -- and the `path` verb, which is how both sides of the
        # census name one file; a CLI without it keys the census by entry.
        "$c" dev image entity-census path --help >/dev/null 2>&1 || continue
        if nros_grep_q -- '--require-fresh' <<<"$help"; then
            nros="$c"
            return 0
        fi
    done
    return 1
}

# No CLI, no gate -- RECORDED, never silent. This lane is documented to run
# green on a pristine detached worktree with no CLI and no sources, and a gate
# that built one to satisfy itself would put a multi-minute compile on the
# per-push line. Same contract `check-cli-tests` and `check-cli-fresh` keep,
# through the same ledger, so `just check` says what did not run instead of
# printing a success line that covers it.
if ! resolve_nros; then
    # shellcheck source=scripts/build/check-skip.sh
    source "$repo_root/scripts/build/check-skip.sh"
    nros_check_skip entity-census \
        "no in-tree nros CLI carrying \`--require-fresh\` (just setup-cli)"
    exit 0
fi
echo "check-entity-census: nros = $nros"

# ---------------------------------------------------------------------------
# The fixture workspace
# ---------------------------------------------------------------------------
ws="$(mktemp -d "${TMPDIR:-/tmp}/nros-entity-census.XXXXXX")" || exit 2
trap 'rm -rf "$ws"' EXIT

node_pkg="$ws/src/census_fixture_node"
bringup="$ws/src/census_fixture_bringup"
mkdir -p "$node_pkg/src" "$bringup/launch" "$bringup/config" "$ws/build/nros/census"

cat > "$node_pkg/package.xml" <<'XML'
<?xml version="1.0"?>
<package format="3">
  <name>census_fixture_node</name>
  <version>0.0.0</version>
  <description>phase-463 W4 fixture: one component whose source states what it creates.</description>
  <maintainer email="dev@example.invalid">dev</maintainer>
  <license>Apache-2.0</license>
</package>
XML

# THE CODE. One `SUB:` line per subscription the component creates. The fixture
# entry below reads exactly this, which is the relation a real entry has to its
# components: the entry creates what the code says, and the census records what
# the entry created.
cat > "$node_pkg/src/node.cpp" <<'CPP'
// SUB: /sensing/velocity autoware_vehicle_msgs/msg/VelocityReport
CPP

cat > "$bringup/package.xml" <<'XML'
<?xml version="1.0"?>
<package format="3">
  <name>census_fixture_bringup</name>
  <version>0.0.0</version>
  <description>phase-463 W4 fixture bringup.</description>
  <maintainer email="dev@example.invalid">dev</maintainer>
  <license>Apache-2.0</license>
</package>
XML

# `refuse` on both keys, because this gate is asserting that the refusal
# HAPPENS. It is also the shipped default since issue 1419; move 5 checks the
# default and the `warn` opt-out separately so both arms are exercised.
# `node_interfaces = "none"`: the census is taken WITHOUT the stock
# parameter services every image gets by default, so move 4c has an axis
# to turn on.
cat > "$bringup/system.toml" <<'TOML'
[system]
name = "census_fixture"
rmw = "zenoh"
domain_id = 0
node_interfaces = "none"

[census]
on_missing = "refuse"
on_stale = "refuse"
TOML

# `<bringup>/config/<model>.yaml`, which is one of the two layouts
# `model_gate::infer_bringup_dir` recognises; the contract path the model
# records resolves against the bringup root from there.
model="$bringup/config/system_model.yaml"
contract="$bringup/launch/fixture.contract.yaml"

cat > "$contract" <<'YAML'
version: 1

nodes:
  fixture_node:
    sub:
      velocity: { min_rate: 10Hz, qos: { depth: 1 } }

topics:
  /sensing/velocity:
    type: autoware_vehicle_msgs/msg/VelocityReport
    external: pub
    sub: [fixture_node/velocity]
    rate: 10Hz
YAML

# The resolved model, written the way `nros configure` writes one: it records the
# contract sidecar it folded in, with that file's hash. Two things ride on
# that. The phase-460 W1 model gate re-hashes it at every door, so the model
# has to be RE-STAMPED whenever the contract changes -- which is what a sync
# does and what `stamp_model` below stands for. And the check discovers the
# contract through it, which is how a cross configure names a contract without
# re-deriving `<stem>.contract.yaml` in cmake.
#
# No resolver pin: this model came from no resolve, and an invented pin would
# be a false statement in the one field phase-460 W1 exists to believe.
stamp_model() {
    local sha
    sha="$(sha256sum "$contract" | cut -d" " -f1)"
    cat > "$model" <<YAML
meta:
  version: 1
  inputs:
    - path: launch/fixture.contract.yaml
      sha256: $sha
structure:
  nodes:
    /fixture_node:
      scope: census_fixture_bringup/fixture.launch.xml
      pkg: census_fixture_node
      exec: fixture_node
  topics:
    /sensing/velocity:
      type: autoware_vehicle_msgs/msg/VelocityReport
      sub: [/fixture_node]
YAML
}

# THE ENTRY. Reports what the component source declares, into $NROS_CENSUS_OUT,
# in the recorder's schema-2 shape. This is the fixture's only invention.
cat > "$ws/fixture_entry" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
src="$(dirname "$0")/src/census_fixture_node/src/node.cpp"
subs=""
while read -r _ _ topic type; do
    [ -n "${topic:-}" ] || continue
    pkg="${type%%/*}"
    leaf="${type#*/}"
    [ -z "$subs" ] || subs="$subs,"
    subs="$subs{\"id\":\"$topic\",\"unresolved_topic\":{\"value\":\"$topic\",\"kind\":\"absolute\"},\"interface\":{\"package\":\"$pkg\",\"name\":\"$leaf\",\"kind\":\"message\"},\"qos\":{\"reliability\":\"reliable\",\"durability\":\"volatile\",\"history\":\"keep_last\",\"depth\":1,\"liveliness\":\"system_default\"}}"
done < <(grep '^// SUB:' "$src")
cat > "$NROS_CENSUS_OUT" <<JSON
{
  "version": $recorder_schema,
  "nodes": [
    {
      "id": "fixture_node",
      "unresolved_name": { "value": "fixture_node", "kind": "relative" },
      "namespace": null,
      "publishers": [],
      "subscribers": [$subs],
      "services": [],
      "service_clients": [],
      "actions": [],
      "action_clients": [],
      "timers": []
    }
  ],
  "parameters": []
}
JSON
# Issue 1419 -- a setup that failed AFTER the recorder wrote (exit 250): code
# that boots at no sizing, e.g. a component whose constructor fails.
if [ -n "${FIXTURE_SETUP_FAILS:-}" ]; then
    exit 250
fi
SH
chmod +x "$ws/fixture_entry"

# Issue 1419 -- the census of a MODEL, wherever the CLI says that is. Neither
# side below names it: `run --model` writes there and `check --model` reads
# there, and the two are DIFFERENT entries (`fixture_entry` takes the census,
# `rtos_entry` asks for it), which is the real road -- a native entry produces,
# a cross configure consumes. phase-463 W4 keyed both by entry and build dir,
# and this gate named the path on both sides itself, so it could not see that
# the two never met on a real workspace.
census="$("$nros" dev image entity-census path --model "$model")" ||
    fail "\`nros dev image entity-census path --model\` failed"
case "$census" in
    "$bringup/config/system_model.census.json") ;;
    *) fail "the census of \`$model\` is not beside it: \`$census\`" ;;
esac
stamp_model

take_census() {
    ( cd "$ws" && "$nros" dev image entity-census run \
        --entry fixture_entry \
        --workspace "$ws" \
        --binary "$ws/fixture_entry" \
        --model "$model" ) > "$ws/run.log" 2>&1
}

check() {
    ( cd "$ws" && "$nros" dev image entity-census check \
        --model "$model" \
        --system-toml "$bringup/system.toml" \
        --workspace "$ws" \
        --entry rtos_entry \
        --strict \
        "$@" ) > "$ws/check.log" 2>&1
}

# The positive assertion. Branching on the STATUS rather than on truthiness,
# because a grep that did not run must stop the gate instead of manufacturing
# a finding -- `nros_grep_q` exits 2 before either arm is reached.
want() {
    nros_grep_q -- "$1" "$ws/check.log"
    case $? in
        0) ;;
        *) fail "$2 -- expected \"$1\" in:
$(cat "$ws/check.log")" ;;
    esac
}

# The negative assertion, and the reason it is a function rather than
# `grep -q ... && fail`: the same status split, read the other way round.
want_not() {
    nros_grep_q -- "$1" "$ws/check.log"
    case $? in
        1) ;;
        *) fail "$2 -- did not expect \"$1\" in:
$(cat "$ws/check.log")" ;;
    esac
}

# ---------------------------------------------------------------------------
# Move 0 -- no census at all. `[census] on_missing = "refuse"`.
# ---------------------------------------------------------------------------
if check --require-fresh; then
    fail "move 0: a configure with NO census and on_missing=refuse must refuse"
fi
want "census missing" "move 0"
# Issue 1419 -- the remedy is ONE pasteable command naming the image asking
# (`rtos_entry` -> `rtos`, under the model's bringup); `take` finds the native
# sibling itself. Issue 2394: that command is the user-tier
# `nros configure --census`, which runs the same take.
want "nros configure --census census_fixture_bringup:rtos" "move 0 names the remedy"
echo "check-entity-census: move 0 ok -- no census refuses, and names the producer"

# ---------------------------------------------------------------------------
# Move 1 -- a census of the code as it is, then a SOURCE CHANGE.
# ---------------------------------------------------------------------------
take_census || fail "move 1: the census run failed:
$(cat "$ws/run.log")"
check --require-fresh || fail "move 1: a census just taken must be fresh:
$(cat "$ws/check.log")"

# The component gains a subscription. Nothing else moves: not the contract, not
# the model, not the entry.
cat >> "$node_pkg/src/node.cpp" <<'CPP'
// SUB: /system/operation_mode tier4_system_msgs/msg/OperationModeAvailability
CPP

if check --require-fresh; then
    fail "move 1: a census taken before the source changed must not pass --require-fresh"
fi
want "census stale" "move 1"
want "src/census_fixture_node" "move 1 names the tree that changed"
want "fnv1a64:" "move 1 names the digest it expected"
# The CONTRACT is not consulted while the census cannot be believed: a
# comparison against a museum census says something true about two documents
# and nothing about the code.
want_not "missing-in-contract" "move 1: a stale census must not be compared"
echo "check-entity-census: move 1 ok -- an edited source makes the census stale"

# ---------------------------------------------------------------------------
# Move 2 -- re-run the census. Fresh again, and now the COMPARISON refuses.
# ---------------------------------------------------------------------------
take_census || fail "move 2: the census re-run failed:
$(cat "$ws/run.log")"
if check --require-fresh; then
    fail "move 2: the code creates an endpoint the contract does not declare"
fi
want_not "census stale" "move 2: a census just taken is not stale"
want "missing-in-contract" "move 2"
want "/system/operation_mode" "move 2 names the endpoint"
want "not waivable" "move 2: the UNDER direction has no waiver"
echo "check-entity-census: move 2 ok -- fresh census, missing-in-contract refusal"

# ---------------------------------------------------------------------------
# Move 3 -- declare the row. The configure passes.
# ---------------------------------------------------------------------------
cat > "$contract" <<'YAML'
version: 1

nodes:
  fixture_node:
    sub:
      velocity: { min_rate: 10Hz, qos: { depth: 1 } }
      operation_mode: { min_rate: 10Hz, qos: { depth: 1 } }

topics:
  /sensing/velocity:
    type: autoware_vehicle_msgs/msg/VelocityReport
    external: pub
    sub: [fixture_node/velocity]
    rate: 10Hz
  /system/operation_mode:
    type: tier4_system_msgs/msg/OperationModeAvailability
    external: pub
    sub: [fixture_node/operation_mode]
    rate: 10Hz
YAML

# A contract edit is a MODEL input change: `nros configure` re-resolves and
# re-stamps, and the phase-460 W1 gate refuses the model until it does. The
# census is NOT re-run -- the code did not change, and the phase doc's
# acceptance says this move configures.
stamp_model

check --require-fresh || fail "move 3: the contract now states the code:
$(cat "$ws/check.log")"
want "2 confirmed, 0 error" "move 3"
echo "check-entity-census: move 3 ok -- the declared row configures"

# ---------------------------------------------------------------------------
# Move 4 -- TOUCH ONLY. The point of the wave.
# ---------------------------------------------------------------------------
# Identical bytes, new mtime: what a rebase does to a whole tree. `touch(1)`
# alone would be the weaker test on a filesystem with coarse timestamps, so the
# file is REWRITTEN with the same content and then touched into the future.
body="$(cat "$node_pkg/src/node.cpp")"
printf '%s\n' "$body" > "$node_pkg/src/node.cpp"
touch -d '+1 hour' "$node_pkg/src/node.cpp" 2>/dev/null || touch "$node_pkg/src/node.cpp"
touch "$node_pkg/package.xml" "$bringup/launch/fixture.contract.yaml"

check --require-fresh || fail "move 4: TOUCHING a source is not a change, and a
census that goes stale on a rebase is a gate people turn off:
$(cat "$ws/check.log")"
want "2 confirmed, 0 error" "move 4"
echo "check-entity-census: move 4 ok -- a touch leaves the census fresh"

# ---------------------------------------------------------------------------
# Move 4b -- the census RUN stops early (issue 1419): code that boots at no
# sizing (the census executor is NOT sized from the contract it checks, so a
# contract one entity short is a named row, not this). Every row the run DID record agrees with
# the contract, and the check must still refuse: nothing after the failure was
# observed. Before 1419 the run discarded its census, the configure read
# "census missing", and the landing `warn` let the image build.
# ---------------------------------------------------------------------------
if FIXTURE_SETUP_FAILS=1 take_census; then
    fail "move 4b: a census run whose setup failed must not report success:
$(cat "$ws/run.log")"
fi
nros_grep_q -- "INCOMPLETE" "$ws/run.log"
case $? in
    0) ;;
    *) fail "move 4b: the run must say its census is incomplete:
$(cat "$ws/run.log")" ;;
esac
[ -f "$census" ] || fail "move 4b: an incomplete census must still be WRITTEN"
if check --require-fresh; then
    fail "move 4b: a check against an incomplete census must refuse"
fi
want "2 confirmed, 0 error" "move 4b: the rows it recorded still compare"
want "census INCOMPLETE" "move 4b"
take_census || fail "move 4b: the census re-run failed:
$(cat "$ws/run.log")"
check --require-fresh || fail "move 4b: a complete census configures again:
$(cat "$ws/check.log")"
echo "check-entity-census: move 4b ok -- an incomplete census is written and refused"

# ---------------------------------------------------------------------------
# Move 4c -- the CAPABILITY AXES are a build input (issue 1680). Turning on
# `param_services` changes what the census binary is built with -- it
# registers the parameter service family, which the recorder records and
# `census_callback_slots` counts -- so a census taken before the edit no longer
# describes the image. Before 1680 nothing recorded the axes, and a census
# taken without `param_services` read FRESH afterwards because the binary its
# `binary` digest names had not been rebuilt yet. Only the axes are digested:
# restoring the file's axes makes the same census fresh again, with no re-run,
# and move 5 rewrites the `[census]` policy in the same file and must stay
# fresh.
# ---------------------------------------------------------------------------
system_before="$(cat "$bringup/system.toml")"
cat > "$bringup/system.toml" <<'TOML'
[system]
name = "census_fixture"
rmw = "zenoh"
domain_id = 0
features = ["param_services"]

[census]
on_missing = "refuse"
on_stale = "refuse"
TOML
if check --require-fresh; then
    fail "move 4c: a census taken without param_services must be stale once it is declared:
$(cat "$ws/check.log")"
fi
want "census stale" "move 4c"
want "capabilities:param_services" "move 4c names the axis that moved"
want_not "missing-in-contract" "move 4c: a stale census must not be compared"
printf '%s\n' "$system_before" > "$bringup/system.toml"
check --require-fresh || fail "move 4c: the axes are back, so the census is fresh again:
$(cat "$ws/check.log")"
echo "check-entity-census: move 4c ok -- a capability edit stales the census, and reverting it does not need a re-run"

# ---------------------------------------------------------------------------
# Move 5 -- the OTHER policy arm. `warn` says the same thing and continues.
# ---------------------------------------------------------------------------
# Both arms matter. Issue 1419 made `refuse` the DEFAULT, so a bringup that
# says nothing must refuse -- and `warn` is the explicit opt-out, which must
# still say the same thing loudly and continue, since a `warn` that went silent
# would ship the defect issue 1419 is about with a gate's name on it.
cat > "$bringup/system.toml" <<'TOML'
[system]
name = "census_fixture"
rmw = "zenoh"
domain_id = 0
TOML
rm -f "$census"
if check --require-fresh; then
    fail "move 5: a bringup that sets no [census] policy must refuse (the default is refuse):
$(cat "$ws/check.log")"
fi
want "census missing" "move 5: the default refuses"
cat > "$bringup/system.toml" <<'TOML'
[system]
name = "census_fixture"
rmw = "zenoh"
domain_id = 0

[census]
on_missing = "warn"
TOML
check --require-fresh || fail "move 5: on_missing = \"warn\" is the opt-out and continues:
$(cat "$ws/check.log")"
want "WARNING" "move 5 is not silent"
want "on_missing" "move 5 names the key that decided"
# And says WHY it matters and how to make it a refusal, which is what the
# configure raises as a CMake WARNING rather than a status line.
want "NOTHING has compared" "move 5 says the pools are unchecked"
want "the default is \`refuse\`" "move 5 names how to refuse"
echo "check-entity-census: move 5 ok -- the default refuses; the warn opt-out warns and continues"

# ---------------------------------------------------------------------------
# Move 6 -- NO CONTRACT (issue 1419). A model that folds in no
# `*.contract.yaml` has no contract-derived pool, so there is nothing for a
# census to reconcile, and the check says so and passes -- under `refuse`,
# with no census AND with one. Measured on `examples/workspaces/c` before:
# its threadx configure warned "census missing", and FAILED the moment a
# census was taken (`no --contract, and the model names no *.contract.yaml`),
# so producing the evidence broke the build.
# ---------------------------------------------------------------------------
cat > "$bringup/system.toml" <<'TOML'
[system]
name = "census_fixture"
rmw = "zenoh"
domain_id = 0

[census]
on_missing = "refuse"
on_stale = "refuse"
TOML
cp "$contract" "$ws/contract.keep"
rm -f "$contract"
cat > "$model" <<'YAML'
meta:
  version: 1
  inputs: []
structure:
  nodes:
    /fixture_node:
      scope: census_fixture_bringup/fixture.launch.xml
      pkg: census_fixture_node
      exec: fixture_node
YAML
rm -f "$census"
check --require-fresh || fail "move 6: a model with no contract has nothing to reconcile, so
even \`refuse\` with no census must pass:
$(cat "$ws/check.log")"
want "no contract" "move 6 says why it passed"
want_not "census missing" "move 6: no census is asked for where none could be compared"
take_census || fail "move 6: the census run failed:
$(cat "$ws/run.log")"
check --require-fresh || fail "move 6: taking a census of a contract-less model must not
break its configure:
$(cat "$ws/check.log")"
want "no contract" "move 6, with a census"
mv "$ws/contract.keep" "$contract"
stamp_model
rm -f "$census"
echo "check-entity-census: move 6 ok -- no contract, nothing to reconcile, with or without a census"

# ---------------------------------------------------------------------------
# The NEGATIVE CONTROL, on the normal path (phase-395)
# ---------------------------------------------------------------------------
# A gate that cannot go red is a comment. Two controls, both about THIS gate:
# its assertion helper must be able to say no, and the refusals above must be
# coming from `--require-fresh` rather than from something else that happens to
# fail at the same time.
self_test() {
    # The refusing policy again -- move 5 left the landing default in place.
    cat > "$bringup/system.toml" <<'TOML'
[system]
name = "census_fixture"
rmw = "zenoh"
domain_id = 0

[census]
on_missing = "refuse"
on_stale = "refuse"
TOML

    printf 'census check: 2 confirmed, 0 error(s)\n' > "$ws/check.log"
    want "2 confirmed" "self-test: a line that IS there"
    if ( want "a line no check has ever printed" "self-test" ) 2>/dev/null; then
        fail "self-test: \`want\` accepted an absent string, so every assertion above
asserts nothing and this gate is a comment"
    fi

    # A census that is BOTH stale and in disagreement with the contract, so
    # the two refusals below can be told apart. One undeclared subscription is
    # recorded IN the census; a second is added to the source afterwards, which
    # is what makes the census stale.
    printf '// SUB: /selftest/recorded std_msgs/msg/Empty\n' >> "$node_pkg/src/node.cpp"
    take_census || fail "self-test: the census run failed:
$(cat "$ws/run.log")"
    printf '// SUB: /selftest/unrecorded std_msgs/msg/Empty\n' >> "$node_pkg/src/node.cpp"

    if check --require-fresh; then
        fail "self-test: an edited source must be stale"
    fi
    want "census stale" "self-test: with the flag, staleness refuses"

    # Same census, same edited source, WITHOUT the flag: the comparison runs
    # and refuses on its own terms. If this said `census stale` too, the flag
    # would not be what gates freshness and move 1 would be measuring
    # something else.
    if check; then
        fail "self-test: the code still creates an endpoint the contract does not declare"
    fi
    want_not "census stale" \
        "self-test: freshness refused without --require-fresh, so the flag gates nothing"
    want "missing-in-contract" "self-test: the comparison still runs"
    echo "check-entity-census: self-test ok -- the assertions can fail, and the flag is what gates freshness"
}

self_test

echo "check-entity-census: PASS -- 9 moves (missing, fresh, stale, re-run, add-row, touch-only, incomplete, capabilities, no-contract) + self-test, producer and consumer naming the census only by its model"
