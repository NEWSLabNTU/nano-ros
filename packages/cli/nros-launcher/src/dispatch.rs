//! The launcher: read the pin, ensure that toolchain, `exec` it (RFC-0095 D8,
//! phase-440 W7).
//!
//! ```text
//!   $NROS_HOME/bin/nros   ->  sdk/nros/<newest>/bin/nros     the launcher
//!                              read nros-toolchain.toml
//!                              ensure sdk/nros/<pinned>
//!                              exec  sdk/nros/<pinned>/bin/nros "$@"
//! ```
//!
//! D8 states the whole design in one line — *"1. read the pin; 2. ensure that
//! toolchain exists; 3. `exec` it. Everything else lives in the toolchain's own
//! binary. A shim that does more becomes a shim-versus-toolchain compatibility
//! matrix, which is the problem it exists to avoid — and it must keep working
//! when it is OLDER than what it launches."*
//!
//! ## What "older than what it launches" forces
//!
//! It forces the decision to happen BEFORE clap. An older launcher does not
//! know the newer toolchain's flags, subcommands, or defaults, so anything it
//! parses it can get wrong, and anything it gets wrong it gets wrong for a
//! binary that would have got it right. So [`redispatch`] runs at the top of
//! `main`, reads only `nros-toolchain.toml` and the process's own path, and
//! forwards `argv` byte for byte. There is no arm in this module that inspects
//! a subcommand. That is the property [`decide`] exists to make testable.
//!
//! ## When it does nothing at all, and why each case
//!
//! * **the running binary is not a store toolchain** — a contributor's
//!   `packages/cli/target/**` build. It has no store version ([`pin::running_version`]),
//!   so there is no "am I already the pinned one?" to answer and no launcher
//!   role to play. This also means a contributor never meets dispatch by
//!   accident;
//! * **the cwd is inside a nano-ros checkout** — RFC-0095 D0: a contributor's
//!   nano-ros is their clone at whatever HEAD is, and D5's ownership guard
//!   already refuses a foreign binary there. Dispatching would fight it;
//! * **no pin** — the project floats; `nros build` will write one (D9) and the
//!   binary that writes it is the one that runs;
//! * **the pin names this binary** — the common steady state, and the one that
//!   must cost nothing: one `stat` of the pin file and no exec;
//! * **`NROS_TOOLCHAIN_DISPATCH` is already set** — we ARE the exec'd
//!   toolchain. Without this a pin naming a version whose directory holds a
//!   binary that disagrees about its own version is an exec loop, which is the
//!   one failure mode a launcher must not have.
//!
//! ## Ensure
//!
//! D6's second row makes fetching the toolchain automatic, *conditional on
//! D8's release artifact* — a condition `scripts/install.sh` (phase-431 W4)
//! already meets. So ensure DELEGATES to that installer rather than
//! reimplementing "which asset, which checksum, which prefix" in Rust: the
//! release asset carries it at `share/nros/install.sh`, and this runs it with
//! `NROS_INSTALL_VERSION` set to the pin. One implementation of the fetch, the
//! same argument `cmd::sdk_front` makes for one implementation of the front.
//!
//! A launcher whose asset predates that staging finds no installer and REFUSES,
//! naming the pin, the paths it looked in, and the command that fixes it. That
//! is RFC-0065 D2's shape, and it is the honest answer: a launcher that cannot
//! fetch must not pretend the version is missing for some other reason.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use eyre::{Result, bail};

use crate::pin;

/// Set on the child by [`redispatch`]. Its VALUE is the version that was asked
/// for, so a child that finds it disagreeing with its own store version can say
/// so rather than silently being the wrong toolchain.
pub const DISPATCHED_ENV: &str = "NROS_TOOLCHAIN_DISPATCH";

/// Set on the child beside [`DISPATCHED_ENV`]: the handshake the launcher
/// speaks ([`crate::LAUNCHER_PROTOCOL`]), a `u32`. Absent while
/// [`DISPATCHED_ENV`] is set means a launcher from before the handshake,
/// which is protocol 0.
pub const PROTOCOL_ENV: &str = "NROS_LAUNCHER_PROTOCOL";

/// Set on the child beside [`DISPATCHED_ENV`]: the launcher's own version
/// ([`crate::LAUNCHER_VERSION`]), for the toolchain to name when it refuses
/// one.
pub const LAUNCHER_VERSION_ENV: &str = "NROS_LAUNCHER_VERSION";

/// The deliberate-experiment escape hatch, in the same spelling family as
/// `NROS_SKIP_STALE_CHECK`.
pub const SKIP_ENV: &str = "NROS_SKIP_TOOLCHAIN_DISPATCH";

/// Everything [`decide`] needs, gathered once so the decision itself touches no
/// process state.
#[derive(Clone, Debug)]
pub struct Context {
    /// The running binary.
    pub exe: PathBuf,
    /// Where the project is — the cwd, in production.
    pub cwd: PathBuf,
    /// The store root (`store::root()` in production).
    pub store: PathBuf,
    /// `$NROS_TOOLCHAIN_DISPATCH`, if set.
    pub dispatched: Option<String>,
    /// `$NROS_SKIP_TOOLCHAIN_DISPATCH` is set.
    pub skip: bool,
}

/// What the launcher should do. Every arm names its reason, because "nothing
/// happened" has five causes here and a user debugging one needs to know which.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Carry on in this process. The `&'static str` is why.
    Proceed(&'static str),
    /// Replace this process with `bin`, which is the pinned toolchain.
    Exec { version: String, bin: PathBuf },
    /// The pin names a version this store does not have.
    Missing {
        version: String,
        pin_path: PathBuf,
        looked_in: Vec<PathBuf>,
        /// Which form the pin was written in: a release is fetched by
        /// `install.sh`, a git pin is built from source (issue 2645), and a
        /// path pin is the user's own checkout, which nothing here builds.
        source: pin::PinSource,
    },
}

/// The launcher decision — a pure function of [`Context`] and the filesystem.
///
/// Reads exactly two things off disk: whether a pin file exists on the walk up
/// from `cwd`, and whether the pinned version's binary exists in the store. It
/// never reads `argv`.
pub fn decide(ctx: &Context) -> Result<Decision> {
    if ctx.skip {
        return Ok(Decision::Proceed("$NROS_SKIP_TOOLCHAIN_DISPATCH is set"));
    }
    // The marker is inherited by EVERY descendant, not only by the binary
    // `redispatch` exec'd. A dispatched toolchain's build runs cmake, which
    // runs the `nros` on PATH (the front, a different version), and that
    // process sees the marker too. Treating any marked process as the
    // dispatched one made the front run itself inside a project pinned to
    // another version: `nros model-path` from the newer binary disagreed with
    // the model the pinned one had just written (issue 2168's probe, run
    // 41151393188). So the marker ends the exec loop only for the binary it
    // names, which is that version's own store binary or reports that version.
    if let Some(v) = ctx.dispatched.as_deref()
        && is_dispatched_binary(ctx, v)
    {
        return Ok(Decision::Proceed(
            "this process IS the dispatched toolchain",
        ));
    }
    // A checkout is the contributor audience (RFC-0095 D0). Asked before the
    // pin, because an in-tree workspace may legitimately carry one for a test
    // and it must not aim a contributor at the store.
    if crate::checkout::find_monorepo_root(&ctx.cwd).is_some() {
        return Ok(Decision::Proceed("the cwd is inside a nano-ros checkout"));
    }
    let Some((mine, _origin)) = pin::running_version(&ctx.exe) else {
        return Ok(Decision::Proceed(
            "this binary is not a store toolchain, so it is not a launcher",
        ));
    };
    let Some(p) = pin::find_and_load(&ctx.cwd)? else {
        return Ok(Decision::Proceed("this project names no toolchain"));
    };
    if p.version == mine {
        return Ok(Decision::Proceed("the pin names this binary"));
    }
    match p.installed_bin(&ctx.store) {
        Some(bin) => Ok(Decision::Exec {
            version: p.version,
            bin,
        }),
        None => Ok(Decision::Missing {
            looked_in: p.candidate_bins(&ctx.store),
            version: p.version,
            pin_path: p.path,
            source: p.source,
        }),
    }
}

/// The version this process was dispatched as, when it IS the toolchain a
/// launcher `exec`'d, and `None` otherwise.
///
/// The marker is inherited by every descendant (see [`decide`]), so its
/// presence alone does not say a launcher started THIS process. A toolchain
/// run directly, or reached as a descendant of another one's build, is not
/// judged against a launcher that never started it.
#[must_use]
pub fn dispatched_here() -> Option<String> {
    let version = std::env::var(DISPATCHED_ENV).ok()?;
    let ctx = Context {
        exe: std::env::current_exe().ok()?,
        cwd: std::env::current_dir().ok()?,
        store: crate::store_root::root(),
        dispatched: Some(version.clone()),
        skip: false,
    };
    is_dispatched_binary(&ctx, &version).then_some(version)
}

/// Is the running binary the toolchain a `redispatch` to `version` exec'd?
/// Either it reports that store version, or it IS that version's installed
/// binary (the loop case: a binary whose directory disagrees with what it says
/// about itself).
fn is_dispatched_binary(ctx: &Context, version: &str) -> bool {
    if pin::running_version(&ctx.exe).is_some_and(|(mine, _)| mine == version) {
        return true;
    }
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    // A `path` pin (issue 2645) dispatches to its checkout's own build.
    if let Some(dir) = version.strip_prefix("path:") {
        return canon(&pin::checkout_cli_bin(Path::new(dir))) == canon(&ctx.exe);
    }
    pin::installed_bin(&ctx.store, version).is_some_and(|b| canon(&b) == canon(&ctx.exe))
}

/// The installer this launcher's own release asset carries, if it carries one.
///
/// `<prefix>/share/nros/install.sh`, beside the `share/nros/VERSION` the asset
/// already ships. Not a search of the filesystem and not `$PATH`: the installer
/// that fetches a toolchain must be the one that came with this launcher, or
/// "one implementation of the fetch" is not a claim this can make.
#[must_use]
pub fn bundled_installer(exe: &Path) -> Option<PathBuf> {
    let prefix = exe.parent()?.parent()?;
    let script = prefix.join("share").join("nros").join("install.sh");
    script.is_file().then_some(script)
}

/// D8 job 2, performed: fetch the pinned toolchain through the installer that
/// shipped with this launcher.
///
/// Takes `exe` and `store` rather than a [`Context`], because the STANDALONE
/// launcher ([`crate::launch`]) has the same job to do and a different context
/// type. One implementation of the fetch was the argument for delegating to
/// `install.sh` in the first place; two callers of it is not a reason to grow a
/// second.
///
/// Returns the binary it installed. `Err` names the pin and the remedy — never
/// a bare "not found", because at this point the user has a pin they wrote (or
/// that `nros build` wrote for them) and a store that does not answer it, and
/// the two commands that fix it are different.
pub fn fetch(
    exe: &Path,
    store: &Path,
    version: &str,
    pin_path: &Path,
    looked_in: &[PathBuf],
    source: &pin::PinSource,
) -> Result<PathBuf> {
    match source {
        pin::PinSource::Release => {}
        // Issue 2645: a commit has no release asset, so it is built from
        // source into the store.
        pin::PinSource::Git { url, rev } => {
            return crate::git_pin::install(store, url, rev, pin_path);
        }
        // The user's own checkout: building it is theirs to do, as it is for
        // any contributor, and its stale guard says when it is out of date.
        pin::PinSource::Path(dir) => bail!(
            "{} pins the nano-ros checkout {}, and it has no built CLI at {}.\n\
             Build it there and run again:\n\
             \x20   {}/scripts/bootstrap.sh --no-prompt",
            pin_path.display(),
            dir.display(),
            pin::checkout_cli_bin(dir).display(),
            dir.display()
        ),
    }
    let looked = looked_in
        .iter()
        .map(|p| format!("\n\x20     {}", p.display()))
        .collect::<String>();
    let Some(installer) = bundled_installer(exe) else {
        bail!(
            "this project pins nano-ros {version} and the store does not have it.{looked}\n\
             \x20   pinned by: {}\n\
             This `nros` ships no installer, so it cannot fetch it. Install that \
             version and build again:\n\
             \x20   curl -fsSL https://raw.githubusercontent.com/nano-ros-project/nano-ros/main/scripts/install.sh \
             | sh -s -- --version {version}",
            pin_path.display()
        );
    };
    eprintln!(
        "nros: {version} is pinned by {} and not installed — fetching it ({})",
        pin_path.display(),
        installer.display()
    );
    let status = std::process::Command::new("sh")
        .arg(&installer)
        .arg("--version")
        .arg(version)
        .env("NROS_INSTALL_VERSION", version)
        .status()
        .map_err(|e| eyre::eyre!("running {}: {e}", installer.display()))?;
    if !status.success() {
        bail!(
            "could not install the pinned nano-ros {version} ({} exited {status}).\n\
             \x20   pinned by: {}\n\
             Fix the pin, or install that version by hand.",
            installer.display(),
            pin_path.display()
        );
    }
    pin::installed_bin(store, version).ok_or_else(|| {
        eyre::eyre!(
            "the installer reported success but {version} is still not in the store.{looked}\n\
             \x20   pinned by: {}",
            pin_path.display()
        )
    })
}

/// The whole launcher, for production: gather, decide, act.
///
/// On success it either RETURNS (this process continues as the toolchain) or
/// NEVER RETURNS (it has become the pinned one). Called from `main` before
/// clap — see the module header for why that is not an optimisation.
pub fn redispatch() -> Result<()> {
    let Ok(exe) = std::env::current_exe() else {
        return Ok(());
    };
    let Ok(cwd) = std::env::current_dir() else {
        return Ok(());
    };
    let ctx = Context {
        exe,
        cwd,
        store: crate::store_root::root(),
        dispatched: std::env::var(DISPATCHED_ENV).ok(),
        skip: std::env::var_os(SKIP_ENV).is_some(),
    };
    let bin = match decide(&ctx)? {
        Decision::Proceed(_) => return Ok(()),
        Decision::Exec { bin, .. } => bin,
        Decision::Missing {
            version,
            pin_path,
            looked_in,
            source,
        } => fetch(
            &ctx.exe, &ctx.store, &version, &pin_path, &looked_in, &source,
        )?,
    };
    let version = pin::running_version(&bin)
        .map(|(v, _)| v)
        .unwrap_or_default();
    // GitHub #7793: a user who names one version's binary by its full path and
    // gets another's, because a pin redirected it, must be told. Read off
    // `argv[0]` here, never in `decide`, which stays a function of the
    // filesystem alone. Stderr only: scripted stdout is unchanged.
    if let Some(argv0) = std::env::args_os().next()
        && let Some(named) =
            invoked_store_version(&argv0, &ctx.cwd, std::env::var_os("PATH").as_deref())
        && named != version
        && let Ok(Some(p)) = pin::find_and_load(&ctx.cwd)
    {
        eprintln!("{}", redirect_note(&named, &version, &p.path));
    }
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    exec(&bin, &version, &args)
}

/// The store version of the binary the user NAMED, when they named one.
///
/// `argv[0]` as invoked, made absolute against `cwd` or looked up on `path`,
/// and never canonicalised: the store front `$NROS_HOME/bin/nros` resolves to
/// the newest toolchain's binary, but the user who typed `nros` asked for the
/// launcher, not for that version, so only a path that itself reads
/// `<...>/sdk/nros/<version>/bin/nros` (or `toolchains/<version>`) counts.
#[must_use]
pub fn invoked_store_version(
    argv0: &std::ffi::OsStr,
    cwd: &Path,
    path: Option<&std::ffi::OsStr>,
) -> Option<String> {
    let given = Path::new(argv0);
    let invoked = if given.components().count() > 1 {
        cwd.join(given)
    } else {
        std::env::split_paths(path?)
            .map(|dir| dir.join(given))
            .find(|candidate| candidate.is_file())?
    };
    pin::version_from_store_prefix(&invoked)
}

/// The one line printed when a pin runs a different version from the one the
/// user named (#7793).
#[must_use]
pub fn redirect_note(named: &str, pinned: &str, pin_path: &Path) -> String {
    format!(
        "nros: running {pinned}, not {named}: {} pins {pinned}. \
         Run {named} anyway with {SKIP_ENV}=1, or adopt it with `nros pin {named}`.",
        pin_path.display()
    )
}

/// Become `bin`. Never returns on success.
///
/// `pub` because the standalone launcher binary ends here too — the handover is
/// the one thing both spellings of the launcher must perform identically.
#[cfg(unix)]
pub fn exec(bin: &Path, version: &str, args: &[OsString]) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let err = std::process::Command::new(bin)
        .args(args)
        .env(DISPATCHED_ENV, version)
        .env(PROTOCOL_ENV, crate::LAUNCHER_PROTOCOL.to_string())
        .env(LAUNCHER_VERSION_ENV, crate::LAUNCHER_VERSION)
        .exec();
    Err(eyre::eyre!("exec {}: {err}", bin.display()))
}

#[cfg(not(unix))]
pub fn exec(bin: &Path, version: &str, args: &[OsString]) -> Result<()> {
    let status = std::process::Command::new(bin)
        .args(args)
        .env(DISPATCHED_ENV, version)
        .env(PROTOCOL_ENV, crate::LAUNCHER_PROTOCOL.to_string())
        .env(LAUNCHER_VERSION_ENV, crate::LAUNCHER_VERSION)
        .status()
        .map_err(|e| eyre::eyre!("run {}: {e}", bin.display()))?;
    std::process::exit(status.code().unwrap_or(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_path_into_the_store_names_its_version() {
        let v = invoked_store_version(
            "/store/sdk/nros/nightly-2026-12-24/bin/nros".as_ref(),
            Path::new("/work"),
            None,
        );
        assert_eq!(v.as_deref(), Some("nightly-2026-12-24"));
        let v = invoked_store_version(
            "../store/toolchains/0.6.0-nros9/bin/nros".as_ref(),
            Path::new("/work/proj"),
            None,
        );
        assert_eq!(v.as_deref(), Some("0.6.0-nros9"));
    }

    #[test]
    fn the_store_front_names_no_version() {
        // `$NROS_HOME/bin/nros`: the launcher, whatever it resolves to.
        let v = invoked_store_version("/store/bin/nros".as_ref(), Path::new("/work"), None);
        assert_eq!(v, None);
    }

    #[test]
    fn a_bare_name_is_looked_up_on_path_without_canonicalising() {
        let d = tempfile::tempdir().unwrap();
        let front = d.path().join("bin");
        std::fs::create_dir_all(&front).unwrap();
        std::fs::write(front.join("nros"), "").unwrap();
        let path = std::env::join_paths([front.as_path()]).unwrap();
        assert_eq!(
            invoked_store_version("nros".as_ref(), Path::new("/"), Some(&path)),
            None
        );
        let ver = d.path().join("sdk/nros/nightly-2026-12-20/bin");
        std::fs::create_dir_all(&ver).unwrap();
        std::fs::write(ver.join("nros"), "").unwrap();
        let path = std::env::join_paths([ver.as_path()]).unwrap();
        assert_eq!(
            invoked_store_version("nros".as_ref(), Path::new("/"), Some(&path)).as_deref(),
            Some("nightly-2026-12-20")
        );
    }

    #[test]
    fn the_note_names_both_versions_and_the_pin() {
        let n = redirect_note(
            "nightly-2026-12-24",
            "nightly-2026-12-20",
            Path::new("/p/nros-toolchain.toml"),
        );
        assert!(
            n.contains("running nightly-2026-12-20, not nightly-2026-12-24"),
            "{n}"
        );
        assert!(n.contains("/p/nros-toolchain.toml"), "{n}");
        assert!(n.contains(SKIP_ENV), "{n}");
    }
}
