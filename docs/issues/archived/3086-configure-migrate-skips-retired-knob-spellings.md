---
id: 3086
title: "`nros configure --migrate` leaves a `system.toml`'s retired knob names, which the same configure then refuses"
status: resolved
type: bug
severity: medium
area: [cli, ux]
related: [issue-2394]
found: 2026-12-02
resolved: 2026-12-02
resolved_in: "fix/migrate-system-knobs"
---

## What happens

A project written for 0.6.0-nros11 states knobs under their old names, for
example:

```toml
[image.zephyr.knobs.zephyr]
heap_size = 94208

[image.zephyr.knobs.zenoh]
graph_cache_size = 4096

[image.zephyr.knobs.params]
max_param_description_len = 0
```

On nano-ros 7b81934ce6, `nros configure --migrate` in that project prints
`nros configure --migrate: nothing to migrate`. The configure that follows
refuses each line:

```text
`[image.zephyr.knobs.zenoh] graph_cache_size` is retired: write `[image.zephyr.knobs.zenoh] graph_cache_bytes` instead
```

and the same for `zephyr.heap_size` (now `memory.heap_bytes`) and
`params.max_param_description_len` (now `params.max_description_bytes`).
The 0.6.0-nros12 upgrade notes say `--migrate` rewrites the project's
`system.toml` files from the renamed spellings, so a user follows them and
then has to make every knob edit by hand. Found on the RTSS safety island
(simple-autoware-safety-island, commit 75933d4 makes the edits by hand).

## Why

`--migrate` rewrites through `rlm_migrate::migrate_tree`, which runs rlm's
two migrations: the contract one and `migrate_system_toml_str`. rlm knows
the system model's grammar (`[tiers]` to `[tasks]`), not nano-ros's knob
registry, so neither one touches `[image.<id>.knobs]`. The retired knob
spellings live in nano-ros's registry
(`packages/tooling/nros-zephyr-build/knobs.toml`, `retired_spellings` with
road `toml`), which only the configure's refusal
(`nros_zephyr_build::retired_toml_refusal`) read.

## Resolution

`nros configure --migrate` now rewrites a `system.toml`'s retired knob
spellings in `[image.<id>.knobs]` and `[image_defaults.knobs]`
(`nros-cli-core/src/knob_migrate.rs`, called from
`rlm_migrate::migrate_text` after rlm's passes).

There is no second list. `nros_zephyr_build::toml_retirement(key)` answers
what a retired `toml:` spelling became, and both the refusal and the
migration read it:

- `Renamed { row, entry }`: the migration writes the value, times the
  entry's factor, under `row.image_key`, the key the refusal names.
- `Manual { reason }`: a retired knob or a manual retirement. The migration
  leaves it and prints the refusal's own sentence as a hand edit.

The edit keeps comments and layout. A renamed key keeps its comments and its
place in its table. When every key of a table moves to a group that does not
exist yet, the table is renamed where it stands. A key whose new name is
already set, or whose value is not an integer when the unit changed, is left
and reported.

Tests (`knob_migrate::tests`, `rlm_migrate::tests`):

- the island's pre-edit tables migrate to exactly the text of its hand edit;
- the configure's APP rung (`leaf_settings::app_rung`) refuses the input and
  accepts the output;
- every key moved is the one the refusal names;
- a file with nothing retired comes back byte-identical, and a second
  `migrate_tree` run finds nothing;
- a unit change scales the value (`freertos.heap_kb = 64` becomes
  `memory.heap_bytes = 65536`); a nested group and the defaults table are
  covered; a key already set under the new name is left for a hand edit.

Out-of-tree packages' retired keys (`nros-knobs.toml`, RFC-0140 D5) are
still refused but not rewritten: the migration reads the compiled table,
and the merged catalog exists only inside a configure run.
