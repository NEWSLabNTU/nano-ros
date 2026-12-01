---
guideline: 22
title: A user's choice is declared once, language-neutrally; a cargo feature is only its lowering
category: C
legacy:
- C8
status: active
source:
- rfc-0031
- rfc-0004
- rfc-0103
gate:
- feature-contract
- feature-set-ssot
- knob-registry
- knob-single-reader
- leaf-conf-nros-knobs
nets:
- git grep -nE 'features *= *\[[^]]*"(rmw|platform|ros)-' -- 'examples/**/Cargo.toml' ':!*/generated/*'
- git grep -nE '^\s*option\(NROS_' -- cmake packages
incidents: []
since: 2026-12
---

# GL-0022 — A user's choice is declared once, language-neutrally; a cargo feature is only its lowering

## Rule

Every choice a user makes (RMW, board, ROS edition, capabilities, knobs)
is declared once in a language-neutral input (`system.toml`, `package.xml`,
launch files, the board descriptor, `[knobs.<group>]`) and lowered to each
language's mechanism by the toolchain. A user manifest never sets the lowered
form by hand.

## Why

A C or C++ project has no `Cargo.toml`, so a choice that exists only as
a cargo feature cannot be made in C or C++ (RFC-0031 "Alternatives").

## How to apply

Flag: a choice that exists only as a cargo feature or only as a CMake
`option()`; one concept with a different name, default or value set per
language; a manifest hand-setting `features = ["rmw-…"]`, `-DNROS_RMW=` or a
leaf `CONFIG_NROS_*`; a lowering that exists for one language and not its
siblings. Out of scope: crate-internal features no user sets, but a feature a
README tells users to set is a user choice.
