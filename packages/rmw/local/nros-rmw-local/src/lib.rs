//! `local`: the local-only RMW backend.
//!
//! Every endpoint lives in this image. There is no wire, no session and no
//! codec, so an image that selects it (`rmw = "local"`) links no network stack
//! and no zenoh-pico. It still keeps the ROS QoS behaviour one image can
//! observe:
//!
//! * **History and depth.** Each subscription has a KEEP_LAST ring of its
//!   granted depth. A depth deeper than the ring the image was sized for is
//!   refused at creation (`IncompatibleQos(DEPTH)`), never clamped. A KEEP_ALL
//!   publisher whose matched ring is full is refused with `WouldBlock`; a
//!   sample is never dropped silently.
//! * **Reliability.** Nothing is lost inside the image, so RELIABLE and
//!   BEST_EFFORT are both served; the request/offer rule is still checked.
//! * **Durability.** A TRANSIENT_LOCAL publisher keeps its last samples, and a
//!   TRANSIENT_LOCAL subscription created later is seeded from them.
//! * **Deadline, lifespan, liveliness** and their events: checked in
//!   `drive_io`, with `next_deadline_ms` telling the executor when to wake.
//! * **Matching.** A pair whose types differ raises the incompatible-type
//!   events; a pair whose QoS is incompatible never matches.
//!
//! # Storage
//!
//! Samples live in one pool of slots. A publish copies the sample into one free
//! slot and pushes that slot's index into every matched subscription's ring
//! (and the publisher's transient-local cache), each holding a reference. A
//! take hands the slot's bytes to the caller ([`Subscription::process_raw_in_place`]
//! borrows them with no copy) and drops its reference; the slot is free again
//! when the last reference goes. So a publish costs one copy however many
//! subscriptions match.
//!
//! Every size is fixed at build time from the image's sizing descriptor (see
//! `build.rs`). All state sits behind one [`nros_rmw::sync::Mutex`], the
//! platform layer's lock; callbacks (events, the executor's wake) and the
//! caller's in-place closure run outside it.
//!
//! # Not the local-only topic mark
//!
//! This backend is what an image whose endpoints are ALL local selects. The
//! local-only mark on a topic is a different thing: a hint any backend may use
//! to skip work for a topic nothing outside the image reads.
// GitHub #7695.

#![no_std]

use core::ffi::c_void;

use nros_rmw::{
    ClientTrait, CountStatus, EventCallback, EventKind, IncompatibleTypeStatus,
    LivelinessChangedStatus, MatchedStatus, Publisher, QoSDurabilityPolicy, QoSHistoryPolicy,
    QoSLivelinessPolicy, QoSPolicyMask, QoSProfile, QoSReliabilityPolicy, Rmw, RmwConfig,
    ServiceInfo, ServiceRequest, ServiceTrait, Session, Subscription, TopicInfo, TransportError,
    sync::Mutex,
};
use nros_rmw_cffi::{NROS_RMW_RET_OK, NrosRmwRet, RustBackendAdapter};

/// The sizes `build.rs` derived for this image.
pub mod sizes {
    include!(concat!(env!("OUT_DIR"), "/sizes.rs"));
}
use sizes::*;

/// Event callbacks one endpoint can hold.
const MAX_EV: usize = 4;
/// Requests one server queues: one from each client at once.
const SRV_DEPTH: usize = if MAX_CLIS == 0 { 1 } else { MAX_CLIS };
/// Pool slots: every ring and cache full of distinct samples, plus one in
/// flight per publisher and per service reply.
const POOL: usize =
    MAX_SUBS * DEPTH + MAX_TL_PUBS * TL_DEPTH + MAX_PUBS + MAX_SRVS * SRV_DEPTH + MAX_CLIS + 1;
/// "No slot".
const NONE: u16 = u16::MAX;
const _: () = assert!(POOL < NONE as usize, "the pool index must fit a u16");
const _: () = assert!(
    MAX_SUBS <= 32 && MAX_PUBS <= 255,
    "link masks are u32, handles u8"
);

unsafe extern "C" {
    fn nros_platform_clock_ns() -> u64;
}
fn now_ms() -> u32 {
    // SAFETY: the platform layer's monotonic clock, callable from any context.
    (unsafe { nros_platform_clock_ns() } / 1_000_000) as u32
}

/// Names are compared by hash: an endpoint stores no string.
fn fnv(s: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in s.bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    h
}

// ---- the sample pool ---------------------------------------------------------

struct Slot {
    refs: u8,
    len: u16,
    /// Publish time (ms), for lifespan; the client slot for a request.
    t: u32,
    /// The sequence number of a request or reply.
    tag: u32,
    buf: [u8; SLOT_BYTES],
}
const FREE_SLOT: Slot = Slot {
    refs: 0,
    len: 0,
    t: 0,
    tag: 0,
    buf: [0; SLOT_BYTES],
};

struct Pool {
    s: [Slot; POOL],
}
impl Pool {
    /// A free slot holding `data`, with `refs` references; `None` when the
    /// pool is exhausted (which the sizing rule makes unreachable).
    fn put(&mut self, data: &[u8], t: u32, tag: u32, refs: u8) -> Result<u16, TransportError> {
        if data.len() > SLOT_BYTES {
            return Err(TransportError::MessageTooLarge);
        }
        let i = self
            .s
            .iter()
            .position(|s| s.refs == 0)
            .ok_or(TransportError::BadAlloc)?;
        let s = &mut self.s[i];
        s.refs = refs;
        s.len = data.len() as u16;
        s.t = t;
        s.tag = tag;
        s.buf[..data.len()].copy_from_slice(data);
        Ok(i as u16)
    }
    fn unref(&mut self, i: u16) {
        if let Some(s) = self.s.get_mut(i as usize) {
            s.refs = s.refs.saturating_sub(1);
        }
    }
}

/// A ring of pool indices.
#[derive(Clone, Copy)]
struct Ring<const N: usize> {
    head: u8,
    count: u8,
    i: [u16; N],
}
impl<const N: usize> Ring<N> {
    const NEW: Self = Self {
        head: 0,
        count: 0,
        i: [NONE; N],
    };
    fn len(&self) -> usize {
        self.count as usize
    }
    /// Push `slot` keeping at most `cap`; the index pushed out, if any.
    fn push(&mut self, cap: usize, slot: u16) -> Option<u16> {
        let cap = cap.clamp(1, N);
        let mut out = None;
        if self.len() >= cap {
            out = self.pop();
        }
        let at = (self.head as usize + self.len()) % N;
        self.i[at] = slot;
        self.count += 1;
        out
    }
    fn pop(&mut self) -> Option<u16> {
        if self.count == 0 {
            return None;
        }
        let at = self.head as usize;
        self.head = ((at + 1) % N) as u8;
        self.count -= 1;
        Some(core::mem::replace(&mut self.i[at], NONE))
    }
    fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        (0..self.len()).map(move |k| self.i[(self.head as usize + k) % N])
    }
}

// ---- endpoints -----------------------------------------------------------------

#[derive(Clone, Copy)]
struct Ev {
    kind: u8,
    cb: Option<EventCallback>,
    ctx: *mut c_void,
}
const NO_EV: Ev = Ev {
    kind: 0,
    cb: None,
    ctx: core::ptr::null_mut(),
};

struct Ep {
    used: bool,
    topic: u32,
    ty: u32,
    qos: QoSProfile,
    /// The deadline an event registration stated, else the QoS's.
    deadline_ms: u32,
    /// Last publish (publisher) or arrival (subscription).
    last: u32,
    deadline_total: u32,
    dead: bool,
    live_count: u32,
    matched: nros_rmw::MatchedCounter,
    matched_now: u32,
    incompat_type: u32,
    incompat_type_seen: u32,
    ev: [Ev; MAX_EV],
}
/// All zero, so the state sits in .bss, not in flash.
const ZERO_QOS: QoSProfile = QoSProfile {
    history: QoSHistoryPolicy::SystemDefault,
    reliability: QoSReliabilityPolicy::SystemDefault,
    durability: QoSDurabilityPolicy::SystemDefault,
    liveliness_kind: QoSLivelinessPolicy::None,
    depth: 0,
    deadline_ms: 0,
    lifespan_ms: 0,
    liveliness_lease_ms: 0,
    avoid_ros_namespace_conventions: false,
    tx_express: false,
};
const EP: Ep = Ep {
    used: false,
    topic: 0,
    ty: 0,
    qos: ZERO_QOS,
    deadline_ms: 0,
    last: 0,
    deadline_total: 0,
    dead: false,
    live_count: 0,
    matched: nros_rmw::MatchedCounter::new(),
    matched_now: 0,
    incompat_type: 0,
    incompat_type_seen: 0,
    ev: [NO_EV; MAX_EV],
};

struct Srv {
    used: bool,
    name: u32,
    req: Ring<SRV_DEPTH>,
}
struct Cli {
    used: bool,
    name: u32,
    seq: u32,
    reply: Ring<1>,
}

struct State {
    pool: Pool,
    pubs: [Ep; MAX_PUBS],
    subs: [Ep; MAX_SUBS],
    rings: [Ring<DEPTH>; MAX_SUBS],
    tl: [Ring<TL_DEPTH>; MAX_TL_PUBS],
    /// `tl_of[p]`: publisher p's cache, plus one; 0 for none.
    tl_of: [u8; MAX_PUBS],
    /// `link[p]` bit `q`: publisher p delivers to subscription q.
    link: [u32; MAX_PUBS],
    srvs: [Srv; MAX_SRVS],
    clis: [Cli; MAX_CLIS],
    wake: Option<(unsafe extern "C" fn(*mut c_void), *mut c_void)>,
}
// SAFETY: the raw pointers are callback contexts, only handed back to the
// callbacks they were registered with; all access is under the mutex.
unsafe impl Send for State {}

static STATE: Mutex<State> = Mutex::new(State {
    pool: Pool {
        s: [FREE_SLOT; POOL],
    },
    pubs: [EP; MAX_PUBS],
    subs: [EP; MAX_SUBS],
    rings: [Ring::NEW; MAX_SUBS],
    tl: [Ring::NEW; MAX_TL_PUBS],
    tl_of: [0; MAX_PUBS],
    link: [0; MAX_PUBS],
    srvs: [const {
        Srv {
            used: false,
            name: 0,
            req: Ring::NEW,
        }
    }; MAX_SRVS],
    clis: [const {
        Cli {
            used: false,
            name: 0,
            seq: 0,
            reply: Ring::NEW,
        }
    }; MAX_CLIS],
    wake: None,
});

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(f)
}

/// The executor's wake, read under the lock and called outside it.
fn wake() {
    if let Some((cb, ctx)) = with(|s| s.wake) {
        // SAFETY: the executor registered `cb` with `ctx`.
        unsafe { cb(ctx) };
    }
}

// ---- QoS -------------------------------------------------------------------------

/// Admit `q` against storage of depth `cap`: the system defaults resolved, a
/// depth over `cap` refused (never clamped).
// nros-qos-honours: HISTORY — KEEP_LAST rings; KEEP_ALL holds the ring's depth
// and refuses a publish into a full one (`publish_raw`).
// nros-qos-honours: DEPTH — the granted depth bounds the ring; deeper is refused.
fn grant(mut q: QoSProfile, cap: usize) -> Result<QoSProfile, TransportError> {
    if matches!(q.history, QoSHistoryPolicy::Unknown)
        || matches!(q.reliability, QoSReliabilityPolicy::Unknown)
        || matches!(q.durability, QoSDurabilityPolicy::Unknown)
        || matches!(q.liveliness_kind, QoSLivelinessPolicy::Unknown)
    {
        return Err(TransportError::IncompatibleQos(QoSPolicyMask::NONE));
    }
    if matches!(q.history, QoSHistoryPolicy::SystemDefault) {
        q.history = QoSHistoryPolicy::KeepLast;
    }
    if matches!(q.reliability, QoSReliabilityPolicy::SystemDefault) {
        q.reliability = QoSReliabilityPolicy::Reliable;
    }
    if matches!(q.durability, QoSDurabilityPolicy::SystemDefault) {
        q.durability = QoSDurabilityPolicy::Volatile;
    }
    if q.depth == 0 || matches!(q.history, QoSHistoryPolicy::KeepAll) {
        // KEEP_ALL holds as much as the storage does, and refuses past it.
        q.depth = cap as u32;
    }
    if cap == 0 || q.depth as usize > cap {
        return Err(TransportError::IncompatibleQos(QoSPolicyMask::DEPTH));
    }
    Ok(q)
}

fn dur(ms: u32) -> u64 {
    if ms == 0 { u64::MAX } else { u64::from(ms) }
}
fn strength(l: QoSLivelinessPolicy) -> u8 {
    match l {
        QoSLivelinessPolicy::ManualByTopic => 3,
        QoSLivelinessPolicy::ManualByNode => 2,
        _ => 1,
    }
}
/// ROS's request/offer rule: the publisher offers `o`, the subscription
/// requests `r`.
// nros-qos-honours: RELIABILITY — nothing is lost in the image, so both are
// served; a reliable request never matches a best-effort offer.
// nros-qos-honours: LIVELINESS_LEASE — an offered lease longer than the
// requested one never matches; `service_qos` expires a manual lease.
fn compatible(o: &QoSProfile, r: &QoSProfile) -> bool {
    // A reliable request is never served by a best-effort offer, nor a
    // transient-local request by a volatile one.
    let reliability_served = !matches!(
        (r.reliability, o.reliability),
        (
            QoSReliabilityPolicy::Reliable,
            QoSReliabilityPolicy::BestEffort
        )
    );
    let durability_served = !matches!(
        (r.durability, o.durability),
        (
            QoSDurabilityPolicy::TransientLocal,
            QoSDurabilityPolicy::Volatile
        )
    );
    reliability_served
        && durability_served
        && dur(o.deadline_ms) <= dur(r.deadline_ms)
        && strength(o.liveliness_kind) >= strength(r.liveliness_kind)
        && dur(o.liveliness_lease_ms) <= dur(r.liveliness_lease_ms)
}

// ---- matching --------------------------------------------------------------------

// nros-qos-honours: DURABILITY_VOLATILE — a volatile subscription gets only
// what is published after it matched.
// nros-qos-honours: DURABILITY_TRANSIENT_LOCAL — a late transient-local
// subscription is seeded from the publisher's cache below.
fn try_link(s: &mut State, p: usize, q: usize) {
    if !s.pubs[p].used || !s.subs[q].used || s.pubs[p].topic != s.subs[q].topic {
        return;
    }
    if s.pubs[p].ty != s.subs[q].ty {
        s.pubs[p].incompat_type += 1;
        s.subs[q].incompat_type += 1;
        return;
    }
    if !compatible(&s.pubs[p].qos, &s.subs[q].qos) {
        return;
    }
    s.link[p] |= 1 << q;
    s.pubs[p].matched_now += 1;
    s.subs[q].matched_now += 1;
    s.subs[q].live_count += 1;
    // A transient-local late joiner is seeded from the publisher's cache.
    if matches!(
        s.subs[q].qos.durability,
        QoSDurabilityPolicy::TransientLocal
    ) && s.tl_of[p] != 0
    {
        let cap = s.subs[q].qos.depth as usize;
        let cache = s.tl[s.tl_of[p] as usize - 1];
        for slot in cache.iter() {
            if let Some(pool_slot) = s.pool.s.get_mut(slot as usize) {
                pool_slot.refs = pool_slot.refs.saturating_add(1);
            }
            if let Some(out) = s.rings[q].push(cap, slot) {
                s.pool.unref(out);
            }
        }
    }
}

fn unlink_pub(s: &mut State, p: usize) {
    for q in 0..MAX_SUBS {
        if s.link[p] & (1 << q) != 0 {
            s.subs[q].matched_now -= 1;
            s.subs[q].live_count = s.subs[q].live_count.saturating_sub(1);
        }
    }
    s.link[p] = 0;
}

fn unlink_sub(s: &mut State, q: usize) {
    for p in 0..MAX_PUBS {
        if s.link[p] & (1 << q) != 0 {
            s.link[p] &= !(1 << q);
            s.pubs[p].matched_now -= 1;
        }
    }
    while let Some(slot) = s.rings[q].pop() {
        s.pool.unref(slot);
    }
}

// ---- events ------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Pay {
    Count(CountStatus),
    Matched(MatchedStatus),
    Live(LivelinessChangedStatus),
    Type(IncompatibleTypeStatus),
}

/// One event to deliver once the lock is released.
#[derive(Clone, Copy)]
struct Fire {
    kind: EventKind,
    pay: Pay,
    cb: EventCallback,
    ctx: *mut c_void,
}

/// Events found in one pass, delivered after the pass.
struct Fires {
    n: usize,
    f: [Option<Fire>; MAX_PUBS * 3 + MAX_SUBS * 4 + 1],
}
impl Fires {
    const NEW: Self = Self {
        n: 0,
        f: [None; MAX_PUBS * 3 + MAX_SUBS * 4 + 1],
    };
    fn add(&mut self, ep: &Ep, kind: EventKind, pay: Pay) {
        for e in ep.ev.iter() {
            if e.kind == kind as u8 + 1
                && let Some(cb) = e.cb
                && self.n < self.f.len()
            {
                self.f[self.n] = Some(Fire {
                    kind,
                    pay,
                    cb,
                    ctx: e.ctx,
                });
                self.n += 1;
            }
        }
    }
    fn deliver(&self) {
        for fire in self.f[..self.n].iter().flatten() {
            let ptr: *const c_void = match &fire.pay {
                Pay::Count(c) => (c as *const CountStatus).cast(),
                Pay::Matched(m) => (m as *const MatchedStatus).cast(),
                Pay::Live(l) => (l as *const LivelinessChangedStatus).cast(),
                Pay::Type(t) => (t as *const IncompatibleTypeStatus).cast(),
            };
            // SAFETY: the payload's type is the one `kind` names (the
            // EventCallback contract), and it lives across the call.
            unsafe { (fire.cb)(fire.kind, ptr, fire.ctx) };
        }
    }
}

fn add_ev(
    ep: &mut Ep,
    kind: EventKind,
    deadline_ms: u32,
    cb: EventCallback,
    ctx: *mut c_void,
) -> Result<(), TransportError> {
    if matches!(
        kind,
        EventKind::RequestedDeadlineMissed | EventKind::OfferedDeadlineMissed
    ) && deadline_ms != 0
    {
        ep.deadline_ms = deadline_ms;
    }
    for e in ep.ev.iter_mut() {
        if e.kind == 0 || e.kind == kind as u8 + 1 {
            *e = Ev {
                kind: kind as u8 + 1,
                cb: Some(cb),
                ctx,
            };
            return Ok(());
        }
    }
    Err(TransportError::BadAlloc)
}

fn pub_event(k: EventKind) -> bool {
    matches!(
        k,
        EventKind::OfferedDeadlineMissed
            | EventKind::LivelinessLost
            | EventKind::PublicationMatched
            | EventKind::PublisherIncompatibleType
    )
}
fn sub_event(k: EventKind) -> bool {
    matches!(
        k,
        EventKind::RequestedDeadlineMissed
            | EventKind::LivelinessChanged
            | EventKind::SubscriptionMatched
            | EventKind::SubscriptionIncompatibleType
    )
}

// nros-qos-honours: DEADLINE — offered and requested deadlines are checked in
// `service_qos` against the last publish or arrival.
fn deadline_of(ep: &Ep) -> u32 {
    if ep.deadline_ms != 0 {
        ep.deadline_ms
    } else {
        ep.qos.deadline_ms
    }
}

/// One pass of the timed and match-derived checks; the events to deliver.
// nros-qos-honours: LIVELINESS_AUTOMATIC — always alive in one image.
// nros-qos-honours: LIVELINESS_MANUAL_BY_TOPIC — a lease not renewed by a
// publish or an assert is lost here.
// MANUAL_BY_NODE is not advertised: a lease here belongs to one publisher, and
// serving a per-node request with a per-topic lease is the stand-in the
// QoS-mask gate exists to refuse.
fn service_qos(s: &mut State, now: u32, out: &mut Fires) {
    for p in 0..MAX_PUBS {
        if !s.pubs[p].used {
            continue;
        }
        let ep = &mut s.pubs[p];
        if let Some(m) = ep.matched.observe(ep.matched_now) {
            out.add(ep, EventKind::PublicationMatched, Pay::Matched(m));
        }
        if ep.incompat_type != ep.incompat_type_seen {
            let change = ep.incompat_type - ep.incompat_type_seen;
            ep.incompat_type_seen = ep.incompat_type;
            let st = IncompatibleTypeStatus {
                total_count: ep.incompat_type,
                total_count_change: change,
            };
            out.add(ep, EventKind::PublisherIncompatibleType, Pay::Type(st));
        }
        let dl = deadline_of(ep);
        if dl != 0 && now.wrapping_sub(ep.last) > dl {
            ep.last = now;
            ep.deadline_total += 1;
            let st = CountStatus {
                total_count: ep.deadline_total,
                total_count_change: 1,
            };
            out.add(ep, EventKind::OfferedDeadlineMissed, Pay::Count(st));
        }
        let manual = matches!(
            ep.qos.liveliness_kind,
            QoSLivelinessPolicy::ManualByTopic | QoSLivelinessPolicy::ManualByNode
        );
        if manual
            && ep.qos.liveliness_lease_ms != 0
            && !ep.dead
            && now.wrapping_sub(ep.last) > ep.qos.liveliness_lease_ms
        {
            ep.dead = true;
            let st = CountStatus {
                total_count: 1,
                total_count_change: 1,
            };
            out.add(ep, EventKind::LivelinessLost, Pay::Count(st));
            let link = s.link[p];
            for q in 0..MAX_SUBS {
                if link & (1 << q) != 0 {
                    let sub = &mut s.subs[q];
                    sub.live_count = sub.live_count.saturating_sub(1);
                    let st = LivelinessChangedStatus {
                        alive_count: sub.live_count as u16,
                        not_alive_count: 1,
                        alive_count_change: -1,
                        not_alive_count_change: 1,
                    };
                    out.add(sub, EventKind::LivelinessChanged, Pay::Live(st));
                }
            }
        }
    }
    for ep in s.subs.iter_mut().filter(|e| e.used) {
        if let Some(m) = ep.matched.observe(ep.matched_now) {
            out.add(ep, EventKind::SubscriptionMatched, Pay::Matched(m));
        }
        if ep.incompat_type != ep.incompat_type_seen {
            let change = ep.incompat_type - ep.incompat_type_seen;
            ep.incompat_type_seen = ep.incompat_type;
            let st = IncompatibleTypeStatus {
                total_count: ep.incompat_type,
                total_count_change: change,
            };
            out.add(ep, EventKind::SubscriptionIncompatibleType, Pay::Type(st));
        }
        let dl = deadline_of(ep);
        if dl != 0 && now.wrapping_sub(ep.last) > dl {
            ep.last = now;
            ep.deadline_total += 1;
            let st = CountStatus {
                total_count: ep.deadline_total,
                total_count_change: 1,
            };
            out.add(ep, EventKind::RequestedDeadlineMissed, Pay::Count(st));
        }
    }
}

// ---- backend types -------------------------------------------------------------------

/// The backend.
#[derive(Default)]
pub struct LocalRmw;
/// The one session: every endpoint of the image.
pub struct LocalSession;
/// A publisher (its slot in the table).
pub struct LocalPublisher(u8);
/// A subscription (its slot in the table).
pub struct LocalSubscription(u8);
/// A service server (its slot in the table).
pub struct LocalService(u8);
/// A service client (its slot in the table).
pub struct LocalClient(u8);

impl Rmw for LocalRmw {
    type Session = LocalSession;
    type Error = TransportError;
    fn open(self, _config: &RmwConfig) -> Result<LocalSession, TransportError> {
        Ok(LocalSession)
    }
}

fn free_slot<T>(v: &[T], used: impl Fn(&T) -> bool) -> Result<usize, TransportError> {
    v.iter()
        .position(|e| !used(e))
        .ok_or(TransportError::BadAlloc)
}

impl Session for LocalSession {
    type Error = TransportError;
    type PublisherHandle = LocalPublisher;
    type SubscriptionHandle = LocalSubscription;
    type ServiceHandle = LocalService;
    type ClientHandle = LocalClient;
    const IMPLEMENTATION_IDENTIFIER: Option<&'static str> = Some("local");

    fn create_publisher(
        &mut self,
        topic: &TopicInfo,
        qos: QoSProfile,
    ) -> Result<LocalPublisher, TransportError> {
        let tl = matches!(qos.durability, QoSDurabilityPolicy::TransientLocal);
        // A publisher holds no ring, so a volatile one's depth bounds nothing
        // here and any depth is granted (GitHub #7833: the runtime's
        // `/parameter_events` asks KEEP_LAST(1000)). Only a transient-local
        // one keeps a cache, whose depth its QoS may not exceed.
        let q = grant(qos, if tl { TL_DEPTH } else { u32::MAX as usize })?;
        let now = now_ms();
        with(|s| {
            let p = free_slot(&s.pubs, |e| e.used)?;
            if tl {
                let t = (0..MAX_TL_PUBS)
                    .find(|t| !s.tl_of.contains(&(*t as u8 + 1)))
                    .ok_or(TransportError::BadAlloc)?;
                s.tl_of[p] = t as u8 + 1;
                s.tl[t] = Ring::NEW;
            }
            s.pubs[p] = Ep {
                used: true,
                topic: fnv(topic.name),
                ty: fnv(topic.type_name),
                qos: q,
                last: now,
                ..EP
            };
            for q in 0..MAX_SUBS {
                try_link(s, p, q);
            }
            Ok(LocalPublisher(p as u8))
        })
    }

    fn create_subscription(
        &mut self,
        topic: &TopicInfo,
        qos: QoSProfile,
    ) -> Result<LocalSubscription, TransportError> {
        let q = grant(qos, DEPTH)?;
        let now = now_ms();
        with(|s| {
            let i = free_slot(&s.subs, |e| e.used)?;
            s.subs[i] = Ep {
                used: true,
                topic: fnv(topic.name),
                ty: fnv(topic.type_name),
                qos: q,
                last: now,
                ..EP
            };
            s.rings[i] = Ring::NEW;
            for p in 0..MAX_PUBS {
                try_link(s, p, i);
            }
            Ok(LocalSubscription(i as u8))
        })
    }

    fn create_service(
        &mut self,
        service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<LocalService, TransportError> {
        with(|s| {
            let i = free_slot(&s.srvs, |e| e.used)?;
            s.srvs[i] = Srv {
                used: true,
                name: fnv(service.name),
                req: Ring::NEW,
            };
            Ok(LocalService(i as u8))
        })
    }

    fn create_client(
        &mut self,
        service: &ServiceInfo,
        _qos: QoSProfile,
    ) -> Result<LocalClient, TransportError> {
        with(|s| {
            let i = free_slot(&s.clis, |e| e.used)?;
            s.clis[i] = Cli {
                used: true,
                name: fnv(service.name),
                seq: 0,
                reply: Ring::NEW,
            };
            Ok(LocalClient(i as u8))
        })
    }

    fn close(&mut self) -> Result<(), TransportError> {
        Ok(())
    }

    fn drive_io(&mut self, _timeout_ms: i32) -> Result<(), TransportError> {
        let mut fires = Fires::NEW;
        let now = now_ms();
        with(|s| service_qos(s, now, &mut fires));
        fires.deliver();
        Ok(())
    }

    fn supported_qos_policies(&self) -> QoSPolicyMask {
        // Each bit is claimed where it is honoured (`nros-qos-honours:`).
        QoSPolicyMask::RELIABILITY
            | QoSPolicyMask::DURABILITY_VOLATILE
            | QoSPolicyMask::DURABILITY_TRANSIENT_LOCAL
            | QoSPolicyMask::HISTORY
            | QoSPolicyMask::DEPTH
            | QoSPolicyMask::DEADLINE
            | QoSPolicyMask::LIFESPAN
            | QoSPolicyMask::LIVELINESS_AUTOMATIC
            | QoSPolicyMask::LIVELINESS_MANUAL_BY_TOPIC
            | QoSPolicyMask::LIVELINESS_LEASE
    }

    fn next_deadline_ms(&self) -> Option<u32> {
        let now = now_ms();
        with(|s| {
            let mut best: Option<u32> = None;
            for ep in s.pubs.iter().chain(s.subs.iter()).filter(|e| e.used) {
                for w in [deadline_of(ep), ep.qos.liveliness_lease_ms] {
                    if w != 0 {
                        let left = w.saturating_sub(now.wrapping_sub(ep.last));
                        best = Some(best.map_or(left, |b| b.min(left)));
                    }
                }
            }
            best
        })
    }

    unsafe fn set_wake_callback(
        &mut self,
        cb: Option<unsafe extern "C" fn(*mut c_void)>,
        ctx: *mut c_void,
    ) {
        with(|s| s.wake = cb.map(|c| (c, ctx)));
    }

    /// Every arrival is a publish or a send in this image, and each calls the
    /// wake callback.
    fn supports_wake_callback(&self) -> bool {
        true
    }

    fn event_type_is_supported(kind: EventKind) -> bool {
        pub_event(kind) || sub_event(kind)
    }

    fn count_publishers(&mut self, topic_name: &str) -> Result<usize, TransportError> {
        let h = fnv(topic_name);
        Ok(with(|s| {
            s.pubs.iter().filter(|e| e.used && e.topic == h).count()
        }))
    }
    fn count_subscribers(&mut self, topic_name: &str) -> Result<usize, TransportError> {
        let h = fnv(topic_name);
        Ok(with(|s| {
            s.subs.iter().filter(|e| e.used && e.topic == h).count()
        }))
    }
}

/// Whether a KEEP_ALL publisher would overrun a matched subscriber's ring.
fn keep_all_blocked(s: &State, p: usize) -> bool {
    let link = s.link[p];
    matches!(s.pubs[p].qos.history, QoSHistoryPolicy::KeepAll)
        && (0..MAX_SUBS)
            .any(|q| link & (1 << q) != 0 && s.rings[q].len() >= s.subs[q].qos.depth as usize)
}

/// The references a sample from publisher `p` takes: one per matched
/// subscriber ring, plus one for its transient-local history.
fn refs_of(s: &State, p: usize) -> u8 {
    (s.link[p].count_ones() + u32::from(s.tl_of[p] != 0)) as u8
}

/// Hand pool slot `slot`, already holding the sample and its references, to
/// publisher `p`'s transient-local history and every matched ring, and mark
/// the publisher alive. Rings and the history that overflow release the
/// sample they push out.
fn fan_out(s: &mut State, p: usize, slot: u16, now: u32) {
    let link = s.link[p];
    let t = s.tl_of[p];
    if t != 0 {
        let cap = s.pubs[p].qos.depth as usize;
        if let Some(out) = s.tl[t as usize - 1].push(cap, slot) {
            s.pool.unref(out);
        }
    }
    for q in 0..MAX_SUBS {
        if link & (1 << q) != 0 {
            let cap = s.subs[q].qos.depth as usize;
            if let Some(out) = s.rings[q].push(cap, slot) {
                s.pool.unref(out);
            }
            s.subs[q].last = now;
        }
    }
}

/// Mark publisher `p` as having published at `now`.
fn mark_published(s: &mut State, p: usize, now: u32) {
    let ep = &mut s.pubs[p];
    ep.last = now;
    ep.dead = false;
}

impl Publisher for LocalPublisher {
    type Error = TransportError;
    fn publish_raw(&self, data: &[u8]) -> Result<(), TransportError> {
        let p = self.0 as usize;
        let now = now_ms();
        with(|s| {
            if keep_all_blocked(s, p) {
                return Err(TransportError::WouldBlock);
            }
            let refs = refs_of(s, p);
            if refs > 0 {
                let slot = s.pool.put(data, now, 0, refs)?;
                fan_out(s, p, slot, now);
            }
            // Unmatched: nothing holds the sample, so nothing is copied and
            // its size refuses nothing. Deliberate, not an oversight to
            // "fix" back (GitHub #7833): this backend has no wire, so every
            // subscriber it could ever deliver to is in this image, which
            // makes it a contract row, and that row's type bound sizes the
            // slot. The runtime's own writers (`/rosout`, `/parameter_events`,
            // `~/transition_event`) publish messages wider than any app row;
            // refusing them here, where nobody listens, broke every image
            // that kept the stock node interfaces. A MATCHED publish still
            // checks the slot (`Pool::put`) and is refused when too wide.
            mark_published(s, p, now);
            Ok(())
        })?;
        wake();
        Ok(())
    }

    // GitHub #7832 -- the trait's default stages the whole message in a
    // 4 KiB array on the caller's stack, which puts this backend's publish
    // over the embedded frame cap. Here the sample streams straight into a
    // pool slot: the slot is reserved (one reference, held by this call) and
    // filled through a small chunk buffer, each chunk copied in under the
    // lock, so no user callback ever runs with the lock held. The slot then
    // takes the publisher's references, or is released when nothing matches.
    // An unmatched publish keeps nothing and so, as `publish_raw`'s, refuses
    // no size: its stream is drained through the chunk buffer and dropped.
    unsafe fn publish_streamed(
        &self,
        size_cb: unsafe extern "C" fn(out_total_len: *mut usize, user_ctx: *mut c_void),
        chunk_cb: unsafe extern "C" fn(
            out_buf: *mut u8,
            cap: usize,
            out_written: *mut usize,
            user_ctx: *mut c_void,
        ),
        user_ctx: *mut c_void,
    ) -> Result<(), TransportError> {
        const CHUNK: usize = 256;
        let p = self.0 as usize;
        let mut total = 0usize;
        // SAFETY: the caller's contract: `size_cb` writes one `usize`.
        unsafe { size_cb(&mut total, user_ctx) };
        let matched = with(|s| refs_of(s, p) > 0);
        if matched && total > SLOT_BYTES {
            return Err(TransportError::MessageTooLarge);
        }
        let slot = if matched {
            Some(with(|s| s.pool.put(&[], 0, 0, 1))?)
        } else {
            None
        };
        let mut chunk = [0u8; CHUNK];
        let mut at = 0usize;
        while at < total {
            let want = (total - at).min(CHUNK);
            let mut n = 0usize;
            // SAFETY: `chunk` has `want` writable bytes; the caller's
            // contract bounds the write by `cap` and reports it in `n`.
            unsafe { chunk_cb(chunk.as_mut_ptr(), want, &mut n, user_ctx) };
            if n == 0 || n > want {
                // An early end (or an overrun claim) is a malformed stream,
                // reported as the trait's default reports it.
                if let Some(slot) = slot {
                    with(|s| s.pool.unref(slot));
                }
                return Err(TransportError::BufferTooSmall);
            }
            if let Some(slot) = slot {
                with(|s| s.pool.s[slot as usize].buf[at..at + n].copy_from_slice(&chunk[..n]));
            }
            at += n;
        }
        let now = now_ms();
        with(|s| {
            let Some(slot) = slot else {
                mark_published(s, p, now);
                return Ok(());
            };
            if keep_all_blocked(s, p) {
                s.pool.unref(slot);
                return Err(TransportError::WouldBlock);
            }
            let refs = refs_of(s, p);
            let sl = &mut s.pool.s[slot as usize];
            sl.len = total as u16;
            sl.t = now;
            // This call's reservation becomes the publisher's references;
            // with none (the last subscriber went away meanwhile), the slot
            // is free again.
            sl.refs = refs;
            if refs > 0 {
                fan_out(s, p, slot, now);
            }
            mark_published(s, p, now);
            Ok(())
        })?;
        wake();
        Ok(())
    }
    fn buffer_error(&self) -> TransportError {
        TransportError::BufferTooSmall
    }
    fn serialization_error(&self) -> TransportError {
        TransportError::SerializationError
    }
    fn supports_event(&self, kind: EventKind) -> bool {
        pub_event(kind)
    }
    unsafe fn register_event_callback(
        &mut self,
        kind: EventKind,
        deadline_ms: u32,
        cb: EventCallback,
        ctx: *mut c_void,
    ) -> Result<(), TransportError> {
        if !pub_event(kind) {
            return Err(TransportError::Unsupported);
        }
        with(|s| add_ev(&mut s.pubs[self.0 as usize], kind, deadline_ms, cb, ctx))
    }
    fn assert_liveliness(&self) -> Result<(), TransportError> {
        let now = now_ms();
        with(|s| {
            let ep = &mut s.pubs[self.0 as usize];
            ep.last = now;
            ep.dead = false;
        });
        Ok(())
    }
    fn count_matched_subscriptions(&self) -> Result<usize, TransportError> {
        Ok(with(|s| s.pubs[self.0 as usize].matched_now as usize))
    }
    fn actual_qos(&self) -> QoSProfile {
        with(|s| s.pubs[self.0 as usize].qos)
    }
}
impl Drop for LocalPublisher {
    fn drop(&mut self) {
        let p = self.0 as usize;
        with(|s| {
            unlink_pub(s, p);
            s.pubs[p].used = false;
            let t = s.tl_of[p];
            if t != 0 {
                while let Some(slot) = s.tl[t as usize - 1].pop() {
                    s.pool.unref(slot);
                }
            }
            s.tl_of[p] = 0;
        });
    }
}

impl LocalSubscription {
    /// The next live sample's slot, its reference handed to the caller;
    /// expired samples (lifespan) are dropped on the way.
    // nros-qos-honours: LIFESPAN — a sample older than the lifespan is dropped
    // at take.
    fn next(&self) -> Option<u16> {
        let i = self.0 as usize;
        let now = now_ms();
        with(|s| {
            let life = s.subs[i].qos.lifespan_ms;
            while let Some(slot) = s.rings[i].pop() {
                let t = s.pool.s[slot as usize].t;
                if life != 0 && now.wrapping_sub(t) > life {
                    s.pool.unref(slot);
                    continue;
                }
                return Some(slot);
            }
            None
        })
    }
}

/// The bytes of a slot the caller holds a reference to. The pool is static and
/// a slot is only rewritten while free (`Pool::put`), so a held slot's bytes
/// stay valid after the lock is released, until the reference is dropped.
fn held(slot: u16) -> &'static [u8] {
    with(|s| {
        let sl = &s.pool.s[slot as usize];
        // SAFETY: as above. The pool lives in a `static`, so the pointer is
        // valid for `'static`, and no writer touches a slot with references.
        unsafe { core::slice::from_raw_parts(sl.buf.as_ptr(), sl.len as usize) }
    })
}

impl Subscription for LocalSubscription {
    type Error = TransportError;
    fn has_data(&self) -> bool {
        with(|s| s.rings[self.0 as usize].len() != 0)
    }
    fn take_serialized(&mut self, buf: &mut [u8]) -> Result<Option<usize>, TransportError> {
        let Some(slot) = self.next() else {
            return Ok(None);
        };
        let data = held(slot);
        let n = data.len();
        let r = if n > buf.len() {
            Err(TransportError::BufferTooSmall)
        } else {
            buf[..n].copy_from_slice(data);
            Ok(Some(n))
        };
        with(|s| s.pool.unref(slot));
        r
    }
    fn supports_process_in_place(&self) -> bool {
        true
    }
    fn process_raw_in_place(&mut self, f: impl FnOnce(&[u8])) -> Result<bool, TransportError> {
        let Some(slot) = self.next() else {
            return Ok(false);
        };
        // The caller's closure runs outside the lock, on the held slot.
        f(held(slot));
        with(|s| s.pool.unref(slot));
        Ok(true)
    }
    fn deserialization_error(&self) -> TransportError {
        TransportError::DeserializationError
    }
    fn supports_event(&self, kind: EventKind) -> bool {
        sub_event(kind)
    }
    unsafe fn register_event_callback(
        &mut self,
        kind: EventKind,
        deadline_ms: u32,
        cb: EventCallback,
        ctx: *mut c_void,
    ) -> Result<(), TransportError> {
        if !sub_event(kind) {
            return Err(TransportError::Unsupported);
        }
        with(|s| add_ev(&mut s.subs[self.0 as usize], kind, deadline_ms, cb, ctx))
    }
    fn actual_qos(&self) -> QoSProfile {
        with(|s| s.subs[self.0 as usize].qos)
    }
    fn count_matched_publishers(&self) -> Result<usize, TransportError> {
        Ok(with(|s| s.subs[self.0 as usize].matched_now as usize))
    }
}
impl Drop for LocalSubscription {
    fn drop(&mut self) {
        let q = self.0 as usize;
        with(|s| {
            unlink_sub(s, q);
            s.subs[q].used = false;
        });
    }
}

impl ServiceTrait for LocalService {
    type Error = TransportError;
    fn has_request(&self) -> bool {
        with(|s| s.srvs[self.0 as usize].req.len() != 0)
    }
    fn take_request<'a>(
        &mut self,
        buf: &'a mut [u8],
    ) -> Result<Option<ServiceRequest<'a>>, TransportError> {
        let Some(slot) = with(|s| s.srvs[self.0 as usize].req.pop()) else {
            return Ok(None);
        };
        let (client, seq) = with(|s| (s.pool.s[slot as usize].t, s.pool.s[slot as usize].tag));
        let data = held(slot);
        let n = data.len();
        let r = if n > buf.len() {
            Err(TransportError::BufferTooSmall)
        } else {
            buf[..n].copy_from_slice(data);
            // The sequence number carries the client's slot in its high half.
            let sequence_number = (i64::from(client) << 32) | i64::from(seq);
            Ok(Some(ServiceRequest {
                data: &buf[..n],
                sequence_number,
            }))
        };
        with(|s| s.pool.unref(slot));
        r
    }
    fn send_response(&mut self, sequence_number: i64, data: &[u8]) -> Result<(), TransportError> {
        let c = (sequence_number >> 32) as usize;
        with(|s| {
            if !s.clis.get(c).is_some_and(|c| c.used) {
                return Err(TransportError::ServiceReplyFailed);
            }
            let slot = s.pool.put(data, 0, sequence_number as u32, 1)?;
            if let Some(out) = s.clis[c].reply.push(1, slot) {
                s.pool.unref(out);
            }
            Ok(())
        })?;
        wake();
        Ok(())
    }
}
impl Drop for LocalService {
    fn drop(&mut self) {
        with(|s| {
            let v = &mut s.srvs[self.0 as usize];
            v.used = false;
            while let Some(slot) = v.req.pop() {
                s.pool.unref(slot);
            }
        });
    }
}

impl ClientTrait for LocalClient {
    type Error = TransportError;
    fn send_request_raw(&mut self, request: &[u8]) -> Result<i64, TransportError> {
        let c = self.0 as usize;
        let seq = with(|s| {
            let name = s.clis[c].name;
            let srv = s
                .srvs
                .iter()
                .position(|v| v.used && v.name == name)
                .ok_or(TransportError::ServiceRequestFailed)?;
            if s.srvs[srv].req.len() >= SRV_DEPTH {
                return Err(TransportError::WouldBlock);
            }
            s.clis[c].seq = s.clis[c].seq.wrapping_add(1);
            let seq = s.clis[c].seq;
            let slot = s.pool.put(request, c as u32, seq, 1)?;
            s.srvs[srv].req.push(SRV_DEPTH, slot);
            Ok(seq)
        })?;
        wake();
        Ok(i64::from(seq))
    }
    fn take_response_raw(
        &mut self,
        reply_buf: &mut [u8],
    ) -> Result<Option<(usize, i64)>, TransportError> {
        let Some(slot) = with(|s| s.clis[self.0 as usize].reply.pop()) else {
            return Ok(None);
        };
        let seq = with(|s| s.pool.s[slot as usize].tag);
        let data = held(slot);
        let n = data.len();
        let r = if n > reply_buf.len() {
            Err(TransportError::BufferTooSmall)
        } else {
            reply_buf[..n].copy_from_slice(data);
            Ok(Some((n, i64::from(seq))))
        };
        with(|s| s.pool.unref(slot));
        r
    }
    fn service_is_ready(&self) -> Result<bool, TransportError> {
        let c = self.0 as usize;
        Ok(with(|s| {
            let name = s.clis[c].name;
            s.srvs.iter().any(|v| v.used && v.name == name)
        }))
    }
}
impl Drop for LocalClient {
    fn drop(&mut self) {
        with(|s| {
            let v = &mut s.clis[self.0 as usize];
            v.used = false;
            while let Some(slot) = v.reply.pop() {
                s.pool.unref(slot);
            }
        });
    }
}

/// Failure to register `local`: the runtime's return code.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct RegisterError(pub NrosRmwRet);

/// Register the backend under the name `local`.
pub fn register() -> Result<(), RegisterError> {
    // SAFETY: a NUL-terminated literal; the adapter's vtable is a promoted const.
    let rc = unsafe { RustBackendAdapter::<LocalRmw>::register_named(c"local".as_ptr()) };
    if rc == NROS_RMW_RET_OK {
        Ok(())
    } else {
        Err(RegisterError(rc))
    }
}
