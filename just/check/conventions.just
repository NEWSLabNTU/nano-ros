# nano-ros gates: conventions
#
# Cross-cutting source conventions that belong to no one subsystem.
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

# Issue 0498 — a sync-owned file a CONCURRENT process reads must be written
# temp + `rename(2)`, never `fs::write` (which truncates to zero, then fills).
# `cmd/ws.rs` already had a private `atomic_write` whose doc called it "the
# discipline every other sync-owned file here uses"; the metadata sidecar one
# directory over had three plain `fs::write` writers and died mid-sweep on an
# empty read. Buildless — greps the guarded function bodies.
[private]
[metadata("topic", "shell-hygiene")]
[metadata("issue", "docs-0498")]
atomic-sync-writes:
    @bash scripts/check-atomic-sync-writes.sh

# Issue 0857 — a `nros::node!` class DECLARES what its cell registries hold.
# Undeclared means `NROS_RUNTIME_MAX_CELL_ENTITIES` (8) per kind, and a
# publisher slot embeds a loan arena: measured with `nm -S` on the prebuilt
# `examples/workspaces/rust` native entries, an undeclared one-service class
# cost 50,824 B of `.bss` against 272 B for a class that declares zero. Also a
# LOWER-BOUND check on the numbers — a declaration under what `register()`
# creates is a boot-time registration error, so it fails here instead. Same
# family as the `entity-slot-costs` / `infra-queryable-counts` budget gates one
# file over, but the subject is the `nros` component runtime, not an RMW pool.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-0857")]
component-entity-bounds:
    @python3 scripts/check-component-entity-bounds.py

# GitHub #7184 -- the gates that read shell (`.sh`, `just` recipes, workflow
# `run:` blocks), as ONE process: each old gate is a rule of this family
# (scripts/check/families/shell-lint.py, run by scripts/check/gate_family.py),
# with its own verdict and nextest id `fast::check::shell-lint#<rule>`. One
# rule alone: `NROS_GATE_UNIT=<rule> just check shell-lint`. Each rule's own
# rationale follows, under its name.
#
# Rule `set-e-bare-assignment`:
# Issue 1249 — a command substitution whose non-zero exit is meant to be
# INSPECTED, written as a bare `var="$(cmd)"` under `set -e`, so the inspection
# never runs and the script dies with no message of its own. Two independent
# instances landed in guard/build infrastructure on ONE DAY (PR #780's
# `workspace-fixtures-build.sh` find, PR #798's `pre-push` `rc=$?`), which is a
# fact about the idiom rather than about either site. Keys on the author's own
# evidence of intent — a `$?` read, or an emptiness test after a command that
# spells "nothing found" as a non-zero exit — never on a bare assignment alone,
# because one whose failure SHOULD abort is correct as written. Buildless,
# source-only, ~0.3 s; self-tests both real cases in both shapes on every run.
#
# Rule `pipefail-sigpipe-assertions`:
# Issue 1077 — under `pipefail`, `… | grep -q X` reports a MATCH as a MISS
# whenever the reader exits before the writer is done: builtin `printf`
# flushes per LINE, `grep -q` stops at the first hit, and the writer's next
# write takes SIGPIPE, whose 141 pipefail then makes the pipeline's status.
# Measured at 2% per call on a 3-line haystack on an IDLE host — which is four
# `check-fast` gates flaking, each wearing a considered assertion message that
# pointed at real code. Fix is `nros_grep_q PAT <<<"$text"` — the 0726 helper
# for the status contract, a HERE-STRING so there is no writer to kill.
# Sibling of `grep-q-error-conflation`, which is about the status and skips any
# line naming `nros_grep_q`; piping INTO the helper has the identical race.
#
# Rule `process-substitution-status`:
# Issue 2424 -- the sibling one construct over: `done < <(producer)` and
# `mapfile -t x < <(producer)` drop the producer's exit status, which neither
# `set -e` nor `pipefail` sees, so a crashing producer reads as an empty
# stream. `fixtures-manifest.py west-overrides` raised for a day that way and
# every Zephyr row built with no overrides. The remedy is `wait $!` as the next
# statement. A RATCHET (`.config/process-substitution-status-baseline.txt`,
# per-file counts that may only fall), not a rewrite: 174 sites when it landed,
# the 9 `python3` producers fixed with it. Buildless, ~0.3 s, self-tests first.
#
# Rule `read-array-substitution`:
# Issue 3092 -- the third sibling: `read -a X <<<"$(producer)"` keeps only the
# producer's FIRST line, so a producer printing one flag per line hands the
# array its first flag. `just ci quick` ran `nextest --cargo-profile` with no
# value that way. Refuses a command substitution written straight into a
# `read -a` here-string unless a `read-a-one-line:` comment states the
# producer's one-line contract. Buildless, ~0.3 s, self-tests first.
#
# Rule `export-f-closure`:
# Issues 0400/0706/0712 — EVERY `export -f` list (scripts/**, the justfile and
# just/**, since issue 1656; each site's own helpers followed too) must close
# over its call graph, or a helper added to an exported function dies
# "<name>: command not found" in the make WORKER and nowhere else. Three times
# now. Supersedes the #0717 gate, which checked one entry point on the reasoning
# that build_root_derivation.sh covered the other — true, but that scenario
# EXECUTES one call path, so a helper on a branch not taken is invisible to it.
#
# Rule `grep-q-error-conflation`:
# Forbid `find` scans for git-tracked files (7m36s -> 0.8s, measured).
# Ratchet: no NEW `grep -q` conditional that reads a tool error as a
# non-match (issue 0726). Existing sites are baselined per file.
#
# Rule `git-grep-status`:
# Issue 1816 — `git grep` exits 1 for "matched nothing" and 128 for "could not
# search" (not a repository; a regex git rejects), and prints nothing on stdout
# for either. 13 of the 14 Python call sites read 128 as "no match", so outside
# a checkout a gate that FORBIDS a spelling searched nothing and said OK
# (`check-deprecated-cmake-names`, now `check-retired-cmake-names`, over a
# `git archive` export). One helper,
# `scripts/lib/git_grep.py`, raises on any other status, and its shell twin
# `nros_git_grep` (`scripts/lib/grep-q.sh`) exits; this keeps a raw
# `["git", …, "grep", …]` literal, or a shell `git grep` in command position,
# from reappearing. Buildless (an AST walk over tracked `.py`, a line scan over
# tracked shell/just/workflow files), ~0.5 s; every run self-tests its own
# patterns AND the helper's two failure modes (outside a repository; a regex
# git rejects).
#
# Rule `history-object-reads`:
# Issue 2442 — CI's history is `--filter=tree:0 --unshallow`: not shallow (so
# the rule above lets it through), but every old tree and blob is on the
# promisor remote, and any git command that reads one fetches it lazily, one
# object per round trip. `toolchain-paths-persist`'s history walk ran past the
# 40-minute nextest cap that way. A git read of OLD trees or blobs (a path
# walk, `--name-status`/`-p` over history, `ls-tree`/`show`/`diff` of a
# non-HEAD revision, `cat-file -p`, `blame`) must go through the bounded
# helper (`scripts/lib/git_history.py` / `git-history.sh`), or be EXEMPT with a
# reason. Reads Python through `ast`, shell in command position only.
# Buildless, ~2 s; self-tests 26 cases plus both helpers' full / shallow /
# partial-clone negative controls on every run.
#
# Rule `ps-zombie-blind`:
# A `ps` scan enumerating process-GROUP membership must exclude zombies — a
# corpse keeps its pgid and, under a PID 1 that never reaps (a GitHub Actions
# container job: `tail -f /dev/null`), never leaves `ps`. Issue 0853: three
# sites had the idiom and all three were wrong.
[group('units')]
[metadata("topic", "shell-hygiene")]
[metadata("family", "shell-lint")]
[metadata("issue", "#7184")]
[metadata("guideline", "GL-0083, GL-0124")]
shell-lint:
    @python3 scripts/check/gate_family.py shell-lint

# eyre's `Context` alias is behind `#[cfg(feature = "anyhow")]` from 0.6.13, so
# code using it compiles only against a graph that resolves 0.6.12.
[private]
[metadata("topic", "spellings")]
eyre-context-alias:
    @bash scripts/check-eyre-context-alias.sh

# GitHub #6786 -- a callback record's release jitter is read only through the
# one helper (`rta::stated_jitter_us`; rt-passes' `fixed_point::timer_model`).
# Refuses `jitter_us.unwrap_or(0)` and `Premised::new(<x>.jitter_us` in the
# non-test sources of nros-orchestration-ir and nros-rt-*, allowlisted by
# function; an unknown jitter read as 0, and a timer release without the
# kernel tick rta charges, were the class. Buildless.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "#6786")]
[metadata("guideline", "GL-0055")]
record-jitter-through-helper:
    @python3 scripts/check/check-record-jitter-through-helper.py

# GitHub #6854 -- shared code executes no semihosting trap: with no semihosting
# host (silicon, or the Thumb trap on an Arm-state core) it faults, and zpico.c
# stopped every FreeRTOS Cortex-R image that way. Diagnostics go through
# `nros_platform_log_write`; the trap belongs to a board package. Buildless.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "#6854")]
[metadata("guideline", "GL-0055")]
semihosting-traps:
    @python3 scripts/check/check-semihosting-traps.py

# GitHub #6820 R7 -- every call into user code inside the executor's hold is
# classified: the calls through a function pointer or a stored closure in
# every non-test module of nros-node's `executor/` and in
# `nros/src/node_runtime.rs` (`run_ticks_for`), each a callback, a tail piece,
# the reaction hook, a chore, outside the hold, or uncharged with its issue.
# A new site fails until it is classified, so the response-time analysis
# never misses one. Buildless: reads that one directory and that file.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "#6820")]
[metadata("guideline", "none", "RFC-0150 S7.R1's charge of the hold; no guideline states it yet")]
hold-user-calls:
    @python3 scripts/check/check-hold-user-calls.py

# String-convention guards (forbidden org / retired-tool refs in user surfaces).
# The `check.yml` step (SSoT).
[private]
[metadata("topic", "spellings")]
string-conventions:
    @scripts/ci/string-conventions-check.sh

# Issue 1097 — every LITERAL in-repo path a recipe names must exist, and carry
# the manifest its tool needs.
#
# The sibling of 0660 one level over: `just` resolves a recipe NAME only when
# the recipe runs, and it never resolves a PATH at all. Two recipes were live
# and dead when this landed, and both were born that way — `xrce
# check-rust-rmw` (`cargo check` in a directory that has never held a
# `Cargo.toml`) and `native test-ros2-shell` (a script phase-16 planned and
# never committed). Both survived by being `[group("debug")]`, on no lane, and
# named by nothing.
#
# Checks the MANIFEST, not just the directory, because the directory was fine:
# cargo walks UP, so the 1097 recipe silently became a full-workspace check
# that covered everything EXCEPT the crate it claimed to.
#
# A recipe's literal paths exist and carry their tool's manifest. Buildless, ~0.2 s.
[group("ci")]
[metadata("topic", "spellings")]
[metadata("issue", "docs-1097")]
just-recipe-paths:
    @python3 scripts/check-just-recipe-paths.py

# Issue 1476 — `git merge-base --is-ancestor` answers NO both when it walked
# the history and found nothing, and when there is no history here to walk. A
# shallow checkout produces the second, and a SELF-HOSTED runner's persistent
# workspace is the nastiest form of it: `git clean -ffdx` removes files and
# never objects, so earlier runs' tips still RESOLVE while the path between
# them is grafted away. `check-roadmap-commit-refs` read that as a verdict and
# stopped tier 2 and the tier-2 nightly with three citations that are on main.
#
# The rule — truncation can only manufacture a false NEGATIVE — was already
# written correctly in `check-play-launch-parser-ref.py` (retired with its
# tool, issue 1413); the second gate to
# need it wrote it again and got half. So there is one spelling
# (`scripts/lib/git_history.py` + its shell twin) and this keeps a third from
# appearing. Reach is what a line can show; honest REPORTING of the unknown
# case is the verdict shape's job, not a regex's. Buildless, ~0.2 s,
# self-tests seven cases on every run.
[private]
[metadata("topic", "shell-hygiene")]
[metadata("issue", "docs-1476")]
[metadata("guideline", "GL-0083")]
ancestry-truncation:
    @python3 scripts/check/check-ancestry-truncation.py

# phase-492 W1 — the C API's `nros_` names, counted down to zero (RFC-0089,
# amended 2026-10-12). Every `nros_`/`NROS_` name a public `nros-c` header
# declares must be classified in `docs/reference/c-api-rename-map.tsv` (renamed,
# or kept as seam / hook / build), and the number still spelled the old way is a
# ratchet that only falls. Buildless, comment-blind, ~0.1 s.
[private]
[metadata("topic", "spellings")]
c-api-nros-names:
    @python3 scripts/check-c-api-nros-names.py

# The rename map's GENERATOR side (issue 2713): every `nros_`/`NROS_` name the
# nros-c headers AND the port seam headers declare is classified in the map.
# `c-api-nros-names` covers the nros-c include tree; this also reaches the seam
# headers the generator reads. The generator keeps every reviewed row, so a
# reviewer's class and the rename history never read as stale. ~0.2 s.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "docs-2713")]
c-rename-map:
    @python3 scripts/gen-c-rename-map.py --check

# phase-492 W1.b — a C name upstream also has takes upstream's CONTRACT, or a
# distinct `rclc_` name (RFC-0089 rule 2). Parity compares names only, so W1
# adopted sixteen spelling matches with a different arity or callback; this
# compares signatures against the committed humble snapshot
# (`docs/reference/upstream-c-signatures.tsv`) with a reviewed list of ruled
# deviations. Buildless, ~0.2 s.
[private]
[metadata("topic", "spellings")]
c-api-upstream-signatures:
    @python3 scripts/check-c-api-upstream-signatures.py

# phase-492 — the C API's public headers (every `rcl*/` / `rclc*/` /
# `rosidl_runtime_c/` path; `nros/` is internal) compile with
# `-ffreestanding -nostdinc`, so a part with no libc can include them. All 51
# upstream-path headers needed <stdio.h> or <string.h> before this. Buildless,
# with a negative control; ~1 s.
[private]
[metadata("topic", "spellings")]
c-api-freestanding-headers:
    @bash scripts/check-c-api-freestanding-headers.sh

# phase-492 / phase-499 — user-facing C and C++ (example sources, ```c/```cpp
# blocks in the book outside porting/) use only upstream's surface: no
# internal <nros/*.h> / <nros/*.hpp> include (the set is derived from nros-c's
# and nros-cpp's include/nros/, so port-seam headers owned by other packages
# stay legal by construction), and no nros_app_main / NROS_APP_MAIN_REGISTER
# in code -- the program writes `main` (RFC-0089 amendment 2026-10-13).
# Self-tested on every run; ~0.3 s.
[private]
[metadata("topic", "spellings")]
user-surface:
    @python3 scripts/check-user-surface.py

# issue 1386 — `node_ref_is_live(node_ref_of(node))` mints a reference from the
# node and compares it against the counter it was just read from, so it is
# CONSTANT TRUE. Four sites wrote that independently, and behind three of them
# sat a `RCLC_RET_STALE_NODE` arm no caller could ever obtain — one of them
# documented in a `# Returns` block. The fourth had no return code, so it
# produced no evidence at all and the issue's own measurement missed it.
#
# A reviewer cannot catch this by eye (it reads exactly like a guard) and no
# test can: a tautology satisfies every assertion that expects `true`. The
# generation mechanism has ONE legitimate shape — a reference the entity STORED
# at creation, compared later — which this does not touch. Source-only, ~0.3 s;
# self-tests its pattern on every run, three positive and six negative cases,
# including the comments that record the retired shape.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "docs-1386")]
node-ref-fresh-mint:
    @python3 scripts/check-node-ref-fresh-mint.py

# GitHub #7184 -- the gates that refuse a retired name, or a hand-written
# literal that has one owner, in the tracked tree, as ONE process: each old
# gate is a rule of this family (scripts/check/families/retired-spellings.py,
# run by scripts/check/gate_family.py), with its own verdict and nextest id
# `fast::check::retired-spellings#<rule>`. One rule alone:
# `NROS_GATE_UNIT=<rule> just check retired-spellings`. `cli-old-spellings`
# stays its own recipe (it needs the CLI; see the family module). Each rule's
# own rationale follows, under its name.
#
# Rule `retired-cmake-names`:
# phase-484 W8 — cmake's `NANO_ROS_*` names are retired (each a configure error
# naming its `NROS_*` replacement, `cmake/NanoRosRetiredNames.cmake`). No
# tracked file outside that error table, the history record and a few named
# exemptions names one — or one of the retired internal prefixes.
# Buildless, ~0.3 s; self-tests its pattern and its exemptions on each run.
#
# Rule `retired-runtime-aliases`:
# phase-484 W8c — the runtime aliases `ZENOH_LOCATOR` / `ZENOH_MODE` are
# retired (both hosted readers REFUSE a set one, from ONE table in
# `packages/api/nros/src/retired_env.rs`) and so is `nros::main!(board = X)`
# (a `compile_error!`). This keeps a READ of either alias, or a Form 2 call,
# from coming back anywhere outside that table and the one verdict fixture
# that proves the refusal. Buildless, ~0.3 s; self-tests every shape each run.
#
# Rule `retired-store-vars`:
# phase-484 W1 (RFC-0103 D6) — the nano-ros store root has ONE variable,
# `NROS_HOME`. `NROS_STORE` (read by the CLI first) and `NROS_SDK_STORE` (read
# by cmake's cross toolchain and the riscv64 helpers, which ignored NROS_HOME)
# let one host resolve two stores (issue 1767); both are retired and refused.
# This keeps a READ of either from coming back outside the refusal sites.
# Buildless, ~0.3 s; self-tests every read shape on each run.
#
# Rule `retired-knob-spellings`:
# phase-484 W8 (RFC-0103 D2b) — the 32 `legacy` spellings in `knobs.toml` are
# RETIRED: every reader refuses one that is set. This keeps any ENV reader or
# writer (a Rust literal / `knob()` / `rerun-if-env-changed`, a cargo `[env]` or
# `[image] env` row, cmake `ENV{}` / `_nros_knob_env(`, a shell `export` or
# `X=` prefix, a workflow `env:` row, Python `os.environ`, a documented command)
# from naming one. The same words stay legal as the shim's C MACRO names, which
# is why the rule is about env USE and not about the word. Buildless, ~1 s;
# self-tests every shape both ways on each run.
#
# Rule `retired-platform-clock-symbols`:
# Issue 0555 — `nros_platform_clock_{ms,us}` are `static inline` wrappers in
# `nros/platform.h` now (RFC-0073), so the header IS the definition. The rename
# broke four consumers in a row, each visible only after the previous cleared
# (#541, upstream 5dc2fa869, #547, #548), and #548 asked for this gate by name.
# Two arms: a use with the header out of scope, and a hand-written `extern`
# declaration — which compiles and then fails at link. Buildless.
#
# Rule `retired-submodule-refs`:
# (no comment on the old recipe)
#
# Rule `retired-cmake-keywords`:
# issue 1033 — a RETIRED cmake API keyword must survive in no caller.
#
# Our verbs retire a keyword by keeping it PARSED and raising a FATAL_ERROR
# naming the replacement, so an old caller fails loudly instead of having the
# keyword fall into UNPARSED_ARGUMENTS and become source files nobody can find.
# Right shape, but it only fires when somebody CONFIGURES the caller — and the
# six standalone `examples/zephyr/cpp` leaves are configured by no lane a pull
# request runs. phase-412 retired `ENTITIES`, migrated the six workspace
# packages and missed those six, so all of them (and the 19 fixture rows over
# them, across all three RMWs, since the error precedes the RMW) could not
# configure on main and nothing said so. The retirement is a good mechanism
# reporting to nobody; this is the reader.
#
# The retired set is DISCOVERED from the cmake sources, so the next retirement
# arms this gate by itself — and a retirement whose wording it cannot attribute
# is now a FAILURE (issue 1554: moving the ENTITIES refusal to `${_call}: …`
# silently dropped that keyword while HOST/MODEL kept the gate green).
# Issue 1554 also moved the exemption from `cmake/` WHOLESALE to the tombstone
# FUNCTION: three message() remedies in cmake/ told readers to write ENTITIES
# for 24 days, and a tombstone's remedy may name only keywords its verb accepts.
#
# Rule `book-retired-names`:
# Every knob, statement and env row lists the spellings it retired; a build
# refuses most of them, so a reader who copies one from the book gets an error.
# After the phase-581 renames the book still taught `buffer_size` under
# `[knobs.xrce]` and three retired `ZENOH_TLS_*` variables as current. This
# reads the retired set from the knob registry and fails on any page outside
# `migrating/` that names one without saying it is retired. Buildless.
#
# Rule `user-text-dev-verbs`:
# phase-542 W3 (RFC-0117 D3, RFC-0124 D8) - a build tool may CALL a dev-tier
# verb; user-facing text never has one typed or told. Refuses advice-shaped
# cmake message() text and CLI strings, and every dev verb in user-tree
# READMEs, templates and Kconfig help. A gap with no user-tier verb yet carries
# `dev-verb-advice-ok: issue NNNN`, which needs a tracked OPEN issue.
# Buildless; self-tests on each run.
#
# Rule `ros-env-spelling`:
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
#
# Rule `workflow-setup-spelling`:
# (no comment on the old recipe)
#
# Rule `build-type-spelling`:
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
#
# Rule `host-triple-literals`:
# Issue 0582 — a place meaning "the host" spelled as a literal triple. Nine
# sites wore this bug; five failed SILENTLY, because `NO_DEFAULT_PATH` turns a
# wrong path into an empty result, a skipped block and a much later failure that
# names neither. Invisible on x86, which is why it survived a year after being
# written down.
#
# Rule `readiness-marker-literals`:
# Issue 0481 — a readiness grep naming an AMBIGUOUS literal waits out its whole
# timeout in silence and still passes. Buildless: reads sources only.
#
# Rule `artifact-path-literals`:
# phase-484 W6b (RFC-0103 D7) — where a cargo-built artifact lands
# (`libnros_{c,cpp}.a`, the per-build `nros-{c,cpp}-generated/` headers) is ONE
# function, `nros_build_paths::artifact`, joined with cargo's own target dir;
# cmake / shell / make ask `nros locate artifact`. A `<root>/target/...`
# spelling is right only until something sets CARGO_TARGET_DIR. This refuses a
# new one in code (comments are prose) and reports a stale allowlist entry.
# Buildless, ~0.2 s; self-tests its matcher on each run.
#
# Rule `cmake-build-dir-literals`:
# Issue 2702 — where `nros build` puts a cmake configure is ONE function,
# `cmake_coordinate`; a fixture row states the result once and a test asks the
# row. When the coordinate gained the image, the copies spelled by hand kept
# the old layout and failed as "not built". This refuses a literal
# `build/<platform>-…/cmake` in code outside the function, the rows and the
# tests that assert the layout itself. Buildless; self-tests its matcher.
#
# Rule `harness-qemu-literals`:
# (no comment on the old recipe)
#
# Rule `host-tool-path-literals`:
# issue 1850 (RFC-0103 D4) — the in-tree `nros` and `nros-launch-resolve` are
# each found by ONE resolver: `nros_cli_bin` (`--checkout-only` for a gate
# precondition: this checkout's CLI or nothing, never PATH/store — issue 1280's
# class) and `nros locate tool nros-launch-resolve` behind
# `nros_launch_resolve_bin`. This refuses the binary's path spelled in code
# under just/, scripts/, tests/ (comments are prose; the definitions carry a
# `host-tool-path-ok:` marker) and reports a stale allowlist entry. Buildless,
# ~0.2 s; self-tests its matcher (a re-added literal must fail) on each run.
#
# Rule `hand-switch-rules`:
# GitHub #7365 — a switch knob is read in build code by one reader,
# `nros_zephyr_build::Knob::stated_switch` (or `knob_switch` on a raw value).
# Three build scripts read `false`/`off`/`N` as ON by a rule of their own, and
# two helpers read registry spellings as OFF. This refuses a `truthy` rule, a
# `!= "0" &&` chain or an alternation of switch spellings in a `build.rs` or a
# `*-build/src/` helper. Buildless; self-tests its matcher on each run.
[group('units')]
[metadata("topic", "spellings")]
[metadata("family", "retired-spellings")]
[metadata("issue", "#7184")]
[metadata("guideline", "GL-0031, GL-0051")]
retired-spellings:
    @python3 scripts/check/gate_family.py retired-spellings

# phase-484 W3 (RFC-0103 D5) — every `[source.*]` row that names a `submodule`
# states its pin (`git` + `ref`), so the pin can be read without a checkout: an
# installed SDK root clones from it, and the store keys a tree by its sha. Issue
# 0602 removed those keys once because nothing compared them with git; this
# holds `ref` == the staged gitlink and `git` == the `.gitmodules` URL. A
# submodule bump runs `python3 scripts/check/check-source-refs.py --write`.
# Buildless, ~0.1 s; self-tests its row rewriter on each run.
[private]
[metadata("topic", "spellings")]
source-refs:
    @python3 scripts/check/check-source-refs.py

# phase-485 W1/W2 (RFC-0104 D2/D3) — ONE Rust registry pin set: `[rust]
# registry_pins` holds one version per semver-compatible range, each
# `[rust] locked_roots` lock is a subset of it, and a `Cargo.lock` is tracked
# iff its directory is a locked root. `nros update` writes the pin set; this
# reads it. Buildless, ~0.2 s; self-tests both set checks on each run.
[private]
[metadata("topic", "spellings")]
[metadata("guideline", "GL-0108, GL-0153")]
cargo-registry-pins:
    @python3 scripts/check/check-cargo-registry-pins.py

# phase-484 W3c (RFC-0103 D4/D5) — a `[source.*]` row with `location = "store"`
# is store-first: readers LOCATE it (env > local edit > store > checkout). A
# reader that spells its checkout path builds the checkout's copy even when the
# store holds the pin, or nothing in a worktree with the submodule uninitialised.
# This refuses the spelling outside a reasoned allowlist (no-CLI fallbacks,
# messages, dev audits) and reports a stale allowlist entry. Buildless, ~0.2 s.
[private]
[metadata("topic", "spellings")]
store-source-readers:
    @python3 scripts/check/check-store-source-readers.py

# Issue 1851 — which QEMU binary runs is ONE ladder (QEMU_SYSTEM_<ARCH>,
# build/qemu, the pinned store copy, PATH): `nros_qemu_bin` in
# scripts/lib/qemu-bin.sh, `nros_tests::qemu::qemu_system_cmd` in Rust. This
# refuses a `qemu-system-*` launched or probed by bare name in code.
# Buildless, ~0.2 s; self-tests its matcher on each run.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "docs-1851")]
[metadata("guideline", "GL-0033")]
qemu-one-ladder:
    @python3 scripts/check/check-qemu-one-ladder.py

# phase-528 W5 — the test harness boots a QEMU guest through `nros run --plan`,
# so no `qemu-system-` literal is left in `packages/testing/nros-tests/src/`
# outside comments: a boot states plan args, a probe asks
# `nros_qemu_ladder::system_exe`. Buildless, ~0.1 s; self-tests its matcher.
# A component package's project() is its package.xml <name>: the build names
# the component's symbols from PROJECT_NAME and the metadata probe from
# package.xml, so a mismatch made the probe's link fail
# (`__nros_c_component_<pkg>_create`). `nros_package_symbol` refuses it at
# configure; this says so before anything configures. Buildless, ~0.2 s;
# self-tests its matcher.
[private]
[metadata("topic", "spellings")]
project-name-matches-package:
    @python3 scripts/check/check-project-name-matches-package.py

# issue 2463 — a workspace fixture row's road (cargo or cmake) is one
# decision with a bash spelling (`nros_ws_row_road`, the fixture build) and a
# Python one (`row_road` in `workspace-fixture-units.py`, the unit grouping). The bash copy once
# broke every row with no `builder`, and no gate noticed because `ci gate`
# builds no fixture. This runs every manifest row, plus a fixed table of each
# shape, through both. Buildless, ~0.4 s; self-tests with a twin that
# disagrees.
#
# Issue 3163 added the stamp-dir half, which compares each row's stamp dir with
# its artifact root. A generated cmake image's build dir is asked of the CLI,
# so with no CLI those rows name neither and the gate records NOT VERIFIED.
# Under the gate harness that is a failure, so the gate needs the CLI and a
# lane without it (`pristine`) does not run it.
[private]
[group('needs:cli')]
[metadata("topic", "spellings")]
[metadata("issue", "docs-2463")]
workspace-fixture-road:
    @python3 scripts/check/check-workspace-fixture-road.py

# issue 2468 — what builds beside the in-tree CLI (the runner and command
# packages) is ONE list, scripts/lib/cli-companion-packages.txt, read by
# `just setup-cli` and `scripts/bootstrap.sh`. The two had drifted, and the
# book's `just`-free checkout road could not `nros run`. This refuses a reader
# that spells a listed manifest itself, a by-hand block in contributing.md that
# misses a line, and a runner/command package (`<nano_ros_provides
# kind="runner"|"command">`, outside test fixtures) whose workspace is not
# listed. Buildless, ~0.2 s; self-tests both directions on each run.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "docs-2468")]
cli-companion-packages:
    @python3 scripts/check/check-cli-companion-packages.py

# phase-484 W4d — a cmake board module (`cmake/board/nano-ros-board-<x>.cmake`)
# is claimed by exactly one board descriptor's `cmake_module`, and every claim
# names an existing file. `nros build` emits the descriptor's module rather
# than the alias an image authored, so the map must be total and exact.
# Buildless, ~0.1 s; self-tests its parser on each run.
[private]
[metadata("topic", "spellings")]
board-cmake-module:
    @python3 scripts/check/check-board-cmake-module.py

# phase-484 W6 (RFC-0103 D8) — one reader of cargo's `build-script-executed`
# JSON stream (`scripts/lib/cargo_out_dir.py`) for every non-cargo consumer of
# a build script's OUT_DIR. Three existed; one matched the package with a bare
# `<name>#` substring. Buildless, ~0.1 s; self-tests its pattern on each run.
[private]
[metadata("topic", "spellings")]
cargo-json-reader:
    @python3 scripts/check/check-cargo-json-reader.py

# phase-484 W4b (RFC-0103 D1/D9) — a migrated board's network identity (IP,
# netmask, gateway, MAC) has ONE home, its descriptor's `[board.net]`; the
# crate's `Config::default()`, its cargo-road C `NROS_APP_CONFIG` and its
# cmake-road one are generated from it. A ratchet over the migrated boards:
# a literal identity array in their files is a second home returning.
# Buildless, ~0.1 s; self-tests its pattern on each run.
[private]
[metadata("topic", "spellings")]
board-net-one-home:
    @python3 scripts/check/check-board-net-one-home.py

# Issue 1768 (phase-484 W7) — every tracked `build.rs` has a ROLE in the
# build-wiring census (`scripts/nros-build-wiring.py`). The census printed an
# UNCLASSIFIED list nothing read, so phase-471's migration of 8 scripts onto
# `link_script!` moved them out of their role silently. Buildless, ~1 s;
# self-tests the linker-script predicate on each run.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "docs-1768")]
build-wiring-classified:
    @python3 scripts/nros-build-wiring.py --check-classified

# phase-526 W4 (RFC-0117 D5) — every old `nros` spelling still works as a
# hidden alias, but the tree's own cmake, recipes, scripts, examples and docs
# write the new one. The old -> new table is the CLI's own
# (`nros help --aliases --json`), so with no CLI built this records a skip
# rather than passing. `--fix` rewrites in place. Self-tests its matcher.
[private]
[group('needs:cli')]
[metadata("topic", "spellings")]
[metadata("family", "retired-spellings")]
cli-old-spellings:
    #!/usr/bin/env bash
    set -euo pipefail
    rc=0
    out="$(python3 scripts/check/check-cli-old-spellings.py)" || rc=$?
    if [ "$rc" -eq 78 ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip cli-old-spellings "$out"
        exit 0
    fi
    printf '%s\n' "$out"
    exit "$rc"

# Issue 2270 — an internal tracker id never reaches a user. A newcomer's first
# build printed `(issue 1572)` and `(issue 1352)`, which read as "known bug"
# and lead nowhere from a terminal. Reads Rust string literals in the CLI and
# every build script; an id stays in a COMMENT beside the string, and a
# comment written into a generated file keeps its id too. Buildless, ~1 s;
# self-tests its scanner on each run.
[private]
[metadata("topic", "spellings")]
[metadata("family", "docs-refs")]
[metadata("issue", "docs-2270")]
[metadata("guideline", "GL-0165")]
user-text-issue-ids:
    @python3 scripts/check/user-text-issue-ids.py

# `CMAKE_CURRENT_LIST_DIR` inside a function body is the CALLER's directory,
# so a path built from it misses whenever another file calls the function (the
# Zephyr CycloneDDS `NanoRosCli.cmake` include did). Write
# `CMAKE_CURRENT_FUNCTION_LIST_DIR`. Buildless; self-tests its scanner.
[private]
[metadata("topic", "spellings")]
cmake-function-list-dir:
    @python3 scripts/check/check-cmake-function-list-dir.py

# Issue 1908 — a target's COMPILE_DEFINITIONS are read in ONE place,
# `nros_target_ferried_compile_definitions`, which adds every SOURCE's. The NuttX
# boards rebuild a target's sources in cargo's cc-rs and read the target's
# definitions alone, which dropped phase-499 W5's per-source
# `main=nros_ported_main`: every NuttX C/C++ image failed to link, in a family no
# merge lane builds. Buildless; self-tests its scanner.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "docs-1908")]
cmake-ferried-compile-definitions:
    @python3 scripts/check/check-cmake-ferried-compile-definitions.py

# issue 0476 — a test writes an executable stub through
# `write_executable_stub`, never `fs::write` + chmod: holding the write
# descriptor while a sibling test forks is ETXTBSY on exec. Buildless; scans
# tracked `.rs` test code and self-tests its own rule first.
[private]
[metadata("topic", "shell-hygiene")]
[metadata("issue", "docs-0476")]
executable-stub-writes:
    @python3 scripts/check/check-executable-stub-writes.py

# Issue 2622 — nano-ros's NuttX build state (lock, markers, export snapshots)
# lives BESIDE the vendored tree, and every reader reaches it through one
# locator per language. FAST lane: a git grep and a `cmake -P`.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "docs-2622")]
nuttx-state-outside-tree:
    @bash scripts/check-nuttx-state-outside-tree.sh

# Issue 2722 -- every feature set a recipe BUILDS is linted somewhere. The
# static half: every build site's `--features` set (just recipes, `scripts/`,
# and `.config/feature-lanes.toml`) resolves without running anything, so the
# derived lint lane below can spell it. A site it cannot resolve fails here,
# naming the site, rather than going unlinted without anyone knowing.
[metadata("topic", "spellings")]
[metadata("issue", "docs-2722")]
built-feature-sets-linted:
    @python3 scripts/check-built-feature-sets-linted.py --check

# Phase-573 W3 (RFC-0108 D9) -- the C and C++ APIs reach an executor only
# through named functions: a cast to the executor or its C header, or a read
# of `in_dispatch`, outside the lists in the script fails, naming file:line.
# Nine entries cast a stored pointer and took no lock before this gate.
# Every spelling (`as`, `.cast::<T>()`, `ptr::from_mut::<T>`), and a stale
# list entry fails too. Self-tests five plants on the normal path. Buildless.
[private]
[metadata("topic", "spellings")]
ffi-executor-derive:
    @python3 scripts/check-ffi-executor-derive.py


# RFC-0156 D2 (GitHub #7067) -- a ported ROS library's CARRIED upstream files
# are upstream's, byte for byte: each `packages/api/nros-<pkg>/UPSTREAM.toml`
# records the release and the SHA-256 of every carried file, and every file
# under the package's `include/` is classified carried or authored. An edit to
# a carried file fails here. Self-tests an edit and an unlisted file on the
# normal path. Buildless.
[private]
[metadata("topic", "cmake-build")]
[metadata("issue", "#7067")]
[metadata("guideline", "GL-0063")]
ported-upstream:
    @python3 scripts/check-ported-upstream.py

# RFC-0157 D4 -- a port repository's store copy (`[source.geometry2]`,
# `[source.angles]`, `[source.cpp_polyfills]`, which the ported libraries'
# find modules prefer) is the in-tree port: every file either tree's
# UPSTREAM.toml lists is byte-identical, the two lists and their carried hashes
# agree, the located clone is at the row's `ref`, and `claim_sources`
# provisions the row. The package list is read from the find modules. NOT
# VERIFIED with no store copy. Self-tests an edited byte, a missing file and a
# disagreeing manifest on the normal path. Buildless.
[private]
[group('needs:cli')]
[group('needs:sources')]
[metadata("topic", "cmake-build")]
[metadata("issue", "#7340")]
[metadata("guideline", "none", "a migration-window identity check between two copies of the ported libraries; it retires with the in-tree copies")]
ported-store-identity:
    @python3 scripts/check/check-ported-store-identity.py
