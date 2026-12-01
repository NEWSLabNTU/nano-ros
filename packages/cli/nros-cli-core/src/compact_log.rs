//! The host half of the compact log format.
//!
//! An image built with `log.format = "compact"` prints each record as its
//! board-side prefix (`[INFO] name: `) followed by `\x1bNL1:` and the base64 of
//! a frame: an index into the image's `.nros_log` section and the record's
//! arguments. The format strings stay in the ELF. [`Decoding`] wraps a console
//! stream and gives the reader the line the text format would have printed, so
//! `nros run`, `nros monitor`, their logs and their `--expect` grading all see
//! text. Every other byte passes through unchanged, and as soon as it arrives.
//!
//! The table comes from the image's ELF ([`load_table`]): the `.nros_log`
//! section and the GNU build-id, which every frame carries the first bytes of,
//! so a board running another build is reported as that, never misprinted.

use std::{
    io::{self, Read},
    path::Path,
    sync::Arc,
};

use nros_log_wire::{
    LINE_MARKER,
    decode::{Rendered, Table, render_line},
};
use object::{Object, ObjectSection};

/// The section a compact image's call sites live in.
const SECTION: &str = nros_log_wire::entry::SECTION;
/// The note the linker writes with `--build-id`.
const BUILD_ID_NOTE: &str = ".note.gnu.build-id";

/// Read `elf`'s compact log table. An ELF with no `.nros_log` section (a text
/// image) gives an empty table, so a compact line from it reads as an entry
/// the ELF does not have rather than as one with no ELF at all.
///
/// # Errors
/// The file cannot be read or is not an object file.
pub fn load_table(elf: &Path) -> Result<Table, String> {
    let bytes = std::fs::read(elf).map_err(|e| format!("reading {}: {e}", elf.display()))?;
    let file = object::File::parse(&*bytes)
        .map_err(|e| format!("{} is not an ELF: {e}", elf.display()))?;
    let data = |name: &str| -> Option<Vec<u8>> {
        file.section_by_name(name)
            .and_then(|s| s.data().ok())
            .map(<[u8]>::to_vec)
    };
    Ok(Table {
        section: data(SECTION).unwrap_or_default(),
        build_id: data(BUILD_ID_NOTE).and_then(|n| nros_log_wire::build_id_prefix(&n)),
    })
}

/// The table for a session whose image is `elf`, or `None` with no ELF. An
/// ELF that cannot be read is reported once on stderr and treated as none:
/// the console still runs, and each compact line says it could not be read.
#[must_use]
pub fn table_for(elf: Option<&Path>) -> Option<Arc<Table>> {
    let elf = elf?;
    match load_table(elf) {
        Ok(t) => Some(Arc::new(t)),
        Err(e) => {
            eprintln!("nros: compact log lines will print undecoded: {e}");
            None
        }
    }
}

/// A console stream with its compact log lines decoded.
///
/// Bytes pass through as they arrive. An escape byte that starts the line marker is
/// held, with the rest of its line, until the line ends; the held bytes are
/// then replaced by the decoded text (or by a bracketed reason, never
/// dropped). An escape byte that turns out to start something else (a colour code)
/// is released as soon as it stops matching the marker.
pub struct Decoding<R> {
    inner: R,
    table: Option<Arc<Table>>,
    out: Vec<u8>,
    out_at: usize,
    held: Option<Vec<u8>>,
}

/// A held line longer than this is not a record this build wrote: release it.
const HELD_LIMIT: usize = 64 * 1024;

impl<R: Read> Decoding<R> {
    /// Decode `inner`'s compact lines with `table` (`None`: no ELF).
    pub fn new(inner: R, table: Option<Arc<Table>>) -> Self {
        Self {
            inner,
            table,
            out: Vec::new(),
            out_at: 0,
            held: None,
        }
    }

    fn feed(&mut self, chunk: &[u8]) {
        let marker = LINE_MARKER.as_bytes();
        for &b in chunk {
            match self.held.as_mut() {
                None if b == marker[0] => self.held = Some(vec![b]),
                None => self.out.push(b),
                Some(held) => {
                    held.push(b);
                    if b == b'\n' {
                        let held = self.held.take().unwrap_or_default();
                        self.finish(&held);
                    } else if (held.len() <= marker.len() && !marker.starts_with(held))
                        || held.len() > HELD_LIMIT
                    {
                        let held = self.held.take().unwrap_or_default();
                        self.out.extend_from_slice(&held);
                    }
                }
            }
        }
    }

    /// A held line, ending in its `\n` (or the stream's end).
    fn finish(&mut self, held: &[u8]) {
        let body = held.strip_suffix(b"\n").unwrap_or(held);
        let (body, cr) = match body.strip_suffix(b"\r") {
            Some(b) => (b, true),
            None => (body, false),
        };
        let text = String::from_utf8_lossy(body);
        match render_line(&text, self.table.as_deref()) {
            Rendered::Text => self.out.extend_from_slice(held),
            Rendered::Formatted(s) | Rendered::Raw(s) => {
                self.out.extend_from_slice(s.as_bytes());
                if cr {
                    self.out.push(b'\r');
                }
                if held.ends_with(b"\n") {
                    self.out.push(b'\n');
                }
            }
        }
    }
}

impl<R: Read> Read for Decoding<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.out_at < self.out.len() {
                let n = buf.len().min(self.out.len() - self.out_at);
                buf[..n].copy_from_slice(&self.out[self.out_at..self.out_at + n]);
                self.out_at += n;
                if self.out_at == self.out.len() {
                    self.out.clear();
                    self.out_at = 0;
                }
                return Ok(n);
            }
            let mut chunk = [0u8; 8192];
            let n = match self.inner.read(&mut chunk) {
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if n == 0 {
                // The stream ended inside a held line: it is a line too.
                match self.held.take() {
                    Some(held) => self.finish(&held),
                    None => return Ok(0),
                }
                continue;
            }
            self.feed(&chunk[..n]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nros_log_wire::{FrameHead, FrameWriter, entry};

    /// One printf entry at offset 0, and the console line a board prints for
    /// it with `args`.
    fn compact_line(build_id: [u8; 4], args: impl FnOnce(&mut FrameWriter<'_>)) -> (Table, String) {
        let fmt = "n=%d s=%s\0";
        let file = "a.c\0";
        let mut section = vec![entry::KIND_PRINTF, 0xff];
        section.extend_from_slice(&7u32.to_le_bytes());
        section.extend_from_slice(&(fmt.len() as u16).to_le_bytes());
        section.extend_from_slice(&(file.len() as u16).to_le_bytes());
        section.extend_from_slice(fmt.as_bytes());
        section.extend_from_slice(file.as_bytes());
        let mut buf = [0u8; 128];
        let head = FrameHead {
            build_id,
            index: 0,
            line: 7,
            fmt_len: (fmt.len() - 1) as u32,
            timestamp_ns: None,
        };
        let mut w = FrameWriter::new(&mut buf, &head).unwrap();
        args(&mut w);
        let mut line = String::new();
        nros_log_wire::write_line(w.finish(), |b| {
            line.push_str(std::str::from_utf8(b).unwrap())
        });
        let table = Table {
            section,
            build_id: Some([1, 2, 3, 4]),
        };
        (table, line)
    }

    fn decode(input: &[u8], table: Option<Table>, chunk: usize) -> String {
        // Feed in small chunks: a marker split across reads must still match.
        struct Chunked<'a>(&'a [u8], usize);
        impl Read for Chunked<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = self.0.len().min(self.1).min(buf.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        let mut out = String::new();
        Decoding::new(Chunked(input, chunk), table.map(Arc::new))
            .read_to_string(&mut out)
            .unwrap();
        out
    }

    #[test]
    fn a_compact_line_reads_as_the_text_it_stands_for() {
        let (table, line) = compact_line([1, 2, 3, 4], |w| {
            w.push_i64(-3);
            w.push_str("ok");
        });
        let input = format!("boot\n[INFO] talker: {line}\r\n\x1b[1mbold\x1b[0m\ntail");
        for chunk in [1, 3, 4096] {
            assert_eq!(
                decode(input.as_bytes(), Some(table.clone()), chunk),
                "boot\n[INFO] talker: n=-3 s=ok\r\n\x1b[1mbold\x1b[0m\ntail",
                "chunk {chunk}"
            );
        }
    }

    #[test]
    fn a_compact_line_with_no_elf_or_another_build_says_so() {
        let (table, line) = compact_line([9, 9, 9, 9], |w| {
            w.push_i64(1);
            w.push_str("x");
        });
        let input = format!("[WARN] n: {line}\n");
        assert_eq!(
            decode(input.as_bytes(), None, 4096),
            "[WARN] n: [compact log #0: no ELF to read it; pass --elf]\n"
        );
        let other = decode(input.as_bytes(), Some(table), 4096);
        assert!(
            other.starts_with("[WARN] n: [compact log #0: the board runs build 09090909"),
            "{other}"
        );
    }

    #[test]
    fn a_compact_line_cut_by_the_stream_end_is_still_decoded() {
        let (table, line) = compact_line([1, 2, 3, 4], |w| {
            w.push_i64(5);
            w.push_str("z");
        });
        assert_eq!(decode(line.as_bytes(), Some(table), 7), "n=5 s=z");
    }
}
