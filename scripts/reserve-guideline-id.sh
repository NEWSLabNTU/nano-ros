#!/usr/bin/env bash
#
# Reserve the next free `docs/guidelines/NNNN-` number, ATOMICALLY, across
# every parallel session (RFC-0147 D1).
#
# Guidelines are the fourth numbered series, beside issues, phases and RFCs,
# and they are numbered the same way for the same reason: "highest existing +
# 1" read from a tree is a check-then-act race between sessions that cannot see
# each other's branches (`reserve-issue-id.sh` says why an instruction cannot
# fix it). A guideline number is cited as `GL-NNNN` from CLAUDE.md, AGENTS.md
# and gate recipes, so a collision resolves silently to the other rule, like an
# RFC's.
#
# THE ATOMIC PRIMITIVE is the shared one (`scripts/lib/reserve-ref.sh`): push a
# unique commit object to `refs/guideline-ids/NNNN`; git refuses to create a ref
# that exists, so push success is ownership. No reservation, no number: there is
# no local fallback.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/lib/reserve-ref.sh
. "$(dirname "$0")/lib/reserve-ref.sh"

REF_NS="refs/guideline-ids"
REMOTE="${NROS_GUIDELINE_REMOTE:-origin}"
MAX_ATTEMPTS=25
slug="${1:-}"

highest_file_id() {
    local max=0 id base rows=()
    mapfile -t rows < <(git ls-files 'docs/guidelines/*.md' 'docs/guidelines/archived/*.md')
    wait $! || { echo "reserve-guideline-id: git ls-files failed" >&2; exit 1; }
    for base in "${rows[@]}"; do
        base="${base##*/}"
        id="$(printf '%s' "$base" | grep -oE '^[0-9]{4}' || true)"
        [ -z "$id" ] && continue
        id=$((10#$id))
        [ "$id" -gt "$max" ] && max="$id"
    done
    printf '%s' "$max"
}

highest_reserved_id() {
    local max=0 id ref rows=()
    # A failed ls-remote must not read as "nothing reserved": that would hand
    # out a number someone else holds (the claim push would then refuse it,
    # but say so here first).
    mapfile -t rows < <(git ls-remote "$REMOTE" "$REF_NS/*")
    wait $! || { echo "reserve-guideline-id: git ls-remote $REMOTE failed" >&2; exit 1; }
    for ref in "${rows[@]}"; do
        ref="${ref##*[[:space:]]}"
        id="$(printf '%s' "${ref##*/}" | grep -oE '^[0-9]+' || true)"
        [ -z "$id" ] && continue
        id=$((10#$id))
        [ "$id" -gt "$max" ] && max="$id"
    done
    printf '%s' "$max"
}

unique_object() {
    local id="$1" empty_tree
    empty_tree="$(git hash-object -t tree /dev/null)"
    printf 'reserve guideline %s\n\nhost: %s\npid: %s\nwhen: %s\nslug: %s\n' \
        "$id" "$(hostname 2>/dev/null || echo unknown)" "$$" \
        "$(date +%s%N 2>/dev/null || date +%s)" "${slug:-<unspecified>}" |
        git commit-tree "$empty_tree"
}

file_max="$(highest_file_id)"
reserved_max="$(highest_reserved_id)"
candidate=$(( (file_max > reserved_max ? file_max : reserved_max) + 1 ))

padded="$(nros_reserve_claim "a guideline number" "$REF_NS" "$REMOTE" "$MAX_ATTEMPTS" "$candidate" 4 unique_object)" || exit 1

printf '%s\n' "$padded"
echo "reserved guideline $padded on $REMOTE ($REF_NS/$padded)" >&2
if [ -n "$slug" ]; then
    echo "  file it as: docs/guidelines/$padded-$slug.md" >&2
fi
echo "  frontmatter and sections: docs/guidelines/README.md (gated: just check guideline-schema)" >&2
exit 0
