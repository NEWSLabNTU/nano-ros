#!/usr/bin/env bash
#
# Issue 0160 — drift gate for hand-mirrored FFI structs.
#
# Several families, one class of bug: a hand copy of an FFI declaration.
#
# 1. A header re-declares `nros_cpp_ffi.h` structs behind `#ifndef
#    NROS_CPP_FFI_H` so it stays usable without the (cbindgen-generated) C++
#    FFI header — `qos.hpp` now; `component.h` until phase-492 W4. Those mirrors are hand-written and
#    have drifted on every append so far (phase-273 `callback_group`, phase-282
#    `tx_express` — the #131 "stale mirror" ABI class: a mirror-only TU passes a
#    SHORTER struct by value than the FFI consumer reads, so the tail field is
#    stack garbage).
#
# 2. `nros_native_sched_task_spec_t` (phase-432, RFC-0091 §5). The tier table crosses
#    C, C++ and Rust and is declared SIX times by hand — a header comment asks a
#    human to keep them in sync, which is exactly the arrangement family 1 exists
#    to replace. Worse, it is INITIALISED by two codegen templates, so a field
#    inserted anywhere but the end used to mis-assign every generated entry
#    silently. The templates now use designated initialisers, and this gate reads
#    their `.field` names back: declaration order and initialiser order are one
#    fact checked in one place.
#
# Both families normalize comments/whitespace and per-language type spellings and
# fail on any field difference. Hooked from `just check fast` so an append that
# misses a mirror fails the push lane, not a NuttX rebuild three days later.

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

python3 - <<'PY'
import glob
import re
import sys

failed = False


def fail(msg):
    global failed
    failed = True
    print(msg, file=sys.stderr)


def read(path):
    with open(path) as fh:
        return fh.read()


def strip_comments(text):
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    text = re.sub(r"//[^\n]*", "", text)
    return text


def decls(body):
    """Split a C/C++ struct body into normalized field declarations."""
    out = []
    for decl in strip_comments(body).split(";"):
        # `const char* x` and `const char *x` are one declaration: normalize the
        # star's spacing, or a formatter's choice reads as ABI drift.
        decl = re.sub(r"\s*\*\s*", " *", " ".join(decl.split()))
        if decl:
            out.append(decl)
    return out


# ---------------------------------------------------------------------------
# Family 1 — hand mirrors of nros_cpp_ffi.h structs
# ---------------------------------------------------------------------------

# phase-492 W4 — `component.h` WAS the mirror (a plain-C component reached the
# C++ FFI through it). C components use the C API now and `component.h` carries
# no FFI struct, so the mirror this family checks is the one left:
# `qos.hpp`'s `#ifndef NROS_CPP_FFI_H` block, which keeps that header
# self-contained. Its struct had never been compared — only its enums (family
# 1b) — so moving the harvest here closes that gap rather than dropping one.
MIRROR = "packages/api/nros-cpp/include/rclcpp/qos.hpp"
CANONICAL = "packages/api/nros-cpp/include/rclcpp/detail/nros_cpp_ffi.h"

# (struct tag, {mirror-prefix: canonical-prefix} applied to the mirror's text)
# phase-472 W7 — the mirrored structs are HARVESTED: every `struct nros_cpp_*`
# the mirror header defines is a mirror of the canonical one. What stays
# authored is the enum-prefix NORMALIZATION a mirror needs, keyed per tag and
# stale-checked (none is needed while the mirror spells cbindgen's names).
PREFIX_MAPS = {}
TAG_RE = re.compile(r"(?:typedef )?struct (nros_cpp_[A-Za-z0-9_]+) \{")


def harvested_checks(mirror_src, stale_check=True):
    tags = sorted(set(TAG_RE.findall(strip_comments(mirror_src))))
    for stale in sorted(set(PREFIX_MAPS) - set(tags)) if stale_check else ():
        fail(f"check-ffi-struct-mirrors: STALE prefix map for {stale!r} — the mirror "
             f"defines no such struct; delete it")
    if not tags:
        sys.exit(f"check-ffi-struct-mirrors: harvested NO mirrored struct from {MIRROR}")
    return [(t, PREFIX_MAPS.get(t, {})) for t in tags]


# The reach, as a negative control on the normal path: the harvest finds a
# struct in either spelling (C typedef, C++ plain struct).
assert [t for t, _ in harvested_checks(
    "struct nros_cpp_a_t {\n  int a;\n};\ntypedef struct nros_cpp_b_t {\n  int b;\n} nros_cpp_b_t;\n",
    stale_check=False)] == ["nros_cpp_a_t", "nros_cpp_b_t"]
CHECKS = harvested_checks(read(MIRROR))


def struct_fields(path, tag, prefix_map):
    src = read(path)
    m = re.search(
        r"typedef struct %s \{(.*?)\n\} %s;" % (re.escape(tag), re.escape(tag)),
        src,
        re.S,
    ) or re.search(r"\bstruct %s \{(.*?)\n\};" % re.escape(tag), src, re.S)
    if not m:
        sys.exit(f"check-ffi-struct-mirrors: struct '{tag}' not found in {path}")
    body = m.group(1)
    for old, new in prefix_map.items():
        body = body.replace(old, new)
    return decls(body)


for tag, prefix_map in CHECKS:
    mirror = struct_fields(MIRROR, tag, prefix_map)
    canonical = struct_fields(CANONICAL, tag, {})
    if mirror != canonical:
        fail(f"FFI struct mirror DRIFTED: {tag}")
        print(f"  canonical ({CANONICAL}):", file=sys.stderr)
        for f in canonical:
            marker = " " if f in mirror else "+"
            print(f"   {marker} {f}", file=sys.stderr)
        print(f"  mirror ({MIRROR}, enum prefixes normalized):", file=sys.stderr)
        for f in mirror:
            marker = " " if f in canonical else "!"
            print(f"   {marker} {f}", file=sys.stderr)
        print(
            "  A field appended to the canonical struct MUST be appended to the\n"
            "  hand mirror too (and initialized in any *_default() helper) — a\n"
            "  mirror-only TU otherwise passes a shorter struct by value (ABI\n"
            "  mismatch, issue 0160 / the #131 stale-mirror class).",
            file=sys.stderr,
        )

# ---------------------------------------------------------------------------
# Family 1b — the four QoS policy ENUMS, mirrored by hand in TWO headers.
#
# issue 1437. `nros_cpp_qos_t` is compared field-for-field above, and its four
# enum-typed fields were the only thing about it nothing checked: a mirror may
# carry the right FIELD and a SHORTER enum, and every TU still compiles.
# phase-444 appended `UNKNOWN` / `SYSTEM_DEFAULT` to all four, which is exactly
# the append that has drifted a mirror every previous time (`callback_group`,
# `tx_express`).
#
# One mirror, one canonical (phase-492 W4 retired the `component.h` mirror —
# C components use the C API's own QoS type now):
#   * `qos.hpp`'s `#ifndef NROS_CPP_FFI_H` block, so that header stays
#     self-contained for a caller that does not pull in the cbindgen one.
#
# The canonical spelling is cbindgen's, which PREFIXES each enumerator with its
# type name (`nros_cpp_qos_reliability_t_NROS_CPP_QOS_RELIABLE`). That prefix
# is why the mirrors are not interchangeable with the real header at the source
# level, and why a function in `qos.hpp` must never name a bare enumerator: it
# resolves in one include order and not the other. See `qos_all_unknown`.
# ---------------------------------------------------------------------------

QOS_ENUM_TAGS = [
    "nros_cpp_qos_reliability_t",
    "nros_cpp_qos_durability_t",
    "nros_cpp_qos_history_t",
    "nros_cpp_qos_liveliness_t",
]

QOS_ENUM_MIRRORS = [
    # (path, tag spelling in that file, enumerator prefix map)
    ("packages/api/nros-cpp/include/rclcpp/qos.hpp", lambda tag: tag, {}),
]


def enumerators(text, tag, strip_prefix="", prefix_map=None):
    """`[(NAME, value)]` for `enum <tag> { ... }`, in declaration order."""
    m = re.search(r"enum\s+%s\s*\{(.*?)\}" % re.escape(tag), text, re.S)
    if not m:
        sys.exit(f"check-ffi-struct-mirrors: enum '{tag}' not found")
    out = []
    for item in strip_comments(m.group(1)).split(","):
        item = " ".join(item.split())
        if not item:
            continue
        name, _, value = item.partition("=")
        name = name.strip()
        if strip_prefix and name.startswith(strip_prefix):
            name = name[len(strip_prefix):]
        for old, new in (prefix_map or {}).items():
            if name.startswith(old):
                name = new + name[len(old):]
        out.append((name, value.strip()))
    return out


canonical_text = read(CANONICAL)
for tag in QOS_ENUM_TAGS:
    canonical_enum = enumerators(canonical_text, tag, strip_prefix=tag + "_")
    for path, spell, prefix_map in QOS_ENUM_MIRRORS:
        mirror_enum = enumerators(read(path), spell(tag), prefix_map=prefix_map)
        if mirror_enum != canonical_enum:
            fail(f"FFI enum mirror DRIFTED: {tag} in {path}")
            print(f"  canonical ({CANONICAL}): {canonical_enum}", file=sys.stderr)
            print(f"  mirror    ({path}): {mirror_enum}", file=sys.stderr)
            print(
                "  An enumerator appended to the canonical enum MUST be appended to\n"
                "  every hand mirror, with the SAME value. A mirror that is merely\n"
                "  SHORTER still compiles everywhere and silently has no name for a\n"
                "  value the FFI can deliver (issue 1437 / the #131 stale-mirror\n"
                "  class, one level inside the struct this gate already compares).",
                file=sys.stderr,
            )

# ---------------------------------------------------------------------------
# Family 2 — nros_native_sched_task_spec_t across its six declarations and two
# codegen initialisers.
# ---------------------------------------------------------------------------

SCHED_TASK_CANONICAL = "packages/api/nros-c/include/rclc/detail/main.h"

# The C family is compared by full DECLARATION (types included): these four are
# cast to one another at runtime, so a type change is an ABI change. The only
# legitimate spelling difference is the setup fn-ptr typedef's name.
SCHED_TASK_C_MIRRORS = [
    "packages/boards/nros-board-zephyr/c/zephyr_run_sched_tasks.c",
    "packages/boards/nros-board-nuttx-qemu/c/nuttx_run_sched_tasks.c",
    "packages/boards/nros-board-freertos/c/freertos_run_sched_tasks.c",
]

# The C++ and Rust declarations are compared by FIELD NAME ORDER only. They
# cannot be compared by type: `NativeSchedTaskSpec` spells `groups` as `const char**`
# where C has `const char* const*`, and Rust spells everything differently. Name
# order is what the initialisers key on and what an insertion breaks.
SCHED_TASK_NAME_ONLY = [
    ("packages/api/nros-cpp/include/rclcpp/detail/main.hpp", "cpp", "NativeSchedTaskSpec"),
    ("packages/api/nros-cpp/src/lib.rs", "rust", "NativeSchedTaskSpecC"),
]

# The two entry packs. Each emits ONE `.field = value` row inside a `{% for %}`,
# so each field name appears exactly once, in emission order.
# phase-432 W2.5 — the entry packs moved from a flat `templates/` directory to
# `packs/entry/<surface>/`, mirroring the message side. This gate went RED on
# the move, which is what it is for: it names its producers rather than
# globbing them, so a pack that walks away from it fails loudly.
ENTRY_PACKS = "packages/cli/nros-cli-core/src/codegen/entry/packs/entry"
SCHED_TASK_INITIALISERS = [
    (f"{ENTRY_PACKS}/c/entry.c.jinja", "nros_native_sched_task_spec_t __nros_sched_tasks["),
    (
        f"{ENTRY_PACKS}/cpp/entry.cpp.jinja",
        "::rclcpp::board::NativeSchedTaskSpec __nros_sched_tasks[",
    ),
]

# Field-name spelling is one fact; the fn-ptr typedef is not.
SCHED_TASK_TYPE_NORMALIZE = {"nros_sched_task_setup_fn_t": "nros_c_entry_setup_fn"}


def anon_typedef_body(path, tag):
    src = read(path)
    m = re.search(
        r"typedef struct\s*\{(.*?)\n\}\s*%s;" % re.escape(tag), src, re.S
    )
    if not m:
        sys.exit(f"check-ffi-struct-mirrors: '{tag}' not found in {path}")
    return m.group(1)


def cpp_struct_body(path, name):
    src = read(path)
    m = re.search(r"\nstruct %s \{(.*?)\n\};" % re.escape(name), src, re.S)
    if not m:
        sys.exit(f"check-ffi-struct-mirrors: 'struct {name}' not found in {path}")
    return m.group(1)


def c_field_name(decl):
    """Field name from a normalized C/C++ declaration, fn-ptrs included."""
    m = re.search(r"\(\s*\*\s*([A-Za-z_]\w*)\s*\)", decl)
    if m:
        return m.group(1)
    m = re.search(r"([A-Za-z_]\w*)\s*(?:\[[^\]]*\])?$", decl)
    if not m:
        sys.exit(f"check-ffi-struct-mirrors: cannot name the field in '{decl}'")
    return m.group(1)


def rust_field_names(path, name):
    src = read(path)
    m = re.search(r"\npub struct %s \{(.*?)\n\}" % re.escape(name), src, re.S)
    if not m:
        sys.exit(f"check-ffi-struct-mirrors: 'struct {name}' not found in {path}")
    names = []
    for line in m.group(1).splitlines():
        line = line.strip()
        if not line or line.startswith("///") or line.startswith("//"):
            continue
        if line.startswith("#["):
            continue
        fm = re.match(r"pub\s+([A-Za-z_]\w*)\s*:", line)
        if fm:
            names.append(fm.group(1))
    return names


def initialiser_field_names(path, anchor):
    src = read(path)
    start = src.find(anchor)
    if start < 0:
        sys.exit(f"check-ffi-struct-mirrors: '{anchor}' not found in {path}")
    end = src.find("\n};", start)
    if end < 0:
        sys.exit(f"check-ffi-struct-mirrors: unterminated tier table in {path}")
    names = re.findall(r"^\s*\.([A-Za-z_]\w*)\s*=", src[start:end], re.M)
    if not names:
        sys.exit(
            f"check-ffi-struct-mirrors: the tier table in {path} uses no designated\n"
            "  initialisers. It must — a positional row silently mis-assigns every\n"
            "  field after an insertion (issue 0160's class, RFC-0091 §5)."
        )
    return names


def normalize_types(decl):
    for old, new in SCHED_TASK_TYPE_NORMALIZE.items():
        decl = decl.replace(old, new)
    return decl


def report_names(label, names, reference):
    print(f"  {label}:", file=sys.stderr)
    for i, n in enumerate(names):
        want = reference[i] if i < len(reference) else "<none>"
        marker = " " if n == want else "!"
        print(f"   {marker} [{i}] {n}" + ("" if n == want else f"  (want {want})"),
              file=sys.stderr)


sched_task_canonical_decls = [
    normalize_types(d) for d in decls(anon_typedef_body(SCHED_TASK_CANONICAL, "nros_native_sched_task_spec_t"))
]
sched_task_canonical_names = [c_field_name(d) for d in sched_task_canonical_decls]

SCHED_TASK_ADVICE = (
    "  `nros_native_sched_task_spec_t` is declared by hand in six places and initialised\n"
    "  by two codegen templates. Every one of them must carry the same fields in\n"
    "  the same ORDER — a mirror that is short passes a truncated struct by value,\n"
    "  and an initialiser whose field names disagree with the declaration builds a\n"
    "  row for a struct nobody has (issue 0160's class, RFC-0091 §5). Append to ALL\n"
    "  of them together; never insert."
)

for path in SCHED_TASK_C_MIRRORS:
    got = [normalize_types(d) for d in decls(anon_typedef_body(path, "nros_sched_task_spec_t"))]
    if got != sched_task_canonical_decls:
        fail(f"tier-spec mirror DRIFTED: {path}")
        print(f"  canonical ({SCHED_TASK_CANONICAL}):", file=sys.stderr)
        for d in sched_task_canonical_decls:
            print(f"   {' ' if d in got else '+'} {d}", file=sys.stderr)
        print(f"  mirror ({path}, setup typedef normalized):", file=sys.stderr)
        for d in got:
            print(f"   {' ' if d in sched_task_canonical_decls else '!'} {d}", file=sys.stderr)
        print(SCHED_TASK_ADVICE, file=sys.stderr)

for path, lang, name in SCHED_TASK_NAME_ONLY:
    if lang == "rust":
        got = rust_field_names(path, name)
    else:
        got = [c_field_name(d) for d in decls(cpp_struct_body(path, name))]
    if got != sched_task_canonical_names:
        fail(f"tier-spec mirror DRIFTED (field names): {path} :: {name}")
        report_names(f"canonical ({SCHED_TASK_CANONICAL})", sched_task_canonical_names, got)
        report_names(f"mirror ({path})", got, sched_task_canonical_names)
        print(SCHED_TASK_ADVICE, file=sys.stderr)

for path, anchor in SCHED_TASK_INITIALISERS:
    got = initialiser_field_names(path, anchor)
    if got != sched_task_canonical_names:
        fail(f"tier-spec INITIALISER DRIFTED: {path}")
        report_names(f"canonical ({SCHED_TASK_CANONICAL})", sched_task_canonical_names, got)
        report_names(f"template ({path})", got, sched_task_canonical_names)
        print(SCHED_TASK_ADVICE, file=sys.stderr)

# ---------------------------------------------------------------------------
# Family 3 — nros_sched_task_memory_t (issues 1598 + 1232): the entry's per-tier
# stack + TCB row, mirrored by every RTOS runner that takes it (they are
# compiled where no nros header is in reach). Full declaration compare.
# ---------------------------------------------------------------------------

TASK_MEM_C_MIRRORS = [
    "packages/boards/nros-board-freertos/c/freertos_run_sched_tasks.c",
    "packages/boards/nros-board-zephyr/c/zephyr_run_sched_tasks.c",
]

def last_typedef_body(path, tag):
    """The body of the `typedef struct { … } <tag>;` NEAREST the tag.

    `anon_typedef_body` matches from the FIRST `typedef struct` in the file,
    which is right only when the tag's struct is the first one — a second
    anonymous struct after it would be read as one span covering both."""
    src = read(path)
    m = re.search(r"\n\}\s*%s;" % re.escape(tag), src)
    if not m:
        sys.exit(f"check-ffi-struct-mirrors: '{tag}' not found in {path}")
    start = src.rfind("typedef struct", 0, m.start())
    body = src[start:m.start()]
    return body[body.index("{") + 1:]


task_mem_canonical = decls(last_typedef_body(SCHED_TASK_CANONICAL, "nros_sched_task_memory_t"))
for path in TASK_MEM_C_MIRRORS:
    got = decls(last_typedef_body(path, "nros_sched_task_memory_t"))
    if got != task_mem_canonical:
        fail(f"tier task-memory mirror DRIFTED: {path}")
        print(f"  canonical ({SCHED_TASK_CANONICAL}): {task_mem_canonical}", file=sys.stderr)
        print(f"  mirror ({path}): {got}", file=sys.stderr)

# ---------------------------------------------------------------------------
# Family 4 — the multi-session spec (issues 0436 + 2123): `rclc_session_spec_t`
# (`<rclc/bridge.h>`, hand-written), `NrosCppSessionSpec` (cbindgen) and the
# bridge's Rust `NrosSessionSpec`, kept field for field equal so one struct
# feeds either `rclc_init_multi` or `nros_cpp_init_multi`. Issue 2123 appended
# `properties` / `properties_len` to all three; a mirror that misses an append
# passes a SHORTER struct, and the reader takes stack garbage for the table.
# The two row types are one layout under two names, so they normalize to one.
# ---------------------------------------------------------------------------

SPEC_C = "packages/api/nros-c/include/rclc/bridge.h"
SPEC_CPP = "packages/api/nros-cpp/include/rclcpp/detail/nros_cpp_ffi.h"
SPEC_RUST = "packages/rmw/bridge/src/cffi.rs"
SPEC_ROW_NORMALIZE = {
    "const struct nros_cpp_session_property_t *": "const session_property_t *",
    "const rclc_session_property_t *": "const session_property_t *",
}


def spec_decls(body):
    out = []
    for d in decls(body):
        for old, new in SPEC_ROW_NORMALIZE.items():
            d = d.replace(old, new)
        out.append(d)
    return out


spec_c = spec_decls(last_typedef_body(SPEC_C, "rclc_session_spec_t"))
_m = re.search(r"typedef struct NrosCppSessionSpec \{(.*?)\n\} NrosCppSessionSpec;",
               read(SPEC_CPP), re.S)
if not _m:
    sys.exit(f"check-ffi-struct-mirrors: 'NrosCppSessionSpec' not found in {SPEC_CPP}")
spec_cpp = spec_decls(_m.group(1))
if spec_cpp != spec_c:
    fail(f"session-spec mirror DRIFTED: {SPEC_CPP} against {SPEC_C}")
    print(f"  rclc_session_spec_t: {spec_c}", file=sys.stderr)
    print(f"  NrosCppSessionSpec:  {spec_cpp}", file=sys.stderr)
spec_rust = rust_field_names(SPEC_RUST, "NrosSessionSpec")
spec_names = [c_field_name(d) for d in spec_c]
if spec_rust != spec_names:
    fail(f"session-spec mirror DRIFTED: {SPEC_RUST} against {SPEC_C}")
    report_names(f"NrosSessionSpec ({SPEC_RUST})", spec_rust, spec_names)

# ---------------------------------------------------------------------------
# Family 5 — the entry templates' cbindgen tables (issue 2513). The C pack
# writes every row with DESIGNATED initialisers; the C++ pack cannot (C++14,
# and the cross g++ refuses C99 designators), so it writes rows positionally
# in the order `_ffi_layout.jinja` states, and every C++ entry carries a
# static_assert chain over that order. Checked here without a compile:
#   * every list in `_ffi_layout.jinja` IS the header's declaration order;
#   * every row of a C-pack table names only the header's fields, by name.
# ---------------------------------------------------------------------------

ENTRY_PACKS = "packages/cli/nros-cli-core/src/codegen/entry/packs/entry"
LAYOUT = f"{ENTRY_PACKS}/cpp/_ffi_layout.jinja"
FFI_HEADERS = [
    "packages/api/nros-cpp/include/rclcpp/detail/nros_cpp_ffi.h",
    "packages/api/nros-c/include/rclc/detail/main.h",
]


def header_fields(tag):
    for h in FFI_HEADERS:
        src = read(h)
        m = re.search(r"typedef struct \w*\s*\{([^{}]*)\}\s*%s;" % re.escape(tag), src, re.S)
        if m:
            return [c_field_name(d) for d in decls(m.group(1))]
    sys.exit(f"check-ffi-struct-mirrors: '{tag}' not found in {FFI_HEADERS}")


layout_src = read(LAYOUT)
layout = dict(
    re.findall(r'(?:if|elif) t == "(\w+)" -%\}([^{]*)\{', layout_src)
)
if not layout:
    sys.exit(f"check-ffi-struct-mirrors: no field lists found in {LAYOUT}")
for tag, words in layout.items():
    want = header_fields(tag)
    got = words.split()
    if got != want:
        fail(f"entry layout DRIFTED: {LAYOUT} :: {tag}")
        report_names(f"_ffi_layout.jinja ({tag})", got, want)
        print(
            "  The C++ entry writes this struct positionally in the order above.\n"
            "  Restate the order (and the C++ templates' rows) from the header.",
            file=sys.stderr,
        )

for tpl in sorted(glob.glob(f"{ENTRY_PACKS}/c/*.jinja")):
    src = read(tpl)
    for m in re.finditer(r"static const (nros_\w+_t) [^=;]*= \{\n(.*?)\n\};", src, re.S):
        tag, body = m.group(1), m.group(2)
        if tag == "nros_sched_task_memory_t" or tag == "nros_native_sched_task_spec_t":
            continue  # family 2 / the platform headers' own macros
        fields = set(header_fields(tag))
        for line in body.splitlines():
            row = line.strip()
            if not row.startswith("{") or row.startswith(("{%", "{#", "{{")):
                continue
            names = re.findall(r"\.([A-Za-z_]\w*)\s*=", row)
            if not names:
                fail(f"POSITIONAL row in {tpl} ({tag}): {row[:80]}")
                print(
                    "  A C template writes FFI rows with designated initialisers, so an\n"
                    "  inserted field cannot shift the others (issue 2513).",
                    file=sys.stderr,
                )
            unknown = [n for n in names if n not in fields]
            if unknown:
                fail(f"{tpl} ({tag}) names fields the header lacks: {unknown}")

# ---------------------------------------------------------------------------
# Family 6 — one C FUNCTION declared in two public headers (GitHub #7531).
#
# The function half of this class. `rclc/component.h` declared
# `int32_t nros_cpp_node_bind_c(...)` while nros-cpp's generated header declared
# it returning `nros_cpp_ret_t` (`int`): the same on a 64-bit Linux host, a hard
# "conflicting declaration" on every 32-bit board compiler, where newlib's
# `int32_t` is `long`. No host compile can see that, so the check is textual,
# and `int` and `int32_t` are DIFFERENT types here, whatever the host says.
# The fix shape is one declaration both headers include
# (`<rclc/detail/cpp_node_bind.h>`); a deliberate hand copy that stays (a header
# avoiding a heavy include) must spell the same signature.

# Header-local typedefs resolved before comparing: only aliases whose meaning
# is target-independent. `int32_t` stays `int32_t`.
FN_ALIASES = {
    "nros_cpp_ret_t": "int",
    "nros_c_entry_setup_fn": "int32_t (*)(void *)",
}
FN_DECL = re.compile(
    r"(?:^|[;}{\n])\s*(?:extern\s+\"C\"\s+)?([A-Za-z_][\w\s\*]*?)\b"
    r"((?:nros|rcl|rclc|rcutils|rmw)_\w*)\s*\(((?:[^;{}()]|\([^()]*\))*)\)\s*;",
    re.M,
)


def fn_type(t):
    t = re.sub(r"\b(NROS_PUBLIC|extern|struct|enum|static|inline)\b", " ", t)
    t = re.sub(r"\s*\*\s*", " *", " ".join(t.split())).strip()
    return FN_ALIASES.get(t, t)


def fn_param(p):
    p = fn_type(p)
    # A function-pointer parameter: drop its name and its parameter names.
    m = re.match(r"(.*)\(\s*\*\s*\w*\s*\)\s*\((.*)\)$", p)
    if m:
        inner = ", ".join(fn_param(x) for x in m.group(2).split(",")) if m.group(2).strip() else "void"
        return f"{fn_type(m.group(1))} (*)({inner})"
    words = p.split(" ")
    if len(words) > 1 and re.fullmatch(r"\*?[A-Za-z_]\w*", words[-1]) and words[-1].lstrip("*") not in (
        "int", "char", "void", "long", "short", "unsigned", "signed", "float", "double", "bool",
    ) and not re.fullmatch(r"\w+_t", words[-1].lstrip("*")):
        last = words[-1]
        words = words[:-1] + (["*"] if last.startswith("*") else [])
        p = " ".join(words).replace(" *", " *")
    return FN_ALIASES.get(p.strip(), p.strip())


def fn_signatures(text):
    text = strip_comments(text)
    text = re.sub(r"^\s*#.*$", "", text, flags=re.M)
    out = {}
    for m in FN_DECL.finditer(text):
        ret = fn_type(m.group(1))
        if not ret or ret.split()[-1] in ("return", "else", "typedef", "new", "delete", "case"):
            continue
        args = m.group(3).strip()
        params = tuple(fn_param(x) for x in args.split(",")) if args and args != "void" else ("void",)
        out.setdefault(m.group(2), set()).add((ret, params))
    return out


def fn_compare(sources):
    """{name: [(path, signature)]} for every name whose declarations disagree."""
    seen = {}
    for path, text in sources:
        for name, sigs in fn_signatures(text).items():
            for sig in sigs:
                seen.setdefault(name, []).append((path, sig))
    return {n: v for n, v in seen.items() if len({sig for _, sig in v}) > 1}


# Negative control, on every run: the reported defect, and its fix.
_bad = fn_compare([
    ("a.h", "int32_t nros_cpp_node_bind_c(const nros_cpp_node_t* node, void* a, void** b);"),
    ("b.h", "nros_cpp_ret_t nros_cpp_node_bind_c(const struct nros_cpp_node_t *node,\n void *a, void **b);"),
])
_good = fn_compare([
    ("a.h", "NROS_PUBLIC int nros_cpp_node_bind_c(const nros_cpp_node_t* node, void* a, void** b);"),
    ("b.h", "nros_cpp_ret_t nros_cpp_node_bind_c(const struct nros_cpp_node_t *n, void *x, void **y);"),
    ("c.h", "int32_t nros_x_run(nros_c_entry_setup_fn setup);"),
    ("d.h", "int32_t nros_x_run(int32_t (*setup)(void *executor));"),
])
if "nros_cpp_node_bind_c" not in _bad or _good:
    fail(f"Family 6 self-test failed: int32_t-vs-int not caught ({_bad}) or a true match refused ({_good})")

FN_HEADERS = sorted(
    p for p in glob.glob("packages/api/nros-c/include/**/*.h", recursive=True)
    + glob.glob("packages/api/nros-cpp/include/**/*.h", recursive=True)
    + glob.glob("packages/api/nros-cpp/include/**/*.hpp", recursive=True)
)
if len(FN_HEADERS) < 50:
    fail(f"Family 6 read only {len(FN_HEADERS)} public headers; the glob no longer reaches them")
for name, decls_ in sorted(fn_compare([(p, read(p)) for p in FN_HEADERS]).items()):
    fail(f"{name} is declared in more than one public header, differently:")
    for path, (ret, params) in decls_:
        print(f"  {path}: {ret} {name}({', '.join(params)})", file=sys.stderr)
    print(
        "  Declare it ONCE in a header both include (see <rclc/detail/cpp_node_bind.h>).\n"
        "  int and int32_t are different types on a 32-bit board (GitHub #7531).",
        file=sys.stderr,
    )

# ---------------------------------------------------------------------------
# Family 7 — the QoS-override row (GitHub #7789). A C or C++ entry hands a Rust
# component's install seam a table of `nros_cpp_qos_override_t` (the C++
# header) / `rclc_qos_override_t` (the C header), which the Rust side reads as
# `nros_rmw::QoSOverrideRow` — a crate below both API crates, so it cannot name
# either. Each API crate asserts the layout at compile time; this compares the
# three declarations without a compile, so a field appended to one fails the
# push lane.
# ---------------------------------------------------------------------------

ROW_HEADERS = [
    ("packages/api/nros-cpp/include/rclcpp/detail/nros_cpp_ffi.h", "nros_cpp_qos_override_t"),
    ("packages/api/nros-c/include/rclc/detail/nros_generated.h", "rclc_qos_override_t"),
]
ROW_RUST = ("packages/core/nros-rmw/src/traits.rs", "QoSOverrideRow")
ROW_RUST_TYPES = {
    "*const core::ffi::c_char": "const char *",
    "u8": "uint8_t",
    "u32": "uint32_t",
}


def rust_field_decls(path, name):
    """`["<c type> <name>", ...]` for a `#[repr(C)]` Rust struct, types mapped."""
    m = re.search(r"\npub struct %s \{(.*?)\n\}" % re.escape(name), read(path), re.S)
    if not m:
        sys.exit(f"check-ffi-struct-mirrors: 'struct {name}' not found in {path}")
    out = []
    for line in m.group(1).splitlines():
        fm = re.match(r"\s*pub\s+([A-Za-z_]\w*)\s*:\s*(.+?),\s*$", line)
        if not fm:
            continue
        ty = fm.group(2).strip()
        if ty not in ROW_RUST_TYPES:
            fail(f"QoS-override row: {path} :: {name}.{fm.group(1)} has type `{ty}`, "
                 "which this gate does not map to C; add it to ROW_RUST_TYPES")
        # The header side's normalization (`decls`), so `char *x` spacing agrees.
        out.append(re.sub(r"\s*\*\s*", " *", f"{ROW_RUST_TYPES.get(ty, ty)} {fm.group(1)}"))
    return out


row_want = rust_field_decls(*ROW_RUST)
if not row_want:
    fail(f"QoS-override row: harvested no field from {ROW_RUST[0]} :: {ROW_RUST[1]}")
for path, tag in ROW_HEADERS:
    got = struct_fields(path, tag, {})
    if got != row_want:
        fail(f"QoS-override row DRIFTED: {path} :: {tag} against {ROW_RUST[0]} :: {ROW_RUST[1]}")
        print(f"  {ROW_RUST[1]} (C types): {row_want}", file=sys.stderr)
        print(f"  {tag}: {got}", file=sys.stderr)
        print(
            "  The row crosses the Rust component install seam as one layout.\n"
            "  Append to all three together; never insert.",
            file=sys.stderr,
        )

sys.exit(1 if failed else 0)
PY

echo "FFI struct mirrors in sync (qos.hpp + nros_native_sched_task_spec_t ×8 + the session spec ×3 + the entry templates' tables + the QoS-override row ×3), and no C function is declared differently in two public headers."
