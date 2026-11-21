# Declaring knobs in your own package

<!-- type: reference · level: 4 -->

A board, platform or RMW package can give its users settings of its own,
with no change to nano-ros: build knobs an image states in `system.toml`, and
variables its code reads at run time. This page is the file's format. The
board and RMW chapters say where the file goes in each package:
[Add a board](add-a-board.md#declaring-knobs-in-your-own-package) and
[Write a custom RMW backend](custom-rmw.md#declaring-knobs-in-your-own-package).

## The file

Write the rows in `nros-knobs.toml`, beside the package's descriptor
(`nros-board.toml`, `nros-platform.toml` or `nros-rmw.toml`). The file's
presence is the declaration: the scan that finds the descriptor finds the
file, so no descriptor field names it.

```toml
owner = "myproto"

[[knob]]
key = "myproto.rx_slots"
scope = "image"
class = "public"
type = "int"
prompt = "Receive slots"
kconfig_attrs = ["default 2", "range 1 16"]
help = """
How many receive slots the backend keeps.
"""

[[env]]
key = "myproto.trace"
disposition = "listed"
parse = "bool"
help = "Set to 1 to trace every frame."
```

| Field | Row | What it says |
| --- | --- | --- |
| `owner` | the file | The package's owner word (below) |
| `key` | both | `<owner>.<name>`, the one name you author |
| `scope` | knob | What the value describes: `image`, `board` or `platform` |
| `class` | knob | `public` for a knob a user states |
| `type` | knob | `int`, `bool`, `hex` or `string` |
| `prompt`, `help` | both | One line, and the full text `nros knob show` prints |
| `kconfig_attrs` | knob | The default and the range, as Kconfig lines (`default 2`, `range 1 16`) |
| `disposition` | env | `listed`: your code reads it, with no `system.toml` value to compare |
| `parse` | env | `str`, `int` or `bool` |

## The owner word

The owner word is derived from the package, never chosen:

- an RMW package: its RMW name, the word an image writes in `rmw = "<name>"`;
- a platform package: its platform name;
- a board package: one of the board keys it defines, with `-` read as `_`
  (`my-stm32f4` gives `my_stm32f4`). A package that defines several keys
  names one of them in its `owner` line.

The `owner` line must equal the derived word, and every key starts with it.
Two packages with one owner word stop the load and name both files, and so
does a row whose name another row already spells.

## The name

A key is two lower-case words, `<owner>.<name>`. A size ends `_bytes` and its
value is in bytes, a duration ends `_ms` or `_us`, and a count has no unit
suffix. Every other spelling derives from the key:

| Where | Spelling of `myproto.rx_slots` |
| --- | --- |
| An image's `system.toml` | `[image.<id>.knobs.myproto] rx_slots = 4` |
| The build variable | `NROS_MYPROTO_RX_SLOTS` |
| Zephyr Kconfig | `CONFIG_NROS_MYPROTO_RX_SLOTS` |
| The run-time variable of `myproto.trace` | `NROS_MYPROTO_TRACE` |

A row that breaks the rule fails to load in your user's build, naming the
row and the rule.

## Reading the rows

From the package's build script:

```rust
// build.rs
fn main() {
    nros_knob_build::emit(env!("CARGO_MANIFEST_DIR"));
}
```

```rust
// src/lib.rs
pub mod knobs {
    include!(concat!(env!("OUT_DIR"), "/nros_knobs.rs"));
}
```

Each knob becomes a constant holding the value the image stated, else the
row's default (`knobs::RX_SLOTS`), and each `[[env]]` row a constant holding
the variable's name. Add `nros-knob-build` to the package's
`[build-dependencies]`.

## Listing them

`nros knob list` in a workspace that holds the package lists its rows beside
nano-ros's own, with the package and the root it was found in, and
`nros knob show <key>` prints one. nano-ros's own rows are on the
[Configuration reference](../reference/configuration.md).

A Zephyr application with no `system.toml` sees the package's knobs only if
the package is its own Zephyr module: `nros knob render --kconfig <package>`
writes that module's `Kconfig` from the file, and the package commits it.
