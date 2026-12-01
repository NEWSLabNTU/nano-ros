---
guideline: 147
title: The ament install is a codegen input, compared by content
category: C
status: active
source:
- rfc-0104
gate: convention
nets: []
incidents:
- 1780
- 1825
since: 2026-12
---

# GL-0147 — The ament install is a codegen input, compared by content

## Rule

Generated packages are keyed on the content of their ament inputs and the
emitter fingerprint (`nros-generated.toml`), never on mtimes.

## Why

`dpkg` installs a file with the package's mtime and an overlay moves no
file, so a ROS upgrade left images byte-identical (issue 1780); a pin bump
between two releases of one codegen version reused old output (issue 1825).
