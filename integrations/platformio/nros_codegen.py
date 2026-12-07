# Phase 212.H.6 — PlatformIO pre-build hook (HOOKLESS vendor path).
#
# Runs BEFORE PIO's library resolver so the baked tree from
# `nros codegen-system --ahead-of-vendor` is visible to the framework
# (zephyr / espidf / arduino) as ordinary sources + include dirs.
#
# Required env / build_flags:
#   build_flags = -DNROS_BRINGUP_NAME=<bringup-pkg-name>
# Optional env:
#   NROS_CLI          — explicit path to `nros` binary
#   NROS_WORKSPACE    — explicit path to workspace root (default = PROJECT_DIR)
#
# Everything above the `_UNDER_SCONS` block at the bottom is plain Python with
# no PlatformIO `env`, so `scripts/check-platformio-codegen-anchor.py` imports
# this file and drives the codegen version anchor directly.
import os
import re
import shutil
import subprocess
import sys

# The runtime's own declaration of the codegen versions it accepts, relative to
# a nano-ros tree root: one line, `<min> <max>` (issue 3148). The same file
# cmake (`NanoRosCodegenRange.cmake`), the CLI guard and the gates read, by the
# same rule. An installed tree carries it too: a `lib_deps` clone is the whole
# repository, and the toolchain's `share/nano-ros` stages `packages/core` whole.
CODEGEN_RANGE_FILE = os.path.join(
    "packages", "core", "nros-core", "src", "codegen_version.range")

_SEPARATORS = " \t\r\n"
_U32_MAX = 0xFFFFFFFF


def parse_range(text):
    """`(min, max)`, or `None` when malformed: not exactly two unsigned decimal
    integers that fit a u32, separated by spaces, tabs, CRs and newlines, with
    min <= max. The rule every reader shares (issue 3148); this hook keeps its
    own copy because an installed library may not ship `scripts/`, and
    `just check platformio-codegen-anchor` runs it over the shared case table.
    """
    toks, cur = [], ""
    for ch in text:
        if ch in _SEPARATORS:
            if cur:
                toks.append(cur)
                cur = ""
            continue
        if not ("0" <= ch <= "9"):
            return None
        cur += ch
    if cur:
        toks.append(cur)
    if len(toks) != 2:
        return None
    lo, hi = int(toks[0]), int(toks[1])
    if lo > _U32_MAX or hi > _U32_MAX or lo > hi:
        return None
    return lo, hi


def _note(msg):
    sys.stderr.write("[nros] %s\n" % msg)


def accepted_range(tree):
    """`("ok", (min, max))`, `("absent", None)` or `("malformed", None)` for the
    range the runtime at `tree` accepts. Absent is "not checked"; a file that is
    there but unreadable or not two integers is the tree's own defect, refused.
    """
    src = os.path.join(tree, CODEGEN_RANGE_FILE)
    if not os.path.exists(src):
        return "absent", None
    try:
        with open(src, encoding="utf-8") as f:
            body = f.read()
    except (OSError, UnicodeDecodeError):
        return "malformed", None
    rng = parse_range(body)
    return ("ok", rng) if rng else ("malformed", None)


def emitted_version(nros):
    """The codegen version `nros --codegen-version` prints, or `None` when the
    binary cannot answer (a CLI predating the flag, a crash, non-numeric text).
    """
    try:
        out = subprocess.run([nros, "--codegen-version"], capture_output=True,
                             text=True, check=False)
    except OSError:
        return None
    text = out.stdout.strip()
    if out.returncode != 0 or not re.fullmatch(r"[0-9]+", text):
        return None
    return int(text)


def assert_codegen_accepted(nros, tree):
    """Refuse, before the bake, a CLI whose codegen this library's runtime does
    not accept.

    The contract is cmake's `_nros_bootstrap_codegen_assert_accepted`: a side
    that cannot answer is not a mismatch, so the build continues -- but here it
    prints which side it could not check (GL-0052). A malformed range file is
    refused (issue 3148). Returns `True` when checked and accepted, `False` when
    not checked; raises `SystemExit` on a mismatch or a malformed range.
    """
    if tree is None:
        _note("codegen version not checked: could not locate the nano-ros "
              "library this hook belongs to")
        return False
    status, rng = accepted_range(tree)
    src = os.path.join(tree, CODEGEN_RANGE_FILE)
    if status == "absent":
        _note("codegen version not checked: %s is absent" % src)
        return False
    if status != "ok":
        sys.stderr.write(
            "[nros] %s is malformed: it must hold exactly `<min> <max>`, two "
            "integers with min <= max. It is this nano-ros library's own "
            "declaration of the codegen versions it accepts, so the build stops "
            "rather than guess.\n" % src)
        raise SystemExit(1)
    lo, hi = rng
    emits = emitted_version(nros)
    if emits is None:
        _note("codegen version not checked: %s does not answer "
              "`--codegen-version` (this library accepts %d..%d)"
              % (nros, lo, hi))
        return False
    if emits < lo or emits > hi:
        sys.stderr.write(
            "[nros] the `nros` CLI emits a codegen version this nano-ros "
            "library cannot use.\n"
            "  CLI:               %s\n"
            "  it emits codegen:  %d\n"
            "  this tree accepts: %d..%d\n"
            "  tree:              %s\n"
            "\n"
            "Code generated by this CLI would not compile against this "
            "library. Point the hook at the CLI that matches it:\n"
            "  NROS_CLI=<path to nros> pio run\n"
            "or install the nano-ros release this library came from, so its "
            "`nros` is the one found first.\n" % (nros, emits, lo, hi, tree))
        raise SystemExit(1)
    return True


def nros_bin(environ=os.environ):
    # The `nros` CLI, in the order every other front door uses (RFC-0103 D6):
    # `$NROS_CLI`, then PATH, then the checkout named by `$NROS_REPO_DIR` (the
    # one env name for the root), then the store front `$NROS_HOME/bin/nros`.
    nano_ros_root = environ.get("NROS_REPO_DIR")
    in_tree = (os.path.join(nano_ros_root, "packages", "cli", "target",
                            "release", "nros") if nano_ros_root else None)
    store = environ.get("NROS_HOME") or os.path.expanduser("~/.nros")
    return (environ.get("NROS_CLI")
            or shutil.which("nros")
            or (in_tree if in_tree and os.path.isfile(in_tree) else None)
            or os.path.join(store, "bin", "nros"))


try:
    Import  # noqa: F821 — defined only when SCons runs this file
    _UNDER_SCONS = True
except NameError:
    _UNDER_SCONS = False

if _UNDER_SCONS:
    Import("env")  # noqa: F821 — PlatformIO injects `env`

    def _library_root():
        # The library this hook belongs to IS the runtime the image compiles
        # (`library.json`'s `includeDir`), so the range comes from there --
        # located from where this hook sits, as cmake derives its tree from its
        # own module's location, never from an inherited `$NROS_REPO_DIR`
        # (issue 1280's class: that names whichever checkout exported it).
        try:
            Import("pio_lib_builder")  # noqa: F821
            return pio_lib_builder.path  # noqa: F821
        except Exception:
            pass
        try:
            here = os.path.dirname(os.path.abspath(__file__))
        except NameError:
            return None
        return os.path.dirname(os.path.dirname(here))

    def _bringup_name():
        for f in env.get("BUILD_FLAGS", []):  # noqa: F821
            if isinstance(f, str) and "NROS_BRINGUP_NAME=" in f:
                return f.split("NROS_BRINGUP_NAME=", 1)[1].strip().strip('"')
        return os.environ.get("NROS_BRINGUP_NAME", "")

    def _run_codegen():
        bringup = _bringup_name()
        if not bringup:
            sys.stderr.write("[nros] NROS_BRINGUP_NAME unset; skipping codegen\n")
            return None
        nros = nros_bin()
        if not nros or not os.path.isfile(nros):
            sys.stderr.write("[nros] nros CLI not found; run `just setup-cli` + `source ./activate.sh` (Phase 218)\n")
            sys.exit(1)
        # Before the bake: a refused CLI must not write a tree first.
        assert_codegen_accepted(nros, _library_root())
        workspace = os.environ.get("NROS_WORKSPACE", env["PROJECT_DIR"])  # noqa: F821
        out_dir = os.path.join(env["PROJECT_BUILD_DIR"], env["PIOENV"], "nros-system")  # noqa: F821
        os.makedirs(out_dir, exist_ok=True)
        # Issue 1396 — three defects in one command line, none of which this script
        # could ever have reported:
        #
        #   * `--ahead-of-vendor` is a value_enum (`pio` | `px4`) and REQUIRES its
        #     value. Passed bare it swallowed the next token and clap rejected the
        #     whole invocation, so this hook has never once run to completion.
        #   * `--framework` is not a flag `codegen-system` defines. The bake reads
        #     the framework from the workspace, not from PIO.
        #   * `--target platformio` named an `[image.*]` / `[deploy.*]` block no
        #     bringup declares, and an unknown block is taken SILENTLY: the sched task
        #     resolver answers with the host's table (issue 1312). The question a
        #     framework hook can actually answer is which image claims the
        #     application directory — `--for-entry`, the same spelling the ESP-IDF
        #     shim uses for the IDF project dir. An entry no image claims degrades
        #     to exactly these defaults, with a note printed by the CLI.
        cmd = [nros, "codegen-system", "--ahead-of-vendor", "pio",
               "--workspace", workspace, "--bringup", bringup,
               "--for-entry", env["PROJECT_DIR"],  # noqa: F821
               "--out", out_dir]
        sys.stderr.write("[nros] %s\n" % " ".join(cmd))
        # No `except` here. The swallow this replaced said "continuing — verb may
        # not yet exist", which stopped being true when Phase 212.E shipped
        # `codegen-system`; what it hid afterwards was this script's own broken
        # argv. A bake that does not run leaves the image with no baked config, so
        # failing the PIO build is the honest outcome.
        subprocess.check_call(cmd)
        return out_dir

    _out = _run_codegen()
    if _out:
        env.Append(CPPPATH=[os.path.join(_out, "include")])  # noqa: F821
        src_dir = os.path.join(_out, "src")
        if os.path.isdir(src_dir):
            env.Append(SRC_FILTER=["+<%s/*>" % src_dir])  # noqa: F821
