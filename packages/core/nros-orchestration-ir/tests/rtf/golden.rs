//! Golden outcomes: S1 then S2 over each fixture, serialised to YAML and
//! compared with `golden/<name>.yaml`. `NROS_BLESS=1` rewrites them; a
//! missing golden file FAILS, it is never written on the fly.

use std::path::PathBuf;

use nros_orchestration_ir::dispatch::outcome;

use crate::{fixtures, spec::ModelSpec};

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/rtf/golden")
        .join(format!("{name}.yaml"))
}

/// The outcome of `spec`, as the golden file holds it.
pub fn render(spec: &ModelSpec) -> String {
    let model = spec.model();
    let wcet = spec.wcet();
    let out = outcome(&model, Some(&wcet), &spec.dispatch_target(), &spec.groups());
    serde_yaml_ng::to_string(&out).expect("an outcome serialises")
}

#[test]
fn every_fixture_matches_its_golden_outcome() {
    let bless = std::env::var_os("NROS_BLESS").is_some_and(|v| v == "1");
    let mut failures = Vec::new();
    for (name, spec) in fixtures::all() {
        let got = render(&spec);
        let path = golden_path(name);
        if bless {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &got).unwrap();
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(want) if want == got => {}
            Ok(want) => failures.push(format!(
                "{name}: differs from {}\n--- want\n{want}\n--- got\n{got}",
                path.display()
            )),
            Err(e) => failures.push(format!(
                "{name}: no golden file at {} ({e}); run with NROS_BLESS=1 to write it",
                path.display()
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// The same input gives the same bytes: M1, M2 and the outcome are
/// deterministic.
#[test]
fn the_outcome_is_deterministic() {
    for (name, spec) in fixtures::all() {
        assert_eq!(render(&spec), render(&spec), "{name}");
    }
}
