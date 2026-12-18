#!/usr/bin/env python3
"""#6820 R7 -- every call into user code inside the executor's hold is classified.

The response-time analysis charges what the executor runs while it holds its
lock: the callbacks, the pass tail's pieces, the contract monitors' reaction
hook and the executor's own chores (RFC-0150 S7.R1, S7.R1-tail,
S7.R1-load). User code reaches the executor through function pointers and
stored closures, so a new call through one is a new cost the analysis does
not count until somebody classifies it. This gate lists every such call site
in the files that hold the lock and fails on one SITES does not classify.

A call site is a call whose callee is not a named function: a parenthesised
expression (`(meta.try_process)(..)`, `(slot.tick)(..)`), or a local or
parameter called by name (`f(&ev, ctx)`, `hook(ctx, arg, self)`). Calls in
`#[cfg(test)]` modules are not read. A site is keyed by its file, its
enclosing function and its callee text, never by line, so moving code does
not move the ledger; two calls with the same key are one entry with a count.

Each entry states its class:

  callback      a registered callback's own dispatch (its C, S7.R1)
  tail-piece    a pass-tail piece: a component tick, a parameter or
                lifecycle request (S7.R1-tail, S7.R1-load)
  reaction-hook the contract monitors' reaction hook (#6714)
  chore         the executor's own work, or a call into nano-ros code
                reached through a pointer (a has-data probe, a drop glue)
  outside-hold  runs with the lock not held (registration, teardown)
  uncharged     user code under the lock the analysis does not count yet;
                its reason names the tracking issue

and why. A site no entry names fails, and so does an entry that names no
site, so the ledger and the code move together.

  python3 scripts/check/check-hold-user-calls.py [--list | --self-test]
"""

from __future__ import annotations

import re
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# The files whose code runs under the executor's hold: the executor's spin
# loop, and the runtime that ticks the components (`run_ticks_for`).
FILES = (
    "packages/core/nros-node/src/executor/spin.rs",
    "packages/api/nros/src/node_runtime.rs",
)

CLASSES = ("callback", "tail-piece", "reaction-hook", "chore", "outside-hold", "uncharged")

SPIN = FILES[0]
RUNTIME = FILES[1]

# (file, enclosing function, callee): (class, count, why). A class may name
# two (`callback|tail-piece`) when one site runs both; `uncharged` names the
# tracking issue of user code the analysis does not count yet.
SITES: dict[tuple[str, str, str], tuple[str, int, str]] = {
    (RUNTIME, "drain_timer_ops", "f"): ("chore", 1, "`apply_timer_ops`'s closure: hands a tick's queued timer ops to the executor"),
    (RUNTIME, "for_each_active_goal", "visit"): ("tail-piece", 1, "a component's own closure, called from its `tick` through `TickCtx`"),
    (RUNTIME, "out_of_line", "f"): ("outside-hold", 1, "one arm of `create_entity`: registration, before the executor spins"),
    (RUNTIME, "try_with_slot_mut", "f"): ("callback|tail-piece", 1, "runs a component's `dispatch` (its callbacks) or its `tick` (`tick_one_cell`, from `run_ticks_for`)"),
    (SPIN, "ask_for_the_rest", "(meta.has_data)"): ("chore", 1, "the entry's own readiness probe, nano-ros code"),
    (SPIN, "call_hazard_reaction", "f"): ("reaction-hook", 1, "the contract monitors' reaction hook, for a detected hazard (#6714)"),
    (SPIN, "call_route_reaction", "f"): ("reaction-hook", 1, "the contract monitors' reaction hook, for a supervised route's deadline (#6714)"),
    (SPIN, "check_deadline_miss", "f"): ("reaction-hook", 2, "a `fault` deadline action: the fault handler, else the reaction hook (#6714)"),
    (SPIN, "declare_parameter_overridden", "fill"): ("chore", 1, "nano-ros's own closure filling a declared slot"),
    (SPIN, "drain_violations", "f"): ("outside-hold", 1, "an application's drain of the violation ring; never from a callback"),
    (SPIN, "drop", "(meta.drop_fn)"): ("outside-hold", 1, "the executor's `Drop`: an entry's drop glue"),
    (SPIN, "drop", "(self.destroy_fn)"): ("outside-hold", 1, "an opaque timer handle's `Drop`"),
    (SPIN, "drop", "(slot.drop)"): ("outside-hold", 1, "the executor's `Drop`: a component's drop trampoline"),
    (SPIN, "epoch_now_us", "f"): ("chore", 1, "the board's wall-clock hook"),
    (SPIN, "flush_violation_reports", "sink"): ("chore", 1, "nano-ros's `/diagnostics` publisher (`nros::contract::publish_violations`), at the end of a pass"),
    (SPIN, "for_each_argv_param_override_on", "f"): ("outside-hold", 1, "startup: `--ros-args` parameter overrides"),
    (SPIN, "merge_mid_pass", "(meta.has_data)"): ("chore", 1, "the entry's own readiness probe, nano-ros code"),
    (SPIN, "next_wake_bound_attributed_us", "(slot.next)"): ("chore", 1, "a port's wake source (`register_wake_source`), asked for its next deadline"),
    (SPIN, "one_piece", "f"): ("tail-piece", 1, "a parameter or lifecycle request served at the end of a pass"),
    (SPIN, "open_on_primary_node", "hook"): ("outside-hold", 1, "startup: the primary-node hook, before any node runs"),
    (SPIN, "owned_prelude", "park"): ("chore", 1, "the port's park hook; it gives the lock up while parked"),
    (SPIN, "pass", "(meta.has_data)"): ("chore", 1, "the entry's own readiness probe, nano-ros code"),
    (SPIN, "pass", "(meta.pre_sample)"): ("chore", 1, "the entry's own pre-sample, nano-ros code"),
    (SPIN, "pass", "(meta.try_process)"): ("callback", 1, "a callback's dispatch"),
    (SPIN, "pass", "try_process"): ("callback", 1, "a callback's dispatch, the band road"),
    (SPIN, "pass", "f"): ("uncharged", 1, "`Trigger::Predicate`, the application's trigger, at the head of every pass: #7140"),
    (SPIN, "pass", "callback"): ("uncharged", 1, "`Trigger::RawPredicate`, a C application's trigger, at the head of every pass: #7140"),
    (SPIN, "put_lc_srv", "create"): ("outside-hold", 1, "registration: a lifecycle service's server"),
    (SPIN, "register_subscription_buffered_raw_msg_info_on", "make"): ("outside-hold", 1, "registration: builds the entry's callback"),
    (SPIN, "register_timer_entry_with", "make"): ("outside-hold", 1, "registration: builds the entry's callback"),
    (SPIN, "release_entry", "(meta.drop_fn)"): ("outside-hold", 1, "an entity's removal through the API: its drop glue"),
    (SPIN, "run_primary_node_hook", "hook"): ("outside-hold", 1, "startup: the primary-node hook, when the first node opens"),
    (SPIN, "run_shutdown_hooks", "(hook.callback)"): ("outside-hold", 1, "shutdown: the hooks run once, after the last spin"),
    (SPIN, "slots_have_work", "(meta.has_data)"): ("chore", 1, "the entry's own readiness probe, nano-ros code"),
    (SPIN, "spin_quantized_timers", "f"): ("outside-hold", 1, "the startup timer-quantization audit"),
    (SPIN, "spin_stop_requested", "query"): ("chore", 1, "the port's stop flag (`set_spin_stop_query`), read between passes"),
    (SPIN, "threaded_spin_trampoline", "(ctx.apply_policy)"): ("outside-hold", 1, "a spawned worker's start: its scheduling policy, before its first pass"),
    (SPIN, "tick_components", "(slot.tick)"): ("tail-piece", 1, "a component's `tick`, through its trampoline"),
    (SPIN, "with_node", "f"): ("outside-hold", 1, "an application's node access through the API"),
    (SPIN, "arm_entity_wake", "register"): ("outside-hold", 1, "registration: arms an entity's async wake"),
    (SPIN, "arm_entry_wake", "register"): ("outside-hold", 1, "registration: arms an entity's async wake"),
    (SPIN, "assemble", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "flush_parameter_events", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "from_session_with", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "mark_sub_created", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "merge_mid_pass", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "now_us", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "open_owning", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "open_with_rmw_in", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "restart_timing", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "route_next_due_us", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "since_last_spin_end_us", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "pass", "c"): ("chore", 3, "the board's clock hook, timing a job"),
    (SPIN, "register_timer_c_capturing_with_info", "callback"): ("callback", 1, "a C timer's callback, inside the closure the entry dispatches"),
    (SPIN, "register_timer_entry", "callback"): ("callback", 1, "a timer's callback, inside the closure the entry dispatches"),
}

KEYWORDS = {
    "if", "while", "for", "match", "return", "loop", "in", "as", "let", "move",
    "unsafe", "fn", "impl", "where", "else", "break", "continue", "mut", "ref",
    "Some", "Ok", "Err", "None", "Box", "Vec", "String", "Self", "self",
    "assert", "debug_assert", "panic", "matches", "write", "writeln", "format",
    "unreachable", "todo", "unimplemented", "core", "alloc", "std", "super",
    "crate", "dyn", "pub", "type", "struct", "enum", "trait", "const", "static",
    "use", "mod", "extern", "true", "false",
}

FN_DECL = re.compile(
    r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?"
    r'(?:extern\s+"[^"]*"\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)'
)
# `(expr)(` where expr is a field path, not a cast or a tuple.
PAREN_CALL = re.compile(r"\(\s*([A-Za-z_][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*)+)\s*\)\s*\(")
BARE_CALL = re.compile(r"(?<![\w.:'!#&])([a-z_][a-z0-9_]*)\s*\(")
def blank(text: str) -> str:
    """`text` with every comment, string and char literal blanked to spaces,
    newlines kept, so a line number still names the source line and nothing
    inside a literal or a comment reads as code."""
    out = list(text)
    i, n = 0, len(text)

    def wipe(a: int, b: int) -> None:
        for k in range(a, b):
            if out[k] != "\n":
                out[k] = " "

    def ident(k: int) -> bool:
        return 0 <= k < n and (text[k].isalnum() or text[k] == "_")

    while i < n:
        c = text[i]
        if text.startswith("//", i):
            j = text.find("\n", i)
            j = n if j < 0 else j
            wipe(i, j)
            i = j
        elif text.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            wipe(i, j)
            i = j
        elif c == "r" and not ident(i - 1) and (m := re.match(r'r(#*)"', text[i:])):
            close = '"' + m.group(1)
            j = text.find(close, i + len(m.group(0)))
            j = n if j < 0 else j + len(close)
            wipe(i + 1, j - 1)
            i = j
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            wipe(i + 1, j)
            i = j + 1
        elif c == "'":
            # A char literal (`'a'`, `'\\n'`, `'{'`); otherwise a lifetime.
            if i + 1 < n and text[i + 1] == "\\":
                j = text.find("'", i + 2)
                j = n if j < 0 else j
                wipe(i + 1, j)
                i = j + 1
            elif i + 2 < n and text[i + 2] == "'":
                wipe(i + 1, i + 2)
                i += 3
            else:
                i += 1
        else:
            i += 1
    return "".join(out)


def code_lines(text: str) -> list[tuple[int, str]]:
    """Each line outside `#[cfg(test)]` modules, with literals and comments
    blanked ([`blank`])."""
    out: list[tuple[int, str]] = []
    skip_depth = None
    depth = 0
    pending_test = False
    for n, line in enumerate(blank(text).split("\n"), 1):
        stripped = line.strip()
        if stripped.startswith("#[cfg(test)]"):
            pending_test = True
            continue
        if pending_test and stripped.startswith("#["):
            continue
        if pending_test:
            pending_test = False
            if re.match(r"(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{", stripped) and skip_depth is None:
                skip_depth = depth
        opens, closes = line.count("{"), line.count("}")
        if skip_depth is None:
            out.append((n, line))
        depth += opens - closes
        if skip_depth is not None and depth <= skip_depth:
            skip_depth = None
    return out


def defined_fns(text: str) -> set[str]:
    return {m.group(1) for line in text.splitlines() if (m := FN_DECL.match(line))}


def sites(text: str) -> list[tuple[str, str, int]]:
    """(enclosing function, callee, line) of every call site in `text`."""
    named = defined_fns(text) | KEYWORDS
    # The names a `use` brings into scope: each item's last segment or its
    # alias, never a module on the way (`use a::callback::{f}` imports `f`).
    imported = set()
    for use in re.findall(r"\buse\b([^;]*);", blank(text), re.S):
        for item in re.split(r"[{},]", use):
            item = item.strip()
            if " as " in item:
                item = item.split(" as ")[-1]
            name = item.split("::")[-1].strip()
            if re.fullmatch(r"[a-z_][a-z0-9_]*", name):
                imported.add(name)
    # Each function's lines, so a closure it defines itself is told from a
    # pointer it was handed.
    bodies: list[tuple[str, list[tuple[int, str]]]] = [("<module>", [])]
    in_attr = 0
    for n, line in code_lines(text):
        stripped = line.strip()
        # An attribute (`#[cfg(..)]`, `#[derive(..)]`) calls nothing; one
        # may span lines.
        if in_attr or stripped.startswith("#[") or stripped.startswith("#!["):
            in_attr += line.count("[") - line.count("]")
            in_attr = max(in_attr, 0)
            continue
        if m := FN_DECL.match(line):
            bodies.append((m.group(1), []))
            # The declaration's own name and its parameter list are no call.
            line = line[m.end():]
            line = line[line.find(")") + 1:] if "(" in line else line
        bodies[-1][1].append((n, line))
    out = []
    for fn, lines in bodies:
        body = "\n".join(l for _, l in lines)
        closures = set(re.findall(
            r"\blet\s+(?:mut\s+)?([a-z_][a-z0-9_]*)\s*(?::[^=;]*)?=\s*(?:move\s*)?\|", body))
        for n, line in lines:
            for m in PAREN_CALL.finditer(line):
                out.append((fn, f"({m.group(1)})", n))
            for m in BARE_CALL.finditer(line):
                name = m.group(1)
                # A path call (`x::f(`), a method (`.f(`) or a macro (`f!(`)
                # is excluded by the lookbehind; a named or imported function
                # and a closure this function defines are not pointers.
                if name in named or name in imported or name in closures:
                    continue
                out.append((fn, name, n))
    return out


def scan(read=lambda f: (ROOT / f).read_text()) -> tuple[list[str], Counter]:
    """Unclassified sites and miscounted or stale entries; the counts found."""
    found: Counter = Counter()
    where: dict[tuple[str, str, str], int] = {}
    for f in FILES:
        for fn, callee, n in sites(read(f)):
            key = (f, fn, callee)
            found[key] += 1
            where.setdefault(key, n)
    bad = []
    for key, count in sorted(found.items()):
        entry = SITES.get(key)
        f, fn, callee = key
        if entry is None:
            bad.append(f"{f}:{where[key]}: `{callee}` in `{fn}` is not classified")
        elif entry[1] != count:
            bad.append(f"{f}: `{callee}` in `{fn}`: {count} call(s), SITES says {entry[1]}")
    for key, (cls, _, why) in SITES.items():
        if any(c not in CLASSES for c in cls.split("|")):
            bad.append(f"{key}: unknown class `{cls}`")
        if cls == "uncharged" and not re.search(r"#\d+", why):
            bad.append(f"{key}: an uncharged site names its tracking issue")
        if not why.strip():
            bad.append(f"{key}: no reason")
        if key not in found:
            bad.append(f"{key[0]}: `{key[2]}` in `{key[1]}` is in SITES and no longer called")
    return bad, found


def self_test() -> None:
    src = (
        "fn spin(meta: &Meta, hook: Option<(H, *mut u8)>) {\n"
        "    let n = helper(1);\n"
        "    unsafe { (meta.try_process)(p, 0, 0) };\n"
        "    if let Some((f, ctx)) = hook { unsafe { f(&ev, ctx) } }\n"
        "    // (meta.drop_fn)(p) in a comment\n"
        '    let s = "(a.b)(c)";\n'
        "    x.method(1); path::call(2); m!(3);\n"
        "}\n"
        "fn helper(x: u8) -> u8 { x }\n"
        "#[cfg(test)]\nmod tests {\n    fn t() { (meta.tick)(1) }\n}\n"
        "fn after() { (slot.tick)(s, e) }\n"
    )
    got = [(fn, c) for fn, c, _ in sites(src)]
    assert got == [("spin", "(meta.try_process)"), ("spin", "f"), ("after", "(slot.tick)")], got
    # A `/*` in a line comment or a string opens no block comment.
    tail = "fn later(slot: S) { (slot.drop)(s) }\n"
    assert sites("/// srv/* here\n" + tail) == [("later", "(slot.drop)", 2)]
    assert sites('fn g() { let p = "a/*"; }\n' + tail) == [("later", "(slot.drop)", 2)]
    # Prose in a string that spans lines is no call.
    assert sites('fn g() { log!("a full (b)\\\n  message(s) here"); }\n' + tail) \
        == [("later", "(slot.drop)", 3)]
    assert sites("fn g<'a>(x: &'a u8) { let c = '{'; }\n" + tail) == [("later", "(slot.drop)", 2)]
    # A module on a `use` path is no import of a local of that name.
    assert sites("use a::callback::{x, y as z};\nfn p(callback: F) { callback(1); z(2); }\n") \
        == [("p", "callback", 2)]
    # A seeded unclassified call fails, and a classified one passes.
    global SITES, FILES
    saved = (SITES, FILES)
    try:
        FILES = ("x.rs",)
        SITES = {}
        bad, _ = scan(lambda f: src)
        assert any("`(meta.try_process)` in `spin` is not classified" in b for b in bad), bad
        SITES = {
            ("x.rs", "spin", "(meta.try_process)"): ("callback", 1, "a callback"),
            ("x.rs", "spin", "f"): ("reaction-hook", 1, "the hook"),
            ("x.rs", "after", "(slot.tick)"): ("tail-piece", 1, "a tick"),
        }
        assert scan(lambda f: src)[0] == []
        # A second call at a classified key is a new site too.
        bad, _ = scan(lambda f: src + "fn after() { (slot.tick)(s, e) }\n")
        assert any("2 call(s), SITES says 1" in b for b in bad), bad
        # An entry whose site is gone fails.
        bad, _ = scan(lambda f: src.replace("(slot.tick)(s, e)", "0"))
        assert any("no longer called" in b for b in bad), bad
        # An uncharged site names its issue.
        SITES[("x.rs", "spin", "f")] = ("uncharged", 1, "not counted")
        assert any("names its tracking issue" in b for b in scan(lambda f: src)[0])
    finally:
        SITES, FILES = saved
    # The negative control on the real files: a pointer call seeded into the
    # executor's pass is found and fails, so the gate is not blind to them.
    spin = (ROOT / FILES[0]).read_text()
    head = re.search(r"\n(\s*)(?:pub\(crate\)\s+)?unsafe fn pass\b[^{]*\{\n", spin)
    assert head, "`Executor::pass` not found: the negative control has no site"
    seeded = spin[:head.end()] + "        unsafe { (meta.seeded_hook)(data_ptr) };\n" + spin[head.end():]
    bad, _ = scan(lambda f: seeded if f == FILES[0] else (ROOT / f).read_text())
    assert any("`(meta.seeded_hook)` in `pass` is not classified" in b for b in bad), bad


def main() -> int:
    self_test()
    if "--self-test" in sys.argv:
        print("check-hold-user-calls: self-test OK")
        return 0
    bad, found = scan()
    if "--list" in sys.argv:
        for (f, fn, callee), count in sorted(found.items()):
            cls = SITES.get((f, fn, callee), ("UNCLASSIFIED",))[0]
            print(f"{cls:14} {count}  {f} {fn} {callee}")
        return 0
    if bad:
        print("check-hold-user-calls: a call through a pointer in the executor's hold is not "
              "classified (#6820 R7):", file=sys.stderr)
        for b in bad:
            print(f"  {b}", file=sys.stderr)
        print("  Add it to SITES in scripts/check/check-hold-user-calls.py with its class and "
              "why; if it runs user code under the lock, RFC-0150 S7.R1 must charge it.",
              file=sys.stderr)
        return 1
    print(f"check-hold-user-calls: OK ({len(SITES)} classified sites)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
