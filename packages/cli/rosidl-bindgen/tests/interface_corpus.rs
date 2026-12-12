//! nano-ros reads every corpus package and computes the type list and the
//! RIHS01 hashes ROS computed for it, offline.
//!
//! The corpus is `docs/reference/editions/<edition>/interfaces/<pkg>/`: the
//! package's interface files under `src/`, and `expected.toml`, which
//! `scripts/gen-interface-corpus.py` writes from the type descriptions rosidl
//! installs when the pinned ROS image builds `src/`. So no ROS install and no
//! network are needed here: this reads `src/` the way generation does
//! (`Package` and its loaders, `.msg` and `.idl` alike) and hashes it with
//! the engine generation uses.
//!
//! Two checks per package:
//! - the type list: every type ROS gives a hash (each msg, srv and action,
//!   and the request, response, event, goal, ... types they define) is one
//!   nano-ros computes, and nothing more;
//! - every hash.
//!
//! A mismatch names the package, the type and both values. For a message type
//! it also writes the type description nano-ros hashed to
//! `tmp/interface-corpus/<edition>/<pkg>/nros/`, beside the `ros/` one
//! `gen-interface-corpus.py --check` writes, for a diff.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use rosidl_bindgen::ament::Package;
use rosidl_codegen::rihs;
use rosidl_parser::Message;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn editions() -> PathBuf {
    repo_root().join("docs/reference/editions")
}

/// `(edition, pkg)` for every corpus package.
fn corpus() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for ed in std::fs::read_dir(editions()).unwrap().flatten() {
        let Ok(pkgs) = std::fs::read_dir(ed.path().join("interfaces")) else {
            continue;
        };
        for pkg in pkgs.flatten() {
            if pkg.path().join("expected.toml").is_file() {
                out.push((
                    ed.file_name().to_string_lossy().into_owned(),
                    pkg.file_name().to_string_lossy().into_owned(),
                ));
            }
        }
    }
    out.sort();
    out
}

fn load(edition: &str, pkg: &str) -> Package {
    let src = editions()
        .join(edition)
        .join("interfaces")
        .join(pkg)
        .join("src");
    let mut package = Package::from_share_dir(src).unwrap_or_else(|e| panic!("{pkg}: {e:#}"));
    // The directory is `src/`; the package is the corpus entry's name.
    package.name = pkg.to_string();
    package
}

/// `<kind>/<Name>` -> RIHS01, from an `expected.toml`.
fn expected(edition: &str, pkg: &str) -> BTreeMap<String, String> {
    let path = editions()
        .join(edition)
        .join("interfaces")
        .join(pkg)
        .join("expected.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let doc: toml::Table = text.parse().unwrap_or_else(|e| panic!("{path:?}: {e}"));
    doc.get("type")
        .and_then(|t| t.as_table())
        .unwrap_or_else(|| panic!("{path:?}: no [type.*] tables"))
        .iter()
        .map(|(k, v)| {
            let h = v.get("rihs01").and_then(|h| h.as_str()).unwrap();
            (k.clone(), h.to_string())
        })
        .collect()
}

/// Two types every edition's `builtin_interfaces` defines the same way, for a
/// corpus package that references them before `builtin_interfaces` is itself a
/// corpus entry (one that is wins: it is looked up first).
fn builtin(fqn: &str) -> Option<Message> {
    let text = match fqn {
        "builtin_interfaces/msg/Time" | "builtin_interfaces/msg/Duration" => {
            "int32 sec\nuint32 nanosec\n"
        }
        _ => return None,
    };
    rosidl_parser::parse_message(text).ok()
}

/// Everything `package` defines, hashed: `<kind>/<Name>` -> RIHS01, plus the
/// type description of each message (for the mismatch dump).
fn computed(
    package: &Package,
    others: &BTreeMap<String, Package>,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let resolve = |fqn: &str| -> Option<Message> {
        let mut parts = fqn.split('/');
        let pkg = parts.next()?;
        let name = parts.next_back()?;
        if pkg == package.name {
            return package.load_message(name).ok();
        }
        if let Some(other) = others.get(pkg) {
            return other.load_message(name).ok();
        }
        builtin(fqn)
    };
    let pkg = &package.name;
    let strip = |fqn: &str| fqn.strip_prefix(&format!("{pkg}/")).unwrap().to_string();
    let mut hashes = BTreeMap::new();
    let mut docs = BTreeMap::new();
    for name in package.message_names() {
        let msg = package
            .load_message(&name)
            .unwrap_or_else(|e| panic!("{pkg} msg/{name}: {e:#}"));
        let fqn = format!("{pkg}/msg/{name}");
        let desc = rihs::build_type_description(&fqn, &msg, resolve)
            .unwrap_or_else(|e| panic!("{fqn}: {e}"));
        hashes.insert(strip(&fqn), rihs::rihs01(&desc));
        docs.insert(strip(&fqn), rihs::to_hashable_json(&desc));
    }
    for name in package.service_names() {
        let srv = package
            .load_service(&name)
            .unwrap_or_else(|e| panic!("{pkg} srv/{name}: {e:#}"));
        let all = rihs::service_type_hashes(pkg, &name, &srv.request, &srv.response, resolve)
            .unwrap_or_else(|e| panic!("{pkg} srv/{name}: {e}"));
        hashes.extend(all.into_iter().map(|(k, v)| (strip(&k), v)));
    }
    for name in package.action_names() {
        let action = package
            .load_action(&name)
            .unwrap_or_else(|e| panic!("{pkg} action/{name}: {e:#}"));
        let s = &action.spec;
        let all =
            rihs::action_all_type_hashes(pkg, &name, &s.goal, &s.result, &s.feedback, resolve)
                .unwrap_or_else(|e| panic!("{pkg} action/{name}: {e}"));
        hashes.extend(all.into_iter().map(|(k, v)| (strip(&k), v)));
    }
    (hashes, docs)
}

#[test]
fn every_corpus_package_has_the_types_and_hashes_ros_gives_it() {
    let corpus = corpus();
    assert!(
        corpus.iter().any(|(_, p)| p == "idl_only_msgs"),
        "the corpus holds at least the .idl-only package: {corpus:?}"
    );
    let mut problems = Vec::new();
    for (edition, pkg) in &corpus {
        let others: BTreeMap<String, Package> = corpus
            .iter()
            .filter(|(e, p)| e == edition && p != pkg)
            .map(|(e, p)| (p.clone(), load(e, p)))
            .collect();
        let package = load(edition, pkg);
        let (ours, docs) = computed(&package, &others);
        let theirs = expected(edition, pkg);
        let mut bad = Vec::new();
        for key in theirs.keys().chain(ours.keys()) {
            let (a, b) = (ours.get(key), theirs.get(key));
            if a != b && !bad.contains(key) {
                problems.push(format!(
                    "{edition}/{pkg} {key}: nano-ros {}, ROS {}",
                    a.map_or("absent", String::as_str),
                    b.map_or("absent", String::as_str),
                ));
                bad.push(key.clone());
            }
        }
        let dump = repo_root()
            .join("tmp/interface-corpus")
            .join(edition)
            .join(pkg)
            .join("nros");
        for key in &bad {
            if let Some(json) = docs.get(key) {
                std::fs::create_dir_all(&dump).unwrap();
                std::fs::write(dump.join(format!("{}.json", key.replace('/', "__"))), json)
                    .unwrap();
            }
        }
    }
    assert!(
        problems.is_empty(),
        "the corpus disagrees with ROS ({} type(s)):\n  {}",
        problems.len(),
        problems.join("\n  ")
    );
}
