#!/usr/bin/env bash
# Build all three programs in this workspace: the C talker, the C++ listener
# and the Rust publisher. Each has a bringup under `src/*_bringup`, and
# `nros build` builds every bringup's default image (`linux`), generating the
# entry that boots each node. It prints where each artifact landed.

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
nros configure
nros build
