# shellcheck shell=bash
# #5346 — the runner disk sweep applies the CURRENT rules, from origin/main,
# to whichever tree it sweeps.
#
#   . scripts/lib/current-sweep.sh
#   if sweep="$(nros_current_sweep <repo> <scratch-dir>)"; then ...; fi
#
# Every sweep used to run the copy of `runner-sweep.sh` at the last job's
# commit: the between-job sweep (`runner-container.sh --sweep`) ran the
# fixture tree's, the in-job one (`fixture-tree.sh sweep`) and the workflows'
# end-of-job steps ran the job checkout's. After a release-branch job a runner
# swept with the release's older rules until a `main` job came along. On
# 2026-12-03 that left newslab-118's `build/fixture-classes` (69 GiB)
# unbudgeted a day after main had budgeted it (302b64d362), and the volume
# reached 910 MiB free (issue 3081).
#
# So: fetch origin/main in <repo>, extract its `scripts/` (the sweep sources
# siblings in `scripts/lib` and `scripts/build`) under <scratch-dir>, and print
# the path of its `runner-sweep.sh`. The caller runs that with
# NROS_RUNNER_REPO_ROOT=<repo> and NROS_SWEEP_RULES_FROM=origin/main, so main's
# rules measure this tree's paths and do not fetch again. `runner-sweep.sh`
# does this itself under CI (NROS_SWEEP_RULES); the between-job sweep reads
# this file from origin/main, so a tree older than it is covered too.
#
# The object reads are bounded (`nros_git_history_run`: no lazy fetch, a
# deadline), so a partial clone answers "unreadable" rather than fetching
# blob by blob (issue 2442).
#
# Fails, printing nothing on stdout and the reason on stderr, when origin/main
# cannot be read (no remote, offline, a read timed out, no such file there).
# The caller then runs its own copy and says so: a sweep with older rules
# beats no sweep.

# shellcheck source=scripts/lib/git-history.sh
. "$(dirname "${BASH_SOURCE[0]}")/git-history.sh"

nros_current_sweep() {
    local repo="${1:?nros_current_sweep: repo}" dest="${2:?nros_current_sweep: scratch dir}" rev
    if ! nros_git_history_run 120 -C "$repo" fetch --quiet --no-tags origin main 2>/dev/null; then
        echo "current-sweep: could not fetch origin/main in $repo" >&2
        return 1
    fi
    if ! rev="$(git -C "$repo" rev-parse --verify --quiet 'FETCH_HEAD^{commit}')"; then
        echo "current-sweep: no FETCH_HEAD in $repo after the fetch" >&2
        return 1
    fi
    mkdir -p "$dest" || return 1
    # A pipe's status is its last command's, so ask for both halves.
    if ! (set -o pipefail
          nros_git_history_run 120 -C "$repo" archive "$rev" scripts | tar -x -C "$dest"); then
        echo "current-sweep: could not extract scripts/ at origin/main ${rev:0:10}" >&2
        return 1
    fi
    if [ ! -x "$dest/scripts/ci/runner-sweep.sh" ]; then
        echo "current-sweep: origin/main ${rev:0:10} has no scripts/ci/runner-sweep.sh" >&2
        return 1
    fi
    echo "current-sweep: the rules of origin/main at ${rev:0:10}" >&2
    printf '%s\n' "$dest/scripts/ci/runner-sweep.sh"
}
