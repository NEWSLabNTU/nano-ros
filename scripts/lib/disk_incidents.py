#!/usr/bin/env python3
"""#5201 -- one place that RECORDS what the disk tools did, so it can be counted.

The entry floor (scripts/build/disk-floor.sh), the during-run guard
(scripts/build/disk-guard.py) and the weekly sweep (scripts/maint/
disk-sweep.py) each print what they did and then forget it. Phase-596 W4's
acceptance counts disk incidents, and a count needs a record. Each tool calls
`record()` once per event; the event is one JSON line appended to

    $NROS_DISK_INCIDENTS_FILE, else
    ${XDG_STATE_HOME:-~/.local/state}/nano-ros/disk-incidents.jsonl

The file is per user and per host. Every line carries `host`, so files from
several hosts can be read together (`disk-incidents.py --file A --file B`).

Kinds:
  refused     an entry point refused to start below its floor
  stopped     the guard stopped a run that crossed its floor
  sweep-run   one run of disk-sweep (the host list is built from these)
  sweep-loss  a sweep run after which a tracked or unignored file was gone
  disk-reclaim  one --apply run of disk-reclaim (merged worktrees' build output)

Recording is best effort and NEVER fails its caller: a disk too full to take
one more line is the very situation being recorded, and the refusal or the
stop must still happen. A failed write prints one warning and returns False.

    python3 scripts/lib/disk_incidents.py record <kind> key=value ...

is the shell's way in (disk-floor.sh uses it); values that parse as integers
are stored as integers.
"""
from __future__ import annotations

import datetime as _dt
import json
import os
import socket
import sys
from pathlib import Path

KINDS = ("refused", "stopped", "sweep-run", "sweep-loss", "disk-reclaim")
# What a host reaching its floor looks like. A sweep run is not an incident.
INCIDENT_KINDS = ("refused", "stopped", "sweep-loss")


def state_file() -> Path:
    explicit = os.environ.get("NROS_DISK_INCIDENTS_FILE", "")
    if explicit:
        return Path(explicit)
    base = os.environ.get("XDG_STATE_HOME", "") or os.path.join(
        os.path.expanduser("~"), ".local", "state")
    return Path(base) / "nano-ros" / "disk-incidents.jsonl"


def _now() -> str:
    return _dt.datetime.now(_dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def record(kind: str, path: Path | None = None, **fields) -> bool:
    """Append one event. Returns whether it was written; never raises."""
    if kind not in KINDS:
        print(f"disk-incidents: unknown kind {kind!r}; not recorded", file=sys.stderr)
        return False
    line = {"ts": _now(), "host": socket.gethostname(), "kind": kind, **fields}
    target = path or state_file()
    try:
        target.parent.mkdir(parents=True, exist_ok=True)
        # One write of one line in append mode: concurrent writers on one host
        # interleave whole lines, never parts of them.
        data = (json.dumps(line, sort_keys=True) + "\n").encode()
        fd = os.open(target, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o644)
        try:
            os.write(fd, data)
        finally:
            os.close(fd)
        return True
    except OSError as e:
        print(f"disk-incidents: could not record a {kind} event in {target}: {e}",
              file=sys.stderr)
        return False


def _coerce(v: str):
    try:
        return int(v)
    except ValueError:
        return v


def main(argv: list[str]) -> int:
    if len(argv) >= 2 and argv[0] == "record":
        fields = {}
        for kv in argv[2:]:
            if "=" not in kv:
                print(f"disk-incidents: {kv!r} is not key=value", file=sys.stderr)
                return 2
            k, v = kv.split("=", 1)
            fields[k] = _coerce(v)
        record(argv[1], **fields)
        # A failed record is a warning, never the caller's failure.
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
