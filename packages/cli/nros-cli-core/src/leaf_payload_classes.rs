//! Issue 1125 — the zenoh payload classes for a CARGO LEAF, derived from what
//! it subscribes to.
//!
//! # What was missing
//!
//! Issue 0827 gave a cargo leaf a derived pool budget, and
//! [`crate::leaf_entity_env`] renders it into a gitignored `[env]` sidecar. That
//! budget is computed from the ENTITY inventory alone, which counts
//! subscriptions and knows nothing about their SIZE — so it can answer
//! `ZPICO_MAX_SUBSCRIBERS` and cannot answer `ZPICO_MAX_LARGE_SUBSCRIBERS`.
//!
//! "Large" is not a property of the declaration. It is a property of the TYPE's
//! `rx` bound relative to the class split
//! ([`rosidl_codegen::bounds::DEFAULT_SMALL_CLASS_CEILING`]), which is the
//! MESSAGE-BOUND inventory's question. The CMake lane joins the two
//! (`_nros_bounds_join_subscribed` in `cmake/NanoRosMessageBounds.cmake`); this
//! module is the same join for a leaf that has no CMake at all.
//!
//! Measured cost of not having it: `examples/linux/rust/talker`, a node with
//! ONE publisher and NO subscription, links
//! `nros_rmw_zenoh::shim::subscriber::LARGE_PAYLOADS` at **131,072 B** — the
//! crate default `MAX_LARGE_SUBSCRIBERS` (2) × `SUBSCRIBER_RING_DEPTH` (4) ×
//! `SUBSCRIBER_LARGE_SIZE` (16,384) — for a class it can never route a single
//! subscription into.
//!
//! # Where the bounds come from
//!
//! `nros sync` runs codegen BEFORE it renders the sidecar, and codegen writes
//! [`rosidl_codegen::INVENTORY_JSON_NAME`] into every generated package. So the
//! join key and the join table are both on disk beside the leaf by the time
//! this runs. Nothing is compiled to read them.
//!
//! # Why all three knobs move together
//!
//! The runtime routes on `min(ZPICO_SUBSCRIBER_SIZE_THRESHOLD,
//! NROS_SUBSCRIBER_BUFFER_BYTES)` (`SMALL_CLASS_CEILING` in
//! `shim/subscriber.rs`, issue 0841), NOT on the threshold alone. Publishing
//! the large COUNT while leaving the small BLOCK at its 1024-byte default would
//! classify a 1,500-byte subscribed type "small" here and route it LARGE at
//! runtime — into a class this derivation just declared empty, which
//! `alloc_payload_block` then refuses at `create_subscription`. Deriving the
//! small block from the same join is what makes the classification and the
//! routing the same predicate. That is exactly why
//! `_nros_bounds_publish_payload_classes` publishes the three together, and it
//! is the reason this module does not publish a subset.
//!
//! # Refusing
//!
//! Every failure is a REFUSAL that leaves the crate defaults standing, because
//! the defaults are LARGE. A pool short of what the image receives is not a
//! smaller pool — it is a `SubscriberCreationFailed` at registration.

use std::path::{Path, PathBuf};

use rosidl_codegen::bounds::{BoundState, DEFAULT_SMALL_CLASS_CEILING, bounds_from_json};

use crate::entity_inventory::{EntityInventory, ReceivedTypes};

/// The directory `nros sync` writes generated message crates into.
///
/// The same name `cmd::ws::is_generated_path` keys on, and the default of
/// `nros sync --generated-base`.
const GENERATED_DIR: &str = "generated";

/// The zenoh payload classes for one leaf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadClasses {
    Derived(DerivedPayloadClasses),
    /// Nothing may be sized. The reason is reported once, at sync.
    Refused {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DerivedPayloadClasses {
    /// Subscribing ENTITIES whose type's `rx` bound is over the ceiling, so
    /// each needs its own `large` block. Entities, not distinct types: two
    /// subscriptions on one large type need two blocks, and a type count would
    /// under-reserve by exactly the duplicates.
    ///
    /// ZERO IS AN ANSWER, not an abstention — phase-403 W4 removed this knob's
    /// floor on the measured ground that `alloc_payload_block` bounds-checks
    /// the class index BEFORE subscripting `LARGE_PAYLOADS`, so a zero-length
    /// pool returns `None` and is never indexed. It is emitted unfloored, and
    /// [`crate::entity_inventory::c_array_pool_floor`] is deliberately NOT
    /// applied: that floor belongs to the fixed C arrays in `zpico.c`, and this
    /// is a Rust static that is legal at length zero (issues 1015 / 1033).
    pub large_count: usize,
    /// The largest `rx` among those, or 0 when there are none.
    pub large_max: usize,
    /// The largest `rx` AT OR UNDER the ceiling among the subscribed set, or 0
    /// when nothing subscribed fits under it (including "nothing subscribes").
    pub small_max: usize,
    /// How many subscribing entities the join saw. Reported, not sized from.
    pub subscribed: usize,
}

impl PayloadClasses {
    pub fn tag(&self) -> &'static str {
        match self {
            PayloadClasses::Derived(_) => "derived",
            PayloadClasses::Refused { .. } => "refused",
        }
    }
}

/// Every `pkg/msg/Name` -> bound row this leaf's `generated/` tree prices.
///
/// One level deep: `nros sync --generated-base generated` writes one directory per
/// ament package with the artifact at its root.
pub fn leaf_bound_inventory(leaf: &Path) -> Result<Vec<(String, BoundState)>, String> {
    bound_inventory_from_tables(&generated_bound_tables(leaf))
}

/// Every `pkg/msg/Name` -> bound row the given tables price.
///
/// The projection [`leaf_bound_inventory`] makes over a leaf's `generated/`,
/// for a caller that found its tables another way: the workspace road hands
/// in the image's own closure ([`image_closure_bound_tables`], issue 2298).
pub fn bound_inventory_from_tables(
    tables: &[PathBuf],
) -> Result<Vec<(String, BoundState)>, String> {
    Ok(bound_rows_from_tables(tables)?
        .into_iter()
        .map(|r| (r.type_name, r.bound))
        .collect())
}

/// The WHOLE row, for a consumer that needs more of it than the bound.
///
/// phase-454 W6.c wants `cyclone_schema_shape` from the same files, and reading
/// them twice is how the two answers come to describe different trees. So the
/// read lives here once and [`leaf_bound_inventory`] projects, rather than the
/// other way round.
pub fn leaf_bound_rows(leaf: &Path) -> Result<Vec<rosidl_codegen::bounds::TypeBoundEntry>, String> {
    bound_rows_from_tables(&generated_bound_tables(leaf))
}

/// phase-457-payload W2 — the bound tables a `<root>/generated/` tree holds.
///
/// The DISCOVERY half of the cargo roads: a single-package leaf and a cargo
/// workspace both keep one directory per ament package under `generated/`,
/// with codegen's table at its root, so one walk serves both. What is READ
/// is [`bound_rows_from_tables`], which the cmake roads share too.
///
/// A package directory with no table is skipped rather than refused: it is not
/// part of what this tree prices. No `generated/` at all is an empty list, not
/// an error — a leaf with no message dependency has none, and also has no
/// typed subscription to price; the caller refuses on the LOOKUP MISS instead,
/// which names the type.
///
/// A workspace's tree may hold packages a given image does not link. That is
/// safe: every consumer looks a type up by NAME for the endpoints the image
/// declares, so an extra table is a row nothing reads — `[types]`'s counts are
/// keyed on the image's endpoints, not on the tables handed in.
pub fn generated_bound_tables(root: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(root.join(GENERATED_DIR)) else {
        return Vec::new();
    };
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    entries.sort();
    entries
        .into_iter()
        .map(|pkg| pkg.join(rosidl_codegen::INVENTORY_JSON_NAME))
        .filter(|path| path.is_file())
        .collect()
}

/// phase-457-payload W2 — read explicit bound tables. THE reader both roads use.
///
/// The leaf road finds its tables under `generated/`; the model road is handed
/// the tables its interface closure REGISTERED (`NROS_MESSAGE_BOUNDS_FRAGMENTS`,
/// each fragment's JSON sibling). Two discoveries, one read, so the two roads
/// cannot come to describe the same table differently — which is what
/// re-deriving a bound on the model road would have risked, and why the phase
/// exported the closure instead.
///
/// **Every table must be on disk, or none is read.** A table the caller named
/// and this process cannot find is a package in the closure whose bound is not
/// known yet, and a partial table turns a priced type into an unpriced one. The
/// `Err` names every missing path, so the refusal it becomes says WHICH
/// package's build has not run. This is also the aggregator's rule for the same
/// list (`NanoRosMessageBounds.cmake`: an absent fragment is "a promise rather
/// than a fact"), so the two consumers of one list agree about what is pending.
///
/// A table that IS present and malformed, or of another schema, refuses the
/// whole set for the same reason.
pub fn bound_rows_from_tables(
    tables: &[PathBuf],
) -> Result<Vec<rosidl_codegen::bounds::TypeBoundEntry>, String> {
    let missing: Vec<String> = tables
        .iter()
        .filter(|t| !t.is_file())
        .map(|t| table_label(t))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "{} registered bound table(s) not on disk yet, so the closure's bounds are \
             incomplete and none are read: {}. On the non-Zephyr cmake lane the table is a \
             BUILD-time output -- it appears after the first build and is read from the next \
             configure on",
            missing.len(),
            missing.join(", ")
        ));
    }
    let mut out = Vec::new();
    for path in tables {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("reading {}: {e}", table_label(path)))?;
        // A malformed or wrong-schema artifact REFUSES the whole set rather
        // than contributing a subset: a partial table turns a priced type into
        // an unpriced one, and the two refusals say different things.
        let rows = bounds_from_json(&text).map_err(|e| format!("{}: {e}", table_label(path)))?;
        out.extend(rows);
    }
    Ok(out)
}

/// How a bound table is NAMED in a refusal: `<package dir>/<file>`.
///
/// Never the absolute path. A refusal reason is written into the sizing
/// descriptor, and the descriptor must be byte-identical across two checkouts
/// of one tree at different paths (issue 0320) — `write_for_model` refuses to
/// write one that names the checkout, which is how this was found. The
/// table's parent directory is its package's generated output, so its name is
/// exactly what a reader needs: WHICH package's build has not run.
fn table_label(path: &Path) -> String {
    let file = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    match path.parent().and_then(|d| d.file_name()) {
        Some(pkg) => format!("{}/{file}", pkg.to_string_lossy()),
        None => file,
    }
}

/// ONE projection of a read into the two tables a descriptor carries.
///
/// The bound and the schema shape come from the same rows, and both roads
/// split them here -- so neither can come to price a type with one table and
/// describe its shape with another.
#[allow(clippy::type_complexity)]
pub fn project_bound_rows(
    rows: Vec<rosidl_codegen::bounds::TypeBoundEntry>,
) -> (
    Vec<(String, BoundState)>,
    Vec<(String, Option<rosidl_codegen::schema_value::SchemaShape>)>,
) {
    let bounds = rows
        .iter()
        .map(|r| (r.type_name.clone(), r.bound.clone()))
        .collect();
    let shapes = rows.into_iter().map(|r| (r.type_name, r.shape)).collect();
    (bounds, shapes)
}

/// The join: this leaf's subscribed types, classified against the split.
///
/// `ceiling` is the small/large split — [`DEFAULT_SMALL_CLASS_CEILING`] unless
/// a caller states another, the same shape as
/// `nros_derive_message_bound_knobs(SMALL_CLASS_CEILING ...)`.
pub fn payload_classes_for_leaf(leaf: &Path, inv: &EntityInventory) -> PayloadClasses {
    payload_classes_over(&generated_bound_tables(leaf), inv)
}

/// [`payload_classes_for_leaf`] over tables the caller found: the workspace
/// road's image closure (issue 2298). One join for both roads.
pub fn payload_classes_over(tables: &[PathBuf], inv: &EntityInventory) -> PayloadClasses {
    join(inv, DEFAULT_SMALL_CLASS_CEILING, || {
        bound_inventory_from_tables(tables)
    })
}

/// Issue 2298 — the bound tables of ONE IMAGE's message closure in a workspace.
///
/// A cargo leaf's `generated/` tree is its closure: `nros configure` writes
/// one package per message dependency of that leaf. A workspace's
/// `generated/` is the union over every member, so reading all of it sizes an
/// image for types it never links -- and, since one unbounded type refuses
/// the whole take buffer, it refused the take buffer for every image (38
/// unbounded types in `examples/workspaces/rust`, measured in phase-531 W5).
///
/// The closure starts from `seeds`, the node packages the image's launch
/// selects, and follows two edges:
///
/// * a WORKSPACE package's `<depend>` / `<*_depend>` names (`depends_of`
///   answers for a name that is a workspace package, `None` otherwise);
/// * a GENERATED package's own path dependencies on its siblings, which is
///   how `std_msgs` reaches `builtin_interfaces`: the generated crates carry
///   no `package.xml`, and their manifest is the record codegen wrote.
///
/// A name in neither place (a nano-ros crate, an ament package with no
/// messages) is not part of what this image prices and is skipped, as
/// [`generated_bound_tables`] skips a package with no table. The result is
/// sorted, so two runs over one tree hand the readers the same list.
pub fn image_closure_bound_tables(
    root: &Path,
    seeds: impl IntoIterator<Item = String>,
    depends_of: impl Fn(&str) -> Option<Vec<String>>,
) -> Vec<PathBuf> {
    let generated = root.join(GENERATED_DIR);
    let mut seen = std::collections::BTreeSet::new();
    let mut tables = std::collections::BTreeSet::new();
    let mut queue: Vec<String> = seeds.into_iter().collect();
    while let Some(name) = queue.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some(deps) = depends_of(&name) {
            queue.extend(deps);
        }
        let pkg = generated.join(&name);
        let table = pkg.join(rosidl_codegen::INVENTORY_JSON_NAME);
        if table.is_file() {
            tables.insert(table);
        }
        queue.extend(generated_sibling_deps(&pkg, &generated));
    }
    tables.into_iter().collect()
}

/// phase-531 W6 — the interface packages of ONE IMAGE's message closure, in
/// DEPENDENCY ORDER (every package after the ones it depends on).
///
/// The same walk as [`image_closure_bound_tables`] (seeded from the node
/// packages, through the workspace `<depend>` graph and the generated crates'
/// own path dependencies), answering a different question: not "which bound
/// tables price this image" but "which packages need per-message type support,
/// and in what order". A generated Rust west application on a backend that has
/// a per-message hook and no rlib (Cyclone DDS on Zephyr) emits this list into
/// `nros_zephyr_interface_typesupport(PACKAGES …)`, and idlc needs a
/// dependency's IDL on the shared include root before a dependent's
/// (`std_msgs` after `builtin_interfaces`).
///
/// Only names with a `generated/<name>` crate are returned: that is what makes
/// a name a message package of this workspace, the same test the bound walk
/// applies. The order is a post-order DFS that visits each package's
/// dependencies sorted by name, so two runs over one tree emit one list.
pub fn image_interface_packages(
    root: &Path,
    seeds: impl IntoIterator<Item = String>,
    depends_of: impl Fn(&str) -> Option<Vec<String>>,
) -> Vec<String> {
    fn visit(
        name: &str,
        generated: &Path,
        depends_of: &dyn Fn(&str) -> Option<Vec<String>>,
        seen: &mut std::collections::BTreeSet<String>,
        out: &mut Vec<String>,
    ) {
        if !seen.insert(name.to_string()) {
            return;
        }
        let pkg = generated.join(name);
        let mut next: Vec<String> = depends_of(name).unwrap_or_default();
        next.extend(generated_sibling_deps(&pkg, generated));
        next.sort();
        next.dedup();
        for dep in &next {
            visit(dep, generated, depends_of, seen, out);
        }
        if pkg.join("Cargo.toml").is_file() {
            out.push(name.to_string());
        }
    }
    let generated = root.join(GENERATED_DIR);
    let mut seeds: Vec<String> = seeds.into_iter().collect();
    seeds.sort();
    seeds.dedup();
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for s in &seeds {
        visit(s, &generated, &depends_of, &mut seen, &mut out);
    }
    out
}

/// The sibling `generated/` packages a generated crate path-depends on, by
/// directory name.
fn generated_sibling_deps(pkg: &Path, generated: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(pkg.join("Cargo.toml")) else {
        return Vec::new();
    };
    let Ok(doc) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    let Some(deps) = doc.get("dependencies").and_then(|d| d.as_table()) else {
        return Vec::new();
    };
    let generated = generated
        .canonicalize()
        .unwrap_or_else(|_| generated.to_path_buf());
    deps.values()
        .filter_map(|spec| spec.get("path").and_then(|p| p.as_str()))
        .filter_map(|p| {
            let dep = pkg.join(p);
            let dep = dep.canonicalize().unwrap_or(dep);
            if dep.parent() != Some(generated.as_path()) {
                return None;
            }
            dep.file_name().map(|n| n.to_string_lossy().into_owned())
        })
        .collect()
}

/// The join proper, with its two inputs supplied — so a test can state a bound
/// table without a directory, and the production caller reads one from disk.
pub fn join(
    inv: &EntityInventory,
    ceiling: usize,
    bounds: impl FnOnce() -> Result<Vec<(String, BoundState)>, String>,
) -> PayloadClasses {
    let subscribed = match inv.subscribed_types() {
        ReceivedTypes::Resolved(v) => v,
        ReceivedTypes::Refused { reason } => {
            return PayloadClasses::Refused {
                reason: format!(
                    "the subscribed-type set did not resolve, so the payload classes are \
                     derived from it or not at all:\n  {reason}"
                ),
            };
        }
    };

    // NOTHING SUBSCRIBED is the answer `large_count = 0`, and it needs no bound
    // table at all — which is the case this issue is about, and the case the
    // CMake lane cannot reach when the linked closure holds an unbounded type
    // it merely publishes. Reading the table anyway would let a malformed
    // artifact refuse an image that receives nothing.
    if subscribed.is_empty() {
        return PayloadClasses::Derived(DerivedPayloadClasses::default());
    }

    let table = match bounds() {
        Ok(t) => t,
        Err(reason) => return PayloadClasses::Refused { reason },
    };

    let mut out = DerivedPayloadClasses::default();
    // Issue 1595 -- the classification itself is `nros_sizing_descriptor`'s,
    // the one Rust spelling `nros-rmw-zenoh`'s descriptor reader also calls.
    let mut classes = nros_sizing_descriptor::PayloadClasses::default();
    let mut open: Vec<String> = Vec::new();
    let mut unpriced: Vec<String> = Vec::new();
    for (key, count) in subscribed {
        out.subscribed += count;
        // GitHub #7556 -- `<type>+<overhead>`: a sample that arrives wrapped
        // in an E2E companion frame, priced at the type's bound plus it.
        let (type_name, overhead) = crate::entity_inventory::split_received_type_key(&key);
        let Some((_, bound)) = table.iter().find(|(t, _)| t == type_name) else {
            unpriced.push(type_name.to_string());
            continue;
        };
        let BoundState::Bounded { rx, .. } = bound else {
            open.push(format!("{type_name} ({})", bound.tag()));
            continue;
        };
        for _ in 0..count {
            classes.add(*rx + overhead, ceiling);
        }
    }
    out.large_count = classes.large_count;
    out.large_max = classes.large_max;
    out.small_max = classes.small_max;

    // Checked before `unpriced`, the same order and for the same reason as the
    // CMake join: a type this image RECEIVES and this tree cannot bound is a
    // different problem from one the inventory has never heard of, and saying
    // "not in the inventory" about a type that IS in it sends the reader
    // looking for a typo.
    if !open.is_empty() {
        return PayloadClasses::Refused {
            reason: format!(
                "{} type(s) this leaf RECEIVES carry no derived bound, so their payload \
                 class cannot be sized:\n    {}\n  Bound the member in its `.msg` \
                 (`string<=64`) or cap it `inline` in the package's `nros-codegen.toml`.",
                open.len(),
                open.join("\n    ")
            ),
        };
    }
    if !unpriced.is_empty() {
        return PayloadClasses::Refused {
            reason: format!(
                "{} type(s) this leaf receives are not in its `generated/` bound \
                 inventory, so their payload class cannot be derived:\n    {}\n  Either \
                 the declaration names a type this leaf does not generate, or it names a \
                 service/action type -- the bound inventory prices MESSAGES \
                 (`pkg/msg/Name`) and nothing else.",
                unpriced.len(),
                unpriced.join("\n    ")
            ),
        };
    }
    PayloadClasses::Derived(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity_inventory::{ComponentEntities, Declaration, EntityDecl};

    fn inv_of(specs: &[&str]) -> EntityInventory {
        let mut inv = EntityInventory::new("t");
        let mut decls = Vec::new();
        for s in specs {
            decls.extend(EntityDecl::parse(s).expect("spec parses"));
        }
        inv.insert(ComponentEntities {
            pkg: "p".into(),
            component: "c".into(),
            class: "c".into(),
            declaration: if decls.is_empty() {
                Declaration::None
            } else {
                Declaration::Stated(decls)
            },
        });
        inv
    }

    fn table(rows: &[(&str, BoundState)]) -> Vec<(String, BoundState)> {
        rows.iter()
            .map(|(t, b)| ((*t).to_string(), b.clone()))
            .collect()
    }

    fn bounded(rx: usize) -> BoundState {
        BoundState::Bounded { tx: rx, rx }
    }

    /// The whole point of issue 1125: a publisher-only leaf reserves no large
    /// block. ZERO IS THE ANSWER, and it is reached without consulting the
    /// bound table at all.
    #[test]
    fn a_leaf_that_subscribes_to_nothing_needs_no_large_block() {
        let inv = inv_of(&["publisher:std_msgs/msg/String:/chatter", "timer"]);
        let got = join(&inv, 2048, || {
            panic!("the bound table must not be read when nothing is subscribed")
        });
        let PayloadClasses::Derived(k) = got else {
            panic!("{got:?}")
        };
        assert_eq!(k.large_count, 0);
        assert_eq!(k.subscribed, 0);
    }

    /// Entities, not distinct types — two subscriptions on one large type need
    /// two blocks.
    #[test]
    fn the_large_count_counts_entities_not_types() {
        let inv = inv_of(&[
            "sub:sensor_msgs/msg/Image:/a",
            "sub:sensor_msgs/msg/Image:/b",
        ]);
        let got = join(&inv, 2048, || {
            Ok(table(&[("sensor_msgs/msg/Image", bounded(40_000))]))
        });
        let PayloadClasses::Derived(k) = got else {
            panic!("{got:?}")
        };
        assert_eq!(k.large_count, 2);
        assert_eq!(k.large_max, 40_000);
        assert_eq!(k.small_max, 0);
    }

    /// A subscribed type at or under the split sizes the SMALL block and adds
    /// no large one.
    #[test]
    fn a_small_type_sizes_the_small_block_only() {
        let inv = inv_of(&["sub:std_msgs/msg/Bool:/t"]);
        let got = join(&inv, 2048, || {
            Ok(table(&[("std_msgs/msg/Bool", bounded(12))]))
        });
        let PayloadClasses::Derived(k) = got else {
            panic!("{got:?}")
        };
        assert_eq!((k.large_count, k.large_max, k.small_max), (0, 0, 12));
    }

    /// The band issue 0841 measured: a type between the small block's default
    /// (1024) and the split (2048) is SMALL here, which is only sound because
    /// the small block is derived to hold it in the same sidecar.
    #[test]
    fn a_type_in_the_0841_band_is_small_and_sizes_the_block_to_hold_it() {
        let inv = inv_of(&["sub:pkg/msg/Mid:/t"]);
        let got = join(&inv, 2048, || Ok(table(&[("pkg/msg/Mid", bounded(1500))])));
        let PayloadClasses::Derived(k) = got else {
            panic!("{got:?}")
        };
        assert_eq!(k.large_count, 0);
        assert_eq!(
            k.small_max, 1500,
            "the small block must be sized to hold what was classified into it"
        );
    }

    /// An unbounded SUBSCRIBED type refuses: nothing may be sized from it.
    #[test]
    fn an_unbounded_subscribed_type_refuses() {
        let inv = inv_of(&["sub:std_msgs/msg/String:/chatter"]);
        let got = join(&inv, 2048, || {
            Ok(table(&[(
                "std_msgs/msg/String",
                BoundState::Unbounded {
                    reason: "unbounded member: data (string)".into(),
                },
            )]))
        });
        let PayloadClasses::Refused { reason } = got else {
            panic!("{got:?}")
        };
        assert!(reason.contains("std_msgs/msg/String"), "{reason}");
    }

    /// A subscribed type no artifact prices refuses, and names it.
    #[test]
    fn a_subscribed_type_the_inventory_does_not_price_refuses() {
        let inv = inv_of(&["sub:pkg/msg/Missing:/t"]);
        let got = join(&inv, 2048, || Ok(Vec::new()));
        let PayloadClasses::Refused { reason } = got else {
            panic!("{got:?}")
        };
        assert!(reason.contains("pkg/msg/Missing"), "{reason}");
    }

    /// A malformed artifact refuses the leaf rather than pricing a subset.
    #[test]
    fn a_bound_table_that_cannot_be_read_refuses() {
        let inv = inv_of(&["sub:pkg/msg/A:/t"]);
        let got = join(&inv, 2048, || Err("schema_version 99".into()));
        assert!(matches!(got, PayloadClasses::Refused { .. }), "{got:?}");
    }

    /// A scratch dir under the checkout's `tmp/` (gitignored for new files),
    /// per CLAUDE.md -- never `/tmp`. Removed at the end of each test by the
    /// caller; unique per process and per call so parallel tests never share.
    fn scratch(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../../tmp/leaf-payload-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The committed `nros-std-msgs` bound inventory -- a REAL codegen output,
    /// so the parity below is about the table the tree ships, not one written
    /// for the test.
    fn std_msgs_table() -> PathBuf {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../interfaces/generated/humble/nros-std-msgs")
            .join(rosidl_codegen::INVENTORY_JSON_NAME);
        assert!(p.is_file(), "precondition: {} is missing", p.display());
        p
    }

    /// phase-457-payload W2 -- THE PARITY. The leaf road DISCOVERS its tables
    /// under `generated/`; the model road is HANDED the ones its closure
    /// registered. Over the same table they must yield the same rows, or the
    /// two roads price one type two ways -- the second opinion the phase chose
    /// to export rather than re-derive in order to avoid.
    ///
    /// Row equality, not "both non-empty": a reader that dropped the schema
    /// shape on one road would pass a count and fail this.
    #[test]
    fn both_roads_read_one_table_into_the_same_rows() {
        let table = std_msgs_table();
        let leaf = scratch("parity");
        let pkg = leaf.join(GENERATED_DIR).join("nros-std-msgs");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::copy(&table, pkg.join(rosidl_codegen::INVENTORY_JSON_NAME)).unwrap();

        let via_leaf = leaf_bound_rows(&leaf).expect("the leaf road reads the table");
        let via_model =
            bound_rows_from_tables(&[table]).expect("the model road reads the same table");
        let _ = std::fs::remove_dir_all(&leaf);

        assert!(
            via_leaf.iter().any(|r| r.type_name == "std_msgs/msg/Int32"),
            "precondition: the table prices the fixture's type"
        );
        assert_eq!(
            via_leaf, via_model,
            "the leaf and model roads must read one table into identical rows"
        );
    }

    /// A reader message is written into a sizing descriptor, and a descriptor
    /// must be byte-identical across checkouts at different paths (issue 0320).
    /// Asserted on every message this reader can produce, not only the new one:
    /// the malformed arm used `path.display()` too, and the reader is shared now.
    #[test]
    fn no_reader_message_names_the_checkout_path() {
        let dir = scratch("labels");
        let root = dir.display().to_string();

        let pending = dir.join("pkg_a").join(rosidl_codegen::INVENTORY_JSON_NAME);
        let err = bound_rows_from_tables(&[pending]).expect_err("a missing table refuses");
        assert!(
            err.contains("pkg_a/"),
            "the refusal names the package: {err}"
        );
        assert!(
            !err.contains(&root),
            "a pending refusal leaked the path: {err}"
        );

        let bad = dir.join("pkg_b").join(rosidl_codegen::INVENTORY_JSON_NAME);
        std::fs::create_dir_all(bad.parent().unwrap()).unwrap();
        std::fs::write(&bad, "{ not json").unwrap();
        let err = bound_rows_from_tables(&[bad]).expect_err("a malformed table refuses");
        assert!(
            err.contains("pkg_b/"),
            "the refusal names the package: {err}"
        );
        assert!(
            !err.contains(&root),
            "a malformed refusal leaked the path: {err}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Issue 2298 -- an image's closure is what its node packages reach, not
    /// the workspace's whole `generated/` tree. `talker` depends on
    /// `std_msgs`, which path-depends on `builtin_interfaces`; `other` (a
    /// sibling node the image does not launch) brings `example_interfaces`,
    /// which must stay out.
    #[test]
    fn image_closure_follows_depends_and_generated_path_deps_only() {
        let ws = scratch("closure");
        let generated = ws.join(GENERATED_DIR);
        let pkg = |name: &str, deps: &[&str]| {
            let dir = generated.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let mut manifest = format!("[package]\nname = \"{name}\"\n\n[dependencies]\n");
            for d in deps {
                manifest.push_str(&format!("{d} = {{ path = \"../{d}\" }}\n"));
            }
            manifest.push_str("nros-core = { path = \"../../../nros-core\" }\n");
            std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
            std::fs::write(dir.join(rosidl_codegen::INVENTORY_JSON_NAME), "{}").unwrap();
        };
        pkg("builtin_interfaces", &[]);
        pkg("std_msgs", &["builtin_interfaces"]);
        pkg("example_interfaces", &[]);

        let depends_of = |name: &str| match name {
            "talker" => Some(vec!["std_msgs".to_string(), "nros".to_string()]),
            "other" => Some(vec!["example_interfaces".to_string()]),
            _ => None,
        };
        let got: Vec<String> = image_closure_bound_tables(&ws, ["talker".to_string()], depends_of)
            .iter()
            .map(|t| table_label(t))
            .collect();
        let _ = std::fs::remove_dir_all(&ws);
        assert_eq!(
            got,
            vec![
                format!("builtin_interfaces/{}", rosidl_codegen::INVENTORY_JSON_NAME),
                format!("std_msgs/{}", rosidl_codegen::INVENTORY_JSON_NAME),
            ],
            "the closure is the launched node's reach, and nothing else in generated/"
        );
    }

    /// phase-531 W6 — the interface closure in dependency order: a package
    /// after its dependencies, nothing the launched node does not reach, and a
    /// workspace interface package (`my_msgs`) reached through `<depend>`.
    #[test]
    fn interface_packages_come_in_dependency_order() {
        let ws = scratch("iface-order");
        let generated = ws.join(GENERATED_DIR);
        let pkg = |name: &str, deps: &[&str]| {
            let dir = generated.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let mut manifest = format!("[package]\nname = \"{name}\"\n\n[dependencies]\n");
            for d in deps {
                manifest.push_str(&format!("{d} = {{ path = \"../{d}\" }}\n"));
            }
            std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
        };
        pkg("builtin_interfaces", &[]);
        pkg("std_msgs", &["builtin_interfaces"]);
        pkg("my_msgs", &["std_msgs"]);
        pkg("example_interfaces", &[]);
        let depends_of = |name: &str| match name {
            "talker" => Some(vec!["my_msgs".to_string(), "nros".to_string()]),
            "my_msgs" => Some(vec!["std_msgs".to_string()]),
            _ => None,
        };
        let got = image_interface_packages(&ws, ["talker".to_string()], depends_of);
        let _ = std::fs::remove_dir_all(&ws);
        assert_eq!(got, ["builtin_interfaces", "std_msgs", "my_msgs"]);
    }
}
