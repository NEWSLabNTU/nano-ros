"""tool-tests: the self-tests of the repo's own tools (build, CI, release and
bench helpers), as one family.

GitHub #7184. Each rule runs one tool's `--self-test` (or `--selftest`), the
negative controls that tool carries for its own logic. A rule's nextest id is `fast::check::tool-tests#<rule>`,
and `NROS_GATE_UNIT=<rule> just check tool-tests` runs one alone. Four old
gates ran more than one tool; each of those tools is now its own rule, named
after the old gate for the first tool and after the tool for the rest.

Every rule runs as a child process. Several of these tools cannot run
inside the family's own interpreter: their `main(argv)` expects argv without
the program name, a dataclass needs its module registered in `sys.modules`,
or the self-test sets process environment (`api-parity.py` sets
`ROS_DISTRO`). A child process still saves each gate's `just` start-up.
`mem-report` stays its own recipe: it is a build-tier gate with a
two-CPU budget.
"""

from gate_family import command_rule

RULES = [
    command_rule("shared-cargo-dir-witness", "bash", "scripts/check-shared-cargo-dir-used.sh", "--self-test"),
    command_rule("gc-shared-cargo-selftest", "python3", "scripts/build/gc-shared-cargo.py", "--self-test"),
    command_rule("bump-manifest-lock-rule", "python3", "scripts/lib/lock_follows_pins.py", "--self-test"),
    command_rule("mirror-header-precedence", "bash", "scripts/build/mirror-generated-header.sh", "--self-test"),
    command_rule("api-parity-ledger", "python3", "scripts/api-parity.py", "--self-test"),
    command_rule("gen-api-comparison", "python3", "scripts/gen-api-comparison.py", "--self-test"),
    command_rule("issue-resolver", "python3", "scripts/lib/issue_status.py", "--self-test"),
    command_rule("gate-scratch", "bash", "scripts/build/gate-scratch.sh", "--self-test"),
    command_rule("gate-units", "bash", "scripts/build/gate-units.sh", "--self-test"),
    command_rule("pool-token-leak", "python3", "scripts/build/pool-token-leak.py", "--self-test"),
    command_rule("unwind-table", "python3", "scripts/build/check-unwind-table.py", "--self-test"),
    command_rule("workspace-fixture-units", "python3", "scripts/build/workspace-fixture-units.py", "--self-test"),
    command_rule("workspace-fixture-signature-batch", "bash", "scripts/build/workspace-fixture-signature.sh", "--self-test"),
    command_rule("prune-keeps-kept-rows", "bash", "scripts/build/prune-cargo-intermediates.sh", "--self-test"),
    command_rule("log-first-errors", "bash", "scripts/build/log-first-errors.sh", "--selftest"),
    command_rule("gate-host-share", "python3", "scripts/build/gate-host-share.py", "--self-test"),
    command_rule("zephyr-heap-end-of-ram", "python3", "scripts/nros-heap-end-check.py", "--self-test"),
    command_rule("knob-delivery", "python3", "scripts/check-knob-delivery.py", "--self-test"),
    command_rule("sched-task-priority-plan-image-selftest", "python3", "scripts/check-sched-task-priority-plan-image.py", "--selftest"),
    command_rule("timing-profile-writer", "python3", "scripts/bench/timing-log-to-profile.py", "--self-test"),
    command_rule("release-lanes-green", "python3", "scripts/release/release-lanes-green.py", "--self-test"),
    command_rule("pr-release-scope", "python3", "scripts/ci/pr-release-scope.py", "--self-test"),
    command_rule("release-branch-frozen", "python3", "scripts/release/release-branch-frozen.py", "--self-test"),
    command_rule("cut-branch", "python3", "scripts/release/cut-branch.py", "--self-test"),
    command_rule("quick-scope", "python3", "scripts/ci/quick-scope.py", "--self-test"),
    command_rule("runner-doctor-sdk-resolution", "bash", "scripts/ci/runner-doctor.sh", "--self-test"),
    command_rule("runner-wait-triage", "python3", "scripts/ci/runner-wait-triage.py", "--selftest"),
    command_rule("next-stable-advisory", "python3", "scripts/ci/next-stable-delta.py", "--selftest"),
    command_rule("queue-notify-decision", "bash", "scripts/ci/queue-ejected.sh", "--selftest"),
    command_rule("queue-triage", "bash", "scripts/ci/queue-triage.sh", "--selftest"),
    command_rule("queue-batch", "python3", "scripts/ci/queue-batch.py", "--selftest"),
    command_rule("queue-l3-advisory", "bash", "scripts/ci/queue-l3-advisory.sh", "--selftest"),
    command_rule("cli-submodule-sync", "bash", "scripts/lib/sync-cli-submodule.sh", "--selftest"),
    command_rule("build-gate-shards", "python3", "scripts/build/gate-shard.py", "--self-test"),
    command_rule("build-gate-weights", "python3", "scripts/ci/build-gate-weights.py", "--self-test"),
    command_rule("advisory-streak", "python3", "scripts/ci/advisory-streak.py", "--self-test"),
]
