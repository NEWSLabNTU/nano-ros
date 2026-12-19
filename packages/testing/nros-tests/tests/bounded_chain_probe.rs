//! RFC-0154 D1's acceptance image, built: what its analysis states about the
//! executors is what the code registers.
//!
//! `nros-cli-core`'s `chain_merges_analysis` bounds the `tick.out` chain of
//! `fixtures/bounded-chain` from facts the road resolves, except the
//! executors' pass facts: a test never compiles, so it reads them from
//! `stated_executor.json`, in the shape of a probe sidecar's `executor`. This
//! test gates on the built `workspace-rust-native-bounded-chain` row and
//! compares that file with the sidecar the row's probe left for
//! `bounded_pkg/bounded`, fact by fact. A fact either side states and the
//! other does not is a failure, never a skip: a fact the file leaves out is
//! one the analysis assumes away.
//!
//! Run with: `cargo nextest run -p nros-tests --test bounded_chain_probe`.

use std::path::Path;

use nros_tests::{
    fixtures::{RequireFixture, build_native_workspace_rust_bounded_chain_entry},
    project_root,
};
use serde_json::{Map, Value};

const WS: &str = "packages/testing/nros-tests/fixtures/bounded-chain";

fn object(path: &Path, at: Option<&str>) -> Map<String, Value> {
    let text =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let v: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
    let v = match at {
        Some(key) => v
            .get(key)
            .cloned()
            .unwrap_or_else(|| panic!("{} states no `{key}`", path.display())),
        None => v,
    };
    match v {
        Value::Object(m) => m,
        other => panic!("{}: not an object: {other}", path.display()),
    }
}

/// Every executor fact, named, on which the stated file and the probe
/// disagree; empty when they agree on all of them.
fn disagreements(stated: &Map<String, Value>, probed: &Map<String, Value>) -> Vec<String> {
    let mut keys: Vec<&String> = stated.keys().chain(probed.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter_map(|k| match (stated.get(k), probed.get(k)) {
            (Some(s), Some(p)) if s == p => None,
            (Some(s), Some(p)) => Some(format!("`{k}`: stated {s}, probed {p}")),
            (Some(s), None) => Some(format!("`{k}`: stated {s}, but the probe states nothing")),
            (None, Some(p)) => Some(format!(
                "`{k}`: the probe states {p}, which stated_executor.json leaves out"
            )),
            (None, None) => None,
        })
        .collect()
}

#[test]
fn the_stated_executor_facts_are_what_the_built_probe_reports() {
    // The built entry is the evidence the probe ran on this tree; the
    // sidecar is what it left.
    build_native_workspace_rust_bounded_chain_entry().require("prebuilt bounded-chain zenoh_entry");
    let ws = project_root().join(WS);
    let stated = object(&ws.join("stated_executor.json"), None);
    let probed = object(
        &ws.join("src/bounded_pkg/metadata/bounded.json"),
        Some("executor"),
    );
    let differ = disagreements(&stated, &probed);
    assert!(
        differ.is_empty(),
        "stated_executor.json is not what the probe of the built `bounded_pkg/bounded` reports; \
         copy the sidecar's `executor` into it and re-pin chain_merges_analysis's bound:\n  {}",
        differ.join("\n  ")
    );
}

#[test]
fn a_fact_on_one_side_only_is_a_disagreement_naming_it() {
    let m = |v: Value| match v {
        Value::Object(m) => m,
        _ => unreachable!(),
    };
    let stated = m(serde_json::json!({"trigger": "any", "opened": false}));
    let probed = m(serde_json::json!({"trigger": "any", "wake": {"complete": true}}));
    assert_eq!(
        disagreements(&stated, &probed),
        [
            "`opened`: stated false, but the probe states nothing",
            "`wake`: the probe states {\"complete\":true}, which stated_executor.json leaves out",
        ]
    );
    assert!(disagreements(&stated, &stated).is_empty());
}
