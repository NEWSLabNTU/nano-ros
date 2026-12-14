//! `nros build --emit` and `nros check --emit`: the real-time compiler's
//! levels, as text for a reviewer.
//!
//! Every compilation of a schedule writes its levels as versioned JSON into
//! an `nros/rt/` directory of the build (`<image>.<level>.json`), whichever
//! road compiled it. This module finds those files under a build directory and
//! renders the ones asked for, so the text is always the build's own levels
//! and no request has to reach the compiler.
//!
//! The `nros::main!` macro writes no levels: a proc macro is expanded by
//! every tool that reads the crate (an editor's language server, `cargo
//! check`), in parallel and with no build directory it could name, so nothing
//! it wrote would be the build's. Writing that road's levels from the CLI is
//! open; until then `--emit` says the road has none.
//!
//! A road marks an image's levels as pending when it starts and clears the
//! mark when it writes or clears them, so levels whose mark is still there
//! are from an earlier run than the last one, which stopped before the
//! compiler ran. They are rendered, and flagged as such.

// RFC-0151 D7; M2-2b of #6327 (JSON always, text rendered here). The
// macro road's levels from the CLI: #6645.

use eyre::{Result, WrapErr, bail, eyre};
use nros_rt_driver::Emit;
use std::path::{Path, PathBuf};

/// One level file found under a build directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelFile {
    /// Its path.
    pub path: PathBuf,
    /// The image it is named after.
    pub image: String,
    /// Which level it is.
    pub what: Emit,
    /// The last run for this image stopped before the compiler ran, so this
    /// level is from an earlier run.
    pub stale: bool,
}

/// Directories a build writes in bulk and never puts levels in. Skipping them
/// keeps the walk to the build's own tree rather than a cargo target or a
/// fetched dependency.
fn skipped(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with("target")
        || matches!(name, "CMakeFiles" | "_deps" | "node_modules")
}

/// Every level file in an `nros/rt/` directory under `build_root`, sorted by
/// path, keeping only the levels in `what`.
pub fn find(build_root: &Path, what: &[Emit]) -> Result<Vec<LevelFile>> {
    let mut out = Vec::new();
    walk(build_root, what, &mut out)
        .wrap_err_with(|| format!("reading the build directory {}", build_root.display()))?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn walk(dir: &Path, what: &[Emit], out: &mut Vec<LevelFile>) -> std::io::Result<()> {
    let in_rt = dir.file_name().is_some_and(|n| n == "rt")
        && dir
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "nros");
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if ft.is_dir() {
            if !skipped(name) {
                walk(&entry.path(), what, out)?;
            }
        } else if in_rt
            && ft.is_file()
            && let Some((image, level)) = Emit::parse_file_name(name)
            && what.contains(&level)
        {
            out.push(LevelFile {
                path: entry.path(),
                image: image.to_string(),
                what: level,
                stale: dir
                    .join(nros_rt_driver::LevelsTo::pending_file_name(image))
                    .exists(),
            });
        }
    }
    Ok(())
}

/// The text of every level in `what` the build under `build_root` wrote, each
/// headed by its file. Refused, saying why, when it wrote none.
pub fn render(build_root: &Path, what: &[Emit]) -> Result<String> {
    if !build_root.is_dir() {
        bail!(
            "--emit: there is no build directory at {}; build the image first",
            build_root.display()
        );
    }
    let files = find(build_root, what)?;
    if files.is_empty() {
        bail!(
            "--emit: no real-time level was written under {}. Levels are written by every \
             build whose entry derives its schedule from contracts on a CMake, Zephyr or \
             system-bake road; an image with no contracts derives none. An image built by \
             `nros::main!` has none yet: the macro writes none, because a proc macro has no \
             build directory of its own, and writing them from `nros build` is not done yet",
            build_root.display()
        );
    }
    let mut out = String::new();
    for f in &files {
        let text = std::fs::read_to_string(&f.path)
            .wrap_err_with(|| format!("reading {}", f.path.display()))?;
        let value: serde_json::Value = serde_json::from_str(&text)
            .wrap_err_with(|| format!("{} is not valid JSON", f.path.display()))?;
        let body = nros_rt_driver::render_text(&value)
            .map_err(|e| eyre!("{} cannot be rendered: {e}", f.path.display()))?;
        out.push_str(&format!(
            "== {} ({}, {})\n",
            f.path.display(),
            f.image,
            f.what.name()
        ));
        if f.stale {
            out.push_str(
                "!! from an earlier run: the last run for this image stopped before the \
                 real-time compiler ran, so these levels may not describe the image as it is\n",
            );
        }
        out.push_str(&body);
        out.push('\n');
    }
    Ok(out)
}

/// `--emit`'s value as a list of levels.
pub fn parse(list: &str) -> Result<Vec<Emit>> {
    Emit::parse_list(list).map_err(|e| eyre!("--emit: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(schema: &str) -> String {
        format!(
            "{{\"schema\": \"nros-rt-{schema}\", \"version\": {}, \"safety\": false, \
             \"{schema}\": {{\"callbacks\": [\"/n/tick\"]}}}}\n",
            nros_rt_driver::SCHEMA_VERSION
        )
    }

    fn tree() -> PathBuf {
        let root = crate::test_support::scratch_dir("nros-rt-levels");
        let rt = root.join("img/cmake/entry/nros/rt");
        std::fs::create_dir_all(&rt).unwrap();
        std::fs::write(rt.join("img.tir.json"), level("tir")).unwrap();
        std::fs::write(rt.join("img.dir.json"), level("dir")).unwrap();
        // Not a level: another file in the same directory.
        std::fs::write(rt.join("nros_priority_plan.json"), "{}").unwrap();
        // A level file outside an `nros/rt/` directory is not the build's.
        std::fs::write(root.join("img.rir.json"), level("rir")).unwrap();
        // Inside a cargo target: skipped.
        let t = root.join("target/debug/nros/rt");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join("img.tir.json"), level("tir")).unwrap();
        root
    }

    #[test]
    fn only_level_files_in_an_nros_rt_directory_are_found() {
        let root = tree();
        let found = find(&root, &Emit::ALL).unwrap();
        let names: Vec<_> = found
            .iter()
            .map(|f| (f.image.as_str(), f.what.name()))
            .collect();
        assert_eq!(names, [("img", "dir"), ("img", "tir")]);
        let only_tir = find(&root, &[Emit::Tir]).unwrap();
        assert_eq!(only_tir.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn each_level_is_rendered_under_its_file() {
        let root = tree();
        let text = render(&root, &[Emit::Tir]).unwrap();
        assert!(text.starts_with("== "), "{text}");
        assert!(text.contains("img.tir.json (img, tir)"), "{text}");
        assert!(text.contains("the timing level (tir)"), "{text}");
        assert!(text.contains("/n/tick"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_build_that_wrote_no_level_says_which_roads_write_them() {
        let root = tree();
        let e = render(&root, &[Emit::Report]).unwrap_err().to_string();
        assert!(e.contains("no real-time level was written"), "{e}");
        assert!(e.contains("the macro writes none"), "{e}");
        let e = render(&root.join("missing"), &Emit::ALL)
            .unwrap_err()
            .to_string();
        assert!(e.contains("build the image first"), "{e}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn levels_a_stopped_run_left_are_flagged_as_from_an_earlier_run() {
        let root = tree();
        let rt = root.join("img/cmake/entry/nros/rt");
        let fresh = render(&root, &[Emit::Tir]).unwrap();
        assert!(!fresh.contains("from an earlier run"), "{fresh}");
        std::fs::write(
            rt.join(nros_rt_driver::LevelsTo::pending_file_name("img")),
            "",
        )
        .unwrap();
        assert!(find(&root, &[Emit::Tir]).unwrap()[0].stale);
        let stale = render(&root, &[Emit::Tir]).unwrap();
        assert!(stale.contains("!! from an earlier run"), "{stale}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_level_of_another_format_is_refused_naming_its_file() {
        let root = tree();
        let rt = root.join("img/cmake/entry/nros/rt");
        std::fs::write(
            rt.join("img.report.json"),
            "{\"schema\": \"nros-rt-report\", \"version\": 999, \"report\": {}}",
        )
        .unwrap();
        let e = render(&root, &[Emit::Report]).unwrap_err().to_string();
        assert!(e.contains("img.report.json cannot be rendered"), "{e}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
