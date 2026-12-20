---
id: 3162
title: "Stock-template scaffold rows are written and configured from several parallel workspace groups at once, and one reads another's half-written files"
status: resolved
type: bug
severity: high
area: [build, testing]
related: [issue-1671]
found: 2026-12-09
resolved: 2026-12-09
resolved_in: "the change that archives this issue"
---

## Seen

Tier 2 on main `cffca7e61a` (run-matrix run 48068636267, job "tier 2 (1-wise
matrix)", runner newslab-server-241). The `linux` stage of
`build-test-fixtures` failed (rc=2), and every Linux workspace fixture it would
have built afterwards was missing. So all 193 real failures in the tier-2 run,
and the feature lane's `custom_transport_loopback`, carry the same message:
`Test fixture binary MISSING for an in-lane coordinate`. The lane did not
re-run solo (193 is over `NROS_SOLO_RERUN_MAX=20`).

Tier 2 one day earlier (run 48001059811, main `7f69fab59b`) built the `linux`
stage without this error.

## Evidence

From the stage log
`tmp/build-test-fixtures-20261208-135127-776490/linux.log` (in the run's
`post-submit-junit` artifact), three scaffold rows fail inside
`scripts/build/scaffold-fixtures.py` on files that are empty or incomplete:

- `scaffold-action-client-c-zenoh-linux`, at `nros configure`:
  `failed to parse build/scaffolds/s_action_client_c_zenoh_linux/src/s_action_client_c_zenoh_linux_node_bringup/package.xml`,
  `Missing <name> in package.xml`. Seen three times.
- `scaffold-talker-rust-zenoh-linux`, at `nros configure`:
  `sync: parse .../s_talker_rust_zenoh_linux_node_bringup/system.toml`,
  `TOML parse error at line 1, column 1 ... missing field 'system'`, which is
  an empty file. Reported first with
  `inputs changed (recorded sha256:ba6113ae..., now sha256:a88b67f6...)`.
- `s_server_rust_zenoh_linux_node`: the metadata-mode harness fails with
  `cannot find module or crate 'example_interfaces'`, while the same log shows
  `sync: codegen example_interfaces` for that workspace. The generated tree was
  read while it was being written.

The decisive line: inside ONE workspace unit
(`examples/workspaces/c: workspace-c-native-robot1`), the log prints
`scaffold scaffold-action-client-c-zenoh-linux: 0 file(s) changed` nine times
in a row. Each workspace group runs the scaffold pass over the same rows, so
several groups write and `nros configure` the same `build/scaffolds/<row>/`
directory at the same time.

## Why it fails (PLAUSIBLE, not reproduced)

`scaffold()` in `scripts/build/scaffold-fixtures.py` holds no lock on
`build/scaffolds/<row>/`. It copies template files in place with
`shutil.copy2` (truncate, then write), rewrites `.scaffold-record`, and then
runs `nros configure` there, which rewrites the bringup's generated files and
runs codegen into the same tree. None of this is atomic. When two groups reach
one row together, a reader in one group can see a file the other group has
truncated but not yet finished writing. That explains an empty `system.toml`,
a `package.xml` with no `<name>`, and a missing generated crate.

Not yet reproduced: the cause is inferred from the log. To confirm, run the
scaffold pass for one row from two processes at once and check whether
either reads a short file.

## Fix direction

Either of these, and the first one is enough:

1. A per-row lock (`flock` on `build/scaffolds/<row>.lock`) held across both the
   copy and `nros configure`, so a second group waits and then finds the row
   up to date. Better still, scaffold each row once, before the parallel groups
   start.
2. Write to a temporary file and `os.replace` it into place, for the copied
   files and the record. This closes the empty-file window for the copy, but
   not for what `nros configure` itself rewrites, so on its own it is not a
   full fix.

## Suspect commits

- `b5e7b9147b` (2026-12-01) feat(fixtures): every stock template is built as
  `nros new` writes it (stage A). It introduced the scaffold rows.
- `edb3f76c89` (2026-12-01) fix(fixtures): a scaffold row keeps what its build
  made of it. It added the in-place copy plus `nros configure` per row.

The scaffold rows are not new, so whether two groups collide may depend on
timing and group layout. That would explain why tier 2 on 12-07 passed this
stage.

## Resolution

Reproduced and fixed in `scripts/build/scaffold-fixtures.py`, with both fix
directions above:

- Each row is scaffolded under an exclusive `flock` on `.<name>.lock`, which
  sits beside the row's dir, so the build never sees it. The lock is held
  across the copy, the record and `nros configure`. A second group waits for
  it, then finds the record current, changes nothing, and its `nros configure`
  rewrites nothing.
- Every copied file, and the record, lands by `os.replace` from a temp file in
  the same directory. A reader holding no lock, such as a build in another
  group, sees the old file or the new one, never part of one.

`scaffold-fixtures.py --self-test` reproduces the race in miniature. Eight
processes scaffold one row against a fake `nros` that writes 2 MiB files, while
an unlocked reader re-reads them. The test asserts that no read is torn, that
the row ends whole, and that the record names every file. With the lock and the
atomic write removed, it fails 3 of 3 runs, with 2 to 4 torn reads each. It
runs in rule `template-scaffolds` of `just check fixture-lint`.
