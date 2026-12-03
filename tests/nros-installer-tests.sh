#!/usr/bin/env bash
# phase-431 W4 — `scripts/install.sh` must INSTALL, and must REFUSE.
#
# This is the script a user runs from a curl pipe on a machine with nothing
# provisioned, which makes its refusals the interesting half: a corrupted or
# unsigned asset that installs anyway is worse than one that fails, because the
# binary it leaves behind emits code into someone's workspace. A check nobody
# has watched fail is a check nobody has evidence still works.
#
# Everything is served from a LOOPBACK http server over a tarball built here
# from the checkout's own `nros`, so the test needs no release to exist and
# reaches no network. That is also why `NROS_INSTALL_URL` relaxes the scheme
# restriction — see the comment beside it in the script.
#
#   1. happy path       -> installed at <store>/nros/<version>, fronted, runs
#   2. version pinning  -> the prefix comes from the asset's share/nros/VERSION,
#                          not from `nros --version` (they differ by `-nrosN`)
#   3. bad checksum     -> refuses, and installs NOTHING
#   4. absent .sha256   -> refuses (unverified is not a fallback)
#   5. no asset at all  -> refuses, naming the source build as the way forward
#   6. manifest read    -> the INSTALLED binary reads share/nros/manifest.toml
#                          back out of its prefix (RFC-0097 D7); no component
#                          version is ever parsed out of an asset or dir name
#   7. codegen delta    -> `nros pin` across two installed toolchains: equal
#                          codegen re-emits nothing and does not warn; a
#                          different one warns, names `nros configure`, and (under
#                          --dry-run) has written nothing when it does
#   8. pre-W2 asset     -> VERSION alone still installs, and the binary reports
#                          that the release declares nothing rather than guessing
set -uo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# issue 0726 — `nros_grep_q` exits 2 when grep itself fails to run, so a forked
# grep that could not start under a parallel fan-out cannot be read here as
# "the installer did not print that". Every assertion below is about the
# ABSENCE of a string, which is exactly the shape that conflation corrupts.
# shellcheck source=scripts/lib/grep-q.sh
source "$root/scripts/lib/grep-q.sh"
installer="$root/scripts/install.sh"
# shellcheck source=scripts/build/cargo.sh
source "$root/scripts/build/cargo.sh"
cli="$(nros_cli_bin --checkout-only)" || cli=""   # issue 1850

FAILURES=0
fail() { echo "FAIL: $*" >&2; FAILURES=$((FAILURES + 1)); }
ok() { echo "  [OK] $*"; }
# For an arm whose assertions are a straight sequence rather than an if/else:
# `ok` after a `fail` would print a pass line for an arm that failed, which is
# exactly the shape `check-no-vacuous-tests` exists to stop one level up.
arm_start() { _arm_failures="$FAILURES"; }
arm_ok() { [ "$FAILURES" -eq "$_arm_failures" ] && ok "$*"; }

[ -n "$cli" ] || { echo "SKIP: no in-tree nros (just setup-cli)" >&2; exit 0; }
for tool in python3 curl tar zstd; do
    command -v "$tool" >/dev/null || { echo "SKIP: $tool not on PATH" >&2; exit 0; }
done

tmp="$(mktemp -d "${TMPDIR:-/tmp}/nros-installer-test.XXXXXX")"
srv_pid=""
cleanup() {
    [ -n "$srv_pid" ] && kill "$srv_pid" 2>/dev/null
    rm -rf "$tmp"
}
trap cleanup EXIT INT TERM

# Build the asset in the shape a release has: prefix-rooted, with the store
# version beside the binary — and, since RFC-0097 D7, the manifest that records
# what the release is MADE OF.
#
# The manifest is stamped by the same verb `release-nros.yml` calls, so this
# exercises the real emit path rather than a hand-written imitation of it: the
# `codegen` number comes from the binary's own constant, which is the property
# that makes the release-time equality check meaningful.
mkdir -p "$tmp/serve" "$tmp/rel/bin" "$tmp/rel/share/nros"
cp "$cli" "$tmp/rel/bin/nros"
echo "9.9.9-nros7" >"$tmp/rel/share/nros/VERSION"
# The codegen number the PACKAGED binary emits, read here rather than inside
# arm 6. Arm 7 needs it, and under `set -u` a value defined only on arm 6's
# success branch takes the whole script down when an EARLIER arm failed — one
# broken arm would then hide every arm after it, which is the reverse of what a
# multi-arm test is for. Arm 6 still asserts the INSTALLED binary reports the
# same number, which is the claim that arm is about.
emitted="$("$cli" --codegen-version)"
"$cli" dev sdk manifest \
    --store-version 9.9.9-nros7 \
    --index 2026-09-10 \
    --nano-ros abc1234 \
    --write "$tmp/rel/share/nros/manifest.toml" >/dev/null \
    || { echo "SKIP: this nros has no \`toolchain manifest\` (rebuild: just setup-cli)" >&2; exit 0; }
tar --zstd -cf "$tmp/serve/nros-asset.tar.zst" -C "$tmp/rel" bin share
( cd "$tmp/serve" && sha256sum nros-asset.tar.zst >nros-asset.tar.zst.sha256 )

# A PRE-W2 asset: `share/nros/VERSION` and no manifest. That is a real state on
# any host that installed before D7 landed, and the installer must be
# indifferent to it — `install.sh` chooses the prefix from VERSION, in POSIX
# shell, before anything is unpacked, and must never need a TOML parser.
mkdir -p "$tmp/legacy/bin" "$tmp/legacy/share/nros"
cp "$cli" "$tmp/legacy/bin/nros"
echo "9.9.8-nros1" >"$tmp/legacy/share/nros/VERSION"
tar --zstd -cf "$tmp/serve/legacy-asset.tar.zst" -C "$tmp/legacy" bin share
( cd "$tmp/serve" && sha256sum legacy-asset.tar.zst >legacy-asset.tar.zst.sha256 )

# Port 0 lets the OS choose, so parallel runs of this test cannot collide — the
# fixed-port version of this file would have been a flake generator.
python3 -c '
import http.server, os, socketserver, sys, threading
os.chdir(sys.argv[1])
srv = socketserver.TCPServer(("127.0.0.1", 0), http.server.SimpleHTTPRequestHandler)
print(srv.server_address[1], flush=True)
srv.serve_forever()
' "$tmp/serve" >"$tmp/port" 2>/dev/null &
srv_pid=$!
port=""
for _ in $(seq 1 50); do
    port="$(cat "$tmp/port" 2>/dev/null)"
    [ -n "$port" ] && break
    sleep 0.1
done
[ -n "$port" ] || { echo "FAIL: loopback server never reported a port" >&2; exit 1; }
base="http://127.0.0.1:$port"

run_install() {
    local home="$1" url="$2"
    NROS_HOME="$home" NROS_INSTALL_URL="$url" sh "$installer" >"$home.log" 2>&1
}

# --- 1 + 2: it installs, at the version the ASSET names -------------------
home="$tmp/h1"
if run_install "$home" "$base/nros-asset.tar.zst"; then
    prefix="$home/sdk/nros/9.9.9-nros7"
    [ -x "$prefix/bin/nros" ] || fail "1: no binary at $prefix/bin/nros"
    [ -f "$prefix/.nros-provenance" ] || fail "1: no provenance marker"
    [ -L "$home/bin/nros" ] || fail "1: $home/bin/nros is not a symlink"
    [ "$(readlink "$home/bin/nros")" = "$prefix/bin/nros" ] \
        || fail "1: front link points at $(readlink "$home/bin/nros")"
    "$home/bin/nros" --codegen-version >/dev/null 2>&1 \
        || fail "1: the fronted binary does not run"
    # The whole point of arm 2: `nros --version` says 0.5.0, the asset says
    # 9.9.9-nros7, and the STORE must use the asset's — otherwise a later
    # `nros setup --tool nros` installs a second copy under the other name.
    [ -d "$prefix" ] || fail "2: prefix is not the asset's version"
    got="$(ls "$home/sdk/nros")"
    [ "$got" = "9.9.9-nros7" ] || fail "2: store holds [$got], not just the asset's version"
    ok "installs at the asset's version, fronts it, and it runs"
else
    fail "1: install failed
$(cat "$home.log")"
fi

# --- 3: a corrupted asset installs NOTHING --------------------------------
cp "$tmp/serve/nros-asset.tar.zst.sha256" "$tmp/serve/keep.sha256"
printf 'deadbeef  nros-asset.tar.zst\n' >"$tmp/serve/nros-asset.tar.zst.sha256"
home="$tmp/h2"
if run_install "$home" "$base/nros-asset.tar.zst"; then
    fail "3: a checksum mismatch INSTALLED"
else
    nros_grep_q "checksum MISMATCH" "$home.log" || fail "3: refused without naming the cause"
    [ -e "$home" ] && fail "3: refused but left $home behind"
    ok "a checksum mismatch refuses, and installs nothing"
fi
cp "$tmp/serve/keep.sha256" "$tmp/serve/nros-asset.tar.zst.sha256"

# --- 4: no checksum beside the asset is not a fallback --------------------
cp "$tmp/serve/nros-asset.tar.zst" "$tmp/serve/unsigned.tar.zst"
home="$tmp/h3"
if run_install "$home" "$base/unsigned.tar.zst"; then
    fail "4: an asset with no .sha256 INSTALLED"
else
    nros_grep_q "refusing to install unverified" "$home.log" \
        || fail "4: refused for the wrong reason"
    ok "an asset with no .sha256 refuses"
fi

# --- 5: nothing to download says what to do instead -----------------------
home="$tmp/h4"
if run_install "$home" "$base/absent.tar.zst"; then
    fail "5: a 404 INSTALLED"
else
    nros_grep_q "bootstrap.sh" "$home.log" \
        || fail "5: a missing release must name the source build as the way forward"
    ok "a missing release names the source build"
fi

# --- 6: the installed binary READS its own manifest, from the file ---------
# RFC-0097 D7's "read by the CLI, not parsed out of a filename": the asset is
# `nros-asset.tar.zst` and the prefix is `9.9.9-nros7`, so neither name carries
# a codegen number. The only place it can come from is share/nros/manifest.toml.
home="$tmp/h1"
installed="$home/sdk/nros/9.9.9-nros7/bin/nros"
if [ -x "$installed" ]; then
    arm_start
    [ "$("$installed" --codegen-version)" = "$emitted" ] \
        || fail "6: the installed binary emits a different codegen than the one packaged"
    "$installed" dev sdk manifest >"$tmp/read-back.txt" 2>&1
    nros_grep_q "^codegen = $emitted$" "$tmp/read-back.txt" \
        || fail "6: the installed binary does not read back its own codegen
$(cat "$tmp/read-back.txt")"
    nros_grep_q "^index = \"2026-09-10\"$" "$tmp/read-back.txt" \
        || fail "6: the manifest lost its index field in transit"
    arm_ok "the installed binary reads share/nros/manifest.toml back from the prefix"
else
    fail "6: arm 1 left no installed binary to read a manifest from"
fi

# --- 7: same codegen -> no re-emit; different codegen -> warns FIRST -------
# D7's acceptance, end to end through the real binary. The second toolchain is
# fabricated in the store rather than installed, because what is under test is
# the COMPARISON, and two releases that differ only in `codegen` cannot be built
# from one checkout.
arm_start
store="$home"
same="$store/sdk/nros/9.9.9-nros8"
newer="$store/sdk/nros/9.9.9-nros9"
mkdir -p "$same/share/nros" "$newer/share/nros"
"$cli" dev sdk manifest --store-version 9.9.9-nros8 --write "$same/share/nros/manifest.toml" >/dev/null
sed "s/^codegen = .*/codegen = $((emitted + 1))/" "$tmp/rel/share/nros/manifest.toml" \
    | sed 's/^version = .*/version = "9.9.9-nros9"/' >"$newer/share/nros/manifest.toml"

proj="$tmp/proj"
mkdir -p "$proj"
printf '[toolchain]\nversion = "9.9.9-nros7"\n' >"$proj/nros-toolchain.toml"

"$cli" pin --dir "$proj" --root "$store" --dry-run 9.9.9-nros8 >"$tmp/pin-same.txt" 2>&1 \
    || fail "7: \`nros pin\` failed
$(cat "$tmp/pin-same.txt")"
if nros_grep_q "warning" "$tmp/pin-same.txt"; then
    fail "7: two releases declaring the same codegen must not warn
$(cat "$tmp/pin-same.txt")"
fi
nros_grep_q "UNCHANGED" "$tmp/pin-same.txt" \
    || fail "7: the same-codegen verdict is not stated
$(cat "$tmp/pin-same.txt")"

"$cli" pin --dir "$proj" --root "$store" --dry-run 9.9.9-nros9 >"$tmp/pin-diff.txt" 2>&1 \
    || fail "7: \`nros pin\` failed on a codegen change
$(cat "$tmp/pin-diff.txt")"
nros_grep_q "^warning: codegen $emitted -> $((emitted + 1))" "$tmp/pin-diff.txt" \
    || fail "7: a codegen change did not warn
$(cat "$tmp/pin-diff.txt")"
nros_grep_q "nros configure" "$tmp/pin-diff.txt" \
    || fail "7: the warning does not name the remedy"
# And it warned BEFORE it would have acted: --dry-run wrote nothing.
nros_grep_q '9\.9\.9-nros7' "$proj/nros-toolchain.toml" \
    || fail "7: --dry-run moved the pin"
arm_ok "same codegen: no re-emit; different codegen: warns, names the remedy, writes nothing"

# --- 8: a pre-W2 asset still installs, and says what it cannot answer ------
home="$tmp/h5"
if run_install "$home" "$base/legacy-asset.tar.zst"; then
    # `arm_ok`, not `ok`: measured 2026-09-10 against the S2 mutation below —
    # with the "declares nothing" sentence removed, this arm printed its FAIL
    # line AND an `[OK]` line for the same arm. The exit code was still right,
    # so the lie was only in the transcript, which is the half a reader reads.
    arm_start
    legacy="$home/sdk/nros/9.9.8-nros1/bin/nros"
    [ -x "$legacy" ] || fail "8: an asset with no manifest did not install"
    "$legacy" dev sdk manifest >"$tmp/legacy-manifest.txt" 2>&1
    nros_grep_q "no share/nros/manifest.toml" "$tmp/legacy-manifest.txt" \
        || fail "8: a manifest-less release must SAY it declares nothing
$(cat "$tmp/legacy-manifest.txt")"
    arm_ok "a pre-RFC-0097 asset installs from VERSION alone, and declares nothing rather than guessing"
else
    fail "8: an asset with no manifest failed to install
$(cat "$home.log")"
fi

# --- 9: the release channel (RFC-0148) ------------------------------------
# Served as a mirror of GitHub's `releases/` tree (NROS_INSTALL_RELEASES_URL),
# so the channel URLs the installer builds are the ones it would build against
# GitHub: `latest/download/<asset>` for stable, `download/nros-nightly/<asset>`
# for the rolling nightly, `download/nros-<v>/<asset>` for a version.
case "$(uname -m)" in aarch64|arm64) h_arch=arm64 ;; *) h_arch=x86_64 ;; esac
asset="nros-linux-$h_arch.tar.zst"
mirror_put() { # <dir under the mirror>
    mkdir -p "$tmp/serve/rel-mirror/$1"
    cp "$tmp/serve/nros-asset.tar.zst" "$tmp/serve/rel-mirror/$1/$asset"
    cp "$tmp/serve/keep.sha256" "$tmp/serve/rel-mirror/$1/$asset.sha256"
}
mirror_put latest/download
mirror_put download/nros-9.9.9-nros7
releases="$base/rel-mirror"
channel_install() { # <home> [env…] — NROS_INSTALL_URL deliberately unset
    local home="$1"; shift
    env -u NROS_INSTALL_URL NROS_HOME="$home" NROS_INSTALL_RELEASES_URL="$releases" "$@" \
        sh "$installer" >"$home.log" 2>&1
}
arm_start
home="$tmp/c1"
if channel_install "$home" NROS_INSTALL_CHANNEL=beta; then
    fail "9: an unknown channel installed"
else
    nros_grep_q 'unknown channel `beta`' "$home.log" || fail "9: the refusal does not name the channel
$(cat "$home.log")"
    [ ! -e "$home/channel" ] || fail "9: a refused channel was recorded"
fi
home="$tmp/c2"
if channel_install "$home"; then
    [ "$(cat "$home/channel" 2>/dev/null)" = stable ] || fail "9: the default channel was not recorded as stable"
    [ -x "$home/sdk/nros/9.9.9-nros7/bin/nros" ] || fail "9: stable did not install from latest/download"
else
    fail "9: the stable channel failed
$(cat "$home.log")"
fi
home="$tmp/c3"
if channel_install "$home" NROS_INSTALL_CHANNEL=nightly; then
    fail "9: nightly installed with no nros-nightly release published"
else
    nros_grep_q "no nightly published yet; stay on stable or retry after the next nightly" "$home.log" \
        || fail "9: an unpublished nightly is not explained
$(cat "$home.log")"
    [ ! -e "$home/channel" ] || fail "9: an unpublished nightly was recorded"
fi
# Only a 404 is "not published": a server nobody answers on is a download
# failure, and saying "no nightly yet" there would send the user to wait.
home="$tmp/c3b"
if env -u NROS_INSTALL_URL NROS_HOME="$home" NROS_INSTALL_RELEASES_URL="http://127.0.0.1:9/releases" \
    NROS_INSTALL_CHANNEL=nightly sh "$installer" >"$home.log" 2>&1; then
    fail "9: nightly installed from a server that is not there"
else
    nros_grep_q "could not download" "$home.log" || fail "9: an unreachable server is not a download failure
$(cat "$home.log")"
    ! nros_grep_q "no nightly published yet" "$home.log" || fail "9: an unreachable server was called an unpublished nightly"
fi
mirror_put download/nros-nightly
home="$tmp/c4"
if channel_install "$home" NROS_INSTALL_CHANNEL=nightly; then
    [ "$(cat "$home/channel" 2>/dev/null)" = nightly ] || fail "9: the nightly channel was not recorded"
else
    fail "9: the published nightly did not install
$(cat "$home.log")"
fi
# The channel is sticky: a plain re-run of the installer (no --channel) stays
# on the recorded nightly; only an explicit `--channel stable` leaves it.
home="$tmp/c4"
# And it is not written back: the file keeps the mtime it had.
touch -d '2001-01-01 00:00:00' "$home/channel"
if channel_install "$home"; then
    [ "$(date -r "$home/channel" +%Y)" = 2001 ] || fail "9: a plain re-run rewrote the recorded channel"
    nros_grep_q "the newest nightly" "$home.log" || fail "9: a plain re-run did not install from the recorded nightly
$(cat "$home.log")"
    [ "$(cat "$home/channel")" = nightly ] || fail "9: a plain re-run switched the recorded nightly back to stable"
else
    fail "9: a plain re-run on the nightly channel failed
$(cat "$home.log")"
fi
home="$tmp/c4s"
mkdir -p "$home"; printf 'nightly\n' >"$home/channel"
if channel_install "$home" NROS_INSTALL_CHANNEL=stable; then
    [ "$(cat "$home/channel")" = stable ] || fail "9: --channel stable did not leave the nightly"
else
    fail "9: --channel stable from nightly failed
$(cat "$home.log")"
fi
# A recorded value that is not a channel is refused, never guessed at.
home="$tmp/c4b"
mkdir -p "$home"; printf 'beta\n' >"$home/channel"
if channel_install "$home"; then
    fail "9: a recorded non-channel was installed over"
else
    nros_grep_q "holds 'beta', which is not a channel" "$home.log" || fail "9: a bad channel file is not named
$(cat "$home.log")"
fi
# An explicit version, and an explicit URL, take precedence over the channel,
# and neither moves the recorded one.
home="$tmp/c4"
if channel_install "$home" NROS_INSTALL_CHANNEL=stable NROS_INSTALL_VERSION=9.9.9-nros7; then
    [ "$(cat "$home/channel")" = nightly ] || fail "9: a version install moved the recorded channel"
else
    fail "9: a version install under a channel failed
$(cat "$home.log")"
fi
if NROS_HOME="$home" NROS_INSTALL_CHANNEL=stable NROS_INSTALL_URL="$base/nros-asset.tar.zst" \
    sh "$installer" >"$home.log" 2>&1; then
    [ "$(cat "$home/channel")" = nightly ] || fail "9: a URL install moved the recorded channel"
else
    fail "9: a URL install under a channel failed
$(cat "$home.log")"
fi
arm_ok "channels: stable by default and recorded, nightly refused until published then recorded, an unknown channel refused, a version or URL wins and records nothing"

# --- 9c: a pin to a pruned nightly names where to move it (phase-595 W3) ----
# Nightlies are deleted after ~30 days, so `--version nightly-<date>` (what the
# launcher runs for a pinned nightly) can 404. The refusal names the newest
# nightly and the newest stable, read from each release's SBOM: written here by
# gen-sbom.py's own `document()`, so the installer's reader is held to the
# writer's layout rather than to a copy of it.
sbom_put() { # <dir under the mirror> <version>
    python3 -I - "$root/scripts/release/gen-sbom.py" "$2" \
        >"$tmp/serve/rel-mirror/$1/nros-linux-$h_arch.cdx.json" <<'PY'
import importlib.util, json, sys
spec = importlib.util.spec_from_file_location("gen_sbom", sys.argv[1])
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
json.dump(m.document(sys.argv[2], "0" * 40, {}), sys.stdout, indent=1, sort_keys=True)
PY
}
arm_start
home="$tmp/p0"
if channel_install "$home" NROS_INSTALL_VERSION=nightly-2026-10-01; then
    fail "9c: a pruned nightly installed"
else
    nros_grep_q "nightly-2026-10-01 is not published: nightlies are kept about 30 days" "$home.log" \
        || fail "9c: a pruned nightly pin is not explained
$(cat "$home.log")"
    nros_grep_q "newest nightly: (none found" "$home.log" \
        || fail "9c: a mirror with no SBOM must say it found none, not guess
$(cat "$home.log")"
fi
sbom_put download/nros-nightly nightly-2026-12-03
sbom_put latest/download 9.9.9-nros7
home="$tmp/p1"
if channel_install "$home" NROS_INSTALL_VERSION=nightly-2026-10-01; then
    fail "9c: a pruned nightly installed"
else
    nros_grep_q "newest nightly: nightly-2026-12-03" "$home.log" \
        || fail "9c: the newest nightly is not named
$(cat "$home.log")"
    nros_grep_q "newest stable:  9.9.9-nros7" "$home.log" \
        || fail "9c: the newest stable is not named
$(cat "$home.log")"
    [ ! -e "$home/channel" ] || fail "9c: a refused pin recorded a channel"
fi
# A 404 for a stable version keeps the general refusal: the pruning sentence is
# about nightlies alone.
home="$tmp/p2"
if channel_install "$home" NROS_INSTALL_VERSION=9.9.1-nros1; then
    fail "9c: a missing stable version installed"
else
    ! nros_grep_q "nightlies are kept about 30 days" "$home.log" \
        || fail "9c: a missing stable version was called a pruned nightly"
fi
arm_ok "a pin to a pruned nightly is refused naming the newest nightly and stable (from their SBOMs), or saying none was found; a missing stable keeps the general refusal"

# --- 9b: a nightly installed by URL into a store with no stable nros ---------
# This is the release workflow's own install probe for a nightly prerelease:
# the asset's VERSION is `nightly-<date>`, there is no channel file, and the
# store holds nothing else. Read as stable, that store has no version to front.
mkdir -p "$tmp/reln/bin" "$tmp/reln/share/nros"
cp "$cli" "$tmp/reln/bin/nros"
echo "nightly-2099-01-01" >"$tmp/reln/share/nros/VERSION"
tar --zstd -cf "$tmp/serve/nightly-asset.tar.zst" -C "$tmp/reln" bin share
( cd "$tmp/serve" && sha256sum nightly-asset.tar.zst >nightly-asset.tar.zst.sha256 )
arm_start
home="$tmp/n1"
if NROS_HOME="$home" NROS_INSTALL_URL="$base/nightly-asset.tar.zst" \
    sh "$installer" >"$home.log" 2>&1; then
    [ "$(readlink "$home/bin/nros")" = "$home/sdk/nros/nightly-2099-01-01/bin/nros" ] \
        || fail "9b: the only installed nightly was not fronted ($(readlink "$home/bin/nros"))"
    [ "$(cat "$home/channel" 2>/dev/null)" = nightly ] \
        || fail "9b: a store with only a nightly did not record the nightly channel"
else
    fail "9b: a nightly into an empty store failed
$(cat "$home.log")"
fi
# A stable nros already there: the nightly installs beside it, the channel is
# NOT recorded, and the front stays on stable, as for any version install.
home="$tmp/n2"
if run_install "$home" "$base/nros-asset.tar.zst" \
    && NROS_HOME="$home" NROS_INSTALL_URL="$base/nightly-asset.tar.zst" \
        sh "$installer" >"$home.log" 2>&1; then
    [ ! -e "$home/channel" ] || fail "9b: a nightly beside a stable nros recorded a channel"
    [ "$(readlink "$home/bin/nros")" = "$home/sdk/nros/9.9.9-nros7/bin/nros" ] \
        || fail "9b: a nightly beside a stable nros moved the front ($(readlink "$home/bin/nros"))"
else
    fail "9b: a nightly beside a stable nros failed
$(cat "$home.log")"
fi
arm_ok "a nightly alone in the store records the nightly channel and is fronted; beside a stable nros it records nothing and the front stays"

# --- 10: `nros self update` moves the front, never a pin -------------------
# The asset each prefix carries ships `share/nros/install.sh`, as a release
# does, so `self update` runs the installer that came with it.
mkdir -p "$tmp/rel/share/nros" "$tmp/rel8/bin" "$tmp/rel8/share/nros"
cp "$installer" "$tmp/rel/share/nros/install.sh"
tar --zstd -cf "$tmp/serve/self7.tar.zst" -C "$tmp/rel" bin share
cp "$cli" "$tmp/rel8/bin/nros"
cp "$installer" "$tmp/rel8/share/nros/install.sh"
echo "9.9.9-nros8" >"$tmp/rel8/share/nros/VERSION"
tar --zstd -cf "$tmp/serve/self8.tar.zst" -C "$tmp/rel8" bin share
publish() { # <dir under the mirror> <tarball>
    mkdir -p "$tmp/serve/rel-mirror/$1"
    cp "$tmp/serve/$2" "$tmp/serve/rel-mirror/$1/$asset"
    ( cd "$tmp/serve/rel-mirror/$1" && sha256sum "$asset" >"$asset.sha256" )
}
arm_start
publish latest/download self7.tar.zst
home="$tmp/s1"
if channel_install "$home"; then
    proj="$tmp/pinned-proj"
    mkdir -p "$proj"
    printf '[toolchain]\nversion = "9.9.9-nros7"\n' >"$proj/nros-toolchain.toml"
    cp "$proj/nros-toolchain.toml" "$tmp/pin-before"
    publish latest/download self8.tar.zst
    touch -d '2001-01-01 00:00:00' "$home/channel"
    if ( cd "$proj" && NROS_HOME="$home" NROS_INSTALL_RELEASES_URL="$releases" \
            "$home/bin/nros" self update >"$tmp/self.log" 2>&1 ); then
        [ "$(date -r "$home/channel" +%Y)" = 2001 ] || fail "10: self update rewrote the recorded channel"
        [ "$(readlink "$home/bin/nros")" = "$home/sdk/nros/9.9.9-nros8/bin/nros" ] \
            || fail "10: the front did not move to the newer release ($(readlink "$home/bin/nros"))"
        [ -x "$home/sdk/nros/9.9.9-nros7/bin/nros" ] || fail "10: the pinned release left the store"
        cmp -s "$proj/nros-toolchain.toml" "$tmp/pin-before" || fail "10: self update moved the pin"
        [ "$(cat "$home/channel")" = stable ] || fail "10: the channel changed without --channel"
    else
        fail "10: self update failed
$(cat "$tmp/self.log")"
    fi
    publish download/nros-nightly self8.tar.zst
    # The project stays pinned to nros7, and nros7 now stands in for a release
    # that PREDATES the command. `self` must be answered by the fronted binary
    # (nros8), never handed to the pinned one by the redispatch.
    printf '#!/bin/sh\necho "error: unrecognized subcommand self (the pinned release answered)" >&2\nexit 2\n' \
        >"$home/sdk/nros/9.9.9-nros7/bin/nros"
    if ( cd "$proj" && NROS_HOME="$home" NROS_INSTALL_RELEASES_URL="$releases" \
            "$home/bin/nros" self update --channel nightly >"$tmp/self.log" 2>&1 ); then
        [ "$(cat "$home/channel")" = nightly ] || fail "10: --channel nightly was not recorded"
        cmp -s "$proj/nros-toolchain.toml" "$tmp/pin-before" || fail "10: --channel moved the pin"
    else
        fail "10: self update --channel nightly failed
$(cat "$tmp/self.log")"
    fi
else
    fail "10: could not install the first release
$(cat "$home.log")"
fi
# A checkout build has no installer beside it, and says how it updates instead.
if "$cli" self update >"$tmp/self-checkout.log" 2>&1; then
    fail "10: a checkout build claimed to update itself"
else
    nros_grep_q "just setup-cli" "$tmp/self-checkout.log" || fail "10: the checkout refusal names no remedy
$(cat "$tmp/self-checkout.log")"
fi
arm_ok "self update: the front moves to the channel's newest, the pinned release stays, the pin is byte-identical, --channel is recorded, a checkout build refuses"

# --- 11: `nros self update --check` compares, and changes nothing ----------
# By the checksum each install records: the channel's newest `.sha256` against
# the front's `.nros-provenance`. A token in the environment is never printed,
# and is not sent to this mirror (only to github.com).
arm_start
publish latest/download self7.tar.zst
home="$tmp/k1"
if channel_install "$home"; then
    front_before="$(readlink "$home/bin/nros")"
    check() { NROS_HOME="$home" NROS_INSTALL_RELEASES_URL="$releases" GH_TOKEN=tok-must-not-show \
        "$home/bin/nros" self update --check >"$tmp/check.log" 2>&1; }
    if check; then
        nros_grep_q "up to date: the newest release is the installed 9.9.9-nros7" "$tmp/check.log" \
            || fail "11: an installed newest release is not reported up to date
$(cat "$tmp/check.log")"
    else
        fail "11: --check failed
$(cat "$tmp/check.log")"
    fi
    publish latest/download self8.tar.zst
    if check; then
        nros_grep_q "differs from the installed 9.9.9-nros7" "$tmp/check.log" \
            || fail "11: a newer release is not reported
$(cat "$tmp/check.log")"
        nros_grep_q "nros self update" "$tmp/check.log" || fail "11: the report names no remedy"
        ! nros_grep_q "tok-must-not-show" "$tmp/check.log" || fail "11: the token was printed"
    else
        fail "11: --check failed against a newer release
$(cat "$tmp/check.log")"
    fi
    [ "$(readlink "$home/bin/nros")" = "$front_before" ] || fail "11: --check moved the front"
    [ ! -e "$home/sdk/nros/9.9.9-nros8" ] || fail "11: --check installed the newer release"
else
    fail "11: could not install the release to check against
$(cat "$home.log")"
fi
home="$tmp/k2"
if env -u NROS_INSTALL_URL NROS_HOME="$home" NROS_INSTALL_RELEASES_URL="$releases" \
    sh "$installer" --check >"$home.log" 2>&1; then
    nros_grep_q "nothing is installed at $home/bin/nros" "$home.log" || fail "11: an empty home is not reported
$(cat "$home.log")"
    [ ! -e "$home/sdk" ] || fail "11: --check on an empty home installed something"
else
    fail "11: --check on an empty home failed
$(cat "$home.log")"
fi
arm_ok "self update --check: up to date, then a newer release reported with its remedy, the token never printed, nothing installed or moved"

if [ "$FAILURES" -ne 0 ]; then
    echo "nros-installer-tests: $FAILURES failure(s)" >&2
    exit 1
fi
echo "nros-installer-tests: OK — installs, fronts, refuses everything unverified, and declares its components."
