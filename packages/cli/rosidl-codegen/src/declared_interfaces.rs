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
//!   package's CMake in a recording configure (nano-ros's own
//!   `nros_generate_interfaces` / `nano_ros_generate_interfaces` are read the
//!   same way; one that names no files leaves the package undeclared, so it
//!   is walked). Nothing parses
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
//!
//! A recording configure runs with [`RECORDING_ENV`] set, and a CLI started
//! inside one (a codegen the package's CMake runs) never starts another: it
//! walks instead. Each configure is bounded by [`TIMEOUT_ENV`] seconds
//! (default [`DEFAULT_TIMEOUT_SECS`]); one that runs past it is killed, and
//! like any killed configure it is not cached.

use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Set in the environment of every recording configure.
pub const RECORDING_ENV: &str = "NROS_INTERFACE_RECORDING";

/// Seconds one recording configure may run before it is killed.
pub const TIMEOUT_ENV: &str = "NROS_INTERFACE_RECORD_TIMEOUT";

/// The default for [`TIMEOUT_ENV`]: a recording builds nothing, so it takes
/// seconds; this is a bound on a runaway, far under any caller's own budget.
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;

fn record_timeout() -> Duration {
    Duration::from_secs(
        std::env::var(TIMEOUT_ENV)
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .filter(|s| *s > 0)
            .unwrap_or(DEFAULT_TIMEOUT_SECS),
    )
}

/// The recording stand-ins, embedded so the binary needs no checkout.
const RECORDING_SHIM: &str =
    include_str!("../../../../cmake/recording/NanoRosRecordInterfaces.cmake");

/// The ROS package group an interface package must belong to (rosidl checks
/// it unless `SKIP_GROUP_MEMBERSHIP_CHECK`).
const INTERFACE_GROUP: &str = "rosidl_interface_packages";

/// Where a package's declared list was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Declaration {
    /// The ament index `rosidl_interfaces` resource of an installed package.
    Installed,
    /// The package's own `rosidl_generate_interfaces(...)` call, recorded.
    Recorded,
}

/// The interface files `pkg_dir` declares, as absolute paths, or `None` when
/// it has no declaration (see the module docs).
pub fn declared_interface_paths(pkg_dir: &Path) -> io::Result<Option<Vec<PathBuf>>> {
    Ok(declared_interface_list(pkg_dir)?.map(|(_, files)| files))
}

/// [`declared_interface_paths`], with where the list was read from.
pub fn declared_interface_list(pkg_dir: &Path) -> io::Result<Option<(Declaration, Vec<PathBuf>)>> {
    if let Some(list) = installed_resource(pkg_dir)? {
        return Ok(Some((Declaration::Installed, list)));
    }
    // Inside a recording configure: never start a second one.
    if std::env::var_os(RECORDING_ENV).is_none() && is_source_interface_package(pkg_dir) {
        // The record holds canonical paths; give them back under the path the
        // caller used, so prefixes and relative paths it derives still hold.
        let canon = pkg_dir.canonicalize()?;
        return record_source_package(pkg_dir).map(|files| {
            files.map(|files| {
                let files = files
                    .into_iter()
                    .map(|f| match f.strip_prefix(&canon) {
                        Ok(rel) => pkg_dir.join(rel),
                        Err(_) => f,
                    })
                    .collect();
                (Declaration::Recorded, files)
            })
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

const FNV_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// What outside the package can change a recording's answer: the CMake that
/// runs it, the search paths it resolves `find_package` through, and the
/// CONTENT of the ament install on those paths (a ROS update moves a
/// `package.xml`; `dpkg` keeps the `.deb`'s mtime, so mtimes cannot say).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Environment {
    cmake_version: String,
    ament_prefix_path: String,
    cmake_prefix_path: String,
    /// [`install_fingerprint`] over `ament_prefix_path`.
    install: u64,
}

impl Environment {
    fn current() -> Self {
        let cmake = cmake_program();
        let cmake_version = Command::new(&cmake)
            .arg("--version")
            .output()
            .ok()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string()
            })
            .unwrap_or_default();
        let var = |n: &str| std::env::var(n).unwrap_or_default();
        let ament_prefix_path = var("AMENT_PREFIX_PATH");
        let install = install_fingerprint(&ament_prefix_path);
        Environment {
            cmake_version: format!("{}|{}", cmake.to_string_lossy(), cmake_version),
            ament_prefix_path,
            cmake_prefix_path: var("CMAKE_PREFIX_PATH"),
            install,
        }
    }

    fn fold(&self, mut h: u64) -> u64 {
        for part in [
            &self.cmake_version,
            &self.ament_prefix_path,
            &self.cmake_prefix_path,
        ] {
            h = fnv1a(h, part.as_bytes());
            h = fnv1a(h, b"\0");
        }
        fnv1a(h, &self.install.to_le_bytes())
    }
}

fn cmake_program() -> std::ffi::OsString {
    std::env::var_os("NROS_CMAKE").unwrap_or_else(|| "cmake".into())
}

/// Content fingerprint of the ament install on `ament_prefix_path`: for each
/// prefix, every registered package's name and its `package.xml` bytes (where
/// a ROS update records the new version).
fn install_fingerprint(ament_prefix_path: &str) -> u64 {
    let mut h = FNV_BASIS;
    for prefix in ament_prefix_path.split(':').filter(|p| !p.is_empty()) {
        let prefix = Path::new(prefix);
        h = fnv1a(h, prefix.to_string_lossy().as_bytes());
        let Ok(entries) =
            std::fs::read_dir(prefix.join("share/ament_index/resource_index/packages"))
        else {
            continue;
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        names.sort();
        for name in names {
            h = fnv1a(h, name.as_bytes());
            if let Ok(xml) = std::fs::read(prefix.join("share").join(&name).join("package.xml")) {
                h = fnv1a(h, &xml);
            }
        }
    }
    h
}

/// The environment, computed once per process (it runs `cmake --version` and
/// reads the install).
fn environment() -> &'static Environment {
    static ENV: std::sync::OnceLock<Environment> = std::sync::OnceLock::new();
    ENV.get_or_init(Environment::current)
}

/// Everything a recording depends on, folded into one key: the recorder, the
/// environment, and the package's CMake inputs by CONTENT and by their path
/// RELATIVE to the package. Not the package's location: two copies of one
/// package share a record (the workspace probes copy workspaces), and the
/// record is re-rooted on read.
fn recording_key(pkg_dir: &Path, env: &Environment) -> io::Result<u64> {
    recording_key_for(RECORDING_SHIM, pkg_dir, env)
}

/// [`recording_key`] for a given recorder text.
fn recording_key_for(recorder: &str, pkg_dir: &Path, env: &Environment) -> io::Result<u64> {
    let mut h = fnv1a(FNV_BASIS, recorder.as_bytes());
    h = env.fold(h);
    let mut inputs = vec![pkg_dir.join("CMakeLists.txt"), pkg_dir.join("package.xml")];
    collect_cmake_files(pkg_dir, &mut inputs)?;
    inputs.sort();
    inputs.dedup();
    for p in inputs {
        let rel = p.strip_prefix(pkg_dir).unwrap_or(&p);
        h = fnv1a(h, rel.to_string_lossy().as_bytes());
        h = fnv1a(h, b"\0");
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

/// A scratch name no other process (or thread) in flight can hold.
fn unique(dir: &Path, key: u64, what: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    dir.join(format!("{key:016x}.{}.{n}.{what}", std::process::id()))
}

/// Write `text` to `path` so a concurrent reader sees the old file or the new
/// one, never a part.
fn write_atomically(dir: &Path, key: u64, path: &Path, text: &str) -> io::Result<()> {
    let tmp = unique(dir, key, "tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// The header a cached FAILURE starts with: the same inputs fail the same
/// way, so a failing package costs one configure per key, not one per call.
const FAILED: &str = "NROS-RECORD-FAILED v1\n";

/// Run (or reuse) the recording configure for a source interface package.
/// `None` when the package's call names no files (UNDECLARED).
fn record_source_package(pkg_dir: &Path) -> io::Result<Option<Vec<PathBuf>>> {
    record_with(
        pkg_dir,
        &cache_dir(),
        &cmake_program(),
        environment(),
        record_timeout(),
    )
}

/// What one configure did: its exit code (`None`: killed), its stderr, and
/// whether it was killed for running past the bound.
struct Configure {
    code: Option<i32>,
    stderr: String,
    timed_out: bool,
}

/// Run `cmd` to completion or until `limit`, whichever comes first.
fn run_bounded(mut cmd: Command, limit: Duration) -> io::Result<Configure> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    // Read stderr on a thread so a full pipe cannot stall the configure. If
    // a killed configure leaves a grandchild holding the pipe, the thread is
    // abandoned rather than joined.
    let mut pipe = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        let _ = tx.send(buf);
    });
    let deadline = Instant::now() + limit;
    let (status, timed_out) = loop {
        if let Some(status) = child.try_wait()? {
            break (Some(status), false);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break (None, true);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let wait = if timed_out {
        Duration::from_secs(1)
    } else {
        Duration::from_secs(30)
    };
    let stderr = rx.recv_timeout(wait).unwrap_or_default();
    Ok(Configure {
        code: status.and_then(|s| s.code()),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        timed_out,
    })
}

/// [`record_source_package`] with its cache dir, CMake and environment given.
fn record_with(
    pkg_dir: &Path,
    dir: &Path,
    cmake: &std::ffi::OsStr,
    env: &Environment,
    limit: Duration,
) -> io::Result<Option<Vec<PathBuf>>> {
    let pkg_dir = pkg_dir.canonicalize()?;
    std::fs::create_dir_all(dir)?;
    let key = recording_key(&pkg_dir, env)?;
    let record = dir.join(format!("{key:016x}.txt"));
    let named = |msg: &str| msg.replace("{PKG}", &pkg_dir.display().to_string());
    if let Ok(text) = std::fs::read_to_string(&record) {
        if let Some(msg) = text.strip_prefix(FAILED) {
            return Err(io::Error::other(named(msg)));
        }
        if let Some(files) = parse_record(&text, &pkg_dir) {
            return Ok(files);
        }
    }
    let shim = dir.join("NanoRosRecordInterfaces.cmake");
    if std::fs::read_to_string(&shim).ok().as_deref() != Some(RECORDING_SHIM) {
        write_atomically(dir, key, &shim, RECORDING_SHIM)?;
    }
    let build = unique(dir, key, "build");
    let partial = unique(dir, key, "partial");
    let mut cmd = Command::new(cmake);
    cmd.arg("-S")
        .arg(&pkg_dir)
        .arg("-B")
        .arg(&build)
        .arg(format!("-DCMAKE_PROJECT_INCLUDE_BEFORE={}", shim.display()))
        .arg(format!("-DNROS_RECORD_OUT={}", partial.display()))
        .env(RECORDING_ENV, "1");
    let output = run_bounded(cmd, limit);
    let _ = std::fs::remove_dir_all(&build);
    let text = std::fs::read_to_string(&partial).unwrap_or_default();
    let _ = std::fs::remove_file(&partial);
    // A spawn failure is about this host, not the package: never cached.
    let output = output.map_err(|e| {
        io::Error::new(
            e.kind(),
            format!(
                "reading the interfaces {} declares needs CMake, and `{}` could not be run: {e}",
                pkg_dir.display(),
                cmake.to_string_lossy()
            ),
        )
    })?;
    if let Some(files) = parse_record(&text, &pkg_dir) {
        write_atomically(dir, key, &record, &text)?;
        return Ok(files);
    }
    let stderr = output.stderr.as_str();
    let success = output.code == Some(0);
    // Only an answer CMake itself gave about the package is cached: a clean
    // configure with no rosidl call, or a configure CMake ended with its own
    // error. A configure killed by a signal or by the time bound, or one that
    // failed with no CMake error (disk full, a missing tool), is retried next
    // time.
    let cmake_reported = output.code.is_some() && (success || stderr.contains("CMake Error"));
    let clear = format!(
        "(this answer is cached; to retry after fixing it, delete {})",
        record.display()
    );
    // `{PKG}` stands for the package's path, so a cached failure names the
    // copy that asked.
    let msg = if success {
        format!(
            "{{PKG}} is an interface package (package.xml joins {INTERFACE_GROUP}), but its \
             CMakeLists.txt never calls rosidl_generate_interfaces(...) or nano_ros_generate_interfaces(...)"
        )
    } else {
        let tail: Vec<&str> = stderr.lines().rev().take(25).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        let how = match output.code {
            Some(c) => format!("exited {c}"),
            None if output.timed_out => format!(
                "ran past the {} s bound ({TIMEOUT_ENV}) and was stopped",
                limit.as_secs()
            ),
            None => "was killed".to_string(),
        };
        let said = if tail.iter().all(|l| l.trim().is_empty()) {
            "CMake printed nothing on stderr.".to_string()
        } else {
            format!(
                "CMake said:\n{}",
                tail.join("\n")
                    .replace(&pkg_dir.display().to_string(), "{PKG}")
            )
        };
        format!(
            "the CMake of {{PKG}} {how} before its interface declaration could be read, so its \
             interface list is unknown. {said}"
        )
    };
    if cmake_reported {
        let msg = format!("{msg}\n{clear}");
        write_atomically(dir, key, &record, &format!("{FAILED}{msg}"))?;
        return Err(io::Error::other(named(&msg)));
    }
    Err(io::Error::other(named(&msg)))
}

/// The files of a complete record (one ending in `END`), re-rooted from the
/// directory it was recorded in onto `pkg_dir`. A file outside the recorded
/// package keeps its absolute path.
/// `Some(None)` is a complete record that says UNDECLARED.
fn parse_record(text: &str, pkg_dir: &Path) -> Option<Option<Vec<PathBuf>>> {
    let mut lines = text.lines();
    if lines.next()? != "NROS-RECORD v1" {
        return None;
    }
    let mut source_dir: Option<PathBuf> = None;
    let mut files = Vec::new();
    let mut complete = false;
    let mut undeclared = false;
    for line in lines {
        if line == "UNDECLARED" {
            undeclared = true;
        } else if line == "END" {
            complete = true;
            break;
        }
        if let Some(rest) = line.strip_prefix("SOURCE_DIR ") {
            source_dir = Some(PathBuf::from(rest));
        } else if let Some(rest) = line.strip_prefix("FILE ") {
            let (abs, _rel) = rest.split_once('|')?;
            files.push(PathBuf::from(abs));
        }
    }
    if !complete {
        return None;
    }
    if undeclared {
        return Some(None);
    }
    Some(Some(
        files
            .into_iter()
            .map(
                |abs| match source_dir.as_deref().and_then(|s| abs.strip_prefix(s).ok()) {
                    Some(rel) => pkg_dir.join(rel),
                    None => abs,
                },
            )
            .collect(),
    ))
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
            parse_record(full, Path::new("/s")),
            Some(Some(vec![PathBuf::from("/s/msg/A.msg")]))
        );
        let cut = "NROS-RECORD v1\nPACKAGE p\nFILE /s/msg/A.msg|msg/A.msg\n";
        assert_eq!(parse_record(cut, Path::new("/s")), None);
        assert_eq!(parse_record("", Path::new("/s")), None);
    }

    const LONG: Duration = Duration::from_secs(60);

    fn env() -> Environment {
        Environment {
            cmake_version: "cmake|cmake version 3.22.1".into(),
            ament_prefix_path: "/opt/ros/jazzy".into(),
            cmake_prefix_path: String::new(),
            install: 1,
        }
    }

    #[test]
    fn the_recording_key_moves_with_the_cmake_inputs() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("CMakeLists.txt"), "a");
        write(&d.path().join("package.xml"), "x");
        let k1 = recording_key(d.path(), &env()).unwrap();
        write(&d.path().join("cmake/extra.cmake"), "b");
        let k2 = recording_key(d.path(), &env()).unwrap();
        assert_ne!(k1, k2);
        // Build output is not an input.
        write(&d.path().join("build/CMakeFiles/x.cmake"), "c");
        assert_eq!(k2, recording_key(d.path(), &env()).unwrap());
    }

    /// Two copies of one package share a record: the key holds no location.
    #[test]
    fn two_copies_of_a_package_share_a_key() {
        let d = tempfile::tempdir().unwrap();
        for c in ["one", "two/deeper"] {
            write(&d.path().join(c).join("CMakeLists.txt"), "a");
            write(&d.path().join(c).join("package.xml"), "x");
        }
        assert_eq!(
            recording_key(&d.path().join("one"), &env()).unwrap(),
            recording_key(&d.path().join("two/deeper"), &env()).unwrap()
        );
    }

    /// Anything outside the package that can change the answer changes the
    /// key, so a cache hit never returns a list from another install, another
    /// CMake or another recorder.
    #[test]
    fn the_recording_key_moves_with_the_environment() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("CMakeLists.txt"), "a");
        write(&d.path().join("package.xml"), "x");
        let base = recording_key(d.path(), &env()).unwrap();
        let mut e = env();
        e.cmake_version = "cmake|cmake version 3.28.3".into();
        assert_ne!(base, recording_key(d.path(), &e).unwrap(), "cmake version");
        let mut e = env();
        e.ament_prefix_path = "/opt/ros/humble".into();
        assert_ne!(
            base,
            recording_key(d.path(), &e).unwrap(),
            "AMENT_PREFIX_PATH"
        );
        let mut e = env();
        e.cmake_prefix_path = "/opt/other".into();
        assert_ne!(
            base,
            recording_key(d.path(), &e).unwrap(),
            "CMAKE_PREFIX_PATH"
        );
        let mut e = env();
        e.install = 2;
        assert_ne!(
            base,
            recording_key(d.path(), &e).unwrap(),
            "installed packages"
        );
        assert_ne!(
            base,
            recording_key_for("a changed recorder", d.path(), &env()).unwrap(),
            "the recorder"
        );
    }

    /// A ROS update rewrites a package.xml without a newer mtime; the
    /// install fingerprint reads content.
    #[test]
    fn the_install_fingerprint_reads_package_content() {
        let d = tempfile::tempdir().unwrap();
        let prefix = d.path();
        write(
            &prefix.join("share/ament_index/resource_index/packages/std_msgs"),
            "",
        );
        write(
            &prefix.join("share/std_msgs/package.xml"),
            "<version>4.2.3</version>",
        );
        let p = prefix.to_string_lossy().into_owned();
        let a = install_fingerprint(&p);
        write(
            &prefix.join("share/std_msgs/package.xml"),
            "<version>4.2.4</version>",
        );
        let b = install_fingerprint(&p);
        assert_ne!(a, b, "a package version change");
        write(
            &prefix.join("share/ament_index/resource_index/packages/geometry_msgs"),
            "",
        );
        assert_ne!(b, install_fingerprint(&p), "a package added");
    }

    #[test]
    fn a_record_is_re_rooted_onto_the_package_that_asks() {
        let text = "NROS-RECORD v1\nPACKAGE p\nSOURCE_DIR /a/p\n\
                    FILE /a/p/msg/A.msg|msg/A.msg\nFILE /elsewhere/B.msg|msg/B.msg\nEND\n";
        assert_eq!(
            parse_record(text, Path::new("/b/copy")),
            Some(Some(vec![
                PathBuf::from("/b/copy/msg/A.msg"),
                PathBuf::from("/elsewhere/B.msg")
            ]))
        );
    }

    /// A fake `cmake` that appends a line to `count` per call, then runs
    /// `body` (bash), with the recording's out file in `$OUT`.
    fn fake_cmake(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join("fake-cmake");
        let count = dir.join("count");
        nros_launcher::test_support::write_executable_stub(
            &p,
            &format!(
                "#!/bin/bash\necho x >> '{}'\nfor a in \"$@\"; do case $a in -DNROS_RECORD_OUT=*) OUT=${{a#*=}};; esac; done\n{body}\n",
                count.display()
            ),
        );
        p
    }

    fn calls(dir: &Path) -> usize {
        fs::read_to_string(dir.join("count"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }

    fn interface_pkg(root: &Path) -> PathBuf {
        let pkg = root.join("pkg");
        write(&pkg.join("CMakeLists.txt"), "project(p)");
        write(
            &pkg.join("package.xml"),
            "<package><member_of_group>rosidl_interface_packages</member_of_group></package>",
        );
        pkg
    }

    #[test]
    fn a_killed_configure_is_retried() {
        let d = tempfile::tempdir().unwrap();
        let pkg = interface_pkg(d.path());
        let cmake = fake_cmake(d.path(), "kill -9 $$");
        let cache = d.path().join("cache");
        for _ in 0..2 {
            let err = record_with(&pkg, &cache, cmake.as_os_str(), &env(), LONG).unwrap_err();
            assert!(err.to_string().contains("was killed"), "{err}");
        }
        assert_eq!(calls(d.path()), 2, "a kill is never cached");
    }

    #[test]
    fn a_failure_with_no_cmake_error_is_retried() {
        let d = tempfile::tempdir().unwrap();
        let pkg = interface_pkg(d.path());
        let cmake = fake_cmake(d.path(), "echo 'No space left on device' >&2; exit 1");
        let cache = d.path().join("cache");
        for _ in 0..2 {
            record_with(&pkg, &cache, cmake.as_os_str(), &env(), LONG).unwrap_err();
        }
        assert_eq!(calls(d.path()), 2);
    }

    #[test]
    fn a_silent_failure_says_so_and_names_its_exit_status() {
        let d = tempfile::tempdir().unwrap();
        let pkg = interface_pkg(d.path());
        let cmake = fake_cmake(d.path(), "exit 7");
        let err = record_with(
            &pkg,
            &d.path().join("cache"),
            cmake.as_os_str(),
            &env(),
            LONG,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("exited 7"), "{err}");
        assert!(err.contains("printed nothing"), "{err}");
        assert!(!err.contains("CMake said"), "{err}");
    }

    #[test]
    fn a_cmake_error_is_cached_and_says_how_to_clear_it() {
        let d = tempfile::tempdir().unwrap();
        let pkg = interface_pkg(d.path());
        let cmake = fake_cmake(
            d.path(),
            "echo 'CMake Error at CMakeLists.txt:1 (oops)' >&2; exit 1",
        );
        let cache = d.path().join("cache");
        let first = record_with(&pkg, &cache, cmake.as_os_str(), &env(), LONG)
            .unwrap_err()
            .to_string();
        let second = record_with(&pkg, &cache, cmake.as_os_str(), &env(), LONG)
            .unwrap_err()
            .to_string();
        assert_eq!(
            calls(d.path()),
            1,
            "the second call is answered from the cache"
        );
        assert_eq!(first, second);
        assert!(first.contains("CMake Error at"), "{first}");
        assert!(
            first.contains("to retry after fixing it, delete"),
            "{first}"
        );
    }

    #[test]
    fn a_complete_record_is_cached() {
        let d = tempfile::tempdir().unwrap();
        let pkg = interface_pkg(d.path());
        let cmake = fake_cmake(
            d.path(),
            &format!(
                "printf 'NROS-RECORD v1\\nPACKAGE p\\nSOURCE_DIR {p}\\nFILE {p}/msg/A.msg|msg/A.msg\\nEND\\n' > \"$OUT\"",
                p = pkg.canonicalize().unwrap().display()
            ),
        );
        let cache = d.path().join("cache");
        for _ in 0..2 {
            let files = record_with(&pkg, &cache, cmake.as_os_str(), &env(), LONG).unwrap();
            assert_eq!(
                files,
                Some(vec![pkg.canonicalize().unwrap().join("msg/A.msg")])
            );
        }
        assert_eq!(calls(d.path()), 1);
    }

    #[test]
    fn an_undeclared_record_is_cached_and_means_walk() {
        let d = tempfile::tempdir().unwrap();
        let pkg = interface_pkg(d.path());
        let cmake = fake_cmake(
            d.path(),
            &format!(
                "printf 'NROS-RECORD v1\\nPACKAGE p\\nSOURCE_DIR {p}\\nUNDECLARED\\nEND\\n' > \"$OUT\"",
                p = pkg.canonicalize().unwrap().display()
            ),
        );
        let cache = d.path().join("cache");
        for _ in 0..2 {
            assert_eq!(
                record_with(&pkg, &cache, cmake.as_os_str(), &env(), LONG).unwrap(),
                None
            );
        }
        assert_eq!(calls(d.path()), 1);
    }

    #[test]
    fn a_configure_past_its_bound_is_stopped_and_retried() {
        let d = tempfile::tempdir().unwrap();
        let pkg = interface_pkg(d.path());
        let cmake = fake_cmake(d.path(), "sleep 30");
        let cache = d.path().join("cache");
        for _ in 0..2 {
            let t = Instant::now();
            let err = record_with(
                &pkg,
                &cache,
                cmake.as_os_str(),
                &env(),
                Duration::from_millis(300),
            )
            .unwrap_err()
            .to_string();
            assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
            assert!(err.contains("ran past the"), "{err}");
        }
        assert_eq!(calls(d.path()), 2, "a timeout is never cached");
    }

    #[test]
    fn a_configure_sees_the_recording_marker() {
        let d = tempfile::tempdir().unwrap();
        let pkg = interface_pkg(d.path());
        let cmake = fake_cmake(
            d.path(),
            &format!(
                "[ \"${RECORDING_ENV}\" = 1 ] || exit 3\nprintf 'NROS-RECORD v1\\nPACKAGE p\\nSOURCE_DIR {p}\\nUNDECLARED\\nEND\\n' > \"$OUT\"",
                p = pkg.canonicalize().unwrap().display()
            ),
        );
        let got = record_with(
            &pkg,
            &d.path().join("cache"),
            cmake.as_os_str(),
            &env(),
            LONG,
        );
        assert_eq!(got.unwrap(), None);
    }
}
