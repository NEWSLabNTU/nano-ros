//! A SystemModel's weakly-hard callbacks, lowered to the miss-window table a
//! generated entry installs ([`render_miss_window_rs`]).
//!
//! A callback whose deadline tolerates misses (a path's
//! `miss: { max: m, in: K, max_consecutive: c }`, read by
//! [`crate::callback_record::s1`] as the record's `miss`) is admitted as
//! `MeetsWeaklyHard` by the analysis. Its row lets the executor count the
//! misses while the image runs (`nros_node::executor::monitor::MissWindowSpec`):
//! the same callback, the same deadline, the same `m`, `K` and `c`.
//!
//! The executor finds the callback by what registers it: a subscription by its
//! topic, a timer by its period in whole microseconds. A weakly-hard callback
//! the executor cannot watch is NOT refused (the analysis admitted it, and the
//! image is the same with or without the monitor): it is returned in
//! [`MissWindowRows::unwatched`] with the reason, for the caller to say.
// GitHub #7749.

use ros_launch_manifest_model::SystemModel;

use crate::{
    callback_record::{CallbackKind, s1, timer_period_exact_us, us_up},
    contract_monitors::RenderPaths,
};

/// The longest window the executor keeps, in jobs
/// (`nros_node::executor::monitor::MAX_MISS_WINDOW`).
pub const MAX_MISS_WINDOW: u32 = 64;

/// How the executor finds a weakly-hard callback among its registrations.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum MissTriggerRow {
    /// A subscription on this topic, as the wiring names it.
    Topic(String),
    /// A timer with this period, whole microseconds.
    TimerPeriodUs(u64),
}

/// One weakly-hard callback's miss window.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MissWindowRow {
    /// The callback's ref (`<node FQN>/<path>` for a timer, the endpoint ref
    /// for a subscription), which the reports name.
    pub callback: String,
    /// Its node's FQN.
    pub node_fqn: String,
    pub trigger: MissTriggerRow,
    /// The deadline the analysis judged, µs, rounded UP: a job the executor
    /// counts as missed has missed the stated deadline.
    pub deadline_us: u32,
    /// `(m, K)`.
    pub in_window: Option<(u32, u32)>,
    /// `c`.
    pub consecutive: Option<u32>,
}

/// The rows, and the weakly-hard callbacks no row watches.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct MissWindowRows {
    pub rows: Vec<MissWindowRow>,
    /// `(callback, why the executor cannot watch it)`.
    pub unwatched: Vec<(String, String)>,
}

/// The miss windows of the weakly-hard callbacks on the nodes `keep` admits
/// (by FQN), in callback order.
#[must_use]
pub fn miss_window_rows(model: &SystemModel, keep: impl Fn(&str) -> bool) -> MissWindowRows {
    let m1 = s1(model, None);
    let mut out = MissWindowRows::default();
    for r in &m1.callbacks {
        let Some(miss) = r.miss else { continue };
        if !keep(&r.node) {
            continue;
        }
        let mut unwatched = |why: String| out.unwatched.push((r.callback.clone(), why));
        // The one carried path that states the deadline the tolerance belongs
        // to (`s1` takes a tolerance from exactly one).
        let stated = m1
            .carries
            .iter()
            .filter(|(cb, _)| *cb == r.callback)
            .filter_map(|(_, p)| model.contracts.node_paths.get(p))
            .filter_map(|p| p.max_latency_ms)
            .reduce(f64::min);
        let Some(deadline_us) = stated.map(us_up).and_then(|d| u32::try_from(d).ok()) else {
            unwatched("its deadline does not fit the executor's 32-bit microseconds".into());
            continue;
        };
        if deadline_us == 0 {
            unwatched("its deadline is zero".into());
            continue;
        }
        if let Some((_, k)) = miss.in_window
            && !(1..=MAX_MISS_WINDOW).contains(&k)
        {
            unwatched(format!(
                "its window of {k} jobs is outside the executor's 1 to {MAX_MISS_WINDOW}"
            ));
            continue;
        }
        let trigger = match r.kind {
            CallbackKind::Timer => match timer_period_exact_us(model, &r.callback) {
                Some(Ok(us)) => MissTriggerRow::TimerPeriodUs(us),
                Some(Err(_)) | None => {
                    unwatched(
                        "its timer period is not a whole number of microseconds, which is \
                         how the executor finds a timer"
                            .into(),
                    );
                    continue;
                }
            },
            CallbackKind::Subscription => {
                let topic = model
                    .structure
                    .topics
                    .iter()
                    .find(|(_, w)| w.subscribers.contains(&r.callback))
                    .map(|(t, _)| t.clone());
                let Some(topic) = topic else {
                    unwatched("its endpoint is wired to no topic".into());
                    continue;
                };
                MissTriggerRow::Topic(topic)
            }
            k => {
                unwatched(format!(
                    "the executor watches the misses of timers and subscriptions, not of a {}",
                    k.as_str()
                ));
                continue;
            }
        };
        out.rows.push(MissWindowRow {
            callback: r.callback.clone(),
            node_fqn: r.node.clone(),
            trigger,
            deadline_us,
            in_window: miss.in_window,
            consecutive: miss.consecutive,
        });
    }
    out
}

/// Render `rows` for a generated Rust entry: one `static` cell per row and
/// `NROS_MISS_WINDOWS`, the table `Executor::set_miss_window_table` installs.
/// No rows render nothing.
#[must_use]
pub fn render_miss_window_rs(rows: &[MissWindowRow], paths: RenderPaths) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let m = paths.monitor;
    let mut out = String::from("// GENERATED: the miss windows of the weakly-hard callbacks.\n");
    for i in 0..rows.len() {
        out.push_str(&format!(
            "static NROS_MISS_CELL_{i}: {m}::MissWindowCell = {m}::MissWindowCell::new();\n"
        ));
    }
    out.push_str(&format!(
        "pub static NROS_MISS_WINDOWS: [{m}::MissWindowSpec; {}] = [\n",
        rows.len()
    ));
    for (i, r) in rows.iter().enumerate() {
        let trigger = match &r.trigger {
            MissTriggerRow::Topic(t) => format!("{m}::MissTrigger::Topic({t:?})"),
            MissTriggerRow::TimerPeriodUs(us) => format!("{m}::MissTrigger::TimerPeriodUs({us})"),
        };
        let opt = |v: Option<String>| v.map_or("None".to_string(), |s| format!("Some({s})"));
        out.push_str(&format!(
            "    {m}::MissWindowSpec {{ callback: {:?}, trigger: {trigger}, deadline_us: {}, \
             in_window: {}, consecutive: {}, cell: &NROS_MISS_CELL_{i} }},\n",
            r.callback,
            r.deadline_us,
            opt(r.in_window.map(|(n, k)| format!("({n}, {k})"))),
            opt(r.consecutive.map(|c| c.to_string())),
        ));
    }
    out.push_str("];\n");
    // The executor's bound, checked where both are known: a drift between it
    // and [`MAX_MISS_WINDOW`] fails the image's build, not its boot.
    for r in rows {
        if let Some((_, k)) = r.in_window {
            out.push_str(&format!(
                "const _: () = assert!({k} <= {m}::MAX_MISS_WINDOW);\n"
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 20 Hz timer path and a subscription path on `/wh`, both weakly hard,
    /// plus a hard timer path.
    fn model(miss: &str) -> SystemModel {
        let yaml = format!(
            r#"
meta:
  version: 1
structure:
  nodes:
    /wh:
      scope: /
    /other:
      scope: /
  topics:
    /scan:
      type: std_msgs/Int32
      pub: [/other/scan]
      sub: [/wh/scan]
contracts:
  node_paths:
    /wh/on_step:
      output: []
      trigger: {{ kind: timer, value: {{ rate_hz: 20.0 }} }}
      max_latency_ms: 9.5004
      miss: {miss}
    /wh/on_scan:
      output: []
      trigger: {{ kind: input, value: [scan] }}
      input: [/wh/scan]
      max_latency_ms: 4.0
      miss: {miss}
    /other/tick:
      output: [/other/scan]
      trigger: {{ kind: timer, value: {{ rate_hz: 10.0 }} }}
      max_latency_ms: 4.0
"#
        );
        SystemModel::from_yaml_str(&yaml).expect("fixture model")
    }

    #[test]
    fn a_weakly_hard_timer_and_subscription_each_get_a_row() {
        let got = miss_window_rows(
            &model("{ tolerate_n: 1, tolerate_w: 4, consecutive: 2 }"),
            |_| true,
        );
        assert_eq!(got.unwatched, []);
        assert_eq!(
            got.rows,
            [
                MissWindowRow {
                    callback: "/wh/on_step".into(),
                    node_fqn: "/wh".into(),
                    trigger: MissTriggerRow::TimerPeriodUs(50_000),
                    // 9.5004 ms rounds UP: a counted miss is a real one.
                    deadline_us: 9_501,
                    in_window: Some((1, 4)),
                    consecutive: Some(2),
                },
                MissWindowRow {
                    callback: "/wh/scan".into(),
                    node_fqn: "/wh".into(),
                    trigger: MissTriggerRow::Topic("/scan".into()),
                    deadline_us: 4_000,
                    in_window: Some((1, 4)),
                    consecutive: Some(2),
                },
            ]
        );
    }

    #[test]
    fn a_node_this_image_does_not_build_gets_no_row() {
        let got = miss_window_rows(&model("{ tolerate_n: 1, tolerate_w: 4 }"), |n| n != "/wh");
        assert_eq!(got, MissWindowRows::default());
    }

    #[test]
    fn a_window_past_the_executors_is_said_not_refused() {
        let got = miss_window_rows(&model("{ tolerate_n: 1, tolerate_w: 65 }"), |_| true);
        assert!(got.rows.is_empty(), "{:?}", got.rows);
        assert_eq!(got.unwatched.len(), 2);
        assert!(
            got.unwatched[0].1.contains("65 jobs"),
            "{:?}",
            got.unwatched
        );
    }

    #[test]
    fn the_rendered_table_names_each_row_and_its_cell() {
        let rows = miss_window_rows(&model("{ tolerate_n: 1, tolerate_w: 4 }"), |_| true).rows;
        let text = render_miss_window_rs(&rows, RenderPaths::NROS);
        assert!(text.contains(
            "::nros::monitor::MissWindowSpec { callback: \"/wh/on_step\", trigger: \
             ::nros::monitor::MissTrigger::TimerPeriodUs(50000), deadline_us: 9501, in_window: \
             Some((1, 4)), consecutive: None, cell: &NROS_MISS_CELL_0 }"
        ));
        assert!(
            text.contains("pub static NROS_MISS_WINDOWS: [::nros::monitor::MissWindowSpec; 2]")
        );
        assert!(text.contains("const _: () = assert!(4 <= ::nros::monitor::MAX_MISS_WINDOW);"));
        assert_eq!(render_miss_window_rs(&[], RenderPaths::NROS), "");
    }
}
