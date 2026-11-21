---
rfc: 0071
title: "RMW backend descriptor: a backend declares itself, core names none"
status: Draft
area: rmw-wire
since: 2026-08
last-reviewed: 2026-11
implements-tracked-by: [phase-347, phase-348, phase-506, phase-531, phase-545, phase-583]
supersedes: []
superseded-by: null
---

# RFC-0071 — RMW backend descriptor: a backend declares itself, core names none

## Summary

A backend package ships an `nros-rmw.toml` descriptor declaring its build facts
and its capabilities. The toolchain lowers that descriptor the way it already
lowers a board's `nros-board.toml` (RFC-0042 D2). Core packages stop naming
backends: the cfgs they already gate on are flipped by **declared capabilities**
instead of by **detected backend features**, and the closed `resolve_rmw` match
plus its generated CMake `if/elseif` chain are replaced by a read of the
descriptor.

The runtime seam does not change. `nros_rmw_vtable_t` (RFC-0035) already carries
C, C++, Rust and mixed backends and is not the gap.

## Motivation

### "CycloneDDS is the exception" is wrong twice

The exception is real but it is neither singular nor for the reason usually
given. RFC-0031 says cyclonedds "is not pure-cargo linkable" — the *opposite* of
being cargo-linkable — and the tree shows it is not alone:

| backend | implementation | Cargo.toml | CMakeLists.txt |
| --- | --- | --- | --- |
| zenoh | Rust (+ zenoh-pico C via `build.rs`) | yes | no |
| **xrce** | **C** (`publisher.c`, `service.c`) | no | yes |
| **uorb** | **C++** (`publisher.cpp`) | no | yes |
| cyclonedds | mixed (`descriptors.cpp`, `bridge.rs`) | yes | yes |

Three of four are already not pure-cargo. What makes cyclonedds *feel* singular
is not its language but that it is the only one demanding **per-message-type
work** — and that demand is what leaked into core.

### Core names backends today

Two sites, both in `packages/core/nros-node/build.rs`:

```rust
let has_rmw = env::var("CARGO_FEATURE_RMW_ZENOH").is_ok()
    || env::var("CARGO_FEATURE_RMW_XRCE").is_ok()
    || env::var("CARGO_FEATURE_RMW_CFFI").is_ok()
    || env::var("CARGO_FEATURE_RMW_UORB").is_ok();
…
if env::var("CARGO_FEATURE___CYCLONEDDS_LINK").is_ok() {
    println!("cargo:rustc-cfg=rmw_needs_type_descriptors");
}
```

**The capability is already generic; only the trigger is backend-named.**
`rmw_type_registry.rs` gates on `rmw_needs_type_descriptors` and exposes
`MessageForRmw` — a capability name and a generic seam. Core is not asking "is
this Cyclone?" in its logic; it is asking it only in its *detection*. Phase-248
C2 got the seam right and left the trigger behind.

Elsewhere the naming is load-bearing rather than vestigial:

* `packages/api/nros-c/Cargo.toml` declares `rmw-zenoh` / `rmw-xrce` /
  `rmw-cyclonedds`, with `dep:` on concrete backends — and the asymmetry IS the
  special case: `rmw-cyclonedds = ["rmw-cffi"]` carries no `dep:`, because
  Cyclone arrives through CMake. A user-facing library encodes one backend's
  build route in its feature table.
* `packages/cli/cargo-nano-ros/src/rmw_resolver.rs` holds a closed `KNOWN_RMW`
  list, an `UnknownRmw` error, and a `canonical_rmw` alias `match`.
* `cmake/NanoRosRmwDispatch.cmake` is generated from that match into an
  `if/elseif` chain ending in `FATAL_ERROR: unknown rmw`.
* `cmake/NanoRosGenerateInterfaces.cmake` mentions cyclonedds **27 times** —
  more than any other file — for the per-message IDL descriptor step.

### The closed list has already failed

`nros_rmw_dispatch` reports "known: zenoh xrce cyclonedds". **`uorb` is absent**,
though it is an in-tree backend. A closed enum has already stopped covering the
tree it governs, which is the strongest argument that the list should not be a
list.

## Design

### The precedent to copy: boards

Boards solved this problem already. `nros-board.toml` declares
`[board.capabilities]` and `capability_features`, and
`cmake/NanoRosCapabilities.cmake` lowers them into `NROS_PLATFORM_HAS_*`
defines, "so the cmake-driven fixture builds derive them from board.toml instead
of hand-setting them per overlay (the issue-0038 footgun)".

This RFC is that mechanism applied to the RMW axis. It invents nothing.

### D1 — `nros-rmw.toml`, shipped by the backend

```toml
[rmw]
names = ["cyclonedds", "rmw-cyclonedds", "rmw-cyclonedds-cffi"]  # alias table, was canonical_rmw()
cffi_feature = "rmw-cyclonedds-cffi"

[rmw.build]
driver          = "cmake"          # cargo | cmake | both
rlib_dep        = ""               # bundled in the umbrella, or absent
extra_link_libs = ["nros_rmw_cyclonedds", "ddsc", "stdc++"]
needs_cxx_linker = true

[rmw.capabilities]
type_descriptors = true            # -> cfg(rmw_needs_type_descriptors)

[rmw.codegen]
per_message = "nros_rmw_cyclonedds_generate_from_msg"   # see D4
```

`[rmw.build]` is exactly the four fields `nros_rmw_dispatch` already computes —
relocated from a central match to the package they describe. The zenoh
descriptor is the same file with `driver = "cargo"`, no extra libs, and no
capabilities.

### D2 — core receives capabilities, never backend names

`nros-node` gains two capability features, and `build.rs` stops enumerating
backends:

| today | after |
| --- | --- |
| `CARGO_FEATURE_RMW_{ZENOH,XRCE,CFFI,UORB}` → `has_rmw` | `rmw-present` → `has_rmw` |
| `CARGO_FEATURE___CYCLONEDDS_LINK` → `rmw_needs_type_descriptors` | `needs-type-descriptors` → `rmw_needs_type_descriptors` |

`__cyclonedds-link` is deleted. Nothing else in core moves, because the seam it
feeds (`MessageForRmw`, `register_type_descriptor`) is already generic.

### D3 — the selection facade carries the lowering

> **Amended 2026-11-05 (D13 below, phase-531 W5):** a generated entry carries
> these features in its own manifest. An entry a person owns gets them from a
> generated adapter crate, `<entry>_nros_derived`, the renamed facade.

The translation point already exists and is already generated. `nros configure`
writes `<entry>_nros_selection` (RFC-0031's lowering made concrete), which today
carries the board's `rmw-<x>` feature. It gains the capability features read
from the descriptor:

```toml
[dependencies]
nros = { path = "…", default-features = false, features = ["ros-humble"] }
nros-node = { path = "…", features = ["rmw-present", "needs-type-descriptors"] }
nros-board-linux = { path = "…", features = ["rmw-cyclonedds"] }
```

No user manifest changes; cargo unifies the features onto the packages the entry
already depends on. A third-party backend needs no core edit — its descriptor
supplies the same rows.

### D4 — the hard half: per-message codegen

`[rmw.codegen].per_message` names a CMake function the backend's own
`CMakeLists.txt` defines. `nros_generate_interfaces()` replaces

```cmake
if(NROS_RMW STREQUAL "cyclonedds"
   AND COMMAND nros_rmw_cyclonedds_generate_from_msg)
```

with a call through the descriptor: if the active backend declares
`per_message`, invoke that command per message type; otherwise do nothing. The
`COMMAND` guard is retained — a backend that declares a hook it did not define
is a configure-time error naming the backend, not a silent skip.

This is the part that is a **hook, not a data field**, and it is the piece with
genuine design risk: it makes the codegen pipeline call backend-supplied code.
The mitigation is that the call site is one, the contract is one function
signature, and a backend that declares nothing pays nothing.

### D5 — resolution is BY NAME over a SEARCH PATH OF WORKSPACES (revised twice)

> **Amended 2026-11-07 (D14–D16 below, issue 2295; accepted by user ruling
> the same day, implemented by phase-545):** the CLI's build road resolves
> through the scan too, and the baked in-tree table stops being a second
> answer. Also amended by [RFC-0094](0094-resolve-before-configure.md) D5
> (this index becomes load-bearing).

The first draft used a central registry. The second replaced it with name-based
resolution plus a search path. This third revision fixes what the search path
*is*, and the answer generalises past RMW.

**Why not colcon.** nano-ros does not adopt colcon, for a reason that also
explains the shape of what replaces it: colcon's discovery artifact — the ament
index reached by sourcing `setup.sh` — **exists only after an install step**.
Our build products are per-target static objects for RTOS targets that generally
have no dynamic linking, so there is no install-and-source stage for an index to
appear in. An install-time index is not merely inconvenient here; it has nowhere
to live.

**Therefore discovery is SOURCE-TIME.** We scan source trees for `package.xml`
rather than consulting a built index. That is the one real divergence from
colcon, and it is forced by the target, not chosen.

**The convention: an ordered list of workspace roots.** There is one concept, not
a special case for nano-ros plus a special case for the user:

```
search path = [ <nano-ros root>, <user workspace> ]      # the default
```

Each root is scanned for `package.xml`; a package that announces itself is a
provider. **The nano-ros tree is simply the first entry** — its `packages/rmw/*`
are not builtins reached by a different path, they are providers found the same
way a user's are. Resolution takes the first match, so a workspace package
shadows a nano-ros one of the same name (colcon's overlay-beats-underlay rule).

Only two roots are accepted, and both live in the user's repo:

| accepted | rejected |
| --- | --- |
| the nano-ros source tree (vendored / `add_subdirectory`'d) | an installed index under `~/.nros` |
| the user's workspace | an env var such as `NROS_RMW_PATH` |

Rejecting machine state is what makes a build reproducible from the checkout
alone, and keeps CI from diverging from a developer's box because someone
installed a vendor backend. Dropping the installed case also costs nothing
today: `packages/api/nros-cpp/CMakeLists.txt` contains no `install()`, and the
`NanoRosCppTargets.cmake` its comments reference **is not in the tree** — the
installed-consumer path is historical, so this declines to build a capability
rather than removing one.

**Both roots are already discoverable.** `_nros_find_root()` in
`NanoRosWorkspace.cmake` walks up for `nros-sdk-index.toml`, "the sentinel that
marks every nano-ros checkout root", with an explicit-arg / `-D` / env /
auto-walk chain. The scan reuses it; the user workspace is where `system.toml`
and `src/` are. The list exists so a third root can be ADDED later without a new
mechanism — not so the two defaults have to be configured.

**Consequences:**

* `KNOWN_RMW`, `canonical_rmw`'s `match` and the generated `if/elseif` chain
  disappear rather than move; the alias table lives in each descriptor's `names`.
* "Unknown rmw" becomes "no package provides rmw `x`; searched: `<ws>/src`,
  `<nano-ros>/packages` " — an error about the search, which is actionable. Where
  no nano-ros root is found (a copied-out example), the message must say so
  rather than implying the user deleted something.
* D5 must retire **all three** closed lists (Q3), not only the dispatch.

**This is deliberately not finished now.** Full equality requires nano-ros's own
provider packages to carry `package.xml`, and today none do — the 99 in the tree
are interface packages and test fixtures. The cost, measured:

| axis | dirs needing `package.xml` | with a descriptor today |
| --- | ---: | ---: |
| `packages/rmw` | 8 families | 0 |
| `packages/boards` | 17 | **8** |
| `packages/platform` | 14 | — |

So the descriptor family is roughly half-populated even where it exists. The
migration is therefore incremental and must stay so: **a provider without a
`package.xml` is simply not discoverable by the scan**, and the existing paths
keep working until it has one. Nothing is deleted before its replacement covers
the same set.

### D6 — user-selectable backend capabilities (revised 2026-08-10)

A backend may offer an optional capability the user should be able to turn on —
zenoh-pico's true zero-copy receive being the live case. Today that is
`nros-rmw-zenoh[unstable-zenoh-api]` → `zpico-sys[unstable-zenoh-api]` →
`#define Z_FEATURE_UNSTABLE_API`. The backend owning that feature is correct;
what must not happen is core or the user's manifest learning its name.

**The user selects a capability; the descriptor maps it to the backend's own
feature.**

```toml
# nros-rmw.toml, shipped by the zenoh backend
[rmw.capabilities]
zero-copy-receive = "unstable-zenoh-api"      # capability -> this backend's feature
```

```toml
# system.toml, written by the user
[system]
rmw = "zenoh"
capabilities = ["zero-copy-receive"]
```

`nros configure` resolves the backend, looks the capability up in its descriptor, and
enables the mapped feature in the generated selection facade. Three properties
fall out:

1. **Core never learns the name.** The dead `unstable-zenoh-api` feature on
   `nros-node` is simply deleted (Q2b) — nothing forwards to it and no `cfg`
   reads it.
2. **A capability the backend does not declare is a clear error**, naming what
   the active backend does offer, instead of a feature that silently does
   nothing.
3. **A custom backend offers whatever it likes.** `zero-copy-receive` on a
   third-party RMW maps to that backend's own feature with no core change —
   which is the general form of the question this RFC exists to answer.

Precedent, again from boards: `nros-board.toml` already carries
`capability_features = ["safety-e2e"]`, forwarding a declared capability to its
backend. This is the same mechanism on the RMW axis.

### D7 — finding the package is easy; the build call is a 2×2, and all four cells already exist

"Find the package by name, then call the right build command" splits into two
questions, and only the first is about names.

**Finding it.** Convention plus a search path (D5): `rmw = "foo"` looks for a
package providing rmw `foo` — in-tree under `packages/rmw/*/`, out-of-tree on a
declared path. This is the easy half.

**Calling it.** The build command is not a property of the backend alone. It is a
property of the **(consumer, provider)** pair, because nano-ros has two build
roots — a cargo-rooted build for pure-Rust binaries and a cmake-rooted build for
C/C++ — and a backend may be provided as either. That is a 2×2, and **every cell
is already implemented in-tree**:

| consumer ↓ / provider → | **cargo crate** | **cmake target** |
| --- | --- | --- |
| **cargo build** | path dep in the generated selection facade — *zenoh* | a `-sys` crate whose `build.rs` drives `cmake::Config` — *`cyclonedds-sys/build.rs:55`* |
| **cmake build** | `corrosion_import_crate` — *zenoh from C/C++* | `add_subdirectory` + `target_link_libraries` — *xrce, uorb, cyclonedds* |

So the descriptor does not have to invent an invocation. It declares **what the
backend provides**, and the toolchain picks the adapter for the consumer it is
building:

```toml
# a Rust backend
[rmw.provides.cargo]
crate = "nros-rmw-zenoh"

# a C/C++ backend
[rmw.provides.cmake]
dir    = "."                  # add_subdirectory target
target = "nros_rmw_uorb"      # the linkable target it defines
needs_cxx_linker = true

# a backend that offers both routes (cyclonedds today)
[rmw.provides.cargo]
sys_crate = "cyclonedds-sys"  # bridges cargo -> cmake via the cmake crate
```

**This reframes `driver` from D1.** A backend does not have "a driver"; it has
one or two *provisions*, and the consumer selects. A cargo-rooted binary asking
for a cmake-only backend is then a precise, answerable error — "backend `uorb`
provides only a cmake target; a Rust-rooted build needs a `sys_crate` bridge" —
instead of today's silent routing rule buried in RFC-0031.

**And it explains the cyclonedds exception properly.** Cyclone is not special for
being C++ — xrce is C and uorb is C++. It is special because it is the only
backend that today fills the **cargo-consumer × cmake-provider** cell, which
RFC-0031 handles with a blanket rule ("Cyclone selection always routes through
the CMake/Corrosion build path, even for an otherwise-Rust binary"). Once that
cell is a declared `sys_crate` like any other, the blanket rule is unnecessary.

### D8 — one descriptor family: rmw, platform, board

The same question arises for a user's own **platform** and **board** packages,
in their own languages, and two thirds of the answer already ships:

| axis | descriptor | status |
| --- | --- | --- |
| board | `nros-board.toml` | exists (RFC-0042), has `capability_features` |
| platform | `nros-platform.toml` | exists (RFC-0049), scaffolded by `nros new platform`, has `[capabilities]` with an explicitly **open vocabulary** |
| **rmw** | — | **missing; this RFC** |

RMW being the only axis without a descriptor is exactly why it is the only axis
needing a closed list in CMake. The fix is to finish the family, not to invent a
mechanism.

`nros-platform.toml`'s `[capabilities]` already says "software-stack FACTS (open
vocabulary)", which is precisely the extensibility asked for: a third-party
platform declares whatever facts it has, and policy is checked against them. D6
should adopt the same open-vocabulary rule rather than a fixed capability enum,
so a custom backend can offer a capability nano-ros has never heard of.

**One leak to fix while doing this.** The platform descriptor currently carries
`[knobs.zenoh.tx]` and `[build.zenoh]` — backend-named sections in a
*platform* file. That is the same violation as core naming a backend, one axis
over: a custom RMW cannot receive platform knobs, and a custom platform must
know zenoh's name to supply them. Those sections should key on the resolved
backend (`[knobs.<rmw>.tx]`, `[build.<rmw>]`) so the platform declares
"here are my settings for whichever backend is selected" without naming one.

> **Closed by [RFC-0086](0086-unified-configuration-transport-tenant-and-coupling.md)
> D4** (phase-400 W2): the platform schema keys these sections on the resolved
> backend, so `[knobs.zenoh.tx]` in a platform file is now the zenoh instance
> of `[knobs.<rmw>.tx]` rather than a fixed name.

## Amendment 2026-10-18 — the four rulings phase-506 needed

Phase-506 found that D2/D3 had landed for Rust entries and stopped there: the C
and C++ API crates, their config headers, the entry macro and the user facade
still named backends (issues 1297, 1298, 1299, 1300, 1789). Each needed a
decision the RFC had not made. The maintainer took these on 2026-10-18; the
options weighed and the measurements behind each are in phase-506.

### D9 — a C/C++ image's backend arrives through a GENERATED umbrella crate

`libnros_c.a` / `libnros_cpp.a` must CONTAIN the backend (one staticlib, one
registry: phase-241 W11, issue 0436), which is why `nros-c` and `nros-cpp`
carried a feature per backend. The ruling moves that choice out of them: every
C/C++ configure gets the per-configure umbrella `cmake/NanoRosRuntimeCrate.cmake`
already synthesises for workspaces with a Rust node (`nros_ws_runtime`). Its
manifest depends on `nros-cpp` (or `nros-c`) with CAPABILITY features only, and
on the backend crate named by the descriptor's `[rmw.provides.cargo] crate`; its
generated `lib.rs` holds the force-link anchor `rmw_backend.rs` holds today.

* `nros-c` / `nros-cpp` keep `rmw-cffi` (the capability) and lose every
  `rmw-<name>` feature, alias and optional backend dependency.
* No prebuilt archive ships (the release asset is the CLI plus sources,
  measured 2026-10-18), so nothing published breaks. The integrations that run
  `cargo build -p nros-c --features rmw-<x>` themselves — the NuttX app
  Makefile, s32ds, PX4 — move to the same generated crate, emitted by
  `nros configure` for their configuration.
* The `#ifdef NROS_RMW_<X>` + `extern "C" nros_rmw_<x>_register()` chain in
  `rclcpp/node.hpp` has no caller in the headers (registration is the
  generated strong `nros_app_register_backends()`), so it is deleted outright;
  a caller that registers by hand includes its backend's own header.

Rejected: keeping the features as an RFC exception (a third-party backend would
still need an `nros-c` edit — the RFC's acceptance test), and a backend
staticlib beside `nros-c` (two registries; already measured broken).

### D10 — configuration splits into shared ROLES and backend-owned knobs

* Concepts every backend has get a backend-neutral name the API headers read:
  `NROS_LOCATOR` (zenoh's router, XRCE's agent `addr:port`), `NROS_DOMAIN_ID`,
  and transport task priority / stack by ROLE (`rx`, `keepalive`). The
  backend's own Kconfig maps its spellings onto them; `entry_config.h` and
  `zephyr/app_config.h` name no backend.
* A knob only one backend has (zenoh tx batching, XRCE stream history) stays
  backend-named and is a row the backend contributes to the knob registry
  (RFC-0103), from which the C header that carries it is GENERATED per image.
* Session properties (phase-206 W3) stay for run-time options only; a
  compile-time size cannot travel that way.

Old spellings retire on the phase-484 W8 pattern: set, they stop the build
naming their replacement.

### D11 — the descriptor states how to register; the selection facade calls it

> **Amended 2026-11-05 (D13 below, phase-531 W5):** the two macros are
> generated into the entry's own source, or, for an entry a person owns, into
> its adapter crate `<entry>_nros_derived`. `nros::main!` calls them with one
> call shape either way.

Two descriptor fields, filled per backend:

```toml
[rmw.provides.cargo]
crate = "nros-rmw-zenoh"
register = "register"          # called as <crate>::register()
[rmw.capabilities]
needs-type-descriptors = true  # a typed <crate>::register::<T>() per message
```

`nros configure` reads them and generates, in `<entry>_nros_selection`,
`register_backends()` and `register_type::<T>()`. The entry macro, which already
re-roots paths through the selection package, calls those two and names no
backend. Tools that need the list of backends (`nros new --workspace`, colcon's
standalone task) ask the provider scan (`known_rmw()` / `known_rmw_in()`), never
a literal.

### D12 — the user facade does not re-export the RMW seam

`nros::` is the user API (rclrs-shaped, phase-483). The backend seam (`Session`,
`Rmw`, `Transport`, `TopicInfo`, `ClientTrait`, `ServiceTrait`, …) leaves it: a
backend depends on `nros-rmw` directly, as every in-tree backend already does
(measured: one use of the seam through `nros::` outside the facade). What the
macros expand into moves to a doc-hidden `nros::__macro`, and the executor's raw
registration surface to the existing `nros::internals`.

## Amendment 2026-11-05 — the generated entry carries its own selection (phase-531 W5)

### D13 — registration and features are generated into the entry, or into an owned entry's adapter

RFC-0121 D6 builds every image through a generated entry whose `Cargo.toml`
and `main` are regenerated per image. The selection package existed so that a
HAND-WRITTEN manifest would never change on a board, RMW or edition switch.
A generated manifest has no such constraint, so for a generated entry the
indirection has no job left (maintainer decision, 2026-11-05).

* **Features.** The entry generator (`builder::entry::render_manifest`) asks
  the same derivation the facade asks (`facade::derive`) and writes its result
  on the entry's own dependency lines: the edition, the capabilities and
  `needs-type-descriptors` on `nros`; the board's non-RMW defaults plus one
  `rmw-<x>` per linked backend and the edition on the board crate
  (`default-features = false`, as before, issue 0831); the edition and backend
  capabilities on a direct backend dependency (the Zephyr west entry).
  Nothing changes for cargo: the features reach the same packages, by the
  entry's own edge instead of by unification through a second crate.
* **Registration.** `__nros_register_backends!` and `__nros_register_type!`
  (D11) are rendered from the descriptors into the generated `main.rs` /
  `lib.rs`, at crate root above `nros::main!`, as crate-local `macro_rules!`.
  `nros::main!` calls them by bare name, so the macro still names no backend.
  Only two arms call them: the Zephyr arm (`(gated)`) and a `[[bridge]]` entry.
  Every other Rust board registers its backend in the board's boot path
  through the board crate's `rmw-<x>` feature, which the manifest now names
  directly.
* **An entry a person owns keeps a generated adapter crate.** An owned
  entry (one from `nros materialize`, one from `nros new entry`, the seven
  tracked fixture `*_entry` packages) cannot be regenerated, and RFC-0065 D5
  promises that materialising freezes only the SHELL while the derivation
  stays live. So it depends on an adapter crate that `nros configure`
  regenerates: the same features on `nros`, the board crate and a direct
  backend, and the same two macros, `#[macro_export]`ed. A change of RMW,
  edition or capability reaches an owned entry on its next build, as it does
  today. The adapter is the old selection facade with a name for its one role:
  **`<entry>_nros_derived`**, at `<ws>/generated/nros-derived/<entry>/`. The
  name rule is one function in `nros-orchestration-ir`
  (`entry_names::adapter_crate_name`, beside `entry_package_name`, which moves
  there too; not in `leaf_system`, whose leaf half phase-531 W7 retires).
  `facade::write_facade` calls it rather than spelling the name inline. An owned manifest that still names the
  previous spelling, `<entry>_nros_selection` at `generated/nros-selection/`,
  keeps getting its adapter under that spelling, with a warning naming the
  rename, until that migration is no longer needed.
* **One call shape, two definers.** `nros::main!` always expands
  `__nros_register_backends!(…)` / `__nros_register_type!(…)` by bare name. A
  generated entry defines them in its own source. For an owned entry whose
  manifest names the adapter, the macro emits `use ::<adapter>::{…};` first.
  An entry with neither is a build error naming both remedies, as today.
* **What W7 still deletes is the leaf's half only**: `LEAF_SELECTION_DIR`,
  `write_leaf_selection`, `leaf_settings::write_selection` and the macro's
  board-path re-root (`leaf_selection_crate`, `reroot_through`). The seven
  fixture entries reach their board through that re-root today, so phase-531
  W7 step 3 moves them onto the adapter (they name their board crate, and
  depend on `<entry>_nros_derived`), where they stay as owned-entry coverage.
* **C and C++ images are unaffected.** They never used the Rust selection
  package: a CMake configure (Zephyr's C/C++ west applications included)
  registers through the generated strong `nros_app_register_backends()`
  (`cmake/NanoRosLink.cmake`) and gets its backend crate from the
  per-configure umbrella crate (D9).

Worked example, `[image.linux_cyclonedds]` on `linux`, ROS Humble. Before,
the entry depended on its selection package and the package carried the
features:

```toml
# build/posix-cyclonedds/linux_cyclonedds_entry/Cargo.toml (before)
linux_cyclonedds_entry_nros_selection = { path = "../../../generated/nros-selection/linux_cyclonedds_entry" }
nros = { path = "…/packages/api/nros", default-features = false, features = ["alloc", "rmw-cffi", "macros"] }
nros-board-linux = { path = "…/packages/boards/nros-board-linux", default-features = false }

# generated/nros-selection/linux_cyclonedds_entry/Cargo.toml (before)
nros = { path = "…", default-features = false, features = ["needs-type-descriptors", "ros-humble"] }
nros-board-linux = { path = "…", default-features = false, features = ["rmw-cyclonedds", "ros-humble"] }
```

After, the entry states them and there is no second package:

```toml
# build/posix-cyclonedds/linux_cyclonedds_entry/Cargo.toml (after)
nros = { path = "…/packages/api/nros", default-features = false, features = ["alloc", "macros", "needs-type-descriptors", "rmw-cffi", "ros-humble"] }
nros-board-linux = { path = "…/packages/boards/nros-board-linux", default-features = false, features = ["rmw-cyclonedds", "ros-humble"] }
```

and a Zephyr or bridge entry's source opens with the registration the
selection package's `lib.rs` used to hold:

```rust
// build/<coord>/<entry>/src/main.rs (after; a bridge linking zenoh + cyclonedds)
macro_rules! __nros_register_backends {
    () => {{ let _ = ::nros_rmw_cyclonedds_sys::register(); let _ = ::nros_rmw_zenoh::register(); }};
    (gated) => {{ #[cfg(feature = "rmw-cyclonedds")] { let _ = ::nros_rmw_cyclonedds_sys::register(); } /* … */ }};
}
macro_rules! __nros_register_type {
    ("cyclonedds", $t:ty) => {{ let _ = ::nros_rmw_cyclonedds::register::<$t>(); }};
    ($rmw:literal, $t:ty) => {{}};
}
nros::main!(launch = "demo_bringup:system.launch.xml");
```

Rejected, for generated entries: keeping the selection package. It is a
second generated crate per image whose only content is a feature list the
entry's own generated manifest can state, and it needed its own heal and
refresh in `nros build` (issue 1962: a stale facade without the macros stopped
the bridge entries compiling).

Rejected, for owned entries (maintainer decision, 2026-11-05):

- freezing the features into a materialised manifest and warning on drift.
  That contradicts RFC-0065 D5, which keeps the derivation live and freezes
  only the shell (the Expo lesson D5 records);
- an `include!` of generated registration. Features cannot reach cargo
  without a manifest, so this solves half the problem.

## Amendment 2026-11-07 — `nros build` selects an RMW through the provider scan (issue 2295)

**Status: Accepted (user ruling, 2026-11-07); implemented by phase-545
W1–W3 (2026-11-09), issue 2295 resolved. D16 step 3 (Zephyr, `west_app`) is
a follow-up by user ruling (2026-11-09):
[issue 2372](../issues/archived/2372-out-of-tree-rmw-native-sim-west-app.md),
resolved 2026-11-10 (D18 below).** The
ruling: it enables third-party RMW backends on the `nros build` road. Issue
2295 is homed here and stays open until D14–D16 are implemented and D16's
acceptance passes; [phase-545](../roadmap/phase-545-rmw-provider-scan-build-road.md)
implements them.

D5's acceptance test, "a backend added out-of-tree with zero core edits",
passes on the cmake road and fails on `nros build`. Issue 1214 moved the cmake
seam (`nros dev rmw dispatch`) onto `resolve_rmw_in`, which reads the winning
provider's descriptor at selection time. Every CLI build and configure site
still calls `resolve_rmw`, which reads `RMW_ROWS`, the table
`cargo-nano-ros/build.rs` bakes from one checkout's `packages/rmw/`. The sites
are `orchestration/facade.rs` (`derive`, its extra-backend loops, and the
`filter_map(… .ok())` in `render_backend_macros_inner`, which drops an
unresolvable name silently), `orchestration/nros_config.rs` (the load-time
validation), `cmd/codegen_system.rs` (`rmw_token`), `builder/west_app.rs`,
`orchestration/rmw_config.rs` and `orchestration/bridge_gen.rs`. The
capability helpers (`backend_declares_capability`, `backend_states_fact`,
`backends_declaring`, `backend_capability_feature`, `canonical_rmw`,
`known_rmw`) read the same table. An image that declares `rmw = "acme"` for a
workspace provider is therefore refused as an unknown RMW.

### D14 — one answer: the baked table becomes the scan's in-tree root

**Decision.** Every CLI site resolves an RMW name with `resolve_rmw_in` over
a provider scan. `RMW_ROWS` stops being an answer anywhere in `nros-cli-core`.
It is not kept as a fallback for callers with no workspace.

* **The in-tree backends are already providers.** Each of
  `packages/rmw/{zenoh,xrce,cyclonedds,uorb}/nros-rmw-*` carries a
  `package.xml` and an `nros-rmw.toml`. D5's precondition, that a provider
  without a `package.xml` cannot be scanned, no longer holds for this axis.
  Root 0 of the scan gives the same set the table holds.
* **A caller with no workspace still has an SDK root.** Examples are
  `nros new`'s `--rmw` check (`cargo-nano-ros/src/scaffold.rs`,
  `workspace_scaffold.rs`) and help text that lists backends. The SDK-root
  ladder always answers for a working `nros`: the checkout, or
  `share/nano-ros` beside a released binary. Such a caller scans
  `[<sdk root>]` alone (`search_path_over(Some(root), cwd)`). If no SDK root
  resolves, the build has no backend sources either, so the caller fails with
  `nano_ros_root::not_found_help()`. A table that still answered there would
  name backends whose sources are absent.
* **One scan per invocation, scoped.** A whole-checkout walk costs about
  2,000 directories (phase-528 W5 measured this for runners). A new
  `InTreeScope::Rmw`, the sibling of `InTreeScope::Runners`, narrows root 0
  to `packages/rmw/`. User roots keep their full walk. `nros build` and
  `nros configure` compute the scan once and pass it to every site, wrapped
  in a small `RmwIndex` that memoises `resolve_rmw_in` by name. The scan
  already reaches `plan_host_tools`.
* **What stays baked.** `build.rs` still reads the in-tree descriptors. It
  checks their convention fields at compile time (RFC-0087 D4), and the
  existing test that holds the baked rows equal to the scanned ones remains
  the regression net for that check. The table's public lookups
  (`resolve_rmw`, `known_rmw`, `canonical_rmw` and the capability helpers)
  become `#[cfg(test)]` or are deleted. The helpers move onto
  `ResolvedRmwIn` and the descriptor it carries.
* **Errors name the search.** "No package provides rmw `x`; searched: …" is
  D5's message. The silent `filter_map` in `facade.rs` becomes that refusal,
  naming the backend and the image.

Rejected: keeping the table as a fallback. Two answers to one question is
how this issue arose. The fallback would also run in exactly the case where
it is wrong, a workspace that has a provider the table lacks.

### D15 — linking a backend the board crate does not name

D13 links a Rust backend through the board crate's `rmw-<x>` feature, and the
board registers it in its boot path. An in-tree board has no
`rmw-acme` feature, so that edge does not exist for an out-of-tree backend.
The facade already asks whether the board declares the feature
(`crate_declares_feature`) and says nothing when it does not. Today that
means the backend is not linked at all.

**Decision.** Exactly one party registers each backend:

* **The board declares `rmw-<x>`.** Nothing changes: the board links and
  registers the backend.
* **The board does not declare it.** The image registers the backend. The
  generated entry, or an owned entry's `<entry>_nros_derived` adapter, gets a
  direct path dependency on the crate named by `[rmw.provides.cargo] crate`.
  The dependency points at `ResolvedRmwIn::package_dir`, with
  `default-features = false`. Its features are the edition, the backend's
  capability features, and the board descriptor's `platform_feature` when
  the backend crate declares that feature. This is `west_app`'s rule today,
  stated once. If the crate's `Cargo.toml` `[package].name` differs from the
  descriptor's `crate`, the configure is refused.
* **Registration.** The facade renders `__nros_register_backends!` with the
  backends of the second kind only. `nros::main!` calls it on every arm, not
  only the Zephyr and bridge arms. For an image whose board registers its
  own backend the macro is empty, so no backend is registered twice and the
  in-tree images expand as they do today.
* **A backend with no `[rmw.provides.cargo]`** (a cmake-only backend) on a
  cargo-rooted image is refused with D7's message. A C or C++ image is
  unchanged: D9's umbrella crate already takes the crate from the
  descriptor.
* **Patches.** The backend crate depends on `nros-rmw` and its siblings by
  version. The entry's `[patch]` set (`cmd::build::registry_patches`)
  already covers every SDK crate, so these resolve to this SDK with no new
  rule.

**`west_app`.** `backend_dir` (a walk of
`<sdk>/packages/rmw/{zenoh,cyclonedds,xrce,uorb,dds}/<crate>`) is deleted.
The backend's directory is the scan's answer,
`ResolvedRmwIn::package_dir`, so a backend outside the SDK root is found the
same way as one inside it. Its "warn and link no Rust backend" arm becomes a
refusal: a descriptor whose `crate` is not at its own package directory is
the provider's error, and the scan answer is authoritative.

> **D15 as amended, user ruling 2026-11-07.** Four rulings replace the
> bullets above where they disagree. Ruling 1 was revised the same day; its
> first form is struck below.
>
> 1. **Registration.** `__nros_register_backends!` registers, on each arm,
>    exactly the backends the entry depends on directly. The bridge arm
>    (`()`) keeps its `bridge_entry_deps`, unchanged. Zephyr's `(gated)` arm
>    is unchanged. A backend D15 adds as an entry path dependency is
>    registered through the `(image)` arm, which the facade renders only when
>    the image has such a backend. `nros::main!` calls `(image)` on the
>    ordinary (OwnedSpin and RTIC) arms when the entry's registration source
>    defines it, after `before_boot` and `setup_transport`. A backend that
>    arrives through the board's `rmw-<x>` feature is registered by the board,
>    as today, so no arm names it for the ordinary path. The in-tree images
>    expand as before.
>
>    ~~The macro keeps meaning "every linked backend" and `nros::main!`
>    calls it on every arm.~~ Rejected the same day: a `::<crate>` path
>    resolves only for a direct dependency of the entry, and a backend linked
>    through the board's feature is not one, so calling the macro on every
>    arm does not compile.
> 2. **West half.** On an image with a west half, the west build's backend
>    dependency (`nros-rmw-<x> = {…, optional = true}` plus `[features]
>    default` in the west entry) is D15's dependency. D15's entry-side path
>    dependency applies only to an image with no west half. Zephyr output is
>    unchanged.
> 3. **Crate directory.** The backend crate's directory is
>    `package_dir.join(register_dir)` when `crate` is the register crate,
>    else `package_dir`. The configure is refused when that directory's
>    `Cargo.toml` `[package].name` differs from `crate`. This reproduces the
>    deleted `backend_dir`'s answer for all four in-tree backends (xrce's
>    `nros-rmw-xrce-cffi` sits at `../nros-rmw-xrce-cffi`). A
>    `[rmw.provides.cargo]` table with no `crate` key counts as cmake-only
>    here: a cargo-rooted image whose board lacks `rmw-<x>` is refused with
>    D7's message. Cyclone DDS on a board that declares `rmw-cyclonedds` is
>    unaffected.
> 4. **Owned entry with no registration source.** On the ordinary arms
>    (not Zephyr, not a bridge), a hand-written entry that names neither its
>    adapter nor macros of its own registers nothing itself: the board
>    registers, as today. `no_selection_error` stays reachable only on the
>    Zephyr and bridge arms. An owned entry whose image names a backend the
>    board does not link, and that depends on neither its adapter nor the
>    backend crate, is refused at configure: nothing would link it.

### D16 — acceptance and gate

**Acceptance test** (1214's, on this road). This is a fixture workspace,
`packages/testing/nros-tests/fixtures/out-of-tree-rmw/`. It holds
`src/acme_rmw/` (a `package.xml` announcing `rmw acme`, an `nros-rmw.toml`
and a cargo crate on `nros-rmw`) plus a talker package and a bringup whose
image is `board = "linux"`, `rmw = "acme"`. To keep the fixture small, the
crate implements the seam by delegating to `nros-rmw-zenoh`. It is out of tree
in the way that matters: nothing under `packages/` names it.

1. `nros build` builds the image with no edit outside the fixture. The test
   asserts that the generated manifest path-deps `acme_rmw` and that the
   register macro names it.
2. The native e2e harness runs the image against a router and sees the
   talker publish through backend `acme`.
3. The same image with `board = "native_sim"` builds through `west_app`,
   which proves D15's directory rule.

Unit tests come first, one per site: the facade, `nros_config` load,
`codegen_system`, `rmw_config`, `bridge_gen` and `west_app`. Each takes a
scan that holds an `acme` provider and asserts the out-of-tree answer.

**Gate.** `check-rmw-resolve-sites` runs on the fast lane. It refuses
`resolve_rmw(`, `RMW_ROWS` and the static capability helpers in
`packages/cli/nros-cli-core/` and `packages/cli/cargo-nano-ros/src/`. The
exceptions are `rmw_resolver.rs`'s own tests and `build.rs`, and the
allowlist is empty once the migration lands. Steps 1 and 3 run in
`check-cli-tests`. Step 2 runs in the native e2e lane, beside 1214's cmake
fixture.

Left to the implementing phase (the 2026-11-07 ruling accepted D14–D16
without deciding it): whether step 3 (Zephyr) belongs in this RFC's
acceptance or in a follow-up phase, since it needs the Zephyr SDK on the
lane that runs it.
Decided 2026-11-09 (user ruling): a follow-up,
[issue 2372](../issues/archived/2372-out-of-tree-rmw-native-sim-west-app.md).
Landed 2026-11-10 with D18: the `workspace-zephyr-out-of-tree-rmw` row builds
the image on the Zephyr lane, `out_of_tree_rmw_build.rs` asserts the west
application and the Kconfig choice in `check-cli-tests`, and
`out_of_tree_rmw_zephyr_e2e.rs` runs it against a router.

## Amendment 2026-11-10: the host peer is a declared fact (D17, issue 2381)

**Status: Implemented with issue 2381 (2026-11-10). The rulings below were made in that fix and are open to review.**

`nros run` decided what to start on the host side of an image's link from a
list of RMW names in `run_exec::host_side`: `xrce` started an XRCE agent,
`zenoh` (or no RMW at all) a zenoh router, and any other name nothing. A
third-party backend that speaks zenoh, such as phase-545 W3's `acme`, got no
router. The image then ran with nobody to dial, and nros said nothing. This is
D5's closed-list shape one verb over.

**D17. A backend declares what it needs on the host side of a link:**

```toml
[rmw.host]
peer = "zenoh-router"   # or "xrce-agent", or "none"
```

The vocabulary is CLOSED, unlike `[rmw.capabilities]`, because nros has to
know how to start each value. A backend never names itself here. It names the
peer it needs, so any number of zenoh-based backends share `zenoh-router`.
`[rmw.link]` is not reused, because it holds link-time facts and this is a
run-time one.

| value | `nros run --router auto` starts |
| --- | --- |
| `zenoh-router` | `rmw_zenohd` on the image's locator (or reuses one already there, issue 2315); a host image with no locator gets the zenoh default |
| `xrce-agent` | a micro-XRCE-DDS agent on the locator's port, or on the serial endpoint |
| `none` | nothing (DDS discovery, a target-local bus) |

**Rulings.**

- **In-tree descriptors must state it.** `cargo-nano-ros/build.rs` refuses an
  in-tree descriptor without it, and so does `check-rmw-descriptors` (S3),
  which reads the vocabulary from the parser's `HOST_PEERS`. The four in-tree
  descriptors show the vocabulary: zenoh `zenoh-router`, xrce `xrce-agent`,
  cyclonedds and uorb `none`.
- **A missing value is unknown, never `none`.** For an out-of-tree descriptor,
  the parser leaves the field empty. `nros run --router auto` (and
  `nros flash --monitor`) then refuses before anything starts. The refusal
  names the descriptor and the line to add, and says that `--router none` or
  `--router <locator>` still run. Reading the gap as `none` is exactly the
  silent no-router run this amendment fixes. It is the same rule as
  `[rmw.facts]`: a fact the descriptor does not state is unknown. A value
  outside the vocabulary is a parse error.
- **The plan carries the fact.** The run planner resolves the image's RMW
  through the workspace's RMW index (D14). It is the same index the build
  uses, so in-tree and out-of-tree backends take one path. The planner puts
  the peer on the plan's link as `host_peer`, with `link.host_peer`
  provenance naming the descriptor, so `--dry-run --why` shows it. The field
  is optional and additive within run-plan protocol 1. A runner ignores it,
  and a plan without it is refused under `--router auto` rather than guessed
  at.
- **No second default RMW.** `host_side` used to treat an unset RMW as zenoh.
  That is gone. The plan's RMW is already resolved by the one ladder,
  `SystemToml::resolved_rmw` (`[image]` > `[image_defaults]` > `[system]` >
  the toolchain default), at the build's parse boundary (`effective_images`,
  issue 1304).

**Gate.** The `run_exec` test `the_run_path_names_no_rmw` refuses an RMW name
as a string literal in the non-test code of `run_exec.rs` and `run_plan.rs`.

## Amendment 2026-11-10: the Zephyr module backend is a declared fact (D18, issue 2372)

> **Amended by [RFC-0140](0140-configuration-registry.md) D6 (2026-11-19,
> implemented by phase-581 W8).** The closed vocabulary below is open: a
> backend with its own Zephyr code states `[rmw.zephyr] module = "<dir>"`, the
> hook adds that directory to `ZEPHYR_EXTRA_MODULES`, and the choice member
> `NROS_RMW_<OWNER>` is rendered from the descriptor. `ZEPHYR_MODULE_BACKENDS`
> is derived from the provider scan, not a literal (the note under D18 says
> how).

**Status: Implemented with issue 2372 (2026-11-10), which also lands D16
step 3. The rulings below were made in that fix and are open to review.**

D16 step 3 builds the out-of-tree `acme` image on `board = "zephyr"`
(native_sim) through `west_app`. `west_app` already resolved the backend
through the scan (D14) and depended on its crate at
`ResolvedRmwIn::package_dir` (D15 rulings 2 and 3). The configure still
failed, in two places that knew backends by name:

- the module hook's Kconfig render (`leaf_kconfig::rmw_symbol`) mapped the
  image's `rmw` onto `choice NROS_RMW_BACKEND` through a closed table, so
  `acme` was refused ("has no Zephyr backend");
- `nros_check_image_agreement` compared Kconfig's choice with the image's
  `rmw` by name, so even a correct choice (`zenoh`) was refused as a
  disagreement with `acme`.

A Zephyr image always selects exactly one member of the module's choice, and
the member decides what the module compiles (zenoh-pico's Zephyr port, the
XRCE client, the Cyclone C++ library) and which knobs exist. A backend built
over one of those needs that member. `acme` delegates to zenoh, so it needs
`NROS_RMW_ZENOH`.

**D18. A backend declares the Zephyr module backend it is built over:**

```toml
[rmw.zephyr]
module_backend = "zenoh"   # or "xrce", or "cyclonedds"
```

The vocabulary is CLOSED (`ZEPHYR_MODULE_BACKENDS` in `rmw_descriptor.rs`)
because the module's choice is: it is the module's members, not a list of
RMWs. (Amended by RFC-0140 D6, phase-581 W8: the set is no longer a literal.
It is derived from the provider scan, `RmwIndex::zephyr_module_backends`: the
in-tree backends whose `module_backend` names themselves plus every backend
that is its own Zephyr module, `[rmw.zephyr] module`. The unit test below
compares that derived list with the members rendered into `zephyr/Kconfig`.) As with D17, a backend never names itself here; it names the member it
needs.

**Rulings.**

- **The in-tree backends state their own name.** zenoh, xrce and cyclonedds
  each state `module_backend = "<own name>"`. uorb has no Zephyr build and
  states nothing. A unit test holds the vocabulary equal to the Kconfig
  render's choice table and every member present in `zephyr/Kconfig`.
- **Left out means "no Zephyr build".** A Zephyr image whose backend states no
  `module_backend` is refused at configure, naming the descriptor's directory
  and the line to add. There is no default member: the module's own default
  (zenoh) would compile a stack the backend may not use.
- **The Kconfig render reads the descriptor through the provider scan.**
  `nros dev image leaf-system --kconfig-out` resolves the image's `rmw` with
  `rmw_index::for_dir` (D14), the index `nros build` uses, and maps
  `module_backend` onto the choice. It also prints the descriptor as a
  `NROS_LEAF_KCONFIG_INPUT` row, which the hook adds to
  `CMAKE_CONFIGURE_DEPENDS`, so editing the descriptor reconfigures.
- **An alias is refused on Zephyr.** `nros::main!`'s Zephyr arm selects the
  backend by the image's `rmw` word (below), and the registry knows only the
  canonical name, so `rmw = "rmw-zenoh"` is refused naming `zenoh`. Before
  this amendment the closed table refused every alias anyway.
- **The agreement check compares the module backend.** `nros dev image facts
  --cmake` emits `NROS_IMAGE_ZEPHYR_MODULE_BACKEND` beside `NROS_IMAGE_RMW`.
  `nros_check_image_agreement` compares Kconfig's choice with it when it is
  set, and with the name otherwise. For every in-tree backend the two are
  equal.
- **The Zephyr arm selects the declared backend.** On a Zephyr image the
  entry's `(gated)` arm registers the image's backend, and the module's
  `nros_app_register_backends()` then registers the C entry of the Kconfig
  member. For an in-tree backend that is the same name again, which
  overwrites. For `acme` it registered a second backend, `zenoh`. The image
  booted on `acme` only because `NROS_RMW_MAX_BACKENDS` is derived as 1 and the
  gated arm runs first, so zenoh's registration failed silently. D15's
  baked-selector rule (phase-545 W3) did not reach this arm: the arm renders
  no `(image)` call, and it opens through `Context::baked()`, which never
  reads `NROS_BOOT_CONFIG`. The arm now applies the image's declared `rmw` to
  the executor config it opens with (`config.rmw(..)`). An image naming no
  RMW selects nothing, as before.

## Amendment 2026-11-11: one owned entry serves several images (D19, issue 2406)

**Status: Accepted (maintainer ruling, 2026-11-11, option 1 of issue 2406).
Implemented in phase-531 W6, on the cargo road and the CMake road.**

D13 made an owned entry ONE image's program: `leaf_system::claiming_image`
refused a second claim, the adapter was written from one image, and the cargo
road found an owned entry only at `src/<image>_entry`. A program that keeps
its own `main` and is built for several images (one per RMW, or a plain and a
configured build) then had no workspace shape. Issue 2406 lists the sites.

### D19 — an owned entry named by several images

* **The claim.** An image names its owned entry with `[image.<id>] entry =
  "<pkg>"`, and SEVERAL images of one bringup may name the same package.
  Images in two bringups naming one entry stay an error. Where one image is
  meant, the reader is told which: `nros build` and `nros materialize` pass
  the image they are working on (`claiming_image_as`), and `nros::main!`
  (compiled inside that build) reads it from `NROS_IMAGE`, which the image's
  settings file sets in `[env]`. A question every claimant answers alike
  ("is this package an entry", "which board") takes the first claim
  (`claiming_image_any`), provided the claims agree on the board. Any other
  multi-claimed lookup with no image named is an error listing the claims. An
  entry claimed once behaves as before.
* **Every road finds it by name.** The cargo road builds the package
  `[image.<id>] entry` names (a directory or a `Cargo.toml` / `package.xml`
  name under `src/`), as the west road already did, and falls back to
  `src/<image>_entry` only when the image names none. A named entry that does
  not resolve is an error naming the image, never a generated entry in its
  place. One resolver (`cmd::build::owned_entry_dir`) serves entry generation,
  the generated-output claims and the cargo root.
* **One adapter, one feature per image.** The adapter stays one crate at
  `generated/nros-derived/<entry>/`. For an entry several images name it holds
  every image: each image gets a cargo feature, `image-<id>`, turning on
  exactly the dependencies and features its own single-image adapter would
  have stated (every dependency is `optional = true`, featureless), and its
  registration macros and re-exports sit in a module compiled only under that
  feature and re-exported at the crate root. `nros build` turns on
  `--features <entry>_nros_derived/image-<id>`. With none on, the crate is a
  `compile_error!` naming the remedy.
* **Why features, not one adapter per image.** The draft of this amendment
  wrote one adapter per image under the image's `build/<coord>/` and had each
  image's settings file `[patch]` the entry's registry-style dependency onto
  its own. That moved the entry's `Cargo.lock` on every image switch, so it
  needed a `cargo update -p <entry>_nros_derived` before each build and a
  fixture builder that serialised one entry's rows. One crate whose content
  does not depend on which image was built last needs neither: the lock
  covers every image's edges and does not move between them (measured on
  `bins/message-info-observer`: the same `Cargo.lock` before and after
  building the second image), and two images can build at once. It is the
  shape a single-package leaf's shared selection already used for its
  backend macros (`render_backend_macros_gated`).
* **An optional backend dependency stays the entry's.** An owned entry's
  `nros-rmw-*` dependency marked `optional = true` belongs to one of the
  entry's own features (`zenoh-reply-slots = ["dep:nros-rmw-zenoh"]`), so the
  adapter does not re-declare it: re-declaring it would link that backend
  into every image, including one built for another backend.
* **An owned entry's own features.** `[image.<id>] node_features` (RFC-0121
  D9) names the cargo features of the image's Rust packages. For an image
  built from an owned entry it names the ENTRY's own `[features]`, turned on
  with `--features` on the cargo command line, because the entry is the cargo
  root and no dependency edge can turn on a root's feature. Same key, same
  `<package>/<feature>` form, same refusal for a feature the entry does not
  declare. A node package's feature is reached through an entry feature that
  forwards to it. A `[[workspace_fixture]]` row restates the list as
  `node_features`, as for a generated entry.
* **No launch.** A bringup whose every image names an owned entry runs those
  entries' own `main`s, so it needs no `launch/` and no `[[component]]` row;
  `nros configure` does not warn about one and the fixture manifest checks the
  entry package instead.

What it does not change: a generated entry, which already names nothing per
image in a tracked file, and an entry claimed by one image, whose adapter is
byte-identical to before.

**The CMake road.** C and C++ applications take the same claim rule and have
no adapter (D13: a CMake configure registers through its generated
`nros_app_register_backends()`). Each image is its own configure (its RMW is
in the coordinate), and the generated root already adds the owned entry as a
subdirectory (`pkg/<name>/`), so an image naming it emits no entry target of
its own (`owned_entry_dir`, the same resolver). A configure whose images all
build owned entries and whose bringup has no launch file names no `SYSTEM`,
so `nano_ros_workspace` skips the plan step it has nothing to plan for. The
executable is whatever the entry's own `CMakeLists.txt` names. Verified on
the linux C and C++ talkers, three images each (zenoh, xrce, cyclonedds).

**A generated launch file outlives its rows.** `nros configure` generates a
bringup's launch file from its `[[component]]` rows (RFC-0121 D3) and resolves
a model from it. A bringup whose rows are all removed (an owned-entry bringup
needs none) now has both removed by the next sync, rather than keeping a
model that sizes the image for components it no longer has.

## Amendment 2026-11-20: an owned entry with several executables (D20)

**Status: Accepted (user ruling, 2026-11-20). Implemented (2026-11-22, phase-583 W1–W5).**

D19 made one owned entry serve several images, but each image runs one
program: whatever the entry's own `CMakeLists.txt` builds. A package that
builds several programs (a set of test programs, say) had no shape. `nros
run` refused it, and on the RTOS carrier roads a second registration was
dropped silently (issue 2744, now a configure error until D20 lands).

### What was measured

Measured on rv-virt-threadx, threadx-riscv64, in C.

- **Two own-`main` programs** (`nano_ros_add_executable` twice) in one owned
  entry: one configure builds two complete firmware ELFs, 5,905,624 and
  5,905,632 bytes, each with the kernel entry. Both boot under QEMU through
  `nros run --plan`.
- **Two `nros_components_register_node(… DEPLOY threadx)` calls**: one
  firmware, named after the package, holding the first component only (issue
  2744).
- **Facts that assume one program per image:**
  - the stack-floor report, one per build dir keyed `<bringup or
    entry>@<board>`;
  - the sizing descriptor, one per entry;
  - the run plan's single `elf`;
  - `nros build`'s one run line.

### D20 — a program is chosen at run time, as in ROS

- **The ROS convention.** A package holds many executables, chosen when it
  runs: `ros2 run <pkg> <exe>`, or launch `<node pkg="…" exec="…">`. nano-ros
  takes the same rule, on native and RTOS alike.
- **Choosing.** An image's program is:
  - its entry's ONE executable; or
  - the one `nros run <image> --exec <name>` names; or
  - the one its bringup's launch file names with `<node pkg="<entry>"
    exec="<name>">`.

  The SystemModel already carries `pkg` and `exec` for every node, and the
  generated-entry road already keys components by them. Several
  executables with none named is refused, listing them and saying to name
  one with `--exec`.
- **No `[image]` key.** The choice belongs to the run, as in ROS. An image
  key would restate what a launch file's `exec` already states.
- **An owned-entry bringup MAY carry a launch file.** D19 said such a
  bringup needs none, and with one program it still needs none. With
  several, its launch file is one of the two ways to name the program.
- **RTOS: one firmware per executable.** An RTOS executable is a whole
  firmware image, not a process. Each program is linked as its own image
  (kernel, network stack, startup). Choosing one at run time picks which
  ELF the QEMU, flash or serial road loads; those roads already take one
  `elf`.
- **One carrier per `EXECUTABLE`.** A registered component's carrier is
  named for its `EXECUTABLE`, as `rclcpp_components_register_node` makes one
  executable per node. The target is `<pkg>__<exe>`, because CMake target
  names are global and two packages may both have a `talker`. Its
  `OUTPUT_NAME` is `<exe>`, and its generated entry TU lives in a per-exe
  directory.
- **Zephyr: one program per package, for now (issue 2746).** A west build is
  ONE image: `find_package(Zephyr)` makes one `app` target linked into one
  `zephyr.elf`, and every nano-ros program on that road is appended to it.
  Measured on native_sim with a second own-`main` program in
  `examples/zephyr/c/talker`: the link fails with `multiple definition of
  'main'`. So a second program in a Zephyr package is refused ("Zephyr
  builds one program per package; split the package"). That is a gap in
  this rule, not part of it: sysbuild, one child image per executable, is
  the tracked route.
- **Per-program facts are keyed per executable.** The stack-floor report and
  the sizing descriptor of an owned entry with several executables are
  keyed `<entry>/<exe>@<board>`. One key per program, so no report
  describes one program while claiming to be the image's.

### What D20 does not change

- A generated entry: its program is the one nano-ros writes.
- An owned entry with one executable: it runs as today (#4391), with
  nothing to name. Only the artifact NAME of a registered-component
  carrier moves, to its `EXECUTABLE`.

## What this does NOT change

* **The vtable ABI.** RFC-0035 is not the gap. A backend still populates
  `nros_rmw_vtable_t` and self-registers (through `RMW_INIT_ENTRIES` when this
  was written; since RFC-0042 §D3.3, through an `.init_array` ctor on hosted targets and an explicit
  `register()` on `target_os = "none"`, `packages/rmw/cffi/src/section.rs:1-27`).
* **Requiring a Cargo manifest from every backend** — explicitly rejected.
  `nros-rmw-xrce` (C) and `nros-rmw-uorb` (C++) have no `Cargo.toml` and should
  not gain one; mandating it would force cargo-driven builds and destroy the
  language neutrality the C ABI buys. The descriptor is a plain declarative file,
  in the `nros-sdk-index.toml` / `nros-board.toml` idiom, not any language's
  build manifest.
* **Cyclone's CMake route.** It stays; it stops being *special*. A descriptor
  saying `driver = "cmake"`, `needs_cxx_linker = true` is a backend describing
  itself, not the toolchain knowing its name.

## Verification

The point of the RFC is falsifiable by grep, which is how it should be gated:

* `packages/core/**` and `packages/api/nros{,-c,-cpp}/**` contain no
  `zenoh|xrce|cyclonedds|uorb` outside prose/comments — a `check-rmw-agnostic`
  gate in the spirit of `check-ffi-struct-mirrors`.
* `nros_rmw_dispatch` has no backend name in it.
* Adding a backend touches no file outside its own package plus one descriptor
  discovery path. **The acceptance test is a fifth backend added out-of-tree
  with zero core edits** — until that is demonstrated the RFC is unproven,
  because every closed list in this area looked open until someone tried.

## Open questions — answered 2026-08-10

### Q1 — Discovery: a search path of WORKSPACES, scanned at source time (see D5)

Answered twice and superseded twice. First "copy the board triple" (registry +
descriptor + gate) — rejected, a registry is a list that drifts. Then "name plus
a search path" — right, but vague about what the path contains.

Settled: **an ordered list of workspace ROOTS, defaulting to
`[<nano-ros root>, <user workspace>]`, scanned for `package.xml` at source
time.** Two accepted sources, both in the user's repo; no installed index, no
env var. The nano-ros tree is the first entry rather than a special case.

The rationale that makes this more than a preference: colcon's index is reached
by sourcing `setup.sh` and therefore **exists only after an install step**, and
our per-target static artifacts have no such stage. Source-time scanning is
forced by the target.

Remaining sub-questions, none blocking the RFC:

* **Shadowing.** A workspace provider overlaying a nano-ros one is a legitimate
  workflow (testing a patched backend). Allow it, warn with both paths — silently
  ignoring the user's copy would be worse.
* **Scan cost and invalidation.** Two source trees walked per configure, cached
  into `build/nros/`. The cache key is the fiddly part and is the
  `CONFIGURE_DEPENDS` class this repo already knows how to get wrong.
* **Topological order.** A provider in `src/` may need building before the
  consumer links it, and `nano_ros_workspace(SUBDIRS …)` is an explicit list
  today. Discovery becomes scheduling; this is the piece with real teeth and it
  is unchanged by anything above.
* **`<depend>` is already in `package.xml`** and could supply that order rather
  than a second dependency declaration — worth using, since the file is being
  parsed anyway.

### Q2 — `has_rmw`: three quarters of it is already dead code

**Resolved, and D2 gets smaller.** `nros-node` declares these features:

```
default std alloc scheduler-* rmw-cffi __cyclonedds-link signal-fd-wake
wake-latency-probe rmw-lending posix-serial ros-* log safety-e2e
unstable-zenoh-api stream ffi-sync param-services lifecycle-services
```

There is **no `rmw-zenoh`, `rmw-xrce` or `rmw-uorb` feature**. So in
`build.rs`, three of the four disjuncts can never fire:

```rust
let has_rmw = env::var("CARGO_FEATURE_RMW_ZENOH").is_ok()   // no such feature
    || env::var("CARGO_FEATURE_RMW_XRCE").is_ok()           // no such feature
    || env::var("CARGO_FEATURE_RMW_CFFI").is_ok()           // the only live one
    || env::var("CARGO_FEATURE_RMW_UORB").is_ok();          // no such feature
```

`has_rmw` is already `rmw-cffi` alone — a capability trigger wearing a
four-backend disguise, left over from before the phase-248 cffi convergence.
D2 is therefore a rename plus a deletion of dead disjuncts, not a semantic
change.

The comment above that block also claims `has_rmw` is set "when compiling for
tests (unit tests use MockSession)". **There is no such branch in the code.**
Fix the comment or restore the behaviour, but do not carry the claim forward
unexamined.

### Q2b — `unstable-zenoh-api` in core is DEAD, so this is a deletion

`nros-node` declares `unstable-zenoh-api`, but tree-wide it is referenced by no
other manifest and by no `cfg` — its only mention in core source is a doc
comment in `executor/handles.rs`, and the seam actually described there is
`rmw-lending`, which is already capability-named.

The live chain lives entirely in the backend, where it belongs:
`nros-rmw-zenoh[unstable-zenoh-api]` → `zpico-sys[unstable-zenoh-api]` →
`#define Z_FEATURE_UNSTABLE_API`.

So core's copy is a dead declaration: **delete it**, no mechanism required. The
user-facing question it raises — how a user turns that capability on without
core naming it — is answered by D6.

### Q3 — uorb is NOT special; the three disagreeing lists are the bug

**Resolved: a gap, not a deliberate bypass.** `uorb` is a first-class
`NROS_RMW` value in two places and fatal in a third:

| site | accepts |
| --- | --- |
| `cmake/NanoRosFeatureSet.cmake` (validator) | zenoh, xrce, cyclonedds, **uorb**, none |
| `packages/api/nros-cpp/CMakeLists.txt` (own `if/elseif`) | zenoh, xrce, cyclonedds, **uorb** |
| `NanoRosRmwDispatch.cmake` (generated from `resolve_rmw`) | zenoh, xrce, cyclonedds — **`FATAL_ERROR` on uorb** |

uorb never reaches the dispatch because the PX4 shell (`integrations/px4/`)
`add_subdirectory`s the backend and links the `nros_rmw_uorb` target directly.
That is how the inconsistency has survived: the path that would fail is the one
uorb does not take.

**uorb is not a special backend and should not be modelled as one.** It behaves
exactly as the others do — it populates the vtable and self-registers. What is
unusual is its *consumer*: PX4 links it through the `integrations/px4/` shell for
direct app interop, rather than through a nano-ros entry. That is a property of
the deployment, not of the backend, and a descriptor describes the backend.

Two consequences. The descriptor set **must** cover uorb, on equal terms. And
D5 must absorb **all three** lists — the first draft replaced only the dispatch,
which would leave two still disagreeing and the RFC's own strongest evidence
unfixed.

### Q4 — sequencing against issue 0493

**Sequence, do not parallelise, and 0493 goes first.** Both touch the
`nros-c` / `nros-cpp` feature tables: 0493's provider work decides which
staticlib owns the nros symbol set, and D2/D3 here rewrite the feature rows that
put backends into that archive. 0493 is also still diagnosing — its central
question ("why does one staticlib bundle two identities?") is unanswered, and
building a descriptor mechanism on top of an unexplained linking model risks
encoding the bug into the declaration format.

The cheap ordering: land 0493's measurement, then Q2/Q2b (pure deletions and a
rename, no new mechanism), then D1/D5, then D4 last as the only genuinely new
machinery.

## Changelog

- 2026-11-05: D13 — a generated entry carries its features and backend
  registration itself. An owned entry keeps a generated adapter crate, renamed
  `<entry>_nros_derived`, which carries both (maintainer decision, option A;
  phase-531 W5). D3 and D11 carry pointers.
- 2026-11-07: D14–D16 proposed, then accepted the same day (user ruling: it
  enables third-party RMW backends). Not yet implemented (issue 2295).
  `nros build` and `nros configure` resolve an RMW through the provider scan,
  and the baked table is no longer an answer. A backend the board crate does
  not name is linked and registered by the image. `west_app` takes the
  backend directory from the scan. The acceptance test and gate are an
  out-of-tree `acme` backend built through `nros build`, plus
  `check-rmw-resolve-sites`. D5 carries a pointer.
- 2026-11-07: D15 amended by user ruling (phase-545 W2): the register macro
  names exactly the entry's direct backend dependencies on each arm, with
  D15's backends on an `(image)` arm the ordinary `nros::main!` arms call; a
  west half's backend dependency is D15's dependency; the crate directory is
  `package_dir` joined with `register_dir` for the register crate, and a
  `[rmw.provides.cargo]` table with no `crate` counts as cmake-only; an owned
  entry with no registration source leaves registration to the board, and
  one whose backend nothing links is refused. The first form of the
  registration ruling ("every linked backend on every arm") was revised the
  same day: `::<crate>` paths resolve only for direct dependencies.
- 2026-11-10: D17 (issue 2381). A backend declares the peer it needs on the
  host side of a link, `[rmw.host] peer = "zenoh-router" | "xrce-agent" |
  "none"`. In-tree descriptors must state it, and for an out-of-tree one a
  missing value is unknown, so `nros run --router auto` refuses it. The run
  plan's link carries it as `host_peer`, and `host_side` keeps no RMW name
  list.
- 2026-11-11: D19 (issue 2406, maintainer ruling option 1). One owned entry
  may serve several images: the claim rule allows several images of one
  bringup, the cargo road finds the entry by `[image.<id>] entry`, the
  entry's one adapter holds every image behind an `image-<id>` feature the
  build turns on, and `node_features` turns on the entry's own features with
  `--features`.
- 2026-11-20: D20 (user ruling). An owned entry may build several
  executables, and the run chooses one: `nros run <image> --exec <name>`, or
  the bringup's launch `exec`. One executable needs no choice, and several
  with none named are refused. There is no `[image]` key. On RTOS each
  executable is its own firmware: carriers become one per `EXECUTABLE`
  (target `<pkg>__<exe>`, `OUTPUT_NAME <exe>`), and stack-floor and sizing
  facts are keyed per executable.
