//! Platform initialization and `run()` entry point for QEMU bare-metal.
//!
//! Uses `nros-smoltcp` for socket management and `lan9118-smoltcp` for
//! Ethernet when the `ethernet` feature is enabled, or `zpico-serial` +
//! `cmsdk-uart` for UART serial when the `serial` feature is enabled, or
//! nothing at all under `no-transport` (an image whose backend has no wire).

#[cfg(not(any(feature = "ethernet", feature = "serial", feature = "no-transport")))]
compile_error!(
    "Enable one transport: `ethernet` or `serial`, or `no-transport` for an image whose RMW has \
     no wire"
);

#[cfg(all(
    feature = "no-transport",
    any(feature = "ethernet", feature = "serial")
))]
compile_error!(
    "`no-transport` builds no link, so it is exclusive with `ethernet` and `serial`: pick one"
);

// Phase 214.E.2 — at-most-one-transport guard. Per CLAUDE.md "Board
// Transport Features": `Config` fields are `#[cfg(feature)]`-gated and
// the runtime locator selects a single transport; enabling both at
// compile time builds redundant smoltcp/UART glue and is a config error.
#[cfg(all(feature = "ethernet", feature = "serial"))]
compile_error!("Pick exactly one transport: `ethernet` and `serial` are mutually exclusive");

#[cfg(any(feature = "ethernet", feature = "serial"))]
use core::mem::MaybeUninit;

use cortex_m_semihosting::hprintln;

#[cfg(any(feature = "ethernet", feature = "serial"))]
use nros_platform_mps2_an385::random;

// `nros_platform_mps2_an385::clock` is referenced via its fully
// qualified path (e.g. `clock::clock_ms()`) at the call sites; no
// `use` import needed.
#[cfg(feature = "ethernet")]
use crate::network;

use crate::config::Config;
#[cfg(feature = "ethernet")]
use crate::exit_failure;

#[cfg(feature = "ethernet")]
use crate::error::{Error, Result};

// ---- Ethernet static storage ----

#[cfg(feature = "ethernet")]
use lan9118_smoltcp::{Config as EthConfig, Lan9118, MPS2_AN385_BASE};
#[cfg(feature = "ethernet")]
use nros_smoltcp::SmoltcpBridge;
#[cfg(feature = "ethernet")]
use smoltcp::iface::{Interface, SocketSet};
#[cfg(feature = "ethernet")]
use smoltcp::phy::Device;
#[cfg(feature = "ethernet")]
use smoltcp::wire::{EthernetAddress, IpAddress, IpCidr, Ipv4Address};

#[cfg(feature = "ethernet")]
static mut ETH_DEVICE: MaybeUninit<Lan9118> = MaybeUninit::uninit();
#[cfg(feature = "ethernet")]
static mut NET_IFACE: MaybeUninit<Interface> = MaybeUninit::uninit();
#[cfg(feature = "ethernet")]
static mut NET_SOCKETS: MaybeUninit<SocketSet<'static>> = MaybeUninit::uninit();

// ---- Serial static storage ----

#[cfg(feature = "serial")]
pub(crate) static mut UART_DEVICE: MaybeUninit<cmsdk_uart::CmsdkUart> = MaybeUninit::uninit();

// ---- PlatformSerial vtable shims (Phase 80.14.4b) ----
//
// Fn-pointer glue so that `nros_platform_mps2_an385::Mps2An385Platform`
// implements `nros_platform_api::PlatformSerial`. Dispatches to the
// same `UART_DEVICE` that `zpico-serial::register_port(0, ...)` uses,
// so the two paths (legacy `SerialPort` and new `PlatformSerial`)
// share state. Single-port; `handle == 0` is the live UART.

/// # Safety
///
/// Called via the `PlatformSerial` C vtable. `_path` is ignored — this
/// board has a single fixed UART so any value (including null) is
/// accepted. Must only be invoked after `init_serial` has registered
/// `UART_DEVICE`.
#[cfg(feature = "serial")]
#[allow(static_mut_refs)]
unsafe fn plat_serial_open(_path: *const u8) -> u8 {
    // Board crate opened the UART during `init_serial`; `open` is a
    // no-op that returns the fixed handle.
    0
}
/// # Safety
///
/// No-op close called via the `PlatformSerial` C vtable. `_h` is
/// ignored; the UART is owned by the board crate for the lifetime of
/// the program so there is nothing to tear down per-session.
#[cfg(feature = "serial")]
unsafe fn plat_serial_close(_h: u8) {
    // No-op: the UART is torn down with the board crate, not per-session.
}
/// # Safety
///
/// Stub that reports "reconfigure unsupported" (`-1`) via the
/// `PlatformSerial` C vtable. Arguments are ignored; no hardware is
/// touched so the caller need not uphold any extra invariant.
#[cfg(feature = "serial")]
unsafe fn plat_serial_configure(_h: u8, _baudrate: u32) -> i8 {
    // Baud rate was set by CmsdkUart::new + enable during init_serial.
    // Runtime reconfiguration not supported for this board.
    -1
}
/// # Safety
///
/// Called via the `PlatformSerial` C vtable. The caller must ensure:
/// * `buf` is non-null and points at `len` writable bytes;
/// * `init_serial` has run so `UART_DEVICE` is initialised;
/// * no other thread is concurrently reading from `UART_DEVICE` (the
///   driver is `!Sync`; this board is single-core / single-task at the
///   RMW transport level).
///
/// Returns `usize::MAX` if `h` is not the live handle (`0`).
#[cfg(feature = "serial")]
#[allow(static_mut_refs)]
unsafe fn plat_serial_read(h: u8, buf: *mut u8, len: usize, _timeout_ms: u32) -> usize {
    if h != 0 {
        return usize::MAX;
    }
    unsafe {
        use zpico_serial::SerialPort;
        let slice = core::slice::from_raw_parts_mut(buf, len);
        UART_DEVICE.assume_init_mut().read(slice)
    }
}
/// # Safety
///
/// Called via the `PlatformSerial` C vtable. The caller must ensure:
/// * `buf` is non-null and points at `len` readable bytes;
/// * `init_serial` has run so `UART_DEVICE` is initialised;
/// * no other thread is concurrently writing to `UART_DEVICE`.
///
/// Returns `usize::MAX` if `h` is not the live handle (`0`).
#[cfg(feature = "serial")]
#[allow(static_mut_refs)]
unsafe fn plat_serial_write(h: u8, buf: *const u8, len: usize) -> usize {
    if h != 0 {
        return usize::MAX;
    }
    unsafe {
        use zpico_serial::SerialPort;
        let slice = core::slice::from_raw_parts(buf, len);
        UART_DEVICE.assume_init_mut().write(slice)
    }
}

// ---- Semihosting helpers ----

/// Get host wall-clock time via ARM semihosting SYS_TIME (0x11).
///
/// Returns seconds since 1970-01-01. On QEMU, this reflects the host's
/// real clock, providing entropy that varies between QEMU runs (unlike
/// the DWT cycle counter which is deterministic in emulation).
#[cfg(all(target_arch = "arm", any(feature = "ethernet", feature = "serial")))]
fn semihosting_time() -> u32 {
    let result: u32;
    unsafe {
        core::arch::asm!(
            "bkpt #0xAB",
            inout("r0") 0x11_u32 => result,
            in("r1") 0_u32,
        );
    }
    result
}

/// Host stand-in so this crate COMPILES off-ARM (issue 0288).
///
/// The `bkpt` block above names ARM registers, so a host build of any package
/// that reaches this crate dies with `invalid register \`r0\``. That is not a
/// theoretical target: the source-metadata probe host-compiles a component to
/// record its callback slots, and a standalone example deps its board crate
/// directly — so the probe could never run for those packages and their
/// executor sizing fell back to the SystemModel's timer-blind lower bound.
///
/// This crate is `exclude`d from the root workspace ("embedded-only, require
/// cross-compilation"), which is why no lane ever caught it: nothing host-builds
/// these except a probe that was reported as unsupported instead.
///
/// It PANICS rather than returning a plausible number. Nothing on the host has
/// any business reading an ARM semihosting clock, and this value seeds entropy —
/// a silent `0` would make GUIDs collide rather than fail.
#[cfg(all(
    not(target_arch = "arm"),
    any(feature = "ethernet", feature = "serial")
))]
fn semihosting_time() -> u32 {
    unreachable!(
        "semihosting_time() is ARM-only; this crate compiles off-ARM solely so \
         host-side tooling (the source-metadata probe) can build the packages \
         that dep it"
    )
}

// ---- Ethernet helpers ----

#[cfg(feature = "ethernet")]
/// Trait for Ethernet devices that can be used with the platform
trait EthernetDevice: Device {
    /// Get the MAC address
    fn mac_address(&self) -> [u8; 6];
}

#[cfg(feature = "ethernet")]
impl EthernetDevice for Lan9118 {
    fn mac_address(&self) -> [u8; 6] {
        Lan9118::mac_address(self)
    }
}

#[cfg(feature = "ethernet")]
/// Helper to create an smoltcp interface from an Ethernet device
fn create_interface<D: EthernetDevice>(eth: &mut D) -> Interface {
    let mac = eth.mac_address();
    let mac_addr = EthernetAddress::from_bytes(&mac);
    let now =
        smoltcp::time::Instant::from_millis(nros_platform_mps2_an385::clock::clock_ms() as i64);
    let iface_config = smoltcp::iface::Config::new(mac_addr.into());
    Interface::new(iface_config, eth, now)
}

#[cfg(feature = "ethernet")]
/// Helper to create a socket set with pre-allocated storage
///
/// # Safety
///
/// Must be called at most once during board init. `nros_smoltcp::get_socket_storage`
/// returns an aliasable `&'static mut` slice; a second call would alias
/// the same backing storage.
unsafe fn create_socket_set() -> SocketSet<'static> {
    let storage = unsafe { nros_smoltcp::get_socket_storage() };
    SocketSet::new(&mut storage[..])
}

#[cfg(feature = "ethernet")]
/// Create LAN9118 Ethernet driver for QEMU MPS2-AN385
fn create_ethernet(mac: [u8; 6]) -> Result<Lan9118> {
    let config = EthConfig {
        base_addr: MPS2_AN385_BASE,
        mac_addr: mac,
    };

    let mut eth = unsafe { Lan9118::new(config).map_err(|_| Error::EthernetInit)? };
    eth.init().map_err(|_| Error::EthernetInit)?;

    Ok(eth)
}

#[cfg(feature = "ethernet")]
/// Initialize network stack (IP, gateway, smoltcp bridge, sockets)
fn init_network<D: EthernetDevice + 'static>(
    eth: &mut D,
    iface: &mut Interface,
    sockets: &mut SocketSet<'static>,
    config: &Config,
) -> Result<()> {
    // Configure IP address
    let ip_addr = Ipv4Address::new(config.ip[0], config.ip[1], config.ip[2], config.ip[3]);
    iface.update_ip_addrs(|addrs| {
        addrs
            .push(IpCidr::new(IpAddress::Ipv4(ip_addr), config.prefix))
            .ok();
    });

    // Set default gateway (skip if 0.0.0.0, which indicates link-local mode)
    if config.gateway != [0, 0, 0, 0] {
        let gw = Ipv4Address::new(
            config.gateway[0],
            config.gateway[1],
            config.gateway[2],
            config.gateway[3],
        );
        iface
            .routes_mut()
            .add_default_ipv4_route(gw)
            .map_err(|_| Error::Route)?;
    }

    // Initialize the transport crate's bridge
    SmoltcpBridge::init().expect("SmoltcpBridge::init double-call");

    // Seed ephemeral port counter to avoid TCP 4-tuple collisions.
    // Without this, smoltcp always starts at port 49152, and a stale
    // FIN-WAIT-1 socket in the host kernel from a previous QEMU run
    // blocks the new SYN on the same (src_ip:49152 → dst_ip:7447) tuple.
    //
    // QEMU's DWT cycle counter is deterministic (TCG replays the same
    // instruction count every run), so we use the host's wall clock via
    // ARM semihosting SYS_TIME for real entropy that varies between runs.
    let host_time = semihosting_time() as u16;
    let ip_byte = config.ip[3] as u16;
    nros_smoltcp::seed_ephemeral_port(host_time.wrapping_add(ip_byte.wrapping_mul(251)));

    // Seed RNG with IP to avoid zenoh ID collisions
    let ip_seed = u32::from_be_bytes(config.ip);
    random::seed(ip_seed);

    // Create and register TCP + UDP sockets via transport crate
    unsafe {
        nros_smoltcp::create_and_register_sockets(sockets);
        nros_smoltcp::create_and_register_udp_sockets(sockets);
    }

    // Store global state for poll callback
    unsafe {
        network::set_network_state(
            iface as *mut Interface,
            sockets as *mut SocketSet<'static>,
            eth as *mut D as *mut (),
        );

        nros_smoltcp::set_poll_callback(network::smoltcp_network_poll);

        // Register the network poll as the sleep callback so busy-wait
        // sleep polls the network stack to avoid missing packets.
        nros_platform_mps2_an385::sleep::set_poll_callback(network::smoltcp_network_poll);
    }

    // issue 2022 — the transport's wait loops sleep instead of spinning. An
    // RTIC image installs it once interrupts are live (`on_interrupts_live`).
    #[cfg(not(feature = "rtic"))]
    crate::tickless::install();

    Ok(())
}

/// issue 2022 — whether the driver holds a frame smoltcp has not taken yet
/// (`Lan9118::receive` keeps one back while the TX FIFO is full). The tickless
/// idle must not sleep on it, and an empty RX FIFO does not rule it out.
#[cfg(feature = "ethernet")]
#[allow(static_mut_refs)]
pub(crate) fn eth_rx_buffered() -> bool {
    // SAFETY: written once by `init_ethernet` before `tickless::install`, and
    // read here from the wait loop's own context, where no `&mut` to it is
    // live (the poll that borrows it has returned).
    unsafe { ETH_DEVICE.assume_init_ref().rx_buffered() }
}

// ---- Init functions ----

/// Initialize Ethernet transport.
#[cfg(feature = "ethernet")]
#[allow(static_mut_refs)]
fn init_ethernet(config: &Config) {
    hprintln!("Initializing LAN9118 Ethernet...");
    let eth = match create_ethernet(config.mac) {
        Ok(e) => e,
        Err(e) => {
            hprintln!("Error creating Ethernet: {:?}", e);
            exit_failure();
        }
    };

    // Move into static storage so pointers remain valid
    unsafe { ETH_DEVICE.write(eth) };
    let eth = unsafe { ETH_DEVICE.assume_init_mut() };

    hprintln!(
        "  MAC: {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        config.mac[0],
        config.mac[1],
        config.mac[2],
        config.mac[3],
        config.mac[4],
        config.mac[5]
    );

    // Create smoltcp interface and socket set
    hprintln!("");
    hprintln!("Creating network interface...");
    let iface = create_interface(eth);
    unsafe { NET_IFACE.write(iface) };
    let sockets = unsafe { create_socket_set() };
    unsafe { NET_SOCKETS.write(sockets) };

    hprintln!(
        "  IP: {}.{}.{}.{}",
        config.ip[0],
        config.ip[1],
        config.ip[2],
        config.ip[3]
    );

    // Initialize network stack
    let eth = unsafe { ETH_DEVICE.assume_init_mut() };
    let iface = unsafe { NET_IFACE.assume_init_mut() };
    let sockets = unsafe { NET_SOCKETS.assume_init_mut() };

    if let Err(e) = init_network(eth, iface, sockets, config) {
        hprintln!("Error initializing network: {:?}", e);
        exit_failure();
    }

    hprintln!("Ethernet ready.");
}

/// Phase 132 — UART0 TX-empty interrupt handler.
///
/// Wired by `cmsdk-uart`'s IRQ-driven write path. Forwards to the
/// driver-side ISR helper that clears the pending INTSTATUS_TX bit
/// and masks CTRL_TX_INT_EN. The writer in `CmsdkUart::write`
/// `wfi`s between bytes, wakes here, then re-enables the interrupt
/// for the next byte. Vector slot per `mps2-an385-pac` matches the
/// CMSDK_CM3 IRQ map: `UARTTX0` = NVIC line 1.
#[cfg(feature = "serial")]
use mps2_an385_pac::interrupt;

#[cfg(feature = "serial")]
#[interrupt]
fn UARTTX0() {
    cmsdk_uart::handle_tx_irq(cmsdk_uart::UART0_BASE);
}

/// Initialize serial (UART) transport.
#[cfg(feature = "serial")]
#[allow(static_mut_refs)]
fn init_serial(config: &Config) {
    hprintln!("Initializing CMSDK UART serial...");
    hprintln!("  Base: 0x{:08x}", config.uart_base);
    hprintln!("  Baud: {}", config.baudrate);

    let mut uart = cmsdk_uart::CmsdkUart::new(config.uart_base);
    uart.enable();

    // Phase 132 — UARTTX0 NVIC unmask deferred. The structural
    // pieces (ISR symbol + PAC dep) stay so a future revision can
    // re-enable the IRQ wiring once the wfi-loop timing puzzle in
    // `CmsdkUart::write` is resolved. Today the polled spin path
    // in the driver doesn't need the IRQ at all; leaving the line
    // masked avoids the standalone-qemu hang observed before
    // `Executor::open` even reached the first UART write.

    // Move into static storage
    unsafe {
        UART_DEVICE.write(uart);
        zpico_serial::register_port(0, UART_DEVICE.assume_init_mut());

        // Also register the PlatformSerial vtable so future RMWs can
        // use `<Mps2An385Platform as PlatformSerial>::*(handle, ...)`
        // without going through zpico-serial's `SerialPort` path.
        nros_platform_mps2_an385::serial::register_serial_vtable(
            nros_platform_mps2_an385::serial::SerialVTable {
                open: plat_serial_open,
                close: plat_serial_close,
                configure: plat_serial_configure,
                read: plat_serial_read,
                write: plat_serial_write,
            },
        );
    }

    // Seed RNG with host wall-clock time via semihosting to generate unique
    // zenoh IDs. QEMU's virtual clock (-icount shift=auto) starts at 0 for
    // each instance, so hardware timers are deterministic. Semihosting
    // SYS_TIME returns the host's real UNIX timestamp which varies between
    // QEMU runs started at different times.
    let host_time = semihosting_time();
    random::seed(host_time);

    // phase-521 W5 — the serial waits sleep on UART0's RX interrupt and a
    // one-shot instead of polling. The handler is UARTRX0, so only UART0 has
    // the wake; another UART keeps the polled waits, and says so.
    #[cfg(not(feature = "rtic"))]
    if config.uart_base == cmsdk_uart::UART0_BASE {
        crate::tickless::install();
    } else {
        hprintln!("  No RX wake on this UART: serial waits poll");
    }

    hprintln!("Serial ready.");
}

/// Initialize all MPS2-AN385 hardware and the transport stack.
///
/// Sets up the DWT cycle counter and initializes the selected transport
/// (Ethernet and/or serial depending on enabled features). After calling
/// this, you can create an `Executor` and start using nano-ros.
///
/// This is automatically called by [`run()`]. Call it directly only
/// when using an alternative execution model (e.g., RTIC) that needs
/// hardware initialized before returning control to the framework.
///
/// # Panics
///
/// Panics if hardware initialization fails (Ethernet, network stack).
/// Must be called exactly once before any nros operations.
pub fn init_hardware(config: &Config) {
    // phase-553 W7 (issue 2494) — guard the main stack first, before anything
    // deepens it.
    crate::stack_guard::install();

    // Initialize CMSDK Timer0 as the monotonic clock source.
    // This must happen before any clock reads (including smoltcp interface
    // creation which reads the clock). On QEMU, pair with
    // `-icount shift=auto` to keep virtual time aligned with wall-clock
    // time. See book-internals/src/testing/qemu-icount.md.
    nros_platform_mps2_an385::clock::init_hardware_timer();

    // Register the monotonic clock with the shared busy-wait sleep loop
    // in `nros-baremetal-common`. Without this, `sleep_ms` silently
    // no-ops and any zenoh-pico / zpico path that relies on it (including
    // the poll callback invoked from sleep) never runs.
    nros_platform_mps2_an385::sleep::init_clock();

    // Enable DWT cycle counter for timing measurements
    nros_platform_mps2_an385::timing::CycleCounter::enable();

    hprintln!("");
    hprintln!("========================================");
    hprintln!("  nros QEMU Platform");
    hprintln!("========================================");
    hprintln!("");

    #[cfg(feature = "ethernet")]
    init_ethernet(config);

    #[cfg(feature = "serial")]
    init_serial(config);

    // GitHub #7695 -- nothing to bring up: every endpoint is in this image,
    // so the link's half of `config` has no reader.
    #[cfg(feature = "no-transport")]
    {
        let _ = config;
        hprintln!("No transport: every endpoint is in this image.");
    }

    hprintln!("");
}

/// No-session boot wrapper for bare-metal fixtures that manage their OWN
/// executor (e.g. the no-alloc `Executor::open_in` `large-msg-baremetal` bench,
/// which cannot use the `alloc` `Executor::open` that the `board-entry`
/// `BoardEntry::run` path performs). `init_hardware(&config)` → the
/// `FnOnce(&Config)` closure → `exit_*`, with NO board-level session. Lives here
/// in `node.rs` (always compiled), NOT behind the `board-entry` feature, so the
/// no-umbrella bench can reach it. The new-family replacement for the retired
/// legacy `run(Config, closure)` (which routed through
/// `nros_board_common::run` + the ~~`board_init`~~ traits).
pub fn run_bare<F, E: core::fmt::Debug>(config: Config, f: F) -> !
where
    F: FnOnce(&Config) -> core::result::Result<(), E>,
{
    // issue 0708 — publish the nros_log sink list at the boot funnel; a
    // LIBRARY record is dropped until one exists. This crate's other two
    // funnels (entry.rs, rtic.rs) had it and this one did not, which is why
    // the gate is per-FUNNEL: any per-crate check passes a crate like this.
    nros_platform_cffi::log::init_default();
    init_hardware(&config);
    match f(&config) {
        Ok(()) => {
            hprintln!("nros: application complete");
            crate::exit_success()
        }
        Err(e) => {
            hprintln!("nros: application error: {:?}", e);
            crate::exit_failure()
        }
    }
}

/// Board ZST for trait dispatch.
///
/// The legacy `impl nros_board_common::{BoardInit, BoardPrint, BoardExit}`
/// here + the free `run` that consumed them are RETIRED. The live entries are
/// `<Mps2An385 as nros_platform::board::BoardEntry>::run` (full app + session,
/// `entry.rs`, `board-entry` feature) and the no-session [`run_bare`] above.
pub struct Mps2An385;
