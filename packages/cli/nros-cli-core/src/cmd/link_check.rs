//! After the link: does the image's ELF match its `link` statement?
//!
//! On a cross Linux board (one with `[board.linux]`), an image is static by
//! default and `link = "dynamic"` otherwise. Which one it IS can only be read
//! off the linked ELF: a node's `target_link_libraries(n ss_mpi)` names a
//! library a configure-time scan cannot classify, so the check runs after
//! either road links. A static image must have no program interpreter and need
//! no library; a dynamic one must name the board's loader.
// RFC-0144 D2.

use std::path::Path;

use nros_orchestration_ir::link_mode::LinkMode;
use object::{
    FileKind, elf,
    read::elf::{Dyn, FileHeader, ProgramHeader, SectionHeader},
};

/// What the dynamic loader reads from an ELF.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ElfLink {
    /// `PT_INTERP`: the program interpreter, when there is one.
    pub interp: Option<String>,
    /// Every `DT_NEEDED`, in order.
    pub needed: Vec<String>,
    /// `ET_DYN`: a position-independent executable (or a shared object).
    pub pie: bool,
}

/// Read [`ElfLink`] from an ELF's bytes.
pub fn read(bytes: &[u8]) -> Result<ElfLink, String> {
    match FileKind::parse(bytes).map_err(|e| e.to_string())? {
        FileKind::Elf64 => read_as::<elf::FileHeader64<object::Endianness>>(bytes),
        FileKind::Elf32 => read_as::<elf::FileHeader32<object::Endianness>>(bytes),
        other => Err(format!("not an ELF ({other:?})")),
    }
}

fn read_as<H: FileHeader<Endian = object::Endianness>>(bytes: &[u8]) -> Result<ElfLink, String> {
    let header = H::parse(bytes).map_err(|e| e.to_string())?;
    let endian = header.endian().map_err(|e| e.to_string())?;
    let mut out = ElfLink {
        pie: header.e_type(endian) == elf::ET_DYN,
        ..ElfLink::default()
    };
    for ph in header
        .program_headers(endian, bytes)
        .map_err(|e| e.to_string())?
    {
        if ph.p_type(endian) == elf::PT_INTERP {
            let raw = ph
                .data(endian, bytes)
                .map_err(|()| "the program interpreter is outside the file".to_string())?;
            let name = raw.split(|b| *b == 0).next().unwrap_or_default();
            out.interp = Some(String::from_utf8_lossy(name).into_owned());
        }
    }
    let sections = header.sections(endian, bytes).map_err(|e| e.to_string())?;
    for section in sections.iter() {
        let Some((dyns, link)) = section.dynamic(endian, bytes).map_err(|e| e.to_string())? else {
            continue;
        };
        let strings = sections
            .strings(endian, bytes, link)
            .map_err(|e| e.to_string())?;
        for d in dyns {
            if d.tag32(endian) == Some(elf::DT_NEEDED) {
                let name = d.string(endian, strings).map_err(|e| e.to_string())?;
                out.needed.push(String::from_utf8_lossy(name).into_owned());
            }
        }
    }
    Ok(out)
}

/// The verdict on `qualified`'s ELF: `Ok(None)` when it matches, `Ok(Some)`
/// for a note, `Err` for a refusal. `loader` is the board's
/// `[board.linux] dynamic_loader`.
pub fn verdict(
    qualified: &str,
    mode: LinkMode,
    loader: &str,
    got: &ElfLink,
) -> Result<Option<String>, String> {
    let needs = || {
        if got.needed.is_empty() {
            "no library".to_string()
        } else {
            got.needed.join(", ")
        }
    };
    match mode {
        LinkMode::Static => {
            if got.interp.is_none() && got.needed.is_empty() {
                return Ok(None);
            }
            Err(format!(
                "`{qualified}` is linked static (the default), and its ELF is dynamic: \
                 program interpreter {}, needs {}. It links a shared library. State \
                 `link = \"dynamic\"` under its `[image.<id>]` to link it against the \
                 device's libraries.",
                got.interp.as_deref().unwrap_or("none"),
                needs()
            ))
        }
        LinkMode::Dynamic => match got.interp.as_deref() {
            None => Err(format!(
                "`{qualified}` states `link = \"dynamic\"`, and its ELF has no program \
                 interpreter: the link produced a static image."
            )),
            Some(i) if i != loader => Err(format!(
                "`{qualified}` names the program interpreter {i}, and its board's loader is \
                 {loader}: the device would not run it."
            )),
            // A non-PIE executable copies the C library's data objects into
            // itself from the library it was linked against, and zig's is a
            // stub whose data objects share addresses: `__environ` and
            // `__stack_chk_guard` became one slot (measured, musl 1.2.3).
            Some(_) if !got.pie => Err(format!(
                "`{qualified}` links dynamically and is not position-independent, so it \
                 copies the C library's data objects into itself from the library it was \
                 linked against, which may not be the device's. Link it with `-pie` \
                 (and compile it `-fPIE`), as the board's toolchain does."
            )),
            Some(_) if got.needed.iter().all(|n| is_libc(n)) => Ok(Some(format!(
                "`{qualified}` links dynamically and needs only the C library ({}); a static \
                 image (the default) would need nothing on the device.",
                needs()
            ))),
            Some(_) => Ok(None),
        },
    }
}

/// musl's C library: `libc.so` (its soname), or a distribution's
/// `libc.musl-<arch>.so.1`.
fn is_libc(soname: &str) -> bool {
    soname == "libc.so" || (soname.starts_with("libc.musl-") && soname.ends_with(".so.1"))
}

/// A located device sysroot, and the ladder rung that answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sysroot {
    pub path: std::path::PathBuf,
    /// `env` or `project` (or `arg`), for a plan's provenance.
    pub rung: &'static str,
}

/// The located sysroot of an image linked `link` on board `d`
/// (RFC-0144 D3): `None` for a static image, which never asks. A dynamic image
/// with none located is refused, naming the ways to state it. `project` is the
/// directory whose `system.toml` may state it in `[sources]`.
pub fn dynamic_sysroot(
    d: &crate::orchestration::board_descriptor::BoardDescriptor,
    link: Option<LinkMode>,
    nros_root: &Path,
    project: &Path,
) -> Result<Option<Sysroot>, String> {
    let (Some(linux), Some(_)) = (&d.linux, d.dynamic_loader_for(link)?) else {
        return Ok(None);
    };
    let index_path = nros_root.join("nros-sdk-index.toml");
    let index = crate::orchestration::sdk_index::SdkIndex::load(&index_path)
        .map_err(|e| format!("{}: {e}", index_path.display()))?;
    crate::cmd::locate::locate_answer(&index, nros_root, &linux.sysroot, Some(project))
        .map(|a| {
            Some(Sysroot {
                path: nros_build_paths::canonical(&a.path),
                rung: a.rung.label(),
            })
        })
        .map_err(|e| {
            format!(
                "this image links dynamically, against the device's libraries, so it needs \
                 the device's sysroot.\n{e}"
            )
        })
}

/// After `p` links: check its ELF against its statement, on a board with
/// `[board.linux]`. A board without one, or a build with no artifact to read,
/// is not checked.
pub fn after_build(p: &crate::cmd::build::ResolvedBuild) -> eyre::Result<()> {
    let Some(linux) = p.descriptor.as_ref().and_then(|d| d.linux.as_ref()) else {
        return Ok(());
    };
    let Some(elf) = p
        .output
        .as_ref()
        .and_then(crate::cmd::build_next::BuildOutput::artifact)
        .filter(|a| a.is_file())
    else {
        return Ok(());
    };
    check_file(
        &p.qualified,
        p.link.unwrap_or_default(),
        &linux.dynamic_loader,
        &elf,
    )
}

fn check_file(qualified: &str, mode: LinkMode, loader: &str, elf: &Path) -> eyre::Result<()> {
    let bytes = std::fs::read(elf).map_err(|e| eyre::eyre!("reading {}: {e}", elf.display()))?;
    let got = read(&bytes).map_err(|e| eyre::eyre!("reading {}: {e}", elf.display()))?;
    match verdict(qualified, mode, loader, &got) {
        Ok(None) => Ok(()),
        Ok(Some(note)) => {
            eprintln!("nros build: {note}");
            Ok(())
        }
        Err(refusal) => Err(eyre::eyre!("{refusal}\n  image: {}", elf.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOADER: &str = "/lib/ld-musl-aarch64.so.1";

    fn dynamic(needed: &[&str]) -> ElfLink {
        ElfLink {
            interp: Some(LOADER.into()),
            needed: needed.iter().map(|s| (*s).to_string()).collect(),
            pie: true,
        }
    }

    #[test]
    fn a_static_image_with_no_interpreter_passes() {
        assert_eq!(
            verdict("a:b", LinkMode::Static, LOADER, &ElfLink::default()),
            Ok(None)
        );
    }

    #[test]
    fn a_static_image_linking_a_shared_library_is_refused_naming_dynamic() {
        let e = verdict(
            "a:b",
            LinkMode::Static,
            LOADER,
            &dynamic(&["libc.so", "libss_mpi.so"]),
        )
        .unwrap_err();
        assert!(
            e.contains("link = \"dynamic\"") && e.contains("libss_mpi.so"),
            "{e}"
        );
    }

    #[test]
    fn a_needed_library_alone_also_makes_a_static_image_dynamic() {
        let got = ElfLink {
            interp: None,
            needed: vec!["libfoo.so".into()],
            pie: false,
        };
        assert!(verdict("a:b", LinkMode::Static, LOADER, &got).is_err());
    }

    #[test]
    fn a_dynamic_image_with_a_vendor_library_passes() {
        assert_eq!(
            verdict(
                "a:b",
                LinkMode::Dynamic,
                LOADER,
                &dynamic(&["libss_mpi.so", "libc.so"])
            ),
            Ok(None)
        );
    }

    #[test]
    fn a_dynamic_image_needing_only_libc_gets_a_note() {
        let note = verdict("a:b", LinkMode::Dynamic, LOADER, &dynamic(&["libc.so"]))
            .unwrap()
            .unwrap();
        assert!(note.contains("only the C library"), "{note}");
    }

    #[test]
    fn a_dynamic_image_that_is_not_position_independent_is_refused() {
        let got = ElfLink {
            pie: false,
            ..dynamic(&["libc.so"])
        };
        let e = verdict("a:b", LinkMode::Dynamic, LOADER, &got).unwrap_err();
        assert!(
            e.contains("-pie") && e.contains("position-independent"),
            "{e}"
        );
    }

    #[test]
    fn a_dynamic_statement_with_a_static_elf_is_refused() {
        let e = verdict("a:b", LinkMode::Dynamic, LOADER, &ElfLink::default()).unwrap_err();
        assert!(e.contains("no program"), "{e}");
    }

    #[test]
    fn another_loader_is_refused_naming_both() {
        let got = ElfLink {
            interp: Some("/lib/ld-linux-aarch64.so.1".into()),
            needed: vec!["libc.so.6".into()],
            pie: true,
        };
        let e = verdict("a:b", LinkMode::Dynamic, LOADER, &got).unwrap_err();
        assert!(e.contains("ld-linux-aarch64") && e.contains(LOADER), "{e}");
    }

    #[test]
    fn the_reader_finds_this_test_binarys_interpreter_and_libc() {
        // The test runs as a dynamically linked host program: its own ELF has
        // both facts, so the reader is checked against a real file.
        let exe = std::env::current_exe().unwrap();
        let got = read(&std::fs::read(exe).unwrap()).unwrap();
        assert!(got.interp.is_some(), "{got:?}");
        assert!(got.needed.iter().any(|n| n.starts_with("libc.")), "{got:?}");
    }

    #[test]
    fn a_non_elf_is_an_error_not_a_verdict() {
        assert!(read(b"#!/bin/sh\n").is_err());
    }
}
