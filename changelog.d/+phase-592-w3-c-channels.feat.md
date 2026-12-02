The stack-floor walk binds an indirect call by the struct field or
parameter its function pointer travels in, when every way into that field or
parameter can be read. Such a function, and for C every function its own
translation unit calls directly, then calls only what was stored there,
rather than every function of a matching signature. On a Nucleo Rust action
server this lowers the walked floor by about 4 %.
