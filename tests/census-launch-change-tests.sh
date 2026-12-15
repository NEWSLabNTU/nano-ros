#!/usr/bin/env bash
# tests/census-launch-change-tests.sh -- GitHub #6805.
#
# A census says what the nodes of a launch create. Adding a node to the launch
# must make it out of date, and asking for a new one must take one:
#
#   1. a census of three nodes records three;
#   2. the launch gains a fourth: `nros configure --census` takes the census
#      again, and it records the fourth;
#   3. asked again with nothing changed, it keeps that census;
#   4. a contract edit alone keeps it too, and a census from a CLI that
#      recorded no launch nodes is taken again;
#   5. a node the image launches and a current census never ran refuses the
#      image's check, naming the node; `[census] on_missing = "warn"` in
#      system.toml lets it pass, with the same words.
#
# It runs on a copy of examples/workspaces/derived-sched-tasks-cpp, whose
# contract covers every node. The census is of the host image, so no board
# toolchain is needed.
#
# Usage: ./tests/census-launch-change-tests.sh
# Exit:  0 all steps held; 1 otherwise.

set -uo pipefail

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
fail() {
    printf 'census-launch-change: FAIL -- %s\n' "$*" >&2
    exit 1
}

# shellcheck source=scripts/build/cargo.sh
source "$PROJECT_ROOT/scripts/build/cargo.sh"
# This checkout's CLI and cmake package, whatever the caller's PATH names.
NROS_BIN="$(nros_cli_bin --checkout-only)" || NROS_BIN=""
[ -n "$NROS_BIN" ] || fail "this checkout's nros CLI is not built (just setup-cli)"
export PATH="$(dirname "$NROS_BIN"):$PATH"
export nano_ros_ROOT="$PROJECT_ROOT"
export NROS_REPO_DIR="$PROJECT_ROOT"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/nros-census-launch.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT
WS="$TMP/ws"
mkdir -p "$WS"
cp -r "$PROJECT_ROOT/examples/workspaces/derived-sched-tasks-cpp/src" "$WS/src"
cd "$WS" || fail "no workspace at $WS"
BRINGUP="$WS/src/demo_bringup"
LAUNCH="$BRINGUP/launch/system.launch.xml"
CONTRACT="$BRINGUP/launch/system.contract.yaml"
CENSUS="$WS/build/nros/models/demo_bringup/system_model.census.json"
# A cross image, the one a census is checked for. Nothing here builds it.
printf '\n[image.freertos]\nboard = "mps2-an385-freertos"\n' >>"$BRINGUP/system.toml"
cp "$LAUNCH" "$TMP/launch"
cp "$CONTRACT" "$TMP/contract"

# take <step> -- the command a person runs; the census it leaves is NODES.
take() {
    local log="$TMP/$1.log"
    nros configure --census demo_bringup:freertos >"$log" 2>&1 || {
        tail -30 "$log" >&2
        fail "$1: configure --census failed"
    }
    [ -f "$CENSUS" ] || fail "$1: no census at $CENSUS"
    NODES="$(python3 -c '
import json, sys
print(" ".join(sorted(n["id"].strip("/") for n in json.load(open(sys.argv[1]))["census"]["nodes"])))
' "$CENSUS")" || fail "$1: the census does not read"
    STAMP="$(stat -c '%Y.%i' "$CENSUS")"
    printf '%s: %s\n' "$1" "$NODES"
}

THREE="mrm_comfortable_stop_operator mrm_emergency_stop_operator stop_mode_operator"
FOUR="mrm_comfortable_stop_operator mrm_emergency_stop_operator mrm_handler stop_mode_operator"

grep -v 'name="mrm_handler"' "$TMP/launch" >"$LAUNCH"
python3 - "$TMP/contract" "$CONTRACT" <<'PY' || fail "cannot cut the fourth node from the contract"
import sys
import yaml

contract = yaml.safe_load(open(sys.argv[1]))
del contract["nodes"]["mrm_handler"]
del contract["topics"]["/system/fail_safe/mrm_state"]
yaml.safe_dump(contract, open(sys.argv[2], "w"), sort_keys=False)
PY
take three
[ "$NODES" = "$THREE" ] || fail "the first census should record: $THREE"

cp "$TMP/launch" "$LAUNCH"
cp "$TMP/contract" "$CONTRACT"
take added
[ "$NODES" = "$FOUR" ] ||
    fail "the launch gained mrm_handler, and the census taken after it records: $NODES"

kept="$STAMP"
take unchanged
[ "$STAMP" = "$kept" ] || fail "nothing changed, and the census was taken again"

sed -i 's/min_rate: 8Hz/min_rate: 7Hz/' "$CONTRACT"
cmp -s "$TMP/contract" "$CONTRACT" && fail "the contract edit changed nothing"
take contract
[ "$STAMP" = "$kept" ] || fail "only the contract changed, and the census was taken again"

# An older CLI recorded no launch nodes, and left its census one node short.
# Asking for a census must cure that tree.
python3 - "$CENSUS" <<'PY' || fail "cannot write an older CLI's census"
import json
import sys

path = sys.argv[1]
doc = json.load(open(path))
inputs = doc["provenance"]["inputs"]
doc["provenance"]["inputs"] = [i for i in inputs if i["role"] != "launch_nodes"]
assert len(doc["provenance"]["inputs"]) == len(inputs) - 1
doc["census"]["nodes"] = [n for n in doc["census"]["nodes"] if n["id"].strip("/") != "mrm_handler"]
json.dump(doc, open(path, "w"))
PY
take older
[ "$NODES" = "$FOUR" ] || fail "an older CLI's census was kept, and records: $NODES"

# 5. A census whose inputs are all current and that lacks a launched node.
python3 - "$CENSUS" <<'PY' || fail "cannot cut the fourth node from the census"
import json
import sys

path = sys.argv[1]
doc = json.load(open(path))
nodes = doc["census"]["nodes"]
doc["census"]["nodes"] = [n for n in nodes if n["id"].strip("/") != "mrm_handler"]
assert len(doc["census"]["nodes"]) == len(nodes) - 1
json.dump(doc, open(path, "w"))
PY
MODEL="$WS/build/nros/models/demo_bringup/system_model.freertos.yaml"
check() {
    rc=0
    out="$(nros dev image entity-census check --require-fresh --workspace "$WS" \
        --model "$MODEL" --system-toml "$BRINGUP/system.toml" 2>&1)" || rc=$?
}
says_never_ran() {
    case "$out" in
        *"this image launches \`mrm_handler\`"*"never ran it"*) return 0 ;;
    esac
    return 1
}
check
{ [ "$rc" -ne 0 ] && says_never_ran; } || {
    printf '%s\n' "$out" >&2
    fail "refuse: an image whose launched node was never run should be refused by default (rc=$rc)"
}
printf '\n[census]\non_missing = "warn"\n' >>"$BRINGUP/system.toml"
# system.toml is an input of the model, so resolve that again; the census is
# not asked for, and stays the cut one.
nros configure --image freertos >"$TMP/warn.log" 2>&1 || {
    tail -30 "$TMP/warn.log" >&2
    fail "warn: configure failed"
}
check
{ [ "$rc" -eq 0 ] && says_never_ran; } || {
    printf '%s\n' "$out" >&2
    fail "warn: on_missing = \"warn\" should say it and pass (rc=$rc)"
}

printf 'census-launch-change: every step held.\n'
