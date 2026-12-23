//! The decoder of an `NRTR` capture file: the trace ring's events, read
//! through the marker table (`data/trace-markers.json`), as a timeline and a
//! summary per callback.
//!
//! The rules are the executor's own, from the table and RFC-0142:
//! - a name chunk binds to the callback its handle names;
//! - an event that binds to the one it FOLLOWS (a violation's 22..24, a
//!   take's 26/27) is dropped when that event is not right before it,
//!   never guessed;
//! - a gap entry (events lost) ends every open span, so no start is paired
//!   with an end across it;
//! - an id the table does not know is an error, not a skip.
//!
//! Durations are only as fine as the clock: one shorter than the header's
//! stated resolution reads as "below the resolution", never as zero.

// GitHub #7073; the file format is RFC-0142 D7.

use std::collections::BTreeMap;

use eyre::{Result, bail};
use serde::Serialize;
use serde_json::Value;

/// The capture's magic.
pub(crate) const MAGIC: &[u8; 4] = b"NRTR";
/// The format version this decoder reads.
pub(crate) const VERSION: u16 = 1;
/// Header bytes.
pub(crate) const HEADER_BYTES: usize = 48;
/// Entry bytes.
pub(crate) const ENTRY_BYTES: usize = 16;
/// The header's entry count for a stream.
pub(crate) const ENTRIES_TO_EOF: u32 = u32::MAX;
/// The file's gap entry id.
pub(crate) const GAP: u32 = u32::MAX;
/// The file's drain entry id.
const DRAIN: u32 = u32::MAX - 1;
/// The last application marker id.
const APP_LAST: u32 = 15;

/// The header of a capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Header {
    pub clock: String,
    pub resolution_ns: u64,
    pub capacity: u32,
    pub written: u32,
    pub overwritten: u32,
    pub skipped: u32,
    /// `None` for a stream (entries to end of file).
    pub entries: Option<u32>,
}

/// One decoded event, at `t_ns` on the capture's clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
    Register {
        t_ns: u64,
        handle: u32,
        kind: String,
    },
    Start {
        t_ns: u64,
        handle: u32,
    },
    End {
        t_ns: u64,
        handle: u32,
        duration_ns: Option<u64>,
        /// A capture flush ran while this span was open, so the duration
        /// may include what capturing cost.
        overlaps_drain: bool,
    },
    Take {
        t_ns: u64,
        handle: u32,
        seq: u32,
        stamp: Option<(i32, u32)>,
    },
    Violation {
        t_ns: u64,
        seq: u32,
        rule: String,
        fqn_hash: Option<u32>,
        measured: Option<u32>,
        declared: Option<u32>,
    },
    /// A job of the callback was released (`MARKER_CALLBACK_RELEASE`).
    Release {
        t_ns: u64,
        handle: u32,
        response_from: u32,
    },
    /// The release's lag, in µs (`MARKER_RELEASE_LAG`), tagged with the
    /// handle's low 8 bits.
    ReleaseLag {
        t_ns: u64,
        handle: u32,
        lag_us: u32,
    },
    Marker {
        t_ns: u64,
        id: u32,
        arg: u32,
    },
    Gap {
        lost: u32,
    },
}

/// What one callback did over the capture.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Callback {
    pub handle: u32,
    pub kind: Option<String>,
    pub name: Option<String>,
    pub runs: u32,
    pub min_ns: Option<u64>,
    pub max_ns: Option<u64>,
    pub total_ns: u64,
    /// Starts with no end (the capture ended, or a gap fell in between).
    pub unbalanced: u32,
    /// Spans a capture flush overlapped (their duration may include it).
    pub with_flush: u32,
}

/// A decoded capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Decoded {
    pub header: Header,
    pub events: Vec<Event>,
    pub callbacks: Vec<Callback>,
    /// Events lost, summed over the gap entries.
    pub lost: u64,
    /// Drain entries (a streamed capture's flushes) and what they cost.
    pub flushes: u32,
    pub flush_max_ns: u64,
    pub flush_total_ns: u64,
    /// Events dropped because what they bind to was not before them.
    pub unbound: u32,
    /// The capture entry each of `events` was read from, by position.
    #[serde(skip)]
    pub entry_of: Vec<usize>,
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Read the header.
pub fn header(b: &[u8]) -> Result<Header> {
    if b.len() < HEADER_BYTES {
        bail!(
            "{} bytes: shorter than the {HEADER_BYTES}-byte capture header",
            b.len()
        );
    }
    if &b[0..4] != MAGIC {
        bail!(
            "not a trace capture: the magic is {:?}, not `NRTR`",
            &b[0..4]
        );
    }
    let version = u16::from_le_bytes([b[4], b[5]]);
    if version != VERSION {
        bail!("capture format version {version}; this decoder reads version {VERSION}");
    }
    let entry = u16::from_le_bytes([b[6], b[7]]) as usize;
    if entry != ENTRY_BYTES {
        bail!("{entry}-byte entries; version {VERSION} has {ENTRY_BYTES}");
    }
    let clock = match word(b, 8) {
        1 => "platform-monotonic".to_string(),
        other => bail!("clock id {other} is not one this decoder knows"),
    };
    let entries = word(b, 28);
    Ok(Header {
        clock,
        resolution_ns: u64::from_le_bytes(b[32..40].try_into().expect("8 bytes")),
        capacity: word(b, 12),
        written: word(b, 16),
        overwritten: word(b, 20),
        skipped: word(b, 24),
        entries: (entries != ENTRIES_TO_EOF).then_some(entries),
    })
}

/// The table's kind names, by code.
fn kinds(table: &Value) -> BTreeMap<u32, String> {
    table["entry_kinds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|k| {
            Some((
                k["code"].as_u64()? as u32,
                k["kinds"][0].as_str()?.to_string(),
            ))
        })
        .collect()
}

/// The table's rule ids, by code.
fn rules(table: &Value) -> BTreeMap<u32, String> {
    table["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["code"].as_u64()? as u32, r["id"].as_str()?.to_string())))
        .collect()
}

/// The ids the table says the executor emits.
fn emitted(table: &Value) -> BTreeMap<u32, String> {
    table["markers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["status"].as_str() == Some("emitted"))
        .filter_map(|m| Some((m["id"].as_u64()? as u32, m["event"].as_str()?.to_string())))
        .collect()
}

/// Decode a capture with the marker `table`.
pub fn decode(b: &[u8], table: &Value) -> Result<Decoded> {
    let header = header(b)?;
    let body = &b[HEADER_BYTES..];
    let whole = body.len() / ENTRY_BYTES * ENTRY_BYTES;
    let mut n = whole / ENTRY_BYTES;
    if let Some(e) = header.entries {
        n = n.min(e as usize);
    }
    let kinds = kinds(table);
    let rules = rules(table);
    let known = emitted(table);

    let mut d = Decoded {
        header,
        events: Vec::new(),
        callbacks: Vec::new(),
        lost: 0,
        flushes: 0,
        flush_max_ns: 0,
        flush_total_ns: 0,
        unbound: 0,
        entry_of: Vec::new(),
    };
    let mut cbs: BTreeMap<u32, Callback> = BTreeMap::new();
    let mut names: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    let mut open: BTreeMap<u32, u64> = BTreeMap::new();
    // The id of the event before this one, for the "binds to what it
    // follows" rule; a drain entry is the file's own and is transparent.
    let mut prev: Option<u32> = None;
    // Capture flush windows, and closed spans as (event index, handle, start,
    // end), for the overlap check after the loop.
    let mut drains: Vec<(u64, u64)> = Vec::new();
    let mut spans: Vec<(usize, u32, u64, u64)> = Vec::new();

    for i in 0..n {
        let e = &body[i * ENTRY_BYTES..(i + 1) * ENTRY_BYTES];
        let (id, arg, t) = (
            word(e, 0),
            word(e, 4),
            u64::from_le_bytes(e[8..16].try_into().expect("8 bytes")),
        );
        match id {
            DRAIN => {
                drains.push((t, t.saturating_add(u64::from(arg))));
                d.flushes += 1;
                d.flush_max_ns = d.flush_max_ns.max(u64::from(arg));
                d.flush_total_ns += u64::from(arg);
                continue;
            }
            GAP => {
                d.lost += u64::from(arg);
                for h in std::mem::take(&mut open).into_keys() {
                    cbs.entry(h)
                        .or_insert_with(|| Callback {
                            handle: h,
                            ..Default::default()
                        })
                        .unbalanced += 1;
                }
                d.events.push(Event::Gap { lost: arg });
                d.entry_of.resize(d.events.len(), i);
                prev = Some(GAP);
                continue;
            }
            1..=APP_LAST => d.events.push(Event::Marker { t_ns: t, id, arg }),
            16 => {
                let (handle, kind) = (arg >> 8, arg & 0xff);
                let kind = kinds
                    .get(&kind)
                    .cloned()
                    .unwrap_or_else(|| format!("kind {kind}"));
                let cb = cbs.entry(handle).or_insert_with(|| Callback {
                    handle,
                    ..Default::default()
                });
                cb.kind = Some(kind.clone());
                names.remove(&handle);
                d.events.push(Event::Register {
                    t_ns: t,
                    handle,
                    kind,
                });
            }
            20 => {
                let handle = arg >> 24;
                names
                    .entry(handle)
                    .or_default()
                    .extend((0..3).map(|k| (arg >> (8 * k)) as u8).filter(|&c| c != 0));
            }
            18 => {
                let handle = arg;
                cbs.entry(handle).or_insert_with(|| Callback {
                    handle,
                    ..Default::default()
                });
                if open.insert(handle, t).is_some() {
                    cbs.get_mut(&handle).expect("inserted").unbalanced += 1;
                }
                d.events.push(Event::Start { t_ns: t, handle });
            }
            19 => {
                let handle = arg;
                let cb = cbs.entry(handle).or_insert_with(|| Callback {
                    handle,
                    ..Default::default()
                });
                let started = open.remove(&handle);
                let duration_ns = started.map(|s| t.saturating_sub(s));
                if let Some(s) = started {
                    spans.push((d.events.len(), handle, s, t));
                }
                match duration_ns {
                    Some(dn) => {
                        cb.runs += 1;
                        cb.total_ns += dn;
                        cb.min_ns = Some(cb.min_ns.map_or(dn, |m| m.min(dn)));
                        cb.max_ns = Some(cb.max_ns.map_or(dn, |m| m.max(dn)));
                    }
                    None => cb.unbalanced += 1,
                }
                d.events.push(Event::End {
                    t_ns: t,
                    handle,
                    duration_ns,
                    overlaps_drain: false,
                });
            }
            21 => d.events.push(Event::Violation {
                t_ns: t,
                seq: arg >> 8,
                rule: rules
                    .get(&(arg & 0xff))
                    .cloned()
                    .unwrap_or_else(|| format!("rule {}", arg & 0xff)),
                fqn_hash: None,
                measured: None,
                declared: None,
            }),
            22..=24 => match (prev, d.events.last_mut()) {
                (
                    Some(p),
                    Some(Event::Violation {
                        fqn_hash,
                        measured,
                        declared,
                        ..
                    }),
                ) if (21..id).contains(&p) => match id {
                    22 => *fqn_hash = Some(arg),
                    23 => *measured = Some(arg),
                    _ => *declared = Some(arg),
                },
                _ => d.unbound += 1,
            },
            25 => d.events.push(Event::Take {
                t_ns: t,
                handle: arg >> 24,
                seq: arg & 0x00ff_ffff,
                stamp: None,
            }),
            26 | 27 => match (prev, d.events.last_mut()) {
                (Some(25), Some(Event::Take { stamp, .. })) if id == 26 => {
                    *stamp = Some((arg as i32, 0))
                }
                (
                    Some(26),
                    Some(Event::Take {
                        stamp: Some((_, ns)),
                        ..
                    }),
                ) if id == 27 => *ns = arg,
                _ => d.unbound += 1,
            },
            // GitHub #7073 -- reserved in the table: the executor does not
            // emit them yet, but their layout is frozen, so read them.
            32 => d.events.push(Event::Release {
                t_ns: t,
                handle: arg >> 8,
                response_from: arg & 0xff,
            }),
            34 => d.events.push(Event::ReleaseLag {
                t_ns: t,
                handle: arg >> 24,
                lag_us: arg & 0x00ff_ffff,
            }),
            other if known.contains_key(&other) => {
                bail!(
                    "entry {i}: marker {other} ({}) is in the table but this decoder does not read it",
                    known[&other]
                )
            }
            other => bail!(
                "entry {i}: marker id {other} is not in the marker table (data/trace-markers.json)"
            ),
        }
        d.entry_of.resize(d.events.len(), i);
        prev = Some(id);
    }
    // A flush's drain entry is written after the events it carried, so
    // whether one ran inside a span is a question about times, asked once all
    // of them are read.
    for (at, handle, s, e) in spans {
        if drains.iter().any(|&(ds, de)| ds <= e && de >= s) {
            if let Some(Event::End { overlaps_drain, .. }) = d.events.get_mut(at) {
                *overlaps_drain = true;
            }
            if let Some(cb) = cbs.get_mut(&handle) {
                cb.with_flush += 1;
            }
        }
    }
    for h in open.into_keys() {
        cbs.entry(h)
            .or_insert_with(|| Callback {
                handle: h,
                ..Default::default()
            })
            .unbalanced += 1;
    }
    for (h, bytes) in names {
        if let Some(cb) = cbs.get_mut(&h) {
            cb.name = Some(String::from_utf8_lossy(&bytes).into_owned());
        }
    }
    d.callbacks = cbs.into_values().collect();
    Ok(d)
}

/// A duration at the capture's resolution: "< 1 ms" when it is below it.
#[must_use]
pub fn duration(ns: u64, resolution_ns: u64) -> String {
    if resolution_ns > 1 && ns < resolution_ns {
        return format!("< {}", human(resolution_ns));
    }
    human(ns)
}

fn human(ns: u64) -> String {
    if ns >= 1_000_000_000 {
        format!("{:.3} s", ns as f64 / 1e9)
    } else if ns >= 1_000_000 {
        format!("{:.3} ms", ns as f64 / 1e6)
    } else if ns >= 1_000 {
        format!("{:.1} us", ns as f64 / 1e3)
    } else {
        format!("{ns} ns")
    }
}

/// The decoded capture as text: the header, the timeline, then a summary.
#[must_use]
pub fn render(d: &Decoded) -> String {
    use std::fmt::Write as _;
    let h = &d.header;
    let res = h.resolution_ns;
    let label = |handle: u32| -> String {
        d.callbacks
            .iter()
            .find(|c| c.handle == handle)
            .and_then(|c| c.name.clone())
            .unwrap_or_else(|| format!("handle {handle}"))
    };
    let mut o = String::new();
    let _ = writeln!(
        o,
        "clock {}, resolution {}; ring {} records, {} written, {} overwritten{}",
        h.clock,
        if res == 0 {
            "not stated".to_string()
        } else {
            human(res)
        },
        h.capacity,
        h.written,
        h.overwritten,
        if h.entries.is_none() {
            "; streamed"
        } else {
            ""
        }
    );
    let t0 = d
        .events
        .iter()
        .find_map(|e| match e {
            Event::Register { t_ns, .. }
            | Event::Start { t_ns, .. }
            | Event::End { t_ns, .. }
            | Event::Take { t_ns, .. }
            | Event::Violation { t_ns, .. }
            | Event::Release { t_ns, .. }
            | Event::ReleaseLag { t_ns, .. }
            | Event::Marker { t_ns, .. } => Some(*t_ns),
            Event::Gap { .. } => None,
        })
        .unwrap_or(0);
    let rel = |t: u64| format!("{:>12.3}", t.saturating_sub(t0) as f64 / 1e6);
    let _ = writeln!(o, "\n{:>12}  event", "t (ms)");
    for e in &d.events {
        let _ = match e {
            Event::Register { t_ns, handle, kind } => writeln!(
                o,
                "{}  register  {} ({kind}, handle {handle})",
                rel(*t_ns),
                label(*handle)
            ),
            Event::Start { t_ns, handle } => {
                writeln!(o, "{}  start     {}", rel(*t_ns), label(*handle))
            }
            Event::End {
                t_ns,
                handle,
                duration_ns,
                overlaps_drain,
            } => writeln!(
                o,
                "{}  end       {}  {}{}",
                rel(*t_ns),
                label(*handle),
                duration_ns.map_or("(no start)".to_string(), |dn| duration(dn, res)),
                if *overlaps_drain {
                    "  (a capture flush may have run during it)"
                } else {
                    ""
                }
            ),
            Event::Take {
                t_ns,
                handle,
                seq,
                stamp,
            } => writeln!(
                o,
                "{}  take      {} #{seq}{}",
                rel(*t_ns),
                label(*handle),
                stamp.map_or(String::new(), |(s, ns)| format!(" stamp {s}.{ns:09}"))
            ),
            Event::Violation {
                t_ns,
                seq,
                rule,
                measured,
                declared,
                ..
            } => writeln!(
                o,
                "{}  VIOLATION {rule} #{seq}{}",
                rel(*t_ns),
                match (measured, declared) {
                    (Some(m), Some(dl)) => format!(" measured {m}, declared {dl}"),
                    _ => String::new(),
                }
            ),
            Event::Release {
                t_ns,
                handle,
                response_from,
            } => writeln!(
                o,
                "{}  release   {} ({})",
                rel(*t_ns),
                label(*handle),
                match response_from {
                    1 => "readiness".to_string(),
                    2 => "timer release".to_string(),
                    3 => "burst readiness".to_string(),
                    4 => "job start".to_string(),
                    other => format!("from {other}"),
                },
            ),
            Event::ReleaseLag {
                t_ns,
                handle,
                lag_us,
            } => writeln!(
                o,
                "{}  lag       {}  {}",
                rel(*t_ns),
                label(*handle),
                match *lag_us {
                    0x00ff_ffff => "unknown: the clock is overridden".to_string(),
                    0x00ff_fffe => "saturated".to_string(),
                    l => format!("{l} us"),
                }
            ),
            Event::Marker { t_ns, id, arg } => {
                writeln!(o, "{}  marker    {id} arg {arg}", rel(*t_ns))
            }
            Event::Gap { lost } => writeln!(
                o,
                "{:>12}  GAP       {lost} event(s) lost; no span is paired across this line",
                "-"
            ),
        };
    }
    let _ = writeln!(o, "\ncallbacks:");
    let _ = writeln!(
        o,
        "  {:>6}  {:<16}  {:<28}  {:>5}  {:>10}  {:>10}  {:>10}",
        "handle", "kind", "name", "runs", "min", "mean", "max"
    );
    for c in &d.callbacks {
        let mean = (c.runs > 0).then(|| c.total_ns / u64::from(c.runs));
        let f = |v: Option<u64>| v.map_or("-".to_string(), |ns| duration(ns, res));
        let _ = writeln!(
            o,
            "  {:>6}  {:<16}  {:<28}  {:>5}  {:>10}  {:>10}  {:>10}{}",
            c.handle,
            c.kind.as_deref().unwrap_or("-"),
            c.name.as_deref().unwrap_or("-"),
            c.runs,
            f(c.min_ns),
            f(mean),
            f(c.max_ns),
            match (c.unbalanced, c.with_flush) {
                (0, 0) => String::new(),
                (u, 0) => format!("  ({u} unbalanced)"),
                (0, w) => format!("  ({w} may overlap a capture flush)"),
                (u, w) => format!("  ({u} unbalanced; {w} may overlap a capture flush)"),
            }
        );
    }
    if d.flushes > 0 {
        let _ = writeln!(
            o,
            "\ncapture cost: {} flushes, at most {} each, {} in all",
            d.flushes,
            duration(d.flush_max_ns, res),
            duration(d.flush_total_ns, res)
        );
    }
    if d.lost > 0 {
        let _ = writeln!(o, "LOST: {} event(s) in gaps", d.lost);
    }
    if d.unbound > 0 {
        let _ = writeln!(
            o,
            "dropped: {} event(s) whose preceding event was missing",
            d.unbound
        );
    }
    o
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn table() -> Value {
        crate::cmd::trace::table().unwrap()
    }

    /// A capture's bytes: the header, then `(id, arg, t_ns)` entries.
    pub(crate) fn capture(resolution: u64, stream: bool, entries: &[(u32, u32, u64)]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"NRTR");
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        for w in [
            1u32,
            512,
            entries.len() as u32,
            0,
            0,
            if stream {
                u32::MAX
            } else {
                entries.len() as u32
            },
        ] {
            b.extend_from_slice(&w.to_le_bytes());
        }
        b.extend_from_slice(&resolution.to_le_bytes());
        b.extend_from_slice(&[0; 8]);
        for &(id, arg, t) in entries {
            b.extend_from_slice(&id.to_le_bytes());
            b.extend_from_slice(&arg.to_le_bytes());
            b.extend_from_slice(&t.to_le_bytes());
        }
        b
    }

    /// The name chunks (marker 20) of `name` for `handle`, at t = 0.
    pub(crate) fn name_chunks(handle: u32, name: &str) -> Vec<(u32, u32, u64)> {
        name.as_bytes()
            .chunks(3)
            .map(|c| {
                let mut w = handle << 24;
                for (k, &byte) in c.iter().enumerate() {
                    w |= u32::from(byte) << (8 * k);
                }
                (20, w, 0)
            })
            .collect()
    }

    /// The acceptance sequence: a one-timer image's registration, two ticks
    /// and an application marker, with drain entries between.
    #[test]
    fn a_one_timer_capture_decodes_to_its_sequence() {
        let mut e = vec![(16, 0, 0)];
        e.extend(name_chunks(0, "timer@1000000us"));
        e.extend([
            (DRAIN, 500, 10),
            (18, 0, 1_000_000_000),
            (3, 7, 1_000_200_000),
            (19, 0, 1_000_400_000),
            (18, 0, 2_000_000_000),
            (19, 0, 2_000_900_000),
            (DRAIN, 1500, 2_100_000_000),
        ]);
        let d = decode(&capture(1, true, &e), &table()).unwrap();
        assert_eq!(d.header.entries, None);
        let seq: Vec<&str> = d
            .events
            .iter()
            .map(|e| match e {
                Event::Register { .. } => "register",
                Event::Start { .. } => "start",
                Event::End { .. } => "end",
                Event::Marker { .. } => "marker",
                _ => "other",
            })
            .collect();
        assert_eq!(seq, ["register", "start", "marker", "end", "start", "end"]);
        let cb = &d.callbacks[0];
        assert_eq!(cb.name.as_deref(), Some("timer@1000000us"));
        assert_eq!(cb.kind.as_deref(), Some("timer"));
        assert_eq!(
            (cb.runs, cb.min_ns, cb.max_ns, cb.unbalanced),
            (2, Some(400_000), Some(900_000), 0)
        );
        assert_eq!(
            (d.flushes, d.flush_max_ns, d.flush_total_ns),
            (2, 1500, 2000)
        );
        let text = render(&d);
        assert!(
            text.contains("register  timer@1000000us (timer, handle 0)"),
            "{text}"
        );
        assert!(text.contains("marker    3 arg 7"), "{text}");
    }

    /// A flush's drain entry comes after the events it carried, so a span it
    /// overlapped is found by time, not by file order.
    #[test]
    fn a_span_a_capture_flush_overlapped_is_flagged() {
        let e = [
            (18, 0, 1_000),
            (19, 0, 5_000),
            (18, 0, 10_000),
            (19, 0, 12_000),
            (DRAIN, 1_000, 4_000),
        ];
        let d = decode(&capture(1, true, &e), &table()).unwrap();
        let flags: Vec<bool> = d
            .events
            .iter()
            .filter_map(|e| match e {
                Event::End { overlaps_drain, .. } => Some(*overlaps_drain),
                _ => None,
            })
            .collect();
        assert_eq!(flags, [true, false]);
        assert_eq!(d.callbacks[0].with_flush, 1);
        assert!(render(&d).contains("(1 may overlap a capture flush)"));
    }

    #[test]
    fn a_gap_ends_every_open_span() {
        let e = [(18, 1, 10), (GAP, 4, 0), (19, 1, 50)];
        let d = decode(&capture(1, true, &e), &table()).unwrap();
        assert_eq!(d.lost, 4);
        let cb = &d.callbacks[0];
        assert_eq!(
            (cb.runs, cb.unbalanced),
            (0, 2),
            "the start before the gap and the end after it"
        );
    }

    #[test]
    fn an_event_whose_predecessor_is_missing_is_dropped() {
        let e = [
            (25, (2 << 24) | 7, 10),
            (26, 100, 10),
            (27, 5, 10),
            (23, 9, 20),
            (26, 1, 30),
        ];
        let d = decode(&capture(1, false, &e), &table()).unwrap();
        assert_eq!(
            d.unbound, 2,
            "a measured with no violation, a stamp with no take"
        );
        assert!(matches!(
            d.events[0],
            Event::Take {
                handle: 2,
                seq: 7,
                stamp: Some((100, 5)),
                ..
            }
        ));
    }

    #[test]
    fn a_violation_carries_its_rule_and_numbers() {
        let e = [
            (21, (3 << 8) | 4, 10),
            (22, 0xabcd, 10),
            (23, 12, 10),
            (24, 10, 10),
        ];
        let d = decode(&capture(1, false, &e), &table()).unwrap();
        match &d.events[0] {
            Event::Violation {
                seq,
                rule,
                fqn_hash,
                measured,
                declared,
                ..
            } => {
                assert_eq!(
                    (*seq, *fqn_hash, *measured, *declared),
                    (3, Some(0xabcd), Some(12), Some(10))
                );
                assert_eq!(rule, "deadline-miss-runtime");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_release_and_its_lag_carry_their_handles() {
        let e = [
            (32, (2 << 8) | 3, 100),
            (34, (2 << 24) | 40, 100),
            (18, 2, 100),
        ];
        let d = decode(&capture(1, false, &e), &table()).unwrap();
        assert_eq!(
            d.events[..2],
            [
                Event::Release {
                    t_ns: 100,
                    handle: 2,
                    response_from: 3,
                },
                Event::ReleaseLag {
                    t_ns: 100,
                    handle: 2,
                    lag_us: 40,
                },
            ]
        );
        assert_eq!(d.entry_of, [0, 1, 2]);
        let text = render(&d);
        assert!(
            text.contains("release   handle 2 (burst readiness)"),
            "{text}"
        );
        assert!(text.contains("lag       handle 2  40 us"), "{text}");
    }

    #[test]
    fn an_unknown_id_is_an_error_not_a_skip() {
        let e = vec![(200, 0, 0)];
        let err = decode(&capture(1, false, &e), &table())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("marker id 200 is not in the marker table"),
            "{err}"
        );
    }

    #[test]
    fn a_duration_below_the_resolution_is_not_zero() {
        assert_eq!(duration(0, 1_000_000), "< 1.000 ms");
        assert_eq!(duration(3_000_000, 1_000_000), "3.000 ms");
        assert_eq!(duration(0, 1), "0 ns");
    }

    #[test]
    fn a_file_that_is_not_a_capture_is_refused() {
        assert!(decode(b"NOPE", &table()).is_err());
        let mut c = capture(1, false, &[]);
        c[4] = 2;
        assert!(
            decode(&c, &table())
                .unwrap_err()
                .to_string()
                .contains("version 2")
        );
    }
}
