//! `nros new --image/--host <name>` scaffolder (RFC-0004 home).
//!
//! Materializes an `[image.<name>]` or `[host.<name>]` inside the bringup package's
//! `system.toml` — the RFC-0004 §4 single source of truth for what is built and where.
//! (The Phase-172 root `nros.toml` model this used to write is retired; see
//! `docs/issues/0051-deploy-target-ssot-split-root-nros-toml-vs-system-toml.md`.)
//!
//! The edit is surgical (`toml_edit`, preserving the rest of the file). The
//! bringup `system.toml` is located the same way `nros_config` discovers
//! bringup packages: a workspace with exactly one on-disk-`system.toml` bringup
//! uses it implicitly; a workspace with several requires `--bringup <pkg>`.

use std::path::PathBuf;

use eyre::{Result, WrapErr, bail, eyre};
use toml_edit::{DocumentMut, Item, Table, value};

use crate::orchestration::{cargo_metadata_schema::SystemToml, nros_config::NrosConfig};

/// Which table this scaffold writes.
///
/// Issue 0951 — `[deploy.*]` conflated a MACHINE with a BUILD, and the
/// scaffolder inherited the conflation: it wrote `board` (a build fact) into a
/// block whose `kind = "self"` said "machine". The two are separate tables now,
/// so the scaffolder has to know which one it is making.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaffoldTable {
    /// `[image.<name>]` — a buildable image.
    Image,
    /// `[host.<name>]` — a machine nodes run on.
    Host,
}

impl ScaffoldTable {
    fn key(self) -> &'static str {
        match self {
            ScaffoldTable::Image => "image",
            ScaffoldTable::Host => "host",
        }
    }
}

pub struct DeployScaffold {
    pub name: String,
    /// Which table to write. A `kind = "self"` deploy was a machine
    /// ([`ScaffoldTable::Host`]); everything else was a board build
    /// ([`ScaffoldTable::Image`]).
    pub table: ScaffoldTable,
    /// `--target`: the rustc triple. ACCEPTED AND IGNORED — the board
    /// descriptor states it, and `[image.*]` deliberately carries no `target`
    /// (RFC-0065 D9). Kept only so an existing invocation warns instead of
    /// failing on an unknown flag.
    pub target: Option<String>,
    pub board: Option<String>,
    /// `--from-launch <path>`: also set the bringup `[system].default_launch`
    /// (RFC-0004 field) so the system + deploy bootstrap together.
    pub from_launch: Option<String>,
    /// `--from-profile <name>`: base the new target on an existing
    /// block of the same table in the same `system.toml` (forks its fields).
    pub from_profile: Option<String>,
    /// Workspace root to discover the bringup package under.
    pub workspace_root: PathBuf,
    /// `--bringup <pkg>`: pick a specific bringup package when the workspace
    /// exposes more than one.
    pub bringup: Option<String>,
    pub force: bool,
}

pub fn scaffold_deploy(s: &DeployScaffold) -> Result<()> {
    let system_toml = locate_bringup_system_toml(s)?;

    // 1. Surgically edit the bringup system.toml (idempotent unless --force).
    let raw = nros_system_include::read_own_text(&system_toml)
        .wrap_err_with(|| format!("read {}", system_toml.display()))?;
    let mut doc: DocumentMut = raw
        .parse()
        .wrap_err_with(|| format!("parse {}", system_toml.display()))?;

    let table = s.table.key();
    if doc.get(table).and_then(|d| d.get(&s.name)).is_some() && !s.force {
        bail!(
            "[{table}.{}] already exists in {} — pass --force to overwrite",
            s.name,
            system_toml.display()
        );
    }
    if s.target.is_some() {
        eprintln!(
            // See RFC-0065 D9.
            "nros new: --target is ignored. The board descriptor states the rustc \
             triple, so `[image.*]` does not carry one; pass --board \
             and the triple follows."
        );
    }
    if s.table == ScaffoldTable::Host && s.board.is_some() {
        bail!(
            "--board with a machine: a host says WHERE nodes run, and a board is \
             what an image is BUILT for. Scaffold the image instead \
             (`nros new --image {} --board <board>`), or drop --board.",
            s.name
        );
    }

    // Issue 3040 — an image puts every component of this bringup on its board,
    // so each component's language must have an entry there: the same one check
    // `nros new --board` and `nros new <node> --to` ask, before anything is
    // written.
    if s.table == ScaffoldTable::Image
        && let Some(board) = &s.board
    {
        refuse_components_on_board(&doc, &s.workspace_root, board)?;
    }

    // `--from-launch`: set the RFC-0004 `[system].default_launch` field.
    if let Some(launch) = &s.from_launch {
        doc["system"]["default_launch"] = value(launch.clone());
    }

    // `--from-profile`: fork an existing target; else build a fresh table.
    match &s.from_profile {
        Some(from) => clone_profile(&mut doc, s, from)?,
        None => write_scaffold_table(&mut doc, s),
    }

    // Validate the result before writing it back, so a scaffold never leaves an
    // invalid `system.toml` behind.
    let _: SystemToml = toml::from_str(&doc.to_string())
        .wrap_err("scaffolded system.toml failed to parse as a system spec")?;
    std::fs::write(&system_toml, doc.to_string())
        .wrap_err_with(|| format!("write {}", system_toml.display()))?;

    eprintln!(
        "nros new: added [{table}.{}] to {}",
        s.name,
        system_toml.display()
    );
    match s.table {
        ScaffoldTable::Image => eprintln!("  build it with `nros build {}`", s.name),
        ScaffoldTable::Host => eprintln!(
            "  place nodes on it with `nodes = [...]`; an image selects it \
             through its `args`"
        ),
    }
    Ok(())
}

/// Each `[[component]]`'s package, found by name among the workspace's
/// packages, checked against `board` by [`crate::cmd::new::refuse_node_on_board`].
/// Its language is its package's (`Cargo.toml` Rust, `CMakeLists.txt` C/C++).
/// A component whose package the scan does not find is left to the build.
fn refuse_components_on_board(doc: &DocumentMut, ws: &std::path::Path, board: &str) -> Result<()> {
    let pkgs: Vec<String> = doc
        .get("component")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flat_map(|t| t.iter())
        .filter_map(|c| c.get("pkg")?.as_str().map(str::to_string))
        .collect();
    if pkgs.is_empty() {
        return Ok(());
    }
    // The workspace's package roots (issue 3121): `src/` and `package_paths`,
    // or the workspace itself when it keeps no `src/`.
    let src = ws.join("src"); // source-root: resolver-home
    let home = if src.is_dir() { src.as_path() } else { ws };
    let mut found: Vec<cargo_nano_ros::provider_scan::WorkspacePackage> = Vec::new();
    for root in crate::cmd::ws::package_root_dirs(ws, &[], home)? {
        let (pkgs, _) = cargo_nano_ros::provider_scan::scan_workspace_packages(&root)
            .map_err(|e| eyre!("scan workspace packages under {}: {e:#}", root.display()))?;
        for p in pkgs {
            if !found.iter().any(|q| q.dir == p.dir) {
                found.push(p);
            }
        }
    }
    let catalog = crate::cmd::new::load_root_catalog().ok().map(|(_, c)| c);
    let desc = catalog
        .as_ref()
        .and_then(|c| c.descriptors().iter().find(|d| d.answers_to(board)));
    for pkg in &pkgs {
        let Some(p) = found.iter().find(|p| &p.name == pkg) else {
            continue;
        };
        if let Some(lang) = crate::cmd::leaf_kconfig::package_language(&p.dir) {
            crate::cmd::new::refuse_node_on_board(lang, board, desc)
                .wrap_err_with(|| format!("component `{pkg}` on image board `{board}`"))?;
        }
    }
    Ok(())
}

/// Discover the bringup package's `system.toml` to edit, the same way
/// `nros_config` discovers bringup packages.
fn locate_bringup_system_toml(s: &DeployScaffold) -> Result<PathBuf> {
    let cfg = NrosConfig::from_workspace(&s.workspace_root).wrap_err_with(|| {
        format!(
            "discover bringup packages under {}",
            s.workspace_root.display()
        )
    })?;

    let mut candidates: Vec<(String, PathBuf)> = cfg
        .bringup_packages
        .into_iter()
        .map(|(name, e)| (name, e.system_toml_path))
        .collect();
    candidates.sort();

    if let Some(want) = &s.bringup {
        return candidates
            .into_iter()
            .find(|(name, _)| name == want)
            .map(|(_, path)| path)
            .ok_or_else(|| {
                eyre!(
                    "--bringup {want}: no bringup package named `{want}` with a \
                     system.toml under {}",
                    s.workspace_root.display()
                )
            });
    }

    match candidates.len() {
        0 => bail!(
            "no bringup package with a system.toml under {} — create one first \
             (`nros new system <name>_bringup --components <...>`); \
             `nros new --image`/`--host` only adds a block to an existing system.toml",
            s.workspace_root.display()
        ),
        1 => Ok(candidates.into_iter().next().unwrap().1),
        _ => {
            let names: Vec<&str> = candidates.iter().map(|(n, _)| n.as_str()).collect();
            bail!(
                "workspace under {} exposes multiple bringup packages ({}) — \
                 pass --bringup <pkg> to pick one",
                s.workspace_root.display(),
                names.join(", ")
            )
        }
    }
}

/// Fork an existing block of the SAME table into `<table>.<name>`, then apply
/// any explicit `--board` override.
fn clone_profile(doc: &mut DocumentMut, s: &DeployScaffold, from: &str) -> Result<()> {
    let table = s.table.key();
    let base = doc
        .get(table)
        .and_then(|d| d.get(from))
        .and_then(|i| i.as_table())
        .ok_or_else(|| eyre!("--from-profile: no [{table}.{from}] to fork"))?
        .clone();

    let mut forked = base;
    if let Some(board) = &s.board {
        forked["board"] = value(board.clone());
    }

    insert_block(doc, table, &s.name, forked);
    Ok(())
}

/// Build the `<table>.<name>` block programmatically (toml_edit preserves the
/// rest of the file).
///
/// A host gets an EMPTY table on purpose: no `nodes` means "every node", which
/// is what a single machine means, and writing a `nodes = []` would say the
/// opposite of what it looks like.
fn write_scaffold_table(doc: &mut DocumentMut, s: &DeployScaffold) {
    let mut t = Table::new();
    if s.table == ScaffoldTable::Image
        && let Some(board) = &s.board
    {
        t["board"] = value(board.clone());
    }
    insert_block(doc, s.table.key(), &s.name, t);
}

/// Insert `[<table>.<name>]` as a block table under the implicit `[<table>]`
/// super-table (idempotent — removes any existing entry first).
fn insert_block(doc: &mut DocumentMut, table: &str, name: &str, block: Table) {
    let parent = doc
        .entry(table)
        .or_insert_with(|| Item::Table(Table::new()));
    let parent = parent
        .as_table_mut()
        .unwrap_or_else(|| panic!("[{table}] must be a table"));
    parent.set_implicit(true);
    parent.remove(name); // idempotent / --force
    parent.insert(name, Item::Table(block));
}

#[cfg(test)]
mod component_board_tests {
    use super::refuse_components_on_board;
    use toml_edit::DocumentMut;

    /// A workspace with one component package `pkg`, Rust or C++ by which
    /// build file it holds.
    fn ws_with(lang_file: &str) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let pkg = t.path().join("src/talker_node");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("package.xml"),
            "<package format=\"3\"><name>talker_node</name><version>0.1.0</version>\
             <description>x</description><maintainer email=\"a@b.c\">a</maintainer>\
             <license>Apache-2.0</license></package>\n",
        )
        .unwrap();
        std::fs::write(pkg.join(lang_file), "").unwrap();
        t
    }

    fn doc() -> DocumentMut {
        "[system]\nname = \"x\"\n[[component]]\npkg = \"talker_node\"\n"
            .parse()
            .unwrap()
    }

    /// Issue 3040 — `nros new --image <id> --board <b>` asks the same check:
    /// a Rust component cannot go on a board with no Rust entry, a C++ one can,
    /// and a Rust one still goes on the host board.
    #[test]
    fn an_image_board_is_checked_against_each_components_language() {
        let rust = ws_with("Cargo.toml");
        let e = refuse_components_on_board(&doc(), rust.path(), "s32z270-freertos").unwrap_err();
        let e = format!("{e:#}");
        assert!(e.contains("talker_node") && e.contains("--lang cpp"), "{e}");
        refuse_components_on_board(&doc(), rust.path(), "linux").unwrap();
        let cpp = ws_with("CMakeLists.txt");
        refuse_components_on_board(&doc(), cpp.path(), "s32z270-freertos").unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const SYSTEM_TOML: &str = "\
[system]
name = \"demo\"
rmw = \"zenoh\"
domain_id = 0

[[component]]
pkg = \"talker_pkg\"
class = \"talker_pkg::TalkerNode\"
name = \"talker\"
";

    /// Stage a Path-A bringup workspace (package.xml + system.toml, no
    /// Cargo.toml) so `NrosConfig::from_workspace` discovers it without
    /// invoking cargo.
    fn temp_ws(tag: &str) -> (PathBuf, PathBuf) {
        let root = crate::test_support::scratch_dir(tag);
        let bringup = root.join("demo_bringup");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::write(
            bringup.join("package.xml"),
            "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>demo_bringup</name>\n</package>\n",
        )
        .unwrap();
        std::fs::write(bringup.join("system.toml"), SYSTEM_TOML).unwrap();
        (root, bringup.join("system.toml"))
    }

    fn reload(system_toml: &Path) -> SystemToml {
        let raw = std::fs::read_to_string(system_toml).expect("read");
        toml::from_str(&raw).expect("reparse system.toml")
    }

    fn scaffold(root: &Path, name: &str, table: ScaffoldTable) -> DeployScaffold {
        DeployScaffold {
            name: name.into(),
            table,
            target: None,
            board: None,
            from_launch: None,
            from_profile: None,
            workspace_root: root.to_path_buf(),
            bringup: None,
            force: false,
        }
    }

    #[test]
    fn writes_the_block_into_the_bringup_system_toml() {
        let (root, system_toml) = temp_ws("nros-scaffold-sys");
        scaffold_deploy(&scaffold(&root, "native", ScaffoldTable::Host)).expect("scaffold");

        let sys = reload(&system_toml);
        let d = sys.host.get("native").expect("[host.native] written");
        // A host is an EMPTY table: no `nodes` means "every node", which is
        // what a single machine means.
        assert!(d.nodes.is_empty());
        assert!(d.launch.is_none());
        // No root nros.toml is ever created.
        assert!(!root.join("nros.toml").exists());
        // No vendor-dir scaffolding.
        assert!(!root.join("deploy").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn preserves_existing_system_and_components() {
        let (root, system_toml) = temp_ws("nros-scaffold-preserve");
        scaffold_deploy(&scaffold(&root, "native", ScaffoldTable::Host)).unwrap();
        scaffold_deploy(&scaffold(&root, "qemu", ScaffoldTable::Image)).unwrap();

        let sys = reload(&system_toml);
        assert_eq!(sys.system.name, "demo");
        assert_eq!(sys.system.rmw.as_deref(), Some("zenoh"));
        assert_eq!(sys.components.len(), 1);
        assert!(sys.host.contains_key("native"));
        assert!(sys.image.contains_key("qemu"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_duplicate_without_force() {
        let (root, _) = temp_ws("nros-scaffold-dup");
        scaffold_deploy(&scaffold(&root, "native", ScaffoldTable::Host)).unwrap();
        assert!(scaffold_deploy(&scaffold(&root, "native", ScaffoldTable::Host)).is_err());

        let mut forced = scaffold(&root, "native", ScaffoldTable::Host);
        forced.force = true;
        scaffold_deploy(&forced).expect("force overwrites");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn from_launch_sets_system_default_launch() {
        let (root, system_toml) = temp_ws("nros-scaffold-launch");
        let mut s = scaffold(&root, "native", ScaffoldTable::Host);
        s.from_launch = Some("demo.launch.xml".into());
        scaffold_deploy(&s).expect("scaffold");

        let sys = reload(&system_toml);
        assert_eq!(
            sys.system.default_launch.as_deref(),
            Some("demo.launch.xml")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// An image carries a board; a host must not. `--board` with `--host` is a
    /// category error, refused with the command that would have been right.
    #[test]
    fn a_board_on_a_host_is_refused() {
        let (root, _) = temp_ws("nros-scaffold-host-board");
        let mut s = scaffold(&root, "native", ScaffoldTable::Host);
        s.board = Some("mps2-an385-freertos".into());
        let err = scaffold_deploy(&s).unwrap_err().to_string();
        assert!(err.contains("--image native"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The scaffolded block must round-trip through the real schema — a
    /// scaffolder that emits something `SystemToml` rejects is worse than no
    /// scaffolder, because the damage lands in the user's file.
    #[test]
    fn an_image_names_its_board_and_reparses() {
        let (root, system_toml) = temp_ws("nros-scaffold-image");
        let mut s = scaffold(&root, "fw", ScaffoldTable::Image);
        s.board = Some("mps2-an385-freertos".into());
        scaffold_deploy(&s).expect("scaffold");

        let sys = reload(&system_toml);
        let img = sys.image.get("fw").expect("[image.fw] written");
        assert_eq!(img.board.as_deref(), Some("mps2-an385-freertos"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn from_profile_forks_an_existing_target() {
        let (root, system_toml) = temp_ws("nros-scaffold-fork");
        let mut base = scaffold(&root, "qemu", ScaffoldTable::Image);
        base.board = Some("mps2_an385".into());
        scaffold_deploy(&base).unwrap();

        let fork = DeployScaffold {
            name: "qemu2".into(),
            table: ScaffoldTable::Image,
            target: None,
            board: None,
            from_launch: None,
            from_profile: Some("qemu".into()),
            workspace_root: root.clone(),
            bringup: None,
            force: false,
        };
        scaffold_deploy(&fork).expect("fork");

        let sys = reload(&system_toml);
        let forked = sys.image.get("qemu2").expect("forked image");
        assert_eq!(forked.board.as_deref(), Some("mps2_an385")); // inherited

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn from_profile_errors_on_missing_base() {
        let (root, _) = temp_ws("nros-scaffold-fork-miss");
        let mut s = scaffold(&root, "x", ScaffoldTable::Image);
        s.from_profile = Some("ghost".into());
        let err = scaffold_deploy(&s).unwrap_err().to_string();
        assert!(err.contains("no [image.ghost]"), "{err}");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn errors_without_a_bringup_system_toml() {
        let root = crate::test_support::scratch_dir("scaffold-noboot");
        std::fs::create_dir_all(&root).unwrap();
        let err = scaffold_deploy(&scaffold(&root, "x", ScaffoldTable::Host))
            .unwrap_err()
            .to_string();
        assert!(err.contains("no bringup package"), "{err}");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn requires_bringup_selector_when_multiple() {
        let root = crate::test_support::scratch_dir("scaffold-multi");
        let _ = std::fs::remove_dir_all(&root);
        for name in ["alpha_bringup", "beta_bringup"] {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("package.xml"),
                format!(
                    "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>{name}</name>\n</package>\n"
                ),
            )
            .unwrap();
            std::fs::write(dir.join("system.toml"), SYSTEM_TOML).unwrap();
        }

        // Ambiguous → error naming the candidates.
        let err = scaffold_deploy(&scaffold(&root, "native", ScaffoldTable::Host))
            .unwrap_err()
            .to_string();
        assert!(err.contains("multiple bringup packages"), "{err}");

        // --bringup disambiguates.
        let mut s = scaffold(&root, "native", ScaffoldTable::Host);
        s.bringup = Some("beta_bringup".into());
        scaffold_deploy(&s).expect("explicit --bringup scaffolds");
        let sys = reload(&root.join("beta_bringup/system.toml"));
        assert!(sys.host.contains_key("native"));
        // The other bringup is untouched.
        let other = reload(&root.join("alpha_bringup/system.toml"));
        assert!(other.host.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }
}
