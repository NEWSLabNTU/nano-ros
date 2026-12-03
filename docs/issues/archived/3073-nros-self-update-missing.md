---
id: 3073
title: "`nros self update` does not exist, yet every pin file `nros build` writes tells the user it moves the launcher"
status: resolved
resolved: 2026-12-04
resolved_in: "`nros self update` (cmd/self_update.rs), answered by the fronted binary before the pin redispatch; the launcher handshake (launcher_protocol.rs) gives a too-old launcher a message naming it"
type: feature
severity: medium
area: [cli, setup, release]
related: [rfc-0095, issue-2531]
found: 2026-12-02
---

**Found by** the audit that resolved [issue 2531](2531-store-resolved-nano-ros-install-not-built.md).
**Ruling (2026-12-02, user): build it.** It is homed in phase-595 (release
channels, RFC-0148), which is pending in docs PR #5194. It is a draft, landing
after the release cut.

## What happens

```console
$ nros self update
error: unrecognized subcommand 'self'
```

But the comment `nros build` writes into every new `nros-toolchain.toml`
(`packages/cli/nros-launcher/src/pin.rs`) says:

```text
# To move it, run `nros pin`, or edit the table. `nros self update`
# moves the launcher and no pin, so an update never
# silently rebuilds your image with a different codegen.
```

[RFC-0095](../../design/0095-nros-store-is-the-root.md) D7 names the same
command: "`nros self update` moves the shim and **nothing else**". Phase-440
W7's acceptance named it ("`nros self update` leaves both outputs
byte-identical"), but nothing built it. Today a user updates by re-running the
installer with `--version <newer>`, then `nros pin <newer>`
(`book/src/guide/build/install-options.md`).

The pin-file comment stays as it is until this lands (user ruling): it
describes the intended path.

## What it must do

- **Launcher-scoped.** It moves the launcher (`$NROS_HOME/bin/nros`) and
  nothing else: never a pin, and never a project's toolchain. That is
  RFC-0095 D7, and it is why an update can never silently re-emit codegen.
- **Within the launcher's three jobs** (RFC-0095 D8: read the pin, ensure the
  toolchain, exec it). It must keep working when the launcher is OLDER than
  the toolchain it would otherwise launch. So it is answered by the launcher
  itself, before any dispatch. A pinned toolchain cannot answer it, since that
  toolchain may predate the command.
- **Release channels** (RFC-0148): stable by default, nightly by opt-in. The
  interface (a flag, or the channel the launcher was installed from) is to be
  agreed with the release owner before code.

## Interface (agreed with the release owner, 2026-12-02)

`nros self update [--channel stable|nightly] [--version <v>] [--dry-run]`

- **The launcher answers `self` itself, before it resolves any pin.** This is
  a second argv exception beside `--version`. It is safe because no toolchain
  subcommand is spelled `self`.
- **An older launcher still forwards `self update` to the toolchain.** So the
  toolchain also answers `self`: it names the installer line to re-run, rather
  than clap's "unrecognized subcommand".
- **There is no new download path.** It runs the `share/nros/install.sh` that
  every release asset ships, passing the channel and version through the
  installer's environment. The installer already chooses the asset, verifies
  its `.sha256`, unpacks it and fronts `$NROS_HOME/bin/nros` with
  `nros dev sdk front`, so checksum refusal and the fronting rules stay in one
  place.
- **Discovery uses no GitHub API.**
  - Stable: `releases/latest/download/nros-linux-<arch>.tar.zst`. GitHub
    excludes prereleases from `latest`.
  - Nightly: the rolling prerelease `nros-nightly`, whose assets are replaced
    each night (RFC-0148 D1, phase-595 W1). Same asset names.
- **The channel is stored in `$NROS_HOME/channel`,** not inside `bin/`, which
  `sdk-front` manages. `install.sh` writes it from `NROS_INSTALL_CHANNEL`
  (default `stable`), `self update --channel` rewrites it, and
  a plain re-run of `install.sh` reads the same file (phase-595 W2; there is no `nros setup --channel`, RFC-0148 D1 amended 2026-12-04).
- **The update is atomic:** the new prefix is installed beside the old one and
  the front is moved last. No pin and no project toolchain is touched.

## Acceptance

- In a project pinned to an older release, `nros self update` replaces the
  launcher with the newest one on its channel. The project's
  `nros-toolchain.toml` is byte-identical afterwards, and the next `nros build`
  dispatches to the same pinned toolchain.
- An older launcher fronting a newer pinned toolchain still answers `nros self
  update` itself.
- No network, or no newer release: it says so and exits non-zero, or zero with
  "already current". It never leaves a half-replaced binary: write the new
  launcher beside the old one, then rename.

## Resolved

Built in two changes, both on main:

- `nros self update [--channel stable|nightly] [--version <v>] [--dry-run]`.
  The fronted binary answers `self` before the pin redispatch
  (`nros-cli/src/main.rs`), so a project pinned to a release that predates
  the command never sees it. It runs the `share/nros/install.sh` its own
  release shipped, which verifies the asset's `.sha256` and fronts
  `$NROS_HOME/bin/nros`; it touches no pin and no project toolchain. The
  channel is `--channel`, else `$NROS_HOME/channel`, else stable. The
  installer says "up to date" when the channel's newest is already installed.
- The launcher handshake (RFC-0095 D8). A launcher states
  `NROS_LAUNCHER_PROTOCOL` and `NROS_LAUNCHER_VERSION` on the toolchain it
  starts. A toolchain whose `MIN_LAUNCHER_PROTOCOL` that launcher does not
  meet refuses it in one message naming both versions and `nros self
  update`, which moves no pin. A toolchain run directly is never judged.
  `nros self update --check` reports whether the channel has a newer release
  and changes nothing.

cargo-dist's `axoupdater` was evaluated and not adopted: it needs
cargo-dist's install receipt and asset names, has no recorded channel, and
does not cover the handshake.

The pin-file comment `nros build` writes ("`nros self update` moves the
launcher and no pin") is now true as written.
