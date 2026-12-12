//! How many cores one image's kernel schedules.
//!
//! Two facts can state it. The board descriptor's `[board.sched] cores` is
//! the SMP domain one image's kernel runs on (a lockstep pair is one core;
//! cores another image runs on under an AMP split are not this image's). The
//! image's own build configuration states how many of them it uses: on
//! Zephyr, `CONFIG_MP_MAX_NUM_CPUS` in its `.config`.
//!
//! The build wins, because it is what the image runs with. The disagreement
//! is one-sided:
//!
//! - the build states FEWER cores than the board: the image uses a subset,
//!   which is legitimate, and the build's count is taken with no finding;
//! - the build states MORE: the kernel is configured for cores the board
//!   does not have, which is a defective image whatever its contract (on
//!   Zephyr, SMP start-up waits for every configured core). It is refused
//!   ([`crate::cores::check_cores`]); a derivation that meets it reports it and uses the
//!   board's count.
//!
//! An emulator's run facts (QEMU `-smp`, an FVP's core count) are never a
//! source. They are a consistency check: an emulator offering fewer cores
//! than the board states would not exercise a placement
//! ([`crate::cores::emulator_offers_fewer`]).
//!
//! Gaps: the build's count is read for Zephyr only. NuttX
//! (`CONFIG_SMP_NCPUS`, 1 when `CONFIG_SMP` is unset), FreeRTOS SMP
//! (`configNUMBER_OF_CORES`) and ThreadX SMP (`TX_THREAD_SMP_MAX_CORES`)
//! state it too, and are not read yet.

use crate::rtos_realizer::Degradation;

/// The two statements of an image's core count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cores {
    /// `[board.sched] cores`, when the descriptor states it.
    pub board: Option<u16>,
    /// The image's build configuration, when it was read.
    pub build: Option<u16>,
}

/// The core count the derivation uses, and what it found on the way.
// #6328: serialisable, so the realized level (nros-rt-ir) can be emitted.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct ResolvedCores {
    /// `None`: nothing states it.
    pub n_cores: Option<u16>,
    /// `Some(build)` when the build states more cores than the board.
    pub build_exceeds_board: Option<u16>,
}

impl Cores {
    /// The count the derivation uses (see the module docs for the rule).
    pub fn resolve(self) -> ResolvedCores {
        match (self.board, self.build) {
            (Some(board), Some(build)) if build > board => ResolvedCores {
                n_cores: Some(board),
                build_exceeds_board: Some(build),
            },
            (_, Some(build)) => ResolvedCores {
                n_cores: Some(build),
                build_exceeds_board: None,
            },
            (board, None) => ResolvedCores {
                n_cores: board,
                build_exceeds_board: None,
            },
        }
    }
}

/// The findings about the core count: a build that states more cores than
/// the board, and an authored core pin the count cannot check because no
/// count is stated. `pinned_cores` are the cores authored sched tasks name.
pub fn core_findings(cores: Cores, pinned_cores: &[u32]) -> Vec<Degradation> {
    let r = cores.resolve();
    let mut out = Vec::new();
    if let (Some(build), Some(board)) = (r.build_exceeds_board, cores.board) {
        out.push(Degradation {
            node: "[board.sched] cores".into(),
            dim: "cores",
            reason: format!(
                "the image's build configuration runs {build} cores, but the board \
                 descriptor states {board}: work placed on core {board} or above would \
                 have no core to run on. The derivation uses {board}; correct the \
                 descriptor or the build"
            ),
        });
    }
    if r.n_cores.is_none() && !pinned_cores.is_empty() {
        let mut pins: Vec<u32> = pinned_cores.to_vec();
        pins.sort_unstable();
        pins.dedup();
        out.push(Degradation {
            node: "[board.sched] cores".into(),
            dim: "cores",
            reason: format!(
                "sched tasks are pinned to core(s) {pins:?}, but neither the board \
                 descriptor nor the build states how many cores the image has, so \
                 the pins cannot be checked. State `[board.sched] cores` in the \
                 board descriptor"
            ),
        });
    }
    out
}

/// Refused: an image's build states more cores than its board has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoresExceedBoard {
    pub board: u16,
    pub build: u16,
}

impl std::fmt::Display for CoresExceedBoard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the image's build configuration runs {} cores where the board descriptor \
             states {}: the kernel would wait for, or schedule on, cores that do not \
             exist. Correct `[board.sched] cores` or the build's core count",
            self.build, self.board
        )
    }
}

impl std::error::Error for CoresExceedBoard {}

/// Refuse a build that states more cores than the board.
pub fn check_cores(cores: Cores) -> Result<(), CoresExceedBoard> {
    match (cores.resolve().build_exceeds_board, cores.board) {
        (Some(build), Some(board)) => Err(CoresExceedBoard { board, build }),
        _ => Ok(()),
    }
}

/// An emulator offering fewer cores than the board states runs the image
/// on fewer cores than it was placed for, so it does not exercise the
/// placement. `Some(reason)` then, for the run's report.
pub fn emulator_offers_fewer(board: Option<u16>, emulator: Option<u16>) -> Option<String> {
    match (board, emulator) {
        (Some(b), Some(e)) if e < b => Some(format!(
            "the emulator offers {e} core(s) and the board descriptor states {b}: \
             this run does not exercise work placed on the other cores"
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(board: Option<u16>, build: Option<u16>) -> Cores {
        Cores { board, build }
    }

    #[test]
    fn the_build_wins_and_only_an_excess_is_a_finding() {
        // Nothing stated.
        assert_eq!(c(None, None).resolve().n_cores, None);
        // One side stated.
        assert_eq!(c(Some(4), None).resolve().n_cores, Some(4));
        assert_eq!(c(None, Some(2)).resolve().n_cores, Some(2));
        // Fewer in the build: legitimate, no finding.
        let r = c(Some(4), Some(2)).resolve();
        assert_eq!((r.n_cores, r.build_exceeds_board), (Some(2), None));
        assert!(core_findings(c(Some(4), Some(2)), &[]).is_empty());
        // Equal.
        assert_eq!(c(Some(2), Some(2)).resolve().n_cores, Some(2));
        // More in the build: the board's count, and a finding.
        let r = c(Some(2), Some(4)).resolve();
        assert_eq!((r.n_cores, r.build_exceeds_board), (Some(2), Some(4)));
        let f = core_findings(c(Some(2), Some(4)), &[]);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].dim, "cores");
        assert!(f[0].reason.contains("runs 4 cores"), "{}", f[0].reason);
    }

    #[test]
    fn an_excess_is_refused_on_any_image() {
        assert_eq!(
            check_cores(c(Some(2), Some(4))),
            Err(CoresExceedBoard { board: 2, build: 4 })
        );
        assert_eq!(check_cores(c(Some(4), Some(2))), Ok(()));
        assert_eq!(check_cores(c(None, Some(4))), Ok(()));
    }

    #[test]
    fn a_pin_with_no_count_is_a_finding() {
        let f = core_findings(c(None, None), &[1, 0, 1]);
        assert_eq!(f.len(), 1);
        assert!(f[0].reason.contains("[0, 1]"), "{}", f[0].reason);
        assert!(core_findings(c(Some(2), None), &[1]).is_empty());
        assert!(core_findings(c(None, None), &[]).is_empty());
    }

    #[test]
    fn an_emulator_with_fewer_cores_is_reported() {
        assert!(emulator_offers_fewer(Some(2), Some(1)).is_some());
        assert!(emulator_offers_fewer(Some(2), Some(2)).is_none());
        assert!(emulator_offers_fewer(Some(2), Some(4)).is_none());
        assert!(emulator_offers_fewer(None, Some(1)).is_none());
    }
}
