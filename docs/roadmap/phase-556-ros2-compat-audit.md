# Phase 556 — ROS 2 interface compatibility audit

**Status (2026-12-04). IN PROGRESS: W0 to W7, W9 to W12 and W14 to W18
are done; W8 and W13 are open.** A first by-hand measurement of W2 to W6
found three gaps (W10 to W12), each held by an expected-failure test; W10,
W11 and W12 are fixed and their tests are the plain check now. A second
measurement (W4 to W6, 2026-11-18) found one more gap, the unstated deadline,
lifespan and liveliness of the zenoh graph token, fixed in W6. W13's question
was ruled by the user on 2026-11-13 (option (c)); what it still owes is the
step 5 RAM measurement. W4 closed on 2026-12-04 under W11's ruling: its last
difference is by design.
**Update (2026-12-04): W16 and W17 are done.** The W2 to W6 queries run on
Cyclone DDS and XRCE-DDS (`ros2_cli_parity_dds_interop`). XRCE answers as
stock does. Cyclone does too, except that its workspace images had none of
the default node interfaces (W18, fixed the same day).
**Update (2026-11-19): W2 and W7 are done.** W2's last queries (a set of an
undeclared name and of the wrong type, `/parameter_events` content,
`ros2 param load`, C and C++ nodes) are tests. By user ruling the same day,
every parameter refusal reason follows rclcpp's wording, and the reason tests
compare against an rclcpp node; that closed the one new gap,
[issue 2731](../issues/archived/2731-param-set-undeclared-reason.md).

The user's goal is to "ensure the interface compatibility among nano-ros and
stock ROS 2". This phase measures it: a nano-ros node and a stock `rclcpp`
node that declare the same interface are asked the same `ros2` CLI questions,
and the two answers are compared. Every difference that is not by design
becomes an issue with a measured reproduction and a work item here.

Each item is claimed with `just claim phase-556-wN` before it starts.

Every message an item adds that a user can see (a test's failure text, a CLI
line) names the interface, the node or the command, and carries no issue,
phase or RFC id (user ruling 2026-11-12). Ids go in source comments.

---

## How a gap is tested

Per the ruling relayed on 2026-11-12, a measured gap is held by a
**strict expected-failure** test, never by a skip and never by a red test in a
merge-gating lane:

- the test asserts that the measured difference is still there, and its
  source comment names the issue that tracks it, so CI stays green while the
  gap is real;
- the test FAILS the day the gap is fixed, which forces whoever fixed it to
  flip the assertion to the plain compatibility check.

A gap's work item is DONE when its test has been flipped to the plain check
and passes. Where the test helpers cannot express the expected-failure form,
the gap uses `nros_tests::unmet!` naming the gap in a lane that gates no
merge, and the item says so.

## Scope and what it cannot cover

- The pair runs on native Linux over zenoh: nano-ros through zenoh-pico, the
  stock node through `rmw_zenoh_cpp`, one `rmw_zenohd` between them. The
  queries use `nros_tests::ros2::ros2_query_cmd` (no daemon).
- The box has Humble only. Jazzy is reached through the docker edition axis
  (`ros_editions_e2e`). W8 records what docker cannot show.
- Lifecycle is cross-referenced, not re-measured: phase-554 owns it.
- DDS (Cyclone) and XRCE pairs are out of scope for the first pass; W9
  decides whether they need their own.

## Work items

### W0 — Inventory the interop tests that exist

- **Status:** DONE (2026-11-13, this doc)

Read the interop tests under `packages/testing/nros-tests/tests/`
(`graph_interop`, `params_per_node_interop`, `c_param_server_interop`,
`qos_event_interop`, `ros2_action_e2e`, `rosout_interop`,
`ros_editions_nano_interop`, `advertised_state_interop`, `interop_e2e`,
`xrce_ros2_interop`) and their `interop::CELLS` rows. For each axis below,
record which test already compares nano-ros with stock ROS 2, which only
checks that nano-ros answers, and which axis has no test.

Acceptance: a table in this doc, one row per axis, naming the test (or none)
and what it compares.

Result: **no test asks a stock node and a nano-ros node the same question
and compares the answers.** The two nearest are
`advertised_state_interop.rs` (Cyclone only: what a stock peer reads about
our QoS, against our own actual-QoS slot) and `graph_interop.rs` (the GID a
stock peer reads, against our own). Paths are under
`packages/testing/nros-tests/tests/`.

| axis | checks only that nano-ros answers | no test | compared with stock (added by this phase) |
|---|---|---|---|
| param list, get, set | `params.rs` (string matches), `params_per_node_interop.rs` (zenoh, cyclone, xrce), `c_param_server_interop.rs` | | W2: `declared_parameters_answer_ros2_param_as_stock_does`, `get_parameters_reply_for_an_undeclared_name_answers_as_stock_does`; the refusals, against rclcpp: `set_of_an_undeclared_name_is_refused_as_stock_does`, `set_of_the_wrong_type_is_refused_as_stock_does`, `set_of_a_read_only_parameter_is_refused_as_stock_does`, `off_step_set_is_refused_as_stock_does`, `delete_of_a_statically_typed_parameter_is_refused_as_stock_does`; C and C++: `c_parameters_answer_ros2_param_as_stock_does`, `cpp_parameters_answer_ros2_param_as_stock_does` |
| param describe | `params.rs`, a loose match | | W2: `declared_parameters_answer_ros2_param_as_stock_does`, `describe_parameters_reply_for_an_undeclared_name_answers_as_stock_does`, and the C and C++ tests |
| param dump | | yes | W2: `declared_parameters_answer_ros2_param_as_stock_does` |
| param load | | yes | W2: `param_load_answers_as_stock_does` |
| the six parameter services | `qos_override_e2e.rs` (names, no types) | types | W2: `first_node_serves_the_six_parameter_services_as_stock_does`; W10: `each_node_of_a_two_node_image_serves_the_parameter_services_as_stock_does` |
| `service list -t` | `ros2_action_e2e.rs` (waits for one hidden service) | `-t` output | W3: `service_list_with_types_answers_as_stock_does`, `hidden_action_services_and_topics_answer_as_stock_does` |
| `action list -t` | `ros2_action_e2e.rs` drives goals, never lists | listing | W3: `action_list_and_info_answer_as_stock_does` |
| `node list` | `graph_interop.rs`, `rust_multi_node_per_node_graph.rs` | | every pair (`GraphSide::await_node`) |
| `node info` | `rust_multi_node_per_node_graph.rs` (XRCE only, one section) | zenoh | W4: `node_info_of_a_{publisher,subscriber,service_server,service_client}_answers_as_stock_does`, `node_info_of_an_action_{server,client}_answers_as_stock_does`; expected-failure `default_node_interfaces_compared_with_stock` (W13) |
| `topic list -t` | a helper in `src/ros2.rs` that no test calls | yes | W5: `topic_list_with_types_answers_as_stock_does`; W3's hidden-topic test |
| `/rosout`, `/parameter_events` | `rosout_interop.rs`, `params_per_node_interop.rs`, `c_param_server_interop.rs` (echo the content) | presence in the graph | W2: `parameter_event_for_a_set_reads_as_stock_does` (message content); expected-failure `second_node_as_parameter_events_publisher_compared_with_stock` (W14) and `default_node_interfaces_compared_with_stock` (W13) |
| `topic info -v` QoS | `workspace_features_e2e.rs`, `qos_override_e2e.rs` (against the declared profile); `graph_interop.rs`, `xrce_ros2_interop.rs` (GID) | | W6: `default_qos_of_a_published_topic_reads_as_stock_does`, `default_qos_of_a_subscription_reads_as_stock_does`, `non_default_qos_of_a_publisher_reads_as_stock_does`, `non_default_qos_of_a_subscription_reads_as_stock_does` |
| lifecycle | `interop_e2e.rs`, `workspace_features_e2e.rs`, `entry_e2e.rs` (stock `ros2 lifecycle` drives a nano-ros node) | | not re-measured here (W7). [Phase-554](phase-554-per-node-lifecycle.md) answers it: W4 (`service list -t` and `topic list -t` per managed node as an rclcpp `LifecycleNode` shows them), W9 (cells comparing `ros2 lifecycle nodes/get/list/set` and `node list` against stock `lifecycle_talker`), W13 (`transition_event` content against rclcpp), W14 (the same cells in Rust, C and C++). All four OPEN on 2026-11-19 |

The tests in the last column are in
`packages/testing/nros-tests/tests/ros2_cli_parity_interop.rs`.

### First measurement of W2 to W6 (2026-11-13, by hand)

Humble with `rmw_zenoh_cpp`, `--no-daemon`. nano-ros: fixture
`param-two-node-talker` and the native Rust talker, listener, service-server
and action-server. Stock: an rclpy node with the same parameters,
`demo_nodes_cpp` talker, listener and `add_two_ints_server`, and
`examples_rclcpp_minimal_action_server`.

Matches stock: `param list`, `get`, `set` and `--param-type` on declared
parameters; `param describe` on a declared parameter, byte for byte; the six
parameter service names and types on the first node; `service list -t`;
`action list -t` and `action info -t`; the hidden action services and topics
with their types; the `node info` action section; the QoS of
`/parameter_events`, `_action/status` and `_action/feedback`; reliability,
durability, lifespan, deadline and liveliness of a default-QoS topic.

Differs: W10 to W13 below. The `/chatter` history depth differs because the
examples declare different depths, which is not a gap.

Not measured yet: non-default deadline, lifespan and liveliness (W6); C and
C++ nano-ros nodes (W2); `/parameter_events` message content and
`ros2 param load` (W2); Jazzy (W8).

### Second measurement of W4 to W6 (2026-11-18, by hand)

Humble with `rmw_zenoh_cpp`, `--no-daemon`, each side alone on its own
`rmw_zenohd`. nano-ros: the native Rust talker, and the Rust workspace
listener, service server, service client, action server and action client,
plus `bins/qos-override-pubsub` with `NROS_QOS_OVERRIDE=graph-profile` (a
`/chatter` publisher or subscription with every policy off its default:
best effort, transient local, keep last 1 or 3, deadline 1.5 s, lifespan
2 s, manual-by-topic liveliness with a 3 s lease). Stock: `demo_nodes_cpp`
talker, listener, `add_two_ints_server` and `add_two_ints_client`,
`examples_rclcpp_minimal_action_server` and `_client`
(`action_client_member_functions`), and an rclpy node with the same QoS
profile (`fixtures/ros2-qos-peer/qos_peer.py`). Queries: `node list`,
`node info`, `topic list -t`, `service list -t`, `action list -t`,
`topic info -v`.

Matches stock: for every one of the six roles, the node's own publishers,
subscribers, service servers and clients and action servers and clients in
`ros2 node info`, names, types and section; `ros2 topic list -t` on every
pair; reliability, durability, history and depth of the non-default
publisher and subscription; every QoS field of a default-QoS subscription but
the depth.

Differs:

- `ros2 node info`: a stock node also lists `/rosout` and
  `/parameter_events` as publishers and the six parameter services; an
  rclcpp node also subscribes to `/parameter_events` (an rclpy node does
  not). A nano-ros node lists none of them. This is W13.
- `ros2 topic info -v` of the non-default endpoints: nano-ros read
  `Deadline: Infinite`, `Lifespan: Infinite`, `Liveliness: AUTOMATIC`,
  `Liveliness lease duration: Infinite`, where stock read 1500000000,
  2000000000 nanoseconds, `MANUAL_BY_TOPIC` and 3000000000 nanoseconds. The
  zenoh liveliness token never stated those fields. Fixed in W6.
- The depth of a default-QoS subscription: nano-ros `KEEP_LAST (4)`, stock
  `KEEP_LAST (10)`. By design: a zenoh subscription keeps and reports the
  depth its receive ring holds (4 by default, a build knob), RFC-0036
  "Reduced / omitted surface".

`/rosout` and `/parameter_events` appear in `ros2 topic list -t` on both
sides, nano-ros included, because the `ros2` CLI's own node publishes them.
Which node publishes them is `ros2 node info`'s answer (W4), not
`topic list`'s.

### W1 — A paired-node comparison harness

- **Status:** DONE (2026-11-13, this PR)

One helper that starts a nano-ros node and a stock `rclcpp` node declaring the
same interface on one domain, runs one `ros2` query against each, normalises
the node-name and ordering differences that are by design, and returns the
difference. Each axis is a cell in `interop::CELLS`, not a hand-picked
fixture.

Acceptance: the helper compares a pair whose answers are known to match and
reports no difference, and reports a seeded difference.

Result: `nros_tests::ros2_compat` (`packages/testing/nros-tests/src/ros2_compat.rs`).
Each side runs alone on its own `rmw_zenohd`, so a graph-wide query answers
about one implementation and both sides may use the same names. `Pair::ask`
runs one query against both, replaces each side's own node name with `<node>`
(nothing else, and no sorting) and returns both answers; `Compared::diff`
compares the text and the exit status. `ros2 action list` and `action info`,
which reject `--no-daemon`, run through ros2cli's own entry point with the
daemon lookup and spawn turned off, so no query consults a daemon. The
acceptance is the module's unit tests (`a_matching_pair_reports_no_difference`,
`a_seeded_difference_is_reported_on_its_own_side`). The tests are
`packages/testing/nros-tests/tests/ros2_cli_parity_interop.rs`, four
`interop::CELLS` rows `native-ros2-cli-parity-{params,service,action,pubsub}-rust-zenoh`,
run by `just linux test-ros2-cli-parity`. The stock parameter peer is an rclpy
script, `fixtures/ros2-param-peer/param_peer.py`: no shipped node declares an
integer range with a step.

### W2 — Parameter services

- **Status:** DONE (2026-11-19). Plain, in `ros2_cli_parity_interop`:
  `declared_parameters_answer_ros2_param_as_stock_does` (`param list`,
  `list --param-type`, `get`, `describe`, `dump`, an accepted `set` and its
  read-back, on declared parameters),
  `first_node_serves_the_six_parameter_services_as_stock_does`,
  `parameter_event_for_a_set_reads_as_stock_does` (the `/parameter_events`
  message for a set: node, new, changed and deleted lists, field by field;
  the stamp set aside), `param_load_answers_as_stock_does` (the report and the
  values read back), and the C and C++ nodes:
  `c_parameters_answer_ros2_param_as_stock_does` and
  `cpp_parameters_answer_ros2_param_as_stock_does` (`param list`,
  `list --param-type`, `get` and `describe` of every parameter, an accepted
  `set` and its read-back, against the `c-parameters` and `cpp-parameters`
  examples; new cells `native-ros2-cli-parity-params-{c,cpp}-zenoh`). These
  compare against an rclpy node declaring the same names
  (`fixtures/ros2-param-peer/param_peer.py`, one profile per nano-ros node).

  The refusal reasons compare against rclcpp, by user ruling (2026-11-19):
  `set_of_an_undeclared_name_is_refused_as_stock_does`,
  `set_of_the_wrong_type_is_refused_as_stock_does`,
  `set_of_a_read_only_parameter_is_refused_as_stock_does`, and W12's
  `off_step_set_is_refused_as_stock_does` and
  `delete_of_a_statically_typed_parameter_is_refused_as_stock_does`. The
  stock side is `turtlesim_node`, a shipped rclcpp node with a ranged,
  statically typed integer (`background_r`) and rclcpp's read-only
  `qos_overrides.*` parameters, so the names differ between the sides and
  are read as `<param>`. rclcpp gives one reason for an off-step and an
  out-of-range value (measured against a Humble rclcpp node with a step of
  5); no shipped node declares a step above 1, so the off-step value is
  compared with turtlesim's out-of-range one. W12's other two tests cover
  the undeclared-name replies.

  Fixed here: every refusal reason nano-ros sends is rclcpp's, measured
  against a running Humble rclcpp node: an undeclared name
  ([issue 2731](../issues/archived/2731-param-set-undeclared-reason.md),
  which held it in expected-failure form until the ruling), a read-only
  parameter, a value of the wrong type (was `Type mismatch`), a delete of a
  statically typed parameter, and a value out of range or off its step
  (W12 had given rclpy's for the last three). `refusal_reason` and
  `rclcpp_type_name` in `nros-node` `parameter_services.rs`; unit tests
  `type_refusals_carry_stock_s_reason`, `range_refusals_carry_stock_s_reasons`
  and the reason assertions beside them. The worst-message bound test now
  writes the set reply into a buffer of exactly the bound, as the executor
  does, because a named reason for a long name is longer than the reason the
  buffer is priced at and gives way to it there.

`ros2 param list`, `get`, `set`, `describe` and `dump` against both nodes:
the six parameter service names and types, value types, descriptors, and the
answers to a get or set of an undeclared name.

Acceptance: one test per query, plain or strict expected-failure.

### W3 — Service and action names and types

- **Status:** DONE (2026-11-13, this PR). Plain:
  `service_list_with_types_answers_as_stock_does`,
  `action_list_and_info_answer_as_stock_does`,
  `hidden_action_services_and_topics_answer_as_stock_does`. The stock node's
  six parameter services were set aside in the first until W13 step 3 made
  them a nano-ros node's default; they are compared now.

`ros2 service list -t` and `ros2 action list -t` for a node with one service
server and one action server: the names, the types, and the hidden services
an action brings.

Acceptance: as W2.

### W4 — `ros2 node info`

- **Status:** DONE (2026-12-04, closed under W11's ruling). Plain, in
  `ros2_cli_parity_interop`: `node_info_of_a_publisher_answers_as_stock_does`,
  `node_info_of_a_subscriber_answers_as_stock_does`,
  `node_info_of_a_service_server_answers_as_stock_does`,
  `node_info_of_a_service_client_answers_as_stock_does`,
  `node_info_of_an_action_server_answers_as_stock_does`,
  `node_info_of_an_action_client_answers_as_stock_does` (each with the
  default node interfaces set aside), W10's two-node test, and
  `default_node_interfaces_compared_with_stock` (`/rosout`,
  `/parameter_events` and the six parameter services, which a stock node has
  and a nano-ros node did not by default). That one was held in
  expected-failure form for W13; W13 step 3 made the publishers and services
  match, and the one line left, the stock side's `/parameter_events`
  subscription, is a divergence W11 decided (RFC-0036). On 2026-12-04 it
  became the plain check with that line allowed by name: any other
  difference fails. No expected-failure test is left in the file, so its
  `hold_gap` helper went with it.

Publishers, subscribers, service servers and clients, action servers and
clients, as `ros2 node info` lists them for each node.

Acceptance: as W2.

### W5 — `ros2 topic list -t`

- **Status:** DONE (2026-11-18). Plain:
  `topic_list_with_types_answers_as_stock_does` (a graph with a node
  publishing `/chatter`, and one with a node subscribing to it) and W3's
  hidden-topic test. `/rosout` and `/parameter_events` are listed on both
  sides because the `ros2` CLI's own node publishes them, so this listing
  cannot say which node does; W4's expected-failure test holds that.

Topic names and types, including the topics every stock node adds by itself
(`/rosout`, `/parameter_events`).

Acceptance: as W2.

### W6 — QoS as the graph reports it

- **Status:** DONE (2026-11-18). Plain, in `ros2_cli_parity_interop`:
  `default_qos_of_a_published_topic_reads_as_stock_does` and
  `default_qos_of_a_subscription_reads_as_stock_does` (every field but the
  history depth: the publisher examples declare different depths, and a
  subscription's depth is its receive ring by design),
  `non_default_qos_of_a_publisher_reads_as_stock_does` and
  `non_default_qos_of_a_subscription_reads_as_stock_does` (every field).
  New cell `native-ros2-cli-parity-qos-rust-zenoh`.

Fixed here: the zenoh liveliness token stated reliability, durability,
history and depth, and left the deadline, the lifespan and the liveliness
kind and lease empty for every profile, so a stock peer read infinite
windows and AUTOMATIC for an entity that had been granted, and honours,
others. `QosKeyExpr::to_qos_string` (`nros-rmw-zenoh`, `keyexpr.rs`) now
states them in `rmw_zenoh_cpp`'s grammar and canonical form (a window as
`sec,nsec`, elided when it is "none"; a manual liveliness kind), so the gid a
peer derives from the token still round-trips; the shim's QoS chunk buffer
grew from 32 to 72 bytes, the widest chunk the grammar allows. Unit tests:
`qos_string_states_deadline_lifespan_and_liveliness`,
`qos_string_elides_default_windows_and_liveliness`,
`qos_string_widest_profile_fits_the_shim_buffer`. The nano-ros side of the
non-default pair is `qos-override-pubsub` with `graph-profile`; the stock
side is an rclpy node with the same profile, since no shipped node declares a
deadline, a lifespan or a manual liveliness.

`ros2 topic info -v` for a publisher and a subscription with non-default
QoS: reliability, durability, history, depth, deadline, lifespan, liveliness.

Acceptance: as W2.

### W7 — Lifecycle cross-reference

- **Status:** DONE (2026-11-19). The W0 table's lifecycle row names
  phase-554's W4, W9, W13 and W14.

No new measurement. Record which of phase-554's items answer the lifecycle
part of the user's goal, so this audit's result table is complete.

Acceptance: a row in the W0 table pointing at the phase-554 items.

### W8 — Jazzy type hashes through the docker edition axis

- **Status:** OPEN

Run the W2 to W6 queries that the docker edition axis can carry against a
Jazzy peer, with attention to the RIHS01 type hashes Jazzy advertises. Record
what the docker setup cannot show that a Jazzy host would.

Acceptance: the docker-carried queries are tests; the rest is a written list
in this item.

### W9 — Decide the DDS and XRCE passes

- **Status:** DONE (2026-12-04). Both need the same queries: W16 (Cyclone DDS)
  and W17 (XRCE-DDS) below.

From W2 to W6's results, decide whether the Cyclone and XRCE pairs need the
same queries, and add their items here if so.

Acceptance: a decision with its reason, in this item.

Decision: yes, for both backends, the W2 to W6 queries against the same stock
peers. The reason is where each answer comes from. On every backend it is
produced by code of that backend's own, which no zenoh cell exercises:

| Answer | zenoh (measured) | Cyclone DDS | XRCE-DDS |
| --- | --- | --- | --- |
| `node list`, `node info` (W4) | liveliness tokens | `ros_discovery_info` from `graph.cpp` | `ros_discovery_info` from `graph.c`, through the Agent |
| `topic list -t`, `service list -t`, `action list -t` (W3, W5) | token key expressions | DDS topic names from `topic_prefix.hpp` (`rt/`, `rq/`, `rr/`) and the type names | the Agent's DDS entities, from the client's names |
| QoS in `topic info -v` (W6) | `QosKeyExpr::to_qos_string` | the writer's and reader's own DDS QoS, through SEDP | the QoS the Agent gives the entities it creates |
| parameter services (W2) | queryables | Cyclone request/reply topics | the Agent's request/reply entities |

The one gap the second zenoh measurement found (W6: the deadline, lifespan
and liveliness missing from the zenoh graph token) lived in exactly such a
backend-local producer. It could not have been seen from another backend,
and the reverse holds too: a zenoh pass says nothing about `graph.cpp` or
`graph.c`. Both DDS backends already have stock-peer interop
(`xrce_ros2_interop`, the Cyclone pairs), but those echo content; none asks
the graph questions W2 to W6 ask.

What the harness needs: `ros2_compat::GraphSide` is zenoh-only today (a
router per side, `ros2_env_setup_zenoh`). A DDS side is alone on its own
domain with both halves loopback-pinned (`dds_isolation`, issue 1009's
rule: pin both sides or neither); an XRCE side also owns its Agent. The
stock side runs the same peers under `rmw_cyclonedds_cpp` (for both DDS
backends: the XRCE Agent is a Fast-DDS application, and the stock CLI reads
any DDS graph).

### W16 — The W2 to W6 queries on Cyclone DDS

- **Status:** DONE (2026-12-04, this PR). One gap found, held as W18.

The `ros2_cli_parity_interop` cases on a Cyclone DDS pair: a DDS
`GraphSide`, the Rust nano-ros fixtures built for Cyclone, the stock peers
under `rmw_cyclonedds_cpp`. A difference that is not by design becomes a
gap item, as W10 to W12 did.

Acceptance: as W2, per query, on the new cell.

Result: `ros2_compat::GraphSide::on(Backend::CycloneDds, …)` gives each side
its own ROS domain, with the CLI and the stock peer on `rmw_cyclonedds_cpp`
and both halves pinned to loopback. The queries are
`tests/ros2_cli_parity_dds_interop.rs`; each test runs once per backend as an
rstest case. The cell is `native-ros2-cli-parity-graph-rust-cyclonedds`, run
by `just linux test-ros2-cli-parity-dds`.

What it covers, against the same stock peers as zenoh:
- W2: `param list`, `list --param-type`, `get`, `describe`, `dump`, an
  accepted `set` and its read-back; the six parameter services, for each node
  of the two-node image; `/parameter_events` per node; `use_sim_time` and its
  `/clock` subscription; the replies for an undeclared name; the four rclcpp
  refusal reasons; `param load`.
- W3: `service list -t`; `action list -t`, `action info -t`; the hidden
  action services and topics.
- W4: `node info` of a publisher, a subscriber, a service server and client,
  an action server and client, and the default node interfaces.
- W5: `topic list -t`.
- W6: the default QoS of a publisher and a subscription.

Two things the zenoh cells cover are not repeated here. The C and C++
parameter examples and the read-only refusal (the C example) have no Cyclone
pairing in this cell. The endpoint with every QoS policy off its default uses
`qos-override-pubsub`, which is built for zenoh only.

First live run (host 241, Humble, 2026-12-04): all 19 queries answer as
stock does, except the default node interfaces of the workspace images (W18).
The two-node parameter image, which opens its own executor, has all of them.

### W17 — The W2 to W6 queries on XRCE-DDS

- **Status:** DONE (2026-12-04, this PR). No gap.

As W16, with the nano-ros side an XRCE image and its own Agent.

Acceptance: as W2, per query, on the new cell.

Result: `GraphSide::on(Backend::Xrce, …)`, cell
`native-ros2-cli-parity-graph-rust-xrce`, the same 19 queries. The stock peer
and the CLI run `rmw_fastrtps_cpp`, not `rmw_cyclonedds_cpp` as W9 proposed.
The Agent is a Fast-DDS application, and the loopback pin (issue 1009) was
measured with Fast-DDS on both halves. So the graph the CLI reads is written
by the same vendor that writes the stock side's.

The Agent is the one built against the sourced ROS (`just setup xrce`). The
SDK store's Agent lacks the drop-oversized patch (issue 2978).

The two-node parameter image gained an XRCE build (`[image.linux_xrce]`, row
`param-two-node-talker-xrce`). It states `max_service_servers = 18`: an image
with its own `main` declares no component table, so the derived pool counted
15 slots for three nodes' 18 parameter services.

First live run: all 19 queries answer as stock does. In the default node
interfaces, the one difference is the stock node's `/parameter_events`
subscription, which a nano-ros node does not make by design (W11), as on
zenoh. That line is allowed by name.

Found on the way, outside this audit's questions:
- [#5414](https://github.com/NEWSLabNTU/nano-ros/issues/5414): once, with the
  undersized pool above, the Agent died with SIGSEGV while the client retried
  a failed endpoint create.
- `ros2 param set` on a DDS side sometimes answered `Node not found`: a CLI
  without a daemon had not finished discovering the node yet. Nothing was
  sent to the node, so `GraphSide::query` now asks again
  (`ros2_compat::is_node_not_found`).

## Gap items

Each gap W2 to W8 measure is added here as its own `### W<n>` item, with its
issue, its expected-failure test, and the acceptance "the test is flipped to
the plain check and passes".

### W10 — The second node of an image misses a parameter service

- **Status:** DONE (2026-11-13, this PR). Plain test:
  `ros2_cli_parity_interop::each_node_of_a_two_node_image_serves_the_parameter_services_as_stock_does`.
  The `/parameter_events` half was a separate design gap (one writer per
  executor), held in expected-failure form until W14 made it the plain check
  `ros2_cli_parity_interop::each_node_of_a_two_node_image_publishes_parameter_events_as_stock_does`
  (issue 2493).

[Issue 2482](../issues/archived/2482-second-node-param-service-missing.md): in a
two-node zenoh image the second node served 5 of the 6 parameter services
(`get_parameter_types` was missing). Cause: the image is an owned entry with
no launch, so no sizing descriptor was written and its zenoh liveliness pool
was the flat undeclared 16 against 17 tokens (XRCE, measured on the same
image, kept the header's 4 service slots). Fixed as a class: the owned-entry
road states its families in a descriptor and refuses its node count, an
unknown node count is never priced below the undeclared budget, and the
hosted undeclared zenoh liveliness default prices the runtime families.

Acceptance: a test asks `ros2 node info` for each node of a two-node image,
held in expected-failure form until the fix, then flipped to the plain check
and passing.

### W11 — `use_sim_time` is not declared

- **Status:** DONE (2026-11-18). Plain test:
  `ros2_cli_parity_interop::use_sim_time_answers_ros2_param_as_stock_does`
  (was the expected-failure `use_sim_time_compared_with_stock`).

[Issue 2483](../issues/archived/2483-use-sim-time-not-declared.md): every stock node
declares `use_sim_time`; a nano-ros node with parameter services did not, so
`ros2 param set <node> use_sim_time true` was refused.

Ruling (user, relayed by the manager): `use_sim_time` switches ROS time at
run time, and the capability is on wherever parameter services are on.
Done as:

- A capability axis `sim_time` (registry row, leaf axis with
  `nros::SIM_TIME_ENABLED`, both CMake lowerings, the west road's
  `_nros_cap_suffix`, `CONFIG_NROS_CAPABILITY_SIM_TIME`) lowering to the
  `sim-time` feature of `nros`, `nros-c` and `nros-cpp`. It joins the stock
  set (`node_interfaces::STOCK` is `param_services`, `rosout`, `sim_time`),
  so it follows the W13 default and its opt-outs. With it, the executor's
  existing seed declares `use_sim_time = false` on every node serving
  parameters, and the phase-425 W3b reconciliation subscribes `/clock` when
  it is set true.
- Sizing: the `/clock` subscription is a runtime family priced ONCE PER
  EXECUTOR and RESERVED whenever the capability is built in, in the shape
  `/rosout` took in W13. `CLOCK_SUBSCRIPTIONS` (1) sits beside its one
  creation site, `create_clock_sub`, and `check-infra-queryable-counts` holds
  it there and holds its mirrors (entity inventory, `nros_sizing_descriptor::
  infra`). The entity inventory adds it to the subscriber pool, the callback
  slots and the liveliness pool (`InfraServices::subscribers`);
  `infra_families` gains the word `clock` (16 subsets); the zenoh liveliness
  default adds its token; the XRCE subscriber ring is never sized below a
  `Clock` sample; and `nros-node`'s arena adds one depth-1 subscription
  entry when built with `sim-time` and the families carry `clock`.
- Measured cost (idle reservation): +4,385 B RAM on a declared native
  Linux talker, +9,826 B on the MPS2-AN385 FreeRTOS workspace image (the
  issue has the breakdown).

Not done here, noted: a cargo leaf whose manifest names `sim-time` directly
(without the capability) is not unioned into its families, the same as a
leaf naming `rosout`; the reservation follows the declared capability.

Acceptance: as W10, comparing `param list` and `param get use_sim_time`.

### W12 — Replies for undeclared names, and refusal reasons

- **Status:** DONE (2026-11-18). Plain tests in `ros2_cli_parity_interop`:
  `get_parameters_reply_for_an_undeclared_name_answers_as_stock_does`,
  `describe_parameters_reply_for_an_undeclared_name_answers_as_stock_does`,
  `delete_of_a_statically_typed_parameter_is_refused_as_stock_does`,
  `off_step_set_is_refused_as_stock_does`. The stock peer was rclpy, so the
  reasons compared were rclpy's; by user ruling (2026-11-19) the reasons
  follow rclcpp's wording since, and the two refusal tests compare against
  an rclcpp node (W2). `GetParameterTypes` had the same filler shape and
  answers empty too.

[Issue 2484](../issues/archived/2484-param-service-undeclared-replies.md):
`GetParameters` and `DescribeParameters` answer an undeclared name with a
filler entry where stock answers with none, so `ros2 param get` exits 0; and
the delete and off-step refusals give a different reason from stock.

Acceptance: as W10, one test per reply shape and refusal reason.

### W13 — Which interfaces a node has by default

- **Status:** OPEN

A stock node always serves the six parameter services, publishes `/rosout`
and `/parameter_events`, and subscribes to `/parameter_events`. A nano-ros
node by default has none of these: RFC-0060 says nano-ros "defaults them
off", and `/rosout` is opt-in through `nros-log`. The cost a user sees:
`ros2 param list /talker` prints nothing with exit 0, and
`ros2 param get /talker x` fails with `Wait for service timed out`.

Ruling (user, 2026-11-13, relayed by the manager session): "Take your advice
on default services." That is option (c): parameter services, `/rosout` and
`/parameter_events` are ON by default on every board, as on stock ROS 2. Their
pools are sized from the derived counts, and an image has a switch to turn
them off where memory is tight. Starts after W10 lands (same derived pools);
phase-554's lifecycle pool work is kept in the loop.

Acceptance: on every board a node has the parameter services, `/rosout` and
`/parameter_events` without opting in; a parity test compares `node info`
against stock; the per-image off switch exists and is documented; and the RAM
each node costs is measured on the smallest board and recorded here.

The design record is
[RFC-0036](../design/0036-ros2-api-divergences.md) section "Graph interfaces
a node has by default" (phase-555 W3, 2026-11-14): the default stated once,
the switch, and a row per name for what still diverges. Its rows move as
steps 2 and 3, W11, W12 and W14 land.

Progress (2026-11-13, step 1 of 5; no default changed yet):

- ONE decision: `nros_orchestration_ir::node_interfaces::effective_features`
  turns an image's declared axes into the axes it is built with. The stock
  set is `param_services` + `rosout`; the policy constant
  `DEFAULT_NODE_INTERFACES` is still "as declared", and step 3 flips it.
- The switch: `node_interfaces = "stock" | "none"` in `[system]`,
  `[image_defaults]` or `[image.<id>]`, the most specific table winning.
  `stock` adds the stock set now (so it is testable before the flip); `none`
  removes it, even where a broader table declared it. Read by the overlay
  (`nros.toml` version 3 carries it), the leaf reader (`LeafSystem.features`
  is the effective list), and the strict `SystemToml`
  (`capability_enabled`, `effective_features`, `with_image_features`), so
  the Zephyr `NROS_FEATURES` and Kconfig symbols (a new
  `CONFIG_NROS_CAPABILITY_ROSOUT`), the cmake `NROS_FEATURES` and the sizing
  descriptor follow. No environment carrier.
- `/rosout` joined the runtime families: `InfraServices.rosout`, one VOLATILE
  publisher per image (`ROSOUT_PUBLISHERS`, mirrored and held by
  `check-infra-queryable-counts`); `infra_families` is a `+`-joined subset of
  `param`, `lifecycle`, `rosout` or `none`, and the descriptor schema is 3.
  An undeclared image is priced with all three families present.
- Gate `check-node-interface-readers` refuses a read of the declared list
  that bypasses the function (self-test first).
- Open for later steps: the default flips with the Pico W and PX4 opt-outs
  (step 3), W14, and the RAM measurement.

Progress (2026-11-14, step 2 of 5; no default changed yet):

- The executor owns `/rosout`: in an image built with the `rosout`
  capability it creates one VOLATILE writer per node (`qos_bounded`) on the
  spin after the node is built (`create_rosout_pub`, a reconcile beside the
  parameter services'), and every spin pumps the `nros_log` queue into them,
  out of line and only when the queue has work. A record goes to the writer
  of the node whose logger raised it (a `<node>.<child>` logger to its
  node's); anything else to the first node's. Building a node starts the
  queue, so records logged before the first spin are published by it.
  `Executor::disable_rosout_on` drops one node's writer; `close()` and drop
  release all of them. Refusals are logged once, with no id in the text.
- The count is per node: `ROSOUT_PUBLISHERS` (1) is multiplied by the node
  count in the entity inventory (`InfraServices::rosout_nodes`, the
  parameter family's rule) and in the zenoh liveliness default; the sizing
  descriptor's mirror says so. `check-infra-queryable-counts` now ties the
  constant to its one creation site.
- The explicit spelling is deprecated rather than wrapped (the smaller
  change) in Rust (`nros::rosout::pump`) and C++
  (`rclcpp::rosout::Publisher`): it still compiles and works, but adds a
  second writer to the node. C's `rclc_rosout_publisher_init` /
  `rclc_rosout_pump` stay undeprecated: a legacy `rclc_node_init_default`
  node is not in the executor's node table (measured: the C probe on that
  road published nothing), so the executor has no writer for it and the
  explicit spelling is its only road; an executor with no writer leaves the
  queue for that pump. The three `rosout-talker` probes now only log and
  spin (the C one binds its node with `rclc_executor_node_init`);
  `nros::rosout::published()` is the Rust accounting.
- Not done here: legacy C nodes get no runtime writer;
  `rclcpp::NodeOptions::enable_rosout` still refuses at compile time (the
  switch is per image, not per node); zenoh uses a plain publisher per node
  until W14's shared writer.

Blocker before the default flipped (2026-11-18):
[issue 2704](../issues/archived/2704-zephyr-cyclone-param-services-no-descriptors.md),
a Zephyr C/C++ Cyclone image booting without its parameter services because
only the top-level cmake road generated the runtime's `rcl_interfaces`
descriptors. It landed first, so step 3 ships behind its fix.

Progress (2026-11-14, step 3 of 5; the default is flipped):

- `DEFAULT_NODE_INTERFACES` is `stock`: every image on every board gets
  `param_services` and `rosout` unless it states `node_interfaces = "none"`.
  Every road follows through `effective_features` (overlay, leaf reader,
  strict `SystemToml`, so the generated entry and the leaf selection
  package's `nros` features, Zephyr Kconfig, cmake `NROS_FEATURES` and the
  sizing descriptor). The leaf selection package now reads the image's own
  switch too. The cmake ament default (`nros_ament_port_default_features`)
  gives `param_services;rosout` on every platform, `lifecycle` beside it for
  an `rclcpp_lifecycle` package.
- Cargo leaves: every in-tree `nros::main!` entry reaches its `nros`
  features through a generated selection or derived package, which lowers
  the effective axes, so no hand-written `Cargo.toml` needed the two
  features; the `nros new` scaffolds take the same road.
- Opt-outs (`node_interfaces = "none"`), exactly three (user ruling
  2026-11-14, "Raise XRCE caps, RTIC out"): Pico W, PX4, RTIC. No in-tree
  Pico W image exists; `nros new --board rpi-pico-w-zephyr` scaffolds one
  that opts out, and the board budget (`max_queryables = 1`) is unchanged.
  Amended 2026-11-25 (user ruling, issue 2772): the Pico W is no longer an
  opt-out. Neither scaffolder writes `node_interfaces = "none"` for it, and
  the board drops its queryable cap so each image derives its table. The
  opt-outs are now PX4 and RTIC.
  PX4: both bringups. RTIC: the seven `rtic-mps2-an385` images, because the
  RTIC entry registers neither interface and refuses the declaration
  ([issue 2559](../issues/2559-rtic-entry-no-node-interfaces.md)). The zenoh
  queryable floor refusal and the RTIC refusal now name the switch.
- XRCE images keep the stock interfaces. The 22 Zephyr west-road images that
  state `[image.<id>.knobs.xrce] max_service_servers` raise it by six (one
  node each; the west road carries no infrastructure fact, so the cap cannot
  derive there). The five that stated `knobs.zephyr heap_size = 98304`
  state 229376 (the 196608 arena default the parameter-services capability
  selects, plus the 32 KiB they stated above the plain default); the rest
  take that capability default. The cargo-road `baremetal_talker_xrce_serial`
  drops its stated cap and derives it from its descriptor. Estimated session
  state per added server: about 4.4 KiB at the 1024-byte default buffer
  (26.7 KiB for six), about 1.3 KiB at the serial image's 256; unmeasured.
- No board knob was raised: the Nucleo-F767ZI states no queryable or
  publisher cap, and its serial talker's six parameter services fit the
  8-slot Zephyr queryable default, so it keeps the stock interfaces. Its RAM
  (89.5 % before the flip) was measured after it: see issue 2772 below,
  which made every Nucleo template fit with the stock interfaces on.
- Tests: the service-list parity case compares the parameter services;
  W4-W6's `default_node_interfaces_compared_with_stock` is flipped to the
  one remaining difference (publishers and services match; the
  `/parameter_events` subscriber, a divergence W11 decided, is held in
  expected-failure form); the macro,
  overlay, leaf and CLI tests gain an off-switch case.
- Open: W14; the RAM measurement (step 5); issue 2559 (RTIC); the
  `app_main!` / `zephyr_component_main!` leaves register neither interface
  although their descriptor now sizes for them.

Progress (2026-11-18, the refusal the default needs):

- A node that would serve services (the stock parameter services, or
  `lifecycle`) on a backend that cannot create them is REFUSED at configure,
  never booted with a one-line runtime error and no services.
  `backend_link::unservable_services_refusal`, beside issue 2487's, on the
  cargo and west roads; its cmake twin is `nros_capability_features`, the road
  PX4's uORB modules build on. Per node, naming the node, image, backend, axis
  and the way out (`node_interfaces = "none"`).
- The fact is `[rmw.facts] services`, stated only where MEASURED: uORB's
  `false`, held by `tests/register_smoke.cpp` (`just check rmw-uorb`), which
  calls the slots and checks the descriptor agrees. Absent is unknown and
  refuses nothing. Cyclone/Zephyr's `Unsupported` was a bug (issue 2704: the
  Zephyr road generated no `rcl_interfaces` descriptors), so Cyclone states no
  fact; arming this W waits on its fix (#4223).
- cmake reads the facts the CLI exports (`NROS_RMW_FACTS`), never the
  descriptor. One table holds both spellings of both refusals (this one and
  2487's) together: `capability_refusal_parity` (nros-cli-core), mutation-
  checked on each side.
- Gap, named: a node a component opens on another RMW in its own code is
  invisible to the model, so it is neither refused nor guessed at (issue 2708).
- Fallout, issue 2772: the default answered for every image alike. An RTIC
  image, whose entry cannot serve the parameter services, was refused at
  build (tier 2's `baremetal_levels_rtic_entry`); the default is now derived
  from the entry framework (`FRAMEWORKS_WITHOUT_NODE_SERVICES`). A
  Nucleo-F767ZI Rust image no longer fit its 384 KiB SRAM; resolved there
  on 2026-11-27, with every Nucleo and Pico W template row fitting with the
  stock interfaces on (largest: the Rust action server, 251,264 B, 63.9 %
  of the Nucleo's SRAM; 208,968 B, 77.3 % of the Pico W's).
- Refinement, the parameter store's size (issue 2777, applying the user's
  2026-11-16 ruling: "sized from the DECLARED parameter count
  (contract/census/launch) with a small floor for the stock services"):
  1. The count is what the build can see: one `use_sim_time` per node, the
     contract's `params:`, the declarations the metadata probe recorded
     and launch-seeded names, floored at `STOCK_STORE_SLOTS`
     (8). For a stock-only or fully counted image the 8 is a floor over a
     known count, never a guess.
  2. Where there is evidence of declarations the build cannot count, the
     build refuses, naming `[knobs.params] max_parameters`.
  3. No road falls back to asking the heap for the crate-default store at
     boot. Each road carries the store fact, or the build refuses:
     `nros::main!` const-asserts that an image serving the parameter services
     carves a store (`PARAM_STORE_CARVED_SLOTS > 0`). The cargo-leaf road had
     lost the fact for a leaf whose `nros` features come from its generated
     selection package, and the ThreadX-linux listener asked the heap for
     283,392 B and exited.
  4. One text names the knob in every report: `nros_params::STORE_SIZE_KNOB`
     and `STORE_SIZE_DERIVED`, used by the build refusal
     (`STORE_NOT_CARVED`), the Rust executor and the C parameter server.

### W14 — One `/parameter_events` writer per executor

- **Status:** DONE (2026-11-17). Plain test:
  `ros2_cli_parity_interop::each_node_of_a_two_node_image_publishes_parameter_events_as_stock_does`.

[Issue 2493](../issues/archived/2493-parameter-events-one-writer-per-executor.md):
in a multi-node image `/parameter_events` is announced under the first node
only, where stock lists every node. By design since issue 2023. Under W13's
ruling (user, 2026-11-13) it moves to stock's shape: every node is a
`/parameter_events` publisher. On zenoh this is one shared helper in the
shim (one data key expression, one publisher liveliness token per node),
which phase-554 reuses for lifecycle `transition_event`. The parity test
keeps this half in expected-failure form until then.

Acceptance: `ros2 topic info -v /parameter_events` lists every node of a
multi-node image, as stock does; the test is flipped to the plain check and
passes.

Done:

- The executor holds one `/parameter_events` writer per parameter node
  (`ParamState::event_publishers`), through the ordinary publisher path
  (`create_param_event_pub`, still the one creation site); each node's events
  go out on its own writer, and opting out drops it. `PARAM_EVENT_PUBLISHERS`
  is per node in the entity inventory and the zenoh liveliness default.
- zenoh: a VOLATILE publisher on one of the runtime's stock topics
  (`/parameter_events`, `/rosout`; any other publisher keeps its own zenoh
  publisher), on a data key the session already publishes on,
  with the same reliability and express choice, shares that zenoh publisher
  (one data key, a liveliness token, gid and sequence number per ROS
  publisher; undeclared when its last holder drops). No C ABI or vtable
  change. `ZenohSession::declare_node_topic_writer` / `NodeTopicWriter` is the
  helper phase-554 reuses for lifecycle `transition_event`. The same sharing
  now backs W13's per-node `/rosout` writers, which closes its "a plain
  publisher per node until W14" note.
- DDS and XRCE: an ordinary writer per node.

### W18 — A Cyclone workspace image has none of the default node interfaces

- **Status:** DONE (2026-12-04, this PR; #5410)

Found by W16. The Cyclone builds of the rust workspace images (listener,
service server) create no parameter services, no `/rosout` publisher and no
`/parameter_events` publisher. Each image logs at boot that
`register_type_descriptor` failed for the `rcl_interfaces` types, with
`PublisherCreationFailed`. `ros2 node info /listener` lists `/chatter` alone,
and `ros2 service list -t` lists `/add_two_ints` alone. The same images on
zenoh and XRCE have all of them, and so does the two-node parameter image on
Cyclone (its own `main`; issue 1268 fixed that road).

Expected-failure tests, in `ros2_cli_parity_dds_interop`:
- `default_node_interfaces_match_stock::case_1_cyclonedds`
- `service_list_with_types_answers_as_stock_does::case_1_cyclonedds`

Acceptance: both tests are flipped to the plain check and pass.

Cause: the sizing descriptor's `[types]` maxima (`max_fields`, `max_kinds`,
`max_nested_depth`, which become `NROS_CYCLONEDDS_MAX_*` for the descriptor
builder) were taken over the types the image's `[[endpoint]]` rows register,
and no row names the types the executor registers for the node's own
interfaces. A listener of `std_msgs/String` was stated `1`, `1`, `1`, so every
`rcl_interfaces` descriptor overflowed the builder. The two-node parameter
image has its own `main`, states no maxima, and kept the defaults.

Fix: `sizing_descriptor::type_facts` adds the types of every node-interface
family the image builds (`[image] infra_families`, read from the one
runtime-interface table, plus `/clock`'s `rosgraph_msgs/msg/Clock`). Their
packages have no bound table in a workspace's `generated/` tree, so the maxima
are refused, no `NROS_CYCLONEDDS_MAX_*` row is written, and the builder keeps
its default size. Stating them from the core packages' committed tables is
possible later; it is a saving, not a correctness question.

Both tests are the plain check now and pass on host 241 against Humble.

### W15 — A refused graph token leaves no trace in a hosted image's output

- **Status:** DONE (2026-11-13, #3696; issue 2492 resolved)

[Issue 2492](../issues/archived/2492-hosted-pool-exhaustion-log-lost.md): the
pool-exhaustion diagnostics that would have explained W10's gap were lost
(the Rust error never reached the console; the C line was block-buffered and
lost when the image was killed).

Acceptance: a killed hosted image keeps both diagnostics in its captured
output, checked by a test.

## Issues homed here (2026-11-21)

- [issue 2785](../issues/archived/2785-zephyr-cyclone-default-node-interfaces-hang.md): a Zephyr Cyclone image with the stock node interfaces boots and then emits no nros log record; with `node_interfaces = "none"` it runs (W13).
- [issue 2786](../issues/archived/2786-conf-fragment-registry-knob-silently-overridden.md): a conf fragment setting `CONFIG_NROS_CAPABILITY_ROSOUT=n` is silently overridden to `y` instead of refused (W13).
