//! GitHub #6840 — a `test_msgs/action/NestedMessage` client for `/nested`.
//!
//! Waits for the server, sends ONE goal (the type's default), and on the result
//! callback prints the members a misaligned decode would get wrong:
//!
//! ```text
//! NESTED_RESULT float64=1.5 int64=-42 uint64=7 bool=true int8=-3 float32=2.5 sec=17
//! ```
//!
//! (those are the values the test's stock server returns). The line prefix is
//! `nros_tests::output::NESTED_RESULT_PREFIX`; keep the two in step. It keeps
//! running after the result, so the test decides when the run is over.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TickCtx,
};
use test_msgs::action::{NestedMessage, NestedMessageGoal, NestedMessageResult};

/// The action name the test serves.
const ACTION: &str = "/nested";

/// How long a goal sent BLIND (the backend cannot see servers) may go without
/// a result before it is sent again — the same rule as the Fibonacci client.
const BLIND_RESEND: core::time::Duration = core::time::Duration::from_secs(5);

pub struct NestedClient;

impl Component for NestedClient {
    const NAME: &'static str = "nested_action_client";

    // (publishers, service servers, service clients, action clients, action
    // servers) — issue 0857.
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 0, 0, 1, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("nested_action_client"))?;
        let _client = node.create_action_client_with_callbacks_for_name::<NestedMessage>(
            ACTION,
            "on_result",
            "on_feedback",
        )?;
        Ok(())
    }
}

pub struct State {
    /// When the goal was last sent; `None` until the first send.
    sent_at: Option<core::time::Duration>,
    /// Whether that send was BLIND (no server discovery on this backend).
    blind: bool,
    /// Set once a result has arrived.
    done: bool,
    /// Set once "waiting for the action server" has been logged.
    waiting_logged: bool,
}

impl ExecutableNode for NestedClient {
    type State = State;

    fn init() -> Self::State {
        State {
            sent_at: None,
            blind: false,
            done: false,
            waiting_logged: false,
        }
    }

    fn on_callback(state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if callback.as_str() != "on_result" {
            return;
        }
        match ctx.message::<NestedMessageResult>() {
            Ok(r) => {
                state.done = true;
                let b = &r.nested_field;
                log::info!(
                    "NESTED_RESULT float64={} int64={} uint64={} bool={} int8={} float32={} sec={}",
                    b.float64_value,
                    b.int64_value,
                    b.uint64_value,
                    b.bool_value,
                    b.int8_value,
                    b.float32_value,
                    r.nested_different_pkg.sec,
                );
            }
            // A reply that does not decode is itself the defect's other face;
            // say so rather than staying silent.
            Err(_) => log::error!("NESTED_RESULT undecodable"),
        }
    }

    fn tick(state: &mut Self::State, ctx: &mut TickCtx<'_>) {
        if state.done {
            return;
        }
        let now = nros::time::now();
        if let Some(at) = state.sent_at {
            if !state.blind || now.saturating_sub(at) < BLIND_RESEND {
                return;
            }
            log::info!("No result yet; sending the goal again");
        }
        let blind = match ctx.action_server_is_ready_for_name(ACTION) {
            Ok(false) => {
                if !state.waiting_logged {
                    log::info!("Waiting for action server...");
                    state.waiting_logged = true;
                }
                return;
            }
            Ok(true) => false,
            Err(_) => true,
        };
        log::info!("Sending goal");
        // The default goal is ~80 bytes of CDR; 256 B is ample.
        if ctx
            .send_goal_for_name::<NestedMessageGoal, 256>(ACTION, &NestedMessageGoal::default())
            .is_ok()
        {
            state.sent_at = Some(now);
            state.blind = blind;
            log::info!("Goal sent, waiting for result");
        }
    }
}

nros::node!(NestedClient);
