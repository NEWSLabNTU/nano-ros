"""gate-map: the gates that read the gate and lane map itself (just/check, the lane
tables, the workflows that run them) and check that every gate runs
somewhere it can, as one family.

GitHub #7184. Each rule is the old gate of the same name, run as a child
process with the old recipe's command; its nextest id is
`fast::check::gate-map#<rule>`, and `NROS_GATE_UNIT=<rule> just check
gate-map` runs one alone.
"""

from gate_family import command_rule

RULES = [
    command_rule("gate-lane-jobs", "python3", "scripts/check/check-gate-lane-jobs.py"),
    command_rule("gate-lane-preflight", "python3", "scripts/check/gate-lane-preflight.py", "--check"),
    command_rule("gate-lane-provisioned", "python3", "scripts/check/gate-lane-provisioned.py"),
    command_rule("gate-visibility", "python3", "scripts/check-gate-visibility.py"),
    command_rule("interlock-visibility", "python3", "scripts/check-interlock-visibility.py"),
    command_rule("lane-claims-provisioned", "python3", "scripts/lib/lane_provision.py", "--check"),
    command_rule("lane-coverage-labels", "python3", "scripts/check-lane-coverage-labels.py"),
    command_rule("lane-provisioning-single-source", "python3", "scripts/check/check-lane-provisioning-single-source.py"),
    command_rule("merge-group-gates", "python3", "scripts/check-merge-group-gates.py"),
    command_rule("preconditions-provisioned", "python3", "scripts/check-preconditions-provisioned.py"),
    command_rule("required-contexts-reportable", "python3", "scripts/check-required-contexts-reportable.py"),
    command_rule("tier-has-ci-owner", "python3", "scripts/check-tier-has-ci-owner.py"),
    command_rule("workflow-just-provisioning", "python3", "scripts/check-workflow-just-provisioning.py"),
    command_rule("workflow-steps-run-on-job-events", "python3", "scripts/check-workflow-steps-run-on-job-events.py"),
]
