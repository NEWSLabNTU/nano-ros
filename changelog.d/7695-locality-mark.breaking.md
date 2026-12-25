The `create_service` and `create_client` vtable slots take a NULLable options
pointer before the out parameter: `const rmw_service_options_t *` and
`const rmw_client_options_t *`. NULL means all defaults. A C or C++ RMW backend
built outside this tree must add the parameter to both functions. It may
ignore the parameter, as every in-tree backend does today.
