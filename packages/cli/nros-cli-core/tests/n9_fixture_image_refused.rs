//! #5322 — the `n9_workspace` fixture declares an image that `nros
//! configure` refuses, and that is intended.
//!
//! `packages/testing/nros-tests/fixtures/n9_workspace` exists for the
//! `nros::main!()` expansion rows (`main_macro_form*`, the `main_macro_misuse_*`
//! verdicts). Those rows stage it, run the sync (`nros dev bindings`, C1) and
//! `cargo check` its members; none of them builds an image. Its root
//! `Cargo.toml` is an authored cargo `[workspace]` so the rows share ONE build
//! of `nros` across members (`compile-check-fixtures.sh`), and its
//! `demo_entry/system.toml` keeps `[image.linux] board = "linux"` because form 1
//! (`nros::main!()`, no args) reads its board from there.
//!
//! An image under an authored `[workspace]` is refused by RFC-0098 D9 ("a
//! workspace has no root build file"), so a full `nros configure` of the
//! fixture exits non-zero, which `build_verb_pipeline.rs` asserts for that
//! shape in general. This test pins the fixture to it: if the fixture stops
//! being the refused shape (its root manifest goes, or its image does), the
//! comment in `compile-check-fixtures.sh` and the fixture's own notes are
//! wrong, and this fails so someone re-reads them.

use std::path::{Path, PathBuf};

use nros_cli_core::builder::cargo_root::{self, RootState};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testing/nros-tests/fixtures/n9_workspace")
        .canonicalize()
        .expect("the n9_workspace fixture exists")
}

#[test]
fn the_n9_fixture_root_is_an_authored_workspace_root() {
    let root = fixture();
    assert_eq!(
        cargo_root::state(&root),
        RootState::Authored,
        "{}: the fixture's root Cargo.toml is meant to be an authored [workspace]",
        root.display()
    );
}

#[test]
fn the_n9_fixture_entry_declares_the_image_configure_refuses() {
    let toml = std::fs::read_to_string(fixture().join("src/demo_entry/system.toml"))
        .expect("demo_entry/system.toml");
    let doc: toml::Table = toml.parse().expect("system.toml parses");
    let board = doc
        .get("image")
        .and_then(|i| i.get("linux"))
        .and_then(|l| l.get("board"))
        .and_then(|b| b.as_str());
    assert_eq!(
        board,
        Some("linux"),
        "form 1 reads its board from `[image.linux]`; the image is what configure refuses"
    );
}
