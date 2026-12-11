#!/usr/bin/env bash
# publish-nightly.sh — publish one nightly's verified assets (RFC-0148 D1,
# phase-595 W1). Called by release-nightly.yml after both checks passed.
#
#   publish-nightly.sh --version nightly-YYYY-MM-DD --sha <commit> --notes <file>
#                      [--arches "x86_64 arm64"] <asset>...
#
# `--arches` names every host the nightly must carry; one missing refuses (exit 2).
#
# 1. The dated prerelease `nros-<version>` at <sha>, with every asset. A re-run
#    of the same night AT THE SAME COMMIT replaces its assets rather than
#    failing on the tag. A second run that night at a DIFFERENT commit is
#    refused (exit 2) before anything is uploaded: replacing the assets would
#    leave the dated tag on the first commit, so a pin of it would get source
#    and binaries from two commits, and moving the tag would change what an
#    existing pin means. The next date's run carries the new commit.
# 2. The rolling prerelease `nros-nightly`: its tag is moved to <sha>, its notes
#    rewritten, and its assets replaced, so the newest nightly is always
#    `releases/download/nros-nightly/<asset>` with no API call. It is created
#    the first time.
#
# Both are prereleases and never `latest`: `releases/latest/download/` stays the
# stable channel's (RFC-0148 D5).
#
# DRY RUN: NROS_NIGHTLY_DRY_RUN=1 prints the gh commands instead of running them.
set -euo pipefail

ROLLING=nros-nightly
version="" sha="" notes="" arches=""
while [ $# -gt 0 ]; do
    case "$1" in
        --version) version="$2"; shift 2 ;;
        --sha) sha="$2"; shift 2 ;;
        --notes) notes="$2"; shift 2 ;;
        --arches) arches="$2"; shift 2 ;;
        --) shift; break ;;
        -*) echo "publish-nightly: unknown option $1" >&2; exit 2 ;;
        *) break ;;
    esac
done
[[ "$version" =~ ^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] \
    || { echo "publish-nightly: --version '$version' is not nightly-YYYY-MM-DD" >&2; exit 2; }
[[ "$sha" =~ ^[0-9a-f]{40}$ ]] \
    || { echo "publish-nightly: --sha '$sha' is not a full commit id" >&2; exit 2; }
[ -s "$notes" ] || { echo "publish-nightly: --notes '$notes' is missing or empty" >&2; exit 2; }
[ $# -gt 0 ] || { echo "publish-nightly: no assets" >&2; exit 2; }
for a in "$@"; do
    [ -s "$a" ] || { echo "publish-nightly: asset '$a' is missing or empty" >&2; exit 2; }
done
# `--arches "x86_64 arm64"`: every named arch's tarball must be among the
# assets, or nothing is published. A build row that went missing (an arch
# dropped from the matrix, an artifact never uploaded) would otherwise ship a
# nightly for fewer hosts than promised, silently.
for arch in $arches; do
    found=0
    for a in "$@"; do
        [ "$(basename "$a")" = "nros-linux-$arch.tar.zst" ] && found=1
    done
    [ "$found" = 1 ] || { echo "publish-nightly: no nros-linux-$arch.tar.zst among the assets; refusing to publish a nightly without it" >&2; exit 2; }
done
repo="${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is unset}"

run() {
    if [ "${NROS_NIGHTLY_DRY_RUN:-}" = 1 ]; then
        printf 'DRY:'; printf ' %q' "$@"; printf '\n'
    else
        "$@"
    fi
}
exists() {
    [ "${NROS_NIGHTLY_DRY_RUN:-}" = 1 ] && return 1
    gh release view "$1" --repo "$repo" >/dev/null 2>&1
}

tag="nros-$version"
if exists "$tag"; then
    # The commit the dated tag names, read by the selector's one reader (#6415)
    # so the two never disagree; it follows an annotated tag to its commit.
    # The selector already refuses this night when the tag exists; this is the
    # backstop for a publish that is reached anyway.
    if ! tagged="$(python3 "$(dirname "${BASH_SOURCE[0]}")/nightly-select.py" --tag-commit "$repo" "$tag")" \
        || [ -z "$tagged" ]; then
        echo "publish-nightly: $tag exists but its commit could not be read; refusing rather than replacing assets blind" >&2
        exit 2
    fi
    if [ "$tagged" != "$sha" ]; then
        echo "publish-nightly: $tag already names $tagged, and this run is $sha." >&2
        echo "  Replacing its assets would leave the tag on $tagged with binaries from $sha;" >&2
        echo "  moving the tag would change what an existing pin of $tag means. Refusing." >&2
        echo "  The next date's nightly carries $sha." >&2
        exit 2
    fi
    echo "publish-nightly: $tag exists at $sha (a re-run of this night); replacing its assets"
    run gh release upload "$tag" --repo "$repo" --clobber "$@"
else
    run gh release create "$tag" --repo "$repo" --target "$sha" --prerelease --latest=false \
        --title "nros $version" --notes-file "$notes" "$@"
fi

rolling_notes="$(mktemp)"
trap 'rm -f "$rolling_notes"' EXIT
{
    echo "The newest nightly: **$version** (\`$sha\`). This release's assets are replaced every night;"
    echo "pin \`$version\` to keep this exact build."
    echo
    cat "$notes"
} >"$rolling_notes"

if exists "$ROLLING"; then
    # The tag names the commit the assets were built from, so it moves with them.
    run gh api -X PATCH "repos/$repo/git/refs/tags/$ROLLING" -f sha="$sha" -F force=true
    run gh release edit "$ROLLING" --repo "$repo" --prerelease --latest=false \
        --title "nros nightly ($version)" --notes-file "$rolling_notes"
    run gh release upload "$ROLLING" --repo "$repo" --clobber "$@"
else
    run gh release create "$ROLLING" --repo "$repo" --target "$sha" --prerelease --latest=false \
        --title "nros nightly ($version)" --notes-file "$rolling_notes" "$@"
fi
echo "publish-nightly: $tag and $ROLLING now carry $sha"
