// RFC-0150 §6.5 (ruled 2026-12-10): a shared medium is one resource, analysed
// across images, and unbounded without stated background traffic.
// phase-601 W13: the CAN half, for zenoh-pico over CAN (RFC-0080).

//! A CAN bus as one shared resource: the worst-case time of a CAN FD frame,
//! the bus facts table, and the delay bound of a message on one identifier.
//!
//! A CAN bus arbitrates by identifier: the lowest identifier on the wire wins,
//! and a frame, once started, is never interrupted. So a message on
//! identifier `i` waits for at most one frame of a higher identifier already
//! on the wire (blocking), then for every frame of an identifier at or below
//! `i` that arrives while it waits, its own peer's earlier frames included.
//! Its delay is therefore at most the level-`i` busy period:
//!
//! ```text
//!   t = B_i + Σ_{f : id(f) <= i} η_f(t + τ_bit) · k_f · C_f
//! ```
//!
//! where B_i is the longest frame of any identifier above `i`, k_f the
//! frames one release of flow `f` puts on the bus, and C_f the worst
//! transmission time of one of them. This is the busy-period bound of the
//! CAN response-time analysis (Davis, Burns, Bril and Lukkien 2007): every
//! frame at level `i` released in the busy period finishes within it.
//!
//! The bus carries other images' traffic and vehicle signals too, so the table
//! states the background traffic as flows. A table that states none is
//! unbounded: "no background" must be said, as an empty list.

use serde::Deserialize;

/// The CAN FD data lengths a DLC can encode. A payload travels in the
/// smallest of these that holds it.
pub const CAN_FD_LENGTHS: [u64; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64];

/// The frame data length a payload of `bytes` travels in, or `None` above 64.
pub fn dlc_length(bytes: u64) -> Option<u64> {
    CAN_FD_LENGTHS.iter().copied().find(|&l| l >= bytes)
}

/// A frame's worst-case length in bits, split by the rate each part is sent
/// at: (nominal, data). CAN FD with the bit-rate switch (ISO 11898-1:2015):
///
/// - Nominal rate, before the switch: SOF, the identifier (11, or 29 with SRR
///   and IDE), RRS, IDE, FDF, res and BRS: 17 bits standard, 36 extended,
///   each field stuffable, so at most `⌊(g − 1) / 4⌋` stuff bits for `g`
///   bits (the worst case Davis et al. 2007 use). After the data phase:
///   CRC delimiter, ACK, ACK delimiter, 7 bits of EOF and 3 of intermission,
///   13 bits that are never stuffed.
/// - Data rate: ESI, the DLC and the data, `5 + 8n` bits, stuffable the same
///   way; then the stuff count (4) and the CRC (17 bits up to 16 data bytes,
///   21 above), which carry a FIXED stuff bit before every 4 bits:
///   `⌈(4 + crc) / 4⌉` more.
pub fn can_fd_frame_bits(data_bytes: u64, extended_id: bool) -> (u64, u64) {
    let arb = if extended_id { 36 } else { 17 };
    let nominal = arb + (arb - 1) / 4 + 13;
    let g = 5 + 8 * data_bytes;
    let crc = if data_bytes <= 16 { 17 } else { 21 };
    let data = g + (g - 1) / 4 + (4 + crc) + (4 + crc).div_ceil(4);
    (nominal, data)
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
}

/// A message stream as the bus sees it, for a transport that owns one
/// identifier per peer and cuts each message into datagrams of at most `mtu`
/// bytes, each carried in one frame behind `prefix_bytes` of link framing and
/// rounded up to a DLC length. (zenoh-pico's CAN link: `mtu` 63, prefix 1.)
pub fn segmented_flow(
    name: &str,
    id: u32,
    message_bytes: u64,
    mtu: u64,
    prefix_bytes: u64,
    period_us: u64,
    jitter_us: u64,
) -> BusFlow {
    let frames = message_bytes.div_ceil(mtu).max(1);
    let largest = message_bytes.min(mtu);
    BusFlow {
        name: name.into(),
        id,
        frame_bytes: dlc_length(largest + prefix_bytes).unwrap_or(64),
        frames,
        period_us,
        jitter_us,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusBound {
    Us(u64),
    Unbounded(String),
}

/// The delay bound of a message on identifier `id`: the level-`id` busy
/// period over every flow the system declares on the bus (`flows`, all
/// images) plus the table's background traffic.
pub fn message_bound(bus: &BusTable, flows: &[BusFlow], id: u32) -> BusBound {
    const HORIZON_US: u64 = 3_600_000_000;
    let Some(background) = &bus.background else {
        return BusBound::Unbounded(
            "the bus table states no background traffic; write `background = []` if there is none"
                .into(),
        );
    };
    let all: Vec<&BusFlow> = flows.iter().chain(background.iter()).collect();
    // B: the longest frame of a lower-priority (higher) identifier.
    let blocking = all
        .iter()
        .filter(|f| f.id > id)
        .map(|f| bus.frame_us(f.frame_bytes))
        .max()
        .unwrap_or(0);
    let hep: Vec<(u64, u64, u64, u64)> = all
        .iter()
        .filter(|f| f.id <= id)
        .map(|f| {
            (
                f.frames * bus.frame_us(f.frame_bytes),
                f.period_us.max(1),
                f.jitter_us,
                f.id as u64,
            )
        })
        .collect();
    let tau = bus.bit_us();
    let mut t: u64 = blocking + hep.iter().map(|(c, ..)| c).sum::<u64>();
    for _ in 0..10_000 {
        let need = blocking
            + hep
                .iter()
                .map(|(c, p, j, _)| (t + j + tau).div_ceil(*p) * c)
                .sum::<u64>();
        if need <= t {
            return BusBound::Us(t);
        }
        if need > HORIZON_US {
            break;
        }
        t = need;
    }
    BusBound::Unbounded(format!(
        "identifier 0x{id:x}: the traffic at or above its priority needs more than the bus carries"
    ))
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

    fn bus(background: Option<Vec<BusFlow>>) -> BusTable {
        BusTable {
            nominal_bitrate: 500_000,
            data_bitrate: 2_000_000,
            extended_id: false,
            background,
        }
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
    // Nominal: 17 + ⌊16/4⌋ + 13 = 34 bits. Data: g = 5 + 512 = 517,
    // stuffing ⌊516/4⌋ = 129, CRC-21 with the stuff count 25 bits plus
    // ⌈25/4⌉ = 7 fixed stuff bits: 517 + 129 + 25 + 7 = 678 bits.
    // At 500 kbit/s and 2 Mbit/s: 68 µs + 339 µs = 407 µs.
    #[test]
    fn golden_a_full_can_fd_frame() {
        assert_eq!(can_fd_frame_bits(64, false), (34, 678));
        assert_eq!(bus(Some(vec![])).frame_us(64), 407);
        // 8 bytes: g = 69, stuffing 17, CRC-17: 21 + 6. 34 nominal, 113 data
        // bits: 68 + 57 (56.5 rounded up) = 125 µs.
        assert_eq!(can_fd_frame_bits(8, false), (34, 113));
        assert_eq!(bus(Some(vec![])).frame_us(8), 125);
        // Extended: 36 + ⌊35/4⌋ + 13 = 57 nominal bits.
        assert_eq!(can_fd_frame_bits(8, true).0, 57);
    }

    #[test]
    fn a_message_is_cut_into_mtu_sized_frames() {
        let f = segmented_flow("odom", 0x100, 189, 63, 1, 100_000, 0);
        assert_eq!((f.frames, f.frame_bytes), (3, 64));
        let small = segmented_flow("cmd", 0x080, 20, 63, 1, 10_000, 0);
        assert_eq!(
            (small.frames, small.frame_bytes),
            (1, 24),
            "20 + 1 rounds to 24"
        );
    }

    #[test]
    fn no_background_statement_is_unbounded_and_an_empty_one_is_not() {
        let flows = [segmented_flow("cmd", 0x080, 20, 63, 1, 10_000, 0)];
        assert!(
            matches!(message_bound(&bus(None), &flows, 0x080), BusBound::Unbounded(r) if r.contains("background"))
        );
        assert!(matches!(
            message_bound(&bus(Some(vec![])), &flows, 0x080),
            BusBound::Us(_)
        ));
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
        let flows = [
            segmented_flow("stop", 0x080, 20, 63, 1, 20_000, 0),
            segmented_flow("odom", 0x100, 189, 63, 1, 50_000, 0),
        ];
        let b = bus(Some(vec![BusFlow {
            name: "vehicle-speed".into(),
            id: 0x050,
            frame_bytes: 8,
            frames: 1,
            period_us: 10_000,
            jitter_us: 0,
        }]));
        assert_eq!(can_fd_frame_bits(24, false), (34, 278));
        assert_eq!(b.frame_us(24), 207);
        assert_eq!(message_bound(&b, &flows, 0x080), BusBound::Us(739));
        assert_eq!(message_bound(&b, &flows, 0x100), BusBound::Us(1_553));
    }

    #[test]
    fn an_overloaded_bus_is_unbounded() {
        // 3 x 407 µs every millisecond is more than the bus carries.
        let flows = [segmented_flow("flood", 0x100, 189, 63, 1, 1_000, 0)];
        assert!(matches!(
            message_bound(&bus(Some(vec![])), &flows, 0x100),
            BusBound::Unbounded(_)
        ));
    }

    #[test]
    fn a_bus_table_parses_and_refuses_unknown_keys() {
        let t = parse_bus_table(
            "nominal_bitrate = 500000\ndata_bitrate = 2000000\n\
             background = [{ name = \"speed\", id = 80, frame_bytes = 8, period_us = 10000 }]\n",
        )
        .unwrap();
        assert_eq!(t.background.unwrap()[0].frames, 1);
        assert!(
            parse_bus_table("nominal_bitrate = 500000\ndata_bitrate = 2000000\nbaud = 1\n")
                .is_err()
        );
        assert!(parse_bus_table("nominal_bitrate = 0\ndata_bitrate = 1\n").is_err());
    }
}
