# nano-ros gates: cargo
#
# Cargo manifests, lockfiles, workspace shape, and the build-script
# fingerprints that decide what rebuilds.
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

# issues 0320 / 0334 — no build-host absolute paths in tracked code/config.
# A pure grep, so it belongs in the source-free tier (see #337 for what happens
# when a gate here needs more than the index).
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0320")]
[metadata("guideline", "GL-0043")]
absolute-paths:
    @scripts/ci/absolute-path-check.sh

# phase-336 — no build site may NAME a cargo profile: the flag and the artifact
# path both come from `nros dev profile`. The failure this prevents is silent (the
# builder writes one directory, the reader looks in another), which is why it
# is a gate and not a convention.
[private]
[metadata("topic", "spellings")]
build-profile-literals:
    @bash scripts/check-build-profile-literals.sh

# RFC-0070 R1/R3 — the build-cache root derivation.
#
# phase-334 W2.b step 1 replaced `fixtures-target-dir.sh`'s hardcoded
# `$root/build/...` with `nros_build_dir`; step 2 did the same for the
# compile-check / cmake-fixtures / idf-fixtures / west-fixtures writers, their
# staleness probe and their Rust resolvers. Buildless and instant, so it belongs
# in `check-fast`: its whole value is asserting the emitted path is UNCHANGED,
# which is the property that makes "derivation first, paths later" safe.
#
# It also covers the `export -f` make-leaf path, where step 1 shipped a resolver
# that emitted an EMPTY `--target-dir` because it sourced build-root.sh from
# inside a function. An in-process-only assertion could not see that.
[private]
[metadata("topic", "cargo-workspace")]
build-root:
    @bash packages/testing/nros-tests/tests/build_root_derivation.sh

[private]
[metadata("topic", "cargo-workspace")]
build-rs-rerun-paths:
    @python3 scripts/check-build-rs-rerun-paths.py

# issue 0490 — a `cargo:rerun-if-changed` naming a path that does not exist makes
# cargo treat the unit as permanently dirty, so the build script and everything
# above it recompile on every invocation, silently and forever. Found in
# `packages/rmw/cffi/build.rs`, which sits under every image. Self-tests its own
# checker on every run.
# RFC-0087 D2 / phase-420 W2 — the `<build_type>` vocabulary AND the class
# boundary it exists for: a provider, board, entry or bringup may not claim an
# ament build type (a stock colcon would try to install firmware into a prefix),
# and an interface package may not claim a nano-ros one (a ROS 2 node consumes
# its output). Classification is from EVIDENCE — provisions, a sibling
# system.toml, an nros dep, an image-building cmake verb — never a hand list.
#
# A ratchet over scripts/build-type-spelling-baseline.json, because the tree is
# not migrated yet: 301 rows today, which phase-420 W3 empties. A NEW package
# binds immediately, and swapping one violating spelling for another is a new
# violation rather than a grandfathered one. Buildless, ~0.2 s.
[private]
[metadata("topic", "spellings")]
[metadata("family", "retired-spellings")]
[metadata("issue", "docs-0490")]
build-type-spelling:
    @python3 scripts/check-build-type-spelling.py

# RFC-0094 D3 / phase-439 W0 — the routing diff, written BEFORE the feature.
#
# `<build_type>` selects the DRIVER; file presence selects PARTICIPATION.
# Today three sites answer both with file presence: `builder/cargo_root.rs`
# (`Cargo.toml` -> `[workspace] members`), `builder/cmake_root.rs`
# (`CMakeLists.txt` -> `add_subdirectory`) and `cmd/build.rs` (the driver
# choice). The gate pushes every tracked `package.xml` through both rules and
# refuses any package that changes side for a reason D3 does not name.
#
# Exactly one class may change: a dual-file package declaring a cmake type,
# which leaves the cargo members list because cmake drives it. 21 today, and
# 20 of those already carry a reason cargo membership is impossible (their own
# `[workspace]` table) or already waived (`cargo_excluded_entry_dirs`). Plus
# D3's intersection rule — a PARTICIPATING package must carry the file its
# declared driver needs.
#
# NOT a baseline list: a list of paths goes stale the first time a Zephyr leaf
# is added; the rule that generated them does not. The human table is
# `python3 scripts/check/check-package-routing.py --report` — deliberately not
# a recipe parameter, because a parameterised recipe leaves the fast lane
# (`check-gate-lists.py` derives membership from the recipe's shape).
# Buildless, ~0.05 s.
[private]
[metadata("topic", "cargo-workspace")]
package-routing:
    @python3 scripts/check/check-package-routing.py

# Issue 0701 — the OTHER half of ARCHITECTURE §2 clause (a).
#
# `check-feature-contract` enforces "a capability does not GRANT the heap" by
# scanning manifests. Nothing enforced the rest of the same sentence — "emit
# `compile_error!` naming the feature" — so a capability whose gated code calls
# `std::` with no guard passed every gate and failed the USER's build with a
# bare `cannot find crate std`, four frames deep, naming nothing they could act
# on. Two of them shipped that way (`nros-cpp`'s `metadata-mode` and `env`),
# each free-riding on a stricter guard in `nros` until issue 0669's follow-up
# correctly relaxed it.
#
# Lives in the census script because it needs exactly what the census walk
# needs — which cfg gates a given `std::` line — and a second spelling of that
# walk is the antipattern this repo keeps paying for. The counting path is
# untouched; this is a separate mode, with its own `--self-test`.
# issue 1236 / phase-450 W5 — the per-crate `unsafe` census, a shrink-only
# ratchet. `forbid(unsafe_code)` (issue 1221) is a PROPERTY, so it fits the ten
# crates at literal zero and says nothing about the 60-odd that legitimately
# carry unsafe — which is where all of it is. This records DIRECTION instead: a
# new unsafe site should be a decision someone made, not a normal-looking diff
# nobody objected to.
#
# Counts SYNTAX (`unsafe {}` / `fn` / `impl` / `extern` / `trait`) after
# stripping comments and string literals, not the token — a grep is satisfied by
# a rename and counts doc examples. Enumerates from `git ls-files`, NOT
# `cargo metadata`: the root workspace excludes ~130 paths (issue 1217) and
# several are real crates nothing else compiles (issue 1309), so a members-only
# census reports a smaller, cleaner number than the truth — measured, 37 crates
# against 73. Self-tests 13 cases on the normal path. Buildless, 0.3 s.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-0701")]
[metadata("guideline", "GL-0168")]
unsafe-census:
    @python3 scripts/check-unsafe-census.py

[group("ci")]
[metadata("topic", "cargo-workspace")]
capability-flavour-guards:
    @python3 scripts/check-std-census.py --self-test
    @python3 scripts/check-std-census.py --check-guards

# Dependencies follow the layer map. Each crate under `packages/` gets a layer
# from `config/layer-map.toml` (its directory's, or a per-crate override with a
# reason), and every normal or build dependency on another in-tree crate must
# point to the same layer or a lower one. Edges come from `cargo metadata` over
# every workspace and loose package, so no sub-workspace is out of reach. A
# proc-macro runs on the host at build time, so its own dependencies are judged
# from the map's `proc-macro` layer. The upward edges main carried when this
# landed sit in `config/layer-map-ratchet.toml`, each with a tracking issue; the
# list only shrinks. Self-tests 17 cases on the normal path. About 5 s.
[metadata("topic", "cargo-workspace")]
[metadata("guideline", "GL-0016")]
layer-dependencies:
    @python3 scripts/check-layer-dependencies.py --check

# A leaf `.cargo/config.toml` under `packages/` or `tests/` is tracked iff it
# holds content `nros configure` cannot regenerate. `**/.cargo/config.toml` is
# gitignored (most are pure sync output); this is the discrimination the blanket
# rule cannot make. `examples/**` is NOT its business any more — phase-445 W6
# gave that tree the stronger rule below.
[metadata("topic", "cargo-workspace")]
[metadata("guideline", "GL-0078")]
cargo-config-tracked:
    @bash scripts/check-cargo-config-tracked.sh

# phase-445 W6 (RFC-0098 D1) — an example TRACKS nothing under `.cargo/`. Its
# build configuration is generated into `build/<image>/nros-cargo.toml` from the
# one board its `system.toml` names.
[metadata("topic", "cargo-workspace")]
[metadata("guideline", "GL-0044, GL-0056")]
example-cargo-dirs:
    @python3 scripts/check-example-cargo-dirs.py

# Issue 2085 (RFC-0085 amended) — every example is copy-out, workspaces too, so
# no tracked example manifest reaches a crate by a `path` that leaves
# `examples/`. It names the crate (`version = "*"`) and `nros configure` writes the
# patch. The script runs its own negative control first, every time; the 24
# workspace manifests main carried before this gate each tripped it.
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-2085")]
example-path-deps:
    @python3 scripts/check-example-path-deps.py

# phase-517 W8 (RFC-0098 amendment, accepted 2026-10-26) — a message `<depend>`
# is one edit for Rust too: `nros configure` writes the `# nros-managed` path row, so
# no tracked manifest hand-writes an untagged path row into `generated/`.
[metadata("topic", "cargo-workspace")]
managed-msg-deps:
    @python3 scripts/check-managed-msg-deps.py

# phase-445 W6 (RFC-0098 D9) — a workspace is a directory of packages with no
# root `Cargo.toml` / `CMakeLists.txt`. A single-package example under
# `examples/templates/` is exempt by SHAPE (a `package.xml` at its root).
[metadata("topic", "cargo-workspace")]
[metadata("guideline", "GL-0056")]
workspace-root-build-files:
    @python3 scripts/check-workspace-root-build-files.py

# issue 1509 (phase-477 W4) — a node package names no platform and no RMW in
# CODE (comments stripped); the platform seam is the `*_entry` package and the
# declaration is the bringup. Reads tracked files only (~0.1 s); ratcheted
# exceptions in `.config/node-package-invariance-baseline.txt`.
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1509")]
node-package-invariance:
    @python3 scripts/check-node-package-invariance.py

# phase-531 W2 (RFC-0121 D2/D7) — a tracked `system.toml` lives only in a
# bringup package, never beside a `Cargo.toml` / `CMakeLists.txt`. A ratchet
# over phase-531 W1's measured sites
# (`.config/system-toml-in-bringup-baseline.txt`) that may only shrink.
[metadata("topic", "cargo-workspace")]
system-toml-in-bringup:
    @python3 scripts/check-system-toml-in-bringup.py

# issue 2587 (RFC-0024 §5) — a `system.toml` is read through ONE reader,
# `nros_system_include`, which expands its `include = [..]` fragments. Refuses
# a non-test Rust `fs::read_to_string` of the file around it, and (until the
# Python check scripts read it expanded) a tracked `system.toml` using
# `include`. Buildless; selftest on the normal path.
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-2587")]
system-toml-one-reader:
    @python3 scripts/check/check-system-toml-one-reader.py

# phase-531 W2 (RFC-0121 D1/D7) — a node package's `Cargo.toml` names no
# `<pkg>_nros_selection` crate and no `nros-board-*` crate; the generated entry
# names the board. Same shrink-only ratchet
# (`.config/node-package-selection-free-baseline.txt`).
[metadata("topic", "cargo-workspace")]
node-package-selection-free:
    @python3 scripts/check-node-package-selection-free.py

# issue 1366 (RFC-0098 D9) — the ON-DISK half of the rule above. The root that
# takes a build down is the one phase-383 W3.a GENERATED: it is gitignored, so
# the tracked-file gate cannot see it, and it sits in every checkout that ran
# the pre-phase-445 builder while being absent from a clone. A member of it that
# no tracked directory and no generator provides makes cargo refuse to LOAD the
# workspace, at MANIFEST PARSE — which is what stopped `build-test-fixtures
# lane=linux`.
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1366")]
[metadata("guideline", "GL-0056")]
example-workspace-members:
    @python3 scripts/check-example-workspace-members.py

# issue 1515 (phase-470 W3) — the POSITIVE half of the two above. They forbid a
# root build file; something still has to SAY the directory is a workspace root,
# or `detect_workspace_root` falls through to its `.git` rung and answers with
# the nano-ros checkout (and a copied-out tree, having no `.git`, gets a refusal).
# Subject: every tracked `system.toml` with no package manifest beside it — a
# BRINGUP by `leaf_system::is_package_dir` — repo-wide, not a path list.
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1515")]
bringup-workspace-root:
    @python3 scripts/check-bringup-workspace-root.py

# issue 0820 — a cmake custom command that RUNS cargo must carry a `DEPFILE`.
#
# `add_custom_command(OUTPUT ...)` rebuilds only when an input it NAMES is newer
# than the output, and cargo's inputs are a graph over the workspace. Every
# hand-written `DEPENDS` here approximated that graph and every one of them was
# wrong the same way — it named the crate's own files and no nano-ros Rust — so
# the artifact came out NEWER than its sources holding older code, and nothing
# in the graph could notice. That is the museum binary 0820 reported, and it is
# indistinguishable from a runtime bug until someone wipes the directory.
#
# Cargo already writes the exact answer beside the artifact (`<artifact>.d`,
# Makefile format), which is the shape `DEPFILE` consumes. Three commands in
# this tree run cargo; two of them had no depfile when this gate landed, and
# both survived the issue's own 2026-09-01 sweep because that sweep classified
# FILES ("codegen") rather than commands. Hence a per-command predicate.
#
# Buildless — pure source analysis over the tracked cmake files, milliseconds.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0820")]
cargo-custom-command-depfile:
    @python3 scripts/check-cargo-custom-command-depfile.py

# issue 0359/0378, phase-485 W4 (RFC-0104 D9) — the `--locked` PATH shim is
# RETIRED: a seeded leaf lock is checked by `nros build` after resolution, and
# each locked root's lock is held to the pin set by `check-cargo-registry-pins`.
# This holds the retirement (no shim, the variable named nowhere outside docs/)
# and that the closed-root builds pass `--locked` themselves. Buildless.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0359")]
cargo-locked:
    @python3 scripts/check/check-cargo-locked.py

# issue 1307 — no outer `--locked` reaches a BUILD SCRIPT's nested cargo
# (`Command::new(env::var_os("CARGO"))` runs the real binary; the PATH shim
# that injected it everywhere else is retired, phase-485 W4). The size probe did, and injected a
# `[patch.crates-io] libc` the root lock cannot match, so EVERY NuttX build
# appended a `[[patch.unused]]` block to the root `Cargo.lock`.
#
# `--locked` alone is not the fix (measured: `cannot update the lock file …
# because --locked was passed`, and `find_dep_rlib` has no fallback by design —
# issue 0464), so the rule is "non-resolving subcommand, or lock discipline".
# Which subcommands count as non-resolving is MEASURED, with `metadata` without
# `--no-deps` as the negative control. Source-only, ~0.4 s; self-tests the
# detector, the sanctioned spellings, and the brace-masking that keeps one
# function from absorbing its neighbour's `--locked`.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1307")]
nested-cargo-lock-discipline:
    @python3 scripts/check/check-nested-cargo-lock-discipline.py

# Issue 2962 -- no library crate chooses portable-atomic's backend on a
# CAS-less target. portable-atomic refuses `critical-section` and
# `unsafe-assume-*` together, and four libraries chose single-core by target
# cfg, so every Rust image on rpi-pico-w-zephyr (thumbv6m) failed beside the
# `zephyr` crate's `critical-section`. The image root chooses: the `zephyr`
# crate, `nros-c`'s `critical-section` capability, or a board crate. Source
# only, ~0.3 s; self-tests every spelling (target-scoped dep, renamed dep,
# `[features]` forward, `?/`), and on 2026-11-25's main it finds the four.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-2962")]
[metadata("guideline", "none", "the image root picks portable-atomic's backend; no guideline states it yet")]
portable-atomic-backend:
    @python3 scripts/check/check-portable-atomic-backend.py

# phase-559 W10 — a cargo run from INSIDE a build (every `build.rs`, and every
# in-repo crate reachable as a build-dependency, DERIVED from the manifests)
# goes through `nros_sizes_build::nested_cargo()`. That helper drops
# CARGO_BUILD_BUILD_DIR, a lock the outer build holds while it waits on the
# build script. A nested `cargo build` that inherits it deadlocks with no error;
# the metadata probe hung 3 h on exactly that. Buildless. The real-cargo half
# is `shared-build-dir`'s `nested` scenario.
[private]
[metadata("topic", "cargo-workspace")]
nested-cargo-build-dir:
    @python3 scripts/check/check-nested-cargo-build-dir.py

# A cargo profile defined in BOTH `Cargo.toml` and `.cargo/config.toml` must
# agree. Both are load-bearing — the manifest one applies to the root
# workspace, the config one to the ~48 leaf crates outside it — so editing one
# silently gives half the tree different optimization settings, with no error
# anywhere. Buildless.
[private]
[metadata("topic", "cargo-workspace")]
cargo-profile-mirror:
    @bash scripts/check-cargo-profile-mirror.sh

# phase-340 W3 — ONE `--target` spelling for every cargo command cmake emits.
#
# `--target <host-triple>` and no `--target` are different cargo identities on
# the same machine, and they share nothing — not even sccache entries (0 hits /
# 62 misses across the two spellings, measured on a private cold cache). Every
# corrosion target already passes `--target` (corrosion hardcodes it), so
# nano-ros' own cargo custom commands normalise to the explicit spelling and
# `_nros_resolve_rust_target()` is the single answer to "which triple".
#
# The gate configures a NONE-language cmake project against the module in the
# scopes that matter — no Corrosion at all, a toolchain variable, only
# Corrosion's CACHE copy (the phase-155 scope where a PARENT_SCOPE publish did
# not cross `add_subdirectory()`), and nothing at all — and asserts the last one
# FAILS rather than falling back to the implicit spelling. Buildless: no
# compiler, no cargo, no fixtures.
[private]
[metadata("topic", "spellings")]
[metadata("guideline", "GL-0150")]
cargo-target-spelling:
    @bash packages/testing/nros-tests/tests/cargo_target_spelling.sh

# issue 2281 — every `nros_cargo_build()` package of one workspace root gets
# its own `--target-dir`. nros-c and nros-cpp are two cargo invocations that
# unify features differently; in one directory each rebuilt the other's units
# and every `ninja` of a Zephyr C/C++ image relinked with no source change. The
# gate configures a NONE-language project against the Zephyr module and asks
# `_nros_root_cargo_dir()` for both packages, in the default and the shared
# mode. Buildless: no compiler, no cargo, no fixtures.
[private]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2281")]
zephyr-api-cargo-target-dirs:
    @bash packages/testing/nros-tests/tests/zephyr_api_cargo_target_dirs.sh

# issue 0478 — every cc::Build must name the nano-ros cc policy helper
# (the strict diagnostics of 0383, and the clang-only frame-pointer flag gcc
# rejects). Both classes escaped once through an unrouted call site.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0478")]
cc-build-policy:
    @bash scripts/check-cc-build-policy.sh

# Issue 0604 — `packages/cli/cli-source-dirs.txt` must equal cargo's resolve.
#
# That file IS the CLI freshness closure: `source_stamp.rs` hashes `packages/cli`
# plus the dirs it names, and every fixture in the repo keys on the resulting
# verdict. It replaced a textual `path = "…"` walk that was wrong in both
# directions at once (23 dirs where cargo resolves 8) — blind to
# `workspace = true` deps, so edits to `nros-core`/`nros-rmw` left the stamp
# FRESH, and blind to `optional = true`, so 17 crates the CLI never compiles
# re-staled it and, through it, every fixture.
#
# The generated file is only as trustworthy as this check: a stale list is a
# silent wrong stamp in whichever direction it drifted.
[group("ci")]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0604")]
[metadata("guideline", "GL-0154")]
cli-source-dirs:
    @python3 scripts/gen-cli-source-dirs.py --check

# Issue 3149 — `packages/cli/cli-embedded-files.txt` must equal the compiler's
# record of what the release `nros` reads: every in-repo non-`.rs` file in its
# dep-info (`nros.d` beside the release binary) -- `include_str!` /
# `include_bytes!` targets and build-script inputs. The source stamp hashes
# each listed file, so a JSON/TOML/C file a closure crate embeds re-stales the
# CLI. A stale list is a silent wrong stamp. Needs a FRESH release build
# (`just setup-cli`); without one it reports NOT VERIFIED. The merge-gating
# `check-cli-tests` job builds it first and runs this inside `cli-tests`.
# Not on the fast line: that line may use only what it builds, and a pristine
# checkout has no release `nros` to compare against.
[group("ci")]
[metadata("tier", "post-build", "needs a fresh release `nros` and its dep-info; `cli-tests` runs it after `setup-nros-cli` builds them, on every event that lane does, and a pristine fast-line checkout builds neither")]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-3149")]
[metadata("guideline", "GL-0053")]
cli-embedded-files:
    @python3 scripts/gen-cli-embedded-files.py --check

# Issue 2441 — `packages/cli/cli-planning-set.txt` must equal cargo's resolve
# plus the reach walk over `nros-cli-core/src`.
#
# That file is the CLI PLANNING set: `nros planning-stamp` hashes it, every
# workspace fixture signature and every `nros configure` stamp key on the
# result. A stale list is a wrong key in whichever direction it drifted: a
# file planning reaches but the list excludes leaves fixtures FRESH over a
# planning change (the issue), a file it lists but no longer reaches restales
# every workspace fixture for nothing. The one authored input, the leaf-verb
# list, is checked by the same walk: a leaf that planning code reaches fails.
[group("ci")]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-2441")]
cli-planning-set:
    @python3 scripts/gen-cli-planning-set.py --check

# Issue 1868 — `config/rust-toolchains.txt` must equal the fold of every tracked
# `rust-toolchain.toml`. The CI image bakes exactly that list, so a pin it
# misses is downloaded from static.rust-lang.org at RUN time inside a
# merge-gating job, where a failed fetch is a red with nothing wrong in the
# change. Buildless: the git index and some regexes.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1868")]
rust-toolchains-list:
    @python3 scripts/gen-rust-toolchains.py --check

# Issue 1578 — `packages/cli/probe-source-dirs.txt` must equal cargo's resolve of
# what a metadata PROBE compiles.
#
# That file is the other half of every sidecar's freshness key: `nros configure`
# hashes the component's sources AND the crates this names, because what a probe
# reports is decided by both. It used to be the component alone, and a change to
# `nros-node`'s `in_place` classifier was measured being reused as "already
# current" -- `in_place: false` in the sidecar against `true` in the source.
#
# A stale list drifts in one of two directions and they cost differently: a
# crate the probe compiles and the list omits is a stale sidecar (an under-size
# when the flag moves the other way); one the list names and no probe compiles
# is a spurious re-probe. The check names which.
[group("ci")]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1578")]
probe-source-dirs:
    @python3 scripts/gen-probe-source-dirs.py --check

# Issue 2840 -- the sizes probe's ORCHESTRATION exclusions are harvested, never
# typed: every `NROS_*` name a workflow, script or justfile assigns that no
# source reaching a probed compile reads
# (`packages/tooling/nros-sizes-build/src/orchestration_knobs.rs`).
#
# The probe keys on every `NROS_*` it is not told to ignore (issue 0528), so an
# orchestration name nobody listed splits it: on 2026-11-24, 22 of 271 probe
# keys on the 118 runner were split per lane, per base commit or per runner.
# Only one direction fails: a table entry a probed compile now READS (issue
# 0528 -- that knob would stop keying the probe). A new script name the table
# lacks only costs a probe directory, so it is a NOTE; failing on it would make
# every change that adds a script variable regenerate this file, and two in one
# merge group would eject each other. Buildless: the git index, the knob
# registry and some regexes, with a self-test first.
[group("ci")]
[metadata("topic", "knobs")]
[metadata("issue", "#5770")]
probe-orchestration-knobs:
    @python3 scripts/gen-probe-orchestration-knobs.py --check

# Issue 2840 -- every feature `nros-sizes-build` drops from the sizes probe's
# key (`SIZE_NEUTRAL_FEATURES`) still changes no probed size. The probe stops
# keying on such a feature, so two images that differ only by it share one
# probe directory and one answer; that is issue 0528's corruption the day the
# feature starts changing a size. This builds `nros` the way the probe does,
# with and without each listed feature, over the seven feature sets the tier-1
# probe tree held a `profile-mode` twin of and one thumbv7m set, and compares
# the `__NROS_SIZE_*` markers through the probe's own reader. Negative control,
# measured: listing `lifecycle-services`, `rosout`, `sim-time` or `param-store`
# fails it (EXECUTOR_SIZE, LIFECYCLE_CTX_SIZE move). 83 s warm on host 118.
[private]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "#5770")]
probe-size-neutral-features:
    #!/usr/bin/env bash
    set -euo pipefail
    . scripts/build/build-root.sh
    root="$(NROS_REPO_ROOT="$PWD" nros_build_root)"
    cargo run -q -p nros-sizes-build --example probe-size-neutral-features -- "$root/size-neutral-features"

# Issue 1018 — every input the CLI source stamp folds must be one the stale-CLI
# refusal can NAME.
#
# The sibling above decides WHICH dirs the stamp watches; this one decides
# whether the refusal built on it can explain itself. The stamp is one FNV fold
# over inputs of different kinds, and one number cannot say which moved, so the
# message used to guess by elimination — "no uncommitted CLI edits, therefore
# your checkout moved, e.g. a branch switch". Issue 1018's stop 2 is a
# contributor who had moved a submodule pin and touched nothing else being told
# exactly that. The refusal was RIGHT (phase-429 measured it: the pin is a CLI
# build input, issue 0561) and its explanation was about a different tree.
#
# So the stamp is folded per input and baked per input, and three places must
# agree: the component seeds, `STAMP_INPUTS`, and the `// ATTRIBUTES:` arms in
# `stale_guard.rs`. Checked in BOTH directions — a list that names a phantom is
# how an authored map drifts toward OK. This is the BUILDLESS half; the
# behavioural one is `stale_guard::attribution_tests`, whose match over the
# labels has no catch-all, so a new input with no perturbation case does not
# even compile.
#
# Every CLI source-stamp input must have an attribution arm in the refusal.
[group("ci")]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1018")]
[metadata("guideline", "GL-0154")]
stale-cli-attribution:
    @python3 scripts/check-stale-cli-attribution.py

# phase-340 W2.d — `--core-only` selects by the derived variant predicate; this
# holds it equivalent to the authored-`target_dir` spelling it replaced, on
# every platform a caller actually passes.
[private]
[metadata("topic", "cargo-workspace")]
core-only-predicate:
    @bash packages/testing/nros-tests/tests/core_only_predicate.sh

# phase-361 W4 — the `std`/`alloc` feature contract (ARCHITECTURE.md §2).
# Six clauses over every crate in `packages/`: `std` implies `alloc` in the
# MANIFEST and nowhere else, the heap gate has one spelling, no `no_std` crate
# defaults to `std`, no declared `std`/`alloc` feature is inert, no `default`
# feature is unreachable from its dep-sites, and exactly one
# `#[global_allocator]` exists (nros-platform's).
#
# Buildless — reads manifests and sources. `--self-test` drives all six over
# synthetic trees and asserts each FIRES on a deliberate reintroduction; it
# found a real violation (`nros-rmw-zenoh-staticlib`) on its first real run,
# which W2.a's hand-sweep had missed.
[group("ci")]
[metadata("topic", "cargo-workspace")]
[metadata("guideline", "GL-0022, GL-0109")]
feature-contract:
    @python3 scripts/check-feature-contract.py

# Phase: crate-version lockstep — every workspace crate shares the release
# version (the bump script edits them atomically). Mirrors the `check.yml`
# version-lockstep step so `just check` ⊇ the CI fast gate (single source of
# truth). Buildless.
# phase-314 W5 — one feature-set SSoT. Every failure this phase fixed was
# SILENT (a hook that applied on one path, an edition hardcoded so a non-humble
# build failed on the wire, capabilities a mixed workspace lost), so drift here
# needs a check rather than a convention. Buildless.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("guideline", "GL-0022")]
feature-set-ssot:
    @./scripts/check-feature-set-ssot.sh

# phase-359 W9 — every matrix platform resolves to exactly ONE std flavour, so a
# lane keyed on the platform cannot mix std and no_std images. Buildless (reads
# board manifests + the registry), so it belongs in the fast tier.
#
# The flavour is DERIVED, never listed: a board is std iff it enables `std` on
# its nros/nros-platform deps, followed through board->board deps. That is how
# NuttX resolves to std — the qemu board enables nothing itself, but the base
# board it links does. `--print` feeds `lane-filter.sh nostd`, so the gate and
# the lane share one derivation.
[group("ci")]
[metadata("topic", "cargo-workspace")]
flavour-lanes:
    @python3 scripts/check-flavour-lanes.py

# Issue 0582 — a place meaning "the host" spelled as a literal triple. Nine
# sites wore this bug; five failed SILENTLY, because `NO_DEFAULT_PATH` turns a
# wrong path into an empty result, a skipped block and a much later failure that
# names neither. Invisible on x86, which is why it survived a year after being
# written down.
[group("main")]
[metadata("topic", "spellings")]
[metadata("family", "retired-spellings")]
[metadata("issue", "docs-0582")]
host-triple-literals:
    @python3 scripts/check-host-triple-literals.py

# Issue 0660 — every `just <recipe>` inside a recipe body must name a real one.
#
# `just` resolves a recipe reference only when the recipe RUNS, so deleting a
# recipe leaves its callers parsing fine and dying on invocation. phase-362 W4
# retired `build-zenohd` and left TWELVE callers dead across three lane files;
# tier 1 stayed green because `ci` runs `test-all` and never touches the
# per-family `native test-*` recipes a developer actually types.
#
# Parses definitions rather than `just --summary`, which omits private recipes —
# bodies call those constantly (`just _count-real-failures`).
[group("ci")]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0660")]
just-recipe-refs:
    @python3 scripts/check-just-recipe-refs.py

# Issue 0359 — leaf `Cargo.lock` files outside the root workspace must keep
# satisfying their own manifests. Nothing ran `--locked` over them, so drift
# grew silently with every manifest edit and a drifted lock pins NOTHING (the
# leaf resolves fresh on every build). Baselined, because 26 are drifted today
# and regenerating them is a supply-chain decision, not a cleanup — the gate
# fails on NEW drift and on a baselined leaf that stops drifting, so the
# backlog can only shrink. ~30s (it resolves each leaf; NOT `--offline`, which
# would conflate a cold cargo cache with real drift).
[private]
[group('needs:submodules')]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0359")]
[metadata("guideline", "GL-0108")]
leaf-lockfiles:
    @bash scripts/check-leaf-lockfiles.sh

# Issues 1428 + 1455 — a generated message crate's IDENTITY: its version, the
# wire types it claims, and the `links` channel it occupies. Four rules, one
# scan, buildless.
#
# `builtin_interfaces` WAS generated three times — each of rcl-interfaces,
# diagnostic-msgs and rosgraph-msgs carried its own flat transitive closure, the
# three Rust sources were byte-identical, and all three declared
# `TYPE_NAME = "builtin_interfaces/msg/Time"`: one type on the wire, three in
# Rust, no conversion between them. phase-465 collapsed the four output trees
# into ONE, so each ament package is emitted once and six crates replace eight.
# Rule 3's baseline is now EMPTY, and what the gate forbids is a SECOND copy of
# any wire type arriving unnoticed — which is how the third `builtin_interfaces`
# arrived.
#
# Collapsing was NOT a codegen change, contrary to what this comment and the
# issue both said until 2026-09-22: one invocation already emits each ament
# package exactly once (`resolve_transitive_dependencies` returns a `HashSet`),
# so one driver package instead of four got six crates with every dep still a
# flat sibling. Decided as RFC-0067 §D5, executed as phase-465, reader-facing
# summary in `packages/interfaces/README.md`. The baseline being a shrink-only
# ratchet is what made that provable: a baselined duplicate that stops
# duplicating fails as STALE, so the six rows had to go in the same commit.
#
# The version rules are the live half. Three of the then-eight tracked generated
# crates predate issue 0394 and carried `version.workspace = true` — the release
# version — and FIVE dep rows across `packages/core`, `packages/rmw` and the
# generated tree pinned it as `version = "0.5.0"`. A path dep's version is still
# a requirement, so `^0.5.0` stops resolving the moment the workspace version
# bumps, and that is resolve-time: it takes every cargo command in the tree. The
# issue reported ONE of those five rows, so the gate reads every tracked
# manifest rather than the interfaces tree (CLAUDE.md's 0196 reach rule).
#
# `#[cfg(test)]` claims are excluded, and that is what keeps the gate useful: of
# the four type names duplicated across crates, two were hand-written fixture
# structs in `mod tests` that are never linked into an image.
#
# Rule 4 (issue 1455) is the THIRD identity axis a `path` dep resolves on, after
# the name and the version: `links`, which is also global to the dependency
# graph. It was derived from the ament package while the committed set is all
# renames, so `nros-builtin-interfaces-clock` shipped
# `nros_msgs_builtin_interfaces` and a consumer's own generated
# `builtin_interfaces` made their shared graph unresolvable — at RESOLVE time,
# so every cargo command in that leaf. The rule reads the crate's OWN
# `[package] name`, not a rename map, because that is what a reader of the
# shipped file can check. A crate with no `links` stays legal, and since
# phase-465 regenerated the set there are none: all six now emit the bounds
# `build.rs` whose channel `links` exists to carry.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-1428")]
message-crate-identity:
    @python3 scripts/check-message-crate-identity.py

# issue 0722 — a manifest is read by whichever workspace claims it, and this
# tree has many roots. A crate no root claims can carry a duplicate key that
# cargo REFUSES, while `cargo metadata` from the repo root stays green.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0722")]
manifests-parse:
    @python3 scripts/check-manifests-parse.py

# A nested workspace's `exclude` needs a matching repo-root exclude, or cargo
# run from INSIDE the excluded leaf dies with "current package believes it's in
# a workspace when it's not" — the west-built zephyr entries are all in this
# shape. phase-331's renames left five root excludes pointing at deleted `ws-*`
# paths and two live leaves unprotected, and nothing caught it: the root
# resolves fine, so the break only shows up in the embedded lane. Pure text, no
# cargo invocation. Buildless.
[private]
[metadata("topic", "cargo-workspace")]
nested-workspace-excludes:
    @python3 scripts/check-nested-workspace-excludes.py

# issue 1217 / phase-451 W3 — the sibling question to the gate above: not "is
# every nested workspace excluded" but "does every exclusion still mean
# something". An exclude line for a deleted directory costs nothing at build
# time, so nothing else ever says so and the list only grows: 36 of 165 named
# directories that did not exist, and `packages/rmw/transport-callbacks` was
# excluded for no reason at all while building clean on the host. The reason is
# DERIVED from the tree (own/ancestor `[workspace]`, tracked `Cargo.lock`,
# pinned `[build] target`, cross-only dep, no Rust target) — a comment is what
# drifted. Four board/platform crates that no manifest fact justifies are
# declared in `.config/workspace-exclude-reasons.txt`, a shrink-only ratchet.
# Self-tests its rules on every run. Buildless.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1217")]
workspace-exclude-list:
    @python3 scripts/check-workspace-exclude-list.py

# Issue 1646 — a Rust `staticlib` never comes out of the sccache cache (its key
# omits the transitive closure, so a build-script C edit served a stale
# `libnros_cpp.a`). Drives the `scripts/bin/rustc-wrapper/sccache` shim with
# fakes, and requires every RUSTC_WRAPPER producer to name it. Plus #5203's
# C/C++ launcher: exported only for the PINNED store sccache, never an older
# one (one hung every compile on 241). Buildless. And #5672: a launcher the
# environment empties is passed as an explicit -D, so a cached one cannot
# outlive the sccache it runs (one real cmake configure per case).
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1646")]
rustc-wrapper-staticlib:
    @python3 scripts/check-rustc-wrapper-staticlib.py
    @bash tests/cmake-sccache-launcher-tests.sh
    @bash tests/cmake-stale-launcher-tests.sh

# issue 2407 -- every road asks cargo for the image's STATICLIB ONLY: cargo
# passes no `-C lto` to a crate that also emits an rlib (nros-cpp's `lib`, every
# generated entry's `rlib`), silently, and the nucleo image was 16 % larger in
# .text for it. Reads each road: every `corrosion_import_crate` passes
# `CRATE_TYPES staticlib`, the zephyr-lang-rust patch rewrites the build command
# to `cargo rustc --crate-type staticlib`, and no PX4 archive build says
# `cargo build -p nros-cpp`. Buildless.
[group("checks")]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-2407")]
staticlib-only-roads:
    @python3 scripts/check-staticlib-only-roads.py

# Phase 251 — forbid `--allow-multiple-definition` in the build system (it lets
# two same-named-but-different functions coexist → wrong-copy hazard). Fails on
# ANY real use — absolute since issue 1664 removed the last one; no allowlist.
# Buildless.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1664")]
no-allow-multiple-def:
    @python3 scripts/check-no-allow-multiple-def.py

[group("check")]
[metadata("topic", "shell-hygiene")]
no-tracked-file-find:
    @./scripts/check-no-tracked-file-find.sh

# issue 1565 — the CORRECTNESS half of the rule above. A walk from the checkout
# root also counts every agent worktree under `.claude/worktrees/` and every
# submodule's tree: measured, 19 copies of a generated header where this tree
# held 1, and 44 contract sidecars against 17 tracked. A committed walk rooted
# there must name `.claude` or go through `scripts/lib/repo_walk.py`, which
# stops at every nested repository. The root is DERIVED per file (show-toplevel,
# `__file__` depth, `justfile_directory()`), never a list of variable names.
[group("check")]
[metadata("topic", "shell-hygiene")]
[metadata("issue", "docs-1565")]
[metadata("guideline", "GL-0042")]
repo-root-walk-scope:
    @python3 scripts/check-repo-root-walk-scope.py

# issue 3121 -- `--base-paths` names the workspace's source roots, and every
# lookup of the workspace's packages goes through the ONE resolver
# (`cmd::ws::package_roots` / `package_root_dirs`, `bringup_dirs`,
# `build::hand_written_entry_dir`). Sites that joined `src` onto the root by
# hand ignored the flag: sync's layout check, the image stage's `<depend>` and
# `entry` lookups, the bringup readers, the census. In non-test Rust under
# packages/cli, every `src` spelling (`.join("src")`, a `"src/` literal, a
# `}/src/` format string) carries `// source-root: <class>` naming why it is
# not a package lookup, from a closed list; a lookup routes through the
# resolver instead. Self-test plants each case first.
[group("check")]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-3121")]
[metadata("guideline", "GL-0050")]
workspace-source-root-lookups:
    @python3 scripts/check-workspace-source-root-lookups.py

# issue 0491 — the sibling rule to the gate above: a `cargo:rerun-if-env-changed`
# on a PATH-valued variable fingerprints the SPELLING of a directory, and one
# directory has a different spelling per example leaf (`relative = true`), from
# `just` (absolute) and unset. Rows sharing one `--target-dir` (phase-340 groups)
# then invalidate each other forever — six FreeRTOS rows rebuilt 6 units on every
# probe, permanently. Self-tests its own classifier on every run.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0491")]
[metadata("guideline", "GL-0152")]
path-env-fingerprints:
    @python3 scripts/check-path-env-fingerprints.py

# issue 2840 (c2) — the fixture lane shares ONE cargo build dir per build class
# across leaves (`NROS_BUILD_CLASS_ROOT`). Cargo names a path package by its
# location, absolute outside the root and root-relative inside it, so that is
# safe on two facts this checks over every rust `[[workspace_fixture]]` leaf:
# a shared crate has one spelling (no symlink, inside no lane leaf), and no two
# roots can write one root unit (each depends on a package of its own leaf, or
# its name and version are unique). Buildless; self-tests its rules first.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "#5770")]
shared-class-premise:
    @python3 scripts/check-shared-class-premise.py

# issue 1570 — the CONTENT side of the same question. A build script that
# compiles sources handed to it in an env LIST (the NuttX image link) must
# declare what the compiler READ — every source and header, via the depfiles
# `nros_cc_flags::header_deps` replays — not the list: watching the list left
# every component/header edit linked into a museum image. Self-testing, and
# fails if it matches nothing.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1570")]
cc-header-deps:
    @python3 scripts/check/check-cc-header-deps.py

# issue 2658 — the TYPES side of the same compiles. The stack-floor walk types
# each indirect call in an image's C from clang's IR of the same TU, built from
# the build's compile commands; cargo writes none, so a bare cc-rs `.compile(`
# left its C untyped and every indirect call in it bound to everything C can
# hold (zenoh-pico alone was 18-21 % of realtime-c's walk).
# `nros_cc_flags::compile_commands::compile` writes each compile's
# `compile_commands.json`; this refuses a bare one, by file:line. Self-testing,
# and fails if it matches nothing.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "#6013")]
cc-compile-commands:
    @python3 scripts/check/check-cc-compile-commands.py

# issue 1280 — the OTHER thing a path-valued variable does wrong. 0491 is about
# how its SPELLING is fingerprinted; this is about the spelling being right at
# all. Every such variable resolves ENV-FIRST, and a linked git worktree
# inherits its parent shell's environment where each of them is an absolute
# path into the checkout that shell activated. Measured live: 24 of them, all
# naming the main checkout, in a session whose purpose was to test a change in
# the worktree. So a worktree build compiled the main checkout's FreeRTOS,
# ThreadX, NuttX, platform sources and public headers; `just nuttx build-riscv-c`
# RECONFIGURED the main checkout's NuttX kernel; and an inherited NROS_REPO_DIR
# sent four `check::build` gates' fixtures into the main checkout's `build/`, so
# those gates ran and measured the wrong tree. Agent sessions work in worktrees
# by default here, so this is the common case.
#
# Env-first still stands where it earns its keep — a path OUTSIDE any nano-ros
# checkout is a real out-of-tree SDK and is kept untouched. The gate drives all
# three rows of the rule through the shell helper, `nros_build_root` AND `just`
# itself against synthetic checkouts, because reading the source would pass an
# implementation that never looks at the filesystem.
[private]
[metadata("topic", "shell-hygiene")]
[metadata("issue", "docs-1280")]
[metadata("guideline", "GL-0126")]
inherited-checkout-paths:
    @python3 scripts/check-inherited-checkout-paths.py

# issue 1336 (which absorbed 1306) — the THIRD thing a linked worktree breaks,
# after 1280's inherited paths: code that models where git keeps its own files.
# `nros-cli-core/build.rs` watched `root.join(".git/index")`, and a worktree's
# `.git` is a FILE (`gitdir: …`), so the path did not exist, the `exists()`
# guard failed OPEN, and the CLI source stamp had NO watch on its one VCS
# input: after a commit `just setup-cli` reported `built:` on every attempt
# while `check cli-fresh` stayed STALE, clearable only by `touch build.rs`.
# Every agent session works in a worktree, so that was the default condition.
#
# Two spellings, both gated: a literal subpath under `.git` (ask
# `rev-parse --git-path` instead), and a `.git` existence test that demands a
# DIRECTORY — `detect_workspace_root` had the second and walked past the real
# root in both a worktree and a submodule. The rule is MEASURED, not asserted:
# the self-test builds a real checkout AND a real linked worktree and looks,
# the `check-hook-repo-side-effects` precedent, because a grep alone would be
# a style rule and the defect survived review in a file that discusses `.git`
# being a file.
[private]
[metadata("topic", "shell-hygiene")]
[metadata("issue", "docs-1336")]
[metadata("guideline", "GL-0127")]
git-dir-layout-assumptions:
    @python3 scripts/check-git-dir-layout-assumptions.py

# issue 1641 — the FOURTH time one rule was fixed where its symptom was seen.
# `$NROS_REPO_DIR` in a linked worktree names the PARENT checkout (it is
# inherited from the shell that spawned the worktree), and each Rust reader that
# used it as given made the worktree act on the parent: 1280 compiled the
# parent's sources, 1510 resolved the parent's SDK root, 1538 certified the
# parent's headers, and 1641 found seven more — one WROTE the central patch file
# into the parent and one emitted path deps that compiled the parent's core crates.
#
# 1641 allowed a read only with a `repo-dir-env-ok: <reason>` beside it. RFC-0103
# D6 (amended 2026-10-12) finished the job: the `nros` binary knows its own SDK
# root and every other reader walks up from its own location, so NO Rust code
# reads the variable any more, and a read — reason or not — now fails. CMake
# too: no CMakeLists / *.cmake reads `$ENV{NROS_REPO_DIR}` / `$ENV{nano_ros_ROOT}`,
# and every copy of the shared leaf root block is byte-identical.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-1641")]
[metadata("guideline", "GL-0045")]
repo-dir-readers:
    @python3 scripts/check-repo-dir-readers.py

# Issue 0336 — a retired submodule path must not survive anywhere that a user or
# a CI job would follow it. RFC-0060's sweep missed scripts/bootstrap.sh, nine
# doc copies and eight workflow refs; this grep would have caught all of them.
# phase-440 W3 — `third-party/` holds TRACKED SUBMODULES and nothing else.
#
# It carried two kinds of thing at once: 20 submodules whose pins are DECISIONS,
# and gitignored provisioning `nros setup` writes. "Pinned source or
# provisioning?" then had no answer from the path, and every consumer that
# walked the directory had to encode the distinction itself. That is the same
# shape that made the box mirror unfixable (issue 1248) — rules telling source
# from build output BY NAME, where the two live together.
#
# `make/` and `ninja/` are gone: both provision into the store and their
# consumers already read it there. One declared exception remains — `ros`, whose
# `[source.rosidl]` dest cannot name the store until W4 — and the list may only
# shrink.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0336")]
[metadata("guideline", "GL-0099, GL-0101")]
third-party-is-submodules:
    @bash scripts/check-third-party-is-submodules.sh

[private]
[metadata("topic", "spellings")]
[metadata("family", "retired-spellings")]
retired-submodule-refs:
    @bash scripts/check-retired-submodule-refs.sh

# Issue 0945 item 1 — the SELF-TEST half of the shared-cargo-dir witness.
#
# The witness itself is a BUILD-time check (it needs an artifact and a build
# dir, so there is nothing for it to look at here) armed by
# `nros_assert_shared_cargo_dir_used()` on every Corrosion leaf that shares.
# What this lane keeps honest is the check's own logic: five fixtures covering
# the healthy state and the four ways the redirect can be dead, including the
# one only the symlink arm can catch. A witness that silently stopped
# witnessing would be the defect it exists to prevent, one level up.
[metadata("topic", "cargo-workspace")]
[metadata("family", "tool-tests")]
[metadata("issue", "docs-0945")]
shared-cargo-dir-witness:
    @bash scripts/check-shared-cargo-dir-used.sh --self-test

# Issue 2222 -- the SELF-TEST of `just gc-shared-cargo`'s folder rule. A shared
# store is live while any leaf links to it, but each build dir adds its own
# Corrosion folder there (`<build>/cargo/<root>_<5 hex>`), so a folder whose
# build dir is gone is only visible one level down; one store grew to 410 GB.
# The GC deletes, so its negative controls are what keep it from deleting the
# wrong thing: an orphan folder in a live store is reported, while a folder a
# live `build.ninja` names, a store whose linking build dir has no
# `build.ninja`, and a store a build file names directly (the NuttX road) are
# left alone. Synthetic tree under `tmp/`, ~0.1 s. Since issue 2676 it also
# covers the metadata probe's shared image roots: one a generated build file
# names stays, an unnamed one and its lock go, and nothing goes while a
# linking build dir cannot be read.
[metadata("topic", "cargo-workspace")]
[metadata("family", "tool-tests")]
[metadata("issue", "docs-2222")]
gc-shared-cargo-selftest:
    @python3 scripts/build/gc-shared-cargo.py --self-test

# Issue 2676 -- the metadata probe's equal workspaces share one generated image
# root, at a path named by its content (`NROS_SHARED_IMAGE_CRATE_ROOT`), and
# several probes generate it at once. Eight parallel script-mode generations of
# one content must leave ONE complete root, byte-equal to a solo run, with no
# staging dir behind; other content gets its own root. No build: a few seconds.
[group('needs:cli')]
[group('needs:cmake')]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-2676")]
shared-image-crate-race:
    @bash scripts/check/check-shared-image-crate-race.sh

# Issue 0570 — the vendored NuttX `libc` fork mirrors NuttX's opaque types as
# byte blobs, but NuttX sizes several of them from Kconfig, so a mirror that is
# too small is a stack smash at every libc call that writes the whole struct
# (#167's `pollfd`, #570's `pthread_attr_t` — both landed on a saved return
# address). Compiles a `sizeof` probe against the configured headers. NOT
# buildless: reports NOT CHECKED, exit 0, on a tree with no configured NuttX or
# no cross compiler, which is why it also runs in the nuttx lane where both
# exist.
# phase-363 W3/W4 — self-test for the one source-signature helper: no type
# filter, build output cannot leak in, deterministic order, dep-info parsed as
# Make syntax, and failures fatal. Hermetic (throwaway git repo in $TMPDIR).
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0570")]
source-manifest:
    @bash scripts/check-source-manifest.sh

# The sibling of `check-submodule-pins`: that one asks whether a pin moved the
# right DIRECTION, this one asks whether the commit it names exists anywhere a
# CLONE can reach.
#
# AGENTS.md's first submodule rule is "push the submodule commit BEFORE the
# superproject pins it", because nothing downstream recovers from getting it
# wrong — every clone and every CI run dies at `git submodule update` with
# `reference is not a tree`, and the offending commit has to be rewritten,
# since a pin cannot point at nothing. The rule was written down and nothing
# enforced it; `git push` will happily publish a gitlink naming a commit that
# exists only in someone's working tree.
#
# NOT on the `check-fast` line, and that is deliberate rather than an
# oversight: that tier is source-free and network-free by contract, while this
# gate's entire job is to ask the REMOTE. A local `cat-file -e` would be free
# and would pass on precisely the one host where the mistake is invisible.
# It runs as its own step on pull requests, and the pre-push hook runs it over
# the pins a push actually MOVES.
#
# Exit 2 (network unavailable) is reported, not swallowed and not treated as a
# failure — "your submodule is unpushed" is a false and very specific
# accusation to make at an offline laptop, and the remedy it implies is wrong.
[group("check")]
[metadata("tier", "live", "gate.yml runs it by name; needs the remote")]
[metadata("topic", "cargo-workspace")]
[metadata("guideline", "GL-0062")]
submodule-commits-reachable:
    #!/usr/bin/env bash
    set -uo pipefail
    source scripts/build/lane-skip.sh
    bash scripts/ci/submodule-commits-reachable.sh
    rc=$?
    # `nros_lane_skip`, NOT `echo … ; exit 0`. A gate that cannot ask its
    # question must report a THIRD verdict, or "nobody checked" is indexed as
    # "nothing wrong" — issue 0658, and `check-lane-skip-protocol` caught
    # exactly that spelling here on the first run.
    if [ "$rc" -eq 2 ]; then
        nros_lane_skip "no network: submodule pins were NOT verified against their remotes"
    fi
    exit "$rc"

# Issue 0550 — a submodule checked out BEHIND the commit the superproject
# records. Not in `check-fast`: drift is a working-copy state, so the index and
# the commit always agree in anything you can push and a source gate could never
# observe it. It runs as the first item of `check-tier-preconditions`, ahead of
# the CLI stamp, because `git submodule update` rewrites source mtimes and would
# re-stale anything cleared before it. Exposed standalone for diagnosis.
[metadata("tier", "verb", "a working-copy precondition, not a gate: the lane preflight runs it for every lane that claims `submodules`, and `check-tier-preconditions` runs it first (issue 2701)")]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0550")]
[metadata("guideline", "GL-0041")]
submodule-drift:
    @bash scripts/check-submodule-drift.sh

# issue 2701 -- the ONE pin classifier (`scripts/lib/pin-drift.sh`):
# check-submodule-drift.sh asks it about each submodule's gitlink, and issue
# 2697's west-project loop asks it about each pinned revision, each with its own
# policy. Its self-test builds scratch repositories for every outcome (ok,
# behind, ahead, diverged, unfetched, a working-tree edit, a shallow clone).
# Buildless, ~0.5 s.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-2701")]
pin-drift:
    @bash scripts/lib/pin-drift.sh

# Issue 2697 -- a provisioned Zephyr workspace whose projects (and the modules
# `zephyr` imports) sit off THIS checkout's west pins: a build there uses a
# kernel the pin does not name, and only the boot banner says so. The same
# classifier as `pin-drift`, its own policy (behind/diverged/unfetched fail,
# ahead warns), never moving the shared workspace. Self-tests first on scratch
# repositories, every run.
[metadata("tier", "verb", "reads the HOST's provisioned Zephyr workspaces; runs as the Zephyr fixture lane's precondition (`_require-owned-provisioned-roots`) and as the gate-lane preflight probe for lanes claiming `zephyr`/`west`")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2697")]
zephyr-pin-drift:
    @python3 scripts/check-zephyr-pin-drift.py

# issue 0560 — a lock whose dependency versions are decided by a SUBMODULE's
# manifest goes stale when the pointer moves, and the two halves are updated by
# different commits. `nros-launch-resolve` sat unbuildable on main that way:
# `--locked` refused the stale pin, and the only consumer is a dependency of the
# ~40-minute fixture lane, so it waited for whoever ran that next.
#
# `cargo metadata --locked --offline` — resolution, not a build, because
# resolution is what breaks. Sub-second, no network, and the leaf set is DERIVED
# from `.gitmodules` rather than listed.
[private]
[metadata("topic", "cargo-workspace")]
[metadata("issue", "docs-0560")]
[metadata("guideline", "GL-0101")]
submodule-pinned-locks:
    @python3 scripts/check-submodule-pinned-locks.py

# Its subject is a moved pin's ANCESTRY, which only the submodule's own history
# can answer, so a checkout with no submodules can only report NOT VERIFIED —
# and `pristine-checkout` (no submodules, a skip is a red) then failed every
# branch that moves a pin. Declared, so that lane leaves it out of scope; every
# lane that claims `submodules` still runs it, and so does the `pre-push` hook.
[private]
[group('needs:submodules')]
[metadata("topic", "cargo-workspace")]
[metadata("guideline", "GL-0098")]
submodule-pins:
    @bash scripts/ci/submodule-pins-check.sh

# phase-344 W7 — RFC-0070 R1 at WORKSPACE scope only. examples/** copy-out
# leaves keep the Cargo/CMake convention and are deliberately exempt.
[private]
[metadata("topic", "cargo-workspace")]
workspace-build-output:
    @bash scripts/check-workspace-build-output.sh

[private]
[group('needs:cli')]
[metadata("topic", "cargo-workspace")]
workspace-order:
    @bash packages/testing/nros-tests/tests/workspace_order_gate.sh

# phase-485 W9 (RFC-0104 D8) — cargo-deny over the Rust pin set: RustSec
# advisories, licences, banned and unknown sources, and duplicate majors
# (reported, not refused). A DEVELOPER lane, not merge-gating: it needs
# `cargo-deny` (`[rust.cargo-tool.deny]`) and the network for the advisory
# database. Runs over the two closed-graph roots, which hold 482 of the 512
# pins. Config and its measured allow-lists: `deny.toml`. Findings that need a
# breaking bump are issues (the first run filed 1805).
[metadata("tier", "manual", "developer lane (phase-485 W9, RFC-0104 D8): needs cargo-deny and the network (RustSec); run by hand, never merge-gating")]
[metadata("topic", "cargo-workspace")]
deny:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v cargo-deny >/dev/null 2>&1; then
        echo "check deny: cargo-deny is not installed. It is pinned as [rust.cargo-tool.deny]" >&2
        echo "  in nros-sdk-index.toml:  cargo install cargo-deny --locked --version <that version>" >&2
        exit 1
    fi
    rc=0
    for m in Cargo.toml packages/cli/Cargo.toml; do
        echo "== cargo deny: $m"
        cargo deny --manifest-path "$m" --config deny.toml --locked check || rc=1
    done
    exit "$rc"

# `just bump-manifest` refreshes every tracked lock that holds
# ros-launch-manifest, except one that reaches it only through another
# repository's pin (nros-launch-resolve, through play_launch): that lock is
# skipped and named. The rule's helper self-tests here: a graph holding a
# bumped manifest follows our pins, a submodule-only graph does not, and no
# answer from cargo refreshes as before. Buildless.
[metadata("topic", "cargo-workspace")]
[metadata("family", "tool-tests")]
[metadata("guideline", "none", "a tool's own rule, not a code convention")]
bump-manifest-lock-rule:
    @python3 scripts/lib/lock_follows_pins.py --self-test
