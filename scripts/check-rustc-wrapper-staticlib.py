#!/usr/bin/env python3
"""A `staticlib` never comes out of the sccache cache — issue 1646 — and
neither does a crate that bundles a native static library — issue 2798.

sccache keys a rustc call on its sources, its direct `--extern` rlibs and its
`-l static=` libs. A staticlib bundles its TRANSITIVE closure, including the
native objects a dependency's build script compiled, and rustc reaches those
through `-L dependency=`, which sccache does not hash. So after a C edit in
`zpico-sys`'s build script, `libnros_cpp.a` came back from the cache holding
the OLD object while cargo reported the unit rebuilt.

Issue 2798 is the same miss one crate type down: a build script's
`-l static=NAME` (no `-bundle`) copies `libNAME.a` into the crate's rlib, and a
C edit that rebuilds the archive moves nothing sccache keys on, so a hit served
`nros-board-threadx`'s rlib with the pre-edit platform port inside.

`scripts/bin/rustc-wrapper/sccache` (the shim) runs a staticlib-emitting or
native-bundling rustc call directly and hands everything else to the real sccache. This gate holds
the two halves of that:

1. THE SHIM ROUTES CORRECTLY — driven, not read: a fake `sccache` and a fake
   `rustc` record which one ran, for every `--crate-type` spelling, a C compile
   (cc-rs prefixes the wrapper to the C compiler), and a host with no sccache.
2. EVERY PRODUCER POINTS AT THE SHIM — each `RUSTC_WRAPPER` assignment in a
   just file, a workflow / composite action, a shell script or a CMake file
   that names sccache must name the shim. A bare `RUSTC_WRAPPER=sccache` is the
   defect, re-armed.
3. ONE CONFIGURE STEP (issue 2930) — no workflow or composite action starts an
   sccache server itself. `scripts/ci/sccache-configure.sh` is the one spelling
   of issue 0874's contract (prove the server, publish only if it started);
   gate.yml had grown ten inline copies of it in six variants, and a fix to the
   contract landed in whichever copies an editor found.

Run: python3 scripts/check-rustc-wrapper-staticlib.py
"""

from __future__ import annotations

import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO / "scripts" / "lib"))
from file_kinds import files_of_kind  # noqa: E402  phase-472 W5
from population import require_population  # noqa: E402  phase-472 W4

SHIM = REPO / "scripts/bin/rustc-wrapper/sccache"
SHIM_REL = "scripts/bin/rustc-wrapper/sccache"

# `RUSTC_WRAPPER := …`, `RUSTC_WRAPPER=…`, `RUSTC_WRAPPER: …` (YAML env), and
# `set(ENV{RUSTC_WRAPPER} …)`.
# issue 1735 — cargo's OWN key spells it too: `[build] rustc-wrapper =
# "sccache"` in a tracked `.cargo/config.toml` passed (only the env spelling
# was read). `CARGO_BUILD_RUSTC_WRAPPER` is that key's env form and is matched
# through its `RUSTC_WRAPPER` suffix; `rustc-wrapper` (with `build.` dotted, or
# under `[build]`) is the TOML form.
ASSIGN = re.compile(
    r"(?:RUSTC_WRAPPER|\b(?:build\.)?rustc-wrapper)(?:\}\s+|\s*(?::=|=|:(?!:))\s*)(.+)$")


def _exe(path: Path, body: str) -> None:
    path.write_text(body)
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def route(args, *, with_sccache=True, cache_config=None, extra_env=None,
          report_env=False, report_tmpdir=False) -> str:
    """Run the shim on `args` and return which of the fakes ran.

    HERMETIC: the shim sources the host's shared-cache config
    (~/.config/nano-ros/shared-cache.env, #5202), so a host that has one ran a
    different shim path from a host that has none. On 2026-12-03 every host
    with a config went red here and every host without one stayed green.
    XDG_CONFIG_HOME and XDG_CACHE_HOME point into the sandbox, and the cache
    variables are dropped; `cache_config` writes a config there, so the
    configured path is a case of its own.

    `report_env` returns, instead of which fake ran, the target-dir variables
    that fake was handed (#6071). `report_tmpdir` returns the TMPDIR it was
    handed (#6452)."""
    # #6452 -- short: past 80 bytes the server TMPDIR falls back to a per-user
    # dir, and a gate's per-test TMPDIR is long enough to cross that.
    with tempfile.TemporaryDirectory(prefix="rw.", dir="/tmp") as tmp:
        t = Path(tmp)
        log = t / "ran"
        envlog = t / "env"
        tmplog = t / "tmpdir"
        seen = (f'echo "${{CARGO_TARGET_DIR-<unset>}} ${{CARGO_BUILD_TARGET_DIR-<unset>}}"'
                f' >> "{envlog}"\n'
                f'echo "${{TMPDIR-<unset>}}" >> "{tmplog}"\n')
        bindir = t / "bin"
        bindir.mkdir()
        if with_sccache:
            _exe(bindir / "sccache",
                 f'#!/bin/sh\necho "sccache${{SCCACHE_SERVER_PORT:+ port}}" >> "{log}"\n' + seen)
        conf = t / "config"
        (conf / "nano-ros").mkdir(parents=True)
        if cache_config is not None:
            (conf / "nano-ros" / "shared-cache.env").write_text(cache_config)
        _exe(t / "rustc", f'#!/bin/sh\necho direct >> "{log}"\n' + seen)
        # PATH holds ONLY the fakes plus the tools the shim itself runs. It
        # used to end in `/usr/bin:/bin`, so on a host that installs sccache
        # system-wide (`/usr/bin/sccache`, Arch's package) the "no sccache"
        # case found the REAL one, which then tried to run the fake rustc and
        # died "Failed to launch subprocess for compiler determination": a red
        # about the probe, not the shim (issue 2186). The interpreter the
        # shebang resolves and `dirname` are symlinked in one by one instead.
        tools = t / "tools"
        tools.mkdir()
        for tool in ("bash", "dirname", "mkdir", "env"):
            found = shutil.which(tool)
            if not found:
                raise SystemExit(f"check-rustc-wrapper-staticlib: `{tool}` not on PATH; "
                                 "the shim cannot be driven")
            (tools / tool).symlink_to(found)
        # The gate lane's jobserver too: under it the shim also starts the
        # server, which a case asks for by setting CARGO_MAKEFLAGS itself.
        env = {k: v for k, v in os.environ.items()
               if k not in ("NROS_SCCACHE_REAL", "MAKEFLAGS", "MFLAGS", "CARGO_MAKEFLAGS")
               and not k.startswith(("NROS_SHARED_CACHE_", "SCCACHE_"))}
        env["XDG_CONFIG_HOME"] = str(conf)
        env["XDG_CACHE_HOME"] = str(t / "cache")
        # The shim's own dir first: it must skip ITSELF and find the fake.
        env["PATH"] = os.pathsep.join([str(SHIM.parent), str(bindir), str(tools)])
        env.update(extra_env or {})
        argv = [str(t / "rustc") if a == "RUSTC" else a for a in args]
        subprocess.run([str(SHIM), *argv], env=env, check=True, cwd=tmp)
        out = tmplog if report_tmpdir else envlog if report_env else log
        got = out.read_text().strip() if out.exists() else ""
        # A path inside this sandbox reads as `<t>/...`, so a case can name it.
        return got.replace(str(t), "<t>")


def self_test() -> list[str]:
    cases = [
        (["RUSTC", "--crate-type", "staticlib", "--crate-type", "lib"], True, "direct"),
        (["RUSTC", "--crate-type=staticlib"], True, "direct"),
        (["RUSTC", "--crate-type", "lib,staticlib"], True, "direct"),
        (["RUSTC", "--crate-type", "lib"], True, "sccache"),
        (["RUSTC", "--crate-type", "rlib", "--crate-name", "staticlib"], True, "sccache"),
        (["RUSTC", "-vV"], True, "sccache"),
        # Issue 2400: a measured crate keeps its bitcode only if it compiles.
        (["RUSTC", "--crate-type", "lib", "-C", "save-temps"], True, "direct"),
        (["RUSTC", "--crate-type", "lib", "-Csave-temps"], True, "direct"),
        (["RUSTC", "--crate-type", "lib", "-C", "opt-level=3", "--crate-name", "save-temps"], True, "sccache"),
        # Issue 2798: a crate that bundles a native static lib into its rlib.
        (["RUSTC", "--crate-type", "lib", "-l", "static=zpico_platform_aliases"], True, "direct"),
        (["RUSTC", "--crate-type", "lib", "-l", "static:+whole-archive=nros_platform_threadx"], True, "direct"),
        (["RUSTC", "--crate-type", "lib", "-lstatic:+verbatim=libfoo.a"], True, "direct"),
        # ... but not one whose archive goes to the final link instead, nor a
        # dylib, nor a plain rlib with only search paths.
        (["RUSTC", "--crate-type", "lib", "-l", "static:-bundle,+whole-archive=nros_platform_nuttx"], True, "sccache"),
        (["RUSTC", "--crate-type", "lib", "-l", "static:+whole-archive,-bundle=nros_rmw_cyclonedds"], True, "sccache"),
        (["RUSTC", "--crate-type", "lib", "-l", "dylib=ssl", "-L", "native=/x"], True, "sccache"),
        (["RUSTC", "--crate-type", "lib", "-L", "native=/x", "--crate-name", "static"], True, "sccache"),
        # cc-rs: the wrapper prefixed to the C compiler.
        (["cc", "-c", "x.c"], True, "sccache"),
        # No sccache anywhere: uncached, never a failure (issue 0874).
        (["RUSTC", "--crate-type", "lib"], False, "direct"),
    ]
    bad_conf = []
    # #5202 — the same routing on a host WITH a shared-cache config: it must
    # still reach sccache, with nano-ros's own server port set, under the
    # shim's minimal PATH (no `id` there: the 2026-12-03 red).
    conf = "NROS_SHARED_CACHE_REMOTE=nas-sccache:/volume1/sccache/nano-ros\n"
    for args, want in ((["RUSTC", "--crate-type", "lib"], "sccache port"),
                       (["RUSTC", "--crate-type", "staticlib"], "direct")):
        try:
            got = route(args, cache_config=conf)
        except subprocess.CalledProcessError as e:
            got = f"rc={e.returncode}"
        if got != want:
            cases_bad = f"with a shared-cache config, shim routed {args!r} to {got or 'nothing'!r}, want {want!r}"
            print(f"  FAIL {cases_bad}", file=sys.stderr)
            bad_conf.append(cases_bad)
    bad = list(bad_conf)
    # #6071 — the target dir is not a compile input, and an absolute one keys
    # every registry crate to the checkout that built it (sccache hashes every
    # inherited CARGO_* value). The cached path drops it; the direct path, and a
    # host with no sccache, hand rustc the environment untouched.
    tdirs = {"CARGO_TARGET_DIR": "/w/a/target", "CARGO_BUILD_TARGET_DIR": "/w/a/t2"}
    for args, with_sccache, cfg, want in (
            (["RUSTC", "--crate-type", "lib"], True, None, "<unset> <unset>"),
            (["RUSTC", "--crate-type", "lib"], True, conf, "<unset> <unset>"),
            (["cc", "-c", "x.c"], True, None, "<unset> <unset>"),
            (["RUSTC", "--crate-type", "staticlib"], True, None, "/w/a/target /w/a/t2"),
            (["RUSTC", "--crate-type", "lib"], False, None, "/w/a/target /w/a/t2")):
        try:
            got = route(args, with_sccache=with_sccache, cache_config=cfg,
                        extra_env=tdirs, report_env=True)
        except subprocess.CalledProcessError as e:
            got = f"rc={e.returncode}"
        if got != want:
            bad.append(f"shim handed {args!r} (sccache={'yes' if with_sccache else 'no'}, "
                       f"config={'yes' if cfg else 'no'}) target dirs {got!r}, want {want!r}")
    # #6452 -- every cached compile runs sccache with a TMPDIR beside the cache
    # dir, never the caller's: a server sccache starts keeps the TMPDIR it was
    # given, and a gate's own TMPDIR is removed when the gate ends. The direct
    # path hands rustc the caller's TMPDIR untouched.
    gate_tmp = {"TMPDIR": "/tmp/nros-gate-tmp-12345"}
    for args, with_sccache, cfg, want in (
            (["RUSTC", "--crate-type", "lib"], True, None, "<t>/cache/sccache.server-tmp"),
            (["RUSTC", "--crate-type", "lib"], True, conf, "<t>/cache/sccache-nano-ros.server-tmp"),
            (["RUSTC", "--crate-type", "staticlib"], True, None, "/tmp/nros-gate-tmp-12345"),
            # A compile inside a gate TEST (175's K1: provisioning compiled
            # nothing, so the first test to compile started the server with
            # its per-test TMPDIR). Under cargo's jobserver the shim starts the
            # server itself, then execs: both calls get the stable dir.
            (["RUSTC", "--crate-type", "lib"], True, "jobserver",
             "<t>/cache/sccache.server-tmp\n<t>/cache/sccache.server-tmp")):
        env = dict(gate_tmp)
        if cfg == "jobserver":
            cfg = None
            env = {"TMPDIR": "/tmp/nros-gate-tmp-12345/test-7", "CARGO_MAKEFLAGS": "-j --jobserver-auth=3,4",
                   "SCCACHE_SERVER_PORT": "1"}
        try:
            got = route(args, with_sccache=with_sccache, cache_config=cfg,
                        extra_env=env, report_tmpdir=True)
        except subprocess.CalledProcessError as e:
            got = f"rc={e.returncode}"
        if got != want:
            bad.append(f"shim handed {args!r} (config={'yes' if cfg else 'no'}) "
                       f"TMPDIR {got!r}, want {want!r}")
    for args, with_sccache, want in cases:
        try:
            got = route(args, with_sccache=with_sccache)
        except subprocess.CalledProcessError as e:
            got = f"rc={e.returncode}"
        if got != want:
            bad.append(f"shim routed {args!r} (sccache={'yes' if with_sccache else 'no'}) "
                       f"to {got or 'nothing'!r}, want {want!r}")
    # The producer matcher, both ways.
    assert ASSIGN.search('export RUSTC_WRAPPER := `command -v sccache`')
    assert ASSIGN.search('echo "RUSTC_WRAPPER=sccache"')
    assert not producer_problem('echo "RUSTC_WRAPPER=$GITHUB_WORKSPACE/' + SHIM_REL + '"')
    assert producer_problem('echo "RUSTC_WRAPPER=sccache"')
    assert producer_problem("RUSTC_WRAPPER: sccache")
    assert producer_problem("set(ENV{RUSTC_WRAPPER} sccache)")
    # issue 1735 — cargo's config key and its env form.
    assert producer_problem('rustc-wrapper = "sccache"')
    assert producer_problem('build.rustc-wrapper = "sccache"')
    assert producer_problem("CARGO_BUILD_RUSTC_WRAPPER: sccache")
    assert not producer_problem(f'rustc-wrapper = "{SHIM_REL}"')
    assert not ASSIGN.search('echo "sccache not found (RUSTC_WRAPPER empty)"')
    assert not producer_problem('printf "  RUSTC_WRAPPER=%s\\n" "${RUSTC_WRAPPER:-<unset>}"')
    assert INLINE_START.search("          if sccache --start-server >/tmp/x 2>&1; then")
    assert not INLINE_START.search("        run: scripts/ci/sccache-configure.sh --wrapper")
    assert not INLINE_START.search("          # sccache --start-server is the helper's job")
    return bad


# Issue 2930 — an inline server start in a workflow step.
INLINE_START = re.compile(r"^\s*[^#\s].*\bsccache\s+--start-server\b")
CONFIGURE_HELPER = "scripts/ci/sccache-configure.sh"


def producer_problem(line: str) -> bool:
    """True when `line` assigns RUSTC_WRAPPER a bare sccache."""
    m = ASSIGN.search(line)
    if not m:
        return False
    value = m.group(1)
    return "sccache" in value and SHIM_REL not in value and "rustc-wrapper/sccache" not in value


def main() -> int:
    if not os.access(SHIM, os.X_OK):
        print(f"check-rustc-wrapper-staticlib: {SHIM_REL} is missing or not executable",
              file=sys.stderr)
        return 1
    bad = self_test()

    files = files_of_kind("just", "ci", "shell", "cmake", "toml")
    assignments = 0
    for rel in files:
        try:
            text = (REPO / rel).read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        for n, line in enumerate(text.splitlines(), 1):
            stripped = line.strip()
            if stripped.startswith("#") or not ASSIGN.search(line):
                continue
            if "sccache" not in line:
                continue
            assignments += 1
            if producer_problem(line):
                bad.append(f"{rel}:{n}: sets RUSTC_WRAPPER to a bare sccache — point it at "
                           f"{SHIM_REL}, which runs a staticlib uncached (issue 1646)")
    helper_uses = 0
    for rel in files_of_kind("ci"):
        try:
            text = (REPO / rel).read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        helper_uses += text.count(CONFIGURE_HELPER)
        for n, line in enumerate(text.splitlines(), 1):
            if INLINE_START.search(line):
                bad.append(f"{rel}:{n}: starts an sccache server inline — call "
                           f"{CONFIGURE_HELPER} (flags for dir, size, log, wrapper, "
                           f"self-hosted), the one spelling of issue 0874's contract "
                           f"(issue 2930)")
    if not require_population(helper_uses, f"workflow use(s) of {CONFIGURE_HELPER}",
                              gate="check-rustc-wrapper-staticlib"):
        return 1
    if not require_population(assignments, "sccache RUSTC_WRAPPER assignment(s)",
                              gate="check-rustc-wrapper-staticlib"):
        return 1
    if bad:
        print("check-rustc-wrapper-staticlib: FAIL", file=sys.stderr)
        for b in bad:
            print(f"  - {b}", file=sys.stderr)
        return 1
    print("check-rustc-wrapper-staticlib: OK — the shim runs every staticlib and every "
          "native-bundling crate uncached, and every producer names it")
    return 0


if __name__ == "__main__":
    sys.exit(main())
