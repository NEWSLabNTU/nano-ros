---
id: 3131
title: "`nros check` called a freshly scaffolded board-run board OK, and no image builds on it"
status: resolved
resolved: 2026-12-06
type: bug
severity: medium
area: [cli, boards]
related: [phase-575, 2536, 2294]
found: 2026-12-06
---
## Seen
An installed-CLI trial (nightly-2026-12-05, `NROS_HOME` install, no
checkout) of an out-of-tree TI J784S4 R5F FreeRTOS board:

```sh
nros board new j784s4-r5f-freertos --platform freertos --out-of-tree ./boards
export NROS_EXTRA_BOARD_PATH="$PWD/boards"
nros check j784s4-r5f-freertos
```

```text
ok    resolve    board `j784s4-r5f-freertos` is .../boards/nros-board-j784s4-r5f-freertos/nros-board.toml
ok    announce   package.xml announces ["j784s4-r5f-freertos"], as the descriptor declares
ok    net        ip 192.0.3.10 gateway 192.0.3.1
ok    project    skipped: no [board.zephyr], so no cmake projection
board `j784s4-r5f-freertos`: OK
```

`nros board show` listed its node languages as `c, cpp`. The scaffold writes
only `nros-board.toml` and `package.xml`: no board crate, no `[board.entry]`
and no CMake board module, so neither a Rust nor a C/C++ image builds on it.
The OK was false: the check read the descriptor and never asked whether an
image has a road to build on.

## Cause
`board_check_in` checked resolve, announce, net and the Zephyr projection.
The node-language answer (`refuse_node_on_board`) reads the entry tables and
the board's family, and takes on trust the files a `board-run` entry links:
the board crate for Rust and `cmake/nano-ros-board-<module>.cmake` for C/C++.

## Fix
`board_road(lang, board, root)` adds those files to the entry rule for a
`board-run` board, and both `nros check` (a new `build` row) and
`nros board show` read it. A board with no road fails the check, naming the
file or table each road is missing. `nros board new` names both roads in its
next steps. Every in-tree board keeps its node languages (test
`in_tree_boards_keep_their_node_languages`).

## Resolution

Fixed by #5570 (merged 2026-12-05). `nros check` now runs a `build` row
for a board-run board: one with neither a Rust road (`board_crate` and its
`Cargo.toml`) nor a C/C++ road (`cmake/nano-ros-board-<module>.cmake`)
fails and names what each road needs, and one with a road prints the node
languages it builds. `nros board new` lists the two files a board-run
scaffold still lacks.

