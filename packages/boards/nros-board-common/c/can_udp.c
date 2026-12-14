/*
 * RFC-0132, phase-478 I53 amendment -- the CAN frame driver's `udp` backend:
 * CAN frames as UDP datagrams, for an image with a network and no CAN
 * controller (an emulator), or a rig that wants its frames on the host. A host
 * gateway (`nros dev can-gateway`) puts them on a SocketCAN interface.
 *
 * One portable file over the BSD socket calls, compiled on a board whose
 * descriptor states `[board.net] sockets = "bsd"`: Zephyr (zsock_*), lwIP with
 * LWIP_SOCKET (lwip_*), and a Linux-process board (the host's sockets). An
 * OBJECT of the image, never an archive member, so it beats the weak fail-loud
 * defaults wherever both are compiled.
 *
 * The target. `[image.<id>.can] driver = "udp"` with `peer`, `port` and
 * `local_port` is the one authored home. On Zephyr it arrives as the
 * promptless CONFIG_NROS_CAN_UDP_* symbols the module renders from the
 * resolved row; on the cargo and cmake roads the board stores it in the image
 * device store (nros_board_can_image.h) as `<peer>:<port>/<local_port>`, the
 * `udp` row's device field.
 * `open`'s `device` argument is not an alternative target and is ignored, as
 * the mock ignores it.
 *
 * The wire (RFC-0132 A3): one frame per datagram, little-endian,
 *
 *   0  2  magic "NC"          8  4  CAN id
 *   2  1  version (1)        12  1  frame flags (EXT, FD, BRS)
 *   3  1  header flags (0)   13  1  len (payload bytes)
 *   4  2  sequence, wrapping 14  len payload
 *   6  2  reserved (0)
 *
 * A datagram is delivered only from `peer:port` and only when its length,
 * header and frame check out; anything else is dropped and counted by reason,
 * and the first drop of each reason is logged, so no drop is silent.
 */

#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "nros/platform.h"
#include "nros/platform_can.h"

#if defined(__ZEPHYR__)
#include <errno.h>
#include <zephyr/net/socket.h>
#define CU_AF_INET AF_INET
#define CU_SOCK_DGRAM SOCK_DGRAM
#define CU_IPPROTO_UDP IPPROTO_UDP
#define CU_DONTWAIT ZSOCK_MSG_DONTWAIT
#define CU_SEND_FLAGS ZSOCK_MSG_DONTWAIT
#define cu_socket zsock_socket
#define cu_bind zsock_bind
#define cu_sendto zsock_sendto
#define cu_recvfrom zsock_recvfrom
#define cu_close zsock_close
#define cu_inet_pton zsock_inet_pton
typedef struct sockaddr cu_sockaddr;
typedef struct sockaddr_in cu_sockaddr_in;
typedef socklen_t cu_socklen;
#elif defined(NROS_CAN_UDP_LWIP)
#include "lwip/sockets.h"
#include "lwip/inet.h"
#define CU_AF_INET AF_INET
#define CU_SOCK_DGRAM SOCK_DGRAM
#define CU_IPPROTO_UDP IPPROTO_UDP
#define CU_DONTWAIT MSG_DONTWAIT
#define CU_SEND_FLAGS MSG_DONTWAIT
#define cu_socket lwip_socket
#define cu_bind lwip_bind
#define cu_sendto lwip_sendto
#define cu_recvfrom lwip_recvfrom
#define cu_close lwip_close
#define cu_inet_pton lwip_inet_pton
typedef struct sockaddr cu_sockaddr;
typedef struct sockaddr_in cu_sockaddr_in;
typedef socklen_t cu_socklen;
#else
#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <poll.h>
#include <sys/socket.h>
#include <unistd.h>
#define CU_AF_INET AF_INET
#define CU_SOCK_DGRAM SOCK_DGRAM
#define CU_IPPROTO_UDP IPPROTO_UDP
#define CU_DONTWAIT MSG_DONTWAIT
/* A host send never raises SIGPIPE (issue 2799). */
#define CU_SEND_FLAGS (MSG_DONTWAIT | MSG_NOSIGNAL)
#define cu_socket socket
#define cu_bind bind
#define cu_sendto sendto
#define cu_recvfrom recvfrom
#define cu_close close
#define cu_inet_pton inet_pton
typedef struct sockaddr cu_sockaddr;
typedef struct sockaddr_in cu_sockaddr_in;
typedef socklen_t cu_socklen;
#endif

#if !defined(__ZEPHYR__)
#include "nros_board_can_image.h"
#endif

#define CAN_UDP_MAGIC 0x55444343u /* "CCDU", the handle's own tag */
#define CAN_UDP_HDR 14u
#define CAN_UDP_DGRAM_MAX (CAN_UDP_HDR + NROS_PLATFORM_CAN_FD_MAX_LEN)
#define CAN_UDP_WIRE_FLAGS                                                       \
    (NROS_PLATFORM_CAN_FLAG_EXT | NROS_PLATFORM_CAN_FLAG_FD | NROS_PLATFORM_CAN_FLAG_BRS)

/* Why a datagram was dropped on receive. */
enum can_udp_drop {
    CAN_UDP_DROP_SOURCE = 0, /* not from peer:port */
    CAN_UDP_DROP_MALFORMED,  /* length, magic, reserved bytes or frame check */
    CAN_UDP_DROP_VERSION,    /* an unknown version or header flag */
    CAN_UDP_DROP_REFUSED,    /* an ICMP port-unreachable surfaced on receive */
    CAN_UDP_DROP_KINDS
};

struct can_udp {
    uint32_t magic;
    int fd;
    uint8_t fd_active;
    uint8_t logged;      /* bit per enum can_udp_drop: first drop logged */
    uint16_t tx_seq;     /* next sequence number to send */
    uint16_t rx_seq;     /* last sequence received, for the gap count */
    uint8_t rx_seen;     /* rx_seq holds a value */
    uint8_t pad0;
    uint32_t peer_addr;  /* network order */
    uint16_t peer_port;  /* network order */
    uint16_t pad1;
    uint32_t drops[CAN_UDP_DROP_KINDS];
    uint32_t rx_gaps;    /* sequence numbers skipped or reordered */
};

/* Measured: 44 bytes, alignment 4 (x86_64 and 32-bit alike). */
NROS_PLATFORM_CAN_STORAGE_FITS(struct can_udp);

static const char *const k_drop_reason[CAN_UDP_DROP_KINDS] = {
    "not from the peer", "malformed", "unknown version or header flags",
    "port unreachable at the peer",
};

static struct can_udp *can_udp_state(nros_platform_can_t *can) {
    return (struct can_udp *)(void *)can->opaque;
}

static const struct can_udp *can_udp_cstate(const nros_platform_can_t *can) {
    return (const struct can_udp *)(const void *)can->opaque;
}

static void can_udp_drop(struct can_udp *s, enum can_udp_drop why) {
    s->drops[why]++;
    if ((s->logged & (uint8_t)(1u << why)) == 0u) {
        s->logged |= (uint8_t)(1u << why);
        printf("nros: CAN udp backend: dropped a datagram (%s); later drops of this "
               "kind are counted, not logged\n",
               k_drop_reason[why]);
    }
}

static int can_udp_errno(void) {
    return errno;
}

/* Wait until the socket is readable (`in`) or writable, up to `timeout_us`.
 * Returns 1 ready, 0 timed out, -1 error. */
static int can_udp_wait(int fd, int in, uint32_t timeout_us) {
    int ms = (int)((timeout_us + 999u) / 1000u);
#if defined(__ZEPHYR__)
    struct zsock_pollfd p;
    p.fd = fd;
    p.events = in ? ZSOCK_POLLIN : ZSOCK_POLLOUT;
    p.revents = 0;
    int rc = zsock_poll(&p, 1, ms);
#elif defined(NROS_CAN_UDP_LWIP)
    fd_set set;
    struct timeval tv;
    FD_ZERO(&set);
    FD_SET(fd, &set);
    tv.tv_sec = (long)(timeout_us / 1000000u);
    tv.tv_usec = (long)(timeout_us % 1000000u);
    int rc = lwip_select(fd + 1, in ? &set : NULL, in ? NULL : &set, NULL, &tv);
    (void)ms;
#else
    struct pollfd p;
    p.fd = fd;
    p.events = in ? POLLIN : POLLOUT;
    p.revents = 0;
    int rc = poll(&p, 1, ms);
#endif
    if (rc < 0) {
        return -1;
    }
    return rc > 0 ? 1 : 0;
}

/* Parse an unsigned decimal in [lo, hi] from s[0..n); 0 on success. */
static int can_udp_parse_u16(const char *s, size_t n, uint32_t lo, uint32_t hi, uint16_t *out) {
    uint32_t v = 0u;
    size_t i;
    if (n == 0u || n > 5u) {
        return -1;
    }
    for (i = 0u; i < n; i++) {
        if (s[i] < '0' || s[i] > '9') {
            return -1;
        }
        v = v * 10u + (uint32_t)(s[i] - '0');
    }
    if (v < lo || v > hi) {
        return -1;
    }
    *out = (uint16_t)v;
    return 0;
}

/* The image's target: peer address and ports, network order. 0 on success. */
static int can_udp_target(uint32_t *peer, uint16_t *port, uint16_t *local_port) {
    char addr[16];
    uint16_t p = 0u;
    uint16_t lp = 0u;
    struct in_addr in;
#if defined(__ZEPHYR__)
#if defined(CONFIG_NROS_CAN_UDP)
    const char *peer_s = CONFIG_NROS_CAN_UDP_PEER;
    size_t len = strlen(peer_s);
    if (len == 0u || len >= sizeof(addr)) {
        return -1;
    }
    memcpy(addr, peer_s, len + 1u);
    p = (uint16_t)CONFIG_NROS_CAN_UDP_PORT;
    lp = (uint16_t)CONFIG_NROS_CAN_UDP_LOCAL_PORT;
#else
    return -1;
#endif
#else
    /* `<peer>:<port>/<local_port>`, as the board stored it. */
    const char *spec = nros_board_can_image_device();
    const char *colon;
    const char *slash;
    size_t alen;
    if (spec == NULL) {
        return -1;
    }
    colon = strchr(spec, ':');
    slash = colon != NULL ? strchr(colon, '/') : NULL;
    if (colon == NULL || slash == NULL) {
        return -1;
    }
    alen = (size_t)(colon - spec);
    if (alen == 0u || alen >= sizeof(addr)) {
        return -1;
    }
    memcpy(addr, spec, alen);
    addr[alen] = '\0';
    if (can_udp_parse_u16(colon + 1, (size_t)(slash - colon - 1), 1u, 65535u, &p) != 0 ||
        can_udp_parse_u16(slash + 1, strlen(slash + 1), 1u, 65535u, &lp) != 0) {
        return -1;
    }
#endif
    if (p == 0u || lp == 0u || cu_inet_pton(CU_AF_INET, addr, &in) != 1) {
        return -1;
    }
    *peer = in.s_addr;
    *port = htons(p);
    *local_port = htons(lp);
    return 0;
}

int8_t nros_platform_can_open(nros_platform_can_t *can, const char *device, uint8_t want_fd) {
    struct can_udp *s;
    cu_sockaddr_in local;
    uint32_t peer = 0u;
    uint16_t port = 0u;
    uint16_t local_port = 0u;
    int fd;
    (void)device; /* not an alternative target (see the file comment) */
    if (can == NULL) {
        return NROS_PLATFORM_CAN_EINVAL;
    }
    memset(can, 0, sizeof(*can));
    if (can_udp_target(&peer, &port, &local_port) != 0) {
        return NROS_PLATFORM_CAN_ENODEV;
    }
    fd = cu_socket(CU_AF_INET, CU_SOCK_DGRAM, CU_IPPROTO_UDP);
    if (fd < 0) {
        return NROS_PLATFORM_CAN_EIO;
    }
    memset(&local, 0, sizeof(local));
    local.sin_family = CU_AF_INET;
    local.sin_port = local_port;
    local.sin_addr.s_addr = htonl(INADDR_ANY);
    if (cu_bind(fd, (const cu_sockaddr *)&local, (cu_socklen)sizeof(local)) != 0) {
        int err = can_udp_errno();
        (void)cu_close(fd);
        return err == EADDRINUSE ? NROS_PLATFORM_CAN_ENODEV : NROS_PLATFORM_CAN_EIO;
    }
    s = can_udp_state(can);
    s->magic = CAN_UDP_MAGIC;
    s->fd = fd;
    s->fd_active = want_fd ? 1u : 0u;
    s->peer_addr = peer;
    s->peer_port = port;
    return NROS_PLATFORM_CAN_OK;
}

uint8_t nros_platform_can_fd_active(const nros_platform_can_t *can) {
    const struct can_udp *s;
    if (can == NULL) {
        return 0u;
    }
    s = can_udp_cstate(can);
    return s->magic == CAN_UDP_MAGIC ? s->fd_active : 0u;
}

static int8_t can_udp_send_errno(int err) {
    if (err == EAGAIN || err == EWOULDBLOCK || err == ENETUNREACH || err == EHOSTUNREACH ||
        err == ENETDOWN || err == ENOBUFS) {
        return NROS_PLATFORM_CAN_EAGAIN;
    }
    return NROS_PLATFORM_CAN_EIO; /* ECONNREFUSED included: the socket stays open */
}

int8_t nros_platform_can_send(nros_platform_can_t *can, const nros_platform_can_frame_t *frame,
                              uint32_t timeout_us) {
    struct can_udp *s;
    cu_sockaddr_in to;
    uint8_t buf[CAN_UDP_DGRAM_MAX];
    size_t n;
    int8_t rc;
    long sent;
    if (can == NULL) {
        return NROS_PLATFORM_CAN_EINVAL;
    }
    s = can_udp_state(can);
    if (s->magic != CAN_UDP_MAGIC) {
        return NROS_PLATFORM_CAN_ENOTOPEN;
    }
    rc = nros_platform_can_frame_check(frame, s->fd_active);
    if (rc != NROS_PLATFORM_CAN_OK) {
        return rc;
    }
    if ((frame->flags & NROS_PLATFORM_CAN_SEND_WAIT_TX) != 0u) {
        return NROS_PLATFORM_CAN_ENOTSUP; /* UDP reports no completion */
    }
    buf[0] = 'N';
    buf[1] = 'C';
    buf[2] = 1u;
    buf[3] = 0u;
    buf[4] = (uint8_t)(s->tx_seq & 0xFFu);
    buf[5] = (uint8_t)(s->tx_seq >> 8);
    buf[6] = 0u;
    buf[7] = 0u;
    buf[8] = (uint8_t)(frame->id & 0xFFu);
    buf[9] = (uint8_t)((frame->id >> 8) & 0xFFu);
    buf[10] = (uint8_t)((frame->id >> 16) & 0xFFu);
    buf[11] = (uint8_t)((frame->id >> 24) & 0xFFu);
    buf[12] = (uint8_t)(frame->flags & CAN_UDP_WIRE_FLAGS);
    buf[13] = frame->len;
    memcpy(&buf[CAN_UDP_HDR], frame->data, frame->len);
    n = CAN_UDP_HDR + frame->len;

    memset(&to, 0, sizeof(to));
    to.sin_family = CU_AF_INET;
    to.sin_port = s->peer_port;
    to.sin_addr.s_addr = s->peer_addr;

    sent = (long)cu_sendto(s->fd, buf, n, CU_SEND_FLAGS, (const cu_sockaddr *)&to,
                           (cu_socklen)sizeof(to));
    if (sent < 0 && (can_udp_errno() == EAGAIN || can_udp_errno() == EWOULDBLOCK) &&
        timeout_us > 0u) {
        if (can_udp_wait(s->fd, 0, timeout_us) == 1) {
            sent = (long)cu_sendto(s->fd, buf, n, CU_SEND_FLAGS, (const cu_sockaddr *)&to,
                                   (cu_socklen)sizeof(to));
        }
    }
    if (sent < 0) {
        return can_udp_send_errno(can_udp_errno());
    }
    if ((size_t)sent != n) {
        return NROS_PLATFORM_CAN_EIO;
    }
    s->tx_seq++;
    return NROS_PLATFORM_CAN_OK;
}

/* Check one received datagram and fill `frame`; 0 delivered, else a drop. */
static int can_udp_decode(struct can_udp *s, const uint8_t *buf, size_t n,
                          nros_platform_can_frame_t *frame) {
    uint16_t seq;
    uint8_t len;
    if (n < CAN_UDP_HDR || buf[0] != 'N' || buf[1] != 'C') {
        can_udp_drop(s, CAN_UDP_DROP_MALFORMED);
        return -1;
    }
    if (buf[2] != 1u || buf[3] != 0u) {
        can_udp_drop(s, CAN_UDP_DROP_VERSION);
        return -1;
    }
    len = buf[13];
    if (buf[6] != 0u || buf[7] != 0u || n != CAN_UDP_HDR + (size_t)len ||
        (buf[12] & (uint8_t)~CAN_UDP_WIRE_FLAGS) != 0u) {
        can_udp_drop(s, CAN_UDP_DROP_MALFORMED);
        return -1;
    }
    frame->id = (uint32_t)buf[8] | ((uint32_t)buf[9] << 8) | ((uint32_t)buf[10] << 16) |
                ((uint32_t)buf[11] << 24);
    frame->flags = buf[12];
    frame->len = len;
    memcpy(frame->data, &buf[CAN_UDP_HDR], len);
    /* The far bus may carry FD although this handle did not ask for it: the
     * check runs as if FD were active, and an FD frame on a classic handle is
     * still delivered (the application asked for classic sends only). */
    if (nros_platform_can_frame_check(frame, 1u) != NROS_PLATFORM_CAN_OK) {
        can_udp_drop(s, CAN_UDP_DROP_MALFORMED);
        return -1;
    }
    seq = (uint16_t)((uint16_t)buf[4] | ((uint16_t)buf[5] << 8));
    if (s->rx_seen && seq != (uint16_t)(s->rx_seq + 1u)) {
        s->rx_gaps++;
    }
    s->rx_seq = seq;
    s->rx_seen = 1u;
    return 0;
}

int8_t nros_platform_can_recv(nros_platform_can_t *can, nros_platform_can_frame_t *frame,
                              uint32_t timeout_us) {
    struct can_udp *s;
    uint8_t buf[CAN_UDP_DGRAM_MAX + 1u];
    uint64_t deadline;
    if (can == NULL || frame == NULL) {
        return NROS_PLATFORM_CAN_EINVAL;
    }
    s = can_udp_state(can);
    if (s->magic != CAN_UDP_MAGIC) {
        return NROS_PLATFORM_CAN_ENOTOPEN;
    }
    deadline = nros_platform_clock_ns() + (uint64_t)timeout_us * 1000u;
    for (;;) {
        cu_sockaddr_in from;
        cu_socklen flen = (cu_socklen)sizeof(from);
        long got = (long)cu_recvfrom(s->fd, buf, sizeof(buf), CU_DONTWAIT,
                                     (cu_sockaddr *)&from, &flen);
        if (got >= 0) {
            if (from.sin_addr.s_addr != s->peer_addr || from.sin_port != s->peer_port) {
                can_udp_drop(s, CAN_UDP_DROP_SOURCE);
            } else if (can_udp_decode(s, buf, (size_t)got, frame) == 0) {
                return NROS_PLATFORM_CAN_OK;
            }
            continue; /* a drop: keep waiting within the timeout */
        }
        int err = can_udp_errno();
        if (err == ECONNREFUSED) {
            can_udp_drop(s, CAN_UDP_DROP_REFUSED); /* reports a past send */
            continue;
        }
        if (err != EAGAIN && err != EWOULDBLOCK) {
            return NROS_PLATFORM_CAN_EIO;
        }
        uint64_t now = nros_platform_clock_ns();
        if (timeout_us == 0u || now >= deadline) {
            return NROS_PLATFORM_CAN_EAGAIN;
        }
        uint64_t left_us = (deadline - now + 999u) / 1000u;
        int w = can_udp_wait(s->fd, 1, left_us > 0xFFFFFFFFu ? 0xFFFFFFFFu : (uint32_t)left_us);
        if (w < 0) {
            return NROS_PLATFORM_CAN_EIO;
        }
        if (w == 0) {
            return NROS_PLATFORM_CAN_EAGAIN;
        }
    }
}

void nros_platform_can_close(nros_platform_can_t *can) {
    struct can_udp *s;
    if (can == NULL) {
        return;
    }
    s = can_udp_state(can);
    if (s->magic == CAN_UDP_MAGIC) {
        (void)cu_close(s->fd);
    }
    memset(can, 0, sizeof(*can));
}

/* Test and diagnostic hook, not part of the frame-driver ABI: the handle's
 * drop counters by reason (enum order: source, malformed, version, refused)
 * and its receive sequence gaps. Returns -1 on a handle that is not open. */
int nros_can_udp_counters(const nros_platform_can_t *can, uint32_t drops[4], uint32_t *rx_gaps);

int nros_can_udp_counters(const nros_platform_can_t *can, uint32_t drops[4], uint32_t *rx_gaps) {
    const struct can_udp *s;
    unsigned i;
    if (can == NULL) {
        return -1;
    }
    s = can_udp_cstate(can);
    if (s->magic != CAN_UDP_MAGIC) {
        return -1;
    }
    for (i = 0u; i < CAN_UDP_DROP_KINDS; i++) {
        drops[i] = s->drops[i];
    }
    if (rx_gaps != NULL) {
        *rx_gaps = s->rx_gaps;
    }
    return 0;
}
