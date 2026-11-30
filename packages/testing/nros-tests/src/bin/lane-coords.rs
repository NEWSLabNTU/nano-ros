//! Print a CI lane's fixture coordinates — RFC-0061 / phase-318 W4.d.
//!
//! ```console
//! $ lane-coords tier2-nightly                    # platform,lang,rmw — sorted
//! $ lane-coords tier2-nightly --platform nuttx   # …only that fixture platform
//! $ lane-coords tier2-nightly --module nuttx     # …every token that module owns
//! $ lane-coords tier2-nightly --modules          # the `just <mod>` set, deduped
//! $ lane-coords tier2 --cells                    # full cells, for inspection
//! $ lane-coords tier2 --build-lane               # build-test-fixtures lane= it needs
//! $ lane-coords tier2 --unclaimed                # NROS_TEST_UNCLAIMED for this lane
//! $ lane-coords --scope nuttx                    # every row a `just nuttx` run owns
//! $ lane-coords --scope nuttx --board NuttxRiscv  # …only that board's rows
//! $ lane-coords --scope nuttx --board NuttxArm --modules  # the modules its build schedules
//! ```
//!
//! # `--scope <module> --board <PlatformId>` is ONE board's slice (phase-558)
//!
//! The nightly runs one job per BOARD (user ruling 2026-11-13: "Have results
//! per board instead of per platform family"), and a board's job runs its
//! module's verbs. Those verbs build and test every board the module owns, so
//! the job narrows both to this slice: `NROS_FIXTURE_COORDS` for the build and
//! `NROS_TEST_COORDS` for the run, one file, so the two cannot select different
//! sets. A board the module does not own is refused, as is one with no row.
//!
//! # `--scope <module>` is a PLATFORM scope's coordinates (issue 1758)
//!
//! `just test <platform>` runs that platform module's suite, and before issue
//! 1758 it ran it UNSCOPED: a test of another platform reached by the module's
//! filter found its fixture unbuilt and skipped, which read as a pass. Now an
//! unscoped run claims every coordinate, so the platform run needs a scope of
//! its own — every manifest row (west leaves included) whose platform the
//! module owns, which is exactly what `just <module> build-fixtures` builds.
//!
//! # Why coordinates and not cells
//!
//! A lane's cost is not its cell count — it is the number of distinct
//! `(platform, lang, rmw)` FIXTURES it has to build, because cells share fixtures
//! and a fixture build is the expensive part. On the matrix as of 2026-07-30, 182
//! runtime cells collapse to 47 coordinates, and the pairwise cover's 37 cells
//! collapse to 33: an 80 % cell reduction that is only a 30 % build reduction.
//! That measurement is why tier 2 split into a 1-wise gate and a pairwise nightly
//! lane — see [`nros_tests::ci_lane`].
//!
//! `--cells` exists for reading, not for scripting.
//!
//! # The three output modes exist for the three consumers
//!
//! * bare — `fixtures-manifest.py --coords-from` and `NROS_FIXTURE_COORDS`, so a
//!   lane's build and its staleness gate derive from one computation;
//! * `--platform` / `--module` — one CI job builds one platform (or one `just`
//!   module, which can own several: `nuttx` covers arm AND riscv), and needs only
//!   its slice;
//! * `--modules` — the CI job MATRIX itself, so the platform list in a workflow
//!   yml is computed from `matrix::CELLS` instead of hand-written (it was
//!   hand-written in `nightly.yml`, where nothing notices it going stale).
//!
//! # `--build-lane` answers a DIFFERENT question (issue 0482)
//!
//! The coordinate modes above say which fixtures a lane must have FRESH. This
//! one says which fixtures must EXIST, which is a property of the RUN, not of
//! the cell selection. Answering both from the lane name alone is what let
//! `just build-test-fixtures lane=tier2` satisfy the preflight for a run that
//! then failed on 34 unbuilt coordinates.
//!
//! Every lane narrows its run at fixture RESOLUTION time now, to exactly
//! `coords(lane)`, so the answers coincide and `--build-lane` prints the lane
//! itself. (`--run-scope` printed the `NROS_TEST_SCOPE` NAME filter for a lane;
//! it printed `all` for every lane since phase-395 W19, and issue 1900 retired
//! it with that filter's reader.)

use nros_tests::{
    ci_lane::{CiLane, cells, coords},
    fixtures::lane::{Coord, is_in_lane, manifest_rows, west_leaves},
    matrix::PlatformId,
};
use std::collections::BTreeSet;

fn usage(got: Option<&str>) -> ! {
    eprintln!(
        "usage: lane-coords <tier1|tier2|tier2-nightly|merge> \
[--cells | --modules | --shard-modules <module> | --platform <token> | --module <name> | \
--build-lane | --unclaimed]\n       lane-coords --scope <just module> [--board <PlatformId>] [--modules]   (got {got:?})\n\
         \n\
         Prints `platform,lang,rmw` triples — the FIXTURE coordinates a lane\n\
         needs, which is what its cost is measured in. Cells share fixtures, so\n\
         cell count overstates the saving."
    );
    std::process::exit(2);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--scope") {
        let Some(module) = args.get(1) else {
            usage(Some("--scope without a module"))
        };
        // `--modules` last: the modules a scope's BUILD must schedule (below).
        let modules = args.last().map(String::as_str) == Some("--modules");
        let rest = &args[2..args.len() - usize::from(modules)];
        let tokens: Vec<&str> = match rest {
            [] => module_tokens(module),
            [flag, board] if flag == "--board" => board_tokens(module, board).to_vec(),
            [other, ..] => usage(Some(other.as_str())),
        };
        let set = scope_set(module, &tokens);
        if modules {
            print_scope_modules(module, &set);
        } else {
            for c in set {
                println!("{c}");
            }
        }
        return;
    }
    let lane = match args.first().map(String::as_str) {
        Some("tier1") => CiLane::Tier1,
        Some("tier2") => CiLane::Tier2,
        Some("tier2-nightly") => CiLane::Tier2Nightly,
        Some("merge") => CiLane::Merge,
        other => usage(other),
    };

    match args.get(1).map(String::as_str) {
        None => {
            for c in coords(lane) {
                println!("{c}");
            }
        }
        Some("--cells") => {
            for c in cells(lane) {
                println!("{c:?}");
            }
        }
        // Issue 0482 — one line, no trailing anything, so a shell can `$( )` it.
        Some("--build-lane") => println!("{}", lane.build_lane()),
        // Issue 1758 — may be EMPTY (a lane that claims everything), so the
        // line is printed either way and a shell `$( )` reads "".
        Some("--unclaimed") => println!("{}", lane.unclaimed_env_value()),
        Some("--modules") => {
            // Deduped: `nuttx` owns both NuttxArm and NuttxRiscv, `zephyr` owns
            // both ZephyrNativeSim and Fvp — one job each, not two.
            let mut mods: BTreeSet<&str> = cells(lane)
                .iter()
                .map(|c| c.platform.just_module())
                .collect();
            // Issue 2139 — a peer row is in the lane through a coordinate it
            // SERVES, and its own platform's module must then build it: the
            // C observer of the RTOS entry cells is a Linux row, and a lane
            // with those cells and no Linux cell would otherwise schedule no
            // module that builds it, then fail resolving it.
            mods.extend(serving_modules(&parse_coords(&coords(lane))));
            for m in mods {
                println!("{m}");
            }
        }
        // Issue 2548 — the modules ONE SHARD of the lane must build: its own,
        // plus the module of every row that SERVES one of its coordinates
        // (issue 2139's rule, applied to the shard's slice). A threadx shard
        // built only `threadx_linux`, while its run required the Linux C
        // observer that serves `threadx-linux,c,zenoh`.
        Some("--shard-modules") => {
            let Some(want) = args.get(2) else {
                usage(Some("--shard-modules without a module"))
            };
            let tokens = module_tokens(want);
            let slice: Vec<String> = coords(lane)
                .iter()
                .filter(|&c| tokens.iter().any(|t| c.split(',').next() == Some(*t)))
                .cloned()
                .collect();
            let mut mods: BTreeSet<&str> = BTreeSet::from([want.as_str()]);
            mods.extend(serving_modules(&parse_coords(&slice)));
            for m in mods {
                println!("{m}");
            }
        }
        Some("--platform") => {
            let Some(want) = args.get(2) else {
                usage(Some("--platform without a token"))
            };
            // Reject an unknown token rather than printing nothing: a typo would
            // otherwise make a CI job build zero fixtures and pass in seconds.
            if PlatformId::from_fixture_token(want).is_none() {
                eprintln!(
                    "unknown fixture platform token {want:?} — expected one of: {}",
                    PlatformId::ALL
                        .iter()
                        .flat_map(|p| p.fixture_tokens())
                        .copied()
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                std::process::exit(2);
            }
            print_prefixed(lane, &[want.as_str()]);
        }
        Some("--module") => {
            let Some(want) = args.get(2) else {
                usage(Some("--module without a name"))
            };
            let tokens = module_tokens(want);
            print_prefixed(lane, &tokens);
        }
        other => usage(other),
    }
}

/// `platform,lang,rmw` lines as coordinates.
fn parse_coords<'a>(lines: impl IntoIterator<Item = &'a String>) -> BTreeSet<Coord> {
    lines
        .into_iter()
        .filter_map(|c| {
            let p: Vec<&str> = c.split(',').collect();
            (p.len() == 3).then(|| (p[0].into(), p[1].into(), p[2].into()))
        })
        .collect()
}

/// The `just` modules owning a row that is in `selected` only through a
/// coordinate it SERVES (issue 2139).
fn serving_modules(selected: &BTreeSet<Coord>) -> BTreeSet<&'static str> {
    manifest_rows()
        .iter()
        .filter(|r| !r.serves.is_empty() && is_in_lane(r, selected))
        .filter_map(|r| PlatformId::from_fixture_token(&r.coord.0))
        .map(|p| p.just_module())
        .collect()
}

/// The fixture-platform tokens a `just` module owns, or exit 2 naming the
/// known modules — an unknown name must not scope a run to nothing.
fn module_tokens(want: &str) -> Vec<&'static str> {
    let tokens: Vec<&str> = PlatformId::ALL
        .iter()
        .filter(|p| p.just_module() == want)
        .flat_map(|p| p.fixture_tokens())
        .copied()
        .collect();
    if tokens.is_empty() {
        eprintln!(
            "unknown just module {want:?} — expected one of: {}",
            PlatformId::ALL
                .iter()
                .map(|p| p.just_module())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join(", ")
        );
        std::process::exit(2);
    }
    tokens
}

/// Print every manifest coordinate (west leaves included) on a platform the
/// module owns. A module with no rows is REFUSED: `NROS_TEST_COORDS` over an
/// empty file is itself refused by the resolver, and printing nothing would
/// hand the caller a file that fails every test for a reason about the file.
fn scope_set(module: &str, tokens: &[&str]) -> BTreeSet<String> {
    let set: BTreeSet<String> = manifest_rows()
        .iter()
        .map(|r| &r.coord)
        .chain(west_leaves().iter().map(|l| &l.coord))
        .filter(|(p, _, _)| tokens.contains(&p.as_str()))
        .map(|(p, l, r)| format!("{p},{l},{r}"))
        .collect();
    if set.is_empty() {
        eprintln!("{tokens:?} of module {module:?} own no fixture row — refusing an empty scope");
        std::process::exit(1);
    }
    set
}

/// The `just` modules a PLATFORM scope's build must schedule: its own, plus
/// the module of every row that SERVES one of the scope's coordinates. Issue
/// 2548's rule for a merge shard (`--shard-modules`), applied to a platform
/// scope and to one board's slice of it. The per-board nightly built its own
/// module alone, so once its run reached every consumer of its cells (issue
/// 2997), the Linux peers serving those cells (`int32-sink`,
/// `lifecycle-driver`, the C observer `linux_robot2`) were in its run and in
/// no build (nightly 46395483893, re-cut 6).
fn print_scope_modules(module: &str, set: &BTreeSet<String>) {
    let mut mods: BTreeSet<&str> = BTreeSet::from([module]);
    mods.extend(serving_modules(&parse_coords(set)));
    for m in mods {
        println!("{m}");
    }
}

/// The fixture-platform tokens of ONE board (`PlatformId`, spelled as
/// `matrix_platform` is in `board-support.toml`) that `module` owns, or exit 2
/// naming the module's boards.
fn board_tokens(module: &str, board: &str) -> &'static [&'static str] {
    let owned: Vec<&PlatformId> = PlatformId::ALL
        .iter()
        .filter(|p| p.just_module() == module)
        .collect();
    match owned.iter().find(|p| format!("{p:?}") == board) {
        Some(p) => p.fixture_tokens(),
        None => {
            eprintln!(
                "board {board:?} is not a board of just module {module:?} — expected one of: {}",
                owned
                    .iter()
                    .map(|p| format!("{p:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            std::process::exit(2);
        }
    }
}

/// Print the lane's coordinates whose platform is one of `tokens`.
///
/// A lane slice that comes out EMPTY is printed as nothing and exits 0, which a
/// caller cannot distinguish from "this platform needs no fixtures". That is a
/// real state (a platform can be entirely absent from a 1-wise cover), so it is
/// not an error here — but callers that dispatch a CI job per module must treat
/// an empty slice as "skip", never as "built everything".
fn print_prefixed(lane: CiLane, tokens: &[&str]) {
    for c in coords(lane) {
        if tokens.iter().any(|t| c.starts_with(&format!("{t},"))) {
            println!("{c}");
        }
    }
}
