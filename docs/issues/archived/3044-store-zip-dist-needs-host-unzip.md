---
id: 3044
title: "A store `.zip` dist ran the host's `unzip`, so `nros setup` failed on a fresh host after downloading"
status: resolved
type: bug
severity: high
area: [cli, setup]
related: [3042, 0385]
found: 2026-11-30
resolved: 2026-11-30
resolved_in: "fix/store-unpacks-zip"
---

## What happened

After issue 3042, `nros setup mps2-an385-freertos` also installs the store's
ninja. On the book's fresh probe host, `just probe tutorial-c` and
`tutorial-cpp` (main + the book commit, host 139) then stopped at their first
`nros setup` (`tutorial/run-a-talker.md:46`, step 30), before either reached
the census step 3042 was about:

```text
[FAILED]  ninja — install 1.13.2: unpack prebuilt archive (dist install step):
`sh -c unzip -o /root/.nros/sdk/ninja/1.13.download -d /root/.nros/sdk/ninja/1.13.2/bin && chmod +x /root/.nros/sdk/ninja/1.13.2/bin/ninja` failed (exit status: 127)
Error: 1 package(s) failed to install (see [FAILED] above)
```

The host had no `unzip`, and the book's install chapter does not install one.
Setup's host-prerequisite report did name it ("unzip … [needed by ninja]"),
but as not fatal, so the install went ahead and failed after the download.

## Cause

The store unpacked a dist one of two ways: `tar -xf` into the prefix, or the
dist's own `install` shell step. Upstream ninja, verus and the clang-format
wheel ship zips, which `tar` cannot read, so their `install` steps ran the
host's `unzip`. Each tool declared `system = ["unzip"]` for it, and that
declaration fed a report, not a refusal. Before 3042 no board provisioned
ninja, so a user's `nros setup` never reached a zip.

The same gap existed one kind over: only `.tar.zst` had a check before the
download (issue 0385, `zstd`). A `.tar.xz` or `.tar.gz` relied on `xz` or
`gzip` being present, with nothing asking first.

## Fix

- `sdk_store::ArchiveKind` classifies every store archive by its URL: zip
  (`.zip`, `.whl`), `.tar.zst`, `.tar.xz`, `.tar.gz`. A zip is unpacked
  in-process (the `zip` crate, deflate only, on zlib-rs) into `{unpacked}`,
  so its `install` step only places files. A tarball kind names the host
  programs it runs (`tar` plus its decompressor), and `require_unpack_tools`
  refuses before the download when one is missing, naming its package for
  the host's manager. An archive of no known kind is refused before the
  download. The source-tarball road asks the same check.
- `[tool.ninja]`, `[tool.clang-format]` and `[tool.verus]` read `{unpacked}`
  and no longer declare `unzip`. `[prereq.unzip]` stays for the NuttX kernel
  build, whose own makefiles unzip archives they download.
- `scripts/lib/index_tool.py install` (the CI image path) unpacks a zip with
  Python's `zipfile` into the same `{unpacked}`, restoring each entry's mode.

Tests: `archive_kind_tests::every_shipped_archive_has_an_unpack_path` walks
every `[tool.*]` dist and source URL in the shipped index (a known kind, a
zip step that never unzips, no tool declaring `unzip`); mutated by restoring
ninja's `unzip -o {archive}` step, it fails naming `[tool.ninja]`.
`unzip_keeps_contents_and_the_executable_bit` and
`archive_kind_reads_the_suffix_and_refuses_the_rest` cover the unpack and the
table.

## Measured

On host 175, with a PATH built from `/usr/bin` minus `unzip` (`command -v
unzip` finds nothing) and an empty `NROS_HOME`: `nros setup --tool ninja` and
`nros setup --tool clang-format` both install, `ninja --version` prints
1.13.2 and `clang-format --version` 17.0.6, and no unpack directory is left
behind. `index_tool.py install ninja` under the same PATH installs an
executable `bin/ninja` (1.13.2).

`config/ci-base-tools.toml` is generated from the index
(`index_tool.py extract`), so its ninja rows read `{unpacked}` too; the CI
image installs them through `index_tool.py install`. The image still
apt-installs `unzip` (`ci/docker/apt-packages.txt`), which nothing here
needs any more and which is left for an image change.

## Acceptance

The book's probes on a fresh host: `tutorial-c` and `tutorial-cpp`, and the
host-tests nightly's `just probe installed` and `just probe checkout`, which
went red on main 669830c83f (run 46345725871) with `sh: 1: unzip: not found`
at the ninja install.
