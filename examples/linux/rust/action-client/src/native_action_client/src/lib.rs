//! Native Fibonacci action client — the official ROS 2 demo action client.
//!
//! Sends one goal, reports each feedback sample and the final result.
//! `main.rs`'s `nros::main!()` and the board own `nros::init`, executor open,
//! RMW registration and the spin loop.
//!
//! phase-338 W3 — was an `[package.metadata.nros.application]` example on the
//! imperative Executor API. Now Node-class like every other platform's copy.
//!
//! Output: "Waiting for action server..." (once, until the server is
//! discoverable), "Sending goal", "Goal sent, waiting for result", "Next number
//! in sequence received", "Result received". It says SENT, not "accepted": the
//! declarative `send_goal_for_name` does not wait for the server's answer, so
//! the old "Goal accepted by server" line claimed something this client never
//! saw (issue 1918). The C and C++ clients, whose `send_goal` does wait, still
//! print the accepted line. The imperative
//! version's extra ERROR-path lines ("Failed to create action client", "Goal
//! was never accepted", …) are asserted by no Rust test; the one rejection
//! assertion that exists drives the C++ client, not this one.

#![no_std]

use example_interfaces::action::{Fibonacci, FibonacciFeedback, FibonacciGoal, FibonacciResult};
use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, GoalStatusCode, NodeContext,
    NodeOptions, NodeResult, TickCtx,
};

pub struct FibonacciClient;

impl Component for FibonacciClient {
    const NAME: &'static str = "fibonacci_action_client";

    // issue 0857 — the cell registries this class fills, exactly: (publishers,
    // service servers, service clients, action clients, action servers). Undeclared
    // means `NROS_RUNTIME_MAX_CELL_ENTITIES` per kind, in `.bss`, twice over.
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 0, 0, 1, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("fibonacci_action_client"))?;
        let _client = node.create_action_client_with_callbacks_for_name::<Fibonacci>(
            "/fibonacci",
            "on_result",
            "on_feedback",
        )?;
        Ok(())
    }
}

/// How long a goal sent BLIND (the backend cannot see servers) may go without
/// a result before it is sent again. The demo server finishes order 10 in a
/// few milliseconds, so five seconds is far past any real answer.
const BLIND_RESEND: core::time::Duration = core::time::Duration::from_secs(5);

pub struct State {
    /// When the goal was last sent; `None` until the first send.
    sent_at: Option<core::time::Duration>,
    /// Whether that send was BLIND — the backend could not say whether a
    /// server exists (`action_server_is_ready` → `Err`, XRCE: the Agent owns
    /// the DDS graph, issue 1686). Only a blind send is ever repeated.
    blind: bool,
    /// Set once a result has arrived.
    done: bool,
    /// Issue 1918 — set once "waiting for the action server" has been logged.
    waiting_logged: bool,
}

impl ExecutableNode for FibonacciClient {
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
        match callback.as_str() {
            "on_feedback" => {
                if let Ok(f) = ctx.message::<FibonacciFeedback>() {
                    log::info!("Next number in sequence received: {:?}", f.sequence);
                }
            }
            "on_result" => {
                // A goal that did not succeed still comes with a result, but
                // not one worth printing as the answer: say how it ended.
                match ctx.goal_status() {
                    Some(GoalStatusCode::Succeeded) | None => {
                        if let Ok(r) = ctx.message::<FibonacciResult>() {
                            state.done = true;
                            log::info!("Result received: {:?}", r.sequence);
                        }
                    }
                    Some(GoalStatusCode::Unknown) => {
                        state.done = true;
                        log::info!("Goal rejected");
                    }
                    Some(status) => {
                        state.done = true;
                        log::info!("Goal ended without a result: {:?}", status);
                    }
                }
            }
            _ => {}
        }
    }

    fn tick(state: &mut Self::State, ctx: &mut TickCtx<'_>) {
        if state.done {
            return;
        }
        let now = nros::time::now();
        if let Some(at) = state.sent_at {
            // A send the backend could CONFIRM a server for is never repeated.
            // A blind one is: XRCE's Agent matches the client's request writer
            // with the server's reader asynchronously, a goal written before
            // that match is dropped, and with no answer coming back this client
            // would wait forever (the `rust_xrce_action` cell failed ~1 run in
            // 3 exactly so: "Goal sent", then nothing). A goal that did arrive
            // gets its result long before `BLIND_RESEND`, so a repeat is only
            // ever a goal that was lost.
            if !state.blind || now.saturating_sub(at) < BLIND_RESEND {
                return;
            }
            log::info!("No result yet; sending the goal again");
        }
        // Issue 1918 — wait for the server before sending. A goal sent before
        // the server has declared its send_goal service is answered by nobody.
        // `Err` means the backend cannot say (no discovery channel): send
        // blind, and repeat on silence (above).
        let blind = match ctx.action_server_is_ready_for_name("/fibonacci") {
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
        let goal = FibonacciGoal { order: 10 };
        log::info!("Sending goal");
        // 32 B is more than enough for one `i32` + CDR header.
        if ctx
            .send_goal_for_name::<FibonacciGoal, 32>("/fibonacci", &goal)
            .is_ok()
        {
            state.sent_at = Some(now);
            state.blind = blind;
            // Issue 1918 — SENT, not accepted: `send_goal_for_name` does not
            // wait for the server's answer, so this cannot claim one.
            log::info!("Goal sent, waiting for result");
        }
        // On send failure `sent_at` is unchanged — the next tick retries.
    }
}

nros::node!(FibonacciClient);
