#!/usr/bin/env python3
"""check-config-reads-through-registry -- every environment read names a registry
row (RFC-0140 D2, D11, D13 G3; phase-581 W11).

A configuration name nano-ros reads is a row of the registry
(`packages/tooling/nros-zephyr-build/knobs.toml` plus each package's
`nros-knobs.toml`, through `scripts/lib/knob_registry.py`), a resource row of
`nros-sdk-index.toml` (RFC-0103 D6), an entry of
`packages/tooling/nros-knob-catalog/config-exemptions.toml` with its reason, or
a variable cargo, the toolchain or the operating system defines (`TOOLCHAIN`
below, each with its reason). This gate holds every READ to that:

  read       a run-time or build-time read primitive: Rust `env::var(`,
             `env::var_os(`, `getenv(`, `env_lookup(`, `option_env!(`, `env!(`;
             C/C++ `getenv(`, `std::getenv(`, `secure_getenv(`; and every call
             of a FORWARDER (a helper that takes the name as a parameter, such
             as `nros_build_paths::env_path`), judged at the call.
  watch      a build script's `cargo:rerun-if-env-changed=` /
             `cargo::rerun-if-env-changed=` directive (read by
             `check-path-env-fingerprints`' scanner, which resolves a name built
             from a constant), and every name a platform, RMW or board
             descriptor hands a build script (`rerun_if_env_changed`,
             `required_env`, `if_env`, `defines_env`, `{env:NAME}`,
             `{envpath:NAME}`).

Three verdicts are bypasses:

  unregistered     the name is none of the four above.
  package-owned    hand-written CORE code (anything in scope outside a board,
                   platform, RMW or driver package and outside `examples/`)
                   reads a name a package's `nros-knobs.toml` declares (D2:
                   "hand-written core code never reads a package-owned name").
  env-row          a read primitive names an `env` row (a variable a running
                   process reads, D1) outside `nros-env`, the one reader (D11).
                   A `watch` of an env row is a build edge, not a read.

A name the scan cannot read (a parameter, a loop variable, a call) is a
`dynamic` read: it fails unless `READERS` below, keyed on (file, enclosing fn,
argument expression), says where its callers' names come from -- or, for a
directive, `check-path-env-fingerprints`' own `UNRESOLVED_EXEMPTIONS` does.

Today's bypasses are the ratchet baseline `.config/config-reads-baseline.toml`:
one `[[bypass]]` per (category, name) with the exact files that read it and a
reason naming the work item that removes it. A read in a file the entry does not
list fails (a new bypass), a listed file that no longer reads it fails (stale --
delete the file from the entry), an entry with an empty reason fails, and
`baseline_entries` / `baseline_sites` must equal the file's counts and only go
down. phase-581 W15 ends with the file empty and deleted.

The file set is `git ls-files` (`file_kinds`), never a directory list (issue
0196): every tracked Rust and C/C++ source outside `third-party/` and
`generated/`, narrowed by `OUT_OF_SCOPE` (each with its reason), test targets
(`tests/`, `benches/`) and `#[cfg(test)]` items.

The self-test plants a bypassing `getenv`, an unknown
`rerun-if-env-changed=NROS_X`, a forwarder call and a core file reading
`NROS_ZENOH_*` by hand, and requires each named with its file and name.

Run: python3 scripts/check/check-config-reads-through-registry.py [--list | --regenerate]
  --list        every bypass, one per line (category, name, file:line)
  --regenerate  rewrite the baseline DROP-ONLY after a fix: keeps each reason,
                removes the files that no longer read their name, adds nothing
"""

from __future__ import annotations

import importlib.util
import re
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lib"))
import comments  # noqa: E402
import config_names as cn  # noqa: E402
import file_kinds  # noqa: E402
import knob_registry as kr  # noqa: E402
import per_item  # noqa: E402
from exemptions import Exemptions  # noqa: E402

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

REPO = cn.REPO
BASELINE = REPO / ".config/config-reads-baseline.toml"
EXEMPTIONS = REPO / "packages/tooling/nros-knob-catalog/config-exemptions.toml"
CORE_REGISTRY = "packages/tooling/nros-zephyr-build/knobs.toml"

# The one directive scanner (issue 1708: `cargo:` and `cargo::`, names built
# from a constant), reused rather than spelled a second time.
_spec = importlib.util.spec_from_file_location(
    "path_env_fingerprints", REPO / "scripts/check-path-env-fingerprints.py")
fp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(fp)

# Narrowings of the population, each a claim the next reader can check.
OUT_OF_SCOPE = {
    "packages/core/nros-env/":
        "the one reader (RFC-0140 D11): its `getenv` is the call every other read "
        "goes through",
    "packages/cli/":
        "host tooling: the `nros` CLI's reads are its own command environment "
        "(store, checkout, provisioning), not an image's configuration; RFC-0140 D1's "
        "`env` kind is a variable an image's running process reads",
    "packages/testing/":
        "the test harness and its benches: their reads are lane and fixture controls "
        "of the test run, not an image's configuration (the contributor fixtures "
        "under `packages/testing/nros-tests/fixtures/` ARE packages and stay in scope)",
}
IN_SCOPE_AGAIN = ("packages/testing/nros-tests/fixtures/",)
TEST_PARTS = ("tests", "benches")

# A package's code may read its own (or another package's) names; D2's rule is
# about core. `examples/` is user code an application author writes.
PACKAGE_ROOTS = ("packages/rmw/", "packages/platform/", "packages/boards/",
                 "packages/drivers/", "examples/", "packages/testing/nros-tests/fixtures/")

# RFC-0140 G3: "a variable cargo or the toolchain defines". Exact names and
# prefixes (a key ending `*`), each with what defines it. The OS group is not in
# G3's words; see the W11 measurement for the ruling it asks for.
TOOLCHAIN = {
    "CARGO": "cargo: the cargo binary running the build script",
    "CARGO_*": "cargo: CARGO_MANIFEST_DIR, CARGO_PKG_*, CARGO_CFG_*, CARGO_FEATURE_*, "
               "CARGO_TARGET_DIR, CARGO_MAKEFLAGS, CARGO_BUILD_* and CARGO_ENCODED_RUSTFLAGS",
    "OUT_DIR": "cargo: the build script's output directory",
    "TARGET": "cargo: the target triple of the build script's package",
    "HOST": "cargo: the host triple",
    "PROFILE": "cargo: the build profile",
    "OPT_LEVEL": "cargo: the optimisation level",
    "DEBUG": "cargo: whether debug info is on",
    "NUM_JOBS": "cargo: the job count",
    "RUSTC": "cargo: the compiler a build script must invoke",
    "RUSTC_*": "cargo / rustup: RUSTC_WRAPPER, RUSTC_LINKER, RUSTC_SYSROOT",
    "RUSTDOC": "cargo: the rustdoc binary",
    "DEP_*": "cargo `links` metadata: cargo composes the name from a dependency's `links` "
             "key and its build script's output, so it is a wire between two build scripts, "
             "not a setting anyone states (accepted wholesale, ruled 2026-11-21, though "
             "`DEP_NROS_*` carry nano-ros's own values)",
    "CC": "the C toolchain (the `cc` crate's convention)",
    "CXX": "the C++ toolchain (the `cc` crate's convention)",
    "AR": "the archiver (the `cc` crate's convention)",
    "PKG_CONFIG_PATH": "pkg-config's own search path",
    "HOME": "the operating system: the user's home directory",
    "PATH": "the operating system: the executable search path",
    "XDG_CACHE_HOME": "the XDG base-directory specification: the user's cache root",
    "LD_LIBRARY_PATH": "the dynamic loader's search path",
}

# A helper that takes the variable's name as a parameter and reads it (or hands
# it to a reader). Its own read is not judged (the name is a parameter); every
# CALL of it is, with argument `arg` as the name -- so a wrapper moves the
# check to its callers instead of hiding it. `qualified`: only a path-qualified
# call (`nros_zephyr_build::knob(`) counts, for a name too common to match bare.
# `scope`: "tree" (every file in scope) or "file" (the defining file only).
# A dynamic argument at a call of a forwarder inside ITS defining file is that
# file's business: it is the registry-driven reader the reason names.
FORWARDERS = {
    # (defining file, fn): (arg, scope, qualified, reason)
    ("packages/tooling/nros-build-paths/src/lib.rs", "env_or_repo_path"):
        (0, "tree", False, "the resource-path ladder (env, else in-repo default)"),
    ("packages/tooling/nros-build-paths/src/lib.rs", "env_path"):
        (0, "tree", False, "the resource-path reader (re-rooted, issue 1280)"),
    ("packages/tooling/nros-build-paths/src/lib.rs", "env_path_watched"):
        (0, "tree", False, "env_path plus its cargo edge"),
    ("packages/tooling/nros-build-paths/src/lib.rs", "env_path_list"):
        (0, "tree", False, "a `:`-separated resource-path list"),
    ("packages/tooling/nros-build-paths/src/lib.rs", "env_path_list_sep"):
        (0, "tree", False, "a resource-path list with a given separator"),
    ("packages/tooling/nros-build-paths/src/lib.rs", "env_path_pairs"):
        (0, "tree", False, "a resource-path list of (path, package) pairs"),
    ("packages/tooling/nros-build-paths/src/lib.rs", "env_path_list_file"):
        (0, "tree", False, "a resource-path list handed over in a file"),
    ("packages/tooling/nros-zephyr-build/src/lib.rs", "knob"):
        (0, "tree", True, "the knob ladder (RFC-0103 D3): every spelling of one registry row"),
    ("packages/tooling/nros-zephyr-build/src/lib.rs", "read_spelled"):
        (0, "tree", True, "every env spelling of one registry row, two that disagree refused"),
    ("packages/tooling/nros-platform-config/src/platform_config.rs", "knob_env"):
        (1, "tree", True, "the ladder's env rung: `read_spelled` of the generated tenant names"),
    ("packages/rmw/zenoh/nros-zpico-build/src/lib.rs", "env_refusing_retired"):
        (0, "tree", False, "one registry row's value, its retired spellings refused"),
    ("packages/tooling/nros-build-helpers/src/shared.rs", "dep_usize"):
        (0, "tree", False, "a cargo `links` value nros-node states"),
    ("packages/core/nros-macros/src/main_macro.rs", "entry_env"):
        (0, "file", False, "the entry macro's expansion-time reader (a test can override it)"),
    ("packages/core/nros-macros/src/main_macro.rs", "__nros_env_usize"):
        (0, "file", False, "emitted into a hosted entry: the operational spin controls"),
    ("packages/core/nros-params/build.rs", "declared"):
        (0, "file", False, "a count the cmake road hands down"),
    ("packages/core/nros-node/build.rs", "declared_fact"):
        (0, "file", False, "a declared fact the cmake road forwards"),
    ("packages/core/nros-node/build.rs", "env_opt_string"):
        (0, "file", False, "a string fact, env then $DOTCONFIG"),
    ("packages/rmw/zenoh/nros-rmw-zenoh/build.rs", "declared_usize"):
        (0, "file", False, "a declared count, absent distinct from 0"),
    ("packages/boards/nros-board-common/src/policy.rs", "knob_on"):
        (0, "file", False, "a LINK_BUILD_KNOBS flag"),
    ("packages/boards/nros-board-threadx-linux/src/lib.rs", "env_str"):
        (0, "file", False, "the board's one `getenv`"),
    ("packages/rmw/cyclonedds/nros-rmw-cyclonedds/src/env_compat.hpp", "env_lookup"):
        (0, "tree", False, "the Cyclone backend's hosted/freestanding `getenv`"),
    ("packages/rmw/cyclonedds/nros-rmw-cyclonedds/src/service.cpp", "env_u64"):
        (0, "tree", False, "an integer through env_lookup"),
    ("packages/boards/nros-board-freertos/build.rs", "env_path"):
        (0, "file", False, "the board's required-path reader over `nros_build_paths::env_path`"),
    ("packages/boards/nros-board-common/src/threadx_qemu_riscv64_build.rs", "env_path_or"):
        (0, "file", False, "`nros_build_paths::env_path` with a default"),
    ("packages/boards/nros-board-threadx-linux/build.rs", "env_path_or"):
        (0, "file", False, "`nros_build_paths::env_path` with a default"),
    ("packages/api/nros/build.rs", "env_usize"):
        (0, "file", False, "a registry knob through `nros_zephyr_build::knob`"),
    ("packages/rmw/zenoh/nros-zpico-build/src/runner.rs", "env_usize"):
        (0, "file", False, "a zenoh pool knob through `nros_zephyr_build::knob`"),
    ("packages/rmw/zenoh/nros-zpico-build/src/runner.rs", "kconfig_fallback_str"):
        (0, "file", False, "a registry knob's stated string through `nros_zephyr_build::knob`"),
    ("packages/rmw/cffi/build.rs", "knob"):
        (0, "file", False, "a registry knob through `nros_zephyr_build::knob`"),
    ("packages/rmw/xrce/nros-rmw-xrce-cffi/build.rs", "stated"):
        (0, "file", False, "an XRCE knob's stated rungs through `nros_zephyr_build::knob`"),
    ("packages/core/nros-node/build.rs", "env_usize"):
        (0, "file", False, "a registry knob through `nros_zephyr_build::knob`"),
    ("packages/core/nros-node/build.rs", "env_opt_usize"):
        (0, "file", False, "a registry knob's stated value through `nros_zephyr_build::knob`"),
    ("packages/core/nros-node/build.rs", "env_opt_usize_laddered"):
        (0, "file", False, "a registry knob's stated value over a rung"),
    ("packages/core/nros-params/build.rs", "stated"):
        (0, "file", False, "a registry knob's stated value over a rung"),
    ("packages/core/nros-params/build.rs", "knob"):
        (0, "file", False, "a registry knob: stated, else declared, else builtin"),
    ("packages/rmw/zenoh/nros-rmw-zenoh/build.rs", "env_usize"):
        (0, "file", False, "a registry knob through `nros_zephyr_build::knob`"),
    ("packages/rmw/zenoh/nros-rmw-zenoh/build.rs", "env_usize_rung"):
        (0, "file", False, "a registry knob over a rung"),
    ("packages/rmw/zenoh/nros-rmw-zenoh/build.rs", "large_pool"):
        (0, "file", False, "a registry knob, the large-class pool read from its demand"),
    ("packages/rmw/xrce/nros-rmw-xrce/src/session.c", "xrce_env_lookup"):
        (0, "file", False, "the XRCE package's `getenv` (Linux and NuttX only)"),
}

# A read whose name the scan cannot resolve and that is not a forwarder, keyed
# on (file, enclosing fn, argument expression). The reason names where every
# name it reads comes from.
READERS = Exemptions(
    {
        ("packages/boards/nros-board-common/src/freertos_build.rs", "app_stack_bytes_from_build_env", "k"):
            "the env closure handed to `platform_config::knob_env`; the call's name (`NROS_MEMORY_APP_STACK_BYTES`) is judged as a forwarder call",
        ("packages/boards/nros-board-common/src/threadx_qemu_riscv64_build.rs", "app_stack_bytes_from_build_env_or", "k"):
            "the env closure handed to `platform_config::knob_env`; the call's name (`NROS_MEMORY_APP_STACK_BYTES`) is judged as a forwarder call",
        ("packages/boards/nros-board-common/src/threadx_sources.rs", "define_byte_pool", "k"):
            "the env closure handed to `platform_config::knob_env`; the call's name (`POOL_ENV`) is judged as a forwarder call",
        ("packages/boards/nros-board-freertos/build.rs", "main", "k"):
            "the env closures handed to `platform_config::knob_env`; each call's name is judged as a forwarder call",
        ("packages/boards/nros-board-mps2-an385/build.rs", "stack_bytes", "k"):
            "the env closure handed to `platform_config::knob_env`; the call's name (`STACK_KNOB`) is judged as a forwarder call",
        ("packages/platform/nros-platform-mps2-an385/build.rs", "main", "k"):
            "the env closure handed to `platform_config::knob_env`; the call's name (`KNOB`, `NROS_MEMORY_HEAP_BYTES`) is judged as a forwarder call",
        ("packages/platform/nros-platform-stm32f4/build.rs", "main", "k"):
            "the env closure handed to `platform_config::knob_env`; the call's name (`KNOB`, `NROS_MEMORY_HEAP_BYTES`) is judged as a forwarder call",
        ("packages/tooling/nros-knob-build/src/lib.rs", "emit", "k"):
            "a package's own `nros-knobs.toml` rows, read through the registry: the names are the rows (RFC-0140 D5)",
        ("packages/tooling/nros-knob-build/src/lib.rs", "emit", "name"):
            "a package's own `nros-knobs.toml` rows, read through `nros_zephyr_build::knob`: the names are the rows (RFC-0140 D5)",
        ("packages/tooling/nros-zephyr-build/src/lib.rs", "env_spelled", "k"):
            "the registry's generated rows (`KNOBS`, or an out-of-tree catalog): every spelling of one row",
        ("packages/tooling/nros-zephyr-build/src/lib.rs", "refuse_retired_knobs", "k"):
            "every retired spelling of the generated registry rows, read only to refuse it",
        ("packages/tooling/nros-zephyr-build/src/lib.rs", "refuse_retired_statement_env", "k"):
            "every retired build spelling of a statement row, read only to refuse it",
        ("packages/tooling/nros-zephyr-build/src/lib.rs", "refuse_retired_statement_env", "name"):
            "`RUN_TIME_ONLY_NAMES`: env rows (`NROS_LOCATOR`, `NROS_NODE_NAME`, ...) a build reads only to say they act at run time",
        ("packages/tooling/nros-platform-config/src/platform_config.rs", "executor_env_only", "k"):
            "the env closure of the ladder: `executor_env_key` returns a generated tenant name (a registry row)",
        ("packages/tooling/nros-platform-config/src/platform_config.rs", "executor_rung_opt", "k"):
            "the env closure of the ladder: `executor_env_key` returns a generated tenant name (a registry row)",
        ("packages/tooling/nros-platform-config/src/platform_config.rs", "memory", "k"):
            "the env closure of the ladder's memory tenant: generated names (registry rows)",
        ("packages/tooling/nros-platform-config/src/manifest.rs", "interpolate", "var"):
            "a descriptor's `{env:NAME}` / `{envpath:NAME}` token: each name is judged where the descriptor states it",
        ("packages/tooling/nros-platform-config/src/manifest.rs", "matches", "var"):
            "a descriptor's `if_env`: each name is judged where the descriptor states it",
        ("packages/rmw/zenoh/nros-zpico-build/src/runner.rs", "build_zenoh_pico_unified", "req.name"):
            "a descriptor's `required_env[].name`: each name is judged where the descriptor states it",
        ("packages/rmw/zenoh/nros-zpico-build/src/runner.rs", "build_zenoh_pico_unified", "env_var"):
            "a descriptor's `if_env`: each name is judged where the descriptor states it",
        ("packages/rmw/zenoh/nros-zpico-build/src/runner.rs", "build_zenoh_pico_unified", "env_def.env"):
            "a descriptor's `defines_env.*.env`: each name is judged where the descriptor states it",
        ("packages/rmw/zenoh/nros-zpico-build/src/runner.rs", "run", "key"):
            "`platform_config::wire_env_key`: a generated zenoh tenant name (a registry row)",
        ("packages/api/nros-c/build.rs", "cargo_feature_enabled", "env"):
            "`CARGO_FEATURE_<feature>`: cargo's",
        ("packages/api/nros-cpp/build.rs", "cargo_feature_enabled", "env"):
            "`CARGO_FEATURE_<feature>`: cargo's",
        ("packages/core/nros-log/build.rs", "family", "var"):
            "`CARGO_FEATURE_<feature>` of the log-level features: cargo's",
        ("packages/core/nros-rmw/build.rs", "main", "feature"):
            "a loop over two `CARGO_FEATURE_*` literals: cargo's",
        ("packages/core/nros-node/build.rs", "in_place_dispatch_trusted", "key"):
            "a closure called with two `DEP_NROS_RMW_*_DISPATCH` literals: cargo `links` metadata",
        ("packages/boards/nros-board-common/src/nuttx_ffi_build.rs", "per_build_sizes_includes", "key"):
            "a loop over `DEP_NROS_C_CONFIG_INCLUDE` / `DEP_NROS_CPP_CONFIG_INCLUDE`: cargo `links` metadata",
        ("packages/tooling/nros-build-helpers/src/shared.rs", "probe_rlib", "k"):
            "the closure of `rmw_dispatch_features`: two `DEP_NROS_RMW_*_DISPATCH` literals, cargo `links` metadata",
        ("packages/tooling/nros-build-paths/src/lib.rs", "retired_in_env", "k"):
            "the retired store variables (`RETIRED`), read only to refuse them naming `NROS_HOME`",
        ("packages/core/nros-macros/src/main_macro.rs", "build_main", "sp::ENV"):
            "`nros_orchestration_ir::session_properties::ENV` (`NROS_SESSION_PROPERTIES_RS`), the same name `packages/api/nros/build.rs` reads by constant, where it is judged",
        ("packages/core/nros-macros/src/main_macro.rs", "build_main", "#var"):
            "an emitted `option_env!` of `session_properties::ENV` (`NROS_SESSION_PROPERTIES_RS`), a dep-info edge for the read above",
        ("packages/rmw/cyclonedds/nros-rmw-cyclonedds-sys/build.rs", "forward_derived_knobs", "knob"):
            "a loop over `KNOBS`, registry rows read through `nros_zephyr_build::knob`",
    },
    what="dynamic read",
)
READER_NEIGHBOURS = [
    ("packages/tooling/nros-build-helpers/src/shared.rs", "selftest_neighbour", "name"),
    ("packages/core/nros-node/build.rs", "env_usize", "selftest"),
]

_PRIM_RS = re.compile(
    r"(?:\benv::var_os|\benv::var|\boption_env!|(?<![A-Za-z0-9_!:])env!|\bgetenv|\benv_lookup)\s*\(")
_PRIM_C = re.compile(r"(?:\bstd::)?\b(?:secure_getenv|getenv)\s*\(")
_C_DEFINE = re.compile(r'^\s*#\s*define\s+([A-Za-z_][A-Za-z0-9_]*)\s+"([A-Za-z_][A-Za-z0-9_]*)"\s*$', re.MULTILINE)
_C_CONST = re.compile(
    r'\b(?:static\s+)?(?:constexpr\s+)?(?:const\s+)?char\s*(?:const\s*)?\*?\s*(?:const\s+)?'
    r'([A-Za-z_][A-Za-z0-9_]*)\s*(?:\[\s*\])?\s*=\s*"([A-Za-z_][A-Za-z0-9_]*)"\s*;')
_FN_C = re.compile(r"\b([A-Za-z_][A-Za-z0-9_]*)\s*\([^;{)]*\)\s*(?:const\s*)?(?=\{)")
_LIT = re.compile(r'\s*(?:c|b|br|cr)?"([A-Za-z_][A-Za-z0-9_]*)(?:\\0)?"\s*$')
_FORMAT = re.compile(r'\s*&?\s*format!\s*\(\s*"([A-Za-z0-9_{}]*)"')


# --- the population ----------------------------------------------------------------

def in_scope(rel):
    if rel.startswith(IN_SCOPE_AGAIN):
        pass
    elif rel.startswith(tuple(OUT_OF_SCOPE)):
        return False
    parts = rel.split("/")[:-1]
    return not any(p in TEST_PARTS for p in parts)


def sources():
    return [f for f in file_kinds.files_of_kind("rust", "c-family") if in_scope(f)]


def lang_of(rel):
    if rel.endswith(".rs"):
        return "rust"
    return "c" if rel.endswith(".c") else "cpp"


# --- the scan ----------------------------------------------------------------------

def _args(code, code_s, i):
    """The top-level arguments from offset `i` (just past `(`) to the closing paren."""
    out, depth, start = [], 0, i
    for k in range(i, len(code_s)):
        ch = code_s[k]
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            if depth == 0:
                out.append(code[start:k])
                return out
            depth -= 1
        elif ch == "," and depth == 0:
            out.append(code[start:k])
            start = k + 1
    out.append(code[start:])
    return out


def _resolve_expr(expr, local, tree, c_consts):
    """(name, expression) -- `name` None when the expression is not readable.
    A `format!` literal resolves to a PATTERN with `<N>` per placeholder."""
    e = " ".join(expr.split())
    for strip in (".as_ptr()", ".as_str()", ".as_ref()", ".to_string()"):
        e = e.removesuffix(strip)
    e = e.lstrip("&*").strip()
    m = _LIT.match(e)
    if m:
        return m.group(1), e
    m = _FORMAT.match(e)
    if m:
        return re.sub(r"\{[^{}]*\}", "<N>", m.group(1)), e
    if e in c_consts:
        return c_consts[e], e
    return fp._resolve(e, local, tree), e


def c_constants(text):
    code = comments.strip_comments(text, "c")
    out = {m.group(1): m.group(2) for m in _C_DEFINE.finditer(code)}
    out.update({m.group(1): m.group(2) for m in _C_CONST.finditer(code)})
    return out


def _calls(rel, lang, forwarders):
    """[(regex, arg index, label)] -- the read primitives, then every forwarder
    whose scope reaches `rel`."""
    out = [(_PRIM_RS if lang == "rust" else _PRIM_C, 0, None)]
    for (where, fn), (arg, scope, qualified, _) in forwarders.items():
        if scope == "file" and rel != where:
            continue
        if (where.endswith(".rs")) != (lang == "rust"):
            continue
        head = r"(?:[A-Za-z_][A-Za-z0-9_]*::)+" if qualified else r"(?:[A-Za-z_][A-Za-z0-9_]*::)*"
        out.append((re.compile(r"(?<![A-Za-z0-9_])" + head + re.escape(fn) + r"\s*\("), arg, fn))
    return out


def scan_reads(rel, text, local, tree, forwarders=None):
    """[(rel, line, fn, call, expr, name)] for every read primitive and every
    forwarder call."""
    forwarders = FORWARDERS if forwarders is None else forwarders
    lang = lang_of(rel)
    code = comments.strip_comments(text, lang)
    code_s = comments.strip_comments(text, lang, strings=True)
    if lang == "rust":
        code_s = per_item.rust_cfg_test_blank(code_s)
        fns = per_item.blocks(code_s, fp._FN)
        c_consts = {}
    else:
        fns = per_item.blocks(code_s, _FN_C)
        c_consts = c_constants(text)
    out = []
    for rx, idx, label in _calls(rel, lang, forwarders):
        for m in rx.finditer(code_s):
            before = code_s[max(0, m.start() - 40):m.start()]
            if re.search(r"\bfn\s+$", before):
                continue  # a definition or an `extern` declaration, not a call
            args = _args(code, code_s, m.end())
            if lang != "rust":
                if re.match(r"\s*(?:const\s+)?char\b", args[0]):
                    continue  # a C prototype
                if re.search(r"\b(?:char|auto|const|inline)\s*\*?\s*$", before):
                    continue  # a declaration `char *getenv(...)`
                if re.search(r"\b(?:uint64_t|int|bool|void|static)\s*$", before):
                    continue  # a definition `uint64_t env_u64(...)`
            arg = args[idx] if idx < len(args) else ""
            name, expr = _resolve_expr(arg, local, tree, c_consts)
            enclosing = [f for f in fns if f[1] < m.start() < f[2]]
            fn = max(enclosing, key=lambda f: f[1])[0].group(1) if enclosing else "<top>"
            word = label or m.group(0).rstrip("( \t").split("::")[-1]
            out.append((rel, per_item.line_of(text, m.start()), fn, word, expr, name))
    return out


_READ_HINT = re.compile(r"getenv|env::var|env!|" + "|".join(sorted({re.escape(fn) for _, fn in FORWARDERS})))


def scan_tree(files):
    """(reads, watches, descriptor names, tree-wide `&str` constants)."""
    crate_dirs = fp.tracked_crate_dirs()
    texts, local, tree = {}, {}, {}
    for rel in files:
        try:
            text = (REPO / rel).read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        texts[rel] = text
        if rel.endswith(".rs") and "const" in text:
            defs = fp.const_defs(text)
            fp._merge(local.setdefault(fp.crate_of(rel, crate_dirs), {}), defs)
            fp._merge(tree, defs)
    reads, watches = [], []
    for rel, text in texts.items():
        crate = fp.crate_of(rel, crate_dirs)
        if _READ_HINT.search(text):
            reads += scan_reads(rel, text, local.get(crate, {}), tree)
        if rel.endswith(".rs") and "rerun-if-env-changed=" in text:
            watches += fp.scan_rust(rel, text, local.get(crate, {}), tree)
    manifests = []
    for rel in descriptor_files():
        manifests += descriptor_names(rel, (REPO / rel).read_text(encoding="utf-8"))
    return reads, watches, manifests, tree


_TOKEN = re.compile(r"\{env(?:path)?:([A-Za-z_][A-Za-z0-9_]*)\}")


def descriptor_files():
    """Every tracked platform, RMW and board descriptor (the zenoh-pico build
    script and the platform-config interpolator read the names they state)."""
    return sorted(set(fp.tracked_platform_manifests())
                  | set(file_kinds.files_of_kind("board-descriptor")))


def descriptor_names(rel, text):
    """[(rel, name)] of every environment variable a descriptor tells a build
    script to read: `rerun_if_env_changed`, `required_env[].name`, `if_env`,
    `defines_env.*.env`, and `{env:NAME}` / `{envpath:NAME}` tokens."""
    out = []

    def walk(v, key=None):
        if isinstance(v, dict):
            for k, x in v.items():
                if k == "if_env" and isinstance(x, str):
                    out.append((rel, x))
                elif k == "defines_env" and isinstance(x, dict):
                    out.extend((rel, d["env"]) for d in x.values()
                               if isinstance(d, dict) and "env" in d)
                elif k == "required_env" and isinstance(x, list):
                    out.extend((rel, d["name"]) for d in x if isinstance(d, dict) and "name" in d)
                elif k == "rerun_if_env_changed" and isinstance(x, list):
                    out.extend((rel, n) for n in x if isinstance(n, str))
                else:
                    walk(x, k)
        elif isinstance(v, list):
            for x in v:
                walk(x, key)
        elif isinstance(v, str):
            out.extend((rel, n) for n in _TOKEN.findall(v))

    walk(tomllib.loads(text))
    return out


# --- what a name is ----------------------------------------------------------------

class Names:
    """Every name the registry, the index and the exemptions give a home."""

    def __init__(self, reg, resources, exempt):
        self.owner = {}  # spelling -> package file, for package-owned rows
        self.knob = set()
        self.env = set()
        self.env_patterns = []
        core = CORE_REGISTRY
        for k in reg["knob"]:
            spells = {"NROS_" + k["id"], "CONFIG_NROS_" + k["id"], "NROS_OVERRIDE_" + k["id"],
                      *(e["name"] for e in k["retired_entries"])}
            self.knob |= spells
            if k.get("file") and k["file"] != core:
                for s in spells:
                    self.owner[s] = k["file"]
        for s in reg["statement"]:
            self.knob |= {x for x in (s.get("carrier"), s.get("kconfig")) if x}
            self.knob |= {e["name"] for e in s["retired_entries"]}
        for h in reg.get("kconfig", []):
            self.knob.add(h["symbol"])
            self.knob |= {e["name"] for e in h["retired_entries"]}
        for e in reg["env"]:
            if e.get("pattern") or "<N>" in e["name"]:
                rx = re.compile("^" + re.escape(e["name"]).replace(re.escape("<N>"), "[A-Za-z0-9_]+") + "$")
                self.env_patterns.append((e["name"], rx))
            else:
                self.env.add(e["name"])
            retired = {x["name"] for x in e["retired_entries"]}
            self.knob |= retired  # a retired run spelling, refused where read
            if e.get("file") and e["file"] != core:
                self.owner[e["name"]] = e["file"]
                for s in retired:
                    self.owner[s] = e["file"]
        self.resources = set(resources)
        self.exempt = set(exempt)

    def env_row(self, name):
        if name in self.env:
            return name
        if "<N>" in name:
            return name if any(p == name for p, _ in self.env_patterns) else None
        for p, rx in self.env_patterns:
            if rx.match(name):
                return p
        return None

    def toolchain(self, name):
        if name in TOOLCHAIN:
            return True
        return any(k.endswith("*") and name.startswith(k[:-1]) for k in TOOLCHAIN)

    def home(self, name):
        """'row' | 'env-row' | 'resource' | 'exempt' | 'toolchain' | None."""
        if name in self.knob:
            return "row"
        if self.env_row(name):
            return "env-row"
        if name in self.resources:
            return "resource"
        if name in self.exempt:
            return "exempt"
        if self.toolchain(name):
            return "toolchain"
        return None


def is_core(rel):
    return not rel.startswith(PACKAGE_ROOTS)


def verdicts(reads, watches, manifests, names, readers=None, unresolved_ex=None,
             forwarders=None):
    """[(category, name, rel, line, what)] -- every bypass in the tree."""
    readers = readers if readers is not None else READERS
    forwarders = FORWARDERS if forwarders is None else forwarders
    unresolved_ex = unresolved_ex if unresolved_ex is not None else fp.UNRESOLVED_EXEMPTIONS
    out = []

    def judge(rel, line, name, kind):
        home = names.home(name)
        if name in names.owner and is_core(rel):
            out.append(("package-owned", name, rel, line,
                        f"core code reads `{name}`, which "
                        f"{names.owner[name]} declares (RFC-0140 D2)"))
            return
        if home is None:
            out.append(("unregistered", name, rel, line,
                        f"{kind} of `{name}`: no registry row, resource row, exemption or "
                        "toolchain variable spells it"))
            return
        if home == "env-row" and kind == "read":
            out.append(("env-row", names.env_row(name), rel, line,
                        f"read of the env row `{names.env_row(name)}` outside nros-env "
                        "(RFC-0140 D11: read it through `nros_env::get` / `<nros/env.h>`)"))

    for rel, line, fn, word, expr, name in reads:
        if name is None:
            if (rel, fn) in forwarders or (rel, word) in forwarders:
                continue  # inside a forwarder, or a call of it in its own file
            if not readers.covers((rel, fn, expr)):
                out.append(("dynamic", f"<{fn}: {expr}>", rel, line,
                            f"`{word}({expr})` in `{fn}`: the name is not readable here; "
                            "list it in READERS with where its callers' names come from"))
            continue
        judge(rel, line, name, "read")
    for w in watches:
        if w.name is None:
            if not unresolved_ex.covers((w.rel, w.fn, w.expr)):
                out.append(("dynamic", f"<{w.fn}: {w.expr}>", w.rel, w.line,
                            f"`rerun-if-env-changed={{{w.expr}}}` in `{w.fn}`: unreadable "
                            "(check-path-env-fingerprints' UNRESOLVED_EXEMPTIONS is its home)"))
            continue
        judge(w.rel, w.line, w.name, "watch")
    for rel, name in manifests:
        judge(rel, 0, name, "watch")
    return out


# --- the baseline ------------------------------------------------------------------

CATEGORIES = ("unregistered", "package-owned", "env-row", "dynamic")


def load_baseline(path=BASELINE, text=None):
    """({(category, name): {files}}, problems)."""
    if text is None and not path.is_file():
        return {}, []
    doc = tomllib.loads(text if text is not None else path.read_text())
    problems, base = [], {}
    for i, e in enumerate(doc.get("bypass", [])):
        where = f"[[bypass]] #{i + 1} ({e.get('name', '?')})"
        if e.get("category") not in CATEGORIES:
            problems.append(f"{where}: `category` is one of {list(CATEGORIES)}")
            continue
        if not isinstance(e.get("reason"), str) or not e["reason"].strip():
            problems.append(f"{where}: an entry with an empty reason fails -- say what "
                            "removes the bypass")
        files = e.get("files") or []
        if not files:
            problems.append(f"{where}: lists no file")
        key = (e["category"], e.get("name"))
        if key in base:
            problems.append(f"{where}: `{key[1]}` ({key[0]}) is listed twice")
        base[key] = set(files)
    n_entries, n_sites = len(base), sum(len(v) for v in base.values())
    for field, n in (("baseline_entries", n_entries), ("baseline_sites", n_sites)):
        if doc.get(field) != n:
            problems.append(f"`{field} = {doc.get(field)}` but the file holds {n}; the number "
                            "only goes down -- lower it with every fix (a new bypass is never "
                            "added here: register the name, or route the read through nros-env)")
    return base, problems


def compare(found, base):
    """Problems: a bypass the baseline does not hold, and a baseline file that
    no longer reads its name."""
    problems = []
    now = defaultdict(set)
    for cat, name, rel, line, what in found:
        now[(cat, name)].add(rel)
        if rel not in base.get((cat, name), set()):
            problems.append(f"  {rel}:{line}: {what}")
    for key, files in sorted(base.items()):
        for rel in sorted(files - now.get(key, set())):
            problems.append(f"  {BASELINE.relative_to(REPO)}: [[bypass]] `{key[1]}` ({key[0]}) "
                            f"lists {rel}, which no longer reads it -- delete it from the entry "
                            "and lower the counts")
    return problems


def render_baseline(found, reasons):
    """The baseline file text for `found`, `reasons(category, name)` giving each
    entry's reason (`--regenerate` passes the file's own)."""
    by = defaultdict(set)
    for cat, name, rel, _, _ in found:
        by[(cat, name)].add(rel)
    lines = [
        "# The ratchet baseline of `just check config-reads-through-registry` (RFC-0140 G3;",
        "# phase-581 W11): every environment read that does not yet go through the registry,",
        "# one entry per (category, name) with the exact files that read it. A read in a file",
        "# an entry does not list fails, and so does a listed file that no longer reads it.",
        "# `baseline_entries` and `baseline_sites` only go down; phase-581 W15 empties this",
        "# file and deletes it. Categories:",
        "#   unregistered   no registry row, resource row, exemption or toolchain variable",
        "#   package-owned  core code reads a name a package's nros-knobs.toml declares",
        "#   env-row        a read of an `env` row outside nros-env (RFC-0140 D11)",
        "#   dynamic        the name is not readable at the read site",
        "",
        f"baseline_entries = {len(by)}",
        f"baseline_sites = {sum(len(v) for v in by.values())}",
    ]
    for (cat, name), files in sorted(by.items()):
        lines += ["", "[[bypass]]", f'category = "{cat}"', f"name = {_q(name)}",
                  f"reason = {_q(reasons(cat, name))}", "files = ["]
        lines += [f"    {_q(f)}," for f in sorted(files)]
        lines.append("]")
    return "\n".join(lines) + "\n"


def _q(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


# --- self-test ---------------------------------------------------------------------

def self_test(names, tree):
    # 1. a bypassing `getenv` in a C file, of a name nobody registered.
    c = 'int f(void) { const char *v = getenv("NROS_SELFTEST_BYPASS"); return v != 0; }\n'
    r = scan_reads("packages/rmw/zenoh/selftest.c", c, {}, tree)
    got = verdicts(r, [], [], names, readers=Exemptions({}, what="t"),
                   unresolved_ex=Exemptions({}, what="t"))
    assert any(g[0] == "unregistered" and g[1] == "NROS_SELFTEST_BYPASS"
               and g[2] == "packages/rmw/zenoh/selftest.c" for g in got), \
        f"self-test: the planted getenv was not named: {got}"
    # 2. an unknown `rerun-if-env-changed=NROS_X` in a build script.
    rs = ('fn main() {\n    println!("cargo:rerun-if-env-changed=NROS_X");\n'
          '    println!("cargo::rerun-if-env-changed=OUT_DIR");\n}\n')
    w = fp.scan_rust("packages/boards/selftest/build.rs", rs, {}, tree)
    got = verdicts([], w, [], names, readers=Exemptions({}, what="t"),
                   unresolved_ex=Exemptions({}, what="t"))
    assert [(g[0], g[1], g[2]) for g in got] == \
        [("unregistered", "NROS_X", "packages/boards/selftest/build.rs")], \
        f"self-test: the planted watch was not named alone: {got}"
    # 3. negative control: a CORE file reading a zenoh package knob by hand fails;
    #    the same read in the zenoh package does not.
    zen = sorted(n for n, f in names.owner.items()
                 if n.startswith("NROS_ZENOH_") and "/zenoh/" in f)
    assert zen, "self-test: no package-owned NROS_ZENOH_* name in the registry"
    rs = f'pub fn f() -> bool {{ std::env::var("{zen[0]}").is_ok() }}\n'
    for rel, want in (("packages/core/nros-node/src/selftest.rs", True),
                      ("packages/rmw/zenoh/nros-rmw-zenoh/src/selftest.rs", False)):
        got = verdicts(scan_reads(rel, rs, {}, tree), [], [], names,
                       readers=Exemptions({}, what="t"), unresolved_ex=Exemptions({}, what="t"))
        hit = any(g[0] == "package-owned" and g[1] == zen[0] and g[2] == rel for g in got)
        assert hit == want, f"self-test: package-owned read in {rel}: want {want}, got {got}"
    # 4. an env row read outside nros-env is a bypass; a registered build knob is
    #    not; a toolchain variable is not; a constant resolves; a declaration is
    #    not a call; a `#[cfg(test)]` read is not counted; a format! is a pattern.
    rs = ('const E: &str = "NROS_ENTRY_SPIN_MS";\n'
          'unsafe extern "C" { fn getenv(name: *const u8) -> *const u8; }\n'
          'fn g() { let _ = std::env::var(E); let _ = env!("CARGO_PKG_NAME");\n'
          '  let _ = std::env::var(format!("NROS_BRIDGE_{n}_DOMAIN")); }\n'
          '#[cfg(test)]\nmod t { fn h() { let _ = std::env::var("NROS_SELFTEST_IN_TEST"); } }\n')
    loc = fp.const_defs(rs)
    got = verdicts(scan_reads("examples/linux/rust/selftest/src/main.rs", rs, loc, tree), [], [],
                   names, readers=Exemptions({}, what="t"), unresolved_ex=Exemptions({}, what="t"))
    assert sorted((g[0], g[1]) for g in got) == \
        [("env-row", "NROS_BRIDGE_<N>_DOMAIN"), ("env-row", "NROS_ENTRY_SPIN_MS")], \
        f"self-test: env-row / toolchain / const / cfg(test) read wrong: {got}"
    # 5. a forwarder moves the check to its callers: a literal at a call of
    #    `nros_build_paths::env_path` is judged, and the forwarder's own
    #    parameter read is not a dynamic read.
    rs = ('fn f() { let _ = nros_build_paths::env_path("NROS_SELFTEST_FWD"); }\n'
          'pub fn env_path(env_name: &str) -> Option<u8> { std::env::var(env_name).ok(); None }\n')
    fwd = {("packages/tooling/nros-build-paths/src/lib.rs", "env_path"): (0, "tree", False, "t")}
    for rel in ("packages/boards/selftest/build.rs", "packages/tooling/nros-build-paths/src/lib.rs"):
        got = verdicts(scan_reads(rel, rs, {}, tree, fwd), [], [], names,
                       readers=Exemptions({}, what="t"), unresolved_ex=Exemptions({}, what="t"),
                       forwarders=fwd)
        want = [("unregistered", "NROS_SELFTEST_FWD", rel)]
        if rel.startswith("packages/boards/"):
            want.append(("dynamic", "<env_path: env_name>", rel))
        assert sorted((g[0], g[1], g[2]) for g in got) == sorted(want), \
            f"self-test: forwarder read wrong in {rel}: {got}"
    # 6. the baseline: a new file fails, a stale file fails, counts are held.
    found = [("unregistered", "NROS_A", "a.rs", 1, "x")]
    new = compare(found, {})
    assert new and "a.rs:1" in new[0], f"self-test: a new bypass was not named: {new}"
    assert not compare(found, {("unregistered", "NROS_A"): {"a.rs"}}), \
        "self-test: a baselined bypass was named"
    stale = compare([], {("unregistered", "NROS_A"): {"a.rs"}})
    assert stale and "no longer reads it" in stale[0], stale
    _, probs = load_baseline(text='baseline_entries = 1\nbaseline_sites = 1\n[[bypass]]\n'
                                  'category = "unregistered"\nname = "NROS_A"\nreason = " "\n'
                                  'files = ["a.rs"]\n')
    assert any("empty reason" in p for p in probs), probs
    _, probs = load_baseline(text='baseline_entries = 2\nbaseline_sites = 1\n[[bypass]]\n'
                                  'category = "unregistered"\nname = "NROS_A"\nreason = "y"\n'
                                  'files = ["a.rs"]\n')
    assert any("baseline_entries = 2" in p for p in probs), probs


# --- main ----------------------------------------------------------------------------

def exempt_names():
    doc = tomllib.loads(EXEMPTIONS.read_text())
    return {e["name"] for e in doc.get("exempt", []) if e.get("list") != "kconfig"}


def main(argv):
    reg = kr.registry()
    names = Names(reg, cn.resource_vars(), exempt_names())
    files = sources()
    reads, watches, manifests, tree = scan_tree(files)
    try:
        self_test(names, tree)
    except AssertionError as e:
        print(f"check-config-reads-through-registry: SELF-TEST FAILED: {e}", file=sys.stderr)
        return 1
    found = verdicts(reads, watches, manifests, names)
    if "--list" in argv:
        for g in sorted(found, key=lambda g: (g[0], g[1], g[2])):
            print(f"{g[0]}\t{g[1]}\t{g[2]}:{g[3]}")
        return 0
    if "--regenerate" in argv:
        # Drop-only: keeps every reason, removes what the tree no longer
        # reads, and never adds -- a new bypass is fixed, not baselined.
        doc = tomllib.loads(BASELINE.read_text())
        why = {(e["category"], e["name"]): e["reason"] for e in doc.get("bypass", [])}
        base, _ = load_baseline()
        kept = [g for g in found if g[2] in base.get((g[0], g[1]), set())]
        BASELINE.write_text(render_baseline(kept, lambda c, n: why[(c, n)]))
        print(f"check-config-reads-through-registry: wrote {BASELINE.relative_to(REPO)}")
        return 0
    problems = [f"  {p}" for p in TOOLCHAIN_PROBLEMS()]
    problems += [f"  {p}" for p in READERS.check(READER_NEIGHBOURS)]
    base, bp = load_baseline()
    problems += [f"  {p}" for p in bp]
    problems += compare(found, base)
    problems += [f"  READERS: {k!r} names no dynamic read any more -- delete it"
                 for k in READERS.stale()]
    if problems:
        print("check-config-reads-through-registry: FAILED (RFC-0140 G3: every environment "
              "read names a registry row, a resource row, an exemption or a toolchain "
              "variable; core reads no package-owned name; env rows are read through "
              "nros-env)", file=sys.stderr)
        print("\n".join(problems), file=sys.stderr)
        return 1
    by_cat = defaultdict(int)
    for g in found:
        by_cat[g[0]] += 1
    cats = ", ".join(f"{by_cat[c]} {c}" for c in CATEGORIES)
    print(f"check-config-reads-through-registry: OK ({len(files)} files, {len(reads)} reads, "
          f"{len(watches) + len(manifests)} watches; {len(found)} baselined bypassing reads "
          f"({cats}) in {len(base)} entries / {sum(len(v) for v in base.values())} files; "
          "self-test planted a getenv, a watch, a forwarder call and a core NROS_ZENOH_* "
          "read, all named)")
    return 0


def TOOLCHAIN_PROBLEMS():
    return [f"TOOLCHAIN `{k}` carries no reason" for k, r in TOOLCHAIN.items() if not r.strip()]


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
