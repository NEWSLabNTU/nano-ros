//! E2E companion frames for C and C++ nodes: which topics are received as
//! companion frames, and the function told about every frame that is not
//! valid.
//!
//! A stock ROS 2 publisher protected by the companion library sends each
//! message of a protected topic again as a frame on `/si/e2e` plus the topic
//! name. A callback subscription on a topic listed here receives those frames
//! instead, checks each one and delivers the original message to the
//! unchanged callback; a validated callback also gets the verdict. A frame
//! that is not valid is never dropped silently: one that cannot be delivered
//! (cut, corrupted, or carrying another Data ID) and one whose message is
//! repeated, late, after a loss or from another publisher are each passed to
//! the fault callback once, on the thread that took it, in arrival order. A
//! plain callback is not handed a repeated or late message.
//!
//! Requires the `safety-e2e` capability (`NROS_SAFETY_E2E=ON`). A polling
//! subscription on a listed topic is refused: its buffer has no room for the
//! frame.
// GitHub #7352 (the C/C++ half of #7325).

use core::{
    ffi::{CStr, c_char, c_void},
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering},
};

use crate::error::{RCL_RET_INVALID_ARGUMENT, RCL_RET_OK, RCL_RET_UNSUPPORTED, rcl_ret_t};

/// One topic received as E2E companion frames.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rclc_e2e_companion_topic_t {
    /// The original topic, fully resolved (`"/planning/trajectory"`), NUL
    /// terminated.
    pub topic: *const c_char,
    /// The Data ID its frames carry.
    pub data_id: u16,
    /// What a plain subscription on this topic gets (one registered without
    /// the `_validated` form, so never told about a refused frame):
    /// `RCLC_E2E_COMPANION_PLAIN_WARN` (0, a row that leaves it out),
    /// `RCLC_E2E_COMPANION_PLAIN_DENY`, `RCLC_E2E_COMPANION_PLAIN_ALLOW` or
    /// `RCLC_E2E_COMPANION_PLAIN_DENY_WITHOUT_SINK`.
    /// A generated entry sets it from the image's lint level (NROS-0067).
    pub plain: u8,
}

/// A plain subscription on the topic is created, and a warning is logged
/// once.
pub const RCLC_E2E_COMPANION_PLAIN_WARN: u8 = 0;
/// A plain subscription on the topic is refused (`RCLC_RET_REJECTED`).
pub const RCLC_E2E_COMPANION_PLAIN_DENY: u8 = 1;
/// A plain subscription on the topic is created, with nothing logged.
pub const RCLC_E2E_COMPANION_PLAIN_ALLOW: u8 = 2;
/// A plain subscription on the topic is created only if the fault callback
/// (`rclc_e2e_companion_set_fault_callback`) is installed by then, so every
/// sample withheld from it is reported; refused otherwise. What a topic a
/// subscriber requires gets.
pub const RCLC_E2E_COMPANION_PLAIN_DENY_WITHOUT_SINK: u8 = 3;

/// Why a companion frame could not be delivered.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum rclc_e2e_companion_fault_kind_t {
    /// Shorter than the frame header, or not a companion frame at all.
    RCLC_E2E_COMPANION_SHORT_HEADER = 1,
    /// The payload is not as long as the header declares: cut, or padded.
    RCLC_E2E_COMPANION_LENGTH_MISMATCH = 2,
    /// The CRC does not match: corrupted in transit.
    RCLC_E2E_COMPANION_CRC_MISMATCH = 3,
    /// An intact frame carrying another Data ID.
    RCLC_E2E_COMPANION_WRONG_DATA_ID = 4,
    /// A frame that carried a message whose verdict is not valid: see
    /// `lost`, `repeated`, `late`, `age_ms`, `publisher_changed` and
    /// `withheld`.
    RCLC_E2E_COMPANION_JUDGED = 5,
}

/// A companion frame that was not valid: refused (no message delivered), or
/// judged (`RCLC_E2E_COMPANION_JUDGED`: a message whose verdict is not valid).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rclc_e2e_companion_fault_t {
    /// The original topic (not the companion topic), NUL terminated. Valid
    /// only during the callback.
    pub topic: *const c_char,
    /// Why the frame was refused, or `RCLC_E2E_COMPANION_JUDGED`.
    pub kind: rclc_e2e_companion_fault_kind_t,
    /// `RCLC_E2E_COMPANION_LENGTH_MISMATCH`: the payload bytes the header declares; else 0.
    pub declared: u32,
    /// `RCLC_E2E_COMPANION_SHORT_HEADER` and `RCLC_E2E_COMPANION_LENGTH_MISMATCH`: the bytes received; else 0.
    pub received: u32,
    /// `RCLC_E2E_COMPANION_WRONG_DATA_ID`: the Data ID the frame carries; else 0.
    pub carried: u16,
    /// `RCLC_E2E_COMPANION_WRONG_DATA_ID`: the Data ID the subscription expects; else 0.
    pub expected: u16,
    /// Frames this subscription has refused so far, this one included when
    /// it is refused.
    pub refused: u32,
    /// The Data ID the subscription expects (every kind).
    pub data_id: u16,
    /// `RCLC_E2E_COMPANION_JUDGED`: the frame was repeated or reordered.
    pub repeated: bool,
    /// `RCLC_E2E_COMPANION_JUDGED`: older than the subscription's latency
    /// bound, or of unknown age under one.
    pub late: bool,
    /// `RCLC_E2E_COMPANION_JUDGED`: the first frame of another publisher.
    pub publisher_changed: bool,
    /// `RCLC_E2E_COMPANION_JUDGED`: the message was NOT delivered, because
    /// the subscription is a plain one and the frame is repeated or late.
    pub withheld: bool,
    /// `RCLC_E2E_COMPANION_JUDGED`: frames lost just before this one
    /// (saturated); else 0.
    pub lost: u32,
    /// `RCLC_E2E_COMPANION_JUDGED`: the frame's age in ms, or
    /// `RCLC_E2E_COMPANION_AGE_UNKNOWN`; else 0.
    pub age_ms: u32,
    /// Frames this subscription has reported so far, refused or judged, this
    /// one included.
    pub reported: u32,
}

/// `age_ms` of a judged frame whose age cannot be judged.
pub const RCLC_E2E_COMPANION_AGE_UNKNOWN: u32 = u32::MAX;

/// The function told about every companion frame that is not valid.
/// `fault` is valid only during the call; `context` is what was registered.
pub type rclc_e2e_companion_fault_callback_t =
    Option<unsafe extern "C" fn(fault: *const rclc_e2e_companion_fault_t, context: *mut c_void)>;

static TOPICS: AtomicPtr<rclc_e2e_companion_topic_t> = AtomicPtr::new(core::ptr::null_mut());
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// The table's rows, as the lookup reads them.
fn rows() -> &'static [rclc_e2e_companion_topic_t] {
    let p = TOPICS.load(Ordering::Acquire);
    let n = COUNT.load(Ordering::Acquire);
    if p.is_null() || n == 0 {
        return &[];
    }
    // SAFETY: `rclc_e2e_companion_set_table` stores a caller array it has
    // checked, which the caller keeps for the life of the process.
    unsafe { core::slice::from_raw_parts(p, n) }
}

/// The lookup `nros_node::companion` asks: the registered row whose topic is
/// `topic`.
fn lookup(topic: &str) -> Option<nros_node::companion::CompanionRow> {
    rows()
        .iter()
        // SAFETY: every row's `topic` was checked non-NULL and NUL terminated
        // at registration.
        .find(|r| unsafe { CStr::from_ptr(r.topic) }.to_bytes() == topic.as_bytes())
        .map(|r| nros_node::companion::CompanionRow {
            data_id: r.data_id,
            plain: nros_node::companion::PlainSubscription::from_u8(r.plain),
        })
}

/// Set the topics this image receives as E2E companion frames: `count` rows
/// of `topics`, each a fully resolved topic, the Data ID its frames carry and
/// what a plain subscription on it gets. `count == 0` clears the table.
///
/// The array and its strings are not copied: keep them for the life of the
/// process (a `static` array of string literals). Call it before creating
/// any subscription; one created earlier is not affected.
///
/// Returns `RCL_RET_INVALID_ARGUMENT` for a NULL array with rows, or a row
/// whose topic is NULL or not absolute (`/...`) or whose `plain` is not one of
/// the four `RCLC_E2E_COMPANION_PLAIN_*` values, and `RCL_RET_UNSUPPORTED`
/// without the `safety-e2e` capability.
///
/// ```c
/// static const rclc_e2e_companion_topic_t topics[] = {
///     {"/planning/scenario_planning/trajectory", 0x0101},
/// };
/// rclc_e2e_companion_set_table(topics, 1);
/// ```
///
/// # Safety
/// `topics` must point to `count` rows, each `topic` a NUL-terminated string,
/// all valid for the rest of the process.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_e2e_companion_set_table(
    topics: *const rclc_e2e_companion_topic_t,
    count: usize,
) -> rcl_ret_t {
    if !nros_node::companion::ENABLED {
        return RCL_RET_UNSUPPORTED;
    }
    if count == 0 {
        nros_node::companion::set_companion_lookup(None);
        COUNT.store(0, Ordering::Release);
        TOPICS.store(core::ptr::null_mut(), Ordering::Release);
        return RCL_RET_OK;
    }
    if topics.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    // SAFETY: the caller states `topics` holds `count` rows.
    let given = unsafe { core::slice::from_raw_parts(topics, count) };
    for row in given {
        if row.topic.is_null() {
            return RCL_RET_INVALID_ARGUMENT;
        }
        // SAFETY: non-NULL, and the caller states it is NUL terminated.
        let name = unsafe { CStr::from_ptr(row.topic) }.to_bytes();
        if name.first() != Some(&b'/') || core::str::from_utf8(name).is_err() {
            return RCL_RET_INVALID_ARGUMENT;
        }
        if row.plain > RCLC_E2E_COMPANION_PLAIN_DENY_WITHOUT_SINK {
            return RCL_RET_INVALID_ARGUMENT;
        }
    }
    COUNT.store(0, Ordering::Release);
    TOPICS.store(topics as *mut rclc_e2e_companion_topic_t, Ordering::Release);
    COUNT.store(count, Ordering::Release);
    nros_node::companion::set_companion_lookup(Some(lookup));
    RCL_RET_OK
}

static CALLBACK: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static CONTEXT: AtomicPtr<c_void> = AtomicPtr::new(core::ptr::null_mut());

/// Topic bytes a fault carries to C, NUL included; a longer topic is cut.
const TOPIC_COPY: usize = 257;

#[cfg(feature = "safety-e2e")]
fn bridge(f: &nros_rmw::companion::CompanionFault<'_>) {
    use nros_rmw::companion::{FrameFault, Verdict};
    use rclc_e2e_companion_fault_kind_t::*;
    let cb = CALLBACK.load(Ordering::Acquire);
    if cb.is_null() {
        return;
    }
    // SAFETY: only `rclc_e2e_companion_set_fault_callback` stores here, and
    // only a non-NULL callback of this type.
    let cb: unsafe extern "C" fn(*const rclc_e2e_companion_fault_t, *mut c_void) =
        unsafe { core::mem::transmute(cb) };
    let mut name = [0u8; TOPIC_COPY];
    let n = f.topic.len().min(TOPIC_COPY - 1);
    name[..n].copy_from_slice(&f.topic.as_bytes()[..n]);
    let sat = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    let mut fault = rclc_e2e_companion_fault_t {
        topic: name.as_ptr() as *const c_char,
        kind: RCLC_E2E_COMPANION_JUDGED,
        declared: 0,
        received: 0,
        carried: 0,
        expected: 0,
        refused: f.refused,
        data_id: f.data_id,
        repeated: false,
        late: false,
        publisher_changed: false,
        withheld: false,
        lost: 0,
        age_ms: 0,
        reported: f.reported,
    };
    match f.verdict {
        Verdict::Refused(FrameFault::ShortHeader { received }) => {
            fault.kind = RCLC_E2E_COMPANION_SHORT_HEADER;
            fault.received = sat(received);
        }
        Verdict::Refused(FrameFault::LengthMismatch { declared, received }) => {
            fault.kind = RCLC_E2E_COMPANION_LENGTH_MISMATCH;
            fault.declared = declared;
            fault.received = sat(received);
        }
        Verdict::Refused(FrameFault::CrcMismatch) => {
            fault.kind = RCLC_E2E_COMPANION_CRC_MISMATCH;
        }
        Verdict::Refused(FrameFault::WrongDataId { carried, expected }) => {
            fault.kind = RCLC_E2E_COMPANION_WRONG_DATA_ID;
            fault.carried = carried;
            fault.expected = expected;
        }
        Verdict::Judged(j) => {
            fault.repeated = j.repeated;
            fault.late = j.late;
            fault.publisher_changed = j.publisher_changed;
            fault.withheld = j.withheld;
            fault.lost = u32::try_from(j.lost).unwrap_or(u32::MAX);
            fault.age_ms = j.age_ms.unwrap_or(RCLC_E2E_COMPANION_AGE_UNKNOWN);
        }
    }
    // SAFETY: `fault` and its topic live until the call returns; `context` is
    // what the caller registered.
    unsafe { cb(&fault, CONTEXT.load(Ordering::Acquire)) };
}

/// Set the function told about every companion frame that is not valid
/// (with `context` passed back), or clear it with NULL: each refused frame,
/// and each frame whose message has a verdict that is not valid
/// (`RCLC_E2E_COMPANION_JUDGED`), once. It runs inside the subscription's
/// take, on the executor's thread, so frames are reported in arrival order
/// between the messages delivered around them. Every report is also logged
/// (the first, then every 64th) whether or not a callback is set.
///
/// Returns `RCL_RET_UNSUPPORTED` without the `safety-e2e` capability.
///
/// # Safety
/// `callback`, when non-NULL, must be safe to call with any `context` it was
/// registered with, from the executor's thread, until it is replaced.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_e2e_companion_set_fault_callback(
    callback: rclc_e2e_companion_fault_callback_t,
    context: *mut c_void,
) -> rcl_ret_t {
    #[cfg(feature = "safety-e2e")]
    {
        CONTEXT.store(context, Ordering::Release);
        match callback {
            Some(cb) => {
                CALLBACK.store(cb as *mut (), Ordering::Release);
                nros_rmw::companion::set_fault_hook(Some(bridge));
            }
            None => {
                nros_rmw::companion::set_fault_hook(None);
                CALLBACK.store(core::ptr::null_mut(), Ordering::Release);
            }
        }
        RCL_RET_OK
    }
    #[cfg(not(feature = "safety-e2e"))]
    {
        let _ = (callback, context, TOPIC_COPY, &CALLBACK, &CONTEXT);
        RCL_RET_UNSUPPORTED
    }
}

/// Mark this image's time base valid or invalid, for every E2E age check.
///
/// A clock that reads a plausible date can still be wrong: not yet
/// synchronised, or just stepped. While the time base is invalid, every
/// message age is unknown, so a subscription with a latency bound reads each
/// message as late: reported, never passed. That covers companion frames and
/// nano-ros's own frames. Call it again with `true` once the time base is
/// trusted. Valid by default.
///
/// Returns `RCL_RET_UNSUPPORTED` without the `safety-e2e` capability.
// GitHub #7720.
#[unsafe(no_mangle)]
pub extern "C" fn rclc_e2e_set_time_base_valid(valid: bool) -> rcl_ret_t {
    #[cfg(feature = "safety-e2e")]
    {
        nros_rmw::set_time_base_valid(valid);
        RCL_RET_OK
    }
    #[cfg(not(feature = "safety-e2e"))]
    {
        let _ = valid;
        RCL_RET_UNSUPPORTED
    }
}

#[cfg(all(test, feature = "safety-e2e"))]
mod tests {
    extern crate std;
    use super::*;
    use nros_rmw::companion::{CompanionFault, FrameFault, Judged, Verdict, report_fault};
    use std::{
        string::{String, ToString},
        vec,
        vec::Vec,
    };

    // GitHub #7720.
    #[test]
    fn the_time_base_setter_reaches_the_age_check() {
        assert_eq!(rclc_e2e_set_time_base_valid(false), RCL_RET_OK);
        assert!(!nros_rmw::time_base_valid());
        let now = nros_rmw::FRESHNESS_STAMP_FLOOR_NS + 86_400_000_000_000;
        assert_eq!(nros_rmw::frame_age_ms(now - 5_000_000, now), None);
        assert_eq!(rclc_e2e_set_time_base_valid(true), RCL_RET_OK);
        assert_eq!(nros_rmw::frame_age_ms(now - 5_000_000, now), Some(5));
    }

    #[test]
    fn the_table_is_checked_installed_and_cleared() {
        // Kept for the rest of the test process, as the C contract asks.
        let rows: &'static [rclc_e2e_companion_topic_t] =
            std::boxed::Box::leak(std::boxed::Box::new([rclc_e2e_companion_topic_t {
                topic: c"/c_companion/trajectory".as_ptr(),
                data_id: 0x0101,
                plain: RCLC_E2E_COMPANION_PLAIN_DENY,
            }]));
        let relative: &'static [rclc_e2e_companion_topic_t] =
            std::boxed::Box::leak(std::boxed::Box::new([rclc_e2e_companion_topic_t {
                topic: c"relative".as_ptr(),
                data_id: 1,
                plain: RCLC_E2E_COMPANION_PLAIN_WARN,
            }]));
        // GitHub #7556 follow-up -- a plain level no constant names.
        let unknown_level: &'static [rclc_e2e_companion_topic_t] =
            std::boxed::Box::leak(std::boxed::Box::new([rclc_e2e_companion_topic_t {
                topic: c"/c_companion/trajectory".as_ptr(),
                data_id: 1,
                plain: RCLC_E2E_COMPANION_PLAIN_DENY_WITHOUT_SINK + 1,
            }]));
        unsafe {
            assert_eq!(
                rclc_e2e_companion_set_table(core::ptr::null(), 1),
                RCL_RET_INVALID_ARGUMENT
            );
            assert_eq!(
                rclc_e2e_companion_set_table(relative.as_ptr(), 1),
                RCL_RET_INVALID_ARGUMENT,
                "a relative topic matches nothing, so it is refused"
            );
            assert_eq!(
                rclc_e2e_companion_set_table(unknown_level.as_ptr(), 1),
                RCL_RET_INVALID_ARGUMENT,
                "a plain level outside the three is refused"
            );
            assert_eq!(rclc_e2e_companion_set_table(rows.as_ptr(), 1), RCL_RET_OK);
        }
        assert_eq!(
            nros_node::companion::companion_row("/c_companion/trajectory"),
            Some(nros_node::companion::CompanionRow {
                data_id: 0x0101,
                plain: nros_node::companion::PlainSubscription::Deny,
            }),
            "the row's plain level reaches the executor"
        );
        assert_eq!(
            nros_node::companion::companion_data_id("/c_companion/other"),
            None
        );
        assert_eq!(
            unsafe { rclc_e2e_companion_set_table(core::ptr::null(), 0) },
            RCL_RET_OK
        );
        assert_eq!(
            nros_node::companion::companion_data_id("/c_companion/trajectory"),
            None,
            "count 0 clears the table"
        );
    }

    /// (topic, kind, carried, expected, refused, context, data_id,
    /// (repeated, late, withheld), lost, age_ms, reported) per call.
    type Seen = (
        String,
        u32,
        u16,
        u16,
        u32,
        usize,
        u16,
        (bool, bool, bool),
        u32,
        u32,
        u32,
    );
    static SEEN: std::sync::Mutex<Vec<Seen>> = std::sync::Mutex::new(Vec::new());

    unsafe extern "C" fn record(fault: *const rclc_e2e_companion_fault_t, context: *mut c_void) {
        let f = unsafe { &*fault };
        let topic = unsafe { CStr::from_ptr(f.topic) }
            .to_str()
            .unwrap()
            .to_string();
        SEEN.lock().unwrap().push((
            topic,
            f.kind as u32,
            f.carried,
            f.expected,
            f.refused,
            context as usize,
            f.data_id,
            (f.repeated, f.late, f.withheld),
            f.lost,
            f.age_ms,
            f.reported,
        ));
    }

    #[test]
    fn every_report_reaches_the_c_callback_with_its_verdict_and_context() {
        let ctx = 0x5eed_usize as *mut c_void;
        assert_eq!(
            unsafe { rclc_e2e_companion_set_fault_callback(Some(record), ctx) },
            RCL_RET_OK
        );
        report_fault(&CompanionFault {
            topic: "/c_companion/gear_cmd",
            data_id: 0x0107,
            verdict: Verdict::Refused(FrameFault::WrongDataId {
                carried: 0xFEFE,
                expected: 0x0107,
            }),
            refused: 3,
            reported: 3,
        });
        // GitHub #7719 -- a judged frame: late of unknown age, withheld.
        report_fault(&CompanionFault {
            topic: "/c_companion/gear_cmd",
            data_id: 0x0107,
            verdict: Verdict::Judged(Judged {
                lost: 2,
                repeated: false,
                late: true,
                age_ms: None,
                publisher_changed: false,
                withheld: true,
            }),
            refused: 3,
            reported: 4,
        });
        assert_eq!(
            unsafe { rclc_e2e_companion_set_fault_callback(None, core::ptr::null_mut()) },
            RCL_RET_OK
        );
        report_fault(&CompanionFault {
            topic: "/c_companion/gear_cmd",
            data_id: 0x0107,
            verdict: Verdict::Refused(FrameFault::CrcMismatch),
            refused: 4,
            reported: 5,
        });
        assert_eq!(
            *SEEN.lock().unwrap(),
            vec![
                (
                    "/c_companion/gear_cmd".to_string(),
                    rclc_e2e_companion_fault_kind_t::RCLC_E2E_COMPANION_WRONG_DATA_ID as u32,
                    0xFEFE,
                    0x0107,
                    3,
                    0x5eed,
                    0x0107,
                    (false, false, false),
                    0,
                    0,
                    3,
                ),
                (
                    "/c_companion/gear_cmd".to_string(),
                    rclc_e2e_companion_fault_kind_t::RCLC_E2E_COMPANION_JUDGED as u32,
                    0,
                    0,
                    3,
                    0x5eed,
                    0x0107,
                    (false, true, true),
                    2,
                    RCLC_E2E_COMPANION_AGE_UNKNOWN,
                    4,
                ),
            ],
            "one call per report, with the reason, the Data IDs, the verdict, the counts and \
             the context; none once cleared"
        );
    }
}
