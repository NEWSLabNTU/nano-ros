#!/usr/bin/env python3
"""Read examples/fixtures.toml — the SSOT for fixture build options (Phase 177.9).

Consumed by both the fixture build recipes and the test-all staleness probe so
they build each fixture with identical features/target-dir/env.

  fixtures-manifest.py list --platform linux --lang rust [--rmw zenoh] [--id ID]
  fixtures-manifest.py list-workspaces --platform linux [--lang rust] [--id ID]
  fixtures-manifest.py validate-workspaces --platform linux

emits one record per matching entry, fields separated by the unit-separator
byte 0x1F (NOT tab — tab is IFS-whitespace, so bash `read` would collapse the
empty <env> field and shift the columns):

  <dir>\x1f<env>\x1f<cargo-args>

Read it in bash with `IFS=$'\x1f' read -r dir env args`. <env> is space-joined
`KEY=VAL` (or empty), <cargo-args> is the cargo build flags
(--no-default-features / --features a,b / --target-dir D / --target TRIPLE) —
the profile is added by the caller; word-split <cargo-args> into an argv array.
"""

import argparse
import os
import copy
import functools
import re
import subprocess
import json
import sys
from pathlib import Path
import sys as _w3_sys  # noqa: E402
from pathlib import Path as _W3Path  # noqa: E402
_w3_sys.path.insert(0, str(_W3Path(__file__).resolve().parent.parent / "lib"))
import system_toml as _system_toml  # noqa: E402  issue 2587, the one system.toml reader
import comments  # noqa: E402  phase-472 W3 — the one comment stripper

SEP = "\x1f"

try:
    import tomllib  # Python 3.11+
except ModuleNotFoundError:  # 3.10 and earlier
    import tomli as tomllib

DEFAULT_MANIFEST = "examples/fixtures.toml"

# This script's own repo root — `scripts/build/fixtures-manifest.py`. Used to
# locate the shell group resolver, which every other consumer reaches by a
# repo-relative path from a cwd it controls. Deriving it from `__file__` rather
# than from `--manifest` keeps `fixture-groups` correct when the manifest is
# passed from elsewhere.
SCRIPT_ROOT = Path(__file__).resolve().parents[2]

# The launch file a bringup resolves to when it declares no
# `[system].default_launch`. Mirrors the fallback in
# `nros_orchestration_ir::model_location::launch_to_model_rel`, which is the
# SSoT for the rule — see the note in `validate_workspace_fixture`.
DEFAULT_LAUNCH_FILE = "system.launch.xml"

# The RMW a `[[fixture]]` row that names none is built with — issue 0482.
#
# `rmw` is optional on `[[fixture]]` (67 of 240 buildable rows omit it: a rust
# leaf with default features gets the default backend, and for C/C++ rows the
# key doubles as `-DNROS_RMW=` so it is always written out). But a row's
# COORDINATE is `(platform, lang, rmw)`, and that is what every lane-scoped
# consumer filters on — the fixture BUILD (`--coords-from`) and the staleness
# GATE (`check-fixtures-stale.sh`, same filter).
#
# The default therefore has to be applied HERE, where rows are read, or a lane
# and a coverage check end up with two different answers for the same row. That
# is exactly what happened: `matrix_fixture_coverage.rs` applied
# `unwrap_or("zenoh")` and reported the rows modeled, while `matches_filters`
# compared a bare `None` against the lane's triples and matched nothing — so 67
# rows sat in NO coordinate-scoped lane, invisible to both the build and the
# gate that would have reported the build's omission. `just build-test-fixtures
# lane=tier2` then produced a stamp the preflight accepted and a run that
# mass-failed STALE.
#
# One spelling, in the reader every consumer goes through. `row_coord()` is the
# only place a row's coordinate is computed; `matrix_fixture_coverage.rs`
# consumes the `coords` subcommand rather than re-deriving it.
DEFAULT_RMW = "zenoh"

# The RMW vocabulary a coordinate may name. Mirrors `nros_tests::matrix::Rmw`;
# `matrix_fixture_coverage.rs::fixture_rows_all_modeled_by_matrix` is the gate
# that keeps the two in step (a row naming an RMW the matrix has no cell for
# fails there). Listed here so a TYPO fails as a typo, at validation, instead of
# silently landing the row on a coordinate no lane will ever select.
KNOWN_RMWS = ("zenoh", "cyclonedds", "xrce")


def load(path):
    with open(path, "rb") as f:
        return tomllib.load(f).get("fixture", [])


_WORKSPACE_ROWS_CACHE = {}


def load_workspace_fixtures(path):
    key = str(Path(path).resolve())
    if key not in _WORKSPACE_ROWS_CACHE:
        with open(path, "rb") as f:
            doc = tomllib.load(f)
        rows = (
            doc.get("workspace_fixture", [])
            + board_example_rows(path, doc)
            + scaffold_rows(path, doc)
        )
        derive_cmake_build_dirs(rows)
        _WORKSPACE_ROWS_CACHE[key] = rows
    return list(_WORKSPACE_ROWS_CACHE[key])


# A generated cmake image's build dir is the CLI's answer, never a literal:
# `build/<coordinate>/cmake`, where the coordinate carries a hash of the
# image's configuration, so a hand-copied path goes stale whenever that moves.
# `scripts/lib/cmake_build_dirs.py` asks `nros dev image facts --all --json` (the
# planner's own `cmake_build_dir_for`) and caches the answer under `build/`.
# The fixture build and the test resolver both read the value set here, so
# they read one fact. Zephyr images build on the west road, not here.
def wants_derived_build_dir(entry):
    return (
        bool(entry.get("image"))
        and row_builder(entry) == "cmake"
        and entry.get("platform") not in ZEPHYR_WEST_PLATFORMS
    )


# When the CLI cannot be asked, a row's build dir is UNKNOWN. It is never
# guessed: `row_artifact_root` returns "" (unattributable), the lane filter
# never omits the row, and the run never skips it.
BUILD_DIR_UNKNOWN = "build_dir_unknown"
# Issue 2837 -- set beside BUILD_DIR_UNKNOWN on a scaffold row whose project
# the build step has not written yet: unknown BY DESIGN, not for want of a CLI.
SCAFFOLD_PENDING = "scaffold_pending"
_UNKNOWN_WARNED = []


def derive_cmake_build_dirs(rows):
    wanted = [e for e in rows if wants_derived_build_dir(e)]
    for e in wanted:
        if "build_subdir" in e:
            sys.exit(
                f"fixtures-manifest: [[workspace_fixture]] {e.get('id')}: `build_subdir` is "
                f"derived for a generated cmake image (the CLI's `cmake_build_dir`); "
                f"delete the hand-written {e['build_subdir']!r}"
            )
    # Issue 2837 -- a scaffold row's project does not exist until
    # `scaffold-fixtures.py` writes it, so the CLI cannot be asked yet. Its
    # build dir is then a NAMED unknown, never a default: the row stays
    # unattributable (built and run by every lane that holds it) until the
    # scaffold step has run, after which the builder's own listing asks again.
    repo = Path(__file__).resolve().parents[2]
    unscaffolded = [e for e in wanted if e.get("scaffold") and not (repo / e["dir"]).is_dir()]
    for e in unscaffolded:
        e[SCAFFOLD_PENDING] = True
        e[BUILD_DIR_UNKNOWN] = (
            f"{e['dir']} is not scaffolded yet (scripts/build/scaffold-fixtures.py writes it "
            f"before a lane builds the row)"
        )
    wanted = [e for e in wanted if e not in unscaffolded]
    if not wanted:
        return
    import cmake_build_dirs as _bd

    facts, why = _bd.dirs([e["dir"] for e in wanted])
    for e in wanted:
        if facts is None:
            e[BUILD_DIR_UNKNOWN] = why
            continue
        qualified = f"{Path(e['bringup']).name}:{e['image']}"
        f = facts.get(e["dir"], {}).get(qualified)
        if f is None or f.get("driver") != "cmake" or not f.get("cmake_build_dir"):
            sys.exit(
                f"fixtures-manifest: [[workspace_fixture]] {e.get('id')}: the CLI plans "
                f"{e['dir']} {qualified} as {f!r}, not as a cmake image with a build dir"
            )
        e["build_subdir"] = f["cmake_build_dir"]


def warn_unknown_build_dirs(rows):
    """Say, once and loudly, that some rows' build dirs are unknown."""
    unknown = [e for e in rows if e.get(BUILD_DIR_UNKNOWN)]
    if unknown and not _UNKNOWN_WARNED:
        _UNKNOWN_WARNED.append(True)
        sys.stderr.write(
            f"fixtures-manifest: the build dir of {len(unknown)} cmake image row(s) is "
            f"UNKNOWN ({unknown[0][BUILD_DIR_UNKNOWN]}); they are unattributable, so "
            f"every lane builds and runs them\n"
        )


# phase-577 W7 — the rows NOT written here: one build row per in-tree board
# example, derived from the board packages by the rule in
# scripts/lib/board_examples.py (the one `check-board-examples` and `nros board
# show` read). Every consumer of workspace rows comes through
# `load_workspace_fixtures`, so they see these with no second spelling. The
# manifest states only the lane (`[board_example_lanes]`): a board whose
# examples no lane builds gets no row, and `[board_example_no_lane]` says why.
def board_example_rows(path, doc):
    lanes = doc.get("board_example_lanes")
    if not lanes:
        return []
    import board_examples as _bx

    # A lane must be one an authored row already occupies: a typo would land
    # the rows on a coordinate no lane selects, which is a row that never runs.
    known = {e.get("platform") for e in doc.get("fixture", []) + doc.get("workspace_fixture", [])}
    for key, platform in sorted(lanes.items()):
        if platform not in known:
            sys.exit(
                f"fixtures-manifest: [board_example_lanes] {key} = {platform!r} is no lane's "
                f"platform (authored rows use: {', '.join(sorted(p for p in known if p))})"
            )
    root = Path(path).resolve().parents[1]
    rows = []
    for ex in _bx.examples(root):
        platform = lanes.get(ex.board.key)
        if not platform:
            continue
        row = {
            "id": f"board-example-{ex.board.key}-{ex.role}",
            # The nano-ros board key the example is for, so `lane-boards` can
            # name what a lane's build reaches from the rows it selects. Not
            # `board`: on a workspace row that is the Zephyr west board, and it
            # is a record field (so a signature input).
            "board_key": ex.board.key,
            "platform": platform,
            "lang": ex.lang,
            "rmw": "zenoh",
            "dir": ex.dir.relative_to(root).as_posix(),
            "bringup": ex.bringup,
            "image": ex.image,
            "derived": True,
            # A board example is a copy-out template: it states no locator of
            # its own (the user picks the network), so no test can run it
            # against the router it starts. Its cell is BuildOnly
            # (BOARD_EXAMPLE_BUILD), and a reader that boots or probes rows
            # skips a `build_only` one (rmw_coordinate_truth,
            # check-image-locator-bake). Hardware runs are `nros test --board`.
            "build_only": True,
        }
        if platform in ZEPHYR_WEST_PLATFORMS:
            # A west leaf: `board` is the `-b` a west build takes (the board
            # descriptor's `west_board`), and the build-dir NAME and leaf id are
            # the example's own, so they collide with no authored leaf. The west
            # lane builds the row and tracks its staleness itself, as for every
            # zephyr workspace row (`skip_probe`, issue 0030).
            west_board = _bx.zephyr_west_board(ex.board)
            if not west_board:
                sys.exit(
                    f"fixtures-manifest: [board_example_lanes] {ex.board.key} = {platform!r} "
                    f"is a west lane, but the board states no `[board.zephyr] west_board`"
                )
            row.update({
                "board": west_board,
                "west_build_name": f"build-board-example-{ex.board.key}-{ex.role}",
                "west_id": f"zephyr/{west_board}/board-example/{ex.role}",
                "skip_probe": True,
                # Build-only: no isolation values, the image's own default
                # baked, and no test may run it (see `west-leaves`).
                "west_build_only": True,
            })
        elif ex.lang == "rust":
            # Under the example's own ignored `build/`, so a fixture build
            # leaves nothing untracked in the board package. A C/C++ image
            # builds where `nros build` puts it, which `derive_cmake_build_dirs`
            # asks the CLI for (under the same ignored `build/`).
            row["target_dir"] = "build/fixture-target"
        rows.append(row)
    return rows


# Issue 2837 -- one build row per stock-template scaffold: `nros new
# --template <role> --lang <lang> --rmw <rmw> --board <board>`, then `nros
# build`. The set has ONE reader, scripts/lib/template_scaffolds.py (the
# stack-floor table's template images, every board scaffold a book chapter
# shows, every role x language on the host); a scaffold that cannot build is
# refused there with its reason. The lane is the board's
# `[board_example_lanes]` entry, the same fact the board examples use. The
# project is generated by `scripts/build/scaffold-fixtures.py` into the row's
# ignored `dir` before a builder lists the rows; nothing generated is
# committed. A board on a Zephyr west lane gets a build-only west row, shaped as
# the board examples' (`board_example_rows`): the west lane builds it with `nros
# build <bringup>:<image>` from the row's workspace, and no test may run it.
SCAFFOLD_ROOT = "build/scaffolds"


def scaffold_rows(path, doc):
    lanes = doc.get("board_example_lanes")
    if not lanes:
        return []
    import template_scaffolds as _ts

    root = Path(path).resolve().parents[1]
    refused = _ts.refusals(root)
    cat = _ts.catalog(root)
    rows = []
    for s in _ts.scaffolds(root):
        if s.key in refused:
            continue
        board = cat.get(s.board)
        lane = lanes.get(board.key) if board else None
        if not board or not lane or not board.image:
            sys.exit(
                f"fixtures-manifest: scaffold {s.key} is neither built nor refused: "
                + ("its board is not in the catalog" if not board
                   else f"no lane builds board `{board.key}`" if not lane
                   else f"no image id for platform `{board.platform}`")
                + f"; add it to {_ts.REFUSALS_REL} with the reason"
            )
        name = _ts.row_name(s)
        row = {
            "id": f"scaffold-{name[2:].replace('_', '-')}",
            "board_key": board.key,
            "platform": lane,
            "lang": s.lang,
            "rmw": s.rmw,
            "dir": f"{SCAFFOLD_ROOT}/{name}",
            "bringup": f"src/{name}_node_bringup",
            "image": board.image,
            "derived": True,
            # What `scaffold-fixtures.py` runs to write the project.
            "scaffold": {
                "name": name,
                "template": s.role,
                "lang": s.lang,
                "rmw": s.rmw,
                "board": s.board,
            },
        }
        if lane in ZEPHYR_WEST_PLATFORMS:
            import board_examples as _bx

            west_board = next(
                (_bx.zephyr_west_board(b) for b in _bx.boards(root) if b.key == board.key), None
            )
            if not west_board:
                sys.exit(
                    f"fixtures-manifest: scaffold {s.key}: board `{board.key}` is on west lane "
                    f"{lane!r} but states no `[board.zephyr] west_board`"
                )
            row.update({
                "board": west_board,
                "west_build_name": f"build-{row['id']}",
                "west_id": f"zephyr/{west_board}/scaffold/{name[2:]}",
                "skip_probe": True,
                "west_build_only": True,
            })
        elif s.lang == "rust":
            row["target_dir"] = "build/fixture-target"
        rows.append(row)
    return rows


# phase-319 W2 (issue 0351) — the compile-check lane's inventory.
#
# These are the fixtures `scripts/build/compile-check-fixtures.sh` builds. They
# used to live in six hardcoded arrays inside that script, each with its own
# colon-delimited positional format — which is why `check-fixtures-stale.sh`,
# which enumerates THIS manifest, could not see them (issue 0350 hid there for
# three days). AGENTS.md:79 already said they belong here.
#
# They are their own table rather than `[[fixture]]` rows because `list`'s record
# format is per-language and consumed positionally by `fixtures-build.sh`;
# overloading it would change that contract for 251 existing rows. The table is
# named for the LANE, not for a claim about the rows: ten are compile-intent
# checks with no runtime artifact, the other sixteen produce binaries and JSON
# that tests read or execute.
COMPILE_CHECK_BUILDERS = (
    "cargo-check",  # stage the tree, `cargo check`, stamp `.compile-ok`
    # issue 1230 — same staging, `cargo clippy`. For a row whose point is the
    # LINT verdict on the staged tree (generated code under `#![deny(warnings)]`
    # + `#![deny(clippy::all)]`), which `cargo check` cannot answer.
    "cargo-clippy",
    # issue 1620 — the VERDICT builders. Same staging, but the compile's exit
    # status and diagnostics are the artifact (`.verdict` + `verdict.stderr`),
    # and the build stage never fails on them. This is how a compile that MUST
    # FAIL moves out of the test: the test asserts the recorded diagnostic.
    "cargo-check-verdict",
    "cmake-configure-verdict",
    "cargo-build",  # stage the tree, `cargo build`, keep the binary
    "cmake-configure",  # cmake configure (+ build) into build/cmake-fixtures/<id>
    "cross-build",  # `cargo build --target <target>` for one or more profiles
    "cxx-syntax",  # `c++ -fsyntax-only` over a snippet; no artifact
    # issue 1656 — the C++ VERDICT builders. `cxx-syntax-verdict` is
    # `cxx-syntax`'s compile with the verdict recorded (a snippet that MUST
    # fail); `cxx-compile-verdict` compiles a fixture dir's source with an
    # argument list kept as a FILE (`<dir>/cases/<id>.args`) by the compiler
    # for `target` (`<target>-g++`), recording `verdict.tool` beside it.
    "cxx-syntax-verdict",
    "cxx-compile-verdict",
    # issue 1656 — a build-stage proof whose recipe is a SCRIPT, kept as
    # `<dir>/build.sh` so the signature (which hashes `dir`) covers it.
    "fixture-script",
    # phase-350 W2 (issue 0536) — the west lane's two shapes. Both build into
    # `build/west-fixtures/<id>` via `scripts/build/west-fixtures.sh`, NOT via
    # `compile-check-fixtures.sh`: west needs a provisioned Zephyr workspace, so
    # the lane that owns it runs them. They live in this table because that is
    # what they ARE — "configure (or build) succeeded and artifact X exists" —
    # and because a row here is what `output` was invented for.
    "west-build",  # full `west build`; `output` is the image
    # `west build --cmake-only`; `output` is `build.ninja`, which only a
    # successful GENERATE writes (issue 1627)
    "west-configure",
)

# The builders whose build stage never fails on the compile's own status, so a
# row of theirs that no test reads reports NOTHING (issue 1032's shape).
VERDICT_COMPILE_CHECK_BUILDERS = (
    "cargo-check-verdict",
    "cmake-configure-verdict",
    "cxx-syntax-verdict",
    "cxx-compile-verdict",
)

# issue 1656 — builders whose row's WHOLE artifact is the compile's stamp or
# verdict: they check, lint, configure-and-record or syntax-check, and link
# nothing. These are the rows a compile tier (`ci gate`, "compile + unit, no
# fixtures") may build for the tests it admits; `cargo-build`, `cross-build` and
# `cmake-configure` produce binaries and JSON a test RUNS or inspects, which is a
# fixture build however it is reached. Read by `scripts/test/lane-compile-stamps.py`
# (through `check-lane-contracts.py`), so the gate lane and the lane census stage
# the same rows.
STAMP_COMPILE_CHECK_BUILDERS = (
    "cargo-check",
    "cargo-clippy",
    "cargo-check-verdict",
    "cmake-configure-verdict",
    "cxx-syntax",
    "cxx-syntax-verdict",
    "cxx-compile-verdict",
)

# Builders that probe a snippet resolved BY ID (`fixtures/cpp_compat_snippets/
# <id>.cpp`), so a row of theirs carries no `dir`.
SNIPPET_COMPILE_CHECK_BUILDERS = ("cxx-syntax", "cxx-syntax-verdict")

# The two builders above, so the west lane and the compile-check lane can each
# ask "is this one of mine?" without restating the pair.
WEST_COMPILE_CHECK_BUILDERS = ("west-build", "west-configure")

# Issue 1627 — what a `west-configure` row may declare as its `output`: files
# CMake's GENERATE step writes, and only those. Zephyr always generates Ninja,
# and CMake's Ninja generator discards `build.ninja` when generate reports an
# error, so its presence means configure AND generate succeeded.
WEST_CONFIGURE_GENERATE_OUTPUTS = ("build.ninja",)


def load_compile_check_fixtures(path):
    with open(path, "rb") as f:
        return tomllib.load(f).get("compile_check_fixture", [])


# Issue 2811 -- a `west-*` row may need a Zephyr module that the west
# allowlist deliberately leaves out (`[zephyr_module.<name>] lines = []` in
# nros-sdk-index.toml: `hal_nxp` is 1.3 GB, and no fresh workspace pays for
# it). The row says so with `zephyr_modules = ["<name>", ...]`, and a run
# SUPPLIES each one as `<name>=<dir>` in NROS_ZEPHYR_JOB_MODULES: the job that
# fetches it (`just zephyr build-module-fixtures`). Until a run supplies all of
# them the row is in no lane, the build's or the staleness probe's, the way a
# row is in no lane whose platform the lane does not hold: one rule, read by
# every listing, so build and probe cannot disagree.
JOB_MODULES_ENV = "NROS_ZEPHYR_JOB_MODULES"


def job_modules():
    """`{name: dir}` from NROS_ZEPHYR_JOB_MODULES (`name=dir` words)."""
    out = {}
    for word in os.environ.get(JOB_MODULES_ENV, "").split():
        name, sep, d = word.partition("=")
        if sep and name and d:
            out[name] = d
    return out


def compile_check_modules_supplied(entry):
    """Does this run supply every module the row's `zephyr_modules` names?"""
    have = job_modules()
    return all(m in have for m in entry.get("zephyr_modules", []))


@functools.lru_cache(maxsize=None)
def _index_zephyr_modules():
    """`{name: lines}` of `[zephyr_module.*]` in nros-sdk-index.toml."""
    with open(SCRIPT_ROOT / "nros-sdk-index.toml", "rb") as f:
        mods = tomllib.load(f).get("zephyr_module", {})
    return {n: list(m.get("lines", [])) for n, m in mods.items()}


# phase-350 W5 (issue 0539) — a fixture id names BEHAVIOUR, not the work item
# that introduced it.
#
# CLAUDE.md already bans this for test names ("Test names describe behavior, not
# phase numbers [...] Phases go stale"), and the argument is stronger for a
# fixture id: it outlives the phase by longer and is typed by hand into
# `fixtures-build.sh --id`. Nine ids carried a work-item letter from a phase
# nobody has open (`n9_form1`, `o4_pkg_index`, `l9_register_c`, ...); they were
# renamed, and this stops the next one.
#
# The pattern is a LEADING letter+digits+underscore, which is what the
# work-item spellings share and what ordinary names do not — `mps2` and
# `baremetal` contain digits without matching, because the digits are
# part of a real name rather than an index into a plan.
_WORK_ITEM_ID = re.compile(r"^[a-z]\d+_")
_PHASE_ISSUE_ID = re.compile(r"\b(phase|issue)[-_]?\d+", re.IGNORECASE)


def _reject_work_item_id(entry, fixture_id):
    if _WORK_ITEM_ID.match(fixture_id) or _PHASE_ISSUE_ID.search(fixture_id):
        _fail(
            entry,
            f"fixture id {fixture_id!r} names a work item, not a behaviour. "
            "Phases and issues go stale and the id outlives them (issue 0539); "
            "CLAUDE.md already forbids this for test names. Rename it after "
            "what the fixture DOES.",
        )


@functools.lru_cache(maxsize=None)
def _fixture_platforms():
    """Every platform a `[[fixture]]` or `[[workspace_fixture]]` row names."""
    manifest = SCRIPT_ROOT / "examples/fixtures.toml"
    return {
        e["platform"]
        for rows in (load(manifest), load_workspace_fixtures(manifest))
        for e in rows
        if e.get("platform")
    }


def validate_compile_check_fixture(entry):
    """Shape-check one compile-check row. Raises ValueError via `_fail`."""
    for key in ("id", "builder"):
        if not entry.get(key):
            _fail(entry, f"missing required key {key!r}")
    _reject_work_item_id(entry, entry["id"])

    builder = entry["builder"]
    if builder not in COMPILE_CHECK_BUILDERS:
        _fail(
            entry,
            f"unsupported builder {builder!r} "
            f"(expected one of: {', '.join(COMPILE_CHECK_BUILDERS)})",
        )

    # `cxx-syntax` probes a snippet resolved by id, so it carries no dir; every
    # other builder needs a source tree that exists.
    if builder in SNIPPET_COMPILE_CHECK_BUILDERS:
        if entry.get("dir"):
            _fail(
                entry, f"{builder} rows take no 'dir' (the snippet is resolved by id)"
            )
        # phase-492 W7/W8 — a `.c` snippet is the C11 form of the same row.
        snippets = [CXX_SNIPPET_DIR / f"{entry['id']}.{ext}" for ext in ("cpp", "c")]
        present = [p for p in snippets if p.is_file()]
        if not present:
            _fail(entry, f"{builder} row has no snippet at {snippets[0].relative_to(SCRIPT_ROOT)} (or .c)")
        if len(present) > 1:
            _fail(entry, f"{builder} row has both a .cpp and a .c snippet; keep one")
    else:
        if not entry.get("dir"):
            _fail(entry, f"missing required key 'dir' for builder {builder!r}")
        _require_dir(entry, Path(entry["dir"]), "fixture dir")

    if builder in VERDICT_COMPILE_CHECK_BUILDERS and entry.get("output") != ".verdict":
        _fail(
            entry,
            f"builder {builder!r} records a VERDICT, so its output is '.verdict' "
            f"(got {entry.get('output')!r}) — the stamp the test resolves",
        )

    if builder == "fixture-script" and not (SCRIPT_ROOT / entry["dir"] / "build.sh").is_file():
        _fail(
            entry,
            f"builder 'fixture-script' runs {entry['dir']}/build.sh, which does not "
            "exist — the script lives in the row's dir so its signature covers it "
            "(issue 1656)",
        )

    if builder == "cxx-compile-verdict":
        args = Path(entry["dir"]) / "cases" / f"{entry['id']}.args"
        if not (SCRIPT_ROOT / args).is_file():
            _fail(
                entry,
                f"builder 'cxx-compile-verdict' reads its arguments from {args}, "
                "which does not exist — the argument list is a FILE so the "
                "row's signature (which hashes `dir`) covers it (issue 1656)",
            )

    # Issue 2510 — `platform` scopes the row to the lanes holding that
    # platform, so it must be a platform some fixture row is built for.
    # Otherwise no lane would ever build the row, and the misspelling would
    # surface only as a test that skips everywhere.
    if "platform" in entry:
        known = _fixture_platforms()
        if entry["platform"] not in known:
            _fail(
                entry,
                f"platform {entry['platform']!r} is no fixture row's platform "
                f"(known: {', '.join(sorted(known))})",
            )

    # Issue 2811 -- `zephyr_modules` names modules a JOB fetches, so each must
    # be one the index declares and the allowlist leaves out (`lines = []`);
    # a module the workspace already fetches needs no job.
    if "zephyr_modules" in entry:
        mods = entry["zephyr_modules"]
        if builder not in WEST_COMPILE_CHECK_BUILDERS:
            _fail(entry, f"`zephyr_modules` is for a west row, not builder {builder!r}")
        if not isinstance(mods, list) or not mods:
            _fail(entry, "`zephyr_modules` must be a non-empty list of module names")
        index = _index_zephyr_modules()
        for m in mods:
            if m not in index:
                _fail(
                    entry,
                    f"`zephyr_modules` names {m!r}, which nros-sdk-index.toml "
                    "declares no `[zephyr_module.*]` for",
                )
            if index[m]:
                _fail(
                    entry,
                    f"`zephyr_modules` names {m!r}, which the west allowlist "
                    f"already fetches (lines = {index[m]}); only a module it "
                    "leaves out needs a job to fetch it",
                )

    if builder == "cross-build" and not entry.get("target"):
        _fail(entry, "missing required key 'target' for builder 'cross-build'")

    if builder in WEST_COMPILE_CHECK_BUILDERS:
        # `west_subdir` is the APP dir inside `dir` ('.' when the app is the
        # root); `west_board` may be empty, meaning "take it from board.cmake".
        if not entry.get("west_subdir"):
            _fail(entry, f"missing required key 'west_subdir' for builder {builder!r}")
        _require_dir(
            entry,
            Path(entry["dir"]) / entry["west_subdir"],
            "west app dir (dir/west_subdir)",
        )
        # `output` is the whole point of the split: it is what the stamp gates
        # on, and naming a configure artifact vs an image is what makes
        # "configure only" checkable rather than a claim in a comment (0536).
        if not entry.get("output"):
            _fail(entry, f"missing required key 'output' for builder {builder!r}")
        # Issue 1627 — a `west-configure` row stops before linking, so
        # `west-fixtures.sh` gates on `output` EXISTING rather than on west's
        # exit status. That rule is only honest if the output cannot exist
        # unless the configure succeeded. `CMakeCache.txt` (written early by
        # CMake) and `nros-system/system_config.h` (written by our module
        # mid-configure) both precede the GENERATE step, so three rows counted
        # `No SOURCES given to target: app` and a FATAL idlc error as built.
        # The output must be one GENERATE writes.
        if (
            builder == "west-configure"
            and entry["output"] not in WEST_CONFIGURE_GENERATE_OUTPUTS
        ):
            _fail(
                entry,
                f"builder 'west-configure' gates on its output EXISTING, so the "
                f"output must be written by CMake's GENERATE step — one of "
                f"{', '.join(WEST_CONFIGURE_GENERATE_OUTPUTS)} (got "
                f"{entry['output']!r}). A file written during CONFIGURE exists "
                f"even when generate fails, which counts a failed build as ok "
                f"(issue 1627). The test still reads its own file through "
                f"`require_west_fixture`; this field is only the gate.",
            )
        # Issue 2436 -- `west_nros_image` builds the row through `nros build
        # <bringup>:<image>` instead of a raw `west build`, so the configure
        # gets exactly the options `nros build` hands west. It names an image,
        # so it is qualified: an image id may be declared by several bringups.
        nros_image = entry.get("west_nros_image", "")
        if nros_image:
            bringup, _, image = nros_image.partition(":")
            if not bringup or not image or ":" in image:
                _fail(
                    entry,
                    f"`west_nros_image = {nros_image!r}` must be `<bringup>:<image>`, "
                    "the qualified spelling `nros build` takes (issue 2436)",
                )
            # Issue 2862 -- a bringup may sit at any depth below `src/`
            # (`src/test_bringup/<b>`), as colcon finds packages; it is the
            # directory named `<bringup>` that holds a `system.toml`.
            src = Path(entry["dir"]) / "src"
            repo, tracked = _tracked(str(src))
            found = sorted(
                repo / Path(f).parent
                for f in tracked
                if Path(f).name == "system.toml" and Path(f).parent.name == bringup
            )
            _require_dir(
                entry,
                found[0] if found else src / bringup,
                "west_nros_image bringup (a dir/src/.../<bringup> holding system.toml)",
            )


# Where a `cxx-syntax` row's stamp is asserted. One directory, because these
# are all `nros-tests` integration tests.
CXX_CONSUMER_DIR = SCRIPT_ROOT / "packages/testing/nros-tests/tests"
CXX_SNIPPET_DIR = SCRIPT_ROOT / "packages/testing/nros-tests/fixtures/cpp_compat_snippets"


def _cxx_rows_without_a_consumer(entries):
    """`cxx-syntax` ids no test names — issue 1032.

    The build stage deliberately does NOT fail on a snippet that will not
    compile: it leaves no `.compile-ok` and defers the report to the consuming
    test. That contract is only safe while a consumer EXISTS, and for
    `spin_until_future_complete` none ever did — it was compiled every run,
    failed every run since at least 2026-09-01, and could not be reported by
    anyone. A snippet with no consumer is build cost that cannot answer a
    question.

    A text search for the quoted id, not an import graph: the two consumers
    spell it differently (a literal argument in `cpp_api_drift.rs`, a `const`
    array in `platform_header_compile.rs`) and both are found this way.
    """
    if not CXX_CONSUMER_DIR.is_dir():
        return []
    # `git ls-files`, not a walk: these are tracked sources, and the repo's
    # `check-no-tracked-file-find` forbids the walk for the reason
    # `regenerate-bindings.sh` records — an index lookup instead of a
    # filesystem traversal.
    listed = subprocess.run(
        ["git", "ls-files", "-z", "--", str(CXX_CONSUMER_DIR)],
        cwd=SCRIPT_ROOT,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    hay = "\n".join(
        (SCRIPT_ROOT / rel).read_text(encoding="utf-8", errors="replace")
        for rel in listed.split("\0")
        if rel.endswith(".rs")
    )
    # issue 1620 — a VERDICT row has the same property: its build succeeds
    # whatever the compile said, so only a consumer can report it.
    unreported = ("cxx-syntax", *VERDICT_COMPILE_CHECK_BUILDERS)
    return [
        e["id"]
        for e in entries
        if e.get("builder") in unreported and f'"{e["id"]}"' not in hay
    ]


def validate_compile_check_fixtures(entries):
    seen = {}
    for e in entries:
        validate_compile_check_fixture(e)
        fid = e["id"]
        if fid in seen:
            _fail(e, f"duplicate compile-check fixture id {fid!r}")
        seen[fid] = True
    orphans = _cxx_rows_without_a_consumer(entries)
    if orphans:
        raise ValueError(
            "cxx-syntax / verdict row(s) whose stamp no test asserts: "
            + ", ".join(sorted(orphans))
            + f"\nThe build stage does not fail on a snippet that will not compile — "
            f"it defers the report to a consuming test (issue 1032). With no "
            f"consumer, nothing reports it at all.\nAdd an assertion under "
            f"{CXX_CONSUMER_DIR.relative_to(SCRIPT_ROOT)}/ that calls "
            f"`nros_tests::fixtures::require_compile_check(\"<id>\")` (a verdict "
            f"row: `require_compile_verdict(\"<id>\")`)."
        )
    return len(seen)


_KCONFIG_RMW = re.compile(r"^\s*CONFIG_NROS_RMW_([A-Z0-9_]+)\s*=\s*y\s*$")
_USE_BOARD = re.compile(r"^\s*nano_ros_use_board\(\s*([A-Za-z0-9_.-]+)")
# zephyr/Kconfig `choice NROS_RMW_BACKEND` — `default NROS_RMW_ZENOH`.
WEST_KCONFIG_DEFAULT_RMW = "zenoh"


def _board_default_rmw(name):
    """`[board.zephyr] default_rmw` of the board descriptor named `name`, the
    value `nano_ros_use_board()` caches as `NROS_RMW` (via the board
    projection's `NROS_BOARD_DEFAULT_RMW`). Read from the tracked descriptors."""
    listed = subprocess.run(
        ["git", "ls-files", "-z", "--", "packages/boards/*nros-board.toml"],
        cwd=SCRIPT_ROOT,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    for rel in listed.split("\0"):
        if not rel:
            continue
        with open(SCRIPT_ROOT / rel, "rb") as f:
            doc = tomllib.load(f)
        for board in doc.get("board", []):
            if name in board.get("names", []):
                return (board.get("zephyr") or {}).get("default_rmw")
    return None


def west_compile_check_rmw(entry):
    """The RMW a `west-*` compile-check row's image selects — issue 1777.

    DERIVED from the row's own build inputs, never authored beside them (an
    `rmw =` key here would be a second statement of what the conf files
    already say, and would drift the first time one moved). Precedence is the
    configure's:

      1. `-DNROS_RMW=<x>` in `west_extra`;
      2. the board crate's `default_rmw`, when the app calls
         `nano_ros_use_board(<board>)` — its RMW snippet is merged as an
         EXTRA_CONF_FILE, after the app's own conf;
      3. the last `CONFIG_NROS_RMW_<X>=y` across the row's CONF_FILE list
         (`-DCONF_FILE=` in `west_extra`, else the app's `prj.conf`);
      4. the Kconfig choice default.

    Returns None for a non-west row. The west lane asks this to know which rows
    need a host `idlc` BEFORE configuring them.
    """
    if entry.get("builder") not in WEST_COMPILE_CHECK_BUILDERS:
        return None
    app = SCRIPT_ROOT / entry.get("dir", "") / entry.get("west_subdir", ".")
    extra = entry.get("west_extra", "")
    defs = {}
    for tok in extra.split():
        if tok.startswith("-D") and "=" in tok:
            key, _, val = tok[2:].partition("=")
            defs[key.split(":")[0]] = val
    if defs.get("NROS_RMW"):
        return defs["NROS_RMW"].lower()
    # Issue 2811 -- a `west_nros_image` row is configured by `nros build`,
    # which renders the IMAGE's rmw (`[image.<id>] rmw`, else
    # `[image_defaults]`, else `[system]`) into Kconfig.
    nros_image = entry.get("west_nros_image", "")
    if nros_image:
        bringup, _, image = nros_image.partition(":")
        sys_toml = SCRIPT_ROOT / entry.get("dir", "") / "src" / bringup / "system.toml"
        if sys_toml.is_file():
            doc = _load_system_toml(sys_toml)
            for table in (
                (doc.get("image") or {}).get(image) or {},
                doc.get("image_defaults") or {},
                doc.get("system") or {},
            ):
                if table.get("rmw"):
                    return table["rmw"].lower()
    cmakelists = app / "CMakeLists.txt"
    if cmakelists.is_file():
        for line in cmakelists.read_text(encoding="utf-8").splitlines():
            m = _USE_BOARD.match(line)
            if m:
                rmw = _board_default_rmw(m.group(1))
                if rmw:
                    return rmw
    rmw = None
    for conf in (defs.get("CONF_FILE") or "prj.conf").split(";"):
        path = app / conf
        if not path.is_file():
            continue
        for line in path.read_text(encoding="utf-8").splitlines():
            m = _KCONFIG_RMW.match(line)
            if m:
                rmw = m.group(1).lower()
    return rmw or WEST_KCONFIG_DEFAULT_RMW


def compile_check_nros_image(entry):
    """Issue 2911 -- the image a compile-check row's configure builds through
    `nros build <bringup>:<image>`, or "" for a row configured another way.

    ONE predicate, read by both halves of the build so they cannot disagree:
    `compile_check_record` hands it to `west-fixtures.sh` (which runs `nros
    build` exactly when the field is non-empty), and `census-images` lists
    every row it names, so the census pre-pass takes the census each such
    configure reads. Before 2911 `census-images` read only the
    `[[workspace_fixture]]` table: a `west_nros_image` row whose image builds
    an owned entry sized by its census (`west_owned_entry_census_*`) reached
    its configure with no census, on every fresh tree."""
    if entry.get("builder", "") not in WEST_COMPILE_CHECK_BUILDERS:
        return ""
    return entry.get("west_nros_image", "")


def compile_check_record(entry):
    """One \x1f-separated record: id, builder, dir, pkg, manifest_dir, target,
    profiles, output, west_subdir, west_board, west_extra, west_nros_image,
    zephyr_modules.

    Empty field = absent; the script defaults them. The three `west_*` tail
    fields after `output` are phase-350 W2's, `west_nros_image` issue 2436's,
    `zephyr_modules` (comma-joined names) issue 2811's; every other reader
    takes the first eight positionally and is unaffected by a longer record."""
    return SEP.join(
        (
            entry.get("id", ""),
            entry.get("builder", ""),
            entry.get("dir", ""),
            entry.get("pkg", ""),
            entry.get("manifest_dir", ""),
            entry.get("target", ""),
            ",".join(entry.get("profiles", [])),
            entry.get("output", ""),
            entry.get("west_subdir", ""),
            entry.get("west_board", ""),
            entry.get("west_extra", ""),
            compile_check_nros_image(entry),
            ",".join(entry.get("zephyr_modules", [])),
        )
    )


def cargo_args(entry, *, include_target_dir=True):
    args = []
    if entry.get("no_default_features"):
        args.append("--no-default-features")
    feats = entry.get("features")
    if feats:
        args += ["--features", ",".join(feats)]
    if include_target_dir and entry.get("target_dir"):
        args += ["--target-dir", entry["target_dir"]]
    # phase-445 W4 (RFC-0098 D1) — an IMAGE row's triple is NOT a cargo arg.
    # `nros build` writes it into the image's `build/<coord>/<entry>/
    # nros-cargo.toml` from the board descriptor, and that file is the one
    # carrier. Passing it here too was a second spelling of a board fact that
    # could disagree with the first; the row keeps `target` only as the
    # artifact locator's `<target_dir>/<triple>/` component.
    # phase-445 W4b — the same for a SINGLE-PACKAGE leaf that states its board
    # in `system.toml`: `nros configure` writes the triple into the leaf's
    # `build/<image>/nros-cargo.toml`, and `fixtures-build.sh` builds the row
    # through that file. `target` stays the locator's triple component.
    if (
        entry.get("target")
        and not entry.get("image")
        and not builds_through_leaf_settings(entry)
    ):
        args += ["--target", entry["target"]]
    # Issue 1305 — an IMAGE row of a single-package leaf (`image = "<id>"` on a
    # `[[fixture]]`): which of the leaf's images the row builds. Not a cargo
    # flag; it rides the args string because that string is what the row's
    # group key (`nros_fixture_group_slug`), its build and its staleness probe
    # already share, so two images of one leaf land in two group dirs by the
    # same computation that separates two feature sets. `leaf-settings.sh`
    # (`nros_leaf_row_image` / `nros_leaf_strip_row_image`) is the one reader:
    # it syncs that image and hands cargo the args without the token. Cargo
    # rejects the token if anything forgets, which is the failure to want.
    if entry.get("image") and builds_through_leaf_settings(entry):
        args.append(f"{ROW_IMAGE_TOKEN}{entry['image']}")
    return " ".join(args)


# The `cargo_args` token naming a leaf row's image — issue 1305. Spelled once
# more in `scripts/build/leaf-settings.sh`, its one reader.
ROW_IMAGE_TOKEN = "--nros-image="


def builds_through_leaf_settings(entry):
    """Does this cargo row build through its leaf's generated settings file?

    ONE predicate, and it is a property of the LEAF, not of the row: a package
    directory with a `system.toml` beside its `Cargo.toml` (RFC-0098 D3). The
    builder asks the CLI for the file's path (`nros dev image leaf-system` ->
    `NROS_LEAF_SETTINGS`) and FAILS when a leaf this predicate accepts has none,
    so the two cannot silently disagree — a row that lost its `--target` here
    and its settings file there would build for the host.
    """
    d = SCRIPT_ROOT / str(entry.get("dir") or "")
    return (d / "system.toml").is_file() and (d / "Cargo.toml").is_file()


def leaf_may_take_census(leaf):
    """Issue 1556 / RFC-0120 D4 -- could this leaf be counted by its census?

    A standalone C/C++ leaf (a `system.toml` beside a `CMakeLists.txt`) is,
    when it writes `entities = "census"` or -- the default since phase-530 W2
    -- states no `entities` for a cross image. Whether it IS is the CLI's one
    rule (`nros dev image entity-census source`), which needs the board
    catalog; this script does not restate it. `take --leaf` answers "nothing
    to take" for a leaf the rule does not count, so listing a candidate costs
    one CLI call."""
    d = Path(leaf)
    return (d / "system.toml").is_file() and (d / "CMakeLists.txt").is_file()


def is_cargo_row(entry):
    """Does this row build with `cargo` (as opposed to `cmake`)?

    ONE spelling of the `lang in ("c", "cpp")` split, which decides three things
    that must agree: which record shape `list` emits, where `row_artifact_root`
    says the bytes land, and (phase-340 B2) whether the row can be redirected
    into a shared cargo `--target-dir` group at all. `fixtures-build.sh` only
    ever hands the cargo path to `nros_fixture_target_dir_flag`, so a cmake row
    must never appear in the group export — a cmake artifact redirected to
    `cargo-fixtures/<slug>` is a resolver looking somewhere nothing was written.
    """
    # phase-344 W2 — BUILDER-keyed, not language-keyed. `lang` was a proxy that
    # held only while every rust row built with cargo. It does not: the six
    # `rv-virt-threadx/rust/*` cyclonedds rows are driven through
    # `build_threadx_cmake_rmw` into `build-cyclonedds/`, so a lang-keyed
    # predicate reported a `target/` dir nothing writes and left their real
    # output unattributable — the same shape P2 found in freertos, where a build
    # had no row at all.
    #
    # An explicit `builder = "cmake"` on the row is the SSoT (P2's precedent:
    # prefer a manifest fact over a rule at the call site). Absent it, the
    # language default stands, so every existing row is unaffected.
    if entry.get("builder") == "cmake":
        return False
    if entry.get("builder") == "cargo":
        return True
    # phase-350 W1 — a `west` row builds through `west build` into the ZEPHYR
    # WORKSPACE, so it is neither cargo nor cmake in the sense this predicate
    # decides. Answering "cargo" for the rust ones would hand them to
    # `nros_fixture_target_dir_flag` and claim their bytes land in
    # `<dir>/target`, which nothing writes -- the exact failure phase-344 W2
    # fixed for the threadx cyclonedds rows.
    if entry.get("builder") == "west":
        return False
    return entry.get("lang") not in ("c", "cpp")


def cmake_build_subdir(entry):
    """The cmake build dir a C/C++ `[[fixture]]` row builds into, relative to
    its `dir`.

    Deliberately keyed on the RAW `rmw` and not on `row_coord`: an rmw-less C/C++
    row builds into plain `build/`, and routing the zenoh default through here
    would move where the build writes. `row_coord`'s default answers "which lane
    is this row in"; this answers "where do its bytes land". Two questions.
    """
    return entry.get("build_subdir") or (
        f"build-{entry['rmw']}" if entry.get("rmw") else "build"
    )


def row_is_variant(entry):
    """Is this row a non-default CONFIGURATION of its example — phase-340 W2.d.

    THE single computation of "variant-ness", for the same reason `row_coord`
    and `row_artifact_root` are single computations of their facts (RFC-0070 R3:
    one derivation, consumed by every side).

    Expressed in R2's coordinate vocabulary — the row's own feature signature —
    NOT in an authored `target_dir`. R2 is explicit that "a new ad-hoc suffix is
    a bug, not a naming choice", and `target_dir = "target-zenoh"` is one of
    those spellings; reading it as a predicate made the manifest column load-
    bearing for a question it only ever answered by coincidence.

    The coincidence held because declaring an isolated target dir was, in
    2026-05, exactly what made a row expensive (issue 0029: the host-integration
    runner ran out of disk). phase-340 B3/wave 2 removed that: those rows now
    build into a shared group dir and `nros_fixture_strip_authored_target_dir`
    drops the authored flag before cargo sees it, so the column no longer
    describes cost, or anything else a consumer needs.

    Equivalence where it is consumed is GATED, not assumed — see
    `tests/core_only_predicate.sh`. Measured at the time of the swap: over the
    65 `linux`/`rust` rows both spellings select the same 12. The two diverge
    only on `qemu-armv7a-nuttx` rust rows, which carry a variant signature and no
    authored dir — a platform `--core-only` has never been invoked on.
    """
    if entry.get("target_dir"):
        return True
    # AUTHORED configuration fields, not the DERIVED `cargo_args()`. That
    # function synthesises flags from the coordinate (rmw, platform), so every
    # row with an `rmw` looks like a variant through it — measured: it selected
    # 38 of 65 linux/rust rows for the right total by luck, and would misclassify
    # rows on platforms where the coordinate carries more.
    #
    # `rmw` is deliberately NOT here: it is a COORDINATE, not a configuration.
    # A default-rmw row is core.
    # Issue 1305 — `image` too: a leaf row naming one of its images is the
    # configuration a `features = ["rmw-<x>"]` row used to be.
    return any(
        entry.get(k)
        for k in ("features", "no_default_features", "env", "cargo_args", "image")
    )


def row_selector(entry):
    """The row's AUTHORED variant identity, as a 6-tuple of strings — issue 0517.

    `(dir, rmw, features, no_default_features, env, image)` (`image` since
    issue 1305). Measured over the 248
    manifest rows this is INJECTIVE, which `(dir, target_dir)` also is today —
    the point is that this one survives the column's deletion, because it names
    the configuration instead of a directory somebody had to invent for it.

    The test resolver needs it because the funnels it goes through
    (`build_example`, `build_example_rmw`) distinguish variants ONLY by the
    authored dir string, and that string is exactly what a shared group strips.
    A caller that knows WHICH fixture it wants can name this; it cannot name a
    `--target-dir` the build no longer passes.

    Emitted RAW rather than resolved: `rmw` here is what the row authored, NOT
    `row_coord`'s `DEFAULT_RMW`-filled value. The two answer different
    questions — the coordinate says which lane builds the row, this says which
    of a leaf's rows a caller means — and 64 rows author no `rmw` at all while
    every one of them has a coordinate. Conflating them would make those 64
    indistinguishable from their leaf's zenoh sibling.

    Four shapes exist and they separate cleanly, which is what makes a small
    constructor set on the Rust side possible:

        rmw + [rmw-<x>] + no_default_features   37 rows  RMW chosen by feature
        rmw + []                               144 rows  RMW baked by platform
        [] + []                                 64 rows  plain default row
        [] + features                            3 rows  tls / large-buf / zero-copy
    """
    rmw = str(entry.get("rmw") or "")
    features = ",".join(sorted(entry.get("features") or []))
    ndf = "1" if entry.get("no_default_features") else "0"
    env = ",".join(f"{k}={v}" for k, v in sorted((entry.get("env") or {}).items()))
    # Issue 1305 — the image a single-package leaf row builds, LAST so the five
    # fields before it keep their positions. Empty for every row that names
    # none, which is every row whose leaf has one image.
    image = str(entry.get("image") or "")
    return (str(entry.get("dir") or "").rstrip("/"), rmw, features, ndf, env, image)


WEST_ROLES = (
    "talker",
    "listener",
    "service-server",
    "service-client",
    "action-server",
    "action-client",
)


def west_role(entry):
    """The leaf's role — authored, or the dir basename for the six role leaves.

    phase-350 W1: `examples/zephyr/rust/talker` IS the talker leaf, so the
    basename is the fact and `west_role` only exists for the leaves whose role
    is not a directory name (`logging-smoke`, and the entries when they land).
    """
    authored = entry.get("west_role")
    if authored:
        return authored
    name = (entry.get("dir") or "").rstrip("/").rsplit("/", 1)[-1]
    if name not in WEST_ROLES:
        _fail(
            entry,
            f"west row has no `west_role` and its dir basename {name!r} is not "
            f"one of the role leaves ({', '.join(WEST_ROLES)})",
        )
    return name


def west_lang_tag(entry):
    """The lang, verbatim — issue 0539 retired the `rs` short form (2026-08-13).

    This used to map `rust` -> `rs` for zephyr build-dir names, and it was not
    the only place that did: `nros_tests::zephyr::build_dir_for_example` carried
    the same two-line mapping for the TEST side. Two producers of one spelling,
    which is the drift 0539 is about — the two had to be retired together or the
    build and the resolver would name different directories.

    Kept as a function rather than inlined so the axis still has ONE name here
    if a future board needs a per-language dir token again.
    """
    return entry.get("lang")


def west_leaf_records(manifest):
    """Every west leaf, in manifest order: the `builder = "west"` rows plus the
    zephyr `[[workspace_fixture]]` rows, the application `dir` resolved. The one
    list `west-leaves` and `west-leaf-lines` both walk."""
    west_records = [e for e in load(manifest) if e.get("builder") == "west"]
    for e in load_workspace_fixtures(manifest):
        if e.get("platform") not in ZEPHYR_WEST_PLATFORMS:
            continue
        e = dict(e)
        # phase-383 W9.b — the WORKSPACE root, kept before `dir` is
        # rewritten to the application. `nros build` is addressed from the
        # workspace, not from the app, so a migrated row needs both and the
        # rewrite destroys one of them.
        e["ws_dir"] = e["dir"].rstrip("/")
        # phase-470 W5.a — a GENERATED application has no `src/<pkg>`, so
        # `src`/`src_dir` name the WORKSPACE instead. Nothing in the west
        # lane builds from that path for such a row (`nros build` is
        # addressed from the workspace and resolves the application
        # itself); what the record must not carry is a directory that does
        # not exist, which is what a filter, a log line or a future reader
        # would take for the application.
        if not zephyr_application_is_generated(e):
            e["dir"] = f"{e['dir'].rstrip('/')}/src/{image_entry_package(e)}"
        e.setdefault("west_role", "entry")
        west_records.append(e)
    return west_records


_BOARD_LINES = None


def west_leaf_board_lines(entry):
    """The Zephyr lines a west leaf's board states (`[board.zephyr] lines`,
    issue 2804). A leaf for a board no descriptor names is a modelling gap,
    refused rather than read as "every line", which is the default this field
    exists to remove."""
    global _BOARD_LINES
    if _BOARD_LINES is None:
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lib"))
        import zephyr_board_lines

        _BOARD_LINES = zephyr_board_lines.board_lines()
    board = str(entry.get("board", ""))
    lines = _BOARD_LINES.get(board)
    if not lines:
        sys.exit(
            f"fixtures-manifest: west leaf {west_build_name(entry)!r} is for board "
            f"{board!r}, which no Zephyr board descriptor names with "
            "`[board.zephyr] lines` (issue 2804)"
        )
    return lines


def board_west_fragment(west_board):
    """The downstream west fragment (`west-downstream.yml`, repo-relative) of
    the Zephyr board whose descriptor states `west_board`, or "" when that
    board ships none. `check-zephyr-west-downstream` refuses a
    `zephyr_modules` row whose board has no fragment declaring its modules."""
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lib"))
    import zephyr_board_lines

    for rel, wb, _lines in zephyr_board_lines.zephyr_boards():
        frag = Path(rel).parent / "west-downstream.yml"
        if wb == west_board and (zephyr_board_lines.REPO / frag).is_file():
            return str(frag)
    return ""


def west_build_name(entry):
    """The west build-dir NAME, authored or derived as `build-<tag>-<role>-<rmw>`."""
    return entry.get("west_build_name") or (
        f"build-{west_lang_tag(entry)}-{west_role(entry)}-{row_coord(entry)[2]}"
    )


def west_id(entry):
    """The leaf id, authored or `zephyr/<board>/<lang>/<role>/<rmw>`."""
    return entry.get("west_id") or (
        f"zephyr/{entry.get('board', '')}/{entry.get('lang', '')}"
        f"/{west_role(entry)}/{row_coord(entry)[2]}"
    )


KNOB_REGISTRY = SCRIPT_ROOT / "packages/tooling/nros-zephyr-build/knobs.toml"


# The platforms whose `[[workspace_fixture]]` rows the WEST lane builds. A
# workspace row has no `builder` key, so the platform says it. phase-531 W6:
# the Nucleo-F767ZI joined when the C talker's serial image became a
# workspace row. #6499: the Arm FVP joined, so its two images are lane-built
# and freshness-probed like every other west leaf (they had their own `just`
# recipes, and their tests resolved the ELF by existence only).
ZEPHYR_WEST_PLATFORMS = ("zephyr", "zephyr-cortex-m", "zephyr-nucleo-f767zi", "fvp")


def west_rows(manifest):
    """Every row the WEST lane builds: `[[fixture]]` rows with
    `builder = "west"` plus `[[workspace_fixture]]` rows on a
    `ZEPHYR_WEST_PLATFORMS` platform. ONE reading for every consumer that maps
    a west build dir back to its row -- a second spelling of the platform set
    missed the Nucleo when its C talker became a workspace row (tier 2,
    2026-11-10: `[NO ROW] build-nucleo-f767zi-c-talker-serial`)."""
    rows = [e for e in load(manifest) if e.get("builder") == "west"]
    rows += [e for e in load_workspace_fixtures(manifest)
             if e.get("platform") in ZEPHYR_WEST_PLATFORMS]
    return rows


def west_overrides(entry):
    """`[(ID, value)]` from a west row's `west_overrides` table — phase-484 W5b.

    A Zephyr knob is prompt-less in a project with a `system.toml` (RFC-0103
    D2a), so a fixture cannot re-size one with a conf line or `-DCONFIG_*`
    any more; the transient channel is `-DNROS_OVERRIDE_<ID>=<v>`, which the
    module hook renders into the image's Kconfig defaults. The key is the
    knob REGISTRY id, refused here when no row with a Kconfig `type` has it,
    so a typo fails the manifest rather than the configure."""
    table = entry.get("west_overrides")
    if not table:
        return []
    if not isinstance(table, dict):
        _fail(entry, "west_overrides must be a table { <KNOB_ID> = \"<value>\" }")
    import knob_registry  # scripts/lib: the one reader of the registry

    rows = knob_registry.knob_rows(KNOB_REGISTRY)
    by_id = {r["id"]: r for r in rows}
    out = []
    for knob, value in table.items():
        row = by_id.get(knob)
        if row is None:
            _fail(entry, f"west_overrides: `{knob}` is not a knob id in {KNOB_REGISTRY.name}")
        out.append((knob, str(value)))
    return out


def row_builder(entry):
    """The row's effective builder: `cargo`, `cmake`, or `west` — phase-350 W1.

    ONE spelling of "what builds this row", exported by `coords` so a consumer
    never has to infer it. An explicit `builder` wins; otherwise the language
    default stands, which is the rule `is_cargo_row` has encoded since
    phase-344 W2.
    """
    declared = entry.get("builder")
    if declared in ("cargo", "cmake", "west"):
        return declared
    return "cargo" if is_cargo_row(entry) else "cmake"


def row_artifact_root(entry):
    """Where a row's built artifacts land, as a repo-relative path — phase-340 W3.

    THE single computation of a row's artifact root, for the same reason
    `row_coord` is the single computation of its coordinate. The fixture BUILD
    writes here (`cargo --target-dir` / `cmake -B <build_subdir>`) and the test
    RESOLVER reads from here, so it is also the only honest way to map a
    resolved binary path back to the manifest row that produced it — which is
    what a coordinate-scoped test RUN needs (issue 0482's "the resolver has no
    link back to the manifest row").

    Rust/mixed rows: `<dir>/<target_dir or "target">`.
    C/C++ rows:      `<dir>/<cmake_build_subdir>`.

    A row that authors no `target_dir` shares `<dir>/target` with every sibling
    row of the same dir, so this is a prefix a path may match ambiguously; the
    consumer resolves that by preferring the LONGEST match and by treating an
    ambiguous match as "not attributable" (fail closed — never skip). A tie
    among rows at the SAME coordinate is not ambiguous: the coordinate is what
    the caller asked for and every tied row gives it (issue 0922).

    An EMPTY root does NOT mean "fail closed" any more. That was true when west
    leaves had no lane route at all; issue 0713 gave them one
    (`require_west_leaf_in_lane`, keyed on the build-dir name both halves
    already agree on), so they are narrowed by coordinate like everything else
    and `row_is_lane_skippable` returns True for them.

    A generated cmake image whose build dir is UNKNOWN (the CLI could not be
    asked, `derive_cmake_build_dirs`) also returns "". For such a row an empty
    root DOES mean fail closed: `row_is_lane_skippable` refuses to omit it, and
    the run side reads an empty root on a non-west row as unattributable.
    """
    d = (entry.get("dir") or "").rstrip("/")
    if not d:
        return ""
    # phase-350 W1 — a `west` row's artifacts do NOT land under `dir`. They land
    # in the checkout's Zephyr build root (`$build_root/<west_build_name>`,
    # `zephyr-workspace.sh build-root`, issue 1596), which is relocatable
    # (`NROS_ZEPHYR_BUILD_ROOT`) and so no manifest can name. Return "" — UNATTRIBUTABLE —
    # rather than a repo-relative guess: `fixtures::lane` fails closed on an
    # empty root (never skips), and a wrong path would be worse than none, which
    # is the whole lesson of phase-344 W2. Giving these rows a real artifact
    # root is phase-350 W1.d; it needs the row to name the build-dir NAME and
    # the resolver to join it with the workspace root it already discovers.
    if entry.get("builder") == "west":
        return ""
    # Issue 2837 -- a stock-template scaffold row OWNS its whole dir
    # (`build/scaffolds/<name>`, written by `scaffold-fixtures.py`), so the dir
    # itself is a root no other row shares. It is the same answer before and
    # after the project is scaffolded, so the build side and the run side agree
    # on every host, whether or not the step has run there; the cmake build dir
    # inside it is asked of the CLI only once the project exists.
    if entry.get("scaffold"):
        return d
    if entry.get(BUILD_DIR_UNKNOWN):
        return ""
    if not is_cargo_row(entry):
        return f"{d}/{cmake_build_subdir(entry)}"
    return f"{d}/{entry.get('target_dir') or 'target'}"


def env_str(entry):
    return " ".join(f"{k}={v}" for k, v in (entry.get("env") or {}).items())


def cmake_defs(entry):
    # `rmw` shorthand expands to -DNROS_RMW=<rmw>; explicit cmake_defs override.
    defs = {}
    if entry.get("rmw"):
        defs["NROS_RMW"] = entry["rmw"]
    defs.update(entry.get("cmake_defs") or {})
    return " ".join(f"-D{k}={v}" for k, v in defs.items())


def workspace_record(entry):
    # workspace record:
    # <id>\x1f<lang>\x1f<dir>\x1f<bringup>\x1f<entry>\x1f<build-subdir>
    # \x1f<target-dir>\x1f<codegen-out>\x1f<cmake -D defs>\x1f<env>\x1f<cargo-args>
    # \x1f<board>\x1f<conf-files>
    # \x1f<image>
    # board/conf_files are zephyr-only and `image` is set only on a migrated row
    # (phase-383 W9.b); rows without them emit empty strings so the field count
    # stays uniform (14 columns).
    #
    # phase-535 W6 — a 15th column, `\x1f<builder>`, ONLY when the row AUTHORS
    # one: a C/C++ row whose image's OWNED entry is a cargo package (the
    # mps2-an385 bare-metal C/C++ examples) builds on the cargo road although
    # its coordinate language is `c`/`cpp`. An unauthored builder stays off the
    # record because the record is hashed into the row's signature
    # (`workspace-fixture-signature.sh`), and appending a column to every row
    # would re-stale every built workspace fixture over a fact that did not move.
    # Readers take an absent column as the language default.
    fields = [
        entry["id"],
        entry["lang"],
        entry["dir"],
        entry["bringup"],
        # RFC-0071 D19 — an image naming an owned entry builds THAT
        # package, so the record (artifact name, test resolver) does too.
        image_entry_package(entry),
        entry.get("build_subdir", ""),
        entry.get("target_dir", ""),
        entry.get("codegen_out", ""),
        cmake_defs(entry),
        env_str(entry),
        cargo_args(entry, include_target_dir=False),
        entry.get("board", ""),
        ";".join(entry.get("conf_files", [])),
        entry.get("image", ""),
    ]
    if entry.get("builder"):
        fields.append(entry["builder"])
    return SEP.join(fields)


_COORDS_CACHE = {}


# ── issue 0828 — a row the RUN cannot skip must be BUILT ────────────────────
#
# `--coords-from <lane>` narrows the build to a lane's cell cover, on the
# premise (CLAUDE.md, phase-340 W3) that "the RUN narrows to the same
# coordinates at fixture RESOLUTION time, so an out-of-lane fixture SKIPS
# rather than failing".
#
# That premise holds only for rows the resolver can ATTRIBUTE. `row_artifact_root`
# says so in its own docstring: a root shared by several rows is ambiguous, and
# the consumer treats an ambiguous match as "not attributable" — fail closed,
# NEVER skip. So an unattributable row is in every lane's run set regardless of
# its coordinate, while a coordinate-narrowed build omitted it.
#
# Measured: `examples/workspaces/c/build-workspace-fixtures` is shared by 14
# rows and that `build_subdir` name by 47 repo-wide. After a core-crate edit
# staled everything, `lane=tier2` + `just ci-matrix` passed the lane gate and
# then failed ~190 tests on stale fixtures — green only on a machine carrying
# older `lane=all` residue, which is precisely the property a lane exists to
# remove.
#
# So the filter below asks the resolver's question, not the cover's: skip a row
# only if the run could have skipped it too.
def _shared_artifact_roots(entries):
    """Artifact roots that are AMBIGUOUS — claimed by rows at differing coordinates.

    Issue 0922 — "more than one row" is not the test, and using it over-built 20
    rows. `attribute_path` treats a tie between rows at the SAME coordinate as
    unambiguous, because the coordinate is the only thing the caller asked for
    and every tied row gives the same answer. Two `zenoh` rows of one leaf are a
    tie the resolver resolves; a `zenoh` row and an `xrce` row are not.
    """
    seen, shared = {}, set()
    for e in entries:
        root = row_artifact_root(e)
        if not root:
            # West rows have no artifact root and are never path-attributed;
            # their lane narrowing is by coordinate alone, which is sound
            # because the resolver never tries to attribute them.
            continue
        coord = row_coord(e)
        if root in seen and seen[root] != coord:
            shared.add(root)
        seen.setdefault(root, coord)
    return shared


_SHARED_ROOTS_CACHE = {}


def row_is_lane_skippable(entry, all_entries, kind="fixture"):
    """Can a coordinate-scoped RUN skip this row? Only then may the build omit it.

    Issue 0922 — the answer depends on HOW the run attributes an artifact back
    to a row, and the two tables do it differently:

    * `[[fixture]]` rows are attributed BY PATH (`attribute_path`), so a root
      shared with a sibling is ambiguous, resolves to `None`, and fails closed.
    * `[[workspace_fixture]]` rows are attributed BY `id` (`attribute_workspace_id`),
      which is unique per row and gated as such. Their artifact roots are shared
      constantly and by design — 66 of 110 rows sit on 12 shared roots, because a
      workspace builds every one of its entries into one tree — and none of that
      sharing reaches attribution.

    Applying the path rule to workspace rows called 84 of them unskippable when
    the run skips 46, so `lane=tier2` rebuilt 38 workspace rows it never runs.
    That is the 0828 fix overshooting: 0828 was under-building, and a blanket
    root rule turns it into over-building on the other table.
    """
    # Issue 2837 -- a scaffold row's build dir may be unknown (not yet
    # scaffolded, or no CLI to ask), but it owns its dir (`row_artifact_root`)
    # and is attributed by id like every workspace row, so a lane may skip it
    # as it skips its siblings.
    if entry.get(BUILD_DIR_UNKNOWN) and not entry.get("scaffold"):
        return False
    if kind == "workspace_fixture":
        return True
    key = id(all_entries)
    if key not in _SHARED_ROOTS_CACHE:
        _SHARED_ROOTS_CACHE[key] = _shared_artifact_roots(all_entries)
    root = row_artifact_root(entry)
    return not root or root not in _SHARED_ROOTS_CACHE[key]


def _coords_for(path):
    """Parse a lane-coords file into a set of (platform, lang, rmw) triples."""
    if path not in _COORDS_CACHE:
        coords = set()
        with open(path, encoding="utf-8") as fh:
            for line in fh:
                line = line.strip()
                if not line or line.startswith("#"):
                    continue
                parts = [x.strip() for x in line.split(",")]
                if len(parts) != 3:
                    raise SystemExit(
                        f"{path}: expected `platform,lang,rmw`, got {line!r}"
                    )
                coords.add(tuple(parts))
        if not coords:
            # An empty file would silently select NOTHING and the lane would look
            # instant rather than broken.
            raise SystemExit(f"{path}: no coordinates — refusing to select nothing")
        _COORDS_CACHE[path] = coords
    return _COORDS_CACHE[path]


GROUP_RESOLVER = "scripts/build/fixtures-target-dir.sh"


def shell_group_batch(records, *, root=None):
    """`[(slug, eligible), …]` for `[(platform, cargo_args, envstr), …]`.

    The group KEY is **not** computed here. `nros_fixture_group_slug` /
    `nros_fixture_group` in `scripts/build/fixtures-target-dir.sh` are the one
    derivation (RFC-0070 R3) and this shells into them, batched by that file's
    own `nros_fixture_group_batch` — because the alternative is a `cksum`
    reimplemented in Python, which is precisely the second spelling phase-340
    keeps deleting. (`check-fixture-groups.py` shells into the same batch driver
    for the same reason; the driver itself lives in the shell file so the two
    callers cannot drift.)

    One `bash` for the whole table: 240 spawns would make every consumer of this
    slower than the thing it is checking.
    """
    records = list(records)
    if not records:
        return []
    stdin = "".join(f"{p}{SEP}{a}{SEP}{e}\n" for p, a, e in records)
    res = subprocess.run(
        ["bash", "-c", f". {GROUP_RESOLVER}\nnros_fixture_group_batch\n"],
        cwd=str(root or SCRIPT_ROOT),
        input=stdin,
        capture_output=True,
        text=True,
    )
    if res.returncode != 0:
        raise SystemExit(
            f"fixtures-manifest.py: the shell group derivation failed:\n{res.stderr}"
        )
    out = res.stdout.splitlines()
    if len(out) != len(records):
        raise SystemExit(
            f"fixtures-manifest.py: the group derivation emitted {len(out)} slugs "
            f"for {len(records)} rows — the batch driver and this table disagree"
        )
    parsed = []
    for line in out:
        slug, _, elig = line.partition(SEP)
        parsed.append((slug, elig == "1"))
    return parsed


def row_coord(entry):
    """The `(platform, lang, rmw)` coordinate a row occupies — issue 0482.

    THE single computation of a fixture row's coordinate. Every consumer that
    asks "is this row in lane L?" must go through here, in either language:
    the lane build and the staleness gate via `matches_filters`/`coords`, the
    matrix cross-check via the `coords` subcommand. A second derivation with its
    own default is the defect this function exists to remove.

    `platform` and `lang` are required on every row (`validate_fixtures`);
    `rmw` falls back to `DEFAULT_RMW`.
    """
    return (
        entry.get("platform"),
        entry.get("lang"),
        entry.get("rmw") or DEFAULT_RMW,
    )


def row_serves(entry):
    """The coordinates of the cells that use this row as a PEER — issue 2139.

    A row's own coordinate says where its binary runs, which is not always where
    it is needed. `workspace-c-native-robot2` is a Linux listener, and it is the
    shared observer of eleven `entry_e2e` cells on five RTOS platforms. With only
    `row_coord` to go on, a lane that selected those cells but not
    `linux,c,zenoh` neither built the observer nor let the cells run, so every
    tier-2 nightly skipped them as out of lane.

    `serves = ["zephyr,mixed,zenoh", ...]` names those cells' coordinates. A row
    is in a lane when its own coordinate OR one it serves is selected, on the
    build side here and on the run side in `nros_tests::fixtures::lane`, which
    reads this list through the `coords` record. `entry_e2e`'s
    `c_listener_observer_serves_every_cell_that_uses_it` holds the list to the
    cells that actually spawn the observer.
    """
    out = []
    for s in entry.get("serves") or []:
        parts = tuple(x.strip() for x in str(s).split(","))
        if len(parts) != 3 or not all(parts):
            _fail(entry, f"`serves` entry {s!r} is not `platform,lang,rmw`")
        out.append(parts)
    return out


def row_in_coords(entry, coords):
    """Is this row selected by `coords`? THE lane predicate over one row.

    True when the row's own coordinate is in `coords`, or one it `serves` is
    (issue 2139). Every lane filter goes through here, and the run side's
    `lane::is_in_lane` is the same test.
    """
    if row_coord(entry) in coords:
        return True
    return any(c in coords for c in row_serves(entry))


def compile_check_platform(entry):
    """The platform a compile-check row is built for: its lane scope.

    Issues 2510 and 2548. ONE rule, read by the build (`list-compile-checks
    --coords-from`, `lane-dirs`), by the staleness probe and, through the
    `compile-check-platforms` subcommand, by the test resolver, so build and
    run cannot disagree about which rows a lane holds:

      * a stated `platform` (the FreeRTOS cross-builds state `freertos`);
      * else a `west-*` row is `zephyr`: the Zephyr lane builds it, and only a
        lane holding a zephyr coordinate schedules that lane;
      * else `linux`: every other builder compiles on the HOST.

    Before 2548 an unstated row was in EVERY lane, so a threadx or zephyr merge
    shard built every host compile-check (about 35 G of the zephyr shard's
    89 G on merge-runtime run 43551581652) and its run then demanded the west
    rows a threadx shard never builds.
    """
    if entry.get("platform"):
        return entry["platform"]
    if entry.get("builder", "") in WEST_COMPILE_CHECK_BUILDERS:
        return "zephyr"
    return "linux"


def platform_sources(tokens, root):
    """The index sources a build of rows on `tokens` needs. GitHub #7047.

    A fixture platform token is one of a board descriptor's `names`
    (`packages/boards/**/nros-board.toml`), and so is the index board key
    beside it: `nuttx` sits with `qemu-armv7a-nuttx`, `nuttx-riscv` with
    `rv-virt-nuttx`. Each such `[board.<key>]` lists in `packages` the
    `[source.*]` entries its build reads, so a token's sources are the
    source-named packages of the index boards its descriptor names. Nothing
    is authored here: a new platform's sources come from its descriptor and
    its index board. A token no descriptor names (`zephyr-cortex-m`, `fvp`)
    contributes nothing, and neither does a board whose packages are all
    tools (`linux`, `zephyr`).
    """
    import board_registry

    index = board_registry.load(root / "nros-sdk-index.toml")
    sources = index.get("source", {})
    boards = index.get("board", {})
    descriptors = board_registry.descriptor_index(root)
    out = []
    for token in tokens:
        key = descriptors["by_name"].get(token)
        if key is None:
            continue
        for name in descriptors["entries"][key].get("names") or []:
            for pkg in (boards.get(name) or {}).get("packages", []):
                if pkg in sources and pkg not in out:
                    out.append(pkg)
    return out


def compile_check_in_coords(entry, coords):
    """Is this compile-check row in the lane `coords` describes? Issue 2510.

    In the lane exactly when the lane holds ANY coordinate on the row's
    platform (`compile_check_platform`): the platform-level question the run
    side's `require_platform_in_lane` asks.
    """
    platform = compile_check_platform(entry)
    return any(c[0] == platform for c in coords)


def matches_filters(entry, args, *, for_probe=False, all_entries=None, kind="fixture"):
    # `skip_build` rows stay in the manifest for documentation/inventory but
    # are intentionally NOT built as fixtures (e.g. an incomplete example).
    # Exclude them from both the build list and the stale probe — a row that
    # is never built can never be stale.
    if entry.get("skip_build"):
        return False
    if args.platform and entry.get("platform") != args.platform:
        return False
    # phase-350 W1 — `west` rows are OPT-IN. Every existing `list` consumer is
    # the cargo/cmake lane or its staleness probe (`fixtures-build.sh`,
    # `check-fixtures-stale.sh`, `drop-family-artifacts.sh`); handing them a row
    # that `west build`s into the Zephyr workspace would have them cargo-build a
    # Zephyr app, probe a `target/` nothing writes, or delete the wrong tree.
    # The zephyr lane asks for them by name (`--builder west`).
    if (entry.get("builder") == "west") != (getattr(args, "builder", None) == "west"):
        return False
    if getattr(args, "builder", None) in ("cargo", "cmake"):
        want_cargo = args.builder == "cargo"
        if is_cargo_row(entry) != want_cargo:
            return False
    if args.lang and entry.get("lang") != args.lang:
        return False
    # Issue 0482 — the `rmw` filter reads the row's COORDINATE, not its raw key,
    # for the same reason `--coords-from` does: `--rmw zenoh` and the coordinate
    # `(…, …, zenoh)` are the same question asked two ways, and answering them
    # differently is how a row ends up buildable by one caller and invisible to
    # another.
    if args.rmw and row_coord(entry)[2] != args.rmw:
        return False
    if args.id and entry.get("id") != args.id:
        return False
    coords_from = getattr(args, "coords_from", None)
    if coords_from:
        if not row_in_coords(entry, _coords_for(coords_from)):
            # Issue 0828 — out of the cover, but only OMIT it if the run could
            # have skipped it. An unattributable row (shared artifact root) is
            # run at every lane, so omitting it builds a lane whose own tests
            # then fail on staleness the lane never promised.
            if (all_entries is None or getattr(args, "strict_coords", False)
                    or row_is_lane_skippable(entry, all_entries, kind)):
                return False
    # Issue 0029 — `--core-only` excludes the isolated-`target_dir` variant cells
    # (the RMW/feature rebuilds that duplicate the dep graph + overrun disk).
    if getattr(args, "core_only", False) and row_is_variant(entry):
        return False
    if for_probe and entry.get("skip_probe"):
        return False
    return True


def _fail(entry, message):
    # `id` is required on workspace/compile-check rows but OPTIONAL on plain
    # `[[fixture]]` rows, most of which are identified only by their dir — so
    # fall back to it rather than reporting `<missing id>` for a row whose real
    # name is right there (issue 0482).
    fixture_id = entry.get("id") or entry.get("dir") or "<unidentifiable row>"
    raise ValueError(f"{fixture_id}: {message}")


def _require_file(entry, path, label):
    if not path.is_file():
        _fail(entry, f"missing {label}: {path}")


def _require_dir(entry, path, label):
    if not path.is_dir():
        _fail(entry, f"missing {label}: {path}")


# One parse per file per run. `validate-workspaces` read the same few
# `system.toml`s and manifests once per workspace row (3149 expansions of a
# handful of files for 646 rows), and the tree does not change during a run.
# A failure is cached too and raised again at every read, and each read gets
# its own copy, so a caller that edits what it read edits nothing shared.
_TOML_CACHE: dict = {}


def _read_plain_toml(path):
    with open(path, "rb") as f:
        return tomllib.load(f)


def _cached_toml(path, reader):
    key = (reader, str(Path(path).resolve()))
    hit = _TOML_CACHE.get(key)
    if hit is None:
        try:
            hit = (True, reader(Path(path)))
        except Exception as exc:  # re-raised below, at this read and every later one
            hit = (False, exc)
        _TOML_CACHE[key] = hit
    ok, value = hit
    if not ok:
        raise value
    return copy.deepcopy(value)


def _load_system_toml(path):
    """`_system_toml.load`, once per file per run."""
    return _cached_toml(path, _system_toml.load)


def _load_toml(entry, path):
    # Issue 2587 -- a `system.toml` is read expanded (its `include = [..]`
    # fragments merged), through the one Python reader.
    if Path(path).name == "system.toml":
        try:
            return _load_system_toml(Path(path))
        except _system_toml.SystemTomlError as exc:
            _fail(entry, str(exc))
    try:
        return _cached_toml(path, _read_plain_toml)
    except tomllib.TOMLDecodeError as exc:
        _fail(entry, f"{path}: invalid TOML: {exc}")


def _package_name(entry, path):
    package = _load_toml(entry, path).get("package") or {}
    return package.get("name")


def _workspace_members(entry, path):
    workspace = _load_toml(entry, path).get("workspace") or {}
    return workspace.get("members") or []


def _workspace_excludes(entry, path):
    """`[workspace] exclude` — packages under the root that cargo must not own.

    A Rust entry built by ANOTHER framework (west) belongs here, not in
    `members`: it is compiled for a different target by a different driver, and
    listing it would make `cargo build` at the root try to build it. The
    generated root says so in its own comment. Before phase-383 W9 the eight
    hand-written roots also excluded their west entries, so this has always been
    the shape — the validator simply never looked at the second list, and the
    generated root is what made that visible.

    (`workspace-rust-esp32` used to be cited here as an idf.py-driven row. It is
    not one and has not been since phase-445 W4/W5 made it a generated cargo
    entry; `idf.py` stopped being a driver at all in RFC-0065 D3's 2026-09-28
    amendment.)
    """
    workspace = _load_toml(entry, path).get("workspace") or {}
    return workspace.get("exclude") or []


def entry_name(entry):
    """The entry PACKAGE name for a row — authored, or derived from its image.

    THE single derivation, matching `nros_cli_core::builder::entry::package_name`.
    The record, the artifact path and the test-side resolver all read it from
    here so a migrated row's binary name has one spelling.
    """
    authored = entry.get("entry")
    if authored:
        return authored
    image = entry.get("image") or ""
    return "{}_entry".format(re.sub(r"[-./]", "_", image))


def image_entry_package(entry):
    """The entry PACKAGE a row builds, honouring a west image's own `entry` key.

    RFC-0085 D4: on Zephyr the application is a HAND-WRITTEN package that west
    builds in place, and the image names it — `[image.zephyr] entry =
    "zephyr_entry"` — because six of the fourteen Zephyr images match more than
    one candidate and a first-match scan picks the wrong one. So a migrated west
    row derives its package from the IMAGE's declaration rather than restating
    it, which is what lets the row stop carrying `entry` at all.

    Falls back to [`entry_name`] — the generated `<image>_entry` spelling — for
    every other migrated row, whose entry package really is generated.
    """
    authored = entry.get("entry")
    if authored:
        return authored
    image = entry.get("image")
    if image:
        block = _image_block(entry, image)
        if block and block.get("entry"):
            return block["entry"]
    return entry_name(entry)


def _image_block(entry, image):
    """`[image.<id>]` from the row's bringup `system.toml`, or None."""
    root = Path(entry.get("dir") or "")
    bringup = entry.get("bringup")
    if not bringup:
        return None
    system_toml = root / bringup / "system.toml"
    if not system_toml.is_file():
        return None
    return (_load_toml(entry, system_toml).get("image") or {}).get(image)


def _require_image(entry, system_toml, image):
    """The `[image.<id>]` a migrated row builds must be declared.

    This is the migrated row's equivalent of `_require_dir(src/<entry>)`: it is
    the thing whose absence makes the row unbuildable, and it is checkable
    without running the builder.
    """
    table = _load_toml(entry, system_toml).get("image") or {}
    if image not in table:
        declared = ", ".join(sorted(table)) or "(none)"
        _fail(
            entry,
            f"names image {image!r}, which {system_toml} does not declare "
            f"(declared: {declared})",
        )


_RMW_PROVIDES = re.compile(r'<nano_ros_provides\s+kind="rmw"\s+name="([^"]+)"\s*/>')


def _tracked(prefix):
    """Tracked files under `prefix` (repo-relative), as repo-relative strings."""
    repo, files = _tracked_cached(prefix)
    return repo, list(files)


# One `git ls-files` per prefix per run: `validate-workspaces` asked for the
# same few prefixes once per workspace row (700 processes for 646 rows).
@functools.lru_cache(maxsize=None)
def _tracked_cached(prefix):
    repo = Path(__file__).resolve().parents[2]
    out = subprocess.run(
        ["git", "-C", str(repo), "ls-files", "-z", "--", prefix],
        check=True,
        capture_output=True,
    ).stdout.decode()
    return repo, tuple(f for f in out.split("\0") if f)


def _in_tree_rmw_crates():
    """`{cargo crate: canonical backend name}` for every in-tree RMW provider.

    Read off the same two files the provider scan reads (`package.xml`'s first
    `<nano_ros_provides kind="rmw">` and the sibling `nros-rmw.toml`'s
    `[rmw.provides.cargo] crate`), never listed here.
    """
    return dict(_in_tree_rmw_crates_cached())


# The tree does not change during a run, and every workspace row asked
# (601 scans of `packages/rmw` for 646 rows): one scan per run.
@functools.lru_cache(maxsize=None)
def _in_tree_rmw_crates_cached():
    repo, files = _tracked("packages/rmw")
    crates = {}
    for f in files:
        if not f.endswith("/nros-rmw.toml"):
            continue
        d = (repo / f).parent
        xml = d / "package.xml"
        if not xml.is_file():
            continue
        names = _RMW_PROVIDES.findall(xml.read_text(encoding="utf-8"))
        with open(repo / f, "rb") as fh:
            desc = tomllib.load(fh)
        crate = ((desc.get("rmw") or {}).get("provides") or {}).get("cargo", {}).get("crate")
        if names and crate:
            crates[crate] = names[0]
    return crates


def _out_of_tree_backends_linked(entry, name):
    """The IN-TREE backends a workspace RMW provider `name` links — RFC-0071 D16.

    An out-of-tree backend (`rmw = "acme"`, provided by a package in the row's
    own workspace) has no coordinate of its own: the coordinate axis names the
    in-tree backends. What its image LINKS is the provider's crate plus every
    in-tree backend crate that crate depends on, read off its `Cargo.toml` —
    the fixture's `acme` delegates to zenoh, so its image links zenoh and a
    router is its peer. Empty when `name` is no workspace provider's.
    """
    in_tree = _in_tree_rmw_crates()
    if name in in_tree.values():
        return set()
    repo, files = _tracked(entry["dir"])
    linked = set()
    for f in files:
        if not f.endswith("/package.xml"):
            continue
        xml = repo / f
        if name not in _RMW_PROVIDES.findall(xml.read_text(encoding="utf-8")):
            continue
        manifest = xml.parent / "Cargo.toml"
        if not manifest.is_file():
            continue
        deps = _load_toml(entry, manifest).get("dependencies") or {}
        linked.update(in_tree[d] for d in deps if d in in_tree)
    return linked


def _require_image_rmw(entry, system_toml, image):
    """The row's `rmw` must be one the image it names actually LINKS — issue 0831.

    `row_coord()` puts an RMW in every row's coordinate, `nros_lane` selects on
    it, and tier 2 reports coverage per coordinate. Nothing ever compared that
    claim to the image the row builds, and for two rows it was wrong for as long
    as they existed: `workspace-rust-native-cyclonedds` and
    `workspace-rust-native-xrce` named an image that declared no `rmw`, so the
    selection facade fell back to `[system] rmw` and both built ZENOH — measured
    at the time as 0 occurrences of Cyclone's `dds_` against 1916 of zenoh's.

    `rmw_coordinate_truth.rs` catches this on the ARTIFACT, which is the
    authority and stays. This is the same question asked of the DECLARATIONS, at
    `just check` speed and without a build: a row whose RMW no image can deliver
    is unbuildable-as-claimed the moment it is authored, and the lane that would
    have caught it may be a nightly away.

    The image's backend set is `image.rmw` (over `[image_defaults]`, falling back
    to `[system] rmw`) plus one per `[[domain]]` — deliberately the same union
    `facade::image_backends` compiles into the binary, which is why a BRIDGE
    passes: `bridge-cyclonedds` defaults to zenoh and declares a cyclonedds
    domain, so its one image links both and a row naming either is honest.

    One caveat, measured and currently inert: the CMAKE driver's fallback is the
    LITERAL `"zenoh"` (`CmakeRootSpec { rmw: image.rmw.unwrap_or("zenoh") }`),
    not `[system] rmw`, so the two drivers would disagree for an image that
    declares no `rmw` under a bringup whose system header names something else.
    Every shipped bringup declares `[system] rmw = "zenoh"`, so the two formulas
    give the same answer everywhere today; this reads the cargo one because that
    is the driver the issue is about.
    """
    system = _load_toml(entry, system_toml)
    table = system.get("image") or {}
    block = table.get(image) or {}
    defaults = system.get("image_defaults") or {}
    header = system.get("system") or {}

    selected = block.get("rmw") or defaults.get("rmw") or header.get("rmw")
    backends = {selected} if selected else set()
    backends.update(d.get("rmw") for d in system.get("domain", []) if d.get("rmw"))
    # RFC-0071 D16 — an out-of-tree backend links the in-tree backends its
    # crate depends on; those are what the coordinate can name.
    for b in list(backends):
        backends.update(_out_of_tree_backends_linked(entry, b))

    if not backends or entry["rmw"] in backends:
        return

    _fail(
        entry,
        f"declares rmw {entry['rmw']!r}, which the image {image!r} it builds "
        f"does not link (that image links: {', '.join(sorted(backends))}). "
        f"The RMW reaches a cargo build through the selection facade, which "
        f"reads `[image.{image}] rmw` over `[image_defaults]` over `[system] "
        f"rmw`, plus one backend per `[[domain]]` — so a row claiming an RMW "
        f"no image declares is a coordinate that tests something else "
        f"(issue 0831). Declare `rmw = {entry['rmw']!r}` on "
        f"`[image.{image}]` in {system_toml}, or correct the row.",
    )


def _require_default_image_rmw(entry):
    """Issue 1757 -- a west row that names NO `west_image` builds the image the
    leaf's own rule picks (its one image, else `[system] default_images[0]`),
    because that is what the nano-ros module renders when no `-DNROS_IMAGE`
    arrives. That image's `rmw` must be the row's: the rendering merges LAST,
    so a row claiming xrce over a zenoh default image builds zenoh-pico under
    an `-xrce` name (measured on the tier-2 nightly, 2026-10-08). Rows whose
    `dir` holds no `system.toml` (or one with no `[image.*]`) render nothing and
    pass. Only `builder = "west"` single-package rows reach here.
    """
    if not entry.get("dir"):
        return
    system_toml = SCRIPT_ROOT / entry["dir"] / "system.toml"
    if not system_toml.is_file():
        return
    doc = _load_toml(entry, system_toml)
    images = doc.get("image") or {}
    if not images:
        return
    if len(images) == 1:
        default = next(iter(images))
    else:
        named = (doc.get("system") or {}).get("default_images") or []
        if not named:
            _fail(entry, f"builds {system_toml}, which declares {len(images)} images "
                         f"and no `[system] default_images` -- name the one this row "
                         f"builds with `west_image = \"<id>\"`")
        default = named[0]
    try:
        _require_image_rmw(entry, system_toml, default)
    except ValueError as e:
        raise ValueError(
            f"{e} -- this row names no `west_image`, so it builds the leaf's "
            f"DEFAULT image {default!r}; select the image that links "
            f"{entry['rmw']!r} with `west_image = \"<id>\"` (issue 1757)"
        ) from None


def west_leaf_image(entry):
    """phase-481 W3 -- `(image, conf)` for a single-package Zephyr row that
    names `west_image`, or `("", [])`.

    The row SELECTS an image of the leaf's own `system.toml`; it no longer
    spells the per-RMW `prj-<rmw>.conf`. That fragment is the image's
    `conf` (Zephyr-native networking/POSIX/heap lines its RMW needs), read
    here and appended to the row's `conf_files`, so the west `CONF_FILE` keeps
    exactly the merge order it had -- `prj.conf`, the image's fragments, then
    the board tail the leaves script adds -- and a board tail still overrides
    them (measured: the mps2 board's prj.conf and prj-zenoh.conf disagree on six
    symbols). The nano-ros module adds the same fragments itself for a plain
    `west build -- -DNROS_IMAGE=<id>`, skipping any the build already names.

    Read like `ImageBlock::with_base` does: `[image_defaults] conf` then the
    image's own. The image must exist and its `rmw` must be the row's, the
    same refusal `_require_image_rmw` gives a workspace row (issue 0831).
    """
    image = entry.get("west_image")
    if not image:
        _require_default_image_rmw(entry)
        return "", []
    system_toml = SCRIPT_ROOT / entry["dir"] / "system.toml"
    if not system_toml.is_file():
        _fail(entry, f"names west_image {image!r} but {system_toml} does not exist")
    _require_image(entry, system_toml, image)
    _require_image_rmw(entry, system_toml, image)
    doc = _load_toml(entry, system_toml)
    # RFC-0109 D6 — `os_config`, with `conf` read as its alias; a board
    # network file (`.toml`) is not a west fragment.
    conf = []
    for table in ((doc.get("image_defaults") or {}), ((doc.get("image") or {}).get(image) or {})):
        conf += list(table.get("conf") or []) + list(table.get("os_config") or [])
    conf = [c for c in conf if not c.endswith(".toml")]
    for name in conf:
        _require_file(entry, system_toml.parent / name, f"[image.{image}] os_config fragment")
    return image, conf


def _system_default_launch(entry, path):
    # Issue 1895 — the typed reader is `nros_orchestration_ir::system_launch`.
    # This validation runs on the fast line, where no `nros` is built to ask,
    # so it reads the one key itself; a Rust test
    # (`the_fixture_manifest_reads_the_same_key_and_default`) holds this key and
    # DEFAULT_LAUNCH_FILE to that module.
    system = _load_toml(entry, path).get("system") or {}
    return system.get("default_launch")


def _cmake_has_entry_target(text, entry_name):
    escaped = re.escape(entry_name)
    patterns = [
        # RFC-0048 / phase-287 W3 — the CURRENT spelling. Every C/C++/mixed entry
        # uses it; the detector knew only the older verbs, so all 47 of those rows
        # failed validation while building fine. Same drift as issue 0350: a verb
        # migration swept the CMakeLists and a checker that reads them did not
        # follow.
        rf"\bnano_ros_add_executable\s*\(\s*{escaped}\b",
        rf"\bnano_ros_entry\s*\([^)]*\bNAME\s+{escaped}\b",
        rf"\badd_executable\s*\(\s*{escaped}\b",
        rf"\badd_library\s*\(\s*{escaped}\b",
    ]
    return any(re.search(pattern, text, re.DOTALL) for pattern in patterns)


def _validate_rust_workspace(entry, root, entry_dir):
    workspace_manifest = root / "Cargo.toml"
    if not workspace_manifest.is_file():
        # A MIGRATED workspace has no tracked root: `nros build` generates it
        # from the discovered packages plus the `[image.*]` table (phase-383
        # W3.a), and it is gitignored build output. So it is absent in a fresh
        # clone and present only after a build — which makes "is this entry a
        # member?" unanswerable by a STATIC manifest check, and answering it
        # from whatever happens to be on disk is worse than not asking.
        #
        # This row keeps the `entry` form because its entry is hand-written and
        # driven by its own framework, not cargo; cargo membership is not what
        # builds it. The entry package's own existence is still checked by the
        # caller. (This said "driven by idf.py"; `idf.py` stopped being a driver
        # in RFC-0065 D3's 2026-09-28 amendment.)
        return
    _require_file(entry, workspace_manifest, "workspace Cargo.toml")

    member_names = set()
    member_basenames = set()
    for member in _workspace_members(entry, workspace_manifest):
        member_basenames.add(Path(member).name)
        member_manifest = root / member / "Cargo.toml"
        if member_manifest.is_file():
            name = _package_name(entry, member_manifest)
            if name:
                member_names.add(name)

    for excluded in _workspace_excludes(entry, workspace_manifest):
        member_basenames.add(Path(excluded).name)
        excluded_manifest = root / excluded / "Cargo.toml"
        if excluded_manifest.is_file():
            name = _package_name(entry, excluded_manifest)
            if name:
                member_names.add(name)

    expected = entry_name(entry)
    if expected not in member_names and expected not in member_basenames:
        _fail(
            entry,
            f"Rust entry {expected!r} is listed in workspace Cargo.toml "
            "neither as a member nor as an exclude",
        )

    _require_file(entry, entry_dir / "Cargo.toml", "entry Cargo.toml")


def _strip_cmake_comments(text):
    """Drop `#` comments so a gate matches CODE, not prose — phase-350 W1.

    The shared cmake stripper (phase-472 W3): quoted `#` stays, `#[[ … ]]`
    bracket comments go, and offsets are kept so a line-numbered error stays
    accurate.
    """
    # phase-472 W3 — the shared stripper (scripts/lib/comments.py).
    return comments.strip_comments(text, "cmake")


def zephyr_application_is_generated(entry):
    """Does `nros build` GENERATE this row's west application?

    phase-470 W5.a / issue 1288. ONE predicate, two readers — the validator
    below and the `west-leaves` emitter — because they ask the same question
    and a second copy would drift the first time a workspace migrated.

    It is `cmd::build`'s own discriminator, in its own order:

    * an `[image.<id>] entry` names a PACKAGE, and that outranks everything —
      it is the answer to the ambiguity the derivation cannot resolve, and it
      may name a package whose name is not `<id>_entry`;
    * otherwise a `src/<id>_entry` carrying a build file is a hand-written
      application that suppresses generation (RFC-0065 D13's migration is a
      DELETION);
    * neither ⇒ generated, under `build/<coord>/`.

    A row that names no `image` at all is an unmigrated row and never
    generated.
    """
    image = entry.get("image")
    if not image:
        return False
    if (_image_block(entry, image) or {}).get("entry"):
        return False
    pkg_dir = Path(entry.get("dir") or "") / "src" / entry_name(entry)
    return not (
        (pkg_dir / "CMakeLists.txt").is_file() or (pkg_dir / "Cargo.toml").is_file()
    )


def _validate_generated_zephyr_application(entry, bringup_dir):
    """The existence contract for a row whose west application is GENERATED.

    phase-470 W5.a / issue 1288. There is no `src/<pkg>` to look at — the
    application is written under `build/<coord>/` by `nros build`, which is
    build output and is not in a fresh clone. What IS authored, and what the
    build cannot proceed without, is the image's Kconfig: `prj.conf` in
    `<bringup>/boards/<board>/` when that directory exists (Zephyr REQUIREs it
    there once it is `APPLICATION_CONFIG_DIR`; without it the generated
    application's own `prj.conf` stands), plus every fragment the image's
    `conf` names.

    The board is the ROW's, sanitized the way `builder::zephyr::sanitize_board`
    sanitizes it: a Zephyr board id carries slashes and cannot be one directory
    component. A zephyr row is already required to carry `board` above, and a
    row's `board` is the west spelling — the same string `-b` receives.
    """
    board_dir = bringup_dir / "boards" / entry["board"].replace("/", "_")
    # Issue 2372 -- the directory is OPTIONAL, as it is to the builder
    # (`builder::zephyr`: `config_dir.is_dir()` makes it APPLICATION_CONFIG_DIR,
    # and without it the generated application's own `prj.conf` stands, with
    # the board package's files and snippets). Measured: the out-of-tree RMW
    # image has no `boards/` and builds and runs. When it IS there, Zephyr
    # REQUIREs its `prj.conf`, so that half stays.
    if board_dir.is_dir():
        _require_file(entry, board_dir / "prj.conf", "application prj.conf")
    for name in (_image_block(entry, entry["image"]) or {}).get("conf", []):
        # `resolve_in`'s rungs, minus the application one this row has no
        # application for.
        if not ((board_dir / name).is_file() or (bringup_dir / name).is_file()):
            _fail(
                entry,
                f"`[image.{entry['image']}] conf` names {name!r}, which is in "
                f"neither {board_dir} nor {bringup_dir}",
            )


def _validate_zephyr_workspace(entry, root, entry_dir):
    # A Zephyr west app is neither a cargo member nor a plain
    # add_executable/add_library target — it is driven by
    # find_package(Zephyr) + project() and links the entry via
    # rust_cargo_application() (Rust) or target_sources(app ...) (C/C++).
    entry_cmake = entry_dir / "CMakeLists.txt"
    _require_file(entry, entry_cmake, "entry CMakeLists.txt")

    # phase-350 W1 — match CODE, not prose. This read the raw text, so a token
    # in a COMMENT satisfied it: four of the six zephyr entries link with
    # `nano_ros_add_executable()` and merely MENTION `rust_cargo_application()`
    # in a comment, and passed on the mention. The one entry whose comments
    # happen not to name it (`mixed`) then failed — a gate that accepts four
    # rows for the wrong reason and rejects the fifth for a real one is worse
    # than no gate (the issue-0196 class).
    text = _strip_cmake_comments(entry_cmake.read_text(encoding="utf-8"))
    if "project(" not in text:
        _fail(entry, "entry CMakeLists.txt does not call project(...)")
    # The three shapes a Zephyr app is actually linked by here:
    #   rust_cargo_application()   zephyr-lang-rust, the pure-Rust entry
    #   target_sources(app ...)    plain Zephyr
    #   nano_ros_add_executable()  the RFC-0048 ament verb — what five of the
    #                              six workspace entries use
    linkers = ("rust_cargo_application", "nano_ros_add_executable")
    has_verb = any(re.search(rf"\b{v}\s*\(", text) for v in linkers)
    has_app_sources = bool(re.search(r"\btarget_sources\s*\(\s*app\b", text, re.DOTALL))
    if not (has_verb or has_app_sources):
        _fail(
            entry,
            "entry CMakeLists.txt does not link a Zephyr app (expected "
            "rust_cargo_application(), nano_ros_add_executable(), or "
            "target_sources(app ...))",
        )

    _require_file(entry, entry_dir / "prj.conf", "entry prj.conf")
    for name in entry.get("conf_files", []):
        _require_file(entry, entry_dir / name, f"conf file {name}")


def _validate_cmake_workspace(entry, root, entry_dir):
    root_cmake = root / "CMakeLists.txt"
    entry_cmake = entry_dir / "CMakeLists.txt"
    _require_file(entry, root_cmake, "workspace CMakeLists.txt")
    _require_file(entry, entry_cmake, "entry CMakeLists.txt")

    text = entry_cmake.read_text(encoding="utf-8")
    if not _cmake_has_entry_target(text, entry["entry"]):
        _fail(
            entry,
            "entry CMakeLists.txt does not define an obvious target "
            f"for {entry['entry']!r}",
        )


def image_features(entry):
    """`[image.<id>] node_features` of a workspace row's image, or None when the row
    names no image or its bringup's `system.toml` cannot be read (RFC-0121 D9)."""
    image = entry.get("image")
    if not image:
        return None
    path = SCRIPT_ROOT / entry["dir"] / entry["bringup"] / "system.toml"
    if not path.is_file():
        return None
    try:
        doc = _load_system_toml(path)
    except _system_toml.SystemTomlError as exc:
        _fail(entry, str(exc))
    return list(((doc.get("image") or {}).get(image) or {}).get("node_features") or [])


def validate_workspace_fixture(entry):
    required_keys = ("id", "platform", "lang", "dir", "rmw", "bringup")
    for key in required_keys:
        if not entry.get(key):
            _fail(entry, f"missing required key {key!r}")

    # phase-383 W9.b — `entry` and `image` are the two ways a row can name what
    # it builds, and exactly one of them is authored. `image` is the migrated
    # form: the entry package is generated by `nros build`, so its NAME is
    # derived (`<image>_entry`) rather than restated. Authoring both would put
    # one fact in two places, which is this repository's named defect class —
    # and the two could disagree, which is a row that builds one binary and
    # tests another.
    if bool(entry.get("entry")) == bool(entry.get("image")):
        _fail(
            entry,
            "a workspace row names EITHER `entry` (hand-written package under "
            "src/) OR `image` (an `[image.<id>]` the builder generates), never "
            "both and never neither",
        )

    lang = entry["lang"]
    if lang not in FIXTURE_LANGS:
        _fail(entry, f"unsupported workspace fixture lang {lang!r}")

    # phase-535 W6 — a workspace row's `builder` names the road its image takes
    # when that is not its language's: a C/C++ image whose OWNED entry is a
    # cargo package (`builder = "cargo"`). `workspace-fixtures-build.sh` and the
    # test resolver both read it from the record (`workspace_record`).
    if entry.get("builder") not in (None, "cargo", "cmake"):
        _fail(
            entry,
            f"a workspace row's `builder` is `cargo` or `cmake`, not {entry['builder']!r}",
        )

    # RFC-0121 D9 — `node_features` on a workspace row is the row's identity,
    # and restates `[image.<id>] node_features`. The two must agree, or the
    # row would name a configuration its image does not build.
    if entry.get("features"):
        _fail(
            entry,
            "a workspace row has no `features`: a node package's cargo features are "
            "an image fact, `[image.<id>] node_features` (RFC-0121 D9), restated "
            "on the row as `node_features`",
        )
    want = image_features(entry)
    have = sorted(entry.get("node_features") or [])
    if want is not None and have != sorted(want):
        _fail(
            entry,
            f"`node_features = {have}` disagrees with "
            f"[image.{entry.get('image')}] node_features = {sorted(want)} in "
            f"{entry['dir']}/{entry['bringup']}/system.toml (RFC-0121 D9)",
        )

    # Issue 2139 — a served coordinate must be another row's coordinate, never
    # this one's own (that says nothing), and must parse.
    for c in row_serves(entry):
        if c == row_coord(entry):
            _fail(entry, f"`serves` names the row's own coordinate {','.join(c)!r}")

    # Issue 0482 — the same vocabulary check `validate_fixture` makes. Both
    # tables carry coordinates and a typo has the same consequence in either:
    # the row lands on a coordinate no lane selects and no matrix cell holds, so
    # it is never built and never reported missing. Checking only one table is
    # the "gate narrower than the rule it enforces" shape (issue 0196).
    if entry["rmw"] not in KNOWN_RMWS:
        _fail(
            entry,
            f"unknown rmw {entry['rmw']!r} (expected one of: {', '.join(KNOWN_RMWS)})",
        )

    platform = entry["platform"]
    if platform == "zephyr" and not entry.get("board"):
        _fail(entry, "missing required key 'board' for zephyr workspace fixture")

    # Issue 2837 -- a stock-template scaffold row's project is written by
    # `scaffold-fixtures.py` at build time into an ignored dir, so a checkout
    # (a pristine one above all) has nothing on disk to check. What makes it
    # buildable is `nros new` itself, which the build step runs and fails on;
    # the set is held by rule `template-scaffolds` of `just check fixture-lint`.
    if entry.get("scaffold"):
        return

    root = Path(entry["dir"])
    _require_dir(entry, root, "workspace dir")

    bringup_dir = root / entry["bringup"]
    _require_dir(entry, bringup_dir, "bringup dir")
    _require_file(entry, bringup_dir / "package.xml", "bringup package.xml")

    system_toml = bringup_dir / "system.toml"
    _require_file(entry, system_toml, "bringup system.toml")
    # A bringup declares its topology through LAUNCH, and only through launch.
    #
    # This used to accept a second way — a `config/system_model.yaml` on disk —
    # because phase-296 R4 had retired the launch bake. phase-330 reversed
    # that: the SystemModel is a BUILD ARTIFACT, `check-no-tracked-models`
    # rejects a committed one, and W7 deleted the last of them. That left the
    # model arm satisfiable only by an untracked build leftover, so this gate
    # passed or failed depending on whether someone had run `nros configure` in the
    # tree — and disagreed with `check-no-tracked-models` about the very file
    # it was accepting. A gate a stale artifact can satisfy is worse than no
    # gate.
    #
    # The default launch resolves the way the real consumers resolve it:
    # explicit `[system].default_launch`, else the conventional
    # `system.launch.xml`. That fallback is SSoT'd in
    # `nros_orchestration_ir::model_location::launch_to_model_rel` (shared by
    # `nros::main!(launch = …)`, `nros-build` and `nano_ros_entry(LAUNCH …)`) —
    # keep this line in step with it. It cannot delegate: that function is a
    # pure name mapping and never touches the filesystem, and existence is
    # exactly what this gate is for.
    #
    # RFC-0121 D3 (phase-531 W3) — a bringup with NO `launch/` and at least one
    # `[[component]]` row has its launch file GENERATED by `nros configure`
    # (`<ws>/build/nros/launch/<bringup>/`), so there is nothing on disk to
    # require. A bringup that has a `launch/` keeps the check: an authored
    # directory that lacks its default file is still a broken row.
    default_launch = _system_default_launch(entry, system_toml) or DEFAULT_LAUNCH_FILE
    generated_launch = not (bringup_dir / "launch").is_dir() and bool(
        _load_toml(entry, system_toml).get("component")
    )
    # RFC-0071 D19 — an image built from an OWNED entry runs that entry's own
    # `main`, so a bringup with no `launch/` whose row's image names one has
    # nothing to launch; the entry package is what must exist.
    owned_entry = None
    if entry.get("image") and not (bringup_dir / "launch").is_dir():
        owned_entry = (_image_block(entry, entry["image"]) or {}).get("entry")
    if owned_entry:
        root_dir = Path(entry.get("dir") or "")
        if not any(
            (d / "Cargo.toml").is_file() or (d / "CMakeLists.txt").is_file()
            for d in [root_dir / "src" / owned_entry]
        ):
            _fail(
                entry,
                f"image {entry['image']!r} names the owned entry {owned_entry!r}, and "
                f"{root_dir / 'src' / owned_entry} has no Cargo.toml or CMakeLists.txt",
            )
    elif not generated_launch:
        _require_file(
            entry,
            bringup_dir / "launch" / default_launch,
            f"default launch file (declare `[system].default_launch` in "
            f"{system_toml} to name a different one, or delete `launch/` and "
            f"state `[[component]]` rows to have it generated)",
        )

    # phase-383 W9.b — a row that names an `image` builds through `nros build`,
    # and its entry package is GENERATED. There is nothing under `src/` to
    # check; what must exist is the `[image.<id>]` declaration the builder
    # resolves. Validate THAT and stop, because every remaining check below
    # (`src/<entry>`, its `package.xml`, its membership in a hand-written
    # `[workspace]`) asks about files this row deliberately no longer has.
    if entry.get("image"):
        _require_image(entry, system_toml, entry["image"])
        _require_image_rmw(entry, system_toml, entry["image"])
        # ...unless it is a WEST row whose application is still HAND-WRITTEN
        # (RFC-0085 D2/D4): west builds that one in place, so the package under
        # `src/` is exactly as real as an unmigrated row's — the difference is
        # only that the IMAGE names it instead of the row. Checking it here
        # keeps such a row under the same existence contract it had before,
        # which is the whole reason the `entry` key could be dropped rather
        # than merely stopped being read.
        #
        # phase-470 W5.a (issue 1288) — a west application can now be GENERATED,
        # and then there is nothing under `src/` to check. The discriminator is
        # not the row: it is the same one `cmd::build` uses, in the same order —
        # an `[image.<id>] entry` names a package (so it must exist), and
        # otherwise a `src/<id>_entry` carrying a build file is a hand-written
        # application that suppresses generation (RFC-0065 D13's migration is a
        # DELETION). Neither ⇒ generated.
        #
        # The existence contract does not disappear, it MOVES: what a generated
        # application cannot build without is its Kconfig, which lives in
        # `<bringup>/boards/<board>/` and is what `builder::zephyr::resolve_in`
        # passes as `-DAPPLICATION_CONFIG_DIR`.
        if platform in ZEPHYR_WEST_PLATFORMS:
            pkg = image_entry_package(entry)
            if not pkg:
                _fail(
                    entry,
                    f"names image {entry['image']!r} but neither the row nor "
                    f"`[image.{entry['image']}] entry` in {system_toml} names "
                    f"the application package west must build (RFC-0085 D4)",
                )
            entry_dir = root / "src" / pkg
            if zephyr_application_is_generated(entry):
                _validate_generated_zephyr_application(entry, bringup_dir)
            else:
                _require_dir(entry, entry_dir, "entry dir")
                _require_file(entry, entry_dir / "package.xml", "entry package.xml")
                _validate_zephyr_workspace(entry, root, entry_dir)
        return

    entry_dir = root / "src" / entry["entry"]
    _require_dir(entry, entry_dir, "entry dir")
    _require_file(entry, entry_dir / "package.xml", "entry package.xml")

    if platform == "zephyr":
        _validate_zephyr_workspace(entry, root, entry_dir)
    elif lang == "rust":
        _validate_rust_workspace(entry, root, entry_dir)
    else:
        _validate_cmake_workspace(entry, root, entry_dir)


def validate_workspace_fixtures(entries):
    count = 0
    for entry in entries:
        validate_workspace_fixture(entry)
        count += 1
    return count


# The languages a `[[fixture]]` row may declare. Same set
# `validate_workspace_fixture` enforces; kept here rather than shared through a
# constant only because that function spells it inline and moving it is a
# separate change.
FIXTURE_LANGS = ("rust", "c", "cpp", "mixed")


def validate_fixture(entry):
    """Shape-check one `[[fixture]]` row — issue 0482.

    Only the COORDINATE keys, deliberately. `dir`/`features`/`target_dir` are
    already exercised by every build that reads them, and a wrong one fails
    loudly at build time. A missing `platform` or `lang` does not: the row keeps
    building under `lane=all` and quietly leaves every coordinate-scoped lane,
    which is issue 0482's whole shape. `rmw` stays optional — `row_coord`
    resolves it — but it must NAME a real RMW when present, or the row lands on
    a coordinate no lane and no matrix cell can ever hold.
    """
    for key in ("platform", "lang", "dir"):
        if not entry.get(key):
            _fail(entry, f"missing required key {key!r}")

    lang = entry["lang"]
    if lang not in FIXTURE_LANGS:
        _fail(
            entry,
            f"unsupported fixture lang {lang!r} "
            f"(expected one of: {', '.join(FIXTURE_LANGS)})",
        )

    rmw = entry.get("rmw")
    if rmw is not None and rmw not in KNOWN_RMWS:
        _fail(entry, f"unknown rmw {rmw!r} (expected one of: {', '.join(KNOWN_RMWS)})")

    # issue 0539 — same rule for a plain row's optional id.
    if entry.get("id"):
        _reject_work_item_id(entry, entry["id"])

    # Issue 1305 — `image` on a `[[fixture]]` row names one image of a
    # single-package leaf. It means nothing on any other row (a workspace row
    # carries its own `image`, in `[[workspace_fixture]]`), it must be declared,
    # and the row's RMW must be one that image links — the workspace rows' rule
    # (`_require_image_rmw`, issue 0831), asked of the leaf's own file.
    image = entry.get("image")
    if image:
        if not builds_through_leaf_settings(entry):
            _fail(
                entry,
                f"names image {image!r}, but {entry['dir']} is not a single-package "
                f"leaf (a `system.toml` beside a `Cargo.toml`), so nothing would build it",
            )
        system_toml = SCRIPT_ROOT / entry["dir"] / "system.toml"
        _require_image(entry, system_toml, image)
        _require_image_rmw(
            {**entry, "rmw": entry.get("rmw") or DEFAULT_RMW}, system_toml, image
        )
        if entry.get("no_default_features") or any(
            str(f).startswith(("rmw-", "ros-")) for f in entry.get("features") or []
        ):
            _fail(
                entry,
                f"names image {image!r} AND selects an RMW or edition by cargo feature; "
                f"the image is the selection (RFC-0031, issue 1305) — drop the features",
            )


def validate_fixtures(entries):
    count = 0
    for entry in entries:
        validate_fixture(entry)
        count += 1
    return count


def main():
    p = argparse.ArgumentParser()
    p.add_argument(
        "command",
        choices=[
            "list",
            "list-workspaces",
            "validate-workspaces",
            # phase-319 W2 — the compile-check lane's inventory.
            "list-compile-checks",
            "compile-check-platforms",
            # Issue 2811 -- the rows that need job-fetched Zephyr modules.
            "compile-check-modules",
            "validate-compile-checks",
            # Issue 0406 — classify one id across ALL row kinds, so a builder
            # that matched nothing can say WHY instead of exiting 0 silently.
            "describe-id",
            "row",
            # Issue 0406 — the platform vocabulary, so a builder can reject a
            # typo instead of sweeping zero rows successfully.
            "list-platforms",
            # Issue 0482 — every row's COORDINATE, from `row_coord`. The one
            # export of the one computation: `matrix_fixture_coverage.rs`
            # consumes this instead of re-parsing fixtures.toml with a default
            # of its own, which is how the build and the coverage gate came to
            # disagree about 67 rows.
            "coords",
            # phase-340 B2 — where each cargo row's artifacts ACTUALLY land:
            # its leaf artifact root paired with the shared `--target-dir`
            # group the build redirects it into. The Rust fixture resolver
            # consumes this instead of re-deriving a group key it cannot spell
            # (the key is a `cksum` over the row's variant signature).
            "fixture-groups",
            # phase-350 W1 — the zephyr west lane's leaf table, so
            # `zephyr-fixture-leaves.sh` iterates the MANIFEST instead of the
            # nested bash loops in `fixture-matrix.sh` that were a second
            # spelling of it (issue 0535).
            "west-leaves",
            # Issue 2804 — `<build_name>\x1f<line,line>` per west leaf: the
            # Zephyr lines its board states (`[board.zephyr] lines`). The test
            # lane deselects a leaf off the run's line from this. Its own
            # command, so no `west-leaves` record width moves under a reader.
            "west-leaf-lines",
            # The `west-leaves` record layout (`scripts/lib/west_leaf_fields.py`).
            "west-leaf-fields",
            # phase-484 W5b — the transient knob values a west row passes as
            # `-DNROS_OVERRIDE_<ID>=<v>` (its `west_overrides` table): one
            # `<west_id>\x1f<ID>=<value>` line each. Its own command rather than
            # a `west-leaves` column, so no record width moves under a reader.
            "west-overrides",
            # phase-531 W6 -- the distinct roots of the zephyr west
            # `[[workspace_fixture]]` rows that are NOT under
            # `examples/workspaces/` (those the lane prepares by name): the
            # single-node witnesses migrated in place, which the fixture lane
            # must `nros configure` before `nros build --dry-run` accepts them.
            "west-witness-dirs",
            "west-leaf-id",
            # Issue 0482 — shape-check `[[fixture]]` rows. `validate-workspaces`
            # has required `platform`/`lang`/`rmw` on workspace rows since
            # phase-295; plain rows had no validator at all, so a row missing
            # `platform` or `lang` had NO coordinate and fell out of every lane
            # silently.
            "validate-fixtures",
            # Issue 1419 -- the CROSS images whose configure checks a census,
            # so a fixture build can take every census before it configures
            # them (`scripts/build/census-prepass.sh`).
            "census-images",
            # Issue 1556 -- the standalone C/C++ LEAVES that may be counted by
            # their own census (RFC-0120 D4: by default), so a fixture build can
            # take each census before it cross-configures the leaf.
            "census-leaves",
            # phase-535 W10 — the source dirs of every row a lane's fixture
            # build can reach, which is what scopes that build's codegen.
            "lane-dirs",
            # The boards whose examples a lane's fixture build reaches
            # (`[board_example_lanes]`), so the scope's setup can provision
            # each with `nros setup <board>` (the board states its own needs).
            "lane-boards",
            # GitHub #7047 -- the index sources the rows a lane builds need,
            # so the build's preflight can require them up front.
            "lane-sources",
        ],
    )
    p.add_argument("--manifest", default=DEFAULT_MANIFEST)
    p.add_argument("--platform")
    # Issue 2804 — `west-leaves --line <l>` omits a leaf whose board does not
    # state that Zephyr line, so a line's fixture build never attempts it.
    p.add_argument("--line")
    p.add_argument("--lang")
    p.add_argument("--rmw")
    p.add_argument("--id")
    # The test-all staleness probe builds with the default (stable) toolchain
    # and can't replicate a recipe-injected platform toolchain (e.g. the ESP32
    # nightly + build-std). Such cells set `skip_probe = true` so --for-probe
    # omits them — otherwise the probe rebuilds them under the wrong toolchain
    # every preflight (toolchain-fingerprint thrash → permanent false-stale).
    p.add_argument("--for-probe", action="store_true")
    # Phase 226.D — prepend `<platform>\x1f` to each rust cargo record so
    # the stale probe (scripts/test/rust-fixture-stale.sh) can feed the
    # shared fixture-target-dir resolver, which keys on platform. The
    # build path (fixtures-build.sh) already knows the platform from its
    # CLI arg, so it does NOT pass this flag and keeps the 3-field record.
    p.add_argument("--with-platform", action="store_true")
    # Issue 0029 — `--core-only` restricts to the default-config fixtures: rows
    # that do NOT declare an isolated `target_dir`. The RMW/feature variant
    # cells (TLS, safety-e2e, zero-copy, zenoh, xrce, large-buf) each author an
    # isolated `target_dir`, so each is a full standalone rebuild of the dep
    # graph — the duplication that overruns the host-integration runner disk.
    # Those variants are exercised by other lanes (platform-ci native cells,
    # the RMW-specific lanes); the host-integration lane only needs the
    # default-RMW per-example fixtures + the workspace fixtures, so it builds
    # with `--core-only` and the variant-spawning tests `skip!` here.
    # phase-318 W4.d — restrict to a CI lane's fixture coordinates. The file
    # holds `platform,lang,rmw` lines (see `lane-coords`), so a lane's build, its
    # staleness gate and its test selection all derive from ONE computation
    # instead of three hand-kept lists.
    p.add_argument(
        "--coords-from",
        metavar="FILE",
        help="only rows whose (platform,lang,rmw) appears in FILE (one triple per line)",
    )
    # Re-cut 6 -- the rows a PLATFORM scope's run resolves: in `--coords-from`
    # by the row predicate alone (own coordinate, or one it `serves`). Without
    # it, `--coords-from` keeps every row the run cannot skip (issue 0828), which
    # is the LANE staleness gate's rule: a tier lane runs `test-all` and resolves
    # fixtures it cannot attribute. A platform scope runs its module's consumers,
    # each of which checks its coordinate before it resolves anything (issue
    # 1758), so another platform's unattributable row is not in its run.
    p.add_argument("--strict-coords", action="store_true")
    # GitHub #6743 -- `lane-boards` for a lane that selects every row (`all`):
    # it has no coordinate file, and it must say so rather than omit the flag,
    # which stays an error.
    p.add_argument("--every-row", action="store_true")
    p.add_argument("--core-only", action="store_true")
    # phase-319 W2 — narrow `list-compile-checks` to one builder, so the shell
    # lane can keep its per-builder loops.
    #
    # phase-344 W2 — `list` reuses this SAME flag for cargo|cmake rather than
    # declaring a second one (argparse rejects the duplicate, which is how the
    # collision was found). One flag, two consumers, values disjoint.
    p.add_argument("--builder")
    a = p.parse_args()

    if a.command == "lane-boards":
        # One board key per line: the board of each derived board-example row
        # the coordinates in `--coords-from` select, by the build's own
        # predicate (`row_in_coords`), so setup provisions exactly the boards
        # the build will reach. Required, so a caller that lost its scope gets
        # an error, never every board.
        # `--every-row` is the explicit answer for a lane that selects all rows.
        if bool(a.coords_from) == a.every_row:
            sys.exit("fixtures-manifest: lane-boards needs exactly one of --coords-from FILE "
                     "(a scope's coordinates) or --every-row")
        #
        # GitHub #7221: printed by the board's INDEX name, the `[board.<name>]`
        # its tools are read from, never by its key: `freertos` is the
        # mps2-an385 board's key and also a platform's name, and the index has
        # no row by it, so the tools probe could never pass. A lane board the
        # index has no row for is refused here, since nothing can provision it.
        import board_examples as _bx

        _bx.index_board_name_self_test()
        coords = None if a.every_row else _coords_for(a.coords_from)
        keys = {
            e["board_key"]
            for e in load_workspace_fixtures(a.manifest)
            if e.get("derived") and (coords is None or row_in_coords(e, coords))
        }
        with open(Path(a.manifest).resolve().parents[1] / "nros-sdk-index.toml", "rb") as fh:
            index_boards = tomllib.load(fh).get("board", {})
        by_key = {b.key: b for b in _bx.boards(Path(a.manifest).resolve().parents[1])}
        names, unknown = set(), []
        for key in sorted(keys):
            board = by_key.get(key)
            name = _bx.index_board_name(board, index_boards) if board else None
            if name is None:
                unknown.append(key)
            else:
                names.add(name)
        if unknown:
            sys.exit("fixtures-manifest: lane-boards: no `[board.<name>]` in nros-sdk-index.toml "
                     f"for board(s) {', '.join(unknown)}, which this lane's rows build; "
                     "add the index row, or take the rows out of the lane")
        for name in sorted(names):
            sys.stdout.write(f"{name}\n")
        return

    if a.command == "lane-sources":
        # GitHub #7047 -- one source name per line: every `[source.*]` an
        # index board of the rows this build reaches lists in its `packages`
        # (`platform_sources`). The rows are the build's own selection:
        # `--coords-from` for a coordinate lane; `--platform` for a module
        # lane, whose fixture rows are that platform's while its compile-check
        # stage, unnarrowed by coordinates, builds every row; neither for
        # `all`. `--id` / `--builder` narrow further, as they narrow the build.
        coords = _coords_for(a.coords_from) if a.coords_from else None
        rows = []
        for kind, entries in (
            ("fixture", load(a.manifest)),
            ("fixture", load_workspace_fixtures(a.manifest)),
        ):
            for e in entries:
                if e.get("skip_build") or not e.get("platform"):
                    continue
                if coords is not None and not row_in_coords(e, coords):
                    continue
                if a.platform and e["platform"] != a.platform:
                    continue
                rows.append(e)
        for e in load_compile_check_fixtures(a.manifest):
            if not compile_check_modules_supplied(e):
                continue
            if coords is not None and not compile_check_in_coords(e, coords):
                continue
            rows.append({**e, "platform": compile_check_platform(e)})
        rows = [
            e for e in rows
            if (not a.id or e.get("id") == a.id) and (not a.builder or e.get("builder") == a.builder)
        ]
        tokens = sorted({e["platform"] for e in rows})
        for name in platform_sources(tokens, Path(a.manifest).resolve().parent.parent):
            sys.stdout.write(f"{name}\n")
        return

    if a.command == "list-platforms":
        # Issue 0406. Every platform naming at least one buildable row, from
        # both the single-node and workspace tables. Compile-check rows carry
        # no platform.
        platforms = set()
        for e in load(a.manifest):
            if e.get("platform"):
                platforms.add(e["platform"])
        for e in load_workspace_fixtures(a.manifest):
            if e.get("platform"):
                platforms.add(e["platform"])
        for name in sorted(platforms):
            sys.stdout.write(f"{name}\n")
        return

    if a.command == "west-overrides":
        # Both tables: a zephyr workspace row is a west row too (see
        # `west-leaves`), and phase-531 W6's boot-report row carries one.
        for e in west_rows(a.manifest):
            for knob, value in west_overrides(e):
                sys.stdout.write(f"{west_id(e)}{SEP}{knob}={value}\n")
        return

    if a.command == "west-leaf-id":
        # Issue 2835 — the leaf id (`west_id`, field 8 of a `west-leaves`
        # record) of the west row whose manifest id is `--id`, so the Zephyr
        # leaf emitter can honour `NROS_FIXTURE_ID`. The record carries the
        # leaf id and never the row id, and it is 16 fields wide with many
        # readers, so the mapping is its own command, not a 17th field. Exit 1,
        # printing nothing, when no `builder = "west"` row and no Zephyr
        # `[[workspace_fixture]]` has that id.
        rows = [e for e in load(a.manifest) if e.get("builder") == "west"]
        rows += [e for e in load_workspace_fixtures(a.manifest)
                 if e.get("platform") in ZEPHYR_WEST_PLATFORMS]
        hits = [west_id(e) for e in rows if e.get("id") == a.id]
        if not hits:
            sys.exit(1)
        sys.stdout.write(f"{hits[0]}\n")
        return

    if a.command == "west-witness-dirs":
        seen = []
        for e in load_workspace_fixtures(a.manifest):
            d = e.get("dir", "").rstrip("/")
            if (e.get("platform") in ZEPHYR_WEST_PLATFORMS and d
                    and not d.startswith("examples/workspaces/") and d not in seen):
                seen.append(d)
        for d in seen:
            sys.stdout.write(f"{d}\n")
        return

    if a.command == "west-leaf-fields":
        # The `west-leaves` column names, one per line: the layout the shell
        # and Rust readers compare their own column lists with.
        import west_leaf_fields as _wlf

        sys.stdout.write("".join(f"{n}\n" for n in _wlf.FIELDS))
        return

    if a.command == "west-leaf-lines":
        for e in west_leaf_records(a.manifest):
            sys.stdout.write(SEP.join((west_build_name(e), ",".join(west_leaf_board_lines(e)))) + "\n")
        return

    if a.command == "west-leaves":
        # phase-350 W1 — one record per `builder = "west"` row, in manifest
        # order, carrying what the emitter needs to build the leaf:
        #
        #   <board>\x1f<lang>\x1f<lang_tag>\x1f<rmw>\x1f<role>\x1f<dir>
        #   \x1f<build_name>\x1f<id>\x1f<zenoh_locator>\x1f<xrce_port>
        #   \x1f<cyclone_domain>\x1f<conf_files>\x1f<reserved>\x1f<ws_dir>
        #   \x1f<nros_image>\x1f<coord>
        #
        # IDENTITY only. The isolation triple (locator / xrce port / cyclone
        # domain) is emitted EMPTY for the six role leaves, because those derive
        # from the allocator offsets and that formula keeps its one home in
        # `zephyr-fixture-leaves.sh` beside `nros_tests::alloc`'s mirror --
        # exporting a computed port here would make the manifest a second
        # spelling of the allocator, which is the defect this phase removes.
        # The other leaves already held literals in the script, so their rows
        # carry the same literal and the emitter uses it verbatim.
        #
        # `conf_files` is the RELATIVE overlay list only; the absolute NSOS /
        # board tail is a host path the script appends.
        # BOTH coordinate-bearing tables. The 12 workspace ENTRY leaves are
        # Workspace cells (`fixture_rows_all_modeled_by_matrix` rejects them as
        # plain rows), so they live in `[[workspace_fixture]]` — but the west
        # lane builds them exactly like every other leaf, from the entry app dir
        # `<dir>/src/<entry>`, the same path `validate-workspaces` checks. A
        # zephyr workspace row IS a west row; that table has no `builder` key to
        # say so, so the platform is the discriminator.
        west_records = west_leaf_records(a.manifest)

        for e in west_records:
            if a.platform and e.get("platform") != a.platform:
                continue
            # phase-350 W1.b — lane narrowing, through `row_coord` like every
            # other lane-scoped build. This is the whole point of the rows: the
            # zephyr lane could previously only be taken or left as a MODULE, so
            # `lane=tier2` -- which needs two zephyr coordinates -- built all 70
            # leaves and serial-added ~40 min to the sweep (issue 0509).
            if a.coords_from and not row_in_coords(e, _coords_for(a.coords_from)):
                continue
            if a.line and a.line not in west_leaf_board_lines(e):
                continue
            # The isolation triple is emitted when the row AUTHORED one, not
            # when the role happens to be a role leaf: the mps2 witness leaves
            # ARE `talker`s, yet their locator (`tcp/10.0.2.2:106xx`) is a
            # literal the native_sim formula cannot produce -- it is a different
            # board's allocator slot, on the SLIRP host address. Keying this on
            # the role dropped it and would have silently rebuilt those three
            # leaves against the wrong router.
            authored = (
                e.get("west_zenoh_locator"),
                e.get("west_xrce_agent_port"),
                e.get("west_cyclone_domain"),
            )
            # The leaf's rmw LABEL, which is not always its coordinate: the
            # logging-smoke leaf omits `rmw` (so it coordinates at the `zenoh`
            # default, like every other rmw-less row) but the emitter has always
            # spelled its record `default`, and this rewire must not change a
            # single emitted byte.
            rmw_label = e.get("rmw") or "default"
            record = (
                    (
                        str(e.get("board", "")),
                        str(e.get("lang", "")),
                        west_lang_tag(e),
                        rmw_label,
                        west_role(e),
                        str(e.get("dir", "")),
                        west_build_name(e),
                        west_id(e),
                        *(str(v or "") for v in authored),
                        ";".join(e.get("conf_files", []) + west_leaf_image(e)[1]),
                        # (issue 0549 — a `west_bare` field rode here, blanking
                        # a leaf's cmake defs and staleness signature. Exactly
                        # one row used it, and that row turned out to be a
                        # vestigial duplicate; the field went with the fix. The
                        # trailing position is kept EMPTY rather than removed so
                        # the record width does not change under readers.)
                        #
                        # phase-481 W3 -- the slot now carries the leaf IMAGE a
                        # single-package row selects (`west_image`), which the
                        # leaves script passes as `-DNROS_IMAGE`. Empty for every
                        # other row, so their records are byte-identical.
                        west_leaf_image(e)[0],
                        # phase-383 W9.b — the retarget columns. EMPTY on every
                        # unmigrated row, which is how the emitter tells "build
                        # this leaf with `west build`" from "build it with
                        # `nros build <bringup>:<image>`". `ws_dir` is the
                        # workspace `nros build` is addressed from; the image is
                        # QUALIFIED here for the same reason
                        # `workspace-fixtures-build.sh` qualifies it — one image
                        # id can be declared by two bringups of one workspace.
                        str(e.get("ws_dir", "")),
                        (
                            f"{Path(e['bringup']).name}:{e['image']}"
                            if e.get("image") and e.get("bringup")
                            else ""
                        ),
                        # issue 1016 — the leaf's COORDINATE, from `row_coord`,
                        # the same function `--coords-from` filters this record
                        # on three lines above.
                        #
                        # It is emitted rather than left to the reader because
                        # the reader was deriving it: `fixtures::lane::
                        # west_leaves` rebuilt the triple from `board` and the
                        # rmw LABEL with its own two special cases
                        # (`mps2_an385` -> `zephyr-cortex-m`, `default` ->
                        # `zenoh`). Two derivations of one coordinate is the
                        # defect `row_coord` exists to remove, and here the two
                        # sides are the BUILD's skip predicate and the RUN's --
                        # so a disagreement is a leaf the lane omits and the run
                        # demands, which is issue 0828's shape for this table.
                        # They agreed when measured; nothing made them.
                        ",".join(row_coord(e)),
                        # A BUILD-ONLY leaf (a derived board example): it takes
                        # no isolation values and bakes the image's own default,
                        # which is what a user who copies the example builds. No
                        # test may run it: the run side refuses one
                        # (`nros_tests::fixtures::lane`), so a shared default
                        # router can never reach a runtime cell.
                        "1" if e.get("west_build_only") else "",
                    )
            )
            # The layout is `west_leaf_fields.FIELDS`, which every reader
            # takes its columns from; a record that disagrees is a bug HERE.
            import west_leaf_fields as _wlf

            if len(record) != len(_wlf.FIELDS):
                sys.exit(
                    f"fixtures-manifest: west-leaves record has {len(record)} columns, "
                    f"scripts/lib/west_leaf_fields.py has {len(_wlf.FIELDS)}"
                )
            sys.stdout.write(SEP.join(record) + "\n")
        return

    if a.command == "coords":
        # Issue 0482. One
        # `<kind>\x1f<platform>\x1f<lang>\x1f<rmw>\x1f<dir>\x1f<id>\x1f<artifact_root>\x1f<builder>\x1f<serves>`
        # line per BUILDABLE row of both coordinate-bearing tables, with the
        # coordinate resolved by `row_coord` — the same function the lane filter
        # uses. `skip_build` rows are omitted for the same reason
        # `matches_filters` omits them: a row nothing builds occupies no
        # coordinate.
        #
        # `dir` rides along so a consumer can NAME the offending row instead of
        # printing a bare triple; the coverage gate's failure messages were
        # unreadable without it.
        #
        # phase-340 W3 — `id` and `artifact_root` ride along so a consumer can
        # go the OTHER way: from a resolved fixture artifact back to the row
        # that produced it, and hence to its coordinate. That is what lets a
        # coordinate-scoped test RUN skip exactly the rows its lane's BUILD
        # omitted, deciding both from this one table with this one `row_coord`.
        #
        # phase-350 W1 — `builder` rides along for the same reason: not every row
        # is narrowed by the same lane. The zephyr west rows are selected
        # module-level today, not by coordinate, so the run-side predicate must
        # be able to tell them apart from a cargo/cmake row it CAN skip. Without
        # this field the consumer would have to re-derive the builder from
        # `lang`, which is the proxy phase-344 W2 already found wrong.
        #
        # Issue 2139 — `serves` rides along so the run side's lane predicate is
        # this file's `row_in_coords`, not just `row_coord`: the coordinates the
        # row is a peer for, `;`-separated, each `platform,lang,rmw`. Empty for
        # almost every row.
        fixture_rows = load(a.manifest)
        workspace_rows = load_workspace_fixtures(a.manifest)
        warn_unknown_build_dirs(workspace_rows)
        for kind, rows in (
            ("fixture", fixture_rows),
            ("workspace_fixture", workspace_rows),
        ):
            for e in rows:
                if e.get("skip_build"):
                    continue
                platform, lang, rmw = row_coord(e)
                sys.stdout.write(
                    SEP.join(
                        (
                            kind,
                            str(platform or ""),
                            str(lang or ""),
                            str(rmw or ""),
                            str(e.get("dir", e.get("id", ""))),
                            str(e.get("id", "")),
                            row_artifact_root(e),
                            row_builder(e),
                            ";".join(",".join(c) for c in row_serves(e)),
                        )
                    )
                    + "\n"
                )
        return

    if a.command == "lane-dirs":
        # phase-535 W10 (issue 2475 defect 4). One repo-relative dir per line:
        # every row the lane's fixture BUILD can reach, so `_codegen` can scope
        # `regenerate-bindings.sh` to the codegen units those rows live in
        # (`scripts/build/codegen-scope.py`).
        #
        # The selection is `matches_filters` itself, the predicate the build
        # uses, so the two cannot disagree. It errs WIDE on purpose, since a
        # unit generated for nothing costs a few seconds and a missing one
        # fails a build:
        #   * both builder families (cargo/cmake AND west), whatever modules
        #     the shard fans out to;
        #   * a row the run cannot skip (issue 0828's shared roots) is kept,
        #     exactly as `--coords-from` keeps it;
        #   * every compile-check row `build-compile-check-fixtures` builds
        #     for the lane: all of them, less those whose stated `platform`
        #     the lane does not hold (issue 2510, the same predicate).
        # With no `--coords-from` there is no narrowing to do, and the caller
        # generates everything; this subcommand refuses rather than print the
        # whole tree under a name that suggests a scope.
        if not a.coords_from:
            sys.stderr.write("lane-dirs: needs --coords-from <file>\n")
            sys.exit(2)
        dirs = set()
        for kind, rows in (
            ("fixture", load(a.manifest)),
            ("workspace_fixture", load_workspace_fixtures(a.manifest)),
        ):
            for builder in (None, "west"):
                a.builder = builder
                for e in rows:
                    if matches_filters(e, a, all_entries=rows, kind=kind) and e.get("dir"):
                        dirs.add(e["dir"].rstrip("/"))
        a.builder = None
        lane = _coords_for(a.coords_from)
        for e in load_compile_check_fixtures(a.manifest):
            if (
                not e.get("skip_build")
                and e.get("dir")
                and compile_check_in_coords(e, lane)
                and compile_check_modules_supplied(e)
            ):
                dirs.add(e["dir"].rstrip("/"))
        for d in sorted(dirs):
            sys.stdout.write(d + "\n")
        return

    if a.command == "fixture-groups":
        # phase-340 B2. One
        # `<artifact_root>\x1f<platform>\x1f<group_slug>\x1f<eligible 0|1>`
        # line per buildable CARGO `[[fixture]]` row: where the row's artifacts
        # would land if nothing were shared (`row_artifact_root`, the same
        # function `coords` exports and the test resolver already inverts), and
        # the group the fixture BUILD actually redirects it into.
        #
        # This is the join the Rust fixture resolver cannot make for itself.
        # `build_example("linux/rust/talker", …)` and
        # `build_example_rmw(…, Rmw::Zenoh)` distinguish variants ONLY by the
        # authored dir string (`target/` vs `target-zenoh/`) — which is exactly
        # the string a group strips — so the variant has to come from the
        # manifest ROW. And the slug itself is a `cksum` owned by
        # `fixtures-target-dir.sh`, so Rust must not re-derive it either.
        # Manifest row + shell key, joined once, here.
        #
        # Deliberately NOT filtered by --platform/--lang, like `coords`: a
        # filtered table would make some rows silently un-redirectable, and the
        # resolver would look in the leaf dir the build no longer writes to.
        #
        # cmake rows are excluded (`is_cargo_row`) because `fixtures-build.sh`
        # only routes the cargo path through `nros_fixture_target_dir_flag`.
        rows = [
            e for e in load(a.manifest) if not e.get("skip_build") and is_cargo_row(e)
        ]
        derived = shell_group_batch(
            (e.get("platform", ""), cargo_args(e), env_str(e)) for e in rows
        )
        for e, (slug, eligible) in zip(rows, derived):
            sys.stdout.write(
                SEP.join(
                    (
                        row_artifact_root(e),
                        str(e.get("platform", "")),
                        slug,
                        "1" if eligible else "0",
                    )
                    + row_selector(e)
                    # issue 0517 step 1 — the row's COORDINATE, so a resolver
                    # that already selected the row can ask the lane about it
                    # directly instead of handing back a path for
                    # `attribute_path` to re-derive the row from. `row_coord` is
                    # still the single computation; this only carries it.
                    + row_coord(e)
                )
                + "\n"
            )
        return

    if a.command == "validate-fixtures":
        try:
            count = validate_fixtures(load(a.manifest))
        except ValueError as exc:
            sys.stderr.write(f"fixtures-manifest.py: {exc}\n")
            sys.exit(1)
        sys.stdout.write(f"validated {count} fixture row(s)\n")
        return

    if a.command == "row":
        # One row, as every reader must see it: the authored `[[fixture]]`,
        # `[[workspace_fixture]]` and `[[compile_check_fixture]]` rows plus the
        # rows DERIVED from the board packages (board examples), with derived
        # fields (a generated cmake image's `build_subdir`) filled in. JSON
        # `{"kind": ..., "row": {...}}`; no output when no row has the id.
        # A reader that parses fixtures.toml itself sees neither the derived
        # rows nor the derived fields (check-fixture-row-readers). With no
        # `--id`, every row (a plain `[[fixture]]` row may have no id), one
        # JSON line each, so a reader can load them once per process.
        for kind, rows in (
            ("fixture", load(a.manifest)),
            ("workspace_fixture", load_workspace_fixtures(a.manifest)),
            ("compile_check_fixture", load_compile_check_fixtures(a.manifest)),
        ):
            for e in rows:
                if a.id and e.get("id") != a.id:
                    continue
                sys.stdout.write(json.dumps({"kind": kind, "row": e}, default=str) + "\n")
                if a.id:
                    return
        return

    if a.command == "describe-id":
        # Issue 0406. Prints one `kind<SEP>platform<SEP>lang<SEP>rmw` line per
        # row carrying this id, across every kind, IGNORING --platform/--lang
        # (the caller already knows those did not match; what it needs is where
        # the id actually lives). No output = the id exists nowhere.
        #
        # Issue 0482 — the triple is the row's resolved COORDINATE (`row_coord`),
        # not its raw keys. This exists to explain why a filter did not match,
        # and a diagnostic that reports a different coordinate from the filter it
        # is explaining is this very bug in miniature: an rmw-less row would say
        # `rmw=` while the filter sees `zenoh`.
        if not a.id:
            sys.stderr.write("fixtures-manifest.py: describe-id needs --id\n")
            sys.exit(2)
        for kind, rows in (
            ("fixture", load(a.manifest)),
            ("workspace_fixture", load_workspace_fixtures(a.manifest)),
        ):
            for e in rows:
                if e.get("id") != a.id:
                    continue
                platform, lang, rmw = row_coord(e)
                sys.stdout.write(
                    SEP.join(
                        (
                            kind,
                            str(platform or ""),
                            str(lang or ""),
                            str(rmw or ""),
                        )
                    )
                    + "\n"
                )
        for e in load_compile_check_fixtures(a.manifest):
            if e.get("id") == a.id:
                sys.stdout.write(
                    SEP.join(
                        ("compile_check_fixture", "", "", str(e.get("builder", "")))
                    )
                    + "\n"
                )
        return

    if a.command == "compile-check-modules":
        # Issue 2811 -- `<id>\t<name>[,<name>...]\t<fragment>` per
        # compile-check row that names `zephyr_modules`: the rows a module job
        # builds, what it must fetch for each, and the board's downstream west
        # fragment the revisions come from ("" when the board ships none).
        # Every such row, whatever this run supplies.
        for e in load_compile_check_fixtures(a.manifest):
            if e.get("zephyr_modules"):
                frag = board_west_fragment(str(e.get("west_board", "")))
                sys.stdout.write(f"{e['id']}\t{','.join(e['zephyr_modules'])}\t{frag}\n")
        return

    if a.command == "compile-check-platforms":
        # Issue 2548 — `<id>\t<platform>` per compile-check row, by
        # `compile_check_platform`. The test resolver reads this instead of
        # re-deriving the rule, so there is one computation, as `coords` is
        # for a fixture row's coordinate.
        # Issue 2811 -- a row whose job modules this run does not supply is
        # in no lane, so the run side reads it in none either.
        for e in load_compile_check_fixtures(a.manifest):
            if not compile_check_modules_supplied(e):
                continue
            sys.stdout.write(f"{e['id']}\t{compile_check_platform(e)}\n")
        return

    if a.command in ("list-compile-checks", "validate-compile-checks"):
        entries = []
        for e in load_compile_check_fixtures(a.manifest):
            if a.id and e.get("id") != a.id:
                continue
            if a.builder and e.get("builder") != a.builder:
                continue
            # issue 1777 — `--rmw` selects the west rows whose DERIVED RMW is
            # that backend (`west_compile_check_rmw`); a non-west row has no
            # RMW to match and is never selected by it.
            if a.rmw and west_compile_check_rmw(e) != a.rmw:
                continue
            # Issue 2811 -- a row whose job modules this run does not supply
            # is in no lane (`compile_check_modules_supplied`).
            if a.command == "list-compile-checks" and not compile_check_modules_supplied(e):
                continue
            # Issue 2510 — a row stating a platform is built only by a lane
            # that holds that platform. A row stating none stays in every lane.
            if (
                a.command == "list-compile-checks"
                and a.coords_from
                and not compile_check_in_coords(e, _coords_for(a.coords_from))
            ):
                continue
            entries.append(e)

        if a.command == "validate-compile-checks":
            try:
                # Validate the WHOLE table, not the filtered view — a filter must
                # never hide a malformed row.
                count = validate_compile_check_fixtures(
                    load_compile_check_fixtures(a.manifest)
                )
            except ValueError as exc:
                sys.stderr.write(f"fixtures-manifest.py: {exc}\n")
                sys.exit(1)
            sys.stdout.write(f"validated {count} compile-check fixture(s)\n")
            return

        for e in entries:
            sys.stdout.write(f"{compile_check_record(e)}\n")
        return

    if a.command == "census-images":
        # Issue 1419 -- one line per (workspace dir, qualified image) whose
        # build checks a census with `nros dev image entity-census check
        # --require-fresh`: a workspace row that names an `image` and is not a
        # host row (`linux` is the census PRODUCER's own platform). Every
        # language: since issue 1419, `nros build` stage 4 asks for the census
        # of a cross CARGO image and of a Rust WEST image
        # (`rust_cargo_application()`, which no configure check reaches), and a
        # Rust host entry produces one. Whether the image's model has a contract at all is
        # `nros dev image entity-census take`'s question, not this table's: it answers
        # "nothing to reconcile" for the rest, and one rule for that lives in
        # the CLI. Deduplicated, in manifest order.
        seen = set()
        ws_rows = load_workspace_fixtures(a.manifest)
        for e in ws_rows:
            if not matches_filters(e, a, all_entries=ws_rows, kind="workspace_fixture"):
                continue
            if not e.get("image") or e.get("platform") == "linux":
                continue
            bringup = Path(e.get("bringup", "")).name
            key = (e["dir"], f"{bringup}:{e['image']}")
            if key in seen:
                continue
            seen.add(key)
            sys.stdout.write(f"{key[0]}\t{key[1]}\n")
        # Issue 2911 -- and every compile-check row whose configure runs `nros
        # build <bringup>:<image>` (`compile_check_nros_image`, the predicate
        # the west builder runs it on). Such a configure reads the census of
        # an owned entry the image builds and REFUSES without it; `take`
        # answers "nothing to take" for an image that needs none. Narrowed by
        # the same rules `list-compile-checks` applies (platform by
        # `compile_check_platform`, lane by `compile_check_in_coords`, job
        # modules supplied), so the pre-pass covers exactly the rows the lane
        # builds. A row states no `lang`, so `--lang` (a workspace narrowing)
        # leaves them out.
        for e in load_compile_check_fixtures(a.manifest):
            image = compile_check_nros_image(e)
            if not image or e.get("skip_build"):
                continue
            if a.platform and compile_check_platform(e) != a.platform:
                continue
            if a.lang or (a.id and e.get("id") != a.id):
                continue
            if a.rmw and west_compile_check_rmw(e) != a.rmw:
                continue
            if not compile_check_modules_supplied(e):
                continue
            if a.coords_from and not compile_check_in_coords(e, _coords_for(a.coords_from)):
                continue
            key = (e["dir"], image)
            if key in seen:
                continue
            seen.add(key)
            sys.stdout.write(f"{key[0]}\t{key[1]}\n")
        return

    if a.command == "census-leaves":
        # Issue 1556 -- one line per `[[fixture]]` C/C++ leaf dir that may be
        # counted by its census: such a leaf's configure reads the census
        # (`sizing-descriptor --from-leaf`) and REFUSES without a fresh one, so
        # the build takes it first (`nros dev image entity-census take --leaf`).
        # RFC-0120 D4 made the census the DEFAULT for a C/C++ cross leaf, and
        # which leaves it reaches is the CLI's one rule, not a word grepped
        # here: `take --leaf` decides, and does nothing for the rest.
        # Deduplicated, in manifest order.
        #
        # Issue 2390 -- `west` rows too. `matches_filters` keeps them out of
        # every list unless the caller asks with `--builder west` (phase-350
        # W1: a cargo/cmake consumer must never be handed one), but a west
        # leaf's configure reads its census exactly like a cmake leaf's, and
        # once the pre-pass has run (`NROS_CENSUS_PREPASS=done`) nothing else
        # takes it. Leaving them out made every Zephyr C/C++ leaf refuse at
        # configure on a fresh tree. A leaf's census does not depend on which
        # builder builds the row, so both kinds are asked for here.
        west_args = argparse.Namespace(**{**vars(a), "builder": "west"})
        seen = set()
        fixture_rows = load(a.manifest)
        for e in fixture_rows:
            if not (
                matches_filters(e, a, all_entries=fixture_rows)
                or matches_filters(e, west_args, all_entries=fixture_rows)
            ):
                continue
            d = e.get("dir", "")
            if not d or d in seen or is_cargo_row(e):
                continue
            if leaf_may_take_census(Path(a.manifest).resolve().parents[1] / d):
                seen.add(d)
                sys.stdout.write(f"{d}\n")
        return

    if a.command in ("list-workspaces", "validate-workspaces"):
        entries = []
        ws_rows = load_workspace_fixtures(a.manifest)
        for e in ws_rows:
            if not matches_filters(e, a, all_entries=ws_rows, kind="workspace_fixture"):
                continue
            if a.for_probe and e.get("skip_probe"):
                continue
            entries.append(e)

        if a.command == "validate-workspaces":
            try:
                count = validate_workspace_fixtures(entries)
            except ValueError as exc:
                sys.stderr.write(f"fixtures-manifest.py: {exc}\n")
                sys.exit(1)
            sys.stdout.write(f"validated {count} workspace fixture(s)\n")
            return

        for e in entries:
            sys.stdout.write(f"{workspace_record(e)}\n")
        return

    fixture_rows = load(a.manifest)
    for e in fixture_rows:
        if not matches_filters(e, a, for_probe=a.for_probe, all_entries=fixture_rows):
            continue
        if not is_cargo_row(e):
            # cmake record: <dir>\x1f<build-subdir>\x1f<cmake -D defs>\x1f<target>
            # `cmake_build_subdir` is shared with `row_artifact_root`, so where
            # the build WRITES and where the resolver's attribution LOOKS are
            # one expression (phase-340 W3).
            sub = cmake_build_subdir(e)
            sys.stdout.write(
                f"{e['dir']}{SEP}{sub}{SEP}{cmake_defs(e)}{SEP}{e.get('target', '')}\n"
            )
        else:
            # cargo record: <dir>\x1f<env>\x1f<cargo-args>
            # With --with-platform: <platform>\x1f<dir>\x1f<env>\x1f<cargo-args>
            prefix = f"{e.get('platform', '')}{SEP}" if a.with_platform else ""
            sys.stdout.write(
                f"{prefix}{e['dir']}{SEP}{env_str(e)}{SEP}{cargo_args(e)}\n"
            )


if __name__ == "__main__":
    main()
