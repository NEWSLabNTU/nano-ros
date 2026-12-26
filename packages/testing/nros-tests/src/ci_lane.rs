//! CI lane selection — RFC-0061 / phase-318 W3.
//!
//! Which cells a given CI lane runs, **computed from [`crate::matrix::CELLS`]**
//! rather than listed. A hand-maintained list is the thing this replaces: adding
//! a platform to the matrix must extend the lanes without a second edit, or the
//! lanes silently skip it (audit GL-0029, issue 0341).
//!
//! Naming: [`crate::matrix::Tier`] already means Runtime / BuildOnly / CarveOut —
//! a property of a CELL. These are lanes a RUN selects, so they are [`CiLane`].
//!
//! # Strength per axis, not per lane
//!
//! Uniform t-wise is the wrong frame, because the axes select different kinds of
//! thing and so fail in different shapes (RFC-0061 §Selection strategy):
//!
//! | axis | selects | strength |
//! | --- | --- | --- |
//! | `workload` | which core CODE PATH runs | 1-wise — pairing it is waste |
//! | `lang` × `rmw` | which ABI SEAM PAIR meets | pairwise |
//! | `platform` | toolchain + libc + linker | pairwise with `lang` |
//! | `kind` | entry vs carrier WIRING | pairwise with `platform` |
//!
//! Derived from defects, not theory: the sizes/`_opaque` class (0268, 0245) and
//! the freestanding-header class (0332) are platform × lang; the vtable/transport
//! ABI class (0331) is rmw × lang; entry/carrier wiring (0097, 0263) is
//! platform × kind. Nothing in that catalogue needs workload × platform — an
//! action-path bug fails on every platform, which is why [`CiLane::Tier1`] covers
//! every workload once on native and the tier-2 lanes do not re-cover it.
//!
//! # Why tier 2 splits (2026-07-30)
//!
//! Cost is [`coords`], not cell count: cells share fixtures, and it is FIXTURES
//! that take hours to build. Measured 2026-07-30 against 182 runtime cells and
//! 48 coordinates; re-measured 2026-08-20 after phase-370 added the
//! `freertos-posix` board (two cells, its own platform token, so its own
//! coordinates):
//!
//! | lane | selection | cells | coords | cost |
//! | --- | --- | --- | --- | --- |
//! | [`CiLane::Tier1`] | host-exec, 1-wise p,w,k,config + pairwise l × r | 35 | 13 | 22 % |
//! | [`CiLane::Tier2`] | 1-wise p, l, r, k, config + the violation-channel and pass-tail-handoff cells | 24 | 17 | 28 % |
//! | [`CiLane::Tier2Nightly`] | pairwise p × l × r × k + platform × config + every realtime-tiers cell | 59 | 44 | 73 % |
//! | [`CiLane::Merge`] | every zenoh Example cell, Rust/C/C++, on each host witness board (not a cover) | 54 | 9 | 15 % |
//! | tier 3 | everything | 317 | 60 | 100 % |
//!
//! Added 2026-11-12 (phase-535 W8, RFC-0122 D8): the merge lane. It is not
//! a rung of the ladder below: it is the set a per-merge cadence on the host
//! witness boards would run, three coordinates per board, built and run one
//! board per shard by the dispatch-only `merge-runtime.yml`. The same day's
//! ruling set those boards to `daily` (RFC-0122 D9), so the lane is how that
//! cadence gets re-measured.
//!
//! Re-measured 2026-11-24 (issue 2780): the two-managed-node XRCE cell on the
//! Zephyr Cortex-M board joined at an existing coordinate (ZephyrQemuCortexM,
//! C, xrce). It is not zenoh and its config is the default, so tiers 1, 2,
//! nightly and merge are unchanged; tier 3 went 295 -> 296 over the same 56.
//!
//! Re-measured 2026-12-04 (phase-581 W18): the FreeRTOS POSIX Rust runtime
//! cell joined, at a coordinate of its own (freertos-posix, Rust). The lane
//! rows are unchanged; tier 3 went 301 -> 302 cells and 56 -> 57 coordinates.
//!
//! Re-measured 2026-12-14 (GitHub #6656): the chain-merges cell (Linux, Rust,
//! zenoh, Workspace) joined at an existing coordinate. Tier 1 went 33 -> 34
//! cells over the same 12 coordinates, tier 3 303 -> 304 over the same 57.
//!
//! Re-measured 2026-12-19 (GitHub #7096): the mps3-an536 board-clock cell
//! joined at an existing coordinate (freertos, C++, Cyclone) with the
//! `clock-board` configuration. Tier 3 went 309 -> 310 cells over the same 58;
//! the nightly's platform × config cover took it, 55 -> 56 cells; tier 2's
//! greedy 1-wise cover moved and holds 13 coordinates, not 14 (22 % of 58).
//!
//! Re-measured 2026-12-20 (GitHub #6820): the pass-tail handoff cell and its
//! negative control (`MeasureWholeTail`) joined at an existing coordinate
//! (freertos, Rust, zenoh), both pinned to tier 2 so it never runs one alone.
//! The new configuration also enters the 1-wise config axis: tier 2 went
//! 20 -> 23 cells and 13 -> 16 coordinates, nightly 56 -> 57 cells over the
//! same 42, merge is unchanged, and tier 3 went 311 -> 313 over the same 58.
//!
//! Re-measured 2026-12-21: the C++ publisher graph/gid cell (Linux, C++,
//! zenoh, AdvertisedState, Workspace) joined at an existing coordinate. The
//! lane rows are unchanged; tier 3 went 313 -> 314 cells over the same 58.
//!
//! Re-measured 2026-12-22 (GitHub #7437): the FreeRTOS async service client
//! cell joined at an existing coordinate (freertos, Rust, zenoh). The lane
//! rows are unchanged; tier 3 went 314 -> 315 cells over the same 58.
//!
//! GitHub #7695 added the `local` RMW value and its one runtime cell (the
//! `local-rmw-image` bin): one coordinate more, so tier 3 went 315 -> 316 cells
//! over 59 coordinates, and each 1-wise cover took the new value once (tier 1
//! 34 -> 35 cells / 12 -> 13 coords; tier 2 23 -> 24 / 16 -> 17; nightly
//! 57 -> 58 / 42 -> 43).
//!
//! Its second cell, the same image on the transport-less mps2-an385-freertos
//! board under QEMU, is one coordinate more again: tier 3 went 316 -> 317
//! cells over 60 coordinates, and the nightly's pairwise cover took it
//! (58 -> 59 cells / 43 -> 44 coords). Tier 1, tier 2 and the merge lane
//! already held a `local` coordinate and are unchanged.
//!
//! Re-measured 2026-12-19 (GitHub #7143): the mps3-an536 zenoh burst-under-load
//! interop cell joined at an existing coordinate (freertos, Rust, zenoh). The
//! lane rows are unchanged; tier 3 went 310 -> 311 cells over the same 58.
//!
//! Re-measured 2026-12-16 (GitHub #6840): four action-layout interop cells
//! (Linux, Rust, zenoh and Cyclone, both directions) joined at existing
//! coordinates. The lane rows are unchanged; tier 3 went 304 -> 308 cells
//! over the same 57.
//!
//! Re-measured 2026-12-18 (GitHub #7064): the FreeRTOS POSIX C++ levels
//! cell joined, at a coordinate of its own (freertos-posix, C++, zenoh: the
//! board's other C++ cells are Cyclone or build-only). The lane rows are
//! unchanged; tier 3 went 308 -> 309 cells and 57 -> 58 coordinates, so the
//! cost column moved.
//!
//! Re-measured 2026-12-12 (issue #6315): the mps3-an536 Rust pub/sub cell
//! joined at an existing coordinate (freertos, Rust, zenoh; the board has no
//! axis of its own, issue #6439). The lane rows and coordinates are unchanged;
//! tier 3 went 302 -> 303 cells over the same 57.
//!
//! Re-measured 2026-12-04 (phase-556 W16/W17): the `ros2` CLI parity cells
//! joined on Cyclone DDS and XRCE (Linux, Rust), at existing coordinates. The
//! lane rows are unchanged; tier 3 went 299 -> 301 over the same 56.
//!
//! Re-measured 2026-11-27 (issue 2428): the FreeRTOS lifecycle cells, one per
//! language, joined at existing coordinates (freertos, {c,cpp,rust}, zenoh)
//! in the default config. The lane rows are unchanged; tier 3 went 296 -> 299
//! over the same 56.
//!
//! Re-measured 2026-11-24 (phase-554 W9): the lifecycle-pair interop cells
//! joined on Cyclone DDS and XRCE (Linux, C and C++), at existing
//! coordinates. The greedy covers recomputed tier 1 34 -> 33 and nightly
//! 56 -> 55, coordinates unchanged; tiers 2 and merge are unchanged. Tier 3
//! went 291 -> 295 over the same 56. This table had drifted from the array
//! below (tier 1, tier 2 and nightly one lower here); both now carry the
//! recomputed numbers.
//!
//! Re-measured 2026-11-23 (issue 2841): the C Linux zenoh Pubsub cell joined
//! `Config::ClockBoard` at an existing coordinate, once a configured C image
//! could build. A zenoh Example cell on Linux, so merge went 52 -> 53; the
//! config value was already in every 1-wise cover, so tiers 1, 2 and nightly
//! are unchanged. Tier 3 went 289 -> 290 over the same 56.
//!
//! Re-measured 2026-11-23 (phase-554 W9): the two lifecycle-pair interop
//! cells joined at existing coordinates (Linux, C and C++, zenoh). They are
//! Interop cells, so no cover lane selects them. Tier 3 went 287 -> 289 over
//! the same 56.
//!
//! Re-measured 2026-11-23 (issue 2828): the C lifecycle interop cell
//! `native-lifecycle-c-zenoh` joined at an existing coordinate (Linux, C,
//! zenoh). It is an Interop cell, so no cover lane selects it. Tier 3 went
//! 286 -> 287 over the same 56.
//!
//! Re-measured 2026-11-22 (phase-582 W4): `Config::ClockBoard` gained the
//! Rust Cyclone DDS and XRCE Linux Pubsub cells, at existing coordinates. The
//! config value was already in every 1-wise cover and neither cell is zenoh,
//! so tiers 1, 2, nightly and merge are unchanged; tier 3 went 282 -> 284.
//!
//! Re-measured 2026-11-22 (phase-582 W1d): `Config::ClockBoard` joined with
//! two Linux zenoh Pubsub cells (Rust and C++) at existing coordinates. One
//! new config value is one more 1-wise requirement: tier 1 went 30 -> 31
//! cells over the same 12 coordinates, tier 2 16 -> 17 over 13 -> 14, nightly
//! 52 -> 53 (platform x config) and merge 48 -> 50 (both cells are zenoh
//! Example cells on Linux). Tier 3 went 280 -> 282 over the same 56.
//!
//! Re-measured 2026-11-21 (phase-582 W1c-2): `Config::ClockHlc` and
//! `Config::ClockSntp` joined with two Zephyr native_sim Rust zenoh Pubsub
//! cells at an existing coordinate. Two new config values are two more 1-wise
//! requirements: tier 1 went 28 -> 30 cells, tier 2 14 -> 15, nightly 49 -> 51
//! (platform x config) and merge 46 -> 48 (zenoh Example cells on native_sim),
//! all over the same coordinates. Tier 3 went 277 -> 279 over the same 56.
//!
//! Re-measured 2026-11-19 (phase-556 W2): two `ros2` CLI parity interop cells
//! joined, the C and C++ parameter examples (Linux, C or C++, zenoh, Params),
//! each at an existing coordinate. Tier 3 went 275 -> 277 cells over the same
//! 56 coordinates; no lane's selection moved.
//!
//! Re-measured 2026-11-11 (issue 2389): the `ConnectBudget` workload joined
//! with one Zephyr native_sim Rust zenoh Example cell. A new workload value is
//! one more 1-wise requirement on tier 1, which had no `zephyr,rust,zenoh`
//! coordinate, so tier 1 went 26 -> 27 cells over 11 -> 12 coordinates; tier 3
//! went 267 -> 268 cells over the same 56 coordinates.
//!
//! Re-measured 2026-11-12 (issue 2452): the `CustomLink` workload joined with
//! one Linux C zenoh Example cell, at an existing coordinate. Tier 1's 1-wise
//! workload axis took it, 27 -> 28 cells at the same 12 coordinates; tiers 2
//! and nightly did not move. Tier 3 went 268 -> 269 cells over the same 56.
//!
//! Re-measured 2026-11-10 (phase-535 W6, peer mode): `Config::PeerMode`
//! joined with a linux Rust zenoh Pubsub cell at an existing coordinate. A
//! new config value is one more 1-wise requirement, so tier 1 went 25 -> 26
//! cells, tier 2 13 -> 14 and nightly 48 -> 49, all over the same
//! coordinates; tier 3 went 265 -> 266 cells.
//!
//! Re-measured 2026-11-21 (issue 2766, CTF markers): `Config::Ctf` joined with
//! the Zephyr native_sim C zenoh RealtimeSchedTasks Workspace cell. Unlike the
//! configurations before it, its only cell is at a coordinate tier 1 does not
//! hold (`zephyr,c,zenoh`; only the C sched task runner installs the trace
//! sink, so no Rust cell can answer it), and tier 1's 1-wise config requirement
//! took it: 12 -> 13 coordinates, a Zephyr C fixture family in the host-only
//! tier. So `Config::Ctf` is out of tier 1's pool ([`TIER1_EXCLUDED_CONFIGS`]),
//! and tier 1 stays 28 cells over 12. Nightly went 49 -> 50 cells
//! (platform x config) over the same 42; tier 2 and merge did not move. Tier 3
//! went 277 -> 278 over the same 56.
//!
//! Re-measured 2026-11-11 (issue 2304): the C parameters example's Cyclone
//! cell (Linux, C, Cyclonedds, Params, Example) joined at an existing
//! coordinate; tier 3 went 266 -> 267 cells, every other row unchanged.
//!
//! Re-measured 2026-11-10 (phase-535 W6, RTIC): `Config::Rtic` joined with
//! three bare-metal Rust zenoh cells (Pubsub, Service, Action) at an existing
//! coordinate. A new config value is one more 1-wise requirement, so tier 2
//! went 12 -> 13 cells over 11 -> 12 coordinates and nightly 47 -> 48 over
//! 41 -> 42; tier 3 went 262 -> 265 cells over the same 56 coordinates.
//!
//! Re-measured 2026-11-10 (phase-535 W6): `Config::Serial` joined with two
//! bare-metal Rust Pubsub cells, zenoh and XRCE over UART0. The XRCE one is a
//! new coordinate (`baremetal,rust,xrce`). No lane's selection moved; tier 3
//! went 260 -> 262 cells over 55 -> 56 coordinates, so nightly's 41 is 73 %.
//!
//! Re-measured 2026-11-10 (phase-542 W5): the PX4 SITL uORB cell went Gated ->
//! Runtime on its own coordinate (`px4,cpp,uorb`). It runs only in the hosted
//! `px4-sitl` job ([`crate::matrix::PlatformId::own_lane`]), so it is in no tier
//! pool: tiers 1, 2 and nightly did not move, and tier 3 went 259 -> 260 cells
//! over 54 -> 55 coordinates.
//!
//! Re-measured 2026-11-09 (phase-544 W2, issue 2273): the `ViolationChannel`
//! workload joined with one Zephyr Cortex-M C++ zenoh Workspace cell, at an
//! existing coordinate, and it is a tier-2 requirement of its own
//! (`pinned_tier2_reqs`). Tier 2 stays 12 / 11 but the greedy cover moved: it
//! now takes `zephyr-cortex-m,cpp,zenoh` (the pinned cell) in place of
//! `zephyr-cortex-m,c,xrce`, whose XRCE value `zephyr,c,xrce` still covers.
//! Tier 1 (host platforms only) and nightly did not move in either column;
//! tier 3 went 258 -> 259 cells over the same 54 coordinates.
//!
//! Re-measured 2026-11-07 (phase-546, issue 2342): `FreertosPosix` gained a C
//! zenoh cell on its own coordinate (`freertos-posix,c,zenoh`). Nightly takes it:
//! 46 / 40 -> 47 / 41; tier 3 257 -> 258 cells over 53 -> 54 coordinates; tier 1
//! and tier 2 did not move.
//!
//! Re-measured 2026-11-04 (phase-524 W4c): `ZephyrNucleoF767zi` joined with one
//! cell (the Renode smoke cell) on its own coordinate
//! (`zephyr-nucleo-f767zi,c,zenoh`). Tier 2 and nightly each take it, as a new
//! platform value: 11 / 10 -> 12 / 11 and 45 / 39 -> 46 / 40; tier 3 256 -> 257
//! cells over 52 -> 53 coordinates; tier 1 (host platforms only) did not move.
//!
//! Re-measured 2026-11-03 (phase-521 W7): the `IdleWake` workload joined with
//! two Zephyr Cortex-M cells, C over zenoh and C over XRCE. The XRCE one is a
//! new coordinate (`zephyr-cortex-m,c,xrce`), so tier 3 went 254 -> 256 cells
//! over 51 -> 52 coordinates; tiers 1, 2 and nightly did not move (their
//! percentages move only because the denominator did).
//!
//! Re-measured 2026-10-31 (phase-466 W5, RFC-0061 amendment of that date):
//! every realtime-tiers cell is its own nightly requirement, 37 / 35 -> 45 / 39.
//! The four new coordinates are `freertos,cpp,zenoh`, `zephyr,cpp,zenoh`,
//! `linux,c,zenoh` and `linux,cpp,zenoh`; tiers 1 and 2 did not move.
//!
//! Re-measured 2026-10-31 (phase-521 W1, RFC-0113 D7): the ~~`HostLoop`~~ workload
//! retired with `nros::setup!`, and its one cell with it: tier 1 26 -> 25, tier 3
//! 255 -> 254, tiers 2 and nightly unmoved.
//!
//! Re-measured 2026-10-31 (phase-520 W2): the ~~`HostLoop`~~ workload joined with
//! one Linux Rust Zenoh Runtime cell, at an existing coordinate. Tier 1's 1-wise
//! workload axis took it, 25 -> 26 cells at the same 11 coordinates; tiers 2
//! and nightly did not move. Tier 3 went 254 -> 255 cells over the same 51
//! coordinates.
//!
//! Re-measured 2026-10-30 (issue 2148): the C++ service-client interop cell
//! (`native-service-cpp-zenoh-n2r`) joined at an existing coordinate. Tiers 1,
//! 2 and nightly did not move; tier 3 went 253 -> 254 cells over the same 51
//! coordinates.
//!
//! Re-measured 2026-10-28 (issue 2106): the XRCE graph interop cell
//! (`native-graph-rust-xrce-r2n`) joined at an existing coordinate. Tiers 1, 2
//! and nightly did not move; tier 3 went 252 -> 253 cells over the same 51
//! coordinates.
//!
//! Re-measured 2026-10-26 (phase-518 W4): the `PortWorkspace` workload joined
//! with three C++ Zenoh Runtime cells (Linux, FreeRTOS, Zephyr), each at an
//! existing coordinate. Tier 1's 1-wise workload axis took the Linux one, 24 ->
//! 25 cells at the same 11 coordinates; tiers 2 and nightly did not move. Tier 3
//! went 249 -> 252 cells over the same 51 coordinates.
//!
//! Re-measured 2026-10-25 (issue 2039): the C QoS-event interop cell
//! (`native-qos-event-c-zenoh-bidir`) joined at an existing coordinate, so
//! tier 3 went 248 -> 249 cells over the same 51 coordinates and no lane's
//! selection moved.
//!
//! Re-measured 2026-10-24 (issue 1511): the `BeforeBoot` workload joined with
//! one Linux Rust Zenoh Runtime cell. A new workload is something only tier 1's
//! 1-wise workload axis has to reach, so tier 1 went 23 -> 24 cells at the same
//! 11 coordinates; tiers 2 and nightly did not move. Tier 3 is 248 cells over
//! the same 51 coordinates.
//!
//! Re-measured 2026-10-23 (phase-511 B/C): the FreeRTOS C++ Cyclone workspace
//! cell went BuildOnly -> Runtime (the mps3-an536 entry answers it), and one
//! Linux C++ Cyclone interop cell joined (`cyclone_slirp_pair`). Tiers 1 and 2
//! did not move. The nightly got CHEAPER, 39/37 -> 37/35 (the greedy cover
//! reshuffling around a new Runtime cell, as in phase-510 W6), with every
//! declared pair still covered (`nightly_covers_every_declared_pair_it_claims_to`). The two
//! new `Gated` cells (FVP, PX4 XRCE) are in no cover by construction. Tier 3 is
//! 247 cells over the same 51 coordinates.
//!
//! Re-measured 2026-10-23 (phase-511): fifteen Runtime cells joined for tests
//! that ran with no cell (Linux Params/Qos/CustomMsg/Safety examples, Logging
//! examples on seven platforms, and the bare-metal `BoardEntryBoot` road). No
//! lane moved: every new cell sits at a coordinate an existing cell already
//! holds, and the workload axis is covered only by tier 1, whose host-executable
//! pool already had each new workload or none of its platforms. Tier 3 went
//! 230 -> 245 cells over the same 51 coordinates. The table had said 231,
//! unchecked; its cell count is now asserted.
//!
//! Re-measured 2026-10-22 (phase-510 W6): the `config` axis joined the covers
//! (RFC-0061 amendment 2026-10-22) — 1-wise in tiers 1 and 2, paired with
//! `platform` alone in the nightly. Two configured cells exist: Linux
//! `[Lending, Multisession]` and FreeRTOS `[Lending]`. Tiers 1 and 2 each pick
//! the Linux one and got CHEAPER by a coordinate (the greedy cover reshuffled
//! around the new single); the nightly picks both and costs 3 coordinates more
//! (34 -> 37 of 51), which is the price RFC-0061 said to measure before the
//! nightly adopted the pairing. The configured cells themselves add no
//! coordinate: each shares its default-build sibling's.
//!
//! Re-measured 2026-10-22 (phase-510 W3/W4): eleven cells nothing delivered
//! through left `Runtime` for `BuildOnly` once each cell had to name the test
//! that answers it, and one configured cell (`Lending` + `Multisession`) joined.
//! The nightly cover took one pick fewer (36 -> 35 cells) over the same 34
//! coordinates. The tier-3 cell figure had read 206 for some time unchecked
//! (only its coordinate denominator is gated); it is 229 Runtime cells,
//! matrix + interop.
//!
//! Re-measured 2026-10-18 (phase-441 W6): the slirp Cyclone cell
//! `freertos-an536-pubsub-cpp-cyclone-n2r` is a new (freertos, cpp, cyclonedds)
//! coordinate, so the tier-3 denominator went 50 -> 51, and the nightly
//! pairwise cover took FEWER picks (37 -> 36 cells, 34 coords): the greedy cover
//! finds one cell covering more pairs at once.
//!
//! Re-measured 2026-09-10 (phase-441 W1). FOUR of the six gated numbers had
//! drifted before that commit touched anything — tier 1's cells (17→19), tier
//! 2's coords (13→12), nightly's coords (36→35) and the tier-3 denominator
//! (50→49) — which is the drift this test exists to catch and does catch: it is
//! excluded from `just ci gate` (`test-unit` passes `--exclude nros-tests`), so
//! it only fires in a sweep and had been sitting red there. The fifth number
//! moved WITH phase-441 W1: adding `zephyr-cortex-m-pubsub-c-zenoh` took tier
//! 2's cell count 13→12, which reads backwards until you remember `cells()` is a
//! GREEDY set cover — a cell covering more singles at once lets the cover finish
//! in fewer picks. Cell count is not monotone in the candidate set and never was
//! (see `the_ladder_is_monotone_in_fixture_cost`, which asserts on coordinates
//! for exactly this reason).
//!
//! Re-measured 2026-09-21 (issue 1433). Tier 1's cells went 19 -> 20 with
//! `cell(Linux, C, Zenoh, ExecutorBoundNode, Example, Runtime)` (issue 1384):
//! `ExecutorBoundNode` is a new value of the `workload` axis, and tier 1 covers
//! workload 1-wise, so the cover had to grow by one. Its COORDINATE is
//! `linux,c,zenoh`, which tier 1 already held, so coords stay 12 and the cost
//! column is unchanged — the case the cells/coords split exists to show.
//!
//! Re-measured 2026-10-09 (phase-482 W3). Tier 1's cells went 19 -> 20 with
//! `cell(Linux, Cpp, Zenoh, Port, Example, Runtime)`, the same mechanism as the
//! 1384 note above: `Port` is a new `workload` value and tier 1 covers workload
//! 1-wise. Its coordinate `linux,cpp,zenoh` was already held, so coords stay 12.
//!
//! Re-measured 2026-10-10 (phase-482 W3). Tier 1's cells went 20 -> 22 with
//! the `PortSmoke` and `PortMonitor` cells on Linux, two more `workload`
//! values by the same mechanism; their coordinate is again `linux,cpp,zenoh`,
//! so coords stay 12.
//!
//! Re-measured 2026-10-11 (issue 1512). Four bare-metal C/C++ cells became
//! Runtime (`(QemuBaremetal, C|Cpp, Zenoh, Pubsub|Service)`), adding TWO
//! coordinates nothing ran before (`baremetal,c,zenoh`, `baremetal,cpp,zenoh`):
//! the tier-3 denominator went 48 -> 50 and the nightly pairwise cover took
//! both, 35 -> 37 cells and 34 -> 36 coords. Tiers 1 and 2 kept their cells
//! and coords; only their cost column moved, against the larger denominator.
//!
//! **This table and the array in `documented_lane_table_is_live` are two
//! spellings of one fact, and the table is the one nothing checks.** Nightly's
//! cells read 36 here while the array read 37 from `76e9d18c0` (2026-09-10)
//! until 1433 corrected it: that commit fixed the array the test reads and left
//! the prose it claims to mirror, so the gate was green over a stale table for
//! eleven days. The gate is therefore narrower than the rule it enforces
//! (issue 0196's shape) — it asserts the code against a hand-kept array, not
//! against this table. Edit BOTH, in the same commit, until something reads the
//! table itself.
//!
//! NOT updated, and not gated by anything: the prose in `just/ci.just` and
//! `justfile` that quotes these covers ("14 of 50 coordinates", "37 of 194
//! cells", "34 of 47", "10 of 50"). Those carry three different denominators and
//! none of them is current — a separate cleanup, because guessing which era each
//! sentence describes would make them confidently wrong rather than visibly old.
//!
//! **These numbers are GATED, not transcribed** — `documented_lane_table_is_live`
//! recomputes them and fails if this table drifts (phase-342 W3). They had:
//! the table said 11/12 for tier 2 and 37/33 for nightly while the code selected
//! 12/13 and 35/35, and three more spellings elsewhere disagreed with both.
//! RFC-0061 had already amended itself once over exactly this — it quoted tier 2
//! at "~20 % of a full sweep" counting CELLS when the cost unit is COORDINATES,
//! where the same cover is 70 %. A stale cost estimate is how the wrong tier gets
//! chosen.
//!
//! The pairwise cover reduces cells by 80 % and fixtures by only 30 %, and the
//! floor is structural: pairwise(platform × lang) needs one fixture per pair and
//! there are 29 declared pairs, so it cannot be tuned away. A middle tier costing
//! 70 % of the sweep is one nobody runs — the failure mode RFC-0061 exists to fix
//! — and pairwise(platform × lang) is also exactly the interaction the
//! 0268 / 0245 / 0332 class lives in, so it cannot simply be dropped either.
//!
//! Hence two lanes: [`CiLane::Tier2`] is 1-wise and affordable per change,
//! [`CiLane::Tier2Nightly`] is the pairwise cover on a nightly cadence. Cheap
//! enough to run, thorough enough to catch the class — a day later rather than
//! pre-merge. The nightly lane keeps rmw and kind in the pairing: over
//! pairwise(platform × lang) alone it costs ~4 more coordinates, and a lane that
//! is not on the critical path should not trade coverage that cheap.
//!
//! Note the ladder is not monotone in CELLS — tier 1 picks 17 and tier 2 picks 11
//! — because tier 1's cells are all native and a native fixture is nearly free.
//! Cell count is the wrong unit; `the_ladder_is_monotone_in_fixture_cost` asserts
//! the ordering in coordinates so that confusion cannot come back — except
//! between tier 1 and tier 2, which are not nested (ESP32 going dormant, issue
//! 1525, took tier 2 to 11 coordinates against tier 1's 12); there it asserts
//! that tier 2 reaches platforms tier 1 does not.
//!
//! # Why a set cover and not a covering array
//!
//! The axes are not independent — an RMW is not available on every platform — so
//! "pairwise" here means: choose a minimum subset of DECLARED cells such that
//! every (axis_i = a, axis_j = b) pair occurring in any declared cell occurs in
//! the chosen subset. Greedy is adequate (within a `ln n` factor; the input is a
//! couple of hundred cells), and ties break on the cell's debug rendering so the
//! chosen set is deterministic for a fixed table.

use crate::{
    lane_scope::Capability,
    matrix::{Cell, Config, PlatformId},
};

/// Every Runtime cell the tiers select over — baked cells (`matrix::CELLS`) AND
/// interop/bridge cells (`crate::interop::CELLS`), issue 0352 / phase-324.
///
/// `Kind::Interop` and `Kind::Bridge` are values of the `kind` axis the tiers
/// cover (tier 1 is 1-wise over kind), so moving the interop/bridge cells into
/// their own list must not remove them from the selection pool — or tier 1 would
/// silently stop covering the interop/bridge wiring it always did.
fn all_runtime_cells() -> impl Iterator<Item = &'static Cell> {
    crate::matrix::runtime_cells().chain(crate::interop::runtime_cells().map(|ic| &ic.cell))
}
use std::collections::BTreeSet;

/// A CI lane. See RFC-0061 for the ladder (tier 0 runs no cells at all, tier 3
/// runs everything, so neither needs a computed selection).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CiLane {
    /// Native only: every core code path once, and every language against every
    /// RMW. What `just ci` should mean — minutes, on the host, where a failure is
    /// cheap to debug.
    Tier1,
    /// 1-wise over platform × lang × rmw × kind: every declared value of each
    /// axis appears at least once, no pairing. What `just ci-matrix` runs — the
    /// per-change gate that has to be affordable enough to actually get run.
    Tier2,
    /// Pairwise over platform × lang × rmw × kind. What `just ci-matrix-nightly`
    /// runs — the interaction coverage tier 2 gives up in exchange for being
    /// cheap. See [`ALL`] for why the split exists.
    Tier2Nightly,
    /// RFC-0122 D8's per-merge set: on each host witness board, every zenoh
    /// `Example` cell in Rust, C and C++. NOT a cover — every such cell. The
    /// 2026-11-12 ruling (phase-535 W8, RFC-0122 D9) moved those boards to a
    /// daily cadence, so this lane is a RE-MEASUREMENT tool: run per board by
    /// the dispatch-only `merge-runtime.yml` (`NROS_LANE_MODULE`,
    /// `scripts/build/fixture-lane.sh`), never part of `CI`.
    Merge,
}

/// Every computed lane, so tests and tooling iterate rather than enumerate.
pub const ALL: [CiLane; 4] = [
    CiLane::Tier1,
    CiLane::Tier2,
    CiLane::Tier2Nightly,
    CiLane::Merge,
];

/// How wide a lane's TEST RUN is.
///
/// Deliberately a separate type from [`CiLane`], because it answers a different
/// question. See [`CiLane::run_scope`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RunScope {
    // Issue 1900 — a `Linux` variant stood here: "the recipe filters the run
    // to host binaries by NAME (`lane-filter.sh linux`, via
    // `NROS_TEST_SCOPE=linux`)". No lane had declared it since phase-395 W19,
    // and the recipe-side reader of `NROS_TEST_SCOPE` is gone, so a name scope
    // is no longer expressible. Coordinates are the one mechanism.
    /// The recipe runs the whole suite — no filtering of any kind.
    All,
    /// The recipe runs every test binary, but the fixture RESOLVER skips any
    /// fixture whose manifest row sits outside [`coords`] — phase-340 W3.
    ///
    /// Name-based filtering cannot express this (issue 0357 / 0482): tier 2 is
    /// 1-wise over platform, so every platform is in the lane and a
    /// platform-token filter excludes nothing, while the actual saving is in
    /// lang × rmw *within* a platform, which test names do not encode. The
    /// selection therefore happens where the test↔fixture binding physically
    /// exists — see `crate::fixtures::lane`, which derives it from the same
    /// `row_coord` the BUILD filters on.
    LaneCoords,
}

impl CiLane {
    /// The lane token `just build-test-fixtures lane=…` and
    /// `scripts/build/fixture-lane.sh` spell this lane with.
    pub fn lane_token(self) -> &'static str {
        match self {
            CiLane::Tier1 => "tier1",
            CiLane::Tier2 => "tier2",
            CiLane::Tier2Nightly => "tier2-nightly",
            CiLane::Merge => "merge",
        }
    }

    /// The FIXTURE BUILD LANE that covers this lane's run — the `lane=` a
    /// `build-test-fixtures` must have been given for the run's fixtures to
    /// exist.
    ///
    /// Derived from [`CiLane::run_scope`], never declared twice:
    ///
    /// * [`RunScope::All`] — every coordinate is resolved, so nothing short of
    ///   `all` covers it.
    /// * [`RunScope::LaneCoords`] — the run resolves exactly this lane's
    ///   coordinates, so this lane's own build covers it. That equality is the
    ///   whole of phase-340 W3: build-set and run-set are one computation.
    ///
    /// `nros_lane_build_lane` in `scripts/build/fixture-lane.sh` is the runtime
    /// implementation; `tests/lane_build_covers_run.rs` asserts the two agree
    /// for every lane.
    pub fn build_lane(self) -> &'static str {
        match self.run_scope() {
            RunScope::All => "all",
            RunScope::LaneCoords => self.lane_token(),
        }
    }

    /// The host capabilities this lane does NOT claim — issue 1758, the
    /// scope's second axis beside its coordinates.
    ///
    /// Every tier lane declines a stock ROS 2 install. Their runners carry the
    /// zenoh router and no ROS 2 CLI, and the ROS 2 interop tests belong to the
    /// live-peer lane (`.config/interop-verdicts.toml`), so in these lanes those
    /// tests are deselections. This is a property of the LANE: `just ci tier1`
    /// and `just test tier1` export the same value, through
    /// `nros_lane_unclaimed` in `scripts/build/fixture-lane.sh`, which
    /// `tests/lane_build_covers_run.rs` binds to this declaration.
    pub fn unclaimed(self) -> &'static [Capability] {
        match self {
            CiLane::Tier1 | CiLane::Tier2 | CiLane::Tier2Nightly | CiLane::Merge => &[
                Capability::Ros2,
                Capability::HostBridge,
                Capability::RtScheduling,
            ],
        }
    }

    /// [`CiLane::unclaimed`] spelled as the `NROS_TEST_UNCLAIMED` value.
    pub fn unclaimed_env_value(self) -> String {
        self.unclaimed()
            .iter()
            .map(|c| c.token())
            .collect::<Vec<_>>()
            .join(",")
    }
}

impl CiLane {
    /// Which TESTS this lane's recipe executes — and therefore, through
    /// [`CiLane::build_lane`], which fixtures must EXIST for it.
    ///
    /// # Why this is not `coords(lane)` (issue 0482)
    ///
    /// Two different questions get asked of a lane, and they have different
    /// answers:
    ///
    /// * **which fixtures must be FRESH** — [`coords`], the lane's own cell
    ///   selection. Legitimately narrow; this is the whole tier-2 saving.
    /// * **which fixtures must EXIST** — a property of the RUN. `ci-matrix`
    ///   invokes `test-all` with no `NROS_TEST_SCOPE`, so every test binary
    ///   executes and every coordinate's fixtures are resolved.
    ///
    /// They used to be answered from the one lane name as if they were the same
    /// question: `_require-fixtures` was handed `NROS_FIXTURE_LANE=tier2` and
    /// asked "does the stamp cover tier 2?", to which a `lane=tier2` build is a
    /// perfectly good answer. The preflight passed and the RUN then discovered,
    /// one test at a time, that 34 of 47 coordinates had never been built —
    /// ~231 failures after a build that reported success.
    ///
    /// The justfile already said the build had to be `all`; a comment is not a
    /// gate. Declaring it here makes `_require-fixtures` derive the requirement
    /// from the same place the recipe derives its run narrowing, so the two
    /// cannot drift, and narrowing a lane's run is ONE edit here that both
    /// consumers follow.
    ///
    /// # phase-340 W3 — tier 2 became cheap as well as honest
    ///
    /// This used to read `Tier2 | Tier2Nightly => RunScope::All`, with a comment
    /// saying a coordinate-granular test selection was inexpressible. It is not:
    /// the fixture RESOLVER can attribute a resolved artifact back to its
    /// manifest row (`crate::fixtures::lane`), because the row's artifact root
    /// is where the build wrote it. So these lanes narrow at resolution time
    /// and their own build now covers their run.
    pub fn run_scope(self) -> RunScope {
        match self {
            // phase-395 W19 — COORDINATES, not names.
            //
            // (The paragraph that stood here said tier 1 was "host-only by
            // construction" and "kept NAME-based", i.e. it stated the premise
            // this arm had already replaced. Both halves are false now: tier 1
            // selects `threadx-linux,c,zenoh` and `zephyr,rust,zenoh`, and `just
            // ci` exports `NROS_TEST_COORDS`. Removed with issue 1314, whose
            // whole cost was that same retired premise surviving in a test.)
            //
            // This was `Native`, a name-based filter, and that is the coarse end
            // of "scope precisely rather than run-and-skip": it selects by test
            // NAME, so a test it cannot name is either dragged in or excluded
            // wholesale. It excluded `zephyr` and `threadx` outright — the very
            // platforms tier 1 promises — and no token spelling fixes that,
            // because `zephyr` also matches `zephyr_cortex_m_qemu`.
            //
            // Coordinate scoping is what tier 2 already does since phase-340 W3,
            // and it makes the selection exact: the resolver deselects by
            // coordinate, so the lane runs its cover and nothing else. It also
            // makes the BUILD and the RUN the same question again, which is why
            // `nros_lane_build_lane` can now map tier 1 to itself.
            CiLane::Tier1 => RunScope::LaneCoords,
            // Every test binary still executes; the resolver skips fixtures
            // outside `coords(lane)` — exactly the rows `--coords-from` told the
            // build to omit.
            CiLane::Tier2 | CiLane::Tier2Nightly => RunScope::LaneCoords,
            // A shard builds one board's slice of these coordinates and its run
            // resolves the same slice (`NROS_LANE_MODULE` narrows both halves).
            CiLane::Merge => RunScope::LaneCoords,
        }
    }
}

/// The axes, addressed positionally so requirements can be built generically.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Axis {
    Platform,
    Lang,
    Rmw,
    Workload,
    Kind,
    /// RFC-0051 §7a / RFC-0061 amendment 2026-10-22 (phase-510 W6) — the
    /// build configuration. SET-valued, so [`values`] yields one value per
    /// member (`none` for the default build), and a cell with two
    /// configurations covers both.
    Config,
}

fn values(c: &Cell, a: Axis) -> Vec<String> {
    match a {
        Axis::Config if c.config.is_empty() => vec!["none".into()],
        Axis::Config => c.config.iter().map(|k| format!("{k:?}")).collect(),
        _ => vec![value(c, a)],
    }
}

fn value(c: &Cell, a: Axis) -> String {
    match a {
        Axis::Platform => format!("{:?}", c.platform),
        Axis::Lang => format!("{:?}", c.lang),
        Axis::Rmw => format!("{:?}", c.rmw),
        Axis::Workload => format!("{:?}", c.workload),
        Axis::Kind => format!("{:?}", c.kind),
        Axis::Config => values(c, a).join("+"),
    }
}

/// One thing a lane must cover: a single axis value, or a pair of them.
type Req = String;

fn singles(c: &Cell, axes: &[Axis]) -> Vec<Req> {
    axes.iter()
        .flat_map(|&a| {
            values(c, a)
                .into_iter()
                .map(move |v| format!("1|{a:?}={v}"))
        })
        .collect()
}

fn pairs(c: &Cell, axes: &[Axis]) -> Vec<Req> {
    let mut out = Vec::new();
    for (i, &a) in axes.iter().enumerate() {
        for &b in &axes[i + 1..] {
            for va in values(c, a) {
                for vb in values(c, b) {
                    out.push(format!("2|{a:?}={va}|{b:?}={vb}"));
                }
            }
        }
    }
    out
}

/// RFC-0061 amendment 2026-10-22 — `config` pairs with `platform` ALONE in
/// the nightly cover: a configuration's defects are build-shaped, which is
/// what differs between platforms (issue 0814), and nothing in the defect
/// catalogue needs it paired with lang, rmw, kind or workload. The default
/// build (`none`) is excluded: every platform's cells already cover it.
fn config_platform_pairs(c: &Cell) -> Vec<Req> {
    c.config
        .iter()
        .map(|k| format!("2|Platform={:?}|Config={k:?}", c.platform))
        .collect()
}

/// phase-466 W5 — every realtime-tiers cell is its OWN requirement in the
/// nightly cover. Phase-330 handed over "a verdict from `realtime_sched_tasks_e2e` on
/// every RTOS cell", which is a promise per CELL, and a pairwise cover makes no
/// promise about any one cell: it picked `zephyr,cpp,xrce` and
/// `freertos,cpp,cyclonedds` for the Zephyr and FreeRTOS C++ pairs, so the four
/// realtime C++ rows at `zephyr,cpp,zenoh` / `freertos,cpp,zenoh` (and the three
/// `sched_dims` cells on the same workspace fixtures) ran in NO scheduled lane
/// (read off nightlies 40833557587 and 41018247377). Keyed on the consumer, not
/// the workload, so the FVP cell — its own lane, phase-477 — stays out.
fn realtime_cell_reqs(c: &Cell) -> Vec<Req> {
    if crate::matrix::consumer_of(c) == Some(crate::matrix::Consumer::RealtimeSchedTasks) {
        vec![format!("3|RealtimeSchedTasks={c:?}")]
    } else {
        Vec::new()
    }
}

/// phase-544 W2 (issue 2273) -- the violation-channel cell is its OWN
/// requirement in tier 2. Tier 2 covers platform, lang, rmw and kind 1-wise and
/// never the workload, so no cover is obliged to pick it, and the measured
/// cover did not (its coordinate `zephyr-cortex-m,cpp,zenoh` was outside the
/// lane). The phase's acceptance is that the cell runs in tier 2: the arming
/// and the latency measurement on an emulated core's own timer are what the
/// board's verdicts were taken on, and a 1-wise cover makes no promise about
/// one cell. Keyed on the consumer, like [`realtime_cell_reqs`].
fn pinned_tier2_reqs(c: &Cell) -> Vec<Req> {
    match crate::matrix::consumer_of(c) {
        Some(crate::matrix::Consumer::ViolationChannel) => {
            vec![format!("3|ViolationChannel={c:?}")]
        }
        // GitHub #6820 -- both images, the handoff and its negative control,
        // so the lane never runs one without the other.
        Some(crate::matrix::Consumer::FreertosPassTailHandoff) => {
            vec![format!("3|PassTailHandoff={c:?}")]
        }
        _ => Vec::new(),
    }
}

fn spec(lane: CiLane) -> (Vec<Axis>, Vec<Axis>) {
    match lane {
        // 1-wise(platform, workload, kind) + pairwise(lang × rmw).
        //
        // `Platform` is what makes the pool above matter: the greedy walk is
        // driven by REQUIREMENTS, not candidates, so a platform satisfying no
        // requirement is never chosen. Measured — without it the cover stayed
        // 10 cells and Linux-only however wide the pool got; with it, 12 cells
        // covering all three tier-1 platforms.
        CiLane::Tier1 => (
            vec![Axis::Platform, Axis::Workload, Axis::Kind, Axis::Config],
            vec![Axis::Lang, Axis::Rmw],
        ),
        // 1-wise(platform, lang, rmw, kind) — every declared value once, no
        // pairing. 14 of 50 coordinates (gated by `documented_lane_table_is_live`).
        CiLane::Tier2 => (
            vec![
                Axis::Platform,
                Axis::Lang,
                Axis::Rmw,
                Axis::Kind,
                Axis::Config,
            ],
            vec![],
        ),
        // pairwise(platform × lang × rmw × kind); workload deliberately absent —
        // tier 1 already ran every workload, and workload selects
        // platform-independent logic, so repeating it costs cells and buys nothing.
        CiLane::Tier2Nightly => (
            vec![],
            vec![Axis::Platform, Axis::Lang, Axis::Rmw, Axis::Kind],
        ),
        // Not a cover (every pool cell is chosen, see `cells`); the axes are
        // the ones `lanes_touch_every_declared_value_of_every_axis_they_cover`
        // asserts the selection reaches: every host witness board, every language.
        CiLane::Merge => (vec![Axis::Platform, Axis::Lang], vec![]),
    }
}

/// The host witness boards with an automated cadence in `board-support.toml`
/// (Linux, Zephyr native_sim, ThreadX Linux), asserted equal to the registry
/// by `tier1_pool_matches_board_registry`. They were the `cadence = "merge"`
/// boards until the phase-535 W8 ruling (2026-11-12) made them `daily`.
fn is_host_witness_board(p: PlatformId) -> bool {
    matches!(
        p,
        PlatformId::Linux | PlatformId::ZephyrNativeSim | PlatformId::ThreadxLinux
    )
}

/// Configurations tier 1 does not cover. Tier 1 is the host-only tier that
/// builds native fixtures, and its 1-wise config requirement would otherwise
/// pick a configuration's only cell whatever its coordinate. `Ctf`'s only cell
/// is a Zephyr C image (only the C sched task runner installs the trace sink),
/// which would add `zephyr,c,zenoh` to tier 1's fixture build (issue 2766). It
/// stays in the nightly cover (platform x config) and in tier 3.
pub const TIER1_EXCLUDED_CONFIGS: &[Config] = &[Config::Ctf];

fn is_tier1_excluded_config(c: &Cell) -> bool {
    c.config.iter().any(|k| TIER1_EXCLUDED_CONFIGS.contains(k))
}

fn pool(lane: CiLane) -> Vec<&'static Cell> {
    match lane {
        // phase-395 W19 — the tier-1 PLATFORMS, not just the host.
        //
        // `board-support.toml` is the SSoT for which platforms a tier promises,
        // and this list is asserted equal to it by
        // `tier1_pool_matches_board_registry` below. Hardcoding it WITHOUT that
        // test is what made three places disagree: the registry promised three
        // platforms, this pool named one, and `lane-filter.sh linux` excluded
        // the other two outright.
        CiLane::Tier1 => all_runtime_cells()
            .filter(|c| is_host_witness_board(c.platform) && !is_tier1_excluded_config(c))
            .collect(),
        // RFC-0122 D8 — the behaviour pairs (zenoh, three languages) on each
        // host witness board. `Example` is the pair cell's kind (RFC-0122 D4); the
        // run is coordinate-scoped, so the board's witnesses at the same
        // coordinates build and run with them.
        CiLane::Merge => all_runtime_cells()
            .filter(|c| {
                is_host_witness_board(c.platform)
                    && c.rmw == crate::matrix::Rmw::Zenoh
                    && matches!(
                        c.lang,
                        crate::matrix::Lang::Rust
                            | crate::matrix::Lang::C
                            | crate::matrix::Lang::Cpp
                    )
                    && c.kind == crate::matrix::Kind::Example
            })
            .collect(),
        // phase-542 W5 -- a platform with its own lane is in no tier's pool. Its
        // cells would otherwise enter the 1-wise and pairwise covers (PX4 is the
        // only uORB platform, so the cover HAS to pick it) and these lanes would
        // claim a platform their runners cannot build.
        CiLane::Tier2 | CiLane::Tier2Nightly => all_runtime_cells()
            .filter(|c| c.platform.own_lane().is_none())
            .collect(),
    }
}

fn reqs_of(c: &Cell, lane: CiLane) -> BTreeSet<Req> {
    let (s, p) = spec(lane);
    let mut out: BTreeSet<Req> = singles(c, &s).into_iter().chain(pairs(c, &p)).collect();
    if matches!(lane, CiLane::Tier2Nightly) {
        out.extend(config_platform_pairs(c));
        out.extend(realtime_cell_reqs(c));
    }
    if matches!(lane, CiLane::Tier2) {
        out.extend(pinned_tier2_reqs(c));
    }
    out
}

/// The cells this lane runs.
///
/// Deterministic for a fixed [`crate::matrix::CELLS`]: greedy set cover with a
/// lexicographic tie-break on the cell's debug rendering. Adding a cell can still
/// reshuffle the chosen set — that is inherent to greedy cover, and why the
/// selection is recomputed rather than committed.
pub fn cells(lane: CiLane) -> Vec<&'static Cell> {
    let candidates = pool(lane);
    // The merge lane is a promise about every pool cell, not a cover.
    if lane == CiLane::Merge {
        return candidates;
    }
    let universe: BTreeSet<Req> = candidates.iter().flat_map(|c| reqs_of(c, lane)).collect();

    let mut covered: BTreeSet<Req> = BTreeSet::new();
    let mut chosen: Vec<&'static Cell> = Vec::new();
    let mut remaining: Vec<&'static Cell> = candidates;

    while covered != universe {
        // Most new requirements wins; ties break on the debug rendering so the
        // result does not depend on iteration order or hash seeds.
        let best = remaining
            .iter()
            .enumerate()
            .max_by_key(|(_, c)| {
                let gain = reqs_of(c, lane).difference(&covered).count();
                (gain, std::cmp::Reverse(format!("{c:?}")))
            })
            .map(|(i, _)| i);

        let Some(i) = best else { break };
        let cell = remaining.remove(i);
        if reqs_of(cell, lane).is_subset(&covered) {
            break; // nothing left can add coverage
        }
        covered.extend(reqs_of(cell, lane));
        chosen.push(cell);
    }
    chosen
}

/// The distinct `platform,lang,rmw` FIXTURE coordinates this lane needs, in the
/// spelling `examples/fixtures.toml` uses.
///
/// This — not [`cells`]`.len()` — is what a lane costs, because cells share
/// fixtures and a fixture build is the expensive part. Consumed by the
/// `lane-coords` binary, `fixtures-manifest.py --coords-from` and
/// `NROS_FIXTURE_COORDS`, so a lane's build, its staleness gate and its test
/// selection all derive from one computation.
pub fn coords(lane: CiLane) -> BTreeSet<String> {
    cells(lane)
        .iter()
        .flat_map(|c| {
            let (lang, rmw) = (
                format!("{:?}", c.lang).to_lowercase(),
                format!("{:?}", c.rmw).to_lowercase(),
            );
            c.platform
                .fixture_tokens()
                .iter()
                .map(move |p| format!("{p},{lang},{rmw}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The text of one `just` recipe: its header line plus every indented or blank
    /// line under it (issue 1057).
    ///
    /// Stops at the first column-0 non-blank line — including a comment, which is
    /// where the NEXT recipe's doc block starts. Running past it would let a
    /// neighbouring recipe's prose satisfy or break an assertion, and the tier
    /// recipes document each other constantly.
    fn recipe_body(text: &str, name: &str) -> Option<String> {
        let mut lines = text.lines().skip_while(|l| {
            !(l.starts_with(name) && l[name.len()..].starts_with([':', ' ']) && l.contains(':'))
        });
        let header = lines.next()?;
        let mut body = String::from(header);
        for l in lines {
            if !l.is_empty() && !l.starts_with([' ', '\t']) {
                break;
            }
            body.push('\n');
            body.push_str(l);
        }
        Some(body)
    }

    /// Private recipes a body delegates to, e.g. `just ci::_matrix-run` (issue 1057).
    ///
    /// Only `_`-prefixed names: a tier delegating to another PUBLIC tier is a
    /// different relationship (the ladder, checked elsewhere), while a private
    /// delegate is an implementation split of the same recipe and carries the same
    /// obligations.
    fn delegated_recipes(body: &str) -> Vec<String> {
        let mut out = Vec::new();
        for (_, rest) in body
            .match_indices("just ")
            .map(|(i, m)| (i, &body[i + m.len()..]))
        {
            let token: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':'))
                .collect();
            // MODULE-QUALIFIED private only (`just ci::_matrix-run`). An
            // UNQUALIFIED private delegate (`just _lane-gate`) is a recipe in
            // the ROOT justfile, which the caller has not loaded — it could
            // never resolve here, and accepting it is what forced the lookup to
            // tolerate a miss. Nothing is lost: the one such delegate in the
            // tier recipes is `_lane-gate`, a fixture preflight that exports no
            // `NROS_TEST_*` at all.
            let Some((_, name)) = token.split_once("::") else {
                continue;
            };
            if name.starts_with('_') && !out.iter().any(|n| n == name) {
                out.push(name.to_string());
            }
        }
        out
    }

    fn axis_values(cells: &[&'static Cell], a: Axis) -> BTreeSet<String> {
        // Per MEMBER for the set-valued `Config` axis, as the cover reads it.
        cells.iter().flat_map(|c| values(c, a)).collect()
    }

    #[test]
    fn lanes_are_deterministic() {
        for lane in ALL {
            let a: Vec<_> = cells(lane).iter().map(|c| format!("{c:?}")).collect();
            let b: Vec<_> = cells(lane).iter().map(|c| format!("{c:?}")).collect();
            assert_eq!(a, b, "{lane:?} selection must not vary between calls");
        }
    }

    /// phase-542 W5 -- a platform with its own lane ([`PlatformId::own_lane`])
    /// is selected by no tier, has a Runtime cell for that job to run (else the
    /// declaration is stale), and its job exists and runs the declared recipe.
    /// Negative control: without the `own_lane` filter in [`pool`], tier 2's
    /// 1-wise cover picks the PX4 cell, the only uORB one.
    #[test]
    fn own_lane_platforms_are_in_no_tier_and_their_job_runs_them() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");
        let mut declared = 0;
        for &p in PlatformId::ALL {
            let Some(lane) = p.own_lane() else { continue };
            declared += 1;
            for tier in ALL {
                let picked: Vec<String> = cells(tier)
                    .iter()
                    .filter(|c| c.platform == p)
                    .map(|c| format!("{c:?}"))
                    .collect();
                assert!(
                    picked.is_empty(),
                    "{tier:?} selects {p:?} cells, which run only in `{}`: {picked:?}",
                    lane.job
                );
            }
            assert!(
                crate::matrix::runtime_cells().any(|c| c.platform == p),
                "{p:?} declares its own lane `{}` but has no Runtime cell for it to run",
                lane.job
            );
            let path = format!("{root}/{}", lane.workflow);
            let text =
                std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
            let head = format!("  {}:", lane.job);
            let start = text
                .lines()
                .position(|l| l == head)
                .unwrap_or_else(|| panic!("{path} has no job `{}` ({p:?}'s own lane)", lane.job));
            let body: Vec<&str> = text
                .lines()
                .skip(start + 1)
                .take_while(|l| {
                    l.is_empty() || l.starts_with("   ") || l.trim_start().starts_with('#')
                })
                .collect();
            assert!(
                body.iter().any(|l| l.contains(lane.recipe)),
                "job `{}` in {path} does not run `{}`, the recipe {p:?}'s own lane names",
                lane.job,
                lane.recipe
            );
        }
        assert!(
            declared > 0,
            "no platform declares its own lane; retire this test with the last one"
        );
    }

    #[test]
    fn tier1_covers_only_host_executable_platforms() {
        // Tier 1 is the host-executable lane: a cross-run platform's evidence
        // is tier 2's. (It promised every merge until the phase-535 W8
        // ruling, 2026-11-12, moved its boards to a daily cadence.)
        for c in cells(CiLane::Tier1) {
            assert!(
                matches!(
                    c.platform,
                    PlatformId::Linux | PlatformId::ZephyrNativeSim | PlatformId::ThreadxLinux
                ),
                "tier 1 runs host-executable platforms only, got {c:?}"
            );
        }
    }

    /// The pool above is a hardcoded list, and `board-support.toml` is the SSoT.
    /// Hardcoding WITHOUT this assertion is exactly how the two drifted apart:
    /// the registry promised three tier-1 platforms while the pool named one,
    /// and nothing noticed because nothing compared them. Since phase-522 W4
    /// the registry states it as `cadence = "merge"` (RFC-0114 D10); since the
    /// phase-535 W8 ruling (2026-11-12) those boards are `daily`, so the
    /// registry fact is "a host witness row with an automated cadence".
    #[test]
    fn tier1_pool_matches_board_registry() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root");
        let out = std::process::Command::new("python3")
            .arg(root.join("scripts/check-board-tiers.py"))
            .arg("--print-cadence")
            .current_dir(root)
            .output();
        let Ok(out) = out else {
            crate::unmet!("python3 unavailable — cannot read the board registry");
        };
        if !out.status.success() {
            crate::unmet!(
                "check-board-tiers --print-cadence failed; the registry could not be read"
            );
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let mut registry: Vec<&str> = text
            .lines()
            .filter_map(|l| {
                let mut f = l.split('\t');
                let plat = f.next()?;
                let cadence = f.next()?;
                let runs = f.next()?;
                let breadth = f.next()?;
                (runs == "host"
                    && breadth == "witness"
                    && matches!(cadence, "merge" | "daily" | "weekly"))
                .then_some(plat)
            })
            .collect();
        registry.sort_unstable();

        let mut pooled: Vec<String> = pool(CiLane::Tier1)
            .iter()
            .map(|c| format!("{:?}", c.platform))
            .collect();
        pooled.sort_unstable();
        pooled.dedup();

        assert_eq!(
            pooled, registry,
            "the tier-1 POOL and packages/boards/board-support.toml's host \
             witness rows with an automated cadence disagree.\n\
             The registry is the source of truth for which platforms tier 1 runs; \
             update `pool(CiLane::Tier1)` to match, or change the registry \
             deliberately."
        );

        // phase-535 W8 — the merge lane is the re-measurement set for a
        // per-merge cadence on the same boards, so it reaches every one of
        // them and nothing else.
        let mut merge: Vec<String> = cells(CiLane::Merge)
            .iter()
            .map(|c| format!("{:?}", c.platform))
            .collect();
        merge.sort_unstable();
        merge.dedup();
        assert_eq!(
            merge, registry,
            "the merge lane's boards and packages/boards/board-support.toml's \
             host witness rows with an automated cadence disagree"
        );
    }

    /// Issue 0393 — `build-test-fixtures-leaves` narrows its fan-out by FILTERING
    /// a hardcoded, deliberately-ordered platform list (zephyr first and solo,
    /// because it wants the whole job budget). Order is a scheduling property, so
    /// the list stays; but a module that a lane can select and the list does not
    /// name would be filtered out silently — the lane would build less than it
    /// gates, and the run would fail "Binary not found" with no clue why.
    ///
    /// So: the justfile's list must be a SUPERSET of every module the matrix can
    /// produce. Adding a platform to `matrix::CELLS` without adding it there
    /// fails here instead of in a sweep three hours later.
    #[test]
    fn build_fanout_names_every_module_the_matrix_can_select() {
        // This one DOES read the root justfile: the fan-out loop lives there,
        // not in a module.
        let justfile = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../justfile");
        let Ok(text) = std::fs::read_to_string(justfile) else {
            // A SKIP, not a `return`: a return from a test is a PASS, and this
            // one would pass having gated nothing.
            crate::unmet!("no root justfile at {justfile} (out-of-tree checkout)");
        };
        // The canonical ordered list — the one the make graph filters.
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("for platform in zephyr linux qemu"))
            .unwrap_or_else(|| {
                panic!(
                    "justfile: canonical fixture platform list not found — if it was \
                     renamed or reordered, update this gate rather than deleting it"
                )
            });
        let listed: BTreeSet<&str> = line
            .trim_start_matches("for platform in")
            .trim_end_matches("; do")
            .split_whitespace()
            .collect();

        // A platform no cell builds (PX4, dormant ESP32 — issue 1525) has nothing
        // for the fan-out to build; `matrix::platform_is_built` is the one rule.
        let needed: BTreeSet<&str> = PlatformId::ALL
            .iter()
            .filter(|p| crate::matrix::platform_is_built(**p))
            .map(|p| p.just_module())
            .collect();
        let missing: Vec<&&str> = needed.difference(&listed).collect();
        assert!(
            missing.is_empty(),
            "justfile `build-test-fixtures-leaves` does not name {missing:?}; a lane \
             selecting that module would build nothing for it.\n  listed:  {listed:?}\n  \
             matrix:  {needed:?}"
        );
    }

    /// Issue 0482 — the justfile recipe must set the `NROS_TEST_SCOPE` its lane
    /// declares, and must not build a NARROWER fixture lane than that run needs.
    ///
    /// The defect: `ci-matrix` runs the whole suite (no `NROS_TEST_SCOPE`) while
    /// `_require-fixtures` was asked only "does the stamp cover tier 2?". A
    /// `just build-test-fixtures lane=tier2` therefore satisfied the preflight
    /// and the run mass-failed on fixtures the lane had never built.
    /// `run_scope()` is now the one declaration both sides read; this asserts
    /// the recipes agree with it, because the recipes are where the lane
    /// actually reaches a runner.
    ///
    /// Deliberately checked against the RECIPE TEXT rather than trusting the
    /// declaration: the declaration is only worth something if the thing that
    /// runs obeys it, and `ci_tier_ladder_matches_justfile_recipes` set the
    /// precedent that the justfile is a checked consumer of this ladder.
    /// issue 1057 — the extraction itself, because its blind spot is what went
    /// wrong.
    ///
    /// `recipes_run_the_scope_their_lane_declares` read only the NAMED recipe.
    /// When phase-413 turned the tiers into dispatchers, the exports it asserts
    /// on moved into a private delegate and the assertion started measuring a
    /// `case` statement. It went red on main and stayed there, invisible to every
    /// pull request because `check-fast` runs no unit tests.
    ///
    /// So the delegation-following is itself covered, on a synthetic justfile
    /// rather than the real one: a test whose only evidence is the tree it runs
    /// in goes green the moment that tree changes shape again.
    #[test]
    fn a_dispatching_recipe_is_read_through_to_its_private_delegate() {
        let text = "\
tier depth=\"run\":
    #!/usr/bin/env bash
    case \"{{ depth }}\" in
        run)   just ci::_tier-run ;;
        build) just ci::_tier-build ;;
    esac

[private]
_tier-run:
    #!/usr/bin/env bash
    NROS_TEST_COORDS=\"$coords\" just check

[private]
_tier-build:
    #!/usr/bin/env bash
    echo build
";
        let body = recipe_body(text, "tier").expect("the dispatcher");
        assert!(
            !body.contains("NROS_TEST_COORDS="),
            "the dispatcher's own body must NOT carry the export, or this fixture \
             is not reproducing the shape that broke"
        );

        let delegates = delegated_recipes(&body);
        assert_eq!(
            delegates,
            vec!["_tier-run".to_string(), "_tier-build".to_string()],
            "both private delegates must be found, and only the private ones"
        );

        // MODULE-QUALIFIED private only. `just check` is another lane with its
        // own contract; `just _lane-gate` is a ROOT recipe that this text does
        // not contain, and accepting it is what forced the lookup to tolerate a
        // miss — which in turn let a renamed delegate go unnoticed.
        assert_eq!(
            delegated_recipes(
                "tier:\n    just _lane-gate tier2\n    just check\n    just ci::_inner\n"
            ),
            vec!["_inner".to_string()],
            "an unqualified private delegate and a public one must both be skipped"
        );

        // The other half of that rule: a QUALIFIED delegate must resolve. The
        // caller panics when this returns None, and this is the shape it panics
        // on — a dispatcher naming a recipe that is not in its module.
        assert!(
            recipe_body(text, "_tier-renamed").is_none(),
            "a delegate that does not exist must not silently resolve to something"
        );

        let inner = recipe_body(text, "_tier-run").expect("the delegate");
        assert!(
            inner.contains("NROS_TEST_COORDS="),
            "reading through to the delegate is the whole point; got:\n{inner}"
        );
        assert!(
            !inner.contains("echo build"),
            "a recipe body must stop at the next column-0 line, or one delegate's \
             text satisfies an assertion about another"
        );
    }

    #[test]
    fn recipes_run_the_scope_their_lane_declares() {
        use crate::buckets::CiTier;

        // No root-justfile read: `justfile_source()` resolves the file per tier
        // (module recipes live in `just/<mod>.just`) and returns None
        // out-of-tree, which is the guard this used to do by hand.

        for lane in ALL {
            let tier = CiTier::of_lane(lane);
            let recipe = tier.just_recipe();
            // Same resolver as ci_tier_ladder_matches_justfile_recipes — the
            // tiers are module recipes since phase-399 and this test used to
            // look only at column 0 of the root justfile.
            let Some((text, name)) = tier.justfile_source() else {
                continue;
            };
            let Some(mut body) = recipe_body(&text, name) else {
                panic!(
                    "justfile has no `{recipe}` recipe (gated by ci_tier_ladder_matches_justfile_recipes)"
                )
            };

            // issue 1057 — follow a DISPATCHING recipe to the body that runs.
            //
            // phase-413 gave the tiers a `depth` argument, so `matrix` became a
            // `case` that delegates to the private `_matrix-run` /
            // `_matrix-build`, and the exports this test asserts on moved with
            // it. Reading only the named recipe then measured a dispatcher and
            // reported the lane as narrowing nothing — a RED that no pull
            // request can see, because `check-fast` runs no unit tests, and that
            // therefore fails in the merge queue instead.
            //
            // One level deep, deliberately: a dispatcher that delegates to a
            // dispatcher is a shape nothing here has and one this assertion
            // should not quietly accept.
            for delegate in delegated_recipes(&body) {
                // A named delegate that does not resolve is a FAILURE, not a
                // skip (issue 0196's rule). Tolerating a miss leaves exactly the
                // recurrence path this test was just fixed for: rename
                // `_matrix-run` without updating the dispatcher and the
                // assertion silently reads the shorter body again, reporting
                // green on a lane that narrows nothing.
                let inner = recipe_body(&text, &delegate).unwrap_or_else(|| {
                    panic!(
                        "`just {recipe}` dispatches to `{delegate}`, which does not exist in \
                         the same justfile module. Either the delegate was renamed and the \
                         dispatcher not updated, or this test is reading the wrong file — \
                         both are the defect, not a reason to read less:\n{body}"
                    )
                });
                {
                    body.push('\n');
                    body.push_str(&inner);
                }
            }

            let scope = lane.run_scope();
            match scope {
                RunScope::All => assert!(
                    !body.contains("NROS_TEST_SCOPE="),
                    "{lane:?} declares RunScope::All but `just {recipe}` narrows the run with \
                     NROS_TEST_SCOPE — narrow the declaration too, or the required fixture \
                     build (`{}`) is computed for a run that no longer happens:\n{body}",
                    lane.build_lane()
                ),
                // phase-340 W3 — the narrowing is not name-based, so the recipe
                // must hand the RESOLVER the lane's coordinate file. Without it
                // the run silently resolves every coordinate while
                // `_require-fixtures` accepts the lane's own (narrow) build:
                // issue 0482's ~231 STALE failures, with the two sides swapped.
                RunScope::LaneCoords => assert!(
                    body.contains(&format!("{}=", crate::fixtures::lane::RUN_COORDS_ENV)),
                    "{lane:?} declares RunScope::LaneCoords but `just {recipe}` never exports \
                     {} — the run would resolve every coordinate while the preflight accepts a \
                     `lane={}` build:\n{body}",
                    crate::fixtures::lane::RUN_COORDS_ENV,
                    lane.build_lane()
                ),
            }

            // The other half: whatever fixture lane the recipe names must be one
            // `nros_fixtures_stamp_require` will map to a covering build. The
            // recipe may legitimately name the CELL lane (that is what scopes
            // the freshness gate); what it must never do is name a lane the
            // stamp check would then accept a narrower build for. That mapping
            // lives in `fixture-lane.sh` and is exercised by
            // `tests/lane_build_covers_run.rs`; here we only pin that the
            // recipe declares SOME lane, since an unset one silently means
            // `all` and would hide a narrowing.
            assert!(
                body.contains("NROS_FIXTURE_LANE="),
                "`just {recipe}` sets no NROS_FIXTURE_LANE; the fixture gates would \
                 silently fall back to `all` and the lane's scope would be invisible \
                 to them (issue 0443's shape):\n{body}"
            );
        }
    }

    /// The regression this whole module exists for: adding a platform (or RMW, or
    /// language) to the matrix must extend the lane, not be silently skipped.
    #[test]
    fn lanes_touch_every_declared_value_of_every_axis_they_cover() {
        for lane in ALL {
            let chosen = cells(lane);
            let available = pool(lane);
            let (s, p) = spec(lane);
            for a in s.into_iter().chain(p) {
                let want = axis_values(&available, a);
                let got = axis_values(&chosen, a);
                assert_eq!(
                    want,
                    got,
                    "{lane:?} misses {a:?} values {:?}",
                    want.difference(&got).collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn nightly_covers_every_declared_pair_it_claims_to() {
        let lane = CiLane::Tier2Nightly;
        let (_, p) = spec(lane);
        let want: BTreeSet<Req> = pool(lane).iter().flat_map(|c| pairs(c, &p)).collect();
        let got: BTreeSet<Req> = cells(lane).iter().flat_map(|c| pairs(c, &p)).collect();
        assert_eq!(
            want,
            got,
            "uncovered pairs: {:?}",
            want.difference(&got).take(5).collect::<Vec<_>>()
        );
    }

    /// A lane that selected everything would pass every other test here while
    /// defeating the point, so bound the ladder.
    ///
    /// Measured in COORDINATES, not cells. In cells the ladder is not even
    /// monotone — tier 1 picks 17 cells and 1-wise tier 2 picks 11 — because tier
    /// 1's cells are all native and a native fixture is nearly free. Cell count is
    /// the wrong unit for cost; asserting on it would encode the very confusion
    /// that put "tier 2 is 20 % of the sweep" in RFC-0061.
    /// phase-342 W3 — the module's cost table is DOCUMENTATION OF A COMPUTATION,
    /// so recompute it and fail when they part company.
    ///
    /// Four places carried this arithmetic by hand and three had drifted: the
    /// table above said tier 2 = 11 cells / 12 coords and nightly = 37 / 33,
    /// `justfile` said "12 of 47" and "33 of 47", and the code selected 12 / 13
    /// and 35 / 35. Nobody was wrong on purpose — cells move whenever
    /// `matrix::CELLS` does, and prose does not recompute.
    ///
    /// The counts are asserted, the percentages are not: those are a judgement
    /// about cost that rounds, and pinning them would make this gate fire on
    /// noise. Coordinates are the unit (see `the_ladder_is_monotone_in_fixture_cost`).
    /// phase-466 W5 — the nightly selects EVERY realtime-tiers runtime cell,
    /// whatever else the greedy cover picks. Negative control: without
    /// `realtime_cell_reqs` the Zephyr and FreeRTOS C++ cells are missing.
    #[test]
    fn the_nightly_selects_every_realtime_sched_tasks_cell() {
        let chosen = cells(CiLane::Tier2Nightly);
        let missing: Vec<String> = all_runtime_cells()
            .filter(|c| {
                crate::matrix::consumer_of(c) == Some(crate::matrix::Consumer::RealtimeSchedTasks)
            })
            .filter(|c| !chosen.iter().any(|k| std::ptr::eq(*k, *c)))
            .map(|c| format!("{c:?}"))
            .collect();
        assert!(
            missing.is_empty(),
            "realtime-tiers cell(s) no nightly runs:\n  {}",
            missing.join("\n  ")
        );
    }

    /// phase-544 W2 (issue 2273) -- tier 2 selects every cell
    /// [`pinned_tier2_reqs`] pins, at a coordinate tier 2 builds: the 1-wise
    /// cover makes no promise about one cell, so the pin is the only thing that
    /// does. The BUILD half (the cell's west leaf is in the tier-2 build) is
    /// `lane_build_covers_run::the_tier2_build_carries_every_pinned_cell_leaf`.
    /// Negative control (measured): without the `pinned_tier2_reqs` arm in
    /// `reqs_of` the Cortex-M C++ violation cell is missing.
    #[test]
    fn tier2_selects_every_pinned_cell() {
        let chosen = cells(CiLane::Tier2);
        let pinned: Vec<&Cell> = all_runtime_cells()
            .filter(|c| !pinned_tier2_reqs(c).is_empty())
            .collect();
        assert!(
            !pinned.is_empty(),
            "no runtime cell carries a pinned tier-2 requirement -- the \
             ViolationChannel consumer lost its cell, so this test checks nothing"
        );
        let missing: Vec<String> = pinned
            .iter()
            .filter(|c| !chosen.iter().any(|k| std::ptr::eq(*k, **c)))
            .map(|c| format!("{c:?}"))
            .collect();
        assert!(
            missing.is_empty(),
            "pinned cell(s) tier 2 does not run:\n  {}",
            missing.join("\n  ")
        );
        let tier2 = coords(CiLane::Tier2);
        for c in &pinned {
            let lang = format!("{:?}", c.lang).to_lowercase();
            let rmw = format!("{:?}", c.rmw).to_lowercase();
            for p in c.platform.fixture_tokens() {
                let coord = format!("{p},{lang},{rmw}");
                assert!(
                    tier2.contains(&coord),
                    "pinned cell {c:?}: coordinate {coord} is not in tier 2's \
                     coordinates, so no tier-2 build produces its fixture"
                );
            }
        }
    }

    /// Issue 2766 -- a configuration tier 1 excludes reaches no tier-1 cell,
    /// and the nightly cover still runs it.
    #[test]
    fn tier1_excluded_configs_run_nightly_and_not_in_tier1() {
        for k in TIER1_EXCLUDED_CONFIGS {
            assert!(
                !cells(CiLane::Tier1).iter().any(|c| c.config.contains(k)),
                "tier 1 selected a {k:?} cell"
            );
            assert!(
                cells(CiLane::Tier2Nightly)
                    .iter()
                    .any(|c| c.config.contains(k)),
                "no nightly cell runs {k:?}"
            );
        }
    }

    #[test]
    fn documented_lane_table_is_live() {
        let total_coords = {
            let all: BTreeSet<String> = all_runtime_cells()
                .flat_map(|c| {
                    let (lang, rmw) = (
                        format!("{:?}", c.lang).to_lowercase(),
                        format!("{:?}", c.rmw).to_lowercase(),
                    );
                    c.platform
                        .fixture_tokens()
                        .iter()
                        .map(|p| format!("{p},{lang},{rmw}"))
                        .collect::<Vec<_>>()
                })
                .collect();
            all.len()
        };

        // (lane, cells, coords) exactly as the module docs above state them.
        let documented = [
            (CiLane::Tier1, 35, 13),
            (CiLane::Tier2, 24, 17),
            (CiLane::Tier2Nightly, 59, 44),
            (CiLane::Merge, 54, 9),
        ];
        for (lane, want_cells, want_coords) in documented {
            assert_eq!(
                cells(lane).len(),
                want_cells,
                "{lane:?}: the ci_lane module table says {want_cells} cells; recomputed \
                 {}. Update the table (and the justfile comments that quote it).",
                cells(lane).len()
            );
            assert_eq!(
                coords(lane).len(),
                want_coords,
                "{lane:?}: the ci_lane module table says {want_coords} coords; \
                 recomputed {}. Update the table (and the justfile comments).",
                coords(lane).len()
            );
        }
        // phase-511: the cell column is asserted too. It read 231 while the
        // tier-3 row was only ever checked for its coordinates.
        let total_cells = all_runtime_cells().count();
        assert_eq!(
            total_cells, 317,
            "the table's tier-3 cell count (317) is stale; recomputed {total_cells}"
        );
        assert_eq!(
            total_coords, 60,
            "the table's tier-3 denominator (60 coordinates) is stale; recomputed \
             {total_coords}"
        );
    }

    #[test]
    fn the_ladder_is_monotone_in_fixture_cost() {
        let all: BTreeSet<String> = all_runtime_cells()
            .flat_map(|c| {
                let (lang, rmw) = (
                    format!("{:?}", c.lang).to_lowercase(),
                    format!("{:?}", c.rmw).to_lowercase(),
                );
                c.platform
                    .fixture_tokens()
                    .iter()
                    .map(move |p| format!("{p},{lang},{rmw}"))
            })
            .collect();
        let t1 = coords(CiLane::Tier1).len();
        let t2 = coords(CiLane::Tier2).len();
        let tn = coords(CiLane::Tier2Nightly).len();

        assert!(t1 > 0 && t2 > 0 && tn > 0, "empty lane: {t1}/{t2}/{tn}");
        assert!(
            t2 < tn && tn < all.len() && t1 < tn,
            "ladder must cost strictly more at each rung: \
             tier1={t1} tier2={t2} nightly={tn} all={}",
            all.len()
        );
        // Tier 1 and tier 2 are NOT nested, so their SIZES are not ordered:
        // tier 1 is the host-executable coordinates in full, tier 2 is one of
        // each value across every platform. This asserted `tier1 <= tier2` and
        // held at exactly 12 = 12 until ESP32 went dormant (issue 1525), when
        // tier 2's 1-wise cover needed one coordinate fewer (11). The count was
        // never the cost — tier 1's coordinates are host builds, tier 2's are
        // mostly cross builds. What the ladder needs from tier 2 is that it
        // REACHES what tier 1 cannot: platforms outside the host set.
        let platforms = |lane: CiLane| -> BTreeSet<String> {
            coords(lane)
                .iter()
                .map(|c| c.split(',').next().unwrap_or_default().to_string())
                .collect()
        };
        let beyond: Vec<String> = platforms(CiLane::Tier2)
            .difference(&platforms(CiLane::Tier1))
            .cloned()
            .collect();
        assert!(
            !beyond.is_empty(),
            "tier 2 reaches no platform tier 1 does not — it would be a smaller \
             tier 1, not a middle rung"
        );
        // The point of splitting tier 2: the per-change gate has to be cheap
        // enough that it gets run. If it ever creeps past a third of the sweep it
        // has stopped being a middle tier.
        assert!(
            t2 * 3 <= all.len(),
            "tier 2 ({t2}) must stay under a third of the sweep ({}) — \
             it is the lane that runs on every core change",
            all.len()
        );
    }

    /// Tier 2 gives up pairing to stay cheap; the nightly lane is where that
    /// coverage comes back. If they ever computed the same set, the split would be
    /// pure cost with no benefit.
    #[test]
    fn nightly_is_strictly_more_than_the_gate() {
        let gate = coords(CiLane::Tier2);
        let nightly = coords(CiLane::Tier2Nightly);
        assert!(
            gate.len() < nightly.len(),
            "nightly ({}) must cover more than the gate ({})",
            nightly.len(),
            gate.len()
        );
    }

    // Whether every coordinate a lane selects actually HAS a fixture row is not
    // asserted here on purpose: `tests/matrix_fixture_coverage.rs` already owns
    // that question in both directions, together with the exemption list naming
    // each cell built outside the manifest (Fvp's `just zephyr build-fvp-*`, the
    // zephyr west leaves, NuttxRiscv examples…). A second gate here would need a
    // second copy of that list, and a copy that drifts narrower is the "gates
    // narrower than the rule they enforce" defect (issue 0196).

    /// `scripts/test/lane-filter.sh` derives its exclusion tokens from
    /// `PlatformId`. If a platform is added whose family name the script cannot
    /// produce, `check-out-of-lane-deselected.py` (which selects the negation)
    /// would silently stop checking that platform's tests deselect under the
    /// `linux` scope — the rot this whole module exists to prevent (audit GL-0029 /
    /// issue 0341; issue 1900 moved the filter from scoping runs to that check).
    #[test]
    fn lane_filter_tokens_cover_every_non_native_platform() {
        let out = std::process::Command::new("bash")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../scripts/test/lane-filter.sh"
            ))
            .arg("linux")
            .output();
        // A SKIP, not a `return` — a return from a test is a PASS over nothing.
        let Ok(out) = out else {
            crate::unmet!("cannot run scripts/test/lane-filter.sh (out-of-tree checkout)");
        };
        if !out.status.success() {
            panic!(
                "lane-filter.sh linux failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        // Two views on purpose: the family/binary checks are spelling-agnostic,
        // but the CAPITALISED assertion below is precisely about case — matching
        // it against a lowercased copy would make it unfalsifiable.
        let raw = String::from_utf8_lossy(&out.stdout).to_string();
        let filter = raw.to_lowercase();
        for c in all_runtime_cells() {
            if matches!(c.platform, PlatformId::Linux) {
                continue;
            }
            // Same rule the script applies: the leading CamelCase word.
            // ~~`Esp32Qemu`~~ -> `esp32` (NOT `esp` — stopping at the digit would
            // look for a token the script never emits).
            let debug = format!("{:?}", c.platform);
            let mut family = String::new();
            for (i, ch) in debug.chars().enumerate() {
                if i > 0 && ch.is_ascii_uppercase() {
                    break;
                }
                family.push(ch.to_ascii_lowercase());
            }
            assert!(
                filter.contains(&format!("binary(~{family})")),
                "linux lane would still run {:?} binaries — lane-filter.sh emitted:\n{filter}",
                c.platform
            );

            // Issue 0357 — binary exclusion alone is not coverage. The matrix
            // consumers put EVERY platform's cases in one generically-named
            // binary (`rtos_e2e` is entirely cross-platform and matches no token
            // at all), so a lane filtered only by binary name still ran 53
            // cross-platform tests on a host with none of their fixtures.
            assert!(
                filter.contains(&format!("test(~{family})")),
                "no TEST-level exclusion for {:?}; a cross-platform case inside a \
                 generically-named binary would still run — lane-filter.sh emitted:\n{filter}",
                c.platform
            );

            // nextest's `~` is a case-SENSITIVE substring match and the harnesses
            // disagree on spelling: rstest emits platform_1_Platform__Freertos,
            // hand-rolled matrices emit case_05_zephyr_rust. One spelling
            // silently covers half the suite.
            let mut cap = family.clone();
            cap[..1].make_ascii_uppercase();
            assert!(
                raw.contains(&format!("test(~{cap})")),
                "no CAPITALISED test exclusion for {:?} — rstest case names would \
                 survive (nextest `~` is case-sensitive):\n{raw}",
                c.platform
            );
        }
        // The host lane must not exclude ITSELF. This assertion used to read
        // `!filter.contains("binary(~native)")` — a hardcoded literal, and a
        // gate narrower than the rule it enforces (the issue-0196 class) in two
        // ways at once:
        //
        //   1. It named `native`. phase-337 W8.b renamed the host variant to
        //      `Linux`, `lane-filter.sh`'s `grep -v '^Native$'` stopped matching,
        //      and `Linux` survived into the exclusion set — while this assertion
        //      kept passing, because the string it looked for was gone too.
        //   2. It checked only `binary(...)`. The damage is done by the TEST
        //      form: `not test(~Linux)` filters out every
        //      `platform_N_Platform__Linux` rstest case, i.e. the entire host
        //      matrix, and the run reports a fast green.
        //
        // Both fixed by deriving the host family from `PlatformId` the same way
        // the script does, and by checking every spelling the script emits.
        let host_family = {
            let debug = format!("{:?}", PlatformId::Linux);
            let mut f = String::new();
            for (i, ch) in debug.chars().enumerate() {
                if i > 0 && ch.is_ascii_uppercase() {
                    break;
                }
                f.push(ch.to_ascii_lowercase());
            }
            f
        };
        let mut host_cap = host_family.clone();
        host_cap[..1].make_ascii_uppercase();
        for form in [host_family.as_str(), host_cap.as_str()] {
            for kind in ["binary", "test"] {
                assert!(
                    !raw.contains(&format!("{kind}(~{form})")),
                    "the host lane excludes ITSELF via {kind}(~{form}) — every host \
                     case would be filtered out and the lane would report a fast \
                     green. `lane-filter.sh` must skip the `{:?}` variant:\n{raw}",
                    PlatformId::Linux
                );
            }
        }

        // The unit-test exemption. Without it the lane drops host-only tests
        // whose names merely mention a platform — `board::sched_task::tests::
        // threadx_inverts_scale`, `qemu::tests::test_parse_results`, and
        // `zephyr::tests::content_aware_staleness_ignores_mtime_only_bumps`, a
        // phase-318 test. Those need no fixture and no toolchain, so excluding
        // them trades one coverage hole for another.
        assert!(
            filter.contains("test(~tests::)"),
            "the unit-test exemption is missing; host-only `mod tests` cases that \
             mention a platform would be excluded from tier 1:\n{filter}"
        );
    }

    /// The filter's lines are ANDed by the caller. Emitting them as separate
    /// nextest `-E` flags instead UNIONS them, and `not A or not B` is a
    /// tautology that selects everything — a filter that silently does nothing.
    /// `just test-all` joins with " and " into a single `-E`; this pins the
    /// grouped line's shape so a future edit cannot produce an expression that
    /// only composes correctly under OR.
    #[test]
    fn lane_filter_test_exclusions_are_one_grouped_conjunction() {
        let out = std::process::Command::new("bash")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../scripts/test/lane-filter.sh"
            ))
            .arg("linux")
            .output();
        let Ok(out) = out else {
            crate::unmet!("cannot run scripts/test/lane-filter.sh (out-of-tree checkout)");
        };
        if !out.status.success() {
            panic!(
                "lane-filter.sh linux failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let grouped: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("(test(~tests::)"))
            .collect();
        assert_eq!(
            grouped.len(),
            1,
            "expected exactly one grouped test-exclusion line, got {}:\n{text}",
            grouped.len()
        );
        let g = grouped[0];
        assert!(
            g.ends_with(')') && g.contains(" or (") && g.contains(" and not test(~"),
            "the grouped line must be `(exemption or (not … and not …))`; got:\n{g}"
        );
        // Every other line is a standalone binary exclusion.
        for l in text.lines().filter(|l| !l.starts_with("(test(")) {
            assert!(
                l.starts_with("not binary(~"),
                "unexpected filter line (the caller ANDs these): {l}"
            );
        }
    }
}
