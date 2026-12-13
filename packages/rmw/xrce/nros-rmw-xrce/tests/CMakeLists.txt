# Phase 115.K.2 scaffold smoke test.
# Confirms the static library links and the register entry point
# returns NROS_RMW_RET_OK against a stub `nros_rmw_cffi_register_named`
# defined in the test TU itself (the real symbol lives in the
# nros-rmw-cffi Rust crate; the scaffold doesn't link against the
# Rust runtime).

# phase-420 W9 step 4 — `nros_rmw_xrce` is now an INTERFACE target over the
# CARGO LANE'S archive, so what this binary links is what an image ships. It
# also carries every include directory a consumer of that archive needs (the
# nros-rmw-cffi + platform headers, the vendored public and private headers, and
# the GENERATED `<uxr/client/config.h>` those objects were compiled against), so
# the restatements that used to live here are gone.
# RFC-0140 D11 (phase-581 W15) — the archive's C reads the environment through
# <nros/env.h>, whose implementation is the Rust crate every image links. These
# executables link the archive with no Rust runtime, so they take nros-env's C
# test double (tests only; see the file), after the archive on the link line.
add_library(nros_env_test_shim STATIC
    "${CMAKE_CURRENT_SOURCE_DIR}/../../../../core/nros-env/test-double/nros_env_test_double.c")
target_include_directories(nros_env_test_shim PUBLIC
    "${CMAKE_CURRENT_SOURCE_DIR}/../../../../core/nros-env/include")
target_link_libraries(nros_rmw_xrce INTERFACE nros_env_test_shim)

add_executable(nros_rmw_xrce_c_smoke smoke.c)
target_link_libraries(nros_rmw_xrce_c_smoke PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_c_smoke COMMAND nros_rmw_xrce_c_smoke)

# Issue 2107 — the six *_get_actual_qos slots: a pub/sub entity reports what its
# BIN create sent, a requester/replier the Agent's fixed profile (both measured
# against the pinned Agent). No agent: the per-entity state holds the profile.
add_executable(nros_rmw_xrce_actual_qos actual_qos.c)
target_link_libraries(nros_rmw_xrce_actual_qos PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_actual_qos COMMAND nros_rmw_xrce_actual_qos)

# Issue 0847 — an entity handle outliving its session must not fault.
#
# Needs `internal.h` (the session/entity states are private to the backend), and
# no agent: a CLOSED session's destructor must not touch the transport, which is
# the invariant under test. Before the fix this binary SEGFAULTED rather than
# reporting, so ctest's exit-status verdict is what makes it a test at all --
# the issue asks for exactly that, because a crash after the last line of output
# reads as a clean run to anything that greps stdout.
add_executable(nros_rmw_xrce_entity_lifetime entity_lifetime.c)
# `internal.h` includes <uxr/client/client.h> and the private backend headers.
# Those used to be PRIVATE on a STATIC `nros_rmw_xrce` and were restated here;
# since W9 step 4 the target is an INTERFACE over the cargo archive and carries
# them, INCLUDING the generated config headers that archive was built against —
# so this TU and those objects agree on `uxr_session_t`'s layout by
# construction rather than by two `configure_file`s happening to match.
target_link_libraries(nros_rmw_xrce_entity_lifetime PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_entity_lifetime COMMAND nros_rmw_xrce_entity_lifetime)

# Issue 1612 — a too-small take leaves the refused sample's size in the span's
# `len`. No agent: the ring is filled directly, as in `entity_lifetime.c`.
add_executable(nros_rmw_xrce_take_refused_len take_refused_len.c)
target_link_libraries(nros_rmw_xrce_take_refused_len PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_take_refused_len COMMAND nros_rmw_xrce_take_refused_len)

# Issue 2109 — the per-entity new-data callbacks fire once per arrival with the
# registering entity's user data, and never after replace / clear / destroy. No
# agent: arrivals are injected through the topic/request/reply callbacks.
add_executable(nros_rmw_xrce_new_data_callbacks new_data_callbacks.c)
target_link_libraries(nros_rmw_xrce_new_data_callbacks PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_new_data_callbacks COMMAND nros_rmw_xrce_new_data_callbacks)

# Issue 1632 — the same rule on take_request / take_response. No agent: the
# request ring and the reply slot are filled directly.
add_executable(nros_rmw_xrce_service_refused_len service_refused_len.c)
target_link_libraries(nros_rmw_xrce_service_refused_len PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_service_refused_len COMMAND nros_rmw_xrce_service_refused_len)

# Issue 2108 — client-side DEADLINE emulation: misses counted per whole period,
# an arrival / publish restarts it, next_deadline_ms names the expiry. No agent;
# time is driven through `xrce_deadline_check`.
add_executable(nros_rmw_xrce_deadline deadline.c)
target_link_libraries(nros_rmw_xrce_deadline PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_deadline COMMAND nros_rmw_xrce_deadline)

# Issue 1808 — the service-server families: which names are builtin, and that
# a claimed slot is bound to its family's request bytes. No agent.
add_executable(nros_rmw_xrce_service_families service_families.c)
target_link_libraries(nros_rmw_xrce_service_families PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_service_families COMMAND nros_rmw_xrce_service_families)

# Issue 2026 — a reply reports the id its request was SENT with (`on_reply`'s
# `reply_id`), not the id of the read that delivered it. No agent: the callback
# is called directly with the two ids different.
add_executable(nros_rmw_xrce_reply_correlation reply_correlation.c)
target_link_libraries(nros_rmw_xrce_reply_correlation PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_reply_correlation COMMAND nros_rmw_xrce_reply_correlation)

# Issue 2106 — get_node_names and the graph-change edge from the
# ros_discovery_info samples the read side ingests. No agent: samples come from
# graph.c's own serializer over a second session state.
add_executable(nros_rmw_xrce_node_names node_names.c)
target_link_libraries(nros_rmw_xrce_node_names PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_node_names COMMAND nros_rmw_xrce_node_names)

# Issue 2970 — the graph re-sync: a participant a re-created reader does not
# re-deliver is dropped, one it does is kept, and the re-create's status claims
# its endpoint key. No agent.
add_executable(nros_rmw_xrce_graph_resync graph_resync.c)
target_link_libraries(nros_rmw_xrce_graph_resync PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_graph_resync COMMAND nros_rmw_xrce_graph_resync)

# Issue 1292 — the `ros_discovery_info` sample, the endpoint-key counting rule,
# node/endpoint lifetimes and the probe's nonce check. No agent; the live half
# is `rust_multi_node_per_node_graph`'s XRCE case.
add_executable(nros_rmw_xrce_graph_sample graph_sample.c)
target_link_libraries(nros_rmw_xrce_graph_sample PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_graph_sample COMMAND nros_rmw_xrce_graph_sample)

# Issue 2110 — get_gid_for_publisher / get_gid_for_client answer the DDS GID
# graph.c derives for a tracked endpoint, UNSUPPORTED for an untracked one. No
# agent; the live half is `xrce_ros2_interop`'s XRCE gid case.
add_executable(nros_rmw_xrce_gid gid.c)
target_link_libraries(nros_rmw_xrce_gid PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_gid COMMAND nros_rmw_xrce_gid)

# Issue 2135 — `received_timestamp` on a taken sample and a taken request: the
# ARRIVAL time on the platform wall clock, stamped in the topic / request
# callback. No agent: arrivals are injected through those callbacks.
add_executable(nros_rmw_xrce_received_timestamp received_timestamp.c)
target_link_libraries(nros_rmw_xrce_received_timestamp PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_received_timestamp COMMAND nros_rmw_xrce_received_timestamp)

# Phase-519 W3 — a declared ingress rate becomes the agent's
# `max_bytes_per_second`, or a reasoned "ask for everything". No agent: the
# derivation is a pure function in `internal.h`.
add_executable(nros_rmw_xrce_ingress_pace ingress_pace.c)
target_link_libraries(nros_rmw_xrce_ingress_pace PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_ingress_pace COMMAND nros_rmw_xrce_ingress_pace)

# Issue 2577 — a reply the session cannot buffer (a full reliable stream) gives
# its reply token back, so the service keeps taking requests. No agent: a zeroed
# session has no output streams, so every `uxr_buffer_reply` fails.
add_executable(nros_rmw_xrce_reply_token_failed_send reply_token_failed_send.c)
target_link_libraries(nros_rmw_xrce_reply_token_failed_send PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_reply_token_failed_send COMMAND nros_rmw_xrce_reply_token_failed_send)

# Issue 2578 — a flush returns within its window while inbound bytes keep
# arriving. No agent: a custom transport in the test trickles bytes every 10 ms.
add_executable(nros_rmw_xrce_flush_bounded_under_traffic flush_bounded_under_traffic.c)
target_link_libraries(nros_rmw_xrce_flush_bounded_under_traffic PRIVATE nros_rmw_xrce)

add_test(NAME nros_rmw_xrce_flush_bounded_under_traffic COMMAND nros_rmw_xrce_flush_bounded_under_traffic)

# Issue 2576 — a lost session is reported (ping, drive, refused write), and a
# quiet or busy link that still holds its session is not. No agent: a fake one
# answers GET_INFO with a real Agent's INFO bytes, in and out of session.
add_executable(nros_rmw_xrce_session_lost session_lost.c)
target_link_libraries(nros_rmw_xrce_session_lost PRIVATE nros_rmw_xrce)
add_test(NAME nros_rmw_xrce_session_lost COMMAND nros_rmw_xrce_session_lost)

# GitHub #6195 — an entity create waits for a live Agent (a slow fake one
# answers at 3 s), and a dead one fails fast with "no answer", never "refused".
add_executable(nros_rmw_xrce_confirm_wait confirm_wait.c)
target_link_libraries(nros_rmw_xrce_confirm_wait PRIVATE nros_rmw_xrce)
add_test(NAME nros_rmw_xrce_confirm_wait COMMAND nros_rmw_xrce_confirm_wait)
