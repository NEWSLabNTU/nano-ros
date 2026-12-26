//! `nros dev view-data`: the design viewer's input, one versioned file per
//! bringup (GitHub #7848, RFC-0151 D10 "The live design viewer").
//!
//! For each bringup a configure resolved (`<ws>/build/nros/models/<bringup>/`)
//! it writes `<ws>/build/nros/view/<bringup>.json`, schema
//! [`SCHEMA`] version [`VERSION`]. The file holds everything the viewer draws
//! and nothing it would have to work out:
//!
//! - `graph`: the model's nodes, and its topics, services and actions with
//!   their endpoints. Each wire carries `basis`: `contract` when a contract
//!   declares it (the model's `structure.topics/services/actions`), `remap`
//!   when only a node's `<remap>` names it, in which case its direction and
//!   type are unstated and its name is as the launch file wrote it.
//! - `launch_tree`: the model's scopes, parent first, and the nodes in each.
//! - `timing`: per image whose real-time levels belong to this bringup, the
//!   views `nros rt` prints (`table`, `levels`, `util`, `chains`), built by
//!   the same constructors, and the report's findings. Levels belong to a
//!   bringup when their `model_sha256` is the digest of one of its model
//!   files (`current`), or when they sit under `<ws>/build/<bringup>/` and
//!   name another model or none (`stale`, with the reason and no views).
//! - `diagnostics`: the resolver's diagnostics, each with the model key path
//!   it names (`nodes.controller.sub.status`) when it names one.
//!
//! Every fact that may be missing has one shape, the one `nros-rt-views`
//! uses: `{"kind": "stated", "value": ...}` or
//! `{"kind": "unstated", "reason": ...}`. Source origins are the main case
//! today: the model does not record a node's launch file and line yet
//! (#7730), and entity source lines are not joined (#7731), so those read as
//! unstated with the issue that adds them. The viewer shows them as such.
//!
//! The pass composes what other passes computed and derives nothing (R11):
//! a view needing a fact no pass computes is a pass to add first. The file is
//! rewritten only when its content changes, so a viewer watching it wakes
//! only on a real change.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use eyre::{Result, WrapErr, eyre};
use nros_rt_driver::Emit;
use nros_rt_views::{Chains, LevelMap, Levels, Table, Utilisation};
use ros_launch_manifest_model::SystemModel;
use serde::Serialize;
use serde_json::{Value, json};

use crate::cmd::rt_levels::{self, LevelFile};

/// The schema name the file states.
pub const SCHEMA: &str = "nros-design-view";

/// The schema version. Raised when a field is renamed, removed or changes
/// meaning; adding a field keeps it.
pub const VERSION: u32 = 1;

/// Why a node or scope has no line yet.
// GitHub #7730 adds them.
pub const LAUNCH_LINE_UNSTATED: &str = "the resolved model does not record launch file lines yet";

/// Why a node has no launch file yet.
// GitHub #7730 adds it.
pub const LAUNCH_FILE_UNSTATED: &str =
    "the resolved model does not record which launch file declared a node yet";

/// Why an endpoint has no source origin yet.
// GitHub #7731 (C/C++); Rust sites are recorded but not joined yet.
pub const ENTITY_ORIGIN_UNSTATED: &str =
    "the source line that creates an entity is not joined into the model yet";

#[derive(Debug, clap::Args)]
pub struct Args {
    /// The workspace (holds `build/nros/models/`). Default: the current
    /// directory.
    #[arg(long, value_name = "DIR")]
    pub workspace: Option<PathBuf>,

    /// Only this bringup. Default: every bringup the workspace has a model for.
    #[arg(long, value_name = "NAME")]
    pub bringup: Option<String>,

    /// Print the document instead of writing it (needs `--bringup` when the
    /// workspace has more than one).
    #[arg(long)]
    pub stdout: bool,
}

/// A fact that may be missing, in the shape `nros-rt-views` uses.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Fact<T> {
    Stated { value: T },
    Unstated { reason: String },
}

impl<T> Fact<T> {
    fn stated(value: T) -> Self {
        Fact::Stated { value }
    }
    fn unstated(reason: &str) -> Self {
        Fact::Unstated {
            reason: reason.to_string(),
        }
    }
    fn from_option(v: Option<T>, reason: &str) -> Self {
        v.map_or_else(|| Fact::unstated(reason), Fact::stated)
    }
}

/// Where an element came from.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Origin {
    pub file: Fact<String>,
    pub line: Fact<u32>,
}

#[derive(Debug, Serialize)]
struct Node {
    id: String,
    name: Fact<String>,
    scope: String,
    pkg: Option<String>,
    exec: Option<String>,
    plugin: Option<String>,
    container: Option<String>,
    lifecycle: bool,
    origin: Origin,
}

#[derive(Debug, Serialize)]
struct Endpoint {
    /// The endpoint ref as the model writes it, `<node FQN>/<endpoint>`.
    #[serde(rename = "ref")]
    reference: String,
    /// The model node it belongs to, when one is a prefix of the ref.
    node: Option<String>,
    origin: Origin,
}

#[derive(Debug, Serialize)]
struct Channel {
    name: String,
    #[serde(rename = "type")]
    ty: String,
    basis: &'static str,
    /// Publishers (topics) or servers (services, actions).
    from: Vec<Endpoint>,
    /// Subscribers (topics) or clients (services, actions).
    to: Vec<Endpoint>,
}

#[derive(Debug, Serialize)]
struct RemapWire {
    node: String,
    /// The name the node's code uses.
    from: String,
    /// The name the launch file maps it to, as written.
    to: String,
    basis: &'static str,
    direction: Fact<String>,
    #[serde(rename = "type")]
    ty: Fact<String>,
}

#[derive(Debug, Serialize)]
struct Graph {
    nodes: Vec<Node>,
    topics: Vec<Channel>,
    services: Vec<Channel>,
    actions: Vec<Channel>,
    remaps: Vec<RemapWire>,
}

#[derive(Debug, Serialize)]
struct Scope {
    id: String,
    parent: Option<String>,
    package: Option<String>,
    ns: Option<String>,
    nodes: Vec<String>,
    origin: Origin,
}

#[derive(Debug, Serialize)]
struct Diagnostic {
    source: &'static str,
    text: String,
    at: Option<String>,
}

/// One bringup's model files: the base model and any per-target split.
struct ModelSet {
    bringup: String,
    base: PathBuf,
    /// Every model file of the bringup with its sha256. A list, not a map:
    /// two files may hold the same bytes (a target split equal to the base).
    digests: Vec<(PathBuf, String)>,
}

pub fn run(args: Args) -> Result<()> {
    let ws = match &args.workspace {
        Some(w) => w.clone(),
        None => std::env::current_dir().wrap_err("reading the current directory")?,
    };
    let sets = model_sets(&ws, args.bringup.as_deref())?;
    if args.stdout {
        let [set] = sets.as_slice() else {
            return Err(eyre!(
                "nros dev view-data: --stdout prints one bringup; name it with --bringup ({})",
                sets.iter()
                    .map(|s| s.bringup.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        };
        print!("{}", render(&compose(&ws, set)?));
        return Ok(());
    }
    for set in &sets {
        let out = ws
            .join("build/nros/view")
            .join(format!("{}.json", set.bringup));
        let written = write_if_changed(&out, &render(&compose(&ws, set)?))?;
        println!(
            "{}: {}",
            if written { "wrote" } else { "current" },
            out.display()
        );
    }
    Ok(())
}

fn render(doc: &Value) -> String {
    let mut s = serde_json::to_string_pretty(doc).expect("a JSON value always serialises");
    s.push('\n');
    s
}

/// Write `text` to `path` unless it already holds exactly that. Returns
/// whether it wrote.
pub fn write_if_changed(path: &Path, text: &str) -> Result<bool> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).wrap_err_with(|| format!("creating {}", dir.display()))?;
    }
    crate::atomic_file::atomic_write_reporting(path, text.as_bytes())
}

fn model_sets(ws: &Path, only: Option<&str>) -> Result<Vec<ModelSet>> {
    let root = ws.join("build/nros/models");
    let entries = std::fs::read_dir(&root).map_err(|e| {
        eyre!(
            "nros dev view-data: no resolved models under {} ({e}); run `nros configure` first",
            root.display()
        )
    })?;
    let mut sets = Vec::new();
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if only.is_some_and(|o| o != name) {
            continue;
        }
        let base = dir.join("system_model.yaml");
        if !base.is_file() {
            continue;
        }
        let mut digests = Vec::new();
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .wrap_err_with(|| format!("reading {}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("system_model") && n.ends_with(".yaml"))
            })
            .collect();
        files.sort();
        for f in files {
            let h = crate::codegen::entry::model_sha256(&f).map_err(|e| eyre!("{e}"))?;
            digests.push((f, h));
        }
        sets.push(ModelSet {
            bringup: name.to_string(),
            base,
            digests,
        });
    }
    if sets.is_empty() {
        return Err(match only {
            Some(b) => eyre!(
                "nros dev view-data: no resolved model for bringup `{b}` under {}; run `nros configure` first",
                root.display()
            ),
            None => eyre!(
                "nros dev view-data: no resolved models under {}; run `nros configure` first",
                root.display()
            ),
        });
    }
    Ok(sets)
}

/// The workspace-relative spelling of `p`, or `p` as given.
fn rel(ws: &Path, p: &Path) -> String {
    p.strip_prefix(ws).unwrap_or(p).display().to_string()
}

fn compose(ws: &Path, set: &ModelSet) -> Result<Value> {
    let yaml = std::fs::read_to_string(&set.base)
        .wrap_err_with(|| format!("reading {}", set.base.display()))?;
    let model = SystemModel::from_yaml_str(&yaml)
        .map_err(|e| eyre!("reading {}: {e}", set.base.display()))?;
    let base_sha = set
        .digests
        .iter()
        .find(|(p, _)| *p == set.base)
        .map(|(_, h)| h.clone())
        .unwrap_or_default();
    Ok(json!({
        "schema": SCHEMA,
        "version": VERSION,
        "bringup": set.bringup,
        "model": { "path": rel(ws, &set.base), "sha256": base_sha },
        "graph": graph(&model),
        "launch_tree": launch_tree(&model),
        "timing": timing(ws, set)?,
        "diagnostics": diagnostics(&model),
    }))
}

fn node_origin() -> Origin {
    Origin {
        file: Fact::unstated(LAUNCH_FILE_UNSTATED),
        line: Fact::unstated(LAUNCH_LINE_UNSTATED),
    }
}

fn entity_origin() -> Origin {
    Origin {
        file: Fact::unstated(ENTITY_ORIGIN_UNSTATED),
        line: Fact::unstated(ENTITY_ORIGIN_UNSTATED),
    }
}

/// The model node an endpoint ref belongs to: the longest node key that is a
/// path prefix of it.
fn owner<'a>(nodes: impl Iterator<Item = &'a String>, reference: &str) -> Option<String> {
    nodes
        .filter(|k| {
            reference
                .strip_prefix(k.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|k| k.len())
        .cloned()
}

fn endpoints(model: &SystemModel, refs: &[String]) -> Vec<Endpoint> {
    refs.iter()
        .map(|r| Endpoint {
            reference: r.clone(),
            node: owner(model.structure.nodes.keys(), r),
            origin: entity_origin(),
        })
        .collect()
}

fn graph(model: &SystemModel) -> Graph {
    let s = &model.structure;
    let nodes = s
        .nodes
        .iter()
        .map(|(id, n)| Node {
            id: id.clone(),
            // The key is a ROS name only when the launch file declared one
            // (rlm `Structure::nodes`).
            name: Fact::from_option(
                n.node_name.clone(),
                "the launch file names no node, so its ROS name is the one its code chooses",
            ),
            scope: n.scope.clone(),
            pkg: n.pkg.clone(),
            exec: n.exec.clone(),
            plugin: n.plugin.clone(),
            container: n.container.clone(),
            lifecycle: n.lifecycle,
            origin: node_origin(),
        })
        .collect();
    let topics = s
        .topics
        .iter()
        .map(|(name, t)| Channel {
            name: name.clone(),
            ty: t.msg_type.clone(),
            basis: "contract",
            from: endpoints(model, &t.publishers),
            to: endpoints(model, &t.subscribers),
        })
        .collect();
    let service_like = |m: &BTreeMap<String, ros_launch_manifest_model::ServiceWiring>| {
        m.iter()
            .map(|(name, w)| Channel {
                name: name.clone(),
                ty: w.srv_type.clone(),
                basis: "contract",
                from: endpoints(model, &w.server),
                to: endpoints(model, &w.client),
            })
            .collect::<Vec<_>>()
    };
    let services = service_like(&s.services);
    let actions = service_like(&s.actions);
    let remaps = s
        .nodes
        .iter()
        .flat_map(|(id, n)| {
            n.remaps.iter().map(move |r| RemapWire {
                node: id.clone(),
                from: r.from.clone(),
                to: r.to.clone(),
                basis: "remap",
                direction: Fact::unstated(
                    "a remap names a channel but not whether the node publishes, subscribes, serves or calls it",
                ),
                ty: Fact::unstated("a remap names no type"),
            })
        })
        .collect();
    Graph {
        nodes,
        topics,
        services,
        actions,
        remaps,
    }
}

fn launch_tree(model: &SystemModel) -> Vec<Scope> {
    let s = &model.structure;
    // Parents before children, then by id: the include tree as a reader
    // walks it.
    let depth = |id: &str| {
        let mut d = 0usize;
        let mut cur = s.scopes.get(id).and_then(|x| x.parent.clone());
        while let Some(p) = cur {
            d += 1;
            if d > s.scopes.len() {
                break;
            }
            cur = s.scopes.get(&p).and_then(|x| x.parent.clone());
        }
        d
    };
    let mut ids: Vec<&String> = s.scopes.keys().collect();
    ids.sort_by_key(|id| (depth(id), (*id).clone()));
    ids.into_iter()
        .map(|id| {
            let info = &s.scopes[id];
            Scope {
                id: id.clone(),
                parent: info.parent.clone(),
                package: info.package.clone(),
                ns: info.ns.clone(),
                nodes: s
                    .nodes
                    .iter()
                    .filter(|(_, n)| n.scope == *id)
                    .map(|(k, _)| k.clone())
                    .collect(),
                origin: Origin {
                    file: Fact::from_option(
                        info.file.clone(),
                        "the model records no launch file for this scope",
                    ),
                    line: Fact::unstated(LAUNCH_LINE_UNSTATED),
                },
            }
        })
        .collect()
}

/// The model key path a resolver diagnostic names: its trailing
/// `(at <path>)`, when the path is not empty.
fn key_path(text: &str) -> Option<String> {
    let start = text.rfind("(at ")?;
    let inner = text[start + 4..].strip_suffix(')')?.trim();
    (!inner.is_empty()).then(|| inner.to_string())
}

fn diagnostics(model: &SystemModel) -> Vec<Diagnostic> {
    model
        .meta
        .diagnostics
        .iter()
        .map(|d| Diagnostic {
            source: "resolver",
            text: d.clone(),
            at: key_path(d),
        })
        .collect()
}

/// The level files of one image in one directory.
struct ImageLevels<'a> {
    image: String,
    dir: PathBuf,
    files: Vec<&'a LevelFile>,
}

fn timing(ws: &Path, set: &ModelSet) -> Result<Value> {
    let build = ws.join("build");
    if !build.is_dir() {
        return Ok(json!({ "kind": "unstated", "reason": "the workspace has no build directory" }));
    }
    let files = rt_levels::find(&build, &Emit::ALL)?;
    let mut groups: Vec<ImageLevels<'_>> = Vec::new();
    for f in &files {
        let dir = f.path.parent().unwrap_or(&build).to_path_buf();
        match groups
            .iter_mut()
            .find(|g| g.image == f.image && g.dir == dir)
        {
            Some(g) => g.files.push(f),
            None => groups.push(ImageLevels {
                image: f.image.clone(),
                dir,
                files: vec![f],
            }),
        }
    }
    let own_build = build.join(&set.bringup);
    let mut images = Vec::new();
    for g in &groups {
        let read = |what: Emit| -> Result<Option<(Value, bool)>> {
            let Some(f) = g.files.iter().find(|f| f.what == what) else {
                return Ok(None);
            };
            let text = std::fs::read_to_string(&f.path)
                .wrap_err_with(|| format!("reading {}", f.path.display()))?;
            let v: Value = serde_json::from_str(&text)
                .wrap_err_with(|| format!("{} is not valid JSON", f.path.display()))?;
            Ok(Some((v, f.stale)))
        };
        let tir = read(Emit::Tir)?;
        let from = tir
            .as_ref()
            .and_then(|(v, _)| v["model_sha256"].as_str().map(str::to_string));
        // The base model first when several files hold the same bytes.
        let current = from.as_ref().and_then(|h| {
            set.digests
                .iter()
                .filter(|(_, d)| d == h)
                .min_by_key(|(p, _)| *p != set.base)
                .map(|(p, _)| p)
        });
        let under_own = g.dir.starts_with(&own_build);
        if current.is_none() && !under_own {
            continue;
        }
        let head = json!({ "image": g.image, "dir": rel(ws, &g.dir) });
        let Some(model_file) = current else {
            let reason = match &from {
                Some(_) => {
                    "these levels were computed from another model than the bringup's current one; build the image again"
                }
                None => {
                    "these levels record no model digest (an older nros wrote them); build the image again"
                }
            };
            images.push(merge(head, json!({ "status": "stale", "reason": reason })));
            continue;
        };
        let (Some((tir, s1)), Some((dirl, s2)), Some((rir, s3)), Some((report, s4))) =
            (tir, read(Emit::Dir)?, read(Emit::Rir)?, read(Emit::Report)?)
        else {
            images.push(merge(
                head,
                json!({ "status": "stale", "reason": "a level file is missing; build the image again" }),
            ));
            continue;
        };
        let levels = Levels::from_files(&g.image, &tir, &dirl, &rir, &report)
            .map_err(|e| eyre!("{}: {e}", g.dir.display()))?;
        let earlier_run = s1 || s2 || s3 || s4;
        images.push(merge(
            head,
            json!({
                "status": "current",
                "model": rel(ws, model_file),
                "earlier_run": earlier_run,
                "table": Table::of(&levels),
                "levels": LevelMap::of(&levels),
                "util": Utilisation::of(&levels),
                "chains": Chains::of(&levels),
                "findings": report["report"]["findings"].clone(),
            }),
        ));
    }
    if images.is_empty() {
        return Ok(json!({
            "kind": "unstated",
            "reason": "no real-time levels for this bringup: levels are written by a build whose \
                       entry derives its schedule from contracts (`nros rt`)",
        }));
    }
    Ok(json!({ "kind": "stated", "value": images }))
}

fn merge(mut a: Value, b: Value) -> Value {
    if let (Some(a), Value::Object(b)) = (a.as_object_mut(), b) {
        a.extend(b);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL: &str = r#"
meta:
  version: 6
  diagnostics:
  - 'system.launch.xml: [state-consistency] warning: x (at nodes.controller.sub.status)'
  - 'system.launch.xml: [satisfiability] info: not run (at )'
structure:
  scopes:
    system.launch.xml:
      file: system.launch.xml
    sub.launch.xml:
      parent: system.launch.xml
      file: sub.launch.xml
      package: demo
  nodes:
    /controller:
      scope: system.launch.xml
      pkg: demo
      exec: controller
      node_name: controller
    /monitor:
      scope: sub.launch.xml
      pkg: demo
      exec: monitor
      remaps:
      - from: alive
        to: /monitor/alive
  topics:
    /control/cmd:
      type: std_msgs/msg/Int32
      pub:
      - /controller/cmd
      sub:
      - /monitor/cmd
"#;

    fn ws_with_model() -> tempfile::TempDir {
        let ws = tempfile::tempdir().unwrap();
        let dir = ws.path().join("build/nros/models/demo_bringup");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("system_model.yaml"), MODEL).unwrap();
        ws
    }

    fn doc(ws: &Path) -> Value {
        let sets = model_sets(ws, None).unwrap();
        compose(ws, &sets[0]).unwrap()
    }

    #[test]
    fn the_graph_carries_contract_wires_and_remaps_with_owners() {
        let ws = ws_with_model();
        let d = doc(ws.path());
        assert_eq!(d["schema"], SCHEMA);
        assert_eq!(d["version"], VERSION);
        assert_eq!(
            d["model"]["path"],
            "build/nros/models/demo_bringup/system_model.yaml"
        );
        let t = &d["graph"]["topics"][0];
        assert_eq!(t["name"], "/control/cmd");
        assert_eq!(t["basis"], "contract");
        assert_eq!(t["from"][0]["node"], "/controller");
        assert_eq!(t["to"][0]["node"], "/monitor");
        let r = &d["graph"]["remaps"][0];
        assert_eq!(r["basis"], "remap");
        assert_eq!(r["to"], "/monitor/alive");
        assert_eq!(r["direction"]["kind"], "unstated");
    }

    /// A target split with the base's bytes (island-shaped has two) must not
    /// hide the base model's digest.
    #[test]
    fn a_split_equal_to_the_base_keeps_the_base_digest() {
        let ws = ws_with_model();
        let dir = ws.path().join("build/nros/models/demo_bringup");
        std::fs::write(dir.join("system_model.zephyr.yaml"), MODEL).unwrap();
        let d = doc(ws.path());
        let sha = crate::codegen::entry::model_sha256(&dir.join("system_model.yaml")).unwrap();
        assert_eq!(d["model"]["sha256"], sha);
    }

    #[test]
    fn a_node_without_a_declared_name_says_so() {
        let ws = ws_with_model();
        let d = doc(ws.path());
        let nodes = d["graph"]["nodes"].as_array().unwrap();
        assert_eq!(
            nodes[0]["name"],
            json!({"kind": "stated", "value": "controller"})
        );
        assert_eq!(nodes[1]["name"]["kind"], "unstated");
    }

    /// Every origin in the document is stated or names why not: the viewer
    /// never has to guess.
    #[test]
    fn every_origin_is_stated_or_gives_its_reason() {
        let ws = ws_with_model();
        let d = doc(ws.path());
        fn walk(v: &Value, seen: &mut usize) {
            match v {
                Value::Object(m) => {
                    if let Some(o) = m.get("origin") {
                        *seen += 1;
                        for k in ["file", "line"] {
                            let f = &o[k];
                            match f["kind"].as_str() {
                                Some("stated") => assert!(!f["value"].is_null(), "{f}"),
                                Some("unstated") => {
                                    assert!(
                                        f["reason"].as_str().is_some_and(|r| !r.is_empty()),
                                        "{f}"
                                    )
                                }
                                _ => panic!("origin.{k} has no kind: {o}"),
                            }
                        }
                    }
                    m.values().for_each(|x| walk(x, seen));
                }
                Value::Array(a) => a.iter().for_each(|x| walk(x, seen)),
                _ => {}
            }
        }
        let mut seen = 0;
        walk(&d, &mut seen);
        // 2 nodes + 2 endpoints + 2 scopes.
        assert_eq!(seen, 6, "{d:#}");
    }

    #[test]
    fn the_launch_tree_puts_parents_first_and_lists_their_nodes() {
        let ws = ws_with_model();
        let d = doc(ws.path());
        let tree = d["launch_tree"].as_array().unwrap();
        assert_eq!(tree[0]["id"], "system.launch.xml");
        assert_eq!(tree[0]["nodes"], json!(["/controller"]));
        assert_eq!(tree[1]["parent"], "system.launch.xml");
        assert_eq!(tree[1]["origin"]["file"]["value"], "sub.launch.xml");
        assert_eq!(tree[1]["origin"]["line"]["kind"], "unstated");
    }

    #[test]
    fn a_diagnostic_names_its_key_path_only_when_it_has_one() {
        let ws = ws_with_model();
        let d = doc(ws.path());
        assert_eq!(d["diagnostics"][0]["at"], "nodes.controller.sub.status");
        assert!(d["diagnostics"][1]["at"].is_null());
    }

    #[test]
    fn no_levels_reads_as_unstated_timing() {
        let ws = ws_with_model();
        let d = doc(ws.path());
        assert_eq!(d["timing"]["kind"], "unstated");
    }

    #[test]
    fn levels_of_another_model_under_the_bringup_build_are_stale() {
        let ws = ws_with_model();
        let rt = ws.path().join("build/demo_bringup/nros/rt");
        std::fs::create_dir_all(&rt).unwrap();
        for w in ["tir", "dir", "rir", "report"] {
            std::fs::write(
                rt.join(format!("demo_bringup.{w}.json")),
                json!({"schema": format!("nros-rt-{w}"), "version": nros_rt_views::LEVELS_VERSION,
                       "model_sha256": "0".repeat(64)})
                .to_string(),
            )
            .unwrap();
        }
        let d = doc(ws.path());
        assert_eq!(d["timing"]["kind"], "stated", "{d:#}");
        let img = &d["timing"]["value"][0];
        assert_eq!(img["status"], "stale");
        assert_eq!(img["image"], "demo_bringup");
        assert!(img["table"].is_null());
    }

    /// The bake fixture's real levels, stamped with this bringup's model:
    /// the views `nros rt` prints are carried as they are.
    #[test]
    fn levels_of_the_current_model_carry_the_rt_views() {
        let ws = ws_with_model();
        let model = ws
            .path()
            .join("build/nros/models/demo_bringup/system_model.yaml");
        let sha = crate::codegen::entry::model_sha256(&model).unwrap();
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/rt-emit");
        // Anywhere under build/: attribution is by digest, not by path.
        let rt = ws.path().join("build/elsewhere/nros/rt");
        std::fs::create_dir_all(&rt).unwrap();
        for e in Emit::ALL {
            let mut v: Value = serde_json::from_str(
                &std::fs::read_to_string(golden.join(format!("zephyr.{}.json", e.name()))).unwrap(),
            )
            .unwrap();
            if e == Emit::Tir {
                v["model_sha256"] = json!(sha);
            }
            std::fs::write(rt.join(e.file_name("zephyr")), v.to_string()).unwrap();
        }
        let d = doc(ws.path());
        let img = &d["timing"]["value"][0];
        assert_eq!(img["status"], "current", "{d:#}");
        assert_eq!(img["image"], "zephyr");
        assert_eq!(
            img["model"],
            "build/nros/models/demo_bringup/system_model.yaml"
        );
        // The same constructors as `nros rt table --json`, so the same JSON.
        let levels = {
            let r = |e: Emit| -> Value {
                serde_json::from_str(
                    &std::fs::read_to_string(rt.join(e.file_name("zephyr"))).unwrap(),
                )
                .unwrap()
            };
            Levels::from_files(
                "zephyr",
                &r(Emit::Tir),
                &r(Emit::Dir),
                &r(Emit::Rir),
                &r(Emit::Report),
            )
            .unwrap()
        };
        assert_eq!(
            img["table"],
            serde_json::to_value(Table::of(&levels)).unwrap()
        );
        assert_eq!(
            img["util"],
            serde_json::to_value(Utilisation::of(&levels)).unwrap()
        );
        assert!(
            img["levels"].is_object() && img["chains"].is_object(),
            "{img:#}"
        );
    }

    #[test]
    fn an_unchanged_document_is_not_rewritten() {
        let ws = ws_with_model();
        let out = ws.path().join("build/nros/view/demo_bringup.json");
        let text = render(&doc(ws.path()));
        assert!(write_if_changed(&out, &text).unwrap());
        let before = std::fs::metadata(&out).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(!write_if_changed(&out, &text).unwrap());
        assert_eq!(std::fs::metadata(&out).unwrap().modified().unwrap(), before);
    }
}
