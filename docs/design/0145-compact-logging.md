---
rfc: 0145
title: "Compact logging: format strings stay in the ELF, the board sends indices and raw arguments, the host formats"
status: Stable
since: 2026-11
last-reviewed: 2026-11
implements-tracked-by: [phase-578]
supersedes: []
superseded-by: null
---

# RFC-0145 — Compact logging: format strings stay in the ELF, the board sends indices and raw arguments, the host formats

**Status:** Stable. Ruled 2026-11-29 by the user (three questions, below); being built in phase-578 W10.

## Summary

An image may choose a compact log format. A log call's format string, file
and line go into a section of the ELF that is not loaded onto the board. The
board sends only the string's index and the raw argument bytes, and
`nros monitor` formats the line on the host from the image's ELF. Neither the
strings nor the on-target formatter (`core::fmt` for Rust, `vsnprintf` for C)
needs to be in flash. Defmt works this way; this RFC does it inside `nros-log`
(RFC-0102), for the Rust and C surfaces at once, and keeps the text format as
the default.

## Motivation / problem

Every record is formatted on the target today:

- Rust `log_*!` writes into a stack `FormatBuffer` with `core::write!`
  (`nros-log/src/macros.rs`, `buffer.rs`, 256 B by default).
- C `RCLC_LOG_*` and C++ `RCLCPP_*` call `vsnprintf` into a 256 B buffer
  (`nros-c/c-stubs/log_fmt.c`).
- A sink receives the finished text (`Record::message`), and the platform
  sink formats it once more with a timestamp prefix
  (`nros-platform-cffi/src/log.rs`).

So a small board pays three things: the format strings and `file!()` paths in
flash, the formatter's code (`core::fmt` with its float and integer paths, or
newlib's `vfprintf`), and a 256 B buffer on the stack of every task that logs.
The board side cannot shed any of them while the text has to leave the board
finished.

The host side already has what it needs. `nros monitor` resolves the image's
run plan, and the plan carries the image's ELF (`run_plan::elf`, stored as
`plan.artifacts["elf"]`). Today it only copies console bytes through, line by
line (`target_session::spawn_console`).

## Design

### D1 — One switch per image: the `log.format` knob

`[knobs.log] format = "text" | "compact"`, an enum knob on the RFC-0049 ladder
like the other `log.*` knobs. The default is `text`, so no image changes
unless it asks. The knob reaches `nros-log/build.rs` (Rust) and the per-build
config header (C), the same carriers as `log.max_level`.

### D2 — What is interned: every call site with a literal format string

- **Rust:** `log_{trace..fatal}!`, the `_throttle` forms and the
  `params` emitter: the format literal, `file!()` and `line!()`.
- **C/C++:** `RCLC_LOG_*`, `RCLCPP_*` and `NROS_*` macros: the format
  literal, `__FILE__` and `__LINE__`.

Not interned, and so still formatted on the board as one string argument:

- `RCLCPP_*_STREAM` (it builds a runtime string);
- the `log` crate bridge (`log_compat.rs`), because a `log::Record` carries
  `fmt::Arguments`, not a literal;
- a direct `rclc_log_emit` call with a runtime `const char*`.

Those reach the host as an interned `"{}"`-shaped entry plus one string
argument, so they still print, at their old cost.

The logger NAME is not interned: it is a runtime string (a node's name or a
child's). It is sent as bytes, length-prefixed.

### D3 — Where the strings live: a non-allocated `.nros_log` section

Each call site emits one static entry into a section named `.nros_log`:

- Rust: a `#[link_section = ".nros_log"]` static the macro defines;
- C: a `static const` object with `__attribute__((section(".nros_log")))`
  the macro defines.

An entry holds the level, the format string, the file and the line, in a
fixed layout the host reads (D6). The section is placed `(INFO)` in the
linker script, as defmt's `.defmt` is: it stays in the ELF, takes no flash
and no RAM, and its addresses start at 0. **An entry's index is its address
in that section.** The board never dereferences it; it only sends it.

Every road needs that placement in its linker script. The FreeRTOS Cortex-M
script already places one custom section (`.nros_boot_config`), so the
pattern exists. A road without the placement builds `compact` as a refusal
naming the road, never as silently loaded strings (D7).

### D4 — The record carries the index and encoded arguments

In `compact` mode the macros do not format. They encode each argument with a
small trait (`nros_log::compact::Encode`) for the types a log line uses:
integers, `bool`, `char`, `f32`/`f64`, `&str` and byte slices. Any other type
is encoded as a `&str` produced by its `Display` on the board, which keeps the
formatter only for images that log such types. C encodes by walking the
format string's `%` conversions against `va_list` (a parser, not a
formatter): `d i u x X o c s p f e g` with the `l`/`ll`/`z`/`h` lengths.

The encoded bytes go into a fixed buffer (the knob `log.buffer_bytes`, as
today) and reach sinks through `Record`, which gains the compact form
alongside `message`.

### D5 — The wire: one ASCII-safe line per record

A compact record leaves the board as one line:

```
\x1bNL1:<base64 of frame>\n
```

The frame is: index (LEB128), severity (1 byte), timestamp in ns (LEB128,
or absent when the image has no clock), the logger name (length-prefixed),
then the encoded arguments. Base64 costs a third more bytes on the wire.
That buys a line that survives every console kind (semihosting, serial, RTT,
stdio), the line splitting in `spawn_console`, `console.log` and `--expect`,
and a terminal that is not running `nros monitor`. A raw binary frame would
need its own framing on every one of those paths.

**Amended (2026-11-29, during the build): the GNU build-id, not a table
hash.** There is no boot table line. Every frame starts with a version byte
and the first 4 bytes of the image's GNU build-id (the linker's
`.note.gnu.build-id`, placed in flash between `__nros_build_id_start` and
`__nros_build_id_end`), then the entry's index, the call site's line and its
format length, a flags byte, the optional timestamp and the arguments. The
host compares the build-id with the ELF it loaded; the line and format
length are a second check per record. Reasons: a per-frame check needs no
state across lines, so a monitor attached mid-run decodes from its first
line; and the build-id is a property every linker already writes, where a
table hash needed a post-link step on every road. A compact image links
with `--build-id` (both roads add it for that format only, so a text image
carries no note and its loadable bytes are what they were), and the linker
script refuses a compact image without one.

The logger name and severity are not in the frame either: the board's text
prefix (`[LEVEL] name: `, and the timestamp the platform sink adds) stays as
text in front of the marker, and the host replaces only the marker and its
payload.

### D6 — The host: `nros monitor` formats with the image's ELF

`nros monitor` (and `nros run`, which shares the console) reads `.nros_log`
from `run_plan::elf(plan)` once at start. Then, for each console line:

- **a `\x1bNL1:` line:** decode, look up the entry, and format it. Rust entries
  use the `{}` / `{:?}` / `{:x}` / width and precision subset; C entries use
  printf. It prints the same `[LEVEL] name: message` shape the text sinks
  print today, so `--expect` patterns are unchanged;
- **any other line:** pass it through unchanged, as now.

`--elf <path>` names the ELF for a bare `--port` session, which has no plan.

### D7 — Failure is loud and loses nothing

- **No ELF** (a bare `--port` and no `--elf`): each compact line prints as
  `[compact log #<index>, <n> argument bytes: no ELF to read it; pass --elf]`.
  It is never dropped.
- **Build-id mismatch** (the board runs another build): each line prints as
  `[compact log #<index>: the board runs build <id>, the ELF is build <id>]`.
- **Index not in the table:** the same, per line.
- **A text-only sink in a compact image:** `rosout` (it publishes a finished
  string) and a user sink added at run time both need text. A compact image
  that NAMES `rosout`, in its `features` or in a `node_interfaces` list, is a
  build refusal (ruled 2026-11-29; the stock `/rosout` is dropped instead,
  D8). The refusal names the ways back: stop naming `rosout`; when the format
  came from the environment or the board, state it in the image's own
  `[image.<id>.knobs.log]`, which drops the stock `/rosout` (D8); or log in
  the text format. `add_sink` / `rclc_log_add_sink` returns an error
  with the same remedy, rather than handing the sink an empty message.
- **A road without the `(INFO)` placement:** build refusal (D3).

### D8 — A compact image drops the stock `/rosout`; a named one is refused

Every image gets the stock node interfaces (parameter services, `/rosout`,
`use_sim_time`) unless it states `node_interfaces = "none"`. A compact image
cannot serve the `/rosout` among them (D7), so refusing it would make every
stock image that turns compact on also opt out of the parameter services it
can serve. Instead, an image whose own knob table (`[image.<id>.knobs.log]`
over `[image_defaults.knobs.log]`) states `format = "compact"` and that would
get the stock set resolves to the stock set WITHOUT `/rosout`. The build
prints a note saying so, once per image:

```text
nros build: note: image `<id>` logs in the compact format, so it does not
publish /rosout (its log lines are decoded on the host instead); the other
stock node interfaces are kept
```

The drop is one rule in the node-interface module that every `system.toml`
reader composes an image's features through, so the build, the pools and the
sizing descriptor agree. The result is the ordinary list form of the switch,
`node_interfaces = ["param_services", "sim_time"]`, and the overlay
`nros configure` writes records it that way.

Two cases still meet D7's refusal, by design:

- An image that names `rosout`, in `features` or in a `node_interfaces` list.
  A statement is never dropped in silence.
- An image that takes `compact` from somewhere other than its own knob table
  (the environment, a board's `[knobs]`). The feature list is composed before
  those rungs are resolved, so the stock `/rosout` stays and `nros-log`
  refuses it, naming the remedies.

## Alternatives considered

- **Use defmt itself.** Its encoding fits, and the stm32f4 port already links
  it, but only as a wrapper around finished text. It is Rust-only, so the C
  and C++ surfaces, which most small-board images use, would gain nothing.
  Its `{=type}` format syntax also differs from both `core::fmt` and printf,
  so every call site would change. Its framing assumes RTT.
- **Hash the format string instead of placing it in a section.** A hash
  needs a host-side table produced by a separate build step, and so a
  carrier and a staleness rule. The section is in the ELF the host already
  locates.
- **Raw binary frames.** Smaller on the wire, but the console paths are line
  based today (D5), and an un-monitored terminal would show noise.
- **Intern only Rust.** That halves the work and misses C, whose
  `vsnprintf` is the larger flash cost on these boards.

## Rulings (2026-11-29, the user)

1. **Wire: base64 text lines (D5), not raw binary frames.** Every console
   path stays line based. The cost on the slowest console (semihosting under
   QEMU) is measured in phase-578 W10 and recorded here.
2. **`rosout` is refused in a compact image (D7)**, and the refusal names
   `log.format = "text"` as the way to get it back. The formatter is not kept
   on the board for `rosout`'s sake.
3. **C/C++ are interned in v1 (D2, D4)**, alongside Rust.
4. **(2026-12-01) The stock `/rosout` is dropped, not refused (D8).** A
   compact image keeps the rest of the stock node interfaces and the build
   prints a note; an image that names `rosout` explicitly is still refused.
   This amends ruling 2 for the stock set only.

## Not in scope

- Making `compact` the default for small boards. That is a separate decision
  after the W10 measurement.
- Interning C++ `RCLCPP_*_STREAM` call sites.

## Changelog

- 2026-11 — created (Draft) for phase-578 W10.
- 2026-11-29 — Stable: the user ruled (1) base64 lines, (2) `rosout` refused with the way back named, (3) C/C++ in v1. Open questions resolved into Rulings and Not in scope.
- 2026-11-29 — D5 amended: the GNU build-id prefix in every frame replaces the boot table hash; the frame carries no logger name or severity.
- 2026-12-01 — Implementation notes: a C/C++ call site keeps its format string in flash too, because the board walks it to read its va_list (D4); C++'s `RCLCPP_*` and `NROS_*` macros share the C call site. Measured in phase-578 W10.
- 2026-12-01 — D8 added (user ruling 4): a compact image drops the STOCK `/rosout` with a build note and keeps the other stock node interfaces; a `rosout` named in `features` is still refused (D7 amended).
- 2026-12-02 — D5: `--build-id` is linked for a compact image only (release-owner ruling: a default text image stays byte-identical in its loadable bytes).
- 2026-12-15 — D7 and D8 agree that a `rosout` named in a `node_interfaces` list is refused too; D8's drop resolves to the ordinary `node_interfaces` list, with no spelling of its own.
