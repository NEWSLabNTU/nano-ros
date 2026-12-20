#!/usr/bin/env python3
"""No build road calls the real-time derivation directly (RFC-0151 D6, M1).

Every road that builds an image's schedule calls `nros_rt_driver::compile`
and only renders its result. A road that calls a `derive_sched_tasks_*`
function itself is a second derivation of the same image, which is how two
answers about one system arise (rlm's design issue 52).

The same holds for the contract-level checks the roads make first (the
contract's QoS, each hazard's FTTI, the S1 stop, the fault reaction): every
road calls `nros_rt_driver::check_contract`, which runs them all in one order
and codes their refusals, so a road neither picks which it runs nor prints an
uncoded refusal (GitHub #6326). The blocking-call rule's checks, once the
road knows its levels, go through `nros_rt_driver::check_calls` the same way.
A road that names one of their `check_model` functions, or
`blocking_calls::unbounded_calls`, by a call or by an import, is refused.

Scope: the roads' source, `packages/cli/**/src/` and
`packages/core/nros-macros/src/`. Test code (`tests/` directories, and a
`#[cfg(test)] mod` to the end of its file) may compare against the
derivation, and comments are not calls. The driver crate and the derivation's
own crate are where the call legitimately lives.

Buildless (`git ls-files` + a read); self-test on the normal path.
"""

# #6326 (RFC-0151 M1).

import re
import subprocess
import sys

CALL = re.compile(r"\bderive_sched_tasks_\w+\s*\(")
# GitHub #6326: the blocking-call rule's two checks go through the driver's
# `check_calls` since M1's third PR, as the contract checks go through
# `check_contract`.
L1_CHECKS = r"(?:qos_agreement|ftti_budget|callback_record|violation_agreement|blocking_calls|fault_reaction)"
CHECKED = r"(?:check_model|unbounded_calls)"
CHECK = re.compile(
    r"\b" + L1_CHECKS + r"::" + CHECKED + r"\s*\("
    r"|\buse\s+[\w:]*\b" + L1_CHECKS + r"::\{?[^;]*\b" + CHECKED + r"\b"
)
# A verb that sizes, not a build road: `nros dev image entity-inventory --model`
# checks the contract's QoS before it sizes from it, and bakes nothing.
EXEMPT = {
    ("packages/cli/nros-cli-core/src/cmd/entity_inventory.rs", "qos_agreement"),
}
ROADS = ("packages/cli/", "packages/core/nros-macros/")


def offenders(path: str, text: str) -> list[str]:
    """Direct calls outside a `#[cfg(test)]` item.

    A `#[cfg(test)]` attribute skips the ONE item it is on, by brace depth:
    a test module, a test-only helper, or a `use`. Skipping to the end of the
    file at the first such attribute missed real calls further down (two of
    three roads, measured against main).
    """
    out = []
    skipping = False
    depth = 0
    opened = False
    for n, line in enumerate(text.splitlines(), 1):
        code = line.split("//", 1)[0]
        if not skipping and re.match(r"\s*#\[cfg\(test\)\]", line):
            skipping, depth, opened = True, 0, False
            continue
        if skipping:
            if re.match(r"\s*#\[", code) and not opened:
                continue  # further attributes on the same item
            depth += code.count("{") - code.count("}")
            opened = opened or "{" in code
            if (opened and depth <= 0) or (not opened and code.rstrip().endswith(";")):
                skipping = False
            continue
        if CALL.search(code) and not re.match(r"\s*(pub(\(\w+\))?\s+)?fn\s", code):
            out.append(f"{path}:{n}: {line.strip()}")
        m = CHECK.search(code)
        if m and not any(path == p and c in m.group(0) for p, c in EXEMPT):
            out.append(f"{path}:{n}: {line.strip()}")
    return out


def in_scope(path: str) -> bool:
    return (
        path.endswith(".rs")
        and path.startswith(ROADS)
        and "/src/" in path
        and "/tests/" not in path
        and "/third-party/" not in path
    )


def self_test() -> None:
    bad = "fn f() {\n    let d = nros_orchestration_ir::derive::derive_sched_tasks_in_plan(&m);\n}\n"
    assert offenders("x.rs", bad), "a direct call must be found"
    later = "#[cfg(test)]\nuse x::y;\n#[cfg(test)]\nfn h() {\n    derive_sched_tasks_in_plan(&m);\n}\n" + bad
    assert offenders("x.rs", later), "a call after a test-only item must still be found"
    ok = (
        "// derive_sched_tasks_in_plan( in a comment\n"
        "fn f() { let d = nros_rt_driver::compile(&i, &t, &o).schedule; }\n"
        "#[cfg(test)]\nmod tests { fn t() { derive_sched_tasks_in_plan(&m); } }\n"
    )
    assert not offenders("x.rs", ok), offenders("x.rs", ok)
    for call in (
        "fn f() { nros_orchestration_ir::qos_agreement::check_model(&m)?; }\n",
        "fn f() { callback_record::check_model(&m, follows)?; }\n",
        "use nros_orchestration_ir::callback_record::{FixedPointFollows, check_model};\n",
        "fn f() { nros_orchestration_ir::blocking_calls::check_model(m, &levels)?; }\n",
        "fn f() { let u = blocking_calls::unbounded_calls(m, &levels); }\n",
        "use nros_orchestration_ir::blocking_calls::{ImageLevels, unbounded_calls};\n",
    ):
        assert offenders("x.rs", call), f"a direct contract check must be found: {call}"
    ok_checks = (
        "fn f() { let c = nros_rt_driver::check_contract(&m, follows, o); }\n"
        "use nros_orchestration_ir::callback_record::FixedPointFollows;\n"
        "use nros_orchestration_ir::blocking_calls::ImageLevels;\n"
        "fn h() { nros_rt_driver::check_calls(&m, &levels, &o).report(r); }\n"
        "fn g() { crate::cmd::entity_inventory::check_model(&m)?; }\n"
    )
    assert not offenders("x.rs", ok_checks), offenders("x.rs", ok_checks)
    exempt = "fn f() { nros_orchestration_ir::qos_agreement::check_model(m) }\n"
    assert not offenders("packages/cli/nros-cli-core/src/cmd/entity_inventory.rs", exempt)
    assert in_scope("packages/cli/nros-cli-core/src/a.rs")
    assert not in_scope("packages/cli/nros-cli-core/tests/a.rs")
    assert not in_scope("packages/core/nros-orchestration-ir/src/derive.rs")


def main() -> int:
    self_test()
    files = subprocess.run(
        ["git", "ls-files", "--", *ROADS], capture_output=True, text=True, check=True
    ).stdout.split()
    found = []
    for f in filter(in_scope, files):
        try:
            text = open(f, encoding="utf-8").read()
        except OSError:
            continue
        found += offenders(f, text)
    if found:
        print("check-rt-driver-roads: FAIL -- a road calls the derivation or a contract check directly:")
        for line in found:
            print("  " + line)
        print(
            "Call `nros_rt_driver::compile(&Inputs, &Target, &Options)` and render its\n"
            "`Compilation`, or `nros_rt_driver::check_contract(&model, follows, origin)`\n"
            "or `nros_rt_driver::check_calls(&model, &levels, &opts)` and render its\n"
            "`Checked`, instead (RFC-0151 D6): one driver, so the roads\n"
            "cannot derive or check one image two ways."
        )
        return 1
    print(
        "check-rt-driver-roads: OK -- every road reaches the derivation through "
        "nros_rt_driver::compile, the contract checks through check_contract and the "
        "call checks through check_calls"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
