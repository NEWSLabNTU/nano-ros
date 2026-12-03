#!/usr/bin/env python3
"""Generate the book's configuration reference from the merged catalog
(RFC-0140 D5 and D10; phase-581 W16, with phase-569 W2c).

The catalog is the configuration registry: core's
`packages/tooling/nros-zephyr-build/knobs.toml` plus every in-tree package's
`nros-knobs.toml`, merged by `scripts/lib/knob_registry.py` (the same set the
committed views and the Rust `Catalog::core()` are rendered from). The page
lists every row of it:

  - each `[[knob]]` a project states (class `public`), by owner word, with its
    `system.toml` spelling, scope, default and one line on what it is for;
  - each knob that is NOT stated directly (`carrier`, `internal`, `retired`),
    with why;
  - each `[[statement]]` (a `system.toml` selection) and the variable that
    overrides it at run time;
  - each `[[env]]` row: what a running process does with the variable;
  - every in-tree board, with whether its images have an environment (the
    board descriptor's `[board.capabilities] process_env`, else its
    platform's answer), which says where the `env` rows act at all.

Nothing on the page is typed by hand except the short prose around the
tables. **Every row of the catalog appears on the page**, and the generator
checks it on every run (`missing()`): a row the renderer drops is a failure,
not a shorter page.

The page is GITIGNORED and written by `just book` and the docs workflow: it
changes with every row a pull request adds, so a tracked copy would conflict
in the merge queue. It reads the TOML and needs no CLI, which is what lets
it be generated before mdbook (`reference/configuration-surface.md` needs
the CLI, so phase-569 W2c commits it).

Run:  python3 scripts/gen-config-reference.py [--check | --stdout | --self-test]
Gate: just check config-reference (the `--check` arm: renders in memory and
      runs the every-row check; writes nothing)
"""

from __future__ import annotations

import importlib.util
import os
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(HERE / "lib"))
import board_registry  # noqa: E402
import book_pages  # noqa: E402
import knob_registry as kr  # noqa: E402

SEEDED = "reference/configuration.md"

# The default-derivation of the committed views, reused rather than spelled a
# second time (`kconfig_defaults`, `surface`, `image_key`).
_spec = importlib.util.spec_from_file_location("gen_knob_registry", HERE / "gen-knob-registry.py")
gkr = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(gkr)

# RFC-0140 D10 (phase-581 W15): the platforms whose images run as a process
# with an environment, when a board does not state `process_env`. The Rust
# answer is `BoardDescriptor::has_process_env` (nros-cli-core
# `orchestration/board_descriptor.rs`); `self_test` holds this set to the
# platform words that function names.
PROCESS_ENV_PLATFORMS = ("posix", "threadx-linux", "nuttx")

DISPOSITION_WORDS = {
    "respect": "Followed",
    "ignore": "Ignored, with a notice",
    "refuse": "Refused: the process stops",
    "listed": "Followed (a tool or test control)",
}
CLASS_WORDS = {
    "carrier": "carries a value the build derives",
    "internal": "set by nano-ros itself",
    "retired": "retired",
}


def cell(s) -> str:
    """One table cell: one line, `|` escaped."""
    return " ".join(str(s).split()).replace("\\|", "|").replace("|", "\\|")


def user_words(text: str, by_id: dict) -> str:
    """Replace a knob's carrier spellings (`CONFIG_NROS_<ID>`, `NROS_<ID>`) in
    a prompt with its key, as `nros knob show` does (phase-569 W2b): the page
    names a knob by the one name a user writes."""
    def sub(m):
        k = by_id.get(m.group(2))
        return f"`{k}`" if k else m.group(0)
    return re.sub(r"\b(CONFIG_)?NROS_([A-Z0-9_]+)\b", sub, text)


def summary(r: dict, by_id: dict) -> str:
    text = r.get("prompt") or first_sentence(r.get("help")) or "(no description yet)"
    return cell(user_words(text, by_id))


def first_sentence(help_text) -> str:
    """The help's first sentence, from its first paragraph joined whole."""
    para = " ".join((help_text or "").strip().split("\n\n")[0].split())
    m = re.match(r"(.+?[.:;])(\s|$)", para)
    return m.group(1).rstrip(":;") if m else para


def default_text(r: dict, by_id: dict) -> str:
    kind = gkr.default_kind(r)
    if kind == "LADDER" and not r.get("type"):
        return "the platform's or board's"
    if kind == "UNSTATED":
        return "chosen by the code that reads it"
    defaults = gkr.kconfig_defaults(r)
    if not defaults:
        return "chosen by the code that reads it"
    value = defaults[-1][0]
    m = re.fullmatch(r"(?:CONFIG_)?NROS_([A-Z0-9_]+)", value)
    if m and m.group(1) in by_id:
        value = f"same as `{by_id[m.group(1)]}`"
    elif r.get("type") == "bool":
        value = {"y": "`true`", "n": "`false`"}.get(value, f"`{value}`")
    else:
        value = f"`{value.strip(chr(34))}`" if value.strip('"') else "empty"
    if len(defaults) > 1:
        value += " (another on some images: `nros knob show`)"
    return value


def package_of(row: dict, packages: list) -> str | None:
    for p in packages:
        if kr._rel(p["file"]) == row.get("file"):
            return p["package"]
    return None


def boards() -> list:
    """`[(names, platform, has_env, stated)]` of every tracked board descriptor."""
    index = board_registry.descriptor_index(ROOT)
    out = []
    for key in sorted(index["entries"]):
        e = index["entries"][key]
        names = e.get("names") or []
        if not names:
            continue
        stated = (e.get("capabilities") or {}).get("process_env")
        platform = e.get("platform", "")
        has = stated if isinstance(stated, bool) else platform in PROCESS_ENV_PLATFORMS
        out.append((names, platform, has, isinstance(stated, bool)))
    return sorted(out, key=lambda b: b[0][0])


def env_name(e: dict) -> str:
    return e["name"]


def render(reg: dict, board_rows: list) -> str:
    knobs, statements, envs = reg["knob"], reg["statement"], reg["env"]
    by_id = {k["id"]: k["key"] for k in knobs}
    packages = reg["packages"]
    L = []
    L.append("# Configuration reference\n")
    L.append("<!-- type: reference · level: 3 -->\n")
    L.append("<!-- GENERATED by scripts/gen-config-reference.py from the configuration "
             "registry. Do not edit by hand. -->\n")
    L.append("Every setting nano-ros defines or reads: the build knobs a project states, "
             "the `system.toml` selections, and the environment variables a running "
             "process reads. A knob is stated once, under its owner, in `system.toml` "
             "(`[image.<id>.knobs.<owner>] <name> = <value>`) or a board's or platform's "
             "`[knobs.<owner>]` table; `nros knob show <name>` prints its values, every "
             "default and its help. A board or RMW package outside this tree declares "
             "its own rows the same way "
             "([Declaring knobs in your own package](../extending/package-knobs.md)); "
             "`nros knob list` in your workspace lists them beside these.\n")
    L.append("How the environment variables act, with examples: "
             "[Environment variables](environment-variables.md).\n")

    # --- knobs a project states, by owner word --------------------------------
    public = [k for k in knobs if k.get("class") == "public"]
    owners = sorted({k["key"].split(".")[0] for k in public})
    L.append("## Knobs\n")
    L.append("Grouped by owner word: a core word, or the package that declares the row. "
             "*Scope* says what the value describes: an `image`, a `board` or a "
             "`platform`.\n")
    for owner in owners:
        rows = [k for k in public if k["key"].split(".")[0] == owner]
        pkg = package_of(rows[0], packages)
        L.append(f"### `{owner}`\n")
        if pkg:
            L.append(f"Declared by the package `{pkg}`.\n")
        L.append("| Knob | Scope | Default | What it is |")
        L.append("| --- | --- | --- | --- |")
        for k in rows:
            L.append(f"| `{k['key']}` | {k.get('scope', 'image')} | "
                     f"{default_text(k, by_id)} | {summary(k, by_id)} |")
        L.append("")

    other = [k for k in knobs if k.get("class") != "public"]
    L.append("## Knobs that are not stated directly\n")
    L.append("A *carrier* moves a value the build derives from other facts between "
             "build layers; stating it by hand is a second source that disagrees. A "
             "*retired* knob is refused, naming what to write instead.\n")
    L.append("| Knob | Class | What it is |")
    L.append("| --- | --- | --- |")
    for k in other:
        why = k.get("retired") or k.get("instead") or summary(k, by_id)
        cls = CLASS_WORDS.get(k.get("class"), k.get("class"))
        if k.get("carries"):
            c = str(k["carries"])
            c = f"`{by_id[c]}`" if c in by_id else user_words(c, by_id)
            cls = f"carries {cell(c)}"
        L.append(f"| `{k['key']}` | {cls} | "
                 f"{cell(user_words(why, by_id))} |")
    L.append("")

    # --- statements -------------------------------------------------------------
    overrides = {}
    for e in envs:
        if e.get("stated"):
            overrides.setdefault(e["stated"], []).append(env_name(e))
    L.append("## `system.toml` selections\n")
    L.append("Stated under `[system]` or `[image.<id>]`, or by the launch file. On a "
             "process with an environment, the variable in the last column overrides "
             "the stated value, with a warning when the two differ.\n")
    L.append("| Selection | What it is | Overridden at run time by |")
    L.append("| --- | --- | --- |")
    for s in statements:
        ov = ", ".join(f"`{n}`" for n in overrides.get(s["key"], [])) or "nothing"
        what = s.get("prompt") or (s.get("help") or "").split(". ")[0]
        L.append(f"| `{s['key']}` | {cell(what)} | {ov} |")
    L.append("")

    # --- environment variables --------------------------------------------------
    L.append("## Environment variables\n")
    L.append("Read only by a process that has an environment (the board table below). "
             "*Compared with* names the stated value a variable overrides; the process "
             "warns once when the two differ. *Defined by* is the project whose name it "
             "is: nano-ros, or ROS 2, rcutils, Rust, zenoh or Cyclone DDS, whose "
             "spellings nano-ros keeps.\n")
    L.append("| Variable | What nano-ros does | Compared with | Defined by | Notes |")
    L.append("| --- | --- | --- | --- | --- |")
    for e in envs:
        stated = f"`{e['stated']}`" if e.get("stated") else ""
        by = {"ros2": "ROS 2", "rcutils": "rcutils", "rust": "Rust", "zenoh": "zenoh",
              "cyclonedds": "Cyclone DDS"}.get(e.get("foreign"), "nano-ros")
        note = " ".join((e.get("help") or "").strip().split("\n\n")[0].split())
        L.append(f"| `{env_name(e)}` | {DISPOSITION_WORDS[e['disposition']]} | {stated} | "
                 f"{by} | {cell(note)} |")
    L.append("")

    # --- boards: has an environment ---------------------------------------------
    L.append("## Which boards have an environment\n")
    L.append("An image whose board has no process environment uses what its "
             "`system.toml` states, whatever the shell sets; `nros build` notes a "
             "variable it sees set for such an image. A board states it as "
             "`process_env = true | false` under `[board.capabilities]`; left out, the "
             "platform decides (a Linux, threadx-linux or NuttX process has one).\n")
    L.append("| Board | Platform | Has an environment |")
    L.append("| --- | --- | --- |")
    for names, platform, has, stated in board_rows:
        also = f" (also {', '.join(f'`{n}`' for n in names[1:])})" if len(names) > 1 else ""
        word = ("yes" if has else "no") + ("" if stated else ", from the platform")
        L.append(f"| `{names[0]}`{also} | `{platform}` | {word} |")
    L.append("")
    return "\n".join(L)


def missing(reg: dict, page: str) -> list:
    """Every catalog row the page does not name, as a sentence: a knob by its
    key, a statement by its key, an env row by its variable."""
    out = []
    for k in reg["knob"]:
        if f"`{k['key']}`" not in page:
            out.append(f"knob `{k['key']}` ({k.get('file')})")
    for s in reg["statement"]:
        if f"| `{s['key']}` |" not in page:
            out.append(f"statement `{s['key']}`")
    for e in reg["env"]:
        if f"| `{e['name']}` |" not in page:
            out.append(f"env row `{e['name']}` ({e.get('file')})")
    return out


def self_test() -> None:
    reg = kr.registry()
    page = render(reg, boards())
    assert not missing(reg, page), missing(reg, page)
    # The check catches a dropped row: remove one knob's line and it is named.
    k = next(k for k in reg["knob"] if k.get("class") == "public")
    dropped = "\n".join(l for l in page.splitlines() if not l.startswith(f"| `{k['key']}` |"))
    assert missing(reg, dropped) == [f"knob `{k['key']}` ({k.get('file')})"], missing(reg, dropped)
    e = reg["env"][0]
    dropped = "\n".join(l for l in page.splitlines() if not l.startswith(f"| `{e['name']}` |"))
    assert any(e["name"] in m for m in missing(reg, dropped))
    # The platform rule is the Rust one: `has_process_env` names these kinds.
    rs = (ROOT / "packages/cli/nros-cli-core/src/orchestration/board_descriptor.rs").read_text()
    m = re.search(r"fn has_process_env\(.*?matches!\(self\.platform,\s*([^)]*)\)", rs, re.S)
    assert m, "has_process_env's platform list moved: update PROCESS_ENV_PLATFORMS"
    kinds = {w.strip() for w in m.group(1).split("|")}
    assert kinds == {"Posix", "ThreadxLinux", "Nuttx"}, kinds
    # Every board that states `process_env` is shown as stated.
    b = boards()
    assert any(n[0] == "freertos-posix" and has and stated for n, _, has, stated in b), b
    assert any(p == "zephyr" and not has for _, p, has, _ in b), b


def main(argv) -> int:
    self_test()  # on the normal path too: a check run only under a flag is not run
    reg = kr.registry()
    out = book_pages.page_file(SEEDED)
    body = book_pages.relink(render(reg, boards()), SEEDED)
    gaps = missing(reg, body)
    if gaps:
        print("gen-config-reference: the page leaves out catalog rows:\n  " + "\n  ".join(gaps),
              file=sys.stderr)
        return 1
    n = len(reg["knob"]) + len(reg["statement"]) + len(reg["env"])
    if "--self-test" in argv:
        print("gen-config-reference self-test: OK")
        return 0
    if "--stdout" in argv:
        sys.stdout.write(body)
        return 0
    if "--check" in argv:
        print(f"config-reference OK -- every one of the catalog's {n} rows is on the page "
              f"({len(reg['knob'])} knobs, {len(reg['statement'])} statements, "
              f"{len(reg['env'])} env rows)")
        return 0
    os.makedirs(out.parent, exist_ok=True)
    tmp = out.with_name(out.name + ".tmp")
    tmp.write_text(body, encoding="utf-8")
    tmp.replace(out)
    print(f"wrote {out.relative_to(ROOT)} -- {n} catalog rows")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
