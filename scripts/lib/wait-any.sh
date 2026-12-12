# shellcheck shell=bash
# Wait for ONE of a known set of background jobs to finish — the one spelling
# of a bounded worker pool's "a slot is free" (issue #6542, after #6090).
#
#     nros_wait_any <pid>...
#
# Sets `NROS_WAIT_PID` to the pid it reaped and `NROS_WAIT_RC` to that job's
# exit status, and returns 0. Returns 2 (with `NROS_WAIT_PID` empty) only when
# 50 waits in a row reaped nothing while every listed job still ran.
#
# Why not a bare `wait -n`: it returns for ANY child the shell has not yet
# reported — including a job an earlier pool in the same shell already
# finished. bash's no-argument `wait` can leave such a job as "Done" in its
# table, so the next pool's first `wait -n` returned at once, a counter
# dropped by one for a job that was never in this pool, and one more unit ran
# than the pool allowed. Measured in gate-units' own self-test: at 1 job, the
# two units started in the same millisecond. Naming the pids (`wait -n -p`,
# bash 5.1) asks only about this pool's jobs.
#
# A `wait -n -p` that reaps nothing was seen once under load (#6090; a signal
# interrupting the wait is one cause). Then bash's OWN job table says which
# listed job has finished — never the kernel (`kill -0`), which reports a
# zombie, or a pid reused after bash reaped the job, as running.
#
# Test seam: while `NROS_WAIT_ANY_FAKE_EMPTY` is a positive count, each wait
# returns without reaping (after a short sleep, as a real return does after
# time has passed) and decrements it. With `NROS_WAIT_ANY_FAKE_EMPTY_AFTER_EXIT=1`
# each fake wait first waits (at most 120 s) until a listed job has really
# finished (#6491): a case proving the job-table fallback must not depend on
# the jobs finishing within 50 x 0.05 s, which a loaded 4-core host missed.
nros_wait_any() {
    local rc done_pid p running empty=0
    NROS_WAIT_PID=""
    NROS_WAIT_RC=0
    if [ "${BASH_VERSINFO[0]}" -lt 5 ] \
        || { [ "${BASH_VERSINFO[0]}" -eq 5 ] && [ "${BASH_VERSINFO[1]}" -lt 1 ]; }; then
        echo "nros_wait_any: needs bash 5.1 or newer (for \`wait -n -p\`); this is bash ${BASH_VERSINFO[0]}.${BASH_VERSINFO[1]}" >&2
        return 2
    fi
    while :; do
        rc=0
        done_pid=""
        if [ "${NROS_WAIT_ANY_FAKE_EMPTY:-0}" -gt 0 ]; then
            if [ "${NROS_WAIT_ANY_FAKE_EMPTY_AFTER_EXIT:-0}" = 1 ]; then
                local spins=0 live
                while [ "$spins" -lt 2400 ]; do
                    running=" $(jobs -rp | tr '\n' ' ') "
                    live=0
                    for p in "$@"; do
                        [[ "$running" == *" $p "* ]] && live=$((live + 1))
                    done
                    [ "$live" -lt "$#" ] && break
                    sleep 0.05
                    spins=$((spins + 1))
                done
            fi
            sleep 0.05
            NROS_WAIT_ANY_FAKE_EMPTY=$((NROS_WAIT_ANY_FAKE_EMPTY - 1))
            unset done_pid
            rc=127
        else
            wait -n -p done_pid "$@" || rc=$?
        fi
        if [ -z "${done_pid:-}" ]; then
            running=" $(jobs -rp | tr '\n' ' ') "
            for p in "$@"; do
                if [[ "$running" != *" $p "* ]]; then
                    rc=0
                    wait "$p" || rc=$?
                    done_pid="$p"
                    break
                fi
            done
        fi
        if [ -n "${done_pid:-}" ]; then
            NROS_WAIT_PID="$done_pid"
            NROS_WAIT_RC="$rc"
            return 0
        fi
        empty=$((empty + 1))
        if [ "$empty" -ge 50 ]; then
            NROS_WAIT_RC="$rc"
            return 2
        fi
    done
}
