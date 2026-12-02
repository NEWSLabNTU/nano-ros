---
id: 3087
title: "`nros configure` exits 0 when an image it was asked to configure is left unconfigured"
status: resolved
type: bug
severity: medium
area: [cli, ux]
related: [issue-2909]
found: 2026-12-02
resolved: 2026-12-02
resolved_in: "fix/configure-refused-exit"
---

## What happens

A bare `nros configure` in a workspace configures every image the workspace
declares. When one of them fails stages 2-4 for a reason other than a host
refusal, the configure prints

```text
configure: <bringup>:<image>: not configured — <reason>
```

and exits 0. A wrapper that runs it (`just sync` in the RTSS safety island,
a CI step, a fixture script) passes, and the failure surfaces later as a
missing stamp or a build of an image that was never resolved. On the island
at nano-ros 7b81934ce6 the reason was a retired knob spelling in
`system.toml` (issue 3086): `just sync` was green and the next build failed
on a project the configure had already refused.

## Why

`cmd/configure.rs` `configure_project`, Ruling R22: an image the caller did
not name that fails stages 2-4 is reported, left without a stamp so the next
configure tries it again, and collected into `Outcome::not_configured`. The
verb's `run` dropped the `Outcome`, so nothing read that list for the exit
status. The ruling was written for `nros sync`'s old contract ("C1 succeeded,
exit 0"). A named image already failed the verb.

## Resolution

`configure::run` (the verb, and its `nros sync` alias) now ends with an error
when `not_configured` is non-empty:

```text
configure: 1 image(s) not configured: demo_bringup:broken (each reason is printed above; `nros build <image>` prints the whole error)
```

Unchanged:

- every other image still configures and records its stamp, and each
  failure is still printed on its own line as it happens;
- an image this host cannot build (a host refusal: a missing SDK,
  `ZephyrAbsent`) is `skipped` with a stamp, not refused, and does not fail
  the verb. A workspace that declares images for SDKs the host lacks still
  configures clean;
- `nros build` and `nros run` (`ensure_current`) go on to the image they were
  asked for, as before.

Test: `configure_verb::unnamed_image_failure_configures_the_rest_and_fails_the_verb`
(was `unnamed_image_failure_does_not_fail_configure`, which asserted the
exit 0).

### Callers that relied on exit 0

One, found by the pre-push `check fast` run:
`tests/cmake-workspace-system-required-tests.sh` (gate
`check::workspace-system-required`), cases D-H. It ran a bare
`nros configure` on a synthetic west workspace whose `zephyr` image has no
launch file, so the image is refused (no model, so no entity counts), and the
test needed only what C1 writes for the `dev image facts` query that follows.
It now runs `nros dev bindings` (C1 alone), and D-H pass unchanged.

The full gate (host 133, at 1f4e6e99fe) found three more, all gates that ran a
bare `nros configure` and passed on an image it refused:

- `check::workspace-probes` (`scripts/check-workspace-probes.sh`):
  - The out-of-tree board examples (`out-of-tree-r5f/.../examples/c-talker`
    and `cpp-talker`) were refused with "matches no board". They reach their
    board only through `NROS_EXTRA_BOARD_PATH`, as
    `check-out-of-tree-board-images.sh` and a user do. The gate now sets it for
    an example under `boards/<pkg>/examples/`, and both images configure, so
    their probes run for the first time.
  - `owned-entry-foreign-launch/ws` exists to be refused (the
    `owned_entry_foreign_launch_refused` row). The gate now lists it as an
    expected refusal. It passes only when configure stops on an unconfigured
    image after C1, and it fails if the refusal goes away.
- `check::template-copy-out` `@self-test`: the broken copy is refused on the
  injected `<depend>` as before, but now at `nros configure`. Configure folds
  the refusal onto its one `not configured` line, so the self-test's
  recognition now also accepts that line.
- The compile-check rows `main_macro_form1/3/4` and
  `main_macro_rebuilds_on_model_touch` (`test-lane-contracts`). Their
  `n9_workspace` declares a `demo_entry:linux` image with no launch file, which
  is refused under `NROS_PROBE_FAILURE=refuse`. The rows only compile their
  staged crate with `cargo check` and read what C1 writes, so
  `compile-check-fixtures.sh` stages with `nros dev bindings` (C1 alone).

Searched beyond it: every `nros configure` / `nros sync` call in `justfile`,
`just/`, `scripts/`, `cmake/` and `.github/workflows/`. Each one either names
its image (and so already failed on a refusal), or configures a repository
workspace whose images either configure or are host-`skipped`. The logs of
the latest successful nightly (46825285031), live-peer (46825294057),
host-tests (46825289748) and post-submit (46873222132) runs hold 398+
`skipped` lines and no `not configured` line, so no opt-out flag was added. None of the four callers above needed one either:
each either configures its images correctly now, or asserts the refusal it expects.
