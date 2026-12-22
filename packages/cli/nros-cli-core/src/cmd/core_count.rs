//! After a Zephyr image is built: its kernel must not be configured for
//! more CPUs than its board has.
//!
//! The board descriptor states the cores one image's kernel schedules
//! (`[board.sched] cores`); the image's merged Kconfig states how many it
//! was built for (`CONFIG_MP_MAX_NUM_CPUS`). Fewer in the build is a
//! legitimate subset and says nothing. More is a defective image whatever
//! its contract: Zephyr's SMP start-up waits for every configured CPU, so
//! such an image hangs at boot or runs on cores that do not exist. It is
//! refused. A board that states no count is not checked, and the build
//! says so when the image is built for more than one CPU.

use std::path::Path;

use eyre::{Result, bail};

/// The `CONFIG_MP_MAX_NUM_CPUS` value in a merged Zephyr `.config`.
fn build_cpus(dotconfig: &str) -> Option<u16> {
    dotconfig.lines().find_map(|l| {
        l.trim()
            .strip_prefix("CONFIG_MP_MAX_NUM_CPUS=")?
            .trim()
            .parse()
            .ok()
    })
}

/// The verdict for one image, given the board's statement and its build's.
/// `Err` is the refusal text; `Ok(Some(_))` a note to print.
fn verdict(
    qualified: &str,
    board: Option<(u16, &str)>,
    build: Option<(u16, &Path)>,
) -> Result<Option<String>, String> {
    match (board, build) {
        (Some((b, descriptor)), Some((k, dotconfig))) if k > b => Err(format!(
            "`{qualified}` is built for {k} CPUs (CONFIG_MP_MAX_NUM_CPUS={k} in {}), \
             but its board has {b} (`[board.sched] cores = {b}` in {descriptor}). \
             Zephyr waits at boot for every configured CPU, so this image would hang \
             or run on cores that do not exist. Fix one of them:\n\
             \x20 - lower CONFIG_MP_MAX_NUM_CPUS to {b} or less in the image's Kconfig, or\n\
             \x20 - correct `[board.sched] cores` in {descriptor} if the board has {k}",
            dotconfig.display()
        )),
        (None, Some((k, _))) if k > 1 => Ok(Some(format!(
            "`{qualified}` is built for {k} CPUs and its board descriptor states no \
             `[board.sched] cores`, so the count is not checked against the board"
        ))),
        _ => Ok(None),
    }
}

/// Check a built Zephyr image's CPU count against its board.
///
/// # Errors
/// The image is configured for more CPUs than the board descriptor states.
pub fn after_build(p: &crate::cmd::build::ResolvedBuild) -> Result<()> {
    if p.platform != "zephyr" {
        return Ok(());
    }
    let Some(dotconfig) = p
        .output
        .as_ref()
        .and_then(crate::cmd::build_next::BuildOutput::artifact)
        .and_then(|a| a.parent().map(|d| d.join(".config")))
        .filter(|c| c.is_file())
    else {
        return Ok(());
    };
    let text = std::fs::read_to_string(&dotconfig).unwrap_or_default();
    let board = p.descriptor.as_ref().and_then(|d| {
        let n = d.sched.and_then(|s| s.cores)?.count()?;
        Some((n, d.source.clone().unwrap_or_else(|| p.board.clone())))
    });
    let build = build_cpus(&text).map(|k| (k, dotconfig.as_path()));
    match verdict(
        &p.qualified,
        board.as_ref().map(|(n, s)| (*n, s.as_str())),
        build,
    ) {
        Err(why) => bail!(why),
        Ok(Some(note)) => {
            eprintln!("nros build: {note}");
            Ok(())
        }
        Ok(None) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const DESC: &str = "packages/boards/x/nros-board.toml";

    #[test]
    fn the_build_count_is_read_from_the_merged_kconfig() {
        assert_eq!(
            build_cpus("CONFIG_SMP=y\nCONFIG_MP_MAX_NUM_CPUS=4\n"),
            Some(4)
        );
        assert_eq!(build_cpus("CONFIG_SMP=y\n"), None);
    }

    #[test]
    fn more_cpus_than_the_board_is_refused_naming_both_sources_and_fixes() {
        let cfg = Path::new("build/zephyr/.config");
        let why = verdict("ws/img", Some((2, DESC)), Some((4, cfg))).unwrap_err();
        for want in [
            "CONFIG_MP_MAX_NUM_CPUS=4 in build/zephyr/.config",
            "`[board.sched] cores = 2` in packages/boards/x/nros-board.toml",
            "lower CONFIG_MP_MAX_NUM_CPUS to 2",
            "correct `[board.sched] cores`",
        ] {
            assert!(why.contains(want), "missing {want:?} in {why}");
        }
    }

    #[test]
    fn fewer_or_equal_is_silent_and_an_unstated_board_is_reported() {
        let cfg = Path::new("c");
        assert_eq!(verdict("i", Some((4, DESC)), Some((2, cfg))), Ok(None));
        assert_eq!(verdict("i", Some((2, DESC)), Some((2, cfg))), Ok(None));
        assert_eq!(verdict("i", None, Some((1, cfg))), Ok(None));
        let note = verdict("i", None, Some((2, cfg))).unwrap().unwrap();
        assert!(note.contains("not checked"), "{note}");
        assert_eq!(verdict("i", Some((2, DESC)), None), Ok(None));
    }
}
