// RFC-0150 §6.3 and §6.5, phase-601 W13; S3.R8 (#6154) composes the curves.
// Reviewed by the RFC owner on 2026-12-10, with §6.5 as the user ruled it.

//! One delay and loss rule per transport component kind, and a hop's bound:
//! the sum of its stages, or their curves composed (S3.R8), whichever is
//! less.
//!
//! A hop is the ordered stages a message meets from the publishing call to
//! the subscriber's queue: the sender's `tx` components, the link, the
//! receiver's `rx` components. The caller resolves every parameter first:
//! knob values from the build, board facts, the link profile, and the
//! response times the schedulability analysis computes. This module only
//! applies the rules, so it holds no I/O and reads no profile.
//!
//! Each stage gives a delay interval `[δmin, δmax]` (or unbounded, with the
//! reason), a loss, and, where its kind has one, a rate-latency service curve
//! `β(t) = R·max(0, t − L)` (Le Boudec and Thiran 2001) that a hop-level
//! composition can concatenate. A claim a stage cannot back is unbounded,
//! never zero.
//!
//! Each stage sees the arrival the stages before it produce, not the hop's
//! input: its jitter is the input's plus every earlier stage's δmax − δmin,
//! and once an earlier stage is unbounded, so is every later window that
//! counts arrivals.
//!
//! A hop served by a retransmit stage puts each message on the link up to
//! 1 + r times, r = min(n, the round limit): its own delay counts the resends
//! in the retransmit stage, and the link's load counts every copy. The other
//! flows on a link are the caller's, resends included.
//!
//! | kind | δmin | δmax | curve |
//! |---|---|---|---|
//! | queue | 0 | 0: its wait is the next server's busy period | (∞, 0) |
//! | server, task | Rmin | R | (∞, R) |
//! | server, executor-polled | Rmin(io) | P + R(io) | (∞, P + R(io)) |
//! | fragment | 0 | 0: it sets the frame count k | (∞, 0) |
//! | link, point-to-point | least wire bytes / B | FIFO busy period over every flow on the link | sole flow only |
//! | link, CAN bus | 0 | the level-`id` busy period over every flow on the bus, all images | none |
//! | retransmit | 0 | Σ of the lost rounds' times (the final attempt is the link stage) | (∞, δmax) |
//! | relay | 0 | stated turnaround under load | (∞, turnaround) |
//! | black box | stated min | stated max | (∞, max) |
//!
//! Loss is zero except: best effort over a link that states
//! `max_consecutive_loss` n > 0 (lossy, n frames, so at most n messages), or
//! that states none (unbounded); best effort over a single-shot CAN bus, which
//! loses what its stated errors can destroy; a retransmit whose round limit
//! is below n;
//! and a queue that overflows (overwrite-oldest or refuse-write). A blocking
//! queue never loses, and instead reports the publisher's blocking.

/// The time a byte count takes at `byte_rate` bytes a second, in µs,
/// rounded up so a bound is never shortened by rounding.
fn wire_us(bytes: u64, byte_rate: u64) -> u64 {
    (bytes as u128 * 1_000_000).div_ceil(byte_rate as u128) as u64
}

/// A periodic or sporadic flow's arrival: at most `⌈(Δ + J) / T⌉` messages in
/// any window of length Δ (S3's η).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arrival {
    pub period_us: u64,
    pub jitter_us: u64,
}

impl Arrival {
    pub fn eta(&self, window_us: u64) -> u64 {
        (window_us + self.jitter_us).div_ceil(self.period_us.max(1))
    }
}

/// Wire bytes per frame: `w · payload + c` (the link profile's `overhead`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Framing {
    pub w: u64,
    pub c: u64,
}

impl Framing {
    pub fn wire(&self, payload: u64) -> u64 {
        self.w * payload + self.c
    }
}

/// The payload of each frame a message of `bytes` is cut into: `payload`
/// bytes each but the last, or one frame when nothing fragments.
pub fn frames(bytes: u64, payload: Option<u64>) -> Vec<u64> {
    match payload {
        Some(p) if p > 0 && bytes > p => {
            let mut v = vec![p; (bytes / p) as usize];
            if !bytes.is_multiple_of(p) {
                v.push(bytes % p);
            }
            v
        }
        _ => vec![bytes],
    }
}

/// A message stream on a link: its size and arrival.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flow {
    pub bytes: u64,
    pub arrival: Arrival,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnFull {
    OverwriteOldest,
    RefuseWrite,
    Block,
}

/// The time a lost round costs before the next attempt starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoundTime {
    /// The same every round: for XRCE, the heartbeat period plus the
    /// heartbeat frame forward, the receiver's processing, the ACKNACK frame
    /// back, and the resend.
    Constant(u64),
    /// Round i's time, growing (TCP's retransmission timeout backoff).
    Backoff(Vec<u64>),
}

/// One stage, every parameter resolved. `None` is a fact nobody stated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    Queue {
        on_full: OnFull,
        depth: u64,
    },
    ServerTask {
        r_us: Option<u64>,
        rmin_us: u64,
    },
    /// Work the publishing callback does itself, inside its publish call:
    /// done by the time the callback completes, `r_us` its response time.
    // GitHub #6688.
    ServerPublisher {
        r_us: u64,
    },
    ServerPolled {
        /// The executor's spin period P.
        period_us: Option<u64>,
        /// The io pseudo-callback's S7 response time, from its periodic release.
        r_io_us: Option<u64>,
        rmin_io_us: u64,
        /// The most messages one poll drains, n.
        drain_per_poll: Option<u64>,
    },
    Fragment {
        /// Message bytes a frame carries (`fragment.payload`).
        payload: u64,
    },
    Link {
        /// Payload-free byte rate B: bandwidth over the bits a byte costs.
        byte_rate: Option<u64>,
        /// The most wire bytes a frame of a given payload can take.
        worst: Option<Framing>,
        /// The LEAST wire bytes a frame of a given payload can take: it feeds
        /// δmin, which must be a lower bound, because S3.R3 turns
        /// δmax − δmin into jitter. Unstated: δmin is 0.
        min: Option<Framing>,
        /// The most consecutive frames the link loses; `None`: unstated.
        max_consecutive_loss: Option<u64>,
        /// Every OTHER flow on the link: the session's other topics and its
        /// control frames. Empty: this hop is the link's sole flow. Their
        /// resends are the caller's to include in each flow's size or rate;
        /// this hop's own are charged here.
        others: Vec<Flow>,
    },
    /// A shared CAN bus (§6.5): one resource across images, analysed by
    /// identifier priority in [`crate::can_bus`]. This hop's own flow is
    /// derived here from the message, so it cannot disagree with the hop.
    CanBus {
        bus: crate::can_bus::BusTable,
        /// The node that transmits this hop's frames, and its identifier.
        node: String,
        id: u32,
        /// How the transport cuts each batch into datagrams.
        seg: crate::can_bus::Segmentation,
        /// The most bytes the transport writes for a batch of a given
        /// payload, its headers included; one batch per fragment.
        worst: Option<Framing>,
        /// Every OTHER flow the system declares on this bus, from every
        /// image; the table's background traffic is added to them. Their
        /// resends are the caller's to include; this hop's are charged here.
        others: Vec<crate::can_bus::BusFlow>,
    },
    Retransmit {
        round: RoundTime,
        /// The most rounds before the protocol gives up; `None`: no limit.
        limit: Option<u64>,
    },
    Relay {
        /// Its turnaround under its stated load; `None`: unbounded (§6.5).
        turnaround_us: Option<u64>,
    },
    BlackBox {
        min_us: u64,
        max_us: Option<u64>,
    },
}

impl Stage {
    pub fn kind(&self) -> &'static str {
        match self {
            Stage::Queue { .. } => "queue",
            Stage::ServerTask { .. } => "server (task)",
            Stage::ServerPublisher { .. } => "server (publisher)",
            Stage::ServerPolled { .. } => "server (executor-polled)",
            Stage::Fragment { .. } => "fragment",
            Stage::Link { .. } => "link",
            Stage::CanBus { .. } => "link (CAN bus)",
            Stage::Retransmit { .. } => "retransmit",
            Stage::Relay { .. } => "relay",
            Stage::BlackBox { .. } => "black box",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bound {
    Us(u64),
    Unbounded(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loss {
    None,
    /// At most `messages` lost in a row (`m` of §6.5's (m, K)), and why.
    Lossy {
        messages: u64,
        why: String,
    },
    Unbounded(String),
}

/// A rate-latency service curve: `rate` payload bytes a second after
/// `latency_us`. `rate = None` is unlimited (a pure delay).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ServiceCurve {
    pub rate: Option<f64>,
    pub latency_us: u64,
}

/// A token-bucket arrival curve `α(t) = σ + ρ·t`: at most `sigma` payload
/// bytes at once and `rho` payload bytes a second after.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TokenBucket {
    pub sigma: u64,
    pub rho: f64,
}

impl TokenBucket {
    /// A publisher of messages of at most `bytes`, period T and jitter J:
    /// σ = b·(1 + ⌈J/T⌉), ρ = b/T (S3.R8).
    pub fn of(bytes: u64, arrival: Arrival) -> Self {
        let t = arrival.period_us.max(1);
        TokenBucket {
            sigma: bytes * (1 + arrival.jitter_us.div_ceil(t)),
            rho: bytes as f64 * 1_000_000.0 / t as f64,
        }
    }
}

/// Stages in sequence: one rate-latency curve, rate min R_i and latency
/// Σ L_i (Le Boudec and Thiran 2001). No stage at all is a pure delay of 0.
pub fn concatenate(curves: &[ServiceCurve]) -> ServiceCurve {
    ServiceCurve {
        rate: curves
            .iter()
            .filter_map(|c| c.rate)
            .min_by(|a, b| a.total_cmp(b)),
        latency_us: curves.iter().map(|c| c.latency_us).sum(),
    }
}

/// The delay bound of `arrival` through `curve`: L + σ/R, rounded up;
/// `None` when ρ exceeds R (the backlog grows without bound). An unlimited
/// rate is the latency alone.
pub fn delay_bound(arrival: TokenBucket, curve: ServiceCurve) -> Option<u64> {
    match curve.rate {
        None => Some(curve.latency_us),
        // A NaN rate is no rate: `r > 0.0` is false for it.
        Some(r) if r.is_nan() || r <= 0.0 || arrival.rho > r => None,
        Some(r) => Some(
            curve
                .latency_us
                .saturating_add(crate::callback_record::ceil_up(
                    arrival.sigma as f64 * 1_000_000.0 / r,
                )),
        ),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StageBound {
    pub kind: &'static str,
    pub dmin_us: u64,
    pub dmax: Bound,
    pub loss: Loss,
    pub curve: Option<ServiceCurve>,
    /// Preconditions the bound rests on, and any that fail (a finding).
    pub findings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HopBound {
    pub stages: Vec<StageBound>,
    pub dmin_us: u64,
    /// The hop's δmax: the less of `dmax_sum` and `composed_us`, or the first
    /// unbounded stage's reason.
    pub dmax: Bound,
    /// Σ δmax over the stages (S3), or the first stage's reason.
    pub dmax_sum: Bound,
    /// S3.R8: the stages' curves concatenated, the input burst paid once;
    /// `None` when a stage states no curve or the input outruns the hop's
    /// rate. Each stage's δmax comes from its own rule, which for a link is
    /// its exact busy period, so this can exceed `dmax_sum`; both are
    /// sound, and the hop takes the less.
    pub composed_us: Option<u64>,
    /// Lossless only if every stage is.
    pub loss: Vec<Loss>,
}

/// The message this hop carries, and how it arrives (S3.R1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HopInput {
    pub bytes: u64,
    pub arrival: Arrival,
    /// True when the endpoint is reliable (a retransmit stage serves it).
    pub reliable: bool,
}

/// The FIFO busy period of every flow on a link, in µs: the least t with
/// `Σ_f η_f(t)·W_f / B ≤ t`. Every message queued in it is sent within it.
/// Assumes the link is work-conserving and serves its frames in FIFO order
/// across flows (one transmit queue, as one XRCE session or one zenoh
/// transport has); a link that orders by priority needs its own analysis.
fn busy_period_us(flows: &[(u64, Arrival)], byte_rate: u64) -> Option<u64> {
    const HORIZON_US: u64 = 3_600_000_000;
    let mut t: u64 = flows.iter().map(|(w, _)| wire_us(*w, byte_rate)).sum();
    for _ in 0..10_000 {
        let need = wire_us(
            flows.iter().map(|(w, a)| a.eta(t).max(1) * w).sum(),
            byte_rate,
        );
        if need <= t {
            return Some(t);
        }
        if need > HORIZON_US {
            return None;
        }
        t = need;
    }
    None
}

const UPSTREAM: &str = "an earlier stage on the hop is unbounded, so this stage's arrivals are";

/// The bound of a hop: each stage's rule, summed in order (S3).
pub fn hop_bound(input: &HopInput, stages: &[Stage]) -> HopBound {
    // k: the frames this message is cut into, from the fragment stage.
    let payload = stages.iter().find_map(|s| match s {
        Stage::Fragment { payload } => Some(*payload),
        _ => None,
    });
    let fr = frames(input.bytes, payload);
    let k = fr.len() as u64;
    let has_retransmit = stages.iter().any(|s| matches!(s, Stage::Retransmit { .. }));
    let pass = |link_loss: Option<Option<u64>>| {
        stage_pass(input, stages, &fr, k, payload, link_loss, has_retransmit)
    };
    // n: the link's loss, which a retransmit stage reads: stated for a
    // point-to-point link, derived from the error model for a CAN bus.
    let stated = stages.iter().find_map(|s| match s {
        Stage::Link {
            max_consecutive_loss,
            ..
        } => Some(*max_consecutive_loss),
        _ => None,
    });
    let can_at = stages
        .iter()
        .position(|s| matches!(s, Stage::CanBus { .. }));
    let (out, _) = match can_at {
        None => pass(stated),
        Some(i) => {
            // The bus's loss at the arrival it sees.
            // The bus's loss at the arrival it sees.
            let lost_at = |arrivals: &[Option<Arrival>]| {
                can_hop(arrivals[i], resend_lag(stages), &fr, &stages[i])
                    .ok()
                    .and_then(|c| c.lost_in_a_row)
            };
            let single_shot = matches!(&stages[i], Stage::CanBus { bus, .. } if bus.single_shot);
            if has_retransmit && single_shot {
                // A retransmit stage over a single-shot bus reads the bus's
                // loss n, and ahead of the bus its rounds spread the arrivals
                // the bus sees, which can raise n. (Its resends load the bus
                // by the errors that cause them, whatever n is.) A sound n is
                // the GREATEST one
                // consistent with itself (n ≤ f(n)), not the least, so scan
                // every candidate; one still consistent at the cap is
                // unbounded.
                const CAP: u64 = 1_000;
                let mut n_max = Some(0);
                for n in 1..=CAP {
                    let (_, arrivals) = pass(Some(Some(n)));
                    if lost_at(&arrivals).is_none_or(|f| n <= f) {
                        n_max = (n < CAP).then_some(n);
                    }
                }
                pass(Some(n_max))
            } else {
                // n does not feed back into the bus: with no retransmit
                // stage it has no rounds, and a bus that retransmits itself
                // loses nothing whatever its load.
                let (_, arrivals) = pass(Some(Some(0)));
                pass(Some(lost_at(&arrivals)))
            }
        }
    };
    let mut dmax = Bound::Us(0);
    for b in &out {
        dmax = match (dmax, &b.dmax) {
            (Bound::Us(a), Bound::Us(x)) => Bound::Us(a + x),
            (Bound::Unbounded(r), _) => Bound::Unbounded(r),
            (_, Bound::Unbounded(r)) => Bound::Unbounded(format!("{}: {r}", b.kind)),
        };
    }
    // S3.R8: only where every stage states a curve; nothing is assumed for
    // one that does not.
    let composed_us = out
        .iter()
        .map(|b| b.curve)
        .collect::<Option<Vec<_>>>()
        .and_then(|curves| {
            delay_bound(
                TokenBucket::of(input.bytes, input.arrival),
                concatenate(&curves),
            )
        });
    let dmax_sum = dmax;
    let dmax = match (&dmax_sum, composed_us) {
        (Bound::Us(sum), Some(c)) => Bound::Us((*sum).min(c)),
        _ => dmax_sum.clone(),
    };
    HopBound {
        dmin_us: out.iter().map(|b| b.dmin_us).sum(),
        dmax,
        dmax_sum,
        composed_us,
        loss: out.iter().map(|b| b.loss.clone()).collect(),
        stages: out,
    }
}

/// What a stage's rule reads of the rest of the hop.
struct HopFacts<'a> {
    /// This message's frame payloads.
    frames: &'a [u64],
    k: u64,
    /// The fragment stage's payload a frame, which cuts EVERY flow on the
    /// link, not this message only.
    payload: Option<u64>,
    link_loss: Option<u64>,
    has_link: bool,
    has_retransmit: bool,
    /// This stage's arrival: the input spread by the stages before it;
    /// `None` when one of them is unbounded.
    arrival: Option<Arrival>,
    /// The resends of this message the link carries (r); `None`: no bound.
    resends: Option<u64>,
    /// The longest a retransmit stage waits from a loss to its resend;
    /// `None`: no retransmit stage serves the hop.
    resend_lag: Option<u64>,
}

/// The longest a hop's retransmit stage waits from a loss to its resend: its
/// round time, or the longest of its backoff rounds.
fn resend_lag(stages: &[Stage]) -> Option<u64> {
    stages.iter().find_map(|s| match s {
        Stage::Retransmit {
            round: RoundTime::Constant(t),
            ..
        } => Some(*t),
        Stage::Retransmit {
            round: RoundTime::Backoff(v),
            ..
        } => Some(v.iter().copied().max().unwrap_or(0)),
        _ => None,
    })
}

/// Every stage's bound in order, given the link's loss n, and the arrival
/// each stage saw: the input spread by every earlier stage's δmax − δmin
/// (S3.R3's rule, inside the hop), `None` once an earlier one is unbounded.
fn stage_pass(
    input: &HopInput,
    stages: &[Stage],
    fr: &[u64],
    k: u64,
    payload: Option<u64>,
    link_loss: Option<Option<u64>>,
    has_retransmit: bool,
) -> (Vec<StageBound>, Vec<Option<Arrival>>) {
    // r: the resends one message can put on the link, min(n, limit), each a
    // full copy of its frames; `None` when a retransmit stage serves the hop
    // and n has no bound.
    let limit = stages.iter().find_map(|s| match s {
        Stage::Retransmit { limit, .. } => Some(*limit),
        _ => None,
    });
    let resends = match (limit, link_loss.flatten()) {
        (None, _) => Some(0),
        (Some(l), Some(n)) => Some(l.map_or(n, |l| n.min(l))),
        (Some(_), None) => None,
    };
    let mut out: Vec<StageBound> = Vec::new();
    let mut seen = Vec::new();
    let mut arrival = Some(input.arrival);
    for (i, s) in stages.iter().enumerate() {
        // The δmax of the next server: the window a queue must hold.
        let next_server = stages[i + 1..].iter().find_map(|t| match t {
            Stage::ServerTask { r_us, .. } => Some(*r_us),
            Stage::ServerPolled {
                period_us, r_io_us, ..
            } => Some(period_us.zip(*r_io_us).map(|(p, r)| p + r)),
            _ => None,
        });
        seen.push(arrival);
        out.push(stage_bound(
            input,
            s,
            &HopFacts {
                frames: fr,
                k,
                payload,
                link_loss: link_loss.flatten(),
                has_link: link_loss.is_some(),
                has_retransmit,
                resends,
                resend_lag: resend_lag(stages),
                arrival,
            },
            next_server,
        ));
        // The publishing callback's own work does not widen the arrivals: the
        // hop's input is released at J + R, which already holds its response
        // time. Widening by R here would count it twice (GitHub #6688).
        if matches!(s, Stage::ServerPublisher { .. }) {
            continue;
        }
        let b = out.last().expect("just pushed");
        arrival = match (arrival, &b.dmax) {
            (Some(a), Bound::Us(x)) => Some(Arrival {
                period_us: a.period_us,
                jitter_us: a.jitter_us + x.saturating_sub(b.dmin_us),
            }),
            _ => None,
        };
    }
    (out, seen)
}

/// What a CAN bus stage gives this hop.
struct CanHop {
    dmax: Bound,
    /// The messages in a row the bus's errors can destroy; `None`: unbounded
    /// or unknown.
    lost_in_a_row: Option<u64>,
}

/// The CAN bus analysis of this hop: its own flow, derived from the message
/// and its frames, against every other flow on the bus. `Err` is a bus the
/// analysis refuses (one identifier on two transmitters).
fn can_hop(
    arrival: Option<Arrival>,
    resend_lag: Option<u64>,
    fr: &[u64],
    s: &Stage,
) -> Result<CanHop, String> {
    use crate::can_bus::{
        BusBound, consecutive_lost_messages, message_bound_resending, segmented_batches,
    };
    let Stage::CanBus {
        bus,
        node,
        id,
        seg,
        worst,
        others,
    } = s
    else {
        unreachable!("can_hop is asked only of a CAN bus stage")
    };
    let Some(w) = worst else {
        return Ok(CanHop {
            dmax: Bound::Unbounded("the transport states no worst overhead a batch".into()),
            lost_in_a_row: None,
        });
    };
    let Some(arrival) = arrival else {
        return Ok(CanHop {
            dmax: Bound::Unbounded(UPSTREAM.into()),
            lost_in_a_row: None,
        });
    };
    let batches: Vec<u64> = fr.iter().map(|p| w.wire(*p)).collect();
    let own = segmented_batches(
        node,
        *id,
        &batches,
        *seg,
        arrival.period_us,
        arrival.jitter_us,
    );
    // A protocol-level resend is a whole copy of the message's frames on the
    // bus, caused by one error each (can_bus::message_bound_resending); the
    // controller's own resends are already in the error term.
    let resend = resend_lag.map(|lag_us| crate::can_bus::ProtocolResend {
        frames: own.frames,
        frame_bytes: own.frame_bytes,
        lag_us,
    });
    let mut flows = vec![own];
    flows.extend(others.iter().cloned());
    let verdict = message_bound_resending(bus, &flows, *id, resend)?;
    Ok(match verdict.delay {
        BusBound::Us(t) => CanHop {
            dmax: Bound::Us(t),
            lost_in_a_row: consecutive_lost_messages(bus, arrival.period_us, arrival.jitter_us, t),
        },
        BusBound::Unbounded(r) => CanHop {
            dmax: Bound::Unbounded(r),
            lost_in_a_row: None,
        },
    })
}

fn stage_bound(
    input: &HopInput,
    s: &Stage,
    h: &HopFacts<'_>,
    next_server: Option<Option<u64>>,
) -> StageBound {
    let (fr, k, link_loss, has_link) = (h.frames, h.k, h.link_loss, h.has_link);
    let kind = s.kind();
    let mut findings = Vec::new();
    let delay = |us: u64| {
        Some(ServiceCurve {
            rate: None,
            latency_us: us,
        })
    };
    let (dmin_us, dmax, loss, curve) = match s {
        Stage::Queue { on_full, depth } => {
            // The queue's own guarantee is its loss: it holds what arrives
            // while the next server is busy, η_in(δmax(server)) samples.
            let loss = match (next_server, h.arrival) {
                (Some(Some(_)), None) => Loss::Unbounded(UPSTREAM.into()),
                (Some(Some(window)), Some(a)) if a.eta(window) <= *depth => Loss::None,
                (Some(Some(window)), Some(a)) => {
                    let over = a.eta(window) - depth;
                    match on_full {
                        OnFull::Block => {
                            findings.push(format!(
                                "a full queue blocks the publisher: up to {over} sample(s) \
                                 wait in the publishing call (a blocking term in its S7 R)"
                            ));
                            Loss::None
                        }
                        _ => Loss::Lossy {
                            messages: over,
                            why: format!(
                                "{} sample(s) arrive while the next server is busy, against a \
                                 depth of {depth}",
                                a.eta(window)
                            ),
                        },
                    }
                }
                (Some(None), _) => {
                    Loss::Unbounded("the next server's response time is unknown".into())
                }
                // No server after it: the next callback's S3.R7 decides.
                (None, _) => Loss::None,
            };
            (0, Bound::Us(0), loss, delay(0))
        }
        Stage::ServerTask { r_us, rmin_us } => match r_us {
            Some(r) => (*rmin_us, Bound::Us(*r), Loss::None, delay(*r)),
            None => (
                0,
                Bound::Unbounded("S7 gives the task no response time".into()),
                Loss::None,
                None,
            ),
        },
        Stage::ServerPublisher { r_us } => (0, Bound::Us(*r_us), Loss::None, delay(*r_us)),
        Stage::ServerPolled {
            period_us,
            r_io_us,
            rmin_io_us,
            drain_per_poll,
        } => match (period_us, r_io_us) {
            (Some(p), Some(r)) => {
                let window = p + r;
                match (drain_per_poll, h.arrival) {
                    (Some(_), None) => findings.push(format!("assumption unknown: {UPSTREAM}")),
                    (Some(n), Some(a)) if a.eta(window) <= *n => {}
                    (Some(n), Some(a)) => findings.push(format!(
                        "assumption fails: {} message(s) arrive within P + R(io) = {window} µs \
                             but one poll drains {n}",
                        a.eta(window)
                    )),
                    (None, _) => findings
                        .push("assumption unstated: how many messages one poll drains".into()),
                }
                (*rmin_io_us, Bound::Us(window), Loss::None, delay(window))
            }
            _ => (
                0,
                Bound::Unbounded("the spin period or the io response time is unknown".into()),
                Loss::None,
                None,
            ),
        },
        Stage::Fragment { .. } => (0, Bound::Us(0), Loss::None, delay(0)),
        Stage::Link {
            byte_rate,
            worst,
            min,
            max_consecutive_loss,
            others,
        } => {
            if input.reliable && !h.has_retransmit {
                findings.push(
                    "a reliable endpoint, but no retransmit stage serves this hop: \
                     its loss is the link's, as for best effort"
                        .into(),
                );
            }
            let loss = if input.reliable && h.has_retransmit {
                // The retransmit stage answers for it.
                Loss::None
            } else {
                match max_consecutive_loss {
                    Some(0) => Loss::None,
                    Some(n) => Loss::Lossy {
                        messages: *n,
                        why: format!(
                            "best effort over a link that loses up to {n} frame(s) in a row; \
                             one lost frame of the {k} loses its message"
                        ),
                    },
                    None => Loss::Unbounded(
                        "best effort over a link that states no max_consecutive_loss".into(),
                    ),
                }
            };
            match (byte_rate, worst, h.arrival, h.resends) {
                (Some(_), Some(_), None, _) => (0, Bound::Unbounded(UPSTREAM.into()), loss, None),
                (Some(_), Some(_), Some(_), None) => (
                    0,
                    Bound::Unbounded(
                        "a retransmit stage serves this hop and the link's loss has no bound, \
                         so neither have the resends it carries"
                            .into(),
                    ),
                    loss,
                    None,
                ),
                (Some(b), Some(w), Some(arrival), Some(r)) => {
                    let wire_once: u64 = fr.iter().map(|p| w.wire(*p)).sum();
                    // Each lost attempt is on the wire too: the message's own
                    // delay counts its resends in the retransmit stage, but the
                    // link's load counts them here, for later messages and for
                    // every other flow.
                    let wire_worst = (1 + r) * wire_once;
                    let wire_min: Option<u64> = min.map(|m| fr.iter().map(|p| m.wire(*p)).sum());
                    let mut flows: Vec<(u64, Arrival)> = vec![(wire_worst, arrival)];
                    for f in others {
                        let wf = frames(f.bytes, h.payload).iter().map(|p| w.wire(*p)).sum();
                        flows.push((wf, f.arrival));
                    }
                    let dmax = match busy_period_us(&flows, *b) {
                        Some(t) => Bound::Us(t),
                        None => Bound::Unbounded(
                            "the flows on this link need more than it carries".into(),
                        ),
                    };
                    // The service curve holds for this flow alone; with other
                    // flows the hop keeps the per-stage sum.
                    let curve = others.is_empty().then(|| {
                        let p_max = fr.iter().copied().max().unwrap_or(0);
                        ServiceCurve {
                            rate: Some(
                                *b as f64 * input.bytes as f64
                                    / ((1 + r) * (w.w * input.bytes + k * w.c)) as f64,
                            ),
                            latency_us: wire_us(w.wire(p_max), *b),
                        }
                    });
                    (wire_min.map_or(0, |m| wire_us(m, *b)), dmax, loss, curve)
                }
                _ => (
                    0,
                    Bound::Unbounded("the link states no bandwidth or no worst overhead".into()),
                    loss,
                    None,
                ),
            }
        }
        Stage::CanBus { .. } => {
            if input.reliable && !h.has_retransmit {
                findings.push(
                    "a reliable endpoint, but no retransmit stage serves this hop: \
                     its loss is the bus's, as for best effort"
                        .into(),
                );
            }
            match can_hop(h.arrival, h.resend_lag, fr, s) {
                Err(e) => {
                    findings.push(format!("refused: {e}"));
                    (0, Bound::Unbounded(e), Loss::None, None)
                }
                Ok(c) => {
                    let loss = if input.reliable && h.has_retransmit {
                        Loss::None
                    } else {
                        match c.lost_in_a_row {
                            Some(0) => Loss::None,
                            Some(m) => Loss::Lossy {
                                messages: m,
                                why: format!(
                                    "best effort over a single-shot bus whose errors can \
                                     destroy {m} message(s) in a row"
                                ),
                            },
                            None => Loss::Unbounded(
                                "best effort over a single-shot bus whose errors can destroy \
                                 every message"
                                    .into(),
                            ),
                        }
                    };
                    // No service curve: the bound is the bus's, over every
                    // flow on it, so the hop keeps the per-stage sum.
                    (0, c.dmax, loss, None)
                }
            }
        }
        Stage::Retransmit { round, limit } => {
            if !has_link {
                findings.push("a retransmit stage with no link after it".into());
            }
            match link_loss {
                None => (
                    0,
                    Bound::Unbounded(
                        "the link's consecutive frame loss has no bound (max_consecutive_loss \
                         unstated, or unbounded on a shared bus), so a reliable message is \
                         eventually delivered, not delivered in time"
                            .into(),
                    ),
                    Loss::None,
                    None,
                ),
                Some(n) => {
                    let rounds = limit.map_or(n, |r| n.min(r));
                    let us = match round {
                        RoundTime::Constant(t) => Some(rounds * t),
                        RoundTime::Backoff(v) if v.len() as u64 >= rounds => {
                            Some(v[..rounds as usize].iter().sum())
                        }
                        RoundTime::Backoff(_) => None,
                    };
                    let loss = match limit {
                        Some(r) if n > *r => Loss::Lossy {
                            messages: n - r,
                            why: format!(
                                "the link loses up to {n} frame(s) in a row and the protocol \
                                 gives up after {r} round(s)"
                            ),
                        },
                        _ => Loss::None,
                    };
                    match us {
                        Some(us) => (0, Bound::Us(us), loss, delay(us)),
                        None => (
                            0,
                            Bound::Unbounded(format!(
                                "the backoff states fewer than {rounds} rounds"
                            )),
                            loss,
                            None,
                        ),
                    }
                }
            }
        }
        Stage::Relay { turnaround_us } => match turnaround_us {
            Some(t) => (0, Bound::Us(*t), Loss::None, delay(*t)),
            None => (
                0,
                Bound::Unbounded("the relay states no turnaround under load".into()),
                Loss::None,
                None,
            ),
        },
        Stage::BlackBox { min_us, max_us } => match max_us {
            Some(m) => (*min_us, Bound::Us(*m), Loss::None, delay(*m)),
            None => (
                *min_us,
                Bound::Unbounded("the component states no delay_max".into()),
                Loss::None,
                None,
            ),
        },
    };
    StageBound {
        kind,
        dmin_us,
        dmax,
        loss,
        curve,
        findings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const B_115200_8N1: u64 = 11_520; // 115200 baud, 10 bits a byte
    // The XRCE stream-framed serial link: worst 2p + 29, least p + 15
    // (8 bytes of message header and FRAGMENT subheader in c).
    const XRCE_WORST: Framing = Framing { w: 2, c: 29 };
    const XRCE_MIN: Framing = Framing { w: 1, c: 15 };

    fn xrce_link(others: Vec<Flow>, loss: Option<u64>) -> Stage {
        Stage::Link {
            byte_rate: Some(B_115200_8N1),
            worst: Some(XRCE_WORST),
            min: Some(XRCE_MIN),
            max_consecutive_loss: loss,
            others,
        }
    }

    fn input(bytes: u64) -> HopInput {
        HopInput {
            bytes,
            arrival: Arrival {
                period_us: 100_000,
                jitter_us: 0,
            },
            reliable: true,
        }
    }

    #[test]
    fn a_message_is_cut_into_payload_sized_frames() {
        assert_eq!(frames(300, Some(120)), [120, 120, 60]);
        assert_eq!(frames(240, Some(120)), [120, 120]);
        assert_eq!(frames(100, Some(120)), [100]);
        assert_eq!(frames(300, None), [300]);
    }

    // Golden, computed by hand: one 300-byte sample over XRCE's framed serial
    // at 115200 8N1, MTU 128, so 120 payload bytes a frame: k = 3 frames of
    // 120, 120, 60. Worst wire bytes 269 + 269 + 149 = 687, at 11,520 B/s
    // 59,636 µs (687 / 11520 s = 59.6354 ms, rounded up). Least
    // 135 + 135 + 75 = 345 bytes, 29,948 µs.
    #[test]
    fn golden_the_link_stage_of_one_xrce_sample() {
        let h = hop_bound(
            &input(300),
            &[Stage::Fragment { payload: 120 }, xrce_link(vec![], Some(1))],
        );
        let link = &h.stages[1];
        assert_eq!(link.dmax, Bound::Us(59_636));
        assert_eq!(link.dmin_us, 29_948);
        assert_eq!(h.dmax, Bound::Us(59_636));
    }

    // Golden: the whole XRCE reliable hop to the agent, by hand, one 300-byte
    // sample every 300 ms. queue 0 + fragment 0 + retransmit (n = 1 lost
    // round of 100 ms heartbeat + 2 ms heartbeat frame + 1 ms processing +
    // 2 ms ACKNACK + 59.636 ms resend = 164,636 µs) + link + agent
    // turnaround 2,000. On the link each sample is on the wire 1 + n = 2
    // times, 2 x 687 = 1,374 bytes, 119,271 µs (119,270.83 rounded up), and
    // with the retransmit's spread η(119,271) = ⌈283,907 / 300,000⌉ = 1, so
    // the link is 119,271. Total 164,636 + 119,271 + 2,000 = 285,907 µs.
    // Every 100 ms instead, the two copies need 13,740 B/s of an 11,520 B/s
    // link: overloaded, so unbounded. The receive side is the next hop.
    #[test]
    fn golden_an_xrce_reliable_hop_to_the_agent() {
        let round = 100_000 + 2_000 + 1_000 + 2_000 + 59_636;
        let stages = [
            Stage::Queue {
                on_full: OnFull::RefuseWrite,
                depth: 16,
            },
            Stage::Fragment { payload: 120 },
            Stage::Retransmit {
                round: RoundTime::Constant(round),
                limit: None,
            },
            xrce_link(vec![], Some(1)),
            Stage::Relay {
                turnaround_us: Some(2_000),
            },
        ];
        let mut every_300_ms = input(300);
        every_300_ms.arrival.period_us = 300_000;
        let h = hop_bound(&every_300_ms, &stages);
        assert_eq!(h.stages[3].dmax, Bound::Us(119_271));
        assert_eq!(h.dmax, Bound::Us(164_636 + 119_271 + 2_000));
        assert!(h.loss.iter().all(|l| *l == Loss::None));

        let h = hop_bound(&input(300), &stages);
        assert!(
            matches!(&h.stages[3].dmax, Bound::Unbounded(r) if r.contains("more than it carries")),
            "{:?}",
            h.stages[3].dmax
        );
    }

    #[test]
    fn a_reliable_hop_over_a_link_with_no_loss_fact_is_unbounded() {
        let h = hop_bound(
            &input(300),
            &[
                Stage::Retransmit {
                    round: RoundTime::Constant(100_000),
                    limit: None,
                },
                xrce_link(vec![], None),
            ],
        );
        assert!(matches!(h.dmax, Bound::Unbounded(ref r) if r.contains("max_consecutive_loss")));
    }

    #[test]
    fn a_round_limit_below_the_link_loss_is_lossy() {
        let h = hop_bound(
            &input(10),
            &[
                Stage::Retransmit {
                    round: RoundTime::Constant(10),
                    limit: Some(2),
                },
                xrce_link(vec![], Some(5)),
            ],
        );
        assert_eq!(h.stages[0].dmax, Bound::Us(20));
        assert!(matches!(h.loss[0], Loss::Lossy { messages: 3, .. }));
    }

    #[test]
    fn backoff_sums_the_lost_rounds() {
        let h = hop_bound(
            &input(10),
            &[
                Stage::Retransmit {
                    round: RoundTime::Backoff(vec![200, 400, 800]),
                    limit: None,
                },
                xrce_link(vec![], Some(2)),
            ],
        );
        assert_eq!(h.stages[0].dmax, Bound::Us(600));
    }

    #[test]
    fn best_effort_loss_follows_the_link() {
        let be = HopInput {
            reliable: false,
            ..input(300)
        };
        let lossy = hop_bound(&be, &[xrce_link(vec![], Some(2))]);
        assert!(matches!(lossy.loss[0], Loss::Lossy { messages: 2, .. }));
        let clean = hop_bound(&be, &[xrce_link(vec![], Some(0))]);
        assert_eq!(clean.loss[0], Loss::None);
        let unknown = hop_bound(&be, &[xrce_link(vec![], None)]);
        assert!(matches!(unknown.loss[0], Loss::Unbounded(_)));
    }

    // The link is shared by every flow of the session: a sample waits behind
    // the others' frames. This topic at 10 Hz plus another 300-byte topic at
    // 1 Hz, by hand: the busy period starts at 59,636 x 2 = 119,272 µs; in it
    // arrive 2 of ours and 1 of the other, 3 x 687 = 2,061 wire bytes =
    // 178,907 µs; in that window still 2 and 1, so the busy period is
    // 178,907 µs, three times one sample's 59,636.
    #[test]
    fn a_link_bound_covers_every_flow_on_the_session() {
        let other = Flow {
            bytes: 300,
            arrival: Arrival {
                period_us: 1_000_000,
                jitter_us: 0,
            },
        };
        let h = hop_bound(
            &input(300),
            &[
                Stage::Fragment { payload: 120 },
                xrce_link(vec![other], Some(1)),
            ],
        );
        assert_eq!(h.stages[1].dmax, Bound::Us(178_907));
        assert_eq!(
            h.stages[1].curve, None,
            "a shared link offers no per-flow curve"
        );
    }

    // RFC owner's review (2026-12-10): every flow on the link is cut at the
    // fragment stage's payload, not this sample's. A 50-byte sample fits one
    // frame (2 x 50 + 29 = 129 wire bytes) beside a 300-byte topic at 1 Hz,
    // which still takes three frames (687 bytes). By hand: the busy period
    // starts at 11,198 + 59,636 = 70,834 µs; in it 1 of each arrives, 816
    // bytes = 70,834 µs, so it holds. Charging the large topic as one frame
    // (629 bytes) would have given 65,799 µs, too short.
    #[test]
    fn every_flow_is_cut_at_the_link_payload_not_the_samples() {
        let other = Flow {
            bytes: 300,
            arrival: Arrival {
                period_us: 1_000_000,
                jitter_us: 0,
            },
        };
        let h = hop_bound(
            &input(50),
            &[
                Stage::Fragment { payload: 120 },
                xrce_link(vec![other], Some(1)),
            ],
        );
        assert_eq!(h.stages[1].dmax, Bound::Us(70_834));
    }

    #[test]
    fn a_reliable_endpoint_with_no_retransmit_stage_is_a_finding() {
        let h = hop_bound(&input(300), &[xrce_link(vec![], Some(2))]);
        assert!(h.stages[0].findings[0].contains("no retransmit stage"));
        assert!(matches!(h.loss[0], Loss::Lossy { messages: 2, .. }));
    }

    #[test]
    fn an_unstated_minimum_framing_gives_no_lower_bound() {
        let link = Stage::Link {
            byte_rate: Some(B_115200_8N1),
            worst: Some(XRCE_WORST),
            min: None,
            max_consecutive_loss: Some(0),
            others: vec![],
        };
        let h = hop_bound(&input(300), &[Stage::Fragment { payload: 120 }, link]);
        assert_eq!(h.dmin_us, 0, "a worst framing is not a lower bound");
        assert_eq!(h.dmax, Bound::Us(59_636));
    }

    #[test]
    fn an_overloaded_link_is_unbounded() {
        let fast = Arrival {
            period_us: 10_000,
            jitter_us: 0,
        };
        let h = hop_bound(
            &HopInput {
                arrival: fast,
                ..input(300)
            },
            &[Stage::Fragment { payload: 120 }, xrce_link(vec![], Some(1))],
        );
        assert!(
            matches!(h.dmax, Bound::Unbounded(_)),
            "687 B every 10 ms is 68,700 B/s against 11,520"
        );
    }

    // RFC owner's soundness check (2026-12-10): the curve charges framing per
    // MESSAGE, so a burst of N messages is never served sooner than the wire
    // allows. A two-message burst: σ = 2b; the curve's bound σ/R + L must be at
    // least the time to send both on the wire.
    #[test]
    fn the_link_curve_bounds_a_two_message_burst() {
        let h = hop_bound(
            &input(300),
            &[Stage::Fragment { payload: 120 }, xrce_link(vec![], Some(1))],
        );
        let c = h.stages[1].curve.unwrap();
        let rate = c.rate.unwrap();
        for n in 1..=4u64 {
            let sigma = (n * 300) as f64;
            let curve_bound_us = sigma / rate * 1e6 + c.latency_us as f64;
            let wire_us = (n * 687) as f64 / B_115200_8N1 as f64 * 1e6;
            assert!(
                curve_bound_us >= wire_us,
                "n = {n}: {curve_bound_us} < {wire_us}"
            );
        }
        // R = B·b / (w·b + k·c) = 11520·300 / (600 + 87) payload B/s.
        assert!((rate - 11_520.0 * 300.0 / 687.0).abs() < 1e-6);
        // L = one worst frame, 269 B.
        assert_eq!(c.latency_us, 23_351);
    }

    #[test]
    fn an_executor_polled_server_waits_a_spin_and_its_response() {
        let polled = |n| Stage::ServerPolled {
            period_us: Some(10_000),
            r_io_us: Some(1_500),
            rmin_io_us: 500,
            drain_per_poll: Some(n),
        };
        let ok = hop_bound(&input(10), &[polled(1)]);
        assert_eq!(ok.dmax, Bound::Us(11_500));
        assert_eq!(ok.dmin_us, 500);
        assert!(ok.stages[0].findings.is_empty());
        let burst = HopInput {
            arrival: Arrival {
                period_us: 1_000,
                jitter_us: 0,
            },
            ..input(10)
        };
        let over = hop_bound(&burst, &[polled(1)]);
        assert!(over.stages[0].findings[0].contains("assumption fails"));
    }

    #[test]
    fn a_queue_loses_what_its_server_cannot_drain_in_time() {
        let fast = HopInput {
            arrival: Arrival {
                period_us: 1_000,
                jitter_us: 0,
            },
            ..input(10)
        };
        let server = Stage::ServerTask {
            r_us: Some(5_000),
            rmin_us: 0,
        };
        let shallow = hop_bound(
            &fast,
            &[
                Stage::Queue {
                    on_full: OnFull::OverwriteOldest,
                    depth: 2,
                },
                server.clone(),
            ],
        );
        assert!(matches!(shallow.loss[0], Loss::Lossy { messages: 3, .. }));
        let deep = hop_bound(
            &fast,
            &[
                Stage::Queue {
                    on_full: OnFull::RefuseWrite,
                    depth: 5,
                },
                server.clone(),
            ],
        );
        assert_eq!(deep.loss[0], Loss::None);
        let block = hop_bound(
            &fast,
            &[
                Stage::Queue {
                    on_full: OnFull::Block,
                    depth: 2,
                },
                server,
            ],
        );
        assert_eq!(block.loss[0], Loss::None);
        assert!(block.stages[0].findings[0].contains("blocks the publisher"));
    }

    // GitHub #7192 -- the three η callers here, each at a window of exactly
    // k·T (RFC-0150's window rule).
    fn every(period_us: u64) -> HopInput {
        HopInput {
            arrival: Arrival {
                period_us,
                jitter_us: 0,
            },
            ..input(10)
        }
    }

    // #7: a link's FIFO busy period is a half-open window. At 1 byte a µs a
    // 10-byte flow every 10 µs keeps it busy for exactly T, and the release
    // at T opens the next period. Counting it (the closed count) would see a
    // utilisation of 1 that never lets up.
    #[test]
    fn a_links_busy_period_of_exactly_one_period_closes() {
        let flow = Arrival {
            period_us: 10,
            jitter_us: 0,
        };
        assert_eq!(busy_period_us(&[(10, flow)], 1_000_000), Some(10));
    }

    // #8: a queue in front of a task holds what arrives while the task
    // serves. A message leaves at the task job's start, no later than its
    // arrival + R − C, with C ≥ 1 µs (a zero cost is refused), so the
    // messages a later arrival finds arrived in [a₀, a₀ + R − C]: the
    // half-open η(R) holds them. At R = 5 ms, one every 1 ms: 5, so a depth
    // of 5 loses nothing and 4 loses one.
    #[test]
    fn a_queue_before_a_task_holds_its_half_open_backlog() {
        let task = Stage::ServerTask {
            r_us: Some(5_000),
            rmin_us: 0,
        };
        let loss = |depth| {
            hop_bound(
                &every(1_000),
                &[
                    Stage::Queue {
                        on_full: OnFull::OverwriteOldest,
                        depth,
                    },
                    task.clone(),
                ],
            )
            .loss[0]
                .clone()
        };
        assert_eq!(loss(5), Loss::None);
        assert!(
            matches!(loss(4), Loss::Lossy { messages: 1, .. }),
            "{:?}",
            loss(4)
        );
    }

    // #9: one poll drains what arrived since the last read. With one order
    // at an instant (an arrival and a read at the same instant: the arrival
    // first, or the read first, the same at every read) and whole
    // microseconds, those are the arrivals in a half-open window of P + R:
    // a message at a read's own instant is read by it, or waits for the
    // next and is not counted at the last. P + R = 11.5 ms, one every
    // 5.75 ms: 2, so a drain of 2 holds and 1 does not.
    #[test]
    fn a_poll_drains_a_half_open_window_of_arrivals() {
        let polled = |n| Stage::ServerPolled {
            period_us: Some(10_000),
            r_io_us: Some(1_500),
            rmin_io_us: 500,
            drain_per_poll: Some(n),
        };
        let findings = |n| {
            hop_bound(&every(5_750), &[polled(n)]).stages[0]
                .findings
                .clone()
        };
        assert!(findings(2).is_empty(), "{:?}", findings(2));
        assert!(
            findings(1)[0].contains("assumption fails"),
            "{:?}",
            findings(1)
        );
    }

    // GitHub #6688: the input is released at J + R already.
    #[test]
    fn the_publishers_own_delivery_counts_in_the_delay_and_not_in_the_arrivals() {
        let h = input(10);
        let arrivals = |first: Stage| {
            let stages = [
                first,
                Stage::Queue {
                    on_full: OnFull::OverwriteOldest,
                    depth: 1,
                },
            ];
            let (bounds, seen) = stage_pass(&h, &stages, &[100], 1, None, None, false);
            assert_eq!(bounds[0].dmax, Bound::Us(5_000));
            seen[1].expect("bounded").jitter_us
        };
        assert_eq!(
            arrivals(Stage::ServerPublisher { r_us: 5_000 }),
            h.arrival.jitter_us
        );
        // A task of its own does widen them.
        assert_eq!(
            arrivals(Stage::ServerTask {
                r_us: Some(5_000),
                rmin_us: 0,
            }),
            h.arrival.jitter_us + 5_000
        );
    }

    #[test]
    fn an_unstated_relay_or_black_box_is_unbounded_never_zero() {
        let h = hop_bound(
            &input(10),
            &[Stage::Relay {
                turnaround_us: None,
            }],
        );
        assert!(matches!(h.dmax, Bound::Unbounded(_)));
        let h = hop_bound(
            &input(10),
            &[Stage::BlackBox {
                min_us: 1,
                max_us: None,
            }],
        );
        assert!(matches!(h.dmax, Bound::Unbounded(_)));
    }

    // Golden, by hand: a tx server with R = 150 ms (δmin 0) ahead of the
    // link spreads the 100 ms samples by 150 ms of jitter, so the link sees
    // J = 150,000. Its busy period, from the 687 wire bytes of one sample:
    // η(59,636) = ⌈209,636 / 100,000⌉ = 3, so 2,061 bytes, 178,907 µs;
    // η(178,907) = 4, so 2,748 bytes, 238,542 µs (238,541.67 rounded up);
    // η(238,542) = 4, done. With the hop's own J = 0 it would be 59,636.
    //
    // S3.R8 (#6154) composes the same hop and pays that bunching once: the
    // server is the pure delay (∞, 150,000); the link's curve is one frame
    // of latency, 2·120 + 29 = 269 B at 11,520 B/s = 23,351 µs, at rate
    // 11,520 · 300 / (2·300 + 3·29) = 5,030.57 B/s; the hop's own burst is
    // one 300 B sample (J = 0), 59,636 µs at that rate. 150,000 + 23,351 +
    // 59,636 = 232,987 µs, below the per-stage 388,542, so the hop takes it.
    #[test]
    fn golden_an_earlier_stage_spreads_the_arrivals_a_later_one_sees() {
        let h = hop_bound(
            &input(300),
            &[
                Stage::ServerTask {
                    r_us: Some(150_000),
                    rmin_us: 0,
                },
                Stage::Fragment { payload: 120 },
                xrce_link(vec![], Some(1)),
            ],
        );
        assert_eq!(h.stages[2].dmax, Bound::Us(238_542));
        assert_eq!(h.dmax_sum, Bound::Us(150_000 + 238_542));
        assert_eq!(h.composed_us, Some(150_000 + 23_351 + 59_636));
        assert_eq!(h.dmax, Bound::Us(232_987));
    }

    #[test]
    fn an_unbounded_earlier_stage_leaves_a_later_window_unbounded() {
        let h = hop_bound(
            &input(300),
            &[
                Stage::ServerTask {
                    r_us: None,
                    rmin_us: 0,
                },
                xrce_link(vec![], Some(1)),
            ],
        );
        assert!(
            matches!(&h.stages[1].dmax, Bound::Unbounded(r) if r.contains("earlier stage")),
            "{:?}",
            h.stages[1].dmax
        );
        let h = hop_bound(
            &input(300),
            &[
                Stage::Relay {
                    turnaround_us: None,
                },
                Stage::Queue {
                    on_full: OnFull::OverwriteOldest,
                    depth: 1,
                },
                Stage::ServerTask {
                    r_us: Some(1_000),
                    rmin_us: 0,
                },
            ],
        );
        assert!(
            matches!(h.stages[1].loss, Loss::Unbounded(_)),
            "{:?}",
            h.stages[1].loss
        );
    }

    // The CAN bus of the can_bus goldens: 500 kbit/s / 2 Mbit/s, priority
    // queues, a 10 ms vehicle signal on 0x050 as background, and the Orin's
    // odometry on 0x100 (189 wire bytes every 50 ms) as the other flow.
    const CAN_SEG: crate::can_bus::Segmentation = crate::can_bus::Segmentation {
        mtu: 63,
        prefix_bytes: 1,
    };

    fn can_bus_table() -> crate::can_bus::BusTable {
        use crate::can_bus::*;
        BusTable {
            nominal_bitrate: 500_000,
            data_bitrate: 2_000_000,
            extended_id: false,
            tx_queue: Some(TxQueue::Priority),
            errors: Some(ErrorModel::None),
            single_shot: false,
            background: Some(vec![BusFlow {
                name: "vehicle-speed".into(),
                node: "ecu".into(),
                id: 0x050,
                frame_bytes: 8,
                frames: 1,
                period_us: 10_000,
                jitter_us: 0,
            }]),
        }
    }

    /// The island's stop command on 0x080: 12 message bytes behind 8 bytes
    /// of transport header, so 20 wire bytes, every 20 ms.
    fn island_stage(bus: crate::can_bus::BusTable) -> Stage {
        Stage::CanBus {
            bus,
            node: "island".into(),
            id: 0x080,
            seg: CAN_SEG,
            worst: Some(Framing { w: 1, c: 8 }),
            others: vec![crate::can_bus::segmented_flow(
                "orin", 0x100, 189, CAN_SEG, 50_000, 0,
            )],
        }
    }

    fn island_input(reliable: bool) -> HopInput {
        HopInput {
            bytes: 12,
            arrival: Arrival {
                period_us: 20_000,
                jitter_us: 0,
            },
            reliable,
        }
    }

    // Golden: the hop derives the same flow the can_bus golden states by hand
    // (20 wire bytes on 0x080), so its bound is that golden's 739 µs.
    #[test]
    fn golden_a_can_bus_hop_takes_the_bus_bound() {
        let h = hop_bound(&island_input(false), &[island_stage(can_bus_table())]);
        assert_eq!(h.dmax, Bound::Us(739));
        assert_eq!(h.dmin_us, 0);
        assert_eq!(
            h.loss,
            vec![Loss::None],
            "a retransmitting bus loses nothing"
        );
        assert_eq!(h.stages[0].kind, "link (CAN bus)");
        assert_eq!(h.stages[0].curve, None);
    }

    // Golden: single-shot, an error every 50 ms. The bound is the can_bus
    // golden's 801 µs (the error frame, no retransmission). One error lands
    // within 801 µs, so one message can be lost; two in a row need two
    // errors within 20,000 + 801 µs, and 50 ms apart only one fits: m = 1.
    // A reliable endpoint with a retransmit stage resends it: one 5 ms round.
    // The resend is load on the bus too, one per error: from 739, the error
    // frame 62 and, since one error lands within t + 5,000 µs, one resent
    // 207 µs command: 739 + 62 + 207 = 1,008, stable. Still n = 1 (two in a
    // row need two errors within 20,000 + 5,000 + 1,008 µs), so the hop is
    // 5,000 + 1,008.
    #[test]
    fn golden_a_single_shot_bus_loses_what_its_errors_can_destroy() {
        use crate::can_bus::ErrorModel;
        let mut bus = can_bus_table();
        bus.single_shot = true;
        bus.errors = Some(ErrorModel::Sporadic {
            min_interarrival_us: 50_000,
            burst: 0,
        });
        let h = hop_bound(&island_input(false), &[island_stage(bus.clone())]);
        assert_eq!(h.dmax, Bound::Us(801));
        assert!(
            matches!(h.loss[0], Loss::Lossy { messages: 1, .. }),
            "{:?}",
            h.loss
        );

        let h = hop_bound(
            &island_input(true),
            &[
                Stage::Retransmit {
                    round: RoundTime::Constant(5_000),
                    limit: None,
                },
                island_stage(bus.clone()),
            ],
        );
        assert_eq!(h.stages[1].dmax, Bound::Us(1_008));
        assert_eq!(h.dmax, Bound::Us(5_000 + 1_008));
        assert!(h.loss.iter().all(|l| *l == Loss::None), "{:?}", h.loss);

        // An error every 10 ms can hit every 20 ms message: no bound.
        bus.errors = Some(ErrorModel::Sporadic {
            min_interarrival_us: 10_000,
            burst: 0,
        });
        let h = hop_bound(&island_input(false), &[island_stage(bus)]);
        assert_eq!(h.dmax, Bound::Us(801));
        assert!(matches!(h.loss[0], Loss::Unbounded(_)), "{:?}", h.loss);
    }

    // Each fragment is its own batch on the bus: three batches of 48, 48 and
    // 28 wire bytes are three frames, where cutting their 124 bytes as one
    // stream would count two.
    #[test]
    fn each_fragment_is_cut_into_frames_on_its_own() {
        use crate::can_bus::{segmented_batches, segmented_flow};
        let f = segmented_batches("island", 0x080, &[48, 48, 28], CAN_SEG, 20_000, 0);
        assert_eq!((f.frames, f.frame_bytes), (3, 64));
        assert_eq!(
            segmented_flow("island", 0x080, 124, CAN_SEG, 20_000, 0).frames,
            2
        );

        let mut input = island_input(false);
        input.bytes = 100;
        let fragmented = hop_bound(
            &input,
            &[
                Stage::Fragment { payload: 40 },
                island_stage(can_bus_table()),
            ],
        );
        let as_one = hop_bound(&input, &[island_stage(can_bus_table())]);
        let (Bound::Us(a), Bound::Us(b)) = (&fragmented.dmax, &as_one.dmax) else {
            panic!("both bounded: {fragmented:?} {as_one:?}");
        };
        assert!(a > b, "three frames wait longer than two: {a} vs {b}");
    }

    #[test]
    fn a_can_bus_hop_without_its_facts_is_unbounded_or_refused() {
        let mut stage = island_stage(can_bus_table());
        if let Stage::CanBus { worst, .. } = &mut stage {
            *worst = None;
        }
        let h = hop_bound(&island_input(false), &[stage]);
        assert!(matches!(&h.dmax, Bound::Unbounded(r) if r.contains("worst overhead")));

        let mut bus = can_bus_table();
        bus.background = None;
        let h = hop_bound(&island_input(false), &[island_stage(bus)]);
        assert!(matches!(&h.dmax, Bound::Unbounded(r) if r.contains("background")));

        // The Orin also sends on 0x080: one identifier, two transmitters.
        let mut stage = island_stage(can_bus_table());
        if let Stage::CanBus { others, .. } = &mut stage {
            others.push(crate::can_bus::segmented_flow(
                "orin", 0x080, 20, CAN_SEG, 20_000, 0,
            ));
        }
        let h = hop_bound(&island_input(false), &[stage]);
        assert!(matches!(h.dmax, Bound::Unbounded(_)));
        assert!(
            h.stages[0]
                .findings
                .iter()
                .any(|f| f.starts_with("refused"))
        );
    }

    #[test]
    fn a_reliable_can_hop_with_no_retransmit_stage_is_a_finding() {
        let h = hop_bound(&island_input(true), &[island_stage(can_bus_table())]);
        assert!(
            h.stages[0]
                .findings
                .iter()
                .any(|f| f.contains("no retransmit stage"))
        );
    }

    // Golden, by hand: a tx server with R = 19.5 ms ahead of the bus spreads
    // the island's 20 ms commands by 19,500 µs, so two can be pending at
    // once. From 739: blocking 407 + signal ⌈741/10,000⌉ = 1 x 125 + own
    // ⌈(739 + 19,500 + 2)/20,000⌉ = 2 x 207 = 946; at 946 still 1 and 2, so
    // the bus takes 946 µs, not 739, and the hop 19,500 + 946.
    #[test]
    fn golden_an_earlier_stage_spreads_the_arrivals_the_bus_sees() {
        let h = hop_bound(
            &island_input(false),
            &[
                Stage::ServerTask {
                    r_us: Some(19_500),
                    rmin_us: 0,
                },
                island_stage(can_bus_table()),
            ],
        );
        assert_eq!(h.stages[1].dmax, Bound::Us(946));
        assert_eq!(h.dmax, Bound::Us(19_500 + 946));
    }

    // Single-shot, an error every 30 ms, retransmit rounds of 40 ms ahead of
    // the bus. One more lost round spreads the commands by 40 ms more, which
    // lets more than one more error land among them: for every n, n lost in
    // a row is consistent with itself, so the bus's loss, and the
    // retransmit's rounds, have no bound. (The least self-consistent n from
    // 0 climbs without end here too; the analysis takes the greatest.)
    #[test]
    fn retransmit_rounds_that_outrun_a_single_shot_bus_are_unbounded() {
        use crate::can_bus::ErrorModel;
        let mut bus = can_bus_table();
        bus.single_shot = true;
        bus.errors = Some(ErrorModel::Sporadic {
            min_interarrival_us: 30_000,
            burst: 0,
        });
        let h = hop_bound(
            &island_input(true),
            &[
                Stage::Retransmit {
                    round: RoundTime::Constant(40_000),
                    limit: None,
                },
                island_stage(bus),
            ],
        );
        assert!(
            matches!(&h.stages[0].dmax, Bound::Unbounded(r) if r.contains("no bound")),
            "{:?}",
            h.stages[0].dmax
        );
        assert!(matches!(h.dmax, Bound::Unbounded(_)));
    }

    // #6154 (S3.R8). A token bucket through rate-latency curves.
    fn curve(rate: Option<f64>, latency_us: u64) -> ServiceCurve {
        ServiceCurve { rate, latency_us }
    }

    #[test]
    fn a_publishers_burst_is_its_jittered_releases() {
        let a = |period_us, jitter_us| Arrival {
            period_us,
            jitter_us,
        };
        // No jitter: one message; J up to T: two; J of 2.5 T: four.
        assert_eq!(TokenBucket::of(100, a(100_000, 0)).sigma, 100);
        assert_eq!(TokenBucket::of(100, a(100_000, 10_000)).sigma, 200);
        assert_eq!(TokenBucket::of(100, a(100_000, 250_000)).sigma, 400);
        assert_eq!(TokenBucket::of(100, a(100_000, 0)).rho, 1_000.0);
    }

    #[test]
    fn the_composed_bound_is_the_closed_form_and_pays_the_burst_once() {
        // σ 1000 B, ρ 100 B/s through (2000 B/s, 1 ms) then (1000 B/s, 2 ms).
        // By hand: concatenated (1000 B/s, 3 ms), so 3 000 + 1 000 000 µs.
        // Each stage alone charges σ again: 1 000 + 500 000 and 2 000 +
        // 1 000 000, a sum of 1 503 000.
        let b = TokenBucket {
            sigma: 1_000,
            rho: 100.0,
        };
        let stages = [curve(Some(2_000.0), 1_000), curve(Some(1_000.0), 2_000)];
        assert_eq!(concatenate(&stages), curve(Some(1_000.0), 3_000));
        assert_eq!(delay_bound(b, concatenate(&stages)), Some(1_003_000));
        let each: u64 = stages.iter().map(|c| delay_bound(b, *c).unwrap()).sum();
        assert_eq!(each, 1_503_000);
        // Unlimited rate: the latency alone; ρ above R: no bound.
        assert_eq!(delay_bound(b, curve(None, 7)), Some(7));
        assert_eq!(delay_bound(b, curve(Some(99.0), 7)), None);
    }

    #[test]
    fn the_composed_bound_never_exceeds_the_stages_bounded_alone() {
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = |m: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % m
        };
        for _ in 0..2_000 {
            let b = TokenBucket {
                sigma: 1 + next(5_000),
                rho: (1 + next(500)) as f64,
            };
            let stages: Vec<ServiceCurve> = (0..1 + next(5))
                .map(|_| {
                    let rate = (next(3) > 0).then(|| (500 + next(20_000)) as f64);
                    curve(rate, next(10_000))
                })
                .collect();
            let composed = delay_bound(b, concatenate(&stages));
            let each: Option<u64> = stages.iter().map(|c| delay_bound(b, *c)).sum();
            match (composed, each) {
                (Some(c), Some(e)) => {
                    assert!(c <= e, "{c} > {e}: {b:?} {stages:?}");
                    // The closed form: Σ L + ⌈σ / min R⌉.
                    let latency: u64 = stages.iter().map(|s| s.latency_us).sum();
                    let min_r = stages
                        .iter()
                        .filter_map(|s| s.rate)
                        .min_by(|a, b| a.total_cmp(b));
                    let want = latency
                        + min_r.map_or(0, |r| (b.sigma as f64 * 1_000_000.0 / r).ceil() as u64);
                    assert_eq!(c, want);
                }
                // One stage the input outruns is the slowest one too.
                (None, None) => {}
                (c, e) => panic!("{c:?} vs {e:?}: {b:?} {stages:?}"),
            }
        }
    }

    /// Worked hop, by hand: a 100-byte message every 100 ms with 10 ms of
    /// jitter, best effort, from a task (R 2 ms) over a 115 200-baud serial
    /// link (frame = payload + 20 B) into a router (turnaround 3 ms).
    /// - Per stage (S3): 2 000 + the link's busy period, one 120 B frame at
    ///   11 520 B/s = 10 417, + 3 000 = 15 417 µs.
    /// - Composed (S3.R8): curves (∞, 2 000), (9 600 B/s, 10 417) and
    ///   (∞, 3 000), so L = 15 417; σ = 100·(1 + ⌈10/100⌉) = 200 B, and
    ///   200 / 9 600 s = 20 834 µs: 36 251 µs.
    ///
    /// The task's 2 ms of jitter bunches nothing at the link (one 120 B frame
    /// per 100 ms), so the link's exact busy period is already tight, and the
    /// composition, which charges the 200 B burst at the curve's rate, is
    /// looser: the hop keeps the sum. (Where an earlier stage's jitter does
    /// bunch the link, the composition wins: see the golden of a 150 ms tx
    /// server.)
    #[test]
    fn a_serial_hop_into_a_router_shows_both_bounds() {
        let link = Stage::Link {
            byte_rate: Some(B_115200_8N1),
            worst: Some(Framing { w: 1, c: 20 }),
            min: None,
            max_consecutive_loss: Some(0),
            others: vec![],
        };
        let h = hop_bound(
            &HopInput {
                bytes: 100,
                arrival: Arrival {
                    period_us: 100_000,
                    jitter_us: 10_000,
                },
                reliable: false,
            },
            &[
                Stage::ServerTask {
                    r_us: Some(2_000),
                    rmin_us: 0,
                },
                link,
                Stage::Relay {
                    turnaround_us: Some(3_000),
                },
            ],
        );
        assert_eq!(h.dmax_sum, Bound::Us(15_417));
        assert_eq!(h.composed_us, Some(36_251));
        assert_eq!(h.dmax, Bound::Us(15_417));
    }

    #[test]
    fn a_stage_without_a_curve_keeps_the_sum() {
        // Another flow on the link: its curve holds for a sole flow only.
        let other = Flow {
            bytes: 50,
            arrival: Arrival {
                period_us: 50_000,
                jitter_us: 0,
            },
        };
        let h = hop_bound(
            &input(300),
            &[
                Stage::Fragment { payload: 120 },
                xrce_link(vec![other], Some(0)),
            ],
        );
        assert_eq!(h.stages[1].curve, None);
        assert_eq!(h.composed_us, None);
        assert_eq!(h.dmax, h.dmax_sum);
    }
}
