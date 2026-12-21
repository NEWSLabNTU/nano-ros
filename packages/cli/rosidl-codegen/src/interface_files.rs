//! Where a package keeps its interface definitions — ONE rule for every road
//! (#6218).
//!
//! rosidl accepts any relative path in `rosidl_generate_interfaces(...)`, and
//! the generated type takes its KIND from the file's IMMEDIATE parent folder:
//! `system/msg/MrmState.msg` is `<pkg>/msg/MrmState`, the `system/` group
//! folder dropped. Every reader here used to look only at `<pkg>/msg`,
//! `<pkg>/srv` and `<pkg>/action`, so a package that groups its files (the
//! Autoware AD API packages do) generated NOTHING — an empty module and a C++
//! consumer failing on a header that was never written. An INSTALLED share dir
//! is already flat, so only source packages were affected; the rule below
//! finds both shapes.
//!
//! The rule: a file `X.<kind>` (or a hand-written `X.idl`) whose immediate
//! parent directory is named `<kind>` — `msg`, `srv` or `action` — at any depth
//! under the package dir. The walk never enters a hidden directory, build
//! output (`build`, `install`, `log`, `target`, or any directory holding a
//! `CMakeCache.txt`), a directory carrying a `COLCON_IGNORE`/`AMENT_IGNORE`
//! marker, or a subdirectory that is a package
//! of its own (has a `package.xml`). One name found twice for one kind is an
//! ERROR naming both files: rosidl would generate one type from two
//! definitions, and picking one silently is how the other goes missing.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

/// What an interface file declares — named by the folder it sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InterfaceKind {
    Msg,
    Srv,
    Action,
}

impl InterfaceKind {
    /// Every kind, in the order generators have always walked them.
    pub const ALL: [InterfaceKind; 3] = [
        InterfaceKind::Msg,
        InterfaceKind::Srv,
        InterfaceKind::Action,
    ];

    /// The folder name that declares this kind — also its native extension.
    pub fn dir_name(self) -> &'static str {
        match self {
            InterfaceKind::Msg => "msg",
            InterfaceKind::Srv => "srv",
            InterfaceKind::Action => "action",
        }
    }

    /// The kind a folder named `name` declares, if any.
    pub fn from_dir_name(name: &OsStr) -> Option<Self> {
        Self::ALL.into_iter().find(|k| name == k.dir_name())
    }
}

/// How an interface file is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InterfaceFormat {
    /// `.msg` / `.srv` / `.action` — the extension equals the kind.
    Native,
    /// A hand-written `.idl` (one `rosidl_adapter` generated from a native
    /// file is not a definition of its own and is never returned).
    Idl,
}

/// One interface definition found in a package.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct InterfaceFile {
    pub kind: InterfaceKind,
    pub format: InterfaceFormat,
    /// The type name — the file stem (`MrmState`).
    pub name: String,
    /// Where the file really is.
    pub path: PathBuf,
}

/// Directory names a walk never enters (anything starting with `.` is skipped
/// too): build output a colcon/cargo workspace writes beside its sources.
const SKIPPED_DIRS: [&str; 4] = ["build", "install", "log", "target"];

/// Markers that put a directory outside the package's sources: colcon/ament's
/// ignore markers, and a CMake build tree (whatever it is named).
const IGNORE_MARKERS: [&str; 3] = ["COLCON_IGNORE", "AMENT_IGNORE", "CMakeCache.txt"];

/// True for an `.idl` `rosidl_adapter` generated from a native file.
fn is_adapter_generated_idl(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|c| {
        c.trim_start()
            .starts_with("// generated from rosidl_adapter")
    })
}

/// Every interface-kind directory under `pkg_dir` that holds at least one
/// interface file (native or `.idl`), sorted. The SET of directories the
/// definitions live in — for a reader that fingerprints or watches whole
/// folders rather than single definitions.
pub fn interface_dirs(pkg_dir: &Path) -> io::Result<Vec<(InterfaceKind, PathBuf)>> {
    // RFC-0152 D1: a package that declares its list is read from the
    // declaration; the folders are the ones its declared files sit in.
    if let Some((_, files)) = declared_files(pkg_dir)? {
        let mut dirs: Vec<(InterfaceKind, PathBuf)> = files
            .into_iter()
            .filter_map(|f| f.path.parent().map(|d| (f.kind, d.to_path_buf())))
            .collect();
        dirs.sort_by(|a, b| a.1.cmp(&b.1));
        dirs.dedup();
        return Ok(dirs);
    }
    walk_interface_dirs(pkg_dir)
}

/// The any-depth walk: the fallback for a package with no declaration.
fn walk_interface_dirs(pkg_dir: &Path) -> io::Result<Vec<(InterfaceKind, PathBuf)>> {
    let mut out = Vec::new();
    let mut visited = BTreeSet::new();
    if pkg_dir.join("package.xml").is_file() {
        walk(pkg_dir, true, &mut visited, &mut out)?;
    } else {
        // Not a package (no `package.xml`): only the flat layout, never a
        // walk. Index loaders hand this every CHILD of a search root, and a
        // walk below a non-package child (a checkout's `third-party/`,
        // `build/`) visited 25,000 directories for `nros interface list`
        // (#6218). An installed share dir and a source package both carry
        // `package.xml`, so both still get the group-folder walk.
        if !pkg_dir.is_dir() {
            return Ok(out);
        }
        for kind in ["msg", "srv", "action"] {
            let sub = pkg_dir.join(kind);
            if sub.is_dir() {
                walk(&sub, false, &mut visited, &mut out)?;
            }
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(out)
}

fn walk(
    dir: &Path,
    is_root: bool,
    visited: &mut BTreeSet<PathBuf>,
    out: &mut Vec<(InterfaceKind, PathBuf)>,
) -> io::Result<()> {
    // Canonical, so a symlinked directory (colcon --symlink-install) is
    // followed once and a symlink cycle ends.
    let Ok(canon) = dir.canonicalize() else {
        return Ok(());
    };
    if !visited.insert(canon) {
        return Ok(());
    }
    if !is_root
        && (dir.join("package.xml").is_file()
            || IGNORE_MARKERS.iter().any(|m| dir.join(m).exists()))
    {
        return Ok(());
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        // The root must be readable when it exists; a subfolder that vanished
        // or is unreadable holds nothing we could generate from.
        Err(e) if is_root && e.kind() != io::ErrorKind::NotFound => return Err(e),
        Err(_) => return Ok(()),
    };
    let kind = if is_root {
        None
    } else {
        dir.file_name().and_then(InterfaceKind::from_dir_name)
    };
    let mut holds_interface = false;
    let mut subdirs = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        // `metadata` follows symlinks: a linked file or folder counts as one.
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || SKIPPED_DIRS.contains(&name.as_ref()) {
                continue;
            }
            subdirs.push(path);
        } else if let Some(kind) = kind
            && meta.is_file()
            && format_of(&path, kind).is_some()
        {
            holds_interface = true;
        }
    }
    if let Some(kind) = kind
        && holds_interface
    {
        out.push((kind, dir.to_path_buf()));
    }
    subdirs.sort();
    for sub in subdirs {
        walk(&sub, false, visited, out)?;
    }
    Ok(())
}

/// The format of `path` as a `kind` definition, or `None` if it is not one.
fn format_of(path: &Path, kind: InterfaceKind) -> Option<InterfaceFormat> {
    let ext = path.extension()?;
    if ext == kind.dir_name() {
        Some(InterfaceFormat::Native)
    } else if ext == "idl" {
        Some(InterfaceFormat::Idl)
    } else {
        None
    }
}

/// The package's DECLARED interface files (RFC-0152 D1), classified the same
/// way the walk classifies them, or `None` when it declares none.
fn declared_files(
    pkg_dir: &Path,
) -> io::Result<Option<(crate::declared_interfaces::Declaration, Vec<InterfaceFile>)>> {
    let Some((declaration, paths)) = crate::declared_interfaces::declared_interface_list(pkg_dir)?
    else {
        return Ok(None);
    };
    let mut found: BTreeMap<(InterfaceKind, InterfaceFormat, String), PathBuf> = BTreeMap::new();
    for path in paths {
        let Some(kind) = path
            .parent()
            .and_then(Path::file_name)
            .and_then(InterfaceKind::from_dir_name)
        else {
            continue;
        };
        let Some(format) = format_of(&path, kind) else {
            continue;
        };
        if format == InterfaceFormat::Idl && is_adapter_generated_idl(&path) {
            continue;
        }
        let Some(name) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
            continue;
        };
        let key = (kind, format, name);
        if let Some(first) = found.get(&key) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "interface `{}/{}` is declared twice by {}: {} and {}",
                    kind.dir_name(),
                    key.2,
                    pkg_dir.display(),
                    first.display(),
                    path.display()
                ),
            ));
        }
        found.insert(key, path);
    }
    let files = found
        .into_iter()
        .map(|((kind, format, name), path)| InterfaceFile {
            kind,
            format,
            name,
            path,
        })
        .collect();
    Ok(Some((declaration, refuse_native_and_idl(pkg_dir, files)?)))
}

/// Every interface definition in the package at `pkg_dir`, sorted by
/// (kind, format, name). Errors when one name is defined twice for one kind
/// and format, naming both files.
pub fn interface_files(pkg_dir: &Path) -> io::Result<Vec<InterfaceFile>> {
    Ok(listed_files(pkg_dir)?.1)
}

/// [`interface_files`], with where the list came from.
fn listed_files(pkg_dir: &Path) -> io::Result<(ListSource, Vec<InterfaceFile>)> {
    if let Some((declaration, files)) = declared_files(pkg_dir)? {
        let source = match declaration {
            crate::declared_interfaces::Declaration::Installed => ListSource::Installed,
            crate::declared_interfaces::Declaration::Recorded => ListSource::Declared,
        };
        return Ok((source, files));
    }
    let mut found: BTreeMap<(InterfaceKind, InterfaceFormat, String), PathBuf> = BTreeMap::new();
    for (kind, dir) in walk_interface_dirs(pkg_dir)? {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for path in files {
            let Some(format) = format_of(&path, kind) else {
                continue;
            };
            if format == InterfaceFormat::Idl && is_adapter_generated_idl(&path) {
                continue;
            }
            let Some(name) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
                continue;
            };
            let key = (kind, format, name);
            if let Some(first) = found.get(&key) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "interface `{}/{}` is defined twice in {}: {} and {} \
                         (rosidl names a type by its folder kind and file stem, \
                         so a group folder does not make the names distinct)",
                        kind.dir_name(),
                        key.2,
                        pkg_dir.display(),
                        first.display(),
                        path.display()
                    ),
                ));
            }
            found.insert(key, path);
        }
    }
    let files = found
        .into_iter()
        .map(|((kind, format, name), path)| InterfaceFile {
            kind,
            format,
            name,
            path,
        })
        .collect();
    Ok((ListSource::Inferred, refuse_native_and_idl(pkg_dir, files)?))
}

/// One type defined both by a native file and by a hand-written `.idl` is an
/// error naming both, as it is for rosidl, which converts the native file to
/// an `.idl` of the same name. (An `.idl` `rosidl_adapter` generated from the
/// native file is no definition of its own and never reaches this.)
// RFC-0152 D4, GitHub #6335: this replaced a filter that kept the native file.
fn refuse_native_and_idl(
    pkg_dir: &Path,
    files: Vec<InterfaceFile>,
) -> io::Result<Vec<InterfaceFile>> {
    let native: BTreeMap<(InterfaceKind, &str), &Path> = files
        .iter()
        .filter(|f| f.format == InterfaceFormat::Native)
        .map(|f| ((f.kind, f.name.as_str()), f.path.as_path()))
        .collect();
    if let Some((idl, first)) = files.iter().find_map(|f| {
        (f.format == InterfaceFormat::Idl)
            .then(|| native.get(&(f.kind, f.name.as_str())).map(|n| (f, *n)))
            .flatten()
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "interface `{}/{}` is defined twice in {}: {} and {} (a type is \
                 defined by its native file or by a hand-written .idl, not both)",
                idl.kind.dir_name(),
                idl.name,
                pkg_dir.display(),
                first.display(),
                idl.path.display()
            ),
        ));
    }
    Ok(files)
}

/// Where a package's interface list came from (RFC-0152 D1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListSource {
    /// An installed package's `rosidl_interfaces` resource.
    Installed,
    /// A source package's own `rosidl_generate_interfaces(...)` call.
    Declared,
    /// Neither: the any-depth walk found the files.
    Inferred,
}

impl ListSource {
    /// The word the CMake roads print and branch on.
    pub fn as_str(self) -> &'static str {
        match self {
            ListSource::Installed => "installed",
            ListSource::Declared => "declared",
            ListSource::Inferred => "inferred",
        }
    }
}

/// The files code generation reads for the package at `pkg_dir`, and where
/// the list came from: [`interface_files`], less the
/// `srv/<Srv>_{Request,Response,Event}.msg` an ament install carries beside
/// each service. Those are rosidl's OUTPUT, not definitions: rosidl rejects
/// `_` in an interface name, so `Foo_Request.msg` beside `Foo.srv` is only
/// ever the derived file. The one list every road generates from.
// RFC-0152 D1/D4, GitHub #6332 / #6335; the derived-sibling rule is issue
// 0258's, moved here from cargo-nano-ros's collector.
pub fn generation_files(pkg_dir: &Path) -> io::Result<(ListSource, Vec<InterfaceFile>)> {
    const DERIVED_SUFFIXES: [&str; 3] = ["_Request", "_Response", "_Event"];
    let (source, mut files) = listed_files(pkg_dir)?;
    let services: BTreeSet<String> = files
        .iter()
        .filter(|f| f.kind == InterfaceKind::Srv)
        .map(|f| f.name.clone())
        .collect();
    files.retain(|f| {
        f.kind != InterfaceKind::Msg
            || !DERIVED_SUFFIXES.iter().any(|suffix| {
                f.name
                    .strip_suffix(suffix)
                    .is_some_and(|base| services.contains(base))
            })
    });
    Ok((source, files))
}

/// True iff the package at `pkg_dir` holds at least one interface definition
/// — the one "is this an interface package by its files" probe.
pub fn has_interface_files(pkg_dir: &Path) -> bool {
    interface_dirs(pkg_dir).is_ok_and(|d| !d.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(p: &Path, body: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    #[test]
    fn a_flat_package_reads_as_before() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("msg/Point.msg"), "float64 x\n");
        write(&d.path().join("srv/Get.srv"), "---\n");
        write(&d.path().join("action/Go.action"), "---\n---\n");
        let names: Vec<_> = interface_files(d.path())
            .unwrap()
            .into_iter()
            .map(|f| (f.kind, f.name))
            .collect();
        assert_eq!(
            names,
            vec![
                (InterfaceKind::Msg, "Point".to_string()),
                (InterfaceKind::Srv, "Get".to_string()),
                (InterfaceKind::Action, "Go".to_string()),
            ]
        );
    }

    #[test]
    fn a_group_folder_is_read_and_the_real_path_kept() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("package.xml"), "<package/>");
        let foo = d.path().join("system/msg/Foo.msg");
        write(&foo, "uint8 state\n");
        write(&d.path().join("operation/srv/Bar.srv"), "---\n");
        let files = interface_files(d.path()).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].kind, InterfaceKind::Msg);
        assert_eq!(files[0].name, "Foo");
        assert_eq!(files[0].path, foo);
        assert_eq!(files[1].kind, InterfaceKind::Srv);
        assert!(has_interface_files(d.path()));
    }

    #[test]
    fn the_kind_comes_from_the_immediate_parent_only() {
        let d = tempfile::tempdir().unwrap();
        // A `.msg` under `msg/versioned/` is not in a `msg` folder.
        write(&d.path().join("msg/versioned/Old.msg"), "uint8 a\n");
        // A Rust node's `src/msg/` module is not an interface folder.
        write(&d.path().join("src/msg/mod.rs"), "\n");
        assert!(interface_files(d.path()).unwrap().is_empty());
        assert!(!has_interface_files(d.path()));
    }

    /// #6218 -- a directory with no `package.xml` is read flat only. Index
    /// loaders hand every child of a search root to this helper, and a walk
    /// below a non-package child (a checkout's `third-party/`) visited 25,000
    /// directories for `nros interface list`.
    #[test]
    fn a_non_package_directory_is_read_flat_and_never_walked() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("msg/Flat.msg"), "uint8 a\n");
        write(&d.path().join("deep/tree/msg/Hidden.msg"), "uint8 b\n");
        let names: Vec<String> = interface_files(d.path())
            .unwrap()
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(names, vec!["Flat".to_string()]);
    }

    /// RFC-0152 D4 -- a type defined by its native file AND a hand-written
    /// `.idl` is refused naming both, as rosidl refuses it.
    #[test]
    fn a_type_defined_natively_and_by_a_hand_written_idl_is_refused() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("package.xml"), "<package/>");
        write(&d.path().join("msg/Foo.msg"), "uint8 a\n");
        write(&d.path().join("msg/Foo.idl"), "module p { };\n");
        let err = interface_files(d.path()).unwrap_err().to_string();
        assert!(err.contains("msg/Foo.msg"), "{err}");
        assert!(err.contains("msg/Foo.idl"), "{err}");
    }

    /// The generation list drops what rosidl derives beside a service, keeps
    /// a hand-written `.idl`, and says the walk inferred it.
    #[test]
    fn the_generation_list_drops_derived_service_messages_and_says_it_was_inferred() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("srv/Get.srv"), "---\n");
        write(&d.path().join("srv/Get_Request.msg"), "\n");
        write(&d.path().join("srv/Get_Event.msg"), "\n");
        write(&d.path().join("msg/Lone_Request.msg"), "uint8 a\n");
        write(&d.path().join("msg/OnlyIdl.idl"), "module p { };\n");
        let (source, files) = generation_files(d.path()).unwrap();
        assert_eq!(source, ListSource::Inferred);
        let names: Vec<String> = files
            .iter()
            .map(|f| format!("{}/{}", f.kind.dir_name(), f.name))
            .collect();
        assert_eq!(names, ["msg/Lone_Request", "msg/OnlyIdl", "srv/Get"]);
    }

    #[test]
    fn a_name_defined_twice_is_refused_naming_both() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("package.xml"), "<package/>");
        write(&d.path().join("a/msg/Foo.msg"), "uint8 a\n");
        write(&d.path().join("b/msg/Foo.msg"), "uint8 b\n");
        let err = interface_files(d.path()).unwrap_err().to_string();
        assert!(err.contains("a/msg/Foo.msg"), "{err}");
        assert!(err.contains("b/msg/Foo.msg"), "{err}");
    }

    #[test]
    fn nested_packages_build_output_and_hidden_dirs_are_not_entered() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("msg/Foo.msg"), "uint8 a\n");
        write(&d.path().join("inner/package.xml"), "<package/>");
        write(&d.path().join("inner/msg/Foo.msg"), "uint8 b\n");
        for skipped in ["build", "install", "log", "target", ".git", "ign", "b"] {
            write(&d.path().join(skipped).join("msg/Foo.msg"), "uint8 c\n");
        }
        write(&d.path().join("ign/COLCON_IGNORE"), "");
        write(&d.path().join("b/CMakeCache.txt"), "");
        let files = interface_files(d.path()).unwrap();
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(files[0].path, d.path().join("msg/Foo.msg"));
    }

    #[test]
    fn an_adapter_generated_idl_is_not_a_definition() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("msg/Foo.msg"), "uint8 a\n");
        write(
            &d.path().join("msg/Foo.idl"),
            "// generated from rosidl_adapter/resource/msg.idl.em\n",
        );
        write(&d.path().join("msg/Bar.idl"), "module x {};\n");
        let files = interface_files(d.path()).unwrap();
        let got: Vec<_> = files.iter().map(|f| (f.format, f.name.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (InterfaceFormat::Native, "Foo"),
                (InterfaceFormat::Idl, "Bar")
            ]
        );
    }

    #[test]
    fn a_missing_package_dir_holds_nothing() {
        let d = tempfile::tempdir().unwrap();
        assert!(interface_files(&d.path().join("nope")).unwrap().is_empty());
    }
}
