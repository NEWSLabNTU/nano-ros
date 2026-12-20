"""skip-protocol: the gates that check the lane skip protocol (how a lane or a test reports a
skip, and that a named lane fails rather than skips), as one family.

GitHub #7184. Each rule is the old gate of the same name, run as a child
process with the old recipe's command; its nextest id is
`fast::check::skip-protocol#<rule>`, and `NROS_GATE_UNIT=<rule> just check
skip-protocol` runs one alone.
"""

from gate_family import command_rule

RULES = [
    command_rule("lane-skip-class", "python3", "scripts/check-lane-skip-class.py"),
    command_rule("lane-skip-interpreters", "python3", "scripts/check-lane-skip-interpreters.py"),
    command_rule("lane-skip-protocol", "python3", "scripts/check-lane-skip-protocol.py"),
    command_rule("named-lane-fails", "python3", "scripts/check-named-lane-fails.py"),
    command_rule("skip-marker-matching", "python3", "scripts/check-skip-marker-matching.py"),
    command_rule("skippable-tests-tolerant", "python3", "scripts/check-skippable-tests-tolerant.py"),
]
