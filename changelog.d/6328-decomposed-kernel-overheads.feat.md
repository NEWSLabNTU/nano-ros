The response-time analysis now charges the kernel's overheads one mechanism at a time, each where it occurs. A board's timing profile (`[timing.profiles.<name>]` in `system.toml`) states `release_us`, `scheduling_us`, `context_switch_us`, `tick_handler_us`, `interrupt_us`, `crpd_us` and `ipi_us`.

- Every job costs a release, a scheduling decision and a context switch.
- A job that preempts also costs a second decision, the switch back and the cache reload of the job it preempted.
- Every interrupt costs its entry and exit, and the tick handler runs once per tick.

An overhead the profile leaves out is named in the `kernel-overhead` premise finding, which replaces the old "no kernel overhead per release" finding. A verdict that charges a measured overhead names the run that measured it. The inter-processor interrupt is recorded but not yet charged, so on a multi-core image it is still a `kernel-overhead` finding.
