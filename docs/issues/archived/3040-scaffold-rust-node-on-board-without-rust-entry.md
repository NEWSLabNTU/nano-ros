---
id: 3040
title: "`nros new --board <b>` writes a Rust node for a board `nros::main!` does not know, so its first build fails"
status: resolved
type: bug
severity: medium
area: [cli]
related: [2376, phase-577]
found: 2026-11-29
resolved: 2026-11-29
resolved_in: "998079a83f"
---

**Found while** phase-577 W7 built each board package's talker example from
a copy (`nros new --example`, then `nros build`).

## What happens

`nros new <ws> --board mps3-an536-freertos` takes the default `--lang rust`
and writes a workspace with no complaint. Its first `nros build` fails:

```
error: nros::main!: unknown board `mps3-an536-freertos` (from `…/src/talker_node_bringup/system.toml`). Known boards: linux, …
error: `#[panic_handler]` function required, but not found
```

`s32z270-freertos` fails the same way. Neither board has a Rust entry: the
descriptor states no `[board.entry] type`, and the compiled-in table
`nros_orchestration_ir::board_path_for` has no arm for it. Their road is
C/C++ (both in-tree rows are `lang = "cpp"`).

This is the mirror of [issue 2376](2376-tutorial-c-cpp-tabs-board-refuses-c-entry.md),
which made the scaffold refuse a C or C++ node on a board with no C/C++
entry. Nothing asked the opposite question.

## Fix

`refuse_rust_without_entry` in `nros-cli-core/src/cmd/new.rs` asks the same
two things `nros::main!` asks, in the same order: the descriptor's
`[board.entry] type` (an out-of-tree board states its type there, and is
accepted), then `board_path_for` over every name of the board. A Rust node
on a board with neither is refused before anything is written, and the
refusal names `--lang cpp` (or `--lang c`) when the board has a C/C++ road.

It runs at all three places a node meets a board:

- `nros new <ws> --board <b>`, beside the C/C++ check;
- `nros new <node> --to <bringup>`, for each board the bringup's images name;
- `nros new --image <id> --board <b>`, for each `[[component]]` of the bringup, by its package's language.

All three ask ONE function, `refuse_node_on_board`, which holds both
directions: issue 2376's C/C++ check (from the key) and this Rust check (from
the descriptor). `--image` had neither before this; its components' languages
come from their packages (`Cargo.toml` Rust, `CMakeLists.txt` C/C++).

Sweep: `git grep -n 'refuse_node_on_board\|refuse_c_family_without_entry\|refuse_rust_without_entry' -- packages/cli`

## Test

`rust_is_refused_exactly_on_the_boards_with_no_rust_entry` walks every board
in the in-tree catalog: Rust is refused exactly where `has_rust_entry` is
false, every refusal names `--lang cpp`, C and C++ are never refused by this
check, and the two measured boards are among the refused.

`an_image_board_is_checked_against_each_components_language`
(`scaffold_deploy.rs`): a Rust component is refused on `mps3-an536-freertos`
naming the component and `--lang cpp`, a C++ component is accepted there, and
a Rust component is accepted on `linux`.

## Resolution

Fixed by 998079a83f ("every scaffold path asks one check before a node meets
a board"), as described above. The issue was left open when it landed. It is
archived 2026-12-01, alongside issue 2837, whose scaffold matrix builds each
stock template on each board it names. That matrix is this fix's regression
test across boards: a Rust node on a board with no Rust entry is refused at
`nros new`, before anything builds.
