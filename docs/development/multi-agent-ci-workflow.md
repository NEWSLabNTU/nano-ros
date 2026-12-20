# Multi-agent CI workflow

**Status: first drafted 2026-08-28, written to be argued with.** Much of it
has landed since. A section re-read against the tree says so, with its date;
a section with no date is the proposal as drafted, and its measurements and
recipe names are those of 2026-08-28.

> Claiming and filing below (the `claim` and `issue-new` recipes,
> `refs/claims/`) are superseded by RFC-0149 D3: issues and work items are GitHub issues, taken
> with `/claim <session name>`. AGENTS.md "Issues and work items live on
> GitHub" has the current flow.

Ten-plus agents work this repo concurrently. Each one runs a long local
verification before pushing, they collide on the same issues and phases, and the
GitHub CI that was supposed to catch the rest takes hours. This doc proposes a
shape that keeps the guarantees and removes most of the waiting.

## What is actually expensive

Measured on this tree, 2026-08-27/28:

| thing | size / cost |
| --- | --- |
| Zephyr SDK under `scripts/zephyr/` | **9.2 GB** (`sdk/` 7.8 + `downloads/` 1.4) |
| `actions/cache` limit | **10 GB per repository**, LRU |
| GitHub-hosted runner disk | ~14 GB |
| `just ci` (tier 1) end to end | 40–90 min, dominated by fixture builds |
| one C++ Cyclone fixture leaf | ~2m42s on a 32-thread machine |
| fixture manifest | 314 `[[fixture]]` rows |

The SDK does not fit in the cache and barely fits on the runner, so every heavy
hosted job re-provisions it. That is where the hours go — not in compiling our
own code.

A second cost is structural: `check-tier-preconditions` demands fixture
freshness unconditionally, so a **docs-only commit pays the same treadmill as an
RMW change**. Two commits in this session did exactly that.

## Runner topology

Split by what can physically run where. This is the topology the workflows
implement today (re-read against `.github/workflows/` on 2026-11-12,
phase-535 W8.6); the `L*` names are the original plan's.

| lane | trigger | runner | workflow / job |
| --- | --- | --- | --- |
| **source + compile smoke** | `pull_request` | hosted | `gate.yml`: `check-fast`, `check-fast-compile`, `check-compile-smoke`, `check-cli-tests`, `check-workspace-all`, heard by the required `CI` |
| **unit + merge-gating gates** | `merge_group` | hosted | `gate.yml`: the same plus `check-test-unit`, `check-template-copy-out`, `check-lane-contracts`, heard by `CI`. No unit tests run on a pull request |
| **host boards' per-merge runtime (measurement)** | `workflow_dispatch` only | hosted, one shard per board | `merge-runtime.yml` (phase-535 W8): re-measures what a per-merge runtime lane would cost. The boards are `daily` since the 2026-11-12 ruling (RFC-0122 D9); never in `CI` |
| **L3 cross-build** | `merge_group` | self-hosted | `queue.yml` `l3`, advisory, gated on `NROS_SELF_HOSTED_READY` |
| **post-submit** | `push` to main | hosted | `post-submit.yml` `dep-chain` |
| **tier 1 / tier 2 runtime** | `schedule` (daily) | self-hosted | `run-matrix.yml` `tier1`, `matrix` |
| **per-platform + Zephyr nightly** | `schedule` (daily) | hosted | `nightly.yml` `platform` (build + `just test <platform>`), the Zephyr jobs (build only), and the self-hosted `matrix-nightly` pairwise cover, which keeps the Zephyr boards' `daily` (RFC-0122 D8, amended 2026-11-27) |
| **host unit + feature sweep** | `schedule` (daily) | hosted | `host-tests.yml` |
| **L5 interop** | `schedule` (daily) | hosted | `live-peer.yml` (ROS 2 peers in the CI image) |
| **book probe** | `schedule` (weekly, Sunday) | hosted | `weekly.yml` |
| **L6 hardware** | manual | self-hosted `nros-hw` | real boards |

The split is not arbitrary: a **hosted** runner gets what fits in ~14 GB of
disk with the CI images' toolchains (`nano-ros-ci`, and `nano-ros-zephyr-ci`
for Zephyr native_sim). The cross toolchains and QEMU sets that do not fit run
self-hosted.

### Runners behind NAT are fine

A GitHub Actions self-hosted runner **polls outbound over HTTPS**; nothing
connects to it. No inbound ports, no port forwarding, no static address. A
runner behind NAT needs only outbound 443 to `github.com`,
`api.github.com`, `*.actions.githubusercontent.com` and the artifact/cache
hosts. This is the normal deployment, not a workaround.

Consequences worth planning for: a NAT'd runner cannot be reached for debugging,
so it must ship its logs as artifacts; and it may be behind a slow uplink, so it
should be labelled for jobs whose cost is CPU rather than download.

### Labels, not hostnames

Register each runner with labels describing what it *has*, and target jobs by
label:

| label | means |
| --- | --- |
| `nros-sdk-zephyr` | the 9.2 GB SDK is provisioned and warm |
| `nros-qemu` | QEMU + the RTOS toolchains |
| `nros-ros2` | a real ROS 2 install for interop lanes |
| `nros-big` | ≥16 cores, for fixture fan-out |
| `nros-queue` | the merge queue's own runner: a role, not a capability. It must carry `nros-sdk-zephyr` + `nros-big` and must NOT carry `nros-qemu` |
| `nros-heavy` | a role: this host shares no cores with local gates, so the heavy scheduled jobs (tier 2, the pairwise nightly) may run here. It must carry `nros-qemu` + `nros-sdk-zephyr` + `nros-big` and must NOT carry `nros-queue` |
| `nros-disk-tier1` | a role: this host keeps at least 163 GiB free for the tier-1 job (its measured fixture tree, `scripts/ci/lane-disk-needs.tsv`, plus the 10 GiB guard floor). The operator grants it after measuring the host's free space over time (#6177). It must carry `nros-qemu` + `nros-sdk-zephyr` + `nros-big` |
| `nros-host-<id>` | which machine this runner is on. Derived from `NROS_RUNNER_HOST=<id>`, never typed. No job is pinned to it |

Then `runs-on: [self-hosted, nros-sdk-zephyr]` rather than naming a machine.
Adding a second runner is registration plus labels; nothing in the workflows
changes.

The host label is the one exception to labelling by capability, and it is
deliberately not what jobs route on (issue 2663). Host 241 runs the agents'
local gates beside its runners, which no capability can express, so the heavy
jobs ask for the ROLE `nros-heavy` and the operator grants it to the hosts
that qualify. Pinning them to a host label instead would make that host a
single point of failure, and the next qualifying host a workflow edit. The
host label exists so a like-for-like comparison can name a host, and so a
job's runner reads back as a machine.

`nros-disk-tier1` is the same kind of role, for disk (#6177). Tier 1's fixture
tree is 153 GiB, and a host whose filesystem is shared with other work can
hold that one day and not the next (runner 118: 117 GiB free on 2026-12-11,
151 on 2026-12-12). One reading proves nothing, so a probe cannot grant it:
the operator measures the host over time and grants the label only where the
room holds. The job still refuses in seconds when it lands somewhere short
(`scripts/ci/lane-disk-need.sh`); the label keeps it from landing there in the
first place. It was granted to the 241 runner first (2026-12-12).

### The merge queue has its own runners

`queue.yml`'s L3 requests `[self-hosted, linux, nros-queue]`. `gate.yml`'s
`merge_group` jobs do not: they feed the required `CI` and run hosted, so a
self-hosted outage can never block the required path. Every scheduled self-hosted lane
(run-matrix, the nightly) requests `nros-qemu`. A queue runner is registered as
`nros-queue,nros-sdk-zephyr,nros-big` and never with `nros-qemu`, so no scheduled
job can be handed to it. GitHub gives a job only to a runner that holds every
label the job requests. Before this split, one long scheduled run on the only
capable runner held L3, and L3's constant concurrency group then held every
later queue run behind it: 647 minutes on 2026-11-12. `runner-doctor.sh` refuses
a `nros-queue` set that breaks either rule, and rule `queue-runner-label` of `just check workflow-lint`
holds the workflow side.

To run both kinds on one host, run two loops with different `NROS_RUNNER_NAME`s.
Each runner container's `_work` is its own volume, `nros-runner-job-<name>`,
bound to `<store root>/jobs/<name>` on the disk chosen for runner data and
recreated empty before every job. So every job starts in an empty checkout and
the two containers never share one (#5203; each self-hosted job's first step
asserts that the checkout and its parent are empty, gate
`check-runner-fresh-workspace`). The run-matrix fixture tree,
`_work/<repo>/nros-fixture-tree`, is in that `_work` too, so it goes with the
job, and `scripts/ci/fixture-tree.sh sync` removes every untracked and
ignored file at job start for a runner whose tree does persist: every job
starts clean, and nothing one job built reaches the next. The SDK store and
the caches are shared, and the shared compiler cache is what keeps a cold
build fast. A runner joins it (#5202) through a 0600 env file on its host,
`~/.config/nano-ros/runner-shared-cache.env`, passed with `--env-file` (#5392;
its contents are in `scripts/build/shared-cache.sh`'s header). With no such
file it uses the host's own sccache. Its `SCCACHE_BASEDIRS` names both build
roots, `/home/runner/_work/<repo>/<repo>` and
`/home/runner/_work/<repo>/nros-fixture-tree`. A host that ran the warm tree
still has the `nros-runner-fixtures` / `-queue` volumes; removing them is the
operator's call.

### Capacity: one runner serialises the queue

L3/L4 on a single self-hosted runner makes that runner the queue's critical
path — every batch waits on it, and a 40-minute batch means a 40-minute
minimum latency no matter how small the change. Two runners with the same
labels halve that; the queue schedules across them with no workflow change,
which is the point of labelling by capability rather than hostname.

The hosted side has its own ceiling: a public repo on the Free plan gets 20
concurrent jobs. Ten agents each opening PRs that fan out L0/L1/L2 can reach it,
and jobs then queue invisibly. Fan out per *changed area*, not per platform, and
keep L0 a single job rather than one per gate.

### Security — this is a PUBLIC repo

GitHub advises against self-hosted runners on public repositories: a fork's pull
request can run arbitrary code on the machine. This is not theoretical and the
machines here also carry unrelated research work.

Rules, all of them:

1. Self-hosted jobs trigger **only** on `merge_group` and `push` to `main` —
   never on `pull_request` from a fork. Fork PRs get hosted runners only.
   A job in a workflow that ALSO triggers on `pull_request` may reach the pool
   only through an event-routed `runs-on` whose condition admits no
   pull-request event (phase-489 W2: `gate.yml`'s `check-workspace-all`,
   `check-test-unit` and — issue 1453 — `check-template-copy-out`,
   self-hosted on `merge_group` / `workflow_dispatch`,
   hosted otherwise). The repo requires approval only for FIRST-TIME
   contributors, so a returning contributor's fork PR runs without one — the
   route, not the approval setting, is what keeps it off the pool.
2. Require approval for first-time contributors.
3. Run the runner as a dedicated unprivileged user, ideally in a container or
   VM, never as the account holding other work.
4. Ephemeral runners (`--ephemeral`) so one job cannot leave state for the next.

#### Why a container is enough *here* — and where that stops being true

Rule 3 says "ideally in a container", which understates it in one direction and
overstates it in the other. The standard advice is that a container does NOT
isolate an untrusted job, and that advice is correct — but it is aimed at the
escapes people add to make CI work. Mounting the host Docker socket, or
`--privileged` / docker-in-docker, both hand a job root on the host. Guidance
saying "containers are insufficient" is describing jobs that build images or
start containers.

Ours do neither, and that was **measured**, not assumed. Across all the
self-hosted lanes (`run-matrix`, the `queue` L3 job, and the `nightly` matrix;
`build-wide` was a fourth until it was deleted): zero references to Docker, zero to KVM, zero device mounts.
QEMU runs in pure emulation under `-icount shift=auto`, which is deterministic
and *incompatible* with KVM, so not even `/dev/kvm` is wanted.

So the escapes are not needed, and `just runner-container` **refuses**
to add them — `--privileged` and a socket mount both exit 2 with the reason.
That refusal is the whole security argument. It stops being valid the moment a
job needs to build an image, and at that point the honest answer is a microVM
(or GitHub's hosted runners), not a flag.

Two things this does *not* buy, stated plainly:

- It bounds what someone **with write access** can reach. It does not eliminate
  it. Rule 1 is what keeps fork PRs out, and it is load-bearing — verified: every
  self-hosted job triggers only on `push`, `merge_group`, `schedule` or
  `workflow_dispatch`, or is event-routed to the pool on those alone, and
  `check-workflow-runner-isolation` keeps it that way (it parses the route with
  `scripts/lib/runner_route.py` and fails closed on any condition it does not
  fully understand).
- It is not a sandbox against a determined kernel exploit. It is a boundary
  against the ordinary case: a job that misbehaves, leaks processes, or fills a
  disk on a machine carrying unrelated research work.

**`--read-only` is deliberately NOT used**, and the reason is recorded here so
nobody re-derives it. The runner resolves its `_diag` log directory from its
binary's REAL path, so an immutable install under `/opt` reached by symlink is
still written to — and it does not fail cleanly: the process dies with rc=139,
an unhandled `IOException` out of `HostTraceListener`. Making it work means
copying the whole ~200 MB install into a tmpfs on every start, to buy a property
`--ephemeral` already provides (the writable layer dies after ONE job). What IS
applied, and tested end-to-end: `--cap-drop ALL`, `--security-opt
no-new-privileges`, `--user runner` (uid 1001, never root), `--pids-limit`, no
host bind mounts, no socket, caches as named volumes.

Runner **v2.329.0 or later** is required to configure or re-register since
GitHub's 2026-06-12 change; the image pins it.

#### A missing dependency on a self-hosted runner is fixed in the IMAGE

The runner is a container, started by `scripts/ci/runner-container.sh` on a
workstation. So when a self-hosted job fails for want of something, there is one
place the fix goes — the image — and one place it must not go, which is an
`apt install` somebody types on the box.

This is structural, not a style preference:

- **The running container cannot install it anyway.** It runs `--cap-drop ALL
  --security-opt no-new-privileges` as a non-root user, so `sudo apt` inside a
  job fails even where the package name is right. `runner-provision.sh` also
  never sudoes and never installs a system package, by its own rule
  (phase-327 W2 / issue 0368 F1: sudo-less installers run first, the
  system-package step only *prints*). Between them, a system-wide dependency has
  exactly one producer.
- **A host install is invisible and unreproducible.** It is not in the image, so
  a fresh container does not have it; it is not in `nros-sdk-index.toml`, so
  nothing describes it; and nobody can later say what that runner actually
  carries. That is issue 0833's shape — a machine whose toolchain is a thing no
  file accounts for — and it is exactly the state `runner-provision.sh` exists
  to prevent for everything *else* the runner needs.
- **The image is generated from the index**, not hand-written.
  `runner-container.sh` resolves `[prereq.*]` through
  `scripts/sdk/prereq-packages.py` and `[python.*]` through
  `scripts/sdk/python-packages.py`. A literal package list in either the script
  or the Dockerfile is the second source of truth the whole arrangement exists
  to avoid.

The loop, in full:

```sh
# 1. Declare it in nros-sdk-index.toml — the layer it belongs to, with its
#    apt position: `apt = [..]` xor `apt_refused = "<why>"` (issue 1481).
# 2. Rebuild the image. This regenerates the Dockerfile from the index first.
NROS_RUNNER_NAME=<this-runner> scripts/ci/runner-container.sh <labels> --build
# 3. Restart. `--ephemeral` means the old container finishes its job and exits;
#    the supervision loop (`just runner-loop-container`) starts the new image.
NROS_RUNNER_NAME=<this-runner> scripts/ci/runner-container.sh <labels> --run
# 4. Ask what the runner now claims and whether the claims hold.
scripts/ci/runner-doctor.sh <labels>
#    `--check` on either script prints the plan and touches nothing.
```

**Updating a runner whose loop is live** (the W5 rollout sequence, used on 241
and 118 in 2026-12). The loop re-reads its scripts and the `:local` image on
every iteration, so neither may change under it:

1. Back up: `docker tag nano-ros-runner:local nano-ros-runner:pre-<change>`, copy
   `runner-shared-cache.env` aside, and record the loop checkout's HEAD.
2. Build into a SEPARATE tag from a SEPARATE checkout:
   `NROS_RUNNER_IMAGE=nano-ros-runner:next scripts/ci/runner-container.sh <labels> --build`,
   run in a fresh worktree of `origin/main`, never in the loop's own checkout.
3. Drain the loop: `NROS_RUNNER_NAME=<name> scripts/ci/runner-drain.sh --wait`.
   It writes the loop's drain file, so the loop exits at the top of its next
   iteration instead of registering another runner, and a running job
   finishes first. If the runner is idle, the script also deletes its
   registration on GitHub, so no job can be assigned to it. GitHub refuses to
   delete a busy runner, so that step cannot fail a job. **Never stop a loop by
   "wait until idle, then `kill`"**: an idle runner can be handed a job between
   the check and the kill. On 2026-12-10 that killed a merge-group L3 run on
   host 241, which was picked up four seconds after the idle check. If the
   drain does not finish within your cap, delete the drain file (the script
   prints its path, taken from the loop's own environment) and leave the
   runner unchanged rather than down. The script exits 1 at once, printing
   GitHub's reason, if it cannot read the runner list or cannot delete an
   idle runner: such a loop would stop only after its next job, so there is
   nothing to wait for. With no loop running it writes nothing, and names a
   leftover drain file if there is one, because that file would stop the next
   loop as soon as it starts.

   **The first drain of a loop started before the drain existed** (any loop
   older than the drain check in `runner-loop-container.sh`) needs one manual
   switch: that loop has already read its `while` body, so it never checks
   the drain file, even after the script on disk changes.
   1. Run `runner-drain.sh` without `--wait`. It deletes the IDLE runner's
      registration. A busy runner is left alone: run the script again once
      its job ends.
   2. Watch the loop's log (`journalctl --user -u <unit> -f`, or the bare
      process's log file) for either line:
      - `job N finished; sweeping`. **This is the one seen in practice**
        (measured on host 118, 2026-12-11): deleting an idle registration
        makes the ephemeral container exit with status 0, so the old loop
        treats it as a finished job and runs its sweep. The sweep takes
        about 40 to 60 s on 118, and no runner is registered during it.
      - `container exited <rc> (failure 1 of …)`, if the container exits
        non-zero instead. The old loop then sleeps 15 s before registering
        a new runner.
   3. During that window (the sweep, or the 15 s), stop the loop. No job can
      be running, because the registration is gone. Where it is a user unit
      (host 241): `systemctl --user stop <unit>`. Where it is a bare process
      (host 118): `kill -TERM <pid>` on the loop's own pid, found by its
      `NROS_RUNNER_NAME` in `/proc/<pid>/environ`, never by pattern. The loop
      traps TERM, and the trap runs once the foreground sweep returns, before
      the next registration; it logs `stopping after N job(s)`. If you miss
      the window, the old loop registers a fresh, idle runner; go back to
      step 1.
   4. Delete the drain file the old loop never read; the script printed its
      path. Otherwise the new loop stops as soon as it starts.
   5. Continue with step 4 below. From then on, `--wait` is the whole
      procedure.
4. Fast-forward the loop's checkout to the commit the image was built from,
   and only then retag `:next` as `:local`.
5. Edit the env file's changed lines only (for #5203, `SCCACHE_BASEDIRS`).
6. **On a disk-tight host, retire the earlier design's stores before the first
   job**: `scripts/ci/runner-store.sh --retire --check` lists them with sizes.
   Deleting them needs the user's one-time OK, recorded as
   `~/.config/nano-ros/runner-retire-ok`, then `--retire`. Without this, 118's
   first clean tier-1 job hit the 10 GiB disk floor at 67 GiB of fixtures,
   with the retired 97 GiB warm tree still on the disk.
7. Restart the loop with the same environment, and check there is exactly one
   loop process. Where the loop is a persistent user unit (host 241,
   `nros-runner-loop{,-queue}.service`), that is `systemctl --user start <unit>`;
   `systemd-run --unit` refuses a name that has a unit file. The entrypoint's runner-doctor must say OK; then dispatch
   `runner-isolation-probe.yml` for the host.

Rollback: stop the loop, check out the recorded HEAD, retag `:pre-<change>`
as `:local`, restore the env file, and restart.

`runner-doctor.sh` reports per label — `[OK]` with the version it found, or
`[MISSING]` with what it looked for — and the container's entrypoint runs it
**before** registering, exiting 78 (`EX_CONFIG`) rather than joining the pool
with a label it cannot keep. A runner that appears on GitHub has already passed
it.

What does *not* go in the image: anything installable as the `runner` user, which
persists in the named volumes — rustup, the cargo tools, the SDK store
`nros setup` writes, `west` in the in-repo Zephyr venv, the checkout. The split
is **who can install it**, not preference: root-only things are baked,
user-writable things are provisioned by the same verbs a contributor runs.

**Where the volumes live is one variable, and every runner verb must see it.**
`runner-store.sh` roots the eight bind-backed stores at
`NROS_RUNNER_STORE_ROOT` (default `$HOME/nros-runner`), and `runner-container.sh
--run` and `runner-bootstrap.sh` both call its `--ensure`. So run
`runner-loop-container`, `runner-bootstrap` and `runner-store` with the SAME
value — a verb started without it looks under `$HOME`, creates or ACLs empty
directories there, and reports the wrong root (it only warns, and does not
re-point, a volume that already exists). Put the store on a fast local disk,
not a contended one: the lab host's runner moved off a spinning `/home` onto an
SSD for exactly that. To move a store, copy it **as the container's UID** (a
one-off container of the runner image with only the two store paths mounted),
never with a host `rsync`/`cp`, which cannot keep the file owners and leaves a
checkout git refuses (`detected dubious ownership`) and caches the runner cannot
write.

The worked example is the `[python.*]` layer (issues 1457, 1482). Tier-2 nightly
died on `ModuleNotFoundError: No module named 'catkin_pkg'` eleven minutes into
a Zephyr build, and the first three readings of it were "the runner needs three
pip installs", "the runner needs ROS" and "this needs root, which no agent has".
All three are the host answer. A ROS-less runner is the *design* — the job's
labels carry no `nros-ros2`, and the `[python.*]` layer exists precisely so the
cyclone msg→IDL road works without a ROS install — and what was actually missing
was four modules the image never carried.

The second worked example is the zenoh ROUTER (issue 1695). Once tier 2 held
zenoh cells, `ci::_require-lane-router` (issue 1670) refused every run on a
runner that resolved no `rmw_zenohd`. The image now carries exactly ONE ROS
package — `[prereq.ros-rmw-zenoh-cpp]`, resolved by `prereq-packages.py` for the
image's distro, from the repository `scripts/sdk/ros2-apt-source.sh` adds — and
`ENV ROS_DISTRO`, which is how `nros_zenohd_bin` finds it. It does NOT set
`AMENT_PREFIX_PATH`: that would make the prefix's message packages discoverable
to every build, which is a different decision from "has a router". The router
gets its prefix's environment for its own process only (`nros_router_env_exec`
and the harness's twin source `<prefix>/setup.bash` when the caller has not),
because measured in this image it cannot start without it: no RUNPATH, three ROS
libraries beside `libzenohc`, and an abort on an unset `AMENT_PREFIX_PATH`. The
layer order was measured rather than chosen: the repository is added BEFORE the
`[python.*]` layer, because that layer measures the image's own apt and, behind
universe alone, installs a `python3-catkin-pkg` that the router's dependencies
then collide with in dpkg.

## Scripts to own the procedure

Registration should be one command, not a wiki page.

| script | does |
| --- | --- |
| `scripts/ci/runner-register.sh <labels…>` | download the runner, `--ephemeral`, configure with a short-lived registration token, install the service, apply labels |
| `scripts/ci/runner-provision.sh <labels…>` | make the labels true — install the Zephyr SDK, QEMU, ROS 2, toolchains — reusing `nros setup` so a runner and a contributor provision the same way |
| `scripts/ci/runner-doctor.sh` | assert every label's claim actually holds; refuse to register a runner that lies about what it has |
| `scripts/ci/runner-sweep.sh` | reap orphaned process groups and stale build dirs between jobs |
| `just runner-up <labels…>` | the whole procedure in one verb — resolve the repo and mint a token via `gh`, build, start, verify labels. Falls back to `--repo` / `--token -` when `gh` is absent or the operator is not an admin |
| `just runner-container <labels…>` | build and start the runner in an unprivileged container — the whole procedure in two steps, and it refuses `--privileged` / a Docker socket mount rather than trusting the operator to remember |

`runner-doctor.sh` matters more than it looks: a runner labelled
`nros-sdk-zephyr` without the SDK produces a red that looks like a code failure.
It is the same class as the vacuous gates catalogued below.

`runner-sweep.sh` also owns **disk GC**, and that is not a detail: the
persistence that makes a self-hosted runner fast is the same property that lets
it rot. A 9.2 GB SDK, per-coordinate fixture trees, sccache and `build/` all
grow without bound, and a runner that fills its disk fails in ways that look
like code failures. Budget per label, evict LRU, and report the high-water mark.

`runner-sweep.sh` is not optional either. This session found **71 orphaned
`add_two_ints_server` processes**, oldest 10 days, each holding a DDS
participant; issue 0659 recorded 59 of the same in August. On a shared runner,
one leaked peer becomes every later job's flake.

## Lanes, re-arranged by execution cost

Today's tiers are cuts of a combinatorial matrix — 1-wise, pairwise, full. That
axis does not predict wall-clock. **Execution cost does**, and it partitions the
platforms cleanly:

| group | platforms | needs |
| --- | --- | --- |
| **host-executable** | `Linux`, `ZephyrNativeSim`, `ThreadxLinux`, `FreertosPosix` | nothing but a host compiler |
| **cross-build** | every RTOS target | cross toolchain (Zephyr targets: the 9.2 GB SDK) |
| **cross-run** | same, booted | the above + QEMU |
| **interop** | native + real ROS 2 | a ROS install and a router |
| **hardware** | `s32z270`, FVP | a board or a licensed model |

`ZephyrNativeSim` builds with `ZEPHYR_TOOLCHAIN_VARIANT=host` — **plain host
gcc, no SDK**. So the host-executable group carries roughly 50 runtime cells,
including three RTOS APIs, at host speed on a hosted runner. When this was
drafted, `just ci` ran `NROS_TEST_SCOPE=linux` and got none of it. That name
filter is retired (issue 1900); every lane now narrows by fixture coordinate.

### The lanes

| lane | contents | cost | where |
| --- | --- | --- | --- |
| **L0 source** | the 43 buildless gates | seconds | pre-commit, PR |
| **L1 unit** | affected crates: check, clippy, unit tests. No fixtures | 2–5 min | PR |
| **L2 host-exec** | the four host-executable platforms, all workloads | 10–20 min | PR / merge queue |
| **L3 cross-build** | compile + link + **symbol** checks for cross targets. No QEMU | 10–30 min | merge queue, affected platforms only |
| **L4 cross-run** | QEMU boot + e2e | hours | post-submit, tier-1 boards; nightly, the rest |
| **L5 interop** | real ROS 2 peers, router | slow + flaky | nightly, isolated |
| **L6 hardware** | real boards | manual | pre-release |

L5 gets its own lane specifically because it is the flakiest and would
otherwise poison merge-queue batches.

### Correction — "host-executable" is about RUN cost, not BUILD cost

**Measured 2026-08-28, and it invalidates this section's cost estimate.** The
lane table above put L2 at "10–20 min" on the reasoning that the
host-executable platforms need no cross toolchain and no QEMU. That is true of
RUNNING them and says nothing about BUILDING them, which is where the time is.

Fixture rows per platform:

| platform | rows |
| --- | ---: |
| `linux` | 196 |
| `zephyr` | 68 |
| `threadx-linux` | 43 |
| `freertos-posix` | 2 |

309 of the manifest's 314 rows. An L2 defined as "the four host-executable
platforms" therefore builds essentially the ENTIRE fixture set — roughly double
what tier 1 builds today, so an hour or two, not ten minutes.

**Consequence: L2 cannot be a pre-merge lane until the fixture cache exists.**
W10 moves ahead of putting L2 in the queue, rather than last. This is the second
time measurement has re-ordered this plan; the first was discovering CI is red
rather than slow.

### Correction — `check-build` is not a compile tier

L1 was specified as "affected crates: check, clippy, unit tests". In this tree
`check-build` also runs per-backend TEST SUITES — `check-c`, `check-cpp`,
`check-rmw-cyclonedds`, `check-cli-tests`, `check-required-features-tests`. That
is deliberate (issue 0319 moved the Cyclone suite into a `check-*` lane
precisely so `just check` would run it), but it means L1 as first defined is not
a minutes-long compile tier.

Either L1 decomposes — compile and lint in L1, backend suites in L2 — or the
lane table's L1 budget is wrong. Decomposing is the better answer and is not yet
done; the budget in the table above should be read as aspirational until it is.

## Test methods: pick the cheapest witness per defect class

The important question is not "which platforms do we run" but "what is the
cheapest thing that catches this class of bug". Most of this repo's recurring
embedded defects do **not** need QEMU:

| defect class | recorded as | cheapest witness | lane |
| --- | --- | --- | --- |
| 32-bit layout / sizes mirror | 0088→0114→0122→0123→0245→0268 | one 32-bit **cross build** + static assert | L3 |
| linker sections, staticlib DCE | 0155, 0163 | `rust-rtos-link-check` | L3 |
| static RAM ceiling | phase-392 | **`just mem-report --check` on the cross ELF** | L3 |
| allocation on a no-alloc path | 0816 | `check-no-alloc-image` — `nm` the ELF | L3 |
| ABI / vtable drift | 0238, 0331 | static asserts + `check-rmw-abi-shape` | L0/L1 |
| RTOS API misuse (mutex pools) | 0129, 0139 | host-executable port | L2 |
| allocator provenance, cross-heap free | 0811 | symbol check, then one cross-run | L3, L4 |
| discovery, session, protocol | 0157, 0161 | host-executable port | L2 |
| priority inversion, starvation | 0623 | cross-run | L4 |
| WCET, real timing | — | hardware | L6 |

**The payoff: nearly every embedded-specific class has a build- or symbol-level
witness.** A 32-bit ELF that never boots still proves layout, linkage, static
RAM and allocation-freedom. QEMU is needed for scheduling, timing and real
transport behaviour — and for little else.

Two of those witnesses landed this week and are not yet wired into any lane:
`scripts/nros-mem-report.py --check` and `scripts/check-no-alloc-image.py`.
Pointing them at cross ELFs in L3 converts phase-392's whole campaign from a
manual measurement into a gate.

### Other method rules

1. **One witness per class, not the cross product.** 32-bit layout needs *one*
   32-bit target, not four. Platform *coverage* can be sampled; property
   *witnesses* cannot be, and must always run.
2. **Prefer compile-time to runtime.** `bound_fits`, the FFI mirror asserts and
   `const { assert!(...) }` cost nothing and cannot flake. This tree already
   does it well — extend it rather than adding runtime cases.
3. **Build-only is not second-class.** It is the whole of L3 and it catches the
   majority of the classes above.
4. **Every gate ships a self-test** proving it fails on what it forbids. One
   session found a `check-c` probe that had been vacuous for weeks, a walk gate
   reading ⅓ of the tree, and a `const` assertion of mine that could only be
   true.
5. **Quarantine flakes on sight**, do not investigate first.

## Board tiers: what they mean, and what they do not

`packages/boards/board-support.toml` defines tiers as *verification depth* —
tier 1 is "`just ci` exercises it", tier 2 is "nightly only". So they are
descriptive of CI wiring, and using them to *decide* CI membership would be
circular. Audience — who actually ships this — is a separate axis and is not
recorded anywhere today.

The ordering is nonetheless evidence-backed. Runtime cells per platform:

| platform | cells | kind |
| --- | ---: | --- |
| `FreertosMps2` | 19 | cross ARM |
| `ThreadxLinux` | 18 | host |
| `NuttxArm` | 17 | cross ARM |
| `ZephyrNativeSim` | ~14 | host |
| `ThreadxRiscv64` | 13 | cross RISC-V |
| `NuttxRiscv` | 9 | cross RISC-V |
| `ZephyrQemuCortexM` | 3 runtime (+4 build-only) | cross ARM |
| `FreertosPosix` | **2** | host |

Consequences worth acting on:

- **The host port does not cover the cross port, in either direction.**
  `ZephyrNativeSim` has more workloads and more RMWs than `ZephyrQemuCortexM`,
  which runs only pubsub at runtime — yet native_sim cannot see 32-bit layout,
  linker sections, the picolibc arena, or any static-RAM ceiling. And issue 0589
  is native_sim-*only*. Overlap, not containment. Same for ThreadX
  (`ThreadxLinux` vs `ThreadxRiscv64`). NuttX has no host port at all.
- **`FreertosPosix` is a two-cell smoke**, not a verified platform. FreeRTOS is
  the inverse of Zephyr/ThreadX: its cross port is the rich one.
- **RISC-V earns one lane, not two.** 22 cells across two platforms, and it is
  the only non-ARM/non-x86 architecture — worth keeping as the witness that the
  platform layer is not accidentally ARM-shaped. `NuttxRiscv` mostly re-tests
  `NuttxArm`'s RTOS on a second arch; `ThreadxRiscv64` has more cells.
- **`QemuBaremetal` is the no-RTOS `no_std` witness** and currently is not
  delivering that: issue 0816 found all 13 bare-metal Rust leaves enable
  `alloc`. Either give it a genuinely no-alloc fixture and wire
  `check-no-alloc-image` at it, or drop it — today it costs without proving.
- **`Esp32Qemu` at tier 2 = nightly**, which matches the stated ESP-IDF policy.
  Consistent; it should not grow.

## A merged lane fix names its lane

A commit that fixes a red scheduled lane (`nightly`, `tier 1`, `tier 2`,
`host-tests`, `live-peer`) says so with a trailer:

```text
Fixes-Lane: tier 2
```

When it lands, `automation.yml`'s `lane-fix` job dispatches that lane on
`main` (phase-591 W2), and a green dispatch on `main` at the release commit
counts as release evidence. So the fix is proven within hours, not at the next
night's cron. Several names go on one line, separated by commas.

- **Names:** any name `release-lanes-green.py` LANES uses, or a lane
  workflow's file stem. `python3 scripts/ci/lane-fix-dispatch.py --list`
  prints them.
- **Unknown names:** the `lane-fix-name` check refuses one on the pull
  request, and the post-merge job fails rather than guess.
- **Quiet window:** a merge between the earliest lane cron and an hour after
  the latest (03:00-07:00 UTC) is dispatched at 07:15, so the crons keep the
  self-hosted runners.
- **Busy lanes:** a lane with any unfinished run on `main` (queued, in
  progress, pending, waiting or requested) is not dispatched. A lane's
  concurrency group keeps one pending run and a newer one cancels it, so a
  dispatch could cancel someone else's run, such as a release-evidence
  dispatch. The job's report names the run it deferred to. The lane's next
  scheduled run then covers the fix. The same holds for a manual
  `gh workflow run`: look for an unfinished run on `main` first.

## Landing: batch, do not serialize

Use GitHub's **native merge queue** (branch protection + the `merge_group`
event). It batches, tests the *speculated* trunk rather than each PR's stale
base, and ejects failures. Public repos have it at no cost; no third-party tool
is needed for this shape.

- Batch size 4 to start. Batches of 4 mean roughly a quarter as many CI runs at
  the cost of one extra bisection round.
- **Partition the queues by path** — docs / platform-port / rmw / core. A single
  queue becomes the bottleneck at high PR rates; partitioning is the documented
  fix and maps onto `paths:` filters.
- T3 stays post-submit with culprit-finding and auto-revert. At hours-long
  latency, reverting beats blocking.

This directly fixes the reported problem. Agents stop running the expensive
tiers locally, and no agent's green is invalidated by another's push, because
the queue tests the speculated trunk.

**The queue rebases; a local gate merges.** The queue applies a pull request
commit by commit, so every commit must apply to the base; a local gate that
merges the head in one step only needs the final tree to. A branch whose
intermediate commit conflicts therefore passes the gate and then sits
unmergeable in the queue (2026-12-10: two pull requests did, each after a full
gate). The queue also ejects a branch carrying a commit that is already on
the base, where a plain `git rebase` would silently drop it. Before gating a
head, run `just ci rebase-replay <head>`: `CLEAN`, or `CONFLICT <commit>
<files>` or `DUPLICATE <commit>`, in which case the gate is not run and the
owner rebases.

## Flake quarantine is a prerequisite, not a follow-up

A batch red is ambiguous between a real defect and a flake, and bisection
amplifies the cost. Quarantine means the test **still runs and still records**
but no longer blocks; it does not mean deleted.

The first entry was `action_raw_goal_ships_one_cdr_header`: a 60 s timeout
in-sweep, 3.6 s solo, 5/5 passes (issue 0854). It left the registry on
2026-10-15, once a re-measurement could not make it fail under load, so the
registry is empty today.

Two rules the registry enforces, both aimed at the same failure — a quarantine
that quietly becomes permanent:

* **Every entry expires**, and expiry is a hard gate failure. Extending a date
  is a fine decision; making it silently is not.
* **Every entry names an open issue.** The flake is a defect in something — the
  test, the harness, or the code — and the quarantine records that we chose not
  to fix it *yet*. Without an issue that choice has no owner.

`just retest-failures-solo` is what an entry must earn: it re-runs the last
run's failures with `--test-threads=1`, since the hypothesis under test is
contention. If they fail solo too, that is a defect and must not be
quarantined.

The re-run uses the red run's SCOPE as well as its failures (#6226). A lane
exports its scope (`NROS_TEST_COORDS`, `NROS_TEST_UNCLAIMED`, ...) inside its
own recipe, and a later CI step sees none of it, so an un-narrowed re-run read
an out-of-lane fixture as UNMET and called the test a DEFECT. The runner now
records the scope beside its junit as `junit.scope` (`nros_nextest_scope_record`,
from `_rewrite-skipped-junit`), and the re-run restores it. The report says
which scope it re-ran under. When none was recorded, for example from a
platform recipe that calls `cargo nextest run` itself, or the file is older
than the junit (an earlier run's), it says so and warns that a DEFECT may be a
fixture the lane never built.

**Quarantine is the normal path for a flake, and it is fast** (#5204,
dev-workflow migration 2026-12-02). Nothing here re-rolls a red: nextest has no
`retries` (the 2026-11-02 ruling, `check-nextest-no-retries`), and the red
verdict always stands. What changed is what happens next:

1. When the merge queue's `test-unit` goes red, the same job re-runs the
   failures solo (`just retest-failures-solo`). `scripts/test/flake-triage.py`
   compares the red junit (`junit-red.xml`) with the solo one and calls each
   failure FLAKE (passed solo), DEFECT (failed solo too) or NOT RE-RUN. For
   every FLAKE it drafts a `[[quarantined]]` entry. The report goes in the job
   summary and in the `flake-triage-test-unit` artifact. Locally,
   `just retest-failures-solo` writes the same report to
   `target/nextest/<profile>/flake-triage.md`.
2. **Within the hour**, whoever owns the ejected PR (or the red lane) reserves
   a GitHub issue with `gh issue create`, puts its number in the drafted entry's
   `issue = "NNNN"`, and lands the entry. The test keeps running and
   reporting, but it stops ejecting innocent batches. `check-flake-quarantine`
   refuses the placeholder, an expired entry and a closed issue.
3. The race is then fixed under that issue, and the entry is deleted. A DEFECT
   is never quarantined: it is fixed, or the PR that caused it is reverted.

**Where an entry takes effect.** An entry demotes a failure wherever a nextest
junit decides the verdict. That covers the test lanes (`test-unit`,
`test-all`, through `_rewrite-skipped-junit`), every gate's own test run
(`scripts/test/gate-nextest.sh`), and the gate lanes themselves: `check fast`,
`just check lane <lane>` and the rest, through `nextest-gates`. There the entry
names the gate as nextest does, with `binary = "nros-gates::gates"` and
`test = "fast::check::<gate>"`. The gate lanes were the last to join (#5204):
before that, #5243's `router-alive-probe` flake could not be quarantined at
all, because that runner exited with nextest's raw status. A run with
`--fail-fast` is never demoted, because a quarantined first failure would
cancel the gates after it. The weekly ros-editions interop lane (`just
ros_editions ci <distro>`) runs its four `nros-tests` runs through
`gate-nextest.sh` too, under the profiles `gate-ros-editions-<distro>-<part>`.

**Where an entry cannot take effect.** Plain `cargo test` writes no junit, so an
entry there is inert. The sites left are ones nextest cannot run, or ones
whose check is not a test result:

- doctests (`test-doc`, `cli-tests`' and the codegen recipe's `--doc` runs):
  nextest runs no doctests;
- `cargo test --no-run`: a build, with no test result to demote;
- `declared-qos-registration`: it asserts how many tests a cfg compiles in
  (`2 passed`, `5 passed`, `0 passed`), so a count is the check, not a verdict
  per test;
- `address-sanitizer`: the pinned nightly with `-Zsanitizer`, daily in
  host-tests.yml, and also count-asserting;
- `scripts/test/can-frame-socketcan.sh`: a probe of the host's SocketCAN, which
  reads its own result.

A flake in one of these cannot be quarantined; fix it, or move the test.
`check-gate-tests-nextest` holds the list: a new plain `cargo test` that runs
tests is refused unless it joins the gate's `KEPT` table with its reason.

**Walk-through: #5243, a gate flake** (2026-12-03). This was written up after
the fact. The bug was fixed before the path could take it, so it proves the
steps line up, not that the live path works. #5204 stays open until a live
flake goes through end to end.

1. *Red.* nros12's tier-1 preflight, run-matrix run 47015632961 attempt 1, job
   143944294986, at release/nros12 af5d49be0f, ran `check fast`:

   ```text
   FAIL + LEAK [  15.452s] (660/667) nros-gates::gates fast::check::router-alive-probe
         [FAIL] a process that aborts when signalled is NOT running: rc=0, want 1
   ```

   The case gave no reason: the test sent the probe's own verdict line to
   `/dev/null` (fixed in #5338).
2. *Solo.* The same gate passed alone: 3/3 on the tree where #5243 was first
   seen, and tier 1's re-run at af5d49be0f passed `check fast`. That makes it
   FLAKE, not DEFECT.
3. *Entry.* This is what it would have got, landed within the hour, under the
   issue already open for it:

   ```toml
   [[quarantined]]
   test = "fast::check::router-alive-probe"
   binary = "nros-gates::gates"
   issue = "#5243"
   added = "2026-12-03"
   expires = "2026-12-17"
   evidence = "red in run 47015632961 job 143944294986 (rc=0, want 1); passed solo 3/3 and in tier 1's re-run at af5d49be0f"
   reason = "the crash stand-in's SIGTERM trap is not installed by the 1 s deadline under load, so SIGTERM kills it the default way (143) and reads as running"
   ```

   Before #5353 this entry would have done nothing: `nextest-gates` exited
   with nextest's raw status, so the gate lane stayed red.
4. *Fix.* #5338 starts the stand-in with SIGTERM blocked, so it cannot be
   killed before its handler is in. Once that lands, the entry is deleted with
   the fix. With the handler 2 s late the fixed test answers rc=1; the old one
   answered rc=0.

`_nextest-tolerant` and the skip budget are most of the mechanism already. What
is missing is a registry and the does-not-block half.

## Agent protocol

1. **Claim** the work: `refs/claims/issue-NNNN` carrying agent id + lease, using
   the same atomic-ref trick as the `issue-new` recipe. Renew while working; the claim
   lapses if the agent dies. A shared markdown task list has the lost-update
   race that `issue-new` was written to fix — reuse the ref.
   *Does this work across machines?* Yes, and the mechanism is already proven
   in this repo. The issue-id reservation arbitrated at **origin**, not
   locally: it builds an object nobody else can produce, pushes it to the ref,
   and treats push success as ownership — because *"`git push` creating a ref
   that already exists on the remote is REJECTED"*. Two agents on two machines
   are serialised by the server. The object must be unique per attempt, or the
   CAS is unsound: an identical object pushed to an existing ref is a no-op
   success and both would believe they won.

   **What claims need that id reservation does not: expiry.** An id is
   permanent; a claim held by a crashed agent must not be. So:

   - the claim object carries `agent`, `claimed_at`, `ttl`;
   - the holder renews by pushing a new object well inside the TTL;
   - a would-be stealer reads the ref, judges it expired, and takes it with
     `git push --force-with-lease=refs/claims/<id>:<expected-oid>`. The server
     rejects if the ref moved since the read, so two agents racing to steal the
     same dead claim cannot both win.

   Two limits worth stating rather than discovering. **Clock skew** across
   machines makes TTLs approximate — keep them hour-scale, not minute-scale.
   And **claims bind only participants**: the id reservation can be enforced by
   the `pre-push` hook because a duplicate id is mechanically detectable, but
   there is no mechanical map from a diff to a claim, so a claim is advisory. It
   prevents accidental duplication between cooperating agents; it does not
   prevent a determined collision, and no ref scheme will.

   **When an agent dies holding a claim.** The ref is the least of it. Work
   through what death actually leaves:

   | leftover | who notices | what to do |
   | --- | --- | --- |
   | claim ref only | the next claimant | steal after TTL; nothing lost |
   | claim + pushed branch, no PR | nobody, unless looked for | **look for `fix/<id>` before starting fresh** — silently discarding it loses real work |
   | claim + open PR | everyone; it is visible | the PR supersedes the claim — take it over or close it |
   | partially landed work | nobody | `git log --grep=<id>` — this repo names issues in commit messages, so landed work is discoverable |
   | uncommitted worktree on an unreachable host | nobody | lost, and acceptable; only the CLAIM must not outlive it |
   | leaked processes, a stuck runner job | later jobs, as flakes | `runner-sweep.sh`; the queue has its own timeouts |

   **An open PR supersedes the claim, and that bounds how much TTL matters.**
   The claim only governs the window between "I started" and "I pushed
   something visible" — which should be short anyway (finding 3: long-lived
   branches are the real hazard). So the TTL is not "how long is the task", it
   is "how long before first push". Hours, not days.

   **Renew by liveness, not by intent.** If renewal is something the agent
   remembers to do between steps, a 40-minute fixture build looks like death. A
   supervisor process that renews while the agent's process is alive stops
   within one interval of an actual kill and never misfires on a slow step.
   This is the difference between "dead" and "quiet", and TTL alone cannot tell
   them apart.

   **Bias the TTL long and make stealing loud.** A stuck claim wastes one
   agent's time; two agents silently working the same issue wastes both and
   produces a conflict. Stealing should comment on the issue, so a human sees
   that an agent died there — otherwise the failure is invisible and recurs.

   **Release on completion**, do not wait for expiry, or every finished task
   leaves an hour of phantom occupancy.

2. **Isolate**: one git worktree per agent, always.

   **A worktree that must BUILD ZEPHYR has to copy the SDK as well as the
   workspace.** `zephyr-workspace/` is gitignored, so it exists only in the
   checkout that provisioned it. Do not symlink it: Zephyr resolves the west
   topdir from `ZEPHYR_BASE`'s REAL path, so a symlinked topdir silently builds
   against the other workspace's manifest. `cp -al` gives real directories at no
   disk cost (git never writes in place) — but copying the workspace **alone is
   not enough**: `zephyr-workspace/env.sh` hardcodes the provisioning checkout's
   `scripts/zephyr/sdk/...`, so every `CMakeCache.txt` the copy produces names a
   foreign tree and `check-zephyr-workspace-foreign-checkout` goes red. Measured:
   35 cached values across 7 of 7 build dirs. `cp -al` the SDK too, re-point
   `env.sh`, then `--retire-foreign-build-dirs` and rebuild. The SDK path is not
   a Kconfig input, so a build's `.config` is unaffected either way — which is
   exactly why this is easy to get wrong and hard to notice.

   Do **not** reach for `NROS_ALLOW_FOREIGN_BUILD_ARTIFACTS=1` instead. That
   silences the gate without making the build measure this tree, which is the
   failure mode issue 1280 is about: the gates RAN and reported on the wrong
   checkout.
3. **Verify locally: T0 + T1 only.** No agent runs `just ci`.
4. **Push a branch, open a PR, enqueue.** Never push to `main`.
5. The queue owns L3; `main` owns L4.

**The local verb has to change too, or none of this happens.** CLAUDE.md
currently instructs every agent to "run the TIER your change earns" and names
`just ci` / `ci-matrix` / `ci-full`. Agents follow that faithfully — this session
ran the full treadmill four times. If the lanes land without redefining those
verbs, agents will keep paying the old cost and the queue will re-test what they
already ran. Redefine `just ci` as **L0+L1+L2** (the honest pre-push check),
keep `just ci-full` for the pre-release sweep, and update CLAUDE.md in the same
change — not afterwards.

## Shared hotspots to remove

Parallel agents collide on shared registries. Ours:

- `docs/issues/README.md` — a hand-maintained index of files that already carry
  frontmatter. It conflicts on nearly every rebase, and its gate compares
  distinct ids against files, so it cannot see a duplicate: `main` currently
  carries **two open `#0824` rows** and reports OK. **Generate the open list**,
  the way the pool inventory and RMW matrix are generated.
- The three numbered series were already race-free for *ids* thanks to
  `issue-new` / `phase-new` (GitHub numbers issues now); it is the indexes
  that hurt.

## Gates must be able to fail

In one session this tree produced: a `check-c` expected-failure compile that
passed for two weeks because its probe file did not exist; a walk gate that
scanned three directories while stating a repo-wide rule; and a `const`
assertion of mine whose only claim was `min(a, b) <= b`. In a batched world a
vacuous gate is worse than none — it makes green cheaper *and* emptier. Every
gate ships with a self-test that proves it fails on the thing it forbids.

## Migration: what each current recipe becomes

The lanes are not new machinery so much as a re-cut of what exists. The
`today` column is the tree of 2026-08-28.

| today | becomes | change needed |
| --- | --- | --- |
| `just check fast` (43 gates) | **L0** | none |
| `just check build` (20 gates) | **L1** | narrow to affected crates |
| `just ci` (`NROS_TEST_SCOPE=linux`) | **L2** | widen scope from `native` to the four host-executable platforms; stop requiring a full fixture build |
| `just rust-rtos-link-check` | **L3** | join it with `mem-report --check` and `check-no-alloc-image` on the same cross ELFs |
| `just ci-matrix` (1-wise) | **L4** | select by board tier + change footprint instead of 1-wise |
| `just ci-matrix-nightly` (pairwise) | **L4 nightly** | unchanged in spirit |
| `just ci-full` | **L6 / pre-release** | unchanged |
| interop cells (`interop::CELLS`) | **L5** | split out of the general sweep |

New recipes the workflow files above assume, none of which exist yet:
`just ci-l1`, `just ci`, `just ci-l3`, `just ci matrix`, and the `claim` recipe.
Adding them is the real work; the YAML is thin by convention
([ci-workflow-reorg.md](ci-workflow-reorg.md)) and stays that way.

The two structural edits are: **L2 stops requiring fixtures it does not use**,
and **L3 becomes a real lane** rather than a single link check — because that is
where most embedded defect classes are cheapest to catch.

## Setting it up on GitHub

Three things to configure, all scriptable. This assumes the conventions in
[ci-conventions.md](../../book-internals/src/dev-env/ci-conventions.md) — a runner is a fresh clone with no
submodules, no ROS, no SDKs — and the thin-`just`-caller rule from
[ci-workflow-reorg.md](ci-workflow-reorg.md): workflow YAML calls recipes, it
never inlines logic.

### 1. Branch protection + merge queue

```sh
OWNER=nano-ros-project REPO=nano-ros

# Required checks are the HOSTED lanes only. L3 runs inside the queue and
# reports through the merge_group run, so it must NOT be listed here.
gh api -X PUT "repos/$OWNER/$REPO/branches/main/protection" \
  --input - <<'JSON'
{
  "required_status_checks": {
    "strict": false,
    "contexts": ["l0-source", "l1-unit", "l2-host-exec"]
  },
  "enforce_admins": false,
  "required_pull_request_reviews": null,
  "restrictions": null
}
JSON
```

Then enable the queue itself (Settings → Branches → `main` → *Require merge
queue*), or by ruleset:

| setting | value | why |
| --- | --- | --- |
| merge method | rebase | the repo requires linear history |
| maximum PRs to build | **4** | one batch ≈ a quarter of the CI runs |
| minimum PRs to merge | 1 | do not stall a quiet queue |
| wait time to meet minimum | 5 min | lets a batch actually form |
| status check timeout | > L3's p99 | a timeout is indistinguishable from a red |

`strict: false` matters. "Require branches up to date" forces every PR to rebase
before merging, which is precisely the rebase-race this design removes — the
queue tests the speculated trunk instead.

### 2. Register a runner (works behind NAT)

`scripts/ci/runner-register.sh`, in outline:

```sh
#!/usr/bin/env bash
# usage: runner-register.sh <label>[,<label>...]
set -euo pipefail
LABELS="${1:?labels required}"
OWNER=nano-ros-project REPO=nano-ros

scripts/ci/runner-doctor.sh "$LABELS"      # refuse to lie about capabilities

TOKEN="$(gh api -X POST "repos/$OWNER/$REPO/actions/runners/registration-token" \
         --jq .token)"

# The token goes through the environment: an argument is visible in `ps`.
ACTIONS_RUNNER_INPUT_TOKEN="$TOKEN" ./config.sh \
  --url "https://github.com/$OWNER/$REPO" \
  --labels "self-hosted,linux,$LABELS" \
  --ephemeral \
  --unattended \
  --replace
sudo ./svc.sh install "$RUNNER_USER" && sudo ./svc.sh start
```

Only outbound 443 is used — the runner long-polls GitHub. Nothing needs to
reach it, so NAT, DHCP and a laptop uplink are all fine. The registration token
is short-lived (about an hour) and is *not* a secret to store.

`--ephemeral` means the runner takes one job and de-registers; a supervisor
re-registers it. That is what stops one job leaving state for the next, and it
is not optional on a public repo.

### 3. Runner roles

Register each machine for what it has, not what it is — and under a name of
its own:

```sh
NROS_RUNNER_NAME=nano-ros-runner-$(hostname -s) \
  scripts/ci/runner-register.sh nros-qemu,nros-sdk-zephyr,nros-big   # builder
NROS_RUNNER_NAME=nano-ros-ros2-$(hostname -s) \
  scripts/ci/runner-register.sh nros-ros2                            # interop
```

**The runner name is REQUIRED, with no default** (`scripts/lib/runner-name.sh`;
every `runner-*` script refuses with exit 2 when `NROS_RUNNER_NAME` / `--name`
is unset). A runner's name IS its GitHub registration, and the scripts used to
fall back to one literal, `nano-ros-runner`, for every machine. On 2026-10-09
the hand-over from one workstation to newslab-118 opened with "A session for
this runner already exists", and the new runner then sat online, idle and
label-matched while three self-hosted jobs waited 17 hours. A default that is
right on the first machine is wrong on the second, silently — so each runner is
named once, on purpose. Several runners on several machines are a supported
shape: GitHub hands a job to any idle runner whose labels match, which is also
the only failover a single-runner setup does not have.

## The workflow files

Four files, replacing the current five. Each job is a thin `just` caller.

**`gate.yml`** — hosted, every PR. This is the whole pre-merge gate. (As built, its gates run as parallel `check-*` sibling jobs behind the one `CI` aggregator — phase-489 W1; the sketch below predates that.)
(Earlier drafts of this page called it pr.yml — no such file. It was then
pr-checks.yml for most of this page's life — unbackticked for the same
reason, it is a name no file carries now — and this paragraph argued for
keeping that name: renaming a workflow renames its CHECKS, and a required check
that changes name silently stops being required. phase-410 W1 renamed it to
`gate.yml` anyway — deliberately, probing first, which is how it found three
silent breaks. The hazard was real; the answer was to land the rename with the
required-set update rather than to avoid it forever.)

```yaml
name: gate
on:
  pull_request:
concurrency:
  group: pr-${{ github.event.pull_request.number }}
  cancel-in-progress: true          # supersede an agent's own re-push
jobs:
  l0-source:
    runs-on: ubuntu-22.04
    steps:
      - uses: actions/checkout@v4
      - run: just check fast         # buildless; no submodules needed

  l1-unit:
    runs-on: ubuntu-22.04
    steps:
      - uses: actions/checkout@v4
      - uses: actions/cache@v4
        with:
          path: target
          key: l1-${{ runner.os }}-${{ hashFiles('Cargo.lock', 'packages/**/*.rs') }}
      - run: just ci-l1              # affected crates only

  l2-host-exec:
    runs-on: ubuntu-22.04
    steps:
      - uses: actions/checkout@v4
        with:
          submodules: false          # init only what the lane needs
      - run: just ci              # Linux + native_sim + threadx-linux + freertos-posix
```

`l2` needs the Zephyr *sources* for native_sim but **not** the SDK — it builds
with host gcc. That is the whole reason this lane fits on a hosted runner.

**`queue.yml`** — self-hosted, merge queue only.

```yaml
name: queue
on:
  merge_group:
jobs:
  l3-cross-build:
    runs-on: [self-hosted, linux, nros-sdk-zephyr]
    steps:
      - uses: actions/checkout@v4
      - run: just ci-l3              # cross build + link + mem-report + no-alloc
      - if: always()
        uses: actions/upload-artifact@v4
        with: { name: l3-logs, path: tmp/ci-*.log }
```

The upload is not decoration: a NAT'd runner cannot be reached, so its logs must
leave with the run or the failure is undiagnosable.

**`post-submit.yml`** — self-hosted, after landing.

```yaml
name: post-submit
on:
  push:
    branches: [main]
jobs:
  l4-cross-run:
    runs-on: [self-hosted, linux, nros-qemu]
    steps:
      - uses: actions/checkout@v4
      - run: just ci matrix        # tier-1 boards only
```

**`nightly.yml`** — the full L4 matrix plus L5 interop, on schedule. L5 stays
here and nowhere else, because it is the flakiest lane and must never gate a
batch.

## What a contributor or agent actually does

```sh
# 1. Claim the work — atomic, race-free, and it expires if the agent dies.
/claim nros <N>          # a comment on issue #NNNN (RFC-0149 D3)

# 2. Isolate.
git worktree add ../nros-0827 -b fix/0827

# 3. Work, then verify locally. `just ci` is now L0+L1+L2 — minutes, no fixtures,
#    no cross toolchain. This is the ONLY verification an agent runs.
just ci

# 4. Push a branch and open a PR. Never push to main.
git push -u origin fix/0827
gh pr create --fill

# 5. Enqueue and walk away.
gh pr merge --auto --rebase
```

From there nothing is the author's problem:

| stage | who | on failure |
| --- | --- | --- |
| PR lanes L0–L2 | hosted runners | author fixes; queue never sees it |
| merge queue L3 | self-hosted | queue ejects the PR, re-forms the batch, notifies the author |
| landed | — | — |
| post-submit L4 | self-hosted | culprit-find, auto-revert, issue filed against the author |

**What changes for an agent, concretely:** it no longer runs `just ci-matrix` or
`ci-full`, no longer rebuilds fixtures before pushing, and no longer rebases to
chase a moving `main`. It claims, works, runs one fast verb, and enqueues. The
expensive tiers become someone else's asynchronous problem, which is the point —
today ten agents each pay for them serially.

**What still requires judgement:** a red in L4 post-submit lands on `main` and
gets auto-reverted. Agents must treat an auto-revert as a first-class signal —
reclaim the issue, reproduce locally against the reverted commit — rather than
re-pushing the same change.

## Sizing: a one-line fix and a phase wave are not the same change

Agent output ranges from a typo in an issue file to a multi-wave phase touching
twenty files across three crates. Routing them identically is what makes ten
agents starve each other — most of a day's output is docs and small fixes, and
none of it should queue behind a Cyclone build.

| class | looks like | claim | lanes | queue |
| --- | --- | --- | --- | --- |
| **express** | docs, comments, an index row, a typo — footprint ∅ | none | L0 | own partition, batch 16, lands in minutes |
| **minor fix** | one issue, one or two crates | `refs/claims/issue-NNNN` | L0–L2 | normal partition, batch 4 |
| **phase wave** | many files, may touch `packages/core`, may add fixtures | `refs/claims/phase-NNN-WN` | L0–L3 | own batch; full-footprint changes serialise |

Three consequences worth stating.

**Express is the pressure valve.** A docs-only change has an empty coordinate
footprint, so it needs L0 and nothing else. Path filters already give this
almost free (`gate.yml` has a `changes` job today). Without it, ten
doc-filing agents contend for the same expensive lane they never needed.

**A phase wave lands as several PRs, not one.** Today's phase-392 W3 went out as
four commits — the bound helper, the routing fix, the macro, the doc — each
independently green. That is the shape to encourage: a wave is a *sequence of
landable increments*, and each one that lands is one that can no longer be
invalidated by someone else's push. The alternative, a single 20-file PR, is
maximally exposed to every conflict and every flake in one shot.

**Stacked waves are where GitHub's queue is weakest.** W3b depends on W3a; the
native merge queue has no notion of a stack, so the options are: land W3a first
and let W3b rebase (simplest, costs one queue cycle of latency), or keep the
dependency inside one PR. Prefer the former, and note that this is exactly
finding 1 below — the claim tool should know the wave order so an agent is not
asked to discover it by compile error.

**Review scales with class, not with CI.** An express change needs no human
eye; a phase wave that changes an ABI or a public API does, because the failure
mode of agent work is confident-and-wrong rather than broken, and no amount of
green catches that. Three retractions in this session — a wrong root cause in
#0844, an over-broad staleness rule, a `const` assertion that could only be true
— all passed every gate they were subject to.

## Contributors outside the team

Everything above assumes an agent or maintainer with push access. An outside
contributor works from a fork, and three things change.

### The contribution flow, end to end

Six stages. Humans and agents follow the same one; the differences are called
out where they exist.

| stage | contributor does | project provides |
| --- | --- | --- |
| **0 find** | pick an issue labelled `help wanted` / `good first issue`; comment to claim | labels already exist; a maintainer assigns |
| **1 set up** | `git clone`, `source ./activate.sh`, `just doctor` | `doctor` reports which lanes this host can run |
| **2 work** | one issue per PR; follow `AGENTS.md` | `AGENTS.md` is the machine-readable contract |
| **3 verify** | `just ci` — this is the WHOLE obligation | L0–L2 must run on a fresh clone, no SDK |
| **4 submit** | fork, PR, fill the template, sign off | template asks what ran and what could not |
| **5 review** | respond | maintainer reads the diff, approves CI, enqueues |
| **6 land** | — | queue runs L3; failures are triaged by a maintainer |

**Stage 0 — claiming without push access.** The `claim` recipe writes to
`refs/claims/…` and needs write access, so outsiders claim by commenting and a
maintainer assigns the issue. That makes issue assignment the visible half of
the claim system, and it is why an agent with push access must check **both**
before starting.

**Stage 1 — `just doctor` should answer "what can I run?"** Today it reports
install status per tier. For an outside contributor the useful output is one
line: *you can run L0–L2; L3–L4 need an SDK you do not have and the CI will run
them for you.* Without that, a contributor either over-provisions or assumes
their green means more than it does.

**Stage 3 — state the ceiling, so nobody fakes it.** The verification contract
is exactly `just ci`. A contributor cannot run the cross lanes and **must not
claim to have**. This matters more for agents than humans: an agent asked to
"make sure it works on Zephyr" will otherwise report success from a lane that
never built for Zephyr. The PR template should ask what was run as a question
with a wrong answer, not as a checkbox.

**Stage 4 — the PR template asks three things.**

1. Which lanes did you run, and what was the result?
2. What could you not verify, and why?
3. Was this authored with AI assistance?

The third is not a filter. This project is itself largely agent-built, so the
answer changes nothing about the bar — but it changes *review emphasis*, because
the failure mode of agent work is confident-and-wrong rather than broken, and
reviewers should read the reasoning rather than only the diff.

A DCO sign-off (`git commit -s`) is the lightweight provenance mechanism; it
does not require a CLA process to administer.

**Stage 5 — what the maintainer actually checks.** Beyond correctness: does the
diff touch `build.rs`, `justfile`, `.github/`, or any script the CI executes? A
fork PR that edits the build is the one shape that can attack a self-hosted
runner once enqueued.

### Rules that exist because contributors may be agents

- **One open PR until the first lands.** An agent can generate PRs faster than
  humans can review, and an unreviewed backlog is worse than no contribution.
- **Incidental fixes go in their own PR.** Two agents in this project
  independently fixed the same red while doing unrelated work. If a contributor
  hits a broken gate, that fix is a separate one-line PR — it lands in a batch
  cycle and everyone else rebases onto it instead of re-solving it.
- **Do not re-push a reverted change.** If post-submit reverts your commit,
  reclaim and reproduce; a re-push without a new diagnosis will be reverted
  again.
- **Report tiers honestly.** "`just ci` passed" is a complete and respectable
  answer. "CI passed" is not, when four of six lanes were never run.

### The trust boundary is ENQUEUEING, not merging

A fork PR runs on hosted runners with a read-only token and no secrets. That is
safe, and it stays safe only while the triggers stay `pull_request` — **never
`pull_request_target`**, which runs the fork's code with the base repo's token
and secrets. No workflow here uses it today; that is a property to keep, not a
coincidence.

The moment untrusted code reaches your hardware is when a maintainer enqueues
the PR, because `merge_group` jobs run on self-hosted runners. So:

> **Clicking "merge when ready" on a fork PR is the trust decision.** It is not
> a scheduling convenience. Read the diff first — including its build scripts,
> `build.rs`, and any `justfile` or workflow change.

Enable *Require approval for all outside collaborators* so a first PR cannot
even reach hosted CI without a maintainer's click, and keep the runner
unprivileged and ephemeral so a mistake is survivable rather than fatal.

### They can only run L0–L2, so those lanes must stand alone

An outside contributor has a fresh clone: no Zephyr SDK, no ROS, no QEMU, no
warm sccache. The lane split happens to be exactly right for them — L0 needs a
shell, L1 needs cargo, and L2 needs a host compiler. **The same property that
lets L2 run on a free hosted runner is what lets a contributor run it on a
laptop.**

That is a requirement to hold, not an observation. `just probe bootstrap`
already runs the book's setup flow in a clean container (issue 0204), and `just
doctor` reports install status; both should cover the L0–L2 path specifically,
so "can a stranger verify their own change?" has a mechanical answer.

[`CONTRIBUTING.md`](../../CONTRIBUTING.md) now carries this (W9). Note it says
`just ci-l1`, **not** `just ci`: W2's redefinition of `just ci` did not land, so
`just ci` still calls `check-tier-preconditions` and still demands a
`lane=linux` fixture build. Pointing an outside contributor at it would hand
them the treadmill this design exists to remove. And the contract is L0–L1, not
L0–L2 — `ci-l2` does not exist, which is consistent with W10's correction that
L2 is unaffordable pre-merge until the cache lands, but not with the stage table
above.

### Claims do not work for them

The `claim` recipe writes `refs/claims/…` to origin, which needs push access. An
outside contributor cannot claim, so for them the coordination mechanism is
GitHub issue assignment — and an agent must therefore check **both** the claim
refs and the issue's assignee before starting, or it will duplicate an outsider's
in-flight work. The ref is the fast path, not the only one.

### They cannot debug a queue failure

If L3 or L4 fails on a fork PR, the contributor has no SDK, no runner access and
no way to reproduce. That makes two things load-bearing rather than nice:
`queue.yml` uploading its logs unconditionally, and a maintainer owning triage
for fork PRs. Handing someone a red they cannot reproduce, on hardware they
cannot see, is how outside contribution stops.

## How it behaves under concurrency

A tabletop run of the design against eight scenarios, drawn from what actually
happened in one session rather than invented. It holds in three and breaks in
five. Findings 2, 3 and 8 are grounded in observed events; 6 and 7 are reasoned
from the mechanism and have not been seen.

### Where it holds

**Disjoint topics.** Two agents on #0810 and #0814. Both claim, both run L0–L2
locally in minutes, both enqueue, **one** L3 run covers both. That is the
batching payoff.

**Semantic conflict — the case that justifies the whole design.** Agent A
changes `alloc_payload_block`'s routing; Agent B adds a caller in another file.
Textually disjoint, so per-PR CI passes both and `main` breaks. The queue
compiles them *together* and catches it. Testing each PR against its own base
cannot.

**A flake inside a batch** — survivable, but only because quarantine lands
first. Without it, one `action_raw_goal` timeout ejects and re-tests four
innocent PRs.

### Where it breaks

**1. Claims carry no dependency edges.** Agent A claims phase-392 W3a, Agent B
claims W3b. Both succeed — different refs — but W3b's macro needs W3a's
`max_serialized_bound`, and B branching from `main` finds it absent. B holds a
valid claim on blocked work. Doing W3a→W3b sequentially in one session hides
this completely.

*Fix:* the `claim` recipe refuses a wave whose predecessor is claimed-and-unlanded, or
wave order becomes machine-readable in the phase doc.

**2. Claims cover PLANNED work; most collisions are INCIDENTAL.** Two agents
independently wrote the same two missing `check-c` test TUs, and separately both
added the same `#0824` index row. Neither was anyone's assigned issue — both
were reds encountered while doing something else, so no claim would ever have
been taken.

*Fix:* an incidental fix goes out as its own tiny PR, enqueued immediately, so
the second agent rebases onto it instead of rewriting it. Agents check for an
open PR touching the file before fixing a red they stumbled into.

**3. Auto-revert versus long-lived branches.** L4 goes red at commit `X`;
auto-revert lands `X'`. Agent C branched from `X` hours earlier, so C's branch
still *contains* the reverted change. When C enqueues it silently re-introduces
it — and if the defect was an L4 runtime failure, L3 cannot see it and it
re-lands.

*Fix:* short-lived branches are load-bearing here, not a style preference. The
queue should also reject a diff that re-introduces reverted content.

**4. One expensive PR sets the batch's cost.** A `packages/core` change has
footprint = everything; batched with seven cheap PRs, all eight wait for a full
cross build.

*Fix:* batch by **footprint similarity**, not arrival order, and route
full-footprint changes to a serial lane.

**5. The shared index breaks batching outright — not just one PR.** Three agents
file issues concurrently. Ids were race-free thanks to `issue-new`, but all three
edit `docs/issues/README.md`. A merge queue needs the batch to merge cleanly, so
a textual conflict there means **the batch cannot form at all**. With ten
doc-heavy agents this is the common case, not the corner case.

This is what upgrades "generate the issue index" from a cleanup to a
**prerequisite**: batching does not function while a shared registry is
hand-edited.

## Telemetry, and when to abandon this

Every knob here — batch size, which lane a test belongs in, whether a runner is
saturated — needs data that is not currently recorded. Emit per-lane wall-clock
and per-test duration as a build artifact from the start; tuning batch size by
guesswork is how a merge queue becomes the new bottleneck.

Explicit exit criteria, so this is falsifiable rather than a one-way door:

- If median time-to-land does not fall below the current local-verification
  time, the queue is not paying for itself — go back to direct pushes.
- If batch reds are more often flakes than defects, quarantine is failing;
  stop batching until it is fixed, because bisection multiplies that cost.
- If the self-hosted runner becomes a single point of failure for landing
  anything, move L3 back to hosted and accept a narrower L3.

## Open questions

1. **What fraction of the 1541 L2 tests actually need a fixture?** If most do
   not, L1/L2 is a large cheap win available before any runner work. Half an
   hour to measure; it decides the sequencing.
2. Wall-clock split of a current PR run: provisioning vs building vs testing.
   If provisioning dominates — which the 9.2 GB SDK against a 10 GB cache cap
   suggests — one self-hosted runner recovers most of the hours by itself.
3. How many runners, and which takes the `nros-ros2` interop role? L5 is the
   flakiest lane and wants to be isolated from the queue.
4. Is `scripts/zephyr/sdk/` the right home for a 9.2 GB SDK at all? It sits
   inside a directory that scripts recursively scan; that already cost 37
   minutes once (issue 0844). `build/` or `~/.nros/sdk/` — where the other SDKs
   already live — would be the consistent choice.
5. Does `NuttxRiscv` earn its 9 cells alongside `ThreadxRiscv64`'s 13, or is one
   RISC-V witness enough?
6. Does `QemuBaremetal` get a genuinely no-alloc fixture (closing 0816's
   remaining half), or does it get dropped? Today it proves neither.
7. **187 `check-*` recipes exist; 63 are wired into `just check`.** Some of the
   remainder are sub-recipes of those, but not all. Which are reachable from no
   lane at all? An unwired gate is indistinguishable from a deleted one, and
   this tree has already shipped gates that could not fail.

## Sequencing

The ordered migration, with the work broken out per wave, is
**[phase 395](../roadmap/archived/phase-395-dev-workflow-migration.md)** (archived 2026-10-24). Summary of the
order and why each step comes where it does:

Ordered so each step pays for the next.

0. **Generate `docs/issues/README.md`'s open list from frontmatter.** Moved to
   the front by the concurrency run above: a hand-edited shared registry stops
   batches from forming at all, so nothing downstream works without it.
1. **Widen L2 to the host-executable platforms and stop requiring fixtures for
   it.** No new infrastructure; it is the largest coverage gain available today,
   and it runs on hosted runners.
2. **Wire L3**: `rust-rtos-link-check` + `mem-report --check` +
   `check-no-alloc-image` over cross ELFs. Converts phase-392 into a gate and
   catches most embedded classes without QEMU.
3. **Path-filter the workflows** so docs-only and source-only changes skip
   everything heavier than L0/L1.
4. **Register one self-hosted runner**, isolated, `merge_group` + `push` only.
   Unlocks L3/L4 at reasonable cost.
5. **Turn on the GitHub merge queue**, batch size 4, partitioned by path.
6. **Flake quarantine** — before trusting any batch red.
7. **Content-addressed fixture cache** on the runner's persistent disk.
8. **Claim refs** for agents — with predecessor checking, per finding 1, and
   paired with the incidental-fix rule from finding 2.

Steps 1–3 need no runner, no queue, and no new services. They are worth doing
even if nothing else here is adopted.
