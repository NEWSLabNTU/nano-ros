//! The `west` runner's two questions.
//!
//! - *run* (shared with the `fvp` runner): which `west build -t <target>`
//!   boots a finished Zephyr build on a given emulator. A board's
//!   `board.cmake` declares the emulators it supports, and the build emits one
//!   `run_<emulator>` ninja target per emulator (plus `run`, which aliases the
//!   board's default). This crate reads them from the build's own
//!   `build.ninja`.
//! - *flash*: which Zephyr runner `west flash` uses. The same `board.cmake`
//!   configures the flash runners, and the build writes them, with the
//!   board's default, to `zephyr/runners.yaml`. This crate reads that file.
//!
//! Zephyr owns both answers; this crate never restates a board's list.

use std::path::{Path, PathBuf};

use nros_extension::plan::RunPlan;

/// The `run_<emulator>` targets a finished west build declares, in the order
/// `build.ninja` lists them. `None` when the build dir has no `build.ninja`
/// (never configured).
#[must_use]
pub fn run_targets(build_dir: &Path) -> Option<Vec<String>> {
    let ninja = std::fs::read_to_string(build_dir.join("build.ninja")).ok()?;
    let mut out: Vec<String> = Vec::new();
    for emu in ninja
        .lines()
        .filter_map(|l| l.strip_prefix("build run_"))
        .filter_map(|r| r.split(':').next())
    {
        if !out.iter().any(|e| e == emu) {
            out.push(emu.to_string());
        }
    }
    Some(out)
}

/// The `-t` target that boots `emulator` (Zephyr's own name for it, such as
/// `qemu`, `renode` or `armfvp`), given what the build declares.
///
/// # Errors
///
/// The build declares run targets and none is for `emulator`: a message
/// naming the ones it has.
pub fn target_for(emulator: &str, declared: Option<&[String]>) -> Result<String, String> {
    match declared {
        // Not configured yet: `west build -t run` configures it, and Zephyr's
        // default emulator for the board is the only one we can name.
        None => Ok("run".to_string()),
        Some([]) => Err(
            "the west build declares no `run_<emulator>` target: the board's own Zephyr \
             definition names no emulator, so west cannot boot it"
                .to_string(),
        ),
        Some(list) if list.iter().any(|e| e == emulator) => Ok(format!("run_{emulator}")),
        Some(list) => Err(format!(
            "the west build declares run targets for {} and none for `{emulator}`",
            list.join(", ")
        )),
    }
}

/// The plan's build directory, which every west-driven runner needs.
///
/// # Errors
///
/// The plan carries none.
pub fn build_dir(plan: &RunPlan) -> Result<PathBuf, String> {
    plan.build_dir.clone().ok_or_else(|| {
        "the plan carries no `build_dir`; this runner boots a west build directory".to_string()
    })
}

/// `west`, from the plan's tools when nros resolved one, else the `west` of
/// the environment the Zephyr workspace was set up in (west is that
/// workspace's own tool, as it is for every `west build` the build road ran).
#[must_use]
pub fn west_program(plan: &RunPlan) -> PathBuf {
    plan.tools
        .get("west")
        .cloned()
        .unwrap_or_else(|| PathBuf::from("west"))
}

/// The Zephyr tree `west` is pointed at: the plan's `args.zephyr_base`, the
/// one the image's build was configured against (`nros run` reads it from the
/// build's CMake cache), so west loads that workspace's `build` and `flash`
/// commands from any directory. `None`: the plan names none, and west keeps
/// finding its workspace the way it would for the user (an exported
/// `ZEPHYR_BASE`, or a working directory inside one).
#[must_use]
pub fn zephyr_base(plan: &RunPlan) -> Option<PathBuf> {
    plan.args
        .get("zephyr_base")
        .filter(|b| !b.is_empty())
        .map(PathBuf::from)
}

/// `west` ([`west_program`]) with the plan's [`zephyr_base`] in its
/// environment, above any inherited one.
#[must_use]
pub fn west_command(plan: &RunPlan) -> std::process::Command {
    let mut cmd = std::process::Command::new(west_program(plan));
    if let Some(base) = zephyr_base(plan) {
        cmd.env("ZEPHYR_BASE", base);
    }
    cmd
}

/// The `west build -d <dir> -t <target>` argument vector, without `west`.
#[must_use]
pub fn run_argv(build_dir: &Path, target: &str) -> Vec<String> {
    vec![
        "build".to_string(),
        "-d".to_string(),
        build_dir.display().to_string(),
        "-t".to_string(),
        target.to_string(),
    ]
}

/// Refuse arguments after `--`: `west build -- <args>` hands them to CMake
/// and reconfigures the build, and an emulator run target has no way to pass
/// arguments to the image.
///
/// # Errors
///
/// The plan carries passthrough arguments.
pub fn no_passthrough(plan: &RunPlan) -> Result<(), String> {
    if plan.passthrough.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "arguments after `--` ({}) cannot reach an image booted by a west run target; \
             `west build -- <args>` would hand them to CMake instead",
            plan.passthrough.join(" ")
        ))
    }
}

/// What a finished west build's `zephyr/runners.yaml` says about flashing:
/// the runners the board's `board.cmake` configured, and the one `west flash`
/// uses when `--runner` is not given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlashRunners {
    /// `runners:`, in file order.
    pub runners: Vec<String>,
    /// `flash-runner:`.
    pub default: Option<String>,
}

/// Read the top-level `runners:` list and `flash-runner:` key of a
/// `runners.yaml`. Zephyr writes this file itself (`runners_yaml.py`) in a
/// fixed, flat shape, so only those two top-level keys are read; everything
/// nested (`config:`, `args:`) is skipped.
#[must_use]
pub fn parse_runners_yaml(text: &str) -> FlashRunners {
    let mut out = FlashRunners::default();
    let mut in_runners = false;
    for line in text.lines() {
        let l = line.split('#').next().unwrap_or("").trim_end();
        if l.trim().is_empty() {
            continue;
        }
        let top = !l.starts_with([' ', '\t', '-']);
        if top {
            in_runners = false;
            if let Some((k, v)) = l.split_once(':') {
                let v = v.trim().trim_matches(['"', '\'']);
                match k.trim() {
                    "runners" => in_runners = true,
                    "flash-runner" if !v.is_empty() => out.default = Some(v.to_string()),
                    _ => {}
                }
            }
        } else if in_runners {
            if let Some(item) = l.trim_start().strip_prefix('-') {
                let item = item.trim().trim_matches(['"', '\'']);
                if !item.is_empty() {
                    out.runners.push(item.to_string());
                }
            }
        }
    }
    out
}

/// The flash runners of the build in `build_dir` (`zephyr/runners.yaml`).
///
/// # Errors
///
/// The file is absent (the build never finished), or unreadable.
pub fn flash_runners(build_dir: &Path) -> Result<FlashRunners, String> {
    let path = build_dir.join("zephyr").join("runners.yaml");
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "{}: {e}. `west flash` needs a finished build, which writes it; build the image first",
            path.display()
        )
    })?;
    Ok(parse_runners_yaml(&text))
}

/// The Zephyr runner `west flash` is given: the plan's `args.runner`
/// (`nros flash --runner`) when the build configured it, else the board's
/// `flash-runner`. Passing it explicitly, rather than leaving west to read the
/// same file, keeps the choice visible in the command line nros prints.
///
/// # Errors
///
/// A requested runner the board did not configure, or a board with no
/// default and no request; both name the runners it has.
pub fn flash_runner(requested: Option<&str>, yaml: &FlashRunners) -> Result<String, String> {
    let have = || {
        if yaml.runners.is_empty() {
            "none".to_string()
        } else {
            yaml.runners.join(", ")
        }
    };
    match (requested, &yaml.default) {
        (Some(r), _) if yaml.runners.iter().any(|x| x == r) => Ok(r.to_string()),
        (Some(r), _) => Err(format!(
            "flash runner `{r}` (from `--runner` or the flash table's `runner`): the board's \
             Zephyr definition configures {} for this build (zephyr/runners.yaml)",
            have()
        )),
        (None, Some(d)) => Ok(d.clone()),
        (None, None) => Err(format!(
            "the build's zephyr/runners.yaml names no `flash-runner`; pass `--runner` (configured: \
             {})",
            have()
        )),
    }
}

/// The `west flash -d <dir> -r <runner> [-- <args>]` argument vector, without
/// `west`. Arguments after `--` go to the Zephyr runner itself (west drops
/// the `--` before handing them over).
#[must_use]
pub fn flash_argv(build_dir: &Path, runner: &str, passthrough: &[String]) -> Vec<String> {
    let mut v = vec![
        "flash".to_string(),
        "-d".to_string(),
        build_dir.display().to_string(),
        "-r".to_string(),
        runner.to_string(),
    ];
    if !passthrough.is_empty() {
        v.push("--".to_string());
        v.extend(passthrough.iter().cloned());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNNERS_YAML: &str = "\
# Available runners configured by board.cmake.
runners:
- openocd
- jlink
- stm32cubeprogrammer

# Default flash runner if --runner is not given.
flash-runner: openocd

# Default debug runner if --runner is not given.
debug-runner: openocd

config:
  board_dir: /z/boards/st/nucleo_f767zi
  elf_file: zephyr.elf

args:
  openocd:
    - --cmd-load
    - flash write_image erase
  jlink:
    - --dt-flash=y
";

    #[test]
    fn runners_yaml_gives_the_list_and_the_default() {
        let y = parse_runners_yaml(RUNNERS_YAML);
        assert_eq!(y.runners, ["openocd", "jlink", "stm32cubeprogrammer"]);
        assert_eq!(y.default.as_deref(), Some("openocd"));
        assert_eq!(parse_runners_yaml("runners: []\n"), FlashRunners::default());
    }

    #[test]
    fn the_flash_runner_is_the_request_or_the_boards_default() {
        let y = parse_runners_yaml(RUNNERS_YAML);
        assert_eq!(flash_runner(None, &y).unwrap(), "openocd");
        assert_eq!(flash_runner(Some("jlink"), &y).unwrap(), "jlink");
        let e = flash_runner(Some("pyocd"), &y).unwrap_err();
        assert!(e.contains("pyocd") && e.contains("openocd, jlink"), "{e}");
        let none = FlashRunners {
            runners: vec!["uf2".into()],
            default: None,
        };
        assert!(flash_runner(None, &none).unwrap_err().contains("--runner"));
    }

    #[test]
    fn flash_reads_runners_yaml_from_the_build() {
        let dir = std::env::temp_dir().join(format!("nros-runner-west-fl-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("zephyr")).unwrap();
        assert!(flash_runners(&dir).unwrap_err().contains("build the image"));
        std::fs::write(dir.join("zephyr/runners.yaml"), RUNNERS_YAML).unwrap();
        assert_eq!(
            flash_runners(&dir).unwrap().default.as_deref(),
            Some("openocd")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_flash_argv_passes_arguments_to_the_zephyr_runner() {
        assert_eq!(
            flash_argv(Path::new("/b"), "openocd", &[]),
            ["flash", "-d", "/b", "-r", "openocd"]
        );
        assert_eq!(
            flash_argv(Path::new("/b"), "jlink", &["--speed".into(), "4000".into()]),
            ["flash", "-d", "/b", "-r", "jlink", "--", "--speed", "4000"]
        );
    }

    #[test]
    fn run_targets_come_from_the_build_ninja() {
        let dir = std::env::temp_dir().join(format!("nros-runner-west-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(run_targets(&dir), None);
        std::fs::write(
            dir.join("build.ninja"),
            "build run: phony run_qemu\nbuild run_qemu: CUSTOM_COMMAND x\n\
             build run_renode: CUSTOM_COMMAND y\nbuild run_qemu: phony\n",
        )
        .unwrap();
        assert_eq!(
            run_targets(&dir).unwrap(),
            vec!["qemu".to_string(), "renode".to_string()]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_target_is_the_emulators_own_or_a_refusal_naming_what_exists() {
        let l = vec!["qemu".to_string(), "renode".to_string()];
        assert_eq!(target_for("renode", Some(&l)).unwrap(), "run_renode");
        assert_eq!(target_for("qemu", None).unwrap(), "run");
        let e = target_for("bochs", Some(&l)).unwrap_err();
        assert!(e.contains("qemu, renode") && e.contains("bochs"), "{e}");
        assert!(target_for("qemu", Some(&[])).is_err());
    }

    /// Issue 2353 -- west is pointed at the Zephyr tree the plan carries
    /// (the one the build was configured against), above an inherited
    /// `ZEPHYR_BASE`, so the run works from a workspace outside any west
    /// workspace. A plan that carries none leaves west's own lookup alone.
    #[test]
    fn west_takes_the_zephyr_tree_from_the_plan() {
        let mut plan = RunPlan::from_json(
            r#"{"image":"i","verb":"run","runner":{"package":"nros_runner_west","name":"west"},
            "target":{"emulator":"qemu:mps2-an385"},"console":{"kind":"stdio"},
            "args":{"zephyr_base":"/zws/zephyr"}}"#,
        )
        .unwrap();
        assert_eq!(zephyr_base(&plan), Some(PathBuf::from("/zws/zephyr")));
        let cmd = west_command(&plan);
        assert_eq!(cmd.get_program(), "west");
        let env: Vec<_> = cmd.get_envs().collect();
        assert_eq!(
            env,
            [(
                std::ffi::OsStr::new("ZEPHYR_BASE"),
                Some(std::ffi::OsStr::new("/zws/zephyr"))
            )]
        );

        plan.args.clear();
        assert_eq!(zephyr_base(&plan), None);
        assert_eq!(west_command(&plan).get_envs().count(), 0);
    }

    #[test]
    fn the_argv_is_build_dir_and_target() {
        assert_eq!(
            run_argv(Path::new("/b"), "run_qemu"),
            ["build", "-d", "/b", "-t", "run_qemu"]
        );
    }
}
