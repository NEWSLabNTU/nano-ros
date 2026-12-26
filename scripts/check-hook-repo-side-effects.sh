#!/usr/bin/env bash
# A git hook, and everything it reaches, must leave the invoking repository
# byte-identical — issues 0986, 0988.
#
# THE RULE
#
#   A script reachable from a git hook must not modify the invoking repository —
#   not its config, not its index, not its object store, not the mtime of a
#   tracked file — whatever git puts in the environment.
#
# The rule says "a script", not "a shell script". This gate read only
# `scripts/**/*.sh` and `.githooks/*` until 2026-09-08, so a PYTHON gate that
# built a throwaway repository was outside its reach entirely — the 0196 shape
# (a gate narrower than the rule it enforces), noted in issue 1229's "Not done
# here" and closed here. Measured at the time of widening, over the 251 tracked
# Python files under `scripts/`: four build a repository, and all four were
# DIRTY under a hook environment, including the one that cleared by hand. Both
# languages are enumerated below, run through their own interpreter, and
# credited by the same identifier — `nros_clear_inherited_git_env`, which now
# has a Python spelling in `scripts/lib/git_hook_env.py` beside the shell one.
#
# The enumeration is still `scripts/**` + `.githooks/*`, and that boundary was
# measured rather than assumed: no `tests/*.sh` (0 of 17), no `just` recipe body
# and no workflow `run:` block anywhere in the tree builds a repository. A gate
# tier reaches those through a script, and the script is what is checked here.
#
# WHY IT NEEDS A GATE AND NOT JUST A FIX
#
# 0986 was three scripts building throwaway repositories in their selftests. An
# inherited `GIT_DIR` overrides BOTH a path argument and `git -C`, so the
# selftests ran against the CALLER's repo: `git init "$tmp/work"` wrote
# `core.bare = true` into it, and `update-index --add --cacheinfo 160000,...`
# staged a gitlink carrying a deliberately invalid sha. The hook whose job is
# refusing bad submodule pins was staging one.
#
# Three properties made it invisible to every check this repo had:
#
#   1. It does not reproduce by hand. An interactive shell has no GIT_DIR, so
#      `bash .githooks/pre-push` passes and only git running it does damage.
#   2. It is self-masking. Run 1 sets core.bare=true; from run 2 the hook dies
#      at `rev-parse --show-toplevel` BEFORE reaching the selftests, so the
#      symptom presents as a broken repository rather than a bad script.
#   3. A selftest cannot catch it, because the selftests ARE the thing that
#      misbehaves — and they redirect to /dev/null and return a status.
#
# So the only thing that can catch it is running the code under the environment
# git actually supplies, against a repository whose every byte is known. That is
# this gate.
#
# WHICH ENVIRONMENT, MEASURED
#
# On git 2.34.1, an ordinary `git push` from an ordinary checkout hands the hook
# only `GIT_PREFIX=` — which is why "git always sets GIT_DIR" is the wrong
# reason to believe this matters. What actually sets it:
#
#   push from a LINKED WORKTREE          GIT_DIR=<common>/.git/worktrees/<name>
#   git --git-dir=X --work-tree=Y push   GIT_DIR + GIT_WORK_TREE
#   a caller that already exported it    GIT_DIR inherited unchanged
#
# A linked worktree is the normal shape for the parallel agent sessions this
# repo runs, and `$GIT_DIR/index` there IS that worktree's live index. Both
# shapes are exercised below, because they do DIFFERENT damage: with
# GIT_WORK_TREE also set, `git init` writes `core.worktree`; without it, it
# writes `core.bare = true`, which is the one 0986 measured.
#
# WHAT IS ASSERTED, AND WHAT IS NOT
#
# Every repository this gate makes an assertion about is one it BUILT, so it can
# be compared byte-for-byte including mtimes, and so a difference can only have
# come from the thing being probed.
#
# That second half was missing until issue 1465. A hook resolves its repository
# from the WORKING DIRECTORY once it has cleared the inherited environment — the
# hook's own first act, and the whole point of 0986 — so the cwd repo, not the
# env-named one, is where a hook's damage actually lands. This gate used to
# supply the REAL worktree as that cwd and assert on `git rev-parse --git-path
# config`, which in every linked worktree resolves to the MAIN checkout's
# `.git/config` (issue 1336): one file shared by every agent session in this
# repository. The premise written beside it, "nothing else writes it", is false
# here — `just setup-hooks` writes three builtins into exactly that file, and
# this repo runs parallel agent sessions by design. Measured 2026-09-23: the
# gate went red mid-campaign and passed solo on the same commit ten minutes
# later, reporting 0986 — "it is live right now" — about a second terminal.
# That is worse than a flake: 0986 is the class where a hook corrupts a real
# repository, and a gate that cries it falsely teaches everyone to ignore the
# one message that means it.
#
# So the cwd is now a repository this gate owns too: a `--local --shared` clone
# of this checkout, built per run into the victim directory, with the working
# tree's uncommitted tracked edits overlaid so the gate probes the scripts you
# are EDITING and not the ones at HEAD. Measured: 0.69 s to build, 0.40 s to
# snapshot, against a hook run that costs 20 s — and the assertion gets STRONGER
# rather than weaker, because the whole repository is compared byte for byte
# (config, index, object store, every mtime) instead of one file's sha1.
#
# What is still out of reach, said plainly: the per-script probes below run with
# the real worktree as their cwd, so a script that ignored its environment and
# wrote to its cwd's repository is not caught there. That was equally true
# before — the old config assertion was sampled once, after those probes had all
# finished — and giving each of ~50 probes its own clone would cost ~75 s on a
# gate that costs 45. The cwd arm is covered where 0986 actually happened: the
# hook.
#
# The hook's `just check fast` arm is skipped: it is deliberately about the
# caller's repo, and running it here would recurse into this gate forever.
# "Separately gated" was written here and was NOT true until issue 2186: the
# lane's gates could rewrite tracked files and nothing asked. A write there
# happens only when a host's tools disagree with the committed bytes
# (`check-abi-bindings` on libclang 23), which no probe of a clone built here
# would reproduce, so the guard lives where the writes do: the lane runner
# (`scripts/build/gate-lane.sh`) snapshots every tracked file's
# content before and after the fan-out and fails on any change.
set -uo pipefail
cd "$(dirname "$0")/.."

# This gate runs inside `check fast`, which the hook itself runs — so it can be
# reached with the very environment it is testing for. Clear ours; the hostile
# environments below are handed to CHILDREN explicitly.
# shellcheck source=scripts/lib/git-hook-env.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")/lib" && pwd)/git-hook-env.sh"
nros_clear_inherited_git_env
# shellcheck source=scripts/lib/grep-q.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")/lib" && pwd)/grep-q.sh"
# shellcheck source=scripts/lib/deadline.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")/lib" && pwd)/deadline.sh"

REPO="$PWD"
HOOK=".githooks/pre-push"
# The two spellings of the clearing helper. Both name the hazard in their own
# prose, so both match the marker below and both are excluded from it — the
# helper is what a match is told to CALL.
LIB="scripts/lib/git-hook-env.sh"
LIB_PY="scripts/lib/git_hook_env.py"
CLEAR_FN="nros_clear_inherited_git_env"

fail=0
bad() { echo "  FAIL  $1" >&2; fail=1; }
ok()  { echo "  ok    $1"; }

# ---------------------------------------------------------------------------
# The static half: a script that builds a throwaway repo must clear first.
# ---------------------------------------------------------------------------
#
# `git init` is the marker, not `git add`/`git commit`: plenty of scripts here
# operate on the real repo on purpose, and `git init` is the one invocation that
# is only ever about a repository the script is CREATING. Every 0986 offender
# has one. Text in, verdict out, so the selftest can feed it synthetic input.
#
# TWO spellings, because a language that does not write command lines as text
# does not write `git init` either. Python spells it `["git", "init", …]` or
# `git(tmp, "init", …)`, and the shell pattern alone found 0 of the 4 real
# Python offenders — a naive port of this check would have reported a clean
# sweep over the very files that measured DIRTY. The second alternative is
# "a line naming git that also carries `init` as a QUOTED ARGUMENT", which is
# narrow enough to leave prose alone: measured over the 251 tracked Python
# files it matches exactly those 4, and over the 240 shell files it adds
# nothing to what the first alternative already found. It also does not fire on
# `git submodule update --init`, which appears in four gates' user-facing
# advice — `--init` is not a quoted `init` token.
#
# What it deliberately does NOT flag: a script that runs git READ-ONLY against
# the repository (106 of the 251 Python files invoke git; 4 create one). Reading
# the wrong repository under an inherited GIT_DIR is a correctness bug and worth
# clearing for, but it is not a repository side effect, and a marker that fired
# on all 106 would be a gate nobody could keep green.
#
# needs_clear: 0 = builds a throwaway repo, 1 = does not.
NEEDS_CLEAR_ERE='(^|[^-[:alnum:]])git[[:space:]]+init([[:space:]]|$)|git.*['"'"'"]init['"'"'"]'
needs_clear() {
    nros_grep_q -E -- "$NEEDS_CLEAR_ERE"
}
# has_clear: 0 = calls the shared clearing helper.
has_clear() { nros_grep_q -- "$CLEAR_FN"; }

# how_to_clear <file> — the fix, in the language of the file that needs it.
#
# ONE identifier in both, deliberately. Crediting "the file pops some GIT_
# variables" is what let `check-box-sync-covers-tracked-source.py` clear four of
# git's sixteen names and still leak `GIT_OBJECT_DIRECTORY` into a victim's
# object store; the helper asks `git rev-parse --local-env-vars`, so the list
# cannot be a subset and cannot drift.
how_to_clear() {
    case "$1" in
        *.py) printf '%s' "            sys.path.insert(0, os.path.join(ROOT, \"scripts\", \"lib\"))
            from git_hook_env import $CLEAR_FN
            $CLEAR_FN()" ;;
        *) printf '%s' "            . \"\$(cd \"\$(dirname \"\${BASH_SOURCE[0]}\")/…/lib\" && pwd)/git-hook-env.sh\"
            $CLEAR_FN" ;;
    esac
}

# files_matching <ERE> <file>... — the files whose text matches, in argument
# order, from ONE `grep -l` (phase-489 W5). Asking per file cost a fork per
# file — 746 scripts here and 345 CLI sources below, four or five greps each
# for the latter — which was most of this gate's static half. A grep error
# (rc >= 2) is fatal, as it is in `nros_grep_q`: no conclusion from a grep that
# did not run (issue 0726). No files => no output, never a grep on stdin.
files_matching() {
    local pat="$1" rc=0 out
    shift
    [ "$#" -gt 0 ] || return 0
    out="$(grep -lE -- "$pat" "$@")" || rc=$?
    if [ "$rc" -ge 2 ]; then
        echo "FATAL: grep failed (rc=$rc) searching for: $pat" >&2
        echo "       This is a TOOL failure, not a finding (issue 0726)." >&2
        exit 2
    fi
    [ -z "$out" ] || printf '%s\n' "$out"
}

# The candidates `needs_clear` would accept, from one grep over the listed
# scripts that exist (the per-file loop skipped a missing one the same way).
scan_existing() {
    local f
    local -a have=()
    while IFS= read -r f; do
        [ -f "$f" ] && have+=("$f")
    done
    files_matching "$1" ${have[@]+"${have[@]}"}
}

echo "check-hook-repo-side-effects: every throwaway-repo builder clears first"
# Taken before the loop so a grep error stops the gate here (`|| exit`), as
# `nros_grep_q` did, rather than inside a process substitution.
candidates="$(git ls-files 'scripts/*.sh' 'scripts/**/*.sh' 'scripts/*.py' 'scripts/**/*.py' '.githooks/*' \
    | scan_existing "$NEEDS_CLEAR_ERE")" || exit 2
hazardous=()
while IFS= read -r f; do
    [ -n "$f" ] || continue
    [ "$f" = "$LIB" ] && continue
    [ "$f" = "$LIB_PY" ] && continue
    hazardous+=("$f")
    if has_clear < "$f"; then
        ok "$f clears the inherited git environment"
    else
        bad "$f builds a repository with \`git init\` and never calls $CLEAR_FN.
        An inherited GIT_DIR makes that \`git init\` rewrite the CALLER's
        repository instead of building a temp one (issue 0986). Add:
$(how_to_clear "$f")"
    fi
done <<< "$candidates"

if [ "${#hazardous[@]}" -eq 0 ]; then
    bad "no script matched \`git init\` at all — the enumeration is broken,
        and a check that examines nothing reports OK over nothing."
fi

# ---------------------------------------------------------------------------
# The CLI's Rust: every `git` it spawns goes through ONE helper — issue 1659.
# ---------------------------------------------------------------------------
#
# The rule above reached `scripts/` and `.githooks/`, and the `nros` CLI is
# what those scripts and every `just` recipe RUN — so a hook, or `git bisect
# run`, hands it the same environment. Its `source_stamp::git` did not clear
# it: under an inherited `GIT_DIR` the play_launch pin read the SUPERPROJECT's
# HEAD and `nros configure` refused 25 consecutive bisect steps; and the store
# provisioner's `git init <store dir>` is 0986's exact hazard in Rust.
#
# Wider than "builds a repository" on purpose: in the CLI a WRONG READ is the
# defect that was measured, so the rule is about every spawn. Two shapes:
#
#   * `Command::new("git")` / `Command::new(git_program())` — refused outright
#     outside the helper. The spelling is `nros_git_command(..)`.
#   * an argv runner (`&["git", …]` / `vec!["git", …]`) — the file must route
#     its runner through `nros_clear_inherited_git_env`, the identifier this
#     gate credits in every language.
CLI_GIT_HELPER="packages/tooling/nros-build-paths/src/git_env.rs"
# cli_git_offences — Rust text in, offending lines out (empty = clean).
cli_git_offences() {
    local text
    text="$(cat)"
    # A `//` comment that NAMES the forbidden spelling is prose, not a spawn.
    printf '%s\n' "$text" \
        | grep -nE 'Command::new\((std::ffi::OsStr::new\()?"git"\)|Command::new\(git_program\(\)\)' \
        | grep -vE '^[0-9]+:[[:space:]]*//' || true
    if nros_grep_q -E '(&|vec!)\[[[:space:]]*"git",' <<<"$text" \
        && ! nros_grep_q -- "$CLEAR_FN" <<<"$text"; then
        printf '%s\n' "$text" | grep -nE '(&|vec!)\[[[:space:]]*"git",' | head -1
    fi
}
# Negative control first: a probe that cannot fire would report the sweep below
# as clean over any tree.
if [ -z "$(printf 'let o = Command::new("git").output();\n' | cli_git_offences)" ] \
   || [ -z "$(printf 'sh(&["git", "init", d]);\n' | cli_git_offences)" ] \
   || [ -n "$(printf 'sh(&["git", "init", d]);\nfn r(c: &mut Command) { %s(c); }\n' "$CLEAR_FN" | cli_git_offences)" ]; then
    bad "cli_git_offences failed its own negative control — the CLI sweep below proves nothing."
fi
echo "check-hook-repo-side-effects: every git the CLI spawns clears the inherited environment"
# Only a file naming `"git"` or `git_program()` can hold an offence — every
# shape `cli_git_offences` matches contains one of the two — and those files are
# exactly what `cli_git_files` counts, so one grep picks the files to examine.
cli_candidates="$(git ls-files 'packages/cli/*.rs' 'packages/cli/**/*.rs' ':!packages/cli/third-party' ':!packages/cli/testing_workspaces' \
    | scan_existing '"git"|git_program\(\)')" || exit 2
cli_git_files=0
cli_git_bad=0
while IFS= read -r f; do
    [ -n "$f" ] || continue
    [ "$f" = "$CLI_GIT_HELPER" ] && continue
    cli_git_files=$((cli_git_files + 1))
    hits="$(cli_git_offences < "$f")"
    [ -z "$hits" ] && continue
    cli_git_bad=$((cli_git_bad + 1))
    bad "$f spawns git without the shared helper (issue 1659):
$(printf '%s\n' "$hits" | sed 's/^/            /')
        Spawn it as \`nros_git_command(\"git\")\` (from $CLI_GIT_HELPER), or route
        an argv runner through \`$CLEAR_FN\`."
done <<< "$cli_candidates"
if [ "$cli_git_files" -eq 0 ]; then
    bad "no CLI Rust file names git at all — the CLI enumeration is broken."
elif [ "$cli_git_bad" -eq 0 ]; then
    ok "$cli_git_files CLI Rust file(s) name git; every spawn goes through the helper"
fi

# ---------------------------------------------------------------------------
# The CLI's BUILD TOOLS clear it too — issue 3164.
# ---------------------------------------------------------------------------
#
# `cmake`, `west` and `cargo` run git underneath (west's manifest import, a
# CMake `FetchContent`, a build script's version probe), so the 1659 hazard
# reached them one process further down: under `git bisect run`, or from a
# hook in a linked worktree, `nros build` handed west the caller's `GIT_DIR`
# and west failed with "cannot import contents of west.yml". A variable
# program goes through `Handoff` (`builder/handoff.rs`), which clears; a
# LITERAL build tool must be spawned as `build_tool_command("<tool>")`, or
# carry `nros_clear_inherited_git_env` on the same line (a crate without
# nros-cli-core). Shipped crate sources only (`*/src/`): an integration test is
# not something `nros` runs.
CLI_BUILD_TOOL_RE='Command::new\("(cmake|west|cargo|ninja|make|meson|idf\.py|pio)"\)'
# cli_build_tool_offences — Rust text in, offending lines out (empty = clean).
cli_build_tool_offences() {
    grep -nE "$CLI_BUILD_TOOL_RE" \
        | grep -vE '^[0-9]+:[[:space:]]*//' \
        | grep -v -- "$CLEAR_FN" || true
}
if [ -z "$(printf 'let o = Command::new("west").status();\n' | cli_build_tool_offences)" ] \
   || [ -n "$(printf 'let c = %s(&mut Command::new("cargo"));\n' "$CLEAR_FN" | cli_build_tool_offences)" ] \
   || [ -n "$(printf 'let c = build_tool_command("cmake");\n' | cli_build_tool_offences)" ]; then
    bad "cli_build_tool_offences failed its own negative control — the sweep below proves nothing."
fi
echo "check-hook-repo-side-effects: every build tool the CLI spawns clears the inherited environment"
cli_tool_candidates="$(git ls-files 'packages/cli/*/src/*.rs' 'packages/cli/*/src/**/*.rs' ':!packages/cli/third-party' ':!packages/cli/testing_workspaces' \
    | scan_existing "$CLI_BUILD_TOOL_RE")" || exit 2
cli_tool_bad=0
while IFS= read -r f; do
    [ -n "$f" ] || continue
    hits="$(cli_build_tool_offences < "$f")"
    [ -z "$hits" ] && continue
    cli_tool_bad=$((cli_tool_bad + 1))
    bad "$f spawns a build tool with the caller's git environment (issue 3164):
$(printf '%s\n' "$hits" | sed 's/^/            /')
        Spawn it as \`crate::builder::handoff::build_tool_command(\"<tool>\")\`, or
        pass it through \`$CLEAR_FN\` on the same line."
done <<< "$cli_tool_candidates"
# The positive count: the helper must actually be what the builder uses, or
# an empty sweep would read as clean over a CLI that spawns no tool at all.
nros_git_grep cli_tool_counts -c 'build_tool_command(' -- 'packages/cli/nros-cli-core/src'
cli_tool_uses="$(awk -F: '{n += $NF} END {print n + 0}' <<<"$cli_tool_counts")"
if [ "$cli_tool_uses" -eq 0 ]; then
    bad "no build_tool_command( in nros-cli-core — the build-tool helper is gone or renamed."
elif [ "$cli_tool_bad" -eq 0 ]; then
    ok "$cli_tool_uses build-tool spawn(s) through build_tool_command; no literal tool spawn keeps the caller's git environment"
fi

# ---------------------------------------------------------------------------
# The dynamic half: run them, and compare the victim byte for byte.
# ---------------------------------------------------------------------------

# snapshot <dir> — every path, type, size, mtime and content hash under <dir>.
#
# `find` over a temp tree we built; there is no git index to consult here, which
# is the case `check-no-tracked-file-find` exempts by construction.
#
# `PROBE_GIT_ONLY`, when set, names a checkout under <dir> and narrows the
# snapshot to that checkout's REPOSITORY: its git dir, byte for byte, and its
# tracked content as `git status` sees it. The `tmpdir` shape needs that
# narrower subject: running a checkout's own scripts legitimately writes
# untracked output into it (`__pycache__/`, `build/check-skips/`), and issue
# 2240's damage is git state (refs, HEAD, index, config) and tracked files.
snapshot() {
    if [ -n "${PROBE_GIT_ONLY:-}" ]; then
        (
            # Read-only throughout: `--no-optional-locks` keeps `status` from
            # refreshing the index's stat cache, and the index is compared by
            # CONTENT (`ls-files -s`), since its raw bytes and the git dir's
            # mtimes move under any read and would report the probe itself.
            cd "$1/$PROBE_GIT_ONLY" || return 1
            # The git dir and its index are ASKED of git, never modelled
            # (issue 1336, `check-git-dir-layout-assumptions`).
            local gd ix
            gd="$(git rev-parse --absolute-git-dir 2>/dev/null)" || return 1
            ix="$(git rev-parse --path-format=absolute --git-path index 2>/dev/null)" || return 1
            find "$gd" -type f ! -path "$ix" -print0 2>/dev/null | LC_ALL=C sort -z \
                | xargs -0 -r sha1sum 2>/dev/null | LC_ALL=C sort
            git --no-optional-locks ls-files -s 2>&1 | sha1sum
            git --no-optional-locks status --porcelain --untracked-files=no 2>&1
        )
        return
    fi
    (
        cd "$1" || return 1
        find . -printf '%P\t%y\t%s\t%T@\n' 2>/dev/null | LC_ALL=C sort
        find . -type f -print0 2>/dev/null | LC_ALL=C sort -z \
            | xargs -0 -r sha1sum 2>/dev/null | LC_ALL=C sort
    )
}

# build_victim <dir> — a repo shaped like the one 0986 measured on: a separate
# gitdir with `core.worktree` set and NO `bare` key, plus a linked worktree.
build_victim() {
    local d="$1"
    mkdir -p "$d/tree" "$d/gitdir" || return 1
    (
        set -e
        export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t
        export GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
        git init -q --separate-git-dir="$d/gitdir" "$d/tree"
        git -C "$d/tree" config user.name t
        git -C "$d/tree" config user.email t@t
        printf 'victim\n' > "$d/tree/file.txt"
        git -C "$d/tree" add file.txt
        git -C "$d/tree" commit -qm init
        git -C "$d/tree" worktree add -q -b linked "$d/linked"
    ) >/dev/null 2>&1
}

# build_checkout <dir> — a checkout of THIS repository that only this gate can
# write, for probing the arm of the rule that is about the WORKING DIRECTORY.
#
# A hook clears the inherited git environment as its first act, so from that
# line on every git command in it resolves from the cwd. Handing it the real
# worktree made the developer's own repository the assertion subject, which is
# issue 1465: in a linked worktree the config it then compared is the MAIN
# checkout's, shared by every agent session here, so any concurrent session's
# `just setup-hooks` read as 0986 going off.
#
# `--local --shared` so the objects are not copied, then a full checkout rather
# than a sparse list, because a sparse list is an authored set of the paths the
# hook happens to reach today and would drift silently toward "the stage that
# needed that directory never ran". Measured: 0.69 s and 105 MB, against a hook
# run of 20 s.
#
# The working tree's uncommitted tracked edits are then overlaid, so the gate
# probes the scripts you are EDITING. Without that it would probe HEAD's copies
# and report on code nobody is about to push — the museum-binary shape, in the
# one gate whose whole job is to be believed. `status --porcelain` afterwards
# settles the index's stat cache, so a later read-only `git` in the hook cannot
# write it back and read as a side effect.
#
# `--no-renames` on that diff is load-bearing (issue 1584). With rename
# detection on — the default — `--name-only` prints a rename's DESTINATION
# only, so the loop below copies the new path in and never learns to delete the
# old one. The clone then holds BOTH, and an uncommitted `git mv` of an issue
# into `docs/issues/archived/` makes the hook's duplicate-id check fire on a
# duplicate that exists nowhere but inside this probe — telling the developer
# to renumber a perfectly good issue. `--no-renames` lists both paths, which is
# what the `rm -f` arm was written for.
#
# `build_checkout <dir> clone` builds the same owned repository with its index
# but NO working tree (#6501), for the `@clone` token. The self-test's
# offenders are scripts this gate writes, and what they damage is git state
# (config, refs), so they need a repository the cwd resolves to, not 18k
# checked-out files: on a slow disk the three full checkouts the negative
# control built spent a 900 s budget before the first real probe started.
# Measured on 118: 1.2 s and 191 MB per full checkout, 0.1 s and 3 MB without.
build_checkout() {
    local d="$1" mode="${2:-full}" f
    (
        set -e
        git clone --local --shared --no-checkout -q "$REPO" "$d"
        # The clone's `origin` is $REPO, so its `origin/main` would be
        # $REPO's LOCAL `main`, which in a linked worktree is whatever that
        # branch last pointed at: 4743 commits behind on the host that found
        # this. A subject that asks `origin/main` what the branch changed
        # (the island-snapshot gate, the changelog audit) then answered for
        # thousands of commits nobody on this branch wrote, and spent most of
        # this gate's time doing it. Give the clone $REPO's own view of its
        # upstream. The objects are shared, so this copies refs only.
        git -C "$d" fetch -q --no-tags --no-recurse-submodules "$REPO" '+refs/remotes/origin/*:refs/remotes/origin/*'
        if [ "$mode" = clone ]; then
            git -C "$d" read-tree HEAD
        else
            git -C "$d" checkout -q
        fi
    ) >/dev/null 2>&1 || return 1
    [ "$mode" = clone ] && return 0
    while IFS= read -r f; do
        [ -n "$f" ] || continue
        if [ -e "$REPO/$f" ]; then
            mkdir -p "$d/$(dirname "$f")" && cp -p "$REPO/$f" "$d/$f"
        else
            rm -f "$d/$f"
        fi
    done < <(git -C "$REPO" diff --no-renames --name-only HEAD 2>/dev/null)
    git -C "$d" status --porcelain >/dev/null 2>&1
    return 0
}

# run_probe <shape> <cwd> <cmd…>
#
# Runs <cmd> with the hook environment of <shape> pointed at a freshly built
# victim, and prints CLEAN/DIRTY plus the diff. Exit status of <cmd> is
# deliberately IGNORED: the assertion is about side effects, and a script run
# outside the tree it expects will legitimately refuse.
#
# <cwd> may be the token `@checkout`, which means "run this inside a checkout
# this gate owns, built INSIDE the victim directory" — so the one snapshot
# covers the environment-named repository AND the cwd-named one, and neither is
# anybody else's (issue 1465).
# `@clone` is the same owned repository without a working tree (#6501), for
# the self-test's own offenders; every probe of a REAL script keeps `@checkout`.
#
# stdout: `CLEAN` or `DIRTY\n<diff>`. The probed command's own output goes to
# $PROBE_LOG and its status to the first line of $PROBE_RC_FILE — through files
# rather than variables because callers read the verdict with `$(…)`, and a
# variable set inside a command substitution dies with its subshell.
#
# Every probe is BOUNDED (issue 2669). A probe that runs past its budget is
# killed and reported as `TIMEOUT`, which every caller turns into a FAIL naming
# the script and the shape. It is never a skip: a probe that did not finish
# asserted nothing, and on a loaded host that is exactly the run whose answer
# nobody would otherwise see. The budget is `PROBE_BUDGET` seconds when the
# caller sets it (the hook run below does), and `PROBE_TIMEOUT` otherwise.
# `NROS_HOOK_PROBE_TIMEOUT` overrides the default for a host known to be slow;
# it changes where the line is drawn, never whether a slow probe fails.
#
# Each probe also writes its wall time to $PROBE_TIME_FILE, as
# `<total> <build> <run>` in seconds: the whole probe, the part spent building
# its victim and owned checkout, and the part spent running the subject. The
# verdict lines print it, so a slow run says where its time went.
#
# The gate as a whole has a deadline too, `NROS_HOOK_GATE_BUDGET` seconds from
# its start (default 900). A probe never gets more than the time left before
# it, and a probe that starts after it is TIMEOUT at once. 82 probes at 120 s
# each could otherwise run past the CI job's 40-minute limit, and a job the
# runner cancels names no probe at all, which is what issue 2669 measured.
#
# GitHub #7860 -- both are IDLE-host numbers, and both scale by how contended
# the host is now: `scripts/lib/host_contention.py`, a fixed probe's wall time
# over its CPU time, clamped to [1, 4]. On a 4-core host at load 20-25 from
# other tenants the gate ran 957-1074 s of wall for 136-183 s of CPU, and
# probes were killed at 120 s that pass in seconds idle. The factor is measured
# at the start and again before a probe once a minute has passed, and a
# budget only grows with it. Scaled, a budget is still finite: a probe that
# hangs is still killed. The factor is named on the opening line, on every
# TIMEOUT (the factor that probe's budget ran at), and on the final OK or
# FAILED (the largest any pass reached); a CLEAN or DIRTY probe line does not
# carry it, since its budget did not decide it.
# The gate's scaled budget never passes `NROS_HOOK_GATE_BUDGET_MAX` (2100 s),
# so it stays inside a CI job's 40-minute limit.
PROBE_TIMEOUT="${NROS_HOOK_PROBE_TIMEOUT:-120}"
GATE_BUDGET="${NROS_HOOK_GATE_BUDGET:-900}"
GATE_BUDGET_MAX="${NROS_HOOK_GATE_BUDGET_MAX:-2100}"
HOST_CONTENTION="$(dirname "${BASH_SOURCE[0]}")/lib/host_contention.py"
# Every scratch file and directory below, and every one a probed script or
# the self-test's offenders make, lands under one root that the EXIT trap
# removes. Several are made in subshells or by probes that are killed, so no
# per-site cleanup could reach them all, and the gate harness fails a gate
# that leaves anything in its TMPDIR.
HOOK_GATE_SCRATCH="$(mktemp -d)"
export TMPDIR="$HOOK_GATE_SCRATCH"
PROBE_LOG="$(mktemp)"
PROBE_RC_FILE="$(mktemp)"
PROBE_TIME_FILE="$(mktemp)"
trap 'rm -f "$PROBE_LOG" "$PROBE_RC_FILE" "$PROBE_TIME_FILE"; rm -rf "$HOOK_GATE_SCRATCH"' EXIT

# now_ms — wall clock in milliseconds. `EPOCHREALTIME` is bash 5; the `date`
# arm keeps an older bash working.
now_ms() {
    if [ -n "${EPOCHREALTIME:-}" ]; then
        local t="${EPOCHREALTIME/[.,]/}"; echo "${t:0:${#t}-3}"
    else
        date +%s%3N
    fi
}

GATE_START_MS="$(now_ms)"
# CONTENTION_PCT -- the contention factor in hundredths (`2.35` -> 235), the
# largest measured so far; CONTENTION_AT_MS -- when it was last measured.
CONTENTION_PCT=100
CONTENTION_AT_MS=0
# measure_contention -- re-measure, keep the larger factor, and move the
# gate's deadline to match. A failed probe leaves the factor where it was.
measure_contention() {
    local f
    f="$(python3 "$HOST_CONTENTION" 2>/dev/null | awk '{printf "%d", $1 * 100}')"
    CONTENTION_AT_MS="$(now_ms)"
    if [ -n "$f" ] && [ "$f" -gt "$CONTENTION_PCT" ]; then
        CONTENTION_PCT="$f"
    fi
    local budget=$(( GATE_BUDGET * CONTENTION_PCT / 100 ))
    [ "$budget" -gt "$GATE_BUDGET_MAX" ] && budget="$GATE_BUDGET_MAX"
    [ "$budget" -lt "$GATE_BUDGET" ] && budget="$GATE_BUDGET"
    GATE_BUDGET_SCALED="$budget"
    GATE_DEADLINE_MS=$(( GATE_START_MS + budget * 1000 ))
}
# record_contention -- a pass runs in a background subshell, so the factor
# it reached is lost when it ends; it leaves it here for the final verdict.
record_contention() { echo "$CONTENTION_PCT" > "$HOOK_GATE_SCRATCH/contention.$BASHPID"; }
# contention_reached -- the largest factor any pass reached, into
# CONTENTION_PCT, for the final verdict.
contention_reached() {
    local f pct
    for f in "$HOOK_GATE_SCRATCH"/contention.*; do
        [ -f "$f" ] || continue
        read -r pct < "$f" || continue
        [ "$pct" -gt "$CONTENTION_PCT" ] && CONTENTION_PCT="$pct"
    done
}
# contention -- `x2.35`, for a verdict line.
contention() { printf 'x%d.%02d' "$(( CONTENTION_PCT / 100 ))" "$(( CONTENTION_PCT % 100 ))"; }
measure_contention
echo "check-hook-repo-side-effects: host contention $(contention): probe budget" \
    "$(( PROBE_TIMEOUT * CONTENTION_PCT / 100 )) s, gate budget ${GATE_BUDGET_SCALED} s"

# secs <ms> — `12.3s`.
secs() { printf '%d.%ds' "$(( $1 / 1000 ))" "$(( ($1 % 1000) / 100 ))"; }

# probe_time — the last probe's wall time, for a verdict line:
# `12.3s (build 1.1s, run 11.2s)`.
probe_time() {
    local total build run
    read -r total build run < "$PROBE_TIME_FILE" 2>/dev/null || { echo "time unknown"; return; }
    echo "$(secs "$total") (build $(secs "$build"), run $(secs "$run"))"
}
# `TMPDIR_PROBE_REUSE`, when it names a directory that still holds a victim and
# an owned checkout, is used by the `tmpdir` shape instead of building both
# again: a full clone per probe cost ~3 s, i.e. +60 s over 20 scripts on a gate
# that sits on the fast line's critical path. Reuse is sound because a CLEAN
# probe leaves its subject byte-identical by definition; a DIRTY one deletes
# the directory, so the next probe builds afresh rather than inherit damage.
run_probe() {
    local shape="$1" cwd="$2"; shift 2
    local v before after rc reuse=0 t0 t1 t2
    local budget="${PROBE_BUDGET:-$PROBE_TIMEOUT}" left
    t0="$(now_ms)"
    if [ $(( t0 - CONTENTION_AT_MS )) -ge 60000 ]; then
        measure_contention
        t0="$(now_ms)"
    fi
    budget=$(( budget * CONTENTION_PCT / 100 ))
    [ "$budget" -lt 1 ] && budget=1
    printf '0 0 0\n' > "$PROBE_TIME_FILE"
    left=$(( (GATE_DEADLINE_MS - t0) / 1000 ))
    if [ "$left" -le 0 ]; then
        echo "TIMEOUT"
        echo "      [$shape] not started: the gate's ${GATE_BUDGET_SCALED} s budget (${GATE_BUDGET} s at host contention $(contention)) was already spent."
        return 0
    fi
    [ "$left" -lt "$budget" ] && budget="$left"
    if [ "$shape" = tmpdir ] && [ "$cwd" = "@checkout" ] && [ -n "${TMPDIR_PROBE_REUSE:-}" ] \
        && [ -e "$TMPDIR_PROBE_REUSE/checkout/.git" ]; then
        v="$TMPDIR_PROBE_REUSE"; reuse=1; cwd="$v/checkout"
    else
        v="$(mktemp -d)" || { echo "DIRTY"; echo "  mktemp failed"; return 0; }
        if ! build_victim "$v"; then
            echo "DIRTY"; echo "  could not build the victim repo"; rm -rf "$v"; return 0
        fi
    fi
    if [ "$cwd" = "@checkout" ] || [ "$cwd" = "@clone" ]; then
        local mode=full
        [ "$cwd" = "@clone" ] && mode=clone
        if ! build_checkout "$v/checkout" "$mode"; then
            echo "DIRTY"; echo "  could not build the owned checkout"; rm -rf "$v"; return 0
        fi
        cwd="$v/checkout"
    fi

    local -a env_args
    local PROBE_GIT_ONLY=""
    case "$shape" in
        # Issue 2240: no inherited git environment at all, but TMPDIR INSIDE
        # the checkout the script runs in, which the project's "temp files in
        # \`$project/tmp/\`" rule invites. A scratch repo whose \`.git\` is not
        # usable yet (or was broken on purpose) then DISCOVERS that checkout.
        # Needs \`@checkout\`: the repository at risk is the one holding TMPDIR.
        tmpdir)
            if [ "$cwd" != "$v/checkout" ]; then
                echo "DIRTY"; echo "  the tmpdir shape needs @checkout"; rm -rf "$v"; return 0
            fi
            PROBE_GIT_ONLY="checkout"
            mkdir -p "$cwd/tmp/probe-scratch"
            env_args=("TMPDIR=$cwd/tmp/probe-scratch")
            # The script under test is the owned checkout's copy, so the
            # repository its own path resolves to is the one being compared.
            local -a args=() a
            for a in "$@"; do args+=("${a/#@ROOT\//$cwd/}"); done
            set -- "${args[@]}"
            ;;
    esac
    # A reused checkout's "before" is the previous probe's "after": a CLEAN
    # probe records it below, nothing touches the checkout in between (the
    # scratch dir made above is untracked, which no snapshot reads), and a
    # DIRTY or killed probe deletes "$v", record included. It halves the
    # snapshots of the tmpdir pass, each a full `git status` of the checkout.
    # A write that lands after one probe's "after" is now caught at the next
    # probe, where before it fell between two snapshots unseen.
    if [ "$reuse" -eq 1 ] && [ -f "$v/snapshot-after" ]; then
        before="$(cat "$v/snapshot-after")"
    else
        before="$(snapshot "$v")"
    fi
    t1="$(now_ms)"
    case "$shape" in
        tmpdir) ;;
        # Exactly what git hands a hook on a push from a linked worktree — the
        # shape that actually occurs. GIT_WORK_TREE is deliberately ABSENT.
        worktree) env_args=(
            "GIT_DIR=$v/gitdir/worktrees/linked"
            "GIT_PREFIX=" ) ;;
        # The superset a `git --git-dir=… --work-tree=…` invocation and the
        # commit-family hooks produce.
        explicit) env_args=(
            "GIT_DIR=$v/gitdir"
            "GIT_WORK_TREE=$v/tree"
            "GIT_INDEX_FILE=$v/gitdir/index"
            "GIT_OBJECT_DIRECTORY=$v/gitdir/objects"
            "GIT_PREFIX=" ) ;;
        *) echo "DIRTY"; echo "  unknown shape $shape"; rm -rf "$v"; return 0 ;;
    esac

    # The subject's OWN skips are not this gate's. Under the nextest gate
    # harness (phase-543 W3) the gate is handed a skip ledger in
    # NROS_GATE_SKIP_LEDGER and fails when anything lands in it. The subject
    # runs inside a repo this probe built, with no submodules checked out, so
    # e.g. the pre-push hook's `submodule-pins` records NOT VERIFIED there on
    # every run. Inherited, that skip failed this gate on every host, and with
    # it every push. The verdict here is the byte-for-byte comparison below.
    if [ "$shape" = tmpdir ]; then
        # No inherited git environment in this shape, by definition, and no
        # ceiling the caller happened to have: the probe asks what the SCRIPT does.
        ( cd "$cwd" && "${NROS_DEADLINE[@]}" "$budget" env -u GIT_CEILING_DIRECTORIES -u GIT_DIR \
              -u GIT_WORK_TREE -u NROS_GATE_SKIP_LEDGER "${env_args[@]}" "$@" ) > "$PROBE_LOG" 2>&1
    else
        ( cd "$cwd" && "${NROS_DEADLINE[@]}" "$budget" env -u NROS_GATE_SKIP_LEDGER "${env_args[@]}" "$@" ) \
            > "$PROBE_LOG" 2>&1
    fi
    rc=$?
    t2="$(now_ms)"
    printf '%s\n' "$rc" > "$PROBE_RC_FILE"
    printf '%s %s %s\n' "$((t2 - t0))" "$((t1 - t0))" "$((t2 - t1))" > "$PROBE_TIME_FILE"

    # `timeout` exits 124 when it sent the TERM, and 137 when the TERM was
    # ignored and `--kill-after` sent the KILL. Either way the subject did not finish.
    if [ "$rc" -eq 124 ] || [ "$rc" -eq 137 ]; then
        echo "TIMEOUT"
        echo "      [$shape] still running after its ${budget} s budget (at host contention $(contention)), so it was killed."
        echo "      Its last output:"
        tail -n 8 "$PROBE_LOG" | sed 's/^/        /'
        rm -rf "$v"
        return 0
    fi
    after="$(snapshot "$v")"

    if [ "$before" = "$after" ]; then
        echo "CLEAN"
        if [ "$reuse" -eq 1 ]; then
            printf '%s' "$after" > "$v/snapshot-after"
            return 0
        fi
    else
        echo "DIRTY"
        diff <(printf '%s\n' "$before") <(printf '%s\n' "$after") | sed 's/^/      /' | head -40
    fi
    rm -rf "$v"
}

# ---------------------------------------------------------------------------
# Selftest — the negative control, on the normal path (check-gate-selftests).
# ---------------------------------------------------------------------------
#
# Both halves, both directions. Without this the gate could pass by examining
# nothing, which is the failure mode it exists to prevent one level up.
self_test() {
    local t verdict errs=0
    t="$(mktemp -d)" || return 1

    # --- static half, both directions -----------------------------------
    printf '#!/usr/bin/env bash\ngit init -q "$tmp/x"\n' > "$t/dirty.sh"
    printf '#!/usr/bin/env bash\n%s\ngit init -q "$tmp/x"\n' "$CLEAR_FN" > "$t/clean.sh"
    printf '#!/usr/bin/env bash\ngit status\n' > "$t/none.sh"
    needs_clear < "$t/dirty.sh" || { echo "  selftest: missed a \`git init\`" >&2; errs=1; }
    needs_clear < "$t/none.sh"  && { echo "  selftest: flagged a script with no \`git init\`" >&2; errs=1; }
    has_clear   < "$t/dirty.sh" && { echo "  selftest: saw a clear that is not there" >&2; errs=1; }
    has_clear   < "$t/clean.sh" || { echo "  selftest: missed the clearing call" >&2; errs=1; }

    # The same four questions in Python, because the shell spelling answered
    # `no` to all four for every Python file in the tree. `prose.py` is the
    # false positive that would make this widening unaffordable: four gates
    # print `git submodule update --init` as advice, and none of them builds a
    # repository.
    printf 'import subprocess\nsubprocess.run(["git", "init", "-q", tmp])\n' > "$t/dirty.py"
    printf 'from git_hook_env import %s\n%s()\nsubprocess.run(["git", "init", tmp])\n' \
        "$CLEAR_FN" "$CLEAR_FN" > "$t/clean.py"
    printf 'print("run: git submodule update --init packages/x")\n' > "$t/prose.py"
    needs_clear < "$t/dirty.py" || {
        echo "  selftest: missed a Python \`git init\` — this is the widening" >&2; errs=1; }
    needs_clear < "$t/prose.py" && {
        echo "  selftest: flagged \`git submodule update --init\` in prose" >&2; errs=1; }
    has_clear   < "$t/dirty.py" && { echo "  selftest: saw a clear that is not there" >&2; errs=1; }
    has_clear   < "$t/clean.py" || { echo "  selftest: missed the Python clearing call" >&2; errs=1; }
    # The batch path the scan actually takes (phase-489 W5): the same answers,
    # in argument order, and a grep error is fatal rather than "no match".
    case "$(files_matching "$NEEDS_CLEAR_ERE" "$t/dirty.sh" "$t/none.sh" "$t/clean.sh" \
                "$t/prose.py" "$t/dirty.py")" in
        "$t/dirty.sh"$'\n'"$t/clean.sh"$'\n'"$t/dirty.py") ;;
        *) echo "  selftest: files_matching disagrees with needs_clear" >&2; errs=1 ;;
    esac
    [ -z "$(files_matching "$NEEDS_CLEAR_ERE")" ] || {
        echo "  selftest: files_matching with no files read something" >&2; errs=1; }
    if ( files_matching "$NEEDS_CLEAR_ERE" "$t/does-not-exist" ) >/dev/null 2>&1; then
        echo "  selftest: files_matching passed a grep that could not read its file" >&2; errs=1
    fi

    # The Python helper the credit above is granted for. It has its own
    # negative control (does its fallback list still cover what this git calls
    # repository-local?), and a helper that clears a SUBSET is the defect this
    # widening measured, so it is run here rather than trusted.
    if ! python3 "$REPO/$LIB_PY" >/dev/null 2>&1; then
        echo "  selftest: $LIB_PY --self-test FAILED — the Python clearing helper" >&2
        echo "       does not hold, so every Python credit above is unearned:" >&2
        python3 "$REPO/$LIB_PY" 2>&1 | sed 's/^/         /' >&2
        errs=1
    fi

    # --- dynamic half, both directions ----------------------------------
    # An offender in miniature: 0986's two damage sites, verbatim in shape.
    cat > "$t/offender.sh" <<'EOF'
#!/usr/bin/env bash
tmp="$(mktemp -d)"
git init -q "$tmp/work" >/dev/null 2>&1
git -C "$tmp/work" update-index --add --cacheinfo \
    "160000,0123456789abcdef0123456789abcdef01234567,dep" >/dev/null 2>&1
rm -rf "$tmp"
exit 0
EOF
    verdict="$(run_probe worktree "$t" bash "$t/offender.sh")"
    case "$verdict" in
        DIRTY*) ;;
        *) echo "  selftest: an offender was reported CLEAN. This gate cannot" >&2
           echo "       fail, so it is reporting nothing." >&2; errs=1 ;;
    esac
    verdict="$(run_probe explicit "$t" bash "$t/offender.sh")"
    case "$verdict" in
        DIRTY*) ;;
        *) echo "  selftest: an offender was reported CLEAN under \`explicit\`." >&2; errs=1 ;;
    esac

    # The same script, cleared: the probe must NOT cry wolf, or every real run
    # is noise and the gate gets disabled.
    { printf '#!/usr/bin/env bash\n. %q\n%s\n' "$REPO/$LIB" "$CLEAR_FN"
      tail -n +2 "$t/offender.sh"; } > "$t/fixed.sh"
    verdict="$(run_probe worktree "$t" bash "$t/fixed.sh")"
    case "$verdict" in
        CLEAN) ;;
        *) echo "  selftest: a CLEARED script was reported DIRTY — false positive:" >&2
           printf '%s\n' "$verdict" >&2; errs=1 ;;
    esac

    # --- the same, in Python --------------------------------------------
    #
    # Not a formality: `subprocess.run(["git", "init", …])` is a different
    # spelling of the same syscall, and a gate that runs every hazardous file
    # through `bash` would report a Python offender as a shell SYNTAX error
    # with a clean victim — i.e. CLEAN, loudly, for the wrong reason.
    cat > "$t/offender.py" <<'EOF'
import subprocess
import tempfile

tmp = tempfile.mkdtemp()
subprocess.run(["git", "init", "-q", tmp], capture_output=True)
open(tmp + "/f", "w").write("x\n")
subprocess.run(["git", "-C", tmp, "add", "f"], capture_output=True)
EOF
    for shape in worktree explicit; do
        verdict="$(run_probe "$shape" "$t" python3 "$t/offender.py")"
        case "$verdict" in
            DIRTY*) ;;
            *) echo "  selftest: a PYTHON offender was reported CLEAN under" >&2
               echo "       \`$shape\`. The widening to Python catches nothing." >&2
               errs=1 ;;
        esac
    done

    { printf 'import sys\nsys.path.insert(0, %q)\nfrom git_hook_env import %s\n%s()\n' \
        "$REPO/$(dirname "$LIB_PY")" "$CLEAR_FN" "$CLEAR_FN"
      cat "$t/offender.py"; } > "$t/fixed.py"
    verdict="$(run_probe worktree "$t" python3 "$t/fixed.py")"
    case "$verdict" in
        CLEAN) ;;
        *) echo "  selftest: a CLEARED Python script was reported DIRTY — false" >&2
           echo "       positive, which would make the widening unaffordable:" >&2
           printf '%s\n' "$verdict" >&2; errs=1 ;;
    esac

    # --- the cwd arm, and the control that it is not YOUR repo -----------
    #
    # Issue 1465. Everything above reaches the victim through the ENVIRONMENT.
    # A hook's first act is to clear that environment, so from its second line
    # on the repository it can damage is the one its WORKING DIRECTORY resolves
    # to — which is how 0986 wrote `core.bare=true` into a real checkout. This
    # offender is that path in miniature: clear, then write to wherever the cwd
    # points, with no GIT_DIR involved at all.
    #
    # Two assertions, and the second is the one 1465 is about:
    #   1. `@checkout` CATCHES it — the cwd arm is not decorative;
    #   2. the write landed in the gate's own clone and NOT in this checkout,
    #      so a concurrent session can no longer be mistaken for the hook.
    # The nonce is in the VALUE, so a sibling running this same selftest at the
    # same moment cannot be read as our leak.
    local nonce="cwd-$$-${RANDOM}"
    printf '#!/usr/bin/env bash\n. %q\n%s\ngit config --local nros.hookselftest "$1" >/dev/null 2>&1\nexit 0\n' \
        "$REPO/$LIB" "$CLEAR_FN" > "$t/cwd-offender.sh"
    verdict="$(run_probe worktree @clone bash "$t/cwd-offender.sh" "$nonce")"
    case "$verdict" in
        DIRTY*) ;;
        *) echo "  selftest: a script that wrote to its WORKING DIRECTORY's repo" >&2
           echo "       was reported CLEAN. The cwd arm — which is the arm 0986" >&2
           echo "       actually travelled — is measuring nothing." >&2; errs=1 ;;
    esac
    local leaked=0 v
    while IFS= read -r v; do
        [ "$v" = "$nonce" ] && leaked=1
    done < <(git -C "$REPO" config --local --get-all nros.hookselftest 2>/dev/null)
    if [ "$leaked" -eq 1 ]; then
        git -C "$REPO" config --local --unset nros.hookselftest "^${nonce}\$" 2>/dev/null
        echo "  selftest: the probe wrote into THIS checkout's config. The gate is" >&2
        echo "       pointed at the developer's own repository again, which is" >&2
        echo "       issue 1465 — and it is now doing the damage, not reporting it." >&2
        errs=1
    fi

    # Issue 2240's shape: a scratch "repo" that is not one yet, under a TMPDIR
    # inside the checkout. The offender writes a ref through discovery and must
    # be caught; its twin, which calls the clearing helper (and so bounds
    # discovery at the temp root), must not be.
    printf '#!/usr/bin/env bash\nd="$(mktemp -d)"\ngit -C "$d" update-ref refs/nros/escaped HEAD >/dev/null 2>&1\nexit 0\n' \
        > "$t/tmp-offender.sh"
    printf '#!/usr/bin/env bash\n. %q\n%s\nd="$(mktemp -d)"\ngit -C "$d" update-ref refs/nros/escaped HEAD >/dev/null 2>&1\nexit 0\n' \
        "$REPO/$LIB" "$CLEAR_FN" > "$t/tmp-fixed.sh"
    verdict="$(run_probe tmpdir @clone bash "$t/tmp-offender.sh")"
    case "$verdict" in
        DIRTY*) ;;
        *) echo "  selftest: a scratch step that reached the checkout holding TMPDIR" >&2
           echo "       was reported CLEAN. The tmpdir shape measures nothing (issue 2240)." >&2; errs=1 ;;
    esac
    verdict="$(run_probe tmpdir @clone bash "$t/tmp-fixed.sh")"
    case "$verdict" in
        CLEAN) ;;
        *) echo "  selftest: the same step after $CLEAR_FN still reached the checkout" >&2
           echo "       holding TMPDIR — discovery is not bounded (issue 2240):" >&2
           printf '%s\n' "$verdict" | tail -n +2 >&2; errs=1 ;;
    esac

    # The reused checkout's "before" is the previous probe's recorded "after".
    # An offender probed right after a CLEAN probe on the same reused checkout
    # must still be DIRTY, and a DIRTY probe must take the checkout (and its
    # record) with it. The checkout is index-only (`clone`), which is enough:
    # reuse asks for its `.git`, and both snapshots are taken the same way.
    local r
    r="$(mktemp -d)"
    if build_victim "$r" && build_checkout "$r/checkout" clone; then
        verdict="$(TMPDIR_PROBE_REUSE="$r" run_probe tmpdir @checkout bash "$t/tmp-fixed.sh")"
        if [ "$verdict" != CLEAN ] || [ ! -f "$r/snapshot-after" ]; then
            echo "  selftest: a CLEAN probe on a reused checkout did not record its" >&2
            echo "       snapshot ('${verdict%%$'\n'*}'), so reuse is not being tested." >&2; errs=1
        fi
        verdict="$(TMPDIR_PROBE_REUSE="$r" run_probe tmpdir @checkout bash "$t/tmp-offender.sh")"
        case "$verdict" in
            DIRTY*) ;;
            *) echo "  selftest: an offender on a reused checkout was reported" >&2
               echo "       '${verdict%%$'\n'*}': the recorded snapshot hid its write." >&2; errs=1 ;;
        esac
        if [ -e "$r" ]; then
            echo "  selftest: a DIRTY probe left its reused checkout behind, so the" >&2
            echo "       next probe would inherit the damage and a stale record." >&2; errs=1
        fi
    else
        echo "  selftest: could not build a reused checkout for the reuse case" >&2; errs=1
    fi
    rm -rf "$r"

    # --- the budget (issue 2669), both directions -------------------------
    # A subject that outlives its budget is TIMEOUT, never CLEAN: a killed
    # probe compared nothing. One that finishes inside it is not. `exec sleep`
    # so the TERM lands on the sleeper itself and the probe ends at the budget.
    printf '#!/usr/bin/env bash\nexec sleep 60\n' > "$t/slow.sh"
    printf '#!/usr/bin/env bash\nexit 0\n' > "$t/quick.sh"
    verdict="$(PROBE_BUDGET=1 run_probe worktree "$t" bash "$t/slow.sh")"
    case "$verdict" in
        TIMEOUT*) ;;
        *) echo "  selftest: a probe that outlived its 1 s budget was reported" >&2
           echo "       '${verdict%%$'\n'*}', not TIMEOUT. The budget bounds nothing (issue 2669)." >&2
           errs=1 ;;
    esac
    verdict="$(PROBE_BUDGET=30 run_probe worktree "$t" bash "$t/quick.sh")"
    case "$verdict" in
        CLEAN) ;;
        *) echo "  selftest: a probe that finished inside its budget was reported" >&2
           echo "       '${verdict%%$'\n'*}' (issue 2669)." >&2; errs=1 ;;
    esac

    # --- the budget scales with contention (GitHub #7860), and still bounds -
    # At x3.00 a 1 s budget is 3 s: a 2 s probe finishes inside it, and one
    # that sleeps 60 s is still killed. The factor is set, not measured, so
    # the case does not depend on this host's load.
    local saved_pct="$CONTENTION_PCT" saved_at="$CONTENTION_AT_MS"
    CONTENTION_PCT=300 CONTENTION_AT_MS="$(now_ms)"
    printf '#!/usr/bin/env bash\nexec sleep 2\n' > "$t/two.sh"
    verdict="$(PROBE_BUDGET=1 run_probe worktree "$t" bash "$t/two.sh")"
    case "$verdict" in
        CLEAN) ;;
        *) echo "  selftest: a 2 s probe at host contention x3.00 overran its 1 s budget:" >&2
           echo "       '${verdict%%$'\n'*}', so the budget did not scale (GitHub #7860)." >&2
           errs=1 ;;
    esac
    verdict="$(PROBE_BUDGET=1 run_probe worktree "$t" bash "$t/slow.sh")"
    case "$verdict" in
        TIMEOUT*"host contention x3.00"*) ;;
        *) echo "  selftest: a probe that hangs at host contention x3.00 was reported" >&2
           echo "       '${verdict%%$'\n'*}', not a TIMEOUT naming the factor (GitHub #7860)." >&2
           errs=1 ;;
    esac
    CONTENTION_PCT="$saved_pct" CONTENTION_AT_MS="$saved_at"

    rm -rf "$t"
    [ "$errs" -eq 0 ] || { echo "check-hook-repo-side-effects: SELFTEST FAILED" >&2; return 1; }
    echo "  ok    selftest: a shell AND a Python offender are caught in both shapes,
        their cleared twins are not, a working-directory write is caught and
        lands in the gate's own clone, a scratch step that reaches the checkout
        holding TMPDIR is caught and its cleared twin is not, the Python
        helper's control holds, and a probe past its budget is TIMEOUT while
        one inside it is not"
    return 0
}

echo "check-hook-repo-side-effects: negative control"
self_test || fail=1

# ---------------------------------------------------------------------------
# Every hazardous script, under both hook environments.
# ---------------------------------------------------------------------------
#
# Argument sets are needed because two of them do their repo-building work only
# in a selftest. They are named here rather than derived: a script's own flag
# for "run your selftest" is not something the tree records anywhere else.
# `--changed HEAD` on the reachability script is not decoration: without a
# baseline it probes all 20 submodule pins over the NETWORK, which a fast gate
# cannot afford. Against HEAD nothing has moved, so it takes the
# skipped-unchanged path — after running its selftest, which is the 0986 site
# this is here to exercise.
# `gen-issue-index.py` takes `--self-test` for a second reason: its normal path
# WRITES `docs/issues/open.md` into the real tree, and a gate has no business
# regenerating a build artifact as a side effect of asking a question about
# it. `--self-test` is the arm that builds the throwaway repo, which is the
# 0986 site, and it is what the `issue-index` recipe runs first anyway.
probe_args() {
    case "$1" in
        # Its normal path IS a write: it claims a number by writing a commit
        # object and pushing it. The self-test does that in scratch repos.
        scripts/reserve-diag-code.sh) echo "--self-test" ;;
        scripts/ci/submodule-commits-reachable.sh) echo "--changed HEAD" ;;
        scripts/gen-issue-index.py) echo "--self-test" ;;
        # Its `sync` writes a checkout BESIDE $GITHUB_WORKSPACE; under a probe's
        # inherited CI environment that is the real tree. The self-test builds
        # its own repos, which is the git-init path this probe is for.
        scripts/ci/fixture-tree.sh) echo "--self-test" ;;
        # Its normal path runs `nros configure` over every tracked workspace
        # root (53 of them) IN THE REAL TREE: a cold configure is minutes, and
        # under `check fast` it races its own gate for the same build dirs.
        # Measured on host 241 (issue 2669): 2 s alone and warm, killed at the
        # 120 s budget in both shapes under `check fast`. The selftest is
        # its only `git init`, which is the site this probe is for.
        scripts/check-workspace-probes.sh) echo "--selftest" ;;
        # Its normal path also extracts all 78 installed-track chapters, which
        # build no repository and were most of each shape's time: measured on
        # host 243, 34 s a shape at main (28.6 s before #4228); slow-disk
        # hosts hit the 120 s budget in all three. `--self-test` keeps every
        # repository it builds (the selftest's, and the non-tip rehearsal's
        # clones and commits, the sites this probe is for) and skips the
        # extractions.
        scripts/check-book-probe-tracks.py) echo "--self-test" ;;
        # Its normal path runs the whole fast lane in a clone (minutes). Its
        # one `git init` is the baseline selftest (issue 2988), which
        # `--self-test` runs alone.
        scripts/ci/pristine-checkout-fast.sh) echo "--self-test" ;;
        # Its normal path is the self-test FOLLOWED by a release-range audit
        # of the real history (`git log`/`describe` reads plus a `gh` GraphQL
        # call per 100 commits). Every repository it builds (`git init`, the
        # shallow `git clone`) is in `self_test()`, so the audit adds reads and
        # network time and no site this probe is for. Measured on host 142
        # (issue 2955): 82 s and 78 s a shape alone against the 120 s budget,
        # killed in both shapes at load ~116; the self-test alone is 1.4 s.
        scripts/changelog-audit.py) echo "--self-test" ;;
        # #5201's weekly sweep. Its normal path (a dry run) lists the REAL
        # checkout's worktrees and reads a marker plus `git check-ignore` in
        # each: about 65 worktrees on host 139, 3:34 wall for 0.68 s of CPU
        # on a busy disk, killed at the 120 s budget in both shapes. That walk
        # is also outside the throwaway repositories this probe compares. Its
        # only `git init` is the self-test's, which `--self-test` runs alone
        # (and which asserts it lists no path outside the repo it was given).
        scripts/maint/disk-sweep.py) echo "--self-test" ;;
        # Phase-596 W7's flake count. Its normal path reads the REAL checkout's
        # history of .config/flake-quarantine.toml (`git log`, then a `git
        # show` per commit): 0.19 s on a full clone, but killed at the 120 s
        # budget on the hosted fast job, where a filtered clone fetches each
        # commit's tree lazily. Its only `git init` is the self-test's.
        scripts/test/flake-count.py) echo "--self-test" ;;
        # Phase-596 W4's reclaim. Its normal path (a dry run) sizes every one
        # of the caller's worktrees' build dirs, which on a 48-worktree gate
        # host was killed at the 120 s budget in both shapes. Its only
        # `git init` is the self-test's.
        scripts/maint/disk-reclaim.py) echo "--self-test" ;;
        *) echo "" ;;
    esac
}

# interp <file> — the interpreter that file's callers use.
#
# The scripts are run rather than sourced, so the shebang would do; naming it
# keeps the probe's command line explicit and keeps a non-executable checkout
# (a fresh clone, a CI tarball) from changing the answer.
interp() {
    case "$1" in
        *.py) echo "python3" ;;
        *) echo "bash" ;;
    esac
}

# Issue 2240: every hazardous script again, with no inherited git environment
# and TMPDIR inside the checkout it runs from. Its subjects (one victim + owned
# checkout, reused while probes stay CLEAN — see run_probe) and its log files
# are its own, so it runs CONCURRENTLY with the two environment shapes below
# rather than adding its ~25 s to a gate on the fast line's critical path.
# Its verdict lines are printed, and its failures counted, after the join.
tmpdir_pass() {
    local f verdict
    PROBE_LOG="$(mktemp)"; PROBE_RC_FILE="$(mktemp)"; PROBE_TIME_FILE="$(mktemp)"
    TMPDIR_PROBE_REUSE="$(mktemp -d)" || return 2
    if ! build_victim "$TMPDIR_PROBE_REUSE" || ! build_checkout "$TMPDIR_PROBE_REUSE/checkout"; then
        rm -rf "$TMPDIR_PROBE_REUSE"; TMPDIR_PROBE_REUSE=""
    fi
    for f in "${hazardous[@]}"; do
        [ "$f" = "$HOOK" ] && continue
        [ "$f" = "scripts/check-hook-repo-side-effects.sh" ] && continue
        # shellcheck disable=SC2046  # deliberate: an empty arg set must vanish
        verdict="$(run_probe tmpdir @checkout "$(interp "$f")" "@ROOT/$f" $(probe_args "$f"))"
        case "$verdict" in
            CLEAN) ok "$f [tmpdir] $(probe_time)" ;;
            TIMEOUT*) bad "$f [tmpdir] did not finish: $(probe_time). A probe that
        is killed asserted nothing, so this is a failure, not a skip (issue 2669):
$(printf '%s\n' "$verdict" | tail -n +2)" ;;
            *) bad "$f [tmpdir] MODIFIED the checkout that holds its TMPDIR (issue 2240):
$(printf '%s\n' "$verdict" | tail -n +2)" ;;
        esac
    done
    [ -n "$TMPDIR_PROBE_REUSE" ] && rm -rf "$TMPDIR_PROBE_REUSE"
    rm -f "$PROBE_LOG" "$PROBE_RC_FILE" "$PROBE_TIME_FILE"
    record_contention
    return "$fail"
}
tmpdir_out="$(mktemp)"
tmpdir_pass > "$tmpdir_out" 2>&1 &
tmpdir_pid=$!

# One pass per hook environment. The two shapes share nothing (each probe
# builds its own victim, and each pass has its own log, status and time
# files), so they run CONCURRENTLY with each other and with the tmpdir pass
# (issue 2669). Run one after the other they were two thirds of the gate's
# probe time, measured on host 241 under a load average of 33.
shape_pass() {
    local shape="$1" f verdict
    PROBE_LOG="$(mktemp)"; PROBE_RC_FILE="$(mktemp)"; PROBE_TIME_FILE="$(mktemp)"
    for f in "${hazardous[@]}"; do
        [ "$f" = "$HOOK" ] && continue                     # run end-to-end below
        [ "$f" = "scripts/check-hook-repo-side-effects.sh" ] && continue  # this file
        # The real repo is the working directory because that is where these run
        # from; the VICTIM is what the environment names, and it is the thing
        # compared. A script that ignored the environment entirely and wrote to
        # its cwd is out of this gate's reach and in `check fast`'s: all but
        # `gen-issue-index.py` are gates themselves and run there every push,
        # and that one runs from the `issue-index` gate beside them.
        # shellcheck disable=SC2046  # deliberate: an empty arg set must vanish
        verdict="$(run_probe "$shape" "$REPO" "$(interp "$f")" "$REPO/$f" $(probe_args "$f"))"
        case "$verdict" in
            CLEAN) ok "$f [$shape] $(probe_time)" ;;
            TIMEOUT*) bad "$f [$shape] did not finish: $(probe_time). A probe that
        is killed asserted nothing, so this is a failure, not a skip (issue 2669):
$(printf '%s\n' "$verdict" | tail -n +2)" ;;
            *) bad "$f [$shape] MODIFIED the repository its environment named:
$(printf '%s\n' "$verdict" | tail -n +2)" ;;
        esac
    done
    rm -f "$PROBE_LOG" "$PROBE_RC_FILE" "$PROBE_TIME_FILE"
    record_contention
    return "$fail"
}
explicit_out="$(mktemp)"
shape_pass explicit > "$explicit_out" 2>&1 &
explicit_pid=$!

echo "check-hook-repo-side-effects: the victim repo survives every hazardous script"
shape_pass worktree || fail=1
explicit_rc=0
wait "$explicit_pid" || explicit_rc=$?
cat "$explicit_out"
rm -f "$explicit_out"
[ "$explicit_rc" -eq 0 ] || fail=1

echo "check-hook-repo-side-effects: TMPDIR inside the checkout (issue 2240)"
tmpdir_rc=0
wait "$tmpdir_pid" || tmpdir_rc=$?
cat "$tmpdir_out"
rm -f "$tmpdir_out"
[ "$tmpdir_rc" -eq 0 ] || fail=1

# ---------------------------------------------------------------------------
# The hook itself, end to end, with git-shaped stdin.
# ---------------------------------------------------------------------------
#
# stdin is `<local-ref> <local-sha> <remote-ref> <remote-sha>`, with local ==
# remote: that gets past the hook's branch guard and reaches every stage, while
# leaving nothing for the pin checks to diff — so no network, no fetch, and the
# throwaway-repo selftests (the 0986 sites) still run.
#
# ONE shape here, not two. A full hook run costs 20 s — 18.5 s of it
# `issue-ids-check.sh`, measured, and the same either side of this change — and
# this gate sits on the fan-out's critical path, where the floor is a single
# gate. `worktree` is the shape that actually occurs (measured above); the other
# is covered where it is cheap — the per-script probes, which exercise the same
# clearing helper the hook calls.
#
# The cwd is `@checkout`, not the real worktree: BOTH repositories the hook can
# reach are then ones this gate built, so a difference is attributable to the
# hook by construction rather than by the absence of a second terminal (issue
# 1465). That also makes this the FULL assertion — config, index, object store
# and every file's mtime — where it used to be one file's sha1.
echo "check-hook-repo-side-effects: the hook itself, under a hook environment"
head_sha="$(git rev-parse HEAD 2>/dev/null)"
if [ -z "$head_sha" ]; then
    bad "cannot resolve HEAD — refusing to report on a hook run that did not happen"
else
    verdict="$(printf 'refs/heads/probe %s refs/heads/probe %s\n' "$head_sha" "$head_sha" \
        | PROBE_BUDGET=180 run_probe worktree @checkout env NROS_SKIP_PREPUSH_CHECKS=1 \
              bash "$REPO/$HOOK" origin "$REPO")"
    hook_timed_out=0
    case "$verdict" in
        TIMEOUT*) hook_timed_out=1
            bad "$HOOK [worktree] did not finish: $(probe_time). A hook run that is
        killed asserted nothing, so this is a failure, not a skip (issue 2669):
$(printf '%s\n' "$verdict" | tail -n +2)" ;;
        CLEAN) ok "$HOOK [worktree] $(probe_time) left both repositories it can reach untouched
        — the one its environment names and the checkout it runs in" ;;
        *) bad "$HOOK [worktree] MODIFIED a repository across a hook run. A
        change to the clone's own config is 0986's exact symptom
        (core.bare=true); an index or object-store change is its other half. Both
        repositories below were built by this gate seconds ago, so this is the
        hook, not another session (issue 1465):
$(printf '%s\n' "$verdict" | tail -n +2)" ;;
    esac
    # The hook must have reached its LAST stage, or the run above proves less
    # than it appears to — a hook that exits at line 1 leaves nothing behind and
    # would report CLEAN forever. If this fires, an earlier stage refused:
    # `just check issue-ids` and the submodule pin checks are where to look, and
    # they are fast gates too, so they are red alongside this. It also fires if
    # the owned checkout is missing something a stage needs, which is the
    # failure mode a sparse checkout would have made silent.
    if [ "$hook_timed_out" -eq 0 ] && ! nros_grep_q -- 'fast gates SKIPPED' "$PROBE_LOG"; then
        bad "$HOOK exited before its final stage (rc=$(cat "$PROBE_RC_FILE")), so
        the stages after that point were not exercised. Its output:
$(sed 's/^/          /' "$PROBE_LOG" | head -20)"
    fi
fi

# ---------------------------------------------------------------------------
# The READ side: provisioning and the lane preflight under `git bisect run` —
# issue 2743.
# ---------------------------------------------------------------------------
#
# Everything above is about a script WRITING to the wrong repository from a
# hook. `git bisect run` and `git rebase -x` export the worktree's GIT_DIR with
# no hook involved, and an inherited GIT_DIR overrides `git -C <submodule>` for
# reads too: `check-submodule-drift.sh` then asked each submodule for its
# deleted files, got the SUPERPROJECT's index, and reported every one of the
# 20 as an INCOMPLETE checkout of ~14,860 files. `just setup-worktree` refused
# on that, so every step of a bisect skipped and the bisect named nothing.
#
# The rule: an ENTRY that `just setup-worktree` or the lane preflight starts,
# and that runs git (itself, or through a library it sources), clears the
# inherited environment once, with the shared helper. A sourced library never
# clears: that would rewrite its caller's environment, and its caller is an
# entry. The entries are DERIVED from the two roots' own command lines (comment
# lines dropped; a path named in prose is not a call), one level deep, because a
# transitive text harvest reached 70-odd scripts through `just` recipes named in
# remedy text, which is the 0196 shape the other way round (issue 1452).

# entry_text <kind> <name> — the node's text with comment lines dropped.
entry_text() {
    case "$1" in
        recipe) just --justfile "$REPO/justfile" --show "$2" 2>/dev/null ;;
        script) [ -f "$REPO/$2" ] && cat "$REPO/$2" ;;
    esac | grep -vE '^[[:space:]]*#' || true
}
# The git a node can run: a subcommand that READS a repository, or a Python argv.
RUNS_GIT_ERE='(^|[^[:alnum:]_./-])git[[:space:]]+(-C[[:space:]]|submodule|rev-parse|ls-files|ls-tree|status|diff|rev-list|cat-file|log)|"git",'
runs_git() { nros_grep_q -E -- "$RUNS_GIT_ERE"; }
# entry_edges <text> — "script <path>" / "recipe <name>" / "sourced <path>" lines.
entry_edges() {
    local text="$1"
    printf '%s\n' "$text" \
        | grep -oE '(bash|python3)[[:space:]]+"?(\$[A-Za-z_]+/|@ROOT/)?scripts/[A-Za-z0-9_./-]+\.(sh|py)' \
        | grep -oE 'scripts/.*' | sed 's/^/script /' || true
    printf '%s\n' "$text" | grep -E 'subprocess\.' \
        | grep -oE '"scripts"([[:space:]]*/[[:space:]]*"[A-Za-z0-9_.-]+")+' \
        | sed -E 's/"[[:space:]]*\/[[:space:]]*"/\//g; s/"//g; s/^/script /' || true
    printf '%s\n' "$text" | grep -E 'subprocess\.' \
        | grep -oE '"just",[[:space:]]*"[a-z_][a-z0-9_-]*"' \
        | sed -E 's/.*"([^"]+)"$/recipe \1/' || true
    printf '%s\n' "$text" \
        | grep -oE '(^|[[:space:];])(\.|source)[[:space:]]+"?(\$[A-Za-z_]+/)?scripts/[A-Za-z0-9_./-]+\.sh' \
        | grep -oE 'scripts/.*' | sed 's/^/sourced /' || true
}

# Negative control: the classifier and the harvest must each be able to fire.
if ! printf 'x="$(git -C "$p" ls-files --deleted)"\n' | runs_git \
   || printf 'echo "remedy: git is fine"\n' | runs_git \
   || [ "$(entry_edges 'r = subprocess.run(["bash", str(ROOT / "scripts" / "a.sh")])')" != "script scripts/a.sh" ] \
   || [ "$(entry_edges '    . scripts/lib/b.sh')" != "sourced scripts/lib/b.sh" ]; then
    bad "the 2743 entry classifier failed its own negative control — the sweep below proves nothing."
fi

echo "check-hook-repo-side-effects: every provisioning/preflight entry that reads git clears first"
entries=0
entry_bad=0
declare -A entry_seen=()
entry_queue=("recipe setup-worktree" "script scripts/check/gate-lane-preflight.py")
for root_node in "${entry_queue[@]}"; do
    root_text="$(entry_text ${root_node})"
    [ -n "$root_text" ] || { bad "cannot read the entry root '$root_node' — the sweep is broken."; continue; }
    nodes=("$root_node")
    while IFS= read -r e; do
        case "$e" in script\ *|recipe\ *) nodes+=("$e") ;; esac
    done <<< "$(entry_edges "$root_text")"
    for node in "${nodes[@]}"; do
        [ -n "${entry_seen[$node]:-}" ] && continue
        entry_seen[$node]=1
        text="$(entry_text ${node})"
        [ -n "$text" ] || continue
        git_via=""
        if runs_git <<<"$text"; then
            git_via="itself"
        else
            while IFS= read -r e; do
                case "$e" in sourced\ *)
                    lib="${e#sourced }"
                    [ "$lib" = "$LIB" ] && continue
                    if entry_text script "$lib" | runs_git; then git_via="$lib"; break; fi ;;
                esac
            done <<< "$(entry_edges "$text")"
        fi
        [ -n "$git_via" ] || continue
        entries=$((entries + 1))
        if ! nros_grep_q -- "$CLEAR_FN" <<<"$text"; then
            entry_bad=$((entry_bad + 1))
            bad "${node#* } (${node%% *}) runs git (via $git_via) and never calls $CLEAR_FN.
        Under \`git bisect run\` / \`git rebase -x\` the inherited GIT_DIR makes
        \`git -C <submodule>\` read the superproject (issue 2743). Clear it once
        at the top, before the first git."
        fi
    done
done
if [ "$entries" -lt 3 ]; then
    bad "only $entries provisioning/preflight entr(ies) run git — the derivation is broken
        (setup-worktree's submodule claim and the preflight's drift probe alone are three)."
elif [ "$entry_bad" -eq 0 ]; then
    ok "$entries provisioning/preflight entr(ies) run git; every one clears first"
fi

# The dynamic half, in the shape `bisect run` produces: a superproject with one
# submodule, a LINKED worktree of it, and that worktree's GIT_DIR exported with
# no hook and no GIT_WORK_TREE. The drift probe runs from a copy of this
# checkout's scripts inside it. Its control is the same copy with the clearing
# call removed, which must report the false INCOMPLETE — otherwise this fixture
# no longer reproduces the shape, and a CLEAN below would prove nothing.
read_side_probe() {
    local t rc_fixed rc_ctrl gd
    t="$(mktemp -d)" || { bad "2743 probe: mktemp failed"; return; }
    (
        set -e
        nros_clear_inherited_git_env
        export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t \
            GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
        g() { git -c protocol.file.allow=always "$@"; }
        g init -q "$t/dep"; echo a > "$t/dep/a"; g -C "$t/dep" add a; g -C "$t/dep" commit -qm dep
        g init -q "$t/super"
        mkdir -p "$t/super/scripts"
        cp -r "$REPO/scripts/lib" "$t/super/scripts/lib"
        cp "$REPO/scripts/check-submodule-drift.sh" "$t/super/scripts/"
        grep -v "^$CLEAR_FN\$" "$REPO/scripts/check-submodule-drift.sh" > "$t/super/scripts/drift-control.sh"
        g -C "$t/super" submodule add -q "$t/dep" dep >/dev/null 2>&1
        g -C "$t/super" add -A; g -C "$t/super" commit -qm super
        g -C "$t/super" worktree add -q "$t/wt" 2>/dev/null
        g -C "$t/wt" submodule update -q --init 2>/dev/null
    ) > "$t/build.log" 2>&1 || { bad "2743 probe: could not build its fixture:
$(sed 's/^/          /' "$t/build.log" | tail -8)"; rm -rf "$t"; return; }
    # Asked of git, never modelled (issue 1336): the linked worktree's own gitdir.
    gd="$(nros_clear_inherited_git_env; git -C "$t/wt" rev-parse --absolute-git-dir)" \
        || { bad "2743 probe: cannot resolve the fixture worktree's git dir"; rm -rf "$t"; return; }
    rc_fixed=0; ( cd "$t/wt" && "${NROS_DEADLINE[@]}" 60 env -u NROS_GATE_SKIP_LEDGER \
        GIT_DIR="$gd" GIT_PREFIX= bash scripts/check-submodule-drift.sh ) > "$t/fixed.log" 2>&1 || rc_fixed=$?
    rc_ctrl=0; ( cd "$t/wt" && "${NROS_DEADLINE[@]}" 60 env -u NROS_GATE_SKIP_LEDGER \
        GIT_DIR="$gd" GIT_PREFIX= bash scripts/drift-control.sh ) > "$t/ctrl.log" 2>&1 || rc_ctrl=$?
    if [ "$rc_ctrl" -eq 0 ] || ! nros_grep_q -- 'INCOMPLETE' "$t/ctrl.log"; then
        bad "2743 probe: the control (no clearing) did NOT report the false INCOMPLETE, so this
        fixture no longer reproduces the \`bisect run\` shape. Its output:
$(sed 's/^/          /' "$t/ctrl.log" | head -8)"
    elif [ "$rc_fixed" -ne 0 ]; then
        bad "check-submodule-drift.sh is red under an inherited GIT_DIR (the \`git bisect run\`
        shape) on a fixture whose one submodule is correct (issue 2743):
$(sed 's/^/          /' "$t/fixed.log" | head -8)"
    else
        ok "check-submodule-drift.sh reads each submodule's own repository under the \`bisect run\` shape (control reproduces)"
    fi
    rm -rf "$t"
}
read_side_probe

contention_reached
if [ "$fail" -ne 0 ]; then
    echo "check-hook-repo-side-effects: FAILED (budgets at host contention up to $(contention))" >&2
    exit 1
fi
echo "check-hook-repo-side-effects: OK (budgets at host contention up to $(contention))"
