"""The nightly version string, one spelling (RFC-0148 D1, GitHub #7258).

A nightly is versioned by the UTC date it was published on, plus a per-date
counter when that date already has one:

    nightly-YYYY-MM-DD      the first nightly of the date (counter 1, unwritten)
    nightly-YYYY-MM-DD.N    the N-th, N >= 2

Its tag is `nros-<version>`, and each tag names exactly one commit, forever.
`.1` is never written: the first nightly of a date keeps the name every
nightly had before the counter existed, so no old pin changes meaning.

Every Python reader of a nightly version or tag (the selector, the
publisher's backstop, the pruner, the release notes) parses it here, so the
shape and the order cannot drift between them. The Rust store sort
(`sdk_store::version_key`) orders the same strings the same way; its test
pins that.
"""
import datetime as dt
import re

VERSION_PREFIX = "nightly-"
TAG_PREFIX = "nros-" + VERSION_PREFIX
# The shape, anchored. `N` has no leading zero and is at least 2.
VERSION = re.compile(r"^nightly-(\d{4}-\d{2}-\d{2})(?:\.([2-9]|[1-9]\d+))?$")



def parse(version):
    """`(date, n)` for a nightly version, `n` = 1 for the bare date; None for
    anything else (a stable version, the rolling name, a malformed date)."""
    m = VERSION.match(version or "")
    if not m:
        return None
    try:
        d = dt.date.fromisoformat(m.group(1))
    except ValueError:
        return None
    return d, int(m.group(2) or 1)


def parse_tag(tag):
    """`(date, n)` for a dated nightly TAG (`nros-nightly-…`), else None. The
    rolling `nros-nightly` carries no date and is None."""
    if not (tag or "").startswith(TAG_PREFIX):
        return None
    return parse(tag[len("nros-"):])


def version(date, n=1):
    """The version string for the `n`-th nightly of `date`."""
    base = VERSION_PREFIX + date.isoformat()
    return base if n == 1 else f"{base}.{n}"


def tag(date, n=1):
    return "nros-" + version(date, n)


def newest(tags):
    """The newest dated nightly tag among `tags` (by date, then counter), or None."""
    dated = [(k, t) for t in tags if (k := parse_tag(t)) is not None]
    return max(dated)[1] if dated else None


def self_test():
    d = dt.date(2026, 12, 19)
    cases = [
        ("the bare date is counter 1", parse("nightly-2026-12-19") == (d, 1)),
        ("a counter parses", parse("nightly-2026-12-19.2") == (d, 2)),
        ("a two-digit counter parses", parse("nightly-2026-12-19.10") == (d, 10)),
        ("`.1` is never written, so it is not a version", parse("nightly-2026-12-19.1") is None),
        ("`.0` is not a version", parse("nightly-2026-12-19.0") is None),
        ("a leading zero is not a version", parse("nightly-2026-12-19.02") is None),
        ("a malformed date is not a version", parse("nightly-2026-13-40") is None),
        ("a stable version is not a nightly", parse("0.6.0-nros12") is None),
        ("the rolling tag is not dated", parse_tag("nros-nightly") is None),
        ("a dated tag parses", parse_tag("nros-nightly-2026-12-19.3") == (d, 3)),
        ("version() round-trips the bare date", version(d) == "nightly-2026-12-19"),
        ("version() writes a counter from 2", version(d, 2) == "nightly-2026-12-19.2"),
        ("tag() prefixes nros-", tag(d, 3) == "nros-nightly-2026-12-19.3"),
        ("newest: the counter orders within a date, numerically",
         newest(["nros-nightly-2026-12-19", "nros-nightly-2026-12-19.10",
                 "nros-nightly-2026-12-19.9", "nros-nightly"]) == "nros-nightly-2026-12-19.10"),
        ("newest: a later date beats any counter",
         newest(["nros-nightly-2026-12-18.7", "nros-nightly-2026-12-19"])
         == "nros-nightly-2026-12-19"),
        ("newest: none dated is None", newest(["nros-nightly", "nros-0.6.0-nros12"]) is None),
    ]
    return [name for name, ok in cases if not ok]


if __name__ == "__main__":
    # `nightly_version.py --check <version>`: exit 0 when <version> is a nightly
    # version, 2 when not (publish-nightly.sh's shape check, so the shell has no
    # second spelling of the pattern). `--self-test`: the cases above.
    import sys
    if sys.argv[1:2] == ["--check"] and len(sys.argv) == 3:
        sys.exit(0 if parse(sys.argv[2]) else 2)
    # `--not-older <new> <current>`: 0 when <new> is the same nightly as
    # <current> or newer, 3 when it is OLDER, 2 when either is not a nightly
    # version. publish-nightly.sh asks before moving the rolling `nros-nightly`.
    if sys.argv[1:2] == ["--not-older"] and len(sys.argv) == 4:
        new, cur = parse(sys.argv[2]), parse(sys.argv[3])
        if new is None or cur is None:
            sys.exit(2)
        sys.exit(0 if new >= cur else 3)
    if sys.argv[1:] == ["--self-test"]:
        bad = self_test()
        for b in bad:
            print(f"nightly_version: SELFTEST FAILED -- {b}", file=sys.stderr)
        if not bad:
            print("nightly_version: selftest OK")
        sys.exit(1 if bad else 0)
    print("usage: nightly_version.py --check <version> | --not-older <new> <current> | --self-test",
          file=sys.stderr)
    sys.exit(2)
