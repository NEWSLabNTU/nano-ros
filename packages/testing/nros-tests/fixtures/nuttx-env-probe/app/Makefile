# phase-581 W10 -- see Kconfig. Registered as an NSH builtin by name.
include $(APPDIR)/Make.defs

PROGNAME  = nros_env_probe
PRIORITY  = SCHED_PRIORITY_DEFAULT
STACKSIZE = $(CONFIG_DEFAULT_TASK_STACKSIZE)
MODULE    = $(CONFIG_NROS_ENV_PROBE)

MAINSRC = nros_env_probe_main.c

include $(APPDIR)/Application.mk
