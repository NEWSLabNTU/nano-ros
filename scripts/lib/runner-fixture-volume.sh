# shellcheck shell=bash
#
# The runner's fixture-tree volume, keyed by ROLE.
#
#   nros_runner_fixture_volume <labels>
#
# Prints `nros-runner-fixtures-queue` when <labels> (comma or space separated)
# carries `nros-queue`, else `nros-runner-fixtures`.
#
# #5203: a runner's `_work` is per CONTAINER (runner-store.sh `--fresh-job`,
# recreated empty before every start), so every job starts in an empty workspace and no job reads
# an earlier job's checkout (issue 1476's class). The one thing worth keeping
# between jobs is the run-matrix fixture tree (phase-489 W6,
# scripts/ci/fixture-tree.sh), so it lives in this named volume, mounted at
# /home/runner/fixture-tree and linked from `_work/<repo>/nros-fixture-tree`.
# Its content is never trusted: `just build` re-derives freshness for every
# row, as before.
#
# A host may run two runner loops at once: the merge queue's runner and a
# scheduled-lane runner (`docs/development/multi-agent-ci-workflow.md`, "The
# merge queue has its own runners"). Two jobs sharing one tree would delete
# each other's work, so the volume is keyed by role, not by runner name: one
# host never grows more than two trees, and a renamed runner keeps its tree.
#
# ONE spelling, for the job container, the sweep container and the store.
nros_runner_fixture_volume() {
    case ",$(printf '%s' "${1:-}" | tr ' ' ','),"
    in
        *,nros-queue,*) printf '%s\n' "nros-runner-fixtures-queue" ;;
        *)              printf '%s\n' "nros-runner-fixtures" ;;
    esac
}
