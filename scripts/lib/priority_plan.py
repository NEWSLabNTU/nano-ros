"""RFC-0079 priority address plans — ONE reader for both consumers.

`check-sched-task-priority-plan.py` enforces plans; `dev/priority-collision-report.py`
reports on them. They had a table each for about an hour, which is the second
spelling this codebase keeps paying for — and the plan tables are precisely the
thing whose whole value is being the single place a band is written down.
"""

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import system_toml  # noqa: E402  issue 2587, the one system.toml reader
from tracked import tracked  # issue 0721: index lookup, not a walk

ROOT = Path(__file__).resolve().parent.parent.parent

# Phase 536 W3: `[tasks.*]`; the pre-rename `[tiers.*]` is refused since
# rlm v0.3.11, so only the new key can carry a pin.
SCHED_TASK_PLAT_RE = re.compile(r"^\[tasks\.([A-Za-z0-9_]+)\.([A-Za-z0-9_]+)\]\s*$")
SCHED_TASK_RE = re.compile(r"^\[tasks\.([A-Za-z0-9_]+)\]\s*$")
PRIO_RE = re.compile(r"^priority\s*=\s*(-?\d+)")
PAIR_RE = re.compile(r"\[\s*(-?\d+)\s*,\s*(-?\d+)\s*\]")


def _parse_plan_block(text, header, source, platform=None):
    """Pull one `[<header>]` table out of `text` as a plan dict.

    Shared by the platform and board readers so the two cannot drift — the
    thing this module's own docstring says is the whole point.
    """
    # NOT `if header not in text` — that is satisfied by a COMMENT naming the
    # table, and this file's own strip-comment note documents exactly that
    # hazard for `<nano_ros_provides>` (issue 0516). Measured here: the boards
    # that MOVED their plan to the platform kept a comment saying where it went,
    # and the substring test then produced an empty plan that "conflicted" with
    # the platform's. The table must actually be ENTERED.
    if header not in text:
        return None
    in_plan = False
    seen_table = False
    plan = {"reserved": {}, "pool": {}, "source": source}
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        if platform is None and line.startswith("platform ="):
            platform = line.split("=", 1)[1].strip().strip('"')
        if line == header:
            in_plan = True
            seen_table = True
            continue
        if in_plan and line.startswith("["):
            in_plan = False
        if not in_plan:
            continue
        if line.startswith("derived"):
            plan["derived"] = line.split("=", 1)[1].strip().strip('"')
        elif line.startswith("resolver"):
            plan["resolver"] = line.split("=", 1)[1].strip().strip('"')
        elif line.startswith("sched_task_key"):
            plan["sched_task_key"] = line.split("=", 1)[1].strip().strip('"')
        elif line.startswith("throttle_floor"):
            # phase-575 W5 -- the priority a port's budget server lowers a
            # throttled sched task to; a scalar, never a band a pin is judged by.
            plan["throttle_floor"] = int(line.split("=", 1)[1].split("#", 1)[0].strip())
        elif line.startswith("direction"):
            plan["direction"] = line.split("=", 1)[1].strip().strip('"')
        elif line.startswith("range"):
            m = PAIR_RE.search(line)
            plan["range"] = (int(m.group(1)), int(m.group(2)))
        elif line.startswith("reserved."):
            name = line.split("=", 1)[0].strip().split(".", 1)[1]
            m = PAIR_RE.search(line)
            if m is None:
                plan.setdefault("empty_bands", []).append(name)
                continue
            plan["reserved"][name] = (int(m.group(1)), int(m.group(2)))
        elif line.startswith("pool."):
            name = line.split("=", 1)[0].strip().split(".", 1)[1]
            m = PAIR_RE.search(line)
            plan["pool"][name] = (int(m.group(1)), int(m.group(2)))
    if not seen_table:
        return None
    return plan, platform


# Both in-tree homes of `nros-platform.toml`, in `PlatformsTree::
# default_search_path` order. Platform descriptors live beside their package
# (`packages/platform/nros-platform-<x>/`) since phase-400 W1; `config/` keeps
# `bare-metal` and `generic`, which name no package to sit beside because
# neither is a port.
#
# issue 1220 — this globbed `config/` alone, which was every platform when
# phase-375 W8 wrote it and three of eight by the time it was measured. It kept
# working only because the one platform that states a plan, `freertos`, had left
# a stub behind in `config/` holding nothing but the plan — a file
# `PlatformsTree` never read, because `packages/platform` is searched first and
# the merge is `or_insert`. Reading one root is how a descriptor and its facts
# come to live in different trees.
PLATFORM_ROOTS = ("packages/platform", "config")


def load_platform_plans():
    """sched_task_key -> plan, from every `nros-platform.toml` in the tree.

    phase-375 W8 — a priority plan is a PLATFORM fact (`range = [1, 7]` is
    FreeRTOS's `configMAX_PRIORITIES`), and stating it on boards meant two
    boards of one platform held byte-identical copies. Worse than untidy:
    [`load_plans`] keys by platform, so the later board silently won and a
    divergence would have been invisible.
    """
    plans = {}
    # Roots in search-path order, sorted WITHIN a root, and `setdefault` so the
    # FIRST root wins — the same precedence `PlatformsTree::load_search_path`
    # gets from `or_insert`. Two roots and a plain `plans[key] = plan` would
    # have made the LAST file win, i.e. the opposite of what the loader does,
    # and with one plan in the tree nothing would have said so.
    for root in PLATFORM_ROOTS:
        for desc in sorted(tracked(ROOT / root, name="nros-platform.toml")):
            text = desc.read_text(encoding="utf-8")
            got = _parse_plan_block(text, "[priority_plan]", desc.relative_to(ROOT))
            if got is None:
                continue
            plan, _ = got
            key = plan.pop("sched_task_key", None)
            if key:
                plans.setdefault(key, plan)
    return plans


def load_plans():
    """platform -> plan: the platform's, overridden by a board that states one."""
    plans = load_platform_plans()
    for desc in sorted(tracked(ROOT / "packages/boards", name="nros-board.toml")):
        text = desc.read_text(encoding="utf-8")
        # ONE parser, shared with `load_platform_plans`. This loop carried its
        # own copy until phase-375 W8 — in the module whose docstring says the
        # two consumers "had a table each for about an hour, which is the second
        # spelling this codebase keeps paying for".
        got = _parse_plan_block(
            text, "[board.priority_plan]", desc.relative_to(ROOT)
        )
        if got is None:
            continue
        plan, platform = got
        # The key a `[tasks.<name>.<key>]` pin is written under. Usually the
        # board's own `platform`, but not always: both ThreadX boards are
        # `threadx-linux` / `threadx-riscv64` while bringups write
        # `[tasks.*.threadx]`. FreeRTOS and NuttX matched by coincidence, which
        # is not a thing to build on — so the plan states it.
        key = plan.pop("sched_task_key", None) or platform
        if not key:
            continue
        prev = plans.get(key)
        if prev is not None and (prev["reserved"], prev["pool"],
                                 prev.get("direction")) != (plan["reserved"],
                                                            plan["pool"],
                                                            plan.get("direction")):
            raise SystemExit(
                f"two boards claim sched_task_key {key!r} with DIFFERENT plans:\n"
                f"  {prev['source']}\n  {plan['source']}\n"
                "One sched task key is one address space; if these ports really "
                "differ, they need different keys.")
        plans[key] = plan
    return plans



ABOVE_RE = re.compile(r'^above\s*=\s*"([A-Za-z0-9_]+)"')


def scan_pins():
    """-> [(path, sched_task, platform, priority, above)] over every system.toml.

    `above` is the band this sched_task DELIBERATELY outranks, declared on the sched_task
    (RFC-0079 §6) and inherited by each of its per-platform pins:

        [tasks.safety]
        above = "transport"      # states the choice once, for every port

    It sits on the sched_task rather than the platform table because it is a
    statement about the SYSTEM, not about one kernel's numbering — the same
    reason the timing contract lives there.
    """
    pins = []
    for f in sorted(tracked(ROOT / "examples", name="system.toml")):
        sched_task = plat = None
        above = {}
        for raw in system_toml.text(f).splitlines():
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            m = SCHED_TASK_PLAT_RE.match(line)
            if m:
                sched_task, plat = m.group(1), m.group(2)
                continue
            m = SCHED_TASK_RE.match(line)
            if m:
                sched_task, plat = m.group(1), None
                continue
            if line.startswith("["):
                sched_task = plat = None
                continue
            m = ABOVE_RE.match(line)
            if m and sched_task and plat is None:
                above[sched_task] = m.group(1)
                continue
            m = PRIO_RE.match(line)
            if m and sched_task and plat:
                pins.append((f.relative_to(ROOT), sched_task, plat,
                             int(m.group(1)), above.get(sched_task)))
    return pins


# ---------------------------------------------------------------------------
# Derived bands (RFC-0079 §4.1) — Zephyr
# ---------------------------------------------------------------------------
#
# Every other port's reserved band is a LITERAL read off the port: FreeRTOS 4,
# NuttX 100, ThreadX 14. Zephyr's is computed, per image, from Kconfig — so a
# literal in the descriptor would be true for one build and quietly wrong for
# the next, which is the shape RFC-0079 exists to eliminate one level up
# (issue 0766).
#
# The chain, each link with the file it comes from:
#
#   CONFIG_NROS_ZENOH_{READ,LEASE}_PRIORITY   zephyr/cmake/nros_rmw_zenoh.cmake
#     -> ZPICO_{READ,LEASE}_TASK_PRIORITY     zpico.c (band 0..31)
#     -> POSIX priority                       zpico_posix_set_priority():
#                                             lo + (span*n*2 + 31)/62,
#                                             lo = 0, hi = NUM_PREEMPT - 1
#     -> k_thread priority                    zephyr/lib/posix/options/pthread.c
#                                             POSIX_TO_ZEPHYR_PRIORITY, SCHED_RR:
#                                             NUM_PREEMPT - prio - 1
#
# Sched tasks are RAW k_thread priorities, so the band has to end in k_thread units
# for `reserved.transport` to mean anything against them.

ZPICO_BAND_MAX = 31


def _dotconfig_ints(path):
    """`CONFIG_x=<int>` pairs out of a Zephyr `.config`."""
    out = {}
    for raw in pathlib_Path(path).read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        v = v.strip()
        if v.lstrip("-").isdigit():
            out[k.strip()] = int(v)
    return out



# ---------------------------------------------------------------------------
# Is an image's band EVIDENCE about this tree?  (tier 2, 2026-09-10)
# ---------------------------------------------------------------------------
#
# A `.config` records what Kconfig resolved WHEN THE IMAGE WAS CONFIGURED. If a
# nano-ros default has moved since, the band it resolves is the old tree's, and
# judging it is judging a museum. Measured: tier 2 failed nine runs running on
# six `build-c-*-zenoh` dirs configured 2026-08-27/29 — before issue 0852 moved
# `NROS_ZENOH_{READ,LEASE}_PRIORITY`'s default from 16 (the 0-31 band) to 200
# (the 0-255 band). 16 on the new band is k_thread 14, the least urgent
# preemptive priority, so `pool.app` resolved to [15, 14] — EMPTY — and the
# gate's own remedy ("move it into pool.app") had no answer. The pins were
# never wrong; the images were.
#
# CONTENT, not mtime, and that choice is measured too. Kconfiglib rewrites
# `.config` only when its content changes, so an image rebuilt after a default
# change that does not touch it keeps its OLD mtime, and an mtime test would
# call it stale forever. A commit-time test on `zephyr/Kconfig` is coarser
# still: it stales every image on ANY edit to that file, and its last commit
# (phase-412 W3b) added an unrelated QoS-depth symbol.
#
# The rule: a band input nano-ros AUTHORS a default for, whose `.config` value
# differs from the CURRENT default, and which no conf the image was configured
# with sets, can only have come from an older default.

KCONFIG = ROOT / "zephyr" / "Kconfig"

# The band inputs nano-ros authors a default for. `CONFIG_NUM_PREEMPT_PRIORITIES`
# and the two scheduling gates belong to Zephyr and the board, not to us. One
# since RFC-0110 D2: zenoh-pico 1.10 runs the lease on its executor (read) task,
# so `CONFIG_NROS_ZENOH_LEASE_PRIORITY` is gone.
BAND_DEFAULTED = ("CONFIG_NROS_ZENOH_READ_PRIORITY",)

_KCONFIG_ENTRY = re.compile(
    r"^(config|menuconfig|choice|endchoice|menu|endmenu|if|endif|"
    r"source|rsource|osource|orsource|comment|mainmenu)\b")
_KCONFIG_DEFAULT = re.compile(r"^\s+default\s+(\S+)(\s+if\s+.+)?\s*$")
_KCONFIG_HELP = re.compile(r"^\s+(help|---help---)\s*$")


def kconfig_default(symbol, kconfig=None):
    """The unconditional integer default Kconfig gives `symbol`, or None.

    `symbol` as the .config spells it (`CONFIG_` prefix). None when the entry is
    absent, has a CONDITIONAL default (`default X if Y`), has more than one, or
    has a non-integer one — the cases where "the default" is not a single fact,
    so no caller may compare a value against it. Help text is not parsed for
    attributes, which is Kconfig's own rule: `help` ends the attribute list.
    """
    name = symbol[len("CONFIG_"):] if symbol.startswith("CONFIG_") else symbol
    try:
        lines = Path(kconfig or KCONFIG).read_text(encoding="utf-8").splitlines()
    except OSError:
        return None
    inside = in_help = False
    defaults = []
    for line in lines:
        if _KCONFIG_ENTRY.match(line):
            if inside:
                break
            inside = re.match(rf"^config\s+{re.escape(name)}\s*$", line) is not None
            in_help = False
            continue
        if not inside or in_help:
            continue
        if _KCONFIG_HELP.match(line):
            in_help = True
            continue
        m = _KCONFIG_DEFAULT.match(line)
        if m:
            defaults.append((m.group(1), m.group(2)))
    if len(defaults) != 1 or defaults[0][1]:
        return None
    value = defaults[0][0]
    return int(value) if value.lstrip("-").isdigit() else None


def _image_confs(dotconfig):
    """The conf files the image at `<build>/zephyr/.config` was configured with.

    From the build's `CMakeCache.txt` — `CONF_FILE`, `EXTRA_CONF_FILE`,
    `OVERLAY_CONFIG`, relative entries against `APPLICATION_SOURCE_DIR` — plus
    the app's `boards/*.conf`, which may or may not merge and are counted as
    possibly-setting so they can only SUPPRESS a stale verdict, never cause one.
    None when there is no cache: "unknown", which no caller may read as "no conf
    sets it".
    """
    cache = Path(dotconfig).parent.parent / "CMakeCache.txt"
    try:
        text = cache.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return None
    vals = {}
    for line in text.splitlines():
        m = re.match(r"^([A-Za-z_]+):[A-Z]+=(.*)$", line)
        if m:
            vals[m.group(1)] = m.group(2)
    base = Path(vals.get("APPLICATION_SOURCE_DIR", ""))
    out = []
    for key in ("CONF_FILE", "EXTRA_CONF_FILE", "OVERLAY_CONFIG"):
        for part in re.split(r"[;\s]+", vals.get(key, "")):
            if part:
                p = Path(part)
                out.append(p if p.is_absolute() else base / p)
    if base.is_dir():
        out += sorted((base / "boards").glob("*.conf"))
    return out


def _conf_sets(conf, key):
    try:
        text = Path(conf).read_text(encoding="utf-8", errors="replace")
    except OSError:
        return False
    return re.search(rf"^\s*{re.escape(key)}=", text, re.M) is not None


def stale_band_reasons(dotconfig, kconfig=None):
    """Why this image's band is NOT evidence about the current tree; [] if it is.

    Conservative in exactly one direction: every "cannot tell" — no single
    default, no cache to read — answers "not stale" and leaves the image to be
    judged as before. It can suppress a verdict only with a positive reason.
    """
    cfg = _dotconfig_ints(dotconfig)
    confs = None
    reasons = []
    # phase-484 W5b (RFC-0103 D2a) moved every registry knob, these among
    # them, out of the conf fragment: an image's `[image.<id>] env` row (or a
    # `-DNROS_OVERRIDE_<ID>`) is rendered as a `default` in this per-build
    # file, sourced ahead of the module's own definition so it wins. Read
    # against the module default alone, `derived_bringup`'s stated
    # `NROS_ZENOH_READ_PRIORITY = "100"` read as a museum image and stopped the
    # tier-1 nightly in the build (phase-466, run 38213993313).
    per_build = Path(dotconfig).parent.parent / "nros" / "Kconfig.from-system-toml"
    for key in BAND_DEFAULTED:
        have = cfg.get(key)
        if have is None:
            continue
        stated = kconfig_default(key, per_build) if per_build.is_file() else None
        want = stated if stated is not None else kconfig_default(key, kconfig)
        if want is None or have == want:
            continue
        if stated is not None:
            reasons.append(
                f"{key}={have}, but {per_build} now states {stated} for this "
                f"image (its system.toml, rendered on every configure) — the "
                f".config predates that configure")
            continue
        if confs is None:
            confs = _image_confs(dotconfig)
            if confs is None:
                return []
        if any(_conf_sets(c, key) for c in confs):
            continue
        reasons.append(
            f"{key}={have}, but zephyr/Kconfig now defaults it to {want} and no "
            f"conf this image was configured with sets it — the image predates "
            f"the default change")
    return reasons

NROS_PLATFORM_PRIORITY_MAX = 255


def zpico_band_to_posix(band, num_preempt):
    """The band -> POSIX half, mirroring `nros_zephyr_native_priority`.

    issue 0852 — this used to mirror `zpico_posix_set_priority`, a 0-31 map
    that wrote into a `pthread_attr_t` NOTHING ON ZEPHYR EVER READ. So this
    gate certified a band no image ever had, while `realtime-c`'s `system.toml`
    authored sched_task values against that fiction and the declared ordering was in
    fact inverted. A static gate that models dead code cannot see the bug it
    exists to catch; that function is now deleted and this mirrors the live one
    (`nros-platform-zephyr/src/platform.c:nros_zephyr_native_priority`):

        want = lo + band * (hi - lo) // NROS_PLATFORM_PRIORITY_MAX

    truncating, and clamped to [lo, hi] — the platform ABI's 0-255 band, not a
    private 0-31 one.
    """
    lo, hi = 0, num_preempt - 1
    if hi < lo:
        return None
    n = min(max(band, 0), NROS_PLATFORM_PRIORITY_MAX)
    want = lo + (n * (hi - lo)) // NROS_PLATFORM_PRIORITY_MAX
    return min(max(want, lo), hi)


def posix_rr_to_kthread(posix_prio, num_preempt):
    """`POSIX_TO_ZEPHYR_PRIORITY(prio, SCHED_RR)` — pthread.c:25."""
    return num_preempt - posix_prio - 1


def resolve_zephyr_plan(dotconfig):
    """Resolve a Zephyr `[board.priority_plan]` against ONE image's `.config`.

    Returns the same shape a static plan has, plus `derived_from` so a reader
    can see which image produced it, or an `unapplied` note when the image's
    Kconfig means the priority is never set at all — in which case the
    transport INHERITS its creator and the band is not a choice, the way NuttX
    read before issue 0736.

    phase-459 W4 (issue 1427) - this formula now has a SECOND implementation,
    in Rust: `packages/core/nros-orchestration-ir/src/priority_plan.rs`
    (`zephyr_plan` / `PriorityPlan::from_zephyr_dotconfig`), because the
    realizer allocates a derived sched_task out of `pool.app` and cannot shell out to
    a script from inside a proc-macro. That is two implementations of ONE
    formula, and the split is only safe while one of them is a TEST of the
    other: this module stays the CHECKER. `check-sched-task-priority-plan-image.py`
    judges a BUILT image - which a unit test cannot see - and its `--selftest`
    pins the same measured triple the Rust test asserts (15 preemptive
    priorities, the two zenoh defaults: transport [0, 4], pool [5, 14]).
    """
    cfg = _dotconfig_ints(dotconfig)
    has = lambda k: _dotconfig_has(dotconfig, k)
    num_preempt = cfg.get("CONFIG_NUM_PREEMPT_PRIORITIES")
    num_coop = cfg.get("CONFIG_NUM_COOP_PRIORITIES", 0)
    if num_preempt is None:
        return {"error": "CONFIG_NUM_PREEMPT_PRIORITIES absent — not a Zephyr .config?"}

    # Both gates must be on, or `nros_zephyr_native_priority` returns -1 and
    # the tasks inherit their creator (platform.c + issue 0766).
    if not (has("CONFIG_POSIX_PRIORITY_SCHEDULING") and has("CONFIG_PREEMPT_ENABLED")):
        return {
            "unapplied": "CONFIG_POSIX_PRIORITY_SCHEDULING and/or "
                         "CONFIG_PREEMPT_ENABLED is off — the transport priority "
                         "is NOT applied in this image; the tasks inherit their "
                         "creator and no band can be reserved",
            "derived_from": str(dotconfig),
        }

    bands = {}
    for name, key in (("read", "CONFIG_NROS_ZENOH_READ_PRIORITY"),):
        # Absent from the .config means the default applies. Read it from the
        # one place it is written: this was a literal `200` restating
        # zephyr/Kconfig, updated BY HAND from 16 when issue 0852 moved the
        # default — a second copy of the fact whose first copy going stale is
        # what tier 2 tripped over.
        band = cfg.get(key)
        if band is None:
            band = kconfig_default(key)
            if band is None:
                return {"error": f"cannot read {key}'s default from zephyr/Kconfig"}
        posix = zpico_band_to_posix(band, num_preempt)
        bands[name] = {"band": band, "posix": posix,
                       "kthread": posix_rr_to_kthread(posix, num_preempt)}

    ks = sorted(b["kthread"] for b in bands.values())
    return {
        "direction": "smaller-is-urgent",
        # Zephyr's usable k_thread range: negatives are cooperative.
        "range": (-num_coop, num_preempt - 1),
        "reserved": {"transport": (ks[0], ks[-1])},
        # Sched tasks allocate strictly LESS urgent than the transport — numerically
        # larger here.
        "pool": {"app": (ks[-1] + 1, num_preempt - 1)},
        "detail": bands,
        "derived_from": str(dotconfig),
        "source": "derived from Kconfig (RFC-0079 §4.1)",
    }


def _dotconfig_has(path, key):
    """True when `<key>=y` is set."""
    for raw in pathlib_Path(path).read_text(encoding="utf-8").splitlines():
        if raw.strip() == f"{key}=y":
            return True
    return False


from pathlib import Path as pathlib_Path  # noqa: E402  (used above)
