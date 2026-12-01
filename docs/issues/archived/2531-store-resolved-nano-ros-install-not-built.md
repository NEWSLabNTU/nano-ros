---
id: 2531
title: "The store-resolved install RFC-0095 aims at is not built: `nros build` cannot fetch the nano-ros version a project pins"
status: resolved
type: feature
severity: medium
area: [setup, release]
related: [rfc-0095, rfc-0040, issue-3073]
found: 2026-11-14
resolved: 2026-12-02
resolved_in: "already built before filing: phase-443 W3/W4, phase-440 W6/W7, issues 2645 and 2770"
---

**Moved here from RFC-0095's "end state"** when the RFC became Stable
(phase-555 W3, rule A1(a)). RFC-0095 states the goal and says it "does not
implement that": it removes the assumptions that made it unreachable (phase-440,
complete).

The goal, from the RFC:

```
curl -fsSL <installer> | sh        # puts `nros` on PATH, nothing else
cd ~/my-robot
nros build
```

`nros` resolves the nano-ros version the project pins and builds against it,
the way `cargo` uses a `rust-toolchain.toml` without the user siting the Rust
source tree.

What is missing is the step that fetches and selects that version from the
store. RFC-0040 stays Draft until this exists (its D3 still describes the
contributor's checkout road); when it does, superseding RFC-0040 by RFC-0095 is
to be revisited.

## Resolution (2026-12-02): already built; audited item by item

This issue was moved here mechanically when RFC-0095 became Stable. By then the
missing step had already been built, mostly by phase-443 W3/W4 (the launcher,
2026-09-10) and phase-440 W6/W7. Audited on main `b489f2b76b`, against the
goal and each RFC-0095 decision it rests on:

| RFC-0095 | Where it is built | Evidence |
| --- | --- | --- |
| The goal: install the launcher, then `nros build` in a pinned project | the installed track of the book | Weekly book probes `pinned` and `pinned-newer` (guide/build/install-options.md), both green in the run of 2026-11-29 (46245821786). A project pinned to `0.6.0-nros10` builds on a host with no checkout. |
| D8: the shim reads the pin, ensures that toolchain and execs it | `packages/cli/nros-launcher` (`launch::resolve`, `dispatch::fetch`, `dispatch::exec`) | It parses no argv. A missing version is fetched with that release's own `share/nros/install.sh`; a `git` pin is built from source. `an_older_launcher_execs_the_newer_pinned_toolchain`, and the `launcher_*` tests. |
| D6: resolve and toolchain fetch are automatic; prerequisites are not | the launcher; `builder/preflight.rs` | A missing prerequisite is refused, naming its `nros setup` line. |
| D7: the pin moves only when the project says so | `nros-toolchain.toml` (`version`, `git` + `rev`, `path`; issue 2645); `nros pin` (issue 2770) | Bumping and rolling back reuse what the store holds. |
| D9: the first build writes the pin | `cmd/build.rs` (the pin writer), `nros-launcher/src/pin.rs` | It refuses to overwrite a pin, so no update moves it. |
| D11: the store can shrink | `nros toolchain list / remove / gc` | `remove` refuses while a pin names the version; `tests/store_reclaim.rs`. |
| D4: resolution is store first, checkout last | `nros locate` (RFC-0103 D3) | The one ladder. |

Two things the audit found that this issue does not cover:

- **A gap:** `nros self update` does not exist (`unrecognized subcommand
  'self'`). The comment `nros build` writes into every new
  `nros-toolchain.toml` says "`nros self update` moves the launcher and no
  pin", and RFC-0095 D7 names it. The documented update path is to re-run the
  installer with `--version <newer>`, then `nros pin <newer>`. This is the one
  remaining gap: [issue 3073](../3073-nros-self-update-missing.md), which the
  user ruled (2026-12-02) is to be built.
- **A residual naming divergence, deliberately deferred:** D2's
  `toolchains/<version>/` is a rename of today's `sdk/nros/<version>/`
  (phase-440 W7), and the launcher reads both.

RFC-0040, which waited on this, is superseded by RFC-0095 (the user's ruling
of 2026-12-02). Its retirement is a separate docs change.
