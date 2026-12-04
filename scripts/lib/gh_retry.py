"""Run `gh`, retrying a GitHub server error and nothing else (issue 3102).

A release job reads the API many times (lane runs, their jobs, artifacts),
and one HTTP 502 from api.github.com ended a release rehearsal in
`record-lane-runs.py` although nothing about the release was wrong. A 5xx is
the server's failure, so it is worth asking again; a 4xx (not found, bad
credentials, rate limit refused) is an answer about the request, and asking
again only hides it. So:

  * retry only when gh exits non-zero AND its stderr names an HTTP 5xx;
  * at most ATTEMPTS calls, sleeping BACKOFF[i] seconds between them;
  * every retry is printed to stderr, so a log shows the server was flaky;
  * after the last attempt the failure is returned as it came, never hidden.

    run(args, timeout=None) -> subprocess.CompletedProcess
    gh_json(args) -> parsed stdout, RuntimeError on failure

`python3 scripts/lib/gh_retry.py --self-test` runs the negative controls.
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
import time

ATTEMPTS = 4
BACKOFF = (10, 30, 60)  # seconds before attempts 2, 3, 4: ~100 s worst case
# gh prints `HTTP 502: Server Error (https://...)`; `gh run download` and
# older gh releases print the status text instead.
SERVER_ERROR = re.compile(
    r"\bHTTP 5\d\d\b|\b5\d\d (Bad Gateway|Service Unavailable|Gateway Time-?out|Internal Server Error)\b",
    re.IGNORECASE)


def is_server_error(stderr: str) -> bool:
    return bool(SERVER_ERROR.search(stderr or ""))


def run(args: list[str], timeout: float | None = None, *, runner=subprocess.run,
        sleep=time.sleep, attempts: int = ATTEMPTS) -> subprocess.CompletedProcess:
    """`gh <args>`; a 5xx is retried up to `attempts` calls in all."""
    for i in range(attempts):
        r = runner(["gh", *args], capture_output=True, text=True, timeout=timeout)
        if r.returncode == 0 or not is_server_error(r.stderr) or i == attempts - 1:
            return r
        wait = BACKOFF[min(i, len(BACKOFF) - 1)]
        print(f"gh_retry: gh {' '.join(args[:3])}: server error "
              f"({r.stderr.strip()[:160]}); attempt {i + 2}/{attempts} in {wait}s",
              file=sys.stderr)
        sleep(wait)
    raise AssertionError("unreachable")


def gh_json(args: list[str], timeout: float | None = None):
    r = run(args, timeout)
    if r.returncode != 0:
        raise RuntimeError(f"gh {' '.join(args)}: {r.stderr.strip()}")
    return json.loads(r.stdout)


def self_test() -> int:
    def fake(results):
        calls = []

        def runner(cmd, **_kw):
            calls.append(cmd)
            rc, err = results[min(len(calls) - 1, len(results) - 1)]
            return subprocess.CompletedProcess(cmd, rc, stdout="[]" if rc == 0 else "", stderr=err)
        return runner, calls

    slept = []
    e502 = "HTTP 502: Server Error (https://api.github.com/repos/o/r/actions/runs/1/jobs)"
    cases = []

    runner, calls = fake([(1, e502), (0, "")])
    r = run(["run", "view", "1"], runner=runner, sleep=slept.append)
    cases.append(("a 502 then success is retried once and succeeds",
                  r.returncode == 0 and len(calls) == 2))

    runner, calls = fake([(1, "HTTP 404: Not Found (https://api.github.com/x)")])
    r = run(["api", "x"], runner=runner, sleep=slept.append)
    cases.append(("a 404 is never retried", r.returncode == 1 and len(calls) == 1))

    runner, calls = fake([(1, "HTTP 403: API rate limit exceeded")])
    r = run(["api", "x"], runner=runner, sleep=slept.append)
    cases.append(("a 403 is never retried", len(calls) == 1))

    runner, calls = fake([(1, "no artifact matches any of the names provided")])
    r = run(["run", "download", "1"], runner=runner, sleep=slept.append)
    cases.append(("a failure that is not HTTP is never retried", len(calls) == 1))

    slept.clear()
    runner, calls = fake([(1, e502)])
    r = run(["run", "view", "1"], runner=runner, sleep=slept.append)
    cases.append(("a 5xx that persists stops after ATTEMPTS calls and is returned",
                  len(calls) == ATTEMPTS and r.returncode == 1 and e502 in r.stderr))
    cases.append(("the waits back off", slept == list(BACKOFF[:ATTEMPTS - 1])))

    runner, calls = fake([(1, "503 Service Unavailable"), (0, "")])
    run(["api", "x"], runner=runner, sleep=slept.append)
    cases.append(("a status-text 503 is a server error", len(calls) == 2))

    cases.append(("a 4xx is not a server error", not is_server_error("HTTP 422: Unprocessable")))
    cases.append(("a run id with 5xx digits is not a server error",
                  not is_server_error("gh run view 47502 failed: HTTP 404: Not Found")))

    failed = [n for n, ok in cases if not ok]
    if failed:
        print("gh_retry: SELFTEST FAILED -- " + "; ".join(failed), file=sys.stderr)
        return 1
    print(f"gh_retry: selftest OK ({len(cases)} cases)")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test())
    sys.exit("usage: gh_retry.py --self-test")
