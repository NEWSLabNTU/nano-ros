"""shell-lint: the gates that read shell (`.sh`, `just` recipes, workflow
`run:` blocks), as one family.

GitHub #7184. Each rule is the old gate of the same name; its nextest id is
`fast::check::shell-lint#<rule>`, and `NROS_GATE_UNIT=<rule> just check
shell-lint` runs one alone. The rule bodies are the old gate scripts,
unchanged, each still running its own self-test on every call. The two shell
scripts run as child processes; the Python ones run in this process.
"""

from gate_family import command_rule, script_rule

RULES = [
    script_rule("set-e-bare-assignment", "scripts/check-set-e-bare-assignment.py"),
    script_rule("pipefail-sigpipe-assertions", "scripts/check-pipefail-sigpipe-assertions.py"),
    script_rule("process-substitution-status", "scripts/check-process-substitution-status.py"),
    script_rule("read-array-substitution", "scripts/check-read-array-substitution.py"),
    command_rule("export-f-closure", "bash", "scripts/check-export-f-closure.sh"),
    script_rule("grep-q-error-conflation", "scripts/check-grep-q-error-conflation.py"),
    script_rule("git-grep-status", "scripts/check/check-git-grep-status.py"),
    script_rule("history-object-reads", "scripts/check/check-history-object-reads.py"),
    command_rule("ps-zombie-blind", "bash", "scripts/check-ps-zombie-blind.sh"),
]
