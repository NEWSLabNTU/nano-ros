//! phase-517 W6 — `nros build --board <b>`, and what to type after a build.
//!
//! Two halves, both small and both kept OUT of `cmd::build`'s planner:
//!
//! * **Selection** ([`images_for_board`]): a board word picks the image(s)
//!   whose `[image.*] board` it names — equal (case-insensitive), resolving to
//!   the same descriptor, or an index key the image's descriptor provisions
//!   through (W3's [`BoardDescriptor::setup_key`]). Image ids stay the unit
//!   (RFC-0065): one match is exactly `nros build <that image>`, several or
//!   none is a refusal that names them.
//! * **The next command** ([`next_steps`]): after a SUCCESSFUL build, the
//!   platform-native command that runs or flashes what was built, with real
//!   paths. One function from (plan, board descriptor) to an artifact path and
//!   command lines; it RUNS nothing. The artifact's location comes from
//!   [`BuildOutput`], which the planner fills from the same values it handed
//!   the native tool — never a second derivation here.

use std::path::{Path, PathBuf};

use eyre::{Result, WrapErr};

use crate::{
    builder::plan,
    orchestration::{
        board_descriptor::{BoardCatalog, BoardDescriptor, DeployResolution, PlatformKind},
        qemu_bin::QemuBin,
    },
};

/// Where a build put its artifact — recorded at plan time from the values the
/// native command was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildOutput {
    /// `<target_dir>[/<triple>]/<profile_dir>/<bin>`, cargo's own layout.
    Cargo {
        /// The `--target-dir` the build used (the image's, or the caller's).
        target_dir: PathBuf,
        /// The triple cargo names its target-dir component after (a JSON
        /// spec's file stem); `None` for a host build.
        triple: Option<String>,
        /// `debug`, `release`, or a custom profile's name.
        profile_dir: String,
        /// The one `[[bin]]` the manifest builds; `None` when it builds none
        /// or several.
        bin: Option<String>,
    },
    /// A staticlib a foreign build links, in cargo's layout:
    /// `<target_dir>[/<triple>]/<profile_dir>/lib<lib>.a`. A start/stop
    /// image's entry, which has no `main` of its own.
    // GitHub #7649.
    CargoStaticlib {
        /// As [`BuildOutput::Cargo`].
        target_dir: PathBuf,
        /// As [`BuildOutput::Cargo`].
        triple: Option<String>,
        /// As [`BuildOutput::Cargo`].
        profile_dir: String,
        /// The library's crate name: `[lib] name`, else the package name with
        /// `-` as `_`.
        lib: String,
    },
    /// An executable in a cmake binary dir.
    CMake {
        /// Absolute cmake binary dir.
        build_dir: PathBuf,
        /// The executable's path RELATIVE to `build_dir`; `None` when the
        /// project's own CMakeLists names it (see `owned_entry`).
        executable: Option<String>,
        /// A named owned entry's source dir (RFC-0071 D19): its program is
        /// whatever its own CMakeLists.txt calls it, so the artifact is read
        /// back from CMake after the build
        /// (`builder::cmake_file_api::entry_executable`).
        owned_entry: Option<PathBuf>,
    },
    /// A west build dir (`west build -d`).
    West {
        /// Absolute; `None` when the caller passed its own `-d` that could not
        /// be read back.
        build_dir: Option<PathBuf>,
        /// #6000 -- an owned entry with several programs, built with sysbuild:
        /// each `(program, image)`, the image being its build dir's name under
        /// `build_dir`. Empty for a build of one program, whose image IS
        /// `build_dir`.
        programs: Vec<(String, String)>,
    },
}

impl BuildOutput {
    /// The built file, when the output names one.
    #[must_use]
    pub fn artifact(&self) -> Option<PathBuf> {
        self.resolve_artifact().ok().flatten()
    }

    /// [`Self::artifact`], with the reason a named owned entry's executable
    /// could not be read back from CMake. `Ok(None)` is an output that names
    /// no single file (a library, or several cargo bins).
    ///
    /// # Errors
    /// A named owned entry with no file-API reply, or with no executable or
    /// several.
    pub fn resolve_artifact(&self) -> Result<Option<PathBuf>, String> {
        self.resolve_artifact_for(None)
    }

    /// [`Self::resolve_artifact`] for the program `exec` names, when a named
    /// owned entry builds several (phase-583 W2, RFC-0071 D20). `exec` is
    /// ignored by every other output: each of those names its one artifact.
    ///
    /// # Errors
    /// As [`Self::resolve_artifact`], and an `exec` naming none of the
    /// entry's programs.
    pub fn resolve_artifact_for(&self, exec: Option<&str>) -> Result<Option<PathBuf>, String> {
        if let BuildOutput::West { programs, .. } = self
            && !programs.is_empty()
        {
            return Ok(self.west_image_dir(exec)?.map(|d| zephyr_artifact(&d)));
        }
        if let BuildOutput::CMake {
            build_dir,
            executable: None,
            owned_entry: Some(entry),
        } = self
        {
            return crate::builder::cmake_file_api::entry_executable(build_dir, entry, exec)
                .map(Some);
        }
        Ok(self.planned_artifact())
    }

    /// The directory this build's stack-floor walk writes its reports in: the
    /// one rule per road, read by every report reader through
    /// [`crate::cmd::new_workspace::stack_floor_report_path`]. The cmake and
    /// west roads write `<build>/nros/stack-floor` (one configure, one
    /// `CMAKE_BINARY_DIR`); the cargo road writes
    /// `<target dir>/nros-stack-floor/<triple|host>/<profile>/<bin>`, one per
    /// linked executable, since several images may share one target dir and
    /// each link writes its own map (#6524). `None` for a west build whose dir
    /// could not be read back, and for a cargo build that links no single bin.
    #[must_use]
    pub fn stack_floor_dir(&self) -> Option<PathBuf> {
        // Issue 2795: a reader that globbed for `report.json` found a report
        // at the wrong path as readily as one at the right path.
        match self {
            // #6524 -- keyed like the executable's own path under the
            // target dir: two images sharing one target dir overwrote one
            // `image.map`, and an image cargo did not relink walked the other's.
            BuildOutput::Cargo {
                target_dir,
                triple,
                profile_dir,
                bin: Some(bin),
            } => Some(
                target_dir
                    .join("nros-stack-floor")
                    .join(triple.as_deref().unwrap_or("host"))
                    .join(profile_dir)
                    .join(bin),
            ),
            BuildOutput::Cargo { bin: None, .. } => None,
            // The host process's link, not ours, places the archive's code.
            BuildOutput::CargoStaticlib { .. } => None,
            BuildOutput::CMake { build_dir, .. } => {
                Some(build_dir.join("nros").join("stack-floor"))
            }
            // #6000 -- several images, each with its own walk: no ONE dir.
            BuildOutput::West { programs, .. } if !programs.is_empty() => None,
            BuildOutput::West {
                build_dir: Some(build_dir),
                ..
            } => Some(build_dir.join("nros").join("stack-floor")),
            BuildOutput::West {
                build_dir: None, ..
            } => None,
        }
    }

    fn planned_artifact(&self) -> Option<PathBuf> {
        match self {
            BuildOutput::Cargo {
                target_dir,
                triple,
                profile_dir,
                bin,
            } => {
                let mut p = target_dir.clone();
                if let Some(t) = triple {
                    p.push(t);
                }
                p.push(profile_dir);
                Some(p.join(bin.as_ref()?))
            }
            BuildOutput::CargoStaticlib {
                target_dir,
                triple,
                profile_dir,
                lib,
            } => {
                let mut p = target_dir.clone();
                if let Some(t) = triple {
                    p.push(t);
                }
                p.push(profile_dir);
                Some(p.join(format!("lib{lib}.a")))
            }
            BuildOutput::CMake {
                build_dir,
                executable,
                ..
            } => Some(build_dir.join(executable.as_ref()?)),
            BuildOutput::West {
                build_dir,
                programs,
            } if programs.is_empty() => Some(zephyr_artifact(build_dir.as_ref()?)),
            // Several programs: no ONE artifact without a choice.
            BuildOutput::West { .. } => None,
        }
    }

    /// #6000 -- the west build dir of the program `exec` names: the build dir
    /// itself for a build of one program, the program's image dir under it
    /// for a sysbuild build of several. `Ok(None)` when the caller named a
    /// build dir that could not be read back.
    ///
    /// # Errors
    /// Several programs and no `exec`, or an `exec` naming none of them; a
    /// non-west output.
    pub fn west_image_dir(&self, exec: Option<&str>) -> Result<Option<PathBuf>, String> {
        let BuildOutput::West {
            build_dir,
            programs,
        } = self
        else {
            return Err("not a west build".into());
        };
        let Some(dir) = build_dir else {
            return Ok(None);
        };
        if programs.is_empty() {
            return Ok(Some(dir.clone()));
        }
        let names = || {
            programs
                .iter()
                .map(|(p, _)| format!("`{p}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match exec {
            None => Err(format!(
                "the owned entry builds {} programs ({}), one Zephyr image each, and an \
                 image runs one. Name it with `--exec <name>` (`nros run`, `nros flash` and `nros monitor` take it), or in the \
                 bringup's launch file as `<node pkg=\"…\" exec=\"<name>\">`",
                programs.len(),
                names()
            )),
            Some(e) => programs
                .iter()
                .find(|(p, _)| p == e)
                .map(|(_, image)| Some(dir.join(image)))
                .ok_or_else(|| {
                    format!(
                        "`--exec {e}` names none of the owned entry's programs ({})",
                        names()
                    )
                }),
        }
    }
}

/// A Zephyr build dir's artifact: native_sim links a host executable beside
/// the ELF.
fn zephyr_artifact(build_dir: &std::path::Path) -> PathBuf {
    let z = build_dir.join("zephyr");
    let exe = z.join("zephyr.exe");
    if exe.is_file() {
        exe
    } else {
        z.join("zephyr.elf")
    }
}

/// cargo's profile directory for the build: `image.profile`, overridden by a
/// `--release` / `--profile` the caller passed through to cargo.
#[must_use]
pub fn cargo_profile_dir(profile: Option<&str>, native_args: &[String]) -> String {
    let mut p = profile.map(str::to_string);
    let mut it = native_args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" => break,
            "--release" | "-r" => p = Some("release".into()),
            "--profile" => p = it.next().cloned(),
            _ => {
                if let Some(v) = a.strip_prefix("--profile=") {
                    p = Some(v.to_string());
                }
            }
        }
    }
    match p.as_deref() {
        None | Some("dev" | "test") => "debug".to_string(),
        Some("bench") => "release".to_string(),
        Some(other) => other.to_string(),
    }
}

/// What a cargo build of `<manifest_dir>/Cargo.toml` leaves behind: its one
/// binary ([`cargo_bin_name`]), else the staticlib it builds
/// ([`cargo_staticlib_name`]), else [`BuildOutput::Cargo`] with no bin. The
/// one rule for every cargo road: a generated entry and a hand-written one
/// answer the same way.
// GitHub #7649.
#[must_use]
pub fn cargo_output(
    target_dir: PathBuf,
    triple: Option<String>,
    profile_dir: String,
    manifest_dir: &Path,
) -> BuildOutput {
    let bin = cargo_bin_name(manifest_dir);
    match (bin, cargo_staticlib_name(manifest_dir)) {
        (None, Some(lib)) => BuildOutput::CargoStaticlib {
            target_dir,
            triple,
            profile_dir,
            lib,
        },
        (bin, _) => BuildOutput::Cargo {
            target_dir,
            triple,
            profile_dir,
            bin,
        },
    }
}

/// The staticlib `<manifest_dir>/Cargo.toml` builds: its `[lib]`'s name (else
/// the package name, `-` as `_`) when `crate-type` lists `staticlib`. `None`
/// for any other package.
#[must_use]
pub fn cargo_staticlib_name(manifest_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(manifest_dir.join("Cargo.toml")).ok()?;
    let doc = text.parse::<toml::Table>().ok()?;
    let lib = doc.get("lib")?;
    let staticlib = lib
        .get("crate-type")
        .and_then(|t| t.as_array())
        .is_some_and(|a| a.iter().any(|t| t.as_str() == Some("staticlib")));
    if !staticlib {
        return None;
    }
    lib.get("name")
        .and_then(|n| n.as_str())
        .or_else(|| doc.get("package")?.get("name")?.as_str())
        .map(|n| n.replace('-', "_"))
}

/// The one binary `<manifest_dir>/Cargo.toml` builds: its single `[[bin]]`,
/// else the package name when `src/main.rs` exists. `None` for a library or
/// several binaries.
#[must_use]
pub fn cargo_bin_name(manifest_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(manifest_dir.join("Cargo.toml")).ok()?;
    let doc = text.parse::<toml::Table>().ok()?;
    let bins: Vec<&str> = doc
        .get("bin")
        .and_then(|b| b.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|b| b.get("name").and_then(|n| n.as_str()))
                .collect()
        })
        .unwrap_or_default();
    match bins.as_slice() {
        [one] => Some((*one).to_string()),
        [] if manifest_dir.join("src/main.rs").is_file() => doc // source-root: package-src
            .get("package")?
            .get("name")?
            .as_str()
            .map(str::to_string),
        _ => None,
    }
}

/// The executable a leaf's own `CMakeLists.txt` declares at its top level
/// (`nano_ros_add_executable(<name> …)`), when exactly one is declared.
#[must_use]
pub fn cmake_leaf_executable(leaf: &Path) -> Option<String> {
    let text = std::fs::read_to_string(leaf.join("CMakeLists.txt")).ok()?;
    let names: Vec<String> = text
        .lines()
        .map(str::trim_start)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("nano_ros_add_executable("))
        .filter_map(|r| {
            r.split(|c: char| c.is_whitespace() || c == ')')
                .next()
                .filter(|n| !n.is_empty() && !n.contains('$'))
                .map(str::to_string)
        })
        .collect();
    match names.as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    }
}

/// The `-d` / `--build-dir` the caller passed to west, relative to `cwd`.
#[must_use]
pub fn west_dir_from_args(west_extra: &[String], cwd: &Path) -> Option<PathBuf> {
    let mut it = west_extra.iter();
    while let Some(a) = it.next() {
        let v = if a == "-d" || a == "--build-dir" {
            it.next().cloned()
        } else if let Some(v) = a.strip_prefix("--build-dir=") {
            Some(v.to_string())
        } else if a.starts_with("-d") && a.len() > 2 && !a.starts_with("--") {
            Some(a[2..].to_string())
        } else {
            None
        };
        if let Some(v) = v {
            return Some(cwd.join(v));
        }
    }
    None
}

// ── the next command ───────────────────────────────────────────────────

/// What `nros build` prints after a successful build of one image.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NextSteps {
    /// The built file.
    pub artifact: Option<PathBuf>,
    /// `(label, command)`, each pasteable as is.
    pub commands: Vec<(String, String)>,
    /// What could not be derived, and where to read instead.
    pub notes: Vec<String>,
}

/// The book chapter for a platform's run/flash flow, when it has one.
fn chapter(d: &BoardDescriptor) -> Option<&'static str> {
    platform_chapter(&d.platform)
}

fn platform_chapter(platform: &PlatformKind) -> Option<&'static str> {
    Some(match platform {
        PlatformKind::Freertos => "book/src/guide/platforms/freertos.md",
        PlatformKind::BareMetal => "book/src/guide/platforms/bare-metal.md",
        PlatformKind::Nuttx => "book/src/guide/platforms/nuttx.md",
        PlatformKind::Zephyr => "book/src/guide/platforms/zephyr.md",
        PlatformKind::ThreadxLinux | PlatformKind::ThreadxRiscv64 => {
            "book/src/guide/platforms/threadx.md"
        }
        _ => return None,
    })
}

/// A shell word: quoted when it holds anything a shell would split or expand.
fn shell_word(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// `argv` (then `artifact`, when given) as a command line, with a leading
/// `qemu-system-*` resolved through the ONE ladder. When no rung answers, the
/// command asks `nros locate` for it at paste time and a note says how to
/// provision it — never `$PATH`.
fn qemu_line(
    argv: &[String],
    artifact: Option<&Path>,
    qemu: &dyn Fn(&str) -> QemuBin,
    notes: &mut Vec<String>,
) -> String {
    let mut words: Vec<String> = Vec::with_capacity(argv.len() + 1);
    for (i, a) in argv.iter().enumerate() {
        if i == 0 && a.starts_with("qemu-system-") {
            match qemu(a) {
                QemuBin::Found { path, .. } => words.push(shell_word(&path.display().to_string())),
                // `RefusedPrefix` needs `StalePrefix::Refuse`, which the CLI
                // never asks for; treated as a miss if that ever changes.
                QemuBin::Missing { why } | QemuBin::RefusedPrefix { why, .. } => {
                    notes.push(why);
                    words.push(format!("\"$(nros locate tool {a})\""));
                }
                QemuBin::Host { why } => {
                    notes.push(why);
                    words.push(shell_word(a));
                }
            }
        } else {
            words.push(shell_word(a));
        }
    }
    if let Some(artifact) = artifact {
        words.push(shell_word(&artifact.display().to_string()));
    }
    words.join(" ")
}

/// What `build.ninja` of a finished west build says: the emulators the board
/// supports (`run_<emu>` targets). Zephyr owns the fact; nano-ros does not
/// restate it. The flash runner is [`crate::cmd::run_plan::flash_runner`]'s.
fn west_capabilities(build_dir: &Path) -> Option<Vec<String>> {
    let ninja = std::fs::read_to_string(build_dir.join("build.ninja")).ok()?;
    let emus: Vec<String> = ninja
        .lines()
        .filter_map(|l| l.strip_prefix("build run_"))
        .filter_map(|r| r.split(':').next())
        .map(str::to_string)
        .collect();
    Some(emus)
}

/// phase-517 W6, rendered from the RunPlan since phase-528 W1 — the follow-up
/// command(s) for one built image. The plans come from
/// [`crate::cmd::run_plan::resolve`] (one for `run`, one for `flash`), and
/// each is printed as the line its runner executes: a host image's own path,
/// the QEMU line through [`nros_qemu_ladder::plan_line`] (the renderer the
/// qemu runner calls), `nros run` / `nros flash` and then the `west build -t
/// run` / `west flash` line for a west-built board, a command template
/// expanded from the plan. Runs nothing. `qemu` is the QEMU ladder
/// ([`crate::orchestration::qemu_bin`]); `zephyr_base` is the Zephyr tree the
/// build found, which a west line needs outside the west workspace.
#[must_use]
pub fn next_steps(
    p: &super::build::ResolvedBuild,
    d: &BoardDescriptor,
    qemu: &dyn Fn(&str) -> QemuBin,
    zephyr_base: Option<&std::path::Path>,
) -> NextSteps {
    use crate::cmd::run_plan::{self, Bench, Inputs, Invocation};
    use nros_extension::plan::Verb;

    let mut out = NextSteps::default();
    let see_chapter = |out: &mut NextSteps, why: &str| {
        out.notes.push(match chapter(d) {
            Some(c) => format!("{why} — see {c}"),
            None => format!("{why} — see the platform chapters under book/src/guide/platforms/"),
        });
    };
    let Some(output) = &p.output else {
        see_chapter(&mut out, "this build road records no artifact location");
        return out;
    };
    // phase-583 W2 -- an owned entry with several programs: the launch's
    // choice when it names one, else one run line per program.
    out.artifact = output
        .resolve_artifact_for(p.launch_exec.as_deref())
        .ok()
        .flatten();
    if out.artifact.is_none()
        && let BuildOutput::CMake {
            build_dir,
            executable: None,
            owned_entry: Some(entry),
        } = output
        && let Ok(found) = crate::builder::cmake_file_api::executables_under(build_dir, entry)
        && found.len() > 1
    {
        for e in found {
            out.commands.push((
                format!("run `{}`", e.program),
                format!(
                    "nros run {} --exec {}",
                    shell_word(&p.qualified),
                    shell_word(&e.program)
                ),
            ));
        }
        return out;
    }
    // #6000 -- the same for a west build of several programs (one sysbuild
    // image each) when the launch file names none.
    if out.artifact.is_none()
        && let BuildOutput::West { programs, .. } = output
        && programs.len() > 1
    {
        for (program, _) in programs {
            out.commands.push((
                format!("run `{program}`"),
                format!(
                    "nros run {} --exec {}",
                    shell_word(&p.qualified),
                    shell_word(program)
                ),
            ));
        }
        return out;
    }
    // GitHub #7649 -- a staticlib has nothing to run: a host process links it
    // and calls the two exports the start/stop shape defines.
    if let BuildOutput::CargoStaticlib { .. } = output {
        out.notes.push(
            "this image is a staticlib (`entry_shape = \"start-stop\"`): link it into the \
             host process, which calls `nros_app_start()` and `nros_app_stop()` as \
             `nros/app_start_stop.h` declares (in nros-platform's `include/`)"
                .to_string(),
        );
        return out;
    }
    // Printing a command needs no device on this machine's bus.
    let bench = Bench::default();
    let invocation = Invocation::default();
    let plan_for = |verb| {
        run_plan::resolve(
            verb,
            Inputs {
                image: &p.qualified,
                board: &p.board,
                descriptor: d,
                output: Some(output),
                tables: &p.run_tables,
                bench: &bench,
                invocation: &invocation,
                exec: p.launch_exec.as_deref(),
            },
        )
    };
    let run = plan_for(Verb::Run);
    let flash = plan_for(Verb::Flash);

    if let BuildOutput::West { build_dir, .. } = output {
        let Some(dir) = build_dir else {
            see_chapter(&mut out, "the west build dir was named by the caller");
            return out;
        };
        let shown = shell_word(&dir.display().to_string());
        // Issue 2809 — `west build` and `west flash` are extension commands
        // of the Zephyr west workspace. From anywhere else (the image's own
        // workspace, where `nros build` ran) west refuses them ("unknown
        // command") unless ZEPHYR_BASE names that workspace's `zephyr/`. So
        // the line carries the ZEPHYR_BASE this build found, and `nros run` /
        // `nros flash`, which need neither, come first.
        let west_env = zephyr_base
            .map(|z| format!("ZEPHYR_BASE={} ", shell_word(&z.display().to_string())))
            .unwrap_or_default();
        let west_run = format!("{west_env}west build -d {shown} -t run");
        let west_flash = format!("{west_env}west flash -d {shown}");
        let nros_run = format!("nros run {}", shell_word(&p.qualified));
        let nros_flash = format!("nros flash {}", shell_word(&p.qualified));
        const BY_WEST: &str = "or, with west";
        // Where no Zephyr tree was found, the west line is printed bare and
        // says, once, what it needs.
        let west_note = |out: &mut NextSteps| {
            let note = "a `west` line runs inside the Zephyr west workspace, or with ZEPHYR_BASE \
                        set to that workspace's zephyr/ directory";
            if zephyr_base.is_none() && !out.notes.iter().any(|n| n == note) {
                out.notes.push(note.into());
            }
        };
        // What Zephyr's own build says (its `run_<emu>` targets): the west
        // runner's fact, read where it reads it.
        let caps = west_capabilities(dir);
        let emus = caps.clone().unwrap_or_default();
        // A Zephyr board that states no `[board.run]` (an out-of-tree one
        // written before the table existed) still gets the run target its own
        // build declares, with a note: `nros run` will need the table.
        if run.is_err() && d.platform == PlatformKind::Zephyr && !emus.is_empty() {
            out.commands
                .push((format!("run ({})", emus.join(", ")), west_run.clone()));
            west_note(&mut out);
            // RFC-0118 D4.
            out.notes.push(format!(
                "board `{}` states no `[board.run]`; `nros run` needs one (`emulator = \
                 \"<kind>:<machine>\"`)",
                p.board
            ));
        }
        if let Ok(plan) = &run {
            match plan.runner.name.as_str() {
                "native" => {
                    if let Some(elf) = run_plan::elf(plan) {
                        out.commands
                            .push(("run".into(), shell_word(&elf.display().to_string())));
                    }
                }
                "renode" => renode_line(&p.qualified, &mut out),
                "fvp" => {
                    out.commands
                        .push(("run on the FVP".into(), nros_run.clone()));
                    out.commands.push((BY_WEST.into(), west_run.clone()));
                    out.notes.push(
                        "the FVP model is user-provided and must be resolvable when the build \
                         CONFIGURES (Zephyr caches it): install it from Arm, set ARMFVP_BIN_PATH \
                         (or ARM_FVP_DIR), and re-configure a build dir configured before -- see \
                         book-internals/src/platform/arm-fvp.md"
                            .into(),
                    );
                    west_note(&mut out);
                    return out;
                }
                _ => {
                    let label = match &caps {
                        Some(_) if !emus.is_empty() => Some(format!("run ({})", emus.join(", "))),
                        Some(_) => None,
                        None => Some("run (an emulated board)".into()),
                    };
                    if let Some(label) = label {
                        out.commands.push((label, nros_run.clone()));
                        out.commands.push((BY_WEST.into(), west_run.clone()));
                        west_note(&mut out);
                    }
                }
            }
        }
        if let Ok(plan) = &flash {
            match plan.runner.name.as_str() {
                "west" => {
                    let label = match &caps {
                        Some(emus) => run_plan::flash_runner(plan)
                            .filter(|r| !emus.contains(r))
                            .map(|r| format!("flash ({r})")),
                        None => Some("flash (a hardware board)".into()),
                    };
                    if let Some(label) = label {
                        out.commands.push((label, nros_flash));
                        out.commands.push((BY_WEST.into(), west_flash));
                        west_note(&mut out);
                    }
                }
                _ => flash_line(plan, &p.qualified, &mut out),
            }
        }
        if out.commands.is_empty() {
            see_chapter(
                &mut out,
                "the board declares no emulator and no flash runner",
            );
        }
        return out;
    }

    let Some(_artifact) = out.artifact.clone() else {
        see_chapter(
            &mut out,
            "the build names no single executable (a library, or several binaries)",
        );
        return out;
    };
    let mut unresolved = None;
    match &run {
        Ok(plan) => match plan.runner.name.as_str() {
            "native" => {
                if let Some(elf) = run_plan::elf(plan) {
                    out.commands
                        .push(("run".into(), shell_word(&elf.display().to_string())));
                }
            }
            "qemu" => match run_plan::qemu_line(plan) {
                Ok(line) => {
                    let mut argv = vec![line.exe.clone()];
                    argv.extend(
                        line.argv(
                            &run_plan::elf(plan)
                                .map(|e| e.display().to_string())
                                .unwrap_or_default(),
                        ),
                    );
                    // The fixed ladder boards (NuttX, ThreadX riscv64) keep
                    // the label they printed before the plan existed.
                    let label = if plan.args.contains_key("board") {
                        "run on QEMU"
                    } else {
                        "run"
                    };
                    let line = qemu_line(&argv, None, qemu, &mut out.notes);
                    out.commands.push((label.into(), line));
                }
                Err(_) => unresolved = Some(no_command(&p.board)),
            },
            "renode" => renode_line(&p.qualified, &mut out),
            // Any other runner is a runner package (RFC-0119): `nros run`
            // resolves and launches it, and there is no line to paste
            // instead, because the package reads the plan it is handed.
            other => out.commands.push((
                format!("run through the `{other}` runner"),
                format!("nros run {}", shell_word(&p.qualified)),
            )),
        },
        Err(e) => unresolved = Some(e.to_string()),
    }
    if let Ok(plan) = &flash {
        flash_line(plan, &p.qualified, &mut out);
    }
    if out.commands.is_empty() {
        see_chapter(
            &mut out,
            &unresolved.unwrap_or_else(|| no_command(&p.board)),
        );
    }
    out
}

fn no_command(board: &str) -> String {
    format!(
        "no run or flash command is derivable for board `{board}` (its descriptor names no \
         `[board.run]`)"
    )
}

/// A Renode twin's line (phase-524 W4b): `nros run`, the one command that
/// boots it. Renode needs a script with the board's wiring and a router on the
/// link's pty, so there is no emulator line a person could paste instead; the
/// `renode` runner writes both.
fn renode_line(qualified: &str, out: &mut NextSteps) {
    out.commands.push((
        "run in the Renode twin".into(),
        format!("nros run {}", shell_word(qualified)),
    ));
}

/// A flash plan's line, for a runner that is not `west`: a command template
/// expanded from the plan, or a note naming the runner to come.
///
/// A template that needs what only the flash itself resolves (`{probe}` or
/// `{port}` from the bench, a shipped script's `{tool:…}`) is shown as the
/// `nros flash` that resolves it, with a note naming what it needs.
/// GitHub #5490.
fn flash_line(plan: &nros_extension::plan::RunPlan, qualified: &str, out: &mut NextSteps) {
    use nros_extension::plan::ExpandError;
    match (plan.runner.name.as_str(), plan.args.get("command")) {
        ("command", Some(t)) => match plan.expand(t) {
            Ok(line) => out.commands.push(("flash".into(), line)),
            Err(ExpandError::Missing(name)) => {
                out.commands.push((
                    "flash".into(),
                    format!("nros flash {}", shell_word(qualified)),
                ));
                if name == "probe" || name == "port" {
                    out.notes.push(format!(
                        "the flash command needs {{{name}}}: pass --{name}, or state it in this \
                         machine's bench file (`nros bench scan`)"
                    ));
                }
            }
            Err(e) => out.notes.push(format!("the flash command template: {e}")),
        },
        // `nros flash` is phase-529's.
        (name, _) => out
            .notes
            .push(format!("flash with the `{name}` runner (`nros flash`)")),
    }
}

/// The text block [`next_steps`] prints, one image.
#[must_use]
pub fn render(qualified: &str, steps: &NextSteps) -> String {
    let mut s = format!("nros build: next for `{qualified}`:\n");
    if let Some(a) = &steps.artifact {
        s.push_str(&format!("  artifact: {}\n", a.display()));
    }
    for (label, cmd) in &steps.commands {
        s.push_str(&format!("  {label}:\n    {cmd}\n"));
    }
    for n in &steps.notes {
        s.push_str(&format!("  note: {n}\n"));
    }
    s
}

// ── --board ────────────────────────────────────────────────────────────

/// One declared image, as `--board` sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// `<bringup>:<id>` (or `<package>:<id>` for a single-package leaf).
    pub qualified: String,
    /// What to pass as the image argument to select exactly this image.
    pub arg: String,
    /// `[image.*] board`, as authored (empty when unstated).
    pub board: String,
}

/// Does an image whose `board` is `image_board` match the word `want`?
///
/// Equal ignoring case; or both resolve to the SAME descriptor; or `want` is
/// an index board key and the image's descriptor provisions through it.
#[must_use]
pub fn board_matches(
    cat: &BoardCatalog,
    image_board: &str,
    want: &str,
    is_index_key: &dyn Fn(&str) -> bool,
) -> bool {
    if image_board.is_empty() {
        return false;
    }
    if image_board.eq_ignore_ascii_case(want) {
        return true;
    }
    let DeployResolution::Board(have) = cat.resolve_deploy(image_board) else {
        return false;
    };
    if let DeployResolution::Board(w) = cat.resolve_deploy(want)
        && std::ptr::eq(w, have)
    {
        return true;
    }
    is_index_key(want) && have.setup_key(is_index_key).as_deref() == Some(want)
}

/// Pick the one image `want` selects, or refuse naming the candidates.
pub fn select_one(
    cands: &[Candidate],
    want: &str,
    matches: &dyn Fn(&str) -> bool,
) -> std::result::Result<String, String> {
    let hit: Vec<&Candidate> = cands.iter().filter(|c| matches(&c.board)).collect();
    match hit.as_slice() {
        [one] => Ok(one.arg.clone()),
        [] => Err(format!(
            "no image is built for board `{want}`. Declared images:\n{}",
            if cands.is_empty() {
                "  (none)".to_string()
            } else {
                cands
                    .iter()
                    .map(|c| {
                        format!(
                            "  {} — board `{}`",
                            c.qualified,
                            if c.board.is_empty() { "?" } else { &c.board }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        )),
        many => Err(format!(
            "board `{want}` matches {} images: {}. Name one: `nros build <image>`.",
            many.len(),
            many.iter()
                .map(|c| c.qualified.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Every image `root` declares — a single-package leaf's `[image.*]`, or every
/// bringup's in a workspace — with its board, plus the package dirs (where a
/// workspace's own board descriptors live).
fn declared(root: &Path) -> Result<(Vec<Candidate>, Vec<PathBuf>)> {
    use nros_orchestration_ir::leaf_system;
    if root.join(leaf_system::SYSTEM_TOML).is_file() && leaf_system::is_package_dir(root) {
        let pkg = crate::cmd::leaf_settings::leaf_package(root)
            .or_else(|| {
                std::fs::read_to_string(root.join("package.xml"))
                    .ok()
                    .and_then(|x| crate::orchestration::prereq_resolve::package_name(&x))
            })
            .or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "leaf".to_string());
        let path = root.join(leaf_system::SYSTEM_TOML);
        let doc = nros_system_include::read_to_string(&path)
            .wrap_err_with(|| format!("reading {}", path.display()))?
            .parse::<toml::Table>()
            .wrap_err_with(|| format!("parsing {}", path.display()))?;
        let ids: Vec<String> = doc
            .get("image")
            .and_then(|t| t.as_table())
            .map(|t| t.keys().cloned().collect())
            .unwrap_or_default();
        let mut out = Vec::new();
        for id in ids {
            let board = leaf_system::read_image(root, &id)
                .map_err(|e| eyre::eyre!(e))?
                .and_then(|s| s.board)
                .unwrap_or_default();
            out.push(Candidate {
                qualified: plan::qualified(&pkg, &id),
                arg: id,
                board,
            });
        }
        return Ok((out, Vec::new()));
    }
    let members = crate::builder::discover::cargo_members_or_walk(root);
    let found =
        crate::builder::discover::discover(root, &members).map_err(|e| eyre::eyre!("{e}"))?;
    let bringups = super::build::collect_images(&found.packages)?;
    let out = plan::all_images(&bringups)
        .into_iter()
        .map(|(b, _, id, img)| {
            let q = plan::qualified(&b, &id);
            Candidate {
                qualified: q.clone(),
                arg: q,
                board: img.board.unwrap_or_default(),
            }
        })
        .collect();
    Ok((out, found.packages.iter().map(|p| p.dir.clone()).collect()))
}

/// `nros build --board <want>`: the one image argument it stands for.
pub fn images_for_board(root: &Path, nano_ros_root: Option<&Path>, want: &str) -> Result<String> {
    let (cands, pkg_dirs) = declared(root)?;
    let Some(nros_root) = nano_ros_root else {
        eyre::bail!("{}", crate::orchestration::nano_ros_root::not_found_help());
    };
    let cat = BoardCatalog::load_with_packages(nros_root, &pkg_dirs).map_err(|e| {
        eyre::eyre!(
            "loading board descriptors from {}: {e}",
            nros_root.display()
        )
    })?;
    let index =
        crate::orchestration::sdk_index::SdkIndex::load(&nros_root.join("nros-sdk-index.toml"))
            .ok();
    let is_key = |k: &str| index.as_ref().is_some_and(|i| i.board.contains_key(k));
    select_one(&cands, want, &|b| board_matches(&cat, b, want, &is_key))
        .map_err(|e| eyre::eyre!("nros build --board: {e}"))
}

/// The refusal for `--board` beside explicit images or `--all`.
pub fn refuse_board_with(images: &[String], all: bool) -> Option<String> {
    if all {
        return Some(
            "`--board` selects images by board; `--all` builds every image. Pass one, not both."
                .into(),
        );
    }
    (!images.is_empty()).then(|| {
        format!(
            "`--board` selects the image for you; you also named {}. Pass the image(s) or \
             `--board`, not both.",
            images.join(", ")
        )
    })
}

#[cfg(test)]
mod several_zephyr_programs_tests {
    use super::BuildOutput;
    use std::path::PathBuf;

    fn two() -> BuildOutput {
        BuildOutput::West {
            build_dir: Some(PathBuf::from("/b/w_sysbuild")),
            programs: vec![
                ("small".into(), "pkg".into()),
                ("large".into(), "large".into()),
            ],
        }
    }

    /// #6000: each program is its own image; `--exec` picks its dir.
    #[test]
    fn exec_picks_a_programs_image() {
        assert_eq!(
            two().west_image_dir(Some("small")).unwrap(),
            Some(PathBuf::from("/b/w_sysbuild/pkg")),
            "the first program is sysbuild's default image, named after the package"
        );
        assert_eq!(
            two().west_image_dir(Some("large")).unwrap(),
            Some(PathBuf::from("/b/w_sysbuild/large"))
        );
        assert_eq!(
            two().resolve_artifact_for(Some("large")).unwrap(),
            Some(PathBuf::from("/b/w_sysbuild/large/zephyr/zephyr.elf"))
        );
    }

    /// Several programs and none named is refused, naming them; so is a name
    /// that is none of them. No artifact is guessed.
    #[test]
    fn several_programs_and_no_choice_is_refused() {
        let e = two().west_image_dir(None).unwrap_err();
        assert!(
            e.contains("2 programs (`small`, `large`)") && e.contains("--exec"),
            "{e}"
        );
        let e = two().west_image_dir(Some("nope")).unwrap_err();
        assert!(e.contains("`--exec nope` names none"), "{e}");
        assert_eq!(two().artifact(), None);
        assert_eq!(two().stack_floor_dir(), None);
    }

    /// One program keeps today's answers: the build dir is the image.
    #[test]
    fn one_program_is_unchanged() {
        let one = BuildOutput::West {
            build_dir: Some(PathBuf::from("/b/w")),
            programs: Vec::new(),
        };
        assert_eq!(
            one.west_image_dir(None).unwrap(),
            Some(PathBuf::from("/b/w"))
        );
        assert_eq!(
            one.west_image_dir(Some("x")).unwrap(),
            Some(PathBuf::from("/b/w"))
        );
        assert_eq!(
            one.artifact(),
            Some(PathBuf::from("/b/w/zephyr/zephyr.elf"))
        );
        assert_eq!(
            one.stack_floor_dir(),
            Some(PathBuf::from("/b/w/nros/stack-floor"))
        );
    }
}

#[cfg(test)]
mod tests {

    /// Every chapter a printed note points at exists — phase-517 W2 moved
    /// `getting-started/{zephyr,nuttx}.md` to `internals/` and this table kept
    /// naming them.
    #[test]
    fn every_chapter_named_exists() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let kinds = [
            PlatformKind::Freertos,
            PlatformKind::BareMetal,
            PlatformKind::Nuttx,
            PlatformKind::Zephyr,
            PlatformKind::ThreadxLinux,
            PlatformKind::ThreadxRiscv64,
        ];
        for k in kinds {
            let ch = platform_chapter(&k).unwrap_or_else(|| panic!("{k:?} names no chapter"));
            assert!(root.join(ch).is_file(), "{k:?}: {ch} does not exist");
        }
    }
    use super::*;
    use crate::{
        builder::plan::Driver, cmd::build::ResolvedBuild,
        orchestration::board_descriptor::triple_of_build_target,
    };

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf()
    }

    fn catalog() -> BoardCatalog {
        BoardCatalog::load(&repo_root()).expect("load catalog")
    }

    fn descriptor(cat: &BoardCatalog, board: &str) -> BoardDescriptor {
        match cat.resolve_deploy(board) {
            DeployResolution::Board(d) => d.clone(),
            other => panic!("{board}: {other:?}"),
        }
    }

    fn plan(board: &str, driver: Driver, output: BuildOutput) -> ResolvedBuild {
        ResolvedBuild {
            launch_exec: None,
            qualified: format!("demo:{board}"),
            board: board.to_string(),
            platform: String::new(),
            driver,
            handoff: None,
            rmw: None,
            entry_package: None,
            target: None,
            profile: None,
            cmake_build_dir: None,
            capabilities: Vec::new(),
            stack_floor_image: None,
            link: None,
            sysroot: None,
            stack_floor: None,
            stack_floor_raise: false,
            kernel: None,
            entry_root: None,
            configure: None,
            record: Default::default(),
            output: Some(output),
            descriptor: None,
            run_tables: Default::default(),
            sizing_descriptor: None,
            package_depends: None,
        }
    }

    fn store_qemu(exe: &str) -> QemuBin {
        QemuBin::Found {
            path: PathBuf::from("/store/sdk/qemu/11.0/bin").join(exe),
            rung: "store",
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nros-build-next-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// W6 done-when, cargo: a board whose descriptor carries a cargo `runner`
    /// prints that runner, with QEMU from the ladder and the artifact where
    /// the plan says cargo put it.
    #[test]
    fn a_cargo_runner_board_prints_its_runner_with_the_store_qemu() {
        let cat = catalog();
        let d = descriptor(&cat, "mps2-an385-baremetal");
        let p = plan(
            "mps2-an385-baremetal",
            Driver::Cargo,
            BuildOutput::Cargo {
                target_dir: "/ws/build/bare-metal/demo_entry/target".into(),
                triple: Some("thumbv7m-none-eabi".into()),
                profile_dir: "release".into(),
                bin: Some("demo_entry".into()),
            },
        );
        let s = next_steps(&p, &d, &store_qemu, None);
        let art = "/ws/build/bare-metal/demo_entry/target/thumbv7m-none-eabi/release/demo_entry";
        assert_eq!(s.artifact.as_deref(), Some(Path::new(art)));
        assert_eq!(
            s.commands,
            vec![(
                "run".to_string(),
                format!(
                    "/store/sdk/qemu/11.0/bin/qemu-system-arm -cpu cortex-m3 -machine mps2-an385 \
                     -display none -icount shift=auto -semihosting-config enable=on,target=native \
                     -nic user,model=lan9118 -kernel {art}"
                )
            )]
        );
        assert!(s.notes.is_empty(), "{:?}", s.notes);

        // Nothing provisioned: never a bare PATH `qemu-system-arm`.
        let missing = |_: &str| QemuBin::Missing {
            why: "provision it with `nros setup --tool qemu`".into(),
        };
        let s = next_steps(&p, &d, &missing, None);
        assert!(
            s.commands[0]
                .1
                .starts_with("\"$(nros locate tool qemu-system-arm)\" -cpu"),
            "{:?}",
            s.commands
        );
        assert!(
            s.notes[0].contains("nros setup --tool qemu"),
            "{:?}",
            s.notes
        );
    }

    /// W6 done-when, west: the run / flash split is read from the finished
    /// build's own files (Zephyr owns which emulator a board has).
    #[test]
    fn a_west_board_prints_west_run_or_west_flash_from_its_build() {
        let cat = catalog();
        // phase-528 W1 — native_sim is a HOST image (`[board.run] host =
        // true`), so its plan's runner is `native` and the printed run line is
        // the executable `west build -t run` would have started.
        let d = descriptor(&cat, "zephyr");
        let dir = tmp("west");
        std::fs::create_dir_all(dir.join("zephyr")).unwrap();
        std::fs::write(
            dir.join("build.ninja"),
            "build run: phony zephyr/run\nbuild run_native: phony zephyr/run_native\n",
        )
        .unwrap();
        std::fs::write(dir.join("zephyr/runners.yaml"), "flash-runner: native\n").unwrap();
        let p = plan(
            "zephyr",
            Driver::West,
            BuildOutput::West {
                build_dir: Some(dir.clone()),
                programs: Vec::new(),
            },
        );
        let s = next_steps(&p, &d, &store_qemu, None);
        assert_eq!(
            s.commands,
            vec![(
                "run".to_string(),
                dir.join("zephyr/zephyr.exe").display().to_string()
            )]
        );
        assert_eq!(s.artifact, Some(dir.join("zephyr/zephyr.elf")));

        // An emulated Zephyr board runs through west (`run_<emu>` from the
        // build), and a flash runner the build names is printed too.
        let m3 = descriptor(&cat, "mps2-an385-zephyr");
        std::fs::write(
            dir.join("build.ninja"),
            "build run: phony zephyr/run\nbuild run_qemu: phony zephyr/run_qemu\n",
        )
        .unwrap();
        std::fs::write(dir.join("zephyr/runners.yaml"), "flash-runner: qemu\n").unwrap();
        let s = next_steps(&p, &m3, &store_qemu, None);
        assert_eq!(
            s.commands,
            vec![
                ("run (qemu)".to_string(), "nros run demo:zephyr".to_string()),
                (
                    "or, with west".to_string(),
                    format!("west build -d {} -t run", dir.display())
                ),
            ]
        );
        // Issue 2809 — with no Zephyr tree found, the bare west line says
        // what it needs; with one, the line carries it.
        assert!(
            s.notes.iter().any(|n| n.contains("ZEPHYR_BASE")),
            "{:?}",
            s.notes
        );
        let s = next_steps(&p, &m3, &store_qemu, Some(Path::new("/z/3.7/zephyr")));
        assert_eq!(
            s.commands[1].1,
            format!(
                "ZEPHYR_BASE=/z/3.7/zephyr west build -d {} -t run",
                dir.display()
            )
        );
        assert!(
            !s.notes.iter().any(|n| n.contains("ZEPHYR_BASE")),
            "{:?}",
            s.notes
        );

        // A hardware board: no emulator target, a flash runner.
        std::fs::write(dir.join("build.ninja"), "build flash: phony zephyr/flash\n").unwrap();
        std::fs::write(dir.join("zephyr/runners.yaml"), "flash-runner: jlink\n").unwrap();
        let mut hw = m3.clone();
        hw.run = None;
        let s = next_steps(&p, &hw, &store_qemu, Some(Path::new("/z/3.7/zephyr")));
        assert_eq!(
            s.commands,
            vec![
                (
                    "flash (jlink)".to_string(),
                    "nros flash demo:zephyr".to_string()
                ),
                (
                    "or, with west".to_string(),
                    format!("ZEPHYR_BASE=/z/3.7/zephyr west flash -d {}", dir.display())
                ),
            ]
        );
        // The board's `[board.flash] runner` beats runners.yaml's default:
        // the hint names the runner `nros flash` will use (issue 3052's class).
        hw.flash = Some(nros_orchestration_ir::target_exec::FlashTable {
            method: Some("west".into()),
            runner: Some("pyocd".into()),
            ..Default::default()
        });
        let s = next_steps(&p, &hw, &store_qemu, Some(Path::new("/z/3.7/zephyr")));
        assert_eq!(s.commands[0].0, "flash (pyocd)", "{:?}", s.commands);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The FVP's descriptor says `emulator = "fvp:…"`: `nros run`, then `-t
    /// run` with the ZEPHYR_BASE it needs (issue 2809), and the licence/model
    /// caveat as a note rather than an invented command.
    #[test]
    fn the_fvp_board_prints_west_run_and_names_the_model_requirement() {
        let cat = catalog();
        let d = descriptor(&cat, "fvp-aemv8r-smp");
        let p = plan(
            "fvp-aemv8r-smp",
            Driver::West,
            BuildOutput::West {
                build_dir: Some("/ws/build/zephyr/b__fvp_west".into()),
                programs: Vec::new(),
            },
        );
        let s = next_steps(&p, &d, &store_qemu, Some(Path::new("/z/3.7/zephyr")));
        assert_eq!(s.commands[0].1, "nros run demo:fvp-aemv8r-smp");
        assert_eq!(
            s.commands[1].1,
            "ZEPHYR_BASE=/z/3.7/zephyr west build -d /ws/build/zephyr/b__fvp_west -t run"
        );
        assert!(s.notes[0].contains("arm-fvp.md"), "{:?}", s.notes);
    }

    /// W6 done-when, cmake: a host-executed board prints the binary itself;
    /// a cross board prints its runner over the cmake executable.
    #[test]
    fn a_cmake_board_prints_its_executable_or_its_runner() {
        let cat = catalog();
        let host = plan(
            "freertos-posix",
            Driver::CMake,
            BuildOutput::CMake {
                build_dir: "/ws/build/freertos-zenoh-freertos-posix/cmake".into(),
                executable: Some("posix_entry".into()),
                owned_entry: None,
            },
        );
        let s = next_steps(
            &host,
            &descriptor(&cat, "freertos-posix"),
            &store_qemu,
            None,
        );
        assert_eq!(
            s.commands,
            vec![(
                "run".to_string(),
                "/ws/build/freertos-zenoh-freertos-posix/cmake/posix_entry".to_string()
            )]
        );

        let cross = plan(
            "mps2-an385-freertos",
            Driver::CMake,
            BuildOutput::CMake {
                build_dir: "/leaf/build/mps2-an385-freertos/cmake".into(),
                executable: Some("c_talker".into()),
                owned_entry: None,
            },
        );
        let s = next_steps(
            &cross,
            &descriptor(&cat, "mps2-an385-freertos"),
            &store_qemu,
            None,
        );
        assert_eq!(
            s.commands[0].1,
            "/store/sdk/qemu/11.0/bin/qemu-system-arm -cpu cortex-m3 -machine mps2-an385 \
             -display none -icount shift=auto -semihosting-config enable=on,target=native \
             -nic user,model=lan9118 -kernel \
             /leaf/build/mps2-an385-freertos/cmake/c_talker"
        );
    }

    /// NuttX and ThreadX riscv64 carry no cargo runner: the harness's
    /// invocation, keyed on platform + triple. S32Z270 (hardware, no runner)
    /// gets a chapter pointer, never an invented command.
    #[test]
    fn boards_without_a_runner_get_the_harness_qemu_or_a_chapter() {
        let cat = catalog();
        let out = |t: &str| BuildOutput::Cargo {
            target_dir: "/t".into(),
            triple: Some(t.into()),
            profile_dir: "debug".into(),
            bin: Some("e".into()),
        };
        // phase-517 W14 — the printed command IS the shared board line (the
        // test harness's launchers assert the same against it in
        // `nros_tests::qemu`), with the program from the ladder.
        use nros_qemu_ladder::{Board, Net, board_line, threadx_riscv64_mac};
        let expected = |line: nros_qemu_ladder::Line, kernel: &str| {
            let mut words = vec![format!("/store/sdk/qemu/11.0/bin/{}", line.exe)];
            words.extend(line.argv(kernel));
            words.join(" ")
        };
        let user = Net::User { mac: None };
        let s = next_steps(
            &plan("nuttx", Driver::Cargo, out("armv7a-nuttx-eabihf")),
            &descriptor(&cat, "nuttx"),
            &store_qemu,
            None,
        );
        assert_eq!(
            s.commands[0].1,
            expected(
                board_line(Board::NuttxArmVirt, user),
                "/t/armv7a-nuttx-eabihf/debug/e"
            )
        );
        assert!(
            s.commands[0]
                .1
                .starts_with("/store/sdk/qemu/11.0/bin/qemu-system-arm -M virt -cpu cortex-a7"),
            "{:?}",
            s.commands
        );

        let s = next_steps(
            &plan(
                "nuttx-riscv",
                Driver::Cargo,
                out("riscv32imac-unknown-nuttx-elf"),
            ),
            &descriptor(&cat, "nuttx-riscv"),
            &store_qemu,
            None,
        );
        assert_eq!(
            s.commands[0].1,
            expected(
                board_line(Board::NuttxRvVirt, user),
                "/t/riscv32imac-unknown-nuttx-elf/debug/e"
            )
        );

        let s = next_steps(
            &plan(
                "threadx-riscv64",
                Driver::Cargo,
                out("riscv64gc-unknown-none-elf"),
            ),
            &descriptor(&cat, "threadx-riscv64"),
            &store_qemu,
            None,
        );
        let mac = threadx_riscv64_mac(0);
        assert_eq!(
            s.commands[0].1,
            expected(
                board_line(Board::ThreadxRiscv64, Net::User { mac: Some(&mac) }),
                "/t/riscv64gc-unknown-none-elf/debug/e"
            )
        );

        let s = next_steps(
            &plan(
                "s32z270",
                Driver::CMake,
                BuildOutput::CMake {
                    build_dir: "/b".into(),
                    executable: Some("e".into()),
                    owned_entry: None,
                },
            ),
            &descriptor(&cat, "s32z270"),
            &store_qemu,
            None,
        );
        assert!(s.commands.is_empty(), "{:?}", s.commands);
        assert!(
            s.notes[0].contains("book/src/guide/platforms/freertos.md"),
            "{:?}",
            s.notes
        );
    }

    #[test]
    fn the_artifact_follows_cargos_layout() {
        assert_eq!(cargo_profile_dir(None, &[]), "debug");
        assert_eq!(cargo_profile_dir(Some("release"), &[]), "release");
        assert_eq!(cargo_profile_dir(None, &["--release".into()]), "release");
        assert_eq!(
            cargo_profile_dir(Some("release"), &["--profile=lto".into()]),
            "lto"
        );
        // After a second `--` the args are the program's, not cargo's.
        assert_eq!(
            cargo_profile_dir(None, &["--".into(), "--release".into()]),
            "debug"
        );
        let host = BuildOutput::Cargo {
            target_dir: "/t".into(),
            triple: None,
            profile_dir: "debug".into(),
            bin: Some("linux_entry".into()),
        };
        assert_eq!(host.artifact(), Some(PathBuf::from("/t/debug/linux_entry")));
    }

    /// GitHub #7649 -- a package that builds a staticlib and no binary
    /// records the archive: `lib<name>.a`, the `[lib] name` else the package
    /// name with `-` as `_`, in cargo's layout. It has no stack-floor walk
    /// and no program to run, and the next step says how a host links it. A
    /// package with a binary is unchanged.
    #[test]
    fn a_staticlib_package_records_its_archive_and_nothing_to_run() {
        let t = tempfile::tempdir().unwrap();
        let write = |body: &str| std::fs::write(t.path().join("Cargo.toml"), body).unwrap();
        let out = || {
            cargo_output(
                "/t".into(),
                Some("x86_64-unknown-linux-gnu".into()),
                "debug".into(),
                t.path(),
            )
        };

        write("[package]\nname = \"ss-entry\"\n[lib]\ncrate-type = [\"staticlib\"]\n");
        let lib = out();
        assert_eq!(
            lib.artifact(),
            Some(PathBuf::from(
                "/t/x86_64-unknown-linux-gnu/debug/libss_entry.a"
            ))
        );
        assert_eq!(lib.stack_floor_dir(), None);
        assert_eq!(crate::cmd::run_plan::build_elf(&lib, true, None), Ok(None));
        let cat = catalog();
        let s = next_steps(
            &plan("linux", Driver::Cargo, lib),
            &descriptor(&cat, "linux"),
            &store_qemu,
            None,
        );
        assert!(s.commands.is_empty(), "{:?}", s.commands);
        assert!(
            s.notes.iter().any(|n| n.contains("nros_app_start()")),
            "{:?}",
            s.notes
        );

        write(
            "[package]\nname = \"p\"\n[lib]\nname = \"rustapp\"\ncrate-type = [\"staticlib\", \"rlib\"]\n",
        );
        assert_eq!(cargo_staticlib_name(t.path()).as_deref(), Some("rustapp"));

        write("[package]\nname = \"p\"\n[lib]\ncrate-type = [\"rlib\"]\n[[bin]]\nname = \"p\"\n");
        assert_eq!(
            out(),
            BuildOutput::Cargo {
                target_dir: "/t".into(),
                triple: Some("x86_64-unknown-linux-gnu".into()),
                profile_dir: "debug".into(),
                bin: Some("p".into()),
            }
        );
    }

    // ── --board ──

    fn cands() -> Vec<Candidate> {
        [
            ("b:linux", "linux"),
            ("b:freertos", "mps2-an385-freertos"),
            ("b:bare", "baremetal"),
            ("b:rtic", "mps2-an385-baremetal"),
            ("b:zephyr", "zephyr"),
        ]
        .into_iter()
        .map(|(q, b)| Candidate {
            qualified: q.into(),
            arg: q.into(),
            board: b.into(),
        })
        .collect()
    }

    fn pick(want: &str) -> std::result::Result<String, String> {
        let cat = catalog();
        let index = crate::orchestration::sdk_index::SdkIndex::load(
            &repo_root().join("nros-sdk-index.toml"),
        )
        .expect("index");
        let is_key = |k: &str| index.board.contains_key(k);
        select_one(&cands(), want, &|b| board_matches(&cat, b, want, &is_key))
    }

    #[test]
    fn board_selects_one_image_by_word_alias_or_setup_key() {
        // The authored word, any case.
        assert_eq!(pick("LINUX").as_deref(), Ok("b:linux"));
        // Another alias of the same descriptor (`freertos` names it too).
        assert_eq!(pick("freertos").as_deref(), Ok("b:freertos"));
        // The index key the board provisions through.
        assert_eq!(pick("mps2-an385-freertos").as_deref(), Ok("b:freertos"));
    }

    #[test]
    fn board_matching_several_images_is_refused_naming_them() {
        // `mps2-an385-baremetal` is the setup key of BOTH bare-metal images.
        let e = pick("mps2-an385-baremetal").expect_err("two images");
        assert!(e.contains("b:bare") && e.contains("b:rtic"), "{e}");
        assert!(e.contains("Name one"), "{e}");
    }

    #[test]
    fn board_matching_nothing_is_refused_listing_every_image_and_board() {
        let e = pick("threadx-linux").expect_err("no image");
        assert!(e.contains("b:zephyr — board `zephyr`"), "{e}");
        assert!(e.contains("b:linux — board `linux`"), "{e}");
    }

    #[test]
    fn board_with_images_or_all_is_refused() {
        assert!(refuse_board_with(&["linux".into()], false).is_some());
        assert!(refuse_board_with(&[], true).is_some());
        assert!(refuse_board_with(&[], false).is_none());
    }

    /// The leaf road end to end, minus the build: a single-package leaf's
    /// images are enumerated from its own `system.toml`, and the selected
    /// argument is the bare image id that road accepts.
    #[test]
    fn board_resolves_against_a_single_package_leaf() {
        let leaf = tmp("leaf");
        std::fs::write(
            leaf.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.0.0\"\n",
        )
        .unwrap();
        std::fs::write(
            leaf.join("system.toml"),
            "[system]\nname = \"demo\"\n\n[image.host]\nboard = \"linux\"\n\n\
             [image.qemu]\nboard = \"baremetal\"\n",
        )
        .unwrap();
        let root = repo_root();
        assert_eq!(
            images_for_board(&leaf, Some(&root), "mps2-an385-baremetal").expect("one"),
            "qemu"
        );
        let e = images_for_board(&leaf, Some(&root), "zephyr").expect_err("none");
        assert!(format!("{e}").contains("demo:host"), "{e}");
        let _ = std::fs::remove_dir_all(&leaf);
    }

    /// The class behind phase-517's rv-virt finding: EVERY board whose next
    /// step names a `qemu-system-*` names one the store builds (resolved to
    /// the store path), or a bare one the notes say to install from the host
    /// — never a store QEMU that does not exist, never `nros setup --tool
    /// qemu` for a target it would not provide. The store's target list is
    /// the index's, not restated here. ESP32 boards are dormant (issue 1525).
    #[test]
    fn every_printed_qemu_is_the_stores_or_named_for_host_install() {
        use crate::orchestration::qemu_bin::{self, Ctx};
        let root = repo_root();
        let index =
            crate::orchestration::sdk_index::SdkIndex::load(&root.join("nros-sdk-index.toml"))
                .expect("index");
        let targets = qemu_bin::store_targets(&index).expect("[tool.qemu.source] target list");
        let store = tmp("every-qemu");
        for t in &targets {
            let b = store.join("bin").join(format!("qemu-system-{t}"));
            std::fs::create_dir_all(b.parent().unwrap()).unwrap();
            std::fs::write(&b, "").unwrap();
        }
        let none = |_: &str| None;
        let ctx = Ctx {
            getenv: &none,
            project_prefix: None,
            pin: None,
            store_dir: Some(store.clone()),
            store_targets: Some(targets.clone()),
            stale_prefix: qemu_bin::StalePrefix::Skip,
        };
        let qemu = |e: &str| qemu_bin::locate(e, &ctx);
        let cat = catalog();
        let (mut from_store, mut from_host) = (Vec::new(), Vec::new());
        for d in cat.descriptors() {
            if matches!(d.platform, PlatformKind::Zephyr) {
                continue;
            }
            let name = d.names.first().cloned().unwrap_or_default();
            let out = BuildOutput::Cargo {
                target_dir: "/t".into(),
                triple: d
                    .target
                    .as_deref()
                    .map(|t| triple_of_build_target(t).to_string()),
                profile_dir: "debug".into(),
                bin: Some("e".into()),
            };
            let s = next_steps(&plan(&name, Driver::Cargo, out), d, &qemu, None);
            // Every word naming a QEMU, in whatever form it was printed
            // (store path, bare, or a paste-time `"$(nros locate …)"`).
            let words = s.commands.iter().flat_map(|(_, c)| c.split_whitespace());
            for first in words.filter(|w| w.contains("qemu-system-")) {
                let at = first.find("qemu-system-").unwrap();
                let exe: String = first[at..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                let arch = &exe["qemu-system-".len()..];
                if targets.iter().any(|t| t == arch) {
                    assert!(
                        Path::new(first).starts_with(&store),
                        "{name}: `{exe}` is a store target but printed as {first}"
                    );
                    from_store.push(name.clone());
                } else {
                    assert_eq!(first, exe, "{name}: a host QEMU is printed bare");
                    assert!(
                        s.notes
                            .iter()
                            .any(|n| n.contains(&format!("`{exe}` is your host's"))
                                && n.contains("apt install")
                                && !n.contains("nros setup")),
                        "{name}: `{exe}` is not in the store ({targets:?}) and no note says \
                         where it comes from: {:?}",
                        s.notes
                    );
                    from_host.push(name.clone());
                }
            }
        }
        // The sweep reached both kinds (a vacuous pass is a red).
        assert!(from_store.len() >= 3, "{from_store:?}");
        assert!(
            from_host.iter().any(|n| cat
                .descriptors()
                .iter()
                .any(|d| d.names.contains(n) && d.platform == PlatformKind::Nuttx)),
            "the rv-virt NuttX board should print a host QEMU: {from_host:?}"
        );
        let _ = std::fs::remove_dir_all(&store);
    }

    /// Every chapter a next-step note points at exists.
    #[test]
    fn every_chapter_a_note_names_exists() {
        let root = repo_root();
        for d in catalog().descriptors() {
            if let Some(c) = chapter(d) {
                assert!(root.join(c).is_file(), "{:?}: {c} does not exist", d.names);
            }
        }
    }

    /// phase-524 W4b — a Renode twin's next step is `nros run <image>`: the
    /// west build declares no `run_renode` for it, and the `renode` runner is
    /// the one thing that boots it.
    #[test]
    fn a_renode_twin_prints_nros_run() {
        let cat = catalog();
        let d = descriptor(&cat, "nucleo-f767zi-zephyr");
        let dir = tmp("renode-twin");
        std::fs::write(dir.join("build.ninja"), "build run: phony zephyr/run\n").unwrap();
        let p = plan(
            "nucleo-f767zi-zephyr",
            Driver::West,
            BuildOutput::West {
                build_dir: Some(dir.clone()),
                programs: Vec::new(),
            },
        );
        let s = next_steps(&p, &d, &store_qemu, None);
        assert_eq!(
            s.commands.first(),
            Some(&(
                "run in the Renode twin".to_string(),
                "nros run demo:nucleo-f767zi-zephyr".to_string()
            )),
            "{s:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // phase-522 W2 — `PROBE_BOOT_ROWS`, generated from the board registry.
    include!("probe_boot_rows.rs");

    /// Issue 2169 — the run command `nros build` prints for a board equals the
    /// line its chapter boots on the installed probe track. The probes prove the
    /// chapter's line runs the image, so equality carries that to the printed
    /// one, on every board with a track. Compared as option groups (`-flag
    /// value`), so QEMU's order-free options may differ in order; the kernel
    /// path and the QEMU location are the only parts left out.
    ///
    /// Both directions: every chapter `probe-run` block that boots QEMU must be
    /// a row here, so a new track cannot skip the comparison.
    ///
    /// A block that boots through `nros run` (the first chapter, phase-525 W4)
    /// is compared through the verb: the QEMU line of the run plan `nros run`
    /// resolves for the board must be the printed one too.
    #[test]
    fn every_probed_chapter_boot_line_is_the_printed_run_command() {
        // (chapter, block variant, board the chapter's image is built for),
        // generated from the board registry's `[[probe]]` tracks that carry a
        // `qemu_board` (phase-522 W2, scripts/gen-board-support.py).
        const ROWS: &[(&str, &str, &str)] = PROBE_BOOT_ROWS;
        fn groups(argv: &[String]) -> Vec<String> {
            let mut out = Vec::new();
            let mut it = argv.iter().peekable();
            while let Some(a) = it.next() {
                if a == "-kernel" {
                    it.next();
                    continue;
                }
                match it.peek() {
                    Some(v) if a.starts_with('-') && !v.starts_with('-') => {
                        out.push(format!("{a} {}", it.next().unwrap()));
                    }
                    _ => out.push(a.clone()),
                }
            }
            out.sort();
            out
        }
        let root = repo_root();
        let cat = catalog();
        let block = regex_lite_blocks;
        let mut seen = Vec::new();
        // Book-relative paths (phase-532 and phase-537 W1 moved the chapters out of
        // `getting-started/`); ROWS names each by its file name.
        for path in [
            "tutorial/run-a-talker.md",
            // phase-537 W4: the boards' starters carry the runs their
            // platform pages carried.
            "starters/mps2-an385-bare-metal.md",
            "starters/mps2-an385-freertos.md",
            "starters/nuttx-arm.md",
            "starters/nuttx-riscv.md",
            "starters/threadx-riscv64.md",
            "starters/nucleo-f767zi.md",
            // Issue 2646: the own-library page boots its Eigen talker the same way.
            "guide/build/bring-your-own-cpp-library.md",
        ] {
            let chapter = path.rsplit('/').next().unwrap();
            let text = std::fs::read_to_string(root.join("book/src").join(path))
                .unwrap_or_else(|e| panic!("chapter {path}: {e}"));
            for (info, body) in block(&text) {
                let boots_qemu = body.contains("qemu-system") || body.contains("QEMU_SYSTEM_");
                // phase-525 W4 — a chapter that boots through the verb has no
                // QEMU line of its own: `nros run` is the line.
                let runs_verb = body.lines().any(|l| l.trim_start().starts_with("nros run"));
                if !info.contains("probe-run") || !(boots_qemu || runs_verb) {
                    continue;
                }
                let variant = info
                    .split_whitespace()
                    .find_map(|w| w.strip_prefix("variant="))
                    .unwrap_or("");
                seen.push((chapter, variant.to_string()));
                // A QEMU block with no row is also refused statically, before
                // anything compiles, by `check-board-registry` (phase-522 W3):
                // the rows are the registry's `[[probe]]` tracks.
                // `variant=a,b` runs in each listed track, and a block with no
                // `variant=` in every track of its chapter (extract-book-
                // steps.py); any matching row carries its board.
                let Some((_, _, board)) = ROWS.iter().find(|(c, v, _)| {
                    *c == chapter && (variant.is_empty() || variant.split(',').any(|w| w == *v))
                }) else {
                    // `nros run` on a board that boots no QEMU (the ThreadX
                    // Linux simulator, native_sim) has no row and no line to
                    // compare; only a literal QEMU line must have one.
                    if !boots_qemu {
                        seen.pop();
                        continue;
                    }
                    panic!(
                        "{chapter} `{info}` boots QEMU and no `[[probe]]` track in \
                         packages/boards/board-support.toml carries its `qemu_board`"
                    );
                };
                let d = descriptor(&cat, board);
                // phase-524 W4b — a Renode twin has no emulator line of its
                // own (the runner writes Renode's script from the board's
                // wiring), so the printed command IS `nros run`, the line the
                // chapter boots.
                let renode = d
                    .run
                    .as_ref()
                    .and_then(|r| r.emulator_parts())
                    .is_some_and(|(k, _)| k == "renode");
                if runs_verb && renode {
                    let p = plan(
                        board,
                        Driver::West,
                        BuildOutput::West {
                            build_dir: Some("/ws/build/demo_west".into()),
                            programs: Vec::new(),
                        },
                    );
                    let s = next_steps(&p, &d, &store_qemu, None);
                    let (_, printed) = s
                        .commands
                        .iter()
                        .find(|(l, _)| l.starts_with("run"))
                        .unwrap_or_else(|| panic!("{board}: no printed run command: {s:?}"));
                    assert!(
                        printed.starts_with("nros run "),
                        "{chapter} `{info}` boots `nros run` and `nros build` prints \
                         `{printed}` for {board}"
                    );
                    continue;
                }
                let book: Vec<String> = if runs_verb {
                    // The line `nros run` boots: the run plan it resolves for
                    // this board, rendered by the one QEMU renderer the qemu
                    // runner executes. So the verb, the printed next step and
                    // the chapter are one line.
                    let out = BuildOutput::Cargo {
                        target_dir: "/ws/target".into(),
                        triple: d.target.clone(),
                        profile_dir: "debug".into(),
                        bin: Some("app".into()),
                    };
                    let rp = crate::cmd::run_plan::resolve(
                        nros_extension::plan::Verb::Run,
                        crate::cmd::run_plan::Inputs {
                            image: "demo:img",
                            board,
                            descriptor: &d,
                            output: Some(&out),
                            tables: &crate::cmd::run_plan::ImageTables::default(),
                            bench: &crate::cmd::run_plan::Bench::default(),
                            invocation: &crate::cmd::run_plan::Invocation::default(),
                            exec: None,
                        },
                    )
                    .unwrap_or_else(|e| {
                        panic!("{chapter}: `nros run` resolves no plan for {board}: {e:?}")
                    });
                    crate::cmd::run_plan::qemu_line(&rp)
                        .unwrap_or_else(|e| {
                            panic!("{chapter}: {board}'s run plan has no QEMU line: {e}")
                        })
                        .argv("K")
                } else {
                    // The executable is `"$(nros sdk-path qemu)/bin/qemu-system-…"`
                    // or `"$QEMU_SYSTEM_…"`: skip through the word naming it.
                    body.replace("\\\n", " ")
                        .split_whitespace()
                        .skip_while(|w| !w.contains("qemu-system") && !w.contains("QEMU_SYSTEM"))
                        .skip(1)
                        .map(str::to_string)
                        .collect()
                };
                let p = plan(
                    board,
                    Driver::Cargo,
                    BuildOutput::Cargo {
                        target_dir: "/ws/target".into(),
                        triple: d.target.clone(),
                        profile_dir: "debug".into(),
                        bin: Some("app".into()),
                    },
                );
                let s = next_steps(&p, &d, &store_qemu, None);
                let (_, printed) = s
                    .commands
                    .iter()
                    .find(|(l, _)| l.starts_with("run"))
                    .unwrap_or_else(|| panic!("{board}: no printed run command: {s:?}"));
                let printed: Vec<String> = printed
                    .split_whitespace()
                    .skip(1)
                    .map(str::to_string)
                    .collect();
                assert_eq!(
                    groups(&printed),
                    groups(&book),
                    "{chapter} `{info}` boots a different line than `nros build` prints for {board}"
                );
            }
        }
        for (c, v, _) in ROWS {
            assert!(
                seen.iter().any(|(sc, sv)| {
                    sc == c && (sv.is_empty() || sv.split(',').any(|w| w == *v))
                }),
                "row ({c}, {v}) names no probe-run QEMU block"
            );
        }
    }

    /// The fenced blocks of a Markdown text: (info string, body).
    fn regex_lite_blocks(text: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut lines = text.lines();
        while let Some(l) = lines.next() {
            let Some(info) = l.strip_prefix("```") else {
                continue;
            };
            let mut body = String::new();
            for b in lines.by_ref() {
                if b.starts_with("```") {
                    break;
                }
                body.push_str(b);
                body.push('\n');
            }
            out.push((info.to_string(), body));
        }
        out
    }
}
