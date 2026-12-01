#!/usr/bin/env python3
"""RFC-0079 — a sched_task priority pin must respect its port's address plan.

Two checks, and the second is the one that keeps the first honest:

1. **Pins against the plan.** A `[tasks.<name>.<platform>] priority = N` that
   lands in a RESERVED band is an ERROR — it puts an application sched_task on top of
   a system task that has to keep running for the application to work. A pin
   that is more urgent than a reserved band is a WARNING today: RFC-0079 makes
   that legal only by NAMING the band (`above = "transport"`), and that syntax
   does not exist yet, so warning is the honest state.

2. **The plan against the code.** Every band in a `[board.priority_plan]` is a claim
   about numbers that live in Rust. A plan free to drift from what the port
   actually does would be a second spelling of the same fact — the failure mode
   this codebase keeps paying for. So the transport band is cross-referenced
   against `FreertosScheduling::default()` and `configMAX_PRIORITIES`.

Ports with no `[board.priority_plan]` are REPORTED, not failed: most cannot express
one yet (issue 0736 gave NuttX the ability days ago; Linux/macOS still discard
priority entirely). Silence there would read as approval.

Gate: just check sched-task-priority-plan
"""

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
from tracked import tracked  # issue 0721: index lookup, not a walk
from priority_plan import load_plans, scan_pins  # RFC-0079: ONE plan reader
import per_item  # phase-472 W6 — every definition, not the first

ROOT = Path(__file__).resolve().parent.parent

def cross_reference(plans, errors):
    """Check 2 — the plan must match the code it claims to describe."""
    plan = plans.get("freertos")
    if plan is None:
        return
    cfg = (ROOT / "packages/boards/nros-board-common/src/freertos_config.rs")
    text = cfg.read_text(encoding="utf-8")
    vals = {}
    for key in ("zenoh_read_priority", "poll_priority"):
        m = re.search(rf"{key}:\s*(\d+)", text)
        if m:
            vals[key] = int(m.group(1))
    if not vals:
        errors.append(f"{cfg.relative_to(ROOT)}: could not read the transport "
                      "defaults the plan claims to mirror")
        return
    lo, hi = plan["reserved"].get("transport", (None, None))
    for key, v in vals.items():
        if lo is None or not (lo <= v <= hi):
            errors.append(
                f"priority_plan reserved.transport = [{lo}, {hi}] but "
                f"{key} = {v} in {cfg.relative_to(ROOT)} — the plan does not "
                "describe the port it belongs to")

    # POSIX: both Linux runners place the transport at one band FLOOR
    # (`nros::transport_band`), and the plan states the band. Two spellings of one fact unless something
    # compares them — the failure this whole gate exists to prevent, one level
    # up (issue 0765).
    posix_plan = plans.get("posix")
    if posix_plan is not None:
        src = ROOT / "packages/api/nros/src/transport_band.rs"
        text = src.read_text(encoding="utf-8")
        m = re.search(r"const TRANSPORT_BAND_FLOOR: u32 = (\d+);", text)
        lo, hi = posix_plan["reserved"].get("transport", (None, None))
        if m is None:
            errors.append(
                f"{src.relative_to(ROOT)}: no TRANSPORT_BAND_FLOOR — the posix plan "
                f"reserves [{lo}, {hi}] but nothing places the transport there")
        elif lo is None or not (lo <= int(m.group(1)) <= hi):
            errors.append(
                f"posix priority_plan reserves transport [{lo}, {hi}] but the board "
                f"places it at {m.group(1)} ({src.relative_to(ROOT)}) — the plan does "
                "not describe what the port does")

    hdr = ROOT / "packages/boards/nros-board-freertos/config/nros_freertos_family_config.h"
    # phase-472 W6 — the definition the COMPILER keeps (the last unconditional
    # one), and a duplicate is itself an error; a first-match read answered a
    # question about a line nothing compiles. Absent is an error too, not a skip.
    defs = [d for d in per_item.c_defines(hdr.read_text(encoding="utf-8"))
            if d.name == "configMAX_PRIORITIES" and not d.conditional]
    if len(defs) != 1 or not (defs[0].value or "").isdigit():
        errors.append(
            f"{hdr.relative_to(ROOT)}: expected exactly one unconditional numeric "
            f"`#define configMAX_PRIORITIES`, found "
            f"{[(d.line, d.value) for d in defs] or 'none'}")
    elif plan.get("range"):
        top = int(defs[0].value) - 1
        if plan["range"][1] > top:
            errors.append(
                f"priority_plan range tops out at {plan['range'][1]} but "
                f"configMAX_PRIORITIES = {defs[0].value} allows at most {top}")

    # The foreign band is a MEASURED statement (the boot task census), and the
    # two tasks it holds take their priority from these macros. A macro that
    # moves out of the band makes the plan false with nothing at run time to
    # say so, so the gate compares them. Absent or unparsable is an error.
    lo, hi = plan["reserved"].get("foreign", (None, None))
    lwip = ROOT / "packages/boards/nros-board-freertos/config/nros_freertos_family_lwipopts.h"
    posix_hdr = ROOT / "packages/boards/nros-board-freertos-posix/config/FreeRTOSConfig.h"
    # The POSIX simulator board shares the platform's plan, so its kernel
    # config is held to the same range and band.
    pdefs = [d for d in per_item.c_defines(posix_hdr.read_text(encoding="utf-8"))
             if d.name == "configMAX_PRIORITIES" and not d.conditional]
    if plan.get("range") and (len(pdefs) != 1 or not (pdefs[0].value or "").isdigit()
                              or int(pdefs[0].value) - 1 != plan["range"][1]):
        errors.append(
            f"{posix_hdr.relative_to(ROOT)}: configMAX_PRIORITIES = "
            f"{[d.value for d in pdefs] or 'none'} but the freertos priority plan's "
            f"range tops out at {plan['range'][1]}: the board runs priorities the "
            "plan does not describe")
    # phase-575 W5 -- the port's sporadic server lowers a throttled sched task
    # to this priority. It must be the plan's `throttle_floor` and lie below
    # every priority a sched task may hold, or a throttled task would share a
    # priority with a level, and the throttle would only round-robin.
    glue = ROOT / "packages/boards/nros-board-freertos/c/freertos_task_glue.c"
    tfloor = plan.get("throttle_floor")
    floor = [d for d in per_item.c_defines(glue.read_text(encoding="utf-8"))
             if d.name == "NROS_FREERTOS_BUDGET_FLOOR_PRIORITY" and not d.conditional]
    if len(floor) != 1 or not (floor[0].value or "").isdigit():
        errors.append(
            f"{glue.relative_to(ROOT)}: expected exactly one unconditional numeric "
            f"`#define NROS_FREERTOS_BUDGET_FLOOR_PRIORITY`, found "
            f"{[(d.line, d.value) for d in floor] or 'none'}")
    else:
        fv = int(floor[0].value)
        app_lo = plan["pool"].get("app", (None, None))[0]
        if tfloor is None or fv != tfloor:
            errors.append(
                f"NROS_FREERTOS_BUDGET_FLOOR_PRIORITY = {fv} ({glue.relative_to(ROOT)}) "
                f"is not the freertos priority plan's throttle_floor = {tfloor}")
        elif app_lo is not None and fv >= app_lo:
            errors.append(
                f"NROS_FREERTOS_BUDGET_FLOOR_PRIORITY = {fv} is not below the freertos "
                f"pool.app's lowest priority {app_lo}: a throttled sched task would "
                "share a priority with a level")
    threadx_plan = plans.get("threadx")
    if threadx_plan is not None:
        tlo, thi = threadx_plan["reserved"].get("foreign", (None, None))
        rv = ROOT / "packages/boards/nros-board-threadx-qemu-riscv64/c/board_threadx_qemu_riscv64.c"
        for macro, who in (("IP_THREAD_PRIORITY", "NetX Duo's IP thread"),
                           ("BSD_THREAD_PRIORITY", "NetX Duo's BSD socket thread")):
            found = [d for d in per_item.c_defines(rv.read_text(encoding="utf-8"))
                     if d.name == macro and not d.conditional]
            if len(found) != 1 or not (found[0].value or "").isdigit():
                errors.append(f"{rv.relative_to(ROOT)}: expected one numeric "
                              f"`#define {macro}`")
                continue
            v = int(found[0].value)
            if tlo is None or not (tlo <= v <= thi):
                errors.append(
                    f"{macro} = {v} ({rv.relative_to(ROOT)}) puts {who} outside "
                    f"the threadx priority plan's reserved.foreign = [{tlo}, {thi}]")
    for src, macro, who in (
        (hdr, "configTIMER_TASK_PRIORITY", "the kernel's timer service task"),
        (posix_hdr, "configTIMER_TASK_PRIORITY",
         "the POSIX simulator's timer service task"),
        (lwip, "TCPIP_THREAD_PRIO", "lwIP's tcpip_thread"),
    ):
        found = [d for d in per_item.c_defines(src.read_text(encoding="utf-8"))
                 if d.name == macro and not d.conditional]
        if len(found) != 1 or not (found[0].value or "").isdigit():
            errors.append(
                f"{src.relative_to(ROOT)}: expected exactly one unconditional "
                f"numeric `#define {macro}`, found "
                f"{[(d.line, d.value) for d in found] or 'none'}")
            continue
        v = int(found[0].value)
        if lo is None or not (lo <= v <= hi):
            errors.append(
                f"{macro} = {v} ({src.relative_to(ROOT)}) puts {who} outside "
                f"the freertos priority plan's reserved.foreign = [{lo}, {hi}]: "
                "a task nano-ros does not create sits where the plan cannot "
                "see it, and can share a priority with an application level")


def main():
    plans = load_plans()
    errors, warnings, unplanned = [], [], {}

    cross_reference(plans, errors)

    checked, declared, deferred = 0, [], {}
    for rel, sched_task, plat, prio, above in scan_pins():
        plan = plans.get(plat)
        if plan is None:
            unplanned[plat] = unplanned.get(plat, 0) + 1
            continue
        if plan.get("derived"):
            # RFC-0079 §4.1 — the band is per-IMAGE, so this checker cannot
            # judge the pin and does not pretend to. DEFERRED is a different
            # verdict from UNPLANNED: one says "checked elsewhere, here is
            # where", the other says "nobody checks this".
            deferred.setdefault(plat, {"n": 0, "plan": plan})["n"] += 1
            continue
        checked += 1
        where = f"{rel}: sched tasks.{sched_task}.{plat} = {prio}"
        bigger = plan.get("direction") == "bigger-is-urgent"
        for name, (lo, hi) in plan["reserved"].items():
            if lo <= prio <= hi:
                errors.append(
                    f"{where} lands ON the reserved `{name}` band "
                    f"[{lo}, {hi}] — an application sched task cannot share a "
                    f"priority with a system task it depends on "
                    f"({plan['source']})")
            elif (prio > hi) if bigger else (prio < lo):
                if above == name:
                    # A STATED choice. RFC-0079 §6: both orderings are
                    # legitimate; what was never acceptable is choosing by
                    # accident. Reported, not silent — the consequence is real
                    # and a reader of the build log should see it.
                    declared.append(
                        f"{where} preempts `{name}` [{lo}, {hi}] BY DECLARATION "
                        f"(`above = \"{name}\"`): this sched task can outrun the "
                        "link it publishes over, and inbound traffic waits on "
                        "it.")
                else:
                    errors.append(
                        f"{where} is MORE URGENT than the reserved `{name}` "
                        f"band [{lo}, {hi}] and does not say so. A sched task that "
                        f"outranks the transport cannot be drained or refilled "
                        f"by it (issue 0623, measured again in 0736).\n"
                        f"      Either move it into the pool "
                        f"{plan['pool']}, or state the choice on the sched task:\n"
                        f"          [tasks.{sched_task}]\n"
                        f"          above = \"{name}\"")

    for d in declared:
        print(f"  DECLARED  {d}")
    for w in warnings:
        print(f"  WARN  {w}")
    if deferred:
        print("\n  DEFERRED — the band is per-image, resolved where `.config` is known:")
        for plat, d in sorted(deferred.items()):
            print(f"        {plat:9s} {d['n']:3d} pin(s)  resolver: "
                  f"{d['plan'].get('resolver', '<unnamed>')}")
            print(f"        {'':9s}      discharge it: "
                  f"just check sched-task-priority-plan-image   (every built image)")

    if unplanned:
        print("\n  ports with NO [priority_plan], so their pins are unchecked:")
        for plat, n in sorted(unplanned.items()):
            print(f"        {plat:9s} {n:3d} pin(s)")
        print("        (reported, not failed — most cannot express a plan yet)")

    if errors:
        print("\ntier-priority-plan: FAILED")
        for e in errors:
            print(f"  {e}")
        return 1
    n_deferred = sum(d["n"] for d in deferred.values())
    print(f"\ntier-priority-plan: OK ({checked} pin(s) checked against "
          f"{len(plans)} declared plan(s), {n_deferred} deferred, "
          f"{len(declared)} declared preemption(s), {len(warnings)} warning(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
