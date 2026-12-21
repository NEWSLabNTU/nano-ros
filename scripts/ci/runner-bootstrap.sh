#!/usr/bin/env bash
#
# Populate the contained runner's persistent stores — ONCE, before any runner
# registers. The runner itself never does this.
#
# WHY IT IS SEPARATE FROM THE RUNNER.
#
# The runner container is `--ephemeral`: one job, then the registration is spent
# and the container exits. That is deliberate — it is what stops the orphan and
# disk rot a long-lived runner accumulates (71 orphaned processes, oldest ten
# days, on the persistent one).
#
# Provisioning inside that lifecycle would therefore run PER JOB. Twenty queued
# jobs would pay for twenty fetches, twenty CLI builds and twenty SDK checks.
# But provisioning is not per-job state — it is a durable input, which is why it
# lives in a volume. So it belongs outside the ephemeral cycle: bootstrap once,
# then run as many one-job runners as you like against a store that is already
# true.
#
# WHY NOT BAKE IT INTO THE IMAGE.
#
# The SDK versions live in `nros-sdk-index.toml`. A baked image is correct until
# that file moves and then it is stale with nothing to say so — the same shape
# as a gate whose scope is narrower than its rule. A store is refreshed by the
# same `nros setup` a contributor runs, which is what `runner-provision.sh`
# exists to preserve. And nano-ros code never enters the image at all, so a code
# change never rebuilds it.
#
# WHAT IT DOES
#
#   1. ensure the stores (dirs, ACLs, volumes)
#   2. clone-or-FETCH nano-ros into the `src` volume
#   3. `runner-provision.sh <labels>` -> the `.nros` store
#   4. `runner-doctor <labels>` -> the labels are TRUE, or this exits non-zero
#
# Exit: 0 provisioned and verified; 3 the labels hold but a provisioning step
# failed (GitHub #6616 — registrable, recorded, never silent); other non-zero:
# the labels do not hold.
#
# Step 4 is the point. A bootstrap that "succeeded" without it is a claim; the
# entrypoint runs the same check again before registering, so a store that rots
# later still cannot produce a lying runner.
#
# Usage:
#   scripts/ci/runner-bootstrap.sh <labels> [--ref <git-ref>] [--check]
#   scripts/ci/runner-bootstrap.sh --sync-src <dir> [--ref <git-ref>]
#       step 2 alone, on a checkout at <dir>, here and not in a container:
#       repairs a cache checkout by hand, and is what its test drives.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
. "$REPO_ROOT/scripts/lib/runner-tmpfs.sh"
# shellcheck source=scripts/lib/repo-identity.sh
. "$REPO_ROOT/scripts/lib/repo-identity.sh"
home_slug="$(nros_home_slug)" || exit 1
# Resolved once, up front: a bad size must stop here, not reach `docker run`.
TMPFS_ARG="$(nros_runner_tmpfs_arg)"
IMAGE="${NROS_RUNNER_IMAGE:-nano-ros-runner:local}"
REMOTE="${NROS_RUNNER_REMOTE:-https://github.com/$home_slug.git}"
REF="${NROS_RUNNER_REF:-main}"
CHECK=0
LABELS=""
SYNC_SRC=""

while [ $# -gt 0 ]; do
    case "$1" in
        --check|--dry-run) CHECK=1 ;;
        --ref) REF="${2:?--ref needs a git ref}"; shift ;;
        --sync-src) SYNC_SRC="${2:?--sync-src needs a directory}"; shift ;;
        -*) echo "runner-bootstrap: unknown flag '$1'" >&2; exit 2 ;;
        *) LABELS="$1" ;;
    esac
    shift
done
[ -n "$LABELS" ] || [ -n "$SYNC_SRC" ] || { echo "runner-bootstrap: need <labels>, e.g. nros-qemu,nros-sdk-zephyr,nros-big" >&2; exit 2; }

say() { echo "runner-bootstrap: $*"; }

# One `docker run` for the whole bootstrap, sharing the same volumes the runner
# will get. Same UID, same ACLs, same paths — a bootstrap that provisions
# somewhere the runner cannot read is the failure this design exists to avoid.
# Step 2, kept as its own script so --sync-src can run it alone.
SRC_SYNC_SH='
set -euo pipefail
# Inside the volume, never AT it: the mountpoint is a host directory owned by
# another UID, and git refuses a repo it does not own ("detected dubious
# ownership") however the ACLs read. A directory this container creates is
# owned by this container.
SRC="${SRC:-/home/runner/src/nano-ros}"
mkdir -p "$(dirname "$SRC")"
# -e, not -d: the class in issue 1336. The question is whether a checkout is
# here, and a .git that is a FILE -- a linked worktree, a submodule -- is one
# just as much as a directory is. -d answers no for those and sends us into the
# clone branch, which then fails against a populated directory. Every such test
# in the tree asks -e now, so the shape stops being a thing each site has to get
# right on its own.
#
# NOTE: no apostrophes or backticks in this block. It lives inside the
# single-quoted BOOTSTRAP_SH string, where one apostrophe ends the string and
# the rest of the script is then parsed as code.
if [ -e "$SRC/.git" ]; then
    echo "  fetching $REF into an existing checkout"
    git -C "$SRC" fetch --depth 1 origin "$REF"
    # This checkout is a CACHE nobody edits, so a modified tracked file here is
    # residue from some build, never work to keep -- and a plain checkout over
    # it refuses, which left a runner offline (issue 2191). Name what is
    # discarded, superproject and submodules alike, so whatever wrote it can
    # be found, then move anyway.
    dirt="$(git -C "$SRC" status --porcelain --untracked-files=no --ignore-submodules=none)"
    if [ -n "$dirt" ]; then
        echo "  discarding tracked changes in the cache checkout (a build wrote these):"
        printf "%s\n" "$dirt" | sed "s/^/    /"
        git -C "$SRC" submodule foreach --quiet --recursive "git status --porcelain --untracked-files=no | sed \"s|^|    \$displaypath: |\""
    fi
    git -C "$SRC" checkout -q --force FETCH_HEAD
else
    echo "  cloning (shallow) — this is the one expensive start"
    git clone --depth 1 --branch "$REF" "$REMOTE" "$SRC"
fi
cd "$SRC"

# Submodules follow the superproject to the pins it records (issue 1585). The
# fetch branch above moves the superproject and nothing else, so a submodule an
# earlier bootstrap initialised stays at its OLD commit, and every just setup
# step then refuses: play_launch is at <old>, not the pin this tree records.
# Provisioning died on exactly that the first time a store checkout was more
# than a few days old. Every initialised submodule moves to its pin, and
# play_launch is initialised because provisioning needs it -- NON-recursively,
# since its own runtime submodules are never built here (CLAUDE.md).
git submodule sync -q
# --force for the same reason as the superproject checkout above: a submodule
# file a build rewrote must not stop the move to the pin.
git submodule update -q --force --depth 1
git submodule update -q --force --init --depth 1 packages/cli/third-party/play_launch
'

if [ -n "$SYNC_SRC" ]; then
    SRC="$SYNC_SRC" REMOTE="$REMOTE" REF="$REF" bash -c "$SRC_SYNC_SH"
    exit 0
fi

# The rest runs in the same shell, in the checkout step 2 left it in.
BOOTSTRAP_SH="$SRC_SYNC_SH"'

# `runner-provision.sh` is a thin caller over `just` recipes and says so when
# `just` is absent — it points at scripts/bootstrap.sh, which is the front door
# that needs no just. A fresh image has neither, so run it here rather than
# leave the operator to read an error and type the next command themselves.
#
# `.cargo` and `.rustup` are VOLUMES, so this is a first-run cost, not a
# per-bootstrap one: a later refresh finds the toolchain already there.
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
if ! command -v just >/dev/null 2>&1; then
    echo "  no just in this image — running the front door (installs rustup + just)"
    ./scripts/bootstrap.sh --no-prompt base
    export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
fi

# --- Python packages ---------------------------------------------------------
#
# nano-ros deliberately does NOT install these: choosing between a distro
# package, `pip --user` and a venv is a decision about YOUR interpreter, and on
# a PEP 668 host pip refuses `--user` outright. It reports them and stops.
#
# A runner container has no "your interpreter" to respect — the image owns it,
# it is the python3.10 Ubuntu 22.04 ships, and it is not PEP 668. The decision
# the repo correctly leaves to an operator is made HERE, once, where it is a
# property of the image rather than of one contributor laptop. `pip --user` puts it in
# ~/.local, which is a volume, so it persists exactly like rustup and the SDKs.
#
# `tomli` is not optional and does not announce itself. python3.10 has no
# `tomllib`, so `fixtures-manifest.py` cannot parse `examples/fixtures.toml` —
# and `nros_platform_rmws` runs it with stderr redirected to /dev/null, so the
# import error is reported as: no fixture rows for platform threadx-riscv64.
# That failed `just setup threadx_riscv64` with a message about a platform name
# that is in fact present, 42 times, in the manifest it could not read.
echo "  installing the Python packages the image owes its interpreter"
python3 -m pip install --user --quiet --disable-pip-version-check \
    tomli PyYAML jsonschema packaging pyelftools pykwalify west

# PROVISIONING AND LABEL TRUTH ARE DIFFERENT QUESTIONS, and the second one is
# the contract. A provisioning step can fail for a reason that has nothing to do
# with the labels this runner claims — issue 1276 is exactly that: a panic in
# `nros setup rv-virt-threadx --rmw cyclonedds` on the SEVENTH package, after
# the toolchain and QEMU the `nros-qemu` label actually names were already
# installed and reported `present (skip)`.
#
# So the failure is reported LOUDLY and then the doctor is asked anyway. What it
# must never do is launder the failure: an unread non-zero here is the bug this
# repo keeps paying for, so the status is captured explicitly (issue 1249 — a
# status meant for inspection dies at the assignment under `set -e`) and printed
# whatever the doctor says.
provision_rc=0
./scripts/ci/runner-provision.sh "$LABELS" || provision_rc=$?
if [ "$provision_rc" -ne 0 ]; then
    echo ""
    echo "runner-bootstrap: PROVISIONING REPORTED FAILURES (exit $provision_rc)." >&2
    echo "  Asking runner-doctor anyway — the labels are the contract, and a" >&2
    echo "  step can fail for a reason none of them depend on. If the doctor" >&2
    echo "  passes, this runner is honest about what it can build; the failure" >&2
    echo "  above is still real and still wants fixing." >&2
    echo ""
fi

# The verification is the point of the whole script. `runner-provision` ends
# with the same check, which is deliberate duplication of the CHEAP half: this
# one is what the exit code of `just runner-bootstrap` means, and it is the same
# check the entrypoint runs before registering, so "provisioned" and "actually
# has it" cannot be different answers at any of the three points.
./scripts/ci/runner-doctor.sh "$LABELS"

if [ "$provision_rc" -ne 0 ]; then
    echo ""
    echo "runner-bootstrap: the labels hold, but provisioning exited $provision_rc." >&2
    echo "  Read the failure above (each failed step names the labels it could" >&2
    echo "  affect) — it is not fixed. Exiting 3: labels hold, provisioning partial." >&2
    exit 3
fi
'

if [ "$CHECK" -eq 1 ]; then
    say "would ensure stores, then run in $IMAGE:"
    echo "    clone-or-fetch $REMOTE@$REF -> /home/runner/src, submodules to their pins"
    echo "    runner-provision.sh $LABELS"
    echo "    runner-doctor.sh $LABELS   (labels TRUE, or non-zero)"
    exit 0
fi

"$REPO_ROOT/scripts/ci/runner-store.sh" --ensure

say "provisioning $LABELS in $IMAGE (first run downloads the SDKs; later runs are a fetch)"
# Exit 3 from inside is "the labels hold, provisioning was PARTIAL"
# (GitHub #6616): never a silent success, and never a refusal to register either —
# issue 1276's contract is the labels. The caller (the loop's heal path)
# registers on 3; a human reading `just runner-bootstrap` sees non-zero.
bootstrap_rc=0
docker run --rm \
    --user runner \
    --cap-drop ALL --security-opt no-new-privileges \
    --tmpfs "$TMPFS_ARG" \
    -v "nros-runner-cargo:/home/runner/.cargo" \
    -v "nros-runner-rustup:/home/runner/.rustup" \
    -v "nros-runner-local:/home/runner/.local" \
    -v "nros-runner-cmake:/home/runner/.cmake" \
    -v "nros-runner-sccache:/home/runner/.cache/sccache" \
    -v "nros-runner-nros:/home/runner/.nros" \
    -v "nros-runner-src:/home/runner/src" \
    -e REMOTE="$REMOTE" -e REF="$REF" -e LABELS="$LABELS" \
    --entrypoint bash "$IMAGE" -c "$BOOTSTRAP_SH" || bootstrap_rc=$?
if [ "$bootstrap_rc" -eq 3 ]; then
    say "PARTIAL: the labels are verified, but provisioning step(s) FAILED (above)."
    say "  The runner may register on these labels; the failure is recorded in the"
    say "  store and every runner-doctor run (each job's registration) warns about it."
    exit 3
elif [ "$bootstrap_rc" -ne 0 ]; then
    exit "$bootstrap_rc"
fi

say "store is provisioned and the labels verified — start runners with:"
echo "    just runner-loop-container $LABELS"
