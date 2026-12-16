//! phase-531 W4 (RFC-0121 D4) — `nros new` writes a workspace.
//!
//! Outside a workspace, `nros new <ws> --board <b> --template <t>` writes
//!
//! ```text
//! <ws>/
//! └── src/
//!     ├── <node>/            # node package: a library, no main, no board
//!     └── <node>_bringup/    # package.xml and system.toml; no launch/
//! ```
//!
//! `<node>` is the workspace name less a `_ws` suffix, plus `_node`
//! (`sensor_ws` → `sensor_node`). The bringup is named for its node
//! (`<node>_bringup`, RFC-0121's open question, settled here): the name
//! survives a second node without a rename, and it is the ROS convention a
//! reader already knows. The bringup's `system.toml` names the board, the RMW,
//! the one component and one image; its launch file is generated (RFC-0121
//! D3), so the reader never opens it to get output.
//!
//! Inside a workspace ([`enclosing_workspace`]), `nros new <node>` adds the
//! node package under `src/`, and with `--to <bringup>` also its
//! `[[component]]` row and an `<exec_depend>` in the bringup's `package.xml`.
//! Without `--to` it touches no bringup.

use std::path::{Path, PathBuf};

use cargo_nano_ros::scaffold::{ComponentScaffoldConfig, PackageMeta, Role, scaffold_component_at};
use eyre::{Result, WrapErr, bail};

/// The workspace `cwd` is inside: `cwd` or its nearest ancestor holding a
/// `nros.toml`, or a `src/` directory with a package (`src/<pkg>/package.xml`)
/// one level below. `None` outside any.
#[must_use]
pub fn enclosing_workspace(cwd: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .find(|d| {
            d.join("nros.toml").is_file()
                || d.join(WORKSPACE_MARKER).is_file()
                || nros_pkg_index::src_holds_package(&d.join("src")) // source-root: workspace-recognition
        })
        .map(Path::to_path_buf)
}

/// The node package a new workspace holds: the workspace's name less a `_ws`
/// suffix, plus `_node` (`sensor_ws` → `sensor_node`, `demo` → `demo_node`).
#[must_use]
pub fn node_package_name(ws_name: &str) -> String {
    let stem = ws_name.strip_suffix("_ws").unwrap_or(ws_name);
    let stem = stem.replace('-', "_");
    if stem.ends_with("_node") {
        stem
    } else {
        format!("{stem}_node")
    }
}

/// The bringup a new workspace's node is deployed by.
#[must_use]
pub fn bringup_name(node: &str) -> String {
    // A ROS package name is `[a-z][a-z0-9_]*` (REP 144): a dashed node
    // package name (`sim-clock-publisher`, which cargo accepts) still gets a
    // bringup ROS tooling can name.
    format!("{}_bringup", node.replace('-', "_"))
}

/// The node package's facts, shared by both modes.
pub struct NodePackage<'a> {
    /// Package name (and crate / CMake project name).
    pub name: &'a str,
    pub template: Role,
    /// The node's ROS name; `None` is the package name.
    pub node_name: Option<&'a str>,
    pub meta: PackageMeta,
    pub lang: nros_lang::Language,
    pub force: bool,
}

impl NodePackage<'_> {
    fn ros_name(&self) -> String {
        self.node_name
            .map_or_else(|| self.name.replace('-', "_"), str::to_string)
    }

    /// The `[[component]]` row's `class`: `<crate>::<Class>` in every language
    /// (the C/C++ namespace is the sanitised package name, as the scaffold
    /// writes it).
    fn class(&self) -> String {
        format!("{}::{}", self.name.replace('-', "_"), self.template.class())
    }

    fn write(&self, dir: &Path) -> Result<()> {
        scaffold_component_at(
            dir,
            &ComponentScaffoldConfig {
                name: self.name.to_string(),
                template: self.template,
                node_name: Some(self.ros_name()),
                meta: self.meta.clone(),
                lang: self.lang,
                force: self.force,
                workspace_member: true,
            },
        )
    }
}

/// What `nros new <ws> --board <b>` writes beyond the node package.
pub struct WorkspaceProject<'a> {
    /// The workspace directory to create.
    pub dir: PathBuf,
    pub node: NodePackage<'a>,
    /// The board as written (`--board`, or the platform's default board).
    pub board: &'a str,
    /// The `[image.<id>]` id: the board's platform word (`baremetal`,
    /// `linux`), as the single-package scaffold named it.
    pub image_id: &'a str,
    pub rmw: &'a str,
    pub ros_edition: &'a str,
    /// The image's `locator`, from the board's `[board.net] host_serial`.
    pub locator: Option<String>,
    /// The main stack the image states through its `os_config`, from
    /// [`template_main_stack`]: `Some` only when the template's measured
    /// floor is above the stack the image would otherwise get.
    pub main_stack: Option<u64>,
}

/// The file that says "this directory is a workspace root" to every reader that
/// walks up from inside it: `nros::main!`'s pkg index (`nros_pkg_index::
/// detect_workspace_root`) and [`enclosing_workspace`]. Every in-tree workspace
/// tracks one (phase-383 W10.a).
pub const WORKSPACE_MARKER: &str = ".colcon_workspace";

const WORKSPACE_MARKER_BODY: &str = "\
# This directory is a workspace ROOT. `nros::main!` walks up from a generated
# entry under build/ to find the packages; without this marker, on a road
# that names no workspace (a bare `west build`, a bare `cargo` run inside an
# entry), it stopped at the entry's own `[workspace]` table and found none.
";

/// `nros new <ws> --board <b>`: the workspace, its node package and its
/// bringup. Returns the bringup directory.
pub fn scaffold_project(p: &WorkspaceProject<'_>) -> Result<PathBuf> {
    if p.dir.exists() && !p.node.force {
        bail!(
            "nros new: {} already exists (use --force to overwrite its packages)",
            p.dir.display()
        );
    }
    let src = p.dir.join("src"); // source-root: writes
    let node_dir = src.join(p.node.name);
    let bringup = bringup_name(p.node.name);
    let bringup_dir = src.join(&bringup);
    std::fs::create_dir_all(&src).wrap_err_with(|| format!("creating {}", src.display()))?;
    p.node.write(&node_dir)?;
    if bringup_dir.exists() {
        std::fs::remove_dir_all(&bringup_dir)
            .wrap_err_with(|| format!("replacing {}", bringup_dir.display()))?;
    }
    std::fs::create_dir_all(&bringup_dir)?;
    std::fs::write(
        bringup_dir.join("package.xml"),
        bringup_package_xml(&bringup, p.node.name),
    )?;
    std::fs::write(bringup_dir.join("system.toml"), bringup_system_toml(p))?;
    if let Some(bytes) = p.main_stack {
        std::fs::write(bringup_dir.join(STACK_CONF), stack_conf(p, bytes))?;
    }
    std::fs::write(
        bringup_dir.join(crate::cmd::ws::LEAF_CONTRACT),
        bringup_contract(&p.node),
    )?;
    // A package's message crates land in `src/<pkg>/generated/` (issue
    // 2470), one level below the root `/generated/`, so both are ignored.
    std::fs::write(
        p.dir.join(".gitignore"),
        "/build/\n/generated/\n/target/\n/.cargo/\nCargo.lock\n/src/*/metadata/\n\
         /src/*/generated/\n",
    )?;
    std::fs::write(p.dir.join(WORKSPACE_MARKER), WORKSPACE_MARKER_BODY)?;
    Ok(bringup_dir)
}

/// The bringup's `system.toml`: the board, the RMW, the one component and one
/// image (RFC-0121 D4). No `launch/` beside it: its launch file is generated
/// from the `[[component]]` row (D3).
fn bringup_system_toml(p: &WorkspaceProject<'_>) -> String {
    let locator = p
        .locator
        .as_deref()
        .map(|l| format!("locator = \"{l}\"\n"))
        .unwrap_or_default();
    format!(
        "# What this workspace runs, and on what. Its launch file is\n\
         # generated from the [[component]] rows; add launch/system.launch.xml to\n\
         # this package when you need a launch argument, a remap or a parameter.\n\
         \n[system]\nname = \"{name}\"\nrmw = \"{rmw}\"\nros_edition = \"{ed}\"\ndomain_id = 0\n\
         \n[[component]]\npkg = \"{pkg}\"\nclass = \"{class}\"\nname = \"{ros}\"\n\
         \n[image.{id}]\nboard = \"{board}\"\n{locator}{os_config}\
         # The stack allowance this image is measured under: the\n\
         # template it was made from. Remove it once the image no longer is one.\n\
         stack_floor_image = \"{floor_key}\"\n{test}",
        name = p.node.name,
        rmw = p.rmw,
        ed = p.ros_edition,
        pkg = p.node.name,
        class = p.node.class(),
        ros = p.node.ros_name(),
        id = p.image_id,
        board = p.board,
        floor_key = stack_floor_template_key(p.node.template, p.node.lang, p.rmw, p.board),
        test = template_test(p),
        os_config = if p.main_stack.is_some() {
            format!("os_config = [\"{STACK_CONF}\"]\n")
        } else {
            String::new()
        },
    )
}

// RFC-0146 D5.
/// A talker's image is a test: it passes once the talker publishes, on every
/// board and in every language (each talker prints `Publishing: '...'`).
/// Other templates carry none.
fn template_test(p: &WorkspaceProject<'_>) -> String {
    if p.node.template != Role::Talker {
        return String::new();
    }
    format!(
        "\n# `nros test` runs this image and passes once the talker publishes.\n\
         [image.{id}.test]\nexpect = [\"Publishing:\"]\n",
        id = p.image_id
    )
}

/// The `os_config` fragment that raises the main stack to the template's
/// measured floor (issue 2400, ruling (A)(3)).
const STACK_CONF: &str = "stack.conf";

fn stack_conf(p: &WorkspaceProject<'_>, bytes: u64) -> String {
    format!(
        "# The main stack this image needs: the floor measured for the template it\n\
         # was made from ({key}, config/stack-floors.toml in nano-ros), which\n\
         # is above the stack the module gives this board by default. The build\n\
         # CHECKs it against this image's own frames and says when it\n\
         # must move; it never lowers it.\n\
         CONFIG_MAIN_STACK_SIZE={bytes}\n",
        key = stack_floor_template_key(p.node.template, p.node.lang, p.rmw, p.board),
    )
}

/// The main stack a `nros new` image must state, or `None` when it needs none
/// (issue 2400 W4; ruling (A)(3): an image raises its own stack through its
/// `os_config`). `Some(floor)` only when ALL hold:
///
/// * the board is a Zephyr board (the knob is `CONFIG_MAIN_STACK_SIZE`);
/// * `config/stack-floors.toml` has an OPEN row for `key` recording the
///   static walk it was measured on (`[allowance.measured] static`);
/// * that row's floor is above the stack the image gets without one
///   ([`zephyr_main_stack_default`]).
///
/// The number is DERIVED from the row, by the same formula
/// `scripts/nros-stack-floor.py`'s `floor_formula` uses, so a re-measured row
/// moves what the next `nros new` writes. It is never below the default:
/// nothing lowers a stack.
#[must_use]
pub fn template_main_stack(
    root: &Path,
    key: &str,
    zephyr: bool,
    rust: bool,
    rmw: &str,
    board: &str,
) -> Option<u64> {
    if !zephyr {
        return None;
    }
    let table = std::fs::read_to_string(root.join("config/stack-floors.toml")).ok()?;
    let floor = recorded_floor(&table, key)?;
    let default = zephyr_main_stack_default(root, board, rust, rmw)?;
    (floor > default).then_some(floor)
}

/// `floor_formula` in `scripts/nros-stack-floor.py`: `depth` plus `margin`
/// percent, rounded up to a multiple of 8.
fn floor_formula(depth: i64, margin: i64) -> Option<u64> {
    let raw = depth.max(0) * (100 + margin);
    let raw = (raw + 99) / 100;
    u64::try_from((raw + 7) / 8 * 8).ok()
}

/// The OPEN stack `config/stack-floors.toml` stamps for `key`:
///
/// * an `[[allowance]]` row: the static walk plus its allowance, then
///   `margin_pct` percent (`floor_formula`);
/// * an `[[observed]]` row with `upper_bound` (issue 2783): its `peak`, then
///   `margin_pct` percent -- the walk crosses a loosely bound call, so it is
///   an upper bound and not a size;
/// * an `[[observed]]` row with `unwalked` (a host image, issue 2834): its
///   `peak`, then `margin_pct` percent -- there is no walk;
/// * any other `[[observed]]` row (issue 2402: under `bind` the walk is the
///   floor, the exact deepest path or a per-cycle bound, RFC-0143 D3b): the
///   recorded max, max(`static`, `walk_floor`), raised by the
///   table's `drift_rise_pct`, then `margin_pct` percent. The drift check
///   (`static_drift` in `scripts/nros-stack-floor.py`) passes any walk up to
///   that same percent over the recorded max, and every build checks its stack
///   against its own walk, so the stamp must carry the tolerance or a rise the
///   check lets through would make a fresh project refuse to build (issue 2400
///   Ruling (C)). Both sides read the one key.
///
/// `None` when the table has no row for `key`, or lacks `margin_pct` or
/// `drift_rise_pct` (`--validate-table` refuses a table without either).
#[must_use]
pub fn recorded_floor(table: &str, key: &str) -> Option<u64> {
    let doc: toml::Value = toml::from_str(table).ok()?;
    let margin = doc.get("margin_pct")?.as_integer()?;
    let rise = doc.get("drift_rise_pct")?.as_integer()?;
    let rows = |name: &str| {
        doc.get(name)
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|a| {
                a.get("image").and_then(|v| v.as_str()) == Some(key)
                    && a.get("role").and_then(|v| v.as_str()) == Some("OPEN")
            })
    };
    let floor = |depth: i64| floor_formula(depth, margin);
    let allowance = rows("allowance").filter_map(|a| {
        let bytes = a.get("bytes")?.as_integer()?;
        let stat = a.get("measured")?.get("static")?.as_integer()?;
        floor(stat + bytes)
    });
    // An observed row's floor is its walk's, never below `walk_floor`: the
    // largest walk the image was seen to have under another callee order (the
    // walk is a heuristic on a cyclic graph, so the cycle it cuts can move).
    let observed = rows("observed").filter_map(|o| {
        // Issue 2783 (user ruling): a row whose static walk is only an upper
        // bound (`upper_bound`: it crosses a call bound looser than a vtable
        // slot) is sized from the peak it was measured at, plus the margin --
        // the build's own check takes its floor from the same peak.
        // Issue 2834: a host image's row (`unwalked`) has no walk at all, so
        // its peak sizes it the same way.
        if o.get("upper_bound").and_then(toml::Value::as_str).is_some()
            || o.get("unwalked").is_some()
        {
            return floor(o.get("peak")?.as_integer()?);
        }
        let stat = o.get("static")?.as_integer()?;
        let held = o
            .get("walk_floor")
            .and_then(toml::Value::as_integer)
            .unwrap_or(stat);
        let max = stat.max(held);
        floor((max * (100 + rise) + 99) / 100)
    });
    allowance.chain(observed).max()
}

/// The `CONFIG_MAIN_STACK_SIZE` a Zephyr image gets with no `os_config` of its
/// own: the last value the board package's confs state (`prj.conf`, then
/// `boards/*.conf`), else the nano-ros module's `configdefault MAIN_STACK_SIZE`
/// in its `if NROS_RMW_<RMW>` block of `zephyr/Kconfig`, READ there so it
/// cannot drift from the default it describes. `None` when neither answers,
/// or a `default` carries a condition this reader does not know.
///
/// GitHub #6785 -- each `default`'s condition is EVALUATED ([`kconfig_cond`])
/// over the facts the board package states, rather than matched against known
/// spellings: the 64-bit rows (`... && 64BIT`, `... && (DEBUG_OPTIMIZATIONS ||
/// NO_OPTIMIZATIONS)`) made a spelling match refuse every board. The facts:
/// `NROS_RUST_API` is the image's language, `ARCH_POSIX` its `west_board`
/// being native_sim/native_posix, `64BIT` its `rust_target`'s architecture,
/// `BOARD_<SYM>` its `west_board`; `DEBUG_OPTIMIZATIONS` and `NO_OPTIMIZATIONS`
/// are false, because an image with no `os_config` of its own builds at the
/// default optimization level. Any other symbol is unknown, so the answer is
/// `None` rather than a guess.
#[must_use]
pub fn zephyr_main_stack_default(root: &Path, board: &str, rust: bool, rmw: &str) -> Option<u64> {
    let pkg = root
        .join("packages/boards")
        .join(format!("nros-board-{board}"));
    let mut confs = vec![pkg.join("prj.conf")];
    if let Ok(rd) = std::fs::read_dir(pkg.join("boards")) {
        let mut more: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "conf"))
            .collect();
        more.sort();
        confs.extend(more);
    }
    let stated = confs
        .iter()
        .filter_map(|c| std::fs::read_to_string(c).ok())
        .flat_map(|t| {
            t.lines()
                .filter_map(|l| {
                    l.trim()
                        .strip_prefix("CONFIG_MAIN_STACK_SIZE=")?
                        .trim()
                        .parse()
                        .ok()
                })
                .collect::<Vec<u64>>()
        })
        .last();
    if stated.is_some() {
        return stated;
    }
    let kconfig = std::fs::read_to_string(root.join("zephyr/Kconfig")).ok()?;
    let descriptor = std::fs::read_to_string(pkg.join("nros-board.toml")).unwrap_or_default();
    let field = |key: &str| -> Option<String> {
        descriptor.lines().find_map(|l| {
            let v = l.trim().strip_prefix(key)?.trim_start();
            Some(v.strip_prefix('=')?.trim().trim_matches('"').to_string())
        })
    };
    let west_board = field("west_board");
    // A board's Zephyr symbol is its `west_board` up to the first `/`,
    // upper-cased (hwmv2) -- what a Rust-only line (`... && BOARD_<SYM>`,
    // phase-557 W10) names.
    let board_sym = west_board.as_deref().and_then(|v| {
        let name = v.split(['/', '@']).next()?;
        Some(format!(
            "BOARD_{}",
            name.chars()
                .map(|c| if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase()
                } else {
                    '_'
                })
                .collect::<String>()
        ))
    });
    let posix = west_board
        .as_deref()
        .is_some_and(|v| v.starts_with("native_sim") || v.starts_with("native_posix"));
    // The architecture is the triple's first field; every 64-bit one
    // (aarch64, x86_64, riscv64*) carries "64", no 32-bit one does.
    let is_64 =
        field("rust_target").is_some_and(|t| t.split('-').next().is_some_and(|a| a.contains("64")));
    let fact = |sym: &str| -> Option<bool> {
        match sym {
            "NROS_RUST_API" => Some(rust),
            "ARCH_POSIX" => Some(posix),
            "64BIT" => Some(is_64),
            "DEBUG_OPTIMIZATIONS" | "NO_OPTIMIZATIONS" => Some(false),
            s if s.starts_with("BOARD_") => Some(board_sym.as_deref() == Some(s)),
            _ => None,
        }
    };
    let open = format!("if NROS_RMW_{}", rmw.to_ascii_uppercase());
    let close = format!("endif # NROS_RMW_{}", rmw.to_ascii_uppercase());
    // the module opens one `if NROS_RMW_<RMW>` block several times; the
    // default is in whichever holds it
    let mut in_block = false;
    let mut lines = kconfig.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if line == open {
            in_block = true;
        } else if line == close {
            in_block = false;
        } else if in_block && line == "configdefault MAIN_STACK_SIZE" {
            for d in lines.by_ref() {
                if d.starts_with('#') {
                    continue;
                }
                let rest = d.strip_prefix("default ")?;
                let (value, cond) = match rest.split_once(" if ") {
                    Some((v, c)) => (v, Some(c.trim())),
                    None => (rest, None),
                };
                let value: u64 = value.trim().parse().ok()?;
                match cond {
                    None => return Some(value),
                    // Kconfig takes the first `default` whose condition holds.
                    Some(c) => {
                        if kconfig_cond(c, &fact)? {
                            return Some(value);
                        }
                    }
                }
            }
            return None;
        }
    }
    None
}

/// A Kconfig `if` condition over `!`, `&&`, `||` and parentheses, each symbol
/// answered by `fact`. `None` when a symbol is unknown or the expression does
/// not parse -- a reader that cannot evaluate a condition must not guess it.
fn kconfig_cond(expr: &str, fact: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
    let mut toks: Vec<String> = Vec::new();
    let mut chars = expr.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            ' ' | '\t' => {
                chars.next();
            }
            '(' | ')' | '!' => {
                toks.push(c.to_string());
                chars.next();
            }
            '&' | '|' => {
                chars.next();
                if chars.next() != Some(c) {
                    return None;
                }
                toks.push(format!("{c}{c}"));
            }
            c if c.is_ascii_alphanumeric() || c == '_' => {
                let mut id = String::new();
                while let Some(&d) = chars.peek() {
                    if !(d.is_ascii_alphanumeric() || d == '_') {
                        break;
                    }
                    id.push(d);
                    chars.next();
                }
                toks.push(id);
            }
            _ => return None,
        }
    }
    // or := and ("||" and)* ; and := not ("&&" not)* ; not := "!" not | atom
    fn or(t: &[String], i: &mut usize, f: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
        let mut v = and(t, i, f)?;
        while t.get(*i).map(String::as_str) == Some("||") {
            *i += 1;
            let r = and(t, i, f)?;
            v = v || r;
        }
        Some(v)
    }
    fn and(t: &[String], i: &mut usize, f: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
        let mut v = not(t, i, f)?;
        while t.get(*i).map(String::as_str) == Some("&&") {
            *i += 1;
            let r = not(t, i, f)?;
            v = v && r;
        }
        Some(v)
    }
    fn not(t: &[String], i: &mut usize, f: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
        match t.get(*i).map(String::as_str)? {
            "!" => {
                *i += 1;
                Some(!not(t, i, f)?)
            }
            "(" => {
                *i += 1;
                let v = or(t, i, f)?;
                (t.get(*i).map(String::as_str) == Some(")")).then_some(())?;
                *i += 1;
                Some(v)
            }
            "&&" | "||" | ")" => None,
            sym => {
                *i += 1;
                f(sym)
            }
        }
    }
    let mut i = 0;
    let v = or(&toks, &mut i, fact)?;
    (i == toks.len()).then_some(v)
}

/// The ONE spelling of a template's stack-floor key (issue 2400, key (c),
/// ruled 2026-11-12): `<template>/<lang>/<rmw>@<board>`, which is how
/// `config/stack-floors.toml` files the allowance measured on a `nros new`
/// image. `nros new` writes it into `[image.<id>] stack_floor_image`, so the
/// key survives a project rename; `scripts/nros-stack-floor.py
/// --validate-table` refuses a row whose template or board no longer exists.
#[must_use]
pub fn stack_floor_template_key(
    template: Role,
    lang: nros_lang::Language,
    rmw: &str,
    board: &str,
) -> String {
    format!("{}/{}/{rmw}@{board}", template.name(), lang.as_str())
}

/// The shape of a stack-floor image key (phase-583 W4, RFC-0071 D20), told
/// apart by its number of slashes. The Rust twin of `scripts/nros-stack-floor.py`'s
/// `parse_image_key`; the two must agree, and there is no third spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackFloorKey {
    /// `<template>/<lang>/<rmw>@<board>`, [`stack_floor_template_key`]'s stamp.
    Template,
    /// `<bringup>@<board>`.
    Bringup,
    /// `<entry>/<exe>@<board>`: one program of an owned entry that builds several.
    Program { exe: String },
}

/// [`StackFloorKey`] for `key`, or `None` when it is none of the three shapes.
/// A name is `[A-Za-z0-9_-]+` (an exe name never holds `/` or `@`).
#[must_use]
pub fn stack_floor_key_shape(key: &str) -> Option<StackFloorKey> {
    let name_ok = |n: &str| {
        !n.is_empty()
            && n.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    let (image, board) = key.rsplit_once('@')?;
    let board_ok = board
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && board.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        });
    if !board_ok {
        return None;
    }
    let parts: Vec<&str> = image.split('/').collect();
    match parts.as_slice() {
        [b] if name_ok(b) => Some(StackFloorKey::Bringup),
        [e, x] if name_ok(e) && name_ok(x) => Some(StackFloorKey::Program {
            exe: (*x).to_string(),
        }),
        [t, l, r]
            if !t.is_empty()
                && t.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
                && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                && nros_lang::Language::parse(l).is_ok_and(|x| x.as_str() == *l)
                && r.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
                && r.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'
                }) =>
        {
            Some(StackFloorKey::Template)
        }
        _ => None,
    }
}

/// Where a build whose walk writes into `report_dir` puts the report for
/// `key`: the one rule every reader resolves through (the Rust twin of
/// `nros-stack-floor.py`'s `report_path`). `report_dir` is the road's own
/// directory, [`crate::cmd::build_next::BuildOutput::stack_floor_dir`]. A
/// program key's report is its program's; every other key's is the
/// directory's one report.
#[must_use]
pub fn stack_floor_report_path(report_dir: &std::path::Path, key: &str) -> std::path::PathBuf {
    match stack_floor_key_shape(key) {
        Some(StackFloorKey::Program { exe }) => report_dir.join(exe).join("report.json"),
        _ => report_dir.join("report.json"),
    }
}

/// The bringup's `system.contract.yaml`: what the node DECLARES.
///
/// Issue 2270. Without one, every buffer the declarations would size keeps a
/// default or a worst case, and a scaffolded talker's first build reported
/// six of them. The scaffold states what its own code does: its timers, its
/// endpoint, and no parameters.
///
/// **A contract that names a node is that node's ENTITY declaration, so it
/// must be complete.** The first version declared the talker's publisher and
/// not its timer. Wherever the probe sidecar is not fresh, the contract is all
/// the derivation reads. A release is one such place, because it shipped no
/// `probe-source-dirs.txt`, so every sidecar read stale. There a talker
/// counted zero callbacks, and nros-0.6.0-nros7's own First Project failed
/// to compile on `max_cbs 0` (phase-523 round two). The rows come from
/// [`contract_node_rows`], which states every role's whole surface per
/// language, the same rows `--to` adds.
///
/// Every role gets one (issue 2772). With no contract an image's parameter
/// declarations are unknown, not zero, so the parameter store kept its
/// default bounds: about 62 KB of a listener's, server's or action server's
/// executor backing, which overflowed a 264 KiB board. `params: {}` says
/// the node declares none, and the store is sized for the one parameter the
/// runtime seeds.
fn bringup_contract(node: &NodePackage<'_>) -> String {
    let ros = node.ros_name();
    let (rows, w) = contract_node_rows(node);
    let external = match w.side {
        "pub" => "sub",
        "sub" => "pub",
        "server" => "client",
        _ => "server",
    };
    format!(
        "# What this image's node DECLARES, beside system.toml. The build sizes its\n\
         # buffers and its callback table from this, so it must list everything the\n\
         # node creates: when you add a timer, a publisher, a subscription or a\n\
         # parameter in the code, state it here too.\n\
         # `nros build --explain-sizing` lists anything still left to a default.\n\
         \nnodes:\n\
         {rows}\
         \n{section}:\n\
         \x20 {name}:\n\
         \x20   type: {type_}\n\
         \x20   {side}: [{ros}/{local}]\n\
         \x20   # The other side runs outside this workspace: a `ros2` command or a\n\
         \x20   # ROS 2 node.\n\
         \x20   external: {external}\n",
        section = w.section,
        name = w.name,
        type_ = w.type_,
        side = w.side,
        local = w.local,
    )
}

/// One endpoint a scaffolded node joins: under the contract's top-level
/// `section` (`topics`, `services` or `actions`), entry `name` of `type_`, on
/// list `side`, as `<node>/<local>`.
struct ContractWiring {
    section: &'static str,
    name: &'static str,
    type_: &'static str,
    side: &'static str,
    local: &'static str,
}

/// A node's whole entity declaration under a contract's `nodes:`, and the
/// endpoint it wires. Every role's template is known in full, per language:
/// the timers differ (a C or C++ client, action client and action server
/// tick every 500 ms; the Rust client every second, and the Rust action
/// nodes need no timer), and a contract row that omits a timer under-sizes
/// the callback table.
fn contract_node_rows(node: &NodePackage<'_>) -> (String, ContractWiring) {
    let ros = node.ros_name();
    let rust = node.lang == nros_lang::Language::Rust;
    let tick = |name: &str, hz: u32, output: &str| {
        format!(
            "\x20   paths:\n\
             \x20     {name}:\n\
             \x20       trigger: {{ timer: {{ rate: {hz}Hz }} }}\n\
             \x20       output: [{output}]\n"
        )
    };
    let (body, wiring) = match node.template {
        Role::Talker => (
            format!(
                "{}\x20   pub:\n\
                 \x20     chatter:\n\
                 \x20       qos:\n\
                 \x20         durability: volatile\n",
                tick("on_tick", 1, "chatter")
            ),
            ContractWiring {
                section: "topics",
                name: "/chatter",
                type_: "std_msgs/msg/String",
                side: "pub",
                local: "chatter",
            },
        ),
        Role::Listener => (
            "\x20   sub:\n\
             \x20     chatter:\n\
             \x20       qos:\n\
             \x20         durability: volatile\n"
                .to_string(),
            ContractWiring {
                section: "topics",
                name: "/chatter",
                type_: "std_msgs/msg/String",
                side: "sub",
                local: "chatter",
            },
        ),
        Role::Server => (
            "\x20   srv:\n\x20     add_two_ints: {}\n".to_string(),
            ContractWiring {
                section: "services",
                name: "/add_two_ints",
                type_: "example_interfaces/srv/AddTwoInts",
                side: "server",
                local: "add_two_ints",
            },
        ),
        Role::Client => (
            format!(
                "{}\x20   cli:\n\x20     add_two_ints: {{}}\n",
                if rust {
                    tick("issue_call", 1, "")
                } else {
                    tick("on_tick", 2, "")
                }
            ),
            ContractWiring {
                section: "services",
                name: "/add_two_ints",
                type_: "example_interfaces/srv/AddTwoInts",
                side: "client",
                local: "add_two_ints",
            },
        ),
        Role::ActionServer | Role::ActionClient => (
            if rust {
                String::new()
            } else {
                tick("on_tick", 2, "")
            },
            ContractWiring {
                section: "actions",
                name: "/fibonacci",
                type_: "example_interfaces/action/Fibonacci",
                side: if node.template == Role::ActionServer {
                    "server"
                } else {
                    "client"
                },
                local: "fibonacci",
            },
        ),
    };
    (format!("\x20 {ros}:\n\x20   params: {{}}\n{body}"), wiring)
}

/// Issue 2376 -- `--to` a bringup that has a contract. A contract that
/// declares `params:` on some of an image's nodes and not others is refused
/// on the CMake road (the parameter store is sized from every node or from
/// none), so the new node's whole declaration joins it. A file whose shape
/// the edit cannot follow is reported, never half-written.
fn add_to_contract(bringup: &Path, node: &NodePackage<'_>) -> Result<()> {
    let path = bringup.join(crate::cmd::ws::LEAF_CONTRACT);
    if !path.is_file() {
        return Ok(());
    }
    let text =
        std::fs::read_to_string(&path).wrap_err_with(|| format!("reading {}", path.display()))?;
    let ros = node.ros_name();
    let doc: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&text).wrap_err_with(|| format!("parsing {}", path.display()))?;
    if !doc["nodes"][ros.as_str()].is_null() {
        return Ok(());
    }
    let (rows, wiring) = contract_node_rows(node);
    let edited = insert_contract_rows(&text, &rows, &wiring, &ros).filter(|edited| {
        // Only a result that still parses, and now names the node, is written.
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(edited)
            .is_ok_and(|check| !check["nodes"][ros.as_str()].is_null())
    });
    match edited {
        Some(edited) => {
            std::fs::write(&path, edited).wrap_err_with(|| format!("writing {}", path.display()))
        }
        None => {
            eprintln!(
                "nros new: {} does not name `{ros}`. State what it creates there \
                 (its `params:`, timers and endpoints), or the build sizes the image \
                 without it.",
                path.display()
            );
            Ok(())
        }
    }
}

/// The body of top-level `key:` as `(start, end)` byte offsets: from the line
/// after `key:` to the next column-0 line, less the blank lines before it.
fn top_level_block(text: &str, key: &str) -> Option<(usize, usize)> {
    let head = format!("{key}:\n");
    let at = if text.starts_with(&head) {
        0
    } else {
        text.find(&format!("\n{head}"))? + 1
    };
    let start = at + head.len();
    let mut end = text.len();
    let mut pos = start;
    for line in text[start..].split_inclusive('\n') {
        if !line.starts_with(' ') && !line.trim().is_empty() {
            end = pos;
            break;
        }
        pos += line.len();
    }
    while end > start && text[..end].ends_with("\n\n") {
        end -= 1;
    }
    Some((start, end))
}

/// Text edit of a scaffold-shaped contract: `rows` go at the end of `nodes:`,
/// and `<ros>/<local>` joins `wiring`'s entry, which is created -- and its
/// section with it -- when missing. `None` when the file has no `nodes:`
/// block or the entry has no line to anchor on.
fn insert_contract_rows(
    text: &str,
    rows: &str,
    wiring: &ContractWiring,
    ros: &str,
) -> Option<String> {
    let (_, nodes_end) = top_level_block(text, "nodes")?;
    let mut out = format!("{}{rows}{}", &text[..nodes_end], &text[nodes_end..]);
    let entry_ref = format!("{ros}/{}", wiring.local);
    let key = format!("    {}: [", wiring.side);
    let new_entry = format!(
        "\x20 {}:\n\x20   type: {}\n{key}{entry_ref}]\n",
        wiring.name, wiring.type_
    );
    let Some((start, end)) = top_level_block(&out, wiring.section) else {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&format!("\n{}:\n{new_entry}", wiring.section));
        return Some(out);
    };
    let block = &out[start..end];
    let head = format!("  {}:\n", wiring.name);
    let entry_at = if block.starts_with(&head) {
        Some(0)
    } else {
        block.find(&format!("\n{head}")).map(|i| i + 1)
    };
    let Some(entry_at) = entry_at else {
        out.insert_str(end, &new_entry);
        return Some(out);
    };
    // The entry's lines: indented 4 or more, after its head line.
    let body_at = start + entry_at + head.len();
    let mut entry_end = end;
    let mut pos = body_at;
    for line in out[body_at..end].split_inclusive('\n') {
        if !line.starts_with("    ") && !line.trim().is_empty() {
            entry_end = pos;
            break;
        }
        pos += line.len();
    }
    let entry = &out[body_at..entry_end];
    if let Some(at) = entry.find(&key) {
        let close = body_at + at + entry[at..].find(']')?;
        out.insert_str(close, &format!(", {entry_ref}"));
    } else {
        // After the entry's last list line, else after its `type:` line.
        let anchor = ["    pub: [", "    server: [", "    type:"]
            .iter()
            .find_map(|k| entry.find(k))?;
        let line_end = body_at + anchor + entry[anchor..].find('\n')? + 1;
        out.insert_str(line_end, &format!("{key}{entry_ref}]\n"));
    }
    Some(out)
}

/// The bringup's `package.xml`: it builds nothing, and runs its node.
pub(crate) fn bringup_package_xml(bringup: &str, node: &str) -> String {
    format!(
        r#"<?xml version="1.0"?>
<package format="3">
  <name>{bringup}</name>
  <version>0.1.0</version>
  <description>What {node} runs on: the board, the RMW and the image, in system.toml.</description>
  <maintainer email="you@example.com">Your Name</maintainer>
  <license>Apache-2.0</license>
  <exec_depend>{node}</exec_depend>
  <export>
    <build_type>nros_cmake</build_type>
  </export>
</package>
"#
    )
}

/// `nros new <node> [--to <bringup>]` inside the workspace at `ws`: the node
/// package under `src/`, and with `to`, its `[[component]]` row and an
/// `<exec_depend>` in that bringup. Returns the bringup edited, if any.
pub fn scaffold_into_workspace(
    ws: &Path,
    node: &NodePackage<'_>,
    to: Option<&str>,
) -> Result<Option<PathBuf>> {
    let bringup = match to {
        Some(b) => Some(find_bringup(ws, b)?),
        None => None,
    };
    // Issue 2376 — the bringup's images must take a C/C++ entry before a C or
    // C++ node joins them; checked before anything is written.
    if let Some(dir) = &bringup {
        let boards = image_boards(dir)?;
        // Issue 3040 — one check, both directions, for each image's board. The
        // catalog is read only when there is a board to ask about.
        let catalog = if boards.is_empty() {
            None
        } else {
            crate::cmd::new::load_root_catalog().ok().map(|(_, c)| c)
        };
        for board in &boards {
            let desc = catalog
                .as_ref()
                .and_then(|c| c.descriptors().iter().find(|d| d.answers_to(board)));
            crate::cmd::new::refuse_node_on_board(node.lang, board, desc)?;
        }
    }
    let node_dir = ws.join("src").join(node.name); // source-root: writes
    if node_dir.exists() && !node.force {
        bail!(
            "nros new: {} already exists (use --force to overwrite it)",
            node_dir.display()
        );
    }
    node.write(&node_dir)?;
    if let Some(dir) = &bringup {
        add_component(dir, node)?;
        add_exec_depend(dir, node.name)?;
        add_to_contract(dir, node)?;
        // A Rust package needs no CMake file even when the bringup mixes
        // languages: an image that builds through CMake registers it from the
        // `[[component]]` row just written (`builder::cargo_node`).
    }
    Ok(bringup)
}

/// The `board` of every `[image.<id>]` in a bringup's `system.toml`.
fn image_boards(bringup: &Path) -> Result<Vec<String>> {
    let path = bringup.join("system.toml");
    let text = nros_system_include::read_to_string(&path)
        .wrap_err_with(|| format!("reading {}", path.display()))?;
    let doc: toml::Table = text
        .parse()
        .wrap_err_with(|| format!("parsing {}", path.display()))?;
    Ok(doc
        .get("image")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|t| t.values())
        .filter_map(|img| img.get("board")?.as_str().map(str::to_string))
        .collect())
}

/// `--to <bringup>`: a path to the bringup, or the package name of one of the
/// workspace's bringups ([`crate::cmd::ws::bringup_dirs`], `src/*`).
fn find_bringup(ws: &Path, b: &str) -> Result<PathBuf> {
    let p = PathBuf::from(b);
    // A path relative to a package root (`src/<a/b>`) still resolves.
    let roots = crate::cmd::ws::package_root_dirs(ws, &[], &ws.join("src"))?; // source-root: resolver-home
    if let Some(dir) = [p.clone(), ws.join(&p)]
        .into_iter()
        .chain(roots.iter().map(|r| r.join(&p)))
        .find(|d| d.join("system.toml").is_file())
    {
        return Ok(dir);
    }
    let bringups = crate::cmd::ws::bringup_dirs(ws, &[])?;
    if let Some(dir) = bringups
        .iter()
        .find(|d| d.file_name().is_some_and(|n| n == b))
    {
        return Ok(dir.clone());
    }
    let have: Vec<String> = bringups
        .iter()
        .filter_map(|d| d.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .collect();
    bail!(
        "nros new --to {b}: no bringup `{b}` in {} (a bringup is a package holding a \
         system.toml). Bringups here: {}",
        ws.display(),
        if have.is_empty() {
            "(none)".to_string()
        } else {
            have.join(", ")
        }
    )
}

/// Append the node's `[[component]]` row to the bringup's `system.toml`,
/// keeping every other line. A row for the same package is refused.
fn add_component(bringup: &Path, node: &NodePackage<'_>) -> Result<()> {
    let path = bringup.join("system.toml");
    let text = nros_system_include::read_own_text(&path)
        .wrap_err_with(|| format!("reading {}", path.display()))?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .wrap_err_with(|| format!("parsing {}", path.display()))?;
    let rows = doc
        .entry("component")
        .or_insert_with(|| toml_edit::Item::ArrayOfTables(toml_edit::ArrayOfTables::new()));
    let Some(rows) = rows.as_array_of_tables_mut() else {
        bail!(
            "{}: `component` is not a `[[component]]` list",
            path.display()
        );
    };
    if rows
        .iter()
        .any(|r| r.get("pkg").and_then(|v| v.as_str()) == Some(node.name))
    {
        bail!(
            "{}: a `[[component]]` row for `{}` already exists",
            path.display(),
            node.name
        );
    }
    let mut row = toml_edit::Table::new();
    row.insert("pkg", toml_edit::value(node.name));
    row.insert("class", toml_edit::value(node.class()));
    row.insert("name", toml_edit::value(node.ros_name()));
    rows.push(row);
    std::fs::write(&path, doc.to_string())
        .wrap_err_with(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// Add `<exec_depend>{node}</exec_depend>` to the bringup's `package.xml`,
/// after its last dependency row (or before `<export>`), unless present.
fn add_exec_depend(bringup: &Path, node: &str) -> Result<()> {
    let path = bringup.join("package.xml");
    let Ok(xml) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    let row = format!("<exec_depend>{node}</exec_depend>");
    if xml.contains(&row) {
        return Ok(());
    }
    let anchor = ["</exec_depend>", "</depend>", "</build_depend>"]
        .iter()
        .filter_map(|t| xml.rfind(t).map(|i| i + t.len()))
        .max();
    let out = match anchor {
        Some(at) => format!("{}\n  {row}{}", &xml[..at], &xml[at..]),
        None => match xml.find("<export>").or_else(|| xml.find("</package>")) {
            Some(at) => format!("{}{row}\n  {}", &xml[..at], &xml[at..]),
            None => bail!("{}: no `</package>` to add `{row}` before", path.display()),
        },
    };
    std::fs::write(&path, out).wrap_err_with(|| format!("writing {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "nros-new-ws-{tag}-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    pub(super) fn talker(name: &str) -> NodePackage<'_> {
        NodePackage {
            name,
            template: Role::Talker,
            node_name: None,
            meta: PackageMeta::default(),
            lang: nros_lang::Language::Rust,
            force: false,
        }
    }

    /// Issue 2376 -- every role added with `--to` joins the bringup's
    /// contract with `params:` and its whole surface, per language, or the
    /// CMake road refuses the image's parameter store (the Tutorial's
    /// services chapter added four nodes and stopped at step 630).
    #[test]
    fn every_role_added_with_to_joins_the_contract_whole() {
        for lang in [nros_lang::Language::Rust, nros_lang::Language::C] {
            let ws = tmp(&format!("roles-{lang:?}"));
            let mut sensor = talker("sensor_node");
            sensor.lang = lang;
            scaffold_project(&WorkspaceProject {
                dir: ws.clone(),
                node: sensor,
                board: "linux",
                image_id: "linux",
                rmw: "zenoh",
                ros_edition: "humble",
                locator: None,
                main_stack: None,
            })
            .unwrap();
            for (name, role) in [
                ("monitor_node", Role::Listener),
                ("server_node", Role::Server),
                ("client_node", Role::Client),
                ("action_server_node", Role::ActionServer),
                ("action_client_node", Role::ActionClient),
            ] {
                let mut n = talker(name);
                n.template = role;
                n.lang = lang;
                scaffold_into_workspace(&ws, &n, Some("sensor_node_bringup")).unwrap();
            }
            let text =
                std::fs::read_to_string(ws.join("src/sensor_node_bringup/system.contract.yaml"))
                    .unwrap();
            let c: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).unwrap();
            let nodes = c["nodes"].as_mapping().unwrap();
            assert_eq!(nodes.len(), 6, "{text}");
            for (_, n) in nodes {
                assert!(n["params"].is_mapping(), "{text}");
            }
            let pair = |section: &str, name: &str, a: &str, b: &str| {
                let e = &c[section][name];
                (
                    e[a].as_sequence().map(Vec::len),
                    e[b].as_sequence().map(Vec::len),
                )
            };
            assert_eq!(pair("topics", "/chatter", "pub", "sub"), (Some(1), Some(1)));
            assert_eq!(
                c["services"]["/add_two_ints"]["server"][0].as_str(),
                Some("server_node/add_two_ints"),
                "{text}"
            );
            assert_eq!(
                c["services"]["/add_two_ints"]["client"][0].as_str(),
                Some("client_node/add_two_ints"),
                "{text}"
            );
            assert_eq!(
                c["actions"]["/fibonacci"]["type"].as_str(),
                Some("example_interfaces/action/Fibonacci")
            );
            assert_eq!(
                pair("actions", "/fibonacci", "server", "client"),
                (Some(1), Some(1)),
                "{text}"
            );
            assert!(c["nodes"]["server_node"]["srv"]["add_two_ints"].is_mapping());
            assert!(c["nodes"]["client_node"]["cli"]["add_two_ints"].is_mapping());
            // The timers the templates create, per language.
            let rust = lang == nros_lang::Language::Rust;
            let client_paths = c["nodes"]["client_node"]["paths"].as_mapping().unwrap();
            let (_, p) = client_paths.iter().next().unwrap();
            assert_eq!(
                p["trigger"]["timer"]["rate"].as_str(),
                Some(if rust { "1Hz" } else { "2Hz" }),
                "{text}"
            );
            for a in ["action_server_node", "action_client_node"] {
                assert_eq!(c["nodes"][a]["paths"].is_mapping(), !rust, "{a}: {text}");
            }
            assert!(
                text.starts_with("# What this image's node DECLARES"),
                "{text}"
            );
            assert!(!text.contains("\n\n\n"), "{text}");
            std::fs::remove_dir_all(&ws).unwrap();
        }
    }

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf()
    }

    /// Issue 2400 W4: the recorded floor is `floor_formula`'s, on the
    /// committed rows. Since issue 2402 they are `[[observed]]` rows over the
    /// bind walk, which the drift check re-walked for each (2026-11-15).
    #[test]
    fn a_rows_recorded_floor_is_the_check_formula() {
        let t = std::fs::read_to_string(repo_root().join("config/stack-floors.toml")).unwrap();
        let k = |s: &str| format!("{s}@nucleo-f767zi-zephyr");
        // Issue 2783: an upper-bound walk, so the stamp is the measured peak
        // (30,328 B) plus the margin.
        assert_eq!(
            recorded_floor(&t, &k("action-server/rust/zenoh")),
            Some(33368)
        );
        // Issue 2783: both walks are upper bounds (`upper_bound`), so these
        // stamp their measured peak (28,888 B and 11,876 B) plus the margin.
        assert_eq!(recorded_floor(&t, &k("talker/rust/zenoh")), Some(31784));
        assert_eq!(recorded_floor(&t, &k("talker/c/zenoh")), Some(13064));
        assert_eq!(recorded_floor(&t, &k("listener/rust/zenoh")), None);
    }

    /// An observed row's floor never drops below its `walk_floor`, the
    /// largest walk the image was seen to have under another callee order.
    #[test]
    fn a_rows_walk_floor_holds_the_recorded_floor() {
        let t = "margin_pct = 10\ndrift_rise_pct = 0\n[[observed]]\nimage = \"k\"\n\
                 role = \"OPEN\"\nstatic = 1000\nwalk_floor = 2000\n";
        assert_eq!(recorded_floor(t, "k"), Some(2200));
        let t = "margin_pct = 10\ndrift_rise_pct = 0\n[[observed]]\nimage = \"k\"\n\
                 role = \"OPEN\"\nstatic = 1000\n";
        assert_eq!(recorded_floor(t, "k"), Some(1104));
        // No tolerance stated: no stamp, never a silent 0 %.
        let t = "margin_pct = 10\n[[observed]]\nimage = \"k\"\nrole = \"OPEN\"\n\
                 static = 1000\n";
        assert_eq!(recorded_floor(t, "k"), None);
    }

    /// Issue 2783 (user ruling): a row whose static walk is an upper bound
    /// stamps its measured peak plus the margin, not the walk; a row without
    /// `upper_bound` still stamps the walk.
    #[test]
    fn an_upper_bound_rows_stamp_is_its_peak() {
        let t = "margin_pct = 8\ndrift_rise_pct = 0\n[[observed]]\nimage = \"k\"\n\
                 role = \"OPEN\"\nstatic = 69648\npeak = 28888\n\
                 upper_bound = \"a -> b (type)\"\n";
        assert_eq!(recorded_floor(t, "k"), Some(31200));
        let t = "margin_pct = 8\ndrift_rise_pct = 0\n[[observed]]\nimage = \"k\"\n\
                 role = \"OPEN\"\nstatic = 69648\npeak = 28888\n";
        assert_eq!(recorded_floor(t, "k"), Some(75224));
    }

    /// Issue 2834: a host image's row has no walk, so it stamps its peak plus
    /// the margin.
    #[test]
    fn an_unwalked_rows_stamp_is_its_peak() {
        let t = "margin_pct = 10\ndrift_rise_pct = 2\n[[observed]]\nimage = \"k\"\n\
                 role = \"OPEN\"\npeak = 20000\nunwalked = \"host libc\"\n";
        assert_eq!(recorded_floor(t, "k"), Some(22000));
    }

    /// Issue 2400 Ruling (C): the stamp carries the drift tolerance, read from
    /// the one `drift_rise_pct` key. For every committed observed row, a
    /// project stamped from it still holds the floor a build computes when its
    /// walk is the recorded max + `drift_rise_pct` (which the drift check
    /// passes as a note), and does NOT hold it at + 0.1 % more (which the
    /// drift check fails). So the check and the stamp cannot disagree.
    #[test]
    fn a_stamp_holds_every_walk_the_drift_check_passes() {
        let t = std::fs::read_to_string(repo_root().join("config/stack-floors.toml")).unwrap();
        let doc: toml::Value = toml::from_str(&t).unwrap();
        let margin = doc["margin_pct"].as_integer().unwrap();
        let rise = doc["drift_rise_pct"].as_integer().unwrap();
        let rows = doc["observed"].as_array().unwrap();
        let mut seen = 0;
        for row in rows.iter().filter(|r| r["role"].as_str() == Some("OPEN")) {
            let key = row["image"].as_str().unwrap();
            // Issue 2834 -- a host image's row records no walk to drift.
            if row.get("unwalked").is_some() {
                continue;
            }
            // Issue 2783: a row whose walk is an upper bound is sized from its
            // peak, by the build's check and the stamp alike, so the walk's
            // drift moves neither.
            if row.get("upper_bound").is_some() {
                let peak = row["peak"].as_integer().unwrap();
                assert_eq!(
                    recorded_floor(&t, key),
                    floor_formula(peak, margin),
                    "{key}: an upper-bound row stamps its peak + margin"
                );
                seen += 1;
                continue;
            }
            let stat = row["static"].as_integer().unwrap();
            let held = row
                .get("walk_floor")
                .and_then(toml::Value::as_integer)
                .unwrap_or(stat);
            let max = stat.max(held);
            let stamp = recorded_floor(&t, key).unwrap();
            // the largest walk the drift check passes: walk * 100 <= max * (100 + rise)
            let passes = max * (100 + rise) / 100;
            let built = floor_formula(passes, margin).unwrap();
            assert!(
                built <= stamp,
                "{key}: a walk of {passes} B passes drift but needs {built} B > the stamp {stamp} B"
            );
            // + 0.1 % more than the tolerance: drift fails, and the stamp no longer holds
            let fails = max * (1000 + 10 * rise + 1) / 1000 + 8;
            assert!(
                fails * 100 > max * (100 + rise),
                "{key}: {fails} B should fail drift"
            );
            assert!(
                floor_formula(fails, margin).unwrap() > stamp,
                "{key}: a walk of {fails} B, which drift fails, still fits the stamp {stamp} B"
            );
            seen += 1;
        }
        assert!(seen >= 4, "only {seen} observed OPEN rows");
    }

    /// The default is READ from the module's Kconfig, per language.
    #[test]
    fn the_zephyr_main_stack_default_is_the_modules_kconfig() {
        let r = repo_root();
        let b = "nucleo-f767zi-zephyr";
        // phase-557 W10: nucleo's measured Rust floor is above the generic
        // Rust default, so the module states a Rust-only line for it...
        assert_eq!(zephyr_main_stack_default(&r, b, true, "zenoh"), Some(33368));
        assert_eq!(zephyr_main_stack_default(&r, b, true, "xrce"), Some(33368));
        // ...which never reaches its C image...
        assert_eq!(
            zephyr_main_stack_default(&r, b, false, "zenoh"),
            Some(16384)
        );
        // ...nor another board's Rust image.
        assert_eq!(
            zephyr_main_stack_default(&r, "rpi-pico-w-zephyr", true, "zenoh"),
            Some(32768)
        );
        // a board that states its own wins
        assert_eq!(
            zephyr_main_stack_default(&r, "mps2-an385-zephyr", true, "zenoh"),
            Some(131072)
        );
        // GitHub #6785: a 64-bit board (its `rust_target` is aarch64) takes
        // the 64-bit rows, at the default optimization level, in both blocks.
        for rmw in ["zenoh", "xrce"] {
            assert_eq!(
                zephyr_main_stack_default(&r, "qemu-cortex-a53", true, rmw),
                Some(34064),
                "{rmw}"
            );
            assert_eq!(
                zephyr_main_stack_default(&r, "qemu-cortex-a53", false, rmw),
                Some(32768),
                "{rmw}"
            );
        }
    }

    /// GitHub #6785: the condition reader evaluates, and refuses what it does
    /// not know rather than guessing.
    #[test]
    fn a_kconfig_condition_is_evaluated_not_matched() {
        let f = |s: &str| match s {
            "A" => Some(true),
            "B" | "C" => Some(false),
            _ => None,
        };
        assert_eq!(kconfig_cond("A", &f), Some(true));
        assert_eq!(kconfig_cond("A && !B", &f), Some(true));
        assert_eq!(kconfig_cond("A && (B || C)", &f), Some(false));
        assert_eq!(kconfig_cond("B || A && !C", &f), Some(true));
        assert_eq!(kconfig_cond("!(A && B)", &f), Some(true));
        assert_eq!(kconfig_cond("A && UNKNOWN", &f), None, "an unknown symbol");
        assert_eq!(kconfig_cond("A && (B", &f), None, "unbalanced");
        assert_eq!(kconfig_cond("A & B", &f), None, "not an operator");
        assert_eq!(kconfig_cond("A B", &f), None, "trailing token");
    }

    /// Ruling (A)(3), for EVERY row: the image `nros new` makes from a measured
    /// template gets a main stack at or above its floor, either the board's
    /// default or the `os_config` the scaffold writes, and never below the
    /// default. A row added with a floor above its default is covered with no
    /// edit here.
    #[test]
    fn every_measured_template_gets_a_main_stack_at_its_floor() {
        let r = repo_root();
        let t = std::fs::read_to_string(r.join("config/stack-floors.toml")).unwrap();
        let doc: toml::Value = toml::from_str(&t).unwrap();
        let rows: Vec<toml::Value> = ["allowance", "observed"]
            .iter()
            .filter_map(|k| doc.get(*k).and_then(|v| v.as_array()).cloned())
            .flatten()
            .collect();
        assert!(!rows.is_empty());
        for row in &rows {
            let key = row["image"].as_str().unwrap();
            // A template key is `<template>/<lang>/<rmw>@<board>`; a
            // `<bringup>@<board>` key (an in-tree example) is no template.
            let Some((tmpl, board)) = key.split_once('@') else {
                continue;
            };
            let parts: Vec<&str> = tmpl.split('/').collect();
            let [_, lang, rmw] = parts.as_slice() else {
                continue;
            };
            let (lang, rmw) = (*lang, *rmw);
            let rust = nros_lang::Language::parse(lang).expect(key) == nros_lang::Language::Rust;
            let floor = recorded_floor(&t, key).expect(key);
            let default = zephyr_main_stack_default(&r, board, rust, rmw).expect(key);
            let got = template_main_stack(&r, key, true, rust, rmw, board);
            let stack = got.unwrap_or(default);
            assert!(
                stack >= floor,
                "{key}: {stack} B is below its floor {floor} B"
            );
            assert!(
                stack >= default,
                "{key}: {stack} B lowers the default {default} B"
            );
        }
        assert_eq!(
            template_main_stack(
                &r,
                "action-server/rust/zenoh@nucleo-f767zi-zephyr",
                true,
                true,
                "zenoh",
                "nucleo-f767zi-zephyr"
            ),
            // issue 2783: the walk is an upper bound, so the floor is the
            // measured peak, 30,328 B, plus the 10 % margin: 33,368 B, which
            // is the board's own Rust main-stack default, so no raise.
            None
        );
        assert_eq!(
            zephyr_main_stack_default(&r, "nucleo-f767zi-zephyr", true, "zenoh"),
            recorded_floor(&t, "action-server/rust/zenoh@nucleo-f767zi-zephyr")
        );
        // Since issue 2783 every measured template fits its board's default,
        // so none is raised; the raise itself is
        // `a_raised_template_states_its_stack_through_os_config`.
        // not a Zephyr board: the knob is not CONFIG_MAIN_STACK_SIZE
        assert_eq!(
            template_main_stack(
                &r,
                "action-server/rust/zenoh@nucleo-f767zi-zephyr",
                false,
                true,
                "zenoh",
                "nucleo-f767zi-zephyr"
            ),
            None
        );
    }

    #[test]
    fn a_raised_template_states_its_stack_through_os_config() {
        let ws = tmp("stackraise");
        let bringup = scaffold_project(&WorkspaceProject {
            dir: ws.clone(),
            node: talker("sensor_node"),
            board: "nucleo-f767zi-zephyr",
            image_id: "zephyr",
            rmw: "zenoh",
            ros_edition: "humble",
            locator: None,
            main_stack: Some(33368),
        })
        .unwrap();
        let sys = std::fs::read_to_string(bringup.join("system.toml")).unwrap();
        assert!(sys.contains("os_config = [\"stack.conf\"]"), "{sys}");
        let conf = std::fs::read_to_string(bringup.join("stack.conf")).unwrap();
        assert!(
            conf.lines().any(|l| l == "CONFIG_MAIN_STACK_SIZE=33368"),
            "{conf}"
        );
        // both readers still parse it
        let parsed: crate::orchestration::cargo_metadata_schema::SystemToml =
            toml::from_str(&sys).unwrap();
        assert_eq!(
            parsed.image["zephyr"].os_config,
            vec!["stack.conf".to_string()]
        );
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn a_workspace_name_gives_its_node_and_bringup() {
        assert_eq!(node_package_name("sensor_ws"), "sensor_node");
        assert_eq!(node_package_name("host_ws"), "host_node");
        assert_eq!(node_package_name("demo"), "demo_node");
        assert_eq!(node_package_name("my-robot_ws"), "my_robot_node");
        assert_eq!(node_package_name("cam_node"), "cam_node");
        assert_eq!(bringup_name("sensor_node"), "sensor_node_bringup");
    }

    /// RFC-0121 D4: the workspace holds a library node package and a bringup
    /// of `package.xml` + `system.toml`, with no `launch/` and no root build
    /// file; the node names no board and is no cargo root of its own.
    #[test]
    fn every_role_declares_no_parameters_and_its_one_endpoint() {
        // issue 2772 -- a role with no contract left its parameter store at
        // the default bounds. Every role, in every language, now states
        // `params: {}` and the endpoint it serves, marked external.
        for lang in [
            nros_lang::Language::Rust,
            nros_lang::Language::C,
            nros_lang::Language::Cpp,
        ] {
            for role in Role::ALL {
                let mut node = talker("x_node");
                node.template = role;
                node.lang = lang;
                let text = bringup_contract(&node);
                let doc: serde_yaml_ng::Value =
                    serde_yaml_ng::from_str(&text).expect("the contract parses");
                let n = &doc["nodes"]["x_node"];
                assert!(n["params"].is_mapping(), "{}: {text}", role.name());
                assert!(
                    n["params"].as_mapping().unwrap().is_empty(),
                    "{}: {text}",
                    role.name()
                );
                let (_, w) = contract_node_rows(&node);
                let entry = &doc[w.section][w.name];
                assert_eq!(entry["type"].as_str(), Some(w.type_), "{text}");
                assert_eq!(
                    entry[w.side][0].as_str(),
                    Some(format!("x_node/{}", w.local).as_str()),
                    "{text}"
                );
                assert!(entry["external"].as_str().is_some(), "{text}");
                assert_ne!(entry["external"].as_str(), Some(w.side), "{text}");
            }
        }
    }

    #[test]
    fn the_project_scaffold_writes_a_node_package_and_a_bringup() {
        let ws = tmp("project");
        let bringup = scaffold_project(&WorkspaceProject {
            dir: ws.clone(),
            node: talker("sensor_node"),
            board: "mps2-an385-baremetal",
            image_id: "baremetal",
            rmw: "zenoh",
            ros_edition: "humble",
            locator: Some("serial/UART_0#baudrate=115200".into()),
            main_stack: None,
        })
        .unwrap();
        assert_eq!(bringup, ws.join("src/sensor_node_bringup"));
        let node = ws.join("src/sensor_node");
        assert!(node.join("src/lib.rs").is_file());
        assert!(
            !node.join("src/main.rs").exists(),
            "a node package is a library"
        );
        let manifest = std::fs::read_to_string(node.join("Cargo.toml")).unwrap();
        assert!(!manifest.contains("[workspace]"), "{manifest}");
        assert!(!manifest.contains("nros_selection"), "{manifest}");
        assert!(!manifest.contains("mps2"), "{manifest}");
        assert!(!node.join("system.toml").exists());
        assert!(!node.join("nros.toml").exists());

        let mut entries: Vec<String> = std::fs::read_dir(&bringup)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        assert_eq!(
            entries,
            ["package.xml", "system.contract.yaml", "system.toml"]
        );
        // issue 2400 -- the image names the template its stack allowance is
        // measured under, by the one spelling, and both readers accept it.
        let key = stack_floor_template_key(
            Role::Talker,
            nros_lang::Language::Rust,
            "zenoh",
            "mps2-an385-baremetal",
        );
        assert_eq!(key, "talker/rust/zenoh@mps2-an385-baremetal");
        let leaf = nros_orchestration_ir::leaf_system::read_image(&bringup, "baremetal")
            .unwrap()
            .unwrap();
        assert_eq!(leaf.stack_floor_image.as_deref(), Some(key.as_str()));
        let doc: toml::Table =
            toml::from_str(&std::fs::read_to_string(bringup.join("system.toml")).unwrap()).unwrap();
        let block: crate::orchestration::image::ImageBlock =
            doc["image"]["baremetal"].clone().try_into().unwrap();
        assert_eq!(block.stack_floor_image.as_deref(), Some(key.as_str()));
        // RFC-0146 D5 -- the talker's image is a test that `nros test` runs
        // with nothing added, read the same by both readers.
        let test = leaf.test.expect("the talker's image is a test");
        assert_eq!(test.expect, ["Publishing:"]);
        assert_eq!(block.test, Some(test));

        // issue 2270 -- the contract states what the talker's code does, so
        // the first build sizes from it rather than from defaults.
        let contract: serde_yaml_ng::Value = serde_yaml_ng::from_str(
            &std::fs::read_to_string(bringup.join("system.contract.yaml")).unwrap(),
        )
        .unwrap();
        let node_c = &contract["nodes"]["sensor_node"];
        assert!(node_c["params"].as_mapping().is_some_and(|m| m.is_empty()));
        assert_eq!(
            node_c["pub"]["chatter"]["qos"]["durability"].as_str(),
            Some("volatile")
        );
        // A contract is the node's ENTITY declaration: the talker's 1 Hz
        // timer must be in it, or a contract-only derivation (any host where
        // the probe sidecar is not fresh) counts zero callbacks and the image
        // does not compile (phase-523 round two, on nros-0.6.0-nros7).
        assert_eq!(
            node_c["paths"]["on_tick"]["trigger"]["timer"]["rate"].as_str(),
            Some("1Hz")
        );
        assert_eq!(
            node_c["paths"]["on_tick"]["output"][0].as_str(),
            Some("chatter")
        );
        assert_eq!(
            contract["topics"]["/chatter"]["pub"][0].as_str(),
            Some("sensor_node/chatter")
        );
        // issue 2332 -- the reader is outside the workspace, so the resolver's
        // `[dangling-entity]` warning does not fire on a clean scaffold.
        assert_eq!(
            contract["topics"]["/chatter"]["external"].as_str(),
            Some("sub")
        );
        let sys: toml::Table =
            toml::from_str(&std::fs::read_to_string(bringup.join("system.toml")).unwrap()).unwrap();
        assert_eq!(sys["system"]["rmw"].as_str(), Some("zenoh"));
        let rows = sys["component"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["pkg"].as_str(), Some("sensor_node"));
        assert_eq!(rows[0]["class"].as_str(), Some("sensor_node::Talker"));
        assert_eq!(rows[0]["name"].as_str(), Some("sensor_node"));
        let img = &sys["image"]["baremetal"];
        assert_eq!(img["board"].as_str(), Some("mps2-an385-baremetal"));
        assert_eq!(
            img["locator"].as_str(),
            Some("serial/UART_0#baudrate=115200")
        );
        let pxml = std::fs::read_to_string(bringup.join("package.xml")).unwrap();
        assert!(
            pxml.contains("<exec_depend>sensor_node</exec_depend>"),
            "{pxml}"
        );
        assert!(!ws.join("Cargo.toml").exists() && !ws.join("CMakeLists.txt").exists());
        // The marker `nros::main!` walks up to from a generated entry, which
        // is its own `[workspace]` root: without it a west-built entry found
        // no packages ("pkg `…_bringup` not found in workspace `…/zephyr_entry`").
        assert!(ws.join(WORKSPACE_MARKER).is_file());
        let entry = ws.join("build/zephyr-zenoh/zephyr_entry");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(entry.join("Cargo.toml"), "[workspace]\n").unwrap();
        // (`$NROS_WORKSPACE_ROOT` outranks every marker, so a caller that set
        // it is asking a different question.)
        if std::env::var_os("NROS_WORKSPACE_ROOT").is_none() {
            assert_eq!(
                nros_pkg_index::detect_workspace_root(&entry).unwrap(),
                ws.canonicalize().unwrap()
            );
        }
        assert_eq!(enclosing_workspace(&ws), Some(ws.clone()));
        assert_eq!(
            enclosing_workspace(&ws.join("src/sensor_node")),
            Some(ws.clone())
        );
        std::fs::remove_dir_all(&ws).unwrap();
    }

    /// A C or C++ node package names no `DEPLOY`: `nros build` reads that
    /// token as the board a package is for, and the `DEPLOY linux` the
    /// standalone scaffold writes left the node out of every non-Linux cmake
    /// root ("no cmake packages in this workspace", the NuttX and FreeRTOS C
    /// chapters).
    #[test]
    fn a_c_or_cpp_node_package_names_no_deploy_target() {
        for lang in [nros_lang::Language::C, nros_lang::Language::Cpp] {
            let ws = tmp(&format!("deploy-{lang:?}"));
            let mut node = talker("nx_node");
            node.lang = lang;
            scaffold_project(&WorkspaceProject {
                dir: ws.clone(),
                node,
                board: "qemu-armv7a-nuttx",
                image_id: "nuttx",
                rmw: "zenoh",
                ros_edition: "humble",
                locator: None,
                main_stack: None,
            })
            .unwrap();
            let cmake = std::fs::read_to_string(ws.join("src/nx_node/CMakeLists.txt")).unwrap();
            assert!(cmake.contains("nano_ros_add_node("), "{lang:?}: {cmake}");
            assert!(
                !cmake.lines().any(|l| l.trim_start().starts_with("DEPLOY")),
                "{lang:?}: {cmake}"
            );
            std::fs::remove_dir_all(&ws).unwrap();
        }
    }

    // RFC-0146 D5.
    /// Only the talker template's image is a test: a listener prints nothing
    /// a test could wait for on its own.
    #[test]
    fn only_a_talker_project_s_image_carries_a_test() {
        for (role, has) in [
            (Role::Talker, true),
            (Role::Listener, false),
            (Role::Server, false),
        ] {
            let mut node = talker("probe_node");
            node.template = role;
            let text = bringup_system_toml(&WorkspaceProject {
                dir: PathBuf::from("/ws"),
                node,
                board: "mps2-an385-freertos",
                image_id: "freertos",
                rmw: "zenoh",
                ros_edition: "humble",
                locator: None,
                main_stack: None,
            });
            assert_eq!(
                text.contains("[image.freertos.test]"),
                has,
                "{role:?}: {text}"
            );
            let doc: crate::orchestration::cargo_metadata_schema::SystemToml =
                toml::from_str(&text).unwrap();
            doc.validate_image_networks().unwrap();
        }
    }

    /// `nros new <node> --to <bringup>` adds the package, its component row
    /// and its `<exec_depend>`; without `--to` no bringup changes.
    #[test]
    fn a_node_added_to_a_workspace_touches_a_bringup_only_with_to() {
        let ws = tmp("into");
        scaffold_project(&WorkspaceProject {
            dir: ws.clone(),
            node: talker("sensor_node"),
            board: "linux",
            image_id: "linux",
            rmw: "zenoh",
            ros_edition: "humble",
            locator: None,
            main_stack: None,
        })
        .unwrap();
        let sys_path = ws.join("src/sensor_node_bringup/system.toml");
        let before = std::fs::read_to_string(&sys_path).unwrap();
        assert!(!before.contains("locator"), "{before}");

        let mut lone = talker("lone_node");
        lone.template = Role::Listener;
        assert_eq!(scaffold_into_workspace(&ws, &lone, None).unwrap(), None);
        assert!(ws.join("src/lone_node/src/lib.rs").is_file());
        assert_eq!(std::fs::read_to_string(&sys_path).unwrap(), before);

        let mut monitor = talker("monitor_node");
        monitor.template = Role::Listener;
        let edited = scaffold_into_workspace(&ws, &monitor, Some("sensor_node_bringup"))
            .unwrap()
            .unwrap();
        assert_eq!(edited, ws.join("src/sensor_node_bringup"));
        let after = std::fs::read_to_string(&sys_path).unwrap();
        assert!(after.starts_with(&before[..before.find("[[component]]").unwrap()]));
        let sys: toml::Table = toml::from_str(&after).unwrap();
        let rows = sys["component"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["pkg"].as_str(), Some("monitor_node"));
        assert_eq!(rows[1]["class"].as_str(), Some("monitor_node::Listener"));
        let pxml = std::fs::read_to_string(ws.join("src/sensor_node_bringup/package.xml")).unwrap();
        assert!(
            pxml.contains("<exec_depend>monitor_node</exec_depend>"),
            "{pxml}"
        );
        assert_eq!(pxml.matches("<exec_depend>").count(), 2, "{pxml}");

        // Issue 2376 -- the contract names every node, or the CMake road
        // refuses to size the parameter store: the listener's rows join it.
        let contract_path = ws.join("src/sensor_node_bringup/system.contract.yaml");
        let text = std::fs::read_to_string(&contract_path).unwrap();
        let contract: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).unwrap();
        let m = &contract["nodes"]["monitor_node"];
        assert!(m["params"].is_mapping(), "{text}");
        assert_eq!(
            m["sub"]["chatter"]["qos"]["durability"].as_str(),
            Some("volatile"),
            "{text}"
        );
        assert!(contract["nodes"]["sensor_node"]["params"].is_mapping());
        let t = &contract["topics"]["/chatter"];
        assert_eq!(t["pub"][0].as_str(), Some("sensor_node/chatter"), "{text}");
        assert_eq!(t["sub"][0].as_str(), Some("monitor_node/chatter"), "{text}");
        assert_eq!(t["external"].as_str(), Some("sub"), "{text}");
        assert!(
            text.find("    pub: [").unwrap() < text.find("    sub: [").unwrap(),
            "{text}"
        );
        assert!(text.contains("# What this image's node DECLARES"), "{text}");
        assert!(!text.contains("\n\n\n"), "{text}");

        // A second row for the same package, and an unknown bringup, refuse.
        let mut again = talker("monitor_node");
        again.force = true;
        assert!(scaffold_into_workspace(&ws, &again, Some("sensor_node_bringup")).is_err());
        let e = scaffold_into_workspace(&ws, &talker("x_node"), Some("nope"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("sensor_node_bringup"), "{e}");
        std::fs::remove_dir_all(&ws).unwrap();
    }
}

#[cfg(test)]
mod c_family_into_workspace_tests {
    use super::{
        tests::{talker, tmp},
        *,
    };

    /// Issue 2376 — `--to` a bringup whose image board has no entry family
    /// refuses a C node before writing its package. (Bare metal was that board
    /// until phase-553 W4; it has a family now, so an out-of-tree key stands in.)
    #[test]
    fn a_c_node_into_a_bringup_with_no_entry_family_is_refused_before_anything_is_written() {
        let ws = tempfile::tempdir().unwrap();
        let bringup = ws.path().join("src/demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"demo\"\n\n[image.custom]\nboard = \"mps2-an385-custom\"\n",
        )
        .unwrap();
        assert_eq!(image_boards(&bringup).unwrap(), vec!["mps2-an385-custom"]);
        let e = crate::cmd::new::refuse_c_family_without_entry(
            nros_lang::Language::C,
            "mps2-an385-custom",
        )
        .unwrap_err();
        assert!(e.to_string().contains("mps2-an385-freertos"));
        assert!(!ws.path().join("src/listener").exists());
    }

    // GitHub #3857 (issues 2565, 2599).
    /// A Rust node added with `--to` to a bringup that also runs a C node
    /// gets no CMake file and keeps its cargo build type: the image that
    /// builds through CMake registers it from the `[[component]]` row, which
    /// is what the shared rule derives from the files `nros new` wrote.
    #[test]
    fn a_rust_node_in_a_mixed_bringup_needs_no_cmake_file() {
        let ws = tmp("mixed-rust");
        let mut c_node = talker("sensor_node");
        c_node.lang = nros_lang::Language::C;
        scaffold_project(&WorkspaceProject {
            dir: ws.clone(),
            node: c_node,
            board: "linux",
            image_id: "linux",
            rmw: "zenoh",
            ros_edition: "humble",
            locator: None,
            main_stack: None,
        })
        .unwrap();
        let beat = talker("beat_node");
        scaffold_into_workspace(&ws, &beat, Some("sensor_node_bringup")).unwrap();
        let r = ws.join("src/beat_node");
        assert!(r.join("Cargo.toml").is_file());
        assert!(!r.join("CMakeLists.txt").exists(), "no shim is written");
        let xml = std::fs::read_to_string(r.join("package.xml")).unwrap();
        assert!(!xml.contains("nros_cmake"), "{xml}");
        let derived = crate::builder::cargo_node::derived_registrations(
            &ws.join("src/sensor_node_bringup"),
            [("beat_node", r.as_path())],
        )
        .unwrap();
        assert_eq!(derived.len(), 1, "{derived:?}");
        assert_eq!(derived[0].package, "beat_node");
        let _ = std::fs::remove_dir_all(&ws);
    }
}

/// phase-583 W4 -- the image-key grammar's Rust twin agrees with the walker's.
#[cfg(test)]
mod stack_floor_key_tests {
    use super::*;

    #[test]
    fn the_three_shapes_are_told_apart_by_slashes() {
        assert_eq!(
            stack_floor_key_shape("talker/rust/zenoh@nucleo-f767zi-zephyr"),
            Some(StackFloorKey::Template)
        );
        assert_eq!(
            stack_floor_key_shape("fc_bringup@mps2-an385"),
            Some(StackFloorKey::Bringup)
        );
        assert_eq!(
            stack_floor_key_shape("two_programs/prog-b@linux"),
            Some(StackFloorKey::Program {
                exe: "prog-b".into()
            })
        );
        assert_eq!(stack_floor_key_shape("a/b/c/d@x"), None);
        // `Language::parse`'s aliases are no key spelling: the walker's grammar
        // takes only `rust|c|cpp`.
        assert_eq!(stack_floor_key_shape("talker/cxx/zenoh@b1"), None);
        assert_eq!(stack_floor_key_shape("no_board"), None);
    }

    #[test]
    fn a_stamped_template_key_parses_as_a_template() {
        let k = stack_floor_template_key(Role::Talker, nros_lang::Language::Rust, "zenoh", "b1");
        assert_eq!(stack_floor_key_shape(&k), Some(StackFloorKey::Template));
    }

    #[test]
    fn only_a_program_key_moves_the_report() {
        let b = std::path::Path::new("/b/nros/stack-floor");
        assert_eq!(stack_floor_report_path(b, "e/p@x"), b.join("p/report.json"));
        assert_eq!(
            stack_floor_report_path(b, "talker/rust/zenoh@x"),
            b.join("report.json")
        );
        assert_eq!(stack_floor_report_path(b, ""), b.join("report.json"));
    }

    #[test]
    fn each_road_names_its_own_report_dir() {
        use crate::cmd::build_next::BuildOutput;
        let cmake = BuildOutput::CMake {
            build_dir: "/w/build/x/cmake".into(),
            executable: None,
            owned_entry: None,
        };
        assert_eq!(
            cmake.stack_floor_dir(),
            Some("/w/build/x/cmake/nros/stack-floor".into())
        );
        let west = BuildOutput::West {
            build_dir: Some("/w/build/z".into()),
            programs: Vec::new(),
        };
        assert_eq!(
            west.stack_floor_dir(),
            Some("/w/build/z/nros/stack-floor".into())
        );
        assert_eq!(
            BuildOutput::West {
                build_dir: None,
                programs: Vec::new()
            }
            .stack_floor_dir(),
            None
        );
        let cargo = BuildOutput::Cargo {
            target_dir: "/w/target".into(),
            triple: Some("thumbv7m-none-eabi".into()),
            profile_dir: "debug".into(),
            bin: Some("app".into()),
        };
        assert_eq!(
            cargo.stack_floor_dir(),
            Some("/w/target/nros-stack-floor/thumbv7m-none-eabi/debug/app".into())
        );
        // #6524 -- a second image in the same target dir gets its own dir.
        let other = BuildOutput::Cargo {
            target_dir: "/w/target".into(),
            triple: Some("thumbv7m-none-eabi".into()),
            profile_dir: "debug".into(),
            bin: Some("listener".into()),
        };
        assert_ne!(other.stack_floor_dir(), cargo.stack_floor_dir());
        let host = BuildOutput::Cargo {
            target_dir: "/w/target".into(),
            triple: None,
            profile_dir: "debug".into(),
            bin: Some("app".into()),
        };
        assert_eq!(
            host.stack_floor_dir(),
            Some("/w/target/nros-stack-floor/host/debug/app".into())
        );
    }
}
