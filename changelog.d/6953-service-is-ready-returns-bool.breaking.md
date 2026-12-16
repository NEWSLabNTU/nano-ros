`rclcpp::Client<S>::service_is_ready()` (and the same method on `ClientHandle<S>` and `PollClient<S>`) now returns `bool`, as upstream rclcpp does. It is `true` only when a matching server is visible. A failed probe, or a backend that cannot tell, now reads as not ready.

Before, it returned `ResultOf<bool>`, whose bool conversion means "the probe ran". Upstream's `if (!client->service_is_ready())` therefore compiled and treated a successful "no server" as ready, so the client sent with no server and waited forever.

If you need the three-way answer, call `probe_service_is_ready()`. Converting any `ResultOf<bool>` to `bool` is now a compile error: use `.ok()` and `.value()`.
