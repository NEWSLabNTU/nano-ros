#!/usr/bin/env bash
# Clean-system bootstrap probe (issue 0204).
#
# Executes the book's documented setup steps VERBATIM on a pristine
# `ros:jazzy` container — `ubuntu:24.04` plus ROS 2 Jazzy, nothing else beyond
# what the book's own "host prerequisites" block installs (issue 2346), then asserts the first-node
# chapter's documented outcome. Steps are extracted from the book by
# extract-book-steps.py — the book is the single source of truth, so the
# probe cannot drift from what users actually read.
#
# Substitutions (both fail loudly if the book text drifts):
#   - the clone line (contributing.md) -> the COMMIT under test, by SHA
#   - the `nros setup <board>` placeholder     -> `native --rmw zenoh`
#
# Env knobs:
#   PROBE_CLONE_URL  clone source inside the container
#                    (default: the local checkout, mounted read-only)
#   (the commit under test is always the CHECKED-OUT commit, HEAD, by SHA —
#   phase-567 W3c; `PROBE_BRANCH` is retired and refused)
#   PROBE_IMAGE      container image (default: ros:jazzy for quickstart)
#   PROBE_KEEP       set to 1 to keep the container on failure (debug)
#   PROBE_TRACK      quickstart (default) | zenoh — which documented flow runs.
#                    `zenoh` is the ROS-interop story (phase-368 follow-up):
#                    image defaults to ros:humble (the interop page's own
#                    prerequisite), setup provisions `--rmw zenoh`,
#                    the verifier scaffolds a Rust talker (its
#                    zenoh-default build needs the zenoh-pico source that only
#                    `--rmw zenoh` provisions), and the verifier replays the
#                    interop page's three terminals: the documented router
#                    invocation, the nano-ros talker, and `ros2 topic echo`
#                    proving cross-stack delivery.
#                    `installed` is the USER's path (phase-447 A3, RFC-0099
#                    D1): install a release, provision, then run-a-talker.md's
#                    scaffold -> build -> run, on a host with NO checkout. See
#                    "THE INSTALLED TRACK" below.
#   PROBE_ASSET=<dir>  installed track: install the `nros-linux-x86_64.tar.zst`
#                    (+ `.sha256`) in <dir> instead of building one — e.g. an
#                    artifact from a `release nros` workflow run
#                    (`gh run download <id> -n nros-linux-x86_64 -D <dir>`),
#                    which is the asset a runner actually produced
#   PROBE_CANDIDATE_ASSET=<dir> + PROBE_CANDIDATE_VERSION=<ver>  pinned-newer
#                    and upgrade-*: the release rehearsal (phase-567 W3) — the
#                    asset a release dry run built is the one installed. On
#                    pinned-newer it stands in for the published release and
#                    the front must be <ver>; on upgrade-* it is the release
#                    the page upgrades TO, and the project must pin <ver>
#   PROBE_RELEASE_CACHE  installed track: 1 (default) keeps the asset builder's
#                    rustup, cargo registry and two target dirs in named docker
#                    volumes `nros-probe-release-*`; 0 builds cold, as a
#                    release runner does
#   PROBE_ASSET_OUT=<dir>  installed track: build the asset, copy it (+ its
#                    .sha256) to <dir>, and stop — what the weekly platform
#                    lane does once before fanning out with PROBE_ASSET
#   PROBE_PLATFORM   installed track: which chapter is replayed after the
#                    install — first-project (default, run-a-talker.md: the
#                    mps2-an385 QEMU serial chapter, timed against the
#                    field budget) | linux (multi-node-linux.md) | baremetal |
#                    freertos | threadx-linux | threadx-riscv64 | nuttx-arm | nuttx-riscv |
#                    zephyr (phase-517 W10) | workspace (installation.md's
#                    two-image workspace run, phase-517 W4; see the case table below)
#   PROBE_EXTRACT_ONLY=<path>  extract the probe script to <path> and exit
#                    (drift check — no docker, no execution)
#   PROBE_TRACK_ENV  what `probe-track.py --shell "$PROBE_PLATFORM"` prints,
#                    supplied by a caller that already read it in-process
#                    (check-book-probe-tracks, ~90 extractions in a row); unset
#                    reads it here, as always
#   PROBE_RELEASE_STEPS_CACHE=<dir>  with PROBE_EXTRACT_ONLY only: reuse the
#                    installed track's release-step extraction across runs. It
#                    depends only on the workflow at the commit under test and
#                    PROBE_RELEASE_VERSION, never on the chapter, so a caller
#                    extracting many chapters asks for it once
#
# THE INSTALLED TRACK (phase-447 A3)
#
# The released `nros` could not build anything, and it survived because the
# only people who could notice were the only people it could not affect: every
# contributor has a checkout the SDK-root ladder reaches first, and this probe
# stopped at the bootstrap — run-a-talker.md, the scaffold -> build -> run
# page, carried no `probe=` block. This track runs that page on a machine where
# no checkout exists, and verify-installed-first-project.sh ASSERTS that rather
# than trusting the docker invocation.
#
# No release has been cut, so the probe cannot `curl` one. It builds one — and
# what it builds is decided by `release-nros.yml`, not by this script:
# extract-workflow-steps.py pulls the workflow's own `run:` steps (build, record,
# stage) out of the COMMIT under test and runs them in the image the workflow's
# `runs-on` names. A probe with its own staging list would be a second
# definition of "what a release contains", and would stay green on the day the
# workflow dropped a line. Reading the workflow is also what makes the probe a
# gate: revert the release's SDK-root staging and the probe builds exactly the
# asset that dead-ends, then fails where a user would.
#
# The user's container is a SECOND, pristine one: it gets the asset and the
# branch's `install.sh`, read-only, and nothing else — the book's curl line is
# substituted to read them from that mount. It defaults to the release's own
# base (`ubuntu:22.04` today), because the asset's ABI floor is that base's:
# `nros-launch-resolve` links `libpython3.10.so.1.0`, which 24.04 does not ship.
# Declaring and probing that floor is phase-447 D1/D2; until then a 24.04 user
# container fails on the loader before reaching the question this track asks.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

PROBE_TRACK="${PROBE_TRACK:-quickstart}"
case "$PROBE_TRACK" in
    # Issue 2346 — a first build generates its messages from the reader's ROS 2
    # install, and configure refuses an unset AMENT_PREFIX_PATH (issue 2275's
    # standing ruling), so the reader this track stands for has ROS 2. The
    # book's Install names it a prerequisite, not a step, so the image provides
    # it: noble, the same base `ubuntu:24.04` was, plus Jazzy.
    quickstart) default_image="ros:jazzy" ;;
    zenoh)      default_image="ros:humble" ;;
    # Resolved from the release workflow's `runs-on` below, once it is read.
    installed)  default_image="" ;;
    *) echo "probe: unknown PROBE_TRACK '$PROBE_TRACK' (want quickstart|zenoh|installed)" >&2; exit 2 ;;
esac
PROBE_IMAGE="${PROBE_IMAGE:-$default_image}"
# issue 0373 — the book's install path was only ever exercised on ubuntu+bash,
# which is why three Arch-only defects (an apt-only prereq block, a `just`
# contradiction, an unactionable ROS warning) and a zsh-fatal glob in
# activate.sh all survived. These two knobs make the OTHER host shapes
# runnable with the same probe:
#   PROBE_DISTRO=arch PROBE_IMAGE=archlinux:base-devel just probe bootstrap
#   PROBE_SHELL=zsh just probe bootstrap
# PROBE_DISTRO selects which `probe=NN distro=…` book blocks are extracted;
# PROBE_SHELL is the shell the extracted steps run under.
PROBE_DISTRO="${PROBE_DISTRO:-debian}"
PROBE_SHELL="${PROBE_SHELL:-bash}"
PROBE_CLONE_URL="${PROBE_CLONE_URL:-/nano-ros-src}"
# phase-567 W3c — the commit under test is the CHECKED-OUT commit, by SHA,
# for every read (the release workflow, install.sh, the index) and every
# clone (the book's, the release builder's). A branch NAME was the old knob,
# and it named the wrong tree twice: the release rehearsal checks out the
# commit it releases by SHA, so `main` did not exist (`fatal: invalid object
# name 'main'`), and where it did, `--branch main` cloned main's TIP and a
# `main` from the shared git dir could be any session's stale branch (issue
# 2604). A detached HEAD is now the normal case, not a refusal.
if [[ -n "${PROBE_BRANCH:-}" ]]; then
    echo "probe: PROBE_BRANCH is retired (phase-567 W3c) — the probe tests the checked-out commit, HEAD, by SHA. Check out what you want tested and unset PROBE_BRANCH." >&2
    exit 2
fi
# shellcheck source=../lib/git-hook-env.sh
. "$REPO_ROOT/scripts/lib/git-hook-env.sh"
# shellcheck source=scripts/lib/repo-identity.sh
. "$REPO_ROOT/scripts/lib/repo-identity.sh"
# The book's commands name this repository; the substitutions below match them.
home_slug="$(nros_home_slug)"
# shellcheck source=commit-under-test.sh
. "$SCRIPT_DIR/commit-under-test.sh"
PROBE_COMMIT="$(git -C "$REPO_ROOT" rev-parse --verify 'HEAD^{commit}')"
under_test="$PROBE_COMMIT"

# The chapters carrying probe=NN tagged blocks, in reading order (order of
# execution comes from the NN numbers, not this list).
# phase-368 W4 — the probe follows the QUICK START (cyclonedds, no router).
# `first-node-rust.md` left this list when the probe's rmw moved to
# cyclonedds: its zenoh-default `cargo build` needs `nros setup --source
# zenoh-pico` (the cargo path does NOT self-provision submodules, unlike the
# cmake path, which bootstraps them at configure) — that page's flow belongs
# to a future zenoh-track probe run under `--rmw zenoh`. Rust coverage lives
# in verify-first-node.sh's scaffolded-workspace run instead.
# phase-517 W2 — the clone + bootstrap steps are CONTRIBUTOR material now and
# live in internals/contributing.md; no user chapter clones this repository.
# The book clones `main`, never a tag, so the line substituted is the bare
# clone — replaced by a fetch of the commit under test (commit-under-test.sh,
# a --prelude of the extracted script), left on a branch named `main` as the
# reader's clone is.
# Two statements, not `a && b`: `set -e` does not stop on a failing left
# operand of `&&`, so a failed fetch would carry on into the chapter.
CLONE_SUBST=(--subst "git clone https://github.com/$home_slug.git"$':::probe_clone_at_commit "$PROBE_CLONE_URL" "$PROBE_COMMIT" nano-ros\ngit -C nano-ros switch -q -c main')
C_CD_SUBST=()
# Which `track=` blocks of the book this run reads — how the reader got `nros`.
BOOK_TRACK=checkout
# The installed track's fixed names. The asset name is the one
# `release-nros.yml` stages and `install.sh` derives from the host key.
RELEASE_MOUNT=/probe-release
ASSET_NAME=nros-linux-x86_64.tar.zst

# Issue 2168 — the release `[tool.nros] version` pins, read from the
# branch's index (the same pin `nros setup` installs from). awk reads to the
# end: an early `exit` SIGPIPEs `git show`, which `pipefail` turns into a
# failed assignment under `set -e`.
nros_published_release_version() {
    git -C "$REPO_ROOT" show "$under_test:nros-sdk-index.toml" |
        awk '/^\[tool\.nros\]$/ {t = 1; next} /^\[/ {t = 0} t && !v && /^version = / {gsub(/"/, "", $3); v = $3} END {print v}'
}
# phase-517 W10 — the installed track replays ONE chapter per platform. The
# default is run-a-talker.md (`first-project`); every other value names a
# chapter, replayed after the same install, against the same no-checkout
# assertions, with the chapter's own `nros setup <board>` step provisioning.
# `variant` selects the run of a chapter that documents several (NuttX's Arm
# and RISC-V boots; ThreadX's two flavours) — extract-book-steps.py --variant.
# Each chapter ends in a `probe-run` step whose `probe-expect` block is the
# output the chapter documents; extract-book-steps.py refuses a run without one.
# phase-525 W4 — the installed track's default is the book's first chapter,
# run-a-talker.md (the `first-project` track: mps2-an385 on QEMU over a
# serial link, timed against the field budget). The checkout and zenoh tracks
# replay no user chapter (phase-517 W2), so their row stays `linux`.
if [[ "$PROBE_TRACK" = installed ]]; then
    PROBE_PLATFORM="${PROBE_PLATFORM:-first-project}"
else
    PROBE_PLATFORM="${PROBE_PLATFORM:-linux}"
fi
PROBE_VARIANT=""
# phase-522 W2 — the track table is the board registry's `[[probe]]` list,
# generated into probe-tracks.json; weekly.yml reads the same file.
# Each track's history is its `notes` in packages/boards/board-support.toml.
# One read of the track: `--shell` answers the five questions below (its row,
# language, prior chapters, awaits, twin facts) as shell assignments, each what
# the matching `probe-track.py <flag>` prints. Five interpreter starts per
# extraction were most of `check-book-probe-tracks`' CPU.
if [[ -n "${PROBE_TRACK_ENV:-}" ]]; then
    track_env="$PROBE_TRACK_ENV"
elif ! track_env="$(python3 "$SCRIPT_DIR/probe-track.py" --shell "$PROBE_PLATFORM")"; then
    exit 2
fi
track_row="" PROBE_LANG="" PROBE_AFTER="" track_awaits="" twin_env=""
eval "$track_env"
PLATFORM_CHAPTER="${track_row%%$'\t'*}"
track_rest="${track_row#*$'\t'}"
PROBE_VARIANT="${track_rest%%$'\t'*}"
# phase-522 W5 — the board registry row this track is evidence for
# (`crate@platform`, "" for a track that is not a board's). The verifier asks
# the INSTALLED `nros board show` for its status word, so the installed track
# proves a user sees the same word the book prints.
track_rest="${track_rest#*$'\t'}"
PROBE_BOARD="${track_rest%%$'\t'*}"
# phase-523 W4 — an OFFLINE track replays its chapter twice: once online to
# stage the release asset and the SDK store, then again from that store in a
# container with no network. See the installed-track `docker run` below.
track_rest="${track_rest#*$'\t'}"
PROBE_OFFLINE="${track_rest%%$'\t'*}"
# phase-525 W4 (RFC-0116 D1) — a track with a field budget (minutes) is timed:
# the wall clock runs from the first `nros setup` step, every step after it
# prints the elapsed time, and the step that ends past the budget fails.
PROBE_BUDGET_MIN="${track_rest#*$'\t'}"
# phase-537 W2 (RFC-0124 D9) — the language a track replays a chapter's tabbed
# steps in (extract-book-steps.py --lang); "" for a chapter with no tabs.
# phase-537 W5 (RFC-0124 D3) — a Tutorial track replays the chapters before
# its own first, in one shell, because every chapter grows the one project the
# chapters before it made. Each is a book/src path; none for other tracks.
AFTER_CHAPTERS=()
CHAPTER_ARGS=()
if [[ -n "$PROBE_AFTER" ]]; then
    mapfile -t AFTER_CHAPTERS <<<"$PROBE_AFTER"
    CHAPTER_ARGS=(--close-between-chapters)
fi
CLOCK_ARGS=()
if [[ -n "$PROBE_BUDGET_MIN" ]]; then
    CLOCK_ARGS=(--clock-from "nros setup" --clock-budget "$((PROBE_BUDGET_MIN * 60))")
fi
# phase-532 (RFC-0123) — a chapter written ahead of the CLI. The track's
# registry row says what it awaits; until that lands the probe FAILS here,
# naming it, before any asset build or container (never a skip). The checkout
# and zenoh tracks resolve the `linux` row, whose chapters are ahead too.
# PROBE_EXTRACT_ONLY still extracts: the per-push drift check stays live.
if [[ -n "$track_awaits" && -z "${PROBE_EXTRACT_ONLY:-}" ]]; then
    echo "probe: [UNMET PRECONDITION] track $PROBE_PLATFORM replays a chapter written ahead of the CLI; it awaits: $track_awaits (the \`awaits\` line of its [[probe]] row in packages/boards/board-support.toml; delete it when that lands)" >&2
    exit 1
fi
# phase-524 W4a — a TWIN track: a board with an emulator twin, replaying either
# a shared chapter's setup (and the probe's twin smoke run) or, since W4b, its
# board's own chapter. Its facts (board, west board, emulator, the twin's wiring, the
# image's locator and knobs, the HAL module, what the emulator kind needs of
# the host) come from probe-tracks.json: the registry row and the board
# descriptor. Empty for every other track.
NROS_TWIN_KIND="" NROS_TWIN_SECRET="" NROS_TWIN_PREREQS="" NROS_TWIN_MODULES=""
NROS_TWIN_BOARD="" NROS_TWIN_CHAPTER_RUN=""
eval "$twin_env"
# A secret the emulator kind cannot run without (no in-tree kind has one
# since Wokwi left, RFC-0115 Amendment 1) is a
# precondition: the track FAILS naming it, before any asset build or container
# (CLAUDE.md: never a skip). Not under PROBE_EXTRACT_ONLY, which is the
# per-push drift check and runs where no secret exists.
if [[ -n "$NROS_TWIN_SECRET" && -z "${PROBE_EXTRACT_ONLY:-}" && -z "${!NROS_TWIN_SECRET:-}" ]]; then
    echo "probe: [UNMET PRECONDITION] track $PROBE_PLATFORM boots $NROS_TWIN_BOARD in $NROS_TWIN_EMULATOR, which needs $NROS_TWIN_SECRET in the environment (in CI, the repository secret of that name; weekly.yml passes it on schedule and dispatch)" >&2
    exit 1
fi
if [[ "$PROBE_PLATFORM" != linux && "$PROBE_TRACK" != installed ]]; then
    echo "probe: PROBE_PLATFORM=$PROBE_PLATFORM is an installed-track chapter (user chapters have no checkout track — phase-517 W2)" >&2
    exit 2
fi
if [[ "$PROBE_TRACK" = "installed" ]]; then
    CHAPTERS=(book/src/start/install.md)
    # installation.md is the install every track starts from. A track whose
    # own chapter is installation.md would list it twice and extract every
    # step twice. (The workspace and pinned runs moved to
    # installation-details.md in phase-532 W10.)
    CHAPTERS+=(${AFTER_CHAPTERS[@]+"${AFTER_CHAPTERS[@]}"})
    if [[ "$PLATFORM_CHAPTER" != "${CHAPTERS[0]}" ]]; then
        CHAPTERS+=("$PLATFORM_CHAPTER")
    fi
    PROBE_RMW="cyclonedds"
    VERIFIER="verify-installed-first-project.sh"
    BOOK_TRACK=installed
    # No clone on this track — that is the point. The book's curl line fetches
    # `install.sh` from GitHub and the installer fetches the newest release;
    # both are redirected to the mount, and nothing else about the line
    # changes (NROS_INSTALL_URL is install.sh's own documented knob, and the
    # checksum it requires is still checked).
    CLONE_SUBST=(--subst "curl -fsSL https://raw.githubusercontent.com/$home_slug/main/scripts/install.sh | sh:::curl -fsSL file://$RELEASE_MOUNT/install.sh | NROS_INSTALL_URL=file://$RELEASE_MOUNT/$ASSET_NAME sh")
    # The no-checkout + shipped-SDK-root check runs right after the install
    # step, not at the end — see the header of check-installed-sdk-root.sh
    # for the measurement that moved it. Assembled below, once $workdir exists.
    INSTALLED_CHECK=1
    SETUP_SUBST="nros setup linux --rmw $PROBE_RMW"
    if [[ "$PROBE_PLATFORM" != linux ]]; then
        # A platform chapter provisions its own board in its own setup step,
        # which the probe runs as written; installation.md's generic
        # `nros setup <board>` line is the one step that chapter replaces.
        SETUP_SUBST=": the $PROBE_PLATFORM chapter provisions its own board, in its own setup step"
        [[ "$PROBE_PLATFORM" = workspace ]] && SETUP_SUBST=": the workspace run provisions every image with one bare nros setup"
        [[ "$PROBE_PLATFORM" = pinned* ]] && SETUP_SUBST=": the pinned project provisions through the pinned release, in its own step"
        VERIFIER="verify-installed-platform.sh"
        [[ "$PROBE_PLATFORM" = workspace ]] && VERIFIER="verify-installed-workspace.sh"
        [[ "$PROBE_PLATFORM" = pinned* ]] && VERIFIER="verify-installed-pinned.sh"
        # Issue 2912 — the release page's Upgrade block, on a project the
        # PREVIOUS release made. The page's install line becomes a call to
        # upgrade-before.sh's `probe_upgrade_before <previous>` (which makes
        # and builds that project through the pin hand-off) followed by the
        # install of this asset; its `nros pin <release>` pins this asset's
        # version; its `nros setup <board>` provisions linux.
        if [[ "$PROBE_PLATFORM" = upgrade-* ]]; then
            SETUP_SUBST=": the upgrade project provisions linux in its own steps"
            VERIFIER="verify-installed-upgrade.sh"
            upgrade_page_release="$(basename "$PLATFORM_CHAPTER" .md)"
            upgrade_from="$(nros_published_release_version)"
            if [[ -n "${PROBE_CANDIDATE_ASSET:-}" ]]; then
                upgrade_to="${PROBE_CANDIDATE_VERSION:?PROBE_CANDIDATE_ASSET needs PROBE_CANDIDATE_VERSION}"
            else
                upgrade_to="${PROBE_RELEASE_VERSION:-0.0.0-probe}"
            fi
            if [[ -z "$upgrade_from" || "$upgrade_from" = "$upgrade_page_release" ]]; then
                echo "probe: [UNMET PRECONDITION] track $PROBE_PLATFORM upgrades FROM the published release (the index's [tool.nros] pin, '$upgrade_from') TO $upgrade_page_release, the release page its row names; they must differ. After a cut, move the row in packages/boards/board-support.toml to the next release's page." >&2
                exit 1
            fi
            UPGRADE_SUBST=(
                --prelude "$SCRIPT_DIR/upgrade-before.sh"
                --subst "curl -fsSL https://raw.githubusercontent.com/$home_slug/main/scripts/install.sh \\
    | sh -s -- --version $upgrade_page_release:::probe_upgrade_before $upgrade_from
curl -fsSL file://$RELEASE_MOUNT/install.sh | NROS_INSTALL_URL=file://$RELEASE_MOUNT/$ASSET_NAME sh"
                --subst "nros pin $upgrade_page_release:::nros pin $upgrade_to"
                --subst "nros setup <board>
:::nros setup linux --rmw zenoh
"
            )
        fi
        # A twin track that replays a SHARED chapter (with `twin_build`, its
        # setup and the image's build) (the Zephyr chapter's
        # setup blocks) leaves the twin smoke run to the probe
        # (verify-installed-twin.sh), then the platform checks. A twin track
        # replaying its board's OWN chapter (phase-524 W4b: the row's
        # `book_run`, NROS_TWIN_CHAPTER_RUN) runs the twin in the chapter's
        # `nros run` steps, so it verifies like any platform chapter.
        if [[ -n "$NROS_TWIN_KIND" && -z "$NROS_TWIN_CHAPTER_RUN" ]]; then
            VERIFIER="verify-installed-twin.sh"
            # The chapter's workspace comes from `nros setup board --init`,
            # i.e. the line manifest the release ships, so the twin's modules
            # must already be in its allowlist; there is no hand-written
            # manifest left to add them to (issue 3085).
            # shellcheck source=../lib/grep-q.sh
            . "$REPO_ROOT/scripts/lib/grep-q.sh"
            for twin_module in $NROS_TWIN_MODULES; do
                rc=0
                nros_grep_q -E "^ *- ${twin_module}\$" "$REPO_ROOT/west.yml" || rc=$?
                case $rc in
                    0) ;;
                    1)
                        echo "probe: [UNMET PRECONDITION] twin $NROS_TWIN_BOARD needs Zephyr module '$twin_module', which west.yml's allowlist does not fetch. Add it to the module's lines in nros-sdk-index.toml and mirror the manifest." >&2
                        exit 1
                        ;;
                    *)
                        echo "probe: could not read $REPO_ROOT/west.yml (grep exit $rc)" >&2
                        exit 2
                        ;;
                esac
            done
            TWIN_SUBST=(
                --subst "nros setup zephyr --rmw zenoh:::nros setup $NROS_TWIN_BOARD --rmw zenoh"
                --prelude "$SCRIPT_DIR/twin/$NROS_TWIN_KIND.sh"
                --prelude "$SCRIPT_DIR/twin/smoke.sh"
            )
        fi
    fi
    # Every chapter's first build generates its messages from the reader's
    # ROS 2 install (issue 2275: configure refuses an unset
    # `AMENT_PREFIX_PATH`), and the QEMU chapters also dial ROS's `rmw_zenohd`
    # (RFC-0075: nano-ros ships no router). So every installed-track reader,
    # the Linux one included, has a ROS 2 install. The user container is that
    # host: the release's own base plus ROS — the same jammy, so the asset's
    # ABI floor still holds.
    default_platform_image="ros:humble"
elif [[ "$PROBE_TRACK" = "zenoh" ]]; then
    # The user book has no Linux first-node chapter since phase-537 W5 (the
    # Tutorial grows one project on mps2-an385), so the verifier scaffolds and
    # builds the zenoh talker itself, with the commands that chapter showed.
    CHAPTERS=(
        book/src/start/install.md
        book-internals/src/orientation/contributing.md
    )
    PROBE_RMW="zenoh"
    VERIFIER="verify-zenoh-interop.sh"
    # This track replays its own chapters, never the row's PLATFORM_CHAPTER,
    # so the row's `variant` (first-project.md's run) selects nothing here and
    # extract-book-steps.py refuses the run.
    PROBE_VARIANT=""
    # Same for the row's `lang` (the starter's tab, phase-548 W8): neither
    # chapter here tabs, so `--lang` would select nothing and be refused.
    PROBE_LANG=""
else
    # verify-first-node.sh scaffolds every workspace it runs. The C
    # first-node chapter this list carried merged into the Tutorial's
    # chapter 3 (phase-537 W5), which runs on mps2-an385, not this host.
    CHAPTERS=(
        book/src/start/install.md
        book-internals/src/orientation/contributing.md
    )
    PROBE_RMW="cyclonedds"
    VERIFIER="verify-first-node.sh"
    # The `linux` row's `variant = "linux"` names first-project.md's Linux run,
    # a chapter this track does not replay; passing it here made the extractor
    # refuse every checkout run once the row's `awaits` was dropped.
    PROBE_VARIANT=""
    # Same for the row's `lang`: since phase-548 W8 the `linux` row names the
    # starter's C++ tab, and neither chapter here tabs, so `--lang` would
    # select nothing and the extractor refuses the run (nightly 42773101191).
    PROBE_LANG=""
fi

workdir="$(mktemp -d)"
trap 'rm -rf "$workdir"' EXIT

# The installed track's post-install check. scripts/lib/grep-q.sh and
# deadline.sh travel at the head of the script (`--prelude` below): the
# container has no checkout to source a library from — that is the point of the
# track — so every check (the final verifier too, same shell) greps through
# `nros_grep_q` and bounds through `NROS_DEADLINE`.
if [[ "${INSTALLED_CHECK:-0}" = 1 ]]; then
    C_CD_SUBST=(--after-step "20=$SCRIPT_DIR/check-installed-sdk-root.sh")
fi

python3 "$SCRIPT_DIR/extract-book-steps.py" \
    --out "$workdir/probe.sh" \
    --distro "$PROBE_DISTRO" \
    --track "$BOOK_TRACK" \
    "${CLONE_SUBST[@]}" \
    --subst "nros setup <board> --rmw <zenoh|xrce|cyclonedds>:::${SETUP_SUBST:-nros setup linux --rmw $PROBE_RMW}" \
    --prelude "$SCRIPT_DIR/commit-under-test.sh" \
    --prelude "$REPO_ROOT/scripts/lib/grep-q.sh" \
    --prelude "$REPO_ROOT/scripts/lib/deadline.sh" \
    --prelude "$SCRIPT_DIR/probe-run.sh" \
    ${PROBE_VARIANT:+--variant "$PROBE_VARIANT"} \
    ${PROBE_LANG:+--lang "$PROBE_LANG"} \
    ${TWIN_SUBST[@]+"${TWIN_SUBST[@]}"} \
    ${UPGRADE_SUBST[@]+"${UPGRADE_SUBST[@]}"} \
    ${C_CD_SUBST[@]+"${C_CD_SUBST[@]}"} \
    ${CLOCK_ARGS[@]+"${CLOCK_ARGS[@]}"} \
    ${CHAPTER_ARGS[@]+"${CHAPTER_ARGS[@]}"} \
    "${CHAPTERS[@]/#/$REPO_ROOT/}"

# The installed track's release steps, extracted here so a drift check
# (PROBE_EXTRACT_ONLY) also catches a renamed or conditional workflow step.
# Read from the COMMIT under test — the same commit the builder checks out —
# never from this worktree, so the workflow and the tree it builds agree.
if [[ "$PROBE_TRACK" = "installed" ]]; then
    rc=0
    git -C "$REPO_ROOT" show "$under_test:.github/workflows/release-nros.yml" \
        >"$workdir/release-nros.yml" || rc=$?
    if [[ "$rc" -ne 0 ]]; then
        echo "probe: $under_test has no .github/workflows/release-nros.yml — the workflow the installed track builds its asset from" >&2
        exit 1
    fi
    # Keyed by everything the extraction reads: the workflow's bytes (from
    # the commit under test) and the release version.
    steps_cache=""
    # Extract-only runs alone: there the steps are a drift check (does the
    # extraction still succeed?) and never reach the script, so a cached
    # answer cannot change a real run.
    if [[ -n "${PROBE_RELEASE_STEPS_CACHE:-}" && -n "${PROBE_EXTRACT_ONLY:-}" ]]; then
        steps_key="$( { cat "$workdir/release-nros.yml"; printf '\0%s' "${PROBE_RELEASE_VERSION:-0.0.0-probe}"; } | sha256sum | cut -c1-24)"
        steps_cache="$PROBE_RELEASE_STEPS_CACHE/$steps_key"
    fi
    if [[ -n "$steps_cache" && -f "$steps_cache/release-steps.sh" && -f "$steps_cache/runner-image" ]]; then
        cp "$steps_cache/release-steps.sh" "$steps_cache/runner-image" "$workdir/"
    else
        python3 "$SCRIPT_DIR/extract-workflow-steps.py" \
            --workflow "$workdir/release-nros.yml" --job build \
            --out "$workdir/release-steps.sh" \
            --runner-image-out "$workdir/runner-image" \
            --step "Build the CLI from source" \
            --step "Record what this release is made of" \
            --step "Stage the prefix" \
            --expr "inputs.version=${PROBE_RELEASE_VERSION:-0.0.0-probe}" \
            --expr "matrix.arch=x86_64"
        if [[ -n "$steps_cache" ]]; then
            mkdir -p "$steps_cache.tmp.$$"
            cp "$workdir/release-steps.sh" "$workdir/runner-image" "$steps_cache.tmp.$$/"
            mv -T "$steps_cache.tmp.$$" "$steps_cache" 2>/dev/null || rm -rf "$steps_cache.tmp.$$"
        fi
    fi
    RELEASE_BUILDER_IMAGE="$(cat "$workdir/runner-image")"
    PROBE_IMAGE="${PROBE_IMAGE:-${default_platform_image:-$RELEASE_BUILDER_IMAGE}}"
fi

# (The C-chapter cd subst is declared with its track above; it resolves the
# repo root through `git rev-parse` rather than a literal so it does not
# assume where the clone landed — the same move the verifiers make.)

# Probe-owned runtime verification (the book's Run sections are interactive).
if [[ "$VERIFIER" = verify-installed-pinned.sh ]]; then
    # The front `install.sh` leaves is the NEWEST installed version: the
    # project's pin when the installed asset sorts below it (this branch's
    # `0.0.0-probe`), the installed release when it is newer (issue 2168).
    # The project's pin is the release before the index's (one helper, which
    # also gates the book's literal: scripts/lib/pinned_example.py).
    # Read from the commit under test, as the published version is (issue
    # 2604: two trees in one run mixed two releases).
    if ! probe_pinned="$(git -C "$REPO_ROOT" show "$under_test:nros-sdk-index.toml" |
            python3 "$SCRIPT_DIR/../lib/pinned_example.py" -)"; then
        echo "run-bootstrap-probe: cannot derive the pinned example's release" >&2
        exit 1
    fi
    probe_front="$probe_pinned"
    if [[ "$PROBE_PLATFORM" = pinned-newer && -n "${PROBE_CANDIDATE_ASSET:-}" ]]; then
        probe_front="${PROBE_CANDIDATE_VERSION:?PROBE_CANDIDATE_ASSET needs PROBE_CANDIDATE_VERSION}"
    elif [[ "$PROBE_PLATFORM" = pinned-newer ]]; then
        probe_front="$(nros_published_release_version)"
    fi
    printf 'PROBE_PINNED_VERSION=%s\n' "$probe_pinned" >>"$workdir/probe.sh"
    printf 'PROBE_EXPECT_FRONT=%s\n' "$probe_front" >>"$workdir/probe.sh"
fi
if [[ "$VERIFIER" = verify-installed-upgrade.sh ]]; then
    printf 'PROBE_EXPECT_PIN=%s\n' "$upgrade_to" >>"$workdir/probe.sh"
fi
if [[ "$VERIFIER" = verify-installed-twin.sh ]]; then
    # The twin facts, as the assignments probe-track.py printed them.
    printf '%s\n' "$twin_env" >>"$workdir/probe.sh"
fi
# Every verifier asks `nros` where a build put things (the 2026-11-29 weekly run).
cat "$SCRIPT_DIR/probe-plan-lib.sh" >>"$workdir/probe.sh"
cat "$SCRIPT_DIR/$VERIFIER" >>"$workdir/probe.sh"
if [[ "$VERIFIER" = verify-installed-twin.sh ]]; then
    cat "$SCRIPT_DIR/verify-installed-platform.sh" >>"$workdir/probe.sh"
fi
# phase-527 W6 — `just probe installed` (the default chapter) also proves the
# release underlay: the prebuilt runners resolve, a user's runner/qemu is
# refused undeclared and used declared, and `nros run` runs the native talker.
if [[ "$PROBE_TRACK" = installed && "$PROBE_PLATFORM" = first-project ]]; then
    cat "$SCRIPT_DIR/verify-installed-underlay.sh" >>"$workdir/probe.sh"
fi
# Parse the assembled script before any container starts: a substitution or a
# book block that unbalances a quote otherwise surfaces as a syntax error after
# the install, tens of minutes in (measured — an apostrophe in a substitution).
bash -n "$workdir/probe.sh"

if [[ -n "${PROBE_EXTRACT_ONLY:-}" ]]; then
    cp "$workdir/probe.sh" "$PROBE_EXTRACT_ONLY"
    echo "probe: extract-only -> $PROBE_EXTRACT_ONLY"
    exit 0
fi

# Checked here, not at the top: a twin track's precondition (above) is
# decided without a container, and a host with no docker should still hear it.
command -v docker >/dev/null || { echo "probe: docker required"; exit 1; }

rm_flag=(--rm)
[[ "${PROBE_KEEP:-0}" = 1 ]] && rm_flag=()

echo "probe: track=$PROBE_TRACK platform=$PROBE_PLATFORM image=$PROBE_IMAGE distro=$PROBE_DISTRO shell=$PROBE_SHELL commit=$PROBE_COMMIT url=$PROBE_CLONE_URL"

# Two host-configuration shims, not book prerequisites: `sudo` (the book's
# prereq block uses it; real user machines have it, the root container doesn't)
# and a `safe.directory` gitconfig entry (the mounted checkout is owned by
# the host uid — an artifact of cloning from a bind mount, not of the
# documented GitHub clone; git ignores safe.directory from env config).
#
# The shim is package-manager specific, so it follows PROBE_DISTRO. It installs
# ONLY sudo (+ the probe shell when it is not the image default) — everything
# the book tells the reader to install stays in the book's own step 10, which
# is the whole point of the probe.
# `tzdata` on debian is the same kind of shim, and measured, not assumed: on a
# pristine `ubuntu:22.04` the book's own prereq block pulls it in, and its
# debconf prompt ("Geographic area:") then waits on a stdin the container has
# no terminal for — the installed track hung there for ten minutes. A real
# Ubuntu host has tzdata installed and configured, so preinstalling it
# non-interactively reproduces a real machine rather than doing a book step.
# (`sudo` resets the environment, so a bare DEBIAN_FRONTEND would not reach the
# book's `sudo apt-get` anyway.)
case "$PROBE_DISTRO" in
    debian) install_shim="apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq sudo tzdata SHELLPKG >/dev/null" ;;
    fedora) install_shim="dnf install -y -q sudo SHELLPKG" ;;
    arch)   install_shim="pacman -Sy --noconfirm --needed sudo SHELLPKG >/dev/null" ;;
    *)      echo "probe: unknown PROBE_DISTRO '$PROBE_DISTRO' (want debian|fedora|arch)" >&2
            exit 2 ;;
esac
# bash is assumed present (the generated probe script has a bash shebang and
# the runner invokes $PROBE_SHELL explicitly); any other shell is installed by
# name, which happens to match the package name on all three distros.
# NB: an `[[ … ]] && x=y` one-liner would exit the script under `set -e` on the
# common path (PROBE_SHELL=bash makes the test false, so the whole statement
# returns 1). Keep the `if`.
shell_pkg=""
if [[ "$PROBE_SHELL" != "bash" ]]; then
    shell_pkg="$PROBE_SHELL"
fi
install_shim="${install_shim/SHELLPKG/$shell_pkg}"
# A QEMU platform chapter's reader has the ROS 2 install Install's step 5
# names: `ros-base`, `rmw_zenoh_cpp` (the router those chapters start is ROS's
# `rmw_zenohd`, RFC-0075) and `example_interfaces` (the Tutorial's service
# chapter; a CMake-road build generates it from the ROS install, issue 2278).
# The ros:humble image is that install minus those two packages; adding them
# is host shape, like tzdata.
if [[ "$PROBE_TRACK" = installed && "${PROBE_PLATFORM:-linux}" != linux ]]; then
    install_shim="$install_shim && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq ros-humble-rmw-zenoh-cpp ros-humble-example-interfaces >/dev/null"
fi
# A twin track's emulator kind may need a host tool the index declares as a
# `[prereq.*]` (none today; socat was Wokwi's, removed 2026-11-06): host
# shape, resolved from the
# commit's index the sanctioned way, never typed here.
if [[ -n "$NROS_TWIN_PREREQS" ]]; then
    # shellcheck disable=SC2086  # the keys are one word each
    if ! twin_pkgs="$(python3 "$REPO_ROOT/scripts/sdk/prereq-packages.py" --manager apt $NROS_TWIN_PREREQS)"; then
        echo "probe: prereq-packages.py could not resolve $NROS_TWIN_PREREQS from nros-sdk-index.toml" >&2
        exit 1
    fi
    install_shim="$install_shim && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq $twin_pkgs >/dev/null"
fi

# The repository's GIT DIR, not its worktree. In a linked worktree (every agent
# session here) `$REPO_ROOT/.git` is a FILE naming a host path the container
# cannot see, so mounting the worktree made the clone fail before any book step
# ran. The common dir holds every branch and object, and cloning from it is an
# ordinary local clone.
git_dir="$(git -C "$REPO_ROOT" rev-parse --path-format=absolute --git-common-dir)"

if [[ "$PROBE_TRACK" = "installed" ]]; then
    mkdir -p "$workdir/release"
    if [[ ("$PROBE_PLATFORM" = pinned-newer || "$PROBE_PLATFORM" = upgrade-*) \
        && -n "${PROBE_CANDIDATE_ASSET:-}" ]]; then
        # phase-567 W3 — the release rehearsal: the asset release-nros.yml's
        # build job just produced, BEFORE it is published, standing in for
        # "the published release". Its own knob, never `PROBE_ASSET`, which
        # the lanes hand every job and which this track ignores on purpose.
        for f in "$PROBE_CANDIDATE_ASSET/$ASSET_NAME" "$PROBE_CANDIDATE_ASSET/$ASSET_NAME.sha256"; do
            if [[ ! -s "$f" ]]; then
                echo "probe: PROBE_CANDIDATE_ASSET=$PROBE_CANDIDATE_ASSET has no $(basename "$f")" >&2
                exit 1
            fi
        done
        cp "$PROBE_CANDIDATE_ASSET/$ASSET_NAME" "$PROBE_CANDIDATE_ASSET/$ASSET_NAME.sha256" "$workdir/release/"
        echo "probe: installed track — using the candidate release ${PROBE_CANDIDATE_VERSION:-?} in $PROBE_CANDIDATE_ASSET"
    elif [[ "$PROBE_PLATFORM" = pinned-newer ]]; then
        # Issue 2168 — the published release, never this branch's asset (a
        # `PROBE_ASSET` the lane hands every job is ignored here on purpose).
        published="$(nros_published_release_version)"
        base="https://github.com/$home_slug/releases/download/nros-$published"
        for f in "$ASSET_NAME" "$ASSET_NAME.sha256"; do
            # Issue 2369: a release 5xx lasts minutes; the same bounded
            # retry as scripts/ci/install-just.sh.
            if ! curl -fsSL --retry 8 --retry-all-errors --retry-max-time 300 \
                --connect-timeout 30 -o "$workdir/release/$f" "$base/$f"; then
                echo "probe: could not fetch $base/$f (the release [tool.nros] pins)" >&2
                exit 1
            fi
        done
        echo "probe: installed track — using the published release $published"
    elif [[ -n "${PROBE_ASSET:-}" ]]; then
        for f in "$PROBE_ASSET/$ASSET_NAME" "$PROBE_ASSET/$ASSET_NAME.sha256"; do
            if [[ ! -s "$f" ]]; then
                echo "probe: PROBE_ASSET=$PROBE_ASSET has no $(basename "$f") (the release asset and the checksum install.sh refuses to install without)" >&2
                exit 1
            fi
        done
        cp "$PROBE_ASSET/$ASSET_NAME" "$PROBE_ASSET/$ASSET_NAME.sha256" "$workdir/release/"
        echo "probe: installed track — using the asset in $PROBE_ASSET"
    else
        echo "probe: installed track — building the asset $under_test would release, on $RELEASE_BUILDER_IMAGE"
        cache_args=()
        if [[ "${PROBE_RELEASE_CACHE:-1}" = 1 ]]; then
            # Warm state only: a toolchain, a registry, two target dirs. cargo's
            # fingerprints decide what rebuilds, and the extracted workflow step
            # itself asserts `nros source-stamp` against the checked-out tree,
            # so a stale binary cannot ship out of the cache silently.
            # The two target dirs mount at /cache and build-release-asset.sh
            # links them into the clone, because a clone refuses a destination
            # that already has volumes mounted inside it.
            cache_args=(
                -v nros-probe-release-cargo:/root/.cargo
                -v nros-probe-release-rustup:/root/.rustup
                -v nros-probe-release-target-cli:/cache/target-cli
                -v nros-probe-release-target-resolve:/cache/target-resolve
            )
        fi
        docker run --rm \
            --name "nros-probe-release-builder-$$" \
            -v "$git_dir:/nano-ros-git:ro" \
            -v "$workdir/release-steps.sh:/probe/release-steps.sh:ro" \
            -v "$SCRIPT_DIR/build-release-asset.sh:/probe/build-release-asset.sh:ro" \
            -v "$workdir/release:/out" \
            ${cache_args[@]+"${cache_args[@]}"} \
            -v "$SCRIPT_DIR/commit-under-test.sh:/probe/commit-under-test.sh:ro" \
            -e PROBE_COMMIT="$under_test" \
            -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
            ${CARGO_BUILD_JOBS:+-e "CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS"} \
            "$RELEASE_BUILDER_IMAGE" \
            bash /probe/build-release-asset.sh
    fi
    # PROBE_ASSET_OUT=<dir>: stop after the asset — the weekly platform lane
    # builds it ONCE and hands it to one job per chapter (PROBE_ASSET), rather
    # than paying the release build per platform.
    if [[ -n "${PROBE_ASSET_OUT:-}" ]]; then
        mkdir -p "$PROBE_ASSET_OUT"
        cp "$workdir/release/$ASSET_NAME" "$workdir/release/$ASSET_NAME.sha256" "$PROBE_ASSET_OUT/"
        echo "probe: asset -> $PROBE_ASSET_OUT (PROBE_ASSET_OUT set; no user container run)"
        exit 0
    fi
    # The installer a user curls — the branch's own, so the asset and the
    # script that unpacks it come from one commit.
    git -C "$REPO_ROOT" show "$under_test:scripts/install.sh" >"$workdir/release/install.sh"
    # The index — issue 1304. A released `nros` FETCHES its index from `main`
    # (RFC-0097 D5), and the commit under test is not `main` yet: without this,
    # the probe would provision against whatever `main` declares today and a
    # change to the index would go untested until after it merged. The
    # commit's own index stands in for "the index as of this release", through
    # the CLI's own documented knob — the same substitution the curl line
    # makes for install.sh, and nothing the user types changes.
    git -C "$REPO_ROOT" show "$under_test:nros-sdk-index.toml" >"$workdir/release/nros-sdk-index.toml"

    echo "probe: installed track — user container $PROBE_IMAGE, mounting the asset and nothing else"
    # No repo mount, no git dir, no PROBE_COMMIT: the user container sees the
    # asset directory and the probe script, and verify-installed-first-project.sh
    # asserts that nothing else resembling a nano-ros root reached it.
    # `--entrypoint ''`: the ros:humble image's entrypoint sources ROS into
    # EVERY command, which would make the whole chapter — setup and build too —
    # run in a ROS-sourced shell. The chapters source ROS in the steps that use
    # it (the router), so the probe does exactly that and no more.
    user_args=(
        --entrypoint ''
        -v "$workdir/probe.sh:/probe.sh:ro"
        -v "$workdir/release:$RELEASE_MOUNT:ro"
        -e PROBE_SHELL="$PROBE_SHELL"
        -e PROBE_PLATFORM="$PROBE_PLATFORM"
        -e PROBE_BOARD="$PROBE_BOARD"
        -e NROS_INDEX_URL="file://$RELEASE_MOUNT/nros-sdk-index.toml"
        -w /root
    )
    # The twin's secret, passed BY NAME: docker reads the value from this
    # environment, so it never appears in an argv or a log.
    if [[ -n "$NROS_TWIN_SECRET" ]]; then
        user_args+=(-e "$NROS_TWIN_SECRET")
    fi
    if [[ "$PROBE_OFFLINE" != 1 ]]; then
        docker run "${rm_flag[@]}" --name "nros-bootstrap-probe-$$" "${user_args[@]}" \
            "$PROBE_IMAGE" \
            sh -c "$install_shim && \"\$PROBE_SHELL\" /probe.sh"
        exit 0
    fi
    # phase-523 W4 (RFC-0116 industrial) — the offline install, as the book's
    # contract states it (vendored-tree.md "Air-gapped / mirrored CI"): the
    # release asset is mirrored (the read-only mount), the index is a local
    # copy, and NROS_HOME is the cache a networked run filled.
    #   Stage 1, online: the chapter as written, with ~/.nros on a volume.
    #   Stage 2, `--network none`: a fresh project from the same chapter, on a
    #   commit of the stage-1 container (the host's system packages, which an
    #   air-gapped host has from its own mirror) with the same store volume and
    #   NROS_OFFLINE=1. Everything stage 1 left in /root except what the book
    #   says to cache is removed first, so stage 2 rebuilds from the caches, not
    #   from a build tree: NROS_HOME, and the Rust toolchain's homes, which
    #   `nros setup` leaves where rustup puts them (issue 2197).
    # A step that still reaches for the network fails stage 2 on its own line.
    offline_store="nros-probe-offline-store-$$"
    offline_base="nros-probe-offline-base:$$"
    offline_cleanup() {
        docker rm -f "nros-probe-offline-stage1-$$" >/dev/null 2>&1 || true
        docker rmi "$offline_base" >/dev/null 2>&1 || true
        docker volume rm "$offline_store" >/dev/null 2>&1 || true
    }
    trap 'offline_cleanup; rm -rf "$workdir"' EXIT
    echo "probe: offline track — stage 1 (online): stage the asset and the SDK store"
    docker run --name "nros-probe-offline-stage1-$$" "${user_args[@]}" \
        -v "$offline_store:/root/.nros" \
        "$PROBE_IMAGE" \
        sh -c "$install_shim && \"\$PROBE_SHELL\" /probe.sh"
    docker commit "nros-probe-offline-stage1-$$" "$offline_base" >/dev/null
    docker rm "nros-probe-offline-stage1-$$" >/dev/null
    echo "probe: offline track — stage 2 (--network none): the same chapter from the staged store"
    docker run --rm --name "nros-probe-offline-stage2-$$" --network none "${user_args[@]}" \
        -v "$offline_store:/root/.nros" \
        -e NROS_OFFLINE=1 \
        "$offline_base" \
        sh -c "find /root -mindepth 1 -maxdepth 1 ! -name .nros ! -name .cargo ! -name .rustup -exec rm -rf {} + \
            && \"\$PROBE_SHELL\" /probe.sh"
    echo "probe: offline track — PASS: the chapter reached its output line with no network"
    exit 0
fi

docker run "${rm_flag[@]}" \
    --name "nros-bootstrap-probe-$$" \
    -v "$git_dir:/nano-ros-src:ro" \
    -v "$workdir/probe.sh:/probe.sh:ro" \
    -e PROBE_COMMIT="$PROBE_COMMIT" \
    -e PROBE_CLONE_URL="$PROBE_CLONE_URL" \
    -e PROBE_SHELL="$PROBE_SHELL" \
    -w /root \
    "$PROBE_IMAGE" \
    sh -c "$install_shim \
        && printf '[safe]\n\tdirectory = *\n' >/root/.gitconfig \
        && \"\$PROBE_SHELL\" /probe.sh"
