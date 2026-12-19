# nano-ros gates: abi
#
# The C ABI and its Rust mirror -- bindgen output, cbindgen headers,
# vtable shape, and the hand-mirrored structs that drift on append.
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

# issue 2186 — `--check` generates into a TEMP DIR and compares; it never
# writes the tree. It used to run the write mode and then `git diff`, so the
# gate rewrote the committed bindings exactly when it found them stale (every
# `pre-push` on a libclang-23 host). The script owns the whole verdict: OK,
# stale (FAIL), or NOT VERIFIED (no runnable bindgen, or a libclang whose doc
# comments differ from the committed libclang-14 bytes while the code matches).
[group('needs:bindgen')]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-2186")]
[metadata("guideline", "GL-0144")]
abi-bindings:
    @bash scripts/gen-abi-bindings.sh --check

# Phase 176.4 — verify <nros/board.h> matches the Rust extern block
# and the `nros_board_export!` macro emission in nros-board-cffi.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("guideline", "GL-0008")]
board-abi-mirror:
    @bash scripts/check-board-abi-mirror.sh

# Issue 0452 — the committed cbindgen headers must match a fresh generation.
# The Rust->C mirror of `check-abi-bindings`, which has guarded the C->Rust
# direction since RFC-0054. Builds no longer regenerate these in place, so
# without this gate a stale header could sit in the tree indefinitely.
#
# Tier `gate`, not fast (GitHub #7180): `cargo run` compiles the generator, and
# the fast tier is the source-only lane. gate.yml's `check-fast-compile` runs it
# by name on every event, beside `api-parity`; `just ci gate` runs it locally.
[private]
[metadata("tier", "compile")]
[metadata("topic", "abi-mirrors")]
[metadata("issue", "docs-0452")]
cbindgen-headers:
    @cargo run -q -p nros-cbindgen-headers -- --check

# Issue 0452 — cbindgen's requirement must stay EXACT and inherited, because the
# headers it writes are COMMITTED and it rewrites them in place on every build.
# The root lock does not govern the leaves that regenerate them (an example's
# lock is never committed), so a caret req is how 0.29.4 output lands in a tree
# whose lock says 0.29.3. Buildless.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-0452")]
cbindgen-pin:
    @bash scripts/check-cbindgen-pin.sh

# Issue 1496 — a `nros_cpp_*_destroy` whose `drop_in_place` runs NOTHING must say
# so. Three of the nine are that shape (both arena action entities and the guard
# condition), and the one this issue measured kept dispatching goals through the
# destroyed object's storage. The classification is `needs_drop` asserts in
# `packages/api/nros-cpp/src/destroy_shape.rs` — the compiler's answer, not a
# grep's — and this gate holds the two sides together: every destroy FFI has a
# row, every row names a real function and the type it really drops, and a NO_OP
# is documented as one.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-1496")]
cpp-destroy-shape:
    @python3 scripts/check-cpp-destroy-shape.py

# Issue 1609 — the C surface's form of the same class: an entity the C executor
# can ADD (`rclc_executor_add_*` / `rclc_executor_attach_*`) must have a
# `nros_executor_remove_*` taking the same type, because its `fini` is handed
# only the entity and cannot undo the arena entry, `handle_count` or the trigger
# table. Kinds still without one are debt rows naming their open issue (1631);
# a row whose remover has landed fails as stale, so the table only shrinks.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-1609")]
c-executor-remove-coverage:
    @python3 scripts/check-c-executor-remove-coverage.py

# Issue 1633 — both roads that compile Cyclone from source (cmake's
# ProvideCycloneDDS, Zephyr's nros_rmw_cyclonedds.cmake) define
# NROS_DDSRT_PLATFORM_FUNNEL, so ddsrt's heap is the nros platform funnel and
# never a port's libc malloc. Only the cmake road did; a Zephyr Cyclone image
# allocated from picolibc's arena.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-1633")]
ddsrt-funnel-producers:
    @python3 scripts/check-ddsrt-funnel-producers.py

# Issue 0586 — the C++ FFI must not discard a backend error in favour of
# `-100 TRANSPORT_ERROR`, the code its own source documents as the catch-all for
# UNMAPPED variants. Also holds the two mappers exhaustive, so a NEW variant
# fails to compile until someone maps it (issue 0557 is what the collapse cost).
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-0586")]
cpp-ffi-error-mapping:
    @python3 scripts/check-cpp-ffi-error-mapping.py

# Issue 2758 — every enum in a header bindgen reads (parsed from
# gen-abi-bindings.sh, never listed) carries a 0x7fffffff width pin and a
# `sizeof == sizeof(int)` static assert. The Rust side is host bindgen output
# (`c_uint`); unpinned, the C enum is 1 byte on arm-none-eabi. Buildless;
# self-tests on every run.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-2758")]
abi-enum-width:
    @python3 scripts/check/check-abi-enum-width.py

# Issue 0160 — hand-mirrored FFI structs (component.h vs cbindgen's
# nros_cpp_ffi.h) must not drift on append (the #131 stale-mirror ABI class).
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-0160")]
[metadata("guideline", "GL-0008")]
ffi-struct-mirrors:
    @bash scripts/check-ffi-struct-mirrors.sh

# Issue 0454 / phase-354 W3 — an FFI taking `goal_cdr` must strip the
# encapsulation header before handing bytes to `send_goal_raw`, which takes
# FIELDS and appends them after a header the writer already wrote.
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-0454")]
goal-cdr-stripped:
    @python3 scripts/check-goal-cdr-stripped.py

# Issue 0472 — every `*_OPAQUE_U64S` macro must have a compile-time size guard,
# so a probe that under-states a size is a build error and not a short buffer
# written past in C.
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-0472")]
opaque-storage-guards:
    @python3 scripts/check-opaque-storage-guards.py

# Phase 121.4.b — verify <nros/platform.h> matches the Rust extern block
# and the `nros_platform_export_*!` macro emissions in nros-platform-cffi.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("guideline", "GL-0008")]
platform-abi-mirror:
    @bash scripts/check-platform-abi-mirror.sh

# Issue 1126 — a doc may not name a return code neither ABI defines.
#
# `rcl_ret_t` and `nros_rmw_ret_t` share a prefix family and not a vocabulary,
# in BOTH directions: `BUFFER_TOO_SMALL` is RMW-only, `TRY_AGAIN` user-only.
# Both headers are in scope in the same TU, so a comment naming the wrong half
# reads as fact and compiles to nothing — the caller who copies it gets
# "undeclared identifier" with nothing pointing back at the doc. The issue
# reported one site and argued against a gate from a ONE-SPELLING grep; the
# general question found five, including one in `rmw_vtable.h`, the header a
# third-party backend author writes against. Buildless, ~0.2 s, fast line.
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-1126")]
ret-code-citations:
    @python3 scripts/check-ret-code-citations.py

# Phase 376 W5 — the campaign's claim, re-proven per commit.
#
# `check-rmw-api-parity` asks "is every contract symbol CLASSIFIED?"; this asks
# "does the vtable actually MIRROR upstream?" — name, args and return type per
# slot, with every difference declared. Both read committed snapshots
# (`docs/reference/rmw-implementation-{contract,signatures}.txt` for Humble,
# `docs/reference/editions/jazzy/` for Jazzy — both editions by default), so
# neither needs a ROS install and both run on the fast line.
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("guideline", "GL-0021")]
rmw-abi-shape:
    @python3 scripts/rmw-abi-shape.py --check

# phase-428 W12 — a doc naming a slot that does not exist is checkable.
#
# The shape gates all compare DECLARATIONS and none of them read what the
# header SAYS about itself, so its prose went stale exactly as the parity map
# once did: `rmw_ret.h`'s file block stated the pre-W3.d return contract as
# current, two slots carried a complete retired doc block stacked above their
# live one, and five names W3.b renamed were still cited as live. A backtick
# in these headers means THIS IDENTIFIER EXISTS; this holds every one of them
# to that, resolving against the headers' own code, tracked non-markdown
# sources, and the recorded upstream snapshot. Source-only, offline, fast line.
[metadata("topic", "spellings")]
rmw-doc-slot-names:
    @python3 scripts/check-rmw-doc-slot-names.py --check

# `book-internals/src/rmw/rmw-api-comparison.md` is GENERATED from the ROS 2
# signature extract, the nano-ros ABI headers, and the same reason map
# `rmw-api-parity` enforces — so the book cannot drift from the headers. A
# hand-maintained comparison describes the tree on the day it was written;
# phase-379's own doc claimed a missing shutdown hook months after it shipped.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
rmw-api-comparison:
    @python3 scripts/gen-rmw-api-comparison.py --check

# Phase 376 — every symbol in the rmw implementation contract is classified:
# a vtable slot, another layer, or a declined RTOS reason. Reads the RECORDED
# contracts — Humble's measured one and every later edition's (Jazzy:
# `docs/reference/editions/jazzy/`, plus a ruling on each rmw TYPE it added) —
# so it needs no ROS install; regenerate Humble's with `--contract` in the
# distrobox, a later edition's with `scripts/gen-upstream-edition.py`.
[group("check")]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("guideline", "GL-0021")]
rmw-api-parity:
    @python3 scripts/rmw-api-parity.py --check

# The committed upstream-edition snapshots (`docs/reference/editions/<ed>/`,
# `docs/reference/api-surface/<ed>/`) name the commits `pins.toml` pins, and
# the recorded contract is covered by the recorded signatures. The offline
# staleness half of `scripts/gen-upstream-edition.py`, as `check-abi-bindings`
# is for committed bindgen output; ~0.2 s, fast line.
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
upstream-edition:
    @python3 scripts/check-upstream-edition.py --check

# phase-340 W2 — the preconditions for putting a platform's rows in a SHARED
# cargo target dir. A group writes into one flat `<profile>/` namespace, and
# cargo does not hash the final artifact name the way it hashes `deps/`, so two
# rows in one group producing a binary of the same name overwrite each other
# and one test silently runs the other's binary. Nothing checked this: the one
# migrated platform (baremetal) is collision-free by luck, and `linux`
# — the next candidate — is not.
#
# `check-fast`: buildless and source-free (it reads examples/fixtures.toml and
# the tracked leaf Cargo.tomls, invokes no cargo and no rustc), so it runs green
# on the pristine per-push checkout the tier is measured against.
#
# phase-343 W3 — the gate itself is tripwired. It has been widened twice (W1's
# row-keyed owners, B1's unhashed LIB artifacts) and both widenings were verified
# by hand into a commit message, which is not something a later reader can
# re-run. `fixture_group_collision_gate.sh` collides a binary name and a
# staticlib name on real leaf manifests and asserts the gate REPORTS each by
# name — matching the message, not just the exit code, because a malformed
# perturbation exits non-zero too (the first draft's T2 passed with B1 reverted,
# on a TOMLDecodeError). Each arm was confirmed to fail when its half of the gate
# is disabled.
# phase-347 W2 — the RMW descriptors (RFC-0071) agree with the live lowering.
#
# W2 adds `nros-rmw.toml` per backend and changes nothing else, so a descriptor
# is a SECOND derivation of what `resolve_rmw()` already computes. This gate is
# what makes it one: while both exist they must agree, and W3 may only delete
# the closed lists once this has been green. Buildless — it reads the generated
# `NanoRosRmwDispatch.cmake`, which is itself gated for staleness against the
# resolver, so agreeing with it IS agreeing with the resolver.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
rmw-descriptors:
    @python3 scripts/check-rmw-descriptors.py

# Issue 0773 — the length-or-status shape, gated.
#
# This script was a REPORT (`just rmw-ret-sign`), on no lane, because its job
# was a one-off migration sweep before W3.d step B flipped the return values.
# The flip then broke a class it could not see — backend-internal helpers
# multiplexing a byte count with an `NROS_RMW_RET_*` code — and nobody was
# running it anyway. It has a structural check now and a non-zero exit, so it
# belongs on the line.
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-0773")]
rmw-ret-sign:
    @python3 scripts/check-rmw-ret-sign.py

# issue 0800 — "the slot exists" was reading as "the capability works": 42 slots
# had no producer, mixing optional-by-design with real gaps so no reader could
# tell them apart. This splits by producer AND consumer. A slot nothing writes
# and nothing reads is legitimate — an ABI mirroring upstream reserves the shape
# first — but it must be a DECISION, so it belongs to a declared family. Source
# -only, no ROS install, fast line.
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-0800")]
rmw-slot-producers:
    @python3 scripts/check-rmw-slot-producers.py --check

# phase-320 W2 — board support tiers must match the evidence, and every board
# package must be enumerated. A tier that is merely asserted drifts: the book
# claimed ARM FVP was "Tested" (legend: "boots in CI") for a license-walled
# target, and matrix.rs carried FVP `Runtime` cells whose tests always skip.
# Also checks the generated support table is not stale. Buildless.
# Issue 0833 — RFC-0035's slot table is GENERATED from `rmw_vtable.h` plus
# `first_missing_vtable_slot`'s `require!()` list, the same source
# `check-rmw-required-slots` reads, so the table and that gate cannot disagree.
# It had drifted to describing a 33-slot ABI that was really 74: 17 dead names,
# 61 slots unmentioned. Buildless.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-0833")]
rmw-slot-table:
    @python3 scripts/gen-rmw-slot-table.py --check

# Issue 0780 — a POSITIONAL vtable initialiser must agree with the header.
#
# Two backends fill `nros_rmw_vtable_t`'s 70-odd slots positionally, annotated
# only by `/*slot*/` comments that nothing checks. Insert a slot mid-header and
# every line below initialises its neighbour while still carrying the old name.
# The compiler catches that only when the shifted types disagree — which is
# luck: adjacent slots sharing a signature swap silently.
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-0780")]
rmw-vtable-order:
    @python3 scripts/check-vtable-positional-order.py

# phase-421 W4 / RFC-0088 — the `serdes` provider descriptors. Catches: an
# `impl` that is not "schema"/"codegen"; a `format_id` that is missing, not an
# integer, or outside 1..=255; an unknown key under `[serdes]`, which lowers to
# nothing while reading like a decision; two providers claiming one name or —
# the wire-visible one — one `format_id`; a descriptor whose reserved
# discriminant disagrees with `nros_serdes::format::SerializationFormatId`
# (`cdr = 1`, `uorb = 2` are written in both places, and this is what stops them
# diverging), in EITHER direction; and a package announcing
# `<nano_ros_provides kind="serdes"/>` with no descriptor beside it, whose
# symptom is otherwise a defaulted `impl` nobody chose. Runs its own selftest on
# the normal path. Buildless: TOML plus a regex over one Rust file.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
serdes-descriptors:
    @python3 scripts/check-serdes-descriptors.py

# issue 0734 — a binary links exactly ONE nano-ros Rust staticlib. A staticlib
# bundles its whole dependency closure, so linking two duplicates it — and
# because they are separate cargo builds with different `-C metadata`, the
# duplicated statics do not collide and BOTH get allocated. Sibling if/else arms
# are fine and expected; the gate only flags two umbrellas on ONE branch.
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-0734")]
single-rust-staticlib:
    @python3 scripts/check-single-rust-staticlib.py

# Phase 247 W2 (issue 0050) — fast source-level weak-symbol gate: fail when an
# owned C/C++/asm file outside the audited allowlist
# (scripts/weak-symbols-allowlist.txt, shared with weak_symbol_audit.rs)
# introduces a weak symbol, or a listed file's count drifts. Buildless + fast.
# The deeper image gate is `just check weak-symbols-image` (needs fixtures).
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-0050")]
weak-symbols:
    @bash scripts/check-weak-symbols.sh

# Issue 2761 (after 1459) -- an optional board hook (a `void(void)` whose weak
# default body a public header emits) is never a plain `extern` in a runner.
# The body exists only where the header is included, so a plain reference
# fails the link of an image whose entry does not include it. Every runner
# goes through `nros_board_optional_hook.h`. Buildless, ~0.1 s; self-tests its
# patterns on each run.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-2761")]
board-hook-weak-ref:
    @python3 scripts/check/check-board-hook-weak-ref.py

# Phase 247 W1 (issue 0050) — image-level weak-symbol gate: assert each
# override-default weak symbol is STRONG-overridden in the final linked images
# (firmware ELFs / executables), not silently left weak. Needs prebuilt
# fixtures (skips covered classes whose artifacts are absent) — NOT in the fast
# `check` aggregate; run after the fixture build / in the per-platform CI lanes.
# The fast source-level half is `weak_symbol_audit.rs` (in `just test`).
[metadata("tier", "post-build", "needs built fixtures, so it cannot be buildless; a step of `just ci matrix` (run-matrix.yml) after that lane's fixture build (issue 1739)")]
[metadata("topic", "abi-mirrors")]
[metadata("issue", "docs-0050")]
weak-symbols-image:
    @bash scripts/check-weak-symbols-image.sh

# Issue 1765 — the `__NROS_SIZE_*` size-probe markers are PROBE-ONLY. They are
# zero-filled statics whose byte size IS the measured number, and while
# `nros-c`/`nros-cpp` requested `ffi-size-markers` on their own `nros` dep they
# were linked into every C/C++ image's `.text` (111,252 B of a 587,256 B
# FreeRTOS C talker; 327,784 B of the AN536 Cyclone C++ entry with a carved
# parameter store). Buildless SOURCE rules, which reach every road because each
# compiles `nros` through cargo with features named in a tracked file: every
# marker item is `cfg`'d on its probe-only feature, nothing but the probe
# enables that feature, and `nros/build.rs` refuses it outside the probe.
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-1765")]
size-markers-unlinked:
    @python3 scripts/check-size-markers-unlinked.py

# Issue 1765, the IMAGE half: no final linked image under the manifest-derived
# fixture roots (cmake leaves and workspaces, cargo groups, west leaves, the
# NuttX kernel) defines a size-probe marker. Prints images examined per road;
# no image at all is NOT VERIFIED, never OK. Needs built fixtures, so it is a
# step after the fixture build of `just ci` tier 1/2/nightly/full.
[metadata("tier", "post-build", "needs built fixtures; a step of `just ci` tier1/matrix/matrix-nightly/full after the fixture build (issue 1765)")]
[metadata("topic", "abi-mirrors")]
[metadata("issue", "docs-1765")]
size-markers-image:
    @python3 scripts/check-size-markers-unlinked.py --built

# The BUILD-tier half of `check-c-array-pool-floors` — issue 1015.
#
# That gate is on the fast line and reasons about the SOURCE: a guard must sit
# after the `#ifndef` fallback that defines its knob. This one asks the
# COMPILER, which is the only way to answer "can this guard fire" for a guard
# unreachable for a reason no static rule enumerates.
#
# It needs the zenoh-pico SOURCE, and where that is provisioned decides where
# this runs. `gate.yml` provisions `--source zenoh-pico` on
# pull_request/merge_group at a step BEFORE `just check fast`, so the fast lane
# runs it on both merge-gating events and SKIPS it on push, where the source is
# absent. That skip is recorded, so the lane summary says what did not run.
#
# NOT the build tier (`[metadata("tier", "build")]`). That tier is schedule/workflow_dispatch only, and
# `check-gate-visibility` refuses a gate no pull request reaches -- "a gate no
# pull request runs is a gate that rots (issue 0981)". Putting a probe of a
# defect that shipped THIS WEEK somewhere no pull request looks would have been
# the wrong half of the trade.
#
# It compiles, in a lane documented as buildless. One `cc -fsyntax-only` per
# guarded knob, ~0.4 s total, over a source the SAME JOB provisioned -- which is
# the affordability rule as `check-lane-contracts` states it (an artifact the
# job itself builds). Called out rather than buried: if that reads as too much
# for the fast tier, the answer is a dedicated pull-request step like
# `rustdoc-links` has, not a build tier nobody runs.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-1015")]
[metadata("guideline", "GL-0141")]
c-array-guard-probe:
    @python3 scripts/check-c-array-guard-probe.py

# issue 1449 — an exported `extern "C"` fn must not be reachable in a build
# where what it calls is not. `nros_cpp_executor_wake_handle` was
# `cfg(feature = "rmw-cffi")` and called `Executor::wake_raw_ptr`, which is
# `cfg(all(feature = "alloc", feature = "rmw-cffi"))`, so every no-alloc board
# failed with `no method named wake_raw_ptr` and no merge-gating lane noticed:
# both `compile-smoke` arms include `std`, which implies `alloc`.
#
# STATIC, deliberately. The obvious widening — a third `compile-smoke` arm for
# the no-alloc shape — was measured and does not work: a host `cargo check`
# without `std` hits `#[panic_handler] function required` and then `no global
# memory allocator found`, because on a real board the platform crate supplies
# both. The RELATION needs no build.
[private]
[metadata("topic", "abi-mirrors")]
[metadata("family", "abi-mirrors")]
[metadata("issue", "docs-1449")]
cffi-cfg-implication:
    @python3 scripts/check-cffi-cfg-implication.py

# phase-463 W5 I2 (issue 1419) -- the nros-cpp public surface is identical with
# the census on and off. The census binary IS the native boot binary, so a
# declaration conditional on `metadata-mode` / `profile-mode` would make the
# census observe code the RTOS image does not compile. Refuses any such
# preprocessor conditional in the tracked headers, and requires the census pair
# to stay declared; a planted `#ifdef NROS_METADATA_MODE` is its negative control.
[metadata("topic", "knobs")]
[metadata("issue", "docs-1419")]
census-no-conditional-api:
    @python3 scripts/check-census-no-conditional-api.py
