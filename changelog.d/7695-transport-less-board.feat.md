The mps2-an385 boards have a transport-less form. `nros-board-mps2-an385` and
`nros-board-mps2-an385-freertos` take a `no-transport` feature, which builds no
link at all. Bare metal links neither smoltcp and the LAN9118 driver nor the
UART driver. FreeRTOS skips lwIP's bring-up, the drain task and the netif check,
and compiles no LAN9118 netif driver. `nros build` picks this form by itself when the image's RMW descriptor states
`[rmw.facts] wire = false`, the fact a backend whose endpoints are all in the
image states. The form is exclusive with `ethernet`, `serial` and `rmw-zenoh`,
and asking for both is a compile error that says so.
