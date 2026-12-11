//! What a package DECLARES as its interfaces — RFC-0152 D1 (#6332).
//!
//! nano-ros reads the list the package itself declares instead of guessing it
//! from where files sit:
//!
//! - an INSTALLED package (`<prefix>/share/<pkg>`): the ament index resource
//!   `<prefix>/share/ament_index/resource_index/rosidl_interfaces/<pkg>`,
//!   which colcon writes for every interface package;
//! - a SOURCE interface package (its `package.xml` is a member of
//!   `rosidl_interface_packages`, the group rosidl requires): the arguments
//!   of its own `rosidl_generate_interfaces(...)` call, read by RUNNING the
//!   package's CMake in a recording configure. Nothing parses
//!   `CMakeLists.txt` as text (RFC-0152 ruling Q1). The stand-ins are
//!   `cmake/recording/NanoRosRecordInterfaces.cmake`, embedded here.
//!
//! Anything else (a non-interface package, a directory with no
//! `package.xml`) has no declaration: [`declared_interface_paths`] returns
//! `None` and the caller keeps the any-depth walk.
//!
//! A recording is cached on disk, keyed by everything that can change it: the
//! stand-in file, `CMakeLists.txt`, `package.xml` and every `*.cmake` file in
//! the package. A configure that fails before the call is recorded is an
//! error carrying CMake's own message (RFC-0152 D6) and never a fallback to
//! guessing.

use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
};

/// The recording stand-ins, embedded so the binary needs no checkout.
const RECORDING_SHIM: &str =
    include_str!("../../../../cmake/recording/NanoRosRecordInterfaces.cmake");

/// The ROS package group an interface package must belong to (rosidl checks
/// it unless `SKIP_GROUP_MEMBERSHIP_CHECK`).
const INTERFACE_GROUP: &str = "rosidl_interface_packages";

/// The interface files `pkg_dir` declares, as absolute paths, or `None` when
/// it has no declaration (see the module docs).
pub fn declared_interface_paths(pkg_dir: &Path) -> io::Result<Option<Vec<PathBuf>>> {
    if let Some(list) = installed_resource(pkg_dir)? {
        return Ok(Some(list));
    }
    if is_source_interface_package(pkg_dir) {
        // The record holds canonical paths; give them back under the path the
        // caller used, so prefixes and relative paths it derives still hold.
        let canon = pkg_dir.canonicalize()?;
        return record_source_package(pkg_dir).map(|files| {
            Some(
                files
                    .into_iter()
                    .map(|f| match f.strip_prefix(&canon) {
                        Ok(rel) => pkg_dir.join(rel),
                        Err(_) => f,
                    })
                    .collect(),
            )
        });
    }
    Ok(None)
}

/// `<prefix>/share/<pkg>` -> the `rosidl_interfaces` resource's entries.
fn installed_resource(pkg_dir: &Path) -> io::Result<Option<Vec<PathBuf>>> {
    let (Some(name), Some(share)) = (pkg_dir.file_name(), pkg_dir.parent()) else {
        return Ok(None);
    };
    if share.file_name().is_none_or(|n| n != "share") {
        return Ok(None);
    }
    let resource = share
        .join("ament_index/resource_index/rosidl_interfaces")
        .join(name);
    let text = match std::fs::read_to_string(&resource) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(Some(
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| pkg_dir.join(l))
            .collect(),
    ))
}

/// A source package whose `package.xml` puts it in `rosidl_interface_packages`
/// and which has a `CMakeLists.txt` to run.
fn is_source_interface_package(pkg_dir: &Path) -> bool {
    if !pkg_dir.join("CMakeLists.txt").is_file() {
        return false;
    }
    std::fs::read_to_string(pkg_dir.join("package.xml")).is_ok_and(|xml| {
        xml.contains(&format!(
            "<member_of_group>{INTERFACE_GROUP}</member_of_group>"
        ))
    })
}

/// FNV-1a 64: a stable key across builds of this binary (the std hasher is
/// not), for a cache whose worst failure is a re-run.
fn fnv1a(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Everything a recording depends on, folded into one key.
fn recording_key(pkg_dir: &Path) -> io::Result<u64> {
    let mut h = fnv1a(0xcbf2_9ce4_8422_2325, RECORDING_SHIM.as_bytes());
    h = fnv1a(h, pkg_dir.to_string_lossy().as_bytes());
    let mut inputs = vec![pkg_dir.join("CMakeLists.txt"), pkg_dir.join("package.xml")];
    collect_cmake_files(pkg_dir, &mut inputs)?;
    inputs.sort();
    inputs.dedup();
    for p in inputs {
        h = fnv1a(h, p.to_string_lossy().as_bytes());
        if let Ok(bytes) = std::fs::read(&p) {
            h = fnv1a(h, &bytes);
        }
    }
    Ok(h)
}

/// `*.cmake` files and nested `CMakeLists.txt` the package's CMake may read,
/// skipping hidden and build-output directories.
fn collect_cmake_files(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let ft = entry.file_type()?;
        if ft.is_dir() {
            if name.starts_with('.')
                || ["build", "install", "log", "target"].contains(&name.as_ref())
                || path.join("CMakeCache.txt").exists()
            {
                continue;
            }
            collect_cmake_files(&path, out)?;
        } else if name.ends_with(".cmake") || name == "CMakeLists.txt" {
            out.push(path);
        }
    }
    Ok(())
}

/// Where recordings are cached: `$NROS_CACHE_DIR`, else
/// `$XDG_CACHE_HOME/nros`, else `~/.cache/nros`, else the temp dir.
fn cache_dir() -> PathBuf {
    let base = std::env::var_os("NROS_CACHE_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(|d| PathBuf::from(d).join("nros")))
        .or_else(|| std::env::var_os("HOME").map(|d| PathBuf::from(d).join(".cache/nros")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("interface-record")
}

/// Run (or reuse) the recording configure for a source interface package.
fn record_source_package(pkg_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let pkg_dir = pkg_dir.canonicalize()?;
    let dir = cache_dir();
    std::fs::create_dir_all(&dir)?;
    let key = recording_key(&pkg_dir)?;
    let record = dir.join(format!("{key:016x}.txt"));
    if let Ok(text) = std::fs::read_to_string(&record)
        && let Some(files) = parse_record(&text)
    {
        return Ok(files);
    }
    let shim = dir.join("NanoRosRecordInterfaces.cmake");
    if std::fs::read_to_string(&shim).ok().as_deref() != Some(RECORDING_SHIM) {
        std::fs::write(&shim, RECORDING_SHIM)?;
    }
    let build = dir.join(format!("{key:016x}.build"));
    let partial = dir.join(format!("{key:016x}.partial"));
    let _ = std::fs::remove_dir_all(&build);
    let _ = std::fs::remove_file(&partial);
    let cmake = std::env::var_os("NROS_CMAKE").unwrap_or_else(|| "cmake".into());
    let output = Command::new(&cmake)
        .arg("-S")
        .arg(&pkg_dir)
        .arg("-B")
        .arg(&build)
        .arg(format!("-DCMAKE_PROJECT_INCLUDE_BEFORE={}", shim.display()))
        .arg(format!("-DNROS_RECORD_OUT={}", partial.display()))
        .output()
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "reading the interfaces {} declares needs CMake, and `{}` could not be run: {e}",
                    pkg_dir.display(),
                    cmake.to_string_lossy()
                ),
            )
        })?;
    let _ = std::fs::remove_dir_all(&build);
    let text = std::fs::read_to_string(&partial).unwrap_or_default();
    let _ = std::fs::remove_file(&partial);
    match parse_record(&text) {
        Some(files) => {
            std::fs::write(&record, &text)?;
            Ok(files)
        }
        None if output.status.success() => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} is an interface package (package.xml joins {INTERFACE_GROUP}), but its \
                 CMakeLists.txt never calls rosidl_generate_interfaces(...)",
                pkg_dir.display()
            ),
        )),
        None => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let tail: Vec<&str> = stderr.lines().rev().take(25).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            Err(io::Error::other(format!(
                "the CMake of {} failed before its rosidl_generate_interfaces(...) call could be \
                 read, so its interface list is unknown. CMake said:\n{}",
                pkg_dir.display(),
                tail.join("\n")
            )))
        }
    }
}

/// The absolute paths of a complete record (one ending in `END`).
fn parse_record(text: &str) -> Option<Vec<PathBuf>> {
    let mut lines = text.lines();
    if lines.next()? != "NROS-RECORD v1" {
        return None;
    }
    let mut files = Vec::new();
    let mut complete = false;
    for line in lines {
        if line == "END" {
            complete = true;
            break;
        }
        if let Some(rest) = line.strip_prefix("FILE ") {
            let (abs, rel) = rest.split_once('|')?;
            files.push((PathBuf::from(abs), rel.to_string()));
        }
    }
    complete.then(|| files.into_iter().map(|(abs, _rel)| abs).collect())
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
    fn an_installed_package_reads_its_rosidl_interfaces_resource() {
        let d = tempfile::tempdir().unwrap();
        let share = d.path().join("share");
        write(
            &share.join("ament_index/resource_index/rosidl_interfaces/my_msgs"),
            "msg/A.msg\nmsg/A.idl\nsrv/B.srv\n",
        );
        let pkg = share.join("my_msgs");
        fs::create_dir_all(&pkg).unwrap();
        let got = declared_interface_paths(&pkg).unwrap().unwrap();
        assert_eq!(
            got,
            vec![
                pkg.join("msg/A.msg"),
                pkg.join("msg/A.idl"),
                pkg.join("srv/B.srv")
            ]
        );
    }

    #[test]
    fn a_package_with_no_declaration_returns_none() {
        let d = tempfile::tempdir().unwrap();
        // A source package that is not in rosidl_interface_packages: a node.
        write(&d.path().join("package.xml"), "<package format=\"3\"/>");
        write(&d.path().join("CMakeLists.txt"), "project(x)");
        assert_eq!(declared_interface_paths(d.path()).unwrap(), None);
        // An installed share dir with no rosidl_interfaces resource.
        let pkg = d.path().join("share/plain");
        fs::create_dir_all(&pkg).unwrap();
        assert_eq!(declared_interface_paths(&pkg).unwrap(), None);
    }

    #[test]
    fn only_a_complete_record_is_trusted() {
        let full = "NROS-RECORD v1\nPACKAGE p\nSOURCE_DIR /s\nFILE /s/msg/A.msg|msg/A.msg\nEND\n";
        assert_eq!(
            parse_record(full),
            Some(vec![PathBuf::from("/s/msg/A.msg")])
        );
        let cut = "NROS-RECORD v1\nPACKAGE p\nFILE /s/msg/A.msg|msg/A.msg\n";
        assert_eq!(parse_record(cut), None);
        assert_eq!(parse_record(""), None);
    }

    #[test]
    fn the_recording_key_moves_with_the_cmake_inputs() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("CMakeLists.txt"), "a");
        write(&d.path().join("package.xml"), "x");
        let k1 = recording_key(d.path()).unwrap();
        write(&d.path().join("cmake/extra.cmake"), "b");
        let k2 = recording_key(d.path()).unwrap();
        assert_ne!(k1, k2);
        // Build output is not an input.
        write(&d.path().join("build/CMakeFiles/x.cmake"), "c");
        assert_eq!(k2, recording_key(d.path()).unwrap());
    }
}
