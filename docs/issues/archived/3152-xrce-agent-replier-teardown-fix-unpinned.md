---
id: 3152
title: "The XRCE Agent's replier/requester teardown fix was built but not pinned or indexed, so nros12 shipped without it"
status: resolved
type: bug
severity: medium
area: [rmw, xrce, release]
related: [2978, phase-595]
found: 2026-12-07
resolved: 2026-12-08
---
## What happened

The GitHub report #5414 (the Micro XRCE-DDS Agent died with SIGSEGV while serving a
nano-ros client) was root-caused and fixed in the Agent fork on 2026-12-04:
`Replier::~Replier` and `Requester::~Requester` deleted the middleware entity
before their `Reader` member stopped its read thread, so the thread could read
a freed entity. A nano-ros client reaches that path on every GUID probe, once at
session open and once after a failed endpoint create. The fix calls
`reader_.stop_reading()` first, on both patch branches of
`NEWSLabNTU/Micro-XRCE-DDS-Agent`:

- `nano-ros-2.4.3`: `0c3dfef`, on top of `d8b4eee`;
- `nano-ros-2.4.2` (the ROS-paired line for Humble): `c128292`.

nano-ros-sdk rebuilt `xrce-agent` `2.4.3-nros3` from `0c3dfef` on 2026-12-04
(the assets of that release were re-uploaded then). But the plan put the pin
bump after #5429, #5429 was closed unmerged (its pin move landed separately as
`18c001fa3d`), and the bump waited on a held branch. So on 2026-12-07:

- `main` pinned `third-party/xrce/agent` at `d8b4eee`, without the fix;
- `nros-sdk-index.toml` `[tool.xrce-agent]` installed `2.4.3-nros2`, built from
  `d8b4eee`, without the fix, although `2.4.3-nros3` with it was already built;
- nros12 shipped without it, and lists the crash as a known issue. A user
  ruling of 2026-12-04 had worded it "fixed on main", which it was not.

Only the ROS-paired 2.4.2 build was covered, because it clones its branch tip.

## What closes this

Closed by #5648: the pin moves `d8b4eee` → `0c3dfef` (a fast-forward on
`nano-ros-2.4.3`) with the fork page regenerated, and the index moves to
`2.4.3-nros3`. Checked on 2026-12-07: its pin is `0c3dfef` itself; its index
`upstream` is `0c3dfef`; nano-ros-sdk's build run 47272009845 built
`2.4.3-nros3` from `0c3dfef`; and the three sha256s it records match the
release's `.sha256` files. The fix ships in nros13.

## Resolution (2026-12-08)

#5648 merged on 2026-12-08 (`9897b0dbc1`). On `main`, `third-party/xrce/agent`
is `0c3dfef`, and `[tool.xrce-agent]` installs `2.4.3-nros3` built from it.
The fix ships in nros13 ([phase-595](../../roadmap/phase-595-release-channels.md)
W7, must-carry item 1).
