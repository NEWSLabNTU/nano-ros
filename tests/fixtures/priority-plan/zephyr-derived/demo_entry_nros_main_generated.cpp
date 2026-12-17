// Issue #6096 -- the sched task table of a generated entry, cut to what
// scripts/check-sched-task-priority-plan-image.py reads. Hand-written fixture.
static const ::rclcpp::board::NativeSchedTaskSpec __nros_sched_tasks[2] = {
    {
        .name = "derived-talker",
        .priority = 5LL,
        .spin_period_us = 10000ull,
    },
    {
        .name = "derived-listener",
        .priority = 6LL,
        .spin_period_us = 100000ull,
    },
};
