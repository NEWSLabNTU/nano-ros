#!/usr/bin/env bash
#
# The ONE answer to "which commit does `check-submodule-pins` compare against?"
#
# Issue 1912. Every job in gate.yml (and host-tests.yml) used to spell
#
#     base="${GITHUB_BASE_REF:-main}"
#     git fetch --depth=1 origin "+refs/heads/$base:refs/remotes/origin/$base"
#     echo "NROS_SUBMODULE_PIN_BASELINE=origin/$base" >> "$GITHUB_ENV"
#
# nine times over. On a pull request that is the branch the change goes into,
# which is the right question. On a PUSH to main it is main's tip at the moment
# the job RUNS — and push gates queue, so by then main has often moved past the
# commit under test. A pin the LATER commit moved forward then compares as
# `new = this commit's pin` against `old = a newer main's pin`: a REWIND that
# nobody made (four sightings in two days, on three submodules), or, when the
# submodule clone is shallow, a NOT VERIFIED that the skip allowlist turns red.
# The local default had the same shape: `origin/main` for a branch that main has
# since moved past reads every later pin bump as a rewind on this branch.
#
# The rule: the baseline is a property of the COMMIT UNDER TEST, never of a
# moving tip.
#
#   push           `github.event.before` — the commit the push replaced. For a
#                  push of several commits that is the whole range, which is
#                  what the push published. (All-zero = a new ref: fall back
#                  to the tested commit's first parent.)
#   merge_group    `merge_group.base_sha` — what the queue entry builds on.
#   pull_request   `pull_request.base.sha` — the base the event was raised
#                  against, fixed in the payload.
#   anything else  (schedule, workflow_dispatch) the tested commit's FIRST
#                  PARENT: "did this commit move a pin backward?"
#   local          `git merge-base HEAD origin/main` — what THIS branch changed,
#                  never what main did after the branch point.
#
# An OLDER baseline can never manufacture a rewind (a forward move it has not
# seen yet reads as a forward move); only a NEWER one can. So a stale event
# payload is safe in the direction that matters, and the live tip is the one
# answer that is not.
#
# The pre-push hook already does the push arm right: git hands it the remote
# ref's sha, which IS `before`, and it passes that explicitly.
#
# Usage:
#   pin-baseline.sh resolve [<ref>]  print the baseline (a sha, or a ref), rc 1 if
#                                none can be named. Network-free.
#   pin-baseline.sh provide      CI: resolve, fetch that commit (depth 1 — the
#                                gate reads its TREE), export
#                                NROS_SUBMODULE_PIN_BASELINE to $GITHUB_ENV.
#                                Also fetches the base BRANCH ref as before,
#                                because other fast gates read `origin/main`.
#   pin-baseline.sh init-moved   CI: initialise (commits only) every
#                                uninitialised submodule whose pin differs
#                                between the baseline and HEAD.
#   pin-baseline.sh deepen       CI: give each initialised submodule the
#                                baseline pin's commit, unshallowing for real
#                                connectivity (issue 1476).
#   pin-baseline.sh provide-moved
#                                a LOCAL gate lane (`just ci gate`): both of
#                                the above for the pins that moved, with the
#                                baseline resolved here when no workflow
#                                exported one, and each missing commit fetched
#                                from the URL the commit under test names
#                                (issue 3031).
#
# `resolve` is also what `submodule-pins-check.sh` asks when it is given no
# baseline, so the workflow and the gate cannot disagree about the rule.

set -uo pipefail

# shellcheck source=scripts/lib/git-history.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" && pwd)/git-history.sh"

_nros_pin_zero() { case "$1" in *[!0]*) return 1 ;; *) return 0 ;; esac; }

# The tested commit's first parent, read from the RAW object: in a depth-1
# clone the parent is grafted away, so `HEAD^1` does not resolve, but the
# commit object still names it — and that sha is all `provide` needs to fetch.
_nros_pin_first_parent() {
    git cat-file -p "${1:-HEAD}" 2>/dev/null | awk '/^parent / { print $2; exit } /^$/ { exit }'
}

# One field out of the event payload. python3, not jq: every runner image and
# every dev host here has python3; jq is not provisioned anywhere.
_nros_pin_event_field() {
    python3 - "$GITHUB_EVENT_PATH" "$1" <<'PY' 2>/dev/null
import json, sys
try:
    node = json.load(open(sys.argv[1]))
    for key in sys.argv[2].split("."):
        node = node[key]
except Exception:
    sys.exit(1)
if not isinstance(node, str) or not node:
    sys.exit(1)
print(node)
PY
}

# $1 = the commit under test (default HEAD).
nros_pin_baseline_resolve() {
    local sha="" tested="${1:-HEAD}"
    if [ -n "${GITHUB_EVENT_NAME:-}" ] && [ -n "${GITHUB_EVENT_PATH:-}" ] \
        && [ -f "${GITHUB_EVENT_PATH}" ]; then
        case "$GITHUB_EVENT_NAME" in
            push)
                sha="$(_nros_pin_event_field before)" || sha=""
                if [ -z "$sha" ] || _nros_pin_zero "$sha"; then
                    sha="$(_nros_pin_first_parent "$tested")"
                fi
                ;;
            merge_group)
                sha="$(_nros_pin_event_field merge_group.base_sha)" || sha=""
                ;;
            pull_request | pull_request_target)
                sha="$(_nros_pin_event_field pull_request.base.sha)" || sha=""
                ;;
            *)
                sha="$(_nros_pin_first_parent "$tested")"
                ;;
        esac
        [ -n "$sha" ] || return 1
        printf '%s\n' "$sha"
        return 0
    fi

    # Local. The branch point, never the tip: a branch that main has moved
    # past must not inherit main's later pin bumps as rewinds of its own.
    local upstream="${NROS_SUBMODULE_PIN_UPSTREAM:-origin/main}"
    git rev-parse --verify --quiet "${upstream}^{commit}" >/dev/null || return 1
    sha="$(git merge-base "$tested" "$upstream" 2>/dev/null)" || return 1
    [ -n "$sha" ] || return 1
    printf '%s\n' "$sha"
}

# `$path\t$sha` for every gitlink at <ref>. Bounded (issue 2442): `provide`
# has put <ref>'s tree here, so nothing is fetched; if it has not, the read
# fails rather than walking the network, and the gate reports the baseline.
_nros_pin_gitlinks() {
    nros_git_history_run "$NROS_GIT_HISTORY_TIMEOUT_S" ls-tree -r "$1" 2>/dev/null \
        | awk '$2 == "commit" { print $4 "\t" $3 }'
}

_nros_pin_require_env_baseline() {
    if [ -z "${NROS_SUBMODULE_PIN_BASELINE:-}" ]; then
        echo "pin-baseline: NROS_SUBMODULE_PIN_BASELINE is unset — run \`$0 provide\` first" >&2
        exit 1
    fi
}

# $1 = the base branch (main). After `provide` fetches `origin/<base>` at
# depth 1, give it and the commit under test a merge base, which the gates
# that judge "what this branch changed" ask for (`check-unsafe-census`,
# `changelog-required`).
#
# A depth-1 fetch grafts the tip it gets as a root. When the base has moved
# past the commit under test, which a scheduled run of main does as soon as
# anything merges after it started, `origin/<base>` is a root unrelated to
# HEAD and `git merge-base` has no path. That is NOT VERIFIED, and under
# NROS_CHECK_SKIP_STRICT a red: main's run-matrix 47049902579 lost its
# pairwise lane that way, where the 1-wise lane 45 minutes earlier had not.
#
# So deepen both the base and the commit under test, in bounded steps, until
# a merge base appears. A scheduled run sits a few commits behind, so the
# first step is the whole cost. Past the last step it stays unconnected and
# the gates report NOT VERIFIED, honestly (issue 1476): this widens what is
# fetched, it never decides an answer. Fetching HEAD by sha may fail for an
# unpublished commit; the base is deepened either way.
#
# `provide` keeps moving `origin/<base>` to the live tip rather than leaving
# it where actions/checkout put it: a pull_request checkout sets no
# `origin/<base>` at all, and a persistent workspace keeps whatever an
# earlier job left (the release branch's jobs left one a day old). The doc
# and issue-index gates read the tip's tree.
nros_pin_connect_base() {
    local base="${1:-main}" head step
    head="$(git rev-parse -q --verify 'HEAD^{commit}')" || return 0
    git rev-parse -q --verify "refs/remotes/origin/$base^{commit}" >/dev/null || return 0
    for step in 0 32 256 2048; do
        if [ "$step" -gt 0 ]; then
            git fetch --no-tags --quiet --deepen="$step" origin \
                "+refs/heads/$base:refs/remotes/origin/$base" "$head" 2>/dev/null \
                || git fetch --no-tags --quiet --deepen="$step" origin \
                    "+refs/heads/$base:refs/remotes/origin/$base" 2>/dev/null \
                || true
        fi
        if git merge-base "origin/$base" "$head" >/dev/null 2>&1; then
            [ "$step" -eq 0 ] \
                || echo "pin-baseline: origin/$base connected to HEAD after deepening $step"
            return 0
        fi
    done
    echo "pin-baseline: origin/$base and HEAD share no merge base within 2048 commits;" \
        "gates that need one report NOT VERIFIED" >&2
    return 0
}

cmd_provide() {
    local base sha
    if ! sha="$(nros_pin_baseline_resolve)"; then
        echo "pin-baseline: no baseline can be named for event '${GITHUB_EVENT_NAME:-local}'" >&2
        exit 1
    fi
    # Other fast-line gates (doc citations, issue index) read `origin/<base>`,
    # and this step used to be what provided it. Keep providing it; it is just
    # no longer what the PIN gate compares against.
    base="${GITHUB_BASE_REF:-main}"
    git fetch --no-tags --quiet --depth=1 origin \
        "+refs/heads/$base:refs/remotes/origin/$base" || true
    nros_pin_connect_base "$base"
    if ! git cat-file -e "${sha}^{commit}" 2>/dev/null; then
        # GitHub serves a reachable commit by sha. depth=1 is enough: the gate
        # reads the superproject's TREE at the baseline, never its history.
        if ! git fetch --no-tags --quiet --depth=1 origin "$sha"; then
            echo "pin-baseline: could not fetch the baseline ${sha} (${GITHUB_EVENT_NAME:-local})" >&2
            exit 1
        fi
    fi
    # Issue 2442 — the commit can be here WITHOUT its tree: a treeless history
    # (`--filter=tree:0 --unshallow`, provision-gate-lane.sh) left over in a
    # persistent workspace has every commit and only the fetched tips' trees.
    # Re-fetching a commit already present brings nothing (measured: plain,
    # noop negotiation and --depth=1 all left the tree missing, and --depth=1
    # made the repository shallow again). Fetching the ROOT TREE by id with
    # blobs filtered out brings every subtree in one round trip.
    if ! nros_git_tree_present "$sha"; then
        local tree
        tree="$(git cat-file -p "$sha" 2>/dev/null | awk '/^tree / { print $2; exit }')"
        if [ -z "$tree" ] \
            || ! git fetch --no-tags --quiet --no-write-fetch-head --filter=blob:none origin "$tree" \
            || ! nros_git_tree_present "$sha"; then
            echo "pin-baseline: the baseline ${sha}'s tree is not here and could not be fetched" >&2
            exit 1
        fi
    fi
    echo "pin-baseline: ${GITHUB_EVENT_NAME:-local} -> ${sha}"
    if [ -n "${GITHUB_ENV:-}" ]; then
        echo "NROS_SUBMODULE_PIN_BASELINE=$sha" >> "$GITHUB_ENV"
    fi
}

# An UNINITIALISED submodule whose pin moved reaches the gate with no object
# store to read (issue 1034). `--filter=tree:0`: the gate needs COMMITS only.
# Not `--depth`: a shallow commit is grafted as a root and destroys the
# connectivity `merge-base --is-ancestor` needs.
cmd_init_moved() {
    _nros_pin_require_env_baseline
    local path base_sha head_sha
    _nros_pin_gitlinks "$NROS_SUBMODULE_PIN_BASELINE" \
        | while IFS=$'\t' read -r path base_sha; do
            [ -n "$path" ] || continue
            head_sha="$(git ls-tree -r HEAD -- "$path" | awk '$2 == "commit" { print $3 }')"
            [ -n "$head_sha" ] || continue
            [ "$head_sha" != "$base_sha" ] || continue
            [ ! -e "$path/.git" ] || continue
            echo "  pin moved in $path (${base_sha:0:12} -> ${head_sha:0:12}); initialising"
            git submodule update --init --filter=tree:0 "$path" \
                || git submodule update --init "$path" \
                || true
        done
}

# The baseline pin is by definition the commit BEFORE the submodule's tip,
# which a shallow submodule clone never has. UNSHALLOW, not `--depth=1 <sha>`:
# a shallow fetch grafts the sha as a root and `merge-base` then finds no path
# for a clean fast-forward (issue 1476).
cmd_deepen() {
    _nros_pin_require_env_baseline
    local path sha
    _nros_pin_gitlinks "$NROS_SUBMODULE_PIN_BASELINE" \
        | while IFS=$'\t' read -r path sha; do
            [ -n "$path" ] || continue
            [ -e "$path/.git" ] || continue
            git -C "$path" cat-file -e "${sha}^{commit}" 2>/dev/null && continue
            echo "  deepening $path for $sha"
            git -C "$path" fetch --no-tags --quiet --unshallow 2>/dev/null \
                || git -C "$path" fetch --no-tags --quiet origin "$sha" 2>/dev/null \
                || true
        done
}

# Issue 3031 — the LOCAL gate lane's half of `init-moved` + `deepen`.
#
# The hosted lanes run those two steps before `check fast`; `just ci gate` ran
# neither, so on a gate host that never initialised a submodule a PR moving
# its pin reached `submodule-pins` with no object store. The check then said
# NOT VERIFIED (issue 1043's third outcome, correctly) and the gate harness
# turned that ledger skip into a FAIL, so a correct fast-forward read as red.
#
# Only the pins that MOVED are touched, as in CI, so a change that moves none
# costs nothing and needs no network. A commit missing from the store is
# fetched from the URL the commit under test's `.gitmodules` names, by sha:
# that is how a pin that moved onto a fork (the xrce agent's pin that filed this issue) is found from a
# store cloned from the old URL. Nothing here writes git config: `git submodule
# sync` would rewrite the URL in the config every linked worktree shares.
#
# Never a verdict and never fatal: whatever cannot be provided is still
# reported by the pin check itself, as NOT VERIFIED with its remedy.
cmd_provide_moved() {
    local baseline path base_sha head_sha name url sha
    baseline="${NROS_SUBMODULE_PIN_BASELINE:-}"
    if [ -z "$baseline" ] && ! baseline="$(nros_pin_baseline_resolve HEAD)"; then
        echo "pin-baseline: no baseline for this checkout; moved pins not provided"
        return 0
    fi
    _nros_pin_gitlinks "$baseline" \
        | while IFS=$'\t' read -r path base_sha; do
            [ -n "$path" ] || continue
            head_sha="$(git ls-tree -r HEAD -- "$path" | awk '$2 == "commit" { print $3 }')"
            [ -n "$head_sha" ] || continue
            [ "$head_sha" != "$base_sha" ] || continue
            name="$(git config --blob HEAD:.gitmodules --get-regexp '^submodule\..*\.path$' 2>/dev/null \
                | awk -v p="$path" '$2 == p { sub(/^submodule\./, "", $1); sub(/\.path$/, "", $1); print $1; exit }')"
            url=""
            [ -z "$name" ] || url="$(git config --blob HEAD:.gitmodules "submodule.$name.url" 2>/dev/null)"
            echo "  pin moved in $path (${base_sha:0:12} -> ${head_sha:0:12})"
            if [ ! -e "$path/.git" ]; then
                git submodule update --init --filter=tree:0 -- "$path" \
                    || git submodule update --init -- "$path" \
                    || true
            fi
            [ -e "$path/.git" ] || continue
            if [ "$(git -C "$path" rev-parse --is-shallow-repository 2>/dev/null)" = true ]; then
                git -C "$path" fetch --no-tags --quiet --unshallow ${url:+"$url"} 2>/dev/null || true
            fi
            for sha in "$base_sha" "$head_sha"; do
                git -C "$path" cat-file -e "${sha}^{commit}" 2>/dev/null && continue
                [ -n "$url" ] || break
                echo "    fetching ${sha:0:12} from $url"
                git -C "$path" fetch --no-tags --quiet --filter=tree:0 "$url" "$sha" 2>/dev/null \
                    || git -C "$path" fetch --no-tags --quiet "$url" "$sha" 2>/dev/null \
                    || true
            done
        done
    return 0
}

# Sourced (by submodule-pins-check.sh) for the function; executed for a verb.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    case "${1:-}" in
        resolve) nros_pin_baseline_resolve "${2:-HEAD}" ;;
        provide) cmd_provide ;;
        init-moved) cmd_init_moved ;;
        deepen) cmd_deepen ;;
        provide-moved) cmd_provide_moved ;;
        *)
            echo "usage: $0 resolve|provide|init-moved|deepen|provide-moved" >&2
            exit 2
            ;;
    esac
fi
