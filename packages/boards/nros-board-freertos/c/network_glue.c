/*
 * network_glue.c — lwIP + FreeRTOS network plumbing called from Rust
 *
 * phase-370 W1 — the three KERNEL-only helpers that used to sit here
 * (`nros_freertos_start_scheduler`, `nros_freertos_create_task`,
 * `nros_freertos_set_current_task_priority`) moved to
 * `freertos_task_glue.c`. They touch no lwIP symbol, but this TU includes
 * `lwip/<name>.h` unconditionally, so a board whose network stack is the HOST's
 * could not reach them without dragging in a stack it does not have. The
 * FreeRTOS POSIX simulator is that board. Splitting was the alternative to a
 * second copy of `xTaskCreate` in a second file.
 *
 * Phase 152.1.B.1 — extracted from build.rs's ~~`STARTUP_C`~~ const.
 * Phase 152.1.B.2 — board-specific Ethernet init lifted to the
 * weak `nros_board_register_netif` / `nros_board_poll_netif`
 * hooks the overlay implements (see `board_mps2.c` for the
 * LAN9118 strong override). This TU is now board-agnostic and
 * can promote into the generic `nros-board-freertos` crate at
 * 152.1.B.4 without further changes.
 */

#include <stdint.h>
#include <stdlib.h>
#include <errno.h>

#include "FreeRTOS.h"
#include "task.h"

#include "lwip/init.h"
#include "lwip/tcpip.h"
#include "lwip/netif.h"
#include "lwip/ip4_addr.h"
#include "lwip/sockets.h"

/* ---- Weak board-init contract ----
 *
 * Overlays implement these to register their Ethernet driver with
 * lwIP + drive the poll loop. Default no-ops keep the generic
 * code linkable when an overlay is intentionally serial-only or
 * loopback-only.
 *
 * Signature contract:
 *   - nros_board_register_netif(mac, ip, netmask, gw): called
 *     once after tcpip_init completes. Set up the board's netif,
 *     call netifapi_netif_add + set_default + set_up + set_link_up.
 *     Return 0 on success, -1 on failure.
 *   - nros_board_poll_netif(): called periodically from the poll
 *     task. Drives the board's netif RX-FIFO drain (LAN9118,
 *     etc.). Default no-op for boards that use IRQ-driven RX.
 */
__attribute__((weak)) int nros_board_register_netif(
    const uint8_t mac[6],
    const uint8_t ip[4],
    const uint8_t netmask[4],
    const uint8_t gw[4])
{
    (void)mac; (void)ip; (void)netmask; (void)gw;
    return -1;  /* No board override → no Ethernet. */
}

__attribute__((weak)) void nros_board_poll_netif(void) {
    /* No board override → nothing to poll. */
}

/* ---- lwIP init bookkeeping ---- */
static volatile int lwip_init_done = 0;

static void tcpip_init_done_cb(void *arg) {
    (void)arg;
    lwip_init_done = 1;
}

/* ---- Public C API called from Rust ---- */

/*
 * Initialise the LAN9118 Ethernet + lwIP stack.
 *
 * Parameters are passed from Rust config:
 *   mac[6], ip[4], netmask[4], gateway[4]
 *
 * Returns 0 on success, -1 on failure.
 */
int nros_freertos_init_network(
    const uint8_t mac[6],
    const uint8_t ip[4],
    const uint8_t netmask[4],
    const uint8_t gw[4])
{
    /* Seed the C stdlib RNG with a value unique to this node.
     * Without this, rand() starts from seed 1 on every boot, causing
     * all QEMU instances to generate identical zenoh-pico session IDs
     * (16 bytes from LWIP_RAND → rand()). zenohd rejects duplicate
     * session IDs, so the second QEMU's z_open() always fails.
     *
     * Use IP octets directly — each node has a unique IP. Multiply to
     * spread bits and avoid XOR cancellation between MAC and IP. */
    {
        uint32_t seed = ((uint32_t)ip[0] << 24) | ((uint32_t)ip[1] << 16)
                      | ((uint32_t)ip[2] << 8)  | (uint32_t)ip[3];
        seed = seed * 2654435761u;  /* Knuth multiplicative hash */
        seed ^= ((uint32_t)mac[4] << 8) | (uint32_t)mac[5];
        if (seed == 0) seed = 1;
        srand(seed);
    }

    /* Start lwIP's tcpip_thread (scheduler must be running) */
    tcpip_init(tcpip_init_done_cb, NULL);
    while (!lwip_init_done) {
        vTaskDelay(1);
    }

    /* This task's per-thread netconn semaphore, now that lwIP is up: the
     * allocation is lwIP's mem_malloc, whose heap tcpip_init has just set up.
     * Before it, mem_malloc ran on an uninitialised heap (lwIP asserts
     * "mutex->mut != NULL" where its heap takes a mutex).
     * GitHub #7105. */
    lwip_socket_thread_init();

    /* Delegate netif registration to the board overlay.
     * Default weak impl returns -1 (no Ethernet); LAN9118 / STM ETH
     * / NXP ENET / etc. overlays provide the strong version. */
    int rc = nros_board_register_netif(mac, ip, netmask, gw);
    if (rc != 0) {
        /* phase-386 W4 / issue 0769 — say it HERE, at the one call site, so
         * the message does not depend on which weak default wins the link.
         *
         * Two weak `nros_board_register_netif` bodies exist in crates that
         * compose (this one, and nros-board-s32z270-freertos's), both
         * returning -1. Only S32Z270's printed, so RFC-0052's fail-loud
         * promise rode on winning an archive-order tie it does not control:
         * if this file's default won, the image went quiet and timed out —
         * exactly the outcome fail-loud exists to prevent.
         *
         * Strong-vs-weak cannot break the tie. The contract is that the
         * out-of-tree CONSUMER supplies the strong override, so promoting
         * either default would turn that override into a duplicate-symbol
         * link error. Moving the diagnostic to the caller dissolves the
         * question instead: whichever default runs, the operator is told.
         *
         * The board-specific detail stays in the board's own body, which
         * still prints when it is the one linked. This message is the
         * floor, not a replacement. */
        extern int printf(const char *, ...);
        /* RFC-0052, issue 0769: the strong override's contract. */
        printf("nros-board-freertos: no Ethernet — nros_board_register_netif "
               "returned %d. A board overlay or consumer must provide a strong "
               "override of nros_board_register_netif.\n", rc);
    }
    return rc;
}

/*
 * Drive the board's netif RX-FIFO drain. Called periodically from
 * the poll task. Default weak impl is a no-op (boards with
 * IRQ-driven RX or no Ethernet leave it alone).
 */
/* RX wake (issue 0917).
 *
 * The drain task used to sleep a fixed poll_interval_ms and look afterwards,
 * which on a burst is exactly the wrong order: the NIC's RX FIFO holds about
 * 10.5 KB on this board, an 8-fragment RTPS sample is ~11.4 KB of back-to-back
 * frames, and nothing drained between them. Waiting on a notification instead
 * makes the interval a CEILING rather than the normal cadence — boards with no
 * RX interrupt keep the old behaviour, because the wait still times out. */
static TaskHandle_t s_net_task;

void nros_freertos_net_register_drain_task(void) {
    s_net_task = xTaskGetCurrentTaskHandle();
}

void nros_freertos_net_wake_from_isr(void) {
    if (s_net_task == NULL) {
        return;
    }
    BaseType_t higher = pdFALSE;
    vTaskNotifyGiveFromISR(s_net_task, &higher);
    portYIELD_FROM_ISR(higher);
}

void nros_freertos_poll_network(void) {
    nros_board_poll_netif();
}

/* RX backlog (issue 0917).
 *
 * A board's drain is BOUNDED (lan9118_lwip_poll takes 16 frames a call) so a
 * poller that runs above the application cannot starve it. Bounded is right;
 * what came after it was not. When a drain stopped at its budget with frames
 * still in the FIFO, the drain task went back to waiting a full
 * poll_interval_ms, and on a board whose RX interrupt is masked while the FIFO
 * is non-empty (the an536 design: the ISR masks, the drain re-arms only on
 * EMPTY) nothing could wake it early - the one notification had already been
 * consumed. So the exact case the interrupt exists for, a FIFO with work in it,
 * fell back to the 5 ms poll the interrupt replaced.
 *
 * The board says so by calling this from inside nros_board_poll_netif; the
 * drain loop then drains again AT ONCE, and only a second backlog in a row
 * waits ONE tick. A wait is not free here: the LAN9118's FIFO holds about
 * seven full frames, which a 100 Mbps link fills in ~0.8 ms, so a one-tick
 * wait after the first backlog loses the tail of the burst it was called for
 * (the common backlog is a frame that landed while the drain re-armed the
 * interrupt, not a full budget). Two backlogs in a row means the link is
 * keeping the drain busy; one tick then still yields the CPU to the
 * application between batches, and 16 frames a millisecond is above a
 * 100 Mbps link's 12.5 KB/ms of full-size frames. It is a call FROM the
 * board rather than a weak query hook so it adds no weak symbol (and no
 * archive-order tie, see nros_board_register_netif above). Same task as the
 * drain loop, so the flag needs no synchronisation. */
static volatile int s_rx_backlog;

void nros_freertos_net_rx_backlog(void) {
    s_rx_backlog = 1;
}

/* The ONE drain loop, run by the network task of both entry lanes (the C/C++
 * `freertos_c_entry.c` and the Rust `entry.rs`). The Rust lane used to keep its
 * own `vTaskDelay` loop, which never registered as the wake target, so an RX
 * interrupt on a Rust image woke nobody and that lane stayed on the 5 ms poll
 * the C lane had left behind. Two spellings of one loop is how that happened.
 *
 * Drain FIRST, wait second; poll_interval_ms is a CEILING, not the cadence.
 * Never returns. */
void nros_freertos_net_drain_loop(uint32_t poll_ms) {
    const TickType_t ceiling = pdMS_TO_TICKS(poll_ms);
    int backlog_run = 0;
    nros_freertos_net_register_drain_task();
    for (;;) {
        s_rx_backlog = 0;
        nros_freertos_poll_network();
        TickType_t wait = ceiling;
        if (!s_rx_backlog) {
            backlog_run = 0;
        } else if (backlog_run++ == 0) {
            /* First backlog: drain again now, letting equal-priority tasks
             * (tcpip_thread, which consumes what the drain hands up) run. */
            taskYIELD();
            continue;
        } else if (ceiling > 1) {
            backlog_run = 0;
            wait = 1;
        }
        ulTaskNotifyTake(pdTRUE, wait);
    }
}

/*
 * Test TCP connectivity to a given IPv4 address and port.
 * Returns 0 on success, or the positive errno value on failure.
 */
int nros_freertos_test_tcp_connect(const uint8_t ip[4], uint16_t port) {
    struct sockaddr_in addr;
    int sock;

    sock = lwip_socket(AF_INET, SOCK_STREAM, 0);
    if (sock < 0) {
        return errno ? errno : 1;
    }

    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = lwip_htons(port);
    addr.sin_addr.s_addr = lwip_htonl(
        ((uint32_t)ip[0] << 24) |
        ((uint32_t)ip[1] << 16) |
        ((uint32_t)ip[2] << 8)  |
        (uint32_t)ip[3]);

    /* Set a 10-second connect/receive timeout. */
    struct timeval tv;
    tv.tv_sec = 10;
    tv.tv_usec = 0;
    lwip_setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));

    int ret = lwip_connect(sock, (struct sockaddr *)&addr, sizeof(addr));
    if (ret < 0) {
        int err = errno;
        lwip_close(sock);
        return err ? err : 1;
    }
    lwip_close(sock);
    return 0;
}

/*
 * Query lwIP netif state for diagnostics.
 * Returns a bitmask:
 *   bit 0: netif_default is set
 *   bit 1: netif is UP
 *   bit 2: link is UP
 *   bit 3: has IP address (non-zero)
 */
int nros_freertos_get_netif_state(void) {
    int flags = 0;
    if (netif_default != NULL) {
        flags |= 1;
        if (netif_default->flags & NETIF_FLAG_UP) flags |= 2;
        if (netif_default->flags & NETIF_FLAG_LINK_UP) flags |= 4;
        if (netif_default->ip_addr.addr != 0) flags |= 8;
    }
    return flags;
}
