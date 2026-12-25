//! E2E companion frames for C and C++ nodes: which topics are received as
//! companion frames, and the function told about every frame that cannot be
//! delivered.
//!
//! A stock ROS 2 publisher protected by the companion library sends each
//! message of a protected topic again as a frame on `/si/e2e` plus the topic
//! name. A callback subscription on a topic listed here receives those frames
//! instead, checks each one and delivers the original message to the
//! unchanged callback; a validated callback also gets the verdict. A frame
//! that cannot be delivered (cut, corrupted, or carrying another Data ID) is
//! never dropped silently: it is passed to the fault callback, on the thread
//! that took it, in arrival order.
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
    /// `RCLC_E2E_COMPANION_PLAIN_DENY` or `RCLC_E2E_COMPANION_PLAIN_ALLOW`.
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
}

/// A companion frame that could not be delivered.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct rclc_e2e_companion_fault_t {
    /// The original topic (not the companion topic), NUL terminated. Valid
    /// only during the callback.
    pub topic: *const c_char,
    /// Why the frame was refused.
    pub kind: rclc_e2e_companion_fault_kind_t,
    /// `RCLC_E2E_COMPANION_LENGTH_MISMATCH`: the payload bytes the header declares; else 0.
    pub declared: u32,
    /// `RCLC_E2E_COMPANION_SHORT_HEADER` and `RCLC_E2E_COMPANION_LENGTH_MISMATCH`: the bytes received; else 0.
    pub received: u32,
    /// `RCLC_E2E_COMPANION_WRONG_DATA_ID`: the Data ID the frame carries; else 0.
    pub carried: u16,
    /// `RCLC_E2E_COMPANION_WRONG_DATA_ID`: the Data ID the subscription expects; else 0.
    pub expected: u16,
    /// Frames this subscription has refused so far, this one included.
    pub refused: u32,
}

/// The function told about every companion frame a subscription refuses.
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
/// the three `RCLC_E2E_COMPANION_PLAIN_*` values, and `RCL_RET_UNSUPPORTED`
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
        if row.plain > RCLC_E2E_COMPANION_PLAIN_ALLOW {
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
    use nros_rmw::companion::FrameFault;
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
    let (kind, declared, received, carried, expected) = match f.fault {
        FrameFault::ShortHeader { received } => {
            (RCLC_E2E_COMPANION_SHORT_HEADER, 0, sat(received), 0, 0)
        }
        FrameFault::LengthMismatch { declared, received } => (
            RCLC_E2E_COMPANION_LENGTH_MISMATCH,
            declared,
            sat(received),
            0,
            0,
        ),
        FrameFault::CrcMismatch => (RCLC_E2E_COMPANION_CRC_MISMATCH, 0, 0, 0, 0),
        FrameFault::WrongDataId { carried, expected } => {
            (RCLC_E2E_COMPANION_WRONG_DATA_ID, 0, 0, carried, expected)
        }
    };
    let fault = rclc_e2e_companion_fault_t {
        topic: name.as_ptr() as *const c_char,
        kind,
        declared,
        received,
        carried,
        expected,
        refused: f.refused,
    };
    // SAFETY: `fault` and its topic live until the call returns; `context` is
    // what the caller registered.
    unsafe { cb(&fault, CONTEXT.load(Ordering::Acquire)) };
}

/// Set the function told about every companion frame a subscription refuses
/// (with `context` passed back), or clear it with NULL. It runs inside the
/// subscription's take, on the executor's thread, so refusals are reported
/// in arrival order between the messages delivered around them. Refusals are
/// also logged (the first, then every 64th) whether or not a callback is set.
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
    use nros_rmw::companion::{CompanionFault, FrameFault, report_fault};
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
                plain: 3,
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

    /// (topic, kind, carried, expected, refused, context) per call.
    type Seen = (String, u32, u16, u16, u32, usize);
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
        ));
    }

    #[test]
    fn a_refused_frame_reaches_the_c_callback_with_its_reason_and_context() {
        let ctx = 0x5eed_usize as *mut c_void;
        assert_eq!(
            unsafe { rclc_e2e_companion_set_fault_callback(Some(record), ctx) },
            RCL_RET_OK
        );
        report_fault(&CompanionFault {
            topic: "/c_companion/gear_cmd",
            fault: FrameFault::WrongDataId {
                carried: 0xFEFE,
                expected: 0x0107,
            },
            refused: 3,
        });
        assert_eq!(
            unsafe { rclc_e2e_companion_set_fault_callback(None, core::ptr::null_mut()) },
            RCL_RET_OK
        );
        report_fault(&CompanionFault {
            topic: "/c_companion/gear_cmd",
            fault: FrameFault::CrcMismatch,
            refused: 4,
        });
        assert_eq!(
            *SEEN.lock().unwrap(),
            vec![(
                "/c_companion/gear_cmd".to_string(),
                rclc_e2e_companion_fault_kind_t::RCLC_E2E_COMPANION_WRONG_DATA_ID as u32,
                0xFEFE,
                0x0107,
                3,
                0x5eed
            )],
            "one call, with the reason, the Data IDs, the count and the context; none once cleared"
        );
    }
}
