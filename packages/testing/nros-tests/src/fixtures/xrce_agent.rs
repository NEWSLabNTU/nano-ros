//! XrceAgent fixture for managing the Micro-XRCE-DDS-Agent process
//!
//! Provides automatic startup and cleanup of the XRCE-DDS Agent.

use crate::{TestError, TestResult, process::kill_process_group};
use std::{
    process::{Child, Stdio},
    time::Duration,
};

/// Managed XRCE-DDS Agent process.
///
/// Automatically starts the Agent on creation and kills it on drop.
/// Uses configurable UDP ports for parallel test execution.
///
/// # Example
///
/// ```ignore
/// use nros_tests::fixtures::XrceAgent;
///
/// let agent = XrceAgent::start_unique().unwrap();
/// println!("Agent at: {}", agent.addr());
/// // Agent is automatically stopped when dropped
/// ```
pub struct XrceAgent {
    handle: Child,
    port: u16,
    /// Issue 0470 — held for the agent's lifetime so no other fixture can be
    /// handed this port. `None` when the caller named the port itself
    /// (`start(port)`), which is a deliberate choice the caller owns.
    _lease: Option<crate::port_lease::PortLease>,
    /// Issue 2416 — where the agent's stdout and stderr go, and whether the
    /// file outlives the fixture. Reported on every drop (#6195).
    log: Option<AgentLog>,
}

/// The agent's own output. Issue 2416: a session or participant create that
/// the agent never answered failed with the CLIENT's side only, because the
/// agent wrote to `/dev/null`. It is always captured now, printed when the
/// test that owns the agent panics, and removed after a clean run unless the
/// caller asked for fixture logs.
struct AgentLog {
    path: std::path::PathBuf,
    keep: bool,
}

/// How many of the agent's last lines a failing test prints.
const AGENT_LOG_TAIL_LINES: usize = 40;

impl AgentLog {
    /// The last [`AGENT_LOG_TAIL_LINES`] lines of `text`, each prefixed so they
    /// read as the agent's and not the test's.
    fn tail(text: &str) -> String {
        let lines: Vec<&str> = text.lines().collect();
        if lines.is_empty() {
            return "  [xrce-agent] (no output)".to_string();
        }
        lines[lines.len().saturating_sub(AGENT_LOG_TAIL_LINES)..]
            .iter()
            .map(|l| format!("  [xrce-agent] {l}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Open the agent's log: `kept_name` in the unified fixture-log dir when
    /// `keep`, else a per-process temp file that [`AgentLog::finish`] removes.
    /// Returns the log and the stdout/stderr handles for the agent's command.
    fn open(keep: bool, kept_name: &str, temp_name: &str) -> std::io::Result<(Self, Stdio, Stdio)> {
        let path = if keep {
            crate::fixtures::fixture_log_path(kept_name)
        } else {
            std::env::temp_dir().join(format!("nros-{temp_name}-{}.log", std::process::id()))
        };
        let file = std::fs::File::create(&path)
            .map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
        let out = file.try_clone()?;
        Ok((Self { path, keep }, Stdio::from(out), Stdio::from(file)))
    }

    /// Called from a fixture's drop, BEFORE the kill. Prints the agent's pid,
    /// whether it was still running, and its last lines; the temp log is
    /// removed afterwards. `what` names the agent (and what it was bound to).
    ///
    /// #6195 -- printed on EVERY drop, not only a panicking one. 35 tests
    /// drop their agent and THEN assert, so a failing test's drop is not
    /// panicking yet, and the report was skipped and the log deleted unread:
    /// the QemuBaremetal red of run 48504847876 left nothing to say why the
    /// Agent refused its DataWriters. nextest shows a test's stderr only when
    /// it fails, so a passing test pays a few captured lines.
    fn finish(&self, handle: &mut Child, what: &str) {
        // Issue 2416 — whether the agent was still there, read BEFORE the
        // kill. The SDK agent is built without its logger, so its output is
        // usually empty; alive-or-exited and the pid are the facts that tell
        // an agent that never answered from one that was gone, or a stale one
        // from this test's own.
        let state = match handle.try_wait() {
            Ok(None) => "still running at the end of the test".to_string(),
            Ok(Some(status)) => format!("had EXITED before the end of the test ({status})"),
            Err(e) => format!("state unknown ({e})"),
        };
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        eprintln!(
            "{what} (pid {}): {state}; its last output ({}):\n{}",
            handle.id(),
            self.path.display(),
            AgentLog::tail(&text)
        );
    }

    /// Remove the log unless it was asked to be kept. After the kill.
    fn cleanup(&self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl XrceAgent {
    /// Start a new XRCE-DDS Agent on the specified UDP port.
    ///
    /// # Arguments
    /// * `port` - UDP port to listen on
    ///
    /// The port is CALLER-NAMED, usually an image's baked agent port, so every
    /// test running that image asks for the same one. Issue 2420: this took no
    /// lease, while a router on a baked port does (issue 2125), so two such
    /// tests started two agents on one UDP port and their clients could reach
    /// either one, issue 0470's cross-talk. It now waits for the port's lease,
    /// as the router does, and holds it for the agent's lifetime.
    pub fn start(port: u16) -> TestResult<Self> {
        let lease = crate::port_lease::wait_for_port(
            crate::port_lease::Transport::Udp,
            port,
            crate::port_lease::NAMED_PORT_WAIT,
        )
        .map_err(|e| TestError::ProcessFailed(format!("XRCE agent port {port}: {e}")))?;
        let mut agent = Self::start_inner(port).map_err(StartError::into_test_error)?;
        agent._lease = lease;
        Ok(agent)
    }

    fn start_inner(port: u16) -> Result<Self, StartError> {
        // Issue 0741 — say WHICH agent this run used, once, before it matters.
        // Two can be installed at a time and the resolution order picks one
        // silently; the failure mode it produces (a 15-byte reader history for
        // a 28-byte reply) names neither the agent nor its Fast-DDS, so the
        // provenance has been reconstructed by hand on every host that hit it.
        // `eprintln!` rather than `nros_log`: this must reach a test log the
        // reader already has (nextest captures stderr and prints it on
        // failure), and the sibling fixture diagnostics in this crate print the
        // same way. A `nros_log` record needs an initialised logger that a bare
        // test binary does not have, so it went nowhere when tried.
        let (binary, provenance) = xrce_agent_binary_with_provenance();
        eprintln!(
            "xrce agent: {} — {}",
            binary.display(),
            provenance.describe()
        );

        let mut cmd = agent_command(&binary);
        // Phase 160.H.1.2 — `-v6` enables Agent verbose logging
        // (`UXR_VERBOSE_LEVEL_TRACE`) when `NROS_XRCE_AGENT_VERBOSE` is set,
        // capturing every inbound/outbound message at the Agent.
        let mut agent_args: Vec<String> = vec!["udp4".into(), "-p".into(), port.to_string()];
        let verbose = std::env::var_os("NROS_XRCE_AGENT_VERBOSE").is_some();
        if verbose {
            agent_args.push("-v6".into());
            // Issue 0741 — `-v6` is inert unless the agent was BUILT with its
            // logger profile on, and `scripts/xrce-agent/build.sh` defaults it
            // OFF because tracing is not free. Say so HERE, at the moment the
            // flag is used, because the failure mode is an EMPTY log, which
            // reads as "the agent had nothing to say" rather than "this binary
            // cannot say anything". That misreading cost 0741 its only
            // non-root instrument for weeks.
            eprintln!(
                "[xrce-agent] -v6 requested. If the log is EMPTY, this agent was \
                 built without its logger profile: rebuild with \
                 `NROS_XRCE_AGENT_LOGGER=1 just xrce setup` (the stamp records \
                 the choice, so it will actually rebuild)."
            );
        }
        cmd.args(&agent_args);
        // Opt-in log capture into the unified dir (test-logs/fixtures/) — enabled
        // by NROS_XRCE_AGENT_VERBOSE or NROS_TEST_LOGS. Default: null sink, so a
        // normal run leaves no xrce-agent-*.log behind (was: always written to
        // the repo root).
        // Issue 2416 — always captured: into the unified dir (kept) when
        // NROS_XRCE_AGENT_VERBOSE or NROS_TEST_LOGS asks for it, else into a
        // temp file that the drop reports (#6195: always) and then removes.
        let keep = verbose || crate::fixtures::fixture_logs_enabled();
        let (log, out, err) = AgentLog::open(
            keep,
            &format!("xrce-agent-{port}"),
            &format!("xrce-agent-{port}"),
        )
        .map_err(|e| StartError::Other(TestError::ProcessFailed(format!("XRCE agent log {e}"))))?;
        cmd.stdout(out).stderr(err);
        #[cfg(unix)]
        crate::process::set_new_process_group(&mut cmd);
        let handle = cmd.spawn().map_err(|e| {
            StartError::Other(TestError::ProcessFailed(format!(
                "Failed to start XRCE Agent ({}): {}",
                binary.display(),
                e
            )))
        })?;

        let mut agent = Self {
            handle,
            port,
            _lease: None,
            log: Some(log),
        };
        agent.wait_until_listening(Duration::from_secs(15))?;
        Ok(agent)
    }

    /// Block until the agent actually holds `self.port`, or fail saying why.
    ///
    /// Issue 0869. This used to be `sleep(500ms)` with the comment "the Agent
    /// starts quickly" — which is true on an idle host and a guess on a loaded
    /// one. When the guess is wrong nothing reports it: the client sends its
    /// session-open to a port nobody is listening on, gets no reply, and the
    /// test fails much later as a missing RESULT. The C++ action client used
    /// to print that as `Goal was rejected by server`, so a fixture timing bug
    /// arrived dressed as a server decision — issue 0868 fixed the client (it
    /// now names the missing response), but the probe below is still what
    /// stops the failure from happening at all.
    ///
    /// The probe is a bind attempt, which works because the port LEASE is a
    /// lockfile and never holds the socket (issue 0470): while the agent owns
    /// the port a second UDP bind fails, and before it does one succeeds. So
    /// "bind failed" is exactly "the agent is listening", with no sleep and no
    /// dependency on how loaded the host is.
    ///
    /// A dead agent is reported as a dead agent rather than waited out — that
    /// is the case the old sleep turned into a 15-second silence followed by an
    /// unrelated assertion.
    ///
    /// Issue 1932 — "bind failed" means "SOMEONE holds the port", and the lease
    /// above only makes our own fixtures exclusive. Every other socket in a
    /// full sweep (each XRCE client's, for one) takes an ephemeral port from the
    /// same range without asking it, so one can land on a leased port between
    /// the lease and the agent's bind. The agent then dies on
    /// `Error while starting IPvX agent!`, this probe read the stranger's socket
    /// as the agent's and reported ready, and the client's session open went to
    /// the stranger: an `rmw_ret error` 3 s later, which is the signature 1932
    /// recorded. Measured with a stranger socket on the port: probe "ready",
    /// agent dead within 1.5 s. So the holder is now CHECKED on Linux — the
    /// port's socket inode must be one of the agent's own fds — and a port a
    /// stranger holds is [`StartError::PortTaken`], which `start_unique`
    /// answers with a fresh lease.
    fn wait_until_listening(&mut self, timeout: Duration) -> Result<(), StartError> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match self.handle.try_wait() {
                Ok(Some(status)) => {
                    let held = udp_port_held_by(None, self.port) == Some(true);
                    let why = if held {
                        " — another process holds that port"
                    } else {
                        ""
                    };
                    let msg = format!(
                        "XRCE Agent exited before binding udp4 port {} ({status}){why}",
                        self.port
                    );
                    return Err(if held {
                        StartError::PortTaken(msg)
                    } else {
                        StartError::Other(TestError::ProcessFailed(msg))
                    });
                }
                Ok(None) => {}
                Err(e) => {
                    return Err(StartError::Other(TestError::ProcessFailed(format!(
                        "could not poll the XRCE Agent on port {}: {e}",
                        self.port
                    ))));
                }
            }
            if std::net::UdpSocket::bind(("127.0.0.1", self.port)).is_err() {
                match udp_port_held_by(Some(self.handle.id()), self.port) {
                    // The agent's own socket, or no /proc to ask: ready.
                    Some(true) | None => return Ok(()),
                    Some(false) => {
                        return Err(StartError::PortTaken(format!(
                            "udp4 port {} is held by another process, not the XRCE Agent \
                             (pid {}) — a client socket took the leased port before the \
                             agent bound it (issue 1932)",
                            self.port,
                            self.handle.id()
                        )));
                    }
                }
            }
            if std::time::Instant::now() >= deadline {
                return Err(StartError::Other(TestError::ProcessFailed(format!(
                    "XRCE Agent did not bind udp4 port {} within {:?} — it is running but not \
                     listening, so every client on this port would time out",
                    self.port, timeout
                ))));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Start an agent on an OS-assigned ephemeral port (parallel-safe).
    ///
    /// Issue 0470 — the port is LEASED, not merely suggested. The previous
    /// implementation bound port 0, read the number and closed the socket, so
    /// the port was free again before the agent bound it and the kernel handed
    /// the same number to a concurrent caller (measured: 87 collisions in 2400
    /// allocations across 12 processes). Two agents on one port put a
    /// neighbour's samples into this test's subscription, which surfaced as a
    /// payload-integrity failure rather than as a port conflict.
    ///
    /// Issue 1932 — a leased port that a non-fixture socket took first is
    /// answered with a FRESH lease, a bounded number of times, rather than
    /// handed to the test as an agent that is not there.
    pub fn start_unique() -> TestResult<Self> {
        const ATTEMPTS: usize = 5;
        let mut last = String::new();
        for _ in 0..ATTEMPTS {
            let lease =
                crate::port_lease::lease_port(crate::port_lease::Transport::Udp).map_err(|e| {
                    TestError::ProcessFailed(format!("Failed to lease UDP port: {}", e))
                })?;
            match Self::start_inner(lease.port()) {
                Ok(mut agent) => {
                    agent._lease = Some(lease);
                    return Ok(agent);
                }
                Err(StartError::PortTaken(msg)) => {
                    eprintln!("xrce agent: {msg}; leasing another port");
                    last = msg;
                }
                Err(StartError::Other(e)) => return Err(e),
            }
        }
        Err(TestError::ProcessFailed(format!(
            "no leased udp port stayed free long enough for the XRCE Agent to bind it \
             ({ATTEMPTS} attempts); last: {last}"
        )))
    }

    /// Get the address string for connecting to this agent (e.g., "127.0.0.1:2019").
    pub fn addr(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// Get the UDP port number.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Check if the agent is still running.
    pub fn is_running(&mut self) -> bool {
        matches!(self.handle.try_wait(), Ok(None))
    }

    /// Everything the agent has written to stdout and stderr so far. Empty
    /// when it wrote nothing; the SDK agent is built without its logger, so
    /// only what it prints itself (a dropped oversized sample, issue 2978)
    /// shows up here.
    pub fn output(&self) -> String {
        self.log
            .as_ref()
            .and_then(|l| std::fs::read_to_string(&l.path).ok())
            .unwrap_or_default()
    }

    /// Issue 3071 — `None` while the agent runs, else how it ended.
    pub fn exit_state(&mut self) -> Option<String> {
        match self.handle.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => Some(format!("had exited ({status})")),
            Err(e) => Some(format!("state unknown ({e})")),
        }
    }

    /// Issue 3071 — kill the agent and keep its port lease, so a client
    /// pointed at it meets a DEAD Agent rather than a stranger that took the
    /// port. The negative control of [`wait_for_xrce_client_ready`].
    pub fn kill_keeping_port(&mut self) {
        kill_process_group(&mut self.handle);
        let _ = self.handle.wait();
    }
}

/// Issue 3071 (B63) — how long an XRCE client image may go without ANY
/// session outcome before [`wait_for_xrce_client_ready`] calls it stalled.
///
/// This is a watchdog, not a readiness budget. The wait ends on the client's
/// own edges: its readiness marker (printed after its session and entities
/// exist), its session-open failure report (`XRCE session open: ...`, issue
/// 1932) and its exit. The client bounds those itself, at
/// `XRCE_SESSION_CREATION_RETRIES` (3) x 1000 ms for the session and 1000 ms
/// per entity, so a client that reaches the session open always reports well
/// inside this. Only one that never got there (a process start or an
/// `nros run` that the host has not scheduled) reaches it, and the report
/// says so. A fixed 8 s readiness budget killed a listener under tier-1 load
/// with nothing printed at all, so nothing said which stage it was in.
pub const XRCE_CLIENT_OUTCOME_WATCHDOG: Duration = Duration::from_secs(45);

/// Issue 3071 (B63) — wait until the XRCE client `client` prints `marker`,
/// ending on the client's own session outcome rather than a fixed budget.
///
/// On failure the error names the stage, so a no-show is attributable:
/// - the Agent `agent` is dead: no session can open, and the wait says so at
///   once instead of waiting out the client's retries;
/// - the client exited: with its own `XRCE session open` report when it gave
///   one, or without any;
/// - nothing at all within [`XRCE_CLIENT_OUTCOME_WATCHDOG`]: it stalled before
///   its session open.
///
/// Every failure carries the Agent's state and output and the client's whole
/// output, stdout and stderr together.
pub fn wait_for_xrce_client_ready(
    client: &mut crate::process::ManagedProcess,
    agent: &mut XrceAgent,
    marker: &str,
) -> TestResult<String> {
    wait_for_xrce_client_ready_within(client, agent, marker, XRCE_CLIENT_OUTCOME_WATCHDOG)
}

/// [`wait_for_xrce_client_ready`] with the watchdog named: for the negative
/// control, and for nothing else.
pub fn wait_for_xrce_client_ready_within(
    client: &mut crate::process::ManagedProcess,
    agent: &mut XrceAgent,
    marker: &str,
    watchdog: Duration,
) -> TestResult<String> {
    // One slice is short, so a dead Agent or an exited client is seen quickly.
    // The output is kept ACROSS slices, so a marker whose line was split
    // between two of them still matches.
    const SLICE: Duration = Duration::from_millis(500);
    let start = std::time::Instant::now();
    let mut seen = String::new();
    loop {
        seen.push_str(&client.collect_until(marker, SLICE));
        if seen.contains(marker) {
            return Ok(seen);
        }
        let why = if let Some(state) = agent.exit_state() {
            format!(
                "the XRCE Agent on udp port {} {state} before the client reported a session, \
                 so no session could open",
                agent.port()
            )
        } else if !client.is_running() {
            let status = match client.handle_mut().try_wait() {
                Ok(Some(s)) => s.to_string(),
                _ => "status unknown".to_string(),
            };
            if seen.contains("XRCE session open") {
                format!(
                    "its XRCE session open failed and it exited ({status}); its own report is below"
                )
            } else {
                format!("it exited ({status}) without a readiness marker or an XRCE session report")
            }
        } else if start.elapsed() >= watchdog {
            format!(
                "it reported no XRCE session outcome within {watchdog:?}: no readiness marker, \
                 no session-open failure, no exit. Its own session budget (3 attempts x \
                 1000 ms, then 1000 ms per entity) ends far inside that, so it stalled before \
                 its session open (process start or `nros run` not yet scheduled) or inside it"
            )
        } else {
            continue;
        };
        let agent_state = agent
            .exit_state()
            .unwrap_or_else(|| "still running".to_string());
        return Err(TestError::ProcessFailed(format!(
            "{} never printed `{marker}`: {why}.\n\
             XRCE Agent on udp port {}: {agent_state}; its output:\n{}\n\
             {}'s output (stdout and stderr):\n{}",
            client.name(),
            agent.port(),
            AgentLog::tail(&agent.output()),
            client.name(),
            if seen.is_empty() {
                "  (no output)"
            } else {
                seen.as_str()
            },
        )));
    }
}

/// Why an agent did not come up — split so `start_unique` can tell a port a
/// stranger took (retry with another) from everything else (report it).
#[derive(Debug)]
enum StartError {
    /// Issue 1932 — another process holds the port the agent was given.
    PortTaken(String),
    Other(TestError),
}

impl StartError {
    fn into_test_error(self) -> TestError {
        match self {
            StartError::PortTaken(msg) => TestError::ProcessFailed(msg),
            StartError::Other(e) => e,
        }
    }
}

/// Is UDP `port` bound, and by `pid`? `Some(true)`: bound, and by `pid` (or by
/// anyone, when `pid` is `None`). `Some(false)`: bound, by someone else — or
/// not bound at all when `pid` is `None`. `None`: no `/proc` to ask.
///
/// Reads the socket inodes bound to `port` from `/proc/net/udp{,6}` and looks
/// for one of them among `/proc/<pid>/fd`. Linux-only; elsewhere the caller
/// keeps the bind probe's answer.
fn udp_port_held_by(pid: Option<u32>, port: u16) -> Option<bool> {
    let mut inodes = Vec::new();
    let mut read_any = false;
    for table in ["/proc/net/udp", "/proc/net/udp6"] {
        let Ok(text) = std::fs::read_to_string(table) else {
            continue;
        };
        read_any = true;
        for line in text.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            // sl local_address rem_address st tx_queue:rx_queue tr:tm->when
            // retrnsmt uid timeout inode
            let (Some(local), Some(inode)) = (cols.get(1), cols.get(9)) else {
                continue;
            };
            let Some((_, hex_port)) = local.rsplit_once(':') else {
                continue;
            };
            if u16::from_str_radix(hex_port, 16) == Ok(port) {
                inodes.push(format!("socket:[{inode}]"));
            }
        }
    }
    if !read_any {
        return None;
    }
    let Some(pid) = pid else {
        return Some(!inodes.is_empty());
    };
    let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        // The agent is gone (or its fds are unreadable): it holds nothing.
        return Some(false);
    };
    let owned = fds.flatten().any(|fd| {
        std::fs::read_link(fd.path())
            .ok()
            .and_then(|l| l.to_str().map(|s| inodes.iter().any(|i| i == s)))
            .unwrap_or(false)
    });
    Some(owned)
}

#[cfg(test)]
mod readiness_tests {
    use super::*;

    /// The probe must TIME OUT on a live process that never binds the port —
    /// the case the old `sleep(500ms)` could not distinguish from success.
    ///
    /// A stand-in child (`sleep`) stands for an agent that is running and not
    /// listening. Without a negative control this fix is a claim: the probe
    /// returning `Ok` proves nothing unless it can also return `Err`.
    #[test]
    fn a_process_that_never_binds_times_out() {
        // Lease FIRST (issue 2132): the lease can take seconds on a loaded
        // host, and a stand-in spawned before it can exit during the wait,
        // which turns this never-bound case into the exited case. Leased, so
        // no concurrent fixture can bind the port under us and make this pass
        // for the wrong reason.
        let lease = crate::port_lease::lease_port(crate::port_lease::Transport::Udp)
            .expect("lease a udp port");
        let mut cmd = std::process::Command::new("sleep");
        // Its own process group, so the Drop below reaps it immediately instead
        // of waiting the child out — a 30-second unit test was the first
        // version of this.
        #[cfg(unix)]
        crate::process::set_new_process_group(&mut cmd);
        let handle = cmd
            .arg("5")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the stand-in child");
        // Nothing slow may sit between the spawn and the probe: the stand-in
        // lives 5 s and the probe gives up after 300 ms.
        let mut agent = XrceAgent {
            handle,
            port: lease.port(),
            _lease: Some(lease),
            log: None,
        };

        let err = agent
            .wait_until_listening(Duration::from_millis(300))
            .expect_err("a process that never binds must not report ready");
        let _ = agent.handle.kill();
        let msg = format!("{err:?}");
        assert!(
            msg.contains("did not bind"),
            "the timeout must say the port was never bound, got: {msg}"
        );
    }

    /// Issue 1932 — a port a STRANGER holds is not a listening agent. The old
    /// probe returned `Ok` here (bind failed, so "listening"); measured with the
    /// real agent, which dies on `Error while starting IPvX agent!` while the
    /// probe reports ready.
    #[test]
    fn a_port_held_by_a_stranger_is_not_the_agent_listening() {
        let stranger = std::net::UdpSocket::bind(("0.0.0.0", 0)).expect("bind the stranger");
        let port = stranger.local_addr().unwrap().port();
        let mut cmd = std::process::Command::new("sleep");
        #[cfg(unix)]
        crate::process::set_new_process_group(&mut cmd);
        let handle = cmd
            .arg("5")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the stand-in child");
        let mut agent = XrceAgent {
            handle,
            port,
            _lease: None,
            log: None,
        };
        let err = agent
            .wait_until_listening(Duration::from_secs(2))
            .expect_err("a stranger's socket must not read as the agent listening");
        let _ = agent.handle.kill();
        assert!(
            matches!(err, StartError::PortTaken(_)),
            "a stranger on the port must be PortTaken (retryable), got: {err:?}"
        );
        drop(stranger);
    }

    /// And it must NOTICE a dead agent rather than waiting out the timeout.
    #[test]
    fn a_child_that_exited_is_reported_as_exited() {
        let handle = std::process::Command::new("true")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn a child that exits immediately");
        let lease = crate::port_lease::lease_port(crate::port_lease::Transport::Udp)
            .expect("lease a udp port");
        let mut agent = XrceAgent {
            handle,
            port: lease.port(),
            _lease: Some(lease),
            log: None,
        };
        // Let it actually exit, so this tests the exited branch and not the
        // still-running one.
        let _ = agent.handle.wait();

        let err = agent
            .wait_until_listening(Duration::from_secs(5))
            .expect_err("an exited agent must be an error");
        let msg = format!("{err:?}");
        assert!(
            msg.contains("exited before binding"),
            "a dead agent must be named as dead, got: {msg}"
        );
    }
}

impl Drop for XrceAgent {
    fn drop(&mut self) {
        // The agent's side of a failure, beside the test's (issue 2416).
        if let Some(log) = &self.log {
            log.finish(
                &mut self.handle,
                &format!("xrce agent on udp port {}", self.port),
            );
        }
        kill_process_group(&mut self.handle);
        if let Some(log) = &self.log {
            log.cleanup();
        }
    }
}

/// Which agent got resolved, and whether it is paired with the sourced ROS.
///
/// Issue 0741. Two agents can be installed at once and the resolution order
/// below silently prefers one: `build/xrce-agent/` (built by `just xrce setup`
/// against the sourced ROS's own Fast-DDS — "zero skew") over the `nros setup`
/// store, whose SDK pin BUNDLES its own Fast-DDS and loads it through a
/// relocatable launcher. Measured on one host: the store agent bundles Fast-DDS
/// **2.14.6** while the ROS peer on the same machine is **2.6.11** — a
/// Jazzy-era library registering the DDS type a Humble reader sizes itself
/// from.
///
/// Whether that skew is fatal is exactly what issue 0741 is still deciding: it
/// is fatal on one host and harmless on three others, and both agents pass here.
/// What is NOT in doubt is that a run should SAY which one it used. Five axes
/// were compared by hand across hosts before the libraries themselves were
/// reached, and every one of those comparisons started by asking someone to
/// work out which agent their machine had picked.
///
/// Same shape as issue 0774 one component over: a resolver that finds A binary
/// is not a resolver that found the RIGHT one, and the failure surfaces layers
/// away (there, a SEGV; here, a 15-byte history on a 28-byte reply).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XrceAgentProvenance {
    /// `build/xrce-agent/` — built against the sourced ROS, no Fast-DDS skew.
    RosPaired,
    /// The `nros setup` SDK store — bundles its own Fast-DDS.
    SdkStore,
    /// Bare `MicroXRCEAgent` from `PATH`; provenance unknown.
    SystemPath,
}

impl XrceAgentProvenance {
    /// One line, safe to print on every run.
    pub fn describe(self) -> &'static str {
        match self {
            Self::RosPaired => "built against the sourced ROS (no Fast-DDS skew)",
            Self::SdkStore => {
                "the `nros setup` SDK pin, which BUNDLES its own Fast-DDS (a version skew against the ROS peer is possible — issue 0741)"
            }
            Self::SystemPath => "found on PATH; its Fast-DDS pairing is unknown",
        }
    }
}

/// [`xrce_agent_binary_path`], plus WHERE it came from.
pub fn xrce_agent_binary_with_provenance() -> (std::path::PathBuf, XrceAgentProvenance) {
    let local = crate::build_dir(crate::kind::XRCE_AGENT, &[]).join("MicroXRCEAgent");
    if local.exists() {
        // issue 0741 — the PATH does not decide the provenance, the CONTENT
        // does. `scripts/xrce-agent/build.sh` publishes to this one path two
        // different ways: a real ROS-paired build, OR an 85-byte forwarding
        // wrapper (`#!/bin/sh\nexec "<store>/MicroXRCEAgent" "$@"`) around the
        // SDK store agent, which BUNDLES its own Fast-DDS. Classifying by path
        // alone reported the wrapper as "no Fast-DDS skew" while running the
        // very skew it claims to exclude — and 0741's central measurement
        // ("ROS-paired 8/8, SDK store 8/8, so skew alone is not the cause")
        // compared two arms that may have been the same binary.
        if let Some(target) = forwarding_wrapper_target(&local) {
            return (target, XrceAgentProvenance::SdkStore);
        }
        return (local, XrceAgentProvenance::RosPaired);
    }
    if let Some(store) = crate::nros_store_bin("xrce-agent", "MicroXRCEAgent") {
        return (store, XrceAgentProvenance::SdkStore);
    }
    (
        std::path::PathBuf::from("MicroXRCEAgent"),
        XrceAgentProvenance::SystemPath,
    )
}

/// If `path` is the `/bin/sh` forwarding wrapper `build.sh` writes for a store
/// agent, return what it execs. `None` for a real binary.
///
/// Deliberately narrow: it matches the exact two-line shape that script emits,
/// so an unrelated executable shell script is not silently reinterpreted.
fn forwarding_wrapper_target(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let text = std::fs::read_to_string(path).ok()?;
    if !text.starts_with("#!/bin/sh") {
        return None;
    }
    let exec_line = text.lines().find(|l| l.trim_start().starts_with("exec "))?;
    let start = exec_line.find('"')? + 1;
    let end = exec_line[start..].find('"')? + start;
    Some(std::path::PathBuf::from(&exec_line[start..end]))
}

/// Get the path to the XRCE Agent binary.
///
/// Checks for a locally-built agent at `build/xrce-agent/MicroXRCEAgent`
/// first, then the `nros setup` store (`xrce-agent` tool), then falls back to
/// `MicroXRCEAgent` on the system PATH.
///
/// Derived from [`xrce_agent_binary_with_provenance`] so the two orders cannot
/// drift — the resolution rule has one spelling.
pub fn xrce_agent_binary_path() -> std::path::PathBuf {
    // phase-334 W2.b step 2 — the Rust mirror of `nros_build_dir`; the shell
    // half moved in the same commit.
    xrce_agent_binary_with_provenance().0
}

/// Check that the XRCE Agent is present AND runs (local build, store, or PATH).
///
/// Through [`crate::probe_ran`], not `.status().is_ok()`: that is true for any
/// binary that SPAWNS, so an Agent that exists and dies on launch passed this
/// probe, went past the caller's precondition guard, and turned an environment gap into a
/// real failure (live-peer run 34497290149). `--help` exits 1 on a healthy
/// Agent, which is why the helper is not `.success()`.
pub fn is_xrce_agent_available() -> bool {
    crate::probe_ran(
        std::process::Command::new(xrce_agent_binary_path())
            .arg("--help")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
}

/// Fail the test (`unmet!`) if the XRCE Agent is not available.
///
/// The Agent serves `xrce` coordinates only, so a lane holding none deselects
/// the test BEFORE the probe (issue 2548): scope first, then the probe.
pub fn require_xrce_agent() {
    crate::fixtures::lane::require_rmw_in_lane("xrce", "the XRCE Agent");
    if !is_xrce_agent_available() {
        crate::unmet!("XRCE Agent not found (run `just xrce setup`)");
    }
}

/// rstest fixture for XRCE Agent on default port 2019.
#[rstest::fixture]
pub fn xrce_agent() -> XrceAgent {
    XrceAgent::start(2019).expect("Failed to start XRCE Agent")
}

/// rstest fixture for XRCE Agent on an OS-assigned ephemeral port (parallel-safe).
#[rstest::fixture]
pub fn xrce_agent_unique() -> XrceAgent {
    XrceAgent::start_unique().expect("Failed to start XRCE Agent")
}

// ============================================================================
// XRCE Serial Agent (multiserial mode via socat PTY pairs)
// ============================================================================

/// Managed XRCE-DDS Agent in serial/multiserial mode over socat PTY pairs.
///
/// Creates N socat PTY pairs and starts the Agent on the agent-side PTYs.
/// Test binaries connect to the client-side PTYs via `client_pty_path()`.
///
/// For single-client tests, use `start(1)`. For multi-client tests (e.g.,
/// talker + listener), use `start(2)` with `multiserial` mode.
///
/// # Example
///
/// ```ignore
/// use nros_tests::fixtures::XrceSerialAgent;
///
/// // Single client
/// let agent = XrceSerialAgent::start(1).unwrap();
/// println!("Client PTY: {}", agent.client_pty_path(0));
///
/// // Two clients (talker + listener)
/// let agent = XrceSerialAgent::start(2).unwrap();
/// println!("Listener PTY: {}", agent.client_pty_path(0));
/// println!("Talker PTY: {}", agent.client_pty_path(1));
/// ```
pub struct XrceSerialAgent {
    socat_handles: Vec<Child>,
    /// Each bridge's transfer log (`socat -x`), one per PTY pair (#7814).
    bridge_logs: Vec<AgentLog>,
    agent_handle: Child,
    log: AgentLog,
    client_ptys: Vec<String>,
    /// The devices the agent was started on, for its drop report (#6195).
    agent_ptys: Vec<String>,
    _tmp_dir: tempfile::TempDir,
}

impl XrceSerialAgent {
    /// Start socat PTY pairs and an XRCE Agent in serial/multiserial mode.
    ///
    /// `num_ports` determines how many PTY pairs to create:
    /// - 1: uses `serial -D <pty>` mode
    /// - 2+: uses `multiserial -D "<pty1> <pty2> ..."` mode
    pub fn start(num_ports: usize) -> TestResult<Self> {
        assert!(num_ports >= 1, "need at least 1 port");

        let tmp_dir = tempfile::tempdir()
            .map_err(|e| TestError::ProcessFailed(format!("Failed to create temp dir: {}", e)))?;

        let mut socat_handles = Vec::new();
        let mut bridge_logs = Vec::new();
        let mut agent_ptys = Vec::new();
        let mut client_ptys = Vec::new();

        // Start socat instances to create PTY pairs
        for i in 0..num_ports {
            let agent_pty = tmp_dir.path().join(format!("agent{i}.pty"));
            let client_pty = tmp_dir.path().join(format!("client{i}.pty"));

            let socat_args = format!(
                "pty,raw,echo=0,link={},b115200 pty,raw,echo=0,link={},b115200",
                agent_pty.display(),
                client_pty.display(),
            );
            // #7814 -- `-x` writes a timestamped header for every transfer to
            // stderr, so a failing test can say how long the Agent took to
            // answer each request. The SDK Agent is built without its logger,
            // so the bridge is the only place that timing can be read.
            let (bridge_log, _, bridge_err) = AgentLog::open(
                crate::fixtures::fixture_logs_enabled(),
                &format!("xrce-serial-bridge{i}"),
                &format!("xrce-serial-bridge{i}"),
            )
            .map_err(|e| TestError::ProcessFailed(format!("socat bridge {i} log {e}")))?;
            bridge_logs.push(bridge_log);
            let mut socat_cmd = std::process::Command::new("socat");
            socat_cmd
                .arg("-x")
                .args(socat_args.split_whitespace())
                .stdout(Stdio::null())
                .stderr(bridge_err);
            #[cfg(unix)]
            crate::process::set_new_process_group(&mut socat_cmd);
            let handle = socat_cmd
                .spawn()
                .map_err(|e| TestError::ProcessFailed(format!("Failed to start socat {i}: {e}")))?;
            socat_handles.push(handle);
            agent_ptys.push(agent_pty);
            client_ptys.push(client_pty);
        }

        // GitHub #7539 -- each bridge is ready once its links exist and socat
        // holds both masters; no settle sleep after that.
        let mut bridge_err = None;
        for (i, handle) in socat_handles.iter_mut().enumerate() {
            if let Err(e) = crate::pty_ready::wait_until_bridge_ready(
                handle,
                &[agent_ptys[i].as_path(), client_ptys[i].as_path()],
                Duration::from_secs(5),
            ) {
                bridge_err = Some(e);
                break;
            }
        }
        if let Some(e) = bridge_err {
            for handle in &mut socat_handles {
                kill_process_group(handle);
            }
            for log in &bridge_logs {
                log.cleanup();
            }
            return Err(e);
        }

        // Start MicroXRCEAgent
        let binary = xrce_agent_binary_path();
        let mut agent_cmd = agent_command(&binary);
        let verbose = std::env::var_os("NROS_XRCE_AGENT_VERBOSE").is_some();
        if num_ports == 1 {
            // Single port: serial mode
            agent_cmd.args([
                "serial",
                "-D",
                agent_ptys[0].to_str().unwrap(),
                "-b",
                "115200",
            ]);
        } else {
            // Multiple ports: multiserial mode with space-separated device list
            let devs: String = agent_ptys
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join(" ");
            agent_cmd.args(["multiserial", "-D", &devs, "-b", "115200"]);
        }
        if verbose {
            agent_cmd.arg("-v6");
        }
        // Issue 2416 — always captured, as for the UDP agent: kept when
        // asked, else a temp file the drop reports (#6195: always) and removes.
        let (log, out, err) = AgentLog::open(
            verbose || crate::fixtures::fixture_logs_enabled(),
            "xrce-agent-serial",
            "xrce-agent-serial",
        )
        .map_err(|e| TestError::ProcessFailed(format!("xrce-agent serial log {e}")))?;
        agent_cmd.stdout(out).stderr(err);
        #[cfg(unix)]
        crate::process::set_new_process_group(&mut agent_cmd);
        let agent_handle = agent_cmd.spawn().map_err(|e| {
            TestError::ProcessFailed(format!(
                "Failed to start XRCE Agent serial ({}): {e}",
                binary.display(),
            ))
        })?;

        let client_pty_strings: Vec<String> = client_ptys
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();

        // Built before the readiness wait, so a failed wait drops it and the
        // drop stops every process this call started.
        let mut agent = Self {
            socat_handles,
            bridge_logs,
            agent_handle,
            log,
            client_ptys: client_pty_strings,
            agent_ptys: agent_ptys
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            _tmp_dir: tmp_dir,
        };
        // GitHub #7539 -- ready once the Agent holds every agent-side PTY. It
        // used to be a 500 ms sleep, and on a loaded host the board's first
        // requests went to a port nobody had open: each ran into its own
        // timeout, and the test failed a minute later as "never published".
        let ptys: Vec<&std::path::Path> = agent_ptys.iter().map(|p| p.as_path()).collect();
        crate::pty_ready::wait_until_holds(
            &mut agent.agent_handle,
            &ptys,
            "MicroXRCEAgent",
            Duration::from_secs(10),
        )?;
        Ok(agent)
    }

    /// Whether the bridges and the Agent are alive and which PTYs each holds,
    /// for a failing test's message.
    pub fn diagnose(&mut self) -> String {
        let agent_ptys: Vec<std::path::PathBuf> = self
            .agent_ptys
            .iter()
            .map(std::path::PathBuf::from)
            .collect();
        let client_ptys: Vec<std::path::PathBuf> = self
            .client_ptys
            .iter()
            .map(std::path::PathBuf::from)
            .collect();
        let mut lines = Vec::new();
        // A bridge holds the masters, not the slaves, so it is described by
        // liveness and the masters it holds.
        for (i, socat) in self.socat_handles.iter_mut().enumerate() {
            lines.push(crate::pty_ready::describe(
                socat,
                &[],
                &format!(
                    "socat bridge {i} ({} <-> {})",
                    agent_ptys[i].display(),
                    client_ptys[i].display()
                ),
            ));
        }
        let ptys: Vec<&std::path::Path> = agent_ptys.iter().map(|p| p.as_path()).collect();
        lines.push(crate::pty_ready::describe(
            &mut self.agent_handle,
            &ptys,
            "MicroXRCEAgent",
        ));
        for (i, log) in self.bridge_logs.iter().enumerate() {
            let text = std::fs::read_to_string(&log.path).unwrap_or_default();
            lines.push(format!(
                "socat bridge {i} transfers ({}):\n{}",
                log.path.display(),
                link_summary(&text)
            ));
        }
        lines.join("\n")
    }

    /// Get the PTY path for client connection at index `i`.
    pub fn client_pty_path(&self, i: usize) -> &str {
        &self.client_ptys[i]
    }

    /// Check if the agent is still running.
    pub fn is_running(&mut self) -> bool {
        matches!(self.agent_handle.try_wait(), Ok(None))
    }
}

impl Drop for XrceSerialAgent {
    fn drop(&mut self) {
        let what = format!("xrce serial agent on {}", self.agent_ptys.join(" "));
        self.log.finish(&mut self.agent_handle, &what);
        kill_process_group(&mut self.agent_handle);
        self.log.cleanup();
        for handle in &mut self.socat_handles {
            kill_process_group(handle);
        }
        for log in &self.bridge_logs {
            log.cleanup();
        }
    }
}

/// How many of a bridge's last transfers a failing test prints.
const LINK_TAIL_TRANSFERS: usize = 60;

/// One transfer header `socat -x` wrote: `> 2026/12/26 01:33:17.239292  length=2 from=0 to=1`.
/// `>` is left to right, and the left address is the Agent's PTY.
struct Transfer<'a> {
    to_client: bool,
    /// Seconds since midnight, from the header's clock.
    at: f64,
    clock: &'a str,
    len: usize,
}

fn parse_transfer(line: &str) -> Option<Transfer<'_>> {
    let (dir, rest) = line.split_at_checked(2)?;
    let to_client = match dir {
        "> " => true,
        "< " => false,
        _ => return None,
    };
    let mut words = rest.split_whitespace();
    let _date = words.next()?;
    let clock = words.next()?;
    let len = words.next()?.strip_prefix("length=")?.parse().ok()?;
    let mut hms = clock.split(':');
    let h: f64 = hms.next()?.parse().ok()?;
    let m: f64 = hms.next()?.parse().ok()?;
    let sec: f64 = hms.next()?.parse().ok()?;
    Some(Transfer {
        to_client,
        at: h * 3600.0 + m * 60.0 + sec,
        clock,
        len,
    })
}

/// #7814 -- what crossed one serial bridge, for a failing test: the byte
/// totals each way, the longest the Agent left a request of the board's
/// unanswered, and the last [`LINK_TAIL_TRANSFERS`] transfers with times.
/// The Agent's own answer time is the gap from a board-to-Agent transfer to
/// the next Agent-to-board one.
fn link_summary(text: &str) -> String {
    let transfers: Vec<Transfer<'_>> = text.lines().filter_map(parse_transfer).collect();
    if transfers.is_empty() {
        return "  [link] (nothing crossed the bridge)".to_string();
    }
    let (mut to_agent, mut to_client) = (0usize, 0usize);
    let mut waiting_since: Option<&Transfer<'_>> = None;
    let mut longest: Option<(f64, &str)> = None;
    for t in &transfers {
        if t.to_client {
            to_client += t.len;
            if let Some(asked) = waiting_since.take() {
                let gap = t.at - asked.at;
                if longest.is_none_or(|(g, _)| gap > g) {
                    longest = Some((gap, asked.clock));
                }
            }
        } else {
            to_agent += t.len;
            waiting_since.get_or_insert(t);
        }
    }
    let mut out = vec![format!(
        "  [link] {} transfers; board->agent {to_agent} B, agent->board {to_client} B",
        transfers.len()
    )];
    match longest {
        Some((gap, clock)) => out.push(format!(
            "  [link] longest Agent answer: {:.3} s, to the request at {clock}",
            gap
        )),
        None => out.push("  [link] the Agent never answered the board".to_string()),
    }
    if let Some(asked) = waiting_since {
        out.push(format!(
            "  [link] a request at {} was still unanswered at the end",
            asked.clock
        ));
    }
    for t in &transfers[transfers.len().saturating_sub(LINK_TAIL_TRANSFERS)..] {
        let dir = if t.to_client {
            "agent->board"
        } else {
            "board->agent"
        };
        out.push(format!("  [link] {} {dir} {} B", t.clock, t.len));
    }
    out.join("\n")
}

/// The ONE way a fixture builds an XRCE Agent's `Command`: the binary, with
/// the loopback Fast-DDS profile applied.
///
/// Issue 1009 — the Agent is the half `ROS_LOCALHOST_ONLY` cannot reach. It is
/// a bare Fast-DDS application, not a ROS process, so it ignores that variable;
/// isolating only the ROS peer left the two unable to discover each other at
/// all (0 of 15, empty client output). The profile file reaches it because it
/// is plain Fast-DDS configuration.
///
/// #6195 — and EVERY Agent, not only the UDP one. The serial Agent was built
/// with a bare `Command::new`, so it ran Fast-DDS's builtin transports,
/// shared memory among them, in a CI container's 64 MiB `/dev/shm` shared with
/// every other DDS process the lane had started (and killed). It refused its
/// client's DataWriters only inside the full QemuBaremetal lane, and passed
/// solo. The profile's `useBuiltinTransports=false` takes SHM out.
pub fn agent_command(binary: &std::path::Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(binary);
    crate::dds_isolation::apply_fastdds_profile(&mut cmd);
    cmd
}

/// Check if `socat` is available on the system PATH.
///
/// Same flaw as the Agent probe had, fixed through the same helper
/// ([`crate::probe_ran`]).
pub fn is_socat_available() -> bool {
    crate::probe_ran(
        std::process::Command::new("socat")
            .arg("-V")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
}

/// Fail the test (`unmet!`) if socat is not available.
pub fn require_socat() {
    if !is_socat_available() {
        crate::unmet!("socat not found (run `sudo apt install socat`)");
    }
}

/// rstest fixture for XRCE Serial Agent with a single PTY pair.
#[rstest::fixture]
pub fn xrce_serial_agent() -> XrceSerialAgent {
    XrceSerialAgent::start(1).expect("Failed to start XRCE Serial Agent")
}

#[cfg(test)]
mod tests {
    /// #6195 — every Agent a fixture starts carries the loopback Fast-DDS
    /// profile (no builtin transports, so no shared memory), and no fixture
    /// builds an Agent `Command` any other way.
    #[test]
    fn every_agent_command_carries_the_loopback_profile() {
        let cmd = super::agent_command(std::path::Path::new("/bin/true"));
        let env: Vec<_> = cmd.get_envs().collect();
        let set = env
            .iter()
            .any(|(k, v)| *k == "FASTRTPS_DEFAULT_PROFILES_FILE" && v.is_some());
        // The two documented ways a caller keeps its own: an explicit opt-out,
        // or a profile it already exported (which the Agent then inherits).
        let caller_owns = crate::dds_isolation::lan_allowed()
            || std::env::var_os("FASTRTPS_DEFAULT_PROFILES_FILE").is_some();
        assert!(
            set || caller_owns,
            "agent_command() set no Fast-DDS profile: {env:?}"
        );
        // The fixture source builds the Agent binary's Command only through
        // agent_command(): a bare `Command::new(&binary)` is the serial Agent's
        // old shape, which ran with shared memory in a shared /dev/shm.
        let src = include_str!("xrce_agent.rs");
        // The fixture code only: this test module quotes the pattern.
        let code = src.split("#[cfg(test)]\nmod tests").next().unwrap_or(src);
        let bare = code.matches("Command::new(&binary)").count()
            + code.matches("Command::new(binary)").count();
        // agent_command's own body.
        assert_eq!(
            bare, 1,
            "a fixture builds an Agent Command without agent_command()"
        );
    }

    /// Issue 2416 — a failing test prints the agent's last lines, marked as
    /// the agent's, and says so when the agent wrote nothing.
    #[test]
    fn a_failing_tests_agent_log_tail_is_marked_and_bounded() {
        use super::{AGENT_LOG_TAIL_LINES, AgentLog};
        let text: String = (1..=50).map(|i| format!("l{i}\n")).collect();
        let tail = AgentLog::tail(&text);
        assert_eq!(tail.lines().count(), AGENT_LOG_TAIL_LINES);
        assert!(tail.starts_with("  [xrce-agent] l11"), "{tail}");
        assert!(tail.ends_with("  [xrce-agent] l50"), "{tail}");
        assert_eq!(AgentLog::tail(""), "  [xrce-agent] (no output)");
    }

    /// #7814 -- the bridge summary measures the Agent's answer time from a
    /// board request to the next Agent transfer, and names a request left
    /// unanswered at the end.
    #[test]
    fn a_bridge_summary_times_the_agents_answers() {
        let text = "\
< 2026/12/26 01:00:00.000000  length=20 from=0 to=19
 7e 00
< 2026/12/26 01:00:00.100000  length=4 from=20 to=23
> 2026/12/26 01:00:02.500000  length=12 from=0 to=11
< 2026/12/26 01:00:03.000000  length=20 from=24 to=43
> 2026/12/26 01:00:03.050000  length=12 from=12 to=23
< 2026/12/26 01:00:04.000000  length=8 from=44 to=51
";
        let s = super::link_summary(text);
        assert!(
            s.contains("6 transfers; board->agent 52 B, agent->board 24 B"),
            "{s}"
        );
        assert!(
            s.contains("longest Agent answer: 2.500 s, to the request at 01:00:00.000000"),
            "{s}"
        );
        assert!(
            s.contains("request at 01:00:04.000000 was still unanswered"),
            "{s}"
        );
        assert!(
            s.ends_with("  [link] 01:00:04.000000 board->agent 8 B"),
            "{s}"
        );
        assert_eq!(
            super::link_summary("noise\n"),
            "  [link] (nothing crossed the bridge)"
        );
        let silent = super::link_summary("< 2026/12/26 01:00:00.000000  length=3 from=0 to=2\n");
        assert!(
            silent.contains("the Agent never answered the board"),
            "{silent}"
        );
    }

    #[test]
    fn test_xrce_agent_addr() {
        let port = 2019;
        assert_eq!(format!("127.0.0.1:{}", port), "127.0.0.1:2019");
    }

    /// Issue 0470 — leases are distinct while HELD, which is the property the
    /// agent needs. The test this replaces allocated two ports SEQUENTIALLY and
    /// asserted they differed; that holds even for the racy allocator it was
    /// guarding, because the kernel only re-hands a port once the first one is
    /// released. It could not have failed on the defect it existed to catch.
    #[test]
    fn leased_udp_ports_are_distinct_while_held() {
        use crate::port_lease::{Transport, lease_port};
        let held: Vec<_> = (0..16)
            .map(|_| lease_port(Transport::Udp).unwrap())
            .collect();
        let mut ports: Vec<u16> = held.iter().map(|l| l.port()).collect();
        assert!(ports.iter().all(|p| *p > 1024));
        let total = ports.len();
        ports.sort_unstable();
        ports.dedup();
        assert_eq!(
            ports.len(),
            total,
            "two concurrently-held leases shared a port"
        );
    }
}
