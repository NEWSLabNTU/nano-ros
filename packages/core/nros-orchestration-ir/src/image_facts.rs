//! The image-facts file: what a build road resolved about an image that the
//! scheduling derivation needs and may not look up itself.
//!
//! A core crate names no backend, so a fact that depends on the backend (does
//! an arrival wait one more executor pass?) is resolved by the CLI from the
//! backend's descriptor and handed to the derivation as data
//! ([`ImageFacts`]). The system and entry roads run inside the CLI and resolve
//! it directly. The `nros::main!` road is a proc macro in a core crate and
//! cannot, so the CLI writes the same answer into the image's generated
//! adapter crate (`nros-image-facts.toml`, beside its `Cargo.toml`) and the
//! macro reads it from there. One producer of the value (the CLI's
//! `orchestration::image_facts`), so every road states the same facts for one
//! image.
//!
//! A field the file does not state, a file that names other images only, or
//! no file at all is `None`: unknown, which the analysis reports as a gap.

// #6375 -- one producer, so the macro road and the system road cannot disagree.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// The file's name, in the adapter crate's directory.
pub const IMAGE_FACTS_FILE: &str = "nros-image-facts.toml";

/// Facts about the image that the model does not carry and a core crate may
/// not look up by itself, because looking them up means naming a backend. A
/// road that can resolve them (it has the image's RMW and the backend
/// descriptors) states them; every field left `None` is unknown, and the
/// analysis reports it as a gap rather than assuming either answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageFacts {
    // RFC-0150 S7.R2b ("executor read points").
    /// Whether the image's RMW makes a callback's arrival wait one more pass
    /// of its level: the backend's `[rmw.facts] arrival_waits_a_pass`.
    pub arrival_waits_a_pass: Option<bool>,
    // RFC-0151 D8 and D9, RFC-0150 S7.
    /// The board's timing profile the image selects (`[timing.select]` in
    /// `system.toml`): the kernel's tick and overheads, which the analysis
    /// charges ([`crate::timing_profile::TimingProfile::overheads`]).
    pub timing: Option<crate::timing_profile::TimingProfile>,
    // GitHub #6763.
    /// The WCET measurement profile the image selects (`[wcet.select]` in
    /// `system.toml`): each callback's execution-time bound and whether it
    /// waits mid-run ([`crate::wcet::WcetProfile::boundaries`]). `None` leaves
    /// every callback's cost unstated, which the analysis reports as a gap.
    pub wcet: Option<crate::wcet::WcetProfile>,
    // GitHub #6763.
    /// The name the image selects its WCET profile by (`[wcet.select]`); a
    /// host profile (`host-*`) states its clock rate as unknown. Stated with
    /// [`Self::wcet`] and only with it.
    pub wcet_profile: Option<String>,
    // RFC-0150 S8.R5r's clock-offset term; #6308.
    /// The image's networks with what each states about its clock
    /// (`[network.<n>.clock]` in the board network file), and the images
    /// that may run alongside it.
    pub clocks: crate::clock_offset::ClockFacts,

    // RFC-0150 S7.R11; #6309.
    /// What the image states about its start-up: the RMW's session set-up
    /// and discovery, and its managed nodes' activation. Each unstated part
    /// is `None`.
    pub startup: crate::horizons::StartupFacts,

    // RFC-0151 D18; GitHub #6456.
    /// The locks inside the image's RMW library, as its backend states them
    /// (`[[rmw.facts.locks]]`); `None` when nobody states them.
    pub rmw_locks: Option<Vec<crate::rta::RmwLockFact>>,

    // GitHub #6689.
    /// The image's RMW backend's own tasks and their work, as the backend
    /// states them (`[[rmw.facts.tasks]]`); `None` when nobody states them.
    pub rmw_tasks: Option<Vec<crate::rta::BackendTaskFact>>,

    // GitHub #6767.
    /// What a write under the RMW's socket-writing lock does on the image's
    /// board, from the timing profile it selects, already applied to
    /// `rmw_locks` and `rmw_tasks`. The routes read it: a `dropped` write
    /// loses messages, a `deferred` one delays them. `None` when the board
    /// states none.
    pub rmw_write: Option<crate::timing_profile::WriteSemantics>,

    // GitHub #6852.
    /// Who reads the image's RMW sessions: a task of the backend's own, or
    /// the executor's boot worker, with the board's cost of one drain. `None`
    /// when the road cannot resolve it (it needs the image's platform and
    /// knobs against the backend's `[[rmw.realtime.rx]]` rows), which the
    /// analysis takes as the boot worker with the cost unstated.
    pub session_drive: Option<crate::rta::SessionDrive>,

    // RFC-0150 §6.3, S8.R5r's L; #6597.
    /// What the image's RMW and links state about a guard topic's hop, as
    /// the road resolves them; `None` when the road states nothing, which
    /// leaves every hop a gap.
    pub transport: Option<crate::guard_hops::TransportFacts>,
    // GitHub #6713.
    /// What each component's code set on the executor that runs it, keyed
    /// by its package and executable ([`crate::rta::component_key`]), as the
    /// metadata probe observed it; `None` when the road cannot state it (an
    /// entry it did not generate). A component absent from the map states
    /// nothing. The analysis joins it to the model's nodes
    /// ([`crate::rta::executors_by_node`]).
    pub executors: Option<std::collections::BTreeMap<String, crate::rta::ExecutorPass>>,
    // GitHub #6820.
    /// The image is built for measurement with the executor knob
    /// `executor.measure_whole_tail`: it holds its lock across a pass's whole
    /// tail, which the probe, built without the knob, does not report. The
    /// real-time analysis refuses such an image rather than bound it.
    pub measure_whole_tail: bool,
    // GitHub #7802.
    /// The image's executor capacity (`executor.max_cbs`) when it states
    /// one; `None` when it derives it. The analysis charges the executor's
    /// per-pass chores over it.
    pub executor_capacity: Option<u64>,
    // GitHub #6307.
    /// How many cores the image's board says one image's kernel schedules
    /// (`[board.sched] cores`); `None` when the image names no board or the
    /// board states none. The derivation takes it as the board's half of
    /// [`crate::cores::Cores`] when the priority plan has none, so the count
    /// reaches the analysis on every road, not only a Zephyr image's build.
    pub board_cores: Option<crate::cores::BoardCores>,
    // GitHub #7573.
    /// How the image's executor detects a subscription's missed QoS
    /// deadline: the backend's `[rmw.facts] deadline_anchored_at_arrival`. `None` when
    /// nobody states it; a hazard whose detector is a QoS deadline then rests
    /// on an unstated premise (`deadline-detection`).
    pub deadline_detection: Option<DeadlineDetection>,
}

// GitHub #7573.
/// How a missed QoS deadline is detected. The executor arms the deadline as a
/// timer of period `deadline`, restarted by each sample, so the detection is
/// released as a timer is (the kernel tick) and runs as a job at the
/// subscription's level. The backend states only where a restart is anchored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeadlineDetection {
    /// Where the deadline restarts for each sample.
    pub anchor: DeadlineAnchor,
}

// GitHub #7573.
/// Where a QoS deadline restarts for each sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeadlineAnchor {
    /// At the sample's arrival, stamped by the backend in the executor's
    /// clock domain. A deadline the executor keeps still restarts at the
    /// take, so the realized check charges the take under this anchor too.
    Arrival,
    /// At the call that takes the sample: later than its arrival by up to
    /// the subscription's response, which the detection is charged.
    Take,
}

/// The table key for facts that answer when no image claims the adapter.
const SYSTEM: &str = "system";

/// The facts of every image one adapter crate serves. `None` keys the
/// adapter's answer when no image claims it by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageFactsFile {
    pub images: BTreeMap<Option<String>, ImageFacts>,
}

impl ImageFacts {
    // GitHub #6861.
    /// [`Self::session_drive`] with the drain's cost the image's timing
    /// profile states ([`crate::timing_profile::TimingProfile::drain_cost`])
    /// over each session the boot worker drives, or over the backend's own
    /// fact when the road named no session. A cost the backend states
    /// itself (a knob or an expression) is kept; with no profile, or one
    /// that does not state the fact, the cost stays unstated and the
    /// analysis names the fact.
    #[must_use]
    pub fn session_drive_costed(&self) -> Option<crate::rta::SessionDrive> {
        let mut drive = self.session_drive.clone();
        if let Some(crate::rta::SessionDrive::Caller {
            c, fact, sessions, ..
        }) = &mut drive
            && c.is_none()
            && let Some(profile) = &self.timing
        {
            let facts: Vec<&str> = if sessions.is_empty() {
                vec![fact.as_str()]
            } else {
                sessions.iter().map(|s| s.fact.as_str()).collect()
            };
            *c = profile.drain_cost(&facts);
        }
        // GitHub #7203: a reopen attempt's overhead, from the same profile.
        if let Some(crate::rta::SessionDrive::Caller {
            reconnect:
                Some(crate::rta::SessionReconnect::Attempt {
                    overhead: overhead @ None,
                    fact,
                    ..
                }),
            ..
        }) = &mut drive
            && let Some(profile) = &self.timing
        {
            *overhead = profile.reconnect_overhead(fact);
        }
        drive
    }
}

impl ImageFactsFile {
    /// The facts for `image`. An image the file does not name has none,
    /// except that a reader naming no image takes the file's only entry.
    pub fn for_image(&self, image: Option<&str>) -> ImageFacts {
        let key = image.map(str::to_string);
        if let Some(f) = self.images.get(&key) {
            return f.clone();
        }
        match (image, self.images.len()) {
            (None, 1) => self.images.values().next().cloned().unwrap_or_default(),
            _ => ImageFacts::default(),
        }
    }

    /// The file's text. Write-if-changed is the caller's.
    pub fn render(&self) -> String {
        let mut out = String::from(
            "# Generated by `nros` from each image's RMW backend descriptor\n\
             # (`[rmw.facts]`), its board's timing profile (`[timing]`) and the\n\
             # WCET profile it selects (`[wcet]`).\n\
             # Read by `nros::main!`; do not edit.\n",
        );
        for (image, f) in &self.images {
            match image {
                Some(id) => out.push_str(&format!("\n[image.{}]\n", toml_key(id))),
                None => out.push_str(&format!("\n[{SYSTEM}]\n")),
            }
            if let Some(v) = f.arrival_waits_a_pass {
                out.push_str(&format!("arrival_waits_a_pass = {v}\n"));
            }
            // GitHub #7573 -- an inline table, as the parser reads it.
            if let Some(d) = f.deadline_detection {
                let anchor = match d.anchor {
                    DeadlineAnchor::Arrival => "arrival",
                    DeadlineAnchor::Take => "take",
                };
                out.push_str(&format!(
                    "deadline_detection = {{ anchor = \"{anchor}\" }}\n"
                ));
            }
            if f.measure_whole_tail {
                out.push_str("measure_whole_tail = true\n");
            }
            if let Some(n) = f.executor_capacity {
                out.push_str(&format!("executor_capacity = {n}\n"));
            }
            match f.board_cores {
                Some(crate::cores::BoardCores::Count(n)) => {
                    out.push_str(&format!("board_cores = {n}\n"));
                }
                Some(crate::cores::BoardCores::Host) => {
                    out.push_str("board_cores = \"host\"\n");
                }
                None => {}
            }
            // A stated empty list is not an absent one.
            if let Some(locks) = &f.rmw_locks {
                out.push_str(&format!(
                    "rmw_locks = {}\n",
                    crate::rta::RmwLockFact::render_rows(locks)
                ));
            }
            if let Some(tasks) = &f.rmw_tasks {
                out.push_str(&format!(
                    "rmw_tasks = {}\n",
                    crate::rta::BackendTaskFact::render_rows(tasks)
                ));
            }
            if let Some(name) = &f.wcet_profile {
                out.push_str(&format!("wcet_profile = {name:?}\n"));
            }
            if let Some(p) = &f.timing {
                let table = match image {
                    Some(id) => format!("image.{}.timing", toml_key(id)),
                    None => format!("{SYSTEM}.timing"),
                };
                render_table(&mut out, &table, p);
            }
            if let Some(p) = &f.wcet {
                let table = match image {
                    Some(id) => format!("image.{}.wcet", toml_key(id)),
                    None => format!("{SYSTEM}.wcet"),
                };
                render_table(&mut out, &table, p);
            }
            let c = &f.clocks;
            if c.networks.is_some() || c.alongside.is_some() {
                let at = match image {
                    Some(id) => format!("image.{}", toml_key(id)),
                    None => SYSTEM.to_string(),
                };
                let list = |names: Vec<String>| {
                    names
                        .iter()
                        .map(|n| format!("{n:?}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                out.push_str(&format!("\n[{at}.clocks]\n"));
                // Each list states a set that is known, so an empty one is not
                // an absent one.
                if let Some(networks) = &c.networks {
                    out.push_str(&format!(
                        "networks = [{}]\n",
                        list(networks.keys().cloned().collect())
                    ));
                }
                if let Some(alongside) = &c.alongside {
                    out.push_str(&format!("alongside = [{}]\n", list(alongside.clone())));
                }
                for (name, clock) in c.networks.iter().flatten() {
                    if let Some(clock) = clock {
                        render_table(
                            &mut out,
                            &format!("{at}.clocks.on.{}", toml_key(name)),
                            clock,
                        );
                    }
                }
            }
            // GitHub #6767.
            if let Some(w) = &f.rmw_write {
                let table = match image {
                    Some(id) => format!("image.{}.rmw_write", toml_key(id)),
                    None => format!("{SYSTEM}.rmw_write"),
                };
                render_table(&mut out, &table, w);
            }
            if let Some(e) = &f.executors {
                let table = match image {
                    Some(id) => format!("image.{}.executors", toml_key(id)),
                    None => format!("{SYSTEM}.executors"),
                };
                render_table(&mut out, &table, e);
            }
            // GitHub #6852 -- read back by the `nros::main!` road.
            if let Some(d) = &f.session_drive {
                let table = match image {
                    Some(id) => format!("image.{}.session_drive", toml_key(id)),
                    None => format!("{SYSTEM}.session_drive"),
                };
                render_table(&mut out, &table, d);
            }
            // GitHub #6597 -- read back by the `nros::main!` road.
            if let Some(tr) = &f.transport {
                let table = match image {
                    Some(id) => format!("image.{}.transport", toml_key(id)),
                    None => format!("{SYSTEM}.transport"),
                };
                render_table(&mut out, &table, tr);
            }
            if f.startup != crate::horizons::StartupFacts::default() {
                let table = match image {
                    Some(id) => format!("image.{}.startup", toml_key(id)),
                    None => format!("{SYSTEM}.startup"),
                };
                render_table(&mut out, &table, &f.startup);
            }
        }
        out
    }

    /// Parse a file [`Self::render`] wrote. An unknown key is ignored, so an
    /// older reader keeps working beside a newer writer; a value of the wrong
    /// type is refused. Inside `timing` an unknown key is refused instead: an
    /// overhead a reader drops would leave a cost out of the bound unseen.
    /// Inside `wcet` likewise: a term of a callback's cost a reader drops
    /// would leave it out of the bound.
    pub fn parse(text: &str, origin: &Path) -> Result<Self, String> {
        let doc: toml::Table =
            toml::from_str(text).map_err(|e| format!("{}: not TOML: {e}", origin.display()))?;
        let facts_of = |t: &toml::Value, at: &str| -> Result<ImageFacts, String> {
            let t = t
                .as_table()
                .ok_or_else(|| format!("{}: `{at}` is not a table", origin.display()))?;
            let arrival_waits_a_pass = match t.get("arrival_waits_a_pass") {
                None => None,
                Some(v) => Some(v.as_bool().ok_or_else(|| {
                    format!(
                        "{}: `{at}.arrival_waits_a_pass` is not a boolean",
                        origin.display()
                    )
                })?),
            };
            let measure_whole_tail = match t.get("measure_whole_tail") {
                None => false,
                Some(v) => v.as_bool().ok_or_else(|| {
                    format!(
                        "{}: `{at}.measure_whole_tail` is not a boolean",
                        origin.display()
                    )
                })?,
            };
            // GitHub #7802.
            let executor_capacity = match t.get("executor_capacity") {
                None => None,
                Some(v) => Some(
                    v.as_integer()
                        .and_then(|n| u64::try_from(n).ok())
                        .ok_or_else(|| {
                            format!(
                                "{}: `{at}.executor_capacity` is not a count",
                                origin.display()
                            )
                        })?,
                ),
            };
            // GitHub #6307.
            let board_cores = match t.get("board_cores") {
                None => None,
                Some(v) if v.as_str() == Some("host") => Some(crate::cores::BoardCores::Host),
                Some(v) => Some(crate::cores::BoardCores::Count(
                    v.as_integer()
                        .and_then(|n| u16::try_from(n).ok())
                        .filter(|n| *n > 0)
                        .ok_or_else(|| {
                            format!(
                                "{}: `{at}.board_cores` is not a core count or \"host\"",
                                origin.display()
                            )
                        })?,
                )),
            };
            let timing = match t.get("timing") {
                None => None,
                Some(v) => Some(v.clone().try_into().map_err(|e| {
                    format!(
                        "{}: `{at}.timing` is not a timing profile: {e}",
                        origin.display()
                    )
                })?),
            };
            let wcet_profile = match t.get("wcet_profile") {
                None => None,
                Some(v) => Some(v.as_str().map(str::to_string).ok_or_else(|| {
                    format!("{}: `{at}.wcet_profile` is not a string", origin.display())
                })?),
            };
            let wcet = match (t.get("wcet"), &wcet_profile) {
                (None, None) => None,
                (None, Some(_)) => {
                    return Err(format!(
                        "{}: `{at}.wcet_profile` names a WCET profile, but `{at}.wcet` states none",
                        origin.display()
                    ));
                }
                (Some(_), None) => {
                    return Err(format!(
                        "{}: `{at}.wcet` states a WCET profile, but `{at}.wcet_profile` does not \
                         name what selected it",
                        origin.display()
                    ));
                }
                (Some(v), Some(name)) => {
                    let p: crate::wcet::WcetProfile = v.clone().try_into().map_err(|e| {
                        format!(
                            "{}: `{at}.wcet` is not a WCET profile: {e}",
                            origin.display()
                        )
                    })?;
                    // The profile's own schema ignores a key it does not
                    // know (a `system.toml` may carry one), so the file's
                    // strictness is checked against what it read back.
                    let read = toml::Value::try_from(&p)
                        .map_err(|e| format!("{}: `{at}.wcet`: {e}", origin.display()))?;
                    if let Some(key) = unread_key(v, &read) {
                        return Err(format!(
                            "{}: `{at}.wcet.{key}` is not a key a WCET profile has",
                            origin.display()
                        ));
                    }
                    // Re-validated as `system.toml`'s selection is: a file is
                    // no less able to state a bad margin. A host profile
                    // states a zero clock rate by convention, which only
                    // withholds `exec_ms`; any other profile may not.
                    let host = crate::wcet::is_host_wcet_profile(name);
                    let errors: Vec<_> = p
                        .validate()
                        .into_iter()
                        .filter(|e| !(host && *e == crate::wcet::WcetError::ClockRateZero))
                        .collect();
                    if let Some(e) = errors.first() {
                        return Err(format!("{}: `{at}.wcet`: {e}", origin.display()));
                    }
                    Some(p)
                }
            };
            let clocks = match t.get("clocks") {
                None => crate::clock_offset::ClockFacts::default(),
                Some(v) => {
                    let bad =
                        || format!("{}: `{at}.clocks` is not a clock table", origin.display());
                    let c = v.as_table().ok_or_else(bad)?;
                    let names = |key: &str| -> Result<Option<Vec<String>>, String> {
                        match c.get(key) {
                            None => Ok(None),
                            Some(v) => v
                                .as_array()
                                .ok_or_else(bad)?
                                .iter()
                                .map(|n| n.as_str().map(str::to_string).ok_or_else(bad))
                                .collect::<Result<Vec<_>, _>>()
                                .map(Some),
                        }
                    };
                    let on = c.get("on").and_then(toml::Value::as_table);
                    let networks = match names("networks")? {
                        None => None,
                        Some(list) => {
                            let mut networks = BTreeMap::new();
                            for n in list {
                                let clock = match on.and_then(|o| o.get(&n)) {
                                    None => None,
                                    Some(v) => Some(v.clone().try_into().map_err(|e| {
                                        format!(
                                            "{}: `{at}.clocks.on.{n}` is not a clock: {e}",
                                            origin.display()
                                        )
                                    })?),
                                };
                                networks.insert(n, clock);
                            }
                            Some(networks)
                        }
                    };
                    crate::clock_offset::ClockFacts {
                        networks,
                        alongside: names("alongside")?,
                    }
                }
            };
            let startup = match t.get("startup") {
                None => crate::horizons::StartupFacts::default(),
                Some(v) => v.clone().try_into().map_err(|e| {
                    format!(
                        "{}: `{at}.startup` is not a start-up table: {e}",
                        origin.display()
                    )
                })?,
            };
            let rmw_locks = match t.get("rmw_locks") {
                None => None,
                Some(v) => Some(
                    crate::rta::RmwLockFact::parse_rows(v, &format!("{at}.rmw_locks"))
                        .map_err(|e| format!("{}: {e}", origin.display()))?,
                ),
            };
            let rmw_tasks = match t.get("rmw_tasks") {
                None => None,
                Some(v) => Some(
                    crate::rta::BackendTaskFact::parse_rows(v, &format!("{at}.rmw_tasks"))
                        .map_err(|e| format!("{}: {e}", origin.display()))?,
                ),
            };
            let rmw_write = match t.get("rmw_write") {
                None => None,
                Some(v) => Some(v.clone().try_into().map_err(|e| {
                    format!(
                        "{}: `{at}.rmw_write` is not a write table: {e}",
                        origin.display()
                    )
                })?),
            };
            let executors = match t.get("executors") {
                None => None,
                Some(v) => Some(v.clone().try_into().map_err(|e| {
                    format!(
                        "{}: `{at}.executors` is not a table of executor settings by component: {e}",
                        origin.display()
                    )
                })?),
            };
            let session_drive = match t.get("session_drive") {
                None => None,
                Some(v) => Some(v.clone().try_into().map_err(|e| {
                    format!(
                        "{}: `{at}.session_drive` is not a session drive: {e}",
                        origin.display()
                    )
                })?),
            };
            let transport = match t.get("transport") {
                None => None,
                Some(v) => Some(v.clone().try_into().map_err(|e| {
                    format!(
                        "{}: `{at}.transport` is not a set of transport facts: {e}",
                        origin.display()
                    )
                })?),
            };
            // GitHub #7573.
            let deadline_detection = match t.get("deadline_detection") {
                None => None,
                Some(v) => Some(v.clone().try_into().map_err(|e| {
                    format!(
                        "{}: `{at}.deadline_detection` is not a deadline detection \
                         (`{{ anchor = \"arrival\" | \"take\" }}`): {e}",
                        origin.display()
                    )
                })?),
            };
            Ok(ImageFacts {
                transport,
                deadline_detection,
                arrival_waits_a_pass,
                timing,
                wcet,
                wcet_profile,
                clocks,
                startup,
                rmw_locks,
                rmw_tasks,
                rmw_write,
                session_drive,
                executors,
                measure_whole_tail,
                executor_capacity,
                board_cores,
            })
        };
        let mut images = BTreeMap::new();
        if let Some(sys) = doc.get(SYSTEM) {
            images.insert(None, facts_of(sys, SYSTEM)?);
        }
        if let Some(img) = doc.get("image") {
            let img = img
                .as_table()
                .ok_or_else(|| format!("{}: `image` is not a table", origin.display()))?;
            for (id, v) in img {
                images.insert(Some(id.clone()), facts_of(v, &format!("image.{id}"))?);
            }
        }
        Ok(Self { images })
    }
}

/// The facts for `image` from the file in `dir`, and the file's path when it
/// exists (a reader registers it as a build input). No file: no facts.
pub fn read_in(dir: &Path, image: Option<&str>) -> Result<(ImageFacts, Option<PathBuf>), String> {
    let path = dir.join(IMAGE_FACTS_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok((
            ImageFactsFile::parse(&text, &path)?.for_image(image),
            Some(path),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((ImageFacts::default(), None)),
        Err(e) => Err(format!("{}: cannot read: {e}", path.display())),
    }
}

/// The dotted path of the first key `stated` has that `read` (the same value
/// read into its type and written back) does not: a key the type dropped.
fn unread_key(stated: &toml::Value, read: &toml::Value) -> Option<String> {
    match (stated, read) {
        (toml::Value::Table(s), toml::Value::Table(r)) => {
            s.iter().find_map(|(k, v)| match r.get(k) {
                None => Some(toml_key(k)),
                Some(rv) => unread_key(v, rv).map(|sub| format!("{}.{sub}", toml_key(k))),
            })
        }
        (toml::Value::Array(s), toml::Value::Array(r)) => s
            .iter()
            .zip(r)
            .enumerate()
            .find_map(|(i, (sv, rv))| unread_key(sv, rv).map(|sub| format!("{i}.{sub}"))),
        _ => None,
    }
}

/// A bare key when TOML allows one, else a quoted one.
fn toml_key(id: &str) -> String {
    if !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        id.to_string()
    } else {
        format!("{id:?}")
    }
}

/// `value` as the table `[path]`, `path` a dotted TOML key. `toml::to_string`
/// keeps the fields in their declared order and writes each sub-table after
/// the plain keys, but with a header relative to the document: `[conditions]`
/// would land at the root and the profile would lose it on the way back
/// (#6328). So the value is serialized nested under `path`'s keys, and the
/// serializer roots every header (and leaves a multi-line string's text
/// alone, which rewriting the headers line by line could not).
fn render_table<T: serde::Serialize>(out: &mut String, path: &str, value: &T) {
    // The keys of `path`, as TOML reads them (a quoted key unquoted).
    let mut keys = Vec::new();
    let parsed: toml::Table = toml::from_str(&format!("[{path}]")).unwrap_or_default();
    let mut at = &parsed;
    while let Some((k, v)) = at.iter().next() {
        keys.push(k.clone());
        match v.as_table() {
            Some(t) => at = t,
            None => break,
        }
    }
    // A profile always serializes: keys, values and plain sub-tables.
    let body = toml::to_string(&Nested { keys: &keys, value }).unwrap_or_default();
    out.push('\n');
    out.push_str(&body);
}

/// `value` under the tables `keys` name, outermost first.
struct Nested<'a, T> {
    keys: &'a [String],
    value: &'a T,
}

impl<T: serde::Serialize> serde::Serialize for Nested<'_, T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self.keys.split_first() {
            None => self.value.serialize(s),
            Some((k, rest)) => {
                let mut m = s.serialize_map(Some(1))?;
                m.serialize_entry(
                    k,
                    &Nested {
                        keys: rest,
                        value: self.value,
                    },
                )?;
                m.end()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(v: Option<bool>) -> ImageFacts {
        ImageFacts {
            deadline_detection: None,
            transport: None,
            executors: None,
            arrival_waits_a_pass: v,
            timing: None,
            wcet: None,
            wcet_profile: None,
            clocks: crate::clock_offset::ClockFacts::default(),
            startup: Default::default(),
            rmw_locks: None,
            rmw_tasks: None,
            session_drive: None,
            rmw_write: None,
            measure_whole_tail: false,
            executor_capacity: None,
            board_cores: None,
        }
    }

    /// #6328 -- a profile with no sub-table renders exactly as
    /// `toml::to_string` wrote it before (fields in declared order), and a
    /// sub-table's header is rooted under the profile's own table.
    #[test]
    fn a_profile_renders_in_field_order_with_its_sub_tables_under_it() {
        let stated: crate::timing_profile::TimingProfile = toml::from_str(
            "board = \"b\"\nsource = \"stated\"\ntick_us = 1000\ncontext_switch_us = 3\n",
        )
        .unwrap();
        let mut out = String::new();
        render_table(&mut out, "x", &stated);
        assert_eq!(out, format!("\n[x]\n{}", toml::to_string(&stated).unwrap()));

        let measured: crate::timing_profile::TimingProfile = toml::from_str(
            "board = \"b\"\nsource = \"measured\"\nrun = \"r\"\n[conditions]\n\
             runner = \"hardware\"\ncommit = \"c\"\nbuild = \"b\"\nload = \"l\"\n",
        )
        .unwrap();
        let mut out = String::new();
        render_table(&mut out, "image.t.timing", &measured);
        assert!(
            out.contains("\n[image.t.timing.conditions]\nrunner = \"hardware\"\n"),
            "{out}"
        );
        assert!(!out.contains("\n[conditions]"), "{out}");
    }

    // GitHub #6861: the boot worker's drain is costed by the image's timing
    // profile, over the sessions the road names (or the backend's own fact
    // when it names none); a cost the backend states itself is kept, and
    // with no profile the cost stays unstated.
    #[test]
    fn the_timing_profile_costs_the_drain_over_the_images_sessions() {
        use crate::rta::{SessionDrive, SessionLink, Term, TermEvidence};
        let z = "zenoh.drive_io_cost";
        let caller = |c: Option<u64>, sessions: usize| SessionDrive::Caller {
            c: c.map(|us| Term {
                us,
                evidence: TermEvidence::Stated,
            }),
            fact: z.into(),
            sessions: (0..sessions)
                .map(|i| SessionLink {
                    session: format!("s{i}"),
                    fact: z.into(),
                    min_frame_gap_us: Some(10),
                    unknown: None,
                })
                .collect(),
            link_callback: None,
            session_deadline_us: None,
            session_deadline_unrated: None,
            reconnect: Some(crate::rta::SessionReconnect::Off),
        };
        let costed = |timing: Option<&str>, drive: SessionDrive| {
            ImageFacts {
                timing: timing.map(|t| toml::from_str(t).unwrap()),
                session_drive: Some(drive),
                ..ImageFacts::default()
            }
            .session_drive_costed()
        };
        let profile = "board = \"b\"\nsource = \"stated\"\n\
                       [drive_io_cost_us]\nzenoh = { frame_us = 40, idle_us = 6 }\n";
        let cost = |d: Option<SessionDrive>| match d {
            Some(SessionDrive::Caller { c, .. }) => c.map(|t| t.us),
            other => panic!("{other:?}"),
        };
        assert_eq!(cost(costed(Some(profile), caller(None, 0))), Some(40));
        assert_eq!(cost(costed(Some(profile), caller(None, 2))), Some(46));
        assert_eq!(cost(costed(Some(profile), caller(Some(7), 2))), Some(7));
        assert_eq!(cost(costed(None, caller(None, 1))), None);
        let silent = "board = \"b\"\nsource = \"stated\"\n";
        assert_eq!(cost(costed(Some(silent), caller(None, 1))), None);
        assert_eq!(
            costed(Some(profile), SessionDrive::Task),
            Some(SessionDrive::Task)
        );
    }

    #[test]
    fn render_and_parse_round_trip() {
        let mut f = ImageFactsFile::default();
        f.images.insert(Some("board".into()), facts(Some(true)));
        // GitHub #6820 -- a measurement build, and only it, says so.
        f.images.insert(
            Some("measured".into()),
            ImageFacts {
                measure_whole_tail: true,
                executor_capacity: None,
                ..facts(None)
            },
        );
        // GitHub #6307 -- the board's core count, and the host's word.
        f.images.insert(
            Some("host".into()),
            ImageFacts {
                board_cores: Some(crate::cores::BoardCores::Host),
                ..facts(None)
            },
        );
        f.images.insert(
            Some("dual".into()),
            ImageFacts {
                board_cores: Some(crate::cores::BoardCores::Count(2)),
                ..facts(None)
            },
        );
        // GitHub #7573 -- both anchors.
        for (id, anchor) in [
            ("take", DeadlineAnchor::Take),
            ("arrival", DeadlineAnchor::Arrival),
        ] {
            f.images.insert(
                Some(id.into()),
                ImageFacts {
                    deadline_detection: Some(DeadlineDetection { anchor }),
                    ..facts(None)
                },
            );
        }
        f.images.insert(Some("odd id".into()), facts(Some(false)));
        f.images.insert(
            Some("ticked".into()),
            ImageFacts {
                deadline_detection: None,
                transport: Some(crate::guard_hops::TransportFacts {
                    local: vec![
                        crate::guard_hops::HopStage::ServerInPublisher {},
                        crate::guard_hops::HopStage::Queue {
                            depth: 4,
                            on_full: crate::guard_hops::QueueFull::OverwriteOldest,
                        },
                    ],
                    remote: vec![
                        crate::guard_hops::HopStage::Fragment { payload: 57 },
                        crate::guard_hops::HopStage::Unstated {
                            component: "link".into(),
                            missing: vec!["the link's background traffic".into()],
                        },
                        crate::guard_hops::HopStage::ServerInLevel {},
                    ],
                    message_bytes: BTreeMap::from([
                        (
                            "/cmd".to_string(),
                            crate::guard_hops::MessageSize::Known { bytes: 96 },
                        ),
                        (
                            "/odom".to_string(),
                            crate::guard_hops::MessageSize::Unstated {
                                reason: "refused".into(),
                            },
                        ),
                    ]),
                }),
                session_drive: Some(crate::rta::SessionDrive::Caller {
                    c: Some(crate::rta::Term {
                        us: 12,
                        evidence: crate::rta::TermEvidence::Measured { run: "r1".into() },
                    }),
                    fact: "zenoh.drive_io_cost".into(),
                    sessions: vec![
                        crate::rta::SessionLink {
                            session: "eth0".into(),
                            fact: "zenoh.drive_io_cost".into(),
                            min_frame_gap_us: Some(7),
                            unknown: None,
                        },
                        crate::rta::SessionLink {
                            session: "uart1".into(),
                            fact: "xrce.drive_io_cost".into(),
                            min_frame_gap_us: None,
                            unknown: Some("board `b` states no `[net.uart1]`".into()),
                        },
                    ],
                    link_callback: None,
                    session_deadline_us: None,
                    session_deadline_unrated: None,
                    reconnect: Some(crate::rta::SessionReconnect::Off),
                }),
                executors: Some(BTreeMap::from([
                    (
                        "demo/talker".to_string(),
                        crate::rta::ExecutorPass::default(),
                    ),
                    (
                        "demo/odd exe".to_string(),
                        crate::rta::ExecutorPass {
                            logical_execution_time: true,
                            narrow_trigger: true,
                            opens_own_executor: false,
                            registers_wake_source: false,
                            pass_tail: None,
                            pass_wake: None,
                            measure_whole_tail: false,
                            executor_capacity: None,
                        },
                    ),
                ])),
                arrival_waits_a_pass: None,
                timing: Some(
                    toml::from_str(
                        "board = \"b\"\nsource = \"measured\"\nrun = \"r1\"\n\
                         tick_us = 1000\ncontext_switch_us = 3\ncrpd_us = 0\n\
                         [conditions]\nrunner = \"hardware\"\ncommit = \"c0ffee\"\n\
                         build = \"release\"\nload = \"the suite alone\"\nclock_hz = 25000000\n\
                         [[interrupts]]\nname = \"eth-rx\"\nhandler_us = 6\n\
                         min_interarrival_us = 100\n\
                         [[interrupts]]\nname = \"can rx\"\nhandler_us = 2\n\
                         min_interarrival_us = 250\n",
                    )
                    .unwrap(),
                ),
                // Every boundary shape: a bare observation, a bound with
                // each method, each suspension spelling, a quoted key, and
                // free text that looks like a table header.
                wcet: Some(
                    toml::from_str(
                        "cpu = \"cortex-m4\"\nclock_hz = 168000000\nprofile = \"p\"\n\
                         measured_at_commit = \"c0ffee\"\ncounter_valid = true\n\
                         source = \"nros.wcet.measurements/1\"\nmargin_percent = 20.5\n\
                         coverage = \"\"\"\nfixed inputs\n[not.a.table]\n\"\"\"\n\
                         [boundaries.\"/talker/tick\"]\nmin_observed_cycles = 10\n\
                         max_observed_cycles = 20\niterations = 1000\nbound_cycles = 30\n\
                         suspension = \"none\"\n\
                         [boundaries.\"/talker/tick\".bound_method]\nkind = \"static\"\n\
                         tool = \"ait\"\n\
                         [boundaries.\"/listener/on msg\"]\nmin_observed_cycles = 1\n\
                         max_observed_cycles = 2\niterations = 3\nbound_cycles = 4\n\
                         suspension = { s_us = 7 }\n\
                         [boundaries.\"/listener/on msg\".bound_method]\n\
                         kind = \"probabilistic\"\ntool = \"mbpta\"\nexceedance = 1e-9\n\
                         [boundaries.\"/listener/poll\"]\nmin_observed_cycles = 1\n\
                         max_observed_cycles = 2\niterations = 3\nsuspension = \"unbounded\"\n",
                    )
                    .unwrap(),
                ),
                wcet_profile: Some("stm32 \"f4\"".into()),
                // A network with a bound, one whose clock nobody states, and
                // an odd name; an image alongside.
                clocks: crate::clock_offset::ClockFacts {
                    networks: Some(
                        [
                            (
                                "ctrl".to_string(),
                                Some(crate::clock_offset::ClockSync {
                                    sync: crate::clock_offset::ClockMethod::Gptp,
                                    offset_bound_us: Some(2),
                                }),
                            ),
                            ("lab net".to_string(), None),
                        ]
                        .into(),
                    ),
                    alongside: Some(vec!["zephyr".into()]),
                },
                startup: crate::horizons::StartupFacts {
                    session_us: Some(200_000),
                    discovery_us: None,
                    lifecycle_activation_us: Some(10_000),
                },
                // GitHub #6456: both holder kinds, a lock with no protocol.
                rmw_locks: Some(vec![
                    crate::rta::RmwLockFact {
                        name: "zp.tx".into(),
                        protocol: Some(crate::rta::LockProtocol::Inheritance),
                        io: true,
                        nests: Some(true),
                        evidence: crate::evidence::Evidence::Declared,
                        users: vec![
                            crate::rta::HolderUse {
                                holder: crate::rta::Holder::Callbacks {
                                    class: crate::rta::CallbackClass::Callbacks,
                                },
                                cs_us: 0,
                            },
                            crate::rta::HolderUse {
                                holder: crate::rta::Holder::Task {
                                    name: "zpico_exec".into(),
                                },
                                cs_us: 5,
                            },
                        ],
                    },
                    crate::rta::RmwLockFact {
                        name: "plain".into(),
                        protocol: None,
                        io: false,
                        nests: None,
                        evidence: crate::evidence::Evidence::Measured,
                        users: vec![],
                    },
                ]),
                // GitHub #6689: every release kind, a stated and an
                // unstated cost, each suspension spelling.
                rmw_tasks: Some(vec![crate::rta::BackendTaskFact {
                    name: "zpico_exec".into(),
                    evidence: crate::evidence::Evidence::Measured,
                    work: vec![
                        crate::rta::BackendWork {
                            name: "message".into(),
                            release: crate::rta::WorkRelease::PerMessage,
                            c_us: Some(40),
                            suspension: Some(crate::rta::Suspension::None),
                            evidence: None,
                            run: None,
                        },
                        crate::rta::BackendWork {
                            name: "keep-alive".into(),
                            release: crate::rta::WorkRelease::Periodic {
                                period_us: 3_333_000,
                            },
                            c_us: None,
                            suspension: Some(crate::rta::Suspension::Bounded { s_us: 7 }),
                            evidence: None,
                            run: None,
                        },
                        crate::rta::BackendWork {
                            name: "discovery".into(),
                            release: crate::rta::WorkRelease::Unstated {
                                why: "its `discovery` work states no release".into(),
                            },
                            c_us: Some(3),
                            suspension: Some(crate::rta::Suspension::Unbounded),
                            evidence: None,
                            run: None,
                        },
                    ],
                }]),
                rmw_write: None,
                measure_whole_tail: false,
                executor_capacity: None,
                board_cores: None,
            },
        );
        f.images.insert(
            None,
            ImageFacts {
                deadline_detection: None,
                transport: None,
                session_drive: Some(crate::rta::SessionDrive::Task),
                // Stated for no node, which is not unstated.
                executors: Some(BTreeMap::new()),
                arrival_waits_a_pass: Some(true),
                // A board that states it has no interrupt sources.
                timing: Some(
                    toml::from_str("board = \"b\"\nsource = \"stated\"\ninterrupts = []\n")
                        .unwrap(),
                ),
                // A host profile that measured no boundary, its clock rate
                // unknown by convention.
                wcet: Some(
                    toml::from_str(
                        "cpu = \"host\"\nprofile = \"dev\"\nclock_hz = 0\n\
                         measured_at_commit = \"c\"\ncounter_valid = true\nsource = \"s\"\n",
                    )
                    .unwrap(),
                ),
                wcet_profile: Some("host-x86_64-dev".into()),
                // On no network and alone: stated, and not the same as
                // unknown.
                clocks: crate::clock_offset::ClockFacts {
                    networks: Some(BTreeMap::new()),
                    alongside: Some(vec![]),
                },
                startup: Default::default(),
                // Stated as none, which is not unstated.
                rmw_locks: Some(vec![]),
                rmw_tasks: Some(vec![]),
                rmw_write: None,
                measure_whole_tail: false,
                executor_capacity: None,
                board_cores: None,
            },
        );
        let text = f.render();
        assert_eq!(ImageFactsFile::parse(&text, Path::new("x")).unwrap(), f);
    }

    #[test]
    fn an_image_the_file_does_not_name_has_no_facts() {
        let mut f = ImageFactsFile::default();
        f.images.insert(Some("a".into()), facts(Some(true)));
        assert_eq!(f.for_image(Some("a")), facts(Some(true)));
        assert_eq!(f.for_image(Some("b")), facts(None));
        assert_eq!(f.for_image(None), facts(Some(true)), "the only entry");
        f.images.insert(Some("c".into()), facts(Some(false)));
        assert_eq!(f.for_image(None), facts(None), "several, none chosen");
    }

    #[test]
    fn a_missing_file_is_no_facts_and_a_bad_value_is_refused() {
        // No `tempfile` dev-dependency here (adding one would move the lock).
        let dir = std::env::temp_dir().join(format!("nros-image-facts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read_in(&dir, None).unwrap(), (facts(None), None));
        std::fs::write(
            dir.join(IMAGE_FACTS_FILE),
            "[system]\narrival_waits_a_pass = \"yes\"\n",
        )
        .unwrap();
        assert!(read_in(&dir, None).is_err());
        std::fs::write(
            dir.join(IMAGE_FACTS_FILE),
            "[system.timing]\nboard = \"b\"\nsource = \"stated\"\nctx_us = 3\n",
        )
        .unwrap();
        assert!(
            read_in(&dir, None).is_err(),
            "an overhead this reader does not know is refused, never dropped"
        );
        std::fs::write(
            dir.join(IMAGE_FACTS_FILE),
            "[system]\nwcet_profile = \"t\"\n\
             [system.wcet]\ncpu = \"c\"\nprofile = \"p\"\nmeasured_at_commit = \"c\"\n\
             counter_valid = true\nsource = \"s\"\n\
             [system.wcet.boundaries.\"/n/p\"]\nmin_observed_cycles = 1\n\
             max_observed_cycles = 2\niterations = 3\nblocking_us = 4\n",
        )
        .unwrap();
        let err = read_in(&dir, None).unwrap_err();
        assert!(
            err.contains("`system.wcet.boundaries.\"/n/p\".blocking_us`"),
            "a cost term this reader does not know is refused, never dropped: {err}"
        );
        // A margin that would make a bound 0 is refused here too, not only
        // where `system.toml` selects the profile.
        for m in ["nan", "inf", "-1.0"] {
            std::fs::write(
                dir.join(IMAGE_FACTS_FILE),
                format!(
                    "[system]\nwcet_profile = \"t\"\n\
                     [system.wcet]\ncpu = \"c\"\nprofile = \"p\"\nmeasured_at_commit = \"c\"\n\
                     counter_valid = true\nsource = \"s\"\nmargin_percent = {m}\n"
                ),
            )
            .unwrap();
            let err = read_in(&dir, None).unwrap_err();
            assert!(err.contains("margin_percent"), "{m}: {err}");
        }
        // A zero clock rate is the host convention, and only a host
        // profile's: the name it was selected by decides.
        let zero_clock = |name: Option<&str>, wcet: bool| {
            let mut text = String::from("[system]\n");
            if let Some(n) = name {
                text.push_str(&format!("wcet_profile = {n:?}\n"));
            }
            if wcet {
                text.push_str(
                    "[system.wcet]\ncpu = \"c\"\nprofile = \"release\"\nclock_hz = 0\n\
                     measured_at_commit = \"c\"\ncounter_valid = true\nsource = \"s\"\n",
                );
            }
            std::fs::write(dir.join(IMAGE_FACTS_FILE), text).unwrap();
            read_in(&dir, None)
        };
        let (read, _) = zero_clock(Some("host-x"), true).unwrap();
        assert_eq!(read.wcet_profile.as_deref(), Some("host-x"));
        assert_eq!(read.wcet.and_then(|p| p.clock_hz), Some(0));
        let err = zero_clock(Some("stm32"), true).unwrap_err();
        assert!(
            err.contains("`system.wcet`") && err.contains("clock_hz"),
            "a target profile's zero clock rate is refused: {err}"
        );
        let err = zero_clock(None, true).unwrap_err();
        assert!(
            err.contains("`system.wcet_profile`"),
            "a profile without the name it was selected by is refused: {err}"
        );
        let err = zero_clock(Some("host-x"), false).unwrap_err();
        assert!(
            err.contains("`system.wcet_profile`") && err.contains("`system.wcet`"),
            "a name without a profile is refused: {err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
