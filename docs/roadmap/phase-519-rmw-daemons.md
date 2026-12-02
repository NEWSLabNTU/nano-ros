# Phase 519 — The RMW daemons: the zenoh router and the XRCE agent

**Status (2026-11-01, latest). W3 done (W3a + W3b).** A contract's declared
ingress now reaches `rmw_subscription_options_t::ingress_rate_mhz` on every
surface, through the sizing descriptor, and a nano-ros image was measured paced
by the agent (10.34 Hz against a 100 Hz publisher). The declarative Rust
`Component`, which first measured unpaced because it handed the backend no
bound, is paced too since issue 2208. W1 and W2 are still deferred.

**Status (2026-11-01, later). W3a done; W3b open.** The maintainer chose the
guarded request. The agent's `max_bytes_per_second` was measured: it bounds the
rate, it ages each sample by one period, and it stops the stream when its
bucket is smaller than one sample. The XRCE backend now derives it from
`rmw_subscription_options_t::ingress_rate_mhz` behind three guards. W3b
carries a subscription's declared ingress into that field. W1 and W2 are still
deferred.

**Status (2026-11-01). W4 done; W1-W3 still deferred.** The maintainer took
W4 out of the deferral. `just xrce agent <locator | leaf[:image]>` starts the
provisioned agent on the locator a domain or an image states, the READMEs use
it, and `check-xrce-agent-invocations` keeps hand-typed agent commands out.

**Status (2026-10-26). Deferred by the maintainer; nothing started.** Every
item waits for a reason to start: W1 for a shared router, W2 for a maintainer
to file it, W3 and W4 for XRCE work to be prioritised. This
phase owns the work that lands on the host-side process a device talks
through, rather than on the device: `rmw_zenohd` for zenoh and
`MicroXRCEAgent` for XRCE. Neither is shipped by nano-ros. The router is ROS's
own (RFC-0075) and the agent is provisioned by `nros setup --tool xrce-agent`.
What nano-ros owns is what it hands them, and how a user starts them.

**Prior:** [phase-516](archived/phase-516-low-severity-issues-with-no-home.md)
W1, which landed the router `downsampling` rule (RFC-0074 enforcement point 1)
and closed [issue 0506](../issues/archived/0506-transport-band-unbounded-preemption.md).
W1 and W2 below are its two items that did not land. They moved here on
2026-10-26, with the rest of phase-516 done.

---

## Why a phase

Router-side and agent-side work kept landing in phases that were about
something else: the ingress budget (phase-462, phase-516), the router's
provenance (phase-362), DDS isolation for the agent (issue 1009). Each one
archived when its own work landed, leaving the daemon half with no home. This
phase is that home.

## Work items

### W1 — a stated interface for the router rule — DEFERRED

- **Status:** BLOCKED (deferred by the maintainer, 2026-10-26; waits for the first deployment that puts two consumers on one router)

*Moved from phase-516 W1d.* An `[image.<id>]` deployment fact that lowers to
the `downsampling` item's `interfaces`, so a router that is not an edge router
applies the rule only on the link facing the device.

**Why.** The rule matches on keyexpr only, so it caps that topic toward every
consumer the router forwards it to. On an edge router (one router per device
segment, which is what `just <platform>::zenohd <model>` starts), every such
consumer is the device, and that is correct. On a router shared with other
consumers, two things go wrong silently:

- another zenoh-pico device on the same topic gets the lowest declared rate;
- a client-mode ROS 2 node, such as `rosbag record`, gets it too, and records
  a fraction of the stream with no error.

A peer-mode host node is not affected, because it links to its peers directly
(measured in phase-516 W1b). An all-serial image is already targeted by
`link_protocols: ["serial"]`. This item is the same targeting for an IP link.

**Never inferred.** The interface name (`eth1`, `enp3s0`) belongs to the host
running the router. The model knows only the device's locator. A wrong guess
does not fail: the rule then matches nothing, looks deployed, and saves nothing.

**Trigger.** The first deployment that puts two devices, or a device and a
recording host node, on one router. Nothing in the tree does yet.

**Done when** a stated interface lowers to `interfaces` (one item per
interface, so devices on different links keep their own rates). It must be
refused when the image's link cannot carry it. A cell shows a consumer on
another link receiving full rate while the device's link is capped.

### W2 — upstream: a burst term for zenoh `downsampling` — DEFERRED

- **Status:** BLOCKED (deferred by the maintainer, 2026-10-26; waits for a maintainer to file the feature request with eclipse-zenoh)

*Moved from phase-516 W1e.* zenoh's interceptor enforces a minimum interval
per keyexpr, so the router half of the ingress budget runs at burst 1
(RFC-0074 "As lowered" point 1). A token-bucket mode (`freq` plus `burst`)
would let it carry the declared burst too.

**Owner: a maintainer.** It is a feature request to eclipse-zenoh, not
a change in this tree. Until it lands, the lowering stays at burst 1.

**Done when** the request is filed and linked here. If upstream ships it, the
lowering gains the term, behind a check of the router's zenoh version.

### W3 — the ingress budget at the XRCE agent — DONE (2026-11-01)

- **Status:** DONE (2026-11-01)

RFC-0074 enforcement point 1 exists only for zenoh. An XRCE subscriber asks
the agent for data with a `uxrDeliveryControl`, and nano-ros asks for
everything (`packages/rmw/xrce/nros-rmw-xrce/src/subscriber.c`: every field
unlimited, `min_pace_period = 0`). Read in the pinned agent (v2.4.3,
`third-party/xrce/agent`):

- `min_pace_period` is carried on the wire and never read, so it paces nothing;
- `max_bytes_per_second` is enforced, as a token bucket in
  `Reader::read_task` whose capacity defaults to one second of the rate.

So the lever that exists is a byte rate with a one-second burst. It is not a
message rate. It is the DEVICE that asks for it, so unlike the zenoh rule it
needs no deployment step. What it does to the excess is untested. The read
blocks on the bucket, so the excess presumably queues in the agent's DDS
reader under its history QoS rather than being dropped. That would make the
device read stale samples, which could be worse than reading fewer.

**Done when** a measurement says whether `max_bytes_per_second`, derived from
`rate_hz` and the type's bound size, bounds the device's receive rate, and
whether what it delivers is fresh. Then either the subscriber requests it from
the declared ingress (with an RFC-0074 amendment), or RFC-0074 records why
XRCE has no enforcement point 1.

**Measured (2026-11-01), and decided.** RFC-0074 "On XRCE" has the table. At
10 Hz declared against a 100 Hz publisher, the device received 9.99–10.06 Hz
in every cell. The median age was 104 ms at reader depth 1, 195 ms at depth
10 and 1095 ms at depth 100, against 0.2 ms unpaced. A rate below one sample
a second delivered nothing for 15 s, with no error. The excess is shed by the
agent-side reader's history, and what does arrive is one period old. The
maintainer chose option one: request it, behind guards.

**W3a — the backend half (landed).**

- `rmw_subscription_options_t` gains `uint32_t ingress_rate_mhz`. It takes the
  old `_reserved[4]`, so the struct is still 8 bytes. `TopicInfo` has
  `with_ingress_rate_mhz`, and `nros-rmw-cffi` carries the field both ways.
- `xrce_ingress_max_bytes_per_second` (in `internal.h`) asks the agent for
  `rate_hz x rx_buffer_hint`, rounded up. It asks for everything, and logs why,
  in two cases: when `rate_hz < 1` (the bucket would be smaller than one
  sample) and when the product exceeds the wire field's 65535. Test:
  `nros_rmw_xrce_ingress_pace` in `just check rmw-xrce`.

**W3b — the declaration reaches the field (as planned).** Before W3b no
caller set `ingress_rate_mhz`, so every image asked for everything. The declaration lives in the contract
(`sub.<endpoint>.ingress.rate_hz`). Each surface has to fill the field the
way it fills `rx_buffer_hint`:

- the Rust executor, through `TopicInfo`;
- the C and C++ subscription options, through the generated declared-QoS
  header, which today carries depth, reliability and durability for a
  compile-time check only.

**Done when** an image whose contract declares an ingress on an XRCE
subscription asks the agent for the derived pace, and that is measured once
against the agent.

**W3b — landed.** The design differs from the sketch above in one place: the
C and C++ surfaces do not read the generated declared-QoS header. That header
is a compile-time check, while the runtime already has a per-endpoint table
every surface consults at registration (`nros_node::declared_qos`, filled by
`nros-node/build.rs` from the sizing descriptor). So the rate rides there, on
one carrier for all three languages:

- `EntityDecl::ingress_rate` is read from `contracts.sub_endpoints.<ep>.ingress`
  in `EntityInventory::from_model`, and the contract join copies it onto a
  probed row it attributes.
- The descriptor's `[[endpoint]]` row gains `ingress_rate_mhz` (additive; the
  schema version did not move). An unattributed row refuses it with its other
  contract facts, and a shared runtime whose entries disagree refuses it (D12
  rule 2).
- `DeclaredEndpoint::ingress_rate_mhz`, and `declared_qos::with_declared_ingress`
  at the five registrations that build a `TopicInfo`: `Executor::open_subscription`,
  the two `Node` subscription verbs, and the C and C++ polling subscriptions.
- The XRCE backend now LOGS a declared rate it cannot pace because the
  registration stated no bound, instead of staying silent.

Tests: `declared_qos` unit tests (lookup, with negative controls), a fifth
declared-image test in `just check declared-qos-registration` over the
descriptor fixture's `/paced` row, the composer's row, round-trip, refusal and
D12 tests in `nros-cli-core`, and `nros_rmw_xrce_ingress_pace`'s no-bound case.

**Measured** (RFC-0074 "On XRCE"): a native XRCE image with a typed
subscription to `builtin_interfaces/msg/Time`, `ingress: { rate_hz: 10 }`,
received 10.34 Hz with a median age of 100.5 ms against a 100 Hz publisher;
the same image with no `ingress` received 100.07 Hz at 0.4 ms. The declarative
Rust `Component` shape was measured unpaced, with the new log line naming the
missing bound. Issue 2208 fixed it: the same shape now receives 10.34 Hz at
100.5 ms.

### W4 — one door for starting the agent — DONE (2026-11-01)

- **Status:** DONE (2026-11-01)

The router has one: `nros_router_exec <locator> [model]`, run by every
`just <platform>::zenohd`, resolved by `nros_zenohd_bin`, and gated by
`check-zenohd-flag-invocations`. The agent has `just setup xrce` and
`just xrce build-agent`, and nothing that starts it. The READMEs that need it
type it by hand (`MicroXRCEAgent udp4 -p 8888` in
`examples/px4/rust/companion/README.md` and
`examples/workspaces/bridge-xrce/README.md`). That restates the transport and
port the image's domain already owns (RFC-0109 U8: the domain's `locator` is
the owner). The test harness also pins the agent's DDS side to loopback
(`apply_fastdds_profile`, issue 1009), which a hand-started agent does not get.

**Done when** `just <platform>::xrce-agent` (or one shared verb) starts the
provisioned agent on the transport and port the image's locator states. The
READMEs then use it, and a gate keeps a hand-typed `MicroXRCEAgent` command out
of the docs the way `check-zenohd-flag-invocations` does for the router.

**Landed.**

- The door is `scripts/dev/xrce-agent.sh`: `nros_xrce_agent_bin`,
  `nros_xrce_agent_args <locator>`, `nros_xrce_agent_exec <locator>` and
  `nros_xrce_agent_hint`. It runs the agent `just setup xrce` published at
  `$(nros_build_dir "$NROS_KIND_XRCE_AGENT")/MicroXRCEAgent`, which is the ROS-paired build
  or the store agent's wrapper (issue 0741). PATH is not searched, for the
  router resolver's reason.
- The locator is nano-ros's own spelling: `udp/<host>:<port>`,
  `tcp/<host>:<port>` (an IPv6 host in brackets becomes `udp6`/`tcp6`), a bare
  `<host>:<port>` (the XRCE client's `NROS_LOCATOR` form, which is UDP), and
  `serial/<dev>#baudrate=<n>`. The host is where the device dials: the agent
  has no bind option and listens on every interface of the family. A serial
  locator naming the device's UART (`UART_0`) is refused unless
  `NROS_XRCE_AGENT_DEV` names the host end. `custom://` is refused.
- `just xrce agent` is one shared verb, not one per platform. With no argument
  it uses `$NROS_LOCATOR` or `udp/127.0.0.1:8888`; a locator is used as
  written; a directory holding a `system.toml` (`<leaf>[:<image>]`) is read for
  that image's locator through `nros ws leaf-system`. An image whose RMW is not
  xrce, or which states no locator, is refused. Flags after the target go to
  the agent. The argument is positional because a module recipe does not parse
  `name=value`.
- DDS isolation is deliberately NOT applied. Issue 1009 measured that a
  loopback profile on one side only gives no discovery, and the ROS peer a
  reader starts by hand carries none. `FASTRTPS_DEFAULT_PROFILES_FILE` passes
  through for a caller that pins both sides.
- Measured: `just xrce agent examples/zephyr/c/action-client:zephyr_xrce` bound
  the agent on `0.0.0.0:2018`, the port that image states.
- Sites moved to the verb: `examples/workspaces/bridge-xrce/README.md`,
  `examples/px4/rust/companion/README.md` and the doc comments of its three
  crates, and `docs/reference/px4-xrce-companion.md`.
- Gates: `check-xrce-agent-invocations` (no `MicroXRCEAgent <transport>`
  outside history, `third-party/` and the test harness; it has a self-test) and
  `check-xrce-agent-door` (the locator table, 16 rows).

**Not covered.** A copied-out example has no `just`, so its README tells the
reader to run the verb in the nano-ros checkout. An `nros` subcommand would
remove that step; nothing in this item needed one.

## Issues homed here

None yet. W1 and W2 carry no issue. They are the remainder of
[issue 0506](../issues/archived/0506-transport-band-unbounded-preemption.md),
which phase-516 closed.

## Acceptance

- [ ] Each work item is done, or closed with its reason written in this doc.
