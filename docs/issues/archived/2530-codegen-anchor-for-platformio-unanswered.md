---
id: 2530
title: "Does the PlatformIO integration get the codegen version anchor?"
status: resolved
type: design-question
severity: low
area: [codegen, integrations]
related: [rfc-0090]
found: 2026-11-14
resolved: 2026-12-07
---

**Moved here from RFC-0090 open question 3** when the RFC became Stable
(phase-555 W3, rule A1(a)).

RFC-0090 makes the codegen version the compatibility token: generated code
carries the version it was emitted for, and a consumer refuses a mismatch. The
PlatformIO integration under `integrations/` emitted with a soft failure when this was filed (it has `check_call()`ed
the bake since issue 1396).
Should it get the anchor too?

The ESP-IDF half of the question is moot: that integration was deleted in
phase-468 W2, and RFC-0065 D3 removed its build road.

## Resolution (2026-12-07)

Yes, with the cmake bootstrap's contract and no new choice.
`integrations/platformio/nros_codegen.py` now does before the bake what
`_nros_bootstrap_codegen_assert_accepted` does at configure:

- asks the CLI it found `--codegen-version`;
- reads the accepted range from the library's own
  `packages/core/nros-core/src/codegen_version.rs`, with cmake's anchoring
  (`nros_codegen_accepted_range`), the library located from where the hook
  sits rather than from `$NROS_REPO_DIR`;
- refuses a number outside the range, naming the CLI, both numbers, the tree
  and the remedy (`NROS_CLI=<path> pio run`, or the matching release).

Where cmake continues -- the CLI cannot answer `--codegen-version`, or the
range cannot be read -- the hook continues too, but prints a line naming what
it could not check (GL-0052). Cmake itself is silent at both points; that is
reported separately rather than copied.

An installed nano-ros carries the range at the same relative path: a
PlatformIO `lib_deps` clone is the whole repository, and a toolchain's
`share/nano-ros` stages `packages/core` whole (`scripts/stage-sdk-root.sh`).
The hook parses the file rather than asking the CLI for a range, because the
range belongs to the runtime being compiled (the library), not to the CLI: a
CLI's compiled-in range describes its own tree, and a flag that read another
tree would add a third "cannot answer" case for every CLI older than the flag.

The anchor lives in plain functions the gate imports without PlatformIO:
`just check platformio-codegen-anchor` covers in range (both ends), below,
above, a CLI that cannot answer, a missing or unreadable range, no tree, both
installed layouts, regex parity with cmake, and that the hook asks before it
bakes. RFC-0090 open question 3 is marked answered.
