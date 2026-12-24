#!/usr/bin/env python3
"""Every entity a node creates crosses one entry point, and every one of those
entry points calls its census hook -- phase-463 W1 (issue 1419), widened to all
three node APIs when the hooks moved into `nros` (issue 1419's Rust item, issue
1556 item 1, RFC-0100 Amendment 1).

THE CLASS
---------
The phase-308 recorder is the seam a host census is built on: a C++ component
cannot create a publisher, subscription, service, client, timer, guard
condition or parameter without crossing `nros_cpp_*_create` /
`nros_cpp_node_declare_param_*`, and the RMW-bound kinds reach a backend
selected by name (`NROS_RMW=metadata`). So the census is complete by
CONSTRUCTION -- as long as every entry point still calls its hook and every
hook still records. Nothing held either. Measured on the safety island
(2026-09-20): the backend took `_qos` and dropped it, so two sidecars said
`depth: 10` for a `QoS(1)` subscription; no hook observed
`declare_parameter`, so `parameters: []` stood for 21 declared parameters;
and a guard condition was a timer with period 0.

A hook that quietly stops being called is the same defect with a later date,
and it is invisible: the entry point still returns OK, the sidecar still
parses, and the number it carries is merely smaller than the truth -- the
under-count that puts `ExecutorFull` on a board with no console.

WHAT THIS REFUSES
-----------------
1. An executor-side entry point whose body does not call its hook, in EVERY
   node API (the hooks live once, in `nros::census_hooks`):
   C++ -- `nros_cpp_node_declare_param_*` -> `on_param_declare`,
   `nros_cpp_node_create` / `_ex` -> `on_node_create` (the cursor every other
   record attributes to);
   C -- `rclc_executor_node_init` / `rclc_node_init_ex` -> `on_node_create`,
   the rclc parameter server's `declare`
   (every `rclc_add_parameter` / `rclc_parameter_declare_*` funnels through it,
   phase-491) -> `on_param_declare`;
   Rust -- `ExecutorSink::create_node` -> `on_node_create`,
   `ExecutorSink::create_entity` -> `on_param_declare`;
   and the imperative Rust declaration routes in `nros-node`, which sit below
   `nros` and so report through `observe_code_parameter_declare` (the observer
   `nros::metadata_mode` installs) -- `Executor::declare_parameter`,
   `Executor::declare_parameter_with_descriptor`, `Executor::parameter_on`
   (the typed builder's start) and `Node::declare_parameter_with_descriptor`
   (issue 2670). Those are matched by EXACT name: the `_on` forms they forward
   to are shared with the C/C++ shims, which record through their own hook,
   and must not record twice.
   And timers and guard conditions, DERIVED rather than listed (#5778): a
   callback slot the RMW never sees is counted where it is WRITTEN, not where
   a route asks for it. Every `nros-node` function that writes a
   `kind: EntryKind::Timer` / `EntryKind::GuardCondition` / `EntryKind::Deadline`
   / `EntryKind::Device` slot must call `observe_callback_slot`, nothing else may call it, and no
   node API records a timer, guard or device itself -- so each route (C, C++, declarative and imperative
   Rust, a Rust caller of the public `Executor::register_*` forms) is counted
   once. Issue 2985's per-route rows had missed every Rust `Node` method, and
   then a direct caller of the primitives.
2. An RMW seam in `nros-rmw-metadata` that does not record, or records without
   the QoS it was handed (a `_qos` parameter is the 2026-09 defect verbatim).
3. A hook whose `metadata-mode` body no longer reaches the recorder.
4. The phase-308 layer rule: the hooks and the backend are ADAPTERS. No JSON
   spelled by hand, no schema struct, no slot arithmetic -- those live once in
   `nros::node_metadata`. Two definitions of "what is a slot" is how the count
   this mechanism exists to produce stops meaning anything.

Comments and string literals are stripped before any of this is read, so a
commented-out call is a missing call.

THE NEGATIVE CONTROL
--------------------
Runs on the normal path (`check-gate-selftests` requires it): the shipped
sources are mutated IN MEMORY -- one hook call deleted, one QoS dropped, one
hook body emptied, one JSON literal introduced -- and each mutation must go
red naming the site. A control that nobody runs decays into a comment; a
control that rebuilt `nros-cpp` once per hook would cost minutes per gate.
The fixture census itself (one of everything through the real ABI) is the
`census_fixture_tests` module in `metadata_hooks.rs`, run by the same recipe.

Run: python3 scripts/check-census-hooks-complete.py
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path
import sys as _w3_sys  # noqa: E402
from pathlib import Path as _W3Path  # noqa: E402
_w3_sys.path.insert(0, str(_W3Path(__file__).resolve().parent / "lib"))
import comments  # noqa: E402  phase-472 W3 — the one comment stripper

ROOT = Path(__file__).resolve().parent.parent

# Issue 1419 / 1556 item 1 -- the hooks live in `nros`, the crate all three
# node APIs sit on. `nros-cpp`'s `metadata_hooks.rs` keeps only the dump entry
# point and the fixture census, and is held to the layer rule as an adapter.
HOOKS = "packages/core/nros-metadata/src/census_hooks.rs"
CPP_ADAPTER = "packages/api/nros-cpp/src/metadata_hooks.rs"
BACKEND = "packages/rmw/metadata/src/lib.rs"
TIMER = "packages/api/nros-cpp/src/timer.rs"
GUARD = "packages/api/nros-cpp/src/guard_condition.rs"
PARAMS = "packages/api/nros-cpp/src/params_shim.rs"
NODE = "packages/api/nros-cpp/src/lib.rs"
CPP_SUB = "packages/api/nros-cpp/src/subscription.rs"
C_NODE = "packages/api/nros-c/src/node.rs"
C_EXEC = "packages/api/nros-c/src/executor.rs"
C_GUARD = "packages/api/nros-c/src/guard_condition.rs"
C_PARAMS = "packages/api/nros-c/src/parameter.rs"
# GitHub #7600 -- the two device routes, read so a retired per-route device
# hook there is refused.
C_DEVICE = "packages/api/nros-c/src/device.rs"
DEVICE_RUNTIME = "packages/api/nros-device/src/runtime.rs"
RUST_SINK = "packages/api/nros/src/node_runtime.rs"
NODE_SPIN = "packages/core/nros-node/src/executor/spin.rs"
NODE_NODE = "packages/core/nros-node/src/executor/node.rs"
NODE_SRC = "packages/core/nros-node/src"

SUBJECTS = (
    HOOKS,
    CPP_ADAPTER,
    BACKEND,
    TIMER,
    GUARD,
    PARAMS,
    NODE,
    CPP_SUB,
    C_NODE,
    C_EXEC,
    C_GUARD,
    C_PARAMS,
    C_DEVICE,
    DEVICE_RUNTIME,
    RUST_SINK,
    NODE_SPIN,
    NODE_NODE,
)

# Executor-side entry points and the hook each must call. A PREFIX matches
# every `pub unsafe extern "C" fn` whose name starts with it, so a fifth timer
# entry or an eighth declare variant is held to the rule the day it is added.
ENTRY_HOOKS: tuple[tuple[str, str, str], ...] = (
    # C++ (`nros-cpp`).
    (PARAMS, "nros_cpp_node_declare_param_", "census_hooks::on_param_declare("),
    (NODE, "nros_cpp_node_create", "census_hooks::on_node_create("),
    # GitHub #7001 -- the polling create, which no executor registration
    # observes, states its own registration fact. (C's polling create calls
    # the same hook, but only inside its `rmw-cffi` arm, where the subscription
    # exists at all, so rule 1's every-arm test cannot hold it.)
    (CPP_SUB, "nros_cpp_subscription_create_with_options$", "census_hooks::on_polling_subscription("),
    # C (`nros-c`) -- issue 1556 item 1.
    (C_NODE, "rclc_node_init_ex", "census_hooks::on_node_create("),
    (C_EXEC, "rclc_executor_node_init", "census_hooks::on_node_create("),
    (C_PARAMS, "declare", "census_hooks::on_param_declare("),
    # Rust (`nros::node_runtime`, the install path `nros::main!` takes) --
    # issue 1419's Rust item.
    (RUST_SINK, "create_node", "census_hooks::on_node_create("),
    (RUST_SINK, "create_entity", "census_hooks::on_param_declare("),
    # Rust imperative declarations (`nros-node`) -- issue 2670. A trailing `$`
    # matches the name EXACTLY.
    (NODE_SPIN, "declare_parameter$", "observe_code_parameter_declare("),
    (NODE_SPIN, "declare_parameter_with_descriptor$", "observe_code_parameter_declare("),
    (NODE_SPIN, "parameter_on$", "observe_code_parameter_declare("),
    (NODE_NODE, "declare_parameter_with_descriptor$", "observe_code_parameter_declare("),
)

# #5778 -- timer and guard-condition slots, DERIVED. Such a slot never reaches
# the RMW, so it is counted only when something reports it, and it is reported
# where it is WRITTEN: an `nros-node` function building a `CallbackMeta` of
# `kind: EntryKind::Timer` / `EntryKind::GuardCondition`. Every route reaches
# one of those writers, so a writer that reports counts every route once; a
# route that ALSO recorded would count its slots twice. Rule 5 finds the
# writers itself, so a new one is held to it the day it is written.
# GitHub #7573 -- a subscription's executor-kept deadline (`EntryKind::Deadline`)
# is the same class: its slot never reaches the RMW, its writer reports it (as a
# guard condition, the row its fixed part is priced in), and nothing else does.
# GitHub #7600 -- a device event source (`EntryKind::Device`) too: its writer
# reports it as a device row, and the per-route `on_device_create` is retired.
SLOT_WRITER = re.compile(r"\bkind\s*:\s*EntryKind::(?:Timer|GuardCondition|Deadline|Device)\b")
SLOT_OBSERVER = "observe_callback_slot("
SLOT_OBSERVER_CALL = re.compile(r"(?<!fn )\bobserve_callback_slot\s*\(")
# The hook the observer is routed to, and the per-route hooks it retired. Only
# `nros::metadata_mode`'s observer sink may call the first; nothing the others.
SLOT_HOOK = "on_callback_slot("
RETIRED_SLOT_HOOKS = ("on_timer_create(", "on_guard_condition_create(", "on_device_create(")

# The RMW seams: each must record, and must pass the profile it received.
RMW_SEAMS = ("create_publisher", "create_subscription", "create_service", "create_client")

# Hook name -> the recorder call its `metadata-mode` body must reach. The two
# executor-entity hooks go through the module's own `record` helper, which is
# held to `metadata_mode::record(` itself.
HOOK_BODIES = {
    "on_node_create": "metadata_mode::begin_node(",
    "on_callback_slot": "record(",
    "on_param_declare": "metadata_mode::record_parameter(",
    "on_polling_subscription": "metadata_mode::record_subscription_registration(",
    "record": "metadata_mode::record(",
}

# phase-308 layer rule: tokens an ADAPTER must not contain (code only).
LAYER_FORBIDDEN = (
    "serde",
    "json!",
    "MetadataRecorder",
    "EntityMetadata",
    "push_entity",
    "push_node",
    "EntitySlot",
    "CallbackSlot",
    "NodeSlot",
    "to_source_metadata_json",
    "write_source_metadata_json",
)
# A string literal that spells JSON by hand.
LAYER_JSON_LITERAL = re.compile(r'\{\\"|\\":|":')


class Fail(Exception):
    pass


def load_subjects() -> dict[str, str]:
    files: dict[str, str] = {}
    for rel in SUBJECTS:
        p = ROOT / rel
        if not p.is_file():
            raise Fail(f"{rel} is missing; the census seam moved and this gate did not follow")
        files[rel] = p.read_text(encoding="utf-8")
    # #5778 -- every tracked `nros-node` source, so a slot writer is found
    # wherever it is.
    listed = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "--", f"{NODE_SRC}/*.rs"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.split()
    for rel in sorted(listed):
        if rel not in files and not rel.endswith("/tests.rs") and "/tests/" not in rel:
            files[rel] = (ROOT / rel).read_text(encoding="utf-8")
    return files


# --- source stripping ------------------------------------------------------


def strip_comments_and_strings(src: str) -> str:
    """Rust source with comments and string-literal CONTENTS blanked.

    The shared stripper (phase-472 W3): same length, newlines kept so a
    diagnostic can still name a line, and raw strings / nested `/*` handled.
    """
    # phase-472 W3 — the shared stripper (scripts/lib/comments.py).
    return comments.strip_comments(src, "rust", strings=True)


def string_literals(src: str) -> list[str]:
    """Every string literal in the CODE (comments excluded)."""
    lits: list[str] = []
    i = 0
    n = len(src)
    while i < n:
        c = src[i]
        nxt = src[i + 1] if i + 1 < n else ""
        if c == "/" and nxt == "/":
            j = src.find("\n", i)
            i = n if j < 0 else j
            continue
        if c == "/" and nxt == "*":
            j = src.find("*/", i + 2)
            i = n if j < 0 else j + 2
            continue
        if c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                if src[j] == "\\":
                    j += 1
                j += 1
            lits.append(src[i + 1 : j])
            i = j + 1
            continue
        if c == "'" and i + 2 < n and src[i + 2] == "'" and src[i + 1] != "\\":
            i += 3
            continue
        i += 1
    return lits


def without_tests(src: str) -> str:
    """The non-test part of a file: everything before its first `cfg(test)`."""
    m = re.search(r"#\[cfg\(\s*(all\(\s*)?test\b", src)
    return src if m is None else src[: m.start()]


# --- function bodies -------------------------------------------------------

# A plain `fn name(` / `fn name<`, or a `paste!` name `fn [<prefix $x suffix>](`
# -- `nros-c` generates its scalar parameter entry points that way, and a gate
# that cannot see a generated entry point is narrower than its rule (0196).
FN_HEAD = re.compile(r"\bfn\s+(?:\[<\s*([^>]*?)\s*>\]|([A-Za-z_][A-Za-z0-9_]*))\s*[<(]")


def function_bodies(code: str) -> dict[str, str]:
    """`name -> body` for every `fn` in comment- and string-stripped source.

    Brace-matched from the first `{` after the signature. A name defined twice
    (a `cfg`-split pair) keeps the concatenation, so a hook that exists in both
    arms is read in both.
    """
    bodies: dict[str, str] = {}
    for m in FN_HEAD.finditer(code):
        name = m.group(2) or " ".join(m.group(1).split())
        start = code.find("{", m.end())
        semi = code.find(";", m.end())
        if start < 0 or (0 <= semi < start):
            continue  # a declaration (`fn f();`), not a definition
        depth = 0
        i = start
        while i < len(code):
            if code[i] == "{":
                depth += 1
            elif code[i] == "}":
                depth -= 1
                if depth == 0:
                    break
            i += 1
        bodies[name] = bodies.get(name, "") + code[start : i + 1]
    return bodies


def top_level_cfg_before(body: str, needle: str) -> bool:
    """Is there a `#[cfg(...)]` at the body's OWN nesting level ahead of `needle`?

    Issue 1679 -- a hook call that exists only inside a feature-gated ARM is a
    hook the census sees only in builds that pick that arm. `nros-cpp`'s seven
    `nros_cpp_node_declare_param_*` called `on_param_declare` inside
    `#[cfg(all(feature = "param-store", ...))]`, so a C++ image whose bringup
    did not declare `param_services` declared its parameters into the other arm
    and its census recorded none. The rule 1 test (`hook in body`) passed
    throughout: it reads the concatenated text of every arm. A call that sits
    BEFORE the body's first top-level `#[cfg(` runs in every build; a nested
    `cfg` (inside a `match` arm, a block) is the code's own business and is not
    what this asks about.
    """
    idx = body.find(needle)
    depth = 0
    i = 0
    while i < len(body):
        c = body[i]
        if i == idx:
            return False
        if c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
        elif depth == 1 and body.startswith("#[cfg(", i):
            return True
        i += 1
    return False


def line_of(code: str, needle: str) -> int:
    idx = code.find(needle)
    return code.count("\n", 0, idx) + 1 if idx >= 0 else 0


# --- the rules -------------------------------------------------------------


def check(files: dict[str, str]) -> tuple[list[str], dict[str, int]]:
    errs: list[str] = []
    stats = {"entry_points": 0, "rmw_seams": 0, "hooks": 0}
    # The two adapters are read without their test modules (a test may spell
    # JSON to assert on it); the entry-point files are read whole, because
    # `nros-cpp/src/lib.rs` has test modules ABOVE its node entry points.
    stripped = {
        rel: strip_comments_and_strings(
            without_tests(src) if rel in (HOOKS, CPP_ADAPTER, BACKEND, RUST_SINK) else src
        )
        for rel, src in files.items()
    }
    bodies = {rel: function_bodies(code) for rel, code in stripped.items()}

    # 1. Executor-side entry points call their hook.
    for rel, prefix, hook in ENTRY_HOOKS:
        if prefix.endswith("$"):
            names = [n for n in bodies[rel] if n == prefix[:-1]]
        else:
            names = [n for n in bodies[rel] if n.startswith(prefix)]
        if not names:
            errs.append(
                f"{rel}: no `fn {prefix}*` found -- the entry point moved and this gate "
                "did not follow, which is the vacuous-gate class"
            )
            continue
        for name in sorted(names):
            stats["entry_points"] += 1
            if hook not in bodies[rel][name]:
                errs.append(
                    f"{rel}:{line_of(stripped[rel], f'fn {name}')}: `{name}` creates an "
                    f"entity and never calls `{hook})` -- the census would not see it"
                )
            elif top_level_cfg_before(bodies[rel][name], hook):
                errs.append(
                    f"{rel}:{line_of(stripped[rel], f'fn {name}')}: `{name}` calls `{hook})` "
                    "only inside a feature-gated arm -- a build that picks the other arm "
                    "records nothing (issue 1679); call it before the body's first `#[cfg(`"
                )

    # 2. The RMW seams record, with the QoS they were handed.
    for seam in RMW_SEAMS:
        body = bodies[BACKEND].get(seam)
        if body is None:
            errs.append(f"{BACKEND}: `fn {seam}` is missing from the recording backend")
            continue
        stats["rmw_seams"] += 1
        if "record(" not in body:
            errs.append(f"{BACKEND}: `{seam}` never records the entity it is asked to create")
        head_start = stripped[BACKEND].find(f"fn {seam}")
        head = stripped[BACKEND][head_start : stripped[BACKEND].find("{", head_start)]
        if "_qos" in head or not re.search(r"\bqos\s*:", head):
            errs.append(
                f"{BACKEND}:{line_of(stripped[BACKEND], f'fn {seam}')}: `{seam}` drops the "
                "QoS it receives (the parameter is not `qos`) -- a default is not an observation"
            )
        elif not re.search(r"\bqos\b", body):
            errs.append(
                f"{BACKEND}:{line_of(stripped[BACKEND], f'fn {seam}')}: `{seam}` takes `qos` "
                "and never passes it on"
            )
    rec = bodies[BACKEND].get("record", "")
    if "qos: Some(qos)" not in rec.replace(" ", "").replace("qos:Some(qos)", "qos: Some(qos)"):
        errs.append(
            f"{BACKEND}: `record` does not hand the profile to the recorder (`qos: Some(qos)`)"
        )

    # 3. Every hook's `metadata-mode` body reaches the recorder.
    for hook, call in HOOK_BODIES.items():
        body = bodies[HOOKS].get(hook)
        if body is None:
            errs.append(f"{HOOKS}: hook `{hook}` is missing")
            continue
        stats["hooks"] += 1
        if call not in body:
            errs.append(
                f"{HOOKS}:{line_of(stripped[HOOKS], f'fn {hook}')}: `{hook}` no longer calls "
                f"`{call})` -- an entry point that calls it records nothing"
            )
        elif hook != "record" and "#[cfg(feature = \"metadata-mode\")]" not in files[HOOKS]:
            errs.append(f"{HOOKS}: the hooks are no longer gated on `metadata-mode`")

    # 4. The phase-308 layer rule on the adapters.
    for rel in (HOOKS, CPP_ADAPTER, BACKEND):
        code = stripped[rel]
        for token in LAYER_FORBIDDEN:
            if re.search(r"\b" + re.escape(token), code):
                errs.append(
                    f"{rel}:{line_of(code, token)}: `{token}` in an adapter -- the schema, the "
                    "recorder and the slot arithmetic live once in `nros::node_metadata`"
                )
        for lit in string_literals(without_tests(files[rel])):
            if LAYER_JSON_LITERAL.search(lit):
                errs.append(
                    f"{rel}: string literal {lit!r} spells JSON by hand -- serialisation is "
                    "`nros::metadata_mode::to_json`, nothing here formats anything"
                )
                break

    # 5. #5778 -- timer and guard slots are counted where they are written.
    node_files = sorted(rel for rel in stripped if rel.startswith(NODE_SRC + "/"))
    writers = [
        (rel, name)
        for rel in node_files
        for name, body in bodies[rel].items()
        if SLOT_WRITER.search(body)
    ]
    if len(writers) < 2:
        errs.append(
            f"{NODE_SRC}: found {len(writers)} function(s) writing a timer, guard or device "
            "slot, expected at least the timer and the guard primitive -- the slot writers moved "
            "and this gate did not follow, which is the vacuous-gate class"
        )
    for rel, name in writers:
        stats["entry_points"] += 1
        if not SLOT_OBSERVER_CALL.search(bodies[rel][name]):
            errs.append(
                f"{rel}:{line_of(stripped[rel], f'fn {name}')}: `{name}` writes a timer, "
                f"guard-condition, deadline or device slot and never calls `{SLOT_OBSERVER})` -- the census would "
                "be one callback slot short for every route that reaches it"
            )
    writer_set = set(writers)
    for rel in node_files:
        for name, body in bodies[rel].items():
            if (rel, name) not in writer_set and SLOT_OBSERVER_CALL.search(body):
                errs.append(
                    f"{rel}:{line_of(stripped[rel], f'fn {name}')}: `{name}` calls "
                    f"`{SLOT_OBSERVER})` and writes no slot -- the slot it reaches is "
                    "reported where it is written, so this counts it twice"
                )
    for rel, code in stripped.items():
        if rel.startswith(NODE_SRC + "/"):
            continue
        for hook in RETIRED_SLOT_HOOKS + (SLOT_HOOK,):
            for m in re.finditer(r"(?<!fn )\b" + re.escape(hook), code):
                if rel == HOOKS and hook == SLOT_HOOK:
                    continue  # its own definition's module may name it
                errs.append(
                    f"{rel}:{code.count(chr(10), 0, m.start()) + 1}: `{hook})` records a "
                    "timer, guard or device slot at a route -- the executor primitive that writes "
                    "the slot reports it already, so this counts it twice"
                )

    return errs, stats


# --- the negative control --------------------------------------------------


def self_test(files: dict[str, str]) -> None:
    """Break the shipped sources in memory and require a red each time."""

    def red(label: str, mutated: dict[str, str], needle: str) -> None:
        errs, _ = check(mutated)
        if not any(needle in e for e in errs):
            raise Fail(
                f"selftest mutation {label!r} produced no error mentioning {needle!r}.\n"
                f"  Got: {errs or '(clean)'}"
            )

    def drop_once(rel: str, mutated: dict[str, str], needle: str, replacement: str = "") -> None:
        if needle not in mutated[rel]:
            raise Fail(f"selftest: {needle!r} not in {rel}; the mutation would test nothing")
        mutated[rel] = mutated[rel].replace(needle, replacement, 1)

    # A pristine tree is green -- otherwise every mutation below is red for
    # the wrong reason.
    errs, _ = check(files)
    if errs:
        raise Fail("selftest: the tree is not green, so the mutations prove nothing:\n  " + "\n  ".join(errs))

    # 1. #5778 -- a shim records its guard condition itself again.
    m = dict(files)
    drop_once(
        GUARD,
        m,
        "match ctx.executor.register_guard_condition(wrapper) {",
        "nros::census_hooks::on_guard_condition_create();\n    "
        "match ctx.executor.register_guard_condition(wrapper) {",
    )
    red("C++ guard recorded at the route", m, "counts it twice")

    # 2. One of the seven declare variants stops calling the parameter hook.
    m = dict(files)
    body_start = m[PARAMS].find("fn nros_cpp_node_declare_param_double(")
    call = m[PARAMS].find("nros::census_hooks::on_param_declare(", body_start)
    call_end = m[PARAMS].find(";", call) + 1
    m[PARAMS] = m[PARAMS][:call] + m[PARAMS][call_end:]
    red("one declare variant unhooked", m, "nros_cpp_node_declare_param_double")

    # 2b. Issue 1679 -- a declare variant's hook moves back INSIDE the store's
    #     cfg arm: present in the body, absent from the other arm.
    m = dict(files)
    body_start = m[PARAMS].find("fn nros_cpp_node_declare_param_integer(")
    call = m[PARAMS].find("nros::census_hooks::on_param_declare(", body_start)
    stmt_start = m[PARAMS].rfind("\n    if let Some(n)", body_start, call)
    stmt_end = m[PARAMS].find("\n    }\n", call) + len("\n    }\n")
    stmt = m[PARAMS][stmt_start + 1 : stmt_end]
    m[PARAMS] = m[PARAMS][: stmt_start + 1] + m[PARAMS][stmt_end:]
    arm = m[PARAMS].find('#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]\n    {\n', body_start)
    arm_body = m[PARAMS].find("{\n", arm) + 2
    m[PARAMS] = m[PARAMS][:arm_body] + stmt + m[PARAMS][arm_body:]
    red("declare hook gated on the store", m, "only inside a feature-gated arm")

    # 4. The backend drops the QoS again -- the 2026-09 defect verbatim.
    m = dict(files)
    drop_once(
        BACKEND,
        m,
        "        qos: nros_rmw::QoSProfile,\n    ) -> Result<Self::SubscriptionHandle, Self::Error> {\n        let row = record(\n            EntityKind::Subscription,\n            declared_name(topic),\n            declared_type(topic),\n            qos,\n",
        "        _qos: nros_rmw::QoSProfile,\n    ) -> Result<Self::SubscriptionHandle, Self::Error> {\n        let row = record(\n            EntityKind::Subscription,\n            declared_name(topic),\n            declared_type(topic),\n            Default::default(),\n",
    )
    red("subscription QoS dropped", m, "drops the QoS")

    # 5. A hook body that no longer records.
    m = dict(files)
    drop_once(
        HOOKS,
        m,
        "if !crate::metadata_mode::record_parameter(_name, _value) {",
        "if false {",
    )
    red("parameter hook emptied", m, "on_param_declare")

    # 6. JSON spelled by hand in an adapter, and a schema struct named there.
    m = dict(files)
    drop_once(
        BACKEND,
        m,
        "fn close(&mut self) -> Result<(), Self::Error> {",
        'fn close(&mut self) -> Result<(), Self::Error> {\n        let _ = "{\\"version\\":1}";',
    )
    red("JSON literal in the backend", m, "spells JSON by hand")
    m = dict(files)
    drop_once(
        HOOKS,
        m,
        "fn record(\n",
        "fn record(\n    _r: Option<nros::node_metadata::MetadataRecorder>,\n",
    )
    red("recorder type named in the hooks", m, "MetadataRecorder")

    # 7. #5778 -- the timer primitive stops reporting, with the call commented
    #    out, to prove a comment is not a call.
    m = dict(files)
    body_start = m[NODE_SPIN].find("fn register_timer_entry_with<")
    call = m[NODE_SPIN].find("super::registration_observer::observe_callback_slot(", body_start)
    m[NODE_SPIN] = m[NODE_SPIN][:call] + "// " + m[NODE_SPIN][call:]
    red("timer primitive unobserved", m, "`register_timer_entry_with`")

    # 8. The C parameter server's one declare path loses its hook -- phase-491
    #    funnels every rclc declaration through it.
    m = dict(files)
    body_start = m[C_PARAMS].find("fn declare(")
    call = m[C_PARAMS].find("nros::census_hooks::on_param_declare(", body_start)
    call_end = m[C_PARAMS].find(";", call) + 1
    m[C_PARAMS] = m[C_PARAMS][:call] + m[C_PARAMS][call_end:]
    red("C parameter declare unhooked", m, "`declare`")

    # 9. The Rust install path stops opening the census cursor -- issue 1419.
    m = dict(files)
    body_start = m[RUST_SINK].find("fn create_node(")
    call = m[RUST_SINK].find("crate::census_hooks::on_node_create(", body_start)
    call_end = m[RUST_SINK].find(";", call) + 1
    m[RUST_SINK] = m[RUST_SINK][:call] + m[RUST_SINK][call_end:]
    red("Rust create_node unhooked", m, "`create_node`")

    # 10. The typed builder's start stops reporting -- issue 2670.
    m = dict(files)
    body_start = m[NODE_SPIN].find("fn parameter_on<")
    call = m[NODE_SPIN].find("self.observe_code_parameter_declare(", body_start)
    call_end = m[NODE_SPIN].find(";", call) + 1
    m[NODE_SPIN] = m[NODE_SPIN][:call] + m[NODE_SPIN][call_end:]
    red("Rust typed parameter builder unobserved", m, "`parameter_on`")


    # 11. #5778 -- the guard primitive stops reporting.
    m = dict(files)
    body_start = m[NODE_SPIN].find("pub fn register_guard_condition_on<")
    call = m[NODE_SPIN].find("super::registration_observer::observe_callback_slot(", body_start)
    call_end = m[NODE_SPIN].find(");", call) + 2
    m[NODE_SPIN] = m[NODE_SPIN][:call] + m[NODE_SPIN][call_end:]
    red("guard primitive unobserved", m, "`register_guard_condition_on`")

    # 12. A Rust `Node` method reports its slot again, as issue 2985 had it:
    #     the primitive it calls reports it too.
    m = dict(files)
    drop_once(
        NODE_NODE,
        m,
        "pub fn create_guard_condition<F>(",
        "pub fn create_guard_condition<F>(",
    )
    body_start = m[NODE_NODE].find("pub fn create_guard_condition<F>(")
    open_at = m[NODE_NODE].find("{\n", body_start) + 2
    m[NODE_NODE] = (
        m[NODE_NODE][:open_at]
        + "        crate::executor::registration_observer::observe_callback_slot(x);\n"
        + m[NODE_NODE][open_at:]
    )
    red("Node guard method observes again", m, "counts it twice")

    # 13. A new slot writer appears in `nros-node` with nobody reporting it.
    m = dict(files)
    m[NODE_NODE] += (
        "\nfn register_timer_burst() { let _ = CallbackMeta { kind: EntryKind::Timer }; }\n"
    )
    red("unreported slot writer", m, "`register_timer_burst`")

    # 14. GitHub #7600 -- the device primitive stops reporting.
    m = dict(files)
    body_start = m[NODE_SPIN].find("pub fn register_device_on<")
    call = m[NODE_SPIN].find("super::registration_observer::observe_callback_slot(", body_start)
    call_end = m[NODE_SPIN].find(");", call) + 2
    m[NODE_SPIN] = m[NODE_SPIN][:call] + m[NODE_SPIN][call_end:]
    red("device primitive unobserved", m, "`register_device_on`")

    # 15. GitHub #7600 -- the C device route records its slot itself again.
    m = dict(files)
    drop_once(
        C_DEVICE,
        m,
        "match rust_exec.register_device(wrapper) {",
        "nros::census_hooks::on_device_create();\n    "
        "match rust_exec.register_device(wrapper) {",
    )
    red("C device recorded at the route", m, "counts it twice")


def main() -> int:
    try:
        files = load_subjects()
        self_test(files)
        errs, stats = check(files)
    except Fail as exc:
        print(f"check-census-hooks-complete: {exc}", file=sys.stderr)
        return 1
    if errs:
        print(f"check-census-hooks-complete: {len(errs)} problem(s):\n", file=sys.stderr)
        for e in errs:
            print(f"  - {e}", file=sys.stderr)
        print(
            "\n  Every C, C++ and Rust entry point that creates a node, timer, guard condition\n"
            "  or parameter calls its `nros::census_hooks::on_*` hook, every RMW seam in\n"
            "  nros-rmw-metadata records\n"
            "  the QoS it is handed, and neither adapter spells JSON or a slot itself\n"
            "  (phase-463 W1, issue 1419).",
            file=sys.stderr,
        )
        return 1
    print(
        "check-census-hooks-complete: OK "
        f"({stats['entry_points']} entry points hooked, {stats['rmw_seams']} RMW seams record "
        f"QoS, {stats['hooks']} hooks reach the recorder, layer rule clean; 16 mutations red)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
