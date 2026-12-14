// RFC-0132, phase-478 I53 amendment (A4).

//! `nros dev can-gateway`: the host end of the CAN frame driver's `udp`
//! backend. It forwards between the backend's datagrams and a SocketCAN
//! interface, both ways, and counts what it could not forward.
//!
//! The datagram is A3's: one frame, a 14-byte little-endian header
//! (magic `NC`, version 1, header flags 0, a 16-bit sequence number, two
//! reserved bytes, the CAN id, the frame flags, the payload length), then the
//! payload. A datagram is taken only from the image's address (`--image`)
//! and only when its length, header and frame check out; anything else is
//! refused and counted. The image's address is stated, not learned, so an
//! image that only receives gets frames from the first one.
//!
//! A test-bench tool, not part of any image: Linux only (SocketCAN).

use std::fmt;

/// The header bytes before the payload.
pub const HDR: usize = 14;
const FLAG_EXT: u8 = 0x01;
const FLAG_FD: u8 = 0x02;
const FLAG_BRS: u8 = 0x04;
const WIRE_FLAGS: u8 = FLAG_EXT | FLAG_FD | FLAG_BRS;
const STD_ID_MAX: u32 = 0x7FF;
const EXT_ID_MAX: u32 = 0x1FFF_FFFF;
/// The payload sizes an FD frame may carry; a classic frame carries 0..=8.
const FD_LENS: [u8; 7] = [12, 16, 20, 24, 32, 48, 64];

/// One CAN frame as the wire carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// 11- or 29-bit identifier, per `ext`.
    pub id: u32,
    /// A 29-bit identifier.
    pub ext: bool,
    /// A CAN FD frame.
    pub fd: bool,
    /// FD bit-rate switch.
    pub brs: bool,
    /// The payload, 0..=8 bytes classic, an FD size otherwise.
    pub data: Vec<u8>,
}

/// Why a datagram was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Too short, not `NC`, reserved bytes set, a length that is not the
    /// header plus `len`, an unknown frame flag, or a frame that fails the
    /// frame check (id range, payload size, BRS without FD).
    Malformed,
    /// A version other than 1, or a header flag set.
    Version,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Refusal::Malformed => "malformed",
            Refusal::Version => "unknown version or header flags",
        })
    }
}

fn len_ok(fd: bool, len: usize) -> bool {
    len <= 8 || (fd && FD_LENS.contains(&u8::try_from(len).unwrap_or(0)))
}

/// Decode one datagram into its sequence number and frame.
pub fn decode(buf: &[u8]) -> Result<(u16, Frame), Refusal> {
    if buf.len() < HDR || buf[0] != b'N' || buf[1] != b'C' {
        return Err(Refusal::Malformed);
    }
    if buf[2] != 1 || buf[3] != 0 {
        return Err(Refusal::Version);
    }
    let len = usize::from(buf[13]);
    let flags = buf[12];
    if buf[6] != 0 || buf[7] != 0 || buf.len() != HDR + len || flags & !WIRE_FLAGS != 0 {
        return Err(Refusal::Malformed);
    }
    let frame = Frame {
        id: u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]),
        ext: flags & FLAG_EXT != 0,
        fd: flags & FLAG_FD != 0,
        brs: flags & FLAG_BRS != 0,
        data: buf[HDR..].to_vec(),
    };
    let id_max = if frame.ext { EXT_ID_MAX } else { STD_ID_MAX };
    if frame.id > id_max || (frame.brs && !frame.fd) || !len_ok(frame.fd, len) {
        return Err(Refusal::Malformed);
    }
    Ok((u16::from_le_bytes([buf[4], buf[5]]), frame))
}

/// Encode one frame as a datagram with sequence number `seq`.
///
/// # Panics
/// A payload over 64 bytes (the caller builds frames from a CAN socket,
/// which never gives one).
#[must_use]
pub fn encode(seq: u16, frame: &Frame) -> Vec<u8> {
    let len = u8::try_from(frame.data.len()).expect("a CAN payload is at most 64 bytes");
    let mut flags = 0;
    if frame.ext {
        flags |= FLAG_EXT;
    }
    if frame.fd {
        flags |= FLAG_FD;
    }
    if frame.brs {
        flags |= FLAG_BRS;
    }
    let mut out = Vec::with_capacity(HDR + frame.data.len());
    out.extend_from_slice(b"NC");
    out.push(1);
    out.push(0);
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&frame.id.to_le_bytes());
    out.push(flags);
    out.push(len);
    out.extend_from_slice(&frame.data);
    out
}

/// What the gateway forwarded and refused, printed on exit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Datagrams from the image put on the bus.
    pub to_bus: u64,
    /// Frames from the bus sent to the image.
    pub to_image: u64,
    /// Datagrams not from `--image`.
    pub wrong_source: u64,
    /// Malformed datagrams.
    pub malformed: u64,
    /// Datagrams with an unknown version or header flags.
    pub version: u64,
    /// FD frames refused because the interface carries classic frames only.
    pub fd_on_classic: u64,
    /// Bus frames not forwarded: remote (RTR) and error frames.
    pub unsupported: u64,
    /// Sequence numbers the image skipped.
    pub gaps: u64,
    /// Datagrams that arrived behind the newest one seen.
    pub reordered: u64,
    last_seq: Option<u16>,
}

impl Counters {
    /// Account for sequence number `seq` arriving from the image.
    pub fn saw_seq(&mut self, seq: u16) {
        if let Some(last) = self.last_seq {
            // The distance past the expected number, in the 16-bit circle.
            let d = seq.wrapping_sub(last.wrapping_add(1)).cast_signed();
            if d > 0 {
                self.gaps += u64::from(d.unsigned_abs());
            } else if d < 0 {
                self.reordered += 1;
                return; // the newest stays the newest
            }
        }
        self.last_seq = Some(seq);
    }

    /// Account for a refused datagram.
    pub fn refused(&mut self, why: Refusal) {
        match why {
            Refusal::Malformed => self.malformed += 1,
            Refusal::Version => self.version += 1,
        }
    }
}

impl fmt::Display for Counters {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "nros dev can-gateway: {} to the bus, {} to the image; refused: {} not from the \
             image, {} malformed, {} unknown version, {} FD on a classic interface, {} \
             remote or error frames; sequence: {} skipped, {} reordered",
            self.to_bus,
            self.to_image,
            self.wrong_source,
            self.malformed,
            self.version,
            self.fd_on_classic,
            self.unsupported,
            self.gaps,
            self.reordered
        )
    }
}

#[cfg(target_os = "linux")]
pub use linux::run;

#[cfg(not(target_os = "linux"))]
/// SocketCAN is Linux's: refused elsewhere.
pub fn run(_args: &super::dev::CanGatewayArgs) -> eyre::Result<()> {
    eyre::bail!("nros dev can-gateway needs SocketCAN, which is Linux only")
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Counters, Frame, decode, encode};
    use eyre::{WrapErr as _, bail, eyre};
    use std::{
        net::{SocketAddr, SocketAddrV4, UdpSocket},
        os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd},
        sync::atomic::{AtomicBool, Ordering},
        time::{Duration, Instant},
    };

    static STOP: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_signal(_: libc::c_int) {
        STOP.store(true, Ordering::SeqCst);
    }

    const CAN_MTU: usize = std::mem::size_of::<libc::can_frame>();
    const CANFD_MTU: usize = std::mem::size_of::<libc::canfd_frame>();

    /// A raw SocketCAN socket on `iface`, with FD frames when the interface
    /// carries them. Returns the socket and whether FD is on.
    fn open_can(iface: &str) -> eyre::Result<(OwnedFd, bool)> {
        let name = std::ffi::CString::new(iface).map_err(|_| eyre!("--can {iface:?}"))?;
        // SAFETY: a NUL-terminated name.
        let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
        if index == 0 {
            bail!("nros dev can-gateway: no CAN interface `{iface}` (is it up? `ip link`)");
        }
        // SAFETY: plain socket(2).
        let raw = unsafe { libc::socket(libc::PF_CAN, libc::SOCK_RAW, libc::CAN_RAW) };
        if raw < 0 {
            return Err(std::io::Error::last_os_error())
                .wrap_err("nros dev can-gateway: a SocketCAN socket");
        }
        // SAFETY: `raw` is a fresh descriptor this function owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        // The interface MTU says whether it carries FD frames.
        // SAFETY: zeroed ifreq with the name copied in, then SIOCGIFMTU.
        let mtu = unsafe {
            let mut req: libc::ifreq = std::mem::zeroed();
            // `c_char` is `i8` on x86_64 and `u8` on aarch64 Linux: copy the
            // byte's bits, never a signedness cast, so both targets build.
            for (d, s) in req.ifr_name.iter_mut().zip(iface.bytes()) {
                *d = libc::c_char::from_ne_bytes([s]);
            }
            if libc::ioctl(raw, libc::SIOCGIFMTU, &mut req) < 0 {
                return Err(std::io::Error::last_os_error())
                    .wrap_err_with(|| format!("nros dev can-gateway: the MTU of `{iface}`"));
            }
            usize::try_from(req.ifr_ifru.ifru_mtu).unwrap_or(0)
        };
        let fd_on = mtu == CANFD_MTU;
        if fd_on {
            let one: libc::c_int = 1;
            // SAFETY: setsockopt with a c_int.
            let rc = unsafe {
                libc::setsockopt(
                    raw,
                    libc::SOL_CAN_RAW,
                    libc::CAN_RAW_FD_FRAMES,
                    std::ptr::from_ref(&one).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                )
            };
            if rc < 0 {
                return Err(std::io::Error::last_os_error())
                    .wrap_err("nros dev can-gateway: CAN_RAW_FD_FRAMES");
            }
        }
        // SAFETY: zeroed sockaddr_can, family and index set, then bind(2).
        let rc = unsafe {
            let mut addr: libc::sockaddr_can = std::mem::zeroed();
            addr.can_family = libc::AF_CAN as libc::sa_family_t;
            addr.can_ifindex = libc::c_int::try_from(index).unwrap_or(0);
            libc::bind(
                raw,
                std::ptr::from_ref(&addr).cast(),
                std::mem::size_of::<libc::sockaddr_can>() as libc::socklen_t,
            )
        };
        if rc < 0 {
            return Err(std::io::Error::last_os_error())
                .wrap_err_with(|| format!("nros dev can-gateway: binding to `{iface}`"));
        }
        Ok((fd, fd_on))
    }

    /// Write `frame` on the CAN socket. `Ok(false)`: refused, FD on a
    /// classic interface.
    fn put_frame(can: RawFd, fd_on: bool, frame: &Frame) -> eyre::Result<bool> {
        let mut id = frame.id;
        if frame.ext {
            id |= libc::CAN_EFF_FLAG;
        }
        let len = frame.data.len();
        let n = if frame.fd {
            if !fd_on {
                return Ok(false);
            }
            // SAFETY: zeroed canfd_frame, fields set, then write(2) of its size.
            unsafe {
                let mut f: libc::canfd_frame = std::mem::zeroed();
                f.can_id = id;
                f.len = u8::try_from(len).unwrap_or(0);
                if frame.brs {
                    f.flags = libc::CANFD_BRS as u8;
                }
                f.data[..len].copy_from_slice(&frame.data);
                libc::write(can, std::ptr::from_ref(&f).cast(), CANFD_MTU)
            }
        } else {
            // SAFETY: zeroed can_frame, fields set, then write(2) of its size.
            unsafe {
                let mut f: libc::can_frame = std::mem::zeroed();
                f.can_id = id;
                f.can_dlc = u8::try_from(len).unwrap_or(0);
                f.data[..len].copy_from_slice(&frame.data);
                libc::write(can, std::ptr::from_ref(&f).cast(), CAN_MTU)
            }
        };
        if n < 0 {
            return Err(std::io::Error::last_os_error())
                .wrap_err("nros dev can-gateway: writing a CAN frame");
        }
        Ok(true)
    }

    /// Read one frame from the CAN socket. `None`: a remote or error frame.
    fn get_frame(can: RawFd) -> eyre::Result<Option<Frame>> {
        // SAFETY: a zeroed canfd_frame is a valid buffer for read(2) of up to
        // its size; a classic frame fills the first CAN_MTU bytes, whose
        // layout canfd_frame shares.
        let (f, n) = unsafe {
            let mut f: libc::canfd_frame = std::mem::zeroed();
            let n = libc::read(can, std::ptr::from_mut(&mut f).cast(), CANFD_MTU);
            (f, n)
        };
        let n = usize::try_from(n).map_err(|_| {
            eyre!(
                "nros dev can-gateway: reading a CAN frame: {}",
                std::io::Error::last_os_error()
            )
        })?;
        if f.can_id & (libc::CAN_RTR_FLAG | libc::CAN_ERR_FLAG) != 0 {
            return Ok(None);
        }
        let ext = f.can_id & libc::CAN_EFF_FLAG != 0;
        let id = f.can_id
            & if ext {
                libc::CAN_EFF_MASK
            } else {
                libc::CAN_SFF_MASK
            };
        let fd = n == CANFD_MTU;
        let len = usize::from(f.len).min(if fd { 64 } else { 8 });
        Ok(Some(Frame {
            id,
            ext,
            fd,
            brs: fd && (f.flags & libc::CANFD_BRS as u8) != 0,
            data: f.data[..len].to_vec(),
        }))
    }

    /// `nros dev can-gateway`: forward until SIGINT / SIGTERM or `--duration`,
    /// then print the counters.
    pub fn run(args: &crate::cmd::dev::CanGatewayArgs) -> eyre::Result<()> {
        let listen: SocketAddrV4 = args
            .listen
            .parse()
            .wrap_err_with(|| format!("--listen {:?}: an IPv4 address:port", args.listen))?;
        let image: SocketAddrV4 = args
            .image
            .parse()
            .wrap_err_with(|| format!("--image {:?}: an IPv4 address:port", args.image))?;
        let (can, fd_on) = open_can(&args.can)?;
        let udp = UdpSocket::bind(listen)
            .wrap_err_with(|| format!("nros dev can-gateway: binding {listen}"))?;
        let handler: extern "C" fn(libc::c_int) = on_signal;
        // SAFETY: installing a handler that only stores an atomic.
        unsafe {
            libc::signal(libc::SIGINT, handler as libc::sighandler_t);
            libc::signal(libc::SIGTERM, handler as libc::sighandler_t);
        }
        eprintln!(
            "nros dev can-gateway: {listen} <-> {} ({}), image {image}",
            args.can,
            if fd_on { "CAN FD" } else { "classic" }
        );
        let deadline = args
            .duration
            .map(|s| Instant::now() + Duration::from_secs(s));
        let mut c = Counters::default();
        let mut tx_seq: u16 = 0;
        let mut buf = [0u8; 128];
        while !STOP.load(Ordering::SeqCst) && deadline.is_none_or(|d| Instant::now() < d) {
            let mut fds = [
                libc::pollfd {
                    fd: udp.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: can.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: two pollfds, a bounded timeout so STOP and the deadline
            // are read again.
            let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, 200) };
            if rc < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(std::io::Error::last_os_error()).wrap_err("nros dev can-gateway: poll");
            }
            if fds[0].revents & libc::POLLIN != 0 {
                let (n, from) = udp
                    .recv_from(&mut buf)
                    .wrap_err("nros dev can-gateway: receiving a datagram")?;
                if from != SocketAddr::V4(image) {
                    c.wrong_source += 1;
                } else {
                    match decode(&buf[..n]) {
                        Ok((seq, frame)) => {
                            c.saw_seq(seq);
                            if put_frame(can.as_raw_fd(), fd_on, &frame)? {
                                c.to_bus += 1;
                            } else {
                                c.fd_on_classic += 1;
                            }
                        }
                        Err(why) => c.refused(why),
                    }
                }
            }
            if fds[1].revents & libc::POLLIN != 0 {
                match get_frame(can.as_raw_fd())? {
                    Some(frame) => {
                        let _ = udp.send_to(&encode(tx_seq, &frame), image);
                        tx_seq = tx_seq.wrapping_add(1);
                        c.to_image += 1;
                    }
                    None => c.unsupported += 1,
                }
            }
        }
        println!("{c}");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(id: u32, ext: bool, fd: bool, brs: bool, len: usize) -> Frame {
        Frame {
            id,
            ext,
            fd,
            brs,
            data: (0..len).map(|i| u8::try_from(i).unwrap()).collect(),
        }
    }

    #[test]
    fn a_datagram_round_trips_classic_and_fd() {
        for f in [
            frame(0x123, false, false, false, 8),
            frame(0x1ABC_DEF0, true, true, true, 64),
            frame(0x7FF, false, true, false, 12),
            frame(0, false, false, false, 0),
        ] {
            let d = encode(0xBEEF, &f);
            assert_eq!(d.len(), HDR + f.data.len());
            assert_eq!(decode(&d), Ok((0xBEEF, f)));
        }
    }

    #[test]
    fn the_wire_bytes_are_a3s() {
        let d = encode(0x0102, &frame(0x345, false, false, false, 2));
        assert_eq!(
            d,
            [
                b'N', b'C', 1, 0, 0x02, 0x01, 0, 0, 0x45, 0x03, 0, 0, 0, 2, 0, 1
            ]
        );
    }

    #[test]
    fn a_bad_datagram_is_refused_by_reason() {
        let good = encode(1, &frame(0x123, false, false, false, 8));
        let mut v = good.clone();
        v[2] = 2;
        assert_eq!(decode(&v), Err(Refusal::Version));
        let mut h = good.clone();
        h[3] = 1;
        assert_eq!(decode(&h), Err(Refusal::Version));
        for bad in [
            good[..HDR - 1].to_vec(),
            good[..good.len() - 1].to_vec(),
            [b"TC".as_slice(), &good[2..]].concat(),
            {
                let mut r = good.clone();
                r[6] = 1;
                r
            },
            {
                let mut b = good.clone();
                b[12] = 0x04; // BRS without FD
                b
            },
            {
                let mut x = good.clone();
                x[12] = 0x80; // SEND_WAIT_TX is never on the wire
                x
            },
            encode(1, &frame(0x800, false, false, false, 1)), // id over 11 bits
            encode(1, &frame(0x10, false, false, false, 9)),  // classic over 8
            encode(1, &frame(0x10, false, true, false, 13)),  // not an FD size
        ] {
            assert_eq!(decode(&bad), Err(Refusal::Malformed), "{bad:?}");
        }
    }

    #[test]
    fn sequence_gaps_and_reorders_are_counted() {
        let mut c = Counters::default();
        for s in [65534, 65535, 0, 3, 2, 4] {
            c.saw_seq(s);
        }
        // 0 -> 3 skips 1 and 2; 2 arrives behind 3; 4 follows 3.
        assert_eq!((c.gaps, c.reordered), (2, 1));
    }
}
