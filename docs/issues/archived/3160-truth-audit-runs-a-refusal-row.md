---
id: 3160
title: "rmw_coordinate_truth runs every row's entry as if its session must open, so the identity rows that refuse peer mode on purpose fail it"
status: resolved
resolved: 2026-12-08
resolved_in: "the three identity rows declare `audit_session_mode = { mode = 'client', reason }`; the audit reads it through the manifest reader and runs the entry with NROS_SESSION_MODE, so the rows are still checked and their deliberate refusal stays"
type: bug
severity: medium
area: [testing, fixtures]
related: [issue-2739, issue-1310, issue-1819]
found: 2026-12-08
---

## What happens

`rmw_coordinate_truth::a_rows_entry_registers_its_nodes_at_runtime` runs each
row's generated entry with only `NROS_LOCATOR` set and requires it to register
its nodes. The three identity rows of `connect_facts_ws`
(`workspace-connect-facts-{c,cpp,rust}-identity`, phase-581 W12) state
`mode: "peer"` in their session file on purpose, so the boot shows the mode
used and `tests/host_connect_facts.rs` checks the refusal. This build has no
multicast transport, so the entry refuses its session before it registers any
node, and the audit reports "the backend refused the session although its peer
was started for it".

Seen in tier 2 run 48001059811 for the c and rust rows (cpp was out of that
run's 1-wise lane); it fails solo too. The rows landed on 2026-11-21 and this
was their first in-lane tier-2 run.

## Cause

The audit skips only owned-entry rows and `build_only` rows. Nothing lets a
row say its session file is refused by design and how the audit should run it
instead, so the test inferred an assumption the row contradicts.

## Direction

Declare it on the row, never infer it from a failure: an
`audit_session_mode = { mode, reason }` field that the audit reads through the
manifest reader it already uses and applies as `NROS_SESSION_MODE`, the
documented override. The rows are then still checked for registering their
nodes, and their deliberate refusal stays intact for `host_connect_facts`.

## Resolution (2026-12-08)

`[[workspace_fixture]]` gains `audit_session_mode = { mode, reason }`,
documented in the schema header of `examples/fixtures.toml`. The three
identity rows carry `mode = "client"` with their reason. `rmw_coordinate_truth`
reads it with `row_audit_session_mode()`, through the same manifest reader as
`row_is_build_only` (it refuses a declaration missing `mode` or `reason`, or
with any other key), and runs the entry with `NROS_SESSION_MODE=client`, the
documented override. Built and run on the three rows: the audit passes, and
`host_connect_facts`' refusal case still passes, so the rows' intent holds.
No other row states a session mode the build refuses; `env-notice-probe-c`
refuses on purpose too but has an owned entry, which the audit already skips.
