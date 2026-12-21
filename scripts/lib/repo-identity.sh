# shellcheck shell=bash
# This repository's own `owner/name`, from one place (GitHub #7392): the shell
# twin of scripts/lib/repo_identity.py, which says why there are two questions.
# The entry is `[workspace.package] repository` in the root Cargo.toml.

# nros_home_slug -- where the project lives: `<owner>/<name>`.
nros_home_slug() {
    local root slug
    root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)" || return 1
    slug="$(sed -n '/^\[workspace\.package\]/,/^\[/s#^repository *= *"https://github\.com/\([^/"]*/[^/"]*\)/\{0,1\}" *$#\1#p' \
        "$root/Cargo.toml")" || return 1
    if [ -z "$slug" ]; then
        echo "repo-identity: $root/Cargo.toml has no [workspace.package] repository" >&2
        return 1
    fi
    printf '%s\n' "$slug"
}

# nros_api_slug [VALUE] -- which repository to ask GitHub about: VALUE when it
# is not empty (an override variable's), else GITHUB_REPOSITORY, else the home.
nros_api_slug() {
    if [ -n "${1:-}" ]; then
        printf '%s\n' "$1"
    elif [ -n "${GITHUB_REPOSITORY:-}" ]; then
        printf '%s\n' "$GITHUB_REPOSITORY"
    else
        nros_home_slug
    fi
}
