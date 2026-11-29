//! Unsigned LEB128 and zigzag, the integer encoding of a frame.

/// The longest a `u64` encodes to.
pub const MAX_LEN: usize = 10;

/// Encode `v` into `out` (at least [`MAX_LEN`] bytes, or the value's length),
/// returning the byte count.
pub fn write(mut v: u64, out: &mut [u8]) -> usize {
    let mut n = 0;
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out[n] = b;
            return n + 1;
        }
        out[n] = b | 0x80;
        n += 1;
    }
}

/// Decode one value from the front of `inp`: `(value, bytes read)`, or `None`
/// when it runs off the end or overflows a `u64`.
#[must_use]
pub fn read(inp: &[u8]) -> Option<(u64, usize)> {
    let mut v: u64 = 0;
    for (i, &b) in inp.iter().enumerate().take(MAX_LEN) {
        let part = u64::from(b & 0x7f);
        let shift = 7 * i as u32;
        if shift == 63 && part > 1 {
            return None;
        }
        v |= part << shift;
        if b & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

/// Zigzag: small negative numbers stay short.
#[must_use]
pub const fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

/// Undo [`zigzag`].
#[must_use]
pub const fn unzigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_across_the_range() {
        for v in [0u64, 1, 127, 128, 300, u32::MAX as u64, u64::MAX] {
            let mut b = [0u8; MAX_LEN];
            let n = write(v, &mut b);
            assert_eq!(read(&b[..n]), Some((v, n)), "{v}");
        }
        for v in [0i64, -1, 1, -64, 64, i64::MIN, i64::MAX] {
            assert_eq!(unzigzag(zigzag(v)), v, "{v}");
        }
    }

    #[test]
    fn a_truncated_value_is_refused() {
        assert_eq!(read(&[0x80, 0x80]), None);
        assert_eq!(read(&[]), None);
    }
}
