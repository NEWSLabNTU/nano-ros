# GitHub #6881 -- the Zephyr patch scripts' Python bodies write every file
# ATOMICALLY: to a temp file beside it, then os.replace() over it, with the
# original's mode. A reader (a west build, or another configure's check) sees
# the old file or the new one, never one cut off halfway through a rewrite.
#
# Each patch script's Python heredoc runs this first:
#     exec(open(__import__("os").environ["NROS_PATCH_ATOMIC_PY"]).read())
# (`scripts/lib/zephyr-patchset.sh` exports the variable when a script
# sources it). It replaces `open(<path>, "w")` and `Path.write_text` for the
# rest of that one Python process; every other mode is untouched.
import builtins as _nros_b
import os as _nros_os
import pathlib as _nros_pl
import shutil as _nros_sh


class _NrosAtomicWrite:
    def __init__(self, path, **kw):
        self._path = _nros_os.fspath(path)
        self._tmp = f"{self._path}.nros-tmp-{_nros_os.getpid()}"
        self._f = _nros_b._nros_real_open(self._tmp, "w", **kw)

    def write(self, data):
        return self._f.write(data)

    def __getattr__(self, name):  # flush, writelines, ... go to the temp file
        if name.startswith("_"):
            raise AttributeError(name)  # never recurse before __init__ set _f
        return getattr(self._f, name)

    def close(self):
        if self._f.closed:
            return
        self._f.close()
        try:
            _nros_sh.copymode(self._path, self._tmp)
        except OSError:
            pass  # a new file: the default mode
        _nros_os.replace(self._tmp, self._path)

    def __enter__(self):
        return self

    def __exit__(self, kind, *_):
        if kind is None:
            self.close()
        else:  # failed mid-write: leave the original as it was
            self._f.close()
            _nros_os.unlink(self._tmp)

    def __del__(self):  # `open(p, "w").write(t)`, never closed by name
        if "_f" in self.__dict__:
            self.close()


if not hasattr(_nros_b, "_nros_real_open"):
    _nros_b._nros_real_open = _nros_b.open

    def _nros_open(file, mode="r", *args, **kw):
        if mode == "w" and not args:
            return _NrosAtomicWrite(file, **kw)
        return _nros_b._nros_real_open(file, mode, *args, **kw)

    def _nros_write_text(self, data, encoding=None, errors=None, newline=None):
        f = _NrosAtomicWrite(self, encoding=encoding, errors=errors, newline=newline)
        try:
            n = f.write(data)
        except BaseException:
            f.__exit__(Exception)
            raise
        f.close()
        return n

    _nros_b.open = _nros_open
    _nros_pl.Path.write_text = _nros_write_text
