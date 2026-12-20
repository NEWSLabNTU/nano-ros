# shellcheck shell=bash
# GitHub #7300 -- a lane run's cache (NROS_GATE_CACHE_DIR) belongs to ONE
# checkout. Gate families keep their verdicts there, and the CLI `--json`
# cache keeps answers that depend on the tree. A nested lane keeps its
# parent's cache by design (scripts/build/gate-lane.sh), and that is right
# only when it runs in the SAME checkout: pristine-checkout's nested lane ran
# in a clone, wrote the clone's family verdicts into the outer run's cache, and
# the outer run then reported them as the main tree's.
#
# nros_gate_cache_claim <cache-dir> <checkout>
#   rc 0  the cache is this checkout's (claimed now, or already claimed by it)
#   rc 1  another checkout owns it; the owner is printed on stderr
nros_gate_cache_claim() {
    local dir="${1:?nros_gate_cache_claim: <cache-dir>}" here="${2:?nros_gate_cache_claim: <checkout>}" owner
    mkdir -p "$dir" || return 1
    if [ -f "$dir/.checkout" ]; then
        owner="$(cat "$dir/.checkout")"
        if [ "$owner" != "$here" ]; then
            echo "$owner" >&2
            return 1
        fi
        return 0
    fi
    printf '%s\n' "$here" >"$dir/.checkout"
}

# The claim's own self-test, run on the normal path by gate-lane.sh (~5 ms): a
# fresh cache is claimed, the same checkout may share it, and another
# checkout is refused.
nros_gate_cache_claim_self_test() (
    set -u
    local t
    t="$(mktemp -d)" || exit 1
    trap 'rm -rf "$t"' EXIT
    nros_gate_cache_claim "$t/c" /checkout/a 2>/dev/null || { echo "a fresh cache was not claimed" >&2; exit 1; }
    nros_gate_cache_claim "$t/c" /checkout/a 2>/dev/null || { echo "the owning checkout was refused its own cache" >&2; exit 1; }
    if nros_gate_cache_claim "$t/c" /checkout/b 2>/dev/null; then
        echo "another checkout was given the cache" >&2
        exit 1
    fi
)
