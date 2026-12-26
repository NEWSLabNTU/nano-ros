//! Build script. Four responsibilities:
//!
//! 1. Phase 104.B.1 — read `NROS_RMW_MAX_BACKENDS` (env var, default
//!    8) and re-emit it as a `cargo:rustc-env` so the crate's source
//!    can read it via `env!("NROS_RMW_MAX_BACKENDS")`. Mirrors the
//!    `NROS_EXECUTOR_MAX_CBS` pattern in
//!    `nros-node`. Cortex-M0+ users can drop to 2; bridge users on
//!    companion-class hardware can bump to 16. Range [1, 64];
//!    values outside the range fail the build.
//!
//! 2. phase-454 W6.e (RFC-0100 D5) — take the DEFAULT for three of those
//!    pools from the image's sizing descriptor instead of from a literal.
//!    RFC-0100 D5's cffi row is three counts and this is where they land:
//!
//!    ```text
//!    NROS_RMW_MAX_BACKENDS      [image] backend_count
//!    NROS_RMW_MAX_NODES         [image] node_count
//!    NROS_RMW_SUBSCRIBER_SLOTS  [image] subscriber_count
//!    ```
//!
//!    `NROS_RMW_MESSAGE_INFO_SLOTS` is NOT among them and must not be:
//!    `MessageInfoSlot`'s width is cfg-dependent (`alloc` + `safety-e2e` add
//!    three fields), which is why it carries a documented deliberate
//!    non-annotation in `lib.rs` rather than a formula. Neither is the
//!    subscriber pool's slot WIDTH, and D5 rules that one out by name: no user
//!    fact answers "how big is a backend's private state struct". It is an
//!    AUTHORED ladder knob instead — `NROS_RMW_SUBSCRIBER_SLOT_BYTES`, item 4
//!    below (issue 1322).
//!
//! 3. issue 1322 — `NROS_RMW_SUBSCRIBER_SLOT_BYTES`, the subscriber pool's slot
//!    WIDTH, which used to be a bare `1024` in `rust_adapter.rs`. It is a
//!    different quantity from `NROS_RMW_SUBSCRIBER_SLOTS` (how MANY slots) and
//!    sharing one lever between them made a handle that did not fit answerable
//!    only by the knob that cannot fix it. AUTHORED over the RFC-0049 ladder,
//!    never derived (item 2 above); the FLOOR is a `const` guard beside the pool,
//!    the only place that can see the handle type.
//!
//! 4. Phase 115.G.4 — compile `tests/c_stubs/c_stub_transport.c`
//!    into a small static lib for the second-language smoke test.
//!    Gated behind the `c-stub-test` Cargo feature so consumers of
//!    `nros-rmw-cffi` that vendor it without a C toolchain on the
//!    build host aren't forced through the cc invocation.

use nros_platform_config::platform_config::{BuildRungs, RmwKnobs};
use nros_sizing_descriptor::{Fact, SizingDescriptor};

fn main() {
    // Hand this crate's resolved features to its direct dependents as `links`
    // metadata (`DEP_<LINKS>_FEATURES`). `nros`'s build script passes them on
    // to the size probe, which has to build this crate with the features the
    // linked build unified, not only those its consumer named.
    {
        let mut features: Vec<String> = std::env::vars()
            .filter(|(_, v)| v == "1")
            .filter_map(|(k, _)| {
                k.strip_prefix("CARGO_FEATURE_")
                    .map(str::to_ascii_lowercase)
            })
            .collect();
        features.sort();
        println!("cargo:features={}", features.join(","));
    }

    // phase-400 W6 — the platform/board rungs for `[knobs.rmw]`, resolved once.
    // `None` when no lane named a platform, which is every out-of-tree consumer
    // and every plain `cargo build` here; the builtins then stand.
    let rungs = BuildRungs::from_build_env()
        .map(|r| r.rmw_rungs())
        .unwrap_or_default();
    // phase-454 W6.e — what this IMAGE declares. `None` for a build nobody ran
    // `nros sync` for, which is every plain `cargo build` here and every
    // out-of-tree consumer; all three knobs below then size exactly as they did
    // before this wave.
    let sizing = sizing_descriptor();

    emit_max_backends(&rungs, sizing.as_ref());
    emit_subscriber_slots(sizing.as_ref());
    emit_subscriber_slot_bytes(&rungs);
    emit_message_info_slots(&rungs);
    emit_graph_introspection();
    maybe_build_c_stub();
}

// GitHub #7709.
/// `[image.<id>.knobs.rmw] graph_introspection` (on unless
/// the image states it off). Off, the Rust adapter's twelve graph slots are
/// `None`, so the image's own graph queries answer `Unsupported` and the
/// backend's graph enumeration code and its visitor trampolines leave the
/// image. Stated, never derived: nothing observes whether an image queries
/// the graph.
fn emit_graph_introspection() {
    println!("cargo:rustc-check-cfg=cfg(nros_graph_introspection)");
    let on = nros_zephyr_build::knob("NROS_RMW_GRAPH_INTROSPECTION")
        .stated()
        .is_none_or(|v| v != 0);
    if on {
        println!("cargo:rustc-cfg=nros_graph_introspection");
    }
}

/// The descriptor this build was pointed at, or `None`.
///
/// A parse or schema failure PANICS, which is a build error naming the file.
/// That is the negative control for the whole transport: a descriptor EXISTS, so
/// keeping our own literals here would size three static pools from numbers a
/// user believes they supplied. Same three outcomes as `nros-node`'s reader —
/// absent is silent, refused is loud, broken is fatal.
fn sizing_descriptor() -> Option<SizingDescriptor> {
    match nros_sizing_descriptor::from_build_env() {
        // `Ok(None)` is the variable being UNSET, which is the ordinary case.
        // `Err(Missing)` is a path that was NAMED and is not there, and that is
        // an error for the same reason as the rest: somebody pointed this build
        // at a descriptor.
        Ok(d) => d,
        Err(e) => panic!("{e}"),
    }
}

/// A descriptor count, as the rung under an operator's stated value.
///
/// RFC-0049's ladder is unchanged and RFC-0100 D6 says where a derived number
/// sits in it: *"a policy fact is stated, and a derived fact may supply its
/// default"*. So an env var, a `CONFIG_*` symbol and a `[knobs.rmw]` rung all
/// still win; this replaces the crate BUILTIN, which is a literal nobody chose
/// for this image.
///
/// LOUD on a refusal, D6's second half — *"always the safe direction and always
/// loud"*. The safe direction for all three of these pools is the larger
/// builtin, so a refusal costs memory rather than correctness, and the warning
/// says what declaring would have bought.
fn derived_rung(fact: &Fact<usize>, what: &str, builtin: usize) -> Option<usize> {
    match fact {
        Fact::Stated(v) => Some(*v),
        Fact::Refused(why) => {
            println!(
                "cargo::warning=nros-rmw-cffi: sizing descriptor refused `{what}`: {why}; the \
                 pool keeps its builtin {builtin}, which over-states this image rather than \
                 under-sizing it"
            );
            None
        }
        // ABSENT is not an event. A descriptor that states no count for a
        // section nobody derived has nothing to report, and a warning on every
        // such build is the guard that fires on every call.
        Fact::Absent => None,
    }
}

/// Resolve a sizing knob the way every Zephyr-aware build script here does.
///
/// A plain `env::var` reads the crate DEFAULT on a Zephyr RUST image whatever
/// Kconfig says: that lane inherits none of cmake's `set(ENV{...})` exports,
/// while the C lane re-bakes them into its own command — so the two halves
/// disagree about a compile-time constant, silently (issues 0460, 0135).
/// `nros_zephyr_build::Knob` is the tree's one knob ladder (phase-468 W4): it
/// reads `$DOTCONFIG` for this knob's Kconfig symbol and lets explicit env win,
/// which is what every other reader now does through the same call.
///
/// Note this drops the previous "not a valid usize" panic: the ladder treats an
/// unparseable env value as absent and falls through, unless a caller asks for
/// `strict_env`. The RANGE checks below are kept, since they are the ones that
/// catch a plausible-looking wrong number.
/// phase-400 W6 — `rung` is the platform/board answer from `[knobs.rmw]`, and
/// it sits between the Kconfig rung and the crate builtin. `Knob::rung` is what
/// places it there: env and `$DOTCONFIG` still win above it, and the builtin
/// only applies when no descriptor said anything.
fn knob(name: &str, rung: Option<usize>, default: usize) -> usize {
    nros_zephyr_build::knob(name).rung(rung).resolve(default)
}

/// phase-454 W6.e — `MAX_BACKENDS` and `MAX_NODES`, both derived.
///
/// **`MAX_BACKENDS`** is the count of distinct RMW backends the image links.
/// Every leaf that gets a descriptor names exactly one (`LeafSystem::rmw` is a
/// single value, and `nros build` generates one `register()` call for it); a
/// bridge that binds several carries no `system.toml`, so no descriptor is
/// written for one and it keeps the builtin 8. Under-sizing this registry is a
/// REGISTRATION FAILURE and not a truncation — `nros_rmw_cffi_register_named` returns
/// non-OK and `register()` returns `Err` — so the number is refused rather than
/// guessed wherever the producer cannot name the backend.
///
/// **`MAX_NODES`** is `components().len()`, which the entity inventory has
/// derived since phase-412 and handed only to `NROS_EXECUTOR_MAX_NODES`. The
/// comment below has said "the default mirrors the executor's `MAX_NODES`" for
/// four phases, and that was true of the two DEFAULTS and of nothing else: a
/// declared image sized the executor's node table per image and left this one at
/// 4. Now both read one count.
fn emit_max_backends(rungs: &RmwKnobs, sizing: Option<&SizingDescriptor>) {
    let backends = rungs.max_backends.or_else(|| {
        sizing.and_then(|d| derived_rung(&d.image.backend_count(), "backend_count", 8))
    });
    let declared = knob("NROS_RMW_MAX_BACKENDS", backends, 8);
    // Issue 1419 — the recording backend is linked BESIDE the backends the
    // image declares (the `recorder-slot` feature, enabled by
    // `nros-rmw-metadata`), so its slot is added to the declaration rather
    // than taken out of it. Without it a one-RMW native C++ image's registry
    // was full before the census could register its recorder.
    let recorder = usize::from(std::env::var_os("CARGO_FEATURE_RECORDER_SLOT").is_some());
    println!("cargo:rustc-env=NROS_RMW_DECLARED_BACKENDS={declared}");
    let parsed = declared + recorder;

    if !(1..=64).contains(&parsed) {
        panic!(
            "NROS_RMW_MAX_BACKENDS={parsed} out of range [1, 64]. Bump \
             the build script's upper bound if a larger value is truly \
             needed."
        );
    }

    println!("cargo:rustc-env=NROS_RMW_MAX_BACKENDS={parsed}");

    // Phase 376 W5/B1 — distinct `(name, namespace)` pairs one session hosts.
    // Default 4, matching `nros-node`'s `NROS_EXECUTOR_MAX_NODES`: the shim
    // cannot see more nodes than the executor will register. phase-454 W6.e —
    // and now they read ONE count rather than two equal literals.
    // Issue 2871 -- a DERIVED count is demand, published unfloored, and an
    // image that states its program creates nothing (`runs_nano_ros = false`)
    // demands zero nodes. Zero is not a legal size for this table, so the
    // floor of one is applied here, at the pool; an explicit knob is still
    // range-checked as written.
    let node_rung = rungs.max_nodes.or_else(|| {
        sizing
            .and_then(|d| derived_rung(&d.image.node_count(), "node_count", 4))
            .map(|n| n.max(1))
    });
    let nodes = knob("NROS_RMW_MAX_NODES", node_rung, 4);
    if !(1..=64).contains(&nodes) {
        panic!(
            "NROS_RMW_MAX_NODES={nodes} out of range [1, 64]. Bump \
             NROS_EXECUTOR_MAX_NODES to match if you raise it."
        );
    }
    println!("cargo:rerun-if-env-changed=NROS_RMW_MAX_NODES");
    println!("cargo:rustc-env=NROS_RMW_MAX_NODES={nodes}");
}

/// Issue 0269 — size the embedded (`target_os = "none"`, no-std)
/// subscription-handle pool in `rust_adapter::static_subscriber_storage`.
/// The old hardcoded 4 silently capped a session at four subscriptions:
/// the fifth `create_subscription` returned BAD_ALLOC, which the
/// executor then surfaced as an opaque `SubscriberCreationFailed`.
fn emit_subscriber_slots(sizing: Option<&SizingDescriptor>) {
    // NO ladder rung, deliberately: phase-412 W1 derives this from the
    // entity inventory (`NROS_ENTITY_COUNT_SUBSCRIPTION`). Two campaigns resolving one
    // knob is the drift issue 0938 cost, so this one keeps env -> Kconfig ->
    // builtin and takes its platform answer from the derivation instead.
    // issue 1199 — the rung is the DECLARED count cmake derived for this image.
    // It was `None` because phase-412 W1 delivered this knob through the Zephyr
    // resolver only; the DECLARED road carries the same number on the lanes
    // that have no Kconfig. NOT floored: zero is legal here and measured --
    // `[T; 0]` is ordinary Rust, the only access is `for index in
    // 0..SLOT_COUNT`, and issue 1033 retracted the clamp that rounded it to 1.
    //
    // phase-454 W6.e — the DESCRIPTOR is now the first of those two roads, and
    // the `NROS_DECLARED_*` carrier is the fallback rather than the answer.
    // They cannot disagree today: both are `DerivedEntityKnobs::max_subscribers`
    // from one `EntityInventory::derive`, which is the whole point of RFC-0100
    // D4 — *"one artifact, one road"* — and the reason `[image] subscriber_count`
    // carries the TOTAL rather than leaving a build script to count
    // `kind = "action_client"` rows and multiply. That multiplier is one an
    // action's creation calls own (`check-infra-queryable-counts` holds it
    // there), and a third mirror of it, in a build script no gate scans, is how
    // an image with an action gets sized short.
    //
    // Its ~~`NROS_DECLARED_RMW_SUBSCRIBER_SLOTS`~~ carrier RETIRED (issue 1649):
    // every C/C++ CMake road names a descriptor now -- a multi-entry configure
    // its shared runtime's (RFC-0100 D12) -- and the knob diff with the carrier
    // dropped was zero.
    let declared =
        sizing.and_then(|d| derived_rung(&d.image.subscriber_count(), "subscriber_count", 8));
    let parsed = knob("NROS_RMW_SUBSCRIBER_SLOTS", declared, 8);

    // issue 1033 — ZERO is in range. A pub-only image derives 0 subscriptions
    // from the entity inventory, and 0 slots is the honest answer: `[T; 0]` is
    // ordinary Rust (no zero-length-array question as in C), and the only
    // access is `for index in 0..SLOT_COUNT`, which at 0 does not run.
    //
    // The floor was 1 while the derivation could never produce 0 — every image
    // refused for want of a declaration, so the knob fell to its default of 8
    // and the bound was never exercised. Making the derivation reachable turned
    // that latent disagreement into a build failure on the zephyr cpp talker,
    // which is the first image ever to derive 0 here. Refusing it would clamp,
    // and clamping is what issue 0827 forbids: it "reserved the memory anyway
    // while reading as though the knob had been honoured".
    if !(0..=128).contains(&parsed) {
        panic!(
            "NROS_RMW_SUBSCRIBER_SLOTS={parsed} out of range [0, 128]. Each \
             slot is a 1 KiB static; bump the upper bound only with the \
             memory budget in hand."
        );
    }

    println!("cargo:rustc-env=NROS_RMW_SUBSCRIBER_SLOTS={parsed}");
}

/// issue 1322 — the WIDTH of one slot in that same pool.
///
/// Two quantities shared one lever until now: `NROS_RMW_SUBSCRIBER_SLOTS` said
/// how many slots, and a bare `1024` in `rust_adapter.rs` said how wide. So
/// `insert::<T>()` returned `None` — and the caller `NROS_RMW_RET_BAD_ALLOC` —
/// both when every slot was claimed and when `size_of::<T>()` exceeded the
/// width, and only the first has a knob. Raising the COUNT against the WIDTH
/// cause buys nothing and costs a further slot of `.bss`.
///
/// **Authored, not derived.** RFC-0100 D5 names this as not a sizing input: no
/// user fact answers "how big is a backend's private state struct", so there is
/// nothing for the descriptor to state and a `derived_rung` here would be
/// inventing a number. It takes the RFC-0049 ladder instead — env,
/// `[knobs.rmw] subscriber_slot_bytes`, then this builtin. It has no Kconfig
/// rung: the knob registry spells ~~`CONFIG_NROS_RMW_SUBSCRIBER_SLOT_BYTES`~~
/// but does not put the knob in its Kconfig set, so `zephyr/Kconfig` declares
/// no such symbol. `NROS_RUNTIME_COMPONENT_SLOT_BYTES` is the same quantity
/// one layer up (the component pool) and resolves exactly this way.
///
/// **No floor here, deliberately** (RFC-0100 D7, issues 1015/1033). The only
/// true floor is `size_of::<R::Subscription>()`, which this script cannot see —
/// it does not know which backend the image links, let alone that handle's
/// target layout (`repr(C)` enums are 1 byte under ARM EABI short-enums and 4 on
/// x86_64, so no host-side number would even be the right one). The floor
/// therefore lives at the pool, as a `const` guard that fails the BUILD naming
/// the type and both numbers. Clamping to some authored minimum here is what
/// issue 0827 forbids: it would reserve memory while reading as though the knob
/// had been honoured, and it could still be short for the backend that matters.
///
/// **The range's lower bound of 1 is a different kind of floor, and it is the one
/// this script CAN answer.** It is not a guess at the backend's size; it is a
/// property of the storage, which is what 1015/1033 say a floor must come from —
/// and ruling this knob separately rather than by analogy is why it comes out the
/// other way from `NROS_RMW_SUBSCRIBER_SLOTS`, where zero is right and worth real
/// memory. At width 0, `Slot` is zero-sized, so every element of `SLOTS` has the
/// SAME address, and `take::<T>()` identifies a slot by pointer equality — it
/// would drop and free slot 0 whatever was handed to it. Zero also reclaims
/// nothing a count of 0 does not already reclaim, so unlike 1033 there is no
/// saving on the other side of the hazard. (At width 1 the `repr(align(16))` pads
/// `Slot` back to 16 bytes, so the addresses are distinct again.)
fn emit_subscriber_slot_bytes(rungs: &RmwKnobs) {
    // rustfmt WRAPS this call — its arguments are 67 characters against a
    // `fn_call_width` of 60 — and the first draft of that took the `SLOTS` pool's
    // byte figure off the published page: `gen-pool-inventory.py` recovered a
    // knob's default with a pattern ending `\s*\)`, which a wrapped call does not
    // match because rustfmt adds a trailing comma. Measured, here, on a knob that
    // is merely long-named. The fix is in the SCANNER (it tolerates the comma now),
    // not a formatting rule nobody can see the reason for — but if `SLOTS` ever
    // reads "not priceable statically" again, that regex is where to look.
    let parsed = knob(
        "NROS_RMW_SUBSCRIBER_SLOT_BYTES",
        rungs.subscriber_slot_bytes,
        1024,
    );

    if !(1..=65_536).contains(&parsed) {
        panic!(
            "NROS_RMW_SUBSCRIBER_SLOT_BYTES={parsed} out of range [1, 65536]. \
             Zero is refused because a zero-sized slot makes every element of \
             `SLOTS` share one address and `take()` identifies a slot by pointer \
             equality; set NROS_RMW_SUBSCRIBER_SLOTS=0 instead, which is legal and \
             removes the pool. The pool costs this many bytes TIMES that count, so \
             raise the upper bound only with the memory budget in hand — and note \
             that the value only has to reach the linked backend's per-subscription \
             `size_of`, which the pool's own const guard names if it is short."
        );
    }

    println!("cargo:rustc-env=NROS_RMW_SUBSCRIBER_SLOT_BYTES={parsed}");
}

/// Issue 0271 — size the `MESSAGE_INFO_TABLE` pool.
///
/// Was hardcoded at 64 while every comparable pool in the tree is env-tunable,
/// so a 256 KB-class image carried 3.5 KB of `.bss` for message metadata it
/// never used: measured 3,136 bytes of live BTCM on the Orin SPE at 4
/// subscribers. The table is keyed by backend handle, so the useful bound is
/// the session's subscription count, not a fixed 64.
fn emit_message_info_slots(rungs: &RmwKnobs) {
    let parsed = knob("NROS_RMW_MESSAGE_INFO_SLOTS", rungs.message_info_slots, 64);

    if !(1..=256).contains(&parsed) {
        panic!(
            "NROS_RMW_MESSAGE_INFO_SLOTS={parsed} out of range [1, 256]. The \
             table is keyed by backend subscriber handle, so sizing it below \
             the session's subscription count costs metadata, not correctness \
             — `MessageInfo` simply reads back `None`."
        );
    }

    println!("cargo:rustc-env=NROS_RMW_MESSAGE_INFO_SLOTS={parsed}");
}

fn maybe_build_c_stub() {
    println!("cargo:rerun-if-changed=tests/c_stubs/c_stub_transport.c");
    println!("cargo:rerun-if-changed=tests/c_stubs/c_stub_transport.h");
    println!("cargo:rerun-if-changed=tests/c_stubs/abi_layout_check.c");
    // issue 0490 — `../../core/nros-rmw-abi`, not `../nros-rmw-abi`. This crate
    // was `packages/core/nros-rmw-cffi` when the line was written; phase-321
    // W2.e (`12c365774`) moved it to `packages/rmw/cffi` and the relative path
    // came along unchanged, naming a directory that does not exist. Cargo treats
    // a MISSING `rerun-if-changed` input as permanently dirty
    // (`StaleItem(MissingFile{..})`), so this build script — and every crate
    // above it, which for a fixture image is all of them — recompiled on every
    // single invocation. Silent: the build always succeeded, it was just never
    // fresh. Keep it pointing at a real path.
    println!("cargo:rerun-if-changed=../../core/nros-rmw-abi/include/nros");

    if std::env::var_os("CARGO_FEATURE_C_STUB_TEST").is_none() {
        return;
    }

    // issue 0383 — implicit-function-declaration / int-conversion as errors.
    nros_cc_flags::compile_commands::compile(
        nros_cc_flags::header_deps::track_header_deps(nros_cc_flags::strict_decls(
            &mut cc::Build::new(),
        ))
        .file("tests/c_stubs/c_stub_transport.c")
        .include("tests/c_stubs")
        .warnings(true)
        .extra_warnings(true),
        "nros_c_stub_transport",
    );

    // ABI-layout single-source-of-truth (issue 0238 / 0239): a header
    // TU of `_Static_assert`s that pin the C-side widths of the RMW ABI.
    // Its Rust counterpart, the ~~`abi_layout`~~ const-assert block, went
    // when RFC-0054 replaced the hand mirror with bindgen output of the same
    // headers. Compiled against the public headers.
    // issue 0779 — `../../core/nros-rmw-abi`, the same correction the comment 30
    // lines above already made for the `rerun-if-changed` spelling. 0490 fixed
    // that site and left this one, and the two failed DIFFERENTLY, which is why
    // only one was noticed: a missing `rerun-if-changed` input is silently
    // always-dirty (the build still succeeds), while a missing `-I` is a hard
    // `fatal error: nros/rmw_entity.h: No such file or directory`.
    //
    // The hard one stayed hidden because everything below is behind
    // `CARGO_FEATURE_C_STUB_TEST`, which no recipe enabled — so the layout guard
    // this file exists to run had not compiled since phase-321 W2.e moved the
    // crate. A guard that cannot build is not a guard.
    nros_cc_flags::compile_commands::compile(
        nros_cc_flags::header_deps::track_header_deps(nros_cc_flags::strict_decls(
            &mut cc::Build::new(),
        ))
        .file("tests/c_stubs/abi_layout_check.c")
        .include("../../core/nros-rmw-abi/include")
        .warnings(true)
        .extra_warnings(true),
        "nros_abi_layout_check",
    );
    // issue 1580 — declare every file the two compiles above OPENED (the
    // `-MMD` depfiles): the stub and layout TUs plus every `<nros/rmw_*.h>`
    // they reach, which the per-file lines above cannot enumerate.
    nros_cc_flags::header_deps::emit_header_deps(std::path::Path::new(
        &std::env::var("OUT_DIR").expect("OUT_DIR"),
    ));
}
