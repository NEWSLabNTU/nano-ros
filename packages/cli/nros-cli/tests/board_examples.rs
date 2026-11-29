//! A board package's examples, from the CLI (phase-578 W5, RFC-0135 D7).
//!
//! The out-of-tree R5F fixture is the one board package that ships examples
//! today, so both verbs are checked against it: `nros board show` lists the
//! examples that name the board, and `nros new --example` copies one.

use std::{path::PathBuf, process::Command};

fn nros() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_nros"))
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
        .to_path_buf()
}

/// The directory holding the fixture's board package.
fn fixture_boards() -> PathBuf {
    repo_root().join("packages/testing/nros-tests/fixtures/out-of-tree-r5f/boards")
}

const BOARD: &str = "fixture-r5f-freertos";

fn run(args: &[&str]) -> std::process::Output {
    Command::new(nros())
        .args(args)
        .current_dir(repo_root())
        .env("NROS_EXTRA_BOARD_PATH", fixture_boards())
        .output()
        .expect("run nros")
}

#[test]
fn board_show_lists_the_examples_that_name_the_board() {
    let root = repo_root();
    let out = run(&[
        "board",
        "show",
        BOARD,
        "--json",
        "--workspace",
        root.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The JSON item carries the same list (no JSON parser here: the binary
    // crate has none, and the schema test pins the key in nros-cli-core).
    let json = String::from_utf8_lossy(&out.stdout);
    // Compared with whitespace removed: the printer pretty-prints.
    let flat: String = json.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains(r#""examples":["c-talker","cpp-talker","rust-talker"]"#),
        "{json}"
    );

    let out = run(&[
        "board",
        "show",
        BOARD,
        "--workspace",
        root.to_str().unwrap(),
    ]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("c-talker, cpp-talker, rust-talker"), "{text}");
    assert!(
        text.contains(&format!(
            "nros new <dir> --example c-talker --board {BOARD}"
        )),
        "{text}"
    );
}

#[test]
fn nros_new_copies_the_example_as_it_is() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("my-talker");
    let out = run(&[
        "new",
        dest.to_str().unwrap(),
        "--example",
        "c-talker",
        "--board",
        BOARD,
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let src = fixture_boards().join("nros-board-fixture-r5f-freertos/examples/c-talker");
    for f in [
        ".colcon_workspace",
        "README.md",
        "src/freertos_c_talker/CMakeLists.txt",
        "src/freertos_c_talker_bringup/system.toml",
    ] {
        assert_eq!(
            std::fs::read(dest.join(f)).unwrap_or_default(),
            std::fs::read(src.join(f)).unwrap(),
            "{f} differs from the example"
        );
    }

    // A second copy into the same, now non-empty, directory is refused.
    let again = run(&[
        "new",
        dest.to_str().unwrap(),
        "--example",
        "c-talker",
        "--board",
        BOARD,
    ]);
    assert!(!again.status.success());
    assert!(
        String::from_utf8_lossy(&again.stderr).contains("--force"),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
}

#[test]
fn an_unknown_example_is_refused_naming_the_ones_there_are() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(&[
        "new",
        tmp.path().join("x").to_str().unwrap(),
        "--example",
        "listener",
        "--board",
        BOARD,
    ]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no example `listener`"), "{err}");
    assert!(err.contains("c-talker, cpp-talker, rust-talker"), "{err}");
    assert!(
        !tmp.path().join("x").exists(),
        "nothing is written on a refusal"
    );
}

#[test]
fn a_board_with_no_examples_says_so() {
    // Every in-tree board ships examples (phase-577 W7), so the board with none
    // is one `nros board new` scaffolds here: a new board has no examples yet.
    let boards = tempfile::tempdir().unwrap();
    let made = Command::new(nros())
        .args([
            "board",
            "new",
            "vendorboard",
            "--platform",
            "freertos",
            "--out-of-tree",
        ])
        .arg(boards.path())
        .arg("--workspace")
        .arg(repo_root())
        .output()
        .expect("run nros board new");
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::new(nros())
        .args(["new"])
        .arg(tmp.path().join("x"))
        .args(["--example", "talker", "--board", "vendorboard"])
        .current_dir(repo_root())
        .env("NROS_EXTRA_BOARD_PATH", boards.path())
        .output()
        .expect("run nros new");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("board `vendorboard` has no examples"), "{err}");
}

/// An in-tree board's examples, as the board package ships them (phase-577
/// W7): the host board lists its talker/listener pair.
#[test]
fn the_host_board_lists_its_talker_and_listener() {
    let root = repo_root();
    let out = run(&[
        "board",
        "show",
        "linux",
        "--workspace",
        root.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("listener, talker"), "{text}");
}

#[test]
fn a_scaffold_flag_is_refused_with_example() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(&[
        "new",
        tmp.path().join("x").to_str().unwrap(),
        "--example",
        "c-talker",
        "--board",
        BOARD,
        "--lang",
        "rust",
    ]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--lang is not taken with --example"), "{err}");
}
