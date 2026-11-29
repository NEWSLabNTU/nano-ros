//! Standard base64 (RFC 4648, with padding): streamed on the board, decoded on
//! the host.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encode `inp`, handing `out` one 4-byte group at a time.
pub fn encode_chunks(inp: &[u8], out: &mut impl FnMut(&[u8])) {
    for chunk in inp.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        let mut g = [
            ALPHABET[(n >> 18) as usize & 63],
            ALPHABET[(n >> 12) as usize & 63],
            ALPHABET[(n >> 6) as usize & 63],
            ALPHABET[n as usize & 63],
        ];
        if chunk.len() < 3 {
            g[3] = b'=';
        }
        if chunk.len() < 2 {
            g[2] = b'=';
        }
        out(&g);
    }
}

fn value(c: u8) -> Option<u32> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    } as u32)
}

/// Decode `inp` into `out`, returning the byte count, or `None` on a bad
/// character, a bad length, or an `out` too small (`inp.len() / 4 * 3`).
#[must_use]
pub fn decode(inp: &[u8], out: &mut [u8]) -> Option<usize> {
    if !inp.len().is_multiple_of(4) {
        return None;
    }
    let mut n = 0;
    for g in inp.chunks(4) {
        let pad = g.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 {
            return None;
        }
        let mut v = 0u32;
        for &c in &g[..4 - pad] {
            v = v << 6 | value(c)?;
        }
        v <<= 6 * pad as u32;
        let bytes = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
        let take = 3 - pad;
        out.get_mut(n..n + take)?.copy_from_slice(&bytes[..take]);
        n += take;
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(inp: &[u8], out: &mut [u8]) -> usize {
        let mut n = 0;
        encode_chunks(inp, &mut |g: &[u8]| {
            out[n..n + g.len()].copy_from_slice(g);
            n += g.len();
        });
        n
    }

    #[test]
    fn matches_rfc_4648_vectors_and_round_trips() {
        let cases: [(&[u8], &[u8]); 4] = [
            (b"", b""),
            (b"f", b"Zg=="),
            (b"fo", b"Zm8="),
            (b"foobar", b"Zm9vYmFy"),
        ];
        for (raw, want) in cases {
            let mut e = [0u8; 16];
            let n = enc(raw, &mut e);
            assert_eq!(&e[..n], want);
            let mut d = [0u8; 16];
            assert_eq!(decode(&e[..n], &mut d), Some(raw.len()));
            assert_eq!(&d[..raw.len()], raw);
        }
    }

    #[test]
    fn rejects_a_bad_character_or_length() {
        let mut d = [0u8; 8];
        assert_eq!(decode(b"Zm9", &mut d), None);
        assert_eq!(decode(b"Zm9!", &mut d), None);
    }
}
