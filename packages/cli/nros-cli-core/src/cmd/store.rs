//! `nros store list` / `nros store gc` — phase-440 W6, RFC-0095 D11.
//!
//! The store is additive by design, so it grows and nothing shrinks it. These
//! are the two verbs that make that survivable, and they are deliberately dumb:
//! `list` reports, `gc` proposes. The reasoning lives in
//! [`crate::orchestration::store`]; what belongs HERE is why the flags are shaped
//! the way they are.
//!
//! **`--dry-run` is the default, and removing requires `--delete`.** Not a
//! preference — a store holds a 4 G workspace shared by three projects
//! (RFC-0095 D2), and that is precisely the thing nobody wants deleted by a flag
//! they misread. The inverse default would make the destructive path the one you
//! reach by typing LESS.
//!
//! **`--delete` refuses when no pin file was consulted.** "No pin names this"
//! and "I found nothing that could name anything" are different answers and used
//! to be indistinguishable in every tool that has made this mistake. A store is
//! shared between projects while pins are per-project, so `gc --delete` run from
//! `/tmp` can see no pins at all — and that is the case where deleting is most
//! likely to take out somebody's toolchain.

use std::path::PathBuf;

use clap::{Args as ClapArgs, Subcommand};
use eyre::{Result, bail};

use crate::orchestration::store::{self, Entry, GcPlan, KeepReason, format_age, format_size};

#[derive(Debug, ClapArgs)]
pub struct Args {
    #[command(subcommand)]
    pub command: Sub,
}

#[derive(Debug, Subcommand)]
pub enum Sub {
    /// What the store holds: name, version, size, when it was last read.
    List(ListArgs),

    /// Propose (and, with `--delete`, perform) removal of unused entries.
    /// Dry-run by default.
    Gc(GcArgs),
}

#[derive(Debug, ClapArgs)]
pub struct ListArgs {
    /// Store root. Defaults to `$NROS_HOME`, else `~/.nros`.
    // Never an absolute literal (RFC-0095 D2).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Also measure each entry: its size and when it was last used. This
    /// reads every file in the store, which takes minutes on a large one
    #[arg(long)]
    pub usage: bool,
    /// List what can be installed instead: every board, toolchain and SDK
    /// package the index names.
    // RFC-0133 D3 -- lowered to `setup --list` (`user::lower`).
    #[arg(long, conflicts_with = "root")]
    pub available: bool,
    /// Print one JSON object instead of a table
    // `--available` lists the index, which has no JSON shape yet.
    #[arg(long, conflicts_with = "available")]
    pub json: bool,
}

/// The `--json` schema of `nros toolchain list` (RFC-0133 D1, phase-569
/// W5c). Adding a key keeps the version; removing or renaming one is a new
/// version.
pub const LIST_SCHEMA: &str = "nros.toolchain.list.v1";

/// One store entry, as `list --json` reports it. The three measured keys
/// (`size_bytes`, `last_used`, `evidence`) are present only with `--usage`,
/// which is what reads every file of the entry (issue 2999).
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct EntryItem {
    /// `<category>[/<name>][/<version>]`, as the table's ENTRY column and
    /// `nros toolchain remove` spell it.
    pub entry: String,
    pub category: &'static str,
    pub name: Option<String>,
    pub version: String,
    pub path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// Seconds since the Unix epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used: Option<u64>,
    /// `read` or `install`: what `last_used` is evidence of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<&'static str>,
    /// `installed`, `legacy-flat`, `source-tree` or `unmanaged`.
    pub state: &'static str,
}

impl EntryItem {
    /// A measured entry (`--usage`).
    fn of(e: &Entry) -> Self {
        Self {
            entry: e.display_id(),
            category: e.category.label(),
            name: e.name.clone(),
            version: e.version.clone(),
            path: e.path.clone(),
            size_bytes: Some(e.size_bytes),
            last_used: Some(
                e.last_used
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
            ),
            evidence: Some(e.evidence.label()),
            state: e.state.label(),
        }
    }

    /// An unmeasured entry: what directory names alone say.
    fn of_head(h: &store::EntryHead) -> Self {
        Self {
            entry: h.display_id(),
            category: h.category.label(),
            name: h.name.clone(),
            version: h.version.clone(),
            path: h.path.clone(),
            size_bytes: None,
            last_used: None,
            evidence: None,
            state: h.state.label(),
        }
    }
}

#[derive(Debug, ClapArgs)]
pub struct GcArgs {
    /// Remove entries not read for at least this long: `90d`, `12h`, `2w`.
    /// A bare number is refused — say the unit.
    #[arg(long, value_name = "DURATION")]
    pub older_than: String,

    /// Actually remove. Without it this only reports (the default).
    #[arg(long)]
    pub delete: bool,

    /// Report only. The default; accept it so the safe intent can be SPELLED
    /// rather than only implied, and so it can conflict with `--delete`
    /// instead of one of them silently winning.
    #[arg(long, conflicts_with = "delete")]
    pub dry_run: bool,

    /// An extra file whose contents pin versions. Repeatable. Any string value
    /// in it protects an entry with that version.
    #[arg(long, value_name = "PATH")]
    pub pin_file: Vec<PathBuf>,

    /// Delete without consulting any pin file. You are asserting no project
    /// needs these.
    #[arg(long)]
    pub ignore_pins: bool,

    /// Store root (see `list --root`).
    #[arg(long)]
    pub root: Option<PathBuf>,
}

pub fn run(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().ok();
    match args.command {
        Sub::List(a) => list(a),
        Sub::Gc(a) => gc(a, cwd.as_deref()),
    }
}

/// The listing without `--usage`: what is installed and in what state, from
/// directory names alone.
fn list_heads(root: &std::path::Path) -> String {
    render_heads(&store::scan_heads(root))
}

fn render_heads(heads: &[store::EntryHead]) -> String {
    if heads.is_empty() {
        return "  (empty)\n".to_string();
    }
    let width = heads
        .iter()
        .map(|h| h.state.label().len())
        .chain(std::iter::once("STATE".len()))
        .max()
        .unwrap_or(0);
    let mut out = format!("\n{:<width$}  ENTRY\n", "STATE");
    for h in heads {
        out.push_str(&format!(
            "{:<width$}  {}\n",
            h.state.label(),
            h.display_id()
        ));
    }
    let installed = heads
        .iter()
        .filter(|h| h.state == store::EntryState::Installed)
        .count();
    out.push_str(&format!(
        "\n{} entries, {installed} installed. `--usage` adds each entry's size and last use \
         (it reads every file in the store).\n",
        heads.len()
    ));
    out
}

fn resolve_root(explicit: Option<PathBuf>) -> (PathBuf, String) {
    match explicit {
        Some(p) => (p, "--root".to_string()),
        None => (store::root(), store::root_origin().to_string()),
    }
}

fn list(args: ListArgs) -> Result<()> {
    let (root, origin) = resolve_root(args.root);
    if args.json {
        let items: Vec<EntryItem> = if !root.is_dir() {
            Vec::new()
        } else if args.usage {
            store::scan(&root).iter().map(EntryItem::of).collect()
        } else {
            store::scan_heads(&root)
                .iter()
                .map(EntryItem::of_head)
                .collect()
        };
        return crate::cmd::frame::print_json(
            LIST_SCHEMA,
            "items",
            &items,
            &[
                ("root", serde_json::json!(root)),
                ("root_from", serde_json::json!(origin)),
            ],
        );
    }
    println!("store root: {}   (from {origin})", root.display());
    if !root.is_dir() {
        println!("  (no store here yet — nothing is provisioned)");
        return Ok(());
    }

    if !args.usage {
        print!("{}", list_heads(&root));
        return Ok(());
    }

    let entries = store::scan(&root);
    if entries.is_empty() {
        println!("  (empty)");
        return Ok(());
    }

    let now = std::time::SystemTime::now();
    let rows: Vec<[String; 5]> = entries
        .iter()
        .map(|e| {
            let age = now
                .duration_since(e.last_used)
                .unwrap_or(std::time::Duration::ZERO);
            [
                format_size(e.size_bytes),
                format_age(age),
                e.evidence.label().to_string(),
                e.state.label().to_string(),
                e.display_id(),
            ]
        })
        .collect();
    let header = ["SIZE", "LAST-USED", "EVIDENCE", "STATE", "ENTRY"];
    let widths: Vec<usize> = (0..5)
        .map(|i| {
            rows.iter()
                .map(|r| r[i].len())
                .chain(std::iter::once(header[i].len()))
                .max()
                .unwrap_or(0)
        })
        .collect();

    println!();
    print_row(&header.map(String::from), &widths);
    for row in &rows {
        print_row(row, &widths);
    }

    let total: u64 = entries.iter().map(|e| e.size_bytes).sum();
    let installed = entries
        .iter()
        .filter(|e| e.state == store::EntryState::Installed)
        .count();
    println!();
    println!(
        "{} entries, {} total — {installed} installed, {} not attributable to an install.",
        entries.len(),
        format_size(total),
        entries.len() - installed
    );
    for line in [
        "EVIDENCE `read` means a file in the entry was read after it was written;",
        "  `install` means nothing was, so LAST-USED is when it landed. A `noatime`",
        "  mount records no reads at all and every entry then reads `install` —",
        "  check before trusting an age.",
    ] {
        println!("{line}");
    }
    for line in [
        "`nros toolchain gc` only ever removes `installed` entries. `legacy-flat` is the",
        // See issue 0628.
        "  unversioned prefix `nros dev sdk path` still resolves through —",
        "  removing one un-provisions a working host. `source-tree` is what a source",
        "  install BUILT from: nothing needs it, but it is also where local patches",
        "  would be, so it is reported rather than collected.",
    ] {
        println!("{line}");
    }
    let source_trees: u64 = entries
        .iter()
        .filter(|e| e.state == store::EntryState::SourceTree)
        .map(|e| e.size_bytes)
        .sum();
    if source_trees > 0 {
        println!(
            "  source trees hold {} — remove one by hand when you are sure it carries",
            format_size(source_trees)
        );
        println!("  nothing of yours; the next source install re-clones it.");
    }
    Ok(())
}

fn print_row(cells: &[String; 5], widths: &[usize]) {
    let line: Vec<String> = cells
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{:<width$}", c, width = widths[i]))
        .collect();
    println!("  {}", line.join("  ").trim_end());
}

/// `gc`, with the directory pin discovery walks up from passed IN.
///
/// The public verb hands it `current_dir()`; a test hands it a tempdir. The
/// reason is not tidiness: in this checkout every ancestor of a test's working
/// directory holds an `nros-sdk-index.toml`, so a `current_dir()` read inside
/// would make the "no pin file could be consulted" refusal — the one that keeps
/// a `gc --delete` run from `/tmp` from eating another project's toolchain —
/// impossible to test in-tree.
pub fn gc(args: GcArgs, pin_search_from: Option<&std::path::Path>) -> Result<()> {
    let older_than = store::parse_duration(&args.older_than)?;
    let (root, origin) = resolve_root(args.root.clone());
    println!("store root: {}   (from {origin})", root.display());
    if !root.is_dir() {
        println!("  (no store here — nothing to collect)");
        return Ok(());
    }

    let sources = if args.ignore_pins {
        Vec::new()
    } else {
        let mut s = store::collect_pins(&args.pin_file, pin_search_from)?;
        // Issue 2333 — what `nros setup` provisioned outside any project is
        // recorded in the store's own lock, and is live wherever gc runs from.
        let store_lock = store::store_lock(&root);
        if store_lock.is_file() && !s.iter().any(|p| p.path == store_lock) {
            s.push(store::load_pin_file(&store_lock)?);
        }
        // RFC-0103 D5 — what an INSTALLED toolchain needs is live wherever gc
        // runs from (a source tree's `+sha8` key is named by no project file).
        for index in store::installed_toolchain_indexes(&root) {
            s.push(store::load_installed_index(&index)?);
        }
        s
    };
    if sources.is_empty() {
        if args.ignore_pins {
            println!("pins: NONE CONSULTED (--ignore-pins)");
        } else {
            println!("pins: none found");
        }
    } else {
        println!("pins consulted:");
        for s in &sources {
            println!("  {}  ({} version(s))", s.path.display(), s.rules.len());
        }
    }

    // The refusal is here rather than at the top so the report above is printed
    // either way: a user who ran this in the wrong directory learns WHY from the
    // same output that refuses them.
    if args.delete && sources.is_empty() && !args.ignore_pins {
        bail!(
            "refusing to delete: no pin file was consulted, so `no pin names this entry` \
             could not be established.\n\
             The store is shared between projects while pins are per-project, so an empty \
             pin set here means `I looked in the wrong place`, not `nothing needs these`.\n\
             Fix it by one of:\n  \
             run this from a project (looked for {} in this directory and its ancestors)\n  \
             name one:      --pin-file <path>\n  \
             or assert it:  --ignore-pins   (you are saying no project needs these)",
            store::PIN_FILE_NAMES.join(", ")
        );
    }

    let entries = store::scan(&root);
    let now = std::time::SystemTime::now();
    let plan = store::plan_gc(entries, older_than, &sources, now);

    report_plan(&plan, now, &args.older_than);

    if !args.delete {
        println!();
        println!(
            "DRY RUN (the default) — nothing was removed. Re-run with --delete to remove \
             the {} entr{} above.",
            plan.remove.len(),
            if plan.remove.len() == 1 { "y" } else { "ies" }
        );
        return Ok(());
    }

    if plan.remove.is_empty() {
        println!();
        println!("nothing to remove.");
        return Ok(());
    }

    println!();
    let mut freed = 0u64;
    for entry in &plan.remove {
        std::fs::remove_dir_all(&entry.path)
            .map_err(|e| eyre::eyre!("remove {}: {e}", entry.path.display()))?;
        freed += entry.size_bytes;
        println!(
            "removed {}  ({})",
            entry.display_id(),
            format_size(entry.size_bytes)
        );
    }
    println!("freed {}.", format_size(freed));
    Ok(())
}

fn report_plan(plan: &GcPlan, now: std::time::SystemTime, older_than: &str) {
    let pinned: Vec<(&Entry, &[PathBuf])> = plan.pinned().collect();
    if !pinned.is_empty() {
        println!();
        println!("kept — a pin names it:");
        for (entry, files) in pinned {
            let by: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
            println!("  {}  ({})", entry.display_id(), by.join(", "));
        }
    }

    let too_new = plan
        .keep
        .iter()
        .filter(|(_, r)| matches!(r, KeepReason::TooNew))
        .count();
    let unmanaged = plan
        .keep
        .iter()
        .filter(|(_, r)| matches!(r, KeepReason::NotInstalled(_)))
        .count();
    println!();
    println!(
        "kept: {} used within {older_than}, {unmanaged} not attributable to an install \
         (never removed — see `nros toolchain list`).",
        too_new
    );

    println!();
    if plan.remove.is_empty() {
        println!("would remove: nothing.");
        return;
    }
    println!(
        "would remove {} entr{}, {}:",
        plan.remove.len(),
        if plan.remove.len() == 1 { "y" } else { "ies" },
        format_size(plan.bytes_to_remove())
    );
    for entry in &plan.remove {
        let age = now
            .duration_since(entry.last_used)
            .unwrap_or(std::time::Duration::ZERO);
        println!(
            "  {}  {}  last used {} ago ({})",
            entry.display_id(),
            format_size(entry.size_bytes),
            format_age(age),
            entry.evidence.label()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with_entries() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for rel in ["sdk/corrosion/0.6.1", "toolchains/0.4.0"] {
            let dir = root.path().join(rel);
            std::fs::create_dir_all(dir.join("lib/deep")).unwrap();
            std::fs::write(dir.join("lib/deep/file"), b"x").unwrap();
        }
        root
    }

    /// Issue 2999: the listing reads directory names, never an entry's files.
    #[test]
    fn list_without_usage_walks_no_entry() {
        let root = store_with_entries();
        store::MEASURED.with(|n| n.set(0));
        let text = list_heads(root.path());
        assert_eq!(store::MEASURED.with(std::cell::Cell::get), 0, "{text}");
        assert!(text.contains("sdk/corrosion/0.6.1"), "{text}");
        assert!(text.contains("toolchains/0.4.0"), "{text}");
        // The negative control: the measured scan walks every entry.
        store::MEASURED.with(|n| n.set(0));
        let entries = store::scan(root.path());
        assert_eq!(store::MEASURED.with(std::cell::Cell::get), entries.len());
        assert!(entries.len() >= 2);
    }

    use crate::orchestration::store::{Category, EntryState, UseEvidence};

    #[test]
    fn json_schema_is_pinned() {
        // Renaming a key or the schema name is a new version (RFC-0133 D1).
        assert_eq!(LIST_SCHEMA, "nros.toolchain.list.v1");
        let e = Entry {
            category: Category::Sdk,
            name: Some("corrosion".into()),
            version: "0.6.1".into(),
            path: PathBuf::from("/store/sdk/corrosion/0.6.1"),
            size_bytes: 42,
            last_used: std::time::UNIX_EPOCH + std::time::Duration::from_secs(7),
            evidence: UseEvidence::Read,
            state: EntryState::Installed,
            provenance_version: None,
        };
        let v = serde_json::to_value(EntryItem::of(&e)).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "entry": "sdk/corrosion/0.6.1",
                "category": "sdk",
                "name": "corrosion",
                "version": "0.6.1",
                "path": "/store/sdk/corrosion/0.6.1",
                "size_bytes": 42,
                "last_used": 7,
                "evidence": "read",
                "state": "installed",
            })
        );
        // Without `--usage` the three measured keys are absent, not zero.
        let root = store_with_entries();
        let heads = store::scan_heads(root.path());
        let v = serde_json::to_value(EntryItem::of_head(&heads[0])).unwrap();
        for key in ["size_bytes", "last_used", "evidence"] {
            assert!(v.get(key).is_none(), "{key} in {v}");
        }
    }
}
