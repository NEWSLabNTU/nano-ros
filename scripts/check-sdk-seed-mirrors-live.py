#!/usr/bin/env python3
"""Issue 3153 -- the nano-ros-sdk seed and the live repo hold the same files.

`ci/nano-ros-sdk/` is the reviewed copy of the NEWSLabNTU/nano-ros-sdk repo:
its build scripts and the `build-tool` workflow that publishes every prebuilt
host tool. nano-ros's own gates read the SEED (`check-qemu-configure.sh`,
`check-qemu-source-features.py`, `check-set-e-bare-assignment`, ...), so the
seed is the copy that is verified, and it is the source of truth; nano-ros-sdk
is where it is deployed.

Nothing compared the two, and by 2026-12-07 six of ten files differed in one
direction or the other: the live repo had grown a shared bundler, a host
selector and a macOS floor step the seed never saw, while two `set -e` fixes
made in the seed never reached the live repo -- and a gate here certified the
seed's QEMU configure flags long after the live script stopped carrying any.
Worse, the index stated that the live `build-qemu.sh` built the user-mode
emulator, and it did not.

This gate asks GitHub for the live tree (one request) and compares each file's
git blob id with the seed's, both ways:

  - a file in one copy and not the other FAILS;
  - a file whose blobs differ FAILS, unless `.config/sdk-seed-pending.toml`
    names that file with BOTH blob ids exactly -- a seed change reviewed here
    and not yet published to nano-ros-sdk, with its reason. If either side
    moves, the entry stops matching and the file fails again;
  - an entry that matches nothing (already published, or a stale pair) FAILS,
    so the list only shrinks.

No network, no token and a rate limit, or a GitHub error are NOT VERIFIED
(issue 1043's middle outcome), never a pass.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    import tomli as tomllib

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / "scripts" / "lib"))
import check_skip  # noqa: E402

NAME = "sdk-seed-mirrors-live"
SEED = "ci/nano-ros-sdk"
LIVE_REPO = "NEWSLabNTU/nano-ros-sdk"
LIVE_REF = "main"
PENDING = REPO / ".config" / "sdk-seed-pending.toml"
TIMEOUT_S = 15


def blob_id(data: bytes) -> str:
    """git's blob id for `data` -- the same number GitHub's tree API reports."""
    r = subprocess.run(["git", "hash-object", "--stdin"], input=data,
                       capture_output=True, check=True)
    return r.stdout.decode().strip()


def seed_tree(root: Path, seed: str) -> dict[str, str]:
    """path (relative to the seed) -> blob id, over the TRACKED seed files as
    they are in the working tree, so the gate judges what is being edited."""
    r = subprocess.run(["git", "-C", str(root), "ls-files", "-z", "--", seed],
                       capture_output=True, check=True)
    out: dict[str, str] = {}
    for rel in filter(None, r.stdout.decode().split("\0")):
        path = root / rel
        if path.is_file():
            out[rel[len(seed) + 1:]] = blob_id(path.read_bytes())
    return out


def live_tree() -> tuple[dict[str, str] | None, str]:
    """(path -> blob id, commit) of the live repo, or (None, why)."""
    url = f"https://api.github.com/repos/{LIVE_REPO}/git/trees/{LIVE_REF}?recursive=1"
    req = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json",
                                               "User-Agent": "nros-check"})
    token = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req, timeout=TIMEOUT_S) as resp:
            body = json.load(resp)
    except urllib.error.HTTPError as e:
        return None, f"GitHub answered {e.code} for {LIVE_REPO}@{LIVE_REF}"
    except (urllib.error.URLError, OSError, TimeoutError, ValueError) as e:
        return None, f"could not reach GitHub for {LIVE_REPO}@{LIVE_REF}: {e}"
    if body.get("truncated"):
        return None, f"GitHub truncated the tree of {LIVE_REPO}@{LIVE_REF}"
    tree = {t["path"]: t["sha"] for t in body.get("tree", []) if t.get("type") == "blob"}
    return tree, str(body.get("sha", "?"))[:10]


def load_pending(path: Path) -> list[dict]:
    if not path.exists():
        return []
    with path.open("rb") as fh:
        doc = tomllib.load(fh)
    rows = doc.get("pending", [])
    for i, row in enumerate(rows):
        for key in ("path", "seed_blob", "live_blob", "reason"):
            if not str(row.get(key, "")).strip():
                raise SystemExit(f"{NAME}: {path.name} entry {i + 1} has no `{key}`")
    return rows


def judge(seed: dict[str, str], live: dict[str, str], pending: list[dict]) -> list[str]:
    """Every problem, as a sentence; empty means the copies agree."""
    problems: list[str] = []
    used: set[int] = set()
    for p in sorted(set(seed) - set(live)):
        problems.append(f"{SEED}/{p} is in the seed and not in {LIVE_REPO}")
    for p in sorted(set(live) - set(seed)):
        problems.append(f"{LIVE_REPO}:{p} is live and not in the seed ({SEED}/)")
    for p in sorted(set(seed) & set(live)):
        if seed[p] == live[p]:
            continue
        hit = [i for i, row in enumerate(pending)
               if row["path"] == p and row["seed_blob"] == seed[p] and row["live_blob"] == live[p]]
        if hit:
            used.update(hit)
            continue
        problems.append(
            f"{SEED}/{p} (blob {seed[p][:10]}) differs from {LIVE_REPO}:{p} "
            f"(blob {live[p][:10]}): mirror the live file into the seed, or publish "
            f"the seed's change and list it in {PENDING.relative_to(REPO)} until it lands")
    for i, row in enumerate(pending):
        if i not in used:
            problems.append(
                f"{PENDING.relative_to(REPO)} entry for {row['path']} matches no "
                f"difference (seed {row['seed_blob'][:10]}, live {row['live_blob'][:10]}): "
                f"published or stale -- delete it")
    return problems


def self_test() -> None:
    a, b, c = "a" * 40, "b" * 40, "c" * 40
    pend = [{"path": "x.sh", "seed_blob": a, "live_blob": b, "reason": "r"}]
    cases = [
        ("identical", {"x.sh": a}, {"x.sh": a}, [], 0),
        ("differs, unlisted", {"x.sh": a}, {"x.sh": b}, [], 1),
        ("differs, listed exactly", {"x.sh": a}, {"x.sh": b}, pend, 0),
        ("listed, but live moved", {"x.sh": a}, {"x.sh": c}, pend, 2),
        ("listed, already published", {"x.sh": a}, {"x.sh": a}, pend, 1),
        ("seed-only file", {"x.sh": a, "y.sh": a}, {"x.sh": a}, [], 1),
        ("live-only file", {"x.sh": a}, {"x.sh": a, "z.sh": a}, [], 1),
    ]
    for label, seed, live, pending, want in cases:
        got = len(judge(seed, live, pending))
        if got != want:
            raise SystemExit(f"{NAME} self-test FAILED: {label}: {got} problem(s), want {want}")
    with tempfile.TemporaryDirectory() as tmp:
        p = Path(tmp) / "p.toml"
        p.write_text('[[pending]]\npath = "x.sh"\nseed_blob = "a"\nlive_blob = "b"\n')
        try:
            load_pending(p)
        except SystemExit:
            pass
        else:
            raise SystemExit(f"{NAME} self-test FAILED: an entry with no reason was accepted")
    if blob_id(b"hello\n") != "ce013625030ba8dba906f756967f9e9ca394464a":
        raise SystemExit(f"{NAME} self-test FAILED: blob id is not git's")


def main() -> int:
    self_test()
    seed = seed_tree(REPO, SEED)
    if not seed:
        print(f"{NAME}: no tracked files under {SEED}/", file=sys.stderr)
        return 1
    live, where = live_tree()
    if live is None:
        return check_skip.unverified(NAME, where)
    problems = judge(seed, live, load_pending(PENDING))
    if problems:
        print(f"{NAME}: the seed and {LIVE_REPO}@{where} disagree:", file=sys.stderr)
        for line in problems:
            print(f"  {line}", file=sys.stderr)
        return 1
    pend = len(load_pending(PENDING))
    print(f"{NAME}: OK ({len(seed)} file(s) agree with {LIVE_REPO}@{where}; "
          f"{pend} reviewed change(s) waiting to be published)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
