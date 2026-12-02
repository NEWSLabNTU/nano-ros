//! Unsigned LEB128 and zigzag, the integer encoding of a frame.

/// The longest a `u64` encodes to.
pub const MAX_LEN: usize = 10;

/// Encode `v` into `out`, returning the byte count, or `None` when `out` is
/// shorter than the value's encoding ([`MAX_LEN`] always holds one). Never
/// panics: an embedded encoder has no business carrying a panic path.
#[must_use]
pub fn write(mut v: u64, out: &mut [u8]) -> Option<usize> {
    for (n, slot) in out.iter_mut().enumerate() {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            *slot = b;
            return Some(n + 1);
        }
        *slot = b | 0x80;
    }
    None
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
            let n = write(v, &mut b).unwrap();
            assert_eq!(read(&b[..n]), Some((v, n)), "{v}");
        }
        for v in [0i64, -1, 1, -64, 64, i64::MIN, i64::MAX] {
            assert_eq!(unzigzag(zigzag(v)), v, "{v}");
        }
    }

    #[test]
    fn a_buffer_shorter_than_the_value_is_refused() {
        assert_eq!(write(300, &mut [0u8; 1]), None, "300 takes two bytes");
        assert_eq!(write(0, &mut []), None, "even zero takes one");
        assert_eq!(write(u64::MAX, &mut [0u8; MAX_LEN - 1]), None);
        assert_eq!(write(u64::MAX, &mut [0u8; MAX_LEN]), Some(MAX_LEN));
    }

    #[test]
    fn a_truncated_value_is_refused() {
        assert_eq!(read(&[0x80, 0x80]), None);
        assert_eq!(read(&[]), None);
    }
}
