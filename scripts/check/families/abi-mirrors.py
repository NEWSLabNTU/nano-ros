"""abi-mirrors: the gates that check a hand-written mirror of the C ABI (an
FFI struct, an `extern "C"` declaration, a vtable slot, a return code, a
descriptor) against the header or generated binding it mirrors, as one
family.

GitHub #7184. Each rule is the old gate of the same name, run as a child
process with the old recipe's command; its nextest id is
`fast::check::abi-mirrors#<rule>`, and `NROS_GATE_UNIT=<rule> just check
abi-mirrors` runs one alone. Gates of the same topic that stay recipes of
their own: `abi-bindings` (needs bindgen), `c-array-guard-probe` (runs the
compiler), the four that take 7-14 s on their own (`rmw-api-comparison`,
`rmw-api-parity`, `rmw-ret-sign`, `rmw-slot-producers`), which would make
the family the slowest gate on the line, and four whose recipe name is
written where a rename has a cost of its own: `rmw-abi-shape` and
`upstream-edition` (CLAUDE.md),
`cbindgen-pin` (an error message in nros-cbindgen-headers), `abi-enum-width`
(a public C header) and `rmw-slot-table` (two generated documents).
"""

from gate_family import command_rule

RULES = [
    command_rule("board-abi-mirror", "bash", "scripts/check-board-abi-mirror.sh"),
    command_rule("board-hook-weak-ref", "python3", "scripts/check/check-board-hook-weak-ref.py"),
    command_rule("c-executor-remove-coverage", "python3", "scripts/check-c-executor-remove-coverage.py"),
    command_rule("cffi-cfg-implication", "python3", "scripts/check-cffi-cfg-implication.py"),
    command_rule("cpp-destroy-shape", "python3", "scripts/check-cpp-destroy-shape.py"),
    command_rule("cpp-ffi-error-mapping", "python3", "scripts/check-cpp-ffi-error-mapping.py"),
    command_rule("ddsrt-funnel-producers", "python3", "scripts/check-ddsrt-funnel-producers.py"),
    command_rule("ffi-struct-mirrors", "bash", "scripts/check-ffi-struct-mirrors.sh"),
    command_rule("goal-cdr-stripped", "python3", "scripts/check-goal-cdr-stripped.py"),
    command_rule("opaque-storage-guards", "python3", "scripts/check-opaque-storage-guards.py"),
    command_rule("platform-abi-mirror", "bash", "scripts/check-platform-abi-mirror.sh"),
    command_rule("ret-code-citations", "python3", "scripts/check-ret-code-citations.py"),
    command_rule("rmw-descriptors", "python3", "scripts/check-rmw-descriptors.py"),
    command_rule("rmw-vtable-order", "python3", "scripts/check-vtable-positional-order.py"),
    command_rule("serdes-descriptors", "python3", "scripts/check-serdes-descriptors.py"),
    command_rule("single-rust-staticlib", "python3", "scripts/check-single-rust-staticlib.py"),
    command_rule("size-markers-unlinked", "python3", "scripts/check-size-markers-unlinked.py"),
    command_rule("weak-symbols", "bash", "scripts/check-weak-symbols.sh"),
]
