//! A client that keeps its period while its requests are outstanding.
//!
//! It runs three steps, each once, and logs a line for each:
//!
//! 1. `/add_two_ints`, served on this component's own level: the reply arrives
//!    in the `on_sum` callback.
//! 2. `/absent`, which nobody serves: the callback runs at the timeout the
//!    contract declares for that client, and the line says how often the 10 ms
//!    timer fired meanwhile.
//! 3. `/mute`, which is served and never answers, with a blocking `call`: it
//!    returns after that client's declared timeout, not the 2 s default.
//! 4. `/add_two_ints` again and then `/absent` again, each sent from the
//!    `beat` timer's callback rather than from `tick` (GitHub #7437): the reply,
//!    and then the timeout, arrive in `on_reply` as they did for steps 1 and 2.

#![no_std]

use core::time::Duration;

use example_interfaces::srv::{AddTwoInts, AddTwoIntsRequest, AddTwoIntsResponse};
use nros::{
    Callback, CallbackCtx, Component, DeclarativeNode, ExecutableNode, NodeContext, NodeOptions,
    NodeResult, TickCtx, TimerDuration,
};

pub struct AsyncClient;

impl Component for AsyncClient {
    const NAME: &'static str = "async_client";
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 0, 3, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("async_client"))?;
        for name in ["/add_two_ints", "/absent"] {
            node.create_service_client_with_callback_for_name::<AddTwoInts>(name, "on_reply")?;
        }
        node.create_service_client_for_name::<AddTwoInts>("/mute")?;
        node.create_timer_for_callback_name("beat", TimerDuration::from_millis(10))?;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Sum,
    Absent,
    Blocking,
    CallbackSum,
    CallbackAbsent,
    Done,
}

pub struct State {
    step: Step,
    /// The request this step sent is outstanding since then.
    sent: Option<Duration>,
    /// `beat` callbacks since it was sent.
    beats: u32,
}

impl ExecutableNode for AsyncClient {
    type State = State;

    fn init() -> Self::State {
        State {
            step: Step::Sum,
            sent: None,
            beats: 0,
        }
    }

    fn on_callback(state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        match callback.as_str() {
            "beat" => {
                state.beats += 1;
                // Step 4: send from this callback, not from `tick`.
                let service = match state.step {
                    Step::CallbackSum => "/add_two_ints",
                    Step::CallbackAbsent => "/absent",
                    _ => return,
                };
                if state.sent.is_some() {
                    return;
                }
                let request = AddTwoIntsRequest { a: 2, b: 3 };
                match ctx.send_request_for_name::<AddTwoIntsRequest, 64>(service, &request) {
                    Ok(()) => {
                        state.beats = 0;
                        state.sent = Some(nros::time::now());
                    }
                    Err(e) => {
                        log::error!("async_client: callback send to {service} failed: {e:?}");
                        state.step = Step::Done;
                    }
                }
            }
            "on_reply" => {
                let Some(sent) = state.sent.take() else {
                    log::error!("async_client: a reply callback with nothing outstanding");
                    return;
                };
                let ms = nros::time::now().saturating_sub(sent).as_millis();
                let beats = state.beats;
                match state.step {
                    Step::Sum if !ctx.reply_timed_out() => {
                        match ctx.message::<AddTwoIntsResponse>() {
                            Ok(r) => log::info!("async reply: sum={}", r.sum),
                            Err(e) => log::error!("async reply: undecodable: {e:?}"),
                        }
                        state.step = Step::Absent;
                    }
                    Step::Absent if ctx.reply_timed_out() => {
                        log::info!("async timeout: ms={ms} beats={beats}");
                        state.step = Step::Blocking;
                    }
                    Step::CallbackSum if !ctx.reply_timed_out() && !ctx.send_failed() => {
                        match ctx.message::<AddTwoIntsResponse>() {
                            Ok(r) => log::info!("callback reply: sum={}", r.sum),
                            Err(e) => log::error!("callback reply: undecodable: {e:?}"),
                        }
                        state.step = Step::CallbackAbsent;
                    }
                    Step::CallbackAbsent if ctx.reply_timed_out() => {
                        log::info!("callback timeout: ms={ms} beats={beats}");
                        state.step = Step::Done;
                    }
                    _ => {
                        log::error!(
                            "async_client: wrong outcome, timed_out={} send_failed={}",
                            ctx.reply_timed_out(),
                            ctx.send_failed()
                        );
                        state.step = Step::Done;
                    }
                }
            }
            _ => {}
        }
    }

    fn tick(state: &mut Self::State, ctx: &mut TickCtx<'_>) {
        if state.sent.is_some() {
            return;
        }
        let request = AddTwoIntsRequest { a: 2, b: 3 };
        let service = match state.step {
            // Wait for the two servers of this image to be discovered.
            Step::Sum => {
                if ctx.service_is_ready_for_name("/add_two_ints") != Ok(true)
                    || ctx.service_is_ready_for_name("/mute") != Ok(true)
                {
                    return;
                }
                "/add_two_ints"
            }
            Step::Absent => "/absent",
            Step::Blocking => {
                let start = nros::time::now();
                let answer = ctx.call_for_name::<AddTwoIntsRequest, AddTwoIntsResponse, 64, 64>(
                    "/mute", &request,
                );
                let ms = nros::time::now().saturating_sub(start).as_millis();
                log::info!("blocking call: ms={ms} answered={}", answer.is_ok());
                state.step = Step::CallbackSum;
                return;
            }
            // Step 4 sends from the `beat` callback.
            Step::CallbackSum | Step::CallbackAbsent | Step::Done => return,
        };
        match ctx.send_request_for_name::<AddTwoIntsRequest, 64>(service, &request) {
            Ok(()) => {
                state.beats = 0;
                state.sent = Some(nros::time::now());
            }
            Err(e) => {
                log::error!("async_client: send to {service} failed: {e:?}");
                state.step = Step::Done;
            }
        }
    }
}

nros::node!(AsyncClient);
