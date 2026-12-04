# shellcheck shell=bash
# The ONE shell spelling of a deadline on a process (issues 1723, 1741).
#
#   . scripts/lib/deadline.sh
#   "${NROS_DEADLINE[@]}" 30 ros2 service call /add_two_ints ...
#   "${NROS_DEADLINE[@]}" 15 ./build/zephyr/zephyr.exe
#
# An ARRAY, not a function, so it composes with `exec`, `setsid`, `env` and a
# `run_bg` wrapper, which all need an executable rather than a shell function.
#
# Why not a bare `timeout N <cmd>`: `timeout` sends ONE SIGTERM and, without
# `--kill-after`, waits as long as its child does. A child that HANDLES SIGTERM
# is not bounded at all, and two kinds we run do:
#
#   * a ROS 2 CLI — rclpy installs a SIGTERM handler once `rclpy.init()`
#     returns, and over rmw_zenoh_cpp (Humble 0.1.9) a waiting CLI keeps
#     waiting. Measured 2026-10-07: one SIGTERM to a running `ros2 topic echo`
#     survived 3 of 3 on zenoh; four `timeout 20 ros2 topic echo` peers lived
#     4 days (issue 1723).
#   * a nano-ros image — the threadx-linux C examples catch SIGTERM, and a
#     `timeout 6 …/c_service_server` whose RTOS had wedged lived 34 days
#     (issue 1741). The image now ends itself within its own grace, which is
#     below this one; the deadline does not depend on that.
#
# Not `--foreground`, unlike the Rust spelling (`nros_tests::process::
# deadline`): a test harness owns its process group and reaps it, so its
# `timeout` must stay inside it. A shell script has no such owner, so here
# `timeout`'s OWN group kill is what takes `ros2 run`'s node down with the
# launcher. The grace is the same number on both sides, and
# `check-process-deadline` holds them equal.
NROS_KILL_GRACE_S=3
NROS_DEADLINE=(timeout "--kill-after=${NROS_KILL_GRACE_S}s")

# --- a deadline whose KILL is read as "still alive" (issue 3105) -------------
#
# Most callers read a fired deadline as FAILURE (a hang), and for them a crash
# that reads as a hang is still red. A few read it as SUCCESS ("the image was
# still running at N s", i.e. it booted), and for those the escalation itself
# was a hole: a process that took a fatal signal and is still writing its core
# dump ignores SIGTERM, so the grace SIGKILL lands mid-dump and the status is
# 137 -- "ignored the TERM, so it was alive". Measured: systemd-coredump took
# 6 s over a 26 KiB core on a loaded host, exactly deadline 3 + grace 3, and a
# `kill -ABRT` read as booted. `ulimit -c 0` does not help: a pipe
# `core_pattern` ignores RLIMIT_CORE.
#
# So a SUCCESS reader stops its child with `nros_stop_pid`, which sends the
# TERM, and at the grace SIGKILLs only a process that is NOT dumping core
# (`CoreDumping: 1` in its /proc status). A dumping one is waited for -- up to
# NROS_CORE_DUMP_CAP_S -- and then reports its own signal (134 for SIGABRT).
#
#   nros_stop_pid <pid>              -> the child's exit status (a child of this shell)
#   nros_deadline_status <secs> <cmd>... -> run, stop at <secs>, return its status
#
# NROS_DEADLINE_PROC is the /proc root, for the negative controls only.
NROS_CORE_DUMP_CAP_S=120

nros_core_dumping() {
    grep -qs '^CoreDumping:[[:space:]]*1' "${NROS_DEADLINE_PROC:-/proc}/$1/status"
}

nros_stop_pid() {
    local pid="$1" rc=0 t=0 cap
    kill -TERM "$pid" 2>/dev/null
    while kill -0 "$pid" 2>/dev/null && [ "$t" -lt $((NROS_KILL_GRACE_S * 10)) ]; do
        sleep 0.1
        t=$((t + 1))
    done
    if kill -0 "$pid" 2>/dev/null && nros_core_dumping "$pid"; then
        cap=$((NROS_CORE_DUMP_CAP_S * 10))
        t=0
        while kill -0 "$pid" 2>/dev/null && nros_core_dumping "$pid" && [ "$t" -lt "$cap" ]; do
            sleep 0.1
            t=$((t + 1))
        done
    fi
    kill -0 "$pid" 2>/dev/null && kill -KILL "$pid" 2>/dev/null
    wait "$pid" || rc=$?
    return "$rc"
}

nros_deadline_status() {
    local secs="${1:?nros_deadline_status: seconds}" pid t=0
    shift
    "$@" &
    pid=$!
    while kill -0 "$pid" 2>/dev/null && [ "$t" -lt $((secs * 10)) ]; do
        sleep 0.1
        t=$((t + 1))
    done
    nros_stop_pid "$pid"
}
