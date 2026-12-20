The contract grammar moves to ros-launch-manifest v0.3.63. A contract may now state:
- a link's latency bound read from the launch tree;
- `route:` on an event chain, choosing its latest or earliest route;
- `max_publish_age`, `source_latency` (an external producer's, which may be read from the launch tree; an unset launch configuration makes it unknown) and `outages` on an endpoint;
- `max(…)` and `min(…)` in a value;
- `$(var …)` in topic, service, action and node keys;
- `if:`/`unless:` and `in_mode:` on an endpoint, and an event chain that starts at a service request;
- a fault reaction that reads its input;
- end-to-end protection for a topic, with its Data ID (`topics.<t>.e2e: { data_id }`), and `e2e: required` on a subscriber.

A dropped endpoint now leaves its node's paths, `args.<n>` is a closed set, and a timer path that writes `reads: []` reads no sampled subscription.

`--contracts` on the launch resolver may now be given more than once. The roots are searched in the order given, and the first that holds a file wins. The book gains a page, "What nano-ros guarantees", which states for each timing and safety property whether it is proven, checked when the image is built, enforced while it runs, or monitored.
