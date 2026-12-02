The stack-floor walk narrows C indirect calls one call site at a time: a call
whose function pointer's field or parameter can be read is bound to what was
stored there even when another call in the same function cannot be, and that
other call is bound by its own signature alone. A rebinding never adds a call
the machine code does not make. On a Nucleo C talker this lowers the walked
floor by about 4.5 % beyond the previous narrowing.
