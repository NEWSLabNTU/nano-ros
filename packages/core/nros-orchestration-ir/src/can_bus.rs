// RFC-0150 §6.5 (ruled 2026-12-10): a shared medium is one resource, analysed
// across images, and unbounded without stated background traffic.
// phase-601 W13: the CAN half, for zenoh-pico over CAN (RFC-0080). Reviewed
// by the RFC owner on 2026-12-10 (error frames, extended-id stuffing, the
// transmit queue's order, one transmitter per identifier).

//! A CAN bus as one shared resource: the worst-case time of a CAN FD frame,
//! the bus facts table, and the delay bound of a message on one identifier.
//!
//! A CAN bus arbitrates by identifier: the lowest identifier on the wire wins,
//! and a frame, once started, is never interrupted. So a message on
//! identifier `i` waits for at most one frame of a higher identifier already
//! on the wire (blocking), then for every frame of an identifier at or below
//! `i` that arrives while it waits, its own peer's earlier frames included,
//! and for the bus errors in that window. Its delay is therefore at most the
//! level-`i` busy period:
//!
//! ```text
//!   t = B_i + Σ_{f : id(f) <= i} η_f(t + τ_bit) · k_f · C_f + E(t)
//!   E(t) = n_err(t + τ_bit) · (31 nominal bits + max_{f : id(f) <= i} C_f)
//! ```
//!
//! where B_i is the longest frame of any identifier above `i`, k_f the
//! frames one release of flow `f` puts on the bus, C_f the worst
//! transmission time of one of them, and n_err the errors the bus table
//! states for a window. Each error costs its error frame and the
//! retransmission of the longest frame it can hit. This is the busy-period
//! bound of the CAN response-time analysis (Tindell, Burns and Wellings
//! 1995; Davis, Burns, Bril and Lukkien 2007): every frame at level `i`
//! released in the busy period finishes within it.
//!
//! In single-shot mode a controller does not retransmit, so an error is a
//! LOST frame rather than a delay: E(t) keeps only the error frame, and the
//! bound reports the frames an error can destroy in the busy period.
//!
//! The bound holds only when each controller queues its frames in priority
//! order. A FIFO queue on a controller that sends several identifiers lets a
//! low-priority frame hold up a high-priority one behind it (Davis, Kollmann,
//! Pollex and Slomka 2011), so that case is unbounded.
//!
//! The bus carries other images' traffic and vehicle signals too, so the table
//! states the background traffic as flows, and the error model. A table that
//! states either one not at all is unbounded: "none" must be said.

use std::collections::BTreeMap;

use serde::Deserialize;

/// The CAN FD data lengths a DLC can encode. A payload travels in the
/// smallest of these that holds it.
pub const CAN_FD_LENGTHS: [u64; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64];

/// The bits of an error frame, at the nominal rate: a 6-bit flag, up to 6
/// more from the other nodes' flags, the 8-bit delimiter and 11 bits of
/// intermission and suspend (Tindell et al. 1995's bound).
pub const ERROR_FRAME_BITS: u64 = 31;

/// The frame data length a payload of `bytes` travels in, or `None` above 64.
pub fn dlc_length(bytes: u64) -> Option<u64> {
    CAN_FD_LENGTHS.iter().copied().find(|&l| l >= bytes)
}

/// A frame's worst-case length in bits, split by the rate each part is sent
/// at: (nominal, data). CAN FD with the bit-rate switch (ISO 11898-1:2015):
///
/// - Stuffable bits: the arbitration fields before the switch (SOF, the
///   identifier, RRS, IDE, FDF, res and BRS: 17 bits standard, 36 with a
///   29-bit identifier, its SRR and IDE), then ESI, the DLC and the data
///   (`5 + 8n` bits). Stuffing runs across the switch, so the worst case is
///   `⌊(g − 1) / 4⌋` over all `g` of them (the bound Davis et al. 2007 use).
///   The data phase's own bits carry `⌊(5 + 8n − 1) / 4⌋` of those; the rest
///   are charged at the nominal rate, the slower one.
/// - After the data, at the data rate: the stuff count (4) and the CRC (17
///   bits up to 16 data bytes, 21 above), which carry a FIXED stuff bit before
///   every 4 bits, `⌈(4 + crc) / 4⌉` more.
/// - At the nominal rate, never stuffed: CRC delimiter, ACK, ACK delimiter,
///   7 bits of EOF and 3 of intermission, 13 bits.
pub fn can_fd_frame_bits(data_bytes: u64, extended_id: bool) -> (u64, u64) {
    let arb = if extended_id { 36 } else { 17 };
    let g = 5 + 8 * data_bytes;
    let stuff_all = (arb + g - 1) / 4;
    let stuff_data = (g - 1) / 4;
    let nominal = arb + (stuff_all - stuff_data) + 13;
    let crc = if data_bytes <= 16 { 17 } else { 21 };
    let data = g + stuff_data + (4 + crc) + (4 + crc).div_ceil(4);
    (nominal, data)
}

/// How the controllers on the bus order their own pending frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TxQueue {
    /// The lowest identifier pending is offered first.
    Priority,
    /// In the order the frames were queued.
    Fifo,
}

/// The errors the bus can suffer, as the integrator states them.
///
/// It covers transient errors that a controller recovers from by its own
/// retransmission (or loses, in single-shot mode). It does NOT cover bus-off:
/// a controller whose error counter passes 255 leaves the bus until it
/// recovers, and every frame it would send meanwhile is lost; that is a fault
/// the deployment handles, never a delay this bound includes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ErrorModel {
    /// The deployment states that the bus suffers no error.
    None,
    /// At most `burst` errors at once, then one every `min_interarrival_us`.
    Sporadic {
        min_interarrival_us: u64,
        #[serde(default)]
        burst: u64,
    },
}

impl ErrorModel {
    /// The most errors in a window of `t_us`.
    pub fn n_err(&self, t_us: u64) -> u64 {
        match self {
            ErrorModel::None => 0,
            ErrorModel::Sporadic {
                min_interarrival_us,
                burst,
            } => burst + t_us.div_ceil((*min_interarrival_us).max(1)),
        }
    }
}

/// The bus's rates and the traffic on it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BusTable {
    /// Arbitration-phase bit rate, bits a second.
    pub nominal_bitrate: u64,
    /// Data-phase bit rate (CAN FD with BRS); equal to `nominal_bitrate`
    /// when the bus does not switch.
    pub data_bitrate: u64,
    /// 29-bit identifiers on this bus.
    #[serde(default)]
    pub extended_id: bool,
    /// How the controllers order their pending frames. Unstated is unbounded
    /// for a controller that sends on several identifiers.
    #[serde(default)]
    pub tx_queue: Option<TxQueue>,
    /// The bus's errors. `None` (the key absent) is unbounded;
    /// `errors = { kind = "none" }` states that there are none.
    #[serde(default)]
    pub errors: Option<ErrorModel>,
    /// The controllers do not retransmit a frame an error destroyed.
    #[serde(default)]
    pub single_shot: bool,
    /// Everything on the bus the system build does not derive: other ECUs'
    /// signals, diagnostics. `None` (the key absent) is unbounded; an empty
    /// list states that there is none.
    #[serde(default)]
    pub background: Option<Vec<BusFlow>>,
}

/// A periodic or sporadic stream of frames on one identifier.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BusFlow {
    pub name: String,
    /// The controller that transmits it: an image, or an ECU for background.
    pub node: String,
    pub id: u32,
    /// The data bytes of its largest frame (rounded up to a DLC length).
    pub frame_bytes: u64,
    /// Frames one release puts on the bus.
    #[serde(default = "one")]
    pub frames: u64,
    pub period_us: u64,
    #[serde(default)]
    pub jitter_us: u64,
}

fn one() -> u64 {
    1
}

impl BusTable {
    /// One frame of `data_bytes` (already a DLC length), worst case, in µs,
    /// rounded up.
    pub fn frame_us(&self, data_bytes: u64) -> u64 {
        let (n, d) = can_fd_frame_bits(data_bytes, self.extended_id);
        (n * 1_000_000).div_ceil(self.nominal_bitrate) + (d * 1_000_000).div_ceil(self.data_bitrate)
    }

    fn bit_us(&self) -> u64 {
        1_000_000u64.div_ceil(self.nominal_bitrate)
    }

    fn nominal_us(&self, bits: u64) -> u64 {
        (bits * 1_000_000).div_ceil(self.nominal_bitrate)
    }
}

/// How a transport cuts a message into frames: datagrams of at most `mtu`
/// bytes, each in one frame behind `prefix_bytes` of link framing.
/// (zenoh-pico's CAN link: `mtu` 63, prefix 1.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segmentation {
    pub mtu: u64,
    pub prefix_bytes: u64,
}

/// A message stream as the bus sees it, for a transport that owns one
/// identifier per peer.
///
/// `wire_bytes` is what the transport writes for ONE message in total, its
/// own headers included: for zenoh, the serialized frame and every fragment
/// header, not the ROS payload alone. Each datagram is rounded up to a DLC
/// length after its link prefix.
pub fn segmented_flow(
    node: &str,
    id: u32,
    wire_bytes: u64,
    seg: Segmentation,
    period_us: u64,
    jitter_us: u64,
) -> BusFlow {
    segmented_batches(node, id, &[wire_bytes], seg, period_us, jitter_us)
}

/// As [`segmented_flow`], for a message the transport writes as several
/// batches (one a fragment), each cut into datagrams on its own: the frame
/// count is the sum over the batches, never the whole cut at once, which
/// would merge the tail of one batch into the next and count too few.
pub fn segmented_batches(
    node: &str,
    id: u32,
    batches: &[u64],
    seg: Segmentation,
    period_us: u64,
    jitter_us: u64,
) -> BusFlow {
    let mtu = seg.mtu.max(1);
    let frames = batches
        .iter()
        .map(|b| b.div_ceil(mtu).max(1))
        .sum::<u64>()
        .max(1);
    let largest = batches.iter().map(|b| (*b).min(mtu)).max().unwrap_or(0);
    BusFlow {
        name: format!("{node}/0x{id:x}"),
        node: node.into(),
        id,
        frame_bytes: dlc_length(largest + seg.prefix_bytes).unwrap_or(64),
        frames,
        period_us,
        jitter_us,
    }
}

/// In single-shot mode, the most messages in a row of one flow that bus
/// errors can destroy; `None` is unbounded.
///
/// An error destroys at most one frame, and one lost frame loses its
/// message, so n messages in a row are lost only if n errors land between
/// the first one's release and the last one's completion: a span of
/// (n − 1)·T + J + R for a flow of period T, jitter J and delay bound R.
/// With retransmission (not single-shot) the controller resends, so an
/// error costs time, which the delay bound already counts, and no message.
pub fn consecutive_lost_messages(
    bus: &BusTable,
    period_us: u64,
    jitter_us: u64,
    response_us: u64,
) -> Option<u64> {
    let errors = bus.errors?;
    if !bus.single_shot {
        return Some(0);
    }
    const CAP: u64 = 10_000;
    let mut lost = 0;
    for n in 1..=CAP {
        let span = (n - 1) * period_us.max(1) + jitter_us + response_us;
        if errors.n_err(span) < n {
            return Some(lost);
        }
        lost = n;
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusBound {
    Us(u64),
    Unbounded(String),
}

/// The verdict for one identifier: its delay bound and, in single-shot mode,
/// the frames an error can destroy within it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusVerdict {
    pub delay: BusBound,
    pub lost_frames: u64,
}

fn unbounded(why: String) -> BusVerdict {
    BusVerdict {
        delay: BusBound::Unbounded(why),
        lost_frames: 0,
    }
}

/// The delay bound of a message on identifier `id`: the level-`id` busy
/// period over every flow the system declares on the bus (`flows`, all
/// images) plus the table's background traffic and errors.
///
/// Refuses a bus on which two controllers transmit one identifier: they
/// would arbitrate as one sender and collide in the data field.
pub fn message_bound(bus: &BusTable, flows: &[BusFlow], id: u32) -> Result<BusVerdict, String> {
    message_bound_resending(bus, flows, id, None)
}

/// A protocol above a single-shot bus that resends a whole message when one
/// of its frames is lost: `frames` frames of `frame_bytes` each, at most
/// `lag_us` after the error that lost it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolResend {
    pub frames: u64,
    pub frame_bytes: u64,
    pub lag_us: u64,
}

/// As [`message_bound`], with the resends of a protocol above the bus as
/// load. On a single-shot bus each error destroys at most one frame, so it
/// causes at most one resend, which lands within `lag_us` of it: the resends
/// in a window of t are at most the errors in t + `lag_us`, each one whole
/// message. That holds however many messages in a row are lost, so the
/// load does not depend on the loss it causes. A bus that retransmits its
/// own frames loses no message, so a protocol above it resends nothing.
pub fn message_bound_resending(
    bus: &BusTable,
    flows: &[BusFlow],
    id: u32,
    resend: Option<ProtocolResend>,
) -> Result<BusVerdict, String> {
    const HORIZON_US: u64 = 3_600_000_000;
    let background: &[BusFlow] = bus.background.as_deref().unwrap_or(&[]);
    let all: Vec<&BusFlow> = flows.iter().chain(background.iter()).collect();
    let mut owner: BTreeMap<u32, &str> = BTreeMap::new();
    for f in &all {
        if let Some(o) = owner.insert(f.id, &f.node) {
            if o != f.node {
                return Err(format!(
                    "identifier 0x{:x} is transmitted by both `{o}` and `{}`; each identifier \
                     needs exactly one transmitter",
                    f.id, f.node
                ));
            }
        }
    }
    if bus.background.is_none() {
        return Ok(unbounded(
            "the bus table states no background traffic; write `background = []` if there is none"
                .into(),
        ));
    }
    let Some(errors) = bus.errors else {
        return Ok(unbounded(
            "the bus table states no error model; write `errors = { kind = \"none\" }` if there \
             is none"
                .into(),
        ));
    };
    if bus.tx_queue != Some(TxQueue::Priority) {
        if let Some(node) = owner.get(&id) {
            let ids = owner.values().filter(|n| *n == node).count();
            if ids > 1 {
                return Ok(unbounded(format!(
                    "`{node}` sends on {ids} identifiers through a transmit queue not stated to be \
                     in priority order (`tx_queue = \"priority\"`); a FIFO queue inverts priority"
                )));
            }
        }
    }
    // B: the longest frame of a lower-priority (higher) identifier.
    let blocking = all
        .iter()
        .filter(|f| f.id > id)
        .map(|f| bus.frame_us(f.frame_bytes))
        .max()
        .unwrap_or(0);
    let hep: Vec<(u64, u64, u64)> = all
        .iter()
        .filter(|f| f.id <= id)
        .map(|f| {
            (
                f.frames * bus.frame_us(f.frame_bytes),
                f.period_us.max(1),
                f.jitter_us,
            )
        })
        .collect();
    // One error costs its error frame and, unless single-shot, the
    // retransmission of the longest frame at or above this priority.
    let retransmit = if bus.single_shot {
        0
    } else {
        all.iter()
            .filter(|f| f.id <= id)
            .map(|f| bus.frame_us(f.frame_bytes))
            .max()
            .unwrap_or(0)
    };
    let per_error = bus.nominal_us(ERROR_FRAME_BITS) + retransmit;
    let resent = |t: u64| match resend {
        Some(r) if bus.single_shot => {
            errors.n_err(t + r.lag_us) * r.frames * bus.frame_us(r.frame_bytes)
        }
        _ => 0,
    };
    let tau = bus.bit_us();
    let mut t: u64 = blocking + hep.iter().map(|(c, ..)| c).sum::<u64>();
    for _ in 0..10_000 {
        let need = blocking
            + hep
                .iter()
                .map(|(c, p, j)| (t + j + tau).div_ceil(*p) * c)
                .sum::<u64>()
            + errors.n_err(t + tau) * per_error
            + resent(t + tau);
        if need <= t {
            return Ok(BusVerdict {
                delay: BusBound::Us(t),
                lost_frames: if bus.single_shot {
                    errors.n_err(t + tau)
                } else {
                    0
                },
            });
        }
        if need > HORIZON_US {
            break;
        }
        t = need;
    }
    Ok(unbounded(format!(
        "identifier 0x{id:x}: the traffic and errors at or above its priority need more than the \
         bus carries"
    )))
}

/// Parse a bus facts table (`[bus.<name>]`'s body).
pub fn parse_bus_table(text: &str) -> Result<BusTable, String> {
    let t: BusTable = toml::from_str(text).map_err(|e| e.to_string())?;
    if t.nominal_bitrate == 0 || t.data_bitrate == 0 {
        return Err("a bit rate is above zero".into());
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZENOH: Segmentation = Segmentation {
        mtu: 63,
        prefix_bytes: 1,
    };

    fn bus(background: Option<Vec<BusFlow>>) -> BusTable {
        BusTable {
            nominal_bitrate: 500_000,
            data_bitrate: 2_000_000,
            extended_id: false,
            tx_queue: Some(TxQueue::Priority),
            errors: Some(ErrorModel::None),
            single_shot: false,
            background,
        }
    }

    fn us(v: Result<BusVerdict, String>) -> BusBound {
        v.unwrap().delay
    }

    fn signal() -> BusFlow {
        BusFlow {
            name: "vehicle-speed".into(),
            node: "ecu".into(),
            id: 0x050,
            frame_bytes: 8,
            frames: 1,
            period_us: 10_000,
            jitter_us: 0,
        }
    }

    fn island_and_orin() -> [BusFlow; 2] {
        [
            segmented_flow("island", 0x080, 20, ZENOH, 20_000, 0),
            segmented_flow("orin", 0x100, 189, ZENOH, 50_000, 0),
        ]
    }

    #[test]
    fn a_payload_rounds_up_to_a_dlc_length() {
        assert_eq!(dlc_length(8), Some(8));
        assert_eq!(dlc_length(9), Some(12));
        assert_eq!(dlc_length(41), Some(48));
        assert_eq!(dlc_length(64), Some(64));
        assert_eq!(dlc_length(65), None);
    }

    // Golden, by hand: a 64-byte CAN FD frame, standard identifier.
    // Stuffable: 17 + 517 = 534 bits, ⌊533/4⌋ = 133 stuff bits, of which the
    // data phase's g = 517 carry ⌊516/4⌋ = 129 and 4 are nominal.
    // Nominal: 17 + 4 + 13 = 34 bits. Data: 517 + 129, plus CRC-21 with the
    // stuff count 25 bits and ⌈25/4⌉ = 7 fixed stuff bits: 678 bits.
    // At 500 kbit/s and 2 Mbit/s: 68 µs + 339 µs = 407 µs.
    #[test]
    fn golden_a_full_can_fd_frame() {
        assert_eq!(can_fd_frame_bits(64, false), (34, 678));
        assert_eq!(bus(Some(vec![])).frame_us(64), 407);
        // 8 bytes: g = 69, stuffing 17, CRC-17: 21 + 6. 34 nominal, 113 data
        // bits: 68 + 57 (56.5 rounded up) = 125 µs.
        assert_eq!(can_fd_frame_bits(8, false), (34, 113));
        assert_eq!(bus(Some(vec![])).frame_us(8), 125);
    }

    // Golden, by hand (RFC owner's review): stuffing runs across the switch.
    // Extended, 8 bytes: 36 + 69 = 105 stuffable bits, ⌊104/4⌋ = 26 stuff
    // bits; the data phase carries ⌊68/4⌋ = 17, so 9 are nominal, not the 8
    // that counting the two phases apart gives. Nominal 36 + 9 + 13 = 58;
    // at 500 kbit/s and 2 Mbit/s 116 + 57 = 173 µs.
    #[test]
    fn golden_extended_id_stuffing_runs_across_the_switch() {
        assert_eq!(can_fd_frame_bits(8, true), (58, 113));
        let mut b = bus(Some(vec![]));
        b.extended_id = true;
        assert_eq!(b.frame_us(8), 173);
    }

    #[test]
    fn a_message_is_cut_into_mtu_sized_frames() {
        let f = segmented_flow("orin", 0x100, 189, ZENOH, 100_000, 0);
        assert_eq!((f.frames, f.frame_bytes), (3, 64));
        let small = segmented_flow("island", 0x080, 20, ZENOH, 10_000, 0);
        assert_eq!(
            (small.frames, small.frame_bytes),
            (1, 24),
            "20 + 1 rounds to 24"
        );
    }

    #[test]
    fn an_unstated_background_or_error_model_is_unbounded() {
        let flows = [segmented_flow("island", 0x080, 20, ZENOH, 10_000, 0)];
        assert!(
            matches!(us(message_bound(&bus(None), &flows, 0x080)), BusBound::Unbounded(r) if r.contains("background"))
        );
        let mut b = bus(Some(vec![]));
        assert!(matches!(
            us(message_bound(&b, &flows, 0x080)),
            BusBound::Us(_)
        ));
        b.errors = None;
        assert!(
            matches!(us(message_bound(&b, &flows, 0x080)), BusBound::Unbounded(r) if r.contains("error model"))
        );
    }

    // Golden, by hand, at 500 kbit/s / 2 Mbit/s: the island's stop command on
    // 0x080 (20 bytes plus the length byte: one 24-byte frame; data bits
    // g = 197, stuffing 49, CRC-21 25 + 7, so 278; 68 + 139 = 207 µs) shares
    // the bus with the Orin's odometry on 0x100 (189 bytes: 3 frames of 64,
    // 3 x 407 µs) and a 10 ms vehicle signal on 0x050 (8 bytes, 125 µs).
    //
    // 0x080: blocked by one odometry frame (407), then the signal and itself:
    // t = 407 + 125 + 207 = 739 µs; within 739 + 2 µs one of each still
    // arrives, so 739 µs.
    // 0x100: no higher identifier on the bus, so no blocking;
    // t = 125 + 207 + 1,221 = 1,553 µs, and within 1,555 µs one of each,
    // so 1,553 µs.
    #[test]
    fn golden_priority_decides_who_waits() {
        let flows = island_and_orin();
        let b = bus(Some(vec![signal()]));
        assert_eq!(can_fd_frame_bits(24, false), (34, 278));
        assert_eq!(b.frame_us(24), 207);
        assert_eq!(us(message_bound(&b, &flows, 0x080)), BusBound::Us(739));
        assert_eq!(us(message_bound(&b, &flows, 0x100)), BusBound::Us(1_553));
    }

    // Golden, by hand: the same bus with one error every 10 ms. An error
    // costs its 31-bit error frame (62 µs at 500 kbit/s) and the
    // retransmission of the longest frame at or above 0x080, the stop
    // command's 207 µs: 269 µs. From 739: one error lands within 741 µs, so
    // t = 739 + 269 = 1,008; within 1,010 µs still one error and one of each
    // flow, so 1,008 µs.
    // Single-shot: nothing is retransmitted, so an error costs only its 62
    // µs: t = 801 µs, and the error destroys 1 frame in that window.
    #[test]
    fn golden_an_error_costs_its_frame_and_a_retransmission() {
        let flows = island_and_orin();
        let mut b = bus(Some(vec![signal()]));
        b.errors = Some(ErrorModel::Sporadic {
            min_interarrival_us: 10_000,
            burst: 0,
        });
        assert_eq!(
            message_bound(&b, &flows, 0x080).unwrap(),
            BusVerdict {
                delay: BusBound::Us(1_008),
                lost_frames: 0
            }
        );
        b.single_shot = true;
        assert_eq!(
            message_bound(&b, &flows, 0x080).unwrap(),
            BusVerdict {
                delay: BusBound::Us(801),
                lost_frames: 1
            }
        );
    }

    #[test]
    fn a_fifo_queue_on_a_multi_identifier_node_is_unbounded() {
        let flows = [
            segmented_flow("orin", 0x100, 189, ZENOH, 50_000, 0),
            segmented_flow("orin", 0x180, 189, ZENOH, 50_000, 0),
            segmented_flow("island", 0x080, 20, ZENOH, 20_000, 0),
        ];
        let mut b = bus(Some(vec![]));
        assert!(matches!(
            us(message_bound(&b, &flows, 0x100)),
            BusBound::Us(_)
        ));
        b.tx_queue = Some(TxQueue::Fifo);
        assert!(
            matches!(us(message_bound(&b, &flows, 0x100)), BusBound::Unbounded(r) if r.contains("FIFO"))
        );
        // A node with one identifier has nothing to invert.
        assert!(matches!(
            us(message_bound(&b, &flows, 0x080)),
            BusBound::Us(_)
        ));
        b.tx_queue = None;
        assert!(matches!(
            us(message_bound(&b, &flows, 0x100)),
            BusBound::Unbounded(_)
        ));
    }

    #[test]
    fn one_identifier_on_two_transmitters_is_refused() {
        let flows = [
            segmented_flow("orin", 0x100, 189, ZENOH, 50_000, 0),
            segmented_flow("island", 0x100, 20, ZENOH, 20_000, 0),
        ];
        let e = message_bound(&bus(Some(vec![])), &flows, 0x100).unwrap_err();
        assert!(e.contains("`orin`") && e.contains("`island`"), "{e}");
    }

    #[test]
    fn an_overloaded_bus_is_unbounded() {
        // 3 x 407 µs every millisecond is more than the bus carries.
        let flows = [segmented_flow("orin", 0x100, 189, ZENOH, 1_000, 0)];
        assert!(matches!(
            us(message_bound(&bus(Some(vec![])), &flows, 0x100)),
            BusBound::Unbounded(_)
        ));
    }

    #[test]
    fn a_bus_table_parses_and_refuses_unknown_keys() {
        let t = parse_bus_table(
            "nominal_bitrate = 500000\ndata_bitrate = 2000000\ntx_queue = \"priority\"\n\
             errors = { kind = \"sporadic\", min_interarrival_us = 10000 }\n\
             background = [{ name = \"speed\", node = \"ecu\", id = 80, frame_bytes = 8, \
             period_us = 10000 }]\n",
        )
        .unwrap();
        assert_eq!(t.background.unwrap()[0].frames, 1);
        assert_eq!(t.tx_queue, Some(TxQueue::Priority));
        assert_eq!(t.errors.unwrap().n_err(10_001), 2);
        let none = parse_bus_table(
            "nominal_bitrate = 500000\ndata_bitrate = 2000000\nerrors = { kind = \"none\" }\n",
        )
        .unwrap();
        assert_eq!(none.errors, Some(ErrorModel::None));
        assert!(
            parse_bus_table("nominal_bitrate = 500000\ndata_bitrate = 2000000\nbaud = 1\n")
                .is_err()
        );
        assert!(parse_bus_table("nominal_bitrate = 0\ndata_bitrate = 1\n").is_err());
    }
}
