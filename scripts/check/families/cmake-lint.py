"""cmake-lint: the CMake and build-file scanners (cmake source rules, generated-cmake
shape, find_program and link-site rules) run as one process.

GitHub #7184. Each rule is the old gate of the same name, run as a child
process with the old recipe's command (an old gate that ran several
commands is one rule per command); its nextest id is
`fast::check::cmake-lint#<rule>`, and `NROS_GATE_UNIT=<rule> just check cmake-lint`
runs one alone. The gates of this topic that stay recipes of their own are
listed, with the reason, in the pull request that made the family.
"""

from gate_family import command_rule

RULES = [
    command_rule("board-conf-first", "./tests/board-conf-first-cmake-tests.sh"),
    command_rule("cmake-find-program-shadowed", "python3", "scripts/check-cmake-find-program-shadowed.py"),
    command_rule("cmake-generated-source-owners", "python3", "scripts/check-cmake-generated-source-owners.py"),
    command_rule("cmake-toolchain-smoke", "python3", "scripts/ci/cmake-toolchain-smoke.py", "--check"),
    command_rule("cmake-user-output-refs", "python3", "scripts/check-cmake-user-output-refs.py"),
    command_rule("cpp-freestanding-includes", "bash", "scripts/check-cpp-freestanding-includes.sh"),
    command_rule("cpp-hosted-family", "python3", "scripts/check-cpp-hosted-family.py"),
    command_rule("cpp-no-nros-namespace", "python3", "scripts/check-cpp-no-nros-namespace.py"),
    command_rule("deferred-call-args", "python3", "scripts/check-deferred-call-args.py"),
    command_rule("no-build-time-fetch", "python3", "scripts/check/check-no-build-time-fetch.py"),
    command_rule("refusal-needles", "python3", "scripts/check/check-refusal-needles.py"),
]
