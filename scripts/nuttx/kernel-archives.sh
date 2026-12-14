# Sourced. Issue #6532 — the NuttX kernel's own build downloads source
# archives (dtc, libmetal, open-amp) at `make context`. nano-ros provides them
# instead, pinned by sha256 in `[source.nuttx-kernel] archives` and fetched by
# `nros setup --source nuttx-kernel`; the kernel fork's DOWNLOAD macro reads
# them from NUTTX_DL_DIR, and NUTTX_DL_OFFLINE=1 makes a missing one an error
# naming it rather than a fetch. So a kernel build makes no network request,
# and a bad download can no longer be left in the tree as an up-to-date target.
#
#   nros_nuttx_kernel_archives_env [<nros-cli>]
#
# Exports NUTTX_DL_DIR and NUTTX_DL_OFFLINE=1, or returns 1 naming the
# remedy. <nros-cli> defaults to $NROS_CLI, then `nros` on PATH.
nros_nuttx_kernel_archives_env() {
    local cli="${1:-${NROS_CLI:-nros}}" dir rc=0
    dir="$("$cli" locate source-archives nuttx-kernel)" || rc=$?
    if [ "$rc" -ne 0 ] || [ -z "$dir" ]; then
        # GitHub #6532 -- the kernel's archives come from the store, never a fetch.
        echo "ERROR: the NuttX kernel's pinned source archives are not provisioned." >&2
        echo "  Run: nros setup --source nuttx-kernel" >&2
        return 1
    fi
    export NUTTX_DL_DIR="$dir"
    export NUTTX_DL_OFFLINE=1
}
