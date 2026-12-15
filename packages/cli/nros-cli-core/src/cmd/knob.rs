//! `nros knob list|show` — the build-time knobs a project can state, and how
//! (RFC-0133, phase-569 W2).
//!
//! Every fact comes from the knob registry (`knobs.toml`, compiled into
//! `nros_zephyr_build::KNOBS`), never from a table here:
//!
//! - which knobs a user states, and where: the row's `class` and its derived
//!   `surface` (`[image.<id>.knobs.<group>] <name>`);
//! - the default: the Kconfig definition's `default` lines, kept with their
//!   conditions, or the platform/board ladder's builtin, which only a
//!   resolved platform can answer (`--platform`);
//! - the values: the Kconfig type, range and names;
//! - the words: the row's `prompt` and `help`.
//!
//! Neither verb's TEXT prints an env spelling, a Kconfig symbol or a `-D`
//! define: those carry a decision between build layers and are never where a
//! user makes it (RFC-0133, "one field says which spellings are user surface").
//! Their `--json` carries the env spelling and the Kconfig symbol anyway, for a
//! TOOL that maps a knob to the symbol a build defines; the SDK root's
//! `data/knobs.json` is the same mapping as a file, generated with the registry.
//!
//! phase-581 W3 (RFC-0140 D5): both verbs read the MERGED catalog of the
//! workspace (`--workspace`, default the current directory): core's rows and
//! the in-tree packages' from the compiled table, and every out-of-tree
//! package's `nros-knobs.toml` the provider scan finds, each with the package
//! that declared it and the root it was found in. `nros knob render --kconfig
//! <package>` writes a package's own Zephyr module `Kconfig` from its rows, for
//! a package that is its own Zephyr module (a guest has no `nros configure`).

use std::path::PathBuf;

use clap::{Args as ClapArgs, Subcommand};
use eyre::{Result, eyre};
use nros_zephyr_build::{
    KNOBS, KnobClass, KnobDefault, KnobRow, KnobScope, KnobValues, RetiredRoad,
};

use crate::knob_catalog::{Catalog, Origin, Row, RowKind};
use serde::Serialize;

use crate::cmd::{
    config::{ExplainArgs, Ladder, resolve_ladder},
    frame::{self, Table},
};

/// The `--json` schema names (RFC-0133 D1). Adding a key keeps the version;
/// removing or renaming one is a new version.
pub const LIST_SCHEMA: &str = "nros.knob.list.v1";
pub const SHOW_SCHEMA: &str = "nros.knob.show.v1";

#[derive(Debug, Subcommand)]
pub enum Args {
    /// List every knob a project can state: its name, scope, default and
    /// what it is for
    List(ListArgs),
    /// Show one knob: where to state it, the values it takes, its default and
    /// its help
    Show(ShowArgs),
    /// Render a package's rows as a view it commits: `--kconfig`, the Kconfig
    /// of a package that is its own Zephyr module
    Render(RenderArgs),
}

#[derive(Debug, ClapArgs)]
pub struct RenderArgs {
    /// The package: a directory holding its `nros-knobs.toml`, or its
    /// `package.xml` name in the workspace's provider scan
    #[arg(long, value_name = "PACKAGE")]
    pub kconfig: String,
    /// The workspace whose packages are searched (default: the current directory)
    #[arg(long, value_name = "DIR")]
    pub workspace: Option<PathBuf>,
    /// Write here instead of stdout
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,
}

#[derive(Debug, ClapArgs)]
pub struct ListArgs {
    /// Print one JSON object instead of a table
    #[arg(long)]
    pub json: bool,
    /// Resolve each knob's value for this platform, and say which rung of the
    /// platform/board ladder set it (`builtin`, `platform`, `board`, `env`).
    /// A knob that ladder does not resolve shows its default, set by `-`

    #[arg(long, value_name = "PLATFORM")]
    pub platform: Option<String>,
    /// With `--platform`: the board's `nros-board.toml`, for its rung
    #[arg(long, value_name = "FILE", requires = "platform")]
    pub board_toml: Option<PathBuf>,
    /// The workspace whose packages are searched for their knobs (and, with
    /// `--platform`, its platform packages). Default: the current directory
    #[arg(long, value_name = "DIR")]
    pub workspace: Option<PathBuf>,
    /// Every knob, not only the ones a project states: also those a build
    /// derives or carries, and the retired ones
    #[arg(long)]
    pub all: bool,
}

#[derive(Debug, ClapArgs)]
pub struct ShowArgs {
    /// The knob, as `nros knob list` names it (e.g. `net.max_sockets`)
    #[arg(add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::knobs))]
    pub name: String,
    /// Print one JSON object instead of text
    #[arg(long)]
    pub json: bool,
    /// The workspace whose packages are searched for their knobs (default: the
    /// current directory)
    #[arg(long, value_name = "DIR")]
    pub workspace: Option<PathBuf>,
}

/// One knob, as `list` and `show` report it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct KnobItem {
    /// `<group>.<name>`, the key under `[image.<id>.knobs]`.
    pub name: String,
    /// The `<group>` of [`Self::name`]: the table under `[image.<id>.knobs]`.
    pub table: String,
    /// The `<name>` of [`Self::name`]: the field in that table.
    pub field: String,
    /// The registry id, `name` upper-cased with `.` read as `_`.
    pub id: String,
    /// The environment variable a build reads it from.
    pub env: Option<String>,
    /// The Zephyr Kconfig symbol, for a knob the Zephyr module defines.
    pub kconfig: Option<String>,
    /// The Kconfig type (`bool`, `int`, `hex`, `string`, `enum`,
    /// `enum_list`); `None` for a knob with no Kconfig definition.
    #[serde(rename = "type")]
    pub ty: Option<String>,
    /// The unit an integer value is in (`ms`, `us`, `s`, `bytes`, `count`);
    /// `None` for a value that is not a quantity.
    pub unit: Option<String>,
    /// `image`, `board` or `platform`: what the value describes.
    pub scope: &'static str,
    /// `public`, `carrier`, `internal` or `retired`.
    pub class: &'static str,
    /// Where a project states it; `None` unless public.
    pub surface: Option<String>,
    /// Where a board's or platform's `[knobs]` table states it, if it can.
    pub board_key: Option<&'static str>,
    /// The values it takes, in words.
    pub values: String,
    /// The default.
    pub default: DefaultItem,
    /// One line on what it is for.
    pub summary: String,
    /// The full help text, where the registry has one, with every knob's
    /// carrier spelling replaced by its name.
    pub help: Option<String>,
    /// For a non-public knob: why it is not set directly.
    pub note: Option<String>,
    /// With `--platform`: the resolved value and the rung that set it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<Resolved>,
    /// The package that declared it (`package.xml` name); `None` for core.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// Where that package was found: `built in` for an in-tree package, else
    /// the provider scan's root.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

/// Where a knob's default comes from.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum DefaultItem {
    /// Fixed values, the first whose condition holds; the last has none.
    Stated { choices: Vec<Choice> },
    /// The platform/board ladder's builtin: `nros knob list --platform P`.
    Ladder,
    /// Chosen by the code that reads it.
    Build,
}

/// One default, and the image it applies to.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    /// In words; `None` for the fallback.
    pub when: Option<String>,
}

/// A ladder value for one platform.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Resolved {
    pub value: String,
    /// `builtin`, `platform`, `board` or `env`.
    pub set_by: &'static str,
}

pub fn run(args: Args) -> Result<()> {
    match args {
        Args::List(a) => list(a),
        Args::Show(a) => show(a),
        Args::Render(a) => render(a),
    }
}

/// The merged catalog of `workspace` (default: the current directory): the
/// provider scan `nros configure` runs, memoised in `build/nros/providers.json`.
pub fn workspace_catalog(workspace: Option<&std::path::Path>) -> Result<Catalog> {
    let ws = match workspace {
        Some(w) => w.to_path_buf(),
        // Issue 3002: the workspace the current directory is in, or none --
        // never the current directory itself, which from `/tmp` or `$HOME`
        // walked every package left there.
        None => {
            let cwd = std::env::current_dir()?;
            match crate::cmd::image_facts::enclosing_workspace(&cwd) {
                Some(ws) => ws,
                None => {
                    let path = crate::cmd::ws::provider_search_path_without_sources(&cwd);
                    let scan = cargo_nano_ros::provider_scan::scan_search_path(&path)?;
                    return crate::knob_catalog::build_workspace(&scan.providers, Some(&scan));
                }
            }
        }
    };
    let ws = ws.canonicalize().unwrap_or(ws);
    let scan = crate::cmd::ws::sync_provider_scan(&ws, &[], None)?;
    crate::knob_catalog::build_workspace(&scan.providers, Some(&scan))
}

/// The knobs of out-of-tree packages a user states, as items, sorted by name.
pub fn package_items(cat: &Catalog) -> Vec<KnobItem> {
    package_items_of(cat, false)
}

/// [`package_items`], or with `all` every knob row the packages declare.
fn package_items_of(cat: &Catalog, all: bool) -> Vec<KnobItem> {
    let mut items: Vec<KnobItem> = cat
        .package_rows()
        .filter(|r| r.kind == RowKind::Knob)
        .filter(|r| all || matches!(r.meta.class.as_deref(), None | Some("public")))
        .map(package_item)
        .collect();
    items.sort_by(|a, b| a.name.cmp(&b.name));
    items
}

/// A Kconfig `default` that names another symbol (`NROS_DOMAIN_ID`) rather
/// than a literal (`8`, `0x10`).
fn is_kconfig_symbol(v: &str) -> bool {
    v.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && v.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// An out-of-tree package's knob as an item: everything comes from its row.
pub fn package_item(r: &Row) -> KnobItem {
    let (group, name) = r.name.rsplit_once('.').unwrap_or(("", &r.name));
    let values = match (r.meta.ty.as_deref(), r.meta.range) {
        (Some("bool"), _) => "true or false".to_string(),
        (Some("int"), Some((lo, hi))) => format!("an integer from {lo} to {hi}"),
        (Some("int"), None) => "an integer".to_string(),
        (Some("hex"), _) => "a hex integer".to_string(),
        (Some("string"), _) => "a string".to_string(),
        _ => "an integer (not checked before the build)".to_string(),
    };
    let default = match &r.meta.default {
        Some(v) => DefaultItem::Stated {
            choices: vec![Choice {
                value: match (r.meta.ty.as_deref(), v.as_str()) {
                    (Some("bool"), "y") => "true".to_string(),
                    (Some("bool"), "n") => "false".to_string(),
                    // `default NROS_DOMAIN_ID` names another Kconfig symbol,
                    // not a value; printed bare it reads as an env spelling.
                    (Some("int" | "hex"), sym) if is_kconfig_symbol(sym) => {
                        format!("CONFIG_{sym}")
                    }
                    _ => v.clone(),
                },
                when: None,
            }],
        },
        None => DefaultItem::Build,
    };
    let (package, root) = match &r.origin {
        Origin::Package { package, root, .. } => (
            Some(package.clone()),
            Some(root.clone().unwrap_or_else(|| "built in".to_string())),
        ),
        Origin::Core => (None, None),
    };
    let spelling = |road: RetiredRoad| {
        r.spellings
            .iter()
            .find(|(rd, _)| *rd == road)
            .map(|(_, s)| s.clone())
    };
    let ty = r.meta.ty.clone();
    KnobItem {
        unit: r.meta.unit.clone(),
        name: r.name.clone(),
        table: group.to_string(),
        field: name.to_string(),
        id: crate::knob_catalog::derive_id(&r.name),
        env: spelling(RetiredRoad::Env),
        kconfig: ty.as_ref().and(spelling(RetiredRoad::Kconfig)),
        ty,
        scope: match r.meta.scope.as_deref() {
            Some("board") => "board",
            Some("platform") => "platform",
            _ => "image",
        },
        class: match r.meta.class.as_deref() {
            Some("carrier") => "carrier",
            Some("internal") => "internal",
            Some("retired") => "retired",
            _ => "public",
        },
        surface: Some(format!("[image.<id>.knobs.{group}] {name}")),
        board_key: None,
        values,
        default,
        summary: r
            .meta
            .prompt
            .clone()
            .or_else(|| {
                r.meta
                    .help
                    .as_deref()
                    .and_then(|h| h.lines().map(str::trim).find(|l| !l.is_empty()))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "(no description yet)".to_string()),
        help: r.meta.help.clone(),
        note: None,
        resolved: None,
        package,
        root,
    }
}

/// `nros knob render --kconfig <package>` (RFC-0140 D5): the package's own
/// Zephyr module `Kconfig`, every typed knob WITH its prompt, for a guest
/// project (no `system.toml`, so no `nros configure` and no
/// `Kconfig.packages`) to set from `prj.conf`. The package commits it.
fn render(args: RenderArgs) -> Result<()> {
    let dir = PathBuf::from(&args.kconfig);
    let file = dir.join(crate::knob_catalog::PACKAGE_FILE);
    let (label, rows): (String, Vec<Row>) = if file.is_file() {
        let text =
            std::fs::read_to_string(&file).map_err(|e| eyre!("reading {}: {e}", file.display()))?;
        let (_, rows) = crate::knob_catalog::parse_own_file(&args.kconfig, &file, &text)?;
        (file.display().to_string(), rows)
    } else {
        let cat = workspace_catalog(args.workspace.as_deref())?;
        let rows: Vec<Row> = cat
            .rows()
            .iter()
            .filter(|r| r.origin.package() == Some(args.kconfig.as_str()))
            .cloned()
            .collect();
        if rows.is_empty() {
            return Err(eyre!(
                "`{}` is neither a directory holding {} nor a package with configuration \
                 rows in this workspace",
                args.kconfig,
                crate::knob_catalog::PACKAGE_FILE
            ));
        }
        (format!("package {}", args.kconfig), rows)
    };
    let knobs: Vec<&Row> = rows
        .iter()
        .filter(|r| r.kind == RowKind::Knob && r.meta.ty.is_some())
        .collect();
    let body = format!(
        "# @generated by `nros knob render --kconfig` from {label} -- do not\n\
         # edit; re-render after changing the rows. This package's knobs, with their\n\
         # prompts, for an application that builds it as its own Zephyr module.\n{}",
        crate::knob_catalog::kconfig_rows(&knobs, &Default::default(), true)
    );
    match &args.out {
        Some(out) => crate::atomic_file::atomic_write(out, &body)
            .map_err(|e| eyre!("writing {}: {e}", out.display()))?,
        None => print!("{body}"),
    }
    Ok(())
}

/// Every knob `nros knob list` reports: the registry's public knobs, then the
/// ones the workspace's packages declare, sorted by name.
pub(crate) fn collect(
    ladder: Option<&Ladder>,
    workspace: Option<&std::path::Path>,
) -> Result<Vec<KnobItem>> {
    collect_of(ladder, workspace, false)
}

/// [`collect`], or with `all` every knob: also those a project does not state.
fn collect_of(
    ladder: Option<&Ladder>,
    workspace: Option<&std::path::Path>,
    all: bool,
) -> Result<Vec<KnobItem>> {
    let mut items: Vec<KnobItem> = if all {
        KNOBS.iter().map(|r| item(r, ladder)).collect()
    } else {
        public_items(ladder)
    };
    let cat = workspace_catalog(workspace)?;
    items.extend(package_items_of(&cat, all));
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(items)
}

fn list(args: ListArgs) -> Result<()> {
    let ladder = match &args.platform {
        Some(p) => Some(resolve_ladder(&ExplainArgs {
            platform: p.clone(),
            board_toml: args.board_toml.clone(),
            platforms_dir: None,
            workspace: args.workspace.clone(),
            get: None,
        })?),
        None => None,
    };
    list_resolved(&args, ladder)
}

/// `nros knob list` over an already resolved ladder. `nros config explain`
/// is this verb's older spelling (RFC-0133 D2) and reaches it here, with a
/// ladder it resolved itself (it also takes `--platforms-dir`).
pub fn list_resolved(args: &ListArgs, ladder: Option<Ladder>) -> Result<()> {
    let items = collect_of(ladder.as_ref(), args.workspace.as_deref(), args.all)?;
    if args.json {
        return frame::print_json(
            LIST_SCHEMA,
            "items",
            &items,
            &[
                ("platform", serde_json::json!(args.platform)),
                ("all", serde_json::json!(args.all)),
            ],
        );
    }
    print!("{}", render_list(&items, ladder.is_some()));
    Ok(())
}

fn show(args: ShowArgs) -> Result<()> {
    let item = match find(&args.name) {
        Ok(row) => item(row, None),
        Err(e) => {
            // phase-581 W3 — an out-of-tree package's knob is in the merged
            // catalog only.
            let cat = workspace_catalog(args.workspace.as_deref())?;
            match cat
                .find(&args.name)
                .filter(|r| r.kind == RowKind::Knob && !r.origin.is_compiled())
            {
                Some(r) => package_item(r),
                // Refused against every knob this workspace has: the public
                // core rows and its packages' rows, whose names `find` does
                // not know.
                None if package_items(&cat).is_empty() => return Err(e),
                None => {
                    let pkg: Vec<String> =
                        package_items(&cat).into_iter().map(|i| i.name).collect();
                    return Err(frame::unknown(
                        "knob",
                        &args.name,
                        nros_zephyr_build::public_knobs()
                            .map(|r| r.image_key)
                            .chain(pkg.iter().map(String::as_str)),
                        "nros knob list",
                    ));
                }
            }
        }
    };
    if args.json {
        return frame::print_json(SHOW_SCHEMA, "item", &item, &[]);
    }
    print!("{}", render_show(&item));
    Ok(())
}

/// Every public knob, sorted by name, with its ladder value where resolved.
pub fn public_items(ladder: Option<&Ladder>) -> Vec<KnobItem> {
    let mut items: Vec<KnobItem> = nros_zephyr_build::public_knobs()
        .map(|r| item(r, ladder))
        .collect();
    items.sort_by(|a, b| a.name.cmp(&b.name));
    items
}

/// The row a user's name for a knob names: its `[image.<id>.knobs]` key, its
/// board `[knobs]` key, its environment spelling (`NROS_…`, or a retired one),
/// its Kconfig symbol (`CONFIG_NROS_…`), or the bare registry id. A user who
/// meets a knob in a build log or a Zephyr config can look it up as written.
/// A refusal lists the closest public names.
pub fn find(name: &str) -> Result<&'static KnobRow> {
    let bare = name.strip_prefix("CONFIG_").unwrap_or(name);
    if let Some(r) = KNOBS
        .iter()
        .find(|r| r.image_key == name || r.toml == Some(name))
        .or_else(|| nros_zephyr_build::knob_row(bare))
        .or_else(|| {
            KNOBS.iter().find(|r| {
                r.kconfig == name || r.kconfig.strip_prefix("CONFIG_") == Some(bare) || r.id == bare
            })
        })
    {
        return Ok(r);
    }
    Err(frame::unknown(
        "knob",
        name,
        nros_zephyr_build::public_knobs().map(|r| r.image_key),
        "nros knob list",
    ))
}

pub fn item(r: &KnobRow, ladder: Option<&Ladder>) -> KnobItem {
    let resolved = ladder.and_then(|l| {
        let key = r.toml?;
        l.values.iter().find(|v| v.key == key).map(|v| Resolved {
            value: v.value.clone(),
            set_by: v.source,
        })
    });
    let (table, field) = r.image_group_name();
    KnobItem {
        unit: r.unit.map(|u| u.as_str().to_string()),
        name: r.image_key.to_string(),
        table: table.to_string(),
        field: field.to_string(),
        id: r.id.to_string(),
        env: Some(r.env.to_string()),
        // `kconfig` is derived for every row; the Zephyr module defines a
        // symbol only for a row with a Kconfig type.
        kconfig: r.ty.map(|_| r.kconfig.to_string()),
        ty: r.ty.map(str::to_string),
        scope: scope_word(r.scope),
        class: class_word(r.class),
        surface: r.surface.map(str::to_string),
        board_key: r.toml.filter(|_| r.class == KnobClass::Public),
        values: values_text(r),
        default: default_item(r),
        summary: summary(r),
        help: r.help.map(user_words),
        note: note(r),
        resolved,
        package: nros_zephyr_build::IN_TREE_PACKAGES
            .iter()
            .find(|p| p.knobs.contains(&r.image_key))
            .map(|p| p.package.to_string()),
        root: nros_zephyr_build::IN_TREE_PACKAGES
            .iter()
            .any(|p| p.knobs.contains(&r.image_key))
            .then(|| "built in".to_string()),
    }
}

fn scope_word(s: KnobScope) -> &'static str {
    match s {
        KnobScope::Image => "image",
        KnobScope::Board => "board",
        KnobScope::Platform => "platform",
    }
}

fn class_word(c: KnobClass) -> &'static str {
    match c {
        KnobClass::Public => "public",
        KnobClass::Carrier => "carrier",
        KnobClass::Internal => "internal",
        KnobClass::Retired => "retired",
    }
}

/// Why a non-public knob is not set directly, in user words.
pub fn note(r: &KnobRow) -> Option<String> {
    nros_zephyr_build::not_public_note(r)
}

/// `text` with each knob's env, retired or Kconfig spelling replaced by the
/// name a project states it by (`NROS_NET_MAX_SOCKETS` and
/// `CONFIG_NROS_ENTITY_MAX_PUBLISHERS` become `net.max_sockets` and
/// `entity.max_publishers`). The registry's help was written for menuconfig,
/// where those are the names; here the project's name is.
pub fn user_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if !word.is_empty() {
            let bare = word.strip_prefix("CONFIG_").unwrap_or(word);
            let row = nros_zephyr_build::knob_row(bare).or_else(|| {
                KNOBS
                    .iter()
                    .find(|r| r.kconfig.strip_prefix("CONFIG_") == Some(bare))
            });
            match row {
                Some(r) => out.push_str(&format!("`{}`", r.image_key)),
                None => out.push_str(word),
            }
            word.clear();
        }
    };
    for c in text.chars() {
        if c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    // A spelling that was already in backticks is now doubled.
    out.replace("``", "`")
}

/// The prompt, else the first line of the help, else nothing stated.
fn summary(r: &KnobRow) -> String {
    if let Some(p) = r.prompt {
        return user_words(p);
    }
    match r
        .help
        .and_then(|h| h.lines().map(str::trim).find(|l| !l.is_empty()))
    {
        Some(l) => user_words(l),
        None => "(no description yet)".to_string(),
    }
}

fn values_text(r: &KnobRow) -> String {
    match r.values {
        KnobValues::Bool => "true or false".to_string(),
        KnobValues::Int => {
            let mut t = match r.range {
                Some((lo, hi)) => format!("an integer from {lo} to {hi}"),
                None => "an integer".to_string(),
            };
            if !r.names.is_empty() {
                t.push_str(&format!(", or one of: {}", r.names.join(", ")));
            }
            t
        }
        KnobValues::Hex => "a hex integer".to_string(),
        KnobValues::String => "a string".to_string(),
        KnobValues::Enum | KnobValues::EnumList => nros_zephyr_build::choice_want(r),
        KnobValues::UInt => "an integer of 0 or more".to_string(),
        KnobValues::Unstated => "an integer (not checked before the build)".to_string(),
    }
}

fn default_item(r: &KnobRow) -> DefaultItem {
    match r.default {
        KnobDefault::Kconfig(defaults) => DefaultItem::Stated {
            choices: defaults
                .iter()
                .map(|d| Choice {
                    value: value_word(r, d.value),
                    when: d.when.map(|w| condition_text(w).to_string()),
                })
                .collect(),
        },
        KnobDefault::Ladder => DefaultItem::Ladder,
        KnobDefault::Unstated => DefaultItem::Build,
    }
}

/// A Kconfig default value as `system.toml` spells it.
fn value_word(r: &KnobRow, v: &str) -> String {
    match (r.values, v) {
        (KnobValues::Bool, "y") => "true".to_string(),
        (KnobValues::Bool, "n") => "false".to_string(),
        (KnobValues::String | KnobValues::Enum | KnobValues::EnumList, v) => {
            v.trim_matches('"').to_string()
        }
        (_, sym) if is_kconfig_symbol(sym) => format!("CONFIG_{sym}"),
        _ => v.to_string(),
    }
}

/// The condition of a conditional default, in user words. A condition with no
/// entry here is shown verbatim and fails `every_condition_has_words`, so a
/// new conditional default arrives with its sentence.
pub fn condition_text(cond: &str) -> &str {
    CONDITIONS
        .iter()
        .find(|(c, _)| *c == cond)
        .map_or(cond, |(_, t)| t)
}

const CONDITIONS: &[(&str, &str)] = &[
    ("NROS_RMW_CYCLONEDDS", "the image uses Cyclone DDS"),
    (
        "NROS_CAPABILITY_LIFECYCLE",
        "the image has lifecycle nodes (-1: derived from its state machines and nodes)",
    ),
    (
        "NROS_CAPABILITY_PARAM_SERVICES",
        "the image has parameter services (-1: derived from the nodes serving them)",
    ),
    ("NROS_PARAMS_STORE", "the image seeds a parameter store"),
    ("RUST", "the image has Rust code"),
    ("MP_MAX_NUM_CPUS >= 8", "the image runs on 8 or more CPUs"),
    ("MP_MAX_NUM_CPUS >= 4", "the image runs on 4 or more CPUs"),
    ("MP_MAX_NUM_CPUS >= 2", "the image runs on 2 or more CPUs"),
    // phase-581 W9 -- the conditions of the settings folded from hand-written
    // zephyr/Kconfig entries.
    (
        "ARCH_POSIX",
        "the image is a host-simulated Zephyr board (native_sim)",
    ),
    (
        "NET_NATIVE_OFFLOADED_SOCKETS",
        "the image uses its host's sockets (native_sim)",
    ),
    ("NROS_BOOT_REPORT", "the image writes a boot report"),
    ("NROS_RMW_ZENOH", "the image uses zenoh"),
    (
        "NROS_RMW_ZENOH && NROS_ZENOH_TX_BATCH",
        "the image uses zenoh with batched sends",
    ),
    ("SMP", "the image runs on more than one core"),
    ("64BIT", "the target is 64-bit"),
    (
        "(NROS_ZENOH_LINK_SERIAL || NROS_ZENOH_LINK_CAN || NROS_ZENOH_LINK_ISOTP) && \
         !NROS_ZENOH_LINK_TCP && !NROS_ZENOH_LINK_UDP_UNICAST && \
         !NROS_ZENOH_LINK_UDP_MULTICAST && !NROS_ZENOH_LINK_WS && \
         !NROS_ZENOH_RAWETH_TRANSPORT",
        "every zenoh link the image builds is serial or CAN",
    ),
];

/// The default on one line.
pub fn default_text(d: &DefaultItem) -> String {
    match d {
        DefaultItem::Stated { choices } if choices.len() == 1 => choices[0].value.clone(),
        DefaultItem::Stated { choices } => choices
            .iter()
            .map(|c| match &c.when {
                Some(w) => format!("{} if {w}", c.value),
                None => format!("else {}", c.value),
            })
            .collect::<Vec<_>>()
            .join("; "),
        DefaultItem::Ladder => "per platform".to_string(),
        DefaultItem::Build => "chosen by the build".to_string(),
    }
}

/// A short form for the table: a conditional default shows its fallback.
fn default_cell(d: &DefaultItem) -> String {
    match d {
        DefaultItem::Stated { choices } if choices.len() > 1 => format!(
            "{} (varies)",
            choices.last().map_or("", |c| c.value.as_str())
        ),
        _ => default_text(d),
    }
}

pub fn render_list(items: &[KnobItem], resolved: bool) -> String {
    let mut t = if resolved {
        Table::new(
            &["KNOB", "SCOPE", "VALUE", "SET BY", "WHAT IT IS"],
            "No knobs.",
        )
    } else {
        Table::new(
            &["KNOB", "SCOPE", "DEFAULT", "PACKAGE", "ROOT", "WHAT IT IS"],
            "No knobs.",
        )
    };
    for i in items {
        if resolved {
            let (v, by) = match &i.resolved {
                Some(r) => (r.value.clone(), r.set_by),
                None => (default_cell(&i.default), "-"),
            };
            t.row(vec![
                i.name.clone(),
                i.scope.to_string(),
                v,
                by.into(),
                i.summary.clone(),
            ]);
        } else {
            t.row(vec![
                i.name.clone(),
                i.scope.to_string(),
                default_cell(&i.default),
                i.package.as_deref().unwrap_or("core").to_string(),
                i.root.as_deref().unwrap_or("-").to_string(),
                i.summary.clone(),
            ]);
        }
    }
    t.footer(&format!(
        "{} knobs. `nros knob show <knob>` says where to state one and what it takes.",
        items.len()
    ));
    t.render()
}

/// The configuration reference, generated from the same rows.
pub const BOOK_PAGE: &str = "reference/configuration-surface.html";

pub fn render_show(i: &KnobItem) -> String {
    let mut out = frame::show_head(&i.name, &i.summary);
    if let Some(n) = &i.note {
        out.push_str(&format!("  {n}\n"));
        out.push_str(&frame::book_line(BOOK_PAGE));
        return out;
    }
    if let Some(s) = &i.surface {
        out.push_str(&format!("  set it in:  system.toml, {s}\n"));
    }
    if let Some(k) = i.board_key {
        out.push_str(&format!(
            "  or for a board:  nros-board.toml, [knobs] {k}\n"
        ));
    }
    out.push_str(&format!("  scope:      {}\n", i.scope));
    out.push_str(&format!(
        "  package:    {}\n",
        i.package.as_deref().unwrap_or("core")
    ));
    if let Some(r) = &i.root {
        out.push_str(&format!("  root:       {r}\n"));
    }
    out.push_str(&format!("  values:     {}\n", i.values));
    match &i.default {
        DefaultItem::Stated { choices } if choices.len() > 1 => {
            out.push_str("  default:    the first that applies:\n");
            for c in choices {
                match &c.when {
                    Some(w) => out.push_str(&format!("                {} if {w}\n", c.value)),
                    None => out.push_str(&format!("                {} otherwise\n", c.value)),
                }
            }
        }
        DefaultItem::Ladder => out.push_str(
            "  default:    set per platform and board; `nros knob list --platform <p>` shows it\n",
        ),
        d => out.push_str(&format!("  default:    {}\n", default_text(d))),
    }
    if let Some(h) = &i.help {
        out.push('\n');
        for l in h.lines() {
            if l.trim().is_empty() {
                out.push('\n');
            } else {
                out.push_str(&format!("  {l}\n"));
            }
        }
    }
    out.push_str(&frame::book_line(BOOK_PAGE));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every conditional default in the registry has its sentence.
    #[test]
    fn every_condition_has_words() {
        for r in KNOBS {
            if let KnobDefault::Kconfig(ds) = r.default {
                for d in ds {
                    if let Some(w) = d.when {
                        assert_ne!(condition_text(w), w, "{}: no words for `{w}`", r.id);
                    }
                }
            }
        }
    }

    /// The acceptance case: `show net.max_sockets` names its system.toml
    /// spelling and no carrier (no env, no Kconfig, no `-D`).
    #[test]
    fn show_names_the_surface_and_no_carrier() {
        let i = item(find("net.max_sockets").unwrap(), None);
        let text = render_show(&i);
        assert!(
            text.contains("system.toml, [image.<id>.knobs.net] max_sockets"),
            "{text}"
        );
        assert!(
            text.contains("nros-board.toml, [knobs] net.max_sockets"),
            "{text}"
        );
        for bad in ["NROS_", "CONFIG_", "-D", "ZPICO_"] {
            assert!(!text.contains(bad), "`{bad}` in:\n{text}");
        }
    }

    /// No knob's TEXT leaks a carrier spelling of ITSELF. Its `--json` names
    /// them in their own keys, for a tool, and nowhere else.
    #[test]
    fn no_item_prints_its_own_carrier_spelling() {
        for r in nros_zephyr_build::public_knobs() {
            let i = item(r, None);
            let text = render_show(&i);
            assert!(!text.contains(r.env), "{}: env spelling shown", r.id);
            assert!(!text.contains(r.kconfig), "{}: Kconfig symbol shown", r.id);
            let mut j = serde_json::to_value(&i).unwrap();
            assert_eq!(j["env"], r.env, "{}", r.id);
            if r.ty.is_some() {
                assert_eq!(j["kconfig"], r.kconfig, "{}", r.id);
            }
            for k in ["env", "kconfig", "id"] {
                j.as_object_mut().unwrap().remove(k);
            }
            let rest = j.to_string();
            assert!(
                !rest.contains(r.env),
                "{}: env spelling outside `env`",
                r.id
            );
            assert!(
                !rest.contains(r.kconfig),
                "{}: Kconfig symbol outside `kconfig`",
                r.id
            );
        }
    }

    /// `nros knob list --all --json` and the SDK root's `data/knobs.json`
    /// (generated with the registry) give every knob the same spellings, so
    /// a tool may read either.
    #[test]
    fn the_json_spellings_are_the_shipped_tables() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../data/knobs.json");
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(file["schema"], 1);
        let rows = file["knobs"].as_array().unwrap();
        assert_eq!(rows.len(), KNOBS.len());
        for r in KNOBS {
            let i = serde_json::to_value(item(r, None)).unwrap();
            let row = rows
                .iter()
                .find(|k| k["id"] == r.id)
                .unwrap_or_else(|| panic!("{} is not in data/knobs.json", r.id));
            for k in [
                "id", "name", "table", "field", "env", "kconfig", "type", "unit",
            ] {
                assert_eq!(i[k], row[k], "{}: `{k}`", r.id);
            }
        }
    }

    /// A conditional default is shown whole, never as one value.
    #[test]
    fn conditional_default_is_shown_whole() {
        let i = item(find("memory.heap_bytes").unwrap(), None);
        let text = render_show(&i);
        for v in [
            "1048576 if the image uses Cyclone DDS",
            "131072 if the image has Rust code",
            "65536 otherwise",
        ] {
            assert!(text.contains(v), "`{v}` missing:\n{text}");
        }
        assert_eq!(default_cell(&i.default), "65536 (varies)");
    }

    #[test]
    fn unknown_name_is_refused_with_near_matches() {
        let e = find("net.max_socket").unwrap_err().to_string();
        assert!(
            e.contains("no knob named `net.max_socket`") && e.contains("net.max_sockets"),
            "{e}"
        );
    }

    #[test]
    fn a_knob_is_found_by_every_spelling_a_user_meets() {
        let r = nros_zephyr_build::knob_row("NROS_ZENOH_GRAPH_MAX_ENTITIES").expect("row");
        for spelling in [
            r.image_key,
            r.env,
            r.kconfig,
            r.kconfig.strip_prefix("CONFIG_").unwrap_or(r.kconfig),
            r.id,
        ] {
            assert_eq!(find(spelling).expect(spelling).id, r.id, "{spelling}");
        }
    }

    #[test]
    fn carrier_points_at_what_it_carries() {
        let i = item(find("threadx.byte_pool_bytes").unwrap(), None);
        assert_eq!(i.class, "carrier");
        assert!(i.surface.is_none());
        assert!(
            render_show(&i).contains("[knobs] memory.heap_bytes"),
            "{}",
            render_show(&i)
        );
    }
}
