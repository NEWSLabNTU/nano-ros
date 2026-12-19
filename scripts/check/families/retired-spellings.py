"""retired-spellings: the gates that refuse a retired name anywhere in the
tracked tree, as one family.

GitHub #7184. Each rule is the old gate of the same name; its nextest id is
`fast::check::retired-spellings#<rule>`, and `NROS_GATE_UNIT=<rule> just
check retired-spellings` runs one alone. The rule bodies are the old gate
scripts, unchanged, each still running its own self-test on every call.

`cli-old-spellings` stays a recipe of its own: it needs the in-tree CLI
(`[group('needs:cli')]`), and a family's needs are every rule's, so it would
take the other rules out of every lane that has no CLI.
"""

from gate_family import command_rule, script_rule

RULES = [
    script_rule("retired-cmake-names", "scripts/check/check-retired-cmake-names.py"),
    script_rule("retired-runtime-aliases", "scripts/check/check-retired-runtime-aliases.py"),
    script_rule("retired-store-vars", "scripts/check/check-retired-store-vars.py"),
    script_rule("retired-knob-spellings", "scripts/check/check-retired-knob-spellings.py"),
    script_rule("retired-platform-clock-symbols", "scripts/check-retired-platform-clock-symbols.py"),
    command_rule("retired-submodule-refs", "bash", "scripts/check-retired-submodule-refs.sh"),
    script_rule("retired-cmake-keywords", "scripts/check-retired-cmake-keywords.py"),
    script_rule("book-retired-names", "scripts/check-book-retired-names.py"),
    script_rule("user-text-dev-verbs", "scripts/check-user-text-dev-verbs.py"),
]
