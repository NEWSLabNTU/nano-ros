//! E2E companion frames: end-to-end protection for messages a stock ROS 2
//! publisher sends, verified by the receiving nano-ros transport.
//!
//! A stock ROS 2 node carries no nano-ros E2E header. A library preloaded
//! into it publishes, for every message of a protected topic `T`, one
//! `std_msgs/msg/UInt8MultiArray` on [`TOPIC_PREFIX`] + `T` whose `data` is a
//! [`HEADER_LEN`]-byte header followed by the message's CDR payload:
//!
//! | Offset | Field       | Type    | Meaning                                                      |
//! | -----: | :---------- | :------ | :----------------------------------------------------------- |
//! |      0 | `data_id`   | u16, BE | The interface's Data ID                                      |
//! |      2 | `counter`   | u8      | Per companion publisher: from 0, +1 a frame, 255 wraps to 0  |
//! |      3 | `length`    | u32, BE | Payload bytes after the header                               |
//! |      7 | `timestamp` | u64, BE | `CLOCK_REALTIME` at publish, ns since the Unix epoch         |
//! |     15 | `crc`       | u32, BE | CRC-32/ISO-HDLC over bytes 0..15, then the payload           |
//! |     19 | `payload`   | bytes   | The message as `rmw_serialize` emits it, encapsulation first |
//!
//! This module checks one frame and tracks the counter of one subscription.
//! It does no I/O and allocates nothing. Unlike nano-ros's own frames, the
//! Data ID is a field on the wire (covered by the CRC), so a frame meant for
//! another interface is told apart from a corrupted one.
// GitHub #7325. Same CRC, freshness floor and lateness rule as nano-ros's own
// frames (`crate::safety`), so the two report one vocabulary.

use crate::{
    PUBLISHER_GID_SIZE,
    safety::{
        CRC32_INIT, IntegrityStatus, crc32_finish, crc32_update, frame_age_ms, stamp_ahead_ms,
    },
};

/// The prefix of a companion topic: the companion of `/a/b` is `/si/e2e/a/b`.
pub const TOPIC_PREFIX: &str = "/si/e2e";

pub use crate::companion_layout::{
    HEADER_LEN, RECEIVE_OVERHEAD_BYTES, TYPE_NAME, UINT8_MULTI_ARRAY_PREFIX,
};

/// The header bytes the CRC covers before the payload: all but the CRC.
const CRC_COVERED_HEADER: usize = 15;

/// The widest counter gap the 8-bit counter alone tells apart from a frame
/// from the past: a counter up to this many past the expected one means the
/// frames between were lost. Further on, the counter cannot tell a jump from
/// an old frame (repeated or reordered), and the frame's timestamp decides:
/// see [`CompanionVerifier::verify`].
const MAX_GAP: u8 = 127;

/// A companion frame's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// The Data ID of the interface the sender meant.
    pub data_id: u16,
    /// The sender's counter.
    pub counter: u8,
    /// Payload bytes, as the sender declared them.
    pub length: u32,
    /// The sender's wall clock at publish, ns since the Unix epoch.
    pub timestamp_ns: u64,
    /// The CRC the sender computed.
    pub crc: u32,
}

impl Header {
    fn decode(b: &[u8; HEADER_LEN]) -> Self {
        Self {
            data_id: u16::from_be_bytes([b[0], b[1]]),
            counter: b[2],
            length: u32::from_be_bytes([b[3], b[4], b[5], b[6]]),
            timestamp_ns: u64::from_be_bytes([b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14]]),
            crc: u32::from_be_bytes([b[15], b[16], b[17], b[18]]),
        }
    }

    /// The header's bytes as they go on the wire.
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..2].copy_from_slice(&self.data_id.to_be_bytes());
        out[2] = self.counter;
        out[3..7].copy_from_slice(&self.length.to_be_bytes());
        out[7..15].copy_from_slice(&self.timestamp_ns.to_be_bytes());
        out[15..19].copy_from_slice(&self.crc.to_be_bytes());
        out
    }

    /// The header a sender puts before `payload`, its length and CRC
    /// computed. `None` for a payload longer than `u32::MAX` bytes.
    pub fn for_payload(
        data_id: u16,
        counter: u8,
        timestamp_ns: u64,
        payload: &[u8],
    ) -> Option<Self> {
        let mut h = Self {
            data_id,
            counter,
            length: u32::try_from(payload.len()).ok()?,
            timestamp_ns,
            crc: 0,
        };
        let covered = h.encode();
        h.crc = crc32_finish(crc32_update(
            crc32_update(CRC32_INIT, &covered[..CRC_COVERED_HEADER]),
            payload,
        ));
        Some(h)
    }
}

/// Why a received frame has no message to deliver. Such a frame does not move
/// the subscription's counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameFault {
    /// Shorter than the header.
    ShortHeader {
        /// Bytes received.
        received: usize,
    },
    /// The payload is not as long as the header declares: cut, or with bytes
    /// in excess.
    LengthMismatch {
        /// Payload bytes the header declares.
        declared: u32,
        /// Payload bytes received.
        received: usize,
    },
    /// The CRC does not match the header and payload: corrupted in transit.
    CrcMismatch,
    /// An intact frame for another interface: its Data ID is not the one this
    /// subscription expects.
    WrongDataId {
        /// The Data ID the frame carries.
        carried: u16,
        /// The Data ID the subscription expects.
        expected: u16,
    },
}

/// Parse `frame` and check its length and CRC; the header and payload on
/// success. The checks run in this order and the first failure is reported:
/// a frame shorter than the header, a payload of another length than declared,
/// then a CRC that does not match.
pub fn parse(frame: &[u8]) -> Result<(Header, &[u8]), FrameFault> {
    let Some((head, payload)) = frame.split_first_chunk::<HEADER_LEN>() else {
        return Err(FrameFault::ShortHeader {
            received: frame.len(),
        });
    };
    let h = Header::decode(head);
    if usize::try_from(h.length).ok() != Some(payload.len()) {
        return Err(FrameFault::LengthMismatch {
            declared: h.length,
            received: payload.len(),
        });
    }
    let computed = crc32_finish(crc32_update(
        crc32_update(CRC32_INIT, &head[..CRC_COVERED_HEADER]),
        payload,
    ));
    if computed != h.crc {
        return Err(FrameFault::CrcMismatch);
    }
    Ok((h, payload))
}

/// One subscription's view of its companion frames: the Data ID it expects,
/// the publisher it follows and the counter it expects next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompanionVerifier {
    data_id: u16,
    source: Option<[u8; PUBLISHER_GID_SIZE]>,
    expected: Option<u8>,
    /// The latest timestamp of the frames taken that were not stamped too far
    /// ahead (a high-water mark), to tell a long outage from
    /// an old frame when the counter cannot.
    last_stamp_ns: u64,
}

impl CompanionVerifier {
    /// A verifier for frames of Data ID `data_id` that has seen no frame.
    pub const fn new(data_id: u16) -> Self {
        Self {
            data_id,
            source: None,
            expected: None,
            last_stamp_ns: 0,
        }
    }

    /// The Data ID this verifier expects.
    pub const fn data_id(&self) -> u16 {
        self.data_id
    }

    /// Verify one received frame.
    ///
    /// `source` is the companion publisher's GID, `None` when the backend
    /// reports none. `now_ns` is the receiver's wall clock (ns since the Unix
    /// epoch, `0` when it has none). `max_latency_ms` is the bound the
    /// subscription states.
    ///
    /// A frame with a message returns its payload (the CDR the original
    /// publisher serialised) and an [`IntegrityStatus`]: `crc_valid` is
    /// `Some(true)`; `gap` counts the frames lost before it; `duplicate` is set
    /// for a frame that is not past the last one (repeated or reordered);
    /// `publisher_changed` for the first frame of another publisher (the
    /// counter starts again from it, with no loss counted); `age_ms` and
    /// `late` as for nano-ros's own frames, so a frame whose age cannot be
    /// judged is late under a bound. A frame with no message returns its
    /// [`FrameFault`] and leaves the counter where it was.
    ///
    /// The 8-bit counter alone tells a loss of up to 127 frames from an old
    /// frame. A counter 128 to 255 past the expected one is either a frame
    /// from the past or the first frame after an outage of 128 or more. The
    /// frame's timestamp (covered by the CRC) breaks that tie: a frame stamped
    /// strictly later than every frame taken so far (of those not stamped
    /// further ahead of the receiver than the tolerance; a late frame counts),
    /// and not
    /// itself stamped that far ahead, is taken as a re-sync, with
    /// `gap` set to the fewest frames that can have been lost (the counter
    /// cannot count whole wraps) and the counter following it; any other is a
    /// duplicate and leaves the counter where it was. The timestamp decides
    /// nothing else: a frame the counter alone takes is taken whatever its
    /// stamp, and a re-synced frame is judged for age and lateness like any
    /// other. So a sender whose clock steps back during an outage, or that
    /// stamps 0, reads as duplicate until its counter is back within 127 of
    /// the expected one, as it would with no tiebreak. The first frame of
    /// another publisher starts the mark again from its own stamp, as it starts
    /// the counter again. A clock step costs only
    /// that slower recovery: the mark is never lowered, so a replay of any frame
    /// taken, from before a step or after, never re-syncs.
    pub fn verify<'a>(
        &mut self,
        frame: &'a [u8],
        source: Option<[u8; PUBLISHER_GID_SIZE]>,
        now_ns: i64,
        max_latency_ms: Option<u32>,
    ) -> Result<(&'a [u8], IntegrityStatus), FrameFault> {
        let (h, payload) = parse(frame)?;
        if h.data_id != self.data_id {
            return Err(FrameFault::WrongDataId {
                carried: h.data_id,
                expected: self.data_id,
            });
        }
        let changed = self.expected.is_some()
            && matches!((source, self.source), (Some(n), Some(o)) if n != o);
        if source.is_some() {
            self.source = source;
        }
        // The freshness checks first: a stamp further ahead of the receiver's
        // clock than the tolerance has no judgeable age, and is never trusted
        // to break a tie or to become the stamp a re-sync must beat.
        let stamp = i64::try_from(h.timestamp_ns).unwrap_or(i64::MAX);
        let judged = IntegrityStatus {
            gap: 0,
            duplicate: false,
            crc_valid: Some(true),
            publisher_changed: changed,
            age_ms: frame_age_ms(stamp, now_ns),
            ahead_ms: stamp_ahead_ms(stamp, now_ns),
            late: false,
        }
        .judged_against(max_latency_ms);
        let stamp_trusted = !(judged.ahead_ms > 0 && judged.age_ms.is_none());
        let (gap, duplicate) = match self.expected.filter(|_| !changed) {
            None => {
                self.expected = Some(h.counter.wrapping_add(1));
                (0, false)
            }
            Some(expected) => match h.counter.wrapping_sub(expected) {
                0 => {
                    self.expected = Some(h.counter.wrapping_add(1));
                    (0, false)
                }
                missing @ 1..=MAX_GAP => {
                    self.expected = Some(h.counter.wrapping_add(1));
                    (i64::from(missing), false)
                }
                // GitHub #7611 -- past the window, a frame stamped after the
                // last one taken is the first after a long outage: re-sync on
                // it rather than read every frame as duplicate until the
                // counter wraps back.
                missing if stamp_trusted && h.timestamp_ns > self.last_stamp_ns => {
                    self.expected = Some(h.counter.wrapping_add(1));
                    (i64::from(missing), false)
                }
                _ => (0, true),
            },
        };
        let status = IntegrityStatus {
            gap,
            duplicate,
            ..judged
        };
        // Only a frame taken whose stamp is not too far ahead moves the stamp a
        // re-sync must beat: a refused, duplicate or far-ahead frame could
        // otherwise pin it in the future and block every genuine re-sync. A
        // late frame does move it (its stamp is in the past, and the max keeps
        // it from lowering the mark): were it left out, a sender whose every
        // frame is late would leave the mark at 0 and let any replay re-sync.
        // A high-water mark, never lowered: the stamp is the sender's
        // wall clock, which can step back, and a lowered mark would let a
        // replay of a frame from before the step re-sync.
        // Another publisher starts its own clock as well as its own counter:
        // the mark starts again from it, as on the first frame, so a sender
        // restarted with its clock stepped back is not held behind its
        // predecessor's stamps.
        if changed {
            self.last_stamp_ns = 0;
        }
        if !duplicate && stamp_trusted {
            self.last_stamp_ns = self.last_stamp_ns.max(h.timestamp_ns);
        }
        Ok((payload, status))
    }
}

/// The receive buffer a companion subscription needs for messages of at most
/// `payload_bound` bytes: the `UInt8MultiArray` wrapper, the frame header and
/// the payload.
pub const fn receive_bytes(payload_bound: usize) -> usize {
    payload_bound + RECEIVE_OVERHEAD_BYTES
}

/// One companion publisher's side: the Data ID its frames carry and the
/// counter its next frame carries (from 0, +1 a frame, 255 wraps to 0).
// GitHub #7382 -- the sending half of the same frame format, so a nano-ros
// publisher's frames are exactly what `CompanionVerifier` and play_launch's
// receiver check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompanionSender {
    data_id: u16,
    counter: u8,
}

impl CompanionSender {
    /// A sender of frames of Data ID `data_id` that has sent none.
    pub const fn new(data_id: u16) -> Self {
        Self {
            data_id,
            counter: 0,
        }
    }

    /// The Data ID this sender's frames carry.
    pub const fn data_id(&self) -> u16 {
        self.data_id
    }

    /// The counter the next frame carries.
    pub const fn counter(&self) -> u8 {
        self.counter
    }

    /// Write the companion message for `payload` into `out`: the
    /// `std_msgs/msg/UInt8MultiArray` CDR (little-endian, empty layout) whose
    /// `data` is the frame, the header then `payload`. `timestamp_ns` is the
    /// sender's wall clock (ns since the Unix epoch). Returns the bytes
    /// written, [`message_bytes`]`(payload.len())`, and advances the counter;
    /// `None`, with the counter unchanged, when `out` is too small or the
    /// payload too long for the header's length field.
    pub fn write_message(
        &mut self,
        timestamp_ns: u64,
        payload: &[u8],
        out: &mut [u8],
    ) -> Option<usize> {
        let header = Header::for_payload(self.data_id, self.counter, timestamp_ns, payload)?;
        let frame_len = HEADER_LEN.checked_add(payload.len())?;
        let total = message_bytes(payload.len());
        let out = out.get_mut(..total)?;
        // Encapsulation (CDR little-endian), `layout.dim` empty,
        // `layout.data_offset` 0, then the length of `data`.
        out[0..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x00]);
        out[4..12].fill(0);
        out[12..16].copy_from_slice(&u32::try_from(frame_len).ok()?.to_le_bytes());
        let data = &mut out[UINT8_MULTI_ARRAY_PREFIX..];
        data[..HEADER_LEN].copy_from_slice(&header.encode());
        data[HEADER_LEN..].copy_from_slice(payload);
        self.counter = self.counter.wrapping_add(1);
        Some(total)
    }
}

/// Bytes of the companion message a sender writes for a payload of
/// `payload_len` bytes: the `UInt8MultiArray` wrapper, the frame header and
/// the payload.
pub const fn message_bytes(payload_len: usize) -> usize {
    receive_bytes(payload_len)
}

/// The frame inside one received `std_msgs/msg/UInt8MultiArray` (its CDR, as
/// taken): the byte range of `data`. A message that is not an empty-layout
/// array of that many bytes is a [`FrameFault::ShortHeader`] carrying its
/// length, since no frame can be read from it.
pub fn frame_in(cdr: &[u8]) -> Result<core::ops::Range<usize>, FrameFault> {
    let short = FrameFault::ShortHeader {
        received: cdr.len(),
    };
    let word = |at: usize| -> Option<u32> {
        let b = cdr.get(at..at + 4)?;
        Some(if cdr[1] == 0x01 {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    // An empty layout: no dimensions (the data offset is not read).
    if cdr.len() < UINT8_MULTI_ARRAY_PREFIX || word(4) != Some(0) {
        return Err(short);
    }
    let n = word(12).ok_or(short)? as usize;
    let start = UINT8_MULTI_ARRAY_PREFIX;
    if cdr.len() < start + n {
        return Err(short);
    }
    Ok(start..start + n)
}

/// The verdict on one companion frame that was not valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The frame has no message to deliver; nothing was delivered.
    Refused(FrameFault),
    /// The frame carried a message, but its [`IntegrityStatus`] is not valid.
    Judged(Judged),
}

/// What was wrong with a frame that carried a message.
///
/// More than one can hold for one frame (a late frame after a loss); the
/// frame is still reported once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Judged {
    /// Frames lost just before this one (the status's `gap`); 0 for none.
    pub lost: u64,
    /// Repeated or reordered: not past the last frame taken.
    pub repeated: bool,
    /// Older than the subscription's latency bound, or of unknown age under
    /// one.
    pub late: bool,
    /// The frame's age in ms, `None` when it cannot be judged.
    pub age_ms: Option<u32>,
    /// The first frame of another publisher.
    pub publisher_changed: bool,
    /// The message was NOT delivered: the subscription is a plain one (it is
    /// never told a verdict) and the frame is repeated or late, so handing it
    /// on would pass a stale or replayed message off as a good one. A
    /// subscription that receives verdicts is handed every message.
    pub withheld: bool,
}

impl Judged {
    /// The verdict `status` carries, `None` when it is valid. `plain` says
    /// whether the subscription is a plain one, which decides `withheld`.
    #[must_use]
    pub fn of(status: &IntegrityStatus, plain: bool) -> Option<Self> {
        if status.is_valid() && !status.publisher_changed {
            return None;
        }
        let repeated = status.duplicate;
        let late = status.late;
        Some(Self {
            lost: u64::try_from(status.gap).unwrap_or(0),
            repeated,
            late,
            age_ms: status.age_ms,
            publisher_changed: status.publisher_changed,
            withheld: plain && (repeated || late),
        })
    }
}

/// One companion frame that was not valid: refused, or delivered (or
/// withheld) with a verdict that is not valid.
#[derive(Clone, Copy, Debug)]
pub struct CompanionFault<'a> {
    /// The original topic (not the companion topic).
    pub topic: &'a str,
    /// The Data ID the subscription expects.
    pub data_id: u16,
    /// What was wrong with the frame.
    pub verdict: Verdict,
    /// Frames this subscription has refused so far, this one included when
    /// it is refused.
    pub refused: u32,
    /// Frames this subscription has reported so far, refused or judged, this
    /// one included.
    pub reported: u32,
}

/// A function told about every companion frame that is not valid, on the
/// thread that took it, in the order frames arrive (so between the messages
/// delivered before and after it). A valid frame is never reported.
pub type FaultHook = fn(&CompanionFault<'_>);

static FAULT_HOOK: core::sync::atomic::AtomicPtr<()> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

/// Install `hook` (or none) for every companion subscription in the process.
pub fn set_fault_hook(hook: Option<FaultHook>) {
    let p = hook.map_or(core::ptr::null_mut(), |h| h as *mut ());
    FAULT_HOOK.store(p, core::sync::atomic::Ordering::Release);
}

/// Is a fault hook installed? A plain subscription on a topic a subscriber
/// requires stands only while it is.
#[must_use]
pub fn fault_hook_installed() -> bool {
    !FAULT_HOOK
        .load(core::sync::atomic::Ordering::Acquire)
        .is_null()
}

/// Pass `fault` to the installed hook, if any. A backend reaches it through
/// [`CompanionReceiver`], which counts every report, and logs it, so a
/// verdict is never silent whether or not the application installed a hook.
pub fn report_fault(fault: &CompanionFault<'_>) {
    let p = FAULT_HOOK.load(core::sync::atomic::Ordering::Acquire);
    if !p.is_null() {
        // SAFETY: only `set_fault_hook` stores here, and only a `FaultHook`.
        let hook: FaultHook = unsafe { core::mem::transmute::<*mut (), FaultHook>(p) };
        hook(fault);
    }
}

/// What [`CompanionReceiver::receive`] makes of one frame.
#[derive(Debug)]
pub enum Received<'a> {
    /// A message to hand on: its payload and its status (judged against the
    /// subscription's bound). A verdict that is not valid was reported.
    Message(&'a [u8], IntegrityStatus),
    /// A message that is not handed on: a plain subscription's repeated or
    /// late frame. It was reported with `withheld` set.
    Withheld(IntegrityStatus),
    /// A frame with no message. It was reported.
    Refused(FrameFault),
}

/// Bytes of the original topic a receiver keeps for its reports; a longer
/// topic is cut.
pub const REPORT_TOPIC_BYTES: usize = 128;

/// One companion subscription's receive side, the same on every backend: it
/// verifies each frame against the subscription's latency bound, reports every
/// frame that is not valid exactly once (counted, then passed to the
/// [fault hook](set_fault_hook); the backend logs when
/// [`log_due`](Self::log_due)), and decides whether a plain subscription is
/// handed the message.
///
/// A backend calls [`receive`](Self::receive) once per frame it takes, in
/// arrival order, and delivers only what it returns as a message.
pub struct CompanionReceiver {
    verifier: CompanionVerifier,
    topic: heapless::String<REPORT_TOPIC_BYTES>,
    max_latency_ms: Option<u32>,
    plain: bool,
    refused: u32,
    reported: u32,
}

impl CompanionReceiver {
    /// A receiver for `companion_topic` (the `/si/e2e` name, or the original
    /// one) whose frames carry `data_id`, judged against `max_latency_ms`.
    /// `plain` is true for a subscription that is never told a verdict.
    #[must_use]
    pub fn new(
        data_id: u16,
        companion_topic: &str,
        max_latency_ms: Option<u32>,
        plain: bool,
    ) -> Self {
        let original = companion_topic
            .strip_prefix(TOPIC_PREFIX)
            .unwrap_or(companion_topic);
        let mut topic = heapless::String::new();
        for c in original.chars() {
            if topic.push(c).is_err() {
                break;
            }
        }
        Self {
            verifier: CompanionVerifier::new(data_id),
            topic,
            max_latency_ms,
            plain,
            refused: 0,
            reported: 0,
        }
    }

    /// The original topic, as reports name it.
    pub fn topic(&self) -> &str {
        self.topic.as_str()
    }

    /// Frames refused so far.
    pub const fn refused(&self) -> u32 {
        self.refused
    }

    /// Frames reported so far, refused or judged.
    pub const fn reported(&self) -> u32 {
        self.reported
    }

    /// Refuse a message that is not a companion frame at all (its wrapper
    /// could not be read): counted, logged and reported like any refusal.
    pub fn refuse(&mut self, fault: FrameFault) {
        self.refused = self.refused.saturating_add(1);
        self.report(Verdict::Refused(fault));
    }

    /// Verify, judge and report one frame. `source` is the publisher's GID,
    /// `now_ns` the receiver's wall clock (0 when it has none).
    pub fn receive<'a>(
        &mut self,
        frame: &'a [u8],
        source: Option<[u8; PUBLISHER_GID_SIZE]>,
        now_ns: i64,
    ) -> Received<'a> {
        match self
            .verifier
            .verify(frame, source, now_ns, self.max_latency_ms)
        {
            Err(fault) => {
                self.refuse(fault);
                Received::Refused(fault)
            }
            Ok((payload, status)) => match Judged::of(&status, self.plain) {
                None => Received::Message(payload, status),
                Some(judged) => {
                    self.report(Verdict::Judged(judged));
                    if judged.withheld {
                        Received::Withheld(status)
                    } else {
                        Received::Message(payload, status)
                    }
                }
            },
        }
    }

    /// Whether the report just made is one the backend should log: the
    /// first, then every 64th, so a stream of bad frames cannot flood the log
    /// (the hook sees every one). The backend logs, because this crate has no
    /// logger.
    pub const fn log_due(&self) -> bool {
        self.reported == 1 || self.reported.is_multiple_of(64)
    }

    /// Count one report and pass it to the hook.
    fn report(&mut self, verdict: Verdict) {
        self.reported = self.reported.saturating_add(1);
        report_fault(&CompanionFault {
            topic: self.topic.as_str(),
            data_id: self.verifier.data_id(),
            verdict,
            refused: self.refused,
            reported: self.reported,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::crc32;

    // GitHub #7556.
    /// The overhead the build sizes a companion subscription with is exactly
    /// what a sender adds: for every payload length, the message a
    /// `CompanionSender` writes is the payload plus `RECEIVE_OVERHEAD_BYTES`,
    /// and its frame sits right after the wrapper.
    #[test]
    fn the_receive_overhead_is_what_a_sender_adds() {
        assert_eq!(RECEIVE_OVERHEAD_BYTES, 35, "16 B wrapper + 19 B header");
        for len in [0usize, 1, 4, 12, 100, 1000] {
            let mut buf = [0u8; 1000];
            for (i, b) in buf.iter_mut().enumerate() {
                *b = i as u8;
            }
            let payload = &buf[..len];
            let mut out = [0u8; 1000 + RECEIVE_OVERHEAD_BYTES + 8];
            let mut sender = CompanionSender::new(0x0101);
            let n = sender
                .write_message(1_700_000_000_000_000_000, payload, &mut out)
                .expect("fits");
            assert_eq!(n, len + RECEIVE_OVERHEAD_BYTES, "payload of {len} B");
            assert_eq!(n, receive_bytes(len));
            let frame = frame_in(&out[..n]).expect("a frame");
            assert_eq!(frame.start, UINT8_MULTI_ARRAY_PREFIX);
            assert_eq!(frame.len(), HEADER_LEN + len);
        }
    }

    const NOW: i64 = crate::safety::FRESHNESS_STAMP_FLOOR_NS + 1_000_000_000_000;

    fn frame(h: &Header, payload: &[u8]) -> ([u8; 64], usize) {
        let mut out = [0u8; 64];
        out[..HEADER_LEN].copy_from_slice(&h.encode());
        out[HEADER_LEN..HEADER_LEN + payload.len()].copy_from_slice(payload);
        (out, HEADER_LEN + payload.len())
    }

    #[test]
    fn the_streaming_crc_is_the_crc_of_the_concatenation() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let pieces = crc32_finish(crc32_update(crc32_update(CRC32_INIT, b"1234"), b"56789"));
        assert_eq!(pieces, 0xCBF4_3926);
    }

    #[test]
    fn a_built_frame_parses_back() {
        let p = [0u8, 1, 0, 0, 5, 0, 0, 0, 2];
        let h = Header::for_payload(0x0107, 255, NOW as u64, &p).unwrap();
        let (buf, n) = frame(&h, &p);
        let (back, payload) = parse(&buf[..n]).unwrap();
        assert_eq!(back, h);
        assert_eq!(payload, p);
        assert_eq!(buf[..3], [0x01, 0x07, 0xFF]);
    }

    #[test]
    fn the_frame_is_read_out_of_an_empty_layout_array() {
        let mut cdr = [0u8; 16 + 3];
        cdr[..4].copy_from_slice(&[0, 1, 0, 0]);
        cdr[12..16].copy_from_slice(&3u32.to_le_bytes());
        cdr[16..].copy_from_slice(&[7, 8, 9]);
        assert_eq!(frame_in(&cdr), Ok(16..19));
        assert!(frame_in(&cdr[..18]).is_err(), "data cut short");
        cdr[4] = 1;
        assert!(
            frame_in(&cdr).is_err(),
            "a layout with dimensions is not a frame"
        );
    }

    /// A verifier for Data ID 1 and a closure that verifies a frame with
    /// counter `c` stamped `ms` after an hour before `NOW` (the receiver's
    /// clock), from no named publisher:
    /// `(gap, duplicate)`.
    fn counting() -> impl FnMut(u8, i64) -> (i64, bool) {
        let mut v = CompanionVerifier::new(1);
        move |c: u8, ms: i64| {
            let p = [0u8, 1, 0, 0];
            let stamp = (NOW + (ms - 3_600_000) * 1_000_000) as u64;
            let h = Header::for_payload(1, c, stamp, &p).unwrap();
            let (buf, n) = frame(&h, &p);
            let (_, s) = v.verify(&buf[..n], None, NOW, None).unwrap();
            assert!(!s.publisher_changed, "{s:?}");
            (s.gap, s.duplicate)
        }
    }

    #[test]
    fn the_counter_window_is_127_and_old_frames_do_not_move_it() {
        let mut at = counting();
        assert_eq!(at(10, 0), (0, false), "the first frame is the baseline");
        assert_eq!(at(11, 1), (0, false));
        assert_eq!(at(12 + 128, 0), (0, true), "128 past, stamped earlier");
        assert_eq!(at(12 + 127, 2), (127, false), "127 lost is the widest gap");
        assert_eq!(at(12 + 127, 2), (0, true), "repeated");
    }

    // GitHub #7611.
    /// After 200 frames lost from one publisher the next frame, stamped after
    /// the last one taken, is taken as a re-sync and the counter follows it,
    /// so the frame after it is in order.
    #[test]
    fn a_200_frame_outage_re_syncs_on_the_first_new_frame() {
        let mut at = counting();
        for c in 0u8..=20 {
            assert_eq!(at(c, i64::from(c) * 50), (0, false));
        }
        let first = 21u8.wrapping_add(200);
        let t = 220 * 50;
        assert_eq!(at(first, t), (200, false), "taken, the loss reported");
        assert_eq!(
            at(first.wrapping_add(1), t + 50),
            (0, false),
            "then in order"
        );
        assert_eq!(at(first.wrapping_add(1), t + 50), (0, true), "a repeat");
    }

    /// A replay of a frame 100 behind the last one taken, with its own old
    /// timestamp, is a duplicate and does not move the counter; nor does a
    /// frame 130 ahead stamped before the last one taken.
    #[test]
    fn an_old_frame_past_the_window_stays_a_duplicate() {
        let mut at = counting();
        for c in 0u8..=120 {
            assert_eq!(at(c, i64::from(c) * 50), (0, false));
        }
        assert_eq!(at(20, 20 * 50), (0, true), "replayed, 100 behind");
        assert_eq!(
            at(121u8.wrapping_add(130), 60 * 50),
            (0, true),
            "130 ahead, older"
        );
        assert_eq!(
            at(121u8.wrapping_add(130), 120 * 50),
            (0, true),
            "130 ahead, same stamp"
        );
        assert_eq!(at(121, 121 * 50), (0, false), "the counter did not move");
    }

    /// A frame that is refused, a duplicate, or taken with a stamp too far
    /// ahead of the receiver does not become the stamp a re-sync must beat,
    /// however late its stamp: a genuine re-sync after a 200-frame outage is
    /// still taken.
    #[test]
    fn only_a_fresh_frame_taken_sets_the_stamp_a_re_sync_must_beat() {
        let mut v = CompanionVerifier::new(1);
        let p = [0u8, 1, 0, 0];
        let ms = |ms: i64| (NOW + (ms - 3_600_000) * 1_000_000) as u64;
        let far = ms(7_200_000);
        let mut at = |data_id: u16, c: u8, stamp: u64, corrupt: bool| {
            let h = Header::for_payload(data_id, c, stamp, &p).unwrap();
            let (mut buf, n) = frame(&h, &p);
            if corrupt {
                buf[n - 1] ^= 1;
            }
            v.verify(&buf[..n], None, NOW, None)
                .map(|(_, s)| (s.gap, s.duplicate))
        };
        for c in 0u8..=20 {
            assert_eq!(at(1, c, ms(i64::from(c) * 50), false), Ok((0, false)));
        }
        assert_eq!(at(1, 21, far, true), Err(FrameFault::CrcMismatch));
        assert!(matches!(
            at(2, 21, far, false),
            Err(FrameFault::WrongDataId { .. })
        ));
        assert_eq!(at(1, 20, far, false), Ok((0, true)), "a repeat");
        assert_eq!(
            at(1, 21, far, false),
            Ok((0, false)),
            "taken, an hour ahead"
        );
        let first = 22u8.wrapping_add(200);
        assert_eq!(
            at(1, first, ms(222 * 50), false),
            Ok((200, false)),
            "re-synced"
        );
        assert_eq!(
            at(1, first.wrapping_add(1), ms(223 * 50), false),
            Ok((0, false))
        );
    }

    /// The sender's clock steps back 10 s and it keeps sending in order: those
    /// frames are taken, but the stamp a re-sync must beat stays at the
    /// pre-step high, so a replay of a pre-step frame (stamped above the
    /// post-step ones) whose counter is in the ambiguous half is refused.
    #[test]
    fn a_clock_step_back_does_not_lower_the_stamp_a_re_sync_must_beat() {
        let mut at = counting();
        for c in 0u8..=20 {
            assert_eq!(at(c, 10_000 + i64::from(c) * 50), (0, false));
        }
        for c in 21u8..=40 {
            assert_eq!(
                at(c, i64::from(c) * 50),
                (0, false),
                "stepped back, in order"
            );
        }
        assert_eq!(
            at(10, 10_000 + 10 * 50),
            (0, true),
            "a pre-step replay, 31 behind"
        );
        assert_eq!(at(41, 41 * 50), (0, false), "the counter did not move");
    }

    /// A publisher restarted (another GID) with its clock 10 s behind its
    /// predecessor's: its first frame re-baselines the counter and the stamp
    /// mark, so its next frame is in order and a re-sync after a 200-frame
    /// outage of its own is taken, though every stamp of its is below the
    /// predecessor's.
    #[test]
    fn a_restarted_publisher_re_baselines_the_stamp_mark() {
        let mut v = CompanionVerifier::new(1);
        let p = [0u8, 1, 0, 0];
        let mut at = |gid: u8, c: u8, ms: i64| {
            let stamp = (NOW + (ms - 3_600_000) * 1_000_000) as u64;
            let h = Header::for_payload(1, c, stamp, &p).unwrap();
            let (buf, n) = frame(&h, &p);
            let (_, s) = v
                .verify(&buf[..n], Some([gid; PUBLISHER_GID_SIZE]), NOW, None)
                .unwrap();
            (s.gap, s.duplicate, s.publisher_changed, s.is_valid())
        };
        for c in 0u8..=20 {
            assert!(!at(0xA, c, 20_000 + i64::from(c) * 50).1);
        }
        assert_eq!(
            at(0xB, 171, 10_000),
            (0, false, true, true),
            "B's first frame"
        );
        assert_eq!(at(0xB, 172, 10_050), (0, false, false, true), "B in order");
        let back = 173u8.wrapping_add(200);
        assert_eq!(
            at(0xB, back, 10_100 + 200 * 50),
            (200, false, false, false),
            "B re-syncs after its own outage, under A's stamps"
        );
    }

    /// Under a bound so tight that every frame is late, the frames taken still
    /// move the stamp mark, so a replay of an old frame in the ambiguous half
    /// is refused.
    #[test]
    fn late_frames_still_set_the_stamp_a_re_sync_must_beat() {
        let mut v = CompanionVerifier::new(1);
        let p = [0u8, 1, 0, 0];
        let mut at = |c: u8, ms: i64| {
            let stamp = (NOW + (ms - 3_600_000) * 1_000_000) as u64;
            let h = Header::for_payload(1, c, stamp, &p).unwrap();
            let (buf, n) = frame(&h, &p);
            let (_, s) = v.verify(&buf[..n], None, NOW, Some(1)).unwrap();
            (s.gap, s.duplicate, s.late)
        };
        for c in 0u8..=120 {
            assert_eq!(at(c, i64::from(c) * 50), (0, false, true));
        }
        assert_eq!(at(20, 20 * 50), (0, true, true), "replayed, 100 behind");
        assert_eq!(
            at(121, 121 * 50),
            (0, false, true),
            "the counter did not move"
        );
    }

    #[test]
    fn a_small_gap_a_repeat_and_a_reordered_frame_read_as_before() {
        let mut at = counting();
        assert_eq!(at(250, 0), (0, false));
        assert_eq!(at(251, 50), (0, false));
        assert_eq!(at(251, 50), (0, true), "repeated");
        assert_eq!(at(255, 250), (3, false), "3 lost");
        assert_eq!(at(252, 100), (0, true), "3 behind is old");
        assert_eq!(at(0, 300), (0, false), "255 wraps to 0");
        assert_eq!(at(254, 200), (0, true), "old across the wrap");
    }
}
