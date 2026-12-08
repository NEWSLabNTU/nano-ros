#!/usr/bin/env python3
"""#5202 -- automatic eviction of the shared compiler cache on the NAS.

User ruling (2026-12-05): "The cache should have auto eviction rules." Each
host's own sccache dir is capped by SCCACHE_CACHE_SIZE and sccache evicts it
itself (scripts/build/shared-cache-env.sh sets the cap for every compile).
The NAS copy has no sccache in front of it and only grows, so this script
prunes it, from ONE host, on a timer.

Run it through `shared-cache.sh evict`, which supplies the remote and the
ssh command (the runner key, BatchMode, timeouts) exactly as pull and push
use them. The NAS account has no shell, so everything here is rsync:
`--list-only` to read, and an rsync `--delete` from a skeleton to delete.

WHAT "LAST USED" MEANS ON THE NAS. An entry's remote mtime is when it was
first uploaded: `--ignore-existing` never re-sends it, so a hit on some host
never refreshes it there. A host's sccache DOES refresh an entry's local mtime
on every hit (its own LRU), and a push now reports those hits as a `hit-`
manifest (names only, no data). So an entry's last use is the newest of
  * its remote mtime, and
  * the mtime of the newest manifest (push, seed or hit) that names it.

THE RULE. One cutoff time; everything last used before it goes, entries and
manifests alike:
  cutoff = max(now - NROS_SHARED_CACHE_EVICT_DAYS,
               the last-use time at which the newest entries reach
               NROS_SHARED_CACHE_EVICT_CAP bytes)
Because a manifest's own mtime is at most the last use of every entry it
names, a manifest that survives names only entries that survive. Pulls and
pushes depend on that: a push leaves out any name a manifest lists, so a
manifest naming an evicted entry would stop that entry from ever being sent
again. (Pulls mirror the manifest dir with --delete, so the evicted manifests
leave the hosts' copies too.)

SAFETY.
  * Dry run by default: the plan, and nothing written. `--apply` deletes.
  * `--apply` only on the host whose config says NROS_SHARED_CACHE_EVICTOR=1,
    and only when no OTHER host holds a lease younger than 6 hours on the
    remote (`.nros-evict-lease`). The lease is written, then read back.
  * Before deleting, the same rsync runs with --dry-run, and the set of names
    it would delete must equal the plan's victims exactly; otherwise nothing
    is deleted. The real run carries --max-delete=<victims>.
  * `--measure` prints the total and the bytes uploaded per day: the
    measured basis for choosing the days and the cap.

    shared-cache.sh evict [--apply | --measure]
    shared-cache-evict.py --self-test
"""
from __future__ import annotations

import os
import re
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

LEASE = ".nros-evict-lease"
LEASE_HOURS = 6
MANIFESTS = ".nros-manifests"
LINE = re.compile(r"^(\S)\S*\s+([\d,.]+)\s+(\d{4}/\d\d/\d\d) (\d\d:\d\d:\d\d) (.+)$")
UNITS = {"": 1, "K": 1 << 10, "M": 1 << 20, "G": 1 << 30, "T": 1 << 40}


def size_bytes(text: str) -> int:
    m = re.fullmatch(r"\s*(\d+)\s*([KMGT]?)i?B?\s*", text.upper())
    if not m:
        raise SystemExit(f"shared-cache-evict: not a size: {text!r} (e.g. 200G)")
    return int(m.group(1)) * UNITS[m.group(2)]


def rsync(rsh: str | None, args: list[str], timeout: int = 1800) -> subprocess.CompletedProcess:
    cmd = ["rsync", "--timeout=60"] + (["-e", rsh] if rsh else []) + args
    return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)


def list_remote(remote: str, rsh: str | None) -> dict[str, tuple[int, float]]:
    """{relative path: (bytes, mtime)} for every regular file on the remote."""
    r = rsync(rsh, ["-r", "--list-only", "--no-human-readable", remote])
    if r.returncode != 0:
        raise SystemExit(f"shared-cache-evict: listing {remote} failed (rc {r.returncode}): "
                         f"{r.stderr.strip()[-300:]}")
    out = {}
    for ln in r.stdout.splitlines():
        m = LINE.match(ln)
        if not m or m.group(1) != "-":
            continue
        name = m.group(5)
        if name.startswith("./"):
            name = name[2:]
        t = time.mktime(time.strptime(f"{m.group(3)} {m.group(4)}", "%Y/%m/%d %H:%M:%S"))
        out[name] = (int(m.group(2).replace(",", "").replace(".", "")), t)
    return out


def fetch_manifests(remote: str, rsh: str | None, dest: Path) -> None:
    r = rsync(rsh, ["-rt", f"{remote}{MANIFESTS}/", f"{dest}/"])
    if r.returncode not in (0, 23):  # 23: no manifest dir yet
        raise SystemExit(f"shared-cache-evict: fetching manifests failed (rc {r.returncode}): "
                         f"{r.stderr.strip()[-300:]}")


def plan(files: dict[str, tuple[int, float]], manifests: dict[str, list[str]],
         now: float, days: float, cap: int) -> dict:
    """The cutoff, the victims and the totals. Pure: the self-test drives it."""
    entries = {p: v for p, v in files.items()
               if not p.startswith(MANIFESTS + "/") and p != LEASE}
    mans = {p: v for p, v in files.items() if p.startswith(MANIFESTS + "/")}
    last = {p: t for p, (_, t) in entries.items()}
    for mpath, names in manifests.items():
        if mpath not in mans:
            continue
        mt = mans[mpath][1]
        for n in names:
            if n in last and mt > last[n]:
                last[n] = mt
    cutoff = now - days * 86400
    total = 0
    for p in sorted(last, key=lambda q: last[q], reverse=True):
        total += entries[p][0]
        if total > cap:
            # The newest entries fill the cap before this one: it and every
            # entry used no later than it go.
            cutoff = max(cutoff, last[p] + 1e-6)
            break
    victims = sorted([p for p in last if last[p] < cutoff]
                     + [p for p, (_, t) in mans.items() if t < cutoff])
    vbytes = sum(files[p][0] for p in victims)
    keep_entries = {p for p in last if last[p] >= cutoff}
    return {"cutoff": cutoff, "victims": victims, "victim_bytes": vbytes,
            "entries": len(entries), "entry_bytes": sum(v[0] for v in entries.values()),
            "manifests": len(mans), "keep_entries": keep_entries}


def per_day(files: dict[str, tuple[int, float]]) -> list[tuple[str, int, int]]:
    days: dict[str, list[int]] = {}
    for p, (b, t) in files.items():
        if p.startswith(MANIFESTS + "/") or p == LEASE:
            continue
        d = days.setdefault(time.strftime("%Y-%m-%d", time.localtime(t)), [0, 0])
        d[0] += 1
        d[1] += b
    return [(k, v[0], v[1]) for k, v in sorted(days.items())]


def glob_escape(s: str) -> str:
    return re.sub(r"([*?\[\\])", r"\\\1", s)


def delete_set(remote: str, rsh: str | None, victims: list[str], work: Path,
               dry: bool) -> tuple[int, set[str], str]:
    """rsync --delete from a skeleton that holds only the victims' directories,
    with a filter that includes only the victims: (rc, names it deletes, stderr)."""
    skel = work / "skel"
    skel.mkdir(exist_ok=True)
    rules, seen = [], set()
    for v in victims:
        parts = v.split("/")
        for i in range(1, len(parts)):
            d = "/".join(parts[:i])
            if d not in seen:
                seen.add(d)
                (skel / d).mkdir(parents=True, exist_ok=True)
                rules.append(f"+ /{glob_escape(d)}/")
        rules.append(f"+ /{glob_escape(v)}")
    rules.append("- *")
    filt = work / "filter"
    filt.write_text("\n".join(rules) + "\n")
    args = ["-r", "--delete", f"--max-delete={len(victims)}", "--itemize-changes",
            f"--filter=merge {filt}"] + (["--dry-run"] if dry else []) + [f"{skel}/", remote]
    r = rsync(rsh, args)
    gone = set()
    for ln in r.stdout.splitlines():
        if ln.startswith("*deleting"):
            gone.add(ln.split(None, 1)[1].strip().rstrip("/"))
    return r.returncode, gone, r.stderr


def read_lease(remote: str, rsh: str | None, work: Path) -> tuple[str, float] | None:
    dst = work / "lease"
    dst.unlink(missing_ok=True)
    r = rsync(rsh, [f"{remote}{LEASE}", str(dst)])
    if r.returncode != 0 or not dst.is_file():
        return None
    try:
        host, t = dst.read_text().split()[:2]
        return host, float(t)
    except ValueError:
        return None


def take_lease(remote: str, rsh: str | None, work: Path, me: str, now: float) -> str | None:
    """None when the lease is ours, else why not."""
    held = read_lease(remote, rsh, work)
    if held and held[0] != me and now - held[1] < LEASE_HOURS * 3600:
        return (f"{held[0]} took the eviction lease {int((now - held[1]) / 60)} min ago; "
                f"only one host prunes (lease {LEASE_HOURS} h)")
    src = work / "lease.mine"
    src.write_text(f"{me} {now:.0f}\n")
    r = rsync(rsh, [str(src), f"{remote}{LEASE}"])
    if r.returncode != 0:
        return f"cannot write the lease (rc {r.returncode}): {r.stderr.strip()[-200:]}"
    time.sleep(float(os.environ.get("NROS_SHARED_CACHE_EVICT_SETTLE", "2")))
    back = read_lease(remote, rsh, work)
    if not back or back[0] != me:
        return f"the lease was taken by {back[0] if back else 'nobody'} at the same time"
    return None


def gib(b: int) -> str:
    return f"{b / (1 << 30):.1f} GiB"


def run(remote: str, rsh: str | None, mode: str, days: float, cap: int,
        me: str, evictor: bool, now: float | None = None, out=print) -> int:
    remote = remote.rstrip("/") + "/"
    now = time.time() if now is None else now
    with tempfile.TemporaryDirectory() as d:
        work = Path(d)
        files = list_remote(remote, rsh)
        if mode == "measure":
            rows = per_day(files)
            total = sum(r[2] for r in rows)
            out(f"shared-cache-evict: {remote}: {sum(r[1] for r in rows)} entries, {gib(total)}")
            for day, n, b in rows:
                out(f"  {day}  {n:8d} entries  {gib(b):>10}")
            if len(rows) > 1:
                out(f"  mean per day over {len(rows)} upload days: {gib(total // len(rows))}")
            return 0
        mdir = work / "manifests"
        mdir.mkdir()
        fetch_manifests(remote, rsh, mdir)
        manifests = {}
        for f in mdir.glob("*.list"):
            manifests[f"{MANIFESTS}/{f.name}"] = f.read_text(errors="replace").split()
        p = plan(files, manifests, now, days, cap)
        out(f"shared-cache-evict: {remote}: {p['entries']} entries ({gib(p['entry_bytes'])}), "
            f"{p['manifests']} manifests; rule: {days:g} days, cap {gib(cap)}")
        out(f"  cutoff {time.strftime('%Y-%m-%d %H:%M', time.localtime(p['cutoff']))}: "
            f"{len(p['victims'])} file(s), {gib(p['victim_bytes'])} to evict")
        if not p["victims"]:
            out("  nothing to evict")
            return 0
        if mode != "apply":
            out("  DRY RUN, nothing deleted (`shared-cache.sh evict --apply` on the evictor host)")
            return 0
        if not evictor:
            out("shared-cache-evict: --apply REFUSED: this host is not the evictor "
                "(NROS_SHARED_CACHE_EVICTOR=1 in its shared-cache.env); one host prunes")
            return 1
        why = take_lease(remote, rsh, work, me, now)
        if why:
            out(f"shared-cache-evict: --apply REFUSED: {why}")
            return 1
        rc, would, err = delete_set(remote, rsh, p["victims"], work, dry=True)
        want = set(p["victims"])
        if rc != 0 or would != want:
            out(f"shared-cache-evict: STOP, nothing deleted: rsync's dry run would delete "
                f"{len(would)} name(s) where the plan has {len(want)} (rc {rc}; "
                f"{len(would - want)} not planned, {len(want - would)} missed). {err.strip()[-200:]}")
            return 1
        rc, gone, err = delete_set(remote, rsh, p["victims"], work, dry=False)
        if rc != 0:
            out(f"shared-cache-evict: delete FAILED (rc {rc}) after {len(gone)} name(s): "
                f"{err.strip()[-200:]}")
            return 1
        out(f"  evicted {len(gone)} file(s), {gib(p['victim_bytes'])}")
        return 0


# ------------------------------------------------------------------ self-test

def self_test() -> int:
    checks = []
    now = time.time()
    day = 86400
    quiet = lambda *_: None  # noqa: E731
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)

        def make(rem: Path, path: str, size: int, age_days: float, body: str | None = None):
            f = rem / path
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_text(body if body is not None else "x" * size)
            t = now - age_days * day
            os.utime(f, (t, t))

        def fake(name: str) -> Path:
            rem = root / name
            make(rem, "a/1/old-unnamed", 100, 40)
            make(rem, "a/1/old-but-hit", 100, 40)
            make(rem, "a/2/recent", 100, 2)
            make(rem, "b/3/mid", 100, 10)
            make(rem, f"{MANIFESTS}/old-host.list", 0, 40, "a/1/old-unnamed\na/1/old-but-hit\n")
            make(rem, f"{MANIFESTS}/hit-host-today.list", 0, 1, "a/1/old-but-hit\n")
            make(rem, f"{MANIFESTS}/new-host.list", 0, 2, "a/2/recent\n")
            return rem

        rem = fake("r1")
        files = list_remote(str(rem) + "/", None)
        checks.append(("the listing reads sizes and mtimes", files.get("a/2/recent", (0,))[0] == 100
                       and abs(files["a/2/recent"][1] - (now - 2 * day)) < 2))
        mans = {f"{MANIFESTS}/{f.name}": f.read_text().split() for f in (rem / MANIFESTS).glob("*")}
        p = plan(files, mans, now, 14, 1 << 40)
        checks += [
            ("age: an old entry no manifest refreshes goes, with its old manifest",
             p["victims"] == [".nros-manifests/old-host.list", "a/1/old-unnamed"]),
            ("age: an old entry a recent hit manifest names stays", "a/1/old-but-hit" in p["keep_entries"]),
        ]
        pc = plan(files, mans, now, 14, 250)
        survivors = {m for m in mans if m not in pc["victims"]}
        checks += [
            ("cap: the least recently used go until the rest fit",
             pc["keep_entries"] == {"a/1/old-but-hit", "a/2/recent"}
             and sum(files[e][0] for e in pc["keep_entries"]) <= 250),
            ("a surviving manifest names only surviving entries",
             all(n in pc["keep_entries"] for m in survivors for n in mans[m])),
        ]
        rc = run(str(rem), None, "plan", 14, 1 << 40, "me", True, now, quiet)
        checks.append(("a dry run deletes nothing", rc == 0 and (rem / "a/1/old-unnamed").is_file()))
        rc = run(str(rem), None, "apply", 14, 1 << 40, "me", False, now, quiet)
        checks.append(("--apply is refused off the evictor host",
                       rc == 1 and (rem / "a/1/old-unnamed").is_file()))
        os.environ["NROS_SHARED_CACHE_EVICT_SETTLE"] = "0"
        rc = run(str(rem), None, "apply", 14, 1 << 40, "me", True, now, quiet)
        left = sorted(str(f.relative_to(rem)) for f in rem.rglob("*")  # walk-ok: a temp fake remote, not the tree
                      if f.is_file())
        checks.append(("--apply deletes exactly the plan and nothing else",
                       rc == 0 and left == sorted([".nros-evict-lease", ".nros-manifests/hit-host-today.list",
                                                   ".nros-manifests/new-host.list", "a/1/old-but-hit",
                                                   "a/2/recent", "b/3/mid"])))
        rem2 = fake("r2")
        (rem2 / LEASE).write_text(f"other {now - 600:.0f}\n")
        rc = run(str(rem2), None, "apply", 14, 1 << 40, "me", True, now, quiet)
        checks.append(("another host's fresh lease refuses --apply",
                       rc == 1 and (rem2 / "a/1/old-unnamed").is_file()))
        (rem2 / LEASE).write_text(f"other {now - 7 * 3600:.0f}\n")
        rc = run(str(rem2), None, "apply", 14, 1 << 40, "me", True, now, quiet)
        checks.append(("a stale lease is taken over", rc == 0 and not (rem2 / "a/1/old-unnamed").exists()))
        rem3 = fake("r3")
        real = globals()["delete_set"]

        def lying(remote, rsh, victims, work, dry):
            rc_, gone, err = real(remote, rsh, victims, work, dry)
            return rc_, gone | ({"b/3/mid"} if dry else set()), err
        globals()["delete_set"] = lying
        try:
            rc = run(str(rem3), None, "apply", 14, 1 << 40, "me", True, now, quiet)
        finally:
            globals()["delete_set"] = real
        checks.append(("a dry-run delete set that differs from the plan stops everything",
                       rc == 1 and (rem3 / "a/1/old-unnamed").is_file() and (rem3 / "b/3/mid").is_file()))
        lines = []
        run(str(fake("r4")), None, "measure", 14, 1 << 40, "me", False, now, lines.append)
        checks.append(("--measure prints the total and the bytes per upload day",
                       "4 entries" in lines[0] and len(lines) >= 4))
        checks.append(("sizes parse with units", size_bytes("200G") == 200 << 30
                       and size_bytes("512M") == 512 << 20))
    bad = [n for n, ok in checks if not ok]
    for n, ok in checks:
        print(f"  {'ok  ' if ok else 'FAIL'} {n}")
    print(f"shared-cache-evict self-test: {'FAILED (%d)' % len(bad) if bad else 'OK (%d checks)' % len(checks)}")
    return 1 if bad else 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--self-test"]:
        return self_test()
    remote = os.environ.get("NROS_SHARED_CACHE_REMOTE", "")
    if not remote:
        print("shared-cache-evict: off (no NROS_SHARED_CACHE_REMOTE)")
        return 0
    mode = "apply" if "--apply" in argv else "measure" if "--measure" in argv else "plan"
    rsh = os.environ.get("NROS_SHARED_CACHE_RSH") or None
    # Measured basis (2026-12-05, phase-596 W6): 813.6 GiB on the NAS, of
    # which the runners sent 43 GiB and two agent hosts ~250 GiB a day, from
    # worktree paths no other host can hit. Push is now runners plus opted-in
    # same-path hosts, measured at 26.5 GiB for the runners' first day.
    # 7 days is the pull window (NROS_SHARED_CACHE_PULL_DAYS): an entry no
    # manifest of the last 7 days names is never pulled again. 512G is 7 days
    # at ~30 GiB a day with 2.4x headroom, under 3 % of the volume's free
    # 17.7 TB; re-measure after a week of runner-only pushes.
    days = float(os.environ.get("NROS_SHARED_CACHE_EVICT_DAYS", "7"))
    cap = size_bytes(os.environ.get("NROS_SHARED_CACHE_EVICT_CAP", "512G"))
    evictor = os.environ.get("NROS_SHARED_CACHE_EVICTOR") == "1"
    me = socket.gethostname().split(".")[0]
    return run(remote, rsh, mode, days, cap, me, evictor)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
