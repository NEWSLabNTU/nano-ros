#!/usr/bin/env bash
# #5201 — install the weekly disk cleanup for the caller, as systemd USER
# units. No root, no system unit, nothing outside ~/.config.
#
#   ~/.config/systemd/user/nros-disk-sweep@.service   disk-sweep.py --apply for owner %i
#   ~/.config/systemd/user/nros-disk-sweep@.timer     weekly, persistent, 1 h jitter
#   ~/.config/user-tmpfiles.d/nros-scratch.conf       the caller's scratch, aged 7 days
#
# The owner is the same id `just worktree-prune` and `just setup-worktree` use
# (`$NROS_WORKTREE_OWNER`, else `$CLAUDE_CODE_SESSION_ID`).
#
# The SCRIPTS are copied, from the tree running this installer, to
#   ${XDG_DATA_HOME:-~/.local/share}/nano-ros/disk-sweep/
# in their repository layout (DISK_SWEEP_FILES). The service once ran them
# from the main checkout, which nothing updates: on host 241 that checkout
# was dirty and predated disk-sweep.py, so the timer would have failed every
# week (#5201). The main checkout stays the service's working directory, the
# git repository whose worktrees it lists; a stale one lists them correctly.
# Re-run this installer to pick up a newer disk-sweep.
#
# The unit's PATH is resolved HERE: the directories of the `cargo-sweep` and
# `cargo` this shell finds, then /usr/local/bin:/usr/bin:/bin. The systemd user
# manager's own PATH has no cargo bin dir. Either one missing refuses the
# install, rather than a timer that fails each week where nobody looks.
set -euo pipefail

# Everything disk-sweep.py loads, in repository layout. tests/disk-sweep-
# install-tests.sh runs the installed copy's self-test under the unit's PATH,
# so a new import that is missing here fails there.
DISK_SWEEP_FILES=(scripts/maint/disk-sweep.py scripts/maint/disk-reclaim.py scripts/worktree-prune.py
                  scripts/lib/git_hook_env.py scripts/lib/disk_incidents.py scripts/lib/build_output.py)

owner="${NROS_WORKTREE_OWNER:-${CLAUDE_CODE_SESSION_ID:-}}"
if [ -z "$owner" ]; then
    echo "setup-disk-sweep: no owner id. Set NROS_WORKTREE_OWNER (the id your worktrees are marked with)." >&2
    exit 1
fi
case "$owner" in
    *[!A-Za-z0-9_.-]*)
        echo "setup-disk-sweep: owner id '$owner' is not a valid unit instance name" >&2
        exit 1
        ;;
esac
common="$(git rev-parse --path-format=absolute --git-common-dir)"
main="$(dirname "$common")"
here="$(git rev-parse --show-toplevel)"
unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
tmpfiles_dir="${XDG_CONFIG_HOME:-$HOME/.config}/user-tmpfiles.d"
home_dir="${XDG_DATA_HOME:-$HOME/.local/share}/nano-ros/disk-sweep"

tool_path=""
for tool in cargo-sweep cargo; do
    if ! bin="$(command -v "$tool")"; then
        echo "setup-disk-sweep: REFUSED: \`$tool\` is not on PATH, so the weekly sweep could never run." >&2
        [ "$tool" = cargo-sweep ] && echo "  Install it with: nros setup --tool cargo-sweep" >&2
        exit 1
    fi
    d="$(dirname "$bin")"
    case ":$tool_path:" in *":$d:"*) ;; *) tool_path="${tool_path:+$tool_path:}$d" ;; esac
done
unit_path="$tool_path:/usr/local/bin:/usr/bin:/bin"

mkdir -p "$unit_dir" "$tmpfiles_dir"
rm -rf "$home_dir.new"
for f in "${DISK_SWEEP_FILES[@]}"; do
    mkdir -p "$home_dir.new/$(dirname "$f")"
    cp "$here/$f" "$home_dir.new/$f"
done
rm -rf "$home_dir"
mv "$home_dir.new" "$home_dir"
echo "copied ${#DISK_SWEEP_FILES[@]} file(s) to $home_dir"

cat >"$unit_dir/nros-disk-sweep@.service" <<EOF
# Installed by \`just setup-disk-sweep\` (nano-ros #5201).
[Unit]
Description=nano-ros: cargo-sweep the worktrees marked %i

[Service]
Type=oneshot
WorkingDirectory=$main
Environment=NROS_WORKTREE_OWNER=%i
Environment=PATH=$unit_path
ExecStart=/usr/bin/env python3 $home_dir/scripts/maint/disk-sweep.py --apply
# The sizes the disk floor's refusal names for the mount's top-level dirs
# (phase-596 W4): a live du of a shared multi-TB disk takes minutes.
ExecStart=/usr/bin/env python3 $home_dir/scripts/maint/disk-reclaim.py --measure-mount
Nice=19
IOSchedulingClass=idle
EOF

cat >"$unit_dir/nros-disk-sweep@.timer" <<'EOF'
# Installed by `just setup-disk-sweep` (nano-ros #5201).
[Unit]
Description=nano-ros: weekly cargo-sweep for %i

[Timer]
OnCalendar=weekly
Persistent=true
RandomizedDelaySec=1h

[Install]
WantedBy=timers.target
EOF

cat >"$tmpfiles_dir/nros-scratch.conf" <<'EOF'
# Installed by `just setup-disk-sweep` (nano-ros #5201).
# The caller's own agent scratch: contents not touched in 7 days are removed.
# `%U` is the caller's uid. `e` only cleans a directory that exists.
e /tmp/claude-%U - - - 7d
EOF

for f in "$unit_dir/nros-disk-sweep@.service" "$unit_dir/nros-disk-sweep@.timer" \
         "$tmpfiles_dir/nros-scratch.conf"; do
    echo "wrote $f"
done
systemctl --user daemon-reload
systemctl --user enable --now "nros-disk-sweep@${owner}.timer"
# The stock user timer that applies ~/.config/user-tmpfiles.d (systemd >= 245).
systemctl --user enable --now systemd-tmpfiles-clean.timer 2>/dev/null \
    || echo "setup-disk-sweep: systemd-tmpfiles-clean.timer (user) is unavailable; the scratch rule applies only on login" >&2
systemctl --user list-timers "nros-disk-sweep@${owner}.timer" --no-pager || true
