# nano-ros gates: workflows
#
# CI workflows, provisioning, the SDK index, and the runner fleet.
#
# One of the topic files `just/check.just` imports. The names stay FLAT -- a
# gate is still `just check <name>` -- because `import` merges definitions
# rather than namespacing them, and ~350 references across docs, scripts and
# workflows spell them that way.
#
# Adding a gate here does not touch any other file, which is the point: for
# most of this repo's life every new gate appended to ONE file, and
# `just/check.just` became the worst conflict surface in the tree at 48 of
# 300 commits.

# issue 0372 — `activate.sh` / `activate.fish` are SOURCED, so anything that
# aborts them mid-file silently drops every export below the failure. Two
# unmatched SDK-store globs did exactly that under zsh (fatal `nomatch`), on
# empty stores AND on the versioned layout `nros setup` writes, while no lane
# sourced either file under a non-bash shell. This gate sources both in every
# available shell against both store shapes and asserts they reach their last
# line. zsh/fish absent = loud skip, never a silent pass.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0372")]
[metadata("guideline", "GL-0064")]
activate-shells:
    @bash scripts/check-activate-shells.sh

# phase-569 W4b (RFC-0133 D7) — `<Tab>` completes `nros` names through the
# real zsh and fish glue: board keys and RMW names, each shell sourcing what
# `COMPLETE=<shell> nros` prints. bash is `nros-cli`'s `completion_glue` test.
# A lane without zsh or fish does not claim them, so this runs where both are
# installed (the CI image's shared apt list carries them).
[private]
[group('needs:cli')]
[group('needs:zsh')]
[group('needs:fish')]
[metadata("topic", "ci-tooling")]
completion-glue:
    @bash scripts/check/check-completion-glue.sh

# zenoh-pico's `config.h` is BOTH a cmake-generated artifact (configure_file
# writes it into the SOURCE tree) and a committed, hand-maintained file that is
# the only config nano-ros reads. Being both is how it drifted three ways at
# once — dropped `#ifndef` guards that made every `-D` inert, three of our own
# features missing from the header, and a `#ifdef ZENOH_NUTTX` split the
# template could not express. Phase 415 made generation lossless; this keeps it
# so. Same shape as RFC-0054's committed bindgen output plus
# `check-abi-bindings`. Offline: no cmake, no configure.
# The reverse of `check-sysdep-remedies` — phase-413 W3.
#
# That gate refuses a hand-written native install command in a `just` recipe,
# and `[prereq.doxygen]`'s own `why` reads "found undeclared by
# check-sysdep-remedies".
#
# DESCRIBED, not quoted — `check-sysdep-remedies` is a text scan and cannot tell
# a command from a sentence about one, so a comment naming the forbidden
# spelling fails it. `provision-zenohd`'s comment says exactly this and takes
# exactly this way out; writing that phrase here anyway cost this PR a red.
#
# Nothing guarded the other direction: a WORKFLOW may
# not restate a package `[prereq.*]` already declares. Three did — doxygen and
# graphviz in `publish.yml`, clang and libclang-dev in `nightly.yml` — each with
# its dnf/pacman/brew spellings and a presence probe sitting in the index.
#
# Buildless and source-only, so it belongs on the fast line.
# A workflow must provision with `just setup <scope>`, not `just <scope> setup`.
# Only the dispatcher runs `_setup-common`, where the host facts every tier
# asserts get provisioned; the module spelling skips it silently and the lane
# fails later on a precondition nothing provisioned. nightly's platform job did
# exactly that and carried a hand-rolled cross-target step to compensate.
#
# The sibling of `check-preconditions-provisioned`: that one asks whether setup
# PROVIDES the facts, this asks whether workflows INVOKE the form that runs them.
#
# phase-422 W3 added a second arm over PROSE — book/, AGENTS.md, CLAUDE.md, the
# living `docs/` subtrees and every README — because 64 occurrences across 38
# files taught the module spelling to readers. The three RECORD series
# (`docs/roadmap/`, `docs/issues/`, `docs/research/`) are deliberately NOT
# scanned: they narrate what a command DID at a time, so gating them would be a
# steady false-positive stream. The recipe keeps its `workflow-` name because
# the workflow arm is still the one a red usually means.
# phase-431 W2 — CI builds the CLI from source and PROVES it, and never
# installs the release. Two directions: no workflow acquires a release asset
# (a released binary emits its own codegen, so such a job stops testing this
# tree while staying green — and RFC-0090's version does not catch it, because
# a release at the same version is different, not incompatible), and every
# from-source build asserts `nros source-stamp` in the SAME step (phase-429 W5;
# the CLI cache key is narrower than the stamp's watch set). The second arm
# found `gate.yml`'s CLI warm-up asserting nothing, four sites into a five-site
# rule.
[group("checks")]
[metadata("topic", "ci-tooling")]
ci-cli-from-source:
    @python3 scripts/check-ci-cli-from-source.py

# A CI doc must not cite a workflow file that does not exist. Same class as
# `check-just-recipe-refs`: a reference that silently stops resolving, in a
# place that still reads as current.
[private]
[metadata("topic", "ci-tooling")]
[metadata("family", "docs-refs")]
ci-doc-workflow-refs:
    @python3 scripts/check-ci-doc-workflow-refs.py

# `just ci gate` picks its tier from the diff (user ruling 2026-11-14): a
# docs-only diff runs `check fast` alone. The classifier's cases include the
# negative control (docs plus one `.rs` takes the full gate) and the Markdown a
# Rust test reads as input. Buildless, under a second. The same classifier
# decides CI's `changes` verdict on a pull request and on a merge-queue batch
# (phase-489 W12); `tests/gate-tier-diff-tests.sh` drives those two front ends,
# a throwaway repository and a stub `gh`, and every doubt must come out `full`.
[private]
[metadata("topic", "gate-meta")]
[metadata("guideline", "GL-0159")]
gate-tier:
    @python3 scripts/ci/gate-tier.py --self-test
    @bash tests/gate-tier-diff-tests.sh

# #5199 — `just ci quick`'s scope: which packages a diff touches, and
# every case that must take the full gate instead (a script, a workspace-wide
# input, a submodule pin, a path outside every package). Buildless.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "tool-tests")]
[metadata("issue", "#5199")]
[metadata("guideline", "GL-0159")]
quick-scope:
    @python3 scripts/ci/quick-scope.py --self-test

# A tracked YAML file names no mapping key twice. PyYAML keeps the last
# duplicate silently, and GitHub refuses a workflow that has one: on
# 2026-11-15 a rebase left `gate.yml`'s `changes` job with two `permissions:`
# blocks, so the run failed with zero jobs while every local gate passed. The
# YAML sibling of `manifests-parse` (issue 0722). Buildless; self-tests a
# refusal and three legal shapes on the normal path.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0722")]
yaml-duplicate-keys:
    @python3 scripts/check/check-yaml-duplicate-keys.py

# phase-489 W11 — a push to main skips the fast tier only when a `merge_group`
# gate run already passed on that exact commit. The cases drive
# `green-gate-run.sh` against a stub API, with every doubt (no run, a push
# run, another commit, a failure, an API error, no token) answering "run the
# full gate"; the unverified commit is the negative control. Buildless.
[private]
[metadata("topic", "gate-meta")]
green-gate-run:
    @bash tests/green-gate-run-tests.sh

# issue 1514 — a lane's LABEL must not claim an event its step does not run on.
#
# `just check build` is `schedule`/`workflow_dispatch` only, and the job it lives
# in was named "full on PR" while the header said the compile tier ran on pull
# requests. Issue 1226's rule in its REPORTING form: two sessions in one day
# chased `check::build` reds the PR lane would never have shown them, and the
# label is how a contributor decides whether a red is theirs. Events are MEASURED
# from the step's own `if:` and the claim is read from the file, so there is no
# table to drift. Buildless; self-tests both verdicts on the normal path.
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
[metadata("issue", "docs-1514")]
lane-coverage-labels:
    @python3 scripts/check-lane-coverage-labels.py

# The zephyr CI image must install every Python module its own checker demands
# (issue 0878). It did not, so all 21 Zephyr nightly cells failed at
# `just zephyr setup` before any build — and a uniformly red lane cannot report
# a regression, which is how issue 0876 rode in.
[group("checks")]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0878")]
ci-image-python-deps:
    @python3 scripts/check-ci-image-python-deps.py

# Every CI image installs the SHARED apt closure, and nothing restates it
# privately (phase-466). `ci-base` and `zephyr-ros` are siblings, not
# parent/child, so each carried its own hand-written `apt-get install` list and
# the two drifted by `unzip` (issue 1359 — all 22 nightly zephyr jobs died in
# `_setup-common`) and a TOML parser (issue 1364 — every repo script that reads
# a manifest died in the image). `ci/docker/apt-packages.txt` is now the one
# list; this gate keeps an image from quietly opting out of it, keeps the shared
# set covering what `[tool.clang-format] system` and the tree's own `import
# tomli` chain demand, and keeps the published image TAG and its `container:`
# consumers in step.
[group("checks")]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1359")]
ci-image-apt-packages:
    @python3 scripts/check-ci-image-apt-packages.py

# Issues 1201 / 1760 / 1868 — a file a CI Dockerfile COPYs from the tree is an
# image INPUT, declared in four places: its `.dockerignore` (or the build dies
# at checksum and the old tag keeps serving), `publish.yml`'s push paths and the
# image's `changes` filter (or an edit never rebuilds it), and the content-tag
# hash (or new content publishes under the old tag). Buildless.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1201")]
ci-image-inputs:
    @python3 scripts/check-ci-image-inputs.py

# CI may not set NROS_FIXTURES_OPTIONAL. A lane names its scope, so a missing
# fixture INSIDE that scope is a failure; the flag turned it into a skip and made
# correctness depend on remembering to unset a variable (phase-411 W4). The
# reader survives as a local opt-in — the rule is about WHERE it is set.
[private]
[metadata("topic", "ci-tooling")]
ci-no-fixture-tolerance:
    @python3 scripts/check-ci-no-fixture-tolerance.py

# phase-411 — a CI step must not fall back from one `just` verb to another.
# `build-all || build-examples || build` made a FAILED verb build something
# smaller and report success, which is the "skip and report success" shape
# phase-411 removes, written in shell instead of a skip helper. Buildless: YAML
# plus a regex, and it skips comments and heredocs for the reason
# `check-workflow-repo-env` documents.
[private]
[metadata("topic", "gate-meta")]
ci-no-verb-fallback:
    @python3 scripts/check-ci-no-verb-fallback.py

# Issue 0926 / phase-327 W4 — a dist's `system = [..]` must cover the libraries
# it ACTUALLY needs, re-measured from the provisioned dists themselves.
#
# NOT on the fast line, and not in an affordability tier: it needs a provisioned
# store, which no such lane builds (`check-lane-contracts`). It SKIPS loudly
# when there is no store, so running it anywhere is safe — it simply cannot
# answer without its input, and says which.
#
# `just doctor` examines the developer's store with it, and since issue 1744 it
# is also on `build-serial`, which `host-tests.yml` runs nightly over the store that
# job provisions (Corrosion, clang-format). It was held off every lane while
# both Zephyr SDK dists read red; 1744 ruled that an UPSTREAM dist is held to
# the programs nano-ros RUNS from it (its `smoke` probes), so it is green.
# Cost (issue 2411): ~2 s warm on NVMe over a full store. It used to open every
# file of every pinned dist (~75 k), which took 11-13 min on a cold spinning
# disk; it now opens only programs and shared objects (~2.6 k). Measured
# after that on 175's spinning /home, mostly cold, at load ~9-20: 151 s wall
# for 2.5 s CPU. The rest is still I/O wait, the one lstat per file.
[private]
[metadata("tier", "build")]
[metadata("cpu-basis", "light", "reads built dists; peak 1 in every one of 9 build-tier runs on host 139")]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0926")]
[metadata("guideline", "GL-0040")]
dist-runtime-deps:
    @python3 scripts/check-dist-runtime-deps.py

# RFC-0099 D5 / phase-447 D1 — every `[tool.*].dist.<host>` row declares a
# MEASURED floor (`scripts/sdk/measure-dist-floor.py`), or is recorded debt in
# `.config/dist-floor-baseline.txt`, which may only SHRINK.
#
# ON the fast line, unlike its neighbour above: it reads the index and nothing
# else, so it needs no store. A dist row landing without a floor is offered to
# every host of its `<os>-<arch>`, including ones it cannot run on — the gap
# `nros setup` now closes by comparing the host BEFORE downloading.
[group("checks")]
[metadata("topic", "ci-tooling")]
[metadata("guideline", "GL-0119")]
dist-floors:
    @python3 scripts/check-dist-floors.py

# A tool's version in nros-sdk-index.toml moves only together with its prebuilt
# assets: no `dist.*` sha256 of a tool whose version changed may equal one of
# the baseline's for that tool. Otherwise `nros setup` would install the old
# asset under the new version's store directory, which every reader trusts by
# name. Compared against ONE baseline commit, the one `submodule-pins` uses
# (pin-baseline.sh), read bounded. No baseline locally: NOT VERIFIED, exit 78
# into the skip ledger; in CI a failure naming `pin-baseline.sh provide`.
# Buildless, ~0.1 s, self-tests first.
[group("checks")]
[group('needs:git-history')]
[metadata("topic", "ci-tooling")]
[metadata("guideline", "none", "an SDK store directory's name and its asset agree; no guideline states it yet")]
sdk-asset-moves-with-version:
    #!/usr/bin/env bash
    set -euo pipefail
    rc=0
    out="$(python3 scripts/check/check-sdk-asset-moves-with-version.py)" || rc=$?
    if [ "$rc" -eq 78 ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip sdk-asset-moves-with-version "$out"
        exit 0
    fi
    printf '%s\n' "$out"
    exit "$rc"

# Issue 3090 -- Zephyr patch sets stay additive across the releases that share
# one store workspace: every marker a release checks for stays written, and
# the ledger of markers only grows.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-3090")]
[metadata("guideline", "none", "Zephyr patch sets stay additive in one store; no guideline states it yet")]
zephyr-patch-markers:
    @python3 scripts/check/check-zephyr-patch-markers.py

[private]
[metadata("topic", "ci-tooling")]
package-xml-comments:
    @bash packages/testing/nros-tests/tests/package_xml_comment_stripping.sh

# RFC-0087 D3 / phase-420 W1 — `<nano_ros_uses kind= name=/>` is the one
# selection spelling the cmake reader accepts, and the retired
# `<nano_ros deploy= board= rmw=/>` sugar is REFUSED naming `system.toml`
# (phase-445 W3b / RFC-0098 D3) rather than silently configuring a host build.
# Buildless.
[private]
[metadata("topic", "ci-tooling")]
package-xml-uses:
    @bash packages/testing/nros-tests/tests/package_xml_uses_general_form.sh

# Every lane that runs the peer-spawning suites sweeps first (issues 0659,
# 0923). The reaper's own unit tests call `sweep_in` directly, so they cannot
# see whether a LANE calls it — `just test` ran the same suites without one and
# left 67 orphans holding DDS ports.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0659")]
peer-sweep-lanes:
    @bash scripts/check-peer-sweep-lanes.sh

# Issue 0617 — an RTOS `platform-*` feature must SUPPLY malloc and panic. A
# no_std final artifact needs exactly one `#[global_allocator]` and one
# `#[panic_handler]`; a HOST build cannot catch a missing provider because
# `std` supplies both, which is how NuttX shipped with neither.
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0617")]
platform-provider-features:
    @python3 scripts/check-platform-provider-features.py

# Every tier precondition must have a provisioner, and it must be reachable
# from `just setup <scope>`. `check-tier-preconditions` asserts host facts;
# `_setup-common` provisions them; nothing kept the two lists in agreement, so
# the gaps surfaced one 40-minute CI run at a time (issue: host-tests tier1 ->
# three unmet preconditions -> then clang-format one layer deeper).
#
# Classifies each precondition as setup / build / manual and checks the map in
# BOTH directions, because a map checked one way drifts silently.
[group("checks")]
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
[metadata("guideline", "GL-0036")]
preconditions-provisioned:
    @python3 scripts/check-preconditions-provisioned.py

# phase-422 W5 — an indexed tool has ONE producer: `nros setup --tool <name>`.
#
# W1 retired two second producers (`install-corrosion`,
# `install-play-launch-parser`). Each downloaded into the same versioned prefix
# the CLI writes, each kept its own stamp, and their pins were not even spelled
# the same (`v0.6.1` vs `0.6.1-nros1`; a git SHA vs `0.1.0-nros1`). Two
# producers for one prefix is issue 0500: the store accumulates, prefixes
# resolve newest-first, and BOTH paths print success — so a stale Corrosion
# shadowed the pin just installed and `mixed` could not link.
#
# Both are forwarders now, and nothing stopped the next one growing back. This
# is that gate. It found `just workspace cargo-tools` still running
# `cargo install espflash` beside `[tool.espflash]`, into a different prefix
# with no pin.
[group("checks")]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0500")]
one-producer-per-tool:
    @python3 scripts/check-one-producer-per-tool.py

# phase-435 W5 — a board alias that is not a deploy FAMILY names one board.
#
# A name selects a board implementation, and the implementation decides the
# toolchain: `threadx-linux` builds for the host while `rv-virt-threadx`
# needs `riscv-none-elf-gcc` and an emulator. An ambiguous alias would pick
# whichever descriptor the scan read first.
#
# Running it the first time answered its own question: the only real clash was
# `threadx`, which is a deploy FAMILY — the C/C++ platform module a board's
# deploy token selects, not a board. Families are exempt by DERIVATION, read
# from the `cmake/platform/` modules themselves (phase-445 W3b retired the
# package.xml tuples they used to be read from), so the exemption cannot go
# stale the way a list would.
[group("checks")]
[metadata("topic", "platforms")]
board-alias-unique:
    @python3 scripts/check-board-alias-unique.py

# phase-445 W3b (RFC-0098 D3/D5) — a single-package leaf states its deployment
# in the `system.toml` beside its manifest. Refuses the two retired spellings:
# `[package.metadata.nros.{deploy.*,node,component}]` in a leaf `Cargo.toml`
# (and `entry … deploy` / `deploy.*` in a workspace one), and a
# `<nano_ros deploy= …/>` element in ANY package.xml. Issue 1289 added R3: an
# `[package.metadata.nros.entry]` table stating no build fact is refused
# anywhere (an image's claim makes an entry), and phase-445's acceptance `rg`
# for `deploy|entry` tables under `examples/` must find nothing. A workspace
# node package's `node`/`component` table is REGISTRATION (the Rust
# `nros_components_register_node`) and is counted, never refused.
[group("checks")]
[metadata("topic", "spellings")]
[metadata("issue", "docs-1289")]
leaf-deployment-spelling:
    @python3 scripts/check-leaf-deployment-spelling.py

[group("checks")]
[metadata("topic", "ci-tooling")]
[metadata("guideline", "GL-0040")]
prereq-roles:
    @python3 scripts/check-prereq-roles.py

# RFC-0099 D8 / phase-447 D3 — the vendored rosdep snapshot is pinned,
# normalized, unprobed and MARKED.
#
# `nros-rosdep-snapshot.toml` is 150 KB of generated data on the last rung of
# the `<depend>` ladder. Three of the four things this asks a reviewer could
# check by eye (a pin, sorted keys, no probe); the fourth is the one that
# matters and cannot be seen in the file at all — that every CONSUMER of a
# snapshot key says the key is unprobed. RFC-0062's amendment rejected rosdep
# partly because it supplies packages and not probes; a fallback that resolves
# a name without saying so re-creates that objection silently.
#
# NOT checked here: whether the committed bytes are what the pinned rosdistro
# commit projects to. That needs the network, and this tier runs offline —
# `python3 scripts/gen-rosdep-snapshot.py --verify` is the maintainer check.
[group("checks")]
[metadata("topic", "ci-tooling")]
[metadata("guideline", "GL-0040")]
rosdep-snapshot:
    @python3 scripts/check-rosdep-snapshot.py

# Issues 1483/1484 — a python dependency is declared by WHOEVER needs it.
#
# The maintainer's rule: our index must not carry transitive dependencies, and
# where a package rides behind a direct apt ROS dependency, install that and let
# apt resolve it. `[python.*]` is now ours alone (measured: `tomli` 42 direct
# importers, `yaml` 11, `catkin_pkg` 1, plus three tools); the census runs every
# time, because it was re-derived three times in one day and got `pyyaml` wrong
# twice. `empy` and `lark` are upstream rosidl's, so they sit under
# `[source.rosidl.python.<rosdep key>]` as a mirror of its `package.xml` at the
# pinned ref. The gate compares the two in both directions against the
# provisioned clone (NOT VERIFIED without one), and the apt names come from the
# pinned rosdep snapshot, never from the index (`python3-lark-parser` ->
# `python3-lark` is a rename we WERE hand-copying one edge of).
[group("checks")]
[group('needs:sources')]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1483")]
python-entry-provenance:
    @python3 scripts/check-python-entry-provenance.py

# phase-447 C1 / RFC-0099 D5 — every `[tool.*]` proves it RUNS, or says why not.
#
# `nros setup` runs a tool's `smoke` probes on the INSTALL path now, so a dist
# that downloads, verifies and unpacks and then cannot run fails at unpack
# instead of at first use. That covers the tools that DECLARE a probe, and
# absent `smoke` is no opinion rather than a pass — so the other 13 owe a
# reason, in a baseline that may only shrink.
#
# Fast line: two tracked files and no host state.
[group("checks")]
[metadata("topic", "ci-tooling")]
smoke-or-reason:
    @python3 scripts/check-smoke-or-reason.py

# issue 0516 — a COMMENTED-OUT element in a package.xml must not read as a
# declaration. cmake has no XML parser, so every reader here regexes raw text;
# before the `nros_read_package_xml_body()` helper, a package.xml that merely
# DOCUMENTED a tag declared it. Covers the greedy-strip failure mode too, where
# `<!--.*-->` silently deletes everything between two comments. Buildless.
# phase-348 W2 — a provider announces itself (package.xml) and declares what it
# lowers to (its descriptor). Nothing structural keeps the two name lists equal,
# so compare them. ONE gate for every provider family: a copy of the rule beside
# each family's descriptors is the second-spelling antipattern (#282 -> #326).
#
# Catches: a descriptor with no `<nano_ros_provides>` beside it (invisible to
# the phase-348 scan while looking migrated); a name list that disagrees with
# the descriptor's, or is in the wrong order, for the three families whose
# descriptors still carry `names`; and, for a family whose descriptor carries
# none (`serdes`, RFC-0087 D4 — the announcement is the only spelling), two
# providers announcing one name. phase-421 W4 added that fourth family as one
# FAMILIES row, not a second script.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0516")]
provider-announcements:
    @python3 scripts/check-provider-announcements.py

[private]
[group('needs:cli')]
[metadata("topic", "ci-tooling")]
provider-index:
    @bash packages/testing/nros-tests/tests/provider_index_gate.sh

# A `ps` scan enumerating process-GROUP membership must exclude zombies — a
# corpse keeps its pgid and, under a PID 1 that never reaps (a GitHub Actions
# container job: `tail -f /dev/null`), never leaves `ps`. Issue 0853: three
# sites had the idiom and all three were wrong.
[private]
[metadata("topic", "shell-hygiene")]
[metadata("family", "shell-lint")]
[metadata("issue", "docs-0853")]
ps-zombie-blind:
    @bash scripts/check-ps-zombie-blind.sh

# Issue 0763 — a test's ROS 2 environment is spelled in ONE place
# (`nros_tests::ros_env::RosEnv` + `Middleware`, RFC-0058 / phase-309, over the
# `ros2::ros2_env_setup_*` helpers). A hand-rolled `source /opt/ros/<distro>/
# setup.bash && export ...` elsewhere is a second place, and every second place
# has drifted invisibly: one dropped the peer's ROS_DOMAIN_ID (the first segment
# of an rmw_zenoh keyexpr, and the key ros2cli's daemon is singleton on),
# another opened with a `ros2 daemon stop` that killed the daemon a parallel
# test was mid-query against, another hardcoded `humble` so every guarded test
# SKIPPED forever on a jazzy host. The gate does not forbid the exception — it
# makes adding one a reviewable line in a diff. Buildless: greps tracked source.
[private]
[metadata("topic", "spellings")]
[metadata("family", "retired-spellings")]
[metadata("issue", "docs-0763")]
ros-env-spelling:
    @python3 scripts/check-ros-env-spelling.py

# Issue 1333 — the sibling of the gate above, one layer in. That one asks WHICH
# environment a `ros2` peer gets; this one asks whether a graph QUERY is allowed
# to answer from a daemon that does not share it.
#
# ros2cli keys its daemon on `ROS_DOMAIN_ID` alone (`11511 + ROS_DOMAIN_ID`) and
# reuses whatever is bound to that port. The discovery configuration is NOT in
# the key, so `CYCLONEDDS_URI` / `FASTRTPS_DEFAULT_PROFILES_FILE` /
# `ZENOH_SESSION_CONFIG_URI` — the very variables issue 1009 pins the interop bus
# with, per process, into a tempdir — are taken from whoever started the daemon.
# Measured on Humble: a daemon primed under an isolating profile answers
# `ros2 node list` with nothing and `ros2 param list` with `Node not found`, for
# a node that is live and that the same command finds with `--no-daemon`.
#
# The flag was already on 14 query helpers and missing from the 15th, which is
# the copy-paste failure the "fix the CLASS" rule names; `ros2_query_cmd` is now
# the one spelling and this gate keeps the next site from going around it.
# Buildless: greps tracked source, self-testing.
[private]
[metadata("topic", "ci-tooling")]
[metadata("family", "rust-test-lint")]
[metadata("issue", "docs-1333")]
[metadata("guideline", "GL-0143")]
ros2-daemon-queries:
    @python3 scripts/check-ros2-daemon-queries.py

# Issues 1723 + 1741 — a deadline on a process must escalate to SIGKILL.
#
# `timeout` without `--kill-after` sends one SIGTERM and then waits as long as
# its child does, so it bounds nothing for a process that handles SIGTERM. Two
# kinds we run do: rclpy over rmw_zenoh_cpp leaves a waiting CLI waiting (four
# `timeout 20 ros2 topic echo` peers lived four days), and a nano-ros image
# whose RTOS wedged kept its handler and lived 34 days under `timeout 6`. One
# spelling per language and shape — `nros_tests::process::{deadline,
# deadline_command}` and `scripts/lib/deadline.sh` — and this gate refuses a
# literal `timeout` on anything but a few named host tools (fail-closed: a
# `"$bin"` is an image as far as a text scan can tell), refuses
# `Command::new("timeout")` and the retired `ros2_deadline` spellings, holds
# the two graces equal, and holds the threadx-linux image's own termination
# grace below them. Buildless: greps tracked source, self-testing.
[private]
[metadata("topic", "shell-hygiene")]
[metadata("issue", "docs-1723")]
process-deadline:
    @python3 scripts/check-process-deadline.py

# Issue 0980 — `runner-doctor` answered "where is the Zephyr SDK?" from the job
# CHECKOUT while the build answers it from the CMake user package registry.
# `scripts/zephyr/sdk/` is gitignored and `actions/checkout` runs
# `git clean -ffdx`, so a self-hosted runner's SDK is necessarily somewhere
# else — which made the derived path wrong by construction and failed every
# merge-group `L3` job on a host that builds fine.
#
# Same shape as the gate above, for the same reason: the self-test lives in the
# script so the rule and its cases cannot drift apart, and it stages temp dirs
# only (no SDK, no cmake, no network), so it belongs on the fast line.
# phase-551 W1 (RFC-0127 D1) — the CI runner's build context is BYTE-IDENTICAL to
# the committed golden (`ci/docker/runner-context.golden/`): its generated
# Dockerfile, entrypoint and python-layer JSON, its file list and modes, and
# each copied script equal to its tracked source. The generator moved into the
# shared `scripts/ci/lib/image-context.sh` so a starter image can be generated
# from the same index; this is the runner/CI owner's guard that the move, and
# every change after it, leaves the runner what it was unless the golden is
# regenerated in the same change. No engine, no network; ~2 s.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0980")]
runner-context-golden:
    @bash scripts/check/check-runner-context-golden.sh

# A registration token on a command line is readable with `ps` by every user
# on the host: the `docker run` client of a foreground runner holds its argv
# for the container's whole life, and `config.sh` runs in the host's process
# table even inside a container. Refuses `-e/--env <...TOKEN|SECRET|PASSWORD>=`
# on a container launch and `config.sh --token`, across tracked scripts, just
# files, workflows and Markdown samples; the value goes through `--env-file`
# or `ACTIONS_RUNNER_INPUT_TOKEN`. Source-only, self-tests every run, ~1 s.
[private]
[metadata("topic", "ci-tooling")]
runner-token-argv:
    @python3 scripts/check/check-runner-token-argv.py

# Issue 2635 — the STARTER image's context is written from the book, so a book
# edit can break it, and nothing wrote it before a release: #3989 split the
# Zephyr starter's step 34 into three blocks, the one-block reader refused it,
# and the 0.6.0-nros11 images failed after the release had published. This
# writes the context for the current tree (no engine, no network, ~1 s) and
# asserts each Zephyr step script exists, is non-empty, and that the
# Dockerfile names both targets, after the step reader's own negative controls
# (`order_body`'s refusals, `extract-book-steps.py`'s self-test).
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2635")]
starter-image-context:
    @python3 scripts/check/check-starter-image-context.py

[private]
[metadata("topic", "ci-tooling")]
[metadata("family", "tool-tests")]
runner-doctor-sdk-resolution:
    @bash scripts/ci/runner-doctor.sh --self-test

# issue 1094 — `runner-sweep` must evict the least recently WRITTEN entry, not
# the one with the oldest directory inode. A cargo `--target-dir` writes several
# levels down, so a shared fixture group's dir mtime freezes near creation while
# the group is used daily: eleven of twenty `cargo-fixtures` children were wrong
# by ~20 days, and the sweep proposed deleting the 12.8 GiB NATIVE group — used
# the previous day — to reclaim a 60 MiB overrun. Silent either way; the cost
# shows up as the next job rebuilding a fixture nobody touched. Issue 1353 adds
# area coverage: `sizes-probe/<rustc>` and the west build root are eviction
# units, and what sits in no area is reported. ~1 s, tmpdir.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1094")]
runner-sweep-eviction-order:
    @bash tests/runner-sweep-eviction-order-tests.sh

# Issue 2663 — a runner's host label (`nros-host-<id>`) comes from one setting,
# `NROS_RUNNER_HOST`, and runner-doctor refuses a label that disagrees with it,
# is missing its setting, or sits beside a second host label. Pure shell, ~0.1 s.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2663")]
runner-host-label:
    @bash tests/runner-host-label-tests.sh

# issue 2661 — the sweep stops evicting on the area's MEASURED remainder (one
# `du` over the members left), never on a sum of per-unit sizes: `du` counts a
# hard-linked inode once per call, and west and zephyr build trees are
# hard-linked, so a summed "freed" passed the total early and the sweep quit
# over budget without a warning. A real (deleting) sweep in a tmpdir sandbox.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2661")]
runner-sweep-hardlink:
    @bash tests/runner-sweep-hardlink-tests.sh

# issue 2210 — the runner's `src` checkout is a cache nobody edits, so a tracked
# file a build rewrote there must not stop `runner-bootstrap.sh` refreshing it:
# a lock rewritten inside the `play_launch` submodule left runner 118 offline.
# The refresh discards such files, names each one, and lands on the new pins —
# superproject and submodule. ~1 s, tmpdir, a local file:// origin.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2210")]
runner-bootstrap-src-sync:
    @bash tests/runner-bootstrap-src-sync-tests.sh

# issue 1365 clause 2 — `just runner-wait-triage` names WHY a self-hosted job is
# still queued (no runner / offline / busy / idle beside the waiter). Its live
# half needs repository admin and the network, so only the classifier's
# self-test runs here. Pure, <1 s.
[private]
[metadata("topic", "ci-tooling")]
[metadata("family", "tool-tests")]
[metadata("issue", "docs-1365")]
runner-wait-triage:
    @python3 scripts/ci/runner-wait-triage.py --selftest

# issue 1365 — a lane GitHub cancelled because no runner claimed it for 24 h
# reddens its coverage job instead of printing `cancelled` over a green one; a
# cancel before any claim that is NOT the expiry (a superseding run) stays
# green and says so. Drives the reporter through `lane-stage.py --job-label`
# with `gh` stubbed. Buildless, tmpdir, <1 s.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
[metadata("issue", "docs-1365")]
report-interlock-coverage:
    @bash tests/report-interlock-coverage-tests.sh

# issue 2249 — an existing west workspace follows the checkout's manifest:
# a stale copy is refreshed and `west update` runs, a current one costs no
# network, and a failed update restores the old copy so the next run retries.
# `west` stubbed, tmpdir, <1 s.
[private]
[group('units')]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2249")]
zephyr-sync-workspace-manifest:
    @bash tests/zephyr-sync-workspace-manifest-tests.sh

# issue 2821 — the Zephyr interpreter resolver holds each line to the Python
# floor its own tree states (`PYTHON_MINIMUM_REQUIRED`), prefers the
# workspace's venv, and resolves to nothing when no candidate meets the floor
# (the negative control). Interpreters are wrappers with a stub `west`, tmpdir,
# <1 s.
[private]
[group('units')]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2821")]
zephyr-python-floor:
    @bash tests/zephyr-python-floor-tests.sh

# issue 1964 — the pre-push hook keeps `just check fast`'s full output and
# per-gate verdicts in a per-user state dir, outside every checkout, so a red
# survives the terminal and `git worktree remove`. Exercises the helper (status
# through the tee, both streams, timings routing, unwritable dir, retention) and
# that the hook calls it. Buildless, tmpdir, <1 s.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1964")]
pre-push-log:
    @bash tests/pre-push-log-tests.sh

# Issue 2583 -- the pre-push hook reads a ref line's <local-sha> as a commit only
# when the push publishes one: a deletion (all-zero local sha) passes and arms
# no check, and an update whose pin moves backward is still refused. Runs the
# real hook in a scratch repo with its four checks stubbed. Buildless, <1 s.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2583")]
pre-push-refs:
    @bash tests/pre-push-ref-tests.sh

# Issue 2306 -- "is this submodule provisioned" asks the CHECKOUT, not only its
# HEAD. `scripts/lib/submodule-provision.sh` classifies a submodule as ok,
# missing, incomplete (tracked files absent or staged as deleted: an
# interrupted checkout), diverged (HEAD on another line), behind or ahead, and
# the lane preflight, `setup-worktree` and `check-submodule-drift.sh` all read
# it. The table runs every state against a synthetic superproject, including
# the two that used to read as provisioned. Buildless, tmpdir, <2 s.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2306")]
submodule-provision:
    @bash tests/submodule-provision-tests.sh

# A build recipe that redirects `cmake --build` to `/dev/null` discards the one
# stream ninja reports failures on, so the lane keeps a verdict and loses its
# diagnosis: the 2026-09-22 ThreadX-RV64 nightly said `0/12 ok, 12 failed` over
# a 43,652-line log with no `FAILED:`, `CMake Error` or `ninja: build stopped`
# line in it. `nros_run_quiet` is the one spelling that keeps the quiet and
# prints the captured output when the command fails; this asserts what reaches
# the STREAMS, since an exit-status-only test passes against the redirect it
# replaces. ~1 s, tmpdir, no cmake.
[private]
[metadata("topic", "shell-hygiene")]
quiet-run-diagnostics:
    @bash tests/quiet-run-tests.sh

# Issue 0833 — every Rust cross target DECLARED in-tree (board nros-board.toml,
# cmake/toolchain Rust_CARGO_TARGET, leaf .cargo/config.toml [build] target) has
# a row in config/rust-targets.txt, the list both `just workspace rust-targets`
# and `just doctor` read.
#
# The shared list fixes the divergence that existed; this fixes the one that
# would happen next. A board can land a new triple in three different files and
# none of them is the provisioning recipe — armv8r-none-eabihf was declared by
# two boards, one toolchain file and two fixture rows while the doctor's own
# copy of the list had never heard of it, so `just doctor` said [OK] and `just
# freertos build-fixtures` failed at cmake configure with an error four layers
# from its cause.
[group("ci")]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0833")]
rust-targets-covered:
    @python3 scripts/check-rust-targets-covered.py --self-test
    @python3 scripts/check-rust-targets-covered.py

# phase-411 W3 — `just <verb> <scope>` puts platform names and preset names in
# ONE argument position, so a name may not mean two things. `native` is both a
# platform module and a fixture lane, which is legal only while they denote the
# same scope; nothing checked that, and a preset that quietly means something
# else re-scopes a run without changing a single command anyone types. Buildless
# (NROS_SCOPE_NO_BUILD=1) — a collision whose expansion needs a compiled
# selector is itself the failure. Self-tests its own rule on every run.
[private]
[metadata("topic", "gate-meta")]
scope-namespace:
    @python3 scripts/check-scope-namespace.py

# A `-z "${VAR:-}"` guard on a variable sdk-env.just always exports can never
# fire. Six did, and they broke the UNUSUAL way: an intended skip became a cmake
# failure on an unprovisioned host (issue 0955).
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0955")]
sdk-guard-can-fire:
    @python3 scripts/check-sdk-guard-can-fire.py

# Verify nros-sdk-index.toml + the QEMU configure flags
# (the `sdk-index` job in .github/workflows/gate.yml). Buildless + fast: assets
# are checked against the releases API's digests (~9 s), which needs a token for
# the rate limit — `gh auth token` when GH_TOKEN is unset. Without one it still
# passes, by downloading every asset (6.6 GiB).
#
# The third one is issue 1006: a qemu recipe with no `dist` is source-built by
# EVERY user, so a backend it leaves auto-detected makes the runtime dependency
# set a property of that user's machine. `check-dist-runtime-deps` can only see
# that after a provision (and CI never provisions esp32-qemu), so the static
# half lives here.
#
# The fourth is issue 3153: `ci/nano-ros-sdk/` is the reviewed copy of the
# nano-ros-sdk repo and the source of truth for it, since nano-ros's own gates
# read the seed. Nothing compared it with the live repo, and both drifted -- a
# host selector and a shared bundler only live, two `set -e` fixes only in the
# seed. `check-sdk-seed-mirrors-live.py` asks GitHub for the live tree (one
# request) and compares blob ids both ways; a seed change not yet published is
# accepted only as the exact (seed, live) pair named in
# `.config/sdk-seed-pending.toml`. Offline or rate-limited is NOT VERIFIED. It
# was also its own recipe, `sdk-seed-mirrors-live`, a strict subset of this one
# (GitHub #7181); gate.yml's `sdk-index` job now runs this recipe, so it runs
# there too.
[group("ci")]
[metadata("tier", "live", "NETWORK — downloads and sha256-checks SDK release assets")]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1006")]
[metadata("guideline", "GL-0050")]
sdk-index:
    GH_TOKEN="${GH_TOKEN:-$(gh auth token 2>/dev/null || true)}" python3 scripts/sdk/verify-index.py nros-sdk-index.toml
    ./scripts/sdk/check-qemu-configure.sh
    python3 scripts/sdk/check-qemu-source-features.py nros-sdk-index.toml
    GH_TOKEN="${GH_TOKEN:-$(gh auth token 2>/dev/null || true)}" python3 scripts/check-sdk-seed-mirrors-live.py

# The dist-or-reason ratchet (issue 1273 / RFC-0099 D4 / phase-447 C2):
# `plan_install` already prefers a `dist.<host>` over `[tool.*.source]`, so a
# tool that source-builds means the index carries no dist row for it, not that
# it must be compiled. Every `[tool.*]` here carries a dist or is named, with
# its reason, in `.config/dist-or-reason-baseline.txt` — a list that may only
# shrink. Buildless + fast, like `sdk-index` above; a separate recipe because
# it is a ratchet over the index's SHAPE, not a structural/network check of it.
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1273")]
dist-or-reason:
    @python3 scripts/sdk/check-dist-or-reason.py

# phase-365 W4 / issue 0625 — the SDK store is CONSTRUCTED from the project's
# pin, never enumerated. A wildcard where the version belongs means a consumer
# is picking a version by searching a store SHARED between projects, to answer a
# pin that is PER-PROJECT.
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0625")]
[metadata("guideline", "GL-0138")]
sdk-store-not-enumerated:
    @python3 scripts/check-sdk-store-not-enumerated.py

# phase-348 W3 — the provider index and the cmake seam that reads it. cmake asks
# the CLI for TAB rows rather than parsing the index (no second parser to
# drift), every recorded package.xml is watched for reconfigure, and a
# provider added AFTER the index was written is caught by rescan-and-compare —
# the case no file watch can cover (issue 0196's shape). Needs `just setup-cli`.
# phase-351 W2 — this repo's site config (`[deploy.<n>.nros]`) agrees with
# `just/sdk-env.just`. Both spellings are live during the migration, so the gate
# is what stops them drifting (the phase-347 pattern). `--write` renders missing
# blocks; generator and gate are one file so they cannot disagree.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0196")]
site-config:
    @python3 scripts/check-site-config.py

# issue 0762 — a killed build launcher must take its whole subtree with it.
# Drives real process trees and asserts on `ps`: the orphan bug is silent by
# construction (the terminal comes back while the build keeps running), so
# nothing short of watching the processes can catch a regression.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0762")]
subtree-guard:
    @bash packages/testing/nros-tests/tests/subtree_guard.sh

# issue 1350 — stopping a LANE stops its gate fan-out, and the stop reads as NO
# VERDICT, never success. Drives `nros_guard_lane` (the guard gate-lane.sh runs
# its lane under) and run-lane-steps.sh against a stub `just` and asserts on the process table:
# owner TERM, owner KILL, and a TERM to the shell ABOVE the owner (all `just`
# delivers) leave no survivor; an unknown step is NO VERDICT (rc 2). Its
# negative control — the guard disabled — must leave orphans. ~15 s.
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1350")]
lane-stop-kills-fanout:
    @python3 scripts/check-lane-stop-kills-fanout.py

# Support-status page (tiers, RTOS/RMW/toolchain pins, editions) — version
# strings parsed from nros-sdk-index.toml + rust-toolchain.toml so a pin bump
# moves the page in the same commit.
[private]
[metadata("topic", "ci-tooling")]
support-status:
    @python3 scripts/gen-support-status.py --check

# phase-327 W3 (issue 0368) — no hand-written sudo-apt remedy text in just
# recipes; the [system.*] index class + `nros setup --system` own that text.
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0368")]
[metadata("guideline", "GL-0040")]
sysdep-remedies:
    @bash scripts/check-sysdep-remedies.sh

# A submodule pin may only move FORWARD. Every submodule here keeps linear
# history on its branch, so a bump is a fast-forward to a descendant; a rewind
# silently unships whatever the skipped commits fixed, and `-Subproject commit
# <hex>` is not something a reviewer can order by eye. 2026-08-15: a 24-file
# commit about issue-ID renumbering moved zenoh-pico BACK over a Zephyr
# `socklen_t` build fix, and nothing noticed for seven hours.
# Deliberate rollback: NROS_ALLOW_SUBMODULE_REWIND=1 (and say why).
# Issue 1959 — a workflow job that reaches check-submodule-pins (through
# `just build <lane>`, `just check fast`, ...) runs `pin-baseline.sh provide`
# first. The gate is network-free and fails in CI on a baseline that does not
# resolve; three fixture lanes went red on the night issue 1912 made the
# baseline the tested commit's own, because they had no step.
# The second half: `provide` leaves the commit under test and `origin/main`
# with a merge base, deepening when main moved past the test's commit (main's
# run-matrix 47049902579 lost pairwise to a depth-1 `origin/main` grafted as a
# root). ~1 s, tmpdir repos, with a negative control.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1959")]
workflow-pin-baseline:
    @python3 scripts/check-workflow-pin-baseline.py
    @bash tests/pin-baseline-connect-tests.sh

# Every tier RFC-0061 declares must be RUN by some workflow. Two of four were
# invoked by nothing at all, and a tier nobody runs cannot go red to say so
# (phase-411).
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
[metadata("guideline", "GL-0035")]
tier-has-ci-owner:
    @python3 scripts/check-tier-has-ci-owner.py

# Issue 1500 — a lane that names a gate one of its own steps already runs pays
# for it twice: the gate runner starts each gate as its own `just` process, so
# just's once-per-invocation dependency rule does not reach inside `fast`/
# `build`. `api-parity` ran twice per `just check` / `ci gate` / tier for a
# phase that way, 163 s a run on the 4-vCPU `host-tests` runner.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
[metadata("issue", "docs-1500")]
lane-step-duplicates:
    @python3 scripts/check-lane-step-duplicates.py

# RFC-0087 D5 / phase-420 W8 — a fetch without a digest is the same defect as an
# unpinned submodule, one mechanism over. `check-submodule-pins` can go and ask
# the submodule because a gitlink IS a full commit id; a `GIT_TAG v0.6.1` names
# a ref on someone else's server, and if they move it this tree switches trees
# with NO local diff at all. The two gates partition the surface: gitlink there,
# CMake argument here.
#
# Rejects a short sha (a prefix the REMOTE resolves, not an identity), MD5/SHA1
# (forgeable), and `URL_SHA256` — which is not a CMake option at all, so CMake
# takes it as an unknown keyword and verifies nothing while reading as more
# careful than the correct spelling.
#
# Reports NOTHING TO CHECK with the population searched when a rule has no
# subject, because "the rule holds" and "the rule has no subject" are different
# facts. Buildless, ~0.15 s.
[private]
[metadata("topic", "ci-tooling")]
vendor-fetch-pinned:
    @python3 scripts/check-vendor-fetch-pinned.py

[private]
[metadata("topic", "ci-tooling")]
version-lockstep:
    @./scripts/check-version-lockstep.sh

# RFC-0097 D7 / phase-443 W2 — a release RECORDS its components, and blocks on
# exactly ONE equality. `release-nros.yml` used to assert three versions equal;
# only `NROS_CODEGEN_VERSION` (2 changes, all time) can invalidate a user's
# existing generated code, and it is the only one that may fail a release.
#
# Gated rather than remembered because the retired assertions are two lines each
# and each reads as prudence in isolation, which is how a coupling comes back.
# The manifest's FILENAME is read out of the Rust module that parses it, and the
# R4 rule is a property of every failing path rather than a ban on the two old
# wordings — a reintroduction would be written in new words (the 2026-07-28
# audit's shape). Pure text over one YAML + one Rust file, ~0.05 s.
[group("main")]
[metadata("topic", "ci-tooling")]
release-manifest:
    @python3 scripts/check-release-manifest.py

# phase-413 W2 — a job asserts its runner's labels AFTER `just setup`, never
# before. `runner-doctor.sh` looks for `build/qemu/bin/qemu-system-arm` FIRST
# and `just setup tier2` is what creates it, so doctoring first asks the host
# for what the next step supplies. The defect had three sites, #279 fixed one,
# and the other two were still live months later because nothing was watching —
# which is the whole argument for the gate rather than a third fix.
[group("main")]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0279")]
[metadata("guideline", "GL-0036")]
workflow-doctor-after-setup:
    @python3 scripts/check-workflow-doctor-after-setup.py

[group("main")]
[metadata("topic", "ci-tooling")]
[metadata("guideline", "GL-0040, GL-0124")]
workflow-indexed-apt:
    @python3 scripts/check-workflow-indexed-apt.py

# phase-466 W2 — a job that runs a `just` recipe must OBTAIN `just`. `probe.yml`
# is the one lane that cannot run inside `nano-ros-ci` (it drives `docker run`
# itself), so it is on a bare `ubuntu-latest`, and its first scheduled run died
# in both jobs in under a second on `just: command not found`, exit 127.
#
# This is the one prerequisite the repo cannot assert at RUN time, which is why
# it is static: every precondition we own is written as a `just` recipe, so
# `just doctor` needs `just`. `activate.sh` does warn, one line before the fatal
# error, and calls itself harmless — correctly, since a sourced file cannot know
# whether a recipe follows.
#
# Sibling of `workflow-repo-env` and NOT implied by it: probe.yml DID source the
# environment. The two share one detector (`scripts/lib/workflow_commands.py`),
# so neither can drift toward green on a heredoc or a comment.
#
# Reach includes `.github/actions/*` — `setup-nros-cli` runs `just` and installs
# nothing. Pure YAML + Dockerfile text, no network, no build.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
workflow-just-provisioning:
    @python3 scripts/check-workflow-just-provisioning.py

# issue 1642 — the advisory "try the next stable" lane must stay OUT of the merge
# path. It runs the lint gates under an UNPINNED toolchain, so the day it gated a
# merge it would re-create issue 1447: every pull request blocked on a compiler
# nobody chose. Three properties keep it out, each a one-line edit from lost and
# none of which would fail anything on the day it was lost: `weekly.yml` (job `next-stable`) is
# triggered on `schedule`/`workflow_dispatch` only, it is a separate file from
# `gate.yml` (whose `ci-ok` job is the required `CI` context), and no job in it is
# named `CI` (the ruleset requires that context by bare name). Also checks the
# lane's gate list is still run by gate.yml, and the diagnostic parser against
# the three tools #1536 measured. Pure text, no build, no network.
[private]
[metadata("topic", "ci-tooling")]
[metadata("family", "tool-tests")]
[metadata("issue", "docs-1642")]
next-stable-advisory:
    @python3 scripts/ci/next-stable-delta.py --selftest

# `just lane-health`'s classifier and its lane HARVEST, offline. The report
# itself needs `gh` and the network, so it is a verb and never a gate; what CAN
# be held still is that the harvest reads `.github/workflows/` (and keeps a
# merge_group-only or workflow_run-only workflow out) and that NO SIGNAL /
# NEVER FINISHES / RARELY FINISHES are told apart from a lane that is merely red.
# A broken classifier would print a false all-clear every night.
[private]
[metadata("topic", "gate-meta")]
lane-health-selftest:
    @python3 scripts/ci/lane-health.py --selftest >/dev/null

# issue 1629 — `just queue-timeout`'s verdict logic and the declared timeout
# parse, offline. The live comparison needs gh and the network, so it runs in
# nightly-report; what the fast line can hold still is that the two spellings
# of `check_response_timeout_minutes` in `enable-merge-queue.sh` agree and that
# a lane outgrowing the window (2026-10-02's 73-minute run against 60) FAILS.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1629")]
queue-timeout-selftest:
    @python3 scripts/ci/queue-timeout-agreement.py --selftest >/dev/null

# issue 1158 — `run-matrix.yml`'s stage report must still describe the steps that
# exist. The step->stage map is AUTHORED (the workflow hands `lane-stage.py` a
# copy of its own `- name:` lines), and an authored map drifts the moment a step
# is renamed — silently, and in the safe-looking direction: the tool keeps
# reporting, on a step that no longer runs.
#
# This runs `lane-stage.py --selftest`, which cross-checks the map against the
# workflow in BOTH directions and replays the eight real runs the issue
# tabulates. Pure text + YAML, no network, no build — it passes in a pristine
# worktree, which is the bar for this lane.
#
# issue 1754 — and it replays run 37685900447, whose `check fast` preflight
# failed inside `just ci matrix` with 0 cells run and read `cells ran and
# FAILED`. The fix reads the step runner's per-step markers, through ONE parser
# (`scripts/lib/lane_step_markers.py`) that `nightly-triage.py` shares, so its
# selftest runs here too: the same mislabel there was `just ci matrix-nightly`.
#
# RFC-0114 D13 (phase-585 W2) -- and the per-board collector, which imports
# that classifier: a set-up failure must stay a no-verdict per board too, and a
# coordinate no registry row carries must be refused.
[group("main")]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-1158")]
[metadata("guideline", "GL-0128")]
lane-stage-reporting:
    @python3 scripts/ci/lane-stage.py --selftest
    @python3 scripts/ci/nightly-triage.py --selftest
    @python3 scripts/ci/board-results.py --check

# issue 0933 — a CI step that invokes `just`/`nros`/`west` must source the repo
# environment: `activate.sh` puts the in-tree CLI and toolchains on PATH and
# sources ROS. (`nano_ros_ROOT` is no longer exported — RFC-0103 D6, amended
# 2026-10-12; `nros build` passes it.) `just doctor` enforces this
# for a developer shell; nothing enforced it for a CI step, which is the one
# place the shell is fresh every time.
#
# Pure YAML + regex over `.github/workflows/`, so it belongs in the source-free
# tier. It skips comment prose AND heredoc bodies — both false positives were
# live in the tree (a comment mentioning `nros configure`; a pull-request comment
# whose TEXT tells the author to run `just queue-triage`).
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0933")]
workflow-repo-env:
    @python3 scripts/check-workflow-repo-env.py

# issue 1843 — a step that reaches the repository (`scripts/…`, `just`,
# `./activate.sh`, `uses: ./…`) must run after a checkout. A job starts in an
# EMPTY workspace; `queue-notify.yml` (now `automation.yml` `notify`) had no checkout and ran its triage script
# inside `if "$(… 2>/dev/null)"`, so the missing file read as a verdict of
# UNKNOWN on every run and nothing ever failed. Same command/prose split as
# `workflow-repo-env` (`scripts/lib/workflow_commands.py`).
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1843")]
workflow-checkout-before-repo-path:
    @python3 scripts/check-workflow-checkout-before-repo-path.py

# issue 1843 — `queue-notify`'s two decisions, as pure classifiers: did this
# failed merge-group run carry a failed REQUIRED context (an ejection), and is
# the failing check red across pull requests (INFRA). The first posted
# "Ejected" for every non-required `queue` red; the second had no gate at all.
# phase-567 W5b adds the third: which pull requests a red advisory L3 build
# contained (the merge-group ref chain), and the advisory comment each gets.
[private]
[metadata("topic", "ci-tooling")]
[metadata("family", "tool-tests")]
[metadata("issue", "docs-1843")]
queue-notify-decision:
    @bash scripts/ci/queue-ejected.sh --selftest
    @bash scripts/ci/queue-triage.sh --selftest
    @python3 scripts/ci/queue-batch.py --selftest
    @bash scripts/ci/queue-l3-advisory.sh --selftest

# issue 2469 — live-peer's intermediates release: every root reached and
# reported (a mawk exponent once stopped it after the first), build-script
# executables released, what the cells and probes read kept.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2469")]
release-fixture-intermediates:
    @bash scripts/ci/release-fixture-intermediates.sh

# issues 1081 + 1841 — `just setup` brings play_launch to its recorded pin. A
# DIRTY off-pin submodule is refused in a developer tree (it may be work) and
# discarded in a CI job (`GITHUB_ACTIONS=true`: a persistent self-hosted
# workspace's residue, which refused every L3 job after #2038's pin bump).
# The selftest builds both states in throwaway repositories.
[private]
[metadata("topic", "ci-tooling")]
[metadata("family", "tool-tests")]
[metadata("issue", "docs-1081")]
cli-submodule-sync:
    @bash scripts/lib/sync-cli-submodule.sh --selftest

# A job that can run on a self-hosted runner uses `!cancelled()`, never
# `always()`: `always()` starts the job on a CANCELLED run too, and holds a
# machine someone cancelled the run to free (run-matrix's pairwise job did, twice,
# on 2026-12-02). Hosted aggregators keep `always()`. Static; self-test first.
[private]
[metadata("topic", "ci-tooling")]
[metadata("guideline", "none", "a self-hosted job uses `!cancelled()`; no guideline states it yet")]
workflow-self-hosted-cancel:
    @python3 scripts/check-workflow-self-hosted-cancel.py

# nano-ros is PUBLIC and the self-hosted runners share machines with unrelated
# research work. A self-hosted job reachable from a fork's `pull_request` runs
# contributor code on that hardware. The property held by care alone until
# phase-407 — this makes a `runs-on` typo fail loudly instead of silently.
[private]
[metadata("topic", "ci-tooling")]
workflow-runner-isolation:
    @python3 scripts/check-workflow-runner-isolation.py

# A job with no `timeout-minutes` inherits GitHub's 360 (hosted) or five days
# (self-hosted). One stalled hosted runner held the queue for hours on
# 2026-11-12. Every job in every workflow states a bound, sized from its
# measured longest green run.
[private]
[metadata("topic", "ci-tooling")]
workflow-job-timeouts:
    @python3 scripts/check-workflow-job-timeouts.py

# GitHub #6775 -- a job enabled on an event runs at least one of its checking
# steps there. `test-lane-contracts` ran on every pull request with all its
# test steps conditioned to the merge group, so a PR got a green check that
# had run nothing (issue 1226's shape). Reads each `if:` for the event alone;
# a step that MIGHT run is never a finding.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
[metadata("issue", "#6775")]
[metadata("guideline", "GL-0057")]
workflow-steps-run-on-job-events:
    @python3 scripts/check-workflow-steps-run-on-job-events.py

# The merge queue's self-hosted runners carry `nros-queue` and never
# `nros-qemu`. Only queue-event jobs may request `nros-queue`, and every
# scheduled self-hosted job requests `nros-qemu`, so a scheduled run can never
# hold the runner L3 needs (647 min on 2026-11-12, issue 2497).
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2497")]
queue-runner-label:
    @python3 scripts/check-queue-runner-label.py

# A job with a `sparse-checkout:` holds every in-repo Python file its scripts
# run or import. issues-mirror.yml and automation.yml's board-status went red
# when their scripts began importing scripts/lib/board_gql.py, which neither
# sparse list held; a whole local checkout never shows it.
[private]
[metadata("topic", "ci-tooling")]
[metadata("guideline", "none", "a CI job carries what its scripts need; no guideline states it yet")]
workflow-sparse-imports:
    @python3 scripts/check-workflow-sparse-imports.py

# Issue 1453 — a gate the maintainers DECIDED must gate the merge queue
# (`template-copy-out`, 2026-10-17) still runs on `merge_group`, still feeds the
# required `CI` through a `sibling` line, and is not on `pull_request`.
# `default-gates-run-somewhere` is satisfied by a nightly placement, so moving
# the job back to `schedule` would undo the decision with every gate green —
# issue 1226's shape. The selftest mutates a synthetic workflow each way.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
[metadata("issue", "docs-1453")]
merge-group-gates:
    @python3 scripts/check-merge-group-gates.py

# Every `strategy.matrix` expands to the jobs it says, for every input
# combination: base axes, then exclude, then include, as GitHub does. An
# exclude key that is not a base axis (an include-only matrix: no job at all,
# run 43643673734), a matrix that expands to nothing, and an include that
# re-adds a combination exclude removed are refused. A matrix that reads
# `vars`/`fromJSON`/`needs` is named NOT VERIFIED. The selftest runs first;
# #3865's include-only/exclude shape is its negative control.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-3865")]
workflow-matrix-expansion:
    @python3 scripts/check-workflow-matrix-expansion.py

# phase-535 W8 (RFC-0122 D8/D9) — every `cadence` in board-support.toml names
# a job that keeps it: `merge` a `merge-runtime.yml` that runs on merge_group
# (it is dispatch-only since the 2026-11-12 ruling, so no row may be `merge`),
# `daily` the nightly `platform` job's `just test <platform>` or, for a host
# witness board, run-matrix.yml's scheduled tier 1, `weekly` the probe
# workflow. A cadence no job serves is refused unless
# `.config/cadence-job-baseline.toml` lists it with an issue. Static, no
# fixtures; the selftest runs first on every call as a negative control.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "gate-map")]
cadence-jobs:
    @python3 scripts/check-cadence-jobs.py

# #5208 W11c — the issues mirror's writer and reader agree on one schema:
# the exporter's and the reader's self-tests (header, order, exact keys, empty
# connections, age, a truncated or unknown-schema file refused). Buildless.
# phase-596 W11l — schema 2's parent, sub-issues and board fields, and
# `just issues --status/--phase/--remaining` over a fixture mirror; W11j's
# board plan (what the API does, the UI checklist, what it refuses to rewrite).
[group("checks")]
[metadata("topic", "docs")]
[metadata("issue", "#5208")]
[metadata("guideline", "none", "RFC-0149 D3's issues mirror; no guideline states it yet")]
issues-mirror:
    @python3 scripts/issues/mirror-export.py --self-test
    @python3 scripts/lib/issues_mirror.py
    @python3 scripts/issues.py --self-test
    @python3 scripts/issues/board-create.py --self-test
    @python3 scripts/lib/board_gql.py --self-test
    @python3 scripts/issues/migrate-create.py --self-test
    @python3 scripts/issues/migrate-docs.py --self-test

# phase-489 W6 — the self-hosted fixture lanes build in a tree beside the
# checkout (`scripts/ci/fixture-tree.sh`). Holds the workflow half
# (self-hosted only, never a merge-gating job, every step and upload in the
# tree, every self-hosted `just build` job in it) and runs the script's own
# self-test (every job starts clean, ignored output and an earlier job's
# untracked files included (#5203); tracked edits undone; an unchanged source
# keeps its mtime across a pull).
[group("checks")]
[metadata("topic", "fixtures")]
[metadata("issue", "#5203")]
fixture-tree-persistence:
    @python3 scripts/check-fixture-tree-persistence.py

# #5203 — every job that may run self-hosted asserts, as its FIRST step, that
# its workspace is empty (`_work` is the runner container's own volume). The
# step's one spelling is scripts/lib/fresh_workspace_step.py. Self-test on the
# normal path. Plus the acceptance probe's logic (phase-596 W5,
# runner-isolation-probe.yml): a reused directory is a leak, the same container
# is not ephemeral, another runner is inconclusive, a warm fixture tree is a
# leak. Plus `runner-store.sh --retire`: earlier designs' stores go once unused,
# and only after the user's one-time OK.
# Plus the race-free stop (runner-drain.sh): the loop exits at its drain
# check before registering, and only an IDLE runner's registration is deleted.
[group("checks")]
[metadata("topic", "ci-tooling")]
[metadata("issue", "#5203")]
[metadata("guideline", "none", "RFC-0149 D7's ephemeral runners; no guideline states it yet")]
runner-fresh-workspace:
    @python3 scripts/check-runner-fresh-workspace.py
    @python3 scripts/ci/runner-isolation-probe.py --self-test 2>/dev/null
    @bash tests/runner-store-retire-tests.sh
    @bash tests/runner-drain-tests.sh

[group("checks")]
[metadata("topic", "spellings")]
[metadata("family", "retired-spellings")]
workflow-setup-spelling:
    @python3 scripts/check-workflow-setup-spelling.py

# A hook must leave the repository it guards byte-identical — issues 0986/0988.
#
# The three scripts above build throwaway repos in their selftests, and an
# inherited GIT_DIR overrides BOTH a path argument and `git -C`, so they ran
# against the CALLER's repo instead: `core.bare = true` written into its config,
# a gitlink with an invalid sha staged into its index — by the hook whose job is
# refusing bad submodule pins. Nothing could see it, because the damage does not
# reproduce by hand (an interactive shell has no GIT_DIR) and it is self-masking
# (run 2 dies before reaching the cause).
#
# So this runs them, and the hook, under the environment git actually supplies,
# against a victim repo compared byte for byte including mtimes — which matters
# here beyond correctness: anything that rewrites a tracked file re-stales every
# prebuilt fixture in the tree. No network, no build.
#
# SHELL AND PYTHON since 2026-09-08. The rule is about repository side effects,
# not about bash, and the enumeration read `scripts/**/*.sh` only — so the four
# Python gates that build a repository were outside it, and all four measured
# DIRTY under a hook environment (issue 1229's "Not done here", 0196's shape).
# Measured cost of the widening: 11.9 s -> 14.6 s warm, on this host.
# #6475 -- weight 3: it runs its three probe passes concurrently (issue 2669),
# and the pool counts what a gate runs. Measured on 118 (20 CPUs): 64 s with
# the passes concurrent, 132 s serialized; concurrent is kept and declared.
[private]
[group('cpu:3')]
[metadata("topic", "shell-hygiene")]
[metadata("issue", "docs-0986")]
[metadata("guideline", "GL-0125")]
hook-repo-side-effects:
    @bash scripts/check-hook-repo-side-effects.sh

# Issue 2929 -- an ABSOLUTE `core.hooksPath` (it lives in the config every
# linked worktree shares) made every worktree run the main checkout's
# pre-push hook, two months old, and its refusals read as this checkout's.
# The hook now refuses when the copy running is not the pushing checkout's
# own, naming both and the one-command fix (`just setup-hooks`, which writes
# the relative value). This builds a checkout, an older copy and a bare
# remote, and pushes through each shape. No network; ~1 s.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2929")]
[metadata("guideline", "none", "the hook naming its own copy is a hook property, stated in issue 2929")]
prepush-hook-copy:
    @bash scripts/check/check-prepush-hook-copy.sh

# Issue 2958 -- the pre-push hook refuses a push whose working tree differs
# from the commit it publishes (`scripts/lib/prepush-tree.sh`), because the
# fast gates judge the tree and CI checks out the commit. Ten cases in a
# throwaway repository: an unstaged edit, a staged-only edit, an untracked
# file, an unstaged deletion and `git mv` over an unstaged edit (PR #4821's
# incident) are refused; a clean tree, an ignored file, a push of a commit
# other than HEAD, a tag push and an empty push are not.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2958")]
prepush-tree:
    @bash scripts/check/check-prepush-tree.sh

# Issue 1758 -- a live-peer board job builds once per value of a narrowing key
# it repeats. Both board jobs exported each `KEY=value` line in turn, so a
# repeated key kept only its last value, and the producer's `|`-join was a
# union only for a regex: for `NROS_FIXTURE_ID` it named a row nobody has, and
# the board-ci job stopped in its build every night. The selftest plans the
# ledger's real board-ci narrowing too.
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1758")]
live-peer-board-build:
    @bash scripts/ci/live-peer-board-build.sh selftest

# phase-535 W4 fallout — every leaf a workflow builds with `just <platform>
# build-one` exists, literal or through a matrix list. #3233 deleted two
# Zephyr listener leaves the nightly matrix still named; four nightly jobs
# went red reporting `no example at …` before anything else noticed.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-3233")]
workflow-build-one-paths:
    @python3 scripts/check-workflow-build-one-paths.py

# issue 2278 — every interface package the CLI bundles is one the images'
# ROS install carries (`[prereq.ros-interface-packages]`), so no fixture
# refuses at configure for a package the bundled copy used to stand in for.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2278")]
bundled-interfaces-provisioned:
    @python3 scripts/check/check-bundled-interfaces-provisioned.py

# phase-567 W3 — a release dry run rehearses everything but the publish: the
# only places release-nros.yml may read `inputs.publish` are the `Publish the
# release` step (tag + release) and the `push:` it hands starter-image.yml,
# and the only place starter-image.yml may read `inputs.push` is its `Push`
# step. A job gated on publish (the pre-W3 starter-image shape), a step gated
# elsewhere, or a `run:` branching on it is refused; five negative controls
# run first. ~0.1 s.
[private]
[metadata("topic", "ci-tooling")]
release-rehearsal:
    @python3 scripts/check/check-release-rehearsal.py

# RFC-0148 D1 / phase-595 W1 -- the nightly publishes a commit only when the
# merge queue's ci gate and the installed probe passed it: the selector's
# self-test (both checks, read by job name and event), then that the job name,
# the queue's merge_group trigger and the publisher's refusal are where it
# reads them, so a rename fails here rather than silently every night. Then
# phase-595 W3's pruning rule (the window, never the newest dated nightly,
# never the rolling or a stable tag). ~0.3 s.
[private]
[metadata("topic", "ci-tooling")]
[metadata("guideline", "none", "RFC-0148 D1's nightly selector; no guideline states it yet")]
release-nightly:
    @python3 scripts/release/nightly-select.py --gate
    @python3 scripts/release/prune-nightlies.py --self-test

# RFC-0148 D8 / phase-595 W9 -- a red scheduled release lane gets one infra
# re-run or an issue the same day. The decision's self-test (infra re-run once,
# a verdict never re-run, one issue per lane job, the shared classifier), then
# that lane-triage.yml's trigger names every workflow in LANES and every other
# workflow with a `schedule:` trigger except the plumbing in TRIAGE_EXEMPT
# (#5205), so a new scheduled lane cannot go untriaged. ~0.2 s.
[private]
[metadata("topic", "gate-meta")]
[metadata("issue", "#5205")]
[metadata("guideline", "none", "RFC-0148 D8's lane triage; no guideline states it yet")]
lane-triage:
    @python3 scripts/ci/lane-triage.py --gate

# phase-591 W6 -- `host-tests`' build-tier shards are split by
# `scripts/build/gate-shard.py` from `.config/build-gate-weights.txt`, which
# `scripts/ci/build-gate-weights.py` measures from the shard jobs' own logs.
# Both self-tests: the split covers every gate exactly once whatever the
# weights say, and the measurement parses a real shard log line. ~0.1 s.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "tool-tests")]
build-gate-shards:
    @python3 scripts/build/gate-shard.py --self-test
    @python3 scripts/ci/build-gate-weights.py --self-test

# #6158 -- the advisory red-streak reporter's rule: a streak is 2 consecutive
# completed runs, posted once per state change, the latest marker per job is
# the tracking issue's state, a recovery re-arms it. Its self-test runs on the
# normal path too; this is the buildless, network-free half.
[private]
[metadata("topic", "ci-tooling")]
[metadata("family", "tool-tests")]
[metadata("issue", "#6158")]
[metadata("guideline", "none", "a CI notifier's own rule, not a code convention")]
advisory-streak:
    @python3 scripts/ci/advisory-streak.py --self-test
