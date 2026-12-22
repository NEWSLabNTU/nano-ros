The contract-level checks a build makes before it bakes anything now stop
with a coded error, the same on every road (`nros codegen entry`, the Zephyr
system bake and `nros::main!`): `NROS-0049` when the contract and a
`qos_overrides` parameter disagree, `NROS-0050` when a hazard's
fault-tolerant time interval is overrun by the declared latencies,
`NROS-0051` when a contract's fault reaction cannot be baked as stated, and
`NROS-0047` for a callback with unbounded arrivals on an image that
supervises a deadline. The three roads run the same four checks, in one order.
