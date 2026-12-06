//! A board package's examples (RFC-0135 D7, phase-578 W5).
//!
//! The rule, in one place so `nros board show`, `nros new --example` and the
//! gate cannot disagree about it:
//!
//! - A board package's examples are the directories under `examples/` beside
//!   its `nros-board.toml`. Every in-tree descriptor directory is also the
//!   package root (it holds the `package.xml`), so there is no second place to
//!   look.
//! - An example is FOR a board key when one of its `system.toml` files has an
//!   `[image.<id>]` whose `board` is that key or one of its aliases. The
//!   example's own declaration answers the question, so no table lists which
//!   example serves which board.
//! - An example is a standalone workspace: `nros new --example` copies the
//!   directory as it is, minus build output.

use std::path::{Path, PathBuf};

use eyre::{Result, WrapErr, bail};
use serde::Serialize;

use crate::orchestration::{
    board_descriptor::{BoardCatalog, BoardDescriptor},
    board_projection,
};

/// Whether a directory in an example's tree is a build's output, never its
/// source: the one predicate in its Cargo-walk form (an example is a Rust
/// leaf too, and may hold a crate named `metadata`; issue 3140), plus colcon's
/// `install/` and `log/`. Skipped when reading an example and when copying one.
fn is_build_output(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|n| {
        matches!(n, "install" | "log") || crate::build_output::is_cargo_walk_output_dir(n)
    })
}

/// One example of a board package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardExample {
    /// The directory name under `examples/`, as `--example` takes it.
    pub name: String,
    /// The example's directory.
    pub dir: PathBuf,
    /// Every board its images name, sorted and deduplicated.
    pub boards: Vec<String>,
}

/// The `examples/` directory of the package holding `desc`, or `None` for a
/// descriptor with no file behind it.
pub fn examples_dir(desc: &BoardDescriptor, root: &Path) -> Option<PathBuf> {
    board_projection::descriptor_dir(desc, root).map(|d| d.join("examples"))
}

/// Every example under `dir`, sorted by name. A missing `dir` is no examples.
pub fn examples_in(dir: &Path) -> Result<Vec<BoardExample>> {
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e).wrap_err_with(|| format!("read {}", dir.display())),
    };
    for e in entries {
        let e = e?;
        if !e.file_type()?.is_dir() {
            continue;
        }
        let path = e.path();
        let mut boards = Vec::new();
        image_boards(&path, &mut boards)?;
        boards.sort();
        boards.dedup();
        out.push(BoardExample {
            name: e.file_name().to_string_lossy().into_owned(),
            dir: path,
            boards,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// The examples of `desc`'s package that are for `desc`: those naming one of
/// its keys.
pub fn examples_for(desc: &BoardDescriptor, root: &Path) -> Result<Vec<BoardExample>> {
    let Some(dir) = examples_dir(desc, root) else {
        return Ok(Vec::new());
    };
    Ok(examples_in(&dir)?
        .into_iter()
        .filter(|x| x.boards.iter().any(|b| desc.answers_to(b)))
        .collect())
}

/// Every `[image.<id>] board` in every `system.toml` under `dir`.
fn image_boards(dir: &Path, out: &mut Vec<String>) -> Result<()> {
    for e in std::fs::read_dir(dir).wrap_err_with(|| format!("read {}", dir.display()))? {
        let e = e?;
        let path = e.path();
        let ty = e.file_type()?;
        if ty.is_dir() {
            if !is_build_output(&e.file_name()) {
                image_boards(&path, out)?;
            }
        } else if e.file_name() == "system.toml" {
            let text = std::fs::read_to_string(&path)
                .wrap_err_with(|| format!("read {}", path.display()))?;
            let v: toml::Value =
                toml::from_str(&text).wrap_err_with(|| format!("parse {}", path.display()))?;
            if let Some(images) = v.get("image").and_then(toml::Value::as_table) {
                for img in images.values() {
                    if let Some(b) = img.get("board").and_then(toml::Value::as_str) {
                        out.push(b.to_string());
                    }
                }
            }
        }
    }
    Ok(())
}

/// `nros new <dest> --example <name> --board <key>`: copy that example of the
/// board's package into `dest`. Returns the example copied.
pub fn copy_example(
    root: &Path,
    catalog: &BoardCatalog,
    board: &str,
    example: &str,
    dest: &Path,
    force: bool,
) -> Result<BoardExample> {
    let Some(desc) = catalog.descriptors().iter().find(|d| d.answers_to(board)) else {
        let known: Vec<&str> = catalog
            .descriptors()
            .iter()
            .flat_map(|d| d.names.iter().map(String::as_str))
            .collect();
        return Err(crate::cmd::frame::unknown(
            "board",
            board,
            known,
            "nros board list",
        ));
    };
    let key = desc.names.first().map_or(board, String::as_str);
    let examples = examples_for(desc, root)?;
    let Some(found) = examples.iter().find(|x| x.name == example) else {
        if examples.is_empty() {
            bail!(
                "nros new: board `{key}` has no examples; its package has none naming it \
                 under `examples/`"
            );
        }
        let names: Vec<&str> = examples.iter().map(|x| x.name.as_str()).collect();
        bail!(
            "nros new: board `{key}` has no example `{example}`; its examples are: {}\n  \
             see them with: nros board show {key}",
            names.join(", ")
        );
    };
    if dest.exists() {
        let empty = std::fs::read_dir(dest)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if !empty && !force {
            bail!(
                "nros new: {} already exists and is not empty (pass --force to copy into it)",
                dest.display()
            );
        }
    }
    copy_source(&found.dir, dest)
        .wrap_err_with(|| format!("copy {} to {}", found.dir.display(), dest.display()))?;
    Ok(found.clone())
}

/// Copy `src` to `dest`, skipping build output at every level.
fn copy_source(src: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to = dest.join(e.file_name());
        let ty = e.file_type()?;
        if ty.is_dir() {
            if !is_build_output(&e.file_name()) {
                copy_source(&e.path(), &to)?;
            }
        } else {
            std::fs::copy(e.path(), &to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn system(board: &str) -> String {
        format!("[system]\nname = \"x\"\n\n[image.a]\nboard = \"{board}\"\n")
    }

    #[test]
    fn an_example_is_for_the_boards_its_images_name() {
        let t = tempfile::tempdir().unwrap();
        let ex = t.path().join("examples");
        write(&ex.join("talker/src/b/system.toml"), &system("my-board"));
        write(&ex.join("both/src/b/system.toml"), &system("my-board"));
        write(&ex.join("both/src/c/system.toml"), &system("other"));
        // Build output is not the example: a stale system.toml there is not read.
        write(&ex.join("talker/build/x/system.toml"), &system("stale"));
        write(&ex.join("README.md"), "not an example");
        let got = examples_in(&ex).unwrap();
        let names: Vec<_> = got
            .iter()
            .map(|x| (x.name.as_str(), x.boards.clone()))
            .collect();
        assert_eq!(
            names,
            [
                ("both", vec!["my-board".to_string(), "other".to_string()]),
                ("talker", vec!["my-board".to_string()]),
            ]
        );
    }

    #[test]
    fn a_package_without_examples_has_none() {
        let t = tempfile::tempdir().unwrap();
        assert!(examples_in(&t.path().join("examples")).unwrap().is_empty());
    }

    #[test]
    fn the_copy_leaves_build_output_behind() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("talker");
        write(&src.join("src/b/system.toml"), &system("my-board"));
        write(&src.join(".colcon_workspace"), "");
        write(&src.join("build/junk"), "x");
        write(&src.join("src/b/target/junk"), "x");
        let dest = t.path().join("out");
        copy_source(&src, &dest).unwrap();
        assert!(dest.join("src/b/system.toml").is_file());
        assert!(dest.join(".colcon_workspace").is_file());
        assert!(!dest.join("build").exists());
        assert!(!dest.join("src/b/target").exists());
    }
}
