Three rclcpp spellings that ported Autoware code uses now compile unchanged in C++:
- `rclcpp::Node::OnSetParametersCallbackHandle`;
- a publisher's `get_gid()`, returning `const rmw_gid_t&`;
- a publisher's zero-argument `get_subscription_count()`.

`get_gid()` returns the same gid for the publisher's whole life. Where the backend reports no gid, it returns one unique among the image's publishers, marked with the implementation identifier `"nros_local"`. Such a gid is unique within one image only, so never compare it with a gid received from another process. `get_gid(buffer)` still reports that the backend has none.

The zero-argument count reads the graph of the executor the publisher's node runs on. Where that graph cannot be read, it answers `1` rather than `0` and logs the error once: a caller that skips work when nobody is listening then does the work instead of silently dropping it. Use `get_subscription_count(executor, &count)` when you need the error itself. The existing forms are unchanged.
