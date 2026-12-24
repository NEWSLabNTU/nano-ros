//! A fixture row's `rmw` must be what the artifact actually LINKED (issue 0831).
//!
//! `row_coord()` puts an RMW in every row's coordinate, `nros_lane_build_lane` selects on
//! it, and tier 2 reports coverage per coordinate. None of that ever looked at
//! the binary. It was wrong for two rows and had been for as long as they
//! existed: `workspace-rust-native-cyclonedds` and `workspace-rust-native-xrce`
//! built ZENOH, because on the cargo driver the backend came from the
//! `nros sync` selection facade (off `[system] rmw`) and nothing consulted the
//! image the row named. Measured on the artifact at the time: 0 occurrences of
//! Cyclone's `dds_`, 777 of zenoh-pico's `_z_`.
//!
//! The issue's own prescription: "add a runtime assertion rather than trusting
//! the coordinate — the artifact knows". This is it. The claim is now checked
//! against the thing it describes, so a regression is a red here rather than a
//! silently green coordinate.
//!
//! **Scope: `[[workspace_fixture]]` rows, and each row's OWN binary.** Both
//! halves of that narrowing were learned by getting it wrong — the first cut
//! walked every executable under every row's artifact root and produced 18
//! findings, none of them this bug:
//!
//! * A BRIDGE legitimately links two backends. `bridge-zenoh-to-xrce-fwd` is
//!   zenoh on one side and XRCE on the other; "exclusivity" is not a rule that
//!   applies to it.
//! * A MULTI-ROW LEAF shares one `target/` across rows with different RMWs
//!   (issue 0517). `int32-sink` has an xrce row and a cyclonedds row over the
//!   same directory, so no single binary there can satisfy both, and blaming
//!   either is a false accusation.
//! * A RENAME leaves an ORPHAN. Repointing these two rows at their new images
//!   left the old `linux_entry` beside the new `linux_xrce_entry` — issue
//!   0215's class, and not what this gate is about.
//!
//! Naming the row's binary from the manifest (field 13's `<image>_entry`, or
//! field 4's `entry`) removes all three at once, and is the same derivation the
//! resolvers use.
//!
//! **A program that opens no session has a NOMINAL rmw** (issue 2472). Every
//! row names one, so a session-less program (the `nros-log` demo) is recorded
//! on zenoh; the artifact says which kind it is, by whether it links the RMW
//! layer at all ([`RMW_LAYER`]), and such a row is held to linking no backend.
//!
//! **Reads PREBUILT artifacts only** (AGENTS.md "No compilation inside tests").
//! A lane that built no readable artifact SKIPS loudly, never passes silently.
//!
//! ## Symbols are not behaviour (issue 1310)
//!
//! Issue 0831's prescription — "add a runtime assertion rather than trusting
//! the coordinate — the artifact knows" — was read as *inspect the artifact*,
//! and `nm` proves only that a backend was LINKED. Issue 1295 then hit these
//! same two rows: `workspace-rust-native-cyclonedds` linked Cyclone (this gate
//! green, 350+ `dds_` symbols) and could not create a publisher, because the
//! `nros` umbrella never got the `rmw-cyclonedds` MARKER that forwards
//! `needs-type-descriptors`. Two bugs, one gate, the same two rows, and the
//! second was invisible to it.
//!
//! So the second test below RUNS the row's binary. The split is deliberate:
//! `nm` answers "was it linked" for every row cheaply, and the run answers
//! "does it work" for the rows this host can start.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

/// Symbols that prove a backend is linked: the backend's own C namespace, which
/// nothing else defines. `(rmw name, symbol prefix)`.
const BACKENDS: &[(&str, &str)] = &[("zenoh", "_z_"), ("cyclonedds", "dds_"), ("xrce", "uxr_")];

/// Issue 2472 -- the count key for the RMW LAYER itself: the code of the
/// `nros-rmw` abstraction and the `nros-node` executor that opens a session
/// through it, which every backend sits under and every session-opening
/// program links whatever its language (`nros-c`/`nros-cpp` carry both).
///
/// It is what tells a row's two kinds of "links none of it" apart:
///
/// * the layer is linked and the declared backend is not -- the program can
///   open a session and has nothing to open it with. That is issue 0831's
///   defect (or rustc's staticlib DCE dropping the backend, issue 0155), and
///   it stays a red;
/// * the layer is not linked -- the program opens no session at all, so the
///   row's `rmw` is NOMINAL. Every row names one (`row_coord()` defaults it,
///   `[[workspace_fixture]]` requires it, and `matrix_cells.rs` A5 records the
///   logging-smoke images on zenoh for exactly this reason); there is no
///   backend for it to be true or false about. What such a row still owes is
///   that NO backend reached it either, which is asserted.
///
/// Derived from the artifact, never listed by row: `examples/linux/rust/logging`
/// (the `nros-log` sink alone) and `log-arena-probe` (the `nros-log` arena plus
/// `nros_node::boot_report`) are such rows today, and a row that gains a
/// session gains the layer and is checked like every other.
const RMW_LAYER: &str = "(rmw layer)";

/// The code that IS the RMW layer, as the length-prefixed identifier path both
/// Rust manglings spell it with (legacy and v0 alike prefix each ident and
/// write a path's idents back to back; the selftest has one of each). The
/// digit before it must not be part of a longer length, or a crate called
/// `nros_rmw_<ten more>` would match.
///
/// `nros-rmw` whole, but of `nros-node` only its `executor` module -- the code
/// that opens the session. The whole node crate was the key until
/// `log-arena-probe` reached tier 2: it links `nros-node` for `boot_report`
/// alone (the boot record its test reads out of the live process), opens no
/// session, and read as "links the layer and none of its declared zenoh". A
/// module of the node crate that opens nothing is no evidence of a session.
const RMW_LAYER_IDENTS: &[&str] = &["8nros_rmw", "9nros_node8executor"];

fn names_rmw_layer_crate(symbol: &str) -> bool {
    RMW_LAYER_IDENTS.iter().any(|ident| {
        symbol.match_indices(ident).any(|(at, _)| {
            !symbol[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_digit())
        })
    })
}

/// Count all three namespaces in ONE read of the artifact's symbol table.
///
/// One pass rather than one per backend: the first cut ran up to seven `nm`
/// invocations per binary across every artifact tree and blew the 60 s nextest
/// timeout.
///
/// Issue 2122 -- read IN PROCESS (`nros_tests::elf`), not by `nm`. The `nm`
/// sweep put one child process per artifact under a wall-clock budget, and
/// what that budget measured was the host: 9 s for one binary on a loaded
/// tier-2 runner against 0.04 s idle (issue 2127), and 21.4 s for the whole
/// sweep on a cold page cache here against 0.9 s warm. The reader touches only
/// the header, the section headers, `.symtab` and its string table, and there
/// is no child to start, drain or kill -- so there is no budget either: a read
/// either answers or names why it could not.
fn backend_symbols(bin: &Path) -> Result<BTreeMap<&'static str, usize>, String> {
    let elf = nros_tests::elf::read(bin)?;
    if elf.symbols.is_empty() {
        return Err("no static symbol table (`.symtab`) -- the image is stripped".into());
    }
    Ok(count_backend_symbols(&elf))
}

/// Count each backend's namespace among the functions an image LINKS.
///
/// Split out from the read so it can be exercised against known input -- see
/// `the_symbol_counter_reads_local_and_global_text_symbols`. This is the part
/// that was wrong twice while writing the gate, in both directions, and a
/// third time silently (issue 2122): it counted only STATIC definitions, so an
/// image that links its backend as a shared library (`linux_cyclonedds_entry`
/// in the C workspace: `NEEDED libddsc.so.0`, 51 `U dds_` and no `T dds_`)
/// read as "links no backend at all", was filed under unreadable, and its row
/// was never checked.
fn count_backend_symbols(elf: &nros_tests::elf::Elf) -> BTreeMap<&'static str, usize> {
    let mut counts: BTreeMap<&'static str, usize> = BACKENDS.iter().map(|(n, _)| (*n, 0)).collect();
    counts.insert(RMW_LAYER, 0);
    // `is_text` is `nm`'s `T` OR `t`: a symbol DEFINED in a code section,
    // global or local. Static linking decides which binding a backend's
    // symbols get -- the bridge workspace's 350 `dds_` symbols are all local --
    // and the gate must not. `is_import` is `U`: these artifacts are LINKED
    // executables, so an undefined reference is one a shared library resolves
    // at load, which links that backend just as surely. Data and weak symbols
    // count as neither -- a weak reference may stay unresolved, and a datum
    // named like a backend is not its code.
    for sym in elf
        .symbols
        .iter()
        .filter(|s| elf.is_text(s) || elf.is_import(s))
    {
        for (name, prefix) in BACKENDS {
            if sym.name.starts_with(prefix) {
                *counts.get_mut(name).expect("seeded above") += 1;
            }
        }
        if names_rmw_layer_crate(&sym.name) {
            *counts.get_mut(RMW_LAYER).expect("seeded above") += 1;
        }
    }
    counts
}

/// The gate's negative control, on the normal path.
///
/// AGENTS.md "a gate must run its own selftest": *a negative control nobody
/// runs decays into a comment*. This one is not decorative — the counter was
/// wrong TWICE while the gate was being written, and each time silently wrong
/// in the direction that makes the gate useless:
///
/// * matching the substring `" T dds_"` missed LOCAL symbols, so a binary with
///   350 `t dds_` entries read as "links no cyclonedds";
/// * counting any line merely CONTAINING a prefix would match data symbols
///   and weak references, so a binary that only names a backend would read
///   as carrying it, and the gate could not fail. (A non-weak `U` import DOES
///   count since issue 2122: in a linked executable a shared library resolves
///   it, so the backend is linked.)
///
/// So it asserts both directions against known input, every run.
#[test]
fn the_symbol_counter_reads_local_and_global_text_symbols() {
    use nros_tests::elf::{STB_WEAK, synth};
    const GLOBAL: u8 = 1;
    const LOCAL: u8 = 0;
    let dir = tempfile::tempdir().expect("tempdir");
    let read = |syms: &[synth::SymSpec<'_>]| {
        let p = dir.path().join("image.elf");
        std::fs::write(&p, synth::build(true, false, syms)).expect("write");
        backend_symbols(&p).expect("a synthesised ELF reads")
    };
    let c = read(&[
        ("z_open", GLOBAL, "text"),
        ("_z_send_frame", LOCAL, "text"),
        ("dds_alloc", LOCAL, "text"),
        ("dds_create_participant", GLOBAL, "text"),
        ("dds_root_cfgelems", LOCAL, "data"),
        ("uxr_init_session", GLOBAL, "text"),
        ("uxr_weak_hook", STB_WEAK, "text"),
        ("uxr_weak_ref", STB_WEAK, "undef"),
    ]);

    // LOCAL (`t`) and GLOBAL (`T`) both count — the bug that called a linked
    // backend absent. The `dds_` DATUM does not.
    assert_eq!(c["cyclonedds"], 2, "one local + one global `dds_` function");
    // `z_open` does not start with `_z_`; only the prefixed one counts.
    assert_eq!(c["zenoh"], 1, "only `_z_`-prefixed symbols");
    // The weak definition is `W` and the weak reference `w`, not `T`/`U` -- a
    // weak reference may stay unresolved, so it carries nothing.
    assert_eq!(
        c["xrce"], 1,
        "the weak definition and weak reference must not count"
    );

    // A backend linked as a SHARED library shows only `U` references, and it
    // is linked all the same (issue 2122: the C workspace's Cyclone image).
    let shared = read(&[("main", GLOBAL, "text"), ("dds_write", GLOBAL, "undef")]);
    assert_eq!(shared["cyclonedds"], 1, "a `U dds_` import links Cyclone");

    // And the counter must be able to report ZERO, which is what the main
    // test's "links none of it" assertion keys on.
    let none = read(&[("unrelated_symbol", GLOBAL, "text")]);
    assert_eq!(none.values().sum::<usize>(), 0);

    // Issue 2472 -- the RMW layer is counted on its own key, in both manglings,
    // and a longer identifier that merely starts with the crate name is not it.
    let layer = read(&[
        (
            "_ZN8nros_rmw6Config3new17h0123456789abcdefE",
            GLOBAL,
            "text",
        ),
        ("_RNvCs1234_9nros_node8executor4open", LOCAL, "text"),
        (
            "_ZN18nros_rmw_zenoh_xyz4open17h0123456789abcdefE",
            GLOBAL,
            "text",
        ),
        ("_ZN8nros_log4emit17h0123456789abcdefE", GLOBAL, "text"),
        (
            "_ZN9nros_node8executor4spin8Executor4open17h0123456789abcdefE",
            GLOBAL,
            "text",
        ),
        // The node crate OUTSIDE its executor is not the layer: these are the
        // `boot_report` symbols `log-arena-probe` links, in both manglings
        // (the v0 one copied from the built probe), and that probe opens no
        // session.
        (
            "_RNvNtNtCsa1IwDA7CJRC_9nros_node11boot_report7enabled4init",
            GLOBAL,
            "text",
        ),
        (
            "_ZN9nros_node11boot_report10checkpoint17h0123456789abcdefE",
            GLOBAL,
            "text",
        ),
    ]);
    assert_eq!(
        layer[RMW_LAYER], 3,
        "two legacy + one v0 symbol of the layer, and no `boot_report` symbol"
    );
    assert_eq!(none[RMW_LAYER], 0, "an image without the layer reads zero");

    // A file that cannot be read is NO VERDICT (`Err`), never zero of
    // everything: zero would read as "links none of the declared backend".
    let bogus = dir.path().join("not-an-elf");
    std::fs::write(&bogus, b"#!/bin/sh\n").expect("write");
    assert!(backend_symbols(&bogus).is_err());
}

/// Issue 1690 — map `f` over `items` on a bounded pool of threads, results in
/// input order.
///
/// Both tests here visit EVERY `workspace_fixture` row, and they did it one row
/// after another, so their wall time was the SUM over rows: the runtime test was
/// killed at nextest's 60 s terminate with no message (solo too, so not load),
/// and the `nm` test sat at 54.8 s. A sum grows with every row anybody adds; a
/// pool's wall time is bounded by the slowest row times the row count over the
/// pool width. Rows are independent by construction — each run gets its own
/// `ROS_DOMAIN_ID` and its own process group — so nothing is shared to order.
///
/// Width is the host's parallelism capped at [`POOL_CAP`]: the rows open RMW
/// sessions, and a 64-way box gains nothing from 64 concurrent discoveries.
fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    let width = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, POOL_CAP)
        .min(items.len().max(1));
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<R>>> = Mutex::new((0..items.len()).map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..width {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else { break };
                    let r = f(item);
                    out.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
                }
            });
        }
    });
    out.into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .into_iter()
        .map(|r| r.expect("every index was visited"))
        .collect()
}

/// [`par_map`]'s width ceiling.
const POOL_CAP: usize = 8;

/// [`par_map`]'s negative control, on the normal path: results come back in
/// INPUT order, every item is visited exactly once, and the items run
/// concurrently. The last is the property issue 1690 needed — a serial map of
/// these eight 300 ms items takes 2.4 s, which this refuses.
#[test]
fn the_row_pool_runs_rows_concurrently_and_keeps_their_order() {
    let items: Vec<usize> = (0..8).collect();
    let t0 = std::time::Instant::now();
    let out = par_map(&items, |i| {
        std::thread::sleep(std::time::Duration::from_millis(300));
        i * 10
    });
    let took = t0.elapsed();
    assert_eq!(out, (0..8).map(|i| i * 10).collect::<Vec<_>>());
    let width = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(POOL_CAP);
    if width >= 2 {
        assert!(
            took < std::time::Duration::from_millis(300 * 8 - 300),
            "8 x 300 ms on a pool of {width} took {took:?} -- the rows ran serially"
        );
    }
    assert!(par_map(&[] as &[usize], |i| *i).is_empty());
}

/// Does this row build a GENERATED entry (`<image>_entry`), rather than the
/// OWNED package its image names with `entry =`? A row with no image names
/// its entry by hand, which is the generated shape's predecessor and boots
/// the same way.
fn row_entry_is_generated(fixture_id: &str) -> bool {
    let Ok(record) = nros_tests::fixtures::current_workspace_fixture_record(fixture_id) else {
        return true;
    };
    let fields: Vec<&str> = record.split('\x1f').collect();
    match (
        fields.get(4).filter(|f| !f.is_empty()),
        fields.get(13).filter(|f| !f.is_empty()),
    ) {
        (Some(entry), Some(image)) => {
            *entry == nros_orchestration_ir::entry_names::entry_package_name(image)
        }
        _ => true,
    }
}

/// The binary this row declares, if it is built.
///
/// Named from the manifest rather than found by walking: a walk cannot tell a
/// row's own artifact from an orphan left by a rename or from a sibling row's
/// binary in a shared `target/`, and both mistakes read as this bug.
fn row_binary(fixture_id: &str, root: &Path) -> Option<PathBuf> {
    let record = nros_tests::fixtures::current_workspace_fixture_record(fixture_id).ok()?;
    let fields: Vec<&str> = record.split('\x1f').collect();
    // The manifest resolves the row's entry (field 4): the GENERATED
    // `<image>_entry`, or the OWNED package an image names with `entry =`
    // (RFC-0071 D19). Deriving `<image>_entry` here instead missed every
    // owned-entry row, so the audit located none of them and said nothing.
    let name = match fields.get(4).filter(|f| !f.is_empty()) {
        Some(entry) => entry.to_string(),
        None => nros_orchestration_ir::entry_names::entry_package_name(
            fields.get(13).filter(|f| !f.is_empty())?,
        ),
    };
    // Two layouts: a cargo profile dir, or the top of a cmake binary dir.
    // treewalk-exempt: the root is the row's build output and the binary is
    // an artifact in it; the walk is depth-bounded (2) and skips cargo's caches.
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((d, depth)) = stack.pop() {
        let candidate = d.join(&name);
        if candidate.is_file() {
            return Some(candidate);
        }
        if depth >= 2 {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir()
                && !matches!(
                    e.file_name().to_string_lossy().as_ref(),
                    "deps" | "build" | "incremental" | ".fingerprint"
                )
            {
                stack.push((p, depth + 1));
            }
        }
    }
    None
}

/// The row's built binary, if [`row_binary`] can locate it. Whether that
/// build is this checkout's is [`current_builds`]'s question, asked of every
/// located row at once.
///
/// issue 1620 — also counts the rows this run's lane PROMISED
/// (coordinate-scoped, in lane, no light-tier opt-out) into `promised`, so an
/// audit that located none of them FAILS instead of skipping. Deliberately not
/// a per-row failure: `row_binary` is a locator over `artifact_root`, and for
/// rows whose images land elsewhere (the Zephyr workspace rows share
/// `examples/workspaces/<ws>/target` with their host siblings while the image
/// lands in the Zephyr build root) "not located" is not evidence of "not
/// built". Zero located out of N promised is — either the lane did not build
/// what it promised, or the locator has rotted, and both are findings.
fn built_row_binary(
    row: &nros_tests::fixtures::lane::Row,
    promised: &mut usize,
) -> Option<PathBuf> {
    if nros_tests::fixtures::lane::absent_row_breaks_promise(row) {
        *promised += 1;
    }
    // Issue 2940 -- a row OUTSIDE this run's lane was not built by this run, so
    // whatever sits in its directory is some earlier run's: on a persistent
    // fixture tree, a museum binary. Never audit it.
    if let Some(coords) = nros_tests::fixtures::lane::run_coords()
        && !nros_tests::fixtures::lane::is_in_lane(row, coords)
    {
        return None;
    }
    let root = nros_tests::project_root().join(&row.artifact_root);
    root.is_dir().then(|| row_binary(&row.id, &root)).flatten()
}

/// The located rows whose build is THIS checkout's: the resolvers' own
/// `.inputsig` check, which locating by path skipped (issue 2940). A stale row
/// is a red naming the row, never a silent drop; one with no stamp was not
/// built here and counts as not located.
///
/// GitHub #7668 -- the red names EVERY stale row at once, each with its own
/// rebuild command. It used to panic on the first, so a reused fixture tree
/// took one run per leftover row to clear.
///
/// One batched signature run for every row (release blocker B39): checked one
/// row at a time, ~0.2 s of bash each, the tier2-nightly lane's ~400 rows
/// spent this test's whole 60 s before a symbol was read.
fn current_builds(
    located: Vec<(&nros_tests::fixtures::lane::Row, PathBuf)>,
) -> Vec<(&nros_tests::fixtures::lane::Row, PathBuf)> {
    let ids: Vec<&str> = located.iter().map(|(row, _)| row.id.as_str()).collect();
    let started = std::time::Instant::now();
    let verdicts = nros_tests::fixtures::workspace_rows_build_are_current(&ids)
        .unwrap_or_else(|e| panic!("rmw-coordinate-truth: {e}"));
    eprintln!(
        "rmw-coordinate-truth: checked {} located build(s) against this checkout in {:.1?}",
        ids.len(),
        started.elapsed()
    );
    let mut current = Vec::new();
    let mut stale = Vec::new();
    for (located, verdict) in located.into_iter().zip(verdicts) {
        match verdict {
            Ok(true) => current.push(located),
            Ok(false) => {}
            Err(e) => stale.push(e.to_string()),
        }
    }
    assert!(
        stale.is_empty(),
        "rmw-coordinate-truth: {} located build(s) are not this checkout's:\n  {}",
        stale.len(),
        stale.join("\n  ")
    );
    current
}

/// Issue 1875 -- can this ELF run as a process on THIS machine? Compares the
/// ELF class and `e_machine` with the host's. A file that is not an ELF, or a
/// host this does not model, answers yes: the test then runs it, as before.
fn runs_on_this_host(bin: &Path) -> bool {
    let mut head = [0u8; 20];
    let Ok(mut f) = std::fs::File::open(bin) else {
        return true;
    };
    use std::io::Read;
    if f.read_exact(&mut head).is_err() || &head[..4] != b"\x7fELF" {
        return true;
    }
    let class64 = head[4] == 2;
    let machine = u16::from_le_bytes([head[18], head[19]]);
    match std::env::consts::ARCH {
        "x86_64" => class64 && machine == 62,
        "aarch64" => class64 && machine == 183,
        _ => true,
    }
}

/// The audit located nothing. In a gated run that promised rows, that is a
/// broken promise and FAILS (issue 0584 part 2 — no `[SKIPPED]` marker, so no
/// rewrite can count it as a skip). Otherwise nothing was promised, and a skip
/// is the honest verdict.
fn none_located(promised: usize, why: &str) -> ! {
    assert!(
        promised == 0,
        "Test fixture binary MISSING for an in-lane coordinate — this run's lane \
         selected {promised} workspace row(s) and the audit located the built \
         artifact of none of them ({why}). A gated run already asserted the \
         lane's fixtures are built, so this is a broken promise, not an \
         environment skip (issue 0584). Build them (`just build-test-fixtures \
         lane=<this lane>`), or, if they ARE built, `row_binary` no longer \
         models where they land."
    );
    nros_tests::unmet!("no generated entry could be checked here — {why}");
}

/// Does this workspace declare a `[[bridge]]`?
///
/// A bridge links TWO backends on purpose — `from = "zenoh:zen"`,
/// `to = "cyclonedds:dds"` — so the exclusivity half of this gate does not
/// apply to it. Read from the bringup rather than kept as a list of row ids:
/// the declaration is the reason, and a list would need editing every time a
/// bridge workspace is added or renamed.
///
/// The PRESENCE half still applies, and should: a bridge row declaring
/// `cyclonedds` and linking none of it is the same defect as anywhere else.
fn declares_a_bridge(ws_dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(ws_dir.join("src")) else {
        return false;
    };
    rd.flatten().any(|e| {
        std::fs::read_to_string(e.path().join("system.toml"))
            .map(|t| t.lines().any(|l| l.trim() == "[[bridge]]"))
            .unwrap_or(false)
    })
}

#[test]
fn a_rows_rmw_is_the_backend_its_artifact_linked() {
    let mut checked = 0usize;
    let mut unread: Vec<String> = Vec::new();
    let mut wrong: Vec<String> = Vec::new();
    let mut promised = 0usize;

    // Locate serially (cheap, and it counts `promised`), then read the located
    // binaries' symbol tables on a pool (issue 1690): summed over every row,
    // the old `nm` sweep reached 54.8 s of a 60 s budget.
    let mut located: Vec<(&nros_tests::fixtures::lane::Row, PathBuf)> = Vec::new();
    let locate_started = std::time::Instant::now();
    for row in nros_tests::fixtures::lane::manifest_rows() {
        if row.kind != "workspace_fixture" {
            continue;
        }
        let declared = row.coord.2.as_str();
        // Only the backends with a symbol signature. `uorb` and friends are not
        // skipped quietly for convenience — they have no C namespace to key on,
        // and inventing one would be a check that cannot fail.
        if !BACKENDS.iter().any(|(n, _)| *n == declared) {
            continue;
        }
        // Not located: `built_row_binary` says why that alone fails nothing,
        // and `none_located` when it does.
        if let Some(bin) = built_row_binary(row, &mut promised) {
            located.push((row, bin));
        }
    }
    let located = current_builds(located);
    let locate_took = locate_started.elapsed();
    // Timed per row and printed on every run, pass or fail (issue 1984), so a
    // slow host says where the time went. Not BOUNDED: issue 2122 -- there is no
    // child process to kill any more, and a budget only measured the host.
    let sweep_started = std::time::Instant::now();
    let symbols = par_map(&located, |(_, bin)| {
        let t0 = std::time::Instant::now();
        (backend_symbols(bin), t0.elapsed())
    });
    let sweep_took = sweep_started.elapsed();
    let mut slowest: Vec<(std::time::Duration, &str)> = located
        .iter()
        .zip(&symbols)
        .map(|((row, _), (_, took))| (*took, row.id.as_str()))
        .collect();
    slowest.sort_by_key(|a| std::cmp::Reverse(a.0));
    eprintln!(
        "rmw-coordinate-truth: located {} binar{} in {locate_took:.1?}, read their \
         symbol tables in {sweep_took:.1?}; slowest: {}",
        located.len(),
        if located.len() == 1 { "y" } else { "ies" },
        slowest
            .iter()
            .take(5)
            .map(|(d, id)| format!("{id} {d:.1?}"))
            .collect::<Vec<_>>()
            .join(", ")
    );

    for ((row, bin), (verdict, _)) in located.iter().zip(symbols) {
        let declared = row.coord.2.as_str();
        {
            // A located artifact that cannot be read is NO VERDICT for its row,
            // and no verdict is a red (issue 2122), never a quiet skip: before,
            // an unreadable binary -- and one with no backend symbols at all --
            // was counted aside and the row passed unchecked.
            let counts = match verdict {
                Ok(c) => c,
                Err(why) => {
                    unread.push(format!("{}: {} -- {why}", row.id, bin.display()));
                    continue;
                }
            };
            checked += 1;

            let linked: Vec<&str> = BACKENDS
                .iter()
                .map(|(n, _)| *n)
                .filter(|n| counts[n] > 0)
                .collect();
            // Issue 2472 -- no RMW layer: a program that opens no session, whose
            // row's `rmw` is nominal (see `RMW_LAYER`). Nothing to compare the
            // claim with, but a backend that reached it anyway came from
            // nowhere the row states, and that is still wrong.
            if counts[RMW_LAYER] == 0 {
                if !linked.is_empty() {
                    wrong.push(format!(
                        "{}: {} links no RMW layer (opens no session, so its rmw \
                         `{declared}` is nominal), yet links {}",
                        row.label(),
                        bin.display(),
                        linked.join(" and ")
                    ));
                }
                continue;
            }
            if counts[declared] == 0 {
                wrong.push(format!(
                    "{}: row declares rmw `{declared}`, but {} links none of it",
                    row.label(),
                    bin.display()
                ));
                continue;
            }
            // Exclusivity. Two backends in one image is not a lie about which it
            // has, but it is not a working image either: the runtime refuses to
            // choose ("more than one RMW backend is registered and no $NROS_RMW
            // selector was set"), so the coordinate still describes nothing that
            // runs. The fix is a facade carve-out — issue 0270's shape, because
            // cargo cannot subtract a default.
            let extra: Vec<&str> = linked.iter().copied().filter(|n| *n != declared).collect();
            if !extra.is_empty() && !declares_a_bridge(&nros_tests::project_root().join(&row.dir)) {
                wrong.push(format!(
                    "{}: row declares rmw `{declared}`, but {} ALSO links {} — \
                     the runtime refuses to pick between registered backends",
                    row.label(),
                    bin.display(),
                    extra.join(" and ")
                ));
            }
        }
    }

    if located.is_empty() {
        none_located(promised, "no workspace artifact was located");
    }

    assert!(
        unread.is_empty() && wrong.is_empty(),
        "{} artifact(s) do not link the RMW their fixture row claims and {} could \
         not be read (checked {checked}):\n  {}",
        wrong.len(),
        unread.len(),
        wrong
            .iter()
            .chain(&unread)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n  ")
    );
}

/// How long an entry gets to reach its own exit.
///
/// A generated hosted entry spins forever by default (issue 1439), so
/// [`run_entry`] hands it a 1 ms `NROS_ENTRY_SPIN_MS` budget: it registers its
/// nodes, spins once, and returns. Generous because a Cyclone entry does discovery first, and a
/// loaded CI box is slow — but bounded, because a HANG is a finding too and
/// must not become a hung suite.
///
/// Issue 1690 — 20 s, measured: solo on this host the slowest of 73 rows took
/// 3.8 s (`workspace-cpp-native-xrce`, failing its Agent lookup), so 20 s is
/// five times the worst legitimate row. It was 45 s, which a single hung row
/// spent out of nextest's 60 s terminate on its own; with the rows on
/// [`par_map`] the worst case is now one budget plus the rest of the pool.
const RUN_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

/// How many of an entry's last output lines a no-session verdict carries
/// (issue 2420): enough for the session-open attempt and its error, few
/// enough that 59 rows failing at once stay readable.
const NO_SESSION_TAIL_LINES: usize = 12;

/// The last `n` non-empty lines of an entry's output, indented under its
/// verdict, or a line saying it printed nothing.
fn output_tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() {
        return "      (the entry printed nothing)".to_string();
    }
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|l| format!("      | {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The budget for an image that cannot be told to stop (`baked_row_locator`):
/// it is judged on its setup line and then killed, so its budget is how long
/// it may take to get there. The threadx-linux Rust entry prints it within a
/// second here.
const BAKED_RUN_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

/// Run one entry to completion, or kill it at `budget`.
///
/// Returns `(exit status if it exited on its own, combined output)`.
fn run_entry(
    bin: &Path,
    env: &[(String, String)],
    budget: std::time::Duration,
) -> (Option<std::process::ExitStatus>, String) {
    let mut cmd = Command::new(bin);
    // Issue 1819 — the row's peer, started by THIS test, named to the entry.
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // The DDS bus is pinned to loopback by a profile FILE, never by a variable
    // a test exports (issue 1009), and OUR half needs it as much as a `ros2`
    // peer does (issue 1137) — without it this test would discover whatever
    // else is on the LAN and report its findings as ours.
    nros_tests::dds_isolation::apply_to_command(&mut cmd);
    // Each row on its own domain, so two rows running at once cannot see each
    // other and read a neighbour's traffic as their own.
    cmd.env(
        "ROS_DOMAIN_ID",
        nros_tests::unique_ros_domain_id().to_string(),
    );
    // Register, spin one bounded tick, exit — the question here is whether
    // registration succeeds, not whether the node keeps running.
    cmd.env("NROS_ENTRY_SPIN_MS", "1");
    nros_tests::process::set_new_process_group(&mut cmd);

    let Ok(mut child) = cmd.spawn() else {
        return (None, String::new());
    };
    let deadline = std::time::Instant::now() + budget;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if std::time::Instant::now() >= deadline => {
                nros_tests::process::kill_process_group(&mut child);
                break None;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => break None,
        }
    };
    let out = child.wait_with_output().ok();
    let text = out
        .map(|o| {
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
        })
        .unwrap_or_default();
    (status, text)
}

/// Issue 1819 — the locators of the peers this test starts for one row, so a
/// row whose session cannot open is a finding, never "this host runs no
/// router".
///
/// Issue 3074 — the zenoh router is shared by every row, but the XRCE
/// Agent is the ROW's own. One Agent served every xrce row on the pool, and it
/// creates each client's DDS entities one request at a time, while a client
/// then waited at most 1 s for each answer (GitHub #6195 replaced that with a
/// wait that lasts while the Agent is alive, `xrce.entity_confirm_timeout_ms`). An
/// action client, which confirms the most entities, then timed out behind its
/// neighbours and read as issue 1295's `NodeRegister` defect (re-cut 8 tier 1).
struct RowPeers {
    zenoh: Option<String>,
    xrce: Option<String>,
}

/// The `[[node]]` endpoints of a bridge row's tracked `nros-bridge.toml`, as
/// `(name, rmw)`. A plain line reader: the file is ours and flat, and the test
/// crate needs no TOML dependency for two keys.
fn bridge_nodes(row_dir: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(row_dir.join("src")) else {
        return out;
    };
    for pkg in rd.flatten() {
        let Ok(text) = std::fs::read_to_string(pkg.path().join("nros-bridge.toml")) else {
            continue;
        };
        let (mut name, mut rmw, mut in_node) = (None::<String>, None::<String>, false);
        let mut flush = |name: &mut Option<String>, rmw: &mut Option<String>| {
            if let (Some(n), Some(r)) = (name.take(), rmw.take()) {
                out.push((n, r));
            }
        };
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                if in_node {
                    flush(&mut name, &mut rmw);
                }
                in_node = line == "[[node]]";
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim().trim_matches('"').to_string();
            match k.trim() {
                "name" if in_node => name = Some(v),
                "rmw" if in_node => rmw = Some(v),
                _ => {}
            }
        }
        if in_node {
            flush(&mut name, &mut rmw);
        }
    }
    out
}

/// The locator a row's image BAKES, when the row is not a `linux` image.
///
/// Only the `linux` board reads `NROS_LOCATOR` at RUN time. Every other image
/// that runs as a host process (threadx-linux; freertos-posix) dials what its
/// build compiled in: the bringup's `[image.<id>] locator`, or a row env that
/// `option_env!` read at BUILD time. So the environment this test hands such a
/// process reaches nothing, and a router on a fresh port is one the image
/// never dials. tier 2 caught exactly that on 2026-10-16:
/// `workspace-rust-threadx-linux{,-realtime}` bake `tcp/127.0.0.1:9030` and
/// `:9091`, and both read as "the backend refused the session although its
/// peer was started for it". Same rule as `check-image-locator-bake`'s rule 5
/// (issue 1865) for a `just` recipe: the router's port comes from the image.
///
/// Issue 1933 — a locator is a property of a backend that DIALS a peer. A DDS
/// image (`workspace-{c,cpp}-freertos-posix`, cyclonedds) discovers its peers
/// and bakes no locator because it has none to bake, so asking it for one made
/// `unmet!` refuse both rows on tier 2. Same predicate as [`peer_locator`]:
/// [`dials_a_peer`].
///
/// Called once per row, BEFORE the peers start and before the row pool
/// (`a_rows_entry_registers_its_nodes_at_runtime`): an `unmet!` here is the
/// test's verdict naming the row, never a panic in a scoped worker thread.
fn baked_row_locator(row: &nros_tests::fixtures::lane::Row) -> Option<String> {
    if row.coord.0 == "linux" || !dials_a_peer(&row.coord.2) {
        return None;
    }
    match nros_tests::fixtures::baked_locator::baked_locator_in(
        &nros_tests::project_root(),
        &row.id,
    ) {
        Ok(locator) => Some(locator),
        Err(why) => nros_tests::unmet!(
            "{}: a non-linux image dials its BAKED locator, and this test cannot read it: {why}",
            row.id
        ),
    }
}

/// Does this backend dial a peer (a router or an Agent) at a locator? DDS
/// does not: it discovers. The ONE answer [`peer_locator`] and
/// [`baked_row_locator`] both ask.
fn dials_a_peer(rmw: &str) -> bool {
    matches!(rmw, "zenoh" | "xrce")
}

/// Which peer a backend needs, or `None` for one that needs none (DDS).
fn peer_locator(peers: &RowPeers, rmw: &str) -> Option<String> {
    match rmw {
        "zenoh" => peers.zenoh.clone(),
        "xrce" => peers.xrce.clone(),
        _ => {
            debug_assert!(!dials_a_peer(rmw));
            None
        }
    }
}

/// The env that points `row`'s entry at the peers: `NROS_LOCATOR` for its own
/// backend, and `NROS_BRIDGE_<NODE>_LOCATOR` (the bridge's per-endpoint
/// override, `nros_rmw_bridge` config.rs) for each bridge endpoint.
fn row_peer_env(
    row: &nros_tests::fixtures::lane::Row,
    baked: Option<&str>,
    peers: &RowPeers,
) -> Vec<(String, String)> {
    let mut env = Vec::new();
    // A baked image ignores this; it is set so the run's command line still
    // says which peer the row was given (`baked_row_locator`).
    let own = match baked {
        Some(b) => Some(b.to_owned()),
        None => peer_locator(peers, &row.coord.2),
    };
    if let Some(loc) = own {
        env.push(("NROS_LOCATOR".to_string(), loc));
    }
    let dir = nros_tests::project_root().join(&row.dir);
    for (name, rmw) in bridge_nodes(&dir) {
        if let Some(loc) = peer_locator(peers, &rmw) {
            let key: String = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_uppercase()
                    } else {
                        '_'
                    }
                })
                .collect();
            env.push((format!("NROS_BRIDGE_{key}_LOCATOR"), loc));
        }
    }
    env
}

/// Whether `id`'s resolved manifest row is `build_only` (no test runs it).
fn row_is_build_only(id: &str) -> bool {
    nros_tests::fixtures::baked_locator::resolved_row(&nros_tests::project_root(), id)
        .unwrap_or_else(|e| panic!("read the manifest row `{id}`: {e}"))
        .and_then(|r| r.get("build_only").and_then(|v| v.as_bool()))
        .unwrap_or(false)
}

/// The session mode `id`'s row DECLARES this test must run its entry in
/// (`audit_session_mode = { mode, reason }`), as `$NROS_SESSION_MODE`.
///
/// For an image whose stated session mode this build refuses ON PURPOSE: the
/// connect-facts `<lang>_identity` images state `mode: "peer"` so that the
/// refusal shows, at boot, which mode was used (`tests/host_connect_facts.rs`).
/// Run as stated, such an entry never reaches node registration, which is what
/// this test asks about. The environment's mode is the documented override
/// (RFC-0140 D9), so with it the entry dials the router this test started and
/// is held to registering its nodes like every other row -- the row is still
/// checked, not exempted.
///
/// Declared on the row, never inferred from a refusal in the output: an
/// image that refuses its session by ACCIDENT must stay a red here. A
/// declaration without a `reason`, or with any other key, is refused.
fn row_audit_session_mode(id: &str) -> Option<String> {
    let row = nros_tests::fixtures::baked_locator::resolved_row(&nros_tests::project_root(), id)
        .unwrap_or_else(|e| panic!("read the manifest row `{id}`: {e}"))?;
    let decl = row.get("audit_session_mode")?;
    let table = decl.as_table().unwrap_or_else(|| {
        panic!("{id}: `audit_session_mode` must be a table `{{ mode, reason }}`, got {decl}")
    });
    if let Some(extra) = table
        .keys()
        .find(|k| !matches!(k.as_str(), "mode" | "reason"))
    {
        panic!("{id}: `audit_session_mode` has unknown key `{extra}` (only `mode`, `reason`)");
    }
    let field = |k: &str| {
        table
            .get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| panic!("{id}: `audit_session_mode` states no `{k}`"))
            .to_owned()
    };
    let _reason = field("reason");
    Some(field("mode"))
}

/// Issue 1310 — a row's entry must actually REGISTER ITS NODES, not merely
/// link the backend its coordinate names.
///
/// The assertion is deliberately narrow, and the narrowing is what makes it
/// runnable with no peer: an entry that reaches
/// [`ENTRY_NODE_REGISTER_ERROR`](nros_tests::output::ENTRY_NODE_REGISTER_ERROR)
/// FAILS, because that is a defect in the image regardless of what else is on
/// the bus. Since issue 1819 the test starts the router and XRCE Agent the rows
/// need and names them to each entry (`NROS_LOCATOR`, and per-endpoint
/// `NROS_BRIDGE_<NODE>_LOCATOR` for a bridge), so an entry that still does not
/// get that far FAILS too. A peer that cannot start is an unmet precondition.
#[test]
fn a_rows_entry_registers_its_nodes_at_runtime() {
    let mut ran = 0usize;
    let mut no_session: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    let mut promised = 0usize;
    let mut targets: Vec<(&nros_tests::fixtures::lane::Row, PathBuf)> = Vec::new();
    let mut cross = 0usize;
    for row in nros_tests::fixtures::lane::manifest_rows() {
        if row.kind != "workspace_fixture" {
            continue;
        }
        // The boot marker this test reads is the GENERATED entry's. An image
        // that names an OWNED entry (RFC-0071 D19) runs a hand-written `main`
        // whose behaviour its own e2e test owns -- a probe that spins until
        // killed, say -- so it is not a row this test can judge.
        if !row_entry_is_generated(&row.id) {
            continue;
        }
        // A `build_only` row (a board example, a copy-out template) states no
        // locator of its own, so nothing here could start the router it
        // dials; its cell is BuildOnly. Read from the RESOLVED row, since the
        // board examples' rows are derived (re-cut 6 nightly red).
        if row_is_build_only(&row.id) {
            continue;
        }
        if let Some(bin) = built_row_binary(row, &mut promised) {
            targets.push((row, bin));
        }
    }
    // Issue 1875 -- an image for another machine is not a host process.
    // A host that registers `qemu-arm` in binfmt_misc STARTS an ARM
    // firmware under user-mode QEMU, where it dies before its session,
    // so every cross row read as "did not reach node registration".
    // Its own QEMU cell boots it; this test asks the host-runnable ones.
    //
    // GitHub #7668 -- filtered BEFORE the freshness check: a stale stamp on
    // an image this test never runs is that image's QEMU cell's concern, and
    // failing here on one made a reused fixture tree red for rows the run
    // could not have judged anyway.
    targets.retain(|(_, bin)| {
        let host = runs_on_this_host(bin);
        if !host {
            cross += 1;
        }
        host
    });
    let targets: Vec<_> = current_builds(targets);
    let located = targets.len();
    // Issue 1933 — every row's baked locator, read once, here, on the test
    // thread: an `unmet!` names its row instead of failing a pool worker.
    let baked_locs: Vec<Option<String>> = targets
        .iter()
        .map(|(row, _)| baked_row_locator(row))
        .collect();

    // Issue 1819 — start the peers the located rows need, here, rather than
    // relying on whatever this host happens to run. Measured before: on a host
    // with no router or Agent 23 of 24 rows were a stderr note and the test
    // passed. A peer that cannot start is an unmet precondition (issue 1758),
    // never a reason to under-test.
    let needs = |want: &str| {
        targets.iter().zip(&baked_locs).any(|((row, _), baked)| {
            (row.coord.2 == want && baked.is_none())
                || bridge_nodes(&nros_tests::project_root().join(&row.dir))
                    .iter()
                    .any(|(_, rmw)| rmw == want)
        })
    };
    // One peer per port a row BAKES, held until the test ends (keyed by
    // backend and port, so two rows baking one port share it). These ports are
    // the allocator's (`alloc::port_of`), shared with the cell that owns the
    // image, which is why this test sits in nextest's `matrix-consumers-serial`
    // group.
    let mut baked_routers = std::collections::BTreeMap::new();
    let mut baked_agents = std::collections::BTreeMap::new();
    for ((row, _), locator) in targets.iter().zip(&baked_locs) {
        let Some(locator) = locator else {
            continue;
        };
        let Some(port) = nros_tests::fixtures::baked_locator::locator_port(locator) else {
            nros_tests::unmet!("{}: baked locator `{locator}` names no port", row.id)
        };
        match row.coord.2.as_str() {
            "zenoh" => {
                baked_routers.entry(port).or_insert_with(|| {
                    nros_tests::fixtures::ZenohRouter::start(port).unwrap_or_else(|e| {
                        nros_tests::unmet!(
                            "{}: no zenoh router could start on its baked port {port}: {e}",
                            row.id
                        )
                    })
                });
            }
            "xrce" => {
                baked_agents.entry(port).or_insert_with(|| {
                    nros_tests::fixtures::XrceAgent::start(port).unwrap_or_else(|e| {
                        nros_tests::unmet!(
                            "{}: no XRCE Agent could start on its baked port {port}: {e}",
                            row.id
                        )
                    })
                });
            }
            other => unreachable!("baked_row_locator answered for `{other}`, which dials no peer"),
        }
    }
    let router = needs("zenoh").then(|| {
        nros_tests::fixtures::ZenohRouter::start_unique().unwrap_or_else(|e| {
            nros_tests::unmet!("a row needs a zenoh router and none could start: {e}")
        })
    });
    // Issue 3074 — an Agent per row that dials one at run time (its own
    // backend, or a bridge endpoint), never one Agent for the pool: see
    // `RowPeers`. A baked-port Agent above stays shared, because the image
    // names that port. `start_unique` returns once the Agent's own socket holds
    // the port (`wait_until_listening`), which is the readiness this test
    // needs, so the fixed 1 s settle that stood here is gone.
    let mut row_agents: Vec<Option<nros_tests::fixtures::XrceAgent>> = targets
        .iter()
        .zip(&baked_locs)
        .map(|((row, _), baked)| {
            let dials = (row.coord.2 == "xrce" && baked.is_none())
                || bridge_nodes(&nros_tests::project_root().join(&row.dir))
                    .iter()
                    .any(|(_, rmw)| rmw == "xrce");
            dials.then(|| {
                nros_tests::fixtures::XrceAgent::start_unique().unwrap_or_else(|e| {
                    nros_tests::unmet!("{}: no XRCE Agent could start for it: {e}", row.id)
                })
            })
        })
        .collect();
    let envs: Vec<Vec<(String, String)>> = targets
        .iter()
        .zip(&baked_locs)
        .zip(&row_agents)
        .map(|(((row, _), baked), agent)| {
            let peers = RowPeers {
                zenoh: router.as_ref().map(|r| r.locator()),
                xrce: agent.as_ref().map(|a| format!("udp/{}", a.addr())),
            };
            let mut env = row_peer_env(row, baked.as_deref(), &peers);
            if let Some(mode) = row_audit_session_mode(&row.id) {
                env.push(("NROS_SESSION_MODE".to_string(), mode));
            }
            env
        })
        .collect();

    // Issue 1690 — each row on the pool, each bounded by RUN_BUDGET, each
    // timed. Run one after another, the rows' SUM outlived nextest's 60 s
    // terminate, so a slow or hung row killed the whole test with no message
    // naming it. Now the slowest row bounds the wall time and a hang is a
    // per-row verdict below.
    let started = std::time::Instant::now();
    let indexed: Vec<usize> = (0..targets.len()).collect();
    let runs = par_map(&indexed, |&i| {
        let bin = &targets[i].1;
        let t0 = std::time::Instant::now();
        let budget = if baked_locs[i].is_some() {
            BAKED_RUN_BUDGET
        } else {
            RUN_BUDGET
        };
        let (status, text) = run_entry(bin, &envs[i], budget);
        (status, text, t0.elapsed())
    });
    let wall = started.elapsed();
    let mut slowest: Vec<(std::time::Duration, &str)> = targets
        .iter()
        .zip(&runs)
        .map(|((row, _), (_, _, took))| (*took, row.id.as_str()))
        .collect();
    slowest.sort_by_key(|a| std::cmp::Reverse(a.0));
    eprintln!(
        "rmw-coordinate-truth: ran {located} entr{} in {wall:.1?} on a pool of {} \
         ({cross} cross-target row(s) left to their QEMU cells); slowest: {}",
        if located == 1 { "y" } else { "ies" },
        POOL_CAP.min(
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
        ),
        slowest
            .iter()
            .take(5)
            .map(|(d, id)| format!("{id} {d:.1?}"))
            .collect::<Vec<_>>()
            .join(", ")
    );

    for ((((row, bin), (status, text, took)), baked), agent) in targets
        .iter()
        .zip(runs)
        .zip(&baked_locs)
        .zip(row_agents.iter_mut())
    {
        // Issue 1875 -- what "completed" looks like is per LANGUAGE. A Rust
        // board prints `ENTRY_COMPLETE_MARKER` before it exits 0, always. A C or
        // C++ entry returns its funnel's code from `main`, and every funnel
        // (`nros_board_{native,rtos}_run_*`) returns non-zero when the session
        // fails to open or `setup` -- where the nodes register -- fails; none
        // prints the Rust board's line. So for C/C++ the exit status IS the
        // signal, and asking for the line failed every C/C++ row that worked.
        // A `mixed` row is the same: every one is a cmake-driven image whose
        // `main` is the C/C++ funnel, with the Rust nodes linked in as a
        // staticlib, so it never prints the Rust board's line either.
        let completed = text.contains(nros_tests::output::ENTRY_COMPLETE_MARKER)
            || matches!(row.coord.1.as_str(), "c" | "cpp" | "mixed");
        // An image with a BAKED locator reads no runtime env either, so
        // `NROS_ENTRY_SPIN_MS` cannot end it: its board spins forever after
        // setup. Its verdict is the setup line, which a board prints only once
        // `setup` -- where the nodes register -- returned Ok, and the kill at
        // its budget is expected. GitHub #7236: the FreeRTOS C/C++ funnels
        // print the Rust board's line too, at the end of their level chain, so
        // a C/C++ baked image is judged on the same line, not read as HUNG.
        let baked_setup_ok = baked.is_some()
            && text.contains(nros_tests::output::ENTRY_SETUP_COMPLETE_MARKER)
            && !text.contains(nros_tests::output::ENTRY_NODE_REGISTER_ERROR);
        let registered_ok =
            baked_setup_ok || (status.map(|s| s.success()).unwrap_or(false) && completed);
        if registered_ok {
            ran += 1;
            continue;
        }
        // The SESSION is what separates a defect from an absent peer, and
        // `NodeRegister` alone cannot: an xrce entry with no Agent fails
        // session open and then reports the SAME `NodeRegister` line the real
        // defect ends with (it proceeds on a NullNodeRuntime). Keying on the
        // consequence would have accused xrce of issue 1295's bug on every host
        // without an Agent — measured while writing this test.
        let session_up = text.contains(nros_tests::output::SESSION_OPEN_MARKER)
            && !text.contains(nros_tests::output::SESSION_OPEN_FAILED_MARKER);
        if session_up && text.contains(nros_tests::output::ENTRY_NODE_REGISTER_ERROR) {
            // Issue 3074 — the entry's own last lines travel with this
            // verdict too, as issue 2420 made them for a no-session one:
            // `NodeRegister` is four collapses away from its cause, and the
            // lines above it are the only place a CI failure says which create
            // failed.
            failed.push(format!(
                "  {} ({}) — {}\n      {}\n{}{}",
                row.id,
                row.coord.2,
                bin.display(),
                text.lines()
                    .filter(|l| l.contains(nros_tests::output::ENTRY_ERROR_MARKER)
                        || l.contains(nros_tests::output::ENTRY_NODE_REGISTER_ERROR))
                    .collect::<Vec<_>>()
                    .join("\n      "),
                output_tail(&text, NO_SESSION_TAIL_LINES),
                agent_report(agent.as_mut()),
            ));
            continue;
        }
        // Issue 1819 — this test started the peer the row needs, so a session
        // that never came up is the ENTRY's fault (wrong locator, wrong
        // backend, a hang), not the host's. It fails below with the reason.
        let why = if status.is_none() {
            // Issue 1690 — a hang names itself: the row, the binary and the
            // budget it outlived, instead of a suite-level TIMEOUT.
            format!(
                "HUNG: no verdict within its budget (killed after {took:.1?}): {}",
                bin.display()
            )
        } else if text.contains(nros_tests::output::SESSION_OPEN_FAILED_MARKER) {
            "the backend refused the session although its peer was started for it".to_string()
        } else {
            "did not reach node registration".to_string()
        };
        // Issue 2420 — the entry's own words travel with the verdict. "Refused"
        // is read off one marker; WHY (a locator that did not answer yet, a
        // budget that ran out, a protocol error) is only in the entry's
        // output, and a verdict without it cannot be diagnosed from CI.
        no_session.push(format!(
            "  {} ({}) — {why}\n{}{}",
            row.id,
            row.coord.2,
            output_tail(&text, NO_SESSION_TAIL_LINES),
            agent_report(agent.as_mut()),
        ));
    }
    // Issue 3074 — each failing row's verdict already names its own
    // Agent, so the Agents go before the asserts: a drop while panicking prints
    // every Agent's log, and with one per row that would bury the one that
    // matters.
    drop(row_agents);

    if located == 0 {
        none_located(promised, "no workspace_fixture row's artifact was located");
    }
    assert!(
        failed.is_empty(),
        "{} generated entr{} opened a session and could NOT register {} nodes \
         (issue 1295's shape — the coordinate and the symbols are both green here):\n{}",
        failed.len(),
        if failed.len() == 1 { "y" } else { "ies" },
        if failed.len() == 1 { "its" } else { "their" },
        failed.join("\n"),
    );

    assert!(
        no_session.is_empty(),
        "{} generated entr{} did not register with the peer this test started for {} \
         (issue 1819 — a missing peer is no longer an excuse):\n{}",
        no_session.len(),
        if no_session.len() == 1 { "y" } else { "ies" },
        if no_session.len() == 1 { "it" } else { "them" },
        no_session.join("\n"),
    );
    eprintln!("rmw-coordinate-truth: {ran} of {located} entries registered");
}

/// Issue 3074 — what a failing row's own XRCE Agent was doing, as one
/// more verdict line: whether it was still running and its last output. Empty
/// for a row with no Agent of its own.
fn agent_report(agent: Option<&mut nros_tests::fixtures::XrceAgent>) -> String {
    let Some(agent) = agent else {
        return String::new();
    };
    let state = agent
        .exit_state()
        .unwrap_or_else(|| "still running".to_string());
    format!(
        "\n      its XRCE Agent (udp {}): {state}\n{}",
        agent.port(),
        output_tail(&agent.output(), NO_SESSION_TAIL_LINES)
    )
}

/// Issue 2420 — a no-session verdict carries the entry's last lines, and says
/// so when there are none, so a CI refusal can be read from the panic alone.
#[test]
fn a_no_session_verdict_carries_the_entrys_last_lines() {
    let text = (1..=20).map(|i| format!("line {i}\n")).collect::<String>() + "\n\n";
    let tail = output_tail(&text, 3);
    assert_eq!(tail, "      | line 18\n      | line 19\n      | line 20");
    assert_eq!(output_tail("", 3), "      (the entry printed nothing)");
    assert_eq!(output_tail("only\n", 12), "      | only");
}
