"""retired-spellings: the gates that refuse a retired or hand-written
spelling anywhere in the tracked tree, as one family.

Two kinds of rule share it, because they share a shape (a buildless scan of
tracked text against one table): a RETIRED name the tree may no longer write,
and a LITERAL the tree must ask one owner for instead of spelling by hand (an
artifact path, a build dir, a host triple, a readiness marker).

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
    # GitHub #7262: current spellings and hand-written literals.
    script_rule("ros-env-spelling", "scripts/check-ros-env-spelling.py"),
    script_rule("workflow-setup-spelling", "scripts/check-workflow-setup-spelling.py"),
    script_rule("build-type-spelling", "scripts/check-build-type-spelling.py"),
    script_rule("host-triple-literals", "scripts/check-host-triple-literals.py"),
    command_rule("readiness-marker-literals", "bash", "scripts/check-readiness-marker-literals.sh"),
    script_rule("artifact-path-literals", "scripts/check/check-artifact-path-literals.py"),
    script_rule("cmake-build-dir-literals", "scripts/check/check-cmake-build-dir-literals.py"),
    script_rule("harness-qemu-literals", "scripts/check/check-harness-qemu-literals.py"),
    script_rule("host-tool-path-literals", "scripts/check/check-host-tool-path-literals.py"),
    # GitHub #7365: a switch knob is read by one table, never a rule of its own.
    script_rule("hand-switch-rules", "scripts/check/check-hand-switch-rules.py"),
]
