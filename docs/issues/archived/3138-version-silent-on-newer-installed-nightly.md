---
id: 3138
title: "`nros version` does not say a newer installed nightly is not the project's pin"
status: resolved
type: bug
severity: low
area: [cli, ux, release]
related: [3137]
found: 2026-12-06
resolved: 2026-12-06
---
## Seen

An installed-CLI trial (`NROS_HOME` install, no checkout). The project's
first `nros build` had written `nros-toolchain.toml` pinning
`nightly-2026-12-05`. Then nightly-2026-12-06 was installed with the
install script (`--channel nightly`), which moved the launcher's links to
it:

```console
$ ls -l $NROS_HOME/bin/nros
... nros -> .../sdk/nros/nightly-2026-12-06/bin/nros
$ nros version
nros nightly-2026-12-05
codegen version 21
...
```

`nros check` and `nros setup` in the project then behaved as 12-05 did:
the two fixes 12-06 carried (#5570, #5572) were not there, and nothing
said why. Only reading `nros-toolchain.toml` explained it. After `nros pin
nightly-2026-12-06`, both worked.

The pin is right to hold (the file says so: an update never silently
rebuilds an image with a different codegen). What is missing is the hint.

## What closes this

- When the project's pin is older than the newest installed nano-ros on
  the same channel, `nros version` says so on one line, with the command
  to adopt it:

  ```console
  $ nros version
  nros nightly-2026-12-05 (this project's pin, nros-toolchain.toml)
  newer installed: nightly-2026-12-06; adopt it with `nros pin nightly-2026-12-06`
  ```

- No network lookup: "installed" means what is under `$NROS_HOME/sdk`.
- Nothing is printed when the pin is the newest installed, or outside a
  project.
- A test with two installed versions and an older pin.

## Resolution (2026-12-06)

Inside a project with a release pin, `nros version` marks its version line
"(this project's pin, nros-toolchain.toml)" when the pin chose the running
binary, and prints `newer installed: <v>; adopt it with \`nros pin <v>\`` when
a newer version of the pin's own channel is installed. "Installed" is
`nros_launcher::launch::installed_versions`, the store listing the launcher
already uses; there is no network lookup. A nightly never counts as newer than
a stable pin, a pin that is not installed gets no hint, and nothing is added
outside a project or when the pin is the newest installed. Tests cover two
installed nightlies with the older one pinned, the other channel, and a pin
that is not installed.
