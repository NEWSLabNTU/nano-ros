//! Build script for nros-params
//!
//! Reads NROS_* environment variables and generates `nros_params_config.rs`
//! with compile-time configurable constants for parameter storage limits.

use std::{env, path::Path};

/// Parameter-store slots carved for an image that builds a store but whose
/// parameter count nobody stated or declared: one `use_sim_time` per node and
/// room for a few application parameters. State `NROS_PARAMS_MAX_PARAMETERS`
/// (`[image.<id>.knobs.params] max_parameters`) or declare the contract's
/// `params:` for more.
const STOCK_STORE_SLOTS: usize = 8;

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

    let out_dir = env::var("OUT_DIR").unwrap();

    // phase-400 W6 — the platform and board rungs sit under the env/Kconfig
    // front-end each of these already had. phase-292's ASI consumer needed
    // `NROS_PARAMS_MAX_PARAMETERS=256` and set it in a `build.sh`: a board fact living
    // in a shell script because there was nowhere to declare it.
    //
    // `None` when no lane names a platform (a bare `cargo build`), and then
    // every knob below is exactly the env-or-default it always was.
    let rungs = nros_platform_config::platform_config::BuildRungs::from_build_env()
        .map(|r| r.param_rungs())
        .unwrap_or_default();

    // phase-454 (issue 1408, RFC-0100 D4) -- the DESCRIPTOR road for the same
    // five facts, read once. `[params]` is derived from the contract alone, so
    // BOTH producers state it: a cargo leaf and a workspace/cmake image get the
    // same numbers from the same `ParamDeclarations` derivation.
    //
    // It sits at the rung the env carrier already occupied -- below every
    // STATED rung (env, Kconfig, board) and above the crate default -- and the
    // carrier is read BELOW it, not replaced. See `contract` for why the
    // carriers stay.
    let desc = sizing_descriptor();
    let params = desc.as_ref().map(|d| &d.params);

    // phase-446 W4 -- what the image's contract DECLARES, carried by the CMake
    // road (`NanoRosEntityFacts.cmake`) as a DEFAULT below every stated rung.
    // Spelled literally so the wire is greppable (`check-declared-fact-carriers`).
    // The Zephyr road delivers the same numbers as the knob itself
    // (`_nros_resolve_derivable_knob`), and only the NEEDS facts by these names.
    println!("cargo:rerun-if-env-changed=NROS_DECLARED_MAX_STRING_VALUE_LEN");
    println!("cargo:rerun-if-env-changed=NROS_DECLARED_MAX_ARRAY_LEN");
    println!("cargo:rerun-if-env-changed=NROS_DECLARED_MAX_STRING_ARRAY_LEN");
    println!("cargo:rerun-if-env-changed=NROS_DECLARED_MAX_BYTE_ARRAY_LEN");

    // phase-460 W2 (issue 1421) -- and the inventory's VERDICT, when a road
    // carries it. Before any number is read: a refused declaration has no
    // numbers, and reading on would size the store from the defaults below
    // as if nothing had been declared.
    println!("cargo:rerun-if-env-changed=NROS_PARAM_DECLARATION_STATUS");
    println!("cargo:rerun-if-env-changed=NROS_PARAM_DECLARATION_REASON");
    refuse_partial_declaration();

    let max_parameters = knob(
        "NROS_PARAMS_MAX_PARAMETERS",
        rungs.max_parameters,
        // Issue 1649 -- the descriptor's `[params]` alone; the
        // ~~`NROS_DECLARED_MAX_PARAMETERS`~~ carrier retired onto it.
        contract(params.map(|p| p.max_parameters()), None),
        32,
    );
    let max_param_name_len = knob(
        "NROS_PARAMS_MAX_NAME_BYTES",
        rungs.max_name_bytes,
        contract(params.map(|p| p.max_param_name_len()), None),
        64,
    );
    // The three CAPACITIES are BOARD facts (RFC-0100 D1 *target*), owned by
    // `[knobs.params]`, and they are deliberately NOT in the descriptor:
    // an MCU and a PC want different string lengths for the same node, so a
    // contract cannot name the number. `NROS_DECLARED_MAX_{...}_LEN` therefore
    // has no descriptor spelling to be preferred over, and stays exactly as it
    // was. What the descriptor DOES carry is the NEED -- who declared a type
    // that uses the capacity -- which is the half the contract owns.
    let max_string_value_len = capacity(
        "NROS_PARAMS_MAX_STRING_VALUE_BYTES",
        "max_string_value_bytes",
        rungs.max_string_value_bytes,
        declared("NROS_DECLARED_MAX_STRING_VALUE_LEN"),
        need(params.map(|p| p.needs_max_string_value_len())),
        256,
    );
    let max_array_len = capacity(
        "NROS_PARAMS_MAX_ARRAY_LEN",
        "max_array_len",
        rungs.max_array_len,
        declared("NROS_DECLARED_MAX_ARRAY_LEN"),
        need(params.map(|p| p.needs_max_array_len())),
        32,
    );
    // Issue 2647 -- a `string_array`'s element count is its OWN bound. The
    // variant is `Vec<String<S>, SA>`, the product of two bounds, and every
    // slot is as large as the largest variant; sharing `MAX_ARRAY_LEN` made a
    // `string` plus a `double_array` (each need sizing one bound) cost 32 x
    // 256 B in every slot when nothing declared a string array at all.
    let max_string_array_len = capacity(
        "NROS_PARAMS_MAX_STRING_ARRAY_LEN",
        "max_string_array_len",
        rungs.max_string_array_len,
        declared("NROS_DECLARED_MAX_STRING_ARRAY_LEN"),
        need(params.map(|p| p.needs_max_string_array_len())),
        32,
    );
    let max_byte_array_len = capacity(
        "NROS_PARAMS_MAX_BYTE_ARRAY_BYTES",
        "max_byte_array_bytes",
        rungs.max_byte_array_bytes,
        declared("NROS_DECLARED_MAX_BYTE_ARRAY_LEN"),
        need(params.map(|p| p.needs_max_byte_array_len())),
        256,
    );
    // phase-446 F2 -- a DESCRIPTION's capacity, its own knob. The contract
    // declares no descriptions (they are code-supplied text), so the contract
    // derives nothing here: a board states it, and 0 is a legitimate statement meaning
    // "no descriptions". It used to be MAX_STRING_VALUE_LEN, which the
    // contract derives to 0 for an image with no string parameter -- so such
    // an image had no room for any description. The default keeps the old
    // effective 256, which is also the most the describe reply can carry
    // (`rcl_interfaces` strings are 256 bytes; nros-node refuses a larger
    // value at compile time).
    //
    // Issue 2650 -- unless the probe watched it. The descriptor's
    // `[params] max_param_description_len` is stated only when every launched
    // node's code ran under a probe that watched its descriptions, and is the
    // longest one seen (floored, never 0). Below every stated rung, like the
    // contract's facts; refused or absent, the default stands.
    let max_param_description_len = knob(
        "NROS_PARAMS_MAX_DESCRIPTION_BYTES",
        rungs.max_description_bytes,
        contract(params.map(|p| p.max_param_description_len()), None),
        256,
    );

    // phase-417 W4.a -- the descriptor's OTHER free text,
    // `rcl_interfaces/msg/ParameterDescriptor::additional_constraints`, which
    // `ros2 param describe` prints and rclc's
    // `rclc_add_parameter_description` takes as its fourth argument.
    //
    // ITS OWN CAPACITY, DEFAULT 0, and the default is the decision. Sharing
    // `NROS_PARAMS_MAX_DESCRIPTION_BYTES` was the first shape and it was wrong in
    // a way only the derived service buffer showed: the describe reply's bound
    // is a worst case over CAPACITY, not over use, so every image would have
    // paid 256 bytes per parameter for a field it never sets -- 2,048 bytes on
    // the eight-parameter island in `parameter_services.rs`, taking its derived
    // reply from 2,741 to 4,789 and past the 4,096 fallback. Nothing is
    // derived here for the same reason F2 derives nothing for the description:
    // the contract states a parameter's name and type, and descriptor prose is
    // code-supplied, so a board STATES it and 0 is the legitimate statement
    // meaning "no constraint text". A too-long value is truncated and REPORTED
    // (`ParameterServer::take_truncated_descriptions`), never dropped in
    // silence, so an image that states nothing and passes constraints anyway
    // gets a log line rather than a mystery.
    let max_param_constraints_len = knob(
        "NROS_PARAMS_MAX_CONSTRAINTS_BYTES",
        rungs.max_constraints_bytes,
        None,
        0,
    );

    // phase-491 W3 (RFC-0105 D8) -- the `/parameter_events` publisher's
    // history depth. A board fact: nothing the contract states says how many
    // events a node emits. Upstream's 1000 on a hosted target (a host has the
    // RAM and a reader expects upstream's profile), 1 on an RTOS target, where
    // a reliable DDS writer reserves the whole history.
    let hosted = matches!(
        env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("linux" | "macos" | "windows")
    );
    let param_events_depth = knob(
        "NROS_PARAMS_EVENTS_DEPTH",
        rungs.events_depth,
        None,
        if hosted { 1000 } else { 1 },
    )
    .max(1);

    // phase-382 W3' -- does this build KNOW the image builds a store? Then the
    // executor carves it from its backing instead of asking the heap for it.
    //
    // HOW MANY slots: the count somebody STATED (env, Kconfig, board) or the
    // contract DECLARED (`[params] max_parameters`: every declared name plus
    // one `use_sim_time` per node). When neither says -- the store is implied
    // only by the parameter services every image serves by default, or by a
    // launch seed -- the carve is the small `STOCK_STORE_SLOTS`, not the full
    // crate default: a slot costs ~8.5 KiB whatever it holds (`ParameterValue`
    // is as large as its `StringArray` variant), so 32 of them put 285,696 B
    // into the .bss of a talker that declares no parameter, and a 512 KiB
    // board overflowed. A declaration past the carve stops the boot, naming
    // NROS_PARAMS_MAX_PARAMETERS.
    let implied_store_slots = if store_implied(params) {
        stated("NROS_PARAMS_MAX_PARAMETERS", rungs.max_parameters)
            .or(contract(params.map(|p| p.max_parameters()), None))
            .unwrap_or(STOCK_STORE_SLOTS.min(max_parameters))
    } else {
        0
    };

    // The emitted rustdoc carries no design ids (issue 2551). MAX_PARAMETERS
    // is image-wide because of issue 1450; MAX_PARAM_DESCRIPTION_LEN comes
    // from phase-446 F2, MAX_PARAM_CONSTRAINTS_LEN from phase-417 W4.a,
    // PARAM_EVENTS_DEPTH from phase-491 W3 and IMPLIED_STORE_SLOTS from
    // phase-382 W3' (issue 1702 measured the unconditional store).
    let contents = format!(
        "/// Maximum number of parameters the server can store \
         (set via NROS_PARAMS_MAX_PARAMETERS, default 32).\n\
         ///\n\
         /// IMAGE-WIDE, not per node. `ParameterStorage` is ONE flat\n\
         /// `[Option<ParameterEntry>; N]` for the whole image and each entry\n\
         /// carries its own node, so this bounds every node's parameters\n\
         /// TAKEN TOGETHER -- `ParameterServer::is_full` is documented\n\
         /// \"across every node\" for the same reason. The number a contract\n\
         /// derives is therefore a SUM over the image's nodes, and `max` here\n\
         /// names a CAPACITY (the most the store can hold), never a maximum\n\
         /// taken over nodes. Read the other way, a contract undersizes the store.\n\
         pub const MAX_PARAMETERS: usize = {max_parameters};\n\
         \n\
         /// Maximum length for parameter names \
         (set via NROS_PARAMS_MAX_NAME_BYTES, default 64).\n\
         pub const MAX_PARAM_NAME_LEN: usize = {max_param_name_len};\n\
         \n\
         /// Maximum length for parameter string values \
         (set via NROS_PARAMS_MAX_STRING_VALUE_BYTES, default 256).\n\
         pub const MAX_STRING_VALUE_LEN: usize = {max_string_value_len};\n\
         \n\
         /// Maximum length for array parameters \
         (set via NROS_PARAMS_MAX_ARRAY_LEN, default 32).\n\
         pub const MAX_ARRAY_LEN: usize = {max_array_len};\n\
         \n\
         /// Maximum elements in a string-array parameter \
         (set via NROS_PARAMS_MAX_STRING_ARRAY_LEN, default 32); each element is \
         bounded by `MAX_STRING_VALUE_LEN`.\n\
         pub const MAX_STRING_ARRAY_LEN: usize = {max_string_array_len};\n\
         \n\
         /// Maximum length for byte array parameters \
         (set via NROS_PARAMS_MAX_BYTE_ARRAY_BYTES, default 256).\n\
         pub const MAX_BYTE_ARRAY_LEN: usize = {max_byte_array_len};\n\
         \n\
         /// Maximum length for a parameter description, in bytes \
         (set via NROS_PARAMS_MAX_DESCRIPTION_BYTES, default 256; 0 = no \
         descriptions).\n\
         pub const MAX_PARAM_DESCRIPTION_LEN: usize = {max_param_description_len};\n\
         \n\
         /// Maximum length for a parameter's `additional_constraints`, in \
         bytes (set via NROS_PARAMS_MAX_CONSTRAINTS_BYTES, default 0 = no \
         constraint text).\n\
         pub const MAX_PARAM_CONSTRAINTS_LEN: usize = {max_param_constraints_len};\n\
         \n\
         /// History depth of each node's `/parameter_events` publisher \
         (set via NROS_PARAMS_EVENTS_DEPTH; default 1000 on a hosted target, \
         1 otherwise).\n\
         pub const PARAM_EVENTS_DEPTH: u32 = {param_events_depth};\n\
         \n\
         /// Slots of the parameter store this build KNOWS the image builds \
         (the contract declares a parameter, the bringup declares \
         `param_services`, or the launch seeds a `<param>`, \
         `NROS_PARAMS_STORE`): the stated or declared `MAX_PARAMETERS`, else \
         a small stock carve of {STOCK_STORE_SLOTS}; 0 when no store is implied.\n\
         ///\n\
         /// A caller that places the store in memory it already owns (the \
         executor's backing) reserves exactly this many slots. ZERO is the \
         answer for every image that merely LINKS the declare path, which is \
         why it is conditional: an unconditional `.bss` store measured \
         280,832 B in a talker that never builds one.\n\
         pub const IMPLIED_STORE_SLOTS: usize = {implied_store_slots};\n\
         \n\
         /// The carve for an image that builds a store but whose parameter \
         count nobody stated or declared.\n\
         pub const STOCK_STORE_SLOTS: usize = {STOCK_STORE_SLOTS};\n"
    );

    std::fs::write(Path::new(&out_dir).join("nros_params_config.rs"), contents).unwrap();

    // phase-382 W3' -- `DEP_NROS_PARAMS_STORE_SHAPE` for `nros-node`, which
    // forwards it to the C/C++ sizes probe. EVERY input to the carved region's
    // size is in it: the slot count and each capacity that sizes a slot. A
    // store the executor does not carve contributes nothing to the backing, so
    // its shape is just `0` -- a capacity change then re-runs no dependent.
    // Issue 1897 -- whether the services are served also sizes the home that
    // rides with the store, but that is `nros-node`'s `param-services` feature
    // now, and a consumer's sizes probe names the feature itself (issue 0665),
    // so it is not part of this shape. Issue 1856 carried it here as `s1`/`s0`.
    let store_shape = if implied_store_slots == 0 {
        "0".to_string()
    } else {
        format!(
            "{implied_store_slots}x{max_param_name_len}.{max_string_value_len}.{max_array_len}.\
             {max_string_array_len}.{max_byte_array_len}.{max_param_description_len}.{max_param_constraints_len}"
        )
    };
    println!("cargo:store_shape={store_shape}");
    // GitHub #7782 -- the store's capacities, for the C++ API: the two text
    // capacities size the buffers it reads a name or a string value back into
    // across the FFI, and all five size the inline value a `Parameter` holds.
    // Always published, carved store or not: `store_shape` is `0` when the
    // executor carves nothing, yet the C++ side still reads parameters then.
    // `nros-node` forwards them; `nros-cpp` writes them into its per-build
    // header. This script stays their one reader.
    println!("cargo:max_name_bytes={max_param_name_len}");
    println!("cargo:max_string_value_bytes={max_string_value_len}");
    println!("cargo:max_array_len={max_array_len}");
    println!("cargo:max_string_array_len={max_string_array_len}");
    println!("cargo:max_byte_array_bytes={max_byte_array_len}");
}

/// phase-382 W3' -- is the parameter store IMPLIED by what this build was told?
///
/// Three sources, any of which suffices, because each is a different road's
/// statement of the same fact:
///
/// * the descriptor's `[params] store` names a source (issue 1706): the
///   contract declares a parameter, the bringup declares `param_services`, or
///   the launch seeds a `<param>` -- the cargo-leaf, workspace and cmake roads,
///   RFC-0100 D4. A descriptor without the field falls back to `declared > 0`;
/// * `NROS_CAPABILITY_PARAM_SERVICES` -- the bringup declares the axis. The
///   Zephyr west road states it as Kconfig (issue 1702), and on that road the
///   descriptor is not named to cargo (issue 1407), so this is its only
///   carrier;
/// * `NROS_PARAMS_STORE` -- the launch seeds a `<param>` (issue 1706's implied
///   store, Kconfig on the west road), or a person states it in the
///   environment / an image's `[image.<id>] env` for a store only application
///   code reaches.
///
/// A source stating 0 is "this source says no", never a veto over another:
/// the west road writes `CONFIG_NROS_PARAMS_STORE=n` for every image without a
/// seed, including ones that declare `param_services`.
///
/// NOT the `param-store` cargo feature. Every C++ image carries it (issue
/// 1529, and the feature has been nros-node's own since issue 1897), so keying
/// on it is issue 1702's unconditional store again.
fn store_implied(params: Option<&nros_sizing_descriptor::Params>) -> bool {
    // Issue 1706 -- `[params] store` is the descriptor's whole answer: the
    // composer folds the contract's declarations, the `param_services` axis
    // and a launch `<param>` seed into it, so on the cargo and cmake roads
    // (which carry no Kconfig) the bringup's declaration reaches this crate.
    // A descriptor written before the field existed states it ABSENT, and then
    // `declared` answers exactly as it did.
    let described = params.is_some_and(|p| p.implies_store());
    let axis = nros_zephyr_build::knob("NROS_CAPABILITY_PARAM_SERVICES").stated();
    let seed = nros_zephyr_build::knob("NROS_PARAMS_STORE").stated();
    described || axis.unwrap_or(0) != 0 || seed.unwrap_or(0) != 0
}

/// The STATED rungs of one parameter knob: env, then Kconfig, then the descriptor
/// rung. `None` when nobody states a number.
///
/// The front-end keeps winning. Migrating a knob into the ladder must not take
/// an operator's override away, which is half of this wave's own gate. A
/// Kconfig `-1` is the tree's DERIVE sentinel and reads as no value here
/// (the ladder parses a `usize`).
///
/// phase-468 W4 — the three rungs used to be written out here; they are
/// `nros_zephyr_build::Knob`'s, and it is the tree's only knob ladder now.
fn stated(name: &str, rung: Option<usize>) -> Option<usize> {
    nros_zephyr_build::knob(name).rung(rung).stated()
}

/// One count knob: the stated rungs, then what the contract declared, then
/// the built-in default -- env > Kconfig/board > derived > crate default.
fn knob(name: &str, rung: Option<usize>, declared: Option<usize>, default: usize) -> usize {
    stated(name, rung).or(declared).unwrap_or(default)
}

/// A number the CMake road handed down; absent means "no answer", never 0.
fn declared(key: &str) -> Option<usize> {
    env::var(key).ok().and_then(|v| v.trim().parse().ok())
}

/// The sizing descriptor this build was pointed at, or `None`.
///
/// A parse or schema failure PANICS, which is a build error naming the file --
/// the same rule `nros-node/build.rs` holds, and for the same reason: a
/// descriptor EXISTS, so falling back to a literal would size from numbers a
/// user believes they supplied.
fn sizing_descriptor() -> Option<nros_sizing_descriptor::SizingDescriptor> {
    match nros_sizing_descriptor::from_build_env() {
        Ok(d) => d,
        Err(e) => panic!("{e}"),
    }
}

/// What the CONTRACT declared, from the descriptor first and the CMake carrier
/// below it (phase-454, issue 1408).
///
/// **A `Refused` or `Absent` fact yields `None`**, so the knob keeps the rung
/// above it or its literal default. That is RFC-0100 D6 in this crate's
/// vocabulary and it is what makes a PARTIAL descriptor safe to publish: a
/// consumer cannot read a refusal as a value, because `Fact::stated` is the only
/// accessor that yields one.
///
/// **The env carrier is NOT retired here, deliberately.** It was the only road
/// for a standalone leaf with no model, for a multi-entry cmake configure (which
/// names its RUNTIME descriptor since RFC-0100 D12, issue 1649), and for the
/// Zephyr west lane (which names its own since issue 1407) -- and phase-454
/// W9 is titled "the retirement wave that mostly did not retire" for exactly
/// that reason. Retirement is its own wave, once both roads are MEASURED
/// delivering; `check-knob-single-reader.py`'s KEPT ledger carries the carriers
/// in this state against issue 1408. Ranked rather than unioned because both
/// numbers come from the ONE `ParamDeclarations` derivation in `nros-cli-core`
/// -- there is no second derivation for them to disagree about.
fn contract(
    fact: Option<nros_sizing_descriptor::Fact<usize>>,
    carrier: Option<usize>,
) -> Option<usize> {
    fact.and_then(|f| f.get()).or(carrier)
}

/// The declared parameter whose TYPE needs a capacity the contract cannot give.
///
/// `ty` is `None` on the descriptor road and that is not a gap being papered
/// over: `[params]`'s `CapacityNeed` carries the node and the parameter name and
/// deliberately not the type, because the type is the DERIVATION's input (which
/// types use which capacity is `ParamStoreSizing`'s rule, not a consumer's) and
/// a consumer that restated it would be the second author of that table. The
/// refusal below prints the type clause only when the road supplied one.
struct Need {
    node: String,
    name: String,
    ty: Option<String>,
}

/// The capacity need: the descriptor first, the CMake carrier below it.
///
/// The carrier's spelling is `<node>:<param>:<type>` (`DeclaredParam::token` in
/// nros-cli-core), and a malformed one is not silently dropped -- a need that
/// cannot be read is a need, so the fields that do not parse become `?` and the
/// refusal still fires and still names the knob.
fn need(
    fact: Option<nros_sizing_descriptor::Fact<nros_sizing_descriptor::CapacityNeed>>,
) -> Option<Need> {
    // Issue 1649 -- the descriptor is the ONE road. The
    // ~~`NROS_DECLARED_PARAM_NEEDS_*`~~ carriers (cmake configure, Zephyr resolver)
    // were retired: zero-diff with them dropped on both, the descriptor named.
    // A `Refused` or `Absent` need reads as "no need", as for an image that
    // declares no `params:`.
    //
    // STATED includes `unused` -- an ANSWER ("no declared type uses this
    // capacity"), so it yields no need.
    let c = fact?.into_stated()?;
    c.needed_by().map(|(node, name)| Need {
        node: node.to_string(),
        name: name.to_string(),
        // The descriptor states the node and the parameter, never the type.
        // See `Need`.
        ty: None,
    })
}

/// phase-446 W4 -- a per-slot CAPACITY: a string, array or byte-array length.
///
/// The contract states names and types, never sizes. So when no declared type
/// uses a capacity the declaration derives 0, and when one does, the number
/// must come from a stated rung (the board's `[knobs.params]`, Kconfig on
/// Zephyr, or the environment). This is the one place every rung meets, so it
/// is where "a declared string and no board capacity" refuses, on every lane.
fn capacity(
    name: &str,
    board_key: &str,
    rung: Option<usize>,
    declared: Option<usize>,
    needed_by: Option<Need>,
    default: usize,
) -> usize {
    match (stated(name, rung), needed_by) {
        (Some(0), Some(who)) => refuse(name, board_key, &who, "is stated as 0"),
        (Some(v), _) => v,
        (None, Some(who)) => refuse(name, board_key, &who, "is stated nowhere"),
        (None, None) => declared.unwrap_or(default),
    }
}

/// phase-460 W2 (issue 1421) -- a road that hands this script the entity
/// inventory's `NROS_PARAM_DECLARATION_STATUS` hands it the refusal too.
///
/// The inventory refuses the contract's `params:` when some nodes declare and
/// the rest do not (phase-446's every-node-or-none rule), and writes the reason
/// naming the silent nodes. The CMake and NuttX make roads stop on that status
/// (`nros dev image entity-facts`, the one producer both call), so it never reaches
/// here; a road that forwards the inventory to cargo by environment rather than
/// composing it in cmake gets the same rule at the same place every rung meets.
/// `absent`, `declared`, and an unset status all pass: only the producer's own
/// `refused` is a refusal, and a road that carries no status changes nothing.
fn refuse_partial_declaration() {
    let status = env::var("NROS_PARAM_DECLARATION_STATUS").unwrap_or_default();
    if status.trim() != "refused" {
        return;
    }
    let reason = env::var("NROS_PARAM_DECLARATION_REASON")
        .ok()
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| "(the road carried no NROS_PARAM_DECLARATION_REASON)".into());
    panic!(
        // issue 1421.
        "\n\nnros-params: the parameter store cannot be sized: the entity inventory REFUSED \
         the contract's `params:` declaration:\n  {reason}\n\
         Declare `params:` on every node in the image, or on none. The build stops here \
         rather than size the store from the crate defaults (phase-460 W2).\n"
    );
}

fn refuse(name: &str, board_key: &str, who: &Need, what: &str) -> ! {
    let Need {
        node,
        name: param,
        ty,
    } = who;
    // The descriptor road states the node and the parameter and not the type
    // (see `Need`), so the type clause is printed only when a road supplied
    // one. A sentence that says "is declared `?`" reads as a bug in the build
    // script rather than as a fact about the contract.
    let declares = match ty {
        Some(t) => format!("is declared `{t}` in its contract"),
        None => "is declared with a type that needs it".to_string(),
    };
    // phase-446 W4.
    panic!(
        "\n\nnros-params: parameter `{param}` on node `{node}` {declares}, so the parameter \
         store needs {name}, and {name} {what}.\n\
         A declaration, in code or in a contract, states a parameter's name and type; \
         how long a string or an array may be is a fact about the image it is built \
         into. State {name} as one of:\n  \
         - the image's `[image.<id>.knobs.params] {board_key} = <n>` in system.toml\n  \
         - the board's `[knobs.params] {board_key} = <n>`\n  \
         - the {name} environment variable\n"
    );
}
