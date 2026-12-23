//! Phase 250 Wave 5 — declarative E2E-safety listener (cross-process subscriber).
//!
//! A `Node` + `ExecutableNode` that opts a subscription into integrity
//! validation via the declarative `.safety()` API
//! ([`create_subscription_for_callback_name_with_safety`]) and reads the
//! per-message [`IntegrityStatus`] in its callback through
//! [`CallbackCtx::integrity`]. Driven board-less by
//! [`ExecutorNodeRuntime::from_executor`] over a plain zenoh `Executor` (the
//! same shape as the `qos-override-pubsub` fixture), so no board / `nros::main!`
//! scaffold is needed.
//!
//! Paired with `tests/safety_e2e.rs`: the safety talker (publisher, attaches
//! CRC + sequence) runs in a separate process over zenohd; this subscriber
//! receives and logs `[SAFETY] ... crc=ok` — proving the declarative safety
//! path surfaces real wire integrity end-to-end (zenoh-pico does not deliver
//! in-process, so the topology is cross-process).

use log::{error, info};
use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, Executor, ExecutorConfig,
    NodeContext, NodeOptions, NodeResult, node_runtime::ExecutorNodeRuntime,
};
use std_msgs::msg::Int32;

/// Declarative listener: a `.safety()` subscription on `/chatter`, or a plain
/// one when `NROS_COMPANION_PLAIN` names a level ([`PLAIN`]).
struct SafetyListener;

/// GitHub #7556 follow-up -- set from `NROS_COMPANION_PLAIN` (`warn`, `deny`
/// or `allow`): subscribe to `/chatter` with the PLAIN form, and give the
/// companion row that level, so a test pins what a plain subscription on a
/// companion topic gets (NROS-0067).
static PLAIN: std::sync::OnceLock<Option<nros_node::companion::PlainSubscription>> =
    std::sync::OnceLock::new();

fn plain_level() -> Option<nros_node::companion::PlainSubscription> {
    use nros_node::companion::PlainSubscription;
    *PLAIN.get_or_init(|| match std::env::var("NROS_COMPANION_PLAIN").as_deref() {
        Ok("warn") => Some(PlainSubscription::Warn),
        Ok("deny") => Some(PlainSubscription::Deny),
        Ok("allow") => Some(PlainSubscription::Allow),
        _ => None,
    })
}

impl Component for SafetyListener {
    const NAME: &'static str = "listener";

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("listener"))?;
        // The declarative `.safety()` opt-in (Phase 250 Wave 2b): the runtime
        // registers this as an integrity-validating subscription, so the
        // callback's `ctx.integrity()` is populated.
        if plain_level().is_some() {
            if let Err(e) =
                node.create_subscription_for_callback_name::<Int32>("on_chatter", "/chatter")
            {
                error!("plain subscription on /chatter refused: {e:?}");
                return Err(e);
            }
            info!("Plain subscriber created for topic: /chatter");
        } else {
            node.create_subscription_for_callback_name_with_safety::<Int32>(
                "on_chatter",
                "/chatter",
            )?;
        }
        info!("Safety subscriber created for topic: /chatter");
        info!("Waiting for Int32 messages on /chatter...");
        Ok(())
    }
}

impl ExecutableNode for SafetyListener {
    type State = u64;
    // phase-521 W6 — no `tick`, so the entry may park past 10 ms.
    const HAS_TICK: bool = false;

    fn init() -> Self::State {
        0
    }

    fn on_callback(state: &mut Self::State, cb: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if cb.as_str() != "on_chatter" {
            return;
        }
        // GitHub #7383 -- a frame the subscription refused arrives as its own
        // dispatch, with no message, in its place among the messages.
        if let Some(r) = ctx.refusal() {
            info!(
                "[SAFETY] REFUSED topic={} reason={:?} refused={}",
                r.topic(),
                r.reason(),
                r.refused_so_far()
            );
            return;
        }
        let Ok(msg) = ctx.message::<Int32>() else {
            return;
        };
        *state += 1;
        // Read the integrity status alongside the message (Shape A). `INTEGRITY`
        // is printed exactly when `ctx.integrity()` is `Some` — i.e. the declarative
        // `.safety()` opt-in surfaced the status. `NO-INTEGRITY` would mean it was a
        // basic (non-safety) subscription. The `crc=` sub-field is the rmw layer's
        // CRC verdict (ok / FAIL / n-a-when-absent), shared with the imperative path.
        match ctx.integrity() {
            Some(s) => info!(
                "[{}] Received: data={} [SAFETY] INTEGRITY seq_gap={} dup={} crc={}",
                *state,
                msg.data,
                s.gap,
                s.duplicate,
                match s.crc_valid {
                    Some(true) => "ok",
                    Some(false) => "FAIL",
                    None => "n-a",
                },
            ),
            None => info!(
                "[{}] Received: data={} [SAFETY] NO-INTEGRITY",
                *state, msg.data
            ),
        }
    }
}

/// The runtime's own `nros_log` records, forwarded to this binary's `log`
/// output: board-less, nothing else installs a sink, and a test reads what the
/// runtime says (GitHub #7556 follow-up: NROS-0067, the backend's refusals).
struct ForwardSink;

impl nros_log::LogSink for ForwardSink {
    fn log(&self, record: &nros_log::Record<'_>) {
        use nros_log::Severity;
        let level = match record.severity {
            Severity::Trace => log::Level::Trace,
            Severity::Debug => log::Level::Debug,
            Severity::Info => log::Level::Info,
            Severity::Warn => log::Level::Warn,
            _ => log::Level::Error,
        };
        log::log!(target: record.logger_name, level, "{}", record.message);
    }
}

static FORWARD_SINK: ForwardSink = ForwardSink;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    nros_log::add_sink(&FORWARD_SINK);
    nros_rmw_zenoh::register().expect("register zenoh backend");

    // GitHub #7383 -- with `NROS_COMPANION_DATA_ID`, `/chatter` is received
    // as E2E companion frames of that Data ID, as a stock ROS 2 publisher
    // with the companion library sends them.
    if let Some(id) = std::env::var("NROS_COMPANION_DATA_ID")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
    {
        use nros_node::companion::{CompanionTable, CompanionTopic, set_companion_table};
        let mut row = CompanionTopic::new("/chatter", id);
        if let Some(level) = plain_level() {
            row = row.with_plain(level);
        }
        let topics: &'static [CompanionTopic] = Box::leak(Box::new([row]));
        set_companion_table(Box::leak(Box::new(CompanionTable { topics })));
        info!("/chatter is received as E2E companion frames (Data ID {id})");
    }

    let locator = std::env::var("NROS_LOCATOR").unwrap_or_else(|_| "tcp/127.0.0.1:7447".into());
    info!("=== Phase 250 Wave 5 declarative-safety-listener: locator={locator} ===");

    let cfg = ExecutorConfig::new(&locator)
        .node_name("listener")
        .namespace("/");
    let executor = Executor::open_with_rmw("zenoh", &cfg).expect("open zenoh session");

    let mut runtime = ExecutorNodeRuntime::from_executor(executor);
    if let Err(e) = runtime.register_node::<SafetyListener>() {
        // A denied plain subscription ends here; the test reads the log.
        error!("register declarative safety listener: {e:?}");
        std::process::exit(2);
    }

    // Spin until killed by the test harness. `spin()` blocks on the executor's
    // halt flag (never raised here) at a 10 ms tick.
    if let Err(e) = runtime.spin() {
        error!("spin error: {e:?}");
    }
}
