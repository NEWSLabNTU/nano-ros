//! Application trace markers: one `(marker_id, arg)` event that the
//! APPLICATION places, emitted through the same installed sink the executor's
//! own callback events go to.
//!
//! The id space is shared with the executor's events, so the application gets
//! a reserved block of its own:
//!
//! | ids        | owner                                                  |
//! |------------|--------------------------------------------------------|
//! | 0          | reserved: what a zeroed id reads as; never emitted     |
//! | 1 ..= 15   | the APPLICATION ([`APP_MARKER_FIRST`]..=[`APP_MARKER_LAST`]) |
//! | 16 and up  | the executor (16-27 emitted, 32 and 34 reserved; the block grows upward) |
//!
//! An id outside the application block is REFUSED, never clamped: a clamped
//! id would land on another marker's meaning, and a capture with confidently
//! wrong labels is worse than one with a gap.
//!
//! The range check and the error type are ungated, so a caller needs no `cfg`
//! and an image built without callback tracing still validates its ids. The
//! emission itself only happens with the `trace-callbacks` feature and an
//! installed sink. With no sink installed, [`emit_app_marker`] costs the range
//! compare, one atomic load and one branch; without the feature, the range
//! compare alone.

// Issue 2641 (GitHub #4009). Why 1..=15: `callback_trace` started the
// executor's block at 16 "rather than 8 so those keep room to grow
// contiguously" -- ids 1..7 were already the safety island's hand-placed
// phase markers (`sys_trace_app_marker` called directly), and 8..15 is the
// room that sentence left them. Choosing that block means every capture
// already taken with ids 1..7 keeps its meaning, and no executor id (16-27,
// growing upward) can ever be reached by an application call.

/// First application marker id.
pub const APP_MARKER_FIRST: u32 = 1;
/// Last application marker id. Ids from 16 up belong to the executor.
pub const APP_MARKER_LAST: u32 = 15;

// The executor's own marker ids. They were defined in `callback_trace`, which
// builds only with `trace-callbacks`; here they build in every configuration,
// so the marker table shipped as data (`data/trace-markers.json`, #6097) is
// checked against them in every lane. `callback_trace` re-exports them. The
// violation ids (21-24) sit beside the rule table in `monitor`.
//
// Never renumber: captured traces carry these ids, and a decoder keys on them.

/// Callback registration, once per callback: `handle << 8 | kind`
/// (`wire_kind`). Followed by its name chunks ([`MARKER_NAME`]).
pub const MARKER_REGISTER: u32 = 16;
/// Legacy untagged name chunk: 4 bytes, bound to the register event it
/// FOLLOWED. Never emitted any more, and reserved rather than reused so a
/// decoder can still read a capture taken before names carried their handle.
#[allow(dead_code)]
pub const MARKER_NAME_LEGACY: u32 = 17;
/// Callback start, immediately before the callback is invoked: `handle`.
pub const MARKER_START: u32 = 18;
/// Callback end, immediately after it returns: `handle`.
pub const MARKER_END: u32 = 19;
/// Name chunk, `handle << 24 | 3 bytes`.
///
/// A NEW id rather than a new payload under the old one. Redefining what 17
/// means would silently reinterpret every capture already taken with it --
/// precisely the failure this instrumentation exists to prevent, and the same
/// reason the application marker enum reserves its retired values.
pub const MARKER_NAME: u32 = 20;
/// One sample taken for a subscription:
/// `handle << 24 | take seq` (seq image-wide, low 24 bits).
pub const MARKER_TAKE: u32 = 25;
/// The taken sample's `stamp.sec`, after a [`MARKER_TAKE`].
pub const MARKER_TAKE_STAMP_SEC: u32 = 26;
/// The taken sample's `stamp.nanosec`, after a
/// [`MARKER_TAKE_STAMP_SEC`].
pub const MARKER_TAKE_STAMP_NSEC: u32 = 27;

// 28..=31 are RFC-0142 D1's job and budget events (phase-575), which
// `monitor`/the budget server will define; nothing here may take them.
//
// GitHub #7073 -- a callback's release, for the host's response-time reading
// (`nros trace show --observed`). Both are RESERVED: the layout is frozen and
// the table says so, but the executor does not emit them yet.
//
// Id 33 was considered (a third word for the release: the job sequence) and
// dropped. It is deliberately NOT allocated, so a later event that needs an id
// takes 35 and up, and 33 stays free rather than meaning something no capture
// ever carried.

// For every job, the executor emits 32, then 34, then the job's start (18),
// all for the job's handle; the host pairs a job with the 32/34 right before
// its 18 on that handle.

/// A callback's job was released: `handle << 8 | response_from`, where
/// `response_from` is the executor's `ResponseFrom` discriminant, what the
/// release is measured from: 1 readiness (its input's ready stamp), 2 the
/// timer's due instant, 3 burst readiness (the first readiness of the burst
/// the job drains), 4 the job's start (no readiness source). A job with no
/// response check (0) emits no release. Followed by [`MARKER_RELEASE_LAG`],
/// then the job's start.
#[allow(dead_code)]
pub const MARKER_CALLBACK_RELEASE: u32 = 32;
/// How long before the [`MARKER_CALLBACK_RELEASE`] the release happened:
/// `handle << 24 | lag_us`, the lag in µs in 24 bits. `0xFFFFFF` means the
/// executor's clock is overridden, so the release cannot be reproduced;
/// `0xFFFFFE` means the lag saturated.
#[allow(dead_code)]
pub const MARKER_RELEASE_LAG: u32 = 34;

/// Callback names longer than this are truncated. Matches the decoder's
/// CB_NAME_MAX; both sides must agree or the tail of a long name is read as a
/// chunk of the next registration's.
pub const NAME_MAX: usize = 64;

// The application's block sits below every executor id.
const _: () = assert!(APP_MARKER_LAST < MARKER_REGISTER);

/// The `kind` byte of a [`MARKER_REGISTER`] event.
///
/// The design's table is `0` timer, `1` subscription, `2` service, `3`
/// action. `EntryKind` has more variants than four: clients fold onto their
/// server's kind (a service client is still service traffic, an action client
/// still action traffic), which loses nothing the handle does not already
/// distinguish.
///
/// `GuardCondition` is the one that does not fit the four-kind framing. It
/// gets `4` rather than being squeezed into a wrong bucket or dropped from the
/// registration sweep; a decoder's kind table falls back to a literal `kind 4`
/// label for anything it does not know, so this degrades to a readable row
/// rather than a misattribution.
#[cfg(any(test, all(has_rmw, feature = "trace-callbacks")))]
#[inline]
pub(crate) fn wire_kind(kind: super::arena::EntryKind) -> u32 {
    use super::arena::EntryKind;
    match kind {
        EntryKind::Timer => 0,
        EntryKind::Subscription => 1,
        EntryKind::Service | EntryKind::ServiceClient => 2,
        EntryKind::ActionServer | EntryKind::ActionClient => 3,
        EntryKind::GuardCondition => 4,
        // A device's continuation (phase 579). Appended after the guard, and
        // read the same way by a decoder that predates it: `kind 5`.
        EntryKind::Device => 5,
        // GitHub #7573 -- a subscription's executor-kept deadline. Appended.
        EntryKind::Deadline => 6,
    }
}

/// An application marker id outside
/// [`APP_MARKER_FIRST`]..=[`APP_MARKER_LAST`]. Carries the refused id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppMarkerIdOutOfRange(pub u32);

impl core::fmt::Display for AppMarkerIdOutOfRange {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "trace marker id {} is outside the application range {}..={}; ids from {} up \
             belong to the executor",
            self.0,
            APP_MARKER_FIRST,
            APP_MARKER_LAST,
            APP_MARKER_LAST + 1
        )
    }
}

/// Whether `id` is an application marker id.
#[inline]
pub const fn is_app_marker(id: u32) -> bool {
    id >= APP_MARKER_FIRST && id <= APP_MARKER_LAST
}

/// Emit one application event `(id, arg)` through the installed trace sink.
///
/// `id` must be in [`APP_MARKER_FIRST`]..=[`APP_MARKER_LAST`]; any other id is
/// refused with [`AppMarkerIdOutOfRange`] and nothing is emitted. With no sink
/// installed, or in a build without the `trace-callbacks` feature, an in-range
/// call emits nothing and returns `Ok`.
///
/// Safe from any thread and from inside a callback: it reads one atomic and
/// calls the sink, whose contract already covers being called from every
/// thread that dispatches.
#[inline]
pub fn emit_app_marker(id: u32, arg: u32) -> Result<(), AppMarkerIdOutOfRange> {
    if !is_app_marker(id) {
        return Err(AppMarkerIdOutOfRange(id));
    }
    #[cfg(all(any(has_rmw, test), feature = "trace-callbacks"))]
    super::callback_trace::app_marker(id, arg);
    #[cfg(not(all(any(has_rmw, test), feature = "trace-callbacks")))]
    let _ = arg;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_application_block_is_below_every_executor_id() {
        assert_eq!(APP_MARKER_FIRST, 1);
        assert!(!is_app_marker(0));
        assert!(is_app_marker(1) && is_app_marker(15));
        // 16-27 are the executor's (register .. take stamp), and the block
        // grows upward from there.
        for id in 16..=27 {
            assert!(!is_app_marker(id), "{id} is an executor id");
            assert_eq!(emit_app_marker(id, 0), Err(AppMarkerIdOutOfRange(id)));
        }
        assert_eq!(
            emit_app_marker(u32::MAX, 0),
            Err(AppMarkerIdOutOfRange(u32::MAX))
        );
    }
}

// #6097 -- the marker and rule table a user project reads as DATA
// (`data/trace-markers.json`, shipped in the SDK root and printed by
// `nros trace markers --json`) against the code, in both directions: every
// executor marker const is a row with its id, every row is a const, every rule
// in `RULE_IDS` is a row with code = index + 1 and nothing else is, and the
// register event's kind codes are `wire_kind`'s.
#[cfg(test)]
mod shipped_table {
    use super::{
        super::{arena::EntryKind, monitor},
        *,
    };
    use std::{
        collections::BTreeMap,
        format,
        string::{String, ToString},
        vec::Vec,
    };

    const TABLE: &str = include_str!("../../../../../data/trace-markers.json");

    fn table() -> serde_json::Value {
        serde_json::from_str(TABLE).expect("data/trace-markers.json is JSON")
    }

    /// Every `pub const MARKER_<X>: u32 = <n>;` in the files that define or
    /// emit executor marker ids, read from their source so a NEW const is seen
    /// without anyone adding it to a list here (`callback_trace` is read even
    /// in a build without its feature).
    fn consts_in_source() -> BTreeMap<String, u32> {
        let mut out = BTreeMap::new();
        for src in [
            include_str!("trace_marker.rs"),
            include_str!("monitor.rs"),
            include_str!("callback_trace.rs"),
        ] {
            for line in src.lines() {
                let Some(rest) = line.trim_start().strip_prefix("pub const MARKER_") else {
                    continue;
                };
                let Some((name, value)) = rest.split_once(": u32 = ") else {
                    continue;
                };
                let value = value.trim_end_matches(';').trim();
                let id: u32 = value
                    .parse()
                    .unwrap_or_else(|_| panic!("MARKER_{name} = {value} is not a literal"));
                assert!(
                    out.insert(format!("MARKER_{name}"), id).is_none(),
                    "MARKER_{name} is defined twice"
                );
            }
        }
        out
    }

    #[test]
    fn the_schema_is_one() {
        assert_eq!(table()["schema"], 1);
    }

    #[test]
    fn every_marker_const_is_a_row_and_every_row_a_const() {
        let consts = consts_in_source();
        // The source scan read what the compiler compiled.
        let compiled = [
            ("MARKER_REGISTER", MARKER_REGISTER),
            ("MARKER_NAME_LEGACY", MARKER_NAME_LEGACY),
            ("MARKER_START", MARKER_START),
            ("MARKER_END", MARKER_END),
            ("MARKER_NAME", MARKER_NAME),
            ("MARKER_VIOLATION", monitor::MARKER_VIOLATION),
            ("MARKER_VIOLATION_FQN", monitor::MARKER_VIOLATION_FQN),
            (
                "MARKER_VIOLATION_MEASURED",
                monitor::MARKER_VIOLATION_MEASURED,
            ),
            (
                "MARKER_VIOLATION_DECLARED",
                monitor::MARKER_VIOLATION_DECLARED,
            ),
            ("MARKER_TAKE", MARKER_TAKE),
            ("MARKER_TAKE_STAMP_SEC", MARKER_TAKE_STAMP_SEC),
            ("MARKER_TAKE_STAMP_NSEC", MARKER_TAKE_STAMP_NSEC),
            ("MARKER_CALLBACK_RELEASE", MARKER_CALLBACK_RELEASE),
            ("MARKER_RELEASE_LAG", MARKER_RELEASE_LAG),
        ];
        for (name, id) in compiled {
            assert_eq!(consts.get(name), Some(&id), "{name}");
        }
        assert_eq!(consts.len(), compiled.len(), "{consts:?}");

        let rows: BTreeMap<String, u32> = table()["markers"]
            .as_array()
            .expect("`markers` is a list")
            .iter()
            .map(|m| {
                (
                    m["name"].as_str().expect("a marker `name`").to_string(),
                    m["id"].as_u64().expect("a marker `id`") as u32,
                )
            })
            .collect();
        assert_eq!(
            rows, consts,
            "data/trace-markers.json `markers` and the MARKER_* consts differ: \
             add, renumber or remove the row with the const"
        );
        for m in table()["markers"].as_array().unwrap() {
            let id = m["id"].as_u64().unwrap() as u32;
            assert!(!is_app_marker(id), "{m}");
            if let Some(to) = m["binds_to"].as_str() {
                assert!(
                    consts.contains_key(to),
                    "{} binds to unknown {to}",
                    m["name"]
                );
            }
        }
    }

    // GitHub #7073 -- every row's `status` is one the table defines, the
    // statuses are exactly the three the readers know, and no row takes an id
    // RFC-0142 D1 holds for the job and budget events.
    #[test]
    fn every_status_is_defined_and_d1_ids_stay_free() {
        let t = table();
        let defined: Vec<String> = t["marker_statuses"]
            .as_array()
            .expect("`marker_statuses` is a list")
            .iter()
            .map(|s| s["status"].as_str().expect("a `status`").to_string())
            .collect();
        assert_eq!(defined, ["emitted", "retired", "reserved"]);
        for m in t["markers"].as_array().unwrap() {
            let status = m["status"].as_str().expect("a marker `status`");
            assert!(defined.iter().any(|d| d == status), "{m}");
            let id = m["id"].as_u64().unwrap();
            assert!(!(28..=31).contains(&id), "{m} takes an id D1 reserves");
            assert_ne!(id, 33, "{m}: 33 was dropped, never allocated");
        }
        let status = |name: &str| {
            t["markers"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["name"] == name)
                .map(|m| m["status"].clone())
        };
        assert_eq!(status("MARKER_CALLBACK_RELEASE"), Some("reserved".into()));
        assert_eq!(status("MARKER_RELEASE_LAG"), Some("reserved".into()));
    }

    #[test]
    fn the_application_block_and_name_limit_are_the_codes() {
        let t = table();
        let app = t["reserved_ids"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["owner"] == "application")
            .expect("an application row in `reserved_ids`");
        assert_eq!(app["first"], APP_MARKER_FIRST);
        assert_eq!(app["last"], APP_MARKER_LAST);
        let exec = t["reserved_ids"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["owner"] == "executor")
            .unwrap();
        assert_eq!(exec["first"], MARKER_REGISTER);
        let name = t["markers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == "MARKER_NAME")
            .unwrap();
        assert!(
            name["meaning"]
                .as_str()
                .unwrap()
                .contains(&format!("truncated at {NAME_MAX} bytes")),
            "{name}"
        );
    }

    #[test]
    fn every_rule_is_a_row_with_its_wire_code() {
        let t = table();
        let rows = t["rules"].as_array().expect("`rules` is a list");
        let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            monitor::RULE_IDS,
            "data/trace-markers.json `rules` and RULE_IDS differ (order is the wire code)"
        );
        let endpoints: Vec<&str> = t["endpoints"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["endpoint"].as_str().unwrap())
            .collect();
        for (i, r) in rows.iter().enumerate() {
            let id = r["id"].as_str().unwrap();
            assert_eq!(r["code"], i as u64 + 1, "{id}");
            assert_eq!(r["code"], monitor::rule_code(id), "{id}");
            let ep = r["endpoint"].as_str().unwrap();
            assert!(endpoints.contains(&ep), "{id}: endpoint `{ep}`");
            assert_eq!(
                ep == "stand-in",
                r["stand_in"].is_string(),
                "{id}: `stand_in` is stated exactly when `endpoint` is `stand-in`"
            );
            for side in ["measured", "declared"] {
                assert!(r[side]["meaning"].is_string(), "{id}.{side}");
                assert!(
                    r[side]["unit"].is_string() || r[side]["unit"].is_null(),
                    "{id}.{side}"
                );
            }
        }
    }

    /// The stand-in strings are the ones the rules report, and their hash is
    /// the shipped algorithm's.
    #[test]
    fn the_stand_ins_and_the_hash_are_the_codes() {
        let t = table();
        let h = &t["fqn_hash"];
        assert_eq!(h["algorithm"], "fnv1a-32");
        assert_eq!(h["offset_basis"], 0x811c_9dc5u32);
        assert_eq!(h["prime"], 0x0100_0193u32);
        let stand_in = |rule: &str| -> String {
            t["rules"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == rule)
                .and_then(|r| r["stand_in"].as_str())
                .unwrap_or_else(|| panic!("{rule} has no stand-in"))
                .to_string()
        };
        let mut overrun = 0;
        let v = monitor::check_timer_overrun(3, &mut overrun, 0).unwrap();
        assert_eq!(v.fqn, stand_in(v.rule));
        let mut jitter = 0;
        let v = monitor::check_release_jitter(2_000, &mut jitter, 1_000).unwrap();
        assert_eq!(v.fqn, stand_in(v.rule));
        let mut worst = usize::MAX;
        let v = monitor::check_stack_headroom(10, 100, &mut worst).unwrap();
        assert_eq!(v.fqn, stand_in(v.rule));
        let mut alive = monitor::AliveState::default();
        assert!(monitor::check_alive(1_000, 0, &mut alive, 0).is_none());
        let v =
            monitor::check_alive(1_000, 0, &mut alive, monitor::RATE_CHECK_INTERVAL_US).unwrap();
        assert_eq!(v.fqn, stand_in(v.rule));
        // `deadline-miss-runtime` is reported from the spin loop
        // (`check_deadline_miss`, private there): read its literal.
        let spin = include_str!("spin.rs");
        let at = spin
            .find("rule: \"deadline-miss-runtime\",")
            .expect("spin.rs reports deadline-miss-runtime");
        let fqn = spin[at..]
            .lines()
            .take(4)
            .find_map(|l| l.trim().strip_prefix("fqn: \""))
            .and_then(|l| l.strip_suffix("\","))
            .expect("a literal `fqn` beside the deadline-miss rule");
        assert_eq!(stand_in("deadline-miss-runtime"), fqn);
        assert_eq!(stand_in("timer-overrun-runtime"), "timer");
        assert_eq!(stand_in("release-jitter-runtime"), "spin");
        assert_eq!(monitor::fqn_hash("timer"), fnv1a32(b"timer"));
    }

    fn fnv1a32(b: &[u8]) -> u32 {
        b.iter().fold(0x811c_9dc5u32, |h, c| {
            (h ^ *c as u32).wrapping_mul(0x0100_0193)
        })
    }

    #[test]
    fn the_entry_kind_codes_are_wire_kind() {
        let word = |k: EntryKind| match k {
            EntryKind::Timer => "timer",
            EntryKind::Subscription => "subscription",
            EntryKind::Service => "service",
            EntryKind::ServiceClient => "service-client",
            EntryKind::ActionServer => "action-server",
            EntryKind::ActionClient => "action-client",
            EntryKind::GuardCondition => "guard-condition",
            EntryKind::Device => "device",
            EntryKind::Deadline => "deadline",
        };
        let all = [
            EntryKind::Timer,
            EntryKind::Subscription,
            EntryKind::Service,
            EntryKind::ServiceClient,
            EntryKind::ActionServer,
            EntryKind::ActionClient,
            EntryKind::GuardCondition,
            EntryKind::Device,
            EntryKind::Deadline,
        ];
        let mut rows = BTreeMap::new();
        for r in table()["entry_kinds"].as_array().unwrap() {
            for k in r["kinds"].as_array().unwrap() {
                rows.insert(k.as_str().unwrap().to_string(), r["code"].as_u64().unwrap());
            }
        }
        assert_eq!(rows.len(), all.len(), "{rows:?}");
        for k in all {
            assert_eq!(
                rows.get(word(k)),
                Some(&(wire_kind(k) as u64)),
                "{}",
                word(k)
            );
        }
    }
}
