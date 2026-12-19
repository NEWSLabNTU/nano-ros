//! The trace ring read out of a QEMU guest's memory: `nros run --trace-from
//! memory`.
//!
//! The image records its callback trace into `nros_trace_ring` as usual and
//! runs no drain task; nothing in the guest spends a cycle on the capture. The
//! host asks QEMU's monitor for the ring's bytes (`pmemsave`) every poll
//! period and once more before the run is torn down, and turns what is new
//! since the last read into the same `NRTR` stream the semihosting capture
//! writes, so `nros trace show` reads either.
//!
//! What it needs from the image, all read from its ELF and its memory:
//! - `nros_trace_ring`: the ring, `#[repr(C)]`;
//! - `nros_trace_ring_layout`: where the ring's fields are, its capacity, the
//!   clock and its resolution (RFC-0142 D7 has the table).
//!
//! Loss is always stated. The ring's write count is 64 bits wide, two words
//! (`next` and its half-lap `epoch`), so the reader knows exactly how many
//! events were written since its last read. What it could not recover (the
//! ring lapped it between polls, or a slot was overwritten) becomes a gap
//! entry carrying that count, which the decoder prints as events lost.
//!
//! Consistency: a read is one `pmemsave`, and it is only a snapshot when the
//! vCPU is stopped while the monitor runs it, which QEMU does under `-icount`.
//! So the run is refused without icount (`IcountNeed::VcpuStoppedForMonitor`).
//! A slot a writer was in the middle of when the vCPU stopped is still told
//! apart by its busy marker: the reader waits for it on the next poll, and
//! counts it lost only on the last one.

// GitHub #7073; the layout is RFC-0142 D7.

use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr, bail, eyre};
use object::{Object, ObjectSymbol};

use super::trace_decode::{ENTRIES_TO_EOF, ENTRY_BYTES, GAP, HEADER_BYTES, MAGIC, VERSION};

/// The ring's symbol.
pub const RING_SYMBOL: &str = "nros_trace_ring";
/// The layout descriptor's symbol.
pub const LAYOUT_SYMBOL: &str = "nros_trace_ring_layout";
/// The descriptor's magic.
const LAYOUT_MAGIC: &[u8; 4] = b"NRTL";
/// The descriptor version this reader knows.
const LAYOUT_VERSION: u32 = 1;
/// Descriptor bytes: eleven `u32`s.
pub const LAYOUT_BYTES: usize = 44;
/// A slot's marker id while a writer is in it.
const BUSY_ID: u32 = 0xff;

/// Where the ring and its descriptor are in guest memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingSymbols {
    /// The ring's address.
    pub ring: u64,
    /// The ring's size, bytes.
    pub ring_bytes: u64,
    /// The descriptor's address.
    pub layout: u64,
}

impl RingSymbols {
    /// Both symbols, from the image's ELF.
    ///
    /// # Errors
    /// The file is not an object file, or either symbol is missing (an image
    /// built without `trace-ring`).
    pub fn from_elf(elf: &Path) -> Result<Self> {
        let data = std::fs::read(elf).wrap_err_with(|| format!("reading {}", elf.display()))?;
        let file = object::File::parse(&*data)
            .map_err(|e| eyre!("{} is not an object file: {e}", elf.display()))?;
        let find = |name: &str| {
            file.symbols()
                .find(|s| s.name() == Ok(name))
                .map(|s| (s.address(), s.size()))
        };
        let missing = |name: &str| {
            eyre!(
                "{} has no `{name}`: the image was not built with the trace ring \
                 (`trace.callbacks`)",
                elf.display()
            )
        };
        let (ring, ring_bytes) = find(RING_SYMBOL).ok_or_else(|| missing(RING_SYMBOL))?;
        let (layout, _) = find(LAYOUT_SYMBOL).ok_or_else(|| missing(LAYOUT_SYMBOL))?;
        Ok(Self {
            ring,
            ring_bytes,
            layout,
        })
    }
}

/// The descriptor, as the image states it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Records the ring holds.
    pub capacity: u32,
    /// Bytes per slot.
    pub record_bytes: u32,
    /// Offsets of `next`, `epoch`, `full` and the slots, in the ring.
    pub next_offset: u32,
    /// See `next_offset`.
    pub epoch_offset: u32,
    /// See `next_offset`.
    pub full_offset: u32,
    /// See `next_offset`.
    pub slots_offset: u32,
    /// The header's clock id.
    pub clock_id: u32,
    /// The clock's resolution, nanoseconds; 0 = not stated.
    pub resolution_ns: u64,
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

impl Layout {
    /// Parse the descriptor's bytes.
    ///
    /// # Errors
    /// Too short, the wrong magic, a version this reader does not know, or a
    /// shape no ring has.
    pub fn parse(b: &[u8]) -> Result<Self> {
        if b.len() < LAYOUT_BYTES {
            bail!(
                "the trace ring layout is {} bytes, not {LAYOUT_BYTES}",
                b.len()
            );
        }
        if &b[0..4] != LAYOUT_MAGIC {
            bail!(
                "the trace ring layout's magic is {:?}, not `NRTL`",
                &b[0..4]
            );
        }
        let version = word(b, 4);
        if version != LAYOUT_VERSION {
            bail!("the trace ring layout is version {version}; this nros reads {LAYOUT_VERSION}");
        }
        let l = Self {
            capacity: word(b, 8),
            record_bytes: word(b, 12),
            next_offset: word(b, 16),
            epoch_offset: word(b, 20),
            full_offset: word(b, 24),
            slots_offset: word(b, 28),
            clock_id: word(b, 32),
            resolution_ns: u64::from(word(b, 36)) | (u64::from(word(b, 40)) << 32),
        };
        if !l.capacity.is_power_of_two() || l.record_bytes as usize != ENTRY_BYTES {
            bail!(
                "the trace ring layout states {} records of {} bytes; a ring holds a power \
                 of two records of {ENTRY_BYTES}",
                l.capacity,
                l.record_bytes
            );
        }
        Ok(l)
    }

    /// Bytes of the ring this layout describes.
    #[must_use]
    pub fn ring_bytes(&self) -> u64 {
        u64::from(self.slots_offset) + u64::from(self.capacity) * u64::from(self.record_bytes)
    }
}

/// The 64-bit write count from `next` and its half-lap `epoch`; the image's
/// `trace_ring::written_total`, which RFC-0142 D7 states. An `epoch` whose
/// parity disagrees with `next`'s top bit is one half-lap behind.
#[must_use]
pub fn written_total(next: u32, epoch: u32) -> u64 {
    let half = next >> 31;
    let acknowledged = if (epoch & 1) == half {
        u64::from(epoch)
    } else {
        u64::from(epoch) + 1
    };
    ((acknowledged >> 1) << 32) | u64::from(next)
}

/// One `NRTR` entry: a record, or a gap of `lost` events.
fn entry(id: u32, arg: u32, t_ns: u64) -> [u8; ENTRY_BYTES] {
    let mut e = [0u8; ENTRY_BYTES];
    e[0..4].copy_from_slice(&id.to_le_bytes());
    e[4..8].copy_from_slice(&arg.to_le_bytes());
    e[8..16].copy_from_slice(&t_ns.to_le_bytes());
    e
}

/// A gap entry for `lost` events, split when it does not fit one `u32`.
fn gaps(mut lost: u64, out: &mut Vec<u8>) {
    while lost > 0 {
        let n = u32::try_from(lost).unwrap_or(u32::MAX);
        out.extend_from_slice(&entry(GAP, n, 0));
        lost -= u64::from(n);
    }
}

/// What one read added to the stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadStats {
    /// Records written to the stream.
    pub records: u64,
    /// Events stated lost.
    pub lost: u64,
    /// Events the ring had written by this read, all 64 bits.
    pub written: u64,
}

/// The reader: what it has consumed, so each read writes only what is new.
#[derive(Debug)]
pub struct MemoryCapture {
    layout: Layout,
    /// The next sequence to hand over; `None` before the first read.
    next: Option<u64>,
}

impl MemoryCapture {
    /// A reader of a ring with `layout`.
    #[must_use]
    pub fn new(layout: Layout) -> Self {
        Self { layout, next: None }
    }

    /// Turn `ring` (the ring's bytes, as `pmemsave` wrote them) into stream
    /// bytes appended to `out`: the header on the first read, then every
    /// record written since the last read, oldest first, with a gap entry
    /// wherever records could not be recovered. On a read that is not the
    /// `last`, a slot a writer is still in stops the read there, to be
    /// finished next time; on the last it is lost.
    ///
    /// # Errors
    /// `ring` is shorter than the layout says.
    pub fn read(&mut self, ring: &[u8], last: bool, out: &mut Vec<u8>) -> Result<ReadStats> {
        let l = self.layout;
        if (ring.len() as u64) < l.ring_bytes() {
            bail!(
                "read {} bytes of the trace ring; its layout says {}",
                ring.len(),
                l.ring_bytes()
            );
        }
        let cap = u64::from(l.capacity);
        let written = written_total(
            word(ring, l.next_offset as usize),
            word(ring, l.epoch_offset as usize),
        );
        let oldest = written.saturating_sub(cap);
        let mut stats = ReadStats {
            written,
            ..ReadStats::default()
        };
        let mut seq = match self.next {
            Some(n) => n,
            None => {
                out.extend_from_slice(&self.header(written, oldest));
                // What the ring had already overwritten before the first read
                // is lost too, and is said so: over a whole capture, written
                // = records + lost, exactly.
                0
            }
        };
        if seq < oldest {
            stats.lost += oldest - seq;
            gaps(oldest - seq, out);
            seq = oldest;
        }
        let mut gap = 0u64;
        while seq < written {
            let at = l.slots_offset as usize + (seq % cap) as usize * ENTRY_BYTES;
            let head = word(ring, at);
            let (id, low) = (head >> 24, head & 0x00ff_ffff);
            let mine = low == (seq & 0x00ff_ffff) as u32;
            if id == BUSY_ID && mine && !last {
                // A writer reserved this slot and had not published it when
                // the vCPU stopped: read it next time.
                break;
            }
            if id == BUSY_ID || !mine {
                gap += 1;
            } else {
                if gap > 0 {
                    stats.lost += gap;
                    gaps(gap, out);
                    gap = 0;
                }
                let t = u64::from(word(ring, at + 8)) | (u64::from(word(ring, at + 12)) << 32);
                out.extend_from_slice(&entry(id, word(ring, at + 4), t));
                stats.records += 1;
            }
            seq += 1;
        }
        if gap > 0 {
            stats.lost += gap;
            gaps(gap, out);
        }
        self.next = Some(seq);
        Ok(stats)
    }

    /// The stream's header: entries to the end of the file, and the counts the
    /// ring had at the first read.
    fn header(&self, written: u64, oldest: u64) -> [u8; HEADER_BYTES] {
        let l = self.layout;
        let mut h = [0u8; HEADER_BYTES];
        h[0..4].copy_from_slice(MAGIC);
        h[4..6].copy_from_slice(&VERSION.to_le_bytes());
        h[6..8].copy_from_slice(&(ENTRY_BYTES as u16).to_le_bytes());
        h[8..12].copy_from_slice(&l.clock_id.to_le_bytes());
        h[12..16].copy_from_slice(&l.capacity.to_le_bytes());
        h[16..20].copy_from_slice(&(written as u32).to_le_bytes());
        h[20..24].copy_from_slice(&(oldest as u32).to_le_bytes());
        h[28..32].copy_from_slice(&ENTRIES_TO_EOF.to_le_bytes());
        h[32..40].copy_from_slice(&l.resolution_ns.to_le_bytes());
        h
    }
}

/// QEMU's human monitor, on a Unix socket.
pub struct Monitor {
    stream: BufReader<UnixStream>,
}

/// The prompt the monitor prints when a command is done.
const PROMPT: &[u8] = b"(qemu) ";

impl Monitor {
    /// Connect to `socket`, waiting up to `wait` for QEMU to create it.
    ///
    /// # Errors
    /// The socket never appeared, or the monitor never prompted.
    pub fn connect(socket: &Path, wait: Duration) -> Result<Self> {
        let deadline = Instant::now() + wait;
        let stream = loop {
            match UnixStream::connect(socket) {
                Ok(s) => break s,
                Err(e) if Instant::now() >= deadline => {
                    return Err(eyre!(
                        "the QEMU monitor at {} never answered: {e}",
                        socket.display()
                    ));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        };
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut m = Self {
            stream: BufReader::new(stream),
        };
        m.until_prompt()?;
        Ok(m)
    }

    fn until_prompt(&mut self) -> Result<Vec<u8>> {
        let mut seen = Vec::new();
        loop {
            let mut buf = Vec::new();
            let n = self
                .stream
                .read_until(b' ', &mut buf)
                .wrap_err("reading the QEMU monitor")?;
            if n == 0 {
                bail!("the QEMU monitor closed (QEMU exited)");
            }
            seen.extend_from_slice(&buf);
            if seen.ends_with(PROMPT) {
                return Ok(seen);
            }
        }
    }

    /// `pmemsave addr len file`, then read the file back.
    ///
    /// # Errors
    /// The monitor failed, or the file was not written in full.
    pub fn pmemsave(&mut self, addr: u64, len: u64, file: &Path) -> Result<Vec<u8>> {
        let _ = std::fs::remove_file(file);
        let cmd = format!("pmemsave {addr:#x} {len} \"{}\"\n", file.display());
        self.stream.get_mut().write_all(cmd.as_bytes())?;
        let said = self.until_prompt()?;
        let mut bytes = Vec::new();
        std::fs::File::open(file)
            .and_then(|mut f| f.read_to_end(&mut bytes))
            .wrap_err_with(|| {
                format!(
                    "the QEMU monitor wrote no {} ({})",
                    file.display(),
                    String::from_utf8_lossy(&said).trim()
                )
            })?;
        if bytes.len() as u64 != len {
            bail!("pmemsave wrote {} bytes of {len}", bytes.len());
        }
        Ok(bytes)
    }
}

/// One capture in progress: the monitor, where the ring is, the reader, and
/// the file the stream goes to.
pub struct Capture {
    monitor: Monitor,
    symbols: RingSymbols,
    reader: Option<MemoryCapture>,
    scratch: PathBuf,
    out: std::fs::File,
    /// Totals over the run.
    pub total: ReadStats,
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.scratch);
    }
}

impl Capture {
    /// Start: connect to the monitor and open `out`.
    ///
    /// # Errors
    /// The monitor did not answer, or `out` cannot be created.
    pub fn start(
        socket: &Path,
        symbols: RingSymbols,
        out: &Path,
        scratch: PathBuf,
    ) -> Result<Self> {
        let monitor = Monitor::connect(socket, Duration::from_secs(20))?;
        let out =
            std::fs::File::create(out).wrap_err_with(|| format!("creating {}", out.display()))?;
        Ok(Self {
            monitor,
            symbols,
            reader: None,
            scratch,
            out,
            total: ReadStats::default(),
        })
    }

    /// Read the ring once and append what is new to the stream.
    ///
    /// # Errors
    /// The monitor failed, or the image's layout is not one this reads.
    pub fn poll(&mut self, last: bool) -> Result<ReadStats> {
        let ring =
            self.monitor
                .pmemsave(self.symbols.ring, self.symbols.ring_bytes, &self.scratch)?;
        if self.reader.is_none() {
            // The descriptor's resolution is written when the executor
            // installs the ring, so it is read once the ring holds something
            // (or at the very end): the header states it once and for all.
            let b =
                self.monitor
                    .pmemsave(self.symbols.layout, LAYOUT_BYTES as u64, &self.scratch)?;
            let layout = Layout::parse(&b)?;
            if layout.ring_bytes() != self.symbols.ring_bytes {
                bail!(
                    "the ELF's `{RING_SYMBOL}` is {} bytes and its layout says {}: the ELF \
                     is not the image that is running",
                    self.symbols.ring_bytes,
                    layout.ring_bytes()
                );
            }
            let written = written_total(
                word(&ring, layout.next_offset as usize),
                word(&ring, layout.epoch_offset as usize),
            );
            if written == 0 && !last {
                return Ok(ReadStats::default());
            }
            self.reader = Some(MemoryCapture::new(layout));
        }
        let mut bytes = Vec::new();
        let stats = self
            .reader
            .as_mut()
            .expect("set above")
            .read(&ring, last, &mut bytes)?;
        self.out.write_all(&bytes)?;
        self.out.flush()?;
        self.total.records += stats.records;
        self.total.lost += stats.lost;
        self.total.written = stats.written;
        Ok(stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAP: u32 = 4;

    fn layout() -> Layout {
        Layout {
            capacity: CAP,
            record_bytes: 16,
            next_offset: 0,
            epoch_offset: 4,
            full_offset: 8,
            slots_offset: 12,
            clock_id: 1,
            resolution_ns: 1_000_000,
        }
    }

    /// A ring's bytes as the image lays them out, after `written` events with
    /// arg = sequence; `busy` names a slot whose writer has not published.
    fn ring(written: u64, busy: Option<u64>) -> Vec<u8> {
        let mut b = vec![0u8; 12 + CAP as usize * 16];
        let next = written as u32;
        // Half-laps acknowledged: both boundaries every 2^32.
        let epoch = ((written >> 32) * 2 + u64::from(next >> 31)) as u32;
        b[0..4].copy_from_slice(&next.to_le_bytes());
        b[4..8].copy_from_slice(&epoch.to_le_bytes());
        b[8..12].copy_from_slice(&u32::from(written >= u64::from(CAP)).to_le_bytes());
        for seq in written.saturating_sub(u64::from(CAP))..written {
            let at = 12 + (seq % u64::from(CAP)) as usize * 16;
            let id = if Some(seq) == busy { BUSY_ID } else { 19 };
            let head = (id << 24) | (seq as u32 & 0x00ff_ffff);
            b[at..at + 4].copy_from_slice(&head.to_le_bytes());
            b[at + 4..at + 8].copy_from_slice(&(seq as u32).to_le_bytes());
            b[at + 8..at + 16].copy_from_slice(&(seq * 10).to_le_bytes());
        }
        b
    }

    /// (id, arg) of each entry after the header, if any.
    fn entries(b: &[u8]) -> Vec<(u32, u32)> {
        let body = if b.starts_with(MAGIC) {
            &b[HEADER_BYTES..]
        } else {
            b
        };
        body.chunks(ENTRY_BYTES)
            .map(|e| (word(e, 0), word(e, 4)))
            .collect()
    }

    #[test]
    fn what_was_overwritten_before_the_first_read_is_stated() {
        let mut c = MemoryCapture::new(layout());
        let mut out = Vec::new();
        let s = c.read(&ring(6, None), false, &mut out).unwrap();
        assert_eq!(
            entries(&out),
            [(GAP, 2), (19, 2), (19, 3), (19, 4), (19, 5)]
        );
        assert_eq!((s.records, s.lost, s.written), (4, 2, 6));
    }

    #[test]
    fn the_first_read_writes_the_header_and_what_the_ring_holds() {
        let mut c = MemoryCapture::new(layout());
        let mut out = Vec::new();
        let s = c.read(&ring(3, None), false, &mut out).unwrap();
        assert_eq!(&out[0..4], MAGIC);
        assert_eq!(word(&out, 28), ENTRIES_TO_EOF);
        assert_eq!(u64::from(word(&out, 32)), 1_000_000);
        assert_eq!(entries(&out), [(19, 0), (19, 1), (19, 2)]);
        assert_eq!((s.records, s.lost, s.written), (3, 0, 3));
    }

    #[test]
    fn a_poll_period_the_ring_outruns_states_the_loss_exactly() {
        let mut c = MemoryCapture::new(layout());
        let mut out = Vec::new();
        c.read(&ring(2, None), false, &mut out).unwrap();
        out.clear();
        // A burst of 9 between polls into a ring of 4: 5 are gone.
        let s = c.read(&ring(11, None), false, &mut out).unwrap();
        assert_eq!(
            entries(&out),
            [(GAP, 5), (19, 7), (19, 8), (19, 9), (19, 10)]
        );
        assert_eq!((s.records, s.lost), (4, 5));
    }

    #[test]
    fn a_slot_still_being_written_is_read_next_time_and_lost_only_at_the_end() {
        let mut c = MemoryCapture::new(layout());
        let mut out = Vec::new();
        c.read(&ring(2, Some(1)), false, &mut out).unwrap();
        assert_eq!(entries(&out), [(19, 0)]);
        out.clear();
        c.read(&ring(3, None), false, &mut out).unwrap();
        assert_eq!(entries(&out), [(19, 1), (19, 2)]);
        out.clear();
        let s = c.read(&ring(4, Some(3)), true, &mut out).unwrap();
        assert_eq!(entries(&out), [(GAP, 1)]);
        assert_eq!(s.lost, 1);
    }

    #[test]
    fn the_count_stays_exact_past_two_to_the_32() {
        let mut c = MemoryCapture::new(layout());
        let mut out = Vec::new();
        let base = (1u64 << 32) + 6;
        c.read(&ring(base, None), false, &mut out).unwrap();
        out.clear();
        let s = c.read(&ring(base + 6, None), false, &mut out).unwrap();
        assert_eq!(s.written, base + 6);
        assert_eq!(s.lost, 2);
        assert_eq!(entries(&out)[0], (GAP, 2));
    }

    #[test]
    fn an_unacknowledged_half_lap_is_counted() {
        assert_eq!(written_total((1 << 31) + 5, 0), (1 << 31) + 5);
        assert_eq!(written_total(7, 1), (1 << 32) + 7);
        assert_eq!(written_total(7, 2), (1 << 32) + 7);
        assert_eq!(written_total(0, 0), 0);
    }

    #[test]
    fn a_layout_this_reader_does_not_know_is_refused() {
        let mut b = vec![0u8; LAYOUT_BYTES];
        b[0..4].copy_from_slice(b"NRTL");
        b[4..8].copy_from_slice(&1u32.to_le_bytes());
        b[8..12].copy_from_slice(&4u32.to_le_bytes());
        b[12..16].copy_from_slice(&16u32.to_le_bytes());
        b[28..32].copy_from_slice(&12u32.to_le_bytes());
        b[36..40].copy_from_slice(&5u32.to_le_bytes());
        let l = Layout::parse(&b).unwrap();
        assert_eq!((l.capacity, l.slots_offset, l.resolution_ns), (4, 12, 5));
        assert_eq!(l.ring_bytes(), 12 + 4 * 16);
        let mut bad = b.clone();
        bad[4..8].copy_from_slice(&2u32.to_le_bytes());
        assert!(Layout::parse(&bad).is_err());
        let mut bad = b.clone();
        bad[8..12].copy_from_slice(&3u32.to_le_bytes());
        assert!(Layout::parse(&bad).is_err());
        b[0] = b'X';
        assert!(Layout::parse(&b).is_err());
    }
}
