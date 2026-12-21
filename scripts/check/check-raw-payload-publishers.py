#!/usr/bin/env python3
"""A program that publishes hand-built bytes does it through a RAW publisher.

A typed publisher refuses a serialized sample past its type's stated bound, so
a test program that declares `Int32` and sends 64 bytes publishes nothing. Four
bench programs did, and only the nightly runs them (GitHub #7460, after #7303
added the refusal).

The rule: in a Rust file under `packages/testing/`, a publisher bound by
`let p = ... create_publisher*::<T>(...)` is never sent `p.publish_serialized(`,
unless `T` states no bound (`NO_BOUND`). Create it with `create_publisher_raw`
and the type's `TYPE_NAME` / `TYPE_HASH` instead: the wire type is the same.

Reads source text: a publisher that reaches the call through a struct field, a
function argument or a new name is not seen.
"""

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
NAME = "raw-payload-publishers"

# Types whose size is unlimited, so no sample of theirs is refused.
NO_BOUND = re.compile(r"(?:^|::)(?:String|\w+MultiArray)$")
BIND = re.compile(r"\blet\s+(?:mut\s+)?(\w+)\s*(?::[^=;]+)?=\s*([^;]*?);", re.S)
TYPED = re.compile(r"\.create_publisher(?!_raw)\w*::<\s*([\w:]+)")


def scan(text: str) -> list[tuple[int, str, str]]:
    """`(line, name, type)` of each typed publisher that is sent raw bytes."""
    # Comments go first, their newlines kept so line numbers hold.
    text = re.sub(r"//[^\n]*", "", text)
    out = []
    for m in BIND.finditer(text):
        typed = TYPED.search(m.group(2))
        if typed is None or NO_BOUND.search(typed.group(1)):
            continue
        name = m.group(1)
        # Up to where the name is bound again.
        rest = text[m.end() :]
        again = re.search(rf"\blet\s+(?:mut\s+)?{name}\b", rest)
        scope = rest[: again.start()] if again else rest
        if re.search(rf"\b{name}\s*\.\s*publish_serialized\s*\(", scope):
            out.append((text.count("\n", 0, m.start()) + 1, name, typed.group(1)))
    return out


def self_test() -> list[str]:
    raw = "let p = node.create_publisher_raw(t, N, H)?;\np.publish_serialized(&b);"
    cases = [
        ("typed", 'let p = node.create_publisher::<Int32>("/t")?;\np.publish_serialized(&b);', 1),
        (
            "typed, with QoS, over lines",
            "let p = node\n  .create_publisher_with_qos::<std_msgs::msg::Int32>(\n  t, q)\n"
            "  .expect(m);\nif p.publish_serialized(&b).is_err() {}",
            1,
        ),
        ("raw", raw, 0),
        ("no bound", "let p = n.create_publisher::<UInt8MultiArray>(t)?;\np.publish_serialized(&b);", 0),
        ("typed publish", "let p = n.create_publisher::<Int32>(t)?;\np.publish(&m);", 0),
        ("bound again as raw", "let p = n.create_publisher::<Int32>(t)?;\np.publish(&m);\n" + raw, 0),
        ("in a comment", "let p = n.create_publisher::<Int32>(t)?;\n// p.publish_serialized(&b);", 0),
    ]
    return [f"{w}: {len(scan(t))} finding(s), want {n}" for w, t, n in cases if len(scan(t)) != n]


def main() -> int:
    broken = self_test()
    if broken:
        print(f"{NAME}: SELF-TEST FAILED\n  " + "\n  ".join(broken), file=sys.stderr)
        return 1
    files = subprocess.run(
        ["git", "ls-files", "packages/testing/*.rs"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    ).stdout.split()
    bad = []
    for f in files:
        path = ROOT / f
        if path.is_file():
            bad += [(f, *hit) for hit in scan(path.read_text(encoding="utf-8"))]
    if bad:
        print(f"{NAME}: a typed publisher is sent hand-built bytes:", file=sys.stderr)
        for f, line, name, ty in bad:
            print(f"  {f}:{line}: `{name}` is typed `{ty}`", file=sys.stderr)
        print(
            "A typed publisher refuses a sample past its type's bound. Create it with\n"
            "`create_publisher_raw(topic, <T as RosMessage>::TYPE_NAME, <T as RosMessage>::TYPE_HASH)`.",
            file=sys.stderr,
        )
        return 1
    print(f"{NAME}: OK ({len(files)} files; self-test: ok)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
