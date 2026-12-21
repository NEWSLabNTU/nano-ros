//! The board's priority ADDRESS PLAN,
//! as the realizer's input.
//!
//! The rule is that a priority is ALLOCATED out of a board's address
//! plan, never authored per sched task. Until this wave the realizer did not read a
//! plan at all: `rank_to_priority` mapped dense rank 0 onto the most urgent
//! number the kernel has (Zephyr 0), which sits ABOVE the transport threads
//! that feed the application - the inversion this rule exists to prevent,
//! measured on one reference image.
//!
//! A plan states four things, and this module is the only place they are
//! spelled in Rust:
//!
//! * `direction` - which way the numbers run (`smaller-is-urgent` on Zephyr
//!   and ThreadX, `bigger-is-urgent` on FreeRTOS, NuttX and POSIX);
//! * `range` - the kernel's usable priorities;
//! * `reserved` bands - what the image gives to something that is NOT an
//!   application sched task (the transport, a driver);
//! * `pool.app` - the band a derived sched task may be allocated from.
//!
//! # Static plans and the DERIVED Zephyr one
//!
//! Every other port's reserved band is a literal read off the port and is
//! stated in its descriptor (`packages/boards/*/nros-board.toml`
//! `[board.priority_plan]`, `packages/platform/*/nros-platform.toml`
//! `[priority_plan]`). Zephyr's is COMPUTED, per image, from Kconfig: the
//! transport's tasks are created through the POSIX layer, so their k_thread
//! priority depends on
//! `CONFIG_NUM_PREEMPT_PRIORITIES` and on the normalised band each task is
//! created at. [`zephyr_plan`] is that arithmetic, and
//! [`PriorityPlan::from_zephyr_dotconfig`] runs it against one image's
//! `.config`.
//!
//! # What this crate is NOT allowed to know
//!
//! It is a CORE crate, so it names no backend: it receives the transport's
//! normalised bands as NUMBERS. Which Kconfig symbols carry them is a
//! statement made by the backend (`nros-rmw.toml`, D1) and listed by the
//! board descriptor (`[board.priority_plan] inputs`); reading those symbols
//! out of an image is `scripts/lib/priority_plan.py`'s job. The one number
//! that lives here, [`ZEPHYR_TRANSPORT_BAND_DEFAULT`], is a platform fact and
//! is checked against `zephyr/Kconfig` by
//! `check-sched-task-priority-plan-image.py --selftest` rather than trusted.
//!
//! The same formula exists once more, in Python
//! (`scripts/lib/priority_plan.py:resolve_zephyr_plan`), and that copy is
//! deliberate: it is the CHECKER of this one
//! (`scripts/check-sched-task-priority-plan-image.py`, which judges a built image
//! and can therefore see what a unit test cannot). Two implementations of one
//! formula, one of them a test - not two sources.
//!
//! # Why the static tables below are not a second spelling of the descriptors
//!
//! They would be, if nothing compared them. `priority_plan_projection_matches_the_descriptors` (in
//! this module's tests) parses every `[board.priority_plan]` /
//! `[priority_plan]` table in the tree and asserts this file agrees with it,
//! so the descriptor stays the source and this table stays a projection of it.
//! The leaf crate cannot READ those files at run time - it is linked into a
//! proc-macro and given a sched task key, not a tree - which is why the projection
//! exists at all.

use std::collections::BTreeMap;

/// Which way a kernel's priority numbers run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Zephyr, ThreadX: a numerically SMALLER priority is more urgent.
    SmallerIsUrgent,
    /// FreeRTOS, NuttX, POSIX: a numerically LARGER priority is more urgent.
    BiggerIsUrgent,
}

/// A closed band of priorities, `lo <= hi` in NUMERIC order (never in urgency
/// order - the direction says which end is urgent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Band {
    pub lo: i64,
    pub hi: i64,
}

impl Band {
    pub fn new(lo: i64, hi: i64) -> Self {
        Self { lo, hi }
    }

    /// How many priorities the band holds; 0 when it is empty (`hi < lo`),
    /// which is what an image whose transport owns the whole range resolves
    /// to and is reported rather than silently allocated into.
    pub fn width(&self) -> usize {
        if self.hi < self.lo {
            0
        } else {
            (self.hi - self.lo + 1) as usize
        }
    }

    pub fn contains(&self, p: i64) -> bool {
        self.lo <= p && p <= self.hi
    }
}

/// What [`PriorityPlan::judge`] says of an authored priority. `top` is the
/// highest number the kernel is taken to have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// The kernel has it, or its range is not judged here.
    Fits,
    /// The kernel does not have it.
    OutOfRange { top: i64 },
    /// It is past what nano-ros's own boards configure, on a board that does
    /// not state its kernel's count.
    PastTheAssumed { top: i64 },
}

/// One board's priority address plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PriorityPlan {
    pub direction: Direction,
    /// The kernel's usable priorities.
    pub range: Band,
    /// Bands that are NOT the application's, by name (`transport`, a driver
    /// band). Kept whole so a diagnostic can name the band a sched task collided
    /// with.
    pub reserved: BTreeMap<String, Band>,
    /// The band a derived sched task is allocated from.
    pub app: Band,
    /// Where this plan came from, for a diagnostic: a descriptor path, an
    /// image's `.config`, or the defaults projection.
    pub source: String,
    /// The image's level cap,
    /// `CONFIG_NROS_EXECUTOR_MAX_LEVELS`, when the plan was read from its
    /// `.config`. `None` takes the platform's default
    /// ([`crate::levels::default_max_levels`]).
    pub max_levels: Option<u16>,
    /// The cores the image's kernel schedules: the board descriptor's
    /// `[board.sched] cores` (set by the caller that read the descriptor)
    /// and the build's own count, read from the `.config` here.
    pub cores: crate::cores::Cores,
}

/// Why an image's `.config` yields no plan.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PriorityPlanError {
    #[error("{key} is absent - not a Zephyr .config?")]
    MissingKey { key: String },
    /// The image applies no transport priority at all, so nothing is reserved
    /// and the transport inherits its creator (the NuttX pre-0736 state).
    /// Judged, never treated as a pass: see `check-sched-task-priority-plan-image.py`.
    #[error(
        "CONFIG_POSIX_PRIORITY_SCHEDULING and/or CONFIG_PREEMPT_ENABLED is off - the \
         transport priority is NOT applied in this image; the tasks inherit their \
         creator and no band can be reserved"
    )]
    Unapplied,
}

/// The platform ABI's normalised priority band (`NROS_PLATFORM_PRIORITY_MAX`,
/// `nros-platform/include/nros/platform.h`): 0 least urgent, 255 most.
pub const NROS_PLATFORM_PRIORITY_MAX: i64 = 255;

/// Zephyr's own default for `CONFIG_NUM_PREEMPT_PRIORITIES`.
const ZEPHYR_DEFAULT_NUM_PREEMPT: i64 = 15;
/// Zephyr's own default for `CONFIG_NUM_COOP_PRIORITIES`.
const ZEPHYR_DEFAULT_NUM_COOP: i64 = 16;

/// The normalised band nano-ros's Zephyr platform creates a TRANSPORT task at
/// when the image states nothing.
///
/// A core crate receives capabilities and numbers, never backend
/// names. This is a number about the PLATFORM: `nros-platform-zephyr` applies
/// it through `nros_zephyr_native_priority`, whichever transport the image
/// links. Which Kconfig symbols carry it per image is the BOARD descriptor's
/// statement (`packages/boards/zephyr/nros-board.toml`,
/// `[board.priority_plan] inputs`), and resolving those symbols is the
/// resolver's job (`scripts/lib/priority_plan.py`); an image's own values
/// reach this module as the `transport_bands` argument below, already read.
///
/// The default is checked against its source rather than restated on trust:
/// `check-sched-task-priority-plan-image.py --selftest` asserts this constant equals
/// the unconditional default `zephyr/Kconfig` gives the transport-priority
/// symbols the descriptor names. A second copy of a number is only safe while
/// something compares it, which is this section's own lesson.
pub const ZEPHYR_TRANSPORT_BAND_DEFAULT: i64 = 200;

/// The normalised band -> POSIX priority half of the chain, mirroring
/// `nros_zephyr_native_priority` (`nros-platform-zephyr/src/platform.c`):
/// `lo + band * (hi - lo) / 255`, truncating, clamped to `[lo, hi]`.
fn band_to_posix(band: i64, num_preempt: i64) -> i64 {
    let (lo, hi) = (0, num_preempt - 1);
    if hi < lo {
        return lo;
    }
    let n = band.clamp(0, NROS_PLATFORM_PRIORITY_MAX);
    let want = lo + (n * (hi - lo)) / NROS_PLATFORM_PRIORITY_MAX;
    want.clamp(lo, hi)
}

/// `POSIX_TO_ZEPHYR_PRIORITY(prio, SCHED_RR)` - Zephyr's
/// `lib/posix/options/pthread.c`.
fn posix_rr_to_kthread(posix: i64, num_preempt: i64) -> i64 {
    num_preempt - posix - 1
}

/// The DERIVED Zephyr plan, from the four Kconfig
/// values that decide it.
///
/// Sched tasks are RAW `k_thread` priorities, so the transport band has to end in
/// k_thread units for a comparison against a sched task to mean anything. The
/// application pool starts one step LESS urgent than the least urgent
/// transport thread: a derived sched task never preempts the transport that feeds
/// it.
/// `transport_bands` are the NORMALISED priorities (0..255, bigger is more
/// urgent) the image creates its transport tasks at - numbers this module is
/// handed, never symbols it looks up. An empty list means the
/// image reserves nothing, and the application then owns the whole preemptive
/// range.
pub fn zephyr_plan(
    num_preempt: i64,
    num_coop: i64,
    transport_bands: &[i64],
    source: impl Into<String>,
) -> PriorityPlan {
    let mut ks: Vec<i64> = transport_bands
        .iter()
        .map(|b| posix_rr_to_kthread(band_to_posix(*b, num_preempt), num_preempt))
        .collect();
    ks.sort_unstable();
    let mut reserved = BTreeMap::new();
    let app_lo = match (ks.first(), ks.last()) {
        (Some(lo), Some(hi)) => {
            reserved.insert("transport".to_string(), Band::new(*lo, *hi));
            *hi + 1
        }
        _ => 0,
    };
    PriorityPlan {
        direction: Direction::SmallerIsUrgent,
        // Negative k_thread priorities are cooperative.
        range: Band::new(-num_coop, num_preempt - 1),
        reserved,
        app: Band::new(app_lo, num_preempt - 1),
        source: source.into(),
        max_levels: None,
        cores: crate::cores::Cores::default(),
    }
}

/// `CONFIG_x=<int>` pairs out of a Zephyr `.config`.
fn dotconfig_ints(text: &str) -> BTreeMap<&str, i64> {
    let mut out = BTreeMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if let Ok(n) = v.trim().parse::<i64>() {
            out.insert(k.trim(), n);
        }
    }
    out
}

fn dotconfig_has(text: &str, key: &str) -> bool {
    text.lines().any(|l| l.trim() == format!("{key}=y"))
}

impl PriorityPlan {
    /// The plan for a sched task KEY, with no image in hand.
    ///
    /// `target` is the output of `BoardFamily::sched_task_rtos_key` and is matched
    /// EXACTLY, the same rule `sched_caps_for` follows. An
    /// unrecognised key - including `""`, a board with no RTOS family - gets
    /// the whole range and no reserved band, which is the older
    /// behaviour and is what a target with no descriptor has ever promised.
    ///
    /// For Zephyr this is the DEFAULTS projection, not one image's answer:
    /// Zephyr's own `CONFIG_NUM_PREEMPT_PRIORITIES` /
    /// `CONFIG_NUM_COOP_PRIORITIES` defaults with one transport task at
    /// [`ZEPHYR_TRANSPORT_BAND_DEFAULT`], through the same [`zephyr_plan`]
    /// arithmetic. An image that changes any of them resolves its own plan
    /// with [`PriorityPlan::from_zephyr_dotconfig`], handed the bands its own
    /// transport declares, and `check-sched-task-priority-plan-image.py` is what
    /// judges a BUILT image against its `.config` - a unit test cannot see
    /// one.
    pub fn for_target(target: &str) -> Self {
        let band = |lo, hi| Band::new(lo, hi);
        let reserved = |name: &str, lo, hi| {
            let mut m = BTreeMap::new();
            m.insert(name.to_string(), band(lo, hi));
            m
        };
        match target {
            // packages/boards/zephyr/nros-board.toml: `derived = "zephyr"`.
            "zephyr" => zephyr_plan(
                ZEPHYR_DEFAULT_NUM_PREEMPT,
                ZEPHYR_DEFAULT_NUM_COOP,
                &[ZEPHYR_TRANSPORT_BAND_DEFAULT],
                // RFC-0079 section 4.1.
                "derived from the Kconfig DEFAULTS; an \
                 image's own .config refines it",
            ),
            // packages/platform/nros-platform-freertos/nros-platform.toml.
            "freertos" => PriorityPlan {
                direction: Direction::BiggerIsUrgent,
                range: band(1, 7),
                // `reserved.foreign`: lwIP's tcpip_thread and the kernel's
                // timer service task, measured by the boot task census.
                reserved: {
                    let mut m = reserved("transport", 4, 4);
                    m.insert("foreign".to_string(), band(4, 4));
                    m
                },
                app: band(1, 3),
                source: "packages/platform/nros-platform-freertos/nros-platform.toml".into(),
                max_levels: None,
                cores: crate::cores::Cores::default(),
            },
            // packages/boards/nros-board-threadx-linux/nros-board.toml.
            "threadx" => PriorityPlan {
                direction: Direction::SmallerIsUrgent,
                range: band(0, 31),
                // `reserved.foreign`: the kernel's timer thread (0) and, on
                // the riscv64 board, NetX Duo's IP (1) and BSD (2) threads,
                // measured by the boot thread census. The pool stops at 30: 31 is the
                // nsos-netx receive notifier, which blocks in a host `poll()`
                // and so starves any thread at its priority.
                reserved: {
                    let mut m = reserved("transport", 14, 14);
                    m.insert("foreign".to_string(), band(0, 2));
                    m
                },
                app: band(15, 30),
                source: "packages/boards/nros-board-threadx-linux/nros-board.toml".into(),
                max_levels: None,
                cores: crate::cores::Cores::default(),
            },
            // packages/boards/nros-board-nuttx-qemu/nros-board.toml.
            "nuttx" => PriorityPlan {
                direction: Direction::BiggerIsUrgent,
                range: band(1, 255),
                // `reserved.foreign`: the kernel's work queues (lpwork 100,
                // hpwork 192 on qemu-armv7a, 224 on rv-virt), measured by
                // the boot thread census.
                reserved: {
                    let mut m = reserved("transport", 100, 100);
                    m.insert("foreign".to_string(), band(100, 224));
                    m
                },
                app: band(1, 99),
                source: "packages/boards/nros-board-nuttx-qemu/nros-board.toml".into(),
                max_levels: None,
                cores: crate::cores::Cores::default(),
            },
            // packages/boards/linux/nros-board.toml. RFC-0079 records POSIX as
            // HALF-SOLVED: the sched tasks are SCHED_FIFO and the transport is
            // SCHED_OTHER, so the reserved band is an ordering inside the
            // executor's space rather than a kernel band this wave can claim.
            // Allocating inside `pool.app` is still the right move - it is
            // what the descriptor says the application owns.
            "posix" | "native" => PriorityPlan {
                direction: Direction::BiggerIsUrgent,
                range: band(1, 99),
                reserved: reserved("transport", 90, 99),
                app: band(1, 89),
                source: "packages/boards/linux/nros-board.toml".into(),
                max_levels: None,
                cores: crate::cores::Cores::default(),
            },
            _ => PriorityPlan {
                direction: Direction::BiggerIsUrgent,
                range: band(0, 0),
                reserved: BTreeMap::new(),
                app: band(0, 0),
                source: format!("no priority plan for sched task key {target:?}"),
                max_levels: None,
                cores: crate::cores::Cores::default(),
            },
        }
    }

    // GitHub #7058.
    /// Judge an authored priority against the kernel it will run on. `board`
    /// is the count the image's board states (`[board.sched] priorities`).
    ///
    /// FreeRTOS and ThreadX let the kernel's own configuration set the count,
    /// and a board on a vendor's kernel brings its own, so an unstated count
    /// is an assumption and never a refusal. NuttX's and Linux's are fixed.
    /// Zephyr's is each image's Kconfig, whose cooperative priorities are
    /// negative, and a key with no plan has no range: neither is judged. A
    /// priority below the plan's `range` and not negative is the idle band,
    /// which is legal.
    pub fn judge(target: &str, priority: i64, board: Option<u16>) -> Priority {
        let configured = matches!(target, "freertos" | "threadx");
        if !configured && !matches!(target, "nuttx" | "posix" | "native") {
            return Priority::Fits;
        }
        let stated = board.filter(|_| configured);
        let top = stated.map_or(Self::for_target(target).range.hi, |n| i64::from(n) - 1);
        if (0..=top).contains(&priority) {
            Priority::Fits
        } else if priority < 0 || stated.is_some() || !configured {
            Priority::OutOfRange { top }
        } else {
            Priority::PastTheAssumed { top }
        }
    }

    /// The older plan: the whole of a board's priority range, nothing
    /// reserved. Used where only [`crate::rtos_realizer::SchedCaps`] is known
    /// (a synthetic board in a test), never on a bake road.
    pub fn whole_range(n_priorities: u16, low_number_is_high: bool) -> Self {
        let hi = i64::from(n_priorities.max(1)) - 1;
        Self {
            direction: if low_number_is_high {
                Direction::SmallerIsUrgent
            } else {
                Direction::BiggerIsUrgent
            },
            range: Band::new(0, hi),
            reserved: BTreeMap::new(),
            app: Band::new(0, hi),
            source: "the board's whole priority range (no plan)".into(),
            max_levels: None,
            cores: crate::cores::Cores::default(),
        }
    }

    /// Resolve the DERIVED Zephyr plan against ONE image's `.config`, given
    /// the normalised bands its transport tasks are created at.
    ///
    /// The `.config` is the only honest input for the KERNEL half: both ends
    /// of the chain are per-image Kconfig, so a literal band would be true for
    /// exactly one build and quietly wrong for the next - the failure the allocation rule
    /// exists to eliminate one level up.
    ///
    /// The TRANSPORT half arrives as numbers, not as symbols to look up
    /// (a core crate names no backend). Which Kconfig symbols carry an image's transport
    /// priorities depends on what that image links, and that is the backend's
    /// statement (`nros-rmw.toml`) read through the board descriptor's
    /// `[board.priority_plan] inputs` - both outside this crate. An empty
    /// slice means the caller read no band for this image, which is the same
    /// state as an image that sets none of those symbols: the platform
    /// default applies.
    pub fn from_zephyr_dotconfig(
        text: &str,
        transport_bands: &[i64],
    ) -> Result<Self, PriorityPlanError> {
        let cfg = dotconfig_ints(text);
        let num_preempt =
            *cfg.get("CONFIG_NUM_PREEMPT_PRIORITIES")
                .ok_or(PriorityPlanError::MissingKey {
                    key: "CONFIG_NUM_PREEMPT_PRIORITIES".into(),
                })?;
        let num_coop = cfg.get("CONFIG_NUM_COOP_PRIORITIES").copied().unwrap_or(0);
        // Both gates must be on, or `nros_zephyr_native_priority` returns -1
        // and the tasks inherit their creator (platform.c + issue 0766).
        if !(dotconfig_has(text, "CONFIG_POSIX_PRIORITY_SCHEDULING")
            && dotconfig_has(text, "CONFIG_PREEMPT_ENABLED"))
        {
            return Err(PriorityPlanError::Unapplied);
        }
        // A caller that read no band for this image gets the platform
        // default, which is what an image whose symbols are all unset runs
        // with anyway.
        let bands: Vec<i64> = if transport_bands.is_empty() {
            vec![ZEPHYR_TRANSPORT_BAND_DEFAULT]
        } else {
            transport_bands.to_vec()
        };
        let mut plan = zephyr_plan(
            num_preempt,
            num_coop,
            &bands,
            // RFC-0079 section 4.1.
            "derived from an image .config",
        );
        plan.max_levels = cfg
            .get("CONFIG_NROS_EXECUTOR_MAX_LEVELS")
            .and_then(|n| u16::try_from(*n).ok())
            .filter(|n| *n > 0);
        plan.cores.build = cfg
            .get("CONFIG_MP_MAX_NUM_CPUS")
            .and_then(|n| u16::try_from(*n).ok())
            .filter(|n| *n > 0);
        Ok(plan)
    }

    /// The `k`-th most urgent priority in `pool.app` (`k = 0` is the most
    /// urgent one the application may have), or `None` when the pool is
    /// narrower than `k + 1`.
    pub fn nth_app_priority(&self, k: usize) -> Option<i64> {
        if k >= self.app.width() {
            return None;
        }
        let step = k as i64;
        Some(match self.direction {
            Direction::SmallerIsUrgent => self.app.lo + step,
            Direction::BiggerIsUrgent => self.app.hi - step,
        })
    }

    /// The LEAST urgent priority in `pool.app` - where a rank past the pool's
    /// width is clamped (loudly: the realizer records a `Degradation`).
    ///
    /// `None` when the pool is EMPTY, and that is the whole point of the
    /// `Option`. It used to return `self.app.hi` unconditionally,
    /// and on an empty pool `hi < lo`, so `hi` is not a pool address at all -
    /// it is the last priority the band BELOW the pool owns. On the pre-0852
    /// Zephyr image that band is the transport's (`transport = [0, 14]`,
    /// `app = [15, 14]`), so the clamp handed a derived sched task k_thread **14**:
    /// a number inside the reserved band, which is the inversion this plan
    /// exists to prevent, arrived at by the code that exists to prevent it.
    /// An empty pool has no address to give, and the caller must say so rather
    /// than be handed one.
    pub fn least_urgent_app_priority(&self) -> Option<i64> {
        if self.app.width() == 0 {
            return None;
        }
        Some(match self.direction {
            Direction::SmallerIsUrgent => self.app.hi,
            Direction::BiggerIsUrgent => self.app.lo,
        })
    }

    /// The priorities MORE urgent than the reserved `transport` band, the
    /// one adjacent to it first, skipping every reserved band (a driver, a
    /// foreign task), up to the kernel's range. Empty when the plan reserves
    /// no transport band (there is nothing to cross) or the transport already
    /// sits at the urgent end.
    ///
    /// Preemptive priorities only: on a smaller-is-urgent kernel the walk
    /// stops at 0, because Zephyr's negative priorities are COOPERATIVE, and
    /// a thread there is never preempted, which no derived placement may
    /// impose.
    ///
    /// The band a sched task enters when it names
    /// the crossing (`derive::lift_above_transport`), and the one the
    /// supervisor of a supervised deadline takes.
    pub fn slots_above_transport(&self) -> Vec<i64> {
        let Some(t) = self.reserved.get("transport").copied() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        match self.direction {
            Direction::SmallerIsUrgent => {
                let floor = self.range.lo.max(0);
                let mut p = t.lo - 1;
                while p >= floor {
                    if self.reserved_band_of(p).is_none() {
                        out.push(p);
                    }
                    p -= 1;
                }
            }
            Direction::BiggerIsUrgent => {
                let mut p = t.hi + 1;
                while p <= self.range.hi {
                    if self.reserved_band_of(p).is_none() {
                        out.push(p);
                    }
                    p += 1;
                }
            }
        }
        out
    }

    /// The reserved band a priority lands on, if any - for a diagnostic that
    /// names what a sched task collided with.
    pub fn reserved_band_of(&self, priority: i64) -> Option<(&str, Band)> {
        self.reserved
            .iter()
            .find(|(_, b)| b.contains(priority))
            .map(|(n, b)| (n.as_str(), *b))
    }
}

/// What ONE Zephyr image's `.config` says about the plan its derived sched tasks
/// allocate out of.
#[derive(Debug)]
pub enum ImagePlan {
    /// The image's own plan: allocate out of it.
    Resolved(PriorityPlan),
    /// The image applies NO transport priority (`CONFIG_POSIX_PRIORITY_SCHEDULING`
    /// or `CONFIG_PREEMPT_ENABLED` off), so its transport tasks inherit their
    /// creator and there is no band to allocate below (RFC-0079 section 4.1
    /// rule 2, "unapplied is not a band"). The caller keeps the defaults
    /// projection - the allocation every such image has always had - and MUST
    /// print the note, so the image is not read as having been checked.
    Unapplied(String),
}

/// Resolve the plan of the Zephyr image whose `.config` text this is, given
/// the transport bands that image states (read by the caller - a core crate names no backend:
/// `nros_entry_lower::zephyr_image::transport_bands` names the symbols).
///
/// The ONE classification both derivations that hold a `.config` share: the
/// CMake roads' `nros codegen entry` / `codegen-system` and the
/// `nros::main!` proc-macro. `origin` names the file in every
/// message. `Err` is a file that is not a Zephyr `.config` at all.
pub fn zephyr_image_plan(
    text: &str,
    transport_bands: &[i64],
    origin: &str,
) -> Result<ImagePlan, String> {
    match PriorityPlan::from_zephyr_dotconfig(text, transport_bands) {
        Ok(mut plan) => {
            // RFC-0079 section 4.1
            plan.source = format!("the image's own .config ({origin})");
            Ok(ImagePlan::Resolved(plan))
        }
        Err(PriorityPlanError::Unapplied) => Ok(ImagePlan::Unapplied(format!(
            // issue 1508
            "{origin}: CONFIG_POSIX_PRIORITY_SCHEDULING and/or CONFIG_PREEMPT_ENABLED \
             is off, so this image applies no transport priority and has no band to \
             allocate below; the derived priorities keep the Kconfig DEFAULTS \
             projection (pool.app [5, 14]) and are NOT judged against this image"
        ))),
        Err(e @ PriorityPlanError::MissingKey { .. }) => Err(format!(
            // RFC-0079 section 4.1, issue 1508
            "{origin}: {e}. The derived sched task priorities of a Zephyr image are \
             allocated out of the pool its own Kconfig resolves, \
             so this must be the image's `zephyr/.config`"
        )),
    }
}

impl PriorityPlan {
    /// One line naming the plan a derivation allocated out of - the reserved
    /// transport band and `pool.app` - so a build log says which image's
    /// numbers a table came from.
    pub fn describe_allocation(&self) -> String {
        format!(
            "transport {}, pool.app [{}, {}]",
            self.reserved
                .get("transport")
                .map_or_else(|| "none".to_string(), |b| format!("[{}, {}]", b.lo, b.hi)),
            self.app.lo,
            self.app.hi,
        )
    }
}

/// The facts of an RTIC board type that size its derived levels. Each level is
/// one RTIC software task, at RTIC priority 1 and up (bigger is more urgent);
/// RTIC needs one dispatcher interrupt per software-task priority, and the
/// hardware tasks sit above the top level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RticBoard {
    /// The board type, as `crate::board_type_for` names it.
    pub board_type: &'static str,
    /// The dispatcher interrupts, one per software-task priority. The board
    /// crate restates them as `RticBoardEntry::DISPATCHERS`, and the app
    /// `nros::main!` emits asserts the two agree.
    pub dispatchers: &'static [&'static str],
    /// `NVIC_PRIO_BITS`: RTIC priorities run `1..=2^bits`.
    pub nvic_prio_bits: u8,
}

/// Every RTIC board type nano-ros boots.
pub const RTIC_BOARDS: &[RticBoard] = &[RticBoard {
    board_type: "::nros_board_mps2_an385::RticMps2An385",
    dispatchers: &["UARTRX0", "UARTTX0", "I2S", "TSC"],
    nvic_prio_bits: 3,
}];

/// The RTIC facts of `board_type`, if it is an RTIC board type.
#[must_use]
pub fn rtic_board(board_type: &str) -> Option<&'static RticBoard> {
    RTIC_BOARDS.iter().find(|b| b.board_type == board_type)
}

impl RticBoard {
    /// The plan an RTIC image's derived levels are allocated from: one
    /// software-task priority per level, capped by the dispatchers and by the
    /// NVIC priorities less one, which the hardware tasks take above the top
    /// level. `nros::main!` and the CLI's entry plan both derive out of it.
    // GitHub #6996: the CLI had no RTIC plan and banded every level into one.
    #[must_use]
    pub fn priority_plan(&self) -> PriorityPlan {
        let nvic = 1i64 << self.nvic_prio_bits;
        let levels = i64::try_from(self.dispatchers.len())
            .unwrap_or(i64::MAX)
            .min(nvic - 1)
            .max(1);
        let mut reserved = BTreeMap::new();
        reserved.insert("hardware".to_string(), Band::new(levels + 1, nvic));
        PriorityPlan {
            direction: Direction::BiggerIsUrgent,
            range: Band::new(1, nvic),
            reserved,
            app: Band::new(1, levels),
            source: format!(
                "the RTIC board's dispatchers and NVIC priorities ({})",
                self.board_type
            ),
            max_levels: Some(u16::try_from(levels).unwrap_or(u16::MAX)),
            cores: crate::cores::Cores::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// The island's image, from its Kconfig: 15 preemptive priorities, the
    /// transport band at the platform default.
    #[test]
    fn the_build_core_count_is_read_from_the_dotconfig() {
        let one = PriorityPlan::from_zephyr_dotconfig(&island_dotconfig(), &[]).expect("plan");
        assert_eq!(
            one.cores.build, None,
            "a .config without the symbol states nothing"
        );
        let smp = format!("{}CONFIG_MP_MAX_NUM_CPUS=2\n", island_dotconfig());
        let plan = PriorityPlan::from_zephyr_dotconfig(&smp, &[]).expect("plan");
        assert_eq!(plan.cores.build, Some(2));
        assert_eq!(
            plan.cores.board, None,
            "the descriptor's count is the caller's"
        );
    }

    fn island_dotconfig() -> String {
        "CONFIG_NUM_PREEMPT_PRIORITIES=15\n\
         CONFIG_NUM_COOP_PRIORITIES=16\n\
         CONFIG_POSIX_PRIORITY_SCHEDULING=y\n\
         CONFIG_PREEMPT_ENABLED=y\n"
            .to_string()
    }

    /// The band the island's image creates its transport task at, as a caller
    /// reads it from the symbol the board descriptor names: the platform
    /// default. One task since RFC-0110 D2 — zenoh-pico 1.10 runs the lease on
    /// its executor (read) task; the lease band at 255 that also reserved
    /// k_thread 0 went with the lease task.
    const ISLAND_TRANSPORT_BANDS: [i64; 1] = [ZEPHYR_TRANSPORT_BAND_DEFAULT];

    /// The projection phase-459 records: transport at k_thread 4, the
    /// application pool `[5, 14]`. The same triple is asserted by
    /// `scripts/check-sched-task-priority-plan-image.py --selftest`.
    #[test]
    fn priority_plan_resolves_the_island_band_from_a_dotconfig() {
        let plan =
            PriorityPlan::from_zephyr_dotconfig(&island_dotconfig(), &ISLAND_TRANSPORT_BANDS)
                .expect("resolves");
        assert_eq!(plan.direction, Direction::SmallerIsUrgent);
        assert_eq!(plan.range, Band::new(-16, 14));
        assert_eq!(plan.reserved["transport"], Band::new(4, 4));
        assert_eq!(plan.app, Band::new(5, 14));
        // Rank 0 is the most urgent priority the APPLICATION owns, which is
        // one step below the transport - not Zephyr's 0 (issue 1427).
        assert_eq!(plan.nth_app_priority(0), Some(5));
        assert_eq!(plan.nth_app_priority(1), Some(6));
        assert_eq!(plan.nth_app_priority(9), Some(14));
        assert_eq!(plan.nth_app_priority(10), None, "the pool holds ten");
    }

    /// The defaults projection and the island's image agree: a bake with no
    /// `.config` in hand allocates the same priorities the image resolves.
    #[test]
    fn priority_plan_for_zephyr_matches_the_defaults_image() {
        let from_cfg =
            PriorityPlan::from_zephyr_dotconfig(&island_dotconfig(), &ISLAND_TRANSPORT_BANDS)
                .expect("resolves");
        let for_target = PriorityPlan::for_target("zephyr");
        assert_eq!(for_target.app, from_cfg.app, "the pool is the same");
        assert_eq!(for_target.range, from_cfg.range);
        assert_eq!(for_target.reserved, from_cfg.reserved);
        assert_eq!(
            for_target.reserved["transport"],
            Band::new(4, 4),
            "Kconfig's 200 resolves to one k_thread priority"
        );
        assert_eq!(for_target.nth_app_priority(0), Some(5));
    }

    /// The pre-0852 band (~~`READ_PRIORITY=16`~~ on the 0-255 scale) resolves the
    /// STALE transport band the tier-2 lane tripped over: k_thread 14, the
    /// least urgent preemptive priority, which leaves `pool.app` EMPTY. It is
    /// reported as a zero-width pool rather than silently allocated into.
    #[test]
    fn priority_plan_reports_the_stale_band_as_an_empty_pool() {
        let plan =
            PriorityPlan::from_zephyr_dotconfig(&island_dotconfig(), &[16]).expect("resolves");
        assert_eq!(plan.reserved["transport"], Band::new(14, 14));
        assert_eq!(
            plan.app.width(),
            0,
            "pool [15, 14] is empty: {:?}",
            plan.app
        );
        assert_eq!(plan.nth_app_priority(0), None);
        // issue 1427 - and there is no least urgent one either. `app.hi` is 14
        // here, which belongs to the TRANSPORT band; returning it is how the
        // clamp handed a derived sched task the transport's own priority.
        assert_eq!(plan.least_urgent_app_priority(), None);
        assert_eq!(
            plan.reserved_band_of(plan.app.hi).map(|(n, _)| n),
            Some("transport")
        );
    }

    /// An image whose Kconfig gates are off applies no band at all: the
    /// transport inherits its creator and nothing can be reserved.
    #[test]
    fn priority_plan_refuses_an_image_that_applies_no_band() {
        let text =
            island_dotconfig().replace("CONFIG_PREEMPT_ENABLED=y", "CONFIG_PREEMPT_ENABLED=n");
        assert_eq!(
            PriorityPlan::from_zephyr_dotconfig(&text, &ISLAND_TRANSPORT_BANDS),
            Err(PriorityPlanError::Unapplied)
        );
        assert!(matches!(
            PriorityPlan::from_zephyr_dotconfig("CONFIG_FOO=y\n", &ISLAND_TRANSPORT_BANDS),
            Err(PriorityPlanError::MissingKey { .. })
        ));
    }

    /// Direction decides which END of the pool rank 0 takes.
    #[test]
    fn priority_plan_allocates_from_the_urgent_end_of_the_pool() {
        let posix = PriorityPlan::for_target("posix");
        assert_eq!(posix.direction, Direction::BiggerIsUrgent);
        assert_eq!(posix.nth_app_priority(0), Some(89));
        assert_eq!(posix.nth_app_priority(1), Some(88));
        assert_eq!(posix.least_urgent_app_priority(), Some(1));

        let threadx = PriorityPlan::for_target("threadx");
        assert_eq!(threadx.nth_app_priority(0), Some(15));
        // 31 is the nsos-netx receive notifier's, below the pool.
        assert_eq!(threadx.least_urgent_app_priority(), Some(30));

        // A key with no RTOS family gets no plan and no pool to allocate from.
        assert_eq!(PriorityPlan::for_target("").app.width(), 1);
    }

    /// No derived priority may land on a reserved band, by construction.
    #[test]
    fn priority_plan_pools_never_overlap_a_reserved_band() {
        for key in ["zephyr", "freertos", "threadx", "nuttx", "posix"] {
            let plan = PriorityPlan::for_target(key);
            for k in 0..plan.app.width() {
                let p = plan.nth_app_priority(k).expect("inside the pool");
                assert!(
                    plan.reserved_band_of(p).is_none(),
                    "{key}: pool priority {p} lands on a reserved band: {:?}",
                    plan.reserved
                );
                assert!(
                    plan.range.contains(p),
                    "{key}: {p} outside {:?}",
                    plan.range
                );
            }
        }
    }

    /// issue 1427 - the FreeRTOS pool agrees with the BOOT-TIME report, which
    /// is the only place in the tree where both numbers meet at run time.
    ///
    /// `report_sched_tasks_above_transport` (`nros-board-freertos/src/entry.rs`,
    /// issue 0623) prints a warning for every sched task whose priority meets the
    /// transport floor `min(read, poll)`, in RAW FreeRTOS units - the
    /// same units a derived priority is allocated in here. So "a derived sched task
    /// never preempts its own transport" is checkable against the shipped
    /// defaults rather than asserted: every priority `pool.app` can hand out
    /// must be strictly below that floor, or the image the derivation produces
    /// would warn about itself at boot.
    ///
    /// The floor is READ from `FreertosScheduling::default()`, not restated: a
    /// core crate cannot depend on a board crate, and a second copy of the
    /// number is what this whole module exists to avoid. A missing pattern
    /// FAILS - the defaults moving into a shape this cannot read is exactly
    /// when the check matters most.
    #[test]
    fn the_freertos_pool_stays_below_the_boot_report_floor() {
        let src = std::fs::read_to_string(
            repo_root().join("packages/tooling/nros-board-facts/src/freertos_config.rs"),
        )
        .expect("the FreeRTOS scheduling defaults are readable");
        let field = |name: &str| -> i64 {
            let needle = format!("{name}:");
            src.lines()
                .filter_map(|l| l.trim().strip_prefix(&needle))
                .find_map(|rest| rest.trim().trim_end_matches(',').parse::<i64>().ok())
                .unwrap_or_else(|| {
                    panic!(
                        "no `{name}: <int>,` line in freertos_config.rs - the boot \
                         report's floor cannot be read, so this check cannot hold. \
                         Re-point it at wherever `FreertosScheduling::default()` now \
                         states the transport priorities."
                    )
                })
        };
        // RFC-0110 D2 - the band is `{executor, poll}`; zenoh-pico 1.10 has
        // no lease task.
        let floor = field("zenoh_read_priority").min(field("poll_priority"));
        let plan = PriorityPlan::for_target("freertos");
        assert_eq!(plan.direction, Direction::BiggerIsUrgent);
        for k in 0..plan.app.width() {
            let p = plan.nth_app_priority(k).expect("inside the pool");
            assert!(
                p < floor,
                "pool.app {:?} can allocate {p}, which meets the transport floor \
                 {floor} that `report_sched_tasks_above_transport` compares against - a \
                 derived sched task would preempt its own transport and the image would \
                 warn about itself at boot (issues 0623, 1427)",
                plan.app
            );
        }
        // And the app task's own priority is inside the pool, so a derived sched task
        // is allocated from the same band the default task already runs in.
        assert!(plan.app.contains(field("app_priority")));
    }

    // ---- the descriptors are the source; this file is a projection --------

    fn repo_root() -> PathBuf {
        // <repo>/packages/core/nros-orchestration-ir -> <repo>
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf()
    }

    /// Every `[board.priority_plan]` / `[priority_plan]` table in the tree,
    /// keyed by `sched_task_key`, skipping the DERIVED ones (Zephyr states no
    /// numbers by design).
    fn descriptor_plans() -> BTreeMap<String, (String, Band, Band)> {
        let mut out = BTreeMap::new();
        let mut visit = |dir: &Path, file: &str, under_board: bool| {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for e in entries.flatten() {
                let path = e.path().join(file);
                let Ok(raw) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(doc) = raw.parse::<toml::Table>() else {
                    continue;
                };
                // `nros-board.toml` opens with `[[board]]`, an ARRAY of
                // tables, so `[board.priority_plan]` attaches to its last
                // element - not to a `[board]` table.
                let board = doc.get("board").and_then(|b| match b {
                    toml::Value::Array(a) => a.last(),
                    other => Some(other),
                });
                let plan = if under_board {
                    board.and_then(|b| b.get("priority_plan"))
                } else {
                    doc.get("priority_plan")
                };
                let Some(plan) = plan else { continue };
                if plan.get("derived").is_some() {
                    continue;
                }
                let key = plan
                    .get("sched_task_key")
                    .and_then(toml::Value::as_str)
                    .or_else(|| {
                        board
                            .and_then(|b| b.get("platform"))
                            .and_then(toml::Value::as_str)
                    })
                    .unwrap_or_default()
                    .to_string();
                let pair = |v: Option<&toml::Value>| {
                    v.and_then(toml::Value::as_array).map(|a| {
                        Band::new(
                            a[0].as_integer().expect("lo"),
                            a[1].as_integer().expect("hi"),
                        )
                    })
                };
                let (Some(range), Some(app)) = (
                    pair(plan.get("range")),
                    pair(plan.get("pool").and_then(|p| p.get("app"))),
                ) else {
                    continue;
                };
                let dir_str = plan
                    .get("direction")
                    .and_then(toml::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if !key.is_empty() {
                    out.insert(key, (dir_str, range, app));
                }
            }
        };
        let root = repo_root();
        visit(&root.join("packages/boards"), "nros-board.toml", true);
        visit(&root.join("packages/platform"), "nros-platform.toml", false);
        out
    }

    /// The projection in [`PriorityPlan::for_target`] says what the
    /// descriptors say. Without this the table above would be the second
    /// spelling of a band, which is the failure the plan tables exist to
    /// prevent.
    #[test]
    fn priority_plan_projection_matches_the_descriptors() {
        let found = descriptor_plans();
        assert!(
            found.len() >= 3,
            "the tree states static plans for at least freertos, threadx, nuttx \
             and posix; found {:?}",
            found.keys().collect::<Vec<_>>()
        );
        for (key, (direction, range, app)) in &found {
            let plan = PriorityPlan::for_target(key);
            let want_dir = match plan.direction {
                Direction::SmallerIsUrgent => "smaller-is-urgent",
                Direction::BiggerIsUrgent => "bigger-is-urgent",
            };
            assert_eq!(direction, want_dir, "{key}: direction");
            assert_eq!(&plan.range, range, "{key}: range");
            assert_eq!(&plan.app, app, "{key}: pool.app");
        }
    }

    /// GitHub #6996 -- the RTIC plan both roads derive out of: one priority per
    /// dispatcher, the hardware tasks above.
    #[test]
    fn an_rtic_boards_levels_take_one_priority_per_dispatcher() {
        let board = rtic_board("::nros_board_mps2_an385::RticMps2An385").expect("mps2-an385");
        let plan = board.priority_plan();
        assert_eq!(plan.app, Band::new(1, 4));
        assert_eq!(plan.range, Band::new(1, 8));
        assert_eq!(plan.reserved.get("hardware"), Some(&Band::new(5, 8)));
        assert_eq!(plan.max_levels, Some(4));
        assert!(rtic_board("::nros_board_mps2_an385::Mps2An385").is_none());
    }
}
