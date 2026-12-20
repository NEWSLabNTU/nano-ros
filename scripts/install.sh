#!/usr/bin/env sh
# Install the `nros` CLI without a nano-ros checkout — phase-431 W4.
#
#   curl -fsSL https://raw.githubusercontent.com/nano-ros-project/nano-ros/main/scripts/install.sh | sh
#
# WHY THIS IS NOT `scripts/bootstrap.sh --download`
#
# The obvious shape was "bootstrap downloads by default, `--from-source` opts
# out". It is not implementable, and the reason is worth stating because it
# looks like a preference and is not:
#
#   * `bootstrap.sh` lives IN a checkout, so its download would land a released
#     binary on a contributor's PATH next to that checkout's sources;
#   * a released binary run against a nano-ros checkout is refused by
#     `refuse_if_foreign_to_workspace` (W1) and reported as a FAIL by
#     `just doctor` (W2) — both deliberately;
#   * and it cannot BE the checkout's binary either: `nros source-stamp`
#     compares against the sources it was built from, so a release from another
#     commit reads stale the moment it is copied into `packages/cli/target/`.
#
# That is RFC-0090's thesis rather than an inconvenience: the release is for
# people building THEIR workspace, and inside nano-ros itself the tree's own
# build is the only correct binary. So the two front doors split by AUDIENCE:
#
#   scripts/bootstrap.sh   in a checkout   -> builds from source (contributors)
#   scripts/install.sh     anywhere        -> downloads a release (users)
#
# This script therefore never touches a checkout. It installs into the SDK
# store — the same `<store>/<tool>/<version>/` layout `nros setup` writes — and
# points `$NROS_HOME/bin/nros` at the newest installed version, which is the
# "one command" promise (phase-431 W3).
#
# POSIX sh on purpose: it runs from a curl pipe on a machine with nothing
# provisioned, so bash is not assumed. No `nros` is assumed either, which is the
# bootstrap paradox this script exists to break.

set -eu

REPO="${NROS_INSTALL_REPO:-nano-ros-project/nano-ros}"
NROS_HOME="${NROS_HOME:-$HOME/.nros}"
STORE="$NROS_HOME/sdk"
BIN="$NROS_HOME/bin"
VERSION="${NROS_INSTALL_VERSION:-latest}"
# The release channel (RFC-0148): `stable`, the default, is GitHub's newest
# non-prerelease; `nightly` is the rolling `nros-nightly` prerelease, whose
# assets are replaced every night. A channel install records it in
# `$NROS_HOME/channel`, which `nros self update` and `nros setup` read.
CHANNEL="${NROS_INSTALL_CHANNEL:-}"
# The releases tree the channel and version URLs are built under. Overriding it
# names a mirror of GitHub's `releases/` layout (and is how the tests serve one
# over loopback); the checksum stays mandatory.
RELEASES="${NROS_INSTALL_RELEASES_URL:-}"

die() {
    echo "nros-install: $*" >&2
    exit 1
}

need() {
    command -v "$1" >/dev/null 2>&1 || die "$1 is required and not on PATH."
}

# The usage text cites no ids; the contributor split is RFC-0090, phase-431 W1/W2.
usage() {
    cat <<'EOF'
Install the `nros` CLI.

  install.sh [--channel stable|nightly] [--version <v>] [--dry-run | --check]

  --channel <c>   `stable` (default): the newest release.
                  `nightly`: the newest nightly build. Recorded in
                  $NROS_HOME/channel for `nros self update`.
  --version <v>   install this release (overrides the channel)
  --dry-run       print what would happen, change nothing
  --check         say whether the release this would install differs from
                  the one $NROS_HOME/bin/nros runs (by checksum), and change
                  nothing
  -h, --help      this message

Environment:
  NROS_HOME             install root (default ~/.nros)
  NROS_INSTALL_VERSION  same as --version
  NROS_INSTALL_CHANNEL  same as --channel
  NROS_INSTALL_RELEASES_URL  a mirror of the GitHub `releases/` tree to build
                        the channel and version URLs under (default
                        https://github.com/<repo>/releases)
  GH_TOKEN, GITHUB_TOKEN  a GitHub token, sent (as a header, never on the
                        command line) only to github.com, for its rate limits;
                        never to a mirror or an explicit URL
  NROS_INSTALL_REPO     the GitHub repo to fetch from
  NROS_INSTALL_URL      fetch this exact asset instead (a mirror, an air-gapped
                        copy, a test server). Its `.sha256` must sit beside it
                        and is still REQUIRED; only the scheme restriction is
                        relaxed, because an operator naming a URL has chosen it

Contributors want scripts/bootstrap.sh instead: inside a nano-ros checkout the
tree's own build is the only correct binary.
EOF
}

DRY=0
CHECK=0
while [ $# -gt 0 ]; do
    case "$1" in
        --version) VERSION="${2:?--version needs a value}"; shift 2 ;;
        --version=*) VERSION="${1#--version=}"; shift ;;
        --channel) CHANNEL="${2:?--channel needs a value}"; shift 2 ;;
        --channel=*) CHANNEL="${1#--channel=}"; shift ;;
        --dry-run) DRY=1; shift ;;
        --check) CHECK=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown argument: $1 (try --help)" ;;
    esac
done

# No `--channel`: the channel this installation is on, so re-running the
# one-line installer keeps a nightly user on nightly. `--channel stable` is how
# one leaves it. The file is read as strictly as `nros` reads it (one word, an
# optional trailing newline); anything else is refused, never guessed at.
# A channel read from the file is not written back: only a channel someone
# chose (`--channel`, `NROS_INSTALL_CHANNEL`) or a first install records one.
channel_from_file=0
if [ -z "$CHANNEL" ] && [ -e "$NROS_HOME/channel" ]; then
    recorded="$(cat "$NROS_HOME/channel")" \
        || die "could not read $NROS_HOME/channel"
    case "$recorded" in
        stable|nightly) CHANNEL="$recorded"; channel_from_file=1 ;;
        *) die "$NROS_HOME/channel holds '$recorded', which is not a channel: expected 'stable' or 'nightly'.
Choose one:  --channel stable" ;;
    esac
fi
case "${CHANNEL:-stable}" in
    stable|nightly) ;;
    *) die "unknown channel \`$CHANNEL\`: the channels are \`stable\` and \`nightly\`." ;;
esac

# The host key `nros-sdk-index.toml` uses (`sdk_index::host_key`): `<os>-<arch>`
# with aarch64 spelled arm64. Linux only for now — the tree defers macOS
# support, so an asset for it would be a support claim we do not make.
os="$(uname -s)"
arch="$(uname -m)"
case "$os" in
    Linux) os_key=linux ;;
    Darwin) die "macOS is not supported yet (the tree defers it).
Build from source instead:  git clone https://github.com/$REPO && cd nano-ros && ./scripts/bootstrap.sh" ;;
    *) die "unsupported host OS: $os" ;;
esac
case "$arch" in
    x86_64|amd64) arch_key=x86_64 ;;
    aarch64|arm64) arch_key=arm64 ;;
    *) die "unsupported host architecture: $arch" ;;
esac
HOST="$os_key-$arch_key"

need curl
need tar
need uname
# `.tar.zst` needs the external `zstd` binary — tar shells out to it, and a
# host without it fails DEEP inside tar with "zstd: Cannot exec", after the
# download. Same probe-before-downloading rule as `sdk_store::execute` (issue
# 0385), for the same reason: the error must name the missing package.
command -v zstd >/dev/null 2>&1 || die "the release is zstd-compressed and \`zstd\` is not on PATH.
Install it:  apt-get install zstd   |   dnf install zstd   |   pacman -S zstd   |   brew install zstd"
if command -v sha256sum >/dev/null 2>&1; then
    sha_cmd="sha256sum"
elif command -v shasum >/dev/null 2>&1; then
    sha_cmd="shasum -a 256"
else
    die "need sha256sum or shasum to verify the download."
fi

# Resolve the release. `latest` follows GitHub's own redirect rather than
# parsing the API, so this needs no token and no jq.
# An explicit URL wins over the release-name construction. `--proto '=https'`
# is dropped for it and ONLY for it: the default is a URL this script chose, so
# it holds the line; a URL the operator typed is one they picked, and refusing
# their `http://` mirror would just push them to `curl | tar` with no checksum
# at all. The checksum stays mandatory either way.
#
# Precedence: an explicit URL, then an explicit version, then the channel. The
# channel is RECORDED only when it chose the asset; installing one version
# pinned by hand leaves the recorded channel as it was.
if [ -n "$RELEASES" ]; then
    proto_args=""
else
    RELEASES="https://github.com/$REPO/releases"
    proto_args="--proto =https --tlsv1.2"
fi
record_channel=""
if [ -n "${NROS_INSTALL_URL:-}" ]; then
    url="$NROS_INSTALL_URL"
    label="$url"
    proto_args=""
elif [ "$VERSION" != latest ]; then
    url="$RELEASES/download/nros-$VERSION/nros-$HOST.tar.zst"
    label="$VERSION"
elif [ "${CHANNEL:-stable}" = nightly ]; then
    url="$RELEASES/download/nros-nightly/nros-$HOST.tar.zst"
    label="the newest nightly"
    record_channel=nightly
else
    url="$RELEASES/latest/download/nros-$HOST.tar.zst"
    label="the newest release"
    record_channel=stable
fi
sha_url="$url.sha256"

# A GitHub token, for GitHub's rate limits. Sent only to the URL this script
# chose on github.com (`proto_args` is set exactly then): a mirror or an
# explicit URL is somebody else's server. It travels on curl's stdin as a
# header (`-H @-`), so it is never in argv for `ps` to show, and nothing here
# prints it. curl drops it on a redirect to another host.
gh_token="${GH_TOKEN:-${GITHUB_TOKEN:-}}"
send_token=0
[ -n "$gh_token" ] && [ -n "$proto_args" ] && send_token=1
# The version a release under <base> carries, read from its SBOM (`gen-sbom.py`:
# `metadata.component.version`, the first "version" key after "metadata" in its
# sorted, indented JSON), or nothing. Plain downloads only, so it also works on
# a mirror; used for advice, never to choose what to install.
release_version() { # <base URL of a release's assets>
    # shellcheck disable=SC2086  # proto_args is a deliberate word-split
    get -fsSL $proto_args "$1/nros-$HOST.cdx.json" 2>/dev/null | awk '
        /"metadata": / { m = 1 }
        m && /"version": *"/ {
            sub(/.*"version": *"/, ""); sub(/".*/, ""); print; exit
        }'
}
get() { # curl arguments…
    if [ "$send_token" = 1 ]; then
        printf 'Authorization: Bearer %s\n' "$gh_token" | curl -H @- "$@"
    else
        curl "$@"
    fi
}

# `--check`: compare the release this would install with the one the front
# runs, by the checksum each install records in its prefix's
# `.nros-provenance`. One download of the `.sha256`; nothing changes.
if [ "$CHECK" = 1 ]; then
    # shellcheck disable=SC2086  # proto_args is a deliberate word-split
    # A pipe's status is its last command's, so an empty answer is how a
    # failed fetch shows here.
    newest="$(get -fsSL $proto_args "$sha_url" | cut -d' ' -f1)"
    [ -n "$newest" ] || die "could not read a checksum from $sha_url, so there is nothing to compare."
    front="$(readlink "$BIN/nros" 2>/dev/null || true)"
    if [ -z "$front" ]; then
        echo "nros-install: nothing is installed at $BIN/nros; $label would be."
        exit 0
    fi
    installed_prefix="$(dirname "$(dirname "$front")")"
    installed_ver="$(basename "$installed_prefix")"
    installed_sha="$(sed -n 's/^sha256 = "\(.*\)"$/\1/p' "$installed_prefix/.nros-provenance" 2>/dev/null || true)"
    if [ -z "$installed_sha" ]; then
        echo "nros-install: $installed_ver ($installed_prefix) records no checksum, so it cannot be compared with $label."
    elif [ "$installed_sha" = "$newest" ]; then
        echo "nros-install: up to date: $label is the installed $installed_ver."
    else
        echo "nros-install: $label differs from the installed $installed_ver; \`nros self update\` installs it."
    fi
    exit 0
fi

echo "nros-install: $label for $HOST"
echo "nros-install:   from $url"
echo "nros-install:   into $STORE/nros/<version>, fronted at $BIN/nros"
if [ -n "$record_channel" ]; then
    if [ "$channel_from_file" = 1 ]; then
        echo "nros-install:   channel: $record_channel (from $NROS_HOME/channel)"
    else
        echo "nros-install:   channel: $record_channel (recorded in $NROS_HOME/channel)"
    fi
fi
if [ "$DRY" = 1 ]; then
    echo "nros-install: (--dry-run: nothing changed)"
    exit 0
fi

tmp="$(mktemp -d "${TMPDIR:-/tmp}/nros-install.XXXXXX")"
# shellcheck disable=SC2064  # expand $tmp now, on purpose
trap "rm -rf '$tmp'" EXIT INT TERM

# shellcheck disable=SC2086  # proto_args is a deliberate word-split
if ! http_code="$(get -fsSL $proto_args -w '%{http_code}' -o "$tmp/nros.tar.zst" "$url")"; then
    # The rolling nightly exists only once the nightly build has published one;
    # until then its URL is a 404, which deserves a sentence, not curl's code.
    # Only a 404 means that: a dropped network is still "could not download".
    if [ "$record_channel" = nightly ] && [ "$http_code" = 404 ]; then
        die "no nightly published yet; stay on stable or retry after the next nightly.
To stay on stable:  --channel stable"
    fi
    # A dated nightly is deleted after about 30 days (RFC-0148 D1, phase-595
    # W3), so a pin to one goes 404. Name what to move the pin to.
    case "$VERSION" in
        nightly-*)
            if [ "$http_code" = 404 ]; then
                newest_nightly="$(release_version "$RELEASES/download/nros-nightly")"
                newest_stable="$(release_version "$RELEASES/latest/download")"
                die "$VERSION is not published: nightlies are kept about 30 days, so it was
probably pruned. Move the pin to a release that exists:
  newest nightly: ${newest_nightly:-(none found under $RELEASES)}
  newest stable:  ${newest_stable:-(none found under $RELEASES)}
Releases are listed at https://github.com/$REPO/releases"
            fi
            ;;
    esac
    die "could not download $url (HTTP ${http_code:-none})

Releases are listed at https://github.com/$REPO/releases -- check that the
version exists and has an asset for this host. A host with no asset can build
nros from source:
  git clone https://github.com/$REPO && cd nano-ros && ./scripts/bootstrap.sh"
fi

# The checksum is REQUIRED, not best-effort. An asset served over a hijacked
# CDN and an asset that arrived intact look identical to `tar`, and this script
# is run from a curl pipe by someone who cannot inspect what it fetched.
# shellcheck disable=SC2086
get -fsSL $proto_args -o "$tmp/nros.sha256" "$sha_url" \
    || die "release asset has no .sha256 beside it — refusing to install unverified.
This is a release-side defect; report it against $REPO."
want="$(cut -d' ' -f1 <"$tmp/nros.sha256")"
got="$($sha_cmd "$tmp/nros.tar.zst" | cut -d' ' -f1)"
[ -n "$want" ] || die "empty checksum in $sha_url"
[ "$want" = "$got" ] || die "checksum MISMATCH for nros-$HOST.tar.zst
  expected $want
  got      $got
Refusing to install. Retry; if it persists, report it against $REPO."

mkdir -p "$tmp/unpack"
tar -xf "$tmp/nros.tar.zst" -C "$tmp/unpack"
# The asset is prefix-rooted (`bin/nros`), the mirror shape every other dist in
# `nros-sdk-index.toml` uses, so it lands in the store unchanged.
[ -x "$tmp/unpack/bin/nros" ] || die "the archive has no bin/nros — wrong asset?"

# The version names a STORE PREFIX, so it has to be the one the SDK index uses
# for `[tool.nros]` (`0.5.0-nros1`) — not the crate version `nros --version`
# prints (`0.5.0`). They differ by the `-nrosN` repackaging counter, and getting
# it wrong means `nros setup --tool nros` later installs a SECOND copy of the
# same binary under the other name.
#
# So the asset carries it, written by the release workflow from the index
# (phase-431 W5), and this reads it rather than deriving it. Not from the URL:
# `latest` has no version in it, and a filename is a claim while a file inside
# the artifact is the artifact.
if [ -f "$tmp/unpack/share/nros/VERSION" ]; then
    ver="$(tr -d ' \t\r\n' <"$tmp/unpack/share/nros/VERSION")"
else
    # A pre-W5 asset. Fall back to the binary's own answer and SAY SO, because
    # the prefix will then not match what the index pins.
    ver="$("$tmp/unpack/bin/nros" --version 2>/dev/null | awk '{print $NF}')"
    echo "nros-install: WARNING: this asset carries no share/nros/VERSION;" >&2
    echo "nros-install:   using \`nros --version\` ($ver), which may not match the" >&2
    echo "nros-install:   store version \`[tool.nros]\` pins." >&2
fi
[ -n "$ver" ] || die "the downloaded binary does not run on this host (\`nros --version\` printed nothing)."
prefix="$STORE/nros/$ver"

if [ -d "$prefix" ]; then
    echo "nros-install: $ver already installed at $prefix — refreshing"
    rm -rf "$prefix"
fi
mkdir -p "$prefix"
# `cp -a .` rather than `mv`: the temp dir may be on another filesystem.
(cd "$tmp/unpack" && tar -cf - .) | (cd "$prefix" && tar -xf -)
cat >"$prefix/.nros-provenance" <<EOF
kind = "prebuilt"
version = "$ver"
sha256 = "$want"
EOF

# A nightly installed by URL or by version into a store that has no channel
# recorded and no stable `nros` would front NOTHING: `sdk-front` reads the
# missing channel file as stable, and the store has no stable version, so the
# install succeeded and the front failed. That is how the first nightly
# prerelease died in its own install probe, and a user running
# `install.sh --version nightly-<date>` on a fresh host met the same thing.
# Only the NIGHTLY channel can front such a store, so record it. Nothing here
# moves a channel somebody chose: an existing channel file, or any stable
# `nros` already in the store, leaves the rule above ("a version or URL records
# nothing") as it was.
if [ -z "$record_channel" ] && [ ! -e "$NROS_HOME/channel" ]; then
    case "$ver" in
        nightly-*)
            stable_installed=""
            for d in "$STORE/nros"/*/; do
                [ -d "$d" ] || continue
                case "$(basename "$d")" in
                    nightly-*) ;;
                    *) stable_installed=1 ;;
                esac
            done
            if [ -z "$stable_installed" ]; then
                record_channel=nightly
                echo "nros-install:   channel: nightly (recorded in $NROS_HOME/channel: no stable nros is installed)"
            fi
            ;;
    esac
fi

# Record the channel BEFORE fronting: `sdk-front` fronts the newest release on
# the RECORDED channel, so recording it afterwards left a first `--channel
# nightly` install fronting stable (or nothing) until the next one. If the
# fronting below then fails, the record stays: the release is installed, and
# the user did choose this channel.
if [ -n "$record_channel" ] && [ "$channel_from_file" = 0 ]; then
    printf '%s\n' "$record_channel" >"$NROS_HOME/channel.tmp" \
        && mv "$NROS_HOME/channel.tmp" "$NROS_HOME/channel" \
        || die "installed $ver, but could not record the channel in $NROS_HOME/channel."
fi

# Point `$NROS_HOME/bin/nros` at the newest installed version — through the
# binary's own `sdk-front`, not a symlink written here. One implementation of
# "which version does `nros` mean" (phase-431 W3): a second one in shell is how
# the two come to disagree, and this script would be the one that is wrong,
# because the store is what accumulates.
# `--front` because there is no index yet: a user installing `nros` outside a
# checkout has no `nros-sdk-index.toml` until this install finishes. The path is
# the one input the binary cannot supply itself; WHICH version gets linked is
# still `front_newest`'s decision, reading the store.
#
# phase-447 A1 — `bin/nros-launch-resolve` is fronted TOO, when the asset
# carries one. It is a second binary, not part of the SDK root, and
# `model_location::launch_resolver_bin`'s installed rung is literally
# `$NROS_HOME/bin/nros-launch-resolve` — so without this link every workspace
# configure dies at `nros dev codegen entry` with a remedy naming a checkout the
# user does not have. Measured against a staged prefix: the SDK root resolves,
# cmake gets as far as the entry package, and stops there.
#
# CONDITIONAL because `front_newest` refuses a declared path that is absent, and
# an asset predating this line has no resolver — fronting it unconditionally
# would turn "an older release, installed" into "an older release, uninstallable".
front_args="--front bin/nros"
if [ -x "$prefix/bin/nros-launch-resolve" ]; then
    front_args="$front_args --front bin/nros-launch-resolve"
fi
# phase-517 W17 — the build profiler, on the same terms: an asset from
# `0.6.0-nros4` or older does not carry it.
if [ -x "$prefix/bin/nros-build-profile" ]; then
    front_args="$front_args --front bin/nros-build-profile"
fi
# This script ships with the release it installs, so it starts that release's
# binary as a launcher of the same release would: with the marker, and with
# the launcher handshake (`NROS_LAUNCHER_PROTOCOL`, the launcher crate's
# `LAUNCHER_PROTOCOL`). Without the handshake a release whose toolchain needs
# a newer launcher would refuse its own installer. A test in nros-cli-core
# holds this number equal to the crate's.
launcher_protocol=1
# shellcheck disable=SC2086
# Word-splitting is intended: $front_args is a flag list built above.
# NROS_TOOLCHAIN_DISPATCH names this release as the one meant to answer:
# without it, an install run from inside a project pinned to another release
# had the new binary hand `sdk-front` to THAT release, an older one fronting
# (or failing to front) a newer one. `nros self update` runs from exactly there.
NROS_TOOLCHAIN_DISPATCH="$ver" NROS_LAUNCHER_PROTOCOL="$launcher_protocol" \
    NROS_LAUNCHER_VERSION="install.sh $ver" "$prefix/bin/nros" sdk-front nros $front_args >/dev/null \
    || die "installed $ver at $prefix, but could not front it at $BIN/nros (see above)."

echo "nros-install: installed $ver"
echo "nros-install:   $prefix"
echo "nros-install:   $BIN/nros -> $(readlink "$BIN/nros" 2>/dev/null || echo "$prefix/bin/nros")"

case ":$PATH:" in
    *":$BIN:"*) ;;
    *)
        echo ""
        echo "nros-install: $BIN is not on your PATH. Add it:"
        echo "    export PATH=\"$BIN:\$PATH\""
        ;;
esac
echo ""
echo "nros-install: next →  nros setup <board>    (e.g. \`nros setup linux\`)"
echo "nros-install:         nros new <name>       scaffold a project"

# phase-569 W4 — the line that turns on `<Tab>` completion, for the user's
# shell (`$SHELL`). Nothing is printed for a shell `nros` does not complete in.
if completion=$(NROS_TOOLCHAIN_DISPATCH="$ver" NROS_LAUNCHER_PROTOCOL="$launcher_protocol" \
    NROS_LAUNCHER_VERSION="install.sh $ver" "$prefix/bin/nros" completions 2>/dev/null); then
    echo ""
    printf '%s\n' "$completion" | while IFS= read -r l; do
        echo "nros-install: $l"
    done
fi
