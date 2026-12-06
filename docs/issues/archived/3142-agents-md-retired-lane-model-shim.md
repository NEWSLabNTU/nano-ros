---
id: 3142
title: "AGENTS.md still describes a retired lane word, a committed system model and the `--locked` cargo shim"
status: resolved
type: tech-debt
severity: medium
area: [docs]
related: [phase-500, phase-330, phase-485]
found: 2026-12-06
resolved: 2026-12-06
---
## Seen

A `/audit quick H` run on main `67b39a287d` (2026-12-06) read the
contributor docs against the tree (guideline GL-0047: contributor docs
describe the project as it is). Three statements in `AGENTS.md` describe
things that are gone:

1. **`AGENTS.md:167`** gives the fixture lanes as
   `lane=<all|native|tier1|tier2|tier2-nightly>`. `native` is a retired
   host word (phase-500 W5): `scripts/build/fixture-lane.sh` lists it in
   `_NROS_RETIRED_HOST_TOKENS`, and the lane is `linux`. CLAUDE.md already
   says `lane=<all|linux|tier1|tier2|tier2-nightly>`. The same line cites
   `docs/roadmap/phase-329-test-taxonomy-completion.md`; that doc is now in
   `docs/roadmap/archived/`.
2. **`AGENTS.md:270`** says "the committed `config/system_model.yaml` is
   regenerated from it and is transitioning to a pure build artifact". No
   such file is tracked. SystemModels are build artifacts, never committed
   (phase-330 W4.a/W7), and `check-no-tracked-models` holds that.
3. **`AGENTS.md:272`** says "the `--locked` cargo shim refuses stale tracked
   locks". The shim is retired (phase-485 W4, RFC-0104 D9). Lock enforcement
   is now the set comparison in `nros build` and `check-cargo-registry-pins`.

## Why no gate caught it

`check-markdown-links` reads `[text](path)` links only. Items 1 and 2 name
paths in backticks, so a moved or deleted path there is invisible to it.
The other two are prose claims about behaviour, which only a read catches.

## Fix

Rewrite the three passages to match CLAUDE.md:
- `lane=<all|linux|…>`, and the phase-329 link pointing at `archived/`;
- the system model as a build artifact, naming `check-no-tracked-models`;
- lock enforcement through `nros build` and `check-cargo-registry-pins`.

Docs only.

## Resolution (2026-12-06)

The three `AGENTS.md` passages now match CLAUDE.md:
- the fixture lane list reads `lane=<all|linux|tier1|tier2|tier2-nightly>`,
  and phase-329 is a real link to its archived path, which
  `check-markdown-links` resolves;
- system models are described as build artifacts under
  `<ws>/build/nros/models/`, held by `check-no-tracked-models`;
- lock files are described as held to the pin set by
  `check-cargo-registry-pins` and moved with `nros update --crate`.

A gate that would have caught the backticked phase-329 path is issue 3144.
