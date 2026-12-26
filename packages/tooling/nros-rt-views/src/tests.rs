use super::*;
use serde_json::json;

fn file(name: &str, body: Value) -> Value {
    json!({"schema": format!("nros-rt-{name}"), "version": LEVELS_VERSION, "safety": false, name: body})
}

/// Three callbacks on one core, two levels: one meets, one misses, one has
/// no C, so every kind of cell appears.
fn levels() -> Levels {
    let rec = |cb: &str, node: &str, c: Option<u64>, t: u64, d: u64| {
        json!({"callback": cb, "node": node, "exec_us": c, "period_us": t,
               "jitter_us": 0, "deadline_us": d,
               "exec_evidence": c.map(|_| json!("measured"))})
    };
    let tir = file(
        "tir",
        json!({"callback_records": [
            rec("/a/tick", "/a", Some(2_000), 10_000, 10_000),
            rec("/b/tick", "/b", Some(9_000), 20_000, 5_000),
            rec("/c/sub", "/c", None, 50_000, 50_000),
        ]}),
    );
    let dir = file(
        "dir",
        json!({"levels": [{"core": null, "method": "per_rank", "max_levels": 8,
        "cap_source": "platform", "levels": [
            {"index": 0, "priority": 5, "members": [{"node": "/a"}]},
            {"index": 1, "priority": 6, "members": [{"node": "/b"}, {"node": "/c"}]},
        ]}]}),
    );
    let rir = file(
        "rir",
        json!({"realized": [
            {"name": "/a", "sched_class": "fifo"},
            {"name": "/b", "sched_class": "fifo"},
            {"name": "/c", "sched_class": "rr"},
        ]}),
    );
    let report = file(
        "report",
        json!({"passes": ["rta"], "findings": [
        {"code": "NROS-0024", "level": "warn", "subject": "/c", "message": "C <unstated>"}],
        "rta": [{"core": null, "verdicts": [
            {"callback": "/a/tick", "rule": "S7.R1", "outcome": {"kind": "meets", "r_us": 2_000},
             "gaps": [{"dim": "tick", "reason": "-"}]},
            {"callback": "/b/tick", "rule": "S7.R1",
             "outcome": {"kind": "misses", "r_us": 11_000, "why": "late"}, "gaps": []},
            {"callback": "/c/sub", "rule": "S7.R5",
             "outcome": {"kind": "unbounded",
                         "missing": [{"dim": "execution-time", "reason": "C is not stated"}]},
             "gaps": []},
        ]}]}),
    );
    Levels::from_files("img", &tir, &dir, &rir, &report).expect("the levels read")
}

#[test]
fn the_table_takes_every_number_from_the_levels() {
    let t = Table::of(&levels());
    let a = &t.rows[0];
    assert_eq!(
        (&a.placement, &a.c, &a.r, &a.slack),
        (
            &Placement::Placed {
                core: None,
                level: 0,
                priority: Some(5)
            },
            &Cell::Us(2_000),
            &Cell::Us(2_000),
            &Cell::Us(8_000)
        )
    );
    assert_eq!(a.c_evidence.as_deref(), Some("measured"));
    assert_eq!(a.verdict, "meets");
    assert_eq!(a.gaps, ["tick"]);
    let b = &t.rows[1];
    assert_eq!(
        (&b.slack, b.verdict.as_str()),
        (&Cell::Us(-6_000), "misses")
    );
    let c = &t.rows[2];
    assert_eq!(c.c, Cell::Unstated);
    assert_eq!(
        c.r,
        Cell::Refused("no bound until stated: C is not stated".into())
    );
    assert_eq!(c.verdict, "unbounded");
}

/// B is not recorded on its own yet, so it reads as refused on every row,
/// never as a number the analysis did not give.
#[test]
fn blocking_reads_as_refused_until_the_analysis_records_it() {
    let t = Table::of(&levels());
    assert!(
        t.rows
            .iter()
            .all(|r| r.b == Cell::Refused(BLOCKING_REFUSED.into()))
    );
    assert!(t.text().contains("B refused: blocking is not recorded"));
}

#[test]
fn the_table_text_has_a_row_per_callback_and_each_reason_once() {
    let text = Table::of(&levels()).text();
    assert!(
        text.starts_with("# response-time table: img (times in us)\n"),
        "{text}"
    );
    assert_eq!(text.matches("/a/tick").count(), 1);
    assert_eq!(text.matches("B refused").count(), 1, "{text}");
    assert!(text.contains("-6000"), "{text}");
}

#[test]
fn the_map_lists_each_levels_priority_class_and_callbacks() {
    let m = LevelMap::of(&levels());
    assert_eq!(m.cores.len(), 1);
    let l1 = &m.cores[0].levels[1];
    assert_eq!(l1.priority, Some(6));
    assert_eq!(l1.classes, ["fifo", "rr"]);
    assert_eq!(l1.callbacks, ["/b/tick", "/c/sub"]);
    assert!(matches!(m.cores[0].reserved, Cell::Refused(_)));
    assert!(
        m.text()
            .contains("core -: 2 levels of at most 8 (platform)")
    );
}

#[test]
fn utilisation_is_refused_where_a_c_is_unstated_and_summed_where_not() {
    let u = Utilisation::of(&levels());
    let c = &u.cores[0];
    assert_eq!(c.levels[0].u, Share::Ppm(200_000));
    assert_eq!(c.levels[0].u.text(), "20.0%");
    assert_eq!(
        c.levels[1].u,
        Share::Refused("C or T is not stated for /c/sub".into())
    );
    assert!(matches!(c.u, Share::Refused(_)));
    assert!(matches!(c.headroom, Share::Refused(_)));
    assert_eq!(c.bound, Share::Ppm(1_000_000));
}

/// Without a dispatch level nothing is placed: the map and the utilisation
/// say so, and the table still lists the callbacks, not analysed.
#[test]
fn levels_that_stopped_at_timing_still_give_every_view() {
    let l = levels();
    let tir = file("tir", l.tir.clone());
    let none = |n: &str| file(n, Value::Null);
    let report = file("report", json!({"passes": [], "findings": [], "rta": null}));
    let l = Levels::from_files("img", &tir, &none("dir"), &none("rir"), &report).unwrap();
    assert!(LevelMap::of(&l).refused.is_some());
    assert!(Utilisation::of(&l).refused.is_some());
    let t = Table::of(&l);
    assert_eq!(t.rows.len(), 3);
    assert!(t.rows.iter().all(|r| r.verdict == "not-analysed"));
}

#[test]
fn a_file_of_another_level_or_format_is_refused() {
    let l = levels();
    let tir = file("tir", l.tir.clone());
    let dir = file("dir", l.dir.clone());
    let e = Levels::from_files("img", &dir, &dir, &dir, &dir).unwrap_err();
    assert!(e.contains("not the tir level"), "{e}");
    let mut old = tir.clone();
    let newer = LEVELS_VERSION + 1;
    old["version"] = json!(newer);
    let e = Levels::from_files("img", &old, &dir, &dir, &dir).unwrap_err();
    assert!(e.contains(&format!("format {newer}")), "{e}");
}

#[test]
fn the_json_of_each_view_is_versioned_and_tagged() {
    let l = levels();
    let t = serde_json::to_value(Table::of(&l)).unwrap();
    assert_eq!(t["schema"], "nros-rt-view-table");
    assert_eq!(t["version"], VIEWS_VERSION);
    // One tagged shape for every value that may be missing.
    assert_eq!(t["rows"][0]["r"], json!({"kind": "us", "value": 2000}));
    assert_eq!(t["rows"][2]["c"], json!({"kind": "unstated"}));
    assert_eq!(t["rows"][0]["b"]["kind"], "refused");
    assert!(t["rows"][0]["b"]["reason"].is_string());
    assert_eq!(
        t["rows"][0]["placement"],
        json!({"kind": "placed", "core": null, "level": 0, "priority": 5})
    );
    let m = serde_json::to_value(LevelMap::of(&l)).unwrap();
    assert_eq!(m["schema"], "nros-rt-view-levels");
    let u = serde_json::to_value(Utilisation::of(&l)).unwrap();
    assert_eq!(
        u["cores"][0]["levels"][0]["u"],
        json!({"kind": "ppm", "value": 200000})
    );
    assert_eq!(u["cores"][0]["u"]["kind"], "refused");
}

/// One page, every view, no network: nothing it references is fetched.
#[test]
fn the_report_is_one_self_contained_page() {
    let html = report_html(&levels());
    assert!(html.starts_with("<!DOCTYPE html>"));
    for section in [
        "Response-time table",
        "Priority and level map",
        "Utilisation",
        "Findings",
    ] {
        assert!(html.contains(section), "{section}");
    }
    for fetch in ["<script", "<link", "src=", "http://", "https://", "@import"] {
        assert!(!html.contains(fetch), "the page fetches nothing: {fetch}");
    }
    assert!(
        html.contains("C &lt;unstated&gt;"),
        "text is escaped: {html}"
    );
    assert_eq!(
        html,
        report_html(&levels()),
        "the same levels, the same bytes"
    );
}

/// An unchecked assumption has a place of its own on the page; a report with
/// none has no such section.
#[test]
fn the_report_lists_what_it_assumes_unchecked() {
    let mut l = levels();
    assert!(!report_html(&l).contains("Unchecked assumptions"));
    l.report["assumptions"] = json!([{"text": "no <x>", "checked": false, "issue": 7}]);
    let html = report_html(&l);
    assert!(html.contains("<h2>Unchecked assumptions</h2>"));
    assert!(
        html.contains("<li>no &lt;x&gt; (unchecked, #7)</li>"),
        "{html}"
    );
}

// GitHub #6767: an assumption the board states has no issue to replace it,
// and the page never prints a `null` as an issue number.
#[test]
fn a_stated_assumption_is_listed_without_an_issue() {
    let mut l = levels();
    l.report["assumptions"] = json!([{"text": "the link drains", "checked": false, "issue": null}]);
    let html = report_html(&l);
    assert!(
        html.contains("<li>the link drains (stated by the board, unchecked)</li>"),
        "{html}"
    );
    assert!(!html.contains("#null"), "{html}");
}

/// The views of a real bake: the derived-sched-tasks fixture's levels, as
/// the bake test records them.
#[test]
fn every_view_renders_the_levels_of_a_real_bake() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../cli/nros-cli-core/tests/golden/rt-emit");
    let read = |l: &str| -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(dir.join(format!("zephyr.{l}.json"))).unwrap(),
        )
        .unwrap()
    };
    let l = Levels::from_files(
        "zephyr",
        &read("tir"),
        &read("dir"),
        &read("rir"),
        &read("report"),
    )
    .expect("the bake's levels read");
    let t = Table::of(&l);
    assert_eq!(t.rows.len(), 4);
    assert!(
        t.rows
            .iter()
            .all(|r| matches!(r.placement, Placement::Placed { .. }))
    );
    // The fixture states no C, so every R is unbounded on its missing facts.
    assert!(t.rows.iter().all(|r| r.verdict == "unbounded"));
    assert_eq!(LevelMap::of(&l).cores[0].levels.len(), 2);
    assert!(Utilisation::of(&l).cores[0].u.text() == "refused");
    assert!(report_html(&l).contains("/mrm_handler"));
}

/// A node whose groups sit in two levels is in both, and the levels do not
/// say which group runs where: its placement and every U it touches are
/// refused, never counted once per level.
#[test]
fn a_node_split_across_levels_is_refused_never_counted_twice() {
    let rec = |cb: &str, node: &str, c: u64, t: u64| {
        json!({"callback": cb, "node": node, "exec_us": c, "period_us": t,
               "jitter_us": 0, "deadline_us": t})
    };
    let tir = file(
        "tir",
        json!({"callback_records": [
            rec("/a/tick", "/a", 1_000, 10_000),
            rec("/s/fast", "/s", 1_000, 10_000),
            rec("/s/slow", "/s", 5_000, 100_000),
        ]}),
    );
    let dir = file(
        "dir",
        json!({"levels": [{"core": null, "levels": [
            {"index": 0, "priority": 5, "members": [
                {"node": "/a", "groups": ["main"]},
                {"node": "/s", "groups": ["ctrl"]},
            ]},
            {"index": 1, "priority": 6, "members": [{"node": "/s", "groups": ["telemetry"]}]},
        ]}]}),
    );
    let none = |n: &str| file(n, Value::Null);
    let report = file("report", json!({"passes": [], "findings": [], "rta": null}));
    let l = Levels::from_files("img", &tir, &dir, &none("rir"), &report).unwrap();

    let t = Table::of(&l);
    assert!(matches!(
        t.rows[0].placement,
        Placement::Placed { level: 0, .. }
    ));
    for r in &t.rows[1..] {
        assert_eq!(
            r.placement,
            Placement::Refused(SPLIT_REFUSED.into()),
            "{}",
            r.callback
        );
    }
    assert!(t.text().contains("placement of /s refused"), "{}", t.text());

    let m = LevelMap::of(&l);
    let levels = &m.cores[0].levels;
    assert_eq!(levels[0].split_nodes, ["/s"]);
    assert_eq!(
        levels[0].callbacks,
        ["/a/tick"],
        "a split node's callbacks are listed nowhere"
    );
    assert!(levels[1].callbacks.is_empty());
    // The map names the groups each level runs, though not their callbacks.
    assert_eq!(levels[0].groups["/s"], ["ctrl"]);
    assert_eq!(levels[1].groups["/s"], ["telemetry"]);
    assert!(m.text().contains("/s (split: ctrl)"), "{}", m.text());
    assert!(m.text().contains("/s (split: telemetry)"), "{}", m.text());

    let u = Utilisation::of(&l);
    let c = &u.cores[0];
    for (i, l) in c.levels.iter().enumerate() {
        assert!(
            matches!(&l.u, Share::Refused(why) if why.starts_with(SPLIT_REFUSED)),
            "level {i}: {:?}",
            l.u
        );
    }
    assert!(matches!(&c.u, Share::Refused(why) if why.contains("/s")));
    assert!(matches!(c.headroom, Share::Refused(_)));
}

/// Every reason a view prints reads as one sentence: no run of spaces left
/// by a lost line continuation.
#[test]
fn the_refusal_reasons_have_no_runs_of_spaces() {
    for reason in [SPLIT_REFUSED, BLOCKING_REFUSED] {
        assert!(!reason.contains("  "), "{reason:?}");
    }
}

/// A level file of an older format (an older nros left it in the build) is
/// refused, saying which file and to rebuild, never read as current.
#[test]
fn a_level_of_an_older_format_is_refused_saying_to_rebuild() {
    let mut old = file("rir", json!({}));
    old["version"] = json!(LEVELS_VERSION - 1);
    let current = |n: &str| file(n, json!({}));
    let e = Levels::from_files(
        "zephyr",
        &current("tir"),
        &current("dir"),
        &old,
        &current("report"),
    )
    .unwrap_err();
    let older = format!("the rir file is format {}", LEVELS_VERSION - 1);
    assert!(e.contains(&older), "{e}");
    assert!(e.contains("rebuild the image with this nros"), "{e}");
}

/// A timing level whose merges hold a refused time loads unchanged, and the
/// views read it as before: no view interprets the merges' facts, which is
/// why that value was added without a format change.
#[test]
fn a_timing_level_holding_a_refused_time_loads_unchanged() {
    let l = levels();
    let mut body = l.tir.clone();
    let refused = json!({"kind": "refused", "refusals": [
        {"origin": "/s/srv", "construct": "c", "rule": "r"}
    ]});
    body["merges"] = json!([{"inputs": [{"source": {"max_gap_us": refused}}]}]);
    let tir = file("tir", body.clone());
    let at = |n: &str, v: &Value| file(n, v.clone());
    let loaded = Levels::from_files(
        "img",
        &tir,
        &at("dir", &l.dir),
        &at("rir", &l.rir),
        &at("report", &l.report),
    )
    .expect("a refused time is a value a timing level may hold");
    assert_eq!(loaded.tir, body);
    assert_eq!(Table::of(&loaded).rows.len(), Table::of(&l).rows.len());
}

// GitHub #6329 -- the chain waterfall.
fn with_chains(chains: Value) -> Levels {
    Levels::from_files(
        "img",
        &file("tir", json!({"callback_records": []})),
        &file("dir", json!({"levels": []})),
        &file("rir", json!({"realized": []})),
        &file("report", json!({"findings": [], "chains": chains})),
    )
    .expect("levels")
}

/// A level that never ran the chain analysis says so, which is not an image
/// with no chains; an image with none says that.
#[test]
fn the_waterfall_tells_not_analysed_from_no_chains() {
    let not_run = Chains::of(&with_chains(Value::Null));
    assert!(!not_run.analysed);
    assert!(
        not_run.text().contains("not analysed"),
        "{}",
        not_run.text()
    );
    let none = Chains::of(&with_chains(json!([])));
    assert!(none.analysed && none.routes.is_empty());
    assert!(
        none.text().contains("states no event chain"),
        "{}",
        none.text()
    );
}

/// A missed requirement shows its bound against `max_latency`; a refused
/// construct names the rule it breaks; a gap names the fact to state.
#[test]
fn the_waterfall_shows_a_miss_a_refusal_and_a_gap() {
    let step = json!({"node": "/n", "callback": "on_in"});
    let hop = json!({"topic": "/in", "kind": "subscription"});
    let known = |name: &str, us: u64| json!({"name": name, "value": {"known": {"us": us, "evidence": "measured"}}});
    let w = Chains::of(&with_chains(json!([
        {"chain": "a", "input_route_index": 0, "premises": ["p"], "max_latency_us": 100,
         "segments": [{"step": step, "hop": hop, "terms": [known("source-gap", 80), known("response", 40)]}],
         "verdict": {"kind": "bounded", "bound": {"us": 120, "evidence": "measured"}},
         "judged": {"kind": "misses", "max_latency_us": 100}},
        {"chain": "b", "input_route_index": 0, "premises": ["p"], "max_latency_us": null,
         "segments": [], "verdict": {"kind": "unanalysable", "construct": "a cycle", "rule": "S7.R6"},
         "judged": {"kind": "no_requirement"}},
        {"chain": "c", "input_route_index": 1, "premises": ["p"], "max_latency_us": 500,
         "segments": [{"step": step, "hop": hop, "terms": [
             {"name": "source-gap", "value": {"gap": {"kind": "fact", "endpoint": "/in", "field": "min_rate", "bounds": "the source gap"}}}]}],
         "verdict": {"kind": "unbounded", "gaps": [[0, {"kind": "fact", "endpoint": "/in", "field": "min_rate", "bounds": "the source gap"}]]},
         "judged": {"kind": "not_shown", "max_latency_us": 500}},
    ])));
    let verdicts: Vec<&str> = w.routes.iter().map(|r| r.verdict.as_str()).collect();
    assert_eq!(verdicts, ["misses", "refused", "not shown"]);
    let text = w.text();
    assert!(
        text.contains("bound 120 against max_latency 100: misses"),
        "{text}"
    );
    assert!(text.contains("total 120"), "{text}");
    assert!(text.contains("a cycle is not analysed: S7.R6"), "{text}");
    assert!(
        text.contains("step 0: `min_rate` on `/in` is not stated (it bounds the source gap)"),
        "{text}"
    );
    assert_eq!(w.clone().only("c").routes.len(), 1);
    let json = serde_json::to_value(&w).expect("serialises");
    assert_eq!(json["schema"], "nros-rt-view-chains");
}

// GitHub #6329 -- bound against observation.
fn observed(image: &str, rows: Value) -> Value {
    json!({"schema": OBSERVED_SCHEMA, "run": {"image": image, "commit": "abc", "source": "counters"},
           "callbacks": rows})
}

/// Each observed maximum is put beside its bound: R against the verdict's
/// R, C against the stated C, and a missed deadline against a verdict that
/// meets. Above a bound is `above`; no bound is `no bound`, never a pass.
#[test]
fn each_observation_is_put_beside_its_bound() {
    let l = levels();
    let cmp = Compare::of(
        &l,
        &observed(
            "img",
            json!([
                {"callback": "/a/tick", "jobs": 10, "max_response_us": 2_000, "response_from": {"name": "release", "value": 2}, "max_exec_us": 2_100,
                 "missed_deadlines": 1},
                {"callback": "/c/sub", "jobs": 3, "max_response_us": 7, "response_from": {"name": "release", "value": 2}},
                {"callback": "/zz/gone", "jobs": 1},
            ]),
        ),
    )
    .expect("compares");
    let a = &cmp.rows[0];
    let outcomes: Vec<(&str, &str)> = a.checks.iter().map(|c| (c.what, c.outcome)).collect();
    assert_eq!(
        outcomes,
        [
            ("response", "within"),
            ("execution", "above"),
            ("deadline", "above")
        ],
        "{a:#?}"
    );
    assert_eq!(cmp.rows[1].jobs, 0, "/b/tick was not observed");
    assert_eq!(cmp.rows[2].checks[0].outcome, "no bound", "/c/sub has no R");
    assert_eq!(cmp.unknown, ["/zz/gone"]);
    assert_eq!(cmp.above().count(), 2);
    let text = cmp.text();
    assert!(
        text.contains("/a/tick: C observed 2100 over 10 job(s), bound 2000: above"),
        "{text}"
    );
    assert!(text.contains("/b/tick: not observed"), "{text}");
}

/// Observations of another image, or another format, are refused.
#[test]
fn observations_of_another_image_or_format_are_refused() {
    let l = levels();
    let other = Compare::of(&l, &observed("other", json!([]))).unwrap_err();
    assert!(other.contains("`other`"), "{other}");
    let fmt = Compare::of(&l, &json!({"schema": "nros.wcet.measurements/1"})).unwrap_err();
    assert!(fmt.contains("reads `nros.rt.observed/1`"), "{fmt}");
}

/// What a response was measured from decides its check: from the release,
/// within or above; from readiness or a burst's readiness, which may start
/// after the message arrived, only above says anything; not measured, no
/// check.
#[test]
fn the_response_check_follows_what_the_response_was_measured_from() {
    let mut l = levels();
    let mut tir = l.tir.clone();
    tir["callback_records"][0]["kind"] = json!("timer");
    tir["callback_records"][2]["kind"] = json!("subscription");
    l = Levels { tir, ..l };
    let row = |cb: &str, r: u64, name: &str, value: u64| {
        json!({"callback": cb, "jobs": 1, "max_response_us": r,
               "response_from": {"name": name, "value": value}})
    };
    let outcome = |rows: Value, cb: &str| -> Option<&'static str> {
        let c = Compare::of(&l, &observed("img", rows)).expect("compared");
        let r = c.rows.iter().find(|r| r.callback == cb).unwrap();
        r.checks
            .iter()
            .find(|c| c.what == "response")
            .map(|c| c.outcome)
    };
    // /a/tick is a timer bounded at 2000; /c/sub has no bound.
    assert_eq!(
        outcome(json!([row("/a/tick", 1_500, "release", 2)]), "/a/tick"),
        Some("within")
    );
    assert_eq!(
        outcome(json!([row("/a/tick", 1_500, "readiness", 1)]), "/a/tick"),
        Some("lower bound only")
    );
    assert_eq!(
        outcome(json!([row("/a/tick", 2_500, "readiness", 1)]), "/a/tick"),
        Some("above")
    );
    assert_eq!(
        outcome(
            json!([row("/a/tick", 1_500, "burst_readiness", 3)]),
            "/a/tick"
        ),
        Some("lower bound only")
    );
    assert_eq!(
        outcome(json!([row("/a/tick", 9_999, "none", 0)]), "/a/tick"),
        None
    );
    // From the job's own start, R is the execution time alone: a lower
    // bound under its bound, a miss above it.
    assert_eq!(
        outcome(json!([row("/a/tick", 1_500, "start", 4)]), "/a/tick"),
        Some("lower bound only")
    );
    assert_eq!(
        outcome(json!([row("/a/tick", 2_500, "start", 4)]), "/a/tick"),
        Some("above")
    );
    assert_eq!(
        outcome(json!([row("/c/sub", 5, "readiness", 1)]), "/c/sub"),
        Some("no bound")
    );
    // Readiness is stamped no earlier than an instant the message is proven
    // present, so on a subscription too, whatever its queue, only above
    // says anything.
    let mut tir = l.tir.clone();
    tir["callback_records"][0]["kind"] = json!("subscription");
    tir["callback_records"][0]["queue_depth"] = json!(1);
    let l = Levels { tir, ..l.clone() };
    let c = Compare::of(
        &l,
        &observed("img", json!([row("/a/tick", 1_500, "readiness", 1)])),
    )
    .expect("compared");
    assert_eq!(c.rows[0].checks[0].outcome, "lower bound only");
    let c = Compare::of(
        &l,
        &observed("img", json!([row("/a/tick", 2_500, "readiness", 1)])),
    )
    .expect("compared");
    assert_eq!(
        c.rows[0].checks[0].outcome, "above",
        "a lower bound above its bound is a miss"
    );
}

/// A name and number that disagree, an unknown name, or a response time
/// with nothing saying what it was measured from are refused, never read
/// as one of the others.
#[test]
fn a_response_from_the_tool_cannot_read_is_refused() {
    let l = levels();
    let try_row = |rf: Value| {
        let mut r = json!({"callback": "/a/tick", "jobs": 1, "max_response_us": 10});
        if !rf.is_null() {
            r["response_from"] = rf;
        }
        Compare::of(&l, &observed("img", json!([r]))).unwrap_err()
    };
    let e = try_row(json!({"name": "readiness", "value": 2}));
    assert!(e.contains("`readiness` = 2, and `readiness` is 1"), "{e}");
    let e = try_row(json!({"name": "dispatch", "value": 4}));
    assert!(
        e.contains("names `dispatch`, which this tool does not know"),
        "{e}"
    );
    let e = try_row(Value::Null);
    assert!(e.contains("no `response_from`"), "{e}");
}

// GitHub #6330 -- `nros rt export`.

/// Whether the `dot` first on PATH is Graphviz's, by what `dot -V` says
/// about itself: `false` when there is no `dot` at all (the caller fails as
/// an unmet precondition), and a FAILED test when another program carries the
/// name (a dotfiles manager, say). Piping a graph to that program would fail
/// over nothing about the graph, and skipping would pass a check that never
/// ran, so the failure names what was found and the fix (GitHub #7619).
fn graphviz_dot() -> bool {
    let Ok(out) = std::process::Command::new("dot").arg("-V").output() else {
        return false;
    };
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if said.to_ascii_lowercase().contains("graphviz") {
        return true;
    }
    let path = std::process::Command::new("sh")
        .args(["-c", "command -v dot"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let first = said.lines().next().unwrap_or("").trim();
    panic!(
        "`dot` on PATH is {path}, which is not Graphviz (`dot -V` said {first:?}); put \
         Graphviz's dot first on PATH"
    );
}

/// Render `dot` with Graphviz, failing the test when Graphviz refuses it, when
/// the `dot` on PATH is another program, or when this host has no `dot` at
/// all: a test in scope never passes on a check it could not run.
fn renders(dot: &str) {
    use std::io::Write as _;
    if !graphviz_dot() {
        unmet_tool("Graphviz `dot`", "graphviz", "the graph cannot be rendered");
    }
    let child = std::process::Command::new("dot")
        .arg("-Tsvg")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = child.expect("Graphviz `dot` answered `-V`, so it starts");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(dot.as_bytes())
        .expect("write");
    let out = child.wait_with_output().expect("dot ran");
    assert!(
        out.status.success(),
        "dot refused the graph: {}\n{dot}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("<svg"));
}

/// The level graph names every callback inside its level, with the level's
/// priority, and renders.
#[test]
fn the_level_graph_shows_each_callback_in_its_level_and_renders() {
    let dot = export_dot(&levels(), Graph::Levels);
    for want in [
        "\"level 0, priority 5\"",
        "\"level 1, priority 6\"",
        "\"/a/tick\" [shape=box]",
        "\"/c/sub\" [shape=box]",
    ] {
        assert!(dot.contains(want), "missing {want} in:\n{dot}");
    }
    renders(&dot);
}

/// The topic and chain graphs draw a publisher through its topic to the
/// callback it releases, and a chain route step by step; both render, and an
/// image with neither is an empty graph, not an error.
#[test]
fn the_topic_and_chain_graphs_draw_the_hops_and_render() {
    let base = levels();
    let mut tir = base.tir.clone();
    tir["merges"] = json!([{
        "callback": {"node": "/b", "callback": "p"},
        "inputs": [{"callback": "/b/tick", "topic": "/x", "kind": "triggering",
                    "publishers": [{"node": "/a", "callback": "tick"}]}]
    }]);
    tir["routes"] = json!([{
        "chain": "c", "input_route_index": 0, "max_latency_us": 9000,
        "steps": [{"node": "/b", "callback": "p"}],
        "hops": [{"topic": "/x", "kind": "triggering"}]
    }]);
    let with = Levels {
        tir,
        ..base.clone()
    };
    let topics = export_dot(&with, Graph::Topics);
    assert!(topics.contains("\"/a/tick\" -> \"/x\""), "{topics}");
    assert!(topics.contains("\"/x\" -> \"/b/tick\""), "{topics}");
    let chains = export_dot(&with, Graph::Chains);
    assert!(
        chains.contains("c, input route 0, max_latency 9000 us"),
        "{chains}"
    );
    assert!(chains.contains("[label=\"/x\"]"), "{chains}");
    for g in [&topics, &chains, &export_dot(&base, Graph::Chains)] {
        renders(g);
    }
}

/// The JSON export holds the four levels under one versioned schema.
#[test]
fn the_json_export_holds_the_four_levels() {
    let l = levels();
    let v = export_json(&l);
    assert_eq!(v["schema"], "nros-rt-export");
    assert_eq!(v["version"], EXPORT_VERSION);
    for k in ["tir", "dir", "rir", "report"] {
        assert!(v[k].is_object(), "{k}: {v:#}");
    }
}

// GitHub #6330 -- the sensitivity view.

fn with_sensitivity(sens: Value) -> Levels {
    let mut l = levels();
    l.report["sensitivity"] = sens;
    l
}

/// Each row puts C, its evidence, the largest C that keeps every verdict,
/// the headroom and the callback first not shown to meet its deadline side by
/// side; a headroom under a fifth of C is tight; a C nothing depends on says so.
#[test]
fn the_sensitivity_view_states_each_cs_headroom_and_what_misses_first() {
    let s = Sensitivity::of(&with_sensitivity(json!([{"core": null, "rows": [
        {"callback": "/a/tick", "c_us": 2_000, "max_c_us": 5_000, "limited_by": "/b/tick"},
        {"callback": "/b/tick", "c_us": 9_000, "max_c_us": 9_500, "limited_by": "/b/tick"},
        {"callback": "/c/sub", "c_us": 10, "max_c_us": null, "limited_by": null},
    ]}])));
    assert!(s.analysed);
    assert_eq!(s.rows.len(), 3);
    let a = &s.rows[0];
    assert_eq!(
        (a.headroom_us, a.headroom_percent, a.tight),
        (Some(3_000), Some(150), false)
    );
    assert_eq!(a.evidence.as_deref(), Some("measured"));
    let b = &s.rows[1];
    assert_eq!(
        (b.headroom_us, b.headroom_percent, b.tight),
        (Some(500), Some(5), true)
    );
    let text = s.text();
    assert!(
        text.contains(
            "/a/tick: C 2000 (measured) can grow to 5000 (+3000, 150%) before `/b/tick` is not shown to meet its deadline"
        ),
        "{text}"
    );
    assert!(text.contains("/b/tick: C 9000 (measured) can grow to 9500 (+500, 5%) before `/b/tick` is not shown to meet its deadline: tight, under 20% of C"), "{text}");
    assert!(
        text.contains("/c/sub: C 10: no verdict depends on it below one hour"),
        "{text}"
    );
    let json = serde_json::to_value(&s).expect("serialises");
    assert_eq!(json["schema"], "nros-rt-view-sensitivity");
    assert!(
        report_html(&with_sensitivity(json!([{"core": null, "rows": [
        {"callback": "/a/tick", "c_us": 2_000, "max_c_us": 5_000, "limited_by": "/b/tick"}]}])))
        .contains("<h2>Sensitivity</h2>")
    );
}

/// No analysis is not the same as no rows: the view says which.
#[test]
fn the_sensitivity_view_tells_not_analysed_from_no_rows() {
    let none = Sensitivity::of(&with_sensitivity(Value::Null));
    assert!(!none.analysed);
    assert!(none.text().contains("not analysed"), "{}", none.text());
    let empty = Sensitivity::of(&with_sensitivity(json!([{"core": null, "rows": []}])));
    assert!(empty.analysed && empty.rows.is_empty());
    assert!(
        empty
            .text()
            .contains("no callback with a stated C has a verdict that holds")
    );
}

/// A run that lost records may have missed a larger maximum, so an
/// observation under its bound is a lower bound only; above is still a
/// finding. A count that is not a count is refused.
#[test]
fn a_run_that_lost_records_gives_only_lower_bounds() {
    let l = levels();
    let rows = json!([
        {"callback": "/a/tick", "jobs": 10, "max_response_us": 1_500,
         "response_from": {"name": "release", "value": 2}, "max_exec_us": 2_100,
         "missed_deadlines": 0},
    ]);
    let with_lost = |lost: Value| {
        let mut o = observed("img", rows.clone());
        o["run"]["lost_records"] = lost;
        Compare::of(&l, &o)
    };
    let outcomes = |c: &Compare| -> Vec<(&'static str, &'static str)> {
        c.rows[0]
            .checks
            .iter()
            .map(|c| (c.what, c.outcome))
            .collect()
    };
    let none_lost = with_lost(json!(0)).expect("compares");
    assert_eq!(
        outcomes(&none_lost),
        [("response", "within"), ("execution", "above")]
    );
    let lost = with_lost(json!(3)).expect("compares");
    assert_eq!(lost.run.lost_records, Some(3));
    assert_eq!(
        outcomes(&lost),
        [("response", "lower bound only"), ("execution", "above")]
    );
    let text = lost.text();
    assert!(text.contains("# the run lost 3 record(s)"), "{text}");
    assert!(
        text.contains("/b/tick: not observed (the run lost records, so it may have run)"),
        "{text}"
    );
    for bad in [json!(-1), json!("3"), json!(1.5)] {
        let e = with_lost(bad.clone()).unwrap_err();
        assert!(e.contains("`lost_records` is"), "{bad}: {e}");
    }
}

/// Only the executor's counters may leave out the missed-deadline count to
/// mean none; any other source that leaves it out did not count them, and
/// the comparison says so.
#[test]
fn missed_deadlines_a_trace_did_not_count_are_not_measured() {
    let l = levels();
    let rows = json!([{"callback": "/a/tick", "jobs": 4}]);
    let deadline = |source: &str| {
        let mut o = observed("img", rows.clone());
        o["run"]["source"] = json!(source);
        let c = Compare::of(&l, &o).expect("compares");
        let outcome = c.rows[0]
            .checks
            .iter()
            .find(|c| c.what == "deadline")
            .map(|c| c.outcome);
        (outcome, c.text())
    };
    assert_eq!(deadline("counters").0, None);
    let (outcome, text) = deadline("trace");
    assert_eq!(outcome, Some("not measured"));
    assert!(
        text.contains("/a/tick: missed deadlines not measured (the trace did not count them)"),
        "{text}"
    );
}

/// Producers round every time upward, so an observation over its bound by
/// no more than the run's stated rounding margin (1 µs when unstated) is
/// `at the bound`, not a miss; a margin that is not a count is refused.
#[test]
fn an_observation_over_its_bound_only_by_rounding_is_at_the_bound() {
    let l = levels();
    // /a/tick: R bound 2000 (verdict meets), C bound 2000.
    let outcome = |r: u64, margin: Value| {
        let mut o = observed(
            "img",
            json!([{"callback": "/a/tick", "jobs": 1, "max_response_us": r,
                    "response_from": {"name": "release", "value": 2}, "missed_deadlines": 0}]),
        );
        if !margin.is_null() {
            o["run"]["rounding_margin_us"] = margin;
        }
        Compare::of(&l, &o).map(|c| c.rows[0].checks[0].outcome)
    };
    assert_eq!(outcome(2_000, Value::Null), Ok("within"));
    assert_eq!(outcome(2_001, Value::Null), Ok("at the bound"));
    assert_eq!(outcome(2_002, Value::Null), Ok("above"));
    assert_eq!(outcome(2_005, json!(5)), Ok("at the bound"));
    assert_eq!(outcome(2_006, json!(5)), Ok("above"));
    let e = outcome(2_000, json!(-1)).unwrap_err();
    assert!(e.contains("`rounding_margin_us` is -1"), "{e}");
}

/// A job a trace saw and could not measure (cut off by the end of the
/// capture) may have been the longest, so that row's maxima are lower
/// bounds only, and no other row's. A callback the trace refused is printed
/// with its reason, never as not observed.
#[test]
fn a_row_with_excluded_jobs_gives_only_lower_bounds_and_refusals_say_why() {
    let l = levels();
    let mut o = observed(
        "img",
        json!([
            {"callback": "/a/tick", "jobs": 10, "max_response_us": 1_500,
             "response_from": {"name": "release", "value": 2}, "max_exec_us": 2_100,
             "missed_deadlines": 0, "excluded_jobs": 2},
            {"callback": "/b/tick", "jobs": 4, "max_exec_us": 1_000,
             "missed_deadlines": 0, "excluded_jobs": 0},
        ]),
    );
    o["refused"] = json!([
        {"handle": 3, "name": "sub", "callback": "/c/sub",
         "reason": "its triples could not be paired"},
        {"handle": 9, "name": "ghost",
         "reason": "it has events but no registration in the capture, so it names no callback"},
    ]);
    let c = Compare::of(&l, &o).expect("compares");
    let outcomes = |cb: &str| -> Vec<(&'static str, &'static str)> {
        c.rows
            .iter()
            .find(|r| r.callback == cb)
            .unwrap()
            .checks
            .iter()
            .map(|c| (c.what, c.outcome))
            .collect()
    };
    assert_eq!(
        outcomes("/a/tick"),
        [("response", "lower bound only"), ("execution", "above")]
    );
    assert_eq!(outcomes("/b/tick"), [("execution", "within")]);
    assert_eq!(c.rows[0].excluded_jobs, 2);
    assert_eq!(c.refused.len(), 2);
    let text = c.text();
    assert!(
        text.contains(
            "/a/tick: 2 job(s) not measured (cut off by the end of the capture or a gap)"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "/c/sub: not reported (the counters saw it and refused it: its triples could not be \
             paired)"
        ),
        "{text}"
    );
    assert!(!text.contains("/c/sub: not observed"), "{text}");
    assert!(
        text.contains("ghost: refused by the counters: it has events but no registration"),
        "{text}"
    );

    let mut bad = o.clone();
    bad["callbacks"][0]["excluded_jobs"] = json!(-1);
    let e = Compare::of(&l, &bad).unwrap_err();
    assert!(e.contains("excluded_jobs is not a count"), "{e}");
    let mut bad = o;
    bad["refused"] = json!([{"handle": 1}]);
    let e = Compare::of(&l, &bad).unwrap_err();
    assert!(e.contains("refused[0] gives no `reason`"), "{e}");
}

// GitHub #6330 -- the AMALTHEA export.

/// The fixture with releases stated and one chain route.
fn levels_with_a_chain() -> Levels {
    let base = levels();
    let mut tir = base.tir.clone();
    for r in tir["callback_records"].as_array_mut().unwrap() {
        r["release"] = json!("periodic");
    }
    tir["callback_records"][1]["jitter_us"] = json!(300);
    tir["routes"] = json!([{
        "chain": "c", "input_route_index": 0, "max_latency_us": 9000,
        "steps": [{"node": "/a", "callback": "tick"}, {"node": "/c", "callback": "sub"}],
        "hops": [{"topic": "/x", "kind": "triggering"}]
    }]);
    Levels { tir, ..base }
}

/// Fail the calling test because a tool it needs is not on PATH. The marker is
/// `nros_tests::unmet!`'s, spelled here because this crate does not depend on
/// `nros-tests`: in scope and unmet is a failure, never a skip or a pass.
/// `prereq` is the tool's `[prereq.<key>]` in `nros-sdk-index.toml`, which the
/// CI runner image installs.
fn unmet_tool(tool: &str, prereq: &str, consequence: &str) -> ! {
    panic!(
        "[UNMET PRECONDITION] {tool} is not on PATH, so {consequence}; install it \
         (`[prereq.{prereq}]` in nros-sdk-index.toml names the package)"
    )
}

/// The AMALTHEA XMI schema `model` is checked against by `xmllint`: its
/// `stderr` on a refusal, `Ok` on a pass, `None` when this host has no
/// `xmllint`. The schema is APP4MC's own file, kept unmodified under
/// `tests/data/amalthea/` (its README says where from); it imports EMF's
/// `platform:/` XMI schema, which exists only inside Eclipse, so the check
/// runs against a temporary copy whose import names our `XMI.xsd` beside it.
fn xmllint(model: &str) -> Option<Result<(), String>> {
    let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/amalthea");
    let schema = std::fs::read_to_string(data.join("amalthea-xmi.xsd")).expect("the schema");
    let upstream = "schemaLocation=\"platform:/plugin/org.eclipse.emf.ecore/model/XMI.xsd\"";
    assert_eq!(
        schema.matches(upstream).count(),
        1,
        "the schema imports EMF's XMI schema once, by its platform:/ location"
    );
    let dir = std::env::temp_dir().join(format!(
        "nros-amalthea-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("amalthea-xmi.xsd"),
        schema.replace(upstream, "schemaLocation=\"XMI.xsd\""),
    )
    .unwrap();
    std::fs::copy(data.join("XMI.xsd"), dir.join("XMI.xsd")).unwrap();
    let file = dir.join("model.amxmi");
    std::fs::write(&file, model).unwrap();
    let out = std::process::Command::new("xmllint")
        .args(["--noout", "--schema"])
        .arg(dir.join("amalthea-xmi.xsd"))
        .arg(&file)
        .output();
    let _ = std::fs::remove_dir_all(&dir);
    let out = out.ok()?;
    Some(if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    })
}

/// Validate `model` against the AMALTHEA XMI schema; an unmet precondition
/// when this host has no `xmllint`.
fn validates(model: &str) {
    match xmllint(model) {
        None => unmet_tool("xmllint", "xmllint", "the model cannot be validated"),
        Some(Ok(())) => {}
        Some(Err(why)) => panic!("the model does not validate: {why}\n{model}"),
    }
}

/// The validation can fail: a model with an attribute value and an element
/// the schema does not have is refused, so a pass above means something.
#[test]
fn the_schema_check_refuses_a_model_the_schema_does_not_allow() {
    let bad = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<am:Amalthea xmlns:am=\"{AMALTHEA_NS}\" \
         xmlns:xmi=\"http://www.omg.org/XMI\" \
         xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xmi:version=\"2.0\">\n  \
         <swModel>\n    <tasks name=\"t\" preemption=\"sometimes\"/>\n    <runnable \
         name=\"r\"/>\n  </swModel>\n</am:Amalthea>\n"
    );
    match xmllint(&bad) {
        None => unmet_tool("xmllint", "xmllint", "the refusal cannot be checked"),
        Some(Ok(())) => panic!("a model the schema does not allow validated:\n{bad}"),
        Some(Err(why)) => assert!(why.contains("fails to validate"), "{why}"),
    }
}

/// Every callback is a runnable with its C in ticks of a 1 MHz core, called
/// by its own task at its level's priority, released by its period and
/// jitter; a chain is an event chain with its reaction constraint; a C no
/// record states is not written.
#[test]
fn the_amalthea_model_carries_tasks_priorities_releases_and_chains() {
    let m = export_amalthea(&levels_with_a_chain());
    for want in [
        &format!("xmlns:am=\"{AMALTHEA_NS}\"") as &str,
        "<runnables name=\"/a/tick\" callback=\"true\">",
        "<default xsi:type=\"am:DiscreteValueConstant\" value=\"2000\"/>",
        "<tasks name=\"task /a/tick\" tags=\"core0%20level%200?type=Tag\"",
        "runnable=\"%2Fa%2Ftick?type=Runnable\"",
        "<recurrence value=\"20000\" unit=\"us\"/>",
        "<value value=\"300\" unit=\"us\"/>",
        "<defaultValue value=\"1.0\" unit=\"MHz\"/>",
        "<value xsi:type=\"am:IntegerObject\" value=\"6\"/>",
        "<eventChains name=\"c route 0\"",
        "type=\"Reaction\" scope=\"c%20route%200?type=EventChain\"",
        "<maximum value=\"9000\" unit=\"us\"/>",
    ] {
        assert!(m.contains(want), "missing {want} in:\n{m}");
    }
    // /c/sub states no C: its runnable has no execution need.
    assert!(
        m.contains("<runnables name=\"/c/sub\" callback=\"true\">\n    </runnables>"),
        "{m}"
    );
    validates(&m);
    validates(&export_amalthea(&levels()));
}
