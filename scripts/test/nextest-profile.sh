#!/usr/bin/env bash

# Shared helpers for cargo-nextest run options and optional profiling.

NROS_NEXTEST_RECORD_ARGS=()

nros_nextest_run_profile_name() {
    printf '%s\n' "${NROS_NEXTEST_RUN_PROFILE:-default}"
}

nros_nextest_run_profile_args() {
    local profile
    profile="$(nros_nextest_run_profile_name)"
    if [ "$profile" != "default" ]; then
        printf '%s\n' "-P" "$profile"
    fi
}

nros_nextest_fail_fast_args() {
    local profile
    profile="$(nros_nextest_run_profile_name)"
    if [ "$profile" = "default" ]; then
        printf '%s\n' "--no-fail-fast"
    fi
}

# Every place nextest might have written the junit, most-specific first.
#
# issue 0695 assumed the store follows CARGO_TARGET_DIR
# (`<target-dir>/nextest/<profile>/junit.xml`). It does not, at least through
# cargo-nextest 0.9.143: with CARGO_TARGET_DIR exported, the BUILD honours it
# (binaries land in `target-zpico-multisession/<profile>/deps/`) and the junit
# still goes to `target/nextest/<profile>/junit.xml`. The derived path
# therefore named a file that never appeared, `_nextest-tolerant` took its
# "no junit means the build failed" branch, and every `[SKIPPED]` precondition
# in `test-zpico-multisession` became a hard red — which is how tier 2 failed
# on a host with no ROS, where those tests are supposed to skip.
#
# Both are listed rather than picking one, because which nextest uses is a
# property of the version, and pinning the wrong one fails silently in exactly
# the direction that reads as a real test failure.
nros_nextest_junit_candidates() {
    local profile
    profile="$(nros_nextest_run_profile_name)"
    if [ -n "${CARGO_TARGET_DIR:-}" ]; then
        printf '%s/nextest/%s/junit.xml\n' "$CARGO_TARGET_DIR" "$profile"
    fi
    printf 'target/nextest/%s/junit.xml\n' "$profile"
}

# Clear every candidate BEFORE a run. This is what keeps 0695's real concern
# answered — a reader must never tally whatever unrelated run last wrote the
# default path — now that the path cannot be predicted from the target dir.
nros_nextest_junit_reset() {
    local candidate
    while IFS= read -r candidate; do
        [ -n "$candidate" ] || continue
        rm -f "$candidate"
        nros_nextest_scope_record "$candidate"
    done < <(nros_nextest_junit_candidates)
}

# #6226 -- the SCOPE a run was narrowed by, recorded beside its junit as
# `<junit>.scope`, so a later re-run of its failures (`retest-failures-solo`)
# runs under the same scope instead of re-deriving it. A lane exports these in
# its own recipe body (`just ci tier2`, a platform scope, ...), and a CI step
# after it sees none of them: the solo re-run ran un-narrowed, where an
# out-of-lane fixture is an UNMET red, so its DEFECT verdict was measured on a
# different run than the red one. These are the variables the test crate reads
# to decide what is in scope; a variable the run did not set is recorded as
# unset, so the re-run cannot inherit one from its own environment.
NROS_RUN_SCOPE_VARS=(NROS_FIXTURE_LANE NROS_TEST_COORDS NROS_TEST_UNCLAIMED NROS_TEST_SCOPE NROS_ZEPHYR_VERSION)

nros_nextest_scope_path() {
    printf '%s.scope\n' "${1%.xml}"
}

# nros_nextest_scope_record <junit> -- write the current scope beside <junit>.
# Called by `nros_nextest_junit_reset`, i.e. before the run, beside every
# candidate path: the junit's own path is only known after nextest writes it,
# and the scope is the same at the start as at the end. A runner that skips the
# reset (a platform recipe calling `cargo nextest run` itself) leaves no scope,
# and the re-run says it ran unscoped rather than guessing.
nros_nextest_scope_record() {
    local junit="$1" v out
    out="$(nros_nextest_scope_path "$junit")"
    mkdir -p "$(dirname "$out")" 2>/dev/null || return 0
    {
        for v in "${NROS_RUN_SCOPE_VARS[@]}"; do
            if [ -n "${!v+x}" ]; then
                printf 'export %s=%q\n' "$v" "${!v}"
            else
                printf 'unset %s\n' "$v"
            fi
        done
    } >"$out" 2>/dev/null || true
}

# The junit nextest actually wrote, or — when none exists yet — the first
# candidate, so a caller's `[ ! -f "$junit" ]` build-failure guard still trips.
nros_nextest_junit_path() {
    local candidate first=""
    while IFS= read -r candidate; do
        [ -z "$first" ] && first="$candidate"
        if [ -f "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done < <(nros_nextest_junit_candidates)
    printf '%s\n' "$first"
}

# Issue 2416 -- keep THIS lane's junit under its own name beside the shared one.
# A CI job runs several lanes and each resets the shared junit, so the uploaded
# artifact held only the LAST lane's: tier-2 run 42744194409's four xrce-wake
# reds could never be read back. The copy goes to `<junit dir>/lanes/`, where
# `fixture-tree.sh reports` already collects every `junit*.xml`, named after the
# lane's selection (`-p`, `--test`, `--features`, the filter) plus a hash of
# all its arguments, so two lanes never share a name and a re-run of one lane
# replaces its own copy. Never fails the caller: this is evidence, not a verdict.
#   nros_nextest_junit_keep_lane <junit> <nextest args...>
nros_nextest_junit_keep_lane() {
    local junit="$1"
    shift
    [ -f "$junit" ] || return 0
    local label="" prev="" a
    for a in "$@" ${NROS_NEXTEST_FILTER:+-E "$NROS_NEXTEST_FILTER"}; do
        case "$prev" in
            -p | --package | --test | --features | -E) label="${label:+${label}_}$a" ;;
        esac
        prev="$a"
    done
    label="$(printf '%s' "${label:-all}" | tr -c 'A-Za-z0-9_.-' '_' | cut -c1-80)"
    local hash
    hash="$(printf '%s\0' "$@" "${NROS_NEXTEST_FILTER:-}" | sha256sum | cut -c1-8)"
    local dir
    dir="$(dirname "$junit")/lanes"
    mkdir -p "$dir" 2>/dev/null || return 0
    cp -p -- "$junit" "$dir/junit-${label}-${hash}.xml" 2>/dev/null || true
}

nros_nextest_record_enabled() {
    [ -n "${NROS_NEXTEST_RECORD:-}" ] && [ "${NROS_NEXTEST_RECORD:-}" != "0" ]
}

nros_nextest_record_begin() {
    local scope="$1"

    if ! nros_nextest_record_enabled; then
        return 0
    fi

    local timestamp run_dir latest_link group_by config_file
    timestamp="$(date +%Y%m%d-%H%M%S)"
    if [ -n "${NROS_NEXTEST_RECORD_DIR:-}" ]; then
        run_dir="$NROS_NEXTEST_RECORD_DIR"
        latest_link="${NROS_NEXTEST_RECORD_DIR}-latest"
    else
        run_dir="tmp/nextest-profile-${scope}-${timestamp}"
        latest_link="tmp/nextest-profile-${scope}-latest"
    fi

    mkdir -p "$run_dir"
    ln -sfn "$(basename "$run_dir")" "$latest_link"

    export NROS_NEXTEST_RECORD_RUN_DIR="$run_dir"
    export NEXTEST_EXPERIMENTAL_RECORD=1
    export NEXTEST_STATE_DIR="$run_dir/state"
    export NROS_NEXTEST_JUNIT_PATH="$(nros_nextest_junit_path)"
    config_file="${NROS_NEXTEST_RECORD_CONFIG:-.config/nextest-record.toml}"
    export NROS_NEXTEST_RECORD_CONFIG="$config_file"
    NROS_NEXTEST_RECORD_ARGS=(--user-config-file "$config_file")
    group_by="${NROS_NEXTEST_TRACE_GROUP_BY:-slot}"
    case "$group_by" in
        slot|binary)
            ;;
        *)
            echo "warning: invalid NROS_NEXTEST_TRACE_GROUP_BY='$group_by'; using slot" >&2
            group_by="slot"
            ;;
    esac
    export NROS_NEXTEST_TRACE_GROUP_BY_EFFECTIVE="$group_by"

    {
        printf 'NROS_NEXTEST_RECORD=%s\n' "${NROS_NEXTEST_RECORD:-}"
        printf 'NROS_NEXTEST_RECORD_DIR=%s\n' "${NROS_NEXTEST_RECORD_DIR:-}"
        printf 'NROS_NEXTEST_REPLAY_LOG=%s\n' "${NROS_NEXTEST_REPLAY_LOG:-}"
        printf 'NROS_NEXTEST_TRACE_GROUP_BY=%s\n' "${NROS_NEXTEST_TRACE_GROUP_BY:-}"
        printf 'NROS_NEXTEST_RECORD_KEEP_STATE=%s\n' "${NROS_NEXTEST_RECORD_KEEP_STATE:-}"
        printf 'NROS_NEXTEST_RUN_PROFILE=%s\n' "$(nros_nextest_run_profile_name)"
        printf 'NROS_NEXTEST_JUNIT_PATH=%s\n' "$NROS_NEXTEST_JUNIT_PATH"
        printf 'NEXTEST_STATE_DIR=%s\n' "$NEXTEST_STATE_DIR"
        printf 'NROS_NEXTEST_RECORD_CONFIG=%s\n' "$NROS_NEXTEST_RECORD_CONFIG"
    } > "$run_dir/env.txt"

    echo "Nextest profiling enabled: $run_dir"
}

nros_nextest_record_write_command() {
    if ! nros_nextest_record_enabled; then
        return 0
    fi

    local run_dir
    run_dir="${NROS_NEXTEST_RECORD_RUN_DIR:-}"
    if [ -z "$run_dir" ] || [ ! -d "$run_dir" ]; then
        return 0
    fi

    printf '%q ' "$@" > "$run_dir/command.txt"
    printf '\n' >> "$run_dir/command.txt"
}

nros_nextest_record_finish() {
    if ! nros_nextest_record_enabled; then
        return 0
    fi

    local run_dir group_by
    run_dir="${NROS_NEXTEST_RECORD_RUN_DIR:-}"
    if [ -z "$run_dir" ] || [ ! -d "$run_dir" ]; then
        echo "warning: nextest profile directory missing; skipping artifact export" >&2
        return 0
    fi

    local junit
    junit="${NROS_NEXTEST_JUNIT_PATH:-$(nros_nextest_junit_path)}"
    if [ -f "$junit" ]; then
        cp "$junit" "$run_dir/junit.xml"
    else
        echo "warning: $junit missing; skipping JUnit copy" >&2
    fi

    if ! cargo nextest store export latest "${NROS_NEXTEST_RECORD_ARGS[@]}" \
        --archive-file "$run_dir/nextest-run.zip"; then
        echo "warning: failed to export nextest recording archive" >&2
    fi

    group_by="${NROS_NEXTEST_TRACE_GROUP_BY_EFFECTIVE:-slot}"
    if ! cargo nextest store export-chrome-trace latest "${NROS_NEXTEST_RECORD_ARGS[@]}" \
        --group-by "$group_by" -o "$run_dir/nextest-trace.json"; then
        echo "warning: failed to export nextest chrome trace" >&2
    fi

    if [ -n "${NROS_NEXTEST_REPLAY_LOG:-}" ] && [ "${NROS_NEXTEST_REPLAY_LOG:-}" != "0" ]; then
        if ! cargo nextest replay "${NROS_NEXTEST_RECORD_ARGS[@]}" \
            --success-output immediate \
            --failure-output immediate \
            --status-level all \
            --final-status-level all \
            --no-pager > "$run_dir/nextest-replay.log"; then
            echo "warning: failed to write nextest replay log" >&2
        fi
    fi

    if [ -z "${NROS_NEXTEST_RECORD_KEEP_STATE:-}" ] || \
        [ "${NROS_NEXTEST_RECORD_KEEP_STATE:-}" = "0" ]; then
        rm -rf "$run_dir/state"
    fi

    echo "Nextest profile artifacts: $run_dir"
}
