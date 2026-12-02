---
id: 3090
title: "A Rust image on an out-of-tree board needs nano-ros's zephyr-lang-rust patches written into the shared store workspace"
status: open
type: bug
severity: medium
area: [setup, boards, zephyr, rust, store]
related: [issue-2407, issue-3089]
found: 2026-12-02
---

## What happens

An out-of-tree board project (XIAO RP2350) builds a Rust image for board
`xiao-rp2350-zephyr` (out of tree), which maps to Zephyr's
`xiao_rp2350/rp2350a/m33`. This was at nano-ros 7b81934ce678 on the Zephyr
v4.4.0 line. `nros build` refuses at `cmake/NanoRosBoardFacts.cmake:450`:

```text
nano-ros: this is a Rust image, and zephyr-lang-rust in this west workspace is
missing nano-ros patch hunks. ... lacks: `# nano-ros: staticlib only` ...
    nros setup board xiao-rp2350-zephyr --zephyr-workspace ~/.nros/workspaces/zephyr/4.4
```

The gpio and bindgen-include hunks are missing as well.

The refusal is right that the image needs the hunks. The remedy it names is
the problem: it writes nano-ros's patch set into the SHARED store workspace,
which every other project on the host also builds against. One project's board
should not need to edit the store, and an operator cannot apply the remedy
without changing every other project's `lang-rust`.

## Workaround in the project

1. Copy `modules/lang/rust` from the store workspace into the project.
2. Apply nano-ros's own scripts to the copy:
   `scripts/zephyr/zephyr-lang-rust-gpio-patch.sh`,
   `scripts/zephyr/zephyr-lang-rust-bindgen-include-patch.sh` and
   `scripts/zephyr/cargo-features-patch.sh`.
3. Name the copy LAST in the environment variable `EXTRA_ZEPHYR_MODULES`.
   `zephyr_module.py` keeps the last module named `lang-rust`, so the copy
   shadows the store's.

This depends on the module order inside Zephyr's own script, which nano-ros
neither documents nor gates.

## Fix direction (a suggestion, not a ruling)

- A project can carry its own patched `lang-rust`, named the same way as any
  other module the board brings (see issue 3089's module-by-path). The
  patch-hunk check in `NanoRosBoardFacts.cmake` then reads whichever
  `lang-rust` the build actually uses.
- `nros setup` never needs to write into the shared store for one project's
  board. Either the store workspace already carries the hunks for every line
  it provisions, or the per-project copy above is the supported road and the
  refusal names it.
