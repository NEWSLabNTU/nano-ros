//! phase-291 (#211) — the canonical zephyr-leaf Kconfig→`rustc-env` bake.
//!
//! Every zephyr Rust leaf (standalone example or workspace `zephyr_entry`)
//! calls [`bake_nros_config`] from its `build.rs`, collapsing the previously
//! copy-pasted ~81-line file to:
//!
//! ```ignore
//! fn main() {
//!     zephyr_build::export_kconfig_bool_options(); // Kconfig→cfg bridge (phase-92.4)
//!     nros_zephyr_build::bake_nros_config();       // #17 locator/domain + 0163 XRCE bake
//! }
//! ```
//!
//! What it bakes (known-issue 0017): `nros::main!`'s Zephyr branch and
//! `nros::zephyr_component_main!` read `option_env!("NROS_ENTRY_LOCATOR")` /
//! `option_env!("NROS_ENTRY_DOMAIN_ID")` at compile time; without a baked value the
//! locator falls back to EMPTY → zenoh-pico multicast scouting, which
//! native_sim NSOS can never satisfy (no `connect()` is ever issued). The C
//! API path consumes `CONFIG_NROS_LOCATOR` from Kconfig directly; this
//! helper re-exports the same Kconfig values so Kconfig stays the single
//! source of truth for BOTH languages. (`DOTCONFIG` — the generated
//! `.config` path — is exported by the Zephyr build system.)
//!
//! The bake MUST run in the LEAF's own `build.rs`: `cargo:rustc-env` from a
//! dependency's build script never reaches other crates' compilation, and the
//! `option_env!` reads expand in the leaf. That is why this is a shared
//! build-DEPENDENCY, not logic inside a runtime crate.
//!
//! Zero dependencies by design: upstream `zephyr-build` resolves as a
//! west-module PATH dep only (a leaf `Cargo.lock` entry with no `source =`),
//! so depending on it here would break host `cargo check --workspace`. The
//! `export_kconfig_bool_options()` call therefore stays in the leaf.

use std::{env, fs};

/// Bake the nros Kconfig values into `rustc-env` directives:
///
/// - `CONFIG_NROS_LOCATOR` → `NROS_ENTRY_LOCATOR` (quoted string, phase-225)
/// - `CONFIG_NROS_DOMAIN_ID` → `NROS_ENTRY_DOMAIN_ID` (integer, issue 0161)
/// - issue 0163 — when `CONFIG_NROS_RMW_XRCE=y`, synthesize the `host:port`
///   agent locator from `CONFIG_NROS_XRCE_AGENT_{ADDR,PORT}` (defaults
///   `127.0.0.1:2018`) into the SAME `NROS_ENTRY_LOCATOR` env (mutually exclusive
///   with the zenoh bake — an image selects exactly one RMW). Self-gated, so
///   zenoh-only images (and workspace entries) are unaffected.
///
/// No-op (beyond `rerun-if-env-changed`) when `DOTCONFIG` is unset or the
/// Kconfigs are absent/empty — a host `cargo check` of a leaf stays quiet.
pub fn bake_nros_config() {
    println!("cargo:rerun-if-env-changed=DOTCONFIG");
    println!("cargo:rerun-if-env-changed=NROS_ENTRY_LOCATOR");
    println!("cargo:rerun-if-env-changed=NROS_ENTRY_DOMAIN_ID");
    let Some(body) = env::var("DOTCONFIG").ok().and_then(|p| {
        println!("cargo:rerun-if-changed={p}");
        fs::read_to_string(&p).ok()
    }) else {
        return;
    };
    for line in bake_directives(&body) {
        println!("{line}");
    }
}

/// Pure core of [`bake_nros_config`]: `.config` body → the `cargo:rustc-env`
/// directive lines. Split out so tests assert emission without a cargo run.
fn bake_directives(dotconfig: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(val) = kconfig_str(dotconfig, "CONFIG_NROS_LOCATOR") {
        out.push(format!("cargo:rustc-env=NROS_ENTRY_LOCATOR={val}"));
    }
    if let Some(val) = kconfig_raw(dotconfig, "CONFIG_NROS_DOMAIN_ID") {
        out.push(format!("cargo:rustc-env=NROS_ENTRY_DOMAIN_ID={val}"));
    }
    // Issue 0163 — the XRCE path has no CONFIG_NROS_LOCATOR; its agent
    // endpoint lives in CONFIG_NROS_XRCE_AGENT_{ADDR,PORT}. Synthesize the
    // `host:port` locator the xrce session parser expects.
    if kconfig_raw(dotconfig, "CONFIG_NROS_RMW_XRCE").as_deref() == Some("y") {
        let addr = kconfig_str(dotconfig, "CONFIG_NROS_XRCE_AGENT_ADDR")
            .unwrap_or_else(|| "127.0.0.1".to_string());
        let port = kconfig_raw(dotconfig, "CONFIG_NROS_XRCE_AGENT_PORT")
            .unwrap_or_else(|| "2018".to_string());
        out.push(format!("cargo:rustc-env=NROS_ENTRY_LOCATOR={addr}:{port}"));
    }
    out
}

/// One knob of the registry: every spelling of it derives from this row.
///
/// RFC-0103 D2b, phase-484 W5a. The rows are `knobs.toml` beside this crate,
/// rendered into `knob_registry.rs` by `scripts/gen-knob-registry.py` because
/// this crate is dependency-free and cannot parse TOML in a build script;
/// `just check knob-registry` holds the two equal.
///
/// That replaced a hand table of env↔Kconfig pairs, which phase-468 W4 had
/// already reduced from two tables to one (issue 1233: one Kconfig symbol
/// sized two crates differently because each read its own pairing). What it
/// could not say is that `ZPICO_MAX_PUBLISHERS`, ~~`CONFIG_NROS_MAX_PUBLISHERS`~~
/// and the platform-config key are ONE knob — so each reader spelled the name
/// it knew, and a knob had as many names as it had readers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnobRow {
    /// `NROS_<id>` is the env spelling.
    pub id: &'static str,
    /// The canonical env spelling, `NROS_<id>`.
    pub env: &'static str,
    /// RETIRED env spellings (phase-484 W8): set, each stops the build naming
    /// [`Self::env`]. Kept for good as the error table: an unlisted old name
    /// would be ignored, not refused.
    pub legacy: &'static [&'static str],
    /// The Kconfig symbol the `$DOTCONFIG` rung reads: always
    /// `CONFIG_NROS_<id>`. Until phase-581 W7 the zenoh pools read the
    /// RMW-agnostic demand symbol (`ZENOH_MAX_PUBLISHERS` read
    /// ~~`CONFIG_NROS_MAX_PUBLISHERS`~~); the demand is its own row now
    /// (`entity.max_publishers`, `CONFIG_NROS_ENTITY_MAX_PUBLISHERS`) and the
    /// pool a carrier with no symbol, read through [`Knob::from_demand`].
    pub kconfig: &'static str,
    /// `<group>.<name>` under `[knobs]`, where the platform/board ladder has one.
    pub toml: Option<&'static str>,
    /// `<group>.<name>` under a project's `[image.<id>.knobs]` (phase-484 W8,
    /// RFC-0103 D6): [`Self::toml`] where the row has one, so a project and a
    /// board spell the knob the same way, else the id split at its first `_`.
    pub image_key: &'static str,
    /// The row's type (`bool`, `int`, `hex`, `string`, or a CHOICE type,
    /// `enum` / `enum_list`) for a row the Zephyr module defines, which is also
    /// what an `[image.<id>.knobs]` value must be. A choice row's Kconfig
    /// symbol is a `string` ([`KconfigKnob::ty`]).
    pub ty: Option<&'static str>,
    /// The row's `range <lo> <hi>`, inclusive, where it states one.
    pub range: Option<(i64, i64)>,
    /// Names an `int` knob also accepts in TOML, the index being the value
    /// (`log.max_level = "warn"`). Empty for every other row.
    pub names: &'static [&'static str],
    /// The members a CHOICE row (`ty` `enum` / `enum_list`) takes, in order.
    /// Empty for every other row. Test a value with [`choice_refusal`].
    pub choices: &'static [&'static str],
    /// `Some(reason)` for a knob that no longer EXISTS (RFC-0110 D2 retired the
    /// zenoh lease-task priority). Every spelling of it, the canonical one
    /// included, is refused with [`RETIRED_KNOB_TEMPLATE`]; the row stays as the
    /// error table, the way [`Self::legacy`] does for a rename.
    pub retired: Option<&'static str>,
    /// `Some((platform, reason))` for a knob that means something on ONE
    /// platform only (phase-568 W2c): `ZENOH_SOCKET_TIMEOUT_MS` exists because
    /// Zephyr's zsock serialises send/recv per fd. Stated for another
    /// platform's image it is refused, naming the reason, never ignored.
    pub only_on: Option<(&'static str, &'static str)>,
    /// The unit an integer value is in, authored in the row and
    /// checked against the name's suffix by the generator. `None` for a value
    /// that is not a quantity: a bool, a string, a port, a priority.
    pub unit: Option<KnobUnit>,
    /// What the value describes (phase-569 W2): authored in the row.
    pub scope: KnobScope,
    /// Whether a user states it (phase-569 W2): authored in the row.
    pub class: KnobClass,
    /// For a [`KnobClass::Carrier`]: the knob id, ladder key or fact whose
    /// decision it carries.
    pub carries: Option<&'static str>,
    /// The one-line prompt, where the row has one.
    pub prompt: Option<&'static str>,
    /// The help text, where the row has one.
    pub help: Option<&'static str>,
    /// Where the default comes from, DERIVED by the generator.
    pub default: KnobDefault,
    /// What values the knob takes, DERIVED by the generator.
    pub values: KnobValues,
    /// The one user spelling of a public knob
    /// (`[image.<id>.knobs.<group>] <name>`), DERIVED. `None` for every other
    /// class: a carrier's env or Kconfig spelling is never user surface.
    pub surface: Option<&'static str>,
    /// Every spelling the row replaced, by road, with the factor a value is
    /// converted by (RFC-0140 D4, phase-581 W1): the `retired` list of
    /// `knobs.toml`, and the input of `nros fix`. [`Self::legacy`] is its
    /// `env:` road, which the ladder refuses.
    pub retired_spellings: &'static [RetiredSpelling],
}

/// The unit of a knob's integer value: `knobs.toml`'s `unit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KnobUnit {
    /// Milliseconds.
    Ms,
    /// Microseconds.
    Us,
    /// Seconds.
    S,
    /// Bytes.
    Bytes,
    /// A number of things: slots, entries, callbacks.
    Count,
}

impl KnobUnit {
    /// The word `knobs.toml` spells it with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            KnobUnit::Ms => "ms",
            KnobUnit::Us => "us",
            KnobUnit::S => "s",
            KnobUnit::Bytes => "bytes",
            KnobUnit::Count => "count",
        }
    }
}

/// What a knob's value describes (phase-569 W2, RFC-0133).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnobScope {
    /// What the application needs: pool sizes, depths, timeouts.
    Image,
    /// The hardware: heap, stacks, sockets, link MTU.
    Board,
    /// The RTOS port.
    Platform,
}

/// Whether a user states a knob (phase-569 W2, RFC-0133).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnobClass {
    /// A user states it, at [`KnobRow::surface`].
    Public,
    /// The transport of a decision made elsewhere ([`KnobRow::carries`]).
    Carrier,
    /// A test or tooling hook; never user surface.
    Internal,
    /// The knob no longer exists ([`KnobRow::retired`]).
    Retired,
}

/// Where a knob's default comes from, derived by the generator, never authored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnobDefault {
    /// The Kconfig definition's `default` lines, in order. Kconfig takes the
    /// first whose condition holds; the last is unconditional.
    Kconfig(&'static [KconfigDefault]),
    /// The platform/board ladder's builtin for [`KnobRow::toml`], which the
    /// resolver (`nros-platform-config`) holds.
    Ladder,
    /// Stated only in the code that reads it.
    Unstated,
}

/// One Kconfig `default` line: its value, verbatim, and its `if` condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KconfigDefault {
    pub value: &'static str,
    pub when: Option<&'static str>,
}

/// What values a knob takes, derived by the generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnobValues {
    Bool,
    /// An integer, within [`KnobRow::range`] where stated, also accepting
    /// [`KnobRow::names`] where listed.
    Int,
    Hex,
    String,
    /// An unsigned integer: an untyped row the ladder reads as `usize`.
    UInt,
    /// One of [`KnobRow::choices`].
    Enum,
    /// An ordered, non-empty list of distinct [`KnobRow::choices`], spelled
    /// comma-joined (`sntp,platform`) in env, cmake and Kconfig alike.
    EnumList,
    /// No type stated anywhere the catalog can read.
    Unstated,
}

/// A knob the nano-ros Zephyr module DEFINES as a Kconfig symbol — a registry
/// row with a `type` (phase-484 W5b, RFC-0103 D2b).
///
/// Every such symbol is prompt-less in `zephyr/Kconfig`; the module hook writes
/// `<build>/nros/Kconfig.from-system-toml`, which either gives each one the
/// image's value as a `default` (a project with a `system.toml`) or adds back
/// its prompt (a guest). Both renderings place the definition under the same
/// `if`/`depends on` as the module's own, which is what keeps a value from
/// leaking into an image whose RMW leaves the symbol undefined (D2b's M2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KconfigKnob {
    /// The symbol WITHOUT `CONFIG_` (`NROS_ENTITY_MAX_PUBLISHERS`).
    pub symbol: &'static str,
    /// The registry id of the row that defines it; `-DNROS_OVERRIDE_<id>`.
    pub id: &'static str,
    /// `bool`, `int`, `hex` or `string` (a choice row is a `string`).
    pub ty: &'static str,
    /// The `if` the module's definition sits under, if any.
    pub kconfig_if: Option<&'static str>,
    /// The definition's `depends on` expressions, verbatim.
    pub depends: &'static [&'static str],
}

/// A derived bool the module defines for one member of a CHOICE knob (its
/// row's `member_kconfig`): `y` exactly when the knob's value names `member`,
/// so the module can `select` what the member needs, which Kconfig cannot
/// decide from a string. The module's knob renderer states it for a project;
/// a guest states it beside the knob, and the configure refuses a disagreement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KconfigMember {
    /// The symbol WITHOUT `CONFIG_` (`NROS_CLOCK_SOURCE_HAS_SNTP`).
    pub symbol: &'static str,
    /// The registry id of the choice knob.
    pub id: &'static str,
    /// The member it stands for (`sntp`).
    pub member: &'static str,
    /// The `if` the knob's definition sits under, if any.
    pub kconfig_if: Option<&'static str>,
    /// The bool's `depends on` expressions, verbatim.
    pub depends: &'static [&'static str],
}

/// The road a retired spelling was written on (RFC-0140 D4): `toml:`, `env:`,
/// `kconfig:`, `cmake:` or `run:` in `knobs.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RetiredRoad {
    /// A key in `system.toml` or a platform/board descriptor.
    Toml,
    /// A variable of the BUILD's environment.
    Env,
    /// A Kconfig symbol (`CONFIG_...`) in a conf file or on the command line.
    Kconfig,
    /// A cmake `-D` cache entry.
    Cmake,
    /// A variable of a RUNNING process's environment.
    Run,
}

impl RetiredRoad {
    /// Every road, in the order `knobs.toml` documents them.
    pub const ALL: [RetiredRoad; 5] = [
        RetiredRoad::Toml,
        RetiredRoad::Env,
        RetiredRoad::Kconfig,
        RetiredRoad::Cmake,
        RetiredRoad::Run,
    ];

    /// The prefix `knobs.toml` writes before the `:` (`env`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            RetiredRoad::Toml => "toml",
            RetiredRoad::Env => "env",
            RetiredRoad::Kconfig => "kconfig",
            RetiredRoad::Cmake => "cmake",
            RetiredRoad::Run => "run",
        }
    }

    /// The road a `knobs.toml` prefix names.
    #[must_use]
    pub fn parse(s: &str) -> Option<RetiredRoad> {
        RetiredRoad::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

/// One spelling a registry row replaced (RFC-0140 D4), kept for good so a
/// build or a process that still uses it is refused rather than ignored.
///
/// The entry is the input of `nros fix`: one that states [`Self::instead`] is
/// MANUAL (the text says what to do, no edit is offered); any other is a
/// mechanical rename to the row's spelling on the same road, with the value
/// multiplied by [`Self::factor`]. The generator refuses an entry stating both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetiredSpelling {
    pub road: RetiredRoad,
    /// The old name on that road, without the road prefix.
    pub spelling: &'static str,
    /// new value = old value x factor; 1 for a pure rename.
    pub factor: u32,
    /// The old unit, for the refusal's text only (`KiB`).
    pub from_unit: Option<&'static str>,
    /// Set on a manual retirement: what to do instead.
    pub instead: Option<&'static str>,
}

/// A `system.toml` selection (RFC-0140 D1): `domain_id`, `locator`, ...
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatementRow {
    /// The key a project writes under `[system]` / `[image.<id>]`.
    pub key: &'static str,
    /// The build carrier, `NROS_ENTRY_<KEY>`, where the build carries it.
    pub carrier: Option<&'static str>,
    /// The Kconfig symbol (with `CONFIG_`) where the Zephyr module consumes it.
    pub kconfig: Option<&'static str>,
    pub help: Option<&'static str>,
    pub retired_spellings: &'static [RetiredSpelling],
}

/// What a running process does with a set variable (RFC-0140 D9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvDisposition {
    /// Read: the value overrides the statement, warned once on a mismatch.
    Respect,
    /// Not read; a notice says so.
    Ignore,
    /// The process refuses to start.
    Refuse,
    /// Registered and read, with no statement rule (tooling and test controls).
    Listed,
}

/// A variable a running process reads (RFC-0140 D1 `env` row, Part B). The
/// disposition is the ruled one; the readers follow it as phase-581 W10 to
/// W15 land.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvRow {
    /// The variable (`<N>` marks the variable part of a patterned one).
    pub name: &'static str,
    /// The registry key of a nano-ros variable (`entry.spin_ms`); `None` for
    /// a foreign or patterned one.
    pub key: Option<&'static str>,
    /// The project that defines a foreign variable (`ros2`, `zenoh`, ...).
    pub foreign: Option<&'static str>,
    pub pattern: bool,
    pub disposition: EnvDisposition,
    /// The statement or knob key the value is compared with.
    pub stated: Option<&'static str>,
    /// `str`, `int` or `bool`.
    pub parse: Option<&'static str>,
    /// For a refused variable: what to do instead.
    pub instead: Option<&'static str>,
    /// For a conditionally refused variable: the condition.
    pub refuse_if: Option<&'static str>,
    /// An IGNORE row's stock-ROS default values, set without a notice.
    pub silent: &'static [&'static str],
    pub help: Option<&'static str>,
    pub retired_spellings: &'static [RetiredSpelling],
}

/// An in-tree package that declares rows in its own `nros-knobs.toml`
/// (RFC-0140 D2, phase-581 W2). Its rows are in [`KNOBS`] and [`ENV_ROWS`]
/// with core's; this says whose they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InTreePackage {
    /// `<name>` from the package's `package.xml`.
    pub package: &'static str,
    /// The package's owner word, the first segment of each of its keys.
    pub owner: &'static str,
    /// The file, relative to the checkout.
    pub file: &'static str,
    /// The keys of its knob rows.
    pub knobs: &'static [&'static str],
    /// The variable names of its env rows.
    pub env: &'static [&'static str],
}

// Generated, so rustfmt leaves it as the generator wrote it and `--check` stays exact.
#[rustfmt::skip]
mod knob_registry;
pub use knob_registry::{
    CHOICE_REFUSED_TEMPLATE, IMAGE_ENV_RETIRED_TEMPLATE, KCONFIG_KNOBS, KCONFIG_MEMBERS, KNOBS,
    RETIRED_KNOB_TEMPLATE, RETIRED_TEMPLATE,
};
// Generated beside it: the statement and env rows (phase-581 W1).
#[rustfmt::skip]
mod config_rows;
pub use config_rows::{ENV_ROWS, STATEMENTS};
// Generated beside them: core's owner words and the in-tree packages' rows
// (phase-581 W2).
#[rustfmt::skip]
mod registry_packages;
pub use registry_packages::{CORE_OWNERS, IN_TREE_PACKAGES, RESOURCE_ENV_VARS, RETIRING_OWNERS};
// RFC-0141 D2 (phase-582 W1d): `[knobs.clock]` for a port's C clock code.
pub mod clock_selection;

/// The Kconfig knob whose symbol is `symbol` (with or without `CONFIG_`).
#[must_use]
pub fn kconfig_knob(symbol: &str) -> Option<&'static KconfigKnob> {
    let s = symbol.strip_prefix("CONFIG_").unwrap_or(symbol);
    KCONFIG_KNOBS.iter().find(|k| k.symbol == s)
}

/// The derived member bools of the choice knob `id`, in registry order.
pub fn member_kconfig(id: &str) -> impl Iterator<Item = &'static KconfigMember> + '_ {
    KCONFIG_MEMBERS.iter().filter(move |m| m.id == id)
}

/// Why `value` is not a value of the CHOICE row `row`, or `None` when it is
/// (or `row` is no choice row). The value is spelled as env and cmake carry
/// it: one member, or for an `enum_list` members comma-joined; a Kconfig
/// string's surrounding quotes are not part of it.
#[must_use]
pub fn choice_problem(row: &KnobRow, value: &str) -> Option<String> {
    let mut v = value.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        v = &v[1..v.len() - 1];
    }
    match row.values {
        KnobValues::Enum => {
            if row.choices.contains(&v) {
                None
            } else if v.is_empty() {
                Some("empty".to_string())
            } else {
                Some("not one of the members".to_string())
            }
        }
        KnobValues::EnumList => {
            if v.trim().is_empty() {
                return Some("empty".to_string());
            }
            let items: Vec<&str> = v.split(',').map(str::trim).collect();
            if items.iter().any(|x| x.is_empty()) {
                return Some("an empty member".to_string());
            }
            if let Some(x) = items.iter().find(|x| !row.choices.contains(x)) {
                return Some(format!("`{x}` is not a member"));
            }
            for (i, x) in items.iter().enumerate() {
                if items[..i].contains(x) {
                    return Some(format!("`{x}` is listed twice"));
                }
            }
            None
        }
        _ => None,
    }
}

/// What a CHOICE row takes, in user words.
#[must_use]
pub fn choice_want(row: &KnobRow) -> String {
    let members = row.choices.join(", ");
    if row.values == KnobValues::Enum {
        format!("one of: {members}")
    } else {
        format!("an ordered list of distinct members, comma-separated, at least one, of: {members}")
    }
}

/// The refusal `value`, given under `spelling`, earns for the CHOICE row
/// `row`, in [`CHOICE_REFUSED_TEMPLATE`]'s words (the cmake twin's), or `None`
/// when it is a value of the row.
#[must_use]
pub fn choice_refusal(row: &KnobRow, spelling: &str, value: &str) -> Option<String> {
    let why = choice_problem(row, value)?;
    let key = row.image_key;
    Some(
        CHOICE_REFUSED_TEMPLATE
            .replace("{spelling}", spelling)
            .replace("{value}", value.trim().trim_matches('"'))
            .replace("{why}", &why)
            .replace("{key}", key)
            .replace("{want}", &choice_want(row)),
    )
}

/// The Kconfig knob a registry id names (`-DNROS_OVERRIDE_<id>`).
#[must_use]
pub fn kconfig_knob_by_id(id: &str) -> Option<&'static KconfigKnob> {
    KCONFIG_KNOBS.iter().find(|k| k.id == id)
}

/// The registry row a spelling names, canonical or retired.
#[must_use]
pub fn knob_row(name: &str) -> Option<&'static KnobRow> {
    KNOBS
        .iter()
        .find(|r| r.env == name || r.legacy.contains(&name))
}

/// The registry row whose `[knobs]` key is `key` (`"zenoh.frag_max_bytes"`).
///
/// How the platform/board ladder (`nros-platform-config`) finds the env
/// spelling for a field it holds: the row is the one owner of that pairing,
/// where eleven `*_env_key` match tables used to be.
#[must_use]
pub fn knob_by_toml(key: &str) -> Option<&'static KnobRow> {
    KNOBS.iter().find(|r| r.toml == Some(key))
}

/// The registry row a project states as `[image.<id>.knobs.<group>] <name>`,
/// by its dotted key (`"memory.heap_bytes"`, `"zenoh.tx_batch"`; phase-484 W8).
#[must_use]
pub fn knob_by_image_key(key: &str) -> Option<&'static KnobRow> {
    KNOBS.iter().find(|r| r.image_key == key)
}

/// Why a knob that is not public is not set in a project, and what to set
/// instead: `None` for a public knob, whose `surface` says where it is set.
/// One wording for `nros knob show` and the build-arguments refusal
/// (phase-569 W2c, RFC-0133 D2).
#[must_use]
pub fn not_public_note(r: &KnobRow) -> Option<String> {
    match r.class {
        KnobClass::Public => None,
        KnobClass::Carrier => Some(match r.carries {
            Some(c) => match KNOBS.iter().find(|k| k.id == c) {
                Some(k) => format!(
                    "not set directly: it carries `{}`; set that instead",
                    k.image_key
                ),
                None if c.contains('.') && !c.contains(' ') => {
                    format!(
                        "not set directly: it carries the board's `[knobs] {c}`; set that instead"
                    )
                }
                None => format!("not set directly: it carries {c}"),
            },
            None => "not set directly".to_string(),
        }),
        KnobClass::Internal => Some("not set in a project: a test or tooling hook".to_string()),
        KnobClass::Retired => Some(format!(
            "retired: {}",
            r.retired.unwrap_or("it no longer exists")
        )),
    }
}

/// The catalog's public knobs, in registry order (phase-569 W2): what
/// `nros knob list` prints and the configuration reference lists.
pub fn public_knobs() -> impl Iterator<Item = &'static KnobRow> {
    KNOBS.iter().filter(|r| r.class == KnobClass::Public)
}

impl KnobRow {
    /// `(group, name)` of [`Self::image_key`]: everything before the last `.`,
    /// and the last segment (`("zenoh", "tx_batch")`).
    #[must_use]
    pub fn image_group_name(&self) -> (&'static str, &'static str) {
        self.image_key
            .rsplit_once('.')
            .unwrap_or(("", self.image_key))
    }

    /// The refusal an `[image.<image>] env` row keyed by this knob's env
    /// spelling earns (phase-484 W8), in the registry's words.
    #[must_use]
    pub fn image_env_refusal(&self, image: &str) -> String {
        let (group, name) = self.image_group_name();
        IMAGE_ENV_RETIRED_TEMPLATE
            .replace("{image}", image)
            .replace("{env}", self.env)
            .replace("{group}", group)
            .replace("{name}", name)
    }

    /// The integer a level NAME stands for on an `int` row that lists
    /// `names` (its index there, case-insensitive), or `None` when the row
    /// lists none or `text` is not one of them. Issue 2951: a name is
    /// mapped once, where the row is validated, so every road downstream
    /// (cargo env, Zephyr Kconfig, the CMake export) carries the number.
    #[must_use]
    pub fn name_index(&self, text: &str) -> Option<usize> {
        let text = text.trim();
        self.names.iter().position(|n| n.eq_ignore_ascii_case(text))
    }
}

/// Every env spelling of the knob `name` names, canonical first, then the
/// RETIRED ones. A name the registry does not hold is its own only spelling.
///
/// Only the canonical spelling is READ; the retired ones are listed so a
/// build script WATCHES them (`cargo:rerun-if-env-changed`) and refuses one
/// the moment it is set, instead of keeping a stale artifact (phase-484 W8).
#[must_use]
pub fn spellings(name: &str) -> Vec<&str> {
    match knob_row(name) {
        Some(r) => std::iter::once(r.env)
            .chain(r.legacy.iter().copied())
            .collect(),
        None => vec![name],
    }
}

/// Rung 1: the value set under the knob's CANONICAL spelling, after refusing
/// any retired spelling that is set (phase-484 W8).
fn env_spelled(name: &str, watch: bool) -> Option<(String, String)> {
    if knob_row(name).is_none()
        && let Some(row) = process_catalog_knob(name)
    {
        // phase-581 W3 (RFC-0140 D5) — an out-of-tree package's knob: the
        // compiled table cannot hold it, so its retired spellings come from
        // the catalog `nros configure` named.
        if watch {
            for s in std::iter::once(name).chain(row.retired_env.iter().map(String::as_str)) {
                println!("cargo:rerun-if-env-changed={s}");
            }
        }
        return read_catalog_spelled(name, &row, &|k| env::var(k).ok());
    }
    if watch {
        for s in spellings(name) {
            println!("cargo:rerun-if-env-changed={s}");
        }
    }
    read_spelled_from(name, &|k| env::var(k).ok())
}

/// The variable that names `<build>/nros/knobs/catalog.toml` to a build
/// (RFC-0140 D5, phase-581 W3): a `relative = true` cargo `[env]` row and a
/// cmake `-D`, written by `nros configure`. A PATH, so it is never watched by
/// value (issue 0491): the file it names is watched by content, and only when
/// the ladder found a row in it.
pub const KNOB_CATALOG_ENV: &str = "NROS_KNOB_CATALOG";

/// A knob of the merged catalog that the compiled table does not hold: an
/// out-of-tree package's (RFC-0140 D5). What the ladder needs of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogKnob {
    /// Its Kconfig symbol, with `CONFIG_`.
    pub kconfig: String,
    /// Its retired build-env spellings, refused when set.
    pub retired_env: Vec<String>,
}

/// The knob row whose build env spelling is `env_name`, read from a
/// `catalog.toml` body.
///
/// A dependency-free reader of the shape `nros_knob_catalog::Catalog::render_toml`
/// writes: `[[row]]` tables with `kind`, `name` and a one-line `spellings`
/// array, and `[[row.retired]]` tables with `spelling`. The writer's test
/// (`the_ladder_reads_the_catalog_this_writes`) holds the two together; this
/// crate cannot depend on a TOML parser (see the module docs).
#[must_use]
pub fn catalog_knob(text: &str, env_name: &str) -> Option<CatalogKnob> {
    #[derive(Default)]
    struct R {
        knob: bool,
        spellings: Vec<String>,
        retired: Vec<String>,
    }
    fn quoted(v: &str) -> Vec<String> {
        v.split('"')
            .skip(1)
            .step_by(2)
            .map(str::to_string)
            .collect()
    }
    let mut rows: Vec<R> = Vec::new();
    let mut in_retired = false;
    for line in text.lines().map(str::trim) {
        match line {
            "[[row]]" => {
                rows.push(R::default());
                in_retired = false;
                continue;
            }
            "[[row.retired]]" => {
                in_retired = true;
                continue;
            }
            _ if line.starts_with('[') => {
                in_retired = false;
                continue;
            }
            _ => {}
        }
        let Some(r) = rows.last_mut() else { continue };
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match (k.trim(), in_retired) {
            ("kind", false) => r.knob = quoted(v).first().map(String::as_str) == Some("knob"),
            ("spellings", false) => r.spellings = quoted(v),
            ("spelling", true) => r.retired.extend(quoted(v)),
            _ => {}
        }
    }
    let want = format!("env:{env_name}");
    let r = rows
        .into_iter()
        .find(|r| r.knob && r.spellings.contains(&want))?;
    Some(CatalogKnob {
        kconfig: r
            .spellings
            .iter()
            .find_map(|s| s.strip_prefix("kconfig:"))
            .map_or_else(|| format!("CONFIG_{env_name}"), str::to_string),
        retired_env: r
            .retired
            .iter()
            .filter_map(|s| s.strip_prefix("env:"))
            .map(str::to_string)
            .collect(),
    })
}

/// [`catalog_knob`] over the catalog `$NROS_KNOB_CATALOG` names, read once per
/// build script. Watches the file by content when it holds the row.
///
/// # Panics
///
/// When the variable names a file that cannot be read: `nros configure`
/// wrote it, so its absence is a broken build, not "no package knobs"
/// (issue 1134's rule for `$DOTCONFIG`).
fn process_catalog_knob(env_name: &str) -> Option<CatalogKnob> {
    static TEXT: std::sync::OnceLock<Option<(String, String)>> = std::sync::OnceLock::new();
    let (path, text) = TEXT
        .get_or_init(|| {
            let path = env::var(KNOB_CATALOG_ENV).ok().filter(|p| !p.is_empty())?;
            match fs::read_to_string(&path) {
                Ok(t) => Some((path, t)),
                Err(e) => panic!(
                    "nros-zephyr-build: {KNOB_CATALOG_ENV}={path} could not be read ({e}). \
                     `nros configure` writes it; re-run `nros configure` (or `nros build`)."
                ),
            }
        })
        .as_ref()?;
    let row = catalog_knob(text, env_name)?;
    println!("cargo:rerun-if-changed={path}");
    Some(row)
}

/// Rung 1 for a catalog knob: refuse a set retired spelling, then read the
/// canonical one.
fn read_catalog_spelled(
    name: &str,
    row: &CatalogKnob,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<(String, String)> {
    for s in &row.retired_env {
        if env(s).is_some_and(|v| !v.trim().is_empty()) {
            panic!(
                "nros-zephyr-build: {}",
                RETIRED_TEMPLATE
                    .replace("{legacy}", s)
                    .replace("{env}", name)
                    .replace("{scale}", "")
            );
        }
    }
    env(name)
        .filter(|v| !v.trim().is_empty())
        .map(|v| (name.to_string(), v))
}

/// phase-484 W8 — the refusal a RETIRED spelling earns, or `None` for a
/// canonical (or unregistered) name.
///
/// The words are the registry's (`RETIRED_TEMPLATE`, generated with the cmake
/// twin's from one string in `scripts/gen-knob-registry.py`), so a configure,
/// a build script and the CLI refuse the same name the same way.
///
/// For a RETIRED knob (a row with [`KnobRow::retired`]) every spelling is
/// refused, the canonical one included, with the row's reason.
#[must_use]
pub fn retired_spelling_refusal(spelled: &str) -> Option<String> {
    let row = knob_row(spelled)?;
    if let Some(reason) = row.retired {
        return Some(
            RETIRED_KNOB_TEMPLATE
                .replace("{spelling}", spelled)
                .replace("{reason}", reason),
        );
    }
    (row.env != spelled).then(|| {
        let entry = row
            .retired_spellings
            .iter()
            .find(|s| s.road == RetiredRoad::Env && s.spelling == spelled);
        RETIRED_TEMPLATE
            .replace("{legacy}", spelled)
            .replace("{env}", row.env)
            .replace("{scale}", &entry.map(scale_text).unwrap_or_default())
    })
}

/// RFC-0140 D4 -- what a unit change asks of the value, for a refusal: empty
/// for a pure rename, else ` (the value x 1024: <old> was in KiB)`.
#[must_use]
pub fn scale_text(entry: &RetiredSpelling) -> String {
    if entry.factor == 1 {
        return String::new();
    }
    match entry.from_unit {
        Some(unit) => format!(
            " (the value x {}: {} was in {unit})",
            entry.factor, entry.spelling
        ),
        None => format!(" (the value x {})", entry.factor),
    }
}

/// The row and entry that retired `spelling` on `road` (RFC-0140 D4), over the
/// compiled table: core's rows and the in-tree packages'. A `kconfig:`
/// spelling is matched with or without its `CONFIG_` prefix. An out-of-tree
/// package's retirements are the merged catalog's
/// (`nros_knob_catalog::Catalog::retired_spelling`).
#[must_use]
pub fn retired_knob_spelling(
    road: RetiredRoad,
    spelling: &str,
) -> Option<(&'static KnobRow, &'static RetiredSpelling)> {
    let want = |s: &str| {
        s == spelling
            || (road == RetiredRoad::Kconfig && s.strip_prefix("CONFIG_") == Some(spelling))
    };
    KNOBS.iter().find_map(|r| {
        r.retired_spellings
            .iter()
            .find(|e| e.road == road && want(e.spelling))
            .map(|e| (r, e))
    })
}

/// The refusal a RETIRED `toml:` spelling earns under `table`
/// (`image.<id>.knobs`, a board's or platform's `knobs`), or `None` when `key`
/// (`zenoh.wire.frag_max_size`, retired) is not one. Names the key to write instead
/// and, for a unit change, the factor (RFC-0140 D4, phase-581 W5).
///
/// phase-581 W7 -- also refused: the key of a POOL CARRIER ([`carried_knob`]),
/// which `nros` derives from the demand row it carries and nobody states
/// (`[image.<id>.knobs.zenoh] max_publishers` names
/// `[image.<id>.knobs.entity] max_publishers`). Its spelling is the pool's
/// live key, so it is no `toml:` retirement (RFC-0140 N7 keeps a live
/// spelling off the retired list); the refusal is the carrier's own.
#[must_use]
pub fn retired_toml_refusal(table: &str, key: &str) -> Option<String> {
    if let Some(refusal) = carrier_toml_refusal(table, key) {
        return Some(refusal);
    }
    let (og, on) = key.rsplit_once('.').unwrap_or(("", key));
    match toml_retirement(key)? {
        TomlRetirement::Manual { reason } => {
            Some(format!("`[{table}.{og}] {on}` is retired: {reason}"))
        }
        TomlRetirement::Renamed { row, entry } => {
            let (ng, nn) = row.image_group_name();
            Some(format!(
                "`[{table}.{og}] {on}` is retired: write `[{table}.{ng}] {nn}` instead{}",
                scale_text(entry)
            ))
        }
    }
}

/// What a RETIRED `toml:` knob spelling became (RFC-0140 D4), over the
/// compiled table. The ONE answer both the configure's refusal
/// ([`retired_toml_refusal`]) and `nros configure --migrate`'s rewrite read,
/// so the key a refusal names is the key the migration writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TomlRetirement {
    /// Renamed: the value, times `entry.factor`, goes under `row.image_key`.
    Renamed {
        row: &'static KnobRow,
        entry: &'static RetiredSpelling,
    },
    /// No key replaces it (a retired knob, or a manual retirement): `reason`
    /// says what to do instead, which only a person can do.
    Manual { reason: &'static str },
}

/// The retirement of `key` (`zephyr.heap_size`: a `<group>[.<sub>].<name>`
/// under a `[knobs]`-shaped table), or `None` when `key` is no retired
/// `toml:` spelling. A pool carrier's key is no retirement (RFC-0140 N7) and
/// answers `None`; [`retired_toml_refusal`] refuses it on its own.
#[must_use]
pub fn toml_retirement(key: &str) -> Option<TomlRetirement> {
    let (row, entry) = retired_knob_spelling(RetiredRoad::Toml, key)?;
    Some(match row.retired.or(entry.instead) {
        Some(reason) => TomlRetirement::Manual { reason },
        None => TomlRetirement::Renamed { row, entry },
    })
}

/// Every retired `toml:` spelling present in a `[knobs]`-shaped table (its
/// keys are `<group>[.<sub>].<name>`), and every pool carrier's key, as
/// [`retired_toml_refusal`]'s sentences. `has(path)` answers whether the
/// dotted path is set.
#[must_use]
pub fn retired_toml_refusals(table: &str, has: &dyn Fn(&str) -> bool) -> Vec<String> {
    let carriers = KNOBS
        .iter()
        .filter(|r| carried_knob(r).is_some() && has(r.image_key))
        .filter_map(|r| carrier_toml_refusal(table, r.image_key));
    KNOBS
        .iter()
        .flat_map(|r| r.retired_spellings.iter())
        .filter(|e| e.road == RetiredRoad::Toml && has(e.spelling))
        .filter_map(|e| retired_toml_refusal(table, e.spelling))
        .chain(carriers)
        .collect()
}

/// phase-581 W7 (RFC-0140 D3) -- the knob a POOL CARRIER is derived from: a
/// `class = "carrier"` row with no Kconfig symbol whose `carries` names
/// another row's id (the zenoh pools carry `entity.max_*`). `None` for every
/// other row, including a carrier of a fact no row holds.
#[must_use]
pub fn carried_knob(row: &KnobRow) -> Option<&'static KnobRow> {
    if row.class != KnobClass::Carrier || row.ty.is_some() {
        return None;
    }
    let id = row.carries?;
    KNOBS.iter().find(|r| r.id == id)
}

/// The refusal a pool carrier's key earns in a `[knobs]` table, or `None`
/// when `key` is no carrier's.
fn carrier_toml_refusal(table: &str, key: &str) -> Option<String> {
    let row = knob_by_image_key(key)?;
    let demand = carried_knob(row)?;
    let (og, on) = row.image_group_name();
    let (ng, nn) = demand.image_group_name();
    Some(format!(
        "`[{table}.{og}] {on}` is not a setting: nros derives it from \
         `[{table}.{ng}] {nn}` (the demand), so write that instead"
    ))
}

/// Every RETIRED knob that is set, as its refusal sentence, read through `env`.
///
/// A retired knob has no reader left to refuse it the way a renamed one is
/// refused (on the read of its canonical spelling), so a build script that owns
/// the subsystem asks this instead — once, whatever it goes on to read — and
/// stops on a non-empty answer. RFC-0110 D2: a knob that keeps its name and
/// loses its effect is a silent wrong answer.
#[must_use]
pub fn retired_knobs_set(env: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    KNOBS
        .iter()
        .filter(|r| r.retired.is_some())
        .flat_map(|r| std::iter::once(r.env).chain(r.legacy.iter().copied()))
        .filter(|s| env(s).is_some_and(|v| !v.trim().is_empty()))
        .filter_map(retired_spelling_refusal)
        .collect()
}

/// [`retired_knobs_set`] against the process environment, for a build script:
/// watches every retired spelling (`cargo:rerun-if-env-changed`) and panics
/// naming each one that is set.
///
/// # Panics
///
/// When any retired knob is set.
pub fn refuse_retired_knobs() {
    for r in KNOBS.iter().filter(|r| r.retired.is_some()) {
        for s in std::iter::once(r.env).chain(r.legacy.iter().copied()) {
            println!("cargo:rerun-if-env-changed={s}");
        }
    }
    let set = retired_knobs_set(&|k| env::var(k).ok());
    assert!(set.is_empty(), "nros-zephyr-build: {}", set.join("\n  "));
}

/// RFC-0140 D4 (phase-581 W6) -- the refusal a statement's RETIRED build
/// variable earns (`NROS_DOMAIN_ID`, refused naming `[system] domain_id`), or
/// `None` when `name` is no statement's retired `env:` spelling.
#[must_use]
pub fn retired_statement_env_refusal(name: &str) -> Option<String> {
    STATEMENTS.iter().find_map(|st| {
        st.retired_spellings
            .iter()
            .find(|e| e.road == RetiredRoad::Env && e.spelling == name)
            .map(|e| match e.instead {
                Some(what) => format!("{name} is retired at build time: {what}"),
                None => format!(
                    "{name} is retired at build time: state `{}` in system.toml",
                    st.key
                ),
            })
    })
}

/// Every statement's retired build variable that is set, as its refusal,
/// read through `env`. An empty value counts as unset, as for a knob.
#[must_use]
pub fn retired_statement_env_set(env: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    STATEMENTS
        .iter()
        .flat_map(|st| st.retired_spellings.iter())
        .filter(|e| e.road == RetiredRoad::Env)
        .filter(|e| env(e.spelling).is_some_and(|v| !v.trim().is_empty()))
        .filter_map(|e| retired_statement_env_refusal(e.spelling))
        .collect()
}

/// The run-time names a build used to read as well (RFC-0140 D4, Appendix
/// A.4): each is the `[[env]]` override of the statement named beside it,
/// whose build carrier is now `NROS_ENTRY_<KEY>`. A build that finds one in
/// its shell is not refused (a developer exports it to RUN a hosted image);
/// it prints [`run_time_name_note`] instead.
pub const RUN_TIME_ONLY_NAMES: &[(&str, &str)] =
    &[("NROS_LOCATOR", "locator"), ("NROS_NODE_NAME", "node_name")];

/// The note a build prints for a [`RUN_TIME_ONLY_NAMES`] entry set in its
/// shell, or `None` when `name` is not one.
#[must_use]
pub fn run_time_name_note(name: &str, value: &str) -> Option<String> {
    let (_, key) = RUN_TIME_ONLY_NAMES.iter().find(|(n, _)| *n == name)?;
    let carrier = STATEMENTS
        .iter()
        .find(|s| s.key == *key)
        .and_then(|s| s.carrier)
        .unwrap_or("its NROS_ENTRY_ carrier");
    Some(format!(
        "{name}={value} is set in this build's shell. The build does not read it: it is \
         read when a hosted image RUNS. To bake a value, state `{key}` in system.toml \
         (carried to the build as {carrier})."
    ))
}

/// For a build script: refuse every statement's retired build variable that is
/// set ([`retired_statement_env_set`]), and print a `cargo:warning` note for
/// each [`RUN_TIME_ONLY_NAMES`] entry that is. Watches every name it asks
/// about, so setting one re-runs the script.
///
/// # Panics
///
/// When a statement's retired build variable is set.
pub fn refuse_retired_statement_env() {
    let watched = STATEMENTS
        .iter()
        .flat_map(|st| st.retired_spellings.iter())
        .filter(|e| e.road == RetiredRoad::Env)
        .map(|e| e.spelling)
        .chain(RUN_TIME_ONLY_NAMES.iter().map(|(n, _)| *n));
    for name in watched {
        println!("cargo:rerun-if-env-changed={name}");
    }
    for (name, _) in RUN_TIME_ONLY_NAMES {
        if let Some(v) = env::var(name).ok().filter(|v| !v.trim().is_empty())
            && let Some(note) = run_time_name_note(name, &v)
        {
            println!("cargo:warning=note: {note}");
        }
    }
    let set = retired_statement_env_set(&|k| env::var(k).ok());
    assert!(set.is_empty(), "nros-zephyr-build: {}", set.join("\n  "));
}

/// [`read_spelled_from`]'s value alone, for a reader that injects its env
/// accessor (the ladder does, so its tests need no process environment).
#[must_use]
pub fn read_spelled(name: &str, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    read_spelled_from(name, env).map(|(_, v)| v)
}

/// Rung 1 through an injected accessor: `(spelling, value)` when the knob's
/// canonical spelling is set. An empty value counts as unset.
///
/// # Panics
///
/// When a RETIRED spelling of the knob is set (non-empty), whatever the
/// canonical one holds: [`retired_spelling_refusal`]'s sentence, naming the
/// replacement. Release 0.5.0-nros2 read it with a deprecation; reading it
/// now would keep a second name for one knob alive indefinitely.
#[must_use]
pub fn read_spelled_from(
    name: &str,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<(String, String)> {
    let all = spellings(name);
    // A renamed knob refuses its old spellings; a RETIRED one refuses them all.
    let first_refused = usize::from(knob_row(name).is_none_or(|r| r.retired.is_none()));
    for s in &all[first_refused..] {
        if env(s).is_some_and(|v| !v.trim().is_empty()) {
            let refusal = retired_spelling_refusal(s).expect("a non-canonical spelling");
            panic!("nros-zephyr-build: {refusal}");
        }
    }
    let canonical = all[0];
    env(canonical)
        .filter(|v| !v.trim().is_empty())
        .map(|v| (canonical.to_string(), v))
}

/// The Kconfig symbol a knob resolves from: its registry row's, for any of its
/// spellings, else `CONFIG_<env name>`.
///
/// A symbol that does not exist simply never appears in a `.config`, so a
/// lookup for a knob with no Kconfig side is a miss and not an error.
#[must_use]
pub fn kconfig_key_for(env_name: &str) -> String {
    match knob_row(env_name) {
        Some(row) => row.kconfig.to_string(),
        // phase-581 W3 — an out-of-tree package's knob: its row in the catalog.
        None => process_catalog_knob(env_name)
            .map_or_else(|| format!("CONFIG_{env_name}"), |r| r.kconfig),
    }
}

/// ONE build-time knob, resolved once — the tree's only knob ladder.
///
/// phase-468 W4. Eight build scripts across eight crates used to re-assemble
/// this by hand out of ~~`knob_usize`~~ / ~~`dotconfig_usize`~~ / a bare `env::var`,
/// and they disagreed in ways nothing reported: which Kconfig key a knob got,
/// whether a platform/board rung was consulted at all, and whether an
/// unreadable `$DOTCONFIG` stopped the build (issue 1134) or silently did not.
/// Here the SOURCES are inputs — the env name, the pairing table, an optional
/// rung — rather than three call paths a reader chooses between.
///
/// # The ladder (RFC-0049), highest rung first
///
/// 1. the environment variable — a person, right now;
/// 2. `<kconfig key>` in the `.config` named by `$DOTCONFIG` — a person, in
///    the tree;
/// 3. the platform/board rung, when the caller [`Knob::rung`]s one in;
/// 4. the crate's own builtin, which only [`Knob::resolve`] supplies.
///
/// A name the compiled table lacks (an out-of-tree package's knob, RFC-0140
/// D5) is looked up in the catalog [`KNOB_CATALOG_ENV`] names, for its Kconfig
/// symbol and its retired spellings; the rungs are the same.
///
/// Rung 3 is an INPUT and never a source this crate reads. The rungs live in
/// `nros-platform-config`, which depends on `serde`; this crate is
/// deliberately dependency-free (see the module docs), and a caller that has
/// no rung writes none — so a call site says how far the ladder reaches for
/// that knob rather than passing a `None` that claims otherwise.
///
/// # Why rung 2 exists at all (issue 0460)
///
/// `zephyr/cmake/nros_cargo_build.cmake` exports every resolved knob with
/// `set(ENV{...})`, which only touches the CONFIGURE-time cmake process. The C
/// lane survives that because `nros_cargo_build()` re-bakes the vars into its
/// build command (`cmake -E env …`). The RUST lane's command is built by
/// zephyr-lang-rust's `rust_cargo_application`, which passes its own fixed
/// variable list and inherits nothing — so **every Zephyr Rust image compiled
/// its crates' DEFAULTS whatever Kconfig said**. Measured on an image whose
/// `.config` said `CONFIG_NROS_EXECUTOR_MAX_CBS=16`: zero occurrences in
/// `build.ninja`, and the crate compiled 4. `DOTCONFIG` *is* in that command's
/// environment, so the value is read from the file rather than by teaching the
/// vendored module a new variable.
pub struct Knob<'a> {
    env_name: &'a str,
    rung: Option<usize>,
    strict_env: bool,
    demand_floor: Option<usize>,
}

/// THE resolution function: a knob named by its ENV front-end.
///
/// The Kconfig key follows from [`kconfig_key_for`] — no caller names one —
/// and the remaining sources are added with [`Knob::rung`] / [`Knob::strict_env`]
/// before [`Knob::resolve`] or [`Knob::stated`] reads them.
///
/// A free function rather than `Knob::new`, and not only for reading: the knob
/// census (`scripts/check/config-knob-census.py`) classifies a call by its
/// LAST path segment, so a `::new` constructor would make `new` a read idiom
/// and every `X::new("NROS_…")` in the tree count as a knob read. `knob` is
/// already that census's word for this.
#[must_use]
pub fn knob(env_name: &str) -> Knob<'_> {
    Knob {
        env_name,
        rung: None,
        strict_env: false,
        demand_floor: None,
    }
}

/// A RECEIVE-need knob (issue 2853's `stated_receive` inputs), read the ONE
/// way every caller of that computation must read it.
///
/// phase-581 W7 (RFC-0140 D3) -- the large-class pool
/// (`NROS_ZENOH_MAX_LARGE_SUBSCRIBERS`) is a CARRIER of the entity demand
/// (`entity.max_large_subscribers`), so it reads the stated demand below its
/// forwarded value; zero is an answer for that pool (issue 1033), so the floor
/// is 0. Every other knob is read as itself. The refusal in `nros-rmw-zenoh`
/// and the hosted derivation in `nros-zpico-build` share the computation, so
/// they share this reader too: a closure spelled twice would let an image that
/// states only the demand get two different receive needs.
#[must_use]
pub fn receive_knob(env_name: &str) -> Knob<'_> {
    let k = knob(env_name);
    if env_name == "NROS_ZENOH_MAX_LARGE_SUBSCRIBERS" {
        k.from_demand(0)
    } else {
        k
    }
}

impl<'a> Knob<'a> {
    /// Splice the platform/board rung in below `$DOTCONFIG` and above the
    /// builtin (RFC-0049). Write this only where a rung really exists.
    #[must_use]
    pub fn rung(mut self, rung: Option<usize>) -> Self {
        self.rung = rung;
        self
    }

    /// An environment value that is not a number is a BUILD ERROR rather than
    /// "nothing stated".
    ///
    /// The two policies are both deliberate and this is the input that picks
    /// between them. `nros-rmw-xrce-cffi` refuses, on the reasoning that
    /// someone typed the value in this shell and falling through to a default
    /// answers a question they did not ask. Every other reader treats it as
    /// absent, which is what ~~`knob_usize`~~ did and what the RANGE checks beside
    /// those call sites are written against. Unifying them would change a
    /// value, and this box is about who reads.
    #[must_use]
    pub fn strict_env(mut self) -> Self {
        self.strict_env = true;
        self
    }

    /// phase-581 W7 (RFC-0140 D3) -- this knob is a pool CARRIER of a demand
    /// row (`class = "carrier"`, `carries = "<demand id>"`: the zenoh pools
    /// carry `entity.max_*`), so a STATED demand answers when nothing set the
    /// pool itself, raised to `floor`.
    ///
    /// The rungs, highest first: the pool's own environment (what a producer
    /// derived and forwarded -- cmake's resolved pool on the Zephyr C lane,
    /// the CLI's carried row on the cargo road); the demand as stated, by its
    /// environment or its `.config` symbol (the Zephyr Rust lane, which
    /// inherits no environment); then the rest of the ladder. `floor` is the
    /// POOL's minimum (1 for a fixed C array, where zero is a `#error`, issue
    /// 1015; 0 where zero is an answer, issue 1033) and is applied here, at
    /// the consumer, never in the shared derivation.
    ///
    /// # Panics
    ///
    /// When the row carries no knob: a call site that names a carrier wrongly
    /// is a bug in this tree, not a configuration.
    #[must_use]
    pub fn from_demand(mut self, floor: usize) -> Self {
        self.demand_floor = Some(floor);
        self
    }

    /// The demand env spelling a pool carrier reads ([`Self::from_demand`]).
    fn demand_env(&self) -> String {
        let row = knob_row(self.env_name)
            .unwrap_or_else(|| panic!("nros-zephyr-build: {} is no registry row", self.env_name));
        let id = row
            .carries
            .filter(|c| knob_row(&format!("NROS_{c}")).is_some())
            .unwrap_or_else(|| panic!("nros-zephyr-build: {} carries no knob row", self.env_name));
        format!("NROS_{id}")
    }

    /// The Kconfig symbol this knob resolves from.
    #[must_use]
    pub fn kconfig_key(&self) -> String {
        kconfig_key_for(self.env_name)
    }

    /// Rungs 1–2 of a CHOICE knob (`enum` / `enum_list`), as its one text
    /// spelling (members comma-joined), or `None` when nothing is stated.
    ///
    /// The value is CHECKED: one that is not a member (or, for a list, is
    /// empty or repeats one) stops the build naming the knob's `system.toml`
    /// key and the members it takes, whichever rung it came from. An env value
    /// is taken verbatim; a `.config` value is read as the Kconfig string it
    /// is. Panics on a knob that is no choice row, which is a caller's bug.
    #[must_use]
    pub fn stated_choice(&self) -> Option<String> {
        let row = knob_row(self.env_name)
            .filter(|r| matches!(r.values, KnobValues::Enum | KnobValues::EnumList))
            .unwrap_or_else(|| panic!("nros-zephyr-build: {} is not a choice knob", self.env_name));
        let (spelling, value) = match env_spelled(self.env_name, true) {
            Some((name, v)) => (name, v),
            None => {
                let key = self.kconfig_key();
                (key.clone(), dotconfig_str(&key)?)
            }
        };
        if let Some(why) = choice_refusal(row, &spelling, &value) {
            panic!("nros-zephyr-build: {why}");
        }
        Some(value.trim().to_string())
    }

    /// Rung 1 alone: whether the ENVIRONMENT stated this knob, and its text.
    ///
    /// For a reader whose behaviour depends on WHO stated a value, not just
    /// on the value -- the Zephyr heap, where a size in the environment (or
    /// an image's `env`, which the cargo road delivers there) is a fixed
    /// arena and a Kconfig default is not. Watches every spelling, like the
    /// full ladder does.
    #[must_use]
    pub fn stated_env(&self) -> Option<String> {
        env_spelled(self.env_name, true).map(|(_, v)| v)
    }

    /// Rungs 1–3: what a person, a `.config` or a descriptor STATED, or `None`.
    ///
    /// For a knob whose builtin is not a number this script can name — a const
    /// only the TARGET compiler evaluates, or one where `0` is a documented
    /// opt-out that must stay distinguishable from absence.
    #[must_use]
    pub fn stated(&self) -> Option<usize> {
        if let Some((name, raw)) = env_spelled(self.env_name, true) {
            match raw.trim().parse::<usize>() {
                Ok(v) => return Some(v),
                Err(_) if self.strict_env => {
                    panic!("nros-zephyr-build: {name}='{raw}' is not a number")
                }
                Err(_) => {}
            }
        }
        if let Some(floor) = self.demand_floor
            && let Some(d) = knob(&self.demand_env()).stated()
        {
            return Some(d.max(floor));
        }
        self.kconfig_rung().or(self.rung)
    }

    /// Rung 2 alone: the `.config` named by `$DOTCONFIG`.
    fn kconfig_rung(&self) -> Option<usize> {
        let key = self.kconfig_key();
        match dotconfig(&key) {
            KnobSource::Value(v) => Some(v),
            // The key is genuinely absent from a `.config` we READ: a Kconfig
            // int left at its default is not written to the file, so this is
            // the normal case and the next rung down is the right answer.
            KnobSource::AbsentFromConfig => None,
            // Issue 1134 — `DOTCONFIG` names a file we cannot read. This used
            // to be `.unwrap_or(default)` in ~~`knob_usize`~~ and a plain `None` in
            // ~~`dotconfig_usize`~~, indistinguishable from the arm above, and that
            // conflation is the bug: every knob silently takes its crate
            // default and the image is built to sizes its configuration never
            // asked for. A 64 KiB platform heap under a 448 KiB executor arena
            // reads as a runtime fault, not a build one, which is why it cost a
            // downstream consumer a workaround instead of a bug report.
            //
            // phase-468 W4 — the refusal now reaches EVERY reader. Three of
            // them (`nros-node`, `nros-params`, `nros-rmw-xrce-cffi`) went
            // through ~~`dotconfig_usize`~~, whose doc comment said in as many
            // words that its callers could not tell the two apart.
            KnobSource::ConfigUnreadable(path, why) => panic!(
                // issue 1134.
                "nros-zephyr-build: DOTCONFIG={path} could not be read ({why}), so \
                 `{key}` cannot be resolved.\n  \
                 Refusing to fall back to a default: a Zephyr image built from \
                 crate defaults compiles, links, and then behaves as though its \
                 Kconfig said nothing.\n  \
                 This usually means a RECONFIGURE ran without the environment the \
                 original configure had — `west build -t run` re-enters the build \
                 graph, and the run inherits whatever the shell provides."
            ),
        }
    }

    /// The whole ladder: [`Self::stated`], else the crate's builtin.
    #[must_use]
    pub fn resolve(&self, default: usize) -> usize {
        self.stated().unwrap_or(default)
    }

    // GitHub #7365 -- the one reader for a switch knob in a build script, so
    // no build script carries its own rule for which spellings mean on.
    /// The knob read as a switch, by [`knob_switch`]'s one spelling table:
    /// the environment first (any spelling the table takes; an empty value
    /// is unset), then `$DOTCONFIG` and the ladder's rungs (`y` or a number,
    /// on unless 0). `None` when nothing states it.
    ///
    /// # Panics
    ///
    /// On a value the table does not take: a switch nobody can read is
    /// refused, never guessed.
    #[must_use]
    pub fn stated_switch(&self) -> Option<bool> {
        if let Some((name, raw)) = env_spelled(self.env_name, true)
            && !raw.trim().is_empty()
        {
            match knob_switch(&raw) {
                Some(on) => return Some(on),
                None => panic!(
                    "nros-zephyr-build: {name}='{raw}' is not a switch; write 0 or 1, \
                     false or true, off or on, n or y"
                ),
            }
        }
        self.kconfig_rung().or(self.rung).map(|v| v != 0)
    }

    /// Rungs 1–2 as a STRING, for a knob a later ladder consumes as text.
    ///
    /// The env arm takes the value VERBATIM, because this accessor doubles as
    /// the env front-end of `nros-platform-config`'s `resolve_tx` — which is
    /// handed `NROS_BOARD` and `NROS_BOARD_TOML` as well as the tx trio. The
    /// Kconfig arm is still read as a NUMBER and stringified: a bool option
    /// reads `y` in the `.config` and the parser on the other side expects
    /// `1`, so a raw read would hand it the wrong token. No knob that reaches
    /// here has a Kconfig STRING symbol.
    ///
    /// It deliberately emits NO `rerun-if-env-changed`. One of the names it is
    /// called with holds a PATH, and cargo compares an env value as text while
    /// one directory has three spellings here (issue 0491) — a path is watched
    /// by CONTENT at the call site that loads it. The 1134 refusal DOES reach
    /// here, through the shared rung-2 read: an unreadable `$DOTCONFIG` is a
    /// broken build whatever key was being asked for.
    #[must_use]
    pub fn stated_str(&self) -> Option<String> {
        if let Some((_, v)) = env_spelled(self.env_name, false) {
            return Some(v);
        }
        self.kconfig_rung().map(|v| v.to_string())
    }
}

/// Where a knob's value came from — or why it did not.
///
/// Issue 1134. These three outcomes were one `Option`, and two of them meant
/// opposite things: "the config says nothing, so use the default" is correct,
/// while "there is a config and we could not read it" is a build that must
/// stop. Collapsing them is what let a reconfigure silently rebuild an image
/// to crate defaults.
///
/// PRIVATE since phase-468 W4. It is rung 2 of [`Knob`]'s ladder and nothing
/// else; the moment it is reachable on its own, a reader can assemble a second
/// ladder out of it, which is the shape this wave removed from eight crates.
#[derive(Debug)]
enum KnobSource {
    /// Read from the `.config`.
    Value(usize),
    /// No `DOTCONFIG` (not a Zephyr build at all), or the key is absent from a
    /// `.config` that WAS read.
    AbsentFromConfig,
    /// `DOTCONFIG` names a file, and reading it failed.
    ConfigUnreadable(String, String),
}

/// Read `<kconfig_key>` out of the `.config` named by `$DOTCONFIG`, keeping WHY
/// it produced no value.
fn dotconfig(kconfig_key: &str) -> KnobSource {
    println!("cargo:rerun-if-env-changed=DOTCONFIG");
    let Ok(path) = env::var("DOTCONFIG") else {
        // Not a Zephyr build. Deliberately not an error: these same build
        // scripts compile for the host and for every other platform.
        return KnobSource::AbsentFromConfig;
    };
    println!("cargo:rerun-if-changed={path}");
    match fs::read_to_string(&path) {
        Ok(body) => match kconfig_usize(&body, kconfig_key) {
            Some(v) => KnobSource::Value(v),
            None => KnobSource::AbsentFromConfig,
        },
        Err(e) => KnobSource::ConfigUnreadable(path, e.to_string()),
    }
}

/// Rung 2 as a STRING: `<kconfig_key>`'s value in the `.config` named by
/// `$DOTCONFIG`, unquoted, or `None` when there is no `.config` or the key is
/// absent or empty. An unreadable `.config` is the same refusal as
/// [`dotconfig`]'s (issue 1134).
fn dotconfig_str(kconfig_key: &str) -> Option<String> {
    println!("cargo:rerun-if-env-changed=DOTCONFIG");
    let path = env::var("DOTCONFIG").ok()?;
    println!("cargo:rerun-if-changed={path}");
    match fs::read_to_string(&path) {
        Ok(body) => kconfig_str(&body, kconfig_key),
        Err(e) => panic!(
            "nros-zephyr-build: DOTCONFIG={path} could not be read ({e}), so \
             `{kconfig_key}` cannot be resolved."
        ),
    }
}

/// Whether the `.config` named by `$DOTCONFIG` sets the bool option
/// `kconfig_key` (`CONFIG_<SYM>`) to `y`. `false` outside a Zephyr build and
/// for an unset bool (Kconfig writes `# CONFIG_X is not set`, never `=n`).
/// An unreadable `.config` is the issue-1134 refusal.
///
/// For a Kconfig bool that is not a registry knob (phase-593 W1:
/// `CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM`), which [`knob`] cannot read.
#[must_use]
// GitHub #6820 -- the one spelling table for a stated switch, so a build
// script that reads a knob and the analysis that reads the same knob
// (`nros-cli-core`'s `knob_value`) agree on every spelling.
/// A knob's stated value read as a switch: `0`, `false`, `off`, `n` (either
/// case) are off; `1`, `true`, `on`, `y` (either case) are on; any other
/// number is on unless it is 0. `None` for anything else, including an empty
/// value.
pub fn knob_switch(stated: &str) -> Option<bool> {
    match stated.trim() {
        "0" | "false" | "FALSE" | "off" | "OFF" | "n" | "N" => Some(false),
        "1" | "true" | "TRUE" | "on" | "ON" | "y" | "Y" => Some(true),
        v => v.parse::<f64>().ok().map(|n| n != 0.0),
    }
}

pub fn kconfig_enabled(kconfig_key: &str) -> bool {
    dotconfig_str(kconfig_key).is_some_and(|v| v == "y")
}

// GitHub #7641 -- the boot record stated `local_queryable = 0` on the cargo
// road while zenoh-pico was compiled with the flag on: the header writer
// hardcoded 1 and the boot record read the environment with a default of 0.
// Both now ask this one function, so they cannot disagree.
/// `Z_FEATURE_LOCAL_QUERYABLE` as this build compiles it, from
/// `NROS_RMW_LOCAL_QUERYABLE` in the environment: `0` off, `1` on.
///
/// Unset, empty or `-1` (derive) is ON. On the Zephyr road the configure
/// resolves the knob (deriving it from the entity inventory) and always
/// forwards `0` or `1`, so this arm is the other roads, where zenoh-pico's
/// generated config has compiled same-session queries in since the
/// single-session entry put every node of a launch on one session.
///
/// # Panics
///
/// On any other value: a feature flag nobody can read is refused.
#[must_use]
pub fn rmw_local_queryable() -> bool {
    local_queryable_from(knob("NROS_RMW_LOCAL_QUERYABLE").stated_env().as_deref())
}

/// Pure core of [`rmw_local_queryable`].
fn local_queryable_from(stated: Option<&str>) -> bool {
    match stated.map(str::trim) {
        None | Some("" | "-1" | "1") => true,
        Some("0") => false,
        Some(other) => panic!(
            "nros-zephyr-build: NROS_RMW_LOCAL_QUERYABLE={other}: takes 0, 1 or -1 \
             (derive), the switch for Z_FEATURE_LOCAL_QUERYABLE"
        ),
    }
}

/// Pure core of [`dotconfig`]: `.config` body → the key's integer value.
///
/// A bool option reads `y` (an unset bool is absent from the file, never `n`),
/// and the cmake side resolves those to `1`/`0` for the same knob — the C shim
/// takes `-DZPICO_TX_BATCH=1`. Map it the same way here so a tri-state knob
/// does not silently fall through to the crate default on the Rust lane.
fn kconfig_usize(body: &str, key: &str) -> Option<usize> {
    match kconfig_raw(body, key)?.as_str() {
        "y" => Some(1),
        "n" => Some(0),
        v => v.parse().ok(),
    }
}

/// `CONFIG_X="value"` → `Some("value")`; unset/empty → `None`.
fn kconfig_str(body: &str, key: &str) -> Option<String> {
    let raw = kconfig_raw(body, key)?;
    let val = raw.trim_matches('"');
    (!val.is_empty()).then(|| val.to_string())
}

/// `CONFIG_X=rhs` → `Some(rhs)` (verbatim, trimmed); unset/empty → `None`.
fn kconfig_raw(body: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    body.lines()
        .find_map(|l| l.strip_prefix(&prefix))
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    // GitHub #7641 -- what zenoh-pico's header writer and the boot record
    // both read: unstated or derive is on, a stated value wins.
    #[test]
    fn local_queryable_is_on_unless_stated_off() {
        for on in [None, Some(""), Some("-1"), Some("1"), Some(" 1 ")] {
            assert!(super::local_queryable_from(on), "{on:?}");
        }
        assert!(!super::local_queryable_from(Some("0")));
        assert!(std::panic::catch_unwind(|| super::local_queryable_from(Some("2"))).is_err());
    }

    // GitHub #6820.
    #[test]
    fn a_switch_reads_every_spelling_the_same_way() {
        for off in ["0", "false", "FALSE", "off", "OFF", "n", "N", " 0 ", "0.0"] {
            assert_eq!(knob_switch(off), Some(false), "{off:?}");
        }
        for on in ["1", "true", "TRUE", "on", "ON", "y", "Y", "2"] {
            assert_eq!(knob_switch(on), Some(true), "{on:?}");
        }
        for neither in ["", "yes-please", "maybe"] {
            assert_eq!(knob_switch(neither), None, "{neither:?}");
        }
    }

    // GitHub #7365 -- a build script's switch reads every spelling the table
    // takes from the environment, and refuses one it does not. Only the
    // environment rung: the `$DOTCONFIG` rung is another test's variable.
    #[test]
    fn a_stated_switch_reads_the_environment_by_the_one_table() {
        for (i, (v, want)) in [
            ("false", false),
            ("off", false),
            ("N", false),
            ("0", false),
            ("true", true),
            ("ON", true),
            ("y", true),
            ("1", true),
        ]
        .into_iter()
        .enumerate()
        {
            let name = format!("NROS_TEST_7365_SWITCH_{i}");
            // SAFETY: a variable no other test reads or writes.
            unsafe { env::set_var(&name, v) };
            assert_eq!(knob(&name).stated_switch(), Some(want), "{v:?}");
            // SAFETY: as above.
            unsafe { env::remove_var(&name) };
        }
        let name = "NROS_TEST_7365_SWITCH_BAD";
        // SAFETY: as above.
        unsafe { env::set_var(name, "maybe") };
        let refused = std::panic::catch_unwind(|| knob(name).stated_switch());
        // SAFETY: as above.
        unsafe { env::remove_var(name) };
        assert!(refused.is_err(), "a value that is not a switch is refused");
    }

    /// phase-581 W3 — the catalog fallthrough: a package knob's Kconfig symbol
    /// and retired spellings come from `catalog.toml`, and a set retired
    /// spelling is refused naming the canonical one.
    #[test]
    fn a_catalog_knob_reads_its_row_and_refuses_its_retired_spelling() {
        let text = "[[row]]\nkind = \"knob\"\nname = \"acme.pool_slots\"\n\
                    origin = \"acme_rmw\"\n\
                    spellings = [\"toml:acme.pool_slots\", \"env:NROS_ACME_POOL_SLOTS\", \
                    \"kconfig:CONFIG_NROS_ACME_POOL_SLOTS\"]\n\n\
                    [[row.retired]]\nspelling = \"env:ACME_SLOTS\"\nfactor = 1\n\n\
                    [[row]]\nkind = \"env\"\nname = \"ACME_SLOTS_RUN\"\n\
                    spellings = [\"run:ACME_SLOTS_RUN\"]\n";
        let row = super::catalog_knob(text, "NROS_ACME_POOL_SLOTS").unwrap();
        assert_eq!(row.kconfig, "CONFIG_NROS_ACME_POOL_SLOTS");
        assert_eq!(row.retired_env, vec!["ACME_SLOTS".to_string()]);
        assert!(super::catalog_knob(text, "ACME_SLOTS_RUN").is_none());
        let env = |k: &str| (k == "NROS_ACME_POOL_SLOTS").then(|| "4".to_string());
        assert_eq!(
            super::read_catalog_spelled("NROS_ACME_POOL_SLOTS", &row, &env),
            Some(("NROS_ACME_POOL_SLOTS".into(), "4".into()))
        );
        let old = |k: &str| (k == "ACME_SLOTS").then(|| "4".to_string());
        let why = std::panic::catch_unwind(|| {
            super::read_catalog_spelled("NROS_ACME_POOL_SLOTS", &row, &old)
        })
        .unwrap_err();
        let why = why.downcast_ref::<String>().unwrap();
        assert!(
            why.contains("ACME_SLOTS is a retired spelling of NROS_ACME_POOL_SLOTS"),
            "{why}"
        );
    }

    /// phase-569 W2 — the catalog as the compiled table carries it. Every
    /// public knob has its one spelling and nothing else does; every Kconfig
    /// default list ends unconditional; a conditional default stays a list
    /// (ZENOH_GRAPH_DISCOVERY, ZEPHYR_HEAP_SIZE), never one value.
    #[test]
    fn catalog_rows_carry_derived_fields() {
        for r in KNOBS {
            assert_eq!(
                r.surface.is_some(),
                r.class == KnobClass::Public,
                "{}",
                r.id
            );
            assert_eq!(
                r.retired.is_some(),
                r.class == KnobClass::Retired,
                "{}",
                r.id
            );
            assert_eq!(
                r.carries.is_some(),
                r.class == KnobClass::Carrier,
                "{}",
                r.id
            );
            match r.default {
                KnobDefault::Kconfig(d) => {
                    assert!(r.ty.is_some(), "{}", r.id);
                    assert!(d.last().is_some_and(|x| x.when.is_none()), "{}", r.id);
                }
                KnobDefault::Ladder => assert!(r.ty.is_none() && r.toml.is_some(), "{}", r.id),
                KnobDefault::Unstated => assert!(r.ty.is_none() && r.toml.is_none(), "{}", r.id),
            }
        }
        let gd = knob_row("NROS_ZENOH_GRAPH_DISCOVERY").unwrap();
        let KnobDefault::Kconfig(d) = gd.default else {
            panic!("graph discovery: {:?}", gd.default)
        };
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].value, "n");
        assert!(
            d[0].when
                .is_some_and(|w| w.contains("!NROS_ZENOH_RAWETH_TRANSPORT"))
        );
        let hs = knob_row("NROS_MEMORY_HEAP_BYTES").unwrap();
        let KnobDefault::Kconfig(d) = hs.default else {
            panic!("heap: {:?}", hs.default)
        };
        // The lifecycle and parameter-services arms are the -1 derive
        // sentinel: the configure derives them from the image's node and
        // state-machine counts (`nros_heap_floor.cmake`).
        assert_eq!(
            d.iter().map(|x| (x.value, x.when)).collect::<Vec<_>>(),
            [
                ("1048576", Some("NROS_RMW_CYCLONEDDS")),
                ("-1", Some("NROS_CAPABILITY_LIFECYCLE")),
                ("-1", Some("NROS_CAPABILITY_PARAM_SERVICES")),
                ("114688", Some("NROS_PARAMS_STORE")),
                ("131072", Some("RUST")),
                ("65536", None),
            ]
        );
        let ms = knob_by_toml("net.max_sockets").unwrap();
        assert_eq!(ms.surface, Some("[image.<id>.knobs.net] max_sockets"));
        assert_eq!(ms.default, KnobDefault::Ladder);
        assert_eq!(ms.values, KnobValues::UInt);
    }

    /// phase-484 W8 — a project states a knob as `[image.<id>.knobs.<group>]
    /// <name>`: the board's `toml` key where the row has one, else the id split
    /// at its first `_`. Every row is found by its own key, and the deprecation
    /// an env row earns names exactly that spelling.
    #[test]
    fn every_knob_has_one_image_key_and_the_warning_names_it() {
        for r in KNOBS {
            assert_eq!(knob_by_image_key(r.image_key), Some(r), "{}", r.id);
            if let Some(t) = r.toml {
                assert_eq!(
                    r.image_key, t,
                    "{}: a project spells it as a board does",
                    r.id
                );
            }
        }
        let heap = knob_by_image_key("memory.heap_bytes").expect("mechanical key");
        assert_eq!(heap.env, "NROS_MEMORY_HEAP_BYTES");
        let batch = knob_by_image_key("zenoh.tx_batch").expect("the board's key");
        assert_eq!(batch.image_group_name(), ("zenoh", "tx_batch"));
        let w = heap.image_env_refusal("talker");
        assert!(
            w.contains("[image.talker] env NROS_MEMORY_HEAP_BYTES")
                && w.contains("[image.talker.knobs.memory] heap_bytes"),
            "{w}"
        );
        let level = knob_row("NROS_LOG_MAX_LEVEL").unwrap();
        assert_eq!((level.ty, level.range), (Some("int"), Some((0, 6))));
        assert!(level.names.contains(&"warn"));
    }

    /// Issue 1134 — the three outcomes must stay three.
    ///
    /// These exercise [`dotconfig`] through the real `DOTCONFIG` environment
    /// variable, which is process-global, so they live in ONE test rather than
    /// three: `cargo test` runs them on threads and a second test mutating the
    /// same variable would make both flaky. The repo has been bitten by exactly
    /// that shape before (`nros_tests::unique_ros_domain_id`).
    #[test]
    fn a_knob_distinguishes_absent_from_unreadable() {
        use std::io::Write;

        // SAFETY: `set_var`/`remove_var` are unsound only with concurrent
        // readers of the environment; this test owns the variable for its
        // duration and no other test in this crate touches it.
        let restore = env::var("DOTCONFIG").ok();

        // 1. No DOTCONFIG at all — not a Zephyr build. NOT an error: the same
        //    build scripts compile for the host.
        unsafe { env::remove_var("DOTCONFIG") };
        assert!(
            matches!(dotconfig("CONFIG_ANY"), KnobSource::AbsentFromConfig),
            "no DOTCONFIG must be AbsentFromConfig, not an error"
        );

        // 2. A readable .config that does not mention the key. Correct to take
        //    the crate default: Kconfig does not write an int left at default.
        let dir = std::env::temp_dir().join(format!("nros-1134-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join(".config");
        let mut f = std::fs::File::create(&cfg).unwrap();
        writeln!(f, "CONFIG_SOMETHING_ELSE=7").unwrap();
        drop(f);
        unsafe { env::set_var("DOTCONFIG", &cfg) };
        assert!(
            matches!(dotconfig("CONFIG_ABSENT_KEY"), KnobSource::AbsentFromConfig),
            "a key absent from a READ config must be AbsentFromConfig"
        );
        assert!(
            matches!(dotconfig("CONFIG_SOMETHING_ELSE"), KnobSource::Value(7)),
            "a key present in a read config must yield its value"
        );

        // 3. DOTCONFIG names a file that is not there. THIS is the one that
        //    used to be indistinguishable from case 2, and taking the crate
        //    default here is how an image gets built to sizes its Kconfig never
        //    asked for.
        unsafe { env::set_var("DOTCONFIG", dir.join("does-not-exist")) };
        let got = dotconfig("CONFIG_ANY");
        assert!(
            matches!(got, KnobSource::ConfigUnreadable(..)),
            "an unreadable DOTCONFIG must be ConfigUnreadable, got {got:?}"
        );

        // 4. phase-468 W4 — the LADDER, on the same owned `DOTCONFIG`. It
        //    shares this test for the reason above: `DOTCONFIG` is
        //    process-global, so a second test mutating it would make both
        //    flaky.
        //
        //    The probe values are all NON-DEFAULT on purpose. Issue 1490's
        //    lesson is that a baseline cannot show a delivery failure — unset,
        //    a Kconfig default and a crate default are the same number, so
        //    "delivered" and "fell back to the same number" are ONE
        //    observation.
        let laddered = dir.join(".config-ladder");
        let mut f = std::fs::File::create(&laddered).unwrap();
        // The registry's own symbol for a knob row.
        writeln!(f, "CONFIG_NROS_ZENOH_SUBSCRIBER_RING_DEPTH=7").unwrap();
        // phase-581 W7 -- a stated DEMAND of zero, and one left to derive.
        writeln!(f, "CONFIG_NROS_ENTITY_MAX_PUBLISHERS=0").unwrap();
        writeln!(f, "CONFIG_NROS_ENTITY_MAX_SUBSCRIBERS=-1").unwrap();
        writeln!(f, "CONFIG_NROS_ENTITY_MAX_LARGE_SUBSCRIBERS=0").unwrap();
        // The DERIVED shape: `CONFIG_` + the env name.
        writeln!(f, "CONFIG_NROS_EXECUTOR_MAX_CBS=11").unwrap();
        drop(f);
        // The knob names below are real ones — the census refuses a build
        // source that reads a name `KNOB_CLASS` does not classify, and a
        // made-up name in a test is still a read. So clear whatever the
        // ambient shell may have set for them before asserting on rungs 2-4.
        //
        // ONE `unsafe` block, not five: the census counts SITES, and a site is
        // a decision someone made (issue 1221). Every env mutation in this
        // test is the same decision — the test owns the process environment
        // for its duration, which is why it is one test and not several.
        unsafe {
            env::set_var("DOTCONFIG", &laddered);
            for k in [
                "NROS_ZENOH_SUBSCRIBER_RING_DEPTH",
                "ZPICO_SUBSCRIBER_RING_DEPTH", // retired spelling: cleared for the refusal case
                "NROS_EXECUTOR_MAX_CBS",
                "NROS_EXECUTOR_MAX_SC",
                "NROS_ZENOH_MAX_PUBLISHERS",
                "NROS_ZENOH_MAX_SUBSCRIBERS",
                "NROS_ZENOH_MAX_LARGE_SUBSCRIBERS",
                "NROS_ENTITY_MAX_PUBLISHERS",
                "NROS_ENTITY_MAX_SUBSCRIBERS",
                "NROS_ENTITY_MAX_LARGE_SUBSCRIBERS",
            ] {
                env::remove_var(k);
            }
        }

        assert_eq!(
            knob("NROS_ZENOH_SUBSCRIBER_RING_DEPTH").resolve(4),
            7,
            "a knob row must resolve through its own Kconfig symbol"
        );
        // phase-581 W7 -- a pool carrier reads the stated demand, floored at
        // the POOL (issue 1015: a demand of 0 publishers is a pool of 1); a
        // `-1` demand states nothing; a pool whose zero is an answer keeps it.
        assert_eq!(
            knob("NROS_ZENOH_MAX_PUBLISHERS").from_demand(1).resolve(8),
            1,
            "a stated demand of 0 must become a C-array pool of 1"
        );
        assert_eq!(
            knob("NROS_ZENOH_MAX_SUBSCRIBERS")
                .from_demand(1)
                .rung(Some(3))
                .resolve(8),
            3,
            "a `-1` demand states nothing, so the ladder reads on"
        );
        assert_eq!(
            knob("NROS_ZENOH_MAX_LARGE_SUBSCRIBERS")
                .from_demand(0)
                .resolve(2),
            0,
            "a pool whose zero is an answer must keep it"
        );
        // The pool's own environment (what a producer forwarded) outranks the
        // demand: `stated()` reads it first, ahead of `from_demand`'s rung.
        // Not asserted here, because setting it is one more `unsafe` env site
        // the census counts (issue 1221); `nros-zpico-build`'s Zephyr C lane
        // is where it is exercised, with cmake's resolved pool forwarded.
        assert_eq!(
            knob("NROS_EXECUTOR_MAX_CBS").resolve(4),
            11,
            "a knob with no row must resolve through the DERIVED key"
        );
        // The rung sits BELOW `$DOTCONFIG` and ABOVE the builtin (RFC-0049).
        assert_eq!(
            knob("NROS_EXECUTOR_MAX_CBS").rung(Some(5)).resolve(4),
            11,
            "Kconfig must outrank the platform/board rung"
        );
        assert_eq!(
            knob("NROS_EXECUTOR_MAX_SC").rung(Some(5)).resolve(4),
            5,
            "with nothing above it the rung must win over the builtin"
        );
        assert_eq!(
            knob("NROS_EXECUTOR_MAX_SC").resolve(4),
            4,
            "with no rung the builtin is the answer"
        );
        // Rung 1 keeps winning. Migrating a knob into the ladder must not take
        // an operator's override away.
        unsafe { env::set_var("NROS_ZENOH_SUBSCRIBER_RING_DEPTH", "13") };
        assert_eq!(
            knob("NROS_ZENOH_SUBSCRIBER_RING_DEPTH")
                .rung(Some(5))
                .resolve(4),
            13,
            "an explicit env value must outrank every other rung"
        );
        // phase-484 W8 — a RETIRED spelling set is a build error naming the
        // canonical one, whether or not the canonical one agrees, and whichever
        // spelling the caller asked for.
        unsafe { env::set_var("ZPICO_SUBSCRIBER_RING_DEPTH", "13") }; // retired spelling: the refusal case
        let agreeing =
            std::panic::catch_unwind(|| knob("NROS_ZENOH_SUBSCRIBER_RING_DEPTH").resolve(4));
        unsafe { env::remove_var("NROS_ZENOH_SUBSCRIBER_RING_DEPTH") };
        let alone =
            std::panic::catch_unwind(|| knob("NROS_ZENOH_SUBSCRIBER_RING_DEPTH").resolve(4));
        unsafe { env::remove_var("ZPICO_SUBSCRIBER_RING_DEPTH") }; // retired spelling: cleared
        assert!(
            agreeing.is_err(),
            "a retired spelling beside the canonical must refuse"
        );
        assert!(
            alone.is_err(),
            "a retired spelling alone must refuse, not be read"
        );
        assert_eq!(
            knob("NROS_ZENOH_SUBSCRIBER_RING_DEPTH").resolve(4),
            7,
            "with the retired spelling gone the ladder reads on"
        );
        // A non-numeric env value is ABSENT by default and a build error under
        // `strict_env` — the one policy difference between the readers, and an
        // INPUT rather than a second function.
        unsafe { env::set_var("NROS_ZENOH_SUBSCRIBER_RING_DEPTH", "not-a-number") };
        let junk_default = knob("NROS_ZENOH_SUBSCRIBER_RING_DEPTH").resolve(4);
        let junk_strict = std::panic::catch_unwind(|| {
            knob("NROS_ZENOH_SUBSCRIBER_RING_DEPTH")
                .strict_env()
                .resolve(4)
        });
        unsafe { env::remove_var("NROS_ZENOH_SUBSCRIBER_RING_DEPTH") };
        assert_eq!(
            junk_default, 7,
            "a junk env value falls through to Kconfig by default"
        );
        assert!(
            junk_strict.is_err(),
            "strict_env must refuse a junk env value rather than default"
        );
        // The string flavour reads the same two rungs, and maps a Kconfig bool
        // to the `1`/`0` the C shim's `-D` takes.
        assert_eq!(
            knob("NROS_ZENOH_SUBSCRIBER_RING_DEPTH")
                .stated_str()
                .as_deref(),
            Some("7")
        );

        match restore {
            Some(v) => unsafe { env::set_var("DOTCONFIG", v) },
            None => unsafe { env::remove_var("DOTCONFIG") },
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    /// A pairing row must state something the derivation does NOT.
    ///
    /// phase-468 W4. A row for `NROS_X` ↔ `CONFIG_NROS_X` is a no-op, and its
    /// absence is then indistinguishable from the issue-1490 defect the table
    /// exists to prevent — "this reader tabulates, so a knob with no row is
    /// read env-only". Nine of the twenty-five rows the two old per-crate
    /// tables carried were exactly that, and the two `NROS_PARAMS_SERVICE_INBOX_*`
    /// knobs 1490 measured as LIVE splits were among the names that shape
    /// affects.
    /// phase-484 W8 — a retired spelling is refused naming its replacement,
    /// in the registry's words; a canonical or unregistered name earns nothing.
    #[test]
    fn a_retired_spelling_names_its_replacement() {
        let n = retired_spelling_refusal("ZPICO_FRAG_MAX_SIZE").expect("a retired spelling");
        assert!(
            n.starts_with("ZPICO_FRAG_MAX_SIZE is a retired spelling of NROS_ZENOH_FRAG_MAX_BYTES"),
            "{n}"
        );
        assert!(n.contains("set NROS_ZENOH_FRAG_MAX_BYTES instead"), "{n}");
        assert!(!n.contains('{'), "every placeholder substituted: {n}");
        assert_eq!(retired_spelling_refusal("NROS_ZENOH_FRAG_MAX_BYTES"), None);
        assert_eq!(retired_spelling_refusal("NROS_NOT_A_KNOB"), None);
        // The injected-accessor reader refuses too, and only for a SET value.
        let set = |k: &str| (k == "ZPICO_FRAG_MAX_SIZE").then(|| "512".to_string()); // retired spelling
        let refused = std::panic::catch_unwind(|| read_spelled("NROS_ZENOH_FRAG_MAX_BYTES", &set));
        assert!(refused.is_err(), "a set retired spelling must refuse");
        let empty = |k: &str| (k == "ZPICO_FRAG_MAX_SIZE").then(String::new); // retired, but empty
        assert_eq!(read_spelled("NROS_ZENOH_FRAG_MAX_BYTES", &empty), None);
    }

    /// RFC-0110 D2 — a RETIRED knob refuses EVERY spelling, the canonical one
    /// included, with its row's reason; nothing maps it to a replacement, and
    /// the build-script sweep names each one that is set and nothing else.
    #[test]
    fn a_retired_knob_refuses_every_spelling() {
        const GONE: &str = "NROS_ZENOH_LEASE_PRIORITY"; // the retired knob under test
        const RETIRED: [&str; 2] = ["NROS_ZENOH_LEASE_PRIORITY", "ZPICO_LEASE_TASK_PRIORITY"];
        for s in RETIRED {
            let n = retired_spelling_refusal(s).expect("a retired knob");
            assert!(n.starts_with(&format!("{s} is a retired knob: ")), "{n}");
            assert!(
                n.contains("no lease task to prioritise") && !n.contains('{'),
                "{n}"
            );
        }
        let set = |k: &str| (k == GONE).then(|| "16".to_string());
        let refused = std::panic::catch_unwind(|| read_spelled(GONE, &set));
        assert!(
            refused.is_err(),
            "the canonical spelling of a retired knob must refuse"
        );
        let swept = retired_knobs_set(&set);
        assert_eq!(swept.len(), 1, "{swept:?}");
        assert!(swept[0].starts_with(&format!("{GONE} is a retired knob")));
        assert!(retired_knobs_set(&|_| None).is_empty());
        assert!(
            retired_knobs_set(&|k| (k == GONE).then(String::new)).is_empty(),
            "an empty value counts as unset"
        );
        let row = knob_row(GONE).expect("the error table keeps the row");
        assert!(row.ty.is_none(), "a retired knob defines no Kconfig symbol");
        assert!(kconfig_knob(row.kconfig).is_none());
    }

    /// Every knob's Kconfig symbol is its env spelling with `CONFIG_` in
    /// front: phase-581 W7 deleted the per-row override, so there is no
    /// pairing table left to consult.
    #[test]
    fn every_symbol_is_derived() {
        for row in KNOBS {
            assert_eq!(row.env, format!("NROS_{}", row.id), "{}", row.id);
            assert_eq!(row.kconfig, format!("CONFIG_{}", row.env), "{}", row.id);
            for s in std::iter::once(row.env).chain(row.legacy.iter().copied()) {
                assert_eq!(kconfig_key_for(s), row.kconfig, "{s}");
            }
        }
    }

    #[test]
    fn a_key_is_derived() {
        // A retired spelling reads its row's symbol. The zenoh pool has no
        // symbol of its own any more (phase-581 W7), so this is a miss in any
        // `.config`; the pool reads the demand through `Knob::from_demand`.
        assert_eq!(
            kconfig_key_for("ZPICO_MAX_QUERYABLES"),
            "CONFIG_NROS_ZENOH_MAX_QUERYABLES"
        );
        assert_eq!(
            kconfig_key_for("NROS_ENTITY_MAX_QUERYABLES"),
            "CONFIG_NROS_ENTITY_MAX_QUERYABLES"
        );
        assert_eq!(
            kconfig_key_for("NROS_EXECUTOR_MAX_CBS"),
            "CONFIG_NROS_EXECUTOR_MAX_CBS"
        );
    }

    /// The tree's `-1` DERIVE sentinel reads as NO VALUE here.
    ///
    /// Every `-1 = derive` Kconfig knob (`NROS_EXECUTOR_MAX_CBS`,
    /// `NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES`, `NROS_EXECUTOR_BACKING_BYTES`, …) reaches
    /// its reading build script through this function, and each depends on the
    /// sentinel falling through to the crate's own default rather than being
    /// taken as a size. Nothing said so, because the behaviour comes from
    /// `"-1".parse::<usize>()` failing rather than from a branch anyone wrote —
    /// so a future reader "fixing" this to parse an `i64` would silently hand
    /// every one of those knobs a value of `-1 as usize`. Issues 0940 / 1171.
    #[test]
    fn the_derive_sentinel_is_not_a_size() {
        let cfg = "CONFIG_NROS_EXECUTOR_BACKING_BYTES=-1\n\
                   CONFIG_NROS_EXECUTOR_MAX_CBS=-1\n\
                   CONFIG_NROS_EXECUTOR_MAX_SC=8\n";
        assert_eq!(
            kconfig_usize(cfg, "CONFIG_NROS_EXECUTOR_BACKING_BYTES"),
            None
        );
        assert_eq!(kconfig_usize(cfg, "CONFIG_NROS_EXECUTOR_MAX_CBS"), None);
        // A stated size still arrives — the sentinel must not swallow the
        // legitimate values beside it.
        assert_eq!(kconfig_usize(cfg, "CONFIG_NROS_EXECUTOR_MAX_SC"), Some(8));
        // `0` is a DIFFERENT answer from the sentinel and must survive: it is
        // "decline the static" for the backing knob (phase-392 W6) and "this
        // image's types all fit the small class" for the payload trio.
        assert_eq!(
            kconfig_usize(
                "CONFIG_NROS_EXECUTOR_BACKING_BYTES=0\n",
                "CONFIG_NROS_EXECUTOR_BACKING_BYTES"
            ),
            Some(0)
        );
    }

    #[test]
    fn zenoh_locator_and_domain_bake() {
        let cfg = "CONFIG_NROS_RMW_ZENOH=y\n\
                   CONFIG_NROS_LOCATOR=\"tcp/127.0.0.1:7456\"\n\
                   CONFIG_NROS_DOMAIN_ID=42\n";
        assert_eq!(
            bake_directives(cfg),
            vec![
                "cargo:rustc-env=NROS_ENTRY_LOCATOR=tcp/127.0.0.1:7456".to_string(),
                "cargo:rustc-env=NROS_ENTRY_DOMAIN_ID=42".to_string(),
            ]
        );
    }

    #[test]
    fn unset_and_empty_are_no_ops() {
        assert!(bake_directives("").is_empty());
        assert!(bake_directives("CONFIG_NROS_LOCATOR=\"\"\n").is_empty());
        // A different key sharing the prefix must not match.
        assert!(bake_directives("CONFIG_NROS_LOCATOR_EXTRA=\"x\"\n").is_empty());
    }

    #[test]
    fn xrce_synthesis_with_explicit_endpoint() {
        let cfg = "CONFIG_NROS_RMW_XRCE=y\n\
                   CONFIG_NROS_XRCE_AGENT_ADDR=\"192.0.2.7\"\n\
                   CONFIG_NROS_XRCE_AGENT_PORT=8888\n";
        assert_eq!(
            bake_directives(cfg),
            vec!["cargo:rustc-env=NROS_ENTRY_LOCATOR=192.0.2.7:8888".to_string()]
        );
    }

    #[test]
    fn xrce_synthesis_defaults() {
        assert_eq!(
            bake_directives("CONFIG_NROS_RMW_XRCE=y\n"),
            vec!["cargo:rustc-env=NROS_ENTRY_LOCATOR=127.0.0.1:2018".to_string()]
        );
    }

    #[test]
    fn xrce_absent_emits_nothing() {
        // `# CONFIG_NROS_RMW_XRCE is not set` — the Kconfig-disabled shape.
        let cfg = "# CONFIG_NROS_RMW_XRCE is not set\n\
                   CONFIG_NROS_XRCE_AGENT_ADDR=\"10.0.0.1\"\n";
        assert!(bake_directives(cfg).is_empty());
    }

    // phase-581 W1 (RFC-0140 D4) — `legacy` is the `env:` road of the row's
    // retired spellings, so the ladder's refusal table and the catalog's
    // `retired_spelling` read one list.
    #[test]
    fn legacy_is_the_env_road_of_retired_spellings() {
        for row in KNOBS {
            let env: Vec<&str> = row
                .retired_spellings
                .iter()
                .filter(|s| s.road == RetiredRoad::Env)
                .map(|s| s.spelling)
                .collect();
            assert_eq!(env, row.legacy, "knob {}", row.id);
        }
        // 32 retired by phase-484 W8, 33 by phase-581 W5's renames, 14 by W6's,
        // 2 by issue 2918 (`NROS_BAREMETAL_STACK_KB`, `NROS_HEAP_SIZE`),
        // 6 by W7's (the `NROS_MAX_<X>` demand carriers), 2 by W9's
        // (`NROS_PARAM_STORE`, `NROS_TRACE`), 2 by W16's (the W9 aliases'
        // `NROS_ZEPHYR_MAX_TIERS`, `NROS_ZEPHYR_TIER_STACKS_IN_DTCM`).
        assert_eq!(KNOBS.iter().map(|r| r.legacy.len()).sum::<usize>(), 91);
    }

    /// RFC-0140 D4 (phase-581 W6) -- EVERY statement's retired build variable is
    /// refused naming the statement, generated from the registry; and the two
    /// run-time names a build used to read earn a note naming the statement and
    /// its NROS_ENTRY_ carrier, never a refusal.
    #[test]
    fn every_retired_statement_variable_is_refused_naming_the_statement() {
        let mut cases = 0;
        for st in STATEMENTS {
            for e in st.retired_spellings {
                match e.road {
                    RetiredRoad::Env => {
                        let why = retired_statement_env_refusal(e.spelling).expect("refused");
                        assert!(why.contains(&format!("`{}`", st.key)), "{why}");
                        let set = |k: &str| (k == e.spelling).then(|| "5".to_string());
                        assert_eq!(retired_statement_env_set(&set), vec![why]);
                        cases += 1;
                    }
                    // The module hook's: case G of
                    // `tests/zephyr-transient-overrides-tests.sh`.
                    RetiredRoad::Kconfig => {}
                    other => panic!("statement {}: no {other:?} retirement expected", st.key),
                }
            }
        }
        assert!(cases >= 1, "{cases} generated cases");
        let why = retired_statement_env_refusal("NROS_DOMAIN_ID").unwrap(); // retired spelling
        assert!(
            why.contains("[system]") && why.contains("NROS_ENTRY_DOMAIN_ID"),
            "{why}"
        );
        assert!(retired_statement_env_set(&|_| Some(" ".to_string())).is_empty());
        for (name, key) in RUN_TIME_ONLY_NAMES {
            assert!(
                retired_statement_env_refusal(name).is_none(),
                "{name} is not refused"
            );
            let note = run_time_name_note(name, "x").expect("a note");
            let carrier = STATEMENTS
                .iter()
                .find(|s| s.key == *key)
                .unwrap()
                .carrier
                .unwrap();
            assert!(
                note.contains(&format!("`{key}`")) && note.contains(carrier),
                "{note}"
            );
        }
        assert_eq!(
            STATEMENTS
                .iter()
                .find(|s| s.key == "locator")
                .unwrap()
                .kconfig,
            Some("CONFIG_NROS_LOCATOR")
        );
    }

    /// phase-581 W9 -- the parameter store's build variable is its knob's
    /// mechanical spelling, read under its own symbol; the old one is retired.
    #[test]
    fn the_params_store_reads_its_own_symbol() {
        assert_eq!(
            kconfig_key_for("NROS_PARAMS_STORE"),
            "CONFIG_NROS_PARAMS_STORE"
        );
        let row = knob_row("NROS_PARAMS_STORE").expect("params.store is a row");
        let retired = "NROS_PARAM_STORE"; // the retired spelling, refused by the ladder
        assert!(row.legacy.contains(&retired), "{:?}", row.legacy);
    }

    /// RFC-0140 G5 (phase-581 W5) -- EVERY retired `env:` and `toml:` spelling
    /// is refused naming what to write instead and, for a unit change, the
    /// factor. Generated from the registry, so a new retirement is a new case.
    /// (`kconfig:` and `cmake:` are the module hook's: case G of
    /// `tests/zephyr-transient-overrides-tests.sh`.)
    #[test]
    fn every_retired_spelling_is_refused_naming_its_replacement() {
        let mut cases = 0;
        for row in KNOBS {
            for e in row.retired_spellings {
                let factor = format!("the value x {}", e.factor);
                match e.road {
                    RetiredRoad::Env => {
                        let why = retired_spelling_refusal(e.spelling).expect("refused");
                        match row.retired {
                            Some(reason) => assert!(why.contains(reason), "{why}"),
                            None => assert!(why.contains(row.env), "{why}"),
                        }
                        assert_eq!(e.factor == 1, !why.contains(&factor), "{why}");
                    }
                    RetiredRoad::Toml => {
                        let why =
                            retired_toml_refusal("image.t.knobs", e.spelling).expect("refused");
                        match row.retired {
                            Some(reason) => assert!(why.contains(reason), "{why}"),
                            None => {
                                let (g, n) = row.image_group_name();
                                assert!(
                                    why.contains(&format!("`[image.t.knobs.{g}] {n}`")),
                                    "{why}"
                                );
                            }
                        }
                        assert_eq!(e.factor == 1, !why.contains(&factor), "{why}");
                    }
                    RetiredRoad::Kconfig | RetiredRoad::Cmake | RetiredRoad::Run => continue,
                }
                cases += 1;
            }
        }
        assert!(cases >= 70, "{cases} generated cases");
        // The four memory carriers fold into one key each, in bytes.
        let why = retired_spelling_refusal("NROS_FREERTOS_HEAP_KB").unwrap(); // retired spelling
        assert!(
            why.contains("NROS_MEMORY_HEAP_BYTES") && why.contains("x 1024") && why.contains("KiB"),
            "{why}"
        );
        let why = retired_toml_refusal("knobs", "zenoh.wire.frag_max_size").unwrap();
        assert_eq!(
            why,
            "`[knobs.zenoh.wire] frag_max_size` is retired: write `[knobs.zenoh] frag_max_bytes` \
             instead"
        );
    }

    #[test]
    fn a_retired_knob_entry_carries_the_rows_reason() {
        for row in KNOBS.iter().filter(|r| r.class == KnobClass::Retired) {
            for s in row.retired_spellings {
                assert_eq!(s.instead, row.retired, "knob {}", row.id);
                assert_eq!(s.factor, 1, "a retired knob converts nothing");
            }
        }
    }

    /// A CHOICE knob's value is checked against its members on the Rust road:
    /// the negative controls are an unknown member, an empty list, an empty
    /// member and a repeated member, each refused naming the `system.toml` key.
    #[test]
    fn a_choice_value_outside_its_members_is_refused() {
        let source = knob_row("NROS_CLOCK_SOURCE").expect("clock.source row");
        assert_eq!(source.values, KnobValues::EnumList);
        assert_eq!(source.ty, Some("enum_list"));
        assert_eq!(
            kconfig_knob("CONFIG_NROS_CLOCK_SOURCE").unwrap().ty,
            "string"
        );
        assert_eq!(choice_problem(source, "platform"), None);
        assert_eq!(choice_problem(source, "sntp,platform"), None);
        assert_eq!(choice_problem(source, "\"zenoh-hlc, board\""), None);
        for (bad, why) in [
            ("gps", "`gps` is not a member"),
            ("", "empty"),
            ("sntp,", "an empty member"),
            ("sntp,platform,sntp", "`sntp` is listed twice"),
        ] {
            assert_eq!(choice_problem(source, bad).as_deref(), Some(why), "{bad:?}");
            let msg = choice_refusal(source, "NROS_CLOCK_SOURCE", bad).unwrap();
            assert!(msg.contains("clock.source takes an ordered list"), "{msg}");
            assert!(msg.contains("platform, sntp, zenoh-hlc, board"), "{msg}");
        }
        let upgrade = knob_row("NROS_CLOCK_UPGRADE").expect("clock.upgrade row");
        assert_eq!(upgrade.values, KnobValues::Enum);
        assert_eq!(choice_problem(upgrade, "monotonic"), None);
        assert_eq!(
            choice_problem(upgrade, "never,monotonic").as_deref(),
            Some("not one of the members"),
            "an enum takes ONE member"
        );
        assert_eq!(
            choice_refusal(upgrade, "NROS_CLOCK_UPGRADE", "sometimes").unwrap(),
            "NROS_CLOCK_UPGRADE = \"sometimes\" is refused (not one of the members): \
             clock.upgrade takes one of: never, monotonic"
        );
        // Every choice row's Kconfig default is a value of it.
        for r in KNOBS.iter().filter(|r| !r.choices.is_empty()) {
            if let KnobDefault::Kconfig(ds) = r.default {
                for d in ds {
                    assert_eq!(choice_problem(r, d.value), None, "{} {}", r.id, d.value);
                }
            }
        }
        let m: Vec<_> = member_kconfig("CLOCK_SOURCE").collect();
        assert_eq!(m.len(), 1);
        assert_eq!(
            (m[0].symbol, m[0].member),
            ("NROS_CLOCK_SOURCE_HAS_SNTP", "sntp")
        );
    }

    #[test]
    fn retired_roads_round_trip() {
        for road in RetiredRoad::ALL {
            assert_eq!(RetiredRoad::parse(road.as_str()), Some(road));
        }
        assert_eq!(RetiredRoad::parse("nope"), None);
    }

    #[test]
    fn env_rows_name_their_statements() {
        let statements: Vec<&str> = STATEMENTS.iter().map(|s| s.key).collect();
        for e in ENV_ROWS {
            if let Some(stated) = e.stated {
                assert!(
                    statements.contains(&stated) || KNOBS.iter().any(|k| k.image_key == stated),
                    "env {} states `{stated}`, neither a statement nor a knob",
                    e.name
                );
            }
        }
        let locator = ENV_ROWS.iter().find(|e| e.name == "NROS_LOCATOR").unwrap();
        assert_eq!(locator.stated, Some("locator"));
        assert!(
            locator
                .retired_spellings
                .iter()
                .any(|s| s.road == RetiredRoad::Run)
        );
    }
}
