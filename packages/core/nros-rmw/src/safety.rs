//! E2E Safety Protocol
//!
//! CRC-32/ISO-HDLC integrity checking and sequence tracking for
//! safety-critical communication per AUTOSAR E2E / EN 50159.
//!
//! # Overview
//!
//! - **Publisher**: computes CRC-32 over CDR payload bytes, appends to attachment
//! - **Subscription**: recomputes CRC, checks sequence continuity
//! - **Zero cost when disabled**: entire module is `#[cfg(feature = "safety-e2e")]`
//!
//! # Memory budget
//!
//! - CRC-32 lookup table: 1024 bytes (.rodata)
//! - `SafetyValidator`: a few tens of bytes per subscriber instance (sequence,
//!   tracked publisher GID, stated latency bound)

/// CRC-32/ISO-HDLC lookup table (polynomial 0xEDB88320, reflected).
///
/// Standard Ethernet/AUTOSAR CRC. Generated at compile time.
const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0u32;
    while i < 256 {
        let mut crc = i;
        let mut j = 0;
        while j < 8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
            j += 1;
        }
        table[i as usize] = crc;
        i += 1;
    }
    table
};

/// Compute CRC-32/ISO-HDLC over a byte slice.
///
/// This is the standard Ethernet CRC used by AUTOSAR E2E and EN 50159.
///
/// ```ignore
/// use nros_rmw::safety::crc32;
/// assert_eq!(crc32(b"123456789"), 0xCBF43926);
/// ```
pub fn crc32(data: &[u8]) -> u32 {
    crc32_finish(crc32_update(CRC32_INIT, data))
}

/// The running state of a CRC-32/ISO-HDLC computation before any byte.
///
/// With [`crc32_update`] and [`crc32_finish`], the CRC of bytes fed in pieces
/// (a header, then a payload elsewhere): `crc32(a ‖ b)` equals
/// `crc32_finish(crc32_update(crc32_update(CRC32_INIT, a), b))`.
pub const CRC32_INIT: u32 = 0xFFFF_FFFF;

/// Feed `data` to a running CRC-32/ISO-HDLC state.
pub fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        let index = ((crc ^ byte as u32) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC32_TABLE[index];
    }
    crc
}

/// The CRC of every byte fed to a running state.
pub const fn crc32_finish(crc: u32) -> u32 {
    crc ^ 0xFFFF_FFFF
}

/// The version of what a frame's CRC covers, sent after the CRC.
///
/// Version 2 covers the endpoint's Data ID (never sent: an implicit seed, as in
/// AUTOSAR P01/P02), the 33-byte RMW header (sequence number, source timestamp
/// and publisher GID), this version byte and the payload: see [`frame_crc`].
/// Version 1, the CRC over the payload alone with no version on the wire, is
/// not checked by a version 2 receiver: such a frame reads as unchecked.
pub const CRC_INPUT_VERSION: u8 = 2;

/// The CRC a version 2 frame carries: CRC-32/ISO-HDLC over
/// `data_id (LE) ‖ header ‖ CRC_INPUT_VERSION ‖ payload`.
///
/// `header` is the frame's RMW header as sent. A frame from an endpoint with
/// another Data ID fails this CRC exactly as a corrupted one does; the
/// receiver cannot tell the two apart.
pub fn frame_crc(data_id: u16, header: &[u8], payload: &[u8]) -> u32 {
    let mut crc = crc32_update(CRC32_INIT, &data_id.to_le_bytes());
    crc = crc32_update(crc, header);
    crc = crc32_update(crc, &[CRC_INPUT_VERSION]);
    crc = crc32_update(crc, payload);
    crc32_finish(crc)
}

use crate::PUBLISHER_GID_SIZE;

/// Result of E2E integrity validation for a received message.
///
/// Returned by `take_validated()` on the subscriber side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntegrityStatus {
    /// Sequence gap: 0 = normal, >0 = messages lost, <0 should not occur
    /// in normal operation (would indicate reordering).
    pub gap: i64,
    /// True if this message's sequence number is less than the expected
    /// (duplicate or out-of-order delivery).
    pub duplicate: bool,
    /// CRC validation result:
    /// - `Some(true)` = CRC matched
    /// - `Some(false)` = CRC mismatch (data corrupted)
    /// - `None` = NOT CHECKED: no CRC reached this subscriber. Either the
    ///   sender was built without safety-e2e, or the backend has no CRC
    ///   carrier and its `take_validated` default made no check at all.
    pub crc_valid: Option<bool>,
    /// True if this message came from a different publisher (a different
    /// GID) than the one the validator was tracking: a publisher restart, or
    /// another publisher on the topic. The validator re-baselined on this
    /// message, so `gap` and `duplicate` are judged against the new
    /// publisher's sequence from here on. Reported rather than folded into
    /// either, because a restart is an event the consumer may want to see.
    pub publisher_changed: bool,
    /// How old this message was when it was received, in ms: the receiver's
    /// wall clock minus the source timestamp the publisher stamped (see
    /// [`frame_age_ms`]). `None` when the age cannot be judged: the receiver
    /// has no wall clock, the publisher had none (its stamp is before
    /// [`FRESHNESS_STAMP_FLOOR_NS`]), or the backend carries no stamp.
    ///
    /// The age is only as accurate as the sync between the publisher's and
    /// the receiver's clocks.
    pub age_ms: Option<u32>,
    /// How far the source timestamp was AHEAD of the receiver's wall clock, in
    /// ms (rounded up); 0 when it was not ahead or either side has no wall
    /// clock ([`stamp_ahead_ms`]). A stamp ahead reads as age 0 until it is
    /// judged ([`Self::judged_against`]): ahead by no more than the tolerance
    /// it is clock skew and stays age 0, further ahead its age is unknown.
    pub ahead_ms: u32,
    /// True if the subscription states a latency bound
    /// ([`SafetyValidator::set_max_latency`], the contract's `max_latency`:
    /// one hop, publish to take) and this message took longer than it, or its
    /// age cannot be judged. Always false when no bound is stated.
    ///
    /// A late message counts as lost (rlm contract-semantics 4.3
    /// `sub.max_latency`). It was ~~`stale`~~, judged against `max_age`, until
    /// that key was retired in ros-launch-manifest v0.3.48.
    pub late: bool,
}

impl IntegrityStatus {
    /// Returns true if the message passed all integrity checks.
    ///
    /// Valid means: no sequence gap, not a duplicate, and a CRC that was
    /// CHECKED and matched. A sample with no CRC (`crc_valid == None`) is not
    /// valid: it was never checked, so calling it valid would vouch for
    /// something nobody verified. That `None` is also what a backend with no
    /// CRC carrier returns for every sample, so treating it as
    /// valid made E2E integrity fail open there. A subscriber that wants to
    /// accept samples from publishers built without safety reads
    /// `crc_valid` itself and decides.
    ///
    /// A `late` message is not valid. That only arises when the
    /// subscription states a latency bound, so a subscription that states none
    /// is judged exactly as before.
    pub fn is_valid(&self) -> bool {
        self.gap == 0 && !self.duplicate && self.crc_valid == Some(true) && !self.late
    }

    /// This status judged against the latency bound `max_latency_ms`, if one is
    /// stated.
    ///
    /// First the age of a stamp from the future: ahead by no more than the
    /// tolerance (the bound, or [`FUTURE_STAMP_TOLERANCE_MS`] when none is
    /// stated) it is clock skew and the age is 0; further ahead the age is
    /// unknown. Then `late` becomes true when `age_ms` is over the bound or
    /// unknown. A status that is already late stays late, and with no bound
    /// nothing becomes late.
    ///
    /// The one rule for the verdict, used by [`SafetyValidator`] and by
    /// whoever holds the bound above the backend (the executor). Judging
    /// again with another bound re-reads the age from `ahead_ms`, so the last
    /// judge's bound decides it.
    #[must_use]
    pub fn judged_against(mut self, max_latency_ms: Option<u32>) -> Self {
        // GitHub #7407 -- the SGSS L4 rule, the one play_launch applies too.
        if self.ahead_ms > 0 {
            let tolerance = max_latency_ms.unwrap_or(FUTURE_STAMP_TOLERANCE_MS);
            self.age_ms = (self.ahead_ms <= tolerance).then_some(0);
        }
        if let Some(max) = max_latency_ms {
            self.late |= self.age_ms.is_none_or(|age| age > max);
        }
        self
    }
}

/// One validated take: a message with its [`IntegrityStatus`], or a frame
/// refused before it yielded one.
///
/// Returned by [`Subscription::take_validated_event`](crate::Subscription::take_validated_event).
/// Only E2E companion frames are refused (see [`companion`](crate::companion));
/// a nano-ros frame whose CRC fails is still a [`Message`](Self::Message), with
/// `crc_valid == Some(false)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidatedTake {
    /// A message: its length in the caller's buffer and its integrity status.
    Message {
        /// Payload bytes written to the start of the caller's buffer.
        len: usize,
        /// The message's integrity status.
        status: IntegrityStatus,
    },
    /// A frame with no message to deliver, and why. It did not move the
    /// subscription's counter.
    Refused(crate::companion::FrameFault),
}

/// The earliest source timestamp, in ns since the Unix epoch, that counts as
/// a wall-clock stamp: 2020-01-01T00:00:00Z.
///
/// A publisher whose platform has no wall clock stamps a counter instead, so
/// its stamps still increase (1 ms a message, from 0). Those stamps sit
/// decades before this floor, so a stamp below it is read as "no wall clock"
/// and has no judgeable age, rather than an age of fifty-odd years.
pub const FRESHNESS_STAMP_FLOOR_NS: i64 = 1_577_836_800_000_000_000;

/// Whether this image's time base is valid: `true` until the application or
/// board says otherwise with [`set_time_base_valid`].
static TIME_BASE_VALID: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

/// Mark this image's time base valid or invalid, for every E2E age check in
/// the process.
///
/// A receiver clock that reads a plausible date can still be wrong: not yet
/// synchronised, or just stepped. While the time base is invalid, every
/// message age is unknown ([`frame_age_ms`] is `None`), so a subscription with
/// a latency bound reads the message as `late`: reported, never passed. Call
/// it again with `true` once the time base is trusted; the next message is
/// judged normally. Valid by default.
// GitHub #7720.
pub fn set_time_base_valid(valid: bool) {
    TIME_BASE_VALID.store(valid, core::sync::atomic::Ordering::Release);
}

/// Whether the time base is valid ([`set_time_base_valid`]).
pub fn time_base_valid() -> bool {
    TIME_BASE_VALID.load(core::sync::atomic::Ordering::Acquire)
}

/// Whether a stamp and a receive time can be compared: the time base is valid
/// and both are wall-clock times.
fn ages_judgeable(stamp_ns: i64, now_ns: i64) -> bool {
    time_base_valid() && stamp_ns >= FRESHNESS_STAMP_FLOOR_NS && now_ns >= FRESHNESS_STAMP_FLOOR_NS
}

/// The age in ms of a message stamped at `stamp_ns` and received at
/// `now_ns`, both in ns since the Unix epoch.
///
/// `None` when the time base is invalid ([`set_time_base_valid`]), or when
/// either side has no wall clock: `now_ns` is 0 or below the floor (the
/// receiver has none), or `stamp_ns` is below
/// [`FRESHNESS_STAMP_FLOOR_NS`] (the publisher had none). A stamp from the
/// future is age 0 here; how far ahead it was ([`stamp_ahead_ms`]) decides,
/// when the status is judged, whether that is clock skew or an unknown age.
/// An age past `u32::MAX` ms saturates.
pub fn frame_age_ms(stamp_ns: i64, now_ns: i64) -> Option<u32> {
    if !ages_judgeable(stamp_ns, now_ns) {
        return None;
    }
    let age_ns = now_ns.saturating_sub(stamp_ns).max(0) as u64;
    Some((age_ns / 1_000_000).min(u32::MAX as u64) as u32)
}

/// How far a stamp from the future may lead the receiver's wall clock, in ms,
/// and still be clock skew (age 0), when the subscription states no latency
/// bound. With a bound, the bound is the tolerance.
pub const FUTURE_STAMP_TOLERANCE_MS: u32 = 1_000;

/// How far `stamp_ns` is ahead of `now_ns`, in ms, rounded up (1 ns ahead is
/// 1 ms); 0 when it is not ahead, when either side has no wall clock, or
/// when the time base is invalid (see [`frame_age_ms`]). Saturates at
/// `u32::MAX`.
pub fn stamp_ahead_ms(stamp_ns: i64, now_ns: i64) -> u32 {
    if !ages_judgeable(stamp_ns, now_ns) {
        return 0;
    }
    let ahead_ns = stamp_ns.saturating_sub(now_ns).max(0) as u64;
    ahead_ns.div_ceil(1_000_000).min(u32::MAX as u64) as u32
}

/// Subscription-side sequence tracker for E2E safety validation.
///
/// Tracks the expected sequence number of ONE publisher, identified by its
/// GID (zero-extended to [`PUBLISHER_GID_SIZE`], `nros_core::pad_publisher_gid`), and detects gaps, duplicates and CRC mismatches. A message from a
/// different GID (a restarted publisher starts its sequence again) re-baselines
/// the tracker and is reported as [`IntegrityStatus::publisher_changed`]; a
/// sequence that goes backwards from the SAME GID stays a duplicate.
///
/// One tracker per subscription: two publishers that are live at once on one
/// topic alternate the tracked GID, so each switch is reported and the gap and
/// duplicate checks only hold within a run from one publisher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafetyValidator {
    /// Next expected sequence number.
    expected_seq: i64,
    /// Whether we've received at least one message.
    initialized: bool,
    /// The GID of the publisher being tracked, once a message named one.
    publisher: Option<[u8; PUBLISHER_GID_SIZE]>,
    /// The latency bound a message may have, when the subscription states one.
    max_latency_ms: Option<u32>,
}

impl SafetyValidator {
    /// Create a new validator in the uninitialized state.
    pub const fn new() -> Self {
        Self {
            expected_seq: 0,
            initialized: false,
            publisher: None,
            max_latency_ms: None,
        }
    }

    /// State the latency bound, in ms, publish to take, a message may have
    /// when received. From then on a message older than this, or one whose age cannot be
    /// judged, is reported `late`. `None` (the default) states nothing and
    /// marks nothing late.
    pub fn set_max_latency(&mut self, max_latency_ms: Option<u32>) {
        self.max_latency_ms = max_latency_ms;
    }

    /// The latency bound this validator judges against, if one is stated.
    pub fn max_latency(&self) -> Option<u32> {
        self.max_latency_ms
    }

    /// Validate a received message's sequence number and CRC result, with
    /// no publisher identity: every message is judged against one sequence.
    /// Prefer [`Self::validate_from`] where the attachment carries a GID.
    pub fn validate(&mut self, message_seq: i64, crc_valid: Option<bool>) -> IntegrityStatus {
        self.validate_from(None, message_seq, crc_valid)
    }

    /// Validate a received message from the publisher `publisher` (the GID
    /// in its RMW attachment, when it carried one), with its sequence number
    /// and CRC validation result.
    ///
    /// A GID other than the tracked one re-baselines on this message and
    /// reports `publisher_changed`; the same GID going backwards is a
    /// duplicate, as before.
    ///
    /// No age is known here, so a validator with a stated latency bound reports
    /// every message `late`. Use [`Self::validate_frame`] where the message
    /// carries a source timestamp.
    pub fn validate_from(
        &mut self,
        publisher: Option<&[u8; PUBLISHER_GID_SIZE]>,
        message_seq: i64,
        crc_valid: Option<bool>,
    ) -> IntegrityStatus {
        self.validate_frame(publisher, message_seq, crc_valid, None)
    }

    /// [`Self::validate_from`], with the message's age (see
    /// [`frame_age_ms`]). The age is judged against the stated maximum
    /// ([`Self::set_max_latency`]), if any, and reported as `age_ms` and `late`.
    pub fn validate_frame(
        &mut self,
        publisher: Option<&[u8; PUBLISHER_GID_SIZE]>,
        message_seq: i64,
        crc_valid: Option<bool>,
        age_ms: Option<u32>,
    ) -> IntegrityStatus {
        self.validate_aged(publisher, message_seq, crc_valid, age_ms, 0)
    }

    /// [`Self::validate_frame`] and [`Self::validate_stamped`]: the age and
    /// how far ahead the stamp was, judged against the stated maximum.
    fn validate_aged(
        &mut self,
        publisher: Option<&[u8; PUBLISHER_GID_SIZE]>,
        message_seq: i64,
        crc_valid: Option<bool>,
        age_ms: Option<u32>,
        ahead_ms: u32,
    ) -> IntegrityStatus {
        // A failing CRC covers the header too, so the frame's sequence number,
        // GID and timestamp cannot be trusted: it reports no gap and no
        // duplicate, its age is unknown (so it is late under a bound), and the
        // tracker does not move, so the next good frame is judged against the
        // last good one.
        // GitHub #6037 (the E2E design's ruling g).
        if crc_valid == Some(false) {
            return IntegrityStatus {
                gap: 0,
                duplicate: false,
                crc_valid,
                publisher_changed: false,
                age_ms: None,
                ahead_ms: 0,
                late: false,
            }
            .judged_against(self.max_latency_ms);
        }
        IntegrityStatus {
            age_ms,
            ahead_ms,
            ..self.track(publisher, message_seq, crc_valid)
        }
        .judged_against(self.max_latency_ms)
    }

    /// [`Self::validate_from`], for a message stamped at `stamp_ns` and
    /// received at `now_ns` (ns since the Unix epoch, 0 when unknown): its age
    /// and how far ahead the stamp was, judged against the stated maximum
    /// ([`Self::set_max_latency`]), if any.
    pub fn validate_stamped(
        &mut self,
        publisher: Option<&[u8; PUBLISHER_GID_SIZE]>,
        message_seq: i64,
        crc_valid: Option<bool>,
        stamp_ns: i64,
        now_ns: i64,
    ) -> IntegrityStatus {
        self.validate_aged(
            publisher,
            message_seq,
            crc_valid,
            frame_age_ms(stamp_ns, now_ns),
            stamp_ahead_ms(stamp_ns, now_ns),
        )
    }

    /// The sequence half of a validation: gap, duplicate and publisher change.
    fn track(
        &mut self,
        publisher: Option<&[u8; PUBLISHER_GID_SIZE]>,
        message_seq: i64,
        crc_valid: Option<bool>,
    ) -> IntegrityStatus {
        let changed = self.initialized
            && matches!((publisher, self.publisher.as_ref()), (Some(new), Some(old)) if new != old);
        if let Some(gid) = publisher {
            self.publisher = Some(*gid);
        }
        if !self.initialized || changed {
            // First message, or a new publisher: establish the baseline.
            self.initialized = true;
            self.expected_seq = message_seq.saturating_add(1);
            return IntegrityStatus {
                gap: 0,
                duplicate: false,
                crc_valid,
                publisher_changed: changed,
                age_ms: None,
                ahead_ms: 0,
                late: false,
            };
        }

        if message_seq == self.expected_seq {
            // Normal: expected sequence
            self.expected_seq = message_seq + 1;
            IntegrityStatus {
                gap: 0,
                duplicate: false,
                crc_valid,
                publisher_changed: false,
                age_ms: None,
                ahead_ms: 0,
                late: false,
            }
        } else if message_seq < self.expected_seq {
            // Duplicate or out-of-order
            IntegrityStatus {
                gap: 0,
                duplicate: true,
                crc_valid,
                publisher_changed: false,
                age_ms: None,
                ahead_ms: 0,
                late: false,
            }
        } else {
            // Gap: message_seq > expected_seq
            let gap = message_seq - self.expected_seq;
            self.expected_seq = message_seq + 1;
            IntegrityStatus {
                gap,
                duplicate: false,
                crc_valid,
                publisher_changed: false,
                age_ms: None,
                ahead_ms: 0,
                late: false,
            }
        }
    }

    /// Reset the validator to its initial state.
    pub fn reset(&mut self) {
        self.initialized = false;
        self.expected_seq = 0;
        self.publisher = None;
    }
}

impl Default for SafetyValidator {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Tests
// ============================================================================

/// GitHub #6037 -- a failing CRC leaves the tracker exactly as it was, for
/// any tracker state and any frame (sequence number, publisher, age).
#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    fn a_failing_crc_leaves_the_tracker_unchanged() {
        let mut v = SafetyValidator::new();
        if kani::any() {
            let gid: [u8; PUBLISHER_GID_SIZE] = kani::any();
            let first: i64 = kani::any();
            let _ = v.validate_frame(Some(&gid), first, Some(true), None);
        }
        let before = v.clone();
        let gid: [u8; PUBLISHER_GID_SIZE] = kani::any();
        let seq: i64 = kani::any();
        let with_gid: bool = kani::any();
        let age: Option<u32> = kani::any();
        let s = v.validate_frame(with_gid.then_some(&gid), seq, Some(false), age);
        assert!(v == before);
        assert!(s.gap == 0 && !s.duplicate && !s.publisher_changed);
        assert!(s.age_ms.is_none() && s.crc_valid == Some(false) && !s.is_valid());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The version 2 CRC is the CRC of `data_id ‖ header ‖ version ‖ payload`,
    /// and moves with each of the four. GitHub #6037.
    #[test]
    fn the_frame_crc_covers_the_data_id_the_header_the_version_and_the_payload() {
        let header = [7u8; 33];
        let payload = b"payload";
        extern crate std;
        let mut all = std::vec::Vec::new();
        all.extend_from_slice(&0x0101u16.to_le_bytes());
        all.extend_from_slice(&header);
        all.push(CRC_INPUT_VERSION);
        all.extend_from_slice(payload);
        let crc = frame_crc(0x0101, &header, payload);
        assert_eq!(crc, crc32(&all));
        assert_ne!(crc, frame_crc(0x0102, &header, payload), "the Data ID");
        let mut flipped = header;
        flipped[0] ^= 1;
        assert_ne!(crc, frame_crc(0x0101, &flipped, payload), "the header");
        assert_ne!(crc, frame_crc(0x0101, &header, b"payloaD"), "the payload");
        assert_ne!(crc, crc32(payload), "version 1 is the payload alone");
    }

    /// A failing CRC reports no gap and no duplicate, is late under a bound
    /// (its age is unknown), and leaves the tracker where it was: the next
    /// good frame is judged against the last good one. GitHub #6037.
    #[test]
    fn a_failing_crc_does_not_move_the_tracker() {
        let gid = [1u8; PUBLISHER_GID_SIZE];
        let other = [2u8; PUBLISHER_GID_SIZE];
        let mut v = SafetyValidator::new();
        v.set_max_latency(Some(100));
        let _ = v.validate_frame(Some(&gid), 1, Some(true), Some(5));
        let bad = v.validate_frame(Some(&other), 9, Some(false), Some(5));
        assert_eq!(
            (bad.gap, bad.duplicate, bad.publisher_changed),
            (0, false, false)
        );
        assert_eq!((bad.age_ms, bad.late), (None, true), "age unknown, so late");
        let next = v.validate_frame(Some(&gid), 2, Some(true), Some(5));
        assert_eq!(
            (next.gap, next.duplicate, next.publisher_changed),
            (0, false, false)
        );
        assert!(next.is_valid(), "judged against the last good frame, 1");
    }

    // --- CRC-32 tests ---

    #[test]
    fn crc32_empty() {
        assert_eq!(crc32(b""), 0x0000_0000);
    }

    #[test]
    fn crc32_check_value() {
        // The standard CRC-32 check value for ASCII "123456789"
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn crc32_single_byte() {
        // Known value for single 'A' (0x41)
        let crc = crc32(b"A");
        // Verify determinism
        assert_eq!(crc, crc32(b"A"));
        assert_ne!(crc, 0);
    }

    #[test]
    fn crc32_deterministic() {
        let data = b"hello world";
        assert_eq!(crc32(data), crc32(data));
    }

    #[test]
    fn crc32_different_data_different_crc() {
        assert_ne!(crc32(b"hello"), crc32(b"world"));
    }

    #[test]
    fn crc32_single_bit_flip_detected() {
        let original = [0x00u8; 64];
        let crc_original = crc32(&original);

        // Flip each bit position and verify CRC changes
        for byte_pos in 0..original.len() {
            for bit in 0..8u8 {
                let mut flipped = original;
                flipped[byte_pos] ^= 1 << bit;
                let crc_flipped = crc32(&flipped);
                assert_ne!(
                    crc_original, crc_flipped,
                    "CRC failed to detect bit flip at byte {} bit {}",
                    byte_pos, bit
                );
            }
        }
    }

    #[test]
    fn crc32_single_bit_flip_nonzero_data() {
        // Also test with non-zero data
        let original: [u8; 16] = [
            0xDE, 0xAD, 0xBE, 0xEF, 0xCA, 0xFE, 0xBA, 0xBE, 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC,
            0xDE, 0xF0,
        ];
        let crc_original = crc32(&original);

        for byte_pos in 0..original.len() {
            for bit in 0..8u8 {
                let mut flipped = original;
                flipped[byte_pos] ^= 1 << bit;
                assert_ne!(
                    crc_original,
                    crc32(&flipped),
                    "CRC failed at byte {} bit {}",
                    byte_pos,
                    bit
                );
            }
        }
    }

    // --- IntegrityStatus tests ---

    #[test]
    fn integrity_status_valid() {
        let status = IntegrityStatus {
            gap: 0,
            duplicate: false,
            crc_valid: Some(true),
            publisher_changed: false,
            age_ms: None,
            ahead_ms: 0,
            late: false,
        };
        assert!(status.is_valid());
    }

    #[test]
    fn integrity_status_no_crc_is_not_valid() {
        // No CRC means no check was made (a non-safety publisher, or a
        // backend with no CRC carrier). Unchecked is never valid (issue 2487).
        let status = IntegrityStatus {
            gap: 0,
            duplicate: false,
            crc_valid: None,
            publisher_changed: false,
            age_ms: None,
            ahead_ms: 0,
            late: false,
        };
        assert!(!status.is_valid());
    }

    #[test]
    fn integrity_status_invalid_crc() {
        let status = IntegrityStatus {
            gap: 0,
            duplicate: false,
            crc_valid: Some(false),
            publisher_changed: false,
            age_ms: None,
            ahead_ms: 0,
            late: false,
        };
        assert!(!status.is_valid());
    }

    #[test]
    fn integrity_status_invalid_gap() {
        let status = IntegrityStatus {
            gap: 3,
            duplicate: false,
            crc_valid: Some(true),
            publisher_changed: false,
            age_ms: None,
            ahead_ms: 0,
            late: false,
        };
        assert!(!status.is_valid());
    }

    #[test]
    fn integrity_status_invalid_duplicate() {
        let status = IntegrityStatus {
            gap: 0,
            duplicate: true,
            crc_valid: Some(true),
            publisher_changed: false,
            age_ms: None,
            ahead_ms: 0,
            late: false,
        };
        assert!(!status.is_valid());
    }

    // --- SafetyValidator tests ---

    #[test]
    fn validator_first_message() {
        let mut v = SafetyValidator::new();
        let status = v.validate(0, Some(true));
        assert!(status.is_valid());
        assert_eq!(status.gap, 0);
        assert!(!status.duplicate);
    }

    #[test]
    fn validator_sequential_messages() {
        let mut v = SafetyValidator::new();
        for seq in 0..10 {
            let status = v.validate(seq, Some(true));
            assert!(status.is_valid(), "failed at seq {}", seq);
        }
    }

    #[test]
    fn validator_first_message_nonzero_seq() {
        // First message can start at any sequence number
        let mut v = SafetyValidator::new();
        let status = v.validate(100, Some(true));
        assert!(status.is_valid());

        let status = v.validate(101, Some(true));
        assert!(status.is_valid());
    }

    #[test]
    fn validator_gap_detection() {
        let mut v = SafetyValidator::new();
        v.validate(0, Some(true)); // seq 0 → expect 1
        v.validate(1, Some(true)); // seq 1 → expect 2

        // Skip seq 2,3,4 → gap of 3
        let status = v.validate(5, Some(true));
        assert_eq!(status.gap, 3);
        assert!(!status.duplicate);
        assert!(!status.is_valid()); // gap makes it invalid
    }

    const A: [u8; PUBLISHER_GID_SIZE] = [0xA; PUBLISHER_GID_SIZE];
    const B: [u8; PUBLISHER_GID_SIZE] = [0xB; PUBLISHER_GID_SIZE];

    /// Issue acceptance: publisher A sends 1..100, a restarted publisher (a new
    /// GID) sends 1..10, and every frame of the second run validates; a
    /// replayed frame from A still reads as a duplicate.
    #[test]
    fn validator_resyncs_on_a_publisher_restart() {
        let mut v = SafetyValidator::new();
        for seq in 1..=100 {
            let s = v.validate_from(Some(&A), seq, Some(true));
            assert!(s.is_valid(), "A seq {seq}: {s:?}");
            assert!(!s.publisher_changed);
        }
        for seq in 1..=10 {
            let s = v.validate_from(Some(&B), seq, Some(true));
            assert!(s.is_valid(), "restarted seq {seq}: {s:?}");
            assert_eq!(
                s.publisher_changed,
                seq == 1,
                "reported once, at the switch"
            );
        }
        // A frame from A again: a different GID from the tracked B, so the
        // tracker switches and reports it; replaying A's history from there is
        // a duplicate of A's new baseline.
        let back = v.validate_from(Some(&A), 50, Some(true));
        assert!(back.publisher_changed && !back.duplicate);
        let replay = v.validate_from(Some(&A), 50, Some(true));
        assert!(replay.duplicate, "{replay:?}");
        assert!(!replay.is_valid());
    }

    // --- Freshness ---

    #[test]
    fn judged_against_keeps_an_earlier_verdict_and_ignores_none() {
        let fresh = IntegrityStatus {
            gap: 0,
            duplicate: false,
            crc_valid: Some(true),
            publisher_changed: false,
            age_ms: Some(10),
            ahead_ms: 0,
            late: false,
        };
        assert!(!fresh.judged_against(None).late);
        assert!(!fresh.judged_against(Some(10)).late);
        assert!(fresh.judged_against(Some(9)).late);
        let late = IntegrityStatus {
            late: true,
            ..fresh
        };
        assert!(late.judged_against(None).late);
        assert!(late.judged_against(Some(1000)).late);
        let unknown = IntegrityStatus {
            age_ms: None,
            ..fresh
        };
        assert!(unknown.judged_against(Some(1000)).late);
    }

    const NOW: i64 = FRESHNESS_STAMP_FLOOR_NS + 86_400_000_000_000;

    #[test]
    fn frame_age_is_the_receive_clock_minus_the_stamp() {
        assert_eq!(frame_age_ms(NOW - 1_500_000, NOW), Some(1));
        assert_eq!(frame_age_ms(NOW - 2_000_000_000, NOW), Some(2_000));
    }

    #[test]
    fn a_stamp_from_the_future_is_age_zero_until_judged() {
        assert_eq!(frame_age_ms(NOW + 5_000_000_000, NOW), Some(0));
        assert_eq!(stamp_ahead_ms(NOW + 5_000_000_000, NOW), 5_000);
    }

    #[test]
    fn how_far_ahead_a_stamp_is_rounds_up_and_needs_both_clocks() {
        assert_eq!(stamp_ahead_ms(NOW, NOW), 0);
        assert_eq!(stamp_ahead_ms(NOW - 1, NOW), 0, "behind is not ahead");
        assert_eq!(stamp_ahead_ms(NOW + 1, NOW), 1, "1 ns ahead is 1 ms");
        assert_eq!(stamp_ahead_ms(NOW + 5_000_000, NOW), 5);
        assert_eq!(stamp_ahead_ms(NOW + 5_000_001, NOW), 6);
        assert_eq!(stamp_ahead_ms(NOW, 0), 0, "the receiver has no clock");
        assert_eq!(stamp_ahead_ms(FRESHNESS_STAMP_FLOOR_NS - 1, NOW), 0);
        assert_eq!(stamp_ahead_ms(i64::MAX, NOW), u32::MAX);
    }

    /// GitHub #7407 -- the SGSS L4 rule: a stamp ahead by no more than the
    /// tolerance (the bound, or 1 s with none) is skew, age 0; further ahead
    /// the age is unknown, which is late under a bound and never with none.
    #[test]
    fn a_stamp_further_ahead_than_the_tolerance_has_an_unknown_age() {
        let ahead = |ms: u32| IntegrityStatus {
            gap: 0,
            duplicate: false,
            crc_valid: Some(true),
            publisher_changed: false,
            age_ms: Some(0),
            ahead_ms: ms,
            late: false,
        };
        // L4's future_timestamp vector: 5 ms ahead under a 300 ms bound.
        let s = ahead(5).judged_against(Some(300));
        assert_eq!((s.age_ms, s.late), (Some(0), false));
        let s = ahead(300).judged_against(Some(300));
        assert_eq!(
            (s.age_ms, s.late),
            (Some(0), false),
            "at the tolerance is skew"
        );
        let s = ahead(301).judged_against(Some(300));
        assert_eq!((s.age_ms, s.late), (None, true));
        // No bound: the default tolerance, and nothing is late.
        let s = ahead(FUTURE_STAMP_TOLERANCE_MS).judged_against(None);
        assert_eq!((s.age_ms, s.late), (Some(0), false));
        let s = ahead(FUTURE_STAMP_TOLERANCE_MS + 1).judged_against(None);
        assert_eq!((s.age_ms, s.late), (None, false));
        // A bound above the default tolerance widens it, even after a judge
        // with none (the backend's) has read the age as unknown.
        let s = ahead(1_500)
            .judged_against(None)
            .judged_against(Some(2_000));
        assert_eq!((s.age_ms, s.late), (Some(0), false));
        assert!(s.is_valid());
    }

    /// A failed CRC covers the header, so its stamp is not trusted either:
    /// however far ahead it reads, the frame has no age and no lead, and the
    /// tracker does not move (GitHub #6037's rule, under GitHub #7407's).
    #[test]
    fn a_failed_crc_frame_stamped_far_ahead_has_no_age_and_no_lead() {
        let mut v = SafetyValidator::new();
        v.set_max_latency(Some(60));
        let first = v.validate_stamped(None, 1, Some(true), NOW, NOW);
        assert!(first.is_valid(), "{first:?}");
        let bad = v.validate_stamped(None, 2, Some(false), NOW + 5_000_000_000, NOW);
        assert_eq!(bad.crc_valid, Some(false));
        assert_eq!(
            (bad.age_ms, bad.ahead_ms, bad.late),
            (None, 0, true),
            "{bad:?}"
        );
        assert_eq!((bad.gap, bad.duplicate), (0, false), "{bad:?}");
        // The tracker still expects 2: the next good frame, sequence 2, is in
        // order.
        let next = v.validate_stamped(None, 2, Some(true), NOW, NOW);
        assert!(
            next.is_valid(),
            "the failed frame moved the tracker: {next:?}"
        );
    }

    #[test]
    fn a_validator_stamps_the_age_and_the_lead() {
        let mut v = SafetyValidator::new();
        v.set_max_latency(Some(100));
        let s = v.validate_stamped(None, 1, Some(true), NOW - 20_000_000, NOW);
        assert_eq!((s.age_ms, s.ahead_ms, s.late), (Some(20), 0, false));
        let s = v.validate_stamped(None, 2, Some(true), NOW + 50_000_000, NOW);
        assert_eq!((s.age_ms, s.ahead_ms, s.late), (Some(0), 50, false));
        let s = v.validate_stamped(None, 3, Some(true), NOW + 150_000_000, NOW);
        assert_eq!((s.age_ms, s.ahead_ms, s.late), (None, 150, true));
        let s = v.validate_stamped(None, 4, Some(true), 0, NOW);
        assert_eq!(
            (s.age_ms, s.ahead_ms, s.late),
            (None, 0, true),
            "no sender clock"
        );
    }

    #[test]
    fn a_stamp_or_clock_below_the_floor_has_no_age() {
        // The publisher's counter fallback (1 ms a message from 0).
        assert_eq!(frame_age_ms(42 * 1_000_000, NOW), None);
        assert_eq!(frame_age_ms(FRESHNESS_STAMP_FLOOR_NS - 1, NOW), None);
        // The receiver has no wall clock.
        assert_eq!(frame_age_ms(NOW, 0), None);
        // Exactly at the floor counts.
        assert_eq!(
            frame_age_ms(FRESHNESS_STAMP_FLOOR_NS, FRESHNESS_STAMP_FLOOR_NS),
            Some(0)
        );
    }

    #[test]
    fn a_huge_age_saturates() {
        assert_eq!(
            frame_age_ms(FRESHNESS_STAMP_FLOOR_NS, i64::MAX),
            Some(u32::MAX)
        );
    }

    #[test]
    fn no_stated_bound_marks_nothing_late() {
        let mut v = SafetyValidator::new();
        let old = v.validate_frame(None, 1, Some(true), Some(u32::MAX));
        assert!(!old.late && old.is_valid(), "{old:?}");
        let unknown = v.validate_frame(None, 2, Some(true), None);
        assert!(!unknown.late && unknown.is_valid(), "{unknown:?}");
    }

    #[test]
    fn a_stated_maximum_judges_each_frame() {
        let mut v = SafetyValidator::new();
        v.set_max_latency(Some(100));
        assert_eq!(v.max_latency(), Some(100));
        let at = v.validate_frame(None, 1, Some(true), Some(100));
        assert!(
            !at.late && at.is_valid(),
            "the maximum itself is fresh: {at:?}"
        );
        let over = v.validate_frame(None, 2, Some(true), Some(101));
        assert!(over.late && !over.is_valid(), "{over:?}");
        // Late is per frame: the sequence still advanced, so the next
        // fresh frame is valid again.
        let next = v.validate_frame(None, 3, Some(true), Some(5));
        assert!(!next.late && next.is_valid(), "{next:?}");
        assert_eq!(next.gap, 0);
    }

    #[test]
    fn a_stated_bound_with_no_judgeable_age_is_late() {
        let mut v = SafetyValidator::new();
        v.set_max_latency(Some(100));
        let unknown = v.validate_frame(None, 1, Some(true), None);
        assert!(unknown.late && !unknown.is_valid(), "{unknown:?}");
        // `validate_from` carries no age at all.
        let ageless = v.validate_from(None, 2, Some(true));
        assert!(ageless.late, "{ageless:?}");
        v.set_max_latency(None);
        assert!(!v.validate_from(None, 3, Some(true)).late);
    }

    #[test]
    fn validator_same_gid_going_backwards_is_a_duplicate() {
        let mut v = SafetyValidator::new();
        for seq in 1..=100 {
            v.validate_from(Some(&A), seq, Some(true));
        }
        let s = v.validate_from(Some(&A), 7, Some(true));
        assert!(s.duplicate && !s.publisher_changed, "{s:?}");
    }

    #[test]
    fn validator_without_a_gid_keeps_one_sequence() {
        let mut v = SafetyValidator::new();
        for seq in 1..=100 {
            v.validate(seq, Some(true));
        }
        // No identity to tell a restart from a replay: still a duplicate.
        let s = v.validate(1, Some(true));
        assert!(s.duplicate && !s.publisher_changed, "{s:?}");
        // A first GID after GID-less frames is recorded, not a change.
        let s = v.validate_from(Some(&A), 101, Some(true));
        assert!(s.is_valid() && !s.publisher_changed, "{s:?}");
    }

    #[test]
    fn validator_reset_forgets_the_publisher() {
        let mut v = SafetyValidator::new();
        v.validate_from(Some(&A), 5, Some(true));
        v.reset();
        let s = v.validate_from(Some(&B), 1, Some(true));
        assert!(s.is_valid() && !s.publisher_changed, "{s:?}");
    }

    #[test]
    fn validator_duplicate_detection() {
        let mut v = SafetyValidator::new();
        v.validate(0, Some(true)); // expect 1
        v.validate(1, Some(true)); // expect 2
        v.validate(2, Some(true)); // expect 3

        // Receive seq 1 again (duplicate)
        let status = v.validate(1, Some(true));
        assert!(status.duplicate);
        assert!(!status.is_valid());
    }

    #[test]
    fn validator_crc_failure() {
        let mut v = SafetyValidator::new();
        let status = v.validate(0, Some(false));
        assert!(!status.is_valid());
        assert_eq!(status.crc_valid, Some(false));
    }

    #[test]
    fn validator_no_crc_interop() {
        // Messages from non-safety publishers have no CRC. The sample is
        // delivered and its sequence tracked, but it was never checked, so it
        // is not valid (issue 2487).
        let mut v = SafetyValidator::new();
        let status = v.validate(0, None);
        assert_eq!((status.gap, status.duplicate), (0, false));
        assert!(!status.is_valid());
        assert_eq!(status.crc_valid, None);
    }

    #[test]
    fn validator_reset() {
        let mut v = SafetyValidator::new();
        v.validate(0, Some(true));
        v.validate(1, Some(true));

        v.reset();

        // After reset, seq 0 is treated as first message again
        let status = v.validate(0, Some(true));
        assert!(status.is_valid());
        assert_eq!(status.gap, 0);
    }

    #[test]
    fn validator_recovery_after_gap() {
        let mut v = SafetyValidator::new();
        v.validate(0, Some(true)); // expect 1

        // Gap: skip to 5
        let status = v.validate(5, Some(true));
        assert_eq!(status.gap, 4);

        // Next message is 6 → normal again
        let status = v.validate(6, Some(true));
        assert!(status.is_valid());
    }

    // --- Ghost model correspondence tests ---

    #[test]
    fn ghost_integrity_status_correspondence() {
        use nros_ghost_types::IntegrityStatusGhost;

        // Case 1: Valid with CRC ok
        let prod = IntegrityStatus {
            gap: 0,
            duplicate: false,
            crc_valid: Some(true),
            publisher_changed: false,
            age_ms: None,
            ahead_ms: 0,
            late: false,
        };
        let ghost = IntegrityStatusGhost {
            gap: prod.gap,
            duplicate: prod.duplicate,
            crc_known: prod.crc_valid.is_some(),
            crc_ok: prod.crc_valid == Some(true),
            late: prod.late,
        };
        assert_eq!(ghost.gap, 0);
        assert!(!ghost.duplicate);
        assert!(ghost.crc_known);
        assert!(ghost.crc_ok);

        // Case 2: CRC mismatch
        let prod = IntegrityStatus {
            gap: 0,
            duplicate: false,
            crc_valid: Some(false),
            publisher_changed: false,
            age_ms: None,
            ahead_ms: 0,
            late: false,
        };
        let ghost = IntegrityStatusGhost {
            gap: prod.gap,
            duplicate: prod.duplicate,
            crc_known: prod.crc_valid.is_some(),
            crc_ok: prod.crc_valid == Some(true),
            late: prod.late,
        };
        assert!(ghost.crc_known);
        assert!(!ghost.crc_ok);

        // Case 3: No CRC (interop)
        let prod = IntegrityStatus {
            gap: 0,
            duplicate: false,
            crc_valid: None,
            publisher_changed: false,
            age_ms: None,
            ahead_ms: 0,
            late: false,
        };
        let ghost = IntegrityStatusGhost {
            gap: prod.gap,
            duplicate: prod.duplicate,
            crc_known: prod.crc_valid.is_some(),
            crc_ok: prod.crc_valid == Some(true),
            late: prod.late,
        };
        assert!(!ghost.crc_known);
        assert!(!ghost.crc_ok);

        // Verify is_valid correspondence for all cases
        // is_valid: gap == 0 && !duplicate && crc_valid == Some(true) && !late
        // ghost:    gap == 0 && !duplicate && crc_known && crc_ok && !late
        let cases: &[(i64, bool, Option<bool>, bool)] = &[
            (0, false, Some(true), false),  // valid
            (0, false, Some(false), false), // invalid: CRC bad
            (0, false, None, false),        // invalid: no CRC, not checked
            (3, false, Some(true), false),  // invalid: gap
            (0, true, Some(true), false),   // invalid: duplicate
            (0, false, Some(true), true),   // invalid: late
        ];
        for &(gap, duplicate, crc_valid, late) in cases {
            let prod = IntegrityStatus {
                gap,
                duplicate,
                crc_valid,
                publisher_changed: false,
                age_ms: None,
                ahead_ms: 0,
                late,
            };
            let ghost = IntegrityStatusGhost {
                gap: prod.gap,
                duplicate: prod.duplicate,
                crc_known: prod.crc_valid.is_some(),
                crc_ok: prod.crc_valid == Some(true),
                late: prod.late,
            };
            let prod_valid = prod.is_valid();
            let ghost_valid = ghost.gap == 0
                && !ghost.duplicate
                && ghost.crc_known
                && ghost.crc_ok
                && !ghost.late;
            assert_eq!(
                prod_valid, ghost_valid,
                "Mismatch for gap={}, dup={}, crc={:?}, late={}: prod={}, ghost={}",
                gap, duplicate, crc_valid, late, prod_valid, ghost_valid
            );
        }
    }

    #[test]
    fn ghost_validator_correspondence() {
        use nros_ghost_types::SafetyValidatorGhost;

        // Initial state
        let v = SafetyValidator::new();
        let ghost = SafetyValidatorGhost {
            expected_seq: v.expected_seq,
            initialized: v.initialized,
        };
        assert_eq!(ghost.expected_seq, 0);
        assert!(!ghost.initialized);

        // After first message (seq 5)
        let mut v = SafetyValidator::new();
        let status = v.validate(5, Some(true));
        let ghost = SafetyValidatorGhost {
            expected_seq: v.expected_seq,
            initialized: v.initialized,
        };
        assert_eq!(ghost.expected_seq, 6);
        assert!(ghost.initialized);
        assert_eq!(status.gap, 0);

        // Normal message (seq 6)
        let status = v.validate(6, Some(true));
        let ghost = SafetyValidatorGhost {
            expected_seq: v.expected_seq,
            initialized: v.initialized,
        };
        assert_eq!(ghost.expected_seq, 7);
        assert!(status.gap == 0 && !status.duplicate);

        // Gap (seq 10, expected 7 → gap 3)
        let status = v.validate(10, Some(true));
        let ghost = SafetyValidatorGhost {
            expected_seq: v.expected_seq,
            initialized: v.initialized,
        };
        assert_eq!(ghost.expected_seq, 11);
        assert_eq!(status.gap, 3);

        // Duplicate (seq 5, expected 11)
        let status = v.validate(5, Some(true));
        let ghost_after_dup = SafetyValidatorGhost {
            expected_seq: v.expected_seq,
            initialized: v.initialized,
        };
        // expected_seq unchanged on duplicate
        assert_eq!(ghost_after_dup.expected_seq, ghost.expected_seq);
        assert!(status.duplicate);
    }
}
