/*
 * RFC-0132, phase-478 I53 amendment (A7) -- the `udp` backend through
 * `nros dev can-gateway` onto a SocketCAN interface and back, end to end.
 *
 * Run inside the namespace scripts/test/can-frame-udp-gateway.sh sets up
 * (loopback up, vcan0 up with the CAN FD MTU, the gateway listening on
 * 127.0.0.1:<base> with --image 127.0.0.1:<base+1> --can vcan0):
 *
 *   image -> bus  a classic frame 0x123 and an FD frame 0x1ABCDEF0 (EXT, BRS,
 *                 64 bytes) sent through the backend arrive on vcan0, byte
 *                 for byte;
 *   bus -> image  a classic frame written on vcan0 arrives at the backend's
 *                 recv, which the image only receives (it sent nothing since).
 *
 *   can-udp-gateway-e2e <base port>
 */
#include <linux/can.h>
#include <linux/can/raw.h>
#include <net/if.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#include "nros/platform_can.h"
#include "nros_board_can_image.h"

uint64_t nros_platform_clock_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

#define CHECK(c)                                                                 \
    do {                                                                         \
        if (!(c)) {                                                              \
            printf("FAIL %s:%d %s\n", __FILE__, __LINE__, #c);                   \
            return 1;                                                            \
        }                                                                        \
    } while (0)

static int open_vcan(void) {
    int s = socket(PF_CAN, SOCK_RAW, CAN_RAW);
    int one = 1;
    struct sockaddr_can a;
    if (s < 0) {
        return -1;
    }
    setsockopt(s, SOL_CAN_RAW, CAN_RAW_FD_FRAMES, &one, sizeof one);
    memset(&a, 0, sizeof a);
    a.can_family = AF_CAN;
    a.can_ifindex = (int)if_nametoindex("vcan0");
    if (a.can_ifindex == 0 || bind(s, (struct sockaddr *)&a, sizeof a) != 0) {
        return -1;
    }
    return s;
}

/* Read one frame from vcan0 within 2 s; returns its byte count or -1. */
static int read_vcan(int s, struct canfd_frame *f) {
    struct pollfd p = {s, POLLIN, 0};
    if (poll(&p, 1, 2000) != 1) {
        return -1;
    }
    return (int)read(s, f, sizeof *f);
}

int main(int argc, char **argv) {
    char spec[32];
    nros_platform_can_t c;
    nros_platform_can_frame_t f, r;
    struct canfd_frame bus;
    int base = argc > 1 ? atoi(argv[1]) : 47101;
    int vcan = open_vcan();
    CHECK(vcan >= 0);
    snprintf(spec, sizeof spec, "127.0.0.1:%d/%d", base, base + 1);
    CHECK(nros_board_can_set_image_device(spec, strlen(spec)) == 0);
    CHECK(nros_platform_can_open(&c, NULL, 1) == NROS_PLATFORM_CAN_OK);

    /* image -> bus: classic */
    memset(&f, 0, sizeof f);
    f.id = 0x123;
    f.len = 8;
    for (int i = 0; i < 8; i++) {
        f.data[i] = (uint8_t)(0xA0 + i);
    }
    CHECK(nros_platform_can_send(&c, &f, 100000) == NROS_PLATFORM_CAN_OK);
    CHECK(read_vcan(vcan, &bus) == (int)CAN_MTU);
    CHECK(bus.can_id == 0x123 && bus.len == 8 && bus.data[7] == 0xA7);

    /* image -> bus: FD, extended id, BRS, 64 bytes */
    f.id = 0x1ABCDEF0;
    f.flags = NROS_PLATFORM_CAN_FLAG_EXT | NROS_PLATFORM_CAN_FLAG_FD | NROS_PLATFORM_CAN_FLAG_BRS;
    f.len = 64;
    for (int i = 0; i < 64; i++) {
        f.data[i] = (uint8_t)i;
    }
    CHECK(nros_platform_can_send(&c, &f, 100000) == NROS_PLATFORM_CAN_OK);
    CHECK(read_vcan(vcan, &bus) == (int)CANFD_MTU);
    CHECK(bus.can_id == (0x1ABCDEF0u | CAN_EFF_FLAG) && bus.len == 64 &&
          (bus.flags & CANFD_BRS) && bus.data[63] == 63);

    /* bus -> image */
    struct can_frame out;
    memset(&out, 0, sizeof out);
    out.can_id = 0x456;
    out.can_dlc = 3;
    out.data[0] = 1;
    out.data[1] = 2;
    out.data[2] = 3;
    CHECK(write(vcan, &out, sizeof out) == (ssize_t)sizeof out);
    CHECK(nros_platform_can_recv(&c, &r, 2000000) == NROS_PLATFORM_CAN_OK);
    CHECK(r.id == 0x456 && r.len == 3 && r.flags == 0 && r.data[2] == 3);

    nros_platform_can_close(&c);
    close(vcan);
    printf("E2E OK\n");
    return 0;
}
