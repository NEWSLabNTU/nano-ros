// RFC-0150 §6.3, §6.5: an IP network as a shared medium, stated per interface
// (the `stream` and `datagram` link profiles' facts table; the CAN bus's
// `[bus.<name>]` is the precedent).
//! An IP interface's facts: the `[net.<name>]` table a `stream` (TCP) or
//! `datagram` (UDP) hop is analysed with.
//!
//! The link profiles (`packages/drivers/net/links/{stream,datagram}`) are
//! written once and state only what the IP stack puts around a segment. What
//! differs between a loopback and a NIC, or between two deployments, is the
//! interface's: its rate, its MTU, the layer-2 framing around each packet, the
//! propagation and switching delay of its path, and the other traffic on it.
//! Which table a hop uses is the deployment's (the hop's locator or the
//! board's interface), never the profile's.
//!
//! Stack processing is not here: it is CPU work at each end, charged by the
//! response-time analysis as the profile's `[[link.tasks]]` stack task.
//!
//! An IP path is shared (other hosts, other flows, a switch's queues), so like
//! a CAN bus it is unbounded until its other traffic is stated: `background`
//! absent is unbounded, an empty list states there is none.
use std::collections::BTreeMap;

use serde::Deserialize;

use crate::evidence::Evidence;

/// The propagation and switching delay of the interface's path, one way, µs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathLatency {
    pub min_us: u64,
    pub max_us: u64,
}

/// Another flow on the interface's path: another image's, another host's.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetFlow {
    pub name: String,
    /// The bytes one release puts on the wire, layer-2 framing included.
    pub bytes: u64,
    pub period_us: u64,
}

/// `[net.<name>]`'s body.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetTable {
    /// The rate the interface carries, bits a second. The analysis reads it
    /// as bytes a second through [`NetTable::byte_rate`].
    pub bandwidth_bps: u64,
    /// The largest IP packet, bytes (the interface MTU: IP header included,
    /// layer-2 framing not).
    pub mtu: u64,
    /// The bytes layer 2 adds around each packet on the wire: 38 on Ethernet
    /// (preamble and start delimiter 8, header 14, FCS 4, inter-frame gap
    /// 12), 0 on a loopback.
    pub l2_overhead: u64,
    // GitHub #6861.
    /// The fewest bytes any frame takes on the wire, layer-2 framing
    /// included: a short frame is padded up to it. 84 on Ethernet (a 64-byte
    /// minimum frame, and preamble, start delimiter and inter-frame gap 20);
    /// 0 on a loopback. Absent is 0, which overstates the drain's load: it
    /// makes a frame look no longer than its bytes, so a frame rate computed
    /// from it errs high. It never means "no padding, so fine"; an Ethernet
    /// interface states its 84.
    #[serde(default)]
    pub min_frame_bytes: u64,
    /// Absent: the path's delay is unstated.
    #[serde(default)]
    pub latency: Option<PathLatency>,
    /// Absent: unbounded. An empty list states that there is none.
    #[serde(default)]
    pub background: Option<Vec<NetFlow>>,
    /// Claim (`bandwidth_bps`, `mtu`, `l2_overhead`, `latency`, `background`)
    /// -> the level it is stated at. A claim not listed is declared.
    #[serde(default)]
    pub evidence: BTreeMap<String, Evidence>,
    /// How a measured claim was obtained: the tool, host, kernel, load, date
    /// and numbers. Required when any claim is measured.
    #[serde(default)]
    pub basis: Option<String>,
}

const CLAIMS: &[&str] = &[
    "bandwidth_bps",
    "mtu",
    "l2_overhead",
    "min_frame_bytes",
    "latency",
    "background",
];

impl NetTable {
    /// The level a claim is stated at.
    #[must_use]
    pub fn evidence_of(&self, claim: &str) -> Evidence {
        self.evidence
            .get(claim)
            .copied()
            .unwrap_or(Evidence::Declared)
    }

    /// The interface's rate in bytes a second: `bandwidth_bps / 8`, rounded
    /// DOWN, so a transmission time computed from it is never shorter than
    /// the stated rate allows. Never zero: [`parse_net_table`] refuses a
    /// rate below 8 bit/s.
    #[must_use]
    pub fn byte_rate(&self) -> u64 {
        self.bandwidth_bps / 8
    }

    /// The bytes a packet carrying `ip_bytes` (IP header included) takes on
    /// the wire.
    #[must_use]
    pub fn wire_bytes(&self, ip_bytes: u64) -> u64 {
        (ip_bytes + self.l2_overhead).max(self.min_frame_bytes)
    }

    // GitHub #6861.
    /// The least distance, µs, between two frames of `ip_bytes` (IP header
    /// included) this interface can deliver back to back:
    /// `floor(wire_bytes × 8e6 / bandwidth_bps)`, rounded DOWN so the frame
    /// rate it gives errs high. At least 1. It divides by the stated bit
    /// rate, never by [`Self::byte_rate`]: that one rounds down, which would
    /// make the gap longer than the link allows when the rate is not a
    /// multiple of 8.
    #[must_use]
    pub fn min_frame_gap_us(&self, ip_bytes: u64) -> u64 {
        let gap = u128::from(self.wire_bytes(ip_bytes)) * 8_000_000
            / u128::from(self.bandwidth_bps.max(1));
        u64::try_from(gap).unwrap_or(u64::MAX).max(1)
    }
}

/// Parse an interface facts table (`[net.<name>]`'s body).
pub fn parse_net_table(text: &str) -> Result<NetTable, String> {
    let t: NetTable = toml::from_str(text).map_err(|e| e.to_string())?;
    // Below 8 bit/s the byte rate rounds to zero, which a bound would read
    // as a silent zero rather than a refusal.
    if t.bandwidth_bps < 8 {
        return Err(format!(
            "`bandwidth_bps` = {} is below 8 bit/s, less than one byte a second",
            t.bandwidth_bps
        ));
    }
    if t.mtu == 0 {
        return Err("`mtu` is above zero".into());
    }
    if let Some(l) = &t.latency
        && l.min_us > l.max_us
    {
        return Err("`latency.min_us` is at most `latency.max_us`".into());
    }
    if let Some(k) = t.evidence.keys().find(|k| !CLAIMS.contains(&k.as_str())) {
        return Err(format!(
            "`evidence` names {k:?}, not a claim (one of {CLAIMS:?})"
        ));
    }
    if t.evidence.values().any(|e| *e >= Evidence::Measured) && t.basis.is_none() {
        return Err("a measured claim states its `basis`".into());
    }
    Ok(t)
}

/// Every `[net.<name>]` table of a facts file.
pub fn parse_net_tables(text: &str) -> Result<BTreeMap<String, NetTable>, String> {
    let file: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    let Some(net) = file.get("net") else {
        return Ok(BTreeMap::new());
    };
    let net = net.as_table().ok_or("`net` is a table of interfaces")?;
    net.iter()
        .map(|(name, body)| {
            let text = toml::to_string(body).map_err(|e| format!("[net.{name}]: {e}"))?;
            parse_net_table(&text)
                .map(|t| (name.clone(), t))
                .map_err(|e| format!("[net.{name}]: {e}"))
        })
        .collect()
}

#[cfg(test)]
mod tests;
