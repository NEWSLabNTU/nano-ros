Board `mps2-an385-zephyr` declares its serial link (UART1), so an image there can dial a `serial/uart@40005000#...` locator again instead of being refused before it builds.
