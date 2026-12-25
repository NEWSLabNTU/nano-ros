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
//! - RFC-0154 D1 (GitHub #6766): the image of
//!   `packages/testing/nros-tests/fixtures/bounded-chain`, whose descriptor
//!   and selected profiles state every fact, is `Bounded`; removing one
//!   profile row unbounds it naming that row; and the same image on zenoh is
//!   refused, for its socket write under `zp.tx` alone.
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
    compile_placed_with(model, &ImageFacts::default())
}

/// [`compile_placed`] with the facts a road resolved about the image.
fn compile_placed_with(model: &SystemModel, facts: &ImageFacts) -> Compilation {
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
            facts,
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

/// The chain waterfall (`nros rt chains`) of `c`, read back from the level
/// files the compilation writes, as the CLI reads them.
// GitHub #6329 (RFC-0151 M5).
fn waterfall(c: &Compilation, image: &str) -> nros_rt_views::Chains {
    use nros_rt_driver::Emit;
    let levels = nros_rt_views::Levels::from_files(
        image,
        &c.emit_json(Emit::Tir),
        &c.emit_json(Emit::Dir),
        &c.emit_json(Emit::Rir),
        &c.emit_json(Emit::Report),
    )
    .expect("the levels read back");
    nros_rt_views::Chains::of(&levels)
}

/// RFC-0151 M5 acceptance, the met half: the in-tree chain whose image
/// states every fact meets its `max_latency`, and the waterfall says so with
/// each term, their sum, and the premises under which one bound answers
/// reaction time and data age alike.
// GitHub #6329.
#[test]
fn the_waterfall_states_a_met_requirement_with_its_terms() {
    let model = resolve(BOUNDED, "bounded-waterfall");
    let c = compile_placed_with(&model, &bounded_facts("stub", &bounded_system_toml()));
    let w = waterfall(&c, "bounded");
    assert!(w.analysed);
    let r = w
        .routes
        .iter()
        .find(|r| r.chain.ends_with("tick.out"))
        .unwrap_or_else(|| panic!("no tick.out route: {w:#?}"));
    assert_eq!(r.verdict, "meets", "{r:#?}");
    assert_eq!(r.max_latency_us, Some(200_000));
    let sum: u64 = r
        .steps
        .iter()
        .flat_map(|s| &s.terms)
        .filter_map(|t| t.us)
        .sum();
    assert_eq!(
        r.bound_us,
        Some(sum),
        "the bound is the sum of the terms shown"
    );
    assert!(r.reasons.is_empty(), "{r:#?}");
    let text = w.text();
    assert!(
        text.contains(&format!("bound {sum} against max_latency 200000: meets")),
        "{text}"
    );
    assert!(text.contains("reaction time and data age alike"), "{text}");
    assert!(text.contains("premise: "), "{text}");
}

/// RFC-0151 M5 acceptance, the refused half: the in-tree chain with a
/// requirement and an unbounded step is shown as not met, with the terms it
/// has and the fact each gap needs, never a guess.
// GitHub #6329.
#[test]
fn the_waterfall_names_what_a_refused_requirement_lacks() {
    let c = compile_placed(&resolve(CHAIN_MERGES, "chain-waterfall"));
    let w = waterfall(&c, "chain_merges");
    let r = w
        .routes
        .iter()
        .find(|r| r.chain.ends_with("event.bounded"))
        .unwrap_or_else(|| panic!("no event.bounded route: {w:#?}"));
    assert_eq!(r.verdict, "not shown", "{r:#?}");
    assert_eq!(r.bound_us, None);
    assert_eq!(r.steps[0].terms[0].name, "source-gap");
    assert_eq!(r.steps[0].terms[0].us, Some(500_000));
    assert!(
        !r.reasons.is_empty(),
        "a refusal names what it lacks: {r:#?}"
    );
    assert!(
        r.steps
            .iter()
            .flat_map(|s| &s.terms)
            .any(|t| t.gap.is_some()),
        "{r:#?}"
    );
    let chain = r.chain.clone();
    let text = w.clone().only(&chain).text();
    assert!(
        text.contains("no bound against max_latency 600000: not shown"),
        "{text}"
    );
}

/// RFC-0151 M5 acceptance on a real analysis: the fully stated image's
/// sampling callback has a response-time bound; a run that observed it at
/// the bound is within it, and one microsecond above is reported as above.
// GitHub #6329.
#[test]
fn an_observation_above_a_real_bound_is_reported() {
    use nros_rt_driver::Emit;
    let model = resolve(BOUNDED, "bounded-compare");
    let c = compile_placed_with(&model, &bounded_facts("stub", &bounded_system_toml()));
    let report = c.emit_json(Emit::Report);
    let (cb, r) = report["report"]["rta"]
        .as_array()
        .expect("the analysis ran")
        .iter()
        .flat_map(|core| core["verdicts"].as_array().expect("verdicts"))
        .find_map(|v| {
            let cb = v["callback"].as_str()?;
            (cb.ends_with("on_sample") && v["outcome"]["kind"] == "meets")
                .then(|| (cb.to_string(), v["outcome"]["r_us"].as_u64().expect("R")))
        })
        .unwrap_or_else(|| panic!("no bounded on_sample: {report:#}"));
    let levels = nros_rt_views::Levels::from_files(
        "bounded",
        &c.emit_json(Emit::Tir),
        &c.emit_json(Emit::Dir),
        &c.emit_json(Emit::Rir),
        &report,
    )
    .expect("the levels read back");
    let run = |r_us: u64| {
        nros_rt_views::Compare::of(
            &levels,
            &serde_json::json!({
                "schema": nros_rt_views::OBSERVED_SCHEMA,
                "run": {"image": "bounded", "source": "counters"},
                "callbacks": [{"callback": cb, "jobs": 1000, "max_response_us": r_us, "response_from": {"name": "release", "value": 2}}],
            }),
        )
        .expect("compares")
    };
    assert_eq!(run(r).above().count(), 0, "at the bound is within it");
    // Over by the 1 µs rounding a counters file carries is not a miss.
    assert_eq!(run(r + 1).above().count(), 0, "1 us over is the rounding");
    let above = run(r + 2);
    let found: Vec<_> = above.above().collect();
    assert_eq!(found.len(), 1, "{above:#?}");
    assert_eq!(found[0].0, cb);
    assert_eq!(found[0].1.bound_us, Some(r));

    // The real `nros rt compare` over the level files on disk: within at
    // the bound, and NROS-0066 naming the callback above it.
    let obs_file = |r_us: u64| {
        let f = common::scratch_base().join(format!(
            "observed-{r_us}-{}-{}.json",
            std::process::id(),
            common::unique_stamp()
        ));
        std::fs::write(
            &f,
            serde_json::json!({
                "schema": nros_rt_views::OBSERVED_SCHEMA,
                "run": {"image": "bounded", "source": "counters"},
                "callbacks": [{"callback": cb, "jobs": 1000, "max_response_us": r_us,
                               "response_from": {"name": "release", "value": 2}}],
            })
            .to_string(),
        )
        .unwrap();
        f
    };
    let (at, above_f) = (obs_file(r), obs_file(r + 2));
    let (ok, text) = run_verb(&c, "bounded", &["compare", at.to_str().unwrap()]);
    ok.expect("at the bound is within it");
    assert!(text.contains(&format!("bound {r}: within")), "{text}");
    let (err, _) = run_verb(&c, "bounded", &["compare", above_f.to_str().unwrap()]);
    let e = format!("{:#}", err.expect_err("above its bound"));
    assert!(
        e.contains(&cb) && e.contains(&format!("above its bound {r} us")),
        "{e}"
    );
    let _ = (std::fs::remove_file(at), std::fs::remove_file(above_f));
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

/// The acceptance image's bringup (RFC-0154 D1).
const BOUNDED: &str = "packages/testing/nros-tests/fixtures/bounded-chain/src/bounded_bringup";

/// The facts the system road resolves for `image` of the acceptance
/// bringup, from its `system.toml` text `sys` (the tracked file, or a copy
/// with a row removed): the image's RMW through the workspace's provider
/// scan, which finds the workspace-local `noio` backend, and the timing and
/// WCET profiles it selects, each held to the image's board and platform.
///
/// The executors' pass facts are stated here, not probed: the probe watches
/// a component's registration, which means building it, and a test never
/// compiles. They state what a generated entry opens: the standard
/// semantics and the any-trigger, on every component. They state no wake
/// sources; [`bounded_facts_waking`] adds some, and [`bounded_probed_facts`]
/// states what the built image's probe reports instead.
fn bounded_facts(image: &str, sys: &str) -> ImageFacts {
    bounded_facts_waking(image, sys, None)
}

/// [`bounded_facts`], with the executor's sources of wakes that release no
/// member stated as `pass_wake`.
fn bounded_facts_waking(
    image: &str,
    sys: &str,
    pass_wake: Option<nros_orchestration_ir::rta::PassWake>,
) -> ImageFacts {
    bounded_facts_on(
        image,
        sys,
        nros_orchestration_ir::rta::ExecutorPass {
            pass_wake,
            ..Default::default()
        },
    )
}

// GitHub #7155.
/// [`bounded_facts`] on the executor facts the built image's probe reports:
/// `stated_executor.json` beside the workspace, in the sidecar's own
/// `executor` shape and through the road's own conversion. `nros-tests`'
/// `bounded_chain_probe` compares that file, fact by fact, with the sidecar
/// the built fixture row's probe left, so what is stated is what the code
/// registers.
fn bounded_probed_facts(image: &str, sys: &str) -> ImageFacts {
    let stated = repo().join(BOUNDED).join("../../stated_executor.json");
    let seen: nros_cli_core::orchestration::source_metadata::ExecutorSettings =
        serde_json::from_str(&fs::read_to_string(&stated).expect("read stated_executor.json"))
            .expect("stated_executor.json is a sidecar's `executor`");
    bounded_facts_on(
        image,
        sys,
        nros_cli_core::orchestration::image_facts::executor_pass(&seen),
    )
}

// The probe comparison above needs the built fixture row, so it runs only
// in a fixture lane, never in a merge gate. This test needs no fixture: a
// fact the recorder gained that the stated file does not carry is caught
// here, against the golden sidecar the recorder's own test re-blesses.
/// Every executor fact the current recorder states is one
/// `stated_executor.json` states too. A boolean the file leaves out reads
/// as its `false` default, which is a statement; any other fact left out
/// is one the analysis assumes away.
#[test]
fn the_stated_executor_file_states_every_fact_the_recorder_writes() {
    fn reserialized(raw: &str, what: &str) -> serde_json::Map<String, serde_json::Value> {
        let seen: nros_cli_core::orchestration::source_metadata::ExecutorSettings =
            serde_json::from_str(raw).unwrap_or_else(|e| panic!("{what} parses: {e}"));
        match serde_json::to_value(seen).expect("executor settings serialise") {
            serde_json::Value::Object(m) => m,
            other => panic!("{what}: not an object: {other}"),
        }
    }
    let golden: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(repo().join(
            "packages/cli/nros-cli-core/tests/fixtures/orchestration/probe_sidecar_golden.json",
        ))
        .expect("read the golden probe sidecar"),
    )
    .expect("the golden probe sidecar parses");
    let written = reserialized(&golden["executor"].to_string(), "the golden's `executor`");
    let stated = reserialized(
        &fs::read_to_string(repo().join(BOUNDED).join("../../stated_executor.json"))
            .expect("read stated_executor.json"),
        "stated_executor.json",
    );
    let missing: Vec<&String> = written
        .iter()
        .filter(|(k, v)| !v.is_boolean() && !stated.contains_key(*k))
        .map(|(k, _)| k)
        .collect();
    assert!(
        missing.is_empty(),
        "stated_executor.json leaves out {missing:?}, which the recorder writes; rebuild \
         `workspace-rust-native-bounded-chain` and copy its `bounded_pkg/bounded` sidecar's \
         `executor` into it"
    );
}

fn bounded_facts_on(
    image: &str,
    sys: &str,
    generated: nros_orchestration_ir::rta::ExecutorPass,
) -> ImageFacts {
    use nros_cli_core::orchestration::{
        cargo_metadata_schema::SystemToml, image_facts as road, rmw_index,
    };
    let sys: SystemToml = toml::from_str(sys).expect("the bringup's system.toml parses");
    let workspace = repo().join(BOUNDED).join("../..");
    let rmws = rmw_index::for_workspace(&workspace).expect("the workspace's providers scan");
    let board = sys
        .image_for(image)
        .and_then(|i| i.board)
        .expect("the image names its board");
    let timing = road::timing_profile(&sys, Some(image), Some(&board))
        .expect("the timing selection is valid");
    let wcet =
        road::wcet_profile(&sys, Some(image), Some("posix")).expect("the WCET selection is valid");
    let mut facts = road::image_facts(
        &rmws,
        Some(&sys.resolved_rmw(Some(image), None)),
        timing,
        wcet,
        Default::default(),
        None,
    )
    .expect("the image's facts read");
    facts.executors = Some(
        [("bounded_pkg/bounded".to_string(), generated)]
            .into_iter()
            .collect(),
    );
    facts
}

/// The acceptance bringup's `system.toml` as tracked.
fn bounded_system_toml() -> String {
    fs::read_to_string(repo().join(BOUNDED).join("system.toml")).expect("read system.toml")
}

/// Every response-time gap and refusal on the `tick.out` route, as
/// `(dim, callback)` from each missing fact, and the reason of every other
/// gap, sorted.
fn route_gaps(r: &serde_json::Value) -> Vec<String> {
    let mut out: Vec<String> = r["verdict"]["gaps"]
        .as_array()
        .expect("gaps")
        .iter()
        .map(|g| {
            let g = &g[1];
            match g["kind"].as_str() {
                Some("fact") => format!("{} on {}", g["field"], g["endpoint"]),
                _ => g.to_string(),
            }
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// RFC-0154 D1 acceptance: the image whose descriptor and selected profiles
/// state everything is `Bounded` through `chain-compose`, by the sum of its
/// terms: the 50 Hz timer's longest gap, one sampling wait of the 20 Hz
/// timer, and that timer's response time. The image is one node, so one
/// level: no less urgent level's pass tail blocks it, which would need the
/// executor's pass-tail statement no producer makes yet (GitHub #6820).
#[test]
fn the_fully_stated_image_bounds_its_chain() {
    let model = resolve(BOUNDED, "bounded");
    let c = compile_placed_with(&model, &bounded_facts("stub", &bounded_system_toml()));
    let r = route_verdict(&c, "tick.out");
    assert_eq!(r["verdict"]["kind"], "bounded", "{r:#}");
    let terms: Vec<&str> = r["segments"][0]["terms"]
        .as_array()
        .expect("terms")
        .iter()
        .map(|t| t["name"].as_str().expect("a term name"))
        .collect();
    assert_eq!(terms, vec!["source-gap", "sampling", "response"], "{r:#}");
    let term = |i: usize| r["segments"][0]["terms"][i]["value"]["known"]["us"].as_u64();
    let (gap, sampling, response) = (term(0), term(1), term(2));
    // The 50 Hz timer's period, and one period of the 20 Hz sampling timer,
    // each released at the next 1 ms kernel tick (RFC-0154 D5, GitHub #6786).
    assert_eq!(gap, Some(20_000 + 1_000), "{r:#}");
    assert_eq!(sampling, Some(50_000 + 1_000), "{r:#}");
    // R(on_sample), by hand. 1 780 µs is the response before #6820 charged
    // the pass's own work (its C and job overhead, the level's pass ahead of
    // it, the kernel tick and its jitter). Since then, everything released
    // before it starts, once each (it starts at s = 3 147 − 1 000 of its own
    // tick jitter − 509 of its C and overhead − 3 of a tick = 1 635 µs, and
    // every stream below has T > s):
    //  - `on_sample` is a timer, so it can come due just after the front of a
    //    pass and wait for the rest of it (GitHub #7428): `on_tick` and
    //    `tick_in`, which the 1 780 has, and that pass's own work once,
    //    however many of its callbacks ran: 6 chores + 11 × 2 idle polls + 3
    //    monitor check = 31, and the component's tick, 10: 41. (It was
    //    charged once per callback, 82, for a bound of 3 188.)
    //  - the pass's own work of the 11 service streams' wakes: 11 × 31 = 341
    //  - one request to each of the 11 built-in services, each a job with its
    //    overhead: 11 × (80 + 4 + 2 + 3) = 979
    //  - two more kernel ticks the longer window crosses: 2 × 3 = 6
    // 1 780 + 41 + 341 + 979 + 6 = 3 147 under the count before GitHub #7475.
    // Since #7475 the pass's own work is charged once per pass, and the
    // passes before `on_sample` starts are at most one more than the smaller
    // of the jobs competing with it released by then (28, the service
    // streams' among them) and twice those of its own level (3: its own and
    // the two timers'), rlm's `RlmProofs.Rta.order_of_passes_min`: 7 × 41 where it was 41
    // once, + 6 × 41 = 246. 3 147 + 246 = 3 393, s = 1 881.
    // Since GitHub #7796 `on_sample` also waits for the monitor check at the
    // head of the pass its own release wakes, 3: 3 396. Its start is
    // unchanged, since the check is now part of its own cost.
    let response = response.expect("the response is known");
    assert_eq!(response, 1_780 + 41 + 341 + 979 + 6 + 6 * 41 + 3, "{r:#}");
    assert_eq!(
        r["verdict"]["bound"]["us"].as_u64(),
        Some(21_000 + 51_000 + response),
        "{r:#}"
    );
    assert!(chain_findings(&c, "tick.out").is_empty());
}

/// RFC-0154 D1 acceptance, on the executor facts the built image's probe
/// reports ([`bounded_probed_facts`]). Every descriptor and profile fact is
/// stated, and the route is still not bounded: the executor states three
/// wake sources that run a pass at no stated rate (`Executor::wake`, the
/// platform wake source, and the port's unexplained park return), so the
/// sampling step's response has no bound, and the subscription the chain
/// samples has no release that settles. The bound above, with those sources
/// left out, omits their load; D1's `Bounded` on the probed facts comes back
/// when a source is charged only where the code reaches it and the port
/// bounds its early returns.
///
/// The two tests pin different things. The hand-stated one pins the
/// analysis arithmetic against inputs the test controls; this one pins what
/// a real generated image gets today. When the wake sources are rated, this
/// is the test that flips to `Bounded`, with its bound derived by hand, and
/// that flip is the acceptance of the fix.
// GitHub #7161: this test's flip to Bounded is that issue's acceptance.
#[test]
fn the_fully_stated_image_on_its_probed_executor_names_the_unrated_wake_sources() {
    let model = resolve(BOUNDED, "bounded-probed");
    let c = compile_placed_with(
        &model,
        &bounded_probed_facts("stub", &bounded_system_toml()),
    );
    let r = route_verdict(&c, "tick.out");
    assert_eq!(r["verdict"]["kind"], "unbounded", "{r:#}");
    let bounds: Vec<&str> = r["verdict"]["gaps"]
        .as_array()
        .expect("gaps")
        .iter()
        .map(|g| g[1]["bounds"].as_str().expect("a gap says what it bounds"))
        .collect();
    for source in [
        "wake source `Executor::wake`",
        "wake source `platform wake source`",
        "wake source `unexplained park return`",
    ] {
        assert!(
            bounds
                .iter()
                .any(|b| b.contains(source) && b.contains("states no rate")),
            "{source}: {bounds:#?}"
        );
    }
    let found = chain_findings(&c, "tick.out");
    assert!(
        !found.is_empty() && found.iter().all(|f| f.diag == Diag::RtChainUnbounded),
        "{found:?}"
    );
}

/// RFC-0154 D1 fire test: the same image with `crpd_us` removed from its
/// timing profile has no bound, and the report names `crpd_us`.
/// The bounded image resolved from a copy of its bringup whose contract
/// `edit` rewrites.
fn bounded_with_contract(tag: &str, edit: impl Fn(&str) -> String) -> SystemModel {
    let src = repo().join(BOUNDED);
    // Alone in its parent: the ament prefix registers every package beside it.
    let dir = common::scratch_base()
        .join(format!("{tag}-{}", common::unique_stamp()))
        .join("bounded_bringup");
    fs::create_dir_all(dir.join("launch")).expect("create the bringup copy");
    for f in ["package.xml", "system.toml", "launch/system.launch.xml"] {
        fs::copy(src.join(f), dir.join(f)).expect("copy the bringup");
    }
    let contract = fs::read_to_string(src.join("launch/system.contract.yaml")).expect("read");
    fs::write(dir.join("launch/system.contract.yaml"), edit(&contract))
        .expect("write the contract");
    resolve(dir.to_str().expect("utf-8"), tag)
}

/// The response term of the bounded chain's one segment.
fn bounded_response(model: &SystemModel) -> Option<u64> {
    let c = compile_placed_with(model, &bounded_facts("stub", &bounded_system_toml()));
    let r = route_verdict(&c, "tick.out");
    r["segments"][0]["terms"][2]["value"]["known"]["us"].as_u64()
}

// GitHub #6820: on one non-preemptive level a request counts ahead of
// `on_sample` when it is released by its start s = 1 881 µs (see
// `the_fully_stated_image_bounds_its_chain`), not over its response. A
// release AT s counts (`released_by` is ⌊(s + J)/T⌋ + 1, the closed interval
// [0, s]). So a request spacing above s gives one request per service, and
// one below it a second. The requests are not of `on_sample`'s level, so
// they add no pass to the count by its level (GitHub #7475).
#[test]
fn a_request_counts_ahead_of_the_job_when_it_is_released_by_its_start() {
    let at = |n: &str| {
        let model = bounded_with_contract(&format!("bounded-srv-{n}"), |c| {
            c.replace("min_interarrival: 100ms", &format!("min_interarrival: {n}"))
        });
        bounded_response(&model)
    };
    assert_eq!(at("2000us"), Some(3_396), "one request per service");
    // A second request to each of 11: 11 × (80 + 9 of overhead + 31 of its
    // wake's pass work), and one more tick of 3 µs.
    assert_eq!(at("1700us"), Some(3_396 + 11 * (80 + 9 + 31) + 3));
}

// GitHub #7161 -- the wake-source effect, by hand. The executor's caller
// budget (`nros-node` `wake_sources::CALLER_BUDGET`: every level, a turn,
// every 10 ms) runs a pass that releases nothing, so on the image's one
// non-preemptive level it is one more job ahead of `on_sample` for each of its
// releases by the job's start. Without it, `on_sample` starts at s = 1 635 µs
// (see `the_fully_stated_image_bounds_its_chain`). One release (at 0) is by
// then, as ⌊1 635 / 10 000⌋ + 1 = 1. Its cost is the level's pass with
// nothing released: 6 chores + 11 × 2 idle polls of the service servers + 3
// for the monitor check (level 0 is the boot level) = 31, plus the job's
// overhead 4 + 2 + 3 = 9: 40 µs. The start moves to s = 1 675, still below
// the next 1 ms tick at 2 000 and the next release at 10 000, so no further
// term moves: the response is 3 147 + 40 = 3 187 and the route
// 75 147 + 40 = 75 187. The executor's other sources charge nothing here, or
// name a gap (GitHub #7161), so this states the caller budget alone.
#[test]
fn the_callers_budget_adds_one_pass_of_its_level_ahead_of_the_job() {
    use nros_orchestration_ir::rta::{PassWake, WakeEffect, WakeLevel, WakeSource};
    let route = |pass_wake: Option<PassWake>| {
        let model = resolve(BOUNDED, "bounded-wake");
        let c = compile_placed_with(
            &model,
            &bounded_facts_waking("stub", &bounded_system_toml(), pass_wake),
        );
        let r = route_verdict(&c, "tick.out");
        assert_eq!(r["verdict"]["kind"], "bounded", "{r:#}");
        assert_eq!(r["segments"][0]["terms"][2]["name"], "response", "{r:#}");
        (
            r["verdict"]["bound"]["us"].as_u64(),
            r["segments"][0]["terms"][2]["value"]["known"]["us"].as_u64(),
        )
    };
    let caller_budget = PassWake {
        complete: true,
        unattributed: Vec::new(),
        sources: vec![WakeSource {
            name: "caller budget".into(),
            on: WakeLevel::Every,
            effect: WakeEffect::Turn,
            period_us: Some(10_000),
            call_site: None,
            per_row: None,
            trigger: None,
        }],
    };
    // Since GitHub #7475 and #7796 (see
    // `the_fully_stated_image_bounds_its_chain`) the control is 3 396. The
    // caller budget's release is not of `on_sample`'s level, so it adds no
    // pass to the count by its level, which is the smaller one here: + 40,
    // 3 436.
    assert_eq!(
        route(Some(caller_budget)),
        (Some(75_396 + 40), Some(3_396 + 40))
    );
    // The control: the same image with no wake source stated.
    assert_eq!(route(None), (Some(75_396), Some(3_396)));
}

// GitHub #6820: a pass runs a built-in service's callback once per
// request, so a node whose contract states no request spacing has a pass
// with no rate. The bounded image without its `srv:` curves names exactly
// those, and the release of `tick_in` that follows from them.
#[test]
fn the_image_without_its_service_request_spacing_is_unbounded_naming_it() {
    let model = bounded_with_contract("bounded-no-srv", |contract| {
        let kept: Vec<&str> = contract
            .lines()
            .filter(|l| !l.contains("arrival_curve: { min_interarrival:") && l.trim() != "srv:")
            .collect();
        assert_eq!(contract.lines().count() - kept.len(), 12, "the srv block");
        kept.join("\n") + "\n"
    });
    let c = compile_placed_with(&model, &bounded_facts("stub", &bounded_system_toml()));
    let r = route_verdict(&c, "tick.out");
    assert_eq!(r["verdict"]["kind"], "unbounded", "{r:#}");
    let bounds: Vec<&str> = r["verdict"]["gaps"]
        .as_array()
        .expect("gaps")
        .iter()
        .map(|g| g[1]["bounds"].as_str().expect("a fact gap"))
        .collect();
    assert_eq!(bounds.len(), 5, "{bounds:#?}");
    for named in [
        "the lifecycle transition callbacks of `/bounded` run once per request, and the \
         contract states no least spacing",
        "the set-parameter callbacks of `/bounded` run once per request, and the contract \
         states no least spacing",
        "`/bounded/tick_in` has no bounded release",
        "`/bounded/tick_in` wakes level 0 and states no release",
        "the component tick on `/bounded` runs after `/bounded/tick_in`, which states no release",
    ] {
        assert!(
            bounds.iter().any(|b| b.contains(named)),
            "{named}: {bounds:#?}"
        );
    }
}

#[test]
fn removing_one_timing_profile_row_unbounds_the_chain_naming_it() {
    let sys: String = bounded_system_toml()
        .lines()
        .filter(|l| !l.starts_with("crpd_us"))
        .map(|l| format!("{l}\n"))
        .collect();
    let model = resolve(BOUNDED, "bounded-fire");
    let c = compile_placed_with(&model, &bounded_facts("stub", &sys));
    let r = route_verdict(&c, "tick.out");
    assert_eq!(r["verdict"]["kind"], "unbounded", "{r:#}");
    assert_eq!(
        route_gaps(&r),
        vec!["\"the `kernel-overhead` fact\" on \"/bounded/on_sample\"".to_string()],
        "{r:#}"
    );
    // One finding per input route (the contract's `tick.out` has two; see
    // its comment), each naming the row.
    let found = chain_findings(&c, "tick.out");
    assert_eq!(found.len(), 2, "{found:?}");
    for f in found {
        assert_eq!(f.diag, Diag::RtChainUnbounded);
        assert!(f.message.contains("`crpd_us`"), "{}", f.message);
    }
}

/// The same image on zenoh is refused, and for one reason only: zenoh writes
/// the socket under its `zp.tx` lock, so every callback that publishes holds
/// an RMW lock across a socket write and its execution time rests on the
/// network (RFC-0150 S7.R1-lock, GitHub #6767). The chain names that refusal,
/// and the step's only other gap, `zpico_exec`'s work, traces back to it.
#[test]
fn the_same_image_on_zenoh_is_refused_only_for_its_socket_write_under_zp_tx() {
    use nros_orchestration_ir::rta::{CoreVerdicts, Outcome};
    let model = resolve(BOUNDED, "bounded-zenoh");
    let c = compile_placed_with(&model, &bounded_facts("zenoh", &bounded_system_toml()));
    let under_zp_tx = "holding RMW lock `zp.tx` across a socket write";
    let r = route_verdict(&c, "tick.out");
    assert_eq!(r["verdict"]["kind"], "unanalysable", "{r:#}");
    assert_eq!(
        r["verdict"]["construct"],
        format!(
            "`/bounded/on_sample` {under_zp_tx}, so its own execution time rests on the network"
        ),
        "{r:#}"
    );
    let found = chain_findings(&c, "tick.out");
    assert_eq!(found.len(), 2, "one per input route: {found:?}");
    assert!(
        found.iter().all(|f| f.diag == Diag::RtChainUnanalysable),
        "{found:?}"
    );
    let rta = c.results.get::<Vec<CoreVerdicts>>("rta").expect("rta ran");
    for cb in ["/bounded/on_tick", "/bounded/tick_in", "/bounded/on_sample"] {
        let v = rta
            .iter()
            .flat_map(|core| &core.verdicts)
            .find(|v| v.callback == cb)
            .unwrap_or_else(|| panic!("no verdict of {cb}"));
        let Outcome::Refused { construct, .. } = &v.outcome else {
            panic!("{cb}: {:?}", v.outcome);
        };
        assert!(construct.contains(under_zp_tx), "{cb}: {construct}");
        // The step's gaps are that refusal and the backend task's work it
        // reaches, and nothing the stub image leaves out.
        let mut dims: Vec<&str> = v
            .gaps
            .iter()
            .map(|g| g.dim)
            .filter(|d| *d != "queue-depth")
            .collect();
        dims.sort_unstable();
        dims.dedup();
        // And the release of `tick_in`, which `on_tick`'s refusal leaves
        // with no bound (GitHub #6820: its wake and tick are pass work).
        assert_eq!(
            dims,
            vec!["release", "rmw-backend", "rmw-lock-io"],
            "{cb}: {:?}",
            v.gaps
        );
        assert!(
            v.gaps
                .iter()
                .filter(|g| g.dim == "release")
                .all(|g| g.reason.contains("`/bounded/tick_in`")),
            "{cb}: {:?}",
            v.gaps
        );
        // The backend task reaches it through its `message` work, whose
        // release follows `on_tick`'s refusal: the cause it carries names
        // that refusal's construct, as a refusal carried between rounds
        // does (GitHub #7174).
        assert!(
            v.gaps.iter().any(|g| g.dim == "rmw-backend"
                && g.reason.contains("`zpico_exec`")
                && g.reason.contains(under_zp_tx)),
            "{cb}: {:?}",
            v.gaps
        );
    }
}

/// `nros rt <verb>` run for real over level files on disk: the levels
/// `c` writes for `image` go into a build directory the way a build writes
/// them, and the verb reads them back from there.
// GitHub #6329 (243's gate of #7557: no test ran the verb over files).
fn run_verb(c: &Compilation, image: &str, args: &[&str]) -> (eyre::Result<()>, String) {
    use clap::Parser;
    #[derive(Parser)]
    struct Rt {
        #[command(subcommand)]
        verb: nros_cli_core::cmd::rt::Verb,
    }
    let build = common::scratch_base().join(format!(
        "rt-verb-{image}-{}-{}",
        std::process::id(),
        common::unique_stamp()
    ));
    let dir = build.join(image).join("nros/rt");
    let to = nros_rt_driver::LevelsTo {
        dir: dir.clone(),
        image: image.to_string(),
        model_sha256: None,
    };
    c.write_levels(&to).expect("the levels are written");
    let mut argv = vec!["rt"];
    argv.extend_from_slice(args);
    let build_s = build.display().to_string();
    argv.extend_from_slice(&["--build-dir", &build_s]);
    let rt = Rt::try_parse_from(&argv).expect("the arguments parse");
    let mut out = Vec::new();
    let r = nros_cli_core::cmd::rt::run_to(rt.verb, &mut out);
    let _ = std::fs::remove_dir_all(&build);
    (r, String::from_utf8(out).expect("utf-8"))
}

/// Both M5 acceptance rows, printed by the real `nros rt chains` over the
/// level files on disk: the met route with its bound equal to its terms, and
/// the refused route naming what it lacks.
#[test]
fn nros_rt_chains_prints_both_acceptance_rows_from_the_files() {
    let met = compile_placed_with(
        &resolve(BOUNDED, "bounded-on-disk"),
        &bounded_facts("stub", &bounded_system_toml()),
    );
    let (r, text) = run_verb(&met, "bounded", &["chains"]);
    r.expect("the verb ran");
    let sum: u64 = waterfall(&met, "bounded")
        .routes
        .iter()
        .find(|r| r.chain.ends_with("tick.out"))
        .expect("tick.out")
        .bound_us
        .expect("bounded");
    assert!(
        text.contains(&format!("bound {sum} against max_latency 200000: meets")),
        "{text}"
    );

    let refused = compile_placed(&resolve(CHAIN_MERGES, "chain-on-disk"));
    let (r, text) = run_verb(&refused, "chain_merges", &["chains"]);
    r.expect("the verb ran");
    assert!(
        text.contains("no bound against max_latency 600000: not shown"),
        "{text}"
    );
    // A chain the image does not have is refused, pointing at the listing.
    let (r, _) = run_verb(&refused, "chain_merges", &["chains", "--chain", "nope"]);
    let e = format!("{:#}", r.expect_err("an unknown chain"));
    assert!(
        e.contains("`nros rt chains chain_merges` lists them"),
        "{e}"
    );
}

/// M6's sensitivity view on a real analysis: the fully stated image's
/// callbacks whose verdicts hold each have a row, printed by the real
/// `nros rt sensitivity` from the level files on disk, and each row's
/// largest C is above its C.
// GitHub #6330 (RFC-0151 M6).
#[test]
fn nros_rt_sensitivity_prints_each_stated_cs_headroom_from_the_files() {
    let c = compile_placed_with(
        &resolve(BOUNDED, "bounded-sensitivity"),
        &bounded_facts("stub", &bounded_system_toml()),
    );
    let (r, text) = run_verb(&c, "bounded", &["sensitivity"]);
    r.expect("the verb ran");
    assert!(text.starts_with("# sensitivity: bounded"), "{text}");
    assert!(text.contains("on_sample: C "), "{text}");
    assert!(text.contains(" can grow to "), "{text}");
    let (r, json) = run_verb(&c, "bounded", &["sensitivity", "--json"]);
    r.expect("the verb ran");
    let v: serde_json::Value = serde_json::from_str(&json).expect("json");
    let rows = v["rows"].as_array().expect("rows");
    assert!(!rows.is_empty(), "{v:#}");
    for row in rows {
        if let (Some(c), Some(m)) = (row["c_us"].as_u64(), row["max_c_us"].as_u64()) {
            assert!(m >= c, "{row:#}");
        }
    }
}
