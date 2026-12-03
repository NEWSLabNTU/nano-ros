The RPi Pico W Zephyr board states a 64 KiB heap instead of 32 KiB. The default talker failed to configure with 32 KiB, because its parameter services alone need 48 KiB of heap.
