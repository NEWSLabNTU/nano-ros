# Phase 489 — CI build speed-up: the required gate first, then the build-bound lanes

**Status (2026-11-17). OPEN on two runner-side items: W2 and W6 are BLOCKED
on runner capacity and a pinned CI re-run. Every other item is DONE, and W7
is DROPPED.** The required gate is back under W1's target:
`gate.yml` on `merge_group` has a median of 20.1 min (range 16.1–37.5) over
the 20 successful runs after W8's last part landed (41874153706 …
41931428840, 2026-11-04/05), against 37.1 min before W8. Measured as below:
`createdAt` to `updatedAt` per run, jobs from `gh run view <id> --json jobs`.
The critical path is now split between two jobs of about the same length,
`check / template-copy-out [zephyr]` (median 19.5 min, longest in 14 of 20)
and `check / cli-tests + node-std-tests + launch-resolve-fresh` (19.1 min,
longest in the other 6). W1, W3 and W8's time target are met; W8's
"not the longest job in most runs" half is not, and is not worth chasing
(see W8). W4 met its acceptance on a hit and halved the miss path. W5's CI
acceptance is still not met: `check / fast` has a merge-group median of
12.1 min against the 6-min target. W2 is OFF (`NROS_GATE_SELF_HOSTED`
unset), and only one self-hosted runner is registered
(`nano-ros-runner-newslab-118-server`), so it stays off. W6 met its acceptance
locally; its CI no-change number is still unmeasured. W7 is moot because its
runner is no longer registered. Issues 2219, 2223, 2239, 2240 and 2254
are resolved.**

Status (2026-11-03), kept for history: the required gate had regressed to a
37.1 min `merge_group` median (range 24.4–41.5, runs 41381715200 …
41496872163, 2026-11-02), with `check / template-copy-out` the critical path
in every run (job median 36.9 min). It had joined the merge queue on
2026-10-17 (eda59e4126, issue 1453), after this phase's last measurement. W8
was opened for it.

Status (2026-10-15), kept for history: W1 and W3 met their acceptance; W4 met
it on a hit and cut the miss path by half; W5 landed, CI acceptance NOT met (PR
hit rate measured, 93.7 %; main's warm job was being cancelled, fixed in PR
#2200); W2 landed and was switched OFF again after a three-hour trial starved
the merge queue (PR #2177 since routed `check-cli-tests` and added its image
row, still off); W6 met its acceptance locally (869 s / 875 s no-change
re-runs, 9.2 % of 9479 s cold; PRs #2170 and #2248), the CI second-run number
pending on free runners; W7 handed to the runner operators.
Each item's own section has the post-merge numbers. The numbers below were measured from the GitHub Actions API over 2026-10-09 to 2026-10-10. They are
the baseline every work item is judged against. Implements no new RFC
decision. It continues the cost work of
[phase-353](archived/phase-353-build-and-fixture-cost.md),
[phase-367](archived/phase-367-build-and-sync-process-cost.md) and
[phase-410](archived/phase-410-ci-breadth-depth-restructure.md), and it sits
beside issue 1353 (hosted runners running out of disk), which several items
here relieve as a side effect.

## Why

Merge throughput is set by ONE job. `CI` from `gate.yml` is the only required
context, and every merge-queue batch waits on its `check` job. That job runs
on a GitHub-hosted `ubuntu-22.04` runner, and it runs its gates one after
another.

| Workflow (event) | Runs | Median wall | Max |
| --- | --- | --- | --- |
| `gate` (merge_group) | 44 | **49.3 min** | 54.0 |
| `gate` (pull_request) | 67 | **42.9 min** | 81.8 |
| `queue` (merge_group, self-hosted L3) | 17 | 24.8 min | 139.4 |
| `gate` (push) | 10 | 22.8 min | 39.5 |
| `post-submit` (push) | 25 | 9.7 min | 18.2 |
| `live-peer regression` (schedule) | 1 | 106.4 min | |
| `gate` (schedule, compile tier) | 1 | 91.3 min | |
| `run-matrix` (schedule) | 1 | 88.5 min | |
| `host-tests` (schedule) | 1 | 88.1 min | |
| `nightly` (schedule) | 2 | 53.9 min | 67.7 |

Two measurements settle where the time goes:

- **Queue wait is zero.** For merge_group and pull_request runs, the gate's
  `check` job starts within 0.1 min of being created. It then runs for
  33–52 min. All of the latency is the job's own run time, so more hosted
  capacity buys nothing.
- **Self-hosted capacity is now idle.** Since three runners came up
  (`newslab-118-server`, `newslab-133`, `newslab-server-241`) the self-hosted
  jobs wait 0 min. Before that, L3 waited 6–21 min. Most of the time one or
  none of the three is busy.

## Where the time goes

### The required path: `gate` / `check` (merge_group, 4 recent runs)

| Step | Median | Max |
| --- | --- | --- |
| `just check fast` | 10.0 min | 15.0 |
| `just test-lane-contracts` | 5.6 | 8.1 |
| `just check workspace-all` (host + embedded clippy) | 5.3 | 7.7 |
| `just check cli-tests` | 4.8 | 5.7 |
| Cache CLI build (restore-only) | **3.8** | 3.9 |
| `just test-unit` | 3.4 | 4.6 |
| `just check compile-smoke` (pull_request only) | 4.3 | 4.8 |
| everything under 2 min (setup, container init, the CLI build) | about 7 | |

Inside `just check fast`, the slowest gates on one batch were
`knob-single-reader` **270 s**, `probe-workspace-caps` **257 s** and
`api-parity` **167 s**. On another run `api-parity` took 190 s. The fast
line runs its gates in parallel, so these three set its floor.

### The build-bound lanes

| Lane | Dominant step | Time |
| --- | --- | --- |
| live-peer regression, board-IS-runner job | Build the fixtures those rows resolve | **84.5 min** (the cells run in 10.4) |
| live-peer regression, board-NOT-runner job | Build the fixtures those rows resolve | 33.7 |
| gate (schedule) | `just check build` | **44.4** (also where issue 1353's disk runs out) |
| gate (schedule) | generate message bindings | **21.7** |
| host-tests (schedule) | `just ci tier1 gates` | **56.9** |
| host-tests (schedule) | generate message bindings | **18.7** |
| run-matrix (schedule) | `just build tier1` / `just build tier2` | 31.3 / 27.8 |
| nightly | Build (nuttx) / Build (freertos) / `just build tier2-nightly` / Build (threadx_linux) | 46.5 / 36.2 / 28.9 / 22.7 |

### A slow runner

`newslab-server-241` ran L3 in 16, 17, 31 and **58** min, against 10–12 min
on `newslab-118-server` and `newslab-133`. The 139-min `queue` maximum above
is that runner.

## Work items

Ordered by expected payoff on the merge rate.

### W1 — split the required `check` job into parallel jobs

- **Status:** DONE (2026-10-12)

The seven steps in the table above are independent: fast, lane-contracts,
workspace-all, cli-tests, test-unit and compile-smoke. Run them as sibling
jobs that the `CI` aggregator waits on, so the critical path is the longest
one (`check fast`, about 10–15 min) plus setup, not their sum (about 33 min).

The aggregator stays the ONE required context ([GL-0094](../guidelines/0094-required-check-is-ci-only.md): never add a job
name to the required set). Each sibling restores the same CLI cache, which
W3 makes cheap.

**Acceptance:** median `gate` (merge_group) wall time under 25 min over 20
batches, with the same gates run. `check-lane-contracts` and
`check-default-gates-run-somewhere` must still prove every gate runs.

**Landed (2026-10-12).** `check` is now seven siblings — `check-fast`,
`check-compile-smoke` (PR), `check-cli-tests`, `check-workspace-all`,
`check-test-unit` and `check-lane-contracts` (merge group + nightly), and
`check-build` (the nightly-only tier, which needed a home too). Each runs the
gate steps it ran before under the same step `if:`, after the same setup, on
the same hosted runner. `CI` `needs:` all of them and excuses a skip only on an
event the sibling's own `if:` excludes. `check-default-gates-run-somewhere`
gained R3 (every gate job is in `CI`'s `needs:`, inspected, with an excuse list
equal to its `if:`), and `check-lane-contracts` now examines 32 merge-gating
lane invocations where it examined 3 — the single job's nightly
`generate-bindings` had exempted all of it.

**Acceptance met (measured 2026-10-12).** The 40 successful `gate`
merge-group runs from 05:02Z to 21:44Z, all after #2006 merged (00:12Z), have
a median of **15.2 min** (11.1–21.7) against the 25-min target and the
49.3-min baseline. Runs from the W2 trial below are excluded: their wall time
is runner queueing, not the gate.

### W2 — run the gate's heavy siblings on the self-hosted runners

- **Status:** BLOCKED (2026-11-17) on runner capacity, an operator decision
  outside this repo. The routing is in `gate.yml` and switched off
  (`vars.NROS_GATE_SELF_HOSTED` unset). Remaining step: enough runners that
  queue L3 and the siblings do not starve each other, then a green
  `workflow_dispatch` on the pool, then the variable on and the acceptance
  median taken. Three runners are registered again on 2026-11-17
  (`newslab-118-server`, `newslab-server-241`, `newslab-server-241-queue`),
  so the capacity question can be re-asked; nothing here has been re-tried.

Three self-hosted runners are idle most of the time, and they keep warm
`target/` directories that a hosted runner never has. Route the cargo-heavy
siblings from W1 (`workspace-all`, `cli-tests`, `test-unit`) to
`[self-hosted, linux, nros-big]`. Keep a hosted job for anything that must
prove a clean machine.

Watch the 0196 trap. A gate a self-hosted runner can satisfy only from
leftover workspace state (issue 1476's shape) is a false pass. Each moved
job must start from a clean checkout of its sources, keeping only the cargo
and sccache caches.

**Acceptance:** the moved siblings' median at least 40 % below their hosted
median, and no new "passes only on a warm runner" red when one runner is
re-provisioned.

**Landed (2026-10-12), switched OFF.** `check-workspace-all` and
`check-test-unit` carry an event-routed `runs-on`: `[self-hosted, linux,
nros-sdk-zephyr, nros-big]` (queue L3's label set — the embedded clippy half
needs `arm-none-eabi-gcc`) on `merge_group` / `workflow_dispatch` when
`vars.NROS_GATE_SELF_HOSTED == 'true'`, and the old hosted job in the CI image
otherwise. The container image is routed by the same condition: an EMPTY image
means no container, which the unprivileged runner container needs (measured on
a probe run, 38218504918: empty image ON-HOST, set image IN-CONTAINER, both
with the credentials block present). The variable is unset, so nothing moves
until an operator sets it after a green `workflow_dispatch` run on the pool.

Hosted baseline, first day after W1 (successful jobs, 2026-10-12, Actions API):

| Sibling | merge_group median (n) | pull_request median (n) |
| --- | --- | --- |
| `check-workspace-all` | 13.9 min (21) | 12.9 (20) |
| `check-test-unit` | 9.4 (21) | — |
| `check-cli-tests` | 14.6 (21) | 13.4 (20) |
| `check-fast` (stays hosted) | 17.9 (21) | 20.2 (18) |

What was decided, and why:

- **Merge group only, not pull requests.** The merge-group run sets merge
  throughput, so it is where a faster sibling pays. PR load was about twice the
  merge-group load that day (41 vs 21 runs), and three runners also carry queue
  L3 and the nightly lanes; routing both events would saturate the pool.
- **No pull request reaches the pool, so no fork PR does.** The repo is
  public and asks approval only of FIRST-TIME contributors.
  `check-workflow-runner-isolation` now parses the route
  (`scripts/lib/runner_route.py`) and refuses one whose condition admits
  `pull_request` / `pull_request_target`, is widened by `||`, or has a
  self-hosted fallback; any other expression stays fail closed.
  `check-workflow-just-provisioning` reads the hosted arm's image and refuses a
  container condition that differs from the `runs-on` one.
- **Its own interlock, default off.** While this was written, two of the three
  runners (`newslab-118-server`, `newslab-133`) showed online and idle and took
  no job for hours — every L3 that day ran on `newslab-server-241`, and nightly
  and run-matrix sat queued. A required-path job routed to that pool waits
  rather than fails, so `NROS_SELF_HOSTED_READY` (on, for L3, which nothing
  requires) was not reused.
- **`check-cli-tests` was held back, then routed (PR #2177).** With
  `/opt/ros/$ROS_DISTRO/share` present its `cli-tests` step runs the rosidl
  parity tests `--ignored`, and they FAIL on an absent interface package
  (`[NO-PKG]`, issue 1552). The runner image carried one ROS package (the zenoh
  router). PR #2177 adds `[prereq.ros-interface-packages]` to
  `nros-sdk-index.toml` — `std_msgs`, `geometry_msgs`, `sensor_msgs`,
  `example_interfaces`, measured from the `ros_input` / `ros_input_dir` call
  sites in `rosidl-codegen/tests/{parity,comparison}_test.rs`; the apt names
  derive from `ROS_DISTRO` (humble) like the router's — and
  `scripts/ci/runner-container.sh` puts them in its ROS layer
  (`AMENT_PREFIX_PATH` still unset; `ROS_DISTRO` in the image ENV is what the
  recipe's `/opt/ros/$ROS_DISTRO/share` probe reads). `check-cli-tests` now
  carries the same event-routed `runs-on` / `container` / clean-tree step as the
  other two, behind the same `vars.NROS_GATE_SELF_HOSTED`; with it unset the job
  is the hosted one it was. Checked only statically
  (`check-workflow-runner-isolation`, `check-workflow-just-provisioning`,
  `check-ci-image-apt-packages`, the generator's `--check`): no image was built
  and no run happened on the pool.

  **To re-enable, operators must:** rebuild the runner image
  (`scripts/ci/runner-container.sh <labels> --build`) and redeploy the runners;
  get the idle runners taking jobs again and settle capacity and labels (the
  trial's starvation, below, is not fixed by this); run a green
  `workflow_dispatch` of `gate.yml` on the pool; only then set the variable.
- **W7 is not routed around.** GitHub labels only select, never exclude, so
  keeping jobs off `newslab-server-241` needs a new label on the other two
  runners — a registration change (`NROS_RUNNER_LABELS`, re-applied on every
  ephemeral re-registration), out of scope here.

**Clean tree.** A self-hosted checkout lives in the `nros-runner-work` volume
and `actions/checkout` cleans only the superproject, so an earlier job's
submodule worktrees (its pin, its build output) survive. The first step after
checkout on the pool is `scripts/ci/self-hosted-clean-tree.sh`: it reports what
it found, deinits every live submodule, `git clean -ffdx`, refuses
`CARGO_TARGET_DIR` or a `build.target-dir` in the runner's cargo config, and
ASSERTS no untracked or ignored file and no submodule worktree remain before
any step runs. It keeps the cargo registry, sccache (left on its persistent
volume at the justfile's size — the hosted 1 GB would evict queue L3's warm
cache), rustup and the pinned SDK store. Checked by planting state in a scratch
clone: a submodule at an older commit with a stale `build/` inside, `target/`,
`target-embedded/`, `build/.fixtures-built`, a museum `nros`, an untracked
`generated/` — `--check` fails naming each, the clean leaves none, and the
job's own `git submodule update --init` then lands at this commit's pin.

**Trial (2026-10-13), switched off again.** A `workflow_dispatch` run on main
(38312520026) with the variable set put both siblings on `newslab-133`, green:
`workspace-all` 3–4 min, `test-unit` 1.5 min (1966 passed, 6 skipped). The
clean step ran in 1 s; the CLI restore + build and the resolver took about
80 s of the workspace-all job. The variable was then left on from 05:14Z to
08:20Z for merge groups:

| | `workspace-all` | `test-unit` |
| --- | --- | --- |
| run time on the pool (16 jobs, all green, all three runners) | 1.9–6.8 min | 1.3–6.2 min |
| hosted merge-group median, for comparison | 13.9 min | 9.4 min |
| **wait for a runner** | **5–122 min** | **10–164 min** |

The jobs are 60–85 % faster and the 40 % bar is cleared on run time, but a
gate run that took about 15 min end to end now waited an hour or more, so the
variable was unset. Two causes, both on the runner side: three runners now
carried queue L3 plus two siblings for each of up to five queue entries, and
`newslab-133` sat online and idle while about 14 routed jobs were queued —
the same symptom recorded above when this item was written. Jobs already
queued with the variable on kept their self-hosted `runs-on` and drained
over the following hours; none was cancelled, because cancelling a queue
entry's required check ejects the PR.

**Still to do, before the variable goes on again:** a runner that reports
idle must take queued work (an operator diagnosis, beside W7), and either
more runners or a label that keeps L3 and the siblings from competing for
the same three. `check-cli-tests` still needs the ROS interface packages in
the runner image. The acceptance median then needs the variable left on.

**Standing (2026-11-03): still off.** `vars.NROS_GATE_SELF_HOSTED` is unset,
and only one self-hosted runner is registered:
`nano-ros-runner-newslab-118-server`, a container started by hand that also
serves queue L3. The trial above starved three runners. One runner cannot
carry L3 plus a sibling for each of up to five queue entries, so the routing
stays off until there is capacity again. That is a runner-infra decision
outside this repo. The routed `runs-on` expressions stay in `gate.yml`, so
turning it back on needs no code change.

### W3 — make the CLI cache cost seconds, not 3.8 minutes

- **Status:** DONE (2026-10-12)

"Cache CLI build" restores `packages/cli/target` and
`nros-launch-resolve/target` on every event, in a constant 3.8 min. That is
a large tarball for one `nros` binary. Measure what the job actually needs.
If it is the binary plus the fingerprint for `setup-cli`'s freshness assert
(phase-429 W5), cache that alone, under a key that covers `source_stamp.rs`'s
full watch set. That closes the "key narrower than the stamp" gap the step's
own comment names.

**Acceptance:** restore under 30 s, and the phase-429 W5 freshness assert
still refuses a stale binary.

**Landed (2026-10-12).** The `check-*` siblings restore four files —
`nros`, `nros-launch-resolve`, its content stamp and its Python half (41 MB,
12.6 MB zstd) — under `nros-cli-bin-<os>-<sha256>` from
`scripts/ci/cli-bin-cache-key.sh`: the git index entries of `packages/cli`
plus every `cli-source-dirs.txt` dir (gitlinks, so the `play_launch` pin, are
in it) plus `rust-toolchain.toml`, a superset of the stamp. Main's old entry
was 2967 MB. The cache only pre-populates: every sibling still runs
`just setup-cli` (and `just setup-launch-resolve` where its tests need the
resolver), whose own freshness check skips or builds, then asserts
`source-stamp`. Measured locally: a
restored binary skips the build and `setup-launch-resolve` skips; a `.rs` or
`.jinja` edit makes `source-stamp` exit 1 and moves the key. `check-cli-tests`
alone still restores the full target tree for its test targets.

**Acceptance met (measured 2026-10-13).** Over the last 20 successful
merge-group runs, the restore step in `check-fast` took 0–1 s against the
30-s target and the 3.8-min baseline.

### W4 — stop regenerating message bindings from cold (19–22 min)

- **Status:** DONE (2026-10-13, PR #2072)

`just generate-bindings` costs 21.7 min in the scheduled `gate` and 18.7 min
in `host-tests`, every run. Before changing anything, find out which part is
codegen and which part is the cargo build of the generated crates. Then cache
the output keyed on its real inputs: the interface packages, the CLI's
codegen version (`codegen_version.rs`) and the ament set. Never key it on
time.

**Acceptance:** under 3 min on a cache hit. On a deliberate codegen change,
the cache misses and the fixtures rebuild (issue 1360's codegen-version gate
must still fire).

**Landed (2026-10-13, PR #2072).** Measured first, and the split was not the one the
title assumed: almost none of it is codegen.

| part of `just generate-bindings` (host-tests run 38200041441, 1153 s) | time |
| --- | --- |
| discovery + 222 standalone `nros generate-rust` | ~18 s |
| `nros sync` of the 9 Rust / bridge / empty workspaces | 0–39 s each, ~70 s |
| `nros sync` of the 15 C/C++ workspaces — the **metadata probe** | 58–122 s each, ~1070 s |

The probe is `metadata_probe_cmake`: one CMake project per workspace that
builds the component packages and links a recording executable against a real
`libnros_cpp.a`. Each workspace compiled its OWN copy of that runtime — the
C/C++ sibling of issue 0522, which had shared the Rust harness's target dir and
left this one alone. And the verb already had a freshness edge: every sidecar
carries `probe_inputs_key` (package sources + CLI source stamp + every crate
the probe compiles), so a tree with fresh sidecars runs the whole verb in
**14 s** locally — **9 s** with every probe build dir moved away, none of which
it recreates. The CI cost was missing persistence on a hit and an unshared
runtime on a miss. Both are fixed, in that order of importance:

- **The cache** (`gate` check-build and `host-tests`). `scripts/ci/bindings-cache.sh
  key` prints the key, the fallback prefix and the cached path list; the
  workflows restore before the verb and save right after it, and the job still
  runs `just generate-bindings`, whose own freshness regenerates anything
  stale. Cached: every gitignored `generated/` tree (with its `.sig` stamp) and
  every workspace member's `metadata/*.json` + `*.unprobeable` — 16 070 files,
  0.7 MB zstd — at fixed depths, because by save time the probe build dirs exist
  and a `**` both walks them and matches their own `metadata/` (60 files on a
  built tree). `check` refuses a cached path git tracks. Key: prefix
  `nros-bindings-v1-<os>-<arch>-<checkout path>-<ament>-<codegen>-`, where
  `<ament>` is `nros_generate_rust_ament_signature` (split out of the verb's own
  signature, so it is the same function) and `<codegen>` the three
  `codegen_version.rs`; then the CLI binary key (W3, a superset of the stamp
  every sidecar carries) plus the index entries of `examples/`, the test-bin
  roots, every `probe-source-dirs.txt` crate, `cmake/`, `zephyr/cmake` and the
  verb's scripts. A codegen bump moves the PREFIX, so nothing is restored and
  every generated tree and fixture rebuilds from cold; any other input moves
  only the suffix, so `restore-keys` restores the newest entry and the verb
  re-validates it package by package.
- **The miss path** — `configure_project` passes `-DNROS_SHARED_CARGO_ROOT` (issue
  0805's keyed mechanism; `nros_shared_cargo_dir` hashes the full cargo input
  set, so only identical configurations share) rooted where the Rust harness
  already shares (`$NROS_BUILD_ROOT` or `<checkout>/build`). 15 workspaces
  resolve to three keys (plain, `lifecycle,param_services`, `safety`). A
  pre-existing probe build dir keeps its real `cargo/` and does not share — the
  module's documented degrade, so nothing is wiped.

Results (4-core box, same core count as the hosted runner):

| case | before | after |
| --- | --- | --- |
| cache hit: restore into a tree with no outputs and no probe build dirs, run the verb | 1153 s (CI, no cache) | **10.2 s** |
| one C/C++ probe build, cold (`workspaces/cpp`) | 76 s | 23 s after `workspaces/c` filled the shared dir (`realtime-c`: 10 s) |
| whole verb after a CLI change (every sidecar stale) | 1441 s (warm unshared dirs) | **633 s** (fresh dirs, shared) |
| probe build dir per C/C++ workspace | ~1.6 GB | ~230 MB + one shared 1.5 GB per key |

The 177 sidecars the shared probes wrote are identical to the unshared ones
field for field, apart from `provenance` (which moved with the CLI stamp, as it
must). `check-gate-cache-keys-agree` gained a rule: every job running
`just generate-bindings`, in any workflow, takes its key, fallback and paths
from the key script's outputs, restores before the verb and saves after it
(self-test: six mutations).

**What a hit is worth, honestly.** The CLI source stamp is in every sidecar's
key, and `packages/cli` or a crate it compiles changed on most days of the week
this was written (0–64 commits a day), so night to night the scheduled lanes
will mostly take the miss path — now ~10 min instead of ~19–22 — and the
under-3-min hit is what the second lane of the same night (`gate` 02:1x then
`host-tests` 03:2x, same `main` commit, one cache scope) and every re-run get.

Measured on CI before merge, two `workflow_dispatch` runs of `host-tests` on
the PR branch (same commit, hosted `ubuntu-22.04`, CI image):

| run | restore | `just generate-bindings` | save |
| --- | --- | --- | --- |
| 38306090379 — cache empty, shared probe runtime | 1 s (miss) | **11.4 min** (was 18.7) | 3 s |
| 38308233601 — exact hit | 2 s | **14 s** | skipped |

The key step costs 1 s with the ament walk included.

**Scheduled runs on main (2026-10-13).** Both lanes took the miss path, as
predicted: `host-tests` 38341537002 spent 696 s in `generate message
bindings` (1154 s the night before), and the `gate` check-build sibling,
38336075498, spent 673 s (1420 s the night before). Restore and save cost
1–2 s each. Still to do: a night where the second lane lands on the first
lane's commit, to see the scheduled hit, and how often a night's first lane
gets a prefix hit rather than a cold restore.

### W5 — shorten the slowest fast-line gates

- **Status:** DONE (2026-10-12)

`knob-single-reader` (270 s), `probe-workspace-caps` (257 s) and
`api-parity` (167–190 s) set the fast line's floor, and the fast line also
runs in the `pre-push` hook, so every local push pays it too. Profile each:
a cold cargo build inside a gate, or a re-scan that could read a cached
index, is the usual cause. Fix only what the profile shows.

**Acceptance:** `just check fast` under 6 min wall on CI, and the `pre-push`
hook proportionally faster.

**Landed (2026-10-12).** Profiled each gate solo first. Every fix removes a
repetition; none narrows a check, adds a cross-run cache or skips work.

| gate | where the time went | fix | solo before → after |
|---|---|---|---|
| `knob-single-reader` | comment-stripping inside `readers_in`, i.e. once per (file, knob, spelling): 45 158 strips of 684 files | strip once per file; memoise the CMake-half strip on its own text | 180 s → 7 s |
| `probe-workspace-caps` | each case's `pkg_a_lib` compile waited on a cold cargo build of the runtime (69 of 72 s) | both cases name one `NROS_SHARED_CARGO_ROOT` (issue 0805's input-keyed dir) inside the run's tmpdir; headers and TU compiles stay per build tree | 135 s → 72 s |
| `rmw-ret-sign` | a per-slot regex rebuilt for every (line, slot): 53 M `re.search` calls | compile once, prefilter lines with the union, skip the empty `DUAL_RETURN` scan | 105 s → 8 s |
| `rmw-api-comparison`, `rmw-api-parity`, `rmw-slot-producers` | `consumers_in`: one search per slot per file | one look-ahead `finditer` per file | 21 → 8, 11 → 4, 10 → 4 s |
| `api-parity` | 92 of 93 CPU-s is the cold `cargo doc` (host builds 43 s, check 22 s, rustdoc ~25 s) | none; see below | 36 s |

Outputs of `knob-single-reader`, `rmw-ret-sign` and the three slot-producer
consumers are byte-identical before and after, and `consumers_in` was compared
over 1814 files and 50 000 fuzz inputs. Each gate still fails on its defect: a
second reader of `NROS_EXECUTOR_MAX_CBS`, a retired `NROS_DECLARED_MAX_QOS_DEPTH=`
under `cmake/`, the workspace-caps walk disabled (case A goes 3/5 red), a new
`rc < 0` on `create_session`, and a consumer planted on an inert slot.

`just check fast` at -P4 on the 4-core box: **424 s → 274 s wall**, busy CPU
1638 s → 1084 s. The lane runs at 4.0× effective parallelism, so it is
CPU-bound: its wall time is now total CPU divided by four, not the slowest
gate. New top five: `probe-workspace-caps` 100 s, `api-parity` 56 s,
`hook-repo-side-effects` 38 s, `rmw-doc-slot-names` 38 s, `rmw-ret-sign` 20 s
(contended times).

Deferred: `api-parity`'s rustdoc could skip JSON for third-party crates
(about 15 CPU-s), but a re-export of a third-party item would then drop off the
surface silently, so it is not done. A faster shared comment stripper
measured within noise outside cProfile.

**CI acceptance NOT met (measured 2026-10-13).** Over the last 20 successful
merge-group runs, the `just check fast` step took 363–735 s, median about
**11 min**, against the 6-min target and the 10.0-min baseline (4 runs). So
the local 424 s → 274 s did not reach CI at all, and why is not yet known:
the baseline is small, and since W1 the step shares no job with the others,
so that is not it. Still to do: profile the step on the hosted runner itself
(per-gate times from one run's log) before shaving more gates, and decide
whether the fast line belongs on a larger runner.

**Follow-up (2026-10-14, PR #2144): sccache hit rate, and the hardware.**
Two measured suspicions from the paragraph above, both now evidence.

*Hardware.* Every compiling gate job prints the CPU
(`scripts/ci/report-runner-hardware.sh`). The same `just check fast` landed
on `AMD EPYC 7763` (4 vCPU = 2 cores x 2 threads) and on `AMD EPYC 9V74`: busy
CPU 2385-2897 s on the first against 2118-2253 s on the second, and wall 607-736
s against 541-573 s, across runs of one change with the same cache state. That is the
bimodal spread the profile found; it is the runner pool, not the gates.

*Why sccache hit 3.7 %.* Reproduced on a fresh checkout with sccache 0.17.0:
a cold `just check fast` makes 1239 compile requests with 28 hits (CI: 1241
and 30). A second run on the same cache, same path, targets wiped: 74.5 %.
The same cache from a moved checkout: 40.8 %. Two causes, one fixed here:

1. **A tmpdir in the key.** Of the 208 misses that survive a same-path rerun,
   148 were `api-parity`'s `rustdoc-ours` build under a Python tempdir and 57
   `probe-workspace-caps` under `mktemp -d`: sccache's Rust key contains the
   cargo target dir's path. `SCCACHE_BASEDIRS` is supported by 0.17.0 and does
   NOT normalise a Rust key (a two-crate cargo project built under two sibling
   target dirs: 2 misses of 2, with and without it), so it is not used. Both
   gates now build under `<checkout>/tmp/gate-scratch/<name>`, emptied first
   and removed after (`scripts/lib/gate-scratch.sh`, `gate_scratch.py`,
   `init_stable_test_tmpdir`): only the NAME is stable, never the contents.
   Under `build/` it made `check-sizes-header-mirrors` verify mid-run and
   `check-fast-skip-allowlist` red on the PR's first run. The two gates alone,
   second run: 109 hits / 206 misses -> 310 / 5. Left alone: `rustprobe` and
   `build-root` tempdirs, 2 misses.
2. **The warm job warmed the wrong thing.** The cache a pull request
   restores holds what `warm-cache` compiled, which was the CLI build
   (`cargo test --no-run` on `packages/cli`) and none of `check-fast`'s ~1240
   requests. `warm-cache` now runs `just check fast` after the same
   provisioning, and saves with `!cancelled()`; it also runs on
   `workflow_dispatch` so a branch can prove it, and `ci-ok` hears it
   (`check-default-gates-run-somewhere`).

Cache sizing: the warm job's dir is 1.4 GiB on disk and 1415-1532 MiB as an
entry (the old 1 GiB cap was full with the CLI alone), so
`SCCACHE_CACHE_SIZE` is 2G in every job; `check-gate-cache-keys-agree` holds
one size and the warm ordering (`just check fast` after configure, before
save). Pool: 7.8 GB active after the runs below. An entry is per sha, so two
retained sccache entries are ~3 GB of the 10 GB beside W3's 12 MB and W4's
1 MB; the 4.2 GB `nros-cli-*` entry is the real pressure and is not touched.

Measured on CI (`check / fast`, PR #2144):

| run | cache restored | CPU | hits | `just check fast` | busy |
|---|---|---|---|---|---|
| pull_request, first push | main (CLI only) | EPYC 7763 | 6.4 % | 736 s | 2897 s |
| pull_request, fixed | main (CLI only) | EPYC 9V74 | 3.7 % | 573 s | 2253 s |
| dispatch 1 (old gate paths in the cache) | branch, 1st warm | EPYC 7763 | 57.9 % | 607 s | 2385 s |
| dispatch 2 | branch, warm on the final sha | EPYC 9V74 | **89.4 %** (730 / 817) | 541 s | 2118 s |

A pull request cannot restore a branch's cache (it reads `refs/pull/N/merge`
and `main` only), so its row is the baseline; the hit rate shows on the
dispatch, and on pull requests once `main`'s warm job has run this change.
The time saved is small next to the hit rate (573 -> 541 s on the same CPU
model, `declared-qos-registration` 97 -> 34 s, `api-parity` 92 -> 68 s,
`codegen-size-bound-golden` 87 -> 42 s, `probe-workspace-caps` 158 -> 124
s): most of a fast run's CPU is not compile. Acceptance (< 6 min) is still
NOT met; the runner CPU is the larger lever.

**Post-merge, on a pull request (2026-10-14).** PR run 38516297631
(`pull_request`, after PR #2144 merged): `check / fast` restored main's cache and
hit 930 of 993 executed requests (93.7 %); the `just check fast` step took
447 s on EPYC 9V74, against 541-573 s before on the same CPU model. Still above
the 6-minute target.

**The warm job was being cancelled (measured 2026-10-14).** Of the last 15 push
runs of `gate.yml` on main, 3 ended `cancelled`; 6 of 8 warm runs did during the
earlier merge burst. Each cancelled warm job ended within seconds of the NEXT
push run being created (run 38529104856 cancelled 07:44:58, the next run
created 07:43:44): the workflow-level `concurrency` group is per ref and event,
with `cancel-in-progress` true for every event but `merge_group`, so the next
merge killed the in-flight warm. A warm job takes 12-25 min and merges land
every 10-60 min, so a burst of merges left main's cache several commits stale.
Fix (PR #2200): `cancel-in-progress` is also false for `push`, so GitHub queues
the next run behind the running one and keeps only the newest pending; every
started warm completes and the cache tracks main. Pull requests still
supersede. `ci-ok` is unchanged: `warm-cache` runs on push/dispatch only.
`check-gate-cache-keys-agree` now asserts the expression is false for `push`
and `merge_group` (self-test mutations: dropping the `push` term, or `true`,
are caught).

**The two kernel-heavy gates (2026-10-16).** `issue-ids` (17 s solo, 14 s
of it system time) and `hook-repo-side-effects` (41 s, 20 s system) both
doubled on the EPYC 7763. Both were process spawns, and most of the second
gate's cost was the first one. `issue-ids-check.sh` ran `basename`, an
`echo | grep` and a `grep | awk` for every one of ~1 900 issue files: about
10 000 forks. `hook-repo-side-effects` runs `.githooks/pre-push` end to end,
and the hook runs that same script, which took 17 of the gate's ~45 s under a
bash trace. The 21 hazardous scripts it probes, twice each, are its subject
and are untouched. Fixes, each output-identical:

- `issue-ids-check.sh`: `find -printf '%f'` replaces `xargs -n1 basename`.
  One `awk` over every file prints `<path><TAB><first ^id: line's 2nd field>`,
  which is exactly what `grep -m1 '^id:' | awk '{print $2}'` printed per
  file. The filename id comes from parameter expansion. The output was
  compared with the old script's, byte for byte, on the real tree and on a
  mutated copy (duplicate issue and RFC ids, mismatched, empty, tab-separated
  and two-line `id:`s, files with no `id:` line, an empty file, and a
  non-numeric id, which still aborts at the same arithmetic error).
- `check-hook-repo-side-effects.sh`: its two static scans now pick candidates
  with ONE `grep -l` each, where they used to run a grep per file (746
  scripts, plus four or five greps for each of 345 CLI sources). A file can
  hold an offence only if it matches the prefilter: the `git init` pattern
  itself, or `"git"|git_program()`, which every CLI offence shape contains and
  which is exactly what the file count counted. A grep error stays fatal. The
  self-test now also runs the batch helper against the per-file one. stdout
  is identical to the old gate's (74 lines). A planted `git init` script and
  a planted `Command::new("git")` are both still caught, statically and, for
  the script, in both env shapes.

| solo, box2 (4-core) | wall | user | sys | voluntary ctx sw |
|---|---|---|---|---|
| `issue-ids` before | 9.7-12.7 s | 4.9-5.4 s | 6.8-10.6 s | 40 457 |
| `issue-ids` after | **0.11 s** | 0.09 s | 0.04 s | 80 |
| `hook-repo-side-effects` before | 43.9-49.1 s | 24.9-26.3 s | 24.7-29.8 s | 118 384 |
| `hook-repo-side-effects` after | **24.7 s** | 17.0 s | 9.1 s | 70 017 |

**Gate CPU, not compile (measured 2026-10-15, PR #2204).** `run-gates-parallel.sh`
now records each gate's CPU (user+sys of its process tree) beside its wall,
prints the top ten by CPU, and `NROS_GATE_TIMINGS_FILE=<path>` keeps the whole
table. CI run 38516297631 (job 115695798632): 444 gates, busy 1751 s over wall
445 s, 3.9x at -P4; the slowest gate (`probe-workspace-caps`, 112 s) is a quarter
of the wall, so the tail is not the problem and ordering the long gates first
would change nothing: wall = busy / 4. Locally at -P4 (box2, warm sccache) 450
gates sum to 1165 CPU-s; 298 of them cost under 1 s each (177 s together), 57
cost over 3 s (591 s together). The compile-bound gates are `probe-workspace-caps`
(220 CPU-s) and `api-parity` (113), left alone (cache, W5 follow-up above). The
rest was repeated work in Python gates, five causes, each fixed with an
output-identical change:

| gate | CPU-s before -> after | cause |
|---|---|---|
| `rmw-doc-slot-names` | 46.6 -> 2.5 | `git grep -F -e a -e b ...` with 125 patterns: git's multi-pattern fixed matcher is quadratic (15.3 s wall, 3 threads); one `-E a\|b\|...` returns the same bytes in 0.2 s |
| `foreign-env-path-inputs` | 36.9 -> 6.2 | one full-tree `git grep` per (name, spelling), ~230 of them; now one per spelling with `-o` naming the name (same first-file answer on all 42 names) |
| `retired-platform-clock-symbols` | 13.7 -> 0.9 | stripped comments from every C/Rust file before asking whether the raw text names a retired symbol at all |
| `config-knob-census`, `knob-ends` | 12.4 -> 4.4, 21.4 -> 9.2 | the call-site regexes ran over every build source; a file naming neither `"<PREFIX>_` nor a bound constant cannot match |
| `comments._strip_c` (shared) | 14.3 -> 10.7 s for one pass over the tree incl. mask | stepped one character at a time; now jumps to the next comment/quote/raw-string opener, and `strip_comments` is memoised for the repeat asks. About 10 gates gained 1-6 CPU-s each |

Stripped text is byte-identical to the old stripper over all 4222 tracked
C/Rust/Python/shell/TOML/YAML/CMake files, strings on and off, and `code_mask`
too; every gate's self-test and negative control still runs on the normal path.
Locally `just check fast` at -P4: **318 s -> 272 s wall, busy 1243 -> 1075 s**
(CPU 1165 -> 1004 s, -14 %). Scaled to the CI step (445 s): about 380 s
projected, still above the 6-minute target; what is left is compile
(`probe-workspace-caps`, `api-parity`, `zenoh-feature-off-compile`: about 345
CPU-s of 1004) and `hook-repo-side-effects` (37), whose cost is building
throwaway repositories, which is its subject.

**The two compile gates moved beside the fast line (2026-10-16).** CI logs
of jobs 116599757094, 116593139468, 116602802877 and 116611582849 put
`probe-workspace-caps` at 66-117 s and `api-parity` at 45-89 s; solo on the
4-core box they cost 221 and 109 CPU-s of a lane that is CPU-bound (busy/wall
4.0x), so together about a third of the step's CPU. They left the fast lane
(`.config/gate-lane-exempt.txt`) for a new `check-fast-compile` job in
`gate.yml` that runs both by name, one per `run:` block, on exactly
`check-fast`'s events (same job-level `if:`), on its own 4 vCPUs in parallel
with `check-fast`. `ci-ok` needs it and inspects it with `check-fast`'s event
list; a recorded skip fails the job (neither gate is allowlisted). `default:`
and `just ci gate` name both, so `just check`, `just ci tier1 gates` and the
local gate lane still run them once each; `pre-push` (`just check fast`) no
longer does, and says so in its closing note. `warm-cache` runs both after
`just check fast`, and `check-gate-cache-keys-agree` now requires every
`just check <gate>` in `check-fast-compile` to run in `warm-cache` between
configure and save (self-test: missing, and warmed only after the save).

Locally at -P4 (box2, warm): `just check fast` **185 s wall, busy 726 s**
(452 gates), against 272 s / 1075 s for the W5 tree above; the new job's two
gates cost about 80 + 39 s solo.

### W6 — a persistent build cache for the fixture lanes

- **Status:** BLOCKED (2026-11-17). Local acceptance is met (both no-change
  re-runs under 10 %, below). The remaining step is the CI half: a NO-CHANGE
  second run of each self-hosted lane on the same runner. `run-matrix` cannot
  pick its runner and main moves between runs, so that needs a
  `workflow_dispatch` pair on one SHA pinned to one runner. Live-peer and the
  nightly ports run on hosted VMs with no persistent tree, and are out of
  this item's reach.
  Checked 2026-11-17: that pair cannot be pinned without changing
  `run-matrix.yml`. Its `workflow_dispatch` takes no inputs, and its
  `runs-on` (`[self-hosted, linux, nros-qemu, nros-sdk-zephyr, nros-big]`)
  matches both `newslab-118-server` and `newslab-server-241`, which carry
  identical labels. Pinning needs a runner input or a per-host label, i.e. a
  workflow or runner-registration change, so the item stays BLOCKED on that
  decision.

Live-peer (84.5 + 33.7 min of fixture build), run-matrix (about 30 min a
tier) and the nightly ports (23–47 min each) are build-bound, and they run on
self-hosted runners that could keep warm build trees. Measure what the
fixture build re-does on a second run with no source change; by the
"rm -rf is an antipattern" rule, anything it rebuilds there is a missing
edge or a cache miss. Then decide whether a per-runner persistent
`target`/`build` directory is safe for each lane, given issue 0616 (one
target dir per workspace root) and the treadmill rules for fixture mtimes.

**Acceptance:** a no-change re-run of each lane's fixture build is under
10 % of its cold time, with `_require-fixtures` freshness unchanged.

**Landed in part (2026-10-13), acceptance NOT met.** What each lane starts
from, measured from the job logs rather than assumed:

| lane | runner | what persisted between runs |
| --- | --- | --- |
| run-matrix `tier 1`, `tier 2` | self-hosted | sccache (rustc only) — `actions/checkout`'s `git clean -ffdx` deleted `build/`, every `generated/`, leaf build and target dir; tier 1's clean alone took 5 min |
| nightly `tier 2 nightly` | self-hosted | the same |
| live-peer (all three build jobs) | **hosted** `ubuntu-22.04`, CI image | nothing |
| nightly ports (`nuttx`, `freertos`, `threadx_linux`, …) | **hosted** `ubuntu-22.04`, CI image | nothing |

So the item's premise holds for three lanes, not all: live-peer and the
nightly ports run on hosted VMs with no tomorrow. They are left as they are —
a persistent tree is not available there, and `actions/cache` (10 GB per repo,
shared with W3's and W4's entries) cannot hold multi-GB fixture trees without
evicting those. Moving them onto the pool is a routing decision of W2's kind
(labels, image contents, capacity next to W7), not a cache.

**The self-hosted lanes: a persistent tree.** The `_work/<repo>/<repo>`
checkout is shared with queue L3 and the W2 gate siblings, which MUST start
clean (issues 0196/1476), so the tree cannot be that checkout, nor live inside
it (`-ff` removes a nested repo). `scripts/ci/fixture-tree.sh sync` keeps one
BESIDE it, `_work/<repo>/nros-fixture-tree` (the `nros-runner-work` volume
outlives the runner container), and every later step runs there
(`defaults.run.working-directory`). The sync is a user's `git pull`: this
commit checked out `--force` (tracked edits undone), initialised submodules
moved to their pins, build output KEPT and not trusted — `just build <lane>`
decides freshness exactly as on a developer's tree, clears the fixture stamp
before building and rewrites it after, and the test half's `_require-fixtures`
+ `_check-fixtures-stale` re-probe every fixture. The tree is shaped like the
job checkout (same `origin`, same `refs/remotes/origin/*`, `--depth=1`), so
`origin/main` baselines and ancestry questions answer as they do there. A tree
older than 7 days is reset to tracked content: a periodic cold run. A tree
whose git metadata is unreadable re-creates its git dir and keeps its build
output.

Two things the first CI runs of the script found, both fixed before this
landed: `check-hook-repo-side-effects` ran it bare under a victim repo's
`GIT_DIR`, the default command was `sync`, and `checkout --force` wrote the
victim's commit into the REAL tree mid-build (run 38334069002) — the script now
clears the inherited git environment for every command, refuses a bare
invocation, and the probe runs its `--self-test`; and a fetch from the job's
shallow checkout without `--depth` died on a missing parent (run
38336863204).

**mtime, measured.** Ninja and cargo freshness is mtime-keyed, and git
rewrites only the paths whose content differs, so an unchanged source keeps
its mtime across the sync — the same property a user's pull has, and the
reason content-keyed freshness is not needed for this tree. One trap was
real: `checkout --force` rewrote stat-dirty but content-identical files (a
touch, a restore) with a new mtime; the script refreshes the index first
(self-test case).

**What a no-change re-run re-did** (`just build native`, 4-core box, warm
tree; cold is 9479 s, the build right after a rebase onto main):

| part | before | after | cause / fix |
| --- | --- | --- | --- |
| compile-check fixtures (68 rows) | 2297 s | 162 s | every builder `rm -rf`-ed and rebuilt; now reuses a row whose `.inputsig` (the signature the test-side probe recomputes) matches, as the west lane already did (issue 0509) |
| the native module (154 rows) | 1883 s | 1747 s | 26 rows recompile the core crates: rows sharing a target dir point `NROS_SIZING_DESCRIPTOR` at different descriptors — [issue 1869](../issues/archived/1869-shared-fixture-target-dir-thrashes-on-sizing-descriptor.md), fixed after this table (see below); every C/C++ workspace row re-runs its cmake configure through `nros build` (~10 s each) |
| `_codegen` + `check::fast` (a dependency of `build-test-fixtures`) | ~390 s | 297 s | `check fast` is 275–333 s at -P4 on this box |
| compile-check + the post-build checks | ~2450 s | 262 s | |
| **whole re-run** | **4720 s (50 % of cold)** | **2306 s (24 %)** | |

**Issue 1869, fixed afterwards** (PR #2137, RFC-0100 D13): a caller-named target dir
now gets one cargo `build.build-dir` per configuration, keyed on the sizing
descriptor's content, with the descriptor named as a class copy. The 24 cargo
workspace rows of the native lane (`workspace-fixtures-build.sh linux rust`),
warm, no change: 19 rows / 273 s of row time before, 0 rows / 30 s after
(the same measurement also found and removed `cyclonedds-sys`'s self-dirtying
`OUT_DIR` watch). The native module's 1747 s above therefore drops by roughly
240 s; the C/C++ rows' per-row cmake reconfigure is fixed below (PR #2170).

Freshness, checked on the same tree after the change: a one-line edit to a
compile-check row's source made `_require-fixtures-ready` (lane native) fail
naming that row's `.inputsig`; `just build-compile-check-fixtures` then rebuilt
that row alone (63 reused) and the gate passed; reverting the edit rebuilt it
once more. An edit to a cargo leaf (`examples/linux/rust/talker`) is never
judged from a stamp at all — the staleness probe for cargo rows IS a
`cargo build`, so the gate rebuilt the binary (mtime moved) rather than pass
the old one. Neither path can hand a stale artifact to a test.

Found on the way, each a defect a warm tree hits and a cold one may not, and
each fixed on main by its own issue while this was measured: a pre-W7b build
dir carries the tree's OWN old `NANO_ROS_*` cache entries (phase-484 W8 now
refuses them with the `cmake -U` line that drops the residue — every build
dir in a CI tree postdates W7b, and the 7-day reset bounds it), and `nros
sync`'s synthesised ament prefix registered nothing in the resource index the
2026-10-10 parser reads ([issue 1861](../issues/archived/1861-sync-synth-ament-prefix-has-no-resource-index.md)).

**CI.** The third dispatch on the branch (run 38343006472, `tier 2` on
newslab-server-241, `tier 1` on newslab-133) synced the tree in 3 min and 1 s
— the first sync of a tree means a submodule update — and then stopped in
`check::fast` at `sizes-header-mirrors`, on the same two probe dirs main's own
tier-2 nightly stopped on that morning in the ordinary cleaned checkout (runs
38346448295, 38350414982): [issue 1858](../issues/archived/1858-metadata-probe-cpp-config-mirror-goes-stale.md),
fixed on main the same day. So no CI run of this item reached its fixtures,
and the second-run CI number per lane is still to be measured.

Gates: `check-fixture-tree-persistence` (self-hosted only; never a
merge-gating or clean-tree job; run default equals the script's path; sync
directly after checkout; no step escapes the tree; uploads rooted in it; every
self-hosted `just build` job uses it — 10 mutations) runs the script's
`--self-test` (14 cases: build output kept, tracked edits undone, unchanged
mtime kept, tree inside the checkout refused, over-age reset, shallow and
`origin/*` mirrored, an inherited `GIT_DIR` does not redirect it, a bare call
refuses, a broken git store recovers). `lane-stage.py` maps the new step to
provisioning.

**`nros build`'s per-row cmake configure, fixed afterwards** (PR #2170).
Cause, measured: `cmake -S -B` is not make-shaped, it runs the whole configure
and generate on every call, and `nros build` calls it once per image. A
workspace's images share one build dir per board/RMW, so a no-change re-run of
the linux C workspace (`workspace-fixtures-build.sh linux c`, 20 rows) printed
`Configuring done` 20 times — nothing forced it but the call itself (the shared
cache also held the last row's `-DNROS_RESOLVED_DIR`, which differs per image
and would have defeated a plain "args unchanged" test). `run_configure` now
keeps a stamp beside the cache (the `-D` arguments except that seed-only
variable, plus the `NROS_*`/`CMAKE_*`/toolchain environment) and skips the
explicit configure when the dir holds a generated build system and the stamp
matches; `cmake --build` re-runs the configure itself on any registered input,
as it already did on the bash road (`nros_cmake_configure_if_needed`). All three
planner configure sites (workspace, single-leaf, cmake member) share the one
helper, `builder/cmake_configure.rs`.

| measurement (4-core box, warm tree, no change) | before | after |
| --- | --- | --- |
| C workspace rows, row time | 200 s, 20 configures | 32 s, 0 configures |
| `just build native` | 2306 s (24 % of 9479 s cold) | 1772 s (18.7 %); a second run 2249 s (23.7 %) |

Negative controls: unit tests (a changed `-D`, a changed or removed `NROS_*`
variable, a removed build system, an invalidated stamp each force the
configure); end to end, `touch src/demo_bringup/system.toml` made `cmake
--build` reconfigure once while `nros` skipped its own, and a changed `NROS_*`
variable made `nros` configure.

**The single-package leaf rows, fixed afterwards** (PR #2248, after
#2158). Cause, measured with cargo's fingerprint log: a fixture
group's single-package leaves share ONE target dir, and each leaf's settings
name its own `NROS_SIZING_DESCRIPTOR`. Cargo compares that variable as text,
so every row after a different leaf recompiled `nros`, `nros-node`,
`nros-params`, `nros-rmw-cffi` and `zpico-sys` — 12.7 s a row, ~50 rows, on a
re-run with no change, and the staleness probe did the same. Two halves, both
needed:

- the fixture road now takes the same sizing CLASS `nros build` takes for a
  caller `--target-dir` (issue 1885): `nros ws leaf-system --write-settings
  --target-dir <group dir>` keys the class and prints its cargo build dir
  (`NROS_LEAF_BUILD_DIR`), and the row builds with `--config
  build.build-dir=<it>`. Equal configurations share one build dir, different
  ones get separate dirs. Build (`fixtures-build.sh`) and staleness probe
  (`rust-fixture-stale.sh`) both go through the one helper,
  `nros_leaf_settings_prepare`, so they cannot build a row two ways;
- the class copy of the descriptor is written into the settings as an
  ABSOLUTE path. As a `relative = true` row it kept each leaf's own name in its
  text (`…/<leaf>/build/<image>/../../…`), so two leaves of one class still
  differed to cargo and recompiled against each other in the shared build dir.

No stamp skips a cargo row: cargo still decides every row, so an input change
rebuilds exactly as before; the fix only stops configurations that are equal
from looking different. Gate `check-leaf-row-build-class`
(`tests/leaf-row-build-class-tests.sh`): the target dir reaches the CLI and the
build dir reaches cargo, in both `--target-dir` spellings; no shared dir passes
nothing; two classes get two build dirs (the negative control — a real
configuration change is never folded into another's units); both callers use
the helper; and, with a built CLI, two real leaves of one class carry
byte-identical descriptor text (under the leaf lock, restoring the settings it
rewrites).

End to end, on the rebased branch: `service-client-async` (A) and
`service-client-rtic` (B), one sizing class (`128e3bc3…`) in the
`build/cargo-fixtures/linux` group, each built as its fixture row builds it
(`nros_leaf_settings_prepare` + `cargo build -v`). Cargo's own words for
`nros`, `nros-node`, `nros-params`, `nros-rmw-cffi`, `zpico-sys` and the leaf:

| step | A | B |
| --- | --- | --- |
| (1) no change, A B A alternated | 0 compiled, all `Fresh`, 0.10 s | 0 compiled, all `Fresh`, 0.11 s |
| (2) a line appended to A's `src/main.rs` | `Compiling` A's crate only, core `Fresh`, 0.43 s | 0 compiled |
| (2b) reverted | `Fresh` | `Fresh` |
| (3) A gains `[image.linux.knobs.executor] max_cbs = 9` | new class `5a7b2039…`, 107 units compiled (core included), 25.7 s | still `128e3bc3…`, 0 compiled |
| (3b) restored | back in `128e3bc3…`, 0 compiled | 0 compiled |

| measurement (4-core box, warm tree, no change, base `c68e520a36`) | before | after |
| --- | --- | --- |
| `just build linux`, whole | 1772 s (18.7 %); 2249 s (23.7 %) | **869 s (9.2 %); 875 s (9.2 %)** |
| `check fast` (dependency of `build-test-fixtures`) | | 269 s; 273 s |
| `_codegen` + preflights | | 11 s |
| the linux module | 1186 s | 364 s; 366 s |
| compile-check + cxx-syntax + post-build checks | ~260 s | 226 s |

The first run after the warm-up build took 1909 s: its `check fast` ran
1016 s, the gates rebuilding their own caches against the new tree, and its
linux module 549 s; the two numbers above are the runs after it. Those two
runs are under the 10 % acceptance locally.

**Not keyed on a stamp, deliberately.** `check fast` (~270 s) is a dependency
of `build-test-fixtures` and the post-build checks (~226 s) read the artifacts
the build just produced. Neither is a function of the tracked tree alone: the
gates read build dirs, caches, the provisioned store, `origin/main` (the
submodule-pin baseline) and the environment, so a stamp over the sources
would let a gate report a verdict about a tree it never looked at — the
"a gate may only assert on what it examined" rule. They stay.

The CI second-run time per lane (two runs of each lane on the same
self-hosted runner) is still not measured as a NO-CHANGE re-run: the runners
took jobs again on 2026-10-16, but `run-matrix` cannot pick its runner and
main moved between every pair of runs, so each later build is incremental
over real source changes. What the persistent tree gives on CI so far (all
runs on main, each lane on the runner it landed on):

| lane / runner | 2026-10-16 05:35Z | 16:37Z | 2026-10-17 (38980380118) |
| --- | --- | --- | --- |
| `just build tier2`, newslab-118-server | 1526 s | 1170 s | 723 s |
| `just build tier1`, newslab-server-241 | 4611 s | 4790 s | 3396 s |

38980380118 is the first run-matrix run green on both tiers since
2026-10-14 (issues 1933, 1934 fixed on the way). tier 1 stays on 241, which
is W7's slow runner.

### W7 — find out why `newslab-server-241` is 2–5× slower (moot: runner gone)

- **Status:** DROPPED (2026-11-17). Moot: on 2026-11-03 the runner was not
  registered, so its acceptance could not be measured (below). It is
  registered again on 2026-11-17, as a new host question: measure it against
  the history here before it takes the critical-path job, as a new item if
  it does. Re-measured as W14.

Compare `nproc`, the jobserver budget, disk type and free space, and other
tenants (CLAUDE.md: `/home` is shared by 14 users) across the three runners.
Until it is fixed, consider a label that keeps the critical-path L3 job off
it.

**Handed to the runner operators (2026-10-13).** It needs the hosts, and so
does the W2 symptom of a runner that reports idle and takes no job. Both are
for whoever administers the runner machines; this repo cannot see them
beyond job logs.

**Acceptance:** `newslab-server-241`'s L3 median within 25 % of the other

**Moot (2026-11-03).** `newslab-server-241` is no longer registered as a
runner (`gh api repos/NEWSLabNTU/nano-ros/actions/runners` lists only
`nano-ros-runner-newslab-118-server`), so there is no slow runner left to
diagnose and its acceptance cannot be measured. Closed without a fix. The
history above stays, because a re-registered host should be measured against it
before it takes the critical-path job.
two runners'.

### W8 — take `template-copy-out` off the gate's critical path

- **Status:** DONE (2026-11-05) on its time target (gate `merge_group`
  median 37.1 to 20.1 min). Its second half, "not the longest job in most
  runs", is recorded below as not met and not worth chasing.

`check / template-copy-out` became the gate's critical path when it joined the
merge queue on 2026-10-17 (eda59e4126, issue 1453). It is the longest job in
all 20 successful `merge_group` runs of 2026-11-02 (41381715200 …
41496872163): job median 36.9 min, range 23.8–41.2. The gate run median is
37.1 min. The next-slowest sibling is `test-lane-contracts` at 15.3 min.

**Where the time goes**, measured from the 20 job logs (per-unit times are
the gaps between the gate's own `<project>: OK` lines):

| unit | slow host (16 runs), s | 9V45 host (4 runs), s |
| --- | --- | --- |
| `multi-package-workspace` | 290 | 178 |
| `local-msg-package` | 209 | 131 |
| `c-and-cpp-mixed-workspace` | 191 | 117 |
| `pure-c-workspace` | 190 | 116 |
| `multi-node-workspace-cpp` | 187 | 113 |
| `--self-test` (builds one broken host copy and one broken cross copy) | 126 | 77 |
| `ament-workspace-port/mps2-an385-freertos` | 112 | 68 |
| `rclcpp-compat-smoke`, `topic-state-monitor-port`, `cpp-port-minimal-publisher` (`mps2-an385-freertos`) | ~90 each | ~26–54 |
| `multi-node-workspace` | 49 | 33 |
| `nros new --board linux` / `mps2-an385-baremetal` | 39 / 43 | 28 / 28 |
| the five Zephyr projects | ~1 each (NOT VERIFIED) | ~1 |
| `just check ament-census-sizing` (same job, next step) | 222 | 139 |

- **The bimodal shape is the hardware.** Every hosted runner has 4 vCPUs.
  The 4 runs that landed on an AMD EPYC 9V45 at ~4.4 GHz took 1004–1102 s
  in the gate step. The 16 on an EPYC 7763, EPYC 9V74 or Xeon 8573C/6973P at
  ~2.9–3.7 GHz took 1289–1758 s. Every unit scales by the same factor, so
  nothing in the gate changes between the two modes. A hosted job cannot
  choose its hardware.
- **Each copy is a cold cargo and cmake build in its own work dir.** That is
  the copy-out property: no shared `target/`. Rust compiles go through
  sccache, which serves 50 % of them (2643 hits, 2612 misses in run
  41492126741). The cache is restored from the shared `sccache-Linux-check-`
  prefix, already at its 2 GB cap. This job never saves it. C/C++ compiles
  are not cached.
- **Fixed job overhead** (container start, CLI restore or build, source and
  toolchain provisioning, `nros-launch-resolve`, disk reclaim) has a median of
  371 s (range 177–497 s). That is everything outside the two `just check`
  steps.
- The work is SERIAL: one copy at a time on one 4-vCPU runner. The issue-1453
  comment chose that for DISK, because the peak is one template's build.

**Lever: shard the job.** A matrix of N entries on the same job id. Each entry
builds the units `scripts/build/gate-shard.py` assigns it. That script is the
greedy longest-first split issue 2141 already uses for `just check build`,
and it puts every unit in exactly one shard whatever the weights say.
The units are every discovered project, every scaffold board, the self-test
and `ament-census-sizing`. Each shard still copies every unit out of the
checkout into its own `$TMPDIR`, so issue 1453's property holds per unit. The
aggregator's `needs.check-template-copy-out.result` is the matrix's combined
result, so a red shard fails `CI`.
`check-merge-group-gates` gains a rule: a sharded host job must list `k/n`
for every `k` in `1..n`, so a dropped shard cannot quietly drop templates.

The sum on a slow host is ~1930 s of units. With N = 3 that is ~650 s per
shard plus ~370 s of overhead, about 17 min per shard: under the 15–19 min
siblings' range, so they become the critical path.

**Cost, stated beside the win.** Sharding does not repeat the build work,
because each unit runs once. It repeats the fixed overhead. Per `merge_group`
run, hosted runner time goes from ~37 job-minutes to about 3 × 17 ≈ 51, which is
+~14 min or +~38 %. The job also occupies three runners instead of one,
against the account's concurrent-job limit, while up to five queue entries
run at once.

**The five Zephyr projects are a GAP, not a scope decision** (issue 2219). They
take ~1 s each because the job provisions no west workspace, so each one is
recorded NOT VERIFIED (`Zephyr not provisioned`) in the `nros_check_skip`
ledger. That is visible, not a silent pass. But `gate.yml` still justifies it
with issue 1782, which was resolved on 2026-10-29 by giving the gate a Zephyr
copy-out road. No lane claims them as out of scope, and none builds them, so
issue 1453's "every copy-out template" does not hold for these five. W8 does
not change that. It shards what runs today, and 2219 carries the decision.

**Landed (2026-11-03), validated by dispatch.** The job is a 3-entry
matrix (`check / template-copy-out [k/3]`). The shard plan is
`check-template-copy-out.sh --shard k/3 --preload-last ament-census-sizing`,
reached through `NROS_TEMPLATE_COPY_OUT_SHARD` on `just check
template-copy-out`. The measured unit weights live in
`.config/template-copy-out-weights.txt`. `check-merge-group-gates` rule 5
refuses a `*_SHARD` that is not `${{ matrix.X }}/n` over a matrix listing
exactly `1..n`. A mutation of `gate.yml` (`/2` against `[1, 2, 3]`) is refused.

`workflow_dispatch` run 41558995861 on the branch:

| | before (20 merge groups, 2026-11-02) | after (run 41558995861) |
| --- | --- | --- |
| `template-copy-out` wall | 36.9 min median (one job) | 15.8 / 14.7 / 14.6 min (shards 1/2/3) |
| hosts | 16 slow, 4 EPYC 9V45 | EPYC 7763, Xeon 8573C, EPYC 7763 (all slow class) |
| projects built copied out | 12 per run | 4 + 4 + 4 = 12, the same set |
| longest sibling on the merge-group set | `test-lane-contracts` 15.3 min median | `template-copy-out [1/3]` 15.8, `workspace-all` 12.0, `test-lane-contracts` 10.5 |
| hosted runner time for the job | ~37 job-min | 45.1 job-min (+22 %) |

Shard 2 ran the self-test, both controls included. Shard 3 ran
`ament-census-sizing` (OK). The run's own conclusion is `failure` only
because of `check / build tier + no-std (nightly/manual only)`, which runs on
`workflow_dispatch` and `schedule` and never on `merge_group`. That job was
already red on the last three scheduled gate runs (41563531517,
41375507503, 41263488044).

The acceptance median was recorded after 20 merge groups; see "Measured
after the Zephyr part" below.

**The Zephyr part (2026-11-04, issue 2219).** The five Zephyr projects are no
longer NOT VERIFIED. `check / template-copy-out [zephyr]` runs the `zephyr`
part (`--part`, derived by `cross_road`) on a Zephyr 3.7 west workspace with
its pinned SDK. The three shards run `no-zephyr`, and
`check-merge-group-gates` rule 6 keeps the two parts complementary.
`workflow_dispatch` run 41824085384 measured [zephyr] at 18.5 min with the CLI
cache hit (setup 240 s, build 599 s) and the shards at 15.3 / 13.3 / 10.6 min.
The SDK (7.8 G) and the workspace (2.5 G) are not cached: the repository's
cache already held 9.18 GB of 10 GB. The issue has the full table.

**Acceptance:** the `gate.yml` `merge_group` median over 20 successful
runs is back under 25 min, which is W1's own target. The phase met it on
2026-10-12, and nothing here changes lane membership. `template-copy-out` is no
longer the longest job in the majority of those runs. Validated first with a
`workflow_dispatch` run of `gate.yml` on the branch.

**Measured after the Zephyr part (2026-11-05).** The 20 successful
`merge_group` runs after the Zephyr part landed (8a299683e1), runs 41874153706 to 41931428840:

| | median | range |
| --- | --- | --- |
| gate wall time | **20.1 min** | 16.1–37.5 |
| `template-copy-out [zephyr]` | 19.5 min | 13.6–26.6 |
| `cli-tests + node-std-tests + launch-resolve-fresh` | 19.1 min | 12.4–22.8 |
| `template-copy-out [1/3]`, `[3/3]`, `[2/3]` | 15.6, 15.3, 14.6 min | 10.1–20.0 |
| `test-lane-contracts` | 13.2 min | 8.4–18.7 |
| `fast` | 12.1 min | 7.3–20.0 |

- **Time half: MET.** 20.1 min against the 25-min target, from 37.1.
- **Longest-job half: NOT met.** `template-copy-out` (its Zephyr part) is the
  longest job in 14 of 20 runs; `cli-tests` is in the other 6.

The second half is not worth chasing. The Zephyr part and `cli-tests` are
0.4 min apart at the median. Splitting the Zephyr part, or sharing one CLI
build across the parts, would hand the critical path to `cli-tests` and buy
under a minute of median wall time. The Zephyr part's spread (to 26.6 min)
is its CLI cache missing whenever a batch carries a CLI change; that miss is
the one lever left on this job, and it moves `cli-tests` too, so it belongs to
a change that builds the CLI once per merge group for every job, not to W8.
W8 is closed on its time target, with the second half recorded as not met.

**2026-11-13: the Zephyr part left the merge queue.** By 2026-11-12/13 it had
grown to a median of 37.3 min (26.8-42.6, 12 successful merge groups) against
~21 min for the next job, so it alone set the queue's critical path. User
ruling, verbatim: "Do Zephyr template check daily". It now runs on gate.yml's
daily `schedule` (RFC-0122 D9 amendment, phase-535 W8 status), and the
critical path falls to `cli-tests` / the `no-zephyr` shards (~21 min).
Why the part nearly doubled since 2026-11-05 was not investigated here.

### W9 — catch the merge group's late reds on the pull request

- **Status:** DONE (2026-11-14)

User-approved, from the manager, 2026-11-14. The merge group kept failing
on things a pull request could have caught. Window 2026-11-13 12:00Z to
2026-11-14 17:30Z, `gate.yml` on `merge_group`: 115 success, 6 failure.

- 4 of the 6 failures were `check / test-lane-contracts` (#3766, #3805,
  #3787, #3807).
- The last three of those were ONE defect: `px4_bridge_compile` resolved a
  compile-check row that was not in the manifest, so
  `check out-of-lane-deselected` went red. It took down three consecutive
  batches within 22 minutes, each built on the head of the one before.
- The other 2 failures were `check / fast`.

Separately, `check::cpp` is on no merge-gating event, which let a 3-hour
red sit on main: a message edit (issue 2547) left three refusal needles
naming ids that the texts no longer held.

**The cost argument, measured.** "PR cheap, batch thorough" keeps a job off
the PR when running it per push costs more than finding the defect per
batch. For `test-lane-contracts` that is not the case:

| | value | source |
| --- | --- | --- |
| job wall on `merge_group` | mean 14.7 min (n=25); its `just test-lane-contracts` step is 622 s, plus 168 s for the CLI build | `gh run view --json jobs` |
| runner | hosted `ubuntu-22.04`, on a PUBLIC repository | `gh repo view` |
| PR critical path | `cli-tests` at 16-22 min over 10 successful PR runs | the same |
| cost of one ejection | the whole batch rebuilds (ALLGREEN, up to 5 entries) | `grouping_strategy` |

Hosted minutes on a public repository are free, and the job runs in
parallel with a longer one. Moving it onto the PR therefore adds no wall
time and no money. What it does take is one more concurrent hosted job per
PR push. `test-unit` stays batch-only: its cost argument (3.5 min per push,
in the same job as other work) was never this one's.

**Done.**
- `check-lane-contracts` runs on `pull_request`. A docs-only PR still skips
  it through `changes`, and the `CI` aggregator lists the event.
- `check::cpp` as a whole is 522 s, too slow for the PR. Its buildless half
  is the fast gate `refusal-needles`
  (`scripts/check/check-refusal-needles.py`). Every needle that the
  expected-failure greps look for must be in an `NROS_RCLCPP_REFUSE_*`
  refusal STRING. A header match is not enough, because the old ids
  survived in comments. Run against the lanes file as it was before
  the needle fix (#3839), it reports exactly the three stale needles of 2026-11-14.
  It takes under a second.

### W10 — the queue's L3 cancellations

- **Status:** DONE (2026-11-14): measured, no change

The report: most `queue.yml` merge-group runs are cancelled, which wastes
self-hosted runner-hours. Over the last 100 runs (2026-11-13 18:44Z to
2026-11-14 17:37Z): 66 cancelled, 32 success, 2 still running.

| what | n | runner time |
| --- | --- | --- |
| cancelled runs with no job created (a pending run superseded inside the constant `queue-l3` group) | 59 | 0 |
| cancelled L3 jobs | 7 | **0**: `runner_name` is empty on all seven |
| successful L3 jobs | 32 | 9.90 h, median 16.1 min |

The seven cancelled jobs form one contiguous chain from 04:24Z to 09:10Z.
In that window no `nros-queue` runner was registered, which is the
2026-11-14 outage on host 241. Each job's `started_at` is when it was
queued, not when it ran, and each was cancelled when the next merge
replaced it as the group's pending run. Their 32-49 min "durations" are
time spent waiting for a runner that did not exist, not time spent on one.
Counting them as runner time is how the report arrived at hours of waste.

So neither proposal saves anything:
- a settle delay would add latency to every L3 verdict;
- "head of queue only" is already what the constant group with
  `cancel-in-progress: false` does: one running, at most one pending, and
  the older pending runs superseded.

The cost was the outage. Its fixes are runner-store's ownership rule
(#3843) and the presence watchdog, which reports a label set no runner
serves. `queue.yml`'s "IF THIS LANE EVER BECOMES REQUIRED" note is
untouched.

Re-measure after a day with the queue runner up. Fetch each run's jobs, sum
`completed_at - started_at` where `runner_name` is set, and group by
`conclusion`.

### W11 — a push to main does not re-verify what the queue verified

- **Status:** DONE (2026-11-17). After, measured below.

User-accepted, from the manager, 2026-11-14 (HEADGREEN was dropped in favour
of this). `main` is rebase-merged, so the commit a push brings is the commit
the merge queue's gate already ran on.

**Before.** `gate.yml` on `push`, 2026-11-14 05:00-18:00Z: 33 runs, 1,295
job-min, and **33 of 33** head SHAs had a passing `merge_group` gate run.

| job | job-min | on a verified push |
| --- | --- | --- |
| warm the compile-tier cache (main only) | 448 | kept |
| check / fast | 359 | skipped |
| check / fast compile gates | 210 | skipped |
| nros new -> sync -> resolve (`scaffold-journey`) | 169 | skipped |
| colcon parity | 37 | skipped |
| warm the SDK-store cache (two kinds) | 67 | kept |

The skippable part is about 775 job-min in 13 h, 60 % of the push lane.

**Change.** `changes` asks `scripts/ci/green-gate-run.sh <sha> --event
merge_group`. That is the script phase-535 W10 uses for `merge-runtime`, and
it now filters by event, because a successful earlier PUSH run of the same
SHA is not a queue verdict.
- If a queue run passed on this SHA, `check-fast`, `check-fast-compile`,
  `scaffold-journey` and `colcon-parity` skip. The step summary and the `CI`
  aggregator say "already verified in the queue (<run>)". The aggregator now
  has a third justification for a skip beside "docs-only PR" and "no work on
  this event": a push with a queue verdict.
- A SHA with no passing queue run runs the full push gate: a break-glass or
  direct push, an API error, or no token.
- The cache warms and `post-submit` are untouched.

**Gate.** `green-gate-run` (`tests/green-gate-run-tests.sh`) has 11 cases
against a stub API:
- a verified SHA skips;
- the negative control, an unverified SHA, runs the full gate;
- each of these also runs the full gate: a push run only, another commit, a
  failed run, an API failure, an unparseable answer, no token;
- the query names the event;
- the queue step asks for `merge_group`;
- the condition sits on exactly the four jobs.

`check-lane-contracts`, `check-merge-group-gates` and
`check-default-gates-run-somewhere` pass with the change. None of them
expects the push run.

**After.** Re-measure over the first 13 h after merge with the same query:
the job-min of each push run, and whether its SHA was queue-verified. Done
when it reads near 515 job-min (the warms alone) for the same merge rate.

**Measured (2026-11-17)**, `gate.yml` on `push` to main, same query, two
13 h windows after fd962a1cfe landed:

| window | runs | job-min | runs that skipped the fast tier |
| --- | --- | --- | --- |
| before, 2026-11-14 05:00-18:00Z | 33 | 1,295 | 0 of 33 |
| 2026-11-15 03:00-16:00Z | 31 | 597 | 31 of 31 |
| 2026-11-16 03:00-16:00Z | 31 | 591 | 31 of 31 |

By job, 2026-11-16 window:
- warm the compile-tier cache: 543.9 job-min;
- warm the SDK-store cache: 39.6;
- `changes`: 5.8;
- `CI`: 1.4;
- the four skipped jobs: 0.

The skippable 775 job-min went to 0. What is left is the warms, which
W11 does not touch. They are about 75 job-min above the 515 target
because the compile-tier warm itself grew, from 13.6 to 17.5 job-min a
run.

### W12 — a docs-only batch skips the heavy queue siblings

- **Status:** DONE (2026-11-17). After, measured below.

**Problem.** `changes` did not run on `merge_group`: `dorny/paths-filter` has
no base ref there, so the job was skipped and every sibling's
`github.event_name != 'pull_request'` arm let it run. A pull request that
skipped every code sibling as documentation therefore paid the whole queue
gate. Measured before this item, over the last 200 successful `merge_group`
gate runs (to 2026-11-14 19:25Z), each classified by the `pr-N` its queue
branch names (`gate-tier.py --pull-request`):

| batch | n | wall, median (mean) | job-min, median (mean) |
| --- | --- | --- | --- |
| docs-only | 41 | 23.2 min (25.7) | 132.3 (137.5) |
| code | 159 | 23.8 min (25.3) | 137.1 (139.0) |

A docs-only batch cost what a code batch did. Expected after: `check-fast`
and `check-fast-compile` alone, whose longest successful runs were 18 and
12 min (2026-11-12), so at most about 18 min wall and 30 job-min.

**Change.**
- `changes` runs on every event. Only its `paths-filter` step is off on a merge
  group, and `scaffold-journey` / `colcon-parity` now exclude `merge_group` in
  their own `if:`, because the skipped dependency used to do that for them.
- The code verdict on both events comes from `scripts/ci/gate-tier.py`, the
  classifier `just ci gate` already uses locally. The step's own `case` is
  gone, so there is one spelling, not three. The pull-request arm reads the
  REST files list, counted against `changed_files`. The merge-group arm is a
  tree diff of `merge_group.base_sha`..`head_sha`; `--fetch` brings the base
  in.
  The head holds every pull request ahead in the queue, so `docs` means all of
  them are documentation.
- A rename counts both names (`--no-renames`, `previous_filename`). Before this,
  the local tier missed that: `src/x.rs` moved to `x.md` read as documentation.
- The heavy queue siblings (`cli-tests`, `workspace-all`, `test-unit`,
  `template-copy-out`, `lane-contracts`) run unless `code == 'false'`, so a
  failed or uncertain `changes` runs them rather than skipping. `check-fast` and
  `check-fast-compile` still run on a docs-only batch, because the docs tier
  owes `check fast`.
- `CI` excuses a docs-only skip on a merge group only for the heavy set; a fast
  sibling skipped there fails it.

- `--fetch` never cuts a full clone's history. It passes `--depth=1` only to
  a clone that is shallow already. On 2026-11-15 a local dry run of the first
  draft (`git fetch --depth=1 origin <sha>` in the step) shallowed the shared
  clone and took `origin/main` to 2 commits for every worktree. A persistent
  self-hosted workspace would keep that graft for every later run (issue
  1476's shape).

**Gate.** `just check gate-tier` runs `tests/gate-tier-diff-tests.sh`: 14
cases, with throwaway repositories (a full and a depth-1 clone) for the range
and a stub `gh` for the pull request. Negative controls: documentation plus
one `.rs` is `full` on a merge group, and a full clone is still not shallow
after `--fetch`. Mutation-tested: dropping `--no-renames`, the count check or
the shallow test turns its case red.

**Acceptance.** A docs-only batch's queue time and job-minutes, after,
against the numbers above.

**Measured (2026-11-17).** Successful `merge_group` gate runs from
2026-11-15 03:00Z to 2026-11-17 (145 runs). A batch counts as docs-only when
its heavy siblings (`cli-tests`) were skipped:

| batch | n | wall, median (mean) | job-min, median (mean) |
| --- | --- | --- | --- |
| docs-only, before | 41 | 23.2 min (25.7) | 132.3 (137.5) |
| **docs-only, after** | 51 | **14.2 min (15.1)** | **20.2 (20.5)** |
| code, after | 94 | 24.9 min (24.6) | 141.6 (138.8) |

Under the expected "at most about 18 min wall and 30 job-min". A code
batch costs what it did.

### W13 — one token pool per build run

- **Status:** DONE (2026-11-16, #3960 provision, #4004 pool). APPROVED
  2026-11-15 by the user, relayed by the nros 241 manager, with one addition:
  PROVISION the tools first. All three steps are done and the acceptance is met
  on 48, 20 and 4 (emulated) cores; the measurements are below. A real 4-core
  host has not repeated the emulated run yet.

**The user's addition.** make 4.4 and ninja 1.13.2 are provisioned wherever a
pool can run: every agent host, and the CI images (ci-base and zephyr-ros,
generated from the index). Already pinned: `[tool.make]` 4.4.1 (source) and
`[tool.ninja]` 1.13.2 (dist). The pool turns on only after the provisioning is
proven to land on ci-base AND on one agent host. "Pool off" stays only as the
fallback for a bare host, printed with its reason. The order is therefore:
1. **Provision.** ci-base and zephyr-ros bake both tools at the index pins.
   make has no prebuilt, so the image builds it from `[tool.make.source]`.
   `nros_pinned_make` / `nros_pinned_ninja` also accept a baked copy whose
   `--version` meets the pin, not only the store path. The `dev` lane's
   provisioning (phase-565) installs both on an agent host.
2. **Prove it** on ci-base (an image job's log) and on one agent host
   (`nros_pinned_make` answers).
3. **Pool** per the proposal below.

**Measured.** Two hosts, one cause: a parallel unit's job count is fixed when
the unit starts and is shared with nothing that runs beside it.

| where | what | number |
| --- | --- | --- |
| newslab-118, 48 cores, a solo `just ci gate` | runnable processes (`procs_running`, 30 s samples, n=44) | p50 51, p90 163, max **629**. All four peaks (494–629) were in step 7 `check::build`; blocked (D) about 0; CPU p50 93 %, p90 100 % |
| nros 175's host, 20 cores, a solo `just ci gate` (`vmstat -t 5`, n=585, the whole `check::build`) | runnable `r` / blocked `b` / CPU | `r` p50 **50**, p90 88, max 173 (2.5× and 4.4× the cores); `b` p50 1 but p90 145, max 299 (bursty I/O); `sy` p50 32 %, about 9k processes under one worktree at one point |
| a 4-core host, `build-test-fixtures` tier 1 (wtf) | stage wall | `zephyr` solo 1,653 s; then `threadx_linux` (590 s) and `linux` together, each at `inner=1`; `linux` then ran ALONE on 1 of 4 cores for ~3.8 h |
| nightly 43679672304, FreertosMps2 | cargo's own warning | 191 × `failed to connect to jobserver … cannot open file descriptor 3 … Bad file descriptor`: a descriptor-form `--jobserver-auth=3,4` does not survive the processes between its owner and cargo |

On 118, nextest runs several build gates at once (each weighted `cpu:N` to
nextest's scheduler), and each gate's cargo, make and ninja spawn at their own
full width. `NROS_GATE_CPU_SHARE` sizes a gate's OWN nextest, not its
children. On the 4-core host, the static split never returns a finished
sibling's cores.

**Proposal.**

1. **Who owns the pool.** The outermost driver of a build run creates ONE GNU
   make 4.4 FIFO jobserver with `N = nproc` tokens (or the run's stated
   budget). There are two owners:
   - `scripts/build/gate-lane.sh`, for `just check fast|build` and so
     `just ci gate`;
   - the `build-test-fixtures` driver, which replaces its static `inner=`
     split, so every stage draws from one pool and a finished stage's tokens
     go to the next.
   It is exported as `MAKEFLAGS=--jobserver-auth=fifo:<path>` (plus
   `CARGO_MAKEFLAGS`). Only the FIFO form is used, because a path survives
   nextest, `bash -c`, `env` and `setsid`, and an fd pair does not (the 191
   warnings above). The existing `scripts/build/jobserver-pool.sh` already
   creates such a pool for one fan-out; this makes it the run's, not the
   stage's. Inside a pool, an inner `nros_pool_run` joins the outer pool
   rather than nesting, as `NROS_INHERIT_JOBSERVER=1` already does.
2. **How each road joins.**
   - cargo is a jobserver client: rustc units, and through the `cc` crate,
     build-script compiles.
   - make 4.4 is a client.
   - ninja is a client from 1.13 (pinned 1.13.2, `[tool.ninja]`), so cmake
     and west builds join through it.
   - `west build` runs ninja, so it joins too.
   - nextest is not a client. Each build gate is one test that holds no token
     itself; its children draw them.
3. **A child that ignores the pool** (a direct `cc -j`, a vendored make below
   4.4, a QEMU, a Python pool) is not bounded by it. That is accepted and
   made visible, not hidden:
   - the lane's after-step reports the run's peak R against `N`, from the
     same sampler as above;
   - a gate whose unit peaks above its declared weight is named, so it can
     be given a resource group or taught the pool.
   There is no enforcement layer (cgroups, `taskset`): that is runner
   configuration, out of this repo's reach.
4. **Fallback.** If no make 4.4 is available, today's behaviour stays, and the
   lane prints that the pool is off and why. That is already the rule in
   `jobserver-pool.sh`.

**Risks.**
- A unit that holds tokens while it waits on another unit can deadlock the
  pool. The pool's units are independent builds, and nothing waits across
  units today; the test-tier units do not take tokens.
- A SIGKILLed client loses its tokens for the rest of the run, so the pool
  shrinks. It is per run and recreated on the next one.
- cargo grants each unit one implicit token, so a cargo-heavy tier can still
  reach about `N + units`. That is bounded, unlike today.

**Acceptance (measured before and after, the same commands).**

What "runnable" means here (a clarification of what the approved target
measures, not a new target; nros 241 manager's ruling, 2026-11-16, relayed to
the user, who can overrule): the runnable threads of THIS build run's own
processes, as `scripts/build/run-load-sampler.py` counts them (`NROS_GATE_LANE`
in a process's environment). The target exists to show the pool bounds our
own oversubscription, and other tenants' load is not something a pool can
answer for: the agent hosts are shared (a CARLA / Autoware simulation on
newslab-118 put 631 runnable into one host-wide sample). Host-wide
`procs_running` / vmstat `r` is reported beside it as context. The baseline
numbers below were taken host-wide, before that was known.

- newslab-118, solo `just ci gate`: `check::build`'s runnable p90 is at most
  1.5 × cores (today 163 on 48), and its wall is no worse than +10 %.
- The 4-core host's tier-1 `build-test-fixtures`: its wall falls, and no stage
  runs alone below the pool's width while tokens are free (the joblog shows
  it).
- A 20-core host (nros 175's) repeats the first: `r` p90 at most 1.5 × cores
  (today 88 on 20).
- `check fast`, `ci gate` and a tier-1 fixture build stay green on all three.

#### Progress so far (2026-11-15)

**Step 1, provision: DONE** (#3960). ci-base and zephyr-ros bake make 4.4.1
(`index_tool.py install-source`) and ninja 1.13.2 under `/usr/local`.
`nros_pinned_make` / `nros_pinned_ninja` answer the SDK store first, then a
copy that passes the index row's smoke probe, so a system make 4.3 or ninja
1.10 never answers. 20 sites in 11 files that built the store path by hand now
call the helpers; gate `pinned-tool-one-lookup`.

**Step 2, prove: DONE.** The publish run for 29ea9b37f7 (43707885786) prints
`GNU Make 4.4.1` and `1.13.2` from the RUN step's own checks, in both the
ci-base and the zephyr-ci image log. On newslab-118 `nros_pinned_make` answers
from the store.

**Step 3, pool: DONE (#4004), measured on 48, 20 and 4 (emulated) cores.** `nros_pool_own`
(`scripts/build/jobserver-pool.sh`) is the one owner. `gate-lane.sh` runs every
lane under it, and the `build-test-fixtures` driver is pooled by default
wherever a pinned make 4.4 exists. The lane reports its load after every run
(`scripts/build/run-load-sampler.py`).

The first measurement corrected the baseline. procs_running is HOST-WIDE, and
newslab-118 is shared with another tenant's CARLA / Autoware simulation: its
busiest sample (631 runnable) was mostly that tenant's threads. So the sampler
now counts the lane's OWN runnable threads (`NROS_GATE_LANE` in the process's
environment) beside the host's, and the tokens left in the pool.

| host | run | check::build wall | lane runnable p50 / p90 / max | host runnable p90 | free tokens p50 (empty) |
| --- | --- | --- | --- | --- | --- |
| newslab-118, 48 cores | main 6ed248b898, no pool | 15m51s | 9 / 24 / 62 | 101 | — |
| newslab-118, 48 cores | pool, 48 tokens | 13m51s | 14 / 46 / 80 | 58 | 43 (22 % of samples) |
| nros 175's host, 20 cores | main, no pool, the same day (#3965) | 57m19s | — | vmstat `r` p90 88 (earlier W7 gate) | — |
| nros 175's host, 20 cores | pool, 20 tokens | 58m15s | 3 / 14 / 26 | vmstat `r` p90 28 | not sampled |
| nros 175's host, 20 cores | pool, 20 tokens, second sample | 48m36s | 2 / 11 / 29 | vmstat `r` p90 35 (tenants included) | 16 (27 % of samples) |

So far:
- **118 passes**: `r` p90 well under 1.5 × cores either way, wall 13 % lower.
  The pool is not what limits this host: tokens sat free.
- **The 20-core host passes on the same-day baseline.** Oversubscription is
  gone (`r` p90 88 to 28, against at most 30; idle p50 7 % to 30 %), and
  check::build is +1.6 % on a no-pool gate of the same day's main (57m19s).
  The first reading compared it with gates on older, smaller trees (41-55
  min) and called it a fail; that comparison was wrong. The second sample
  took 48m36s (-15 % on the same day's main), with free tokens p50 16 of 20
  while the lane ran little: the pool is not what holds this host back, and
  the work there is I/O-bound (`b` p90 165 to 236).
- **Read on the lane's own count (the acceptance text above), 175 passes.**
  The second sample's host-wide vmstat `r` p90 was 35, while this lane's own
  runnable p90 was 11 against 30; the busiest sample's non-lane owners were
  another user's processes.
- **4 cores, emulated, passes.** The tier-1 fixture build (`just
  build-test-fixtures lane=tier1`) on newslab-118 under `taskset -c 0-3`
  (`nproc` honours the mask, so the pool is 4 tokens). This is EMULATED: it
  measures the stranded-core question on 4 cores, not a 4-core host's disk.
  Both sides cold, one after the other, under the host lock (joblogs saved
  with the runs):

  | side | zephyr | threadx_linux | linux | stage span | whole build |
  | --- | --- | --- | --- | --- | --- |
  | main 6ed248b898, static split | 1168 s, alone first | 369 s, `inner=1` | 6174 s, `inner=1` | 7342 s | 9880 s |
  | pool, 4 tokens | 2253 s | 852 s | 5833 s | 5833 s (-21 %) | 8265 s (-16 %) |

  On main, once threadx_linux was done, linux ran alone at `inner=1` for
  about 5,800 s: this lane's runnable p50 2 on 4 cores. Under the pool all
  three stages start together, and in the same linux-alone stretch the lane's
  runnable p50 is 4, with the pool empty in 94 % of samples. No stage runs
  below the pool's width with tokens free. (Both runs then stop in the
  compile-check stage, on a main red unrelated to the pool, fixed separately.)

### W14 — re-measure host 241 now that its runners are back

- **Status:** OPEN. Measured from job history on 2026-11-17, with no new
  dispatch; the like-for-like dispatch below is not run. It feeds the open decision on running the queue's heavy jobs on
  self-hosted runners. It changes nothing.

Three runners are registered: `newslab-118-server`, `newslab-server-241` and
`newslab-server-241-queue`. Both 241 runners are containers on the same host
(24 cores, 125 GiB, work volumes on NVMe). The queue runner carries
`nros-queue` and takes only the queue's L3 job, so it has no 118 counterpart.

**Like for like, per step (2026-11-03..17, steps that succeeded and took
over 20 s, median minutes).** Whole-job times cannot be compared: almost
every run-matrix job in the window failed, at different stages, so a job's
length says how far it got. A step that succeeded is comparable across
runners, though not at the same commit and not from the same cache state.

| job / step | n 118 | 118 | n 241 | 241 | 241 / 118 |
|---|---:|---:|---:|---:|---:|
| tier 1 / `just build tier1` | 16 | 35.3 | 5 | 74.1 | 2.1x |
| tier 1 / `just ci tier1 run` | 6 | 10.3 | 2 | 25.3 | 2.5x |
| tier 2 / `just build tier2` | 11 | 37.6 | 4 | 96.8 | 2.6x |
| tier 1 / `just setup tier1` | 7 | 1.0 | 7 | 1.4 | 1.4x |
| tier 2 / `just setup tier2` | 26 | 1.4 | 12 | 2.3 | 1.7x |
| tier 1 / persistent-tree checkout | 9 | 0.4 | 5 | 4.9 | 13x |
| tier 2 / persistent-tree checkout | 14 | 0.4 | 8 | 5.8 | 15x |
| tier 1 / sweep orphans and disk | 22 | 0.7 | 11 | 4.7 | 7x |
| tier 2 nightly / sweep orphans and disk | 16 | 0.9 | 6 | 11.3 | 12x |

So host 241 is still 2-2.6x slower on the builds, the same band W7
recorded (2-5x). The filesystem-bound steps (checkout of the persistent
tree, the sweep) are 7-22x slower, which points at the host's I/O or its
load rather than at the build.

**Contention on the host.** Host 241 also runs the agents' local
`just ci gate` runs, and its load average read 55-71 on 24 cores while this
was measured. The queue runner's L3 job (80 successful runs, 2026-11-14..17,
median 26 min, range 14-63) by what else was running:

| alongside | n | L3 median, min |
|---|---:|---:|
| nothing seen | 24 | 23.8 |
| a local `ci gate` | 8 | 28.7 |
| the sibling 241 runner's job | 8 | 38.2 |
| both | 10 | 40.1 |

Of the 241 runners' 3,518 job-minutes since 2026-11-14 20:13, 1,040 (30 %)
ran while at least one local `ci gate` was running. That is a LOWER bound:
the gate intervals come from the 12 gate logs that survive in worktrees'
`tmp/` (a log is overwritten by the next run in that worktree), and a
gate's start is its end minus its reported total. The two runners on one
host contend with each other at least as much as with the gates.

**A nightly lost to it (2026-11-16).** Run 43816955034's `tier 2 nightly
(pairwise cover)` on `newslab-server-241` spent 400 min in
`just build tier2-nightly` (15:23-22:03Z), against 188 min on 2026-11-15, and
was cancelled at its 490-min job timeout before any cell ran. The host ran a
tier-1 fixture build of about 425 GB and back-to-back local `ci gate`s in that
window. Filed as [#2663](../issues/archived/2663-pairwise-nightly-times-out-when-host-241-runs-local-gates.md),
with the options (a per-host label, pausing the host queue in the nightly
window, a larger timeout) for the user.

**What this does not settle.** No pair here is the same commit on both
hosts with the same cache state, so the 2-2.6x mixes host speed with cache
warmth and load. The smallest dispatch that would settle it: one
`run-matrix.yml` `workflow_dispatch` of tier 1 at depth `build`, at one
commit, run once on each of `newslab-118-server` and `newslab-server-241`
while no local gate runs on 241, then the same pair again with warm caches.
That is two to four ~30-75 min jobs. Today it cannot be pointed at one
runner: both carry the same labels, so it needs a per-host label (W7's
suggestion) or a dispatch input that picks one, and that is a change this
item does not make.

**Update (2026-11-17, issue 2663).** The per-host label now exists in the
repo: a runner started with `NROS_RUNNER_HOST=<id>` carries `nros-host-<id>`,
derived by `scripts/lib/runner-host-label.sh` and checked by
`runner-doctor.sh`. Once the operator re-registers the runners with it, the
dispatch above can name one host. It still needs a `host` input on
`run-matrix.yml` that adds the label to the job's `runs-on`; that input is
not written yet. A follow-up moves the heavy scheduled jobs (tier 2 and the
pairwise nightly) onto the role label `nros-heavy`, which the operator gives
to `newslab-118-server`, so they no longer land on host 241. It lands after
the operator has re-registered (issue 2663, "Order").

**Update (2026-11-23).** Host 241's two runners are re-registered with
`NROS_RUNNER_HOST=241`, and both carry `nros-host-241`. Their supervision
loops are transient systemd user units, so a reboot loses them and the
variable with them: issue 2874 records each unit's command, working directory,
log and environment, for persistent unit files.

## Self-hosted runner cache observations (2026-10-09..14)

From the runner-sweep logs of the three self-hosted runners:

- **sccache** grew from 5-15 GiB to about 30-31 GiB on all three and
  plateaued (about 0.5 GiB/day near the top). That is consistent with a
  ~30 GiB cap set in the runners' environment; this repo sets no self-hosted
  `SCCACHE_CACHE_SIZE`, so it is unconfirmed.
- **fixtures area** 1.4-56.6 GiB against its 60 GiB budget (133 peaked at
  56.6 GiB on 10-13).
- **cargo-targets** 1-4 GiB typical; never pruned, because `cargo-sweep` is not
  installed.
- Filesystem free space is shared with other tenants and is not a measure of
  our caches.

Operator asks: confirm the sccache cap, and install `cargo-sweep`.

## Measuring

Rerun the measurement that produced this document after each work item: the
median per workflow and event over 20 completed, non-cancelled runs, plus the
per-step medians of the slowest jobs. It reads only the Actions API. Report
every number against the baseline tables above, and do not count a cancelled
run as a fast one.

## Not in scope

- Lane membership. What each tier runs is phase-410's decision and RFC-0061's.
  This phase makes the same work cheaper, not smaller.
- Disk exhaustion as a correctness problem (issue 1353). W1, W2 and W6 should
  relieve it, but closing it is that issue's job.

## Open issues that name this phase

Open issues whose `related:` names this phase (listed 2026-10-12, so the
link runs both ways). Listing one here records the link, not a claim that
this phase will fix it.

- [issue 2223](../issues/archived/2223-nightly-gate-build-tier-fills-hosted-disk.md) — RESOLVED 2026-11-03: the scheduled gate's `just check build` filled the hosted disk; sharded three ways like W8 (run 41583320229, worst shard 24 G free)
- [issue 2219](../issues/archived/2219-template-copy-out-zephyr-projects-built-on-no-lane.md) — RESOLVED 2026-11-04: a fourth merge-group part, `template-copy-out [zephyr]`, builds the five Zephyr projects (18.5 min with the CLI cache hit, run 41824085384)
- [issue 1869](../issues/archived/1869-shared-fixture-target-dir-thrashes-on-sizing-descriptor.md) — workspace fixture rows sharing a target dir rebuilt the core crates every run (W6; resolved by RFC-0100 D13)
- [issue 1177](../issues/archived/1177-no-alloc-nros-c-lane-runs-only-on-schedule.md) — RESOLVED 2026-10-23 (Option B: the no-alloc nros-c rows run in `compile-smoke`). `check::workspace-features` gates no merge, so its reds are found by embedded consumers -- two so far, and the tier i …

- [issue 2239](../issues/archived/2239-gate-scratch-dirs-leak-in-tmp.md) — RESOLVED 2026-11-05: both build gates take their scratch trees from `scripts/build/gate-scratch.sh`; a pass leaves none, a failure is kept until the next run of its gate and scope, an interrupted run's tree goes at exit or at the next run (`just check gate-scratch`). The interrupted-`nros build` jobserver directory it also found is [issue 2254](../issues/archived/2254-nros-build-jobserver-fifo-dir-leaks-on-signal.md).
- [issue 2254](../issues/archived/2254-nros-build-jobserver-fifo-dir-leaks-on-signal.md) — RESOLVED 2026-11-06: each new `nros build` jobserver retires the `nros-jobserver-*` directories whose owner is provably gone (pid plus `/proc` start time, both recorded in the name), and a failed build drops its pool before `exit`; three interrupted builds then one more run leave 0, where they left 3.
- [issue 2240](../issues/archived/2240-selftests-escape-into-enclosing-repo.md) — RESOLVED 2026-11-06: a self-test's scratch repo with `TMPDIR` inside a checkout discovered that checkout (`fixture-tree.sh`'s broken-store case wrecked it); `nros_bound_git_discovery` bounds discovery at the temp root for every caller of the clearing helper, the gate runner refuses a checkout-internal `TMPDIR`, and `check-hook-repo-side-effects` gained a `tmpdir` probe.
- [issue 2356](../issues/archived/2356-gate-units-overfill-runner-tmpfs.md) — this phase's in-gate unit bound (`nros_gate_unit_jobs`) stopped bounding anything once phase-543 W2 ran each unit as its own nextest test; 44 units filled the runner's 48 GiB /tmp. The bound, disk and CPU both, moved to the harness (`scratch-tree`, sized from TMPDIR's free space and the run's CPUs).

## Issues homed here (2026-11-07)

| issue | why it belongs here |
| --- | --- |
| [#2958](../issues/archived/2958-check-fast-reads-working-tree-not-pushed-commit.md) | Homed 2026-11-25. `just check fast` and the pre-push hook judge the working tree, not the pushed commit, so an unstaged edit (here: a `git mv` that left an issue's `status: resolved` unstaged, PR #4821) is green locally and red on hosted `check / fast`. Extended the same day: host 142 never ran `just setup-hooks`, so no checkout there runs the hook at all (worktrees share the common config, so it is per host). Proposed, not built: first get the hook installed or the opt-out stated per host; then the hook refuses when the tracked tree differs from the pushed SHA. |
| [#2663](../issues/archived/2663-pairwise-nightly-times-out-when-host-241-runs-local-gates.md) | Homed 2026-11-17 (W14). The pairwise nightly on `newslab-server-241` was cancelled at its 490-min timeout when the host also ran local gates and a tier-1 fixture build (build step 400 min, against 188 the night before). User ruling 2026-11-17: per-host labels. Prepared as `nros-host-<id>` per runner, and the heavy jobs request the role `nros-heavy`; the operator registers both. Resolved 2026-11-25: since the pin the nightly runs on 118 and reached its cells (run 45339477050); the contention left on 241 is runner against runner, an input to W14's like-for-like comparison. |
| [#2654](../issues/archived/2654-cli-release-build-not-incremental.md) | **Resolved** 2026-11-16: the CLI release build is incremental (`packages/cli/Cargo.toml`), every-commit rebuild 38.8 s to 5.0 s. Homed 2026-11-16 (the `nros` CLI build profile). The CLI's release build is not incremental: an edit rebuild takes 35.3 s, against 4.7 s with `incremental = true`. User ruling: GO, no added cleanup (the cache stays flat). Where to set it is open. |
| [#2655](../issues/archived/2655-cli-stamps-baked-into-largest-crate.md) | CLOSED 2026-12-02 (user ruling, wontfix): after issue 2654 a commit costs a direct `cargo build` about 8–10 s and `setup-cli` nothing, so the stamp move is not taken. Homed 2026-11-16. Every commit recompiles `nros-cli-core` (38.8 s), because its freshness stamps are baked in through `env!` and its build.rs watches the git index. HELD by the user until #2654's result. |
| [#2656](../issues/2656-cli-dev-profile-inherits-no-incremental.md) | Homed 2026-11-16. `packages/cli` inherits the shared `dev` profile's `incremental = false`, so `cargo test` edit rebuilds take 31.7 s. HELD: phase-340 W6's sccache rlib reproducibility needs it off. |
| [#2657](../issues/2657-cli-core-single-218k-line-crate.md) | Homed 2026-11-16. `nros-cli-core` is one 218k-line crate and the whole serial critical path of a 48 s cold build. HELD by the user until #2654's result. |
| [#2299](../issues/archived/2299-sync-central-patch-unused-in-host-tools.md) | Three "patch … was not used" warnings per host-tool cargo call: build noise on the CI build path this phase owns. **Resolved 2026-11-09**: a host tool's cargo runs outside the workspace config, on the toolchain resolved at the package. |
| [#2344](../issues/archived/2344-fixture-builds-refuse-bundled-interfaces-on-runner.md) | Reopened 2026-11-07: tier 2 on the 241 runner stops on the bundled-interfaces refusal, because its image predates `ENV AMENT_PREFIX_PATH`. Closes when every runner image is rebuilt from main. |
| [#2369](../issues/archived/2369-sdk-release-504-ejects-merge-queue.md) | **Resolved** 2026-11-11: a GitHub release 504 during `nros setup` fails the merge-group `template-copy-out` jobs and ejects unrelated queue entries: the required gate's reliability, which this phase owns. |
| [#2412](../issues/archived/2412-sccache-main-entries-overrun-cache-budget.md) | **Resolved** 2026-11-17. Per-commit `sccache-Linux-check-<sha>` entries (about 2 GB each) and superseded CLI target dirs on `main` held 10.67 GB of the 10 GB cache budget (2026-11-10). `warm-cache` now prunes each family to the entry it just saved. |
| [#2318](../issues/2318-cmake-leaf-recompiles-host-tooling.md) | Rehomed 2026-11-15 from phase-543 (archived). Every CMake leaf recompiles the same host tooling into `build/corrosion-cargo` (about 80 % of it is host-side), which is build cost on the lanes this phase speeds up. |
| [#2380](../issues/archived/2380-linux-check-gate-near-its-timeout.md) | Rehomed 2026-11-15 from phase-543 (archived). The build gate `linux-check` uses 62 to 87 % of the harness's 2400 s timeout, so a loaded host turns it red: make the gate cheaper or split it into units, W5's shape. Resolved 2026-11-18: split into per-leaf units; eight loaded gates, slowest unit 137 s. |
| [#2602](../issues/archived/2602-gate-host-lock.md) | **Resolved** 2026-11-15: `just ci gate` runs under one `flock` per host (`scripts/ci/gate-host-lock.sh`, tests in `just check gate-host-lock`). Homed 2026-11-15. `just ci gate` takes no host lock, so two gates on one host turn each other red (newslab-243 and newslab-175 that day). The user-approved design is one `flock` per host, with a timeout on the holder and a cap on the waiter. |
| [#2611](../issues/archived/2611-worktree-prune-merged-own-worktrees.md) | **Resolved** 2026-11-15: `just worktree-prune` lists, and with `--apply` removes, the caller's own worktrees whose work is on main, refusing anything unowned, unmerged, unsaved or unpushed (`just check worktree-prune`); `just ci gate` reminds when one over 10 GB is waiting. Finished worktrees had filled /home on newslab-243. Beside #2602: both are one host shared by many gates. |
| [#2733](../issues/archived/2733-gate-housekeeping-outside-wall.md) | **Resolved** 2026-11-19: `gate-host-lock.sh --housekeeping` runs `_gate-housekeeping` after the verdict, outside the wall limit and hang detector, under its own 900 s limit, warning only. Homed 2026-11-19. `just ci gate` ran its post-verdict housekeeping (`trim-caches`, the worktree reminder) inside the host lock's wall limit, so a slow gate whose 11 steps all passed was killed red during the trim (newslab-175, PR #4300). Beside #2602, whose lock it corrects. |
| [#2374](../issues/archived/2374-zephyr-cached-conf-file-freezes-board-fragment-discovery.md) | RESOLVED 2026-11-09: a Zephyr build dir cached the `CONF_FILE` list it discovered, so a deleted board fragment failed every later configure, `cmake <dir>` included, and W6's warm build trees would hit it. The module now re-runs Zephyr's own discovery whenever the cached value is one discovery wrote (`zephyr/cmake/nros_discovered_config.cmake`), so add and delete both behave on an incremental build; gate `zephyr-discovered-config`. |
