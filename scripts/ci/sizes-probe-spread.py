#!/usr/bin/env python3
"""#6178: what the sizes-probe family of a lane costs, and how much of it is
the same layout built twice.

`nros-sizes-build` runs one full nested `cargo build` per probe KEY: (rustc,
target, forwarded features, knob identity). Tier 1 builds about 110 of them
(~19.5 GiB at peak). This reads a probe tree after the lane built it and
reports, per directory and in total:

  - the key inputs (`nros-probe-key-inputs.txt`, written when the dir was made),
  - its size on disk,
  - its build wall time: the rlib's mtime minus the key file's (the key file
    is written before the nested build starts; on a lane that starts from an
    empty workspace this is the probe's own build, lock waits included),
  - its size table: the `__NROS_SIZE_*` symbols of its rlib(s), the same
    symbols `nros_sizes_build::extract_sizes` reads (`nm -S`),
  - every env var its build scripts told cargo they read
    (`cargo:rerun-if-env-changed=` in `build/*/output`), which is what a key
    must cover for a key hit to be safe.

and, across the tree: how many distinct keys, distinct (rustc, target,
features), and distinct size tables there are, and which knobs split keys
inside one (rustc, target, features) group.

Diagnostic only: exits 0 whatever it finds, so it can never redden the lane
it describes.

usage: sizes-probe-spread.py <out dir> <sizes-probe root>...
(several roots: `nros_build_dir "$NROS_KIND_SIZES_PROBE"` and a bare cargo's
`<checkout>/build/sizes-probe` can differ; a root given twice, or missing, is
skipped). Writes <out dir>/summary.txt, <out dir>/probes.json, and copies every
key-inputs file under <out dir>/key-inputs/.
"""

from __future__ import annotations

import collections
import hashlib
import json
import os
import shutil
import subprocess
import sys

KEY_FILE = "nros-probe-key-inputs.txt"
PREFIX = "__NROS_SIZE_"


def key_inputs(path: str) -> dict:
    out = {"rustc": None, "target": None, "features": None, "knobs": {}}
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            if line.startswith("#"):
                continue
            k, _, v = line.rstrip("\n").partition("\t")
            if k == "knob":
                name, _, val = v.partition("=")
                out["knobs"][name] = val
            elif k in ("rustc", "target", "features"):
                out[k] = v
    return out


def walk(d: str):
    """(rlibs at the top of a profile dir, build-script output files)."""
    rlibs, outputs = [], []
    for dp, dn, fn in os.walk(d):  # walk-ok: one probe build dir, untracked output
        base = os.path.basename(dp)
        if base in ("deps", "incremental", "examples", ".fingerprint"):
            dn[:] = []
            continue
        if os.path.basename(os.path.dirname(dp)) == "build":
            # <profile>/build/<pkg>-<hash>/output
            if "output" in fn:
                outputs.append(os.path.join(dp, "output"))
            dn[:] = []
            continue
        rlibs += [os.path.join(dp, f) for f in fn if f.endswith(".rlib")]
    return sorted(rlibs), sorted(outputs)


def llvm_nm() -> str | None:
    """rustc's bundled llvm-nm (what `extract_sizes_via_llvm_nm` uses), else
    one on PATH."""
    try:
        sysroot = subprocess.run(["rustc", "--print", "sysroot"], capture_output=True,
                                 text=True, check=False).stdout.strip()
        host = next((l.split(":", 1)[1].strip() for l in subprocess.run(
            ["rustc", "-vV"], capture_output=True, text=True, check=False).stdout.splitlines()
            if l.startswith("host:")), "")
        cand = os.path.join(sysroot, "lib", "rustlib", host, "bin", "llvm-nm")
        if os.access(cand, os.X_OK):
            return cand
    except OSError:
        pass
    return shutil.which("llvm-nm")


LLVM_NM = llvm_nm()


def size_table(rlibs: list[str]) -> dict[str, int]:
    """`extract_sizes`' two paths: the object symbols' sizes, and, for a
    fat-LTO rlib whose members are LLVM bitcode, the const-generic value in
    `__nros_size_NAME::<N>` from a demangling llvm-nm."""
    out: dict[str, int] = {}
    for r in rlibs:
        p = subprocess.run(["nm", "-S", "--defined-only", r],
                           capture_output=True, text=True, check=False)
        for line in p.stdout.splitlines():
            parts = line.split()
            if len(parts) == 4 and parts[3].startswith(PREFIX):
                size = int(parts[1], 16)
                if size:
                    out.setdefault(parts[3][len(PREFIX):], size)
    if out or LLVM_NM is None:
        return out
    for r in rlibs:
        p = subprocess.run([LLVM_NM, "--demangle", r], capture_output=True, text=True,
                           check=False)
        for line in p.stdout.splitlines():
            i = line.find("::__nros_size_")
            if i < 0:
                continue
            name, sep, tail = line[i + len("::__nros_size_"):].partition("::<")
            if sep and tail.endswith(">") and tail[:-1].strip().isdigit():
                out.setdefault(name, int(tail[:-1]))
    return out


def watched_env(outputs: list[str]) -> list[str]:
    seen = set()
    for o in outputs:
        try:
            with open(o, encoding="utf-8", errors="replace") as f:
                for line in f:
                    for tag in ("cargo:rerun-if-env-changed=", "cargo::rerun-if-env-changed="):
                        if line.startswith(tag):
                            seen.add(line[len(tag):].strip())
        except OSError:
            pass
    return sorted(seen)


def du_kib(d: str) -> int:
    p = subprocess.run(["du", "-sk", d], capture_output=True, text=True, check=False)
    try:
        return int(p.stdout.split()[0])
    except (IndexError, ValueError):
        return 0


def main() -> int:
    if len(sys.argv) < 3:
        print(__doc__, file=sys.stderr)
        return 0
    out_dir = sys.argv[1]
    roots = []
    for r in sys.argv[2:]:
        if os.path.isdir(r) and os.path.realpath(r) not in map(os.path.realpath, roots):
            roots.append(r)
    os.makedirs(out_dir, exist_ok=True)
    summary = open(os.path.join(out_dir, "summary.txt"), "w", encoding="utf-8")

    def say(s: str = "") -> None:
        print(s)
        summary.write(s + "\n")

    if not roots:
        say(f"sizes-probe-spread: no probe tree at any of {sys.argv[2:]}")
        return 0
    say(f"probe roots: {roots}")

    probes = []
    for root, slug in sorted((r, s) for r in roots for s in os.listdir(r)):
        sd = os.path.join(root, slug)
        if not os.path.isdir(sd):
            continue
        for key in sorted(os.listdir(sd)):
            d = os.path.join(sd, key)
            kf = os.path.join(d, KEY_FILE)
            if not os.path.isfile(kf):
                continue
            dest = os.path.join(out_dir, "key-inputs", str(roots.index(root)), slug)
            os.makedirs(dest, exist_ok=True)
            shutil.copyfile(kf, os.path.join(dest, f"{key}.txt"))
            ki = key_inputs(kf)
            rlibs, outputs = walk(d)
            table = size_table(rlibs)
            built = max((os.stat(r).st_mtime for r in rlibs), default=None)
            probes.append({
                "dir": os.path.relpath(d, root),
                "key": key,
                **ki,
                "kib": du_kib(d),
                "build_s": round(built - os.stat(kf).st_mtime, 1) if built else None,
                "table_sha": hashlib.sha256(
                    json.dumps(sorted(table.items())).encode()).hexdigest()[:16] if table else None,
                "table": table,
                "watched_env": watched_env(outputs),
            })

    with open(os.path.join(out_dir, "probes.json"), "w", encoding="utf-8") as f:
        json.dump(probes, f, indent=1, sort_keys=True)

    gib = sum(p["kib"] for p in probes) / 1024 / 1024
    secs = sum(p["build_s"] or 0 for p in probes)
    say(f"probe dirs: {len(probes)}, {gib:.2f} GiB, summed build wall {secs / 60:.1f} min")
    say(f"  dirs with no size table read: {sum(1 for p in probes if not p['table_sha'])}")
    tf = collections.defaultdict(list)
    for p in probes:
        tf[(p["rustc"], p["target"], p["features"])].append(p)
    tables = {(p["rustc"], p["target"], p["table_sha"]) for p in probes if p["table_sha"]}
    say(f"distinct (rustc, target, features): {len(tf)}")
    say(f"distinct (rustc, target, size table): {len(tables)}")
    say("  (the second is the fewest probes that could give every answer this lane needed;")
    say("   the first is the fewest the phase-336 W7 rule of never sharing across features allows)")

    # Within each (rustc, target, features) group: the dirs past the first are
    # what the knob identity added. Which knobs differ between them?
    split = collections.Counter()
    split_same_table = collections.Counter()
    extra = 0
    for g in tf.values():
        if len(g) < 2:
            continue
        extra += len(g) - 1
        names = set().union(*(p["knobs"].keys() for p in g))
        same_table = len({p["table_sha"] for p in g}) == 1
        for n in names:
            if len({p["knobs"].get(n) for p in g}) > 1:
                split[n] += 1
                if same_table:
                    split_same_table[n] += 1
    say(f"dirs beyond one per (rustc, target, features): {extra}")
    say("knobs that differ inside a (rustc, target, features) group"
        " [groups, of which every dir had ONE size table]:")
    for n, c in split.most_common():
        say(f"  {n}: {c} [{split_same_table[n]}]")

    watched = collections.Counter()
    for p in probes:
        watched.update(p["watched_env"])
    say(f"env vars the probes' build scripts watch (union over {len(probes)} dirs): {len(watched)}")
    for n, c in sorted(watched.items()):
        say(f"  {n}: {c}")
    summary.close()
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as e:  # a diagnostic never reddens the lane it describes
        print(f"sizes-probe-spread: {e!r}", file=sys.stderr)
        sys.exit(0)
