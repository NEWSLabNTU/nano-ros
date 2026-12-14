#!/usr/bin/env python3
"""Worst-case stack depth of a thread role, from the compiler's own frames — issue 2400.

A thread that runs nano-ros needs a minimum stack, and three places used to
state that minimum three ways: computed from a value size
(`NROS_EXECUTOR_MAIN_STACK_MIN`), hand-set from one peak
(`NROS_RUST_MAIN_STACK_FLOOR`), and a measured FreeRTOS high-water mark. None
followed the frames the thread actually runs, so a gate could accept a thread
that overflows (issue 2398 measured the computed floor at a quarter of the open
path's need on fmu-v6x).

This tool takes the frames and the call graph from the build output and sums
the deepest path from a role's ROOTS:

  * FRAMES: each function's frame, from an object's `.stack_sizes` section
    (rustc `-Z emit-stack-sizes`, clang `-fstack-size-section`), or from GCC
    `-fstack-usage` `.su` files for C built by GCC (zenoh-pico and friends).
  * DIRECT EDGES: every relocation inside a function's code that names a
    function symbol. That includes address-taken references made from code,
    which over-counts — the safe direction.
  * INDIRECT CALLS: a call through a register (`blx rN`, `jalr`, `blr`,
    `call *`) cannot be followed statically. Each one is COUNTED, never skipped.
    `--indirect=fold` charges each such site the deepest path among the
    functions whose address is taken from DATA (vtables, callback tables) in
    the inputs — sound when the backend's archive is an input, because that is
    where its vtable lives. `--indirect=allowance:<bytes>` charges a stated
    number instead. With neither, the result is refused while indirect sites
    are on the path, because a direct-only sum UNDER-counts (issue 2398: ~70
    vtable calls on the open path).
  * RECURSION: a cycle on a root's path has no static bound. It is refused,
    naming the cycle, unless `--recursion-allowance <bytes>` states one.

A function reached with no frame from any input is refused by name: a missing
frame would silently count as zero.

Usage:
  nros-stack-floor.py --role OPEN=nros_cpp_init --role SPIN=nros_cpp_spin_once \\
      [--su DIR]... [--indirect fold|allowance:N] [--margin PCT] \\
      [--emit-defines] [--json] INPUT.a|INPUT.o ...
  nros-stack-floor.py --self-test

Tools: `llvm-readobj` and `llvm-objdump` from the pinned toolchain's
`llvm-tools` component (found via `rustc --print sysroot`), or `--llvm-bin`.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
import sys
import dataclasses
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
from build_walk import build_files, glob_paths  # noqa: E402  the one walk of build output
import stack_builtins  # noqa: E402  phase-557 W9b: a toolchain archive's measured frames
import site_channels  # noqa: E402  phase-557 W7f: which functions a call site can hold
import exact_walk  # noqa: E402  phase-557 W7f Checkpoint 2: the exact search, measured

# Phase-557 W7f Checkpoint 2 (a measurement, NROS_STACK_W7F_CHECKPOINT): the
# graph before indirect binding and the IR the bind read.
_W7F: dict = {}

# ---------------------------------------------------------------------------
# The graph and the walk (pure; the self-test drives these directly)
# ---------------------------------------------------------------------------


@dataclass
class Graph:
    frames: dict[str, int] = field(default_factory=dict)
    # caller -> callees (direct)
    edges: dict[str, set[str]] = field(default_factory=dict)
    # function -> number of indirect call sites in its code
    indirect_sites: dict[str, int] = field(default_factory=dict)
    # issue 2653: the object (`archive(member)` or file) each function with
    # machine-level indirect sites was disassembled from, so a site the bind
    # cannot type is listed by translation unit.
    site_objects: dict[str, str] = field(default_factory=dict)
    # functions whose address is taken from a data section
    address_taken: set[str] = field(default_factory=set)
    # issue 2402 (`--indirect bind`) — a function whose address CODE loads
    # (a non-call relocation in a text section: `movw`/`movt`, a literal pool).
    # Kept apart from `address_taken`, which the fold modes and every measured
    # allowance were computed over.
    code_taken: set[str] = field(default_factory=set)
    # issue 2402 — functions whose address an object WITHOUT codegen IR takes
    # (C, compiled by GCC), in data or in code: what a C call site can hold
    # besides a pointer Rust handed it.
    c_taken: set[str] = field(default_factory=set)
    # every symbol that is a FUNCTION in some input (defined or frame-known)
    functions: set[str] = field(default_factory=set)
    # names that share one address in one section (GCC identical-code
    # folding, `#[export_name]` aliases): one body, one frame
    alias_groups: list[set[str]] = field(default_factory=list)
    # g++ writes a C++ TU's `.su` line as a SIGNATURE (`void app_main()`,
    # `int ns::f(int)`), not a symbol: name(args) -> bytes, matched to the
    # symbol table by `resolve_cxx_su_frames`.
    su_signatures: dict[str, int] = field(default_factory=dict)
    # issue 2506 — a LOCAL function's node name -> its symbol name. Two
    # codegen units may each define `OUTLINED_FUNCTION_0` (LLVM's machine
    # outliner, at opt-level `s`/`z`), different bodies under one name.
    # `load_object` keys each local by `local_key`; `separate_locals` then
    # keeps apart only those, and walks every other local by name.
    locals: dict[str, str] = field(default_factory=dict)
    # issue 2784 -- `--indirect bind`: the tier of every call edge bind ADDED
    # (one that was not already a direct call), `(caller, callee) -> tier`.
    # `slot` is a vtable slot's own functions; every other tier (`type`, `any`,
    # `c_type`, `machine`) is an over-approximation, so a path through one is
    # an upper bound of unknown looseness (issue 2658), not a size to set.
    bound_tiers: dict[tuple[str, str], str] = field(default_factory=dict)


# Most precise first: an edge two tiers bound keeps the more precise one.
_TIER_RANK = {"slot": 0, "channel": 1, "c_type": 1, "type": 2, "machine": 3, "any": 4}
# An `[[observed]]` row's `upper_bound` (issue 2783): the edge that makes its
# `static` an upper bound, so the row's stack is sized from its `peak`.
_UPPER_BOUND = re.compile(r"^\S+ -> \S+ \((channel|c_type|type|machine|any)\)$")


def note_bound(g: "Graph", direct: dict[str, set[str]], caller: str, callees, tier: str) -> None:
    """Record `tier` for each bound edge `caller -> callee` that is not a direct
    call (`direct`: the edges before bind ran)."""
    have = direct.get(caller, ())
    for t in callees:
        if t in have:
            continue
        k = (caller, t)
        was = g.bound_tiers.get(k)
        if was is None or _TIER_RANK[tier] < _TIER_RANK[was]:
            g.bound_tiers[k] = tier


def upper_bound_edge(g: "Graph", chain: list[str]) -> tuple[str, str, str] | None:
    """The first edge of `chain` that bind added at a tier looser than a vtable
    slot: (caller, callee, tier). None when every edge is a direct call or
    slot-bound, so the path's depth is a size the code can reach."""
    for a, b in zip(chain, chain[1:]):
        t = g.bound_tiers.get((a, b))
        if t is not None and t != "slot":
            return a, b, t
    return None


class WalkRefused(Exception):
    """A walk that cannot state a floor. `path`, when there is one, is how far
    it got: the deepest path it summed before refusing, with every missing
    frame counted as 0, so a LOWER bound (issue 2818). A refused walk of an
    unmeasured image is not enforced, but a lower bound already over the
    image's stack is a certain overflow, and the warning says so."""

    def __init__(self, msg: str, path: "Path_ | None" = None):
        super().__init__(msg)
        self.path = path

    def __reduce__(self):
        return (WalkRefused, (self.args[0], self.path))


@dataclass
class Path_:
    depth: int
    chain: list[str]
    indirect: int  # indirect sites on the path that were charged


def expand_roots(g: Graph, roots: str) -> list[str]:
    """A role's roots, from `root[,root...]`.

    A plain root is a symbol, used as written. A `~text` root is every
    function whose symbol CONTAINS `text`, for a thread entry that is a
    generic Rust function: each instance has its own mangled name, and the
    name of the item is the only part a caller can state. The deepest one
    sets the role's floor, as with any list of roots. A `~` root that matches
    nothing is refused rather than dropped, so a renamed entry cannot turn
    the walk into a pass."""
    out: list[str] = []
    known = g.functions | set(g.frames)
    optional = [r for r in roots.split(",") if r.startswith("?")]
    if optional:
        # `?sym`: a root the link may not have (issue 2784: a board names the
        # trampoline of each runner it has; an image links one). Dropped when
        # absent, and refused only when every root of the role is.
        def here(r: str) -> bool:
            r = r[1:]
            if r.startswith("~"):
                return any(r[1:] and r[1:] in fn for fn in known)
            return r in known
        present = [r for r in roots.split(",") if not r.startswith("?") or here(r)]
        if not present:
            raise WalkRefused(f"none of the roots `{roots}` is in the inputs; the thread "
                              "entry was renamed, or its code is not among the inputs")
        roots = ",".join(r.lstrip("?") for r in present)
    for root in roots.split(","):
        if root.startswith("~"):
            text = root[1:]
            hits = sorted(fn for fn in known if text and text in fn)
            if not hits:
                raise WalkRefused(f"no function in the inputs has `{text}` in its name "
                                  f"(root `{root}`); the thread entry was renamed, or its "
                                  "code is not among the inputs")
            out.extend(h for h in hits if h not in out)
        elif root not in out:
            out.append(root)
    return out


# A Rust crate disambiguator (`Cs<base62>_`, v0 mangling) or a legacy symbol
# hash (`17h<16 hex>E`): they change with the project's path, never the code.
_CRATE_HASH = re.compile(r"Cs[0-9A-Za-z]{4,}_|17h[0-9a-f]{16}E")
# The edge orders a walk is taken in; the reported depth is the deepest. See
# `worst_path` for why the order matters (issue 2550).
# `NROS_STACK_WALK_ORDERS` overrides how many (phase-557 W9c measures the band
# at 8 and 64); `NROS_STACK_WALK_PER_ORDER=1` prints each order's depth.
WALK_ORDERS = tuple(range(int(os.environ.get("NROS_STACK_WALK_ORDERS") or 8)))


# The project's own name, as `--name-token` states it (the workspace's
# directory name). It reaches symbols through the packages `nros new` derives
# from it (`__nros_c_component_<name>_node_configure`, a `<len><name>_node`
# Rust crate), so two projects from one template differ in those names only.
NAME_TOKENS: list[str] = []


def _mask_names(name: str) -> str:
    """`name` with each NAME_TOKENS occurrence (and a v0 length prefix before
    it) replaced by `<P>`, at identifier boundaries only."""
    for tok in NAME_TOKENS:
        name = re.sub(r"(?<![A-Za-z0-9])\d*" + re.escape(tok) + r"(?![A-Za-z0-9])", "<P>", name)
    return name


class _V0:
    """Just enough of Rust's v0 mangling to rewrite a symbol with every
    back-reference inlined and every crate disambiguator dropped. A
    back-reference (`B<base62>_`) is a BYTE OFFSET into the symbol, so it
    moves whenever a crate hash before its target changes length: one function
    read `...KB1H_` in one checkout and `...KB1I_` in another, which was
    enough to reorder the walk and move the mps2 talker's depth by 2,972 B.
    Raises ValueError on anything it does not parse."""
    BASIC = set("abcdefhijlmnopstuvxyz")

    def __init__(self, s: str):
        self.s, self.i, self.depth = s, 0, 0

    def peek(self) -> str:
        return self.s[self.i] if self.i < len(self.s) else ""

    def eat(self, c: str) -> bool:
        if self.peek() == c:
            self.i += 1
            return True
        return False

    def b62(self) -> int:
        if self.eat("_"):
            return 0
        n = 0
        while (c := self.peek()) and c != "_":
            if not c.isalnum():
                raise ValueError(c)
            n = n * 62 + (int(c) if c.isdigit() else
                          ord(c) - 87 if c.islower() else ord(c) - 29)
            self.i += 1
        if not self.eat("_"):
            raise ValueError("base62")
        return n + 1

    def backref(self, prod) -> str:
        at = self.b62()
        if at >= self.i or self.depth > 64:
            raise ValueError("backref")
        here, self.i = self.i, at
        self.depth += 1
        try:
            return prod()
        finally:
            self.depth -= 1
            self.i = here

    def ident(self, keep_dis: bool = True) -> str:
        dis = ""
        if self.eat("s"):
            n = self.b62()
            dis = f"s{n}_" if keep_dis else ""
        return dis + self.raw_ident()

    def raw_ident(self) -> str:
        u = "u" if self.eat("u") else ""
        j = self.i
        if self.eat("0"):
            pass  # a decimal number with a leading 0 is exactly 0
        else:
            while self.peek().isdigit():
                self.i += 1
        if j == self.i:
            raise ValueError("ident")
        n = int(self.s[j:self.i])
        self.eat("_")
        if self.i + n > len(self.s):
            raise ValueError("ident length")
        out = self.s[self.i:self.i + n]
        self.i += n
        # `.` before each identifier keeps the name mask's boundary rule true
        # on the rewritten text (`C12c_after_node` would hide the name).
        return f".{u}{n}{out}"

    def path(self) -> str:
        c = self.peek()
        self.i += 1
        if c == "C":
            return "C" + self.ident(keep_dis=False)
        if c == "M":
            return "M" + self.impl_path() + self.type()
        if c == "X":
            return "X" + self.impl_path() + self.type() + self.path()
        if c == "Y":
            return "Y" + self.type() + self.path()
        if c == "N":
            ns = self.peek()
            self.i += 1
            return "N" + ns + self.path() + self.ident()
        if c == "I":
            out = "I" + self.path()
            while not self.eat("E"):
                out += self.generic_arg()
            return out + "E"
        if c == "B":
            return self.backref(self.path)
        raise ValueError(f"path {c!r}")

    def impl_path(self) -> str:
        dis = f"s{self.b62()}_" if self.eat("s") else ""
        return dis + self.path()

    def generic_arg(self) -> str:
        if self.eat("L"):
            return f"L{self.b62()}_"
        if self.eat("K"):
            return "K" + self.const()
        return self.type()

    def const(self) -> str:
        if self.eat("p"):
            return "p"
        if self.eat("B"):
            return self.backref(self.const)
        t = self.type()
        n = "n" if self.eat("n") else ""
        j = self.i
        while self.peek() in "0123456789abcdef" and self.peek():
            self.i += 1
        if not self.eat("_"):
            raise ValueError("const")
        return t + n + self.s[j:self.i]

    def binder(self) -> str:
        return f"G{self.b62()}_" if self.eat("G") else ""

    def type(self) -> str:
        c = self.peek()
        if c in self.BASIC:
            self.i += 1
            return c
        if c in "CMXYNI":
            return self.path()
        self.i += 1
        if c == "B":
            return self.backref(self.type)
        if c == "A":
            return "A" + self.type() + self.const()
        if c in "SPO":
            return c + self.type()
        if c in "RQ":
            lt = f"L{self.b62()}_" if self.eat("L") else ""
            return c + lt + self.type()
        if c == "T":
            out = "T"
            while not self.eat("E"):
                out += self.type()
            return out + "E"
        if c == "F":
            out = "F" + self.binder() + ("U" if self.eat("U") else "")
            if self.eat("K"):
                out += "K" + ("C" if self.eat("C") else self.raw_ident())
            while not self.eat("E"):
                out += self.type()
            return out + "E" + self.type()
        if c == "D":
            out = "D" + self.binder()
            while not self.eat("E"):
                out += self.path()
                while self.eat("p"):
                    out += "p" + self.raw_ident() + self.type()
            if not self.eat("L"):
                raise ValueError("dyn lifetime")
            return out + f"EL{self.b62()}_"
        raise ValueError(f"type {c!r}")


def _canon_v0(name: str) -> str | None:
    """`name` with back-references inlined and crate hashes dropped, when it
    is a v0 symbol this parser reads to the end; else None."""
    if not name.startswith("_R"):
        return None
    v = _V0(name[2:])
    try:
        while v.peek().isdigit():  # an encoding version
            v.i += 1
        out = v.path()
        if v.i < len(v.s) and v.peek() in "CMXYNIB":
            # The instantiating crate is dropped: which crate's copy of a
            # shared generic survives the link depends on the crate hashes.
            v.path()
        return "_R" + out
    except (ValueError, IndexError, RecursionError):
        return None


def _order_key(order: int, g: "Graph | None" = None):
    """The order callees are tried in. Keyed on the name WITHOUT crate hashes
    and without the project's own name, so two projects built from one
    template at different paths (issue 2521's class) or under different names
    walk in the same order, and seeded per `order`.

    Names that agree once canonical (two copies of one generic, `drop_glue<T>`
    as `.276` in one checkout and `.278` in another) are told apart by what
    they ARE, their frame and their callees' canonical names, never by the raw
    name: LLVM's local suffixes are numbered differently in two checkouts, and
    a raw tie-break moved the nucleo action server's walk by 8 B. Only copies
    alike in all of that fall to the raw name, and their order cannot change
    the walk."""
    canon: dict[str, str] = {}

    def norm_of(name: str) -> str:
        n = canon.get(name)
        if n is None:
            n = canon[name] = _mask_names(_canon_v0(name) or _CRATE_HASH.sub("Cs_", name))
        return n

    def shape(name: str) -> tuple:
        if g is None:
            return ()
        return (g.frames.get(name, -1),
                tuple(sorted(norm_of(c) for c in g.edges.get(name, ()))))

    def key(name: str):
        norm = norm_of(name)
        if order == 0:
            return (norm, shape(name), name)
        return (hashlib.sha256(f"{order}:{norm}".encode()).digest(), norm, shape(name), name)
    return key


def worst_path(g: Graph, root: str, *, indirect_charge: int | None,
               recursion_allowance: int | None,
               externals: set[str] | None = None,
               cuts: tuple[str, ...] = (), order: int = 0) -> Path_:
    """Deepest path from `root`. `indirect_charge` is the bytes charged at a
    function with indirect sites (None = refuse when one is reached).
    `externals` are callees with no definition in any input that the caller
    has accepted as leaves of known cost 0 (e.g. libc memset intrinsics).

    In a call graph with cycles this is a HEURISTIC, not a bound (issue
    2550): a function first reached with an ancestor on the stack caches a
    depth that leaves out every path through that ancestor, and the cache is
    reused from routes where that ancestor is not on the stack. The answer
    therefore depends on the order callees are tried in (`order`), and the
    bound walk's indirect edges close one large cycle. `walk_deepest` takes
    the deepest over the fixed `WALK_ORDERS`."""
    externals = externals or set()
    okey = _order_key(order, g)
    memo: dict[str, Path_] = {}
    on_stack: list[str] = []
    missing: set[str] = set()
    cycles: list[list[str]] = []
    refused_indirect: list[str] = []

    # The walk is a depth-first search as deep as the call graph, and a real
    # image's graph is deeper than CPython's recursion limit (an S32Z Zephyr
    # image's ran past 1000 frames). So `step` is a generator that YIELDS the
    # callee it needs and receives that callee's path, and `visit` drives the
    # generators from an explicit stack: the same search, in the same order,
    # with the same memo and on-stack state, and no Python recursion.
    def step(fn: str):
        if fn in memo:
            return memo[fn]
        if fn in on_stack:
            cyc = on_stack[on_stack.index(fn):] + [fn]
            cycles.append(cyc)
            return Path_(recursion_allowance or 0, [fn + " (recursion)"], 0)
        frame = g.frames.get(fn)
        if frame is None:
            if fn in externals:
                return Path_(0, [fn + " (external, 0)"], 0)
            missing.add(fn)
            return Path_(0, [fn + " (NO FRAME)"], 0)
        if any(c in fn for c in cuts):
            p = Path_(frame, [fn + " (cut)"], 0)
            memo[fn] = p
            return p
        on_stack.append(fn)
        best = Path_(0, [], 0)
        for callee in sorted(g.edges.get(fn, ()), key=okey):
            if callee == fn and callee not in on_stack[:-1]:
                # direct self-recursion
                cycles.append([fn, fn])
                sub = Path_(recursion_allowance or 0, [fn + " (recursion)"], 0)
            else:
                sub = yield callee
            if sub.depth > best.depth:
                best = sub
        n_ind = g.indirect_sites.get(fn, 0)
        if n_ind:
            if indirect_charge is None:
                refused_indirect.append(fn)
            elif indirect_charge > best.depth:
                best = Path_(indirect_charge, [f"<indirect x{n_ind}>"], n_ind)
        on_stack.pop()
        p = Path_(frame + best.depth, [fn] + best.chain, best.indirect + (n_ind if indirect_charge else 0))
        memo[fn] = p
        return p

    def visit(fn: str) -> Path_:
        frames = [step(fn)]
        sent = None
        while True:
            try:
                callee = frames[-1].send(sent)
            except StopIteration as done:
                frames.pop()
                sent = done.value
                if not frames:
                    return sent
                continue
            frames.append(step(callee))
            sent = None

    if root not in g.frames and root not in g.functions:
        raise WalkRefused(f"root `{root}` is not a function in any input")
    p = visit(root)
    problems = []
    if missing:
        problems.append("functions reached with no frame in any input (a missing "
                        "frame would count as 0): " + ", ".join(sorted(missing)[:20])
                        + (" ..." if len(missing) > 20 else "")
                        + "".join(f"\n      {fn}: {BUILTIN_HINTS[fn]}"
                                  for fn in sorted(missing)[:20] if fn in BUILTIN_HINTS))
        for hint in (cache_hint_problem(set(missing)), non_c_frameless_problem(set(missing))):
            if hint:
                problems.append(hint)
    if cycles and recursion_allowance is None:
        shown = "; ".join(" -> ".join(c) for c in cycles[:5])
        problems.append(f"recursion has no static bound ({len(cycles)} cycle(s): {shown}); "
                        "state one with --recursion-allowance <bytes>")
    if refused_indirect:
        problems.append(f"{len(refused_indirect)} function(s) on the path call through a "
                        "register, which a direct-only sum under-counts: "
                        + ", ".join(sorted(set(refused_indirect))[:10])
                        + "; pass --indirect fold (with the backend archive as an "
                        "input) or --indirect allowance:<bytes>")
    if problems:
        raise WalkRefused(f"root `{root}`:\n  - " + "\n  - ".join(problems), path=p)
    return p


def reached_edges(g: Graph, root: str, cuts: tuple[str, ...] = ()) -> dict[str, set[str]]:
    """The call edges reached from `root`; a `cuts` match calls nothing."""
    edges: dict[str, set[str]] = {}
    seen, todo = {root}, [root]
    while todo:
        fn = todo.pop()
        outs = set() if any(c in fn for c in cuts) else set(g.edges.get(fn, ()))
        edges[fn] = outs
        for c in outs:
            if c not in seen:
                seen.add(c)
                todo.append(c)
    return edges


# Phase-592 W4: the exact search's budget, in node expansions per root. A
# count, never a time, so the answer is the same on every host.
EXACT_BUDGET = int(os.environ.get("NROS_STACK_EXACT_BUDGET") or 10**7)


def walk_basis(g: Graph, root: str, *, recursion_allowance: int | None,
               cuts: tuple[str, ...] = (), budget: int | None = None) -> dict:
    """Phase-592 W4 (RFC-0143 D3, D3b): the walk's answer from `root`.

    The exact deepest simple path when the search finishes within `budget`
    expansions (`basis` "exact"); the sound per-cycle bound otherwise
    (`basis` "cycle_bound"). Both count each function once (A2); the bound
    always runs first, because it is what refuses direct recursion that no
    allowance states (WalkRefused).

    Returns {"depth", "basis", "expansions", "largest_cycle", "bound",
    "direct_cycles"}."""
    cb = cycle_bound(g, root, recursion_allowance=recursion_allowance, cuts=cuts)
    extra = (recursion_allowance or 0) * len(cb["direct_cycles"])
    ex = exact_walk.deepest_simple(reached_edges(g, root, cuts), g.frames, root,
                                   EXACT_BUDGET if budget is None else budget, float("inf"))
    if ex["finished"] and ex["depth"] is not None:
        depth, basis = ex["depth"] + extra, "exact"
    else:
        depth, basis = cb["depth"], "cycle_bound"
    return {"depth": depth, "basis": basis, "expansions": ex["expansions"],
            "largest_cycle": cb["largest"], "bound": cb["depth"],
            "direct_cycles": cb["direct_cycles"]}


def cycle_bound(g: Graph, root: str, *, recursion_allowance: int | None,
                cuts: tuple[str, ...] = ()) -> dict:
    """Phase-592 W4 (RFC-0143 D3b): the sound per-cycle bound from `root`.

    Over the call graph reached from `root` (a `cuts` match keeps its own
    frame and calls nothing; a missing frame counts 0, which `worst_path`
    refuses before this is reached), condense into strongly connected
    components and take, in reverse topological order,

        B(C) = sum of the frames in C + max over successor components of B

    It is an upper bound on any stack that follows the graph's edges (A1) and
    holds no function twice (A2). A component held together by DIRECT edges
    alone (the code recurses, whatever the binding) breaks A2 by
    construction: it is refused unless `recursion_allowance` states the bytes
    to add for it, which are then added once per such component.

    Returns {"depth", "components", "largest", "direct_cycles": [[fn, ...]]},
    or raises WalkRefused naming a direct cycle no allowance covers."""
    edges = reached_edges(g, root, cuts)
    comps = exact_walk.sccs(edges, root)  # reverse topological: callees first
    comp_of = {fn: i for i, c in enumerate(comps) for fn in c}
    best: dict[int, int] = {}
    direct_cycles: list[list[str]] = []
    largest = 0
    for i, members in enumerate(comps):
        mset = set(members)
        cyclic = len(members) > 1 or members[0] in edges.get(members[0], ())
        own = sum(g.frames.get(f, 0) for f in members)
        if cyclic:
            largest = max(largest, len(members))
            direct = {f: {c for c in edges.get(f, ()) if c in mset
                          and (f, c) not in g.bound_tiers} for f in members}
            direct["\0all"] = mset  # a virtual root reaching every member, once
            dcyc = sorted(tuple(sorted(c)) for c in exact_walk.sccs(direct, "\0all")
                          if "\0all" not in c
                          and (len(c) > 1 or c[0] in direct.get(c[0], ())))
            if dcyc:
                direct_cycles.extend(list(c) for c in dcyc)
                if recursion_allowance is None:
                    shown = "; ".join(" -> ".join(c) for c in dcyc[:5])
                    raise WalkRefused(
                        f"root `{root}`: recursion through direct calls has no static bound "
                        f"({shown}); state one with --recursion-allowance <bytes>")
                own += recursion_allowance * len(dcyc)
        succ = {comp_of[c] for f in members for c in edges.get(f, ()) if comp_of[c] != i}
        best[i] = own + max((best[j] for j in succ), default=0)
    return {"depth": best[comp_of[root]], "components": len(comps), "largest": largest,
            "direct_cycles": direct_cycles}


_JOBSERVER_FIFO = re.compile(r"--jobserver-auth=fifo:(\S+)")


def jobserver_fifo(env=os.environ) -> str | None:
    """The FIFO of the shared jobserver token pool this process runs under
    (`scripts/build/jobserver-pool.sh`, make 4.4's `--jobserver-auth=fifo:`),
    if any. Issue 2414: the walk's orders draw on it, so concurrent walks never
    oversubscribe the host."""
    for k in ("MAKEFLAGS", "CARGO_MAKEFLAGS"):
        m = _JOBSERVER_FIFO.search(env.get(k, ""))
        if m and os.path.exists(m.group(1)):
            return m.group(1)
    return None


class _Tokens:
    """Up to `want` jobserver tokens, taken without blocking (a process holds
    one implicitly, so a pool with none free walks serially), and given back
    on exit, whatever happens."""

    def __init__(self, fifo: str | None, want: int):
        self.fd: int | None = None
        self.held = b""
        if fifo is None or want <= 0:
            return
        try:
            self.fd = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)
        except OSError:
            self.fd = None
            return
        while len(self.held) < want:
            try:
                b = os.read(self.fd, 1)
            except BlockingIOError:
                break
            if not b:
                break
            self.held += b

    def __enter__(self):
        return len(self.held)

    def __exit__(self, *exc):
        if self.fd is not None:
            if self.held:
                os.write(self.fd, self.held)
            os.close(self.fd)
        return False


_PAR: dict = {}


def _walk_one_order(o: int):
    try:
        return ("ok", worst_path(_PAR["g"], _PAR["root"], order=o, **_PAR["kw"]))
    except WalkRefused as e:
        return ("refused", e)


# Issue 2414 (2) -- a walk already done is not done again. The key holds every
# input that can move the answer; a stale entry would state a WRONG floor,
# the unsafe direction. Set by `main` (the table, flags and toolchain), so a
# self-test or an import never writes the user's cache unless it asks to.
_WALK_CACHE_CTX: dict = {}
# Arguments that name WHERE inputs and outputs are, not what the walk is: the
# inputs' content is in the graph, and the table's bytes are keyed apart.
WALK_CACHE_PATH_ARGS = frozenset({
    "inputs", "link_map", "link_dir", "cfi_elf", "report", "llc_cache", "su",
    "bitcode_dir", "stated_by_build", "table", "llvm_bin", "cxxfilt",
    "compile_commands", "cc_fragments", "cc_fragment_files", "cargo_messages", "builtins",
    "sched_tasks",
})
WALK_CACHE_MAX = 512     # entries; pruned down to WALK_CACHE_KEEP by last use
WALK_CACHE_KEEP = 384


def walk_cache_dir() -> Path | None:
    if os.environ.get("NROS_STACK_WALK_CACHE") == "0" or not _WALK_CACHE_CTX:
        return None
    d = os.environ.get("NROS_STACK_WALK_CACHE_DIR")
    if d:
        return Path(d)
    base = os.environ.get("XDG_CACHE_HOME") or str(Path.home() / ".cache")
    return Path(base) / "nros-stack-floor" / "walks"


def _code_identity() -> str:
    """The walker's own source and every `scripts/lib` module it loaded (the
    site classifier, the builtins decoder, ...): a change to any can move a
    walk."""
    lib = Path(__file__).resolve().parent / "lib"
    files = {Path(__file__).resolve()}
    for m in list(sys.modules.values()):
        f = getattr(m, "__file__", None)
        if f and Path(f).resolve().parent == lib:
            files.add(Path(f).resolve())
    h = hashlib.sha256()
    for f in sorted(files):
        h.update(f.name.encode() + b"\0" + f.read_bytes())
    return h.hexdigest()


def walk_cache_key(g: Graph, root: str, orders, kw: dict) -> str:
    def srt(x):
        return sorted(x)
    graph = {
        "frames": sorted(g.frames.items()),
        "edges": sorted((k, srt(v)) for k, v in g.edges.items()),
        "indirect_sites": sorted(g.indirect_sites.items()),
        "address_taken": srt(g.address_taken),
        "code_taken": srt(g.code_taken),
        "c_taken": srt(g.c_taken),
        "functions": srt(g.functions),
        "alias_groups": sorted(srt(a) for a in g.alias_groups),
        "su_signatures": sorted(g.su_signatures.items()),
        "locals": sorted(g.locals.items()),
    }
    walk = {
        "root": root,
        "orders": list(orders),
        "indirect_charge": kw.get("indirect_charge"),
        "recursion_allowance": kw.get("recursion_allowance"),
        "externals": srt(kw.get("externals") or ()),
        "cuts": list(kw.get("cuts") or ()),
        "name_tokens": list(NAME_TOKENS),
    }
    doc = {"v": 1, "graph": graph, "walk": walk, "ctx": _WALK_CACHE_CTX,
           "code": _code_identity()}
    return hashlib.sha256(json.dumps(doc, sort_keys=True, default=str).encode()).hexdigest()


def _cache_prune(d: Path) -> None:
    entries = sorted(d.glob("*.json"), key=lambda p: p.stat().st_mtime)
    if len(entries) > WALK_CACHE_MAX:
        for p in entries[:len(entries) - WALK_CACHE_KEEP]:
            p.unlink(missing_ok=True)


def walk_orders(g: Graph, root: str, orders, **kw) -> list[Path_]:
    """`walk_orders_uncached`, answered from the walk cache when this exact
    walk was done before (issue 2414)."""
    d = walk_cache_dir()
    if d is None:
        return walk_orders_uncached(g, root, orders, **kw)
    key = walk_cache_key(g, root, orders, kw)
    f = d / f"{key}.json"
    try:
        rows = json.loads(f.read_text())
        os.utime(f)
        print(f"nros-stack-floor: walk from `{root}` answered from the walk cache "
              f"({f})", file=sys.stderr)
        return [Path_(depth=r[0], chain=r[1], indirect=r[2]) for r in rows]
    except (OSError, ValueError, TypeError, IndexError):
        pass
    out = walk_orders_uncached(g, root, orders, **kw)  # a refusal is never cached
    try:
        d.mkdir(parents=True, exist_ok=True)
        tmp = f.with_suffix(f".tmp{os.getpid()}")
        tmp.write_text(json.dumps([[p.depth, p.chain, p.indirect] for p in out]))
        tmp.replace(f)
        _cache_prune(d)
    except OSError:
        pass
    return out


def walk_basis_cached(g: Graph, root: str, *, recursion_allowance: int | None,
                      cuts: tuple[str, ...] = ()) -> dict:
    """`walk_basis`, answered from the walk cache when this exact search was
    done before (GitHub #6659).

    The exact search is the expensive half of a bind walk: on a NuttX image
    whose largest call cycle holds hundreds of functions it runs its whole
    `EXACT_BUDGET` (10^7 expansions, ~200 s) and then answers with the
    per-cycle bound. Its answer is a function of the graph, the root, the
    allowance, the cuts and the budget, all of which the key holds (the
    budget as an `orders` entry, which keeps it apart from every walk-orders
    key), so a hit is the same dict, and a refusal (`WalkRefused`) is never
    cached."""
    d = walk_cache_dir()
    if d is None:
        return walk_basis(g, root, recursion_allowance=recursion_allowance, cuts=cuts)
    key = walk_cache_key(g, root, ("basis", f"budget={EXACT_BUDGET}"),
                         {"recursion_allowance": recursion_allowance, "cuts": cuts})
    f = d / f"{key}.json"
    try:
        out = json.loads(f.read_text())
        if not isinstance(out, dict) or "basis" not in out:
            raise ValueError("not a basis entry")
        os.utime(f)
        print(f"nros-stack-floor: basis from `{root}` answered from the walk cache "
              f"({f})", file=sys.stderr)
        return out
    except (OSError, ValueError, TypeError):
        pass
    out = walk_basis(g, root, recursion_allowance=recursion_allowance, cuts=cuts)
    # JSON's shape, so a miss returns exactly what a later hit will.
    out = json.loads(json.dumps(out))
    try:
        d.mkdir(parents=True, exist_ok=True)
        tmp = f.with_suffix(f".tmp{os.getpid()}")
        tmp.write_text(json.dumps(out))
        tmp.replace(f)
        _cache_prune(d)
    except OSError:
        pass
    return out


def walk_orders_uncached(g: Graph, root: str, orders, **kw) -> list[Path_]:
    """`worst_path` for each order, IN ORDER. In parallel when the token pool
    grants more than this process's own token, else serially; the results
    (and the first refusal) are the same either way."""
    orders = list(orders)
    fifo = None if os.environ.get("NROS_STACK_WALK_PARALLEL") == "0" else jobserver_fifo()
    with _Tokens(fifo, len(orders) - 1) as extra:
        print(f"nros-stack-floor: {len(orders)} walk order(s) from `{root}` on {1 + extra} "
              f"job token(s){'' if fifo else ' (no jobserver: serial)'}", file=sys.stderr)
        if extra == 0:
            return [worst_path(g, root, order=o, **kw) for o in orders]
        import multiprocessing
        _PAR.update(g=g, root=root, kw=kw)
        try:
            with multiprocessing.get_context("fork").Pool(1 + extra) as pool:
                got = pool.map(_walk_one_order, orders, chunksize=1)
        finally:
            _PAR.clear()
    out: list[Path_] = []
    for kind, v in got:
        if isinstance(v, WalkRefused):
            raise v
        out.append(v)
    return out


def walk_deepest(g: Graph, root: str, **kw) -> Path_:
    """`worst_path` in every one of `WALK_ORDERS`, the deepest answer. Same
    graph, same bytes: each order is fixed. A refusal in any order refuses.
    The orders run in parallel on the jobserver token pool when one is
    there (`walk_orders`); the answer does not depend on it."""
    best: Path_ | None = None
    depths: list[int] = []
    for p in walk_orders(g, root, WALK_ORDERS, **kw):
        depths.append(p.depth)
        if best is None or p.depth > best.depth:
            best = p
    assert best is not None
    if os.environ.get("NROS_STACK_WALK_PER_ORDER") == "1":
        print(f"nros-stack-floor: per-order depths from `{root}`: "
              + ",".join(map(str, depths)), file=sys.stderr)
    return best


def fold_charge(g: Graph, *, recursion_allowance: int | None,
                externals: set[str], cuts: tuple[str, ...] = (),
                scope: tuple[str, ...] = (), one_level: bool = False) -> int:
    """Bytes charged at an indirect site under --indirect fold: the deepest
    path among address-taken functions, themselves walked with indirect sites
    charged ZERO-then-iterated to a fixed point (a vtable function that itself
    calls through a vtable)."""
    charge = 0
    for _ in range(1 if one_level else 8):
        best = 0
        for fn in g.address_taken:
            if fn not in g.frames:
                continue
            if scope and not any(sc in fn for sc in scope):
                continue
            # A refused target is a refusal of the fold, never a skip: a skip
            # charges the site as if that target were not there.
            p = worst_path(g, fn, indirect_charge=charge,
                           recursion_allowance=recursion_allowance,
                           externals=externals, cuts=cuts)
            best = max(best, p.depth)
        if best == charge or one_level:
            return best
        charge = best
    raise WalkRefused("--indirect fold did not converge in 8 rounds: an "
                      "address-taken function reaches itself through a register; "
                      "use --indirect allowance:<bytes>")


# ---------------------------------------------------------------------------
# Reading inputs
# ---------------------------------------------------------------------------

INDIRECT_RE = re.compile(
    r"\t(blx\s+r\d+|blx\s+(ip|lr|sp)|bl?x?\s+\{|blr\s+x\d+|jalr\s|"
    r"c\.jalr\s|callq?\s+\*|call\s+\*)")
FUNC_LABEL_RE = re.compile(r"^[0-9a-f]+ <(.+)>:$")
# llvm-objdump's per-object header: `path:` or `archive(member):`, then the format
OBJ_HEADER_RE = re.compile(r"^(.+):\s+file format \S+$")
# `file:line:col:name`, where a C++ name is a signature holding `::` and spaces
SU_RE = re.compile(r"^(?P<loc>[^\t]*?:\d+:\d+):(?P<fn>[^\t]+)\t(?P<size>\d+)\t(?P<kind>\S+)")


# The checkout this script lives in. rustup picks the toolchain by the CWD's
# `rust-toolchain.toml`, so asking `rustc` from anywhere else answers with the
# user's default toolchain — and llc from a different LLVM refuses the pinned
# compiler's bitcode ("Not an int attribute", measured: 1.98.1 vs 1.99.0).
CHECKOUT = Path(__file__).resolve().parent.parent
_TOOLS: dict[str, str] = {}


class ToolMissing(SystemExit):
    """An analysis tool is absent. A SystemExit so a bare walk still ends
    with its message; `main` degrades it to a warning for an unmeasured
    image under --check-stack (ruling (A): such an image never refuses)."""


def llvm_tool(name: str, llvm_bin: str | None) -> str:
    if llvm_bin:
        return str(Path(llvm_bin) / name)
    if name in _TOOLS:
        return _TOOLS[name]
    try:
        sysroot = subprocess.run(["rustc", "--print", "sysroot"], check=True, cwd=CHECKOUT,
                                 capture_output=True, text=True).stdout.strip()
        for p in Path(sysroot, "lib", "rustlib").glob(f"*/bin/{name}"):
            _TOOLS[name] = str(p)
            return str(p)
    except (OSError, subprocess.CalledProcessError):
        pass
    found = shutil.which(name)
    if found:
        return found
    raise ToolMissing(f"nros-stack-floor: no `{name}`: install the toolchain's llvm-tools "
                      "component or pass --llvm-bin")


def cxx_demangler(stated: str | None, llvm_bin: str | None) -> str:
    """An Itanium demangler. The rustup llvm-tools component ships no
    `llvm-cxxfilt` (measured, 1.99.0), so a host without a system LLVM has
    none; binutils' `c++filt`, or the cross toolchain's `<prefix>c++filt`
    the build names with --cxxfilt, demangles the same ABI."""
    if stated:
        return stated
    try:
        return llvm_tool("llvm-cxxfilt", llvm_bin)
    except ToolMissing:
        pass
    found = shutil.which("c++filt")
    if found:
        return found
    raise ToolMissing("nros-stack-floor: no C++ demangler: none of --cxxfilt, `llvm-cxxfilt` "
                      "or `c++filt` is present")


SYSROOT_CRATES = ("core", "alloc", "compiler_builtins")


def sysroot_rlibs(target: str, units: set[str] | None = None) -> list[str]:
    """The core / alloc / compiler_builtins rlibs for `target`: their
    embedded bitcode is what build-std would have compiled.

    Without `units`, the pinned toolchain's. With them (the link map's
    codegen units), the rlibs the link USED, matched by crate name and hash
    (`compiler_builtins-<hash>`) across the installed toolchains: a lane may
    link another toolchain's sysroot than the pinned one, and the pinned
    toolchain's bitcode is then not the image's code (issue 2521)."""
    sysroot = subprocess.run(["rustc", "--print", "sysroot"], check=True, cwd=CHECKOUT,
                             capture_output=True, text=True).stdout.strip()
    pinned = Path(sysroot, "lib", "rustlib", target, "lib")
    if units is not None:
        want = {u.split(".", 1)[0] for u in units
                if u.split(".", 1)[0].rsplit("-", 1)[0] in SYSROOT_CRATES}
        home = Path(os.environ.get("RUSTUP_HOME") or Path.home() / ".rustup")
        libs = [pinned] + sorted(home.glob(f"toolchains/*/lib/rustlib/{target}/lib"))
        found: dict[str, str] = {}
        for lib in libs:
            for w in sorted(want):
                p = lib / f"lib{w}.rlib"
                if w not in found and p.exists():
                    found[w] = str(p)
        missing = sorted(want - set(found))
        if missing:
            print(f"nros-stack-floor: --sysroot: the link used {', '.join(missing)}, which no "
                  f"installed `{target}` toolchain holds: its functions take frames from the "
                  "linked image or refuse", file=sys.stderr)
        return [found[w] for w in sorted(found)]
    found_p = [str(p) for stem in SYSROOT_CRATES for p in sorted(pinned.glob(f"lib{stem}-*.rlib"))]
    if not found_p:
        sys.exit(f"nros-stack-floor: --sysroot: no rlibs under {pinned} "
                 f"(is the `{target}` target installed for the pinned toolchain?)")
    return found_p


def bitcode_dirs_expanded(dirs: list[str]) -> list[str]:
    """A --bitcode-dir may be a glob (`**` recurses; a cmake build cannot know
    the keyed cargo directory names at configure time). A glob may match
    nothing (an image with no message FFI crate), but if every one does, that
    is an error: a walk with no Rust bitcode would miss every Rust frame."""
    out: list[str] = []
    globs: list[str] = []
    for d in dirs:
        if any(c in d for c in "*?["):
            globs.append(d)
            # `glob_paths`, never `glob.glob(recursive=True)`: that one follows a
            # link back up the tree round and round (issue 2986).
            out += [p for p in glob_paths(d) if Path(p).is_dir()]
        else:
            out.append(d)
    if globs and not out:
        sys.exit(f"nros-stack-floor: no --bitcode-dir matches ({', '.join(globs)})")
    return out


def readobj_json(tool: str, args: list[str], paths: list[str]) -> list[dict]:
    out = subprocess.run([tool, "--elf-output-style=JSON", *args, *paths],
                         check=True, capture_output=True, text=True).stdout
    # an archive yields one JSON document per member, concatenated
    docs, dec, i = [], json.JSONDecoder(), 0
    while i < len(out):
        while i < len(out) and out[i].isspace():
            i += 1
        if i >= len(out):
            break
        obj, i = dec.raw_decode(out, i)
        docs.extend(obj if isinstance(obj, list) else [obj])
    return docs


# ---------------------------------------------------------------------------
# Stable frames: bitcode -> llc (no unstable flag, no build-std)
# ---------------------------------------------------------------------------
#
# Stable rustc cannot emit `.stack_sizes` (only `-Z emit-stack-sizes` sets the
# TargetMachine option). It CAN keep each codegen unit's optimised bitcode
# (`-C save-temps`), and the toolchain's own `llc` (rustup `llvm-tools`, the
# same LLVM) re-runs codegen on it with `-stack-size-section`. Measured on
# nros-cpp thumbv7em: OPEN/SPIN identical to `-Z emit-stack-sizes`, 1,508 of
# 1,512 frames identical (issue 2400). The prebuilt sysroot rlibs carry their
# bitcode in `.llvmbc`, so core/alloc/compiler_builtins need no build-std.
#
# These flags are FIXED, not caller options: `-function-sections` is
# load-bearing (without it calls inside one `.text` resolve with no relocation
# and the walk sees no edges — OPEN read 56 B), and the rest match rustc's
# defaults for these targets.
LLC_FLAGS = ("-O3", "-filetype=obj", "-stack-size-section", "-relocation-model=static",
             "-function-sections", "-data-sections")
LOAD_CHUNK = 16  # paths per llvm-readobj / llvm-objdump process: 16 kept the nucleo image at 384 MB peak, 256 took 977 MB
_THIN_STAGE = re.compile(r"\.thin-lto-[a-z-]+\.bc$")
# rustc shortens a temp file name that would be too long into
# `<16 hex digits>-<tail of the name>`, and the cut depends on the SUFFIX: one
# unit's `.rcgu.bc` can keep its full name while its `.rcgu.lto.input.bc` is
# `d5f20b411ab9c6d7-ware_safety_island_msgs-<...>.rcgu.lto.input.bc` (measured,
# rustc 1.99.0, crate `nano_ros_cpp_ffi_autoware_safety_island_msgs`). So a
# file's codegen unit is never derived from another file's name by swapping
# the suffix; a shortened stem is matched to a full one by its kept tail.
_SHORTENED = re.compile(r"^[0-9a-f]{16}-")


def resolve_unit(stem: str, full: set[str] | list[str]) -> str:
    """The full codegen-unit stem (`<...>.rcgu`) a possibly shortened `stem`
    names: itself when not shortened, else the one stem in `full` ending in
    its kept tail. Unresolved (none, or several) returns `stem` unchanged."""
    if not _SHORTENED.match(stem):
        return stem
    tail = stem[17:]
    hits = {f for f in full if f.endswith(tail) and not _SHORTENED.match(f)}
    return hits.pop() if len(hits) == 1 else stem


def _stage_stem(name: str) -> str | None:
    """`<...>.rcgu` for a codegen unit's file of any save-temps stage."""
    i = name.find(".rcgu.")
    return name[: i + len(".rcgu")] if i >= 0 else None


def pick_codegen_bitcode(paths: list[Path], known: set[str] | None = None) -> list[Path]:
    """From a `-C save-temps` deps dir, the module each codegen unit was
    compiled from: `<cgu>.thin-lto-after-pm.bc` when crate-local ThinLTO ran,
    else `<cgu>.rcgu.bc`. Never `no-opt`, never another ThinLTO stage.
    `known` adds full unit stems from elsewhere (the dir's `.rcgu.o` names)
    for matching shortened file names to their unit."""
    full = {st for p in paths if (st := _stage_stem(p.name)) and not _SHORTENED.match(st)}
    full |= known or set()
    unit = lambda p: resolve_unit(_stage_stem(p.name) or p.name, full)  # noqa: E731
    # Fat LTO: every crate was merged into the final crate's module, whose
    # post-LTO, post-opt module is `<cgu>.rcgu.bc` beside `<cgu>.rcgu.lto.input.bc`.
    # That module IS the image's Rust code; the per-crate modules beside it
    # never reached codegen and would add frames and edges the image lacks.
    fat = [p for p in paths if p.name.endswith(".rcgu.lto.input.bc")]
    if fat:
        modules = [p for p in paths if p.name.endswith(".rcgu.bc")]
        out = []
        for p in sorted(fat):
            hit = [m for m in modules if unit(m) == unit(p)]
            if len(hit) != 1:
                raise ToolMissing(
                    f"nros-stack-floor: fat LTO input {p.name} has "
                    f"{'no' if not hit else 'more than one'} post-LTO module (`*.rcgu.bc`) "
                    f"for its codegen unit in {p.parent}: the Rust frames cannot be walked")
            out.append(hit[0])
        return sorted(out)
    by_cgu: dict[str, Path] = {}
    for p in sorted(paths):
        n = p.name
        if n.endswith(".no-opt.bc"):
            continue
        if n.endswith(".thin-lto-after-pm.bc"):
            by_cgu[unit(p)] = p
        elif _THIN_STAGE.search(n):
            continue
        elif n.endswith(".rcgu.bc"):
            by_cgu.setdefault(unit(p), p)
    return [by_cgu[k] for k in sorted(by_cgu)]


_LLC_VERSION: dict[str, bytes] = {}
_BC_TOOLS: dict[str, str] = {}  # by tool name, resolved from the bitcode producer
# A module's producer, as rustc writes it: `<LLVM version>-rust-<release>-stable`.
_PRODUCER = re.compile(rb"(\d+)\.\d+\.\d+-rust-(\d+\.\d+\.\d+)-stable")


def bitcode_producer(bc: Path) -> tuple[int, str] | None:
    """(LLVM major, rustc release) of the toolchain that wrote `bc`, or None."""
    try:
        m = _PRODUCER.search(bc.read_bytes())
    except OSError:
        return None
    return (int(m.group(1)), m.group(2).decode()) if m else None


def _llvm_major(tool: str) -> int | None:
    try:
        out = subprocess.run([tool, "--version"], capture_output=True, text=True).stdout
    except OSError:
        return None
    m = re.search(r"LLVM version (\d+)", out)
    return int(m.group(1)) if m else None


def bitcode_tool(name: str, bcs: list[Path], llvm_bin: str | None) -> str:
    """The LLVM tool (`llc`, `llvm-dis`) that can read this Rust bitcode:
    --llvm-bin's, else the llvm-tools of the toolchain the bitcode names as its
    producer, else the one rustup resolves for this checkout. A project with its own `rust-toolchain.toml`
    builds with ITS pin, which this checkout's lookup cannot see: llc 22
    (rustup default 1.98.1) on 1.99.0 bitcode fails "Not an int attribute"
    (GitHub #3922). A tool of another LLVM major is refused, never run."""
    if llvm_bin:
        return llvm_tool(name, llvm_bin)
    if name in _BC_TOOLS:
        return _BC_TOOLS[name]
    prod = next((p for bc in bcs if (p := bitcode_producer(bc))), None)
    if prod is not None:
        release = prod[1]
        try:
            sysroot = subprocess.run(["rustc", f"+{release}", "--print", "sysroot"], check=True,
                                     cwd=CHECKOUT, capture_output=True, text=True).stdout.strip()
            for p in sorted(Path(sysroot, "lib", "rustlib").glob(f"*/bin/{name}")):
                _BC_TOOLS[name] = str(p)
                return str(p)
            raise ToolMissing(f"nros-stack-floor: the bitcode was written by rustc {release}, "
                              f"whose toolchain has no `{name}`: run `rustup component add "
                              f"llvm-tools --toolchain {release}`, or pass --llvm-bin")
        except (OSError, subprocess.CalledProcessError):
            pass
    tool = llvm_tool(name, None)
    if prod is not None and _llvm_major(tool) not in (None, prod[0]):
        raise ToolMissing(f"nros-stack-floor: the bitcode was written by rustc {prod[1]} "
                          f"(LLVM {prod[0]}), and the only `{name}` found ({tool}) is LLVM "
                          f"{_llvm_major(tool)}: install toolchain {prod[1]} with llvm-tools, "
                          "or pass --llvm-bin")
    return tool


def llc_object(bc: Path, llc: str, cache: Path) -> Path:
    import hashlib
    if llc not in _LLC_VERSION:
        _LLC_VERSION[llc] = subprocess.run([llc, "--version"], capture_output=True,
                                           text=True).stdout.encode()
    h = hashlib.sha256()
    h.update(_LLC_VERSION[llc])
    h.update("\0".join(LLC_FLAGS).encode())
    h.update(bc.read_bytes())
    out = cache / f"{h.hexdigest()}.o"
    if not out.exists():
        import tempfile
        cache.mkdir(parents=True, exist_ok=True)
        # A temporary name of this process's own, then one atomic replace.
        # Two links in one configure lower the same bitcode at once, and a
        # FIXED `<hash>.o.tmp` let one `llc` write into the file the other
        # was writing or had just renamed away (issue 2500).
        fd, tmp_name = tempfile.mkstemp(dir=cache, prefix=f"{out.name}.", suffix=".tmp")
        os.close(fd)
        tmp = Path(tmp_name)
        try:
            subprocess.run([llc, *LLC_FLAGS, "-o", str(tmp), str(bc)], check=True)
            tmp.replace(out)
        finally:
            tmp.unlink(missing_ok=True)
    return out


def rlib_bitcode(rlib: Path, llvm_bin: str | None, cache: Path) -> list[Path]:
    """Each member's embedded `.llvmbc` (the prebuilt sysroot rlibs carry it).
    Extracted once per rlib content: a sysroot rlib is fixed per toolchain."""
    import hashlib
    ar = llvm_tool("llvm-ar", llvm_bin)
    objcopy = llvm_tool("llvm-objcopy", llvm_bin)
    import shutil
    import tempfile
    root = cache / "rlib"
    d = root / hashlib.sha256(rlib.read_bytes()).hexdigest()
    done = d / ".complete"
    if done.exists():
        return sorted(d.glob("*.bc"))
    # Extracted into a directory of this process's own, then renamed into
    # place whole. Several links in one configure walk the same sysroot rlibs
    # at once (two entries of one image), and extracting in place let one
    # process delete the members another had just written (`m.unlink()` on a
    # file already gone). A rename is atomic: the cache directory either does
    # not exist or holds a finished extraction.
    root.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(dir=root, prefix=f"{d.name}.tmp-"))
    subprocess.run([ar, "x", str(rlib.resolve())], cwd=tmp, check=True)
    for m in sorted(tmp.glob("*.o")):
        bc = m.with_suffix(".bc")
        r = subprocess.run([objcopy, "--dump-section", f".llvmbc={bc}", str(m), os.devnull],
                           capture_output=True)
        if not (r.returncode == 0 and bc.exists() and bc.stat().st_size):
            bc.unlink(missing_ok=True)
        m.unlink()
    (tmp / ".complete").touch()
    try:
        tmp.rename(d)
    except OSError:
        # Another process finished first (or an older, in-place extraction
        # left an unfinished directory, which is replaced).
        if not done.exists():
            shutil.rmtree(d, ignore_errors=True)
            try:
                tmp.rename(d)
            except OSError:
                pass
        shutil.rmtree(tmp, ignore_errors=True)
    if not done.exists():
        raise RuntimeError(f"could not place the extraction of {rlib} at {d}")
    return sorted(d.glob("*.bc"))


def link_map_inputs(map_path: Path, link_dirs: list[Path]) -> tuple[list[str], list[str]]:
    """The objects and archives a GNU ld link actually loaded, read from its
    `-Wl,-Map` file's `LOAD <path>` lines, so the walk sees exactly the link
    whatever the cmake generator wrote. Relative paths are the linker's cwd's
    (the first of `link_dirs` holding the file: Makefiles link in the target's
    directory, Ninja in the top one). Inputs outside every link dir (the
    toolchain's libc, libgcc, crt objects) are returned separately and not
    walked: they carry no frames, so a call into them is an external leaf, as
    with no map at all."""
    kept: list[str] = []
    dropped: list[str] = []
    seen: set[str] = set()
    roots = [d.resolve() for d in link_dirs]
    text = map_path.read_text(errors="replace")
    loads = [ln[5:].strip() for ln in text.splitlines() if ln.startswith("LOAD ")]
    # (file, archive member or None), in link order
    entries: list[tuple[str, str | None]] = []
    if loads:
        entries = [(raw, None) for raw in loads if raw.endswith((".o", ".obj", ".a"))]
    else:
        entries = lld_map_entries(text)
    for raw, member in entries:
        if raw.startswith("/"):
            path = Path(raw).resolve()
        else:
            cands = [(d / raw).resolve() for d in roots]
            path = next((c for c in cands if c.exists()), cands[0])
        key = str(path) if member is None else f"{path}({member})"
        if key in seen:
            continue
        seen.add(key)
        (kept if any(path.is_relative_to(r) for r in roots) else dropped).append(key)
    return kept, dropped


# An LLD `-Map` input line: VMA LMA Size Align, then `<file>:(<section>)`,
# where <file> is `path` or `archive(member)`.
_LLD_INPUT = re.compile(r"^\s*[0-9a-f]+\s+[0-9a-f]+\s+[0-9a-f]+\s+\d+\s+(?P<file>\S.*?):\([^)]*\)\s*$")
_LLD_MEMBER = re.compile(r"^(?P<archive>.*\.(?:a|rlib))\((?P<member>[^()]+)\)$")


def lld_map_entries(text: str) -> list[tuple[str, str | None]]:
    """The inputs an LLD link (`rust-lld`, the cargo road) placed, from its
    `-Map` file, which names each input section's file and has no `LOAD`
    lines. A Rust codegen unit (`*.rcgu.o`, loose or an rlib member) is left
    out: its frames and calls come from the same unit's `-C save-temps`
    bitcode, compiled by llc. What stays is C: the objects cc-rs bundled into
    an rlib, and plain objects and archive members."""
    out: list[tuple[str, str | None]] = []
    seen: set[tuple[str, str | None]] = set()
    for line in text.splitlines():
        m = _LLD_INPUT.match(line)
        if not m:
            continue
        f = m["file"]
        mm = _LLD_MEMBER.match(f)
        ent: tuple[str, str | None]
        if mm:
            if not mm["member"].endswith((".o", ".obj")) or mm["member"].endswith(".rcgu.o"):
                continue
            ent = (mm["archive"], mm["member"])
        elif f.endswith((".o", ".obj")) and not f.endswith(".rcgu.o"):
            ent = (f, None)
        else:
            continue
        if ent not in seen:
            seen.add(ent)
            out.append(ent)
    return out


_CFI_FDE = re.compile(r"\bFDE cie=\S+ pc=([0-9a-f]+)\.\.\.([0-9a-f]+)")
_CFI_OFFSET = re.compile(r"DW_CFA_def_cfa_offset: \+?(-?\d+)")
_CFI_DEF = re.compile(r"DW_CFA_def_cfa: (\w+) \+?(-?\d+)")


def parse_cfi(text: str, sp_reg: str = "reg13") -> dict[int, int | None]:
    """`llvm-objdump --dwarf=frames` of a LINKED image: function start ->
    the deepest SP-relative CFA offset its FDE reaches, which is its frame
    (pushed registers included). None when the FDE moves the CFA off SP (a
    frame pointer, as a VLA or alloca uses): that frame is not static, and
    the walk must not trust a number for it."""
    out: dict[int, int | None] = {}
    cur: int | None = None
    depth: int | None = 0
    for line in text.splitlines():
        m = _CFI_FDE.search(line)
        if m:
            if cur is not None:
                out[cur] = depth
            cur, depth = int(m[1], 16), 0
            continue
        if cur is None:
            continue
        if " CIE" in line:
            out[cur] = depth
            cur = None
            continue
        if depth is None:
            continue
        if "DW_CFA_def_cfa_register" in line or "DW_CFA_def_cfa_expression" in line:
            depth = None
            continue
        m = _CFI_DEF.search(line)
        if m:
            depth = max(depth, int(m[2])) if m[1] == sp_reg else None
            continue
        m = _CFI_OFFSET.search(line)
        if m:
            depth = max(depth, int(m[1]))
    if cur is not None:
        out[cur] = depth
    return out


# Every function symbol the linked image defines, from `--cfi-elf`.
LINKED_FUNCTIONS: set[str] = set()
# Issue 2658: every symbol name the linked image defines (code and data), from
# `--cfi-elf`, read BEFORE the inputs load, with an LLVM promotion suffix
# (`.llvm.<n>`) stripped. Empty when no image was given: then nothing is judged
# discarded, and the walk is what it was before this rule.
LINKED_SYMBOLS: set[str] = set()
# How much address-take evidence the rule set aside, for the run's summary:
# relocation sections of input objects, and constant globals of the Rust IR.
DISCARDED_EVIDENCE = {"relocs": 0, "ir_globals": 0}


def _symbol_base(name: str) -> str:
    """A symbol's name as both the IR and the linked image spell it: LLVM
    renames an internal symbol it shares between codegen units by appending
    `.llvm.<n>`, which one side may carry and the other not."""
    i = name.find(".llvm.")
    return name[:i] if i > 0 else name


def load_linked_symbols(elf: str, readobj: str) -> dict[int, set[str]]:
    """Fill `LINKED_SYMBOLS` from the linked image's symbol table (defined
    symbols only). Returns each function's address (Thumb bit cleared) ->
    its names, for `image_data_pointers`."""
    LINKED_SYMBOLS.clear()
    funcs: dict[int, set[str]] = {}
    for doc in readobj_json(readobj, ["--symbols"], [elf]):
        for s in doc.get("Symbols", []):
            sym = s["Symbol"]
            name = sym["Name"]["Name"] if isinstance(sym["Name"], dict) else sym["Name"]
            typ = sym["Type"]["Name"] if isinstance(sym["Type"], dict) else sym["Type"]
            sec = sym.get("Section", {})
            idx = sec.get("Value") if isinstance(sec, dict) else None
            if name and isinstance(idx, int) and idx > 0:
                LINKED_SYMBOLS.add(_symbol_base(name))
                # An assembly entry with no `.type @function` is `NoType`; a
                # data label of that type only adds a name bind never binds.
                if typ == "Function" or (typ in ("None", "NoType")
                                         and not name.startswith(("$", ".L"))):
                    funcs.setdefault(sym["Value"] & ~1, set()).add(name)
    return funcs


def image_data_pointers(elf: str, funcs: dict[int, set[str]],
                        sections: set[str] | None = None) -> set[str]:
    """Issue 2658: the functions whose address the linked image holds: a
    pointer-sized word, at any byte offset, equal to the function's address
    (Thumb bit either way), in any allocated section with contents.

    The image, not its inputs, is the evidence here, because a later link
    stage can rebuild a table from a section the final link discards: Zephyr's
    `sw_isr_table` is generated from `.intList` and holds each ISR as a literal
    address, with no relocation. Executable sections count too: a literal
    pool, or a vector table a linker script writes with `LONG()`. A word that
    equals an address by coincidence only adds a target, which keeps the walk
    an upper bound; measured, the widening moves neither image's walk.

    Issue 3027 measured the opposite: a coincidental word DOES move a walk,
    with any layout change, so the walk itself asks `image_held_pointers`,
    which keeps this scan only for `sections` (by name) and for the report.
    """
    import struct
    out: set[str] = set()
    try:
        raw = Path(elf).read_bytes()
    except OSError:
        return out
    secs = _elf_sections(raw)
    if secs is None:
        return out
    end = secs[0]["end"] if secs else "<"
    word, wfmt = (8, "Q") if secs and secs[0]["is64"] else (4, "I")
    want: dict[int, set[str]] = {}
    for a, names in funcs.items():
        for v in (a, a | 1):
            want.setdefault(v, set()).update(names)
    sht_nobits, shf_alloc = 8, 0x2
    for s in secs:
        if s["type"] == sht_nobits or not s["flags"] & shf_alloc:
            continue
        if sections is not None and s["name"] not in sections:
            continue
        data = raw[s["off"]:s["off"] + s["size"]]
        # Every byte offset: a packed table can hold a pointer unaligned.
        unpack = struct.Struct(end + wfmt).unpack_from
        for off in range(0, len(data) - word + 1):
            hit = want.get(unpack(data, off)[0])
            if hit:
                out |= hit
    return out


# Issue 3027: the sections whose function addresses a link writes with no
# relocation, so they stay word-scanned. Zephyr's `sw_isr_table` is generated
# from `.intList` as literal addresses, and a linker script's vector table is
# `LONG()` expressions, which `--emit-relocs` cannot record. Matched by
# section name.
WORD_SCAN_SECTIONS = re.compile(r"isr_table|vector")

# Absolute data relocations, the ones that write a pointer-sized address, by
# ELF machine. A call or branch relocation is not a pointer, and the word at
# its site is an instruction, so it is not looked up. An unknown machine
# takes every relocation, which is the wider and therefore the safe side.
ABS_RELOC_TYPES = {
    3: {1},                 # EM_386: R_386_32
    40: {2, 38},            # EM_ARM: R_ARM_ABS32, R_ARM_TARGET1
    62: {1, 10, 11},        # EM_X86_64: R_X86_64_64, _32, _32S
    94: {1},                # EM_XTENSA: R_XTENSA_32
    183: {257, 258},        # EM_AARCH64: R_AARCH64_ABS64, _ABS32
    243: {1, 2},            # EM_RISCV: R_RISCV_32, R_RISCV_64
}

# What the last image_held_pointers call found, for the report.
IMAGE_HELD_EVIDENCE: dict = {}


def _elf_sections(raw: bytes) -> list[dict] | None:
    """The section headers of an ELF image, with names when it has a string
    table; None when `raw` is not an ELF image this reader parses."""
    import struct
    if raw[:4] != b"\x7fELF" or raw[5] not in (1, 2) or raw[4] not in (1, 2):
        return None
    is64, end = raw[4] == 2, "<" if raw[5] == 1 else ">"
    if is64:
        e_type, e_machine = struct.unpack_from(end + "HH", raw, 0x10)
        shoff, = struct.unpack_from(end + "Q", raw, 0x28)
        shentsize, shnum, shstrndx = struct.unpack_from(end + "HHH", raw, 0x3A)
        fmt = end + "IIQQQQIIQQ"
    else:
        e_type, e_machine = struct.unpack_from(end + "HH", raw, 0x10)
        shoff, = struct.unpack_from(end + "I", raw, 0x20)
        shentsize, shnum, shstrndx = struct.unpack_from(end + "HHH", raw, 0x2E)
        fmt = end + "IIIIIIIIII"
    out = []
    for i in range(shnum):
        (name, typ, flags, addr, off, size, link, info, _align,
         entsize) = struct.unpack_from(fmt, raw, shoff + i * shentsize)
        out.append({"name_off": name, "type": typ, "flags": flags, "addr": addr,
                    "off": off, "size": size, "link": link, "info": info,
                    "entsize": entsize, "name": ""})
    if 0 < shstrndx < len(out):
        st = out[shstrndx]
        tab = raw[st["off"]:st["off"] + st["size"]]
        for s in out:
            n = s["name_off"]
            s["name"] = tab[n:tab.find(b"\0", n)].decode(errors="replace") if n < len(tab) else ""
    for s in out:
        s.update(is64=is64, end=end, e_type=e_type, e_machine=e_machine)
    return out


def image_reloc_pointers(elf: str, funcs: dict[int, set[str]]) -> set[str] | None:
    """Issue 3027: the functions whose address the image holds at a site an
    absolute data relocation wrote, read from the relocation sections a
    `--emit-relocs` link keeps. Only words the linker resolved as pointers
    count, so a word that equals an address by coincidence does not, and the
    answer stops moving with the layout. None when the image keeps no
    relocation section at all (it was linked without `--emit-relocs`)."""
    import struct
    try:
        raw = Path(elf).read_bytes()
    except OSError:
        return None
    secs = _elf_sections(raw)
    if secs is None:
        return None
    rels = [s for s in secs if s["type"] in (4, 9)]  # SHT_RELA, SHT_REL
    if not rels:
        return None
    is64, end = secs[0]["is64"], secs[0]["end"]
    word, wfmt = (8, "Q") if is64 else (4, "I")
    abs_types = ABS_RELOC_TYPES.get(secs[0]["e_machine"])
    want: dict[int, set[str]] = {}
    for a, names in funcs.items():
        for v in (a, a | 1):
            want.setdefault(v, set()).update(names)
    out: set[str] = set()
    for r in rels:
        if not 0 < r["info"] < len(secs):
            continue
        t = secs[r["info"]]
        if t["type"] == 8 or not t["flags"] & 0x2:  # NOBITS, or not allocated
            continue
        rela = r["type"] == 4
        ent = r["entsize"] or ((24 if rela else 16) if is64 else (12 if rela else 8))
        efmt = end + ("QQ" if is64 else "II")
        base = 0 if secs[0]["e_type"] == 1 else t["addr"]  # ET_REL: section-relative
        for o in range(r["off"], r["off"] + r["size"] - ent + 1, ent):
            r_offset, r_info = struct.unpack_from(efmt, raw, o)
            rtype = r_info & (0xFFFFFFFF if is64 else 0xFF)
            if abs_types is not None and rtype not in abs_types:
                continue
            at = r_offset - base
            if not 0 <= at <= t["size"] - word:
                continue
            hit = want.get(struct.unpack_from(end + wfmt, raw, t["off"] + at)[0])
            if hit:
                out |= hit
    return out


def image_held_pointers(elf: str, funcs: dict[int, set[str]]) -> set[str]:
    """Issue 3027: the functions the image holds, from relocations, plus
    the word scan of the sections a link writes without one
    (`WORD_SCAN_SECTIONS`). Every word the full scan finds that neither
    backs is recorded in `IMAGE_HELD_EVIDENCE["unbacked"]` and printed, so a
    real table that lost its relocation shows up by name. An image with no
    relocation section refuses: a link that forgot `--emit-relocs` would
    otherwise drop real pointers silently."""
    held = image_reloc_pointers(elf, funcs)
    if held is None:
        raise SystemExit(
            f"nros-stack-floor: {elf} keeps no relocation section, so the functions whose "
            "address it holds cannot be told from coincidental words. Link the "
            "stack-floor image with `-Wl,--emit-relocs` (the cmake and cargo roads add it).")
    raw = Path(elf).read_bytes()
    named = {s["name"] for s in (_elf_sections(raw) or [])
             if WORD_SCAN_SECTIONS.search(s["name"]) and s["type"] not in (4, 9)}
    scanned = image_data_pointers(elf, funcs, sections=named) if named else set()
    every = image_data_pointers(elf, funcs)
    unbacked = sorted(every - held - scanned)
    IMAGE_HELD_EVIDENCE.clear()
    IMAGE_HELD_EVIDENCE.update(relocated=len(held), word_scanned=len(scanned),
                               word_scan_sections=sorted(named), unbacked=unbacked)
    if unbacked:
        print(f"nros-stack-floor: {len(unbacked)} function(s) a data word equals but no "
              "relocation writes, not counted as address-taken: "
              + ", ".join(unbacked[:12]) + (" ..." if len(unbacked) > 12 else ""),
              file=sys.stderr)
    return held | scanned


def _map_member(f: str) -> str:
    """A link map's file spelling as the object it names: the member of
    `archive(member)`, else the path's base name."""
    f = f.strip()
    if f.endswith(")") and "(" in f:
        return f[f.rfind("(") + 1:-1]
    return f.rsplit("/", 1)[-1]


_LLD_PLACED = re.compile(r"^\s*[0-9a-f]+\s+[0-9a-f]+\s+[0-9a-f]+\s+\d+\s+"
                         r"(?P<file>\S.*?):\((?P<sec>[^)]*)\)\s*$")


class MapDiscards:
    """Issue 2658: what a link map says the link DISCARDED, by (object base
    name, section name). The second, independent signal a section must have
    before its address takes are set aside (`linked_away` is the first).

    - GNU ld: its "Discarded input sections" block names each one.
    - LLD: the map names only what it PLACED, so a section of an object the
      map places other sections of, and does not place, was discarded.
    - Anything else (no map, an unknown format, an object the map never
      names) confirms nothing, so the evidence is kept."""

    def __init__(self, text: str):
        self.kind: str | None = None
        self.discarded: set[tuple[str, str]] = set()
        self.placed: set[tuple[str, str]] = set()
        self.members: set[str] = set()
        self._disc_names: set[str] | None = None
        self._placed_names: set[str] = set()
        a0 = text.find("Discarded input sections")
        if a0 >= 0:
            self.kind = "gnu"
            a1 = text.find("Memory Configuration", a0)
            sec = None
            for line in text[a0:a1 if a1 > 0 else None].splitlines()[1:]:
                parts = line.split()
                if line.startswith(" ") and not line.startswith("  ") and parts:
                    sec = parts[0]
                    if len(parts) >= 4:  # ` .sec 0xaddr 0xsize file` on one line
                        self.discarded.add((_map_member(" ".join(parts[3:])), sec))
                        sec = None
                elif sec and len(parts) >= 3 and parts[0].startswith("0x"):
                    self.discarded.add((_map_member(" ".join(parts[2:])), sec))
                    sec = None
            return
        for line in text.splitlines():
            m = _LLD_PLACED.match(line)
            if m:
                mem = _map_member(m["file"])
                self.placed.add((mem, m["sec"]))
                self.members.add(mem)
        if self.placed:
            self.kind = "lld"

    def confirms_global(self, name: str) -> bool:
        """A Rust IR global's own data section (`.rodata.<name>`,
        `.data.rel.ro.<name>`, ...) is in GNU's discarded list, or, for LLD,
        no placed section carries that name."""
        if self._disc_names is None:
            self._disc_names = {sec.rsplit(".", 1)[-1] for _, sec in self.discarded}
            self._placed_names = {sec.rsplit(".", 1)[-1] for _, sec in self.placed}
        if self.kind == "gnu":
            return name in self._disc_names
        if self.kind == "lld":
            return name not in self._placed_names
        return False

    def confirms(self, obj: str, sec: str) -> bool:
        mem = _map_member(obj)
        if self.kind == "gnu":
            return (mem, sec) in self.discarded
        if self.kind == "lld":
            return mem in self.members and (mem, sec) not in self.placed
        return False


# The map of the link being walked (`--link-map`); None confirms nothing.
LINK_MAP_DISCARDS: MapDiscards | None = None


def discarded_holder(names, obj: str, sec: str) -> bool:
    """Issue 2658: True when input section `sec` of `obj`, defining `names`,
    is not in the image, so the addresses it takes are not evidence. BOTH
    signals must say so: no name it defines is in the image's symbol table
    (`linked_away`), and the link map says the link discarded it
    (`MapDiscards.confirms`). A stripped or renamed local alone, in a kept
    section, keeps its address takes; no map, no drop."""
    return (LINK_MAP_DISCARDS is not None and linked_away(names)
            and LINK_MAP_DISCARDS.confirms(obj, sec))


def linked_away(names) -> bool:
    """Issue 2658: True when the code or data that DEFINES `names` is not in
    the linked image (`--gc-sections` dropped it), so nothing it holds can
    take an address at run time. Every unsure case answers False, which keeps
    the evidence: no image was read, the holder defines no name a symbol
    table keeps (an ARM mapping symbol `$t`/`$d`, an assembler temporary
    `.L...`), or ANY of its names is in the image -- a local name that
    another object also defines therefore reads as kept."""
    if not LINKED_SYMBOLS:
        return False
    kept = [n for n in names if n and not n.startswith(("$", ".L"))]
    return bool(kept) and not any(_symbol_base(n) in LINKED_SYMBOLS for n in kept)
# Issue 2815: every linked function whose own frame is over the table's
# `max_frame`, largest first. One `sub sp` that size jumps any MPU stack guard
# (32-64 B) with no fault. Recorded in the report, which `just check max-frame`
# reads over the fixture builds; the gate, not this walk, decides what is ours.
BIG_FRAMES: list[tuple[str, int]] = []
# Issue 2998: how much of the image's C the bind could type, for report.json
# (`c_typing`): linked C TUs, how many clang compiled, and the GCC target
# flags dropped because clang rejects them and they restate GCC's default.
C_TYPING: dict = {}
# Issue 2653: the indirect sites the bind could not type ("with no IR to every
# function C can hold"), by the object each was disassembled from, for
# report.json (`untyped_sites`) and the printed summary.
UNTYPED_SITES: list[dict] = []


def untyped_by_object(machine_fns: dict[str, int], site_objects: dict[str, str],
                      linked: set[str] | None = None, local=lambda f: f) -> list[dict]:
    """`[{object, sites, functions}]`, most sites first: the untyped sites
    grouped by the object (`archive(member)` or file) they came from. An
    object is named by its member, or its file name, which is what names
    the translation unit; a function with no recorded object is `?`.
    With `linked` (the image's own function symbols), only functions the
    image holds count: an input's function the link dropped is on no path,
    so its sites bind nothing the walk can reach."""
    by: dict[str, dict] = {}
    for fn, n in machine_fns.items():
        if linked and local(fn).split(".", 1)[0] not in linked:
            continue
        o = site_objects.get(fn, "?")
        m = re.search(r"\(([^()]+)\)$", o)
        key = m.group(1) if m else Path(o).name
        e = by.setdefault(key, {"object": key, "sites": 0, "functions": []})
        e["sites"] += n
        e["functions"].append(fn)
    for e in by.values():
        e["functions"].sort()
    return sorted(by.values(), key=lambda e: (-e["sites"], e["object"]))


def big_frames(g: "Graph", cap: int) -> list[tuple[str, int]]:
    """The linked functions with a frame over `cap`, largest first (a name
    tie broken by name). Unlinked functions are not in the image."""
    return sorted(((fn, n) for fn, n in g.frames.items()
                   if n > cap and (not LINKED_FUNCTIONS or fn in LINKED_FUNCTIONS)),
                  key=lambda x: (-x[1], x[0]))


def largest_scc_reached(g: "Graph", root: str, cuts: tuple[str, ...] = ()) -> dict:
    """The largest cycle of calls `root` reaches: the `functions` in it and the
    sum of their `frame_bytes`. A component of one function counts only when
    it calls itself; both are 0 when the root reaches no cycle. A cycle is
    what makes the walk's answer depend on the order it tries callees in, so
    a change meant to narrow the bound shows here first."""
    best = (0, 0)
    # The graph the walk itself walks: a table `cut` calls nothing, so a cycle
    # only a cut closes is not one the walk can be moved by.
    for fns in exact_walk.sccs(reached_edges(g, root, cuts), root):
        if len(fns) == 1 and fns[0] not in g.edges.get(fns[0], ()):
            continue
        best = max(best, (len(fns), sum(g.frames.get(f, 0) for f in fns)))
    return {"functions": best[0], "frame_bytes": best[1]}


def load_cfi_frames(g: Graph, elf: str, readobj: str, objdump: str) -> int:
    """Frames, from the linked image's `.debug_frame`, for the functions no
    input states one for (a prebuilt toolchain library such as newlib, whose
    objects have no `.su`). An input's own frame always wins. Returns how many
    functions got one."""
    starts: dict[int, set[str]] = {}
    LINKED_FUNCTIONS.clear()
    for doc in readobj_json(readobj, ["--symbols"], [elf]):
        for s in doc.get("Symbols", []):
            sym = s["Symbol"]
            typ = sym["Type"]["Name"] if isinstance(sym["Type"], dict) else sym["Type"]
            if typ != "Function":
                continue
            name = sym["Name"]["Name"] if isinstance(sym["Name"], dict) else sym["Name"]
            starts.setdefault(sym["Value"] & ~1, set()).add(name)
            LINKED_FUNCTIONS.add(name)
    r = subprocess.run([objdump, "--dwarf=frames", elf], capture_output=True, text=True,
                       check=True)
    n = 0
    for pc, depth in parse_cfi(r.stdout).items():
        if depth is None:
            continue
        for fn in starts.get(pc & ~1, ()):
            if fn not in g.frames:
                g.frames[fn] = depth
                g.functions.add(fn)
                n += 1
    return n


# Per function the walk has no frame for, what the builtins table said about
# it: the archive that defines it and why that gave no frame. Read by the
# refusal, so its remedy names the archive and the recipe.
BUILTIN_HINTS: dict[str, str] = {}


def builtins_table_path(table: str | None, stated: str | None) -> Path | None:
    """`--builtins`, else `stack-builtins.json` beside `--table`."""
    if stated:
        return Path(stated)
    if table:
        p = Path(table).with_name("stack-builtins.json")
        return p if p.is_file() else None
    return None


def apply_builtins(g: Graph, archives: list[str], table: dict, nm: str) -> int:
    """Frames, from the builtins table, for functions the toolchain archives the
    link loaded define and no input or CFI states (phase-557 W9b). Keyed by
    each archive's code key, never by target: an archive the table holds no
    row for gives no frame, and a function it defines is refused with the
    archive and the recipe named. Returns how many functions got a frame."""
    BUILTIN_HINTS.clear()
    n = 0
    frameless = {fn for fn in g.functions if fn not in g.frames}
    seen: set[str] = set()
    for a in archives:
        path = Path(re.sub(r"\([^()]*\)$", "", a))
        if str(path) in seen or path.suffix not in (".a", ".rlib") or not path.is_file():
            continue
        seen.add(str(path))
        sha = stack_builtins.archive_code_key(path)
        rows = stack_builtins.frames_for(table, sha)
        if rows is not None:
            for fn in sorted(frameless):
                if fn in rows and fn not in g.frames:
                    g.frames[fn] = rows[fn]
                    n += 1
            unmeasured = stack_builtins.unmeasured_for(table, sha)
            for fn in frameless:
                if fn in g.frames:
                    continue
                if fn in unmeasured:
                    BUILTIN_HINTS.setdefault(
                        fn, f"{path.name} (code key {sha[:12]}) is in the builtins table, which "
                            f"could not measure it: {unmeasured[fn]}")
                elif stack_builtins.FIXED_POINT.match(fn):
                    BUILTIN_HINTS.setdefault(
                        fn, "GCC's fixed-point runtime (ISO TR 18037), which the builtins "
                            "recipe does not measure")
            continue
        if not (frameless - set(g.frames)):
            continue
        defined = stack_builtins.defined_names(path, nm)
        for fn in sorted((frameless - set(g.frames)) & defined):
            BUILTIN_HINTS.setdefault(
                fn, f"defined by {path} (code key {sha[:12]}), an archive "
                    f"config/stack-builtins.toml holds no row for: measure it with "
                    f"`{stack_builtins.RECIPE} {path}`")
    return n


_MAP_SECTION = re.compile(r"^ (?P<sec>\.\S+)(?:\s+0x(?P<addr>[0-9a-f]+)\s+0x[0-9a-f]+\s+(?P<file>\S.*))?$")
_MAP_FILE = re.compile(r"^\s+0x(?P<addr>[0-9a-f]+)\s+0x[0-9a-f]+\s+(?P<file>\S.*)$")
_MAP_SYMBOL = re.compile(r"^\s+0x[0-9a-f]+\s+(?P<name>[A-Za-z_.$][\w.$]*)$")


def placed_from(map_text: str, member_pred) -> set[str]:
    """Function symbols a GNU ld map PLACES from an input whose member name
    satisfies `member_pred` (the symbol lines under each placed input section,
    after `Linker script and memory map`; discarded sections are not placed)."""
    out: set[str] = set()
    _, sep, body = map_text.partition("Linker script and memory map")
    if not sep:
        return placed_from_lld(map_text, member_pred)
    cur_ok = False
    pending = False  # a section name alone on its line; its file is on the next
    for line in body.splitlines():
        m = _MAP_SECTION.match(line)
        if m:
            if m["file"] is None:
                pending, cur_ok = True, False
                continue
            pending = False
            mem = re.search(r"\(([^()]+)\)$", m["file"].strip())
            cur_ok = bool(int(m["addr"], 16)) and bool(mem) and member_pred(mem[1])
            continue
        if pending:
            m = _MAP_FILE.match(line)
            pending = False
            if m:
                mem = re.search(r"\(([^()]+)\)$", m["file"].strip())
                cur_ok = bool(int(m["addr"], 16)) and bool(mem) and member_pred(mem[1])
                continue
        if cur_ok:
            m = _MAP_SYMBOL.match(line)
            if m:
                out.add(m["name"])
    return out


def placed_symbol_files(map_text: str) -> dict[str, str]:
    """Each function symbol a link map PLACES -> the input it was placed from
    (`archive(member)` or an object path), GNU ld or LLD. The first input
    wins: a symbol two inputs place is a duplicate the link already refused."""
    out: dict[str, str] = {}
    _, sep, body = map_text.partition("Linker script and memory map")
    if sep:
        cur = None
        pending = False
        for line in body.splitlines():
            m = _MAP_SECTION.match(line)
            if m:
                if m["file"] is None:
                    pending, cur = True, None
                    continue
                pending = False
                cur = m["file"].strip() if int(m["addr"], 16) else None
                continue
            if pending:
                m = _MAP_FILE.match(line)
                pending = False
                if m:
                    cur = m["file"].strip() if int(m["addr"], 16) else None
                    continue
            if cur:
                m = _MAP_SYMBOL.match(line)
                if m:
                    out.setdefault(m["name"], cur)
        return out
    cur = None
    for line in map_text.splitlines():
        m = _LLD_ROW.match(line)
        if not m:
            continue
        indent, text = len(m[1]), m[2]
        if indent <= 2:
            cur = None
        elif indent <= 10:
            src = re.match(r"^(.*?):\(", text)
            cur = src[1] if src else None
        elif cur and not text.startswith((".L", "$")):
            out.setdefault(text, cur)
    return out


# Issue 3058 -- per frameless function, the object THIS build compiled it into
# when that object has no `.su` beside it. A compiler cache (sccache, ccache)
# restores an object on a hit and not the `-fstack-usage` output, so such a
# function reaches the walk with no frame; read by the refusal, which names the
# cause instead of a bare "no frame".
CACHE_HINTS: dict[str, str] = {}
# Issue 3067 -- frameless functions in objects this build compiled that no C or
# C++ compile produced (assembly, a Rust codegen unit, compiler-rt inside
# `compiler_builtins`). `-fstack-usage` never states a frame for these, cache
# or not, so the cache hint would name a cause that cannot apply.
FRAMELESS_NON_C: dict[str, str] = {}

# A CMake / Zephyr object named after its source: `net_if.c.obj`, `x.cpp.o`.
_C_OBJECT_NAME = re.compile(r"\.(c|cc|cp|cpp|cxx|c\+\+|C)\.(o|obj)$")
_CXX_SOURCE = (".c", ".cc", ".cp", ".cpp", ".cxx", ".c++", ".C")


def c_compile_objects(compile_commands: list[str]) -> set[str]:
    """Base names of the objects a C or C++ compile in these
    `compile_commands.json` files (a build system's, or a cc-rs fragment
    `nros_cc_flags::compile_commands` wrote, issue 2658) produces: the positive
    evidence that an object could have had a `.su`. Unreadable files add
    nothing."""
    out: set[str] = set()
    for cc in compile_commands:
        try:
            doc = json.loads(Path(cc).read_text())
        except (OSError, ValueError):
            continue
        for e in doc if isinstance(doc, list) else []:
            if not str(e.get("file", "")).endswith(_CXX_SOURCE):
                continue
            obj = e.get("output") or _c_object(_c_command_args(e))
            if obj:
                out.add(Path(obj).name)
    return out


def _from_c_compile(holder: str, obj: str, c_objects: set[str]) -> bool:
    """Did `obj` (inside archive `holder`, or the file itself) come from a C or
    C++ compile? A compile command naming it says so; otherwise the object's
    source suffix does. A member of an `.rlib` is Rust's unless a compile
    command names it."""
    if obj in c_objects:
        return True
    if holder.endswith(".rlib"):
        return False
    return bool(_C_OBJECT_NAME.search(obj))


def _object_stem(name: str) -> str:
    """`net_if.c.obj` -> `net_if.c`: GCC names a `.su` after the object it
    writes, with that object's last suffix dropped."""
    return name.rsplit(".", 1)[0] if "." in name else name


def note_cache_dropped_frames(g: "Graph", map_text: str, build_roots: list[str],
                              c_objects: set[str] | None = None) -> int:
    """Fill `CACHE_HINTS` for each function with no frame whose defining object
    sits under one of `build_roots` (compiled by this build, not shipped
    prebuilt), came from a C or C++ compile (`_from_c_compile`, over
    `c_objects` from `c_compile_objects`), and has no `.su` under those roots
    carrying its stem. Such an object from no C/C++ compile goes to
    `FRAMELESS_NON_C` instead (issue 3067). Returns how many functions
    `CACHE_HINTS` names."""
    CACHE_HINTS.clear()
    FRAMELESS_NON_C.clear()
    c_objects = c_objects or set()
    roots = [Path(r).resolve() for r in build_roots if Path(r).is_dir()]
    if not roots or not map_text:
        return 0
    stems = set()
    for r in roots:
        for f in frame_files(r):
            if f.suffix == ".su":
                stems.add(f.name[: -len(".su")])
    for fn, src in placed_symbol_files(map_text).items():
        if fn in g.frames or g.locals.get(fn, fn) in g.frames:
            continue
        mem = re.match(r"^(.*)\(([^()]+)\)$", src)
        holder, obj = (mem[1], mem[2]) if mem else (src, Path(src).name)
        try:
            where = Path(holder).resolve()
        except OSError:
            continue
        if not any(where == r or r in where.parents for r in roots):
            continue
        if _object_stem(obj) in stems:
            continue
        if _from_c_compile(holder, obj, c_objects):
            CACHE_HINTS[fn] = obj
        else:
            FRAMELESS_NON_C[fn] = obj
    return len(CACHE_HINTS)


def cache_hint_problem(missing: set[str]) -> str | None:
    """The refusal's line for frameless functions a compiler cache explains."""
    hit = sorted(fn for fn in missing if fn in CACHE_HINTS)
    if not hit:
        return None
    objs = sorted({CACHE_HINTS[fn] for fn in hit})
    return (f"{len(hit)} of them are defined by objects this build compiled with no `.su` "
            f"beside them ({', '.join(objs[:6])}{' ...' if len(objs) > 6 else ''}): a "
            "compiler cache (sccache, ccache) restored those objects without their "
            "-fstack-usage frames. Build the image's C and C++ without a compiler "
            "launcher (CMAKE_<LANG>_COMPILER_LAUNCHER, RULE_LAUNCH_COMPILE, or a sccache "
            "RUSTC_WRAPPER, which cc-rs adopts), then rebuild those objects")


def non_c_frameless_problem(missing: set[str]) -> str | None:
    """The refusal's line for frameless functions in objects no C or C++
    compile produced (issue 3067): a cache bypass cannot help them."""
    hit = sorted(fn for fn in missing if fn in FRAMELESS_NON_C)
    if not hit:
        return None
    objs = sorted({FRAMELESS_NON_C[fn] for fn in hit})
    return (f"{len(hit)} of them are defined by objects outside any C/C++ compile "
            f"({', '.join(objs[:6])}{' ...' if len(objs) > 6 else ''}): assembly or Rust, "
            "which -fstack-usage never states a frame for, cache or not. State each "
            "frame with --frame NAME=BYTES (read off its prologue), or accept a leaf "
            "with --external")


_LLD_ROW = re.compile(r"^\s*[0-9a-f]+\s+[0-9a-f]+\s+[0-9a-f]+\s+\d+( +)(\S.*?)\s*$")


def placed_from_lld(map_text: str, member_pred) -> set[str]:
    """`placed_from` for an LLD map (`VMA LMA Size Align Out In Symbol`): the
    three last columns are told apart by their indentation after `Align`
    (output section, input section, symbol)."""
    out: set[str] = set()
    cur_ok = False
    for line in map_text.splitlines():
        m = _LLD_ROW.match(line)
        if not m:
            continue
        indent, text = len(m[1]), m[2]
        if indent <= 2:  # an output section
            cur_ok = False
        elif indent <= 10:  # an input section: <file>(<member>):(<section>)
            mem = re.search(r"\(([^()]+)\):\(", text)
            cur_ok = bool(mem) and member_pred(mem[1])
        elif cur_ok and not text.startswith((".L", "$")):
            out.add(text)
    return out


def apply_linked_compiler_builtins(g: Graph, inputs: list[str], llvm_bin: str | None,
                                   placed: set[str] | None) -> int:
    """Frames for the `#[naked]` routines of a `compiler_builtins` the link
    took from an image's own staticlib (`-Zbuild-std` compiles it from the
    pinned toolchain's source, so no committed table can key it): read off
    those linked objects by the builtins decoder. Only `compiler_builtins`
    members, so a crate or C file that lost its own frame source still
    refuses. Returns how many functions got a frame."""
    frameless = {fn for fn in g.functions if fn not in g.frames}
    if placed is not None:
        # only a function the link took FROM compiler_builtins: an image's
        # staticlib also carries weakened copies of libgcc's routines (issue
        # 2092), and the copy the link placed is libgcc's
        frameless &= placed
    if not frameless:
        return 0
    ar = llvm_tool("llvm-ar", llvm_bin)
    objdump = llvm_tool("llvm-objdump", llvm_bin)
    nm = llvm_tool("llvm-nm", llvm_bin)
    n = 0
    # An LLD map names its inputs `archive(member)`: measure the archive.
    archives = []
    for a in inputs:
        m = _LLD_MEMBER.match(a)
        archives.append(m["archive"] if m else a)
    # ...and once extracted, its members are loose objects (one directory per
    # archive): measure the toolchain-runtime ones together, as one archive.
    loose: dict[Path, list[Path]] = {}
    for a in archives:
        p = Path(a)
        if p.suffix == ".o" and stack_builtins.is_linked_runtime(p.name) and p.is_file():
            loose.setdefault(p.parent, []).append(p)
    for objs in loose.values():
        # These objects are walked inputs, so their edges are the walk's:
        # each function takes its own frame only.
        got = stack_builtins.measure_objects(sorted(set(objs)), objdump, nm, own=True)
        for fn in sorted(frameless):
            if fn not in g.frames and "bytes" in got.get(fn, {}):
                g.frames[fn] = got[fn]["bytes"]
                n += 1
    for a in dict.fromkeys(archives):
        path = Path(a)
        if path.suffix not in (".a", ".rlib") or not path.is_file():
            continue
        r = subprocess.run([ar, "t", str(path)], capture_output=True, text=True)
        if r.returncode or not any(stack_builtins.is_linked_runtime(m)
                                   for m in r.stdout.split()):
            continue
        got = stack_builtins.measure_archive(path, objdump, nm, ar,
                                             only=stack_builtins.is_linked_runtime)
        for fn in sorted(frameless):
            if fn not in g.frames and "bytes" in got.get(fn, {}):
                g.frames[fn] = got[fn]["bytes"]
                n += 1
    return n


def apply_assembled_objects(g: Graph, inputs: list[str], llvm_bin: str | None) -> int:
    """Own frames for the frameless functions an ASSEMBLED input defines
    (issue 2897): an object CMake built from `.S`/`.s` source (`switch.S.obj`)
    has no `.su` and no bitcode, so its frame is what its instructions push,
    read by the same decoder as the toolchain's builtins. Own frames only:
    the object is a walk input, so its calls are already the walk's edges.
    An sp moved by a register still refuses, and so does a function the
    decoder cannot read. Only `stack_builtins.ASSEMBLED_ARCHES`. Returns how
    many functions got a frame."""
    frameless = {fn for fn in g.functions if fn not in g.frames}
    if not frameless:
        return 0
    ar = llvm_tool("llvm-ar", llvm_bin)
    objdump = llvm_tool("llvm-objdump", llvm_bin)
    nm = llvm_tool("llvm-nm", llvm_bin)
    objs: list[Path] = []
    with tempfile.TemporaryDirectory(prefix="nros-stack-asm-") as tmp:
        for a in dict.fromkeys(inputs):
            m = _LLD_MEMBER.match(a)
            if m:
                # an LLD map's `archive(member)`: the loose copy extract_members made
                continue
            p = Path(a)
            if p.suffix in (".o", ".obj") and stack_builtins.is_assembled(p.name) and p.is_file():
                objs.append(p)
            elif p.suffix == ".a" and p.is_file():
                r = subprocess.run([ar, "t", str(p)], capture_output=True, text=True)
                want = [mem for mem in r.stdout.split() if stack_builtins.is_assembled(mem)]
                if r.returncode or not want:
                    continue
                d = Path(tmp) / f"{len(objs)}-{p.stem}"
                d.mkdir()
                subprocess.run([ar, "x", "--output", str(d), str(p.resolve()), *want],
                               check=True)
                objs += [d / mem for mem in want if (d / mem).is_file()]
        objs = [o for o in objs
                if stack_builtins.object_arch(o.read_bytes()[:20])
                in stack_builtins.ASSEMBLED_ARCHES]
        if not objs:
            return 0
        got = stack_builtins.measure_objects(objs, objdump, nm, own=True)
    n = 0
    for fn in sorted(frameless):
        if "bytes" in got.get(fn, {}):
            g.frames[fn] = got[fn]["bytes"]
            n += 1
    return n


def extract_members(inputs: list[str], llvm_bin: str | None, cache: Path) -> list[str]:
    """`archive(member)` inputs (from an LLD map) as object files, extracted
    once per archive content into the cache. Other inputs pass through."""
    out: list[str] = []
    by_archive: dict[str, list[str]] = {}
    for i in inputs:
        m = _LLD_MEMBER.match(i)
        if m:
            by_archive.setdefault(m["archive"], []).append(m["member"])
        else:
            out.append(i)
    if not by_archive:
        return out
    ar = llvm_tool("llvm-ar", llvm_bin)
    for archive, members in by_archive.items():
        st = Path(archive).stat()
        key = hashlib.sha256(f"{archive}\0{st.st_size}\0{st.st_mtime_ns}".encode()).hexdigest()[:16]
        d = cache / "members" / key
        done = d / ".done"
        if not done.exists():
            d.mkdir(parents=True, exist_ok=True)
            subprocess.run([ar, "x", "--output", str(d), archive], check=True)
            done.touch()
        for mem in members:
            p = d / Path(mem).name  # `llvm-ar x` writes a member by its base name
            if not p.exists():
                raise SystemExit(f"nros-stack-floor: {archive} has no member `{mem}` the link "
                                 "map names; the archive changed after the link")
            out.append(str(p))
    return out


# A Rust codegen unit as a link map names it: an archive member
# `lib.a(<unit>.rcgu.o)` or a loose `<dir>/<unit>.rcgu.o`.
_RCGU_UNIT = re.compile(r"(?:^|[\s(/])([^\s()/]+\.rcgu)\.o(?=[):\s]|$)", re.M)


def linked_codegen_units(map_text: str) -> set[str]:
    """Every Rust codegen unit a link LOADED, by name (`<unit>.rcgu`), from a
    GNU ld or LLD `-Map` file. A unit's object and its `-C save-temps` bitcode
    share that name, so it says which bitcode is the image's (issue 2521)."""
    return set(_RCGU_UNIT.findall(map_text))


def unit_key(bc: Path) -> str | None:
    """The codegen unit a bitcode module was compiled for, or None when the
    name is not a codegen unit's (a module given by hand)."""
    n = bc.name
    for suf in (".thin-lto-after-pm.bc", ".bc"):
        if n.endswith(suf) and n[: -len(suf)].endswith(".rcgu"):
            return n[: -len(suf)]
    return None


def select_linked_bitcode(bcs: list[Path], units: set[str] | None) -> tuple[list[Path], int]:
    """The bitcode the link used (issue 2521). A build tree holds more Rust
    bitcode than one image links: a crate built by two cargo invocations (the
    C and C++ lanes), an rlib copy beside a staticlib. Walking the extra
    copies gave a path through functions the image does not contain, and
    which copy a site reached depended on the crate hashes, so on the
    project's path. With `units` (from the link map) a codegen unit the link
    did not load is left out, and one unit found twice with the same bytes is
    walked once. Without it, every module is kept, as before.
    Returns (kept, how many were left out)."""
    if units is None:
        return bcs, 0
    kept: list[Path] = []
    seen: dict[str, set[bytes]] = {}
    left = 0
    for bc in bcs:
        k = unit_key(bc)
        if k is None:
            kept.append(bc)
            continue
        k = resolve_unit(k, units)
        if k not in units:
            left += 1
            continue
        digest = hashlib.sha256(bc.read_bytes()).digest()
        if digest in seen.setdefault(k, set()):
            left += 1
            continue
        seen[k].add(digest)
        kept.append(bc)
    return kept, left


def expand_inputs(inputs: list[str], bitcode_dirs: list[str], llvm_bin: str | None,
                  cache: Path, units: set[str] | None = None) -> list[str]:
    """Objects and archives pass through; `.bc`, `.rlib` and every
    `--bitcode-dir` become llc objects (cached by bitcode + flags + llc).
    With `units` (the link map's codegen units), only the bitcode the link
    used is compiled."""
    out: list[str] = []
    bcs: list[Path] = []
    # Issue 2710 -- a fat-LTO dir's merged module goes through the same link
    # filter as every other unit. Its unit is the final crate's
    # `<crate>-<hash>.<crate>.<hash>-cgu.0.rcgu`, which the link map names as
    # the staticlib's member, so a run whose archive the image never loaded
    # is left out. (It used to be kept unconditionally, on the belief that
    # the map does not name a fat module by unit: a C image then walked both
    # its runs' merged modules while linking one.)
    fat_units = 0
    for d in bitcode_dirs:
        names = list(Path(d).glob("*.bc"))  # flat dir, not a walk
        objs = {p.name[: -len(".o")] for p in Path(d).glob("*.rcgu.o")}  # flat dir, not a walk
        picked = pick_codegen_bitcode(names, objs)
        if any(p.name.endswith(".rcgu.lto.input.bc") for p in names):
            fat_units += len(picked)
        bcs.extend(picked)
    for i in inputs:
        p = Path(i)
        if p.suffix == ".bc":
            bcs.append(p)
        elif p.suffix == ".rlib":
            bcs += rlib_bitcode(p, llvm_bin, cache)
        else:
            out.append(i)
    given = len(bcs)
    bcs, left = select_linked_bitcode(bcs, units)
    if given and not bcs:
        # Every module was filtered out: the walk would carry no Rust frames
        # at all and read far too shallow, which no row may be measured from.
        raise ToolMissing(
            f"nros-stack-floor: none of the {given} Rust bitcode module(s) under "
            f"--bitcode-dir is one the link map loaded ({fat_units} of them fat-LTO): "
            "the --bitcode-dir globs name another build, or the map is stale")
    llc = bitcode_tool("llc", bcs, llvm_bin)
    if left:
        print(f"nros-stack-floor: {left} Rust codegen unit(s) under --bitcode-dir are not in "
              "the link (another build of the crate, or a duplicate): not walked",
              file=sys.stderr)
    ir_objs = [str(llc_object(bc, llc, cache)) for bc in bcs]
    out += ir_objs
    EXPANDED_BITCODE[:] = bcs
    IR_OBJECTS.clear()
    IR_OBJECTS.update(ir_objs)
    IR_UNITS.clear()
    for bc, o in zip(bcs, ir_objs):
        m = _UNIT_IN_NAME.search(bc.name)
        if m:
            IR_UNITS[o] = m.group(1)
    return out


# The codegen modules the last `expand_inputs` compiled: the IR the typed
# indirect pass reads, so it sees exactly the code the frames came from.
EXPANDED_BITCODE: list[Path] = []
# The objects llc compiled from that bitcode, by the path `load_object` sees.
IR_OBJECTS: set[str] = set()
# Each of those objects' codegen unit (issue 2506): the unit's own native
# object, an archive member the link map names, is the same code.
IR_UNITS: dict[str, str] = {}
_UNIT_IN_NAME = re.compile(r"([^\s()/]+\.rcgu)(?:\.|$)")


def object_unit(obj: str) -> str:
    """What a LOCAL function's name is unique within (issue 2506). A Rust
    codegen unit, whether llc compiled it from bitcode or rustc's own object
    is an archive member: the walk loads both, and one unit's local is one
    function. Anything else (a C object) is its own."""
    if obj in IR_UNITS:
        return IR_UNITS[obj]
    m = _UNIT_IN_NAME.search(obj.rsplit("/", 1)[-1] if "(" not in obj else obj[obj.index("("):])
    return m.group(1) if m else obj
# Relocations that are a CALL or a branch to their symbol. Any other relocation
# in code that names a function loads its ADDRESS.
CALL_RELOCS = frozenset({
    "R_ARM_CALL", "R_ARM_JUMP24", "R_ARM_PC24", "R_ARM_PLT32", "R_ARM_THM_CALL",
    "R_ARM_THM_JUMP24", "R_ARM_THM_JUMP19", "R_ARM_THM_JUMP11", "R_ARM_THM_JUMP8",
    "R_ARM_THM_JUMP6", "R_RISCV_CALL", "R_RISCV_CALL_PLT", "R_RISCV_JAL",
    "R_RISCV_BRANCH", "R_RISCV_RVC_JUMP", "R_RISCV_RVC_BRANCH", "R_RISCV_RELAX",
    "R_AARCH64_CALL26", "R_AARCH64_JUMP26", "R_X86_64_PLT32", "R_X86_64_PC32",
    "R_386_PLT32", "R_386_PC32", "R_XTENSA_SLOT0_OP",
})


# ---------------------------------------------------------------------------
# Bound indirect calls (issue 2402)
#
# A call through a register used to be CHARGED (`--indirect fold`), not
# followed, and a charge is a guess: the mps2 bare-metal talker's run went
# through four of them (a Rust `dyn` call, the C RMW vtable, zenoh-pico's link
# write, and smoltcp below it) and the walk read 8 KB under the run, because
# the FIRST was charged a flat fold and nothing behind it was walked.
#
# `--indirect bind` turns every indirect site into ordinary call EDGES, so one
# walk follows them, and a cycle through a register is a cycle under the same
# recursion rule as a direct one. A site's targets come from the Rust codegen
# IR (the bitcode the frames were compiled from), narrowest first:
#
# 1. SLOT. The function pointer is loaded at a constant offset from a pointer
#    (a `dyn` vtable, the C RMW vtable, any table of functions). Its targets
#    are the functions at that offset in every constant table of functions,
#    PLUS every function of the site's type whose address escapes anywhere
#    else (a store, an argument, a non-constant global). The second half is
#    what keeps this an upper bound: a table filled at run time is reached by
#    a `store` of each function, so its functions are never lost.
# 2. TYPE. Otherwise: every address-taken function of the site's LLVM
#    function type.
# 3. ANY. A site in code with no IR (C, compiled by GCC), and a Rust site no
#    function of its type matches: every address-taken function in the image
#    (the relocation-derived set, which covers C). Never a flat fold.
#
# Types are coarse under opaque pointers (`ptr`), which only widens a set. A
# pointer cast between unrelated function types would escape (2); Rust needs
# `transmute` for that.
# ---------------------------------------------------------------------------

_IR_DEFINE = re.compile(r'^(define|declare)\s+(?:.*?\s)?(\S+?)\s+@("[^"]+"|[\w.$-]+)\((.*)\)')
_IR_ICALL = re.compile(r'\b(?:tail |musttail |notail )?call\s+(?:[a-z_]+(?:\([^)]*\))?\s+)*?'
                       r'(\S+?)(?: \([^)]*\))?\s+(%[\w.$-]+)\((.*)\)')
_IR_REF = re.compile(r'@("[^"]+"|[\w.$-]+)')
_IR_DIRECT = re.compile(r'\bcall\s+[^@%]*?@("[^"]+"|[\w.$-]+)\(')
_IR_PRIVATE = re.compile(r'^@("[^"]+"|[\w.$-]+)\s*=\s*private\b')
_IR_GLOBAL = re.compile(r'^@("[^"]+"|[\w.$-]+)\s*=\s*(?:[a-z_]+\s+)*?(constant|global)\s+(.*)$')
_IR_TYPEDEF = re.compile(r'^(%"[^"]+"|%[\w.$-]+)\s*=\s*type\s+(.*)$')
_IR_GEP_I8 = re.compile(r'^\s*(%[\w.$-]+)\s*=\s*getelementptr\s+(?:inbounds\s+|nuw\s+|nusw\s+)*i8,\s*ptr\s+(%[\w.$-]+),\s*i(?:32|64)\s+(-?\d+)\s*(?:,\s*!.*)?$')
_IR_GEP_AGG = re.compile(r'^\s*(%[\w.$-]+)\s*=\s*getelementptr\s+(?:inbounds\s+|nuw\s+|nusw\s+)*(.+?),\s*ptr\s+(%[\w.$-]+)((?:,\s*i(?:32|64)\s+-?\d+)+)\s*(?:,\s*!.*)?$')
_IR_LOAD_PTR = re.compile(r'^\s*(%[\w.$-]+)\s*=\s*load\s+(?:volatile\s+)?ptr,\s*ptr\s+(%[\w.$-]+)')
_IR_DATALAYOUT = re.compile(r'^target datalayout = "([^"]*)"')


def _split_top(s: str) -> list[str]:
    """Split on commas outside brackets and quotes."""
    parts, depth, cur, quote = [], 0, "", False
    for ch in s:
        if ch == '"':
            quote = not quote
        elif not quote:
            if ch in "([{<":
                depth += 1
            elif ch in ")]}>":
                depth -= 1
            elif ch == "," and depth == 0:
                parts.append(cur)
                cur = ""
                continue
        cur += ch
    if cur.strip():
        parts.append(cur)
    return [p.strip() for p in parts]


def _take_type(s: str) -> tuple[str, str]:
    """The leading LLVM type of `s`, and the rest."""
    s = s.strip()
    if s[:2] == "<{" or s[0] in "{[<":
        opener = "<{" if s[:2] == "<{" else s[0]
        depth = 0
        for i, ch in enumerate(s):
            if ch in "([{<":
                depth += 1
            elif ch in ")]}>":
                depth -= 1
                if depth == 0:
                    return s[: i + 1], s[i + 1:].strip()
        raise ValueError(f"unbalanced type in `{s[:60]}`")
    tok = s.split(None, 1)
    return tok[0], (tok[1] if len(tok) > 1 else "")


def _ir_arg_types(arglist: str) -> str:
    """`ptr noundef %a, { i32, i8 } %b` -> `ptr,{ i32, i8 }`."""
    out = []
    for a in _split_top(arglist):
        if not a or a == "...":
            continue
        out.append(_take_type(a)[0])
    return ",".join(out)


class _Layout:
    """Sizes and alignments of the IR types a table of functions is made of."""

    def __init__(self, ptr_bytes: int, named: dict[str, str]):
        self.ptr = ptr_bytes
        self.named = named

    def size_align(self, t: str) -> tuple[int, int]:
        t = t.strip()
        if t == "ptr" or t.startswith("ptr addrspace"):
            return self.ptr, self.ptr
        if t in self.named:
            return self.size_align(self.named[t])
        if t in ("float",):
            return 4, 4
        if t in ("double",):
            return 8, 8
        if t.startswith("i") and t[1:].isdigit():
            n = max(1, (int(t[1:]) + 7) // 8)
            a = 1
            while a < n:
                a *= 2
            return n, min(a, 8)
        if t[0] == "[":
            n, _, elem = t[1:-1].partition(" x ")
            es, ea = self.size_align(elem)
            return int(n) * es, ea
        if t[:2] == "<{":
            return sum(self.size_align(e)[0] for e in _split_top(t[2:-2])), 1
        if t[0] == "{":
            off, al = 0, 1
            for e in _split_top(t[1:-1]):
                es, ea = self.size_align(e)
                off = -(-off // ea) * ea + es
                al = max(al, ea)
            return -(-off // al) * al, al
        raise ValueError(f"no layout for `{t}`")

    def field_offsets(self, t: str) -> list[int]:
        t = self.named.get(t, t).strip()
        if t[:2] == "<{":
            out, off = [], 0
            for e in _split_top(t[2:-2]):
                out.append(off)
                off += self.size_align(e)[0]
            return out
        if t[0] == "{":
            out, off = [], 0
            for e in _split_top(t[1:-1]):
                es, ea = self.size_align(e)
                off = -(-off // ea) * ea
                out.append(off)
                off += es
            return out
        if t[0] == "[":
            n, _, elem = t[1:-1].partition(" x ")
            es = self.size_align(elem)[0]
            return [i * es for i in range(int(n))]
        return [0]

    def elem_type(self, t: str, i: int) -> str:
        t = self.named.get(t, t).strip()
        if t[:2] == "<{":
            return _split_top(t[2:-2])[i]
        if t[0] == "{":
            return _split_top(t[1:-1])[i]
        if t[0] == "[":
            return t[1:-1].partition(" x ")[2]
        return t


def _table_slots(lay: _Layout, t: str, value: str, base: int, out: list[tuple[int, str]],
                 starts: tuple[int, ...] = ()) -> None:
    """Each `ptr @fn` in a constant initializer, with its byte offset from the
    start of the global AND from the start of every aggregate enclosing it: a
    table nested in a bigger constant is reached through a pointer to the
    nested table, and loaded at offsets relative to that (issue 2402)."""
    value = value.strip()
    if value.startswith("@"):
        m = _IR_REF.match(value)
        if m:
            fn = m.group(1).strip('"')
            for s0 in {0, *starts}:
                out.append((base - s0, fn))
        return
    t = lay.named.get(t, t).strip()
    if value[:2] == "<{":
        body = value[2:-2]
    elif value[:1] in "{[" and value[-1:] in "}]":
        body = value[1:-1]
    else:
        return
    offs = lay.field_offsets(t)
    for i, el in enumerate(_split_top(body)):
        if i >= len(offs):
            break
        et, ev = _take_type(el)
        _table_slots(lay, et, ev, base + offs[i], out, starts + (base,))


def parse_ir_sites(text: str, drop_unlinked: bool = False):
    """From one module's textual IR:
    - `types`: each defined or declared function's type;
    - `sites`: each indirect call as (caller, callee type, slot offset or None);
    - `tables`: (offset, function) for every function in a constant
      aggregate initializer;
    - `escaped`: every function referenced anywhere ELSE (not as a direct
      callee and not inside a constant table);
    - `leaked`: slot offsets whose content is COPIED somewhere: a pointer
      loaded at a known offset, or a pointer to a field at a known offset,
      used as a value (stored, passed, returned, merged by a phi or select)
      rather than dereferenced or called. A function at a leaked offset in a
      table can then be called through any pointer of its type, so the
      binder treats it as escaped (issue 2402).
    - `dyn`: phase-592 W2 (RFC-0143 D1), what a Rust `dyn` call can reach:
      `sites`, the indexes in `sites` of the calls through a pointer rustc
      loaded from a vtable (it marks exactly those loads `!invariant.load`);
      `vtables`, each constant table global as `(slots, functions that
      reference it, referenced by another global or not private)`, for the
      binder to tell a table live code holds from one only dropped code did.
      Not by name: rustc spells a vtable `@vtable.N` or `@anon.<hash>.N` by
      version, and a `dyn` site binding to another table's slot of the same
      type only over-approximates.

    `drop_unlinked` (issue 2658, the Rust IR): a constant or global the linked
    image does not hold (`linked_away`) adds no table slot and no escape. The
    IR is every codegen unit's, the image only what `--gc-sections` kept, and a
    force-link anchor is a table of every export that the image drops. A
    `private` global never reaches a symbol table, so it is always kept."""
    types: dict[str, str] = {}
    sites: list[tuple[str, str, int | None]] = []
    tables: set[tuple[int, str]] = set()
    escaped: set[str] = set()
    named: dict[str, str] = {}
    ptr_bytes = 8
    lines = text.splitlines()
    for line in lines:
        m = _IR_TYPEDEF.match(line)
        if m:
            named[m.group(1)] = m.group(2).strip()
            continue
        m = _IR_DATALAYOUT.match(line)
        if m:
            for spec in m.group(1).split("-"):
                if spec.startswith("p:") or spec.startswith("p0:"):
                    ptr_bytes = int(spec.split(":")[1]) // 8
    lay = _Layout(ptr_bytes, named)
    cur = None
    off: dict[str, int] = {}
    fptr: dict[str, int] = {}
    unknown: set[str] = set()
    leaked: set[int] = set()
    vt_loads: set[str] = set()
    dyn_sites: set[int] = set()
    vt_slots: dict[str, set[tuple[int, str]]] = {}
    vt_fns: dict[str, set[str]] = {}
    vt_globals: set[str] = set()
    for line in lines:
        m = _IR_DEFINE.match(line)
        if m:
            name = m.group(3).strip('"')
            types[name] = f"{m.group(2)}({_ir_arg_types(m.group(4))})"
            cur = name if m.group(1) == "define" else None
            off, fptr, unknown, vt_loads = {}, {}, set(), set()
            continue
        if cur is None:
            g = _IR_GLOBAL.match(line)
            if g:
                gname = g.group(1).strip('"')
                if (drop_unlinked and not _IR_PRIVATE.match(line)
                        and LINK_MAP_DISCARDS is not None
                        and linked_away([gname])
                        and LINK_MAP_DISCARDS.confirms_global(_symbol_base(gname))):
                    DISCARDED_EVIDENCE["ir_globals"] += 1
                    continue
                rest = g.group(3)
                try:
                    t, v = _take_type(rest)
                    v = v.split(", align")[0].split(", section")[0]
                    slots: list[tuple[int, str]] = []
                    _table_slots(lay, t, v, 0, slots)
                    tables |= set(slots)
                    in_table = {f for _, f in slots}
                    if slots:
                        vt_slots[gname] = set(slots)
                        if not _IR_PRIVATE.match(line):
                            vt_globals.add(gname)
                except (ValueError, IndexError):
                    in_table = set()
                for r in _IR_REF.findall(rest):
                    r = r.strip('"')
                    if r not in in_table:
                        escaped.add(r)
                    if r != gname:
                        vt_globals.add(r)
            continue
        if line.startswith("}"):
            cur = None
            continue
        # Leaks first, against what is known BEFORE this line defines anything.
        for name in _value_uses(line, fptr, off):
            leaked.add(fptr[name] if name in fptr else off[name])
        gm = _IR_GEP_I8.match(line)
        if gm and gm.group(2) not in unknown:
            off[gm.group(1)] = off.get(gm.group(2), 0) + int(gm.group(3))
        else:
            gm = _IR_GEP_AGG.match(line) if not gm else None
            done = False
            if gm and gm.group(3) not in unknown:
                idx = [int(x.split()[-1]) for x in gm.group(4).split(",") if x.strip()]
                try:
                    t = gm.group(2).strip()
                    o = off.get(gm.group(3), 0) + idx[0] * lay.size_align(t)[0]
                    for i in idx[1:]:
                        o += lay.field_offsets(t)[i]
                        t = lay.elem_type(t, i)
                    off[gm.group(1)] = o
                    done = True
                except (ValueError, IndexError):
                    pass
            # A GEP this reader cannot place (a global base, a variable index,
            # an unknown type): what it points at has NO known offset, so a
            # load through it binds by type, never as slot 0.
            um = _IR_ANY_GEP.match(line)
            if um and not done and um.group(1) not in off:
                unknown.add(um.group(1))
        lm = _IR_LOAD_PTR.match(line)
        if lm and lm.group(2) not in unknown:
            fptr[lm.group(1)] = off.get(lm.group(2), 0)
        if lm and "!invariant.load" in line:
            vt_loads.add(lm.group(1))
        if " asm " not in line:
            c = _IR_ICALL.search(line)
            if c:
                if c.group(2) in vt_loads:
                    dyn_sites.add(len(sites))
                sites.append((cur, f"{c.group(1)}({_ir_arg_types(c.group(3))})",
                              fptr.get(c.group(2))))
        refs = _IR_REF.findall(line)
        if refs:
            direct = {x.strip('"') for x in _IR_DIRECT.findall(line)}
            for r in refs:
                r = r.strip('"')
                if r not in direct:
                    escaped.add(r)
                vt_fns.setdefault(r, set()).add(cur)
    vtables = {name: (sl, vt_fns.get(name, set()), name in vt_globals)
               for name, sl in vt_slots.items()}
    return types, sites, tables, escaped, leaked, {"sites": dyn_sites, "vtables": vtables}


_IR_ANY_GEP = re.compile(r'^\s*(%[\w.$-]+)\s*=\s*getelementptr\b')
_IR_NAME = re.compile(r'%[\w.$-]+')


def _value_uses(line: str, fptr: dict[str, int], off: dict[str, int]) -> list[str]:
    """The tracked names (a loaded pointer, a field address) this line uses as
    a VALUE: copied rather than dereferenced, compared or called."""
    names = [n for n in _IR_NAME.findall(line) if n in fptr or n in off]
    if not names:
        return []
    body = line.split("=", 1)[1] if re.match(r"^\s*%[\w.$-]+\s*=", line) else line
    b = body.strip()
    if b.startswith(("load ", "load volatile", "getelementptr", "icmp ", "fcmp ")):
        return []
    if b.startswith(("store ", "store volatile")):
        m = re.match(r"store\s+(?:volatile\s+)?ptr\s+(%[\w.$-]+)\s*,", b)
        return [m.group(1)] if m and m.group(1) in names else []
    c = re.search(r"\bcall\b|\binvoke\b", b)
    if c:
        # the argument list: the last top-level `(...)` after the callee
        m = re.search(r"(?:%[\w.$-]+|@(?:\"[^\"]+\"|[\w.$-]+))\((.*)\)", b)
        args = m.group(1) if m else ""
        return [n for n in _IR_NAME.findall(args) if n in names]
    if b.startswith(("atomicrmw", "cmpxchg")):
        return []
    return names


def bind_indirect_sites(g: Graph, modules, c_modules=None,
                        defined: set[str] | None = None,
                        c_uncovered: set[str] = frozenset(),
                        asm_bodies: set[str] = frozenset()) -> dict[str, int]:
    """Turn every indirect site into call edges (see the block comment above).
    `c_modules` (issue 2516): the image's C as clang IR, each
    `(parse_ir_sites(...), ir_direct_calls(...))`; None keeps every C site
    bound to every function C can hold. Returns how many sites each tier
    bound. `defined`: the functions the Rust IR DEFINES (has a body for);
    a function it only declares (a C function called over FFI) keeps its
    machine sites. Defaults to every typed name."""
    types: dict[str, str] = {}
    tables: set[tuple[int, str]] = set()
    escaped: set[str] = set()
    leaked: set[int] = set()
    for t, _, tb, esc, lk, *_ in modules:
        types.update(t)
        tables |= tb
        escaped |= esc
        leaked |= lk
    # A table function whose slot is copied somewhere can be called through
    # any pointer of its type: it has escaped (issue 2402).
    escaped |= {fn for o, fn in tables if o in leaked}
    # A candidate must have a body in the image: the IR also names functions
    # the link resolves elsewhere (cortex-m-rt's vector table names every
    # interrupt, each `PROVIDE`d to `DefaultHandler` by link.x).
    def real(fn: str) -> bool:
        return fn in types and fn in g.frames
    by_type: dict[str, set[str]] = {}
    for fn in escaped | {f for _, f in tables}:
        if real(fn):
            by_type.setdefault(types[fn], set()).add(fn)
    escaped_by_type: dict[str, set[str]] = {}
    for fn in escaped:
        if real(fn):
            escaped_by_type.setdefault(types[fn], set()).add(fn)
    at_slot: dict[tuple[int, str], set[str]] = {}
    for o, fn in tables:
        if real(fn):
            at_slot.setdefault((o, types[fn]), set()).add(fn)
    # Phase-592 W2 (RFC-0143 D1): a `dyn` site's pointer came out of a vtable,
    # so it reaches slot S of a vtable the image's live code holds, and only
    # that. Safe Rust reaches a `dyn T` slot through a `T` vtable alone, so an
    # escaped function of the slot's LLVM type (a callback handed over) is not
    # a target, and neither is a C function. A vtable is dead only when every
    # function referencing it is out of the image and a GNU link map names its
    # section discarded: under LTO a referrer can be inlined away and read as
    # absent while its code is live, so absence alone is not evidence.
    def referrer_dead(fn: str) -> bool:
        return (fn not in g.frames and LINK_MAP_DISCARDS is not None
                and LINK_MAP_DISCARDS.kind == "gnu" and linked_away([fn])
                and LINK_MAP_DISCARDS.confirms_global(_symbol_base(fn)))
    dyn_at_slot: dict[tuple[int, str], set[str]] = {}
    vt_dead = 0
    for m in modules:
        if len(m) < 6:
            continue
        for slots, fns, by_global in m[5]["vtables"].values():
            if not by_global and fns and all(referrer_dead(f) for f in fns):
                vt_dead += 1
                continue
            for o, fn in slots:
                if real(fn):
                    dyn_at_slot.setdefault((o, types[fn]), set()).add(fn)
    # A bound target must have a frame. The address-taken set also holds
    # entry points nothing CALLS: an exception vector (`z_arm_hard_fault`,
    # `z_arm_pendsv`: the vector table takes their address, the core enters
    # them) and assembly with no frame record. A direct call to such a
    # function still refuses the walk; only the over-approximate bound edges
    # skip it, and the summary names what they skipped.
    frameless: set[str] = set()

    def known(fns):
        out = set()
        for fn in fns:
            if fn in g.frames:
                out.add(fn)
            elif fn in g.functions:
                frameless.add(fn)
        return out
    anyset = known(g.address_taken | g.code_taken | {f for _, f in tables})
    # What a pointer that came from C can hold: a function C code takes the
    # address of, or a Rust function whose address escapes as a value (a
    # callback handed over). A Rust function that appears ONLY in a constant
    # table (a `dyn` vtable, the RMW vtable) is reached through that table,
    # never through a pointer C made.
    from_c = known(g.c_taken | {fn for fn in escaped if real(fn)})
    # An address-taken function with NO type in any IR (C, assembly, a
    # prebuilt library) can be the target of any site whatever the site's
    # type: nothing says its type differs (issue 2402). A Rust call through a
    # pointer to a user's C callback is exactly this.
    c_sigs, ctypes = c_site_closures(c_modules, c_uncovered) if c_modules else ({}, {})

    def sig(fn: str) -> str | None:
        if fn in types:
            return coarse_sig(types[fn])
        return coarse_sig(ctypes.get(fn))
    untyped = {fn for fn in anyset if fn not in types and fn not in ctypes}
    # issue 2516: a C function the clang IR types joins a typed Rust site
    # whose coarse type it matches, instead of every one.
    c_typed = {fn for fn in anyset if fn not in types and fn in ctypes}
    stats = {"slot": 0, "type": 0, "any": 0, "machine": 0, "c_typed": 0, "c_none": 0,
             "dyn": 0, "dyn_vtables_dead": vt_dead}
    direct = {c: set(ts) for c, ts in g.edges.items()}
    ir_sites: dict[str, int] = {}
    for m in modules:
        sites = m[1]
        dyn = m[5]["sites"] if len(m) > 5 else set()
        for i, (caller, t, slot) in enumerate(sites):
            ir_sites[caller] = ir_sites.get(caller, 0) + 1
            cands = set()
            if i in dyn and slot is not None and (slot, t) in dyn_at_slot:
                own = dyn_at_slot[(slot, t)]
                # An address-taken function no IR types (assembly, a prebuilt
                # library) keeps joining: nothing says it is not in a vtable
                # whose crate shipped no bitcode.
                cands = own | untyped
                note_bound(g, direct, caller, own, "slot")
                note_bound(g, direct, caller, cands - own, "type")
                g.edges.setdefault(caller, set()).update(cands)
                stats["slot"] += 1
                stats["dyn"] += 1
                continue
            if slot is not None and (slot, t) in at_slot:
                cands = at_slot[(slot, t)] | escaped_by_type.get(t, set()) | untyped
                tier = "slot"
                # Only the slot's own functions are slot-bound; an escaped or
                # untyped one joins by type.
                note_bound(g, direct, caller, at_slot[(slot, t)], "slot")
                note_bound(g, direct, caller, cands - at_slot[(slot, t)], "type")
            elif by_type.get(t):
                cands = by_type[t] | untyped
                tier = "type"
                note_bound(g, direct, caller, cands, "type")
            else:
                cands = from_c
                tier = "any"
                note_bound(g, direct, caller, cands, "any")
            if tier != "any" and c_typed:
                ct = coarse_sig(t)
                extra_c = {fn for fn in c_typed if sig_match(sig(fn), ct)}
                note_bound(g, direct, caller, extra_c, "c_type")
                cands = cands | extra_c
            g.edges.setdefault(caller, set()).update(cands)
            stats[tier] += 1
    # Machine-level sites the IR does not account for: every site in a C
    # object, and any a Rust function's machine code has beyond its IR's.
    for fn, n in list(g.indirect_sites.items()):
        # A function with IR: the IR's sites ARE its calls through a register
        # (the disassembly's count also matches jump-table and return
        # branches). A function without IR (C) has only the disassembly.
        # Only a body in the IR accounts for a function's sites: a `declare`
        # (a C function Rust calls over FFI) types it and shows none.
        # An inline-asm body's branches are not in its IR either.
        has_body = fn in (types if defined is None else defined) and fn not in asm_bodies
        extra = 0 if has_body else n
        base = fn.split(".", 1)[0]  # a GCC clone (`f.isra.0`, `f.part.0`) is f's code
        if extra > 0 and base in c_sigs:
            # issue 2516: a C function the clang IR covers. Its machine sites
            # take the coarse types of every site it or a same-TU callee has;
            # with none, they are not calls (jump tables, returns).
            want = c_sigs[base]
            if want:
                bound = (from_c if None in want else
                         {f for f in from_c if sig(f) is None or sig(f) in want})
                note_bound(g, direct, fn, bound, "c_type")
                g.edges.setdefault(fn, set()).update(bound)
                stats["c_typed"] += extra
            else:
                stats["c_none"] += extra
                stats.setdefault("c_none_fns", []).append(fn)
        elif extra > 0:
            # A C function's site holds what C can hold; a Rust function's
            # site the IR did not show (lowered from something) holds anything.
            note_bound(g, direct, fn, from_c, "machine")
            g.edges.setdefault(fn, set()).update(from_c)
            stats["machine"] += extra
            # issue 2653: which function, from which object, holds them
            stats.setdefault("machine_fns", {})[fn] = extra
        del g.indirect_sites[fn]
    stats["frameless"] = sorted(frameless)
    # Phase-592 W3b: what a C site of a given coarse type can hold, by the
    # same rule the machine sites above used, for one site at a time.
    def c_holdable(ct: str | None) -> set[str]:
        if ct is None:
            return set(from_c)
        return {f for f in from_c if sig(f) is None or sig(f) == ct}
    stats["_c_holdable"] = c_holdable
    return stats


# ---------------------------------------------------------------------------
# C call-site types (issue 2516)
# ---------------------------------------------------------------------------
#
# GCC objects carry no call-site types, so a C indirect call went to every
# function C can hold. The image's own C sources, compiled AGAIN by clang to
# IR at -O0 with the same defines, includes and target flags the build used,
# say what type each C call site has. Analysis only: the shipped objects stay
# GCC's. Three rules keep it an upper bound:
#
# - Types are compared COARSELY (`coarse_sig`): a pointer, a <=32-bit
#   integer, i64, float, double or an aggregate per argument. Clang and rustc
#   lower one C signature to IR identically for these targets, but a coarse
#   class absorbs the attribute and coercion spellings either may choose.
# - GCC inlines differently: a GCC function's machine sites take the types of
#   every site in its own -O0 body AND in every same-TU function it can reach
#   by direct calls (what it may have inlined). Only when that closure has no
#   site at all are its machine "sites" not calls (jump tables, returns).
# - Anything not covered keeps today's binding: a function no compiled TU
#   defines (assembly, a prebuilt library) and every function, if ANY linked
#   TU failed to compile (a static of the same name could hide in it).

_C_SOURCE = (".c",)
_C_KEEP_JOINED = ("-D", "-U", "-std=", "-mcpu", "-mthumb", "-mfloat-abi", "-mfpu", "-mabi",
                  "-march", "-mlittle-endian", "-mbig-endian", "-fshort-enums",
                  "-fno-short-enums", "-fshort-wchar", "-fsigned-char", "-funsigned-char")
_C_KEEP_PAIR = ("-D", "-U", "-imacros", "-include")
_C_DROP_PAIR = ("-o", "-MF", "-MT", "-MQ", "-I", "-isystem", "-iquote", "-idirafter")
_LINKED_OBJ = re.compile(r"\(([^()\s]+\.(?:o|obj))\)|^LOAD\s+(\S+\.(?:o|obj))\s*$", re.M)


def linked_object_names(map_text: str) -> set[str]:
    """The base names of every object a link map names (archive members and
    loose objects): which compile commands produced the image's C."""
    out: set[str] = set()
    for mem, loose in _LINKED_OBJ.findall(map_text):
        out.add(Path(mem or loose).name)
    return out


def _c_command_args(entry: dict) -> list[str]:
    import shlex
    return list(entry["arguments"]) if "arguments" in entry else shlex.split(entry["command"])


def _c_object(args: list[str]) -> str | None:
    for i, a in enumerate(args):
        if a == "-o" and i + 1 < len(args):
            return args[i + 1]
        if a.startswith("-o") and len(a) > 2:
            return a[2:]
    return None


_GCC_BUILTIN_INC = re.compile(r"/lib/gcc/[^/]+/[^/]+/include/?$")


# Issue 2998: a target flag the allowlist keeps can still be one clang
# rejects for that target (`-mabi=lp64` on aarch64: "unknown target ABI",
# which left 370 of 374 C TUs untyped on a qemu_cortex_a53 image). Such a
# flag is dropped ONLY when it is a no-op for GCC itself: GCC with and
# without it must agree on every predefined macro that fixes a C type's
# size or the calling convention, i.e. the flag restates GCC's default.
# (Comparing GCC with clang instead fails on macros the two compilers spell
# differently whatever the flags, `__ARM_FP`, `__WCHAR_UNSIGNED__`.)
# Anything else keeps the flag, and the TU stays untyped with clang's error.
_C_TARGET_FLAG = ("-mcpu", "-mthumb", "-mfloat-abi", "-mfpu", "-mabi", "-march",
                  "-mlittle-endian", "-mbig-endian", "-fshort-enums", "-fno-short-enums",
                  "-fshort-wchar", "-fsigned-char", "-funsigned-char")
_ABI_MACROS = re.compile(
    r"^#define (__SIZEOF_[A-Z0-9_]+__|__LP64__|_LP64|__ILP32__|__CHAR_UNSIGNED__|"
    r"__WCHAR_UNSIGNED__|__ARM_PCS(?:_VFP)?|__ARM_FP|__ARM_SIZEOF_[A-Z_]+|"
    r"__riscv_float_abi_[a-z]+|__riscv_xlen|__BYTE_ORDER__|__AARCH64EB__|__ARMEB__)\b(.*)$",
    re.M)


def _abi_macros(cmd: list[str]) -> dict[str, str] | None:
    """The ABI-fixing predefined macros of a compiler command, or None if
    it does not preprocess an empty file."""
    r = subprocess.run(cmd + ["-dM", "-E", "-x", "c", "-"], input="", capture_output=True,
                       text=True)
    if r.returncode != 0:
        return None
    return {m[1]: m[2].strip() for m in _ABI_MACROS.finditer(r.stdout)}


def clang_target_flag_drops(gcc: str, clang: str, target: str,
                            flags: tuple[str, ...]) -> tuple[frozenset[str], str | None]:
    """The target flags of one GCC command that clang's command must drop:
    those clang rejects for `target`, when GCC predefines the same ABI-fixing
    macros without them (the flag only restates GCC's default). Returns (drops, reason): an empty set
    and the reason when a rejected flag cannot be dropped safely (the TU
    then fails as before, untyped)."""
    base = [clang, f"--target={target}", "-Wno-everything", "-nostdinc"]
    rejected = [f for f in flags
                if subprocess.run(base + [f, "-fsyntax-only", "-x", "c", "-"], input="",
                                  capture_output=True, text=True).returncode != 0]
    if not rejected:
        return frozenset(), None
    want = _abi_macros([gcc, *flags])
    got = _abi_macros([gcc, *(f for f in flags if f not in rejected)])
    if want is None or got is None:
        return frozenset(), f"cannot compare the ABI without {', '.join(rejected)}"
    diff = sorted(k for k in set(want) | set(got) if want.get(k) != got.get(k))
    if diff:
        return frozenset(), (f"dropping {', '.join(rejected)} changes the ABI "
                             f"({', '.join(diff[:4])})")
    return frozenset(rejected), None


def clang_c_command(args: list[str], src: str, search: tuple[list[str], list[str]],
                    target: str, out: str, resource: str | None = None,
                    drop: frozenset[str] = frozenset()) -> list[str]:
    """The clang command that compiles `src` to bitcode the way `args` (a GCC
    command) compiled it: its defines and forced includes, its target flags,
    and GCC's own ordered include search (`search`: quote dirs, then the
    `<...>` list). GCC's compiler-builtin header dir (`stdatomic.h`,
    `stdarg.h`: written for GCC's builtins) is replaced by clang's own
    (`resource`), every other dir is kept in order.

    Typed-pointer bitcode, not `-opaque-pointers`: clang 14's opaque mode is
    experimental and crashed on 6 Zephyr TUs; the newer `llvm-dis` the walk
    already uses upgrades typed bitcode to opaque IR."""
    quote, angle = search
    keep: list[str] = []
    i = 1
    while i < len(args):
        a = args[i]
        if a in _C_KEEP_PAIR and i + 1 < len(args):
            keep += [a, args[i + 1]]
            i += 2
            continue
        if a in _C_DROP_PAIR:
            i += 2
            continue
        if a.startswith(_C_KEEP_JOINED) and a not in _C_KEEP_PAIR and a not in drop:
            keep.append(a)
        i += 1
    cmd = ["clang", f"--target={target}", "-c", "-emit-llvm", "-O0", "-Wno-everything",
           "-ferror-limit=1", "-fno-crash-diagnostics", "-nostdinc"]
    for q in quote:
        cmd += ["-iquote", q]
    for d in angle:
        if resource and _GCC_BUILTIN_INC.search(d):
            d = str(Path(resource) / "include")
        cmd += ["-I", d]
    return cmd + keep + ["-x", "c", src, "-o", out]


def gcc_search_dirs(args: list[str], src: str, cwd: str) -> tuple[list[str], list[str]]:
    """GCC's include search for this command: `cc <its flags> -E -v` on an
    empty TU, so `--specs`, `-I` order and the toolchain's own dirs are all
    as the build had them."""
    probe: list[str] = []
    i = 1
    while i < len(args):
        a = args[i]
        if a in ("-o", "-MF", "-MT", "-MQ"):
            i += 2
            continue
        if a == "-c" or a == src or a.startswith(("-M", "-W", "-o")):
            i += 1
            continue
        probe.append(a)
        i += 1
    r = subprocess.run([args[0], *probe, "-E", "-v", "-x", "c", os.devnull, "-o", os.devnull],
                       capture_output=True, text=True, cwd=cwd)
    v = r.stderr
    if '#include "..." search starts here:' not in v or "End of search list." not in v:
        raise RuntimeError(f"{args[0]} -E -v printed no search list")
    head, _, tail = v.partition('#include "..." search starts here:')
    quote_part, _, rest = tail.partition("#include <...> search starts here:")
    angle_part = rest.partition("End of search list.")[0]
    return quote_part.split(), angle_part.split()


def linked_c_entries(doc: list[dict], linked: set[str], ids=None) -> list[tuple]:
    """The C compile commands of `doc` whose object the link used:
    (directory, args, source, object). A link map names objects by base name,
    so two targets compiling `md5.c` both match it; an object that is not on
    disk was never built, so it cannot be the one linked. Cyclone's host-side
    `idl` library compiles a `md5.c` it generates at build time, and an
    embedded build lists that command without ever building it (issue 2818).

    An entry that states its object's identity (`nros_object`: size and
    FNV-1a-64, written by `nros_cc_flags::compile_commands` for C a cargo
    build script compiled) is taken only when `ids(<object base name>)` holds
    that identity: the bytes the link actually used. A stale build-script
    directory compiles the same sources to the same object names with other
    flags; it never matches (issue 2658). With no `ids`, such an entry is
    not taken, which keeps the looser binding."""
    out = []
    for e in doc:
        src = e.get("file", "")
        if not src.endswith(_C_SOURCE):
            continue
        args = _c_command_args(e)
        obj = _c_object(args)
        if obj is None or Path(obj).name not in linked:
            continue
        d = e["directory"]
        if not (Path(obj) if Path(obj).is_absolute() else Path(d, obj)).exists():
            continue
        want = e.get("nros_object")
        if want is not None:
            try:
                key = (int(want["size"]), int(str(want["fnv1a64"]), 16))
            except (KeyError, TypeError, ValueError):
                continue
            if ids is None or key not in ids(Path(obj).name):
                continue
        out.append((d, args, src, obj))
    return out


def fnv1a64(data: bytes) -> int:
    """FNV-1a, 64-bit: the object identity `nros_cc_flags::compile_commands`
    records (its Rust copy is tested against the same vectors)."""
    h = 0xCBF29CE484222325
    for b in data:
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def ar_members(path: str) -> dict[str, list[tuple[int, int]]]:
    """A static archive's members: base name -> [(offset, size)] of each
    member's data. GNU (`/`-terminated names, a `//` long-name table) and BSD
    (`#1/<len>`) archives; a thin or unreadable archive gives {}."""
    out: dict[str, list[tuple[int, int]]] = {}
    try:
        raw = Path(path).read_bytes()
    except OSError:
        return out
    if raw[:8] != b"!<arch>\n":
        return out
    pos, longnames = 8, b""
    while pos + 60 <= len(raw):
        hdr = raw[pos:pos + 60]
        name = hdr[:16].decode("latin-1").rstrip()
        try:
            size = int(hdr[48:58].decode("latin-1").strip() or 0)
        except ValueError:
            return out
        data = pos + 60
        if name == "//":
            longnames = raw[data:data + size]
        elif name.startswith("#1/"):
            n = int(name[3:])
            mname = raw[data:data + n].decode("latin-1").rstrip("\0")
            out.setdefault(Path(mname).name, []).append((data + n, size - n))
        elif name not in ("/", "/SYM64/", "__.SYMDEF", "__.SYMDEF SORTED"):
            if name.startswith("/") and name[1:].isdigit():
                off = int(name[1:])
                end = longnames.find(b"/\n", off)
                mname = longnames[off:end if end >= 0 else None].decode("latin-1")
            else:
                mname = name[:-1] if name.endswith("/") else name
            out.setdefault(Path(mname).name, []).append((data, size))
        pos = data + size + (size & 1)
    return out


class LinkedObjects:
    """The identities (size, FNV-1a-64) of the objects a link used, by base
    name, read from its inputs (loose objects and archive members), hashed
    only when a name is asked for."""

    def __init__(self, inputs: list[str]):
        self.loose: dict[str, list[str]] = {}
        self.archives: list[str] = []
        for i in inputs:
            if i.endswith((".a", ".rlib")):
                self.archives.append(i)
            else:
                self.loose.setdefault(Path(i).name, []).append(i)
        self._members: dict[str, dict[str, list[tuple[int, int]]]] | None = None
        self._ids: dict[str, set[tuple[int, int]]] = {}

    def __call__(self, name: str) -> set[tuple[int, int]]:
        if name in self._ids:
            return self._ids[name]
        if self._members is None:
            self._members = {a: ar_members(a) for a in self.archives}
        got: set[tuple[int, int]] = set()
        for p in self.loose.get(name, ()):
            try:
                b = Path(p).read_bytes()
            except OSError:
                continue
            got.add((len(b), fnv1a64(b)))
        for a, mem in self._members.items():
            for off, size in mem.get(name, ()):
                with open(a, "rb") as f:
                    f.seek(off)
                    b = f.read(size)
                got.add((len(b), fnv1a64(b)))
        self._ids[name] = got
        return got


def cc_fragments(dirs: list[str]) -> list[str]:
    """The `compile_commands.json` every cargo build script under these
    target directories wrote through `nros_cc_flags::compile_commands`
    (`<target-dir>[/<triple>]/<profile>/build/<crate>-<hash>/out/cc/<lib>/`).
    Which of them describe THIS image is decided per entry by object
    identity (`linked_c_entries`), never by location or file time."""
    out: set[str] = set()
    for d in dirs:
        # A glob spelling (`<bin>/**/nano_ros_*_ffi_*/target`) names several.
        # walk-ok: a cargo target dir is build output (untracked), and the glob is
        # the same spelling the BITCODE dirs use
        roots = glob_paths(d) if any(c in d for c in "*?[") else [d]
        for r in roots:
            root = Path(r)
            for depth in ("", "*/", "*/*/", "*/*/*/"):
                for f in root.glob(f"{depth}build/*/out/cc/*/compile_commands.json"):
                    out.add(str(f.resolve()))
    return sorted(out)


def c_ir_texts(compile_commands: list[str], linked: set[str], target: str,
               cache: Path, dis: str, readobj: str, jobs: int | None = None,
               ids=None) -> tuple[list[str] | None, set[str], str]:
    """Clang IR for every C translation unit the link used. Returns
    (texts, uncovered, note). A TU clang cannot compile (clang 14 refuses
    some GCC-only builtin uses) gives no IR, and every function its GCC
    object defines is `uncovered`: the binder keeps today's binding for that
    name, including a same-named static of another TU. texts is None when no
    C types can be trusted at all, and the note says why."""
    import concurrent.futures
    clang = shutil.which("clang")
    if not clang:
        return None, set(), "no clang on PATH"
    ver = subprocess.run([clang, "--version"], capture_output=True, text=True).stdout
    resource = subprocess.run([clang, "-print-resource-dir"], capture_output=True,
                              text=True).stdout.strip() or None
    entries = []
    for cc in compile_commands:
        try:
            doc = json.loads(Path(cc).read_text())
        except (OSError, ValueError) as e:
            return None, set(), f"{cc}: {e}"
        entries.extend(linked_c_entries(doc, linked, ids))
    if not entries:
        return None, set(), "no compile command produced an object the link used"
    probes: dict[tuple, tuple[list[str], list[str]]] = {}
    drops: dict[tuple, tuple[frozenset[str], str | None]] = {}

    def target_flags(args):
        return tuple(dict.fromkeys(a for a in args[1:] if a.startswith(_C_TARGET_FLAG)))

    def drop_for(args):
        key = (args[0], target_flags(args))
        if key not in drops:
            drops[key] = clang_target_flag_drops(args[0], clang, target, key[1])
        return drops[key][0]

    def search_for(d, args, src):
        key = (args[0], d, tuple(a for a in args[1:] if a != src and not a.startswith(("-D", "-o"))))
        if key not in probes:
            probes[key] = gcc_search_dirs(args, src, d)
        return probes[key]

    def one(item):
        d, args, src, obj = item
        sp = Path(src) if Path(src).is_absolute() else Path(d, src)
        op = Path(obj) if Path(obj).is_absolute() else Path(d, obj)
        search = search_for(d, args, src)
        h = hashlib.sha256()
        h.update(ver.encode())
        cmd = clang_c_command(args, str(sp), search, target, "-", resource, drop_for(args))
        h.update("\0".join(cmd).encode())
        h.update(sp.read_bytes())
        st = op.stat() if op.exists() else None
        h.update(f"{st.st_size if st else 0}:{st.st_mtime_ns if st else 0}".encode())
        out = cache / "cir" / f"{h.hexdigest()}.bc"
        if not out.exists():
            out.parent.mkdir(parents=True, exist_ok=True)
            import tempfile
            fd, tmp = tempfile.mkstemp(dir=out.parent, prefix=f"{out.name}.", suffix=".tmp")
            os.close(fd)
            try:
                cmd[-1] = tmp
                r = subprocess.run(cmd, cwd=d, capture_output=True, text=True)
                if r.returncode != 0:
                    errs = [ln for ln in r.stderr.splitlines() if "error:" in ln] or ["?"]
                    return None, f"{sp.name}: {errs[0].split('error:', 1)[-1].strip()}", op
                Path(tmp).replace(out)
            finally:
                Path(tmp).unlink(missing_ok=True)
        return ir_text(out, dis, cache), None, op

    texts: list[str] = []
    fails: list[tuple[str, Path]] = []
    # probes first, serially: they are few and shared
    for d, args, src, _ in entries:
        try:
            search_for(d, args, src)
            drop_for(args)
        except (RuntimeError, OSError) as e:
            return None, set(), f"{src}: {e}"
    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs or os.cpu_count() or 4) as ex:
        for text, err, op in ex.map(one, entries):
            if err:
                fails.append((err, op))
            else:
                texts.append(text)
    uncovered: set[str] = set()
    for err, op in fails:
        if not op.exists():
            return None, set(), f"{err}, and its object {op} is gone"
        for doc in readobj_json(readobj, ["--symbols"], [str(op)]):
            for sym in doc.get("Symbols", []):
                sy = sym["Symbol"]
                typ = sy["Type"]["Name"] if isinstance(sy["Type"], dict) else sy["Type"]
                if typ == "Function":
                    nm = sy["Name"]["Name"] if isinstance(sy["Name"], dict) else sy["Name"]
                    uncovered.add(nm.split(".", 1)[0])
    note = f"{len(texts)} of {len(entries)} linked C TU(s)"
    dropped = sorted({f for d, _ in drops.values() for f in d})
    C_TYPING.update(linked=len(entries), typed=len(texts), dropped_flags=dropped)
    if dropped:
        note += f"; GCC target flag(s) clang rejects, dropped with the ABI unchanged: {', '.join(dropped)}"
    kept = sorted({why for _, why in drops.values() if why})
    if kept:
        note += f"; kept (clang refuses the TU): {'; '.join(kept[:2])}"
    if fails:
        note += (f"; {len(fails)} clang cannot compile keep every function C can hold for the "
                 f"{len(uncovered)} function(s) they define ({'; '.join(e for e, _ in fails[:3])})")
    return texts, uncovered, note


_COARSE = {"ptr": "p", "i1": "i", "i8": "i", "i16": "i", "i32": "i", "i64": "l",
           "float": "f", "double": "d", "void": "v", "half": "h"}


def coarse_sig(t: str | None) -> str | None:
    """A function type as classes per position, `ret(args)` -> `i(p,i)`.
    None (matches anything) when the type cannot be read: a variadic site's
    callee type, an unparsable spelling."""
    if t is None:
        return None
    k = t.find("(")
    if k < 0 or not t.endswith(")") or "(" in t[:k] or "..." in t:
        return None
    ret, args = t[:k].strip(), t[k + 1:-1]

    def cls(x: str) -> str:
        x = x.strip()
        if x in _COARSE:
            return _COARSE[x]
        if x[:1] in "[{<":
            return "a"
        return x
    parts = [cls(a) for a in _split_top(args) if a.strip()]
    return f"{cls(ret)}({','.join(parts)})"


def sig_match(a: str | None, b: str | None) -> bool:
    return a is None or b is None or a == b


# A callee name no function has: marks a body with inline assembly, whose
# branches the IR cannot see (`blx r3` in Zephyr's `arch_switch_to_main_thread`).
IR_ASM = "\0asm"


def site_coarse_type(line: str) -> str | None:
    """A call's coarse type from its IR text; None when it cannot be read."""
    c = _IR_ICALL.search(line)
    return coarse_sig(f"{c.group(1)}({_ir_arg_types(c.group(3))})") if c else None


def apply_channel_bindings(g: Graph, pre: dict[str, set[str]],
                           sets: dict[str, list],
                           c_direct: list[dict[str, set[str]]],
                           rust_asm: set[str] = frozenset(),
                           c_holdable=None) -> dict:
    """Phase-592 W3 (RFC-0143 D2): rebind a caller whose every indirect site
    the channel classifier RESOLVED (`site_channels.resolved_sets`: the
    functions stored into the field, or passed as the parameter, the site
    calls through) to exactly those functions plus its direct calls.

    A caller is rebound only when nothing else could add a call:
    - every one of its sites resolved (a vtable slot or an untrusted channel
      keeps the whole caller's binding);
    - for a C function, every function it reaches by direct calls in its own
      translation unit resolved too, and none holds inline assembly: GCC may
      have inlined any of them, and their sites are then the caller's machine
      sites (the rule `c_site_closures` keeps for coarse types);
    - a C name two translation units define (a `static` twice) is skipped;
    - a Rust function with inline assembly is skipped (its branches are not
      in its IR).
    Phase-592 W3b, per site: with `c_holdable` (bind's rule for what a C
    site of one coarse type can hold) and `sets` entries `(set | None,
    call text)`, a C caller no longer needs every site resolved. Each site in
    its same-TU closure adds its channel's functions if resolved, and what a
    site of ITS OWN coarse type can hold if not, which is the coarse rule
    applied site by site instead of over the union of the closure's types.
    Rust callers keep the all-resolved rule (their unresolved sites are bound
    by slot or type, per site, by the bind itself).
    Returns {"callers", "edges_removed"}."""

    def val(x):
        return x[0] if isinstance(x, tuple) else x

    def line(x):
        return x[1] if isinstance(x, tuple) else ""
    owner: dict[str, int] = {}
    twice: set[str] = set()
    for i, d in enumerate(c_direct):
        for fn in d:
            if fn in owner:
                twice.add(fn)
            owner[fn] = i
    callers = removed = 0
    for caller, sites in sets.items():
        per_site = c_holdable is not None and caller in owner
        if caller not in g.edges or (not per_site and any(val(x) is None for x in sites)):
            continue
        if caller in owner:
            if caller in twice:
                continue
            d = c_direct[owner[caller]]
            seen, todo, ok = {caller}, [caller], True
            while todo and ok:
                f = todo.pop()
                if IR_ASM in d.get(f, ()) or (not per_site
                                              and any(val(x) is None for x in sets.get(f, []))):
                    ok = False
                    break
                for c in d.get(f, ()):
                    if c in d and c not in seen:
                        seen.add(c)
                        todo.append(c)
            if not ok:
                continue
            closure = seen
        else:
            if caller in rust_asm:
                continue
            closure = {caller}
        targets: set[str] = set()
        coarse: set[str] = set()
        for m in closure:
            for x in sets.get(m, []):
                v = val(x)
                if v is not None:
                    targets |= v
                else:
                    coarse |= c_holdable(site_coarse_type(line(x)))
        old = g.edges[caller]
        # Only ever narrows: clang's -O0 IR keeps an indirect call GCC
        # resolved or removed, and rebinding it must not ADD what the bind,
        # reading the machine code, found no call for.
        targets = {fn for fn in targets | coarse if fn in g.frames} & old
        new = set(pre.get(caller, set())) | targets
        for t in old - new:
            g.bound_tiers.pop((caller, t), None)
        removed += len(old - new)
        for t in targets - set(pre.get(caller, set())):
            g.bound_tiers[(caller, t)] = "c_type" if t in coarse else "channel"
        g.edges[caller] = new
        callers += 1
    return {"callers": callers, "edges_removed": removed}


def ir_direct_calls(text: str) -> dict[str, set[str]]:
    """Each defined function's direct callees, from one module's IR. A body
    with inline assembly also holds `IR_ASM`."""
    out: dict[str, set[str]] = {}
    cur = None
    for line in text.splitlines():
        m = _IR_DEFINE.match(line)
        if m:
            cur = m.group(3).strip('"') if m.group(1) == "define" else None
            if cur is not None:
                out.setdefault(cur, set())
            continue
        if cur is None:
            continue
        if line.startswith("}"):
            cur = None
            continue
        if " asm " in line:
            out[cur].add(IR_ASM)
        for c in _IR_DIRECT.findall(line):
            out[cur].add(c.strip('"'))
    return out


def c_site_closures(modules: list[tuple], uncovered: set[str] = frozenset()
                    ) -> tuple[dict[str, set[str | None]], dict[str, str]]:
    """From the C modules (each `(parse_ir_sites(...), ir_direct_calls(...))`):
    - each defined function's set of coarse site types, over itself and every
      same-module function it reaches by direct calls (what GCC may inline);
    - each function's type, where every C module that names it agrees
      (a name two TUs give different types is left untyped)."""
    sigs: dict[str, set[str | None]] = {}
    ctypes: dict[str, str] = {}
    conflict: set[str] = set()
    for (types, sites, *_), direct in modules:
        for fn, t in types.items():
            if fn in ctypes and ctypes[fn] != t:
                conflict.add(fn)
            ctypes.setdefault(fn, t)
        own: dict[str, set[str | None]] = {}
        for caller, t, _ in sites:
            own.setdefault(caller, set()).add(coarse_sig(t))
        for fn in direct:
            seen = {fn}
            stack = [fn]
            acc: set[str | None] = set()
            while stack:
                f = stack.pop()
                acc |= own.get(f, set())
                if IR_ASM in direct.get(f, ()):
                    acc.add(None)  # an asm branch can go anywhere
                for c in direct.get(f, ()):
                    if c in direct and c not in seen:
                        seen.add(c)
                        stack.append(c)
            sigs.setdefault(fn, set()).update(acc)
    for fn in conflict | set(uncovered):
        ctypes.pop(fn, None)
    for fn in uncovered:
        sigs.pop(fn, None)
    return sigs, ctypes


def ir_text(bc: Path, dis: str, cache: Path) -> str:
    import hashlib
    h = hashlib.sha256(bc.read_bytes()).hexdigest()
    p = cache / "ir" / f"{h}.ll"
    if not p.exists():
        import tempfile
        p.parent.mkdir(parents=True, exist_ok=True)
        # a name of this caller's own (issue 2500's rule): C TUs are
        # disassembled from several threads, and two links share the cache
        fd, tmp_name = tempfile.mkstemp(dir=p.parent, prefix=f"{p.name}.", suffix=".tmp")
        os.close(fd)
        tmp = Path(tmp_name)
        try:
            subprocess.run([dis, "-o", str(tmp), str(bc)], check=True)
            tmp.replace(p)
        finally:
            tmp.unlink(missing_ok=True)
    return p.read_text(errors="replace")


def local_key(name: str, obj: str) -> str:
    """The node of a LOCAL function `name` defined in input `obj` (an object
    path, or `archive(member)` as llvm-readobj and llvm-objdump both print it)."""
    return f"{name} [{obj}]"


def _sym_field(sym: dict, key: str):
    v = sym.get(key)
    return v["Name"] if isinstance(v, dict) else v


def local_functions(doc: dict) -> set[str]:
    """The functions one object defines with LOCAL binding."""
    out = set()
    for s in doc.get("Symbols", []):
        sym = s["Symbol"]
        sec = sym.get("Section", {})
        idx = sec.get("Value") if isinstance(sec, dict) else None
        if (_sym_field(sym, "Type") == "Function" and _sym_field(sym, "Binding") == "Local"
                and isinstance(idx, int) and idx > 0):
            out.add(_sym_field(sym, "Name"))
    return out


def load_object(g: Graph, paths: str | list[str], readobj: str, objdump: str) -> None:
    """Read objects/archives. Several paths go to ONE llvm-readobj and ONE
    llvm-objdump each: per-object processes were 5 s of a 5.3 s warm run
    (issue 2400), and every build pays that once measuring is per build.

    A LOCAL function is keyed by `local_key` (issue 2506): its name is only
    unique within its codegen unit. Call `separate_locals` once every input
    is loaded."""
    if isinstance(paths, str):
        paths = [paths]
    docs = readobj_json(readobj, ["-S", "--symbols", "-r"], paths)
    locals_in = {doc.get("FileSummary", {}).get("File", ""): local_functions(doc)
                 for doc in docs}

    def node(obj: str, name: str) -> str:
        if name in locals_in.get(obj, ()):
            k = local_key(name, object_unit(obj))
            g.locals[k] = name
            return k
        return name

    for doc in readobj_json(readobj, ["--stack-sizes"], paths):
        obj = doc.get("FileSummary", {}).get("File", "")
        for e in doc.get("StackSizes", []):
            ent = e["Entry"]
            for fn in ent["Functions"]:
                fn = node(obj, fn)
                g.frames[fn] = max(g.frames.get(fn, 0), ent["Size"])
                g.functions.add(fn)

    for doc in docs:
        obj = doc.get("FileSummary", {}).get("File", "")
        from_ir = obj in IR_OBJECTS
        secs = {s["Section"]["Index"]: s["Section"] for s in doc.get("Sections", [])}
        # function symbols per section: (start, end, name)
        by_sec: dict[int, list[tuple[int, int, str]]] = {}
        sym_is_func: dict[str, bool] = {}
        # issue 2658: every name each section defines, as the object spells it
        defs_by_sec: dict[int, set[str]] = {}
        for s in doc.get("Symbols", []):
            sym = s["Symbol"]
            name = sym["Name"]["Name"] if isinstance(sym["Name"], dict) else sym["Name"]
            typ = sym["Type"]["Name"] if isinstance(sym["Type"], dict) else sym["Type"]
            sec = sym.get("Section", {})
            idx = sec.get("Value") if isinstance(sec, dict) else None
            if typ not in ("Section", "File") and isinstance(idx, int) and idx > 0:
                defs_by_sec.setdefault(idx, set()).add(name)
            if typ == "Function":
                name = node(obj, name)
            if typ == "Function":
                sym_is_func[name] = True
                g.functions.add(name)
                if isinstance(idx, int) and idx > 0:
                    start = sym["Value"] & ~1  # Thumb bit
                    by_sec.setdefault(idx, []).append((start, start + max(sym["Size"], 1), name))
            elif typ == "Section" and isinstance(idx, int):
                pass
        for fns in by_sec.values():
            at: dict[int, set[str]] = {}
            for start, _end, name in fns:
                at.setdefault(start, set()).add(name)
            g.alias_groups.extend(grp for grp in at.values() if len(grp) > 1)
        sec_name_funcs: dict[str, list[str]] = {}
        for idx, fns in by_sec.items():
            sec_name_funcs[secs[idx]["Name"]["Name"] if isinstance(secs[idx]["Name"], dict)
                           else secs[idx]["Name"]] = [f[2] for f in fns]

        for rel in doc.get("Relocations", []):
            rsec = secs.get(rel["SectionIndex"])
            if not rsec:
                continue
            target_idx = rsec.get("Info")
            tsec = secs.get(target_idx)
            if not tsec:
                continue
            tname = tsec["Name"]["Name"] if isinstance(tsec["Name"], dict) else tsec["Name"]
            flags = {f["Name"] for f in tsec.get("Flags", {}).get("Flags", [])}
            is_code = "SHF_EXECINSTR" in flags
            if tname.startswith((".ARM.exidx", ".eh_frame", ".debug", ".stack_sizes")):
                continue
            # Issue 2658: a section the link discarded is not in the image, so an
            # address it holds is taken by nothing that runs. A force-link
            # anchor (a table of every FFI export, kept in the archive and
            # dropped from the image) made every export C-reachable, and every
            # C site with no IR bound to the whole API. Its calls stay edges:
            # they are unreachable anyway, and a direct call is never loose.
            # Two independent signals, or the evidence stays: no name the
            # section defines is in the image (a stripped or renamed local
            # alone must never drop a KEPT section's address takes), AND the
            # link map says the link discarded it.
            taken = not discarded_holder(defs_by_sec.get(target_idx, ()), obj, tname)
            if not taken:
                DISCARDED_EVIDENCE["relocs"] += len(rel.get("Relocs", []))
            for r in rel.get("Relocs", []):
                rr = r["Relocation"]
                tgt = rr["Symbol"]["Name"]
                if tgt in sec_name_funcs and len(sec_name_funcs[tgt]) == 1:
                    tgt = sec_name_funcs[tgt][0]
                else:
                    tgt = node(obj, tgt)
                if not sym_is_func.get(tgt) and tgt not in g.frames:
                    # undefined here: a call to another member/archive keeps its
                    # name; data refs to non-functions are dropped below
                    if tgt.startswith(".") or not tgt:
                        continue
                if is_code:
                    caller = None
                    for start, end, name in by_sec.get(target_idx, ()):
                        if start <= rr["Offset"] < end:
                            caller = name
                            break
                    if caller and caller != tgt or caller == tgt:
                        if caller:
                            g.edges.setdefault(caller, set()).add(tgt)
                    rtype = rr.get("Type", {})
                    rtype = rtype.get("Name", "") if isinstance(rtype, dict) else str(rtype)
                    if rtype not in CALL_RELOCS and taken:
                        g.code_taken.add(tgt)
                        if not from_ir:
                            g.c_taken.add(tgt)
                elif taken:
                    g.address_taken.add(tgt)
                    if not from_ir:
                        g.c_taken.add(tgt)

    dis = subprocess.run([objdump, "-d", "--no-show-raw-insn", *paths],
                         check=True, capture_output=True, text=True).stdout
    cur = None
    obj = ""
    for line in dis.splitlines():
        m = OBJ_HEADER_RE.match(line)
        if m:
            obj, cur = m.group(1), None
            continue
        m = FUNC_LABEL_RE.match(line)
        if m:
            cur = node(obj, m.group(1))
            continue
        if cur and INDIRECT_RE.search(line):
            g.indirect_sites[cur] = g.indirect_sites.get(cur, 0) + 1
            g.site_objects.setdefault(cur, obj)

    # Undefined references that are data-only were added to address_taken /
    # edges by name; anything never defined as a function is pruned at walk
    # time as "NO FRAME" unless named external.


OUTLINED_NAME = re.compile(r"^OUTLINED_FUNCTION_\d+$")


def separate_locals(g: Graph) -> list[str]:
    """Merge every LOCAL function back under its bare name, except LLVM's
    machine-outliner bodies that two codegen units (or a unit and a global)
    share a name with (issue 2506). Returns the names kept apart.

    The outliner numbers its `OUTLINED_FUNCTION_<n>` bodies from 0 in every
    module it runs on (opt-level `s`/`z`), so one name is unrelated code in
    each: merged, a root of one module reads the callees of another's body.

    Every other local keeps today's by-name walk, deliberately. Its name
    comes from the source, so two copies are almost always one body: a C
    header's `static inline` is instantiated in every TU that uses it, and
    the TUs' copies call the same things. Split per object they are also
    distinct steps a type-bound indirect chain takes before it repeats,
    where one name is a cycle the walk cuts at once: measured on the nucleo
    Zephyr rows, splitting zenoh-pico's 13 `_z_slice_clear` copies raised
    the walks 12-14 %. Two unrelated C statics of one name still merge, as
    before; that over-counts, the safe direction."""
    by_name: dict[str, list[str]] = {}
    for k, name in g.locals.items():
        by_name.setdefault(name, []).append(k)
    referenced = {t for ts in g.edges.values() for t in ts}
    referenced |= g.address_taken | g.code_taken
    ren = {}
    kept = []
    for name, keys in sorted(by_name.items()):
        if OUTLINED_NAME.match(name) and (
                len(keys) > 1 or name in g.functions or name in g.frames
                or name in referenced):
            kept.append(name)
        else:
            ren.update((k, name) for k in keys)
    if not ren:
        return kept

    def r(n: str) -> str:
        return ren.get(n, n)

    frames: dict[str, int] = {}
    for k, v in g.frames.items():  # copies merged by name: the largest frame
        frames[r(k)] = max(frames.get(r(k), 0), v)
    g.frames = frames
    edges: dict[str, set[str]] = {}
    for k, v in g.edges.items():
        edges.setdefault(r(k), set()).update(r(t) for t in v)
    g.edges = edges
    sites: dict[str, int] = {}
    for k, v in g.indirect_sites.items():
        sites[r(k)] = max(sites.get(r(k), 0), v)
    g.indirect_sites = sites
    g.address_taken = {r(n) for n in g.address_taken}
    g.code_taken = {r(n) for n in g.code_taken}
    g.c_taken = {r(n) for n in g.c_taken}
    g.functions = {r(n) for n in g.functions}
    g.alias_groups = [{r(n) for n in grp} for grp in g.alias_groups]
    for k in ren:
        del g.locals[k]
    return kept


# GCC `-fcallgraph-info=su`: one node per function, titled by its ASSEMBLER
# name (mangled for C++, `<file>:` prefixed when local) and labelled with its
# frame. Exact where a `.su` line is only a signature.
CI_NODE_RE = re.compile(r'node: \{ title: "(?P<title>[^"]+)" label: "[^"]*?\\n(?P<size>\d+) bytes')


def load_ci(g: Graph, f: Path) -> None:
    for m in CI_NODE_RE.finditer(f.read_text(errors="replace")):
        fn = m.group("title").rsplit(":", 1)[-1]
        g.frames[fn] = max(g.frames.get(fn, 0), int(m.group("size")))
        g.functions.add(fn)


def frame_files(root: Path) -> list[Path]:
    """Every `.su` / `.ci` under `root`, through symlinked directories: a
    build dir's `cargo` is a symlink into the shared cargo root when cargo dirs
    are shared, and every C file a build script compiles writes its `.su`
    there (`build_walk`, the one walk of build output)."""
    return sorted(build_files(root, (".su", ".ci")), key=lambda f: (f.suffix != ".su", str(f)))


def load_su(g: Graph, root: Path) -> None:
    if root.is_file():
        files = [root]
    else:
        files = frame_files(root)
    for f in files:
        if f.suffix == ".ci":
            load_ci(g, f)
            continue
        for line in f.read_text(errors="replace").splitlines():
            m = SU_RE.match(line)
            if not m:
                continue
            fn = m.group("fn")
            if "(" in fn:
                sig = cxx_su_signature(fn)
                g.su_signatures[sig] = max(g.su_signatures.get(sig, 0), int(m.group("size")))
                continue
            g.frames[fn] = max(g.frames.get(fn, 0), int(m.group("size")))
            g.functions.add(fn)


def cxx_su_signature(text: str) -> str:
    """`void ns::f(int) const` -> `ns::f(int) const`: drop the return type,
    which is everything before the last top-level space ahead of the first
    top-level `(`."""
    depth, cut = 0, None
    for i, ch in enumerate(text):
        if ch in "<[":
            depth += 1
        elif ch in ">]":
            depth -= 1
        elif ch == "(" and depth == 0:
            cut = i
            break
    if cut is None:
        return text
    head = text[:cut]
    depth, space = 0, -1
    for i, ch in enumerate(head):
        if ch == "<":
            depth += 1
        elif ch == ">":
            depth -= 1
        elif ch == " " and depth == 0:
            space = i
    return text[space + 1:]


def resolve_cxx_su_frames(g: Graph, demangle) -> None:
    """Give a frame to each frameless symbol whose C++ `.su` signature
    matches: an `extern "C"` function is its own name plus `()`-args, a
    mangled one is matched by its demangled text."""
    if not g.su_signatures:
        return
    bare = {}
    for sig, n in g.su_signatures.items():
        name = sig.split("(", 1)[0]
        if "::" not in name and "<" not in name:
            bare[name] = max(bare.get(name, 0), n)
    missing = [fn for fn in g.functions if fn not in g.frames]
    mangled = [fn for fn in missing if fn.startswith("_Z")]
    for fn in missing:
        if not fn.startswith(("_Z", "_R")) and fn in bare:
            g.frames[fn] = bare[fn]
    if mangled:
        for fn, text in zip(mangled, demangle(mangled)):
            if text in g.su_signatures:
                g.frames[fn] = g.su_signatures[text]


GCC_CLONE_NUM = re.compile(r"\.\d+$")


def alias_gcc_clones(g: Graph) -> None:
    """GCC names a clone `foo.isra.0` in the symbol table and `foo.isra` in
    its `.su` file, and writes ONE `.su` line for a body that identical-code
    folding gave several names. Give each such name its body's frame."""
    for fn in list(g.functions):
        if fn not in g.frames:
            base = GCC_CLONE_NUM.sub("", fn)
            if base != fn and base in g.frames:
                g.frames[fn] = g.frames[base]
    for grp in g.alias_groups:
        known = [g.frames[n] for n in grp if n in g.frames]
        if known:
            for n in grp:
                g.frames.setdefault(n, max(known))


def prune_data_refs(g: Graph) -> None:
    """A relocation from code to a symbol that is not a function anywhere
    (a static, a string) is data, not a call."""
    for caller, callees in g.edges.items():
        g.edges[caller] = {c for c in callees if c in g.functions or c in g.frames}
    g.address_taken = {f for f in g.address_taken if f in g.functions}


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def parse_indirect(s: str | None) -> tuple[str, int | None]:
    if s is None:
        return ("refuse", None)
    if s in ("fold", "fold1", "bind"):
        return (s, None)
    m = re.fullmatch(r"allowance:(\d+)", s)
    if m:
        return ("allowance", int(m.group(1)))
    raise SystemExit(f"--indirect: `{s}` is not `bind`, `fold`, `fold1` or `allowance:<bytes>`")


# ---------------------------------------------------------------------------
# The allowance table (config/stack-floors.toml), schema 2
# ---------------------------------------------------------------------------
#
# Floors are NOT in the table: they are measured every build (issue 2400,
# ruled 2026-11-10). The table holds what a build cannot measure:
#
#   floor = ceil8( (static_now + allowance) * (100 + margin_pct) / 100 )
#
# - `[[allowance]]`, per (image, target, role) — ruled (A), 2026-11-10: an
#   allowance belongs to the IMAGE SHAPE that was measured, not to its target,
#   because the static walk's indirect charge is wrong in both directions
#   (3-8 KB low on Rust images, 12.6 KB HIGH on the C talker), so one image's
#   measurement says nothing about another's. It is the twin's run-time peak
#   minus the static walk measured at the same time, and may be NEGATIVE: a
#   measured image's floor is then ~ its peak + margin, while the static part
#   still moves with every direct frame on every build. Each names issue
#   2402, which would retire it.
# - `[[policy]]` rows: the walk's cuts, externals and stated frames, each
#   filtered by optional `rmw` / `target` and each with a reason.
# - `[indirect.<rmw>]`: how indirect sites are charged in the static walk.
#
# An image with no row is UNMEASURED: it gets the static floor, a loud
# warning naming issue 2402, and `measured = false` in the result. A consumer
# (W4's CHECK) never refuses an unmeasured image — its static floor can be off
# by more than 12 KB either way — and refuses a measured one only.

# SNTP_RESYNC: Zephyr's SNTP re-sync thread, a stack of its own
# (`clock.sntp_resync_stack_bytes`), walked from its entry when the image
# starts it.
ROLES = ("OPEN", "SPIN", "SNTP_RESYNC")
ISSUE_ID = re.compile(r"^\d{4}$")
# `frame` is a known kind only so its refusal names the replacement (phase-557 W9)
POLICY_KINDS = ("cut", "external", "frame")
# The image SHAPE an allowance was measured on: the derived entity counts the
# build already carries (issue 2400, ruled 2026-11-12). An image whose counts
# differ from its row's is not the image that was measured, and is warned.
SHAPE_KNOBS = ("NROS_EXECUTOR_MAX_NODES", "NROS_ENTITY_MAX_PUBLISHERS", "NROS_ENTITY_MAX_SUBSCRIBERS",
               "NROS_ENTITY_MAX_QUERYABLES", "NROS_EXECUTOR_MAX_CBS", "NROS_EXECUTOR_ACTION_CLIENTS")
# `<template>/<lang>/<rmw>@<board>`: the key `nros new` stamps (the CLI's
# `stack_floor_template_key`, the one spelling). Any other key is a
# `<bringup>@<board>`.
TEMPLATE_KEY = re.compile(r"^(?P<template>[a-z][a-z-]*)/(?P<lang>rust|c|cpp)/"
                          r"(?P<rmw>[a-z][a-z0-9_-]*)@(?P<board>[a-z0-9][a-z0-9_.-]*)$")
NODE_ROLE_RS = "packages/cli/cargo-nano-ros/src/node_role.rs"

# phase-583 W4 (RFC-0071 D20) -- the image-key GRAMMAR: three shapes, told
# apart by their number of slashes. `<template>/<lang>/<rmw>@<board>` (two,
# `TEMPLATE_KEY`, `nros new`'s stamp), `<bringup>@<board>` (none), and an owned
# entry's program `<entry>/<exe>@<board>` (one). An exe name is rlm's:
# `[A-Za-z0-9_-]+`, never `/` or `@`. The twin and drift lanes import this,
# and the CLI's `stack_floor_image_key_shape` is its Rust twin.
_KEY_NAME = r"[A-Za-z0-9_-]+"
_KEY_BOARD = r"[a-z0-9][a-z0-9_.-]*"
BRINGUP_KEY = re.compile(rf"^(?P<bringup>{_KEY_NAME})@(?P<board>{_KEY_BOARD})$")
PROGRAM_KEY = re.compile(
    rf"^(?P<entry>{_KEY_NAME})/(?P<exe>{_KEY_NAME})@(?P<board>{_KEY_BOARD})$")


def parse_image_key(key: str) -> tuple[str, dict] | None:
    """`(shape, parts)` for an image key, `shape` one of `template`,
    `bringup` or `program`; `None` for a key that is none of them."""
    for shape, pat in (("template", TEMPLATE_KEY), ("program", PROGRAM_KEY),
                       ("bringup", BRINGUP_KEY)):
        m = pat.match(key)
        if m:
            return shape, m.groupdict()
    return None


def report_path(report_dir: Path, key: str) -> Path:
    """Where a build whose walk writes into `report_dir` puts the report for
    `key`: the ONE spelling every reader resolves through (the CLI's raise, the
    twin and drift lanes, the build's re-walk). `report_dir` is the road's own
    directory, which the build states (`nros run ... --dry-run --json`,
    `artifacts.stack_floor`): `<build>/nros/stack-floor` on the cmake and west
    roads, `<target dir>/nros-stack-floor/<triple|host>/<profile>/<bin>` on the
    cargo road, one per image (#6524). A program key's
    report is its program's; every other key's is the directory's one report."""
    parsed = parse_image_key(key)
    if parsed and parsed[0] == "program":
        return Path(report_dir) / parsed[1]["exe"] / "report.json"
    return Path(report_dir) / "report.json"


def report_dir_of_plan(text: str) -> tuple[Path | None, str]:
    """The directory a build's plan (`nros run ... --dry-run --json`) states
    its stack-floor walk wrote into, else (None, why)."""
    try:
        d = json.loads(text)["artifacts"]["stack_floor"]
    except (ValueError, KeyError, TypeError):
        return None, "the build's plan names no `stack_floor` artifact"
    return Path(d), ""


def plan_report_dir(nros: str, target: str | None, cwd: Path, lf, env: dict | None = None
                    ) -> tuple[Path | None, str]:
    """`report_dir_of_plan` of the plan `nros run` resolves for `target` (the
    project's one image when None), its stderr kept in the lane's log `lf`."""
    cmd = [nros, "run", *([target] if target else []), "--dry-run", "--json"]
    lf.write(f"\n$ {' '.join(cmd[1:])}\n")
    lf.flush()
    p = subprocess.run(cmd, cwd=cwd, stdout=subprocess.PIPE, stderr=lf, text=True, env=env)
    if p.returncode:
        return None, f"`nros {' '.join(cmd[1:])}` exited {p.returncode}"
    return report_dir_of_plan(p.stdout)


def template_names(root: Path) -> set[str]:
    """The `--template` values `nros new` takes, read from `Role::name`."""
    src = (root / NODE_ROLE_RS).read_text()
    body = src.split("pub fn name(self)", 1)[1].split("\n    }\n", 1)[0]
    return set(re.findall(r'Role::\w+ => "([a-z-]+)"', body))


def image_key_problems(where: str, image) -> list[str]:
    """An image key must parse as one of the grammar's three shapes. Every
    shape is one the drift lane can re-walk: a program key builds through the
    fixture row whose image names its entry (issue 2795)."""
    if not isinstance(image, str):
        return []
    if parse_image_key(image) is None:
        return [f"{where}: image key `{image}` is no template key "
                "(`<template>/<lang>/<rmw>@<board>`), bringup key (`<bringup>@<board>`) "
                "or program key (`<entry>/<exe>@<board>`)"]
    return []


def template_key_problems(where: str, image: str, root: Path) -> list[str]:
    """A template key must still name a template `nros new` has and a board
    that exists, or no image can be stamped with it again (ruled 2026-11-12)."""
    m = TEMPLATE_KEY.match(image)
    if not m:
        return []
    problems = []
    if m["template"] not in template_names(root):
        problems.append(f"{where}: template `{m['template']}` is not a `nros new --template` "
                        f"value any more ({NODE_ROLE_RS}); rename the row with the template")
    if not (root / "packages" / "boards" / f"nros-board-{m['board']}" / "nros-board.toml").is_file():
        problems.append(f"{where}: board `{m['board']}` has no packages/boards/"
                        f"nros-board-{m['board']}/nros-board.toml any more")
    return problems


def floor_formula(static_bytes: int, allowance: int, margin_pct: int) -> int:
    raw = -(-max(0, static_bytes + allowance) * (100 + margin_pct) // 100)
    return -(-raw // 8) * 8


_TEMPLATE_KEY = re.compile(r"^(?P<t>[a-z0-9_-]+)/(?P<lang>[a-z]+)/(?P<rmw>[a-z0-9_-]+)@(?P<board>\S+)$")


def board_floor(doc: dict, board: str, image: str | None = None) -> dict:
    """The main stack an UNMEASURED Rust Zephyr image on `board` is held to
    (phase-557 W10, user ruling 2026-11-21): the largest `peak` over the
    board's `[[observed]]` OPEN rows keyed by a Rust TEMPLATE key, plus
    `margin_pct`, rounded up to 8. A board with no such row gets
    `fallback_rust_main_stack`. An image with an OPEN row of its own is
    measured, and its own walk check holds it instead (`basis` "own-row",
    `floor` None).

    Returns {"board", "floor", "basis": "rows"|"fallback"|"own-row",
    "rows": [keys], "peak", "margin_pct", "fallback"}."""
    margin = int(doc["margin_pct"])
    fallback = doc.get("fallback_rust_main_stack")
    out = {"board": board, "margin_pct": margin, "fallback": fallback,
           "rows": [], "peak": None}
    own = [r for r in doc.get("observed", []) + doc.get("allowance", [])
           if image and r.get("image") == image and r.get("role") == "OPEN"]
    if own:
        return {**out, "floor": None, "basis": "own-row", "rows": [image]}
    rows = []
    for r in doc.get("observed", []):
        m = _TEMPLATE_KEY.match(str(r.get("image", "")))
        if (m and m["lang"] == "rust" and m["board"] == board and r.get("role") == "OPEN"
                and isinstance(r.get("peak"), int)):
            rows.append(r)
    if not rows:
        return {**out, "floor": fallback, "basis": "fallback"}
    peak = max(r["peak"] for r in rows)
    return {**out, "floor": floor_formula(peak, 0, margin), "basis": "rows",
            "rows": sorted(r["image"] for r in rows), "peak": peak}


def load_toml(path: Path) -> dict:
    """The AUTHORED table. Only the maintainer side reads it (--validate-table,
    --sync-json): a build reads the JSON twin, because a build runs on the
    user's Python and `tomllib` is 3.11+ (Ubuntu 22.04 ships 3.10)."""
    try:
        import tomllib  # Python 3.11+
    except ModuleNotFoundError:
        try:
            import tomli as tomllib
        except ModuleNotFoundError:
            raise SystemExit(f"nros-stack-floor: reading {path} needs Python 3.11+ (or the "
                             "`tomli` package); a build reads the .json twin instead")
    with open(path, "rb") as f:
        return tomllib.load(f)


def load_table(path: Path) -> dict:
    """The table a build passes: the `.json` twin, read with the standard
    library on every supported Python. A `.toml` path is the authored file."""
    if path.suffix == ".json":
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    return load_toml(path)


def json_twin(toml_path: Path) -> Path:
    return toml_path.with_suffix(".json")


def render_json_twin(doc: dict) -> str:
    """The one spelling of the twin, so a regeneration that changes nothing
    writes the same bytes."""
    return json.dumps(doc, indent=2, sort_keys=True) + "\n"


def twin_problems(toml_path: Path, doc: dict) -> list[str]:
    twin = json_twin(toml_path)
    fix = f"run `python3 scripts/nros-stack-floor.py --sync-json {toml_path.name}`"
    if not twin.is_file():
        return [f"{twin.name} is missing: builds read it ({fix})"]
    if twin.read_text(encoding="utf-8") != render_json_twin(doc):
        return [f"{twin.name} does not match {toml_path.name}: builds read the json, so an "
                f"edit to the toml reaches no build until the twin is regenerated ({fix})"]
    return []


def _matches(row: dict, rmw: str | None, target: str | None) -> bool:
    return (row.get("rmw") in (None, rmw)) and (row.get("target") in (None, target))


def find_allowance(doc: dict, image: str | None, target: str, role: str) -> dict | None:
    if not image:
        return None
    hits = [a for a in doc.get("allowance", [])
            if (a.get("image"), a.get("target"), a.get("role")) == (image, target, role)]
    return hits[0] if hits else None


def find_observed(doc: dict, image: str | None, target: str, role: str) -> dict | None:
    """issue 2402 — an `[[observed]]` row: a measured run-time peak that the
    static walk must COVER. It adds nothing to the floor."""
    if not image:
        return None
    hits = [a for a in doc.get("observed", [])
            if (a.get("image"), a.get("target"), a.get("role")) == (image, target, role)]
    return hits[0] if hits else None


# A recorded `static` that drifts (phase-557 W8, rule amended by issue 2400
# Ruling (C), 2026-11-18). The walk is a heuristic on a cyclic graph (issue
# 2550): an unrelated change re-cuts its cycle and moves it by a few KB either
# way. So only a RISE of more than the table's `drift_rise_pct` over the row's
# recorded max fails; a smaller rise, and any fall, is a note. A template's
# stamped stack carries the same tolerance (`nros new`'s `recorded_floor`
# reads the same key), so a rise this rule lets through still fits every fresh
# project.


def drift_rise_pct(doc: dict) -> int:
    """The table's drift tolerance, the ONE number the drift rule and the CLI
    stamp both read. Never a literal on either side."""
    v = doc.get("drift_rise_pct")
    if isinstance(v, bool) or not isinstance(v, int) or v < 0:
        raise SystemExit("nros-stack-floor: config/stack-floors.toml has no "
                         "`drift_rise_pct` (a non-negative integer percent)")
    return v


def drift_fall_pct(doc: dict) -> int:
    """The table's fall band (issue 3028): a walk more than this percent BELOW
    a row's recorded max is work to do, reported in the drift lane's job
    summary, never a failure. Wider than `drift_rise_pct`, because a per-cycle
    bound re-cuts its cycle a few KB either way."""
    v = doc.get("drift_fall_pct")
    if isinstance(v, bool) or not isinstance(v, int) or v < 0:
        raise SystemExit("nros-stack-floor: config/stack-floors.toml has no "
                         "`drift_fall_pct` (a non-negative integer percent)")
    return v


_WALK_BASES = ("exact", "cycle_bound")


def row_walk(row: dict, role: dict) -> tuple[int, list[str]]:
    """The walk a fresh build's report gives to compare with a row's recorded
    `static`: the walk itself. Every walked row states the basis its `static`
    was recorded under (`walk_basis`, "exact" or "cycle_bound";
    `--validate-table` refuses a row without one). When the build's basis
    differs (the exact search finished on a graph where the row recorded a
    bound, or ran out where it had finished), a note says so: the two are not
    the same kind of number, so the row is re-recorded rather than read as a
    rise or a fall."""
    depth = int(role["depth"])
    basis = role.get("walk_basis")
    if basis in _WALK_BASES and row.get("walk_basis") and basis != row["walk_basis"]:
        key = f"{row['image']} {row['role']}"
        return depth, [f"  note: {key}: the row records a {row['walk_basis']} walk and this build's "
                       f"is {basis} ({depth} B): re-record `static` and `walk_basis` together"]
    return depth, []


def static_drift(row: dict, walk: int, rise_pct: int,
                 fall_pct: int | None = None) -> tuple[str, list[str]]:
    """Compare a fresh walk with an `[[observed]]` or `[[drift]]` row's
    recorded `static`. Returns ("ok" | "note" | "work" | "fail", lines). One
    rule for every lane that re-walks a row (the nightly drift check, the
    merge-queue step and the twin lane).

    With `fall_pct`, a walk more than that percent BELOW the recorded `static` is
    "work" (issue 3028): it fails nothing, but the row's recorded max is now
    far enough above the walk that a real rise of up to the gap passes
    unseen, so the lane lists it in its job summary to be re-measured.
    Without it, every fall is a note, as before.

    The recorded max is max(static, walk_floor): `walk_floor` is the largest
    walk anyone saw (codegen itself differs by checkout path; the nucleo
    action server's `install_in_with_launch_params` frame is 7,728 B in one
    checkout and 7,736 B in another). Only a walk more than `rise_pct` above
    it fails."""
    key = f"{row['image']} {row['role']}"
    rec = int(row["static"])
    basis = max(rec, int(row.get("walk_floor") or 0))
    # Issue 2783: a row whose walk is an upper bound (`upper_bound`) is sized
    # from its `peak`, so its walk sizes nothing and a rise is not a failure.
    # A walk below the peak still is: a walk that binds every indirect call
    # must cover every path the image was seen to run.
    if row.get("upper_bound") and isinstance(row.get("peak"), int):
        if walk < row["peak"]:
            return "fail", [f"  FAIL: {key}: the walk ({walk} B) is BELOW the {row['peak']} B "
                            "this image was observed to use: the walk missed a path (a walker "
                            "defect, not a stack to raise)"]
        if walk * 100 > basis * (100 + rise_pct):
            return "note", [f"  note: {key}: the walk rose to {walk} B (recorded max {basis} B), "
                            f"through `{row['upper_bound']}`: an upper bound, so it sizes "
                            f"nothing; the row's stack is its peak {row['peak']} B + the margin"]
    if walk == rec:
        return "ok", [f"  OK: {key}: the walk is {walk} B, as recorded"]
    delta = walk - rec
    pct = 100.0 * delta / rec
    how = [f"    re-measure: set `static = {walk}` in this row of config/stack-floors.toml, then",
           "    python3 scripts/nros-stack-floor.py --sync-json config/stack-floors.toml",
           "    python3 scripts/nros-stack-floor.py --validate-table config/stack-floors.toml",
           "    and update every number derived from the row (a template's stamped stack and "
           "its tests)"]
    if walk * 100 > basis * (100 + rise_pct):
        over = 100.0 * (walk - basis) / basis
        return "fail", [f"  FAIL: {key}: the walk ROSE to {walk} B, {over:+.1f} % over the "
                        f"recorded max {basis} B (more than drift_rise_pct = {rise_pct} %). "
                        "A template stamped from the row is below the walk, so a fresh "
                        "project refuses to build"] + how
    # The fall band is under the recorded `static`, not the recorded max: a
    # `walk_floor` is a walk somebody saw on another checkout, so a walk below
    # it but at `static` is the row as recorded.
    if fall_pct is not None and walk * 100 < rec * (100 - fall_pct):
        return "work", [f"  WORK: {key}: the walk FELL to {walk} B, {pct:+.1f} % under the "
                        f"recorded static {rec} B (more than drift_fall_pct = {fall_pct} %). "
                        "Nothing fails, but until the row is re-measured a rise of up to "
                        f"{basis - walk} B passes this check unseen (issue 3028)",
                        "    re-measure: set `static` to the walk (with the date, host and "
                        "main in `method`), retire a `walk_floor` above it, then"] + how[1:]
    if delta > 0:
        return "note", [f"  note: {key}: the walk rose {delta:+d} B ({pct:+.1f} %): recorded "
                        f"{rec} B, walked {walk} B, within {rise_pct} % of the recorded max "
                        f"{basis} B, which a template's stamped stack carries"]
    return "note", [f"  note: {key}: the walk fell {delta:+d} B ({pct:+.1f} %): recorded "
                    f"{rec} B, walked {walk} B. A fall never fails (the walk re-cuts its "
                    "call cycle)" + ("" if fall_pct is None else
                                     f", and this one is within drift_fall_pct = {fall_pct} %")]


def validate_table(doc: dict, issue_ids: set[str], root: Path | None = None) -> list[str]:
    """Offline checks: needs no build output, so it can run on the fast line."""
    problems: list[str] = []
    if doc.get("schema") != 2:
        problems.append("`schema = 2` is missing or not 2")
    if not isinstance(doc.get("margin_pct"), int):
        problems.append("`margin_pct` (an integer percent) is missing")
    dr = doc.get("drift_rise_pct")
    if isinstance(dr, bool) or not isinstance(dr, int) or dr < 0:
        problems.append("`drift_rise_pct` (a non-negative integer percent: the drift "
                        "check's tolerance, which `nros new`'s stamp carries) is missing")
    df = doc.get("drift_fall_pct")
    if isinstance(df, bool) or not isinstance(df, int) or df < 0:
        problems.append("`drift_fall_pct` (a non-negative integer percent: how far a walk "
                        "may fall under a row before the drift lane lists the row as work, "
                        "issue 3028) is missing")
    elif isinstance(dr, int) and not isinstance(dr, bool) and df <= dr:
        problems.append(f"`drift_fall_pct` ({df}) must be wider than `drift_rise_pct` ({dr}): "
                        "a per-cycle bound re-cuts its cycle a few KB either way (issue 3028)")
    mf = doc.get("max_frame")
    if isinstance(mf, bool) or not isinstance(mf, int) or mf <= 0:
        problems.append("`max_frame` (the largest single stack frame our own code may "
                        "have, in bytes; `just check max-frame`) is missing")
    for i, row in enumerate(doc.get("frame_allow", [])):
        if not row.get("match") or not row.get("reason"):
            problems.append(f"[[frame_allow]] #{i + 1}: needs `match` and `reason`")
    fb = doc.get("fallback_rust_main_stack")
    if isinstance(fb, bool) or not isinstance(fb, int) or fb <= 0 or fb % 8:
        problems.append("`fallback_rust_main_stack` (the main stack, a positive multiple of "
                        "8, an unmeasured Rust Zephyr image gets on a board with no "
                        "measured template row) is missing")
    for i, row in enumerate(doc.get("policy", [])):
        where = f"[[policy]] #{i + 1}"
        kind = row.get("kind")
        if kind not in POLICY_KINDS:
            problems.append(f"{where}: kind must be one of {POLICY_KINDS}")
        key = "match" if kind == "cut" or (kind == "external" and "match" in row) else "name"
        if not row.get(key):
            problems.append(f"{where}: a {kind} needs `{key}`")
        if kind == "frame":
            problems.append(f"{where}: a hand-typed frame (`{row.get('name')}`) is retired "
                            "(phase-557 W9): C/C++ frames come from the compiler's `.su`, and a "
                            "toolchain builtin's from config/stack-builtins.toml, which "
                            f"`{stack_builtins.RECIPE} <archive>` measures")
        if not str(row.get("reason", "")).strip():
            problems.append(f"{where}: no reason ({row.get(key)})")
    seen: set[tuple] = set()
    for i, a in enumerate(doc.get("allowance", [])):
        k = (a.get("image"), a.get("target"), a.get("role"))
        where = f"[[allowance]] #{i + 1} {k}"
        if None in k or not a.get("rmw"):
            problems.append(f"{where}: needs `image`, `rmw`, `target` and `role`")
        if k in seen:
            problems.append(f"{where}: duplicate")
        seen.add(k)
        if a.get("role") not in ROLES:
            problems.append(f"{where}: role must be one of {ROLES}")
        if not str(a.get("reason", "")).strip():
            problems.append(f"{where}: no reason")
        iid = str(a.get("issue", ""))
        if not ISSUE_ID.match(iid):
            problems.append(f"{where}: must name the issue that retires it "
                            f"(`issue = \"NNNN\"`), got `{iid}`")
        elif issue_ids and iid not in issue_ids:
            problems.append(f"{where}: names issue {iid}, which has no file")
        m = a.get("measured") or {}
        for f in ("peak", "static", "method", "issue"):
            if f not in m:
                problems.append(f"{where}: measured.{f} missing")
        if isinstance(m.get("peak"), int) and isinstance(m.get("static"), int):
            if a.get("bytes") != m["peak"] - m["static"]:
                problems.append(f"{where}: bytes = {a.get('bytes')}, but measured.peak - "
                                f"measured.static = {m['peak'] - m['static']}")
        shape = a.get("shape")
        if not isinstance(shape, dict) or not shape:
            problems.append(f"{where}: no [allowance.shape] -- the entity counts it was "
                            f"measured on ({', '.join(SHAPE_KNOBS)})")
        else:
            for k, v in shape.items():
                if k not in SHAPE_KNOBS or not isinstance(v, int):
                    problems.append(f"{where}: shape.{k} -- a shape row is one of "
                                    f"{SHAPE_KNOBS}, an integer")
        if root is not None and isinstance(a.get("image"), str):
            problems += template_key_problems(where, a["image"], root)
        mode = (doc.get("indirect", {}).get(a.get("rmw") or "") or {}).get("mode")
        if mode == "bind":
            problems.append(f"{where}: [indirect.{a.get('rmw')}] binds every indirect call, so "
                            "its static walk is the floor and an allowance would move the "
                            "floor off it (issue 2402); record the measured peak as an "
                            "[[observed]] row instead")
    seen = set()
    for i, o in enumerate(doc.get("observed", [])):
        k = (o.get("image"), o.get("target"), o.get("role"))
        where = f"[[observed]] #{i + 1} {k}"
        if None in k or not o.get("rmw"):
            problems.append(f"{where}: needs `image`, `rmw`, `target` and `role`")
        problems += image_key_problems(where, o.get("image"))
        if k in seen:
            problems.append(f"{where}: duplicate")
        seen.add(k)
        if k in {(a.get("image"), a.get("target"), a.get("role"))
                 for a in doc.get("allowance", [])}:
            problems.append(f"{where}: the same image also has an [[allowance]] row")
        if o.get("role") not in ROLES:
            problems.append(f"{where}: role must be one of {ROLES}")
        if not isinstance(o.get("peak"), int) or o.get("peak", 0) <= 0:
            problems.append(f"{where}: needs a positive integer `peak`")
        if "twin_peers" in o:
            # Issue 2963 -- the host services the twin starts for this row.
            import twin_peers
            try:
                twin_peers.parse(o["twin_peers"])
            except ValueError as e:
                problems.append(f"{where}: {e}")
        if "unwalked" in o:
            # Issue 2834 -- a host image: sized from its peak, with no walk.
            if not str(o.get("unwalked", "")).strip():
                problems.append(f"{where}: `unwalked` needs the reason no walk covers it")
            for f in ("static", "walk_floor", "upper_bound"):
                if f in o:
                    problems.append(f"{where}: `{f}` records a walk; an `unwalked` row is "
                                    "sized from its peak alone")
        elif not isinstance(o.get("static"), int):
            problems.append(f"{where}: needs `static`, the walk the peak was checked against "
                            "(what `nros new` stamps a template's stack from), or `unwalked` "
                            "with the reason no walk covers it")
        elif isinstance(o.get("peak"), int) and o["static"] < o["peak"]:
            problems.append(f"{where}: static {o['static']} B is below the observed peak "
                            f"{o['peak']} B: the walk does not cover the run")
        for f in ("method", "issue"):
            if not str(o.get(f, "")).strip():
                problems.append(f"{where}: needs `{f}`")
        if "walk_floor" in o:
            wf = o["walk_floor"]
            if not isinstance(wf, int) or not isinstance(o.get("static"), int) \
                    or wf <= o["static"]:
                problems.append(f"{where}: `walk_floor` must be an integer above `static` (the "
                                "largest walk this image was seen to have; a smaller one "
                                "holds nothing)")
            if not str(o.get("walk_floor_reason", "")).strip():
                problems.append(f"{where}: `walk_floor` needs `walk_floor_reason`, the build "
                                "that walked it")
        if isinstance(o.get("static"), int) and "walk_basis" not in o:
            problems.append(f"{where}: needs `walk_basis`, the basis `static` was recorded under: "
                            + " or ".join(f"`{b}`" for b in _WALK_BASES))
        if "walk_basis" in o and o["walk_basis"] not in _WALK_BASES:
            problems.append(f"{where}: `walk_basis` is the basis `static` was recorded under: "
                            + " or ".join(f"`{b}`" for b in _WALK_BASES))
        if "upper_bound" in o and not _UPPER_BOUND.match(str(o["upper_bound"])):
            problems.append(f"{where}: `upper_bound` must read `<caller> -> <callee> (<tier>)`, "
                            "the first edge of the walk bound looser than a vtable slot, as "
                            "the build's report names it (`upper_bound_through`)")
        iid = str(o.get("issue", ""))
        if ISSUE_ID.match(iid) and issue_ids and iid not in issue_ids:
            problems.append(f"{where}: names issue {iid}, which has no file")
        shape = o.get("shape")
        if not isinstance(shape, dict) or not shape:
            problems.append(f"{where}: no [observed.shape] -- the entity counts it was "
                            f"measured on ({', '.join(SHAPE_KNOBS)})")
        if root is not None and isinstance(o.get("image"), str):
            problems += template_key_problems(where, o["image"], root)
    # A `[[drift]]` row records one image's walk for the drift check alone: no
    # build, no `nros new` and no twin lane reads this table, so it sizes and
    # refuses nothing. It is for an image whose walk is worth holding still
    # while its stack is not sized from the walk (the FreeRTOS C tutorial: its
    # walk is above the stack it ships with, and an UNMEASURED image warns).
    enforced = {(r.get("image"), r.get("target"), r.get("role"))
                for t in ("allowance", "observed") for r in doc.get(t, [])}
    seen = set()
    for i, d in enumerate(doc.get("drift", [])):
        k = (d.get("image"), d.get("target"), d.get("role"))
        where = f"[[drift]] #{i + 1} {k}"
        if None in k or not d.get("rmw"):
            problems.append(f"{where}: needs `image`, `rmw`, `target` and `role`")
        problems += image_key_problems(where, d.get("image"))
        if k in seen:
            problems.append(f"{where}: duplicate")
        seen.add(k)
        if k in enforced:
            problems.append(f"{where}: the same image has an [[allowance]] or [[observed]] row, "
                            "which the drift check already holds; drop one")
        if d.get("role") not in ROLES:
            problems.append(f"{where}: role must be one of {ROLES}")
        if not isinstance(d.get("static"), int) or d.get("static", 0) <= 0:
            problems.append(f"{where}: needs a positive integer `static`, the recorded walk")
        for f in ("peak", "shape"):
            if f in d:
                problems.append(f"{where}: `{f}` belongs to an [[observed]] row; a drift row "
                                "sizes nothing, so it records the walk and its band alone")
        if "walk_floor" in d:
            wf = d["walk_floor"]
            if not isinstance(wf, int) or not isinstance(d.get("static"), int) \
                    or wf <= d["static"]:
                problems.append(f"{where}: `walk_floor` must be an integer above `static` (the "
                                "largest walk this image was seen to have)")
            if not str(d.get("walk_floor_reason", "")).strip():
                problems.append(f"{where}: `walk_floor` needs `walk_floor_reason`, the build "
                                "that walked it")
        if "walk_basis" not in d:
            problems.append(f"{where}: needs `walk_basis`, the basis `static` was recorded under: "
                            + " or ".join(f"`{b}`" for b in _WALK_BASES))
        if "walk_basis" in d and d["walk_basis"] not in _WALK_BASES:
            problems.append(f"{where}: `walk_basis` is the basis `static` was recorded under: "
                            + " or ".join(f"`{b}`" for b in _WALK_BASES))
        for f in ("method", "issue"):
            if not str(d.get(f, "")).strip():
                problems.append(f"{where}: needs `{f}`")
        iid = str(d.get("issue", ""))
        if iid and not ISSUE_ID.match(iid):
            problems.append(f"{where}: `issue` must be a four-digit id, got `{iid}`")
        elif issue_ids and iid and iid not in issue_ids:
            problems.append(f"{where}: names issue {iid}, which has no file")
        if root is not None and isinstance(d.get("image"), str):
            problems += template_key_problems(where, d["image"], root)
    return problems


def shape_differences(row: dict, stated: dict[str, int]) -> list[str]:
    """`<knob> measured N, this image M` for each count the build stated that
    differs from the row's."""
    out = []
    for k, v in (row.get("shape") or {}).items():
        if k in stated and stated[k] != v:
            out.append(f"{k} measured {v}, this image {stated[k]}")
    return out


def parse_shape(specs: list[str]) -> dict[str, int]:
    out = {}
    for spec in specs:
        k, _, v = spec.partition("=")
        if not v.lstrip("-").isdigit():
            raise SystemExit(f"--shape `{spec}`: write KNOB=<count>")
        out[k] = int(v)
    return out


def apply_policy(args: argparse.Namespace, doc: dict) -> None:
    """Fill the walk's options from the table rows that match --rmw/--target
    (explicit flags still add)."""
    for row in doc.get("policy", []):
        if not _matches(row, args.rmw, args.target):
            continue
        if row["kind"] == "cut":
            args.cut = (args.cut or []) + [row["match"]]
        elif row["kind"] == "external":
            if "match" in row:
                args.external_match = (getattr(args, "external_match", None) or []) + [row["match"]]
            else:
                args.external = (args.external or []) + [row["name"]]
    ind = doc.get("indirect", {})
    ind = ind.get(args.rmw or "") or ind.get("default", {})
    args.indirect = args.indirect or ind.get("mode")
    args.fold_scope = (args.fold_scope or []) + list(ind.get("scope", []))
    if args.recursion_allowance is None:
        args.recursion_allowance = doc.get("recursion_allowance")
    if args.margin is None:
        args.margin = doc.get("margin_pct", 0)


def knob_text(knob: str, floor: int) -> str:
    """`--stack-knob` names what raises the stack, with `{bytes}` / `{kb}`
    standing for the floor in that knob's unit (`{kb}` rounds up), and
    `{bytes_kib}` for the floor in bytes rounded up to a whole KiB (a byte knob
    whose platform configures the stack in KiB, phase-581 W5)."""
    if "{" not in knob:
        return f"{knob} >= {floor}"
    kb = -(-floor // 1024)
    return knob.format(bytes=floor, kb=kb, bytes_kib=kb * 1024)


_KNOB_SET = re.compile(r"^([A-Za-z_][A-Za-z0-9_]*)=([0-9]+)$")


def check_stacks(results: dict, stacks: dict[str, int], knob: str,
                 raise_: bool = False, knobs: dict[str, str] | None = None
                 ) -> tuple[int, list[str], list[dict]]:
    """A build's CHECK (issue 2400): a MEASURED role whose floor exceeds its
    stated stack fails, naming the knob that raises it; an UNMEASURED one only
    warns (ruling (A)). A stack is never lowered here.

    Under `raise_` (an image that opted in, W2b) the measured case is not a
    failure but a RAISE, returned as `{role, stack, floor, knob, name, value}`
    for the driver to rebuild with, once, through the knob. A knob with no
    `NAME=<number>` form cannot be set by a driver, so it still fails."""
    rc, lines, raises = 0, [], []
    default_knob = knob
    for role, stack in stacks.items():
        r = results.get(role)
        if r is None:
            continue
        # A sched task authored its own stack: it is raised in `[tasks.*]`,
        # not by the board's knob (issue 2784).
        knob = (knobs or {}).get(role, default_knob)
        text = knob_text(knob, r["floor"])
        m = _KNOB_SET.match(text)
        # A floor taken from the measured peak (issue 2783) is a size, not
        # the walk's upper bound: it gets its hint, its check and its raise.
        ub = r.get("upper_bound_through") if r.get("floor_basis") != "peak" else None
        # Issue 2784 -- a floor whose path crosses an over-approximate bound
        # call is an UPPER BOUND of unknown looseness: it says nothing about a
        # size to set, so it never yields a raise hint or a raise.
        ub_text = ("" if not ub else
                   "an UPPER BOUND counting every function of each call cycle once (the exact "
                   "search ran out of budget), not a size to set" if ub[2] == "cycle_bound" else
                   f"an UPPER BOUND through `{ub[0]} -> {ub[1]}` (an indirect call bound "
                   f"by {ub[2]}, not by a vtable slot), not a size to set")
        if r["floor"] <= stack:
            lines.append(f"nros-stack-floor: {role} stack {stack} B holds the floor "
                         f"{r['floor']} B ({'measured' if r['measured'] else (r.get('unmeasured_reason') or 'unmeasured')})")
        elif r["measured"] and raise_ and m and ub:
            rc = 1
            lines.append(f"nros-stack-floor: ERROR: the {role} stack is {stack} B, below the "
                         f"measured floor {r['floor']} B. Not raised: the floor is {ub_text}. "
                         f"Set the stack by hand ({knob_text(knob, r['floor'])} covers it), or "
                         "tighten the walk")
        elif r["measured"] and raise_ and m:
            raises.append({"role": role, "stack": stack, "floor": r["floor"], "knob": text,
                           "name": m[1], "value": int(m[2])})
            lines.append(f"nros-stack-floor: RAISE: the {role} stack is {stack} B, below the "
                         f"measured floor {r['floor']} B; the image opted in to a raise, so "
                         f"it is rebuilt with {text}")
        elif r["measured"]:
            rc = 1
            lines.append(f"nros-stack-floor: ERROR: the {role} stack is {stack} B, below the "
                         f"measured floor {r['floor']} B. Raise it: "
                         f"{knob_text(knob, r['floor'])}")
        elif ub:
            lines.append(f"nros-stack-floor: WARNING: the {role} stack is {stack} B, below the "
                         f"UNMEASURED floor {r['floor']} B, which is {ub_text}. Not enforced "
                         "(no [[allowance]] row)")
        elif r.get("unmeasured_reason"):
            lines.append(f"nros-stack-floor: WARNING: the {role} stack is {stack} B, below this "
                         f"host's floor {r['floor']} B, which is not enforced. "
                         f"{r['unmeasured_reason'][0].upper()}{r['unmeasured_reason'][1:]}. "
                         f"If the image overflows, {knob_text(knob, r['floor'])} is the first "
                         "thing to try")
        else:
            lines.append(f"nros-stack-floor: WARNING: the {role} stack is {stack} B, below the "
                         f"UNMEASURED floor {r['floor']} B. Not enforced (no [[allowance]] row); "
                         f"if the image overflows, {knob_text(knob, r['floor'])} is the first "
                         "thing to try")
    return rc, lines, raises


def parse_check_stacks(args: argparse.Namespace) -> dict[str, int]:
    stacks: dict[str, int] = {}
    for spec in args.check_stack or []:
        role, _, n = spec.partition("=")
        if not n.isdigit():
            raise SystemExit(f"--check-stack `{spec}`: write ROLE=<bytes>")
        stacks[role.upper()] = int(n)
    return stacks


def unmeasured_refusal_warning(args: argparse.Namespace, stacks: dict[str, int],
                               lower: dict) -> str:
    """What an unmeasured image whose walk was refused is told (issue 2818).
    Ruling (A)(2) keeps it a warning, so the warning carries what the build
    knows: which image, which rmw, the stack it ships with, that nothing
    checked it, and how deep the walk got before it refused.
    `lower` maps a role to (path, root, [(fn, frame), ...] deepest first,
    upper_bound_edge or None). Counting missing frames as 0 makes the depth a
    lower bound only for a path the code can take: when the path crosses an
    indirect call bound looser than a vtable slot (`upper_bound_edge`), the
    path may not run at all, so the depth is said to be an upper-bound path,
    never "at least", and never a certain overflow (issue 2982, GitHub #5777)."""
    who = (f"image `{getattr(args, 'image', None) or '?'}` "
           f"(rmw {getattr(args, 'rmw', None) or 'none'}, "
           f"{getattr(args, 'target', None) or 'host'})")
    lines = [f"nros-stack-floor: WARNING: {who} is UNMEASURED and its stack-floor walk was "
             "refused (see above), so its stack is NOT CHECKED: it ships on the stack it "
             "states, and nothing has shown that is enough."]
    for role in sorted(stacks):
        stack = stacks[role]
        got = lower.get(role) or lower.get(role.lower())
        if got is None:
            lines.append(f"  {role}: stated stack {stack} B; the walk stated no depth at all.")
            continue
        path, root, frames, ub = got
        if ub is not None:
            lines.append(f"  {role}: stated stack {stack} B; before it refused, the walk "
                         f"summed a {path.depth} B path from `{root}` (every missing frame "
                         f"counted as 0), but that path crosses `{ub[0]} -> {ub[1]}`, an "
                         f"indirect call bound by {ub[2]} that the code may never make: an "
                         "UPPER-BOUND path, so it shows neither that the stack is enough "
                         "nor that it overflows.")
        else:
            lines.append(f"  {role}: stated stack {stack} B; the walk reached at least "
                         f"{path.depth} B from `{root}` before it refused (every missing "
                         "frame counted as 0).")
            if path.depth > stack:
                lines.append(f"  {role}: that is already MORE than the stack: this image "
                             "WILL overflow it.")
        if frames:
            lines.append(f"  {role}: deepest frames on that path: "
                         + ", ".join(f"{fn} ({n} B)" for fn, n in frames))
    lines.append("  To check it: give each function named above a frame (a `[[policy]]` row "
                 "in config/stack-floors.toml, or `-fstack-usage` on the library that defines "
                 "it), or measure the image (an `[[observed]]` row).")
    return "\n".join(lines)


def refused(args: argparse.Namespace, doc, refusals: list[str],
            lower: dict | None = None) -> int:
    """Every walk refusal (the fold's and a role's) ends here, so ruling (A)
    holds for both: under --check-stack an UNMEASURED image is never refused,
    the walk included; a measured one fails. `lower`: see
    `unmeasured_refusal_warning`."""
    print("nros-stack-floor: REFUSED\n" + "\n".join(refusals), file=sys.stderr)
    stacks = parse_check_stacks(args)
    measured_roles = [r for r in stacks
                      if doc is not None and find_allowance(doc, args.image, args.target, r)]
    if stacks and not measured_roles:
        print(unmeasured_refusal_warning(args, stacks, lower or {}), file=sys.stderr)
        return 0
    return 1


def write_report(path: str, args: argparse.Namespace, results: dict, stacks: dict[str, int],
                 refusals: list[str], raises: list[dict] | None = None,
                 lower: dict | None = None) -> None:
    """What this build measured, for a reader that is not a person: the twin
    lane (`scripts/stack-floor-twin.py`) compares a twin's peak with the
    static walk and the allowance THIS build used, so it reads them here
    rather than parsing a message. Written before the CHECK, so a failing
    build still says what it measured. The path list is left out; the
    walk's own output prints it. A REFUSED role keeps its path
    (`refused_roles`), because no output prints it and reading it otherwise
    takes a re-run with `--external` (issue 2982, GitHub #5777)."""
    doc = {
        "schema": 1,
        "image": args.image, "target": args.target, "rmw": args.rmw,
        "roles": {role: {k: v for k, v in r.items() if k != "path"}
                  for role, r in results.items()},
        "stacks": stacks,
        "refused": refusals,
        # issue 2982: how far each refused role's walk got, path included.
        # `upper_bound_through` set: the path crosses a call bound looser than
        # a vtable slot, so `depth` is an upper-bound path, not a lower bound.
        "refused_roles": {
            role: {"root": root, "depth": lp.depth, "path": lp.chain,
                   "deepest_frames": [[fn, n] for fn, n in frames],
                   "upper_bound_through": list(ub) if ub else None}
            for role, (lp, root, frames, ub) in (lower or {}).items()},
        # issue 3027: how the image-held functions were found, and every
        # word that matched an address with no relocation behind it
        "image_held": dict(IMAGE_HELD_EVIDENCE),
        # the knob values an opted-in image is rebuilt with (`--raise`)
        "raise": raises or [],
        # issue 2815: [[function, bytes], ...] over the table's `max_frame`
        "big_frames": [[fn, n] for fn, n in BIG_FRAMES],
        # issue 2998: {linked, typed, dropped_flags}, or {} when no C was typed
        "c_typing": dict(C_TYPING),
        # issue 2653: [{object, sites, functions}], the sites no type bound
        "untyped_sites": UNTYPED_SITES,
    }
    import tempfile
    out = Path(path)
    out.parent.mkdir(parents=True, exist_ok=True)
    # Both entries of one image write this one file (issue 2500): a private
    # name, then one atomic replace, so a reader never sees half of it.
    fd, tmp_name = tempfile.mkstemp(dir=out.parent, prefix=f"{out.name}.", suffix=".tmp")
    with os.fdopen(fd, "w") as f:
        f.write(json.dumps(doc, indent=2, sort_keys=True) + "\n")
    Path(tmp_name).replace(out)


STATED_FILE = "nros-stack-stated.json"


def stated_by_build(lines: list[str]) -> tuple[list[dict], list[str]]:
    """The stack a board's build STATED (issue 2400 W5): the rows of the one
    `nros-stack-stated.json` a build script of this image wrote into its
    `OUT_DIR` (`nros_board_common::stack_stated`), found through cargo's own
    JSON messages, and the files that held one. No file: the board states no
    stack. Two: two crates claim one stack, which is refused by the caller."""
    import cargo_out_dir  # the one reader of cargo's JSON stream
    files = [f for f in (Path(d) / STATED_FILE for d in cargo_out_dir.all_out_dirs(lines))
             if f.is_file()]
    if len(files) != 1:
        return [], [str(f) for f in files]
    doc = json.loads(files[0].read_text())
    if doc.get("schema") != 1:
        raise SystemExit(f"nros-stack-floor: {files[0]}: schema {doc.get('schema')} "
                         "(this walker reads 1)")
    rows = doc.get("stacks") or []
    for r in rows:
        missing = [k for k in ("role", "root", "bytes", "knob") if k not in r]
        if missing:
            raise SystemExit(f"nros-stack-floor: {files[0]}: a stack row has no "
                             + ", ".join(missing))
    return rows, [str(files[0])]


def build_profile_dirs(lines: list[str], target: str | None) -> list[Path]:
    """Where cargo put this image's TARGET intermediates (`deps/`, `build/`):
    `<build dir>/<target>/<profile>`, read off the `out_dir` cargo reported for
    each build script (`<that>/build/<pkg>-<hash>/out`). Cargo's
    `build.build-dir` moves intermediates out of `<target dir>` — `nros build`
    sets it for a caller-named `--target-dir` (RFC-0100 D13), a caller may set
    it, and so may a config file — so only cargo knows where they are."""
    import cargo_out_dir  # the one reader of cargo's JSON stream
    found: list[Path] = []
    for od in cargo_out_dir.all_out_dirs(lines):
        p = Path(od)
        if p.name != "out" or p.parent.parent.name != "build":
            continue
        prof = p.parent.parent.parent
        # `target` None: a cargo command that named no `--target`, whose units
        # all sit in `<build dir>/<profile>` with no triple segment.
        if (target is None or prof.parent.name == target) and prof not in found:
            found.append(prof)
    return found


def apply_stated(args: argparse.Namespace, rows: list[dict]) -> None:
    """The walk's roles, stated stacks and knob, from a board's stated rows.
    A `TASK` row is the board's sched-task trampoline and default task stack
    (issue 2784): it becomes one role per task of `--sched-tasks`, not a role
    of its own, so it is set aside here."""
    for r in [r for r in rows if r["role"].upper() == "TASK"]:
        args.task_root, args.task_stack, args.task_knob = r["root"], int(r["bytes"]), r["knob"]
    rows = [r for r in rows if r["role"].upper() != "TASK"]
    knobs = {r["knob"] for r in rows}
    if len(knobs) > 1:
        raise SystemExit("nros-stack-floor: the board states stacks with different knobs ("
                         + ", ".join(sorted(knobs)) + "); one walk names one knob")
    for r in rows:
        args.role = list(args.role or []) + [f"{r['role']}={r['root']}"]
        args.check_stack = list(args.check_stack or []) + [f"{r['role']}={r['bytes']}"]
    if knobs:
        args.stack_knob = knobs.pop()


def task_role(name: str) -> str:
    """A sched task's role name: `TASK_<NAME>`, a C identifier, so
    `--emit-defines` can spell it."""
    return "TASK_" + re.sub(r"[^A-Za-z0-9]", "_", name).upper()


_TASK_STACK_SYM = re.compile(r"^__nros_sched_task_stack_(\d+)$")
# A Rust entry's per-task reservation (`nros::main!`'s
# `__NROS_SCHED_TASK_MEMORY_<i>`), inside a mangled name.
_RUST_TASK_MEMORY = re.compile(r"__NROS_SCHED_TASK_MEMORY_\d+")


def rust_task_memory_linked(elf: str | None, nm: str | None) -> bool | None:
    """Whether the linked image holds any `nros::main!` task reservation; None
    when the image cannot be read. `nros::main!` reserves none for an image
    that names its board explicitly, which the entry's file cannot know."""
    if not elf or not nm or not Path(elf).is_file():
        return None
    r = subprocess.run([nm, elf], capture_output=True, text=True)
    return bool(_RUST_TASK_MEMORY.search(r.stdout))


def reserved_task_stacks(elf: str | None, nm: str | None) -> dict[int, int]:
    """The task stacks a C-ABI entry reserves as statics
    (`__nros_sched_task_stack_<i>`, `<rclc/detail/sched_task_memory_*.h>`):
    task index -> bytes, read off the LINKED image. The entry's macro has
    already applied the stated default and the port's floor, so this is the
    stack the task runs on, with no rule restated here."""
    if not elf or not nm or not Path(elf).is_file():
        return {}
    r = subprocess.run([nm, "-S", elf], capture_output=True, text=True)
    out = {}
    for line in r.stdout.splitlines():
        f = line.split()
        if len(f) == 4 and (m := _TASK_STACK_SYM.match(f[3])):
            out[int(m.group(1))] = int(f[1], 16)
    return out


def apply_sched_tasks(args: argparse.Namespace, reserved: dict[int, int] | None = None,
                      rust_linked: bool | None = None) -> list[str]:
    """Issue 2784 -- one role per sched task of the entry's priority plan
    (`--sched-tasks`, the `nros_priority_plan.json` codegen writes beside the
    TU), rooted at the board's task trampoline (`--task-root`). A task's stack
    is, in order:

    * the static the entry reserved for it (`reserved`: task index -> bytes,
      off the linked image). An entry that reserves task memory gives the boot
      task none: it runs on the boot thread, which the OPEN role is;
    * else its authored `stack_bytes`;
    * else the board's default task stack (`--task-stack`).

    Returns what is NOT checked, and why: a task with no stack anyone states
    is never counted as a pass."""
    path = getattr(args, "sched_tasks", None)
    if not path:
        return []
    try:
        plan = json.loads(Path(path).read_text())
    except (OSError, ValueError) as e:
        return [f"sched tasks not checked: {path}: {e}"]
    tasks = plan.get("sched_tasks") or []
    # The degenerate table, one `default` task, runs on the boot thread: the
    # OPEN role already is that thread.
    if len(tasks) == 1 and tasks[0].get("name") == "default":
        return []
    root = getattr(args, "task_root", None)
    default = getattr(args, "task_stack", None)
    key = plan.get("sched_task_key") or "<rtos>"
    reserved = dict(reserved or {})
    # Which tasks run on the boot thread. Read off the image (`reserved`), it
    # is every task the entry reserved no stack for. A Rust entry's file
    # (`nros-sched-tasks.json`, issue 2784) states it: `reserved_stack_bytes`
    # null is the boot task, 0 the port's default (no static), a number the
    # stack `nros::main!` reserves.
    boot = None
    if plan.get("reserves_task_memory") and rust_linked is False:
        notes_pre = ["the entry's file says its tasks have reserved stacks, but the image "
                     "links none (an explicit `board`), so each takes the board's default"]
        plan["reserves_task_memory"] = False
    else:
        notes_pre = []
    if plan.get("reserves_task_memory") is not None:
        reserved, boot = {}, set()
        if plan["reserves_task_memory"]:
            for i, t in enumerate(tasks):
                r = t.get("reserved_stack_bytes")
                if r is None:
                    boot.add(i)
                elif int(r) > 0:
                    reserved[i] = int(r)
    elif reserved:
        boot = {i for i in range(len(tasks)) if i not in reserved}
    # The family's boot task runs on the caller's thread whether or not memory
    # was reserved (a Rust entry's file states it).
    if isinstance(plan.get("boot_task"), int):
        boot = (boot or set()) | {plan["boot_task"]}
    notes = list(notes_pre)
    if not root:
        return [f"{len(tasks)} sched task(s) not checked: the board states no task "
                "trampoline (no TASK row)"]
    args.role_knobs = dict(getattr(args, "role_knobs", None) or {})
    for i, t in enumerate(tasks):
        name = t.get("name") or "?"
        role = task_role(name)
        authored = t.get("stack_bytes")
        own = f"[tasks.{name}.{key}] stack_bytes = {{bytes}}"
        if boot and i in boot:
            notes.append(f"{role}: runs on the boot thread (the runner's caller), so the "
                         "OPEN role checks it")
            continue
        if i in reserved:
            stack = reserved[i]
            args.role_knobs[role] = own
        elif authored:
            stack = int(authored)
            args.role_knobs[role] = own
        elif default:
            stack = int(default)
            if getattr(args, "task_knob", None):
                args.role_knobs[role] = args.task_knob
        else:
            notes.append(f"{role}: not checked: the task states no stack_bytes and the "
                         "board states no default task stack")
            continue
        args.role = list(args.role or []) + [f"{role}={root}"]
        args.check_stack = list(args.check_stack or []) + [f"{role}={stack}"]
    return notes


# Issue 2834 -- a host image has no walk: its deepest paths run through the
# host libc, whose frames the walk has no sizes for, so a walk would read low.
# Until a libc walk exists (deferred), a measured `[[observed]]` row marked
# `unwalked` sizes the stack from its peak plus the margin, as a row whose
# walk is only an upper bound is sized (issue 2783).
def measured_only(args: argparse.Namespace) -> int:
    """`--measured-only`: check a host image's stated stacks against its
    `[[observed]]` peaks, with no walk. A role with no row is not checked, and
    says so; a stack below its peak plus the margin fails, naming the knob."""
    if not (args.table and args.stated_by_build and args.target):
        raise SystemExit("nros-stack-floor: --measured-only needs --table, --target and "
                         "--stated-by-build")
    doc = load_table(Path(args.table))
    margin = args.margin if args.margin is not None else int(doc.get("margin_pct", 0))
    rows, files = stated_by_build(
        Path(args.stated_by_build).read_text(errors="replace").splitlines())
    if len(files) > 1:
        raise SystemExit("nros-stack-floor: more than one build script states a stack ("
                         + ", ".join(files) + "); one board states it")
    if not rows:
        print(f"nros-stack-floor: not checked: the board states no stack (no build "
              f"script of this image wrote {STATED_FILE})", file=sys.stderr)
        return 0
    results: dict = {}
    stacks: dict[str, int] = {}
    knobs: dict[str, str] = {}
    for r in rows:
        role = r["role"].upper()
        o = find_observed(doc, args.image, args.target, role)
        if o is None:
            print(f"nros-stack-floor: {role} stack of `{args.image}` ({args.target}) not "
                  f"checked: a host image has no walk, and no measured peak is recorded. "
                  "The image prints `nros: stack peak name=... used=N of=M` for each thread "
                  "when it ends; record the app thread's as an [[observed]] row with "
                  f"`unwalked` in {Path(args.table).with_suffix('.toml')}", file=sys.stderr)
            continue
        stacks[role] = int(r["bytes"])
        knobs[role] = r["knob"]
        floor = floor_formula(int(o["peak"]), 0, margin)
        results[role] = {
            "floor": floor, "floor_basis": "peak", "depth": None, "allowance": 0,
            "allowance_issue": o.get("issue"), "measured": True, "unmeasured_reason": None,
            "root": r["root"], "margin_pct": margin, "upper_bound_through": None,
            "unwalked": o.get("unwalked"),
        }
        print(f"nros-stack-floor: note: {role}: no walk on a host image; the floor is the "
              f"measured peak {o['peak']} B + {margin}%: {floor} B", file=sys.stderr)
    rc, lines, raises = check_stacks(results, stacks, "the stack size", raise_=args.raise_,
                                     knobs=knobs)
    if args.report:
        write_report(args.report, args, results, stacks, [], raises)
    for line in lines:
        print(line, file=sys.stderr)
    return rc


def apply_role_knobs(args: argparse.Namespace) -> None:
    """`--role-knob ROLE=TEXT`: what raises one role's stack, for a thread
    whose stack is not the one `--stack-knob` names (Zephyr's SNTP re-sync
    thread, sized by its own knob). Same `{bytes}` / `{kb}` as --stack-knob."""
    for spec in getattr(args, "role_knob", None) or []:
        role, _, text = spec.partition("=")
        if not role or not text:
            raise SystemExit(f"--role-knob `{spec}`: write ROLE=<what raises it>")
        args.role_knobs = dict(getattr(args, "role_knobs", None) or {})
        args.role_knobs[role.upper()] = text
    for spec in getattr(args, "role_thread", None) or []:
        role, _, name = spec.partition("=")
        if not role or not name:
            raise SystemExit(f"--role-thread `{spec}`: write ROLE=<thread name>")
        args.role_threads = dict(getattr(args, "role_threads", None) or {})
        args.role_threads[role.upper()] = name


def role_thread(args: argparse.Namespace, role: str) -> str | None:
    """The thread that runs `role`, for the twin lane's analyzer (issue 2963):
    the one `--role-thread` states, else `main` for OPEN (the main/boot
    thread), else None (the lane cannot tell which analyzer line is the
    role's, and says so)."""
    stated = (getattr(args, "role_threads", None) or {}).get(role.upper())
    return stated or ("main" if role.upper() == "OPEN" else None)


def run(args: argparse.Namespace) -> int:
    apply_role_knobs(args)
    stream = args.stated_by_build or args.cargo_messages
    if args.stated_by_build and args.cargo_messages:
        raise SystemExit("nros-stack-floor: give --stated-by-build or --cargo-messages, not both "
                         "(the first IS cargo's messages)")
    lines = Path(stream).read_text(errors="replace").splitlines() if stream else []
    if lines:
        # Issue 2658 -- the cargo road names every build script's OUT_DIR;
        # each C compile through nros_cc_flags::compile_commands left its
        # commands under it (`cc/<lib>/compile_commands.json`).
        import cargo_out_dir  # the one reader of cargo's JSON stream
        args.cc_fragment_files = sorted(
            str(f) for od in cargo_out_dir.all_out_dirs(lines)
            for f in Path(od).glob("cc/*/compile_commands.json"))
    if args.stated_by_build:
        rows, files = stated_by_build(lines)
        if len(files) > 1:
            raise SystemExit("nros-stack-floor: more than one build script states a stack ("
                             + ", ".join(files) + "); one board states it")
        if not rows:
            print(f"nros-stack-floor: not checked: the board states no stack (no build "
                  f"script of this image wrote {STATED_FILE})", file=sys.stderr)
            return 0
        apply_stated(args, rows)
    if getattr(args, "sched_tasks", None):
        try:
            nm = llvm_tool("llvm-nm", args.llvm_bin)
        except SystemExit:
            nm = None
        for n in apply_sched_tasks(args, reserved_task_stacks(args.cfi_elf, nm),
                                   rust_task_memory_linked(args.cfi_elf, nm)):
            print(f"nros-stack-floor: {n}", file=sys.stderr)
    if args.intermediates_from_build:
        if not stream:
            raise SystemExit("nros-stack-floor: --intermediates-from-build needs cargo's "
                             "messages (--stated-by-build or --cargo-messages)")
        if not args.target:
            raise SystemExit("nros-stack-floor: --intermediates-from-build needs --target")
        profs = build_profile_dirs(lines, None if args.untargeted else args.target)
        if not profs:
            raise SystemExit(
                f"nros-stack-floor: cargo reported no build script output for "
                f"{args.target} in {stream}, so where this image's "
                "intermediates are is unknown")
        for prof in profs:
            args.link_dir = (args.link_dir or []) + [str(prof / "deps"), str(prof / "build")]
            args.su = (args.su or []) + [str(prof / "build")]
            args.bitcode_dir = (args.bitcode_dir or []) + [str(prof / "deps")]
    doc = None
    if args.table:
        doc = load_table(Path(args.table))
        apply_policy(args, doc)
    if args.margin is None:
        args.margin = 0
    readobj = llvm_tool("llvm-readobj", args.llvm_bin)
    # Issue 2414 (2) -- what the walk cache keys on besides the graph: the
    # table's bytes, the walk's flags (not its paths: a rebuild in another dir
    # walks the same graph), and the toolchain that produced the frames.
    try:
        llc_id = subprocess.run([llvm_tool("llc", args.llvm_bin), "--version"],
                                capture_output=True, text=True).stdout.strip()
    except (OSError, SystemExit):
        llc_id = "?"
    _WALK_CACHE_CTX.clear()
    _WALK_CACHE_CTX.update({
        "table": hashlib.sha256(Path(args.table).read_bytes()).hexdigest()
                 if args.table and Path(args.table).is_file() else None,
        # EVERY argument but the ones that only name where things are: an
        # argument this list does not know is keyed, so the cache misses
        # rather than answering for a walk it did not do.
        "flags": {k: v for k, v in sorted(vars(args).items()) if k not in WALK_CACHE_PATH_ARGS},
        "toolchain": {"llc": llc_id, "target": args.target},
    })
    objdump = llvm_tool("llvm-objdump", args.llvm_bin)
    g = Graph()
    externals_unlinked: set[str] = set()
    cache = Path(args.llc_cache or Path.home() / ".cache" / "nros-stack-floor")
    units: set[str] | None = None
    dropped: list[str] = []
    if args.link_map:
        mp = Path(args.link_map)
        units = linked_codegen_units(mp.read_text(errors="replace")) or None
        kept, dropped = link_map_inputs(mp, [Path(d) for d in (args.link_dir or [mp.parent])])
        if not kept:
            raise SystemExit(f"nros-stack-floor: {mp} names no input under the link directory: "
                             "the map is not a GNU ld or LLD map, or --link-dir is wrong")
        args.inputs = extract_members(kept, args.llvm_bin, cache) + list(args.inputs)
        if dropped:
            print(f"nros-stack-floor: {len(dropped)} toolchain input(s) outside the link "
                  "directory not walked (calls into them are external leaves)", file=sys.stderr)
    if args.sysroot:
        if not args.target:
            raise SystemExit("nros-stack-floor: --sysroot needs --target")
        # a crate whose linked units have bitcode under --bitcode-dir (build-std)
        # is not the sysroot's to supply
        in_dirs = {k for d in bitcode_dirs_expanded(args.bitcode_dir or [])
                   for k in (unit_key(p) for p in Path(d).glob("*.bc")) if k}
        args.inputs = list(args.inputs) + sysroot_rlibs(
            args.target, None if units is None else units - in_dirs)
    args.inputs = expand_inputs(args.inputs, bitcode_dirs_expanded(args.bitcode_dir or []),
                                args.llvm_bin, cache, units)
    LINKED_SYMBOLS.clear()
    DISCARDED_EVIDENCE.update(relocs=0, ir_globals=0)
    global LINK_MAP_DISCARDS
    LINK_MAP_DISCARDS = (MapDiscards(Path(args.link_map).read_text(errors="replace"))
                         if args.link_map else None)
    image_held: set[str] = set()
    if args.cfi_elf and Path(args.cfi_elf).is_file():
        # Issue 2658: what the image holds, before any input is read, so an
        # address only the link's discarded code takes is not evidence -- and
        # what the image's own data holds, which is evidence whatever the
        # inputs say (a table a later link stage rebuilt).
        image_held = image_held_pointers(args.cfi_elf,
                                         load_linked_symbols(args.cfi_elf, readobj))
    for i in range(0, len(args.inputs), LOAD_CHUNK):
        load_object(g, args.inputs[i:i + LOAD_CHUNK], readobj, objdump)
    g.address_taken |= image_held
    g.c_taken |= image_held
    if image_held:
        # A coincidental word only adds a target; if a walk ever jumps after a
        # rebuild, this count is the first place to look.
        print(f"nros-stack-floor: {len(image_held)} function(s) whose address the image "
              f"holds ({Path(args.cfi_elf).name}'s allocated sections) count as address-taken",
              file=sys.stderr)
    apart = separate_locals(g)
    if apart:
        print(f"nros-stack-floor: {len(apart)} local function name(s) more than one input "
              "uses, walked per object: " + ", ".join(apart[:6])
              + (" ..." if len(apart) > 6 else ""), file=sys.stderr)
    for su in args.su or []:
        load_su(g, Path(su))
    for spec in args.frame or []:
        name, _, n = spec.partition("=")
        if not n.isdigit():
            raise SystemExit(f"--frame `{spec}`: write NAME=BYTES")
        if name in g.frames:
            raise SystemExit(f"--frame `{name}`: an input already states its frame "
                             f"({g.frames[name]} B); a stated frame never overrides a measured one")
        g.frames[name] = int(n)
    if args.cfi_elf:
        got = load_cfi_frames(g, args.cfi_elf, readobj, objdump)
        print(f"nros-stack-floor: {got} frame(s) read from {args.cfi_elf}'s .debug_frame "
              "(functions no input states one for)", file=sys.stderr)
        # A function an input defines but the image does not is not IN the
        # image: the link dropped it (`--gc-sections`, or the board's libgcc
        # won the symbol over compiler_builtins' copy). Such a function has no
        # frame anywhere, so it would refuse the walk; it is a leaf of 0 here,
        # and named. A frameless function the image DOES define still refuses.
        if LINKED_FUNCTIONS:
            gone = sorted(fn for fn in g.functions
                          if fn not in g.frames and g.locals.get(fn, fn) not in g.frames
                          and g.locals.get(fn, fn) not in LINKED_FUNCTIONS)
            if gone:
                externals_unlinked.update(gone)
                print(f"nros-stack-floor: {len(gone)} function(s) an input defines are not in "
                      f"{Path(args.cfi_elf).name} (the link dropped them): walked as 0-byte "
                      "leaves: " + ", ".join(gone[:6]) + (" ..." if len(gone) > 6 else ""),
                      file=sys.stderr)
    got = apply_linked_compiler_builtins(
        g, list(args.inputs), args.llvm_bin,
        placed_from(Path(args.link_map).read_text(errors="replace"),
                    stack_builtins.is_linked_runtime) if args.link_map else None)
    if got:
        print(f"nros-stack-floor: {got} frame(s) of compiler_builtins and toolchain C runtime "
              "routines read off the linked objects", file=sys.stderr)
    got = apply_assembled_objects(g, list(args.inputs), args.llvm_bin)
    if got:
        print(f"nros-stack-floor: {got} frame(s) of assembled code read off the linked "
              "objects", file=sys.stderr)
    bt_path = builtins_table_path(args.table, args.builtins)
    if bt_path is not None and dropped:
        got = apply_builtins(g, dropped, load_table(bt_path), llvm_tool("llvm-nm", args.llvm_bin))
        print(f"nros-stack-floor: {got} frame(s) from {bt_path.name}, by the code key of "
              "the toolchain archives the link loaded", file=sys.stderr)
    resolve_cxx_su_frames(g, lambda names: subprocess.run(
        [cxx_demangler(args.cxxfilt, args.llvm_bin)], input="\n".join(names), check=True,
        capture_output=True, text=True).stdout.splitlines())
    alias_gcc_clones(g)
    prune_data_refs(g)
    externals = set(args.external or []) | externals_unlinked
    for sub in getattr(args, "external_match", None) or []:
        # a substring: a leaf whose mangled name carries a per-build hash
        externals |= {fn for fn in g.functions if sub in fn and fn not in g.frames}
    cuts = tuple(args.cut or [])

    if args.link_map and args.su:
        c_cmds = sorted({str(Path(c)) for c in (getattr(args, "compile_commands", None) or [])}
                        | set(cc_fragments(getattr(args, "cc_fragments", None) or []))
                        | set(getattr(args, "cc_fragment_files", None) or []))
        n = note_cache_dropped_frames(g, Path(args.link_map).read_text(errors="replace"),
                                      list(args.su), c_compile_objects(c_cmds))
        if n:
            print(f"nros-stack-floor: {n} function(s) with no frame are in objects a C/C++ "
                  "compile in this build produced with no `.su` beside them (a compiler "
                  "cache hit drops it)", file=sys.stderr)
        if FRAMELESS_NON_C:
            print(f"nros-stack-floor: {len(FRAMELESS_NON_C)} function(s) with no frame are in "
                  "objects this build compiled outside any C/C++ compile (assembly, Rust); "
                  "-fstack-usage never states their frames", file=sys.stderr)

    mode, allowance = parse_indirect(args.indirect)
    # Why the walk cannot be held to a measurement on this host, when it cannot:
    # a C image's call sites are typed from clang's IR, and without it every C
    # site keeps every function C can hold, a looser bound than the one its
    # row was measured with (~45 KB above it on the nucleo C talker). Such a
    # walk is reported and warns; it never refuses a build (as ruled).
    unmeasured_reason: str | None = None
    if mode == "bind":
        # issue 2402 — every indirect site becomes call edges; nothing is charged.
        dis = bitcode_tool("llvm-dis", EXPANDED_BITCODE, args.llvm_bin)
        rtexts = [ir_text(bc, dis, cache) for bc in EXPANDED_BITCODE]
        mods = [parse_ir_sites(t, drop_unlinked=True) for t in rtexts]
        rdirect = [ir_direct_calls(t) for t in rtexts]
        rust_defined = {fn for d in rdirect for fn in d}
        rust_asm = {fn for d in rdirect for fn, cs in d.items() if IR_ASM in cs}
        c_mods = None
        c_unc: set[str] = set()
        ccs = sorted({str(Path(c).resolve()) for c in (args.compile_commands or [])
                      if Path(c).exists()})
        # Issue 2658: the C a cargo build script compiled has no build-system
        # compile_commands.json; nros_cc_flags::compile_commands writes one per
        # compile, and an entry is taken only for the object bytes this link used.
        frags = sorted(set(cc_fragments(args.cc_fragments or []))
                       | set(getattr(args, "cc_fragment_files", None) or []))
        if frags:
            print(f"nros-stack-floor: bind: {len(frags)} build-script compile_commands "
                  "fragment(s) found", file=sys.stderr)
        ccs = ccs + [f for f in frags if f not in ccs]
        if ccs and args.link_map and args.target:
            texts, c_unc, note = c_ir_texts(ccs, linked_object_names(
                Path(args.link_map).read_text(errors="replace")), args.target, cache, dis,
                readobj, ids=LinkedObjects(list(args.inputs)))
            if texts is None:
                print(f"nros-stack-floor: bind: no C call-site types ({note}); every C site "
                      "keeps every function C can hold", file=sys.stderr)
                unmeasured_reason = (
                    "unmeasured: install clang to check this image's stack" if "clang" in note
                    else f"unmeasured: this image's C call sites could not be typed ({note})")
            else:
                c_mods = [(parse_ir_sites(t), ir_direct_calls(t)) for t in texts]
                print(f"nros-stack-floor: bind: C call-site types from {note}", file=sys.stderr)
        dump = os.environ.get("NROS_STACK_DUMP_IR")
        if dump:
            # Phase-557 W7f.0: the exact IR this bind reads, for the site
            # classifier to be measured against offline.
            dd = Path(dump)
            dd.mkdir(parents=True, exist_ok=True)
            for i, t in enumerate(rtexts):
                (dd / f"rust-{i:03d}.ll").write_text(t)
            for i, t in enumerate(texts if c_mods is not None else []):
                (dd / f"c-{i:03d}.ll").write_text(t)
            print(f"nros-stack-floor: bind: IR written to {dd}", file=sys.stderr)
        declared_c = {fn for fn, n in g.indirect_sites.items() if n
                      and any(fn in m[0] for m in mods) and fn not in rust_defined}
        if declared_c:
            print(f"nros-stack-floor: bind: {len(declared_c)} function(s) the Rust IR only "
                  "declares keep their machine sites: " + ", ".join(sorted(declared_c)[:6])
                  + (" ..." if len(declared_c) > 6 else ""), file=sys.stderr)
        if os.environ.get("NROS_STACK_W7F_CHECKPOINT"):
            _W7F["pre"] = {k: set(v) for k, v in g.edges.items()}
            _W7F["rust"] = rtexts
            _W7F["c"] = texts if c_mods is not None else []
        pre_bind = {k: set(v) for k, v in g.edges.items()}
        st = bind_indirect_sites(g, mods, c_mods, rust_defined, c_unc, rust_asm)
        # Phase-592 W3: narrow callers whose every site travels a channel the
        # classifier reads. Only with every linked C TU typed: a TU clang
        # could not compile may write any field.
        if c_mods is not None and not c_unc:
            sets = site_channels.resolved_sites(rtexts, texts, level=2)
            ch = apply_channel_bindings(g, pre_bind, sets, [d for _, d in c_mods], rust_asm,
                                        c_holdable=st["_c_holdable"])
            print(f"nros-stack-floor: bind: {ch['callers']} caller(s) rebound through the field "
                  f"or parameter their calls travel in, {ch['edges_removed']} bound edge(s) "
                  "removed", file=sys.stderr)
        else:
            print("nros-stack-floor: bind: no caller rebound by channel (the image's C is not "
                  "all typed)", file=sys.stderr)
        print(f"nros-stack-floor: bind: {st['slot']} indirect site(s) bound by vtable slot, "
              f"{st['type']} by type, {st['any']} with no typed target, {st['c_typed']} C "
              f"site(s) by clang type, {st['c_none']} C branch(es) that call nothing, and "
              f"{st['machine']} with no IR to every function C can hold", file=sys.stderr)
        print(f"nros-stack-floor: bind: {st['dyn']} of the slot-bound site(s) are Rust `dyn` "
              "calls, bound to the vtables live code holds"
              + (f" ({st['dyn_vtables_dead']} vtable(s) only dropped code referred to)"
                 if st["dyn_vtables_dead"] else ""), file=sys.stderr)
        UNTYPED_SITES[:] = untyped_by_object(st.get("machine_fns", {}), g.site_objects,
                                             LINKED_FUNCTIONS, lambda f: g.locals.get(f, f))
        held = sum(e["sites"] for e in UNTYPED_SITES)
        if LINKED_FUNCTIONS and held < st["machine"]:
            print(f"nros-stack-floor: bind: {st['machine'] - held} of the {st['machine']} "
                  "untyped site(s) are in functions the link dropped (on no path)",
                  file=sys.stderr)
        if UNTYPED_SITES:
            top = ", ".join(f"{e['object']} ({e['sites']})" for e in UNTYPED_SITES[:8])
            print(f"nros-stack-floor: bind: {held} untyped site(s) the image holds, by object: "
                  f"{top}" + (" ..." if len(UNTYPED_SITES) > 8 else "")
                  + " (all of them: report.json `untyped_sites`)", file=sys.stderr)
        if DISCARDED_EVIDENCE["relocs"] or DISCARDED_EVIDENCE["ir_globals"]:
            print(f"nros-stack-floor: bind: {DISCARDED_EVIDENCE['relocs']} relocation(s) "
                  f"and {DISCARDED_EVIDENCE['ir_globals']} Rust IR global(s) the link "
                  "discarded take no address (issue 2658)", file=sys.stderr)
        if st.get("c_none_fns"):
            print("nros-stack-floor: bind: C function(s) whose machine branches the clang IR "
                  "shows are not calls: " + ", ".join(sorted(st["c_none_fns"])[:8]),
                  file=sys.stderr)
        if st["frameless"]:
            fl = st["frameless"]
            print(f"nros-stack-floor: bind: {len(fl)} address-taken function(s) with no frame are "
                  "not bound targets (an exception vector is entered, not called): "
                  + ", ".join(fl[:8]) + (" ..." if len(fl) > 8 else ""), file=sys.stderr)
        charge = 0
    elif mode in ("fold", "fold1"):
        try:
            charge = fold_charge(g, recursion_allowance=args.recursion_allowance,
                                 externals=externals, cuts=cuts,
                                 scope=tuple(args.fold_scope or []),
                                 one_level=(mode == "fold1"))
        except WalkRefused as e:
            if args.report:
                write_report(args.report, args, {}, parse_check_stacks(args), [str(e)])
            return refused(args, doc, [str(e)])
    elif mode == "allowance":
        charge = allowance
    else:
        charge = None

    BIG_FRAMES[:] = big_frames(g, int((doc or {}).get("max_frame") or 4096))
    results = {}
    refusals = []
    lower: dict = {}  # role -> how far a refused walk got (issue 2818)
    # Issue 2784 -- every sched task shares the board's trampoline: walk each
    # root once, whatever number of roles name it.
    walked: dict[str, "Path_ | WalkRefused"] = {}
    bases: dict[str, dict] = {}  # phase-592 W4: root -> walk_basis (bind mode)
    for spec in args.role:
        role, _, roots = spec.partition("=")
        if not roots:
            raise SystemExit(f"--role `{spec}`: write ROLE=root[,root...]")
        best: Path_ | None = None
        best_root = ""
        try:
            role_roots = expand_roots(g, roots)
        except WalkRefused as e:
            refusals.append(f"{role}: {e}")
            role_roots = []
        for root in role_roots:
            try:
                if root not in walked:
                    try:
                        walked[root] = walk_deepest(g, root, indirect_charge=charge,
                                                    recursion_allowance=args.recursion_allowance,
                                                    externals=externals, cuts=cuts)
                    except WalkRefused as e:
                        walked[root] = e
                if isinstance(walked[root], WalkRefused):
                    raise walked[root]
                p = walked[root]
                if mode == "bind":
                    if root not in bases:
                        bases[root] = walk_basis_cached(
                            g, root, recursion_allowance=args.recursion_allowance, cuts=cuts)
                        # the old answer (deepest of WALK_ORDERS), kept beside
                        # the order-independent one so the difference shows
                        bases[root]["heuristic"] = p.depth
                    # The order-independent answer replaces the heuristic's
                    # depth; its chain stays, as the deepest path it found.
                    p = dataclasses.replace(p, depth=bases[root]["depth"])
            except WalkRefused as e:
                refusals.append(f"{role}: {e}")
                lp = e.path
                if lp is not None and (role.upper() not in lower
                                       or lp.depth > lower[role.upper()][0].depth):
                    frames = sorted(((fn, g.frames.get(fn, 0)) for fn in lp.chain
                                     if g.frames.get(fn, 0)), key=lambda x: -x[1])[:3]
                    lower[role.upper()] = (lp, root, frames, upper_bound_edge(g, lp.chain))
                continue
            if best is None or p.depth > best.depth:
                best, best_root = p, root
            if os.environ.get("NROS_STACK_W7F_CHECKPOINT") and _W7F:
                _W7F["walk_kw"] = dict(indirect_charge=charge,
                                       recursion_allowance=args.recursion_allowance,
                                       externals=externals, cuts=cuts)
                w7f_checkpoint(g, root, p.depth, Path(os.environ["NROS_STACK_W7F_CHECKPOINT"]))
        if best is not None:
            allowance, measured_by = 0, None
            if doc is not None:
                a = find_allowance(doc, args.image, args.target, role.upper())
                o = find_observed(doc, args.image, args.target, role.upper())
                if o is not None and best.depth < int(o["peak"]):
                    refusals.append(
                        f"{role.upper()}: the static walk ({best.depth} B) is BELOW the "
                        f"{o['peak']} B this image was observed to use ({o['method']}). A walk "
                        "that binds every indirect call must cover every path the code runs, "
                        "so it missed one; this is a walker defect, not a stack to raise")
                    continue
                if o is not None:
                    measured_by = o
                    # The walk is a heuristic on a cyclic graph (issue 2550): the
                    # cycle it cuts is arbitrary, and a walk that fell because the
                    # cut moved is not a frame that shrank. `walk_floor` is the
                    # largest walk this image was seen to have; the floor never
                    # drops below it.
                    wf = o.get("walk_floor")
                    if isinstance(wf, int) and best.depth < wf:
                        allowance = wf - best.depth
                        print(f"nros-stack-floor: note: {role.upper()}: the walk is "
                              f"{best.depth} B; the floor holds at the {wf} B walk this "
                              f"image was seen to have ({o.get('walk_floor_reason')})",
                              file=sys.stderr)
                    diff = shape_differences(o, parse_shape(args.shape or []))
                    if diff:
                        print(f"nros-stack-floor: WARNING: image `{args.image}` is NOT the shape "
                              f"its {role.upper()} peak was observed on (" + "; ".join(diff)
                              + "); the observation still checks the walk.", file=sys.stderr)
                elif a is not None:
                    allowance, measured_by = int(a["bytes"]), a
                    shape = parse_shape(args.shape or [])
                    diff = shape_differences(a, shape)
                    if diff:
                        print(f"nros-stack-floor: WARNING: image `{args.image}` is NOT the shape "
                              f"its {role.upper()} allowance was measured on ("
                              + "; ".join(diff) + "). The allowance still applies, but it "
                              "describes another image: re-measure this one, or drop its "
                              "`stack_floor_image` so it is keyed by its own name.",
                              file=sys.stderr)
                    elif not shape:
                        print(f"nros-stack-floor: note: the build stated no entity counts, so "
                              f"`{args.image}`'s shape was not compared with its row",
                              file=sys.stderr)
                elif mode == "bind":
                    print(f"nros-stack-floor: note: image `{args.image}` ({args.target}, "
                          f"{role.upper()}) has no observed peak. Its {role.upper()} floor is "
                          f"the static walk ({best.depth} B) + margin, with every indirect call "
                          "followed to the functions it can reach. It is reported, never "
                          "enforced; an [[observed]] row in "
                          f"{Path(args.table).with_suffix('.toml')} enforces it.",
                          file=sys.stderr)
                else:
                    print(f"nros-stack-floor: WARNING: image `{args.image}` ({args.target}, "
                          f"{role.upper()}) is UNMEASURED. Its {role.upper()} floor is the static "
                          f"walk ({best.depth} B) + margin, which can be off by more than 12 KB "
                          "either way, because calls through the RMW vtable are charged, not "
                          "followed. It is reported, never enforced. Measure a twin "
                          f"peak and add an [[allowance]] row to "
                          f"{Path(args.table).with_suffix('.toml')}, then regenerate its "
                          "json twin with --sync-json.",
                          file=sys.stderr)
            scc = largest_scc_reached(g, best_root, cuts)
            wb = bases.get(best_root)
            if wb is not None:
                how = ("the exact deepest path" if wb["basis"] == "exact" else
                       "a bound: every function of each call cycle counted once, then the "
                       "cycle's deepest exit (the exact search ran out of its "
                       f"{EXACT_BUDGET:,} steps)")
                print(f"nros-stack-floor: {role.upper()}: the walk is {wb['depth']} B, {how}; "
                      "it assumes no function is active twice on one stack", file=sys.stderr)
            print(f"nros-stack-floor: {role.upper()}: the largest call cycle reached from "
                  f"`{best_root}` holds {scc['functions']} function(s), "
                  f"{scc['frame_bytes']} B of frames", file=sys.stderr)
            ub = upper_bound_edge(g, best.chain)
            if ub is None and wb is not None and wb["basis"] == "cycle_bound":
                # A per-cycle bound is an upper bound whatever path the
                # heuristic printed: it sizes nothing and raises nothing.
                ub = (best_root, "a call cycle", "cycle_bound")
            floor = floor_formula(best.depth, allowance, args.margin)
            floor_basis = "walk"
            # Issue 2783 (user ruling, amending ruling A): a MEASURED image whose
            # walk is only an upper bound (it crosses a call bound looser than a
            # vtable slot) is sized from the peak it was measured at, plus the
            # margin. The walk still has to cover the peak (checked above).
            if ub is not None and measured_by is not None and "peak" in measured_by:
                floor = floor_formula(int(measured_by["peak"]), 0, args.margin)
                floor_basis = "peak"
                through = ("over its call cycles" if ub[2] == "cycle_bound"
                           else f"through `{ub[0]} -> {ub[1]}` (bound by {ub[2]})")
                print(f"nros-stack-floor: note: {role.upper()}: the walk ({best.depth} B) is an "
                      f"upper bound {through}, so the "
                      f"floor is the measured peak {measured_by['peak']} B + "
                      f"{args.margin}%: {floor} B", file=sys.stderr)
            results[role.upper()] = {
                "floor": floor, "floor_basis": floor_basis,
                "depth": best.depth, "allowance": allowance,
                "allowance_issue": measured_by.get("issue") if measured_by else None,
                "measured": measured_by is not None and unmeasured_reason is None,
                "unmeasured_reason": unmeasured_reason if measured_by is not None else None,
                "root": best_root,
                "thread": role_thread(args, role),
                "margin_pct": args.margin, "indirect_charged": best.indirect,
                "indirect_mode": mode, "indirect_charge": charge,
                "path": best.chain,
                # issue 2784 -- the first over-approximate bound edge the
                # deepest path crosses: the floor is an upper bound through it.
                "upper_bound_through": list(ub) if ub else None,
                # the largest call cycle the root reaches: {functions, frame_bytes}
                "scc": scc,
                # phase-592 W4: "exact" (the deepest simple path) or
                # "cycle_bound" (RFC-0143 D3b); None outside bind mode
                "walk_basis": wb["basis"] if wb else None,
                "exact_expansions": wb["expansions"] if wb else None,
                # issue 2550: the fixed-order path search's depth, for comparison only
                "heuristic_depth": wb.get("heuristic") if wb else None,
                "assumes": ["no function is active twice on one stack"] if wb else [],
            }
    stacks = parse_check_stacks(args)
    rc, lines, raises = 0, [], []
    if stacks and not refusals:
        rc, lines, raises = check_stacks(results, stacks, args.stack_knob or "the stack size",
                                         raise_=args.raise_,
                                         knobs=getattr(args, "role_knobs", None))
    if args.report:
        write_report(args.report, args, results, stacks, refusals, raises, lower)
    if refusals:
        return refused(args, doc, refusals, lower)
    if stacks:
        for line in lines:
            print(line, file=sys.stderr)
        if rc:
            return rc
    if args.json:
        print(json.dumps(results, indent=2))
    elif args.emit_defines:
        for role, r in results.items():
            print(f"#define NROS_STACK_FLOOR_{role} {r['floor']}")
            # 0 = unmeasured: a consumer reports the floor and never refuses on it
            print(f"#define NROS_STACK_FLOOR_{role}_MEASURED {int(r['measured'])}")
    else:
        for role, r in results.items():
            print(f"{role}: floor {r['floor']} B (path {r['depth']} B + allowance "
                  f"{r['allowance']} B + {r['margin_pct']}%)"
                  f" from `{r['root']}`, indirect={r['indirect_mode']}"
                  f"({r['indirect_charge']}) charged x{r['indirect_charged']}")
            for fn in r["path"]:
                print(f"    {g.frames.get(fn, ''):>7}  {fn}")
    return 0


# ---------------------------------------------------------------------------
# Self-test (pure graph; no toolchain needed)
# ---------------------------------------------------------------------------


def twin_self_test() -> int:
    """`scripts/stack-floor-twin.py`'s self-test (it imports this file, so it
    is loaded by path, not imported at module level)."""
    import importlib.util
    f = Path(__file__).resolve().parent / "stack-floor-twin.py"
    spec = importlib.util.spec_from_file_location("nros_stack_floor_twin", f)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod.self_test()


def self_test() -> int:
    fails = []

    ran = []

    def check(name, cond):
        ran.append(name)
        if not cond:
            fails.append(name)

    g = Graph(frames={"root": 100, "a": 50, "b": 400, "c": 10},
              edges={"root": {"a", "b"}, "a": {"c"}},
              functions={"root", "a", "b", "c"})
    p = worst_path(g, "root", indirect_charge=None, recursion_allowance=None)
    check("deepest of two branches", p.depth == 500 and p.chain == ["root", "b"])

    # Phase-592 W4 (RFC-0143 D3b): the per-cycle bound. r -> {a, b, c} form a
    # cycle through BOUND edges (a -> b, b -> c, c -> a are bind's), plus an
    # exit c -> x. B = r + (a + b + c) + x. On an acyclic graph it is the
    # exact deepest path. A cycle of DIRECT edges is refused unless an
    # allowance states it, which is then added once.
    gcb = Graph(frames={"r": 8, "a": 100, "b": 20, "c": 30, "x": 5, "y": 1000},
                edges={"r": {"a"}, "a": {"b"}, "b": {"c"}, "c": {"a", "x"}},
                functions={"r", "a", "b", "c", "x", "y"})
    for e in (("a", "b"), ("b", "c"), ("c", "a")):
        gcb.bound_tiers[e] = "type"
    cb = cycle_bound(gcb, "r", recursion_allowance=None)
    check("cycle bound: a cycle's frames summed, then its deepest exit",
          cb["depth"] == 8 + 150 + 5 and cb["largest"] == 3 and cb["direct_cycles"] == [])
    check("cycle bound: an acyclic graph gets the exact deepest path",
          cycle_bound(g, "root", recursion_allowance=None)["depth"] == 500)
    gdr = Graph(frames={"r": 8, "a": 100, "b": 20}, edges={"r": {"a"}, "a": {"b"}, "b": {"a"}},
                functions={"r", "a", "b"})
    try:
        cycle_bound(gdr, "r", recursion_allowance=None)
        check("cycle bound: direct recursion with no allowance is refused", False)
    except WalkRefused as e:
        check("cycle bound: direct recursion with no allowance is refused, naming it",
              "a -> b" in str(e))
    check("cycle bound: a stated allowance is added once per direct cycle",
          cycle_bound(gdr, "r", recursion_allowance=64)["depth"] == 8 + 120 + 64)
    check("cycle bound: a cut keeps its frame and calls nothing",
          cycle_bound(gcb, "r", recursion_allowance=None, cuts=("c",))["depth"] == 8 + 150)

    # Phase-592 W4: a cycle-bound floor on a measured image with no peak is
    # an upper bound: it is not raised and does not fail as a size.
    rc_cb, lines_cb, raises_cb = check_stacks(
        {"OPEN": {"floor": 200000, "measured": True, "floor_basis": "walk",
                  "upper_bound_through": ["main", "a call cycle", "cycle_bound"],
                  "unmeasured_reason": None}},
        {"OPEN": 32768}, "CONFIG_MAIN_STACK_SIZE={bytes}", raise_=True)
    check("table: `walk_basis` must name a basis the walk has",
          any("walk_basis" in pr for pr in validate_table(
              {"schema": 2, "observed": [], "drift": [{"image": "a/b/c@d", "role": "OPEN",
                                                       "static": 1, "method": "m", "issue": "1",
                                                       "walk_basis": "heuristic"}]},
              {"1"}))
          and row_walk({"image": "i", "role": "OPEN", "walk_basis": "cycle_bound"},
                       {"depth": 9, "walk_basis": "cycle_bound", "heuristic_depth": 5})
          == (9, [])
          and row_walk({"image": "i", "role": "OPEN", "walk_basis": "cycle_bound"},
                       {"depth": 7, "walk_basis": "exact"})[0] == 7
          and "re-record" in row_walk({"image": "i", "role": "OPEN", "walk_basis": "cycle_bound"},
                                      {"depth": 7, "walk_basis": "exact"})[1][0])
    check("cycle bound: never raised, and named as a bound, not a size",
          raises_cb == [] and any("every function of each call cycle" in ln for ln in lines_cb))

    # Phase-592 W4: the exact search where it finishes, the bound where not.
    # a calls b and c, each calls a back (bound edges): the deepest simple
    # path is r, a, c (138 B); the bound counts the whole cycle (158 B).
    gwb = Graph(frames={"r": 8, "a": 100, "b": 20, "c": 30},
                edges={"r": {"a"}, "a": {"b", "c"}, "b": {"a"}, "c": {"a"}},
                functions={"r", "a", "b", "c"})
    for e in (("a", "b"), ("a", "c"), ("b", "a"), ("c", "a")):
        gwb.bound_tiers[e] = "type"
    w_ex = walk_basis(gwb, "r", recursion_allowance=None)
    w_cb = walk_basis(gwb, "r", recursion_allowance=None, budget=1)
    check("walk basis: the exact search's answer when it finishes",
          w_ex["basis"] == "exact" and w_ex["depth"] == 138 and w_ex["bound"] == 158)
    check("walk basis: the per-cycle bound when the budget runs out, never below the exact",
          w_cb["basis"] == "cycle_bound" and w_cb["depth"] == 158 >= w_ex["depth"])
    # the same graph with b and c's frames swapped, so the deeper callee now
    # sorts first: one answer either way
    gwb2 = Graph(frames={"r": 8, "a": 100, "b": 30, "c": 20}, edges=gwb.edges,
                 functions=gwb.functions, bound_tiers=dict(gwb.bound_tiers))
    check("walk basis: independent of the order callees are tried in",
          walk_basis(gwb2, "r", recursion_allowance=None)["depth"] == 138)

    # phase-592 W1: the largest call cycle a root reaches, reported per role.
    gs = Graph(frames={"r": 8, "a": 100, "b": 20, "c": 30, "x": 5, "y": 7, "s": 40},
               edges={"r": {"a", "x", "s"}, "a": {"b"}, "b": {"c"}, "c": {"a"},
                      "x": {"y"}, "y": {"x"}, "s": {"s"}},
               functions={"r", "a", "b", "c", "x", "y", "s"})
    check("scc report: the largest cycle reached, with its frame sum",
          largest_scc_reached(gs, "r") == {"functions": 3, "frame_bytes": 150})
    check("scc report: a self-call is a cycle of one",
          largest_scc_reached(gs, "s") == {"functions": 1, "frame_bytes": 40})
    check("scc report: a cycle only a cut closes is not reported",
          largest_scc_reached(gs, "r", cuts=("c",)) == {"functions": 2, "frame_bytes": 12})
    check("scc report: a root that reaches no cycle reports none",
          largest_scc_reached(g, "root") == {"functions": 0, "frame_bytes": 0})

    # A call graph deeper than CPython's recursion limit (the S32Z Zephyr
    # image's walk raised RecursionError): a 5000-deep chain, each link also
    # calling back to the root, so the cycle bookkeeping runs at depth too.
    # The walk is iterative, so it neither raises nor loses a frame.
    deep = 5000
    names = [f"f{i}" for i in range(deep)]
    gd = Graph(frames={n: 8 for n in names},
               edges={n: ({names[i + 1], names[0]} if i + 1 < deep else {names[0]})
                      for i, n in enumerate(names)},
               functions=set(names))
    try:
        pd = worst_path(gd, "f0", indirect_charge=None, recursion_allowance=16)
        deep_ok = pd.depth == 8 * deep + 16 and len(pd.chain) == deep + 1
    except RecursionError:
        deep_ok = False
    check(f"a {deep}-deep call graph walks without recursion", deep_ok)
    # ... and the same in a walk-order worker. With a jobserver the orders run
    # in fork-pool workers, whose stack starts deeper than the serial walk's,
    # so a recursive walk near the limit failed under `nros build` and passed
    # on a bare `cmake --build` retry: the verdict hung on the host's
    # parallelism. The iterative walk answers the same in both.
    import multiprocessing
    with multiprocessing.get_context("fork").Pool(1) as pool:
        pw = pool.apply(worst_path, (gd, "f0"),
                        {"indirect_charge": None, "recursion_allowance": 16})
    check("a deep walk in a walk-order worker equals the serial walk",
          deep_ok and pw.depth == pd.depth and pw.chain == pd.chain)

    # phase-557 W9b -- the builtins table: its decoder, depth rules and lookup
    for name, ok in stack_builtins.self_checks():
        check(name, ok)
    # issue 2514 -- which linked members are the toolchain's C runtime
    for name, ok in stack_builtins.runtime_member_checks():
        check(name, ok)
    # phase-557 W7f Checkpoint 2 -- the exact search's own rules
    # issues 2466 and 2986 -- the one walk of build output: through links, each
    # real directory once, never round a link back up the tree
    import build_walk
    bad_bw = build_walk.self_test()
    check("build walk: links followed, never round a loop"
          + (f" (failed: {'; '.join(bad_bw)})" if bad_bw else ""), not bad_bw)
    bad_ex = exact_walk.self_test()
    check("exact walk: every search rule holds"
          + (f" (failed: {'; '.join(bad_ex)})" if bad_ex else ""), not bad_ex)
    # phase-557 W7f.0 -- the site classifier's channel rules
    bad_ch = site_channels.self_test()
    check("site channels: every channel rule holds"
          + (f" (failed: {'; '.join(bad_ch)})" if bad_ch else ""), not bad_ch)
    # phase-557 W10 -- the per-board floor of an unmeasured Rust Zephyr image
    bf_doc = {"margin_pct": 10, "fallback_rust_main_stack": 32768, "max_frame": 4096, "observed": [
        {"image": "talker/rust/zenoh@b", "role": "OPEN", "peak": 28888},
        {"image": "action-server/rust/zenoh@b", "role": "OPEN", "peak": 30256},
        {"image": "talker/c/zenoh@b", "role": "OPEN", "peak": 90000},
        {"image": "fc_bringup@b", "role": "OPEN", "peak": 90000},
        {"image": "talker/rust/zenoh@b", "role": "SPIN", "peak": 90000},
        {"image": "talker/rust/zenoh@other", "role": "OPEN", "peak": 90000}]}
    bf = board_floor(bf_doc, "b")
    check("board floor: the largest Rust template OPEN peak on the board, plus the margin, "
          "ceil8 (C, bringup, SPIN and other-board rows ignored)",
          bf["basis"] == "rows" and bf["peak"] == 30256 and bf["floor"] == 33288
          and bf["rows"] == ["action-server/rust/zenoh@b", "talker/rust/zenoh@b"])
    nb = board_floor(bf_doc, "no-rows")
    check("board floor: a board with no row gets the fallback, and says so",
          nb["basis"] == "fallback" and nb["floor"] == 32768 and nb["rows"] == [])
    ob = board_floor(bf_doc, "b", image="talker/rust/zenoh@b")
    check("board floor: an image with its own OPEN row is exempt (its walk check holds it)",
          ob["basis"] == "own-row" and ob["floor"] is None)
    ub = board_floor(bf_doc, "b", image="my_robot_bringup@b")
    check("board floor: an unmeasured image on a measured board gets the board's floor",
          ub["basis"] == "rows" and ub["floor"] == 33288)
    check("table: a missing fallback_rust_main_stack is a problem",
          any("fallback_rust_main_stack" in x for x in validate_table(
              {"schema": 2, "margin_pct": 10, "drift_rise_pct": 2}, set())))
    # issue 2815 -- the frame cap and its allow rows
    check("table: a missing max_frame is a problem",
          any("max_frame" in x for x in validate_table(
              {"schema": 2, "margin_pct": 10, "drift_rise_pct": 2, "drift_fall_pct": 5,
               "fallback_rust_main_stack": 32768}, set())))
    check("table: a [[frame_allow]] row without a reason is a problem",
          any("frame_allow" in x for x in validate_table(
              {"schema": 2, "margin_pct": 10, "drift_rise_pct": 2, "drift_fall_pct": 5,
               "fallback_rust_main_stack": 32768, "max_frame": 4096,
               "frame_allow": [{"match": "x"}]}, set())))
    gb = Graph(frames={"small": 4096, "big": 65536, "mid": 9000, "dropped": 99999},
               functions={"small", "big", "mid", "dropped"})
    LINKED_FUNCTIONS.update({"small", "big", "mid"})
    try:
        check("big frames: over the cap, linked only, largest first",
              big_frames(gb, 4096) == [("big", 65536), ("mid", 9000)])
    finally:
        LINKED_FUNCTIONS.clear()
    # ...a compiler_builtins frame goes only to what the link placed from it
    mp = ("Discarded input sections\n"
          " .text.__aeabi_dadd\n"
          "                0x0000000000000000        0xc /b/libimg.a(compiler_builtins-1.cgu.0.rcgu.o)\n"
          "\nLinker script and memory map\n\n"
          " .text.memcpy   0x0000000000038226        0xc /b/libimg.a(compiler_builtins-1.cgu.0.rcgu.o)\n"
          "                0x0000000000038226                memcpy\n"
          " .text.__aeabi_dadd\n"
          "                0x0000000000038300       0x40 /s/libgcc.a(_arm_addsubdf3.o)\n"
          "                0x0000000000038300                __aeabi_dadd\n"
          " .text.strlen\n"
          "                0x0000000000038400       0x1a /b/libimg.a(compiler_builtins-1.cgu.0.rcgu.o)\n"
          "                0x0000000000038400                strlen\n")
    check("builtins: placed_from takes what the link placed from compiler_builtins, "
          "not a discarded copy and not libgcc's",
          placed_from(mp, stack_builtins.is_compiler_builtins) == {"memcpy", "strlen"})
    # ...and a refusal names the archive a frameless builtin came from
    gb = Graph(frames={"root": 8}, edges={"root": {"__aeabi_dadd"}},
               functions={"root", "__aeabi_dadd"})
    BUILTIN_HINTS.clear()
    BUILTIN_HINTS["__aeabi_dadd"] = "defined by /x/libgcc.a (sha256 0123), ..."
    try:
        worst_path(gb, "root", indirect_charge=None, recursion_allowance=None)
        check("builtins: a frameless builtin still refuses", False)
    except WalkRefused as e:
        check("builtins: the refusal names the archive the builtin came from",
              "__aeabi_dadd: defined by /x/libgcc.a" in str(e))
    BUILTIN_HINTS.clear()

    # a `~text` root is every function containing `text`; none is a refusal
    gr = Graph(frames={"_RIN22app_task_entry_bareXE": 8, "_RIN25app_task_entry_runtimeYE": 16,
                       "main": 4},
               functions={"_RIN22app_task_entry_bareXE", "_RIN25app_task_entry_runtimeYE", "main"})
    check("~root: every instance, sorted",
          expand_roots(gr, "~app_task_entry_,main")
          == ["_RIN22app_task_entry_bareXE", "_RIN25app_task_entry_runtimeYE", "main"])
    try:
        expand_roots(gr, "~app_task_gone")
        check("~root matching nothing refused", False)
    except WalkRefused as e:
        check("~root matching nothing names the text", "app_task_gone" in str(e))

    # a callee with no frame is refused, never counted as 0
    g2 = Graph(frames={"root": 100}, edges={"root": {"ghost"}}, functions={"root", "ghost"})
    try:
        worst_path(g2, "root", indirect_charge=None, recursion_allowance=None)
        check("missing frame refused", False)
    except WalkRefused as e:
        check("missing frame names the function", "ghost" in str(e))
    # issue 2818 -- a refusal keeps how far it got: a lower bound, the
    # missing frame counted as 0, and it survives a worker's pickle
    g3 = Graph(frames={"root": 100, "big": 70000}, edges={"root": {"ghost", "big"}},
               functions={"root", "ghost", "big"})
    try:
        worst_path(g3, "root", indirect_charge=None, recursion_allowance=None)
        check("refusal with a missing frame refused", False)
    except WalkRefused as e:
        import pickle
        check("a refusal carries its lower bound (missing frame as 0)",
              e.path is not None and e.path.depth == 70100 and e.path.chain == ["root", "big"])
        back = pickle.loads(pickle.dumps(e))
        check("a refusal's lower bound survives a worker's pickle",
              str(back) == str(e) and back.path == e.path)
        ns = argparse.Namespace(image="demo@b", rmw="cyclonedds", target="armv8r-none-eabihf")
        w = unmeasured_refusal_warning(ns, {"OPEN": 65536},
                                       {"OPEN": (e.path, "root", [("big", 70000)], None)})
        check("an unmeasured refusal names the image, rmw and stack, and says NOT CHECKED",
              "demo@b" in w and "cyclonedds" in w and "65536 B" in w and "NOT CHECKED" in w)
        check("a lower bound over the stack is called a certain overflow",
              "WILL overflow" in w and "big (70000 B)" in w)
        w2 = unmeasured_refusal_warning(ns, {"OPEN": 131072},
                                        {"OPEN": (e.path, "root", [("big", 70000)], None)})
        check("a lower bound under the stack is not called an overflow",
              "WILL overflow" not in w2 and "at least 70100 B" in w2)
        # issue 2982: a path through a type-bound indirect call may not run,
        # so its depth over the stack is neither "at least" nor an overflow
        w3 = unmeasured_refusal_warning(ns, {"OPEN": 65536},
                                        {"OPEN": (e.path, "root", [("big", 70000)],
                                                  ("root", "big", "type"))})
        check("a refused path through a type-bound call is an upper-bound path",
              "WILL overflow" not in w3 and "at least" not in w3
              and "UPPER-BOUND path" in w3 and "`root -> big`" in w3
              and "bound by type" in w3 and "70100 B" in w3)
        import tempfile as _tf
        with _tf.TemporaryDirectory() as _td:
            _rp = os.path.join(_td, "report.json")
            write_report(_rp, ns, {}, {"OPEN": 65536}, ["OPEN: refused"], None,
                         {"OPEN": (e.path, "root", [("big", 70000)], ("root", "big", "type"))})
            _rr = json.loads(Path(_rp).read_text())["refused_roles"]["OPEN"]
            check("a refused role's path is kept in report.json",
                  _rr["path"] == ["root", "big"] and _rr["depth"] == 70100
                  and _rr["root"] == "root" and _rr["deepest_frames"] == [["big", 70000]]
                  and _rr["upper_bound_through"] == ["root", "big", "type"])
    # ... unless declared external
    p = worst_path(g2, "root", indirect_charge=None, recursion_allowance=None,
                   externals={"ghost"})
    check("external leaf counts 0", p.depth == 100)

    # recursion refused without an allowance, bounded with one
    g3 = Graph(frames={"r": 10, "x": 20}, edges={"r": {"x"}, "x": {"r"}}, functions={"r", "x"})
    try:
        worst_path(g3, "r", indirect_charge=None, recursion_allowance=None)
        check("recursion refused", False)
    except WalkRefused as e:
        check("recursion names the cycle", "r -> x -> r" in str(e))
    p = worst_path(g3, "r", indirect_charge=None, recursion_allowance=1000)
    check("recursion allowance added", p.depth == 1030)

    # an indirect site is refused, charged by allowance, or folded
    g4 = Graph(frames={"open": 100, "vt_big": 900, "vt_small": 5, "helper": 50},
               edges={"vt_big": {"helper"}},
               indirect_sites={"open": 3},
               address_taken={"vt_big", "vt_small"},
               functions={"open", "vt_big", "vt_small", "helper"})
    try:
        worst_path(g4, "open", indirect_charge=None, recursion_allowance=None)
        check("indirect refused", False)
    except WalkRefused as e:
        check("indirect refusal names the function", "open" in str(e))
    p = worst_path(g4, "open", indirect_charge=200, recursion_allowance=None)
    check("indirect allowance", p.depth == 300)
    charge = fold_charge(g4, recursion_allowance=None, externals=set())
    check("fold = deepest address-taken path", charge == 950)
    p = worst_path(g4, "open", indirect_charge=charge, recursion_allowance=None)
    check("folded depth", p.depth == 1050)
    g7 = Graph(frames={"open": 10, "vt": 5}, edges={"vt": {"ghost"}}, indirect_sites={"open": 1},
               address_taken={"vt"}, functions={"open", "vt", "ghost"})
    try:
        fold_charge(g7, recursion_allowance=None, externals=set())
        check("fold refuses a refused target", False)
    except WalkRefused as e:
        check("fold names the target's missing frame", "ghost" in str(e))
    check("fold scope narrows targets",
          fold_charge(g4, recursion_allowance=None, externals=set(), scope=("small",)) == 5)

    # fold converges when a vtable function itself calls indirectly
    g5 = Graph(frames={"vt": 100}, indirect_sites={"vt": 1}, address_taken={"vt"},
               functions={"vt"})
    try:
        fold_charge(g5, recursion_allowance=None, externals=set())
        check("non-converging fold refused", False)
    except WalkRefused:
        pass
    # issue 2402 — `--indirect bind`: slot offsets from a packed Rust vtable
    # and a named C struct, a GEP carrying debug metadata, the escape rule, and
    # what a C site may hold.
    ir = (
        'target datalayout = "e-m:e-p:32:32-i64:64-v128:64:128-a:0:32-n32-S64"\n'
        '%T = type { ptr, ptr }\n'
        '@vt = internal constant <{ ptr, [8 x i8], ptr }> <{ ptr @drop, '
        '[8 x i8] c"\\04\\00\\00\\00\\04\\00\\00\\00", ptr @m }>, align 4\n'
        '@cvt = internal constant %T { ptr @a, ptr @b }, align 4\n'
        'define void @drop(ptr %0) {\n  ret void\n}\n'
        'define i32 @m(ptr %0, i32 %1) {\n  ret i32 0\n}\n'
        'define i32 @a(ptr %0) {\n  ret i32 0\n}\n'
        'define i32 @b(ptr %0) {\n  ret i32 0\n}\n'
        'define i32 @esc(ptr %0) {\n  ret i32 0\n}\n'
        'define void @caller(ptr %vt, ptr %s) {\n'
        '  %1 = getelementptr inbounds nuw i8, ptr %vt, i32 12, !dbg !5\n'
        '  %2 = load ptr, ptr %1, align 4, !dbg !5\n'
        '  %3 = call i32 %2(ptr noundef %s, i32 1), !dbg !5\n'
        '  %4 = getelementptr inbounds %T, ptr %vt, i32 0, i32 1\n'
        '  %5 = load ptr, ptr %4, align 4\n'
        '  %6 = call i32 %5(ptr %s)\n'
        '  store ptr @esc, ptr %s, align 4\n'
        '  ret void\n}\n'
    )
    types, sites, tables, escaped, leaked, _ = parse_ir_sites(ir)
    # Issue 2998: a target flag clang rejects is dropped only when it is a
    # no-op for GCC. The compilers are stubbed: `rejects` is what clang
    # refuses, `abi` maps a GCC flag set to its ABI macros.
    def drops_with(flags, rejects, abi):
        real_run, real_abi = subprocess.run, globals()["_abi_macros"]

        class _R:
            def __init__(self, rc):
                self.returncode = rc

        def fake_run(cmd, **_):
            return _R(1 if any(f in rejects for f in cmd) else 0)

        def fake_abi(cmd):
            return abi(tuple(c for c in cmd[1:] if c.startswith("-m")))

        subprocess.run, globals()["_abi_macros"] = fake_run, fake_abi
        try:
            return clang_target_flag_drops("gcc", "clang", "t", tuple(flags))
        finally:
            subprocess.run, globals()["_abi_macros"] = real_run, real_abi

    lp64 = {"__SIZEOF_LONG__": "8", "__LP64__": "1"}
    ilp32 = {"__SIZEOF_LONG__": "4", "__ILP32__": "1"}
    d, why = drops_with(["-mabi=lp64", "-mcpu=a53"], {"-mabi=lp64"}, lambda f: lp64)
    check("clang flags: a rejected flag that is GCC's default is dropped",
          d == {"-mabi=lp64"} and why is None)
    d, why = drops_with(["-mabi=ilp32", "-mcpu=a53"], {"-mabi=ilp32"},
                        lambda f: ilp32 if "-mabi=ilp32" in f else lp64)
    check("clang flags: a rejected flag that changes the ABI is kept, with the reason",
          d == set() and "changes the ABI" in (why or "") and "__SIZEOF_LONG__" in why)
    d, why = drops_with(["-mcpu=a53"], set(), lambda f: lp64)
    check("clang flags: nothing rejected, nothing dropped", d == set() and why is None)
    keep = clang_c_command(["gcc", "-mabi=lp64", "-mcpu=a53", "-DX", "-c", "a.c"], "a.c",
                           ([], []), "t", "-", None, frozenset({"-mabi=lp64"}))
    check("clang flags: the command keeps the rest and drops only the named flag",
          "-mabi=lp64" not in keep and "-mcpu=a53" in keep and "-DX" in keep)
    check("clang flags: the ABI macros a preprocessor dump names are read",
          {m[1]: m[2].strip() for m in _ABI_MACROS.finditer(
              "#define __SIZEOF_LONG__ 8\n#define __LP64__ 1\n#define __FOO__ 1\n")}
          == {"__SIZEOF_LONG__": "8", "__LP64__": "1"})
    ub = untyped_by_object({"f": 2, "g": 1, "h": 3, "k": 1},
                           {"f": "/b/libz.a(session.c.obj)", "g": "/b/libz.a(session.c.obj)",
                            "h": "/b/app/main.c.obj"})
    check("untyped sites: grouped by object member or file, most sites first",
          ub == [{"object": "main.c.obj", "sites": 3, "functions": ["h"]},
                 {"object": "session.c.obj", "sites": 3, "functions": ["f", "g"]},
                 {"object": "?", "sites": 1, "functions": ["k"]}])
    ub = untyped_by_object({"f": 2, "g.isra.0": 1, "h": 3},
                           {"f": "a.o", "g.isra.0": "a.o", "h": "b.o"}, {"g", "h"})
    check("untyped sites: only functions the image holds count (a clone by its base)",
          ub == [{"object": "b.o", "sites": 3, "functions": ["h"]},
                 {"object": "a.o", "sites": 1, "functions": ["g.isra.0"]}])
    check("bind: a packed vtable's slots sit at their byte offsets",
          {(0, "drop"), (12, "m")} <= tables)
    check("bind: a named struct table's slots sit at their field offsets",
          {(0, "a"), (4, "b")} <= tables)
    check("bind: a GEP with debug metadata still gives the slot",
          ("caller", "i32(ptr,i32)", 12) in sites and ("caller", "i32(ptr)", 4) in sites)
    check("bind: a stored function escapes; a table-only one does not",
          "esc" in escaped and "m" not in escaped and "b" not in escaped)

    # issue 2658 -- address-take evidence from code the link discarded
    ir_d = (
        '@_RNvC4keep6ANCHOR = constant [2 x ptr] [ptr @x_api, ptr @y_api], align 4\n'
        '@_RNvC4keep4LIVE = constant [1 x ptr] [ptr @z_api], align 4\n'
        '@_RNvC4keep5PROMO = internal constant [1 x ptr] [ptr @p_api], align 4\n'
        '@anon.0 = private unnamed_addr constant [1 x ptr] [ptr @q_api], align 4\n'
        '@_RNvC4keep4GONE = global ptr @w_api, align 4\n'
    )
    global LINK_MAP_DISCARDS
    saved = set(LINKED_SYMBOLS)
    saved_map = LINK_MAP_DISCARDS
    gnu_map = ("Archive member included\n\nDiscarded input sections\n\n"
               " .rodata._RNvC4keep6ANCHOR\n"
               "                0x00000000       0x14 lib/libx.a(x-cgu.0.rcgu.o)\n"
               " .data._RNvC4keep4GONE 0x00000000 0x4 lib/libx.a(x-cgu.0.rcgu.o)\n"
               " .text.gone_fn  0x00000000       0x10 obj/a.o\n"
               "\nMemory Configuration\n")
    try:
        LINK_MAP_DISCARDS = MapDiscards(gnu_map)
        LINKED_SYMBOLS.clear()
        _, _, tb_all, esc_all, _, _ = parse_ir_sites(ir_d, drop_unlinked=True)
        check("discarded: with no image read, every IR table and escape is kept",
              {f for _, f in tb_all} | esc_all
              >= {"x_api", "y_api", "z_api", "p_api", "q_api", "w_api"})
        LINKED_SYMBOLS.update({"_RNvC4keep4LIVE", "_RNvC4keep5PROMO", "x_api", "z_api"})
        _, _, tb_d, esc_d, _, _ = parse_ir_sites(ir_d, drop_unlinked=True)
        in_tb = {f for _, f in tb_d}
        check("discarded: a table the image does not hold adds no slot (a force-link anchor)",
              "x_api" not in in_tb and "y_api" not in in_tb)
        check("discarded: a table the image holds keeps its slots", "z_api" in in_tb)
        check("discarded: a global the image does not hold holds nothing",
              "w_api" not in esc_d and "w_api" not in in_tb)
        check("discarded: a private constant never reaches a symbol table, so it is kept",
              "q_api" in in_tb)
        LINKED_SYMBOLS.discard("_RNvC4keep5PROMO")
        LINKED_SYMBOLS.add("_RNvC4keep5PROMO.llvm.1234")
        LINKED_SYMBOLS.update({_symbol_base(n) for n in list(LINKED_SYMBOLS)})
        _, _, tb_p, _, _, _ = parse_ir_sites(ir_d, drop_unlinked=True)
        check("discarded: a name LLVM promoted with `.llvm.<n>` still reads as kept",
              "p_api" in {f for _, f in tb_p})
        _, _, tb_c, _, _, _ = parse_ir_sites(ir_d)
        check("discarded: the C IR (no drop_unlinked) keeps every table",
              {"x_api", "y_api"} <= {f for _, f in tb_c})
        LINK_MAP_DISCARDS = MapDiscards("")
        _, _, tb_nm, _, _, _ = parse_ir_sites(ir_d, drop_unlinked=True)
        check("discarded: a global absent from the image but NOT discarded by the map "
              "keeps its slots (a renamed or stripped name alone drops nothing)",
              {"x_api", "y_api"} <= {f for _, f in tb_nm})
        LINK_MAP_DISCARDS = None
        _, _, tb_none, _, _, _ = parse_ir_sites(ir_d, drop_unlinked=True)
        check("discarded: no map, no drop",
              {"x_api", "y_api"} <= {f for _, f in tb_none}
              and not discarded_holder(["gone_fn"], "obj/a.o", ".text.gone_fn"))
        # The relocation side: a kept code section whose only name the image
        # does not hold (stripped, or renamed by LTO) still takes its addresses.
        LINK_MAP_DISCARDS = MapDiscards(gnu_map)
        check("discarded: GNU map: a section both signals call dropped is dropped",
              discarded_holder(["gone_fn"], "obj/a.o", ".text.gone_fn"))
        check("discarded: GNU map: a KEPT code section whose local name was stripped or "
              "renamed keeps its address takes",
              not discarded_holder(["static_caller"], "obj/a.o", ".text.static_caller"))
        check("discarded: GNU map: one-line and two-line entries, by archive member",
              LINK_MAP_DISCARDS.confirms("/x/libx.a(x-cgu.0.rcgu.o)", ".data._RNvC4keep4GONE")
              and LINK_MAP_DISCARDS.confirms("/cache/members/k/x-cgu.0.rcgu.o",
                                             ".rodata._RNvC4keep6ANCHOR"))
        lld_map = ("             VMA              LMA     Size Align Out     In      Symbol\n"
                   "         8000000          8000000      200     4 .text\n"
                   "         8000000          8000000       20     2         "
                   "lib/liby.a(y.o):(.text.kept_fn)\n"
                   "         8000020          8000020        4     4         "
                   "obj/b.o:(.rodata.tab)\n")
        LINK_MAP_DISCARDS = MapDiscards(lld_map)
        check("discarded: LLD map: a section of a placed member that the map does not "
              "place is dropped when its names are absent too",
              LINK_MAP_DISCARDS.kind == "lld"
              and discarded_holder(["unplaced_fn"], "/c/members/k/y.o", ".text.unplaced_fn"))
        check("discarded: LLD map: a placed section is kept even if its name is absent",
              not discarded_holder(["kept_fn_renamed"], "/c/members/k/y.o", ".text.kept_fn"))
        check("discarded: LLD map: an object the map never names confirms nothing",
              not discarded_holder(["z_fn"], "obj/z.o", ".text.z_fn"))
        LINKED_SYMBOLS.update({"foo.constprop.0"})
        check("discarded: a GCC clone holder (`foo.constprop.0`) spelled the same in the "
              "object and the image reads as kept",
              not discarded_holder(["foo.constprop.0"], "obj/a.o", ".text.gone_fn"))
        check("discarded: a section is kept when any name it defines is in the image",
              not linked_away(["gone_a", "x_api"]))
        check("discarded: a section with no name a symtab keeps is never judged dropped",
              not linked_away(["$d", ".LANCHOR0", ""]) and not linked_away([]))
        check("discarded: a section whose every name is absent is dropped",
              linked_away(["gone_a", "gone_b", "$d"]))
        LINKED_SYMBOLS.clear()
        check("discarded: with no image read, nothing is dropped", not linked_away(["gone_a"]))
    finally:
        LINKED_SYMBOLS.clear()
        LINKED_SYMBOLS.update(saved)
        LINK_MAP_DISCARDS = saved_map

    # issue 2658 -- the image's own data is evidence (Zephyr's sw_isr_table is
    # rebuilt from a discarded section with literal addresses, no relocation)
    import struct as _st
    import tempfile as _tf
    for is64 in (False, True):
        word = "Q" if is64 else "I"
        # .data holds isr|1 (Thumb), tbl, and packed_fn one byte off alignment;
        # .text holds code_word (a literal pool); .bss is NOBITS
        data = (_st.pack("<" + word * 3, 0x1001, 0x2000, 0) + b"\x00"
                + _st.pack("<" + word, 0x5000) + b"\x00" * 3)
        text = _st.pack("<" + word, 0x3000)
        hdr_size, sh_size = (0x40, 0x40) if is64 else (0x34, 0x28)
        d_off = hdr_size
        t_off = d_off + len(data)
        shoff = t_off + len(text)
        if is64:
            ehdr = (b"\x7fELF\x02\x01\x01" + b"\0" * 9 + _st.pack("<HHIQQQIHHHHHH", 1, 0x28, 1, 0,
                    0, shoff, 0, hdr_size, 0, 0, sh_size, 4, 0))

            def sh(t, fl, off, size):
                return _st.pack("<IIQQQQIIQQ", 0, t, fl, 0, off, size, 0, 0, 1, 0)
        else:
            ehdr = (b"\x7fELF\x01\x01\x01" + b"\0" * 9 + _st.pack("<HHIIIIIHHHHHH", 1, 0x28, 1, 0,
                    0, shoff, 0, hdr_size, 0, 0, sh_size, 4, 0))

            def sh(t, fl, off, size):
                return _st.pack("<IIIIIIIIII", 0, t, fl, 0, off, size, 0, 0, 1, 0)
        blob = (ehdr + data + text + sh(0, 0, 0, 0) + sh(1, 0x3, d_off, len(data))
                + sh(1, 0x6, t_off, len(text)) + sh(8, 0x3, 0, 64))
        with _tf.NamedTemporaryFile(suffix=".elf", delete=False) as tf:
            tf.write(blob)
        try:
            held = image_data_pointers(tf.name, {0x1000: {"isr"}, 0x2000: {"tbl_fn"},
                                                 0x3000: {"code_word"}, 0x4000: {"nowhere"},
                                                 0x5000: {"packed_fn"}, 0x6000: {"in_bss"}})
        finally:
            os.unlink(tf.name)
        bits = "64" if is64 else "32"
        check(f"image data ({bits}-bit): a Thumb-tagged pointer in .data is held", "isr" in held)
        check(f"image data ({bits}-bit): a plain pointer in .data is held", "tbl_fn" in held)
        check(f"image data ({bits}-bit): a word in executable code (a literal pool) is "
              "evidence", "code_word" in held)
        check(f"image data ({bits}-bit): a pointer at an unaligned offset (a packed table) "
              "is evidence", "packed_fn" in held)
        check(f"image data ({bits}-bit): a function no data names is not held",
              "nowhere" not in held)
        if not is64:
            with _tf.NamedTemporaryFile(suffix=".elf", delete=False) as tf:
                tf.write(blob)
            try:
                image_held_pointers(tf.name, {0x1000: {"isr"}})
                refused_ = False
            except SystemExit as e:
                refused_ = "--emit-relocs" in str(e)
            finally:
                os.unlink(tf.name)
            check("image held: an image with no relocation section refuses, naming "
                  "--emit-relocs", refused_)  # issue 3027

    # issue 3027 -- relocation-backed image pointers. .data holds a relocated
    # pointer (R_ARM_ABS32), a word that equals an address with no relocation,
    # and a word at a call relocation's site (R_ARM_THM_CALL, not a pointer);
    # an `.isr_table` holds a literal address and is word-scanned by name.
    def _elf32(secs: list[tuple[str, int, int, bytes, int, int, int]]) -> bytes:
        names = b"\0" + b"".join(n.encode() + b"\0" for n, *_ in secs) + b".shstrtab\0"
        body, offs, off = b"", [], 0x34
        for _n, _t, _f, blob, *_r in secs:
            offs.append(off + len(body))
            body += blob
        str_off = 0x34 + len(body)
        body += names
        shoff = 0x34 + len(body)
        shnum = len(secs) + 2
        ehdr = (b"\x7fELF\x01\x01\x01" + b"\0" * 9
                + _st.pack("<HHIIIIIHHHHHH", 2, 40, 1, 0, 0, shoff, 0, 0x34, 0, 0, 0x28,
                           shnum, shnum - 1))
        sh = _st.pack("<IIIIIIIIII", *([0] * 10))
        pos = 1
        for (n, t, f, blob, addr, link, info), o in zip(secs, offs):
            sh += _st.pack("<IIIIIIIIII", pos, t, f, addr, o, len(blob), link, info, 4,
                           8 if t == 9 else 0)
            pos += len(n) + 1
        sh += _st.pack("<IIIIIIIIII", pos, 3, 0, 0, str_off, len(names), 0, 0, 1, 0)
        return ehdr + body + sh

    funcs3027 = {0x1000: {"relocated"}, 0x2000: {"coincidence"}, 0x3000: {"call_site"},
                 0x4000: {"isr_literal"}}
    data3027 = _st.pack("<III", 0x1001, 0x2000, 0x3000)
    rel3027 = _st.pack("<IIII", 0x8000, 2, 0x8008, 10)  # ABS32 at +0, THM_CALL at +8
    blob3027 = _elf32([(".data", 1, 0x3, data3027, 0x8000, 0, 0),
                       (".rel.data", 9, 0, rel3027, 0, 0, 1),
                       (".isr_table", 1, 0x2, _st.pack("<I", 0x4000), 0x9000, 0, 0)])
    with _tf.NamedTemporaryFile(suffix=".elf", delete=False) as tf:
        tf.write(blob3027)
    try:
        held3027 = image_held_pointers(tf.name, funcs3027)
    finally:
        os.unlink(tf.name)
    check("image held: a pointer an absolute relocation wrote is held",  # issue 3027
          "relocated" in held3027)
    check("image held: a word equal to an address with no relocation is not held, and is "
          "reported", "coincidence" not in held3027
          and "coincidence" in IMAGE_HELD_EVIDENCE.get("unbacked", []))
    check("image held: a call relocation's site is not a pointer",
          "call_site" not in held3027)
    check("image held: a table a link writes with no relocation is word-scanned by name",
          "isr_literal" in held3027)

    # issue 2658 -- a cargo build script's C, typed through the
    # compile_commands.json nros_cc_flags writes, matched by object identity
    check("fnv1a64: the published vectors (the Rust writer checks the same)",
          fnv1a64(b"") == 0xCBF29CE484222325 and fnv1a64(b"a") == 0xAF63DC4C8601EC8C
          and fnv1a64(b"foobar") == 0x85944171F73967E8)

    def ar_blob(members: list[tuple[str, bytes]], bsd: bool = False) -> bytes:
        out, longs, names = [b"!<arch>\n"], b"", []
        for n, _ in members:
            if not bsd and len(n) > 15:
                names.append(f"/{len(longs)}")
                longs += n.encode() + b"/\n"
            else:
                names.append(n if bsd else n + "/")
        def hdr(name: str, size: int) -> bytes:
            return (f"{name:<16}{0:<12}{0:<6}{0:<6}{644:<8}{size:<10}".encode() + b"`\n")
        if longs:
            out += [hdr("//", len(longs)), longs + (b"\n" if len(longs) & 1 else b"")]
        for (n, data), nm in zip(members, names):
            if bsd:
                body = n.encode() + data
                out += [hdr(f"#1/{len(n)}", len(body)), body]
                size = len(body)
            else:
                out += [hdr(nm, len(data)), data]
                size = len(data)
            if size & 1:
                out.append(b"\n")
        return b"".join(out)

    with _tf.TemporaryDirectory() as td:
        tdp = Path(td)
        good, stale = b"object bytes A", b"object bytes from another config"
        long_name = "0123456789abcdef-session.o"
        (tdp / "libgnu.a").write_bytes(ar_blob([("x.o", b"x1"), (long_name, good)]))
        (tdp / "libbsd.a").write_bytes(ar_blob([("1111-net.o", b"net!")], bsd=True))
        am = ar_members(str(tdp / "libgnu.a"))
        check("ar: a GNU archive's members, a long name included",
              set(am) == {"x.o", long_name})
        check("ar: a BSD `#1/<len>` member is read by its name",
              set(ar_members(str(tdp / "libbsd.a"))) == {"1111-net.o"})
        ids = LinkedObjects([str(tdp / "libgnu.a"), str(tdp / "libbsd.a")])
        check("linked objects: a member's identity is its size and FNV-1a-64",
              ids(long_name) == {(len(good), fnv1a64(good))}
              and ids("1111-net.o") == {(4, fnv1a64(b"net!"))})
        # Two build-script directories compiled the same source to the same
        # object name: the live one and a stale one with other flags.
        live_d, stale_d = tdp / "live" / "out" / "cc" / "z", tdp / "stale" / "out" / "cc" / "z"
        for d, data in ((live_d, good), (stale_d, stale)):
            d.mkdir(parents=True)
            (d / long_name).write_bytes(data)

        def frag(d: Path, data: bytes, flag: str) -> list[dict]:
            return [{"directory": str(d), "file": "/src/session.c", "output": str(d / long_name),
                     "nros_object": {"size": len(data), "fnv1a64": f"{fnv1a64(data):016x}"},
                     "arguments": ["gcc", flag, "-c", "/src/session.c",
                                   "-o", str(d / long_name)]}]
        doc = frag(live_d, good, "-DLIVE") + frag(stale_d, stale, "-DSTALE")
        got = linked_c_entries(doc, {long_name}, ids)
        check("fragments: of two build dirs with one object name, only the one whose "
              "bytes the link used is taken (a stale OUT_DIR never is)",
              len(got) == 1 and "-DLIVE" in got[0][1])
        check("fragments: with no linked-object identities, a stated identity is never taken",
              linked_c_entries(doc, {long_name}) == [])
        plain = [{"directory": str(live_d), "file": "/src/session.c",
                  "arguments": ["gcc", "-c", "/src/session.c", "-o", str(live_d / long_name)]}]
        check("fragments: a build system's own command (no identity) is taken as before",
              len(linked_c_entries(plain, {long_name})) == 1)
        for prof in ("thumbv7m-none-eabi/release", "release"):
            fd = tdp / "tgt" / prof / "build" / "zpico-sys-1" / "out" / "cc" / "zenohpico"
            fd.mkdir(parents=True)
            (fd / "compile_commands.json").write_text("[]")
        check("fragments: found under a target dir, with or without a target triple",
              len(cc_fragments([str(tdp / "tgt")])) == 2)
    gb = Graph(frames={f: 8 for f in ("drop", "m", "a", "b", "esc", "caller", "cfn", "cb")},
               functions={"drop", "m", "a", "b", "esc", "caller", "cfn", "cb", "vector"},
               indirect_sites={"caller": 2, "cfn": 1}, c_taken={"cb", "vector"})
    st = bind_indirect_sites(gb, [(types, sites, tables, escaped, leaked)])
    check("bind: a slot site reaches its slot and every escaped function of its type",
          gb.edges.get("caller", set()) == {"m", "b", "esc"})
    check("bind: a C site reaches what C takes and what Rust lets escape, never a table-only one",
          gb.edges.get("cfn", set()) == {"cb", "esc"})
    check("bind: nothing is left to charge", not gb.indirect_sites and st["slot"] == 2
          and st["machine"] == 1)
    check("bind: a frameless address-taken function is named, not bound",
          st["frameless"] == ["vector"] and "vector" not in gb.edges.get("cfn", set()))
    # issue 2784 -- each bound edge keeps its tier; only a slot's own
    # functions are slot-bound, so a path through anything else is an upper bound.
    check("bind: an edge records its tier (slot, by type, machine)",
          gb.bound_tiers.get(("caller", "m")) == "slot"
          and gb.bound_tiers.get(("caller", "esc")) == "type"
          and gb.bound_tiers.get(("cfn", "cb")) == "machine")
    check("bind: a slot-bound path states a size; one bound by type is an upper bound",
          upper_bound_edge(gb, ["caller", "m"]) is None
          and upper_bound_edge(gb, ["caller", "esc"]) == ("caller", "esc", "type"))
    # Phase-592 W2 (RFC-0143 D1): a `dyn` site (rustc loads its pointer with
    # `!invariant.load`) binds to its slot in the vtables live code holds and
    # to nothing else. `B` implements the trait and is never made a trait
    # object, so it has no vtable; `cb` escapes with the slot's LLVM type; `D`
    # is in a vtable only code the link dropped refers to. A plain field load
    # at the same offset still joins every escaped function of its type.
    ir_dyn = (
        'target datalayout = "e-m:e-p:32:32-i64:64-v128:64:128-a:0:32-n32-S64"\n'
        '@vtable.0 = private unnamed_addr constant <{ [12 x i8], ptr }> <{ [12 x i8] '
        'c"\\00\\00\\00\\00\\04\\00\\00\\00\\04\\00\\00\\00", ptr @A_log }>, align 4\n'
        '@anon.4f2c9e.1 = private unnamed_addr constant <{ [12 x i8], ptr }> <{ [12 x i8] '
        'c"\\00\\00\\00\\00\\04\\00\\00\\00\\04\\00\\00\\00", ptr @D_log }>, align 4\n'
        'define internal void @A_log(ptr %self, i32 %x) {\n  ret void\n}\n'
        'define internal void @B_log(ptr %self, i32 %x) {\n  ret void\n}\n'
        'define internal void @D_log(ptr %self, i32 %x) {\n  ret void\n}\n'
        'define void @cb(ptr %a, i32 %x) {\n  ret void\n}\n'
        'define void @dispatch(ptr %s.0, ptr %s.1, i32 %x) {\n'
        '  %0 = getelementptr inbounds i8, ptr %s.1, i32 12\n'
        '  %1 = load ptr, ptr %0, align 4, !invariant.load !6, !nonnull !6\n'
        '  call void %1(ptr %s.0, i32 %x)\n  ret void\n}\n'
        'define void @field(ptr %h, ptr %a, i32 %x) {\n'
        '  %0 = getelementptr inbounds i8, ptr %h, i32 12\n'
        '  %1 = load ptr, ptr %0, align 4, !nonnull !6\n'
        '  call void %1(ptr %a, i32 %x)\n  ret void\n}\n'
        'define { ptr, ptr } @mk(ptr %a) {\n'
        '  %1 = insertvalue { ptr, ptr } poison, ptr @vtable.0, 1\n'
        '  ret { ptr, ptr } %1\n}\n'
        'define { ptr, ptr } @mk_gone(ptr %a) {\n'
        '  %1 = insertvalue { ptr, ptr } poison, ptr @anon.4f2c9e.1, 1\n'
        '  ret { ptr, ptr } %1\n}\n'
        'define void @hand(ptr %h) {\n  store ptr @cb, ptr %h, align 4\n  ret void\n}\n'
    )
    md = parse_ir_sites(ir_dyn)
    check("dyn: a call through an `!invariant.load` pointer is a dyn site; a field load is not",
          [md[1][i][0] for i in sorted(md[5]["sites"])] == ["dispatch"])
    check("dyn: each vtable with its slots and the functions that refer to it",
          md[5]["vtables"]["vtable.0"] == ({(12, "A_log")}, {"mk"}, False)
          and md[5]["vtables"]["anon.4f2c9e.1"][1] == {"mk_gone"})
    dyn_fns = ("A_log", "B_log", "D_log", "cb", "dispatch", "field", "mk", "hand")
    gnu_gone = ("Archive member included\n\nDiscarded input sections\n\n"
                " .text.mk_gone  0x00000000       0x10 obj/a.o\n"
                "\nMemory Configuration\n")
    saved_dyn = (set(LINKED_SYMBOLS), LINK_MAP_DISCARDS)

    def bind_dyn(map_text):
        global LINK_MAP_DISCARDS
        LINK_MAP_DISCARDS = MapDiscards(map_text) if map_text is not None else None
        LINKED_SYMBOLS.clear()
        LINKED_SYMBOLS.update(dyn_fns)
        gy = Graph(frames={f: 8 for f in dyn_fns}, functions=set(dyn_fns))
        sty = bind_indirect_sites(gy, [md])
        return gy, sty
    try:
        gy, sty = bind_dyn(gnu_gone)
        check("dyn: binds to the live vtable's slot only (not the never-coerced impl, "
              "not an escaped function of the slot's type, not a dropped vtable's)",
              gy.edges.get("dispatch") == {"A_log"} and sty["dyn"] == 1
              and sty["dyn_vtables_dead"] == 1)
        check("dyn: a plain field load at the same offset still joins the escaped function",
              "cb" in gy.edges.get("field", set()))
        gy, sty = bind_dyn("")
        check("dyn: no discard evidence (an LTO-inlined referrer reads as absent): "
              "the vtable stays live",
              gy.edges.get("dispatch") == {"A_log", "D_log"} and sty["dyn_vtables_dead"] == 0)
        gy, sty = bind_dyn("             VMA              LMA     Size Align Out     In      Symbol\n"
                           "         8000000          8000000       20     2         "
                           "obj/a.o:(.text.mk)\n")
        check("dyn: an LLD map's silence about a referrer is not evidence it was dropped",
              gy.edges.get("dispatch") == {"A_log", "D_log"} and sty["dyn_vtables_dead"] == 0)
    finally:
        LINKED_SYMBOLS.clear()
        LINKED_SYMBOLS.update(saved_dyn[0])
        LINK_MAP_DISCARDS = saved_dyn[1]
    # Phase-592 W3: a caller whose every site resolved is rebound to its
    # channels' functions; one whose same-TU callee (GCC may inline it) has an
    # unresolved site, or holds inline assembly, or is a static two TUs
    # define, keeps its binding.
    def chan_graph():
        fns = ("c_ok", "c_inl", "helper", "c_asm", "dup", "r_ok", "r_asm", "cb1", "cb2", "cb3")
        gc = Graph(frames={f: 8 for f in fns}, functions=set(fns),
                   edges={"c_ok": {"cb1", "cb2", "cb3"}, "c_inl": {"cb1", "cb2", "cb3", "helper"},
                          "c_asm": {"cb1", "cb2"}, "dup": {"cb1", "cb2"},
                          "r_ok": {"cb1", "cb2", "cb3"}, "r_asm": {"cb1", "cb3"}})
        for a, bs in gc.edges.items():
            for b in bs - {"helper"}:
                gc.bound_tiers[(a, b)] = "c_type"
        pre = {"c_inl": {"helper"}}
        sets = {"c_ok": [{"cb1"}], "c_inl": [{"cb1"}], "helper": [None],
                "c_asm": [{"cb2"}], "dup": [{"cb2"}], "r_ok": [{"cb3"}, set()],
                "r_asm": [{"cb3"}]}
        c_direct = [{"c_ok": set(), "c_inl": {"helper"}, "helper": set(),
                     "c_asm": {IR_ASM}, "dup": set()}, {"dup": set()}]
        ch = apply_channel_bindings(gc, pre, sets, c_direct, rust_asm={"r_asm"})
        return gc, ch
    gc, ch = chan_graph()
    check("channel: a C caller whose sites all resolved calls only its channel's functions",
          gc.edges["c_ok"] == {"cb1"} and gc.bound_tiers.get(("c_ok", "cb1")) == "channel"
          and ("c_ok", "cb2") not in gc.bound_tiers)
    check("channel: a Rust caller is rebound (a resolved empty channel calls nothing)",
          gc.edges["r_ok"] == {"cb3"})
    check("channel: kept when a same-TU callee GCC may inline has an unresolved site",
          gc.edges["c_inl"] == {"cb1", "cb2", "cb3", "helper"})
    check("channel: kept for inline assembly (C or Rust) and for a static two TUs define",
          gc.edges["c_asm"] == {"cb1", "cb2"} and gc.edges["r_asm"] == {"cb1", "cb3"}
          and gc.edges["dup"] == {"cb1", "cb2"})
    check("channel: counts what it rebound", ch == {"callers": 2, "edges_removed": 4})
    # Phase-592 W3b: per site. A C caller with one resolved and one
    # unresolved site keeps the resolved site's channel and only what a site
    # of the UNRESOLVED one's own coarse type can hold; a same-TU callee's
    # unresolved site no longer keeps the caller whole.
    def per_site_graph():
        fns = ("mix", "outer", "inner", "cb1", "p1", "p2", "i1", "i2")
        gp = Graph(frames={f: 8 for f in fns}, functions=set(fns),
                   edges={"mix": {"cb1", "p1", "p2", "i1", "i2"},
                          "outer": {"inner", "cb1", "p1", "p2", "i1", "i2"}})
        held = {"ptr": {"p1", "p2"}, "i32": {"i1", "i2"}}
        line_p = "  call void %3(ptr %4)"
        line_i = "  %5 = call i32 %4(i32 1)"
        holdable = lambda ct: set().union(*held.values()) if ct is None else (  # noqa: E731
            held["ptr"] if ct == coarse_sig("void(ptr)") else held["i32"])
        sets = {"mix": [({"cb1"}, line_i), (None, line_p)],
                "outer": [({"cb1"}, line_p)], "inner": [(None, line_i)]}
        c_direct = [{"mix": set(), "outer": {"inner"}, "inner": set()}]
        ch = apply_channel_bindings(gp, {"outer": {"inner"}}, sets, c_direct,
                                    c_holdable=holdable)
        return gp, ch
    gp, chp = per_site_graph()
    check("per site: a resolved site keeps its channel; an unresolved one only its own type",
          gp.edges["mix"] == {"cb1", "p1", "p2"}
          and gp.bound_tiers.get(("mix", "cb1")) == "channel"
          and gp.bound_tiers.get(("mix", "p1")) == "c_type")
    check("per site: a same-TU callee's unresolved site adds its own type to the caller",
          gp.edges["outer"] == {"inner", "cb1", "i1", "i2"} and chp["callers"] == 2)
    gn = Graph(frames={f: 8 for f in ("dv", "cb1", "p1")}, functions={"dv", "cb1", "p1"},
               edges={"dv": set()})
    apply_channel_bindings(gn, {}, {"dv": [({"cb1"}, ""), (None, "  call void %3(ptr %4)")]},
                           [{"dv": set()}], c_holdable=lambda ct: {"p1"})
    check("per site: rebinding only narrows (a call GCC resolved adds no edge)",
          gn.edges["dv"] == set())
    check("per site: an unreadable site type keeps everything C can hold",
          site_coarse_type("  call void %3 asm") is None)
    check("channel: a bound edge it keeps is an upper bound, named in a row's `upper_bound`",
          upper_bound_edge(gc, ["c_ok", "cb1"]) == ("c_ok", "cb1", "channel")
          and _UPPER_BOUND.match("c_ok -> cb1 (channel)") is not None)
    gd = Graph(frames={"x": 8, "y": 8}, functions={"x", "y"}, edges={"x": {"y"}},
               indirect_sites={"x": 1}, c_taken={"y"})
    bind_indirect_sites(gd, [({}, [], set(), set(), set())])
    check("bind: a direct call stays direct when a bound site also reaches it",
          ("x", "y") not in gd.bound_tiers and upper_bound_edge(gd, ["x", "y"]) is None)

    # issue 2402 (soundness) — an untyped C function reaches a Rust site; a
    # copied table slot escapes; a dereferenced data pointer does not; a
    # nested table is also recorded relative to itself; an unparsed GEP gives
    # no slot.
    ir2 = (
        'target datalayout = "e-m:e-p:32:32-i64:64-v128:64:128-a:0:32-n32-S64"\n'
        '%Ops = type { ptr, ptr }\n'
        '@outer = internal constant { i32, %Ops } { i32 7, %Ops { ptr @r1, ptr @r2 } }, align 4\n'
        '@ops = internal constant %Ops { ptr @w1, ptr @w2 }, align 4\n'
        'define i32 @r1(ptr %0) {\n  ret i32 0\n}\n'
        'define i32 @r2(ptr %0) {\n  ret i32 0\n}\n'
        'define i32 @w1(ptr %0) {\n  ret i32 0\n}\n'
        'define i32 @w2(ptr %0) {\n  ret i32 0\n}\n'
        'define void @copy(ptr %t, ptr %dst, ptr %data) {\n'
        '  %1 = getelementptr inbounds i8, ptr %t, i32 4\n'
        '  %2 = load ptr, ptr %1, align 4\n'
        '  store ptr %2, ptr %dst, align 4\n'
        '  %3 = load ptr, ptr %data, align 4\n'
        '  %4 = load i32, ptr %3, align 4\n'
        '  ret void\n}\n'
        'define i32 @slot0(ptr %t) {\n'
        '  %1 = load ptr, ptr %t, align 4\n'
        '  %2 = call i32 %1(ptr %t)\n'
        '  ret i32 %2\n}\n'
        'define i32 @odd(ptr %t, i32 %n) {\n'
        '  %1 = getelementptr inbounds ptr, ptr %t, i32 %n\n'
        '  %2 = load ptr, ptr %1, align 4\n'
        '  %3 = call i32 %2(ptr %t)\n'
        '  ret i32 %3\n}\n'
    )
    t2, s2, tb2, esc2, lk2, _ = parse_ir_sites(ir2)
    check("bind: a nested table's slots are also recorded relative to it",
          {(4, "r1"), (8, "r2"), (0, "r1"), (4, "r2")} <= tb2)
    check("bind: a table slot copied by value leaks its offset", 4 in lk2)
    check("bind: a dereferenced data pointer leaks nothing", 0 not in lk2)
    check("bind: a GEP the reader cannot place gives no slot",
          ("odd", "i32(ptr)", None) in s2)
    gu = Graph(frames={f: 8 for f in ("r1", "r2", "w1", "w2", "copy", "odd", "slot0", "ccb")},
               functions={"r1", "r2", "w1", "w2", "copy", "odd", "slot0", "ccb"},
               address_taken={"ccb"}, indirect_sites={"odd": 1, "slot0": 1})
    bind_indirect_sites(gu, [(t2, s2, tb2, esc2, lk2)])
    # issue 2516: C call-site types from clang IR
    check("c types: coarse classes absorb attribute and width spellings",
          coarse_sig("i8(ptr,i16,i64,[1 x i32])") == "i(p,i,l,a)"
          and coarse_sig("i32 (ptr, ...)(ptr,i32)") is None and sig_match(None, "v(p)"))
    check("c types: linked objects from members and LOAD lines",
          linked_object_names("x lib/libz.a(link.c.obj)\nLOAD CMakeFiles/a.dir/b.c.obj\n")
          == {"link.c.obj", "b.c.obj"})
    import tempfile as _tf_c
    with _tf_c.TemporaryDirectory() as td:
        Path(td, "built").mkdir()
        Path(td, "built", "md5.c.obj").write_bytes(b"")
        doc = [{"directory": td, "file": "ddsrt/md5.c", "arguments": ["cc", "-c", "ddsrt/md5.c",
                "-o", "built/md5.c.obj"]},
               {"directory": td, "file": "idl/md5.c", "arguments": ["cc", "-c", "idl/md5.c",
                "-o", "unbuilt/md5.c.obj"]}]
        got = [x[2] for x in linked_c_entries(doc, {"md5.c.obj"})]
    check("c types: a same-named object that was never built is not the linked one",
          got == ["ddsrt/md5.c"])
    cmod = (
        "define void @outer(ptr %0) {\n  call void @inner(ptr %0)\n  ret void\n}\n"
        "define internal void @inner(ptr %0) {\n  %2 = load ptr, ptr %0\n"
        "  call void %2(ptr %0)\n  ret void\n}\n"
        "define void @plain(i32 %0) {\n  ret void\n}\n"
        "define void @withasm() {\n  call void asm sideeffect \"blx r3\", \"\"()\n"
        "  ret void\n}\n"
        "define void @cb_p(ptr %0) {\n  ret void\n}\n"
        "define void @cb_i(i32 %0) {\n  ret void\n}\n")
    cm = [(parse_ir_sites(cmod), ir_direct_calls(cmod))]
    sigs, cty = c_site_closures(cm)
    check("c types: a caller takes the site types of a same-TU callee it may inline",
          sigs["outer"] == {"v(p)"} and sigs["plain"] == set())
    check("c types: an inline-asm body's branches can go anywhere",
          None in sigs["withasm"])
    sigs_u, cty_u = c_site_closures(cm, {"outer"})
    check("c types: a function an uncompiled TU defines is uncovered",
          "outer" not in sigs_u and "outer" not in cty_u)
    gcb = Graph(frames={f: 8 for f in ("outer", "plain", "withasm", "cb_p", "cb_i", "decl")},
                edges={}, functions={"outer", "plain", "withasm", "cb_p", "cb_i", "decl"},
                c_taken={"cb_p", "cb_i"}, address_taken={"cb_p", "cb_i"},
                indirect_sites={"outer": 1, "plain": 1, "withasm": 1, "decl": 1})
    rmod = ("declare void @decl(ptr)\n")
    stc = bind_indirect_sites(gcb, [parse_ir_sites(rmod)], cm, defined=set())
    check("c types: a C site reaches only what C holds of its coarse type",
          gcb.edges.get("outer") == {"cb_p"})
    check("c types: no IR site in the closure means the branch is not a call",
          "plain" not in gcb.edges and stc["c_none"] == 1)
    check("c types: an inline-asm branch reaches everything C holds",
          gcb.edges.get("withasm") == {"cb_p", "cb_i"})
    check("bind: a function Rust only declares keeps its machine sites",
          gcb.edges.get("decl") == {"cb_p", "cb_i"})
    # issue 2550: the fixed-order path search (which still picks the path a
    # report prints) depends on callee order under cycles; its depth is the
    # deepest over fixed orders, and an order never depends on a hash
    gc2 = Graph(frames={"R": 1, "M": 100, "N": 10, "Q": 10, "S": 1},
                edges={"R": {"M", "Q"}, "M": {"N"}, "N": {"M", "S"}, "Q": {"N"}},
                functions={"R", "M", "N", "Q", "S"})
    d0 = worst_path(gc2, "R", indirect_charge=None, recursion_allowance=0).depth
    dd = walk_deepest(gc2, "R", indirect_charge=None, recursion_allowance=0).depth
    check("walk: a cycle's cache under-states the sorted order; the deepest order finds R-Q-N-M",
          d0 == 112 and dd == 121)
    # issue 2414 -- the orders run in parallel on the jobserver token pool;
    # the answer, each order's chain, and the tokens all come back the same
    import tempfile as _tf
    with _tf.TemporaryDirectory() as td:
        fifo = os.path.join(td, "jobserver")
        os.mkfifo(fifo)
        hold = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)  # keeps the FIFO open
        os.write(hold, b"+++")
        saved = {k: os.environ.get(k) for k in ("MAKEFLAGS", "NROS_STACK_WALK_PARALLEL")}
        try:
            os.environ["MAKEFLAGS"] = f" -j4 --jobserver-auth=fifo:{fifo}"
            os.environ.pop("NROS_STACK_WALK_PARALLEL", None)
            check("jobserver: the FIFO is read from MAKEFLAGS", jobserver_fifo() == fifo)
            kw = dict(indirect_charge=None, recursion_allowance=0)
            par = walk_orders(gc2, "R", WALK_ORDERS, **kw)
            os.environ["NROS_STACK_WALK_PARALLEL"] = "0"
            ser = walk_orders(gc2, "R", WALK_ORDERS, **kw)
            check("parallel orders: every order's depth and chain equal the serial run's",
                  [(p.depth, p.chain) for p in par] == [(p.depth, p.chain) for p in ser])
            back = b""
            while True:
                try:
                    c = os.read(hold, 16)
                except BlockingIOError:
                    break
                if not c:
                    break
                back += c
            check("parallel orders: every token taken is given back", back == b"+++")
            os.environ.pop("NROS_STACK_WALK_PARALLEL", None)
            os.write(hold, b"+++")
            gref = Graph(frames={"R": 1}, edges={"R": {"X"}}, functions={"R", "X"})
            try:
                walk_orders(gref, "R", WALK_ORDERS, **kw)
                refused_par = False
            except WalkRefused:
                refused_par = True
            check("parallel orders: a refusal in a worker still refuses", refused_par)
            # issue 2414 (2) -- the walk cache: a hit answers the same walk, and
            # every input that can move it misses (negative controls)
            os.environ["NROS_STACK_WALK_PARALLEL"] = "0"
            cdir = os.path.join(td, "walks")
            saved_ctx = dict(_WALK_CACHE_CTX)
            saved_dir = os.environ.get("NROS_STACK_WALK_CACHE_DIR")
            try:
                os.environ["NROS_STACK_WALK_CACHE_DIR"] = cdir
                _WALK_CACHE_CTX.clear()
                _WALK_CACHE_CTX.update({"table": "t1", "flags": {}, "toolchain": {"llc": "x"}})
                first = walk_orders(gc2, "R", WALK_ORDERS, **kw)
                n1 = len(os.listdir(cdir))
                again = walk_orders(gc2, "R", WALK_ORDERS, **kw)
                check("walk cache: a second identical walk is a hit with the same answer",
                      n1 == 1 and len(os.listdir(cdir)) == 1
                      and [(p.depth, p.chain, p.indirect) for p in again]
                      == [(p.depth, p.chain, p.indirect) for p in first])
                import copy as _cp
                gm = _cp.deepcopy(gc2)
                gm.frames["M"] += 8  # ONE frame changed
                moved = walk_orders(gm, "R", WALK_ORDERS, **kw)
                check("walk cache: one changed frame MISSES, and walks the new graph",
                      len(os.listdir(cdir)) == 2
                      and max(p.depth for p in moved) == max(p.depth for p in first) + 8)
                base = walk_cache_key(gc2, "R", WALK_ORDERS, kw)
                ge = _cp.deepcopy(gc2)
                ge.edges["S"] = {"M"}
                _WALK_CACHE_CTX["table"] = "t2"
                k_table = walk_cache_key(gc2, "R", WALK_ORDERS, kw)
                _WALK_CACHE_CTX["table"] = "t1"
                _WALK_CACHE_CTX["toolchain"] = {"llc": "y"}
                k_tc = walk_cache_key(gc2, "R", WALK_ORDERS, kw)
                _WALK_CACHE_CTX["toolchain"] = {"llc": "x"}
                _WALK_CACHE_CTX["flags"] = {"indirect": "bind"}
                k_fl = walk_cache_key(gc2, "R", WALK_ORDERS, kw)
                _WALK_CACHE_CTX["flags"] = {}
                check("walk cache: an edge, the table, the toolchain, the flags and the order "
                      "count each move the key",
                      len({base, walk_cache_key(ge, "R", WALK_ORDERS, kw), k_table, k_tc, k_fl,
                           walk_cache_key(gc2, "R", WALK_ORDERS[:4], kw)}) == 6)
                check("walk cache: it holds every field of a path",
                      [f.name for f in __import__("dataclasses").fields(Path_)]
                      == ["depth", "chain", "indirect"])
                # GitHub #6659 -- the exact-search basis is cached beside the
                # walk orders: a hit is the same dict, and an exhausted search's
                # budget, the allowance and the graph each move its key.
                n0 = len(os.listdir(cdir))
                b1 = walk_basis_cached(gwb, "r", recursion_allowance=None)
                b2 = walk_basis_cached(gwb, "r", recursion_allowance=None)
                check("basis cache: a second identical search is a hit with the same answer",
                      len(os.listdir(cdir)) == n0 + 1 and b1 == b2
                      and b1 == json.loads(json.dumps(walk_basis(gwb, "r",
                                                                 recursion_allowance=None))))
                saved_budget = EXACT_BUDGET
                try:
                    globals()["EXACT_BUDGET"] = 1
                    b_small = walk_basis_cached(gwb, "r", recursion_allowance=None)
                finally:
                    globals()["EXACT_BUDGET"] = saved_budget
                b_allow = walk_basis_cached(gwb, "r", recursion_allowance=16)
                check("basis cache: the budget and the allowance each MISS (negative control)",
                      len(os.listdir(cdir)) == n0 + 3
                      and b_small["basis"] == "cycle_bound" and b1["basis"] == "exact")
                check("basis cache: a basis key never answers a walk-orders lookup",
                      walk_cache_key(gwb, "r", ("basis", f"budget={EXACT_BUDGET}"),
                                     {"recursion_allowance": None, "cuts": ()})
                      != walk_cache_key(gwb, "r", WALK_ORDERS, {"recursion_allowance": None}))
                del b_allow
                pd = Path(td, "prune")
                pd.mkdir()
                for i in range(WALK_CACHE_MAX + 10):
                    q = pd / f"{i:04d}.json"
                    q.write_text("[]")
                    os.utime(q, (i, i))
                _cache_prune(pd)
                left = sorted(x.name for x in pd.glob("*.json"))
                check("walk cache: past its bound it keeps only the most recently used",
                      len(left) == WALK_CACHE_KEEP
                      and left[0] == f"{WALK_CACHE_MAX + 10 - WALK_CACHE_KEEP:04d}.json")
                os.environ["NROS_STACK_WALK_CACHE"] = "0"
                check("walk cache: NROS_STACK_WALK_CACHE=0 turns it off", walk_cache_dir() is None)
                os.environ.pop("NROS_STACK_WALK_CACHE", None)
            finally:
                _WALK_CACHE_CTX.clear()
                _WALK_CACHE_CTX.update(saved_ctx)
                if saved_dir is None:
                    os.environ.pop("NROS_STACK_WALK_CACHE_DIR", None)
                else:
                    os.environ["NROS_STACK_WALK_CACHE_DIR"] = saved_dir
        finally:
            for k, v in saved.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
            os.close(hold)
    ha = Graph(frames={"r": 1, "_RNvCsAAAAAAA_1x1a": 5, "_RNvCsAAAAAAA_1x1b": 7},
               edges={"r": {"_RNvCsAAAAAAA_1x1a", "_RNvCsAAAAAAA_1x1b"}},
               functions={"r", "_RNvCsAAAAAAA_1x1a", "_RNvCsAAAAAAA_1x1b"})
    hb = Graph(frames={"r": 1, "_RNvCsZZZZZZZ_1x1a": 5, "_RNvCsZZZZZZZ_1x1b": 7},
               edges={"r": {"_RNvCsZZZZZZZ_1x1a", "_RNvCsZZZZZZZ_1x1b"}},
               functions={"r", "_RNvCsZZZZZZZ_1x1a", "_RNvCsZZZZZZZ_1x1b"})
    check("walk: the edge order ignores crate hashes",
          all([c.split("_1x")[1] for c in sorted(ha.edges["r"], key=_order_key(o))]
              == [c.split("_1x")[1] for c in sorted(hb.edges["r"], key=_order_key(o))]
              for o in WALK_ORDERS))
    check("bind: an untyped C function joins a typed Rust site",
          "ccb" in gu.edges.get("odd", set()))
    check("bind: a slot-0 site reaches the leaked slot-4 functions of its type",
          {"r1", "w1", "r2", "w2"} <= gu.edges.get("slot0", set()))

    # issue 2402 — under `bind` a measured peak is an [[observed]] row, never an allowance.
    vt = {"schema": 2, "margin_pct": 10, "drift_rise_pct": 2, "drift_fall_pct": 5, "fallback_rust_main_stack": 32768, "max_frame": 4096, "indirect": {"zenoh": {"mode": "bind"}},
          "allowance": [{"image": "a@b", "rmw": "zenoh", "target": "t", "role": "OPEN",
                         "bytes": 0, "issue": "2402", "reason": "r",
                         "measured": {"peak": 1, "static": 1, "method": "m", "issue": "2402"},
                         "shape": {"NROS_ENTITY_MAX_PUBLISHERS": 1}}]}
    check("bind: an allowance under a bind rmw is refused",
          any("[[observed]]" in p for p in validate_table(vt, set())))
    vo = {"schema": 2, "margin_pct": 10, "drift_rise_pct": 2, "drift_fall_pct": 5, "fallback_rust_main_stack": 32768, "max_frame": 4096, "indirect": {"zenoh": {"mode": "bind"}},
          "observed": [{"image": "a@b", "rmw": "zenoh", "target": "t", "role": "OPEN",
                        "peak": 100, "static": 150, "walk_basis": "exact", "method": "m",
                        "issue": "2402", "shape": {"NROS_ENTITY_MAX_PUBLISHERS": 1}}]}
    check("bind: a complete observed row validates", validate_table(vo, set()) == [])
    _nb = {k: v for k, v in vo["observed"][0].items() if k != "walk_basis"}
    check("table: a walked row without `walk_basis` is refused",
          any("needs `walk_basis`" in pr for pr in validate_table(dict(vo, observed=[_nb]), set())))
    vo["observed"][0]["static"] = 90
    check("bind: an observed row whose static is below its peak is refused",
          any("does not cover" in p for p in validate_table(vo, set())))
    check("bind: an observed row is found by image/target/role",
          find_observed(vo, "a@b", "t", "OPEN") is not None
          and find_observed(vo, "a@b", "t", "SPIN") is None)
    vo["observed"][0]["static"] = 150
    vo["observed"][0]["walk_floor"] = 160
    check("walk_floor without a reason is refused",
          any("walk_floor_reason" in p for p in validate_table(vo, set())))
    vo["observed"][0]["walk_floor_reason"] = "walked 160 B as project `x`"
    check("walk_floor above static, with a reason, validates", validate_table(vo, set()) == [])
    vo["observed"][0]["walk_floor"] = 150
    check("walk_floor not above static is refused",
          any("must be an integer above" in p for p in validate_table(vo, set())))
    # Issue 2834 -- a host image's row: a peak, no walk.
    vu = {"schema": 2, "margin_pct": 10, "drift_rise_pct": 2, "drift_fall_pct": 5, "fallback_rust_main_stack": 32768, "max_frame": 4096,
          "observed": [{"image": "h@threadx-linux", "rmw": "zenoh", "target": "x86_64-unknown-linux-gnu",
                        "role": "OPEN", "peak": 20000, "unwalked": "host libc", "method": "m",
                        "issue": "2834", "shape": {"NROS_ENTITY_MAX_PUBLISHERS": 1}}]}
    check("unwalked: a host row with a peak and a reason validates", validate_table(vu, set()) == [])
    vu["observed"][0]["static"] = 30000
    check("unwalked: a host row that records a walk is refused",
          any("sized from its peak alone" in p for p in validate_table(vu, set())))
    del vu["observed"][0]["static"]
    vu["observed"][0]["unwalked"] = " "
    check("unwalked: a host row with no reason is refused",
          any("needs the reason" in p for p in validate_table(vu, set())))
    vu["observed"][0]["unwalked"] = "host libc"

    # A [[drift]] row: the walk alone, held by the drift check, enforced nowhere.
    vd = {"schema": 2, "margin_pct": 10, "drift_rise_pct": 2, "drift_fall_pct": 5, "fallback_rust_main_stack": 32768, "max_frame": 4096,
          "drift": [{"image": "c@d", "rmw": "zenoh", "target": "t", "role": "OPEN",
                     "static": 130, "walk_basis": "cycle_bound", "method": "m", "issue": "2653"}]}
    check("drift: a complete row validates", validate_table(vd, set()) == [])
    check("drift: no build-side lookup finds a drift row",
          find_observed(vd, "c@d", "t", "OPEN") is None
          and find_allowance(vd, "c@d", "t", "OPEN") is None)
    vd["drift"][0]["peak"] = 100
    check("drift: a peak is refused", any("`peak`" in p for p in validate_table(vd, set())))
    del vd["drift"][0]["peak"]
    vd["drift"][0]["static"] = 0
    check("drift: a static that is not positive is refused",
          any("positive integer `static`" in p for p in validate_table(vd, set())))
    vd["drift"][0]["static"] = 130
    vd["drift"][0]["issue"] = ""
    check("drift: a row naming no issue is refused",
          any("needs `issue`" in p for p in validate_table(vd, set())))
    vd["drift"][0]["issue"] = "2653"
    vd["drift"][0]["walk_floor"] = 140
    check("drift: a walk_floor needs its reason",
          any("walk_floor_reason" in p for p in validate_table(vd, set())))
    vd["drift"][0]["walk_floor_reason"] = "walked 140 B as project `x`"
    check("drift: a band with its reason validates", validate_table(vd, set()) == [])
    del vd["drift"][0]["walk_floor"], vd["drift"][0]["walk_floor_reason"]
    vd["drift"].append(dict(vd["drift"][0]))
    check("drift: a duplicate is refused", any("duplicate" in p for p in validate_table(vd, set())))
    vd["drift"].pop()
    vd["observed"] = [dict(vo["observed"][0], image="c@d")]
    check("drift: a key that also has an [[observed]] row is refused",
          any("already holds" in p for p in validate_table(vd, set())))

    check("fold1 charges one level", fold_charge(g5, recursion_allowance=None,
                                                 externals=set(), one_level=True) == 100)

    # GCC callgraph-info
    import tempfile as _tf
    with _tf.TemporaryDirectory() as d:
        Path(d, "t.ci").write_text(
            'graph: { title: "t.cpp"\n'
            'node: { title: "t.cpp:_ZZ3appENKUliE_clEi" label: "app(int)::<lambda(int)>\\nt.cpp:2:35\\n40 bytes (static)" }\n'
            'node: { title: "app" label: "int app(int)\\nt.cpp:2:16\\n16 bytes (static)" }\n'
            'node: { title: "memcpy" label: "memcpy\\n<built-in>" shape : ellipse }\n}\n')
        g8 = Graph()
        load_su(g8, Path(d))
        check(".ci frames by assembler name, local prefix dropped, externals skipped",
              g8.frames == {"_ZZ3appENKUliE_clEi": 40, "app": 16})
    # C++ .su signatures
    m = SU_RE.match("/a/b.cpp:74:18:rclcpp::Result fx::S::configure(rclcpp::Node&)\t80\tstatic")
    check("c++ .su line keeps its qualified signature",
          m is not None and m.group("fn") == "rclcpp::Result fx::S::configure(rclcpp::Node&)")
    check("c++ .su: return type dropped",
          cxx_su_signature("void app_main()") == "app_main()"
          and cxx_su_signature("std::pair<int, int> ns::f(int) const") == "ns::f(int) const"
          and cxx_su_signature("int nros_app_main(int, char**)") == "nros_app_main(int, char**)")
    g7 = Graph()
    g7.functions |= {"app_main", "_ZN2ns1fEi", "_Z4gonev"}
    g7.su_signatures = {"app_main()": 32, "ns::f(int)": 24}
    demangled = {"_ZN2ns1fEi": "ns::f(int)", "_Z4gonev": "gone()"}
    resolve_cxx_su_frames(g7, lambda ns: [demangled[n] for n in ns])
    check("c++ .su: extern C by name, mangled by demangled text",
          g7.frames == {"app_main": 32, "_ZN2ns1fEi": 24})
    # the build's CHECK
    res = {"OPEN": {"floor": 40000, "measured": True}}
    rc, lines, _ = check_stacks(res, {"OPEN": 32768}, "K")
    check("check: a measured floor above the stack fails, naming the knob",
          rc == 1 and "K >= 40000" in lines[0])
    rc, lines, raises = check_stacks(res, {"OPEN": 32768}, "S_KB={kb}", raise_=True)
    check("raise: a measured floor above the stack is a raise, in the knob's unit",
          rc == 0 and "RAISE" in lines[0]
          and raises == [{"role": "OPEN", "stack": 32768, "floor": 40000, "knob": "S_KB=40",
                          "name": "S_KB", "value": 40}])
    rc, lines, raises = check_stacks(res, {"OPEN": 32768}, "K", raise_=True)
    check("raise: a knob with no NAME=<number> form still fails", rc == 1 and not raises)
    # A clang-less host: the C sites are bound conservatively, so the walk is
    # held to nothing and the build warns, never refuses (renode-nucleo probe:
    # floor 154,528 B against a 109,056 B stack).
    ncl = {"OPEN": {"floor": 154528, "measured": False,
                    "unmeasured_reason": "unmeasured: install clang to check this image's stack"}}
    rc, lines, raises = check_stacks(ncl, {"OPEN": 109056}, "CONFIG_MAIN_STACK_SIZE={bytes}",
                                     raise_=True)
    check("no clang: an image below this host's floor warns, rc 0, no raise",
          rc == 0 and not raises and any("install clang" in x for x in lines))
    res = {"OPEN": {"floor": 40000, "measured": False}}
    rc, lines, raises = check_stacks(res, {"OPEN": 32768}, "S_KB={kb}", raise_=True)
    check("check: an unmeasured floor above the stack only warns, even opted in",
          rc == 0 and "WARNING" in lines[0] and not raises)
    # issue 2784 -- a floor through an over-approximate bound call is an upper
    # bound: no raise hint, and never a raise.
    ubr = {"OPEN": {"floor": 40000, "measured": False,
                    "upper_bound_through": ["spin", "big_cb", "type"]}}
    rc, lines, raises = check_stacks(ubr, {"OPEN": 32768}, "S_KB={kb}", raise_=True)
    check("check: an unmeasured upper bound warns, names its edge, and gives no size",
          rc == 0 and not raises and "UPPER BOUND through `spin -> big_cb`" in lines[0]
          and "S_KB" not in lines[0] and "first thing to try" not in lines[0])
    ubm = {"OPEN": {"floor": 40000, "measured": True,
                    "upper_bound_through": ["spin", "big_cb", "any"]}}
    rc, lines, raises = check_stacks(ubm, {"OPEN": 32768}, "S_KB={kb}", raise_=True)
    check("raise: never acts on an upper bound, even measured and opted in",
          rc == 1 and not raises and "Not raised" in lines[0] and "UPPER BOUND" in lines[0])
    rc, lines, _ = check_stacks(ubm, {"OPEN": 32768}, "K")
    check("check: a measured upper bound keeps the measured failure and its hint",
          rc == 1 and "K >= 40000" in lines[0])
    ubp = {"OPEN": {"floor": 31200, "measured": True, "floor_basis": "peak",
                    "upper_bound_through": ["spin", "big_cb", "type"]}}
    rc, lines, raises = check_stacks(ubp, {"OPEN": 16384}, "S_KB={kb}", raise_=True)
    check("raise: a floor from the measured peak is a size, so it raises (issue 2783)",
          rc == 0 and raises and raises[0]["value"] == 31)
    rc, lines, _ = check_stacks({"OPEN": {"floor": 100, "measured": True}}, {"OPEN": 65536}, "K")
    check("check: a stack at or above the floor passes", rc == 0 and "holds" in lines[0])
    # A role with a stack of its own (Zephyr's SNTP re-sync thread) names its
    # own knob; every other role keeps --stack-knob.
    rk = argparse.Namespace(role_knob=["sntp_resync=R={bytes}"])
    apply_role_knobs(rk)
    rc, lines, _ = check_stacks({"OPEN": {"floor": 100, "measured": False},
                                 "SNTP_RESYNC": {"floor": 9000, "measured": False}},
                                {"OPEN": 64, "SNTP_RESYNC": 8192}, "M={bytes}",
                                knobs=rk.role_knobs)
    check("check: --role-knob names that role's knob, --stack-knob the rest",
          rc == 0 and any("R=9000" in ln for ln in lines)
          and any("M=100" in ln for ln in lines))
    # issue 2784 -- one role per sched task, from the entry's priority plan.
    import tempfile as _tf_st
    with _tf_st.TemporaryDirectory() as td:
        pp = Path(td, "plan.json")
        pp.write_text(json.dumps({"sched_task_key": "freertos", "sched_tasks": [
            {"name": "high", "stack_bytes": 8192}, {"name": "low-rate", "stack_bytes": None}]}))
        a = argparse.Namespace(sched_tasks=str(pp), task_root="tramp", task_stack=16384,
                               task_knob="TASK_STACK={bytes}", role=["OPEN=main"],
                               check_stack=["OPEN=4096"])
        notes = apply_sched_tasks(a)
        check("sched tasks: one role per task at the trampoline, authored or board stack",
              not notes and a.role == ["OPEN=main", "TASK_HIGH=tramp", "TASK_LOW_RATE=tramp"]
              and a.check_stack == ["OPEN=4096", "TASK_HIGH=8192", "TASK_LOW_RATE=16384"])
        check("sched tasks: an authored stack is raised in [tasks.*], a default by the board",
              a.role_knobs == {"TASK_HIGH": "[tasks.high.freertos] stack_bytes = {bytes}",
                               "TASK_LOW_RATE": "TASK_STACK={bytes}"})
        b = argparse.Namespace(sched_tasks=str(pp), task_root="tramp", task_stack=None,
                               task_knob=None, role=[], check_stack=[])
        notes = apply_sched_tasks(b)
        check("sched tasks: a task no one states a stack for is reported, never passed",
              b.role == ["TASK_HIGH=tramp"] and len(notes) == 1 and "TASK_LOW_RATE" in notes[0])
        r = argparse.Namespace(sched_tasks=str(pp), task_root="tramp", task_stack=16384,
                               task_knob="T={bytes}", role=[], check_stack=[])
        notes = apply_sched_tasks(r, {0: 262144})
        check("sched tasks: a reserved stack is the task's; a task without one is the boot thread",
              r.role == ["TASK_HIGH=tramp"] and r.check_stack == ["TASK_HIGH=262144"]
              and len(notes) == 1 and "boot thread" in notes[0])
        pr = Path(td, "rust.json")
        pr.write_text(json.dumps({"sched_task_key": "zephyr", "reserves_task_memory": True,
                                  "boot_task": 0, "sched_tasks": [
            {"name": "boot", "stack_bytes": None, "reserved_stack_bytes": None},
            {"name": "fast", "stack_bytes": 8192, "reserved_stack_bytes": 8192},
            {"name": "pool", "stack_bytes": None, "reserved_stack_bytes": 0}]}))
        z = argparse.Namespace(sched_tasks=str(pr), task_root="~level_task_entry",
                               task_stack=16384, task_knob="CONFIG_X={bytes}", role=[],
                               check_stack=[])
        notes = apply_sched_tasks(z, {0: 999})
        check("sched tasks: a Rust entry's file names its boot task, its reserved stack and "
              "a pool-default task (the board's stated default), and outranks the image",
              z.check_stack == ["TASK_FAST=8192", "TASK_POOL=16384"]
              and z.role_knobs == {"TASK_FAST": "[tasks.fast.zephyr] stack_bytes = {bytes}",
                                   "TASK_POOL": "CONFIG_X={bytes}"}
              and len(notes) == 1 and "TASK_BOOT" in notes[0])
        z2 = argparse.Namespace(sched_tasks=str(pr), task_root="~t", task_stack=16384,
                                task_knob="CONFIG_X={bytes}", role=[], check_stack=[])
        notes = apply_sched_tasks(z2, {}, rust_linked=False)
        check("sched tasks: a file that reserves stacks the image does not link falls back to "
              "the board's default for every task",
              z2.check_stack == ["TASK_FAST=8192", "TASK_POOL=16384"]
              and "links none" in notes[0])
        c = argparse.Namespace(sched_tasks=str(pr), task_root=None, role=[], check_stack=[])
        check("sched tasks: no trampoline stated, nothing checked, and said so",
              "not checked" in apply_sched_tasks(c)[0] and c.role == [])
        pp.write_text(json.dumps({"sched_tasks": [{"name": "default", "stack_bytes": None}]}))
        d = argparse.Namespace(sched_tasks=str(pp), task_root="tramp", task_stack=1,
                               role=[], check_stack=[])
        check("sched tasks: the one-`default` table runs on the boot thread, no task role",
              apply_sched_tasks(d) == [] and d.role == [])
    rc, lines, _ = check_stacks({"TASK_HIGH": {"floor": 9000, "measured": True}},
                                {"TASK_HIGH": 8192}, "BOARD={bytes}",
                                knobs={"TASK_HIGH": "[tasks.high.freertos] stack_bytes = {bytes}"})
    check("check: a task's own knob names the fix",
          rc == 1 and "[tasks.high.freertos] stack_bytes = 9000" in lines[0])
    rows = [{"role": "OPEN", "root": "main", "bytes": 4096, "knob": "K={bytes}"},
            {"role": "TASK", "root": "tramp", "bytes": 16384, "knob": "T={bytes}"}]
    e = argparse.Namespace(role=[], check_stack=[])
    apply_stated(e, rows)
    go = Graph(frames={"a": 8}, functions={"a"})
    check("roots: an absent `?root` is dropped, a present one kept",
          expand_roots(go, "?a,?b") == ["a"])
    check("roots: an optional `?~text` root matches by substring like `~text`",
          expand_roots(go, "?zz,?~a") == ["a"] and expand_roots(go, "?a,?~zz") == ["a"])
    try:
        expand_roots(go, "?b,?c")
        ok = False
    except WalkRefused:
        ok = True
    check("roots: every `?root` absent refuses, never an empty walk", ok)
    check("stated: a board's TASK row is the task default, not a role or a second knob",
          e.role == ["OPEN=main"] and e.task_root == "tramp" and e.task_stack == 16384
          and e.stack_knob == "K={bytes}")
    check("knob template in the knob's unit",
          knob_text("S_KB={kb}", 15216) == "S_KB=15")
    check("knob template in bytes rounded up to whole KiB",
          knob_text("NROS_MEMORY_APP_STACK_BYTES={bytes_kib}", 15216)
          == "NROS_MEMORY_APP_STACK_BYTES=15360")
    # link map
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        Path(d, "a.obj").write_text(""); Path(d, "lib").mkdir(); Path(d, "lib", "b.a").write_text("")
        Path(d, "m.map").write_text(
            "Archive member included to satisfy reference by file (symbol)\n\n"
            "LOAD a.obj\nLOAD lib/b.a\nLOAD /opt/gcc/lib/libc_nano.a\nLOAD lib/b.a\n"
            "LOAD linker stubs\n")
        kept, dropped = link_map_inputs(Path(d, "m.map"), [Path(d, "nope"), Path(d)])
        check("link map: build-dir inputs kept once, in order",
              [Path(k).name for k in kept] == ["a.obj", "b.a"])
        check("link map: toolchain inputs dropped", dropped == [str(Path("/opt/gcc/lib/libc_nano.a").resolve())])
        # an LLD map (rust-lld, the cargo road): C members of rlibs, never Rust units
        Path(d, "deps").mkdir()
        Path(d, "l.map").write_text(
            "     VMA      LMA     Size Align Out     In      Symbol\n"
            "       0        0    89b10     8 .text\n"
            "       0        0       40     4         deps/libb-1.rlib(6355-board.o):(.isr_vector)\n"
            "      40       40       ec     4         /opt/gcc/libc.a(libc_a-memcpy.o):(.text)\n"
            "      41       41       ec     1                 memcpy\n"
            "     12c      12c      1ac     4         deps/libb-1.rlib(b.b.cgu.0.rcgu.o):(.text.f)\n"
            "     2d8      2d8       10     4         deps/libb-1.rlib(6355-board.o):(.text)\n"
            "     2e8      2e8       10     4         deps/app.app.cgu.0.rcgu.o:(.text.main)\n"
            "     2f8      2f8       10     4         deps/libb-1.rlib(lib.rmeta):(.rmeta)\n")
        kept, dropped = link_map_inputs(Path(d, "l.map"), [Path(d)])
        check("lld map: rlib C members kept once; Rust units and rmeta left out",
              [Path(k).name for k in kept] == ["libb-1.rlib(6355-board.o)"])
        check("lld map: toolchain members dropped",
              dropped == [str(Path("/opt/gcc/libc.a").resolve()) + "(libc_a-memcpy.o)"])
        # issue 2521: the codegen units a link loaded, from either map
        check("lld map: linked Rust units, members and loose",
              linked_codegen_units(Path(d, "l.map").read_text())
              == {"b.b.cgu.0.rcgu", "app.app.cgu.0.rcgu"})
        check("gnu map: linked Rust units from archive members",
              linked_codegen_units(
                  " .text.f  0x08000100  0x10 nros-rust-cpp/deps/libx.a(x-1.x.2-cgu.03.rcgu.o)\n"
                  "libx.a(x-1.x.2-cgu.04.rcgu.o)\n                              main.c.obj (f)\n")
              == {"x-1.x.2-cgu.03.rcgu", "x-1.x.2-cgu.04.rcgu"})
        for n, body in (("u-1.u.a-cgu.0.rcgu.bc", b"A"), ("u-2.u.b-cgu.0.rcgu.bc", b"B"),
                        ("dup.rcgu.bc", b"D"), ("hand.bc", b"H")):
            Path(d, "deps", n).write_bytes(body)
        Path(d, "dup2").mkdir()
        Path(d, "dup2", "dup.rcgu.bc").write_bytes(b"D")
        Path(d, "dup2", "w.rcgu.thin-lto-after-pm.bc").write_bytes(b"W")
        bcs = [Path(d, "deps", n) for n in ("u-1.u.a-cgu.0.rcgu.bc", "u-2.u.b-cgu.0.rcgu.bc",
                                             "dup.rcgu.bc", "hand.bc")] + \
              [Path(d, "dup2", "dup.rcgu.bc"), Path(d, "dup2", "w.rcgu.thin-lto-after-pm.bc")]
        kept_bc, left = select_linked_bitcode(
            bcs, {"u-1.u.a-cgu.0.rcgu", "dup.rcgu", "w.rcgu"})
        check("bitcode: only the linked units, a same-bytes duplicate once, hand-given kept",
              [p.name for p in kept_bc] == ["u-1.u.a-cgu.0.rcgu.bc", "dup.rcgu.bc", "hand.bc",
                                            "w.rcgu.thin-lto-after-pm.bc"] and left == 2)
        check("bitcode: no map, nothing left out",
              select_linked_bitcode(bcs, None) == (bcs, 0))
        # issue 2710: two fat-LTO cargo runs in one build dir, the image links
        # one. Names as rustc writes them (island_bringup, rustc 1.99.0).
        runs = {"rt": "nros_ws_runtime-1234.nros_ws_runtime.4f88-cgu.0.rcgu",
                "cpp": "nros_cpp-3e79.nros_cpp.663a-cgu.0.rcgu"}
        for run, unit in runs.items():
            Path(d, run).mkdir()
            Path(d, run, unit + ".lto.input.bc").write_bytes(b"in-" + run.encode())
            Path(d, run, unit + ".bc").write_bytes(b"merged-" + run.encode())
            Path(d, run, "dep-1.dep.2-cgu.0.rcgu.bc").write_bytes(b"dep-" + run.encode())
        fat_map = ("libnros_ws_runtime.a(" + runs["rt"] + ".o)\n"
                   "                              main.c.obj (zpico_session_acquire)\n")
        fat_units = linked_codegen_units(fat_map)
        fat_bcs = [m for run in runs for m in pick_codegen_bitcode(list(Path(d, run).glob("*.bc")))]
        kept_fat, _ = select_linked_bitcode(fat_bcs, fat_units)
        check("fat LTO: only the run whose archive the link loaded is walked",
              [str(p.relative_to(d)) for p in kept_fat] == ["rt/" + runs["rt"] + ".bc"])
        try:
            expand_inputs([], [str(Path(d, "cpp"))], None, Path(d, "llc"), fat_units)
            check("fat LTO: a walk left with no linked module refuses", False)
        except ToolMissing as e:
            check("fat LTO: a walk left with no linked module refuses",
                  "none of the 1 Rust bitcode module" in str(e) and "1 of them fat-LTO" in str(e))
        except Exception:  # noqa: BLE001 -- the unlinked module reached llc
            check("fat LTO: a walk left with no linked module refuses", False)
    # issue 2506: a local name is one object's own. Two objects' outlined
    # bodies share `OUTLINED_FUNCTION_0`; merged, a root of one reads the
    # deepest body of the other.
    oa, ob = local_key("OUTLINED_FUNCTION_0", "x.a(a.o)"), local_key("OUTLINED_FUNCTION_0", "x.a(b.o)")
    sa = local_key("small", "x.a(a.o)")
    gl = Graph(frames={"a_root": 24, oa: 0, ob: 0, sa: 24, "big": 4024, "b_root": 24},
               edges={"a_root": {oa}, oa: {sa}, "b_root": {ob}, ob: {"big"}},
               functions={"a_root", oa, ob, sa, "big", "b_root"},
               locals={oa: "OUTLINED_FUNCTION_0", ob: "OUTLINED_FUNCTION_0", sa: "small"})
    kept = separate_locals(gl)
    p = worst_path(gl, "a_root", indirect_charge=None, recursion_allowance=None)
    check("locals: two objects' outlined bodies stay apart",
          kept == ["OUTLINED_FUNCTION_0"] and p.depth == 48 and p.chain[1] == oa)
    check("locals: a name only one object uses reads bare",
          p.chain == ["a_root", oa, "small"] and "small" in gl.frames and sa not in gl.frames)
    for clash, why in (({"functions": {"OUTLINED_FUNCTION_0"}}, "a global has its name"),
                       ({"edges": {"x": {"OUTLINED_FUNCTION_0"}}}, "an input calls it by name")):
        gc = Graph(frames={oa: 0}, functions={oa}, locals={oa: "OUTLINED_FUNCTION_0"})
        gc.functions |= clash.get("functions", set())
        gc.edges.update(clash.get("edges", {}))
        check(f"locals: an outlined body is kept apart when {why}",
              separate_locals(gc) == ["OUTLINED_FUNCTION_0"] and oa in gc.frames)
    # a source-named local keeps the by-name walk: a C header's `static
    # inline` in two TUs is one body, and split copies are steps a bound
    # chain takes before it repeats (nucleo rows: +12-14 %)
    ca, cb = local_key("_z_slice_clear", "a.o"), local_key("_z_slice_clear", "b.o")
    gt = Graph(frames={ca: 16, cb: 24}, edges={ca: {"free"}, cb: {"drop"}},
               functions={ca, cb, "free", "drop"}, address_taken={cb},
               locals={ca: "_z_slice_clear", cb: "_z_slice_clear"})
    check("locals: a source-named static in two objects is one node, as before",
          separate_locals(gt) == [] and gt.frames == {"_z_slice_clear": 24}
          and gt.edges == {"_z_slice_clear": {"free", "drop"}}
          and gt.address_taken == {"_z_slice_clear"})
    # a Rust unit's local is one function whether rustc's own object (an
    # archive member) or llc's object from its bitcode holds it
    u = "nros_cpp-3e.nros_cpp.66-cgu.0.rcgu"
    IR_UNITS["/cache/llc/9f.o"] = u
    check("locals: a Rust unit is its own identity, native or llc-compiled",
          object_unit(f"/b/libnros_cpp.a({u}.o)") == u
          and object_unit(f"/cache/members/k/{u}.o") == u
          and object_unit("/cache/llc/9f.o") == u
          and _UNIT_IN_NAME.search(f"{u}.lto.input.bc").group(1) == u)
    check("locals: a C object is its own identity",
          object_unit("/b/libzpico.a(sample.o)") == "/b/libzpico.a(sample.o)"
          and object_unit("/w/d(x)/a.c.o") == "/w/d(x)/a.c.o")
    IR_UNITS.clear()
    # the stack a board's build states, found through cargo's JSON
    with tempfile.TemporaryDirectory() as d:
        Path(d, "a").mkdir(); Path(d, "b").mkdir()
        Path(d, "b", STATED_FILE).write_text(json.dumps({"schema": 1, "stacks": [
            {"role": "OPEN", "root": "~app_task_entry_", "bytes": 16384,
             "knob": "NROS_MEMORY_APP_STACK_BYTES={bytes_kib}"}]}))
        msgs = [json.dumps({"reason": "build-script-executed", "package_id": "p#1",
                            "out_dir": str(Path(d, x))}) for x in ("a", "b")]
        rows, files = stated_by_build(msgs)
        ns = argparse.Namespace(role=[], check_stack=None, stack_knob=None)
        apply_stated(ns, rows)
        check("stated stack: the one file a build script wrote",
              ns.role == ["OPEN=~app_task_entry_"] and ns.check_stack == ["OPEN=16384"]
              and ns.stack_knob == "NROS_MEMORY_APP_STACK_BYTES={bytes_kib}")
        check("stated stack: none written means not stated", stated_by_build(msgs[:1]) == ([], []))
        # Issue 2834 -- a host image is checked against its peak, with no walk.
        Path(d, "msgs.json").write_text("\n".join(msgs) + "\n")
        Path(d, "t.json").write_text(json.dumps(vu))
        mo = argparse.Namespace(table=str(Path(d, "t.json")), target="x86_64-unknown-linux-gnu",
                                image="h@threadx-linux", stated_by_build=str(Path(d, "msgs.json")),
                                margin=None, raise_=False, report=str(Path(d, "r.json")),
                                rmw="zenoh")
        import contextlib, io
        with contextlib.redirect_stderr(io.StringIO()) as err:
            rc = measured_only(mo)
        check("measured-only: a stack below peak + margin fails, naming the knob",
              rc == 1 and "NROS_MEMORY_APP_STACK_BYTES=22528" in err.getvalue()
              and json.loads(Path(d, "r.json").read_text())["roles"]["OPEN"]["floor"] == 22000)
        vu["observed"][0]["peak"] = 10000
        Path(d, "t.json").write_text(json.dumps(vu))
        with contextlib.redirect_stderr(io.StringIO()) as err:
            rc = measured_only(mo)
        check("measured-only: a stack that holds peak + margin passes",
              rc == 0 and "holds the floor 11000 B (measured)" in err.getvalue())
        mo.image = "other@threadx-linux"
        with contextlib.redirect_stderr(io.StringIO()) as err:
            rc = measured_only(mo)
        check("measured-only: an image with no row is not checked, and says so",
              rc == 0 and "not checked" in err.getvalue())
        Path(d, "a", STATED_FILE).write_text("{}")
        check("stated stack: two files are reported, not chosen between",
              len(stated_by_build(msgs)[1]) == 2)
    # Where a cargo build-dir put the target's intermediates: the TARGET out
    # dirs only (a build script for the host is in `<build dir>/<profile>`).
    bmsgs = [json.dumps({"reason": "build-script-executed", "package_id": "p",
                         "out_dir": o}) for o in (
        "/t/nros-class/k/build/nros-minsizerel/build/zpico-sys-1/out",
        "/t/nros-class/k/build/thumbv7m-none-eabi/nros-minsizerel/build/b-2/out",
        "/t/nros-class/k/build/thumbv7m-none-eabi/nros-minsizerel/build/c-3/out")]
    check("intermediates: the target profile dir under cargo's build dir, once",
          build_profile_dirs(bmsgs, "thumbv7m-none-eabi")
          == [Path("/t/nros-class/k/build/thumbv7m-none-eabi/nros-minsizerel")])
    check("intermediates: none for a target nothing was built for",
          build_profile_dirs(bmsgs, "riscv32imc-unknown-none-elf") == [])
    hmsgs = [json.dumps({"reason": "build-script-executed", "package_id": "p",
                         "out_dir": "/t/release/build/a-1/out"})]
    check("intermediates: an untargeted build's profile dir has no triple segment",
          build_profile_dirs(hmsgs, None) == [Path("/t/release")])
    # CFI frames from a linked image
    cfi = ("00000000 0000000c ffffffff CIE\n  Version: 1\n"
           "00000010 00000024 00000000 FDE cie=00000000 pc=000313dc...00031448\n"
           "  DW_CFA_def_cfa_offset: +8\n  DW_CFA_def_cfa_offset: +112\n"
           "  DW_CFA_remember_state:\n  DW_CFA_def_cfa_offset: +8\n"
           "00000038 00000014 00000000 FDE cie=00000000 pc=00000040...00000050\n"
           "00000050 00000018 00000000 FDE cie=00000000 pc=00000060...00000090\n"
           "  DW_CFA_def_cfa_offset: +16\n  DW_CFA_def_cfa_register: reg7\n"
           "00000070 00000018 00000000 FDE cie=00000000 pc=000000a0...000000b0\n"
           "  DW_CFA_def_cfa: reg13 +24\n")
    check("cfi: deepest SP offset; leaf 0; frame pointer untrusted",
          parse_cfi(cfi) == {0x313dc: 112, 0x40: 0, 0x60: None, 0xa0: 24})
    # issue 3058: a frameless function whose object THIS build compiled has no
    # `.su` beside it is named as a compiler-cache drop; a prebuilt object, or
    # one whose `.su` is there, is not.
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        build = Path(d, "build")
        (build / "net").mkdir(parents=True)
        (build / "kernel").mkdir()
        (build / "kernel" / "sched.c.su").write_text("sched.c:1:6:z_sched\t32\tstatic\n")
        lib_net = build / "net" / "libnet.a"
        lib_k = build / "kernel" / "libkernel.a"
        gmap = ("Linker script and memory map\n\n"
                f" .text.net_if_init\n                0x0000000000001000       0x40 {lib_net}(net_if.c.obj)\n"
                "                0x0000000000001000                net_if_init\n"
                f" .text.z_sched   0x0000000000002000       0x20 {lib_k}(sched.c.obj)\n"
                "                0x0000000000002000                z_sched\n"
                "                0x0000000000002010                z_sched_asm_stub\n"
                f" .text.k_mem_map 0x0000000000003000       0x20 {lib_k}(mmu.c.obj)\n"
                "                0x0000000000003000                k_mem_map_phys_bare\n"
                " .text.memcpy    0x0000000000004000       0x10 /opt/tc/libc.a(memcpy.o)\n"
                "                0x0000000000004000                memcpy\n")
        check("map: symbol -> its placing input",
              placed_symbol_files(gmap).get("net_if_init") == f"{lib_net}(net_if.c.obj)"
              and placed_symbol_files(gmap).get("memcpy") == "/opt/tc/libc.a(memcpy.o)")
        gc = Graph()
        # z_sched_asm_stub: frameless, but its object's `.su` IS there (an asm
        # body GCC states no frame for) -- not a cache drop.
        gc.functions |= {"net_if_init", "z_sched", "z_sched_asm_stub", "k_mem_map_phys_bare",
                         "memcpy"}
        load_su(gc, build)
        n = note_cache_dropped_frames(gc, gmap, [str(build)])
        check("cache drop: built here, no .su -> named",
              n == 2 and CACHE_HINTS == {"net_if_init": "net_if.c.obj",
                                         "k_mem_map_phys_bare": "mmu.c.obj"})
        check("cache drop: a .su beside it, or a prebuilt object, is not named",
              "z_sched" not in CACHE_HINTS and "z_sched_asm_stub" not in CACHE_HINTS
              and "memcpy" not in CACHE_HINTS)
        line = cache_hint_problem({"net_if_init", "memcpy"})
        check("cache drop: the refusal names the cause and the object",
              line is not None and line.startswith("1 of them") and "net_if.c.obj" in line
              and "compiler cache" in line and "COMPILER_LAUNCHER" in line)
        check("cache drop: nothing to say for a function it does not explain",
              cache_hint_problem({"memcpy"}) is None)
        try:
            worst_path(gc, "net_if_init", indirect_charge=0, recursion_allowance=0)
        except WalkRefused as e:
            check("cache drop: the walk's refusal carries the cause", "compiler cache" in str(e))
        else:
            check("cache drop: the walk refuses a frameless root", False)
        CACHE_HINTS.clear()

    # Issue 3067: only an object a C or C++ compile produced is blamed on the
    # cache. Assembly, a Rust rlib member and compiler-rt never get a `.su`, so
    # they go to their own line; a compile command naming an object with no
    # source suffix (cc-rs's `<hash>-x.o`) makes it C.
    with tempfile.TemporaryDirectory() as d:
        build = Path(d, "build")
        (build / "arch").mkdir(parents=True)
        (build / "kernel").mkdir()
        (build / "kernel" / "unrelated.c.su").write_text("unrelated.c:1:6:other\t8\tstatic\n")
        lib_a = build / "arch" / "libarch.a"
        rlib = build / "deps" / "libcompiler_builtins-0123.rlib"
        lib_cc = build / "out" / "libshim.a"
        amap = ("Linker script and memory map\n\n"
                f" .text.idle      0x0000000000001000       0x10 {lib_a}(cpu_idle.S.obj)\n"
                "                0x0000000000001000                arch_cpu_idle\n"
                f" .text.init      0x0000000000002000       0x10 {lib_a}(prep_c.c.obj)\n"
                "                0x0000000000002000                z_prep_c\n"
                f" .text.udiv      0x0000000000003000       0x10 {rlib}(compiler_builtins-0123.cgu.07.rcgu.o)\n"
                "                0x0000000000003000                __aeabi_uidiv\n"
                f" .text.udivsi3   0x0000000000004000       0x10 {rlib}(udivsi3.o)\n"
                "                0x0000000000004000                __udivsi3\n"
                f" .text.shim      0x0000000000005000       0x10 {lib_cc}(0a1b2c-shim.o)\n"
                "                0x0000000000005000                shim_open\n")
        ga = Graph()
        ga.functions |= {"arch_cpu_idle", "z_prep_c", "__aeabi_uidiv", "__udivsi3", "shim_open"}
        n = note_cache_dropped_frames(ga, amap, [str(build)])
        check("cache drop: only the .c.obj is hinted, without compile commands",
              n == 1 and CACHE_HINTS == {"z_prep_c": "prep_c.c.obj"})
        check("cache drop: assembly, rlib members and a bare .o are frameless non-C",
              set(FRAMELESS_NON_C) == {"arch_cpu_idle", "__aeabi_uidiv", "__udivsi3",
                                       "shim_open"})
        cc = Path(d, "compile_commands.json")
        cc.write_text(json.dumps([
            {"directory": str(build / "out"), "file": "shim.c",
             "arguments": ["cc", "-c", "shim.c", "-o", "0a1b2c-shim.o"]},
            {"directory": str(build / "arch"), "file": "cpu_idle.S",
             "arguments": ["cc", "-c", "cpu_idle.S", "-o", "cpu_idle.S.obj"]}]))
        objs = c_compile_objects([str(cc), str(Path(d, "absent.json"))])
        check("c objects: a C compile's output counts, an assembler's does not",
              objs == {"0a1b2c-shim.o"})
        n = note_cache_dropped_frames(ga, amap, [str(build)], objs)
        check("cache drop: a compile command makes a suffixless object C",
              n == 2 and set(CACHE_HINTS) == {"z_prep_c", "shim_open"})
        line = non_c_frameless_problem({"arch_cpu_idle", "z_prep_c"})
        check("non-C frameless: its own line, naming the object and the remedy",
              line is not None and line.startswith("1 of them") and "cpu_idle.S.obj" in line
              and "--frame" in line and "compiler cache" not in line)
        check("non-C frameless: nothing to say for a C object",
              non_c_frameless_problem({"z_prep_c"}) is None)
        try:
            worst_path(ga, "arch_cpu_idle", indirect_charge=0, recursion_allowance=0)
        except WalkRefused as e:
            check("non-C frameless: the refusal names it, not the cache",
                  "outside any C/C++ compile" in str(e) and "compiler cache" not in str(e))
        else:
            check("non-C frameless: the walk refuses a frameless root", False)
        CACHE_HINTS.clear()
        FRAMELESS_NON_C.clear()

    # .su parsing
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        Path(d, "x.su").write_text("src/x.c:12:5:_z_open\t48\tstatic\n"
                                   "src/x.c:30:6:helper\t16\tdynamic,bounded\n")
        g6 = Graph()
        load_su(g6, Path(d))
        check(".su frames", g6.frames == {"_z_open": 48, "helper": 16})
        g6.frames["notify.isra"] = 12
        g6.functions.add("notify.isra.0")
        alias_gcc_clones(g6)
        check("GCC clone takes its .su frame", g6.frames.get("notify.isra.0") == 12)
        g6.alias_groups.append({"_z_keyexpr_intmap_make", "_z_declared_keyexpr_intmap_make"})
        g6.frames["_z_keyexpr_intmap_make"] = 8
        alias_gcc_clones(g6)
        check("ICF alias takes the body's frame",
              g6.frames.get("_z_declared_keyexpr_intmap_make") == 8)

    # a cut function counts its own frame, not its callees
    gc = Graph(frames={"root": 10, "panic": 30, "deep": 999}, edges={"root": {"panic"}, "panic": {"deep", "panic"}},
               functions={"root", "panic", "deep"})
    p = worst_path(gc, "root", indirect_charge=None, recursion_allowance=None, cuts=("panic",))
    check("cut is a leaf", p.depth == 40)

    # the floor formula: (static + allowance) * margin, align 8 — an addend, not a max
    check("floor = static + allowance + margin", floor_formula(26232, 2952, 10) == 32104)
    check("no allowance: static + margin", floor_formula(3592, 0, 0) == 3592)
    check("a negative allowance lowers the floor", floor_formula(24312, -12616, 10) == 12872)
    check("the floor never goes below zero", floor_formula(100, -500, 10) == 0)
    good = {"schema": 2, "margin_pct": 10, "drift_rise_pct": 2, "drift_fall_pct": 5, "fallback_rust_main_stack": 32768, "max_frame": 4096,
            "policy": [{"kind": "cut", "match": "panicking", "reason": "diverges"},
                       {"kind": "external", "match": "3mem6memcpy", "reason": "leaf"}],
            "allowance": [{"image": "img", "rmw": "zenoh", "target": "t", "role": "OPEN",
                           "bytes": 2952, "issue": "2402", "reason": "RMW vtable",
                           "measured": {"peak": 29184, "static": 26232, "method": "twin",
                                        "issue": "2360"}},
                          {"image": "c", "rmw": "zenoh", "target": "t", "role": "OPEN",
                           "bytes": -12616, "issue": "2402", "reason": "over-charged",
                           "measured": {"peak": 11696, "static": 24312, "method": "twin",
                                        "issue": "2400"}}]}
    for row in good["allowance"]:
        row["shape"] = {"NROS_ENTITY_MAX_PUBLISHERS": 1, "NROS_EXECUTOR_MAX_NODES": 1}
    check("a valid table passes (a negative allowance included)",
          validate_table(good, {"2360", "2402", "2400"}) == [])
    bad = json.loads(json.dumps(good))
    bad["allowance"][0]["bytes"] = 3000
    check("an allowance off peak - static is refused",
          any("measured.peak - measured.static = 2952" in p for p in validate_table(bad, set())))
    bad = json.loads(json.dumps(good))
    bad["policy"].append({"kind": "frame", "name": "z_malloc", "bytes": 0, "target": "t",
                          "reason": "tail call"})
    check("a hand-typed frame row is refused (phase-557 W9b)",
          any("hand-typed frame" in p and "stack-builtins" in p
              for p in validate_table(bad, set())))
    bad = json.loads(json.dumps(good))
    bad["policy"][0]["reason"] = ""
    check("a policy row with no reason is refused",
          any("no reason" in p for p in validate_table(bad, set())))
    bad = json.loads(json.dumps(good))
    bad["allowance"][0]["issue"] = "99"
    check("an allowance must name an issue",
          any("must name the issue" in p for p in validate_table(bad, set())))
    bad = json.loads(json.dumps(good))
    bad["allowance"].append(dict(bad["allowance"][0]))
    check("a duplicate allowance is refused", any("duplicate" in p for p in validate_table(bad, set())))
    bad = json.loads(json.dumps(good))
    del bad["allowance"][0]["image"]
    check("an allowance needs its image", any("needs `image`" in p for p in validate_table(bad, set())))
    bad = json.loads(json.dumps(good))
    del bad["allowance"][0]["shape"]
    check("an allowance needs its shape",
          any("no [allowance.shape]" in p for p in validate_table(bad, set())))
    bad = json.loads(json.dumps(good))
    bad["allowance"][0]["shape"]["NROS_MAX_WIDGETS"] = 1
    check("a shape row is a known count",
          any("shape.NROS_MAX_WIDGETS" in p for p in validate_table(bad, set())))
    row = good["allowance"][0]
    check("shape: equal counts are no difference",
          shape_differences(row, {"NROS_ENTITY_MAX_PUBLISHERS": 1, "NROS_EXECUTOR_MAX_NODES": 1}) == [])
    check("shape: a count that differs is named",
          shape_differences(row, {"NROS_ENTITY_MAX_PUBLISHERS": 2})
          == ["NROS_ENTITY_MAX_PUBLISHERS measured 1, this image 2"])
    check("shape: a count the build did not state is not compared",
          shape_differences(row, {}) == [])
    import tempfile
    with tempfile.TemporaryDirectory() as td:
        r = Path(td)
        (r / NODE_ROLE_RS).parent.mkdir(parents=True)
        (r / NODE_ROLE_RS).write_text(
            '    pub fn name(self) -> &\'static str {\n        match self {\n'
            '            Role::Talker => "talker",\n            Role::ActionServer => '
            '"action-server",\n        }\n    }\n')
        (r / "packages/boards/nros-board-b1").mkdir(parents=True)
        (r / "packages/boards/nros-board-b1/nros-board.toml").write_text("")
        check("template key: a live template and board pass",
              template_key_problems("w", "action-server/rust/zenoh@b1", r) == [])
        check("template key: a renamed template fails loudly",
              any("template `pub-talker`" in p
                  for p in template_key_problems("w", "pub-talker/rust/zenoh@b1", r)))
        check("template key: a gone board fails loudly",
              any("board `b2`" in p for p in template_key_problems("w", "talker/c/zenoh@b2", r)))
        check("template key: a bringup key is not a template key",
              template_key_problems("w", "nt_node_bringup@b2", r) == [])
    check("allowance lookup is by (image, target, role)",
          find_allowance(good, "img", "t", "OPEN") is not None
          and find_allowance(good, "img", "t", "SPIN") is None
          and find_allowance(good, "other", "t", "OPEN") is None
          and find_allowance(good, None, "t", "OPEN") is None)
    ns = argparse.Namespace(rmw="zenoh", target="other", cut=None, external=None, frame=None,
                            indirect=None, fold_scope=None, recursion_allowance=None, margin=None)
    apply_policy(ns, good)
    check("a target-filtered policy row applies only to its target",
          ns.cut == ["panicking"] and not ns.frame and ns.margin == 10)
    check("an external by substring is carried as a match",
          getattr(ns, "external_match", None) == ["3mem6memcpy"])

    picked = [p.name for p in pick_codegen_bitcode([Path(n) for n in (
        "a.cgu.0.rcgu.bc", "a.cgu.0.rcgu.no-opt.bc", "b.cgu.0.rcgu.bc", "b.cgu.0.rcgu.no-opt.bc",
        "b.cgu.0.rcgu.thin-lto-input.bc", "b.cgu.0.rcgu.thin-lto-after-pm.bc")])]
    check("codegen bitcode: post-opt, or ThinLTO after-pm when present",
          picked == ["a.cgu.0.rcgu.bc", "b.cgu.0.rcgu.thin-lto-after-pm.bc"])
    picked = [p.name for p in pick_codegen_bitcode([Path(n) for n in (
        "dep.x.cgu.0.rcgu.bc", "app.y.cgu.0.rcgu.bc", "app.y.cgu.0.rcgu.no-opt.bc",
        "app.y.cgu.0.rcgu.lto.input.bc", "app.y.cgu.0.rcgu.lto.after-restriction.bc")])]
    check("fat LTO: only the merged post-LTO module", picked == ["app.y.cgu.0.rcgu.bc"])

    # A fat-LTO cross image whose crate name is long: rustc shortens each
    # save-temps name by its own suffix, so the LTO input and the post-LTO
    # module of one unit do not share a stem (names measured, rustc 1.99.0).
    u = ("nano_ros_cpp_ffi_autoware_safety_island_msgs-91644665e4f4f57e."
         "nano_ros_cpp_ffi_autoware_safety_island_msgs.952cf390d6bd9a43-cgu.0.rcgu")
    lto_names = [
        "d5f20b411ab9c6d7-ware_safety_island_msgs-" + u.split("-", 1)[1] + ".lto.input.bc",
        "3e73e3047e77bef2-island_msgs-" + u.split("-", 1)[1] + ".lto.after-restriction.bc",
        "3f39b76f2231556c-utoware_safety_island_msgs-" + u.split("-", 1)[1] + ".no-opt.bc",
        u + ".bc", "dep-b01fc43c64dd6af0.dep.f014826ef5934369-cgu.0.rcgu.bc",
        "dep-b01fc43c64dd6af0.dep.f014826ef5934369-cgu.0.rcgu.no-opt.bc"]
    try:
        picked = [p.name for p in pick_codegen_bitcode([Path(n) for n in lto_names])]
    except ToolMissing:
        picked = None
    check("fat LTO, shortened names: the unit's post-LTO module", picked == [u + ".bc"])
    try:
        pick_codegen_bitcode([Path(n) for n in lto_names if n != u + ".bc"])
        check("fat LTO, no post-LTO module: a ToolMissing, never a FileNotFoundError", False)
    except ToolMissing:
        check("fat LTO, no post-LTO module: a ToolMissing, never a FileNotFoundError", True)
    picked = [p.name for p in pick_codegen_bitcode([Path(n) for n in (
        u + ".bc", "0123456789abcdef-" + u[-40:] + ".thin-lto-after-pm.bc")])]
    check("ThinLTO, shortened after-pm: one module for the unit",
          picked == ["0123456789abcdef-" + u[-40:] + ".thin-lto-after-pm.bc"])
    import tempfile
    with tempfile.TemporaryDirectory() as td:
        sb = Path(td, "0123456789abcdef-" + u[-40:] + ".thin-lto-after-pm.bc")
        sb.write_bytes(b"M")
        kept, left = select_linked_bitcode([sb], {u})
        check("link selection: a shortened module of a linked unit is kept",
              kept == [sb] and left == 0)

    # The tool that reads Rust bitcode is the producer toolchain's, and one of
    # another LLVM major is refused, never run on it.
    with tempfile.TemporaryDirectory() as td:
        bc = Path(td, u + ".bc")
        bc.write_bytes(b"BC\xc0\xde junk 23.1.1-rust-0.0.1-stable junk")
        check("bitcode producer: LLVM major and rustc release",
              bitcode_producer(bc) == (23, "0.0.1"))
        fake = Path(td, "llc")
        g_ = globals()
        saved_tool = g_["llvm_tool"]
        try:
            g_["llvm_tool"] = lambda name, llvm_bin: str(fake)
            for ver, ok in ((22, False), (23, True)):
                fake.write_text(f"#!/bin/sh\necho 'LLVM version {ver}.1.0'\n")
                fake.chmod(0o755)
                _BC_TOOLS.clear()
                try:
                    got = bitcode_tool("llc", [bc], None) == str(fake)
                except ToolMissing:
                    got = False
                check(f"bitcode tool: an LLVM {ver} llc on LLVM 23 bitcode is "
                      f"{'used' if ok else 'refused'}", got == ok)
        finally:
            g_["llvm_tool"] = saved_tool
            _BC_TOOLS.clear()

    # A project's name never moves its walk. The walk is a heuristic on a
    # cyclic graph (issue 2550) and the callee order picks which cycle it
    # cuts; the order is keyed on names, so the project's own name is masked
    # out of it as crate hashes are. This graph (found by search) walks
    # 2,456 / 2,464 / 2,456 B under three names with the mask off.
    def named_graph(n: str) -> Graph:
        p = lambda i: f"__nros_c_component_{n}_node_f{i}"  # noqa: E731
        lab = {"P2": p(2), "P5": p(5)}
        fr = {"fn0": 1024, "fn1": 64, "P2": 64, "fn3": 1024, "fn4": 8, "P5": 256,
              "fn6": 16, "fn7": 8}
        ed = {"fn0": ["P2", "fn4", "fn7"], "fn1": ["P2", "fn3", "fn6"],
              "P2": ["P5", "fn1", "fn4", "fn7"], "fn3": ["P5", "fn1"], "fn4": ["P2"],
              "P5": ["fn1", "fn3", "fn4", "fn6", "fn7"], "fn6": ["P2", "P5", "fn4"],
              "fn7": ["P2", "P5"]}
        g_ = Graph()
        for k, v in fr.items():
            g_.frames[lab.get(k, k)] = v
            g_.functions.add(lab.get(k, k))
        for k, v in ed.items():
            g_.edges[lab.get(k, k)] = {lab.get(c, c) for c in v}
        return g_
    pnames = ("c_after", "sf_talker_c", "a_much_longer_project_name_c")
    saved_tokens = list(NAME_TOKENS)
    try:
        walks = []
        for n in pnames:
            NAME_TOKENS[:] = [n]
            walks.append(walk_deepest(named_graph(n), "fn0", indirect_charge=0,
                                      recursion_allowance=0).depth)
        check("project name: the same walk under three names", len(set(walks)) == 1)
        NAME_TOKENS[:] = []
        raw = [walk_deepest(named_graph(n), "fn0", indirect_charge=0,
                            recursion_allowance=0).depth for n in pnames]
        check("project name: without the mask the names walk differently (control)",
              len(set(raw)) > 1)
        NAME_TOKENS[:] = ["c_after"]
        check("project name: masked at identifier boundaries, with a v0 length prefix",
              _mask_names("_RNvCs_12c_after_node3run") == "_RNvCs_<P>_node3run"
              and _mask_names("__nros_c_component_c_after_node_configure")
              == "__nros_c_component_<P>_node_configure"
              and _mask_names("xc_after_y") == "xc_after_y"
              and _mask_names("c_afterwards") == "c_afterwards")
        check("project name: masked in a rewritten v0 name too",
              _mask_names(_canon_v0("_RNvCs_12c_after_node3run") or "")
              == "_RNvC.<P>_node.3run")
    finally:
        NAME_TOKENS[:] = saved_tokens

    # A checkout's path never moves the walk. A v0 back-reference is a byte
    # offset into the symbol, so it moves when a crate hash before its target
    # changes length: the mps2 talker's `register_node_borrowed` from two
    # worktrees of one commit, which walked 99,340 and 96,368 B.
    pair = ("_RINvNtCsl4dmM6lKs9K_4nros12node_runtime22register_node_borrowedNtCs5hreD4wjrN_"
            "15qemu_bsp_talker6TalkerKj1_Kj0_KB1H_KB1H_KB1H_KB1H_EB11_",
            "_RINvNtCsfFtu4cLSiR0_4nros12node_runtime22register_node_borrowedNtCs4GEpushUMqS_"
            "15qemu_bsp_talker6TalkerKj1_Kj0_KB1I_KB1I_KB1I_KB1I_EB11_")
    check("checkout path: back-references inlined, so two checkouts key alike",
          _canon_v0(pair[0]) is not None and _canon_v0(pair[0]) == _canon_v0(pair[1]))
    check("checkout path: the hash strip alone keys them apart (control)",
          _CRATE_HASH.sub("Cs_", pair[0]) != _CRATE_HASH.sub("Cs_", pair[1]))
    check("checkout path: a back-reference is inlined as what it points at",
          _canon_v0(pair[0]) == "_RINvNtC.4nros.12node_runtime.22register_node_borrowedNtC"
          ".15qemu_bsp_talker.6TalkerKj1_Kj0_Kj0_Kj0_Kj0_Kj0_E")
    check("checkout path: a 0-length identifier is one digit (closures)",
          _canon_v0("_RNCNvCs8ioAChcKxDz_4core1fs1_00B5_") is not None)
    # Two copies of one generic, numbered `.276`/`.278` in one checkout and the
    # other way round in the next: the callee order follows their frames.
    def copies(swap: bool) -> Graph:
        g_ = Graph()
        n = ("_RNvCsAbCd1234_3foo3bar.276", "_RNvCsZyXw98765_3foo3bar.278")
        small, big = (n[1], n[0]) if swap else n
        g_.frames.update({"r": 8, small: 16, big: 32})
        g_.functions.update(g_.frames)
        g_.edges["r"] = {small, big}
        return g_
    def frames_in_order(g_: Graph, with_shape: bool) -> list:
        k = _order_key(0, g_ if with_shape else None)
        return [g_.frames[c] for c in sorted(g_.edges["r"], key=k)]
    check("checkout path: copies alike once canonical are ordered by what they are",
          frames_in_order(copies(False), True) == frames_in_order(copies(True), True))
    check("checkout path: ordered by raw name they swap (control)",
          frames_in_order(copies(False), False) != frames_in_order(copies(True), False))
    check("checkout path: a name the parser cannot read falls back, never guesses",
          _canon_v0("_RZ") is None and _canon_v0("_ZN3foo3barE") is None)

    # phase-557 W8, rule of issue 2400 Ruling (C): only a rise of more than
    # drift_rise_pct over the recorded max fails; a smaller rise and any fall
    # are notes; equal is OK.
    drow = {"image": "t/rust/zenoh@b", "role": "OPEN", "static": 100000}
    for walk, want in ((100000, "ok"), (101000, "note"), (102000, "note"), (102001, "fail"),
                       (103000, "fail"), (99000, "note"), (90000, "note")):
        kind, _ = static_drift(drow, walk, 2)
        check(f"static drift: walk {walk} B against 100000 B is {want}", kind == want)
    check("static drift: the tolerance is the argument, never a literal",
          static_drift(drow, 101000, 0)[0] == "fail"
          and static_drift(drow, 103000, 5)[0] == "note")
    _, dl = static_drift(drow, 103000, 2)
    check("static drift: a failure names the row and the re-measure commands",
          "t/rust/zenoh@b OPEN" in dl[0] and any("--sync-json" in x for x in dl)
          and any("--validate-table" in x for x in dl))
    # Issue 2783: an upper-bound row is sized from its peak, so a rise is a
    # note, and only a walk below the peak fails.
    urow = dict(drow, peak=30000, upper_bound="a -> b (type)")
    check("static drift: an upper-bound row's rise sizes nothing, a note",
          static_drift(urow, 157600, 2)[0] == "note")
    check("static drift: an upper-bound row still fails a walk below its peak",
          static_drift(urow, 29999, 2)[0] == "fail")
    check("static drift: a row without `upper_bound` still fails the same rise",
          static_drift(dict(drow, peak=30000), 157600, 2)[0] == "fail")
    # The recorded max is max(static, walk_floor): the tolerance is over it.
    wrow = dict(drow, walk_floor=101000)
    check("static drift: a rise within walk_floor + tolerance is a note naming both numbers",
          static_drift(wrow, 103020, 2)[0] == "note"
          and "101000" in static_drift(wrow, 103020, 2)[1][0])
    check("static drift: a rise past walk_floor + tolerance fails",
          static_drift(wrow, 103021, 2)[0] == "fail")
    # Issue 3028: with a fall band, a fall beyond it is work, never a failure;
    # a fall within it is still a note; without one, every fall is a note.
    for walk, want in ((96000, "note"), (95000, "note"), (94999, "work"), (60000, "work")):
        check(f"static drift: with a 5 % fall band, walk {walk} B against 100000 B is {want}",
              static_drift(drow, walk, 2, 5)[0] == want)
    check("static drift: without a fall band, a deep fall is still a note",
          static_drift(drow, 60000, 2)[0] == "note")
    check("static drift: the fall band is under `static`, so a walk_floor above it is no work",
          static_drift(dict(drow, walk_floor=110000), 96000, 2, 5)[0] == "note")
    check("static drift: fall work counts the gap to the recorded max, walk_floor included",
          "20000 B" in static_drift(dict(drow, walk_floor=110000), 90000, 2, 5)[1][0])
    _, fl = static_drift(drow, 90000, 2, 5)
    check("static drift: fall work names the row, the gap and the re-measure commands",
          "t/rust/zenoh@b OPEN" in fl[0] and "10000 B" in fl[0]
          and any("--sync-json" in x for x in fl))
    check("static drift: an upper-bound row's fall is work too",
          static_drift(urow, 90000, 2, 5)[0] == "work")
    check("static drift: the table must state drift_fall_pct, wider than drift_rise_pct",
          any("drift_fall_pct" in p_ for p_ in validate_table(
              {"schema": 2, "margin_pct": 10, "drift_rise_pct": 2}, set()))
          and any("wider" in p_ for p_ in validate_table(
              {"schema": 2, "margin_pct": 10, "drift_rise_pct": 2, "drift_fall_pct": 2}, set())))
    check("static drift: the table must state drift_rise_pct",
          any("drift_rise_pct" in p_ for p_ in validate_table(
              {"schema": 2, "margin_pct": 10}, set())))

    # The rustup llvm-tools ship no llvm-cxxfilt: c++filt stands in, and with
    # neither the demangler is a ToolMissing, never a bare exit.
    g_ = globals()
    saved = (g_["llvm_tool"], shutil.which)
    try:
        def no_llvm(name, llvm_bin):
            raise ToolMissing(f"no `{name}`")
        g_["llvm_tool"] = no_llvm
        shutil.which = lambda n: "/bin/c++filt" if n == "c++filt" else None
        check("demangler: c++filt when no llvm-cxxfilt", cxx_demangler(None, None) == "/bin/c++filt")
        check("demangler: --cxxfilt wins", cxx_demangler("/x/arm-none-eabi-c++filt", None)
              == "/x/arm-none-eabi-c++filt")
        shutil.which = lambda n: None
        try:
            cxx_demangler(None, None)
            check("demangler: none present is ToolMissing", False)
        except ToolMissing:
            check("demangler: none present is ToolMissing", True)
    finally:
        g_["llvm_tool"], shutil.which = saved

    # ruling (A): a CHECK whose walk cannot run degrades to a warning for an
    # unmeasured image, and still fails for a measured one.
    import tempfile, io, contextlib
    with tempfile.TemporaryDirectory() as td:
        table = Path(td, "t.json")
        table.write_text(json.dumps({"allowance": [{"image": "m@b", "target": "t",
                                                    "role": "OPEN", "bytes": 0,
                                                    "issue": "0000"}]}))
        saved_run, saved_argv = g_["run"], sys.argv
        try:
            def tool_gone(args):
                raise ToolMissing("nros-stack-floor: no `llvm-cxxfilt`")
            g_["run"] = tool_gone

            def gate(image):
                sys.argv = ["x", "--table", str(table), "--rmw", "zenoh", "--target", "t",
                            "--image", image, "--role", "OPEN=r", "--check-stack",
                            "OPEN=4096", "--link-map", "m.map"]
                with contextlib.redirect_stderr(io.StringIO()):
                    try:
                        return main()
                    except SystemExit:
                        return "exit"
            measured_row = find_allowance(load_table(table), "m@b", "t", "OPEN") is not None
            check("missing tool: unmeasured image warns, rc 0", gate("u@b") == 0)
            check("missing tool: the test table's row is found", measured_row)
            check("missing tool: measured image still fails", gate("m@b") == "exit")

            # A module this Python lacks (stock 3.10 has no tomllib) is a
            # missing tool by another name: the same two arms.
            def import_gone(args):
                raise ModuleNotFoundError("No module named 'tomllib'", name="tomllib")
            g_["run"] = import_gone
            check("missing module: unmeasured image warns, rc 0", gate("u@b") == 0)
            check("missing module: measured image still fails", gate("m@b") == "exit")
        finally:
            g_["run"], sys.argv = saved_run, saved_argv
        # a refused WALK (the fold's or a role's) degrades the same way: the
        # fold's refusal once returned 1 before the unmeasured guard ran
        doc_ = load_table(table)
        ns = lambda image, chk: argparse.Namespace(image=image, target="t", check_stack=chk)
        with contextlib.redirect_stderr(io.StringIO()):
            check("refused walk: unmeasured image under CHECK warns, rc 0",
                  refused(ns("u@b", ["OPEN=4096"]), doc_, ["x"]) == 0)
            check("refused walk: measured image under CHECK fails",
                  refused(ns("m@b", ["OPEN=4096"]), doc_, ["x"]) == 1)
            check("refused walk: no CHECK still fails",
                  refused(ns("u@b", []), doc_, ["x"]) == 1)

    # --report: what the twin lane reads. Every role's numbers except the
    # path, the stated stacks, and the refusals; a refused walk still writes.
    import tempfile as _tf3
    with _tf3.TemporaryDirectory() as td:
        rp = Path(td, "sub", "report.json")
        ns = argparse.Namespace(image="k@b", target="t", rmw="zenoh")
        write_report(str(rp), ns, {"OPEN": {"floor": 13064, "depth": 16112, "allowance": -4236,
                                            "measured": True, "path": ["main"]}},
                     {"OPEN": 16384}, [])
        r = json.loads(rp.read_text())
        check("report: role numbers, no path",
              r["roles"]["OPEN"] == {"floor": 13064, "depth": 16112, "allowance": -4236,
                                     "measured": True})
        check("report: image, stacks, schema",
              (r["image"], r["stacks"], r["schema"]) == ("k@b", {"OPEN": 16384}, 1))
        write_report(str(rp), ns, {}, {}, ["OPEN: no frame"])
        check("report: a refused walk writes its refusal",
              json.loads(rp.read_text())["refused"] == ["OPEN: no frame"])

    # Frames behind a symlinked directory are read: a build dir's `cargo` is
    # a symlink into the shared cargo root, where every build script's C
    # writes its `.su`. A link back up the tree is walked once.
    import tempfile as _tf2
    with _tf2.TemporaryDirectory() as td:
        shared = Path(td, "shared", "out")
        shared.mkdir(parents=True)
        (shared / "x-zpico.su").write_text("zpico.c:10:9:zpico_graph_entry_at\t48\tstatic\n")
        build = Path(td, "build")
        build.mkdir()
        (build / "app.su").write_text("app.c:1:5:app_main\t16\tstatic\n")
        (build / "cargo").symlink_to(Path(td, "shared"), target_is_directory=True)
        (build / "loop").symlink_to(build, target_is_directory=True)
        g5 = Graph()
        load_su(g5, build)
        check("su: a frame behind a symlinked dir is read",
              g5.frames.get("zpico_graph_entry_at") == 48)
        check("su: the build dir's own frame is read", g5.frames.get("app_main") == 16)
        check("su: a link back up the tree is walked once",
              len([f for f in frame_files(build) if f.name == "app.su"]) == 1)

    for f in fails:
        print(f"FAIL: {f}", file=sys.stderr)
    # Every refusal of c_ir_texts has the success return's shape (texts,
    # uncovered, note), so `run()`'s unpack takes the stated fallback (every
    # C site keeps every function C can hold) instead of a traceback. The
    # book's installed journey has no clang, which is the first refusal.
    import tempfile
    real_which = shutil.which
    try:
        with tempfile.TemporaryDirectory() as td:
            tdp = Path(td)
            empty = tdp / "compile_commands.json"
            empty.write_text("[]")
            cases = (
                ("no clang", lambda _n: None, [str(empty)], "no clang on PATH"),
                ("unreadable compile_commands", lambda _n: "/bin/true",
                 [str(tdp / "missing.json")], "missing.json"),
                ("no linked object", lambda _n: "/bin/true", [str(empty)],
                 "no compile command produced an object the link used"),
            )
            for label, which, ccs, why in cases:
                shutil.which = which
                r = c_ir_texts(ccs, set(), "thumbv7m-none-eabi", tdp, "llvm-dis",
                               "llvm-readobj")
                check(f"c_ir_texts refusal keeps its shape ({label})",
                      isinstance(r, tuple) and len(r) == 3 and r[0] is None
                      and r[1] == set() and why in r[2])
    finally:
        shutil.which = real_which

    # phase-583 W4 -- the image-key grammar.
    check("key: a template key is the template shape",
          parse_image_key("talker/rust/zenoh@nucleo-f767zi-zephyr")[0] == "template")
    check("key: a bringup key is the bringup shape",
          parse_image_key("fc_bringup@mps2-an385")[0] == "bringup")
    check("key: one slash is a program key",
          parse_image_key("two_programs/prog-b@linux")
          == ("program", {"entry": "two_programs", "exe": "prog-b", "board": "linux"}))
    check("key: a key of none of the three shapes parses as nothing",
          parse_image_key("a/b/c/d@x") is None and parse_image_key("no_board") is None)
    check("key: a program's report is its program's",
          report_path(Path("/b/nros/stack-floor"), "e/p@x")
          == Path("/b/nros/stack-floor/p/report.json"))
    check("key: every other key keeps the directory's one report, on either road",
          report_path(Path("/b/nros/stack-floor"), "t/rust/zenoh@x")
          == Path("/b/nros/stack-floor/report.json")
          and report_path(Path("/t/nros-stack-floor"), "br@x")
          == Path("/t/nros-stack-floor/report.json"))
    check("key: an unparseable key is refused by the table",
          any("is no template key" in p for p in image_key_problems("w", "a/b/c/d@x")))
    check("key: a program key is a row drift re-walks",
          image_key_problems("w", "e/p@x") == [])
    # Today's table keys parse, each as the shape it already was.
    _keys = re.findall(r'^image = "([^"]+)"',
                       (CHECKOUT / "config" / "stack-floors.toml").read_text(), re.M)
    check("key: every key in config/stack-floors.toml parses, none as a program",
          bool(_keys) and all((parse_image_key(k) or ("?",))[0] in ("template", "bringup")
                              for k in _keys))
    print(f"nros-stack-floor self-test: {len(ran)} checks, {len(fails)} failed")
    return 1 if fails else 0


def site_reasons_cached() -> dict[str, list[str]]:
    if "reasons" not in _W7F:
        _W7F["reasons"] = site_channels.site_reasons(_W7F["rust"], _W7F["c"], level=2)
    return _W7F["reasons"]


def w7f_checkpoint(g: Graph, root: str, heuristic: int, out: Path) -> None:
    """Checkpoint 2: the reachable SCC and the exact search's cost, on
    today's bound graph and on the graph with every RESOLVED site bound to
    its channel's set. A caller with any unresolved site keeps today's
    edges, so the second graph is never looser than the first."""
    pre = _W7F["pre"]
    sets = site_channels.resolved_sets(_W7F["rust"], _W7F["c"], level=2)
    new = {k: set(v) for k, v in g.edges.items()}
    rebound = 0
    for caller, sites in sets.items():
        if caller not in g.edges or any(x is None for x in sites):
            continue
        new[caller] = set(pre.get(caller, set())).union(*sites)
        rebound += 1
    budget, seconds = 10**7, 120.0
    # Issue 2658: the floor the walk would state on the re-bound graph (the
    # same 8-order heuristic), not only the SCC.
    import copy
    g2 = copy.copy(g)
    g2.edges = new
    try:
        rebound_depth: int | None = walk_deepest(g2, root, **_W7F.get("walk_kw", {})).depth
    except WalkRefused:
        rebound_depth = None
    # Issue 2658: what the re-bound walk's deepest path is made of: each hop
    # that is not a direct edge is an indirect site the binding kept.
    hops: list[dict] = []
    try:
        chain = walk_deepest(g2, root, **_W7F.get("walk_kw", {})).chain
    except WalkRefused:
        chain = []
    reasons = site_reasons_cached()
    for a_, b_ in zip(chain, chain[1:]):
        if b_ in pre.get(a_, set()):
            continue
        hops.append({"from": a_, "to": b_, "frame": g.frames.get(b_, 0),
                     "why": sorted(set(r for r in reasons.get(a_, ["no IR site (machine)"])
                                       if not r.startswith("resolved")))})
    res = {"root": root, "heuristic_depth": heuristic, "rebound_heuristic_depth": rebound_depth,
           "path_len": len(chain), "indirect_hops": hops,
           "callers_rebound": rebound,
           "callers_with_sites": len(sets),
           "before": exact_walk.deepest_simple(g.edges, g.frames, root, budget, seconds),
           "after": exact_walk.deepest_simple(new, g.frames, root, budget, seconds)}
    out.parent.mkdir(parents=True, exist_ok=True)
    with out.open("a") as fh:
        fh.write(json.dumps(res) + "\n")
    print(f"nros-stack-floor: W7f checkpoint 2 from `{root}`: walk {heuristic} -> {rebound_depth}; "
          f"SCC {res['before']['largest_scc']} -> "
          f"{res['after']['largest_scc']}; exact search {res['before']['expansions']} -> "
          f"{res['after']['expansions']} expansions "
          f"({'done' if res['after']['finished'] else 'budget out'}), written to {out}",
          file=sys.stderr)


def classify_sites(ir_dir: Path, level: int) -> int:
    """`--classify-sites`: the W7f trusted-share report for one dumped image."""
    rust = [p.read_text() for p in sorted(ir_dir.glob("rust-*.ll"))]
    c = [p.read_text() for p in sorted(ir_dir.glob("c-*.ll"))]
    if not rust and not c:
        print(f"nros-stack-floor: {ir_dir} holds no rust-*.ll or c-*.ll (dump them with "
              "NROS_STACK_DUMP_IR during a bind build)", file=sys.stderr)
        return 2
    out = site_channels.classify(rust, c, level=level)
    cs, rs = out["c"], out["rust"]

    def pct(a: int, b: int) -> str:
        return f"{a}/{b} ({100 * a / b:.1f} %)" if b else "no sites"

    print(f"{ir_dir}: {len(rust)} Rust and {len(c)} C module(s), W7f.{level} rules")
    print(f"  C sites trusted:                   {pct(cs['trusted'], cs['sites'])}")
    print(f"  Rust sites trusted (not a vtable): {pct(rs['trusted'], rs['sites'])}; "
          f"{rs['vtable']} at a vtable slot (bound by W7)")
    print(f"  a trusted site's targets: median {out['median']}, max {out['max']}")
    print("  misses:")
    for k, v in sorted(out["misses"].items(), key=lambda kv: -kv[1]):
        print(f"    {v:5d}  {k}")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("inputs", nargs="*",
                    help="archives (.a) / objects (.o) carrying .stack_sizes, or bitcode "
                         "(.bc) / rlibs with .llvmbc, which llc compiles with fixed flags")
    ap.add_argument("--bitcode-dir", action="append",
                    help="a `-C save-temps` deps dir; each codegen unit's optimised module")
    ap.add_argument("--llc-cache", help="llc output cache, keyed by llc + flags + bitcode "
                    "(default ~/.cache/nros-stack-floor)")
    ap.add_argument("--role", action="append", default=[],
                    help="ROLE=root[,root...]; the floor is the deepest root")
    ap.add_argument("--su", action="append", help="a .su file or a dir searched for *.su")
    ap.add_argument("--cfi-elf", help="the LINKED image: a function no input states a frame "
                    "for (a prebuilt library's, newlib's) takes it from the image's "
                    ".debug_frame, when its CFA stays on SP")
    ap.add_argument("--cc-fragments", action="append", metavar="CARGO_TARGET_DIR",
                    help="a cargo target directory whose build scripts compiled image C "
                    "through nros_cc_flags::compile_commands (issue 2658): each such compile's "
                    "compile_commands.json is read like --compile-commands, entry by entry "
                    "for the object bytes this link used")
    ap.add_argument("--compile-commands", action="append",
                    help="a compile_commands.json for the image's C (issue 2516): under "
                    "`--indirect bind` each linked C TU is compiled again by clang to IR, for "
                    "its call-site types. A missing file is skipped")
    ap.add_argument("--link-map", help="a GNU ld `-Wl,-Map` file (its LOAD lines) or an LLD "
                    "`-Map` file (its input sections; C objects only, Rust comes from "
                    "--bitcode-dir): walk the inputs it names (added to any positional inputs)")
    ap.add_argument("--link-dir", action="append",
                    help="the linker's working directory, which relative LOAD paths are under; "
                    "repeat for candidates (default: the map's directory)")
    ap.add_argument("--sched-tasks", metavar="PLAN_JSON",
                    help="the entry's nros_priority_plan.json (issue 2784): one role per sched "
                    "task, rooted at --task-root and checked against the task's stack_bytes, "
                    "else --task-stack")
    ap.add_argument("--task-root", help="the board's sched-task trampoline (a symbol, or ~text)")
    ap.add_argument("--task-stack", type=int,
                    help="the board's default sched-task stack, in bytes")
    ap.add_argument("--task-knob", help="what raises the board's default task stack "
                    "(`{bytes}` / `{kb}` as --stack-knob)")
    ap.add_argument("--role-knob", action="append",
                    help="ROLE=<text>: what raises that role's stack, when it is not "
                    "--stack-knob (`{bytes}` / `{kb}` as --stack-knob)")
    ap.add_argument("--role-thread", action="append",
                    help="ROLE=<name>: the thread that runs that role, as the RTOS names it "
                    "(Zephyr: the K_THREAD_DEFINE id). Recorded in the report, so the twin lane "
                    "reads that thread's stack peak (issue 2963); OPEN with none is `main`")
    ap.add_argument("--check-stack", action="append",
                    help="ROLE=<bytes>: the stated stack to CHECK (a measured image whose floor "
                    "exceeds it fails; an unmeasured one warns)")
    ap.add_argument("--intermediates-from-build", action="store_true",
                    help="with --stated-by-build or --cargo-messages, and --target: the link dirs, .su dir and "
                    "bitcode dir are <build dir>/<target>/<profile>/{deps,build}, found from "
                    "the out_dir cargo reported for each build script (cargo's build-dir may "
                    "be anywhere)")
    ap.add_argument("--untargeted", action="store_true",
                    help="with --intermediates-from-build: the cargo command named no --target, "
                    "so its intermediates are <build dir>/<profile> with no triple segment")
    ap.add_argument("--cargo-messages", metavar="CARGO_JSON",
                    help="cargo's --message-format=json output for an image whose stack nothing "
                    "states (a library a placer built): read only for --intermediates-from-build")
    ap.add_argument("--stated-by-build", metavar="CARGO_JSON",
                    help="cargo's --message-format=json output for the image: the roles, stated "
                    "stacks and knob come from the nros-stack-stated.json one of its build "
                    "scripts wrote; none means the board states no stack (not checked)")
    ap.add_argument("--measured-only", action="store_true",
                    help="a host image (no walk): check each stack --stated-by-build names "
                    "against its [[observed]] peak plus the margin; a role with no row is "
                    "not checked")
    ap.add_argument("--raise", dest="raise_", action="store_true",
                    help="the image opted in to a raise: a MEASURED role whose floor is above "
                    "its stack is not a failure but a raise, recorded in --report for the "
                    "driver to rebuild with (the knob must read NAME={kb} or NAME={bytes})")
    ap.add_argument("--stack-knob", help="what the user sets to raise the stack, for the "
                    "message; `{bytes}` / `{kb}` stand for the floor in the knob's unit")
    ap.add_argument("--sysroot", action="store_true",
                    help="also walk the target's core / alloc / compiler_builtins rlibs "
                    "from the pinned toolchain's sysroot (needs --target)")
    ap.add_argument("--indirect", help="`fold` or `allowance:<bytes>`; default refuses")
    ap.add_argument("--recursion-allowance", type=int)
    ap.add_argument("--external", action="append",
                    help="a callee with no definition in the inputs accepted as a 0-byte leaf")
    ap.add_argument("--frame", action="append",
                    help="NAME=BYTES: a frame no input states (hand assembly, a C wrapper "
                         "built without -fstack-usage), read off its prologue by the caller. "
                         "Refused if an input states one")
    ap.add_argument("--fold-scope", action="append",
                    help="a substring; under --indirect fold only address-taken functions "
                         "matching one are charged at an indirect site (a static walk cannot "
                         "tie a dyn call to its trait's vtable, and exported entry points are "
                         "address-taken too). Default: every address-taken function")
    ap.add_argument("--cut", action="append",
                    help="a substring; a matching function is a LEAF (its frame counts, its "
                         "callees are not followed). For diverging paths such as the panic "
                         "machinery, stated by the caller, never implied")
    ap.add_argument("--margin", type=int, default=None,
                    help="percent added to the path (default: the table's margin_pct, else 0)")
    ap.add_argument("--llvm-bin", help="directory holding llvm-readobj / llvm-objdump")
    ap.add_argument("--shape", action="append",
                    help="KNOB=<count>: an entity count the image was built with; a measured "
                    "image whose counts differ from its row's [allowance.shape] is warned")
    ap.add_argument("--cxxfilt", help="an Itanium demangler (default: llvm-cxxfilt, "
                    "then c++filt)")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--report", help="also write what this run measured, per role, as JSON "
                    "to this file (the twin lane reads it), refused walks included")
    ap.add_argument("--emit-defines", action="store_true")
    ap.add_argument("--table", help="config/stack-floors.toml: the walk policy for --rmw / "
                    "--target, the margin, and the measured allowance added to each role")
    ap.add_argument("--rmw", help="the image's RMW backend (selects policy and allowance)")
    ap.add_argument("--target", help="the image's target triple (selects policy and allowance)")
    ap.add_argument("--image", help="the image's shape id (selects its measured allowance; "
                    "an image with no row is unmeasured, reported and never enforced)")
    ap.add_argument("--builtins", help="config/stack-builtins.json: measured frames of toolchain "
                    "archives, by code key (default: the one beside --table)")
    ap.add_argument("--measure-builtins", metavar="ARCHIVE",
                    help="measure every function of a toolchain archive (libgcc.a, ...) and "
                         "write its row into --into (the `just stack-builtins` recipe)")
    ap.add_argument("--into", metavar="TABLE", help="with --measure-builtins: the table to "
                    "write (config/stack-builtins.toml); its .json twin is rewritten too")
    ap.add_argument("--label", help="with --measure-builtins: the archive's path under the SDK "
                    "store, when the copy measured is not the store's (an extracted release)")
    ap.add_argument("--toolchain", help="with --measure-builtins: the toolchain that shipped "
                    "the archive, as its compiler's `--version` first line")
    ap.add_argument("--validate-table", metavar="TABLE",
                    help="offline: every reason, allowance issue and floor formula holds")
    ap.add_argument("--sync-json", metavar="TABLE",
                    help="write TABLE's .json twin, the file builds read")
    ap.add_argument("--name-token", action="append", default=[],
                    help="the project's own name (repeat): masked out of the walk's callee "
                         "order, so a project's name never moves its walk")
    ap.add_argument("--classify-sites", metavar="IR_DIR",
                    help="phase-557 W7f: classify every indirect call site of the IR a bind "
                         "wrote to IR_DIR (NROS_STACK_DUMP_IR=IR_DIR during the build): the "
                         "share bound through a trusted channel, and where the rest go")
    ap.add_argument("--level", type=int, default=0,
                    help="with --classify-sites: the W7f stage's rules (0: W7f.0; 1: W7f.1, "
                         "nested constant initializers, a zero memset as a null write and "
                         "the closed-world guards; 2: W7f.2, a coerced whole-T copy through "
                         "a by-value argument or a return)")
    ap.add_argument("--board-floor", metavar="BOARD",
                    help="print, as JSON, the main stack an unmeasured Rust Zephyr image on "
                         "BOARD is held to (read from --table, the JSON twin by default)")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()
    NAME_TOKENS[:] = [t for t in args.name_token if t]
    if args.self_test:
        return self_test()
    if args.classify_sites:
        return classify_sites(Path(args.classify_sites), args.level)
    if args.sync_json:
        toml_path = Path(args.sync_json)
        json_twin(toml_path).write_text(render_json_twin(load_toml(toml_path)), encoding="utf-8")
        print(f"wrote {json_twin(toml_path)}")
        return 0
    if args.board_floor is not None:
        table = Path(args.table) if args.table else Path(__file__).resolve().parent.parent \
            / "config" / "stack-floors.json"
        print(json.dumps(board_floor(load_table(table), args.board_floor, args.image or None)))
        return 0
    if args.measure_builtins:
        return measure_builtins(args)
    if args.validate_table:
        # The negative control runs on the normal path: a broken formula or
        # validator must not be able to pass the table.
        if self_test() != 0:
            return 1
        # ...and the twin lane's, which reads this table and this walker's
        # report: it runs where Renode is, so its controls run here.
        if twin_self_test() != 0:
            return 1
        root = Path(args.validate_table).resolve().parent
        while root != root.parent and not (root / "docs" / "issues").is_dir():
            root = root.parent
        ids = {p.name[:4] for p in (root / "docs" / "issues").glob("[0-9][0-9][0-9][0-9]-*.md")}
        ids |= {p.name[:4] for p in (root / "docs" / "issues" / "archived").glob("[0-9][0-9][0-9][0-9]-*.md")}
        toml_path = Path(args.validate_table)
        doc = load_toml(toml_path)
        problems = validate_table(doc, ids, root) + twin_problems(toml_path, doc)
        bt = toml_path.with_name("stack-builtins.toml")
        if bt.is_file():
            bdoc = load_toml(bt)
            problems += [f"{bt.name}: {p}" for p in stack_builtins.validate(bdoc, sdk_store())]
            problems += twin_problems(bt, bdoc)
        for p in problems:
            print(f"  - {p}", file=sys.stderr)
        print(f"{args.validate_table}: {len(problems)} problem(s)")
        return 1 if problems else 0
    if args.measured_only:
        return measured_only(args)
    if args.table and not (args.rmw and args.target):
        ap.error("--table needs --rmw and --target (they select the policy and allowance)")
    if not (args.inputs or args.link_map) or not (args.role or args.stated_by_build):
        ap.error("need INPUT(s) and at least one --role (or --stated-by-build)")
    if not args.check_stack:
        return run(args)
    try:
        try:
            return run(args)
        except ImportError as e:
            # A module this Python lacks is the same as a missing tool: the
            # walk could not run. It is never a traceback that fails the build.
            raise SystemExit(f"nros-stack-floor: this Python ({sys.version.split()[0]}) "
                             f"cannot run the walk: {e}")
    except SystemExit as e:
        # ruling (A): a CHECK of an UNMEASURED image never refuses, whether
        # the walk refused or could not run at all (a missing tool, an input
        # the build did not produce). A measured image keeps the failure.
        if not isinstance(e.code, str) or checked_image_measured(args):
            raise
        print(e.code, file=sys.stderr)
        print("nros-stack-floor: WARNING: the floor of an UNMEASURED image could not be "
              "computed; not enforced", file=sys.stderr)
        return 0


def sdk_store() -> Path:
    """RFC-0103 D6: the store root is `$NROS_HOME`, else `~/.nros`."""
    return Path(os.environ.get("NROS_HOME") or Path.home() / ".nros") / "sdk"


def measure_builtins(args: argparse.Namespace) -> int:
    """`just stack-builtins <archive>`: measure every function the archive
    defines and write its row (replacing a row for the same hash)."""
    if not args.into:
        raise SystemExit("nros-stack-floor: --measure-builtins needs --into TABLE")
    archive = Path(args.measure_builtins).resolve()
    if not archive.is_file():
        raise SystemExit(f"nros-stack-floor: no archive at {archive}")
    result = stack_builtins.measure_archive(
        archive, llvm_tool("llvm-objdump", args.llvm_bin), llvm_tool("llvm-nm", args.llvm_bin),
        llvm_tool("llvm-ar", args.llvm_bin))
    store = sdk_store().resolve()
    if args.label:
        label = args.label
    elif archive.is_relative_to(store):
        label = str(archive.relative_to(store))
    else:
        raise SystemExit(f"nros-stack-floor: {archive} is outside the SDK store ({store}); name "
                         "where the store keeps it with --label <path under the store>")
    sha = stack_builtins.archive_code_key(archive)
    toolchain = args.toolchain or label.split("/lib/")[0]
    import datetime
    row = stack_builtins.render_row(label, sha, toolchain,
                                    datetime.date.today().isoformat(), result,
                                    stack_builtins.archive_arch(archive))
    into = Path(args.into)
    text = into.read_text(encoding="utf-8") if into.is_file() else ""
    text = stack_builtins.replace_row(text, sha, row)
    into.write_text(text, encoding="utf-8")
    json_twin(into).write_text(render_json_twin(load_toml(into)), encoding="utf-8")
    got = sum(1 for r in result.values() if "bytes" in r)
    print(f"{into}: {archive.name} (code key {sha[:12]}): {got} of {len(result)} function(s) "
          "measured; the rest name why")
    return 0


def checked_image_measured(args: argparse.Namespace) -> bool:
    """Does any --check-stack role of this image have an allowance row?"""
    if not args.table:
        return False
    doc = load_table(Path(args.table))
    return any(find_allowance(doc, args.image, args.target, spec.partition("=")[0].upper())
               for spec in args.check_stack)


if __name__ == "__main__":
    sys.exit(main())
