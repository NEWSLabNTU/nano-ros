# shellcheck shell=bash
#
# The dep-info a compile-check row copies out of the cargo target it shares
# with its sibling rows (GitHub #7549). Sourced by compile-check-fixtures.sh
# and by tests/shared-depinfo-tests.sh.

# Concatenate the shared target dir's dep-info into the row's own dir, so the
# `.inputsig` closure (`dep-closure.py` reads `*.d` under the ROW dir) still
# sees what the build read. A UNION over every row sharing the dir — wider than
# this row's own closure, never narrower, which is the safe direction.
#
# Read under cargo's own lock. A sibling row's cargo rebuilding a unit in the
# same target rewrites that unit's `.d` files (the `cc` crate's, under
# `build/<pkg>-<hash>/out/`), so a file listed by `find` could be gone by the
# `cat`. Skipping a vanished file would narrow the closure for exactly the
# unit being rebuilt, so instead each build directory (`<target>/<profile>/`,
# `<target>/<triple>/<profile>/`) is read while holding a SHARED flock on the
# lock cargo holds exclusively for the whole build of it,
# `.cargo-build-lock` (`.cargo-lock` on a cargo older than the split; flock
# is the call cargo's own lock makes on Linux, so the two exclude each other).
# One lock at a time, so a reader never holds one while waiting on another.
_cc_copy_shared_depinfo() {
    local shared="$1" staged="$2" lock dir fd f listed
    local out="$staged/shared-target.d"
    : > "$out"
    command -v flock >/dev/null 2>&1 || {
        echo "compile-check: flock(1) is not installed; it is needed to read the shared target $shared while a sibling row builds in it (util-linux)" >&2
        return 1
    }
    local -a dirs=()
    while IFS= read -r -d '' lock; do
        dir="${lock%/*}"
        case " ${dirs[*]} " in *" $dir "*) continue ;; esac
        dirs+=("$dir")
    done < <(find "$shared" -maxdepth 3 \( -name .cargo-build-lock -o -name .cargo-lock \) -print0 | sort -z)
    wait $! || {
        echo "compile-check: listing the build directories of $shared failed" >&2
        return 1
    }
    for dir in "${dirs[@]}"; do
        lock="$dir/.cargo-build-lock"
        [ -e "$lock" ] || lock="$dir/.cargo-lock"
        listed=0
        exec {fd}<"$lock"
        flock -s "$fd"
        while IFS= read -r -d '' f; do
            cat "$f" >> "$out"
            printf '\n' >> "$out"
        done < <(find "$dir" -name '*.d' -print0)
        wait $! || listed=$?
        exec {fd}<&-
        if [ "$listed" != 0 ]; then
            echo "compile-check: listing the dep-info in $dir failed" >&2
            return 1
        fi
    done
    # Dep-info outside every build directory (none today) has no cargo lock
    # to read it under; it is still in the union.
    while IFS= read -r -d '' f; do
        for dir in "${dirs[@]}"; do
            case "$f" in "$dir"/*) continue 2 ;; esac
        done
        cat "$f" >> "$out"
        printf '\n' >> "$out"
    done < <(find "$shared" -name '*.d' -print0)
    wait $! || {
        echo "compile-check: listing the dep-info in $shared failed" >&2
        return 1
    }
}
