# Phase 551 — The starter image

**Status (2026-11-18). IN PROGRESS: W0–W7 are done; W8 (arm64, on a
self-hosted runner per the user's 2026-11-18 ruling) is in progress.** The first release to publish the image is `0.6.0-nros9`
(W4); `0.6.0-nros10` published `starter` and, on dispatch, `starter-zephyr`
(W3), and a second publish of `0.6.0-nros10` was refused (W4). Work for
[RFC-0127](../design/0127-starter-image.md): option B (D1's structure, D4,
D5's recipe) ruled 2026-11-11, and every remaining question on 2026-11-12
("Take your advice on RFC-0127"), each recommendation taken. W0, W1, W2 and W7
are done. The first push to `ghcr.io/newslabntu/nano-ros-starter` and the
first tag go through the release flow (W4), never by hand from a session.
Supersedes [phase-523](phase-523-education-labs-adoption-probes.md) W2 (the
instructor image and the semester pin): the instructor image is now one
audience of a general starter image. Each item names the RFC-0127 question
that gates it ("Gate:"); an item gated on an unruled question does not start.
Each item is claimed with a `/claim` comment on its work-item issue before it starts.

---

## Why

Phase-523 W2 asked for an instructor image so a lab seat installs by a pull.
The user widened it to newcomers, people who want a working setup, educators
and customers, with one base and only one or a few images. The tree has three
image sources and none for a user (RFC-0127 Problem): a generated runner
image that deliberately bakes no store, and two hand-written CI images.

## Work items

### W0 — Rule RFC-0127

- **Status:** DONE (2026-11-12, 4e37b1e744)

Status: DONE (2026-11-12). Option B ruled 2026-11-11, the rest 2026-11-12;
RFC-0127 rewritten from shape to decisions with a ruling recorded per
question, D7's budget derived from Q9's link, and the PROVISIONAL marks
dropped from the generator.

Gate: none.

Acceptance: RFC-0127 status `Stable`, or a ruling recorded per question.

### W1 — The generator becomes a shared library

- **Status:** DONE (2026-11-11, 349dd028da)

Status: DONE (349dd028da). `scripts/ci/lib/image-context.sh`; the runner's
context is held by `check-runner-context-golden`.

Gate: none (Q7 ruled by B). Split `scripts/ci/runner-container.sh` into a library that writes
one multi-stage Dockerfile from `nros-sdk-index.toml` (targets `host`,
`starter`, `starter-zephyr`) and the runner's own front end, which keeps its
`--check` / `--build` / `--run` and its no-baked-store rule.

Acceptance: the runner's build context (its Dockerfile, `entrypoint.sh` and
every copied file) is byte-identical to what `runner-container.sh` generates
today, held by a gate that diffs it against a committed golden; the
`--build/--run/--attach/--sweep` flags, the volume list, the user and
capabilities and the layer order are unchanged; `runner-doctor.sh` passes in
the image.

### W2 — The `starter` target

- **Status:** DONE (2026-11-11, 12c719a81d)

Status: built and accepted LOCALLY (2026-11-11) against release `0.6.0-nros8`,
with `scripts/ci/starter-image.sh`: 1.22 GB compressed (budget 2 GB), 4.3 GB
raw. The image's last step rebuilds the Linux Rust and FreeRTOS C first
projects with networking removed, so a finished build has shown the offline
claim. Under `--network none` the FreeRTOS talker publishes in QEMU with a
router started by hand. On that release `nros run`'s automatic router starts
nothing for it; on main the run plan carries the link, so this waits only on
the next release.

Gate: none (B; contents Q2, Q3 and Q8, ruled 2026-11-12). `host` plus the release `nros` through `scripts/install.sh`,
a baked `nros setup` for the Linux host, `mps2-an385-baremetal` and
`mps2-an385-freertos` with zenoh, a minimal Rust (host std plus
`thumbv7m-none-eabi`), and the template crates fetched at build time.
`NROS_HOME` and `/work` fixed (RFC-0127 D5 guarantee 3).

Acceptance: in the image with networking off (`--network none`), the book's
first project (`nros new` then build) and the Tutorial's FreeRTOS C talker
build and run under QEMU; the image's compressed size is printed and under
the D7 budget.

Found on the way: [issue 2444](../issues/archived/2444-build-offline-flag-misses-metadata-probe.md)
— offline, the first project built only with `NROS_OFFLINE=1`; `nros build
--offline` resolved crates.io in the metadata probe. Fixed: the flag is
`$NROS_OFFLINE` for the whole process (reaches a seat at the next release).
[Issue 2445](../issues/archived/2445-installed-release-tree-written-by-builds.md)
— builds wrote ~4.3 GB of probe caches into the installed release tree, and a
read-only install failed to build; resolved after `0.6.0-nros8`, so the starter
still removes the caches by hand until it is built from a release with the fix.

### W3 — The `starter-zephyr` target

- **Status:** DONE (2026-11-15, on 0.6.0-nros10; 714e09668a)

Gate: Q4, ruled 2026-11-12: on dispatch. `starter` plus the Zephyr SDK and the allowlisted workspace.

Acceptance: built on dispatch; a Zephyr native_sim talker builds offline in
it; compressed size printed and under 5 GB.

Status: written (2026-11-12). The stage's Zephyr steps are the `probe=`
blocks 30/32/34/36 of `book/src/starters/zephyr-native-sim.md`, extracted
when the context is written (`_nros_starter_zephyr_steps`, each rewrite
exact-once), so the image cannot drift from the page. It warms the native_sim
talker per language, then rebuilds it with `--network=none`. Measured on
`0.6.0-nros8` with `NROS_STARTER_ZEPHYR_PROJECTS=zephyr:c`: 13.11 GB raw,
4.01 GB compressed, the C talker built offline and `nros run` matched
`Hello World: 1`. The Rust talker needs the next release (issue 2314's fix,
#2314, is not in `nros8`).

**Done (2026-11-15)** on the published `0.6.0-nros10`, dispatch run
43687747571 (`target=starter-zephyr`): built, and the native_sim talker built
with `--network=none` and `NROS_OFFLINE=1` for both default languages (C and
Rust; the Rust one is the first since issue 2314's fix). 15.88 GB raw,
**4.87 GB compressed** (gzip -6) against the 5.00 GB budget, pushed as
`ghcr.io/newslabntu/nano-ros-starter:0.6.0-nros10-zephyr`, digest
`sha256:6fc6faa7f2c3d1b15f8ed631bec7db137bde30114f70fdc1ca73b333baab31c5`.
Two things this leaves: the headroom is 2.6 %, so the next thing the Zephyr
stage adds is likely to cross the budget; and the image warms C and Rust,
while the page's `probe=` blocks also document a C++ talker, which a seat
would build online (issue
[2605](../issues/archived/2605-starter-zephyr-warms-no-cpp-talker.md)).
Measured with C++ warmed too: 15.89 GB raw, 4.87 GB compressed, so it fits,
and it is in the default project list from the next release.

### W4 — Release job and tags

- **Status:** DONE (2026-11-15, on 0.6.0-nros10; 351064e00b)

Gate: Q1, Q5, ruled 2026-11-12 (`ghcr.io/newslabntu/nano-ros-starter`,
public, every release). An image job in `release-nros.yml` after the asset; immutable
`<ver>` and `<ver>-zephyr`, a moving `latest`, and a retag recipe for a
semester or LTS tag.

Acceptance: a dispatch release publishes `<ver>`; a second publish of the
same `<ver>` is refused (immutability, RFC-0127 D5 guarantee 1); `latest`
does not move until W5 passes.

Status: written (2026-11-12), first run at the next release.
`.github/workflows/starter-image.yml`, called by `release-nros.yml` after a
published release, builds `starter` from the release's own tag and pushes
the immutable `<ver>`; `starter-zephyr` (`<ver>-zephyr`) and a semester
retag are dispatch-only. An existing version tag refuses the build before it
starts and again before the push; a retag named `latest` or shaped like a
version is refused. Nothing in it moves `latest`. GHCR creates the package
private, so an org admin sets it public once after the first push (Q1).

First run (2026-11-15): release `0.6.0-nros9` (tag `nros-0.6.0-nros9` at
dff3242405) published `ghcr.io/newslabntu/nano-ros-starter:0.6.0-nros9`,
digest `sha256:56d9244778ab171107b0e2a8d6ce73e19eaa8a1095e839437f3676e9568672d8`,
and the package was set public by hand. `latest` did not move.

**Done (2026-11-15).** `0.6.0-nros10` published `starter` through the
release flow (digest `sha256:e0315bf8dd8e63c919cc554a419fb8cdccd082dd67f43dde13e5eaec091b402d`).
A second publish of it, dispatch run 43687664815 (`target=starter`,
`version=0.6.0-nros10`), stopped at "Refuse an existing version tag"
(`... already exists, and version tags are immutable`); the build and the
push were skipped, and the tag's digest is unchanged.

**`0.6.0-nros11` (2026-11-16).** The release published, and its `starter`
image failed before any build: the context writer read the Zephyr starter's
step 34 as one block, and #3989 had split it into three. Issue
[2635](../issues/archived/2635-starter-image-context-unchecked-before-publish.md):
the writer now joins a step's blocks the probe's way, `just check
starter-image-context` writes the context on every PR, the release dry run
writes it before publishing, and `starter-image.yml` takes
`scripts_from_main` to build a released tag with main's writer. Both
`0.6.0-nros11` images were rebuilt that way, and the daily `image` probe
moved `latest` to `0.6.0-nros11` on 2026-11-21. Issue 2635 is resolved.

### W5 — The `image` probe track gates `latest`

- **Status:** DONE (2026-11-12, 6feec1f998)

Gate: Q9, ruled 2026-11-12 (100 Mbit/s shared by 30 seats; the size is the
gate and the room's pull time is printed, RFC-0127 D7). A new probe track: a timed pull of the released tag on the probe
runner (with a throttled link once Q9 sets its speed), then the first project
built and run offline. Over the time or size budget is red.

Acceptance: the track is `probe=`-tagged, runs in `host-tests.yml` (was `probe.yml`), prints the
pull time and the compressed size, and `latest` moves only on its green.

Status: written (2026-11-12), first run at the next release.
`just probe image <ref> [pull=1]` (`scripts/probe/verify-starter-image.sh`):
the compressed size against the budget (the registry's layer sizes with
`pull=1`) with the room's pull time for Q9's link printed beside it, the
book page's `probe=20` block run with `--network none` against its
`probe-expect` block, and the course recipe (the page's devcontainer.json
names the digest; `nros doctor` names the image). host-tests.yml's `image-track`
job runs it on the newest release whose image exists and only then moves
`latest` (`scripts/ci/starter-latest.sh`). Measured locally on a starter
built from `0.6.0-nros8`: 1.22 GB, about 49 min for a room, the newcomer
steps green offline; the doctor check is red there, because that release's
`nros` predates the `container` line.

**Done (2026-11-15)** on the published `0.6.0-nros9`, through
`scripts/ci/starter-latest.sh --dry-run`, the script the daily run calls:
pullable with no credentials, 1.66 GB compressed against the 2.00 GB budget,
about 67 min for a room of 30 seats on 100 Mbit/s, every `probe=` block of the
page green (`probe=20` with no network), the devcontainer.json digest and the
`nros doctor` `container` line both name the image, and the run said it would
move `latest` from unset to `0.6.0-nros9`. The real move belongs to the
daily `host-tests.yml` run.

### W6 — Audience recipes

- **Status:** DONE (2026-11-12, 6feec1f998)

Gate: Q3, ruled 2026-11-12. Documented in the book:

- newcomer: `docker run` then `nros new`;
- course: a `devcontainer.json` that names the image by digest (the tree has
  none today), with what to do when a seat disagrees (phase-523 W2's semester
  pin);
- air-gapped: `docker save` / `docker load`, and a `nros doctor` line that
  reports the running container's image digest (new: doctor reports only
  firmware image digests today).

Acceptance: each recipe is a probe-tagged book block that a probe runs.

Status: written (2026-11-12). `book/src/start/starter-image.md` ("Use the
starter image", after Install): newcomer, course (devcontainer.json by
digest, pull before the session), no network (`docker save`/`load`), and the
derived image with the four guarantees. `nros doctor` gains a `container`
line from `NROS_STARTER_IMAGE`, which the image bakes. The image also bakes
`CARGO_NET_OFFLINE=true`, so the newcomer steps build with no network and no
flag (issue 2444's gap does not reach a seat); a project adding a crate runs
with `-e CARGO_NET_OFFLINE=false`. Probed: the newcomer block (W5's seat),
the course recipe, and the no-network recipe (`probe=50`/`52`, `save` and
`load`, run on the host by W5's probe); the derived-image recipe is W7's.
**Done (2026-11-15):** all of them green on the published `0.6.0-nros9` (W5's
run).

### W7 — The customer `FROM` recipe

- **Status:** DONE (2026-11-11, e72ef4971d)

Status: the recipe is `docker/starter-recipe/Dockerfile`, which adds a board
and a ROS 2 package (`nav_msgs`, which the starter does not ship; the probe
refuses a package the starter already has, since installing it proves
nothing). The recipe lives outside `ci/docker/`, because it is a customer
image, not a CI image under the shared apt closure. Its probe is `just probe starter-recipe`
(`scripts/probe/verify-starter-recipe.sh`), run locally FROM a locally built
starter. Guarantee 2 is checked with a REAL offline `nros setup` per board, not
with `--dry-run`: a dry run on releases up to `0.6.0-nros8` calls present
sources absent ([issue 2447](../issues/archived/2447-setup-dry-run-reports-present-sources-as-planned.md)).
The boards come from the image's own labels. The four guarantees are written
in the recipe's header. Their book page is W6's, and names the image Q1 ruled
(`ghcr.io/newslabntu/nano-ros-starter`); its one-command run needs the first
release that publishes it.

Gate: none beyond W2 (the recipe is ruled by B). Until the first release
publishes the image, the recipe and its probe build `FROM` a locally built tag. A documented `FROM <starter>:<ver>` recipe adding a
board and a package, and the four guarantees of RFC-0127 D5 written where a
customer reads them.

Acceptance: a probe builds the recipe against each release; guarantee 2 is
checked by comparing the image's baked store against `nros setup --dry-run`
of the same release.

**Done (2026-11-15).** `starter-latest.sh` now builds the recipe `FROM` the
release it is about to promote, after the image probe and before `latest`
moves, so the recipe is probed every release and a red recipe holds `latest`
back. On `0.6.0-nros9`: guarantee 2 present offline for linux,
mps2-an385-baremetal, mps2-an385-freertos and mps3-an536-freertos;
guarantee 3 holds; `nav_msgs` installs and the first project builds offline
on top of it.

### W8 — arm64

- **Status:** OPEN (in progress 2026-11-18). Ruled by the user on 2026-11-18,
  relayed by the nros 241 manager: releases publish `linux/arm64` starter
  images, built and tested on a SELF-HOSTED arm64 runner (not GitHub's hosted
  `ubuntu-24.04-arm`). The user provides and registers that runner; no session
  sets it up.
  - **Runner contract.** Labels `self-hosted, Linux, ARM64, nros-arm64`, and no
    X64 role. Ubuntu 22.04 aarch64 (the asset's glibc floor). Docker Engine
    with buildx, usable without sudo. Preinstalled: git, curl, zstd, tar, a C
    toolchain, make, pkg-config, python3 with tomli, rustup. At least 150 GB
    free, 16 GB RAM and 8 cores. Dedicated to `nros-arm64` jobs.
  - **Inert until registered.** Every arm64 job exists only when the repository
    variable `NROS_ARM64_RUNNER_READY` is `'true'`, which the operator sets
    after registering. Until then nothing queues on a runner that does not
    exist, and a release runs exactly as it did before.
  - **Stage 1, the asset.** `release-nros.yml`'s `build` is a matrix over
    `arch`: `x86_64` always, and `arm64` as a dynamic `include` behind the
    variable. On arm64, a no-sudo prerequisite check replaces the hosted
    `apt-get` step. Assets are `nros-linux-<arch>`, the key `install.sh`
    already maps `uname -m` to. `Publish the release` moved into its own
    `publish` job that needs every `build` row, so a release carries each
    asset or none, and the starter images wait for it.
    `check release-rehearsal` follows the step to `publish` and asks the
    island rule transitively. The installed-track probe's extractor takes the
    one pinned Ubuntu base a matrix `runs-on` names.
  - **Stage 2, the image (after the runner is close to Online).**
    `starter-image.yml` runs per arch: build, the `image` probe track and W5's
    probe on that arch's runner. Each arch is pushed BY DIGEST, and a merge
    job makes `<ver>` a manifest list (amd64, plus arm64 when ready). No new
    user-visible tag, so RFC-0127's tag set and D7 (`latest` moves only
    through the probe track) are unchanged.
  - **Acceptance waits on the first green run on the real runner**: a
    `rehearse=true` dry run with the variable set, then a release that
    publishes both.

Gate: Q6, ruled 2026-11-12 (amd64 first, arm64 next), and the runner decision `release-nros.yml` already waits on. One
matrix row for the asset and one platform for the image.

Acceptance: `starter` published for `linux/arm64`; W5 runs on an arm64
runner.

## Acceptance (phase)

A seat with only a container engine pulls one released tag and, offline,
builds and runs the book's first project and the current labs; the pull fits
the budget Q9 sets; a customer image built `FROM` it is probed every release.
That includes "pulls": GHCR creates the package private on its first push,
so the first release needs an org admin to set it public, and `latest` does
not move to an image an anonymous pull is refused
([issue 2459](../issues/archived/2459-ghcr-starter-package-private-after-first-push.md)).
