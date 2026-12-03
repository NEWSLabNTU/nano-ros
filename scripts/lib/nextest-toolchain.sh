# shellcheck shell=bash
# #5204 — the toolchain environment a PINNED cargo-nextest runs under.
#
#   nros_nextest_toolchain    # exports RUSTUP_TOOLCHAIN, or leaves it as set
#
# `cargo nextest` reached through rustup's `cargo` proxy inherits the
# RUSTUP_TOOLCHAIN the proxy resolved for the directory. The pinned binary run
# directly (`"$nx" nextest run`, never PATH's `cargo nextest`) does not, and
# code under test that reads it decides differently: nros-cli's
# `preflight::default_pin_for` pinned a toolchain in a test's tempdir, and two
# build_verb_pipeline tests went red on #5388. So every direct run of the pin
# sources this and calls it first: a set RUSTUP_TOOLCHAIN is kept (a caller's
# decision, e.g. the AddressSanitizer lane's nightly); an unset one becomes
# what rustup reports active here, i.e. what the proxy would have set.
nros_nextest_toolchain() {
    [ -n "${RUSTUP_TOOLCHAIN:-}" ] && return 0
    command -v rustup >/dev/null 2>&1 || return 0
    local tc
    tc="$(rustup show active-toolchain 2>/dev/null)" || return 0
    tc="${tc%% *}"
    [ -n "$tc" ] && export RUSTUP_TOOLCHAIN="$tc"
    return 0
}

# Its negative control, on every source: a set RUSTUP_TOOLCHAIN must survive
# (the AddressSanitizer lane's nightly would otherwise become the pin), and an
# unset one must end up set wherever rustup answers. No rustup needed for the
# first; the second is asked only when rustup exists.
_nros_nextest_toolchain_selftest() {
    local got
    got="$(RUSTUP_TOOLCHAIN=nros-selftest-keep; nros_nextest_toolchain; printf '%s' "$RUSTUP_TOOLCHAIN")"
    if [ "$got" != nros-selftest-keep ]; then
        echo "nextest-toolchain: self-test FAILED: a set RUSTUP_TOOLCHAIN became '$got'" >&2
        return 1
    fi
    if command -v rustup >/dev/null 2>&1 && rustup show active-toolchain >/dev/null 2>&1; then
        got="$(unset RUSTUP_TOOLCHAIN; nros_nextest_toolchain; printf '%s' "${RUSTUP_TOOLCHAIN:-}")"
        if [ -z "$got" ]; then
            echo "nextest-toolchain: self-test FAILED: rustup answers here, yet RUSTUP_TOOLCHAIN stayed unset" >&2
            return 1
        fi
    fi
    return 0
}
_nros_nextest_toolchain_selftest || return 1 2>/dev/null || exit 1
