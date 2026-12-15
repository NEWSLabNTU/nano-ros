//! One IMAGE's knob values, resolved the way its build resolves
//! them, as a lookup the CLI can ask.
//!
//! The build combines five rungs, lowest first (RFC-0049, RFC-0103 D6):
//!
//! 1. the registry's default (`knobs.toml`, [`nros_zephyr_build::KNOBS`]);
//! 2. the platform's `[knobs]` and 3. the board's `[knobs]` -- the ladder
//!    [`crate::cmd::config::ladder_for`] resolves for `config explain`, plus
//!    the board-only keys [`crate::cmd::leaf_settings::board_rung_from_file`]
//!    carries;
//! 4. the image: `[image_defaults.knobs]`, then `[image.<id>.knobs]`, with
//!    what its locator implies and the entity demands carried to their pools
//!    ([`crate::cmd::leaf_settings::image_block_layers_over`] composes the
//!    same rows for the build);
//! 5. the environment, read through the getter the caller passes.
//!
//! [`resolve_image_knobs`] answers every registry knob the image's platform
//! has: a knob absent from [`ImageKnobs::values`] does not exist there. A knob
//! nothing states and the registry gives no value is [`KnobValue::Unset`];
//! a knob whose value the build computes from the image's own inventory (the
//! registry's `-1` "derive" default, or the ladder's `derived`) is
//! [`KnobValue::Derived`].

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use eyre::{Result, WrapErr, bail, eyre};
use nros_zephyr_build::{KnobClass, KnobDefault, KnobRow, KnobUnit, KnobValues};

use crate::orchestration::cargo_metadata_schema::SystemToml;

/// A knob's resolved value, in the knob's own unit ([`ResolvedKnob::unit`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnobValue {
    Int(i64),
    Bool(bool),
    Str(String),
    /// The build computes it from the image's own inventory.
    Derived,
    /// No rung states it and the registry has no default: the reading code's
    /// own literal applies.
    Unset,
}

/// The rung that set a knob's value. The file-backed rungs name their file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rung {
    Registry,
    Platform,
    Board(PathBuf),
    ImageDefaults(PathBuf),
    Image(PathBuf),
    Env,
}

impl Rung {
    /// One word, as `config explain` prints a source.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Rung::Registry => "registry",
            Rung::Platform => "platform",
            Rung::Board(_) => "board",
            Rung::ImageDefaults(_) => "image_defaults",
            Rung::Image(_) => "image",
            Rung::Env => "env",
        }
    }
}

/// One knob of one image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedKnob {
    pub value: KnobValue,
    pub rung: Rung,
    /// The env spelling the build reads it from.
    pub env: Option<&'static str>,
    pub unit: Option<KnobUnit>,
}

/// Every knob of one image, by its `[image.<id>.knobs]` key.
#[derive(Debug, Clone, Default)]
pub struct ImageKnobs {
    pub values: BTreeMap<String, ResolvedKnob>,
    pub warnings: Vec<String>,
}

/// The knobs image `image` of `system` (parsed from `system_path`) builds
/// with, in workspace `workspace`. `env` is the environment rung: pass
/// `|name| std::env::var(name).ok()` to explain a build about to run, or
/// `|_| None` for a plan that must not depend on the caller's shell. A knob
/// whose env spelling IS set in this process while `env` does not return it
/// gets a warning, since the build would read it.
///
/// # Errors
///
/// An image `system` does not declare, a `system_path` that does not parse
/// to `system`, an image with no board or a board no descriptor resolves,
/// and any knob value the build itself would refuse.
pub fn resolve_image_knobs(
    workspace: &Path,
    system_path: &Path,
    system: &SystemToml,
    image: &str,
    env: impl Fn(&str) -> Option<String>,
) -> Result<ImageKnobs> {
    same_file(system_path, system)?;
    let Some(block) = system.image_for(image) else {
        let ids: Vec<&str> = system.image.keys().map(String::as_str).collect();
        bail!(
            "{}: no `[image.{image}]` (images: {})",
            system_path.display(),
            if ids.is_empty() {
                "none".to_string()
            } else {
                ids.join(", ")
            }
        );
    };
    let board = block.board.clone().ok_or_else(|| {
        eyre!(
            "{}: `[image.{image}]` names no board, so it has no platform to resolve knobs for",
            system_path.display()
        )
    })?;
    let root = crate::cmd::config::sdk_root()?;
    let catalog = crate::cmd::board::workspace_catalog(&root, workspace)?;
    let descriptor = crate::cmd::board_facts::resolve_board(&catalog, &board).ok_or_else(|| {
        eyre!(
            "{}",
            crate::cmd::board_facts::unresolved_board(&catalog, &board)
        )
    })?;
    let platform = descriptor.platform.kebab();
    let board_toml = descriptor.source.as_deref().map(|s| {
        let p = Path::new(s);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            root.join(p)
        }
    });

    // Rung 1: every knob this platform has, at its registry default.
    let mut values: BTreeMap<String, ResolvedKnob> = nros_zephyr_build::KNOBS
        .iter()
        .filter(|r| r.class != KnobClass::Retired)
        .filter(|r| r.only_on.is_none_or(|(p, _)| p == platform))
        .map(|r| {
            (
                r.image_key.to_string(),
                ResolvedKnob {
                    value: registry_value(r),
                    rung: Rung::Registry,
                    env: Some(r.env),
                    unit: r.unit,
                },
            )
        })
        .collect();

    // Rungs 2 and 3, and the environment for the ladder's keys: the ladder
    // `config explain` prints. On Zephyr a registry row reaches the build as a
    // Kconfig default, so the ladder's BUILTIN is not what that build uses;
    // elsewhere it is.
    let env_dyn = |n: &str| env(n);
    let ladder = crate::cmd::config::ladder_for(
        platform,
        board_toml.as_deref(),
        None,
        Some(workspace),
        &env_dyn,
    )?;
    let mut warnings = ladder.warnings.clone();
    for lv in &ladder.values {
        let rung = match lv.source {
            "builtin" if platform == "zephyr" => continue,
            "builtin" => Rung::Registry,
            "platform" => Rung::Platform,
            "board" => Rung::Board(board_toml.clone().unwrap_or_default()),
            _ => Rung::Env,
        };
        let row = nros_zephyr_build::knob_by_image_key(&lv.key);
        values.insert(
            lv.key.clone(),
            ResolvedKnob {
                value: row
                    .map_or_else(|| KnobValue::Str(lv.value.clone()), |r| typed(r, &lv.value)),
                rung,
                env: row.map(|r| r.env).or(lv.env),
                unit: row.and_then(|r| r.unit),
            },
        );
    }

    // Rung 3: the board's keys no typed tenant holds.
    if let Some(path) = &board_toml {
        let rows = crate::cmd::leaf_settings::board_rung_from_file(
            path,
            &board,
            crate::cmd::leaf_settings::BoardRungCarries::BoardOnly,
            crate::cmd::leaf_settings::BoardPackages::default(),
        )?;
        for (env_name, (value, _)) in rows {
            set_env_row(&mut values, &env_name, &value, &Rung::Board(path.clone()));
        }
    }

    // Rung 4: what the image's locator implies, then its knob tables.
    let image_rung = Rung::Image(system_path.to_path_buf());
    let mut implied = BTreeMap::new();
    crate::cmd::leaf_settings::transport_implications_of(block.link_kind(), &mut implied);
    crate::cmd::leaf_settings::link_build_implications(block.locator.as_deref(), &mut implied);
    for (env_name, value) in &implied {
        set_env_row(&mut values, env_name, value, &image_rung);
    }
    let catalog = crate::cmd::knob::workspace_catalog(Some(workspace)).ok();
    let tables = [
        (
            system
                .image_defaults
                .as_ref()
                .map(|d| d.knobs.0.clone())
                .unwrap_or_default(),
            "image_defaults.knobs".to_string(),
            Rung::ImageDefaults(system_path.to_path_buf()),
        ),
        (
            system
                .image
                .get(image)
                .map(|b| b.knobs.0.clone())
                .unwrap_or_default(),
            format!("image.{image}.knobs"),
            image_rung.clone(),
        ),
    ];
    for (knobs, table, rung) in tables {
        // The build's own check, so a value it refuses is refused here too.
        crate::cmd::leaf_settings::app_rung(
            Some(image),
            &knobs,
            &BTreeMap::new(),
            catalog.as_ref(),
        )
        .wrap_err_with(|| format!("{}: [{table}]", system_path.display()))?;
        let mut stated = BTreeMap::new();
        for (key, value) in &knobs {
            match crate::cmd::leaf_settings::knob_env_row(&table, key, value) {
                Ok((row, rendered)) => {
                    stated.insert(row.env.to_string(), rendered);
                }
                // An out-of-tree package's knob: no compiled row, so its
                // value is reported as written.
                Err(_) => {
                    values.insert(
                        key.clone(),
                        ResolvedKnob {
                            value: KnobValue::Str(value.to_string()),
                            rung: rung.clone(),
                            env: None,
                            unit: None,
                        },
                    );
                }
            }
        }
        // A stated entity demand reaches its zenoh pool, at the rung that
        // stated the demand (`carry_demand_to_pools`, phase-581 W7).
        crate::cmd::leaf_settings::carry_demand_to_pools(&mut stated);
        for (env_name, value) in &stated {
            set_env_row(&mut values, env_name, value, &rung);
        }
    }

    // The image's declared capability axes (`features`, `node_interfaces`):
    // the build writes each as its Kconfig symbol (`capability_kconfig_cmake`)
    // or its cargo feature, so they are the image's statement too.
    let declared = system.with_image_features(Some(image));
    let caps: Vec<&str> = cargo_nano_ros::capability_resolver::CAPABILITIES
        .iter()
        .filter(|c| declared.capability_enabled(c.declared))
        .map(|c| c.declared)
        .collect();
    for (axis, sym) in crate::builder::west_app::CAPABILITY_KCONFIG {
        let on = caps.iter().any(|c| {
            c == axis || (*axis == crate::builder::west_app::PARAM_STORE_AXIS && *c == "params")
        });
        let env_name = sym.strip_prefix("CONFIG_").unwrap_or(sym);
        if on {
            set_env_row(&mut values, env_name, "1", &image_rung);
        } else if *axis == crate::builder::west_app::PARAM_STORE_AXIS {
            // Issue 1706: undeclared, the store is still on when the image's
            // launch seeds a parameter, which only the launch model knows.
            if let Some(row) = nros_zephyr_build::knob_row(env_name)
                && let Some(k) = values.get_mut(row.image_key)
                && k.rung == Rung::Registry
            {
                k.value = KnobValue::Derived;
            }
        }
    }

    // A registry default with a condition, now that what it reads is known:
    // the image's RMW and every bool the rungs above resolved.
    let rmw = system.resolved_rmw(Some(image), None).to_uppercase();
    let known: BTreeMap<String, bool> = values
        .values()
        .filter_map(|k| match k.value {
            KnobValue::Bool(b) => k.env.map(|e| (e.to_string(), b)),
            _ => None,
        })
        .collect();
    let symbol = |name: &str| -> Option<bool> {
        if let Some(r) = name.strip_prefix("NROS_RMW_")
            && matches!(r, "ZENOH" | "XRCE" | "CYCLONEDDS" | "DDS")
        {
            return Some(r == rmw);
        }
        known.get(name).copied()
    };
    for (key, knob) in &mut values {
        if knob.rung != Rung::Registry {
            continue;
        }
        let Some(row) = nros_zephyr_build::knob_by_image_key(key) else {
            continue;
        };
        let KnobDefault::Kconfig(defaults) = row.default else {
            continue;
        };
        if defaults.iter().all(|d| d.when.is_none()) {
            continue;
        }
        knob.value = KnobValue::Unset;
        for d in defaults {
            match d.when.map_or(Some(true), |w| condition(w, &symbol)) {
                Some(true) => {
                    knob.value = typed(row, d.value);
                    break;
                }
                Some(false) => {}
                None => {
                    warnings.push(format!(
                        "`{key}`: its default depends on `{}`, which only a Zephyr configure \
                         evaluates",
                        d.when.unwrap_or_default()
                    ));
                    break;
                }
            }
        }
    }

    // Rung 5: the environment, for the keys the ladder does not read.
    for knob in values.values_mut() {
        let Some(name) = knob.env else { continue };
        if knob.rung == Rung::Env {
            continue;
        }
        if let Some(v) = env(name) {
            if let Some(row) = nros_zephyr_build::knob_row(name) {
                knob.value = typed(row, &v);
                knob.rung = Rung::Env;
            }
        }
    }
    for (key, knob) in &values {
        let Some(name) = knob.env else { continue };
        if knob.rung != Rung::Env && env(name).is_none() && std::env::var_os(name).is_some() {
            warnings.push(format!(
                "`{key}`: the build reads {name}, which is set here; this plan assumes it unset"
            ));
        }
    }
    Ok(ImageKnobs { values, warnings })
}

/// `system` must be what `system_path` holds: a rung names that file, so a
/// caller handing a different parse would be told the wrong source.
fn same_file(system_path: &Path, system: &SystemToml) -> Result<()> {
    let text = nros_system_include::read_to_string(system_path)
        .map_err(|e| eyre!("read {}: {e}", system_path.display()))?;
    let parsed: SystemToml =
        toml::from_str(&text).wrap_err_with(|| format!("parse {}", system_path.display()))?;
    let a = toml::to_string(&parsed).map_err(|e| eyre!("{e}"))?;
    let b = toml::to_string(system).map_err(|e| eyre!("{e}"))?;
    if a != b {
        bail!(
            "{}: the parsed system.toml handed in is not this file's content",
            system_path.display()
        );
    }
    Ok(())
}

/// Write the env row `env_name` = `value` into the knob it spells, at `rung`.
fn set_env_row(
    values: &mut BTreeMap<String, ResolvedKnob>,
    env_name: &str,
    value: &str,
    rung: &Rung,
) {
    let Some(row) = nros_zephyr_build::knob_row(env_name) else {
        return;
    };
    if let Some(knob) = values.get_mut(row.image_key) {
        knob.value = typed(row, value);
        knob.rung = rung.clone();
    }
}

/// The registry default of `row`: the Kconfig definition's unconditional
/// default where it has one. A conditional default depends on symbols only a
/// Zephyr configure evaluates, so the unconditional one is what is reported.
fn registry_value(row: &KnobRow) -> KnobValue {
    match row.default {
        KnobDefault::Kconfig(defaults) => defaults
            .iter()
            .find(|d| d.when.is_none())
            .map_or(KnobValue::Unset, |d| typed(row, d.value)),
        KnobDefault::Ladder | KnobDefault::Unstated => KnobValue::Unset,
    }
}

/// `text` (a Kconfig default, a ladder value or an env row) as `row`'s type.
fn typed(row: &KnobRow, text: &str) -> KnobValue {
    let t = text.trim().trim_matches('"');
    if t == "derived" {
        return KnobValue::Derived;
    }
    match row.values {
        KnobValues::Bool => KnobValue::Bool(matches!(t, "y" | "1" | "true" | "yes" | "on")),
        KnobValues::Int | KnobValues::Hex | KnobValues::UInt => {
            if let Some(i) = row.names.iter().position(|n| *n == t) {
                return KnobValue::Int(i as i64);
            }
            match parse_int(t) {
                Some(-1) => KnobValue::Derived,
                Some(n) => KnobValue::Int(n),
                None => KnobValue::Str(t.to_string()),
            }
        }
        KnobValues::String | KnobValues::Enum | KnobValues::EnumList => {
            KnobValue::Str(t.to_string())
        }
        KnobValues::Unstated => match parse_int(t) {
            Some(n) => KnobValue::Int(n),
            None => KnobValue::Str(t.to_string()),
        },
    }
}

/// A Kconfig `if` condition, three-valued: `None` when it reads a symbol
/// `symbol` does not know (`RUST`, `SMP`, a `>=` on a CPU count).
fn condition(text: &str, symbol: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
    let tokens: Vec<String> = {
        let mut out = Vec::new();
        let mut word = String::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c.is_alphanumeric() || c == '_' {
                word.push(c);
                continue;
            }
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            match c {
                '&' | '|' | '>' | '<' | '='
                    if chars.peek() == Some(&c) || chars.peek() == Some(&'=') =>
                {
                    let n = chars.next().unwrap_or(c);
                    out.push(format!("{c}{n}"));
                }
                c if c.is_whitespace() => {}
                c => out.push(c.to_string()),
            }
        }
        if !word.is_empty() {
            out.push(word);
        }
        out
    };
    let mut pos = 0;
    let v = or_expr(&tokens, &mut pos, symbol);
    if pos == tokens.len() { v } else { None }
}

fn or_expr(t: &[String], pos: &mut usize, sym: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
    let mut acc = and_expr(t, pos, sym);
    while t.get(*pos).map(String::as_str) == Some("||") {
        *pos += 1;
        let rhs = and_expr(t, pos, sym);
        acc = match (acc, rhs) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        };
    }
    acc
}

fn and_expr(t: &[String], pos: &mut usize, sym: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
    let mut acc = not_expr(t, pos, sym);
    while t.get(*pos).map(String::as_str) == Some("&&") {
        *pos += 1;
        let rhs = not_expr(t, pos, sym);
        acc = match (acc, rhs) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        };
    }
    acc
}

fn not_expr(t: &[String], pos: &mut usize, sym: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
    match t.get(*pos).map(String::as_str) {
        Some("!") => {
            *pos += 1;
            not_expr(t, pos, sym).map(|b| !b)
        }
        Some("(") => {
            *pos += 1;
            let v = or_expr(t, pos, sym);
            if t.get(*pos).map(String::as_str) != Some(")") {
                return None;
            }
            *pos += 1;
            v
        }
        Some(name) => {
            *pos += 1;
            // A comparison (`MP_MAX_NUM_CPUS >= 2`) reads a number this
            // resolver does not have.
            if matches!(
                t.get(*pos).map(String::as_str),
                Some(">=" | "<=" | "==" | "!=" | ">" | "<")
            ) {
                *pos += 2;
                return None;
            }
            sym(name)
        }
        None => None,
    }
}

fn parse_int(t: &str) -> Option<i64> {
    match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) => i64::from_str_radix(h, 16).ok(),
        None => t.parse().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf()
    }

    /// A workspace of one bringup holding `body` as its system.toml.
    fn workspace(body: &str) -> (tempfile::TempDir, PathBuf, SystemToml) {
        let dir = tempfile::tempdir().unwrap();
        let bringup = dir.path().join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        let path = bringup.join("system.toml");
        std::fs::write(&path, body).unwrap();
        let sys: SystemToml = toml::from_str(body).unwrap();
        (dir, path, sys)
    }

    const HEAD: &str = "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n";

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn an_image_the_file_does_not_declare_is_refused_naming_the_ones_it_does() {
        let (dir, path, sys) = workspace(&format!("{HEAD}[image.linux]\nboard = \"linux\"\n"));
        let e = resolve_image_knobs(dir.path(), &path, &sys, "zephry", none)
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("no `[image.zephry]`") && e.contains("images: linux"),
            "{e}"
        );
    }

    #[test]
    fn a_parse_of_another_file_is_refused() {
        let (dir, path, _) = workspace(&format!("{HEAD}[image.linux]\nboard = \"linux\"\n"));
        let other: SystemToml =
            toml::from_str(&format!("{HEAD}[image.linux_alt]\nboard = \"linux\"\n")).unwrap();
        let e = resolve_image_knobs(dir.path(), &path, &other, "linux_alt", none)
            .unwrap_err()
            .to_string();
        assert!(e.contains("not this file's content"), "{e}");
    }

    /// The image outranks `[image_defaults]`, which outranks the registry;
    /// each file-backed rung names the file; the env rung outranks them all;
    /// a stated demand reaches its pool at the stating rung; and a knob no
    /// rung states is present, unset or derived, never missing.
    #[test]
    fn the_rungs_compose_in_the_build_s_order() {
        let (dir, path, sys) = workspace(&format!(
            "{HEAD}[image_defaults]\nknobs.zenoh.multi_thread = false\n\
             knobs.service.timeout_ms = 500\n\n\
             [image.zephyr]\nboard = \"zephyr\"\nknobs.service.timeout_ms = 750\n\
             knobs.entity.max_publishers = 9\n"
        ));
        let got = resolve_image_knobs(dir.path(), &path, &sys, "zephyr", none).unwrap();
        let k = |key: &str| {
            got.values
                .get(key)
                .unwrap_or_else(|| panic!("`{key}` missing"))
                .clone()
        };

        let t = k("service.timeout_ms");
        assert_eq!(t.value, KnobValue::Int(750));
        assert_eq!(t.rung, Rung::Image(path.clone()));
        assert_eq!(t.unit, Some(KnobUnit::Ms));

        let m = k("zenoh.multi_thread");
        assert_eq!(m.value, KnobValue::Bool(false));
        assert_eq!(m.rung, Rung::ImageDefaults(path.clone()));

        assert_eq!(k("entity.max_publishers").value, KnobValue::Int(9));
        let pool = k("zenoh.max_publishers");
        assert_eq!(
            (pool.value, pool.rung),
            (KnobValue::Int(9), Rung::Image(path.clone()))
        );

        // Nothing states these.
        assert_eq!(k("entity.max_queryables").value, KnobValue::Derived);
        assert_eq!(k("entity.max_queryables").rung, Rung::Registry);

        // The env rung, through the getter.
        let env = |n: &str| (n == "NROS_SERVICE_TIMEOUT_MS").then(|| "900".to_string());
        let got = resolve_image_knobs(dir.path(), &path, &sys, "zephyr", env).unwrap();
        let t = &got.values["service.timeout_ms"];
        assert_eq!(
            (t.value.clone(), t.rung.clone()),
            (KnobValue::Int(900), Rung::Env)
        );
    }

    /// A Kconfig condition is evaluated over what is known, and anything it
    /// reads that is not known leaves it undecided rather than guessed.
    #[test]
    fn a_condition_is_three_valued() {
        let sym = |n: &str| match n {
            "A" => Some(true),
            "B" => Some(false),
            _ => None,
        };
        assert_eq!(condition("A", &sym), Some(true));
        assert_eq!(condition("A && !B", &sym), Some(true));
        assert_eq!(condition("(B || A) && !A", &sym), Some(false));
        assert_eq!(condition("B && RUST", &sym), Some(false));
        assert_eq!(condition("A || RUST", &sym), Some(true));
        assert_eq!(condition("A && RUST", &sym), None);
        assert_eq!(condition("MP_MAX_NUM_CPUS >= 2", &sym), None);
    }

    /// A knob limited to another platform is absent: it does not exist there.
    #[test]
    fn a_knob_of_another_platform_is_absent() {
        let (dir, path, sys) = workspace(&format!("{HEAD}[image.linux]\nboard = \"linux\"\n"));
        let got = resolve_image_knobs(dir.path(), &path, &sys, "linux", none).unwrap();
        for r in nros_zephyr_build::KNOBS {
            match r.only_on {
                Some((p, _)) if p != "posix" => {
                    assert!(!got.values.contains_key(r.image_key), "{}", r.image_key);
                }
                _ if r.class != KnobClass::Retired => {
                    assert!(got.values.contains_key(r.image_key), "{}", r.image_key);
                }
                _ => {}
            }
        }
    }

    /// The values agree with what the build lane received: the knob-delivery
    /// fixture is a configured Zephyr build of examples/workspaces/
    /// island-shaped, image `zephyr`, with each knob's resolved value and its
    /// source (`kconfig`: stated or defaulted; `derived`: computed from the
    /// image's inventory).
    #[test]
    fn the_values_agree_with_the_knob_delivery_fixture() {
        let repo = repo();
        let ws = repo.join("examples/workspaces/island-shaped");
        let path = ws.join("src/island_bringup/system.toml");
        let sys: SystemToml = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let got = resolve_image_knobs(&ws, &path, &sys, "zephyr", none).unwrap();
        let cache = std::fs::read_to_string(
            repo.join("tests/fixtures/knob-delivery/island-shaped-zephyr/CMakeCache.txt"),
        )
        .unwrap();
        let entry = |prefix: &str| -> BTreeMap<String, String> {
            cache
                .lines()
                .filter_map(|l| l.strip_prefix(prefix))
                .filter_map(|l| l.split_once(":INTERNAL="))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let resolved = entry("NROS_RESOLVED_");
        let source = entry("NROS_KNOB_SOURCE_");
        let mut compared = 0;
        let mut wrong = Vec::new();
        for (env, built) in &resolved {
            let Some(row) = nros_zephyr_build::knob_row(env) else {
                continue;
            };
            let Some(k) = got.values.get(row.image_key) else {
                wrong.push(format!("{}: missing", row.image_key));
                continue;
            };
            let derived = source.get(env).map(String::as_str) == Some("derived");
            let ok = match &k.value {
                // Unset is honest only for a knob with no registry default
                // (an inventory fact) or one whose default the resolver said
                // it could not decide.
                KnobValue::Unset
                    if !matches!(row.default, KnobDefault::Kconfig(_))
                        || got
                            .warnings
                            .iter()
                            .any(|w| w.contains(&format!("`{}`", row.image_key))) =>
                {
                    continue;
                }
                KnobValue::Unset => false,
                // `params.store` is on when the launch seeds a parameter
                // (issue 1706), which the build reads from the launch model.
                KnobValue::Derived => derived || built == "-1" || row.image_key == "params.store",
                _ if derived => false,
                KnobValue::Int(n) => built == &n.to_string(),
                KnobValue::Bool(b) => built == if *b { "1" } else { "0" },
                KnobValue::Str(s) => built == s,
            };
            compared += 1;
            if !ok {
                wrong.push(format!(
                    "{}: resolved {:?} at {}, the build had {built} ({})",
                    row.image_key,
                    k.value,
                    k.rung.word(),
                    if derived { "derived" } else { "kconfig" }
                ));
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {compared}:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
        assert!(compared >= 40, "compared only {compared}");
    }
}
