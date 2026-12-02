"""#5203 -- the step every self-hosted job runs FIRST: its checkout and the
checkout's parent are empty.

A self-hosted runner's `_work` is the runner container's own volume, recreated
empty before every start (scripts/ci/runner-container.sh, runner-store.sh
`--fresh-job`), so a job starts with nothing an earlier job
left: issue 1476's class, where a persistent `_work` kept an earlier job's
objects and a gate read them. This step asserts it, on the job itself, before
`actions/checkout` puts anything there.

A runner that predates #5203 does not set NROS_RUNNER_FRESH_WORK; there the
step reports NOT VERIFIED as a notice and passes, so the workflows can merge
before every host's runner is rolled out. Once all are, the notice is the
signal to make it strict.

ONE spelling: check-runner-fresh-workspace.py requires exactly this as each
self-hosted job's first step, and check-fixture-tree-persistence.py exempts it
from R3 by NAME.
"""

NAME = "The job workspace is empty (#5203)"

# The text inserted into a workflow, at the steps list's indentation (6).
STEP_YAML = r"""      # #5203 -- a self-hosted job starts in an EMPTY workspace: `_work` is the
      # runner container's own volume. The first step, always
      # (scripts/lib/fresh_workspace_step.py, check-runner-fresh-workspace).
      - name: The job workspace is empty (#5203)
        if: runner.environment == 'self-hosted'
        shell: bash
        working-directory: ${{ runner.temp }}
        run: |
          shopt -s nullglob dotglob
          ws=("$GITHUB_WORKSPACE"/*)
          up=("$(dirname "$GITHUB_WORKSPACE")"/*)
          if [ "${NROS_RUNNER_FRESH_WORK:-}" != 1 ]; then
            echo "::notice::NOT VERIFIED: this runner predates #5203 (NROS_RUNNER_FRESH_WORK unset), so its _work may hold an earlier job's files"
          elif [ "${#ws[@]}" -ne 0 ] || [ "${#up[@]}" -ne 1 ] || [ "${up[0]}" != "$GITHUB_WORKSPACE" ]; then
            echo "::error::the job workspace is not empty at job start (#5203): ${ws[*]} ${up[*]}"
            exit 1
          fi
"""


def step():
    """The step as a parsed mapping, for comparison with a workflow's."""
    import yaml
    return yaml.safe_load("steps:\n" + STEP_YAML)["steps"][0]
