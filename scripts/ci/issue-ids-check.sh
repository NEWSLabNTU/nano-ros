#!/usr/bin/env bash
# Issue-id integrity guard.
#
# `docs/issues/NNNN-slug.md` is an id namespace shared by every parallel agent
# session, and the ids collided repeatedly: two sessions filing at the same
# time both picked "next free", and neither noticed. By 2026-07-27 six ids were
# duplicated across thirteen files, so `0051-*` matched three unrelated
# documents and every `See 0051-*` pointer was ambiguous.
#
# What is left of it (GitHub #7181): RFC ids unique in `docs/design/`, and
# `docs/issues/` frozen -- see the last section.
set -euo pipefail

cd "$(dirname "$0")/../.."
issues_dir="docs/issues"
status=0

# Issue 0380 follow-up (2026-08-02) — `docs/design/` needs the same guard.
#
# RFC ids collided exactly as issue ids did, and for the same reason: parallel
# sessions each read "highest existing + 1". `0062` was used TWICE
# (`unified-dependency-ssot` 01:24, `board-support-organization` 09:59, both
# committed the same day) and nothing noticed, because this gate only ever
# looked at `docs/issues/`. A gate narrower than the rule it enforces is
# issue 0196's class — and it went unnoticed here for as long as it did
# precisely because the check LOOKED like it covered the numbered-doc series.
# `|| true` — an EMPTY series is what the `[ -n ]` below treats as "no
# duplicates", and both `find` (missing dir) and `grep` (no input) spell empty
# as a non-zero exit that pipefail promotes. Without it this gate would die at
# the assignment with no message of its own (issue 1249).
design_dups="$(
    find docs/design -maxdepth 1 -name '[0-9][0-9][0-9][0-9]-*.md' -printf '%f\n' 2>/dev/null |
        grep -oE '^[0-9]{4}' |
        sort | uniq -d || true
)"
if [ -n "$design_dups" ]; then
    status=1
    echo "[FAIL] duplicate RFC ids in docs/design/:" >&2
    while read -r id; do
        [ -z "$id" ] && continue
        echo "  id $id:" >&2
        find docs/design -maxdepth 1 -name "$id-*.md" -printf '    %p\n' >&2
    done <<<"$design_dups"
    echo >&2
    echo "  Renumber the LATER filing to the next free id, update its \`# RFC-NNNN\`" >&2
    echo "  heading, self-references, the docs/design/README.md row, and any doc" >&2
    echo "  pointing at it. Reserve RFC ids with \`just rfc-new\`." >&2
fi

# --- docs/issues/ is frozen (GitHub #7181) ---------------------------------
# Issues are GitHub issues since phase-596 W11e (RFC-0149 D3). The id checks
# that stood here (no id used twice, a file's `id:` matching its name) guarded
# a namespace nobody writes to any more: every file is in `archived/` and
# `MIGRATED.jsonl` maps each id to its GitHub number. What can still go wrong
# is a NEW file beside them, filed the old way, which those checks would have
# accepted. So the tracked top level is exactly the README, the map and the
# archive.
# `|| true`, same reason as above (issue 1249).
extra="$(
    git ls-files -- "$issues_dir" |
        awk -F/ '{ print $3 }' | sort -u |
        grep -vxE 'README\.md|MIGRATED\.jsonl|archived' || true
)"
if [ -n "$extra" ]; then
    status=1
    echo "[FAIL] docs/issues/ is frozen: issues are GitHub issues now." >&2
    printf '  new: %s\n' $extra >&2
    echo "  File it with \`gh issue create\` (AGENTS.md \"Issues and work items live" >&2
    echo "  on GitHub\"), not as a file here." >&2
fi

if [ "$status" -eq 0 ]; then
    echo "[OK] RFC ids unique; docs/issues/ frozen (README, MIGRATED.jsonl, archived/)"
fi
exit "$status"
