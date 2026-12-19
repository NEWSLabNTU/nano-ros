//! `nros run` executes its RunPlan (RFC-0118 D2, D8; RFC-0119 D6).
//!
//! [`crate::cmd::run_plan`] resolves the plan; this module carries it out:
//!
//! 1. build the image if it is stale, through `nros build` (skipped under
//!    `--plan`, which executes a plan as written);
//! 2. find the runner the plan names, on the provider search path, and check
//!    its `describe` reply (protocol, verb);
//! 3. write the plan to `<ws>/build/nros/run/<image>/plan.json`;
//! 4. start what the link needs on the host side (`--router`): the zenoh
//!    router or the XRCE agent, before the target for a network locator,
//!    after the runner reports its endpoint for a serial one;
//! 5. start `<runner> run --plan plan.json`, tee its stdout (the console) to
//!    `console.log`, grade `--expect`, and stop the whole process group at the
//!    end, whatever the end was.
//!
//! The session machinery (process group, capture, grading, exit codes) is
//! [`crate::target_session`], which `nros flash --monitor` and `nros monitor`
//! share. What is here is what only `run` does: the build, the runner lookup
//! and the router.

use std::{
    io::{self, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use nros_extension::{
    describe::Describe,
    exit,
    plan::{HostPeer, Link, LinkKind, RunPlan, Verb},
    protocol,
};

use crate::target_session::{self as ts, Expect, Outcome, ProcessGroup, Session};

/// Issue 2863 -- how a console is graded: ONE set of flags for `nros run`,
/// `nros flash --monitor` and `nros monitor`, which all grade through
/// [`crate::target_session`].
#[derive(clap::Args, Debug, Clone, Default)]
// `multiple`: `--expect` and `--expect-regex` MIX (every one must match). A
// group clap creates from the fields' `group =` alone is exclusive, so the
// documented mix was refused as "cannot be used with".
#[command(group(clap::ArgGroup::new("expectation").multiple(true)))]
pub struct GradeArgs {
    /// Stop with exit 0 as soon as a console line contains TEXT; exit 1 if the
    /// target ends, or `--timeout` passes, first. Given more than once, every
    /// TEXT must appear, each on some line and in any order, and the run stops
    /// on the line that completes the set.
    #[arg(long, value_name = "TEXT", group = "expectation")]
    pub expect: Vec<String>,
    /// As `--expect`, with a regular expression over one console line. It may
    /// be repeated, and mixed with `--expect`: every pattern must match.
    #[arg(long, value_name = "REGEX", group = "expectation")]
    pub expect_regex: Vec<String>,
    /// Fail with exit 1 as soon as a console line contains TEXT, before or
    /// after the expectation is met (a crash after the success line).
    /// Repeatable: any one of them fails the run.
    #[arg(long, value_name = "TEXT")]
    pub forbid: Vec<String>,
    /// As `--forbid`, with a regular expression over one console line.
    /// Repeatable, and mixed with `--forbid`.
    #[arg(long, value_name = "REGEX", value_parser = parse_regex)]
    pub forbid_regex: Vec<regex::Regex>,
    /// Once the expectation is met, keep watching for SECONDS before stopping
    /// with exit 0: a `--forbid` line or a failing exit inside the window
    /// still fails the run, and `console.log` holds the rest of the output.
    /// `--timeout` bounds the time to the match only, so the run can take up
    /// to `--timeout` + `--settle`.
    #[arg(long, value_name = "SECONDS", requires = "expectation")]
    pub settle: Option<f64>,
    // Issue 3111.
    /// As `--expect`, but the run does not stop when TEXT appears: it is
    /// ready, says so, and keeps running until it is stopped (Ctrl-C,
    /// SIGTERM or SIGHUP), which stops the target and anything this command
    /// started for it, such as the router. `--forbid` grades the whole run.
    /// Exit 0 when stopped after it was ready; 1 when a forbidden line
    /// appears, the target ends on its own, or it is not ready by
    /// `--timeout`. Repeatable, and mixed with `--expect`: every pattern
    /// must match before it is ready.
    #[arg(long, value_name = "TEXT", group = "expectation")]
    pub ready_expect: Vec<String>,
    // Issue 3111.
    /// Write the line the run became ready on to PATH, the moment it does,
    /// and keep running as `--ready-expect` does. Needs an expectation
    /// (`--expect`, `--expect-regex` or `--ready-expect`) to say what ready
    /// is. The file appears whole, so a script can wait for it to exist.
    #[arg(long, value_name = "PATH", requires = "expectation")]
    pub ready_file: Option<PathBuf>,
}

/// `--forbid-regex`, compiled when the arguments are parsed, so a bad
/// expression is a usage error.
fn parse_regex(s: &str) -> Result<regex::Regex, String> {
    regex::Regex::new(s).map_err(|e| format!("not a regular expression: {e}"))
}

impl GradeArgs {
    /// The session's grading: the expectation and the forbidden patterns.
    ///
    /// # Errors
    ///
    /// An `--expect-regex` that does not compile.
    pub fn grade(&self) -> Result<ts::Grade, String> {
        let mut parts: Vec<Expect> = self
            .expect
            .iter()
            .chain(&self.ready_expect)
            .map(|e| Expect::substring(e))
            .collect();
        for r in &self.expect_regex {
            parts.push(
                Expect::regex(r).map_err(|e| {
                    format!("`--expect-regex {r}` is not a regular expression: {e}")
                })?,
            );
        }
        let mut forbid: Vec<Expect> = self.forbid.iter().map(|f| Expect::substring(f)).collect();
        forbid.extend(self.forbid_regex.iter().cloned().map(Expect::Regex));
        Ok(ts::Grade {
            expect: Expect::all(parts),
            forbid,
        })
    }

    // RFC-0146 D2.
    /// The grading an image's `[image.<id>.test]` states: its
    /// keys are these flags, lowered here into the same struct so a key and
    /// its flag cannot come to mean different things. `timeout` and `exit`
    /// are not grading and stay on the table, for the runner.
    ///
    /// # Errors
    ///
    /// A pattern that is not a regular expression, named by its key and
    /// image.
    pub fn from_test(
        id: &str,
        test: &nros_orchestration_ir::image_test::ImageTest,
    ) -> Result<Self, String> {
        let regex = |key: &str, r: &String| {
            regex::Regex::new(r).map_err(|e| {
                format!("[image.{id}.test] `{key}` {r:?} is not a regular expression: {e}")
            })
        };
        for r in &test.expect_regex {
            regex("expect_regex", r)?;
        }
        let args = Self {
            expect: test.expect.clone(),
            expect_regex: test.expect_regex.clone(),
            forbid: test.forbid.clone(),
            forbid_regex: test
                .forbid_regex
                .iter()
                .map(|r| regex("forbid_regex", r))
                .collect::<Result<_, _>>()?,
            settle: test.settle,
            ready_expect: Vec::new(),
            ready_file: None,
        };
        args.settle()?;
        Ok(args)
    }

    // Issue 3111.
    /// The hold `--ready-expect` / `--ready-file` ask for, or `None` for a run
    /// that stops when its expectation is met.
    ///
    /// # Errors
    ///
    /// Combined with `--settle`, which is a bounded wait after the match: a
    /// held run waits until it is stopped, so the two cannot both apply.
    pub fn hold(&self) -> Result<Option<ts::Hold>, String> {
        if self.ready_expect.is_empty() && self.ready_file.is_none() {
            return Ok(None);
        }
        if self.settle.is_some() {
            return Err(
                "`--settle` cannot be combined with `--ready-expect` or `--ready-file`: \
                 a ready run keeps watching until it is stopped"
                    .to_string(),
            );
        }
        Ok(Some(ts::Hold {
            ready_file: self.ready_file.clone(),
        }))
    }

    /// `--settle`, checked.
    ///
    /// # Errors
    ///
    /// Not a positive number of seconds.
    pub fn settle(&self) -> Result<Option<Duration>, String> {
        match self.settle {
            None => Ok(None),
            Some(s) if s.is_finite() && s > 0.0 => Ok(Some(Duration::from_secs_f64(s))),
            Some(s) => Err(format!(
                "`--settle {s}` must be a positive number of seconds"
            )),
        }
    }
}

/// Where `--trace` gets the trace (GitHub #7073).
#[derive(clap::ValueEnum, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TraceFrom {
    /// The image writes it.
    #[default]
    Stream,
    /// `nros` reads the ring out of a QEMU guest's memory.
    Memory,
}

/// `--trace-poll-ms`'s default.
const TRACE_POLL_DEFAULT_MS: u64 = 200;

/// The flags that only matter when the plan is executed.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct ExecArgs {
    /// How the console is graded.
    #[command(flatten)]
    pub grade: GradeArgs,
    /// Stop the target after SECONDS.
    #[arg(long, value_name = "SECONDS")]
    pub timeout: Option<f64>,
    /// What serves the image's link on this host: `auto` starts the zenoh
    /// router or the XRCE agent when the link needs one here (reusing a zenoh
    /// router already listening there), `own` starts a zenoh router of this
    /// run's own on a free port and points a host image at it (`nros test`'s
    /// default), `none` starts nothing, a locator names a router that is
    /// already running.
    #[arg(long, value_name = "auto|own|none|LOCATOR", default_value = "auto")]
    pub router: String,
    /// `own` was chosen for the user (`nros test`), not asked for: where the
    /// run cannot isolate the image it serves it as `auto` does and reports
    /// [`Report::not_isolated`], instead of refusing.
    #[arg(skip)]
    pub own_is_default: bool,
    /// Run a host image under this command (`--prefix 'valgrind -q'`).
    #[arg(long, value_name = "CMD")]
    pub prefix: Option<String>,
    /// Capture the image's callback trace into FILE (default: `<image>.trace`
    /// beside the run's logs). The image must be built with
    /// `trace.callbacks`; the file is the `NRTR` capture the trace decoder
    /// reads.
    // GitHub #7073 -- the image streams its trace ring to `NROS_TRACE_OUT`.
    #[arg(long, value_name = "FILE", num_args = 0..=1)]
    pub trace: Option<Option<PathBuf>>,
    /// Where `--trace` gets the trace: `stream` (the image writes it, to a
    /// host file or over semihosting) or `memory` (QEMU only: `nros` reads the
    /// trace ring out of guest memory through QEMU's monitor, so the image
    /// runs no drain; needs the plan's `icount`).
    // GitHub #7073.
    #[arg(
        long,
        value_enum,
        value_name = "stream|memory",
        default_value = "stream"
    )]
    pub trace_from: TraceFrom,
    /// With `--trace-from memory`: how often the ring is read, milliseconds
    /// (default 200). A ring the image fills faster than this loses events,
    /// and the capture says how many.
    #[arg(long, value_name = "MS")]
    pub trace_poll_ms: Option<u64>,
    /// Execute this plan file as written: resolve nothing, build nothing.
    #[arg(long, value_name = "FILE")]
    pub plan: Option<PathBuf>,
    /// Let a workspace package replace the nano-ros runner of this name, for
    /// this run only. A replacement nobody declared is refused; to make it
    /// permanent, add `[overrides] <name> = "<package path>"` to
    /// `system.toml` instead.
    // RFC-0119 D4; the same flag as `nros build`'s.
    #[arg(long, value_name = "NAME", num_args = 1..)]
    pub allow_overriding: Vec<String>,
    /// `--base-paths`: the workspace's source roots, for the implicit build
    /// and the runner lookup alike (phase-527 W2d).
    #[command(flatten)]
    pub sources: crate::cmd::build::BasePathsArgs,
    // RFC-0118 D9.
    /// The ELF a fault line's addresses are looked up in, and compact log
    /// lines are decoded with (else the image's own, when the verb selected
    /// one).
    #[arg(long, value_name = "FILE")]
    pub elf: Option<PathBuf>,
}

impl ExecArgs {
    fn timeout(&self) -> Result<Option<Duration>, String> {
        match self.timeout {
            None => Ok(None),
            Some(s) if s.is_finite() && s > 0.0 => Ok(Some(Duration::from_secs_f64(s))),
            Some(s) => Err(format!(
                "`--timeout {s}` must be a positive number of seconds"
            )),
        }
    }
}

/// The router switch, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouterMode {
    /// Start what the link needs, if anything.
    Auto,
    // Issue 3045.
    /// As `Auto`, but a host image's zenoh router is this run's own, on a
    /// free port, never one already running.
    Own,
    /// Start nothing.
    None,
    /// A router already running at this locator.
    External(String),
}

impl RouterMode {
    /// Parse `--router`.
    ///
    /// # Errors
    ///
    /// A value that is neither word nor a `<protocol>/<address>` locator.
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "auto" => Ok(RouterMode::Auto),
            "own" => Ok(RouterMode::Own),
            "none" => Ok(RouterMode::None),
            loc if loc.split_once('/').is_some_and(|(p, a)| {
                !p.is_empty() && !a.is_empty() && p.chars().all(|c| c.is_ascii_lowercase())
            }) =>
            {
                Ok(RouterMode::External(loc.to_string()))
            }
            other => Err(format!(
                "`--router {other}`: expected `auto`, `own`, `none` or a locator such as \
                 `tcp/127.0.0.1:7447`"
            )),
        }
    }
}

/// The port zenoh clients dial when nothing states a locator: the default of
/// a host image and of Zephyr `native_sim` (`CONFIG_NROS_LOCATOR`), and
/// the port `rmw_zenoh_cpp` uses.
pub const ZENOH_DEFAULT_LOCATOR: &str = "tcp/127.0.0.1:7447";

/// The provenance key of the link's host peer.
const HOST_PEER_KEY: &str = "link.host_peer";

/// What the image's RMW declares it needs on the host side of a link
/// (`[rmw.host] peer` in its `nros-rmw.toml`, RFC-0071; issue 2381), and the
/// descriptor that said so. `Err` is why nothing stated it.
///
/// The RMW is resolved through the workspace's RMW index, the one the build
/// resolves it through, so an out-of-tree backend answers exactly as an
/// in-tree one does. `rmw` is the plan's: [`crate::cmd::build`] has already
/// resolved the default (`[image]` > `[system]` > the toolchain default), so
/// no second default is typed here.
pub type DeclaredPeer = Result<(HostPeer, String), String>;

/// [`DeclaredPeer`] for `rmw`, over the RMW index of the workspace `ws`.
pub fn declared_host_peer(ws: &Path, rmw: Option<&str>) -> DeclaredPeer {
    let Some(rmw) = rmw else {
        return Err("the image names no RMW".into());
    };
    let index = crate::orchestration::rmw_index::for_workspace(ws)
        .map_err(|e| format!("resolving RMW `{rmw}`: {e:#}"))?;
    declared_host_peer_in(&index, rmw)
}

/// [`DeclaredPeer`] for `rmw`, over `index` (issue 2679: the network
/// resolver asks it too, over the index of the image's own workspace).
pub fn declared_host_peer_in(
    index: &crate::orchestration::rmw_index::RmwIndex,
    rmw: &str,
) -> DeclaredPeer {
    let resolved = index
        .resolve(rmw)
        .map_err(|e| format!("resolving RMW `{rmw}`: {e}"))?;
    peer_of(
        rmw,
        &resolved.descriptor.host_peer,
        &resolved.package_dir.join("nros-rmw.toml"),
    )
}

/// The peer a descriptor's `[rmw.host] peer` value names. Empty is unknown,
/// never `none` (the ruling of issue 2381: a missing fact read as "nothing" is
/// how an out-of-tree zenoh backend ran with no router and no word).
fn peer_of(rmw: &str, stated: &str, descriptor: &Path) -> DeclaredPeer {
    if stated.is_empty() {
        return Err(format!(
            "the `{rmw}` RMW's descriptor ({}) does not say what it needs on the host \
             side of the link: add `[rmw.host] peer = \"zenoh-router\" | \"xrce-agent\" | \
             \"none\"` to it",
            descriptor.display()
        ));
    }
    stated
        .parse::<HostPeer>()
        .map(|p| (p, format!("rmw `{rmw}` ({})", descriptor.display())))
        .map_err(|e| format!("{}: [rmw.host] {e}", descriptor.display()))
}

/// Put the declared host peer on the plan's link (and its provenance), and the
/// RMW's name where the link has none. A plan with no link is left alone.
pub fn attach_host_peer(plan: &mut RunPlan, rmw: Option<&str>, peer: &DeclaredPeer) {
    let Some(l) = plan.link.as_mut() else {
        return;
    };
    if l.rmw.is_none() {
        l.rmw = rmw.map(str::to_string);
    }
    let note = match peer {
        Ok((p, from)) => {
            l.host_peer = Some(*p);
            from.clone()
        }
        Err(why) => format!("unstated: {why}"),
    };
    plan.provenance.insert(HOST_PEER_KEY.into(), note);
}

/// Whether the image's process runs in this machine's network: a host process,
/// or a Linux image under QEMU's user mode, whose sockets are the host
/// kernel's (RFC-0118 D4b). Such an image dials `127.0.0.1` and reads its
/// locator at run time, exactly as a host process does.
#[must_use]
pub fn shares_host_network(plan: &RunPlan) -> bool {
    plan.target.host
        || plan
            .target
            .emulator
            .as_deref()
            .is_some_and(|e| e.starts_with("qemu-user:"))
}

/// Fill in what the plan needs before it is printed or executed, so the plan
/// `--dry-run` shows is the plan that runs: the link's RMW and the host peer
/// it declares, a host image's default link when that peer is a zenoh router,
/// and `--prefix`.
pub fn decorate(plan: &mut RunPlan, rmw: Option<&str>, peer: &DeclaredPeer, exec: &ExecArgs) {
    match plan.link {
        Some(_) => {}
        // A host image of an RMW that dials a zenoh router reads its locator
        // at run time and dials the zenoh default when none is set.
        None if shares_host_network(plan) && matches!(peer, Ok((HostPeer::ZenohRouter, _))) => {
            let locator = std::env::var("NROS_LOCATOR")
                .ok()
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| ZENOH_DEFAULT_LOCATOR.to_string());
            plan.link = Some(Link {
                kind: if locator.starts_with("udp/") {
                    LinkKind::Udp
                } else {
                    LinkKind::Tcp
                },
                locator,
                rmw: None,
                host_peer: None,
            });
            plan.provenance.insert("link".into(), "method".into());
        }
        None => {}
    }
    if let Some(note) = missing_link_note(plan, rmw, peer) {
        eprintln!("nros {}: warning: {note}", verb_word(plan.verb));
    }
    attach_host_peer(plan, rmw, peer);
    if let Some(p) = &exec.prefix {
        plan.args.insert("prefix".into(), p.clone());
        plan.provenance.insert(
            "args.prefix".into(),
            crate::cmd::run_plan::INVOCATION.into(),
        );
    }
}

/// What to say when a `run` plan for a board (not a host process) has no
/// link while its RMW needs a peer on the host. Without a link nothing tells
/// `nros run` where the firmware dials, so it starts no router; saying so
/// here keeps that from being a silent connection failure inside the board.
/// `None` when there is a link, the image is a host process, the verb is not
/// `run`, or the RMW needs nothing on the host.
#[must_use]
pub fn missing_link_note(plan: &RunPlan, rmw: Option<&str>, peer: &DeclaredPeer) -> Option<String> {
    if plan.link.is_some() || shares_host_network(plan) || plan.verb != Verb::Run {
        return None;
    }
    let what = match peer {
        Ok((HostPeer::ZenohRouter, _)) => "a zenoh router",
        Ok((HostPeer::XrceAgent, _)) => "an XRCE agent",
        _ => return None,
    };
    let rmw = rmw.unwrap_or("its");
    Some(format!(
        "`{}` uses the `{rmw}` RMW, which needs {what} on this machine, but nothing \
         states the address the board dials, so none is started and the board will \
         likely fail to connect. State it as `locator = \"tcp/<host>:<port>\"` under the \
         image in system.toml, or pass `--router <locator>` for one already running.",
        plan.image
    ))
}

// ── What the link needs on the host side ────────────────────────────────

/// What `--router` starts for a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostSide {
    /// Nothing: no link, `--router none`, an external router, or a link this
    /// host does not serve.
    Nothing(String),
    /// The plan does not state what its RMW needs on the host side, so
    /// `--router auto` cannot tell what to start: refused, with this reason.
    Unstated(String),
    /// A zenoh router listening on this locator, started before the target.
    ZenohListen(String),
    /// An XRCE agent with these arguments, started before the target.
    XrceAgent(Vec<String>),
    /// Started once the runner reports the serial endpoint: a zenoh router
    /// (`true`) or an XRCE agent (`false`), with the locator's `#` options.
    AfterLink {
        /// Zenoh router (`true`) or XRCE agent (`false`).
        zenoh: bool,
        /// The options after `#` in the image's locator (`baudrate=115200`).
        options: String,
    },
}

/// Decide what serves the plan's link on this host (RFC-0118 D8).
#[must_use]
pub fn host_side(plan: &RunPlan, mode: &RouterMode) -> HostSide {
    let Some(link) = plan.link.as_ref() else {
        return HostSide::Nothing("the image has no network or serial link".into());
    };
    match mode {
        RouterMode::None => return HostSide::Nothing("`--router none`".into()),
        RouterMode::External(l) => return HostSide::Nothing(format!("the router at {l}")),
        RouterMode::Auto | RouterMode::Own => {}
    }
    // Issue 2381 -- the RMW's declared host peer decides, never its name.
    let rmw = link.rmw.as_deref().unwrap_or("the image's");
    let zenoh = match link.host_peer {
        Some(HostPeer::ZenohRouter) => true,
        Some(HostPeer::XrceAgent) => false,
        Some(HostPeer::None) => {
            return HostSide::Nothing(format!(
                "the `{rmw}` RMW needs nothing on the host ([rmw.host] peer = \"none\")"
            ));
        }
        None => {
            let why = plan
                .provenance
                .get(HOST_PEER_KEY)
                .and_then(|n| n.strip_prefix("unstated: "))
                .map_or_else(
                    || "the plan's link states no `host_peer`".to_string(),
                    str::to_string,
                );
            return HostSide::Unstated(format!(
                "{why}. `--router auto` will not guess what to start; pass `--router none` \
                 (start nothing) or `--router <locator>` (a router already running)"
            ));
        }
    };
    if link.kind == LinkKind::Serial {
        let options = link
            .locator
            .split_once('#')
            .map(|(_, o)| o.to_string())
            .unwrap_or_default();
        return HostSide::AfterLink { zenoh, options };
    }
    let Some((proto, host, port)) = split_locator(&link.locator) else {
        return HostSide::Nothing(format!("cannot read the locator `{}`", link.locator));
    };
    let Some(listen_host) = local_listen_host(&host, plan.target.emulator.is_some()) else {
        return HostSide::Nothing(format!(
            "{} is not an address of this host, so its router runs elsewhere",
            link.locator
        ));
    };
    if zenoh {
        HostSide::ZenohListen(format!("{proto}/{listen_host}:{port}"))
    } else {
        let mode = if proto == "tcp" { "tcp4" } else { "udp4" };
        HostSide::XrceAgent(vec![mode.into(), "-p".into(), port.to_string()])
    }
}

/// `tcp/10.0.2.2:7447` → (`tcp`, `10.0.2.2`, 7447).
fn split_locator(loc: &str) -> Option<(String, String, u16)> {
    let (proto, rest) = loc.split_once('/')?;
    let rest = rest.split('#').next()?;
    let (host, port) = rest.rsplit_once(':')?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    Some((proto.to_string(), host.to_string(), port.parse().ok()?))
}

/// The address a host router listens on for a target dialling `host`, or
/// `None` when `host` is not this machine.
///
/// An emulator on QEMU's user network reaches the host's loopback as
/// `10.0.2.2`. Any other address is this host's when it can be bound here.
fn local_listen_host(host: &str, emulator: bool) -> Option<String> {
    if emulator && host == "10.0.2.2" {
        return Some("127.0.0.1".into());
    }
    if host == "localhost" {
        return Some("127.0.0.1".into());
    }
    let ip: IpAddr = host.parse().ok()?;
    if ip.is_loopback() || ip.is_unspecified() {
        return Some(host.to_string());
    }
    std::net::TcpListener::bind(SocketAddr::new(ip, 0))
        .ok()
        .map(|_| host.to_string())
}

// ── The zenoh router and the XRCE agent ─────────────────────────────────

/// The zenoh router command: ROS's `rmw_zenohd` (resolved, never from
/// `PATH`), configured through `ZENOH_CONFIG_OVERRIDE` because it reads no
/// arguments, in its own prefix's environment when the caller has not sourced
/// it, and with the zenoh library it was built against ahead on the loader
/// path. The test harness's router fixture does the same.
fn zenoh_router(listen: &[String], connect: &[String]) -> Result<Command, String> {
    let bin = crate::cmd::setup::resolve_rmw_zenohd().ok_or_else(|| {
        format!(
            "no zenoh router: `rmw_zenoh_cpp/rmw_zenohd` was not found in \
             NROS_RMW_ZENOHD, AMENT_PREFIX_PATH={} or /opt/ros/$ROS_DISTRO. Source \
             your ROS setup, install `ros-<distro>-rmw-zenoh-cpp`, or pass \
             `--router none` and start one yourself",
            std::env::var("AMENT_PREFIX_PATH").unwrap_or_else(|_| "unset".into())
        )
    })?;
    let prefix = bin
        .parent()
        .filter(|d| d.file_name().is_some_and(|n| n == "rmw_zenoh_cpp"))
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    // Sourced means `<prefix>/lib` is on the loader path, which is what the
    // router needs to RUN -- not AMENT_PREFIX_PATH naming the prefix: the
    // runner image sets that as a plain ENV with nothing sourced (issue 2344),
    // and keyed on it the router died on `libament_index_cpp.so`. Twins:
    // scripts/dev/zenohd.sh `nros_router_env_exec`, nros-tests
    // `unsourced_prefix_setup`.
    // GitHub #6919 -- and AMENT_PREFIX_PATH naming the prefix TOO: the router
    // finds its default config through the ament index, and with the loader
    // path alone it aborted on `Environment variable 'AMENT_PREFIX_PATH' is
    // not set or empty`. Neither half alone is "sourced".
    let sourced = |p: &Path| {
        let lib = p.join("lib");
        std::env::var_os("LD_LIBRARY_PATH")
            .is_some_and(|v| std::env::split_paths(&v).any(|x| x == lib))
            && std::env::var_os("AMENT_PREFIX_PATH")
                .is_some_and(|v| std::env::split_paths(&v).any(|x| x == p))
    };
    let setup = prefix
        .as_deref()
        .map(|p| p.join("setup.bash"))
        .filter(|s| s.is_file() && !sourced(s.parent().unwrap_or(Path::new("/"))));
    let mut cmd = match setup {
        Some(setup) => {
            let mut c = Command::new("bash");
            c.arg("-c")
                .arg(r#". "$1" >/dev/null 2>&1; exec "$2""#)
                .arg("nros-router")
                .arg(setup)
                .arg(&bin);
            c
        }
        None => Command::new(&bin),
    };
    if let Some(dir) = prefix
        .map(|p| p.join("opt/zenoh_cpp_vendor/lib"))
        .filter(|d| d.join("libzenohc.so").exists())
    {
        let mut search = vec![dir];
        if let Some(inherited) = std::env::var_os("LD_LIBRARY_PATH") {
            search.extend(std::env::split_paths(&inherited));
        }
        if let Ok(joined) = std::env::join_paths(search) {
            cmd.env("LD_LIBRARY_PATH", joined);
        }
    }
    let quoted = |eps: &[String]| {
        eps.iter()
            .map(|e| format!("\"{e}\""))
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut config = format!(
        "scouting/multicast/enabled=false;listen/endpoints=[{}]",
        quoted(listen)
    );
    if !connect.is_empty() {
        config.push_str(&format!(";connect/endpoints=[{}]", quoted(connect)));
    }
    // GitHub #7143 -- the config every router nano-ros starts runs with (the
    // drop deadline that keeps a zenoh-pico session delivering under load).
    config.push(';');
    config.push_str(&nros_zenoh_session_config::router_overrides_joined());
    cmd.env("ZENOH_CONFIG_OVERRIDE", config);
    Ok(cmd)
}

/// What a router started for `endpoint` listens on. A serial link
/// (`serial/<pty>`) also gets the endpoint a ROS 2 node on this host dials by
/// default ([`ZENOH_DEFAULT_LOCATOR`]): that is what lets `ros2 topic echo`,
/// run beside `nros run`, see the board's topics, since a router listening on
/// the pty alone has no endpoint a host node can reach. A network link needs
/// no second endpoint: its router already listens on a TCP port of this host.
#[must_use]
pub fn router_listen_endpoints(endpoint: &str) -> Vec<String> {
    let mut eps = vec![endpoint.to_string()];
    if endpoint.starts_with("serial/") {
        eps.push(ZENOH_DEFAULT_LOCATOR.to_string());
    }
    eps
}

/// The XRCE agent: the SDK store's `MicroXRCEAgent` at the version the index
/// pins, never from `PATH`.
fn xrce_agent(args: &[String], nano_ros_root: Option<&Path>) -> Result<Command, String> {
    let index = nano_ros_root
        .map(|r| r.join("nros-sdk-index.toml"))
        .and_then(|p| crate::orchestration::sdk_index::SdkIndex::load(&p).ok());
    let version = index
        .as_ref()
        .and_then(|i| i.tool.get("xrce-agent"))
        .map(|t| t.version.clone())
        .ok_or_else(|| "no XRCE agent: the SDK index pins no `xrce-agent`".to_string())?;
    let bin = nros_build_paths::store::root_unchecked()
        .join("sdk/xrce-agent")
        .join(&version)
        .join("bin/MicroXRCEAgent");
    if !bin.is_file() {
        return Err(format!(
            "no XRCE agent at {}: provision it with `nros setup --tool xrce-agent`, or pass \
             `--router none` and start one yourself",
            bin.display()
        ));
    }
    let mut cmd = Command::new(bin);
    cmd.args(args);
    Ok(cmd)
}

/// What a router `nros run` would start for `endpoint` meets on this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouterStart {
    /// A zenoh router already listens on the endpoint: use it, start none.
    Reuse(String),
    /// Start one listening on `listen`; it also dials each `connect`, a zenoh
    /// router already on an extra endpoint (a serial link's host endpoint).
    Start {
        /// The router's listen endpoints.
        listen: Vec<String>,
        /// Routers it connects to.
        connect: Vec<String>,
    },
}

/// What holds a TCP port a router would listen on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PortHolder {
    /// Nothing accepts there.
    Free,
    /// A zenoh router: it answered an InitSyn with an InitAck naming itself
    /// a router.
    ZenohRouter,
    /// Something else accepts there; what it did.
    Other(String),
}

/// The zenoh transport protocol version `rmw_zenohd` (zenoh 1.x) and
/// zenoh-pico 1.x speak. A router of another version closes the link without
/// an InitAck, so it reads as "not a zenoh router we can use".
const ZENOH_PROTO_VERSION: u8 = 0x09;

/// Ask what holds `addr`, within about `within`.
///
/// A TCP connect proves only that something listens. This sends the first
/// message of a zenoh session, an `InitSyn` (zenoh 1.x transport: a 2-byte
/// little-endian length, then header `0x01`, the protocol version, and the
/// sender's id byte `zid_len-1 << 4 | whatami` with whatami `0b10`, client)
/// and reads the reply. A zenoh node answers an `InitAck` (header `0x01`
/// with the A flag `0x20`) whose id byte carries ITS whatami in the low two
/// bits; `0b00` is a router. Nothing else is opened: the probe closes before
/// the `OpenSyn`, so the router never admits a session.
fn probe_port(addr: SocketAddr, within: Duration) -> PortHolder {
    use std::io::Read;
    let deadline = Instant::now() + within;
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(200)) else {
        return PortHolder::Free;
    };
    let left = || {
        deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1))
    };
    let _ = s.set_write_timeout(Some(left()));
    let zid = *b"nrosrun1";
    let mut msg = vec![
        0u8,
        0,
        0x01,
        ZENOH_PROTO_VERSION,
        ((zid.len() as u8 - 1) << 4) | 0b10,
    ];
    msg.extend_from_slice(&zid);
    let body_len = (msg.len() - 2) as u16;
    msg[..2].copy_from_slice(&body_len.to_le_bytes());
    if s.write_all(&msg).is_err() {
        return PortHolder::Other("it closed the connection on a zenoh InitSyn".into());
    }
    let mut reply = [0u8; 5];
    let mut got = 0;
    while got < reply.len() {
        let _ = s.set_read_timeout(Some(left()));
        match s.read(&mut reply[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(_) => break,
        }
        if Instant::now() >= deadline {
            break;
        }
    }
    if got < reply.len() {
        return PortHolder::Other(if got == 0 {
            "it gave no zenoh InitAck within 1 s".into()
        } else {
            "its reply is not a zenoh InitAck".into()
        });
    }
    let header = reply[2];
    if header & 0x1f != 0x01 || header & 0x20 == 0 {
        return PortHolder::Other("its reply is not a zenoh InitAck".into());
    }
    match reply[4] & 0b11 {
        0b00 => PortHolder::ZenohRouter,
        0b01 => PortHolder::Other("it is a zenoh peer, not a router".into()),
        _ => PortHolder::Other("it is a zenoh client, not a router".into()),
    }
}

/// Decide what to do about a router for `endpoint` before starting one
/// (issue 2315).
///
/// Each TCP listen endpoint is probed ([`probe_port`]). A zenoh router on the
/// link's own endpoint is reused, which is what a reader who started
/// `rmw_zenohd` by hand meant; one on a serial link's extra host endpoint is
/// connected to, since the pty still needs a router of its own. Anything else
/// on the port is refused before anything starts: `rmw_zenohd` cannot bind a
/// taken port and would exit 1 within 0.1 s ("Address already in use").
///
/// # Errors
///
/// A listen port held by something that is not a zenoh router.
pub fn plan_router(endpoint: &str) -> Result<RouterStart, String> {
    plan_router_over(router_listen_endpoints(endpoint), Duration::from_secs(1))
}

/// [`plan_router`] over the endpoints a router would listen on, the link's
/// own first.
fn plan_router_over(endpoints: Vec<String>, within: Duration) -> Result<RouterStart, String> {
    plan_router_with(endpoints, |addr| probe_port(addr, within))
}

/// [`plan_router_over`] with the probe as a seam, so a test can state "this
/// port is free" without needing a port no parallel test can take.
pub(crate) fn plan_router_with(
    endpoints: Vec<String>,
    holder_of: impl Fn(SocketAddr) -> PortHolder,
) -> Result<RouterStart, String> {
    let mut listen = Vec::new();
    let mut connect = Vec::new();
    for (i, ep) in endpoints.into_iter().enumerate() {
        let tcp = split_locator(&ep).filter(|(proto, _, _)| proto == "tcp");
        let Some((_, host, port)) = tcp else {
            listen.push(ep);
            continue;
        };
        let probe = if host == "0.0.0.0" {
            "127.0.0.1".to_string()
        } else {
            host
        };
        let Ok(ip) = probe.parse::<IpAddr>() else {
            listen.push(ep);
            continue;
        };
        let at = format!("tcp/{probe}:{port}");
        match holder_of(SocketAddr::new(ip, port)) {
            PortHolder::Free => listen.push(ep),
            PortHolder::ZenohRouter if i == 0 => return Ok(RouterStart::Reuse(at)),
            PortHolder::ZenohRouter => connect.push(at),
            PortHolder::Other(what) => {
                return Err(format!(
                    "something that is not a zenoh router listens on {at} ({what}), so the \
                     router `nros run` starts there would exit at once. Free the port, name a \
                     router of your own with `--router tcp/<address>:<port>`, or start none \
                     with `--router none`"
                ));
            }
        }
    }
    Ok(RouterStart::Start { listen, connect })
}

// Issue 3045.
/// Whether `--router own` points this plan's image at its own router through
/// `NROS_LOCATOR`. Only a host process reads it at launch; an emulator dials
/// the locator its image was built with, and is reached through
/// [`guest_forward`] instead.
#[must_use]
pub fn owns_its_router(plan: &RunPlan, mode: &RouterMode) -> bool {
    *mode == RouterMode::Own && plan.target.host && plan.target.emulator.is_none()
}

/// The address QEMU's user network gives the host, as an emulated image dials
/// it.
const QEMU_USER_HOST: &str = "10.0.2.2";
/// Where a run's guest forward moves that alias: inside the default
/// `10.0.2.0/24`, clear of its DHCP range (from `10.0.2.15`) and DNS
/// (`10.0.2.3`).
const QEMU_USER_HOST_MOVED: &str = "10.0.2.254";

/// The router `--router own` starts for a run, and how the image reaches it.
#[derive(Debug)]
struct OwnRouter {
    /// Where the router listens, `tcp/127.0.0.1:<free port>`.
    endpoint: String,
    /// A host image is told it as `NROS_LOCATOR`; an emulator's dial is
    /// forwarded to it instead.
    image_env: bool,
}

/// What `--router own` does for `plan`: nothing to isolate (`Ok(None)`), the
/// run's own router and, for an emulator, the plan with its guest forward
/// (`Ok(Some(..))`), or why this run cannot be isolated (`Err`).
fn own_router_for(
    plan: &RunPlan,
    mode: &RouterMode,
) -> Result<Option<(OwnRouter, Option<RunPlan>)>, String> {
    match host_side(plan, mode) {
        HostSide::Nothing(_) | HostSide::Unstated(_) => return Ok(None),
        HostSide::XrceAgent(_) => {
            return Err(
                "the image's link is an XRCE agent's, and `own` starts a zenoh \
                        router only"
                    .into(),
            );
        }
        HostSide::AfterLink { .. } => {
            return Err(
                "the image's link is a serial endpoint, and `own` serves a network \
                        link only"
                    .into(),
            );
        }
        HostSide::ZenohListen(_) => {}
    }
    let endpoint = free_loopback_endpoint()?;
    if owns_its_router(plan, mode) {
        return Ok(Some((
            OwnRouter {
                endpoint,
                image_env: true,
            },
            None,
        )));
    }
    if let Some(user) = alias_user(plan) {
        return Err(format!(
            "the image also dials QEMU's host alias {QEMU_USER_HOST} for something other \
             than its router ({user}), and forwarding its router there moves that alias"
        ));
    }
    let p = guest_forward(plan, &endpoint, &relay_command()).ok_or_else(|| {
        "the target dials the locator its image was built with, and its emulator has no \
         user network this run can forward (a board stating its own `net=` or `host=`, \
         or no `nic`)"
            .to_string()
    })?;
    Ok(Some((
        OwnRouter {
            endpoint,
            image_env: false,
        },
        Some(p),
    )))
}

/// A setting of the built image that dials QEMU's host alias for anything
/// but the image's own router or gateway, as `KEY=value in <file>`.
///
/// Read from the configuration the build wrote (a Zephyr image's merged
/// `<build_dir>/zephyr/.config`), never from the sources: Zephyr merges its
/// fragments last-wins, so only that file says what the firmware dials.
/// An image with no such file states nothing here.
fn alias_user(plan: &RunPlan) -> Option<String> {
    let file = plan.build_dir.as_ref()?.join("zephyr").join(".config");
    let text = std::fs::read_to_string(&file).ok()?;
    alias_user_in(&text).map(|l| format!("{l} in {}", file.display()))
}

/// [`alias_user`] over a `.config` text.
fn alias_user_in(text: &str) -> Option<&str> {
    const OWN: &[&str] = &["CONFIG_NROS_LOCATOR=", "CONFIG_NET_CONFIG_MY_IPV4_GW="];
    text.lines().map(str::trim).find(|l| {
        !l.starts_with('#')
            && !OWN.iter().any(|k| l.starts_with(k))
            && l.split(|c: char| !(c.is_ascii_digit() || c == '.'))
                .any(|w| w == QEMU_USER_HOST)
    })
}

/// The command QEMU runs per guest connection to reach a run's own router:
/// this `nros`, as `nros dev relay <address>` (the address is appended).
fn relay_command() -> String {
    let exe = std::env::current_exe().map_or_else(|_| "nros".into(), |p| p.display().to_string());
    format!("{exe} dev relay")
}

/// `plan` with its QEMU user network forwarding the address the guest dials
/// (the image's baked locator) to `endpoint`, through `relay` run once per
/// guest connection, or `None` when the plan has no such network.
///
/// A `guestfwd` to a `tcp:` chardev would be ONE connection, opened when QEMU
/// starts, so a client that drops and re-dials would find nothing; `cmd:`
/// starts a new relay for every connection the guest makes.
fn guest_forward(plan: &RunPlan, endpoint: &str, relay: &str) -> Option<RunPlan> {
    plan.target.emulator.as_ref()?;
    let link = plan.link.as_ref()?;
    let (proto, host, port) = split_locator(&link.locator)?;
    let (_, own_host, own_port) = split_locator(endpoint)?;
    let nic = plan.args.get("nic")?;
    if proto != "tcp" || !(nic == "user" || nic.starts_with("user,")) {
        return None;
    }
    // QEMU refuses a guest forward on its host alias, `10.0.2.2`, which is
    // what an emulated image dials ("Conflicting/invalid host:port in guest
    // forwarding rule", measured). Moving the alias to the top of the
    // default network frees that address for the forward. A network or alias
    // the board states itself is left alone.
    if nic
        .split(',')
        .any(|o| o.starts_with("net=") || o.starts_with("host="))
    {
        return None;
    }
    let alias = if host == QEMU_USER_HOST {
        format!(",host={QEMU_USER_HOST_MOVED}")
    } else {
        String::new()
    };
    // QEMU option syntax: a comma inside a value is written twice.
    let target = format!("{relay} {own_host}:{own_port}").replace(',', ",,");
    let mut p = plan.clone();
    p.args.insert(
        "nic".into(),
        format!("{nic}{alias},guestfwd=tcp:{host}:{port}-cmd:{target}"),
    );
    Some(p)
}

/// A loopback endpoint nothing listens on, for a run's own router.
///
/// The kernel picks the port; it is released before the router binds it, so
/// another process can take it in between. The router is a separate program
/// that takes no inherited socket, so the window cannot be closed here:
/// [`start_own_router`] checks who answers on the port and picks another one
/// when it was taken.
fn free_loopback_endpoint() -> Result<String, String> {
    let l = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("finding a free port for this run's router: {e}"))?;
    let port = l
        .local_addr()
        .map_err(|e| format!("finding a free port for this run's router: {e}"))?
        .port();
    Ok(format!("tcp/127.0.0.1:{port}"))
}

/// How a router start ended.
#[derive(Debug, PartialEq, Eq)]
enum RouterUp {
    /// The router listens on its port (or this host cannot tell who does).
    Listening,
    /// Another process answers on the port the router was given.
    Lost(String),
    /// The router failed for another reason.
    Failed(String),
}

/// Start `cmd` in `group` as `name`, a router listening on `endpoint`, and
/// wait up to `within` for it to listen.
///
/// A port that answers is not enough: when another process took it between
/// the choice and the bind, the router exits on the bind while the other
/// process answers the probe, and the image would reach a stranger's router
/// or no router at all. So on Linux the listening socket must be the
/// router's own ([`tcp_listener_owned_by`]); a host that cannot say is taken
/// at the probe's word, as before.
fn start_router_on(
    group: &mut ProcessGroup,
    name: &str,
    cmd: Command,
    endpoint: &str,
    dir: &Path,
    within: Duration,
) -> RouterUp {
    if let Err(e) = start_member(group, name, cmd, dir) {
        return RouterUp::Failed(e);
    }
    let Some(port) = endpoint
        .starts_with("tcp/")
        .then(|| split_locator(endpoint).map(|(_, _, p)| p))
        .flatten()
    else {
        return RouterUp::Listening;
    };
    let pid = group.member(name).map(|m| m.child.id());
    if wait_for_tcp(port, within) {
        return match pid.and_then(|pid| tcp_listener_owned_by(Path::new("/proc"), pid, port)) {
            Some(false) => RouterUp::Lost(format!(
                "port {port} answers, but not from the zenoh router this run started \
                 (log: {})",
                dir.join(format!("{name}.log")).display()
            )),
            Some(true) => RouterUp::Listening,
            None => {
                eprintln!(
                    "nros: port {port} answers; whether it is this run's zenoh router \
                     cannot be checked on this host (no readable /proc), so it is taken \
                     as the router"
                );
                RouterUp::Listening
            }
        };
    }
    let died = group.poll(name).is_some();
    RouterUp::Failed(format!(
        "the zenoh router {} on {endpoint} (log: {}); is the port taken?",
        if died { "exited" } else { "is not listening" },
        dir.join(format!("{name}.log")).display()
    ))
}

/// How many ports a run's own router tries before the run fails.
const OWN_ROUTER_ATTEMPTS: u32 = 3;

/// Why [`start_own_router`] started no router.
#[derive(Debug)]
enum OwnStart {
    /// The run cannot be isolated ([`own_router_for`]'s refusal).
    Refused(String),
    /// The router did not start.
    Failed(String),
}

/// `--router own`: pick a free port, start the run's router on it, and pick
/// again when another process took the port first. The plan (with an
/// emulator's guest forward to the port) is derived per attempt, so the
/// image is always told the port the router holds.
///
/// A lost attempt's router is stopped and its log kept as
/// `router-lost-<n>.log`; the router that serves the run is `router`.
fn start_own_router(
    plan: &RunPlan,
    mode: &RouterMode,
    group: &mut ProcessGroup,
    dir: &Path,
) -> Result<Option<(OwnRouter, Option<RunPlan>)>, OwnStart> {
    for attempt in 1..=OWN_ROUTER_ATTEMPTS {
        let Some((own, forwarded)) = own_router_for(plan, mode).map_err(OwnStart::Refused)? else {
            return Ok(None);
        };
        let cmd =
            zenoh_router(std::slice::from_ref(&own.endpoint), &[]).map_err(OwnStart::Failed)?;
        eprintln!(
            "nros {}: starting the zenoh router on {}",
            verb_word(plan.verb),
            own.endpoint
        );
        match start_router_on(
            group,
            "router",
            cmd,
            &own.endpoint,
            dir,
            Duration::from_secs(10),
        ) {
            RouterUp::Listening => return Ok(Some((own, forwarded))),
            RouterUp::Failed(e) => return Err(OwnStart::Failed(e)),
            RouterUp::Lost(why) => {
                let kept = format!("router-lost-{attempt}");
                if let Some(m) = group.member("router") {
                    m.name.clone_from(&kept);
                    let _ = m.child.kill();
                }
                let _ = std::fs::rename(dir.join("router.log"), dir.join(format!("{kept}.log")));
                eprintln!(
                    "nros {}: {why}; another process took the port, so trying another \
                     ({attempt} of {OWN_ROUTER_ATTEMPTS})",
                    verb_word(plan.verb)
                );
            }
        }
    }
    Err(OwnStart::Failed(format!(
        "the run's own zenoh router lost its port to another process \
         {OWN_ROUTER_ATTEMPTS} times (logs: {})",
        dir.display()
    )))
}

/// Whether the TCP socket listening on `port` belongs to process `pid`,
/// read from the procfs at `proc` (`/proc` outside tests).
///
/// `None` means this host cannot say: no procfs (macOS and the other
/// non-Linux hosts the CLI builds for have none, and a Linux container may
/// hide it), or nothing listens on the port now. The caller then takes the
/// port's answer as the router's and says so; `None` is never a loss.
fn tcp_listener_owned_by(proc: &Path, pid: u32, port: u16) -> Option<bool> {
    let mut inodes = Vec::new();
    let mut read_any = false;
    for table in ["net/tcp", "net/tcp6"] {
        if let Ok(text) = std::fs::read_to_string(proc.join(table)) {
            read_any = true;
            inodes.extend(listening_inodes_in(&text, port));
        }
    }
    if !read_any || inodes.is_empty() {
        return None;
    }
    let fds = std::fs::read_dir(proc.join(pid.to_string()).join("fd")).ok()?;
    let held = |target: &str| inodes.iter().any(|i| target == format!("socket:[{i}]"));
    Some(fds.flatten().any(|e| {
        std::fs::read_link(e.path())
            .ok()
            .is_some_and(|t| t.to_str().is_some_and(held))
    }))
}

/// The socket inodes in a `/proc/net/tcp{,6}` table that LISTEN (state
/// `0A`) on `port`.
fn listening_inodes_in(table: &str, port: u16) -> Vec<u64> {
    table
        .lines()
        .skip(1)
        .filter_map(|l| {
            let c: Vec<&str> = l.split_whitespace().collect();
            let local = u16::from_str_radix(c.get(1)?.rsplit(':').next()?, 16).ok()?;
            (local == port && *c.get(3)? == "0A")
                .then(|| c.get(9)?.parse().ok())
                .flatten()
        })
        .collect()
}

fn wait_for_tcp(port: u16, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    while Instant::now() < deadline {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Start `cmd` in the group as `name`, logging to `<run>/<name>.log`.
fn start_member(
    group: &mut ProcessGroup,
    name: &str,
    mut cmd: Command,
    run_dir: &Path,
) -> Result<(), String> {
    let log = std::fs::File::create(run_dir.join(format!("{name}.log")))
        .map_err(|e| format!("creating {name}.log: {e}"))?;
    let log2 = log.try_clone().map_err(|e| e.to_string())?;
    cmd.stdin(Stdio::null()).stdout(log).stderr(log2);
    group
        .spawn(name, cmd)
        .map_err(|e| format!("starting the {name}: {e}"))?;
    Ok(())
}

// ── The runner ──────────────────────────────────────────────────────────

/// A runner, found and checked.
#[derive(Debug, Clone)]
pub struct Runner {
    /// The runner name the plan gave.
    pub name: String,
    /// The executable.
    pub exe: PathBuf,
}

/// A runner package, resolved under the workspace's override policy, with
/// its built executable.
#[derive(Debug, Clone)]
pub struct LocatedRunner {
    /// The executable.
    pub exe: PathBuf,
    /// The providing package and its directory.
    pub package: String,
    /// The package directory.
    pub dir: PathBuf,
    /// The package it replaces, when the winner is a declared or allowed
    /// override.
    pub overrides: Option<cargo_nano_ros::extension_descriptor::OverrideNote>,
    /// What the policy had to say (an unused or stale declaration).
    pub warnings: Vec<String>,
}

/// Why a runner could not be located, with the verb's exit code: an override
/// nobody declared is a plan that does not resolve (3), a runner that is not
/// built or not found is the runner failing (2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocateError {
    /// RFC-0118 D2's code.
    pub code: u8,
    /// The message.
    pub message: String,
}

/// Find the plan's runner on the provider search path, under the workspace's
/// override policy (`[overrides]` plus `--allow-overriding`), and locate its
/// built executable. The one runner lookup the target verbs make: the
/// provider choice is `resolve_runner_with`'s, never a second copy of it.
///
/// # Errors
///
/// A [`LocateError`].
pub fn locate_runner(
    ws: &Path,
    nano_ros_root: Option<&Path>,
    name: &str,
    allowed: &[String],
    base_paths: &[PathBuf],
) -> Result<LocatedRunner, LocateError> {
    use cargo_nano_ros::extension_descriptor::{ExtensionResolveError, resolve_runner_with};
    let failed = |message: String| LocateError {
        code: exit::RUNNER_FAILED,
        message,
    };
    let policy = crate::provider_overrides::policy(ws, allowed).map_err(|e| LocateError {
        code: exit::PLAN_UNRESOLVED,
        message: format!("{e:#}"),
    })?;
    // The same source roots the implicit build walks (`--base-paths`), and
    // scanned with their origins, so the source-root duplicate rule applies
    // here as it does at the build edge (phase-527 W2d).
    // The implicit in-tree root narrows to its runner packages (phase-528 W5).
    let path = crate::cmd::ws::runner_search_path_for(ws, base_paths).map_err(|e| LocateError {
        code: exit::PLAN_UNRESOLVED,
        message: format!("{e:#}"),
    })?;
    let scan = cargo_nano_ros::provider_scan::scan_search_path(&path)
        .map_err(|e| failed(e.to_string()))?;
    let r = resolve_runner_with(&scan, name, &policy).map_err(|e| match e {
        ExtensionResolveError::Override(_) => LocateError {
            code: exit::PLAN_UNRESOLVED,
            message: format!("runner `{name}`: {e}"),
        },
        e => failed(format!("runner `{name}`: {e}")),
    })?;
    let dir = r.dir.canonicalize().unwrap_or(r.dir.clone());
    // The location ladder is shared with command dispatch (phase-527 W4).
    let exe = crate::builder::host_tool::locate_built(
        ws,
        nano_ros_root,
        &r.package,
        &dir,
        &r.bin,
        &format!("runner `{name}`"),
    )
    .map_err(failed)?;
    Ok(LocatedRunner {
        exe,
        package: r.package,
        dir,
        overrides: r.overrides,
        warnings: r.warnings,
    })
}

/// `--why`'s line about the source roots: which ones were searched, so a
/// `--base-paths` root, or a `package_paths` entry, outside the workspace is
/// visible (phase-527 W2d). Empty when every root is the workspace's own.
#[must_use]
pub fn why_source_roots(ws: &Path, base_paths: &[PathBuf]) -> String {
    let ws = ws.canonicalize().unwrap_or_else(|_| ws.to_path_buf());
    let Ok(roots) = crate::cmd::ws::source_roots(&ws, base_paths) else {
        return String::new();
    };
    if roots
        .roots
        .iter()
        .all(|r| r.origin == cargo_nano_ros::provider_scan::RootOrigin::Workspace)
    {
        return String::new();
    }
    let mut out = String::from("# source roots:\n");
    for r in &roots.roots {
        let outside = if r.path.starts_with(&ws) {
            ""
        } else {
            ", outside the workspace"
        };
        out.push_str(&format!(
            "#   {} ({}{outside})\n",
            r.path.display(),
            r.origin.label()
        ));
    }
    out
}

/// `--why`'s account of the runner: which package answers the plan's runner
/// name, and what it overrides. Lines start with `#`, so they ride on the
/// TOML plan as comments.
#[must_use]
pub fn why_runner(r: &Result<LocatedRunner, LocateError>, name: &str) -> String {
    match r {
        Ok(l) => {
            let mut out = format!(
                "# runner `{name}`: package `{}` at {} ({})\n",
                l.package,
                l.dir.display(),
                l.exe.display()
            );
            if let Some(o) = &l.overrides {
                out.push_str(&format!(
                    "# it overrides package `{}` at {} ({})\n",
                    o.shadowed_package,
                    o.shadowed_dir.display(),
                    o.status.label()
                ));
            }
            out
        }
        Err(e) => format!("# runner `{name}`: {}\n", e.message.replace('\n', "\n# ")),
    }
}

/// Ask the runner what it speaks and check it can run this plan.
///
/// # Errors
///
/// The runner did not answer, speaks no protocol in common with this nros,
/// or does not implement `verb`.
pub fn check_runner(exe: &Path, name: &str, verb: Verb) -> Result<Describe, String> {
    let out = Command::new(exe)
        .arg("describe")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("runner `{name}` ({}): {e}", exe.display()))?;
    if !out.status.success() {
        return Err(format!(
            "runner `{name}` ({}) failed `describe`: {}",
            exe.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let d = Describe::parse(&String::from_utf8_lossy(&out.stdout))
        .map_err(|e| format!("runner `{name}`: {e}"))?;
    d.negotiate(protocol::SUPPORTED)
        .map_err(|e| format!("runner `{name}`: {e}"))?;
    if !d.supports(verb) {
        return Err(format!(
            "runner `{name}` does not implement `{verb}` (it states {:?})",
            d.verbs.iter().map(|v| v.as_str()).collect::<Vec<_>>()
        ));
    }
    Ok(d)
}

// ── Executing ───────────────────────────────────────────────────────────

/// The trace file `--trace` asks for, absolute: the named file (against the
/// current directory), or `<image>.trace` in the run directory when no file
/// is named. `None` without `--trace`.
#[must_use]
pub fn trace_file(trace: Option<Option<&Path>>, run_dir: &Path, image: &str) -> Option<PathBuf> {
    let path = match trace? {
        None => run_dir.join(format!("{}.trace", safe_name(image))),
        Some(t) => t.to_path_buf(),
    };
    Some(if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|d| d.join(&path))
            .unwrap_or(path)
    })
}

/// The plan with the trace file on its semihosting command line, for a
/// guest that has one; `None` for a plan without semihosting.
///
/// A target has no environment, and opening a host file over semihosting on
/// a board with no debugger attached stops the core, so an image may only
/// open one when it is ASKED: `arg=nros-trace=<path>` on
/// `-semihosting-config`, which the image reads with the semihosting
/// command-line call. QEMU splits that option on commas and the guest's
/// command line on spaces, so a path holding either is refused.
pub fn with_trace_argument(plan: &RunPlan, path: &Path) -> Result<Option<RunPlan>, String> {
    let mut traced = plan.clone();
    match nros_orchestration_ir::target_exec::with_trace_file(
        &mut traced.args,
        &path.display().to_string(),
    ) {
        Ok(true) => Ok(Some(traced)),
        Ok(false) => Ok(None),
        Err(e) => Err(format!("`--trace`: {e}")),
    }
}

/// `--trace-from memory`'s plan and what its reader needs (GitHub #7073).
pub struct MemoryTrace {
    /// The plan with the monitor socket on QEMU's line.
    pub plan: RunPlan,
    socket: PathBuf,
    symbols: crate::cmd::trace_memory::RingSymbols,
    out: PathBuf,
    scratch: PathBuf,
}

/// The plan for a capture read from guest memory: refused unless the runner
/// is QEMU, the plan's icount stops the vCPU while the monitor runs a command
/// (RFC-0142 D7: a `pmemsave` is a snapshot only then), and the ELF has the
/// ring. QEMU's human monitor goes on a socket in the run directory.
pub fn memory_trace_plan(
    plan: &RunPlan,
    out: &Path,
    run_dir: &Path,
) -> Result<MemoryTrace, String> {
    use nros_orchestration_ir::target_exec::{IcountNeed, require_icount};
    if plan.runner.name != "qemu" {
        return Err(format!(
            "`--trace-from memory` reads guest memory through QEMU's monitor; this plan's \
             runner is `{}`. Use `--trace-from stream`",
            plan.runner.name
        ));
    }
    require_icount(&plan.args, IcountNeed::VcpuStoppedForMonitor)
        .map_err(|e| format!("`--trace-from memory`: {e}"))?;
    let elf = crate::cmd::run_plan::elf(plan).ok_or_else(|| {
        "`--trace-from memory` needs the image's ELF to find the ring; the plan names none"
            .to_string()
    })?;
    let symbols = crate::cmd::trace_memory::RingSymbols::from_elf(elf)
        .map_err(|e| format!("`--trace-from memory`: {e}"))?;
    // Not in the run directory: a Unix socket path is capped near 108 bytes
    // (`sun_path`), and a run directory under a deep checkout passes that, so
    // QEMU cannot bind it and exits. One per `nros run` process.
    let socket = std::env::temp_dir().join(format!("nros-qemu-{}.mon", std::process::id()));
    if socket.as_os_str().len() >= 100 {
        return Err(format!(
            "`--trace-from memory`: the QEMU monitor socket {} is too long a path for a \
             Unix socket; set TMPDIR to a shorter directory",
            socket.display()
        ));
    }
    let _ = std::fs::remove_file(&socket);
    let mut p = plan.clone();
    p.args.insert(
        "monitor".to_string(),
        format!("unix:{},server,nowait", socket.display()),
    );
    Ok(MemoryTrace {
        plan: p,
        socket,
        symbols,
        out: out.to_path_buf(),
        scratch: run_dir.join("trace-ring.bin"),
    })
}

/// The ring's reader, on a thread of its own while the run goes on.
pub struct MemoryPoller {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: std::thread::JoinHandle<eyre::Result<crate::cmd::trace_memory::ReadStats>>,
}

impl MemoryTrace {
    /// Start reading every `period`.
    #[must_use]
    pub fn spawn(self, period: Duration) -> MemoryPoller {
        use std::sync::atomic::Ordering;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::spawn(move || {
            let socket = self.socket.clone();
            let read = move || -> eyre::Result<crate::cmd::trace_memory::ReadStats> {
                let mut c = crate::cmd::trace_memory::Capture::start(
                    &self.socket,
                    self.symbols,
                    &self.out,
                    self.scratch,
                )?;
                while !flag.load(Ordering::Acquire) {
                    c.poll(false)?;
                    let until = Instant::now() + period;
                    while Instant::now() < until && !flag.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(5).min(period));
                    }
                }
                c.poll(true)?;
                Ok(c.total)
            };
            let r = read();
            // QEMU made the socket and leaves it behind when it exits.
            let _ = std::fs::remove_file(&socket);
            r
        });
        MemoryPoller { stop, handle }
    }
}

impl MemoryPoller {
    /// Read the ring a last time and stop.
    pub fn finish(self) -> eyre::Result<crate::cmd::trace_memory::ReadStats> {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        self.handle
            .join()
            .map_err(|_| eyre::eyre!("the trace reader panicked"))?
    }
}

/// Where a session writes its plan and logs: `<ws>/build/nros/run/<image>/`.
#[must_use]
pub fn run_dir(ws: &Path, image: &str) -> PathBuf {
    ws.join("build/nros/run").join(safe_name(image))
}

/// An image name as a file name: anything but `[A-Za-z0-9._-]` becomes `_`.
fn safe_name(image: &str) -> String {
    image
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Build the image through `nros build`, with the build's output on stderr so
/// stdout stays the console. The selection is the one the plan was resolved
/// from (`--workspace`, `--nano-ros-path` and the image as the user named
/// them), so the build and the plan agree on which image it is.
/// [`build_image`], or exit the verb with [`exit::RUNNER_FAILED`] naming why.
/// Called before a verb PLANS, since a plan reads what the build wrote.
pub fn build_or_exit(verb: &str, sel: &crate::cmd::run_plan::Selection, image: &str) {
    if let Err(e) = build_image(sel, image) {
        eprintln!("{verb}: {e}");
        exit_with(exit::RUNNER_FAILED);
    }
}

pub fn build_image(args: &crate::cmd::run_plan::Selection, image: &str) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| format!("locating nros: {e}"))?;
    let mut cmd = Command::new(me);
    // The arguments `select_target` planned with, so the build is of the
    // workspace (and the `--base-paths`) the plan was resolved against, and
    // of the image it resolved: the user's word may be a node name (RFC-0121
    // D5), which `nros build` does not take, so it is named the one way first.
    let (args, _) = crate::cmd::run_plan::name_target(args)?;
    cmd.arg("build").args(args.build_args());
    // `nros run -v` reaches the build it runs the way `-v` reaches cmake.
    if crate::build_notes::verbose() {
        cmd.env("NROS_VERBOSE", "1");
    }
    let stderr = io::stderr()
        .as_fd_dup()
        .map_err(|e| format!("duplicating stderr: {e}"))?;
    cmd.stdin(Stdio::null()).stdout(stderr);
    let status = cmd
        .status()
        .map_err(|e| format!("running nros build: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "building `{image}` with `nros build` failed ({status})"
        ))
    }
}

trait DupFd {
    fn as_fd_dup(&self) -> io::Result<Stdio>;
}

impl DupFd for io::Stderr {
    fn as_fd_dup(&self) -> io::Result<Stdio> {
        use std::os::fd::AsFd;
        Ok(Stdio::from(self.as_fd().try_clone_to_owned()?))
    }
}

fn workspace_of(args: &crate::cmd::run_plan::Args) -> PathBuf {
    let ws = args
        .workspace
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    ws.canonicalize().unwrap_or(ws)
}

fn exit_with(code: u8) -> ! {
    let _ = io::stdout().flush();
    std::process::exit(i32::from(code));
}

/// `nros run` on a resolved plan whose image [`build_or_exit`] already built
/// (the plan reads what that build wrote): [`execute`] it. Exits the process
/// with the verb's code.
///
/// # Errors
///
/// Never returns an error; every failure is an exit code (RFC-0118 D2).
pub fn execute_built(args: &crate::cmd::run_plan::Args, plan: &RunPlan) -> eyre::Result<()> {
    let ws = workspace_of(args);
    let nano_ros_root =
        crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &ws);
    exit_with(execute(
        plan,
        &Execution {
            ws: &ws,
            nano_ros_root: nano_ros_root.as_deref(),
            exec: &args.exec,
            runner: None,
        },
    ));
}

/// `nros run --plan <file>`: execute the plan as written. Nothing is resolved
/// and nothing is built; `--dry-run` prints it back.
///
/// # Errors
///
/// Never returns an error; every failure is an exit code (RFC-0118 D2).
pub fn run_plan_file(args: &crate::cmd::run_plan::Args, file: &Path) -> eyre::Result<()> {
    let mut plan = match RunPlan::read(file) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("nros run: {e}");
            exit_with(exit::PLAN_UNRESOLVED);
        }
    };
    if plan.verb != Verb::Run {
        eprintln!(
            "nros run: {} is a `{}` plan; `nros run` executes `run` plans",
            file.display(),
            plan.verb
        );
        exit_with(exit::PLAN_UNRESOLVED);
    }
    if !args.passthrough.is_empty() {
        plan.passthrough = args.passthrough.clone();
    }
    if let Some(p) = &args.exec.prefix {
        plan.args.insert("prefix".into(), p.clone());
    }
    if args.dry_run {
        print!(
            "{}",
            crate::cmd::run_plan::render_plan_text(&plan, args.why, args.json)
        );
        return Ok(());
    }
    let ws = workspace_of(args);
    let nano_ros_root =
        crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &ws);
    exit_with(execute(
        &plan,
        &Execution {
            ws: &ws,
            nano_ros_root: nano_ros_root.as_deref(),
            exec: &args.exec,
            runner: None,
        },
    ));
}

/// The plan's console command, split into words and expanded from the plan
/// (RFC-0118 D5 placeholders), or `None` when the runner owns the console.
///
/// # Errors
///
/// An unclosed quote, an unknown placeholder or one the plan does not carry.
pub fn console_command(plan: &RunPlan) -> Result<Option<Vec<String>>, String> {
    let Some(template) = plan.console.command.as_deref() else {
        return Ok(None);
    };
    let words = nros_extension::runner::split_words(template)
        .map_err(|e| format!("the console command: {e}"))?;
    let words = words
        .iter()
        .map(|w| {
            plan.expand(w)
                .map_err(|e| format!("the console command `{template}`: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if words.is_empty() {
        return Err("the console command is empty".to_string());
    }
    Ok(Some(words))
}

/// The verb a plan's verb is spelled as on the command line.
#[must_use]
pub fn verb_word(v: Verb) -> &'static str {
    match v {
        Verb::Run => "run",
        Verb::Flash => "flash",
        Verb::Console => "monitor",
    }
}

/// The last `n` lines of a text file (lossy), oldest first.
fn last_lines(path: &Path, n: usize) -> Vec<String> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|l| l.trim_end_matches('\r').to_string())
        .collect()
}

/// What [`execute`] needs besides the plan.
#[derive(Debug, Clone)]
pub struct Execution<'a> {
    /// The workspace root (for the run directory and the runner lookup).
    pub ws: &'a Path,
    /// The nano-ros checkout, when there is one.
    pub nano_ros_root: Option<&'a Path>,
    /// The flags.
    pub exec: &'a ExecArgs,
    /// The runner, already located (tests pass a fake). `None`: look it up.
    pub runner: Option<PathBuf>,
}

/// Where a run's console goes besides its `console.log`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleSink {
    /// The verb's stdout, as `nros run` streams it, and the verdict line and
    /// the console's last lines on stderr.
    Terminal,
    /// Only the log: the caller reports the run itself (`nros test` prints
    /// one line per test).
    LogOnly,
}

/// What executing a plan came to: the verb's exit code, and for a run that
/// started, how it ended, how long it took, and its console log.
#[derive(Debug)]
pub struct Report {
    /// The verb's exit code.
    pub code: u8,
    /// How the session ended. `None`: it never started (`detail` says why).
    pub outcome: Option<Outcome>,
    /// The expectation the run was graded against, when it had one.
    pub expect: Option<Expect>,
    /// From the start of the session to its end.
    pub elapsed: Duration,
    /// The console log (or the flash log), when the run got that far.
    pub log: Option<PathBuf>,
    /// One line saying how it ended: the verdict, or why it never started.
    pub detail: String,
    /// `--router own` chosen by default could not isolate this run, and why:
    /// it shared whatever router answered as `auto` does.
    pub not_isolated: Option<String>,
}

/// Execute a resolved plan and return the verb's exit code (RFC-0118 D2).
pub fn execute(plan: &RunPlan, x: &Execution<'_>) -> u8 {
    execute_report(plan, x, ConsoleSink::Terminal).code
}

/// [`execute`], returning how the run ended rather than only its code.
pub fn execute_report(plan: &RunPlan, x: &Execution<'_>, sink: ConsoleSink) -> Report {
    execute_report_gated(plan, x, sink, None)
}

// Issue 3047 -- `nros flash --monitor` opened the console after the flasher
// exited, by which time the post-flash reset had printed the boot lines.
/// When a console opened before a flash may start being graded: pending
/// until the flash ends, then open (it succeeded) or shut (it failed).
#[derive(Debug, Default)]
pub struct Gate(std::sync::Mutex<Option<bool>>);

impl Gate {
    /// The flash succeeded: grade from now.
    pub fn open(&self) {
        if let Ok(mut g) = self.0.lock() {
            *g = Some(true);
        }
    }

    /// The flash failed: stop the console.
    pub fn shut(&self) {
        if let Ok(mut g) = self.0.lock() {
            *g = Some(false);
        }
    }

    /// `None` while pending.
    #[must_use]
    pub fn state(&self) -> Option<bool> {
        self.0.lock().ok().and_then(|g| *g)
    }
}

/// [`execute_report`], with the console's grading held behind `gate`.
///
/// The target starts at once and its console is captured to the log and
/// queued for grading from the first byte; the grading (and `--timeout`'s
/// clock) starts only when the gate opens, so a line printed while the gate
/// was pending is graded then, and the time a flash takes is not the
/// console's. A shut gate stops the target and reports a failure. The plan
/// is written as `console-plan.json`, beside the flash's own `plan.json`.
pub fn execute_report_gated(
    plan: &RunPlan,
    x: &Execution<'_>,
    sink: ConsoleSink,
    gate: Option<&Gate>,
) -> Report {
    let terminal = sink == ConsoleSink::Terminal;
    let fail = |code: u8, msg: &str| {
        if terminal {
            eprintln!("nros {}: {msg}", verb_word(plan.verb));
        }
        Report {
            code,
            outcome: None,
            expect: None,
            elapsed: Duration::ZERO,
            log: None,
            detail: msg.to_string(),
            not_isolated: None,
        }
    };
    let grade = match x.exec.grade.grade() {
        Ok(g) => g,
        Err(e) => return fail(exit::PLAN_UNRESOLVED, &e),
    };
    let settle = match x.exec.grade.settle() {
        Ok(s) => s,
        Err(e) => return fail(exit::PLAN_UNRESOLVED, &e),
    };
    let hold = match x.exec.grade.hold() {
        Ok(h) => h,
        Err(e) => return fail(exit::PLAN_UNRESOLVED, &e),
    };
    let expect = grade.expect.clone();
    let timeout = match x.exec.timeout() {
        Ok(t) => t,
        Err(e) => return fail(exit::PLAN_UNRESOLVED, &e),
    };
    let mode = match RouterMode::parse(&x.exec.router) {
        Ok(m) => m,
        Err(e) => return fail(exit::PLAN_UNRESOLVED, &e),
    };
    let exe = match &x.runner {
        Some(p) => p.clone(),
        None => match locate_runner(
            x.ws,
            x.nano_ros_root,
            &plan.runner.name,
            &x.exec.allow_overriding,
            &x.exec.sources.base_paths,
        ) {
            Ok(l) => {
                for w in &l.warnings {
                    eprintln!("nros {}: warning: {w}", verb_word(plan.verb));
                }
                if let Some(o) = &l.overrides {
                    eprintln!(
                        "nros {}: runner `{}` is package `{}`, overriding `{}` ({})",
                        verb_word(plan.verb),
                        plan.runner.name,
                        l.package,
                        o.shadowed_package,
                        o.status.label()
                    );
                }
                l.exe
            }
            Err(e) => return fail(e.code, &e.message),
        },
    };
    if let Err(e) = check_runner(&exe, &plan.runner.name, plan.verb) {
        return fail(exit::RUNNER_FAILED, &e);
    }

    // Issue 3045: `--router own` picks the run's own router port before the
    // plan is written, because an emulator reaches that router through a
    // guest forward the plan's QEMU line carries. Asked for, a run that
    // cannot be isolated is refused; chosen by default (`nros test`), it is
    // served as `auto` serves it, and the report says it was not isolated.
    let dir = run_dir(x.ws, &plan.image);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail(
            exit::RUNNER_FAILED,
            &format!("creating {}: {e}", dir.display()),
        );
    }
    ts::install_interrupt_handler();
    let mut group = ProcessGroup::new();
    // GitHub #7046: the run's own router starts here, before the plan is
    // written, because the port is only known once a router holds it.
    let mut own: Option<OwnRouter> = None;
    let mut not_isolated: Option<String> = None;
    let forwarded;
    let plan: &RunPlan = if mode == RouterMode::Own {
        match start_own_router(plan, &mode, &mut group, &dir) {
            Ok(None) => plan,
            Ok(Some((o, p))) => {
                own = Some(o);
                match p {
                    Some(p) => {
                        forwarded = p;
                        &forwarded
                    }
                    None => plan,
                }
            }
            Err(OwnStart::Failed(e)) => return fail(exit::RUNNER_FAILED, &e),
            Err(OwnStart::Refused(why)) if x.exec.own_is_default => {
                eprintln!(
                    "nros {}: NOT isolated: {why}; serving the link as `--router auto` does",
                    verb_word(plan.verb)
                );
                not_isolated = Some(why);
                plan
            }
            Err(OwnStart::Refused(why)) => {
                return fail(
                    exit::PLAN_UNRESOLVED,
                    &format!(
                        "`--router own`: {why}. Pass `--router auto` to share the router \
                         already serving that address"
                    ),
                );
            }
        }
    } else {
        plan
    };

    // GitHub #7073 -- where the image streams its trace ring. A file left by
    // an earlier run is removed first, so what is there afterwards is this
    // run's. A semihosting guest has no environment, so it is told on
    // semihosting's command line instead (`with_trace_argument`).
    let trace_out = trace_file(
        x.exec.trace.as_ref().map(|t| t.as_deref()),
        &dir,
        &plan.image,
    );
    let traced;
    // GitHub #7073 -- `--trace-from memory`: the host reads the ring.
    let memory_trace = match (&trace_out, x.exec.trace_from) {
        (Some(t), TraceFrom::Memory) => match memory_trace_plan(plan, t, &dir) {
            Ok(m) => Some(m),
            Err(e) => return fail(exit::PLAN_UNRESOLVED, &e),
        },
        (None, TraceFrom::Memory) => {
            return fail(
                exit::PLAN_UNRESOLVED,
                "`--trace-from memory` reads a capture for `--trace`; pass `--trace` too",
            );
        }
        _ => None,
    };
    let plan: &RunPlan = match (&trace_out, &memory_trace) {
        (Some(t), Some(m)) => {
            let _ = std::fs::remove_file(t);
            traced = m.plan.clone();
            &traced
        }
        (Some(t), None) => {
            let _ = std::fs::remove_file(t);
            match with_trace_argument(plan, t) {
                Ok(Some(p)) => {
                    traced = p;
                    &traced
                }
                Ok(None) => plan,
                Err(e) => return fail(exit::PLAN_UNRESOLVED, &e),
            }
        }
        (None, _) => plan,
    };

    let plan_path = dir.join(if gate.is_some() {
        "console-plan.json"
    } else {
        "plan.json"
    });
    if let Err(e) = plan.write(&plan_path) {
        return fail(
            exit::RUNNER_FAILED,
            &format!("writing {}: {e}", plan_path.display()),
        );
    }
    // A flash's output is not the console: it gets a log of its own, so the
    // console a `--monitor` opens next starts its `console.log` clean.
    let log_name = if plan.verb == Verb::Flash {
        "flash.log"
    } else {
        "console.log"
    };
    let log = match std::fs::File::create(dir.join(log_name)) {
        Ok(f) => f,
        Err(e) => return fail(exit::RUNNER_FAILED, &format!("creating {log_name}: {e}")),
    };

    let started = Instant::now();
    let mut required = Vec::new();

    // ---- the host side of the link, when it can start first -------------
    let side = host_side(plan, &mode);
    match &side {
        HostSide::Unstated(why) => return fail(exit::PLAN_UNRESOLVED, why),
        HostSide::Nothing(why) => {
            if plan.link.is_some() {
                eprintln!("nros {}: starting no router ({why})", verb_word(plan.verb));
            }
        }
        HostSide::ZenohListen(endpoint) => 'router: {
            if own.is_some() {
                // Started, and holding its port, before the plan was written.
                required.push("router".to_string());
                break 'router;
            }
            let (listen, connect) = match plan_router(endpoint) {
                Ok(RouterStart::Reuse(at)) => {
                    eprintln!(
                        "nros {}: reusing the zenoh router already listening on {at} (it \
                         answered a zenoh handshake as a router); starting none",
                        verb_word(plan.verb)
                    );
                    break 'router;
                }
                Ok(RouterStart::Start { listen, connect }) => (listen, connect),
                Err(e) => return fail(exit::RUNNER_FAILED, &e),
            };
            let cmd = match zenoh_router(&listen, &connect) {
                Ok(c) => c,
                Err(e) => return fail(exit::RUNNER_FAILED, &e),
            };
            eprintln!(
                "nros {}: starting the zenoh router on {endpoint}",
                verb_word(plan.verb)
            );
            match start_router_on(
                &mut group,
                "router",
                cmd,
                endpoint,
                &dir,
                Duration::from_secs(10),
            ) {
                RouterUp::Listening => {}
                RouterUp::Lost(e) | RouterUp::Failed(e) => {
                    return fail(exit::RUNNER_FAILED, &e);
                }
            }
            required.push("router".to_string());
        }
        HostSide::XrceAgent(args) => {
            let cmd = match xrce_agent(args, x.nano_ros_root) {
                Ok(c) => c,
                Err(e) => return fail(exit::RUNNER_FAILED, &e),
            };
            eprintln!(
                "nros {}: starting the XRCE agent ({})",
                verb_word(plan.verb),
                args.join(" ")
            );
            if let Err(e) = start_member(&mut group, "agent", cmd, &dir) {
                return fail(exit::RUNNER_FAILED, &e);
            }
            std::thread::sleep(Duration::from_millis(300));
            required.push("agent".to_string());
        }
        HostSide::AfterLink { .. } => {}
    }

    // ---- the runner --------------------------------------------------------
    let mut cmd = Command::new(&exe);
    cmd.arg(plan.verb.as_str())
        .arg("--plan")
        .arg(&plan_path)
        // The target is not in the terminal's foreground group, so it must
        // not read the terminal (it would stop on SIGTTIN).
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let RouterMode::External(l) = &mode {
        cmd.env("NROS_LOCATOR", l);
    }
    // GitHub #7073 -- a host image streams its trace ring to this file.
    if let (Some(t), None) = (&trace_out, &memory_trace) {
        cmd.env("NROS_TRACE_OUT", t);
    }
    if let Some(o) = own.as_ref().filter(|o| o.image_env) {
        cmd.env("NROS_LOCATOR", &o.endpoint);
    }
    // A stated console command attaches the console instead of the runner
    // (`[board.console] command`): its stdout is what is graded and logged,
    // and the runner's own stdout becomes a diagnostic on stderr.
    let console_cmd = match console_command(plan) {
        Ok(c) => c,
        Err(e) => return fail(exit::PLAN_UNRESOLVED, &e),
    };
    let (tx, rx) = ts::channel();
    // RFC-0118 D9 -- a fault line's addresses, looked up in `--elf`, else in
    // the image's own ELF.
    let faults = || {
        crate::fault_lines::FaultLines::new(crate::fault_lines::ElfSource::resolve(
            x.exec.elf.as_deref(),
            plan.artifacts.get("elf").map(PathBuf::as_path),
        ))
    };
    let mut log = Some(log);
    let mut consoles = Vec::new();
    // A compact-log image's records are decoded before anything reads the
    // console: the echo, the log and the `--expect` grading all see text.
    // The table comes from `--elf`, else the image's own ELF, as a fault's does.
    let table = crate::compact_log::table_for(
        x.exec
            .elf
            .as_deref()
            .or_else(|| crate::cmd::run_plan::elf(plan)),
    );
    let decoded = |r| crate::compact_log::Decoding::new(r, table.clone());
    let chains = group.chain_log();
    match group.spawn("runner", cmd) {
        Ok(m) => {
            let out = m.child.stdout.take().expect("piped");
            let err = m.child.stderr.take().expect("piped");
            if console_cmd.is_some() {
                let (side_tx, _side_rx) = ts::channel();
                ts::spawn_console(
                    decoded(out),
                    Box::new(io::stderr()),
                    None,
                    ts::Grade::default(),
                    side_tx,
                );
            } else {
                consoles.push(ts::spawn_console_with_faults(
                    decoded(out),
                    console_out(sink),
                    log.take(),
                    grade.clone(),
                    tx.clone(),
                    Some(faults()),
                ));
            }
            ts::spawn_stderr(err, tx.clone(), chains);
        }
        Err(e) => {
            return fail(
                exit::RUNNER_FAILED,
                &format!(
                    "starting runner `{}` ({}): {e}",
                    plan.runner.name,
                    exe.display()
                ),
            );
        }
    }

    if let Some(words) = console_cmd {
        let mut c = Command::new(&words[0]);
        c.args(&words[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        match group.spawn("console", c) {
            Ok(m) => {
                let out = m.child.stdout.take().expect("piped");
                consoles.push(ts::spawn_console_with_faults(
                    decoded(out),
                    console_out(sink),
                    log.take(),
                    grade.clone(),
                    tx,
                    Some(faults()),
                ));
                required.push("console".to_string());
            }
            Err(e) => {
                return fail(
                    exit::RUNNER_FAILED,
                    &format!("starting the console command `{}`: {e}", words.join(" ")),
                );
            }
        }
    } else {
        drop(tx);
    }

    // GitHub #7073 -- the ring's reader, once QEMU is starting.
    let poller = memory_trace.map(|m| {
        m.spawn(Duration::from_millis(
            x.exec.trace_poll_ms.unwrap_or(TRACE_POLL_DEFAULT_MS).max(1),
        ))
    });

    // Issue 3047 -- the console is running and captured; grade it from the
    // moment the flash ends well.
    let watch_from = match gate {
        None => started,
        Some(g) => loop {
            if ts::interrupted() {
                group.teardown(ts::TEARDOWN_GRACE);
                return fail(ts::INTERRUPTED, "interrupted");
            }
            match g.state() {
                Some(true) => break Instant::now(),
                Some(false) => {
                    group.teardown(ts::TEARDOWN_GRACE);
                    return fail(exit::RUNNER_FAILED, "the flash failed; the console stopped");
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        },
    };
    let mut session = Session::new(group, "runner", timeout);
    session.required = required;
    session.settle = settle;
    session.hold = hold;
    let nano_ros_root = x.nano_ros_root.map(Path::to_path_buf);
    let mut linked = false;
    let outcome = session.watch(&rx, watch_from, |endpoint, s| {
        let HostSide::AfterLink { zenoh, options } = &side else {
            return Ok(());
        };
        if linked {
            return Ok(());
        }
        linked = true;
        let (name, cmd) = if *zenoh {
            let ep = if options.is_empty() {
                format!("serial/{endpoint}")
            } else {
                format!("serial/{endpoint}#{options}")
            };
            // The pty is the runner's, made for this run, so no router
            // already holds it; only the extra host endpoint can be taken.
            let (listen, connect) = match plan_router(&ep)? {
                RouterStart::Start { listen, connect } => (listen, connect),
                RouterStart::Reuse(at) => (vec![ep.clone()], vec![at]),
            };
            match connect.first() {
                Some(at) => eprintln!(
                    "nros {}: starting the zenoh router on {ep}, connected to the zenoh \
                     router already listening on {at} (it answered a zenoh handshake as a \
                     router), which host nodes reach",
                    verb_word(plan.verb)
                ),
                None => eprintln!(
                    "nros {}: starting the zenoh router on {ep}",
                    verb_word(plan.verb)
                ),
            }
            ("router", zenoh_router(&listen, &connect)?)
        } else {
            let baud = options
                .split('&')
                .find_map(|kv| kv.strip_prefix("baudrate="))
                .unwrap_or("115200")
                .to_string();
            let args = vec![
                "serial".into(),
                "--dev".into(),
                endpoint.to_string(),
                "-b".into(),
                baud,
            ];
            eprintln!(
                "nros {}: starting the XRCE agent ({})",
                verb_word(plan.verb),
                args.join(" ")
            );
            ("agent", xrce_agent(&args, nano_ros_root.as_deref())?)
        };
        start_member(&mut s.group, name, cmd, &dir)?;
        s.required.push(name.to_string());
        Ok(())
    });
    // GitHub #7073 -- the last read of the ring, while QEMU still answers.
    let memory_read = poller.map(MemoryPoller::finish);
    session.group.teardown(ts::TEARDOWN_GRACE);
    // The group is gone, so the console pipe is at its end: let the tee write
    // the last bytes (what a stopped target printed on its way out) before the
    // process exits, bounded in case something outside the group holds it.
    let drained = Instant::now();
    while consoles.iter().any(|h| !h.is_finished()) && drained.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let code = outcome.exit_code(expect.is_some());
    let elapsed = started.elapsed();
    // The verdict line reads in the timeout's own frame: from the moment
    // grading began (the flash's end, for a console opened before it), so
    // "timed out after 10.0 s" means the 10 s `--timeout` it names.
    let line = outcome.describe(expect.as_ref(), watch_from.elapsed());
    let report = Report {
        code,
        outcome: None,
        expect: expect.clone(),
        elapsed,
        log: Some(dir.join(log_name)),
        detail: line.clone(),
        not_isolated: not_isolated.clone(),
    };
    if !terminal {
        return Report {
            outcome: Some(outcome),
            ..report
        };
    }
    let _ = io::stdout().flush();
    eprintln!(
        "nros {}: {line} ({}: {})",
        verb_word(plan.verb),
        log_name,
        dir.join(log_name).display()
    );
    // An unmet expectation: the last console lines, on stderr, for a reader
    // whose stdout went to a file or a pipe.
    if grade.grades() && code != exit::SUCCESS {
        let tail = last_lines(&dir.join(log_name), 10);
        if !tail.is_empty() {
            eprintln!("nros {}: the console's last lines:", verb_word(plan.verb));
            for l in tail {
                eprintln!("  | {l}");
            }
        }
    }
    match &memory_read {
        Some(Ok(s)) => eprintln!(
            "nros {}: trace read from guest memory: {} event(s) written, {} recorded, {} lost",
            verb_word(plan.verb),
            s.written,
            s.records,
            s.lost
        ),
        Some(Err(e)) => eprintln!(
            "nros {}: trace read from guest memory stopped: {e}",
            verb_word(plan.verb)
        ),
        None => {}
    }
    if let Some(t) = &trace_out {
        if t.is_file() {
            eprintln!("nros {}: trace: {}", verb_word(plan.verb), t.display());
        } else {
            eprintln!(
                "nros {}: no trace was written to {} -- was the image built with \
                 `trace.callbacks`, and does its board capture one?",
                verb_word(plan.verb),
                t.display()
            );
        }
    }
    if let Outcome::MemberDied { name, .. } = &outcome {
        eprintln!(
            "nros {}: the {name}'s log: {}",
            verb_word(plan.verb),
            dir.join(format!("{name}.log")).display()
        );
    }
    Report {
        outcome: Some(outcome),
        ..report
    }
}

/// The console's second destination: the verb's stdout, or nowhere.
fn console_out(sink: ConsoleSink) -> Box<dyn Write + Send> {
    match sink {
        ConsoleSink::Terminal => Box::new(io::stdout()),
        ConsoleSink::LogOnly => Box::new(io::sink()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Issue 3111.
    /// `--ready-expect` is an expectation and holds; `--ready-file` needs an
    /// expectation and holds; neither combines with `--settle`.
    #[test]
    fn the_ready_flags_hold_and_refuse_settle() {
        use clap::Parser;
        #[derive(clap::Parser, Debug)]
        struct Cli {
            #[command(flatten)]
            grade: GradeArgs,
        }
        let parse =
            |args: &[&str]| Cli::try_parse_from(std::iter::once("t").chain(args.iter().copied()));

        assert!(
            parse(&["--ready-file", "r"]).is_err(),
            "a ready file with no expectation says nothing about when"
        );
        let g = parse(&["--ready-expect", "island ready"]).unwrap().grade;
        assert!(g.hold().unwrap().is_some());
        assert!(g.grade().unwrap().expect.is_some(), "it is the expectation");
        let g = parse(&["--expect", "up", "--ready-file", "r"])
            .unwrap()
            .grade;
        let hold = g.hold().unwrap().expect("a ready file holds");
        assert_eq!(hold.ready_file.as_deref(), Some(Path::new("r")));
        let g = parse(&["--expect", "up"]).unwrap().grade;
        assert!(
            g.hold().unwrap().is_none(),
            "a plain expectation still stops"
        );
        let g = parse(&["--ready-expect", "up", "--settle", "2"])
            .unwrap()
            .grade;
        assert!(g.hold().is_err(), "a hold waits for a stop, not a window");
    }

    // RFC-0146 D2.
    /// A `[image.<id>.test]` table lowers to exactly what its
    /// flags would fill, so a key and its flag cannot mean different things.
    #[test]
    fn a_test_table_lowers_to_the_grading_its_flags_fill() {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            grade: GradeArgs,
        }
        let flags = <Cli as clap::Parser>::try_parse_from([
            "nros",
            "--expect",
            "Publishing: 'Hello World: 1'",
            "--expect-regex",
            "count=[0-9]+",
            "--forbid",
            "panicked",
            "--forbid-regex",
            "ERR(OR)?",
            "--settle",
            "0.5",
        ])
        .expect("the flags parse")
        .grade;
        let test: nros_orchestration_ir::image_test::ImageTest = toml::from_str(
            "expect = [\"Publishing: 'Hello World: 1'\"]\nexpect_regex = [\"count=[0-9]+\"]\n\
             forbid = [\"panicked\"]\nforbid_regex = [\"ERR(OR)?\"]\nsettle = 0.5\n",
        )
        .expect("the table parses");
        let table = GradeArgs::from_test("linux", &test).expect("it lowers");
        assert_eq!(table.expect, flags.expect);
        assert_eq!(table.expect_regex, flags.expect_regex);
        assert_eq!(table.forbid, flags.forbid);
        let src = |v: &[regex::Regex]| v.iter().map(|r| r.as_str().to_owned()).collect::<Vec<_>>();
        assert_eq!(src(&table.forbid_regex), src(&flags.forbid_regex));
        assert_eq!(table.settle, flags.settle);
        assert_eq!(table.settle().unwrap(), Some(Duration::from_millis(500)));
        assert!(table.grade().is_ok());
    }

    /// `--expect` and `--expect-regex` mix, as their help says; `--settle`
    /// still needs one of them.
    #[test]
    fn expect_and_expect_regex_mix_and_settle_needs_an_expectation() {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            grade: GradeArgs,
        }
        let parse = |args: &[&str]| {
            <Cli as clap::Parser>::try_parse_from(
                std::iter::once("nros").chain(args.iter().copied()),
            )
        };
        let g = parse(&["--expect", "a", "--expect", "b", "--expect-regex", "c+"])
            .expect("the documented mix parses")
            .grade;
        assert_eq!(g.expect, ["a", "b"]);
        assert_eq!(g.expect_regex, ["c+"]);
        assert!(parse(&["--settle", "1"]).is_err());
        assert!(parse(&["--expect-regex", "c", "--settle", "1"]).is_ok());
    }

    #[test]
    fn a_test_table_pattern_that_is_not_a_regex_is_refused_naming_its_key() {
        for (text, key) in [
            ("expect_regex = [\"(\"]\n", "expect_regex"),
            ("expect = [\"x\"]\nforbid_regex = [\"[\"]\n", "forbid_regex"),
        ] {
            let test: nros_orchestration_ir::image_test::ImageTest =
                toml::from_str(text).expect("the table parses");
            let e = GradeArgs::from_test("a", &test).unwrap_err();
            assert!(
                e.contains("[image.a.test]") && e.contains(key) && e.contains("regular expression"),
                "{e}"
            );
        }
    }
    use nros_extension::plan::{Console, ConsoleKind, RunnerRef, Target};
    use std::collections::BTreeMap;

    fn plan(host: bool, link: Option<Link>) -> RunPlan {
        RunPlan {
            protocol: 1,
            image: "talker".into(),
            artifacts: BTreeMap::new(),
            build_dir: None,
            verb: Verb::Run,
            runner: RunnerRef {
                package: "nros_runner_fake".into(),
                name: "fake".into(),
            },
            target: Target {
                emulator: (!host).then(|| "qemu:mps2-an385".into()),
                host,
                flasher: None,
            },
            console: Console {
                kind: ConsoleKind::Stdio,
                port: None,
                baud: None,
                command: None,
            },
            link,
            args: BTreeMap::new(),
            tools: BTreeMap::new(),
            passthrough: Vec::new(),
            prepare: Vec::new(),
            provenance: BTreeMap::new(),
        }
    }

    /// A link whose RMW `rmw` declares `peer` (the name is a label only:
    /// issue 2381 keys the decision on the peer).
    fn link(kind: LinkKind, locator: &str, rmw: &str, peer: HostPeer) -> Option<Link> {
        Some(Link {
            kind,
            locator: locator.into(),
            rmw: Some(rmw.into()),
            host_peer: Some(peer),
        })
    }

    fn declared(peer: HostPeer) -> DeclaredPeer {
        Ok((peer, "rmw `test` (test)".into()))
    }

    /// GitHub #7073 -- a semihosting guest is told the trace file on its
    /// command line; a plan without semihosting is unchanged, and a path QEMU
    /// cannot carry is refused.
    /// GitHub #7073 -- a capture read from guest memory is refused unless
    /// the runner is QEMU, the plan's icount stops the vCPU for the monitor,
    /// and the ELF holds the ring; each refusal names what is missing.
    #[test]
    fn a_memory_trace_is_refused_where_it_cannot_be_a_snapshot() {
        let dir = Path::new("/r");
        let mut p = plan(false, None);
        let e = memory_trace_plan(&p, Path::new("/r/t"), dir).err().unwrap();
        assert!(e.contains("runner is `fake`"), "{e}");
        p.runner.name = "qemu".into();
        let e = memory_trace_plan(&p, Path::new("/r/t"), dir).err().unwrap();
        assert!(e.contains("icount"), "{e}");
        p.args.insert("icount".into(), "off".into());
        let e = memory_trace_plan(&p, Path::new("/r/t"), dir).err().unwrap();
        assert!(e.contains("icount"), "{e}");
        p.args.insert("icount".into(), "shift=auto".into());
        let e = memory_trace_plan(&p, Path::new("/r/t"), dir).err().unwrap();
        assert!(e.contains("ELF"), "{e}");
        // An ELF built without the ring: this test binary itself.
        let me = std::env::current_exe().unwrap();
        p.artifacts.insert("elf".into(), me);
        let e = memory_trace_plan(&p, Path::new("/r/t"), dir).err().unwrap();
        assert!(e.contains("nros_trace_ring"), "{e}");
    }

    #[test]
    fn a_semihosting_plan_carries_the_trace_file() {
        let mut p = plan(false, None);
        assert_eq!(
            with_trace_argument(&p, Path::new("/r/t.trace"))
                .unwrap()
                .map(|_| ()),
            None
        );
        p.args
            .insert("semihosting".into(), "enable=on,target=native".into());
        let t = with_trace_argument(&p, Path::new("/r/t.trace"))
            .unwrap()
            .unwrap();
        assert_eq!(
            t.args["semihosting"],
            "enable=on,target=native,arg=nros,arg=nros-trace=/r/t.trace"
        );
        assert!(with_trace_argument(&p, Path::new("/r/a b.trace")).is_err());
        assert!(with_trace_argument(&p, Path::new("/r/a,b.trace")).is_err());
    }

    /// GitHub #7073 -- `--trace` alone puts the trace beside the run's logs;
    /// a named file is made absolute, since the runner may not share our
    /// current directory.
    #[test]
    fn the_trace_file_defaults_beside_the_logs() {
        let run = Path::new("/ws/build/nros/run/demo_bringup_linux");
        assert_eq!(trace_file(None, run, "demo_bringup:linux"), None);
        assert_eq!(
            trace_file(Some(None), run, "demo_bringup:linux"),
            Some(run.join("demo_bringup_linux.trace"))
        );
        assert_eq!(
            trace_file(Some(Some(Path::new("/tmp/t.nrtr"))), run, "x"),
            Some(PathBuf::from("/tmp/t.nrtr"))
        );
        let rel = trace_file(Some(Some(Path::new("t.nrtr"))), run, "x").unwrap();
        assert!(
            rel.is_absolute() && rel.ends_with("t.nrtr"),
            "{}",
            rel.display()
        );
    }

    #[test]
    fn router_switch_parses() {
        assert_eq!(RouterMode::parse("auto"), Ok(RouterMode::Auto));
        assert_eq!(RouterMode::parse("none"), Ok(RouterMode::None));
        assert_eq!(RouterMode::parse("own"), Ok(RouterMode::Own));
        assert_eq!(
            RouterMode::parse("tcp/10.0.0.5:7447"),
            Ok(RouterMode::External("tcp/10.0.0.5:7447".into()))
        );
        assert!(RouterMode::parse("router=tcp/x:1").is_err());
        assert!(RouterMode::parse("bogus").is_err());
    }

    #[test]
    fn a_qemu_user_image_shares_the_host_network() {
        let plan = |target: &str| {
            RunPlan::from_json(&format!(
                r#"{{"image":"i","verb":"run","runner":{{"package":"p","name":"n"}},
                "target":{target},"console":{{"kind":"stdio"}},"artifacts":{{"elf":"/b/x"}}}}"#
            ))
            .unwrap()
        };
        assert!(shares_host_network(&plan(r#"{"host":true}"#)));
        assert!(shares_host_network(&plan(
            r#"{"emulator":"qemu-user:aarch64"}"#
        )));
        assert!(!shares_host_network(&plan(
            r#"{"emulator":"qemu:mps2-an385"}"#
        )));
    }

    #[test]
    fn a_board_with_no_link_whose_rmw_needs_a_router_is_said_aloud() {
        let zenoh: DeclaredPeer = Ok((HostPeer::ZenohRouter, "index".into()));
        let note = missing_link_note(&plan(false, None), Some("zenoh"), &zenoh)
            .expect("a board with no link needing a router is said");
        assert!(
            note.contains("zenoh router") && note.contains("locator"),
            "{note}"
        );
        let id = regex::Regex::new(r"(?i)\b(issue|phase|rfc)[ -]?\d").unwrap();
        assert!(!id.is_match(&note), "{note}");
        let agent: DeclaredPeer = Ok((HostPeer::XrceAgent, "index".into()));
        assert!(
            missing_link_note(&plan(false, None), Some("xrce"), &agent)
                .is_some_and(|n| n.contains("XRCE agent"))
        );
    }

    #[test]
    fn no_note_with_a_link_for_a_host_process_or_an_rmw_needing_nothing() {
        let zenoh: DeclaredPeer = Ok((HostPeer::ZenohRouter, "index".into()));
        let linked = plan(
            false,
            link(
                LinkKind::Tcp,
                "tcp/10.0.2.2:7447",
                "zenoh",
                HostPeer::ZenohRouter,
            ),
        );
        assert!(missing_link_note(&linked, Some("zenoh"), &zenoh).is_none());
        assert!(missing_link_note(&plan(true, None), Some("zenoh"), &zenoh).is_none());
        let none: DeclaredPeer = Ok((HostPeer::None, "index".into()));
        assert!(missing_link_note(&plan(false, None), Some("cyclonedds"), &none).is_none());
        let mut flash = plan(false, None);
        flash.verb = Verb::Flash;
        assert!(missing_link_note(&flash, Some("zenoh"), &zenoh).is_none());
    }

    #[test]
    fn an_emulator_dialling_the_user_net_host_gets_a_loopback_router() {
        let p = plan(
            false,
            link(
                LinkKind::Tcp,
                "tcp/10.0.2.2:10500",
                "zenoh",
                HostPeer::ZenohRouter,
            ),
        );
        assert_eq!(
            host_side(&p, &RouterMode::Auto),
            HostSide::ZenohListen("tcp/127.0.0.1:10500".into())
        );
        assert!(matches!(
            host_side(&p, &RouterMode::None),
            HostSide::Nothing(_)
        ));
    }

    // Issue 3045: `own` serves the same link as `auto`, and only a host
    // process is pointed at a port of the run's own; an emulator keeps the
    // locator its image was built with.
    #[test]
    fn an_own_router_is_for_a_host_process_only() {
        let zenoh = || {
            link(
                LinkKind::Tcp,
                "tcp/127.0.0.1:7447",
                "zenoh",
                HostPeer::ZenohRouter,
            )
        };
        let host = plan(true, zenoh());
        assert_eq!(
            host_side(&host, &RouterMode::Own),
            host_side(&host, &RouterMode::Auto)
        );
        assert!(owns_its_router(&host, &RouterMode::Own));
        assert!(!owns_its_router(&host, &RouterMode::Auto));
        let qemu = plan(false, zenoh());
        assert!(!owns_its_router(&qemu, &RouterMode::Own));
    }

    // Issue 3045: an emulator on QEMU's user network reaches the run's own
    // router through a guest forward of the address its image dials, run
    // per connection (`cmd:`), so a client that re-dials is forwarded again.
    #[test]
    fn an_emulator_dial_is_forwarded_to_the_own_router_per_connection() {
        let mut p = plan(
            false,
            link(
                LinkKind::Tcp,
                "tcp/10.0.2.2:7447",
                "zenoh",
                HostPeer::ZenohRouter,
            ),
        );
        p.args.insert("nic".into(), "user,model=lan9118".into());
        let f = guest_forward(&p, "tcp/127.0.0.1:45675", "/opt/a,b/nros dev relay").unwrap();
        assert_eq!(
            f.args["nic"],
            "user,model=lan9118,host=10.0.2.254,guestfwd=tcp:10.0.2.2:7447-cmd:/opt/a,,b/nros \
             dev relay 127.0.0.1:45675"
        );
        // A board that states its own network: left alone.
        p.args
            .insert("nic".into(), "user,net=192.168.7.0/24".into());
        assert!(guest_forward(&p, "tcp/127.0.0.1:45675", "nros dev relay").is_none());
        // No user network, or a host process: nothing to forward.
        p.args.insert("nic".into(), "none".into());
        assert!(guest_forward(&p, "tcp/127.0.0.1:45675", "nros dev relay").is_none());
        let host = plan(
            true,
            link(
                LinkKind::Tcp,
                "tcp/127.0.0.1:7447",
                "zenoh",
                HostPeer::ZenohRouter,
            ),
        );
        assert!(guest_forward(&host, "tcp/127.0.0.1:45675", "nros dev relay").is_none());
    }

    // Issue 3045: a built image that dials the host alias for a service of
    // its own (#5550's DNS stand-in) cannot have the alias moved under it.
    #[test]
    fn a_built_config_naming_the_alias_for_another_service_is_found() {
        let cfg = "CONFIG_NROS_LOCATOR=\"tcp/10.0.2.2:7447\"\n\
                   CONFIG_NET_CONFIG_MY_IPV4_GW=\"10.0.2.2\"\n\
                   # CONFIG_FOO=\"10.0.2.2\"\n\
                   CONFIG_NET_CONFIG_PEER_IPV4_ADDR=\"10.0.2.22\"\n";
        assert_eq!(alias_user_in(cfg), None);
        let dns = format!("{cfg}CONFIG_DNS_SERVER1=\"10.0.2.2:15353\"\n");
        assert_eq!(
            alias_user_in(&dns),
            Some("CONFIG_DNS_SERVER1=\"10.0.2.2:15353\"")
        );
    }

    // Issue 3045: asked-for isolation the run cannot give is a reason, never
    // a silent `auto`.
    #[test]
    fn own_names_why_an_xrce_or_serial_link_cannot_be_isolated() {
        let xrce = plan(
            true,
            link(
                LinkKind::Udp,
                "udp/127.0.0.1:2018",
                "xrce",
                HostPeer::XrceAgent,
            ),
        );
        assert!(
            own_router_for(&xrce, &RouterMode::Own)
                .unwrap_err()
                .contains("XRCE")
        );
        let none = plan(true, None);
        assert!(own_router_for(&none, &RouterMode::Own).unwrap().is_none());
        let mut qemu = plan(
            false,
            link(
                LinkKind::Tcp,
                "tcp/10.0.2.2:7447",
                "zenoh",
                HostPeer::ZenohRouter,
            ),
        );
        qemu.args.insert("nic".into(), "none".into());
        assert!(
            own_router_for(&qemu, &RouterMode::Own)
                .unwrap_err()
                .contains("user network")
        );
    }

    /// Only the shape: the port was free when it was chosen, and nothing
    /// can promise it still is (another test thread may hold it by now).
    /// A taken port is [`start_router_on`]'s case, tested below.
    #[test]
    fn a_free_loopback_endpoint_is_a_loopback_tcp_port() {
        let ep = free_loopback_endpoint().unwrap();
        let (proto, host, port) = split_locator(&ep).unwrap();
        assert_eq!((proto.as_str(), host.as_str()), ("tcp", "127.0.0.1"));
        assert_ne!(port, 0);
    }

    #[test]
    fn a_proc_tcp_table_yields_the_listeners_on_a_port() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0000000000000000 100 0 0 10 0
   1: 0100007F:1F90 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 4343 1 0000000000000000 20 4 30 10 -1
   2: 0100007F:1F91 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4444 1 0000000000000000 100 0 0 10 0
";
        // 0x1F90 = 8080: the listener, not the established connection.
        assert_eq!(listening_inodes_in(table, 8080), vec![4242]);
        assert!(listening_inodes_in(table, 9).is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_listener_is_attributed_to_the_process_holding_it() {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let proc = Path::new("/proc");
        assert_eq!(
            tcp_listener_owned_by(proc, std::process::id(), port),
            Some(true)
        );
        let mut other = Command::new("sleep").arg("5").spawn().unwrap();
        assert_eq!(tcp_listener_owned_by(proc, other.id(), port), Some(false));
        let _ = other.kill();
        let _ = other.wait();
        drop(l);
    }

    /// A host with no procfs (macOS) cannot attribute a listener: the answer
    /// is "cannot say", never a loss, so a router there is not refused.
    #[test]
    fn a_host_without_procfs_cannot_attribute_a_listener() {
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            tcp_listener_owned_by(empty.path(), std::process::id(), 8080),
            None
        );
    }

    /// GitHub #7046: a port another process took between the choice and the
    /// router's bind answers the probe, and is not the router's.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_router_whose_port_was_taken_has_lost_it() {
        let thief = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = thief.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let mut group = ProcessGroup::new();
        let mut router = Command::new("sleep");
        router.arg("5");
        let up = start_router_on(
            &mut group,
            "router",
            router,
            &format!("tcp/127.0.0.1:{port}"),
            dir.path(),
            Duration::from_secs(2),
        );
        group.teardown(Duration::from_secs(1));
        assert!(
            matches!(&up, RouterUp::Lost(why) if why.contains(&port.to_string())),
            "{up:?}"
        );
        drop(thief);
    }

    #[test]
    fn a_router_on_another_host_is_not_started() {
        // TEST-NET-1: never an address of this machine.
        let p = plan(
            false,
            link(
                LinkKind::Tcp,
                "tcp/192.0.2.7:7447",
                "zenoh",
                HostPeer::ZenohRouter,
            ),
        );
        assert!(matches!(
            host_side(&p, &RouterMode::Auto),
            HostSide::Nothing(_)
        ));
    }

    #[test]
    fn xrce_starts_an_agent_on_the_locators_port() {
        let p = plan(
            true,
            link(
                LinkKind::Udp,
                "udp/127.0.0.1:2018",
                "xrce",
                HostPeer::XrceAgent,
            ),
        );
        assert_eq!(
            host_side(&p, &RouterMode::Auto),
            HostSide::XrceAgent(vec!["udp4".into(), "-p".into(), "2018".into()])
        );
    }

    #[test]
    fn a_serial_link_waits_for_the_runners_endpoint() {
        let p = plan(
            false,
            link(
                LinkKind::Serial,
                "serial/UART_0#baudrate=115200",
                "zenoh",
                HostPeer::ZenohRouter,
            ),
        );
        assert_eq!(
            host_side(&p, &RouterMode::Auto),
            HostSide::AfterLink {
                zenoh: true,
                options: "baudrate=115200".into()
            }
        );
    }

    /// A serial link's router also listens where a ROS 2 node on this host
    /// dials, so `ros2 topic echo` beside `nros run` joins the board's graph.
    #[test]
    fn a_serial_links_router_also_listens_for_host_ros_nodes() {
        assert_eq!(
            router_listen_endpoints("serial//dev/pts/7#baudrate=115200"),
            vec![
                "serial//dev/pts/7#baudrate=115200".to_string(),
                "tcp/127.0.0.1:7447".to_string()
            ]
        );
        assert_eq!(
            router_listen_endpoints("tcp/127.0.0.1:10500"),
            vec!["tcp/127.0.0.1:10500".to_string()]
        );
    }

    /// The InitAck `rmw_zenohd` (ROS humble, zenoh 1.x) sent to the probe's
    /// InitSyn, captured in the ros2 box on 2026-11-09 (issue 2315): length
    /// 0x0038, header 0x61 (INIT | A | S), version 0x09, id byte 0xf0
    /// (16-byte zid, whatami 0b00 = router), then its zid, resolution, batch
    /// size and cookie.
    const RMW_ZENOHD_INIT_ACK: &str = "38006109f0799b05528031e77604b28693ac74afcc0a00c02120cab8\
        7ea7c5ebb3fe6dc9eecfbd1835ca42c4b41e6e0ed13c5d660599cceef2fe";

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// A listener that accepts once, reads the probe's 13-byte InitSyn and
    /// answers `reply`: a fake router, or a fake something-else.
    fn fake_holder(reply: Vec<u8>) -> (u16, std::thread::JoinHandle<Vec<u8>>) {
        use std::io::Read;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut syn = [0u8; 13];
            s.read_exact(&mut syn).unwrap();
            let _ = s.write_all(&reply);
            syn.to_vec()
        });
        (port, h)
    }

    /// Issue 2315: a zenoh router already on the link's endpoint is reused,
    /// decided by its answer to an InitSyn; a free port starts a router.
    #[test]
    fn a_zenoh_router_on_the_port_is_reused_and_a_free_port_starts_one() {
        let (port, h) = fake_holder(hex(RMW_ZENOHD_INIT_ACK));
        assert_eq!(
            plan_router(&format!("tcp/127.0.0.1:{port}")).unwrap(),
            RouterStart::Reuse(format!("tcp/127.0.0.1:{port}"))
        );
        // The probe sent a well-formed InitSyn: body length 11, INIT,
        // version 9, an 8-byte zid as a client.
        assert_eq!(&h.join().unwrap()[..5], &[11, 0, 0x01, 0x09, 0x72]);

        // The free case goes through the probe seam: a port bound and
        // dropped here could be taken by a parallel test before the probe.
        assert_eq!(
            plan_router_with(vec!["tcp/127.0.0.1:7447".to_string()], |_| PortHolder::Free).unwrap(),
            RouterStart::Start {
                listen: vec!["tcp/127.0.0.1:7447".to_string()],
                connect: vec![],
            }
        );
    }

    /// A serial link's router still starts (the pty is this run's), but a
    /// zenoh router on its extra host endpoint is connected to rather than
    /// collided with.
    #[test]
    fn a_serial_router_connects_to_a_zenoh_router_on_its_host_endpoint() {
        let serial = "serial//dev/pts/9#baudrate=115200".to_string();
        let (port, h) = fake_holder(hex(RMW_ZENOHD_INIT_ACK));
        let start = plan_router_over(
            vec![serial.clone(), format!("tcp/0.0.0.0:{port}")],
            Duration::from_secs(1),
        );
        h.join().unwrap();
        assert_eq!(
            start.unwrap(),
            RouterStart::Start {
                listen: vec![serial.clone()],
                connect: vec![format!("tcp/127.0.0.1:{port}")],
            }
        );
        assert_eq!(
            plan_router_with(
                vec![serial.clone(), "tcp/127.0.0.1:7447".to_string()],
                |_| PortHolder::Free
            )
            .unwrap(),
            RouterStart::Start {
                listen: vec![serial, "tcp/127.0.0.1:7447".to_string()],
                connect: vec![],
            }
        );
    }

    /// Something that is not a zenoh router is refused before anything
    /// starts: a listener that never answers, one that answers something
    /// else, and a zenoh node that is not a router.
    #[test]
    fn a_port_held_by_a_non_router_is_refused() {
        let quiet = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = quiet.local_addr().unwrap().port();
        let t = Instant::now();
        let e = plan_router_over(
            vec![format!("tcp/127.0.0.1:{port}")],
            Duration::from_millis(300),
        )
        .unwrap_err();
        assert!(t.elapsed() < Duration::from_secs(2), "the probe is bounded");
        assert!(e.contains(&format!("tcp/127.0.0.1:{port}")), "{e}");
        assert!(e.contains("no zenoh InitAck"), "{e}");
        assert!(e.contains("--router none"), "{e}");
        drop(quiet);

        let (port, h) = fake_holder(b"HTTP/1.0 400 Bad Request\r\n\r\n".to_vec());
        let e = plan_router(&format!("tcp/127.0.0.1:{port}")).unwrap_err();
        h.join().unwrap();
        assert!(e.contains("not a zenoh InitAck"), "{e}");

        // The captured InitAck with whatami 0b01: a zenoh peer.
        let mut peer = hex(RMW_ZENOHD_INIT_ACK);
        peer[4] = (peer[4] & !0b11) | 0b01;
        let (port, h) = fake_holder(peer);
        let e = plan_router_over(
            vec![
                "serial//dev/pts/9".to_string(),
                format!("tcp/127.0.0.1:{port}"),
            ],
            Duration::from_secs(1),
        )
        .unwrap_err();
        h.join().unwrap();
        assert!(e.contains("zenoh peer, not a router"), "{e}");
    }

    #[test]
    fn cyclonedds_needs_no_router() {
        let p = plan(
            true,
            link(
                LinkKind::Udp,
                "udp/127.0.0.1:7400",
                "cyclonedds",
                HostPeer::None,
            ),
        );
        assert!(matches!(
            host_side(&p, &RouterMode::Auto),
            HostSide::Nothing(_)
        ));
    }

    #[test]
    fn decorate_gives_a_host_zenoh_image_the_default_link_and_the_prefix() {
        let mut p = plan(true, None);
        let x = ExecArgs {
            prefix: Some("valgrind -q".into()),
            ..ExecArgs::default()
        };
        decorate(&mut p, Some("zenoh"), &declared(HostPeer::ZenohRouter), &x);
        let l = p.link.as_ref().unwrap();
        // `NROS_LOCATOR`, when the environment sets it, wins over the default.
        let expected = std::env::var("NROS_LOCATOR")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| ZENOH_DEFAULT_LOCATOR.to_string());
        assert_eq!(l.locator, expected);
        assert_eq!(l.rmw.as_deref(), Some("zenoh"));
        assert_eq!(p.args["prefix"], "valgrind -q");
        assert_eq!(p.provenance["args.prefix"], "invocation");

        // An emulator's link comes only from its image.
        let mut q = plan(false, None);
        decorate(
            &mut q,
            Some("zenoh"),
            &declared(HostPeer::ZenohRouter),
            &ExecArgs::default(),
        );
        assert!(q.link.is_none());

        // A host image whose RMW needs no router gets no default link.
        for peer in [HostPeer::None, HostPeer::XrceAgent] {
            let mut r = plan(true, None);
            decorate(&mut r, Some("x"), &declared(peer), &ExecArgs::default());
            assert!(r.link.is_none(), "{peer}");
        }
    }

    /// Issue 2381 -- an OUT-OF-TREE RMW (`acme`, phase-545 W3's fixture shape)
    /// whose descriptor declares `zenoh-router` gets the same host link and
    /// the same router as zenoh: the decision reads the declared peer, so a
    /// name nros has never heard of starts (or reuses) a router.
    #[test]
    fn an_out_of_tree_rmw_declaring_a_zenoh_router_gets_one() {
        let d = tempfile::tempdir().unwrap();
        let desc = d.path().join("nros-rmw.toml");
        let peer = peer_of("acme", "zenoh-router", &desc);
        let mut p = plan(true, None);
        decorate(&mut p, Some("acme"), &peer, &ExecArgs::default());
        let l = p.link.as_ref().expect("a host link");
        assert_eq!(l.rmw.as_deref(), Some("acme"));
        assert_eq!(l.host_peer, Some(HostPeer::ZenohRouter));
        assert!(p.provenance[HOST_PEER_KEY].contains("acme"), "{p:?}");
        // The locator the host image dials (`NROS_LOCATOR` or the default).
        let side = host_side(&p, &RouterMode::Auto);
        let HostSide::ZenohListen(listen) = &side else {
            panic!("{side:?}");
        };
        // Start on a free port, reuse a zenoh router already there (2315).
        let eps = router_listen_endpoints(listen);
        assert!(matches!(
            plan_router_with(eps.clone(), |_| PortHolder::Free).unwrap(),
            RouterStart::Start { .. }
        ));
        assert!(matches!(
            plan_router_with(eps, |_| PortHolder::ZenohRouter).unwrap(),
            RouterStart::Reuse(_)
        ));

        // An emulator's serial link: the router waits for the endpoint.
        let mut q = plan(
            false,
            Some(Link {
                kind: LinkKind::Serial,
                locator: "serial/UART_0#baudrate=115200".into(),
                rmw: None,
                host_peer: None,
            }),
        );
        decorate(&mut q, Some("acme"), &peer, &ExecArgs::default());
        assert_eq!(
            host_side(&q, &RouterMode::Auto),
            HostSide::AfterLink {
                zenoh: true,
                options: "baudrate=115200".into()
            }
        );
    }

    /// Issue 2381 -- each declared peer kind maps to what `--router auto`
    /// starts, whatever the RMW is called.
    #[test]
    fn each_declared_peer_decides_the_host_side() {
        let side = |peer| {
            let mut p = plan(true, None);
            p.link = link(LinkKind::Udp, "udp/127.0.0.1:2018", "whatever", peer);
            host_side(&p, &RouterMode::Auto)
        };
        assert_eq!(
            side(HostPeer::ZenohRouter),
            HostSide::ZenohListen("udp/127.0.0.1:2018".into())
        );
        assert_eq!(
            side(HostPeer::XrceAgent),
            HostSide::XrceAgent(vec!["udp4".into(), "-p".into(), "2018".into()])
        );
        assert!(matches!(side(HostPeer::None), HostSide::Nothing(_)));
    }

    /// Issue 2381 -- a descriptor that leaves `[rmw.host] peer` out is
    /// UNKNOWN, not `none`: an auto router is refused, naming the descriptor
    /// and the line to add, and `--router none` / a locator still run.
    #[test]
    fn an_unstated_peer_refuses_an_auto_router_and_names_the_fix() {
        let desc = Path::new("/x/acme_rmw/nros-rmw.toml");
        let peer = peer_of("acme", "", desc);
        let mut p = plan(
            true,
            Some(Link {
                kind: LinkKind::Tcp,
                locator: "tcp/127.0.0.1:7447".into(),
                rmw: None,
                host_peer: None,
            }),
        );
        decorate(&mut p, Some("acme"), &peer, &ExecArgs::default());
        assert_eq!(p.link.as_ref().unwrap().host_peer, None);
        let HostSide::Unstated(why) = host_side(&p, &RouterMode::Auto) else {
            panic!("{:?}", host_side(&p, &RouterMode::Auto));
        };
        assert!(why.contains("/x/acme_rmw/nros-rmw.toml"), "{why}");
        assert!(why.contains("[rmw.host] peer"), "{why}");
        assert!(why.contains("--router none"), "{why}");
        assert!(matches!(
            host_side(&p, &RouterMode::None),
            HostSide::Nothing(_)
        ));
        assert!(matches!(
            host_side(&p, &RouterMode::External("tcp/10.0.0.5:7447".into())),
            HostSide::Nothing(_)
        ));
        // A host image with an unstated peer gets no guessed default link.
        let mut q = plan(true, None);
        decorate(&mut q, Some("acme"), &peer, &ExecArgs::default());
        assert!(q.link.is_none());
        // A plan file with a link and no `host_peer` (written before it
        // existed) is refused the same way.
        let mut old = p.clone();
        old.provenance.clear();
        let HostSide::Unstated(why) = host_side(&old, &RouterMode::Auto) else {
            panic!();
        };
        assert!(why.contains("states no `host_peer`"), "{why}");
        // A typo is an error naming the vocabulary.
        assert!(
            peer_of("acme", "zenohd", desc)
                .unwrap_err()
                .contains("zenoh-router")
        );
    }

    /// Issue 2381 -- the router decision keys on the declared peer, never on
    /// an RMW name: no RMW name is a string literal in this module's code (or
    /// in the run planner's), outside the tests. The gate for the class.
    #[test]
    fn the_run_path_names_no_rmw() {
        for (file, src) in [
            ("run_exec.rs", include_str!("run_exec.rs")),
            ("run_plan.rs", include_str!("run_plan.rs")),
        ] {
            let code = src.split("#[cfg(test)]").next().unwrap();
            for name in ["zenoh", "xrce", "cyclonedds", "uorb", "dds"] {
                let lit = format!("\"{name}\"");
                let hits: Vec<_> = code
                    .lines()
                    .enumerate()
                    .filter(|(_, l)| !l.trim_start().starts_with("//") && l.contains(&lit))
                    .map(|(i, l)| format!("{file}:{}: {}", i + 1, l.trim()))
                    .collect();
                assert!(
                    hits.is_empty(),
                    "an RMW name is a literal in the run path; read the RMW's \
                     declared `[rmw.host] peer` instead (issue 2381):\n{}",
                    hits.join("\n")
                );
            }
        }
    }

    #[test]
    fn a_console_command_is_graded_instead_of_the_runner() {
        let _g = crate::target_session::tests::FLAG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let d = tempfile::tempdir().unwrap();
        let r = fake_runner(d.path(), "echo 'Publishing: 0'; sleep 30");
        let mut p = plan(true, None);
        p.console.command = Some("sh -c 'echo console says hi; sleep 30'".into());
        let x = |e: &str| ExecArgs {
            grade: GradeArgs {
                expect: vec![e.into()],
                ..GradeArgs::default()
            },
            timeout: Some(3.0),
            router: "none".into(),
            ..ExecArgs::default()
        };
        let run = |x: ExecArgs| {
            execute(
                &p,
                &Execution {
                    ws: d.path(),
                    nano_ros_root: None,
                    exec: &x,
                    runner: Some(r.clone()),
                },
            )
        };
        assert_eq!(run(x("console says hi")), 0);
        // The runner's stdout is no longer the console.
        assert_eq!(run(x("Publishing: 0")), 1);

        let mut q = plan(true, None);
        q.console.command = Some("picocom {port}".into());
        assert!(console_command(&q).unwrap_err().contains("port"));
    }

    #[test]
    fn run_dir_is_one_directory_per_image() {
        assert_eq!(
            run_dir(Path::new("/ws"), "bringup:talker"),
            PathBuf::from("/ws/build/nros/run/bringup_talker")
        );
    }

    // ---- the executor against a fake runner ------------------------------
    //
    // The fake runner is a shell script speaking the runner contract
    // (`describe`, `run --plan <file>`): nothing is compiled.

    fn fake_runner(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join("fake-runner");
        crate::test_support::write_executable_stub(
            &p,
            &format!(
                "#!/bin/sh\n\
                 if [ \"$1\" = describe ]; then\n\
                 echo '{{\"protocol\":[1],\"verbs\":[\"run\"],\"needs\":[]}}'; exit 0\n\
                 fi\n\
                 [ \"$1\" = run ] && [ \"$2\" = --plan ] && [ -f \"$3\" ] || exit 2\n\
                 {body}\n"
            ),
        );
        p
    }

    fn exec_with(dir: &Path, runner: PathBuf, x: ExecArgs) -> u8 {
        // The interrupt flag is process-global; see `target_session`'s tests.
        let _g = crate::target_session::tests::FLAG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let p = plan(true, None);
        execute(
            &p,
            &Execution {
                ws: dir,
                nano_ros_root: None,
                exec: &x,
                runner: Some(runner),
            },
        )
    }

    // Issue 3111.
    /// End to end: a held run writes its ready file, keeps the target running
    /// past `--timeout`, and on a stop exits 0 with the target gone.
    #[test]
    fn a_held_run_keeps_the_target_until_stopped_then_reaps_it() {
        let d = tempfile::tempdir().unwrap();
        let pid = d.path().join("target.pid");
        let ready = d.path().join("ready");
        let r = fake_runner(
            d.path(),
            &format!("echo $$ > {}; echo 'island ready'; sleep 30", pid.display()),
        );
        let stopper = {
            let ready = ready.clone();
            std::thread::spawn(move || {
                let t = Instant::now();
                while !ready.exists() && t.elapsed() < Duration::from_secs(20) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                std::thread::sleep(Duration::from_millis(1500));
                crate::target_session::raise_interrupt();
            })
        };
        let code = exec_with(
            d.path(),
            r,
            ExecArgs {
                grade: GradeArgs {
                    ready_expect: vec!["island ready".into()],
                    ready_file: Some(ready.clone()),
                    forbid: vec!["FATAL".into()],
                    ..GradeArgs::default()
                },
                timeout: Some(1.0),
                router: "none".into(),
                ..ExecArgs::default()
            },
        );
        stopper.join().unwrap();
        crate::target_session::clear_interrupt();
        assert_eq!(code, 0, "stopped after it was ready");
        assert_eq!(std::fs::read_to_string(&ready).unwrap(), "island ready\n");
        let pid: i32 = std::fs::read_to_string(&pid)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // The teardown reaped it, so the pid has no /proc entry left.
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "the target (pid {pid}) outlived the stop"
        );
    }

    #[test]
    fn executor_matches_and_captures_the_console() {
        let d = tempfile::tempdir().unwrap();
        let r = fake_runner(d.path(), "echo boot; echo 'Publishing: 0'; sleep 30");
        let code = exec_with(
            d.path(),
            r,
            ExecArgs {
                grade: GradeArgs {
                    expect: vec!["Publishing: 0".into()],
                    ..GradeArgs::default()
                },
                timeout: Some(10.0),
                router: "none".into(),
                ..ExecArgs::default()
            },
        );
        assert_eq!(code, 0);
        let run = run_dir(d.path(), "talker");
        let log = std::fs::read_to_string(run.join("console.log")).unwrap();
        assert!(log.contains("Publishing: 0"), "{log}");
        let written = RunPlan::read(&run.join("plan.json")).unwrap();
        assert_eq!(written.image, "talker");
    }

    #[test]
    fn executor_exit_codes_follow_the_contract() {
        let d = tempfile::tempdir().unwrap();
        let x = |expect: Option<&str>, timeout: f64| ExecArgs {
            grade: GradeArgs {
                expect: expect.map(str::to_string).into_iter().collect(),
                ..GradeArgs::default()
            },
            timeout: Some(timeout),
            router: "none".into(),
            ..ExecArgs::default()
        };
        // Timed out waiting: 1.
        let r = fake_runner(d.path(), "sleep 30");
        assert_eq!(exec_with(d.path(), r, x(Some("never"), 0.5)), 1);
        // The target failed: the runner's 1.
        let r = fake_runner(d.path(), "echo bad; exit 1");
        assert_eq!(exec_with(d.path(), r, x(None, 10.0)), 1);
        // The runner failed: 2.
        let r = fake_runner(d.path(), "exit 2");
        assert_eq!(exec_with(d.path(), r, x(None, 10.0)), 2);
        // Ran cleanly with no expectation: 0.
        let r = fake_runner(d.path(), "echo ok");
        assert_eq!(exec_with(d.path(), r, x(None, 10.0)), 0);
    }

    /// A runner PACKAGE in the workspace, found the way `nros run` finds one:
    /// the provider search path, its descriptor, and the executable `nros
    /// build` leaves in the host-tool directory. The "built" executable is
    /// the shell-script fake, placed where the CMake road puts it.
    #[test]
    fn executor_finds_a_workspace_runner_package() {
        let _g = crate::target_session::tests::FLAG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ws = tempfile::tempdir().unwrap();
        let ws = ws.path().canonicalize().unwrap();
        let pkg = ws.join("src/w4_fake_runner");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("package.xml"),
            "<?xml version=\"1.0\"?><package format=\"3\"><name>w4_fake_runner</name>\
             <version>0.1.0</version><description>d</description>\
             <maintainer email=\"a@b.c\">m</maintainer><license>MIT</license>\
             <export><build_type>nros_cmake</build_type>\
             <nano_ros_provides kind=\"runner\" name=\"w4fake\"/></export></package>",
        )
        .unwrap();
        std::fs::write(
            pkg.join("nros-runner.toml"),
            "protocol = 1\nverbs = [\"run\"]\nbin = \"w4-fake-runner\"\n",
        )
        .unwrap();
        let built = crate::builder::host_tool::build_dir(&ws, "w4_fake_runner").join("cmake");
        std::fs::create_dir_all(&built).unwrap();
        let script = fake_runner(&built, "echo 'Publishing: 0'; sleep 30");
        let exe = built.join("w4-fake-runner");
        std::fs::rename(&script, &exe).unwrap();

        let l = locate_runner(&ws, None, "w4fake", &[], &[]).unwrap();
        assert_eq!(l.exe, exe);
        assert!(l.overrides.is_none());
        assert!(why_runner(&Ok(l), "w4fake").contains("package `w4_fake_runner`"));

        let mut p = plan(true, None);
        p.runner = RunnerRef {
            package: "w4_fake_runner".into(),
            name: "w4fake".into(),
        };
        let x = ExecArgs {
            grade: GradeArgs {
                expect: vec!["Publishing: 0".into()],
                ..GradeArgs::default()
            },
            timeout: Some(10.0),
            router: "none".into(),
            ..ExecArgs::default()
        };
        let code = execute(
            &p,
            &Execution {
                ws: &ws,
                nano_ros_root: None,
                exec: &x,
                runner: None,
            },
        );
        assert_eq!(code, 0);

        // Not built: refused with the command that builds it.
        std::fs::remove_file(&exe).unwrap();
        let e = locate_runner(&ws, None, "w4fake", &[], &[]).unwrap_err();
        assert_eq!(e.code, exit::RUNNER_FAILED);
        let e = e.message;
        assert!(
            e.contains("nros build --packages-select w4_fake_runner"),
            "{e}"
        );
    }

    /// A workspace package announcing a runner name nano-ros already
    /// provides (`native`) is an override: refused (exit 3) until declared
    /// or allowed, and then reported by `--why`.
    #[test]
    fn an_undeclared_runner_override_is_refused_and_an_allowed_one_reported() {
        let ws = tempfile::tempdir().unwrap();
        let ws = ws.path().canonicalize().unwrap();
        let pkg = ws.join("src/my_native");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("package.xml"),
            "<?xml version=\"1.0\"?><package format=\"3\"><name>my_native</name>\
             <version>0.1.0</version><description>d</description>\
             <maintainer email=\"a@b.c\">m</maintainer><license>MIT</license>\
             <export><build_type>nros_cmake</build_type>\
             <nano_ros_provides kind=\"runner\" name=\"native\"/></export></package>",
        )
        .unwrap();
        std::fs::write(
            pkg.join("nros-runner.toml"),
            "protocol = 1\nverbs = [\"run\"]\nbin = \"my-native\"\n",
        )
        .unwrap();
        let built = crate::builder::host_tool::build_dir(&ws, "my_native").join("cmake");
        std::fs::create_dir_all(&built).unwrap();
        std::fs::write(built.join("my-native"), "#!/bin/sh\n").unwrap();

        let e = locate_runner(&ws, None, "native", &[], &[]).unwrap_err();
        assert_eq!(e.code, exit::PLAN_UNRESOLVED, "{}", e.message);

        let l = locate_runner(&ws, None, "native", &["native".to_string()], &[]).unwrap();
        assert_eq!(l.package, "my_native");
        let note = l.overrides.as_ref().expect("an override note");
        assert_eq!(note.shadowed_package, "nros_runner_native");
        let why = why_runner(&Ok(l), "native");
        assert!(
            why.contains("overrides package `nros_runner_native`"),
            "{why}"
        );
        assert!(why.contains("--allow-overriding"), "{why}");
    }

    #[test]
    fn a_runner_without_the_verb_or_the_protocol_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("old-runner");
        crate::test_support::write_executable_stub(
            &p,
            "#!/bin/sh\necho '{\"protocol\":[9],\"verbs\":[\"run\"],\"needs\":[]}'\n",
        );
        let e = check_runner(&p, "old", Verb::Run).unwrap_err();
        assert!(e.contains("protocol"), "{e}");
        let x = ExecArgs {
            router: "none".into(),
            ..ExecArgs::default()
        };
        assert_eq!(exec_with(d.path(), p, x), 2);
    }
}
