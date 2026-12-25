"""rust-test-lint: the gates that read Rust test sources, as one family.

GitHub #7184. Each rule is the old gate of the same name; its nextest id is
`fast::check::rust-test-lint#<rule>`, and `NROS_GATE_UNIT=<rule> just check
rust-test-lint` runs one alone. The rule bodies are the old gate scripts,
unchanged, each still running its own self-test on every call.
"""

from gate_family import command_rule, script_rule

RULES = [
    script_rule("tests-can-fail", "scripts/check-tests-can-fail.py"),
    script_rule("no-vacuous-tests", "scripts/check-no-vacuous-tests.py"),
    script_rule("test-precondition-guards", "scripts/check-test-precondition-guards.py"),
    script_rule("nros-tests-ignore-reasons", "scripts/check-nros-tests-ignore-reasons.py"),
    script_rule("test-capture-bounded", "scripts/check-test-capture-bounded.py"),
    script_rule("wait-evidence-discarded", "scripts/check-wait-evidence-discarded.py"),
    script_rule("test-tree-walkers", "scripts/check-test-tree-walkers.py"),
    script_rule("test-generated-dir-guards", "scripts/check-test-generated-dir-guards.py"),
    script_rule("raw-payload-publishers", "scripts/check/check-raw-payload-publishers.py"),
    script_rule("vacuous-proofs", "scripts/check/check-vacuous-proofs.py"),
    # GitHub #7184: two more test-source scanners, run as child processes.
    command_rule("ros2-daemon-queries", "python3", "scripts/check-ros2-daemon-queries.py"),
    command_rule("zenohd-spawn-sites", "bash", "scripts/check-zenohd-spawn-sites.sh"),
]
