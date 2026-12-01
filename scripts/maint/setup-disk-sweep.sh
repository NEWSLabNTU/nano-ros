#!/usr/bin/env bash
# #5201 — install the weekly disk cleanup for the caller, as systemd USER
# units. No root, no system unit, nothing outside ~/.config.
#
#   ~/.config/systemd/user/nros-disk-sweep@.service   disk-sweep.py --apply for owner %i
#   ~/.config/systemd/user/nros-disk-sweep@.timer     weekly, persistent, 1 h jitter
#   ~/.config/user-tmpfiles.d/nros-scratch.conf       the caller's scratch, aged 7 days
#
# The owner is the same id `just worktree-prune` and `just setup-worktree` use
# (`$NROS_WORKTREE_OWNER`, else `$CLAUDE_CODE_SESSION_ID`). The service runs
# from the MAIN checkout, the one every worktree shares, so it keeps working
# after the worktree that installed it is gone.
set -euo pipefail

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
unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
tmpfiles_dir="${XDG_CONFIG_HOME:-$HOME/.config}/user-tmpfiles.d"
mkdir -p "$unit_dir" "$tmpfiles_dir"

cat >"$unit_dir/nros-disk-sweep@.service" <<EOF
# Installed by \`just setup-disk-sweep\` (nano-ros #5201).
[Unit]
Description=nano-ros: cargo-sweep the worktrees marked %i

[Service]
Type=oneshot
WorkingDirectory=$main
Environment=NROS_WORKTREE_OWNER=%i
Environment=PATH=$HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin
ExecStart=/usr/bin/env python3 $main/scripts/maint/disk-sweep.py --apply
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
