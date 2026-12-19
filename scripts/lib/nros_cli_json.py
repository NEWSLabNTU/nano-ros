"""One `nros … --json` call per run, shared by the check scripts that ask it.

GitHub #7130. Several gates ask this checkout's CLI the same question (`nros
knob list --json`, `nros help --aliases --json`, `nros rmw list --json`), each
spawning it again, and a gate run spawns many of them.

    cli_json(args, *, cli=None, workspace=None, cwd=None, env=None)

runs `nros <args> --json` (with `--workspace <workspace>` when given) and
returns the parsed JSON. Each distinct call runs at most once per process.
Inside a gate lane, which exports `NROS_GATE_CACHE_DIR` (a directory that
`scripts/build/gate-lane.sh` creates per run and deletes when the run ends),
the answer is also kept on disk there, so sibling gates of that one run share
one spawn.

The disk cache is never kept across runs. The CLI's answer depends on more
than its arguments: a workspace's CONTENTS (`system.toml`, launch files,
`package.xml`) move it, and a key cannot name inputs it does not know. One run
reads one tree, so within a run the answer is the same. Outside a lane there
is no run id and nothing goes to disk. The key still covers what is known to
move the answer: the binary (path, size, mtime), the arguments, the workspace,
the cwd, the explicit `env`, and every `NROS_*` variable of the environment.

Pure apart from the spawn: it lists no files and walks nothing.
"""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any, Mapping, Sequence

CACHE_ENV = "NROS_GATE_CACHE_DIR"

_memo: dict[str, Any] = {}


class CliJsonError(RuntimeError):
    """The CLI exited non-zero, or printed something that is not JSON."""

    def __init__(self, cmd: Sequence[str], returncode: int, stderr: str, why: str = ""):
        self.cmd, self.returncode, self.stderr = list(cmd), returncode, stderr
        head = why or f"exited {returncode}"
        super().__init__(f"`{' '.join(self.cmd)}` {head}:\n{stderr.strip()}")


def _default_cli() -> str:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import source_locate  # noqa: E402

    found = source_locate.nros_cli_bin(checkout_only=True)
    if not found:
        raise CliJsonError(["nros"], -1, "", "has no build in this checkout (run `just setup-cli`)")
    return found


def _key(cli: str, argv: Sequence[str], cwd: str | None, env: Mapping[str, str] | None) -> str:
    st = os.stat(cli)
    nros_env = sorted((k, v) for k, v in os.environ.items() if k.startswith("NROS_")
                      and k != CACHE_ENV)
    doc = [os.path.realpath(cli), st.st_size, st.st_mtime_ns, list(argv),
           os.path.abspath(cwd) if cwd else os.getcwd(),
           sorted((env or {}).items()), nros_env]
    return hashlib.sha256(json.dumps(doc).encode()).hexdigest()


def cli_json(args: Sequence[str], *, cli: str | os.PathLike | None = None,
             workspace: str | os.PathLike | None = None, cwd: str | os.PathLike | None = None,
             env: Mapping[str, str] | None = None) -> Any:
    """`nros <args> --json`, parsed; see the module docs for the caching.

    `--json` is appended unless `args` holds it. `env` is ADDED to the
    inherited environment. Raises `CliJsonError` on a failure, which is never
    cached."""
    cli = str(cli) if cli is not None else _default_cli()
    argv = [*args] + ([] if "--json" in args else ["--json"])
    if workspace is not None:
        argv += ["--workspace", str(workspace)]
    cwd = str(cwd) if cwd is not None else None
    key = _key(cli, argv, cwd, env)
    if key in _memo:
        return _memo[key]
    disk = os.environ.get(CACHE_ENV)
    path = Path(disk) / "cli-json" / f"{key}.json" if disk else None
    if path is not None and path.is_file():
        try:
            _memo[key] = json.loads(path.read_text(encoding="utf-8"))
            return _memo[key]
        except (OSError, ValueError):
            pass  # a torn or foreign file: ask again
    r = subprocess.run([cli, *argv], capture_output=True, text=True, cwd=cwd,
                       env={**os.environ, **env} if env else None, check=False)
    if r.returncode != 0:
        raise CliJsonError([cli, *argv], r.returncode, r.stderr)
    try:
        doc = json.loads(r.stdout)
    except ValueError as e:
        raise CliJsonError([cli, *argv], 0, r.stderr, f"printed no JSON ({e})") from None
    _memo[key] = doc
    if path is not None:
        path.parent.mkdir(parents=True, exist_ok=True)
        fd, tmp = tempfile.mkstemp(dir=path.parent, suffix=".tmp")
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(r.stdout)
        os.replace(tmp, path)
    return doc


def self_test() -> None:
    """A fake CLI that counts its spawns: one per distinct call per process,
    one per run across processes inside a lane, none on disk outside one, a
    new key when the binary, the args or an `NROS_*` variable moves, and a
    failure that is raised and never cached."""
    with tempfile.TemporaryDirectory() as d:
        d = Path(d)
        count = d / "count"
        fake = d / "nros"
        fake.write_text(
            "#!/bin/sh\n"
            f"echo x >> '{count}'\n"
            'if [ "$1" = fail ]; then echo boom >&2; exit 3; fi\n'
            'printf \'{"args": "%s", "x": "%s"}\\n\' "$*" "$NROS_X"\n')
        fake.chmod(0o755)

        def spawns() -> int:
            return len(count.read_text().splitlines()) if count.exists() else 0

        saved = {k: os.environ.get(k) for k in (CACHE_ENV, "NROS_X")}
        try:
            os.environ.pop(CACHE_ENV, None)
            _memo.clear()
            a = cli_json(["knob", "list"], cli=fake)
            b = cli_json(["knob", "list", "--json"], cli=fake)
            assert a == b == {"args": "knob list --json", "x": ""} and spawns() == 1, (a, spawns())
            cli_json(["knob", "list"], cli=fake, workspace=d)
            assert spawns() == 2, "a workspace is part of the call"
            _memo.clear()
            cli_json(["knob", "list"], cli=fake)
            assert spawns() == 3, "outside a lane, a new process asks again"
            assert sorted(p.name for p in d.iterdir()) == ["count", "nros"], \
                "nothing goes to disk outside a lane"
            os.environ["NROS_X"] = "1"
            assert cli_json(["knob", "list"], cli=fake)["x"] == "1" and spawns() == 4, \
                "an NROS_* variable is part of the key"
            # Inside a lane: a second process of the same run reads the disk.
            os.environ[CACHE_ENV] = str(d / "run")
            _memo.clear()
            cli_json(["rmw", "list"], cli=fake)
            _memo.clear()
            cli_json(["rmw", "list"], cli=fake)
            assert spawns() == 5, f"a sibling gate of the same run spawned again ({spawns()})"
            # A rebuilt binary is a different key.
            _memo.clear()
            st = os.stat(fake)
            os.utime(fake, ns=(st.st_atime_ns, st.st_mtime_ns + 1_000_000_000))
            cli_json(["rmw", "list"], cli=fake)
            assert spawns() == 6, "a rebuilt CLI read its predecessor's answer"
            # A failure raises and is never cached.
            for _ in range(2):
                try:
                    cli_json(["fail"], cli=fake)
                except CliJsonError as e:
                    assert e.returncode == 3 and "boom" in e.stderr, e
                else:
                    raise AssertionError("a failing call returned")
            assert spawns() == 8, "a failure was cached"
        finally:
            for k, v in saved.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
            _memo.clear()


if __name__ == "__main__":
    if sys.argv[1:] != ["--self-test"]:
        sys.exit("usage: nros_cli_json.py --self-test")
    self_test()
    print("nros_cli_json: self-test OK")
