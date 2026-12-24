The contract grammar moves to ros-launch-manifest v0.3.66. Each timing error now says which kind of refusal it is: infeasible (no run can meet the requirement) or a design misfit (the design, run at its stated limits, misses it). Three findings that refused a contract are now warnings that report the requirement as unverified:
- an outage bound on a topic whose external publisher states no rate;
- a `lossless` topic over a link with no stated loss bound;
- a jitter range wider than the topic's `max_jitter`.

A contract that was refused only for one of these is now accepted, with a warning. Two changes can refuse a launch file that was accepted:
- an `if:` or `unless:` that reads a launch argument `args:` does not declare is an error;
- so is a `$(` left over after substitution.

An event chain that crosses a sampled read part-way along its route now gets a route instead of none, so it is ranked, and may then be reported infeasible.

A sched task may now state `priority = "default"`, the scheduler's default policy. On the host it runs as a sched task with no real-time level does today (`SCHED_OTHER`, below every `SCHED_FIFO` level). On an RTOS the build stops and asks for a level, because every RTOS task runs at one. The new placement keys `cpus`, `nice` and `uclamp` are read, and a sched task that states one stops the build, because no board applies them yet.
