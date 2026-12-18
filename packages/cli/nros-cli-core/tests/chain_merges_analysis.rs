//! RFC-0154 C1 (#6648) over real contracts: the merge lowering and the
//! merge-semantics pass, run on the resolved models of the two in-tree
//! workspaces that state merges and chains, rather than on the builder
//! fixtures `nros-rt-passes` tests itself with.
//!
//! - `examples/workspaces/chain-merges` (RFC-0154 D9): the approximate pair
//!   at M4's bound matches, the same pair below it is reported with the
//!   window it needs, the multi-rate sample is not a rate sum, and the
//!   external event with no rate floor names the missing `min_rate`.
//! - `examples/workspaces/island-shaped`: the `alive -> diag` route, which
//!   enters the controller through a sampled subscription, is a chain of its
//!   own.
//! - RFC-0154 C3 (#6650): `chain-compose` refuses the external event chain
//!   with no `min_rate` naming it, and judges the in-tree chain that states a
//!   requirement with its terms.
//!
//! Each model is resolved with the pinned in-tree `nros-launch-resolve` into
//! this process's scratch directory, so the tracked bringups are only read.

mod common;

use std::{collections::BTreeMap, fs, path::Path};

use nros_orchestration_ir::{CallbackGroupDecl, image_facts::ImageFacts};
use nros_rt_driver::{Compilation, Diag, Inputs, Options, Target};
use ros_launch_manifest_model::SystemModel;

/// The checkout this test binary was compiled from.
fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
}

/// The resolved model of `bringup` (relative to the checkout), its contract
/// applied, written to scratch.
fn resolve(bringup: &str, tag: &str) -> SystemModel {
    let bringup = repo().join(bringup);
    let out = common::scratch_base().join(format!("{tag}-{}", common::unique_stamp()));
    fs::create_dir_all(&out).expect("create the model out dir");
    let model = out.join("system_model.yaml");
    let output = std::process::Command::new(common::pinned_launch_resolver())
        .env("AMENT_PREFIX_PATH", ament_prefix(&bringup, &out))
        .arg(bringup.join("launch/system.launch.xml"))
        .arg("--bringup-root")
        .arg(&bringup)
        .arg("-o")
        .arg(&model)
        .output()
        .expect("spawn nros-launch-resolve");
    assert!(
        output.status.success(),
        "nros-launch-resolve failed on {}:\nstdout:\n{}\nstderr:\n{}",
        bringup.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(&model).expect("read the resolved model");
    SystemModel::from_yaml_str(&text).expect("the resolved model parses")
}

/// A throwaway ament prefix registering every package of the bringup's
/// workspace (`<ws>/src/<pkg>` with a `package.xml`), so a launch file's
/// `$(find-pkg-share <pkg>)` resolves from sources, as `nros sync` arranges.
fn ament_prefix(bringup: &Path, out: &Path) -> std::path::PathBuf {
    let src = bringup
        .parent()
        .expect("a bringup sits in its workspace's src/");
    let prefix = out.join("ament");
    let index = prefix.join("share/ament_index/resource_index/packages");
    fs::create_dir_all(&index).expect("create the ament index");
    for entry in fs::read_dir(src).expect("read the workspace's src/") {
        let dir = entry.expect("a src/ entry").path();
        let Ok(xml) = fs::read_to_string(dir.join("package.xml")) else {
            continue;
        };
        let name = xml
            .split_once("<name>")
            .and_then(|(_, rest)| rest.split_once("</name>"))
            .map(|(n, _)| n.trim().to_string())
            .expect("a package.xml names its package");
        std::os::unix::fs::symlink(&dir, prefix.join("share").join(&name))
            .expect("link the package's share dir");
        fs::write(index.join(&name), "").expect("register the package");
    }
    prefix
}

/// The real-time compiler over `model`, as a host image with `facts`.
fn compile(model: &SystemModel, facts: &ImageFacts) -> Compilation {
    nros_rt_driver::compile(
        &Inputs {
            model,
            callback_groups: &Default::default(),
            facts,
        },
        &Target {
            rtos: "posix",
            priority_plan: None,
        },
        &Options::default(),
    )
}

/// The resolved model of `chain-merges`' single-core bringup.
const CHAIN_MERGES: &str = "examples/workspaces/chain-merges/src/merges_bringup";

/// The facts `chain-merges`' `linux` image states, as the build road reads
/// them: its timing profile, whose 1 ms kernel tick every timer's release
/// and M4's window carry (RFC-0154 D5).
fn chain_merges_facts() -> ImageFacts {
    use nros_cli_core::orchestration::{cargo_metadata_schema::SystemToml, image_facts as road};
    let text = nros_system_include::read_to_string(repo().join(CHAIN_MERGES).join("system.toml"))
        .expect("read the bringup's system.toml");
    let sys: SystemToml = toml::from_str(&text).expect("the bringup's system.toml parses");
    let timing = road::timing_profile(&sys, Some("linux"), Some("linux"))
        .expect("the timing selection is valid");
    assert_eq!(
        timing.and_then(|t| t.tick_us),
        Some(1000),
        "the example states its 1 ms tick"
    );
    ImageFacts {
        timing: timing.cloned(),
        ..ImageFacts::default()
    }
}

/// The resolved model of `island-shaped`'s bringup.
const ISLAND: &str = "examples/workspaces/island-shaped/src/island_bringup";

/// The merge-semantics codes found on `subject` (`<node>/<path>`).
fn merge_codes(c: &Compilation, subject: &str) -> Vec<Diag> {
    c.diagnostics
        .iter()
        .filter(|d| d.subject == subject)
        .map(|d| d.diag)
        .filter(|d| {
            matches!(
                d,
                Diag::RtMergeRateSum
                    | Diag::RtMergeRateMismatch
                    | Diag::RtMergeUnmatched
                    | Diag::RtMergeMayBeAbsent
            )
        })
        .collect()
}

/// The timing level's merge for `node`'s `path`, as its JSON.
fn merge(c: &Compilation, node: &str, path: &str) -> serde_json::Value {
    let merges = serde_json::to_value(&c.ir.tir.merges).expect("the merges serialise");
    merges
        .as_array()
        .expect("a list")
        .iter()
        .find(|m| m["callback"]["node"] == node && m["callback"]["callback"] == path)
        .unwrap_or_else(|| panic!("no merge for {node}/{path}: {merges:#}"))
        .clone()
}

/// The approximate pair AT M4's bound is matched: no finding. Two 10 Hz
/// timer inputs with no stated jitter on the example's 1 ms tick need
/// `T/2 + J_a + J_b = 50 + 1 + 1 = 52 ms`, its window.
#[test]
fn the_pair_at_the_bound_is_matched() {
    let c = compile(&resolve(CHAIN_MERGES, "pair"), &chain_merges_facts());
    assert_eq!(merge_codes(&c, "/pair/on_pair"), vec![]);
    let m = merge(&c, "/pair", "on_pair");
    assert_eq!(m["rule"]["kind"], "sync_min", "{m:#}");
}

/// The same pair BELOW the bound (20 ms) has no lower bound on its matched
/// rate, and the finding names the window it needs, the tick included.
#[test]
fn the_pair_below_the_bound_names_the_window_it_needs() {
    let c = compile(&resolve(CHAIN_MERGES, "tight"), &chain_merges_facts());
    assert_eq!(
        merge_codes(&c, "/pair_tight/on_pair"),
        vec![Diag::RtMergeUnmatched]
    );
    let d = c
        .diagnostics
        .iter()
        .find(|d| d.subject == "/pair_tight/on_pair")
        .expect("the finding");
    assert!(
        d.message
            .contains("sync.max_interval of at least 52000 µs (it is 20000 µs)"),
        "{}",
        d.message
    );
}

/// With no tick stated, the timer inputs' releases have no bound, so the
/// pair's window is not judged: the finding names the missing `tick_us`,
/// never a window computed as if the tick were 0.
#[test]
fn the_pair_on_an_unstated_tick_names_the_tick() {
    let c = compile(
        &resolve(CHAIN_MERGES, "pair-no-tick"),
        &ImageFacts::default(),
    );
    let d = c
        .diagnostics
        .iter()
        .find(|d| d.subject == "/pair/on_pair")
        .expect("the finding");
    assert!(d.message.contains("tick_us"), "{}", d.message);
    assert!(!d.message.contains("at least 50000"), "{}", d.message);
}

/// The 20 Hz timer sampling a 50 Hz and a 5 Hz input is released by its
/// timer, not at the sum of its inputs' rates.
#[test]
fn the_multi_rate_sample_is_not_a_rate_sum() {
    let c = compile(&resolve(CHAIN_MERGES, "sample"), &chain_merges_facts());
    assert_eq!(merge_codes(&c, "/sample/on_tick"), vec![]);
    let m = merge(&c, "/sample", "on_tick");
    assert!(m["timer"].is_object(), "a timer releases it: {m:#}");
    let kinds: Vec<&str> = m["inputs"]
        .as_array()
        .expect("inputs")
        .iter()
        .map(|i| i["kind"]["kind"].as_str().expect("an input kind"))
        .collect();
    assert_eq!(kinds, vec!["sampled", "sampled"], "{m:#}");
}

/// The external event read with no rate floor names the missing `min_rate`
/// on its subscription; the bounded copy states its longest gap.
#[test]
fn the_unbounded_external_event_names_the_missing_min_rate() {
    let c = compile(&resolve(CHAIN_MERGES, "event"), &chain_merges_facts());
    let source = |path: &str| merge(&c, "/event", path)["inputs"][0]["source"].clone();
    let unbounded = source("on_event_unbounded");
    assert_eq!(unbounded["max_gap_us"]["kind"], "absent", "{unbounded:#}");
    assert_eq!(
        unbounded["max_gap_us"]["field"], "min_rate",
        "{unbounded:#}"
    );
    assert_eq!(
        unbounded["max_gap_us"]["endpoint"], "/event/in_unbounded",
        "{unbounded:#}"
    );
    let bounded = source("on_event");
    assert_eq!(bounded["max_gap_us"]["kind"], "known", "{bounded:#}");
    assert_eq!(
        bounded["max_gap_us"]["us"], 500_000,
        "2 Hz at the least: {bounded:#}"
    );
}

/// `alive -> diag` enters the controller through a sampled read, so it is a
/// chain of its own, routed through the control timer.
#[test]
fn the_island_alive_to_diag_route_is_a_chain_of_its_own() {
    let c = compile(&resolve(ISLAND, "island"), &ImageFacts::default());
    let routes = serde_json::to_value(&c.ir.tir.routes).expect("the routes serialise");
    let routes = routes.as_array().expect("a list");
    assert_eq!(routes.len(), 1, "{routes:#?}");
    let r = &routes[0];
    assert!(
        r["chain"]
            .as_str()
            .is_some_and(|c| c.ends_with("/alive.diag")),
        "{r:#}"
    );
    assert_eq!(r["steps"][0]["node"], "/controller", "{r:#}");
    assert_eq!(r["steps"][0]["callback"], "on_control", "{r:#}");
    assert_eq!(r["hops"][0]["topic"], "/monitor/alive", "{r:#}");
    assert_eq!(r["hops"][0]["kind"]["kind"], "sampled", "{r:#}");
}

/// `model` compiled with one callback group per node, so every node is
/// placed on a level and each callback gets a response-time verdict.
fn compile_placed(model: &SystemModel) -> Compilation {
    let groups: BTreeMap<String, Vec<CallbackGroupDecl>> = model
        .structure
        .nodes
        .keys()
        .map(|fqn| {
            let bare = fqn.rsplit('/').next().unwrap_or(fqn).to_string();
            let group: CallbackGroupDecl =
                serde_json::from_value(serde_json::json!({ "id": "main" })).expect("a group");
            (bare, vec![group])
        })
        .collect();
    nros_rt_driver::compile(
        &Inputs {
            model,
            callback_groups: &groups,
            facts: &ImageFacts::default(),
        },
        &Target {
            rtos: "posix",
            priority_plan: None,
        },
        &Options::default(),
    )
}

/// The `chain-compose` verdict of `chain`'s first input route, as its JSON.
fn route_verdict(c: &Compilation, chain: &str) -> serde_json::Value {
    let routes = c
        .results
        .get::<Vec<nros_rt_driver::chain::verdict::RouteVerdict>>("chain-compose")
        .expect("chain-compose ran");
    let v = serde_json::to_value(routes).expect("the verdicts serialise");
    v.as_array()
        .expect("a list")
        .iter()
        .find(|r| r["chain"].as_str().is_some_and(|n| n.ends_with(chain)))
        .unwrap_or_else(|| panic!("no route of {chain}: {v:#}"))
        .clone()
}

/// The chain findings on `chain`.
fn chain_findings<'a>(c: &'a Compilation, chain: &str) -> Vec<&'a nros_rt_driver::Diagnostic> {
    c.diagnostics
        .iter()
        .filter(|d| d.subject.ends_with(chain))
        .filter(|d| {
            matches!(
                d.diag,
                Diag::RtChainUnbounded | Diag::RtChainUnanalysable | Diag::RtChainMisses
            )
        })
        .collect()
}

/// RFC-0154 C3 acceptance: the event source with no `min_rate` is
/// `Unbounded`, and the report names `min_rate` on the subscription that
/// receives it.
#[test]
fn the_unbounded_external_event_chain_is_refused_naming_min_rate() {
    let c = compile_placed(&resolve(CHAIN_MERGES, "chain-unbounded"));
    let r = route_verdict(&c, "event.unbounded");
    assert_eq!(r["verdict"]["kind"], "unbounded", "{r:#}");
    let gaps = r["verdict"]["gaps"].as_array().expect("gaps");
    assert!(
        gaps.iter().any(|g| g[1]["kind"] == "fact"
            && g[1]["field"] == "min_rate"
            && g[1]["endpoint"] == "/event/in_unbounded"),
        "{r:#}"
    );
    let found = chain_findings(&c, "event.unbounded");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]
            .message
            .contains("missing: `min_rate` on `/event/in_unbounded`"),
        "{}",
        found[0].message
    );
}

/// RFC-0154 C3 acceptance: the in-tree chain with a requirement is refused
/// with its terms: its bounded twin states `min_rate`, so its source gap is
/// known (500 ms), and the report names what still stands between it and a
/// bound, never a guess.
#[test]
fn the_in_tree_chain_requirement_is_refused_with_its_terms() {
    let c = compile_placed(&resolve(CHAIN_MERGES, "chain-requirement"));
    let r = route_verdict(&c, "event.bounded");
    assert_eq!(r["max_latency_us"], 600_000, "{r:#}");
    let terms = r["segments"][0]["terms"].as_array().expect("terms");
    assert_eq!(terms[0]["name"], "source-gap", "{r:#}");
    assert_eq!(terms[0]["value"]["known"]["us"], 500_000, "{r:#}");
    assert_eq!(r["verdict"]["kind"], "unbounded", "{r:#}");
    let found = chain_findings(&c, "event.bounded");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].diag, Diag::RtChainUnbounded);
    assert!(
        found[0]
            .message
            .contains("route 1 of 1: /event/in -> /event/on_event"),
        "{}",
        found[0].message
    );
}

/// The sampled 50 Hz and 5 Hz inputs of `sample` inherit the release of the
/// in-image timers that publish them, so each is analysed on its publisher's
/// arrivals with an implicit deadline: what stands between it and a bound is
/// its publisher's response time (no C is stated here), never a release or a
/// deadline of its own. S1 states no release for them: the fixed point
/// derives it, and reports the one it cannot bound, never in the internal
/// words S1 marks it with.
#[test]
fn the_sampled_inputs_inherit_their_in_image_publishers_release() {
    use nros_orchestration_ir::{
        callback_record::{DERIVED_LATER, ReleaseKind, ReleaseSource},
        rta::{CoreVerdicts, Outcome},
    };
    let c = compile_placed(&resolve(CHAIN_MERGES, "sampled-release"));
    let rta = c.results.get::<Vec<CoreVerdicts>>("rta").expect("rta ran");
    for (sub, publisher, period) in [
        ("/sample/fast", "/sample_source/on_fast", 20_000),
        ("/sample/slow", "/sample_source/on_slow", 200_000),
    ] {
        let r =
            c.ir.tir
                .callback_records
                .iter()
                .find(|r| r.callback == sub)
                .unwrap_or_else(|| panic!("no record of {sub}"));
        assert_eq!(
            (r.release, r.source, r.period_us, r.deadline_us),
            (
                ReleaseKind::Unanalysable,
                ReleaseSource::Publishers,
                None,
                Some(period)
            ),
            "{sub}"
        );
        assert!(r.release_derived_later(), "{sub}");
        // The fixed point reports it under the S1 code, naming the publisher.
        assert!(
            c.diagnostics.iter().any(|d| d.subject == sub
                && d.diag == Diag::RtUnboundedRelease
                && d.message.contains(publisher)),
            "{sub}: {:#?}",
            c.diagnostics
        );
        assert_eq!(r.inherited_from, vec![publisher.to_string()], "{sub}");
        let v = rta
            .iter()
            .flat_map(|core| &core.verdicts)
            .find(|v| v.callback == sub)
            .unwrap_or_else(|| panic!("no verdict of {sub}"));
        let Outcome::Unbounded { missing } = &v.outcome else {
            panic!("{sub}: {:?}", v.outcome);
        };
        assert!(
            missing.iter().all(|g| g.dim != "relative-deadline"),
            "{sub}: {missing:?}"
        );
        // Its own release waits on the publisher's response. The passes
        // other callbacks and service requests cause have release gaps of
        // their own (#6820), which are not this subscription's.
        let cause = format!("a response time of `{publisher}`");
        let own = format!("`{sub}` has no bounded release");
        let own_release: Vec<_> = missing
            .iter()
            .filter(|g| g.dim == "release" && g.reason.starts_with(&own))
            .collect();
        assert!(
            !own_release.is_empty() && own_release.iter().all(|g| g.reason.contains(&cause)),
            "{sub}: {missing:?}"
        );
    }
    // Nothing the compilation reports carries the internal reason.
    assert!(
        c.diagnostics
            .iter()
            .all(|d| !d.message.contains(DERIVED_LATER)),
        "{:#?}",
        c.diagnostics
    );
    assert!(
        rta.iter()
            .flat_map(|core| &core.verdicts)
            .flat_map(|v| &v.gaps)
            .all(|g| !g.reason.contains(DERIVED_LATER))
    );
}
