A POSIX image can now run the zenoh RMW single-threaded (`[image.<id>.knobs.zenoh] multi_thread = false`): the executor reads the link in its own thread and parks on the socket between arrivals.
