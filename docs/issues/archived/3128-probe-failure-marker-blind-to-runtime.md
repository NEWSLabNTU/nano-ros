---
id: 3128
title: "A recorded metadata-probe failure ignores the runtime the probe compiled, so a failure the runtime caused outlives its fix"
status: resolved
resolved: 2026-12-05
type: bug
area: [cli, build, testing]
severity: medium
found: 2026-12-05
related: [0641, 1469, 1578, 1593, 2097, 3126]
---

## What happens

When a C/C++ (or deploy-bound Rust) component's metadata probe fails, `nros
sync` records the failure in `<sidecar>.unprobeable` and skips the probe until
the marker's key changes (issue 0641). Later syncs replay the recorded error:

```
sync: source metadata — probe FAILED for talker_pkg::talker: warning:
zpico-sys@0.6.0: …/zpico-sys/c/zpico/zpico.c:3356:9: error:
'z_publisher_put_options_t' has no member named 'source_info'
(recorded on an earlier sync; the source is unchanged)
```

The key was the probe key, `probe_inputs_key`: the component's sources, the
CLI planning stamp, the nano-ros crates in `packages/cli/probe-source-dirs.txt`,
the probe knobs and the workspace dependencies. That closure leaves the RMW
backends out on purpose (`scripts/gen-probe-source-dirs.py`): what a
SUCCESSFUL probe reports does not depend on them. But the C/C++ probe compiles
one network backend beside the recording one (`probe_rmw`, phase-517 W5), and
a FAILURE can come from anything it compiles. So a failure caused by the
backend was absorbing, issue 0445's class: a wrong verdict that no later sync
could correct.

Measured 2026-12-05 in an agent worktree whose zenoh-pico submodule had
drifted from the pin:

- every C workspace probe in `examples/workspaces/c` failed in `zpico.c`, and
  eight markers were written;
- `git submodule update` restored the pin and fixed the cause;
- every later `nros sync`, and so
  `scripts/build/workspace-fixtures-build.sh linux --id
  workspace-c-native-listener-xrce`, kept failing on the recorded error;
- deleting the eight markers by hand made the same build green (52 s).

Any host where a backend edit, a submodule bump, or a store source moving to a
new pin fixes a probe failure stays red until someone finds and deletes the
markers.

## Fix

A recorded failure is now held to `negative_key`: the probe key plus
`:rt=<probe_runtime_digest>`, a fingerprint of the runtime the probe compiles
against, made of:

- every in-tree RMW backend source under `packages/rmw/`;
- each nested repository there by its checked-out commit and its uncommitted
  state (`git status --porcelain --untracked-files=no`), rather than its
  files, which can be tens of megabytes (mbedtls);
- the checked-out commit of every submodule of the checkout, because a
  backend's third-party source can live outside `packages/rmw/` (Cyclone's
  does);
- `nros-sdk-index.toml`, which pins what the store provides.

It is computed once per process per root. Both arms use it: the C/C++ marker
and the deploy-bound Rust one. A marker keyed the old way, with no runtime,
is not honoured, so an existing stale marker costs one re-probe and then
clears or re-records. With no `packages/rmw/` the digest is `None`, and no
failure is honoured (the "never fresh" rule of issue 1578).

The POSITIVE key is unchanged, so a backend edit re-probes only components
whose probe already failed, never a fresh sidecar. That keeps the over-watch
`gen-probe-source-dirs.py` avoids, and only on the side where it costs one
build that was failing anyway.

Negative control
(`a_failure_recorded_against_one_runtime_is_re_probed_at_another`):

- a marker recorded without the runtime is re-probed;
- a marker recorded at runtime A holds the plan off at A;
- the runtime moves for a backend source edit, an uncommitted edit inside a
  nested repository, a new commit there, and a pin change in the SDK index;
- the positive key stays the same throughout.

The test fails when the plan is reverted to read the plain key (mutation
checked).

## Siblings checked

- `configure_stamp` (`sidecar_currency`) and the plan's second caller ask
  `plan_component`, so they take the new key with no change.
- `scripts/ci/bindings-cache.sh` restores markers. A restored marker recorded
  against another runtime now misses and is re-probed, which is that cache's
  stated contract ("a stale restored file is regenerated, never trusted").
- No other recorded-failure cache in the CLI replays a failure ("recorded on
  an earlier sync" has one producer).
