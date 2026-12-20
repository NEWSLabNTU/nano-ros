"""knob-readers: the gates that check a knob is resolved in one pass, exactly once, and
agrees between its Kconfig and its registry row, as one family. `knob-
registry` and `zephyr-kconfig-knobs` stay recipes of their own: generated
files (the rendered Kconfig, generated headers and sources) name them, so a
rename means regenerating those.

GitHub #7184. Each rule is the old gate of the same name, run as a child
process with the old recipe's command; its nextest id is
`fast::check::knob-readers#<rule>`, and `NROS_GATE_UNIT=<rule> just check
knob-readers` runs one alone.
"""

from gate_family import command_rule

RULES = [
    command_rule("knob-one-pass", "python3", "scripts/check-knob-one-pass.py", "--self-test"),
    command_rule("knob-resolved-once", "python3", "scripts/check-knob-resolved-once.py"),
    command_rule("zephyr-knob-agreement", "python3", "scripts/check-zephyr-knob-agreement.py"),
]
