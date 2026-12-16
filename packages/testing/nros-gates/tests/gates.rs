//! Every gate as a nextest test (phase-543).
//!
//! nextest drives a `harness = false` binary through three calls, which is the
//! whole protocol this implements:
//!
//! * `--list --format terse` prints `<name>: test`, one line per test;
//! * `--list --format terse --ignored` prints the ignored subset: the tests
//!   out of the lane's scope (`NROS_GATE_LANE`, `.config/gate-lanes.toml`), so
//!   nextest shows them as not run, by name, and never counts them as passed;
//! * `<name> --exact --nocapture` runs one test.
//!
//! A test name is `<tier>::<just target>`, e.g. `fast::check::cli-old-spellings`,
//! or `<tier>::<just target>#<unit>` for one part of a `[group('units')]` gate
//! (`build::check::scaffold-builds#rust_project_talker`), which runs with
//! `NROS_GATE_UNIT=<unit>`. The rest after the tier IS the `just` target, so
//! running a test needs no second lookup and cannot disagree with the listing.
//! The listing comes from `scripts/check/check-gate-lists.py --list tests`, the
//! same derivation the old runner read (issue 1072).
//!
//! A gate runs as `just <target>` from the checkout root, with the environment
//! nextest set for THIS process removed: several build gates run their own
//! `cargo nextest`, and an inherited `NEXTEST_*` would steer it.
//!
//! A gate under this harness never passes by skipping (phase-543 W3). It gets
//! its own skip ledger (`NROS_GATE_SKIP_LEDGER`, written by
//! `scripts/build/check-skip.sh`) and `NROS_CHECK_SKIP_STRICT=1`; anything in
//! the ledger afterwards fails the test, even when the gate exited 0.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

/// The checkout this harness was built from: `packages/testing/nros-gates`
/// is three levels below its root.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("nros-gates sits three levels below the checkout root")
        .to_path_buf()
}

/// Every test with the reason it is out of the lane's scope (`None` = in
/// scope), from the one derivation. Unset `NROS_GATE_LANE` claims everything.
fn gates(root: &Path) -> Result<Vec<(String, Option<String>)>, String> {
    let mut cmd = Command::new("python3");
    cmd.arg("scripts/check/check-gate-lists.py")
        .args(["--list", "tests"])
        .current_dir(root);
    if let Ok(lane) = std::env::var("NROS_GATE_LANE")
        && !lane.is_empty()
    {
        cmd.args(["--lane", &lane]);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("cannot run python3: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "check-gate-lists.py --list tests failed ({}):\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let text = String::from_utf8(out.stdout).map_err(|e| e.to_string())?;
    let mut v = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let (name, why) = match line.split_once('\t') {
            Some((n, w)) => (n, Some(w.to_string())),
            None => (line, None),
        };
        target_of(name).ok_or_else(|| format!("malformed test name `{name}`"))?;
        v.push((name.to_string(), why));
    }
    if v.is_empty() {
        // An empty list is a broken derivation, never "no gates": refuse
        // rather than let nextest report a green run over nothing.
        return Err("check-gate-lists.py listed no gates".into());
    }
    Ok(v)
}

/// `fast::check::x` -> (`check::x`, None); `build::check::x#u` -> (`check::x`,
/// Some(`u`)).
fn target_of(name: &str) -> Option<(&str, Option<&str>)> {
    let (tier, rest) = name.split_once("::")?;
    let (target, unit) = match rest.split_once('#') {
        Some((t, u)) if !u.is_empty() => (t, Some(u)),
        Some(_) => return None,
        None => (rest, None),
    };
    (!tier.is_empty() && !target.is_empty()).then_some((target, unit))
}

/// A red verdict, with its reason on stderr.
fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("nros-gates: {msg}");
    ExitCode::FAILURE
}

/// phase-584 W3 -- the harness's own test of [`precondition_in`], listed in
/// every lane as [`SELF_TEST`] so the negative control runs on every run: no
/// directory, no record, and a failed record are each red, and only a
/// recorded 0 passes.
const SELF_TEST: &str = "self::precondition-verdicts";

fn self_test() -> ExitCode {
    let dir = std::env::temp_dir().join(format!("nros-gates-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail(format_args!(
            "{SELF_TEST}: cannot make {}: {e}",
            dir.display()
        ));
    }
    let n = "precondition::check::p";
    let t = "check::p";
    let red = |c: ExitCode| c != ExitCode::SUCCESS;
    let unread = shared_state_sites_without_host_tmpdir(&repo_root());
    let unread_msg = format!(
        "a shared-state dir is spelled where NROS_HOST_TMPDIR is never read, so \
         under a per-gate TMPDIR it stops being shared: {}",
        unread.join(", ")
    );
    let mut bad = Vec::new();
    if !red(precondition_in(n, t, None)) {
        bad.push("no NROS_GATE_PRECONDITIONS passed");
    }
    if !red(precondition_in(n, t, Some(dir.clone().into()))) {
        bad.push("no record passed");
    }
    let _ = std::fs::write(dir.join("p.rc"), "3\n");
    if !red(precondition_in(n, t, Some(dir.clone().into()))) {
        bad.push("a failed record (rc=3) passed");
    }
    let _ = std::fs::write(dir.join("p.rc"), "0\n");
    if red(precondition_in(n, t, Some(dir.clone().into()))) {
        bad.push("a recorded 0 failed");
    }
    // The TMPDIR guard: an empty dir is clean, and a leftover is reported with
    // the line that spells its prefix.
    let tmp = dir.join("tmp");
    let _ = std::fs::create_dir_all(&tmp);
    let root = repo_root();
    if !leftovers(&root, &tmp).is_empty() {
        bad.push("an empty TMPDIR reported a leftover");
    }
    // Split so this file does not spell the whole name: the guard tries the
    // whole name first, and would then credit this line instead.
    let _ = std::fs::create_dir_all(tmp.join(concat!("phase-status-", "selftest-k3j9q")));
    let left = leftovers(&root, &tmp);
    if left.len() != 1 || !left[0].contains("scripts/check-phase-item-status.py:") {
        bad.push("a leftover was not reported with the line that made it");
    }
    if !unread.is_empty() {
        bad.push(unread_msg.as_str());
    }
    // The config's exact-name filters: one naming no gate is a stale entry
    // (a renamed or retired recipe) that nextest would match to nothing.
    let config_names = match gates(&root) {
        Ok(listed) => {
            let listed: Vec<String> = listed.into_iter().map(|(n, _)| n).collect();
            config_names_without_gate(&root, &listed)
        }
        Err(e) => vec![e],
    };
    let config_msg = format!(
        "the harness's nextest config names a test that lists no gate: {}",
        config_names.join(", ")
    );
    if !config_names.is_empty() {
        bad.push(config_msg.as_str());
    }
    if config_names_in("test(=fast::x) | test(=nope::y)", &["fast::x".into()]) != ["nope::y"] {
        bad.push("a config filter naming no gate was not reported");
    }
    let _ = std::fs::remove_dir_all(&dir);
    if bad.is_empty() {
        ExitCode::SUCCESS
    } else {
        fail(format_args!("{SELF_TEST}: {}", bad.join("; ")))
    }
}

/// Every `test(=<name>)` in the harness's own nextest config whose name is not
/// in `listed`. nextest matches such a filter to nothing and says nothing, so a
/// renamed gate would silently lose its override or its test-group.
fn config_names_without_gate(root: &Path, listed: &[String]) -> Vec<String> {
    let path = root.join("packages/testing/nros-gates/.config/nextest.toml");
    match std::fs::read_to_string(&path) {
        Ok(text) => config_names_in(&text, listed),
        Err(e) => vec![format!("cannot read {}: {e}", path.display())],
    }
}

fn config_names_in(text: &str, listed: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("test(=") {
        rest = &rest[at + "test(=".len()..];
        let Some(end) = rest.find(')') else { break };
        let name = &rest[..end];
        if !listed.iter().any(|l| l == name) && !out.iter().any(|o: &String| o == name) {
            out.push(name.to_string());
        }
        rest = &rest[end..];
    }
    out
}

/// phase-584 W3 (RFC-0131 D3) -- a lane precondition's test. The lane wrapper
/// (`scripts/build/gate-lane.sh`) ran `just <target>` before nextest started
/// and recorded `<name>.rc` and `<name>.log` in `NROS_GATE_PRECONDITIONS`, a
/// directory of that run. This reports the record and never runs the recipe,
/// so a precondition runs once and races no gate. No directory, or no record,
/// is red: a precondition nobody ran never reads as a pass.
fn precondition(name: &str, target: &str) -> ExitCode {
    precondition_in(name, target, std::env::var_os("NROS_GATE_PRECONDITIONS"))
}

fn precondition_in(name: &str, target: &str, dir: Option<OsString>) -> ExitCode {
    let Some(dir) = dir else {
        return fail(format_args!(
            "`{name}` reports a lane precondition, and NROS_GATE_PRECONDITIONS is unset: \
             run the lane through its wrapper (`just check lane <lane>`), which runs it"
        ));
    };
    let gate = target.strip_prefix("check::").unwrap_or(target);
    let dir = PathBuf::from(dir);
    let rc = match std::fs::read_to_string(dir.join(format!("{gate}.rc"))) {
        Ok(rc) => rc,
        Err(e) => {
            return fail(format_args!(
                "`{name}`: no verdict recorded in {} ({e}); the wrapper did not run it",
                dir.display()
            ));
        }
    };
    let log = std::fs::read_to_string(dir.join(format!("{gate}.log"))).unwrap_or_default();
    print!("{log}");
    match rc.trim() {
        "0" => ExitCode::SUCCESS,
        other => fail(format_args!("precondition `{target}` failed (rc={other})")),
    }
}

fn run(root: &Path, name: &str, target: &str, unit: Option<&str>) -> ExitCode {
    let ledger = std::env::temp_dir().join(format!(
        "nros-gate-skips-{}-{}",
        std::process::id(),
        name.replace([':', '/', '#', '@'], "_")
    ));
    let _ = std::fs::remove_file(&ledger);
    let tmp = gate_tmpdir();
    let mut cmd = Command::new("just");
    cmd.arg(target)
        .current_dir(root)
        // Every gate gets its own empty TMPDIR, and anything left in it fails
        // the gate (`leftovers`): a scratch dir nobody removes is a leak that
        // repeats on every push on every host.
        .env("TMPDIR", &tmp)
        // State that must be SHARED across concurrent processes (the test
        // domain claims, the build-guard locks) cannot live in a private
        // TMPDIR, or two gates would each see an empty claim dir and pick
        // the same domain. Those sites read the host's temp dir from here.
        .env("NROS_HOST_TMPDIR", host_tmpdir())
        .env_remove("NROS_GATE_LIST_UNITS")
        .env("NROS_GATE_SKIP_LEDGER", &ledger)
        // The ledger and strict mode belong to THIS checkout's gates; a gate's
        // nested subject in a scratch checkout keeps its own
        // (`scripts/build/check-skip.sh`, `_nros_check_skip_nested`).
        .env("NROS_GATE_SKIP_ROOT", root)
        .env("NROS_CHECK_SKIP_STRICT", "1")
        // phase-489 W13: every process below this gate carries its test name,
        // so the lane's load sampler (`scripts/build/run-load-sampler.py`) can
        // name a gate that runs more processes than its weight.
        .env("NROS_GATE_TEST", name);
    match unit {
        Some(u) => cmd.env("NROS_GATE_UNIT", u),
        None => cmd.env_remove("NROS_GATE_UNIT"),
    };
    let inherited: Vec<OsString> = std::env::vars_os()
        .map(|(k, _)| k)
        .filter(|k| k.to_string_lossy().starts_with("NEXTEST"))
        .collect();
    for k in inherited {
        cmd.env_remove(k);
    }
    let status = cmd.status();
    let left = leftovers(root, &tmp);
    let _ = std::fs::remove_dir_all(&tmp);
    let skipped = std::fs::read_to_string(&ledger).unwrap_or_default();
    let _ = std::fs::remove_file(&ledger);
    if !skipped.trim().is_empty() {
        return fail(format_args!(
            "[UNMET PRECONDITION] `{name}` skipped instead of running:\n{}\n  A skip is \
             never a pass. Provision what it needs, or declare it on the recipe with \
             `[group('needs:<cap>')]` so a lane that lacks it leaves the gate out of \
             scope (.config/gate-lanes.toml).",
            skipped.trim_end()
        ));
    }
    match status {
        Ok(s) if s.success() && left.is_empty() => ExitCode::SUCCESS,
        Ok(s) if s.success() => fail(format_args!(
            "gate `{target}` passed and left {} entr{} in its TMPDIR:\n{}\n  A scratch \
             directory must be removed by whoever made it: a `TemporaryDirectory` or a \
             `trap ... EXIT`, or for a per-process root in a Rust test binary \
             `nros_launcher::test_support::remove_at_exit`. One host collected 44,920 \
             of these and ran out of filesystem metadata.",
            left.len(),
            if left.len() == 1 { "y" } else { "ies" },
            left.join("\n")
        )),
        Ok(s) => fail(format_args!(
            "gate `{target}` failed: {s}{}",
            leak_note(&left)
        )),
        Err(e) => fail(format_args!("cannot run `just {target}`: {e}")),
    }
}

/// Names (or name prefixes) of what concurrent processes must SHARE under
/// the host's temp dir: the test domain claims, the build-guard locks and
/// the header-regeneration lockfiles. Every file that spells one must also
/// read `NROS_HOST_TMPDIR`, or a gate's private TMPDIR would give it a
/// private copy. Add a name here when a new one appears.
const SHARED_STATE_DIRS: &[&str] = &[
    "nros-test-domain-claims",
    "nros-build-guards",
    "nros-cbindgen-header-",
];

/// Files that spell a [`SHARED_STATE_DIRS`] name or prefix and never mention
/// `NROS_HOST_TMPDIR`.
fn shared_state_sites_without_host_tmpdir(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for name in SHARED_STATE_DIRS {
        let Ok(o) = Command::new("git")
            .args(["grep", "-l", "-F", "-e", name, "--"])
            .args([
                "*.rs", "*.sh", "*.h", "*.hpp", "*.c", "*.cpp", "*.py", "*.just",
            ])
            .current_dir(root)
            .output()
        else {
            out.push(format!("(git grep failed for {name})"));
            continue;
        };
        for f in String::from_utf8_lossy(&o.stdout).lines() {
            let text = std::fs::read_to_string(root.join(f)).unwrap_or_default();
            if !text.contains("NROS_HOST_TMPDIR") && !out.iter().any(|x| x == f) {
                out.push(f.to_string());
            }
        }
    }
    out
}

/// The temp dir this harness inherited, which every concurrent process
/// shares: `NROS_HOST_TMPDIR` if a caller already set it, else `temp_dir()`.
fn host_tmpdir() -> PathBuf {
    std::env::var_os("NROS_HOST_TMPDIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// This gate's private TMPDIR, created empty. It sits under the TMPDIR the
/// harness itself was given, so it lands on the same filesystem the gate
/// would have used. nextest runs one gate per process, so the pid alone is
/// unique; the gate's name stays OUT of the path, because a gate that greps
/// its own output for a word (`cmake-retired-names` refuses "retired") then
/// finds it in every path it prints.
fn gate_tmpdir() -> PathBuf {
    let dir = host_tmpdir().join(format!("nros-gate-tmp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// One line per entry the gate left in its TMPDIR, each naming the code that
/// made it when its name carries a prefix the tree spells literally.
fn leftovers(root: &Path, tmp: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(tmp) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
        .iter()
        .map(|n| format!("    {n}  <- {}", creator(root, n)))
        .collect()
}

/// The source line that spells this entry's name prefix: the whole name, or
/// else the longest prefix cut at a `-`, `_` or `.`, that `git grep` finds in
/// at most three places.
/// A bare `tmp.XXXX` from `mktemp -d` has no prefix to trace and says so.
fn creator(root: &Path, entry: &str) -> String {
    // The whole name first: a fixed name (`nros-test-domain-claims`) has no
    // separator after it to cut at.
    let mut cuts: Vec<usize> = entry
        .char_indices()
        .filter(|(_, c)| matches!(c, '-' | '_' | '.'))
        .map(|(i, _)| i + 1)
        .collect();
    cuts.push(entry.len());
    for &end in cuts.iter().rev() {
        let prefix = &entry[..end];
        if prefix.len() < 6 {
            break;
        }
        let out = Command::new("git")
            .args([
                "grep", "-n", "-F", "-e", prefix, "--", "*.rs", "*.py", "*.sh", "*.just",
            ])
            .current_dir(root)
            .output();
        let Ok(out) = out else { break };
        let hits: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.splitn(3, ':').take(2).collect::<Vec<_>>().join(":"))
            .collect();
        if !hits.is_empty() && hits.len() <= 3 {
            return hits.join(", ");
        }
    }
    "no prefix the tree spells (a bare `mktemp -d` or `mkdtemp()`?)".to_string()
}

fn leak_note(left: &[String]) -> String {
    if left.is_empty() {
        String::new()
    } else {
        format!("; it also left in its TMPDIR:\n{}", left.join("\n"))
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    let root = repo_root();

    if has("--list") {
        let ignored = has("--ignored");
        return match gates(&root) {
            Ok(v) => {
                for (name, why) in v {
                    if !ignored || why.is_some() {
                        println!("{name}: test");
                    }
                }
                if !ignored {
                    println!("{SELF_TEST}: test");
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        };
    }

    // nextest runs one test per process: `<name> --exact --nocapture`.
    let names: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    match (has("--exact"), names.as_slice()) {
        (true, [name]) if name.as_str() == SELF_TEST => self_test(),
        (true, [name]) => match target_of(name) {
            Some((target, None)) if name.starts_with("precondition::") => {
                precondition(name, target)
            }
            Some((target, unit)) => run(&root, name, target, unit),
            None => fail(format_args!("`{name}` is not <tier>::<just target>")),
        },
        _ => {
            eprintln!(
                "nros-gates: run under nextest (`just check nextest-gates`), or one gate \
                 with `<tier>::<target> --exact`"
            );
            ExitCode::from(2)
        }
    }
}
