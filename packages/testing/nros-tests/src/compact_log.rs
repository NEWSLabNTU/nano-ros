//! Decode an image's compact log lines against its ELF.
//!
//! An image built with `log.format = "compact"` prints each record as its
//! prefix and an encoded frame; the format strings stay in the ELF's
//! `.nros_log` section. The host decoder is `nros_log_wire::decode`, the same
//! one `nros run` and `nros monitor` use; this only finds the two sections it
//! needs in the ELF, with the tests' in-process ELF reader.

use std::path::Path;

use nros_log_wire::decode::{Rendered, Table, render_line};

/// The table for `elf`: its `.nros_log` section and its build-id prefix.
pub fn table(elf: &Path) -> Result<Table, String> {
    let section = crate::elf::section_data(elf, nros_log_wire::entry::SECTION)?
        .ok_or_else(|| format!("{} has no `.nros_log` section", elf.display()))?;
    let build_id = crate::elf::section_data(elf, ".note.gnu.build-id")?
        .and_then(|n| nros_log_wire::build_id_prefix(&n));
    Ok(Table { section, build_id })
}

/// Every byte of `elf` the board loads (each `SHF_ALLOC` section with file
/// contents), concatenated: where a text image keeps its format strings.
pub fn loaded_bytes(elf: &Path) -> Result<Vec<u8>, String> {
    const SHF_ALLOC: u64 = 0x2;
    const SHT_NOBITS: u32 = 8;
    let parsed = crate::elf::read(elf)?;
    let mut out = Vec::new();
    for s in parsed
        .sections
        .iter()
        .filter(|s| s.flags & SHF_ALLOC != 0 && s.kind != SHT_NOBITS)
    {
        if let Some(b) = crate::elf::section_data(elf, &s.name)? {
            out.extend(b);
        }
    }
    Ok(out)
}

/// `output` with every compact line replaced by its decoded text, and the
/// number of lines that were compact records. A record the table cannot
/// decode is replaced by its bracketed reason, so it fails an assertion on
/// the text instead of disappearing.
pub fn decode(output: &str, table: &Table) -> (String, usize) {
    let mut records = 0;
    let lines: Vec<String> = output
        .lines()
        .map(|line| match render_line(line, Some(table)) {
            Rendered::Text => line.to_string(),
            Rendered::Formatted(s) | Rendered::Raw(s) => {
                records += 1;
                s
            }
        })
        .collect();
    (lines.join("\n"), records)
}
