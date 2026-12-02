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

Searched: every `nros configure` / `nros sync` call in `justfile`, `just/`,
`scripts/`, `cmake/` and `.github/workflows/`. Every call either names its
image (and so already failed on a refusal), or is a bare configure of a
repository workspace whose images either configure or are host-`skipped`.
CI logs of the latest successful nightly (46825285031), live-peer
(46825294057), host-tests (46825289748) and post-submit (46873222132) runs
hold 398+ `skipped` lines and no `not configured` line, so no wrapper here
depended on a refused image exiting 0, and no opt-out flag was added.
