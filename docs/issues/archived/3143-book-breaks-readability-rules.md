---
id: 3143
title: "Four book how-to steps edit or read a file with `sed` or `grep`, which the book's own rules forbid"
status: resolved
type: tech-debt
severity: medium
area: [book, docs]
related: [phase-537]
found: 2026-12-06
resolved: 2026-12-06
---
## Seen

A `/audit quick H` run on main `67b39a287d` (2026-12-06) checked the book
against its writing rules in `book-internals/src/orientation/writing-the-book.md`
("No text tools for the reader's work"). The rule says a Tutorial or how-to
never edits a file with `sed`, `awk` or `perl`, and does not pipe output
through `grep` for the reader to read. Edits are file, append or diff blocks.
These steps break it:

| Page | Line | Step |
| --- | --- | --- |
| `book/src/extending/custom-rmw.md` | 243–244 | `sed -i` switches `rmw` to `acme` in `system.toml`, then `grep` reads the line back |
| `book/src/guide/platforms/zephyr-west-app.md` | 513 | `sed -i` deletes two lines from `prj.conf` |
| `book/src/guide/platforms/zephyr-west-app.md` | 591 | `sed -i` adds `hal_stm32` to the allowlist in `manifest/west.yml` |
| `book/src/starters/nucleo-f767zi.md` | 159 | `grep '^locator'` reads one line of `system.toml` |

Borderline: `book/src/guide/deploy/troubleshoot.md:61` greps one `#define`
out of a ROS header and pipes `nros toolchain list --available` through
`grep`. The rule allows `grep` when the output runs to pages and the reader
needs one line of it, and says so. The header is that case; the page should
say so.

Every step listed is behind a `probe=` fence, so a fix must keep the probes
passing.

## Fix

- Replace each `sed -i` with a diff block that has two or three lines of
  context.
- Replace the `grep` reads with the file excerpt shown as a `toml` block.
- In the troubleshoot page, say why `grep` is used.

Then run the probe tracks those pages belong to: installed, and the
`west-app-*` variants.

## Resolution (2026-12-06)

- Each `sed -i` is now a diff block with context lines:
  - `rmw` in custom-rmw's `system.toml`;
  - the API swap in the west app's `prj.conf`, now one diff in place of
    the `sed` and the append block.
- The nucleo starter shows its `[image.zephyr]` excerpt in place of
  `grep '^locator'`.
- The troubleshoot page says why `grep` picks out one line.
- The `sed` on `west.yml` in the west app's flash section is gone with
  the hand-written manifest itself: issue 3085's change creates the
  workspace from the line manifest nano-ros ships, which already carries
  `hal_stm32`.

Each diff was applied, with the probe's own edit code, to the file it
edits, and matched exactly once.
