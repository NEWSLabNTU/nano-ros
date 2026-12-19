#!/usr/bin/env python3
"""Resolve a book probe track from the generated track list — phase-522 W2.

`scripts/probe/probe-tracks.json` is generated from the board registry's
`[[probe]]` entries by `scripts/gen-board-support.py`. This is its one reader
for the shell and the workflow, so the probe harness and `weekly.yml`
cannot list different tracks.

  probe-track.py <track>      print "<chapter path>\\t<variant>\\t<board row>\\t<offline>\\t<budget>"
                              for the track (the row is "" for a track that
                              is not a board's, e.g. `workspace`; offline is
                              1 for a track replayed with no network, else 0;
                              budget is the track's wall-clock budget in
                              minutes from the first `nros setup`, "" for none)
  probe-track.py --list       print every track name, one per line
  probe-track.py --weekly     print the weekly tracks as a JSON array (the
                              `weekly.yml` matrix)
  probe-track.py --twin <track>
                              print a twin track's board facts (phase-524 W4a)
                              as shell assignments `NROS_TWIN_<FIELD>=<quoted>`,
                              list fields space-joined; nothing for a track
                              that is not a twin's
  probe-track.py --lang <track>
                              print the language tab (rust | c | cpp) the
                              track replays a tabbed chapter in (phase-537
                              W2); nothing for a track that picks none
  probe-track.py --after <track>
                              print the chapters a Tutorial track replays
                              before its own (phase-537 W5), one book/src path
                              per line, in reading order; nothing for a track
                              that replays one chapter
  probe-track.py --awaits <track>
                              print the CLI work the track's chapter is written
                              ahead of (phase-532), "; "-joined; nothing when
                              the chapter runs on today's CLI
  probe-track.py --shell <track>
                              print all five answers above for one track as
                              shell assignments (`track_row`, `PROBE_LANG`,
                              `PROBE_AFTER`, `track_awaits`, `twin_env`), each
                              exactly what `$(probe-track.py <flag> <track>)`
                              would hold. The probe harness reads a track with
                              this one call instead of five interpreter starts

An unknown track exits 2 naming every known one.
"""

import contextlib
import io
import json
import shlex
import sys
from pathlib import Path

TRACKS = Path(__file__).resolve().parent / "probe-tracks.json"


def tracks() -> list[dict]:
    return json.loads(TRACKS.read_text())["tracks"]


# The harness variable each answer lands in, and the arguments that answer it.
SHELL_ANSWERS = (("track_row", []), ("PROBE_LANG", ["--lang"]), ("PROBE_AFTER", ["--after"]),
                 ("track_awaits", ["--awaits"]), ("twin_env", ["--twin"]))


def shell(track: str) -> int:
    lines = []
    for var, flag in SHELL_ANSWERS:
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            rc = main([*flag, track])
        if rc != 0:
            return rc
        # `$(...)` drops trailing newlines; the assignment holds what it would.
        lines.append(f"{var}={shlex.quote(out.getvalue().rstrip(chr(10)))}")
    print("\n".join(lines))
    return 0


def main(argv: list[str]) -> int:
    if len(argv) == 2 and argv[0] == "--shell":
        return shell(argv[1])
    if len(argv) == 2 and argv[0] == "--twin":
        for t in tracks():
            if t["track"] == argv[1]:
                for k, v in (t.get("twin") or {}).items():
                    v = " ".join(v) if isinstance(v, list) else v
                    print(f"NROS_TWIN_{k.upper()}={shlex.quote(v)}")
                return 0
        print(f"probe: unknown track '{argv[1]}'", file=sys.stderr)
        return 2
    if len(argv) == 2 and argv[0] == "--lang":
        for t in tracks():
            if t["track"] == argv[1]:
                print(t.get("lang", ""))
                return 0
        print(f"probe: unknown track '{argv[1]}'", file=sys.stderr)
        return 2
    if len(argv) == 2 and argv[0] == "--after":
        for t in tracks():
            if t["track"] == argv[1]:
                for chapter in t.get("after") or []:
                    print(f"book/src/{chapter}")
                return 0
        print(f"probe: unknown track '{argv[1]}'", file=sys.stderr)
        return 2
    if len(argv) == 2 and argv[0] == "--awaits":
        for t in tracks():
            if t["track"] == argv[1]:
                print("; ".join(t.get("awaits") or []))
                return 0
        print(f"probe: unknown track '{argv[1]}'", file=sys.stderr)
        return 2
    if len(argv) != 1:
        print(__doc__, file=sys.stderr)
        return 2
    arg = argv[0]
    rows = tracks()
    if arg == "--list":
        print("\n".join(t["track"] for t in rows))
        return 0
    if arg == "--weekly":
        print(json.dumps([t["track"] for t in rows if t["weekly"]]))
        return 0
    for t in rows:
        if t["track"] == arg:
            print(f"book/src/{t['chapter']}\t{t['variant']}\t{t.get('row', '')}\t"
                  f"{1 if t.get('offline') else 0}\t{t.get('budget_minutes', '')}")
            return 0
    print(f"probe: unknown PROBE_PLATFORM '{arg}' (want "
          f"{'|'.join(t['track'] for t in rows)})", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
