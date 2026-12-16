# Zephyr patch upstreaming (Phase 205.B)

**Purpose.** Track the nano-ros Zephyr patches that are *generic Zephyr fixes*
(not nano-ros-specific) and stage everything a maintainer needs to open the
upstream PRs. As each lands upstream + ships in a tested Zephyr line, drop it
from `zephyr/patches.yml` + the `scripts/zephyr/*-patch.sh` equivalent and
narrow the tested-version matrix (less drift risk for the 205.A starter
template).

**This doc does not open PRs** — that is human follow-up (Zephyr CLA, a fork on
`zephyrproject-rtos/zephyr`). It packages the diffs, clean commit messages,
repro, and the post-merge cleanup so the PR is a copy-paste-and-rebase.

> Patches carry inline `/* nano-ros: … Phase 180.A … */` markers so we can find
> them in a workspace. **Strip those markers** when preparing the upstream
> branch — upstream wants a generic comment (or none). The commit messages below
> are already nano-ros-free.

## Status

| Patch (in-tree) | Files | Upstreamable | Upstream PR |
|---|---|---|---|
| `nsos-recvmsg` | `drivers/net/nsos_sockets.c` | **yes** | _not opened_ |
| `native-sim-ipproto-ip` (guest) | `drivers/net/nsos_socket.h`, `drivers/net/nsos_sockets.c` | **yes** | _not opened_ |
| `nsos-adapt-ipproto-ip` (host) | `drivers/net/nsos_adapt.c` | **yes** | _not opened_ |
| `nsos-getsockname` | `drivers/net/nsos_sockets.c` (+ adapt) | **yes (candidate)** | _not opened_ |
| `nsos-getifaddrs` | NSOS getifaddrs path | **yes (candidate)** | _not opened_ |
| `nsos-mcjoin-mreq` | `drivers/net/nsos_sockets.c` | **yes (candidate)** | _not opened_ |
| `pthread-mutex-unlock` | POSIX `k_mutex` | **no** (downstream-only) | n/a |
| `cargo-features` / `rust-cargo-extra-args` / per-arch rust target | `modules/lang/rust/**` | **yes** (zephyr-lang-rust) | _not opened_ |
| cyclonedds-on-Zephyr (threads, log-flush, sockwaitset, udp-rcvbuf, mcjoin) | cyclonedds fork | **yes** (eclipse-cyclonedds) | baked in fork pin |
| `sentinel-log-panic` (3.7 + 4.4) | `subsys/logging/log_core.c`, `lib/os/mpsc_pbuf.c`, `include/zephyr/sys/mpsc_pbuf.h`, `kernel/thread.c` | **yes** | _held: needs the user's OK_ |

Each in-tree patch exists in two forms that must stay in sync: a `.patch`
(`zephyr/patches/<name>-4.4.patch`, `west patch`, Zephyr 4.x) and an
anchor-based script (`scripts/zephyr/<name>-patch.sh` / `*-4.4.sh`, also covers
3.7 LTS which has no `west patch`). Upstreaming removes the *need* for both.

---

## PR 1 — NSOS: implement `recvmsg()`

**Target:** `zephyrproject-rtos/zephyr` → `drivers/net/nsos_sockets.c`.
**Source diff:** `zephyr/patches/nsos-recvmsg-4.4.patch` (script:
`scripts/zephyr/nsos-recvmsg-patch.sh` 3.7 / `-4.4.sh` 4.4).

**Commit message:**
```
drivers: net: nsos: implement recvmsg()

The Native Simulator Offloaded Sockets (NSOS) driver leaves nsos_recvmsg()
an ENOTSUP stub. Datagram users that read via recvmsg() (one iovec +
msg_name — the common UDP receive shape) therefore get a hard failure on
every receive and busy-spin the receive thread.

Implement the single-iovec form by delegating to nsos_recvfrom(), reusing
its poll/block handling and host<->guest sockaddr translation. Multi-iovec
recvmsg() remains unsupported (returns ENOTSUP) — no NSOS user needs it yet.

Signed-off-by: <your name> <your email>
```

**Repro / test (before):** any native_sim app doing UDP `recvmsg()` logs
`UDP recvmsg sock N: ret 0 retcode -1` and spins. **After:** receives succeed.
nano-ros's `just zephyr` cyclonedds native_sim e2e exercise this path
(`test_zephyr_*_cyclonedds_pubsub_e2e`).

---

## PR 2 — NSOS: IPv4 multicast `setsockopt`/`getsockopt` (guest + host)

Open as **one PR** — the guest marshalling and the host forwarder are useless
apart.

**Target:** `drivers/net/nsos_socket.h` + `drivers/net/nsos_sockets.c` (guest)
and `drivers/net/nsos_adapt.c` (host).
**Source diffs:** `zephyr/patches/native-sim-ipproto-ip-4.4.patch` +
`zephyr/patches/nsos-adapt-ipproto-ip-4.4.patch` (scripts:
`scripts/zephyr/native-sim-ipproto-ip-patch{,-4.4}.sh` +
`scripts/zephyr/nsos-adapt-ipproto-ip-patch-4.4.sh`; on 3.7 the host arm is
part of `native-sim-ipproto-ip-patch.sh`).

**Commit message:**
```
drivers: net: nsos: support IPv4 multicast socket options

NSOS forwards socket options to the host kernel through the midplane, but
has no IPPROTO_IP arm, so guest setsockopt(IP_ADD_MEMBERSHIP) /
IP_MULTICAST_{IF,TTL,LOOP} return EOPNOTSUPP. A native_sim app can never
join an IPv4 multicast group host-side, so multicast receive is
dead-on-arrival (e.g. RTPS/SPDP discovery).

Add the NSOS_MID_IP_* option constants + struct nsos_mid_ip_mreq
(nsos_socket.h), a NET_IPPROTO_IP case in the guest
nsos_setsockopt/getsockopt that marshals the options into the midplane
(nsos_sockets.c), and the matching NSOS_MID_IPPROTO_IP forwarder in the
host nsos_adapt_setsockopt/getsockopt that unmarshals and calls the real
host setsockopt(IPPROTO_IP, …) (nsos_adapt.c). The membership arm reads the
two leading struct in_addr so one path covers both ip_mreq (8 B) and
ip_mreqn (12 B).

Signed-off-by: <your name> <your email>
```

**Repro / test:** before, a native_sim listener never joins `239.255.0.1` and
receives no multicast; after, multicast join reaches the host kernel and frames
arrive. Covered by nano-ros native_sim cyclonedds discovery e2e.

---

## Candidate NSOS PRs (3.7-line scripts, same rationale)

`nsos-getsockname`, `nsos-getifaddrs`, `nsos-mcjoin-mreq`
(`scripts/zephyr/nsos-*-patch.sh`) are the same class of generic NSOS gap
(unimplemented `getsockname`, `getifaddrs`, dual-`mreq` multicast join). They are
not yet in `patches.yml` (4.x added some natively / they were only needed on the
3.7 line). Before upstreaming, re-check each against current Zephyr `main` — some
may already be fixed upstream; drop those, file PRs for the rest with a commit
message in the same shape as PR 1/2.

## zephyr-lang-rust

`scripts/zephyr/cargo-features-patch.sh`, `rust-cargo-extra-args-patch.sh`, and
the per-arch target registration (`cortex-a9`/`cortex-r`/`aarch64-rust-patch.sh`)
patch `modules/lang/rust`. Pursue upstream in
`zephyrproject-rtos/zephyr-lang-rust` so the rust examples need no in-tree patch
— this also removes the lang-rust-shape-drift the Phase 202.5 version-tolerant
patch papers over. Upstream-paced; track here as PRs open.

## Logging: a stack-sentinel fault under deferred logging (GitHub #6829)

`scripts/zephyr/sentinel-log-panic-patch.sh` (both lines), and for `west patch`
on 4.4 `zephyr/patches/zephyr-123031-fatal-dump-alone-4.4.patch` followed by
`zephyr/patches/sentinel-log-panic-4.4.patch`.

**Upstream already fixed part of it.** Zephyr commit `96347c5274`
(zephyrproject-rtos/zephyr#123031, merged 2026-11-18, "logging, kernel: print
the fatal error dump alone on SMP") lets only the panicking context consume
messages during the flush, finishes a message another CPU is printing first,
and parks the other CPUs by IPI before the halt. We carry it as a backport
(`zephyr/patches/zephyr-123031-fatal-dump-alone-<line>.patch`, code unchanged,
hunks re-anchored on 3.7 and 4.4) in place of our own rows 3 and 4. Drop it on
a Zephyr that contains that commit. It runs from `k_sys_fatal_error_handler`,
after the arch fault dump has been logged, so it does not reach the hang
itself: that spins first, in the fault dump's own log calls.

**The bug.** On an SMP image with deferred logging, a stack overflow caught
by `CONFIG_STACK_SENTINEL` hangs with nothing on the console. The sentinel is
checked in `do_swap` with `_sched_spinlock` held, and the fatal report logs;
any log call that wakes the log thread (`k_sem_give`) takes that lock again on
the same CPU. On Cortex-A the sentinel is the only overflow detector
(`ARM64_STACK_PROTECTION` depends on `ARM_MPU`, 3.7 and 4.4). Reproduced on
`qemu_cortex_a53/smp`, Zephyr 3.7.2; each change below came from gdb on a hung
boot, and the earlier changes alone left the report cut short or empty in
some runs.

The patch is several independent changes. On a Zephyr bump, check each one
against the new tree: drop a row only when upstream has fixed what its reason
names, and re-run the deferred sentinel cell
(`tests/stack_overflow_guard.rs`) before dropping any.

| # | File | Change | Why it is needed |
|---|---|---|---|
| 1 | `log_core.c` | Every `k_sem_give(&log_process_thread_sem)` becomes `z_log_wake_thread()`, which gives nothing in panic mode. | In panic mode each message is processed where it is logged; a wake takes the scheduler lock the panicking CPU may hold. |
| 2 | `log_core.c` | `z_impl_log_panic` sets `panic_mode` before its early `z_log_init`. | That init enables the backend, and `z_log_notify_backend_enabled` wakes the log thread. |
| 3 | — | Replaced by the upstream backport. (Was: drain the queue in panic mode.) | With no other consumer during the flush, no backlog is left. |
| 4 | — | Replaced by the upstream backport. (Was: a busy flag and a bounded wait between the log thread and the panic.) | Upstream's owner tracking does the same, and parks the other CPUs too. |
| 5 | `log_core.c` | `z_log_notify_backend_enabled` sets `backend_attached` before the first wake, not after. | A panic during the log thread's own start-up (its wake waiting on the lock) read `backend_attached` false, and `log_process` printed nothing at all. |
| 6 | `mpsc_pbuf.h`, `mpsc_pbuf.c` | New flag `MPSC_PBUF_NO_WAKE` (`BIT(4)`): a buffer with it gives no semaphore on free or claim. `log_panic` sets it on the log buffer. | The flush frees each printed message, and that free woke writers blocked on a full buffer, under the same lock. |
| 7 | `thread.c` | `z_check_stack_sentinel` calls `log_panic()` before `z_except_reason(K_ERR_STACK_CHK_FAIL)`. | The queue is flushed by polling, and the fatal report prints as it is logged. |

After a sentinel trip logging stays in panic mode, as after any `LOG_PANIC`.
Measured on `qemu_cortex_a53/smp`, Zephyr 3.7.2, 40 s per boot:

| Patch set | Report printed |
|---|---|
| none (main's set) | 0 of 20; every console empty |
| upstream backport alone | 0 of 20; every console empty |
| upstream backport + rows 1, 2, 5, 6, 7 (what ships) | 60 of 60, and the two a53 cells 5 of 5 |

4.4 is compile-checked (`qemu_x86_64` SMP), not booted.

Upstream: rows 1, 2, 5, 6 and 7 are generic, and a candidate for one PR on
top of `96347c5274`. Held until the user agrees to the report.

## cyclonedds-on-Zephyr

The five cyclonedds patches (threads, log-flush, sockwaitset, udp-rcvbuf,
mcjoin) are baked into the nano-ros cyclonedds fork pin
(`third-party/dds/cyclonedds`), not `west patch`-delivered. Upstream them to
`eclipse-cyclonedds/cyclonedds`; once released, bump the fork pin to a tag that
includes them and drop the local commits.

---

## Post-merge cleanup (per patch, once upstream + in a tested Zephyr release)

1. Confirm the fix is in the Zephyr (or lang-rust / cyclonedds) release the
   tested pin uses (`west.yml` 3.7.0 LTS / `west-4.4.yml` 4.4.0 — see
   `book-internals/src/platform/zephyr-version-support.md`).
2. Remove the `patches.yml` entry **and** the matching `scripts/zephyr/*-patch.sh`
   (both the 3.7 + 4.4 variants). Keep them as long as *any* supported line still
   needs them — drop per-line only.
3. Drop the patch invocation from `scripts/zephyr/patches/<line>.sh`.
4. Update this table + `book-internals/src/platform/zephyr-version-support.md`'s patch note,
   and narrow the 205.A template's tested-version matrix.
