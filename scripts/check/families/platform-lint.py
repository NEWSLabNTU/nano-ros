"""platform-lint: the platform-port and board source scanners (no_std purity, RTOS port seams,
NuttX and PX4 build inputs, scheduling and stack-floor tables) run as one
process.

GitHub #7184. Each rule is the old gate of the same name, run as a child
process with the old recipe's command (an old gate that ran several
commands is one rule per command); its nextest id is
`fast::check::platform-lint#<rule>`, and `NROS_GATE_UNIT=<rule> just check platform-lint`
runs one alone. The gates of this topic that stay recipes of their own are
listed, with the reason, in the pull request that made the family.
"""

from gate_family import command_rule

RULES = [
    command_rule("board-alias-unique", "python3", "scripts/check-board-alias-unique.py"),
    command_rule("board-build-wiring", "python3", "scripts/check-board-build-wiring.py"),
    command_rule("board-cargo-config-shape", "python3", "scripts/check-board-cargo-config-shape.py"),
    command_rule("board-descriptor-single-source", "python3", "scripts/check-board-descriptor-single-source.py"),
    command_rule("board-name-reach", "python3", "scripts/check-board-name-reach.py"),
    command_rule("cpp-no-std-stdio", "python3", "scripts/check-cpp-no-std-stdio.py"),
    command_rule("cross-toolchain-provenance", "python3", "scripts/check-cross-toolchain-provenance.py"),
    command_rule("crt-free-runtime-symbols", "python3", "scripts/check-crt-free-runtime-symbols.py"),
    command_rule("deploy-board-resolves", "python3", "scripts/check-deploy-board-resolves.py"),
    command_rule("entry-spin-budget", "python3", "scripts/check-entry-spin-budget.py"),
    command_rule("example-platform-not-shadowed", "python3", "scripts/check-example-platform-not-shadowed.py"),
    command_rule("executor-stack-floor", "python3", "scripts/check-executor-stack-floor.py"),
    command_rule("fixture-boards-declared", "python3", "scripts/check-fixture-boards-declared.py"),
    command_rule("freertos-fpu-context", "python3", "scripts/check-freertos-fpu-context.py"),
    command_rule("host-send-nosignal", "python3", "scripts/check-host-send-nosignal.py"),
    command_rule("image-panic-policy", "python3", "scripts/check-image-panic-policy.py"),
    command_rule("libc-heap-lock", "python3", "scripts/check/check-libc-heap-lock.py"),
    command_rule("literal-domain-id", "python3", "scripts/check-literal-domain-id.py"),
    command_rule("nsos-single-source", "python3", "scripts/check-nsos-single-source.py"),
    command_rule("nuttx-build-inputs", "bash", "scripts/nuttx/check-build-inputs.sh"),
    command_rule("nuttx-distclean", "bash", "tests/nuttx-distclean-tests.sh"),
    command_rule("nuttx-export-machine", "python3", "scripts/nuttx/check-export-machine.py"),
    command_rule("nuttx-integration-makefile", "bash", "scripts/check-nuttx-integration-makefile.sh"),
    command_rule("nuttx-kernel-make-archives", "python3", "scripts/check-nuttx-kernel-make-archives.py"),
    command_rule("platform-port-arms", "python3", "scripts/check/check-platform-port-arms.py"),
    command_rule("posix-port-private-symbols", "python3", "scripts/check/check-posix-port-private-symbols.py"),
    command_rule("px4-archive-header-pairing", "bash", "scripts/check-px4-archive-header-pairing.sh"),
    command_rule("px4-thread-stacks", "bash", "scripts/check-px4-thread-stacks.sh"),
    command_rule("rust-one-node-type", "python3", "scripts/check-rust-one-node-type.py"),
    command_rule("rust-stdio-on-zephyr", "python3", "scripts/check-rust-stdio-on-zephyr.py"),
    command_rule("sched-task-spin-gap", "python3", "scripts/check-sched-task-spin-gap.py"),
    command_rule("stack-floor-table", "python3", "scripts/nros-stack-floor.py", "--validate-table", "config/stack-floors.toml"),
    command_rule("stack-floor-drift", "python3", "scripts/stack-floor-drift.py", "--self-test"),
    command_rule("max-frame-allow", "python3", "scripts/check-max-frame.py", "--check-allow"),
]
