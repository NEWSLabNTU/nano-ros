---
id: 3156
title: "The shared-cache pull never converges: pulled entries keep the NAS's old mtime, so sccache evicts them first"
status: resolved
resolved: 2026-12-09
resolved_in: "pulled entries land fresh and the sync's state sits beside the cache (#5683); a host that does not push does not pull by default, because every remote entry is keyed at the runners' path"
type: bug
severity: high
area: [build, ci]
related: [5202, phase-596]
found: 2026-12-08
---
## Seen

On 175, three pulls about 1.5 h apart, with no interim env, each reported:

    pull: 958766 entries missing in the last 7 days; fetching the newest 20000

The missing count was the same every time. Two pulls ended `PARTIAL` at
12000/20000 inside the 300 s budget. The third ended `PARTIAL` at
8000/20000, after chunk 5/10 failed with rc 124 and "rsync receiver write
error". So "the next pull fetches the rest" did not happen. 175's local
cache dir was at 31 G, against the 30 G cap.

## Measured

**The NAS side holds every name, so it is not the cause.** On 2026-12-08, a
read-only listing from 118 found 1,364,481 files (905.4 GiB) and 66 manifests
from the last 7 days. Those manifests name 960,910 unique entries, and
**0 are absent** from the NAS. All of the newest 20000 are present (14.9 GiB).
So `--ignore-missing-args` is not silently skipping absent entries. 175's
958,766 missing means it held about 2,100 of the 960,910 names locally.

**sccache evicts the pulled entries first.** The pull ran rsync with `-a`,
so every pulled entry kept its NAS upload time: days older than anything the
host had built itself. sccache's disk cache is an LRU ordered by mtime, and
it trims to `SCCACHE_CACHE_SIZE` on its next write. Measured with sccache
0.17.0 on 118, in a scratch dir:
- 20 "local" 1 MiB files (mtime now) and 20 "pulled" ones (mtime 3 days
  ago), cap 30M;
- starting the server trims nothing;
- one compile (one write) trims to the cap: **11 pulled files evicted,
  0 local**.

A host at its cap therefore throws away what it just pulled at its first
compile. The next pull finds the same newest names missing and fetches
them again. That is the identical count.

**175's own numbers (2026-12-08) agree, and add two more defects.**
- 52,093 of its 66,898 cache files were written in the last 3 hours: the
  cache turns over at the rate the pulls fill it.
- `SCCACHE_CACHE_SIZE` was EMPTY after `nros_shared_cache_env`. The justfile
  exports 30G, but a server the pull restarts outside `just` got sccache's
  own 10G default, with 31G on disk.
- Its local manifest dir, `.nros-shared-cache-manifests`, was empty right
  after a pull. The sync kept its state INSIDE `SCCACHE_DIR`, and sccache's
  LRU walks every file there. Measured on 0.17.0: three day-old manifests
  inside the dir were all evicted by one compile, while 25 fresh entries
  stayed. The push marker, the stamps and the `local-*` push records sit in
  the same place.
- The "receiver write error" is not a disk fault (310 G free, owner and mode
  right). It reads `rsync: [Receiver] write error: Broken pipe (32)` with
  rc 124, which is rsync's message when `timeout` kills it at the deadline.

## Fix (this PR)

- Pulled entries land with the pull's time (`rsync --no-times` for entries,
  in both the manifest pull and the whole-tree fallback). Manifests keep
  their upload time, because the pull orders and filters by it.
- The sync's state (manifests, marker, stamps) moves BESIDE the cache dir,
  to `<SCCACHE_DIR>.sync/`, where sccache never evicts. A marker from before
  the move is carried over once.
- `nros_shared_cache_env` sets `SCCACHE_CACHE_SIZE` (an explicit value wins,
  else `NROS_SHARED_CACHE_SIZE`, else 30G), so every server caps at the same
  size, whoever starts it.

Tests cover each one, and each was mutation-checked: removing `--no-times`,
moving the manifests back inside, dropping the marker move, or dropping the
cap fails the suite.

## Still open

- **"Missing" will not go to zero, by design.** The 7-day want-set is
  960,910 entries, 625 GiB, against a 30 GiB local cap. A pull is useful when
  it fetches what the host is about to build (the newest), and success is
  the HIT rate, not the missing count. Re-measure after this lands: hits per
  gate on 175 and 133, and whether a second pull's count now drops by what
  the first fetched.
- Fetching 20000 entries (about 15 GiB) into a 30 GiB cache evicts half of
  the host's own working set, now that pulled entries are fresh. Whether the
  cap or PULL_MAX should move is a measurement, not a guess. W6's
  eviction PR (#5678) records the local cap and its basis.

## Re-measured after the fix (2026-12-09)

On 175, over 11 runs after #5683:
- The missing count grew, from 959k to 1.17M, as the runners kept pushing.
- Three gates in a row found exactly 1,162,457 entries missing, each after fetching 14-20k.
- The local cache sat at its 30 GiB max.

Since 2026-12-07 only runner jobs push, so every entry on the remote was compiled at the runners' path. A Rust key carries the checkout path, so those entries hit nothing at a worktree path (W6's two-path measurement: 0.44 %). And #5683 made pulled entries fresh, so a pull now evicts the host's own working set instead of itself.

The A/B on 175, one gate each, with the server zeroed at the gate's start:

| gate | pull | requests | hits | misses | hit rate | Rust | C/C++ |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| #5664 | on (20000) | 50,325 | 11,181 | 19,820 | 36.07 % | 39.01 % | 22.10 % |
| #5707 | off (`PULL_MAX=0`) | 49,575 | 10,779 | 19,713 | 35.35 % | 38.20 % | 22.10 % |

The pull bought 0.7 points, about 400 Rust hits, for up to 300 s and about 15 GiB of churn a gate. That is roughly 2 % of the 20000 entries it fetched. The two captures may not be at the same point in their gates: #5664's is its final one, and the request counts differ by 750. So 0.7 points is an upper estimate, not a precise one. 133, with 12 GiB free on its cache disk, pulled the same 20000 into a quick check that never built.

## Fix, part two

`same_path_host` in `shared-cache.sh` now decides both directions:
- A runner job (`GITHUB_ACTIONS=true`) or a host with `NROS_SHARED_CACHE_PUSH=1` pushes and pulls.
- Every other host does neither by default.
- `NROS_SHARED_CACHE_PULL_MAX=<n>` opts a host into the pull, and `0` turns off any host's pull.

The local cap stays 30G, which a worktree host now spends on its own working set.

The runners keep `PULL_MAX=20000` and 30G. Their cross-host hit count is read from #5678's `xhit-` manifests (phase-596 W6). When W6b gives Rust keys without the checkout path, worktree hosts rejoin both directions.
