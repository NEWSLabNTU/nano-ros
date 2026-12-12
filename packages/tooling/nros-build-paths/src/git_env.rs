// The ONE way the CLI's Rust drops a git-repository-local environment before
// spawning `git` — issue 1659, the Rust twin of `scripts/lib/git-hook-env.sh`
// and `scripts/lib/git_hook_env.py` (issues 0986/0988), and sharing their
// identifier, `nros_clear_inherited_git_env`, which is what
// `check-hook-repo-side-effects` credits in every language it reads.
//
// A module of `nros-build-paths` (whose build-script callers spawn `git` too —
// the local-edit probe, RFC-0103 D5), and `include!`d by
// `nros-cli-core/src/source_stamp.rs` (and through it by
// `nros-cli-core/build.rs`), by `nros-launch-resolve/build.rs`, and by
// `cargo-nano-ros`. It lives under `packages/tooling` because that ships in an
// installed SDK root and `packages/cli` does not. So: no inner doc comments
// (`//!` is only legal at the top of a file) and no `use` (it would collide
// with the includer's imports); types are spelled out.
//
// ## What goes wrong without it (measured, issue 1659)
//
// `GIT_DIR` and its family override BOTH a path argument and `git -C`. Under
// `git bisect run`, git exports `GIT_DIR=<repo>/.git/worktrees/<name>`, so
// `git -C packages/cli/third-party/play_launch rev-parse HEAD` answered with
// the SUPERPROJECT's HEAD. `nros` baked that as its play_launch pin, and every
// `nros sync` then refused the resolver with a message that blamed the
// resolver — 25 consecutive bisect steps SKIPped. The same environment reaches
// the CLI from a git hook, and there the store provisioner's `git init <tmp>`
// would write into the caller's repository instead of building a temp one,
// which is issue 0986 itself.
//
// ## Why the list is ASKED of git
//
// `git rev-parse --local-env-vars` is git's own answer to "which variables
// make me act on a different repository". Every hand-written copy of that
// list in this tree had drifted (four in shell, one in Python that cleared
// four names of sixteen and leaked `GIT_OBJECT_DIRECTORY`), so a copy here
// would be a fifth.
//
// The query itself runs with every `GIT_*` variable removed: it touches no
// repository, but an inherited `GIT_DIR` naming a directory that is not one
// makes `rev-parse` die before it answers, and then nothing would be cleared
// in exactly the environment that needs it.
//
// Do NOT call this from code that is SUPPOSED to act on the repository the
// environment names; nothing in the CLI is.

/// The variables an inherited environment uses to point git at a DIFFERENT
/// repository, as git reports them. Empty when no `git` can be run, in which
/// case there is no git spawn to protect either.
pub fn nros_inherited_git_env_vars() -> &'static [String] {
    static VARS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    VARS.get_or_init(|| {
        let mut probe = std::process::Command::new("git");
        probe.args(["rev-parse", "--local-env-vars"]);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                probe.env_remove(key);
            }
        }
        probe
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// Remove the inherited repository-local git environment from `cmd`, so a
/// `git` it runs answers about the repository its ARGUMENTS name. Returns
/// `cmd` for chaining.
#[allow(dead_code)] // each includer uses the half it needs
pub fn nros_clear_inherited_git_env(cmd: &mut std::process::Command) -> &mut std::process::Command {
    for var in nros_inherited_git_env_vars() {
        cmd.env_remove(var);
    }
    nros_git_thread_cap(cmd);
    cmd
}

/// #6475 -- git's own threads at the gate lane's CPU share, as the shell and
/// Python twins do (`scripts/lib/git-hook-env.sh`, `nros_git_thread_cap`).
/// A no-op outside a gate lane (`NROS_GATE_CPU_SHARE` unset). Applied after
/// the clear, which dropped `GIT_CONFIG_COUNT`, so only these settings reach
/// the command: indices from 0, nothing inherited.
#[allow(dead_code)] // each includer uses the half it needs
pub fn nros_git_thread_cap(cmd: &mut std::process::Command) -> &mut std::process::Command {
    let share = match std::env::var("NROS_GATE_CPU_SHARE") {
        Ok(s) if s.parse::<u32>().is_ok_and(|n| n > 0) => s,
        _ => return cmd,
    };
    let keys = ["pack.threads", "grep.threads", "index.threads"];
    for (i, key) in keys.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{i}"), key);
        cmd.env(format!("GIT_CONFIG_VALUE_{i}"), &share);
    }
    cmd.env("GIT_CONFIG_COUNT", keys.len().to_string());
    cmd
}

/// `git` (or the resolved path the caller passes), with the inherited
/// repository-local environment already removed — the spelling every `git`
/// spawn in the CLI goes through.
#[allow(dead_code)] // each includer uses the half it needs
pub fn nros_git_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    nros_clear_inherited_git_env(&mut cmd);
    cmd
}

/// Is `sha` in `tip`'s history, as far as THIS checkout can tell? — the Rust
/// twin of `scripts/lib/git_history.py`'s `ancestry` and the shell
/// `nros_git_ancestry` (issue 1476).
///
/// `Some(true)` counts in any clone: if git finds a path, the path exists.
/// `Some(false)` only from a full history. `None` ("cannot tell here") when the
/// history is truncated (a shallow clone grafts its tip parentless, so
/// `merge-base --is-ancestor` answers NO for a pair the full history relates),
/// when the object is absent from a truncated clone, or when git could not
/// answer at all. A caller must report `None`, never read it as a verdict.
#[allow(dead_code)] // each includer uses the half it needs
pub fn nros_git_ancestry(dir: &std::path::Path, sha: &str, tip: &str) -> Option<bool> {
    let git = |args: &[&str]| {
        nros_git_command("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .ok()
    };
    let truncated = git(&["rev-parse", "--is-shallow-repository"])
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "true");
    let present =
        git(&["cat-file", "-e", &format!("{sha}^{{commit}}")]).is_some_and(|o| o.status.success());
    if !present {
        return if truncated { None } else { Some(false) };
    }
    match git(&["merge-base", "--is-ancestor", sha, tip])?
        .status
        .code()
    {
        Some(0) => Some(true),
        Some(1) if truncated => None,
        Some(1) => Some(false),
        _ => None,
    }
}
