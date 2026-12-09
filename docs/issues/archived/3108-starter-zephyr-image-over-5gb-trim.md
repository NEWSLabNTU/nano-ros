---
id: 3108
title: "The Zephyr starter image outgrew its 5 GB compressed budget; the budget was raised to 5.5 GB, and the image should come back under 5"
status: migrated
type: tech-debt
severity: medium
area: [release, ci, docs]
related: [rfc-0127, phase-590]
found: 2026-12-04
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5792
---
## What happened
The 0.6.0-nros12 release dry run failed one job: `starter image (starter-zephyr)`.
`scripts/ci/starter-image.sh` measured the image at

```
16.32 GB raw, 5.00 GB compressed (gzip -6); budget 5.00 GB
```

and refused it, because the compressed size was over 5e9 bytes by less than
0.1%. The same image was 16.30 GB raw and 4.99 GB compressed on the 11-26 dry
run, so it reached the limit by slow growth, not by one large addition.
Nothing was pushed: on a dry run the images are built and checked, never
pushed. A publish was not attempted, because `release-nros.yml` creates the
release BEFORE its image jobs run, so publishing over a red image job ships a
release without its Zephyr image.

## Ruling
Maintainer ruling 2026-12-04: raise the `starter-zephyr` budget to 5.5 GB
(RFC-0127 D7, amended), cherry-pick the change to `release/nros12`, and bring
the image back under 5 GB as follow-up work. On D7's link (100 Mbit/s shared by
30 seats) 5.5 GB is 220 minutes for a room against 5 GB's 200.

The budget has four statements, all moved together:
`scripts/ci/starter-image.sh` (the build-time check),
`scripts/probe/verify-starter-image.sh` (the `image` probe track), the D7
table in `docs/design/0127-starter-image.md`, and the comment in
`.github/workflows/starter-image.yml`.

## What closes this
The Zephyr starter image measures under 5 GB compressed again, and D7's
budget goes back to 5 GB. Start from the image's own layers
(`docker history --no-trunc`) against the 11-26 build. Candidates by what
the index gained since then: the Zephyr workspace's module set, the
`nros setup` store the image bakes, and per-target toolchains a Zephyr
`native_sim` starter never uses.
