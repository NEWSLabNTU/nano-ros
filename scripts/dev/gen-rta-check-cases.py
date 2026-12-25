#!/usr/bin/env python3
"""Generate the cases of nros-orchestration-ir's rta_check differential test.

Writes rlm's `rta-check` case format (rlm `proofs/docs/rta-check-format.md`,
versions 1 to 4), one case per line, to stdout. Each claim's numbers are the
response-time analysis's own fixed points for that task, then perturbed or
left as found, so the cases reach every answer: bounded, not shown, and each
reason a premise can fail. The Lean checker is the oracle; nothing here
decides an answer.

    scripts/dev/gen-rta-check-cases.py > \\
        packages/core/nros-orchestration-ir/tests/data/rta_check/cases.jsonl

The answers are made by rlm's `lake exe rta-check` (see the README beside the
cases). The seed is fixed, so the output is the same on every run.
"""

import json
import random
import sys

SEED = 7633
CASES = 600
# Format 2 cases (rlm #123: a pass's tail charged to the jobs before it). They
# follow the format 1 cases from a seed of their own, so those stay as they were.
TAIL_SEED = 7674
TAIL_CASES = 200
# Format 3 cases (rlm #124: lock facts, judged under a ceiling protocol or
# priority inheritance). A seed of their own again, after the format 2 cases.
LOCK_SEED = 7724
LOCK_CASES = 200
# Format 4 cases (rlm #129: each task's own tail, and `R` to the end of the
# tail or of the callback). A seed of their own, after the format 3 cases.
OWN_SEED = 7729
OWN_CASES = 200
# Format 5 cases (ros-contract v0.3.70: each task's releases proved or not).
# Format 4 cases from a seed of their own, after the format 4 ones, each task
# stating its releases `proved`, `unproved` or nothing.
REL_SEED = 7803
REL_CASES = 200
CAP = 2000  # a busy period longer than this is not followed to its end


def eta(t, j, d):
    return (d + j + t - 1) // t


class Core:
    def __init__(self, tasks, lock_facts=()):
        self.t = tasks
        self.n = len(tasks)
        self.locks = list(lock_facts)
        self.inherit = any(lk["protocol"] == "inherit" for lk in self.locks)

    def critical(self, m, level):
        return max(
            [
                tk.get("section") or 0
                for lk in self.locks
                if lk["ceiling"] <= level
                for tk in lk["takers"]
                if tk["task"] == m
            ],
            default=0,
        )

    def behind_task(self, i, m):
        ti, tm = self.t[i], self.t[m]
        return ti["level"] < tm["level"] or (ti["level"] == tm["level"] and ti["rank"] < tm["rank"])

    def share(self, i, m):
        if self.t[m]["threshold"] <= self.t[i]["level"]:
            return self.t[m]["cost"]
        return self.critical(m, self.t[i]["level"])

    def demand(self, m, d):
        t = self.t[m]
        return eta(t["period"], t["jitter"], d) * t["cost"]

    def before(self, i, m):
        ti, tm = self.t[i], self.t[m]
        return m != i and (
            tm["level"] < ti["level"] or (tm["level"] == ti["level"] and tm["rank"] <= ti["rank"])
        )

    def competes(self, i, m):
        return m == i or self.before(i, m)

    def preempts(self, i, m):
        return m != i and self.t[m]["level"] < self.t[i]["threshold"]

    def pass_count_min(self, i, L):
        out = []
        ti = self.t[i]
        for m in range(self.n):
            tm = self.t[m]
            if tm["level"] == ti["level"] and ti["rank"] < tm["rank"]:
                comp = sum(
                    eta(self.t[p]["period"], self.t[p]["jitter"], L)
                    for p in range(self.n)
                    if self.competes(i, p)
                )
                same = sum(
                    eta(self.t[p]["period"], self.t[p]["jitter"], L)
                    for p in range(self.n)
                    if self.competes(i, p) and self.t[p]["level"] == ti["level"]
                )
                out.append(min((1 + comp) * tm["cost"], (1 + 2 * same) * tm["cost"]))
            else:
                out.append(0)
        return out

    def blocking(self, i):
        ti = self.t[i]
        b = 0
        for tm in self.t:
            if tm["threshold"] <= ti["level"] and (
                ti["level"] < tm["level"]
                or (ti["level"] == tm["level"] and ti["rank"] < tm["rank"])
            ):
                b = max(b, tm["cost"])
        for m in range(self.n):
            if ti["level"] < self.t[m]["threshold"] and self.behind_task(i, m):
                b = max(b, self.critical(m, ti["level"]))
        if self.inherit:
            b = max(b, sum(self.share(i, m) for m in range(self.n) if self.behind_task(i, m)))
        return b

    def solve(self, i, counted, short=0, finish=None):
        """The fixed points for task i: (blocking, length, starts, ends), or
        None when the busy period runs past CAP. `counted` says whether the
        task's level charges the pass count; `short` charges that much less
        of it, so the numbers fall just short of what the check asks. `finish`,
        when given, is the service the finish asks for in place of the cost."""
        t = self.t[i]
        p = t["cost"] if finish is None else finish
        B = self.blocking(i)
        L = max(1, B + t["cost"])
        for _ in range(CAP):
            X = max(0, sum(self.pass_count_min(i, L)) - short) if counted else 0
            nxt = B + X + sum(self.demand(m, L) for m in range(self.n) if self.competes(i, m))
            nxt = max(nxt, 1)
            if nxt == L:
                break
            if nxt > CAP:
                return None
            L = nxt
        else:
            return None
        X = max(0, sum(self.pass_count_min(i, L)) - short) if counted else 0
        starts, ends = [], []
        for q in range(eta(t["period"], t["jitter"], L)):
            s = B + X + q * t["cost"]
            for _ in range(CAP):
                nxt = B + X + q * t["cost"] + sum(
                    self.demand(m, s + 1) for m in range(self.n) if self.before(i, m)
                )
                if nxt == s:
                    break
                if nxt > CAP:
                    return None
                s = nxt
            f = s + p
            for _ in range(CAP):
                nxt = s + p + sum(
                    max(0, self.demand(m, f) - self.demand(m, s + 1))
                    for m in range(self.n)
                    if self.preempts(i, m)
                )
                if nxt == f:
                    break
                if nxt > CAP:
                    return None
                f = nxt
            starts.append(s)
            ends.append(f)
        return B, L, starts, ends


def least_bound(t, ends, origin):
    r = 0
    for q, f in enumerate(ends):
        qt = q * t["period"]
        if origin == "nominal":
            r = max(r, f + t["jitter"] - qt)
        else:
            r = max(r, f - max(0, qt - t["jitter"]))
    return max(r, 0)


def shares(tasks, i):
    return any(m != i and tasks[m]["level"] == tasks[i]["level"] for m in range(len(tasks)))


def none_on(tasks, key, level):
    return all(
        tasks[m]["level"] != level or tasks[m].get(key) is False or not shares(tasks, m)
        for m in range(len(tasks))
    )


def calm(tasks, slot, level):
    slots = slot if slot is not None else list(range(len(tasks)))
    shared = any(
        p != q
        and tasks[p]["level"] == level
        and tasks[q]["level"] == level
        and slots[p] == slots[q]
        for p in range(len(tasks))
        for q in range(len(tasks))
    )
    return none_on(tasks, "waits", level) and not shared


def gen_locks(rng, tasks):
    """One or two locks over the tasks, with their protocol, ceiling and
    sections, and `nested`. Most are judged; some break one premise of
    `locksJudged` each (a plain lock, a section not stated, a ceiling below a
    taker, nested or unstated nesting)."""
    n = len(tasks)
    out = []
    for _ in range(rng.choice([1, 1, 2])):
        takers = rng.sample(range(n), rng.randint(1, n))
        protocol = rng.choices(["ceiling", "inherit", "plain"], weights=[5, 4, 1])[0]
        ceiling = min(tasks[m]["level"] for m in takers)
        if rng.random() < 0.08:
            ceiling += 1
        entries = []
        for m in sorted(takers):
            sec = rng.choice([0, 1, 1, 2, 3, 5])
            entries.append({"task": m, "section": None if rng.random() < 0.04 else sec})
        rng.shuffle(entries)
        out.append({"protocol": protocol, "ceiling": ceiling, "takers": entries})
    nested = rng.choices([False, None, True], weights=[16, 1, 1])[0]
    return out, nested


def gen_case(rng, k, tail_case=False, lock_case=False, own_case=False):
    n = rng.randint(1, 5)
    tasks = []
    for _ in range(n):
        level = rng.randint(0, 2)
        tasks.append(
            {
                "level": level,
                "rank": rng.randint(0, 3),
                "threshold": rng.randint(0, level),
                "cost": rng.randint(1, 4),
                "period": rng.choice([5, 8, 10, 12, 16, 20, 25, 40]),
                "jitter": rng.choice([0, 0, 0, 1, 2, 3]),
                "budgeted": False,
                "suspends": False,
                "waits": rng.random() < 0.15,
                "bursts": rng.random() < 0.15,
            }
        )
    slot = list(range(n))
    locks, tail = False, False
    roll = rng.random()
    if roll < 0.05:
        slot = None
    elif roll < 0.10 and n >= 2:
        # Two tasks of one queue: valid when they share a level and a rank.
        p, q = rng.sample(range(n), 2)
        slot[q] = slot[p]
        if rng.random() < 0.6:
            tasks[q]["level"] = tasks[p]["level"]
            tasks[q]["rank"] = tasks[p]["rank"]
            tasks[q]["threshold"] = tasks[p]["threshold"]
    elif roll < 0.13:
        locks = rng.choice([None, True])
    elif roll < 0.16:
        tail = rng.choice([None, True])
    elif roll < 0.19:
        m = rng.randrange(n)
        key = rng.choice(["budgeted", "suspends", "waits", "bursts"])
        tasks[m][key] = None
    elif roll < 0.21:
        m = rng.randrange(n)
        tasks[m]["period"] = 0
    elif roll < 0.23:
        m = rng.randrange(n)
        tasks[m]["threshold"] = tasks[m]["level"] + 1
    tail_cost = None
    solve_tasks = tasks
    if tail_case:
        # A stated tail with each level's cost. The numbers are solved over the
        # charged costs (each task's cost plus its level's tail), except where
        # the roll solves them over the plain costs, so the charge can break a
        # bound. Some levels are unlisted (cost 0), some tasks hold a level
        # above their own on a charged level (refused), some tails are not
        # stated as present (the costs are then not read).
        tail = rng.choices([True, None, False], weights=[8, 1, 1])[0]
        levels = sorted({t["level"] for t in tasks} | {rng.randint(0, 2)})
        tail_cost = [
            {"level": lv, "cost": rng.choice([0, 1, 1, 2, 3])}
            for lv in levels
            if rng.random() < 0.8
        ]
        rng.shuffle(tail_cost)
        tc = {e["level"]: e["cost"] for e in tail_cost}
        if rng.random() < 0.6:
            # Thresholds at their levels, as a charged level needs.
            for t in tasks:
                t["threshold"] = t["level"]
        if rng.random() < 0.8:
            solve_tasks = [dict(t, cost=t["cost"] + tc.get(t["level"], 0)) for t in tasks]
    task_tail, r_ends = None, None
    if own_case:
        # Each task's own tail, and where `R` ends. The numbers are solved over
        # the charged costs (each task's cost plus its own tail), with the
        # claimed job's finish at its callback's cost where `R` ends there;
        # sometimes over the plain costs, so the charge can break a bound.
        tail = rng.choices([True, None, False], weights=[8, 1, 1])[0]
        r_ends = rng.choice(["tail", "callback"])
        task_tail = [
            {"task": m, "cost": rng.choice([0, 1, 1, 2, 3])}
            for m in range(n)
            if rng.random() < 0.8
        ]
        rng.shuffle(task_tail)
        tt = {e["task"]: e["cost"] for e in task_tail}
        if rng.random() < 0.6:
            for t in tasks:
                t["threshold"] = t["level"]
        if rng.random() < 0.8:
            solve_tasks = [dict(t, cost=t["cost"] + tt.get(m, 0)) for m, t in enumerate(tasks)]
    lock_facts, nested, tail_lock = None, None, None
    if own_case and rng.random() < 0.4:
        # The tails run under the executor's lock: a ceiling lock at the most
        # urgent level, every tailed task a taker with its longest hold as its
        # section. Held whole the section must cover the callback and the
        # tail; per piece with a handoff it is the hold work and one piece.
        # Some holds or handoffs go unstated, some sections fall short.
        hold = rng.choices(["whole_tail", "per_piece", None], weights=[5, 5, 1])[0]
        handoff = rng.choices([True, False, None], weights=[5, 3, 1])[0]
        ceiling = min(t["level"] for t in tasks)
        takers = []
        for m, t in enumerate(tasks):
            if tt.get(m, 0) == 0 and rng.random() < 0.7:
                continue
            whole = t["cost"] + tt.get(m, 0)
            sec = whole if rng.random() < 0.7 else rng.randint(0, whole)
            takers.append({"task": m, "section": sec})
        if not takers:
            takers.append({"task": 0, "section": tasks[0]["cost"] + tt.get(0, 0)})
        rng.shuffle(takers)
        lock_facts = [{"protocol": "ceiling", "ceiling": ceiling, "takers": takers}]
        nested = False
        locks = True
        tail_lock = {"lock": 0}
        if hold is not None:
            tail_lock["hold"] = hold
        if handoff is not None:
            tail_lock["handoff"] = handoff
    if lock_case:
        # Shared locks, stated. Mostly `locks: true` with every premise of
        # `locksJudged` met; sometimes `locks` is false or unstated with the
        # facts beside it (a section is still charged where `locks` is false).
        lock_facts, nested = gen_locks(rng, tasks)
        locks = rng.choices([True, False, None], weights=[16, 3, 1])[0]
        if rng.random() < 0.3:
            # Thresholds at their levels, so sections are what blocks.
            for t in tasks:
                t["threshold"] = t["level"]
    origin = rng.choice(["nominal", "actual"])
    mode = "answerAll" if rng.random() < 0.4 else "answer"
    ok_core = all(t["period"] > 0 and t["threshold"] <= t["level"] for t in tasks)
    core = Core(solve_tasks, lock_facts or ()) if ok_core else None
    claimed = list(range(n)) if mode == "answerAll" else rng.sample(range(n), rng.randint(1, n))
    claims = []
    for i in claimed:
        lvl = tasks[i]["level"]
        if mode == "answer" or none_on(tasks, "bursts", lvl):
            counted = not (none_on(tasks, "bursts", lvl) and calm(tasks, slot, lvl))
        else:
            counted = not calm(tasks, slot, lvl)
        # Some claims charge one unit less of the pass count than the check
        # asks: the check must catch a count that is too small.
        short = 1 if counted and rng.random() < 0.3 else 0
        finish = tasks[i]["cost"] if own_case and r_ends == "callback" else None
        sol = core.solve(i, counted, short, finish) if core else None
        if sol is None:
            B, L = rng.randint(0, 4), rng.randint(1, 30)
            starts = sorted(rng.randint(0, L) for _ in range(rng.randint(0, 3)))
            ends = [s + rng.randint(0, 5) for s in starts]
        else:
            B, L, starts, ends = sol
        claim_origin = "nominal" if mode == "answerAll" and not none_on(tasks, "bursts", lvl) else origin
        R = least_bound(tasks[i], ends, claim_origin)
        p = rng.random()
        if p < 0.15:
            R = max(0, R - 1)
        elif p < 0.22 and starts:
            j = rng.randrange(len(starts))
            starts[j] = max(0, starts[j] - 1)
        elif p < 0.28 and starts:
            starts.pop()
            ends.pop()
        elif p < 0.33:
            B = max(0, B - 1)
        elif p < 0.38:
            L = max(0, L - 1)
        elif p < 0.40 and tasks[i]["bursts"] is not False and R < tasks[i]["period"]:
            # A burst's bound at its period: not below it, as a burst asks.
            R = tasks[i]["period"]
        elif p < 0.45:
            # Larger numbers than needed, with a larger bound.
            B, L, R = B + 1, L + 3, R + 3
            starts = [s + 1 for s in starts]
            ends = [f + 1 for f in ends]
        claims.append(
            {"task": i, "R": R, "found": {"blocking": B, "length": L, "starts": starts, "ends": ends}}
        )
    rng.shuffle(claims)
    facts = {
        "tasks": tasks,
        "locks": locks,
        "tail": tail,
        "slot": slot,
    }
    if tail_cost is not None:
        facts["tail_cost"] = tail_cost
    if lock_facts is not None:
        facts["lock_facts"] = lock_facts
        if nested is not None:
            facts["nested"] = nested
    if task_tail is not None:
        facts["tail_cost"] = task_tail
    if tail_lock is not None:
        facts["tail_lock"] = tail_lock
    case = {
        "format": 4 if own_case else 3 if lock_case else 2 if tail_case else 1,
        "id": f"gen-{k:04d}",
        "producer": {"name": "nano-ros gen-rta-check-cases.py", "version": "1"},
        "facts": facts,
        "origin": origin,
        "check": mode,
        "claims": claims,
    }
    if r_ends is not None:
        case["r_ends"] = r_ends
    return case


def main():
    rng = random.Random(SEED)
    for k in range(CASES):
        sys.stdout.write(json.dumps(gen_case(rng, k), separators=(",", ":")) + "\n")
    rng = random.Random(TAIL_SEED)
    for k in range(CASES, CASES + TAIL_CASES):
        sys.stdout.write(json.dumps(gen_case(rng, k, True), separators=(",", ":")) + "\n")
    rng = random.Random(LOCK_SEED)
    base = CASES + TAIL_CASES
    for k in range(base, base + LOCK_CASES):
        sys.stdout.write(
            json.dumps(gen_case(rng, k, lock_case=True), separators=(",", ":")) + "\n"
        )
    rng = random.Random(OWN_SEED)
    base += LOCK_CASES
    for k in range(base, base + OWN_CASES):
        sys.stdout.write(
            json.dumps(gen_case(rng, k, own_case=True), separators=(",", ":")) + "\n"
        )
    rng = random.Random(REL_SEED)
    base += OWN_CASES
    for k in range(base, base + REL_CASES):
        case = gen_case(rng, k, own_case=True)
        case["format"] = 5
        for t in case["facts"]["tasks"]:
            roll = rng.random()
            if roll < 0.25:
                t["releases"] = "unproved"
            elif roll < 0.5:
                t["releases"] = "proved"
        sys.stdout.write(json.dumps(case, separators=(",", ":")) + "\n")


if __name__ == "__main__":
    main()
