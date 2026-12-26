#!/usr/bin/env python3
"""issue 1581 — every embedded cargo IMAGE row bakes a locator its board READS.

A Rust image built from a `[[workspace_fixture]]` row with `image = "<id>"` gets
its connect locator from one of two carriers:

  * the bringup's `system.toml` — `[image.<id>] locator` over `[image_defaults]`
    over `[system]` (the overlay `nros_orchestration_ir::leaf_system` resolves
    and `nros::main!` bakes into the `DeployOverlay` / `NROS_BOOT_CONFIG`).
    A board applies it only if its crates SAY so — `BaseConfig::apply_overlay`
    or a read of `deploy.locator` — and the gate VERIFIES that too (issue
    1836: the NuttX board never did, and rule 1 counted the carrier anyway).
  * the row's `env = { NROS_ENTRY_LOCATOR = … }`, compiled in through
    `option_env!("NROS_ENTRY_LOCATOR")` — but only by a board crate that SAYS
    `option_env!("NROS_ENTRY_LOCATOR")`. On any other board the value reaches nothing.

When neither reaches the board, the image dials the board's compiled-in default
(`tcp/192.0.3.1:7447` on threadx-linux; the board's own gateway, `10.0.2.2`, on
the FreeRTOS QEMU boards since phase-484 W4b-2) while the test's router
listens on `alloc::port_of(...)`, and every cell fails `Executor::open:
ConnectionFailed` before any code under test runs. That is issue 1581: phase-383
W9 / W10.a deleted the hand-written entry packages whose
`[package.metadata.nros.deploy.<board>] locator` carried the value, and four
images silently fell back to the default — one of them while its row kept an
`NROS_ENTRY_LOCATOR` env that looked like a bake and was dead on that board.

THE RULES, per in-scope row (a cargo `workspace_fixture` row with an `image`,
not linux — the host reads its locator from the runtime env — and not a west or
cmake build, which carry `west_zenoh_locator` / `NROS_ENTRY_LOCATOR` and are
policed by `check-entry-locator-ssot`):

  1. at least one carrier the board reads states a locator;
  2. a row `NROS_ENTRY_LOCATOR` on a board that does not read it is REFUSED — dead
     config that reads as a bake is how 1581 hid;
  3. when both carriers state one they must agree;
  4. and they must not state the SAME one (phase-484 W4e): the board applies
     the image's locator OVER the default the env feeds (its deploy-overlay
     merge), so an equal row value is a second home that can only drift.
     State it once, in `system.toml`.
  5. (issue 1865) a `just` recipe that starts a router AND runs a fixture
     row's artifact takes the router's port from the image —
     `scripts/lib/image_locator.py`, the same `system.toml` the build bakes —
     never from a literal, and the row it runs is not a NO_ROUTER row. The
     recipe is the router half of the pair rule 1 checks the image half of:
     `test-rtic-main-e2e` listened on 10200 while its image baked the board
     default 7450, and the row was exempted as router-less by a reason that
     named a test which never ran it.

  6. (issue 2941) an image whose board runs as a HOST PROCESS (a Zephyr
     board whose west board is `native_sim`) states no QEMU user-mode
     address (`10.0.2.2`). A native_sim image reaches the host's own network
     stack through NSOS, so the router is at 127.0.0.1; `10.0.2.2` is QEMU
     slirp's name for the host and reaches nothing there. Seven images stated
     it, and the fixtures' command-line locator define hid all seven until it
     went missing. Unlike rules 1-4 this reads EVERY tracked `system.toml`
     image, not only fixture rows: a user copies an example, not a row.

  7. (GitHub #6895) an image that dials the slirp host (`tcp/10.0.2.2`)
     and runs zenoh states a non-zero connect budget: its own
     `[image.<id>.knobs.zenoh] connect_timeout_ms`, `[image_defaults]`'s, or
     its board's `[board_config."<board>"] connect_timeout_ms`, or sets
     `connect_forever`. The default is ONE attempt, and slirp drops a
     handshake frame under host load, so the image exits before it ever
     reaches the router. Like rule 6 it reads every tracked `system.toml`
     image under `examples/` and `packages/`, leaves included: what a user
     copies, and the test images whose cells flaked on it.

Scope (phase-484 W4e): a single-package cargo LEAF row — no `image`, a
`system.toml` beside its `Cargo.toml` declaring its one image — is an image row
too; `nros::main!` reads its `system.toml` exactly as a bringup's. Rows that
dial no router on purpose are listed in `NO_ROUTER` with why. A row whose RMW
has no wire (its descriptor states `[rmw.facts] wire = false`, as `local`
does) dials nothing either; that is read from the descriptor, never listed
(GitHub #7695).

"Which boards read the env" is a CLAIM in `READS_ENV`, and the gate VERIFIES it
against the board crates' sources in both directions, so the table cannot drift
toward OK: a board listed as reading it whose crates never say
`option_env!("NROS_ENTRY_LOCATOR")` fails, and so does one listed as not reading it
whose crates do. A platform the table does not classify fails, so a new board
family is ruled on rather than waved through.

"Every board applies the image's locator" is verified the same way, one
direction: each family's crates must apply the deploy overlay
(`OVERLAY_APPLY`), unless `OVERLAY_ELSEWHERE` says how the image's locator
reaches that board instead. Rule 1 trusts that carrier, so it must not be a
claim nobody checks — it was, for NuttX, from phase-484 W4e until issue 1836:
seven fixture rows lost their env copy and every NuttX Rust image dialled the
empty locator.

This gate does not check the PORT against `alloc::port_of`: a manifest row
carries no workload, so the cell is not derivable here. The fixture resolvers
that know their cell assert that half
(`nros_tests::fixtures::baked_locator::assert_row_dials_port`). For the pair
images of RFC-0122 D1 (`{pubsub,service,action}_bringup`) the cell IS
derivable from the image id, and `nros_tests::fixtures::workspace_image`'s
`pair_image_rows_dial_their_allocator_port` checks every such row statically.

Usage::

    check-image-locator-bake.py              # the gate
    check-image-locator-bake.py --audit      # print every in-scope row
    check-image-locator-bake.py --self-test  # negative controls only
"""

import os
import re
import subprocess
import sys

try:
    import tomllib
except ImportError:  # Python < 3.11
    import tomli as tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
import system_toml  # noqa: E402  issue 2587, the one system.toml reader
from pathlib import Path  # noqa: E402
from check_just_sources import just_sources  # noqa: E402
from image_locator import leaf_image_id, stated_locator  # noqa: E402
MANIFEST = "examples/fixtures.toml"
ENV_READ = re.compile(r'option_env!\(\s*"NROS_ENTRY_LOCATOR"\s*\)')
# issue 1836 — what "this board applies the image's `system.toml` locator" looks
# like in source: the shared merge, or a direct read of the overlay's field.
OVERLAY_APPLY = re.compile(r'\.apply_overlay\(|\b(?:deploy|overlay)\.locator\b')

# platform token -> (reads NROS_ENTRY_LOCATOR at build time?, board crates that decide it)
READS_ENV = {
    "freertos": (
        False,
        ["packages/boards/nros-board-freertos", "packages/boards/nros-board-mps2-an385-freertos"],
    ),
    # phase-581 W18 — the POSIX simulator's Rust road. A host process: the
    # baked locator comes from the deploy overlay, and the run-time
    # `NROS_LOCATOR` rung (nros-env) is the override, as on threadx-linux.
    "freertos-posix": (False, ["packages/boards/nros-board-freertos-posix"]),
    "threadx-linux": (
        False,
        ["packages/boards/nros-board-threadx-linux", "packages/boards/nros-board-threadx"],
    ),
    # issue 1836 — the board overlay owns the connect default (the family
    # driver `nros-board-nuttx` receives the merged pair and reads no env).
    "nuttx": (True, ["packages/boards/nros-board-nuttx-qemu"]),
    "nuttx-riscv": (True, ["packages/boards/nros-board-nuttx-qemu"]),
    # phase-484 W4e — reached once leaf rows came into scope.
    "baremetal": (True, ["packages/boards/nros-board-mps2-an385"]),
    "threadx-riscv64": (
        False,
        ["packages/boards/nros-board-threadx-qemu-riscv64", "packages/boards/nros-board-threadx"],
    ),
    # Zephyr's Rust lane bakes the Kconfig locator through `nros`'s own
    # `option_env!` (`Context::baked`, fed by `nros_zephyr_build`), and a test
    # may override it at run time (`-testargs --nros-locator`).
    "zephyr": (True, ["packages/api/nros"]),
}


# Families whose image locator reaches the board by a road other than the
# `DeployOverlay`, with how. Every other family's crates must apply the overlay.
OVERLAY_ELSEWHERE = {
    "zephyr": (
        "the image's locator is a Kconfig value the entry's build renders from "
        "system.toml, read through `nros::Context::baked`, not a DeployOverlay"
    ),
}


# Rows that dial NO router on purpose, by `dir`, with why. Rule 1 does not
# apply to them; nothing else is relaxed.
NO_ROUTER = {
    # Issue 1865 — `rtic-run-plan-e2e` sat here as "the same test" for months.
    # `baremetal_run_plan_runtime.rs` runs only the non-RTIC image below; the
    # RTIC one's consumer is `just qemu test-rtic-main-e2e`, which starts a
    # router — so it states a locator now, and rule 5 refuses the exemption
    # for any row a router recipe runs.
    "packages/testing/nros-tests/bins/qemu-baremetal-main-e2e": (
        "baremetal_run_plan_runtime.rs runs it with no zenohd and asserts the board "
        "reaches Executor::open and reports ConnectionFailed — no router by design"
    ),
    # Issue 1305 — single-package leaves since they moved onto their selection
    # package (a `system.toml` naming the board), but with a hand-written `main`
    # that never reaches `nros::main!`'s bake: an image `locator` would be read
    # by nothing.
    "packages/testing/nros-tests/bins/logging-smoke-freertos-mps2": (
        "no-session `run_bare` smoke — opens no Executor and dials nothing"
    ),
    "packages/testing/nros-tests/bins/logging-smoke-nuttx-qemu-arm": (
        "no-session logging smoke — opens no Executor and dials nothing"
    ),
    "packages/testing/nros-tests/bins/logging-smoke-threadx-linux": (
        "no-session `run_bare` smoke — opens no Executor and dials nothing"
    ),
    "packages/testing/nros-tests/bins/logging-smoke-threadx-riscv64": (
        "no-session `run_bare` smoke — opens no Executor and dials nothing"
    ),
    # Issue 1906 — the condvar contract images call the platform ABI only.
    "packages/testing/nros-tests/bins/condvar-contract-freertos-mps2": (
        "no-session `run_bare` contract check — opens no Executor and dials nothing"
    ),
    "packages/testing/nros-tests/bins/condvar-contract-threadx-linux": (
        "no-session `run_bare` contract check — opens no Executor and dials nothing"
    ),
    # Issue 2745 — the hosted ThreadX interrupt-wake image drives the platform
    # wake object from the port's timer interrupt.
    "packages/testing/nros-tests/bins/isr-wake-threadx-linux": (
        "no-session `run_bare` interrupt-wake check — opens no Executor and dials nothing"
    ),
    # Issue 2507 — the FreeRTOS task stack guard image overflows a task on purpose.
    "packages/testing/nros-tests/bins/stack-guard-freertos-mps2": (
        "no-session `run_bare` stack guard check — opens no Executor and dials nothing"
    ),
    # phase-578 W2 -- the fault report image faults on purpose.
    "packages/testing/nros-tests/bins/fault-report-freertos-mps2": (
        "no-session `run_bare` fault report check — opens no Executor and dials nothing"
    ),
    # Issue 2732 -- spawns one task the byte pool must refuse, then stops.
    "packages/testing/nros-tests/bins/sched-task-pool-refusal-threadx-linux": (
        "no-session `run_bare` byte-pool refusal check — opens no Executor and dials nothing"
    ),
    "packages/testing/nros-tests/bins/pool-exhaustion-threadx-linux": (
        "takes the one pool slot raw, then asserts the second `Context::new` is "
        "refused `Full` before it dials — no router by design"
    ),
    "packages/testing/nros-bench/large-msg-baremetal": (
        "hand-written `#[entry]` main: its `Config { zenoh_locator }` literal is "
        "the locator (`run_bare(config, …)`); no `nros::main!` bakes the image's"
    ),
    "packages/testing/nros-bench/wake-latency-cortex-m3": (
        "hand-written mains: `src/lib.rs`'s `LOCATOR` const feeds both bins' "
        "`Config`; no `nros::main!` bakes the image's"
    ),
}


def _fixture_rows():
    """scripts/lib/fixture_rows.py: the manifest with its DERIVED rows
    (check-fixture-row-readers)."""
    import sys as _s
    from pathlib import Path as _P

    _lib = str(_P(__file__).resolve().parent / "lib")
    if _lib not in _s.path:
        _s.path.insert(0, _lib)
    import fixture_rows

    return fixture_rows


def wireless_rmws(root=ROOT):
    """GitHub #7695 -- the RMW names whose descriptor states
    `[rmw.facts] wire = false`. Such a backend keeps every endpoint in the
    image, so its image dials no router and has no locator to bake. The name
    is the backend's directory, `packages/rmw/<name>/`."""
    try:
        import tomllib
    except ModuleNotFoundError:  # Python < 3.11
        import tomli as tomllib  # type: ignore[no-redef]

    out = set()
    for path in sorted(Path(root, "packages", "rmw").glob("*/*/nros-rmw.toml")):
        with open(path, "rb") as f:
            facts = tomllib.load(f).get("rmw", {}).get("facts", {})
        if facts.get("wire") is False:
            out.add(path.parent.parent.name)
    return out


def in_scope(row):
    if ("image" not in row and not row.get("_leaf")) or row.get("platform") == "linux":
        return False
    # A `build_only` row (a board example, derived from its package) is never
    # run, so no test starts a router for it to dial: what it bakes is the
    # user's to choose, and its template states none on purpose.
    if row.get("build_only"):
        return False
    # A compile-check row's `image` picks one of a template's cmake images
    # (`cmake-configure`), never a cargo image.
    if row.get("builder") in ("west", "cmake", "cmake-configure"):
        return False
    # A C/C++ image builds on cmake unless its row authors the cargo road. Not
    # "carries a `build_subdir`": a generated cmake image's build dir is the
    # CLI's answer now, which `examples/fixtures.toml` no longer spells.
    if row.get("lang") in ("c", "cpp", "mixed") and row.get("builder") != "cargo":
        return False
    return not any(k in row for k in ("cmake_defs", "build_subdir", "west_build_name"))


def leaf_system_toml(row, root):
    """phase-484 W4e — a single-package cargo LEAF row (no `image`, no
    `bringup`): its own `system.toml` beside its `Cargo.toml`, or None."""
    if "image" in row or "bringup" in row or "dir" not in row:
        return None
    d = os.path.join(root, row["dir"])
    path = os.path.join(d, "system.toml")
    if os.path.isfile(path) and os.path.isfile(os.path.join(d, "Cargo.toml")):
        return path
    return None


def image_locator(row, root):
    """The locator the bringup states for this row's image, or None."""
    if row.get("_leaf"):
        # A leaf's `system.toml` declares its ONE image, which `nros::main!`
        # bakes exactly as it does a bringup's (`leaf_system`'s overlay).
        path = leaf_system_toml(row, root)
        doc = system_toml.load(Path(path))
        image_id = leaf_image_id(doc)
        if image_id is None:
            n = len(doc.get("image", {}))
            return None, path, f"a leaf declares {n} images; name one with `image`"
        row["image"] = image_id
    else:
        path = os.path.join(root, row["dir"], row.get("bringup", "src/demo_bringup"), "system.toml")
        doc = system_toml.load(Path(path))
        image_id = row["image"].split(":")[-1]
    # issue 1865 — ONE reading of the overlay, shared with the router recipes.
    locator, err = stated_locator(doc, image_id, os.path.dirname(path))
    return locator, path, err


def crates_say(crates, root, pattern):
    # `git ls-files` rather than a walk: every caller passes ROOT (see
    # `verify_table`'s two call sites), so every path here is a tracked in-tree
    # crate source. A walk would also read generated or stray `.rs` under
    # `src/`, which is a different question from "what does this crate SAY",
    # and `check-no-tracked-file-find` refuses it for that reason.
    for crate in crates:
        listed = subprocess.run(
            ["git", "-C", root, "ls-files", "-z", "--", f"{crate}/src/*.rs"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        for rel in listed.split("\0"):
            if not rel:
                continue
            with open(os.path.join(root, rel), encoding="utf-8") as f:
                if pattern.search(f.read()):
                    return True
    return False


def verify_table(table, root):
    problems = []
    for platform, (claim, crates) in sorted(table.items()):
        missing = [c for c in crates if not os.path.isdir(os.path.join(root, c, "src"))]
        if missing:
            problems.append(f"READS_ENV[{platform!r}] names crates with no src/: {missing}")
            continue
        actual = crates_say(crates, root, ENV_READ)
        if actual != claim:
            problems.append(
                f"READS_ENV[{platform!r}] claims reads-NROS_ENTRY_LOCATOR={claim}, but {crates} "
                f"{'DO' if actual else 'do NOT'} say option_env!(\"NROS_ENTRY_LOCATOR\") — fix the "
                f"table, it is what rule 2 trusts"
            )
    return problems


def verify_overlay(table, root):
    """issue 1836 — each family's crates apply the image's deploy overlay."""
    problems = []
    for platform, (_, crates) in sorted(table.items()):
        if platform in OVERLAY_ELSEWHERE:
            continue
        if not crates_say(crates, root, OVERLAY_APPLY):
            problems.append(
                f"`{platform}`: {crates} never apply the deploy overlay (no `apply_overlay(` "
                f"and no `deploy.locator`), so an image's `system.toml` locator reaches no "
                f"session and rule 1 is trusting a carrier that is dead (issue 1836) — merge "
                f"it with `BaseConfig::apply_overlay`, or name the road in OVERLAY_ELSEWHERE"
            )
    return problems


def check_rows(rows, table, locate, wireless=frozenset()):
    """Apply rules 1-3. `locate(row) -> (locator|None, path, error|None)`.
    `wireless` names the RMWs with no wire (`wireless_rmws`)."""
    problems, audit = [], []
    for row in rows:
        if not in_scope(row):
            continue
        rid, platform = row.get("id", "?"), row.get("platform")
        if platform not in table:
            problems.append(
                f"{rid}: platform `{platform}` is not classified in READS_ENV — rule on whether "
                f"its board reads `NROS_ENTRY_LOCATOR` before adding a cargo image row for it"
            )
            continue
        reads_env = table[platform][0]
        stated, path, err = locate(row)
        if err:
            problems.append(f"{rid}: {os.path.relpath(path, ROOT)}: {err}")
            continue
        env = (row.get("env") or {}).get("NROS_ENTRY_LOCATOR")
        rid = rid if rid != "?" else row.get("dir", "?")
        audit.append(f"{rid:48} {platform:14} image={stated} env={env}")
        if env is not None and env == stated:
            # Rule 4 (phase-484 W4e) — one fact, one home. `nros::main!` bakes
            # the image's locator over the board default the env feeds
            # (`BootConfig::over_board_defaults`), so an equal row value is a
            # second home that can only drift.
            problems.append(
                f"{rid}: `env.NROS_ENTRY_LOCATOR = {env!r}` restates `[image.{row['image']}] locator` "
                f"in {os.path.relpath(path, ROOT)} — drop it from the row"
            )
            continue
        if env is not None and not reads_env:
            problems.append(
                f"{rid}: `env.NROS_ENTRY_LOCATOR = {env!r}` reaches nothing — the `{platform}` board "
                f"reads no `NROS_ENTRY_LOCATOR`. State it as `[image.{row['image']}] locator` in "
                f"{os.path.relpath(path, ROOT)} and drop it from the row"
            )
            continue
        if stated is None and env is None:
            if row.get("dir") in NO_ROUTER or row.get("rmw") in wireless:
                continue
            problems.append(
                f"{rid}: the image states no locator and the row carries none, so it bakes the "
                f"`{platform}` board DEFAULT and dials a router no test starts (issue 1581). "
                f"Add `locator = \"tcp/<host>:<alloc::port_of(...)>\"` to `[image.{row['image']}]` "
                f"in {os.path.relpath(path, ROOT)}"
            )
            continue
        if stated is not None and env is not None and stated != env:
            problems.append(
                f"{rid}: two carriers disagree — `[image.{row['image']}] locator = {stated!r}` "
                f"vs row `NROS_ENTRY_LOCATOR = {env!r}`. Keep one"
            )
    return problems, audit


# Rule 5 (issue 1865). A recipe header, as `check-just-recipe-paths.py` reads it.
RECIPE_DEF = re.compile(r"^([A-Za-z_][A-Za-z0-9_-]*)(?:\s+[^:\n]*)?:(?!=)")
ROUTER_START = re.compile(r"\bnros_router_(?:env_)?exec\b|listen/endpoints=")
ROW_ARTIFACT = re.compile(r"\bnros_fixture_row_artifact_dir(?:_by_id)?\b")
LITERAL_LISTEN = re.compile(r"tcp/[0-9.]+:[0-9]+")


def recipe_bodies(text):
    """Yield (name, body) for each recipe in one justfile's text."""
    lines = text.splitlines()
    i = 0
    while i < len(lines):
        m = RECIPE_DEF.match(lines[i])
        if not m:
            i += 1
            continue
        j = i + 1
        while j < len(lines) and (not lines[j].strip() or lines[j][:1].isspace()):
            j += 1
        yield m.group(1), "\n".join(lines[i + 1 : j])
        i = j


def check_router_recipes(sources, rows):
    """Rule 5 over `[(label, text)]`. A recipe that starts a router and runs a
    fixture row's artifact must read the port off the image, and must not run
    a row exempted as router-less."""
    by_id = {r["id"]: r for r in rows if "id" in r}
    problems = []
    for label, text in sources:
        for name, body in recipe_bodies(text):
            if not (ROUTER_START.search(body) and ROW_ARTIFACT.search(body)):
                continue
            where = f"{label}: recipe `{name}`"
            if "image_locator.py" not in body or LITERAL_LISTEN.search(body):
                problems.append(
                    f"{where} starts a router and runs a fixture image, but does not take the "
                    f"router's port from the image (`python3 scripts/lib/image_locator.py "
                    f"<leaf> --port`) — a literal port is a second home for the image's "
                    f"locator and parts from it (issue 1865)"
                )
            named = {by_id[i]["dir"] for i in by_id if re.search(rf"\b{re.escape(i)}\b", body)}
            named |= {d for d in NO_ROUTER if d in body}
            for d in sorted(named & set(NO_ROUTER)):
                problems.append(
                    f"{where} starts a router for `{d}`, which NO_ROUTER exempts as dialling "
                    f"none — the exemption is false; state the image's locator and drop it"
                )
    return problems


SLIRP_HOST = "10.0.2.2"


def host_process_boards(root):
    """Board names whose image runs as a host process: a `[[board]]` whose
    `zephyr.west_board` is a `native_sim` target. Read from every tracked
    descriptor, so a new native_sim board is covered without a list."""
    out = subprocess.run(
        ["git", "-C", root, "ls-files", "packages/boards/**/nros-board.toml"],
        capture_output=True, text=True, check=True,
    ).stdout.split()
    names = set()
    for rel in out:
        with open(os.path.join(root, rel), "rb") as f:
            doc = tomllib.load(f)
        for board in doc.get("board", []):
            west = board.get("zephyr", {}).get("west_board", "")
            if west.startswith("native_sim"):
                names.update(board.get("names", []))
    return names


def check_host_process_locators(images, host_boards):
    """Rule 6 over `(where, image_id, board, locator)` tuples."""
    problems = []
    for where, image_id, board, locator in images:
        if board in host_boards and isinstance(locator, str) and \
                f"/{SLIRP_HOST}:" in locator:
            problems.append(
                f"{where} [image.{image_id}]: board `{board}` runs as a host "
                f"process (native_sim), so `{locator}` reaches nothing -- "
                f"{SLIRP_HOST} is QEMU user-mode networking's host address. "
                f"State `tcp/127.0.0.1:<port>` (issue 2941)."
            )
    return problems


def board_spellings(root):
    """Every legal spelling of a board -> one canonical name: a `[[board]]`
    entry's `names`, plus its directory's suffix when the descriptor holds one
    entry -- the rule `BoardCatalog::resolve_deploy` and `check-site-config`
    resolve a `[board_config]` key by."""
    out = subprocess.run(
        ["git", "-C", root, "ls-files", "packages/boards/**/nros-board.toml"],
        capture_output=True, text=True, check=True,
    ).stdout.split()
    spell = {}
    for rel in out:
        with open(os.path.join(root, rel), "rb") as f:
            doc = tomllib.load(f)
        entries = doc.get("board", [])
        d = os.path.basename(os.path.dirname(rel))
        d = d[len("nros-board-"):] if d.startswith("nros-board-") else d
        for entry in entries:
            names = list(entry.get("names", []))
            if not names:
                continue
            if len(entries) == 1:
                names.append(d)
            for n in names:
                spell.setdefault(n, names[0])
    return spell


def connect_budget(doc, image_id, spellings):
    """Where image `image_id` of `doc` states a zenoh connect budget, or
    None: its own knobs, then `[image_defaults]`'s, then its board's
    `[board_config]` block (matched by resolution, as the CLI matches it).
    A zero budget is one attempt, so it states none."""
    image = doc.get("image", {}).get(image_id, {})
    defaults = doc.get("image_defaults", {})
    for where, table in ((f"[image.{image_id}.knobs.zenoh]", image),
                         ("[image_defaults.knobs.zenoh]", defaults)):
        zenoh = (table.get("knobs") or {}).get("zenoh") or {}
        if zenoh.get("connect_forever") is True:
            return f"{where} connect_forever"
        if zenoh.get("connect_timeout_ms"):
            return f"{where} connect_timeout_ms"
    board = image.get("board", defaults.get("board"))
    canon = spellings.get(board, board)
    for key, block in (doc.get("board_config") or {}).items():
        if spellings.get(key, key) == canon and isinstance(block, dict) \
                and block.get("connect_timeout_ms"):
            return f'[board_config."{key}"] connect_timeout_ms'
    return None


def check_slirp_connect_budgets(docs, spellings, host_boards=()):
    """Rule 7 over `[(where, doc)]`: every zenoh image dialling the slirp
    host states a connect budget."""
    problems = []
    for where, doc in docs:
        defaults = doc.get("image_defaults", {})
        system = doc.get("system", {})
        for image_id, image in doc.get("image", {}).items():
            board = image.get("board", defaults.get("board"))
            # Rule 6 already refuses the slirp address on a host process.
            if board in host_boards:
                continue
            rmw = image.get("rmw") or defaults.get("rmw") or system.get("rmw") or "zenoh"
            locator, _ = stated_locator(doc, image_id)
            if rmw != "zenoh" or not isinstance(locator, str) \
                    or not locator.startswith(f"tcp/{SLIRP_HOST}:"):
                continue
            if connect_budget(doc, image_id, spellings) is None:
                problems.append(
                    f"{where} [image.{image_id}]: dials `{locator}` over QEMU's user "
                    f"network with one connect attempt, which fails when slirp drops a "
                    f"handshake frame under load. State the budget once for its board: "
                    f"`[board_config.\"{board}\"] connect_timeout_ms = 10000` "
                    f"(GitHub #6895)"
                )
    return problems


def tracked_docs(root):
    """Every tracked example/test `system.toml`, as `(path, doc)`: the walk
    rule 6's `tracked_images` takes."""
    out = subprocess.run(
        ["git", "-C", root, "ls-files", "examples/**/system.toml",
         "packages/**/system.toml"],
        capture_output=True, text=True, check=True,
    ).stdout.split()
    return [(rel, system_toml.load(Path(os.path.join(root, rel)))) for rel in out]


def tracked_images(root):
    """Every image of every tracked example/test `system.toml`, with the board
    and locator it resolves (`[image.<id>]` over `[image_defaults]` over
    `[system]`, the leaf reader's precedence)."""
    out = subprocess.run(
        ["git", "-C", root, "ls-files", "examples/**/system.toml",
         "packages/**/system.toml"],
        capture_output=True, text=True, check=True,
    ).stdout.split()
    images = []
    for rel in out:
        doc = system_toml.load(Path(os.path.join(root, rel)))
        defaults = doc.get("image_defaults", {})
        for image_id, image in doc.get("image", {}).items():
            board = image.get("board", defaults.get("board"))
            locator, _ = stated_locator(doc, image_id)
            images.append((rel, image_id, board, locator))
    return images


def self_test():
    table = {"brd": (False, []), "envbrd": (True, [])}

    def run(row, stated):
        return check_rows(
            [row], table, lambda r: (stated, "x/system.toml", None), frozenset({"nowire"})
        )[0]

    base = {"id": "r", "dir": "d", "image": "i", "platform": "brd", "lang": "rust"}
    cases = [
        ("no carrier (the 1581 shape)", base, None, 1),
        ("stated in the image", base, "tcp/a:1", 0),
        ("dead env on a board that ignores it", dict(base, env={"NROS_ENTRY_LOCATOR": "tcp/a:1"}), None, 1),
        ("dead env even beside a stated image", dict(base, env={"NROS_ENTRY_LOCATOR": "tcp/a:1"}), "tcp/a:1", 1),
        ("env on a board that reads it", dict(base, platform="envbrd", env={"NROS_ENTRY_LOCATOR": "tcp/a:1"}), None, 0),
        ("carriers disagree", dict(base, platform="envbrd", env={"NROS_ENTRY_LOCATOR": "tcp/a:1"}), "tcp/a:2", 1),
        ("carriers restate one fact", dict(base, platform="envbrd", env={"NROS_ENTRY_LOCATOR": "tcp/a:1"}), "tcp/a:1", 1),
        ("no router, on purpose", dict(base, dir=next(iter(NO_ROUTER))), None, 0),
        ("an RMW with no wire dials nothing", dict(base, rmw="nowire"), None, 0),
        ("an RMW with a wire still needs one", dict(base, rmw="wired"), None, 1),
        ("unclassified platform", dict(base, platform="newos"), "tcp/a:1", 1),
        ("a build-only row (board example) is never run", dict(base, build_only=True), None, 0),
        ("cmake row out of scope", dict(base, cmake_defs={}), None, 0),
        ("linux out of scope", dict(base, platform="linux"), None, 0),
    ]
    bad = []
    for name, row, stated, want in cases:
        got = len(run(row, stated))
        if got != want:
            bad.append(f"self-test '{name}': {got} problem(s), expected {want}")
    # Rule 5 — the 1865 shape (a literal port), its fix, and a false exemption.
    rows5 = [{"id": "r5", "dir": next(iter(NO_ROUTER))}, {"id": "ok5", "dir": "x/leaf"}]
    lit = "t:\n    nros_router_exec tcp/127.0.0.1:10200\n    nros_fixture_row_artifact_dir_by_id ok5\n"
    good = ("t:\n    p=$(python3 scripts/lib/image_locator.py x/leaf --port)\n"
            "    nros_router_exec tcp/127.0.0.1:$p\n    nros_fixture_row_artifact_dir_by_id ok5\n")
    exempt = good.replace("ok5", "r5")
    for name, text, want in (("literal router port", lit, 1), ("port from the image", good, 0),
                             ("router for a NO_ROUTER row", exempt, 1)):
        got = len(check_router_recipes([("self-test", text)], rows5))
        if got != want:
            bad.append(f"self-test rule 5 '{name}': {got} problem(s), expected {want}")
    # Rule 6 -- the 2941 shape, its fix, and a QEMU board that rightly
    # states the slirp address.
    host = {"zephyr"}
    for name, img, want in (
        ("slirp address on a native_sim image", ("s", "z", "zephyr", "tcp/10.0.2.2:7430"), 1),
        ("loopback on a native_sim image", ("s", "z", "zephyr", "tcp/127.0.0.1:7430"), 0),
        ("slirp address on a QEMU board", ("s", "q", "mps2-an385-freertos", "tcp/10.0.2.2:7430"), 0),
    ):
        got = len(check_host_process_locators([img], host))
        if got != want:
            bad.append(f"self-test rule 6 '{name}': {got} problem(s), expected {want}")
    # Rule 7 -- the GitHub #6895 shape (one attempt over slirp), and each of
    # the places a budget may be stated.
    spell = {"freertos": "mps2-an385-freertos", "mps2-an385-freertos": "mps2-an385-freertos"}
    slirp = {"image": {"q": {"board": "freertos", "locator": "tcp/10.0.2.2:7447"}}}
    for name, doc, want in (
        ("one attempt over slirp", slirp, 1),
        ("a budget on the board's block, by another spelling",
         dict(slirp, board_config={"mps2-an385-freertos": {"connect_timeout_ms": 10000}}), 0),
        ("a zero budget is one attempt",
         dict(slirp, board_config={"freertos": {"connect_timeout_ms": 0}}), 1),
        ("a budget in the image's own knobs",
         {"image": {"q": dict(slirp["image"]["q"],
                              knobs={"zenoh": {"connect_timeout_ms": 3000}})}}, 0),
        ("a budget in the defaults' knobs",
         dict(slirp, image_defaults={"knobs": {"zenoh": {"connect_forever": True}}}), 0),
        ("another board's block covers nothing",
         dict(slirp, board_config={"rv-virt-threadx": {"connect_timeout_ms": 10000}}), 1),
        ("an xrce image is not zenoh's",
         {"image": {"q": dict(slirp["image"]["q"], rmw="xrce")}}, 0),
        ("loopback is not slirp",
         {"image": {"q": {"board": "freertos", "locator": "tcp/127.0.0.1:7447"}}}, 0),
    ):
        got = len(check_slirp_connect_budgets([("s", doc)], spell))
        if got != want:
            bad.append(f"self-test rule 7 '{name}': {got} problem(s), expected {want}")
    if "zephyr" not in host_process_boards(ROOT):
        bad.append("self-test rule 6: the native_sim `zephyr` board was not found as a host-process board")
    # The table verifier must catch a claim the sources contradict.
    if not verify_table({"freertos": (True, READS_ENV["freertos"][1])}, ROOT):
        bad.append("self-test: a false READS_ENV claim (freertos reads env) was not caught")
    # ...and a family whose crates never apply the overlay (the 1836 shape: the
    # NuttX family driver alone, which receives the merged pair).
    if not verify_overlay({"nuttx": (False, ["packages/boards/nros-board-nuttx"])}, ROOT):
        bad.append("self-test: a board that never applies the deploy overlay was not caught")
    return bad


def main(argv):
    bad = self_test()
    if bad or "--self-test" in argv:
        for b in bad:
            print(f"FAIL: check-image-locator-bake {b}", file=sys.stderr)
        if not bad:
            print("check-image-locator-bake: self-test OK")
        return 1 if bad else 0

    manifest = _fixture_rows().load_manifest(os.path.join(ROOT, MANIFEST))
    rows = [r for v in manifest.values() if isinstance(v, list) for r in v if isinstance(r, dict)]
    for r in rows:
        if leaf_system_toml(r, ROOT) and r.get("lang", "rust") == "rust":
            r["_leaf"] = True

    problems = verify_table(READS_ENV, ROOT) + verify_overlay(READS_ENV, ROOT)
    row_problems, audit = check_rows(
        rows, READS_ENV, lambda r: image_locator(r, ROOT), frozenset(wireless_rmws())
    )
    problems += row_problems
    sources = []
    for path in just_sources(ROOT):
        with open(path, encoding="utf-8") as f:
            sources.append((os.path.relpath(path, ROOT), f.read()))
    problems += check_router_recipes(sources, rows)
    images = tracked_images(ROOT)
    host_boards = host_process_boards(ROOT)
    problems += check_host_process_locators(images, host_boards)
    problems += check_slirp_connect_budgets(
        tracked_docs(ROOT), board_spellings(ROOT), host_boards
    )
    if "--audit" in argv:
        print("\n".join(audit))
    if problems:
        print("check-image-locator-bake: FAIL", file=sys.stderr)
        for p in problems:
            print(f"  - {p}", file=sys.stderr)
        return 1
    print(
        f"check-image-locator-bake: OK ({len(audit)} embedded cargo image rows each bake a "
        f"locator their board reads; READS_ENV verified against {len(READS_ENV)} board families)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
