//! The `nros` standalone binary — Phase 111.A.2.
//!
//! Pure clap dispatch shell. All real work lives in `nros-cli-core`.

use clap::{CommandFactory, FromArgMatches, Parser};
use clap_complete::{CompleteEnv, Shell, generate};
use eyre::Result;
use nros_cli_core::cmd::Cmd;
use std::io;

#[derive(Parser, Debug)]
#[command(
    name = "nros",
    about = "The nano-ros CLI: scaffold, generate, provision SDKs, plan, check, and inspect.",
    long_about = "nros — command-line tool for nano-ros (a lightweight ROS 2 client for \
                  embedded RTOS).\n\n\
                  Quick start:\n  \
                  nros setup <board>   provision a board's toolchains + sources (board-scoped)\n  \
                  nros new <name>      scaffold a project\n  \
                  nros configure       generate msg bindings, models and build settings\n  \
                  nros plan            resolve a launch topology\n  \
                  nros check           check a package, a plan or a workspace\n  \
                  nros doctor          check SDK paths / toolchains / env\n\n\
                  Run `nros toolchain list --available` to see available packages, and \
                  `nros help --all` for the build-system tier as well.",
    version,
    propagate_version = true,
    // `--codegen-version` is answerable with no subcommand, so the subcommand
    // stops being clap-required; this keeps bare `nros` printing help.
    arg_required_else_help = true,
    // phase-569 W4b — `nros <Tab>` offers the workspace's extension verbs too.
    add = clap_complete::engine::SubcommandCandidates::new(
        nros_cli_core::cmd::complete::extension_verbs
    )
)]
struct Cli {
    /// Print the codegen version this binary emits, and exit.
    ///
    /// The compatibility token between this binary's emitted code and the
    /// nano-ros runtime that compiles it — deliberately not a release version.
    /// A codegen-version refusal asks you to compare this number against the
    /// runtime's accepted range.
    // phase-429 W2. Visible, unlike the `codegen-fingerprint` /
    // `source-stamp` seams: the guard's own refusal message tells a user to
    // compare this number against the runtime's accepted range, so the door it
    // names has to be one they can find in `--help`.
    #[arg(long)]
    codegen_version: bool,

    #[command(subcommand)]
    command: Option<Cmd>,
}

fn main() -> Result<()> {
    // Issue 2671 — every cargo `nros` runs, directly or through CMake, Corrosion
    // or west, fetches git dependencies with the git CLI rather than libgit2,
    // whose TLS failed where the CLI passed. Set in this process so each child
    // inherits it, with or without `activate.sh`; a caller's own value wins.
    if let Some((k, v)) =
        nros_cli_core::process_env::cargo_git_fetch_default(|k| std::env::var_os(k))
    {
        // SAFETY: the first statement of `main`, before the runtime, any
        // thread or any child process exists, so no other thread can be
        // reading the environment while it is written.
        unsafe { std::env::set_var(k, v) };
    }
    // A refusal is for the user: it names what to do, not the line of nros
    // that raised it. eyre's default report ends with `Location:
    // nros-cli-core/src/...`, so it is replaced unless the user asked for a
    // backtrace, where the location is wanted.
    if std::env::var_os("RUST_BACKTRACE").is_none() {
        let _ = eyre::set_hook(Box::new(|_| Box::new(UserReport)));
    }
    // phase-552 W2 (RFC-0129 D2) — a refusal built from its diagnostic code is
    // already three finished lines (`error[NROS-…]`, `help`, `explain`), so it
    // prints as it is, without eyre's `Error: ` in front. Anything else, and a
    // refusal under added context, keeps eyre's report.
    match run() {
        Err(e) if nros_cli_core::diag::prints_bare(&e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
        // #5599 -- the contract join's verdict leaves as its own status, so a
        // caller that carries on past other failures (the cmake descriptor
        // writers) can stop on this one. Printed as `main` would print it.
        Err(e) if nros_cli_core::contract_join::is_contract_verdict(&e) => {
            eprintln!("Error: {e:?}");
            std::process::exit(nros_cli_core::contract_join::EXIT_CONTRACT_VERDICT);
        }
        other => other,
    }
}

fn run() -> Result<()> {
    // phase-440 W7 / RFC-0095 D8 — the launcher, BEFORE clap.
    //
    // Not an optimisation and not a style choice: D8 requires this binary to
    // keep working when it is OLDER than the toolchain it launches, and an
    // older binary does not know a newer one's flags. Anything parsed here
    // could be parsed wrong on behalf of a binary that would have got it right,
    // so nothing is parsed here — the decision reads `nros-toolchain.toml` and
    // this process's own path, and `argv` is forwarded byte for byte.
    //
    // Returns when this process should carry on (no pin, the pin names it, a
    // contributor's checkout, a non-store build); otherwise it never returns.
    // RFC-0103 D6 — one store-root variable. Refused before the dispatch,
    // which is the first thing that resolves the store.
    if let Some(e) = nros_cli_core::orchestration::store::retired_in_env() {
        eyre::bail!(e);
    }
    // issue 3073 -- `nros self …` is answered by THIS binary, the fronted one,
    // never handed to a project's pinned release: that release may predate
    // the command, and the command moves this binary, not the pin. The one
    // argv word read before dispatch, and no toolchain subcommand is spelled
    // `self`.
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("self")) {
        nros_cli_core::orchestration::dispatch::redispatch()?;
        // GitHub #5207 -- this process carries on as the toolchain. When a
        // launcher started it, refuse a launcher too old for this release,
        // naming `nros self update` (answered above, so the remedy runs).
        nros_cli_core::launcher_protocol::check()?;
    }
    // phase-569 W4 (RFC-0133 D7) — a `<Tab>`: the shell runs
    // `COMPLETE=<shell> nros …`, and this answers it and exits. After the
    // redispatch, so a pinned toolchain's `nros` answers with its own names;
    // before everything else, so a completion spawns nothing.
    CompleteEnv::with_factory(Cli::command).complete();
    // phase-517 W10 — `nros setup` installs rustup into `~/.cargo` without
    // touching the user's PATH, so every `cargo` this process (or a `cmake` it
    // drives) spawns must find it there. One place, for every spawn site;
    // before clap and before any command spawns a thread.
    nros_cli_core::orchestration::rust_toolchain::expose_cargo_bin();
    // issue 2197 — `$NROS_OFFLINE` reaches every cargo this process spawns.
    nros_cli_core::orchestration::rust_toolchain::expose_offline_to_cargo();
    // RFC-0117 D1: `nros dev` is hidden from `nros --help`, and
    // `nros help --all` is where it is listed; `nros help --aliases [--json]`
    // prints every old spelling and its new one. clap's `help` subcommand
    // takes no flags, so both are answered before clap parses.
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let help_flag = |f: &str| {
        argv.first().map(String::as_str) == Some("help") && argv[1..].iter().any(|a| a == f)
    };
    if help_flag("--aliases") {
        if help_flag("--json") {
            println!("{}", nros_cli_core::cmd::aliases_json());
        } else {
            for (old, new, tier) in nros_cli_core::cmd::all_aliases() {
                println!("nros {old:<26} -> nros {new:<32} ({tier})");
            }
        }
        return Ok(());
    }
    if help_flag("--all") {
        let mut cmd = grouped_help(Cli::command(), true);
        cmd.print_help()?;
        println!();
        cmd.find_subcommand_mut("dev")
            .expect("`nros dev` is a subcommand")
            .clone()
            .bin_name("nros dev")
            .print_help()?;
        // RFC-0119 D7 — the extension verbs this workspace reaches, with their
        // summary and package, and every command refused at discovery.
        let (listed, refused) =
            nros_cli_core::cmd::extension::discover(&nros_cli_core::cmd::extension::workspace());
        let listing = nros_cli_core::cmd::extension::render_listing(&listed);
        if !listing.is_empty() {
            println!("\n{listing}");
        }
        for r in refused {
            eprintln!("warning: {r}");
        }
        return Ok(());
    }
    // RFC-0117 D7 (phase-568 W2): colcon's `--cmake-args A B` is refused
    // before clap, which would only say an `=` is missing, so the message can
    // show the user's own arguments rewritten.
    {
        let argv: Vec<String> = std::env::args().skip(1).collect();
        if let Some(msg) = nros_cli_core::cmd::build::refuse_space_separated_args(&argv) {
            eprintln!("error: {msg}");
            std::process::exit(2);
        }
    }
    let matches = match grouped_help(Cli::command(), false).try_get_matches() {
        Ok(m) => m,
        Err(e) => {
            // phase-527 W4 / RFC-0119 D7 — a verb with no built-in match is
            // looked up as an announced `command`. Only an unknown
            // SUBCOMMAND is: a built-in always wins, and a malformed built-in
            // invocation keeps clap's own error. Returns when no package
            // announces the verb, and clap's error then stands.
            if e.kind() == clap::error::ErrorKind::InvalidSubcommand {
                let argv: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
                nros_cli_core::cmd::extension::dispatch(&argv);
            }
            e.exit()
        }
    };
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    if cli.codegen_version {
        println!("{}", nros_cli_core::abi_guard::EMITTED_VERSION);
        return Ok(());
    }
    let Some(command) = cli.command else {
        // `arg_required_else_help` handles the no-args case inside clap, so
        // this is only reachable if a future flag joins `--codegen-version`.
        Cli::command().print_help()?;
        return Ok(());
    };
    // `completions --static` is answered here (not in nros-cli-core) because
    // generating the script needs the binary's `clap::Command` tree, which
    // lives at the front-end. Without `--static` the core prints the
    // registration line for dynamic completion.
    if let Cmd::Completions(args) = &command
        && args.static_script
    {
        let name = nros_cli_core::cmd::completions::shell(args)?;
        let shell: Shell = name
            .parse()
            .map_err(|e| eyre::eyre!("unsupported shell `{name}`: {e}"))?;
        let mut cmd = Cli::command();
        let bin = cmd.get_name().to_string();
        generate(shell, &mut cmd, bin, &mut io::stdout());
        return Ok(());
    }
    nros_cli_core::run(command)
}

/// The top-level command with RFC-0117 D2's grouped verb list in place of
/// clap's flat one. Subcommand help is untouched. With `with_dev`, `nros dev`
/// is unhidden and listed as a last group (`nros help --all`).
fn grouped_help(cmd: clap::Command, with_dev: bool) -> clap::Command {
    let mut cmd = if with_dev {
        cmd.mut_subcommand("dev", |c| c.hide(false))
    } else {
        cmd
    };
    cmd.build();
    let groups = nros_cli_core::cmd::user::render_groups(&cmd, with_dev);
    cmd.help_template(format!(
        "{{before-help}}{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\n{groups}Options:\n{{options}}{{after-help}}"
    ))
}

/// eyre's default report without its `Location:` block: the error, then each
/// cause, numbered when there is more than one.
struct UserReport;

impl eyre::EyreHandler for UserReport {
    fn debug(
        &self,
        error: &(dyn std::error::Error + 'static),
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        if f.alternate() {
            return std::fmt::Debug::fmt(error, f);
        }
        write!(f, "{error}")?;
        let Some(cause) = error.source() else {
            return Ok(());
        };
        write!(f, "\n\nCaused by:")?;
        let multiple = cause.source().is_some();
        for (n, e) in eyre::Chain::new(cause).enumerate() {
            let lead = if multiple {
                format!("{n:>4}: ")
            } else {
                "    ".to_string()
            };
            let pad = " ".repeat(lead.len());
            for (i, line) in e.to_string().lines().enumerate() {
                write!(f, "\n{}{line}", if i == 0 { &lead } else { &pad })?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod user_report_tests {
    use eyre::WrapErr;

    #[test]
    fn a_report_names_its_causes_and_no_source_location() {
        let _ = eyre::set_hook(Box::new(|_| Box::new(super::UserReport)));
        let r: eyre::Result<()> = Err(eyre::eyre!("the inner cause")).wrap_err("the refusal");
        let shown = format!("{:?}", r.unwrap_err());
        assert_eq!(shown, "the refusal\n\nCaused by:\n    the inner cause");
        assert!(!shown.contains("Location"), "{shown}");
    }

    /// clap checks the whole tree only in a debug build, at startup, so a
    /// collision (an argument spelled like the `--version` that
    /// `propagate_version` gives every subcommand, a repeated name) reaches a
    /// user as a panic in the one verb that has it. Check it once, here.
    #[test]
    fn the_command_tree_passes_clap_s_own_checks() {
        use clap::CommandFactory;
        crate::Cli::command().debug_assert();
    }
}
