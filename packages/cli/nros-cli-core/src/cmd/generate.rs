//! `nros generate <lang>` — message bindings codegen.
//!
//! Phase 111.A.5. Wraps the existing `cargo_nano_ros` library API so the
//! canonical `nros` command reuses the same codegen implementation.

use cargo_nano_ros::{
    GenerateCStandaloneConfig, GenerateConfig, generate_c_from_package_xml,
    generate_cpp_from_package_xml, generate_from_package_xml, parse_rename,
};
use clap::{Args as ClapArgs, ValueEnum};
use eyre::Result;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use crate::abi_guard::{self, Verb};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Lang {
    Rust,
    C,
    Cpp,
    /// Generate Rust + C + C++ in one shot
    All,
}

#[derive(Debug, ClapArgs)]
pub struct Args {
    /// Target language
    #[arg(value_enum)]
    pub lang: Lang,

    /// Path to `package.xml`
    #[arg(long, default_value = "package.xml")]
    pub manifest: PathBuf,

    /// Output directory for generated bindings
    #[arg(long, short = 'o', default_value = "generated")]
    pub output: PathBuf,

    /// ROS 2 edition (`humble` | `iron` | `jazzy`)
    #[arg(long, default_value = rosidl_codegen::DEFAULT_ROS_EDITION)]
    pub ros_edition: String,

    /// Explicit per-field capacity config (`nros-codegen.toml`).
    ///
    /// Wins over any file discovered by walking up from the manifest dir.
    // The capacity config format is RFC-0033.
    #[arg(long)]
    pub codegen_config: Option<PathBuf>,

    /// Overwrite existing bindings
    #[arg(long)]
    pub force: bool,

    /// Verbose output
    #[arg(short, long)]
    pub verbose: bool,

    /// Generate `.cargo/config.toml` with `[patch.crates-io]` entries
    /// (Rust only)
    #[arg(long, alias = "config")]
    pub generate_config: bool,

    /// Path to nros crates directory for generated Cargo config patches
    /// (Rust only)
    #[arg(long, conflicts_with = "nano_ros_git")]
    pub nano_ros_path: Option<PathBuf>,

    /// Use nros git repository for generated Cargo config patches
    /// (Rust only)
    #[arg(long, conflicts_with = "nano_ros_path")]
    pub nano_ros_git: bool,

    /// Rename a generated package: --rename old_pkg=new_crate_name
    /// (Rust only)
    #[arg(long, value_parser = parse_rename)]
    pub rename: Vec<(String, String)>,

    /// Deprecated, no-op: accepted for backwards compatibility.
    ///
    /// Generated msg crates are RMW-agnostic; the `<pkg>/cyclonedds` Cargo
    /// feature is not emitted. Use `nros codegen cyclonedds-descriptors` for
    /// host-side descriptor C emit.
    // Phase 212.K.7.1 deprecated this; it is accepted for compatibility with
    // the K.5 invocation sites.
    #[arg(long, hide = true)]
    pub no_cyclonedds: bool,

    /// Deprecated, no-op — see `--no-cyclonedds`.
    // Phase 212.K.7.1.
    #[arg(long, hide = true)]
    pub cyclonedds_idlc: Option<PathBuf>,
}

#[derive(Debug, ClapArgs)]
pub struct RustArgs {
    /// Path to `package.xml`
    #[arg(long, default_value = "package.xml")]
    pub manifest: PathBuf,

    /// Output directory for generated bindings
    #[arg(long, short = 'o', default_value = "generated")]
    pub output: PathBuf,

    /// ROS 2 edition (`humble` | `iron` | `jazzy`)
    #[arg(long, default_value = rosidl_codegen::DEFAULT_ROS_EDITION)]
    pub ros_edition: String,

    /// Explicit per-field capacity config (`nros-codegen.toml`).
    ///
    /// Wins over any file discovered by walking up from the manifest dir.
    // The capacity config format is RFC-0033.
    #[arg(long)]
    pub codegen_config: Option<PathBuf>,

    /// Overwrite existing bindings
    #[arg(long)]
    pub force: bool,

    /// Verbose output
    #[arg(short, long)]
    pub verbose: bool,

    /// Generate `.cargo/config.toml` with `[patch.crates-io]` entries
    #[arg(long, alias = "config")]
    pub generate_config: bool,

    /// Path to nros crates directory for generated Cargo config patches
    #[arg(long, conflicts_with = "nano_ros_git")]
    pub nano_ros_path: Option<PathBuf>,

    /// Use nros git repository for generated Cargo config patches
    #[arg(long, conflicts_with = "nano_ros_path")]
    pub nano_ros_git: bool,

    /// Rename a generated package: --rename old_pkg=new_crate_name
    #[arg(long, value_parser = parse_rename)]
    pub rename: Vec<(String, String)>,

    /// Deprecated, no-op — see `Args::no_cyclonedds`.
    // Phase 212.K.7.1.
    #[arg(long, hide = true)]
    pub no_cyclonedds: bool,

    /// Deprecated, no-op — see `Args::cyclonedds_idlc`.
    // Phase 212.K.7.1.
    #[arg(long, hide = true)]
    pub cyclonedds_idlc: Option<PathBuf>,
}

pub fn run(args: Args) -> Result<()> {
    // Phase 218.E — ABI version guard. The manifest path roots the
    // consumer workspace; the guard walks up looking for Cargo.lock.
    let verb = match args.lang {
        Lang::Rust => Verb::GenerateRust,
        Lang::C => Verb::GenerateC,
        Lang::Cpp => Verb::GenerateCpp,
        Lang::All => Verb::GenerateRust,
    };
    abi_guard::check_workspace(&args.manifest, verb)?;

    // phase-469 / RFC-0091 §3 — the per-language work is a match over the ONE
    // enumeration, reached through `Lang::languages`. It was a match over this
    // CLI enum, which RE-SPELLS `Rust`/`C`/`Cpp`, so a fourth `Language` was
    // invisible here: `all` would have skipped it in silence. Now it is a
    // compile error until someone says what `nros generate` does with it.
    for &language in args.lang.languages() {
        match language {
            nros_lang::Language::Rust => generate_rust(&args)?,
            nros_lang::Language::C => generate_c(&args)?,
            // issue 1512 — an explicit `cpp` is wired now: a cargo-rooted C++
            // image has no CMake to run
            // `nano_ros_generate_interfaces(LANGUAGE CPP)`. `all` still skips
            // it, as it always has — C and C++ would share one
            // `<out>/<pkg>/msg/` tree, a combined layout nobody has asked for.
            nros_lang::Language::Cpp if matches!(args.lang, Lang::All) => {}
            nros_lang::Language::Cpp => generate_cpp(&args)?,
        }
    }
    Ok(())
}

impl Lang {
    /// The languages this CLI value selects. `All` is an affordance OVER the
    /// enumeration (RFC-0091 §3), not a language, so it is `Language::ALL` —
    /// derived, never a hand list that a new variant could miss.
    fn languages(self) -> &'static [nros_lang::Language] {
        match self {
            Lang::Rust => &[nros_lang::Language::Rust],
            Lang::C => &[nros_lang::Language::C],
            Lang::Cpp => &[nros_lang::Language::Cpp],
            Lang::All => &nros_lang::Language::ALL,
        }
    }
}

pub fn run_rust(args: RustArgs) -> Result<()> {
    // Phase 218.E — ABI version guard.
    abi_guard::check_workspace(&args.manifest, Verb::GenerateRust)?;
    // Phase 212.K.7.1 — `--no-cyclonedds` / `--cyclonedds-idlc` are
    // accepted-but-no-op flags; the per-msg-crate cyclonedds emit has
    // been removed. Drain the values so unused-warning silence isn't
    // load-bearing.
    let _ = (args.no_cyclonedds, args.cyclonedds_idlc);
    let interface_search_path = manifest_search_path(&args.manifest);
    generate_rust_from_config(GenerateConfig {
        manifest_path: args.manifest,
        output_dir: args.output,
        generate_config: args.generate_config,
        nano_ros_path: args.nano_ros_path,
        nano_ros_git: args.nano_ros_git,
        force: args.force,
        verbose: args.verbose,
        ros_edition: args.ros_edition,
        interface_search_path,
        renames: args.rename.into_iter().collect(),
        codegen_config: args.codegen_config,
    })
}

fn generate_rust(args: &Args) -> Result<()> {
    // Phase 212.K.7.1 — see `run_rust`.
    let _ = (args.no_cyclonedds, &args.cyclonedds_idlc);
    generate_rust_from_config(GenerateConfig {
        manifest_path: args.manifest.clone(),
        output_dir: args.output.clone(),
        generate_config: args.generate_config,
        nano_ros_path: args.nano_ros_path.clone(),
        nano_ros_git: args.nano_ros_git,
        force: args.force,
        verbose: args.verbose,
        ros_edition: args.ros_edition.clone(),
        renames: args.rename.clone().into_iter().collect::<HashMap<_, _>>(),
        codegen_config: args.codegen_config.clone(),
        interface_search_path: manifest_search_path(&args.manifest),
    })
}

fn generate_rust_from_config(cfg: GenerateConfig) -> Result<()> {
    generate_from_package_xml(cfg)
}

fn generate_c(args: &Args) -> Result<()> {
    generate_c_from_package_xml(standalone_config(args))
}

fn generate_cpp(args: &Args) -> Result<()> {
    generate_cpp_from_package_xml(standalone_config(args))
}

/// The C and C++ standalone front doors take one config, built one way.
fn standalone_config(args: &Args) -> GenerateCStandaloneConfig {
    GenerateCStandaloneConfig {
        manifest_path: args.manifest.clone(),
        output_dir: args.output.clone(),
        force: args.force,
        verbose: args.verbose,
        ros_edition: args.ros_edition.clone(),
        codegen_config: args.codegen_config.clone(),
        interface_search_path: manifest_search_path(&args.manifest),
    }
}

/// The interface search path a direct `nros generate` resolves the manifest's
/// dependencies through: the one `nros configure` computes for the manifest's
/// workspace (the nearest enclosing workspace, else the package itself), so a
/// dependency under a `nros.toml` `package_paths` root or an underlay resolves
/// here exactly as in a build (#6454). One derivation,
/// [`crate::cmd::configure::interface_search_path_for`], not a second
/// spelling. `None` when there is no root and nothing exported, which reads
/// the environment as before.
fn manifest_search_path(manifest: &Path) -> Option<String> {
    let manifest = std::fs::canonicalize(manifest).ok()?;
    let pkg_dir = manifest.parent()?;
    let ws = crate::cmd::new_workspace::enclosing_workspace(pkg_dir)
        .unwrap_or_else(|| pkg_dir.to_path_buf());
    crate::cmd::configure::interface_search_path_for(&ws, &[])
        .map(|p| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod search_path_tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        args: Args,
    }

    fn args(argv: &[&str]) -> Args {
        Cli::parse_from(std::iter::once("nros-generate").chain(argv.iter().copied())).args
    }

    fn write(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn package_xml(name: &str, deps: &[&str], interface: bool) -> String {
        let deps: String = deps
            .iter()
            .map(|d| format!("  <depend>{d}</depend>\n"))
            .collect();
        let group = if interface {
            "  <member_of_group>rosidl_interface_packages</member_of_group>\n"
        } else {
            ""
        };
        format!(
            "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>{name}</name>\n  \
             <version>0.0.0</version>\n  <description>t</description>\n  \
             <maintainer email=\"t@t\">t</maintainer>\n  <license>MIT</license>\n{deps}{group}\
             </package>\n"
        )
    }

    /// A workspace whose node depends on a message package that lives ONLY
    /// under a `nros.toml` `package_paths` root (not in `src/`, not in any
    /// underlay), as L4's Autoware packages under `external/` do.
    fn workspace() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        write(
            &ws.join("nros.toml"),
            "[workspace]\npackage_paths = [\"src\", \"external\"]\n",
        );
        write(
            &ws.join("external/w6454_msgs/package.xml"),
            &package_xml("w6454_msgs", &[], true),
        );
        write(&ws.join("external/w6454_msgs/msg/Thing.msg"), "int32 x\n");
        write(
            &ws.join("src/w6454_node/package.xml"),
            &package_xml("w6454_node", &["w6454_msgs"], false),
        );
        tmp
    }

    /// #6454 -- `nros generate cpp|c|rust --manifest` resolves a dependency
    /// through the workspace's `package_paths`, as a build does.
    #[test]
    fn a_dependency_under_a_package_paths_root_is_generated() {
        let tmp = workspace();
        let manifest = tmp.path().join("src/w6454_node/package.xml");
        let m = manifest.to_str().unwrap();
        type Door = fn(&Args) -> Result<()>;
        let doors: [(&str, Door); 2] = [("cpp", generate_cpp), ("c", generate_c)];
        for (lang, generate) in doors {
            let out = tmp.path().join(format!("out-{lang}"));
            let a = args(&[
                lang,
                "--manifest",
                m,
                "-o",
                out.to_str().unwrap(),
                "--force",
            ]);
            generate(&a).unwrap_or_else(|e| panic!("generate {lang}: {e:#}"));
            assert!(
                out.join("w6454_msgs").is_dir(),
                "{lang}: the package_paths dependency is generated; got {:?}",
                std::fs::read_dir(&out)
                    .map(|d| d.flatten().map(|e| e.file_name()).collect::<Vec<_>>())
            );
        }
        let out = tmp.path().join("out-rust");
        let a = args(&[
            "rust",
            "--manifest",
            m,
            "-o",
            out.to_str().unwrap(),
            "--force",
        ]);
        generate_rust(&a).unwrap_or_else(|e| panic!("generate rust: {e:#}"));
        assert!(
            out.join("w6454_msgs").is_dir(),
            "rust: the package_paths dependency is generated"
        );
    }

    /// The list is the one `nros configure` computes for the manifest's
    /// workspace, not a second derivation.
    #[test]
    fn the_search_path_is_the_workspaces() {
        let tmp = workspace();
        let manifest = tmp.path().join("src/w6454_node/package.xml");
        let ws = std::fs::canonicalize(tmp.path()).unwrap();
        assert_eq!(
            manifest_search_path(&manifest),
            crate::cmd::configure::interface_search_path_for(&ws, &[])
                .map(|p| p.to_string_lossy().into_owned()),
        );
        let got = manifest_search_path(&manifest).unwrap();
        assert!(
            got.contains(&ws.join("external").display().to_string()),
            "{got}"
        );
    }
}
