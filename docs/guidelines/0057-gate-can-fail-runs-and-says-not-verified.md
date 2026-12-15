---
guideline: 57
title: A gate can fail on its case, runs in a lane, and says NOT VERIFIED when blind
category: K
legacy:
- K1
- K2
- K3
- K4
status: active
source: []
gate:
- default-gates-run-somewhere
- lane-contracts
- gate-selftests
- workflow-steps-run-on-job-events
nets: []
incidents:
- 196
- 1452
- 1226
- 1043
- 1476
since: 2026-12
---

# GL-0057 — A gate can fail on its case, runs in a lane, and says NOT VERIFIED when blind

## Rule

A gate's population matches its rule, neither narrower nor wider; a
merge-gating lane runs it; and when it cannot see its subject it reports NOT
VERIFIED through the `nros_check_skip` ledger, never a pass.

## Why

A narrow gate passes on the case it names (issue 0196); a wide one is a
false red (1452); a gate no lane reaches answers nothing (1226); a blind gate
that passes is a lie (1043, 1476).

## How to apply

Audit it by mutation (README § Auditing, "Gate reach"): plant the defect,
run the gate as its lane does, restore. Fix a narrow population by deriving
it, never by widening a declaration. A gate in an affordability tier resolves
only artifacts its own job builds.

Re-read a gate's reach whenever its class recurs: `set -e` swallowing a status
(`set-e-bare-assignment`, 1249; `workflow-indexed-apt`, 1466); a git hook
leaking `GIT_DIR` (`hook-repo-side-effects`, 0986/1465); `rerun-if-env-changed`
on a PATH-valued variable (`path-env-fingerprints`, 0491); a configure-time
emitter with no reconfigure edge (`codegen-tool-reconfigure`, 1018); a usage
requirement conditioned on the build tree (`runtime-umbrella-link-sites`,
1467); a build reading the root from the environment (`repo-dir-readers`,
1280/1641).

A failure message names the cell to write and the row that wants it, never
index tuples (issue 1226).
