//! `nros trace show --observed`: a decoded capture reduced to what each
//! callback was OBSERVED to do, keyed by the callback ids the real-time
//! levels use, for `nros rt compare` to read beside them.
//!
//! The reduction never guesses. A callback the capture cannot tie to exactly
//! one callback of the model, or whose numbers the capture cannot state, is a
//! refused row with its reason, never a row with a number in it:
//!
//! - **The join is the host's.** A registration carries a kind and a name: the
//!   resolved topic, service or action name of an endpoint callback, and
//!   `timer@<period>us` for a timer. Endpoint callbacks join on (kind, the
//!   name resolved against each candidate node, the contract join's own rule);
//!   timers on their exact declared period, never a tolerance. One handle names
//!   one callback id and one id is named by one handle, or both are refused.
//! - **A capture the join cannot read is refused whole**: a handle at 256 or
//!   more (a name chunk carries 8 handle bits), or a handle registered twice
//!   (two executors' slots are told apart only by context switches, which the
//!   ring does not record).
//! - **A job's release is the one recorded with it.** For every job the
//!   executor records a release and its lag right before the job's start, all
//!   for the job's handle, so a job pairs with the release and lag right
//!   before its start on its own handle, whatever other handles did in
//!   between. A broken triple next to a gap (or the capture's edge) excludes
//!   that job and counts it; one with no gap anywhere near is a recorder
//!   defect, and the whole capture is refused.
//! - **Durations** below the capture's clock resolution are raised to it,
//!   then every duration is rounded UP to whole microseconds.

// GitHub #7073 (the A2 step); the format is the one `nros rt compare` reads.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use eyre::{Result, WrapErr, bail, eyre};
use nros_orchestration_ir::callback_record::{
    CallbackKind, CallbackRecord, callback_records, timer_period_exact_us,
};
use ros_launch_manifest_model::SystemModel;
use serde_json::{Map, Value, json};

use crate::cmd::trace_decode::{Decoded, Event};

/// The schema name of the file `--observed` writes.
pub const OBSERVED_SCHEMA: &str = "nros.rt.observed/1";

/// Callback names longer than this are truncated by the executor
/// (`nros_node::executor::trace_marker::NAME_MAX`), so a name this long may be
/// the prefix of a longer one.
const NAME_MAX: usize = 64;

/// Handles a name chunk can tell apart (it carries the handle's low 8 bits).
const HANDLES: u32 = 256;

/// The release lag (24 bits, µs) that says the executor's clock is overridden.
const LAG_CLOCK_OVERRIDDEN: u32 = 0x00ff_ffff;
/// The release lag that says a real lag saturated.
const LAG_SATURATED: u32 = 0x00ff_fffe;

/// One handle the reduction could not report, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub handle: u32,
    pub name: Option<String>,
    /// The callback id, when the handle joined one before its row was refused.
    pub callback: Option<String>,
    pub reason: String,
}

impl Refusal {
    fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("handle".into(), json!(self.handle));
        m.insert("name".into(), json!(self.name));
        if let Some(c) = &self.callback {
            m.insert("callback".into(), json!(c));
        }
        m.insert("reason".into(), json!(self.reason));
        Value::Object(m)
    }

    /// The refusal as one line of text.
    #[must_use]
    pub fn text(&self) -> String {
        let who = match (&self.callback, &self.name) {
            (Some(c), _) => format!("handle {} ({c})", self.handle),
            (None, Some(n)) => format!("handle {} (`{n}`)", self.handle),
            (None, None) => format!("handle {}", self.handle),
        };
        format!("refused {who}: {}", self.reason)
    }
}

/// A reduced capture: the `nros.rt.observed/1` document and its refusals.
#[derive(Debug, Clone)]
pub struct Observed {
    pub doc: Value,
    pub refused: Vec<Refusal>,
}

// The model carries no image name, so which image it belongs to is read from
// its LOCATION. That alone passes a model rebuilt after the levels were
// written, so [`model_matches_levels`] also compares the model's sha256 with
// the one the image's tir level records (GitHub #7587).

/// What the image check found: the image the model belongs to.
pub fn image_of_model(model: &Path, image: Option<&str>) -> Result<String> {
    let bringup = crate::model_gate::infer_bringup_dir(model).ok_or_else(|| {
        eyre!(
            "{} is not a model `nros configure` resolved into a bringup's build tree \
             (`<workspace>/build/nros/models/<bringup>/`), so which image it belongs to \
             cannot be checked. Pass the model `nros configure` resolved for the image",
            model.display()
        )
    })?;
    let toml_path = bringup.join("system.toml");
    let text = nros_system_include::read_to_string(&toml_path)
        .wrap_err_with(|| format!("reading {}", toml_path.display()))?;
    let sys = toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&text)
        .wrap_err_with(|| format!("parsing {}", toml_path.display()))?;
    let want = std::fs::canonicalize(model)
        .wrap_err_with(|| format!("reading the model {}", model.display()))?;
    let mut images: BTreeMap<String, Result<bool, String>> = BTreeMap::new();
    for (id, img) in crate::cmd::build::effective_images(&sys) {
        let img = match &sys.image_defaults {
            Some(base) => img.with_base(base),
            None => img,
        };
        let verdict = crate::cmd::ws::image_model_rel(&bringup, &img).map(|rel| {
            nros_orchestration_ir::model_location::model_search_paths(&bringup, &rel)
                .iter()
                .any(|c| std::fs::canonicalize(c).is_ok_and(|c| c == want))
        });
        images.insert(id, verdict);
    }
    let listed = || images.keys().cloned().collect::<Vec<_>>().join(", ");
    match image {
        Some(name) => match images.get(name) {
            None => bail!(
                "{} declares no image `{name}` (it declares: {}), so the model {} is not \
                 that image's",
                toml_path.display(),
                listed(),
                model.display()
            ),
            Some(Ok(true)) => Ok(name.to_string()),
            Some(Ok(false)) => bail!(
                "image `{name}` of {} is not built from the model {}: its launch and \
                 arguments resolve to another model",
                toml_path.display(),
                model.display()
            ),
            Some(Err(why)) => bail!("image `{name}`: {why}"),
        },
        None => {
            let mine: Vec<&String> = images
                .iter()
                .filter(|(_, v)| matches!(v, Ok(true)))
                .map(|(k, _)| k)
                .collect();
            match mine.as_slice() {
                [one] => Ok((*one).clone()),
                [] => bail!(
                    "no image of {} is built from the model {}; name one with --image",
                    toml_path.display(),
                    model.display()
                ),
                several => bail!(
                    "images {} of {} are all built from the model {}; name one with --image",
                    several
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    toml_path.display(),
                    model.display()
                ),
            }
        }
    }
}

/// The build directory a model `nros configure` resolved into
/// `<build>/nros/models/<bringup>/` sits in, where the image's levels are
/// written too, and the bringup's name; `None` for a model anywhere else.
fn build_root_of(model: &Path) -> Option<(PathBuf, String)> {
    let bringup = model.parent()?;
    let models = bringup.parent()?;
    let nros = models.parent()?;
    let build = nros.parent()?;
    let name = bringup.file_name()?.to_str()?.to_string();
    (models.file_name()? == "models"
        && nros.file_name()? == "nros"
        && build.file_name()? == "build")
        .then(|| (build.to_path_buf(), name))
}

/// Refuse a model that is not the one `image`'s real-time levels were derived
/// from: the tir level records the sha256 of its model (GitHub #7587), and a
/// model edited or rebuilt since hashes differently.
///
/// It refuses only when every level it compares is provably this bringup's
/// image and states a hash, and none is this model's. A build directory that
/// resolved more than one bringup is read only under `<build>/<bringup>/`,
/// where `nros build` writes that bringup's levels, because another bringup
/// may have an image of the same name whose levels say nothing about this
/// model. A level that is stale or states no hash (`null`, or written before
/// the field existed) may be the image's own, so it leaves the location
/// check to answer, as does a model outside a build directory or an image
/// with no level here.
pub fn model_matches_levels(model: &Path, image: &str) -> Result<()> {
    let Some((root, bringup)) = build_root_of(model) else {
        return Ok(());
    };
    let models = root.join("nros").join("models");
    let bringups = std::fs::read_dir(&models)
        .wrap_err_with(|| format!("reading {}", models.display()))?
        .filter(|e| e.as_ref().is_ok_and(|e| e.path().is_dir()))
        .count();
    let own = root.join(&bringup);
    let mut stated = Vec::new();
    for f in crate::cmd::rt_levels::find(&root, &[nros_rt_driver::Emit::Tir])? {
        if f.image != image || (bringups > 1 && !f.path.starts_with(&own)) {
            continue;
        }
        if f.stale {
            return Ok(());
        }
        let text = std::fs::read_to_string(&f.path)
            .wrap_err_with(|| format!("reading {}", f.path.display()))?;
        let level: Value =
            serde_json::from_str(&text).map_err(|e| eyre!("reading {}: {e}", f.path.display()))?;
        let Some(h) = level["model_sha256"].as_str() else {
            return Ok(());
        };
        stated.push((f.path, h.to_string()));
    }
    if stated.is_empty() {
        return Ok(());
    }
    let mine = crate::codegen::entry::model_sha256(model).map_err(|e| eyre!(e))?;
    if stated.iter().any(|(_, h)| *h == mine) {
        return Ok(());
    }
    let levels = stated
        .iter()
        .map(|(p, h)| format!("{} names {h}", p.display()))
        .collect::<Vec<_>>()
        .join("; ");
    bail!(
        "{} (sha256 {mine}) is not the model image `{image}`'s real-time levels were derived \
         from: {levels}. It was edited or rebuilt after them; rebuild the image, so the levels \
         are its own, or pass the model they name",
        model.display()
    )
}

/// Read the model at `path`.
pub fn read_model(path: &Path) -> Result<SystemModel> {
    let text =
        std::fs::read_to_string(path).wrap_err_with(|| format!("reading {}", path.display()))?;
    SystemModel::from_yaml_str(&text).map_err(|e| eyre!("reading {}: {e}", path.display()))
}

/// One callback of the model a trace handle may join.
struct Candidate {
    id: String,
    node: String,
    kind: CallbackKind,
    /// The resolved names its endpoint registers on (empty for a timer).
    names: BTreeSet<String>,
    /// A timer's period: exact, or as stated when it is not whole µs.
    period: Option<Result<u64, f64>>,
}

/// The callbacks of `records`, one per callback id: a subscription the
/// real-time levels split per arrival stream (`queue_shared_by`) is several
/// records with one id, and one candidate.
fn candidates(model: &SystemModel, records: Vec<CallbackRecord>) -> Vec<Candidate> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let st = &model.structure;
    for r in records {
        if !seen.insert(r.callback.clone()) {
            continue;
        }
        let mut names = BTreeSet::new();
        let id = r.callback.as_str();
        let has = |v: &Vec<String>| v.iter().any(|e| e == id);
        match r.kind {
            CallbackKind::Subscription => {
                names.extend(
                    st.topics
                        .iter()
                        .filter(|(_, w)| has(&w.subscribers))
                        .map(|(t, _)| t.clone()),
                );
            }
            CallbackKind::ServiceServer | CallbackKind::ServiceClient => {
                let server = r.kind == CallbackKind::ServiceServer;
                names.extend(
                    st.services
                        .iter()
                        .filter(|(_, w)| has(if server { &w.server } else { &w.client }))
                        .map(|(t, _)| t.clone()),
                );
            }
            CallbackKind::ActionServer | CallbackKind::ActionClient => {
                let server = r.kind == CallbackKind::ActionServer;
                names.extend(
                    st.actions
                        .iter()
                        .filter(|(_, w)| has(if server { &w.server } else { &w.client }))
                        .map(|(t, _)| t.clone()),
                );
            }
            _ => {}
        }
        out.push(Candidate {
            period: (r.kind == CallbackKind::Timer)
                .then(|| timer_period_exact_us(model, id))
                .flatten(),
            id: r.callback,
            node: r.node,
            kind: r.kind,
            names,
        });
    }
    out
}

/// The model kinds a registration's kind can be. A service client folds onto
/// its server's kind on the wire, and an action client onto its server's.
fn model_kinds(trace_kind: &str) -> Option<&'static [CallbackKind]> {
    Some(match trace_kind {
        "subscription" => &[CallbackKind::Subscription],
        "service" => &[CallbackKind::ServiceServer, CallbackKind::ServiceClient],
        "action-server" => &[CallbackKind::ActionServer, CallbackKind::ActionClient],
        _ => return None,
    })
}

/// `timer@<n>us`, with `n` written the way the executor writes it.
fn timer_period(name: &str) -> Option<u64> {
    let n = name.strip_prefix("timer@")?.strip_suffix("us")?;
    let v: u64 = n.parse().ok()?;
    (v.to_string() == n).then_some(v)
}

/// The callback ids `handle`'s registration names, or why it names none.
fn join_one(
    name: &str,
    kind: &str,
    model: &SystemModel,
    cands: &[Candidate],
) -> Result<String, String> {
    if kind == "timer" {
        let Some(period) = timer_period(name) else {
            return Err(format!(
                "a timer registered as `{name}`, not `timer@<period>us`, so its period is not known"
            ));
        };
        let mut exact = Vec::new();
        for c in cands.iter().filter(|c| c.kind == CallbackKind::Timer) {
            match c.period {
                Some(Ok(p)) if p == period => exact.push(c.id.as_str()),
                Some(Err(stated)) if (stated - period as f64).abs() < 1.0 => {
                    return Err(format!(
                        "the model's timer {} has a period of {stated:.3} us, which is not a whole \
                         number of microseconds, so it cannot be compared with {period} us exactly",
                        c.id
                    ));
                }
                _ => {}
            }
        }
        return match exact.as_slice() {
            [one] => Ok((*one).to_string()),
            [] => Err(format!("no timer in the model has a period of {period} us")),
            many => Err(format!(
                "{} timers with period {period} us: {}",
                many.len(),
                many.join(", ")
            )),
        };
    }
    let Some(kinds) = model_kinds(kind) else {
        return Err(format!(
            "a {kind} is not a callback the model's levels name"
        ));
    };
    let mut hits = Vec::new();
    let mut unresolved = Vec::new();
    for c in cands.iter().filter(|c| kinds.contains(&c.kind)) {
        let resolved = match model.structure.nodes.get(&c.node) {
            Some(node) => crate::contract_join::resolve_on_node(&c.node, node, name),
            None if name.starts_with('/') => Ok(name.to_string()),
            None => Err(format!(
                "the model has no node `{}` to resolve `{name}` on",
                c.node
            )),
        };
        match resolved {
            Ok(r) if c.names.contains(&r) => hits.push(c.id.as_str()),
            Ok(_) => {}
            Err(why) => unresolved.push(why),
        }
    }
    match hits.as_slice() {
        [one] => Ok((*one).to_string()),
        [] if !unresolved.is_empty() => Err(format!(
            "no {kind} in the model registers on `{name}` ({})",
            unresolved.join("; ")
        )),
        [] => Err(format!("no {kind} in the model registers on `{name}`")),
        many => Err(format!(
            "{} callbacks in the model register a {kind} on `{name}`: {}",
            many.len(),
            many.join(", ")
        )),
    }
}

/// Join every registered handle to one callback id, one to one.
fn join(
    d: &Decoded,
    model: &SystemModel,
    cands: &[Candidate],
) -> Result<(BTreeMap<u32, String>, Vec<Refusal>)> {
    let mut kinds: BTreeMap<u32, String> = BTreeMap::new();
    // A handle whose registration a gap directly follows: its name chunks
    // may be among what was lost.
    let mut gap_after: BTreeSet<u32> = BTreeSet::new();
    for (i, e) in d.events.iter().enumerate() {
        if let Event::Register { handle, kind, .. } = e {
            if kinds.insert(*handle, kind.clone()).is_some() {
                bail!(
                    "handle {handle} is registered twice in this capture. Two executors' \
                     callbacks share slot numbers and are told apart only by context switches, \
                     which the trace ring does not record, so no handle of this capture can be \
                     attributed"
                );
            }
            if matches!(d.events.get(i + 1), Some(Event::Gap { .. })) {
                gap_after.insert(*handle);
            }
        }
    }
    let names: BTreeMap<u32, &str> = d
        .callbacks
        .iter()
        .filter_map(|c| Some((c.handle, c.name.as_deref()?)))
        .collect();
    let mut refused = Vec::new();
    let mut joined: BTreeMap<u32, String> = BTreeMap::new();
    for (&handle, kind) in &kinds {
        let name = names.get(&handle).copied();
        let refuse = |reason: String| Refusal {
            handle,
            name: name.map(str::to_string),
            callback: None,
            reason,
        };
        let Some(name) = name else {
            refused.push(refuse(format!(
                "its {kind} registration carries no name in the capture"
            )));
            continue;
        };
        if gap_after.contains(&handle) {
            refused.push(refuse(
                "events were lost right after its registration, so its name may be incomplete"
                    .to_string(),
            ));
            continue;
        }
        if name.len() >= NAME_MAX {
            refused.push(refuse(format!(
                "its name is {} bytes, the length the executor truncates names to, so it may be \
                 the start of a longer one",
                name.len()
            )));
            continue;
        }
        match join_one(name, kind, model, cands) {
            Ok(id) => {
                joined.insert(handle, id);
            }
            Err(why) => refused.push(refuse(why)),
        }
    }
    // One id, one handle.
    let mut by_id: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    for (h, id) in &joined {
        by_id.entry(id.as_str()).or_default().push(*h);
    }
    let shared: Vec<(String, Vec<u32>)> = by_id
        .into_iter()
        .filter(|(_, hs)| hs.len() > 1)
        .map(|(id, hs)| (id.to_string(), hs))
        .collect();
    for (id, hs) in shared {
        let list = hs.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
        for h in hs {
            joined.remove(&h);
            refused.push(Refusal {
                handle: h,
                name: names.get(&h).map(|s| s.to_string()),
                callback: None,
                reason: format!("handles {list} all name the callback {id}"),
            });
        }
    }
    Ok((joined, refused))
}

/// Where a handle is in its current job's release (32), lag (34), start (18).
#[derive(Debug, Default, Clone, Copy)]
enum Triple {
    #[default]
    Idle,
    /// A release read; `gap_near`: a gap lay right before or after it.
    Release {
        t_ns: u64,
        entry: usize,
        gap_near: bool,
    },
    /// A release and its lag read: the release instant, or why it has none.
    Lag {
        release: Result<u64, &'static str>,
        entry: usize,
        gap_near: bool,
    },
    /// The next start belongs to a job already excluded and counted.
    Excluded,
}

/// A job that has started.
#[derive(Debug, Clone, Copy)]
struct Open {
    start: u64,
    /// Its release instant, when it is paired.
    release: Option<u64>,
}

/// What one handle did, as the walk over the timeline found it.
#[derive(Debug, Default)]
struct Walk {
    jobs: u64,
    max_exec_ns: Option<u64>,
    max_response_ns: Option<u64>,
    /// Which `response_from` values its releases carried, 1 to 4 (0 unused).
    rf_seen: [bool; 5],
    open: Option<Open>,
    triple: Triple,
    /// A gap since this handle's previous event (or the capture's lost head).
    gap_since: bool,
    excluded: u64,
    refused: Option<String>,
}

const CLOCK_OVERRIDDEN: &str = "the executor's clock was overridden when a release was \
                                recorded, so the release instant cannot be reproduced";
const LAG_SATURATED_WHY: &str = "a release lag saturated (it was 16.7 s or more), so the \
                                 release instant is not known";

impl Walk {
    fn refuse(&mut self, why: String) {
        self.refused.get_or_insert(why);
    }

    /// A broken release triple: next to a gap, its job is excluded and
    /// counted; with no gap, the recorder broke its own contract.
    fn broken(&mut self, gap: bool, handle: u32, entry: usize, what: &str) -> Result<()> {
        if gap {
            self.excluded += 1;
            return Ok(());
        }
        bail!(
            "handle {handle}, capture entry {entry}: {what}, with no gap next to it. The \
             executor records a release, its lag and the job's start together for every job, \
             so this capture is refused as a recorder defect"
        )
    }

    /// The pieces of the triple in progress were never followed by its start.
    fn abandon(&mut self, gap_now: bool, handle: u32) -> Result<()> {
        match std::mem::take(&mut self.triple) {
            Triple::Release {
                entry, gap_near, ..
            } => self.broken(
                gap_near || gap_now,
                handle,
                entry,
                "a release is not followed by its lag and the job's start",
            ),
            Triple::Lag {
                entry, gap_near, ..
            } => self.broken(
                gap_near || gap_now,
                handle,
                entry,
                "a release and its lag are not followed by the job's start",
            ),
            Triple::Idle | Triple::Excluded => Ok(()),
        }
    }
}

/// Walk the timeline once, pairing each job with its own release triple.
fn walk(d: &Decoded) -> Result<BTreeMap<u32, Walk>> {
    let has_releases: BTreeSet<u32> = d
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Release { handle, .. } => Some(*handle),
            _ => None,
        })
        .collect();
    // The ring overwrote its oldest records: the capture starts mid-stream,
    // as after a gap.
    let head_lost = d.header.overwritten > 0;
    let mut w: BTreeMap<u32, Walk> = BTreeMap::new();
    for e in &d.events {
        if let Event::Register { handle: h, .. }
        | Event::Start { handle: h, .. }
        | Event::End { handle: h, .. }
        | Event::Release { handle: h, .. }
        | Event::ReleaseLag { handle: h, .. } = e
        {
            w.entry(*h).or_insert_with(|| Walk {
                gap_since: head_lost,
                ..Walk::default()
            });
        }
    }
    for (i, e) in d.events.iter().enumerate() {
        let entry = d.entry_of.get(i).copied().unwrap_or(i);
        let handle = match e {
            Event::Gap { .. } => {
                for h in w.values_mut() {
                    h.gap_since = true;
                    h.open = None;
                    if let Triple::Release { gap_near, .. } | Triple::Lag { gap_near, .. } =
                        &mut h.triple
                    {
                        *gap_near = true;
                    }
                }
                continue;
            }
            Event::Start { handle, .. }
            | Event::End { handle, .. }
            | Event::Release { handle, .. }
            | Event::ReleaseLag { handle, .. } => *handle,
            _ => continue,
        };
        let h = w.get_mut(&handle).expect("every handle was entered above");
        let gap = h.gap_since;
        h.gap_since = false;
        match *e {
            Event::Release {
                t_ns,
                response_from,
                ..
            } => {
                match usize::try_from(response_from) {
                    Ok(rf @ 1..=4) => h.rf_seen[rf] = true,
                    _ => h.refuse(format!(
                        "a release says it is measured from {response_from}, and only 1 \
                         (readiness), 2 (timer release), 3 (burst readiness) and 4 (job start) \
                         exist"
                    )),
                }
                h.abandon(gap, handle)?;
                h.triple = Triple::Release {
                    t_ns,
                    entry,
                    gap_near: gap,
                };
            }
            Event::ReleaseLag { lag_us, .. } => match h.triple {
                Triple::Release {
                    t_ns,
                    entry,
                    gap_near,
                } => {
                    let release = match lag_us {
                        LAG_CLOCK_OVERRIDDEN => Err(CLOCK_OVERRIDDEN),
                        LAG_SATURATED => Err(LAG_SATURATED_WHY),
                        // One µs more than stated: the executor floors both
                        // instants to µs, so the release is never placed
                        // after it happened and R is never understated.
                        lag => Ok(t_ns.saturating_sub((u64::from(lag) + RELEASE_PAD_US) * 1000)),
                    };
                    h.triple = Triple::Lag {
                        release,
                        entry,
                        gap_near: gap_near || gap,
                    };
                }
                _ => {
                    h.abandon(gap, handle)?;
                    h.broken(gap, handle, entry, "a release lag has no release before it")?;
                    h.triple = Triple::Excluded;
                }
            },
            Event::Start { t_ns, .. } => {
                if h.open.is_some() {
                    // The previous job never ended (it panicked, or its end
                    // was lost).
                    h.excluded += 1;
                }
                let paired = match std::mem::take(&mut h.triple) {
                    // A gap between the pieces and the start: the start may
                    // be another job's.
                    Triple::Lag { gap_near, .. } if gap_near || gap => {
                        h.excluded += 1;
                        None
                    }
                    Triple::Lag { release, .. } => match release {
                        Ok(r) => Some(r),
                        Err(why) => {
                            h.refuse(why.to_string());
                            None
                        }
                    },
                    Triple::Excluded => None,
                    t @ Triple::Release { .. } => {
                        h.triple = t;
                        h.abandon(gap, handle)?;
                        None
                    }
                    Triple::Idle if has_releases.contains(&handle) => {
                        h.broken(gap, handle, entry, "a job starts with no release before it")?;
                        None
                    }
                    Triple::Idle => None,
                };
                h.open = Some(Open {
                    start: t_ns,
                    release: paired,
                });
            }
            Event::End { t_ns, .. } => match h.open.take() {
                Some(o) => {
                    h.jobs += 1;
                    let exec = t_ns.saturating_sub(o.start);
                    h.max_exec_ns = Some(h.max_exec_ns.map_or(exec, |m| m.max(exec)));
                    if let Some(r) = o.release {
                        let resp = t_ns.saturating_sub(r);
                        h.max_response_ns = Some(h.max_response_ns.map_or(resp, |m| m.max(resp)));
                    }
                }
                // Its start fell before a gap or before the capture. On a
                // handle with releases, a triple still waiting for that start
                // counts the job when it is abandoned.
                None => match h.triple {
                    Triple::Release { .. } | Triple::Lag { .. } => {}
                    Triple::Excluded => h.triple = Triple::Idle,
                    Triple::Idle => h.excluded += 1,
                },
            },
            _ => {}
        }
    }
    // A triple the capture's end cut off is excluded, as at a gap.
    for (handle, h) in &mut w {
        h.abandon(true, *handle)?;
    }
    Ok(w)
}

/// The µs added to every release lag: the executor floors both of its instants
/// to µs, so the release is never placed after it happened.
const RELEASE_PAD_US: u64 = 1;

/// The most, in µs, by which this reducer's roundings can raise an observed
/// time above the true one: raising a duration below the clock resolution to
/// the resolution (at most the resolution, in whole µs; an unstated
/// resolution counts as 1 µs), rounding up to whole µs (at most 1), and the
/// release pad.
fn rounding_margin_us(resolution_ns: u64) -> u64 {
    let resolution_us = if resolution_ns == 0 {
        1
    } else {
        resolution_ns.div_ceil(1000)
    };
    resolution_us + 1 + RELEASE_PAD_US
}

/// A duration in whole µs, rounded up, after raising one below the clock's
/// resolution to the resolution.
fn us(ns: u64, resolution_ns: u64) -> u64 {
    let ns = if resolution_ns > 0 && ns < resolution_ns {
        resolution_ns
    } else {
        ns
    };
    ns.div_ceil(1000)
}

/// Reduce a decoded capture against `model`, for `image`: its handles joined
/// to the callback ids of `callback_records(model, None)`.
pub fn reduce(
    d: &Decoded,
    model: &SystemModel,
    image: &str,
    commit: Option<&str>,
) -> Result<Observed> {
    reduce_with(d, model, callback_records(model, None), image, commit)
}

fn reduce_with(
    d: &Decoded,
    model: &SystemModel,
    records: Vec<CallbackRecord>,
    image: &str,
    commit: Option<&str>,
) -> Result<Observed> {
    let wide: BTreeSet<u32> = d
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Register { handle, .. }
            | Event::Start { handle, .. }
            | Event::End { handle, .. }
            | Event::Release { handle, .. }
            | Event::ReleaseLag { handle, .. } => Some(*handle),
            _ => None,
        })
        .filter(|h| *h >= HANDLES)
        .collect();
    if let Some(h) = wide.first() {
        bail!(
            "handle {h} is {HANDLES} or more, and a name chunk carries only a handle's low 8 \
             bits, so no name of this capture can be bound to its handle"
        );
    }
    let (joined, mut refused) = join(d, model, &candidates(model, records))?;
    let walks = walk(d)?;
    let names: BTreeMap<u32, &str> = d
        .callbacks
        .iter()
        .filter_map(|c| Some((c.handle, c.name.as_deref()?)))
        .collect();
    let registered: BTreeSet<u32> = d
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Register { handle, .. } => Some(*handle),
            _ => None,
        })
        .collect();
    let active: BTreeSet<u32> = d
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Start { handle, .. }
            | Event::End { handle, .. }
            | Event::Release { handle, .. }
            | Event::ReleaseLag { handle, .. } => Some(*handle),
            _ => None,
        })
        .collect();
    for h in active.iter().filter(|h| !registered.contains(h)) {
        refused.push(Refusal {
            handle: *h,
            name: None,
            callback: None,
            reason: "it has events but no registration in the capture, so it names no callback"
                .to_string(),
        });
    }
    let res = d.header.resolution_ns;
    let mut rows: BTreeMap<String, Value> = BTreeMap::new();
    let empty = Walk::default();
    for (h, id) in &joined {
        let w = walks.get(h).unwrap_or(&empty);
        if let Some(why) = &w.refused {
            refused.push(Refusal {
                handle: *h,
                name: names.get(h).map(|s| s.to_string()),
                callback: Some(id.clone()),
                reason: why.clone(),
            });
            continue;
        }
        let mut row = Map::new();
        row.insert("callback".into(), json!(id));
        row.insert("jobs".into(), json!(w.jobs));
        // One label per row, the weakest anchor any of its jobs used.
        let label = if w.rf_seen[4] {
            ("start", 4)
        } else if w.rf_seen[3] {
            ("burst_readiness", 3)
        } else if w.rf_seen[1] {
            ("readiness", 1)
        } else {
            ("release", 2)
        };
        if let Some(r) = w.max_response_ns {
            row.insert("max_response_us".into(), json!(us(r, res)));
            row.insert(
                "response_from".into(),
                json!({"name": label.0, "value": label.1}),
            );
        }
        if let Some(e) = w.max_exec_ns {
            row.insert("max_exec_us".into(), json!(us(e, res)));
        }
        row.insert("excluded_jobs".into(), json!(w.excluded));
        rows.insert(id.clone(), Value::Object(row));
    }
    refused.sort_by(|a, b| a.handle.cmp(&b.handle).then(a.reason.cmp(&b.reason)));
    let mut run = Map::new();
    run.insert("image".into(), json!(image));
    if let Some(c) = commit {
        run.insert("commit".into(), json!(c));
    }
    run.insert("source".into(), json!("trace"));
    run.insert(
        "lost_records".into(),
        json!(d.lost + u64::from(d.header.skipped)),
    );
    run.insert(
        "rounding_margin_us".into(),
        json!(rounding_margin_us(d.header.resolution_ns)),
    );
    let doc = json!({
        "schema": OBSERVED_SCHEMA,
        "run": Value::Object(run),
        "callbacks": rows.into_values().collect::<Vec<_>>(),
        "refused": refused.iter().map(Refusal::json).collect::<Vec<_>>(),
    });
    Ok(Observed { doc, refused })
}

/// `--observed`: decode, check the model is the image's, reduce, write.
pub fn write(
    d: &Decoded,
    model_path: &Path,
    image: Option<&str>,
    commit: Option<&str>,
    out: &Path,
) -> Result<Observed> {
    let image = image_of_model(model_path, image)?;
    model_matches_levels(model_path, &image)?;
    let model = read_model(model_path)?;
    let o = reduce(d, &model, &image, commit)?;
    let mut text = serde_json::to_string_pretty(&o.doc)?;
    text.push('\n');
    std::fs::write(out, text).wrap_err_with(|| format!("writing {}", out.display()))?;
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::trace_decode::{
        decode,
        tests::{capture, name_chunks},
    };
    use ros_launch_manifest_model::{PathContract, TopicWiring};
    use ros_launch_manifest_sched::EffectiveTrigger;
    use std::path::PathBuf;

    const START: u32 = 18;
    const END: u32 = 19;
    const REG: u32 = 16;
    const REL: u32 = 32;
    const LAG: u32 = 34;
    const GAP: u32 = u32::MAX;

    fn s(v: &str) -> String {
        v.to_string()
    }

    /// A model with subscriptions `/n/<cb>` on each `(topic, cb)` and a timer
    /// path `/n/<name>` at each `(name, rate_hz)`.
    fn model(subs: &[(&str, &str)], timers: &[(&str, f64)]) -> SystemModel {
        let mut m = SystemModel::default();
        m.structure.nodes.insert(s("/n"), Default::default());
        for (topic, cb) in subs {
            m.structure
                .topics
                .entry(s(topic))
                .or_insert_with(|| TopicWiring {
                    msg_type: s("std_msgs/msg/Empty"),
                    ..Default::default()
                })
                .subscribers
                .push(format!("/n/{cb}"));
        }
        for (name, hz) in timers {
            m.contracts.node_paths.insert(
                format!("/n/{name}"),
                PathContract {
                    trigger: Some(EffectiveTrigger::Timer { rate_hz: *hz }),
                    ..Default::default()
                },
            );
        }
        m
    }

    /// A registration of `handle` (kind code `kind`) named `name`.
    fn reg(handle: u32, kind: u32, name: &str) -> Vec<(u32, u32, u64)> {
        let mut v = vec![(REG, (handle << 8) | kind, 0)];
        v.extend(name_chunks(handle, name));
        v
    }

    fn reduce_entries(m: &SystemModel, e: &[(u32, u32, u64)]) -> Result<Observed> {
        let d = decode(&capture(1, false, e), &crate::cmd::trace::table().unwrap()).unwrap();
        reduce(&d, m, "img", None)
    }

    fn row<'a>(o: &'a Observed, id: &str) -> &'a Value {
        o.doc["callbacks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["callback"] == id)
            .unwrap_or_else(|| panic!("no row {id}: {:#}", o.doc))
    }

    fn reason(o: &Observed, handle: u32) -> String {
        o.refused
            .iter()
            .find(|r| r.handle == handle)
            .unwrap_or_else(|| panic!("handle {handle} not refused: {:#}", o.doc))
            .reason
            .clone()
    }

    const MS: u64 = 1_000_000;
    /// The extra µs the reducer charges every release (`(lag + 1) * 1000`).
    const ONE_US: u64 = 1_000;

    /// One job of `handle`: its release (`rf`, recorded at `t` with `lag_us`),
    /// its lag, its start at `t`, its end at `end`.
    fn job(handle: u32, rf: u32, lag_us: u32, t: u64, end: u64) -> Vec<(u32, u32, u64)> {
        vec![
            (REL, (handle << 8) | rf, t),
            (LAG, (handle << 24) | lag_us, t),
            (START, handle, t),
            (END, handle, end),
        ]
    }

    #[test]
    fn a_burst_of_three_is_three_jobs_from_the_first_readiness() {
        let m = model(&[("/chatter", "sub")], &[]);
        let mut e = reg(0, 1, "/chatter");
        // Three messages became ready at 10 ms; each job's release is
        // recorded at its start with the lag back to that first readiness.
        e.extend(job(0, 3, 1_000, 11 * MS, 12 * MS));
        e.extend(job(0, 3, 3_000, 13 * MS, 14 * MS + 500_000));
        e.extend(job(0, 3, 5_000, 15 * MS, 17 * MS));
        let o = reduce_entries(&m, &e).unwrap();
        assert!(o.refused.is_empty(), "{:?}", o.refused);
        let r = row(&o, "/n/sub");
        assert_eq!(r["jobs"], 3);
        // end_3 - first readiness (17 ms - 10 ms), plus the 1 µs charged so
        // R is never understated.
        assert_eq!(r["max_response_us"], (7 * MS + ONE_US) / 1000);
        assert_eq!(
            r["response_from"],
            json!({"name": "burst_readiness", "value": 3})
        );
        assert_eq!(r["max_exec_us"], 2_000);
        assert_eq!(r["excluded_jobs"], 0);
        assert!(r.get("unpaired_releases").is_none());
        assert_eq!(o.doc["schema"], OBSERVED_SCHEMA);
        assert_eq!(
            o.doc["run"],
            json!({"image": "img", "source": "trace", "lost_records": 0, "rounding_margin_us": 3})
        );
        assert!(!o.doc.to_string().contains("missed_deadlines"));
    }

    /// One label per row: burst readiness over readiness over timer release.
    #[test]
    fn the_label_is_the_weakest_source_any_job_used() {
        let m = model(&[("/a", "a"), ("/b", "b")], &[("t", 100.0)]);
        let mut e = reg(0, 1, "/a");
        e.extend(reg(1, 1, "/b"));
        e.extend(reg(2, 0, "timer@10000us"));
        // /a: a readiness job with the largest R, then a burst job.
        e.extend(job(0, 1, 0, 10 * MS, 19 * MS));
        e.extend(job(0, 3, 0, 30 * MS, 31 * MS));
        // /b: timer-release and readiness jobs: readiness wins.
        e.extend(job(1, 2, 0, 40 * MS, 41 * MS));
        e.extend(job(1, 1, 0, 50 * MS, 51 * MS));
        // The timer: release only.
        e.extend(job(2, 2, 100, 60 * MS, 61 * MS));
        let o = reduce_entries(&m, &e).unwrap();
        assert!(o.refused.is_empty(), "{:?}", o.refused);
        let a = row(&o, "/n/a");
        assert_eq!(a["max_response_us"], 9_001);
        assert_eq!(a["response_from"]["name"], "burst_readiness");
        assert_eq!(row(&o, "/n/b")["response_from"]["name"], "readiness");
        let t = row(&o, "/n/t");
        assert_eq!(t["response_from"], json!({"name": "release", "value": 2}));
        assert_eq!(t["max_response_us"], 1_101);
    }

    /// A job with no readiness source is measured from its start, the
    /// weakest anchor, and labels the whole row; its response still counts.
    #[test]
    fn a_job_measured_from_its_start_labels_the_row_start() {
        let m = model(&[("/a", "a")], &[]);
        let mut e = reg(0, 1, "/a");
        e.extend(job(0, 1, 3_000, 10 * MS, 11 * MS));
        e.extend(job(0, 4, 0, 20 * MS, 22 * MS));
        e.extend(job(0, 1, 0, 30 * MS, 31 * MS));
        let o = reduce_entries(&m, &e).unwrap();
        assert!(o.refused.is_empty(), "{:?}", o.refused);
        let r = row(&o, "/n/a");
        assert_eq!(r["response_from"], json!({"name": "start", "value": 4}));
        // The max over every job: the first, 1 ms after a release 3 ms (+1 µs)
        // before its start.
        assert_eq!(r["max_response_us"], 4_001);
        assert!(r.get("response_unmeasured_jobs").is_none(), "{r}");
        assert_eq!(r["jobs"], 3);
        assert_eq!(r["max_exec_us"], 2_000);
    }

    #[test]
    fn a_lag_sentinel_refuses_the_row_with_its_own_reason() {
        let m = model(&[("/a", "a"), ("/b", "b")], &[]);
        let mut e = reg(0, 1, "/a");
        e.extend(reg(1, 1, "/b"));
        e.extend(job(0, 1, 0xff_ffff, 10 * MS, 11 * MS));
        e.extend(job(1, 1, 0xff_fffe, 12 * MS, 13 * MS));
        let o = reduce_entries(&m, &e).unwrap();
        assert_eq!(o.doc["callbacks"], json!([]));
        assert!(reason(&o, 0).contains("clock was overridden"), "{o:?}");
        assert!(reason(&o, 1).contains("lag saturated"), "{o:?}");
        assert_eq!(o.refused[0].callback.as_deref(), Some("/n/a"));
        assert_eq!(o.doc["refused"][1]["callback"], "/n/b");
    }

    #[test]
    fn a_release_from_zero_or_above_four_refuses_the_row() {
        for rf in [0, 5] {
            let m = model(&[("/a", "a")], &[]);
            let mut e = reg(0, 1, "/a");
            e.extend(job(0, rf, 0, 10 * MS, 11 * MS));
            let o = reduce_entries(&m, &e).unwrap();
            assert!(
                reason(&o, 0).contains(&format!("measured from {rf}")),
                "{o:?}"
            );
        }
    }

    #[test]
    fn interleaved_triples_pair_by_handle() {
        let m = model(&[("/a", "a"), ("/b", "b")], &[]);
        let mut e = reg(0, 1, "/a");
        e.extend(reg(1, 1, "/b"));
        e.extend([
            (REL, 1, 10 * MS),
            (REL, (1 << 8) | 1, 10 * MS),
            (LAG, (1 << 24) | 5_000, 10 * MS),
            (LAG, 2_000, 10 * MS),
            (START, 1, 10 * MS),
            (START, 0, 10 * MS),
            (END, 0, 11 * MS),
            (END, 1, 12 * MS),
        ]);
        let o = reduce_entries(&m, &e).unwrap();
        assert!(o.refused.is_empty(), "{:?}", o.refused);
        // /a: released 2 ms (+1 µs) before 10 ms, ends at 11 ms.
        assert_eq!(row(&o, "/n/a")["max_response_us"], 3_001);
        // /b: released 5 ms (+1 µs) before, ends at 12 ms.
        assert_eq!(row(&o, "/n/b")["max_response_us"], 7_001);
    }

    #[test]
    fn a_broken_triple_next_to_a_gap_excludes_its_job() {
        let m = model(&[("/a", "a")], &[]);
        let mut e = reg(0, 1, "/a");
        e.extend(job(0, 1, 0, 5 * MS, 6 * MS));
        // A gap between a release's lag and the start.
        e.extend([
            (REL, 1, 10 * MS),
            (LAG, 0, 10 * MS),
            (GAP, 2, 0),
            (START, 0, 10 * MS),
            (END, 0, 11 * MS),
        ]);
        e.extend(job(0, 1, 0, 15 * MS, 16 * MS));
        // A start whose release and lag the gap took.
        e.extend([(GAP, 2, 0), (START, 0, 20 * MS), (END, 0, 21 * MS)]);
        e.extend(job(0, 1, 0, 30 * MS, 32 * MS));
        let o = reduce_entries(&m, &e).unwrap();
        let r = row(&o, "/n/a");
        assert_eq!(r["excluded_jobs"], 2, "{r}");
        assert_eq!(r["jobs"], 5);
        assert_eq!(r["max_response_us"], 2_001);
        assert_eq!(o.doc["run"]["lost_records"], 4);
    }

    #[test]
    fn a_broken_triple_with_no_gap_refuses_the_capture() {
        let m = model(&[("/a", "a")], &[]);
        for broken in [
            vec![(REL, 1, 10 * MS), (START, 0, 10 * MS), (END, 0, 11 * MS)],
            vec![(LAG, 0, 10 * MS), (START, 0, 10 * MS), (END, 0, 11 * MS)],
            vec![(REL, 1, 10 * MS), (LAG, 0, 10 * MS), (REL, 1, 12 * MS)],
        ] {
            let mut e = reg(0, 1, "/a");
            e.extend(job(0, 1, 0, MS, 2 * MS));
            e.extend(broken);
            e.extend(job(0, 1, 0, 30 * MS, 31 * MS));
            let err = reduce_entries(&m, &e).unwrap_err().to_string();
            assert!(err.contains("handle 0, capture entry"), "{err}");
            assert!(err.contains("recorder defect"), "{err}");
        }
        // A start with no triple, on a handle that has releases.
        let mut e = reg(0, 1, "/a");
        e.extend(job(0, 1, 0, MS, 2 * MS));
        e.extend([(START, 0, 5 * MS), (END, 0, 6 * MS)]);
        let err = reduce_entries(&m, &e).unwrap_err().to_string();
        assert!(err.contains("starts with no release"), "{err}");
    }

    #[test]
    fn a_gap_inside_a_job_excludes_it() {
        let m = model(&[("/a", "a")], &[]);
        let mut e = reg(0, 1, "/a");
        e.extend([
            (REL, 1, 10 * MS),
            (LAG, 0, 10 * MS),
            (START, 0, 10 * MS),
            (GAP, 1, 0),
            (END, 0, 30 * MS),
        ]);
        let o = reduce_entries(&m, &e).unwrap();
        let r = row(&o, "/n/a");
        assert_eq!(r["jobs"], 0);
        assert_eq!(r["excluded_jobs"], 1);
        assert!(r.get("max_response_us").is_none());
    }

    #[test]
    fn without_releases_there_is_no_response() {
        let m = model(&[], &[("tick", 10.0)]);
        let mut e = reg(4, 0, "timer@100000us");
        e.extend([(START, 4, 100 * MS), (END, 4, 100 * MS + 1)]);
        let o = reduce_entries(&m, &e).unwrap();
        let r = row(&o, "/n/tick");
        assert!(r.get("max_response_us").is_none(), "{r}");
        assert!(r.get("response_from").is_none(), "{r}");
        assert_eq!(r["jobs"], 1);
        // 1 ns at a 1 ns clock is still a whole microsecond, rounded up.
        assert_eq!(r["max_exec_us"], 1);
        assert_eq!(r["excluded_jobs"], 0);
    }

    #[test]
    fn the_rounding_margin_is_what_the_roundings_add() {
        assert_eq!(rounding_margin_us(MS), 1_002);
        // Not stated: counted as a 1 µs resolution, plus the two pads.
        assert_eq!(rounding_margin_us(0), 3);
        assert_eq!(rounding_margin_us(1), 3);
        assert_eq!(rounding_margin_us(1_500), 4);
        // Each rounding at its worst stays inside the margin: a 1 ns duration
        // at a 1 ms clock is reported as 1000 µs, and the pad adds 1 more.
        assert!(us(1, MS) + RELEASE_PAD_US <= rounding_margin_us(MS));
    }

    #[test]
    fn a_duration_below_the_resolution_is_the_resolution() {
        assert_eq!(us(0, MS), 1_000);
        assert_eq!(us(400_000, MS), 1_000);
        assert_eq!(us(1_500_000, MS), 1_500);
        assert_eq!(us(1_000_001, 1), 1_001);
        assert_eq!(us(0, 0), 0);
    }

    #[test]
    fn two_timers_with_one_period_are_both_refused() {
        let m = model(&[], &[("a", 100.0), ("b", 100.0)]);
        let e = reg(0, 0, "timer@10000us");
        let o = reduce_entries(&m, &e).unwrap();
        assert_eq!(reason(&o, 0), "2 timers with period 10000 us: /n/a, /n/b");
    }

    #[test]
    fn a_rounded_model_period_is_refused_not_matched() {
        let m = model(&[], &[("a", 30.0)]);
        let o = reduce_entries(&m, &reg(0, 0, "timer@33333us")).unwrap();
        assert!(reason(&o, 0).contains("not a whole number of microseconds"));
        let o = reduce_entries(&m, &reg(0, 0, "timer@033333us")).unwrap();
        assert!(reason(&o, 0).contains("not `timer@<period>us`"));
    }

    #[test]
    fn a_name_of_the_truncation_length_is_refused() {
        let long = format!("/{}", "x".repeat(63));
        assert_eq!(long.len(), 64);
        let m = model(&[(long.as_str(), "a")], &[]);
        let o = reduce_entries(&m, &reg(0, 1, &long)).unwrap();
        assert!(reason(&o, 0).contains("64 bytes"), "{o:?}");
        assert_eq!(o.doc["callbacks"], json!([]));
    }

    #[test]
    fn a_duplicate_registration_refuses_the_capture() {
        let m = model(&[("/a", "a")], &[]);
        let mut e = reg(0, 1, "/a");
        e.extend(reg(0, 1, "/a"));
        let err = reduce_entries(&m, &e).unwrap_err().to_string();
        assert!(err.contains("handle 0 is registered twice"), "{err}");
    }

    #[test]
    fn a_handle_of_256_refuses_the_capture() {
        let m = model(&[("/a", "a")], &[]);
        let mut e = reg(0, 1, "/a");
        e.extend([(START, 256, 1), (END, 256, 2)]);
        let err = reduce_entries(&m, &e).unwrap_err().to_string();
        assert!(err.contains("handle 256"), "{err}");
    }

    #[test]
    fn two_handles_naming_one_callback_are_both_refused() {
        let m = model(&[("/a", "a")], &[]);
        let mut e = reg(0, 1, "/a");
        e.extend(reg(1, 1, "/a"));
        let o = reduce_entries(&m, &e).unwrap();
        assert_eq!(reason(&o, 0), "handles 0, 1 all name the callback /n/a");
        assert_eq!(reason(&o, 1), "handles 0, 1 all name the callback /n/a");
    }

    #[test]
    fn a_subscription_split_per_stream_joins_once() {
        // The real-time levels split a subscription whose queue two
        // publishers share into one record per stream, all with its id.
        let m = model(&[("/a", "a")], &[]);
        let mut records = callback_records(&m, None);
        assert_eq!(records.len(), 1);
        let mut split = records[0].clone();
        split.queue_shared_by = Some(2);
        records = vec![split.clone(), split];
        let mut e = reg(0, 1, "/a");
        e.extend([(START, 0, 1), (END, 0, 2)]);
        let d = decode(&capture(1, false, &e), &crate::cmd::trace::table().unwrap()).unwrap();
        let o = reduce_with(&d, &m, records, "img", None).unwrap();
        assert!(o.refused.is_empty(), "{:?}", o.refused);
        assert_eq!(row(&o, "/n/a")["jobs"], 1);
    }

    #[test]
    fn a_relative_name_resolves_on_the_candidate_node() {
        let mut m = SystemModel::default();
        for n in ["/ns/a", "/other/b"] {
            m.structure.nodes.insert(s(n), Default::default());
        }
        m.structure.topics.insert(
            s("/ns/chatter"),
            TopicWiring {
                msg_type: s("std_msgs/msg/Empty"),
                subscribers: vec![s("/ns/a/sub")],
                ..Default::default()
            },
        );
        m.structure.topics.insert(
            s("/other/x"),
            TopicWiring {
                msg_type: s("std_msgs/msg/Empty"),
                subscribers: vec![s("/other/b/sub")],
                ..Default::default()
            },
        );
        let o = reduce_entries(&m, &reg(0, 1, "chatter")).unwrap();
        assert!(o.refused.is_empty(), "{:?}", o.refused);
        assert_eq!(o.doc["callbacks"][0]["callback"], "/ns/a/sub");
    }

    #[test]
    fn an_unregistered_handle_and_an_unknown_kind_are_refused() {
        let m = model(&[("/a", "a")], &[]);
        let mut e = reg(0, 4, "guard#0");
        e.extend([(START, 9, 1), (END, 9, 2)]);
        let o = reduce_entries(&m, &e).unwrap();
        assert!(reason(&o, 0).contains("guard-condition"), "{o:?}");
        assert!(reason(&o, 9).contains("no registration"), "{o:?}");
        assert!(
            o.refused[0]
                .text()
                .starts_with("refused handle 0 (`guard#0`)")
        );
    }

    /// A real model fixture: the safety island's four timers and two
    /// subscriptions. Its ids are `callback_records`', byte for byte.
    #[test]
    fn a_real_model_joins_its_own_callback_ids() {
        // Read at run time, not `include_str!`: an embedded path outside
        // packages/cli would join the CLI's freshness closure.
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../testing/nros-tests/fixtures/contract_derived_chain_parity/island_timers.resolved.yaml",
        );
        let yaml =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let m = SystemModel::from_yaml_str(&yaml).unwrap();
        let ids: Vec<String> = callback_records(&m, None)
            .into_iter()
            .map(|r| r.callback)
            .collect();
        let mut e = reg(0, 1, "/system/mrm/emergency_stop/status");
        e.extend(reg(1, 1, "/system/mrm/comfortable_stop/status"));
        // 30 Hz is 33333.33 us: never whole. 10 Hz: two timers.
        e.extend(reg(2, 0, "timer@33333us"));
        e.extend(reg(3, 0, "timer@100000us"));
        e.extend([(START, 0, 10), (END, 0, 20), (START, 1, 30), (END, 1, 40)]);
        let o = reduce_entries(&m, &e).unwrap();
        let joined: Vec<&str> = o.doc["callbacks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["callback"].as_str().unwrap())
            .collect();
        assert_eq!(
            joined,
            [
                "/mrm_handler/comfortable_stop_status",
                "/mrm_handler/emergency_stop_status"
            ]
        );
        for id in &joined {
            assert!(ids.iter().any(|i| i == id), "{id} is not in {ids:?}");
        }
        assert!(reason(&o, 2).contains("not a whole number of microseconds"));
        assert_eq!(
            reason(&o, 3),
            "2 timers with period 100000 us: /mrm_comfortable_stop_operator/on_timer, \
             /mrm_handler/on_timer"
        );
    }

    /// A bringup whose `system.toml` declares `images`, with its model resolved
    /// where `nros configure` writes a standalone bringup's.
    fn bringup(images: &str) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let b = tmp.path().join("demo_bringup");
        std::fs::create_dir_all(b.join("launch")).unwrap();
        std::fs::write(b.join("system.toml"), images).unwrap();
        let dir = b.join("build/nros/models/demo_bringup");
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("system_model.yaml");
        std::fs::write(&model, "meta:\n  version: 6\nstructure: {}\n").unwrap();
        (tmp, model)
    }

    #[test]
    fn the_model_must_be_the_named_images() {
        let (_tmp, model) = bringup(
            "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n[image.host]\n\n[image.other]\nlaunch = \"other.launch.xml\"\n",
        );
        assert_eq!(image_of_model(&model, Some("host")).unwrap(), "host");
        assert_eq!(image_of_model(&model, None).unwrap(), "host");
        let err = image_of_model(&model, Some("other"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("is not built from the model"), "{err}");
        let err = image_of_model(&model, Some("nope"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("declares no image `nope`"), "{err}");
    }

    /// The image's tir level names the sha256 of its model: the same model
    /// passes, one edited after the levels were written is refused naming
    /// both hashes, and a level that is stale or states none leaves the
    /// location check to answer (GitHub #7587).
    #[test]
    fn a_model_edited_after_its_levels_is_refused() {
        let (_tmp, model) =
            bringup("[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n[image.host]\n");
        let (build, _) = build_root_of(&model).expect("a resolved model's build directory");
        let rt = build.join("demo_bringup/nros/rt");
        std::fs::create_dir_all(&rt).unwrap();
        let tir = |hash: Value| {
            let level = serde_json::json!({"schema": "nros-rt-tir", "version": 5,
                "safety": false, "model_sha256": hash, "tir": {}});
            std::fs::write(rt.join("host.tir.json"), level.to_string()).unwrap();
        };
        let built = crate::codegen::entry::model_sha256(&model).unwrap();

        tir(serde_json::json!(built));
        model_matches_levels(&model, "host").expect("the levels' own model");

        std::fs::write(&model, "meta:\n  version: 6\nstructure: {nodes: []}\n").unwrap();
        let err = model_matches_levels(&model, "host")
            .unwrap_err()
            .to_string();
        let edited = crate::codegen::entry::model_sha256(&model).unwrap();
        assert!(err.contains(&format!("(sha256 {edited})")), "{err}");
        assert!(
            err.contains(&format!("host.tir.json names {built}")),
            "{err}"
        );
        assert!(err.contains("edited or rebuilt after them"), "{err}");
        // Another image's levels say nothing about this one.
        model_matches_levels(&model, "other").expect("no levels of `other`");

        // A stale level (its run stopped before the compiler) may be the
        // image's own, so it is not compared.
        let pending = rt.join(nros_rt_driver::LevelsTo::pending_file_name("host"));
        std::fs::write(&pending, "").unwrap();
        model_matches_levels(&model, "host").expect("a stale level is not compared");
        std::fs::remove_file(&pending).unwrap();

        tir(Value::Null);
        model_matches_levels(&model, "host").expect("no hash stated: the location check answers");
    }

    /// A build directory that resolved two bringups, each with an image
    /// `host`: only this bringup's levels are compared, so the other
    /// bringup's level, which names its own model, refuses nothing.
    #[test]
    fn another_bringups_image_of_the_same_name_is_not_compared() {
        let (_tmp, model) =
            bringup("[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n[image.host]\n");
        let (build, _) = build_root_of(&model).expect("a resolved model's build directory");
        std::fs::create_dir_all(build.join("nros/models/other_bringup")).unwrap();
        let write_tir = |bringup: &str, hash: Value| {
            let rt = build.join(bringup).join("nros/rt");
            std::fs::create_dir_all(&rt).unwrap();
            let level = serde_json::json!({"schema": "nros-rt-tir", "version": 5,
                "safety": false, "model_sha256": hash, "tir": {}});
            std::fs::write(rt.join("host.tir.json"), level.to_string()).unwrap();
        };
        let built = crate::codegen::entry::model_sha256(&model).unwrap();
        let theirs = "0".repeat(64);

        write_tir("other_bringup", serde_json::json!(theirs));
        model_matches_levels(&model, "host").expect("this bringup has no level yet");

        write_tir("demo_bringup", Value::Null);
        model_matches_levels(&model, "host").expect("this bringup's level states no hash");

        write_tir("demo_bringup", serde_json::json!(built));
        model_matches_levels(&model, "host").expect("this bringup's own level");

        std::fs::write(&model, "meta:\n  version: 6\nstructure: {nodes: []}\n").unwrap();
        let err = model_matches_levels(&model, "host")
            .unwrap_err()
            .to_string();
        assert!(err.contains(&format!("names {built}")), "{err}");
        assert!(!err.contains(&theirs), "{err}");
    }

    #[test]
    fn a_model_outside_a_bringup_cannot_be_checked() {
        let tmp = tempfile::tempdir().unwrap();
        let model = tmp.path().join("m.yaml");
        std::fs::write(&model, "meta:\n  version: 6\n").unwrap();
        let err = image_of_model(&model, Some("host"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot be checked"), "{err}");
    }
}
