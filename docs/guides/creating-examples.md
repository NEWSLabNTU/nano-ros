# Creating Examples

**Moved.** The contributor guide to adding an example now lives in the book:
[Creating Examples](../../book-internals/src/testing/creating-examples.md).

This file is kept only so that older links do not 404. Everything it used to
carry — the canonical `examples/<plat>/<lang>/<example>/` layout, the Rust and
CMake consumption shapes, the per-platform notes and the add-an-example
checklist — is on the book page, and only the book page is maintained.

The text that was here described a shape the tree no longer has. It taught a
hand-written leaf `.cargo/config.toml` (`[build] target`, a QEMU `runner`,
`rustflags`, `[patch.crates-io]` rows) and the
`nros dev codegen rust --config --nano-ros-path …` invocation that wrote half of
it. Under [RFC-0098](../design/0098-generated-leaf-build-config.md) an example
states its board in `system.toml`, and `nros configure` generates every build setting
that choice implies into `build/<image>/nros-cargo.toml`. No build setting is
hand-written and nothing generated sits beside the package.

What an example leaf contains today: `system.toml` (board, RMW, domain,
`[[component]]` rows, network identity), a `Cargo.toml` naming its board crate
and `<pkg>_nros_derived = { path = "../../generated/nros-derived/<pkg>" }`,
the adapter crate `nros configure` / `nros build` generate with the image's RMW
backend, platform and edition features (RFC-0071 D13), `package.xml`, `src/`,
and **no `.cargo/`**. A board crate that disagrees with `[image.*] board` is
refused at `nros configure`, naming both crates
([issue 1305](../issues/archived/1305-single-package-board-crate-dep-not-generated.md)).
Phase-531 W7 step 3 retired the leaf's own `<pkg>_nros_selection` package.

## See Also

- [Creating Examples](../../book-internals/src/testing/creating-examples.md) — the live page
- [Message Generation](../../book/src/reference/message-generation.md)
- [zephyr-setup.md](../../book-internals/src/testing/zephyr-dev-setup.md) — Zephyr workspace setup
- [RFC-0098](../design/0098-generated-leaf-build-config.md) — why the leaf build
  configuration is generated from one board choice
