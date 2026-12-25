//! phase-454 W4 (RFC-0100 D4) — building the one sizing descriptor.
//!
//! The SCHEMA and the reader live in [`nros_sizing_descriptor`], because every
//! consumer RFC-0100 D5 names has to read it and most of them are build scripts
//! that cannot depend on this crate. What lives HERE is the producer: the join
//! that turns an image's three existing inventories into the rows that file
//! carries.
//!
//! ```text
//!   entity inventory  --(kind, type, topic, qos)-.
//!   bound inventory   --(type -> wire bound)------+--> build/nros/sizing/<entry>.toml
//!   board descriptor  --(pointer, align, heap)---'
//! ```
//!
//! Nothing is re-derived. `EntityInventory` already counts entities and resolves
//! all four QoS policies (phase-454 W1–W3); `rosidl_codegen::bounds` already
//! prices types and refuses per type; the board descriptor already states the
//! rustc triple and the RFC-0049 memory rung. This module joins them and writes
//! the result down ONCE, which is the whole of D4:
//!
//! > `nros sync` writes one file per entry; consumers read it by path, never by
//! > environment.
//!
//! # The three rules this producer must not break
//!
//! **Refusal is per FIELD** (D6). A `keep_all` endpoint loses `depth` and the
//! `storage_bytes` that depends on it; its `history`, its `wire_bound_bytes` and
//! the image's `[types]` are untouched. That is why the refusals go on the ROW
//! rather than on the descriptor.
//!
//! **`[target]` comes from the BOARD** (D1). Build scripts run for the host
//! (phase-118-E), so the pointer width a `size_of` sees there is the host's. The
//! board states a rustc triple; [`target_facts`] reads the width off that, and
//! REFUSES a triple it does not know rather than guessing — a wrong pointer
//! width under-sizes a ring's length array, which is the direction that ships
//! `BufferTooSmall`.
//!
//! **Demand is UNFLOORED** (D7, issues 1015 + 1033). There is no
//! `c_array_pool_floor` in this file and there must not be one: the same
//! derivation feeds consumers with opposite right answers at zero, and 1015's
//! floor in a shared derivation silently defeated 1033's fix with every knob gate
//! green.
//!
//! # What this wave does NOT fill
//!
//! `[policy]` is empty, and that is the correct W4 answer rather than an
//! omission. D1: *"policy … who can answer: nobody — must be stated"*. No image
//! states a burst depth, a graph size or an MTU today; the first consumers that
//! want one (W6.a's `SUBSCRIBER_RING_DEPTH`, W6.b's XRCE stream history) bring
//! the rung that states it. Writing a derived number into `[policy]` now would be
//! the exact category error D1 exists to prevent.
//!
//! `[types]`'s `max_fields` / `max_kinds` / `max_nested_depth` were REFUSED here
//! through W4, with a reason naming W6.c as the wave that would reach them.
//! **phase-454 W6.c filled them**: codegen's own schema walk now records a
//! per-type shape into `nros_message_bounds.json`, and [`type_facts`] takes the
//! maximum over the image's types. The refusal survives for the case it was
//! always for — a type whose schema codegen could not build — and now names that
//! type instead of a wave.
//!
//! # Two producers, one composer (phase-454 W14)
//!
//! [`write_for_leaf`] is the LEAF road: a single-package cargo leaf, which has
//! all three inventories. [`write_for_model`] is the second, and it has ONE —
//! the resolved SystemModel. A workspace cargo image and every cmake / Zephyr
//! west / NuttX entry reach a model and nothing else, so through W12 they got no
//! descriptor at all and every D5 derivation was inert there.
//!
//! What a model-only descriptor may CLAIM is the decision W11 left open, and it
//! is settled by [`ModelHorizon`]: **emit what the SystemModel knows and REFUSE
//! every field it cannot source, naming the follow-up in each reason.** Nothing
//! is invented and nothing falls back — D6 is what makes a partial descriptor
//! safe to publish at all, because [`nros_sizing_descriptor::Fact::stated`] is
//! the only accessor that yields a value, so a consumer cannot read a refusal as
//! a default.
//!
//! W14 refused five fields there, every reason naming issue 1393. **Issue 1393
//! is closed, and none of the five is refused for the ROAD any more** — each is
//! composed from inputs the model roads now carry, by the same code the leaf
//! road runs, and refuses only on the input that is actually missing:
//!
//! | field | input, and who supplies it on a model road |
//! | --- | --- |
//! | `wire_bound_bytes` | the bound tables the image's closure REGISTERED (phase-457-payload W2) |
//! | `[types] max_fields` / `max_kinds` / `max_nested_depth` | the schema shapes in those same tables (W2) |
//! | `storage_bytes` | that bound, the board's pointer width (W4's triple) and the declared depth — [`set_storage_bytes`], the leaf road's own chain |
//! | `registration_path` | the backend (from `rmw`) and, for a backend that dispatches in place, an OBSERVATION of the endpoint's registration (phase-457 W3) |
//!
//! What stays refused is narrower than a road and is said in the reason: a road
//! handed no bound table at all ([`ModelHorizon::bound_inventory`]), and an
//! in-place-dispatching backend whose rows no probe observed
//! ([`ModelHorizon::registration_path`] — on the model road, every row no
//! CURRENT probe sidecar could be attributed to by the contract join; issue
//! 1594 joined the rest, `crate::contract_join::observe_registrations`).

use nros_sizing_descriptor::{
    Basis, CapacityNeed, Durability, Endpoint, EndpointKind, History, ParamStore, Params,
    RegistrationPath, Reliability, SizingDescriptor, Status, Target, Types,
};
use rosidl_codegen::bounds::BoundState;

use crate::entity_inventory::{
    ComponentEntities, Declaration, EntityInventory, EntityKind, InfraServices, ParamCapacity,
    ParamDeclarations, ParamProse, ParamServiceShape,
};

/// Which of issue 1319's registration paths an entry's Rust or C code takes.
///
/// The language half of the answer. The backend half is [`BackendSchema`]; the
/// two together select the path, and neither alone can.
///
/// # Why this is not [`nros_lang::Language`] (phase-469)
///
/// It is a NARROWING, in the sense RFC-0091 §1 and `nros-lang`'s own module
/// docs give the word: two values where the enumeration has three, because
/// C and C++ give the SAME answer to this question and saying so is
/// information. Replacing it with `Language` would make
/// [`registration_path`]'s table spell `(Language::C, _)` and
/// `(Language::Cpp, _)` as two arms that must agree, and nothing would then
/// state that they must.
///
/// What it was MISSING is the derivation — a narrowing is supposed to derive
/// from the enumeration rather than exist beside it, and this one had no
/// relationship to `Language` at all. [`From<nros_lang::Language>`] is that
/// relationship, and it is what makes a fourth language a compile error here:
/// whoever adds one has to answer "does it register like Rust or like C?"
/// rather than have the question not come up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryLanguage {
    Rust,
    /// C and C++ share a path here: both register through the same typed hint
    /// (`nros::rx_size_bound<M>` / `rx_buffer_hint`), and both fall to the raw
    /// no-hint row when they do not supply one.
    CFamily,
}

impl From<nros_lang::Language> for EntryLanguage {
    fn from(lang: nros_lang::Language) -> Self {
        match lang {
            nros_lang::Language::Rust => EntryLanguage::Rust,
            nros_lang::Language::C | nros_lang::Language::Cpp => EntryLanguage::CFamily,
        }
    }
}

/// Does the linked backend carry type descriptors?
///
/// Cyclone does, and `default_subscription_rx_bytes` can therefore reach a
/// type's bound at a type-erased site. zenoh and XRCE do not, and the arm that
/// serves them `returns None for every type — correctly, because MessageForRmw
/// carries no schema there` (issue 1319), so the registration takes `RX_BUF`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendSchema {
    Descriptors,
    Schemaless,
}

/// Does the backend dispatch a received sample IN PLACE?
///
/// **The axis issue 1319's four-row table did not have, and phase-454 W5
/// measured.** `Executor::open_subscription` asks
/// `handle.supports_process_in_place()` BEFORE it computes a slot size, and
/// returns through an in-place entry when the answer is yes — so a subscription
/// on such a backend allocates no receive region at all, whatever its type's
/// bound or the image's `RX_BUF` say. Measured on `contract-monitor-sub` over
/// zenoh: 672 bytes of arena for the whole registration.
///
/// **phase-456 W8 made the question apply to every LANGUAGE.** Until W8 the
/// capability was consulted in exactly one registration path — the Rust typed
/// one — so this axis reached only Rust entries and the C arm of
/// [`registration_path`] had to say so. The executor now has one consulting
/// site, `open_subscription`, which every registration that creates its own
/// subscriber goes through.
///
/// It is a property of the BACKEND and not of the entry, which is why it sits
/// beside [`BackendSchema`] rather than inside [`EntryLanguage`]: both of the
/// schemaless backends this tree ships answer an unconditional `true`
/// (`nros-rmw-zenoh`'s `supports_process_in_place`, and XRCE's
/// `xrce_subscription_supports_in_place`), while Cyclone leaves both vtable
/// slots NULL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendDispatch {
    /// The sample is handed to the callback out of the backend's own ring.
    InPlace,
    /// The runtime copies into an arena receive region it must budget for.
    Buffered,
}

/// The issue a model-road `registration_path` refusal names.
///
/// issue 1393 closed the FIELD axis: every field a model road used to refuse
/// for being a model road is now composed from an input that road carries. The
/// one per-row refusal left is an unobserved registration on a backend that
/// dispatches in place. Issue 1594 joined the workspace's probe sidecars onto
/// the model's rows (`contract_join::observe_registrations`), so a row refuses
/// now only where no FRESH sidecar could be attributed to it; the refusal
/// still names the issue, because that is where the attribution rule and its
/// remedies are written down.
// issue 1594 -- where the attribution rule and its remedies are written down;
// the refusal names the RULE, since a user cannot open the tracker.
pub const UNOBSERVED_ON_MODEL_ROAD_ISSUE: &str = "the contract join's attribution rule";

/// What a producer that has no LEAF inventories reads, and what that costs.
///
/// [`write_for_leaf`] reads a probed leaf; [`write_for_model`] reads a resolved
/// SystemModel (composed with `nros-metadata.json`) or a leaf's `system.toml`
/// declaration. Since issue 1393 closed, both roads receive the bound tables
/// their interface closure registered and the board's triple, so the FIELDS
/// they can state are the leaf road's. What a horizon still changes is PROSE:
/// which input a refusal was written from, and — for the one input the model
/// road genuinely lacks, an observation of each registration — why.
///
/// Carrying it as a value rather than a `bool` is what lets a refusal say WHICH
/// road it was written on: "a workspace cargo image" and "a cmake entry" want
/// different remedies, and a reader holding the file has no other way to tell
/// which producer wrote it.
#[derive(Debug, Clone)]
pub struct ModelHorizon {
    road: String,
    from: &'static str,
    unobserved: &'static str,
    /// Issue 1655 — the standalone-leaf declaration road.
    leaf_declaration: bool,
    /// Why this road may not state `[types] max_wire_bound_bytes`, when it may
    /// not ([`Self::refusing_closure_wire_bound`]).
    closure_wire_bound_refused: Option<String>,
}

/// What a model-only producer reads, in the words its refusals use.
///
/// phase-457 W0.b — the horizon gained a SECOND source, and the prose is not
/// interchangeable. A standalone leaf has no resolved SystemModel at all; a
/// refusal telling its author that "the resolved SystemModel carries no
/// observation" aims them at an artifact that does not exist on their road,
/// which is the diagnostic failure issue 1033 records one layer down ("a
/// diagnostic that survives the mechanism it describes aims the next reader at
/// a wall").
const FROM_MODEL: &str = "the resolved SystemModel and `nros-metadata.json`";
const FROM_LEAF_DECLARATION: &str =
    "the leaf's own `system.toml` `[[component]] entities` declaration alone";
const FROM_LEAF_CENSUS: &str =
    "the leaf's census (its program built for the host and run, `entities = \"census\"`)";

/// Why an endpoint's registration is UNOBSERVED, per SOURCE.
///
/// The two sources lack the observation for different reasons, and the
/// remedies differ. The model road's rows describe endpoints whose code a
/// workspace probe DID run — the sidecars carry `in_place` — and since issue
/// 1594 the producer joins them; a row still unobserved is one no FRESH
/// sidecar could be attributed to. A leaf DECLARATION names an entity and no call site at
/// all; issue 1522 ruled that population a refusal by design, because there is
/// no registrar for a classifier to be consistent with.
const MODEL_ROWS_ARE_NOT_JOINED_TO_THE_PROBE: &str = "no per-endpoint observation was joined \
     onto this row: the observation lives in the workspace's metadata-probe sidecars, and none \
     that is CURRENT could be attributed to this endpoint by the contract join (no workspace \
     named to this producer, a stale or missing sidecar, a remapped node, a relative written \
     name, or a key that is not unique on both sides)";
const A_DECLARATION_IS_NOT_A_CALL_SITE: &str = "a declaration names the entity, never the CALL \
     SITE that registers it, and nine of the executor's eleven subscription entry points cannot \
     dispatch in place -- which one a site calls is visible only in the source, so this population \
     is refused by design)";

impl ModelHorizon {
    /// `road` names the producer in prose — "a workspace cargo image",
    /// "a cmake entry". It appears verbatim in every refusal.
    pub fn new(road: impl Into<String>) -> Self {
        Self {
            road: road.into(),
            from: FROM_MODEL,
            unobserved: MODEL_ROWS_ARE_NOT_JOINED_TO_THE_PROBE,
            leaf_declaration: false,
            closure_wire_bound_refused: None,
        }
    }

    /// phase-457 W0.b (issues 1407 / 1378) — the STANDALONE LEAF road.
    ///
    /// Same horizon, different input: a copy-out cmake project has no bringup
    /// and no SystemModel, so `EntityDecl::parse` over its `system.toml` is the
    /// whole of what it declares. Only the first clause of each reason, and the
    /// account of why a registration is unobserved, move.
    pub fn for_leaf_declaration(road: impl Into<String>) -> Self {
        Self {
            road: road.into(),
            from: FROM_LEAF_DECLARATION,
            unobserved: A_DECLARATION_IS_NOT_A_CALL_SITE,
            leaf_declaration: true,
            closure_wire_bound_refused: None,
        }
    }

    /// Issue 2043 -- the standalone-leaf road when its entities are its
    /// CENSUS (`entities = "census"`): the inventory is what the program
    /// created when it was run, so the image-wide counts the declaration road
    /// refuses ([`Self::is_leaf_declaration`]) are stated. A census records
    /// entities, never the call site that registered each, so a row's
    /// registration path stays unobserved as on the declaration road.
    pub fn for_leaf_census(road: impl Into<String>) -> Self {
        Self {
            road: road.into(),
            from: FROM_LEAF_CENSUS,
            unobserved: A_DECLARATION_IS_NOT_A_CALL_SITE,
            leaf_declaration: false,
            closure_wire_bound_refused: None,
        }
    }

    /// A road whose take buffer may be sized from the SUBSCRIBED set only, so
    /// `[types] max_wire_bound_bytes` -- the CLOSURE maximum `RX_BUF` is sized
    /// from -- is refused with `why` whatever the bound tables say. The Zephyr
    /// west Rust image is one: the closure it can see is the workspace's
    /// `generated/` tree, which is not every interface the image links, so a
    /// maximum over it could under-size the buffer.
    pub fn refusing_closure_wire_bound(mut self, why: impl Into<String>) -> Self {
        self.closure_wire_bound_refused = Some(why.into());
        self
    }

    /// Is this the standalone-leaf DECLARATION road (`--from-leaf`)?
    pub fn is_leaf_declaration(&self) -> bool {
        self.leaf_declaration
    }

    /// The `bounds_error` a producer supplies when its caller handed it NO
    /// bound table.
    ///
    /// Since phase-457-payload W2 both model roads pass every table their
    /// closure registered (`--bound-inventory`, from
    /// `NROS_MESSAGE_BOUNDS_FRAGMENTS` on cmake and `generated_bound_tables` on
    /// a cargo workspace), so reaching this means the closure registered none —
    /// a narrower and actionable statement than "this road has no bound
    /// inventory", which stopped being true when W2 landed. It reaches TWO
    /// families through the code that already exists: `wire_bound_bytes` on
    /// every row and `[types]`'s three maxima.
    pub fn bound_inventory(&self) -> String {
        format!(
            "this descriptor was written from {from} ({road}), and that road handed it no \
             message-bound table: no `nros_message_bounds.json` is registered for this image's \
             interface closure. Codegen writes one beside every interface package it generates \
             (`nros configure`, or the build that runs codegen), so a type nothing generated is a type \
             nothing priced",
            from = self.from,
            road = self.road
        )
    }

    /// `registration_path`'s refusal for an endpoint whose registration nothing
    /// OBSERVED, on a backend that dispatches in place.
    ///
    /// The one per-row refusal that is still about the road. On such a backend
    /// the row's answer turns on which entry point the endpoint's code calls —
    /// in place, or one of the buffered rows — and crediting it with in-place
    /// dispatch prices it at NO receive region (issue 1340), so it is refused
    /// and keeps its region: the over-statement, never the under-size.
    pub fn registration_path(&self) -> String {
        self.registration_path_because(None)
    }

    /// Issue 2927 -- [`Self::registration_path`], naming the cause that fired
    /// when the producer knows it (the contract join's own reason for this
    /// row) instead of the road's list of every cause that could.
    pub fn registration_path_because(&self, specific: Option<&str>) -> String {
        let why = specific.unwrap_or(self.unobserved);
        format!(
            "this descriptor was written from {from} ({road}), which does not say how each \
             endpoint REGISTERS -- {why}. The backend dispatches in place, so the row turns on the \
             entry point, and crediting an unobserved endpoint with in-place dispatch would price \
             it at no receive region; refused, so it keeps its region. {tracked}",
            from = self.from,
            road = self.road,
            why = why,
            tracked = if self.unobserved == MODEL_ROWS_ARE_NOT_JOINED_TO_THE_PROBE {
                format!(
                    "Run `nros configure` in the workspace so its probe sidecars are current; this is \
                     {UNOBSERVED_ON_MODEL_ROAD_ISSUE}"
                )
            } else {
                "Refused by design on this road".to_string()
            },
        )
    }
}

/// Everything the producer needs, stated by the caller that HAS it.
///
/// A struct rather than nine arguments because every one of these is
/// independently refusable and a caller must be able to say "I do not know this"
/// without reordering a call.
#[derive(Debug, Default)]
pub struct DescriptorInputs<'a> {
    /// The entry this descriptor is for. Becomes the file stem and `[meta] entry`.
    pub entry: String,
    /// What the image declares. `None` when the inventory refused or nothing was
    /// probed — the descriptor is then `status = "refused"` with no endpoint rows,
    /// which is a different statement from "this image has no endpoints".
    pub inventory: Option<&'a EntityInventory>,
    /// `pkg/msg/Name -> bound`, from the leaf's `generated/` trees.
    pub bounds: Vec<(String, BoundState)>,
    /// phase-454 W6.c — `pkg/msg/Name -> CycloneDDS schema shape`, from the SAME
    /// rows as [`Self::bounds`].
    ///
    /// The inner `Option` is the type's own answer (`None` = codegen could not
    /// build that schema, or the tree predates the field); a type MISSING from
    /// this table is the table-level miss `bounds` has too, and the two are
    /// distinguished the same way — by a lookup returning `None` rather than by a
    /// sentinel.
    pub schema_shapes: Vec<(String, Option<rosidl_codegen::schema_value::SchemaShape>)>,
    /// Why there is no bound table, when there is none.
    pub bounds_error: Option<String>,
    /// The rustc target triple the board pins. `None` for a board that pins none
    /// (a host build), where the HOST is the target and the width is this
    /// process's own — which is the one case a host answer is the right answer.
    pub target_triple: Option<String>,
    /// Is the target the host? Decides whether an absent triple is an answer.
    pub host_build: bool,
    /// `[knobs.memory] heap_bytes`, the RFC-0049 board rung.
    pub heap_budget_bytes: Option<usize>,
    /// The entry's language, for the registration path.
    pub language: Option<EntryLanguage>,
    /// phase-454 (issue 1408) — what the contract says about this image's
    /// PARAMETERS, for `[params]`.
    ///
    /// A field of its own rather than a read off [`Self::inventory`], because
    /// the two arrive by different roads and only one road has both. The leaf
    /// road's inventory is PROBED out of the leaf's own metadata and carries no
    /// parameter declarations at all; its parameters come from the resolved
    /// SystemModel beside it. The model road's inventory carries them already,
    /// having been composed from the same model. Reading
    /// `inventory.param_declarations()` here would therefore answer
    /// [`ParamDeclarations::Absent`] on the leaf road for a leaf whose contract
    /// declares parameters — "nobody said" for a statement that was made, which
    /// is the one mistake this whole schema exists to prevent.
    ///
    /// `None` is the same statement as `Some(&ParamDeclarations::Absent)` and
    /// is what a caller with no model at all passes; both leave `[params]`
    /// empty.
    pub params: Option<&'a ParamDeclarations>,
    /// Issue 1706 -- what the BRINGUP declares that builds a parameter store
    /// without a contract count: the `param_services` axis and a launch
    /// `<param>` seed ([`InfraServices::launch_seeds_params`]). With
    /// [`Self::params`] it composes `[params] store`.
    ///
    /// `None` when this producer read no bringup at all; `store` is then stated
    /// only when the contract's declarations answer it on their own.
    pub infra: Option<InfraServices>,
    /// phase-486 -- `[image] infra_families`: which runtime service families
    /// the image builds, as its ~~`NROS_DECLARED_INFRA_QUERYABLES`~~ carrier used
    /// to say. Not always [`Self::infra`]'s: the cargo leaf unions in the
    /// families its manifest compiles (`leaf_entity_env::leaf_infra`), where
    /// the store view keeps `param_services` only where it is compiled in.
    /// `None` leaves the field ABSENT, the carrier's absence.
    pub infra_families: Option<nros_sizing_descriptor::InfraFamilies>,
    /// Whether the linked backend carries type descriptors.
    pub backend_schema: Option<BackendSchema>,
    /// Whether the linked backend dispatches in place (phase-454 W5). `None`
    /// for a backend this writer does not know — refused with the schema half,
    /// because the two together select the path and neither alone can.
    pub backend_dispatch: Option<BackendDispatch>,
    /// The backend's name, for prose only.
    pub rmw: Option<String>,
    /// phase-454 W14 — this producer's HORIZON, when it is narrower than the
    /// leaf road's. `None` on the leaf road, which has every input.
    ///
    /// `Some` changes PROSE, never which fields are composed (issue 1393): the
    /// `registration_path` refusal for an unobserved row on an in-place backend
    /// says why this road has no observation, and the `bounds_error` a caller
    /// supplies says which road handed over no table. Every field is composed
    /// by the same code on every road, from whatever inputs it was given.
    pub horizon: Option<ModelHorizon>,
}

/// Build the descriptor.
pub fn build(inputs: &DescriptorInputs<'_>) -> SizingDescriptor {
    let mut desc = SizingDescriptor::new(&inputs.entry, Status::Derived, Basis::Contract);
    desc.target = target_facts(inputs);

    match inputs.inventory {
        None => {
            // D6: a refusal names what it refused and never widens the basis.
            // `Closure` here is not a fallback to a wider set of rows -- there
            // are no rows. It is the honest statement that whatever a consumer
            // sizes now describes the link closure, because nothing described
            // the image.
            desc.meta.status = Status::Refused;
            desc.meta.basis = Basis::Closure;
            desc.meta.refuse(
                "undeclared_endpoints",
                "the entity inventory did not compose for this entry, so how many endpoints \
                 stayed silent is not known -- absence is not zero",
            );
        }
        Some(inv) => {
            // phase-517 W5 -- rows only the probe stated (no contract) say so.
            match inv.stated_by() {
                crate::entity_inventory::StatedBy::Probe => desc.meta.basis = Basis::Probe,
                // phase-550 W6d -- declared rows never read as observed ones.
                crate::entity_inventory::StatedBy::Declared => {
                    desc.meta.basis = Basis::Declared;
                }
                _ => {}
            }
            let rows = endpoint_rows(inv, inputs, &desc.target);
            desc.meta
                .set_undeclared_endpoints(Some(count_undeclared(&rows)));
            desc.endpoints = rows;
            // The contract's per-node-instance inventory, where it declares
            // endpoints: the table every registration of the image is held to.
            // Absent otherwise, and then the descriptor reads as it always did.
            if let Some(rows) = inv.declared_inventory() {
                desc.inventory = rows.to_vec();
            }
            desc.meta.status = overall_status(&desc);
        }
    }

    desc.image = image_facts(inputs);
    desc.types = type_facts(inputs, &desc.endpoints);
    // phase-454 (issue 1408) — `[params]`. On the SHARED composer, so both
    // producers fill it from the one derivation: a second `param_facts` beside
    // `write_for_model` is exactly how two producers of one schema come to
    // disagree, which is issue 1025 one artifact over.
    //
    // Deliberately NOT folded into `overall_status` — see `overall_status`.
    desc.params = param_facts(inputs);
    // `[policy]` stays empty. See the module docs: a policy fact is STATED, and
    // nothing states one yet.
    desc.sort_endpoints();
    desc.sort_inventory();
    desc
}

/// `[target]` — from the board, never from this process.
fn target_facts(inputs: &DescriptorInputs<'_>) -> Target {
    let mut t = Target::default();
    match (inputs.target_triple.as_deref(), inputs.host_build) {
        (Some(triple), _) => match abi_for_triple(triple) {
            Some((pointer, align)) => {
                t = Target::new(Some(pointer), Some(align), inputs.heap_budget_bytes);
            }
            None => {
                let reason = format!(
                    "the board pins rustc target `{triple}`, whose ABI this writer does not \
                     model -- add it to `abi_for_triple`. A guessed pointer width under-sizes \
                     a ring's length array, so it is refused rather than assumed"
                );
                t.refuse("pointer_bytes", reason.clone());
                t.refuse("max_align", reason);
            }
        },
        // No triple and a HOST build: the target IS this process, so this is the
        // one case where reading the width here answers the right question.
        (None, true) => {
            t = Target::new(
                Some(std::mem::size_of::<usize>()),
                Some(HOST_MAX_ALIGN),
                inputs.heap_budget_bytes,
            );
        }
        (None, false) => {
            // RFC-0100 D1; the host-`size_of` trap is phase-118-E.
            let reason = "the board pins no rustc target and this is not a host build, so the \
                          target ABI is unknown. `[target]` must come from the board -- a \
                          build script's own `size_of` answers for the HOST"
                .to_string();
            t.refuse("pointer_bytes", reason.clone());
            t.refuse("max_align", reason);
        }
    }
    if inputs.heap_budget_bytes.is_none() {
        // RFC-0100 D11, and phase-593 W3: on a Zephyr board without an MMU an
        // unstated heap is the RAM the link leaves free. Its floor is resolved
        // at configure (from Kconfig this writer never sees) and its size at
        // link, so the honest answer here is a refusal that says where each
        // number is decided and which command reports it -- never a re-derived
        // floor, which would be a second derivation of a configure fact.
        t.refuse("heap_budget_bytes", HEAP_UNSTATED_REASON);
    }
    t
}

/// Why `[target] heap_budget_bytes` is refused when the board states no
/// `[knobs.memory] heap_bytes`. User-facing: it names the facts and the
/// command, nothing else.
pub(crate) const HEAP_UNSTATED_REASON: &str = "the board states no `[knobs.memory] heap_bytes`, so the build decides the heap and this \
     file cannot state it. On a Zephyr board without an MMU the heap is the RAM the link \
     leaves free: its floor is fixed at configure and its size at link, and \
     `just mem-report <elf>` reports both beside the statics. Elsewhere it is the platform's \
     configured default";

/// The largest fundamental alignment a pool must satisfy.
///
/// `align_of::<u64>()` on every target this tree builds for, 32-bit ARM and
/// RISC-V included. Named rather than spelled inline so the one assumption in
/// [`abi_for_triple`] has somewhere to be argued with.
const HOST_MAX_ALIGN: usize = 8;

// GitHub #6753.
/// The pointer width of a rustc target triple, by the same
/// table as `[target] pointer_bytes`; `None` for an architecture it does not
/// model.
pub fn pointer_bytes_for_triple(triple: &str) -> Option<u32> {
    abi_for_triple(triple).and_then(|(p, _)| u32::try_from(p).ok())
}

/// `(pointer_bytes, max_align)` for a rustc target triple.
///
/// Keyed on the ARCHITECTURE, which is the first dash-separated component and
/// the only part that decides either number. `None` for an architecture this
/// writer has not been told about — a refusal, per the module docs, because a
/// guessed width is an under-size in the direction that ships `BufferTooSmall`.
///
/// This is not `CARGO_CFG_TARGET_POINTER_WIDTH`: that variable exists only
/// inside a build script compiled for the target, which is exactly the place
/// RFC-0100 D1 says the answer must not come from.
fn abi_for_triple(triple: &str) -> Option<(usize, usize)> {
    let arch = triple.split('-').next()?;
    let pointer = match arch {
        a if a.starts_with("thumbv") => 4,
        a if a.starts_with("armv") || a == "arm" => 4,
        a if a.starts_with("riscv32") => 4,
        "i586" | "i686" | "x86" => 4,
        "xtensa" => 4,
        "x86_64" => 8,
        "aarch64" => 8,
        a if a.starts_with("riscv64") => 8,
        _ => return None,
    };
    // 8 on every one of them: `u64` and `f64` take 8-byte alignment on ARM,
    // RISC-V and x86_64 alike. i686 is the classic exception (4-byte `u64`
    // alignment in the SysV i386 ABI) and over-stating it there costs padding,
    // never correctness.
    Some((pointer, HOST_MAX_ALIGN))
}

/// One row per endpoint the image's code creates. The runtime's own endpoints
/// have no row: the image's `infra_families` describe them
/// ([`infra_registered_types`]), from the image's features rather than the
/// probe's (GitHub #7032).
fn endpoint_rows(
    inv: &EntityInventory,
    inputs: &DescriptorInputs<'_>,
    target: &Target,
) -> Vec<Endpoint> {
    let mut rows = Vec::new();
    for comp in inv.components() {
        if !matches!(comp.declaration, Declaration::Stated(_)) {
            continue;
        }
        // GitHub #7030 -- one `[[endpoint]]` per endpoint: a contract row
        // stated `count: N` is N of them, and every consumer of this table
        // (transient-local publishers, service queryables) counts its rows.
        for d in crate::entity_inventory::each_instance(comp.declaration.code_entities()) {
            let Some(kind) = endpoint_kind(d.kind) else {
                continue;
            };
            // A row with no type or no topic cannot be joined by anything --
            // both inventories key on `(kind, type, topic)`. Skipping it would
            // be an under-report, so it is counted as undeclared instead, by
            // being absent from a table whose `undeclared_endpoints` says so.
            let (Some(ty), Some(topic)) = (d.type_name.as_deref(), d.topic()) else {
                continue;
            };
            rows.push(endpoint_row(kind, ty, topic, d, inputs, target));
        }
    }
    rows
}

pub(crate) fn endpoint_kind(k: EntityKind) -> Option<EndpointKind> {
    Some(match k {
        EntityKind::Publisher => EndpointKind::Publisher,
        EntityKind::Subscription => EndpointKind::Subscription,
        EntityKind::ServiceServer => EndpointKind::ServiceServer,
        EntityKind::ServiceClient => EndpointKind::ServiceClient,
        EntityKind::ActionServer => EndpointKind::ActionServer,
        EntityKind::ActionClient => EndpointKind::ActionClient,
        // Not endpoints: they carry no type and no topic, so they have no
        // identity this table can key on. `EntityKind::carries_qos_depth`
        // already draws exactly this line.
        EntityKind::Timer | EntityKind::GuardCondition | EntityKind::Device => return None,
    })
}

/// How many cache queryables an image's DECLARED ENTITIES imply — issue 1378.
///
/// **This is not a second rule.** It is
/// [`nros_sizing_descriptor::transient_local_publishers`]'s rule, fed from the
/// other kind of row: a `[[component]] entities = [...]` declaration rather
/// than a descriptor's `[[endpoint]]` table. The two mappings it goes through
/// ([`endpoint_kind`], [`map_durability`]) are the ones the descriptor writer
/// already uses, so a kind or a durability spelling cannot mean one thing here
/// and another there.
///
/// It exists because the road that FAILED has no descriptor to read. Measured
/// 2026-09-20 on `examples/qemu-armv7a-nuttx/c/action-server`, the image issue
/// 1378 was filed against: `nros ws entity-facts --leaf` answered
/// ~~`NROS_DECLARED_SERVICE_SERVERS=3`~~ / ~~`INFRA_QUERYABLES=none`~~, the zenoh
/// backend sized `ZPICO_MAX_QUERYABLES=3` from exactly that, and the action
/// server's own `/status` cache queryable was the FOURTH declaration — `Full`,
/// at boot, with `rclc_executor_attach_action_server` returning -1. The cargo-leaf
/// road never saw it because `nros sync` writes that road a descriptor, whose
/// `action_server` row phase-455 W5 already counts.
///
/// A row with no type or no topic still counts: the rule reads only `kind` and
/// `durability`, and the two names are for the refusal prose. Skipping such a
/// row would be an under-report, which is the one direction this number must
/// never go.
pub fn transient_local_publishers_from_decls(
    decls: &[crate::entity_inventory::EntityDecl],
) -> nros_sizing_descriptor::Fact<usize> {
    let answer = nros_sizing_descriptor::transient_local_publishers_over(tl_rows(decls));
    // WHETHER A DECLARATION EXISTS is this adapter's question; WHAT IT IMPLIES
    // is the rule's. They come apart for exactly one input: a component that
    // declares only timers and guard conditions. `endpoint_kind` drops those
    // (they carry no topic and no type, so no endpoint table can key on them),
    // which leaves the rule with no rows and makes it answer `Absent` — "nobody
    // said". Nobody did say: such an image declared its whole surface and none
    // of it is a publisher, so the honest answer is ZERO, and reporting it as a
    // refusal would make a consumer warn about a number it has.
    match answer {
        nros_sizing_descriptor::Fact::Absent if !decls.is_empty() => {
            nros_sizing_descriptor::Fact::Stated(0)
        }
        other => other,
    }
}

/// The declarations as the rule's rows -- ONE mapping, shared by the count and
/// its bound, so the two cannot disagree about which row is a publisher.
fn tl_rows(
    decls: &[crate::entity_inventory::EntityDecl],
) -> impl Iterator<Item = nros_sizing_descriptor::TlRow<'_>> {
    decls.iter().flat_map(|d| {
        let row = endpoint_kind(d.kind).map(|kind| nros_sizing_descriptor::TlRow {
            kind,
            durability: match d.durability.and_then(map_durability) {
                Some(v) => nros_sizing_descriptor::Fact::Stated(v),
                None => nros_sizing_descriptor::Fact::Absent,
            },
            topic: d.topic().unwrap_or("<unnamed>"),
            type_name: d.type_name.as_deref().unwrap_or("<untyped>"),
        });
        // A companion-carried publisher opens a second publisher, with the
        // same QoS, on the companion topic: a second row for the rule, so a
        // transient-local one is two caches.
        let twice = d.kind == EntityKind::Publisher && d.companion_overhead.is_some();
        let second = row.clone().filter(|_| twice);
        row.into_iter().chain(second)
    })
}

/// The slots a pool must hold for these declarations' transient-local
/// publishers: the count when [`transient_local_publishers_from_decls`] states
/// one, its WORST CASE when it refuses -- issue 1572, RFC-0100 D6. See
/// [`nros_sizing_descriptor::transient_local_publishers_bound_over`].
///
/// `None` only for no declarations at all, where the count is `Absent` too.
/// Declarations with no endpoint rows (timers only) bound at zero, for the
/// reason the count's adapter gives.
pub fn transient_local_publishers_bound_from_decls(
    decls: &[crate::entity_inventory::EntityDecl],
) -> Option<usize> {
    if decls.is_empty() {
        return None;
    }
    Some(nros_sizing_descriptor::transient_local_publishers_bound_over(tl_rows(decls)).unwrap_or(0))
}

fn endpoint_row(
    kind: EndpointKind,
    ty: &str,
    topic: &str,
    d: &crate::entity_inventory::EntityDecl,
    inputs: &DescriptorInputs<'_>,
    target: &Target,
) -> Endpoint {
    let mut ep = Endpoint::new(kind, ty, topic);

    // phase-454 W12 -- did the contract join attribute this row?
    //
    // `Some(why)` means a contract WAS authored for this image and this row
    // could not be matched to one of its endpoints WITH CERTAINTY. All four QoS
    // facts then refuse TOGETHER, because they come from one attribution and
    // half an attribution is the mis-key the refusal exists to prevent:
    // publishing a reliability against one endpoint and a depth against another
    // describes no image at all.
    //
    // REFUSED and not ABSENT, deliberately. `Absent` is "nobody said", which is
    // what a leaf with no contract gets and why such a leaf is byte-identical;
    // this reader LOOKED, so the fact carries its prose to the consumer that
    // would otherwise have defaulted silently (RFC-0100 D6). Either way the row
    // still counts toward `undeclared_endpoints`, so every per-endpoint
    // consumer keeps its worst case.
    let unattributed = d.contract_refusal.as_deref();
    let history = if unattributed.is_some() {
        None
    } else {
        d.history.and_then(map_history)
    };
    if let Some(why) = unattributed {
        for field in ["depth", "history", "reliability", "durability"] {
            ep.refuse(field, why.to_string());
        }
        // phase-519 W3b -- and the declared arrival curve, on a subscription, the
        // only kind that has one: it comes from the same attribution.
        if kind == EndpointKind::Subscription {
            ep.refuse("arrival_rate_mhz", why.to_string());
        }
    } else {
        // phase-519 W3b (RFC-0074) -- the declared arrival rate, for the
        // registration to hand the backend. A rate the `u32` options field
        // cannot hold (above ~4.3 MHz) is refused rather than truncated.
        if let Some(rate) = d
            .arrival_rate
            .filter(|_| kind == EndpointKind::Subscription)
        {
            match u32::try_from(rate.milli_hz()) {
                Ok(mhz) => {
                    ep.set_arrival_rate_mhz(Some(mhz));
                }
                Err(_) => {
                    ep.refuse(
                        "arrival_rate_mhz",
                        format!(
                            "arrival_curve rate_hz = {} on subscription {topic} does not fit the \
                             `uint32_t` millihertz field of `rmw_subscription_options_t`",
                            rate.hz()
                        ),
                    );
                }
            }
        }
        ep.set_history(history);
        ep.set_reliability(d.reliability.and_then(map_reliability));
        ep.set_durability(d.durability.and_then(map_durability));
        // `keep_all` kills the depth-derived fields and NOTHING else --
        // RFC-0100 D6, the one trigger that ships a too-small buffer rather than
        // a too-large one. phase-454 W3 implements the same refusal one level
        // up, for the whole depth table; carrying it per row is what lets the
        // rest of this image size.
        if history == Some(History::KeepAll) {
            // RFC-0100 D6
            ep.refuse(
                "depth",
                format!(
                    "history = keep_all on {} {topic}: a KEEP_ALL queue has no static bound, so \
                     a depth beside it prices nothing",
                    kind.tag()
                ),
            );
        } else {
            ep.set_depth(d.depth);
        }
    }

    // Everything below is a property of the TYPE and of the IMAGE, not of the
    // attribution, so it survives a refusal above -- D6: a refusal never
    // degrades another consumer's facts.
    let bound = set_wire_bound(&mut ep, kind, ty, inputs);
    // GitHub #7556 -- a subscription on a companion topic receives each sample
    // wrapped, so its receive region is sized for the wrapper too: the same
    // `bound + overhead` the registration claims at run time.
    let bound = match (bound, d.companion_overhead) {
        (Some(b), Some(k)) if kind == EndpointKind::Subscription => {
            ep.set_wire_bound_bytes(Some(b + k));
            Some(b + k)
        }
        (b, _) => b,
    };
    // GitHub #7603 follow-up -- a publisher on a companion topic also opens
    // the companion topic's publisher, which sends each sample as a frame:
    // the row says so, and how large a frame is.
    if kind == EndpointKind::Publisher
        && let Some(k) = d.companion_overhead
    {
        match bound {
            Some(b) => {
                ep.set_companion_frame_bytes(Some(b + k));
            }
            None => {
                ep.refuse(
                    "companion_frame_bytes",
                    format!(
                        "publisher {topic} is carried as E2E companion frames and its type has \
                         no wire bound, so a frame has none either"
                    ),
                );
            }
        }
    }

    // phase-457 W3 — ONE composer, on every road, because the path is no longer
    // one answer per image.
    //
    // phase-454 W14 had the model road refuse the field OUTRIGHT here: with the
    // in-place row inferred from the entry's LANGUAGE, a road with no single
    // language could say nothing at all. Now that the row is OBSERVED per
    // endpoint the model road can state it — the two halves it needs are the
    // backend (from `rmw`, which it has) and the observation (from the probe's
    // metadata, which W0 composed in) — while the two buffered rows still need
    // the language and still refuse with the horizon's own prose. So the
    // road-specific refusal moved INSIDE the composer, where the arm that
    // actually runs out of inputs is the one that reports.
    match registration_path(
        kind,
        inputs,
        d.in_place_capable,
        d.observed_buffered_row,
        d.observation_refusal.as_deref(),
    ) {
        Ok(path) => {
            ep.set_registration_path(Some(path));
        }
        Err(why) => {
            ep.refuse("registration_path", why);
        }
    }

    // Only a subscription claims a topic-sample receive region. Every other kind
    // leaves `storage_bytes` ABSENT, which is the accurate statement: nothing
    // refused it, there is simply no such region. A publisher serializes into a
    // per-call stack array, which is a transmit buffer and a different question.
    if kind.receives_topic_sample() {
        // issue 1393 — ONE chain on every road. phase-454 W14 refused this
        // field outright under a horizon, with a reason saying the region had
        // "neither of its two sizes"; once phase-457-payload W2 handed the model
        // roads their bound tables and W4 their triple, that reason was FALSE on
        // a row stating both `wire_bound_bytes` and `[target] pointer_bytes`
        // beside it (measured: `examples/workspaces/cpp`'s `linux_entry`). The
        // chain refuses on whichever input is actually missing and names the
        // refusal it inherits, so the diagnosis is the row's own.
        if unattributed.is_some() {
            ep.refuse(
                "storage_bytes",
                "`depth` is refused (this endpoint was not attributed to a contract \
                 declaration), and a receive region is sized from it",
            );
        } else {
            set_storage_bytes(&mut ep, bound, target, history == Some(History::KeepAll));
        }
    }
    ep
}

/// The wire bound, joined from the bound inventory by the same `pkg/msg/Name`
/// spelling both tables use. Returns it, because the receive region is sized
/// from it.
///
/// A FUNCTION rather than an inline block because phase-454 W12 gave
/// [`endpoint_row`] a second exit: a row the contract could not be attributed to
/// still has a type, so it still has a bound, and refusing the QoS must not
/// refuse the payload class beside it (RFC-0100 D6 — a refusal never degrades
/// another consumer's facts).
fn set_wire_bound(
    ep: &mut Endpoint,
    kind: EndpointKind,
    ty: &str,
    inputs: &DescriptorInputs<'_>,
) -> Option<usize> {
    // phase-461 W3 -- a service or action row's `type` is the INTERFACE
    // (`pkg/srv/Name`), and no such type ever crosses a wire. What crosses it,
    // and what a server's inbox slot has to hold, is the REQUEST
    // (`pkg/srv/Name_Request`); codegen prices that one since W3 and priced
    // neither before it, which is why W6.a's own header records this join
    // refusing on every in-tree image.
    //
    // phase-457 W1 (issue 1506) -- a SET, because an action server's three
    // queryables share one ring and receive three different request types. The
    // spellings come from `rosidl_codegen` and never from a `format!` here,
    // because several consumers join on them.
    //
    // ONE unpriced member refuses the whole row, exactly as
    // `declared_service_request_bytes` refuses a whole family: the slot is
    // shared, so a maximum over the members that answered is not a bound on the
    // ones that did not.
    let bound = bound_over(ep, "wire_bound_bytes", &received_types_of(kind, ty), inputs);
    ep.set_wire_bound_bytes(bound);
    // Issue 1808 -- a client also RECEIVES, and what it receives is the reply:
    // the same join over the other half's types, under its own field.
    let replied = replied_types_of(kind, ty);
    if !replied.is_empty() {
        let reply = bound_over(ep, "reply_bound_bytes", &replied, inputs);
        ep.set_reply_bound_bytes(reply);
    }
    bound
}

/// The largest bound over `members`, or `None` with `field` refused on `ep`.
///
/// ONE unpriced member refuses the whole field: the slot it sizes is shared,
/// so a maximum over the members that answered is not a bound on the ones that
/// did not.
fn bound_over(
    ep: &mut Endpoint,
    field: &str,
    members: &[String],
    inputs: &DescriptorInputs<'_>,
) -> Option<usize> {
    let mut bound: Option<usize> = None;
    for member in members {
        let member = member.as_str();
        match lookup_bound(&inputs.bounds, member) {
            Some(BoundState::Bounded { rx, .. }) => {
                bound = Some(bound.unwrap_or(0).max(*rx));
            }
            Some(BoundState::Unbounded { reason }) => {
                ep.refuse(field, format!("`{member}` has no static bound: {reason}"));
                bound = None;
                break;
            }
            Some(BoundState::Unresolved { reason }) => {
                ep.refuse(field, format!("`{member}` was not priced: {reason}"));
                bound = None;
                break;
            }
            None => {
                ep.refuse(
                    field,
                    match &inputs.bounds_error {
                        Some(e) => format!("no bound inventory for this entry: {e}"),
                        None => format!(
                            "`{member}` is in no `nros_message_bounds.json` beside this entry -- \
                             run `nros configure` so codegen prices it"
                        ),
                    },
                );
                bound = None;
                break;
            }
        }
    }
    bound
}

/// The arena region one buffered subscription claims, in TARGET bytes.
///
/// MIRROR of `executor::arena::buffered_region_size`, the function the allocator
/// itself calls, and of `nros-node/build.rs`'s `buffered_region` which prices it
/// today. The difference -- and the reason this belongs in the descriptor -- is
/// the length word: that build script spells it `RING_LEN_BYTES = 8` with its own
/// comment saying *"taken at its 64-bit width. A 32-bit target spends 4, so this
/// over-states there"*. The board knows which.
fn set_storage_bytes(ep: &mut Endpoint, bound: Option<usize>, target: &Target, keep_all: bool) {
    let depth = ep.depth().get();
    let Some(pointer) = target.pointer_bytes().get() else {
        // RFC-0100 D6
        ep.refuse(
            "storage_bytes",
            format!(
                "`[target] pointer_bytes` is not available ({}), and a receive region's \
                 per-slot length word is target-ABI-sized",
                target
                    .pointer_bytes()
                    .refusal()
                    .unwrap_or("nothing stated it")
            ),
        );
        return;
    };
    let Some(bound) = bound else {
        // issue 1393 — carry the bound's OWN refusal, so a reader holding the
        // row is not sent looking for why: on a model road with no registered
        // table that reason names the road, and on any road a type codegen
        // could not price names the type.
        let why = ep
            .wire_bound_bytes()
            .refusal()
            .unwrap_or("nothing stated it")
            .to_string();
        ep.refuse(
            "storage_bytes",
            format!(
                "the type's wire bound is not available ({why}), and a receive region is sized \
                 from it"
            ),
        );
        return;
    };
    let Some(depth) = depth else {
        ep.refuse(
            "storage_bytes",
            if keep_all {
                "`depth` is refused (history = keep_all), and a receive region is sized from it"
                    .to_string()
            } else {
                "no `depth` was declared for this endpoint, and a receive region is sized from \
                 it -- a default is wrong by up to 10x in either direction"
                    .to_string()
            },
        );
        return;
    };
    ep.set_storage_bytes(Some(buffered_region(depth as usize, bound, pointer)));
}

/// The three QoS vocabularies, mapped onto the descriptor's.
///
/// EXHAUSTIVE, and each returns `None` for `SystemDefault`, which is the whole
/// reason these are functions rather than a `_ =>` arm. `SystemDefault` means
/// **the caller did not state a policy — the backend picks**; folding it into
/// `KeepAll` would refuse an endpoint's depth over a policy nobody wrote, and
/// folding it into `KeepLast` would claim a statement that was never made.
/// `None` puts it where it belongs: `Fact::Absent`, nobody said.
///
/// issue 1437 — `Unknown` reaches `None` by the SAME rule and not by accident:
/// it is what a `*_get_actual_qos` read-back writes for a policy the backend
/// could not report, so it is an absence too. It cannot arrive here today (a
/// descriptor is built from an AUTHORED profile, and `validate_against`
/// refuses a read-back profile as a request), which is exactly why it is
/// written out rather than swept into a `_ =>`: if a path ever does deliver
/// one, it must land on "nobody said" and not on a depth somebody derived a
/// buffer from.
pub(crate) fn map_history(
    h: nros_orchestration_ir::qos_override::QoSHistoryPolicy,
) -> Option<History> {
    use nros_orchestration_ir::qos_override::QoSHistoryPolicy as H;
    match h {
        H::SystemDefault => None,
        H::KeepLast => Some(History::KeepLast),
        H::KeepAll => Some(History::KeepAll),
        H::Unknown => None,
    }
}

pub(crate) fn map_reliability(
    r: nros_orchestration_ir::qos_override::QoSReliabilityPolicy,
) -> Option<Reliability> {
    use nros_orchestration_ir::qos_override::QoSReliabilityPolicy as R;
    match r {
        R::SystemDefault => None,
        R::Reliable => Some(Reliability::Reliable),
        R::BestEffort => Some(Reliability::BestEffort),
        R::Unknown => None,
        // issue 1973 — resolved on the TARGET at creation, from the graph it
        // discovers then; nothing at build time can state the outcome, so it
        // is "nobody said" here by the same rule as the sentinel.
        R::BestAvailable => None,
    }
}

pub(crate) fn map_durability(
    v: nros_orchestration_ir::qos_override::QoSDurabilityPolicy,
) -> Option<Durability> {
    use nros_orchestration_ir::qos_override::QoSDurabilityPolicy as D;
    match v {
        D::SystemDefault => None,
        D::Volatile => Some(Durability::Volatile),
        D::TransientLocal => Some(Durability::TransientLocal),
        D::Unknown => None,
        // issue 1973 — see `map_reliability`.
        D::BestAvailable => None,
    }
}

/// `TripleBuffer::SLOT_COUNT` -- the slot count a `KEEP_LAST(<=1)` history uses.
const TRIPLE_BUFFER_SLOTS: usize = 3;

fn buffered_region(depth: usize, slot: usize, pointer_bytes: usize) -> usize {
    if depth <= 1 {
        TRIPLE_BUFFER_SLOTS * slot
    } else {
        (depth + 1) * slot + (depth + 1) * pointer_bytes
    }
}

/// phase-461 W3 -- every type whose bound sizes THIS endpoint's receive side.
///
/// A topic endpoint receives its own type. A service or action endpoint does
/// not: it receives a REQUEST, and those are separate generated types with
/// separate bounds. The server side is what every pool in this tree is sized
/// from -- an inbox slot, a request buffer -- so the request is what is named
/// here for all four kinds, a client included. A client's reply buffer is the
/// other half and has no pool of its own yet; when it gets one it takes
/// `service_reply_type` and the response envelopes beside it.
///
/// # phase-457 W1 (issue 1506) -- an action's set is THREE, and one of them is
/// somebody else's type
///
/// An action server's `send_goal`, `cancel_goal` and `get_result` queryables all
/// draw from one ring (`nros-rmw-zenoh`'s `ACTION_INBOX`, selected by the
/// `/_action/` infix), so the slot has to hold the largest of the three. Naming
/// only `SendGoal_Request` was an UNDER-size and not a corner case: measured on
/// `examples/linux/rust/action-server`, `CancelGoal_Request` is 44 bytes rx
/// against SendGoal's 36, because `GoalInfo` is bigger than a small goal
/// struct. `rosidl_codegen::action_received_types` names the three.
/// Issue 1808 -- the types a CLIENT row receives back: the other half of
/// [`received_types_of`]'s join. Empty for every kind that receives no reply.
fn replied_types_of(kind: EndpointKind, ty: &str) -> Vec<String> {
    match kind {
        EndpointKind::ServiceClient => vec![rosidl_codegen::service_reply_type(ty)],
        EndpointKind::ActionClient => rosidl_codegen::action_replied_types(ty).to_vec(),
        _ => Vec::new(),
    }
}

fn received_types_of(kind: EndpointKind, ty: &str) -> Vec<String> {
    match kind {
        EndpointKind::ServiceServer | EndpointKind::ServiceClient => {
            vec![rosidl_codegen::service_request_type(ty)]
        }
        EndpointKind::ActionServer | EndpointKind::ActionClient => {
            rosidl_codegen::action_received_types(ty).to_vec()
        }
        _ => vec![ty.to_string()],
    }
}

/// phase-457 W1 -- every type this endpoint's registration puts a DESCRIPTOR in
/// the image for, which is a wider set than [`received_types_of`].
///
/// `[types]`'s three maxima size the descriptor BUILDER's stack arrays
/// (`nros-rmw-cyclonedds`'s `MAX_FIELDS` / `MAX_KINDS` / `MAX_NESTED_DEPTH`),
/// and that builder runs once per REGISTERED type — not once per received one.
/// So the question here is "what schemas does this endpoint bring", and the
/// answer for an interface endpoint is never its interface name: `pkg/srv/Name`
/// and `pkg/action/Name` are not message types, codegen prices neither, and a
/// join on them refused both maxima on every service and action image while
/// telling the reader to run `nros sync` — a remedy that could not work,
/// because no amount of codegen produces a shape for a type codegen does not
/// emit.
///
/// A service brings its request AND its reply. An action brings its eight own
/// members plus the `action_msgs` protocol types `RosAction::register_protocol_types`
/// registers for it: `CancelGoal`'s two halves and the `GoalStatusArray` its
/// transient-local `~/_action/status` publisher carries (issue 1378). Omitting
/// those three would be the same under-size one level up — measured, they are
/// the DEEPEST schemas an action image holds (`CancelGoal_Response` kinds 11,
/// `GoalStatusArray` nested_depth 6, against 7 and 3 for the envelopes).
fn registered_types_of(kind: EndpointKind, ty: &str) -> Vec<String> {
    match kind {
        EndpointKind::ServiceServer | EndpointKind::ServiceClient => {
            rosidl_codegen::service_member_types(ty).to_vec()
        }
        EndpointKind::ActionServer | EndpointKind::ActionClient => {
            let mut v = rosidl_codegen::action_member_types(ty).to_vec();
            v.extend(rosidl_codegen::service_member_types(
                rosidl_codegen::ACTION_CANCEL_SERVICE,
            ));
            v.push(rosidl_codegen::ACTION_STATUS_TYPE.to_string());
            v
        }
        _ => vec![ty.to_string()],
    }
}

fn lookup_bound<'a>(bounds: &'a [(String, BoundState)], ty: &str) -> Option<&'a BoundState> {
    bounds.iter().find(|(n, _)| n == ty).map(|(_, b)| b)
}

/// Which of issue 1319's paths this endpoint's registration takes — three since
/// phase-456 W8, and none of them named for a caller.
///
/// # Two halves, and only one of them is an image fact
///
/// | half | who answers it |
/// | --- | --- |
/// | does the linked backend dispatch a sample IN PLACE? | the image — its `rmw` name |
/// | does the backend carry type descriptors? | the image — the same name |
/// | can THIS registration use an in-place dispatch? | the CALL SITE |
/// | did this site state the type's bound? | the call site, with the entry's LANGUAGE as evidence |
///
/// **phase-457 W3 made the third row a per-ENDPOINT fact, and it was the one
/// that was wrong.** Until this wave the in-place row was credited to every
/// endpoint of an image whose backend dispatches in place — the third question
/// was never asked. Measured against the executor, that is wrong for nine of its
/// eleven registration entry points: a Rust GENERIC subscription, a
/// `.message_info()` one, a `.safety()` one, a borrowed view, and four of the
/// five C/C++ entries all buffer. The over-statement was free while the row was
/// priced at the type's bound (issue 1319's fix); pricing it at what it actually
/// claims — nothing — makes it an UNDER-size, which is what issue 1340 was
/// waiting on.
///
/// So the third row is [`EntityDecl::in_place_capable`], OBSERVED by the probe
/// at `Executor::open_subscription`, and `None` REFUSES. It is never inferred
/// from the language: that inference is what this wave removes.
///
/// # What the language still buys, and where it runs out
///
/// The two BUFFERED rows are unchanged — the language remains evidence for
/// whether the site stated a bound, per phase-456 W7/W8. So a model-only
/// producer, which has no single entry language, can now state the in-place row
/// (it needs only the backend and the observation) and still refuses the other
/// two. That asymmetry is why the horizon is consulted HERE rather than
/// short-circuiting the whole field one layer up.
///
/// # The kinds this gate applies to
///
/// Every kind that RECEIVES, which is every kind but a publisher. Only a
/// subscription is PRICED from the row today (`Endpoint::claimed_slot_bytes` is
/// `Absent` for the rest), so gating subscriptions alone would cost nothing
/// measurable — and would be a reach narrower than the rule, which is the shape
/// issue 0196 keeps finding. A service server's request buffer is the same
/// question one kind over and has NO observation site, so those rows refuse too;
/// that is issue 1522's second half, and it is better said out loud than left as
/// a stated value nobody checked. A publisher serializes into a per-call
/// transmit buffer and claims no receive slot at all, so it has no registration
/// path to get wrong.
fn registration_path(
    kind: EndpointKind,
    inputs: &DescriptorInputs<'_>,
    observed_in_place_capable: Option<bool>,
    observed_buffered_row: Option<crate::entity_inventory::ObservedBufferedRow>,
    observation_refusal: Option<&str>,
) -> Result<RegistrationPath, String> {
    let Some(dispatch) = inputs.backend_dispatch else {
        return Err(registration_path_refusal(inputs));
    };
    // phase-454 W5 -- in-place wins over every other question, because the
    // capability test happens BEFORE any slot size is computed and returns
    // through an entry that carries no receive region.
    //
    // phase-457 W3 -- and it is now asked of the ENDPOINT. `Some(false)` falls
    // through to the buffered rows below, which is the whole point: a
    // registration that cannot dispatch in place on an in-place backend takes an
    // ordinary buffered region, and on a schemaless backend that is the
    // `unbounded` row at `RX_BUF` -- 1,848 bytes per subscription MORE than the
    // in-place row is priced at.
    if dispatch == BackendDispatch::InPlace {
        if kind == EndpointKind::Publisher {
            // The ONE kind with nothing to get wrong: a publisher serializes
            // into a per-call transmit buffer and claims no receive slot of any
            // shape, which is why `claimed_slot_bytes` is `Absent` for it. The
            // composed answer stands, so a publisher row reads the same on both
            // roads as it did before this wave.
            return Ok(RegistrationPath::InPlace);
        }
        match observed_in_place_capable {
            Some(true) => return Ok(RegistrationPath::InPlace),
            Some(false) => {}
            // Nobody observed it. A producer with a HORIZON says so in its own
            // words -- it already names the road and what that road reads, which
            // is the more useful diagnosis than "nothing observed it" for a
            // reader holding the file. Only the full probe road, which HAS an
            // observation channel and did not get an answer down it, falls to
            // the fact-specific reason.
            None => {
                return Err(match &inputs.horizon {
                    Some(h) => h.registration_path_because(observation_refusal),
                    None => unobserved_registration_refusal(inputs),
                });
            }
        }
    }
    let Some(schema) = inputs.backend_schema else {
        return Err(registration_path_refusal(inputs));
    };
    // issue 1393 — a descriptor-carrying backend answers WITHOUT the language.
    // Both language arms of the table below give `TypedBound` there (a C/C++
    // site supplies `rx_size_bound<M>`; a Rust one reaches the bound through
    // `MessageForRmw`'s descriptor), so asking for the language first refused a
    // fact every possible answer agreed on. That was the model road's whole
    // refusal for a Cyclone image: several packages, no ONE entry language, and
    // no language needed.
    // Issue 2348 -- an OBSERVATION outranks the backend: it is what this
    // registration claimed. It used to be read only after a descriptor-carrying
    // backend had already answered `TypedBound`, so a Rust declaration's
    // `unbounded` row (the type-erased registrar claims `RX_BUF` on every
    // backend) was overruled and its arena priced at the type's bound.
    use crate::entity_inventory::ObservedBufferedRow;
    match observed_buffered_row {
        Some(ObservedBufferedRow::TypedBound) => return Ok(RegistrationPath::TypedBound),
        Some(ObservedBufferedRow::Unbounded) => return Ok(RegistrationPath::Unbounded),
        None => {}
    }
    if schema == BackendSchema::Descriptors {
        return Ok(RegistrationPath::TypedBound);
    }
    // Issue 1648 -- a schemaless backend, and the BUFFERED row is now an
    // OBSERVATION: the probe records, at `Executor::open_subscription`, whether
    // the slot this registration claims is a bound the call site stated or the
    // closure buffer (`RX_BUF`). Read off the request, so it answers on every
    // road the probe reached -- the model road included, which has no single
    // entry language -- and it is right where the language was a proxy: a
    // hint-less C/C++ registration claims `RX_BUF` exactly like a Rust generic
    // one (issue 1319), and the language called it `TypedBound`.
    let Some(language) = inputs.language else {
        // Nobody observed it and no single entry language exists (the model
        // road). Refused: guessing a row is what issue 1648 removed.
        return Err(match &inputs.horizon {
            Some(h) => h.registration_path_because(observation_refusal),
            None => unobserved_buffered_refusal(inputs),
        });
    };
    // UNOBSERVED, with a language. Only the inference that cannot under-size
    // survives: a Rust registration on a schemaless backend is credited with
    // the LARGER row (`RX_BUF`), which is what a Rust typed one claims anyway
    // (a Rust probe declares without registering, issue 1522, so these rows
    // are unobserved by construction). The C/C++ inference -- "it supplies a
    // typed hint" -- is the one issue 1648 measured false (two hint-less C++
    // registrations read `unbounded`), and crediting a site with the smaller
    // row it may not claim is an UNDER-size, so it refuses.
    if language == EntryLanguage::CFamily {
        return Err(unobserved_buffered_refusal(inputs));
    }
    // Rust, unobserved, on a schemaless backend where this registration does
    // NOT dispatch in place (the `Descriptors` schema returned above): no
    // schema, so no bound exists to state at the type-erased site, and the
    // registration takes `RX_BUF`.
    debug_assert_eq!(language, EntryLanguage::Rust);
    debug_assert_eq!(schema, BackendSchema::Schemaless);
    Ok(RegistrationPath::Unbounded)
}

/// Issue 1648 — the refusal when nothing observed which BUFFERED row this
/// registration claimed and no inference that cannot under-size is left.
fn unobserved_buffered_refusal(inputs: &DescriptorInputs<'_>) -> String {
    let rmw = inputs.rmw.as_deref().unwrap_or("this image's backend");
    format!(
        // issues 1319, 1648.
        "backend `{rmw}` carries no type schema, so this registration's receive slot is either a \
         bound its call site stated or the closure buffer `RX_BUF` -- and nothing OBSERVED which. \
         The metadata probe records it at `Executor::open_subscription` (sidecar `buffered`, \
         schema v4); a language is not evidence for it, because a C/C++ registration with no \
         type hint claims `RX_BUF` exactly like a Rust generic one. Refused rather \
         than credited with the smaller row"
    )
}

/// phase-457 W3 — the refusal when the backend dispatches in place and NOTHING
/// OBSERVED this endpoint's registration.
///
/// Separate prose from [`registration_path_refusal`] because the missing input is
/// a different kind of thing: the halves that one reports are facts about the
/// IMAGE that some road can supply, while this one is a fact about the SOURCE
/// that only a probe which actually registers can report. Telling a reader "the
/// backend is unknown" when the backend is perfectly well known would aim them
/// at the wrong artifact.
fn unobserved_registration_refusal(inputs: &DescriptorInputs<'_>) -> String {
    let rmw = inputs.rmw.as_deref().unwrap_or("this image's backend");
    format!(
        "backend `{rmw}` dispatches a received sample IN PLACE, but nothing observed whether THIS \
         endpoint's registration can use that -- nine of the executor's eleven subscription entry \
         points cannot, and which one an endpoint calls is a property of the source that no \
         declaration carries. The fact is reported by the metadata probe at \
         `Executor::open_subscription`; a road whose probe DECLARES without registering leaves it \
         unobserved. Refused rather than assumed, because an endpoint credited with in-place \
         dispatch is priced at NO receive region at all"
    )
}

fn registration_path_refusal(inputs: &DescriptorInputs<'_>) -> String {
    let mut missing: Vec<String> = Vec::new();
    if inputs.language.is_none() {
        missing.push("the entry's language".into());
    }
    if inputs.backend_schema.is_none() {
        missing.push(match &inputs.rmw {
            Some(r) => format!("whether backend `{r}` carries type descriptors"),
            None => "which backend this image links".into(),
        });
    }
    if inputs.backend_dispatch.is_none() && inputs.backend_schema.is_some() {
        missing.push(match &inputs.rmw {
            Some(r) => format!("whether backend `{r}` dispatches in place"),
            None => "how this image's backend dispatches".into(),
        });
    }
    format!(
        // issue 1319.
        "cannot tell which registration path this endpoint takes -- {} unknown. A Rust typed \
         registration on a schemaless backend claims the closure buffer rather than the type's \
         bound, so the path is refused rather than assumed",
        missing.join(" and ")
    )
}

/// `[image]` — the three counts no endpoint row carries (phase-454 W6.e).
///
/// Every number here is one the entity inventory ALREADY derived; nothing is
/// re-computed, which is the same rule the rest of this module holds to. Two of
/// them are simply thrown away today: `DerivedEntityKnobs::max_nodes` reaches the
/// executor's node table and never the cffi shim's, and no producer of any kind
/// states how many backends an image links.
///
/// UNFLOORED, D7. `max_subscribers` is zero for a pub-only image and that is the
/// answer — 1 KiB a slot in the cffi pool (issue 1033's measurement, one backend
/// over). Whether zero is a legal SIZE is decided at each pool that names a knob.
fn image_facts(inputs: &DescriptorInputs<'_>) -> nros_sizing_descriptor::Image {
    use crate::entity_inventory::Derivation;

    let mut img = nros_sizing_descriptor::Image::default();

    // The backend half is independent of the inventory: it comes from what the
    // image DECLARES it links, not from what it declares it publishes.
    match inputs.rmw.as_deref() {
        // A leaf names exactly ONE backend (`LeafSystem::rmw` is a single
        // value), and `nros build` generates exactly one `register()` call for
        // it. A bridge binds several -- and a bridge leaf carries no
        // `system.toml`, so no descriptor is written for one and this arm is
        // never the answer for a multi-backend image.
        // Issue 2076 -- plus each OTHER backend a `[[bridge]]` of this image
        // binds: the image links it, and a count of 1 caps the executor's
        // extra sessions at zero, which `Executor::open_multi` reports as
        // `NodeTableFull` before the bridge opens.
        Some(rmw) => {
            let bridged = inputs
                .inventory
                .map(|inv| {
                    inv.bridge_backends()
                        .into_iter()
                        .filter(|b| b != rmw)
                        .count()
                })
                .unwrap_or(0);
            img = nros_sizing_descriptor::Image::new(None, Some(1 + bridged), None);
        }
        None => {
            img.refuse(
                "backend_count",
                "the image names no rmw, so what it links is not known here -- a short backend \
                 registry is a registration FAILURE, so it is refused rather than guessed",
            );
        }
    }

    match inputs.inventory.map(EntityInventory::derive) {
        Some(Derivation::Derived(k)) => {
            img.set_node_count(Some(k.max_nodes))
                .set_subscriber_count(Some(k.max_subscribers));
            // Issue 1655 — the image-wide counts the `NROS_DECLARED_*` carriers
            // deliver, stated from the SAME `derive` (RFC-0100 Amendment 1's
            // `[image]` rule: a field is a `DerivedEntityKnobs` fact, never a
            // reduction a consumer would redo over rows). On a shared runtime
            // the inventory is D12's fold, so no per-field reduction exists.
            //
            // NOT on the standalone-leaf DECLARATION road. No `NROS_DECLARED_*`
            // carrier ever delivered these there (`nros ws entity-facts --leaf`
            // carries the queryable inputs only), so the builtins sized those
            // images, and a declaration that was checked against its runtime
            // for its QUERYABLES alone (issue 1378) would SHRINK every table
            // it does not mention. The rule this issue made: `[image]` takes
            // over a fact a carrier already DELIVERS; it never introduces one.
            if inputs
                .horizon
                .as_ref()
                .is_some_and(ModelHorizon::is_leaf_declaration)
            {
                for field in IMAGE_KNOB_FIELDS {
                    img.refuse(
                        field,
                        "a standalone leaf's declaration never sized this on its road (no \
                         carrier reaches it, so the builtin does), and stating it here would \
                         shrink a table from a declaration checked only for its queryables \
                         -- `[image]` takes over a delivered fact, never introduces one",
                    );
                }
            } else {
                img.set_callback_slots(Some(k.max_cbs))
                    .set_action_client_slots(Some(k.heavy_slots))
                    .set_publisher_count(Some(k.max_publishers))
                    .set_sched_context_count(Some(k.max_sc))
                    .set_cell_entities(Some(k.max_cell_entities))
                    // Issue 1713 -- the application half of the zenoh
                    // liveliness pool; `nros-zpico-build` adds the node and
                    // runtime terms from the `NROS_DECLARED_*` facts. Beside
                    // `publisher_count` and refused with it on the leaf
                    // declaration road: no carrier ever delivered it there.
                    .set_entity_liveliness_tokens(Some(k.entity_liveliness_tokens));
                // phase-462 W6b -- the zenoh read-task budget, from the
                // contract's declared subscriber arrival curve. Refused (never a
                // guessed number) when none declares one; every consumer reads
                // that as "no budget", the unbounded task.
                match k.rx_task_budget {
                    Some(b) => {
                        img.set_rx_task_budget(b.frames, b.rest_us);
                    }
                    None => {
                        let why = "no subscriber in this image's contract declares `arrival_curve` \
                                   (or no model was seen), so no read-task budget is derived \
                                   and the zenoh read task stays unbounded";
                        img.refuse("rx_task_budget_frames", why)
                            .refuse("rx_task_budget_rest_us", why);
                    }
                }
                match (k.max_monitors, k.max_age_monitors) {
                    (Some(m), Some(a)) => {
                        img.set_monitor_rows(Some(m)).set_age_monitor_rows(Some(a));
                    }
                    _ => {
                        let why = "the contract-monitor rows are counted from a contract model, \
                                   and this inventory has none whose monitor tables could be \
                                   counted (no model, or a contracted endpoint no topic owns)";
                        img.refuse("monitor_rows", why)
                            .refuse("age_monitor_rows", why);
                    }
                }
                // Issue 3025 -- the per-class instance store, from how many
                // nodes of each package the launch tree starts. Refused (never
                // a guessed count) without a model: the builtin then stands.
                match k.max_class_instances() {
                    Some(n) => {
                        img.set_class_instances(Some(n));
                    }
                    None => {
                        img.refuse(
                            "class_instances",
                            "the component instance count is counted from the launch tree, \
                             and this inventory saw no model, so the per-class store keeps \
                             its builtin",
                        );
                    }
                }
            }
            // Issue 1655 — the application's service-server queryables, on
            // EVERY road `derive` answers, the leaf declaration's included:
            // unlike the counts above, a carrier delivered this one there
            // (`nros ws entity-facts --leaf` -> NROS_DECLARED_SERVICE_SERVERS,
            // issue 1378), so stating it took a fact over rather than
            // introducing one -- and issue 1649 then retired that carrier.
            img.set_service_server_queryables(Some(k.local_query_servers));
            // Issue 1577 — the per-kind counts the executor arena's model sums,
            // from the SAME `per_kind` the cmake road emits as
            // `NROS_ENTITY_COUNT_*`. `derive` seeds every kind at zero, so a
            // missing tag is a kind this derivation does not know — refused,
            // never stated as a zero it did not count.
            // GitHub #7437 -- the clients among those that hold a request
            // buffer; refused with the inventory's reason when a row cannot say.
            match &k.async_service_clients {
                nros_sizing_descriptor::Fact::Stated(n) => {
                    img.set_async_service_client_entities(Some(*n));
                }
                nros_sizing_descriptor::Fact::Refused(why) => {
                    img.refuse("async_service_client_entities", why.clone());
                }
                nros_sizing_descriptor::Fact::Absent => {}
            }
            for (field, kind) in ENTITY_COUNT_FIELDS {
                match crate::entity_inventory::arena_priced_count(&k.per_kind, kind) {
                    Some(n) => set_entity_count(&mut img, field, n),
                    None => {
                        img.refuse(
                            field,
                            format!(
                                "the entity inventory's per-kind table has no `{}` row",
                                kind.tag()
                            ),
                        );
                    }
                }
            }
        }
        Some(Derivation::Refused { reason }) => refuse_inventory_counts(&mut img, &reason),
        None => refuse_inventory_counts(
            &mut img,
            "the entity inventory did not compose for this entry, so the image's node, \
             subscriber and entity counts are not known -- absence is not zero",
        ),
    }
    // phase-486 W9 -- the ~~`NROS_DECLARED_NODES`~~ carrier's home. A MODEL fact,
    // not an inventory one, so it is stated beside a derivation or a refusal
    // alike, and on an image with no wiring (`compose_unwired`): the count the
    // parameter services multiply by is `structure.nodes`, whatever the
    // contract says. No bringup read (`infra` is `None`) leaves it ABSENT,
    // which every consumer reads as one node -- what an absent carrier was.
    // So does an EMPTY system: the carrier said `0` there and every consumer
    // floors the count at one (`infra::declared_nodes`), so `0` and absent are
    // one answer, and absent keeps an empty model at no file.
    img.set_model_nodes(inputs.infra.map(|i| i.model_nodes).filter(|&n| n > 0));
    // Issue 2553 -- the managed-node count the lifecycle family is priced
    // over, per machine. Zero is absent: every consumer then prices one
    // machine when the family is on, the pre-2553 answer.
    img.set_lifecycle_nodes(inputs.infra.map(|i| i.managed_nodes).filter(|&n| n > 0));
    // Issue 2812 -- the nodes serving the parameter services, from the same
    // `InfraServices::param_nodes` the queryable pool multiplies by (the
    // derivation's own count when there is one, else the model's nodes). A
    // port whose heap was measured on one node adds a term per further node.
    // Zero is absent: no per-node term.
    let param_nodes = match inputs.inventory.map(EntityInventory::derive) {
        Some(Derivation::Derived(k)) => Some(k.param_service_nodes),
        _ => inputs.infra.map(|i| i.param_nodes(0)),
    };
    img.set_param_service_nodes(param_nodes.filter(|&n| n > 0));
    // phase-486 -- the families travel with it, as their two carriers did.
    img.set_infra_families(inputs.infra_families);
    img
}

/// Every `[image]` count an entity inventory states, refused by `why`: the
/// node and subscriber counts, the service-server queryables, the per-kind
/// entity counts and [`IMAGE_KNOB_FIELDS`]. One list, so a derivation that
/// refuses, an inventory that did not compose and a census not taken (issue
/// 2806) refuse the same fields.
pub(crate) fn refuse_inventory_counts(img: &mut nros_sizing_descriptor::Image, why: &str) {
    img.refuse("node_count", why)
        .refuse("subscriber_count", why)
        .refuse("service_server_queryables", why);
    for field in ENTITY_COUNT_FIELDS
        .iter()
        .map(|(f, _)| *f)
        .chain(["async_service_client_entities"])
        .chain(IMAGE_KNOB_FIELDS)
    {
        img.refuse(field, why);
    }
}

/// Issue 1655 — the `[image]` fields stated from `DerivedEntityKnobs`, refused
/// together with the derivation.
const IMAGE_KNOB_FIELDS: [&str; 11] = [
    "callback_slots",
    "action_client_slots",
    "publisher_count",
    "sched_context_count",
    "monitor_rows",
    "age_monitor_rows",
    "rx_task_budget_frames",
    "rx_task_budget_rest_us",
    "cell_entities",
    "class_instances",
    "entity_liveliness_tokens",
];

/// `[image] *_entities` ↔ the entity kind each counts — issue 1577. The seven
/// kinds `nros-node`'s arena model sums (issue 0810 added service clients and
/// guard conditions, which do claim arena); a publisher costs it nothing.
const ENTITY_COUNT_FIELDS: [(&str, EntityKind); 7] = [
    ("subscription_entities", EntityKind::Subscription),
    ("timer_entities", EntityKind::Timer),
    ("service_server_entities", EntityKind::ServiceServer),
    ("action_client_entities", EntityKind::ActionClient),
    ("action_server_entities", EntityKind::ActionServer),
    // Issue 0810 — both claim an arena entry; the model that summed five kinds
    // priced these two at zero.
    ("service_client_entities", EntityKind::ServiceClient),
    ("guard_condition_entities", EntityKind::GuardCondition),
];

fn set_entity_count(img: &mut nros_sizing_descriptor::Image, field: &str, n: usize) {
    let v = Some(n);
    match field {
        "subscription_entities" => img.set_subscription_entities(v),
        "timer_entities" => img.set_timer_entities(v),
        "service_server_entities" => img.set_service_server_entities(v),
        "action_client_entities" => img.set_action_client_entities(v),
        "action_server_entities" => img.set_action_server_entities(v),
        "service_client_entities" => img.set_service_client_entities(v),
        "guard_condition_entities" => img.set_guard_condition_entities(v),
        _ => unreachable!("not an entity-count field: {field}"),
    };
}

/// `[params]` — the parameter store, from the contract (issue 1408, RFC-0100 D4).
///
/// The three-state [`ParamDeclarations`] maps onto the section exactly:
///
/// | declaration | `[params]` |
/// | --- | --- |
/// | `Absent` | EMPTY — every field [`nros_sizing_descriptor::Fact::Absent`], "nobody said" |
/// | `Refused` | every field REFUSED, carrying the derivation's own prose |
/// | `Declared` | every field STATED |
///
/// `Absent` writes nothing rather than refusing, and that is the difference the
/// whole schema turns on: an image whose contract says nothing about parameters
/// has not been looked at and failed, it has not been asked. A refusal there
/// would put a reason in front of every reader of every descriptor in the tree
/// in order to say that a feature nobody used was not used — and, worse, would
/// make a fully-derived descriptor carry a refused field.
///
/// **The refusal prose is the derivation's, not this function's.**
/// [`ParamDeclarations::Refused`] already names the silent nodes and says what
/// declaring would buy; restating it here would be a second author for one
/// diagnosis. Where a field is refused only BECAUSE another is — the three
/// capacity needs and the service shape follow from the declarations that
/// `Refused` withheld — the reason says so first, the way
/// [`set_storage_bytes`] does when `depth` is refused.
fn param_facts(inputs: &DescriptorInputs<'_>) -> Params {
    let mut p = declaration_facts(inputs);
    compose_store(&mut p, inputs.params, inputs.infra);
    if let Some(inv) = inputs.inventory {
        compose_description_len(&mut p, inv.param_prose());
    }
    p
}

/// Issue 2650 -- the smallest `NROS_PARAMS_MAX_DESCRIPTION_BYTES` a watched image
/// is given, when its code sets no description at all. Never 0 (the ruling):
/// a description that reaches the store by a route the probe could not watch
/// still keeps its first bytes, and the store logs the truncation.
pub const PARAM_DESCRIPTION_LEN_FLOOR: usize = 16;

/// Issue 2650 -- the most a description can usefully hold: an
/// `rcl_interfaces/msg/ParameterDescriptor` string is 256 bytes on the wire,
/// and nros-node refuses a larger knob at compile time.
pub const PARAM_DESCRIPTION_LEN_CAP: usize = 256;

/// Issue 2650 -- `[params] max_param_description_len`, from what the probe
/// watched (see [`ParamProse`]).
///
/// Stated only when every launched node's code ran under a probe that watched
/// its descriptions: then it is the longest one, floored at
/// [`PARAM_DESCRIPTION_LEN_FLOOR`] and capped at [`PARAM_DESCRIPTION_LEN_CAP`].
/// A watch that was consulted and could not answer for every node refuses with
/// the reason; an image the probe was never asked about leaves the field
/// absent. Either way the consumer keeps its default (256), because a
/// description the watch missed must never be sized short.
fn compose_description_len(p: &mut Params, prose: &ParamProse) {
    match prose {
        ParamProse::Watched {
            description_max_len,
        } => {
            let len = (*description_max_len)
                .clamp(PARAM_DESCRIPTION_LEN_FLOOR, PARAM_DESCRIPTION_LEN_CAP);
            p.set_max_param_description_len(Some(len));
        }
        ParamProse::Unknown(reason) => {
            p.refuse(
                "max_param_description_len",
                format!(
                    "the longest parameter description is not known, so the store keeps its \
                     default room: {reason}"
                ),
            );
        }
        // ABSENT, not refused: an image the probe was never asked about has
        // not been looked at and failed, and a refusal there would put a
        // reason in every descriptor in the tree (see
        // `an_absent_contract_leaves_the_section_empty_and_the_file_unchanged`).
        // The consumer keeps its default either way.
        ParamProse::NotConsulted => {}
    }
}

/// Issue 1706 -- `[params] store`: does this image BUILD a parameter store?
///
/// Three declarations imply one, in [`ParamStore::ALL`] order, and the first
/// that holds is the one named:
///
/// | source | read from |
/// | --- | --- |
/// | `declared` | the contract's `params:` declares at least one parameter |
/// | `param_services` | the bringup's capability axis ([`InfraServices::param_services`]) |
/// | `launch_seed` | a launch `<param>` ([`InfraServices::launch_seeds_params`]) |
///
/// When none holds the answer is `none` -- a statement -- provided the
/// producer read something that COULD have said yes. A road that read no
/// bringup and no contract leaves the field ABSENT, and a contract whose
/// declarations are refused (some nodes declare, others do not) refuses it
/// too unless the axis or a seed answers on its own: a partial declaration
/// does say parameters exist, but the count it would size from is the one D6
/// forbids reading, and the consumer's runtime path (the heap, with the named
/// refusal) is the honest fallback.
///
/// A shared runtime (RFC-0100 D12) needs no rule of its own: its inventory's
/// families are the UNION over images (`InfraServices::union`) and its
/// declarations the union over images, so the store is the per-knob max --
/// built when any image builds one.
fn compose_store(p: &mut Params, decl: Option<&ParamDeclarations>, infra: Option<InfraServices>) {
    let declared = match decl {
        Some(ParamDeclarations::Declared { params, .. }) => Some(!params.is_empty()),
        Some(ParamDeclarations::Refused { .. }) => None,
        Some(ParamDeclarations::Absent) | None => Some(false),
    };
    let axis = infra.is_some_and(|i| i.param_services);
    let store_axis = infra.is_some_and(|i| i.param_store);
    let seed = infra.is_some_and(|i| i.launch_seeds_params);
    let store = if declared == Some(true) {
        ParamStore::Declared
    } else if axis {
        ParamStore::ParamServices
    } else if store_axis {
        ParamStore::Params
    } else if seed {
        ParamStore::LaunchSeed
    } else if let Some(ParamDeclarations::Refused { reason }) = decl {
        p.refuse(
            "store",
            format!(
                "the contract's parameter declarations are refused and neither the \
                 `param_services` axis nor a launch `<param>` implies a store on its own, so \
                 whether this image builds one is not known; it falls back to the heap and its \
                 named refusal. The refusal: {reason}"
            ),
        );
        return;
    } else if infra.is_none() && !matches!(decl, Some(ParamDeclarations::Declared { .. })) {
        // Nothing read that could have said yes: ABSENT, not `none`.
        return;
    } else {
        ParamStore::None
    };
    p.set_store(Some(store));
}

/// The `[params]` fields the contract's DECLARATIONS answer.
fn declaration_facts(inputs: &DescriptorInputs<'_>) -> Params {
    let mut p = Params::default();
    let Some(decl) = inputs.params else {
        return p;
    };
    match decl {
        // Nobody said. `Fact::Absent` on every accessor, which is what an
        // untouched `Params` already answers.
        ParamDeclarations::Absent => {}
        ParamDeclarations::Refused { reason } => {
            // The two counts the refusal gates DIRECTLY: they are sums and
            // maxima over the declarations, and `Refused` is precisely the
            // statement that the declaration set is a subset of the image.
            p.refuse("declared", reason.clone());
            p.refuse("max_parameters", reason.clone());
            p.refuse("max_param_name_len", reason.clone());
            // And the four that are refused only BECAUSE those are. A reader
            // who finds `needs_max_array_len` refused must not go looking for
            // a second, independent reason.
            let consequent = |what: &str| {
                format!(
                    "the contract's parameter declarations are refused, and {what} is derived \
                     from them. The refusal: {reason}"
                )
            };
            p.refuse(
                "needs_max_string_value_len",
                consequent("whether any declared parameter is a `string` or a `string_array`"),
            );
            p.refuse(
                "needs_max_array_len",
                consequent(
                    "whether any declared parameter is a `bool_array`, `integer_array` or \
                     `double_array`",
                ),
            );
            p.refuse(
                "needs_max_string_array_len",
                consequent("whether any declared parameter is a `string_array`"),
            );
            p.refuse(
                "needs_max_byte_array_len",
                consequent("whether any declared parameter is a `byte_array`"),
            );
            p.refuse(
                "service_shape",
                consequent("each node's parameter-service shape"),
            );
        }
        ParamDeclarations::Declared { .. } => {
            // Both of these are `Some` for a `Declared`, by their own
            // contracts. `expect` rather than a silent skip: a `None` here
            // would be this module quietly publishing an empty `[params]` for
            // an image that declared, which is the under-report D6 forbids.
            let z = decl
                .sizing()
                .expect("a `Declared` contract sizes its store");
            let shapes = decl
                .service_shapes()
                .expect("a `Declared` contract shapes its parameter services");
            p.set_declared(Some(z.declared))
                .set_max_parameters(Some(z.max_parameters))
                .set_max_param_name_len(Some(z.max_param_name_len))
                .set_needs_max_string_value_len(Some(capacity_need(&z.string_value_len)))
                .set_needs_max_array_len(Some(capacity_need(&z.array_len)))
                .set_needs_max_string_array_len(Some(capacity_need(&z.string_array_len)))
                .set_needs_max_byte_array_len(Some(capacity_need(&z.byte_array_len)))
                // The TOKEN, not a re-spelling. `nros-node/build.rs` parses
                // exactly this grammar and `ParamServiceShape::token` is its
                // one author; see `Params::service_shape`'s own doc for why
                // the descriptor carries the string rather than nine numbers.
                .set_service_shape(Some(ParamServiceShape::token(&shapes)));
        }
    }
    p
}

/// [`ParamCapacity`] (the producer's) onto [`CapacityNeed`] (the schema's).
///
/// Two vocabularies for one fact, and they stay two because the crates are on
/// opposite sides of the file: `ParamCapacity` carries a whole
/// [`crate::entity_inventory::DeclaredParam`] (node, name AND type), and the
/// descriptor carries only the two names — the type is the derivation's input,
/// not a fact a consumer of the file needs. `Unused` maps to `Unused`, which is
/// a STATEMENT on both sides and never an absence.
fn capacity_need(c: &ParamCapacity) -> CapacityNeed {
    match c {
        ParamCapacity::Unused => CapacityNeed::Unused,
        ParamCapacity::NeededBy(p) => CapacityNeed::NeededBy {
            node: p.node.clone(),
            name: p.name.clone(),
        },
    }
}

/// `[types]` — Cyclone's whole appetite (RFC-0100 D5).
///
/// phase-454 W6.c filled the three sub-fields W4 left REFUSED. They are the
/// MAXIMUM over the image's distinct types of a per-type shape codegen derives
/// from the same schema walk it prices the bound with
/// (`schema_value::schema_shape_for`), carried through
/// `nros_message_bounds.json`. Per field independently: the widest type and the
/// deepest type need not be the same type.
///
/// A type in the endpoint set whose shape is missing REFUSES all three — it does
/// not drop out of the maximum. A maximum over a subset is a smaller number that
/// reads exactly like the right one, which is the shape of every silent
/// under-size this campaign exists to remove (RFC-0100 D6).
fn type_facts(inputs: &DescriptorInputs<'_>, endpoints: &[Endpoint]) -> Types {
    let mut t = Types::default();
    let Some(_) = inputs.inventory else {
        let why = "the entity inventory did not compose, so the image's type set is not known";
        t.refuse("distinct_count", why);
        t.refuse("max_fields", why);
        t.refuse("max_kinds", why);
        t.refuse("max_nested_depth", why);
        closure_wire_bound(&mut t, inputs);
        return t;
    };

    // `distinct_count` counts the DECLARED interfaces, one per distinct
    // `[[endpoint]] type`, and deliberately not the registered message types
    // `schemas` walks below. The registered COUNT has its own producer —
    // `nros_orchestration_ir::type_descriptor_sizing`, which resolves
    // `NROS_CYCLONEDDS_MAX_TYPES` from the SystemModel (a srv is 2, an action
    // 8 + 3) — and a second answer to that question here is what the
    // single-writer rule beside `cyclonedds_env` exists to refuse.
    let mut names: Vec<&str> = endpoints.iter().map(|e| e.type_name.as_str()).collect();
    names.sort_unstable();
    names.dedup();

    // UNFLOORED -- D7. An image with no endpoints declares zero distinct
    // types, and zero is the answer rather than a number to round up.
    let distinct_count = names.len();

    // phase-457 W1 -- the SHAPE is joined on the types the image REGISTERS, not
    // on the interfaces it declares. See `registered_types_of`: an interface
    // name has no schema and never will, so before this the maxima were refused
    // on every service and action image.
    let mut schemas: Vec<String> = endpoints
        .iter()
        .flat_map(|e| registered_types_of(e.kind, &e.type_name))
        .collect();
    // #5410 -- and the types the EXECUTOR registers for the image's own node
    // interfaces. No `[[endpoint]]` row names them, so a maximum over the rows
    // alone stated `max_fields = 1` for a listener of `std_msgs/String`, and
    // every `rcl_interfaces` descriptor then failed to build on Cyclone: no
    // parameter services, no `/rosout`, no `/parameter_events`.
    schemas.extend(infra_registered_types(inputs.infra_families));
    schemas.sort_unstable();
    schemas.dedup();

    let mut shape = rosidl_codegen::schema_value::SchemaShape::default();
    let mut unshaped: Vec<&str> = Vec::new();
    for ty in &schemas {
        match inputs
            .schema_shapes
            .iter()
            .find(|(n, _)| n == ty)
            .and_then(|(_, s)| *s)
        {
            Some(s) => shape = shape.max(s),
            None => unshaped.push(ty.as_str()),
        }
    }

    if unshaped.is_empty() {
        t = Types::new(
            Some(distinct_count),
            Some(shape.fields),
            Some(shape.kinds),
            Some(shape.nested_depth),
        );
    } else {
        t = Types::new(Some(distinct_count), None, None, None);
        // Name the types, not the count: the remedy differs per type (an
        // unreachable nested package, or a `generated/` tree older than the
        // field), and a bare "3 types" sends the reader looking for which.
        let why = match &inputs.bounds_error {
            Some(e) => format!(
                "no bound inventory for this entry, so no type's schema shape is known: {e}"
            ),
            None => format!(
                "no CycloneDDS schema shape recorded for {} -- either codegen could not \
                 resolve a nested type, the `generated/` tree predates this field, or the \
                 type is one the runtime registers for its own node interfaces (parameter \
                 services, `/rosout`, lifecycle, `/clock`) and this tree generates no table \
                 for its package. These are the MESSAGE types this entry registers (a \
                 service's two halves, an action's eight members plus the `action_msgs` \
                 protocol types, and those node-interface types), not the interface names \
                 the `[[endpoint]]` rows carry. Run `nros configure` so codegen walks the \
                 entry's own; the descriptor builder keeps its default size meanwhile, \
                 because a maximum over the types that DO have one would under-size its \
                 stack arrays silently",
                unshaped.join(", ")
            ),
        };
        t.refuse("max_fields", why.clone());
        t.refuse("max_kinds", why.clone());
        t.refuse("max_nested_depth", why);
    }
    closure_wire_bound(&mut t, inputs);
    t
}

/// #5410 -- the message types the executor registers for the node-interface
/// families an image builds, as a descriptor-carrying backend registers them
/// (a service's `_Request` and `_Response`).
///
/// Read from the one runtime-interface table, so a type added to a family there
/// joins `[types]`' maxima with no second edit. The `/clock` subscription is
/// not in that table (it generates no package of its own for the cmake roads)
/// and is named here.
///
/// `None` -- the producer read no bringup -- adds nothing: there is no family
/// to name. Every road that reads a bringup states the families.
fn infra_registered_types(families: Option<nros_sizing_descriptor::InfraFamilies>) -> Vec<String> {
    use nros_orchestration_ir::runtime_interface_types as rit;
    let Some(families) = families else {
        return Vec::new();
    };
    let [param, lifecycle, rosout, clock] = families.switches();
    let mut out = Vec::new();
    for (axis, on) in [
        ("param_services", param),
        ("lifecycle", lifecycle),
        ("rosout", rosout),
    ] {
        if !on {
            continue;
        }
        let a = rit::axis(axis)
            .unwrap_or_else(|| panic!("runtime-interface-types.json has no `{axis}` axis"));
        for ty in &a.registers {
            if ty.contains("/srv/") {
                out.extend(rosidl_codegen::service_member_types(ty));
            } else {
                out.push(ty.clone());
            }
        }
    }
    if clock {
        out.push(CLOCK_TYPE.to_string());
    }
    out
}

/// The type of the `/clock` subscription `use_sim_time` creates.
const CLOCK_TYPE: &str = "rosgraph_msgs/msg/Clock";

/// Issue 1595 — `[types] max_wire_bound_bytes`, the CLOSURE fact `RX_BUF` is
/// sized from (RFC-0100 Amendment 1, "D4 extended").
///
/// Over [`DescriptorInputs::bounds`] — EVERY type of every bound table the
/// image registered — and never over the endpoint rows: `DEFAULT_TX_BUF`
/// aliases `RX_BUF`, so a type the image only publishes, or receives through an
/// endpoint nobody declared, has to fit too.
///
/// The rule is [`crate::leaf_take_buffer::derive`]'s and is CALLED, not
/// restated: that is the cargo leaf's `NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES`, and
/// `cmake/NanoRosMessageBounds.cmake`'s `NROS_DERIVED_SUBSCRIPTION_BUFFER_SIZE`
/// is the same maximum over the same registered set. A third spelling is issue
/// 1025's shape. Independent of the inventory, because the closure is a
/// property of what the image LINKS, not of what it declares.
fn closure_wire_bound(t: &mut Types, inputs: &DescriptorInputs<'_>) {
    let derived = crate::leaf_take_buffer::derive(|| match &inputs.bounds_error {
        Some(e) => Err(format!("no bound inventory for this entry: {e}")),
        None => Ok(inputs.bounds.clone()),
    });
    match derived {
        crate::leaf_take_buffer::TakeBuffer::Derived(bytes) => {
            t.set_max_wire_bound_bytes(Some(bytes));
        }
        crate::leaf_take_buffer::TakeBuffer::Refused { reason } => {
            t.refuse("max_wire_bound_bytes", reason);
        }
    }
}

/// Endpoints that state no per-endpoint QoS fact at all.
///
/// `DeclaredDepths::undeclared`'s question, asked over the rows this table
/// carries. A consumer that needs a PER-POLICY count reads the rows -- the field
/// it wants is right there, and counting `Fact::Absent` over one column is the
/// advantage a file has over an environment variable that could only carry a
/// scalar.
fn count_undeclared(rows: &[Endpoint]) -> usize {
    rows.iter()
        .filter(|e| {
            !e.depth().is_stated()
                && !e.history().is_stated()
                && !e.reliability().is_stated()
                && !e.durability().is_stated()
        })
        .count()
}

/// `[meta] status` — a SUMMARY of the per-field statuses, never a substitute.
///
/// # `[params]` is deliberately NOT folded in (issue 1408)
///
/// The rule this function holds is not "any refused field anywhere". It is a
/// short, named list — `[target] pointer_bytes`, and each endpoint's
/// `wire_bound_bytes` and `registration_path` — and the members have one thing
/// in common: **every image has them**. A pointer width and a per-endpoint
/// payload size are facts of any image that has endpoints at all, so a refusal
/// there is a gap in a fact that was always going to be needed, and `partial`
/// is the honest summary.
///
/// `[params]` is not like that. It is refused exactly when SOME node declared
/// `params:` and another did not — a state only an image that uses parameters
/// at all can reach — and it is ABSENT, not refused, for the overwhelming
/// majority of images, which declare no parameters. Folding it in would be
/// wrong in both directions:
///
/// * **`Absent` must not count.** If it did, every descriptor in the tree would
///   read `partial` the day this section landed, for a section nobody filled.
///   The brief for this wave states the requirement directly: *a refused
///   `[params]` on an image that declares no parameters must NOT make a
///   fully-derived descriptor read `partial`* — and `Absent` is precisely that
///   image's state.
/// * **`Refused` must not count either**, which is the less obvious half. A
///   summary status is read by consumers that size from the WHOLE file;
///   `nros-node`'s `descriptor_subscriptions` guards on `[meta]` before it will
///   look at a single endpoint row. Letting a parameter-store gap move that
///   summary would make one image's half-authored `params:` cost every
///   UNRELATED derivation in the file its status, with no refusal anywhere near
///   the field that lost it. That is the "silently widens the basis" failure D6
///   names, run in reverse.
///
/// The per-FIELD refusal is not lost by this: `Fact::stated()` is still the only
/// accessor that yields a value, so the parameter consumer keeps its own rung
/// and prints the reason. The summary says what a summary can say, and the
/// fields say the rest. That is D6's own division, and the reason `[image]`,
/// `[types]` and `[policy]` are not folded in either — this function has never
/// been "count the refusals", and adding `[params]` would be the first step to
/// making it that.
fn overall_status(desc: &SizingDescriptor) -> Status {
    let any_refused = !desc.target.pointer_bytes().is_stated()
        || desc
            .endpoints
            .iter()
            .any(|e| !e.wire_bound_bytes().is_stated() || !e.registration_path().is_stated());
    if any_refused {
        Status::Partial
    } else {
        Status::Derived
    }
}

// --- the leaf road: assembling the inputs and writing the file ---------------

/// `<leaf>/build/nros/sizing/<image>.toml`.
///
/// Under the leaf's own `build/` beside `build/<image>/nros-cargo.toml`, and at
/// the path [`nros_sizing_descriptor::descriptor_path`] computes — the one rule,
/// so a consumer that has only the build directory finds it without knowing this
/// road.
pub fn descriptor_path_for_leaf(leaf: &std::path::Path, image_id: &str) -> std::path::PathBuf {
    nros_sizing_descriptor::descriptor_path(&leaf.join("build"), image_id)
}

/// Build and write the descriptor for one cargo leaf image, returning its path.
///
/// Called from [`crate::cmd::leaf_settings::write`], which runs on every `nros
/// sync` and every `nros build` — so the artifact is as fresh as the settings
/// file beside it, and by the same writer.
///
/// Write-if-changed, and that is load-bearing rather than tidy: the cmake
/// consumer registers this file with `CMAKE_CONFIGURE_DEPENDS` (issue 1018), so
/// rewriting identical bytes on every sync would re-arm a reconfigure forever.
///
/// `descriptor_root` is the directory the file is written under, by
/// [`nros_sizing_descriptor::descriptor_path`]: `<leaf>/build` for the cargo
/// road ([`descriptor_path_for_leaf`]), the west BUILD DIR for a Zephyr Rust
/// leaf (issue 1662), whose configure owns that directory and names the file
/// to both cargo lanes.
pub fn write_for_leaf(
    img: &crate::cmd::leaf_settings::LeafImage,
    path_env: &std::collections::BTreeMap<String, std::path::PathBuf>,
    descriptor_root: &std::path::Path,
    who: &str,
) -> eyre::Result<WrittenDescriptor> {
    let leaf = img.leaf.as_path();
    let (inventory, inv_error) = match crate::leaf_entity_env::inventory_for_leaf(leaf) {
        Ok((mut inv, _unprobeable)) if !inv.is_empty() => {
            // Issue 2364 -- the frame facts only the model and manifest state,
            // as the leaf's `[env]` road applies them; the contract join below
            // keeps the probe's frame, so they ride through it.
            crate::leaf_entity_env::with_leaf_frame(leaf, Some(img.image_id.as_str()), &mut inv);
            (Some(inv), None)
        }
        Ok(_) => (None, None),
        Err(e) => (None, Some(e.to_string())),
    };
    // phase-454 W12 (RFC-0100 D3) — the CONTRACT's facts, joined onto the rows
    // the probe found. Everything above this line describes what the image
    // CREATES; only the contract describes what it KEEPS, and until this wave
    // the descriptor carried the first and called it the second.
    //
    // A leaf with no contract sidecar reaches `contract_seen == false` and its
    // rows come back untouched, which is what keeps such a leaf byte-identical
    // to every build before this wave.
    // phase-454 (issue 1408) — the contract's PARAMETERS, from the same model
    // the join below reads, resolved ONCE and kept whether or not the probe
    // found any endpoints. A leaf may declare parameters and create nothing
    // else; the endpoint table being empty says nothing about the store.
    let model = crate::leaf_entity_env::leaf_model(leaf, Some(img.image_id.as_str()));
    // Issue 2768 -- floored by the leaf's probe record of what the code
    // declares, as every model road is.
    let params = model.as_ref().map(|m| {
        ParamDeclarations::from_model_with(
            m,
            crate::leaf_entity_env::recorded_params_for_leaf(leaf, m).as_ref(),
        )
    });
    // Issue 1706 -- what the leaf declares about the parameter store, for
    // `[params] store`: the model's launch seeds, and the `param_services` axis
    // only where it is BOTH declared (`[system] features`) and compiled in (the
    // `param-services` feature on the leaf's own `nros` dependency,
    // `leaf_entity_env::manifest_infra`). `nros::main!(launch = ...)` wires the
    // services from the axis and const-asserts the feature, so on that form
    // the two agree; a leaf that declares the axis WITHOUT the feature builds
    // no store at all -- MEASURED on `examples/mps2-an385-freertos/rust/talker`
    // with `features = ["param_services"]`: `nros` built with
    // `["alloc", "macros", "rmw-cffi"]`, heap peak 163,472 (the
    // parameter-less number), so reading the axis alone carved 280,832 B of
    // `.bss` for nothing. The pool facts may over-read the same axis -- a
    // spare queryable slot is cheap; a store is not. Unlike nros-cpp's
    // `param-services`, which every C++ image carries (issue 1529) and which no
    // road reads, this feature is the leaf's own choice. No model leaves it
    // `None`, and the field ABSENT.
    let manifest = crate::leaf_entity_env::manifest_infra(leaf);
    let compiled_param_services = leaf_compiles_param_services(leaf, &img.package);
    let infra = leaf_store_infra(model.as_ref(), &img.decl.features, compiled_param_services);
    // phase-486 -- the families the image's queryable table is sized for: the
    // model UNIONED with the manifest, the carrier's own rule, NOT the store
    // view above.
    let infra_families =
        crate::leaf_entity_env::leaf_infra(model.as_ref(), manifest).map(families_of);
    let inventory = match (inventory, model) {
        (Some(inv), Some(model)) => {
            // #6615 -- a leaf's `system.toml` sits beside it, with its
            // `[census.waive]` rows.
            let waivers =
                crate::cmd::entity_census::census_waivers(Some(&leaf.join("system.toml")))?;
            let joined = crate::contract_join::join_waived(&inv, &model, &waivers);
            for note in &joined.notes {
                eprintln!(
                    "{who}: {}: sizing descriptor: {note}",
                    leaf.file_name().unwrap_or_default().to_string_lossy()
                );
            }
            // RFC-0150 S1.R11 to S1.R14: an image whose contract declares
            // endpoints is built only when the code creates exactly those.
            joined.check().map_err(|e| {
                crate::contract_join::ContractVerdict::prefixed(
                    e,
                    &format!("{who}: {}: ", leaf.display()),
                )
            })?;
            Some(joined.inventory)
        }
        (inv, _) => inv,
    };
    // phase-462 W6c -- the board's per-frame receive cost, and RFC-0074's two
    // checks against it. A declaration the board cannot satisfy fails the
    // write: an image sized from it would be built for a rate nobody can
    // receive.
    let inventory = match inventory {
        Some(mut inv) => {
            inv.set_board_rx_cost(img.rx_cost);
            report_rx_arrival(&inv, &format!("{who}: board `{}`", img.board))?;
            Some(inv)
        }
        None => None,
    };
    if let Some(e) = &inv_error {
        eprintln!(
            "{who}: {}: sizing descriptor has no endpoint rows ({e}); every consumer keeps its \
             own defaults",
            leaf.display()
        );
    }
    // ONE read of the leaf's `generated/` trees feeds both tables. Reading them
    // twice is how the bound and the shape come to describe different trees.
    let (bounds, schema_shapes, bounds_error) =
        match crate::leaf_payload_classes::leaf_bound_rows(leaf) {
            Ok(rows) => {
                let (bounds, shapes) = crate::leaf_payload_classes::project_bound_rows(rows);
                (bounds, shapes, None)
            }
            Err(e) => (Vec::new(), Vec::new(), Some(e)),
        };

    let rmw = img.decl.rmw.clone();
    let inputs = DescriptorInputs {
        entry: img.image_id.clone(),
        inventory: inventory.as_ref(),
        bounds,
        schema_shapes,
        bounds_error,
        target_triple: img.target.clone(),
        // A board that pins no rustc triple builds for the host, and that is
        // the ONE case where this process's own width is the target's.
        host_build: img.target.is_none(),
        heap_budget_bytes: heap_budget(path_env, &img.board),
        params: params.as_ref(),
        infra,
        infra_families,
        // A cargo leaf is a Rust entry by construction: this road is cargo, and
        // the C/C++ images go through cmake.
        language: Some(EntryLanguage::Rust),
        backend_schema: rmw.as_deref().and_then(backend_schema),
        backend_dispatch: rmw.as_deref().and_then(backend_dispatch),
        rmw,
        // The leaf road HAS every input, so it has no horizon to declare.
        horizon: None,
    };
    let desc = build(&inputs);
    let body = nros_sizing_descriptor::render(&desc);

    // Issue 0320 — asserted against the directories this producer actually read
    // from, which is the only exact answer available. A ROS topic is an
    // absolute-looking string too, so no predicate over the text alone could
    // separate a leak from `/localization/kinematic_state`; the leaf and the
    // nano-ros checkout are what a `Path::display()` in a refusal reason would
    // have begun at.
    if let Some(why) = nros_sizing_descriptor::portability_violation(
        &body,
        &[leaf, img.config_path.as_path(), descriptor_root],
    ) {
        return Err(eyre::eyre!("{why}"));
    }

    let path = nros_sizing_descriptor::descriptor_path(descriptor_root, &img.image_id);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| eyre::eyre!("create `{}`: {e}", dir.display()))?;
    }
    crate::atomic_file::atomic_write(&path, &body)
        .map_err(|e| eyre::eyre!("write `{}`: {e}", path.display()))?;
    report_defaults(&path, &desc);
    Ok(WrittenDescriptor { path, desc })
}

/// Issue 1706 -- the cargo leaf's [`InfraServices`] for `[params] store`: the
/// model's, with the `param_services` axis kept only where the leaf's own
/// `nros` dependency compiles the services in. See [`write_for_leaf`].
/// Does the cargo leaf's build compile the parameter services in?
///
/// The leaf's own manifest naming `param-services` on its `nros` dependency,
/// or -- issue 2777 -- the leaf depending on its generated selection package
/// (`<pkg>_nros_selection`, RFC-0098 D6). A MIGRATED leaf names no `nros`
/// features of its own: the selection package carries them, and its `nros`
/// features are the image's EFFECTIVE axes (`backend_link::capability_features`
/// over the composed features), so for it "compiled in" is exactly "the axis
/// is on". Read from the manifest alone, the stock `param_services` every image
/// gets by default never implied a store: the descriptor said
/// `store = "none"`, nros-params carved nothing, and the runtime asked the heap
/// for the full 32-slot store (283,392 B), which the ThreadX-linux pool refused.
fn leaf_compiles_param_services(leaf: &std::path::Path, package: &str) -> bool {
    crate::leaf_entity_env::manifest_infra(leaf).0
        || crate::cmd::leaf_settings::depends_on_adapter(leaf, package)
}

/// The store view of a cargo leaf: its model's families, or -- a leaf with no
/// model (no `[[component]]` rows, so no launch to resolve: a self-bringup
/// `nros::main!()`) -- the features its `system.toml` composes for the image
/// (`LeafSystem::features`, through the node-interface switch), which are
/// what `nros::main!` itself wires the services from. Either way the
/// `param_services` axis counts only where the build compiles them in.
// Issue 2777: such a leaf's descriptor stated no store at all, so a plain
// `cargo build --config build/<image>/nros-cargo.toml` of it carved none
// while its entry served the stock parameter services.
fn leaf_store_infra(
    model: Option<&nros_orchestration_ir::overlay::LoadedModel>,
    leaf_features: &[String],
    manifest_param_services: bool,
) -> Option<InfraServices> {
    let mut i = match model {
        Some(m) => InfraServices::from_model(m),
        None if leaf_features.is_empty() => return None,
        None => InfraServices::from_features(leaf_features, 0),
    };
    i.param_services &= manifest_param_services;
    Some(i)
}

// --- the model road: the second producer (phase-454 W14) ---------------------

/// One image, as a road that has only the resolved SystemModel can describe it.
///
/// A struct for the same reason [`DescriptorInputs`] is one: every field is
/// independently unknown, and a caller must be able to say "I do not know this"
/// without reordering a call.
#[derive(Debug)]
pub struct ModelImage<'a> {
    /// The image's build directory. The descriptor lands at
    /// `<build_dir>/nros/sizing/<entry>.toml`, by
    /// [`nros_sizing_descriptor::descriptor_path`] — the ONE path rule, so a
    /// consumer holding only the build directory finds it without knowing this
    /// road.
    pub build_dir: &'a std::path::Path,
    /// `[meta] entry`, and the file stem.
    pub entry: &'a str,
    /// What the image states: the contract's wiring, or -- for a model that
    /// describes none -- only what it says about its parameter store.
    pub wiring: Wiring<'a>,
    /// The rustc triple the board pins, when this road knows it.
    pub target_triple: Option<String>,
    /// Is the target the host? Decides whether an absent triple is an answer.
    pub host_build: bool,
    /// `[knobs.memory] heap_bytes`, when this road knows it.
    pub heap_budget_bytes: Option<usize>,
    /// The backend this image links, when the image names one.
    pub rmw: Option<String>,
    /// phase-457-payload W2 — the per-package BOUND tables this image's
    /// interface closure links: the `nros_message_bounds.json` codegen emitted
    /// beside each registered `nros_message_bounds.cmake` fragment.
    ///
    /// Read through [`crate::leaf_payload_classes::bound_rows_from_tables`] —
    /// the SAME reader the leaf road uses over its `generated/` tree — so the
    /// two roads cannot come to describe one table differently. Exporting the
    /// closure codegen already walked, rather than re-deriving a bound here, is
    /// the decision the phase recorded: a second derivation is a second opinion
    /// about a bound (issue 0196's class).
    ///
    /// EMPTY means "this road was handed no tables", and refuses the payload
    /// class with [`ModelHorizon::bound_inventory`]'s reason — the closure
    /// registered none. It is not a claim that the closure has no types.
    pub bound_inventories: &'a [std::path::PathBuf],
    /// This producer's HORIZON — which input it read, and the road, in prose,
    /// for every refusal it writes.
    ///
    /// phase-457 W0.b — a field rather than a `road: &str` the function turns
    /// into a horizon, because there are now TWO inputs a road can have and only
    /// the caller knows which it holds. A `bool` beside the road would leave the
    /// two spellings one negation apart at every call site.
    pub horizon: ModelHorizon,
}

/// What a model-road image states, as far as its descriptor is concerned.
///
/// RFC-0100's 2026-10-10 ruling: **a stated fact earns a file, whatever it came
/// from** -- and no stated fact, no file. Two shapes of image state something:
#[derive(Debug)]
pub enum Wiring<'a> {
    /// The contract describes wiring, composed through
    /// `EntityInventory::from_model` (or a standalone leaf's `entities`). Every
    /// section is composed from it; the file is always written.
    Composed(&'a EntityInventory),
    /// The model describes NO wiring (109 of 114 resolvable models when W14
    /// counted). Its parameter store is still a stated fact: the overlay's
    /// `param_services` switch and a contract's `params:` seed it (issue 1706),
    /// and on the cargo and cmake roads the descriptor is the only carrier
    /// there is (RFC-0100 D4; no `set(ENV{})`, issue 0460).
    ///
    /// Such a file states `[params]` and nothing else: `status = refused`,
    /// `basis = closure`, `undeclared_endpoints` refused, and `[target]`,
    /// `[image]`, `[types]` and every endpoint row ABSENT. A consumer reads a
    /// field only through [`nros_sizing_descriptor::Fact::stated`], so an absent
    /// field keeps its default exactly as a missing file does -- measured in
    /// issue 1706's 2026-10-09 (2) section. When no store is implied, nothing
    /// is stated and NO FILE is written; one an earlier configure left behind
    /// is removed, because the cmake side reads whatever sits at the path
    /// (`nros_sizing_descriptor_read`): MEASURED, removing `param_services`
    /// left the 369,992-byte executor in place until that removal.
    Unwired {
        params: &'a ParamDeclarations,
        infra: InfraServices,
        /// phase-486 W9 -- `[image] model_nodes`: `Some` wherever the
        /// ~~`NROS_DECLARED_NODES`~~ carrier used to be sent for this image (every
        /// resolved model: `structure.nodes`, the MAX over a runtime's models),
        /// `None` where it was not -- a standalone leaf that declares no
        /// entities, whose declaration is the opt-in.
        model_nodes: Option<usize>,
        /// The directories this producer read from, for the portability
        /// check (issue 0320).
        roots: &'a [&'a std::path::Path],
        /// Issue 2806 -- `Some(why)` when the image IS sized by a census
        /// that was not taken (`[census] on_missing = "warn"`): every count
        /// the census would have stated is refused with `why`, and the file
        /// is written even if nothing else is stated. That is the one
        /// exception to "no stated fact, no file" (user ruling 2026-11-22,
        /// RFC-0100's changelog): the refusals ARE the fact, since without
        /// them no reader can tell that the image's pools are defaults. The
        /// `[meta]` is the shape above, so a consumer guarding on it is
        /// unchanged, and a refused count sizes exactly as an absent one.
        census_refused: Option<&'a str>,
    },
}

/// Build the descriptor a MODEL-only road can honestly write, and write it.
///
/// `None` when the image states nothing ([`Wiring::Unwired`] with no store):
/// no file, and a stale one removed. An all-refused file would put an artifact
/// in front of seven consumers in order to say nothing, while changing the
/// `[meta] basis` every one of them guards on (phase-454 W12's control).
///
/// Write-if-changed through [`crate::atomic_file::atomic_write`], because the
/// cmake consumer registers the result in `CMAKE_CONFIGURE_DEPENDS` (issue 1018)
/// and identical bytes must keep their mtime.
pub fn write_for_model(img: &ModelImage<'_>) -> eyre::Result<Option<WrittenDescriptor>> {
    write_model_descriptor(img, None, Vec::new(), None)
}

/// Issue 1970 -- [`write_for_model`], stating each sched task's own `[[sched_task]]` row
/// ([`sched_task_rows`]) in the same write, so the file is written once per
/// configure and identical bytes keep their mtime.
pub fn write_for_model_with_sched_tasks(
    img: &ModelImage<'_>,
    sched_tasks: Vec<nros_sizing_descriptor::SchedTask>,
) -> eyre::Result<Option<WrittenDescriptor>> {
    write_model_descriptor(img, None, sched_tasks, None)
}

/// Issue 2732 -- [`write_for_model`], also stating the stacks the image's
/// entry spawns its sched tasks on (`[image] spawned_sched_task_stack_bytes`
/// and `spawned_sched_tasks_on_app_stack`). `None` states neither.
pub fn write_for_model_with_task_stacks(
    img: &ModelImage<'_>,
    stacks: Option<SpawnedSchedTaskStacks>,
) -> eyre::Result<Option<WrittenDescriptor>> {
    write_model_descriptor(img, None, Vec::new(), stacks)
}

/// Issue 2732 -- the stacks an image's entry spawns its sched tasks on, as the
/// two `[image]` facts state them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpawnedSchedTaskStacks {
    /// The sum of every spawned task's stated stack (authored, or derived from
    /// its members).
    pub stack_bytes: usize,
    /// How many spawned tasks state none, so the port gives each its app
    /// thread's stack.
    pub on_app_stack: usize,
}

/// Issue 2732 -- [`SpawnedSchedTaskStacks`] for `table` (stacks already derived,
/// [`crate::codegen::entry::derived_stack_table`]) on `family`'s Rust runner:
/// every task but the one the runner boots on the caller's thread
/// ([`nros_entry_lower::BoardFamily::rust_boot_sched_task`]). `None` for a
/// family whose Rust entry runs no sched tasks. A single-task table spawns
/// nothing, so it states zeros.
pub fn spawned_sched_task_stacks(
    table: &nros_orchestration_ir::ResolvedSchedTaskTable,
    family: nros_entry_lower::BoardFamily,
) -> Option<SpawnedSchedTaskStacks> {
    let declared: Vec<Option<u64>> = table
        .sched_tasks
        .iter()
        .map(|t| t.stack_bytes.map(u64::from))
        .collect();
    let s = family.rust_spawned_task_stacks(&declared)?;
    Some(SpawnedSchedTaskStacks {
        stack_bytes: s.stated_bytes as usize,
        on_app_stack: s.on_app_stack,
    })
}

/// RFC-0100 D12 (issue 1649) — the descriptor for a RUNTIME that several
/// entries link: a multi-entry cmake configure's one shared staticlib.
///
/// The same composer as [`write_for_model`], over an inventory the caller
/// composed with issue 1600's reduction (`EntityInventory::shared_runtime_over`)
/// and reconciled with [`reconcile_runtime_qos`]. What differs is only what the
/// file SAYS it is: it lands at
/// [`nros_sizing_descriptor::runtime_descriptor_path`], `[meta] entry` names
/// the runtime, `[meta] composed_entries` names the images it is the envelope
/// of, and every per-endpoint fact the entries' models disagree on is REFUSED
/// naming both (rule 2 — never the max: the descriptor is also the Rust
/// declared-QoS check's only policy carrier, RFC-0100 D10, and an equality
/// check fed a max refuses the image that declared less).
pub fn write_for_runtime(
    img: &ModelImage<'_>,
    runtime: &RuntimeComposition<'_>,
) -> eyre::Result<Option<WrittenDescriptor>> {
    write_model_descriptor(img, Some(runtime), Vec::new(), None)
}

/// What a RUNTIME descriptor records beyond an entry's (RFC-0100 D12).
pub struct RuntimeComposition<'a> {
    /// The entries that link this runtime — `[meta] composed_entries`.
    pub entries: &'a [String],
    /// Every model composed, for the portability check's roots (issue 0320).
    pub model_paths: &'a [std::path::PathBuf],
    /// Per-endpoint facts the models disagree on — from
    /// [`reconcile_runtime_qos`], refused on the rows they name.
    pub conflicts: &'a [QosConflict],
}

/// One per-endpoint QoS fact two composed models state DIFFERENTLY.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QosConflict {
    pub kind: EndpointKind,
    pub type_name: String,
    pub topic: String,
    /// `depth`, `history`, `reliability` or `durability`.
    pub field: &'static str,
    /// Which model states what — the prose the refusal carries.
    pub detail: String,
}

/// The per-endpoint QoS facts D12 rule 2 reduces: the four policies, and
/// (phase-519 W3b) the declared arrival rate, which the registration applies
/// at run time and so must not be one entry's number in a shared runtime.
#[derive(Clone, Copy)]
enum QosField {
    Depth,
    History,
    Reliability,
    Durability,
    ArrivalRate,
}

impl QosField {
    const ALL: [QosField; 5] = [
        QosField::Depth,
        QosField::History,
        QosField::Reliability,
        QosField::Durability,
        QosField::ArrivalRate,
    ];

    fn name(self) -> &'static str {
        match self {
            QosField::Depth => "depth",
            QosField::History => "history",
            QosField::Reliability => "reliability",
            QosField::Durability => "durability",
            QosField::ArrivalRate => "arrival_rate_mhz",
        }
    }

    /// The stated value, spelled for comparison and for prose.
    fn get(self, d: &crate::entity_inventory::EntityDecl) -> Option<String> {
        match self {
            QosField::Depth => d.depth.map(|v| v.to_string()),
            QosField::History => d.history.map(|v| format!("{v:?}")),
            QosField::Reliability => d.reliability.map(|v| format!("{v:?}")),
            QosField::Durability => d.durability.map(|v| format!("{v:?}")),
            QosField::ArrivalRate => d.arrival_rate.map(|v| v.milli_hz().to_string()),
        }
    }

    fn clear(self, d: &mut crate::entity_inventory::EntityDecl) {
        match self {
            QosField::Depth => d.depth = None,
            QosField::History => d.history = None,
            QosField::Reliability => d.reliability = None,
            QosField::Durability => d.durability = None,
            QosField::ArrivalRate => d.arrival_rate = None,
        }
    }

    fn copy(
        self,
        to: &mut crate::entity_inventory::EntityDecl,
        from: &crate::entity_inventory::EntityDecl,
    ) {
        match self {
            QosField::Depth => to.depth = from.depth,
            QosField::History => to.history = from.history,
            QosField::Reliability => to.reliability = from.reliability,
            QosField::Durability => to.durability = from.durability,
            QosField::ArrivalRate => to.arrival_rate = from.arrival_rate,
        }
    }
}

/// How a model is NAMED in a refusal: `<parent dir>/<file>`, never the
/// absolute path (issue 0320 — a descriptor is byte-identical across two
/// checkouts, and `write_model_descriptor` refuses one that names a checkout).
/// The parent is the bringup's model directory, so the label says which image.
pub fn model_label(path: &std::path::Path) -> String {
    let file = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    match path.parent().and_then(|d| d.file_name()) {
        Some(dir) => format!("{}/{file}", dir.to_string_lossy()),
        None => file,
    }
}

/// RFC-0100 D12 rule 2 — reconcile the per-endpoint QoS of a SHARED runtime's
/// composed inventory against every model it was composed from.
///
/// `composed` is issue 1600's union (`shared_runtime_over`), which keeps, per
/// component and kind, ONE model's declaration list whole — so its rows carry
/// whichever model's QoS won the fold, and the other models' statements are
/// simply not there. `models` is each wired model's own inventory with its
/// label.
///
/// The comparison is keyed on `(component, kind, type)`, deliberately NOT on
/// the topic: one component's code is linked once, and a remap gives the same
/// subscription a different topic in each image — keyed on the topic, `/a` at
/// depth 1 in one image and `/b` at depth 50 in another would never meet, and
/// the union's row would price the depth-50 image at 1. Per key and per field,
/// each model contributes the SORTED list of what its rows state:
///
/// * every model that states anything states the same list — **agreement**:
///   the composed rows stand, and a composed row that is SILENT where the
///   agreed list is one value everywhere takes that value (issue 1564's rule:
///   silence is not a declaration, so it contradicts nothing);
/// * two models state different lists — **disagreement**: the field is cleared
///   on every composed row of the key and a [`QosConflict`] names both models.
///   Never the max (see [`write_for_runtime`]).
///
/// A `history` disagreement also clears `depth`: a depth is meaningless under
/// `keep_all`, so a row priced at one image's depth while another keeps all is
/// the under-size D6 forbids.
pub fn reconcile_runtime_qos(
    composed: &EntityInventory,
    models: &[(String, EntityInventory)],
) -> (EntityInventory, Vec<QosConflict>) {
    use std::collections::BTreeMap;
    type Key = (String, EntityKind, String);

    let key_of = |component: &str, d: &crate::entity_inventory::EntityDecl| -> Option<Key> {
        endpoint_kind(d.kind)?;
        Some((component.to_string(), d.kind, d.type_name.clone()?))
    };

    // key -> per model (label, its rows for the key)
    let mut per_key: BTreeMap<Key, Vec<(&str, Vec<&crate::entity_inventory::EntityDecl>)>> =
        BTreeMap::new();
    for (label, inv) in models {
        let mut mine: BTreeMap<Key, Vec<&crate::entity_inventory::EntityDecl>> = BTreeMap::new();
        for c in inv.components() {
            for d in c.declaration.entities() {
                if let Some(k) = key_of(&c.component, d) {
                    mine.entry(k).or_default().push(d);
                }
            }
        }
        for (k, rows) in mine {
            per_key.entry(k).or_default().push((label.as_str(), rows));
        }
    }

    // key -> field -> Ok(Some(fill)) | Err(detail)
    enum Verdict<'d> {
        Agree(Option<&'d crate::entity_inventory::EntityDecl>),
        Disagree(String),
    }
    let mut verdicts: BTreeMap<(Key, usize), Verdict<'_>> = BTreeMap::new();
    for (key, sides) in &per_key {
        for (fi, field) in QosField::ALL.iter().enumerate() {
            let mut first: Option<(&str, Vec<Option<String>>)> = None;
            let mut detail: Option<String> = None;
            let mut fill: Option<&crate::entity_inventory::EntityDecl> = None;
            let mut uniform = true;
            for (label, rows) in sides {
                let mut vals: Vec<Option<String>> = rows.iter().map(|d| field.get(d)).collect();
                if vals.iter().all(Option::is_none) {
                    continue; // silence contradicts nothing
                }
                vals.sort();
                if let Some(d) = rows.iter().find(|d| field.get(d).is_some()) {
                    fill.get_or_insert(d);
                }
                let distinct: std::collections::BTreeSet<&Option<String>> = vals.iter().collect();
                if distinct.len() != 1 || vals.iter().any(Option::is_none) {
                    uniform = false;
                }
                match &first {
                    None => first = Some((label, vals)),
                    Some((l0, v0)) if *v0 != vals => {
                        let show = |v: &[Option<String>]| {
                            v.iter()
                                .map(|x| x.clone().unwrap_or_else(|| "unstated".into()))
                                .collect::<Vec<_>>()
                                .join(", ")
                        };
                        detail.get_or_insert_with(|| {
                            format!(
                                "{} states {} {} in {l0} but {} in {label}",
                                key.0,
                                field.name(),
                                show(v0),
                                show(&vals)
                            )
                        });
                    }
                    Some(_) => {}
                }
            }
            let verdict = match detail {
                Some(d) => Verdict::Disagree(d),
                None => Verdict::Agree(if uniform { fill } else { None }),
            };
            verdicts.insert((key.clone(), fi), verdict);
        }
    }

    let mut conflicts: Vec<QosConflict> = Vec::new();
    let mut rows_out = Vec::new();
    for c in composed.components() {
        let Declaration::Stated(decls) = &c.declaration else {
            rows_out.push((*c).clone());
            continue;
        };
        let mut new_decls = decls.clone();
        for d in &mut new_decls {
            let Some(key) = key_of(&c.component, d) else {
                continue;
            };
            // A row the contract join could not attribute refuses all four
            // already; nothing here may restate one.
            if d.contract_refusal.is_some() {
                continue;
            }
            let mut history_conflict = false;
            for (fi, field) in QosField::ALL.iter().enumerate() {
                match verdicts.get(&(key.clone(), fi)) {
                    Some(Verdict::Disagree(detail)) => {
                        field.clear(d);
                        if matches!(field, QosField::History) {
                            history_conflict = true;
                        }
                        if let (Some(kind), Some(ty), Some(topic)) =
                            (endpoint_kind(d.kind), d.type_name.clone(), d.topic())
                        {
                            conflicts.push(QosConflict {
                                kind,
                                type_name: ty,
                                topic: topic.to_string(),
                                field: field.name(),
                                detail: detail.clone(),
                            });
                        }
                    }
                    Some(Verdict::Agree(Some(src))) if field.get(d).is_none() => {
                        field.copy(d, src);
                    }
                    _ => {}
                }
            }
            if history_conflict {
                QosField::Depth.clear(d);
            }
        }
        rows_out.push(crate::entity_inventory::ComponentEntities {
            declaration: Declaration::Stated(new_decls),
            ..(*c).clone()
        });
    }
    conflicts.sort_by(|a, b| {
        (a.kind, &a.type_name, &a.topic, a.field).cmp(&(b.kind, &b.type_name, &b.topic, b.field))
    });
    conflicts.dedup();
    (composed.with_components(rows_out), conflicts)
}

/// Refuse every conflicted field on the rows a [`QosConflict`] names.
fn refuse_conflicts(desc: &mut SizingDescriptor, conflicts: &[QosConflict]) {
    for c in conflicts {
        // RFC-0100 D12 rule 2
        let reason = format!(
            "the entries this runtime is shared by state DIFFERENT {} here: {}. Refused rather \
             than taking the max -- a consumer prices this endpoint at its worst case, which \
             covers both, and the declared-QoS check skips it",
            c.field, c.detail
        );
        for ep in desc
            .endpoints
            .iter_mut()
            .filter(|e| e.kind == c.kind && e.type_name == c.type_name && e.topic == c.topic)
        {
            let depth_too = matches!(c.field, "depth" | "history");
            match c.field {
                "history" => {
                    ep.set_history(None).refuse("history", reason.clone());
                }
                "reliability" => {
                    ep.set_reliability(None)
                        .refuse("reliability", reason.clone());
                }
                "durability" => {
                    ep.set_durability(None).refuse("durability", reason.clone());
                }
                // phase-519 W3b -- a shared runtime cannot pace one endpoint
                // at two rates, so a disagreement asks for every sample.
                "arrival_rate_mhz" => {
                    ep.set_arrival_rate_mhz(None)
                        .refuse("arrival_rate_mhz", reason.clone());
                }
                _ => {}
            }
            if depth_too {
                ep.set_depth(None).refuse(
                    "depth",
                    if c.field == "depth" {
                        reason.clone()
                    } else {
                        format!("`history` is refused ({reason}), and a depth is meaningless under keep_all")
                    },
                );
                if c.kind.receives_topic_sample() {
                    ep.set_storage_bytes(None).refuse(
                        "storage_bytes",
                        "`depth` is refused (the entries sharing this runtime disagree on it), and                          a receive region is sized from it",
                    );
                }
            }
        }
    }
}

fn write_model_descriptor(
    img: &ModelImage<'_>,
    runtime: Option<&RuntimeComposition<'_>>,
    sched_tasks: Vec<nros_sizing_descriptor::SchedTask>,
    task_stacks: Option<SpawnedSchedTaskStacks>,
) -> eyre::Result<Option<WrittenDescriptor>> {
    let path = match runtime {
        Some(_) => nros_sizing_descriptor::runtime_descriptor_path(img.build_dir),
        None => nros_sizing_descriptor::descriptor_path(img.build_dir, img.entry),
    };
    let (desc, roots) = match &img.wiring {
        Wiring::Composed(inventory) => {
            // phase-462 W6c -- RFC-0074's checks against the board cost the
            // caller handed the inventory (`set_board_rx_cost`); a road that
            // handed none checks nothing and derives at `c = 0`.
            report_rx_arrival(inventory, &format!("sizing descriptor `{}`", img.entry))?;
            compose_wired(img, inventory, runtime)
        }
        Wiring::Unwired {
            params,
            infra,
            model_nodes,
            roots,
            census_refused,
        } => {
            let Some(desc) =
                compose_unwired(img, params, *infra, *model_nodes, *census_refused, runtime)
            else {
                if path.exists() {
                    std::fs::remove_file(&path)
                        .map_err(|e| eyre::eyre!("removing the stale `{}`: {e}", path.display()))?;
                }
                return Ok(None);
            };
            (desc, roots.to_vec())
        }
    };
    let mut desc = desc;
    desc.sched_tasks = sched_tasks;
    // Issue 2732 -- stated only by a road that resolved the entry's table.
    if let Some(t) = task_stacks {
        desc.image
            .set_spawned_sched_task_stack_bytes(Some(t.stack_bytes))
            .set_spawned_sched_tasks_on_app_stack(Some(t.on_app_stack));
    }
    // A road that may size from the subscribed set only refuses the closure
    // maximum wherever the composer answered it; an ABSENT field stays absent.
    if let Some(why) = &img.horizon.closure_wire_bound_refused {
        if desc.types.max_wire_bound_bytes().tag() != "absent" {
            desc.types.set_max_wire_bound_bytes(None);
            desc.types.refuse("max_wire_bound_bytes", why.clone());
        }
    }
    let body = nros_sizing_descriptor::render(&desc);

    // Issue 0320, the same rule the leaf road holds to and for the same reason:
    // two checkouts of one tree at different paths must render identical bytes,
    // or every freshness comparison against this file is a lie. The directories
    // this producer read from are the build dir and the model(s) the inventory
    // was composed from.
    let mut all_roots: Vec<&std::path::Path> = vec![img.build_dir];
    all_roots.extend(roots);
    if let Some(rt) = runtime {
        all_roots.extend(rt.model_paths.iter().filter_map(|p| p.parent()));
    }
    if let Some(why) = nros_sizing_descriptor::portability_violation(&body, &all_roots) {
        return Err(eyre::eyre!("{why}"));
    }

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| eyre::eyre!("create `{}`: {e}", dir.display()))?;
    }
    crate::atomic_file::atomic_write(&path, &body)
        .map_err(|e| eyre::eyre!("write `{}`: {e}", path.display()))?;
    report_defaults(&path, &desc);
    Ok(Some(WrittenDescriptor { path, desc }))
}

/// `nros build --explain-sizing`, or `NROS_EXPLAIN_SIZING=1` on any road (a
/// cmake or west configure runs this writer as its child, so the variable is
/// how that road asks).
static EXPLAIN_SIZING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Ask every descriptor this process writes to print its defaults in full.
pub fn set_explain_sizing(on: bool) {
    EXPLAIN_SIZING.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn explain_sizing() -> bool {
    EXPLAIN_SIZING.load(std::sync::atomic::Ordering::Relaxed)
        || std::env::var_os("NROS_EXPLAIN_SIZING").is_some_and(|v| v == "1")
}

/// Issue 2270 (RFC-0100 D6, amended) -- the WRITER reports what the descriptor
/// leaves to a default, as one line, because it is the one place every road
/// passes through before any build script runs. The build scripts used to
/// print the same facts one consumer at a time: a scaffolded talker built
/// with six `cargo:warning`s from three crates, four of them about one missing
/// `durability`.
///
/// Once per descriptor per process: a workspace build writes the same file at
/// two stages, and saying it twice is the noise this replaces.
fn report_defaults(path: &std::path::Path, desc: &SizingDescriptor) {
    static SEEN: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());
    if let Ok(mut seen) = SEEN.lock() {
        if seen.iter().any(|p| p == path) {
            return;
        }
        seen.push(path.to_path_buf());
    }
    let entries = nros_sizing_descriptor::defaults::defaults_in_use(desc);
    if explain_sizing() {
        if entries.is_empty() {
            eprintln!("nros: sizing: every input is declared ({})", path.display());
        } else {
            eprintln!(
                "nros: sizing: inputs left to a default ({}):",
                path.display()
            );
            eprint!("{}", nros_sizing_descriptor::defaults::explain(&entries));
        }
    } else if let Some(line) =
        nros_sizing_descriptor::defaults::summary_line(&entries, "`nros build --explain-sizing`")
    {
        eprintln!("nros: sizing: {line}");
    }
}

/// [`Wiring::Unwired`]'s descriptor: the MODEL facts an image states with no
/// wiring at all.
///
/// * `[image] model_nodes` -- `structure.nodes`, always (phase-486 W9: the
///   ~~`NROS_DECLARED_NODES`~~ carrier's home);
/// * `[types] max_wire_bound_bytes` -- the closure maximum `RX_BUF` is sized
///   from, when the caller handed the bound tables its configure registered
///   (the cmake roads; phase-486 W9, the ~~`NROS_DECLARED_SUBSCRIPTION_BUFFER_SIZE`~~
///   carrier's home). It is a property of what the image LINKS, so wiring has
///   nothing to do with it. A refusal is written only where tables were handed,
///   which is where the carrier's own guard ran; a road with none leaves the
///   field ABSENT, exactly as before;
/// * `[params]` -- only when a store is implied (issue 1706), so `store =
///   "none"` stays absent, the default every consumer takes.
///
/// Every other section stays ABSENT: `status = refused`, `basis = closure`,
/// `undeclared_endpoints` refused. `None` only when nothing is stated, which
/// with `model_nodes` always stated means a caller that read no model.
///
/// `census_refused` (issue 2806): the image's counts come from a census that
/// was not taken, so each is REFUSED with that reason instead of absent, and
/// the file is kept even with nothing else stated.
fn compose_unwired(
    img: &ModelImage<'_>,
    params: &ParamDeclarations,
    infra: InfraServices,
    model_nodes: Option<usize>,
    census_refused: Option<&str>,
    runtime: Option<&RuntimeComposition<'_>>,
) -> Option<SizingDescriptor> {
    let inputs = DescriptorInputs {
        entry: img.entry.to_string(),
        params: Some(params),
        infra: Some(infra),
        ..DescriptorInputs::default()
    };
    let mut desc = SizingDescriptor::new(img.entry, Status::Refused, Basis::Closure);
    desc.meta.refuse(
        "undeclared_endpoints",
        // issue 1706, phase-486 W9.
        "the model describes no wiring, so this file carries only what the model states \
         -- absence is not zero",
    );
    let params = param_facts(&inputs);
    if params.implies_store() {
        desc.params = params;
    }
    // Zero is absent, as in `image_facts`: every consumer floors it at one.
    let model_nodes = model_nodes.filter(|&n| n > 0);
    desc.image.set_model_nodes(model_nodes);
    // Issue 2553 -- and the managed-node count, as in `image_facts`.
    desc.image
        .set_lifecycle_nodes(Some(infra.managed_nodes).filter(|&n| n > 0));
    // Issue 2812 -- and the parameter-serving nodes, as in `image_facts`.
    desc.image.set_param_service_nodes(
        Some(infra.param_nodes(model_nodes.unwrap_or(0))).filter(|&n| n > 0),
    );
    // phase-486 -- the families wherever the node count is stated: the two
    // carriers always travelled together. (An empty model therefore states
    // neither and keeps no file; its carrier said `none`, which no consumer can
    // act on for an image with no node.)
    if model_nodes.is_some() {
        desc.image.set_infra_families(Some(families_of(infra)));
    } else if infra.param_services || infra.lifecycle {
        // Issue 2482 -- a bringup that turns a family ON states it with or
        // without a node count: an owned entry (its own `main`, no launch) and
        // a standalone leaf that declares no entities both name their families
        // in `system.toml` and create their nodes in their own code. Dropping
        // the families with the count left every sizing build script at its
        // undeclared default, which priced a two-node parameter image's
        // liveliness pool one token short. The count is REFUSED rather than
        // absent so the file says why; each consumer then prices the per-node
        // term in the large direction (`infra::per_node_term_is_unknown`).
        // A family OFF is not stated: such a program may still register one
        // itself, so absence there is not evidence of none.
        desc.image.set_infra_families(Some(families_of(infra)));
        desc.image.refuse(
            "model_nodes",
            "nothing before the build counts this image's nodes: its program creates them \
             in its own code, so the per-node parameter services are sized as if unknown",
        );
    }
    if !img.bound_inventories.is_empty() {
        let (bounds, bounds_error) =
            match crate::leaf_payload_classes::bound_rows_from_tables(img.bound_inventories) {
                Ok(rows) => (
                    crate::leaf_payload_classes::project_bound_rows(rows).0,
                    None,
                ),
                Err(e) => (Vec::new(), Some(e)),
            };
        closure_wire_bound(
            &mut desc.types,
            &DescriptorInputs {
                bounds,
                bounds_error,
                ..DescriptorInputs::default()
            },
        );
    }
    // Issue 2806 -- a census not taken: every count it would have stated,
    // refused by the reason, so `defaults_in_use` names each defaulted pool.
    if let Some(why) = census_refused {
        refuse_inventory_counts(&mut desc.image, why);
    }
    // No stated fact, no file (RFC-0100's 2026-10-10 ruling): a refusal
    // states nothing -- except a census's, above (user ruling 2026-11-22).
    if census_refused.is_none()
        && model_nodes.is_none()
        && !desc.image.infra_families().is_stated()
        && !desc.params.implies_store()
        && !desc.types.max_wire_bound_bytes().is_stated()
    {
        return None;
    }
    if let Some(rt) = runtime {
        desc.meta.set_composed_entries(rt.entries.to_vec());
    }
    Some(desc)
}

/// The `[image] infra_families` spelling of an [`InfraServices`].
fn families_of(infra: InfraServices) -> nros_sizing_descriptor::InfraFamilies {
    infra.families()
}

/// [`Wiring::Composed`]'s descriptor, and the directory its inventory was
/// composed from.
fn compose_wired<'i>(
    img: &ModelImage<'_>,
    inventory: &'i EntityInventory,
    runtime: Option<&RuntimeComposition<'_>>,
) -> (SizingDescriptor, Vec<&'i std::path::Path>) {
    let horizon = img.horizon.clone();
    // phase-457-payload W2 — the closure's bound tables, when the caller has
    // them, through the SAME reader and projection the leaf road uses. None
    // handed over refuses with the horizon's reason (nothing registered); a pending
    // or malformed table is a refusal naming THAT table (see
    // `bound_rows_from_tables`), never an error, because a table not built yet
    // is the ordinary first-configure state of the non-Zephyr cmake lane.
    let (bounds, schema_shapes, bounds_error) = if img.bound_inventories.is_empty() {
        (Vec::new(), Vec::new(), Some(horizon.bound_inventory()))
    } else {
        match crate::leaf_payload_classes::bound_rows_from_tables(img.bound_inventories) {
            Ok(rows) => {
                let (bounds, shapes) = crate::leaf_payload_classes::project_bound_rows(rows);
                (bounds, shapes, None)
            }
            Err(e) => (Vec::new(), Vec::new(), Some(e)),
        }
    };
    let inputs = DescriptorInputs {
        entry: img.entry.to_string(),
        inventory: Some(inventory),
        // `bounds_error` is not an error channel -- it is the one place the
        // existing composer already asks "why is there no bound table", and
        // answering it is what carries the reason into `wire_bound_bytes` and
        // `[types]`'s three maxima without a second refusal path for either.
        bounds,
        schema_shapes,
        bounds_error,
        target_triple: img.target_triple.clone(),
        host_build: img.host_build,
        heap_budget_bytes: img.heap_budget_bytes,
        // phase-454 (issue 1408) — and this road needs no horizon for them.
        // `[params]` is derived from the contract, floored by the probe's
        // record of what the code declares when the composition carried one
        // (issue 2768), so it states what the leaf road states for the same
        // declarations. It rides on the inventory here rather than beside
        // it because this road's inventory was composed from the same model
        // (`resolve_image` / `write_from_model` both attach it) — see
        // `DescriptorInputs::params` for why the leaf road cannot do that.
        params: Some(inventory.param_declarations()),
        // Issue 1706 -- the inventory's families ride along on every road
        // that composes it (`from_model`, the shared-runtime frames, a
        // standalone leaf's `[system] features`), so `[params] store` is the
        // envelope over a shared runtime's images by the same union.
        infra: Some(inventory.infra()),
        infra_families: Some(families_of(inventory.infra())),
        // No ONE entry language: this road is several packages. Since issue
        // 1393 that costs nothing a backend can answer without it — on a
        // descriptor-carrying backend every language gives `typed_bound`, and
        // on an in-place one the row turns on the OBSERVATION first (joined
        // from the workspace's probe sidecars by the caller: issue 1594).
        language: None,
        // phase-457 W3 — the BACKEND halves are supplied, and they always could
        // have been: they are a function of `rmw` alone, which this road has.
        // Withholding them was W14 being conservative about a field whose
        // in-place row was inferred from the language; now that the row is
        // OBSERVED per endpoint, the backend plus the observation is the whole
        // answer, so a model image states `in_place` for exactly the endpoints
        // an observation reaches it for.
        backend_schema: backend_schema(img.rmw.as_deref().unwrap_or_default()),
        backend_dispatch: backend_dispatch(img.rmw.as_deref().unwrap_or_default()),
        rmw: img.rmw.clone(),
        horizon: Some(horizon),
    };
    let mut desc = build(&inputs);
    if let Some(rt) = runtime {
        desc.meta.set_composed_entries(rt.entries.to_vec());
        refuse_conflicts(&mut desc, rt.conflicts);
    }
    let roots = std::path::Path::new(&inventory.source)
        .parent()
        .into_iter()
        .collect();
    (desc, roots)
}

/// What [`write_for_leaf`] produced: the artifact, and the descriptor itself.
///
/// The caller needs the descriptor and not just its path because some consumers
/// cannot read a TOML file at build time — a `cc::Build` compiling a C++ TU has
/// only the compile line — so a few STATED facts are also forwarded as cargo
/// `[env]` rows (see [`WrittenDescriptor::cyclonedds_env`]). Returning the built
/// value rather than re-reading the file keeps that projection from becoming a
/// second parse of the schema.
pub struct WrittenDescriptor {
    pub path: std::path::PathBuf,
    pub desc: SizingDescriptor,
}

impl WrittenDescriptor {
    /// phase-454 W6.c (RFC-0100 D5) — the CycloneDDS knobs this descriptor
    /// states, as `[env]` rows for the image's cargo config.
    ///
    /// Cyclone reads `[types]` and `[target].heap_budget_bytes`, and nothing
    /// else; this is that list, and it is short for exactly that reason rather
    /// than by omission. The rows reach two halves of one backend: the Rust
    /// descriptor builder through `option_env!`, and the C++ TUs through
    /// `nros-rmw-cyclonedds-sys`'s build script, which turns each into a `-D`.
    ///
    /// **A REFUSED or ABSENT fact emits NO ROW.** That is D6 in cargo's
    /// vocabulary: the consumer then keeps the default it already has, and there
    /// is no value in this table that means "I looked and found nothing".
    ///
    /// `NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES` is deliberately NOT here. It is
    /// derived from the SystemModel beside its `MAX_TYPES` sibling
    /// (`model_ingest::resolve_cyclonedds_max_descriptor_types`) and written to
    /// the WORKSPACE `.cargo/config.toml` with `force = true`; emitting it from
    /// here as well would give one knob two writers with different precedence,
    /// which is the drift the single-writer rule in `manage_cyclonedds_env_knob`
    /// exists to prevent.
    pub fn cyclonedds_env(&self) -> std::collections::BTreeMap<String, String> {
        use nros_sizing_descriptor::Fact;
        let mut out = std::collections::BTreeMap::new();
        let mut put = |k: &str, f: Fact<usize>| {
            if let Some(v) = f.stated() {
                out.insert(k.to_string(), v.to_string());
            }
        };
        put(
            "NROS_CYCLONEDDS_MAX_FIELDS",
            self.desc.types.max_fields().clone(),
        );
        put(
            "NROS_CYCLONEDDS_MAX_KINDS",
            self.desc.types.max_kinds().clone(),
        );
        put(
            "NROS_CYCLONEDDS_MAX_NESTED_DEPTH",
            self.desc.types.max_nested_depth().clone(),
        );
        put(
            "NROS_CYCLONEDDS_HEAP_BUDGET_BYTES",
            self.desc.target.heap_budget_bytes().clone(),
        );
        out
    }
}

/// Does this backend carry type descriptors? `None` for a name this writer does
/// not know — refused rather than guessed, per issue 1319.
fn backend_schema(rmw: &str) -> Option<BackendSchema> {
    match rmw {
        // Cyclone registers a type descriptor per type, so
        // `default_subscription_rx_bytes` reaches the bound at a type-erased
        // site.
        "cyclonedds" | "cyclone" => Some(BackendSchema::Descriptors),
        // `MessageForRmw` carries no schema on any of these, so the schemaless
        // arm returns `None` for every type and the registration takes `RX_BUF`.
        "zenoh" | "xrce" | "local" => Some(BackendSchema::Schemaless),
        _ => None,
    }
}

/// Does this backend hand a sample to the callback IN PLACE? `None` for a name
/// this writer does not know — refused rather than guessed, like its sibling.
///
/// **Read off the backend's own answer, not off its family.** Both are
/// unconditional in source and both were measured in phase-454 W5:
///
/// * `nros-rmw-zenoh`'s `Subscription::supports_process_in_place` is
///   `fn(&self) -> bool { true }`;
/// * XRCE's `xrce_subscription_supports_in_place` writes `true` and its
///   `process_raw_in_place` slot is non-NULL — the capability is the
///   CONJUNCTION of the two, per `rmw_vtable.h`;
/// * Cyclone leaves both slots NULL, which the cffi adapter reads as
///   unsupported.
fn backend_dispatch(rmw: &str) -> Option<BackendDispatch> {
    match rmw {
        "cyclonedds" | "cyclone" => Some(BackendDispatch::Buffered),
        // GitHub #7695 -- `nros-rmw-local`'s `supports_process_in_place` is
        // unconditionally `true`: a take borrows the pool slot.
        "zenoh" | "xrce" | "local" => Some(BackendDispatch::InPlace),
        _ => None,
    }
}

/// `[knobs.memory] heap_bytes`, the RFC-0049 board rung.
///
/// Read through the board's own descriptor, which `board_facts` has already
/// located as `NROS_BOARD_TOML` — so this does not re-discover the board and
/// cannot disagree with the settings file written beside it.
/// phase-462 W6c -- RFC-0074's two resolve-time checks on an inventory that
/// was handed its board's per-frame cost: a refusal is an error naming the
/// inputs, and a constraint that could not be checked is SAID (stderr, under
/// `who`), never left silent. Nothing is printed when the board states no
/// cost or no subscriber declares an arrival curve.
pub fn report_rx_arrival(
    inv: &crate::entity_inventory::EntityInventory,
    who: &str,
) -> eyre::Result<()> {
    let check = inv
        .check_rx_arrival()
        .map_err(|e| eyre::eyre!("{who}: the declared subscriber arrival curve is refused: {e}"))?;
    if let Some(line) = check.statement() {
        eprintln!("{who}: {line}");
    }
    Ok(())
}

fn heap_budget(
    path_env: &std::collections::BTreeMap<String, std::path::PathBuf>,
    board: &str,
) -> Option<usize> {
    let toml = path_env.get("NROS_BOARD_TOML")?;
    nros_board_build::platform_config::BoardKnobsFile::load_for_board(toml, Some(board))
        .ok()?
        .knobs
        .memory
        .heap_bytes
}

// --- the cmake projection ----------------------------------------------------

/// Project a descriptor into CMake `set()` lines.
///
/// cmake does not parse TOML and must not learn to: the schema has ONE reader
/// (`nros-sizing-descriptor`), and a second parser in `NanoRosSizingDescriptor.cmake`
/// would be the drift `check-ffi-struct-mirrors` and `check-platform-abi-mirror`
/// both exist to police one layer down. So the cmake road reaches the same reader
/// through the verb, and this is the rendering.
///
/// **A refused field emits no value and a `_REFUSED` reason instead**, so a
/// `if(DEFINED NROS_SIZING_TARGET_POINTER_BYTES)` is the only way to a number and
/// there is no spelling of "read it, and if empty use 8" that does not go through
/// the check. That is D6 in CMake's vocabulary.
pub fn to_cmake(desc: &SizingDescriptor) -> String {
    let mut out = String::new();
    // RFC-0100 D4; CMAKE_CONFIGURE_DEPENDS is issue 1018.
    out.push_str(
        "# GENERATED by `nros dev image sizing-descriptor` -- do not edit.\n\
         #\n\
         # A REFUSED field has no `set()` at all and a `_REFUSED`\n\
         # reason beside it, so `if(DEFINED ...)` is the only road to a number.\n\
         # Register the descriptor with CMAKE_CONFIGURE_DEPENDS --\n\
         # `nros_sizing_descriptor_read()` does it for you.\n\n",
    );
    out.push_str(&format!(
        "set(NROS_SIZING_SCHEMA_VERSION {})\n\
         set(NROS_SIZING_ENTRY \"{}\")\n\
         set(NROS_SIZING_STATUS \"{}\")\n\
         set(NROS_SIZING_BASIS \"{}\")\n",
        desc.schema_version,
        desc.meta.entry,
        desc.meta.status.tag(),
        desc.meta.basis.tag(),
    ));
    // RFC-0100 D12 -- a RUNTIME descriptor's composed entries, as a cmake
    // list. Empty (and so unset) for an entry's own descriptor.
    if !desc.meta.composed_entries().is_empty() {
        out.push_str(&format!(
            "set(NROS_SIZING_COMPOSED_ENTRIES \"{}\")\n",
            desc.meta.composed_entries().join(";")
        ));
    }
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_UNDECLARED_ENDPOINTS",
        &desc.meta.undeclared_endpoints(),
    );
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_TARGET_POINTER_BYTES",
        &desc.target.pointer_bytes(),
    );
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_TARGET_MAX_ALIGN",
        &desc.target.max_align(),
    );
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_TARGET_HEAP_BUDGET_BYTES",
        &desc.target.heap_budget_bytes(),
    );
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_TYPES_DISTINCT_COUNT",
        &desc.types.distinct_count(),
    );
    // phase-454 W6.c -- the descriptor builder's three stack-array demands. On
    // the cmake road as well as the cargo one: the Zephyr Cyclone lane compiles
    // the backend into the app library per image, so it is a consumer of these.
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_TYPES_MAX_FIELDS",
        &desc.types.max_fields(),
    );
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_TYPES_MAX_KINDS",
        &desc.types.max_kinds(),
    );
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_TYPES_MAX_NESTED_DEPTH",
        &desc.types.max_nested_depth(),
    );
    // Issue 1595 -- the closure's largest wire bound (`RX_BUF`'s basis).
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_TYPES_MAX_WIRE_BOUND_BYTES",
        &desc.types.max_wire_bound_bytes(),
    );
    // phase-454 W6 — the three image counts. uORB reads the subscriber one and
    // the endpoint TOPIC column beside it; a C/C++ consumer of the cffi shim
    // reads all three. Same D6 shape as every fact above: a refused one has no
    // `set()` at all, so `if(DEFINED ...)` is the only road to a number.
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_IMAGE_NODE_COUNT",
        &desc.image.node_count(),
    );
    // Issue 1655 -- the image-wide derived counts.
    for (var, f) in [
        (
            "NROS_SIZING_IMAGE_CALLBACK_SLOTS",
            desc.image.callback_slots(),
        ),
        (
            "NROS_SIZING_IMAGE_ACTION_CLIENT_SLOTS",
            desc.image.action_client_slots(),
        ),
        (
            "NROS_SIZING_IMAGE_PUBLISHER_COUNT",
            desc.image.publisher_count(),
        ),
        (
            "NROS_SIZING_IMAGE_SCHED_CONTEXT_COUNT",
            desc.image.sched_context_count(),
        ),
        ("NROS_SIZING_IMAGE_MONITOR_ROWS", desc.image.monitor_rows()),
        (
            "NROS_SIZING_IMAGE_AGE_MONITOR_ROWS",
            desc.image.age_monitor_rows(),
        ),
        (
            "NROS_SIZING_IMAGE_CELL_ENTITIES",
            desc.image.cell_entities(),
        ),
        (
            "NROS_SIZING_IMAGE_CLASS_INSTANCES",
            desc.image.class_instances(),
        ),
        (
            "NROS_SIZING_IMAGE_SERVICE_SERVER_QUERYABLES",
            desc.image.service_server_queryables(),
        ),
    ] {
        emit_cmake_fact(&mut out, var, &f);
    }
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_IMAGE_BACKEND_COUNT",
        &desc.image.backend_count(),
    );
    emit_cmake_fact(
        &mut out,
        "NROS_SIZING_IMAGE_SUBSCRIBER_COUNT",
        &desc.image.subscriber_count(),
    );
    out.push_str(&format!(
        "set(NROS_SIZING_ENDPOINT_COUNT {})\n",
        desc.endpoints.len()
    ));
    // One list per column rather than one variable per endpoint: cmake lists
    // index in parallel, and a per-endpoint variable name would have to encode a
    // topic, which is not a legal identifier.
    let mut kinds = Vec::new();
    let mut types = Vec::new();
    let mut topics = Vec::new();
    let mut depths = Vec::new();
    let mut paths = Vec::new();
    let mut storage = Vec::new();
    for ep in &desc.endpoints {
        kinds.push(ep.kind.tag().to_string());
        types.push(ep.type_name.clone());
        topics.push(ep.topic.clone());
        // `REFUSED` rather than an empty slot: an empty cmake list element
        // vanishes on the next `list()` operation, which would silently shorten
        // the column and mis-align every row after it.
        depths.push(cmake_slot(&ep.depth()));
        paths.push(cmake_slot(&ep.registration_path()));
        storage.push(cmake_slot(&ep.storage_bytes()));
    }
    for (name, col) in [
        ("KIND", kinds),
        ("TYPE", types),
        ("TOPIC", topics),
        ("DEPTH", depths),
        ("REGISTRATION_PATH", paths),
        ("STORAGE_BYTES", storage),
    ] {
        out.push_str(&format!(
            "set(NROS_SIZING_ENDPOINT_{name} \"{}\")\n",
            col.join(";")
        ));
    }
    out
}

fn emit_cmake_fact<T: std::fmt::Display + Clone>(
    out: &mut String,
    name: &str,
    f: &nros_sizing_descriptor::Fact<T>,
) {
    match f {
        nros_sizing_descriptor::Fact::Stated(v) => {
            out.push_str(&format!("set({name} {v})\n"));
        }
        nros_sizing_descriptor::Fact::Refused(r) => {
            out.push_str(&format!("set({name}_REFUSED \"{}\")\n", cmake_escape(r)));
        }
        nros_sizing_descriptor::Fact::Absent => {
            out.push_str(&format!("set({name}_ABSENT TRUE)\n"));
        }
    }
}

fn cmake_slot<T: std::fmt::Display + Clone>(f: &nros_sizing_descriptor::Fact<T>) -> String {
    match f {
        nros_sizing_descriptor::Fact::Stated(v) => v.to_string(),
        nros_sizing_descriptor::Fact::Refused(_) => "REFUSED".into(),
        nros_sizing_descriptor::Fact::Absent => "ABSENT".into(),
    }
}

fn cmake_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(';', ",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity_inventory::{ComponentEntities, EntityDecl, ObservedBufferedRow};
    use nros_orchestration_ir::qos_override::{QoSDurabilityPolicy, QoSHistoryPolicy};

    fn sched_task(name: &str, stack: Option<u32>) -> nros_orchestration_ir::ResolvedSchedTask {
        nros_orchestration_ir::ResolvedSchedTask {
            name: name.into(),
            priority: 1,
            stack_bytes: stack,
            spin_period_us: None,
            preempt_threshold: None,
            time_slice_us: None,
            sched_class: None,
            class: None,
            period_us: None,
            budget_us: None,
            deadline_us: None,
            deadline_policy: None,
            core: None,
            members: Vec::new(),
        }
    }

    /// Issue 2732 -- every task but the Rust runner's boot task is spawned: a
    /// spawned task's stated stack is summed, one with none is counted on the
    /// app stack. ThreadX boots the first, FreeRTOS the last; a family whose
    /// Rust entry runs no sched tasks states nothing.
    #[test]
    fn spawned_stacks_follow_each_runners_boot_task() {
        use nros_entry_lower::BoardFamily;
        let table = nros_orchestration_ir::ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("a", Some(8192)),
                sched_task("b", None),
                sched_task("c", Some(4096)),
            ],
        };
        assert_eq!(
            spawned_sched_task_stacks(&table, BoardFamily::Threadx),
            Some(SpawnedSchedTaskStacks {
                stack_bytes: 4096,
                on_app_stack: 1
            })
        );
        assert_eq!(
            spawned_sched_task_stacks(&table, BoardFamily::Freertos),
            Some(SpawnedSchedTaskStacks {
                stack_bytes: 8192,
                on_app_stack: 1
            })
        );
        let one = nros_orchestration_ir::ResolvedSchedTaskTable {
            sched_tasks: vec![sched_task("default", Some(9000))],
        };
        assert_eq!(
            spawned_sched_task_stacks(&one, BoardFamily::Threadx),
            Some(SpawnedSchedTaskStacks::default())
        );
        assert_eq!(spawned_sched_task_stacks(&table, BoardFamily::Linux), None);
    }

    fn inventory(decls: Vec<EntityDecl>) -> EntityInventory {
        let mut inv = EntityInventory::new("metadata");
        inv.insert(ComponentEntities {
            pkg: "demo".into(),
            component: "talker".into(),
            class: "Talker".into(),
            declaration: Declaration::Stated(decls),
        });
        inv
    }

    /// A subscription row whose registration WAS observed, and was in-place
    /// capable.
    ///
    /// phase-457 W3 -- the default is `Some(true)` rather than `None` because
    /// almost every test in this file is about some OTHER fact and wants the
    /// `in_place` row it has always asserted. `Some(true)` is the honest shape of
    /// a probed image whose subscription takes the typed Rust path or the C++
    /// plain one; a test about the OBSERVATION itself states its own value
    /// through [`sub_observed`].
    fn sub(ty: &str, topic: &str, depth: Option<u32>) -> EntityDecl {
        sub_observed(ty, topic, depth, Some(true))
    }

    /// phase-457 W3 -- a subscription row with its registration fact stated
    /// explicitly. `None` is "nobody observed it", which REFUSES the path.
    fn sub_observed(
        ty: &str,
        topic: &str,
        depth: Option<u32>,
        in_place_capable: Option<bool>,
    ) -> EntityDecl {
        let mut d = EntityDecl::bare(
            EntityKind::Subscription,
            Some(ty.into()),
            Some(topic.into()),
        );
        d.depth = depth;
        d.history = Some(QoSHistoryPolicy::KeepLast);
        d.in_place_capable = in_place_capable;
        d
    }

    /// Issue 1602 -- on the metadata-PROBE road a subscription's `id` is its
    /// CALLBACK name, and the row's `topic` must be the topic it registers on.
    ///
    /// Goes through the real probe reader (`declaration_from_probe`) rather than
    /// hand-building the row, because the defect was the two halves disagreeing
    /// about which field holds the topic: the reader carries it in
    /// `source_topic`, and the writer read `name`. Measured before the fix on
    /// `examples/esp32-c3-baremetal/rust/listener`: `topic = "on_chatter"`.
    #[test]
    fn a_probe_road_subscription_row_names_its_topic_not_its_callback() {
        let (_, _, declaration) = crate::leaf_entity_env::declaration_from_probe(
            r#"{"package":"listener","component":"listener","nodes":[{"id":"listener",
                "subscribers":[{"id":"on_chatter",
                  "unresolved_topic":{"value":"/chatter","kind":"absolute"},
                  "interface":{"package":"std_msgs","name":"msg/String","kind":"message"}}],
                "publishers":[{"id":"/echo",
                  "unresolved_topic":{"value":"/echo","kind":"absolute"},
                  "interface":{"package":"std_msgs","name":"msg/String","kind":"message"}}]}]}"#,
        )
        .unwrap();
        let mut inv = EntityInventory::new("metadata");
        inv.insert(ComponentEntities {
            pkg: "listener".into(),
            component: "listener".into(),
            class: "Listener".into(),
            declaration,
        });
        let desc = build(&base(&inv));
        let topics: Vec<(EndpointKind, &str)> = desc
            .endpoints
            .iter()
            .map(|e| (e.kind, e.topic.as_str()))
            .collect();
        assert!(
            topics.contains(&(EndpointKind::Subscription, "/chatter")),
            "{topics:?}"
        );
        assert!(
            topics.contains(&(EndpointKind::Publisher, "/echo")),
            "{topics:?}"
        );
        assert!(
            !topics.iter().any(|(_, t)| *t == "on_chatter"),
            "a callback name is not a topic: {topics:?}"
        );
    }

    /// Issue 1378 — the adapter answers with the DESCRIPTOR's rule, over rows a
    /// road with no descriptor can supply.
    #[test]
    fn declared_entities_price_their_transient_local_cache_queryables() {
        use nros_sizing_descriptor::Fact;
        let decl = |k: EntityKind, ty: &str, name: &str| {
            EntityDecl::bare(k, Some(ty.into()), Some(name.into()))
        };

        // The image issue 1378 was filed against: one action server, whose
        // `/status` publisher is TRANSIENT_LOCAL below the declaration.
        assert_eq!(
            transient_local_publishers_from_decls(&[decl(
                EntityKind::ActionServer,
                "example_interfaces/action/Fibonacci",
                "/fibonacci",
            )]),
            Fact::Stated(1),
        );

        // A service server publishes nothing, so it owes no cache slot. The two
        // terms are carried separately for exactly this reason.
        assert_eq!(
            transient_local_publishers_from_decls(&[decl(
                EntityKind::ServiceServer,
                "example_interfaces/srv/AddTwoInts",
                "/add",
            )]),
            Fact::Stated(0),
        );

        // A publisher that states no durability REFUSES: a count over the rows
        // that answered is not a bound on the row that did not.
        assert!(matches!(
            transient_local_publishers_from_decls(&[decl(
                EntityKind::Publisher,
                "std_msgs/msg/String",
                "/chatter",
            )]),
            Fact::Refused(_),
        ));

        // A stated one is counted or not, as stated.
        let tl = |d: QoSDurabilityPolicy| {
            let mut p = decl(EntityKind::Publisher, "std_msgs/msg/String", "/chatter");
            p.durability = Some(d);
            transient_local_publishers_from_decls(&[p])
        };
        assert_eq!(tl(QoSDurabilityPolicy::TransientLocal), Fact::Stated(1));
        assert_eq!(tl(QoSDurabilityPolicy::Volatile), Fact::Stated(0));

        // A component whose whole surface is timers declared it, and none of it
        // is a publisher: that is a measured ZERO, not a refusal. `Absent` here
        // would make the consumer warn about a number it has.
        assert_eq!(
            transient_local_publishers_from_decls(&[EntityDecl::bare(
                EntityKind::Timer,
                None,
                None
            )]),
            Fact::Stated(0),
        );

        // Nothing declared at all is the one case that IS `Absent`.
        assert_eq!(transient_local_publishers_from_decls(&[]), Fact::Absent);
    }

    /// Issue 1572 -- the declared road's BOUND. A silent publisher counts as
    /// transient-local; a stated volatile one costs nothing; a stated count is
    /// its own bound.
    #[test]
    fn declared_entities_bound_a_refused_transient_local_count_from_above() {
        let decl = |k: EntityKind, ty: &str, name: &str| {
            EntityDecl::bare(k, Some(ty.into()), Some(name.into()))
        };
        let with = |name: &str, d: QoSDurabilityPolicy| {
            let mut p = decl(EntityKind::Publisher, "std_msgs/msg/String", name);
            p.durability = Some(d);
            p
        };
        let silent = decl(EntityKind::Publisher, "std_msgs/msg/String", "/quiet");
        let rows = [
            with("/latched", QoSDurabilityPolicy::TransientLocal),
            with("/chatter", QoSDurabilityPolicy::Volatile),
            silent,
            decl(
                EntityKind::ServiceServer,
                "example_interfaces/srv/AddTwoInts",
                "/add",
            ),
        ];
        assert!(matches!(
            transient_local_publishers_from_decls(&rows),
            nros_sizing_descriptor::Fact::Refused(_)
        ));
        assert_eq!(transient_local_publishers_bound_from_decls(&rows), Some(2));
        assert_eq!(
            transient_local_publishers_bound_from_decls(&rows[..2]),
            Some(1),
            "a stated count is its own bound"
        );
        assert_eq!(
            transient_local_publishers_bound_from_decls(&[EntityDecl::bare(
                EntityKind::Timer,
                None,
                None
            )]),
            Some(0)
        );
        assert_eq!(transient_local_publishers_bound_from_decls(&[]), None);
    }

    /// phase-461 W3 -- the join W6.a's own header records as refusing on every
    /// in-tree image: a service row's `type` is the INTERFACE, and the bound
    /// belongs to the REQUEST. Now that codegen prices `_Request`, the row is
    /// STATED and `declared_service_request_bytes` in the zenoh build script
    /// has a number to derive from.
    #[test]
    fn a_service_row_joins_on_its_request_type_not_its_interface() {
        use nros_sizing_descriptor::Fact;
        let srv = EntityDecl::bare(
            EntityKind::ServiceServer,
            Some("tier4_system_msgs/srv/OperateMrm".into()),
            Some("/operate_mrm".into()),
        );
        let act = EntityDecl::bare(
            EntityKind::ActionServer,
            Some("example_interfaces/action/Fibonacci".into()),
            Some("/fibonacci".into()),
        );
        let inv = inventory(vec![srv, act]);
        let mut inputs = base(&inv);
        inputs.bounds = vec![
            // The INTERFACE spelling, which nothing prices and nothing should
            // read -- present here precisely so the assertion below is about
            // the join and not about an empty table.
            bounded("tier4_system_msgs/srv/OperateMrm", 9999),
            bounded("tier4_system_msgs/srv/OperateMrm_Request", 24),
            // phase-457 W1 (issue 1506) -- an action row is a MAXIMUM over the
            // three requests its queryables share one ring for, and the biggest
            // of them here is somebody else's type. Before W1 the row read 28.
            bounded("example_interfaces/action/Fibonacci_SendGoal_Request", 28),
            bounded("action_msgs/srv/CancelGoal_Request", 44),
            bounded("example_interfaces/action/Fibonacci_GetResult_Request", 20),
        ];
        let desc = build(&inputs);
        let row = |topic: &str| {
            desc.endpoints
                .iter()
                .find(|e| e.topic == topic)
                .unwrap_or_else(|| panic!("no row for {topic}"))
                .wire_bound_bytes()
        };
        assert_eq!(row("/operate_mrm"), Fact::Stated(24));
        assert_eq!(
            row("/fibonacci"),
            Fact::Stated(44),
            "the cancel queryable draws from the same ring, so the slot holds its request"
        );
    }

    /// phase-457 W1 (issue 1506) -- the reproduction that fails first: an action
    /// row whose `CancelGoal_Request` is unpriced REFUSES, rather than stating a
    /// maximum over the two members that answered.
    ///
    /// The direction matters. A maximum over a subset of a SHARED pool's
    /// population is an under-size, and an under-sized zenoh inbox slot drops
    /// the request as `TransportError::MessageTooLarge` — so the refusal is the
    /// only answer, and it names the member the reader has to price.
    #[test]
    fn an_action_row_refuses_when_one_of_its_three_requests_is_unpriced() {
        let inv = inventory(vec![EntityDecl::bare(
            EntityKind::ActionServer,
            Some("p/action/A".into()),
            Some("/a".into()),
        )]);
        let mut inputs = base(&inv);
        inputs.bounds = vec![
            bounded("p/action/A_SendGoal_Request", 36),
            bounded("p/action/A_GetResult_Request", 28),
            // `action_msgs/srv/CancelGoal_Request` deliberately absent.
        ];
        let desc = build(&inputs);
        let reason = desc.endpoints[0]
            .wire_bound_bytes()
            .refusal()
            .expect("an unpriced cancel request refuses the whole row")
            .to_string();
        assert!(
            reason.contains("action_msgs/srv/CancelGoal_Request"),
            "{reason}"
        );
    }

    /// Issue 1808 -- a CLIENT row also states the reply it receives, over the
    /// response types, and a server row states none (it receives no reply).
    /// An action client's is the largest of its three responses; one unpriced
    /// response refuses it, naming that response.
    #[test]
    fn a_client_row_states_its_reply_bound() {
        use nros_sizing_descriptor::Fact;
        let inv = inventory(vec![
            EntityDecl::bare(
                EntityKind::ServiceClient,
                Some("p/srv/S".into()),
                Some("/s".into()),
            ),
            EntityDecl::bare(
                EntityKind::ServiceServer,
                Some("p/srv/S".into()),
                Some("/t".into()),
            ),
            EntityDecl::bare(
                EntityKind::ActionClient,
                Some("p/action/A".into()),
                Some("/a".into()),
            ),
            EntityDecl::bare(
                EntityKind::ActionClient,
                Some("p/action/B".into()),
                Some("/b".into()),
            ),
        ]);
        let mut inputs = base(&inv);
        inputs.bounds = vec![
            bounded("p/srv/S_Request", 24),
            bounded("p/srv/S_Response", 300),
            bounded("p/action/A_SendGoal_Request", 36),
            bounded("p/action/A_SendGoal_Response", 28),
            bounded("p/action/A_GetResult_Request", 28),
            bounded("p/action/A_GetResult_Response", 512),
            bounded("action_msgs/srv/CancelGoal_Request", 44),
            bounded("action_msgs/srv/CancelGoal_Response", 96),
            bounded("p/action/B_SendGoal_Request", 36),
            bounded("p/action/B_SendGoal_Response", 28),
            bounded("p/action/B_GetResult_Request", 28),
            // `p/action/B_GetResult_Response` deliberately absent.
        ];
        let desc = build(&inputs);
        let row = |topic: &str| {
            desc.endpoints
                .iter()
                .find(|e| e.topic == topic)
                .unwrap_or_else(|| panic!("no row for {topic}"))
        };
        assert_eq!(row("/s").reply_bound_bytes(), Fact::Stated(300));
        assert_eq!(row("/s").wire_bound_bytes(), Fact::Stated(24));
        assert_eq!(row("/t").reply_bound_bytes(), Fact::Absent);
        assert_eq!(row("/a").reply_bound_bytes(), Fact::Stated(512));
        let reason = row("/b")
            .reply_bound_bytes()
            .refusal()
            .expect("an unpriced response refuses the reply bound")
            .to_string();
        assert!(reason.contains("p/action/B_GetResult_Response"), "{reason}");
        assert!(
            row("/b").wire_bound_bytes().get().is_some(),
            "a refused reply does not refuse the request beside it"
        );
    }

    /// GitHub #7603 follow-up -- a publisher on a companion topic states the
    /// frame its companion publisher sends (the type's bound plus the frame's
    /// overhead) and keeps its own bound; a subscription on one is priced at
    /// the bound plus the overhead, as before. One with no bound refuses the
    /// frame, and the row still marks the companion publisher.
    #[test]
    fn a_companion_publisher_row_states_its_frame() {
        let k = nros_orchestration_ir::e2e_companion::RECEIVE_OVERHEAD_BYTES;
        let carried = |kind, ty: &str, topic: &str| EntityDecl {
            companion_overhead: Some(k),
            durability: Some(
                nros_orchestration_ir::qos_override::QoSDurabilityPolicy::TransientLocal,
            ),
            ..EntityDecl::bare(kind, Some(ty.into()), Some(topic.into()))
        };
        let inv = inventory(vec![
            carried(EntityKind::Publisher, "p/msg/M", "/pub"),
            carried(EntityKind::Subscription, "p/msg/M", "/sub"),
            carried(EntityKind::Publisher, "p/msg/Open", "/open"),
            EntityDecl {
                durability: Some(
                    nros_orchestration_ir::qos_override::QoSDurabilityPolicy::Volatile,
                ),
                ..EntityDecl::bare(
                    EntityKind::Publisher,
                    Some("p/msg/M".into()),
                    Some("/plain".into()),
                )
            },
        ]);
        let mut inputs = base(&inv);
        inputs.bounds = vec![bounded("p/msg/M", 24)];
        let desc = build(&inputs);
        let row = |topic: &str| {
            desc.endpoints
                .iter()
                .find(|e| e.topic == topic)
                .unwrap_or_else(|| panic!("no row for {topic}"))
        };
        assert_eq!(
            row("/pub").wire_bound_bytes(),
            nros_sizing_descriptor::Fact::Stated(24)
        );
        assert_eq!(
            row("/pub").companion_frame_bytes(),
            nros_sizing_descriptor::Fact::Stated(24 + k)
        );
        assert!(row("/pub").opens_companion_publisher());
        assert_eq!(
            row("/sub").wire_bound_bytes(),
            nros_sizing_descriptor::Fact::Stated(24 + k)
        );
        assert!(!row("/sub").opens_companion_publisher());
        assert!(row("/open").opens_companion_publisher());
        assert!(row("/open").companion_frame_bytes().refusal().is_some());
        assert!(!row("/plain").opens_companion_publisher());
        // Two transient-local companion publishers, two caches each; the
        // volatile one none.
        assert_eq!(
            nros_sizing_descriptor::transient_local_publishers_bound(&desc),
            Some(4)
        );
    }

    /// A service whose REQUEST is unpriced still refuses, and the refusal names
    /// the request type rather than the interface -- which is where the reader
    /// has to go to fix it.
    #[test]
    fn an_unpriced_request_refuses_naming_the_request_type() {
        let inv = inventory(vec![EntityDecl::bare(
            EntityKind::ServiceServer,
            Some("p/srv/S".into()),
            Some("/s".into()),
        )]);
        let inputs = base(&inv);
        let desc = build(&inputs);
        let bound = desc.endpoints[0].wire_bound_bytes();
        let reason = bound.refusal().expect("an unpriced request refuses");
        assert!(reason.contains("p/srv/S_Request"), "{reason}");
    }

    fn bounded(ty: &str, rx: usize) -> (String, BoundState) {
        (ty.into(), BoundState::Bounded { tx: rx - 4, rx })
    }

    fn shaped(
        ty: &str,
        fields: usize,
        kinds: usize,
        nested_depth: usize,
    ) -> (String, Option<rosidl_codegen::schema_value::SchemaShape>) {
        (
            ty.into(),
            Some(rosidl_codegen::schema_value::SchemaShape {
                fields,
                kinds,
                nested_depth,
            }),
        )
    }

    /// The narrowing, asserted (phase-469).
    ///
    /// Both halves matter. Rust must stay its own answer, and C and C++ must
    /// land on ONE — that collapse is the information [`EntryLanguage`]
    /// carries over [`nros_lang::Language`], and a `From` that spread them
    /// apart would be a silently different registration table.
    #[test]
    fn the_registration_narrowing_folds_c_and_cpp_and_keeps_rust_apart() {
        assert_eq!(
            EntryLanguage::from(nros_lang::Language::Rust),
            EntryLanguage::Rust
        );
        assert_eq!(
            EntryLanguage::from(nros_lang::Language::C),
            EntryLanguage::CFamily
        );
        assert_eq!(
            EntryLanguage::from(nros_lang::Language::Cpp),
            EntryLanguage::CFamily
        );
        // Every language in the enumeration has an answer — the `From` is
        // total, so a new variant is a compile error there rather than a
        // registration path nobody chose.
        assert_eq!(
            nros_lang::Language::ALL
                .iter()
                .filter(|l| EntryLanguage::from(**l) == EntryLanguage::CFamily)
                .count(),
            2
        );
    }

    /// A Zephyr board that states no heap (the rest-of-RAM default on a board
    /// without an MMU). The descriptor refuses the heap with the reason that
    /// names `just mem-report`, and the RAM floor read from it never prints a
    /// bare sum: the heap is named as not counted. Through the producer, not a
    /// hand-built descriptor, so a change to either half fails here.
    #[test]
    fn an_unstated_zephyr_heap_is_refused_and_named_in_the_ram_floor() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let d = build(&DescriptorInputs {
            heap_budget_bytes: None,
            ..base(&inv)
        });
        let nros_sizing_descriptor::Fact::Refused(why) = d.target.heap_budget_bytes() else {
            panic!("an unstated heap must be refused, not stated or absent");
        };
        assert_eq!(why, HEAP_UNSTATED_REASON);
        for needle in [
            "the RAM the link leaves free",
            "floor is fixed at configure",
            "size at link",
            "`just mem-report <elf>`",
        ] {
            assert!(why.contains(needle), "{needle:?} missing from {why:?}");
        }
        let floor = nros_sizing_descriptor::stated_ram_floor(&d);
        assert!(floor.parts.iter().all(|(what, _)| *what != "heap"));
        assert_eq!(
            floor.unstated,
            vec![("heap", HEAP_UNSTATED_REASON.to_string())]
        );
        assert!(
            floor.describe().contains("not counted: heap ("),
            "{}",
            floor.describe()
        );
    }

    /// GitHub #7030 -- the `[[endpoint]]` table holds one row per ENDPOINT,
    /// because its consumers count rows: a transient-local publisher the
    /// contract says is created twice is two cache queryables. A probe records
    /// one row per creation, so the counted contract row must read the same.
    #[test]
    fn a_counted_row_is_one_endpoint_row_per_creation() {
        let tl_pub = |count: u32| {
            let mut e = crate::entity_inventory::EntityDecl::bare(
                EntityKind::Publisher,
                Some("std_msgs/msg/String".into()),
                Some("/latched".into()),
            );
            e.durability = Some(QoSDurabilityPolicy::TransientLocal);
            e.cardinality = Some(crate::entity_inventory::DeclaredCardinality {
                created: nros_sizing_descriptor::Created::Init,
                count,
            });
            e
        };
        let one = inventory(vec![tl_pub(1)]);
        let two = inventory(vec![tl_pub(2)]);
        let (d1, d2) = (build(&base(&one)), build(&base(&two)));
        assert_eq!(d2.endpoints.len(), d1.endpoints.len() + 1);
        assert_eq!(
            nros_sizing_descriptor::transient_local_publishers(&d2).stated(),
            Some(
                &(nros_sizing_descriptor::transient_local_publishers(&d1)
                    .stated()
                    .copied()
                    .expect("stated")
                    + 1)
            )
        );
    }

    fn base<'a>(inv: &'a EntityInventory) -> DescriptorInputs<'a> {
        DescriptorInputs {
            entry: "talker".into(),
            inventory: Some(inv),
            bounds: vec![bounded("std_msgs/msg/String", 1170)],
            schema_shapes: vec![shaped("std_msgs/msg/String", 1, 1, 1)],
            bounds_error: None,
            target_triple: Some("thumbv7em-none-eabihf".into()),
            host_build: false,
            heap_budget_bytes: Some(65536),
            // The DEFAULT for these tests is "this image says nothing about
            // parameters", which is the state almost every image is in. Tests
            // about `[params]` supply their own, so the rest of the file keeps
            // asserting a descriptor whose `[params]` is empty -- which is the
            // byte-identity control (issue 1408).
            params: None,
            // And no bringup read, so `[params] store` stays ABSENT too.
            infra: None,
            infra_families: None,
            language: Some(EntryLanguage::Rust),
            backend_schema: Some(BackendSchema::Schemaless),
            backend_dispatch: Some(BackendDispatch::InPlace),
            rmw: Some("zenoh".into()),
            horizon: None,
        }
    }

    /// The same image, as the MODEL-only road can describe it (phase-454 W14).
    ///
    /// Built by SUBTRACTION from [`base`] rather than spelled independently, so
    /// a new input the leaf road gains cannot be silently absent here: the two
    /// producers differ by exactly the fields named below.
    fn model_only<'a>(inv: &'a EntityInventory) -> DescriptorInputs<'a> {
        let horizon = ModelHorizon::new("a workspace cargo image");
        DescriptorInputs {
            bounds: Vec::new(),
            schema_shapes: Vec::new(),
            bounds_error: Some(horizon.bound_inventory()),
            language: None,
            // phase-457 W3 -- the BACKEND halves are NOT subtracted, because
            // `write_for_model` supplies them: they are a function of `rmw`
            // alone, which that road has. The two producers now differ by the
            // LANGUAGE and the leaf's three inventories, and nothing else.
            horizon: Some(horizon),
            ..base(inv)
        }
    }

    /// The model road as it runs since phase-457-payload W2: handed the bound
    /// tables its closure registered. Differs from [`base`] by the language and
    /// the horizon ONLY, which is what issue 1393's closure claims.
    fn model_with_tables<'a>(inv: &'a EntityInventory) -> DescriptorInputs<'a> {
        let b = base(inv);
        DescriptorInputs {
            bounds: b.bounds,
            schema_shapes: b.schema_shapes,
            bounds_error: None,
            ..model_only(inv)
        }
    }

    /// Issue 1594 -- the MODEL road states `in_place` for a subscription the
    /// probe OBSERVED registering in place, once the observation is joined.
    /// Before the join the same row refuses, naming the issue; the row with
    /// `in_place: false` falls to the buffered rows (and, with no entry
    /// language on this road, refuses there instead of guessing one).
    #[test]
    fn the_model_road_states_in_place_once_the_probe_observation_is_joined() {
        let model = ros_launch_manifest_model::SystemModel::from_yaml_str(
            "meta:\n  version: 1\nstructure:\n  nodes:\n    /listener:\n      scope: \
             system.launch.xml\n      pkg: demo\n      exec: listener\n      node_name: \
             listener\n  topics:\n    /chatter:\n      type: std_msgs/msg/String\n      sub:\n      \
             - /listener/ep\ncontracts:\n  sub_endpoints:\n    /listener/ep:\n      qos:\n        \
             history: keep_last\n        depth: 1\n",
        )
        .unwrap();
        let inv = EntityInventory::from_model(
            "model",
            &nros_orchestration_ir::overlay::LoadedModel::bare(model.clone()),
        )
        .unwrap();
        let path =
            |inv: &EntityInventory| build(&model_with_tables(inv)).endpoints[0].registration_path();

        let before = path(&inv);
        assert!(
            before
                .refusal()
                .is_some_and(|r| r.contains(UNOBSERVED_ON_MODEL_ROAD_ISSUE)),
            "{before:?}"
        );

        let probe_with = |obs: bool| {
            let mut p = EntityInventory::new("source-metadata");
            p.insert(ComponentEntities {
                pkg: "demo".into(),
                component: "listener".into(),
                class: "listener".into(),
                declaration: Declaration::Stated(vec![EntityDecl {
                    source_topic: Some("/chatter".into()),
                    in_place_capable: Some(obs),
                    ..EntityDecl::bare(
                        EntityKind::Subscription,
                        Some("std_msgs/msg/String".into()),
                        Some("on_chatter".into()),
                    )
                }]),
            });
            p
        };
        let observed = crate::contract_join::observe_registrations(
            &inv,
            &probe_with(true),
            &nros_orchestration_ir::overlay::LoadedModel::bare(model.clone()),
        );
        assert_eq!(
            path(&observed.inventory).stated(),
            Some(&RegistrationPath::InPlace)
        );
        let buffered = crate::contract_join::observe_registrations(
            &inv,
            &probe_with(false),
            &nros_orchestration_ir::overlay::LoadedModel::bare(model.clone()),
        );
        assert!(path(&buffered.inventory).refusal().is_some());
    }

    #[test]
    fn a_declared_subscription_prices_its_region_at_the_target_pointer_width() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let d = build(&base(&inv));
        let ep = &d.endpoints[0];
        assert_eq!(ep.depth().stated(), Some(&10));
        assert_eq!(ep.wire_bound_bytes().stated(), Some(&1170));
        // thumbv7em: 4-byte length word, not the 8 a host build script would
        // have measured (RFC-0100 D1, phase-118-E).
        assert_eq!(d.target.pointer_bytes().stated(), Some(&4));
        assert_eq!(ep.storage_bytes().stated(), Some(&(11 * 1170 + 11 * 4)));
        // phase-454 W5 — zenoh dispatches IN PLACE, measured, so a Rust typed
        // registration on it is that row and not the schemaless one issue
        // 1319's table assigned it.
        assert_eq!(
            ep.registration_path().stated(),
            Some(&RegistrationPath::InPlace)
        );
        assert_eq!(d.meta.status, Status::Derived);
    }

    /// The dispatch axis decides, and it decides BEFORE the schema question —
    /// the same order the executor's one consulting site asks them in. Since
    /// phase-456 W8 it also decides BEFORE the language, because the C
    /// registration path consults the same capability.
    #[test]
    fn the_registration_path_reads_dispatch_before_schema() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        for (schema, dispatch, want) in [
            (
                BackendSchema::Schemaless,
                BackendDispatch::InPlace,
                RegistrationPath::InPlace,
            ),
            (
                BackendSchema::Descriptors,
                BackendDispatch::InPlace,
                RegistrationPath::InPlace,
            ),
            (
                BackendSchema::Schemaless,
                BackendDispatch::Buffered,
                RegistrationPath::Unbounded,
            ),
            (
                BackendSchema::Descriptors,
                BackendDispatch::Buffered,
                RegistrationPath::TypedBound,
            ),
        ] {
            let mut i = base(&inv);
            i.backend_schema = Some(schema);
            i.backend_dispatch = Some(dispatch);
            let d = build(&i);
            assert_eq!(
                d.endpoints[0].registration_path().stated(),
                Some(&want),
                "{schema:?} + {dispatch:?}"
            );
        }
        // phase-456 W8 — a C/C++ entry reaches the in-place row when the
        // backend dispatches in place, like a Rust one.
        let mut i = base(&inv);
        i.language = Some(EntryLanguage::CFamily);
        i.backend_dispatch = Some(BackendDispatch::InPlace);
        assert_eq!(
            build(&i).endpoints[0].registration_path().stated(),
            Some(&RegistrationPath::InPlace)
        );
        // Issue 1648 — but its BUFFERED row is no longer credited from the
        // language. Unobserved, a C/C++ registration on a buffering schemaless
        // backend REFUSES: a hint-less site claims `RX_BUF` (issue 1319), so
        // "C/C++ => typed_bound" would under-size it.
        let mut i = base(&inv);
        i.language = Some(EntryLanguage::CFamily);
        i.backend_dispatch = Some(BackendDispatch::Buffered);
        let path = build(&i).endpoints[0].registration_path();
        assert!(
            path.refusal().is_some_and(|r| !r.contains("issue 1648")),
            "{path:?}"
        );
        // ...and the OBSERVATION decides it, both ways, whatever the language.
        for (row, want) in [
            (
                ObservedBufferedRow::TypedBound,
                RegistrationPath::TypedBound,
            ),
            (ObservedBufferedRow::Unbounded, RegistrationPath::Unbounded),
        ] {
            let mut observed = sub("std_msgs/msg/String", "/chatter", Some(10));
            observed.observed_buffered_row = Some(row);
            let inv = inventory(vec![observed]);
            for language in [EntryLanguage::CFamily, EntryLanguage::Rust] {
                let mut i = base(&inv);
                i.language = Some(language);
                i.backend_dispatch = Some(BackendDispatch::Buffered);
                assert_eq!(
                    build(&i).endpoints[0].registration_path().stated(),
                    Some(&want),
                    "{language:?} observed {row:?}"
                );
            }
        }
    }

    /// An unknown backend refuses BOTH halves and says so by name — the same
    /// rule as the schema half, because a guessed dispatch is worth a whole
    /// receive region per subscription in either direction.
    #[test]
    fn an_unknown_dispatch_refuses_the_registration_path_by_name() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let mut i = base(&inv);
        i.backend_dispatch = None;
        let d = build(&i);
        let path = d.endpoints[0].registration_path();
        let r = path.refusal().unwrap();
        assert!(r.contains("dispatches in place"), "{r}");
        assert!(r.contains("zenoh"), "{r}");
    }

    /// The name-keyed halves must agree about every backend this writer knows:
    /// a name that answers one and not the other refuses the whole path, which
    /// is a silent loss of the saving rather than a wrong number.
    #[test]
    fn every_known_backend_answers_both_halves() {
        for rmw in ["cyclonedds", "cyclone", "zenoh", "xrce"] {
            assert!(
                backend_schema(rmw).is_some() && backend_dispatch(rmw).is_some(),
                "backend `{rmw}` answers only one half of the registration path"
            );
        }
        assert!(backend_schema("uorb").is_none());
        assert!(backend_dispatch("uorb").is_none());
    }

    #[test]
    fn the_same_image_on_a_64_bit_board_prices_the_length_word_wider() {
        // The number `[target]` exists to move. Same declarations, same bound,
        // different board -- and a host build script would have answered the
        // host's width for both.
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let mut i = base(&inv);
        i.target_triple = Some("aarch64-unknown-linux-gnu".into());
        let d = build(&i);
        assert_eq!(d.target.pointer_bytes().stated(), Some(&8));
        assert_eq!(
            d.endpoints[0].storage_bytes().stated(),
            Some(&(11 * 1170 + 11 * 8))
        );
    }

    #[test]
    fn keep_all_refuses_depth_and_storage_and_degrades_nothing_else() {
        let mut ka = sub("sensor_msgs/msg/Image", "/image", Some(1));
        ka.history = Some(QoSHistoryPolicy::KeepAll);
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10)), ka]);
        let mut i = base(&inv);
        i.bounds.push(bounded("sensor_msgs/msg/Image", 4096));
        let d = build(&i);

        let image = d.endpoints.iter().find(|e| e.topic == "/image").unwrap();
        assert!(image.depth().refusal().unwrap().contains("keep_all"));
        assert!(image.storage_bytes().refusal().is_some());
        // Untouched: its own history and bound, the other endpoint, the image's
        // type table.
        assert_eq!(image.history().stated(), Some(&History::KeepAll));
        assert_eq!(image.wire_bound_bytes().stated(), Some(&4096));
        let chatter = d.endpoints.iter().find(|e| e.topic == "/chatter").unwrap();
        assert_eq!(
            chatter.storage_bytes().stated(),
            Some(&(11 * 1170 + 11 * 4))
        );
        assert_eq!(d.types.distinct_count().stated(), Some(&2));
    }

    /// phase-454 W6.c — the three `[types]` sub-fields W4 refused are STATED,
    /// and each is the max over the image's types of its own column.
    #[test]
    fn the_type_table_states_the_schema_shape_as_a_per_field_maximum() {
        let inv = inventory(vec![
            sub("std_msgs/msg/String", "/chatter", Some(10)),
            sub("sensor_msgs/msg/Image", "/image", Some(4)),
        ]);
        let mut i = base(&inv);
        i.bounds.push(bounded("sensor_msgs/msg/Image", 4096));
        // The wide type and the deep type are different types, which is the
        // whole reason the maximum is taken per column.
        i.schema_shapes = vec![
            shaped("std_msgs/msg/String", 7, 7, 1),
            shaped("sensor_msgs/msg/Image", 2, 9, 4),
        ];
        let d = build(&i);
        assert_eq!(d.types.distinct_count().stated(), Some(&2));
        assert_eq!(d.types.max_fields().stated(), Some(&7), "from String");
        assert_eq!(d.types.max_kinds().stated(), Some(&9), "from Image");
        assert_eq!(d.types.max_nested_depth().stated(), Some(&4), "from Image");
    }

    /// A type with no recorded shape REFUSES all three and NAMES itself.
    ///
    /// The alternative — a maximum over the types that do have one — is a
    /// smaller number that reads exactly like the right one, and it would
    /// under-size the descriptor builder's stack arrays silently. `distinct_count`
    /// is untouched, because refusal is per FIELD (RFC-0100 D6).
    #[test]
    fn a_type_with_no_recorded_shape_refuses_the_maximum_and_names_itself() {
        let inv = inventory(vec![
            sub("std_msgs/msg/String", "/chatter", Some(10)),
            sub("sensor_msgs/msg/Image", "/image", Some(4)),
        ]);
        let mut i = base(&inv);
        i.bounds.push(bounded("sensor_msgs/msg/Image", 4096));
        i.schema_shapes = vec![
            shaped("std_msgs/msg/String", 7, 7, 1),
            // Codegen could not build this one's schema.
            ("sensor_msgs/msg/Image".into(), None),
        ];
        let d = build(&i);
        assert_eq!(d.types.distinct_count().stated(), Some(&2));
        for f in [
            d.types.max_fields().refusal(),
            d.types.max_kinds().refusal(),
            d.types.max_nested_depth().refusal(),
        ] {
            let why = f.expect("refused, not stated");
            assert!(why.contains("sensor_msgs/msg/Image"), "{why}");
            assert!(
                !why.contains("W6.c"),
                "the wave is landed; name the type: {why}"
            );
        }
    }

    /// phase-457 W1 -- a SERVICE row's schema shape comes from its two member
    /// messages, never from its interface name.
    ///
    /// The reproduction that fails first: before this wave the join used
    /// `pkg/srv/Name`, which codegen prices under no circumstances, so all three
    /// maxima were refused on every service image — with a reason that told the
    /// reader to run `nros sync`, a remedy that could not work.
    #[test]
    fn a_service_row_takes_its_shape_from_both_member_messages() {
        let inv = inventory(vec![EntityDecl::bare(
            EntityKind::ServiceServer,
            Some("p/srv/S".into()),
            Some("/s".into()),
        )]);
        let mut i = base(&inv);
        i.bounds = vec![bounded("p/srv/S_Request", 24)];
        i.schema_shapes = vec![
            // The interface name, which nothing should read.
            shaped("p/srv/S", 99, 99, 99),
            shaped("p/srv/S_Request", 4, 4, 1),
            // The REPLY is registered too, and here it is the deeper of the two.
            shaped("p/srv/S_Response", 3, 6, 3),
        ];
        let d = build(&i);
        assert_eq!(d.types.max_fields().stated(), Some(&4), "from the request");
        assert_eq!(d.types.max_kinds().stated(), Some(&6), "from the reply");
        assert_eq!(
            d.types.max_nested_depth().stated(),
            Some(&3),
            "from the reply"
        );
    }

    /// phase-457 W1 -- an ACTION row's shape covers the eleven types its
    /// registration puts a descriptor in the image for.
    ///
    /// Measured on `examples/linux/rust/action-server`, the DEEPEST of those is
    /// never one of the action's own: `action_msgs/srv/CancelGoal_Response` has
    /// 11 kinds and `GoalStatusArray` nests 6 deep, against 7 and 3 for the
    /// envelopes. So a maximum over the action's own members alone is an
    /// under-size, in the direction that fails type registration at boot.
    #[test]
    fn an_action_row_takes_its_shape_from_the_protocol_types_too() {
        let inv = inventory(vec![EntityDecl::bare(
            EntityKind::ActionServer,
            Some("p/action/A".into()),
            Some("/a".into()),
        )]);
        let mut i = base(&inv);
        i.bounds = vec![
            bounded("p/action/A_SendGoal_Request", 36),
            bounded("p/action/A_GetResult_Request", 28),
            bounded("action_msgs/srv/CancelGoal_Request", 44),
        ];
        let own = [
            "_SendGoal_Request",
            "_SendGoal_Response",
            "_GetResult_Request",
            "_GetResult_Response",
            "_FeedbackMessage",
            "_Goal",
            "_Result",
            "_Feedback",
        ];
        i.schema_shapes = own
            .iter()
            .map(|s| shaped(&format!("p/action/A{s}"), 4, 7, 3))
            .chain([
                shaped("action_msgs/srv/CancelGoal_Request", 3, 9, 4),
                shaped("action_msgs/srv/CancelGoal_Response", 4, 11, 5),
                shaped("action_msgs/msg/GoalStatusArray", 1, 10, 6),
            ])
            .collect();
        let d = build(&i);
        assert_eq!(d.types.max_fields().stated(), Some(&4));
        assert_eq!(
            d.types.max_kinds().stated(),
            Some(&11),
            "from CancelGoal_Response, which no envelope reaches"
        );
        assert_eq!(
            d.types.max_nested_depth().stated(),
            Some(&6),
            "from GoalStatusArray, the status publisher's type (issue 1378)"
        );

        // And a missing protocol shape refuses rather than quietly reporting the
        // envelopes' maximum.
        i.schema_shapes
            .retain(|(n, _)| n != "action_msgs/msg/GoalStatusArray");
        let why = build(&i)
            .types
            .max_nested_depth()
            .refusal()
            .expect("an unshaped registered type refuses")
            .to_string();
        assert!(why.contains("action_msgs/msg/GoalStatusArray"), "{why}");
    }

    /// #5410 -- the node-interface types the executor registers join the
    /// maximum. A listener of a one-field type with the parameter services and
    /// `/rosout` on was stated `max_fields = 1`, and on Cyclone every
    /// `rcl_interfaces` descriptor then failed to build at boot.
    #[test]
    fn the_node_interface_types_join_the_maximum() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let mut i = base(&inv);
        i.infra_families = Some(nros_sizing_descriptor::InfraFamilies::ParamRosoutClock);
        let mut shapes = vec![shaped("std_msgs/msg/String", 1, 1, 1)];
        for ty in infra_registered_types(i.infra_families) {
            shapes.push(shaped(&ty, 2, 3, 1));
        }
        // The widest and the deepest are node-interface types, not the app's.
        shapes.retain(|(n, _)| {
            n != "rcl_interfaces/srv/GetParameters_Response" && n != "rcl_interfaces/msg/Log"
        });
        shapes.push(shaped(
            "rcl_interfaces/srv/GetParameters_Response",
            9,
            12,
            3,
        ));
        shapes.push(shaped("rcl_interfaces/msg/Log", 7, 5, 2));
        i.schema_shapes = shapes;
        let d = build(&i);
        assert_eq!(
            d.types.distinct_count().stated(),
            Some(&1),
            "the declared interfaces"
        );
        assert_eq!(d.types.max_fields().stated(), Some(&9));
        assert_eq!(d.types.max_kinds().stated(), Some(&12));
        assert_eq!(d.types.max_nested_depth().stated(), Some(&3));
    }

    /// #5410 -- a node-interface type whose package this tree has no table for
    /// refuses the maximum, so Cyclone keeps its default builder size, rather
    /// than stating the app types' smaller one.
    #[test]
    fn a_node_interface_type_with_no_shape_refuses_the_maximum() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let mut i = base(&inv);
        i.infra_families = Some(nros_sizing_descriptor::InfraFamilies::ParamRosout);
        i.schema_shapes = vec![shaped("std_msgs/msg/String", 1, 1, 1)];
        let d = build(&i);
        let why = d
            .types
            .max_fields()
            .refusal()
            .expect("refused, not stated")
            .to_string();
        assert!(why.contains("rcl_interfaces/msg/Log"), "{why}");
        assert!(
            why.contains("rcl_interfaces/srv/GetParameters_Request"),
            "{why}"
        );
        assert!(d.types.max_kinds().refusal().is_some());
        assert!(d.types.max_nested_depth().refusal().is_some());
        let env = WrittenDescriptor {
            path: std::path::PathBuf::from("x.toml"),
            desc: d,
        }
        .cyclonedds_env();
        assert!(
            !env.contains_key("NROS_CYCLONEDDS_MAX_FIELDS"),
            "a refused maximum emits no row: {env:?}"
        );
    }

    /// The families a bringup does not build add no type, and an image whose
    /// producer read no bringup adds none.
    #[test]
    fn only_the_families_an_image_builds_add_types() {
        use nros_sizing_descriptor::InfraFamilies as F;
        assert!(infra_registered_types(None).is_empty());
        assert!(infra_registered_types(Some(F::None)).is_empty());
        assert_eq!(
            infra_registered_types(Some(F::Clock)),
            ["rosgraph_msgs/msg/Clock"]
        );
        assert_eq!(
            infra_registered_types(Some(F::Rosout)),
            ["rcl_interfaces/msg/Log"]
        );
        let param = infra_registered_types(Some(F::Param));
        assert_eq!(
            param.len(),
            13,
            "six services' two halves and ParameterEvent: {param:?}"
        );
        assert!(
            param.iter().all(|t| !t.ends_with("/srv/GetParameters")),
            "{param:?}"
        );
        let lifecycle = infra_registered_types(Some(F::Lifecycle));
        assert!(lifecycle.contains(&"lifecycle_msgs/msg/TransitionEvent".to_string()));
    }

    /// The `[env]` projection carries only what the descriptor STATES.
    ///
    /// A refused fact emitting a row would be a silent default wearing a
    /// derived number's clothes — the exact shape D6 forbids, one transport over.
    #[test]
    fn the_cyclonedds_env_projection_omits_a_refused_fact() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let mut i = base(&inv);
        i.schema_shapes = vec![shaped("std_msgs/msg/String", 3, 5, 2)];
        let full = WrittenDescriptor {
            path: std::path::PathBuf::from("x.toml"),
            desc: build(&i),
        };
        let env = full.cyclonedds_env();
        assert_eq!(
            env.get("NROS_CYCLONEDDS_MAX_FIELDS").map(String::as_str),
            Some("3")
        );
        assert_eq!(
            env.get("NROS_CYCLONEDDS_MAX_KINDS").map(String::as_str),
            Some("5")
        );
        assert_eq!(
            env.get("NROS_CYCLONEDDS_MAX_NESTED_DEPTH")
                .map(String::as_str),
            Some("2")
        );
        assert_eq!(
            env.get("NROS_CYCLONEDDS_HEAP_BUDGET_BYTES")
                .map(String::as_str),
            Some("65536")
        );
        // The knob with the OTHER writer is never emitted here -- one knob, one
        // writer, or the two disagree about precedence.
        assert!(!env.contains_key("NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES"));

        // Now refuse the shape and the heap, and watch the rows disappear
        // rather than turn into zeros.
        i.schema_shapes = vec![("std_msgs/msg/String".into(), None)];
        i.heap_budget_bytes = None;
        let bare = WrittenDescriptor {
            path: std::path::PathBuf::from("x.toml"),
            desc: build(&i),
        };
        assert!(
            bare.cyclonedds_env().is_empty(),
            "a consumer with no declaration keeps its own default: {:?}",
            bare.cyclonedds_env()
        );
    }

    #[test]
    fn an_unknown_triple_refuses_the_target_rather_than_guessing() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let mut i = base(&inv);
        i.target_triple = Some("mos6502-unknown-none".into());
        let d = build(&i);
        assert!(d.target.pointer_bytes().stated().is_none());
        assert!(
            d.target
                .pointer_bytes()
                .refusal()
                .unwrap()
                .contains("mos6502")
        );
        // And the storage field that depends on it goes with it -- per field,
        // and the wire bound beside it survives.
        assert!(d.endpoints[0].storage_bytes().refusal().is_some());
        assert_eq!(d.endpoints[0].wire_bound_bytes().stated(), Some(&1170));
    }

    #[test]
    fn an_unpriced_type_refuses_its_bound_by_name() {
        let inv = inventory(vec![sub("demo_msgs/msg/Mystery", "/m", Some(1))]);
        let d = build(&base(&inv));
        let bound = d.endpoints[0].wire_bound_bytes();
        let r = bound.refusal().unwrap();
        assert!(r.contains("demo_msgs/msg/Mystery"), "{r}");
        assert!(r.contains("nros configure"), "{r}");
    }

    /// phase-519 W3b -- a subscription's declared arrival rate reaches its row
    /// in millihertz, survives a render/parse round trip, and is ABSENT on a
    /// row that declared none and on a publisher (negative controls).
    #[test]
    fn a_declared_arrival_curve_reaches_the_subscription_row_and_nothing_else() {
        let rate = crate::queue_depth::RateMilliHz::from_hz(12.5);
        let mut paced = sub("std_msgs/msg/String", "/paced", Some(1));
        paced.arrival_rate = rate;
        let plain = sub("std_msgs/msg/String", "/plain", Some(1));
        let mut publisher = EntityDecl::bare(
            EntityKind::Publisher,
            Some("std_msgs/msg/String".into()),
            Some("/out".into()),
        );
        publisher.arrival_rate = rate;
        let inv = inventory(vec![paced, plain, publisher]);
        let d = build(&base(&inv));
        let row = |topic: &str| {
            d.endpoints
                .iter()
                .find(|e| e.topic == topic)
                .unwrap_or_else(|| panic!("no row for {topic}"))
        };
        assert_eq!(row("/paced").arrival_rate_mhz().stated(), Some(&12_500));
        assert!(matches!(
            row("/plain").arrival_rate_mhz(),
            nros_sizing_descriptor::Fact::Absent
        ));
        assert!(matches!(
            row("/out").arrival_rate_mhz(),
            nros_sizing_descriptor::Fact::Absent
        ));
        let text = nros_sizing_descriptor::render(&d);
        assert!(text.contains("arrival_rate_mhz = 12500"), "{text}");
        let back = nros_sizing_descriptor::parse(&text, std::path::Path::new("t.toml")).unwrap();
        let paced_back = back.endpoints.iter().find(|e| e.topic == "/paced").unwrap();
        assert_eq!(paced_back.arrival_rate_mhz().stated(), Some(&12_500));
    }

    /// phase-519 W3b -- a row the contract join could not attribute refuses
    /// its arrival curve with the other contract facts, rather than stating one.
    #[test]
    fn an_unattributed_subscription_refuses_its_ingress() {
        let mut d = sub("std_msgs/msg/String", "/x", Some(1));
        d.arrival_rate = crate::queue_depth::RateMilliHz::from_hz(10.0);
        d.contract_refusal = Some("not attributed".into());
        let desc = build(&base(&inventory(vec![d])));
        assert_eq!(
            desc.endpoints[0].arrival_rate_mhz().refusal(),
            Some("not attributed")
        );
    }

    #[test]
    fn an_undeclared_depth_refuses_the_region_and_is_counted() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", None)]);
        let d = build(&base(&inv));
        assert!(d.endpoints[0].depth().stated().is_none());
        assert!(d.endpoints[0].storage_bytes().refusal().is_some());
        // The row DID state a history, so it is not "undeclared" in the
        // whole-row sense -- the per-policy answer is the column, which is what
        // a table transport buys over a scalar.
        assert_eq!(d.meta.undeclared_endpoints().stated(), Some(&0));
    }

    #[test]
    fn a_refused_inventory_says_so_and_does_not_report_zero_endpoints() {
        let mut i = DescriptorInputs {
            entry: "talker".into(),
            ..Default::default()
        };
        i.host_build = true;
        let d = build(&i);
        assert_eq!(d.meta.status, Status::Refused);
        assert_eq!(d.meta.basis, Basis::Closure);
        // The load-bearing distinction: "no endpoints" and "no idea" are not the
        // same statement, and a 0 here would have said the first.
        assert!(d.meta.undeclared_endpoints().stated().is_none());
        assert!(
            d.meta
                .undeclared_endpoints()
                .refusal()
                .unwrap()
                .contains("absence is not zero")
        );
    }

    #[test]
    fn an_unknown_backend_refuses_the_registration_path() {
        // Issue 1319's fact. Guessing it is worth 1,848 bytes per subscription
        // in the UNDER direction, so an image whose backend is not known must
        // not get a path.
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let mut i = base(&inv);
        // BOTH halves, which is what an unknown `rmw` really gives: they are two
        // reads of one name (`backend_schema` / `backend_dispatch`), so a
        // configuration with one and not the other is not an input any producer
        // can hand this code. phase-457 W3 made that matter -- clearing only the
        // SCHEMA leaves the in-place row perfectly answerable, because that row
        // is the dispatch axis plus the endpoint's own observation and the schema
        // takes no part in it.
        i.backend_schema = None;
        i.backend_dispatch = None;
        let d = build(&i);
        let path = d.endpoints[0].registration_path();
        let r = path.refusal().unwrap();
        assert!(!r.contains("1319"), "no tracker id in user text: {r}");
        assert_eq!(d.meta.status, Status::Partial);
    }

    #[test]
    fn the_render_of_a_built_descriptor_parses_back_identically() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let d = build(&base(&inv));
        let text = nros_sizing_descriptor::render(&d);
        let back = nros_sizing_descriptor::parse(&text, std::path::Path::new("t.toml")).unwrap();
        assert_eq!(back, d);
    }

    #[test]
    fn nothing_here_floors_a_demand() {
        // RFC-0100 D7 / issues 1015 + 1033. An image that declares no endpoint
        // publishes zero distinct types, and the consumer whose pool is illegal
        // at zero floors it at ITS pool.
        let inv = inventory(vec![]);
        let d = build(&base(&inv));
        assert_eq!(d.types.distinct_count().stated(), Some(&0));
        assert_eq!(d.meta.undeclared_endpoints().stated(), Some(&0));
        // phase-454 W6.d/W6.e — and the same for the count uORB's push-wake
        // pool and cffi's slot pool both read. Zero subscriptions IS zero
        // demand; `_nros_c_array_pool_floor` raises it where the storage
        // refuses zero, and `[T; 0]` keeps it where the storage does not.
        assert_eq!(d.image.subscriber_count().stated(), Some(&0));
    }

    #[test]
    fn the_image_counts_come_from_the_derivation_and_not_from_the_rows() {
        // phase-454 W6.e. The subscriber count is `max_subscribers`, which is
        // declared subscriptions PLUS the feedback subscription each action
        // client opens -- so it is NOT the number of `kind = "subscription"`
        // rows, and an image with an action client proves the difference.
        let mut ac = EntityDecl::bare(
            EntityKind::ActionClient,
            Some("test_msgs/action/Fibonacci".into()),
            Some("/fib".into()),
        );
        ac.history = Some(QoSHistoryPolicy::KeepLast);
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10)), ac]);
        let d = build(&base(&inv));
        let subs = d
            .endpoints
            .iter()
            .filter(|e| e.kind == EndpointKind::Subscription)
            .count();
        assert_eq!(subs, 1, "one row says `subscription`");
        // ...and the session opens two slots. A consumer that counted rows and
        // multiplied would need a third mirror of a multiplier that already has
        // two, in a build script no gate scans.
        assert_eq!(d.image.subscriber_count().stated(), Some(&2));
        assert_eq!(d.image.node_count().stated(), Some(&1));
        // Issue 1577 — the ENTITY counts the executor arena sums are the other
        // reading of the same image: one subscription, one action client, and
        // the action client's feedback slot counted nowhere a second time.
        // Reading `subscriber_count` as the subscription count would price that
        // action client twice.
        assert_eq!(d.image.subscription_entities().stated(), Some(&1));
        assert_eq!(d.image.action_client_entities().stated(), Some(&1));
        assert_eq!(d.image.timer_entities().stated(), Some(&0));
        assert_eq!(d.image.service_server_entities().stated(), Some(&0));
        assert_eq!(d.image.action_server_entities().stated(), Some(&0));
        // Issue 0810 — the two kinds the five-kind model priced at zero are
        // STATED too, so a consumer can tell "none" from "not counted".
        assert_eq!(d.image.service_client_entities().stated(), Some(&0));
        assert_eq!(d.image.guard_condition_entities().stated(), Some(&0));
    }

    /// phase-462 W6b -- the zenoh read-task budget is stated from the SAME
    /// derivation the Zephyr resolver reads, and refused when no subscriber
    /// declares an arrival curve: `nros-zpico-build` reads a refusal as no budget.
    #[test]
    fn the_read_task_budget_is_stated_only_when_ingress_is_declared() {
        let mut inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let d = build(&base(&inv));
        assert!(matches!(
            d.image.rx_task_budget_frames(),
            nros_sizing_descriptor::Fact::Refused(_)
        ));
        assert!(matches!(
            d.image.rx_task_budget_rest_us(),
            nros_sizing_descriptor::Fact::Refused(_)
        ));
        inv.set_rx_task_budget(Some(crate::entity_inventory::RxTaskBudget {
            frames: 4,
            rest_us: 20_000,
        }));
        let d = build(&base(&inv));
        assert_eq!(d.image.rx_task_budget_frames().stated(), Some(&4));
        assert_eq!(d.image.rx_task_budget_rest_us().stated(), Some(&20_000));
        let text = nros_sizing_descriptor::render(&d);
        let back = nros_sizing_descriptor::parse(&text, std::path::Path::new("t.toml")).unwrap();
        assert_eq!(back, d);
    }

    #[test]
    fn an_image_that_names_no_backend_refuses_the_backend_count() {
        // A short backend registry is a REGISTRATION FAILURE and not a
        // truncation, so the safe direction is the builtin 8 and a guess is
        // never it.
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let mut i = base(&inv);
        i.rmw = None;
        let d = build(&i);
        let backends = d.image.backend_count();
        let r = backends.refusal().unwrap();
        assert!(r.contains("names no rmw"), "{r}");
        // Degrades nothing else, D6.
        assert_eq!(d.image.node_count().stated(), Some(&1));
        assert_eq!(d.image.subscriber_count().stated(), Some(&1));
    }

    #[test]
    fn a_refused_inventory_refuses_both_counts_rather_than_reporting_zero() {
        let mut i = DescriptorInputs {
            entry: "talker".into(),
            ..Default::default()
        };
        i.host_build = true;
        i.rmw = Some("zenoh".into());
        let d = build(&i);
        assert!(d.image.node_count().stated().is_none());
        assert!(
            d.image
                .subscriber_count()
                .refusal()
                .unwrap()
                .contains("absence is not zero")
        );
        // Issue 1577 — and the five entity counts, which the arena model reads
        // as "declared nothing" only if they were STATED as zero.
        for f in [
            d.image.subscription_entities(),
            d.image.timer_entities(),
            d.image.service_server_entities(),
            d.image.action_client_entities(),
            d.image.action_server_entities(),
            d.image.service_client_entities(),
            d.image.guard_condition_entities(),
        ] {
            assert!(
                f.refusal().unwrap().contains("absence is not zero"),
                "{f:?}"
            );
        }
        // The backend half is independent of the inventory and survives.
        assert_eq!(d.image.backend_count().stated(), Some(&1));
    }

    /// phase-454 W12 — a row the contract could not be attributed to REFUSES
    /// its four QoS facts, carrying the reason to whoever sizes a buffer from
    /// it, and KEEPS COUNTING toward `undeclared_endpoints`.
    ///
    /// The second half is the load-bearing one: `undeclared_endpoints != 0` is
    /// the guard that switches every per-endpoint consumer back to its worst
    /// case (RFC-0100 D6, *"absence is not zero"*), so a refusal that quietly
    /// left the count at zero would publish a partial table as a complete one —
    /// which is the exact shape an UNDER-size takes.
    #[test]
    fn an_unattributable_row_refuses_its_qos_and_still_counts_as_undeclared() {
        let mut d = sub("std_msgs/msg/String", "on_chatter", Some(10));
        d.contract_refusal = Some(
            "no subscription in this image's contract carries \
                                   `std_msgs/msg/String` on `/chatter`"
                .to_string(),
        );
        let inv = inventory(vec![d]);
        let desc = build(&base(&inv));
        let ep = &desc.endpoints[0];
        for f in [
            ep.depth().refusal(),
            ep.history().refusal(),
            ep.reliability().refusal(),
            ep.durability().refusal(),
        ] {
            assert!(
                f.expect("refused, not absent").contains("contract"),
                "every QoS fact carries the attribution refusal"
            );
        }
        // The declared `depth: 10` on the row is NOT published: it came from a
        // declaration this reader could not attribute, and publishing it would
        // be the mis-attribution the refusal exists to prevent.
        assert_eq!(ep.depth().stated(), None);
        assert_eq!(
            desc.meta.undeclared_endpoints().stated(),
            Some(&1),
            "the guard every per-endpoint consumer reads"
        );
        // A refusal never degrades another consumer's facts (D6): the payload
        // class beside it is a property of the TYPE and survives.
        assert_eq!(ep.wire_bound_bytes().stated(), Some(&1170));
        assert_eq!(desc.types.distinct_count().stated(), Some(&1));
    }

    /// The receive region goes with the depth, and says WHY — but only on the
    /// kind that has one. A publisher's row must not gain a `storage_bytes`
    /// refusal it could never have had a value for.
    #[test]
    fn an_unattributable_publisher_refuses_no_receive_region() {
        let mut p = EntityDecl::bare(
            EntityKind::Publisher,
            Some("std_msgs/msg/String".into()),
            Some("/chatter".into()),
        );
        p.contract_refusal = Some("the contract describes no publisher".to_string());
        let inv = inventory(vec![p]);
        let desc = build(&base(&inv));
        let ep = &desc.endpoints[0];
        assert!(ep.storage_bytes().refusal().is_none());
        assert!(ep.storage_bytes().stated().is_none());
        assert!(ep.depth().refusal().is_some());
    }

    #[test]
    fn the_cmake_projection_carries_the_image_counts() {
        // uORB and every C/C++ consumer of the cffi shim read these through the
        // projection; a refused one gets no `set()` at all, so `if(DEFINED ...)`
        // stays the only road to a number.
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let mut i = base(&inv);
        i.rmw = None;
        let out = to_cmake(&build(&i));
        assert!(out.contains("set(NROS_SIZING_IMAGE_NODE_COUNT 1)"), "{out}");
        assert!(
            out.contains("set(NROS_SIZING_IMAGE_SUBSCRIBER_COUNT 1)"),
            "{out}"
        );
        assert!(
            !out.contains("set(NROS_SIZING_IMAGE_BACKEND_COUNT "),
            "{out}"
        );
        assert!(
            out.contains("set(NROS_SIZING_IMAGE_BACKEND_COUNT_REFUSED "),
            "{out}"
        );
    }

    // --- phase-457 W3: the registration path, per ENDPOINT ------------------

    /// **The reproduction, and it FAILS FIRST.** Two subscriptions, one image,
    /// one backend that dispatches in place — and they do NOT take the same
    /// registration path.
    ///
    /// Before W3 the in-place row was composed from the `rmw` name alone, so both
    /// rows read `in_place` and both would be priced at NO receive region.
    /// ~~`executor::tests::a_generic_subscription_on_an_in_place_backend_still_claims_a_full_region`~~
    /// measured what the second one cost at run time: `NodeError::BufferTooSmall`
    /// at a registration the arena oracle passed. (Issue 1340 has since made that
    /// subscription claim no region:
    /// `a_generic_subscription_on_an_in_place_backend_claims_no_receive_region`.) Mutation-tested by restoring the
    /// pre-W3 arm (`(_, _, InPlace) => InPlace`), which reds on `/generic`.
    ///
    /// The observed `false` does not become a refusal: it FALLS THROUGH to the
    /// buffered rows, and on a schemaless backend that is `unbounded` at `RX_BUF`
    /// — 1,848 bytes per subscription MORE than the in-place row is priced at.
    /// Refusing it would have been the safe direction too and a worse answer,
    /// because a consumer can size from a stated row and cannot size from a
    /// refused one.
    #[test]
    fn two_subscriptions_on_one_in_place_backend_take_different_paths() {
        let inv = inventory(vec![
            sub_observed("std_msgs/msg/String", "/typed", Some(1), Some(true)),
            sub_observed("std_msgs/msg/String", "/generic", Some(1), Some(false)),
        ]);
        let d = build(&base(&inv));
        let by_topic = |t: &str| {
            d.endpoints
                .iter()
                .find(|e| e.topic == t)
                .unwrap_or_else(|| panic!("no row for {t}"))
        };
        assert_eq!(
            by_topic("/typed").registration_path().stated(),
            Some(&RegistrationPath::InPlace),
            "an OBSERVED in-place-capable registration on an in-place backend is \
             the in-place row"
        );
        assert_eq!(
            by_topic("/generic").registration_path().stated(),
            Some(&RegistrationPath::Unbounded),
            "the same backend, a shape that cannot dispatch in place, and a site \
             that states no bound: `RX_BUF`. NOT `in_place`, which is the \
             under-size issue 1340 was blocked on"
        );
        // And the pricing follows, which is where the bytes are.
        assert!(
            by_topic("/typed").claims_no_receive_region(),
            "the in-place row claims no receive region -- issue 1340's saving"
        );
        assert!(
            !by_topic("/generic").claims_no_receive_region(),
            "and the generic row keeps its region, which is what stops the \
             saving from being an under-size"
        );
    }

    /// An endpoint NOBODY OBSERVED is refused, not credited.
    ///
    /// The direction that matters: `None` must never read as "in place". It is the
    /// state of every row on a road whose probe declares without registering, and
    /// of every row the `ENTITIES` grammar or a launch declaration produced.
    #[test]
    fn an_unobserved_endpoint_refuses_the_path_rather_than_claiming_in_place() {
        let inv = inventory(vec![sub_observed(
            "std_msgs/msg/String",
            "/chatter",
            Some(1),
            None,
        )]);
        let d = build(&base(&inv));
        let ep = &d.endpoints[0];
        let path = ep.registration_path();
        let why = path
            .refusal()
            .expect("an unobserved endpoint on an in-place backend must REFUSE");
        assert!(
            !why.contains("issue 1522"),
            "no tracker id in user text: {why}"
        );
        assert!(
            !ep.claims_no_receive_region(),
            "a refused path must budget the region -- the one direction that \
             cannot ship BufferTooSmall"
        );
        // The safe direction, loudly: the slot falls to the closure buffer.
        assert!(ep.may_claim_closure_buffer());
    }

    /// The BUFFERED backend arm is untouched by the observation.
    ///
    /// A backend that buffers buffers whatever the delivery shape, so the two
    /// non-in-place rows are decided exactly as phase-456 W8 left them. Asserted
    /// over all three observation states so a future reader cannot mistake the
    /// new input for a fourth axis on every row.
    #[test]
    fn a_buffering_backend_ignores_the_observation() {
        for observed in [Some(true), Some(false), None] {
            let inv = inventory(vec![sub_observed(
                "std_msgs/msg/String",
                "/chatter",
                Some(1),
                observed,
            )]);
            let mut i = base(&inv);
            i.backend_dispatch = Some(BackendDispatch::Buffered);
            let d = build(&i);
            assert_eq!(
                d.endpoints[0].registration_path().stated(),
                Some(&RegistrationPath::Unbounded),
                "Rust + schemaless + buffering is the `unbounded` row whatever \
                 the observation says ({observed:?})"
            );
        }
    }

    /// **The W3 unlock.** A MODEL-only producer can now state the in-place row,
    /// and it needs no entry language to do it.
    ///
    /// phase-454 W14 refused `registration_path` outright on this road because the
    /// in-place row was inferred from the entry's LANGUAGE and a model image is
    /// several packages. The row is an OBSERVATION now, so the two halves that
    /// remain are the backend (a function of `rmw`, which this road has) and the
    /// endpoint's own fact (from the probe's metadata, which phase-457 W0
    /// composed in). The two BUFFERED rows still need the language and still
    /// refuse with the horizon's own prose — `a_buffering_backend_ignores_the_observation`
    /// pins the leaf road's answer for the same pair.
    ///
    /// This is what makes issue 1340's saving reachable at all: the arena's
    /// per-endpoint sum runs only where every `NROS_ENTITY_COUNT_*` arrives, which
    /// is the cmake/Zephyr road — and that road's descriptor is written by this
    /// producer.
    #[test]
    fn an_observed_row_lets_the_model_road_state_the_in_place_path() {
        let inv = inventory(vec![
            sub_observed("std_msgs/msg/String", "/typed", Some(1), Some(true)),
            sub_observed("std_msgs/msg/String", "/generic", Some(1), Some(false)),
        ]);
        let d = build(&model_only(&inv));
        let by_topic = |t: &str| d.endpoints.iter().find(|e| e.topic == t).expect(t);
        assert_eq!(
            by_topic("/typed").registration_path().stated(),
            Some(&RegistrationPath::InPlace),
            "the observation plus the backend is the whole of the in-place row, \
             and this road has both"
        );
        // The other row is a BUFFERED row on a schemaless backend. Nothing
        // observed which buffered row it claims and this road has no language,
        // so it refuses. No road-wide reason: issue 1393 closed that.
        let path = by_topic("/generic").registration_path();
        let why = path
            .refusal()
            .expect("an unobserved schemaless buffered row has nothing to read");
        assert!(!why.contains("issue 1393"), "{why}");

        // Issue 1648 — with the probe's BUFFERED observation joined, the model
        // road states that row too: the observation needs no entry language.
        let mut generic = sub_observed("std_msgs/msg/String", "/generic", Some(1), Some(false));
        generic.observed_buffered_row = Some(ObservedBufferedRow::Unbounded);
        let inv = inventory(vec![generic]);
        let d = build(&model_only(&inv));
        assert_eq!(
            d.endpoints[0].registration_path().stated(),
            Some(&RegistrationPath::Unbounded)
        );
    }

    /// issue 1393 — a descriptor-carrying backend answers `registration_path`
    /// WITHOUT the language, on every road, and the two roads AGREE.
    ///
    /// Both language arms give `typed_bound` on Cyclone, so the model road's
    /// refusal there ("several packages, no one entry language") refused a fact
    /// every possible answer agreed on. Asserted against the leaf road for BOTH
    /// languages and every observation, so the shortcut cannot drift from the
    /// table it short-circuits.
    #[test]
    fn a_descriptor_backend_states_the_path_without_a_language_and_both_roads_agree() {
        for observed in [Some(true), Some(false), None] {
            let inv = inventory(vec![sub_observed(
                "std_msgs/msg/String",
                "/chatter",
                Some(2),
                observed,
            )]);
            let cyclone = |mut i: DescriptorInputs<'_>| {
                i.backend_schema = Some(BackendSchema::Descriptors);
                i.backend_dispatch = Some(BackendDispatch::Buffered);
                i.rmw = Some("cyclonedds".into());
                build(&i).endpoints[0].registration_path()
            };
            let model = cyclone(model_only(&inv));
            assert_eq!(
                model.stated(),
                Some(&RegistrationPath::TypedBound),
                "{observed:?}: {:?}",
                model.refusal()
            );
            for language in [EntryLanguage::Rust, EntryLanguage::CFamily] {
                let mut leaf = base(&inv);
                leaf.language = Some(language);
                assert_eq!(cyclone(leaf), model, "{language:?} / {observed:?}");
            }
        }
    }

    /// issue 1393 — `storage_bytes` is composed by ONE chain on every road, so a
    /// model road handed the bound tables and the triple states exactly the
    /// region the leaf road states.
    ///
    /// The reproduction, watched failing first: phase-454 W14's horizon refused
    /// this field outright, with a reason claiming the region had "neither of its
    /// two sizes", on a row that stated `wire_bound_bytes` and whose descriptor
    /// stated `[target] pointer_bytes` — `examples/workspaces/cpp`'s
    /// `linux_entry.toml` carried exactly that pair.
    #[test]
    fn handed_the_tables_the_model_road_states_the_region_the_leaf_road_states() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let leaf = build(&base(&inv));
        let model = build(&model_with_tables(&inv));
        let (l, m) = (&leaf.endpoints[0], &model.endpoints[0]);
        assert_eq!(m.storage_bytes().stated(), Some(&(11 * 1170 + 11 * 4)));
        assert_eq!(l.storage_bytes(), m.storage_bytes());
        assert_eq!(l.wire_bound_bytes(), m.wire_bound_bytes());
        assert_eq!(leaf.types.max_fields(), model.types.max_fields());
        assert_eq!(leaf.types.max_kinds(), model.types.max_kinds());
        assert_eq!(
            leaf.types.max_nested_depth(),
            model.types.max_nested_depth()
        );
    }

    /// With NO table, the region's refusal carries the bound's own reason, so a
    /// reader holding the row is told which input is missing and where it comes
    /// from rather than "not available".
    #[test]
    fn a_region_refused_for_its_bound_names_why_the_bound_is_missing() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let d = build(&model_only(&inv));
        let ep = &d.endpoints[0];
        let storage = ep.storage_bytes();
        let why = storage.refusal().expect("no table, no bound, no region");
        assert!(why.contains("wire bound is not available"), "{why}");
        assert!(why.contains("no message-bound table"), "{why}");
        assert!(why.contains("a workspace cargo image"), "{why}");
    }

    // --- phase-454 W14: the model-only producer -----------------------------

    /// THE RULING, as one assertion: emit what the inputs support, refuse every
    /// field whose input is missing, and NAME that input in each reason.
    ///
    /// The refused fields are enumerated rather than counted. A count would pass
    /// if a refusal moved from one field to another, which is the shape of every
    /// silent mis-description this model exists to remove.
    ///
    /// issue 1393 -- this caller hands over NO bound table, so the payload class
    /// refuses naming that; `handed_the_tables_the_model_road_states_the_region_the_leaf_road_states`
    /// is the same image with the tables, stating all of it.
    ///
    /// phase-457 W3 -- the row is deliberately UNOBSERVED (`None`), which is what
    /// every model-road row carries today: a launch declaration says an endpoint
    /// exists and nothing about which of the executor's eleven registration entry
    /// points its code calls, and the probe's observation is not joined in (issue
    /// 1594). `an_observed_row_lets_the_model_road_state_the_in_place_path` is the
    /// case once it is.
    /// phase-517 W5 (RFC-0100 Amendment 3) -- rows only the probe stated (no
    /// contract) say so in `[meta] basis`, and every other field composes
    /// exactly as the contract's would.
    #[test]
    fn a_probe_stated_inventory_writes_basis_probe() {
        let rows = vec![sub_observed(
            "std_msgs/msg/String",
            "/chatter",
            Some(3),
            None,
        )];
        let contract = build(&model_only(&inventory(rows.clone())));
        assert_eq!(contract.meta.basis, Basis::Contract);

        let mut probed = inventory(rows);
        probed.set_stated_by(crate::entity_inventory::StatedBy::Probe);
        let d = build(&model_only(&probed));
        assert_eq!(d.meta.basis, Basis::Probe);
        assert!(d.meta.basis.describes_image());
        assert_eq!(d.meta.status, contract.meta.status);
        assert_eq!(d.endpoints, contract.endpoints);
        assert_eq!(d.image, contract.image);
    }

    /// phase-550 W6d -- rows a bringup only DECLARED (the NuttX make road's
    /// fallback) never read as observed or authored ones: `basis =
    /// "declared"`, every other field composed as the contract's would be.
    #[test]
    fn a_declared_inventory_writes_basis_declared() {
        let rows = vec![sub_observed(
            "std_msgs/msg/String",
            "/chatter",
            Some(3),
            None,
        )];
        let contract = build(&model_only(&inventory(rows.clone())));
        let mut declared = inventory(rows);
        declared.set_stated_by(crate::entity_inventory::StatedBy::Declared);
        let d = build(&model_only(&declared));
        assert_eq!(d.meta.basis, Basis::Declared);
        assert!(d.meta.basis.describes_image());
        assert_eq!(d.endpoints, contract.endpoints);
        assert_eq!(d.image, contract.image);
    }

    /// Issue 2076 -- a `[[bridge]]` binding a second backend raises the
    /// image's `backend_count` past its own RMW. At 1 the executor carves no
    /// extra session and `open_multi` failed `NodeTableFull` at boot
    /// (`examples/workspaces/bridge-cyclonedds`, probe-derived).
    #[test]
    fn a_bridge_counts_the_backends_it_binds() {
        let model = nros_orchestration_ir::overlay::LoadedModel {
            model: serde_yaml_ng::from_str(
                "meta: { version: 1 }\nstructure:\n  nodes:\n    /talker:\n      \
                 { scope: system.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }\n",
            )
            .unwrap(),
            overlay: nros_orchestration_ir::overlay::Overlay {
                bridges: vec![nros_orchestration_ir::overlay::OverlayBridge {
                    name: "gw".into(),
                    topics: vec!["/chatter".into()],
                    bidirectional: false,
                    rmws: vec!["zenoh".into(), "cyclonedds".into()],
                }],
                ..Default::default()
            },
            image: None,
        };
        let row = crate::orchestration::metadata_refresh::ProbeRow {
            executor: None,
            executable: Some("talker".into()),
            description_max_len: None,
            parameters: Vec::new(),
            parameters_watched: None,
            entities: crate::entity_inventory::ComponentEntities {
                pkg: "talker_pkg".into(),
                component: "talker".into(),
                class: "talker".into(),
                declaration: crate::entity_inventory::Declaration::Stated(vec![EntityDecl {
                    source_topic: Some("/chatter".into()),
                    ..EntityDecl::bare(
                        EntityKind::Publisher,
                        Some("std_msgs/msg/Int32".into()),
                        Some("/chatter".into()),
                    )
                }]),
            },
        };
        let inv = EntityInventory::from_probe("probe", &model, &[row])
            .expect("described")
            .with_bridge_rows(None);
        let d = build(&model_only(&inv));
        assert_eq!(
            d.image.backend_count().stated(),
            Some(&2),
            "zenoh + cyclonedds"
        );
        assert_eq!(
            d.image.node_count().stated(),
            Some(&3),
            "talker + the bridge's two"
        );

        // The control: no bridge, one backend.
        let mut plain = model.clone();
        plain.overlay.bridges.clear();
        let inv = EntityInventory::from_probe(
            "probe",
            &plain,
            &[crate::orchestration::metadata_refresh::ProbeRow {
                executor: None,
                executable: Some("talker".into()),
                description_max_len: None,
                parameters: Vec::new(),
                parameters_watched: None,
                entities: crate::entity_inventory::ComponentEntities {
                    pkg: "talker_pkg".into(),
                    component: "talker".into(),
                    class: "talker".into(),
                    declaration: crate::entity_inventory::Declaration::Stated(vec![]),
                },
            }],
        )
        .expect("described");
        assert_eq!(
            build(&model_only(&inv)).image.backend_count().stated(),
            Some(&1)
        );
    }

    #[test]
    fn a_model_only_descriptor_with_no_table_refuses_each_field_on_its_missing_input() {
        let inv = inventory(vec![sub_observed(
            "std_msgs/msg/String",
            "/chatter",
            Some(3),
            None,
        )]);
        let d = build(&model_only(&inv));
        let ep = &d.endpoints[0];

        // STATED — the SystemModel carries every one of these.
        assert_eq!(ep.depth().stated(), Some(&3));
        assert_eq!(ep.history().stated(), Some(&History::KeepLast));
        assert_eq!(d.image.node_count().stated(), Some(&1));
        assert_eq!(d.image.backend_count().stated(), Some(&1));
        assert_eq!(d.image.subscriber_count().stated(), Some(&1));
        assert_eq!(d.types.distinct_count().stated(), Some(&1));
        // `[target]` comes from the BOARD, which this road also has.
        assert_eq!(d.target.pointer_bytes().stated(), Some(&4));
        assert_eq!(d.meta.undeclared_endpoints().stated(), Some(&0));
        assert_eq!(d.meta.basis, Basis::Contract);

        // REFUSED — this caller handed over no bound table and observed no
        // registration, and each refusal names THAT input. issue 1393 closed
        // the road-wide refusal, so none of them names it.
        for (what, reason, input) in [
            (
                "wire_bound_bytes",
                ep.wire_bound_bytes().refusal(),
                "no message-bound table",
            ),
            (
                "storage_bytes",
                ep.storage_bytes().refusal(),
                "no message-bound table",
            ),
            (
                "registration_path",
                ep.registration_path().refusal(),
                UNOBSERVED_ON_MODEL_ROAD_ISSUE,
            ),
            (
                "types.max_fields",
                d.types.max_fields().refusal(),
                "no message-bound table",
            ),
            (
                "types.max_kinds",
                d.types.max_kinds().refusal(),
                "no message-bound table",
            ),
            (
                "types.max_nested_depth",
                d.types.max_nested_depth().refusal(),
                "no message-bound table",
            ),
        ] {
            let reason =
                reason.unwrap_or_else(|| panic!("`{what}` must be REFUSED, not stated or absent"));
            assert!(
                reason.contains(input),
                "`{what}`'s refusal must name its missing input ({input}): {reason}"
            );
            assert!(!reason.contains("issue 1393"), "`{what}`: {reason}");
        }
        // A partial descriptor says so in `[meta]`, so a reader who only
        // glances is not told "derived".
        assert_eq!(d.meta.status, Status::Partial);
    }

    /// The refusals say WHICH ROAD wrote the file.
    ///
    /// Two producers reach this code and their remedies differ; a reader
    /// holding the artifact has no other way to tell which one wrote it.
    #[test]
    fn a_model_only_refusal_names_the_road_it_was_written_on() {
        // Unobserved, for the reason the test above states: the road's own prose
        // is what a reader holding the artifact needs, and phase-457 W3 keeps the
        // horizon's wording for an unobserved row rather than replacing it with
        // the fact-specific one.
        let inv = inventory(vec![sub_observed(
            "std_msgs/msg/String",
            "/chatter",
            Some(3),
            None,
        )]);
        let mut i = model_only(&inv);
        let horizon = ModelHorizon::new("a cmake entry");
        i.bounds_error = Some(horizon.bound_inventory());
        i.horizon = Some(horizon);
        let d = build(&i);
        let ep = &d.endpoints[0];
        for reason in [
            ep.wire_bound_bytes().refusal().expect("refused"),
            ep.storage_bytes().refusal().expect("refused"),
            ep.registration_path().refusal().expect("refused"),
        ] {
            assert!(reason.contains("a cmake entry"), "{reason}");
        }
    }

    /// A road with no table refuses exactly THREE per-row fields and degrades
    /// nothing else — RFC-0100 D6's "a refusal never degrades another consumer's
    /// facts", asserted against the leaf road's own answer for the same image.
    ///
    /// The negative control for the whole wave: if the horizon ever started
    /// switching off a QoS policy or a count, this is what reds.
    #[test]
    fn the_horizon_refuses_only_the_leaf_facts_and_the_declaration_is_identical() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(3))]);
        let leaf = build(&base(&inv));
        let model = build(&model_only(&inv));
        assert_eq!(leaf.endpoints.len(), model.endpoints.len());
        let (l, m) = (&leaf.endpoints[0], &model.endpoints[0]);
        assert_eq!(l.kind, m.kind);
        assert_eq!(l.topic, m.topic);
        assert_eq!(l.type_name, m.type_name);
        assert_eq!(l.depth(), m.depth());
        assert_eq!(l.history(), m.history());
        assert_eq!(l.reliability(), m.reliability());
        assert_eq!(l.durability(), m.durability());
        assert_eq!(leaf.image.node_count(), model.image.node_count());
        assert_eq!(leaf.image.backend_count(), model.image.backend_count());
        assert_eq!(
            leaf.image.subscriber_count(),
            model.image.subscriber_count()
        );
        assert_eq!(
            leaf.image.subscription_entities(),
            model.image.subscription_entities()
        );
        assert_eq!(leaf.image.timer_entities(), model.image.timer_entities());
        assert_eq!(
            leaf.image.service_server_entities(),
            model.image.service_server_entities()
        );
        assert_eq!(
            leaf.image.action_client_entities(),
            model.image.action_client_entities()
        );
        assert_eq!(
            leaf.image.action_server_entities(),
            model.image.action_server_entities()
        );
        assert_eq!(
            leaf.image.service_client_entities(),
            model.image.service_client_entities()
        );
        assert_eq!(
            leaf.image.guard_condition_entities(),
            model.image.guard_condition_entities()
        );
        assert_eq!(leaf.target.pointer_bytes(), model.target.pointer_bytes());
        assert_eq!(
            leaf.meta.undeclared_endpoints(),
            model.meta.undeclared_endpoints()
        );
        assert_eq!(leaf.types.distinct_count(), model.types.distinct_count());
        // And the leaf road still STATES the three the horizon refuses, so
        // this test cannot pass by both sides being empty.
        assert!(l.wire_bound_bytes().is_stated());
        assert!(l.storage_bytes().is_stated());
        assert!(l.registration_path().is_stated());
    }

    /// `keep_all` still refuses `depth` on this road, with its OWN reason.
    ///
    /// The horizon must not swallow a refusal the DECLARATION earns: a
    /// `keep_all` queue has no static bound whoever wrote the file, and a
    /// reader told "no bound inventory" there would go looking for codegen.
    #[test]
    fn keep_all_keeps_its_own_refusal_under_a_horizon() {
        let mut d = sub("std_msgs/msg/String", "/image", Some(1));
        d.history = Some(QoSHistoryPolicy::KeepAll);
        let inv = inventory(vec![d]);
        let desc = build(&model_only(&inv));
        let ep = &desc.endpoints[0];
        let depth = ep.depth();
        let why = depth.refusal().expect("keep_all refuses depth");
        assert!(why.contains("KEEP_ALL"), "{why}");
        assert_eq!(ep.history().stated(), Some(&History::KeepAll));
    }

    /// CYCLONE, acceptance row 2: a model-only descriptor emits NO `[types]`
    /// cargo `[env]` row, so the descriptor builder keeps `dynamic_type.rs`'s
    /// `option_env!` defaults exactly as it did with no descriptor at all.
    ///
    /// Cyclone reads `[types]`'s three maxima and `[target].heap_budget_bytes`
    /// and nothing else. The three maxima are REFUSED here and the projection
    /// drops a non-stated fact — there is no value in that table meaning "I
    /// looked and found nothing" — so the three literals stand.
    ///
    /// The heap budget is the exception and is NOT a refusal leaking through:
    /// it is the BOARD's `[knobs.memory] heap_bytes`, which this road
    /// does have. It is asserted rather than excluded, because a test that
    /// only said "empty" would also pass if the board rung stopped travelling.
    ///
    /// Asserted here rather than in a build because a build cannot show an
    /// ABSENT row — only that nothing changed, which is also what a projection
    /// broken for everyone looks like. Hence the leaf-road control below.
    #[test]
    fn a_model_only_descriptor_emits_no_cyclonedds_type_row() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(3))]);
        let written = WrittenDescriptor {
            path: std::path::PathBuf::from("<test>"),
            desc: build(&model_only(&inv)),
        };
        let rows = written.cyclonedds_env();
        for refused in [
            "NROS_CYCLONEDDS_MAX_FIELDS",
            "NROS_CYCLONEDDS_MAX_KINDS",
            "NROS_CYCLONEDDS_MAX_NESTED_DEPTH",
        ] {
            assert!(
                !rows.contains_key(refused),
                "a refused fact must emit no row: {refused}"
            );
        }
        assert_eq!(
            rows.get("NROS_CYCLONEDDS_HEAP_BUDGET_BYTES")
                .map(String::as_str),
            Some("65536"),
            "the BOARD's heap rung is stated on this road and must still travel"
        );
        // The leaf road, same image, emits all four — so this test cannot pass
        // by the projection being broken for everyone.
        let leaf = WrittenDescriptor {
            path: std::path::PathBuf::from("<test>"),
            desc: build(&base(&inv)),
        };
        assert_eq!(leaf.cyclonedds_env().len(), 4);
    }

    /// issue 1393 — every row `cyclonedds_env` WRITES has a reader.
    ///
    /// `NROS_CYCLONEDDS_HEAP_BUDGET_BYTES` was written as a cargo `[env]` row
    /// from phase-454 W6.c on and read by nothing: the C++ half takes these
    /// numbers only through `nros-rmw-cyclonedds-sys`'s `KNOBS` forward list,
    /// which did not name it, so RFC-0100 D11's boot assertion was inert on the
    /// cargo road. Asserted against that list's SOURCE, over the rows a fully
    /// stated descriptor emits, so a fifth row added here without a reader reds
    /// the same way.
    #[test]
    fn every_cyclonedds_env_row_is_forwarded_by_the_sys_build_script() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(3))]);
        let written = WrittenDescriptor {
            path: std::path::PathBuf::from("<test>"),
            desc: build(&base(&inv)),
        };
        let rows = written.cyclonedds_env();
        assert_eq!(rows.len(), 4, "precondition: every row is stated: {rows:?}");
        let src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../rmw/cyclonedds/nros-rmw-cyclonedds-sys/build.rs"),
        )
        .expect("read nros-rmw-cyclonedds-sys/build.rs");
        let start = src
            .find("const KNOBS: &[&str] = &[")
            .expect("the KNOBS list");
        let list = &src[start..start + src[start..].find("];").expect("its end")];
        for key in rows.keys() {
            assert!(
                list.contains(&format!("\"{key}\"")),
                "`{key}` is written as a cargo [env] row and `KNOBS` does not forward it -- \
                 a fact with no reader"
            );
        }
    }

    /// A model-only descriptor round-trips through the shared reader.
    ///
    /// Not a formality: the renderer enforces three parse rules (D4), one of
    /// which is that a key must not appear in BOTH the value slot and
    /// `refused`. The horizon writes refusals for fields the composer might
    /// also have set, so this is the test that would catch it.
    #[test]
    fn a_model_only_descriptor_parses_back() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(3))]);
        let d = build(&model_only(&inv));
        let body = nros_sizing_descriptor::render(&d);
        let back = nros_sizing_descriptor::parse(&body, std::path::Path::new("<test>"))
            .expect("a model-only descriptor is a legal descriptor");
        assert_eq!(back, d);
    }

    // --- phase-454 (issue 1408): `[params]` ---------------------------------

    fn declared_param(
        node: &str,
        name: &str,
        ty: ros_launch_manifest_model::ParamType,
    ) -> crate::entity_inventory::DeclaredParam {
        crate::entity_inventory::DeclaredParam {
            node: node.into(),
            name: name.into(),
            ty,
        }
    }

    /// Two nodes, one `string` parameter and one `integer`.
    fn declared_params() -> ParamDeclarations {
        use ros_launch_manifest_model::ParamType as T;
        ParamDeclarations::Declared {
            nodes: vec!["/a".into(), "/b".into()],
            params: vec![
                declared_param("/a", "greeting", T::String),
                declared_param("/b", "rate", T::Integer),
            ],
        }
    }

    /// THE RULING for `Declared`, as one assertion: every field STATED, each
    /// from the derivation that already owns it.
    ///
    /// The numbers are spelled out rather than recomputed from `sizing()`,
    /// because a test that calls the producer to check the producer asserts
    /// only that the call happened.
    #[test]
    fn a_declared_contract_states_every_parameter_fact() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let decl = declared_params();
        let d = build(&DescriptorInputs {
            params: Some(&decl),
            ..base(&inv)
        });

        assert_eq!(d.params.declared().stated(), Some(&2));
        // Per node: `/a` has `greeting` + the seeded `use_sim_time`, `/b` has
        // `rate` + the seed. `ParamStoreSizing::max_parameters` SUMS them.
        assert_eq!(d.params.max_parameters().stated(), Some(&4));
        // `use_sim_time` is 12 bytes, `greeting` 8, `rate` 4.
        assert_eq!(d.params.max_param_name_len().stated(), Some(&12));

        // The capacity NEEDS. `Unused` is a STATEMENT, not an absence -- the
        // distinction this section exists to carry.
        assert_eq!(
            d.params.needs_max_string_value_len().stated(),
            Some(&CapacityNeed::NeededBy {
                node: "/a".into(),
                name: "greeting".into()
            })
        );
        assert_eq!(
            d.params.needs_max_array_len().stated(),
            Some(&CapacityNeed::Unused)
        );
        assert_eq!(
            d.params.needs_max_string_array_len().stated(),
            Some(&CapacityNeed::Unused)
        );
        assert_eq!(
            d.params.needs_max_byte_array_len().stated(),
            Some(&CapacityNeed::Unused)
        );

        // The TOKEN, byte-identical to the one
        // `NROS_DECLARED_PARAM_SERVICE_SHAPE` carries -- which is the whole
        // reason `service_shape` is a string. `nros-node/build.rs` parses
        // exactly this grammar and nothing re-spells it.
        let shapes = decl.service_shapes().expect("a declared contract shapes");
        assert_eq!(
            d.params.service_shape().stated().map(String::as_str),
            Some(ParamServiceShape::token(&shapes).as_str())
        );
    }

    /// `Absent` writes NOTHING, and that is the byte-identity control.
    ///
    /// An image whose contract says nothing about parameters has not been
    /// looked at and failed -- it has not been asked. A refusal here would put
    /// a reason in front of every reader of every descriptor in the tree to say
    /// that a feature nobody used was not used, and would make a fully-derived
    /// descriptor carry a refused field.
    #[test]
    fn an_absent_contract_leaves_the_section_empty_and_the_file_unchanged() {
        use nros_sizing_descriptor::Fact;
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let none = nros_sizing_descriptor::render(&build(&base(&inv)));
        let absent = build(&DescriptorInputs {
            params: Some(&ParamDeclarations::Absent),
            ..base(&inv)
        });
        assert_eq!(
            none,
            nros_sizing_descriptor::render(&absent),
            "`None` and `Absent` are the same statement and must render alike"
        );
        // The HEADER is unconditional, exactly as `[policy]`'s is -- the
        // renderer writes every section and `emit_values` skips the keys with
        // no value. So an image that says nothing about parameters carries an
        // EMPTY `[params]`, with no key and no refusal, which is the honest
        // artifact: the section exists in the schema and this image filled none
        // of it.
        assert!(none.contains("\n[params]\n\n[policy]\n"), "{none}");
        assert!(!none.contains("[params.refused]"), "{none}");
        assert_eq!(absent.params.declared(), Fact::Absent);
        assert_eq!(
            absent.params.needs_max_array_len(),
            Fact::Absent,
            "ABSENT, never `Unused` -- nobody said is not the same as `no array`"
        );
        // And the SUMMARY is untouched: a fully-derived descriptor that says
        // nothing about parameters still reads `derived`.
        assert_eq!(absent.meta.status, Status::Derived);
    }

    /// `Refused` refuses every field, carries the derivation's OWN prose, and
    /// says which refusals are consequences of which.
    #[test]
    fn a_refused_contract_refuses_every_field_and_keeps_the_derivations_reason() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        // The real prose: `ParamDeclarations::from_model` names the silent
        // nodes. Restating it in this module would be a second author for one
        // diagnosis, so the composer CARRIES it and this test asserts it did.
        let decl = ParamDeclarations::Refused {
            reason: "1 of 2 nodes in this image declare no `params:` in their contract: /b."
                .to_string(),
        };
        let d = build(&DescriptorInputs {
            params: Some(&decl),
            ..base(&inv)
        });

        for (what, r) in [
            ("declared", d.params.declared().refusal()),
            ("max_parameters", d.params.max_parameters().refusal()),
            (
                "max_param_name_len",
                d.params.max_param_name_len().refusal(),
            ),
            (
                "needs_max_string_value_len",
                d.params.needs_max_string_value_len().refusal(),
            ),
            (
                "needs_max_array_len",
                d.params.needs_max_array_len().refusal(),
            ),
            (
                "needs_max_string_array_len",
                d.params.needs_max_string_array_len().refusal(),
            ),
            (
                "needs_max_byte_array_len",
                d.params.needs_max_byte_array_len().refusal(),
            ),
            ("service_shape", d.params.service_shape().refusal()),
        ] {
            let r = r.unwrap_or_else(|| panic!("`{what}` must be REFUSED"));
            assert!(
                r.contains("/b"),
                "`{what}` must carry the derivation's own reason, which names the node: {r}"
            );
        }
        // The four CONSEQUENT refusals say they are consequences, the way
        // `set_storage_bytes` does when `depth` is refused -- so a reader does
        // not go looking for a second, independent cause.
        assert!(
            d.params
                .needs_max_array_len()
                .refusal()
                .is_some_and(|r| r.starts_with("the contract's parameter declarations are refused")),
            "{:?}",
            d.params.needs_max_array_len().refusal()
        );
        // And the SUMMARY is STILL `derived`: a parameter-store gap must not
        // cost every unrelated derivation in the file its status. See
        // `overall_status` for the argument.
        assert_eq!(d.meta.status, Status::Derived);
    }

    /// A `[params]`-bearing descriptor round-trips through the shared reader.
    ///
    /// The same reason the model-only round trip exists: the renderer enforces
    /// the D4 parse rules, and a field that were both set AND refused would be
    /// caught only here.
    #[test]
    fn a_params_descriptor_parses_back() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(3))]);
        for decl in [
            declared_params(),
            ParamDeclarations::Refused {
                reason: "/b said nothing".into(),
            },
            ParamDeclarations::Absent,
        ] {
            let d = build(&DescriptorInputs {
                params: Some(&decl),
                ..base(&inv)
            });
            let body = nros_sizing_descriptor::render(&d);
            let back = nros_sizing_descriptor::parse(&body, std::path::Path::new("<test>"))
                .unwrap_or_else(|e| panic!("`{}` must render a legal descriptor: {e}", decl.tag()));
            assert_eq!(back, d, "{}", decl.tag());
        }
    }

    /// BOTH producers fill it, from the ONE composer.
    ///
    /// `[params]` is derived from the contract ALONE, which is the one
    /// inventory a model-only road has -- so unlike `wire_bound_bytes` it is
    /// NOT narrowed by the horizon, and the two roads must agree exactly.
    #[test]
    fn the_model_only_road_states_the_same_parameter_facts_as_the_leaf_road() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(3))]);
        let decl = declared_params();
        let leaf = build(&DescriptorInputs {
            params: Some(&decl),
            ..base(&inv)
        });
        let model = build(&DescriptorInputs {
            params: Some(&decl),
            ..model_only(&inv)
        });
        assert_eq!(leaf.params, model.params);
        // ...and the model road really is narrower elsewhere, so this test
        // cannot pass by the horizon having stopped working.
        assert!(model.endpoints[0].wire_bound_bytes().refusal().is_some());
    }

    // ---- issue 1706: `[params] store` ---------------------------------

    /// A resolved model with two nodes and a `/chatter` wire, the bringup's
    /// `features` and `/a`'s launch `params` spliced in.
    fn store_model(features: &str, a_params: &str) -> nros_orchestration_ir::overlay::LoadedModel {
        let yaml = format!(
            r#"
meta:
  version: 1
structure:
  nodes:
    /a: {{ scope: s.launch.xml, pkg: p, exec: a, node_name: a, params: {{ {a_params} }} }}
    /b: {{ scope: s.launch.xml, pkg: p, exec: b, node_name: b }}
  topics:
    /chatter:
      type: std_msgs/msg/String
      pub: [/b/chatter]
      sub: [/a/chatter]
execution:
  features: [{features}]
"#
        );
        let mut m = nros_orchestration_ir::overlay::LoadedModel::from_legacy_yaml(&yaml)
            .expect("model fixture parses");
        m.overlay.node_interfaces = crate::entity_inventory::stock_unless_named(features);
        m
    }

    /// The model road's composition, exactly as `write_model_descriptor` does
    /// it: the inventory from the model, its families as `infra`, and the
    /// contract's declarations from the same model.
    fn store_of(
        model: &nros_orchestration_ir::overlay::LoadedModel,
    ) -> nros_sizing_descriptor::Params {
        let mut inv = EntityInventory::from_model("model", model).expect("the model has wiring");
        inv.set_param_declarations(ParamDeclarations::from_model(model));
        let d = build(&DescriptorInputs {
            params: Some(inv.param_declarations()),
            infra: Some(inv.infra()),
            ..model_only(&inv)
        });
        d.params
    }

    /// THE CASE THIS FIELD EXISTS FOR (issue 1706, "Remaining" 1): a bringup
    /// that declares `param_services` and no contract `params:`. Before the
    /// field, `[params]` was EMPTY for it, `nros-params` read "no store", and
    /// the image took the heap -- 285,696 B in one allocation, past the
    /// FreeRTOS cmake DDS road's 640 KiB with the rest of the image.
    #[test]
    fn the_param_services_axis_with_no_contract_count_states_a_store() {
        let p = store_of(&store_model("param_services", ""));
        assert_eq!(p.store().stated(), Some(&ParamStore::ParamServices));
        assert!(p.implies_store());
        // The count is NOT faked to carry it: `declared` stays absent.
        assert_eq!(p.declared().tag(), "absent");
    }

    /// phase-461 W6 -- the `params` axis states a store of its own, named for
    /// itself; beside `param_services` the services' axis names it, by
    /// [`ParamStore::ALL`] order.
    #[test]
    fn the_params_axis_states_a_store_without_the_services() {
        let p = store_of(&store_model("params", ""));
        assert_eq!(p.store().stated(), Some(&ParamStore::Params));
        assert!(p.implies_store());
        let both = store_of(&store_model("param_services, params", ""));
        assert_eq!(both.store().stated(), Some(&ParamStore::ParamServices));
    }

    /// The cargo LEAF road keeps the axis only where the leaf's `nros` dependency
    /// compiles the services in. Measured on `examples/mps2-an385-freertos/rust/
    /// talker`: the axis alone built no store (heap peak 163,472) and reading it
    /// carved 280,832 B of `.bss` for nothing. A seed needs no feature.
    #[test]
    fn the_cargo_leaf_road_keeps_the_axis_only_with_the_compiled_feature() {
        let axis = store_model("param_services", "");
        let store = |m: &nros_orchestration_ir::overlay::LoadedModel, feature: bool| {
            let d = build(&DescriptorInputs {
                params: Some(&ParamDeclarations::from_model(m)),
                infra: leaf_store_infra(Some(m), &[], feature),
                ..base(&inventory(vec![]))
            });
            d.params.store().stated().copied()
        };
        assert_eq!(store(&axis, true), Some(ParamStore::ParamServices));
        assert_eq!(store(&axis, false), Some(ParamStore::None));
        let seeded = store_model("", "rate: 5");
        assert_eq!(store(&seeded, false), Some(ParamStore::LaunchSeed));
        assert!(leaf_store_infra(None, &[], true).is_none());
        // Issue 2777 -- a model-less leaf answers from its composed features.
        let stock: Vec<String> = ["param_services", "rosout", "sim_time"]
            .map(String::from)
            .to_vec();
        let i = leaf_store_infra(None, &stock, true).expect("a store view");
        assert!(i.param_services);
        assert!(
            !leaf_store_infra(None, &stock, false)
                .unwrap()
                .param_services
        );
    }

    /// Issue 2777 -- a migrated leaf (it depends on its generated adapter
    /// crate) compiles the services whenever the axis is on, so the store
    /// view keeps the axis; an unmigrated leaf still needs the feature named.
    #[test]
    fn a_migrated_leaf_compiles_the_services_its_axes_turn_on() {
        let dir = tempfile::tempdir().unwrap();
        let write = |body: &str| std::fs::write(dir.path().join("Cargo.toml"), body).unwrap();
        write(
            "[package]\nname = \"lst\"\n[dependencies]\n\
             lst_nros_derived = { path = \"../generated/nros-derived/lst\" }\n\
             nros = { version = \"*\", features = [\"alloc\"] }\n",
        );
        assert!(leaf_compiles_param_services(dir.path(), "lst"));
        write(
            "[package]\nname = \"lst\"\n[dependencies]\nnros = { version = \"*\", features = [\"alloc\"] }\n",
        );
        assert!(!leaf_compiles_param_services(dir.path(), "lst"));
        write(
            "[package]\nname = \"lst\"\n[dependencies]\n\
             nros = { version = \"*\", features = [\"param-services\"] }\n",
        );
        assert!(leaf_compiles_param_services(dir.path(), "lst"));
    }

    /// An unwired model-road image: the case [`Wiring::Unwired`] exists for.
    fn unwired<'a>(
        dir: &'a std::path::Path,
        entry: &'a str,
        params: &'a ParamDeclarations,
        infra: InfraServices,
    ) -> ModelImage<'a> {
        ModelImage {
            build_dir: dir,
            entry,
            wiring: Wiring::Unwired {
                params,
                infra,
                model_nodes: Some(infra.model_nodes),
                roots: &[],
                census_refused: None,
            },
            target_triple: None,
            host_build: true,
            heap_budget_bytes: None,
            rmw: None,
            bound_inventories: &[],
            horizon: ModelHorizon::new("a test model road"),
        }
    }

    /// Issue 2482 -- an OWNED entry with no launch has no model: its
    /// `system.toml` states the families and nothing counts its nodes. The
    /// file states the families and REFUSES the count, and the shared rule
    /// then reads the per-node term as unknown -- which every sizing consumer
    /// prices in the large direction. Before, the families were dropped with
    /// the count, no file was written, and a two-node parameter image sized
    /// its zenoh liveliness pool at the flat undeclared 16 against 17 tokens.
    #[test]
    fn an_owned_entry_states_its_families_and_refuses_its_node_count() {
        let dir = tempfile::tempdir().unwrap();
        let infra = InfraServices::from_features(&["param_services"], 0);
        let written = write_for_model(&ModelImage {
            wiring: Wiring::Unwired {
                params: &ParamDeclarations::Absent,
                infra,
                model_nodes: None,
                roots: &[],
                census_refused: None,
            },
            ..unwired(dir.path(), "img", &ParamDeclarations::Absent, infra)
        })
        .unwrap()
        .expect("a stated family earns a file");
        let back = nros_sizing_descriptor::read(&written.path).unwrap();
        let families = back
            .image
            .infra_families()
            .stated()
            .map(|f| f.tag().to_string());
        assert_eq!(families.as_deref(), Some("param"));
        assert_eq!(back.image.model_nodes().tag(), "refused");
        let nodes = back.image.model_nodes().stated().map(usize::to_string);
        assert!(nros_sizing_descriptor::infra::per_node_term_is_unknown(
            families.as_deref(),
            nodes.as_deref()
        ));
        // The store the family implies rides along, as on the model road.
        assert!(back.params.implies_store());

        // Negative control: no family ON states nothing, so no file -- an owned
        // program may register a family itself, so OFF is not evidence.
        let off = InfraServices::from_features(&[] as &[&str], 0);
        let none = write_for_model(&ModelImage {
            wiring: Wiring::Unwired {
                params: &ParamDeclarations::Absent,
                infra: off,
                model_nodes: None,
                roots: &[],
                census_refused: None,
            },
            ..unwired(dir.path(), "img", &ParamDeclarations::Absent, off)
        })
        .unwrap();
        assert!(none.is_none());
        assert!(!written.path.exists(), "the stale file is removed");
    }

    /// Issue 2806 (user ruling 2026-11-22) -- an owned entry whose census was
    /// NOT taken under `[census] on_missing = "warn"` still gets a descriptor:
    /// the Unwired `[meta]`, every count the census would have stated REFUSED
    /// with the take's reason, and nothing else. Before, nothing stated meant
    /// no file, and the image's pools were defaults no reader could see.
    #[test]
    fn a_census_not_taken_writes_a_descriptor_refusing_every_count_it_would_state() {
        use nros_sizing_descriptor::{Fact, infra};
        let dir = tempfile::tempdir().unwrap();
        let off = InfraServices::from_features(&[] as &[&str], 0);
        let why = "the census of the owned entry `e` was not taken (no host compiler)";
        let refused = |census_refused| ModelImage {
            wiring: Wiring::Unwired {
                params: &ParamDeclarations::Absent,
                infra: off,
                model_nodes: None,
                roots: &[],
                census_refused,
            },
            ..unwired(dir.path(), "img", &ParamDeclarations::Absent, off)
        };
        let written = write_for_model(&refused(Some(why)))
            .unwrap()
            .expect("a census not taken still earns a file");
        let back = nros_sizing_descriptor::read(&written.path).unwrap();

        // The `[meta]` is the Unwired shape every consumer already guards on.
        assert_eq!(back.meta.status.tag(), "refused");
        assert_eq!(back.meta.basis.tag(), "closure");
        assert!(!back.meta.basis.describes_image());
        assert_eq!(back.meta.undeclared_endpoints().tag(), "refused");

        // Every count the census would have stated is refused, by the reason.
        let image = &back.image;
        let counts: [(&str, Fact<usize>); 6] = [
            ("node_count", image.node_count()),
            ("subscriber_count", image.subscriber_count()),
            ("publisher_count", image.publisher_count()),
            ("callback_slots", image.callback_slots()),
            (
                "service_server_queryables",
                image.service_server_queryables(),
            ),
            ("timer_entities", image.timer_entities()),
        ];
        for (field, fact) in counts {
            assert_eq!(fact.refusal(), Some(why), "{field}");
        }

        // ... and sizes as no file does: nothing a consumer reads is stated.
        assert!(back.endpoints.is_empty());
        assert_eq!(
            nros_sizing_descriptor::transient_local_publishers(&back).tag(),
            "absent"
        );
        assert_eq!(
            nros_sizing_descriptor::max_subscription_depth(&back).tag(),
            "absent"
        );
        assert_eq!(infra::service_client_slots(&back.image), None);
        assert!(!back.types.max_wire_bound_bytes().is_stated());
        assert!(!back.params.implies_store());
        assert!(!back.image.infra_families().is_stated());
        assert!(!back.image.model_nodes().is_stated());

        // The defaults are listed, by the take's reason.
        let listed = nros_sizing_descriptor::defaults::defaults_in_use(&back);
        assert!(
            listed.iter().any(|e| e.reason == why),
            "the census refusal is in the defaults report: {listed:?}"
        );

        // Negative control: without the census refusal nothing is stated, so
        // no file -- the 2026-10-10 ruling everywhere else.
        assert!(write_for_model(&refused(None)).unwrap().is_none());
        assert!(!written.path.exists(), "the stale file is removed");
    }

    /// Issue 1706 -- a model with NO wiring still says whether the image builds
    /// a store. Measured before this: such an image (the AN536 Cyclone C++
    /// entry with its contract removed) refused the store at 640 KiB, because
    /// "no contract, no descriptor" left the axis no carrier.
    ///
    /// The file states `[params]` and NOTHING else: every other section is
    /// ABSENT (not refused), so no consumer reads anything new from it.
    #[test]
    fn a_model_with_no_wiring_writes_a_store_only_descriptor_when_the_axis_implies_one() {
        let dir = tempfile::tempdir().unwrap();
        let model = store_model("param_services", "");
        let params = ParamDeclarations::from_model(&model);
        let written = write_for_model(&unwired(
            dir.path(),
            "img",
            &params,
            InfraServices::from_model(&model.clone()),
        ))
        .unwrap()
        .expect("the axis implies a store");
        assert_eq!(
            written.path,
            nros_sizing_descriptor::descriptor_path(dir.path(), "img")
        );
        let back = nros_sizing_descriptor::read(&written.path).unwrap();
        assert!(back.params.implies_store());
        assert_eq!(back.meta.status, Status::Refused);
        assert_eq!(back.meta.basis, Basis::Closure);
        assert!(back.endpoints.is_empty());
        assert_eq!(back.target.pointer_bytes().tag(), "absent");
        assert_eq!(back.image.node_count().tag(), "absent");
        assert_eq!(back.types.distinct_count().tag(), "absent");
        assert_eq!(back.params.max_parameters().tag(), "absent");
    }

    /// The negative control, and the stale file: with no store implied the
    /// rewritten file states NO store, so one an earlier configure left at the
    /// path the cmake side reads does not survive -- otherwise dropping the
    /// axis kept carving the store. Since phase-486 W9 the file itself stays:
    /// the model's node count is a stated fact (`[image] model_nodes`).
    #[test]
    fn no_store_states_no_store_and_a_stale_one_does_not_survive() {
        let dir = tempfile::tempdir().unwrap();
        let with = store_model("param_services", "");
        let without = store_model("", "");
        let write = |m: &nros_orchestration_ir::overlay::LoadedModel| {
            let params = ParamDeclarations::from_model(m);
            write_for_model(&unwired(
                dir.path(),
                "img",
                &params,
                InfraServices::from_model(m),
            ))
            .unwrap()
        };
        let path = write(&with).expect("written").path;
        assert!(path.is_file());
        let after = write(&without).expect("the node count is still stated");
        assert_eq!(after.path, path);
        assert_eq!(
            after.desc.params.store().tag(),
            "absent",
            "a stale store must not outlive the axis"
        );
        let back = nros_sizing_descriptor::read(&path).unwrap();
        assert_eq!(back.params.store().tag(), "absent");
        assert_eq!(back.image.model_nodes().stated(), Some(&2));
    }

    /// phase-486 W4 (W2's acceptance, measured where the switch is carried) --
    /// ONE bringup, two images, `param_services` stated on image `a` alone
    /// (`[image.a] features`). The overlay is the only input: the model states
    /// no switch. Image `a`'s descriptor states the store; image `b`'s states
    /// none, so `nros-params` keeps `IMPLIED_STORE_SLOTS = 0` for it. (Before
    /// phase-486 W9 `b` got no file at all; it now states the model's node
    /// count, which both images share.)
    #[test]
    fn a_per_image_switch_builds_the_store_in_that_image_only() {
        let dir = tempfile::tempdir().unwrap();
        let model = nros_orchestration_ir::overlay::LoadedModel {
            model: store_model("", "").model,
            // phase-556 W13 -- image `b` opts out of the stock node
            // interfaces, which would otherwise give it the services too.
            overlay: nros_orchestration_ir::overlay::Overlay {
                images: [("a".to_string(), vec!["param_services".to_string()])].into(),
                node_interfaces: Some(nros_orchestration_ir::node_interfaces::NodeInterfaces::None),
                image_node_interfaces: [(
                    "a".to_string(),
                    nros_orchestration_ir::node_interfaces::NodeInterfaces::Stock,
                )]
                .into(),
                ..Default::default()
            },
            image: None,
        };
        let params = ParamDeclarations::from_model(&model);
        let write = |image: &str| {
            write_for_model(&unwired(
                &dir.path().join(image),
                image,
                &params,
                InfraServices::from_model(&model.clone().for_image(Some(image))),
            ))
            .unwrap()
        };
        let a = write("a").expect("image a states param_services");
        assert_eq!(
            a.desc.params.store().stated(),
            Some(&ParamStore::ParamServices)
        );
        let b = write("b").expect("image b states the model's node count");
        assert_eq!(
            b.desc.params.store().tag(),
            "absent",
            "image b builds no store"
        );
        assert_eq!(a.desc.image.model_nodes().stated(), Some(&2));
        assert_eq!(b.desc.image.model_nodes().stated(), Some(&2));
        // Issue 2812 -- the parameter-serving nodes the per-node heap term
        // prices: both of `a`'s nodes serve the family, `b` serves none.
        assert_eq!(a.desc.image.param_service_nodes().stated(), Some(&2));
        assert_eq!(b.desc.image.param_service_nodes().tag(), "absent");
    }

    /// phase-534 W3 (acceptance) -- a model saved before rlm v0.3.9 (schema
    /// 3: a hazard's `guards`, a subscriber's `ingress`, a publisher's
    /// `on_demand`, trigger kind `spontaneous`) and the same system written
    /// as schema 4 produce the same build artifacts: the sizing descriptor
    /// and the derived CMake facts are byte-identical. The negative control
    /// moves the arrival rate, and the descriptor moves with it.
    #[test]
    fn a_schema_3_model_and_its_schema_4_twin_size_the_same_image() {
        let model = |version: u32, rate: &str, [monitors, curve, aperiodic, kind]: [&str; 4]| {
            format!(
                "meta: {{ version: {version} }}\nstructure:\n  nodes:\n    /listener:\n      \
                 {{ scope: s.launch.xml, pkg: listener_pkg, exec: listener, node_name: listener }}\n    \
                 /talker:\n      {{ scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }}\n  \
                 topics:\n    /cmd:\n      type: std_msgs/msg/Int32\n      pub: [/talker/cmd]\n      \
                 sub: [/listener/cmd]\ncontracts:\n  pub_endpoints:\n    /talker/cmd:\n      \
                 {aperiodic}: true\n  sub_endpoints:\n    /listener/cmd:\n      \
                 {curve}: {{ rate_hz: {rate}, burst: 4 }}\n  node_paths:\n    /talker/kick:\n      \
                 output: [/talker/cmd]\n      trigger: {{ kind: {kind} }}\n  hazards:\n    \
                 s.launch.xml/cmd_lost:\n      {monitors}:\n        - members: [/cmd]\n      \
                 on: omission\n      ftti_ms: 500.0\n"
            )
        };
        const OLD: [&str; 4] = ["guards", "ingress", "on_demand", "spontaneous"];
        const NEW: [&str; 4] = ["monitors", "arrival_curve", "aperiodic", "aperiodic"];
        let artifacts = |yaml: String| {
            let m = ros_launch_manifest_model::SystemModel::from_yaml_str(&yaml)
                .expect("model fixture parses");
            let inv = EntityInventory::from_model(
                "img",
                &nros_orchestration_ir::overlay::LoadedModel::bare(m),
            )
            .expect("wiring described");
            let dir = tempfile::tempdir().unwrap();
            let w = write_for_model(&ModelImage {
                wiring: Wiring::Composed(&inv),
                ..unwired(
                    dir.path(),
                    "img",
                    &ParamDeclarations::Absent,
                    InfraServices::default(),
                )
            })
            .unwrap()
            .expect("a composed inventory always writes");
            (nros_sizing_descriptor::render(&w.desc), inv.to_cmake())
        };
        let old = artifacts(model(3, "50", OLD));
        let new = artifacts(model(4, "50", NEW));
        assert!(old.0.contains("arrival_rate_mhz = 50000"), "{}", old.0);
        assert_eq!(old, new);
        let moved = artifacts(model(4, "25", NEW));
        assert_ne!(
            moved.0, new.0,
            "the descriptor must move with the arrival rate"
        );
    }

    /// phase-462 W6c -- the model road REFUSES a declared arrival curve the board
    /// cannot receive (RFC-0074 constraint 1): `write_for_model` fails naming
    /// the subscriber and writes no file. Negative control: the same image on
    /// a board that states no `[board.rx]` writes W6b's `c = 0` pair.
    #[test]
    fn the_model_road_refuses_an_ingress_the_board_cannot_receive() {
        let m: ros_launch_manifest_model::SystemModel = serde_yaml_ng::from_str(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /cmd:
      type: std_msgs/msg/Int32
      sub: [/listener/cmd]
contracts:
  sub_endpoints:
    /listener/cmd:
      arrival_curve: { rate_hz: 2000, burst: 1 }
"#,
        )
        .expect("model fixture parses");
        let inv = EntityInventory::from_model(
            "img",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m),
        )
        .expect("wiring described");
        let image = |dir, inv| ModelImage {
            wiring: Wiring::Composed(inv),
            ..unwired(
                dir,
                "img",
                &ParamDeclarations::Absent,
                InfraServices::default(),
            )
        };

        let dir = tempfile::tempdir().unwrap();
        let w6b = write_for_model(&image(dir.path(), &inv))
            .unwrap()
            .expect("a composed inventory always writes");
        assert_eq!(w6b.desc.image.rx_task_budget_rest_us().stated(), Some(&500));

        let mut on_board = inv.clone();
        on_board.set_board_rx_cost(Some(crate::entity_inventory::RxFrameCost {
            frame_cost_us: 940,
            floor_us: None,
        }));
        let dir = tempfile::tempdir().unwrap();
        let Err(err) = write_for_model(&image(dir.path(), &on_board)) else {
            panic!("2000 Hz is above a 940 us board's 1063.8 msg/s, and was written");
        };
        let msg = format!("{err:#}");
        assert!(msg.contains("/listener/cmd"), "{msg}");
        assert!(msg.contains("1063.8 msg/s"), "{msg}");
        assert!(
            !nros_sizing_descriptor::descriptor_path(dir.path(), "img").exists(),
            "a refused declaration wrote a descriptor"
        );
    }

    /// A road that sizes the take buffer from the SUBSCRIBED set only (the
    /// Zephyr west Rust image) states no `[types] max_wire_bound_bytes`: that
    /// field is the CLOSURE maximum `RX_BUF` is sized from, and the closure this
    /// road can see is the workspace's `generated/` tree, not every interface
    /// the image links. Negative control: the same image on a road that does
    /// not refuse states the closure maximum from the same table.
    #[test]
    fn a_road_refusing_the_closure_basis_states_no_max_wire_bound() {
        let dir = tempfile::tempdir().unwrap();
        let table = dir.path().join("std_msgs/nros_message_bounds.json");
        std::fs::create_dir_all(table.parent().unwrap()).unwrap();
        std::fs::write(
            &table,
            r#"{
              "schema_version": 1,
              "producer": "nros-codegen",
              "package": "std_msgs",
              "derivation": "nros_serdes::size::max_serialized_size",
              "types": [
                { "type_name": "std_msgs/msg/Int32", "state": "bounded",
                  "tx_max_serialized_size": 8, "rx_max_serialized_size": 12 }
              ]
            }"#,
        )
        .unwrap();
        let tables = vec![table];
        let inv = inventory(vec![]);
        let image = |build_dir, horizon| ModelImage {
            wiring: Wiring::Composed(&inv),
            bound_inventories: &tables,
            horizon,
            ..unwired(
                build_dir,
                "img",
                &ParamDeclarations::Absent,
                InfraServices::default(),
            )
        };

        let closure = dir.path().join("closure");
        let stated = write_for_model(&image(&closure, ModelHorizon::new("a cmake entry")))
            .unwrap()
            .expect("a composed inventory always writes");
        assert!(
            stated.desc.types.max_wire_bound_bytes().is_stated(),
            "the control road states the closure maximum"
        );

        let subscribed = dir.path().join("subscribed");
        let refused = write_for_model(&image(
            &subscribed,
            ModelHorizon::new("a Zephyr west Rust image")
                .refusing_closure_wire_bound("only the subscribed set may size this image"),
        ))
        .unwrap()
        .expect("a composed inventory always writes");
        let f = refused.desc.types.max_wire_bound_bytes();
        assert!(
            !f.is_stated(),
            "the closure basis tightened the take buffer"
        );
        assert!(
            f.refusal()
                .is_some_and(|r| r.contains("only the subscribed set")),
            "the refusal carries the road's reason: {f:?}"
        );
    }

    /// A Rust entry on the CMAKE road registers no bound fragment (it calls no
    /// `nros_find_interfaces()`), so the only tables its configure can hand the
    /// descriptor writer are the ones `nros configure` composed the
    /// message-bound seed over, which the seed's input record now names
    /// (`NROS_RESOLVED_BOUNDS_TABLE_FILES`, read by `_nros_sizing_bound_args`).
    /// Handed those, the cmake road's descriptor derives the same payload
    /// classes and per-row `wire_bound_bytes` as the CARGO road's join over
    /// the leaf's `generated/` tables for the same declarations.
    ///
    /// The image mirrors the one this was found on: received types of 1060,
    /// 1572 and 3616 bytes, the last on two subscriptions, so the crate
    /// default (1024-byte small block, two 16 KiB large blocks) refused the
    /// 1060 type into a large class it had no room in. As on that image, the
    /// two 3616-byte subscriptions are on E2E companion topics, so each
    /// receives the bound plus the companion wrapper, and both roads must
    /// price that: the large class is 3616 + 35, and those rows'
    /// `wire_bound_bytes` carry the wrapper too. Negative control: the same
    /// image with no table, which is what the cmake road wrote before.
    #[test]
    fn the_cmake_road_handed_the_seed_tables_derives_the_cargo_road_payload_classes() {
        use nros_orchestration_ir::e2e_companion::RECEIVE_OVERHEAD_BYTES as WRAPPER;
        fn companion(mut d: EntityDecl) -> EntityDecl {
            d.companion_overhead = Some(WRAPPER);
            d
        }
        const TYPES: [(&str, usize); 3] = [
            ("auo_msgs/msg/Small", 1060),
            ("auo_msgs/msg/Mid", 1572),
            ("auo_msgs/msg/Big", 3616),
        ];
        let table_json = {
            let rows: Vec<String> = TYPES
                .iter()
                .map(|(t, rx)| {
                    format!(
                        "{{\"type_name\": \"{t}\", \"state\": \"bounded\", \
                         \"tx_max_serialized_size\": {}, \"rx_max_serialized_size\": {rx}}}",
                        rx - 4
                    )
                })
                .collect();
            format!(
                "{{\"schema_version\": 1, \"producer\": \"nros-codegen\", \
                 \"package\": \"auo_msgs\", \
                 \"derivation\": \"nros_serdes::size::max_serialized_size\", \
                 \"types\": [{}]}}",
                rows.join(", ")
            )
        };
        let ws = tempfile::tempdir().unwrap();
        let src = ws.path().join("src");
        let msgs = src.join("auo_msgs");
        std::fs::create_dir_all(msgs.join("msg")).unwrap();
        for name in ["Small", "Mid", "Big"] {
            std::fs::write(msgs.join(format!("msg/{name}.msg")), "int32 v\n").unwrap();
        }
        std::fs::write(
            msgs.join("package.xml"),
            "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>auo_msgs</name>\n  \
             <version>0.1.0</version>\n  <description>d</description>\n  \
             <maintainer email=\"a@b.c\">m</maintainer>\n  <license>MIT</license>\n  \
             <member_of_group>rosidl_interface_packages</member_of_group>\n</package>\n",
        )
        .unwrap();
        let node = src.join("chain_host");
        std::fs::create_dir_all(&node).unwrap();
        std::fs::write(
            node.join("package.xml"),
            "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>chain_host</name>\n  \
             <version>0.1.0</version>\n  <description>d</description>\n  \
             <maintainer email=\"a@b.c\">m</maintainer>\n  <license>MIT</license>\n  \
             <depend>auo_msgs</depend>\n</package>\n",
        )
        .unwrap();
        // The metadata probe's codegen root (what the seed reads) and the
        // leaf's `generated/` tree (what the cargo road reads): one table,
        // because a bound is a property of the declaration, not of the road.
        let probe = ws.path().join("probe/nano_ros_c");
        let generated = ws.path().join("generated");
        for root in [&probe, &generated] {
            std::fs::create_dir_all(root.join("auo_msgs")).unwrap();
            std::fs::write(
                root.join("auo_msgs")
                    .join(rosidl_codegen::INVENTORY_JSON_NAME),
                &table_json,
            )
            .unwrap();
        }

        let inv = inventory(vec![
            sub("auo_msgs/msg/Small", "/small", Some(1)),
            sub("auo_msgs/msg/Mid", "/mid", Some(1)),
            companion(sub("auo_msgs/msg/Big", "/big_a", Some(1))),
            companion(sub("auo_msgs/msg/Big", "/big_b", Some(1))),
        ]);

        // `nros configure`'s seed, and the table paths its record names.
        let resolved = tempfile::tempdir().unwrap();
        let search = src.clone().into_os_string();
        crate::message_bound_knobs::write_west_seed_over(
            resolved.path(),
            std::slice::from_ref(&probe),
            std::slice::from_ref(&node),
            Some(&inv.to_cmake()),
            Some(&search),
            crate::message_bound_knobs::SeedBasis::ClosureAllowed,
        )
        .unwrap_or_else(|e| panic!("not seeded: {e:?}"));
        let record = std::fs::read_to_string(
            resolved
                .path()
                .join(crate::message_bound_knobs::RESOLVED_MESSAGE_BOUNDS_INPUTS_NAME),
        )
        .unwrap();
        let files = record
            .lines()
            .find_map(|l| l.strip_prefix("set(NROS_RESOLVED_BOUNDS_TABLE_FILES [==["))
            .and_then(|l| l.strip_suffix("]==])"))
            .unwrap_or_else(|| panic!("the record names no table files:\n{record}"));
        let seeded: Vec<std::path::PathBuf> = files.split(';').map(Into::into).collect();
        assert_eq!(
            seeded,
            vec![
                probe
                    .join("auo_msgs")
                    .join(rosidl_codegen::INVENTORY_JSON_NAME)
            ]
        );

        // The cmake road: `--from-model`, handed the seed's tables.
        let ceiling = rosidl_codegen::bounds::DEFAULT_SMALL_CLASS_CEILING;
        let image = |build_dir, tables| ModelImage {
            wiring: Wiring::Composed(&inv),
            bound_inventories: tables,
            horizon: ModelHorizon::new("a cmake entry"),
            ..unwired(
                build_dir,
                "chain_host_entry",
                &ParamDeclarations::Absent,
                InfraServices::default(),
            )
        };
        let (cmake_dir, bare_dir) = (ws.path().join("cmake"), ws.path().join("bare"));
        let cmake = write_for_model(&image(&cmake_dir, &seeded))
            .unwrap()
            .expect("a composed inventory always writes");
        let nros_sizing_descriptor::Fact::Stated(cmake_classes) =
            nros_sizing_descriptor::subscriber_payload_classes(&cmake.desc, ceiling)
        else {
            panic!(
                "the cmake road derived no payload classes: {:?}",
                nros_sizing_descriptor::subscriber_payload_classes(&cmake.desc, ceiling)
            );
        };

        // The cargo road: the leaf's join over its `generated/` tables.
        let cargo_tables = crate::leaf_payload_classes::generated_bound_tables(ws.path());
        let crate::leaf_payload_classes::PayloadClasses::Derived(cargo) =
            crate::leaf_payload_classes::join(&inv, ceiling, || {
                crate::leaf_payload_classes::bound_inventory_from_tables(&cargo_tables)
            })
        else {
            panic!("the cargo road derived no payload classes");
        };
        assert_eq!(
            (
                cmake_classes.large_count,
                cmake_classes.large_max,
                cmake_classes.small_max
            ),
            (cargo.large_count, cargo.large_max, cargo.small_max),
            "the two roads disagree about one image"
        );
        assert_eq!(
            (cargo.large_count, cargo.large_max, cargo.small_max),
            (2, 3616 + WRAPPER, 1572)
        );
        let cargo_rows: std::collections::BTreeMap<String, BoundState> =
            crate::leaf_payload_classes::bound_inventory_from_tables(&cargo_tables)
                .unwrap()
                .into_iter()
                .collect();
        for ep in cmake
            .desc
            .endpoints
            .iter()
            .filter(|e| e.kind == nros_sizing_descriptor::EndpointKind::Subscription)
        {
            let Some(BoundState::Bounded { rx, .. }) = cargo_rows.get(&ep.type_name) else {
                panic!("the cargo road prices no {}", ep.type_name);
            };
            let wrapper = if ep.topic.starts_with("/big_") {
                WRAPPER
            } else {
                0
            };
            assert_eq!(
                ep.wire_bound_bytes().stated(),
                Some(&(rx + wrapper)),
                "{}",
                ep.topic
            );
        }

        // Negative control: no table, which is what the cmake road handed the
        // writer for a Rust entry before -- every row refused, no classes.
        let bare = write_for_model(&image(&bare_dir, &[]))
            .unwrap()
            .expect("a composed inventory always writes");
        assert!(
            nros_sizing_descriptor::subscriber_payload_classes(&bare.desc, ceiling)
                .refusal()
                .is_some(),
            "a road handed no table derived payload classes"
        );
    }

    /// phase-486 W4 -- ONE writer for both shapes, so the stale rule holds
    /// across them: a contract's full file, then the contract deleted and no
    /// store, leaves NO file -- not the full one sizing from a deleted contract.
    #[test]
    fn a_deleted_contract_with_no_store_removes_the_full_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let inv = inventory(vec![]);
        let full = write_for_model(&ModelImage {
            wiring: Wiring::Composed(&inv),
            ..unwired(
                dir.path(),
                "img",
                &ParamDeclarations::Absent,
                InfraServices::default(),
            )
        })
        .unwrap()
        .expect("a composed inventory always writes, store or not");
        assert_eq!(full.desc.params.store().stated(), Some(&ParamStore::None));
        assert!(full.path.is_file());
        let gone = write_for_model(&unwired(
            dir.path(),
            "img",
            &ParamDeclarations::Absent,
            InfraServices::default(),
        ))
        .unwrap();
        assert!(gone.is_none());
        assert!(!full.path.exists(), "the full file outlived its contract");
    }

    /// RFC-0100 D12 -- the runtime's store-only file lands at the runtime path
    /// and names the entries it is the envelope of.
    #[test]
    fn a_shared_runtime_store_only_descriptor_names_its_entries() {
        let dir = tempfile::tempdir().unwrap();
        let entries = vec!["a_entry".to_string(), "b_entry".to_string()];
        let seeded = store_model("", "rate: 5");
        let written = write_for_runtime(
            &unwired(
                dir.path(),
                "runtime",
                &ParamDeclarations::Absent,
                InfraServices::from_model(&store_model("", ""))
                    .union(InfraServices::from_model(&seeded.clone())),
            ),
            &RuntimeComposition {
                entries: &entries,
                model_paths: &[],
                conflicts: &[],
            },
        )
        .unwrap()
        .expect("one image seeds a parameter");
        assert_eq!(
            written.path,
            nros_sizing_descriptor::runtime_descriptor_path(dir.path())
        );
        assert_eq!(written.desc.meta.composed_entries(), entries.as_slice());
        assert_eq!(
            written.desc.params.store().stated(),
            Some(&ParamStore::LaunchSeed)
        );
    }

    /// Issue 1706 (b) -- a launch `<param>` with no axis builds the store too.
    #[test]
    fn a_launch_param_seed_states_a_store_without_the_axis() {
        let p = store_of(&store_model("", "rate: 5"));
        assert_eq!(p.store().stated(), Some(&ParamStore::LaunchSeed));
        assert!(p.implies_store());
    }

    /// The negative control: no axis, no seed, no contract `params:` is the
    /// STATEMENT `none`, and a `qos_overrides.*` entry is not a seed -- it is
    /// lowered into the QoS table and never reaches the store.
    #[test]
    fn nothing_that_builds_a_store_states_none_and_a_qos_override_is_not_a_seed() {
        for (features, params) in [
            ("", ""),
            ("lifecycle", ""),
            ("", "qos_overrides./chatter.subscription.depth: 5"),
        ] {
            let p = store_of(&store_model(features, params));
            assert_eq!(
                p.store().stated(),
                Some(&ParamStore::None),
                "features `{features}`, params `{params}`"
            );
            assert!(!p.implies_store());
        }
    }

    /// Precedence and refusal: a contract count names `declared` even with
    /// the axis beside it; a REFUSED declaration refuses the store unless the
    /// axis or a seed answers on its own; and a producer that read no bringup
    /// and no declaration leaves the field ABSENT, not `none`.
    #[test]
    fn the_store_names_the_first_source_and_refuses_only_when_nothing_answers() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(10))]);
        let axis = InfraServices {
            param_services: true,
            ..InfraServices::default()
        };
        let declared = declared_params();
        let d = build(&DescriptorInputs {
            params: Some(&declared),
            infra: Some(axis),
            ..base(&inv)
        });
        assert_eq!(d.params.store().stated(), Some(&ParamStore::Declared));

        let refused = ParamDeclarations::Refused {
            reason: "1 of 2 nodes declare no `params:`: /b.".into(),
        };
        let d = build(&DescriptorInputs {
            params: Some(&refused),
            infra: Some(InfraServices::default()),
            ..base(&inv)
        });
        assert!(d.params.store().refusal().is_some_and(|r| r.contains("/b")));
        assert!(!d.params.implies_store());
        let d = build(&DescriptorInputs {
            params: Some(&refused),
            infra: Some(axis),
            ..base(&inv)
        });
        assert_eq!(d.params.store().stated(), Some(&ParamStore::ParamServices));

        let d = build(&base(&inv));
        assert_eq!(d.params.store().tag(), "absent");
    }

    /// RFC-0100 D12 -- a SHARED runtime builds a store when ANY image it is
    /// the envelope of does. The runtime's inventory is issue 1600's fold, whose
    /// families are the union over images, so the store needs no rule of its
    /// own; this pins that the union carries the seed.
    #[test]
    fn a_shared_runtime_builds_a_store_when_any_image_does() {
        let plain = store_model("", "");
        let seeded = store_model("", "rate: 5");
        let images: Vec<_> = [("plain", &plain), ("seeded", &seeded)]
            .iter()
            .map(|(src, m)| {
                (
                    src.to_string(),
                    EntityInventory::from_model(*src, &(*m).clone()),
                    ParamDeclarations::from_model(m),
                )
            })
            .collect();
        let frames: Vec<_> = [&plain, &seeded]
            .iter()
            .map(|m| {
                Some(crate::entity_inventory::ImageFrame::from_model(
                    &(**m).clone(),
                ))
            })
            .collect();
        let (runtime, _) =
            EntityInventory::new("metadata").shared_runtime_over_framed(&images, &frames);
        let d = build(&DescriptorInputs {
            params: Some(runtime.param_declarations()),
            infra: Some(runtime.infra()),
            ..model_only(&runtime)
        });
        assert_eq!(d.params.store().stated(), Some(&ParamStore::LaunchSeed));
        // And the round trip, so `store` is a legal key in a written file.
        let body = nros_sizing_descriptor::render(&d);
        assert!(body.contains("store = \"launch_seed\""), "{body}");
        let back = nros_sizing_descriptor::parse(&body, std::path::Path::new("<test>")).unwrap();
        assert!(back.params.implies_store());
    }

    // ---- RFC-0100 D12 (issue 1649) and issue 1595 ----------------------

    fn component(name: &str, decls: Vec<EntityDecl>) -> ComponentEntities {
        ComponentEntities {
            pkg: "demo".into(),
            component: name.into(),
            class: name.into(),
            declaration: Declaration::Stated(decls),
        }
    }

    fn inv_of(rows: Vec<ComponentEntities>) -> EntityInventory {
        let mut inv = EntityInventory::new("model");
        for r in rows {
            inv.insert(r);
        }
        inv
    }

    fn row_depth(inv: &EntityInventory, comp: &str) -> Option<u32> {
        inv.components()
            .into_iter()
            .find(|c| c.component == comp)
            .and_then(|c| c.declaration.entities().first().map(|d| d.depth))
            .flatten()
    }

    /// phase-519 W3b -- D12 rule 2 for the declared arrival rate: entries
    /// that agree keep it, entries that disagree refuse it on the row, so a
    /// shared runtime asks the XRCE agent for every sample rather than pacing
    /// one entry's endpoint at the other's rate.
    #[test]
    fn a_shared_runtime_refuses_an_ingress_its_entries_disagree_on() {
        let paced = |hz: f64| {
            let mut d = sub("std_msgs/msg/Int32", "/a", Some(1));
            d.arrival_rate = crate::queue_depth::RateMilliHz::from_hz(hz);
            d
        };
        let a = inv_of(vec![component("l", vec![paced(10.0)])]);
        let same = inv_of(vec![component("l", vec![paced(10.0)])]);
        let (out, conflicts) = reconcile_runtime_qos(
            &a,
            &[("a/m.yaml".into(), a.clone()), ("b/m.yaml".into(), same)],
        );
        assert!(conflicts.is_empty(), "{conflicts:?}");
        assert_eq!(
            build(&base(&out)).endpoints[0].arrival_rate_mhz().stated(),
            Some(&10_000)
        );

        let other = inv_of(vec![component("l", vec![paced(20.0)])]);
        let (out, conflicts) = reconcile_runtime_qos(
            &a,
            &[("a/m.yaml".into(), a.clone()), ("b/m.yaml".into(), other)],
        );
        assert!(
            conflicts.iter().any(|c| c.field == "arrival_rate_mhz"),
            "{conflicts:?}"
        );
        let mut desc = build(&base(&out));
        refuse_conflicts(&mut desc, &conflicts);
        let ep = &desc.endpoints[0];
        assert_eq!(ep.arrival_rate_mhz().stated(), None);
        assert!(
            ep.arrival_rate_mhz()
                .refusal()
                .unwrap()
                .contains("rather than taking the max")
        );
    }

    /// D12 rule 2 -- two images that declare the SAME depth for one
    /// component's subscription agree, and the composed row keeps it.
    #[test]
    fn a_shared_runtime_keeps_a_depth_its_entries_agree_on() {
        let a = inv_of(vec![component(
            "l",
            vec![sub("std_msgs/msg/Int32", "/a", Some(5))],
        )]);
        let b = inv_of(vec![component(
            "l",
            vec![sub("std_msgs/msg/Int32", "/a", Some(5))],
        )]);
        let (out, conflicts) = reconcile_runtime_qos(
            &a,
            &[("a/m.yaml".into(), a.clone()), ("b/m.yaml".into(), b)],
        );
        assert!(conflicts.is_empty(), "{conflicts:?}");
        assert_eq!(row_depth(&out, "l"), Some(5));
    }

    /// D12 rule 2 -- a DISAGREEMENT is refused naming both models, never
    /// maxed. Keyed on the component and the type rather than the topic: a
    /// remap gives the same subscription `/a` in one image and `/b` in the
    /// other, and a topic-keyed comparison would let the union price the
    /// depth-50 image at 1.
    #[test]
    fn a_shared_runtime_refuses_a_depth_its_entries_disagree_on_even_across_a_remap() {
        let a = inv_of(vec![component(
            "l",
            vec![sub("std_msgs/msg/Int32", "/a", Some(1))],
        )]);
        let b = inv_of(vec![component(
            "l",
            vec![sub("std_msgs/msg/Int32", "/b", Some(50))],
        )]);
        let (out, conflicts) = reconcile_runtime_qos(
            &a,
            &[("a/m.yaml".into(), a.clone()), ("b/m.yaml".into(), b)],
        );
        assert_eq!(
            row_depth(&out, "l"),
            None,
            "the composed row must not keep either depth"
        );
        let depth: Vec<_> = conflicts.iter().filter(|c| c.field == "depth").collect();
        assert_eq!(depth.len(), 1, "{conflicts:?}");
        assert!(depth[0].detail.contains("a/m.yaml"), "{}", depth[0].detail);
        assert!(depth[0].detail.contains("b/m.yaml"), "{}", depth[0].detail);
        assert!(depth[0].detail.contains("50"), "{}", depth[0].detail);

        // ...and the DESCRIPTOR refuses it on the row, with the receive region
        // that is sized from it -- the consumer prices its worst case.
        let mut desc = build(&base(&out));
        refuse_conflicts(&mut desc, &conflicts);
        let ep = &desc.endpoints[0];
        assert!(
            ep.depth()
                .refusal()
                .unwrap()
                .contains("rather than taking the max"),
            "{:?}",
            ep.depth()
        );
        assert!(ep.storage_bytes().refusal().is_some());
        assert_eq!(ep.depth().stated(), None);
    }

    /// Issue 1564's rule, held on the descriptor: silence is not a declaration,
    /// so it contradicts nothing, and a composed row that is silent takes the
    /// value the other image states.
    #[test]
    fn a_silent_image_does_not_contradict_a_stated_depth() {
        let a = inv_of(vec![component(
            "l",
            vec![sub("std_msgs/msg/Int32", "/a", None)],
        )]);
        let b = inv_of(vec![component(
            "l",
            vec![sub("std_msgs/msg/Int32", "/a", Some(7))],
        )]);
        let (out, conflicts) = reconcile_runtime_qos(
            &a,
            &[("a/m.yaml".into(), a.clone()), ("b/m.yaml".into(), b)],
        );
        assert!(conflicts.is_empty(), "{conflicts:?}");
        assert_eq!(row_depth(&out, "l"), Some(7));
    }

    /// A `history` disagreement takes the depth with it: a depth priced for a
    /// `keep_last` image is the under-size of the `keep_all` one.
    #[test]
    fn a_history_disagreement_also_refuses_the_depth() {
        let mut keep_all = sub("std_msgs/msg/Int32", "/a", Some(5));
        keep_all.history = Some(QoSHistoryPolicy::KeepAll);
        let a = inv_of(vec![component(
            "l",
            vec![sub("std_msgs/msg/Int32", "/a", Some(5))],
        )]);
        let b = inv_of(vec![component("l", vec![keep_all])]);
        let (out, conflicts) = reconcile_runtime_qos(
            &a,
            &[("a/m.yaml".into(), a.clone()), ("b/m.yaml".into(), b)],
        );
        assert!(
            conflicts.iter().any(|c| c.field == "history"),
            "{conflicts:?}"
        );
        assert_eq!(row_depth(&out, "l"), None);
        let mut desc = build(&base(&out));
        refuse_conflicts(&mut desc, &conflicts);
        assert!(desc.endpoints[0].history().refusal().is_some());
        assert!(desc.endpoints[0].depth().refusal().is_some());
    }

    /// Issue 1595 -- `[types] max_wire_bound_bytes` is the largest bound over
    /// the whole REGISTERED closure, not over the endpoint rows: the 4096-byte
    /// type is one this image only publishes (no row names it), and
    /// `DEFAULT_TX_BUF` aliases `RX_BUF`, so it still has to fit.
    #[test]
    fn the_closure_bound_covers_a_type_no_endpoint_row_names() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(1))]);
        let mut inputs = base(&inv);
        inputs.bounds.push(bounded("big/msg/Blob", 4096));
        let desc = build(&inputs);
        assert_eq!(desc.types.max_wire_bound_bytes().stated(), Some(&4096));
        // Same rule as the cargo leaf's take buffer -- called, not restated.
        let leaf = crate::leaf_take_buffer::derive(|| Ok(inputs.bounds.clone()));
        assert_eq!(leaf, crate::leaf_take_buffer::TakeBuffer::Derived(4096));
    }

    /// ...and refuses, naming the TYPE, when one registered type is open --
    /// a maximum over the types that did answer is the under-size D6 forbids.
    #[test]
    fn one_unbounded_type_in_the_closure_refuses_the_closure_bound() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(1))]);
        let mut inputs = base(&inv);
        inputs.bounds.push((
            "open/msg/Text".into(),
            BoundState::Unbounded {
                reason: "member `data` is an unbounded string".into(),
            },
        ));
        let desc = build(&inputs);
        let f = desc.types.max_wire_bound_bytes();
        assert_eq!(f.stated(), None);
        assert!(f.refusal().unwrap().contains("open/msg/Text"), "{f:?}");
    }

    /// ...and naming the TABLE when a registered table is absent (the cmake
    /// road's first-configure state, issue 1647).
    #[test]
    fn a_missing_bound_table_refuses_the_closure_bound_naming_it() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(1))]);
        let mut inputs = base(&inv);
        inputs.bounds.clear();
        inputs.bounds_error = Some("std_msgs/nros_message_bounds.json not on disk yet".into());
        let desc = build(&inputs);
        let f = desc.types.max_wire_bound_bytes();
        assert!(
            f.refusal()
                .unwrap()
                .contains("std_msgs/nros_message_bounds.json"),
            "{f:?}"
        );
    }

    // ---- issue 1655 — the image-wide derived counts -------------------

    /// Each new `[image]` field is the `derive` fact the carrier of the same
    /// name delivers — never a second count over rows.
    #[test]
    fn the_image_wide_counts_are_the_derivation_the_carriers_deliver() {
        let mut timer = EntityDecl::bare(EntityKind::Timer, None, None);
        timer.name = Some("tick".into());
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(1)), timer]);
        let crate::entity_inventory::Derivation::Derived(k) = inv.derive() else {
            panic!("a fully declared inventory derives");
        };
        let desc = build(&model_only(&inv));
        let img = &desc.image;
        assert_eq!(img.callback_slots().stated(), Some(&k.max_cbs));
        assert_eq!(img.action_client_slots().stated(), Some(&k.heavy_slots));
        assert_eq!(img.publisher_count().stated(), Some(&k.max_publishers));
        assert_eq!(img.sched_context_count().stated(), Some(&k.max_sc));
        assert_eq!(img.cell_entities().stated(), Some(&k.max_cell_entities));
        assert_eq!(
            img.service_server_queryables().stated(),
            Some(&k.local_query_servers)
        );
        // The timer has no row, and still counts: the reason it is a field.
        assert_eq!(desc.endpoints.len(), 1);
        assert_eq!(k.max_cbs, 2, "a subscription and a timer each take a slot");
    }

    /// The standalone-leaf DECLARATION road REFUSES them: no carrier ever
    /// delivered them there, so stating them would shrink builtin-sized tables
    /// from a declaration checked only for its queryables (issue 1378).
    #[test]
    fn the_leaf_declaration_road_does_not_introduce_image_counts() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(1))]);
        let mut inputs = model_only(&inv);
        inputs.horizon = Some(ModelHorizon::for_leaf_declaration(
            "a standalone cmake leaf",
        ));
        let desc = build(&inputs);
        for f in [
            desc.image.callback_slots(),
            desc.image.publisher_count(),
            desc.image.sched_context_count(),
            desc.image.cell_entities(),
        ] {
            assert!(
                !f.refusal().unwrap().contains("1655"),
                "no tracker id in user text: {f:?}"
            );
        }
        // ...while the counts that road already stated stay stated -- and
        // the service-server queryables, whose carrier DOES reach that road.
        assert!(desc.image.node_count().is_stated());
        assert!(desc.image.service_server_queryables().is_stated());
    }

    /// Issue 2043 -- the same leaf road with its entities taken from its
    /// CENSUS states them: the program was run, so the counts are observed.
    #[test]
    fn the_leaf_census_road_states_image_counts() {
        let inv = inventory(vec![sub("std_msgs/msg/String", "/chatter", Some(1))]);
        let crate::entity_inventory::Derivation::Derived(k) = inv.derive() else {
            panic!("a fully declared inventory derives");
        };
        let mut inputs = model_only(&inv);
        inputs.horizon = Some(ModelHorizon::for_leaf_census("a standalone cmake leaf"));
        let desc = build(&inputs);
        assert_eq!(desc.image.callback_slots().stated(), Some(&k.max_cbs));
        assert_eq!(
            desc.image.publisher_count().stated(),
            Some(&k.max_publishers)
        );
        assert_eq!(
            desc.image.entity_liveliness_tokens().stated(),
            Some(&k.entity_liveliness_tokens)
        );
    }
}

/// Issue 1970 -- the most sched tasks a per-sched-task-sized image carries: the C/C++
/// header publishes `SCHED_TASK_BACKING_SIZE_0..7` (`nros::sizes`).
pub const MAX_SIZED_SCHED_TASKS: usize = 8;

/// Issue 1970 -- one sched task as `codegen entry`'s priority record states it: its
/// name and the node names it hosts, in the sched task table's order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchedTaskMembers {
    pub name: String,
    pub nodes: Vec<String>,
}

/// Issue 1970 -- the sched tasks a `codegen entry` priority record
/// (`nros_priority_plan.json`, beside the generated TU) names, when the
/// entry's board runs per-sched-task-sized sched tasks; `None` for an entry with no sched task
/// table, or one whose runner has no per-sched-task twin
/// (`CAbiRunners::run_sched_tasks_backed`), or more sched tasks than
/// [`MAX_SIZED_SCHED_TASKS`].
pub fn sched_tasks_from_priority_record(text: &str) -> Option<Vec<SchedTaskMembers>> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let key = v.get("sched_task_key")?.as_str()?;
    let family = nros_entry_lower::board_family(key).ok()?;
    family.c_abi_runners()?.run_sched_tasks_backed?;
    let sched_tasks: Vec<SchedTaskMembers> = v
        .get("sched_tasks")?
        .as_array()?
        .iter()
        .map(|t| {
            let name = t.get("name")?.as_str()?.to_string();
            let mut nodes: Vec<String> = t
                .get("members")?
                .as_array()?
                .iter()
                .filter_map(|m| m.get(0)?.as_str().map(str::to_string))
                .collect();
            nodes.sort();
            nodes.dedup();
            Some(SchedTaskMembers { name, nodes })
        })
        .collect::<Option<_>>()?;
    (!sched_tasks.is_empty() && sched_tasks.len() <= MAX_SIZED_SCHED_TASKS).then_some(sched_tasks)
}

/// Issue 1970 -- the `[[sched_task]]` rows: each sched task's own facts, composed by the
/// image's derivation (`EntityInventory::derive`) over the components the
/// sched task hosts, and the parameter store over the nodes it hosts
/// (`ParamDeclarations::sizing`).
///
/// All or nothing (`Err` names why): a sched task whose members the inventory does
/// not cover, or whose derivation refuses, leaves the image on one executor
/// size, which is the shape before this issue rather than a short sched task.
pub fn sched_task_rows(
    inventory: &EntityInventory,
    sched_tasks: &[SchedTaskMembers],
) -> Result<Vec<nros_sizing_descriptor::SchedTask>, String> {
    use crate::entity_inventory::Derivation;
    fn bare(s: &str) -> &str {
        s.rsplit('/').next().unwrap_or(s)
    }
    let mut out = Vec::with_capacity(sched_tasks.len());
    for t in sched_tasks {
        let hosts = |name: &str| t.nodes.iter().any(|n| bare(n) == bare(name));
        let rows: Vec<ComponentEntities> = inventory
            .components()
            .into_iter()
            .filter(|c| hosts(&c.pkg) || hosts(&c.component))
            .cloned()
            .collect();
        let covered = |n: &String| {
            rows.iter()
                .any(|c| bare(&c.pkg) == bare(n) || bare(&c.component) == bare(n))
        };
        if let Some(missing) = t.nodes.iter().find(|n| !covered(n)) {
            return Err(format!(
                "sched task `{}` hosts `{missing}`, which no component of the entity inventory names",
                t.name
            ));
        }
        let own = inventory.with_components(rows.clone());
        let k = match own.derive() {
            Derivation::Derived(k) => k,
            Derivation::Refused { reason } => {
                return Err(format!("sched task `{}`: {reason}", t.name));
            }
        };
        let mut img = nros_sizing_descriptor::Image::default();
        img.set_node_count(Some(k.max_nodes))
            .set_callback_slots(Some(k.max_cbs))
            .set_action_client_slots(Some(k.heavy_slots));
        for (field, kind) in ENTITY_COUNT_FIELDS {
            set_entity_count(
                &mut img,
                field,
                crate::entity_inventory::arena_priced_count(&k.per_kind, kind).unwrap_or(0),
            );
        }
        let mut subscription_topics: Vec<String> = rows
            .iter()
            .flat_map(|c| c.declaration.entities().iter())
            .filter(|e| e.kind == EntityKind::Subscription)
            .filter_map(|e| e.topic().map(str::to_string))
            .collect();
        subscription_topics.sort();
        subscription_topics.dedup();
        let param_slots = match inventory.param_declarations() {
            ParamDeclarations::Declared { nodes, params } => ParamDeclarations::Declared {
                nodes: nodes.iter().filter(|n| hosts(n)).cloned().collect(),
                params: params.iter().filter(|p| hosts(&p.node)).cloned().collect(),
            }
            .sizing()
            .map(|s| s.max_parameters),
            _ => None,
        };
        out.push(nros_sizing_descriptor::SchedTask {
            name: t.name.clone(),
            nodes: t.nodes.clone(),
            subscription_topics,
            param_slots,
            image: img,
        });
    }
    Ok(out)
}

// Issue 2650.
#[cfg(test)]
mod description_len_tests {
    use super::*;

    fn derived(prose: ParamProse) -> Params {
        let mut p = Params::default();
        compose_description_len(&mut p, &prose);
        p
    }

    /// A complete watch states the longest description, floored above zero and
    /// capped at what a describe reply can carry.
    #[test]
    fn a_complete_watch_states_the_longest_description_within_bounds() {
        let at = |n| {
            derived(ParamProse::Watched {
                description_max_len: n,
            })
            .max_param_description_len()
            .stated()
            .copied()
        };
        assert_eq!(at(40), Some(40));
        assert_eq!(
            at(0),
            Some(PARAM_DESCRIPTION_LEN_FLOOR),
            "watched and saw none: the floor, never 0 and never the 256 default"
        );
        assert_eq!(
            at(PARAM_DESCRIPTION_LEN_CAP + 100),
            Some(PARAM_DESCRIPTION_LEN_CAP)
        );
    }

    /// An incomplete watch refuses and an absent one says nothing, so the
    /// consumer keeps its default rather than sizing below a description
    /// nobody saw.
    #[test]
    fn an_incomplete_or_absent_watch_refuses() {
        let unknown = derived(ParamProse::Unknown("node `/x` has no sidecar".into()));
        let why = unknown
            .max_param_description_len()
            .refusal()
            .expect("refused")
            .to_string();
        assert!(why.contains("/x"), "carries the reason: {why}");

        // Never asked is ABSENT: no refusal in a descriptor whose image nobody
        // probed.
        assert_eq!(
            derived(ParamProse::NotConsulted).max_param_description_len(),
            nros_sizing_descriptor::Fact::Absent
        );
    }
}

#[cfg(test)]
mod sched_task_row_tests {
    use super::*;
    use crate::entity_inventory::EntityDecl;

    fn node(inv: &mut EntityInventory, name: &str, decls: Vec<EntityDecl>) {
        inv.insert(ComponentEntities {
            pkg: format!("/{name}"),
            component: name.into(),
            class: String::new(),
            declaration: Declaration::Stated(decls),
        });
    }

    fn sub(topic: &str) -> EntityDecl {
        EntityDecl::bare(
            EntityKind::Subscription,
            Some("nav_msgs/msg/Odometry".into()),
            Some(topic.into()),
        )
    }

    fn timer() -> EntityDecl {
        EntityDecl::bare(EntityKind::Timer, None, None)
    }

    fn server(name: &str) -> EntityDecl {
        EntityDecl::bare(
            EntityKind::ServiceServer,
            Some("tier4_system_msgs/srv/OperateMrm".into()),
            Some(name.into()),
        )
    }

    /// The safety island's split: the 30 Hz emergency operator alone, the
    /// handler and the comfortable operator together.
    fn island() -> EntityInventory {
        let mut inv = EntityInventory::new("model");
        node(
            &mut inv,
            "mrm_handler",
            vec![sub("/a"), sub("/b"), sub("/c"), timer()],
        );
        node(
            &mut inv,
            "mrm_comfortable_stop_operator",
            vec![sub("/odom"), server("/comfortable/operate"), timer()],
        );
        node(
            &mut inv,
            "mrm_emergency_stop_operator",
            vec![
                sub("/odom"),
                sub("/cmd"),
                server("/emergency/operate"),
                timer(),
            ],
        );
        inv
    }

    fn sched_tasks() -> Vec<SchedTaskMembers> {
        vec![
            SchedTaskMembers {
                name: "mrm".into(),
                nodes: vec!["mrm_comfortable_stop_operator".into(), "mrm_handler".into()],
            },
            SchedTaskMembers {
                name: "estop".into(),
                nodes: vec!["mrm_emergency_stop_operator".into()],
            },
        ]
    }

    #[test]
    fn each_sched_task_states_its_own_members_facts() {
        let rows = sched_task_rows(&island(), &sched_tasks()).unwrap();
        let (mrm, estop) = (&rows[0], &rows[1]);
        assert_eq!(mrm.name, "mrm");
        assert_eq!(mrm.image.node_count().stated(), Some(&2));
        assert_eq!(mrm.image.subscription_entities().stated(), Some(&4));
        assert_eq!(mrm.image.timer_entities().stated(), Some(&2));
        assert_eq!(mrm.image.service_server_entities().stated(), Some(&1));
        assert_eq!(mrm.subscription_topics, vec!["/a", "/b", "/c", "/odom"]);
        assert_eq!(estop.image.node_count().stated(), Some(&1));
        assert_eq!(estop.image.subscription_entities().stated(), Some(&2));
        assert_eq!(estop.image.service_server_entities().stated(), Some(&1));
        assert_eq!(estop.subscription_topics, vec!["/cmd", "/odom"]);
        // The callback slots split exactly: what the image derives is the sum.
        let image = match island().derive() {
            crate::entity_inventory::Derivation::Derived(k) => k.max_cbs,
            _ => panic!("the island derives"),
        };
        assert_eq!(
            mrm.image.callback_slots().stated().unwrap()
                + estop.image.callback_slots().stated().unwrap(),
            image
        );
        // No contract `params:` here, so no sched task states a store.
        assert_eq!(mrm.param_slots, None);
    }

    #[test]
    fn a_sched_task_hosting_a_node_the_inventory_does_not_name_is_refused() {
        let mut t = sched_tasks();
        t[1].nodes.push("ghost".into());
        let e = sched_task_rows(&island(), &t).unwrap_err();
        assert!(e.contains("`ghost`"), "{e}");
    }

    #[test]
    fn only_a_board_with_a_per_sched_task_runner_reads_the_record() {
        let record = |key: &str| {
            format!(
                r#"{{"version":1,"sched_task_key":"{key}","sched_tasks":[
                    {{"name":"estop","members":[["mrm_emergency_stop_operator","main"]]}},
                    {{"name":"mrm","members":[["mrm_handler","main"],
                                              ["mrm_comfortable_stop_operator","main"]]}}]}}"#
            )
        };
        let t = sched_tasks_from_priority_record(&record("zephyr")).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].name, "estop");
        assert_eq!(
            t[1].nodes,
            vec!["mrm_comfortable_stop_operator", "mrm_handler"]
        );
        assert_eq!(sched_tasks_from_priority_record(&record("freertos")), None);
        // An entry with no sched task table writes `"sched_tasks": []`.
        assert_eq!(
            sched_tasks_from_priority_record(r#"{"sched_task_key":"zephyr","sched_tasks":[]}"#),
            None
        );
    }
}
