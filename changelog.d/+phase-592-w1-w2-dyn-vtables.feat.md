The stack-floor walk binds a Rust trait-object (`dyn`) call only to that
slot of the vtables the image's live code holds. It no longer also binds every
function whose address escapes with the slot's signature, such as a callback
handed to C, which no `dyn` call can reach. A vtable that only code the link
dropped referred to is set aside when a GNU link map confirms the drop. The
walk's report also states, per thread, the largest call cycle it reaches and
that cycle's frame total (`scc` in `report.json`).
