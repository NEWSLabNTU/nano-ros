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
# Renumbering is rare but not exceptional — parallel sessions collided on ids
# often enough that a reservation recipe existed until GitHub numbered issues —
# and archiving
# MOVES a resolved issue under `archived/`. So a reference resolves if the file
# is at the named path OR in that series' `archived/` directory, which is where
# the same basename lands.
#
# Resolving is not the same as being right, though. The live spelling of an
# archived document is STALE, and phase-596 W11f made it a rule: each one is
# counted per file against `.config/doc-refs-archived-spelling.txt`, a ratchet
# that may only fall (`--write-baseline` refuses to raise it), so a new one is
# refused. Records (archived documents, the changelog) keep the spelling they
# were written with, and a migrated issue resolves through MIGRATED.jsonl, so
# neither is counted.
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

# dir_of PATH VAR / base_of PATH VAR -- `dirname` / `basename` for the
# relative, slash-normalised paths `git grep` prints, without a fork. A hit
# loop runs ~4,000 times and forked them several times a hit: most of this
# gate's ~8 s.
dir_of() { case "$1" in */*) printf -v "$2" '%s' "${1%/*}" ;; *) printf -v "$2" '.' ;; esac; }
base_of() { printf -v "$2" '%s' "${1##*/}"; }

is_migrated_ref() {  # REF -> 0 when it names a migrated issue's file
    local base
    case "$1" in */issues/*|issues/*) ;; *) return 1 ;; esac
    base_of "$1" base
    [[ "$base" =~ ^([0-9]{4})- ]] || return 1
    [ -n "${migrated[${BASH_REMATCH[1]}]:-}" ]
}

# A RECORD keeps the spelling it was written with: an archived document, the
# changelog. Its stale spelling is not counted.
is_record() {  # SRC
    case "$1" in */archived/*|CHANGELOG.md|changelog.d/*) return 0 ;; esac
    return 1
}

# scan ROOT TALLY: report every dangling reference under ROOT on stderr, print
# the count on stdout, and append to TALLY the source of every LIVE spelling
# of an archived document (one line per hit), for the ratchet below.
scan() {
    local broken=0 hit src rest line ref series resolved unarchived _gg=""
    local rdir rbase rpar sdir spar udir ubase
    local tally="$2"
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
        # phase-596 W11f: an issue MIGRATED.jsonl maps resolves to its GitHub issue.
        # Checked first, so the migration (which archives every one of them) does
        # not count as a stale spelling: the old-id sweep rewrites those.
        is_migrated_ref "$ref" && continue
        # Resolved issues / superseded RFCs move to <series>/archived/<same-name>.
        # That still RESOLVES, so prose stays readable, but the live spelling is
        # stale: it is counted, and the ratchet refuses a new one.
        dir_of "$ref" series
        base_of "$ref" rbase
        if [ -f "$series/archived/$rbase" ]; then
            is_record "$src" || printf '%s\n' "$src" >> "$tally"
            continue
        fi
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
        dir_of "$src" sdir
        resolved="$sdir/$ref"
        [ -f "$resolved" ] && continue
        # A bare-filename sibling link is written when both docs sit in the same
        # directory, and stays behind when EITHER of them is archived. So the two
        # dirs are one series for resolution purposes and both directions count:
        # active -> archived (the doc completed) and archived -> active (this doc
        # completed, the one it cites has not).
        dir_of "$resolved" rdir
        base_of "$resolved" rbase
        [ -f "$rdir/archived/$rbase" ] && continue
        case "$rdir" in
            */archived) dir_of "$rdir" rpar; [ -f "$rpar/$rbase" ] && continue ;;
        esac
        # The SOURCE moved. A `../design/NNNN-*.md` written from `docs/issues/` is
        # correct until that issue is archived, at which point `../` lands in
        # `docs/issues/` instead of `docs/` and every cross-series link in the file
        # is one level short. 147 of the 150 hits the first version of this arm
        # reported were exactly that — links that were right when written and that a
        # reader still follows without trouble. Re-resolve as if the source were
        # still un-archived, and only then call it broken.
        is_migrated_ref "$ref" && continue
        case "$sdir" in
            */archived)
                dir_of "$sdir" spar
                unarchived="$spar/$ref"
                [ -f "$unarchived" ] && continue
                dir_of "$unarchived" udir
                base_of "$unarchived" ubase
                [ -f "$udir/archived/$ubase" ] && continue
                ;;
        esac
        if [ "$broken" -eq 0 ]; then
            echo "check-doc-refs: references to documents that do not exist:" >&2
        fi
        echo "  $src:$line -> $ref (relative to $sdir)" >&2
        broken=$((broken + 1))
    done <<<"$_gg"

    echo "$broken"
}

# The ratchet on the live spelling of an archived document. BASELINE holds
# `<count> <file>` lines; a file not listed is held to zero. Prints every file
# whose count rose, as `<file> <count> <allowed>`.
BASELINE_REL=".config/doc-refs-archived-spelling.txt"

ratchet_rises() {  # TALLY BASELINE
    sort "$1" | uniq -c | awk -v base="$2" '
        BEGIN { while ((getline l < base) > 0) { if (l ~ /^#/ || l == "") continue;
                split(l, w, " "); allowed[w[2]] = w[1] } }
        { n = $1; name = $2; a = (name in allowed) ? allowed[name] : 0
          if (n > a) print name, n, a }'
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
    n="$(scan "$tmp" "$tmp/tally" 2>/dev/null)"
    if [ "$n" != 0 ]; then
        echo "check-doc-refs self-test: a migrated issue's path must resolve (got $n dangling)" >&2
        exit 1
    fi
    printf 'see %s and [c](../issues/%s)\n' "$iss/0837-c.md" "0837-c.md" > "$tmp/docs/roadmap/phase-002-b.md"
    git -C "$tmp" add docs || exit 1
    n="$(scan "$tmp" "$tmp/tally" 2>/dev/null)"
    if [ "$n" != 2 ]; then
        echo "check-doc-refs self-test: an unmigrated missing issue must fire twice (got $n)" >&2
        exit 1
    fi
    # The live spelling of an ARCHIVED, unmigrated issue resolves but is counted;
    # an archived record citing it is not; a baseline at the count admits it.
    git -C "$tmp" rm -q -f docs/roadmap/phase-002-b.md || exit 1
    mkdir -p "$tmp/docs/issues/archived" "$tmp/docs/roadmap/archived"
    : > "$tmp/docs/issues/archived/0838-d.md"
    printf 'see %s\n' "$iss/0838-d.md" > "$tmp/docs/roadmap/phase-003-c.md"
    printf 'see %s\n' "$iss/0838-d.md" > "$tmp/docs/roadmap/archived/phase-004-d.md"
    git -C "$tmp" add docs || exit 1
    : > "$tmp/tally"
    n="$(scan "$tmp" "$tmp/tally" 2>/dev/null)"
    if [ "$n" != 0 ] || [ "$(cat "$tmp/tally")" != "docs/roadmap/phase-003-c.md" ]; then
        echo "check-doc-refs self-test: the live spelling of an archived issue must resolve" \
             "and be counted once, its archived record not (got $n, tally: $(cat "$tmp/tally"))" >&2
        exit 1
    fi
    : > "$tmp/base"
    if [ -z "$(ratchet_rises "$tmp/tally" "$tmp/base")" ]; then
        echo "check-doc-refs self-test: a new stale spelling must be refused with no baseline" >&2
        exit 1
    fi
    printf '1 docs/roadmap/phase-003-c.md\n' > "$tmp/base"
    if [ -n "$(ratchet_rises "$tmp/tally" "$tmp/base")" ]; then
        echo "check-doc-refs self-test: a stale spelling at its baseline must pass" >&2
        exit 1
    fi
)

if ! selftest; then
    exit 1
fi

tally="$(mktemp)"
trap 'rm -f "$tally"' EXIT
broken="$(scan "$lib_root" "$tally")"
cd "$lib_root" || exit 2
case "$broken" in
    ''|*[!0-9]*) echo "check-doc-refs: the scan did not finish" >&2; exit 2 ;;
esac
baseline="$lib_root/$BASELINE_REL"

if [ "${1:-}" = "--write-baseline" ]; then
    # Only shrinks: a file may fall or leave, never rise or join.
    if [ -f "$baseline" ] && rose="$(ratchet_rises "$tally" "$baseline")" && [ -n "$rose" ]; then
        echo "check-doc-refs: refusing to RAISE the baseline:" >&2
        printf '  %s\n' "$rose" >&2
        exit 1
    fi
    {
        echo "# The LIVE spelling of an archived document, per file: \`docs/<series>/X.md\`"
        echo "# where X.md now sits in \`docs/<series>/archived/\` (scripts/check-doc-refs.sh)."
        echo "# It still resolves, so a reader is not lost, but it is stale. A ratchet: a"
        echo "# file's count may only fall, and a file not listed is held to zero. Records"
        echo "# (archived documents, the changelog) and migrated issues are not counted."
        echo "# Rewrite with: bash scripts/check-doc-refs.sh --write-baseline"
        sort "$tally" | uniq -c | awk '{ print $1, $2 }'
    } > "$baseline"
    echo "check-doc-refs: baseline written ($(wc -l < "$tally") in $(sort -u "$tally" | wc -l) file(s))"
    exit 0
fi

if [ "$broken" -ne 0 ]; then
    {
        echo
        echo "  Either the document was renumbered (check its header for a"
        echo "  \"Renumbered NNNN -> NNNN\" note) or archived under a path this"
        echo "  reference does not name. Point the reference at the current file."
    } >&2
    exit 1
fi

if [ ! -f "$baseline" ]; then
    echo "check-doc-refs: no baseline ($BASELINE_REL); run with --write-baseline" >&2
    exit 1
fi
rose="$(ratchet_rises "$tally" "$baseline")"
if [ -n "$rose" ]; then
    {
        echo "check-doc-refs: a live path names a document that now sits in archived/:"
        while read -r f n a; do
            grep -nE "docs/(design|issues|roadmap)/(phase-)?[0-9]{3,4}-[a-z0-9.-]+\.md" "$f" \
                | sed "s|^|  $f:|" | head -n 20
            echo "  ($f: $n now, baseline $a)"
        done <<<"$rose"
        echo
        echo "  Spell the path where the file is: docs/<series>/archived/<name>.md."
        echo "  The archived/ fallback keeps an old mention readable; it is not a"
        echo "  spelling to write. A migrated issue is exempt: MIGRATED.jsonl maps it."
    } >&2
    exit 1
fi

echo "check-doc-refs: OK (every referenced design/issue/roadmap document exists;" \
     "$(wc -l < "$tally") live spelling(s) of an archived document, within the per-file baseline)"
