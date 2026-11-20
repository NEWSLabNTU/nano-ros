# shellcheck shell=bash
# A NuttX kernel or apps tree that belongs to ONE build: the make road
# (`make-road-build.sh`) and the `nuttx_env_probe` fixture
# (`packages/testing/nros-tests/fixtures/nuttx-env-probe/build.sh`). Sourced,
# never run; needs `nros_locate_source` (scripts/build/cargo.sh).
#
# Issue 0525: a kernel tree holds one `.config`, so a build that configures
# its own kernel must never do it in the shared `third-party/nuttx/nuttx`
# (or wherever the source ladder finds it). It works in a copy at the
# source's HEAD instead, so an uncommitted edit in a local kernel checkout is
# NOT built; commit it, or point NUTTX_DIR at a tree whose HEAD carries it.
#
# nros_nuttx_own_tree <source-name> <dest>
#   <source-name> is `nuttx-kernel` or `nuttx-apps`. A git source is cloned
#   `--shared` (the objects are borrowed, so a clone costs a checkout, not a
#   copy of the history) and checked out detached at the source's HEAD. A
#   <dest> that is already such a clone is moved to that HEAD in place, so a
#   caller that keeps its tree between runs builds incrementally; one that
#   wants a fresh tree removes <dest> first. A source that is not a git tree
#   is copied, and only into a <dest> that does not exist yet.
nros_nuttx_own_tree() {
    local name="$1" dest="$2" src head
    if ! src="$(nros_locate_source "$name")" || [ -z "$src" ]; then
        echo "nuttx tree: '$name' is provisioned nowhere this build looks — run 'nros setup --source $name'" >&2
        return 1
    fi
    if head="$(git -C "$src" rev-parse --verify -q HEAD 2>/dev/null)"; then
        if [ -e "$dest/.git" ]; then
            # The clone borrows the source's object store (`--shared`), so the
            # source's current HEAD is already readable here: no fetch.
            if [ "$(git -C "$dest" rev-parse --verify -q HEAD 2>/dev/null)" != "$head" ]; then
                git -C "$dest" checkout --quiet --detach "$head"
            fi
            echo "  $name: $src @ ${head:0:12} (kept $dest)"
            return 0
        fi
        git clone --quiet --shared --no-checkout "$src" "$dest"
        git -C "$dest" checkout --quiet --detach "$head"
        echo "  $name: $src @ ${head:0:12}"
    else
        if [ -e "$dest" ]; then
            echo "nuttx tree: $src is not a git tree, so $dest cannot be moved to it in place; remove $dest" >&2
            return 1
        fi
        cp -a "$src" "$dest"
        echo "  $name: $src (copied; not a git tree)"
    fi
}
