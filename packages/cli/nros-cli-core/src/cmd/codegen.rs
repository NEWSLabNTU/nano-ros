//! `nros codegen` — build-tool-facing C/C++ binding generation.
//!
//! Phase 195.A: folds the former standalone `nros-codegen` binary
//! (`nros-codegen-c`) into the canonical `nros` CLI. Same engine
//! (`cargo_nano_ros`), same call shape, so the cmake / build.rs consumers
//! only change the program name (`nros-codegen …` → `nros codegen …`):
//!
//!   nros codegen --args-file <path> [--language c|cpp] [--verbose]
//!   nros codegen resolve-deps --package-xml <path> --output-cmake <path> [--verbose]
//!
//! Distinct from `nros generate` (the user-facing, `package.xml`-driven surface):
//! this is the JSON-`--args-file` contract the build system already speaks.

use clap::{Args as ClapArgs, Subcommand};
use eyre::{Result, WrapErr, bail, eyre};
use std::path::PathBuf;

use crate::{
    abi_guard::{self, Verb},
    codegen::entry as entry_codegen,
};

#[derive(Debug, ClapArgs)]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<Sub>,

    /// Path to the JSON arguments file (default generate mode)
    #[arg(long)]
    pub args_file: Option<PathBuf>,

    /// Target language: "c" (default) or "cpp"
    #[arg(long, default_value = "c")]
    pub language: String,

    /// Verbose output
    #[arg(long)]
    pub verbose: bool,

    /// Generate nothing; write the args file's current ament fingerprint here.
    ///
    /// The file is written only when the fingerprint changed, and a line is
    /// printed when the generated output's record (`nros-generated.toml`)
    /// disagrees with it. The cmake generators list the file as a codegen
    /// input.
    // RFC-0104 D5.
    #[arg(long, requires = "args_file")]
    pub ament_witness: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum Sub {
    /// Generate Rust message bindings from `package.xml`.
    Rust(super::generate::RustArgs),

    /// Bake a bringup's `system.toml` and launch file into the compile-time C
    /// config and component registration glue an RTOS adapter consumes.
    System(super::codegen_system::Args),

    /// Resolve interface dependencies from package.xml → a CMake script
    ResolveDeps {
        /// Path to package.xml
        #[arg(long)]
        package_xml: PathBuf,

        /// Path to output .cmake file
        #[arg(long)]
        output_cmake: PathBuf,

        /// Verbose output
        #[arg(long)]
        verbose: bool,
    },

    /// Write every interface package the search list resolves, with its
    /// directory, as a CMake script.
    ///
    /// The list is the one this process runs with:
    /// `NROS_INTERFACE_SEARCH_PATH`, `AMENT_PREFIX_PATH`, then the bundled
    /// packages. The CMake and Zephyr generators read packages from it and
    /// look for none themselves.
    // RFC-0152 D2.
    InterfacePackages {
        /// Path to the output .cmake file, rewritten only when it changes.
        #[arg(long)]
        output_cmake: PathBuf,
    },

    /// Write the interface files one package generates from, as a CMake
    /// script: what the package declares (its `rosidl_generate_interfaces`
    /// call, or an installed package's `rosidl_interfaces` resource), else
    /// what a walk of its folders finds. The CMake and Zephyr generators read
    /// a package's files from it and look in no folder themselves.
    // RFC-0152 D1, GitHub #6332.
    InterfaceFiles {
        /// The package directory.
        #[arg(long)]
        package_dir: PathBuf,
        /// Path to the output .cmake file, rewritten only when it changes.
        #[arg(long)]
        output_cmake: PathBuf,
    },

    /// Print the diagnostic for an interface package that cannot be read
    /// (`NROS-0044`), over the search list this process runs with, as
    /// `interface-packages` lists it. The CMake and Zephyr generators print
    /// this text and compose none of their own.
    // RFC-0152 D6, GitHub #6336.
    InterfaceUnreadable {
        /// The package that cannot be read.
        #[arg(long)]
        package: String,
        /// The `package.xml` of the package that wanted it.
        #[arg(long)]
        wanted_by: Option<PathBuf>,
        /// The package is at this directory and declares no interfaces;
        /// without it, the package is on no entry of the search list.
        #[arg(long)]
        no_interfaces_at: Option<PathBuf>,
    },

    /// Print the workspace the package at `dir` is in, or nothing when it is
    /// in none. The one rule, for CMake.
    WorkspaceRoot {
        /// The package directory.
        dir: PathBuf,
    },

    /// Emit per-example Cyclone-DDS topic descriptors.
    ///
    /// Synthesises Cyclone-shaped IDL from one or more `.msg` sources,
    /// drives the host `idlc` to produce `<pkg>_<Msg>.{c,h}` pairs, and
    /// writes a `register.{c,h}` + JSON manifest the consumer build
    /// script feeds into `cc::Build`.
    // Phase 212.K.4.
    #[command(name = "cyclonedds-descriptors")]
    CycloneddsDescriptors(super::codegen_cyclonedds_descriptors::Args),

    /// Generate an entry package's `main` TU from a bringup's launch file.
    ///
    /// Walks the workspace pkg-index, parses a bringup pkg's
    /// launch.xml, and emits a `main` TU (Rust, C++ or C) that
    /// invokes each `<node pkg=…>`'s mangled register fn in launch
    /// order. The cmake fn `nano_ros_entry(LAUNCH "…")` shells this
    /// subcommand at configure time; the Rust `nros::main!()` proc-
    /// macro is the in-process equivalent for cargo workspaces.
    // Phase 219.A/B/C — Entry-pkg TU codegen.
    Entry(EntryArgs),

    /// Generate the entry TU for one registered node.
    ///
    /// `nano_ros_node_register()` builds an image from a single
    /// component and has no launch tree, so it cannot pass a
    /// `--model`. It passes the node's facts instead, and Rust
    /// synthesises the one-node plan (see
    /// [`entry_codegen::registered_node`]).
    // phase-432 W2.6. This exists so the verb stops rendering its OWN copy of
    // the entry TU. It used to `configure_file()` one of six
    // `cmake/templates/*_entry_main*.cpp.in` — a second producer of one
    // artifact, which is how issue 1003's missing session name lived for three
    // months beside a correct sibling.
    #[command(name = "entry-node")]
    EntryNode(EntryNodeArgs),

    /// Report which entry pack renders a given language on a given board.
    ///
    /// Also prints the two facts CMake needs before codegen runs: the
    /// generated TU's extension, and whether a C-family compiler builds it.
    /// An unknown board key is an error naming the known ones.
    // phase-432 W3.2. This exists so `NanoRosEntry.cmake` stops re-deriving
    // them. It used to key on `NROS_PLATFORM != "posix"` while the dispatch
    // keyed on the BOARD, and `board_family()` answered `native` for any key
    // it did not know — so an unlearned board was embedded to one and native
    // to the other, and the CLI wrote a C TU into a file CMake named `.cpp`.
    // An unknown key is now an error naming the known ones (issue 1285), which
    // CMake reports as a FATAL_ERROR at configure.
    #[command(name = "entry-pack")]
    EntryPack(EntryPackArgs),

    /// Report which language compiles a source list.
    ///
    /// The sibling of `entry-pack`, and deliberately not the same query:
    /// `entry-pack` asks "what extension does this LANGUAGE get on this
    /// board", which is the opposite direction and not even an inverse of
    /// this one (a C entry gets a `.cpp` TU on a board with no C runner). This
    /// asks "which language is this SOURCE".
    // phase-469 S3. Three cmake sites each answered this themselves, each
    // defaulting rather than refusing.
    #[command(name = "source-language")]
    SourceLanguage(SourceLanguageArgs),
}

/// The query CMake asks before it names an output path.
// phase-432 W3.2.
#[derive(Debug, ClapArgs)]
pub struct EntryPackArgs {
    /// The ENTRY's language: `c`, `cpp` or `rust`.
    #[arg(long)]
    pub lang: String,
    /// The board key, as the plan spells it. Decides whether a C entry routes
    /// to the C++ pack.
    #[arg(long)]
    pub board: String,
    /// Emit the answer as JSON instead of `key=value` lines.
    #[arg(long)]
    pub json: bool,
}

/// The query CMake asks instead of matching extensions itself.
// phase-469 S3.
#[derive(Debug, ClapArgs)]
pub struct SourceLanguageArgs {
    /// One source entry, repeatable. Paths are NOT opened — the question is
    /// about the spelling, so this answers for a file codegen has not written
    /// yet, which is the case every caller has.
    #[arg(long = "source", value_name = "PATH")]
    pub sources: Vec<String>,
    /// Emit the answer as JSON instead of `key=value` lines.
    #[arg(long)]
    pub json: bool,
}

/// One registered node's facts, as `nano_ros_node_register()` knows them.
// phase-432 W2.6. Each flag was a `@VAR@` substitution in a retired template.
#[derive(Debug, ClapArgs)]
pub struct EntryNodeArgs {
    /// `c` or `cpp` — the COMPONENT's language. The emitted TU is C++
    /// either way; a C component is reached through its
    /// `RCLC_C_COMPONENT` factory/configure seam.
    #[arg(long, value_name = "LANG")]
    pub lang: String,

    /// Board key: `linux`, `zephyr`, `nuttx`, `threadx`, `freertos`.
    /// Selects the board class and the boot shape.
    #[arg(long, value_name = "KEY", default_value = "linux")]
    pub board: String,

    /// The node's own name, and therefore the session name.
    // Issue 1003 is what happens when this does not reach the emitted call.
    #[arg(long, value_name = "NAME")]
    pub node_name: String,

    /// Sanitized package symbol; the infix of
    /// `__nros_c_component_<pkg>_{create,configure}`. Must match the
    /// `-DNROS_PKG_NAME=` the component TU was compiled with.
    #[arg(long, value_name = "SYM")]
    pub pkg_sym: String,

    /// Fully-qualified component class (C++ only).
    #[arg(long, value_name = "NS::CLASS")]
    pub class: Option<String>,

    /// Header to `#include` for `--class` (C++ only).
    #[arg(long, value_name = "PATH")]
    pub header: Option<String>,

    /// Construct `--class` through the factory its own translation unit
    /// defines (`RCLCPP_COMPONENTS_REGISTER_NODE`), in place of `--header`
    /// (C++ `rclcpp` shape only).
    #[arg(long, conflicts_with = "header")]
    pub factory: bool,

    /// `rclcpp` (the component IS-A node) or `configure` (C++ only).
    #[arg(long, value_name = "SHAPE")]
    pub shape: Option<String>,

    /// Where to write the generated TU.
    #[arg(long, value_name = "PATH")]
    pub out: PathBuf,
}

#[derive(Debug, ClapArgs)]
pub struct EntryArgs {
    /// Target language for the emitted TU.
    #[arg(long, value_name = "LANG")]
    pub lang: String,

    /// Workspace root — the directory holding `src/<pkg>/package.xml`.
    /// Typically the dir containing the workspace-root `CMakeLists.txt`
    /// or `Cargo.toml`.
    #[arg(long)]
    pub workspace: PathBuf,

    /// `"<bringup_pkg>"` or `"<bringup_pkg>:<file>.launch.xml"`.
    /// Omit when `--model` is given.
    #[arg(long, conflicts_with = "model")]
    pub launch: Option<String>,

    /// Build the entry plan from a resolved SystemModel instead of a launch
    /// file (the canonical path).
    // R1-N2 (RFC-0052 W4.1).
    #[arg(long, value_name = "system_model.yaml")]
    pub model: Option<PathBuf>,

    /// Board key (`native`, `freertos`, …).
    ///
    /// Defaults to `native`, the only entry-package target the C/C++ surface
    /// supports today.
    // Phase 212.L.2.
    #[arg(long)]
    pub board: Option<String>,

    /// The `[image.<id>]` this entry is built for (`-DNROS_IMAGE`). Its own
    /// `features` and `node_interfaces` decide which runtime services the
    /// entry registers. Absent, the bringup's `[system]` list answers.
    // Issue 2700.
    #[arg(long, value_name = "ID")]
    pub image: Option<String>,

    /// Launch-arg overrides — `k=v[,k=v]…`. Forwarded to the parser.
    #[arg(long, value_name = "K=V[,K=V]…")]
    pub args: Option<String>,

    /// The bringup the model was resolved from. Its `system.toml`'s `[lints]`
    /// table sets the level of each real-time finding this entry prints.
    /// Absent, every lint is at its default.
    // RFC-0151 D4.
    #[arg(long, value_name = "DIR")]
    pub bringup_dir: Option<PathBuf>,

    /// Where the real-time compiler writes its levels: each level, and the
    /// report, as versioned JSON, on every run that compiles a schedule (even
    /// one a finding stops). Defaults to `nros/rt/` beside `--out`. `nros
    /// build --emit` and `nros check --emit` render them as text.
    // RFC-0151 D7.
    #[arg(long, value_name = "DIR")]
    pub levels_dir: Option<PathBuf>,

    /// Check each level of the real-time compiler for consistency in a
    /// release build too. A debug build always checks.
    // RFC-0151 D2.
    #[arg(long)]
    pub validate_levels: bool,

    /// Output path for the emitted TU.
    #[arg(long)]
    pub out: PathBuf,

    /// Emit the typed C++ entry. C++ only; requires `--metadata`.
    ///
    /// Routes each launch node to the real executor via its component object
    /// (construct `class` + call `configure(node)`), instead of the legacy
    /// type-erased `__nros_component_<pkg>_register` call into the
    /// synthesizing interpreter. `--metadata` is the component class/header
    /// source.
    // Phase 240.2b (RFC-0043).
    #[arg(long)]
    pub typed: bool,

    /// Path to the cmake-emitted `nros-metadata.json`. Required by `--typed`.
    ///
    /// Its `components[]` carry each node's C++ `class` + `class_header`.
    /// Ignored without `--typed`.
    // Phase 240.2b.
    #[arg(long)]
    pub metadata: Option<PathBuf>,

    /// Removed: pass the per-host model via `--model` instead.
    ///
    /// Multi-host images partition at resolve time (`host:=<id>` launch
    /// argument + `if=` conditions). Accepted only to fail with guidance.
    // REMOVED (phase-326 / issue 0364). `--host` partitioned the bake by the
    // ROS 1-ism `<node machine="…">`. Kept only to fail loud with guidance
    // (the `--args` / phase-296 R-code.1 precedent).
    #[arg(long, hide = true)]
    pub host: Option<String>,

    /// Optional `.d`-style depfile path. Populated with every file the
    /// CLI read; consumed by cmake `CMAKE_CONFIGURE_DEPENDS` /
    /// build.rs `cargo:rerun-if-changed=` plumbing.
    #[arg(long)]
    pub depfile: Option<PathBuf>,

    /// Emit a sidecar `.cmake` file of the component link calls.
    ///
    /// The file declares the
    /// `target_link_libraries(<exe> PRIVATE <pkg>_<exec>_component)`
    /// calls the cmake fn `include()`s after codegen. When supplied,
    /// the named `<exe>` target receives a PRIVATE link to every
    /// Node-pkg static lib the launch XML pulls in. Path = sidecar
    /// `.cmake` output.
    // Phase 219.J.
    #[arg(long, value_name = "EXE_TARGET=PATH", value_parser = parse_link_libs)]
    pub emit_link_libs: Option<(String, PathBuf)>,

    /// The image's Zephyr `.config`. Refused for a non-Zephyr board.
    ///
    /// A derived sched task table is allocated out of the priority pool this
    /// image's Kconfig resolves instead of the Kconfig-defaults projection.
    /// `nano_ros_add_executable` passes `${DOTCONFIG}` on a Zephyr build,
    /// where Kconfig has already run.
    // Issue 1508; the priority pool is RFC-0079 section 4.1.
    #[arg(long, value_name = "PATH")]
    pub dotconfig: Option<PathBuf>,

    /// The bringup's own zenoh session config (`<bringup>/rmw/zenoh.json5`).
    ///
    /// Lowered here to zenoh-pico session properties the entry bakes as one
    /// table and installs before the runner opens a session; a key zenoh-pico
    /// cannot take is refused. `nano_ros_entry` passes it when the file exists
    /// for a zenoh image.
    // RFC-0109 D8 (phase-514 W3).
    #[arg(long, value_name = "PATH")]
    pub rmw_config: Option<PathBuf>,

    /// Render a PX4 module entry whose shell command is `<MAIN>`: one PX4
    /// work item per sched task. `--lang cpp --typed` only.
    ///
    /// PX4 SITL runs nano-ros on the POSIX platform, so the plan resolves on
    /// the `linux` board (`--board` may be omitted or `linux`).
    // phase-521 W8 (d), RFC-0113 D9.
    #[arg(long, value_name = "MAIN")]
    pub px4_main: Option<String>,
}

fn parse_link_libs(s: &str) -> std::result::Result<(String, PathBuf), String> {
    let (lhs, rhs) = s
        .split_once('=')
        .ok_or_else(|| format!("expected `<exe_target>=<sidecar_path>`, got `{s}`"))?;
    if lhs.is_empty() || rhs.is_empty() {
        return Err(format!(
            "expected non-empty `<exe_target>=<sidecar_path>`, got `{s}`"
        ));
    }
    Ok((lhs.to_string(), PathBuf::from(rhs)))
}

pub fn run(args: Args) -> Result<()> {
    match args.command {
        Some(Sub::ResolveDeps {
            package_xml,
            output_cmake,
            verbose,
        }) => {
            // Phase 218.E — ABI version guard. package.xml anchors the
            // consumer workspace; guard walks up to find Cargo.lock.
            abi_guard::check_workspace(&package_xml, Verb::Codegen)?;
            cargo_nano_ros::resolve_deps_from_package_xml(cargo_nano_ros::ResolveDepsConfig {
                package_xml,
                output_cmake,
                verbose,
            })
            .map_err(|e| eyre!("{e:#}"))
        }
        Some(Sub::InterfacePackages { output_cmake }) => {
            cargo_nano_ros::write_interface_packages(&output_cmake)
        }
        Some(Sub::InterfaceFiles {
            package_dir,
            output_cmake,
        }) => cargo_nano_ros::write_interface_files(&package_dir, &output_cmake),
        Some(Sub::InterfaceUnreadable {
            package,
            wanted_by,
            no_interfaces_at,
        }) => {
            let reason = match no_interfaces_at {
                Some(dir) => cargo_nano_ros::unreadable::Reason::NoInterfaces(dir),
                None => cargo_nano_ros::unreadable::Reason::NotFound,
            };
            println!(
                "{}",
                cargo_nano_ros::unreadable::unreadable_here(&package, wanted_by.as_deref(), reason)
            );
            Ok(())
        }
        Some(Sub::WorkspaceRoot { dir }) => {
            if let Ok(root) = nros_orchestration_ir::model_location::workspace_root(&dir) {
                println!("{}", root.display());
            }
            Ok(())
        }
        Some(Sub::CycloneddsDescriptors(sub_args)) => {
            super::codegen_cyclonedds_descriptors::run(sub_args)
        }
        Some(Sub::Entry(sub_args)) => run_entry(sub_args),
        Some(Sub::EntryNode(sub_args)) => run_entry_node(sub_args),
        Some(Sub::EntryPack(sub_args)) => run_entry_pack(sub_args),
        Some(Sub::SourceLanguage(sub_args)) => run_source_language(sub_args),
        // `nros dev codegen rust|system` lowers to the old top-level verbs
        // before dispatch (`cmd::dev::lower`); these arms serve the hidden
        // `nros codegen rust|system` spelling the shared `Args` also accepts.
        Some(Sub::Rust(sub_args)) => super::generate::run_rust(sub_args),
        Some(Sub::System(sub_args)) => super::codegen_system::run(sub_args),
        None => {
            let Some(args_file) = args.args_file else {
                bail!("nros dev codegen: --args-file is required (or use a subcommand)");
            };
            // Phase 218.E — ABI version guard. args_file lives inside the
            // consumer's CMake build dir; walking up finds the workspace
            // Cargo.lock.
            abi_guard::check_workspace(&args_file, Verb::Codegen)?;
            // RFC-0104 D5 / issue 1780 — the freshness question, not a
            // generation: write the current ament fingerprint (if it moved) and
            // say so when the generated output's record disagrees. Language-
            // independent, since the inputs are the same for both lanes.
            if let Some(witness) = args.ament_witness {
                if let Some(line) = cargo_nano_ros::write_ament_witness(&args_file, &witness)
                    .map_err(|e| eyre!("{e:#}"))?
                {
                    println!("{line}");
                }
                return Ok(());
            }
            // phase-469 — parse at the edge, then an EXHAUSTIVE match: this was
            // `match args.language.as_str()` with an `other =>` arm, so a fourth
            // language reached the refusal only if its spelling happened not
            // to be one of the two literals, and the compiler could not see
            // the dispatch at all. Rust is refused by name: a Rust message
            // crate comes from `nros generate-rust`, not from this verb.
            let language = nros_lang::Language::parse(&args.language)
                .map_err(|e| eyre!("nros dev codegen --language: {e}"))?;
            match language {
                nros_lang::Language::C => {
                    cargo_nano_ros::generate_c_from_args_file(cargo_nano_ros::GenerateCConfig {
                        args_file,
                        verbose: args.verbose,
                    })
                    .map_err(|e| eyre!("{e:#}"))
                }
                nros_lang::Language::Cpp => {
                    cargo_nano_ros::generate_cpp_from_args_file(cargo_nano_ros::GenerateCppConfig {
                        args_file,
                        verbose: args.verbose,
                    })
                    .map_err(|e| eyre!("{e:#}"))
                }
                nros_lang::Language::Rust => bail!(
                    "nros dev codegen: `--language rust` is not served by the args-file verb \
                     (it renders C and C++ message packages for CMake); Rust message \
                     crates come from `nros dev codegen rust`"
                ),
            }
        }
    }
}

/// `nros codegen entry --lang {rust|c|cpp}` — Phase 219.A/B/C.
/// Where `codegen entry` writes the real-time compiler's levels:
/// `--levels-dir`, else `nros/rt/` beside the TU, named after `--image`, else
/// the TU's file stem.
// RFC-0151 D7.
fn entry_levels_to(args: &EntryArgs) -> nros_rt_driver::LevelsTo {
    let dir = match &args.levels_dir {
        Some(d) => d.clone(),
        None => args
            .out
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("nros")
            .join("rt"),
    };
    let image = match &args.image {
        Some(id) => id.clone(),
        None => args
            .out
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "entry".to_string()),
    };
    // GitHub #7587 -- the levels record which model they come from; a model
    // that cannot be read is refused where it is loaded, so none is stated.
    let model_sha256 = args
        .model
        .as_deref()
        .and_then(|m| entry_codegen::model_sha256(m).ok());
    nros_rt_driver::LevelsTo {
        dir,
        image,
        model_sha256,
    }
}

fn run_entry(args: EntryArgs) -> Result<()> {
    // RFC-0151 D7 -- until this run writes or clears the entry's levels, any
    // there are flagged as older than it: a run that stops before the
    // compiler must not leave earlier levels reading as current.
    entry_levels_to(&args)
        .begin()
        .map_err(|e| eyre!("codegen entry: marking the real-time levels: {e}"))?;
    let lang = entry_codegen::Lang::parse(&args.lang)?;

    // R-code.1 — `--args` was a launch-arm concept (launch-time `<arg>`
    // substitution); a resolved model is early-bound, so overrides here can
    // only mean the user wanted a different resolve. Fail loud.
    if args.args.is_some() {
        // phase-296 R4.
        bail!(
            "codegen entry: `--args` was removed with the launch bake \
             — a SystemModel is early-bound; re-run `nros-launch-resolve` \
             with the desired `KEY:=VALUE` bindings instead"
        );
    }

    // phase-521 W8 (d) -- a PX4 module entry resolves on the POSIX board it
    // runs on; any other board would resolve sched tasks PX4 never runs.
    let board = match (&args.px4_main, &args.board) {
        (Some(_), Some(b)) if b != "linux" => bail!(
            "codegen entry: `--px4-main` resolves the plan on the `linux` board \
             (PX4 SITL runs nano-ros on POSIX); drop `--board {b}`"
        ),
        (Some(_), _) => {
            if !args.typed || lang != entry_codegen::Lang::Cpp {
                bail!("codegen entry: `--px4-main` needs `--lang cpp --typed`");
            }
            Some("linux".to_string())
        }
        (None, b) => b.clone(),
    };
    let mut plan = if let Some(model_path) = &args.model {
        // phase-460 W1 (issue 1420) -- verify at this door before the bake.
        crate::model_gate::verify(model_path, None).map_err(|e| eyre!("codegen entry: {e}"))?;
        // GitHub #6812 -- a typed entry resolves its schedule below, which
        // runs the real-time driver or, when it derives nothing, makes the
        // safety stop for a release derived later itself; an untyped one
        // runs neither, so the stop is made here.
        let follows = nros_orchestration_ir::callback_record::FixedPointFollows::when(args.typed);
        entry_codegen::plan_from_model_for(model_path, board, args.image.as_deref(), follows)?
    } else if args.launch.is_some() {
        // phase-296 R-code.1 — the launch-XML entry bake is REMOVED. The
        // canonical input is a play_launch-resolved SystemModel.
        // phase-336 W7 — the example path was `<bringup>/config/…`, the
        // committed location `check-no-tracked-models` now rejects. The model
        // is a build artifact; point at where `nros sync` writes it.
        bail!(
            // See phase-296 R4.
            "codegen entry: `--launch` was removed — generate a \
             SystemModel and pass `--model`:\n  nros configure       \
             # writes <ws>/build/nros/models/<bringup>/system_model.yaml\n  \
             then this verb: codegen entry --model \
             <ws>/build/nros/models/<bringup>/system_model.yaml …"
        );
    } else {
        bail!("codegen entry: pass --model <system_model.yaml>");
    };

    // phase-326 (issue 0364) — the bake-time host partition is REMOVED with
    // `<node machine=>` (ROS 1 syntax). A resolved model is early-bound, so
    // `--host` here could only mean the user wanted a different resolve —
    // same reasoning as `--args` above.
    if let Some(host) = args.host.as_deref() {
        bail!(
            // See phase-326 / issue 0364.
            "codegen entry: `--host` was removed — \
             multi-host partitions at RESOLVE time now. Resolve a per-host \
             SystemModel and pass it via `--model`:\n  nros-launch-resolve \
             <bringup>/launch/<file>.launch.xml --system <bringup>/system.toml \
             host:={host} -o <bringup>/config/<file>_{host}_model.yaml\n  \
             then this verb: codegen entry --model <bringup>/config/<file>_{host}_model.yaml …"
        );
    }

    // phase-462 W1 (RFC-0052) -- the contract monitor rows the C++ entry bakes,
    // from the SAME `monitor_rows` / `age_rows` the Rust road renders into
    // `system_monitors.rs`. Read from the model here rather than carried on
    // the `Plan`: the plan is built in ~40 struct literals across the tree,
    // and the emitter (not the plan) is what this wave owns.
    // phase-462 W3b -- and the model itself when it declares hazards, which
    // the lowering lands on whichever executor's slice observes each one.
    // phase-462 W4b -- and each contract mode's variant of those rows, refused
    // when a mode would change which endpoints they watch.
    // phase-462 W4c -- and, when there are modes, the model their switch budget
    // is checked against once the sched tasks (whose spin periods bound it) resolve.
    // #6305 -- the image's timing profile, from the same `system.toml`. GitHub
    // #6791 -- read before the monitor rows, whose `min_rate` tolerance takes its
    // tick.
    let system = match (&args.bringup_dir, &args.image) {
        (Some(dir), Some(_)) => {
            let path = nros_orchestration_ir::model_location::resolve_system_toml(dir);
            let raw = nros_system_include::read_to_string(&path)
                .map_err(|e| eyre!("codegen entry: {}: {e}", path.display()))?;
            Some(
                toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw)
                    .map_err(|e| eyre!("codegen entry: {}: {e}", path.display()))?,
            )
        }
        _ => None,
    };
    let timing = match &system {
        Some(sys) => {
            let board = args
                .image
                .as_deref()
                .and_then(|id| sys.image_for(id))
                .and_then(|img| img.board);
            crate::orchestration::image_facts::timing_profile(
                sys,
                args.image.as_deref(),
                board.as_deref(),
            )
            .map_err(|e| eyre!("codegen entry: {e}"))?
        }
        None => None,
    };
    let tick_us = timing.and_then(|t| t.tick_us);
    let mut switch_model: Option<ros_launch_manifest_model::SystemModel> = None;
    // GitHub #7061 -- a safety image (its contract supervises a deadline)
    // denies a scheduling plan the entry does not run.
    let mut safety_image = false;
    // GitHub #7556 -- the topics this image receives or sends as E2E companion
    // frames, installed by the generated entry before any entity exists.
    let mut companions: Vec<nros_orchestration_ir::e2e_companion::CompanionRow> = Vec::new();
    // What a road that installs no table (the PX4 module entry) says instead.
    let mut companion_refusal: Option<String> = None;
    // GitHub #7582 -- the subscriptions whose requested deadline the executor
    // keeps, installed by the generated entry before any entity exists.
    let mut qos_deadlines: Vec<(String, String, String, u64, u16)> = Vec::new();
    // GitHub #7749 -- the weakly-hard callbacks' miss windows, installed by
    // the generated entry before any entity exists.
    let mut miss_windows: Vec<nros_orchestration_ir::miss_window::MissWindowRow> = Vec::new();
    let (monitor_rows, age_rows, hazard_model, mode_rows) = match &args.model {
        Some(model_path) => {
            let model =
                crate::orchestration::model_ingest::load_model(model_path, args.image.as_deref())?;
            // GitHub #7556 -- the C/C++ entry installs the companion table
            // itself, from the rows of the nodes this image builds (the same
            // rows, and the same refusals, as the Rust entry's).
            companions = nros_orchestration_ir::e2e_companion::companion_rows(&model, |n| {
                nros_orchestration_ir::overlay::placed_here(&model, n)
            })
            .map_err(|e| eyre!("codegen entry: model `{}`: {e}", model_path.display()))?;
            qos_deadlines = nros_orchestration_ir::qos_deadline::runtime_rows(&model, |n| {
                nros_orchestration_ir::overlay::placed_here(&model, n)
            })
            .into_iter()
            .map(|r| {
                (
                    r.node_fqn,
                    r.topic,
                    r.reaction,
                    r.deadline_us,
                    r.reaction_id,
                )
            })
            .collect();
            // GitHub #7749 -- a miss window per weakly-hard callback of the
            // nodes this image builds (the same rows the Rust entry bakes).
            // A callback the executor cannot watch is said here, as the Rust
            // entry says it, rather than implying the contract is watched.
            let miss = nros_orchestration_ir::miss_window::miss_window_rows(&model, |n| {
                nros_orchestration_ir::overlay::placed_here(&model, n)
            });
            for (callback, why) in &miss.unwatched {
                eprintln!(
                    "nros dev codegen entry: callback '{callback}' tolerates deadline misses, but \
                     its miss window is not monitored: {why}"
                );
            }
            miss_windows = miss.rows;
            companion_refusal =
                nros_orchestration_ir::e2e_companion::refuse_unwired(&model, "PX4 module entry")
                    .err()
                    .map(|e| e.to_string());
            safety_image = !nros_orchestration_ir::derive::supervised_nodes(&model).is_empty();
            let modes =
                nros_orchestration_ir::mode_variants::all_variants_with_tick(&model, tick_us)
                    .map_err(|e| eyre!("codegen entry: model `{}`: {e}", model_path.display()))?
                    .into_iter()
                    .map(|(v, rows, ages)| {
                        for n in &v.not_lowered {
                            eprintln!(
                                "nros dev codegen entry: mode `{}`: not lowered: {n}",
                                v.name
                            );
                        }
                        (v.name, rows, ages)
                    })
                    .collect::<Vec<_>>();
            if !modes.is_empty() {
                switch_model = Some(model.model.clone());
            }
            (
                crate::orchestration::model_ingest::monitor_rows_with_tick(&model, tick_us)?,
                crate::orchestration::model_ingest::age_rows(&model)?,
                (!model.contracts.hazards.is_empty()).then_some(model.model),
                modes,
            )
        }
        None => (Vec::new(), Vec::new(), None, Vec::new()),
    };

    let (src, lowered) = if args.typed {
        // Refused HERE, before the metadata is read — the same point the old
        // `lang != Cpp && lang != C` test refused it, so the error order a
        // user sees is unchanged.
        typed_entry_pack(lang)?;
        let Some(meta_path) = args.metadata.as_ref() else {
            bail!("--typed requires --metadata <nros-metadata.json>");
        };
        let index = entry_codegen::metadata::ComponentIndex::load(meta_path)?;
        entry_codegen::metadata::enrich_plan(&mut plan, &index)?;
        // Phase 269 (W4) — resolve sched tasks + stamp PlanNode.sched_context after
        // enrich_plan has populated PlanNode.callback_groups from cmake metadata.
        // Issue 1285 — a typed C/C++ entry needs the board's FAMILY (its
        // runner, its boot shape, its sched task sub-table), so an unknown key stops
        // here, naming the known ones, instead of reading as `posix`/`native`.
        let family =
            crate::orchestration::board_key::board_family(&plan.board).map_err(|e| eyre!("{e}"))?;
        // GitHub #6996 -- an RTIC image keys its levels on `rtic`, as the macro
        // keys them, whatever its board's family.
        let overlay = match &args.model {
            Some(m) => nros_orchestration_ir::overlay::load_beside(m)
                .map_err(|e| eyre!("codegen entry: {e}"))?,
            None => Default::default(),
        };
        let sched_key = entry_codegen::image_sched_task_key(
            &overlay,
            args.image.as_deref(),
            &plan.board,
            family.sched_task_rtos_key(),
        );
        let image_plan = crate::orchestration::image_priority_plan::plan_for_image(
            sched_key,
            args.dotconfig.as_deref(),
            "codegen entry",
        )?;
        let lints = match &args.bringup_dir {
            Some(dir) => {
                let path = nros_orchestration_ir::model_location::resolve_system_toml(dir);
                let raw = nros_orchestration_ir::leaf_system::read_lints(&path)
                    .map_err(|e| eyre!("codegen entry: {e}"))?;
                nros_rt_driver::lint_table(&raw, &path.display().to_string())
                    .map_err(|e| eyre!("codegen entry: {e}"))?
            }
            None => Vec::new(),
        };
        // GitHub #7556 follow-up -- each companion row states what a plain
        // subscription on it gets at registration (NROS-0067), from the same
        // `[lints]` table and safety profile as every other lint.
        nros_orchestration_ir::e2e_companion::apply_plain_level(
            &mut companions,
            nros_rt_driver::plain_subscription_level_for(
                safety_image,
                &nros_rt_driver::Options {
                    lints: lints.clone(),
                    ..Default::default()
                },
            ),
        );
        let companions: Vec<(String, u16, u8)> = companions
            .iter()
            .map(|r| (r.topic.clone(), r.data_id, r.plain.as_u8()))
            .collect();
        // GitHub #6763 -- and the WCET profile it selects.
        let wcet = entry_wcet_profile(system.as_ref(), args.image.as_deref(), family)?;
        let rt = entry_codegen::RtRequest {
            options: nros_rt_driver::Options {
                lints,
                validate_levels: args.validate_levels,
            },
            levels: Some(entry_levels_to(&args)),
            written: Default::default(),
            // GitHub #6820 -- an image built for measurement.
            measure_whole_tail: match (&system, &args.bringup_dir) {
                (Some(sys), Some(dir)) => {
                    crate::orchestration::image_facts::measure_whole_tail_for_image(
                        sys,
                        args.image.as_deref(),
                        dir,
                        crate::orchestration::nano_ros_root::resolve(None, dir).as_deref(),
                    )
                }
                _ => false,
            },
            // GitHub #7802 -- the executor capacity the image states.
            executor_capacity: match (&system, &args.bringup_dir) {
                (Some(sys), Some(dir)) => {
                    crate::orchestration::image_facts::executor_capacity_for_image(
                        sys,
                        args.image.as_deref(),
                        dir,
                        crate::orchestration::nano_ros_root::resolve(None, dir).as_deref(),
                    )
                }
                _ => None,
            },
            // GitHub #6307 -- the board's core count.
            board_cores: match (&system, &args.bringup_dir) {
                (Some(sys), Some(dir)) => crate::orchestration::image_facts::board_cores_for_image(
                    sys,
                    args.image.as_deref(),
                    dir,
                    crate::orchestration::nano_ros_root::resolve(None, dir).as_deref(),
                ),
                _ => None,
            },
        };
        let derivation = entry_codegen::resolve_plan_sched_recorded(
            &mut plan,
            sched_key,
            image_plan.as_ref(),
            &rt,
            timing,
            wcet,
            // #6308 -- the image's networks and their clock facts.
            &match (&system, &args.bringup_dir) {
                (Some(sys), Some(dir)) => {
                    crate::orchestration::image_facts::image_clocks(sys, dir, args.image.as_deref())
                }
                _ => Default::default(),
            },
            // #6309 -- the image's stated lifecycle activation.
            system.as_ref().and_then(|sys| {
                crate::orchestration::image_facts::lifecycle_activation_us(
                    sys,
                    args.image.as_deref(),
                )
            }),
        )?;
        rt.clear_unwritten()
            .map_err(|e| eyre!("codegen entry: {e}"))?;
        // GitHub #7058 -- a priority the board's kernel does not have.
        if let Some(table) = &plan.resolved_sched_tasks {
            let board = match (&system, &args.bringup_dir) {
                (Some(sys), Some(dir)) => {
                    crate::orchestration::image_facts::board_priorities_for_image(
                        sys,
                        args.image.as_deref(),
                        dir,
                        crate::orchestration::nano_ros_root::resolve(None, dir).as_deref(),
                    )
                }
                _ => None,
            };
            for warning in
                nros_orchestration_ir::check_sched_task_priorities(table, sched_key, board)
                    .map_err(|e| eyre!("codegen entry: {e}"))?
            {
                eprintln!("codegen entry: warning: {warning}");
            }
        }
        let image_plan_direction;
        // RFC-0079 section 5 - the plan and the priorities this entry runs at,
        // recorded beside the TU (JSON + a C header) and printed, so the image
        // can be held to them and an application thread placed from them.
        {
            let projection;
            let plan_ref = match image_plan.as_ref() {
                Some(p) => p,
                None => {
                    projection =
                        nros_orchestration_ir::priority_plan::PriorityPlan::for_target(sched_key);
                    &projection
                }
            };
            image_plan_direction = plan_ref.direction;
            let node_names: Vec<&str> = plan
                .nodes
                .iter()
                .map(|n| n.name.as_deref().unwrap_or(n.exec.as_str()))
                .collect();
            let member_stacks: Vec<(&str, u32)> = plan
                .nodes
                .iter()
                .filter_map(|n| {
                    n.stack_bytes
                        .map(|b| (n.name.as_deref().unwrap_or(n.exec.as_str()), b))
                })
                .collect();
            let executor = plan.executor_report();
            let record = entry_codegen::priority_record::PriorityRecord {
                sched_task_key: sched_key,
                plan: plan_ref,
                from_image: image_plan.is_some(),
                sched_tasks: plan.resolved_sched_tasks.as_ref(),
                derivation: derivation.as_ref(),
                nodes: &node_names,
                member_stacks: &member_stacks,
                executor: &executor,
            };
            for line in record.summary_lines() {
                eprintln!("codegen entry: {line}");
            }
            let dir = args
                .out
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            record.write(dir)?;
            // GitHub #7061 -- after the record is written, so the artifact
            // states the shape the build refused.
            if let Some(refusal) = executor.refusal(&rt.options.lints, safety_image) {
                bail!("codegen entry: {refusal}");
            }
        }
        // phase-462 W4c -- a mode's deadlines on the sched tasks derived above, and
        // its switch, refused when the slowest sched task's spin outlasts its budget.
        let mut mode_sched_task = entry_codegen::emit::ModeSchedTask::default();
        if let Some(model) = &switch_model {
            for n in derivation
                .as_ref()
                .map(|d| d.mode_deadlines.not_lowered.as_slice())
                .unwrap_or_default()
            {
                eprintln!("nros dev codegen entry: {n}");
            }
            if let Some(sched_tasks) = plan.resolved_sched_tasks.as_ref() {
                let periods: Vec<(String, u64)> = sched_tasks
                    .sched_tasks
                    .iter()
                    .map(|t| {
                        (
                            t.name.clone(),
                            t.spin_period_us.or(t.period_us).unwrap_or(0),
                        )
                    })
                    .collect();
                for n in nros_orchestration_ir::mode_variants::check_switch_latency(model, &periods)
                    .map_err(|e| eyre!("codegen entry: {e}"))?
                {
                    eprintln!("nros dev codegen entry: {n}");
                }
            }
            mode_sched_task = entry_codegen::emit::ModeSchedTask {
                deadlines: derivation
                    .as_ref()
                    .map(|d| d.mode_deadlines.clone())
                    .unwrap_or_default(),
                switch: nros_orchestration_ir::mode_variants::mode_switch_rows(model),
            };
        }
        // phase-494 — ONE renderer, whatever the language: the pack that
        // renders `lang` on this board is found by its manifest
        // (`pack::entry_pack_for`), and everything a language contributes is
        // that pack's data. There was a `match` here over two emitters.
        //
        // The routing rule is the pack's own declaration: a pack that calls
        // the board's C-ABI runners (`c_abi_runners = true`) is replaced by
        // the C++ pack on a family that exports none. No family in
        // `BOARD_KEYS` reaches it since issue 1286 gave ThreadX a C runner; it
        // stays for a future family. The routing WORKS (the C++ board runner
        // drives the entry and reaches each C node through its `extern "C"`
        // seam), so it is a line on stderr, not a refusal.
        let info = entry_codegen::pack::entry_pack_for(lang, &plan.board)
            .map_err(|e| eyre!("codegen entry: {e}"))?;
        if info.routed {
            eprintln!(
                "nros dev codegen entry: board `{}` has no C-ABI `run_components` \
                 (`BoardFamily::c_abi_runners`), so this `--lang {lang}` entry is \
                 rendered by the `{}` pack (a `.{}` TU). \
                 `nros dev codegen entry-pack --lang {lang} --board {}` reports the routing.",
                plan.board, info.pack, info.extension, plan.board,
            );
        }
        // phase-462 W1 — the contract monitor rows go to every pack; a pack
        // that renders no install block (the C pack today, issue 1604)
        // ignores them.
        // phase-509 P2 (RFC-0108 D2) -- each ranked node's contract rank,
        // normalised (0 the most urgent), so the executor dispatches in rank
        // order inside a sched task. Nothing derived, nothing seeded.
        let node_ranks = derivation
            .as_ref()
            .map(|d| d.node_ranks(image_plan_direction))
            .unwrap_or_default();
        let session_properties = match args.rmw_config.as_deref() {
            Some(p) => crate::orchestration::rmw_config::session_properties(p)
                .map_err(|e| eyre!("--rmw-config: {e}"))?,
            None => Vec::new(),
        };
        if let Some(main) = args.px4_main.as_deref() {
            // The PX4 module entry installs no companion table: refuse, never
            // open the original topic of a publisher that sends only frames.
            if let Some(why) = &companion_refusal {
                bail!("codegen entry: {why}");
            }
            // GitHub #7582 -- nor a requested deadline it would not keep: the
            // analysis would charge a deadline that never runs.
            if let Some((node, topic, ..)) = qos_deadlines.first() {
                bail!(
                    "codegen entry: the PX4 module entry keeps no requested deadline, and the \
                     contract releases a reaction on the deadline of {node}'s subscription to \
                     {topic}; detect it another way (`max_outage`)"
                );
            }
            for r in &miss_windows {
                eprintln!(
                    "nros dev codegen entry: callback '{}' tolerates deadline misses, but a PX4 \
                     module entry does not monitor its miss window",
                    r.callback
                );
            }
            entry_codegen::px4::emit_px4_lowered(
                &plan,
                main,
                &entry_codegen::lower::LowerOptions {
                    monitors: &monitor_rows,
                    ages: &age_rows,
                    hazard_model: hazard_model.as_ref(),
                    modes: &mode_rows,
                    mode_deadlines: Some(&mode_sched_task.deadlines),
                    mode_switch: &mode_sched_task.switch,
                    probe: None,
                    node_ranks: &node_ranks,
                    session_properties: &session_properties,
                    companions: &[],
                    qos_deadlines: &[],
                    // The PX4 module entry installs no miss window.
                    miss_windows: &[],
                },
            )
            .map_err(|e| eyre!("{e}"))?
        } else {
            entry_codegen::emit::emit_typed_image_companions_lowered(
                lang,
                &plan,
                &monitor_rows,
                &age_rows,
                hazard_model.as_ref(),
                &mode_rows,
                &mode_sched_task,
                &node_ranks,
                &session_properties,
                &companions,
                &qos_deadlines,
                &miss_windows,
            )
            .map_err(|e| eyre!("{e}"))?
        }
    } else {
        // Only a typed entry derives its schedule: an untyped one compiles
        // none, so no level of an earlier typed build may stay behind.
        entry_levels_to(&args)
            .clear()
            .map_err(|e| eyre!("codegen entry: removing stale real-time levels: {e}"))?;
        match lang {
            // phase-432 W2.4 (RFC-0091 §7) — the Rust entry VERB is retired.
            //
            // Measured before removing it: nothing invoked it. `nano_ros_entry`
            // rejects any LANG but `cpp`/`c` (`NanoRosEntry.cmake`), a Rust
            // entry reaches the `nros::main!()` proc-macro through
            // `rust_cargo_application()`, and `builder/entry.rs` emits an entry
            // PACKAGE whose body is `nros::main!(...)` — it delegates rather
            // than restating. The only caller was the golden harness.
            //
            // Retiring it is not tidiness. What this verb produced was a
            // STRICTLY POORER entry than the macro's: it renders the
            // `OwnedSpin` register path and nothing else, so a plan declaring
            // sched tasks, `[lifecycle]`, `[param_services]` or per-entry executor
            // sizing compiled, linked, booted — and ignored all four. That is
            // archived issue 0302's shape (four features that reached one
            // producer and not the other) still live for the four the CLI verb
            // never gained, and a user who found the flag had no way to see it.
            //
            // The RENDERER stays: `emit_rust` is the second rendering the
            // parity corpus compares the proc-macro against, which is the diff
            // this file's sibling promised for two years and never had.
            entry_codegen::Lang::Rust => bail!(
                // See phase-432 W2.4.
                "--lang rust entry is retired: a Rust entry is \
                 emitted by the `nros::main!()` proc-macro at compile time. \
                 Scaffold one with `nros new`, or let `nano_ros_entry` drive \
                 `rust_cargo_application()`; this verb rendered the register \
                 path only and silently dropped sched tasks, lifecycle and param \
                 services."
            ),
            // Phase 257 (Stage-3) — the non-typed C/C++ entry (the synthesizing
            // ~~`EntryNodeRuntime`~~ interpreter) is retired; every C/C++ entry is now
            // typed (`--typed`, real executor).
            entry_codegen::Lang::Cpp | entry_codegen::Lang::C => bail!(
                // See phase-257.
                "non-typed --lang {} entry is retired: pass `TYPED` to \
                 nano_ros_entry (→ `--typed`) for the real-executor entry",
                args.lang
            ),
        }
    };

    write_generated_tu(&args.out, &src)?;

    if let Some(depfile) = args.depfile.as_ref() {
        entry_codegen::write_depfile(&args.out, &plan.depfile_paths, depfile)?;
    }

    if let Some((exe_target, sidecar)) = args.emit_link_libs.as_ref() {
        write_link_libs_sidecar(exe_target, &plan, &lowered, sidecar)?;
    }

    Ok(())
}

/// Refuse a language whose entry pack the generic renderer cannot drive —
/// BEFORE the metadata is read, the point this verb has always refused it.
///
/// phase-494 — this was ~~`typed_entry_emitter`~~, an exhaustive `match` from a
/// language to one of two Rust emitters. There are no emitters now: a language
/// is typed-renderable exactly when the pack that declares it renders a
/// `LoweredEntry` (`context = "lowered-entry"`), so the answer is READ from the
/// manifest. A new `Language` variant still cannot slip through silently: with
/// no pack declaring it this is an error naming the language, and
/// `check-entry-pack-conformance` reds the fast line before that.
fn typed_entry_pack(lang: entry_codegen::Lang) -> Result<()> {
    use entry_codegen::pack::{PackContext, manifests, pack_for_language};
    let all = manifests().map_err(|e| eyre!("{e}"))?;
    let typed: Vec<String> = all
        .values()
        .filter(|m| m.context == Some(PackContext::LoweredEntry))
        .filter_map(|m| m.language.map(|l| l.as_str().to_string()))
        .collect();
    let prefix = format!(
        "--typed supports --lang {} (got --lang {lang})",
        typed.join(" or ")
    );
    let pack = pack_for_language(&all, lang)
        .map_err(|e| eyre!("{prefix}: language `{lang}` has no typed entry pack ({e})"))?;
    match all[pack].context {
        Some(PackContext::LoweredEntry) => Ok(()),
        // The prefix is the message this verb printed before the refusal
        // became a function; the rest says why, from the pack's own context.
        Some(PackContext::RustParity) => bail!(
            "{prefix}: language `{lang}` has no typed entry emitter in `nros dev codegen \
             entry` — its pack renders the parity view, and a Rust entry is emitted \
             by the `nros::main!()` proc-macro"
        ),
        None => bail!("{prefix}: entry pack `{pack}` declares no `context`"),
    }
}

/// Write-if-changed for a generated TU.
///
/// Only touch `out` when the contents actually change, so cmake's mtime-based
/// dependency tracking does not spuriously rebuild every downstream target on a
/// re-configure. Shared by both entry verbs — the property is about the build
/// graph, not about which producer wrote the bytes, and a second spelling of it
/// is how one of them ends up merely truncating the file.
fn write_generated_tu(out: &std::path::Path, src: &str) -> Result<()> {
    use std::fs;

    let existing = fs::read_to_string(out).ok();
    if existing.as_deref() != Some(src) {
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)
                .wrap_err_with(|| format!("create parent `{}`", parent.display()))?;
        }
        fs::write(out, src).wrap_err_with(|| format!("write generated TU `{}`", out.display()))?;
    }
    Ok(())
}

/// `nros codegen entry-pack` — phase-432 W3.2.
///
/// Prints `key=value` lines a CMake `execute_process` can read back with
/// `string(REGEX MATCH)`, or JSON on `--json`. The key=value form is the
/// default because CMake is the caller this exists for and it has no JSON
/// parser; JSON is there so a human or a test can read it without a second
/// spelling of the format.
fn run_entry_pack(args: EntryPackArgs) -> Result<()> {
    // The language is validated by the ONE parser, not by a string test here:
    // a second spelling of "which languages exist" is exactly the drift this
    // whole phase removes.
    let language =
        nros_lang::Language::parse(&args.lang).map_err(|e| eyre!("codegen entry-pack: {e}"))?;
    let info = entry_codegen::pack::entry_pack_for(language, &args.board)
        .map_err(|e| eyre!("codegen entry-pack: {e}"))?;
    if args.json {
        println!("{}", serde_json::to_string(&info)?);
    } else {
        println!("pack={}", info.pack);
        println!("extension={}", info.extension);
        println!("c_family={}", if info.c_family { 1 } else { 0 });
        println!("routed={}", if info.routed { 1 } else { 0 });
    }
    Ok(())
}

/// `nros codegen source-language` — phase-469 S3.
///
/// Prints `key=value` lines in the same shape `entry-pack` uses, because CMake
/// is the caller this exists for and it has no JSON parser.
///
/// `language=unresolved` is a real answer, not a failure: an empty list, or one
/// made only of headers, settles nothing, and the caller owns the default it
/// then applies. Keeping that distinct from `language=c` is the point — the
/// three cmake copies this replaces each folded "I do not know" into a
/// language, and two of them folded it into a different one than the third.
fn run_source_language(args: SourceLanguageArgs) -> Result<()> {
    let refs: Vec<&str> = args.sources.iter().map(String::as_str).collect();
    let answer = nros_lang::Language::of_sources(refs.iter().copied())
        .map_err(|e| eyre!("codegen source-language: {e}"))?;
    let spelling = answer.map_or("unresolved", nros_lang::Language::as_str);
    if args.json {
        println!(
            "{}",
            serde_json::json!({
                "language": answer.map(nros_lang::Language::as_str),
                "resolved": answer.is_some(),
            })
        );
    } else {
        println!("language={spelling}");
        println!("resolved={}", if answer.is_some() { 1 } else { 0 });
    }
    Ok(())
}

/// `nros codegen entry-node` — phase-432 W2.6.
///
/// The `nano_ros_node_register()` path. It renders through the SAME templates
/// as `nros build`; the only difference is where the one-node plan comes from.
fn run_entry_node(args: EntryNodeArgs) -> Result<()> {
    use entry_codegen::registered_node::RegisteredNode;

    // Validate the language against the one parser, rather than testing the
    // string here — a second spelling of "which languages exist" is exactly
    // what phase-432 is deleting.
    //
    // The C-vs-C++ decision is TAKEN FROM this match, and this match has NO
    // wildcard and must never get one. It read `let is_cpp = args.lang != "c"`
    // on a line of its own until the 2026-09-27 codegen audit (its S2 item):
    // correct for three languages and FAIL-OPEN for a fourth, which would have
    // been routed to the C++ component-object shape silently, because a string
    // comparison is invisible to the compiler. `class_name` is what selects
    // that shape in the emitter, so a C node that supplied one would emit a
    // C++ body against a struct with no `configure` member. Refuse rather than
    // emit — and make a new `Language` variant a build error here.
    let language = entry_codegen::Lang::parse(&args.lang)?;
    let is_cpp = match language {
        entry_codegen::Lang::Cpp => true,
        entry_codegen::Lang::C => false,
        entry_codegen::Lang::Rust => bail!(
            "codegen entry-node: --lang rust is not this verb's shape — a Rust \
             component registers through `nano_ros_node_register(LANGUAGE RUST)` \
             against its Cargo.toml and boots via `nros::main!`, which is the \
             in-process emitter"
        ),
    };

    if is_cpp && (args.class.is_none() || (args.header.is_none() && !args.factory)) {
        bail!(
            "codegen entry-node --lang {}: --class and one of --header or --factory \
             are required (the entry constructs the component object by name)",
            language.as_str()
        );
    }
    if !is_cpp && (args.class.is_some() || args.header.is_some() || args.factory) {
        bail!(
            "codegen entry-node --lang c: --class/--header do not apply — a C \
             component is reached through its `RCLC_C_COMPONENT` \
             factory/configure seam, keyed on --pkg-sym"
        );
    }

    let node = RegisteredNode {
        board: args.board,
        node_name: args.node_name,
        pkg_sym: args.pkg_sym,
        // phase-469 — the parsed language itself. The canonicalisation this
        // line used to perform (`language.as_str().to_string()`, so an alias
        // like `--lang c++` did not reach a downstream string comparison) is
        // now structural: there is no string for an alias to survive in.
        language,
        class: args.class,
        header: args.header,
        factory: args.factory,
        shape: args.shape,
    };

    let src = node.emit().map_err(|e| eyre!("{e}"))?;
    write_generated_tu(&args.out, &src)
}

/// Phase 219.J — emit the `target_link_libraries` sidecar the cmake
/// fn `include()`s after running codegen. Filters to one
/// `<pkg>_<exec>_component` per unique entry; the cmake target name
/// matches what `nano_ros_node_register()` produces.
fn write_link_libs_sidecar(
    exe_target: &str,
    plan: &entry_codegen::Plan,
    lowered: &nros_entry_lower::LoweredEntry,
    sidecar: &PathBuf,
) -> Result<()> {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Generated by `nros dev codegen entry --emit-link-libs`\n\
         # Source plan: bringup={bringup}, launch={launch}.\n\
         # The Entry pkg auto-links the Node-pkg static libs the launch XML\n\
         # pulled in.",
        bringup = plan.bringup,
        launch = plan.launch_file.display(),
    );
    out.push_str(&format!("target_link_libraries({exe_target} PRIVATE"));
    let mut seen: Vec<String> = Vec::new();
    for n in &plan.nodes {
        let target = n.cmake_link_target();
        if !seen.contains(&target) {
            out.push_str(&format!("\n    {target}"));
            seen.push(target);
        }
    }
    out.push_str(")\n");
    // Issue 1598 moved each spawned sched task's RTOS task stack out of the RTOS heap
    // and into `.bss`, where the entry TU above declares it. The heap a board
    // reserves by default was sized when those stacks still lived in it, so
    // the same bytes ended up reserved twice and a three-sched-task C++ FreeRTOS
    // image overflowed RAM. This states the moved total on the executable;
    // the board decides what its heap default does with it
    // (`NanoRosEntry.cmake`). Absent when the entry reserves no sched task stacks.
    if let Some(bytes) = lowered
        .boot
        .as_ref()
        .and_then(|b| b.task_memory.as_ref())
        .map(|m| m.spawned_bytes())
        .filter(|b| *b > 0)
    {
        let _ = writeln!(
            out,
            "set_property(TARGET {exe_target} PROPERTY NROS_SCHED_TASK_STACKS_BSS_BYTES {bytes})"
        );
    }
    // Issue 2017 (RFC-0108 D6) -- a sched-task entry runs the LEVEL runner, and a
    // level image's kernel must not time-slice a level against an
    // equal-priority task. The setting is compiled into the kernel, not the
    // entry, so the entry states the fact on the executable and the board
    // decides what its kernel build does with it (`NanoRosEntry.cmake`:
    // `NROS_FREERTOS_LEVEL_IMAGE` on FreeRTOS). Absent for a single-executor entry.
    if lowered.boot.as_ref().is_some_and(|b| b.sched_tasks) {
        let _ = writeln!(
            out,
            "set_property(TARGET {exe_target} PROPERTY NROS_LEVEL_IMAGE 1)"
        );
    }
    if let Some(parent) = sidecar.parent() {
        std::fs::create_dir_all(parent)
            .wrap_err_with(|| format!("create sidecar parent `{}`", parent.display()))?;
    }
    std::fs::write(sidecar, out)
        .wrap_err_with(|| format!("write link-libs sidecar `{}`", sidecar.display()))?;
    Ok(())
}

/// The WCET profile the entry's image selects in its `system.toml`, held to
/// its board's platform (the host family runs on `posix`), with the name it
/// selects it by; `None` with no `system.toml` or no image.
fn entry_wcet_profile<'a>(
    system: Option<&'a crate::orchestration::cargo_metadata_schema::SystemToml>,
    image: Option<&str>,
    family: nros_entry_lower::BoardFamily,
) -> Result<Option<crate::orchestration::image_facts::SelectedWcet<'a>>> {
    match system {
        Some(sys) => crate::orchestration::image_facts::wcet_profile(
            sys,
            image,
            Some(crate::orchestration::image_facts::family_platform(family)),
        )
        .map_err(|e| eyre!("codegen entry: {e}")),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The typed entry takes the WCET profile its image selects, held to the
    /// board family's platform: a host profile is the host image's alone.
    #[test]
    fn the_entry_takes_its_images_wcet_profile_on_its_platform() {
        use nros_entry_lower::BoardFamily;
        let sys: crate::orchestration::cargo_metadata_schema::SystemToml = toml::from_str(
            "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             [wcet.profiles.host-x86_64-release]\ncpu = \"x86_64\"\nclock_hz = 0\n\
             profile = \"release\"\nmeasured_at_commit = \"c\"\ncounter_valid = true\n\
             source = \"s\"\n\
             [wcet.select]\napp = \"host-x86_64-release\"\n",
        )
        .unwrap();
        let (name, got) = entry_wcet_profile(Some(&sys), Some("app"), BoardFamily::Linux)
            .expect("the host image may select a host profile")
            .expect("selected");
        assert_eq!(name, "host-x86_64-release");
        assert_eq!(got.cpu, "x86_64");
        let err = entry_wcet_profile(Some(&sys), Some("app"), BoardFamily::Zephyr)
            .expect_err("a host profile on a Zephyr entry is refused")
            .to_string();
        assert!(err.contains("host-x86_64-release"), "{err}");
        assert!(
            entry_wcet_profile(Some(&sys), None, BoardFamily::Zephyr)
                .unwrap()
                .is_none()
        );
        assert!(
            entry_wcet_profile(None, Some("app"), BoardFamily::Zephyr)
                .unwrap()
                .is_none()
        );
    }

    /// A language with no typed entry pack is REFUSED by name, not sent to
    /// the C++ pack.
    ///
    /// Rust is the one language like that today, so it is the test of the
    /// refusal path.
    #[test]
    fn a_language_with_no_typed_entry_emitter_is_refused_by_name() {
        let err = typed_entry_pack(entry_codegen::Lang::Rust)
            .expect_err("rust has no typed entry pack")
            .to_string();
        assert!(
            err.contains("language `rust` has no typed entry emitter"),
            "refusal must name the language and say it has no emitter: {err}"
        );
        // The prefix lists the typed languages, read from the manifests.
        assert!(
            err.starts_with("--typed supports --lang c or cpp (got --lang rust)"),
            "{err}"
        );
    }

    /// Every language either has a typed pack or is refused — none falls
    /// through to a default. Iterates `Language::ALL` so a new variant is
    /// covered without editing this test.
    #[test]
    fn every_language_maps_to_an_emitter_or_a_refusal() {
        for lang in entry_codegen::Lang::ALL {
            match (lang, typed_entry_pack(lang)) {
                (entry_codegen::Lang::C | entry_codegen::Lang::Cpp, Ok(())) => {}
                (_, Ok(())) => panic!("{lang} has a typed pack; add it to this test"),
                (_, Err(err)) => assert!(
                    err.to_string().contains(&format!("language `{lang}`")),
                    "a refusal must name `{lang}`: {err}"
                ),
            }
        }
    }
}
