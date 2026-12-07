#!/usr/bin/env bash
# Every numbered-series document path written anywhere in the tree must resolve
# to a file that exists: `docs/design/NNNN-*.md`, `docs/issues/NNNN-*.md`, and
# `docs/roadmap/phase-NNN-*.md`.
#
# The numbered series are referenced by PATH from prose, from issue
# frontmatter, and — the case that motivated this — from user-facing build
# output. `cmake/platform/nano-ros-freertos.cmake` told anyone integrating
# nano-ros board-less to "See <the board-support RFC under its OLD id 0062>",
# a file that had not existed since that RFC was renumbered 0062 → 0064 on an
# id collision. The renumber updated the document and every prose link; the
# cmake string was the one reference nothing grepped, so the error message a
# user reaches at exactly their most confused moment pointed at a 404.
#
# (That example is written out rather than quoted verbatim on purpose: a
# literal stale path in this file is a reference like any other, and this gate
# would flag itself. It did, once — because the first run happened while this
# script was still untracked, and `git grep` cannot see what git does not
# track. Verify a grep-based gate AFTER staging it.)
#
# Renumbering is rare but not exceptional — parallel sessions collide on ids
# often enough that `just issue-new` exists to reserve them — and archiving
# MOVES a resolved issue under `archived/`. So a reference resolves if the file
# is at the named path OR in that series' `archived/` directory, which is where
# the same basename lands.
#
# NOT THE SAME CHECK AS `check-prose-issue-refs.py`, AND THE SEAM MATTERS
#
# That gate reads the form prose actually uses — a bare id, `see issue 0940`,
# `(issues 0883/0884)` — which has no path for this one to resolve. Its header
# carries the measurement: on 2026-09-02 THIS gate was green while `CLAUDE.md`
# cited three ids with no file. Complements, not duplicates; neither subsumes
# the other, and unifying them would lose one form or the other.
#
# They OVERLAP on exactly one spelling, `[issue NNNN](../issues/NNNN-slug.md)`,
# which is a path AND a prose reference, so both gates fire on it. That is
# harmless when the file exists and awkward when it does not, because only the
# prose gate has a baseline for an IN-FLIGHT issue — one whose file is correct
# but still sits on an open PR. This gate has none, deliberately: a dangling
# PATH is always wrong, whereas a dangling id may be a citation worth keeping.
#
# So the convention, which is the whole of the distinction:
#
#   CITE AN IN-FLIGHT ISSUE BY BARE ID, NEVER AS A LINK.
#
# Add the row to `.config/prose-issue-ref-baseline.txt` naming the PR, and
# convert it to a link when that PR merges. A link to a file that is not on
# `main` yet cannot be baselined here and will block the docs lane.
set -uo pipefail

lib_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/lib/grep-q.sh
source "$lib_root/scripts/lib/grep-q.sh"
# shellcheck source=scripts/lib/git-hook-env.sh
source "$lib_root/scripts/lib/git-hook-env.sh"

# phase-596 W11f -- AFTER THE MOVE TO GITHUB ISSUES
#
# An old issue id that `docs/issues/MIGRATED.jsonl` maps IS that GitHub issue
# (`scripts/lib/issue_status.py`, the one lookup). So a path into
# `docs/issues/` resolves when its id is migrated, whether the file is still in
# the tree or not: the record the migration wrote is what the path names. The
# mirror is not asked, since a path names a record, not the issue's state.
declare -A migrated=()

load_migrated() {  # ROOT
    local ids id
    migrated=()
    if ! ids="$(python3 "$lib_root/scripts/lib/issue_status.py" --migrated-ids "$1")"; then
        echo "check-doc-refs: cannot read $1/docs/issues/MIGRATED.jsonl" >&2
        exit 2
    fi
    for id in $ids; do migrated["$id"]=1; done
}

is_migrated_ref() {  # REF -> 0 when it names a migrated issue's file
    local base
    case "$1" in */issues/*|issues/*) ;; *) return 1 ;; esac
    base="$(basename "$1")"
    [[ "$base" =~ ^([0-9]{4})- ]] || return 1
    [ -n "${migrated[${BASH_REMATCH[1]}]:-}" ]
}

# scan ROOT: report every dangling reference under ROOT on stderr, print the
# count on stdout.
scan() {
    local broken=0 hit src rest line ref series resolved unarchived _gg=""
    cd "$1" || exit 2
    load_migrated "$1"
    # `git grep` over tracked files only: the enumeration SSoT, and structurally
    # immune to build trees (an unfiltered walk here takes minutes and finds
    # vendored copies).
    #
    # THIS FILE IS EXCLUDED from its own scan. The comment above names the dead
    # `0062-` path as the worked example of what this gate catches, so scanning
    # itself makes the gate fail on its own documentation — which is what it did
    # the moment it landed. A gate that cannot describe the bug it prevents is
    # worse than one that quietly skips one file.
    _gg=""  # set by nros_git_grep (printf -v)
    nros_git_grep _gg -onE "docs/(design|issues|roadmap)/(phase-)?[0-9]{3,4}-[a-z0-9.-]+\.md" -- . \
        ':!scripts/check-doc-refs.sh'
    while IFS= read -r hit; do
        [ -n "$hit" ] || continue
        src="${hit%%:*}"
        rest="${hit#*:}"
        line="${rest%%:*}"
        ref="${hit##*:}"
        [ -f "$ref" ] && continue
        # Resolved issues / superseded RFCs move to <series>/archived/<same-name>.
        series="$(dirname "$ref")"
        [ -f "$series/archived/$(basename "$ref")" ] && continue
        # phase-596 W11f: an issue MIGRATED.jsonl maps resolves to its GitHub issue.
        is_migrated_ref "$ref" && continue
        if [ "$broken" -eq 0 ]; then
            echo "check-doc-refs: references to documents that do not exist:" >&2
        fi
        echo "  $src:$line -> $ref" >&2
        broken=$((broken + 1))
    done <<<"$_gg"

    # Phase docs link each other by BARE FILENAME from inside `docs/roadmap/`
    # (`[phase-NNN](phase-NNN-slug.md)`), which the absolute-path scan above cannot
    # see. That is the form that broke: completing a phase MOVES it to `archived/`,
    # and five were archived in one pass while the gate reported OK — it was
    # checking two of the three series, and only the `docs/`-prefixed spelling of
    # those. A guard narrower than the rule it enforces (issue 0196), found by
    # having to repair the links by hand right after it said OK.
    #
    # Resolve relative to the LINKING file's directory, then apply the same
    # archived/ fallback as above.
    nros_git_grep _gg -onE "\]\(((\.\./)*[a-z][a-z-]*/)*(phase-[0-9]{3}[a-z0-9.-]*|[0-9]{4}-[a-z0-9-]+)\.md\)" -- 'docs/**/*.md' \
        ':!scripts/check-doc-refs.sh'
    while IFS= read -r hit; do
        [ -n "$hit" ] || continue
        src="${hit%%:*}"
        rest="${hit#*:}"
        line="${rest%%:*}"
        ref="${hit##*(}"
        ref="${ref%)}"
        # Absolute-from-repo-root spellings are already covered by the scan above.
        case "$ref" in docs/*) continue ;; esac
        resolved="$(dirname "$src")/$ref"
        [ -f "$resolved" ] && continue
        # A bare-filename sibling link is written when both docs sit in the same
        # directory, and stays behind when EITHER of them is archived. So the two
        # dirs are one series for resolution purposes and both directions count:
        # active -> archived (the doc completed) and archived -> active (this doc
        # completed, the one it cites has not).
        [ -f "$(dirname "$resolved")/archived/$(basename "$resolved")" ] && continue
        case "$(dirname "$resolved")" in
            */archived) [ -f "$(dirname "$(dirname "$resolved")")/$(basename "$resolved")" ] && continue ;;
        esac
        # The SOURCE moved. A `../design/NNNN-*.md` written from `docs/issues/` is
        # correct until that issue is archived, at which point `../` lands in
        # `docs/issues/` instead of `docs/` and every cross-series link in the file
        # is one level short. 147 of the 150 hits the first version of this arm
        # reported were exactly that — links that were right when written and that a
        # reader still follows without trouble. Re-resolve as if the source were
        # still un-archived, and only then call it broken.
        is_migrated_ref "$ref" && continue
        case "$(dirname "$src")" in
            */archived)
                unarchived="$(dirname "$(dirname "$src")")/$ref"
                [ -f "$unarchived" ] && continue
                [ -f "$(dirname "$unarchived")/archived/$(basename "$unarchived")" ] && continue
                ;;
        esac
        if [ "$broken" -eq 0 ]; then
            echo "check-doc-refs: references to documents that do not exist:" >&2
        fi
        echo "  $src:$line -> $ref (relative to $(dirname "$src"))" >&2
        broken=$((broken + 1))
    done <<<"$_gg"

    echo "$broken"
}

# The negative control, on every run (check-gate-selftests): a scratch
# repository whose references name a migrated issue that has no file at all,
# and one that is neither migrated nor present.
selftest() (
    nros_clear_inherited_git_env
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    git init -q "$tmp" || exit 1
    mkdir -p "$tmp/docs/issues" "$tmp/docs/roadmap"
    printf '%s\n' '{"old": "0836", "number": 5301, "title": "b"}' > "$tmp/docs/issues/MIGRATED.jsonl"
    iss="docs/issues"
    printf 'see %s and [b](../issues/%s)\n' "$iss/0836-b.md" "0836-b.md" > "$tmp/docs/roadmap/phase-001-a.md"
    git -C "$tmp" add docs || exit 1
    n="$(scan "$tmp" 2>/dev/null)"
    if [ "$n" != 0 ]; then
        echo "check-doc-refs self-test: a migrated issue's path must resolve (got $n dangling)" >&2
        exit 1
    fi
    printf 'see %s and [c](../issues/%s)\n' "$iss/0837-c.md" "0837-c.md" > "$tmp/docs/roadmap/phase-002-b.md"
    git -C "$tmp" add docs || exit 1
    n="$(scan "$tmp" 2>/dev/null)"
    if [ "$n" != 2 ]; then
        echo "check-doc-refs self-test: an unmigrated missing issue must fire twice (got $n)" >&2
        exit 1
    fi
)

if ! selftest; then
    exit 1
fi

broken="$(scan "$lib_root")"
cd "$lib_root" || exit 2
case "$broken" in
    ''|*[!0-9]*) echo "check-doc-refs: the scan did not finish" >&2; exit 2 ;;
esac

if [ "$broken" -ne 0 ]; then
    {
        echo
        echo "  Either the document was renumbered (check its header for a"
        echo "  \"Renumbered NNNN -> NNNN\" note) or archived under a path this"
        echo "  reference does not name. Point the reference at the current file."
    } >&2
    exit 1
fi

echo "check-doc-refs: OK (every referenced design/issue/roadmap document exists)"
