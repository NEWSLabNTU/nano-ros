//! phase-481 W1 (RFC-0098 D11) — an image's configuration rendered as a Zephyr
//! Kconfig fragment.
//!
//! On Zephyr the image's `system.toml` is the ONE source of its nano-ros
//! configuration (D10), and Kconfig is only the MECHANISM that carries it into
//! the build: the nano-ros module's `module_ext_root` hook
//! (`zephyr/modules/modules.cmake`) asks `nros ws leaf-system --kconfig-out`
//! for this fragment and places it last in `EXTRA_CONF_FILE`.
//!
//! What the fragment states, and from where:
//!
//! | rows | source |
//! |---|---|
//! | `CONFIG_NROS_RMW_<X>=y` | the image's `rmw` |
//! | `CONFIG_NROS_{C,CPP,RUST}_API=y` | the package's language |
//! | `CONFIG_NROS_LOCATOR` / `CONFIG_NROS_XRCE_AGENT_{ADDR,PORT}` | the image's `locator` |
//! | `CONFIG_NROS_DOMAIN_ID` | the image's `domain_id` (else `[defaults]`, else `[system]`) |
//! | one row per `[image.<id>] env` row whose Kconfig symbol EXISTS and is not a registry knob | the image's `env` (and what its `transport` implies) |
//!
//! A row whose symbol IS a registry knob (`nros_zephyr_build::KCONFIG_KNOBS`)
//! is not a fragment row (phase-484 W5b, RFC-0103 D2a/D2b): the module defines
//! those symbols without a prompt, so a conf assignment of one is a Kconfig
//! error. [`defaults_text`] renders them instead, as `default`s in
//! `<build>/nros/Kconfig.from-system-toml`, with any `-DNROS_OVERRIDE_<ID>`
//! the hook passes on top. Choices, endpoint and domain stay here: a
//! prompt-less choice aborts configure on 3.7 and 4.4 (D2b's M1).
//!
//! The env↔Kconfig pairing is `nros_zephyr_build::kconfig_key_for` — the
//! registry row's symbol the build scripts' own ladder reads — never a second
//! table here. Which symbols exist, and their types, is read from the module's
//! own `zephyr/Kconfig`, because Zephyr REFUSES a fragment that assigns an
//! undefined symbol (`warn_assign_undef`, a warning turned error) and a value
//! that does not fit the symbol's type. Both refusals happen here instead, at
//! render time, naming the `system.toml` row rather than a generated file.
//!
//! An env row with NO Kconfig symbol is not lost: it is returned in
//! [`Rendered::cargo_rows`], which the caller writes as issue 1712's unforced
//! `--config` `[env]` file for the Zephyr cargo commands.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use eyre::{Result, eyre};
use nros_lang::Language;
use nros_orchestration_ir::leaf_system::LeafSystem;

use crate::orchestration::rmw_index::RmwIndex;

/// A Kconfig symbol's value type, as `zephyr/Kconfig` declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymType {
    Bool,
    Int,
    Hex,
    String,
}

/// One symbol: its type, and the `if NROS_RMW_<X>` block it sits in, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub ty: SymType,
    /// The RMW choice symbol (`NROS_RMW_ZENOH`, …) the definition is guarded
    /// by. Assigning a symbol whose guard is off is a Zephyr refusal ("was
    /// assigned the value … but got the value ''"), so it is refused here.
    pub rmw_guard: Option<String>,
}

/// The symbols `zephyr/Kconfig` defines, keyed WITHOUT the `CONFIG_` prefix.
#[derive(Clone, Debug, Default)]
pub struct KconfigSymbols {
    syms: BTreeMap<String, Symbol>,
}

/// The module's Kconfig file, relative to the nano-ros root.
pub const KCONFIG_FILE: &str = "zephyr/Kconfig";

impl KconfigSymbols {
    /// Read `<nano_ros_root>/zephyr/Kconfig`.
    pub fn load(nano_ros_root: &Path) -> Result<Self> {
        let path = nano_ros_root.join(KCONFIG_FILE);
        let text = std::fs::read_to_string(&path).map_err(|e| eyre!("{}: {e}", path.display()))?;
        Ok(Self::parse(&text))
    }

    /// The subset of Kconfig this file uses: `config`/`menuconfig` blocks, a
    /// type line, and `if`/`endif` nesting. A choice member is a `bool`.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut syms = BTreeMap::new();
        let mut ifs: Vec<String> = Vec::new();
        let mut pending: Option<String> = None;
        for raw in text.lines() {
            let line = raw.trim();
            let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let rest = rest.trim();
            match word {
                "config" | "menuconfig" => {
                    pending = Some(rest.to_string());
                    continue;
                }
                "if" => ifs.push(rest.split_whitespace().next().unwrap_or("").to_string()),
                "endif" => {
                    ifs.pop();
                }
                _ => {}
            }
            let Some(name) = pending.as_ref() else {
                continue;
            };
            let ty = match word {
                "bool" | "tristate" | "def_bool" | "def_tristate" => Some(SymType::Bool),
                "int" | "def_int" => Some(SymType::Int),
                "hex" | "def_hex" => Some(SymType::Hex),
                "string" | "def_string" => Some(SymType::String),
                _ => None,
            };
            if let Some(ty) = ty {
                let rmw_guard = ifs
                    .iter()
                    .rev()
                    .find(|c| c.starts_with("NROS_RMW_"))
                    .cloned();
                syms.insert(name.clone(), Symbol { ty, rmw_guard });
                pending = None;
            }
        }
        Self { syms }
    }

    /// The symbol `CONFIG_<name>` names, if Kconfig defines it.
    #[must_use]
    pub fn get(&self, config_symbol: &str) -> Option<&Symbol> {
        self.syms.get(
            config_symbol
                .strip_prefix("CONFIG_")
                .unwrap_or(config_symbol),
        )
    }
}

/// One rendered `CONFIG_<SYM>=<value>` line and the `system.toml` statement it
/// came from (written beside it as a comment).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub symbol: String,
    pub value: String,
    pub from: String,
}

/// The rendering: the fragment's lines, the KNOB values (phase-484 W5b: the
/// prompt-less registry knobs, delivered as Kconfig defaults instead), plus the
/// env rows no Kconfig symbol carries (issue 1712's `--config` file).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rendered {
    pub lines: Vec<Line>,
    pub knobs: Vec<Line>,
    pub cargo_rows: BTreeMap<String, String>,
}

/// The RMW choice symbol an image's `rmw` selects.
///
/// Issue 2372 -- read from the backend's descriptor
/// (`[rmw.zephyr] module_backend`), resolved through `rmws`, never from the
/// name: an out-of-tree backend built over zenoh selects `NROS_RMW_ZENOH`,
/// and a backend that states no Zephyr build is refused naming the line to add.
/// phase-581 W8 (RFC-0140 D6) -- the members are derived
/// (`RmwIndex::zephyr_member_of`): a backend that is its own Zephyr module
/// (`[rmw.zephyr] module`) selects its own member, `NROS_RMW_<TOKEN>`, which
/// [`packages_text`] adds to the choice.
pub fn rmw_symbol(rmws: &RmwIndex, rmw: &str) -> Result<String, String> {
    let resolved = rmws.resolve(rmw).map_err(|e| e.to_string())?;
    // `nros::main!`'s Zephyr arm selects the backend by the image's `rmw`
    // word, and the registry knows a backend by its canonical name only, so
    // an alias would open as "not registered". Refused here, naming the
    // spelling to use.
    if resolved.declared != rmw {
        return Err(format!(
            "`rmw = \"{rmw}\"` is an alias of `{}` -- a Zephyr image names its \
             backend by the canonical name, which is what it is registered and \
             selected under",
            resolved.declared
        ));
    }
    rmws.zephyr_member_of(rmw).map(|m| m.symbol)
}

/// The API choice symbol a package language selects.
#[must_use]
pub fn api_symbol(language: Language) -> &'static str {
    match language {
        Language::Rust => "NROS_RUST_API",
        Language::C => "NROS_C_API",
        Language::Cpp => "NROS_CPP_API",
    }
}

/// The language of the ENTRY a Zephyr package builds — which is what the
/// `CONFIG_NROS_*_API` choice selects (the runtime library the entry links):
/// `Cargo.toml` is a `rust_cargo_application()` entry, Rust; a `CMakeLists.txt`
/// package's entry is the TYPED Zephyr carrier, which is C++ whatever its
/// components are written in (`nano_ros_add_node(... TYPED)` drives them through
/// `ZephyrBoard::run_components`). Measured when this was written: all twelve
/// `examples/zephyr/{c,cpp}/*` leaves, `templates/zephyr-byo` and every C/C++
/// workspace image resolve to `CONFIG_NROS_CPP_API` today — the C leaves state
/// `C_API` and then `CPP_API`, and the choice keeps the last. `None` for a
/// directory with neither file; the caller then states no API row.
#[must_use]
pub fn package_language(dir: &Path) -> Option<Language> {
    if dir.join("Cargo.toml").is_file() {
        Some(Language::Rust)
    } else if dir.join("CMakeLists.txt").is_file() {
        Some(Language::Cpp)
    } else {
        None
    }
}

/// `udp/<host>:<port>` or `<host>:<port>` — the XRCE agent endpoint.
fn xrce_endpoint(locator: &str) -> Result<(String, u16), String> {
    let rest = match locator.split_once('/') {
        Some(("udp" | "udp4", rest)) => rest,
        Some((scheme, _)) => {
            return Err(format!(
                "`locator = \"{locator}\"`: the Zephyr XRCE backend dials a UDP agent, \
                 so the locator is `udp/<host>:<port>` (not `{scheme}/…`)"
            ));
        }
        None => locator,
    };
    let (host, port) = rest
        .rsplit_once(':')
        .ok_or_else(|| format!("`locator = \"{locator}\"`: expected `udp/<host>:<port>`"))?;
    let port = port
        .parse::<u16>()
        .map_err(|_| format!("`locator = \"{locator}\"`: `{port}` is not a port"))?;
    if host.is_empty() {
        return Err(format!("`locator = \"{locator}\"`: no host"));
    }
    Ok((host.to_string(), port))
}

/// `value`, written as a value of type `ty`, or why it cannot be.
fn kconfig_value(ty: SymType, value: &str) -> Result<String, String> {
    let v = value.trim();
    match ty {
        SymType::Bool => match v.to_ascii_lowercase().as_str() {
            "1" | "y" | "yes" | "true" | "on" => Ok("y".to_string()),
            "0" | "n" | "no" | "false" | "off" => Ok("n".to_string()),
            _ => Err("a bool — write \"1\" or \"0\"".to_string()),
        },
        SymType::Int => v
            .parse::<i64>()
            .map(|n| n.to_string())
            .map_err(|_| "an int — write a decimal number".to_string()),
        SymType::Hex => {
            let n = match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
                Some(h) => u64::from_str_radix(h, 16),
                None => v.parse::<u64>(),
            };
            n.map(|n| format!("0x{n:x}"))
                .map_err(|_| "a hex value — write 0x… or a decimal number".to_string())
        }
        SymType::String => Ok(format!(
            "\"{}\"",
            value.replace('\\', "\\\\").replace('"', "\\\"")
        )),
    }
}

/// Render `leaf`'s image. `language` is the package's (see
/// [`package_language`]); `None` states no API row.
#[cfg(test)]
pub fn render(
    leaf: &LeafSystem,
    language: Option<Language>,
    syms: &KconfigSymbols,
    overrides: &BTreeMap<String, String>,
) -> Result<Rendered, String> {
    render_over(
        leaf,
        language,
        syms,
        overrides,
        &crate::cmd::leaf_settings::BoardRung::new(),
        &cargo_nano_ros::rmw_resolver::test_support::in_tree_index(),
        None,
    )
}

/// [`render`] over the image's BOARD rung (issue 2194,
/// [`crate::cmd::leaf_settings::board_rung`] with `Every`): each board knob is
/// a `default` in `Kconfig.from-system-toml` unless the image states the same
/// knob, which wins. Zephyr carries no `NROS_BOARD_TOML`, so this is the one
/// road a board's `[knobs]` takes into a Zephyr image.
pub fn render_over(
    leaf: &LeafSystem,
    language: Option<Language>,
    syms: &KconfigSymbols,
    overrides: &BTreeMap<String, String>,
    board: &crate::cmd::leaf_settings::BoardRung,
    rmws: &RmwIndex,
    pkg: Option<&crate::knob_catalog::Catalog>,
) -> Result<Rendered, String> {
    let origin = leaf.origin_path().display().to_string();
    let image = leaf.image.clone().unwrap_or_default();
    let mut out = Rendered::default();
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let mut push = |out: &mut Rendered, sym: &str, value: String, from: String| {
        let symbol = format!("CONFIG_{sym}");
        if let Some(prev) = seen.get(&symbol) {
            return Err(format!(
                "{origin}: `{from}` and `{prev}` both state {symbol} — say it once"
            ));
        }
        seen.insert(symbol.clone(), from.clone());
        out.lines.push(Line {
            symbol,
            value,
            from,
        });
        Ok(())
    };

    // The RMW choice.
    let rmw_sym = match leaf.rmw.as_deref() {
        Some(rmw) => {
            let sym =
                rmw_symbol(rmws, rmw).map_err(|e| format!("{origin}: [image.{image}] {e}"))?;
            push(&mut out, &sym, "y".to_string(), format!("rmw = \"{rmw}\""))?;
            // Issue 2189 -- zenoh-pico's Zephyr port includes <pthread.h> and
            // types its tasks and mutexes as pthread objects, so a zenoh image
            // needs the POSIX API on every line; on 4.4 it is also what turns
            // on POSIX_SYSTEM_INTERFACES, which the POSIX_PRIORITY_SCHEDULING
            // that NROS_ZENOH_MULTI_THREAD selects depends on there. The
            // `nros-zenoh` snippet states it for an image with no system.toml;
            // this is the same statement for one with. It cannot be a `select`
            // on NROS_RMW_ZENOH: POSIX_API selects POSIX_NETWORKING, and the
            // RMW choice's NROS_RMW_XRCE depends on NET_SOCKETS, which Kconfig
            // refuses as a dependency loop.
            if sym == "NROS_RMW_ZENOH" {
                push(
                    &mut out,
                    "POSIX_API",
                    "y".to_string(),
                    format!("rmw = \"{rmw}\" (zenoh-pico's Zephyr port is pthread-based)"),
                )?;
            }
            // Issue 2354 -- `NROS_RMW_CYCLONEDDS` `depends on NET_SOCKETS &&
            // POSIX_API && CPP`: Cyclone is pthread-based and the backend is
            // C++. Stating the choice alone left it unsatisfiable on an image
            // that is not C++ itself, so Kconfig kept NROS_RMW_ZENOH with a
            // warning and `nros_check_image_agreement` refused the configure
            // (measured: `nros new --board zephyr --lang rust --rmw
            // cyclonedds`). Keyed on the RMW, not the language: a C entry
            // needs it too. NET_SOCKETS is the board's networking, as for XRCE.
            if sym == "NROS_RMW_CYCLONEDDS" {
                let why =
                    format!("rmw = \"{rmw}\" (NROS_RMW_CYCLONEDDS depends on POSIX_API and CPP)");
                push(&mut out, "POSIX_API", "y".to_string(), why.clone())?;
                push(&mut out, "CPP", "y".to_string(), why)?;
            }
            Some(sym)
        }
        None => None,
    };

    // The language API.
    if let Some(lang) = language {
        push(
            &mut out,
            api_symbol(lang),
            "y".to_string(),
            format!("the package's entry is {}", lang.as_str()),
        )?;
        // Issue 2189 -- `NROS_RUST_API` `depends on RUST`, so an image that
        // states it without Zephyr's Rust support did not get it: the choice
        // fell back to `NROS_C_API` with a warning (3.7) or aborted (4.4).
        // The entry being Rust is what requires RUST, so it is stated here.
        if lang == Language::Rust {
            push(
                &mut out,
                "RUST",
                "y".to_string(),
                "the package's entry is rust (NROS_RUST_API depends on RUST)".to_string(),
            )?;
        }
    }

    // The declared capability axes (`[system] features`), the same symbols a
    // generated workspace application sets (issue 1702,
    // `west_app::CAPABILITY_KCONFIG`). A hand-written Zephyr application had
    // no way to state one: phase-518's Nav2 port declared `lifecycle` and
    // linked with `undefined reference to nros_cpp_lifecycle_change_state`.
    // Only a declared axis is stated; an undeclared one keeps its default.
    for (axis, sym) in crate::builder::west_app::CAPABILITY_KCONFIG {
        let on = leaf.features.iter().any(|f| {
            f == axis || (*axis == crate::builder::west_app::PARAM_STORE_AXIS && f == "params")
        });
        let sym = sym.strip_prefix("CONFIG_").unwrap_or(sym);
        if on && syms.get(sym).is_some() {
            push(
                &mut out,
                sym,
                "y".to_string(),
                format!("features = [\"{axis}\"]"),
            )?;
        }
    }

    // Issue 2086 -- a leaf that takes its entities from its census states its
    // parameters there too. The census is a declaration like `features`, so a
    // parameter it recorded sets the store's axis, and with it the heap's
    // default: phase-518's node 1 halted at boot with `HEAP EXHAUSTED` on the
    // 64 KiB default before this row existed. A `features` row already
    // stating the axis wins, and says so once.
    if leaf
        .origin_path()
        .parent()
        .is_some_and(|dir| crate::leaf_census::entity_source(dir, leaf).is_census())
        && !out
            .lines
            .iter()
            .any(|l| l.symbol == "CONFIG_NROS_PARAMS_STORE")
        && syms.get("NROS_PARAMS_STORE").is_some()
        && let Some(dir) = leaf.origin_path().parent()
        && let Some(n) = crate::leaf_entity_env::census_parameter_count(dir)
        && n > 0
    {
        push(
            &mut out,
            "NROS_PARAMS_STORE",
            "y".to_string(),
            format!("its census records {n} parameter(s)"),
        )?;
    }

    // The ROS domain. `leaf_system` already resolved image > `[defaults]` >
    // `[system]`; without this row a stated domain reached no Zephyr image
    // and every one built on the Kconfig default — the D10 promise broken for
    // the one deploy fact that decides who an image can hear.
    if let Some(domain) = leaf.network.domain_id {
        if syms.get("NROS_DOMAIN_ID").is_some() {
            push(
                &mut out,
                "NROS_DOMAIN_ID",
                domain.to_string(),
                format!("domain_id = {domain}"),
            )?;
        } else {
            out.cargo_rows
                .insert("NROS_ENTRY_DOMAIN_ID".to_string(), domain.to_string());
        }
    }

    // The deploy endpoint.
    if let Some(locator) = leaf.network.locator.as_deref() {
        let from = format!("locator = \"{locator}\"");
        match rmw_sym.as_deref() {
            Some("NROS_RMW_XRCE") => {
                let (host, port) =
                    xrce_endpoint(locator).map_err(|e| format!("{origin}: [image.{image}] {e}"))?;
                push(
                    &mut out,
                    "NROS_XRCE_AGENT_ADDR",
                    kconfig_value(SymType::String, &host)?,
                    from.clone(),
                )?;
                push(&mut out, "NROS_XRCE_AGENT_PORT", port.to_string(), from)?;
            }
            Some("NROS_RMW_ZENOH") => {
                push(
                    &mut out,
                    "NROS_LOCATOR",
                    kconfig_value(SymType::String, locator)?,
                    from,
                )?;
            }
            // Cyclone discovers; an image with no RMW names no backend whose
            // endpoint this could be.
            _ => {}
        }
    }

    // `[image.<id>] env` and `[image.<id>.knobs]` (after what the image's
    // `transport` implies). A knob row says which spelling stated it.
    let board_name = leaf.board.as_deref().unwrap_or("");
    let mut knob_from: BTreeMap<String, String> = board
        .iter()
        .map(|(env, (v, k))| {
            (
                env.clone(),
                format!("board `{board_name}` [knobs] {k} = {v}"),
            )
        })
        .collect();
    knob_from.extend(leaf.knobs.iter().filter_map(|(k, v)| {
        nros_zephyr_build::knob_by_image_key(k)
            .map(|r| (r.env.to_string(), format!("knobs {k} = {v}")))
    }));
    let own = crate::cmd::leaf_settings::image_layers(leaf, pkg).map_err(|e| e.to_string())?;
    for (key, value) in
        crate::cmd::leaf_settings::image_layers_over(leaf, board, pkg).map_err(|e| e.to_string())?
    {
        // phase-581 W7 (RFC-0140 D3) -- a zenoh pool the CLI carried from a
        // stated demand. On this road the demand is the Kconfig symbol and the
        // module derives the pool from it (`nros_cargo_build.cmake`, through
        // the same floor), so the carried row would be a second statement.
        if crate::cmd::leaf_settings::is_carried_pool(&key) {
            continue;
        }
        let symbol = nros_zephyr_build::kconfig_key_for(&key);
        let Some(sym) = syms.get(&symbol) else {
            out.cargo_rows.insert(key, value);
            continue;
        };
        let from = knob_from
            .get(&key)
            .cloned()
            .unwrap_or_else(|| format!("env {key} = \"{value}\""));
        if let (Some(guard), Some(chosen)) = (&sym.rmw_guard, rmw_sym.as_deref())
            && guard.as_str() != chosen
        {
            // Issue 2194 — a board states knobs for every RMW its images may
            // pick; one this image's RMW leaves undefined is not this image's.
            if !own.contains_key(&key) {
                continue;
            }
            return Err(format!(
                "{origin}: [image.{image}] `{from}` sets {symbol}, which Kconfig defines \
                 only under `if {guard}`, and this image's rmw selects {chosen} — Zephyr \
                 would refuse the assignment"
            ));
        }
        let v = kconfig_value(sym.ty, &value).map_err(|why| {
            format!(
                "{origin}: [image.{image}] `{from}`: on Zephyr this knob is {symbol}, \
                 {why}"
            )
        })?;
        let bare = symbol
            .strip_prefix("CONFIG_")
            .unwrap_or(&symbol)
            .to_string();
        push(&mut out, &bare, v, from)?;
    }

    // phase-581 W9 (RFC-0140 D7) -- a serial link (the locator's `serial/`
    // scheme, RFC-0109 D6) implies the zenoh serial link, the way
    // `transport_implications` implies the cargo lanes' link knobs. It
    // replaces the board and leaf conf lines that set
    // CONFIG_NROS_ZENOH_LINK_SERIAL, a knob now (prompt-less in a system.toml
    // image). IMPLIES, never forces: an image that states the knob keeps its
    // own value.
    if leaf.network.transport.as_deref() == Some("serial")
        && rmw_sym.as_deref() == Some("NROS_RMW_ZENOH")
        && syms.get("NROS_ZENOH_LINK_SERIAL").is_some()
        && !out
            .lines
            .iter()
            .any(|l| l.symbol == "CONFIG_NROS_ZENOH_LINK_SERIAL")
    {
        push(
            &mut out,
            "NROS_ZENOH_LINK_SERIAL",
            "y".to_string(),
            "the locator's serial link".to_string(),
        )?;
    }

    // phase-484 W5b — a registry KNOB is prompt-less in the module, so a conf
    // assignment of it is a Kconfig error; its value leaves the fragment and
    // becomes a `default` in `Kconfig.from-system-toml` (D2a/D2b). Choices,
    // endpoint and domain stay: a prompt-less choice aborts configure (M1).
    let (knobs, lines): (Vec<Line>, Vec<Line>) = std::mem::take(&mut out.lines)
        .into_iter()
        .partition(|l| nros_zephyr_build::kconfig_knob(&l.symbol).is_some());
    out.lines = lines;
    out.knobs = knobs;

    // `-DNROS_OVERRIDE_<ID>` — a transient value for this build, over the image's.
    for (id, value) in overrides {
        let knob = override_knob(id).ok_or_else(|| {
            format!(
                "-DNROS_OVERRIDE_{id}: no Kconfig knob has the id {id} \
                 (packages/tooling/nros-zephyr-build/knobs.toml, a row with a `type`)"
            )
        })?;
        let symbol = format!("CONFIG_{}", knob.symbol);
        let from = format!("-DNROS_OVERRIDE_{id}={value} on the command line (this build only)");
        if let (Some(guard), Some(chosen)) = (knob.kconfig_if, rmw_sym.as_deref())
            && guard.starts_with("NROS_RMW_")
            && guard != chosen
        {
            return Err(format!(
                "{from}: {symbol} exists only under `if {guard}`, and {origin} \
                 [image.{image}] selects {chosen}"
            ));
        }
        let ty = syms.get(&symbol).map_or(SymType::Int, |s| s.ty);
        // A CHOICE knob's override is a value of it, or refused like any other.
        let row = nros_zephyr_build::knob_row(&format!("NROS_{}", knob.id));
        if let Some(row) = row
            && let Some(why) =
                nros_zephyr_build::choice_refusal(row, &format!("-DNROS_OVERRIDE_{id}"), value)
        {
            return Err(why);
        }
        // Issue 2951 -- a level name overrides as its index, as in the image.
        let named = row.and_then(|r| r.name_index(value)).map(|i| i.to_string());
        let value = named.as_deref().unwrap_or(value);
        let v = kconfig_value(ty, value).map_err(|why| format!("{from}: {symbol} is {why}"))?;
        out.knobs.retain(|l| l.symbol != symbol);
        out.knobs.push(Line {
            symbol,
            value: v,
            from,
        });
    }
    Ok(out)
}

/// The Kconfig knob an override id names: the row that defines the symbol, or
/// any registry row reading it (since phase-581 W7 every row's symbol is its
/// own, so the two are one row; a retired `-DNROS_OVERRIDE_<ID>` is refused by
/// the module hook before this is asked).
fn override_knob(id: &str) -> Option<&'static nros_zephyr_build::KconfigKnob> {
    nros_zephyr_build::kconfig_knob_by_id(id).or_else(|| {
        let row = nros_zephyr_build::knob_row(&format!("NROS_{id}"))?;
        nros_zephyr_build::kconfig_knob(row.kconfig)
    })
}

/// `<build>/nros/Kconfig.from-system-toml` for a project with a `system.toml`
/// (phase-484 W5b, RFC-0103 D2a): EVERY registry knob the module defines,
/// prompt-less, under its module definition's own `if` and `depends on` (M2),
/// with the image's value — or an override's — as a `default`. Sourced before
/// the module's own definitions, so the default wins; with no prompt anywhere
/// a `prj.conf` line or `-DCONFIG_<knob>` is a configure error.
#[must_use]
pub fn defaults_text(leaf: &LeafSystem, r: &Rendered) -> String {
    let origin = leaf.origin_path().display().to_string();
    let image = leaf.image.as_deref().unwrap_or("");
    let mut s = format!(
        "# GENERATED by nros (`ws leaf-system --kconfig-defaults-out`)\n\
         # -- do not edit. Re-rendered on every configure.\n\
         #\n\
         # The nano-ros knobs of {origin} [image.{image}].\n\
         # They have NO prompt, so a prj.conf line or a -DCONFIG_<knob> for one of\n\
         # them is a configure error: state a knob as\n\
         # `[image.{image}.knobs.<group>] <name> = <v>`, or pass\n\
         # -DNROS_OVERRIDE_<ID>=<v> for one build.\n"
    );
    let knobs = nros_zephyr_build::KCONFIG_KNOBS;
    let mut conds: Vec<Option<&str>> = vec![None];
    let mut named: Vec<&str> = knobs.iter().filter_map(|k| k.kconfig_if).collect();
    named.sort_unstable();
    named.dedup();
    conds.extend(named.into_iter().map(Some));
    for cond in conds {
        let group: Vec<_> = knobs.iter().filter(|k| k.kconfig_if == cond).collect();
        if group.is_empty() {
            continue;
        }
        if let Some(c) = cond {
            s.push_str(&format!("\nif {c}\n"));
        }
        for k in group {
            let symbol = format!("CONFIG_{}", k.symbol);
            let stated = r.knobs.iter().find(|l| l.symbol == symbol);
            s.push('\n');
            match stated {
                Some(l) => s.push_str(&format!("# {} ({})\n", l.from, k.id)),
                None => s.push_str(&format!(
                    "# {} not stated: the module default (`knobs {}`, \
                     `-DNROS_OVERRIDE_{}`)\n",
                    k.id,
                    nros_zephyr_build::knob_row(&format!("NROS_{}", k.id))
                        .map_or("<group>.<name>", |r| r.image_key),
                    k.id
                )),
            }
            s.push_str(&format!("config {}\n    {}\n", k.symbol, k.ty));
            for d in k.depends {
                s.push_str(&format!("    depends on {d}\n"));
            }
            if let Some(l) = stated {
                s.push_str(&format!("    default {}\n", l.value));
            }
            // A CHOICE knob's derived member bools: `y` exactly when the
            // value (the image's, else the module default) names the member.
            for m in nros_zephyr_build::member_kconfig(k.id) {
                let value = stated.map(|l| l.value.clone()).or_else(|| {
                    let row = nros_zephyr_build::knob_row(&format!("NROS_{}", k.id))?;
                    match row.default {
                        nros_zephyr_build::KnobDefault::Kconfig(ds) => {
                            ds.last().map(|d| d.value.to_string())
                        }
                        _ => None,
                    }
                });
                let named = value
                    .as_deref()
                    .is_some_and(|v| v.trim_matches('"').split(',').any(|x| x.trim() == m.member));
                s.push_str(&format!(
                    "\n# derived: {} names `{}`\nconfig {}\n    bool\n",
                    k.id, m.member, m.symbol
                ));
                for d in m.depends {
                    s.push_str(&format!("    depends on {d}\n"));
                }
                if named {
                    s.push_str("    default y\n");
                }
            }
        }
        if let Some(c) = cond {
            s.push_str(&format!("\nendif # {c}\n"));
        }
    }
    // phase-593 W1 (RFC-0034 D9) -- a STATED heap size is a fixed arena. With
    // none stated, the arena is the rest of RAM and the size is its floor.
    if let Some(l) = r
        .knobs
        .iter()
        .find(|l| l.symbol == "CONFIG_NROS_MEMORY_HEAP_BYTES")
    {
        s.push_str(&format!(
            "\n# {}: a stated heap size is a fixed arena, not the rest of RAM\n\
             config NROS_MEMORY_HEAP_REST_OF_RAM\n    bool\n    default n\n",
            l.from
        ));
    }
    s.push_str(&can_udp_text(leaf));
    s
}

// RFC-0132, phase-478 I53 amendment (A5).
/// The resolved `[image.<id>.can] driver = "udp"` row as the four symbols the
/// module declares without a prompt (`NROS_CAN_UDP`, `_PEER`, `_PORT`,
/// `_LOCAL_PORT`): their one rendering on the west road, so an `os_config`
/// fragment cannot state them. Empty when the image selects no `udp` backend.
#[must_use]
pub fn can_udp_text(leaf: &LeafSystem) -> String {
    let Some((peer, port, local)) = leaf.network.can.udp_target() else {
        return String::new();
    };
    let image = leaf.image.as_deref().unwrap_or("");
    format!(
        "\n# [image.{image}.can] driver = \"udp\": the CAN frame driver's udp\n\
         # backend, linked in place of can.c; its target is these rows.\n\
         config NROS_CAN_UDP\n    bool\n    default y\n\
         config NROS_CAN_UDP_PEER\n    string\n    default \"{peer}\"\n\
         config NROS_CAN_UDP_PORT\n    int\n    default {port}\n\
         config NROS_CAN_UDP_LOCAL_PORT\n    int\n    default {local}\n"
    )
}

/// `<build>/nros/Kconfig.packages` for a project with a `system.toml`
/// (phase-581 W3, RFC-0140 D5): every typed knob of the out-of-tree packages
/// the image links (`owners`), prompt-less, with the image's
/// `[image.<id>.knobs.<owner>]` value as a `default`, so it lands in
/// `<build>/zephyr/.config` and the build-script ladder's `$DOTCONFIG` rung
/// reads it.
///
/// # Errors
///
/// A stated value that does not fit its knob's type.
///
/// phase-581 W8 (RFC-0140 D6) -- and, when the image's RMW choice member is a
/// backend that is its own Zephyr module (`member`, with a `module_root`), that
/// member of `choice NROS_RMW_BACKEND`: a `choice` block naming the choice
/// joins it (W0's M5, measured on 3.7 and 4.4).
pub fn packages_text(
    leaf: &LeafSystem,
    cat: &crate::knob_catalog::Catalog,
    owners: &[&str],
    member: Option<&cargo_nano_ros::rmw_resolver::ZephyrMember>,
) -> Result<String, String> {
    let mut stated = BTreeMap::new();
    for (key, value) in &leaf.knobs {
        let Some(row) = cat.knob(key).filter(|r| !r.origin.is_compiled()) else {
            continue;
        };
        if !owners.contains(&row.owner()) {
            continue;
        }
        let symbol = row
            .spelling(nros_zephyr_build::RetiredRoad::Kconfig)
            .unwrap_or_default();
        let bare = symbol.strip_prefix("CONFIG_").unwrap_or(symbol).to_string();
        let ty = match row.meta.ty.as_deref() {
            Some("bool") => SymType::Bool,
            Some("hex") => SymType::Hex,
            Some("string") => SymType::String,
            _ => SymType::Int,
        };
        use nros_orchestration_ir::leaf_system::KnobValue;
        let raw = match value {
            KnobValue::Int(n) => n.to_string(),
            KnobValue::Bool(b) => if *b { "1" } else { "0" }.to_string(),
            KnobValue::Str(s) => s.clone(),
        };
        let v = kconfig_value(ty, &raw).map_err(|why| {
            format!(
                "[image.{}.knobs] {key}: on Zephyr this knob is {symbol}, {why}",
                leaf.image.as_deref().unwrap_or("")
            )
        })?;
        stated.insert(bare, v);
    }
    let mut text = crate::knob_catalog::kconfig_packages(cat, owners, &stated);
    if let Some(m) = member
        && let Some(root) = &m.module_root
    {
        text.push_str(&rmw_member_text(m, root));
    }
    Ok(text)
}

/// The `choice NROS_RMW_BACKEND` member of a backend that is its own Zephyr
/// module (phase-581 W8). Prompt-less like every knob: the image's
/// `system.toml` `rmw` selects it, through the fragment's
/// `CONFIG_<member>=y`.
#[must_use]
pub fn rmw_member_text(m: &cargo_nano_ros::rmw_resolver::ZephyrMember, root: &Path) -> String {
    format!(
        "\n# The image's RMW, `{name}`, is its own Zephyr module, which the module\n\
         # hook adds to this build's modules:\n#   {root}\n\
         # This is its member of the module's RMW choice (`[rmw.zephyr] module` in\n\
         # its nros-rmw.toml).\n\
         choice NROS_RMW_BACKEND\n\n\
         config {sym}\n    bool \"{name} (the `{name}` package's own Zephyr module)\"\n\n\
         endchoice\n",
        name = m.name,
        sym = m.symbol,
        root = root.display(),
    )
}

/// The fragment's text, or `None` when there is nothing to state.
#[must_use]
pub fn fragment_text(leaf: &LeafSystem, r: &Rendered) -> Option<String> {
    if r.lines.is_empty() {
        return None;
    }
    let mut s = format!(
        "# GENERATED by nros (`ws leaf-system --kconfig-out`)\n\
         # -- do not edit. Edit the image in {}\n\
         # ([image.{}]); this file is re-rendered on the next configure.\n",
        leaf.origin_path().display(),
        leaf.image.as_deref().unwrap_or("")
    );
    for l in &r.lines {
        s.push_str(&format!("\n# {}\n{}={}\n", l.from, l.symbol, l.value));
    }
    Some(s)
}

/// Write `text` to `out` only when the bytes differ (so an unchanged image
/// leaves no new mtime for Kconfig's dependency edge), or remove a stale file
/// when there is nothing to state. Returns the path when written.
pub fn write_fragment(out: &Path, text: Option<&str>) -> Result<Option<PathBuf>> {
    let Some(body) = text else {
        match std::fs::remove_file(out) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(eyre!("removing stale {}: {e}", out.display())),
        }
        return Ok(None);
    };
    if std::fs::read_to_string(out).ok().as_deref() != Some(body) {
        if let Some(dir) = out.parent() {
            std::fs::create_dir_all(dir).map_err(|e| eyre!("{}: {e}", dir.display()))?;
        }
        std::fs::write(out, body).map_err(|e| eyre!("{}: {e}", out.display()))?;
    }
    Ok(Some(out.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nros_orchestration_ir::leaf_system;

    const KCONFIG: &str = "\
menuconfig NROS
    bool \"nros\"
if NROS
choice NROS_RMW_BACKEND
    prompt \"RMW\"
config NROS_RMW_ZENOH
    bool \"zenoh\"
config NROS_RMW_XRCE
    bool \"xrce\"
endchoice
config NROS_EXECUTOR_MAX_CBS
    int \"cbs\"
    default -1
config NROS_DOMAIN_ID
    int \"domain\"
    default 0
config NROS_LOG_MAX_LEVEL
    int \"ceiling\"
if NROS_RMW_ZENOH
config NROS_ENTITY_MAX_QUERYABLES
    int \"q\"
config NROS_ZENOH_TX_BATCH
    bool \"batch\"
config NROS_LOCATOR
    string \"loc\"
config NROS_ZENOH_LINK_SERIAL
    bool \"serial\"
endif # NROS_RMW_ZENOH
if NROS_RMW_XRCE
config NROS_XRCE_AGENT_ADDR
    string \"addr\"
config NROS_XRCE_AGENT_PORT
    int \"port\"
endif
config NROS_SOME_HEX
    hex \"h\"
config NROS_CAPABILITY_LIFECYCLE
    bool \"lc\"
config NROS_CAPABILITY_PARAM_SERVICES
    bool \"ps\"
config NROS_MEMORY_HEAP_BYTES
    int
endif # NROS
";

    fn leaf(system: &str, extra: &[&str]) -> (tempfile::TempDir, LeafSystem) {
        let td = tempfile::tempdir().unwrap();
        std::fs::write(td.path().join("CMakeLists.txt"), "project(x C)\n").unwrap();
        std::fs::write(td.path().join("system.toml"), system).unwrap();
        for f in extra {
            let p = td.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "").unwrap();
        }
        let l = leaf_system::read(td.path()).unwrap().unwrap();
        (td, l)
    }

    fn rows(r: &Rendered) -> BTreeMap<String, String> {
        r.lines
            .iter()
            .map(|l| (l.symbol.clone(), l.value.clone()))
            .collect()
    }

    fn knob_rows(r: &Rendered) -> BTreeMap<String, String> {
        r.knobs
            .iter()
            .map(|l| (l.symbol.clone(), l.value.clone()))
            .collect()
    }

    #[test]
    fn the_parser_reads_types_and_rmw_guards() {
        let s = KconfigSymbols::parse(KCONFIG);
        assert_eq!(
            s.get("CONFIG_NROS_EXECUTOR_MAX_CBS").unwrap().ty,
            SymType::Int
        );
        assert_eq!(s.get("NROS_RMW_XRCE").unwrap().ty, SymType::Bool);
        assert_eq!(s.get("NROS_SOME_HEX").unwrap().ty, SymType::Hex);
        let q = s.get("NROS_ENTITY_MAX_QUERYABLES").unwrap();
        assert_eq!(q.rmw_guard.as_deref(), Some("NROS_RMW_ZENOH"));
        assert_eq!(
            s.get("NROS_XRCE_AGENT_PORT").unwrap().rmw_guard.as_deref(),
            Some("NROS_RMW_XRCE"),
            "an `endif` with no comment closes the block too"
        );
        assert_eq!(s.get("NROS_SOME_HEX").unwrap().rmw_guard, None);
        assert!(s.get("NROS_NOPE").is_none());
    }

    /// The real module Kconfig parses, and the registry symbols the renderer
    /// names are found — the renderer reads the same file Zephyr does.
    #[test]
    fn the_module_kconfig_defines_the_symbols_the_renderer_names() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap();
        let s = KconfigSymbols::load(root).unwrap();
        for sym in [
            "NROS_RMW_ZENOH",
            "NROS_RMW_XRCE",
            "NROS_RMW_CYCLONEDDS",
            "NROS_C_API",
            "NROS_CPP_API",
            "NROS_RUST_API",
            "NROS_LOCATOR",
            "NROS_XRCE_AGENT_ADDR",
            "NROS_XRCE_AGENT_PORT",
        ] {
            assert!(s.get(sym).is_some(), "{sym} missing from zephyr/Kconfig");
        }
        assert_eq!(
            s.get(&nros_zephyr_build::kconfig_key_for(
                "NROS_ENTITY_MAX_QUERYABLES"
            ))
            .unwrap()
            .rmw_guard
            .as_deref(),
            Some("NROS_RMW_ZENOH")
        );
        assert_eq!(
            s.get("NROS_EXECUTOR_MAX_CBS").unwrap().ty,
            SymType::Int,
            "every registry knob's symbol is CONFIG_ + its env spelling"
        );
    }

    /// phase-518 — a hand-written Zephyr application's `[system] features`
    /// reach the capability symbols a generated one sets, and an undeclared
    /// axis is not stated at all.
    #[test]
    fn declared_features_set_the_capability_symbols() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\nfeatures = [\"lifecycle\"]\n\
             node_interfaces = \"none\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let r = render(&l, Some(Language::Cpp), &syms, &BTreeMap::new()).unwrap();
        // phase-581 W9 -- the capability symbols are registry knobs, so their
        // values are `Kconfig.from-system-toml` defaults, not fragment lines.
        let m = knob_rows(&r);
        assert!(!rows(&r).contains_key("CONFIG_NROS_CAPABILITY_LIFECYCLE"));
        assert_eq!(m["CONFIG_NROS_CAPABILITY_LIFECYCLE"], "y");
        assert!(
            !m.contains_key("CONFIG_NROS_CAPABILITY_PARAM_SERVICES"),
            "an undeclared axis keeps its default: {m:?}"
        );
    }

    /// phase-556 W13 -- an image stating no feature gets the stock parameter
    /// services symbol, the default.
    #[test]
    fn an_image_stating_no_feature_sets_the_stock_parameter_services_symbol() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let r = render(&l, Some(Language::Cpp), &syms, &BTreeMap::new()).unwrap();
        // phase-581 W9 -- a capability symbol is a registry knob, so its value
        // is a `Kconfig.from-system-toml` default, not a fragment line.
        assert!(!rows(&r).contains_key("CONFIG_NROS_CAPABILITY_PARAM_SERVICES"));
        assert_eq!(knob_rows(&r)["CONFIG_NROS_CAPABILITY_PARAM_SERVICES"], "y");
    }

    /// Issue 2354 — a Cyclone image states what `NROS_RMW_CYCLONEDDS` depends
    /// on (`POSIX_API`, `CPP`) whatever the entry's language; a zenoh image
    /// states no CPP row.
    #[test]
    fn a_cyclone_image_states_what_its_rmw_choice_depends_on() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"cyclonedds\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        for lang in [Language::Rust, Language::C, Language::Cpp] {
            let m = rows(&render(&l, Some(lang), &syms, &BTreeMap::new()).unwrap());
            assert_eq!(m["CONFIG_NROS_RMW_CYCLONEDDS"], "y", "{lang:?}");
            assert_eq!(m["CONFIG_POSIX_API"], "y", "{lang:?}: {m:?}");
            assert_eq!(m["CONFIG_CPP"], "y", "{lang:?}: {m:?}");
        }
        let (_d, z) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let m = rows(&render(&z, Some(Language::Rust), &syms, &BTreeMap::new()).unwrap());
        assert!(!m.contains_key("CONFIG_CPP"), "{m:?}");
    }

    /// Issue 2372 — the RMW choice is the descriptor's
    /// `[rmw.zephyr] module_backend`, through the provider scan: an
    /// out-of-tree `acme` built over zenoh selects `NROS_RMW_ZENOH` (and the
    /// POSIX API zenoh-pico needs); one that states no Zephyr build is
    /// refused naming the line to add; an alias is refused naming the
    /// canonical spelling.
    #[test]
    fn the_rmw_choice_is_the_descriptors_module_backend() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"acme\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let render_acme = |rmws: &RmwIndex| {
            render_over(
                &l,
                Some(Language::Rust),
                &syms,
                &BTreeMap::new(),
                &crate::cmd::leaf_settings::BoardRung::new(),
                rmws,
                None,
            )
        };
        // No `[rmw.zephyr]`: refused, naming the key and the vocabulary.
        let ws = tempfile::tempdir().unwrap();
        let acme = cargo_nano_ros::rmw_resolver::test_support::acme_index(ws.path());
        let e = render_acme(&acme).unwrap_err();
        assert!(
            e.contains("module_backend") && e.contains("cyclonedds | xrce | zenoh"),
            "{e}"
        );
        // Stated: the module backend's choice, and what zenoh-pico needs.
        let ws = tempfile::tempdir().unwrap();
        let provider = ws.path().join("src/acme_rmw");
        cargo_nano_ros::rmw_resolver::test_support::write_acme_provider(&provider);
        let descriptor = provider.join("nros-rmw.toml");
        let raw = std::fs::read_to_string(&descriptor).unwrap();
        std::fs::write(
            &descriptor,
            format!("{raw}\n[rmw.zephyr]\nmodule_backend = \"zenoh\"\n"),
        )
        .unwrap();
        let roots = vec![
            cargo_nano_ros::rmw_resolver::test_support::checkout().join("packages/rmw"),
            ws.path().to_path_buf(),
        ];
        let acme = RmwIndex::new(
            cargo_nano_ros::provider_scan::scan_roots(&roots).unwrap(),
            roots,
        );
        let m = rows(&render_acme(&acme).unwrap());
        assert_eq!(m["CONFIG_NROS_RMW_ZENOH"], "y", "{m:?}");
        assert_eq!(m["CONFIG_POSIX_API"], "y", "{m:?}");
        // An in-tree alias is refused, naming the canonical name.
        let (_d, a) = leaf(
            "[system]\nname = \"t\"\nrmw = \"rmw-zenoh\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let e = render(&a, Some(Language::Rust), &syms, &BTreeMap::new()).unwrap_err();
        assert!(e.contains("alias of `zenoh`"), "{e}");
    }

    /// RFC-0071 D18's unit test, as phase-581 W8 (RFC-0140 D6) leaves it: the
    /// members the scan derives for the nano-ros module (the in-tree backends
    /// whose `module_backend` names themselves) are exactly the members
    /// rendered into `zephyr/Kconfig`'s `choice NROS_RMW_BACKEND`, both ways.
    #[test]
    fn the_derived_members_are_the_rendered_choice() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let text = std::fs::read_to_string(root.join("zephyr/Kconfig")).unwrap();
        let start = text
            .find("\nchoice NROS_RMW_BACKEND\n")
            .expect("zephyr/Kconfig declares choice NROS_RMW_BACKEND");
        let body = &text[start..];
        let body = &body[..body.find("\nendchoice").expect("the choice ends")];
        let mut rendered: Vec<&str> = body
            .lines()
            .filter_map(|l| l.strip_prefix("config "))
            .map(str::trim)
            .collect();
        rendered.sort_unstable();
        let derived: Vec<String> = cargo_nano_ros::rmw_resolver::test_support::in_tree_index()
            .zephyr_members()
            .into_iter()
            .map(|m| {
                assert!(m.module_root.is_none(), "{}: in-tree", m.name);
                m.symbol
            })
            .collect();
        let mut derived: Vec<&str> = derived.iter().map(String::as_str).collect();
        derived.sort_unstable();
        assert_eq!(
            rendered, derived,
            "zephyr/Kconfig's choice vs the members the descriptors derive -- run \
             `python3 scripts/gen-rmw-choice.py`"
        );
        assert!(!derived.is_empty());
    }

    /// phase-581 W8 -- a backend that is its own Zephyr module selects its own
    /// member, and `Kconfig.packages` adds that member to the choice.
    #[test]
    fn a_zephyr_module_backend_is_its_own_member() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let ws = tempfile::tempdir().unwrap();
        cargo_nano_ros::rmw_resolver::test_support::write_zephyr_module_provider(
            &ws.path().join("src/stub_rmw"),
        );
        let roots = vec![
            cargo_nano_ros::rmw_resolver::test_support::checkout().join("packages/rmw"),
            ws.path().to_path_buf(),
        ];
        let idx = RmwIndex::new(
            cargo_nano_ros::provider_scan::scan_roots(&roots).unwrap(),
            roots,
        );
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"stub\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let r = render_over(
            &l,
            Some(Language::Rust),
            &syms,
            &BTreeMap::new(),
            &crate::cmd::leaf_settings::BoardRung::new(),
            &idx,
            None,
        )
        .unwrap();
        let m = rows(&r);
        assert_eq!(m["CONFIG_NROS_RMW_STUB"], "y", "{m:?}");
        assert!(!m.contains_key("CONFIG_NROS_RMW_ZENOH"), "{m:?}");
        let member = idx.zephyr_member_of("stub").unwrap();
        let text = packages_text(
            &l,
            &crate::knob_catalog::Catalog::core(),
            &[],
            Some(&member),
        )
        .unwrap();
        assert!(
            text.contains("choice NROS_RMW_BACKEND\n\nconfig NROS_RMW_STUB\n    bool"),
            "{text}"
        );
        // An in-tree member adds nothing: the module's own Kconfig has it.
        let z = idx.zephyr_member_of("zenoh").unwrap();
        let text = packages_text(&l, &crate::knob_catalog::Catalog::core(), &[], Some(&z)).unwrap();
        assert!(!text.contains("choice NROS_RMW_BACKEND"), "{text}");
    }

    /// Issue 2189 — a Rust entry states RUST beside `NROS_RUST_API`, which
    /// depends on it; a C/C++ entry states no RUST row.
    #[test]
    fn a_rust_entry_states_the_rust_support_its_api_depends_on() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let m = rows(&render(&l, Some(Language::Rust), &syms, &BTreeMap::new()).unwrap());
        assert_eq!(m["CONFIG_NROS_RUST_API"], "y");
        assert_eq!(m["CONFIG_RUST"], "y");
        assert_eq!(
            m["CONFIG_POSIX_API"], "y",
            "a zenoh image states the POSIX API"
        );
        for lang in [Language::C, Language::Cpp] {
            let m = rows(&render(&l, Some(lang), &syms, &BTreeMap::new()).unwrap());
            assert!(!m.contains_key("CONFIG_RUST"), "{lang:?}: {m:?}");
        }
    }

    /// phase-593 W1 (RFC-0034 D9) -- a stated heap size turns the
    /// rest-of-RAM arena off; with none stated the module default stands.
    #[test]
    fn a_stated_heap_is_a_fixed_arena_and_an_unstated_one_is_not() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let off = "config NROS_MEMORY_HEAP_REST_OF_RAM\n    bool\n    default n\n";
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n\
             [image.zephyr]\nboard = \"zephyr\"\n\
             knobs = { memory = { heap_bytes = 98304 } }\n",
            &[],
        );
        let r = render(&l, Some(Language::Rust), &syms, &BTreeMap::new()).unwrap();
        assert!(
            defaults_text(&l, &r).contains(off),
            "{}",
            defaults_text(&l, &r)
        );
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let r = render(&l, Some(Language::Rust), &syms, &BTreeMap::new()).unwrap();
        assert!(!defaults_text(&l, &r).contains("NROS_MEMORY_HEAP_REST_OF_RAM"));
    }

    /// Each row kind: RMW, language API, endpoint, a paired env row (different
    /// words), a derived-identical env row, a bool conversion, and a row with
    /// no Kconfig symbol, which goes to the cargo rows instead.
    #[test]
    fn every_row_kind_renders() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n\
             [image.zephyr]\nboard = \"zephyr\"\nlocator = \"tcp/10.0.2.2:7447\"\n\
             env = { APP_GREETING = \"hello\" }\n\
             knobs = { executor = { max_cbs = 13 }, entity = { max_queryables = 9 }, \
             zenoh = { tx_batch = true } }\n",
            &[],
        );
        let r = render(&l, Some(Language::C), &syms, &BTreeMap::new()).unwrap();
        let m = rows(&r);
        assert_eq!(m["CONFIG_NROS_RMW_ZENOH"], "y");
        assert_eq!(m["CONFIG_NROS_C_API"], "y");
        assert_eq!(m["CONFIG_NROS_LOCATOR"], "\"tcp/10.0.2.2:7447\"");
        // phase-484 W5b — registry knobs leave the fragment for the defaults file.
        let k = knob_rows(&r);
        assert!(!m.contains_key("CONFIG_NROS_EXECUTOR_MAX_CBS"), "{m:?}");
        assert_eq!(k["CONFIG_NROS_EXECUTOR_MAX_CBS"], "13");
        assert_eq!(
            k["CONFIG_NROS_ENTITY_MAX_QUERYABLES"], "9",
            "the demand is a Kconfig knob"
        );
        assert_eq!(k["CONFIG_NROS_ZENOH_TX_BATCH"], "y", "a bool takes y/n");
        assert!(!m.contains_key("CONFIG_APP_GREETING"));
        assert_eq!(
            r.cargo_rows,
            BTreeMap::from([("APP_GREETING".to_string(), "hello".to_string())]),
            "no Kconfig symbol: the --config file carries it"
        );
        let text = fragment_text(&l, &r).unwrap();
        assert!(!text.contains("NROS_EXECUTOR_MAX_CBS"), "{text}");
        assert!(
            text.contains("# rmw = \"zenoh\"\nCONFIG_NROS_RMW_ZENOH=y\n"),
            "{text}"
        );
        let d = defaults_text(&l, &r);
        assert!(
            d.contains(
                "# knobs executor.max_cbs = 13 (EXECUTOR_MAX_CBS)\n\
                 config NROS_EXECUTOR_MAX_CBS\n    int\n    default 13\n"
            ),
            "{d}"
        );
        // M2: a guarded knob's default sits under the module's own `if`, and a
        // `depends on` is repeated, so neither widens the symbol's dependency.
        let zenoh = &d[d.find("if NROS_RMW_ZENOH\n").expect("an RMW_ZENOH block")..];
        let zenoh = &zenoh[..zenoh.find("endif # NROS_RMW_ZENOH").unwrap()];
        assert!(
            zenoh.contains("config NROS_ENTITY_MAX_QUERYABLES\n    int\n    default 9\n"),
            "{d}"
        );
        assert!(
            zenoh.contains(
                "config NROS_ZENOH_TX_BATCH_FLUSH_MS\n    int\n    depends on NROS_ZENOH_TX_BATCH\n"
            ),
            "{d}"
        );
        // Every module knob is defined, stated or not, and none has a prompt.
        for k in nros_zephyr_build::KCONFIG_KNOBS {
            assert!(
                d.contains(&format!("config {}\n", k.symbol)),
                "{}",
                k.symbol
            );
        }
        assert!(
            !d.contains("    int \"") && !d.contains("    bool \""),
            "{d}"
        );
    }

    /// `-DNROS_OVERRIDE_<ID>` replaces the image's value, is refused for an id
    /// with no Kconfig knob, and for a knob the image's RMW leaves undefined.
    #[test]
    fn an_override_wins_and_is_refused_where_it_cannot_land() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.zephyr]\nboard = \"zephyr\"\n\
             knobs = { executor = { max_cbs = 13 } }\n",
            &[],
        );
        let o = |kv: &[(&str, &str)]| -> BTreeMap<String, String> {
            kv.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let r = render(
            &l,
            None,
            &syms,
            &o(&[("EXECUTOR_MAX_CBS", "21"), ("ENTITY_MAX_QUERYABLES", "3")]),
        )
        .unwrap();
        let k = knob_rows(&r);
        assert_eq!(k["CONFIG_NROS_EXECUTOR_MAX_CBS"], "21", "the override wins");
        assert_eq!(
            k["CONFIG_NROS_ENTITY_MAX_QUERYABLES"], "3",
            "the id names its row and its symbol"
        );
        let d = defaults_text(&l, &r);
        assert!(
            d.contains("-DNROS_OVERRIDE_EXECUTOR_MAX_CBS=21 on the command line"),
            "{d}"
        );

        let e = render(&l, None, &syms, &o(&[("NOPE", "1")])).unwrap_err();
        assert!(e.contains("no Kconfig knob has the id NOPE"), "{e}");

        let (_d, x) = leaf(
            "[system]\nname = \"t\"\nrmw = \"xrce\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let e = render(&x, None, &syms, &o(&[("ENTITY_MAX_QUERYABLES", "3")])).unwrap_err();
        assert!(e.contains("if NROS_RMW_ZENOH"), "{e}");
    }

    /// A CHOICE knob (`enum` / `enum_list`) on the system.toml road: a value
    /// outside its members is refused naming the `system.toml` key, from the
    /// image's table and from an override alike (negative controls); an
    /// accepted list becomes a Kconfig string, and its derived member bool is
    /// stated exactly when the list names the member.
    #[test]
    fn a_choice_knob_is_checked_and_states_its_member_bools() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap();
        let syms = KconfigSymbols::load(root).unwrap();
        let sys = |source: &str| {
            format!(
                "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.zephyr]\nboard = \"zephyr\"\n\
                 knobs = {{ clock = {{ source = \"{source}\" }} }}\n"
            )
        };
        let (_d, l) = leaf(&sys("sntp,platform"), &[]);
        let r = render(&l, None, &syms, &BTreeMap::new()).unwrap();
        assert_eq!(
            knob_rows(&r)["CONFIG_NROS_CLOCK_SOURCE"],
            "\"sntp,platform\""
        );
        let d = defaults_text(&l, &r);
        assert!(
            d.contains("config NROS_CLOCK_SOURCE_HAS_SNTP\n    bool\n    depends on NETWORKING\n    default y\n"),
            "{d}"
        );
        for bad in ["gps", "sntp,sntp", ""] {
            let (_d, l) = leaf(&sys(bad), &[]);
            let e = render(&l, None, &syms, &BTreeMap::new()).unwrap_err();
            assert!(
                e.contains("clock.source takes an ordered list"),
                "{bad:?}: {e}"
            );
        }
        // Not stated: the module default (`platform`) names no sntp.
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let r = render(&l, None, &syms, &BTreeMap::new()).unwrap();
        let d = defaults_text(&l, &r);
        assert!(
            d.contains("config NROS_CLOCK_SOURCE_HAS_SNTP\n    bool\n    depends on NETWORKING\n")
                && !d.contains(
                    "NROS_CLOCK_SOURCE_HAS_SNTP\n    bool\n    depends on NETWORKING\n    default y"
                ),
            "{d}"
        );
        let o: BTreeMap<String, String> =
            [("CLOCK_UPGRADE".to_string(), "sometimes".to_string())].into();
        let e = render(&l, None, &syms, &o).unwrap_err();
        assert!(
            e.contains("-DNROS_OVERRIDE_CLOCK_UPGRADE = \"sometimes\" is refused")
                && e.contains("clock.upgrade takes one of: never, monotonic"),
            "{e}"
        );
    }

    /// phase-581 W9 -- a `serial/...` locator (the image's link, RFC-0109 D6)
    /// implies the zenoh serial link (a knob, so a default); a TCP image
    /// leaves it unset.
    #[test]
    fn a_serial_transport_implies_the_zenoh_serial_link() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\n\n[image.zephyr]\nboard = \"zephyr\"\nrmw = \"zenoh\"\n\
             locator = \"serial/uart@40005000#baudrate=115200\"\n",
            &[],
        );
        let r = render(&l, None, &syms, &BTreeMap::new()).unwrap();
        assert_eq!(knob_rows(&r)["CONFIG_NROS_ZENOH_LINK_SERIAL"], "y");
        assert!(!rows(&r).contains_key("CONFIG_NROS_ZENOH_LINK_SERIAL"));

        let (_d, l) = leaf(
            "[system]\nname = \"t\"\n\n[image.zephyr]\nboard = \"zephyr\"\nrmw = \"zenoh\"\n",
            &[],
        );
        let r = render(&l, None, &syms, &BTreeMap::new()).unwrap();
        assert!(!knob_rows(&r).contains_key("CONFIG_NROS_ZENOH_LINK_SERIAL"));
    }

    #[test]
    fn an_xrce_locator_becomes_the_agent_endpoint() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\n\n[image.zephyr]\nboard = \"zephyr\"\nrmw = \"xrce\"\n\
             locator = \"udp/192.0.2.7:8888\"\n",
            &[],
        );
        let r = render(&l, None, &syms, &BTreeMap::new()).unwrap();
        let m = rows(&r);
        assert_eq!(m["CONFIG_NROS_RMW_XRCE"], "y");
        // phase-581 W9 -- the agent pair is the xrce package's knobs, so the
        // locator renders them as defaults.
        let k = knob_rows(&r);
        assert_eq!(k["CONFIG_NROS_XRCE_AGENT_ADDR"], "\"192.0.2.7\"");
        assert_eq!(k["CONFIG_NROS_XRCE_AGENT_PORT"], "8888");
        assert!(!m.contains_key("CONFIG_NROS_LOCATOR"));
        assert!(
            !m.keys().any(|k| k.ends_with("_API")),
            "no language, no row"
        );

        let (_d, bad) = leaf(
            "[system]\nname = \"t\"\n\n[image.zephyr]\nboard = \"zephyr\"\nrmw = \"xrce\"\n\
             locator = \"tcp/1.2.3.4:7447\"\n",
            &[],
        );
        let e = render(&bad, None, &syms, &BTreeMap::new()).unwrap_err();
        assert!(e.contains("udp/<host>:<port>"), "{e}");
    }

    /// The image's domain reaches `CONFIG_NROS_DOMAIN_ID`, resolved image over
    /// `[system]`, and an `env` row stating it too is refused as a second source.
    #[test]
    fn the_domain_id_becomes_the_kconfig_domain() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 3\n\n\
             [image.zephyr]\nboard = \"zephyr\"\ndomain_id = 7\n",
            &[],
        );
        let m = rows(&render(&l, None, &syms, &BTreeMap::new()).unwrap());
        assert_eq!(m["CONFIG_NROS_DOMAIN_ID"], "7", "the image's own wins");

        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 3\n\n\
             [image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let m = rows(&render(&l, None, &syms, &BTreeMap::new()).unwrap());
        assert_eq!(m["CONFIG_NROS_DOMAIN_ID"], "3", "else the system's");

        let (_d, twice) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 3\n\n\
             [image.zephyr]\nboard = \"zephyr\"\nenv = { NROS_DOMAIN_ID = \"9\" }\n",
            &[],
        );
        // phase-581 W6 -- `NROS_DOMAIN_ID` is no build variable any more: an
        // `[image] env` row naming it is refused, naming the statement.
        let e = render(&twice, None, &syms, &BTreeMap::new()).unwrap_err();
        assert!(
            e.contains("NROS_DOMAIN_ID is retired at build time") && e.contains("`domain_id`"),
            "{e}"
        );
    }

    /// Issue 2951 -- `log.max_level` written as a level NAME (the registry
    /// row's `names`, any case) renders as its index, as a number does; a
    /// name the row does not list is still refused, naming the list.
    #[test]
    fn a_log_level_name_renders_as_its_index() {
        let syms = KconfigSymbols::parse(KCONFIG);
        for (written, want) in [("\"info\"", "2"), ("\"WARN\"", "3"), ("2", "2")] {
            let (_d, l) = leaf(
                &format!(
                    "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n\
                     [image.zephyr]\nboard = \"zephyr\"\n\
                     knobs = {{ log = {{ max_level = {written} }} }}\n"
                ),
                &[],
            );
            let r = render(&l, None, &syms, &BTreeMap::new()).unwrap();
            assert_eq!(
                knob_rows(&r)["CONFIG_NROS_LOG_MAX_LEVEL"],
                want,
                "log.max_level = {written}"
            );
        }
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.zephyr]\nboard = \"zephyr\"\n\
             knobs = { log = { max_level = \"loud\" } }\n",
            &[],
        );
        let e = render(&l, None, &syms, &BTreeMap::new()).unwrap_err();
        assert!(e.contains("an integer or one of trace/"), "{e}");

        // `-DNROS_OVERRIDE_LOG_MAX_LEVEL=error` (this build only) too.
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let over = BTreeMap::from([("LOG_MAX_LEVEL".to_string(), "error".to_string())]);
        let r = render(&l, None, &syms, &over).unwrap();
        assert_eq!(knob_rows(&r)["CONFIG_NROS_LOG_MAX_LEVEL"], "4");
    }

    /// The refusals name the row: a value the symbol's type cannot hold, a
    /// symbol another RMW's `if` guards, and one symbol stated twice.
    #[test]
    fn a_row_zephyr_would_refuse_is_refused_by_name() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"zenoh\"\n\n[image.zephyr]\nboard = \"zephyr\"\n\
             env = { NROS_SOME_HEX = \"zz\" }\n",
            &[],
        );
        let e = render(&l, None, &syms, &BTreeMap::new()).unwrap_err();
        assert!(
            e.contains("NROS_SOME_HEX = \"zz\"") && e.contains("a hex value"),
            "{e}"
        );

        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"xrce\"\n\n[image.zephyr]\nboard = \"zephyr\"\n\
             knobs = { entity = { max_queryables = 4 } }\n",
            &[],
        );
        let e = render(&l, None, &syms, &BTreeMap::new()).unwrap_err();
        assert!(
            e.contains("if NROS_RMW_ZENOH") && e.contains("NROS_RMW_XRCE"),
            "{e}"
        );

        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"xrce\"\n\n[image.zephyr]\nboard = \"zephyr\"\n\
             locator = \"udp/1.2.3.4:2018\"\nenv = { NROS_XRCE_AGENT_PORT = \"9\" }\n",
            &[],
        );
        let e = render(&l, None, &syms, &BTreeMap::new()).unwrap_err();
        // phase-581 W9 -- the port is a registry knob, so an `env` row naming
        // it is refused before it can collide with the locator's rendering.
        assert!(e.contains("knobs.xrce] agent_port"), "{e}");

        let (_d, l) = leaf(
            "[system]\nname = \"t\"\nrmw = \"fastdds\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        // Issue 2372 — resolved through the provider scan, so an RMW nothing
        // provides is refused naming the search.
        let e = render(&l, None, &syms, &BTreeMap::new()).unwrap_err();
        assert!(e.contains("fastdds") && e.contains("searched"), "{e}");
    }

    /// The empty case: an image that states nothing (and opts out of the
    /// stock node interfaces, which the default would state) renders nothing,
    /// and a stale fragment is removed; an unchanged fragment keeps its mtime.
    #[test]
    fn an_image_stating_nothing_writes_no_fragment() {
        let syms = KconfigSymbols::parse(KCONFIG);
        let (d, l) = leaf(
            "[system]\nname = \"t\"\nnode_interfaces = \"none\"\n\n[image.zephyr]\nboard = \"zephyr\"\n",
            &[],
        );
        let r = render(&l, None, &syms, &BTreeMap::new()).unwrap();
        assert_eq!(r, Rendered::default());
        assert_eq!(fragment_text(&l, &r), None);
        let out = d.path().join("b/nros/zephyr.conf");
        assert_eq!(
            write_fragment(&out, Some("X=1\n")).unwrap().as_deref(),
            Some(out.as_path())
        );
        let before = std::fs::metadata(&out).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_fragment(&out, Some("X=1\n")).unwrap();
        assert_eq!(std::fs::metadata(&out).unwrap().modified().unwrap(), before);
        assert_eq!(write_fragment(&out, None).unwrap(), None);
        assert!(!out.exists());
    }

    #[test]
    fn the_entry_language_comes_from_the_package_shape() {
        let (d, _) = leaf(
            "[system]\nname=\"t\"\n[image.z]\nboard=\"zephyr\"\n",
            &["src/a.c"],
        );
        assert_eq!(
            package_language(d.path()),
            Some(Language::Cpp),
            "a C leaf's Zephyr entry is the TYPED C++ carrier"
        );
        let (d, _) = leaf(
            "[system]\nname=\"t\"\n[image.z]\nboard=\"zephyr\"\n",
            &["Cargo.toml"],
        );
        assert_eq!(package_language(d.path()), Some(Language::Rust));
        let td = tempfile::tempdir().unwrap();
        assert_eq!(package_language(td.path()), None);
    }
}
