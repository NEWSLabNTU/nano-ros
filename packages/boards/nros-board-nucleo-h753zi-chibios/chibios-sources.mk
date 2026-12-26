# What this board compiles from ChibiOS, asked of ChibiOS's OWN make fragments.
#
# build.rs runs `make -s -f chibios-sources.mk CHIBIOS=<tree> CONFDIR=<config> print`
# and compiles exactly the lists printed here. The fragments are the ones the
# upstream STM32H743 Nucleo-144 demo includes
# (demos/STM32/RT-STM32-MULTI/make/stm32h743zi_nucleo144.make), so the file list,
# include dirs and linker-script dir stay ChibiOS's facts and are never restated
# in this crate. hal.mk's smart build reads CONFDIR/halconf.h, so a driver the
# board's halconf.h turns off is not compiled.
#
# No test suite: the image's own code is the test. Nothing here builds or
# links; it only prints.

USE_SMART_BUILD := yes

include $(CHIBIOS)/os/license/license.mk
include $(CHIBIOS)/os/common/startup/ARMCMx/compilers/GCC/mk/startup_stm32h7xx.mk
include $(CHIBIOS)/os/hal/hal.mk
include $(CHIBIOS)/os/hal/ports/STM32/STM32H7xx/platform.mk
include $(CHIBIOS)/os/hal/boards/ST_NUCLEO144_H743ZI/board.mk
include $(CHIBIOS)/os/hal/osal/rt-nil/osal.mk
include $(CHIBIOS)/os/rt/rt.mk
include $(CHIBIOS)/os/common/ports/ARMv7-M/compilers/GCC/mk/port.mk

.PHONY: print
print:
	@echo "CSRC $(ALLCSRC)"
	@echo "ASMXSRC $(ALLXASMSRC)"
	@echo "ASMSRC $(ALLASMSRC)"
	@echo "INC $(ALLINC)"
	@echo "LDDIR $(STARTUPLD)"
