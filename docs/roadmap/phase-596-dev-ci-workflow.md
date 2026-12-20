# Phase 596 — Fast local loop, full verdict in CI

**Tracking:** #5211

Progress: see the tracking issue #5211

Implements
[RFC-0149](../design/0149-dev-ci-workflow.md). Tracking issue: [#5211](https://github.com/nano-ros-project/nano-ros/issues/5211); this doc and
the RFC are [#5198](https://github.com/nano-ros-project/nano-ros/issues/5198).
**Owners:** nros 118 (CI) leads; nros 139, nros 142, nros 175, nros 241 and nros 243 own the
items named below.

## Why

RFC-0149 gives the measurements:

- pull request open → merge takes 1.2 h at p50 and 38 h at p90;
- 2 of 30 merge-queue batches are ejected;
- a release cut takes 15+ days.

A code change waits for a local full gate, and the merge queue then repeats the same checks.

## Acceptance metrics

Measured before R1 and after R4. Each item says which metric it moves.

| Metric | Today | Target direction |
| --- | --- | --- |
| PR open → merge, p50 / p90 | 1.2 h / 38 h | p90 down |
| Merge-queue ejection rate | 2 / 30 | down |
| Flakes per week | to measure in R1 | down, each quarantined within the hour |
| Local time-to-push | to measure in R1 | down |
| Release cut days | 15+ | down (with RFC-0148) |
| Disk incidents | to measure in R1 | zero |

## Work items

### W1 — R1: the push policy (RFC-0149 D1)

- **Issue:** [#5199](https://github.com/nano-ros-project/nano-ros/issues/5199)
- **Owner:** nros 139 (from nros 118, 2026-12-05).
- `just ci quick [base]` (#5223, merged) is the step before a pull request goes ready: the diff
  picks (GL-0159) `check fast` alone, `check fast` plus clippy and the nextest `rdeps()` of the changed
  packages, or the full gate. Hosted CI must also be green at the head.
- AGENTS.md "Agent Practices" and GL-0058 say an agent runs `just ci quick` before a pull request goes ready, and
  that the merge queue's run is the full verdict. A local full gate is described as a debugging
  tool. The user approved #5223's CLAUDE.md change on 2026-12-02.
- **Acceptance:** the rule "Rust/C/CMake changes need a local full gate" no longer appears in
  AGENTS.md, CLAUDE.md or the guidelines. Local time-to-push is measured before and after.
- **Progress (2026-12-05, nros 139):**
  - AGENTS.md and GL-0058 now say: run `just ci quick` before a pull request
    goes ready, with hosted CI green at the head; the merge queue's batch run is
    the full verdict; a local `just ci gate` is a debugging tool for
    reproducing a queue red. The "why `just ci l1` locally is not optional"
    section is replaced, and the sample flow, the tier table and the verb list
    name `just ci quick`.
  - A sweep of AGENTS.md, `docs/guidelines/`, `docs/development/` and `book/`
    finds no remaining rule that a code change needs a local full gate.
    CLAUDE.md still carries four such lines. They are left for the user, and
    the pull request quotes them.
- **Progress (2026-12-09, nros 139):** a first half on 139 (docs `ci quick`
  109 s, docs `ci gate` 304 s, leaf `ci quick` 183 s). 139's host load kept
  moving under the rest, so the full set below was measured on one quieter
  host instead.
  - A core-crate diff needs `just setup-cli` before either command passes:
    `nros-core` is in the CLI's source closure, so the edit stales the in-tree
    CLI. `ci gate` then refuses at its `cli-fresh` precondition and runs
    nothing, and `ci quick`'s `check fast` goes red on the gates that call the
    CLI. That rebuild is part of a core diff's time-to-push and is timed
    separately.
  - A scratch commit under `packages/` without a changelog fragment or a
    `Changelog: none` trailer is red under both commands
    (`changelog-required`), as it should be.
- **Progress (2026-12-10, nros 139 with nros 243):** local time-to-push at
  f3e2c0f727 on nros 243's host (Ryzen 9950X, 16 cores / 32 threads, 60 GiB),
  with the shared `sccache` on. Each diff is a one-line comment in a scratch
  commit. Each timed run follows a warm-up run of the same command on a
  different comment, so it rebuilds only what the diff touches. Times are
  seconds, timed [warm-up]; load1 is the host's one-minute load average
  during the timed run [warm-up].

  | Diff | `just ci quick` | load1 | `just ci gate` | load1 |
  | --- | --- | --- | --- | --- |
  | docs only (`docs/roadmap/`) | 118.5 [134.4] | 11.6 [5.8] | 126.3 [126.1] ¹ | 11.8 [13.0] |
  | leaf crate (`nros-board-linux`) | 120.4 [139.8] | 11.0 [12.2] | 1951.5 [2337.9] | 6.3 [13.4] |
  | core crate (`nros-core`) ² | 648.1 [599.4] | 5.3 [10.2] | 2215.3 [2240.4] | 8.1 [8.6] |

  1. A docs-only `ci gate` on the dev lane runs `check fast` alone.
  2. Plus `just setup-cli` first: 17.0 [16.7] s before `ci quick`, 17.5
     [17.6] s before `ci gate`.

  - `ci quick` on a core diff runs `check fast`, clippy on `nros-core`, and
    nextest over `rdeps(=nros-core)`: 4,492 tests in 418 s. On a leaf diff it
    runs 10 tests. `ci gate` runs its 822 steps either way (a docs-only
    `check fast` is 725), and they take 1,922 s (leaf) and 2,188 s (core).
  - So a leaf diff reaches push in about 2 min instead of 33 min, and a core
    diff in about 11 min instead of 37 min.
  - Other users' jobs held load1 between 5 and 13 throughout, so each number
    carries its load1. A first set with `sccache` off gave the same shape:
    `ci gate` 1911.5 s (leaf) and 2781.5 s (core), `ci quick` 120.7 s and
    626.5 s.
  - Left for the acceptance: the merge-queue ejection rate over the two weeks
    after the policy change.

### W2 — R1: nextest filtersets for Rust selection (D2)

- **Issue:** [#5199](https://github.com/nano-ros-project/nano-ros/issues/5199)
- **Owner:** nros 139 (from nros 118, 2026-12-05).
- Rust tests are selected with `rdeps(<crate>)` over the crates the diff touches.
  `gate-tier.py` keeps the inputs that are not Rust.
- **Acceptance:** a change to one leaf crate runs that crate's reverse dependencies only, and a
  change to a core crate runs everything that depends on it.
- **Progress (2026-12-05, nros 139):**
  - The selection itself landed with `just ci quick` (#5223):
    `scripts/ci/quick-scope.py` names the changed packages,
    `scripts/ci/quick-filter.sh` turns them into `rdeps(=<pkg>) | …`, and
    `gate-tier.py` still sends every input that is not inside a package to the
    full gate.
  - `quick-scope.py --explain` prints, per workspace, the packages whose tests
    `rdeps()` selects. It reads the same graph nextest does
    (`cargo metadata --format-version=1 --all-features --filter-platform
    <host>`) and builds nothing. On the root workspace at 425456e46d:
    - leaf crate `nros-board-linux` selects its own tests only: **1 of 74**
      members (16 members are leaves);
    - core crate `nros-core` selects **43 of 74**: 40 that the unit lane runs
      (`nros`, `nros-node`, `nros-rmw`, every board and RMW backend…), plus
      `nros-tests` and the two xrce-cffi shims, which the unit lane excludes.
  - The self-test (rule `quick-scope` of `just check tool-tests`) checks the closure on a graph
    shaped like ours: a leaf selects itself, a core crate selects everything
    that reaches it, and two seeds union. Its negative control runs the same
    cases with `package(=x)`, which must fail the core case. A mutant
    `rdeps()` that returns the seeds alone turns the gate red.
- **Progress (2026-12-09, nros 139):** the live count, at 6e529c9d61, with the
  flags and exclusions `just ci quick` uses (`cargo nextest list
  --cargo-profile nros-relwithdebinfo --locked`, without `nros-tests` and the
  two xrce-cffi shims):

  | Filter | Packages with tests | Tests |
  | --- | --- | --- |
  | `all()` | 49 (of 69 listed) | 2,897 |
  | `rdeps(=nros-board-linux)` | 1 (`nros-board-linux`) | 10 |
  | `rdeps(=nros-core)` | 25 | 2,328 |

  - Checked against `--explain` at the same commit: the leaf selects 1 of 74
    members, itself; `nros-core` selects 43, and after the 3 the unit lane
    excludes, 40, of which 25 have tests. Those 25 are exactly the packages
    nextest selects, with no difference in either direction.
  - Listing is cheap next to a run: about 26 s for `all()` warm and about 1 s
    for each filter.
  - Both acceptance cases hold: the leaf runs its own tests only, and the core
    crate runs every dependent that has tests.

### W3 — R1: labels and `/claim` on GitHub (D3)

- The label families exist, `/claim` and `/release` landed in #5229, and the mirror and
  `just issues` came with #5208's work.
- **Issue:** [#5200](https://github.com/nano-ros-project/nano-ros/issues/5200)
- **Owner:** nros 175.
- Create the label families: `A-` area; `C-bug`, `C-limitation`, `C-tech-debt` and `C-tracking`;
  `S-held`, `S-parked`, `S-blocked` and `S-needs-ruling`; `P-` priority; and `R-blocker` with
  `R-nrosN`.
- A `/claim` command, run by a bot or an Action (#5229), takes claims only from an OWNER,
  MEMBER or COLLABORATOR, and assigns only an open, unassigned issue. It refuses an issue
  carrying `S-held` or `S-parked`, and one with an open linked PR: a closing keyword in the PR,
  or a link in the Development sidebar. A passing mention is not a link.
- A scheduled export mirrors the issues to a git branch or JSON. Agents read it through
  `just issues`. Only claims, labels and comments write to the API.
- **Acceptance:**
  - `/claim` refuses each case (an outside commenter, a closed issue, an assignee, a held or
    parked label, an open linked PR) and names the reason;
  - a PR that only mentions the issue does not block a claim;
  - `just issues` answers offline from the mirror;
  - no agent recipe polls the issues API.

### W4 — R2: disk floor and sweep (D6)

- **Issue:** [#5201](https://github.com/nano-ros-project/nano-ros/issues/5201)
- **Owner:** nros 241.
- The entry points refuse below a free-space floor and name what to clean. A weekly cargo-sweep
  plus a systemd-tmpfiles timer removes each agent's own ignored output, and only paths
  `git check-ignore` confirms.
- **Acceptance:** an entry point below the floor refuses, with the cleanup named. A sweep run
  deletes no tracked or unignored file. Disk incidents are counted.
- **Progress:**
  - On main from nros 118: the entry floor (`scripts/build/disk-floor.sh`), the during-run
    guard (`scripts/build/disk-guard.py`, #5297), the weekly sweep (`scripts/maint/
    disk-sweep.py`) and its user-timer install (`just setup-disk-sweep`, which runs a copy of
    the scripts since #5409). The timer is installed on 118 and 241.
  - Counting (this item's remaining gap): each refusal and each stop appends one event line
    to the user's `${XDG_STATE_HOME:-~/.local/state}/nano-ros/disk-incidents.jsonl`
    (`scripts/lib/disk_incidents.py`). Every `--apply` sweep run records a `sweep-run` line,
    so `just disk-incidents --hosts` lists the hosts the timer runs on without a hand-kept
    list. `just disk-incidents` counts incidents per host per ISO week.
  - The per-run proof: an `--apply` sweep takes each swept worktree's `git ls-files -co
    --exclude-standard` view before, and checks every path still exists after. A missing one
    fails the run and records a `sweep-loss` incident. `tests/disk-sweep-run-tests.sh` runs a
    real `--apply` against a stub sweep that deletes a tracked file.
  - A host's timer picks this up when `just setup-disk-sweep` is re-run there, after this
    lands.
  - **Reclaim before a gate** (2026-12-10, after 241's gate died at 9 GiB free on a shared
    disk and 241, 133 and 175 each trimmed merged worktrees by hand). `just disk-reclaim`
    (`scripts/maint/disk-reclaim.py`) deletes the build output of the caller's OWN worktrees
    that are merged at their current HEAD, and keeps the worktrees. Owner is the session's
    `nros-owner` marker, never the uid, since every session on a host is one unix user. It
    skips a tree a process runs in. A tree marked `nros-keep-warm` (`--keep <path>`; 241's
    g-warm) is never deleted from: its cargo target dirs get `cargo sweep --time 7` instead.
    On 241, g-warm's `build/metadata-probe` had reached 117G. `trim-caches` budgets only
    `corrosion-cargo` and `sizes-probe` (`.config/cache-budgets.toml`), and its
    least-recently-used eviction of whole units would leave the probe's one shared
    `.shared-target` cold. `disk-sweep` globbed `target*` at the top level only, so it
    missed the probe too. It now finds cargo target dirs by cargo's own marker anywhere
    under an ignored dir (`scripts/lib/build_output.py`, shared with `disk-reclaim`). It deletes only a directory git reports ignored AND a build tool
    marked as its output (cargo's `CACHEDIR.TAG`, cmake's `CMakeCache.txt`), re-checked
    with `git check-ignore`. The same tracked-file proof as the sweep applies. The entry
    floor runs it with `--apply` when free space is within 20 GiB of the floor
    (`NROS_DISK_RECLAIM=0` turns that off), only down to floor + 20 GiB. A refusal prints
    `--report`: every worktree's build output with its owner and merged state, and the
    mount's top-level dirs by owner, from sizes the weekly timer measures.

### W5 — R2: ephemeral self-hosted runners (D7)

- **Issue:** [#5203](https://github.com/nano-ros-project/nano-ros/issues/5203)
- **Owner:** nros 241.
- Self-hosted runners register with `--ephemeral`.
- **Acceptance:** two consecutive jobs on one runner see no file from each other, the run-matrix
  fixture tree included: job 2 sees nothing job 1 built. No build output is kept between jobs;
  the shared compiler cache (W6) keeps a clean build fast. The cost is measured: one tier-1 job's
  wall time with the warm tree against a clean tree with the shared cache.
- **Progress:**
  - On main from #5427: `_work` is a per-container volume removed with its container, the
    fixture tree is on its own role-keyed volume, and every self-hosted job starts with "The
    job workspace is empty" (`check-runner-fresh-workspace`). The runners were already
    `--ephemeral`, one container per job; the persistent `_work` volume was the leak.
  - The acceptance probe: `runner-isolation-probe.yml` (dispatch) runs two jobs back to back
    on one runner. Its labels name a host and a role, so they match one runner. Job 1 plants
    a marker named for the run in the workspace, `_work/<repo>`, `$HOME` and the temp dir;
    job 2 fails if it sees one, if it is in the same container, or if the runner has not been
    rolled out. A run whose second job lands on another runner is inconclusive and fails. Its
    logic and self-test are `scripts/ci/runner-isolation-probe.py`, in `just check
    runner-fresh-workspace`. A `host` input picks 241 (`heavy`, `queue`) or 118 (`big`), and
    a hosted first job refuses a pair that names no runner.
  - Runner hosts: 241 (`nros-heavy`, `nros-queue`) and 118. Neither has #5427 rolled out
    yet: on 241 `docker volume ls` still shows `nros-runner-work` and no fixture volume.
  - 2026-12-05, the user's ruling: "the runner should clean up the env before running the
    next task. The cache is now moved to the shared cache server." So the warm fixture tree is
    retired. It now lives in the job's own `_work` (`_work/<repo>/nros-fixture-tree`) and goes
    with the job. `fixture-tree.sh sync` removes every untracked and ignored file at job
    start (`git clean -ffdx`, and in each initialised submodule), so a runner whose tree
    persists starts clean too; this replaces the 7-day periodic cold run. The role-keyed
    `nros-runner-fixtures` volume, its link and its store are gone, and `SCCACHE_BASEDIRS`
    names both build roots under `_work`. The probe plants in the fixture tree and searches
    it, through a link if a runner still has one. This also closes the release-branch case
    (issue 3122): a release job no longer inherits main's untracked files.
  - The shared cache covers C and C++ too: the justfile exports
    `CMAKE_C_COMPILER_LAUNCHER` / `CMAKE_CXX_COMPILER_LAUNCHER` as
    `scripts/bin/sccache-no-jobserver` (the launcher the Zephyr leaves already used) when
    the justfile resolves an sccache, and the launcher runs that same binary: the pinned
    store copy, else a host install, never a store copy off the pin (issue 3133), so a cold cmake fixture is a cache hit for its C/C++ objects as well
    as its Rust. An image the stack floor walks still compiles uncached. The cost is measured
    after the rollout on 241, as tier-1 build minutes: clean with the rustc-only cache (a
    dispatch on main before this lands), then clean with the C/C++ launcher, against the warm
    baseline of the two weeks before (median 104 min, 26 runs).
  - 2026-12-07, rolled out on 241: the loop checkout went to fbf5c20839, with a rebuilt image
    and `SCCACHE_BASEDIRS` naming both build roots. Acceptance passed on both 241 runners, with
    job 2 seeing none of job 1's files on the same runner: heavy in run 47872386939, queue in
    run 47872719661. W5 stays open for 118's runner.
  - The same day, the queue runner stopped after its first real job (#5677). The loop
    empties `_work` from the host. A job's checkout makes 0755 directories, which narrow the
    ACL mask, so the host could not delete them, and the next container never started.
    `runner-store.sh` now removes what the host cannot as the container uid, in a throwaway
    container. The probe now plants such a tree, so a runner that cannot clean up fails it;
    the first runs above passed because their jobs wrote only flat files.
  - 2026-12-08, with that fix (#5679) on main and the probe planting the 0755 tree, acceptance
    passed again on both 241 runners: heavy in run 47961650238, queue in run 47961839244.
  - 241's earlier stores were retired with the user's OK, given directly on 2026-12-07:
    `work` (347G) and `work-queue` (21G).
  - 2026-12-08, 118 rolled out the same way (the sequence is now written in
    multi-agent-ci-workflow.md, "Updating a runner whose loop is live"). Its first clean
    tier-1 (run 48001059811) stopped at the 10 GiB disk floor with 67 GiB of fixtures built,
    because the retired warm tree (`work`, 97 GiB) was still on `/`. With the user's OK, the
    loop's `runner-store.sh --retire` removed `work` and `work-queue`, leaving 201 GiB free.
    Lesson, now a step in that sequence: on a disk-tight host, retire before the first clean
    job.
  - 2026-12-09, with #5688 (the probe's `host` input) on main, acceptance passed on 118's
    runner (`big`) in run 48309917417. Both jobs ran on `nano-ros-runner-newslab-118-server`,
    each in its own container, and job 2 saw none of job 1's files, the planted 0755 tree
    included. With 241's two runners, that is the isolation acceptance on every runner.
  - **The tier-1 cost, measured** (2026-12-10, nros 118, from the `tier 1 (cells)` job timings
    of `run-matrix.yml` since 2026-11-20). Since the rollouts, tier 1 has run only on 118's
    runner (`nros-big`). 241's runners have run no tier-1 job since 2026-12-03, so the clean
    sample is 118's. The two numbers per job are the `just build tier1` step and the whole
    job.
    - **Warm** (118's persistent tree, before its 2026-12-08 rollout; the 7 jobs whose build
      step finished): build median **34.1 min** (22.2–42.0), job median **47.2 min**.
    - **Clean, with the shared cache for Rust, C and C++** (after the rollout; C/C++ through
      af3abe8da3, on main since 2026-12-07): run 48068636267, build **53.1 min**, job 69.7 min;
      run 48243075482, build **45.1 min**, job 58.8 min.
    - So a clean tree costs **+11 to +19 min of build (+32 % to +56 %)** against the warm
      median. That is the price of starting every job clean (the user's 2026-12-05 ruling).
    - Not measured: clean with the Rust-only cache. 118's first clean job (run 48001059811)
      stopped at the disk floor at 37.9 min, before the retired tree was removed, and every
      later job already had the C/C++ launcher.
    - 241's warm baseline of 104 min (26 runs) was measured on a busier host and is not
      comparable with 118's 34.1. Each host is set against itself here.
    - Next lever on that gap: the shared cache's cross-host hits (#5678's `xhit-` manifests)
      and the registry crates' target-dir key (#6071).

### W6 — R3: shared compiler cache synced through the lab NAS (D5)

- **Issue:** [#5202](https://github.com/nano-ros-project/nano-ros/issues/5202)
- **Owners:** the user sets up the NAS folder and its age-cleanup task. nros 118 configures the
  hosts and measures.
- Each host keeps its local sccache directory and syncs it with the nano-ros cache folder on the
  NAS, using `rsync --ignore-existing` over SSH with the host's existing key. It pulls before a
  build with the sccache server stopped. After the build it pushes only the entries written
  since its last push (a timestamp file and `rsync --files-from`), never the full tree: 241's
  first full push timed out. The folder path is host configuration.
- If the NAS is unreachable, the sync is skipped and the build uses the local cache.
- `SCCACHE_BASEDIRS` is set in the sccache server's environment, with the version pinned. Only
  trusted lab hosts and the self-hosted runners push. The runners use a separate cache-only key
  that reaches the cache folder alone. A dedicated cache account replaces each lab host's own
  login later.
- Hosted GitHub runners keep the GitHub Actions cache. A cargo target directory is never shared
  across workspace roots (GL-0139).
- The WebDAV container with per-host tokens is the documented upgrade if the sync delay hurts.
- **Scope (user ruling, 2026-12-02): the runners first.** sccache 0.17's `SCCACHE_BASEDIRS`
  rewrites only C/C++ preprocessor output. A Rust key still carries the compile's cwd (the
  workspace root) and the `-C metadata` of a path dependency outside its workspace root. nros 175
  measured one commit at two checkout paths: 2/452 hits (0.44 %); at the same path, 99.43 %.
  So the shared cache serves the self-hosted runners, which build at one fixed path, and the
  same-path hosts. Agent worktrees keep their per-host cache until W6b lands.
- **Acceptance:**
  - a cold build of a commit another host built, after a sync, at the SAME checkout path
    (the runners' fixed path) shows **over 80%** cache hits, measured and recorded here.
    **Open.**
    - Measured 2026-12-02 by nros 175, at c54b36e32b with an identical sccache, rustc and path
      (`/mnt/mx500/aeon/nros-worktrees/nros-cache-accept`), seeded by 241: **330/454 =
      72.7 %**. The same host at the same path gives 99.4 %, so about 27 % of keys still carry
      something host-specific.
    - User ruling, 2026-12-02: merge for the runners now, and re-measure runner to runner once
      the NAS runner account exists.
    - Only if that is still under 80 %, trace the host inputs: a build script's
      `rustc-env`/`cfg` output, per-host environment the hasher reads, and host-local input
      files.
  - a build completes with the NAS unreachable;
  - a push after a build sends only the new entries and finishes within a minute;
  - the runners' key cannot read or write outside the cache folder;
  - local time-to-push is measured before and after.
- **Who pushes (measured 2026-12-05, one read-only NAS listing plus every manifest).** The NAS
  held **802.7 GiB in 1,221,850 entries** after 4 upload days, about 230 GiB a day.
  - **Who uploaded it** (the same listing plus all 56 manifests, each named after the pushing
    host; a manifest does not record the checkout path, so this is per host; a key two hosts
    both pushed counts for each, so the rows overlap by the 8.0 % below):

    | pushing host | entries its manifests name | GiB | share |
    | --- | ---: | ---: | ---: |
    | newslab-server133 (agent worktrees) | 520,212 | 360.9 | 44.4 % |
    | newslab-175-26-server (agent worktrees) | 187,765 | 146.5 | 18.0 % |
    | newslab-server-241 (agent worktrees) | 24,884 | 19.5 | 2.4 % |
    | runner container 1460ec2a66d9 | 108,146 | 27.7 | 3.4 % |
    | runner container 4539a60ba77a | 114,660 | 15.3 | 1.9 % |
    | named by no manifest (pushed before manifests, 12-02/03) | 390,608 | 272.6 | 33.5 % |

    By upload day, the agent hosts sent 264.6 GiB (12-04) and 241.4 GiB (12-05); the runners sent
    26.5 GiB as first uploader on 12-04 (one push each) and nothing since. So the ~230 GiB a day
    is agent worktrees, whose Rust keys carry their own checkout paths (the W6 scope ruling
    above).
  - **Cross-host hits: not measurable from what the NAS holds today.** A pull leaves no trace on
    the NAS and a hit never moves a NAS mtime. The closest proxy: **99,447 entries (8.0 %, 23.4
    GiB) were uploaded by more than one host**, i.e. the same key compiled independently on two
    hosts, a hit the sync could have given and did not. The eviction change adds an `xhit-`
    manifest naming each entry a host pulled and then hit, so the count can be read off the NAS.
  - **Push is restricted** to runner jobs (`GITHUB_ACTIONS=true`) and hosts that opt in because
    they build at a shared path (`NROS_SHARED_CACHE_PUSH=1`), until W6b's two-path acceptance
    passes. Every other host pulls and reports its cross-host hits.
  - **The pull did not converge** (issue 3156): 175's pulls each found the same ~958k entries
    missing. The pulled entries kept the NAS's old mtimes, so sccache's LRU evicted them
    first. The sync's own state lived inside `SCCACHE_DIR` and was evicted too. And a server
    started outside `just` had no cap. #5683 fixes all three.
  - **After #5683 the pull still did not pay on a worktree host** (issue 3156, measured on 175
    over 11 runs, 2026-12-08/09). Its missing count grew from 959k to 1.17M as the runners kept
    pushing, and three gates in a row found exactly 1,162,457 missing after fetching 14–20k
    each. One gate (#5664, stats zeroed at its start): 30.8 % hits (Rust 33.4 %, C/C++
    11.7 %), with the cache at its 30 GiB max. Only same-path hosts push, so every remote
    entry is keyed at the runners' path and hits nothing at a worktree path, and since #5683
    the ~15 GiB a pull brings is fresh, so it evicts the host's own entries. 133 (12 GiB free on
    its cache disk) pulled the same 20000 into a quick check that never built. So a host that
    does not push does not pull by default either (`same_path_host` in `shared-cache.sh`);
    `NROS_SHARED_CACHE_PULL_MAX=<n>` opts one in, and `0` turns any host off. The cap stays
    30G, which a worktree host now spends on its own working set; the runners keep 20000 and
    30G until #5678's `xhit-` manifests give their cross-host hit count. A/B on 175, one gate each, server zeroed at the gate's start: #5664 pulling, 11,181 hits of
    50,325 requests (36.07 %); #5707 with the pull off, 10,779 of 49,575 (35.35 %). The pull bought
    about 400 Rust hits (0.7 points) for up to 300 s and ~15 GiB of churn a gate.
  - **118's runner cache volume holds 52 GiB, in two parts** (measured 2026-12-08): the shared
    cache dir `nano-ros/` at 29 GiB, under its 30G cap, and 23 GiB in the volume's top-level
    `0`–`f` dirs (plus 0.7 GiB `preprocessor/`). That is the runner's own default sccache dir.
    It was still written until 2026-12-06 (61,595 files that day, which job is not yet
    attributed), and not once since the W5 rollout (0 files after 2026-12-08 01:30Z, against
    102,190 in `nano-ros/`). Nothing capped it while no server ran on it; with the user's OK it was
    deleted the same day (24 GiB), leaving only `nano-ros/`.
- **Eviction (user ruling, 2026-12-05: "The cache should have auto eviction rules").**
  - Local: sccache evicts its own dir at `SCCACHE_CACHE_SIZE`, which every nano-ros compile
    gets from `shared-cache-env.sh` (`NROS_SHARED_CACHE_SIZE`, default 30G).
  - NAS: `shared-cache.sh evict` prunes least recently used first, from ONE host
    (`NROS_SHARED_CACHE_EVICTOR=1`, a lease on the remote), daily. An entry's last use is the
    newest of its remote mtime and the newest manifest naming it; a push reports local hits as a
    `hit-` manifest, because a NAS mtime is the first upload and a hit never refreshes it.
  - **Measured basis:** the listing and breakdown under "Who pushes" above.
  - **Chosen: N = 7 days, cap = 512 GiB.** 7 days is the pull window: an entry no manifest of
    the last 7 days names is never pulled again. 512 GiB is 7 days at ~30 GiB a day (the
    runners' measured first day, rounded up) with 2.4x headroom, under 3 % of the free space.
    Re-measure after a week of runner-only pushes.
  - Dry run on the saved listing (2026-12-05): the cap binds, cutoff 2026-12-04 07:12, **414,956
    files, 307.4 GiB** would go (the oldest uploads, mostly the pre-manifest and agent ones);
    822,660 entries stay. The first real prune needs the user's OK.

### W6b — Rust keys without the checkout path: a carried sccache patch

- **Owner:** nros 118.
- **Measured: what the key carries** (118, 2026-12-10, stock sccache 0.17). sccache ignores
  `SCCACHE_BASEDIRS` for Rust: the key hashes the cwd, every `CARGO_*` value and the arguments
  verbatim. Two worktrees of one commit building `nros-node` + `nros`:
  - absolute target dir: 0/51 hits on the second path;
  - target dir inside each checkout (or a relative `CARGO_TARGET_DIR`): 25/51, the registry
    crates only;
  - same-path control: 51/51.

  With the prefix stripped, all 41 crates' hash inputs are identical, and with
  `--remap-path-prefix` the rlibs are byte-identical. So a patch fixes ROOT MEMBERS. It cannot
  fix a crate that depends on an out-of-root path crate: cargo puts that crate's absolute path in
  `-C metadata`, and it cascades to every dependent before sccache sees the command.
- **Measured: what the patch would buy** (175's #5724 full gate, 820/820, log-only sccache, each
  Rust compile classified by `w6b-sort-compiles.py`):

  | class | compiles | share | hits | patch fixes it? |
  | --- | ---: | ---: | ---: | --- |
  | root member | 3,035 | 12.2 % | 15 | yes |
  | other cargo root in the checkout | 108 | 0.4 % | 1 | no (out of root) |
  | out-of-root path dependency | 4,709 | 18.9 % | 1,529 | no (`-C metadata`) |
  | registry | 16,894 | 67.9 % | 8,060 | yes, but a relative target dir does too, unpatched (below) |
  | other (generated under `/tmp`) | 121 | 0.5 % | 0 | no |
  | **all Rust** | **24,867** | | | |

  What only the patch can win: +3,020 hits (12.1 % of Rust compiles), and only if every
  root-member miss were a cross-path miss. The registry misses come from the target dir, which a
  recipe change reaches without a patch. The patch also needs an SDK release (`0.17.0-nros2`)
  and a remap guard. Below the 25 % bar, so it is not carried.
- **Follow-up: the registry misses are the bigger lever.** 8,834 of 16,894 registry compiles
  missed. A registry crate's key holds no checkout path of its own, but an absolute
  `CARGO_TARGET_DIR` puts one in its arguments and `CARGO_*` environment. The two-worktree A/B
  above already shows this (0/51 with an absolute target dir against 25/51 with one inside each
  checkout, the 25 being the registry crates). 175 gates every PR in a new worktree path, so
  each gate re-keys every registry crate. About 30 recipe sites set an absolute
  `CARGO_TARGET_DIR` (`nros_scoped_target_dir` and others). Making it relative or path-free
  could be worth up to ~35 % of Rust compiles. Next: audit those sites, then confirm on a real
  gate in two worktrees before changing any.
- The proposal, not carried (see above): teach sccache's Rust hasher the basedirs, stripping
  the configured prefixes from the cwd, the path-valued arguments (`--out-dir`, `-L`,
  `--extern`, the source path) and the path-valued `CARGO_*` environment, as a patch in our
  pinned build (`0.17.0-nros2`, `nros-sdk-index.toml`) offered upstream like the other vendored
  forks. It cannot reach an out-of-root path dependency's `-C metadata`, which cargo computes.
- **Acceptance, if it is revisited:**
  - one commit built at two different checkout paths on one host, with the shared dir and
    basedirs configured, shows **over 80%** Rust cache hits on the second build;
  - the same check passes across two hosts after a sync;
  - agent worktrees then join the shared cache, and AGENTS.md drops the same-path limit.

### W7 — R4: flakes classified by the solo re-run (D4)

- **Issue:** [#5204](https://github.com/nano-ros-project/nano-ros/issues/5204)
- **Owner:** nros 118.
- No retries: `check-nextest-no-retries` and GL-0111 stay as they are. After a red,
  `just retest-failures-solo` re-runs the failures alone. A test that fails solo is a real
  failure. A test that passes solo enters `.config/flake-quarantine.toml` within the hour, with
  the solo pass as evidence, an expiry and an issue, and is fixed as a start race. The red
  verdict always stands.
- PASSED SOLO means "not reproduced alone", not "harmless". GitHub #6090 passed solo every
  time and was a real race (bash 5.1's `wait -n` losing an ended child, 1 in 2,400 rounds at
  8-way load; fixed in #6141). A test that touches processes or timing gets a loaded repro,
  many copies in parallel, before it is quarantined.
- **Acceptance:**
  - a planted start-race test is red in the lane and passes solo, and gets its quarantine entry;
  - a quarantine entry without evidence, an expiry or an issue is refused;
  - flakes per week are counted.
- **Progress (2026-12-10, nros 118):** all three acceptance items hold.
  - **The pieces were already on main (#5224):** `just retest-failures-solo`, `flake-triage.py`
    (FLAKE / DEFECT / not re-run, with a drafted entry), and `quarantine.py --check`. The check
    refuses an entry missing a field, an expired entry, and an issue that is closed or names
    nothing.
  - **The planted start race:** two tests in a crate of their own race for one lock file.
    `cargo nextest run -j2` fails `racer_b` in 0.003 s (the other test holds the lock).
    Alone, `-j1 -E 'test(=tests::racer_b)'`, it passes in 1.003 s. Both junit files are
    `tests/data/flake-race/`, with the crate's source beside them. Nothing compiles it,
    because a test may not.
  - **The end-to-end check:** `tests/flake-classify-tests.sh`, in `just check
    flake-quarantine`, runs the pipeline on that recorded race. It must classify FLAKE and
    draft an entry. The entry is refused with the `#N` placeholder or a closed issue, and
    accepted with an open one, against a mirror the test writes. `--demote` must take the
    failure out of the run. The same failure failing solo must be a defect, with no entry.
    An entry missing its evidence, expiry or issue must be refused.
  - **Flakes per week:** `just flakes` (`scripts/test/flake-count.py`) reads the quarantine
    file's git history. An entry added is a new flake, counted in its ISO week, and an entry
    removed is unquarantined. There is no second, hand-kept log. At 2026-12-10: W49 1 added,
    W42 1 unquarantined, W35 1 added; 1 quarantined now.

### W8 — R4: automatic triage of a red scheduled lane (D8)

  audit found every red scheduled run of the last day with an issue (below).
- **Issue:** [#5205](https://github.com/nano-ros-project/nano-ros/issues/5205)
- **Owner:** nros 142.
- A `workflow_run` failure workflow classifies by failed step with the triage scripts:
  - infrastructure → `gh run rerun --failed`;
  - flake → quarantine plus an issue;
  - new → an issue.

  This automates RFC-0148 D8 (phase-595 W9).
- **Acceptance:** one planted failure of each class gets the right action, and the release lanes'
  reds each have an issue the same day.
- **Built so far.** `lane-triage.yml` and `scripts/ci/lane-triage.py` already classify by failed
  step (nightly-triage's classifier), re-run an all-no-verdict run once and file one issue per
  (lane, job) (#5205's earlier commits). This item adds the rest:
  - a red job re-runs its failures solo on its own runner and publishes the report
    (`.github/actions/flake-triage`, first wired into `host-tests`' unit job). Its issue then
    says FLAKE or DEFECT, and a FLAKE's drafted quarantine entry carries `issue = "#<that
    issue>"`, which `check-flake-quarantine` resolves through `scripts/lib/issue_status.py`;
  - `lane-triage-drill.yml` plants the classes on hosted runners, dispatch only, from a
    `drill/*` branch. It takes two dispatches, because the re-run rule is per run:
    `class=infra` (re-run once, then an A-infra issue) and `class=verdict` (a start-race FLAKE
    and a DEFECT). Its `[drill]` issues close as soon as they are filed;
  - `lane-triage.py --audit 24` runs after each scheduled triage and lists any red scheduled
    run of the last day that no issue names.
- **Release lanes (2026-12-07).** The same solo re-run and `.github/actions/flake-triage`
  step now follow each red cell job of the release lanes: `nightly`'s per-board e2e job and
  `run-matrix`'s three cell jobs (tier 1, tier 2, tier 2 nightly). Each runs after its junit
  upload, so the uploaded junit stays the red run's. In `run-matrix` it reads the junit the
  `Collect` step copied, which exists only if that run's cells wrote one (issue 1991).
  `NROS_SOLO_RERUN_MAX=20` skips the re-run when more than 20 tests failed: that is a lane-wide
  break, and re-running each alone would outlast the job.
- **Acceptance met (2026-12-08).** Dispatched from `drill/w8-acceptance` at `main` `7a4c37e808`
  (after #5653):
  - `class=infra`: run 47935335350 failed, the triage re-ran it exactly once (attempt 2 failed
    too), and then filed #5680 (`A-ci`, `A-infra`): "re-run once automatically and went red
    again ... repair the lane". Triage runs 47935364229 (the re-run) and 47935435983 (the issue).
  - `class=verdict`: run 47935807275, triage 47935952138. The planted start race is #5682,
    FLAKE by its solo re-run (red 0.0 s, solo pass 0.5 s), with a drafted quarantine entry
    carrying `issue = "#5682"`; the planted always-red test is #5681, DEFECT (failed solo too,
    "never quarantine").
  - All three `[drill]` issues closed on filing. `lane-triage.py --audit 24` on 2026-12-08: 3 red
    scheduled runs in the last 24 h, 0 with no issue.
- **Issue route.** lane-triage files GitHub issues with the workflow's own `GITHUB_TOKEN`
  (`issues: write`, `actions: write`, no `contents: write`, no auto-PR). That is already the
  post-W11e route, so nothing changes for it at W11e (manager ruling, 2026-12-05).

### W9 — R4: first-pass review agent and CODEOWNERS (D9)

- **Issue:** [#5210](https://github.com/nano-ros-project/nano-ros/issues/5210)
- **Owner:** nros 118.
- Pull requests get a first-pass review from an agent, and `CODEOWNERS` routes review by path.
- **Acceptance:** the review bot's review arrives on every non-draft PR. (User ruling
  2026-12-02: the bot review is enough. The owners' review request cannot fire, because every
  PR is opened by the one owner's account and GitHub never asks a PR's author for a review.)

### W10 — `nros self update` evaluates axoupdater (D10)

- **Issue:** [#5207](https://github.com/nano-ros-project/nano-ros/issues/5207)
- **Owner:** nros 175, with phase-595 W8.
- Evaluate cargo-dist's `axoupdater` against RFC-0148's channels and RFC-0095 D7/D8 (never move
  a pin). Adopt it, or record why not.
- **Acceptance:** the evaluation is written in phase-595 W8, and `nros self update` uses its
  outcome.

### W11 — The migration to GitHub issues and tracking issues (D3)

- **Issue:** [#5208](https://github.com/nano-ros-project/nano-ros/issues/5208)
- **Owner:** the docs session, with nros 118 on the automation (the export mirror and
  `/claim`, W3).
- The open `docs/issues/` files (112 at `origin/main` on 2026-12-02, highest id 3075) become
  GitHub issues. The 2,875 archived files stay in-repo, read-only. GitHub's own numbering is
  already above 5000, so a new number never meets an old file id.
- The active phase docs each become a `C-tracking` issue. Under RFC-0149 D3's 2026-12-05
  amendment, each open work item is a sub-issue of it, and one Projects (v2) board carries
  Status, Phase, Release and Owner (W11i to W11l). Long measurements and rationale move into
  the RFC or a findings doc first.
- RFCs stay in `docs/design/`. `implements-tracked-by` names the tracking issue.
- From W11e on, a phase's tracking issue is its only live status; its doc is the design record
  (user ruling, 2026-12-02; W11e).
- The work runs as W11a to W11h below. Nothing is created on GitHub before W11d.
- **Acceptance:**
  - every open issue and every active phase is reachable on GitHub;
  - `just issues` works offline from the mirror;
  - every gate in W11f's list is ported or retired, and W11f records which;
  - guidelines GL-0084 (numbers reserved only with the `*-new` recipes) and GL-0085 are updated
    to the GitHub flow.

### W11a — The label mapping from frontmatter

- **Owner:** the docs session.
- `scripts/issues/migrate-plan.py` holds the mapping and reports any value it does not map. A
  value is never guessed: the plan is not complete while that report is non-empty.

  | Frontmatter | Label |
  | --- | --- |
  | `area`: build, cmake, toolchain, setup, sdk, submodules, templates, store | `A-build` |
  | `area`: ci, gates, census, runners | `A-ci` |
  | `area`: disk | `A-infra` |
  | `area`: testing, test, fixtures, qemu | `A-testing` |
  | `area`: release | `A-release` |
  | `area`: cli, tooling, orchestration, configure, run, launch | `A-cli` |
  | `area`: executor, runtime, memory, params, lifecycle, the API and language areas (rust among them), rmw, codegen and the rest of the core | `A-runtime` |
  | `area`: rmw-zenoh or zenoh; rmw-xrce or xrce; rmw-cyclonedds | `A-rmw-zenoh`; `A-rmw-xrce`; `A-rmw-cyclonedds` |
  | `area`: platform, boards, hardware, baremetal, smoltcp, can, px4, integrations | `A-platform` |
  | `area`: zephyr, freertos, nuttx, threadx | `A-zephyr`, `A-freertos`, `A-nuttx`, `A-threadx` |
  | `area`: book, docs, education, examples | `A-docs` |
  | `type`: bug; limitation; tech-debt, chore or perf; test-gap | `C-bug`; `C-limitation`; `C-tech-debt`; `C-test-gap` |
  | `type`: enhancement or feature | `C-feature` |
  | `type`: design-question | `C-feature` and `S-needs-ruling` |
  | `severity`: high, medium, low | `P-high`, `P-medium`, `P-low` |
  | a `**Held` or `**Parked` line in the body's first 40 lines | `S-held`, `S-parked` |
  | `status` | none: only `open` files move |

- Every file keeps its `related:` list as a line at the top of the new issue, and its relative
  links are rewritten to absolute links at the migration commit.
- **Acceptance:** the dry run at `origin/main` maps every value. On 2026-12-02 it gives 112
  issues and one held or parked marker.

### W11b — Phase docs readable as checklists

- **Owner:** the docs session, with each phase's owner.
- Each active phase's tracking issue is built from its `### Wn` items and their
  `- **Status:**` lines, the grammar `check-phase-item-status.py` already holds. A doc with no
  `### Wn` items is read from its own `- [x] I3:` checklist (phase-478, phase-566), or from items
  under another letter with status lines (phase-512's `### Hn`).
- On 2026-12-02, 15 active phase docs had items with no status line. They get their status
  lines first, in a sibling PR, which also lowers that gate's baseline. Phase-512's `### Hn`
  items get status lines in the same PR.
- Two docs are decided by hand:
  - phase-566 has every item done, so it gets no tracking issue and is archived;
  - phase-466 is a lane triage with no work items. `migrate-plan.py` maps it by hand: its
    tracking issue links the doc, with one box per lane of the measurement table, ticked when
    the latest status table calls that lane green.
- **Acceptance:** `migrate-plan.py` exits 0 at main: every value mapped, no unmarked item and
  no unmapped phase.

### W11c — The local mirror (nros 118)

- **Owner:** nros 118.
- A workflow on hosted runners, never self-hosted, writes every issue to `issues.jsonl` on an
  `issues-mirror` branch: one object per line with `number`, `title`, `state`, `labels`,
  `assignees`, `updatedAt`, the open linked PRs (the same relation `/claim` reads) and `body`.
  - It runs every 10 minutes and on `issues` and `issue_comment` events. One concurrency group
    serialises the runs, without cancelling one in progress, so two events cannot race the
    branch.
  - The branch is a single orphan commit, force-pushed each run, since nobody needs its
    history. It stays outside main's ruleset.
- `just issues` reads the mirror with `git fetch origin issues-mirror`, under a short timeout.
  That is a git fetch, not an API call, so no session spends the shared API quota to read
  issues.
  - If the fetch fails, it reads the last fetched ref and prints one line naming that ref's age.
  - With no ref ever fetched, it says to fetch. It never falls back to `docs/issues/`.
  - It keeps today's filters (`--area`, `--all`, an id, free text), with `--area` matching the
    `A-` labels. `--purpose` is dropped on the mirror and refuses with the reason: no open issue
    carries a `purpose:` field, and the archived adoption-probe stops that do stay readable in
    the repository (`just issues --ledger`, until W11g).
- **Acceptance:**
  - `just issues` answers from the mirror with the network down, and names the mirror's age;
  - an age check shows the mirror at most 15 minutes behind GitHub.

### W11d — The dry run, reviewed by the user

- **Owner:** the docs session.
- `migrate-plan.py --summary` and the full JSON plan go to the user, through the manager, with:
  - the number of issues to create, and the effect: each one notifies the repository's watchers;
  - the label counts, and the held and parked list;
  - the tracking issues, and anything the plan could not classify. **Nothing is created on GitHub until the user
  approves this plan in chat.**
- **Acceptance:** the user's approval is recorded here with its date.
- **Approved by the user on 2026-12-02**, as planned: 112 issues and 47 tracking issues (159
  in all), relayed by the manager to nros 118 for W11e.
- **That approval no longer applies** (user, 2026-12-05). A new dry run goes to the user only
  after the user approves D3's amendment. It also gives the sub-issue count and the items
  decided by hand (W11i). Nothing is created on GitHub before both approvals.

### W11e — Create the issues

- **Owner:** nros 118 runs it; the docs session checks the result.
- It starts only when the manager relays the user's W11d approval to nros 118, naming W11e.
- From the approved plan, one issue per record, in file-id order; then each phase's tracking
  issue, then its work items as sub-issues (W11i), each attached to its parent as it is made. It creates at most one issue
  every 3 seconds and stops at the first 403 or secondary rate limit.
- Each created number goes into `docs/issues/MIGRATED.jsonl`, one object per line, sorted by
  old id:
  - an issue: `{"old": "0883", "number": 5301, "title": "..."}`, where `old` is the zero-padded
    id as a string;
  - a tracking issue: `{"phase": 466, "number": 5302, "title": "..."}`.

  `MIGRATED.md` is generated from it, so the two cannot drift. Each created body ends with
  `<!-- nros-migrated: issue NNNN -->` or `<!-- nros-migrated: phase NNN -->`, so a rerun skips
  every record already created, and a stopped run resumes where it left off.
- In the same PR, the 112 files move to `docs/issues/archived/` with `status: migrated` and the
  new issue's link, so no open file is left behind.
- **The tracking issue is the only live status** (user ruling, 2026-12-02). In the same PR,
  every mapped phase doc loses its `- **Status:**` item lines and gains a `**Tracking:** #N`
  line under its title, written from `MIGRATED.jsonl`'s phase lines. The doc keeps its design
  text and rationale, so the doc and the issue can never disagree.
- **Acceptance:**
  - `MIGRATED.jsonl` holds one row per open file and one per tracking issue, and each new
    issue's header links back to its file or phase doc;
  - no mapped phase doc carries a status line, and each one's Tracking line matches
    `MIGRATED.jsonl`.

### W11f — Gates that read `docs/issues/` or the phase docs

- **Owner:** split between three sessions:
  - nros wtf ports `scripts/lib/issue_status.py` once, so every id resolver follows. It accepts
    an old id (through `MIGRATED.jsonl`) and a GitHub `#N` (through the mirror). It also takes
    `check-prose-issue-refs.py`, `check/check-changelog-issue-links.py`, the API-parity ledger's
    `ledger_files.py`, `check-interop-verdicts` and the make stall watchdog. The helper's four
    callers (the rmw API-parity, ABI-shape, agnostic and slot-producer gates) follow it.
    `check-roadmap-claims` and `check-user-text-dev-verbs`, which each repeat the lookup, move
    onto it;
  - the docs session takes `check-doc-refs.sh`, `check-markdown-links.py` and `book-move.py`, for
    links into `docs/issues/`;
  - nros 118 takes the rest.
- **How text names an issue after W11e:**
  - `issue #N` or the issue's full GitHub URL is the new spelling;
  - `issue NNNN`, an old four-digit id, still resolves through `MIGRATED.jsonl` until a later
    sweep rewrites it. A leading-zero `#0NNN` is always an old id, since GitHub never writes one;
  - before W11e, a mechanical sweep (nros wtf, its own PR) rewrites the 864 legacy `issue #N`
    references, which mean old ids, to `issue 0NNN` wherever that file exists, and lists the
    rest for review by hand. After it, `issue #N` means only a GitHub issue, and the gates refuse
    a new legacy-style one;
  - a bare `#N` is refused where a deferral or a `gap` row must name an issue, since it reads
    the same as a pull request number.
- Each gate is ported to the mirror or retired, and its PR says which. A gate that reads the
  mirror reports NOT VERIFIED, not a failure, when the mirror is unavailable. The gates:
  - `check-issue-index.sh` and `gen-issue-index.py` (the generated index);
  - `scripts/ci/issue-ids-check.sh` (id reservation);
  - `check-archived-issue-status.py`;
  - `check-issue-phase-links.py`;
  - `check-prose-issue-refs.py`, which must accept a GitHub `#NNNN` and an archived file;
  - `check-doc-refs.sh` and `check-markdown-links.py`, for issue links;
  - `check/check-changelog-issue-links.py`;
  - `test/quarantine.py`, whose `issue = "NNNN"` entries name an issue, including those that
    W7's flake triage writes;
  - `check-rfc-phase-tracking.py`, `check-phase-item-status.py`, `check-roadmap-status.sh`,
    `check-roadmap-boxes.py` and `check-roadmap-claims.py`, for the phase side. After W11e:
    - `check-phase-item-status.py` requires status lines only in an unmapped doc. In a mapped
      doc it refuses a status line and requires the Tracking line;
    - `check-roadmap-status.sh` requires a mapped doc's Tracking line to match
      `MIGRATED.jsonl`, and the issue to be a `C-tracking` issue in the mirror;
    - archiving a mapped phase needs its tracking issue closed (NOT VERIFIED offline);
    - `check-roadmap-boxes.py` retires.

  About 30 more check scripts name `docs/issues` only to leave it out of a scan. The item
  confirms each of them.
- **Acceptance:** no gate reads a retired path.

#### Scripts that name docs/issues

Confirmed against main at 5b2ef9fb10: every script outside the ported set that names
`docs/issues`. Classes: PORTED (reads issues through `scripts/lib/issue_status.py`, accepts an
old id, a migrated id and `issue #N`, and reports NOT VERIFIED without the mirror); EXCLUDE (leaves
the directory out of a scan; W11e only widens what is left out); TEXT and COMMENT (a path in a
message or docstring); FIXTURE (a self-test string); TOOL (migration or transitional, not a gate);
OPEN (still to port).

| Script | Class | Note |
|---|---|---|
| check-archived-issue-status (deleted by GitHub #7181) | PORTED | nros 118, #5661 |
| `scripts/check-doc-refs.sh`, `scripts/check-markdown-links.py`, `scripts/book-move.py` | PORTED | docs session, #5668 |
| `scripts/check-prose-issue-refs.py`, `scripts/check/check-changelog-issue-links.py` | PORTED | #5556 |
| `scripts/check-phase-item-status.py`, `scripts/check-roadmap-status.sh` | PORTED | #5661; the mapped-doc predicate is `scripts/lib/phase_doc.py` |
| `scripts/check-rfc-phase-tracking.py` | PORTED | reads a phase doc without its item status lines, so its verdict survives the rewrite |
| check-issue-phase-links (deleted by GitHub #7181) | PORTED | a migrated id's `issue #N` is a back-link and a citation; its state comes from the mirror |
| `scripts/gen-issue-index.py`, check-issue-index (deleted by GitHub #7181) | PORTED | a mapped id whose file is still live keeps its row, naming its GitHub issue; a moved file leaves the list |
| `scripts/check-c-executor-remove-coverage.py` | PORTED | an `UNREMOVABLE` row needs an OPEN issue (`why_not_open`); dormant, self-tested |
| `scripts/guidelines.py` | PORTED | an `incidents` entry names an issue in any state; the exclusion at the guideline scan stays |
| `scripts/check-cadence-jobs.py` | PORTED | a baseline `issue` is an int old id or a `"#N"` string; dormant, self-tested |
| scripts/check-roadmap-boxes.py (deleted) | RETIRED | removed with its recipe and baseline; zero findings and an empty baseline when it went |
| `scripts/check-shim-codegen-target.py` | ported elsewhere | a gap marker's issue is judged through the resolver, `issue #N` included (the W11f references PR) |
| scripts/reserve-issue-id.sh (just issue-new) | OPEN | mints old-series ids and advises a file; retires in W11g |
| `scripts/ci/issue-ids-check.sh` | OPEN | retires in W11g |
| `scripts/issues.py` | TOOL | `--ledger` reads the files; retires in W11g |
| `scripts/issues/migrate-create.py`, `scripts/issues/migrate-plan.py`, `scripts/oneshot/sweep-legacy-issue-hash.py` | TOOL | the migration itself, correct by design |
| `scripts/check-host-platform-vocabulary.py`, `scripts/check-repo-dir-readers.py`, `scripts/check-retired-submodule-refs.sh`, `scripts/check-workflow-setup-spelling.py`, `scripts/check-xrce-agent-invocations.py`, `scripts/check-zenohd-flag-invocations.py`, `scripts/check/check-knob-ends.py` | EXCLUDE | a history prefix or prune; still correct |
| `scripts/check/check-cli-old-spellings.py`, `scripts/check/check-retired-cmake-names.py`, `scripts/check/check-retired-knob-spellings.py` | EXCLUDE | exempt `archived/` only, so W11e narrows their scan; never a red |
| `scripts/build/fixture-inventory.py`, `scripts/check-cargo-config-tracked.sh`, `scripts/check-rust-stdio-on-zephyr.py`, `scripts/check-zephyr-fixture-rows.py`, `scripts/check-cxx-standard-floor.py` | TEXT | named a live path for an issue already archived; now name `archived/` |
| `scripts/build/make-stall-watchdog.py`, `scripts/check-cpp-ffi-error-mapping.py`, `scripts/docs/gen-example-readmes.py` | TEXT | an archived path, which stays |
| `scripts/api_parity/ledger_files.py`, `scripts/check-cross-toolchain-provenance.py`, `scripts/check-hook-repo-side-effects.sh`, `scripts/lib/issues_mirror.py`, `just/check/tools.just`, `just/check/workflows.just` | COMMENT | history or an explanation; still true |
| `scripts/changelog-audit.py`, `scripts/check-cyclone-domain-not-pinned.py` | FIXTURE | self-test paths |

### W11g — Retire the `claim` and `issue-new` recipes (with nros wtf)

- **Owner:** the docs session, with nros wtf (`/claim`, #5229).
- The `issue-new` recipe retires: GitHub numbers the issue. The `claim` recipe and its family (`renew`,
  `supervise`, `release`, `steal`, `list`) also claim phase items, such as `phase-392-W3a`. Under
  GitHub, a phase item someone works on gets its own issue, linked from the tracking issue's
  checklist, and `/claim` takes that issue.
- The recipes go only after `/claim` is live (#5229 merged and dispatched once) and W11e is done.
  Until then both systems run, and an agent checks the GitHub assignee as well, as the `claim`
  recipe's comment already says.
- **Acceptance:** neither recipe exists; AGENTS.md and the guidelines name `/claim`.

### W11h — Guidelines and agent docs

- **Owner:** the docs session.
- GL-0084 and GL-0085, AGENTS.md and `docs/issues/README.md` describe the GitHub flow.
- A new phase: `just phase-new` still reserves the doc's number, and the author opens its
  `C-tracking` issue and adds the Tracking line before the first item starts.
  CLAUDE.md changes go to the user as an exact diff.
- **Acceptance:** no guideline or agent doc tells an agent to write a new `docs/issues/` file.

### W11i — Work items as sub-issues: the planner

  2026-12-09, and `--self-test` passes, covering a reused issue, a nested item, a finished item
  and each reported case.
- **Owner:** the docs session.
- Starts only after the user approves RFC-0149 D3's 2026-12-05 amendment. Approved
  2026-12-05 (#5529).
- Decided by hand, in the planner's `HAND_ITEMS`: W2 gets its own issue, since #5199 is W1's.
  W3 is DONE, as #5200 says. #5203 was closed by #5427's merge with W5 unfinished, and was
  reopened 2026-12-05.
- `scripts/issues/migrate-plan.py` emits one sub-issue record per open work item, linked to its
  parent: the phase's tracking issue, or the issue of the numbered item a lettered item sits
  under. It follows D3's rules:
  - an item with an `Issue:` line reuses that issue, renamed to `phase-NNN Wn — <title>`;
  - a finished item with no issue stays a ticked line in its parent's body;
  - an issue named by two items, and an item whose doc status disagrees with its issue's state,
    are reported for decision by hand, never guessed.
- It maps the six areas that are unmapped at main on 2026-12-05: `git`, `multi-session`,
  `merge-queue`, `scripts`, `qos` and `linux`.
- `--summary` gives the issue, tracking-issue and sub-issue counts, the label counts and the
  list decided by hand. It goes to the user through the manager (W11d).
- **Acceptance:** `migrate-plan.py` exits 0 at main, and its self-test covers a reused issue, a
  nested item, a finished item and each reported case.

### W11j — The board and its fields

- **Owner:** the docs session specifies it; nros 118 creates it once the credential exists.
- After nros12 publishes, and after both of the user's approvals.
- One organisation Projects (v2) board, "nano-ros work", with the fields and views of RFC-0149
  D3 (Status, Phase, Release, Owner; In review, Remaining in a phase, Release blockers, Held,
  By owner). GitHub's built-in workflows add every issue labelled `C-tracking` or
  `C-work-item` and set Done on close.
- **Needs from the user:** the merge-queue GitHub App granted **Projects: read and write** on
  the organisation (or, as the fallback, a personal access token with `project` scope).
- **Acceptance:** each view in RFC-0149 Appendix A answers on the real board.

### W11k — Status automation

- **Owner:** nros 118.
- After nros12 publishes, and after W11j.
- An Action, with a token minted from the App, sets Status at the agents' existing checkpoints:
  `/claim` sets In progress, a PR that closes the item sets In review, an `S-held`, `S-parked` or
  `S-blocked` label sets Held, and removing it restores In progress or Todo. Release follows
  the `R-nrosN` label.
- `/claim <session name>` writes the name into Owner; `/release` clears it.
- **Acceptance:** each row of D3's Status table moves a test item on the board; `/claim nros 118`
  sets Owner and Status together.

### W11l — The mirror's board fields and `just issues` filters

- **Owner:** nros 118 (the mirror); the docs session (the recipe's help and the docs).
- After nros12 publishes, and after W11j.
- `issues.jsonl` gains `parent` and the board fields Status, Phase, Release and Owner, read
  with the App's token.
- `just issues` gains `--status <Status>`, `--phase N` and `--remaining N`, read from the
  mirror, offline like every other filter.
- **Acceptance:** `just issues --remaining 596` lists phase-596's open items with their Status
  and Owner, with the network down.

### W12 — An issue triage loop for outside contributors

- **Issue:** [#6089](https://github.com/nano-ros-project/nano-ros/issues/6089)
- **Owner:** nros 118 (the tooling); nros 241 manager does the triage itself, from its CI check.
- Bug and feature issue forms (`.github/ISSUE_TEMPLATE/`) ask for the area, platform and
  board, RMW and repro steps, and apply `needs-triage`. Blank issues stay allowed:
  `automation.yml`'s `needs-triage` job (`scripts/ci/issue-needs-triage.py`) labels a new
  issue with no `A-`/`C-` label whose author has no write access.
- Board 21 has an "Untriaged" view (`label:needs-triage is:open`), and its Auto-add filter
  takes `needs-triage` as well as `C-tracking,C-work-item`.
- `just issues --untriaged` lists the queue from the mirror, with no API call.
- `CONTRIBUTING.md` "Reporting an issue" promises a first reply within one working day and
  says what triage does.
- **Acceptance:** a new issue from a non-maintainer, through either form or blank, carries
  `needs-triage`, is on board 21 in "Untriaged", and is listed by `just issues --untriaged`;
  a maintainer's issue with an `A-`/`C-` label is not.
