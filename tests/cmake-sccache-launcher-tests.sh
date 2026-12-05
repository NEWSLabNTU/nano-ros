#!/usr/bin/env bash
# #5203 -- scripts/build/cmake-sccache-launcher.sh: the C/C++ launcher is
# exported only when the sccache on PATH is the store's copy of the pinned
# version. An old sccache (one hung every compile on 241) means no launcher.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$here/scripts/lib/sdk-pin.sh"
pin="$(nros_sdk_pinned_version sccache)" || { echo "FAIL: no sccache pin in nros-sdk-index.toml"; exit 1; }
t="$(mktemp -d)"
trap 'rm -rf "$t"' EXIT
fail=0
ok()  { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; fail=1; }
stub() { mkdir -p "$1"; printf '#!/bin/sh\necho stub\n' > "$1/sccache"; chmod +x "$1/sccache"; }
# PATH holds only the stub dir plus what the script itself needs.
base="$(dirname "$(command -v readlink)"):$(dirname "$(command -v dirname)"):$(dirname "$(command -v awk)")"
run() {  # <path-dir|-> ; prints "out|err"
    local p="$base"
    [ "$1" = - ] || p="$1:$base"
    local out err
    out="$(env -i HOME="$t/home" NROS_HOME="$t/store" PATH="$p" bash "$here/scripts/build/cmake-sccache-launcher.sh" 2>"$t/err")"
    err="$(cat "$t/err")"
    printf '%s|%s' "$out" "$err"
}
want_launcher="$(cd "$here/scripts/bin" && pwd -P)/sccache-no-jobserver"

stub "$t/store/sdk/sccache/$pin/bin"
stub "$t/store/sdk/sccache/0.8.2-nros1/bin"
stub "$t/elsewhere"

r="$(run "$t/store/sdk/sccache/$pin/bin")"
[ "$(readlink -f "${r%%|*}")" = "$want_launcher" ] && [ -z "${r#*|}" ] \
    && ok "the pinned store sccache ($pin) gets the launcher, silently" || bad "pinned: '$r'"

r="$(run "$t/store/sdk/sccache/0.8.2-nros1/bin")"
[ -z "${r%%|*}" ] && [[ "${r#*|}" == *"is not the pinned $pin"* ]] \
    && ok "an older store sccache gets NO launcher, and says why" || bad "old store copy: '$r'"

r="$(run "$t/elsewhere")"
[ -z "${r%%|*}" ] && [[ "${r#*|}" == *"nros setup --tool sccache"* ]] \
    && ok "an sccache from outside the store gets no launcher, and names the fix" || bad "foreign: '$r'"

r="$(run -)"
[ "$r" = "|" ] && ok "no sccache on PATH: no launcher, no message" || bad "none: '$r'"

# A symlink to the pinned copy is the pinned copy.
mkdir -p "$t/link" && ln -s "$t/store/sdk/sccache/$pin/bin/sccache" "$t/link/sccache"
r="$(run "$t/link")"
[ -n "${r%%|*}" ] && ok "a link to the pinned copy counts as the pinned copy" || bad "link: '$r'"

[ "$fail" -eq 0 ] && echo "cmake-sccache-launcher tests: OK" || { echo "cmake-sccache-launcher tests: FAILED" >&2; exit 1; }
