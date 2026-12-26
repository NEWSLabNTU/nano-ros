//! phase-530 W1 (RFC-0120 D2) -- `nros configure`, and `nros sync` as its alias.
//!
//! Configure is the old `nros sync` plus `nros build` stages 1-4, run under a
//! per-project lock, and it records a stamp per image so a rerun with nothing
//! changed is a no-op. Each test drives the verb in-process on a COPY of a
//! tracked example under the repo's gitignored `tmp/`, so the copy starts as a
//! fresh clone would.
//!
//! Run with:
//! `cargo nextest run --manifest-path packages/cli/Cargo.toml -p nros-cli-core --test configure_verb`

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

// Issue 1659 -- every git the CLI tree spawns clears the inherited git env.
include!("../../../tooling/nros-build-paths/src/git_env.rs");

use clap::Parser;
use nros_cli_core::cmd::{Cmd, configure};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

fn parse(argv: &[&str]) -> Cmd {
    let mut full = vec!["nros"];
    full.extend_from_slice(argv);
    Cli::try_parse_from(&full)
        .unwrap_or_else(|e| panic!("`{}` does not parse: {e}", argv.join(" ")))
        .cmd
}

/// The full dispatch, exactly as the binary runs it (lowering included).
///
/// `cargo test` (the `just ci gate` lane) runs these tests as THREADS of one
/// process, in parallel. Configure writes nothing they share into the process
/// environment (Ruling R45): the interface search path is an argument and the
/// held marker is handed to the one child that needs it.
fn nros(argv: &[&str]) -> Result<(), String> {
    nros_cli_core::run(parse(&offline(argv))).map_err(|e| format!("{e:?}"))
}

/// `nros configure <argv>` through the verb's own entry, for its outcome.
fn configure_outcome(argv: &[&str]) -> configure::Outcome {
    let mut full = vec!["configure"];
    full.extend_from_slice(argv);
    configure_outcome_as(&offline(&full))
}

fn configure_outcome_as(full: &[&str]) -> configure::Outcome {
    let Cmd::Configure(args) = parse(full) else {
        panic!("`nros configure` did not parse to Cmd::Configure");
    };
    configure::configure(args).unwrap_or_else(|e| panic!("configure failed: {e:?}"))
}

/// Issue 2683 -- `argv` with `--offline`, for every verb whose grammar takes
/// it. Seeding a leaf's lock ends in `cargo update --workspace`, which
/// refreshes the crates.io index and fetches the git dependencies: measured
/// 11.5 s of a 16 s test, and the part a loaded host or a slow network
/// stretches toward the gate's timeout. Nothing here tests the network, so
/// [`setup`] resolves online ONCE per process and every verb after that reads
/// the cache it filled.
///
/// Which verbs take the flag is asked of the parser, not listed here.
// Issue 2627: a list of first words (`configure`, `sync`, `build`) missed
// `dev bindings`, which flattens the same sync arguments, so that one test
// still pruned online and failed once under a loaded gate.
fn offline<'a>(argv: &[&'a str]) -> Vec<&'a str> {
    if argv.contains(&"--offline") {
        return argv.to_vec();
    }
    let mut out = argv.to_vec();
    let at = argv.iter().position(|a| *a == "--").unwrap_or(argv.len());
    out.insert(at, "--offline");
    let mut full = vec!["nros"];
    full.extend_from_slice(&out);
    if Cli::try_parse_from(&full).is_ok() {
        out
    } else {
        argv.to_vec()
    }
}

/// [`offline`] reaches every verb in this file that resolves a lock, and
/// leaves an argv the grammar refuses with the flag as written.
#[test]
fn offline_is_added_wherever_the_grammar_takes_it() {
    for argv in [
        &["configure", "x"][..],
        &["sync", "x"],
        &["build", "--dry-run", "x"],
        &["dev", "bindings", "x"],
    ] {
        assert!(
            offline(argv).contains(&"--offline"),
            "`{}` takes --offline and did not get it",
            argv.join(" ")
        );
    }
    assert_eq!(offline(&["no-such-verb"]), ["no-such-verb"]);
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
        .to_path_buf()
}

/// Process-wide setup every test needs, once.
fn setup() {
    setup_env();
    warm_the_cargo_cache();
}

/// [`setup`] without the cache warm-up, for a child process whose parent
/// warmed the cache before spawning it.
fn setup_env() {
    common::isolate_model_discovery();
    let resolver = common::pinned_launch_resolver();
    // SAFETY: the same values every time, set before any verb in this test
    // runs; the readers are this process's own verbs. The stale guard compares
    // the running BINARY's checkout with the workspace's, and this binary is a
    // test, not the `nros` it guards.
    unsafe {
        std::env::set_var("NROS_LAUNCH_RESOLVE", &resolver);
        std::env::set_var("NROS_SKIP_STALE_CHECK", "1");
    }
}

/// One ONLINE configure of the scratch leaf, before any test's `--offline`
/// verb ([`offline`]): it fills cargo's registry index and git checkouts with
/// what the leaf's lock resolves to. Once per process; the threads that arrive
/// while it runs wait for it.
fn warm_the_cargo_cache() {
    static WARM: std::sync::Once = std::sync::Once::new();
    WARM.call_once(|| {
        let leaf = scratch_leaf("warm");
        configure_outcome_as(&["configure", leaf.to_str().unwrap()]);
        cleanup(&leaf);
    });
}

/// The TRACKED files of `src` (repo-relative), copied to `<tmp>/<tag>/<name>`.
fn scratch_copy(src: &str, tag: &str) -> PathBuf {
    let root = repo_root();
    let src = Path::new(src);
    let dir = root.join("tmp").join(format!(
        "configure-{tag}-{}-{}",
        std::process::id(),
        common::unique_stamp()
    ));
    let dest_root = dir.join(src.file_name().unwrap());
    let out = nros_git_command("git")
        .arg("-C")
        .arg(&root)
        .args(["ls-files", "-z", "--"])
        .arg(src)
        .output()
        .expect("git ls-files");
    assert!(out.status.success(), "git ls-files failed");
    let files: Vec<&[u8]> = out
        .stdout
        .split(|b| *b == 0)
        .filter(|f| !f.is_empty())
        .collect();
    assert!(!files.is_empty(), "{} is tracked", src.display());
    for f in files {
        let rel = Path::new(std::str::from_utf8(f).unwrap());
        let dest = dest_root.join(common::leaf_copy_name(rel.strip_prefix(src).unwrap()));
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(root.join(rel), &dest).unwrap();
    }
    dest_root
}

fn scratch_leaf(tag: &str) -> PathBuf {
    scratch_copy(common::RUST_LEAF, tag)
}

fn stamp_file(project: &Path, key: &str) -> PathBuf {
    project
        .join("build/nros/configured")
        .join(key.replace(':', "__"))
        .join("stamp.toml")
}

fn mtime(p: &Path) -> SystemTime {
    fs::metadata(p)
        .and_then(|m| m.modified())
        .unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn cleanup(project: &Path) {
    let _ = fs::remove_dir_all(project.parent().unwrap());
}

#[test]
fn configure_writes_a_stamp_per_image() {
    setup();
    let leaf = scratch_leaf("stamp");
    let out = configure_outcome(&[leaf.to_str().unwrap()]);
    assert!(!out.up_to_date, "a fresh copy has no stamp: {out:?}");
    assert_eq!(out.configured, ["linux"], "{out:?}");
    assert!(
        stamp_file(&leaf, "linux").is_file(),
        "configure recorded {}",
        stamp_file(&leaf, "linux").display()
    );
    // Stage 4 ran: the image's generated settings file exists.
    assert!(leaf.join("build/linux/nros-cargo.toml").is_file());
    cleanup(&leaf);
}

#[test]
fn second_configure_is_a_no_op() {
    setup();
    let leaf = scratch_leaf("noop");
    let leaf_s = leaf.to_str().unwrap();
    configure_outcome(&[leaf_s]);
    let watched = [
        leaf.join("build/linux/nros-cargo.toml"),
        leaf.join("metadata/listener.json"),
        stamp_file(&leaf, "linux"),
    ];
    let before: Vec<SystemTime> = watched.iter().map(|p| mtime(p)).collect();

    let out = configure_outcome(&[leaf_s]);
    assert!(out.up_to_date, "nothing changed, so nothing runs: {out:?}");
    assert!(out.configured.is_empty(), "{out:?}");
    let after: Vec<SystemTime> = watched.iter().map(|p| mtime(p)).collect();
    assert_eq!(before, after, "a no-op configure touched {watched:?}");
    cleanup(&leaf);
}

/// What a concurrent build does to a leaf is not an input: a
/// byte-identical rewrite of its `Cargo.lock` and a file under its build
/// output dirs leave the second configure current. (The probe closure's half
/// of this, an ignored file inside a repo crate, is pinned by
/// `the_closure_digest_ignores_what_a_concurrent_build_writes`.)
#[test]
fn build_noise_between_two_configures_keeps_the_stamp_current() {
    setup();
    let leaf = scratch_leaf("noise");
    let leaf_s = leaf.to_str().unwrap();
    configure_outcome(&[leaf_s]);
    let lock = leaf.join("Cargo.lock");
    let bytes = fs::read(&lock).expect("configure seeded the leaf's Cargo.lock");
    fs::write(&lock, &bytes).unwrap();
    for dir in ["target/debug", "build/scratch"] {
        fs::create_dir_all(leaf.join(dir)).unwrap();
        fs::write(leaf.join(dir).join("noise"), "x").unwrap();
    }
    let out = configure_outcome(&[leaf_s]);
    assert!(out.up_to_date, "build noise reconfigured: {out:?}");
    cleanup(&leaf);
}

#[test]
fn system_toml_edit_reconfigures() {
    setup();
    let leaf = scratch_leaf("edit");
    let leaf_s = leaf.to_str().unwrap();
    configure_outcome(&[leaf_s]);
    let recorded = fs::read_to_string(stamp_file(&leaf, "linux")).unwrap();

    let sys = leaf.join("system.toml");
    let body = fs::read_to_string(&sys)
        .unwrap()
        .replace("domain_id = 0", "domain_id = 7");
    fs::write(&sys, body).unwrap();

    let out = configure_outcome(&[leaf_s]);
    assert!(
        !out.up_to_date,
        "an edited system.toml reconfigures: {out:?}"
    );
    assert_eq!(out.configured, ["linux"], "{out:?}");
    let now = fs::read_to_string(stamp_file(&leaf, "linux")).unwrap();
    assert_ne!(recorded, now, "the stamp records the new digest");
    cleanup(&leaf);
}

#[test]
fn sync_alias_runs_configure() {
    setup();
    let leaf = scratch_leaf("alias");
    nros(&["sync", leaf.to_str().unwrap()]).expect("`nros configure` runs configure");
    assert!(
        stamp_file(&leaf, "linux").is_file(),
        "`nros configure` recorded the configure stamp"
    );
    cleanup(&leaf);
}

/// Issue 2318 — `nros dev bindings` is C1 alone: it writes what the old
/// `nros sync` wrote (the leaf's metadata sidecar) and records no stamp, so
/// the next configure still configures the image. (A leaf's C1 also writes
/// its `nros-cargo.toml`; what the workspace road skips — an image's census
/// and host configure — is measured in issue 2318, not here.)
#[test]
fn dev_bindings_runs_c1_and_configures_no_image() {
    setup();
    let leaf = scratch_leaf("bindings");
    let leaf_s = leaf.to_str().unwrap();
    nros(&["dev", "bindings", leaf_s]).expect("`nros dev bindings` runs");
    assert!(
        leaf.join("metadata/listener.json").is_file(),
        "C1 ran: the metadata sidecar exists"
    );
    assert!(
        !stamp_file(&leaf, "linux").exists(),
        "no stamp: it would claim an image this run never planned"
    );
    let out = configure_outcome(&[leaf_s]);
    assert_eq!(
        out.configured,
        ["linux"],
        "the image still configures: {out:?}"
    );
    cleanup(&leaf);
}

/// A copy of `multi-node-workspace` plus an image whose preflight refuses on
/// every host with rustup: a workspace-local board (the catalog absorbs a
/// package's `nros-board.toml`) — the host board, pinned to a Rust target that
/// does not exist.
fn workspace_with_an_unprovisioned_image(tag: &str) -> PathBuf {
    let ws = scratch_copy("examples/templates/multi-node-workspace", tag);
    let board = ws.join("src/never_provisioned_board");
    fs::create_dir_all(&board).unwrap();
    fs::write(
        board.join("package.xml"),
        "<?xml version=\"1.0\"?>\n<package format=\"3\">\n<name>never_provisioned_board</name>\n\
         <version>0.0.0</version>\n<description>t</description>\n\
         <maintainer email=\"a@b.c\">m</maintainer>\n<license>Apache-2.0</license>\n</package>\n",
    )
    .unwrap();
    fs::write(
        board.join("nros-board.toml"),
        "[[board]]\nnames = [\"never-provisioned\"]\nplatform = \"posix\"\n\
         toolchain = \"stable\"\nentry_kind = \"hosted-main\"\n\
         target = \"nros-never-installed-none-elf\"\nsupported_netstacks = []\n\n\
         [board.net]\nstack = \"host\"\nlinks = [\"tcp\", \"udp\"]\n",
    )
    .unwrap();
    let sys = ws.join("src/demo_bringup/system.toml");
    let mut body = fs::read_to_string(&sys).unwrap();
    body.push_str("\n[image.cross]\nboard = \"never-provisioned\"\n");
    fs::write(&sys, body).unwrap();
    ws
}

/// A workspace whose bringup declares a host image and a second image on a
/// board whose Rust target no host has installed: configuring the workspace
/// (no image named) skips the second, and still succeeds.
#[test]
fn sync_alias_succeeds_when_an_image_preflight_refuses() {
    setup();
    let ws = workspace_with_an_unprovisioned_image("skip");
    nros(&["sync", ws.to_str().unwrap()])
        .expect("an image the caller did not name is skipped, not an error");
    assert!(stamp_file(&ws, "demo_bringup:linux").is_file());
    // Ruling R15: a skipped image records a SKIP stamp (digest + reason).
    let skip = fs::read_to_string(stamp_file(&ws, "demo_bringup:cross"))
        .expect("a skipped image records a skip stamp");
    assert!(skip.contains("skipped"), "{skip}");

    // The outcome names the skip and its reason.
    let out = configure_outcome(&[ws.to_str().unwrap(), "--force"]);
    assert_eq!(out.skipped.len(), 1, "{out:?}");
    assert_eq!(out.skipped[0].0, "demo_bringup:cross", "{out:?}");
    assert!(
        out.skipped[0].1.contains("nros-never-installed-none-elf"),
        "{out:?}"
    );

    // Named, the same refusal is an error.
    let named = nros(&[
        "configure",
        ws.to_str().unwrap(),
        "--image",
        "demo_bringup:cross",
    ]);
    let err = named.expect_err("a named image's preflight refusal is an error");
    assert!(err.contains("nros-never-installed-none-elf"), "{err}");
    cleanup(&ws);
}

/// The env var naming the leaf a [`configure_child`] process configures.
const CHILD_LEAF: &str = "NROS_CONFIGURE_TEST_CHILD_LEAF";
/// The line a [`configure_child`] prints its outcome on.
const CHILD_MARK: &str = "CONFIGURE-CHILD up_to_date=";

/// M2 (phase-530 W1 final review): two configures of one leaf at once, as
/// two PROCESSES, so the "exactly one finds the stamp current" count is
/// about the lock and nothing the two could share in one process. Each child is this test binary
/// re-run on [`configure_child`] alone, with its own environment.
#[test]
fn second_concurrent_configure_finds_stamp_current() {
    // The children configure `--offline`, from the cache this warms.
    setup();
    let leaf = scratch_leaf("concurrent");
    let children: Vec<std::process::Child> = (0..2)
        .map(|_| {
            std::process::Command::new(std::env::current_exe().expect("this test binary"))
                .args(["configure_child", "--exact", "--ignored", "--nocapture"])
                .env(CHILD_LEAF, &leaf)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("spawn a configure child")
        })
        .collect();
    // Each child's stdout carries its outcome; its stderr says WHY a
    // configure ran (`configure: <key>: <stale reason>`), which is the one
    // thing a `[false, false]` needs to be read.
    let (outs, errs): (Vec<String>, Vec<String>) = children
        .into_iter()
        .map(|c| {
            let out = c.wait_with_output().expect("a configure child ran");
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let err = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(
                out.status.success(),
                "a configure child failed:\n{text}\n{err}"
            );
            (text, err)
        })
        .unzip();
    let why: Vec<&str> = errs
        .iter()
        .flat_map(|e| e.lines().filter(|l| l.starts_with("configure: ")))
        .collect();
    let up_to_date: Vec<bool> = outs
        .iter()
        .map(|t| {
            let line = t
                .lines()
                .find_map(|l| l.strip_prefix(CHILD_MARK))
                .unwrap_or_else(|| panic!("no `{CHILD_MARK}` line in:\n{t}"));
            line.trim() == "true"
        })
        .collect();
    assert_eq!(
        up_to_date.iter().filter(|u| **u).count(),
        1,
        "exactly one finds the other's stamp: {up_to_date:?}; why each configured:\n{}",
        why.join("\n")
    );
    cleanup(&leaf);
}

/// The child half of [`second_concurrent_configure_finds_stamp_current`]:
/// configure the leaf [`CHILD_LEAF`] names and print the outcome. Run alone
/// (no [`CHILD_LEAF`]), it configures a scratch leaf of its own, so it never
/// passes having done nothing.
#[test]
#[ignore = "a child process of second_concurrent_configure_finds_stamp_current"]
fn configure_child() {
    let own = std::env::var_os(CHILD_LEAF).is_none();
    if own {
        setup();
    } else {
        setup_env();
    }
    let leaf = match std::env::var_os(CHILD_LEAF) {
        Some(l) => PathBuf::from(l),
        None => scratch_leaf("child"),
    };
    let out = configure_outcome(&[leaf.to_str().unwrap()]);
    println!("{CHILD_MARK}{}", out.up_to_date);
    if own {
        assert_eq!(out.configured, ["linux"], "{out:?}");
        cleanup(&leaf);
    }
}

/// phase-530 W1 (I1): an OUTPUT configure wrote is gone and every input is
/// unchanged. The stamp used to say "up to date", and the next `nros build`
/// then failed with an internal error.
/// Ruling R43: `nros build --dry-run` never configures, so it writes
/// nothing. A stale stamp is reported ("would configure"); the plan is made
/// from the project as it stands. Before this, a dry run ran C1 -- message
/// codegen, models, the lock seed -- and only skipped recording the stamp.
#[test]
fn dry_run_build_on_a_stale_project_writes_no_stamp_and_no_generated() {
    setup();
    let leaf = scratch_leaf("dry-run-stale");
    let leaf_s = leaf.to_str().unwrap();
    configure_outcome(&[leaf_s]);
    let stamp = stamp_file(&leaf, "linux");
    let recorded = mtime(&stamp);
    // Stale: an output configure wrote is gone.
    fs::remove_dir_all(leaf.join("generated")).unwrap();

    let _ = nros(&["build", "--dry-run", "--workspace", leaf_s]);
    assert!(
        !leaf.join("generated").exists(),
        "a dry run regenerated `generated/`"
    );
    assert_eq!(mtime(&stamp), recorded, "a dry run rewrote the stamp");
    cleanup(&leaf);
}

/// Ruling R45: configure takes the interface search path as an argument and
/// never writes it into the process environment. It exported it before, and
/// on the gate's `cargo test` every configure on another thread then read
/// the last project's path (issue: inputs changed with nothing edited).
#[test]
fn configure_leaves_the_interface_search_path_env_alone() {
    setup();
    let leaf = scratch_leaf("env-untouched");
    let before = std::env::var_os("NROS_INTERFACE_SEARCH_PATH");
    configure_outcome(&[leaf.to_str().unwrap()]);
    assert_eq!(
        std::env::var_os("NROS_INTERFACE_SEARCH_PATH"),
        before,
        "configure wrote NROS_INTERFACE_SEARCH_PATH into the process env"
    );
    cleanup(&leaf);
}

#[test]
fn deleted_generated_dir_reconfigures() {
    setup();
    let leaf = scratch_leaf("deleted-generated");
    let leaf_s = leaf.to_str().unwrap();
    configure_outcome(&[leaf_s]);
    let std_msgs = leaf.join("generated/std_msgs/Cargo.toml");
    assert!(std_msgs.is_file(), "configure generated std_msgs");
    fs::remove_dir_all(leaf.join("generated")).unwrap();

    let out = configure_outcome(&[leaf_s]);
    assert!(!out.up_to_date, "a deleted `generated/` is stale: {out:?}");
    assert_eq!(out.configured, ["linux"], "{out:?}");
    assert!(std_msgs.is_file(), "configure regenerated std_msgs");
    let again = configure_outcome(&[leaf_s]);
    assert!(again.up_to_date, "and is current after: {again:?}");
    cleanup(&leaf);
}

/// phase-530 W1 (I2): `--ros-edition` changes what C1 generates, so a
/// configure with it is not the configure the stamp recorded. (`humble` is
/// the image's own edition: the flag's VALUE is what the stamp keys on.)
#[test]
fn ros_edition_change_reconfigures() {
    setup();
    let leaf = scratch_leaf("edition-flag");
    let leaf_s = leaf.to_str().unwrap();
    let first = configure_outcome(&[leaf_s]);
    assert_eq!(first.configured, ["linux"], "{first:?}");
    let out = configure_outcome(&[leaf_s, "--ros-edition", "humble"]);
    assert!(!out.up_to_date, "a new --ros-edition reconfigures: {out:?}");
    assert_eq!(out.configured, ["linux"], "{out:?}");
    let again = configure_outcome(&[leaf_s, "--ros-edition", "humble"]);
    assert!(again.up_to_date, "the same flags again: {again:?}");
    cleanup(&leaf);
}

/// phase-530 W1 (I2): `--no-metadata` skips the metadata probe, so a plain
/// configure after it must run the probe, not find the stamp current.
#[test]
fn no_metadata_then_plain_configure_runs_the_probe() {
    setup();
    let leaf = scratch_leaf("no-metadata");
    let leaf_s = leaf.to_str().unwrap();
    let sidecar = leaf.join("metadata/listener.json");
    let first = configure_outcome(&[leaf_s, "--no-metadata"]);
    assert_eq!(first.configured, ["linux"], "{first:?}");
    assert!(!sidecar.exists(), "--no-metadata wrote no sidecar");
    assert!(stamp_file(&leaf, "linux").is_file(), "and recorded a stamp");
    let out = configure_outcome(&[leaf_s]);
    assert!(!out.up_to_date, "the probe never ran: {out:?}");
    assert!(sidecar.is_file(), "the plain configure ran the probe");
    cleanup(&leaf);
}

/// A copy of `multi-node-workspace` whose bringup adds an image naming a
/// board no catalog knows: stage 2 fails for it, and not as a preflight
/// refusal.
fn workspace_with_a_broken_image(tag: &str) -> PathBuf {
    let ws = scratch_copy("examples/templates/multi-node-workspace", tag);
    let sys = ws.join("src/demo_bringup/system.toml");
    let mut body = fs::read_to_string(&sys).unwrap();
    body.push_str("\n[image.broken]\nboard = \"no-such-board-anywhere\"\n");
    fs::write(&sys, body).unwrap();
    ws
}

/// Ruling R22: an image the caller did NOT name that fails stages 2-4 for
/// any reason is reported and left without a stamp, while every other image
/// still configures. The verb then exits non-zero naming it, so a script
/// running `nros configure` does not pass on a project that cannot build.
#[test]
fn unnamed_image_failure_configures_the_rest_and_fails_the_verb() {
    setup();
    let ws = workspace_with_a_broken_image("r22-unnamed");
    let out = configure_outcome(&[ws.to_str().unwrap()]);
    assert!(
        out.configured.iter().any(|k| k == "demo_bringup:linux"),
        "{out:?}"
    );
    assert_eq!(out.not_configured.len(), 1, "{out:?}");
    assert_eq!(out.not_configured[0].0, "demo_bringup:broken", "{out:?}");
    assert!(
        out.not_configured[0].1.contains("no-such-board-anywhere"),
        "{out:?}"
    );
    assert!(!out.not_configured[0].1.contains('\n'), "one line: {out:?}");
    assert!(
        !stamp_file(&ws, "demo_bringup:broken").exists(),
        "a failed image records no stamp"
    );
    assert!(
        stamp_file(&ws, "demo_bringup:linux").is_file(),
        "the image that configured is stamped"
    );
    // The same through the dispatch: a non-zero exit naming the image.
    let err = nros(&["configure", ws.to_str().unwrap(), "--force"])
        .expect_err("an image left unconfigured fails the verb");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("1 image(s) not configured: demo_bringup:broken"),
        "{msg}"
    );
    cleanup(&ws);
}

/// Ruling R22's counterpart: NAMED, the same failure is an error.
#[test]
fn named_image_failure_fails_configure() {
    setup();
    let ws = workspace_with_a_broken_image("r22-named");
    let err = nros(&[
        "configure",
        ws.to_str().unwrap(),
        "--image",
        "demo_bringup:broken",
    ])
    .expect_err("a named image's failure is an error");
    assert!(err.contains("no-such-board-anywhere"), "{err}");
    cleanup(&ws);
}

/// Ruling R9: a leaf's images share ONE `generated/` tree (and one adapter
/// crate covering them all), so switching to another image and back must
/// reconfigure -- the first image's stamp is still on disk, and its inputs
/// have not moved, but the shared output now holds the other image.
#[test]
fn switching_leaf_images_reconfigures() {
    setup();
    let leaf = scratch_leaf("switch");
    let leaf_s = leaf.to_str().unwrap();

    let first = configure_outcome(&[leaf_s, "--image", "linux"]);
    assert_eq!(first.configured, ["linux"], "{first:?}");

    // Same edition (humble), another RMW.
    let other = configure_outcome(&[leaf_s, "--image", "linux_xrce"]);
    assert_eq!(other.configured, ["linux_xrce"], "{other:?}");

    let back = configure_outcome(&[leaf_s, "--image", "linux"]);
    assert!(
        !back.up_to_date,
        "the shared output holds `linux_xrce`, so `linux` is not current: {back:?}"
    );
    assert_eq!(back.configured, ["linux"], "{back:?}");
    cleanup(&leaf);
}

/// Ruling R10: the leaf lock is seeded and pruned inside C1, before the
/// metadata probe, so nothing stage 4 does moves what the probe keyed on and
/// one sync is enough.
#[test]
fn first_configure_runs_sync_once() {
    setup();
    let leaf = scratch_leaf("once");
    let out = configure_outcome(&[leaf.to_str().unwrap()]);
    assert_eq!(out.configured, ["linux"], "{out:?}");
    assert_eq!(
        out.sync_passes, 1,
        "a fresh leaf converged in one C1: {out:?}"
    );
    cleanup(&leaf);
}

/// What `nros build` plans after a configure (stage 4, nothing spawned)
/// leaves the stamp current: planning finds the lock C1 already seeded and
/// pruned, and changes nothing a stamp reads.
#[test]
fn build_after_configure_keeps_the_stamp_current() {
    setup();
    let leaf = scratch_leaf("build-after");
    let leaf_s = leaf.to_str().unwrap();
    configure_outcome(&[leaf_s]);
    let lock = fs::read(leaf.join("Cargo.lock")).expect("configure left a lock");

    let plans = nros_cli_core::cmd::build::plan_builds(&build_args(&leaf, "linux"))
        .expect("the configured leaf plans");
    assert_eq!(plans.len(), 1);
    assert!(
        plans[0].configure.is_none(),
        "a configured leaf needs no lock prune before its build: {:?}",
        plans[0].configure
    );
    assert_eq!(fs::read(leaf.join("Cargo.lock")).unwrap(), lock);
    let again = configure_outcome(&[leaf_s]);
    assert!(
        again.up_to_date,
        "planning a build staled the stamp: {again:?}"
    );
    cleanup(&leaf);
}

/// Ruling R10: configure seeds the leaf lock from the pin set AND prunes it
/// to the leaf's graph, the pair `nros build` used to run as its first two
/// steps. Pruned means a further `cargo update --workspace` over the same
/// root and settings changes nothing.
#[test]
fn configure_seeds_and_prunes_the_leaf_lock() {
    setup();
    let leaf = scratch_leaf("lock");
    assert!(
        !leaf.join("Cargo.lock").exists(),
        "a fresh copy has no lock"
    );
    configure_outcome(&[leaf.to_str().unwrap()]);
    let lock = leaf.join("Cargo.lock");
    let seeded = fs::read(&lock).expect("configure seeded the leaf lock");

    let status = std::process::Command::new("cargo")
        .current_dir(leaf.parent().unwrap())
        .args(["update", "--workspace", "--manifest-path"])
        .arg(leaf.join("Cargo.toml"))
        .arg("--config")
        .arg(leaf.join("build/linux/nros-cargo.toml"))
        .status()
        .expect("cargo runs");
    assert!(status.success(), "cargo update over the configured leaf");
    assert_eq!(
        fs::read(&lock).unwrap(),
        seeded,
        "configure left an unpruned lock: `cargo update --workspace` still rewrote it"
    );
    cleanup(&leaf);
}

fn build_args(project: &Path, image: &str) -> nros_cli_core::cmd::build::Args {
    nros_cli_core::cmd::build::Args {
        images: vec![image.to_string()],
        workspace: Some(project.to_path_buf()),
        nano_ros_path: None,
        zephyr_workspace: None,
        board: None,
        all: false,
        emit: None,
        dry_run: true,
        verbose: false,
        explain_sizing: false,
        offline: false,
        selection: Default::default(),
        continue_on_error: false,
        cmake_args: Vec::new(),
        cargo_args: Vec::new(),
        profile: None,
        jobs: None,
        parallel_workers: None,
        build_base: None,
        check: None,
        allow_overriding: Vec::new(),
        native_args: Vec::new(),
    }
}

/// Ruling R15 — a host lacking one image's toolchain must not reconfigure on
/// every bare `nros build`: the skipped image's SKIP stamp is current for a
/// configure that does not name it.
#[test]
fn skipped_image_does_not_reconfigure_every_build() {
    setup();
    let ws = workspace_with_an_unprovisioned_image("skip-noop");
    let first = configure_outcome(&[ws.to_str().unwrap()]);
    assert_eq!(first.skipped.len(), 1, "{first:?}");
    let second = configure_outcome(&[ws.to_str().unwrap()]);
    assert!(
        second.up_to_date,
        "nothing changed, so nothing reconfigures: {second:?}"
    );
    assert_eq!(second.sync_passes, 0, "{second:?}");
    cleanup(&ws);
}

/// Ruling R15 — a bringup-less workspace declares no image, so it records one
/// project-level stamp, and an unchanged second configure is a no-op.
#[test]
fn imageless_workspace_second_configure_is_a_no_op() {
    setup();
    let ws = scratch_copy("examples/templates/workspace-shadowing", "imageless");
    let first = configure_outcome(&[ws.to_str().unwrap()]);
    assert!(!first.up_to_date, "{first:?}");
    assert_eq!(first.sync_passes, 1, "{first:?}");
    let second = configure_outcome(&[ws.to_str().unwrap()]);
    assert!(second.up_to_date, "{second:?}");
    assert_eq!(second.sync_passes, 0, "{second:?}");
    cleanup(&ws);
}

/// Issue 2394 -- `--census` takes an optional image and `--migrate` is a
/// switch; neither may ride a `--check` or a `--dry-run`, which write nothing.
#[test]
fn census_and_migrate_flags_parse_and_refuse_a_writeless_configure() {
    let args = |argv: &[&str]| {
        let mut full = vec!["configure"];
        full.extend_from_slice(argv);
        match parse(&full) {
            Cmd::Configure(a) => a,
            _ => panic!("`nros configure` did not parse to Cmd::Configure"),
        }
    };
    assert_eq!(args(&[]).census, None);
    assert_eq!(args(&["--census"]).census.as_deref(), Some(""));
    assert_eq!(
        args(&["--census", "demo_bringup:threadx"])
            .census
            .as_deref(),
        Some("demo_bringup:threadx")
    );
    assert!(args(&["--migrate"]).migrate);
    for bad in [
        &["configure", "--census", "--check"][..],
        &["configure", "--census", "--dry-run"][..],
        &["configure", "--migrate", "--check"][..],
    ] {
        let mut full = vec!["nros"];
        full.extend_from_slice(bad);
        assert!(
            Cli::try_parse_from(&full).is_err(),
            "`{}` parsed, but it must be refused",
            bad.join(" ")
        );
    }
}

/// The positional argument is the WORKSPACE. One shaped like an image
/// selector that names no directory is refused naming the path it tried and
/// pointing at the flags that take a selector, not with a bare "No such file
/// or directory".
#[test]
fn an_image_selector_given_as_the_workspace_names_the_path_and_the_flags() {
    let selector = "no_such_bringup_5361:zephyr";
    assert!(!std::path::Path::new(selector).exists());
    let err = nros(&["configure", selector]).expect_err("no such workspace");
    let tried = std::env::current_dir().unwrap().join(selector);
    assert!(
        err.contains(&format!("configure: workspace {}", tried.display())),
        "{err}"
    );
    assert!(
        err.contains("--census no_such_bringup_5361:zephyr") && err.contains("--image zephyr"),
        "{err}"
    );

    // A path that is not selector-shaped is named, with no hint.
    let missing = "no/such/workspace_5361";
    let err = nros(&["configure", missing]).expect_err("no such workspace");
    assert!(err.contains(missing), "{err}");
    assert!(!err.contains("--census"), "{err}");
}

/// `--base-paths` names the source roots, and every package lookup of a
/// configure reads them: sync's layout check, the image stage's `<depend>`
/// check and its `entry` lookup (issue 3121).
///
/// A colcon-style root that keeps its packages beside each other, with no
/// `src/`, configures with `--base-paths .`. Before, sync refused it for
/// having neither `src/<pkg>/package.xml` nor a root `package.xml`.
#[test]
fn base_paths_dot_configures_a_workspace_with_no_src() {
    setup();
    let ws = scratch_copy("examples/templates/multi-node-workspace", "bp-flat");
    for e in fs::read_dir(ws.join("src")).unwrap().flatten() {
        fs::rename(e.path(), ws.join(e.file_name())).unwrap();
    }
    fs::remove_dir(ws.join("src")).unwrap();
    let out = configure_outcome_as(&offline(&[
        "configure",
        ws.to_str().unwrap(),
        "--base-paths",
        ".",
    ]));
    assert_eq!(out.configured, ["demo_bringup:linux"], "{out:?}");
    assert!(out.not_configured.is_empty(), "{out:?}");
    cleanup(&ws);
}

/// Run in a bringup with `--base-paths ..`, the bringup's `<depend>`s on its
/// sibling packages resolve. Before, configure handed the image stage no
/// base paths, so the siblings were `<depend>` names that resolve to nothing.
#[test]
fn base_paths_parent_resolves_sibling_depends() {
    setup();
    let ws = scratch_copy("examples/templates/multi-node-workspace", "bp-depends");
    let bringup = ws.join("src/demo_bringup");
    // The siblings sit outside the workspace (the bringup), inside this
    // checkout: their cargo patch rows must stay at their source root, never
    // climb to the checkout's own `.cargo/config.toml`.
    let checkout_config = repo_root().join(".cargo/config.toml");
    let before = fs::read_to_string(&checkout_config).unwrap();
    let out = configure_outcome_as(&offline(&[
        "configure",
        bringup.to_str().unwrap(),
        "--base-paths",
        "..",
    ]));
    assert_eq!(out.configured, ["demo_bringup:linux"], "{out:?}");
    assert!(out.not_configured.is_empty(), "{out:?}");
    assert_eq!(
        fs::read_to_string(&checkout_config).unwrap(),
        before,
        "configure wrote into the checkout's own cargo config"
    );
    assert!(ws.join("src/.cargo/config.toml").is_file());
    cleanup(&ws);
}

/// Run in a package with `--base-paths ..`, an image's `entry` naming a
/// sibling package resolves. Before, the lookup searched `<package>/src`
/// only. The image is a Zephyr one, so a host with no Zephyr skips it; what
/// this asserts is that the entry and `<depend>` lookups no longer refuse it.
#[test]
fn base_paths_parent_resolves_a_sibling_entry() {
    setup_env();
    let ws = scratch_copy(
        "packages/testing/nros-tests/fixtures/zephyr_self_pkg/sibling",
        "bp-entry",
    );
    let alpha = ws.join("src/alpha_pkg");
    let out = configure_outcome_as(&offline(&[
        "configure",
        alpha.to_str().unwrap(),
        "--base-paths",
        "..",
    ]));
    for (key, why) in &out.not_configured {
        assert!(
            !why.contains("names entry") && !why.contains("resolve to nothing"),
            "{key}: {why}"
        );
    }
    assert_eq!(
        out.configured.len() + out.skipped.len(),
        1,
        "the one image configured or was skipped for this host: {out:?}"
    );
    cleanup(&ws);
}

/// #7190 — a configure interrupted at any write point, or one whose input is
/// edited while it runs, never leaves a stamp that answers "up to date" over
/// that edit. Reported from a configure an agent's tool stopped waiting on:
/// the process ran on, the agent edited `CMakeLists.txt`, and the stamp the
/// configure wrote at its end digested the edited file it never read.
#[test]
fn a_configure_interrupted_or_edited_at_any_write_point_never_reads_up_to_date() {
    setup();
    for point in configure::write_points::POINTS {
        for interrupt in [true, false] {
            let what = if interrupt { "interrupted" } else { "edited" };
            let leaf = scratch_leaf(&format!("race-{point}-{what}"));
            let cmake = leaf.join("extra/CMakeLists.txt");
            fs::create_dir_all(cmake.parent().unwrap()).unwrap();
            fs::write(&cmake, "# v1\n").unwrap();
            let arg = leaf.to_str().unwrap().to_string();
            assert!(
                !configure_outcome(&[&arg]).up_to_date,
                "{point}/{what}: first run"
            );
            // An edit, so the next configure runs and reaches the point.
            fs::write(&cmake, "# v2\n").unwrap();
            let (at, file) = (point.to_string(), cmake.clone());
            configure::write_points::set(Some(Box::new(move |p, _| {
                if p != at {
                    return Ok(());
                }
                if interrupt {
                    eyre::bail!("interrupted at `{p}`");
                }
                fs::write(&file, "# v3, written while the configure ran\n")?;
                Ok(())
            })));
            let Cmd::Configure(args) = parse(&offline(&["configure", &arg])) else {
                unreachable!()
            };
            let run = configure::configure(args);
            configure::write_points::set(None);
            assert_eq!(run.is_err(), interrupt, "{point}/{what}: {run:?}");
            if interrupt {
                // The edit made after the interrupted run.
                fs::write(&cmake, "# v3, written after the interrupt\n").unwrap();
            }
            let next = configure_outcome(&[&arg]);
            assert!(
                !next.up_to_date,
                "{point}/{what}: the edit was never read, yet the stamp said up to date"
            );
            assert!(
                configure_outcome(&[&arg]).up_to_date,
                "{point}/{what}: with nothing edited since, a configure settles"
            );
            cleanup(&leaf);
        }
    }
}

/// `multi-node-workspace` with two clean images on separate launch files
/// (`linux`, `linux_b`), a launch file whose contract the resolver refuses
/// (`floor`), and an image that launches it (`floor_img`, which sorts first).
fn workspace_with_a_refused_launch_file(tag: &str) -> PathBuf {
    let ws = scratch_copy("examples/templates/multi-node-workspace", tag);
    let bringup = ws.join("src/demo_bringup");
    let launch = bringup.join("launch");
    let xml = fs::read_to_string(launch.join("system.launch.xml")).unwrap();
    fs::write(launch.join("second.launch.xml"), &xml).unwrap();
    fs::write(launch.join("floor.launch.xml"), &xml).unwrap();
    // An unknown key: the resolver refuses to emit this launch file's model.
    fs::write(
        launch.join("floor.contract.yaml"),
        "nodes:\n  talker:\n    pub:\n      chatter: { qos: { depht: 4 } }\n",
    )
    .unwrap();
    let sys = bringup.join("system.toml");
    let mut body = fs::read_to_string(&sys).unwrap();
    body.push_str(
        "\n[image.linux_b]\nboard = \"linux\"\nlaunch = \"second.launch.xml\"\n\
         \n[image.floor_img]\nboard = \"linux\"\nlaunch = \"floor.launch.xml\"\n",
    );
    fs::write(&sys, body).unwrap();
    ws
}

/// #7592 -- a refused launch file withholds only its own consumers' stamps.
///
/// `multi-node-workspace` with two clean images on separate launch files
/// (`linux`, `linux_b`), a launch file whose contract the resolver refuses
/// (`floor`), and an image that launches it (`floor_img`). The configure
/// fails naming the refusal, and still stamps both clean images, which then
/// read current to `nros build` / `nros run` (`ensure_current`, the call
/// both make before they plan) and are located (`nros locate configured`,
/// the call a host configure and `nros run` make). Before, "no stamp while
/// any model is refused" left every image of the project unconfigured, so
/// `nros build --all` stopped at its second image. The consumer of the
/// refused model reads stale on its own marker, so its next build
/// configures again and the sync reports the refusal.
#[test]
fn a_refused_launch_file_withholds_only_its_consumers_stamps() {
    setup();
    let ws = workspace_with_a_refused_launch_file("refused-stamps");
    let ws_s = ws.to_str().unwrap();

    let err =
        nros(&["configure", ws_s]).expect_err("a refused model fails a whole-project configure");
    assert!(err.contains("SystemModel(s) refused"), "{err}");

    for clean in ["demo_bringup:linux", "demo_bringup:linux_b"] {
        assert!(
            stamp_file(&ws, clean).is_file(),
            "{clean} launches no refused file and is stamped"
        );
        let would =
            configure::ensure_current(&ws, &[clean.to_string()], true, true, "build", None, &[])
                .unwrap_or_else(|e| panic!("{clean}: {e:?}"));
        assert!(
            !would,
            "{clean} is current: `nros build` / `nros run` do not configure again"
        );
        nros(&["locate", "configured", "--image", clean, "--project", ws_s])
            .unwrap_or_else(|e| panic!("{clean} is located as configured: {e}"));
    }
    // The consumer is not current: its next build configures again.
    let would = configure::ensure_current(
        &ws,
        &["demo_bringup:floor_img".to_string()],
        true,
        true,
        "build",
        None,
        &[],
    )
    .unwrap_or_else(|e| panic!("floor_img: {e:?}"));
    assert!(would, "the consumer of the refused model reads stale");
    cleanup(&ws);
}

/// #7622 -- `nros build --all` plans every image that does not launch a
/// refused model, even when a consumer of one sorts first, and leaves the
/// consumer to be reported at the end; named on its own, the consumer is
/// still refused at once. Before, the consumer's refusal at planning stopped
/// the whole build, so neither clean image was built.
#[test]
fn build_all_plans_past_a_consumer_of_a_refused_model() {
    setup();
    let ws = workspace_with_a_refused_launch_file("build-all-refused");
    let ws_s = ws.to_str().unwrap();
    nros(&["configure", ws_s]).expect_err("a refused model fails a whole-project configure");

    let mut all = build_args(&ws, "unused");
    all.images.clear();
    all.all = true;
    let plans = nros_cli_core::cmd::build::plan_builds(&all)
        .unwrap_or_else(|e| panic!("--all plans the clean images: {e:?}"));
    let mut planned: Vec<&str> = plans.iter().map(|p| p.qualified.as_str()).collect();
    planned.sort();
    assert_eq!(planned, ["demo_bringup:linux", "demo_bringup:linux_b"]);
    let refused = nros_cli_core::cmd::build::take_refused_consumers();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(
        refused[0].starts_with("`demo_bringup:floor_img`") && refused[0].contains("refused"),
        "{refused:?}"
    );

    let named = build_args(&ws, "demo_bringup:floor_img");
    let e = format!(
        "{:#}",
        nros_cli_core::cmd::build::plan_builds(&named).expect_err("a named consumer is refused")
    );
    assert!(e.contains("refused"), "{e}");
    assert!(
        nros_cli_core::cmd::build::take_refused_consumers().is_empty(),
        "a named build defers nothing"
    );
    cleanup(&ws);
}
