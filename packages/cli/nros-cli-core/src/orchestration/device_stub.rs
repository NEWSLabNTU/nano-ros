//! Issue 3030 -- a HOST stand-in for a device-only vendor library, so the
//! source-metadata probe can link and run a node that calls one.
//!
//! The probe builds a C/C++ node for the HOST to read its census, and a
//! vendor library named with `nano_ros_device_link_libraries` exists only in
//! the device's sysroot. The linker resolves every symbol an object
//! references, callbacks included, so "link nothing" cannot work for a node
//! that really calls the vendor API. Instead the probe links a stub generated
//! from the sysroot library's dynamic symbol table:
//!
//! - each exported function is a TRAP: it prints `vendor function <name>
//!   called during the metadata probe` and exits [`TRAP_EXIT`], so a node that
//!   needs the vendor at construction is DETECTED (and recorded un-probeable,
//!   by function) rather than guessed;
//! - each exported data object is a zeroed object of its `st_size`;
//! - a symbol's version (`.gnu.version_d`) is kept, default (`@@`) or hidden
//!   (`@`), and a weak symbol stays weak;
//! - an IFUNC or TLS symbol is NOT stubbed: it is listed, and the node that
//!   links the library is recorded un-probeable naming it.
//!
//! The stub is a host shared library; it is never part of a device image.

use std::{collections::BTreeSet, path::Path};

/// The exit status a trap ends the probe with. Distinct from every status the
/// probe main returns (0, 1 and 2), so the runner can tell "the node called
/// the vendor" from "the probe failed".
pub const TRAP_EXIT: i32 = 86;

/// The line a trap prints, up to the function's name. The runner parses the
/// name back out of the probe's stderr with [`trapped_function`].
pub const TRAP_PREFIX: &str = "vendor function ";
/// The rest of the trap's line, after the name.
pub const TRAP_SUFFIX: &str = " called during the metadata probe";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Function,
    /// A data object of this many bytes.
    Data(u64),
}

/// One exported dynamic symbol the stub defines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StubSymbol {
    pub name: String,
    pub kind: Kind,
    pub weak: bool,
    /// The symbol's version node, if it has one.
    pub version: Option<String>,
    /// `@` (hidden, not the default) rather than `@@`.
    pub hidden: bool,
}

/// What a device library exports, as the stub needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StubPlan {
    pub symbols: Vec<StubSymbol>,
    /// IFUNC and TLS symbols, which no host stub stands in for: each as
    /// `<name> (IFUNC)` / `<name> (TLS)`.
    pub unstubbable: Vec<String>,
}

impl StubPlan {
    /// The version nodes the stub's version script must define.
    pub fn versions(&self) -> BTreeSet<&str> {
        self.symbols
            .iter()
            .filter_map(|s| s.version.as_deref())
            .collect()
    }
}

/// Symbols a shared library's C runtime defines itself (`crti.o`); a stub
/// that defined them too would not link.
fn runtime_owned(name: &str) -> bool {
    matches!(name, "_init" | "_fini")
}

/// Read the exported dynamic symbols of the ELF shared library `bytes`.
pub fn plan(bytes: &[u8]) -> Result<StubPlan, String> {
    match object::FileKind::parse(bytes).map_err(|e| e.to_string())? {
        object::FileKind::Elf64 => plan_elf::<object::elf::FileHeader64<object::Endianness>>(bytes),
        object::FileKind::Elf32 => plan_elf::<object::elf::FileHeader32<object::Endianness>>(bytes),
        other => Err(format!("not an ELF shared library ({other:?})")),
    }
}

fn plan_elf<Elf: object::read::elf::FileHeader<Endian = object::Endianness>>(
    bytes: &[u8],
) -> Result<StubPlan, String> {
    use object::{elf, read::elf::Sym};
    let header = Elf::parse(bytes).map_err(|e| e.to_string())?;
    let endian = header.endian().map_err(|e| e.to_string())?;
    let sections = header.sections(endian, bytes).map_err(|e| e.to_string())?;
    let Some(dynsym) = sections
        .symbols(endian, bytes, elf::SHT_DYNSYM)
        .ok()
        .filter(|t| !t.is_empty())
    else {
        return Err("has no dynamic symbol table".into());
    };
    let versions = sections
        .versions(endian, bytes)
        .map_err(|e| e.to_string())?;
    let mut out = StubPlan::default();
    for (index, sym) in dynsym.iter().enumerate() {
        if sym.is_undefined(endian) || sym.st_shndx(endian) == elf::SHN_ABS {
            continue;
        }
        let bind = sym.st_bind();
        if bind != elf::STB_GLOBAL && bind != elf::STB_WEAK {
            continue;
        }
        let name = match dynsym.symbol_name(endian, sym) {
            Ok(n) if !n.is_empty() => String::from_utf8_lossy(n).into_owned(),
            _ => continue,
        };
        if runtime_owned(&name) {
            continue;
        }
        let kind = match sym.st_type() {
            elf::STT_FUNC => Kind::Function,
            elf::STT_OBJECT | elf::STT_COMMON => Kind::Data(sym.st_size(endian).into()),
            elf::STT_GNU_IFUNC => {
                out.unstubbable.push(format!("{name} (IFUNC)"));
                continue;
            }
            elf::STT_TLS => {
                out.unstubbable.push(format!("{name} (TLS)"));
                continue;
            }
            _ => continue,
        };
        let (version, hidden) = match &versions {
            Some(v) => {
                let vi = v.version_index(endian, index);
                let name = v
                    .version(vi)
                    .map_err(|e| e.to_string())?
                    .map(|v| String::from_utf8_lossy(v.name()).into_owned());
                (name, vi.is_hidden())
            }
            None => (None, false),
        };
        out.symbols.push(StubSymbol {
            name,
            kind,
            weak: bind == elf::STB_WEAK,
            version,
            hidden,
        });
    }
    out.symbols
        .sort_by(|a, b| a.name.cmp(&b.name).then(a.version.cmp(&b.version)));
    out.unstubbable.sort();
    Ok(out)
}

fn c_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The stub's C source. `library` names the device library in a comment only.
pub fn render_c(plan: &StubPlan, library: &str) -> String {
    let mut s = format!(
        "/* Generated by nros: a host stand-in for the device library `{}`, linked\n\
         \x20* only by the source-metadata probe. Do not edit. */\n\
         #include <stdio.h>\n#include <unistd.h>\n\n\
         static void nros_device_stub_trap(const char *name) {{\n\
         \x20   fprintf(stderr, \"{}%s{}\\n\", name);\n\
         \x20   fflush(stderr);\n\
         \x20   _exit({});\n}}\n\n",
        c_string(library),
        c_string(TRAP_PREFIX),
        c_string(TRAP_SUFFIX),
        TRAP_EXIT
    );
    for (i, sym) in plan.symbols.iter().enumerate() {
        let local = format!("nros_device_stub_{i}");
        let weak = if sym.weak {
            "__attribute__((weak)) "
        } else {
            ""
        };
        // Unversioned: the C object carries the exported name itself (an asm
        // label, so any name a C identifier cannot spell still links).
        // Versioned: a local name, bound to `name@@V` / `name@V` by `.symver`.
        let label = match &sym.version {
            None => format!(" __asm__(\"{}\")", c_string(&sym.name)),
            Some(_) => String::new(),
        };
        match sym.kind {
            Kind::Function => s.push_str(&format!(
                "{weak}__attribute__((visibility(\"default\"))) void {local}(void){label};\n\
                 void {local}(void) {{ nros_device_stub_trap(\"{}\"); }}\n",
                c_string(&sym.name)
            )),
            Kind::Data(size) => s.push_str(&format!(
                "{weak}__attribute__((visibility(\"default\"), aligned(16))) \
                 unsigned char {local}[{}]{label};\n",
                size.max(1)
            )),
        }
        if let Some(v) = &sym.version {
            s.push_str(&format!(
                "__asm__(\".symver {local}, {}{}{}\");\n",
                c_string(&sym.name),
                if sym.hidden { "@" } else { "@@" },
                c_string(v)
            ));
        }
    }
    s
}

/// The stub's version script: one node per version its symbols carry.
pub fn render_version_script(plan: &StubPlan) -> String {
    let mut s = String::new();
    for v in plan.versions() {
        s.push_str(&format!("{v} {{ }};\n"));
    }
    if s.is_empty() {
        // An empty script is a syntax error; this one exports everything.
        s.push_str("{ global: *; };\n");
    }
    s
}

/// The function a trapped probe named, from its stderr.
pub fn trapped_function(stderr: &str) -> Option<&str> {
    stderr.lines().find_map(|l| {
        l.trim()
            .strip_prefix(TRAP_PREFIX)?
            .strip_suffix(TRAP_SUFFIX)
    })
}

/// Write the stub for the device library at `lib` into `out_dir`: `stub.c`,
/// `stub.map` (the version script) and `unstubbable.txt` (one symbol a line,
/// empty when every export is stubbed). Each file is rewritten only when it
/// changed, so a reconfigure does not relink the probe.
pub fn write(lib: &Path, out_dir: &Path) -> Result<StubPlan, String> {
    let bytes = std::fs::read(lib).map_err(|e| format!("reading {}: {e}", lib.display()))?;
    let plan = plan(&bytes).map_err(|e| format!("{}: {e}", lib.display()))?;
    let name = lib
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::fs::create_dir_all(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let mut unstub = plan.unstubbable.join("\n");
    if !unstub.is_empty() {
        unstub.push('\n');
    }
    for (file, text) in [
        ("stub.c", render_c(&plan, &name)),
        ("stub.map", render_version_script(&plan)),
        ("unstubbable.txt", unstub),
    ] {
        crate::atomic_file::atomic_write(&out_dir.join(file), &text)
            .map_err(|e| format!("{}: {e}", out_dir.join(file).display()))?;
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sym(name: &str, kind: Kind, weak: bool, version: Option<&str>, hidden: bool) -> StubSymbol {
        StubSymbol {
            name: name.into(),
            kind,
            weak,
            version: version.map(Into::into),
            hidden,
        }
    }

    /// The test library (`tests/fixtures/device_stub/`): an aarch64 musl
    /// shared library with every symbol shape the stub must handle. Its source
    /// and the command that built it sit beside it.
    fn fixture() -> Vec<u8> {
        let p =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/device_stub/libvendor.so");
        std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
    }

    #[test]
    fn the_plan_reads_every_symbol_shape_of_a_device_library() {
        let plan = plan(&fixture()).unwrap();
        let find = |n: &str| plan.symbols.iter().find(|s| s.name == n && !s.hidden);
        assert_eq!(
            find("vendor_open"),
            Some(&sym(
                "vendor_open",
                Kind::Function,
                false,
                Some("VENDOR_2"),
                false
            ))
        );
        // The older, hidden version of the same name is kept too.
        assert!(plan.symbols.iter().any(|s| s.name == "vendor_open"
            && s.version.as_deref() == Some("VENDOR_1")
            && s.hidden));
        assert_eq!(
            find("vendor_hook"),
            Some(&sym(
                "vendor_hook",
                Kind::Function,
                true,
                Some("VENDOR_2"),
                false
            ))
        );
        assert_eq!(
            find("vendor_table"),
            Some(&sym(
                "vendor_table",
                Kind::Data(64),
                false,
                Some("VENDOR_2"),
                false
            ))
        );
        assert_eq!(
            plan.unstubbable,
            vec![
                "vendor_fast (IFUNC)".to_string(),
                "vendor_tls (TLS)".to_string()
            ]
        );
        assert!(find("_init").is_none() && find("_fini").is_none());
        assert_eq!(
            plan.versions().into_iter().collect::<Vec<_>>(),
            vec!["VENDOR_1", "VENDOR_2"]
        );
    }

    #[test]
    fn the_stub_traps_functions_zeroes_data_and_keeps_versions() {
        let plan = StubPlan {
            symbols: vec![
                sym("plain", Kind::Function, false, None, false),
                sym("weakfn", Kind::Function, true, Some("V2"), false),
                sym("old", Kind::Function, false, Some("V1"), true),
                sym("table", Kind::Data(0), false, None, false),
            ],
            unstubbable: Vec::new(),
        };
        let c = render_c(&plan, "libvendor.so");
        assert!(
            c.contains("void nros_device_stub_0(void) __asm__(\"plain\");"),
            "{c}"
        );
        assert!(c.contains("nros_device_stub_trap(\"plain\")"), "{c}");
        assert!(c.contains(&format!("_exit({TRAP_EXIT})")), "{c}");
        assert!(c.contains("__attribute__((weak)) __attribute__((visibility(\"default\"))) void nros_device_stub_1(void);"), "{c}");
        assert!(c.contains(".symver nros_device_stub_1, weakfn@@V2"), "{c}");
        assert!(c.contains(".symver nros_device_stub_2, old@V1"), "{c}");
        // A zero-sized object still gets storage.
        assert!(
            c.contains("unsigned char nros_device_stub_3[1] __asm__(\"table\");"),
            "{c}"
        );
        assert_eq!(render_version_script(&plan), "V1 { };\nV2 { };\n");
        assert_eq!(
            render_version_script(&StubPlan::default()),
            "{ global: *; };\n"
        );
    }

    #[test]
    fn a_trap_names_its_function_and_nothing_else_does() {
        let err = format!("x\n{TRAP_PREFIX}vendor_open{TRAP_SUFFIX}\n");
        assert_eq!(trapped_function(&err), Some("vendor_open"));
        assert_eq!(trapped_function("vendor function failed\n"), None);
    }
}
