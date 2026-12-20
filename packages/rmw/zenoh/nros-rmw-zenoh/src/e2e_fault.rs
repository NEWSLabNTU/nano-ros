//! Test-only E2E fault injection on a publisher.
//!
//! A test that exercises a subscriber's E2E checks needs each fault on the
//! wire from a real publisher: a corrupted payload, a repeated sample, two
//! samples out of order, a lost sample. [`inject_next`] arms one fault for the
//! next sample this process publishes on a topic; the publisher applies it to
//! the sequence number and CRC it attaches, and the subscriber's
//! `IntegrityStatus` reports it.
//!
//! Present only with the `e2e-fault-injection` feature, which requires
//! `safety-e2e` and is meant for test fixtures: no image built without it
//! carries any of this.

// GitHub #7297.

use portable_atomic::{AtomicU8, AtomicU32, Ordering};

/// One fault, applied to the next sample published on the armed topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum E2eFault {
    /// The sample's CRC does not match its payload, as a payload corrupted
    /// after the CRC was computed. The subscriber reports `crc_valid ==
    /// Some(false)`.
    Corrupt,
    /// The sample carries the previous sample's sequence number, and the
    /// counter does not advance. The subscriber reports `duplicate`, and the
    /// sample after it is in sequence.
    Repeat,
    /// The sample and the one after it go out with their sequence numbers
    /// swapped. The subscriber reports a gap of 1 on the first and
    /// `duplicate` on the second; the sample after both is in sequence.
    Reorder,
    /// The sample is not sent, but its sequence number is used up. The
    /// subscriber reports a gap of 1 on the next sample.
    Loss,
}

const NONE: u8 = 0;
const CORRUPT: u8 = 1;
const REPEAT: u8 = 2;
const REORDER: u8 = 3;
const LOSS: u8 = 4;
/// The second sample of a [`E2eFault::Reorder`].
const REORDER_SECOND: u8 = 5;

static PENDING: AtomicU8 = AtomicU8::new(NONE);
static TOPIC: AtomicU32 = AtomicU32::new(0);

/// FNV-1a over the topic name, never 0 (0 means "nothing armed").
fn topic_key(topic: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in topic.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h.max(1)
}

/// Arm `fault` for the next sample this process publishes on `topic` (the
/// name the publisher was created with, e.g. `/chatter`). One fault is armed
/// at a time: arming another replaces it.
pub fn inject_next(topic: &str, fault: E2eFault) {
    let code = match fault {
        E2eFault::Corrupt => CORRUPT,
        E2eFault::Repeat => REPEAT,
        E2eFault::Reorder => REORDER,
        E2eFault::Loss => LOSS,
    };
    PENDING.store(NONE, Ordering::SeqCst);
    TOPIC.store(topic_key(topic), Ordering::SeqCst);
    PENDING.store(code, Ordering::SeqCst);
}

/// No fault is armed or in progress: the last one armed has been applied.
pub fn is_idle() -> bool {
    PENDING.load(Ordering::SeqCst) == NONE
}

/// What the publisher does with the sample it is about to stamp.
pub(crate) enum Stamp {
    /// Send it with this sequence number, its CRC XORed with `crc_xor`.
    Send { seq: i64, crc_xor: u32 },
    /// Do not send it.
    Drop,
}

/// The stamp for the next sample on `topic`. `next` takes the next sequence
/// number from the publisher's counter (advancing it), `last` reads the last
/// one taken.
pub(crate) fn stamp(topic: &str, next: impl FnOnce() -> i64, last: impl FnOnce() -> i64) -> Stamp {
    let armed = PENDING.load(Ordering::SeqCst);
    if armed == NONE || TOPIC.load(Ordering::SeqCst) != topic_key(topic) {
        return Stamp::Send {
            seq: next(),
            crc_xor: 0,
        };
    }
    let (after, stamp) = match armed {
        CORRUPT => (
            NONE,
            Stamp::Send {
                seq: next(),
                crc_xor: u32::MAX,
            },
        ),
        REPEAT => (
            NONE,
            Stamp::Send {
                seq: last(),
                crc_xor: 0,
            },
        ),
        REORDER => (
            REORDER_SECOND,
            Stamp::Send {
                seq: next() + 1,
                crc_xor: 0,
            },
        ),
        REORDER_SECOND => (
            NONE,
            Stamp::Send {
                seq: next() - 1,
                crc_xor: 0,
            },
        ),
        _ => {
            let _ = next();
            (NONE, Stamp::Drop)
        }
    };
    PENDING.store(after, Ordering::SeqCst);
    stamp
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;

    /// The sequence numbers a run of `n` samples goes out with, `fault`
    /// armed before the second; `None` for a sample not sent.
    fn run(topic: &str, fault: E2eFault, n: usize) -> heapless::Vec<Option<i64>, 8> {
        let counter = Cell::new(0i64);
        let mut out = heapless::Vec::new();
        for k in 0..n {
            if k == 1 {
                inject_next("/armed", fault);
            }
            let s = stamp(
                topic,
                || {
                    counter.set(counter.get() + 1);
                    counter.get()
                },
                || counter.get(),
            );
            let _ = out.push(match s {
                Stamp::Send { seq, .. } => Some(seq),
                Stamp::Drop => None,
            });
        }
        out
    }

    // One test, so the process-wide slot is never shared between threads.
    #[test]
    fn each_fault_stamps_what_its_subscriber_must_see() {
        assert_eq!(
            run("/armed", E2eFault::Repeat, 4),
            [Some(1), Some(1), Some(2), Some(3)]
        );
        assert_eq!(
            run("/armed", E2eFault::Reorder, 4),
            [Some(1), Some(3), Some(2), Some(4)]
        );
        assert_eq!(
            run("/armed", E2eFault::Loss, 4),
            [Some(1), None, Some(3), Some(4)]
        );
        assert_eq!(
            run("/armed", E2eFault::Corrupt, 3),
            [Some(1), Some(2), Some(3)]
        );
        assert!(is_idle());
        // Another topic is untouched, and the fault stays armed for its own.
        assert_eq!(
            run("/other", E2eFault::Loss, 3),
            [Some(1), Some(2), Some(3)]
        );
        assert!(!is_idle());
        let _ = run("/armed", E2eFault::Loss, 1);
        PENDING.store(NONE, Ordering::SeqCst);
    }
}
