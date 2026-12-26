//! What ONE package deploys to, and where
//! that is written.
//!
//! A single-package example (a directory holding `Cargo.toml` or
//! `CMakeLists.txt` + `package.xml`, with no enclosing workspace) states its
//! board, RMW, domain, network identity and node declaration in a
//! `system.toml` beside its manifest — the SAME schema a workspace bringup
//! uses (`[system]`, `[[component]]`, `[image.<id>]`). This module is the one
//! reader of that declaration, shared by every consumer that needs it:
//!
//! * `nros::main!()` (the proc-macro cannot depend on `nros-cli-core`, which is
//!   why this lives here — the same reason `model_location` does);
//! * `nros sync` / `nros ws board-facts` / `nros ws leaf-system` and the entity
//!   budget derivation in `nros-cli-core`;
//! * the C/C++ lanes, through `nros ws leaf-system`, which prints this module's
//!   answer as `KEY=VALUE` lines for cmake.
//!
//! It walks `toml::Value` rather than deserialising a mirror struct, on
//! purpose: the typed, `deny_unknown_fields` schema is `nros-cli-core`'s
//! `SystemToml`, and every `nros sync` parses the file through it, so a typo is
//! still refused. A second typed struct here would be a second schema that can
//! drift — exactly what this crate exists to prevent.
//!
//! # An ENTRY inside a workspace — the bringup's image states it
//!
//! A workspace entry package (a hand-written Zephyr west application, a test
//! fixture's entry, and the entry `nros build` GENERATES under
//! `build/<coord>/<id>_entry/`) is not its own image: the bringup's
//! `[image.<id>]` is. [`for_entry`] finds the image
//! that claims an entry — `entry = "<pkg>"`, else the `<id>_entry` name the
//! builder gives a generated one ([`entry_package_name`]) — and answers from it,
//! through the same overlay as a leaf's `system.toml`. A `system.toml` beside a
//! workspace entry would make `nros build` read it as a second bringup, so the
//! bringup is the only place such an entry's deployment can live.
//!
//! # The retired manifest keys are REFUSED
//!
//! Before this, a Rust leaf spelled all of this in `Cargo.toml`:
//! `[package.metadata.nros.entry] deploy`, `[package.metadata.nros.deploy.<b>]`,
//! `[package.metadata.nros.node]` and `[package.metadata.nros.component]`.
//! They were read through a deprecated fallback while the leaves
//! were converted; then the last workspace entries were converted and the fallback deleted. The
//! deployment keys are now an ERROR wherever they appear ([`read`]) — naming
//! the file to write — because a key nothing reads is a fact that silently
//! stopped being true. `[package.metadata.nros.node]` / `component` on a
//! workspace NODE package are node REGISTRATION — the Rust spelling of a C/C++
//! package's `nros_components_register_node` — not a deployment,
//! and are not this reader's business. Nor is an `[package.metadata.nros.entry]`
//! table what makes a package an entry: an image's claim is
//! ([`claiming_image`]).

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// The file a single-package leaf states its deployment in.
pub const SYSTEM_TOML: &str = "system.toml";

/// Where a [`LeafSystem`] was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// `<leaf>/system.toml` — the RFC-0098 home.
    SystemToml(PathBuf),
    /// A workspace bringup's `system.toml`, whose `[image.<id>]` claims the
    /// entry ([`for_entry`]).
    Bringup(PathBuf),
}

/// The package name `nros build` gives the entry it generates for
/// `[image.<id>]`. Defined in [`crate::entry_names`], beside the owned
/// entry's adapter name; re-exported here for [`for_entry`]'s callers.
pub use crate::entry_names::entry_package_name;

/// The environment variable a single-package leaf's generated settings file
/// (`build/<image>/nros-cargo.toml`) sets to the image it builds.
///
/// A cargo leaf may declare several images (one per RMW and ROS edition), and
/// cargo is the only thing between `nros build <id>` and `nros::main!`, so the
/// image rides the settings file's `[env]` the way the board facts do. The
/// macro reads that image ([`read_image`]); unset, it applies [`read`]'s own
/// rule. Lives here because the macro and the CLI must spell it the same.
pub const IMAGE_ENV: &str = "NROS_IMAGE";

/// The link kinds an image's session can ride, as its locator's scheme spells
/// them (an image's link is DERIVED from its wiring, never stated
/// beside it). This is the one list; `nros::main!` maps each onto a
/// `nros_platform::LinkKind` variant.
///
/// The key it replaced, `[image.<id>] transport`, is refused by name
/// (`crate::retired_tables`). It was a second home for a fact the locator
/// already states — and the two once disagreed in the worst way, when
/// `examples/mps2-an385-baremetal/rust/talker-xrce` named its RMW (`transport =
/// "xrce"`) where the link goes and silently unregistered its backend (issue
/// 1601).
pub const TRANSPORT_KINDS: &[&str] = &["serial", "tcp", "udp", "custom"];

/// The link kind `locator` rides — its scheme (`tcp/…`, `serial/…`,
/// `custom://…`) when that is one of [`TRANSPORT_KINDS`], else `None` (a
/// scheme no board link carries, which the board's own `links` refuse).
#[must_use]
pub fn link_kind_of_locator(locator: &str) -> Option<&'static str> {
    let scheme = locator.split(['/', ':']).next()?;
    TRANSPORT_KINDS.iter().copied().find(|k| *k == scheme)
}

/// Whether a link kind is a byte stream with no IP stack under it (`serial`,
/// and the `custom` transport nano-ros frames over one, XRCE's UART link): an
/// image on one builds without the IP link set (`NROS_ZENOH_NO_SMOLTCP`,
/// `NROS_LINK_IP=0`) and with the board's serial driver.
#[must_use]
pub fn is_byte_stream_link(kind: Option<&str>) -> bool {
    matches!(kind, Some("serial" | "custom"))
}

/// Deployment identity: what the image dials and what it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Network {
    pub domain_id: Option<u32>,
    pub locator: Option<String>,
    /// The image's interfaces, from the board network files its `os_config`
    /// names, checked against the networks without the board
    /// (`crate::system_net::check_image_interfaces`). The CLI's resolver
    /// combines it with the board and hands the answer to every build as
    /// `NROS_IMAGE_NET`; `nros::main!` only needs to know whether there IS one.
    pub net: BTreeMap<String, crate::system_net::ImageNetIf>,
    /// `[network.<name>]` of those files: the networks the interfaces sit on.
    pub networks: BTreeMap<String, crate::system_net::NetworkDef>,
    /// `[image.<id>.run]` — how the image is run.
    pub run: crate::system_net::ImageRun,
    // RFC-0132 D4/D5.
    /// `[image.<id>.can]` over `[image_defaults.can]`: the
    /// CAN frame device on a host-stack board, or the mock.
    pub can: crate::system_net::ImageCan,
    /// `[canN]` of the image's board network files.
    pub can_tables: BTreeMap<String, crate::system_net::CanTable>,
    /// `[image.<id>.flash]` — this image's override of the board's
    /// `[board.flash]`. Parsed and checked;
    /// read by the flash verb.
    pub flash: Option<crate::target_exec::FlashTable>,
    /// `[image.<id>.console]` — this image's override of the board's
    /// `[board.console]`.
    pub console: Option<crate::target_exec::ConsoleTable>,
    /// `[system] name` — part of the key a MAC the image does not state is
    /// derived from (D10b), so two projects' images with the same id differ.
    pub system: Option<String>,
    pub transport: Option<String>,
}

/// One declared node (`[[component]]`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LeafComponent {
    /// `package.xml` name of the package providing the class. `None` when the
    /// row leaves it out (the leaf's own package, then).
    pub pkg: Option<String>,
    pub class: Option<String>,
    pub name: Option<String>,
    /// Declared entities, in `EntityDecl::parse` grammar, for a board whose
    /// component cannot be host-probed (the esp32-c3 / mps2 cases have since
    /// been retired). `None` = not declared;
    /// `Some(vec![])` = declared to have none.
    pub entities: Option<Vec<String>>,
    /// `entities = "census"`: nothing is authored, and this
    /// component's entities are what the leaf's own program creates, read from
    /// its census (`nros ws entity-census take --leaf`). `entities` is `None`
    /// when this is set; the two are one key, so a component cannot state both.
    pub entities_from_census: bool,
    /// `entities = "defaults"`: the WRITTEN opt-out of the
    /// census a C/C++ leaf gets when it states nothing. The component is sized
    /// at the crate defaults because somebody chose that, not because nothing
    /// was said. `entities` is `None` when this is set.
    pub entities_defaults: bool,
    /// Dispatch strategy (`"inline"` | `"deferred"` | `"from_isr"`),
    /// replacing `[package.metadata.nros.node] dispatch`.
    /// Read by `nros check`'s framework × dispatch lint; `None`
    /// = the trait default. Validated there, not here, so the lint keeps its
    /// one diagnostic for a typo.
    pub dispatch: Option<String>,
}

/// One `[image.<id>.knobs]` value, as TOML typed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KnobValue {
    Int(i64),
    Bool(bool),
    Str(String),
}

impl std::fmt::Display for KnobValue {
    /// The value as it is written in TOML (`16`, `true`, `"warn"`).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KnobValue::Int(n) => write!(f, "{n}"),
            KnobValue::Bool(b) => write!(f, "{b}"),
            KnobValue::Str(s) => write!(f, "{s:?}"),
        }
    }
}

/// Flatten a `knobs` table into `<group>.<name>` → value: nested tables join
/// their keys with `.`, so `[knobs.zenoh.tx] batch = true` is `zenoh.tx.batch`.
/// A value directly under `knobs` (no group), an array, a float or a date is an
/// error naming the key; `table` is how the caller spells the table
/// (`[image.talker.knobs]`).
pub fn flatten_knobs(t: &toml::Table, table: &str) -> Result<BTreeMap<String, KnobValue>, String> {
    fn walk(
        t: &toml::Table,
        prefix: &str,
        table: &str,
        out: &mut BTreeMap<String, KnobValue>,
    ) -> Result<(), String> {
        for (k, v) in t {
            let key = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            let value = match v {
                toml::Value::Table(inner) => {
                    walk(inner, &key, table, out)?;
                    continue;
                }
                _ if prefix.is_empty() => {
                    return Err(format!(
                        "`{table}` row `{k}` has no group -- a knob is \
                         `[<table>.<group>] <name> = <value>`, e.g. `[image.<id>.knobs.zephyr] \
                         heap_size = 262144`"
                    ));
                }
                toml::Value::Integer(n) => KnobValue::Int(*n),
                toml::Value::Boolean(b) => KnobValue::Bool(*b),
                toml::Value::String(s) => KnobValue::Str(s.clone()),
                other => {
                    return Err(format!(
                        "`{table}` knob `{key}` is a {}, and a knob is an integer, a bool or \
                         a string",
                        other.type_str()
                    ));
                }
            };
            out.insert(key, value);
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(t, "", table, &mut out)?;
    Ok(out)
}

/// A leaf's resolved deployment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeafSystem {
    pub origin: Origin,
    // RFC-0146 D1/D2.
    /// `[image.<id>.test]`, checked: what the image's console must show to
    /// pass as a test. `None` when the image is not a test. Never inherited:
    /// `[image_defaults.test]` is refused.
    pub test: Option<crate::image_test::ImageTest>,
    /// The `[image.<id>]` this answer describes.
    pub image: Option<String>,
    /// The board the image is built for, as the image names it.
    pub board: Option<String>,
    /// `[image.<id>] framework` (over
    /// `[image_defaults]`), as written. `None` when the image names none, so
    /// the board's first `frameworks` entry applies.
    pub framework: Option<String>,
    // GitHub #7640.
    /// `[image.<id>] entry_shape` (over `[image_defaults]`), as written: an
    /// entry shape the image chooses ([`crate::IMAGE_ENTRY_SHAPES`]). `None`
    /// when the image names none, so the framework's own entry applies.
    pub entry_shape: Option<String>,
    // GitHub #3899 (issue 2593).
    /// `[image.<id>] profile` (over `[image_defaults]`), as written: a cargo
    /// profile or a CMake build type. `None` when the image names none.
    pub profile: Option<String>,
    // GitHub #7712.
    /// `[image.<id>] opt_level` (over `[image_defaults]`), as written: a TOML
    /// integer reaches here as its decimal text. The optimisation level every
    /// cargo profile the image may build at is given; the CLI checks the value
    /// against what cargo accepts. `None` when the image states none, so the
    /// profile's own level applies.
    pub opt_level: Option<String>,
    // RFC-0144 D2.
    /// `[image.<id>] link` (over `[image_defaults]`). `None` when the image
    /// states none, so the board's default (static) applies.
    pub link: Option<crate::link_mode::LinkMode>,
    // RFC-0117 D7.
    /// `[image.<id>.build] cmake_args` after `[image_defaults.build]`'s, as
    /// written. The CLI validates them; this only reads them.
    pub build_cmake_args: Vec<String>,
    /// RMW: `[image] rmw` > `[image_defaults] rmw` > `[system] rmw`.
    pub rmw: Option<String>,
    /// ROS edition, the same overlay as [`Self::rmw`]: `[image]
    /// ros_edition` > `[image_defaults]` > `[system]`. `None` when no table
    /// states one, so the consumer's own default applies.
    pub ros_edition: Option<String>,
    pub network: Network,
    pub components: Vec<LeafComponent>,
    /// `[system] entities = "defaults"`: the
    /// census opt-out for a leaf whose program is not a `[[component]]` (a
    /// port that names its executable in CMake), which has no component row
    /// to write it on. The same word as a component's.
    pub system_entities_defaults: bool,
    // User ruling 2026-12-02; the cross-image census is issue 2433, the
    // declared-only host road issue 2904.
    /// `[system] entities = "census"` in a workspace BRINGUP: a HOST image
    /// whose program is the bringup's owned entry is sized by that entry's
    /// census, as a cross image's is, instead of only by what the bringup
    /// declares. Refused in
    /// a standalone leaf's `system.toml`, where the census goes on a
    /// `[[component]]`.
    pub system_entities_census: bool,
    /// `[system] entities = []` in a workspace BRINGUP: the image's program
    /// (an owned entry; the bringup declares no `[[component]]`) registers no
    /// ROS entity, so every count is zero by statement and no census is
    /// taken. Refused in a standalone leaf, whose components carry it.
    // GitHub #7847.
    pub system_entities_none: bool,
    /// `[image.<id>] env` — the APP rung of the board-configuration hierarchy,
    /// stated per image.
    ///
    /// A build knob whose value is neither a board fact (it differs between two
    /// images of the same board) nor derivable from the declarations. The KEY is
    /// the knob's env front-end — the spelling `executor_env_key` /
    /// `xrce_env_key` already publish and every build script already reads — so
    /// this rung needs no second name for anything.
    ///
    /// It replaces the `[env]` block a leaf used to hand-write in its own
    /// `.cargo/config.toml`, and it lands in `build/<image>/nros-cargo.toml`'s
    /// `[env]` WITHOUT `force`, so the ladder still holds: a lane that exports
    /// the variable outranks it.
    ///
    /// Reach for a board's `[knobs]` FIRST. This is the rung for a fact
    /// that is genuinely this image's — `examples/mps2-an385-baremetal/rust/
    /// talker-xrce`'s XRCE transport budget, on a board whose other twelve
    /// images want the defaults.
    pub env: BTreeMap<String, String>,
    /// `[image.<id>.knobs.<group>] <name> = <value>` — the same APP rung,
    /// spelled the way a board's `[knobs.<group>]` is, keyed by
    /// the dotted `<group>.<name>`. `[image_defaults.knobs]`
    /// underneath, key by key, like [`Self::env`].
    ///
    /// Read as written: which knob a key names, and whether its value fits,
    /// is the registry's answer (`nros-zephyr-build`), which the CLI asks
    /// before rendering each one into the carrier [`Self::env`] rides.
    pub knobs: BTreeMap<String, KnobValue>,
    /// `[system] features`, the SAME key a workspace bringup's
    /// `system.toml` carries (`features = ["param_services"]`, which reaches a
    /// resolved model as `execution.features`).
    ///
    /// It answers the half of the queryable budget no entity declaration can:
    /// the runtime's own parameter and lifecycle service families are service
    /// servers nobody writes a `create_service` for. On the workspace road the
    /// resolved model states them; a standalone leaf has no model, so it states
    /// them here, in the file it already states everything else in.
    ///
    /// ABSENT MEANS NONE, exactly as it does for a bringup — the CLI's
    /// `InfraServices::from_features` reads an empty `execution.features` as no
    /// service families for every model in this tree (the retired
    /// ~~`cmd::entity_facts::declared_infra`~~ read it as `"none"`). The claim is worth exactly as
    /// much as the `entities` declaration beside it, which is why it is read
    /// only where that declaration exists.
    ///
    /// This is the EFFECTIVE list of the image read: [`Self::declared_features`]
    /// plus the image's own `features` (over `[image_defaults]`), through
    /// [`Self::node_interfaces`] -- [`crate::node_interfaces::image_features`].
    /// Every leaf consumer reads this one.
    pub features: Vec<String>,
    /// `[system] features` exactly as written, before the image's own list
    /// and the node-interface switch.
    pub declared_features: Vec<String>,
    // Issue 2904.
    /// `[lifecycle] managed_nodes`: how many nodes the program
    /// makes managed in its own code, which no declaration and no model shows
    /// the inventory (an owned entry's `main`). Each is its own REP-2002
    /// state machine. `None` when not stated.
    pub lifecycle_managed_nodes: Option<usize>,
    /// `node_interfaces`: `[image.<id>]` over
    /// `[image_defaults]` over `[system]`. `None` = stated nowhere.
    pub node_interfaces: Option<crate::node_interfaces::NodeInterfaces>,
    /// The RTOS's own config fragments among [`Self::os_config`] (every file
    /// but a board network file), in merge order: `[image_defaults]`'s first,
    /// then the image's own, CONCATENATED (the overlay `ImageBlock::with_base`
    /// gives a list).
    ///
    /// On Zephyr these are the Zephyr-native fragments an RMW
    /// needs (`prj-xrce.conf`'s `CONFIG_NET_TCP`, heap and POSIX sizing): the
    /// nano-ros half of the image is rendered from this file, the Zephyr half
    /// stays a Kconfig fragment, and the image names which one. Names are
    /// relative to the directory holding `system.toml`; this reader keeps them
    /// as written and leaves resolution to the caller, which knows the road.
    pub conf: Vec<String>,
    /// `[image.<id>] os_config` (with its alias `conf`) over
    /// `[image_defaults]`'s — every layer-1 file the image names,
    /// for the check that each suits its board's network owner.
    pub os_config: Vec<String>,
    /// `[image.<id>] ros_args`, the argument vector a ported
    /// program's `main` receives after its name (`["--ros-args", "-p",
    /// "rate:=10.0"]`), `[image_defaults]`'s first. A board has no command
    /// line, so this is how such an image states one; on a host the real
    /// arguments follow it, so the command line still wins.
    pub ros_args: Vec<String>,
    /// `[image.<id>] params_files`, ROS 2 parameter files
    /// relative to the directory holding `system.toml`, `[image_defaults]`'s
    /// first. Each reaches the program as `--ros-args --params-file <name>`
    /// ahead of [`Self::ros_args`]; the build bakes the file's text into the
    /// image, which is where a board reads it from.
    pub params_files: Vec<String>,
    /// `[image.<id>] stack_floor_image`, the key the image's
    /// measured stack allowance is filed under (`<template>/<lang>/<rmw>@<board>`,
    /// written by `nros new`). `None`: the build keys it `<bringup>@<board>`.
    pub stack_floor_image: Option<String>,
    /// `[image.<id>] stack_floor = "raise"`: a MEASURED floor
    /// above the stated stack rebuilds the image once at the floor instead of
    /// failing. `"check"` (the default) and absent are `false`.
    pub stack_floor_raise: bool,
    // RFC-0151 D4.
    /// The file's `[lints]` table, as written: lint name to level. The
    /// real-time driver checks the names and levels.
    pub lints: BTreeMap<String, String>,
}

impl LeafSystem {
    /// The file the answer came from.
    pub fn origin_path(&self) -> &Path {
        match &self.origin {
            Origin::SystemToml(p) | Origin::Bringup(p) => p,
        }
    }

    /// Every component's declared entities, concatenated. `None` when no
    /// component declares any (the probe is the only source then).
    pub fn declared_entities(&self) -> Option<Vec<String>> {
        let mut any = false;
        let mut out = Vec::new();
        for c in &self.components {
            if let Some(e) = &c.entities {
                any = true;
                out.extend(e.iter().cloned());
            }
        }
        any.then_some(out)
    }

    /// Does any component take its entities from the leaf's
    /// census (`entities = "census"`)?
    pub fn entities_from_census(&self) -> bool {
        self.components.iter().any(|c| c.entities_from_census)
    }

    /// Does any component write `entities = "defaults"`?
    pub fn entities_defaults(&self) -> bool {
        self.system_entities_defaults || self.components.iter().any(|c| c.entities_defaults)
    }

    /// Does any component state `entities` at all -- a list, `"census"` or
    /// `"defaults"`? A C/C++ leaf that states none is counted by its census
    /// by default.
    pub fn states_entities(&self) -> bool {
        self.system_entities_defaults
            || self.system_entities_none
            || self
                .components
                .iter()
                .any(|c| c.entities.is_some() || c.entities_from_census || c.entities_defaults)
    }
}

/// Is `dir` a PACKAGE (as opposed to a workspace bringup, which carries a
/// `system.toml` and no build file)?
pub fn is_package_dir(dir: &Path) -> bool {
    dir.join("Cargo.toml").is_file() || dir.join("CMakeLists.txt").is_file()
}

/// The deployment `dir` declares, or `None` when it declares none.
///
/// * `<dir>/system.toml` beside a package manifest → read from it.
/// * otherwise `None` — a workspace entry's deployment is its bringup's image
///   ([`for_entry`]).
///
/// Either way a retired deployment key left in `Cargo.toml` is an ERROR naming
/// where the fact lives now: with the fallback gone nothing reads it, and a key
/// nothing reads is a board choice that silently stopped being made.
///
/// A `system.toml` in a directory with no `Cargo.toml`/`CMakeLists.txt` is a
/// workspace BRINGUP, not a leaf, and yields `None` here: its images are
/// chosen by the workspace builder, not by this reader.
pub fn read(dir: &Path) -> Result<Option<LeafSystem>, String> {
    let system = dir.join(SYSTEM_TOML);
    refuse_retired_manifest_keys(dir)?;
    if system.is_file() && is_package_dir(dir) {
        return from_system_toml(&system).map(Some);
    }
    Ok(None)
}

/// The words [`read_image`]'s refusal of an image with no `board` contains,
/// so the CLI can raise it as its diagnostic code.
pub const NAMES_NO_BOARD: &str = "names no `board`";

/// The deployment `dir`'s `system.toml` states
/// for the NAMED image, whether `dir` is a single-package leaf or a workspace
/// bringup.
///
/// The Zephyr module hook selects an image with `-DNROS_IMAGE=<id>` when a leaf
/// declares several (one per RMW, say), and a generated workspace application
/// names its bringup's image the same way. [`read`]'s own rule (exactly one
/// image, or `[system] default_images`) is what applies when nothing is named.
/// `Ok(None)` when `dir` holds no `system.toml`; naming an image the file does
/// not declare is an error listing the ones it does.
pub fn read_image(dir: &Path, image: &str) -> Result<Option<LeafSystem>, String> {
    let path = dir.join(SYSTEM_TOML);
    if !path.is_file() {
        return Ok(None);
    }
    let package = is_package_dir(dir);
    if package {
        refuse_retired_manifest_keys(dir)?;
    }
    let doc = parse_file(&path)?;
    let images = as_table(doc.get("image")).cloned().unwrap_or_default();
    if !images.contains_key(image) {
        return Err(format!(
            "{}: names no `[image.{image}]` (declared: {})",
            path.display(),
            if images.is_empty() {
                "none".to_string()
            } else {
                images
                    .keys()
                    .map(|k| format!("`{k}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ));
    }
    let origin = if package {
        Origin::SystemToml(path.clone())
    } else {
        Origin::Bringup(path.clone())
    };
    image_system(&doc, &path, image, origin).map(Some)
}

/// The deployment of the ENTRY package at `entry_dir` (package name
/// `entry_pkg`), as stated by the bringup at `bringup_dir`: the `[image.<id>]`
/// that claims it.
///
/// An image claims an entry by naming it — `entry = "<pkg>"` — or, when it
/// names none, by being the image the builder would GENERATE that entry for
/// ([`entry_package_name`]`(id) == entry_pkg`). The directory name is accepted
/// beside the package name for both, because `entry =` has always accepted
/// either (`west_application_dir`).
///
/// `Ok(None)` when no image claims it. SEVERAL images may name one OWNED entry:
/// the one being built is then [`IMAGE_ENV`], which `nros
/// build` sets in the image's settings file so `nros::main!` reads it. Several
/// claims with no image named, or with one that is not among them, is an
/// error, not a first match: which image's locator an entry bakes is not a
/// coin toss.
///
/// A leaf `system.toml` beside the entry answers first ([`read`]) — an entry
/// that states its own deployment is a single-package leaf, whatever encloses
/// it.
pub fn for_entry(
    entry_dir: &Path,
    entry_pkg: &str,
    bringup_dir: &Path,
) -> Result<Option<LeafSystem>, String> {
    let image = std::env::var(IMAGE_ENV).ok();
    for_entry_as(entry_dir, entry_pkg, bringup_dir, image.as_deref())
}

/// [`for_entry`] with the image being built named by the caller (`None`: not
/// known, which is enough whenever at most one image claims the entry).
pub fn for_entry_as(
    entry_dir: &Path,
    entry_pkg: &str,
    bringup_dir: &Path,
    image: Option<&str>,
) -> Result<Option<LeafSystem>, String> {
    for_entry_choosing(entry_dir, entry_pkg, bringup_dir, image, false)
}

/// [`for_entry`] for a question every image naming the entry answers alike
/// (see [`claiming_image_any`]).
pub fn for_entry_any(
    entry_dir: &Path,
    entry_pkg: &str,
    bringup_dir: &Path,
) -> Result<Option<LeafSystem>, String> {
    let image = std::env::var(IMAGE_ENV).ok();
    for_entry_choosing(entry_dir, entry_pkg, bringup_dir, image.as_deref(), true)
}

/// The shared body of [`for_entry_as`]. With `any`, several explicit claims
/// and no image named answer with the first of them, provided every claim
/// names the same board: the question ("is this an entry", "which board") has
/// one answer for all of them (RFC-0071 D19).
fn for_entry_choosing(
    entry_dir: &Path,
    entry_pkg: &str,
    bringup_dir: &Path,
    image: Option<&str>,
    any: bool,
) -> Result<Option<LeafSystem>, String> {
    if let Some(own) = read(entry_dir)? {
        return Ok(Some(own));
    }
    let path = bringup_dir.join(SYSTEM_TOML);
    if !path.is_file() {
        return Ok(None);
    }
    let doc = parse_file(&path)?;
    let dir_name = entry_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let names = |s: &str| s == entry_pkg || (!dir_name.is_empty() && s == dir_name);
    let images = as_table(doc.get("image")).cloned().unwrap_or_default();
    let mut explicit = Vec::new();
    let mut by_name = Vec::new();
    for (id, block) in &images {
        match str_key(block.as_table(), "entry") {
            Some(e) if names(&e) => explicit.push(id.clone()),
            // An image that names a DIFFERENT entry is that entry's, even when
            // its id happens to derive this one's name.
            Some(_) => {}
            None if names(&entry_package_name(id)) => by_name.push(id.clone()),
            None => {}
        }
    }
    let explicit_empty = explicit.is_empty();
    let claims = if explicit_empty { by_name } else { explicit };
    match claims.as_slice() {
        [] => Ok(None),
        [one] => image_system(&doc, &path, one, Origin::Bringup(path.clone())).map(Some),
        // RFC-0071 D19 — several images may name one owned entry; the image
        // being built picks. Only EXPLICIT claims qualify: a derived
        // `<id>_entry` name is one image's by construction.
        many if !explicit_empty => match image {
            Some(id) if many.iter().any(|m| m == id) => {
                image_system(&doc, &path, id, Origin::Bringup(path.clone())).map(Some)
            }
            None if any => {
                let all: Vec<LeafSystem> = many
                    .iter()
                    .map(|id| image_system(&doc, &path, id, Origin::Bringup(path.clone())))
                    .collect::<Result<_, _>>()?;
                if all.iter().any(|l| l.board != all[0].board) {
                    return Err(format!(
                        "{}: the images naming the entry `{entry_pkg}` ({}) deploy to different                          boards, so the entry has no one board; build it as one image:                          `nros build <bringup>:<image>`",
                        path.display(),
                        many.join(", ")
                    ));
                }
                Ok(all.into_iter().next())
            }
            _ => Err(format!(
                "{}: {} images name the entry `{entry_pkg}` ({}), and the build names none \
                 of them; build it as one image: `nros build <bringup>:<image>`",
                path.display(),
                many.len(),
                many.join(", ")
            )),
        },
        many => Err(format!(
            "{}: {} images claim the entry `{entry_pkg}` ({}) — an entry is ONE image's \
             program; name it from exactly one with `entry = \"{entry_pkg}\"`",
            path.display(),
            many.len(),
            many.join(", ")
        )),
    }
}

/// The image that claims the package at `entry_dir` (package name
/// `entry_pkg`), searched over a WORKSPACE's bringups: what makes a package an
/// ENTRY.
///
/// This is the one predicate for "is this package an entry". It used to be the
/// presence of an (empty) `[package.metadata.nros.entry]` table in the
/// manifest, which stated nothing an image did not already state — every
/// in-tree entry the table marked was also claimed by an image, and a marker
/// nobody keeps in step with the bringup is a second spelling of one fact.
///
/// * A `system.toml` beside the package answers first ([`read`]): a
///   single-package leaf is its own image.
/// * Otherwise each of `bringup_dirs` is asked through [`for_entry`]. A
///   directory that is itself a package (a leaf's `system.toml`) is not a
///   bringup and is skipped, so a caller may pass every directory holding a
///   `system.toml`.
///
/// `Ok(None)` when nothing claims it — a node or library package. Images in two
/// bringups claiming one entry is an error, not a first match.
pub fn claiming_image<'a>(
    entry_dir: &Path,
    entry_pkg: &str,
    bringup_dirs: impl IntoIterator<Item = &'a Path>,
) -> Result<Option<LeafSystem>, String> {
    let image = std::env::var(IMAGE_ENV).ok();
    claiming_image_as(entry_dir, entry_pkg, bringup_dirs, image.as_deref())
}

/// [`claiming_image`] with the image being built named by the caller
/// ([`for_entry_as`]).
pub fn claiming_image_as<'a>(
    entry_dir: &Path,
    entry_pkg: &str,
    bringup_dirs: impl IntoIterator<Item = &'a Path>,
    image: Option<&str>,
) -> Result<Option<LeafSystem>, String> {
    claiming_choosing(entry_dir, entry_pkg, bringup_dirs, image, false)
}

/// [`claiming_image`] for a question every image naming the entry answers
/// alike: "is this package an entry", "which board does it deploy to".
/// With [`IMAGE_ENV`] unset and several images of one bringup
/// naming the entry, the first answers, provided they agree on the board; two
/// bringups are still an error.
pub fn claiming_image_any<'a>(
    entry_dir: &Path,
    entry_pkg: &str,
    bringup_dirs: impl IntoIterator<Item = &'a Path>,
) -> Result<Option<LeafSystem>, String> {
    let image = std::env::var(IMAGE_ENV).ok();
    claiming_choosing(entry_dir, entry_pkg, bringup_dirs, image.as_deref(), true)
}

fn claiming_choosing<'a>(
    entry_dir: &Path,
    entry_pkg: &str,
    bringup_dirs: impl IntoIterator<Item = &'a Path>,
    image: Option<&str>,
    any: bool,
) -> Result<Option<LeafSystem>, String> {
    if let Some(own) = read(entry_dir)? {
        return Ok(Some(own));
    }
    let mut hit: Option<(PathBuf, LeafSystem)> = None;
    for dir in bringup_dirs {
        if !dir.join(SYSTEM_TOML).is_file() || is_package_dir(dir) {
            continue; // not a bringup
        }
        let Some(l) = for_entry_choosing(entry_dir, entry_pkg, dir, image, any)? else {
            continue;
        };
        if let Some((prev, _)) = &hit {
            return Err(format!(
                "entry `{entry_pkg}` is claimed by images in two bringups ({} and {}) — an \
                 entry is ONE image's program",
                prev.display(),
                dir.display()
            ));
        }
        hit = Some((dir.to_path_buf(), l));
    }
    Ok(hit.map(|(_, l)| l))
}

/// The board `dir` deploys to, from [`read`].
pub fn board(dir: &Path) -> Result<Option<String>, String> {
    Ok(read(dir)?.and_then(|l| l.board))
}

fn as_table(v: Option<&toml::Value>) -> Option<&toml::Table> {
    v.and_then(|v| v.as_table())
}

fn str_key(t: Option<&toml::Table>, key: &str) -> Option<String> {
    t?.get(key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `opt_level` of table `at`, as written: a string, or an integer as its
/// decimal text (cargo takes `opt-level = 3` and `opt-level = "s"`). Which
/// values cargo accepts is `nros-cargo-profile`'s answer, asked by the CLI.
fn opt_level_key(t: Option<&toml::Table>, file: &Path, at: &str) -> Result<Option<String>, String> {
    match t.and_then(|t| t.get("opt_level")) {
        None => Ok(None),
        Some(toml::Value::String(s)) => Ok(Some(s.clone())),
        Some(toml::Value::Integer(i)) => Ok(Some(i.to_string())),
        Some(v) => Err(format!(
            "{}: `[{at}] opt_level` must be a string or an integer, got {v}",
            file.display()
        )),
    }
}

fn u32_key(t: Option<&toml::Table>, key: &str, file: &Path) -> Result<Option<u32>, String> {
    let Some(v) = t.and_then(|t| t.get(key)) else {
        return Ok(None);
    };
    let i = v
        .as_integer()
        .ok_or_else(|| format!("{}: `{key}` must be an integer, got {v}", file.display()))?;
    u32::try_from(i)
        .map(Some)
        .map_err(|_| format!("{}: `{key}` = {i} is out of range", file.display()))
}

/// Issue 1142 — `[system] features`, an array of capability names.
///
/// Absent is an empty list and NOT an error: a bringup that names no feature
/// carries none, and one schema means one reading.
fn features_key(t: Option<&toml::Table>, file: &Path) -> Result<Vec<String>, String> {
    let Some(v) = t.and_then(|t| t.get("features")) else {
        return Ok(Vec::new());
    };
    let arr = v.as_array().ok_or_else(|| {
        format!(
            "{}: `[system] features` must be an ARRAY of strings, e.g. \
             [\"param_services\", \"lifecycle\"]",
            file.display()
        )
    })?;
    arr.iter()
        .map(|item| {
            item.as_str().map(str::to_string).ok_or_else(|| {
                format!(
                    "{}: every `[system] features` element must be a string; found {item}",
                    file.display()
                )
            })
        })
        .collect()
}

/// The word `entities` takes instead of a list.
pub const ENTITIES_FROM_CENSUS: &str = "census";

/// The word that opts a component out of the census and onto the crate
/// defaults, written down.
pub const ENTITIES_DEFAULTS: &str = "defaults";

/// What one `[[component]] entities` key says.
#[derive(Debug, Default, PartialEq, Eq)]
struct EntitiesKey {
    declared: Option<Vec<String>>,
    census: bool,
    defaults: bool,
}

/// `entities` read: an array is a declaration, the string
/// [`ENTITIES_FROM_CENSUS`] is the census, [`ENTITIES_DEFAULTS`] the written
/// opt-out; anything else is refused naming every shape.
fn entities_key(t: &toml::Table, file: &Path) -> Result<EntitiesKey, String> {
    let Some(v) = t.get("entities") else {
        return Ok(EntitiesKey::default());
    };
    match v.as_str() {
        Some(ENTITIES_FROM_CENSUS) => {
            return Ok(EntitiesKey {
                census: true,
                ..EntitiesKey::default()
            });
        }
        Some(ENTITIES_DEFAULTS) => {
            return Ok(EntitiesKey {
                defaults: true,
                ..EntitiesKey::default()
            });
        }
        _ => {}
    }
    // The census word: issue 1556.
    let arr = v.as_array().ok_or_else(|| {
        format!(
            "{}: `entities` must be an ARRAY of strings, e.g. \
             [\"publisher:std_msgs/msg/String:/chatter\", \"timer\"], the word \
             \"{ENTITIES_FROM_CENSUS}\" (read from the leaf's census), or the word \
             \"{ENTITIES_DEFAULTS}\" (the crate defaults, chosen)",
            file.display()
        )
    })?;
    let declared = arr
        .iter()
        .map(|item| {
            item.as_str().map(str::to_string).ok_or_else(|| {
                format!(
                    "{}: every `entities` element must be a string; found {item}",
                    file.display()
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(EntitiesKey {
        declared: Some(declared),
        ..EntitiesKey::default()
    })
}

/// `[system] entities`, read: at most one field is set.
#[derive(Default)]
struct SystemEntitiesKey {
    defaults: bool,
    census: bool,
    none: bool,
}

/// `[system] entities`: absent, or [`ENTITIES_DEFAULTS`] (Ruling R29), or --
/// in a workspace BRINGUP only -- [`ENTITIES_FROM_CENSUS`], the opt-in that
/// sizes a host image's owned entry by its census (user ruling 2026-12-02),
/// or the empty list, the statement that the owned entry's program registers
/// no ROS entity. In a standalone leaf a list or `"census"` belongs on a
/// `[[component]]`, and the census is already the default for a C/C++ cross
/// leaf, so nothing else is accepted there. A NON-empty list is refused
/// everywhere: entities are declared on the component that creates them.
fn system_entities_key(
    system: Option<&toml::Table>,
    file: &Path,
    bringup: bool,
) -> Result<SystemEntitiesKey, String> {
    let empty_list = |v: &toml::Value| v.as_array().is_some_and(Vec::is_empty);
    match system.and_then(|s| s.get("entities")) {
        None => Ok(SystemEntitiesKey::default()),
        Some(v) if v.as_str() == Some(ENTITIES_DEFAULTS) => Ok(SystemEntitiesKey {
            defaults: true,
            ..SystemEntitiesKey::default()
        }),
        Some(v) if bringup && v.as_str() == Some(ENTITIES_FROM_CENSUS) => Ok(SystemEntitiesKey {
            census: true,
            ..SystemEntitiesKey::default()
        }),
        // GitHub #7847.
        Some(v) if bringup && empty_list(v) => Ok(SystemEntitiesKey {
            none: true,
            ..SystemEntitiesKey::default()
        }),
        Some(v) if bringup => Err(format!(
            "{}: `[system] entities = {v}` -- a bringup's `[system]` takes \"{ENTITIES_DEFAULTS}\", \
             \"{ENTITIES_FROM_CENSUS}\" or `[]` (its owned entry's program registers no ROS \
             entity); a list of entities goes on the `[[component]]` that creates them",
            file.display()
        )),
        Some(v) => Err(format!(
            "{}: `[system] entities = {v}` -- only \"{ENTITIES_DEFAULTS}\" is accepted there (the \
             crate defaults, written down); a list or \"{ENTITIES_FROM_CENSUS}\" goes on a \
             `[[component]]`",
            file.display()
        )),
    }
}

/// `[lifecycle] managed_nodes`: a whole number of at least one, and only with
/// the lifecycle family on (`features` names `lifecycle`). Issue 2904.
fn lifecycle_managed_nodes_key(
    doc: &toml::Table,
    features: &[String],
    file: &Path,
) -> Result<Option<usize>, String> {
    let Some(v) = doc
        .get("lifecycle")
        .and_then(|t| t.as_table())
        .and_then(|t| t.get("managed_nodes"))
    else {
        return Ok(None);
    };
    let n = v
        .as_integer()
        .filter(|&n| n >= 1)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| {
            format!(
                "{}: `[lifecycle] managed_nodes = {v}` must be a whole number of at least 1:                  how many nodes the program makes managed in its own code",
                file.display()
            )
        })?;
    if !features.iter().any(|f| f == "lifecycle") {
        return Err(format!(
            "{}: `[lifecycle] managed_nodes = {n}` counts managed nodes, but no `features`              list declares `lifecycle`; add it, or the image registers no state machine",
            file.display()
        ));
    }
    Ok(Some(n))
}

fn parse_file(path: &Path) -> Result<toml::Table, String> {
    let raw = nros_system_include::read_to_string(path)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    raw.parse::<toml::Table>()
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Read a leaf `system.toml`. A leaf builds ONE image: exactly one
/// `[image.<id>]`, or `[system] default_images = ["<id>"]` naming one of
/// several.
/// `a::b::C`: two or more `::`-separated Rust identifiers.
fn is_rust_path(class: &str) -> bool {
    let segments: Vec<&str> = class.split("::").collect();
    segments.len() >= 2
        && segments.iter().all(|seg| {
            let mut chars = seg.chars();
            chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

fn from_system_toml(path: &Path) -> Result<LeafSystem, String> {
    let doc = parse_file(path)?;
    crate::retired_tables::refuse_retired_tables(&doc, path)?;
    // RFC-0136 D2 -- a leaf builds one image, so it has no alternatives; the
    // table is a workspace bringup's.
    if doc.get("image_alternatives").is_some() {
        return Err(format!(
            "{}: unknown key `[image_alternatives]` in a single-package leaf -- it builds \
             one image, so it has no alternatives to declare; the table belongs in a \
             workspace bringup's `system.toml`",
            path.display()
        ));
    }
    let system = as_table(doc.get("system"));
    let images = as_table(doc.get("image")).cloned().unwrap_or_default();

    let ids: Vec<&String> = images.keys().collect();
    let default_images: Vec<String> = system
        .and_then(|s| s.get("default_images"))
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let id: String = match (ids.as_slice(), default_images.as_slice()) {
        ([], _) => {
            return Err(format!(
                // RFC-0098 D3
                "{}: a single-package leaf must declare the image it builds — add \
                 `[image.<id>]` with `board = \"<board>\"`",
                path.display()
            ));
        }
        ([one], _) => (*one).clone(),
        (_, [one]) => {
            if !images.contains_key(one) {
                return Err(format!(
                    "{}: `[system] default_images = [\"{one}\"]` names no `[image.{one}]`",
                    path.display()
                ));
            }
            one.clone()
        }
        (many, _) => {
            return Err(format!(
                "{}: a single-package leaf builds ONE image, and {} are declared ({}) — \
                 set `[system] default_images = [\"<id>\"]` to choose",
                path.display(),
                many.len(),
                many.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    };
    image_system(&doc, path, &id, Origin::SystemToml(path.to_path_buf()))
}

/// `[image.<id>]` of the `system.toml` document `doc` (read from `path`),
/// resolved: the image over `[image_defaults]` over `[system]`. Shared by a
/// leaf's own file ([`from_system_toml`]) and a bringup's image for one of its
/// entries ([`for_entry`]) — one overlay, whichever file states it.
fn image_system(
    doc: &toml::Table,
    path: &Path,
    id: &str,
    origin: Origin,
) -> Result<LeafSystem, String> {
    let system = as_table(doc.get("system"));
    let SystemEntitiesKey {
        defaults: system_entities_defaults,
        census: system_entities_census,
        none: system_entities_none,
    } = system_entities_key(system, path, matches!(origin, Origin::Bringup(_)))?;
    let defaults = as_table(doc.get("image_defaults"));
    let image = as_table(doc.get("image")).and_then(|t| as_table(t.get(id)));
    // `[image.<id>]` over `[image_defaults]` — the one overlay RFC-0065 D5.1
    // defines (`ImageBlock::with_base`), applied key by key.
    let pick = |key: &str| str_key(image, key).or_else(|| str_key(defaults, key));

    // RFC-0098 D3: every image is built for exactly one board. The CLI
    // renders this as diagnostic NROS-0004 (`ImageNoBoard`), recognising it
    // by [`NAMES_NO_BOARD`].
    let board = pick("board").ok_or_else(|| {
        format!(
            "{}: `[image.{id}]` {NAMES_NO_BOARD}; every image is built for exactly one \
             board: add `board = \"<board>\"` (`nros board list` names them)",
            path.display()
        )
    })?;
    let framework = pick("framework");
    let entry_shape = pick("entry_shape");
    let profile = pick("profile");
    let opt_level = match opt_level_key(image, path, &format!("image.{id}"))? {
        Some(v) => Some(v),
        None => opt_level_key(defaults, path, "image_defaults")?,
    };
    let link = pick("link")
        .map(|s| crate::link_mode::LinkMode::parse(&s))
        .transpose()
        .map_err(|e| format!("{}: `[image.{id}]` {e}", path.display()))?;
    let mut build_cmake_args = string_list(
        as_table(defaults.and_then(|t| t.get("build"))),
        path,
        "image_defaults.build",
        "cmake_args",
    )?;
    build_cmake_args.extend(string_list(
        as_table(image.and_then(|t| t.get("build"))),
        path,
        &format!("image.{id}.build"),
        "cmake_args",
    )?);
    let rmw = pick("rmw").or_else(|| str_key(system, "rmw"));
    let ros_edition = pick("ros_edition").or_else(|| str_key(system, "ros_edition"));
    let domain_id = match u32_key(image, "domain_id", path)? {
        Some(d) => Some(d),
        None => match u32_key(defaults, "domain_id", path)? {
            Some(d) => Some(d),
            None => u32_key(system, "domain_id", path)?,
        },
    };
    // The flat `ip` / `gateway` / `netmask` (RFC-0103 D10g) and the inline
    // `[image.<id>.net.*]` (RFC-0109 D4) are refused by name.
    crate::system_net::refuse_flat_image_net(image, &format!("image.{id}"))
        .and_then(|()| crate::system_net::refuse_flat_image_net(defaults, "image_defaults"))
        .and_then(|()| {
            crate::retired_tables::refuse_retired_image_keys(image, &format!("image.{id}"))
        })
        .and_then(|()| crate::retired_tables::refuse_retired_image_keys(defaults, "image_defaults"))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // RFC-0109 D4 (phase-514) — the image's address and networks are the board
    // network files it names in `os_config`, beside this `system.toml`.
    let at = format!("image.{id}");
    // `[image_defaults]`'s files first, then the image's, CONCATENATED (the
    // overlay `ImageBlock::with_base` gives a list); `conf` is read as the
    // alias of `os_config` it became (RFC-0109 D6).
    let mut os_config = os_config_list(defaults, path, "image_defaults")?;
    os_config.extend(os_config_list(image, path, &at)?);
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let files = crate::system_net::fold_board_net_files(dir, &os_config, &at)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    crate::system_net::check_image_interfaces(id, &files.networks, &files.interfaces)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let run =
        crate::system_net::parse_run(image, id).map_err(|e| format!("{}: {e}", path.display()))?;
    // RFC-0146 D1 -- the image's own table; a shared one is refused.
    crate::image_test::refuse_defaults_test(defaults)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let test =
        crate::image_test::parse_test(image, id).map_err(|e| format!("{}: {e}", path.display()))?;
    // RFC-0132 D4 -- `[image.<id>.can]` over `[image_defaults.can]`, key by key.
    let can = crate::system_net::parse_can(image, &at)
        .and_then(|c| {
            crate::system_net::parse_can(defaults, "image_defaults").map(|base| c.over(&base))
        })
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // `[image.<id>.flash|console]` over `[image_defaults]`'s, KEY BY KEY
    // (phase-528 W1): both are the D5 image rung, and the RunPlan resolver
    // ladders the result over the board's tables the same way.
    let (flash, console) = (|| {
        use crate::target_exec as t;
        let flash = t::over(
            t::parse_image_flash(image, id)?.as_ref(),
            t::parse_flash_at(defaults, "image_defaults")?.as_ref(),
            t::FlashTable::over,
        );
        let console = t::over(
            t::parse_image_console(image, id)?.as_ref(),
            t::parse_console_at(defaults, "image_defaults")?.as_ref(),
            t::ConsoleTable::over,
        );
        Ok::<_, String>((flash, console))
    })()
    .map_err(|e| format!("{}: {e}", path.display()))?;
    // The image's own `locator`, else the project's `[system] locator`
    // (RFC-0109 D6: the default domain's endpoint when it has no RMW file).
    // (An image whose bringup ships an RMW file uses none of this: the CLI
    // refuses an image locator beside one, and `nros::main!` bakes the file's
    // endpoints instead — RFC-0109 D9, `crate::session_properties`.)
    let locator = pick("locator").or_else(|| str_key(system, "locator"));
    // RFC-0109 D6 — the link is the locator's, never a second key.
    let transport = locator
        .as_deref()
        .and_then(link_kind_of_locator)
        .map(str::to_string);
    let network = Network {
        domain_id,
        locator,
        net: files.interfaces,
        networks: files.networks,
        run,
        can,
        can_tables: files.can,
        flash,
        console,
        system: str_key(system, "name"),
        transport,
    };

    let mut components = Vec::new();
    if let Some(rows) = doc.get("component") {
        let rows = rows.as_array().ok_or_else(|| {
            format!(
                "{}: `component` must be an array of tables (`[[component]]`)",
                path.display()
            )
        })?;
        for row in rows {
            let t = row.as_table().ok_or_else(|| {
                format!("{}: every `[[component]]` must be a table", path.display())
            })?;
            let EntitiesKey {
                declared: entities,
                census: entities_from_census,
                defaults: entities_defaults,
            } = entities_key(t, path)?;
            // phase-481 W3 -- eight Zephyr leaves shipped `name =
            // "${NROS_CYCLONE_IDLC}"`, a build-system variable copied into a
            // file nothing substitutes (a phase-445 W3b slip). TOML has no
            // interpolation, so a `${` in an identifier is never what the
            // author meant; refuse it naming the row rather than registering
            // a node by that literal.
            for key in ["pkg", "class", "name"] {
                if let Some(v) = str_key(Some(t), key).filter(|v| v.contains("${")) {
                    return Err(format!(
                        "{}: `[[component]] {key} = \"{v}\"` holds an unsubstituted `${{…}}` -- \
                         system.toml is not expanded by any build system; write the literal {key}",
                        path.display()
                    ));
                }
            }
            // `class` is a Rust path (`<crate ident>::<Type>`): the metadata
            // harness and `nros::main!` both splice it into code. A package
            // name with dashes (`entry-poc::EntryPoc`) is not one, and failed
            // only once the harness compiled it (`expected one of , or >,
            // found -`), killing every fixture build behind it.
            if let Some(class) = str_key(Some(t), "class")
                && !is_rust_path(&class)
            {
                return Err(format!(
                    "{}: `[[component]] class = \"{class}\"` is not a Rust path -- \
                     name the crate by its identifier (dashes become underscores) and the \
                     type after `::`, e.g. `{}`",
                    path.display(),
                    class.replace('-', "_")
                ));
            }
            components.push(LeafComponent {
                pkg: str_key(Some(t), "pkg"),
                class: str_key(Some(t), "class"),
                name: str_key(Some(t), "name"),
                entities,
                entities_from_census,
                entities_defaults,
                dispatch: str_key(Some(t), "dispatch"),
            });
        }
    }

    // `[image.<id>] env` over `[image_defaults] env`, key by key — the same
    // overlay `ImageBlock::with_base` gives a map: the base is a default SET,
    // and the image overwrites only what it also names.
    let mut env = env_table(defaults, path, id)?;
    env.extend(env_table(image, path, id)?);
    let mut knobs = knobs_table(defaults, path, "image_defaults.knobs")?;
    knobs.extend(knobs_table(image, path, &format!("image.{id}.knobs"))?);
    let conf = os_config
        .iter()
        .filter(|f| !f.ends_with(".toml"))
        .cloned()
        .collect();
    let mut ros_args = string_list(defaults, path, "image_defaults", "ros_args")?;
    ros_args.extend(string_list(image, path, &at, "ros_args")?);
    let mut params_files = string_list(defaults, path, "image_defaults", "params_files")?;
    params_files.extend(string_list(image, path, &at, "params_files")?);
    let declared_features = features_key(system, path)?;
    // Issue 2700 -- what THIS image adds (`[image_defaults]` then
    // `[image.<id>]`), composed with the system list by the one function every
    // road shares, so the leaf's build and its pools read the same list.
    let mut image_features = string_list(defaults, path, "image_defaults", "features")?;
    image_features.extend(string_list(image, path, &at, "features")?);
    // phase-556 W13 -- the node-interface switch, most specific table wins, and
    // the effective list every leaf consumer reads. Issue 2772 -- with no
    // table stating one, the image's entry framework decides.
    let node_interfaces = {
        use crate::node_interfaces::{entry_default, from_table, resolve};
        let ni = |t: Option<&toml::Value>, what: &str| {
            from_table(t, what).map_err(|e| format!("{}: {e}", path.display()))
        };
        let image_v = doc
            .get("image")
            .and_then(|t| t.as_table())
            .and_then(|t| t.get(id));
        let declared: Vec<&str> = declared_features
            .iter()
            .chain(image_features.iter())
            .map(String::as_str)
            .collect();
        let resolved = resolve(
            ni(image_v, &format!("[{at}]"))?,
            ni(doc.get("image_defaults"), "[image_defaults]")?,
            ni(doc.get("system"), "[system]")?,
            entry_default(framework.as_deref(), &declared),
        );
        // A compact-format image gets the stock set without `/rosout`.
        crate::node_interfaces::compact_log_default(
            resolved,
            &declared,
            crate::node_interfaces::states_compact_log(&knobs),
        )
    };
    let features = crate::node_interfaces::image_features(
        &declared_features,
        &image_features,
        node_interfaces,
    );
    let lifecycle_managed_nodes = lifecycle_managed_nodes_key(doc, &features, path)?;

    Ok(LeafSystem {
        origin,
        test,
        image: Some(id.to_string()),
        board: Some(board),
        framework,
        entry_shape,
        profile,
        opt_level,
        link,
        build_cmake_args,
        rmw,
        ros_edition,
        network,
        components,
        system_entities_defaults,
        system_entities_census,
        system_entities_none,
        env,
        knobs,
        features,
        declared_features,
        lifecycle_managed_nodes,
        node_interfaces,
        conf,
        os_config,
        ros_args,
        params_files,
        stack_floor_image: str_key(image, "stack_floor_image"),
        stack_floor_raise: stack_floor_raise(image, path, &at)?,
        lints: lints_table(doc, path)?,
    })
}

// RFC-0151 D4.
/// A `system.toml`'s `[lints]` table: lint name to level, as
/// written, the same shape as Cargo's `[lints]`. Applies to every image the
/// file declares. A value that is not a string is refused here; the names and
/// levels are checked by the real-time driver, which knows them.
pub fn lints_table(doc: &toml::Table, path: &Path) -> Result<BTreeMap<String, String>, String> {
    let Some(v) = doc.get("lints") else {
        return Ok(BTreeMap::new());
    };
    let t = v
        .as_table()
        .ok_or_else(|| format!("{}: `[lints]` must be a table", path.display()))?;
    t.iter()
        .map(|(k, v)| match v.as_str() {
            Some(l) => Ok((k.clone(), l.to_string())),
            None => Err(format!(
                "{}: `[lints] {k}` must be a level as a string \
                 (\"allow\", \"warn\", \"deny\" or \"forbid\")",
                path.display()
            )),
        })
        .collect()
}

/// The `[lints]` table of the `system.toml` at `path`; empty when the file
/// does not exist.
pub fn read_lints(path: &Path) -> Result<BTreeMap<String, String>, String> {
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    lints_table(&parse_file(path)?, path)
}

/// `stack_floor = "check" | "raise"` of one `[image.<id>]` table (issue 2400
/// W2b). Anything else is refused: a mistyped opt-in must not read as the
/// default.
fn stack_floor_raise(
    block: Option<&toml::Table>,
    path: &Path,
    table: &str,
) -> Result<bool, String> {
    match block.and_then(|b| b.get("stack_floor")) {
        None => Ok(false),
        Some(v) => match v.as_str() {
            Some("check") => Ok(false),
            Some("raise") => Ok(true),
            _ => Err(format!(
                "{}: `[{table}] stack_floor` is `check` or `raise`; found {v}",
                path.display()
            )),
        },
    }
}

/// `<key> = ["…", …]` of one table — an array of strings, or absent.
fn string_list(
    block: Option<&toml::Table>,
    path: &Path,
    table: &str,
    key: &str,
) -> Result<Vec<String>, String> {
    let Some(v) = block.and_then(|b| b.get(key)) else {
        return Ok(Vec::new());
    };
    let arr = v.as_array().ok_or_else(|| {
        format!(
            "{}: `[{table}] {key}` must be an ARRAY of strings",
            path.display()
        )
    })?;
    arr.iter()
        .map(|item| {
            item.as_str().map(str::to_string).ok_or_else(|| {
                format!(
                    "{}: every `[{table}] {key}` element must be a string; found {item}",
                    path.display()
                )
            })
        })
        .collect()
}

/// `os_config = ["<file>", …]` of one table, with the `conf` it generalised
/// read as its alias (RFC-0109 D6) — an array of strings, or absent. A table
/// stating both is refused.
fn os_config_list(
    block: Option<&toml::Table>,
    path: &Path,
    table: &str,
) -> Result<Vec<String>, String> {
    if block.is_some_and(|b| b.contains_key("conf") && b.contains_key("os_config")) {
        return Err(format!(
            // RFC-0109 D6
            "{}: `[{table}]` states both `conf` and `os_config`; `conf` is the Zephyr-only \
             spelling of `os_config` — move its entries into `os_config`",
            path.display()
        ));
    }
    let Some((key, v)) = ["conf", "os_config"]
        .iter()
        .find_map(|k| block.and_then(|b| b.get(*k)).map(|v| (*k, v)))
    else {
        return Ok(Vec::new());
    };
    let arr = v.as_array().ok_or_else(|| {
        format!(
            "{}: `[{table}] {key}` must be an ARRAY of file names, e.g. [\"prj-xrce.conf\"]",
            path.display()
        )
    })?;
    arr.iter()
        .map(|item| {
            item.as_str().map(str::to_string).ok_or_else(|| {
                format!(
                    "{}: every `[{table}] {key}` element must be a string; found {item}",
                    path.display()
                )
            })
        })
        .collect()
}

/// `[<table>.<group>] <name> = <value>` of one image block, flattened.
fn knobs_table(
    block: Option<&toml::Table>,
    path: &Path,
    table: &str,
) -> Result<BTreeMap<String, KnobValue>, String> {
    let Some(v) = block.and_then(|b| b.get("knobs")) else {
        return Ok(BTreeMap::new());
    };
    let t = v.as_table().ok_or_else(|| {
        format!(
            "{}: `[{table}]` must be a TABLE of `[{table}.<group>] <name> = <value>` rows",
            path.display()
        )
    })?;
    flatten_knobs(t, &format!("[{table}]")).map_err(|e| format!("{}: {e}", path.display()))
}

/// `env = { KEY = "VALUE" }` of one image block.
///
/// Values are strings, always: an environment variable IS a string, and
/// accepting an integer here would make `X = 2` and `X = "2"` two spellings of
/// one row that a later `deny_unknown_fields` schema would have to keep
/// agreeing about. The error says which spelling to write.
fn env_table(
    block: Option<&toml::Table>,
    path: &Path,
    id: &str,
) -> Result<BTreeMap<String, String>, String> {
    let Some(t) = block.and_then(|b| b.get("env")) else {
        return Ok(BTreeMap::new());
    };
    let t = t.as_table().ok_or_else(|| {
        format!(
            "{}: `[image.{id}] env` must be a TABLE of `KEY = \"VALUE\"` rows",
            path.display()
        )
    })?;
    t.iter()
        .map(|(k, v)| {
            v.as_str()
                .map(|s| (k.clone(), s.to_string()))
                .ok_or_else(|| {
                    format!(
                        "{}: `[image.{id}] env` row `{k}` is a {}, not a string — an environment \
                     value is a string, so write `{k} = \"{v}\"`",
                        path.display(),
                        v.type_str()
                    )
                })
        })
        .collect()
}

/// The retired DEPLOYMENT keys a manifest table still carries, by name.
///
/// `[package.metadata.nros.node]` / `component` are not among them: on a
/// single-package leaf they retired with W3b (and `check-leaf-deployment-
/// spelling` refuses them there), but on a workspace node package they are
/// node REGISTRATION, not a deployment, and the deployment reader
/// has no business refusing them.
#[must_use]
pub fn retired_deployment_keys(nros: &toml::Table) -> Vec<String> {
    let mut out = Vec::new();
    if as_table(nros.get("entry")).is_some_and(|e| e.contains_key("deploy")) {
        out.push("[package.metadata.nros.entry] deploy".to_string());
    }
    if let Some(d) = as_table(nros.get("deploy")) {
        for k in d.keys() {
            out.push(format!("[package.metadata.nros.deploy.{k}]"));
        }
    }
    out
}

/// Refuse a manifest still carrying a retired deployment key, naming each one
/// and where the fact lives now. Nothing reads those keys any more
/// (phase-445 W5 deleted the fallback), so leaving one is worse than an error:
/// it READS like the board choice and is not.
fn refuse_retired_manifest_keys(dir: &Path) -> Result<(), String> {
    let manifest = dir.join("Cargo.toml");
    if !manifest.is_file() {
        return Ok(());
    }
    let doc = parse_file(&manifest)?;
    let Some(nros) = doc
        .get("package")
        .and_then(|p| p.get("metadata"))
        .and_then(|m| m.get("nros"))
        .and_then(|n| n.as_table())
    else {
        return Ok(());
    };
    let left = retired_deployment_keys(nros);
    if left.is_empty() {
        return Ok(());
    }
    Err(format!(
        // RFC-0098 D3/D5, phase-445 W5
        "{} carries {} — retired: nothing reads it. State the \
         deployment as `[image.<id>] board = \"<board>\"` (+ `rmw`, `domain_id`, `locator`, …) \
         in {} for a single-package example, or in the workspace bringup's `system.toml` image \
         that builds this entry (`entry = \"<pkg>\"`), and delete the table.",
        manifest.display(),
        left.join(", "),
        dir.join(SYSTEM_TOML).display(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(files: &[(&str, &str)]) -> tempdir::Dir {
        let d = tempdir::Dir::new();
        for (name, body) in files {
            std::fs::write(d.path().join(name), body).unwrap();
        }
        d
    }

    /// RFC-0136 D2 -- `[image_alternatives]` is a workspace bringup's table:
    /// a single-package leaf carrying it is refused, naming the key.
    #[test]
    fn a_leaf_with_image_alternatives_is_refused() {
        let d = leaf(&[
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            (
                "system.toml",
                "[system]\nname = \"p\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
                 [image.a]\nboard = \"linux\"\n[image.b]\nboard = \"linux\"\n\
                 [image_alternatives]\ng = [\"a\", \"b\"]\n",
            ),
        ]);
        let e = read(d.path()).unwrap_err();
        assert!(
            e.contains("unknown key `[image_alternatives]` in a single-package leaf"),
            "{e}"
        );
    }

    /// RFC-0151 D4 -- a leaf's `[lints]` table is read as written; a value
    /// that is not a string is refused, naming the key.
    #[test]
    fn a_leaf_carries_its_lints_table() {
        let base = "[system]\nname = \"p\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
                    [image.a]\nboard = \"linux\"\n";
        let d = leaf(&[
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            (
                "system.toml",
                &format!("{base}[lints]\nrt-premise = \"allow\"\n"),
            ),
        ]);
        let l = read(d.path()).unwrap().unwrap();
        assert_eq!(
            l.lints,
            BTreeMap::from([("rt-premise".to_string(), "allow".to_string())])
        );
        assert_eq!(read_lints(&d.path().join("system.toml")).unwrap(), l.lints);

        let d = leaf(&[
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            ("system.toml", &format!("{base}[lints]\nrt-premise = 1\n")),
        ]);
        let e = read(d.path()).unwrap_err();
        assert!(e.contains("`[lints] rt-premise` must be a level"), "{e}");
    }

    /// Minimal self-cleaning temp dir; this crate carries no dev-deps.
    mod tempdir {
        use std::path::{Path, PathBuf};
        pub struct Dir(PathBuf);
        impl Dir {
            pub fn new() -> Self {
                use std::sync::atomic::{AtomicUsize, Ordering};
                static N: AtomicUsize = AtomicUsize::new(0);
                let p = std::env::temp_dir().join(format!(
                    "nros-leaf-system-{}-{}",
                    std::process::id(),
                    N.fetch_add(1, Ordering::Relaxed)
                ));
                let _ = std::fs::remove_dir_all(&p);
                std::fs::create_dir_all(&p).unwrap();
                Dir(p)
            }
            pub fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    const CARGO: &str = "[package]\nname = \"talker\"\nversion = \"0.1.0\"\n";

    const SYSTEM: &str = r#"
[system]
name = "talker"
rmw = "zenoh"
domain_id = 3
locator = "tcp/10.0.2.2:7447"

[[component]]
pkg = "esp32_talker"
class = "esp32_talker::Talker"
name = "talker"
entities = ["publisher:std_msgs/msg/String:/chatter", "timer"]
dispatch = "deferred"

[image.esp32]
board = "esp32-c3-baremetal"
locator = "tcp/10.0.2.2:9800"
"#;

    /// A board network file for [`SYSTEM`]'s image (RFC-0109 D4).
    const BOARD_NET: &str = "[eth0]\nnetwork = \"qemu\"\nhost = 50\n";

    /// phase-481 W1 — an image named explicitly is resolved from a leaf with
    /// several (where [`read`] refuses to choose) and from a bringup (where
    /// [`read`] answers nothing); an unknown id is refused naming the declared
    /// ones.
    #[test]
    fn a_named_image_is_read_from_a_leaf_or_a_bringup() {
        let two = "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n\
                   [image.zephyr_zenoh]\nboard = \"zephyr\"\n\n\
                   [image.zephyr_xrce]\nboard = \"zephyr\"\nrmw = \"xrce\"\n";
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", two)]);
        assert!(read(d.path()).is_err(), "two images, nothing chosen");
        let x = read_image(d.path(), "zephyr_xrce")
            .unwrap()
            .expect("declared");
        assert!(matches!(x.origin, Origin::SystemToml(_)));
        assert_eq!(x.image.as_deref(), Some("zephyr_xrce"));
        assert_eq!(x.rmw.as_deref(), Some("xrce"));
        let z = read_image(d.path(), "zephyr_zenoh").unwrap().unwrap();
        assert_eq!(z.rmw.as_deref(), Some("zenoh"), "falls through to [system]");
        let e = read_image(d.path(), "nope").unwrap_err();
        assert!(
            e.contains("zephyr_xrce") && e.contains("zephyr_zenoh"),
            "{e}"
        );

        let bringup = leaf(&[("system.toml", two)]);
        assert_eq!(read(bringup.path()).unwrap(), None, "a bringup is no leaf");
        let b = read_image(bringup.path(), "zephyr_zenoh").unwrap().unwrap();
        assert!(matches!(b.origin, Origin::Bringup(_)));

        let empty = leaf(&[("Cargo.toml", CARGO)]);
        assert_eq!(read_image(empty.path(), "x").unwrap(), None);
    }

    /// RFC-0111 D1 (phase-562 W1) -- `[image.<id>] framework` is read as
    /// written, over `[image_defaults]`; an image naming none leaves it
    /// `None` for the board's default to apply.
    #[test]
    fn an_image_framework_is_read_over_the_defaults() {
        let doc = "[system]\nname = \"t\"\n\n\
                   [image_defaults]\nframework = \"owned-spin\"\n\n\
                   [image.rtic]\nboard = \"mps2-an385-baremetal\"\nframework = \"rtic\"\n\n\
                   [image.plain]\nboard = \"mps2-an385-baremetal\"\n";
        let d = leaf(&[("system.toml", doc)]);
        let r = read_image(d.path(), "rtic").unwrap().unwrap();
        assert_eq!(r.framework.as_deref(), Some("rtic"));
        let p = read_image(d.path(), "plain").unwrap().unwrap();
        assert_eq!(
            p.framework.as_deref(),
            Some("owned-spin"),
            "from [image_defaults]"
        );
        let none = "[system]\nname = \"t\"\n\n[image.x]\nboard = \"linux\"\n";
        let n = leaf(&[("system.toml", none)]);
        assert_eq!(read_image(n.path(), "x").unwrap().unwrap().framework, None);
        // Issue 2772 -- the RTIC entry registers no node services, so its
        // image gets no stock set by default; the plain one does.
        assert!(r.features.is_empty(), "{:?}", r.features);
        assert!(p.features.iter().any(|f| f == "param_services"));
    }

    /// phase-481 W3 — `conf` names the image's framework fragments:
    /// `[image_defaults] conf` first, then the image's own (concatenated, the
    /// `ImageBlock::with_base` overlay for a list); absent is empty; a non-array
    /// or a non-string element is refused naming the table.
    #[test]
    fn conf_concatenates_defaults_then_the_image() {
        let t = "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndefault_images = [\"a\"]\n\n\
                 [image_defaults]\nconf = [\"base.conf\"]\n\n\
                 [image.a]\nboard = \"zephyr\"\nconf = [\"prj-zenoh.conf\"]\n\n\
                 [image.b]\nboard = \"zephyr\"\n";
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", t)]);
        assert_eq!(
            read(d.path()).unwrap().unwrap().conf,
            vec!["base.conf", "prj-zenoh.conf"]
        );
        assert_eq!(
            read_image(d.path(), "b").unwrap().unwrap().conf,
            vec!["base.conf"]
        );
        let none = leaf(&[("Cargo.toml", CARGO), ("system.toml", SYSTEM)]);
        assert!(read(none.path()).unwrap().unwrap().conf.is_empty());
        let bad = leaf(&[
            ("Cargo.toml", CARGO),
            (
                "system.toml",
                "[image.a]\nboard = \"zephyr\"\nconf = \"prj.conf\"\n",
            ),
        ]);
        let e = read(bad.path()).unwrap_err();
        assert!(e.contains("[image.a] conf") && e.contains("ARRAY"), "{e}");
    }

    /// phase-481 W3 -- a `${VAR}` in a component identifier is a build-system
    /// variable nothing expands; refused naming the key.
    #[test]
    fn an_unsubstituted_variable_in_a_component_is_refused() {
        let t = "[system]\nname = \"t\"\n\n[[component]]\npkg = \"p\"\n\
                 class = \"p::C\"\nname = \"${NROS_CYCLONE_IDLC}\"\n\n\
                 [image.a]\nboard = \"zephyr\"\n";
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", t)]);
        let e = read(d.path()).unwrap_err();
        assert!(
            e.contains("[[component]] name") && e.contains("${NROS_CYCLONE_IDLC}"),
            "{e}"
        );
    }

    /// A `class` that is not a Rust path (a dashed package name) is refused at
    /// read time, naming the identifier spelling, instead of failing later
    /// inside the metadata harness's compile.
    #[test]
    fn a_class_that_is_not_a_rust_path_is_refused() {
        let t = "[system]\nname = \"t\"\n\n[[component]]\npkg = \"entry-poc\"\n\
                 class = \"entry-poc::EntryPoc\"\nname = \"e\"\n\n\
                 [image.a]\nboard = \"zephyr\"\n";
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", t)]);
        let e = read(d.path()).unwrap_err();
        assert!(
            e.contains("not a Rust path") && e.contains("entry_poc::EntryPoc"),
            "{e}"
        );
        for ok in ["a::B", "a_b::c::D", "_x::Y1"] {
            assert!(is_rust_path(ok), "{ok}");
        }
        for bad in ["A", "a-b::C", "a::", "::C", "1a::B", "a::b c"] {
            assert!(!is_rust_path(bad), "{bad}");
        }
    }

    #[test]
    fn a_single_package_leaf_resolves_from_its_system_toml() {
        let sys = format!("{SYSTEM}os_config = [\"board-net.toml\"]\n");
        let d = leaf(&[
            ("Cargo.toml", CARGO),
            ("system.toml", &sys),
            ("board-net.toml", BOARD_NET),
        ]);
        let l = read(d.path()).unwrap().expect("declared");
        assert!(matches!(l.origin, Origin::SystemToml(_)));
        assert_eq!(l.image.as_deref(), Some("esp32"));
        assert_eq!(l.board.as_deref(), Some("esp32-c3-baremetal"));
        assert_eq!(l.rmw.as_deref(), Some("zenoh"));
        // The image's locator beats the system default; the domain falls
        // through to `[system]`.
        assert_eq!(l.network.locator.as_deref(), Some("tcp/10.0.2.2:9800"));
        assert_eq!(l.network.domain_id, Some(3));
        // RFC-0109 D4 — `host = 50` on the built-in `qemu` network, from the
        // board network file, carried as stated: the CLI's resolver turns it
        // into an address.
        let eth0 = &l.network.net["eth0"];
        assert_eq!(eth0.network.as_deref(), Some("qemu"));
        assert_eq!(eth0.host, Some(50));
        assert_eq!(l.components.len(), 1);
        assert_eq!(l.components[0].pkg.as_deref(), Some("esp32_talker"));
        // Issue 1278 — the dispatch strategy has a home here too.
        assert_eq!(l.components[0].dispatch.as_deref(), Some("deferred"));
        assert_eq!(
            l.declared_entities().unwrap(),
            vec!["publisher:std_msgs/msg/String:/chatter", "timer"]
        );
        // Issue 1142 — a leaf that names no feature declares none, exactly as a
        // bringup with an empty `execution.features` does; phase-556 W13 -- it
        // is built with the stock node interfaces, the default.
        assert!(l.declared_features.is_empty());
        assert_eq!(l.features, vec!["param_services", "rosout", "sim_time"]);
    }

    /// Issue 1142 — `[system] features` is the leaf's channel for the service
    /// families the runtime creates on its behalf. Same key, same spelling and
    /// same meaning as a workspace bringup's.
    #[test]
    fn the_system_features_list_is_read_and_a_non_array_names_the_file() {
        let d = leaf(&[
            ("Cargo.toml", CARGO),
            (
                "system.toml",
                "[system]\nname = \"t\"\nfeatures = [\"param_services\", \"lifecycle\"]\n\
                 \n[image.i]\nboard = \"linux\"\n",
            ),
        ]);
        let l = read(d.path()).unwrap().expect("declared");
        assert_eq!(l.declared_features, vec!["param_services", "lifecycle"]);
        assert_eq!(
            l.features,
            vec!["param_services", "lifecycle", "rosout", "sim_time"]
        );

        let d = leaf(&[
            ("Cargo.toml", CARGO),
            (
                "system.toml",
                "[system]\nname = \"t\"\nfeatures = \"param_services\"\n\
                 \n[image.i]\nboard = \"linux\"\n",
            ),
        ]);
        let e = read(d.path()).unwrap_err();
        assert!(e.contains("ARRAY") && e.contains("system.toml"), "{e}");
    }

    /// Issue 2904 -- `[lifecycle] managed_nodes`: read when the lifecycle
    /// family is on; refused without it, and refused below one.
    #[test]
    fn lifecycle_managed_nodes_is_read_and_checked() {
        let at = |system: &str, rest: &str| {
            let d = leaf(&[
                ("Cargo.toml", CARGO),
                (
                    "system.toml",
                    &format!(
                        "[system]\nname = \"t\"\n{system}\n{rest}\n[image.i]\nboard = \"linux\"\n"
                    ),
                ),
            ]);
            read_image(d.path(), "i")
        };
        let l = at(
            "features = [\"lifecycle\"]",
            "[lifecycle]\nmanaged_nodes = 2\n",
        )
        .unwrap()
        .expect("declared");
        assert_eq!(l.lifecycle_managed_nodes, Some(2));
        let l = at("features = [\"lifecycle\"]", "")
            .unwrap()
            .expect("declared");
        assert_eq!(l.lifecycle_managed_nodes, None);
        let e = at(
            "features = [\"params\"]",
            "[lifecycle]\nmanaged_nodes = 2\n",
        )
        .unwrap_err();
        assert!(
            e.contains("managed_nodes") && e.contains("lifecycle"),
            "{e}"
        );
        let e = at(
            "features = [\"lifecycle\"]",
            "[lifecycle]\nmanaged_nodes = 0\n",
        )
        .unwrap_err();
        assert!(e.contains("at least 1"), "{e}");
    }

    /// phase-556 W13 -- the leaf road's switch: (a) absent is the stock set,
    /// (b) `stock` adds the stock set, (c) `none` removes it, (d) the image's
    /// table wins over `[image_defaults]` over `[system]`.
    #[test]
    fn the_node_interface_switch_reaches_the_leaf_features() {
        let at = |system: &str, rest: &str| {
            let d = leaf(&[
                ("Cargo.toml", CARGO),
                (
                    "system.toml",
                    &format!("[system]\nname = \"t\"\n{system}\n{rest}"),
                ),
            ]);
            read_image(d.path(), "i").unwrap().expect("declared")
        };
        let img = "[image.i]\nboard = \"linux\"\n";
        // (a)
        let l = at("", img);
        assert!(l.node_interfaces.is_none());
        assert_eq!(l.features, vec!["param_services", "rosout", "sim_time"]);
        // (b)
        let l = at("node_interfaces = \"stock\"", img);
        assert_eq!(l.features, vec!["param_services", "rosout", "sim_time"]);
        assert!(
            l.declared_features.is_empty(),
            "the declared list is kept apart"
        );
        // (c)
        let l = at(
            "features = [\"param_services\", \"lifecycle\"]",
            "[image.i]\nboard = \"linux\"\nnode_interfaces = \"none\"\n",
        );
        assert_eq!(l.features, vec!["lifecycle"]);
        assert_eq!(l.declared_features, vec!["param_services", "lifecycle"]);
        // (d)
        let l = at(
            "node_interfaces = \"none\"",
            "[image_defaults]\nnode_interfaces = \"stock\"\n[image.i]\nboard = \"linux\"\n",
        );
        assert_eq!(
            l.features,
            vec!["param_services", "rosout", "sim_time"],
            "defaults over system"
        );
        let l = at(
            "node_interfaces = \"stock\"",
            "[image_defaults]\nnode_interfaces = \"stock\"\n\
             [image.i]\nboard = \"linux\"\nnode_interfaces = \"none\"\n",
        );
        assert!(l.features.is_empty(), "image over defaults");
    }

    /// `opt_level` is read as written, a string or an integer, the image's
    /// over `[image_defaults]`; another TOML type is refused.
    #[test]
    fn the_opt_level_is_read_as_written() {
        let at = |rest: &str| {
            let d = leaf(&[
                ("Cargo.toml", CARGO),
                ("system.toml", &format!("[system]\nname = \"t\"\n{rest}")),
            ]);
            read_image(d.path(), "i")
        };
        let img = "[image.i]\nboard = \"linux\"\n";
        assert_eq!(at(img).unwrap().unwrap().opt_level, None);
        let l = at(&format!("{img}opt_level = \"z\"\n")).unwrap().unwrap();
        assert_eq!(l.opt_level.as_deref(), Some("z"));
        let l = at(&format!("{img}opt_level = 3\n")).unwrap().unwrap();
        assert_eq!(l.opt_level.as_deref(), Some("3"));
        let l = at(&format!("[image_defaults]\nopt_level = \"s\"\n{img}"))
            .unwrap()
            .unwrap();
        assert_eq!(l.opt_level.as_deref(), Some("s"), "the defaults apply");
        let l = at(&format!(
            "[image_defaults]\nopt_level = \"s\"\n{img}opt_level = \"z\"\n"
        ))
        .unwrap()
        .unwrap();
        assert_eq!(l.opt_level.as_deref(), Some("z"), "the image wins");
        let err = at(&format!("{img}opt_level = true\n")).unwrap_err();
        assert!(
            err.contains("`[image.i] opt_level` must be a string"),
            "{err}"
        );
    }

    /// Issue 2700 -- an image's own `features` (over `[image_defaults]`) join
    /// the system list in [`LeafSystem::features`], and the image's switch
    /// applies to the union; another image of the same file is untouched.
    #[test]
    fn the_image_features_reach_the_leaf_features() {
        let d = leaf(&[
            ("Cargo.toml", CARGO),
            (
                "system.toml",
                "[system]\nname = \"t\"\nfeatures = [\"param_services\", \"rosout\"]\n\
                 [image_defaults]\nfeatures = [\"lifecycle\"]\n\
                 [image.i]\nboard = \"linux\"\nfeatures = [\"safety\"]\n\
                 [image.off]\nboard = \"linux\"\nnode_interfaces = \"none\"\n",
            ),
        ]);
        let l = read_image(d.path(), "i").unwrap().expect("declared");
        assert_eq!(
            l.features,
            vec![
                "param_services",
                "rosout",
                "lifecycle",
                "safety",
                "sim_time"
            ]
        );
        assert_eq!(l.declared_features, vec!["param_services", "rosout"]);
        let l = read_image(d.path(), "off").unwrap().expect("declared");
        assert_eq!(l.features, vec!["lifecycle"]);
    }

    #[test]
    fn a_cmake_leaf_is_a_package_too() {
        let d = leaf(&[("CMakeLists.txt", "project(x)\n"), ("system.toml", SYSTEM)]);
        assert!(read(d.path()).unwrap().is_some());
    }

    #[test]
    fn a_bringup_system_toml_is_not_a_leaf() {
        // No build file beside it: a workspace bringup, whose images the
        // builder chooses. Not this reader's question.
        let d = leaf(&[("system.toml", SYSTEM)]);
        assert_eq!(read(d.path()).unwrap(), None);
    }

    #[test]
    fn a_retired_deployment_key_is_refused_naming_where_the_fact_lives() {
        // The fallback that read these is gone (phase-445 W5). A manifest still
        // carrying one must not resolve to "no deployment" and then fail far
        // away as "declares no board" — it is refused where it is.
        for (tables, key) in [
            (
                "[package.metadata.nros.entry]\ndeploy = \"freertos\"\n",
                "[package.metadata.nros.entry] deploy",
            ),
            (
                "[package.metadata.nros.deploy.zephyr]\nrmw = \"zenoh\"\n",
                "[package.metadata.nros.deploy.zephyr]",
            ),
        ] {
            let d = leaf(&[("Cargo.toml", &format!("{CARGO}\n{tables}"))]);
            let e = read(d.path()).unwrap_err();
            assert!(e.contains(key), "names the key: {e}");
            assert!(e.contains("system.toml"), "names where to write: {e}");
            assert!(!e.contains('\n'), "one line: {e}");
        }
    }

    #[test]
    fn node_and_component_tables_are_not_a_deployment() {
        // A workspace NODE package declares its class for the metadata
        // pipeline; that is not this reader's refusal to make.
        let d = leaf(&[(
            "Cargo.toml",
            &format!(
                "{CARGO}\n[package.metadata.nros.node]\nclass = \"t::Talker\"\n\
                 [package.metadata.nros.component]\nentities = [\"timer\"]\n"
            ),
        )]);
        assert_eq!(read(d.path()).unwrap(), None);
    }

    #[test]
    fn a_manifest_with_no_nros_metadata_declares_nothing() {
        let d = leaf(&[("Cargo.toml", CARGO)]);
        assert_eq!(read(d.path()).unwrap(), None);
    }

    const BRINGUP: &str = r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[image_defaults]
rmw = "zenoh"

[image.esp32]
board = "esp32-c3-baremetal"
locator = "tcp/10.0.2.2:9830"

[image.zephyr]
board = "zephyr"
entry = "zephyr_entry"
locator = "tcp/127.0.0.1:7430"

[image.zephyr_robot1]
board = "zephyr"
entry = "zephyr_entry_robot1"
domain_id = 4
"#;

    /// `<ws>/src/{demo_bringup,<entry>}` with the bringup's `system.toml`.
    fn workspace(entry: &str, entry_manifest: &str) -> (tempdir::Dir, PathBuf, PathBuf) {
        let d = tempdir::Dir::new();
        let bringup = d.path().join("src/demo_bringup");
        let e = d.path().join("src").join(entry);
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::create_dir_all(&e).unwrap();
        std::fs::write(bringup.join("system.toml"), BRINGUP).unwrap();
        std::fs::write(e.join("Cargo.toml"), entry_manifest).unwrap();
        (d, bringup, e)
    }

    #[test]
    fn a_generated_entry_finds_the_image_it_was_generated_for() {
        // `nros build` names the entry `<id>_entry`; that name is the claim.
        let (_d, bringup, e) = workspace("esp32_entry", CARGO);
        let l = for_entry(&e, "esp32_entry", &bringup)
            .unwrap()
            .expect("claimed");
        assert_eq!(l.image.as_deref(), Some("esp32"));
        assert_eq!(l.board.as_deref(), Some("esp32-c3-baremetal"));
        assert_eq!(l.network.locator.as_deref(), Some("tcp/10.0.2.2:9830"));
        // `[system]` fills what the image leaves out — the leaf overlay.
        assert_eq!(l.network.domain_id, Some(0));
        assert!(matches!(l.origin, Origin::Bringup(_)));
    }

    /// RFC-0071 D19 — several images may name one owned entry; the image being
    /// built picks, and with none named the claim is an error listing them.
    #[test]
    fn an_owned_entry_named_by_several_images_resolves_per_image() {
        let d = tempdir::Dir::new();
        let bringup = d.path().join("src/demo_bringup");
        let e = d.path().join("src/probe");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::create_dir_all(&e).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"probe\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n\
             [image_defaults]\nboard = \"linux\"\n\n\
             [image.linux]\nentry = \"probe\"\n\n\
             [image.linux_xrce]\nentry = \"probe\"\nrmw = \"xrce\"\n",
        )
        .unwrap();
        std::fs::write(e.join("Cargo.toml"), CARGO).unwrap();
        let xrce = for_entry_as(&e, "probe", &bringup, Some("linux_xrce"))
            .unwrap()
            .expect("claimed");
        assert_eq!(xrce.image.as_deref(), Some("linux_xrce"));
        let plain = claiming_image_as(&e, "probe", [bringup.as_path()], Some("linux"))
            .unwrap()
            .expect("claimed");
        assert_eq!(plain.image.as_deref(), Some("linux"));
        let none = for_entry_as(&e, "probe", &bringup, None).unwrap_err();
        assert!(none.contains("linux, linux_xrce"), "{none}");
        let other = for_entry_as(&e, "probe", &bringup, Some("esp32")).unwrap_err();
        assert!(other.contains("names none of them"), "{other}");
        // A question every claimant answers alike takes the first of them.
        let any = claiming_image_any(&e, "probe", [bringup.as_path()])
            .unwrap()
            .expect("claimed");
        assert_eq!(any.board.as_deref(), Some("linux"));
    }

    /// Issue 1289 — an entry is the package an image CLAIMS; a manifest table
    /// says nothing either way.
    #[test]
    fn an_entry_is_what_an_image_claims_not_what_a_manifest_marks() {
        // Claimed by NAME (a generated `<id>_entry`), with no marker at all.
        let (d, bringup, e) = workspace("esp32_entry", CARGO);
        let l = claiming_image(&e, "esp32_entry", [bringup.as_path()])
            .unwrap()
            .expect("an image claims it, so it is an entry");
        assert_eq!(l.image.as_deref(), Some("esp32"));
        // Claimed by `entry = "<pkg>"`.
        let z = d.path().join("src/zephyr_entry");
        std::fs::create_dir_all(&z).unwrap();
        std::fs::write(z.join("Cargo.toml"), CARGO).unwrap();
        let l = claiming_image(&z, "zephyr_entry", [bringup.as_path()])
            .unwrap()
            .expect("claimed by entry =");
        assert_eq!(l.image.as_deref(), Some("zephyr"));
        // A package carrying the old empty marker that NO image claims is not
        // an entry: the marker was never the fact.
        let (_d2, bringup2, marked) = workspace(
            "talker_pkg",
            &format!("{CARGO}\n[package.metadata.nros.entry]\n"),
        );
        assert_eq!(
            claiming_image(&marked, "talker_pkg", [bringup2.as_path()]).unwrap(),
            None
        );
        // A single-package leaf is its own image, whatever bringups are given.
        let leafd = leaf(&[("Cargo.toml", CARGO), ("system.toml", SYSTEM)]);
        assert!(
            claiming_image(leafd.path(), "talker", std::iter::empty::<&Path>())
                .unwrap()
                .is_some()
        );
        // A `system.toml` beside a PACKAGE passed as a bringup is a leaf, not
        // a bringup: it claims nothing for anyone else.
        assert_eq!(
            claiming_image(&marked, "talker_pkg", [leafd.path()]).unwrap(),
            None
        );
    }

    #[test]
    fn an_explicit_entry_key_claims_and_beats_the_derived_name() {
        let (_d, bringup, e) = workspace("zephyr_entry_robot1", CARGO);
        let l = for_entry(&e, "zephyr_entry_robot1", &bringup)
            .unwrap()
            .expect("claimed");
        assert_eq!(l.image.as_deref(), Some("zephyr_robot1"));
        assert_eq!(l.network.domain_id, Some(4));
        // `[image.zephyr] entry = "zephyr_entry"` derives `zephyr_entry` from
        // its id too, and names it — ONE claim, not two.
        let (_d, bringup, e) = workspace("zephyr_entry", CARGO);
        let l = for_entry(&e, "zephyr_entry", &bringup).unwrap().unwrap();
        assert_eq!(l.image.as_deref(), Some("zephyr"));
        assert_eq!(l.network.locator.as_deref(), Some("tcp/127.0.0.1:7430"));
    }

    #[test]
    fn an_entry_no_image_claims_has_no_deployment() {
        let (_d, bringup, e) = workspace("unrelated_entry", CARGO);
        assert_eq!(for_entry(&e, "unrelated_entry", &bringup).unwrap(), None);
    }

    #[test]
    fn two_images_claiming_one_entry_is_refused() {
        let (_d, bringup, e) = workspace("zephyr_entry", CARGO);
        let two =
            format!("{BRINGUP}\n[image.zephyr_b]\nboard = \"zephyr\"\nentry = \"zephyr_entry\"\n");
        std::fs::write(bringup.join("system.toml"), two).unwrap();
        let err = for_entry(&e, "zephyr_entry", &bringup).unwrap_err();
        assert!(err.contains("zephyr, zephyr_b"), "{err}");
    }

    #[test]
    fn an_entry_still_on_a_retired_key_is_refused_even_when_an_image_claims_it() {
        let (_d, bringup, e) = workspace(
            "zephyr_entry",
            &format!("{CARGO}\n[package.metadata.nros.entry]\ndeploy = \"zephyr\"\n"),
        );
        let err = for_entry(&e, "zephyr_entry", &bringup).unwrap_err();
        assert!(
            err.contains("[package.metadata.nros.entry] deploy"),
            "{err}"
        );
    }

    #[test]
    fn the_entry_name_rule_is_the_builders() {
        assert_eq!(entry_package_name("linux_robot1"), "linux_robot1_entry");
        assert_eq!(entry_package_name("esp32-qemu"), "esp32_qemu_entry");
        assert_eq!(entry_package_name("a.b/c"), "a_b_c_entry");
    }

    #[test]
    fn both_spellings_present_is_refused_naming_each_leftover() {
        let d = leaf(&[
            (
                "Cargo.toml",
                &format!(
                    "{CARGO}\n[package.metadata.nros.entry]\ndeploy = \"native\"\n\n\
                     [package.metadata.nros.deploy.native]\nrmw = \"zenoh\"\n"
                ),
            ),
            ("system.toml", SYSTEM),
        ]);
        let e = read(d.path()).unwrap_err();
        assert!(e.contains("[package.metadata.nros.entry] deploy"), "{e}");
        assert!(e.contains("[package.metadata.nros.deploy.native]"), "{e}");
        assert!(e.contains("system.toml"), "{e}");
    }

    #[test]
    fn an_entry_table_without_deploy_is_not_a_conflict() {
        // `max_callbacks` / `node_pkgs` are not deployment facts and do not
        // retire with RFC-0098.
        let d = leaf(&[
            (
                "Cargo.toml",
                &format!("{CARGO}\n[package.metadata.nros.entry]\nmax_callbacks = 8\n"),
            ),
            ("system.toml", SYSTEM),
        ]);
        assert!(read(d.path()).unwrap().is_some());
    }

    #[test]
    fn several_images_need_a_default() {
        let two = format!("{SYSTEM}\n[image.linux]\nboard = \"linux\"\n");
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &two)]);
        let e = read(d.path()).unwrap_err();
        assert!(e.contains("default_images"), "{e}");

        let chosen = two.replace("[system]\n", "[system]\ndefault_images = [\"linux\"]\n");
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &chosen)]);
        let l = read(d.path()).unwrap().unwrap();
        assert_eq!(l.board.as_deref(), Some("linux"));
        // `linux` sets no locator of its own: the system default applies.
        assert_eq!(l.network.locator.as_deref(), Some("tcp/10.0.2.2:7447"));
    }

    #[test]
    fn an_image_without_a_board_is_refused() {
        let bad = SYSTEM.replace("board = \"esp32-c3-baremetal\"\n", "");
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &bad)]);
        assert!(read(d.path()).unwrap_err().contains("names no `board`"));
    }

    #[test]
    fn image_defaults_fill_what_the_image_leaves_out() {
        let with_defaults = format!(
            "{}\n[image_defaults]\nrmw = \"xrce\"\nlocator = \"tcp/10.0.2.2:1\"\n",
            SYSTEM
        );
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &with_defaults)]);
        let l = read(d.path()).unwrap().unwrap();
        assert_eq!(l.rmw.as_deref(), Some("xrce"));
        // The image states its own locator, so the default does not reach it.
        assert_eq!(l.network.locator.as_deref(), Some("tcp/10.0.2.2:9800"));
    }

    /// RFC-0103 D10g (phase-497 W1) — the single-interface spellings are
    /// refused by name on the image and on the defaults, and the refusal names
    /// the `[image.<id>.net.<if>]` that replaces them.
    #[test]
    fn a_flat_ip_gateway_or_netmask_is_refused_naming_the_net_table() {
        for (extra, at) in [
            ("[image.a]\nboard = \"x\"\nip = \"10.0.2.50\"\n", "image.a"),
            (
                "[image.a]\nboard = \"x\"\n[image_defaults]\ngateway = \"10.0.2.2\"\n",
                "image_defaults",
            ),
        ] {
            let t = format!("[system]\nname = \"t\"\n{extra}");
            let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &t)]);
            let e = read(d.path()).unwrap_err();
            assert!(
                e.contains(&format!("`{at}`")) && e.contains("which is retired"),
                "{e}"
            );
        }
    }

    /// RFC-0109 D6 (phase-514 W4/W6) — `[network.<name>]` and the inline
    /// `[image.<id>.net.*]` are refused naming their new homes; the locator is
    /// the image's own over `[system]`'s; `[image.<id>.run] nic` is read.
    #[test]
    fn network_tables_moved_out_and_the_run_nic_is_read() {
        for (extra, names) in [
            (
                "[network.lab]\nsubnet = \"192.168.50.0/24\"\n[image.a]\nboard = \"x\"\n",
                "`[network]` is retired",
            ),
            (
                "[image.a]\nboard = \"x\"\n[image.a.net.eth0]\nhost = 20\n",
                "`[image.a] net` is retired",
            ),
            (
                "[image.a]\nboard = \"x\"\n[image_defaults.net.eth0]\nhost = 20\n",
                "`[image_defaults] net` is retired",
            ),
        ] {
            let t = format!("[system]\nname = \"t\"\n{extra}");
            let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &t)]);
            let e = read(d.path()).unwrap_err();
            assert!(e.contains(names) && e.contains("is retired ("), "{e}");
        }
        let t = "[system]\nname = \"t\"\nlocator = \"tcp/10.0.2.2:7447\"\n\
                 [image.a]\nboard = \"x\"\nos_config = [\"lab.toml\"]\n\
                 [image.a.run]\nnic = { bridge = \"qemu-br\" }\n";
        let lab = "[eth0]\nnetwork = \"lab\"\nhost = 20\n\
                   [network.lab]\nsubnet = \"192.168.50.0/24\"\n";
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", t), ("lab.toml", lab)]);
        let l = read(d.path()).unwrap().unwrap();
        assert_eq!(l.network.locator.as_deref(), Some("tcp/10.0.2.2:7447"));
        assert_eq!(
            l.network.networks["lab"].subnet.as_deref(),
            Some("192.168.50.0/24")
        );
        assert_eq!(
            l.network.run.nic,
            Some(crate::system_net::Attach::Bridge {
                bridge: "qemu-br".into()
            })
        );
    }

    // RFC-0146 D1.
    /// A leaf image's `[image.<id>.test]` is read and checked,
    /// another image's is not its own, and `[image_defaults.test]` is
    /// refused.
    #[test]
    fn an_image_test_table_is_read_and_a_shared_one_refused() {
        let t = "[system]\nname = \"t\"\n[image.a]\nboard = \"x\"\n\
                 [image.a.test]\nexpect = [\"Publishing:\"]\ntimeout = 30\n";
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", t)]);
        let l = read(d.path()).unwrap().unwrap();
        let test = l.test.expect("the image's test");
        assert_eq!(test.expect, ["Publishing:"]);
        assert_eq!(test.timeout, Some(30.0));

        let t = "[system]\nname = \"t\"\n[image.a]\nboard = \"x\"\n";
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", t)]);
        assert_eq!(read(d.path()).unwrap().unwrap().test, None);

        for (extra, names) in [
            (
                "[image_defaults.test]\nexpect = [\"x\"]\n",
                "`[image_defaults.test]` is not allowed",
            ),
            ("[image.a.test]\ntimeout = 5\n", "could never fail"),
        ] {
            let t = format!("[system]\nname = \"t\"\n[image.a]\nboard = \"x\"\n{extra}");
            let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &t)]);
            let e = read(d.path()).unwrap_err();
            assert!(e.contains(names) && e.contains("system.toml"), "{e}");
        }
    }

    /// Issue 2073 — `ros_args` and `params_files` fold `[image_defaults]`
    /// first, then the image's own, and a non-array is refused by name.
    #[test]
    fn ros_args_and_params_files_fold_defaults_first() {
        let d = tempdir::Dir::new();
        std::fs::write(d.path().join("CMakeLists.txt"), "project(x CXX)\n").unwrap();
        std::fs::write(
            d.path().join("system.toml"),
            "[image_defaults]\nros_args = [\"--ros-args\", \"-p\", \"a:=1\"]\n\
             params_files = [\"base.yaml\"]\n\
             [image.a]\nboard = \"x\"\nros_args = [\"-p\", \"a:=2\"]\n\
             params_files = [\"a.yaml\"]\n",
        )
        .unwrap();
        let l = read(d.path()).unwrap().unwrap();
        assert_eq!(l.ros_args, ["--ros-args", "-p", "a:=1", "-p", "a:=2"]);
        assert_eq!(l.params_files, ["base.yaml", "a.yaml"]);
        std::fs::write(
            d.path().join("system.toml"),
            "[image.a]\nboard = \"x\"\nros_args = \"-p a:=1\"\n",
        )
        .unwrap();
        let e = read(d.path()).unwrap_err();
        assert!(
            e.contains("[image.a] ros_args") && e.contains("ARRAY"),
            "{e}"
        );
    }

    /// RFC-0109 D6 (phase-514 W4) — `conf` is read as the alias of
    /// `os_config`, over `[image_defaults]`'s files; the RTOS fragments are
    /// `conf`, the whole list `os_config`; a table stating both is refused.
    #[test]
    fn conf_is_an_alias_of_os_config() {
        let t = "[system]\nname = \"t\"\n[image_defaults]\nconf = [\"prj-a.conf\"]\n\
                 [image.a]\nboard = \"x\"\nos_config = [\"prj-b.conf\", \"net.toml\"]\n";
        let d = leaf(&[
            ("Cargo.toml", CARGO),
            ("system.toml", t),
            ("net.toml", BOARD_NET),
        ]);
        let l = read(d.path()).unwrap().unwrap();
        assert_eq!(l.conf, ["prj-a.conf", "prj-b.conf"]);
        assert_eq!(l.os_config, ["prj-a.conf", "prj-b.conf", "net.toml"]);
        assert_eq!(l.network.net["eth0"].host, Some(50));
        let both = "[system]\nname = \"t\"\n\
                    [image.a]\nboard = \"x\"\nconf = [\"a.conf\"]\nos_config = [\"b.conf\"]\n";
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", both)]);
        let e = read(d.path()).unwrap_err();
        assert!(e.contains("both `conf` and `os_config`"), "{e}");
    }

    /// phase-445 W6 — the APP rung. `[image.<id>] env` is what replaced the
    /// `[env]` block a leaf hand-wrote in its own `.cargo/config.toml`.
    #[test]
    fn an_image_states_its_own_build_knobs() {
        let with_env = format!(
            "{SYSTEM}\nenv = {{ NROS_XRCE_BUFFER_BYTES = \"256\", \
             NROS_XRCE_CUSTOM_TRANSPORT_MTU = \"512\" }}\n"
        );
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &with_env)]);
        let l = read(d.path()).unwrap().unwrap();
        assert_eq!(l.env["NROS_XRCE_BUFFER_BYTES"], "256");
        assert_eq!(l.env["NROS_XRCE_CUSTOM_TRANSPORT_MTU"], "512");
        // A leaf that states none has an empty table, never an absent one.
        let plain = leaf(&[("Cargo.toml", CARGO), ("system.toml", SYSTEM)]);
        assert!(read(plain.path()).unwrap().unwrap().env.is_empty());
    }

    #[test]
    fn image_defaults_env_is_a_default_set_the_image_overrides_key_by_key() {
        let both = format!(
            "{SYSTEM}\nenv = {{ A = \"image\" }}\n\n\
             [image_defaults]\nenv = {{ A = \"base\", B = \"base\" }}\n"
        );
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &both)]);
        let l = read(d.path()).unwrap().unwrap();
        assert_eq!(l.env["A"], "image", "the image wins the key it also names");
        assert_eq!(l.env["B"], "base", "and inherits the one it does not");
    }

    /// A leaf image that logs in the compact format builds without the stock
    /// `/rosout`, and one that names `rosout` keeps it for `nros-log` to refuse.
    #[test]
    fn a_compact_leaf_image_builds_without_the_stock_rosout() {
        let stock = format!("{SYSTEM}\n[image.esp32.knobs.log]\nformat = \"compact\"\n");
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &stock)]);
        let l = read(d.path()).unwrap().unwrap();
        assert_eq!(l.features, vec!["param_services", "sim_time"]);
        let named = stock.replace("[system]\n", "[system]\nfeatures = [\"rosout\"]\n");
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &named)]);
        let l = read(d.path()).unwrap().unwrap();
        assert!(l.features.iter().any(|f| f == "rosout"), "{:?}", l.features);
    }

    /// phase-484 W8 (RFC-0103 D6) — `[image.<id>.knobs.<group>] <name>`,
    /// flattened to `<group>.<name>` and typed as written; nested groups join
    /// with `.`, and `[image_defaults.knobs]` sits underneath key by key.
    #[test]
    fn image_knobs_are_read_flat_and_typed_over_the_defaults() {
        let src = format!(
            "{SYSTEM}\n[image.esp32.knobs.zephyr]\nheap_size = 98304\n\n\
             [image.esp32.knobs.zenoh.tx]\nbatch = true\n\n\
             [image.esp32.knobs.log]\nmax_level = \"warn\"\n\n\
             [image_defaults.knobs.zephyr]\nheap_size = 1\n\n\
             [image_defaults.knobs.executor]\nmax_cbs = 16\n"
        );
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &src)]);
        let l = read(d.path()).unwrap().unwrap();
        assert_eq!(
            l.knobs["zephyr.heap_size"],
            KnobValue::Int(98304),
            "the image wins"
        );
        assert_eq!(
            l.knobs["executor.max_cbs"],
            KnobValue::Int(16),
            "the default fills in"
        );
        assert_eq!(l.knobs["zenoh.tx.batch"], KnobValue::Bool(true));
        assert_eq!(l.knobs["log.max_level"], KnobValue::Str("warn".into()));
        assert!(
            l.env.is_empty(),
            "knobs are not env rows until the CLI renders them"
        );
    }

    #[test]
    fn a_knob_with_no_group_or_an_unusable_value_is_refused() {
        for (body, want) in [
            ("[image.esp32.knobs]\nheap_size = 1\n", "has no group"),
            (
                "[image.esp32.knobs.zephyr]\nheap_size = 1.5\n",
                "is a float",
            ),
            (
                "[image.esp32.knobs.zephyr]\nheap_size = [1]\n",
                "is a array",
            ),
        ] {
            let d = leaf(&[
                ("Cargo.toml", CARGO),
                ("system.toml", &format!("{SYSTEM}\n{body}")),
            ]);
            let e = read(d.path()).unwrap_err();
            assert!(e.contains(want) && e.contains("[image.esp32.knobs]"), "{e}");
        }
    }

    #[test]
    fn a_non_string_env_value_names_the_spelling_to_write() {
        let bad = format!("{SYSTEM}\nenv = {{ N = 256 }}\n");
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &bad)]);
        let e = read(d.path()).unwrap_err();
        assert!(e.contains("N = \"256\""), "{e}");
    }

    /// RFC-0109 D6 (phase-514 W4) — the link is DERIVED from the locator's
    /// scheme; the `transport` key that stated it beside the locator is
    /// refused by name, whatever it holds (`talker-xrce` once named its RMW
    /// there, issue 1601).
    #[test]
    fn the_link_is_the_locators_and_a_stated_transport_is_refused() {
        for (loc, want) in [
            ("tcp/10.0.2.2:7447", Some("tcp")),
            ("udp/127.0.0.1:2018", Some("udp")),
            ("serial/UART_0#baudrate=115200", Some("serial")),
            ("custom://uart", Some("custom")),
            ("can/can0", None),
        ] {
            assert_eq!(link_kind_of_locator(loc), want, "{loc}");
            let t = SYSTEM.replace("tcp/10.0.2.2:9800", loc);
            let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &t)]);
            let l = read(d.path()).unwrap().unwrap();
            assert_eq!(l.network.transport.as_deref(), want, "{loc}");
        }
        assert!(is_byte_stream_link(Some("serial")) && is_byte_stream_link(Some("custom")));
        assert!(!is_byte_stream_link(Some("tcp")) && !is_byte_stream_link(None));

        for v in ["xrce", "serial"] {
            let bad = SYSTEM.replace(
                "[image.esp32]",
                &format!("[image.esp32]\ntransport = \"{v}\""),
            );
            let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &bad)]);
            let e = read(d.path()).unwrap_err();
            assert!(
                e.contains("`[image.esp32] transport` is retired") && e.contains("scheme"),
                "{e}"
            );
        }
    }

    #[test]
    fn a_malformed_entities_list_names_the_file() {
        let bad = SYSTEM.replace(
            "entities = [\"publisher:std_msgs/msg/String:/chatter\", \"timer\"]",
            "entities = \"timer\"",
        );
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &bad)]);
        let e = read(d.path()).unwrap_err();
        assert!(e.contains("system.toml") && e.contains("ARRAY"), "{e}");
    }

    /// Issue 1556 -- `entities = "census"` is the opt-in for a leaf whose
    /// entities are read from its own census: no list, and the flag set. Only
    /// that one word; any other string is still the malformed-list refusal.
    #[test]
    fn entities_census_is_the_census_opt_in_and_nothing_else_is() {
        let census = SYSTEM.replace(
            "entities = [\"publisher:std_msgs/msg/String:/chatter\", \"timer\"]",
            "entities = \"census\"",
        );
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &census)]);
        let l = read(d.path()).unwrap().unwrap();
        assert!(l.entities_from_census());
        assert_eq!(l.components[0].entities, None);
        assert_eq!(
            l.declared_entities(),
            None,
            "the opt-in is not a declaration"
        );

        let typo = SYSTEM.replace(
            "entities = [\"publisher:std_msgs/msg/String:/chatter\", \"timer\"]",
            "entities = \"Census\"",
        );
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &typo)]);
        let e = read(d.path()).unwrap_err();
        assert!(e.contains("ARRAY") && e.contains("\"census\""), "{e}");
    }

    /// phase-530 W2 (Ruling R29) -- a leaf with no `[[component]]` has nowhere
    /// to write a component's `entities`, so its opt-out is `[system] entities
    /// = "defaults"`, the same word. Any other value there is refused.
    #[test]
    fn system_level_defaults_opts_out() {
        let body = |entities: &str| {
            format!(
                "[system]\nname = \"t\"\nrmw = \"zenoh\"\n{entities}\n[image.a]\nboard = \"x\"\n"
            )
        };
        let d = leaf(&[
            ("Cargo.toml", CARGO),
            ("system.toml", &body("entities = \"defaults\"")),
        ]);
        let l = read(d.path()).unwrap().unwrap();
        assert!(l.system_entities_defaults);
        assert!(
            l.entities_defaults(),
            "the system-level word is the opt-out too"
        );
        assert!(l.states_entities());

        let d = leaf(&[
            ("Cargo.toml", CARGO),
            ("system.toml", &body("entities = \"census\"")),
        ]);
        let e = read(d.path()).unwrap_err();
        assert!(
            e.contains("[system] entities") && e.contains("\"defaults\""),
            "{e}"
        );
    }

    /// User ruling 2026-12-02 -- a workspace BRINGUP (a `system.toml` with no
    /// `Cargo.toml`/`CMakeLists.txt` beside it) may state `[system] entities =
    /// "census"`, the opt-in that sizes a host image's owned entry by its
    /// census. A standalone leaf still refuses it (above): its census goes on
    /// a `[[component]]`.
    #[test]
    fn a_bringup_may_state_the_system_level_census() {
        let body = |entities: &str| {
            format!(
                "[system]\nname = \"t\"\nrmw = \"zenoh\"\n{entities}\n[image.a]\nboard = \"x\"\n"
            )
        };
        let d = leaf(&[("system.toml", &body("entities = \"census\""))]);
        let l = read_image(d.path(), "a").unwrap().unwrap();
        assert!(l.system_entities_census);
        assert!(!l.system_entities_defaults);

        std::fs::write(d.path().join(SYSTEM_TOML), body("entities = \"defaults\"")).unwrap();
        let l = read_image(d.path(), "a").unwrap().unwrap();
        assert!(!l.system_entities_census);
        assert!(l.system_entities_defaults);

        std::fs::write(d.path().join(SYSTEM_TOML), body("entities = \"other\"")).unwrap();
        let e = read_image(d.path(), "a").unwrap_err();
        assert!(e.contains("[system] entities"), "{e}");

        // The same word beside a manifest is a leaf's, and refused there.
        let leaf_dir = leaf(&[
            ("Cargo.toml", CARGO),
            ("system.toml", &body("entities = \"census\"")),
        ]);
        assert!(read_image(leaf_dir.path(), "a").is_err());
    }

    /// GitHub #7847 -- a bringup's `[system] entities = []` states that its
    /// owned entry registers no ROS entity; a non-empty list is refused,
    /// naming the component, and a standalone leaf refuses even the empty one.
    #[test]
    fn a_bringup_may_state_that_it_registers_no_entity() {
        let body = |entities: &str| {
            format!(
                "[system]\nname = \"t\"\nrmw = \"local\"\n{entities}\n[image.a]\nboard = \"x\"\n"
            )
        };
        let d = leaf(&[("system.toml", &body("entities = []"))]);
        let l = read_image(d.path(), "a").unwrap().unwrap();
        assert!(l.system_entities_none);
        assert!(!l.system_entities_census && !l.system_entities_defaults);
        assert!(l.states_entities());

        std::fs::write(d.path().join(SYSTEM_TOML), body("entities = [\"timer\"]")).unwrap();
        let e = read_image(d.path(), "a").unwrap_err();
        assert!(e.contains("[[component]]"), "{e}");

        let leaf_dir = leaf(&[
            ("Cargo.toml", CARGO),
            ("system.toml", &body("entities = []")),
        ]);
        assert!(read_image(leaf_dir.path(), "a").is_err());
    }

    /// RFC-0120 D4 -- `entities = "defaults"` is the WRITTEN opt-out of the
    /// census a C/C++ leaf now gets by default: no list, no census, and the
    /// flag that says somebody chose the crate defaults. The refusal of any
    /// other word names it beside `"census"`.
    #[test]
    fn entities_defaults_is_the_written_opt_out() {
        let defaults = SYSTEM.replace(
            "entities = [\"publisher:std_msgs/msg/String:/chatter\", \"timer\"]",
            "entities = \"defaults\"",
        );
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &defaults)]);
        let l = read(d.path()).unwrap().unwrap();
        assert!(l.components[0].entities_defaults);
        assert!(l.entities_defaults());
        assert!(!l.entities_from_census());
        assert_eq!(l.components[0].entities, None);
        assert_eq!(l.declared_entities(), None);

        let typo = SYSTEM.replace(
            "entities = [\"publisher:std_msgs/msg/String:/chatter\", \"timer\"]",
            "entities = \"default\"",
        );
        let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &typo)]);
        let e = read(d.path()).unwrap_err();
        assert!(e.contains("\"defaults\""), "{e}");
    }

    /// Issue 2400 W2b -- `stack_floor = "raise"` is the opt-in to a raise;
    /// `"check"` and absent are the default, and any other word is refused so
    /// a mistyped opt-in never reads as the default.
    #[test]
    fn stack_floor_raise_is_an_opt_in_and_a_typo_is_refused() {
        let body = |line: &str| {
            format!("[system]\nname = \"t\"\nrmw = \"zenoh\"\n[image.a]\nboard = \"x\"\n{line}\n")
        };
        for (line, want) in [
            ("", false),
            ("stack_floor = \"check\"", false),
            ("stack_floor = \"raise\"", true),
        ] {
            let d = leaf(&[("Cargo.toml", CARGO), ("system.toml", &body(line))]);
            assert_eq!(
                read(d.path()).unwrap().unwrap().stack_floor_raise,
                want,
                "{line}"
            );
        }
        let d = leaf(&[
            ("Cargo.toml", CARGO),
            ("system.toml", &body("stack_floor = \"raised\"")),
        ]);
        let e = read(d.path()).unwrap_err();
        assert!(e.contains("stack_floor") && e.contains("raise"), "{e}");
    }
}
