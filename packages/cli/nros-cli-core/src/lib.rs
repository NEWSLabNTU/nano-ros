//! Shared library backing the `nros` CLI.
//!
//! `nros-cli` owns the canonical user-facing command surface. Codegen
//! implementation details still live in the `cargo_nano_ros` library until
//! that library is renamed or split.

pub mod abi_guard;
/// issue 2667 — does a built image link an allocator (`nros image check --no-alloc`).
pub mod alloc_scan;
/// issue 3098 — the objects a CMake link command named, which `--tier unified` reads.
pub mod link_inputs;
pub mod process_env;

/// phase-527 W3 (RFC-0119 D5) — the runner and command contract, re-exported
/// so the verbs that resolve a RunPlan or dispatch an extension command
/// (phase-527 W4, phase-528) reach it through the core crate.
pub use nros_extension;

/// phase-478 I7 — what `nros version` prints after the codegen version: the
/// play_launch commit this binary's launch resolution was built against
/// (issue 0409's pin) and the ros-launch-manifest tag its contract grammar
/// comes from. "Which grammar judged this contract" otherwise has no answer
/// from the tool that judged it — the island ran three copies of play_launch
/// at once (gap 2.3).
pub const BUILD_INFO: &str = concat!(
    // GitHub #7793 — and the nano-ros commit a release binary was built from,
    // which the release smoke check compares with the tag it ships under
    // (`dev` for any other build; see build.rs).
    "nano-ros ",
    env!("NROS_CLI_COMMIT"),
    "\nplay_launch ",
    env!("NROS_PLAY_LAUNCH_SHA"),
    "\nros-launch-manifest ",
    env!("NROS_RLM_TAG"),
);

/// phase-383 — `nros build`, the colcon-like builder (RFC-0065).
///
/// Named `builder`, not `build`: `packages/cli/.gitignore` carries a `build/`
/// rule, so a source directory with that name is silently untracked by
/// `git add` AND invisible to ripgrep/fd by default. A negation rule would fix
/// the first and not the second.
pub mod builder;
// Issue 0498 — temp + `rename(2)` for any file a concurrent `nros sync` may
// read. Was a private helper in `cmd/ws.rs` whose doc claimed it was the
// discipline "every other sync-owned file uses"; the metadata sidecar was not
// using it and died mid-sweep on a half-written read.
pub mod atomic_file;
// GitHub #6760.
pub mod batch_burst;
// Issue 2332 — what a correct `nros build`/`nros run` prints: detail only on `-v`.
pub mod build_notes;
pub mod build_output;
pub mod env_build_note;
// RFC-0087 D2 / phase-420 W2 — the `<build_type>` vocabulary. Old spellings and
// new resolve to one build path here, so a reader taught `nros_cargo` does not
// stop understanding the 157 `ament_cargo` packages that W3 has not rewritten
// yet. The table is cross-checked against `cmake/NanoRosPackageXml.cmake` by
// `check-build-type-spelling`, because three readers of one rule is how the
// rmw parity map came to disagree with the vtable by 25 symbols.
pub mod build_type;
/// phase-527 W1 (RFC-0119 D7) — the verbs a `command` package may not take.
pub mod builtin_verbs;
pub mod cmd;
/// phase-454 W12 (RFC-0100 D3) — joining the CONTRACT's per-endpoint QoS onto
/// the rows the metadata probe found, on the ONE key both inventories can
/// state (the topic) and with a per-row REFUSAL wherever that key is not
/// certain.
pub mod contract_join;
/// phase-446 W6 -- the C++ table of each node's declared parameters.
pub mod declared_params_header;
/// phase-552 W2 (RFC-0129 D2) — a refusal is constructed from its diagnostic
/// code: `Diag::X.err(format_args!(..))`.
pub mod diag;
// RFC-0129 D7/D8 (phase-578 W4): refusals at their line, and `nros fix`.
pub mod compat;
/// phase-463 W3 -- the census CHECK: the join of the contract, the census and
/// the derived inventory, one verdict per (node, kind, name). The producer is
/// `cmd::entity_census`; this is the comparison it feeds.
pub mod entity_census;
pub mod fix;
pub mod source_file;
// phase-403 W9 (issue 0965) — the ENTITY inventory: WHICH entities an image
// creates, the half the BOUND inventory (which prices a TYPE) cannot answer.
// Shaped like `rosidl_codegen::bounds` — one data model, three transports —
// rather than as a second inventory mechanism.
pub mod entity_inventory;
/// `nros configure --migrate`'s rewrite of a `system.toml`'s RETIRED knob
/// spellings, over the registry table the configure's refusal reads.
pub mod knob_migrate;
// GitHub #5207: the toolchain refuses a launcher too old for it.
pub mod launcher_protocol;
/// RFC-0120 D4 (phase-530 W2) — where a standalone leaf's entity counts come
/// from: declared, its census (by default for a C/C++ cross leaf), or the
/// written-down defaults. One rule for every reader.
pub mod leaf_census;
/// Issue 0827 — a cargo leaf derives its pool budgets from the metadata probe,
/// through `entity_inventory`'s rules rather than a second copy of them.
pub mod leaf_entity_env;
/// Issue 1125 — the other half of that budget: the zenoh PAYLOAD CLASSES, which
/// need the message-bound inventory as well as the entity one. The cargo-leaf
/// twin of `_nros_bounds_join_subscribed` in `cmake/NanoRosMessageBounds.cmake`.
pub mod leaf_payload_classes;
/// Issue 1233 — the take buffer over the leaf's linked CLOSURE, a THIRD basis
/// that refuses independently of the two above. The cargo-leaf twin of the
/// `NROS_DERIVED_SUBSCRIPTION_BUFFER_SIZE` half of
/// `cmake/NanoRosMessageBounds.cmake`.
pub mod leaf_take_buffer;
/// phase-439 W6 (issue 1252) — the Rust twin of the cmake message-bound
/// composer, so `nros build` can seed the west road's bound fragment before
/// the configure that would otherwise spend a pass deriving it.
pub mod message_bound_knobs;
/// phase-460 W1 (issue 1420) -- the ONE door a consumer opens a resolved
/// SystemModel through: the refusal marker `nros sync` leaves on a refused
/// resolve, and the provenance check that used to live in `cmd/ws.rs` where
/// only sync could call it.
pub mod model_gate;
/// phase-454 W8 (RFC-0100 D9) — `buffer: latest | queue`, the two diagnostics
/// it earns and the rate-derived depth default it selects.
///
/// Deliberately NOT a sizing input in its own right: D9 retracts the earlier
/// draft that made it the `SLOTS` source. What it does is choose a derivation,
/// from the two rates the contract already carries.
pub mod queue_depth;
/// phase-439 W2 (RFC-0094 D1/D2) — stage 3.5, the resolve phase: the one place
/// that decides an image's declared counts, run BEFORE any configure so a
/// reader early in one sees the final answer on its first pass.
pub mod resolve;
/// rlm's grammar migrations over a project's contracts and `system.toml`
/// files (`nros configure --migrate`), and the remedy nros names when the
/// checker refuses an old spelling.
pub mod rlm_migrate;
/// phase-454 W4 (RFC-0100 D4) — the PRODUCER of `build/nros/sizing/<entry>.toml`.
///
/// Joins the three inventories above into the one artifact every backend reads.
/// The schema and the reader are `nros-sizing-descriptor`, a leaf crate, because
/// most of the consumers are build scripts that cannot depend on this one.
pub mod sizing_descriptor;
// Issue 0363 — the freshness predicate, shared verbatim with `build.rs` via
// `include!`. One implementation: the build embeds a stamp, the runtime
// recomputes it. Replaces the mtime comparison that fired on every rebase.
pub(crate) mod configure_stamp;
mod file_lock;
/// phase-569 W4d — the interface types a workspace reaches, for `nros
/// interface` and the completion cache.
pub mod interface_index;
pub mod interface_package;
/// phase-581 W1 (RFC-0140 D4/D5) — the merged configuration catalog: core's
/// registry plus each package's `nros-knobs.toml`, built in memory, and the
/// one read path for a retired spelling on any road.
pub mod knob_catalog;
/// RFC-0119 D4 — reading the workspace's override declarations (`nros.toml [workspace.overrides]`), and the override report.
pub mod provider_overrides;
/// RFC-0094 D3 — which driver builds a package, and whether it is built here.
/// The ONE reader of `<build_type>` for routing; the three sites call it.
pub mod routing;
pub mod source_stamp;
pub mod stale_guard;
// RFC-0118 D8 — the process group, console capture and `--expect` grading
// every target verb shares (`nros run`; `nros flash --monitor` and `nros
// monitor` reuse it).
pub mod target_session;
// phase-578 W2 (RFC-0118 D9) — a fault line's addresses as source lines,
// for every target verb's console.
pub mod fault_lines;
// The host half of the compact log format: a console stream with its
// `\x1bNL1:` records turned back into text from the image's ELF.
pub mod compact_log;
// Issue 0455 — one `scratch_dir` for every unit test in this crate. Nine
// hand-written `temp_dir().join(...)` spellings raced each other; the
// differences between them WERE the bug. Test-only, so it ships nothing.
#[cfg(test)]
mod test_support;
// Phase 219.A — Entry-pkg codegen (`nros codegen entry`). The shared
// pkg-index walk + launch.xml parser also live here so the cmake-fn
// path (`nano_ros_entry(LAUNCH …)`), the Rust proc-macro
// (via `nros-build`'s re-export), and any future C/C++ tooling all
// dispatch through one implementation.
pub mod codegen;
// phase-262 W2 — `launch_parser` extracted to the `nros-launch-parser` leaf crate
// (depends only on nros-pkg-index, not the launch-manifest submodule). Re-exported
// so `nros_cli_core::launch_parser::*` consumers are unchanged.
pub use nros_launch_parser as launch_parser;
pub mod orchestration;
// phase-262 W1 — `pkg_index` extracted to the `nros-pkg-index` leaf crate so the
// nros-macros proc-macro path doesn't pull all of nros-cli-core. Re-exported here
// so every `nros_cli_core::pkg_index::*` consumer (+ `crate::pkg_index` internal
// refs, e.g. launch_parser) is unchanged.
pub use nros_pkg_index as pkg_index;

use eyre::Result;

/// Top-level dispatcher entry point — every binary front-end lands here.
///
/// `argv` is the post-clap parsed command structure. Each variant maps
/// 1:1 to a `nros <verb>` invocation.
/// Issue 0363 B — the stable name used by the stale-guard's allow-list.
///
/// Matched on the ENUM VARIANT, not a user-typed string: a renamed CLI verb
/// then cannot silently fall out of the guarded set, which is the drift that
/// makes allow-lists rot.
/// The `ws` subcommands CMAKE invokes, named apart from the ones a user types.
///
/// phase-413 W2. Phase-431 W1's workspace check asks "did this binary come from
/// the checkout my cwd is in", and for a verb the BUILD SYSTEM runs that
/// question has no meaning: cmake invokes the tool path it was configured with
/// (`-D_NANO_ROS_CODEGEN_TOOL`) from a build OUTPUT directory, which on a
/// runner may sit under an entirely different nano-ros tree. That is what took
/// tier 2 red — `nros codegen resolve-deps` refused a correct, freshly built
/// binary — and the fix exempted the three verbs whose symptom was seen.
///
/// These were the rest of the same class, measured from a foreign checkout:
/// `ws providers`, `ws order`, `ws entity-inventory`, `ws board-facts` and
/// `ws entity-facts` (retired, phase-486) all got `this nros does not belong to the checkout it is
/// being run against`. Their cmake call sites are
/// `NanoRos{Providers,Workspace,EntityInventory,BoardFacts,EntityFacts}.cmake`,
/// none of which sets `WORKING_DIRECTORY`, so every one inherits the cwd that
/// already refused `resolve-deps`.
///
/// TWO OF THEM FAILED SILENTLY, which is why this was worse than another red
/// lane. `nros_resolve_board_facts` and ~~`nros_read_entity_facts`~~ (retired
/// since) degraded a refusal to
/// `message(STATUS …)` + `return()` and let the build continue with an EMPTY
/// facts environment — the 0460 class, a knob that reaches one lane and not the
/// other, and unobservable in a log that only echoes a failed leaf's tail.
///
/// They stay in `command_is_guarded`, so the STALENESS question — the one that
/// protects a build-time emitter — still applies. Only the cwd question drops.
/// The sweep, re-runnable:
///
/// ```text
/// grep -rhoE '\bws [a-z-]+' cmake/ --include='*.cmake' | sort -u
/// ```
///
/// It reports seven; `ws model-dims` appears only inside comments (so does the
/// retired `ws check-board-projections`, in prose that outlived it), so the
/// invoked set is smaller than the grep's.
fn ws_cmd_name(args: &cmd::ws::Args) -> &'static str {
    match args.command {
        // phase-506 W4a (RFC-0071 D9) added `SeedLock`: cmake seeds a generated
        // image crate's lock from a build directory, which may sit under
        // another checkout.
        // phase-439 W4 added `RmwDispatch`: cmake ASKS for the rmw descriptor
        // row instead of being generated at, so the verb runs from a build
        // directory that may sit under a different checkout (issue 1166). The
        // cwd question is meaningless there; the STALENESS guard still applies.
        // phase-445 W3 added `LeafSystem`: `find_package(nano_ros)` asks it for
        // a C/C++ leaf's deployment from its build directory.
        // phase-454 W4 added `SizingDescriptor`: `nros_sizing_descriptor_read()`
        // asks it for the RFC-0100 D4 artifact at configure time, from whatever
        // build directory the consumer configured in.
        // phase-463 W4 added `EntityCensus`: an RTOS image's configure asks it
        // whether the census still describes the code
        // (`_nros_entry_require_fresh_census` in `cmake/NanoRosEntry.cmake`),
        // and a cross build directory is exactly the case that sits under
        // another checkout.
        // Issue 2085 added `CentralPatch`: the CMake runtime umbrella
        // (`cmake/NanoRosRuntimeCrate.cmake`) asks it at configure time for the
        // `[patch.crates-io]` table its members' `version = "*"` deps need.
        // #7241 added `CheckLock`: cmake asks whether a generated cargo root's
        // lock is already on the registry pins before it reseeds it
        // (`nros_seed_cargo_lock` in `cmake/NanoRosCli.cmake`), from the same
        // build directories `SeedLock` runs in.
        cmd::ws::Sub::CentralPatch(_)
        | cmd::ws::Sub::Providers(_)
        | cmd::ws::Sub::Order(_)
        | cmd::ws::Sub::BoardFacts(_)
        | cmd::ws::Sub::EntityInventory(_)
        | cmd::ws::Sub::LeafSystem(_)
        | cmd::ws::Sub::RmwConfig(_)
        | cmd::ws::Sub::SessionProperties(_)
        | cmd::ws::Sub::SizingDescriptor(_)
        | cmd::ws::Sub::WestLeafSizing(_)
        | cmd::ws::Sub::RmwDispatch(_)
        | cmd::ws::Sub::SeedLock(_)
        | cmd::ws::Sub::CheckLock(_)
        | cmd::ws::Sub::EntityCensus(_)
        | cmd::ws::Sub::DeviceStub(_) => "ws-build",
        _ => "ws",
    }
}

/// A statement's retired build variable set in the shell, refused naming the
/// statement (`nros_zephyr_build::retired_statement_env_set`).
fn refuse_retired_statement_env(env: &dyn Fn(&str) -> Option<String>) -> eyre::Result<()> {
    let set = nros_zephyr_build::retired_statement_env_set(env);
    if set.is_empty() {
        return Ok(());
    }
    Err(eyre::eyre!(
        "a retired build variable is set in this shell:\n  {}",
        set.join("\n  ")
    ))
}

fn cmd_name(cmd: &cmd::Cmd) -> &'static str {
    match cmd {
        // phase-530 W1 — `sync` lowers to `configure` before this is asked
        // (`cmd::lower`), so `configure` is the one arm both spellings reach.
        cmd::Cmd::Configure(_) => "configure",
        cmd::Cmd::Plan(_) => "plan",
        cmd::Cmd::Ws(a) => ws_cmd_name(a),
        cmd::Cmd::Codegen(_) => "codegen",
        cmd::Cmd::CodegenSystem(_) => "codegen-system",
        cmd::Cmd::ModelPath(_) => "model-path",
        cmd::Cmd::SystemTomlExpand(_) => "system-toml",
        cmd::Cmd::SdkPath(_) => "sdk-path",
        cmd::Cmd::SdkFront(_) => "sdk-front",
        cmd::Cmd::SdkRoot(_) => "sdk-root",
        cmd::Cmd::GenerateRust(_) => "generate-rust",
        cmd::Cmd::Setup(_) => "setup",
        // Everything else stays runnable on a stale binary ON PURPOSE —
        // `doctor` above all, since diagnosing a broken checkout is exactly
        // when you have one.
        _ => "unguarded",
    }
}

/// Whether `cmd` was given `--offline` (issue 2444). Every command with the
/// flag is listed: a new one is added here, or its flag reaches only the
/// cargo commands it assembles itself.
fn offline_flag(cmd: &cmd::Cmd) -> bool {
    match cmd {
        cmd::Cmd::Build(a) => a.offline,
        cmd::Cmd::Sync(a) | cmd::Cmd::Configure(a) => a.sync.offline,
        cmd::Cmd::Dev(cmd::dev::Args {
            noun: cmd::dev::Noun::Bindings(a),
            ..
        }) => a.sync.offline,
        cmd::Cmd::Ws(cmd::ws::Args {
            command:
                cmd::ws::Sub::EntityCensus(cmd::entity_census::EntityCensusArgs {
                    command: cmd::entity_census::Sub::Take(a),
                }),
        }) => a.offline,
        _ => false,
    }
}

pub fn run(cmd: cmd::Cmd) -> Result<()> {
    // Issue 0363 B — self-check BEFORE dispatch. The equivalent shell guard in
    // `scripts/build/cargo.sh` only covers callers that go through `just`;
    // `activate.sh` puts this binary straight on PATH, so `nros sync` — the
    // documented recovery — bypassed it entirely.
    // RFC-0117: a `nros dev` command becomes the command its old spelling
    // parses to, so the stale guard and the dispatch below see one command
    // for both spellings.
    // An old user-tier spelling notes its new one, on a terminal only
    // (RFC-0117 D5), except a RETIRING one (`sync`), which warns always; the
    // lowering below erases which spelling was typed.
    {
        use std::io::IsTerminal;
        let stderr = std::io::stderr();
        cmd::user::note_old_spelling(&cmd, stderr.is_terminal(), &mut stderr.lock());
    }
    let cmd = cmd::lower(cmd);
    // issue 2444 — `--offline` is `$NROS_OFFLINE` for the whole process, so it
    // reaches every cargo a stage spawns, the metadata probe's included.
    orchestration::rust_toolchain::expose_offline_flag(offline_flag(&cmd));
    if let Err(msg) = stale_guard::refuse_if_stale(cmd_name(&cmd)) {
        return Err(eyre::eyre!("{msg}"));
    }
    // phase-581 W6 (RFC-0140 D4) -- `nros build` / `nros configure` refuse a
    // statement's retired build variable in their shell (`NROS_DOMAIN_ID`)
    // before anything runs, so the refusal reaches the user whole instead of
    // as a build script's exit status deep in a probe or a cargo run (the
    // build scripts refuse it too, for a build `nros` did not start).
    if matches!(cmd, cmd::Cmd::Build(_) | cmd::Cmd::Configure(_)) {
        refuse_retired_statement_env(&|k| std::env::var(k).ok())?;
    }
    match cmd {
        cmd::Cmd::Build(args) => cmd::build::run(args),
        cmd::Cmd::Run(args) => cmd::run_plan::run(args),
        cmd::Cmd::Materialize(args) => cmd::materialize::run(args),
        cmd::Cmd::ImageFacts(args) => cmd::image_facts::run(args),
        cmd::Cmd::ImageAdapter(args) => cmd::materialize::run_adapter(args),
        cmd::Cmd::New(args) => cmd::new::run(*args),
        cmd::Cmd::Generate(args) => cmd::generate::run(args),
        cmd::Cmd::Interface(args) => cmd::interface::run(args),
        cmd::Cmd::List(args) | cmd::Cmd::Package(cmd::PackageArgs::List(args)) => {
            cmd::ws::run(cmd::ws::Args {
                command: cmd::ws::Sub::List(args),
            })
        }
        cmd::Cmd::Clean(args) => cmd::ws::run(cmd::ws::Args {
            command: cmd::ws::Sub::Clean(args),
        }),
        cmd::Cmd::Graph(args) => cmd::graph::run(args),
        cmd::Cmd::Flash(args) => cmd::flash::run(args),
        cmd::Cmd::Monitor(args) => cmd::monitor::run(args),
        cmd::Cmd::Test(args) => cmd::test::run(args),
        cmd::Cmd::Bench(args) => cmd::bench::run(args),
        cmd::Cmd::Debug(args) => cmd::reserved::run("debug", args),
        cmd::Cmd::GenerateRust(args) => cmd::generate::run_rust(args),
        cmd::Cmd::CodegenFingerprint => {
            println!("{}", rosidl_codegen::codegen_fingerprint());
            Ok(())
        }
        cmd::Cmd::SourceStamp => match stale_guard::stamp_pair() {
            None => {
                println!("source-stamp: n/a (not a per-checkout binary, or built outside git)");
                Ok(())
            }
            Some((built, current)) if built == current => {
                println!("source-stamp: fresh ({built})");
                Ok(())
            }
            Some((built, current)) => Err(eyre::eyre!(
                "source-stamp: STALE — built from {built}, sources are now {current}.\n\
                 Rebuild: ./scripts/bootstrap.sh   (contributors: just setup-cli)"
            )),
        },
        cmd::Cmd::PlanningStamp => match stale_guard::planning_stamp_now() {
            Some(stamp) => {
                println!("{stamp}");
                Ok(())
            }
            None => Err(eyre::eyre!(
                "planning-stamp: n/a (not a per-checkout binary, built outside git, \
                 or no packages/cli/cli-planning-set.txt)"
            )),
        },
        // `Sync` lowers to `Configure` above; this arm is for a caller that
        // dispatches without lowering.
        cmd::Cmd::Sync(args) | cmd::Cmd::Configure(args) => cmd::configure::run(args),
        cmd::Cmd::GeneratePx4Msgs(a) => {
            cmd::extension::run_alias("px4", "msgs", a.args, "nros_px4_tools")
        }
        cmd::Cmd::Codegen(args) => cmd::codegen::run(args),
        cmd::Cmd::CodegenSystem(args) => cmd::codegen_system::run(args),
        cmd::Cmd::ModelPath(args) => cmd::model_path::run(args),
        cmd::Cmd::SystemTomlExpand(args) => cmd::system_toml_expand::run(args),
        cmd::Cmd::SdkPath(args) => cmd::sdk_path::run(args),
        cmd::Cmd::Locate(args) => cmd::locate::run(args),
        cmd::Cmd::SdkFront(args) => cmd::sdk_front::run(args),
        cmd::Cmd::SdkRoot(args) => cmd::sdk_root::run(args),
        // phase-440 W6 — deliberately NOT in `cmd_name`'s guarded set. These
        // report on and repair the STORE, which is not a fact about any
        // checkout, and a store verb has to work on the day the binary is stale
        // for the same reason `doctor` does: that is when you are looking.
        cmd::Cmd::Store(args) => cmd::store::run(args),
        cmd::Cmd::Toolchain(args) => cmd::toolchain::run(args),
        cmd::Cmd::Pin(args) => cmd::pin::run(args),
        cmd::Cmd::SelfCmd(args) => cmd::self_update::run(args),
        cmd::Cmd::Update(args) => cmd::update::run(args),
        cmd::Cmd::Profile(verb) => cmd::profile::run_user(verb),
        cmd::Cmd::Metadata(args) => cmd::metadata::run(args),
        cmd::Cmd::Plan(args) => cmd::plan::run(args),
        cmd::Cmd::Check(args) => cmd::check::run(args),
        cmd::Cmd::Explain(args) => cmd::explain::run(args),
        cmd::Cmd::Rt(verb) => cmd::rt::run(verb),
        cmd::Cmd::Fix(args) => cmd::fix::run(args),
        cmd::Cmd::Config(args) => cmd::config::run(args),
        cmd::Cmd::Setup(args) => cmd::setup::run(args),
        cmd::Cmd::Init(args) => cmd::init::run(args),
        cmd::Cmd::Doctor(args) => cmd::doctor::run(args),
        cmd::Cmd::Board(args) => cmd::board::run(args),
        cmd::Cmd::Rmw(args) => cmd::rmw::run(args),
        cmd::Cmd::Knob(args) => cmd::knob::run(args),
        cmd::Cmd::Code(args) => cmd::code_verb::run(args),
        cmd::Cmd::Trace(args) => cmd::trace::run(args),
        cmd::Cmd::Platform(args) => cmd::platform_verb::run(args),
        cmd::Cmd::Runner(args) => cmd::runner_verb::run(args),
        cmd::Cmd::Template(args) => cmd::template_verb::run(args),
        cmd::Cmd::Search(args) => cmd::search::run(args),
        cmd::Cmd::Image(args) => cmd::image_verb::run(args),
        cmd::Cmd::Ws(args) => cmd::ws::run(args),
        cmd::Cmd::Dev(a) => cmd::dev::run_unlowered(a),
        cmd::Cmd::Version => cmd::version::run(),
        cmd::Cmd::Completions(args) => cmd::completions::run(args),
        #[cfg(feature = "release")]
        cmd::Cmd::Release(args) => cmd::release::run(args),
    }
}

#[cfg(test)]
mod offline_flag_tests {
    use super::{cmd, offline_flag};
    use clap::{FromArgMatches, Subcommand};

    fn parse(argv: &[&str]) -> cmd::Cmd {
        let app = cmd::Cmd::augment_subcommands(clap::Command::new("nros"));
        let m = app
            .try_get_matches_from(std::iter::once("nros").chain(argv.iter().copied()))
            .expect("parses");
        cmd::Cmd::from_arg_matches(&m).expect("a command")
    }

    /// issue 2444 — every command that takes `--offline` reports it, so the
    /// flag becomes `$NROS_OFFLINE` for the whole process; without it, none.
    #[test]
    fn every_offline_flag_is_seen_before_dispatch() {
        for argv in [
            &["build", "--offline"][..],
            &["configure", "--offline"],
            &["dev", "bindings", "--offline"],
            &["ws", "entity-census", "take", "--image", "x", "--offline"],
        ] {
            assert!(offline_flag(&parse(argv)), "{argv:?}");
            let without: Vec<&str> = argv.iter().copied().filter(|a| *a != "--offline").collect();
            assert!(!offline_flag(&parse(&without)), "{without:?}");
        }
    }
}

#[cfg(test)]
mod retired_statement_env_tests {
    /// phase-581 W6 -- `NROS_DOMAIN_ID` in the shell stops `nros build` naming
    /// `[system] domain_id`; unset (or empty) it does not.
    #[test]
    fn an_exported_domain_id_is_refused_naming_the_statement() {
        let set = |k: &str| (k == "NROS_DOMAIN_ID").then(|| "7".to_string());
        let e = super::refuse_retired_statement_env(&set)
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("NROS_DOMAIN_ID") && e.contains("`[system]`"),
            "{e}"
        );
        assert!(super::refuse_retired_statement_env(&|_| None).is_ok());
        assert!(super::refuse_retired_statement_env(&|_| Some(String::new())).is_ok());
    }
}
