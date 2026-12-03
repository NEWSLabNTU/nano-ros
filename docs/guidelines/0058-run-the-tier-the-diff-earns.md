---
guideline: 58
title: Before every push, run `just ci quick`; the diff picks the tier
category: L
status: active
source: []
gate:
- gate-tier
- quick-scope
nets: []
incidents: []
since: 2026-12
---

# GL-0058 — Before every push, run `just ci quick`; the diff picks the tier

## Rule

Before every push, run `just ci quick` (after `just format`) and get it green.
The diff picks the tier: `just check fast` alone for a documentation-only diff,
`check fast` plus the changed packages' clippy and `rdeps()` unit tests for a
diff inside packages, or the full `just ci gate` for anything else. The merge
queue's batch run is the full verdict; run `just ci gate` itself to reproduce a
queue red. Run `just ci` when the change earns fixture-backed coverage.

## Why

CI stops at its first failing step, so a red found remotely costs a round
trip per failure, and a red in the merge queue ejects every entry behind it.

## How to apply

`scripts/ci/gate-tier.py` decides what counts as docs: anything under
`book/` or `book-internals/`, and any `*.md`, except a file Rust source reads
(`include_str!` or a repo-path literal). Non-Markdown files under `docs/`, an
empty diff and a diff the script cannot compute take the full gate.

`scripts/ci/quick-scope.py` decides the quick tier: every non-doc path sits
inside a package of the root, `packages/cli` or `packages/runners` workspace,
and none is a workspace-wide input (a root `Cargo.toml`, a `Cargo.lock`,
`rust-toolchain*`, `.cargo/`, `.config/nextest.toml`) or a submodule pin. It
runs `check fast`, `cargo clippy -p <changed> --all-targets` and
`cargo nextest run -E 'rdeps(=<changed>)'` per workspace; a change to a root
crate the CLI compiles (`packages/cli/cli-source-dirs.txt`) also runs the CLI
workspace's whole unit suite.

Run `python3 scripts/ci/quick-scope.py` first: it prints the tier the diff
earns without building anything. A `full` tier on a host whose free disk is
low, near the gate's disk floor, goes to a gate host with room
rather than running there. The push still runs its pre-push `check fast`
locally.

There is no knob for the tier. A toolchain bump can surface pre-existing lints;
fix them locally. `just ci l1` is the old name of `just ci gate` and still
forwards.
