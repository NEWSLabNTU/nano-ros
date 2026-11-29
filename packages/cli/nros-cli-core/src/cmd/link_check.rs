//! After the link: does the image's ELF match its `link` statement?
//!
//! On a cross Linux board (one with `[board.linux]`), an image is static by
//! default and `link = "dynamic"` otherwise. Which one it IS can only be read
//! off the linked ELF: a node's `target_link_libraries(n ss_mpi)` names a
//! library a configure-time scan cannot classify, so the check runs after
//! either road links. A static image must have no program interpreter and need
//! no library; a dynamic one must name the board's loader.
// RFC-0144 D2.

use std::path::{Path, PathBuf};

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
    /// `DT_RUNPATH` and `DT_RPATH` entries, `:`-split, in order.
    pub runpath: Vec<String>,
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
            let tag = d.tag32(endian);
            if tag == Some(elf::DT_NEEDED) {
                let name = d.string(endian, strings).map_err(|e| e.to_string())?;
                out.needed.push(String::from_utf8_lossy(name).into_owned());
            } else if tag == Some(elf::DT_RUNPATH) || tag == Some(elf::DT_RPATH) {
                let list = d.string(endian, strings).map_err(|e| e.to_string())?;
                out.runpath.extend(
                    String::from_utf8_lossy(list)
                        .split(':')
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                );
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

// RFC-0144 D5 -- would the device's loader resolve every symbol?

/// One object the device's loader would load: its path in the sysroot (or the
/// image's own), the symbols it exports and the non-weak ones it needs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadedObject {
    pub path: PathBuf,
    pub exports: std::collections::BTreeSet<String>,
    pub needs: std::collections::BTreeSet<String>,
}

/// What the symbol check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolVerdict {
    /// Every needed library was found and every symbol resolves.
    Resolves { objects: usize, symbols: usize },
    /// The sysroot holds no device C library, so nothing was checked.
    NotVerified(String),
    /// A library or a symbol the device would not find.
    Refused(String),
}

/// The symbols `objects` need that none of them exports (musl resolves each
/// against every loaded object, by name: it has no symbol versioning).
#[must_use]
pub fn unresolved(objects: &[LoadedObject]) -> std::collections::BTreeSet<String> {
    let exported: std::collections::BTreeSet<&String> =
        objects.iter().flat_map(|o| o.exports.iter()).collect();
    objects
        .iter()
        .flat_map(|o| o.needs.iter())
        .filter(|s| !exported.contains(s))
        .cloned()
        .collect()
}

/// `path`, an absolute path on the DEVICE, as a file under `sysroot`:
/// every symlink followed inside the sysroot, an absolute target re-rooted
/// onto it (a sysroot copied off a device keeps the device's absolute
/// links), `..` never leaving it. `None` when it does not resolve.
#[must_use]
pub fn in_sysroot(sysroot: &Path, path: &str) -> Option<PathBuf> {
    use std::collections::VecDeque;
    let parts = |p: &str| -> Vec<String> {
        p.split('/')
            .filter(|c| !c.is_empty() && *c != ".")
            .map(str::to_string)
            .collect()
    };
    let mut todo: VecDeque<String> = parts(path).into();
    let mut cur = sysroot.to_path_buf();
    let mut hops = 0;
    while let Some(c) = todo.pop_front() {
        if c == ".." {
            if cur != sysroot {
                cur.pop();
            }
            continue;
        }
        let next = cur.join(&c);
        let meta = std::fs::symlink_metadata(&next).ok()?;
        if meta.file_type().is_symlink() {
            hops += 1;
            if hops > 40 {
                return None;
            }
            let target = std::fs::read_link(&next).ok()?;
            let target = target.to_string_lossy().into_owned();
            if target.starts_with('/') {
                cur = sysroot.to_path_buf();
            }
            for (i, t) in parts(&target).into_iter().enumerate() {
                todo.insert(i, t);
            }
        } else {
            cur = next;
        }
    }
    Some(cur)
}

/// musl's loader is its C library, and answers to these names itself.
fn names_the_loader(needed: &str) -> bool {
    is_libc(needed) || needed.starts_with("ld-musl-")
}

/// The dynamic symbols of the ELF at `path`: what it exports, and the
/// non-weak symbols it needs.
fn symbols_of(path: &Path) -> Result<LoadedObject, String> {
    use object::{Object, ObjectSymbol};
    let bytes = std::fs::read(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let file = object::File::parse(&*bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = LoadedObject {
        path: path.to_path_buf(),
        ..LoadedObject::default()
    };
    for s in file.dynamic_symbols() {
        let Ok(name) = s.name() else { continue };
        if name.is_empty() {
            continue;
        }
        if s.is_undefined() {
            if !s.is_weak() {
                out.needs.insert(name.to_string());
            }
        } else if s.is_global() || s.is_weak() {
            out.exports.insert(name.to_string());
        }
    }
    Ok(out)
}

/// Check that the device's loader, `loader` under `sysroot`, would load the
/// image at `image`: every `DT_NEEDED` to closure, found where that loader
/// searches (its default path, `etc/ld-musl-<arch>.path`, each object's own
/// `DT_RUNPATH`), all under the sysroot, and every non-weak undefined symbol
/// exported by one of them. Never the directories the build linked from.
pub fn check_symbols(image: &Path, sysroot: &Path, loader: &str) -> Result<SymbolVerdict, String> {
    let Some(libc) = in_sysroot(sysroot, loader).filter(|p| p.is_file()) else {
        return Ok(SymbolVerdict::NotVerified(format!(
            "the sysroot {} holds no device C library ({loader}), so the image's dynamic \
             symbols were not checked against the device's",
            sysroot.display()
        )));
    };
    // The loader's default path, then its path file's.
    let mut search: Vec<String> = ["/lib", "/usr/local/lib", "/usr/lib"]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let arch = Path::new(loader)
        .file_name()
        .and_then(|f| f.to_str())
        .and_then(|f| f.strip_prefix("ld-musl-"))
        .and_then(|f| f.strip_suffix(".so.1"));
    if let Some(arch) = arch
        && let Some(file) = in_sysroot(sysroot, &format!("/etc/ld-musl-{arch}.path"))
        && let Ok(text) = std::fs::read_to_string(&file)
    {
        search.extend(
            text.split([':', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        );
    }

    let mut loaded: Vec<LoadedObject> = Vec::new();
    let mut seen: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    let mut missing_libs: Vec<String> = Vec::new();
    let mut todo: std::collections::VecDeque<PathBuf> = [image.to_path_buf()].into();
    let mut libc_loaded = false;
    while let Some(path) = todo.pop_front() {
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(key) {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        let link = read(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        loaded.push(symbols_of(&path)?);
        for needed in &link.needed {
            if names_the_loader(needed) {
                if !libc_loaded {
                    libc_loaded = true;
                    todo.push_back(libc.clone());
                }
                continue;
            }
            let found = link
                .runpath
                .iter()
                .chain(search.iter())
                .filter_map(|dir| in_sysroot(sysroot, &format!("{dir}/{needed}")))
                .find(|p| p.is_file());
            match found {
                Some(p) => todo.push_back(p),
                None => missing_libs.push(format!(
                    "{needed} (needed by {}; looked in {} under {})",
                    path.file_name().and_then(|f| f.to_str()).unwrap_or("?"),
                    link.runpath
                        .iter()
                        .chain(search.iter())
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", "),
                    sysroot.display()
                )),
            }
        }
    }
    if !missing_libs.is_empty() {
        return Ok(SymbolVerdict::Refused(format!(
            "the device's loader would not find {} librar{}:\n    {}",
            missing_libs.len(),
            if missing_libs.len() == 1 { "y" } else { "ies" },
            missing_libs.join("\n    ")
        )));
    }
    let missing = unresolved(&loaded);
    if !missing.is_empty() {
        let shown: Vec<&str> = missing.iter().take(20).map(String::as_str).collect();
        return Ok(SymbolVerdict::Refused(format!(
            "{} symbol{} the image needs {} exported by nothing the device's loader would \
             load from {}: {}{}. The compiler's C library is newer than the device's, or a \
             library is missing from the sysroot.",
            missing.len(),
            if missing.len() == 1 { "" } else { "s" },
            if missing.len() == 1 { "is" } else { "are" },
            sysroot.display(),
            shown.join(", "),
            if missing.len() > shown.len() {
                ", ..."
            } else {
                ""
            }
        )));
    }
    Ok(SymbolVerdict::Resolves {
        objects: loaded.len(),
        symbols: loaded.iter().map(|o| o.needs.len()).sum(),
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
    let mode = p.link.unwrap_or_default();
    check_file(&p.qualified, mode, &linux.dynamic_loader, &elf)?;
    // RFC-0144 D5 -- a static image has no dynamic symbols.
    let (LinkMode::Dynamic, Some(sysroot)) = (mode, p.sysroot.as_ref()) else {
        return Ok(());
    };
    match check_symbols(&elf, &sysroot.path, &linux.dynamic_loader).map_err(|e| eyre::eyre!(e))? {
        SymbolVerdict::Resolves { objects, symbols } => {
            eprintln!(
                "nros build: `{}`: its {symbols} dynamic symbols resolve against the device \
                 sysroot ({objects} objects)",
                p.qualified
            );
            Ok(())
        }
        SymbolVerdict::NotVerified(why) => {
            eprintln!("nros build: `{}`: not verified: {why}", p.qualified);
            Ok(())
        }
        SymbolVerdict::Refused(why) => Err(eyre::eyre!(
            "`{}` would not load on the device: {why}\n  image: {}",
            p.qualified,
            elf.display()
        )),
    }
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
            runpath: Vec::new(),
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
            runpath: Vec::new(),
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
            runpath: Vec::new(),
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

    // RFC-0144 D5.
    fn object(exports: &[&str], needs: &[&str]) -> LoadedObject {
        LoadedObject {
            path: PathBuf::from("/x"),
            exports: exports.iter().map(|s| (*s).to_string()).collect(),
            needs: needs.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    #[test]
    fn a_symbol_any_loaded_object_exports_resolves_and_one_none_does_is_reported() {
        let image = object(&["main"], &["printf", "statx", "ss_mpi_init"]);
        let libc = object(&["printf", "malloc"], &[]);
        let vendor = object(&["ss_mpi_init"], &["malloc"]);
        let missing = unresolved(&[image, libc, vendor]);
        assert_eq!(missing.into_iter().collect::<Vec<_>>(), ["statx"]);
    }

    #[test]
    fn a_device_path_resolves_inside_the_sysroot_through_its_links() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        std::fs::create_dir_all(r.join("usr/lib")).unwrap();
        std::fs::write(r.join("usr/lib/libv.so.1.2"), b"x").unwrap();
        // A merged-usr sysroot: /lib is an absolute link to /usr/lib, which
        // must land in the sysroot, never on this machine's /usr/lib.
        std::os::unix::fs::symlink("/usr/lib", r.join("lib")).unwrap();
        std::os::unix::fs::symlink("libv.so.1.2", r.join("usr/lib/libv.so")).unwrap();
        assert_eq!(
            in_sysroot(r, "/lib/libv.so"),
            Some(r.join("usr/lib/libv.so.1.2"))
        );
        // `..` never climbs out of the sysroot.
        assert_eq!(
            in_sysroot(r, "/../../usr/lib/libv.so.1.2"),
            Some(r.join("usr/lib/libv.so.1.2"))
        );
        assert_eq!(in_sysroot(r, "/lib/nope.so"), None);
    }

    #[test]
    fn a_sysroot_with_no_device_libc_is_not_verified_never_passed() {
        let root = tempfile::tempdir().unwrap();
        let exe = std::env::current_exe().unwrap();
        let v = check_symbols(&exe, root.path(), "/lib/ld-musl-aarch64.so.1").unwrap();
        assert!(matches!(v, SymbolVerdict::NotVerified(_)), "{v:?}");
    }

    #[test]
    fn a_non_elf_is_an_error_not_a_verdict() {
        assert!(read(b"#!/bin/sh\n").is_err());
    }
}
