`message_filters` works on RTOS and bare-metal images: `Subscriber`,
`PassThrough`, `Synchronizer` with `ApproximateTime` or `ExactTime`, and
`TimeSynchronizer`, pairing exactly what ROS 2 Humble's version pairs. Each
synchronizer keeps its queued messages in a fixed block inside the object,
sized from `NROS_MESSAGE_FILTERS_QUEUE_SIZE`, so nothing is allocated per
message; callbacks take `const M&`. See "Synchronize topics on a board".
