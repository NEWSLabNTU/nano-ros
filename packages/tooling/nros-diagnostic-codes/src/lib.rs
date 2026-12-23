//! The one list of nano-ros diagnostic codes (RFC-0129).
//!
//! Every refusal a user can meet is declared once, in the private `codes` module, through the
//! [`diagnostics!`] macro. A declaration yields:
//!
//! * a variant of [`Diag`], whose discriminant is the code's number, so a
//!   refusal is constructed from its entry and never written as free text;
//! * a row of [`ALL`], holding the code, name, title, surfaces, remedy and
//!   explanation;
//! * the explanation itself, read with `include_str!` from
//!   `explain/NROS-NNNN.md`, so a code without an explanation does not compile.
//!
//! A retired code keeps its row and its number, points at its successor, and
//! has no [`Diag`] variant, so nothing can construct it.
//!
//! Every surface renders the same three lines ([`Refusal`]):
//!
//! ```text
//! error[NROS-0001]: <the site's own words>
//!   help: <the entry's remedy, or the site's more specific one>
//!   explain: nros explain NROS-0001
//! ```
//!
//! No rendered line names an issue, phase or RFC id. A contributor's id goes
//! in a source comment, or in a [`Refusal::note`], which prints only under
//! verbose output.

#![no_std]

#[cfg(any(feature = "std", test))]
extern crate std;

use core::fmt;

#[macro_use]
mod macros;
mod codes;

#[cfg(any(feature = "std", test))]
pub mod views;

pub use codes::{ALL, Diag};

/// The founding range, `NROS-0001..=NROS-{FOUNDING_MAX}`: the codes allocated
/// in the founding commit, before codes were claimed on origin. They have no
/// `refs/diag-codes/NNNN` claim, and the pre-push guard exempts exactly this
/// range (it reads it from `codes.lock`'s `# founding:` line). It never grows:
/// `check-diagnostics` holds it to the baseline's.
pub const FOUNDING_MAX: u16 = 6;

/// Where a diagnostic can be raised. Every entry names at least one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    /// The `nros` command line.
    Cli,
    /// A CMake configure.
    Cmake,
    /// A Rust build script.
    BuildScript,
    /// A running image's log.
    Runtime,
    /// The colcon plugin.
    Colcon,
}

impl Surface {
    /// The surface's name as the macro spells it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Surface::Cli => "Cli",
            Surface::Cmake => "Cmake",
            Surface::BuildScript => "BuildScript",
            Surface::Runtime => "Runtime",
            Surface::Colcon => "Colcon",
        }
    }
}

/// One row of the list: a live code, or a retired one.
#[derive(Debug)]
pub struct Entry {
    /// The number, `1..=9999`.
    pub number: u16,
    /// The code as printed, `NROS-NNNN`.
    pub code: &'static str,
    /// The name the code was declared with.
    pub name: &'static str,
    /// One line saying what went wrong. Empty for a retired code.
    pub title: &'static str,
    /// Where the code can be raised. Empty for a retired code.
    pub surfaces: &'static [Surface],
    /// The default `help` line. Empty for a retired code.
    pub remedy: &'static str,
    /// The explanation `nros explain` prints, in Markdown. Empty for a
    /// retired code.
    pub explanation: &'static str,
    /// For a retired code, the number of the code that replaced it.
    pub retired: Option<u16>,
    /// The lint this code is, if it is one (RFC-0151 D4). A code that is not
    /// a lint is a hard error: no `[lints]` table or profile lowers it.
    pub lint: Option<Lint>,
}

/// A code's lint: its name in a `[lints]` table and the level it has unless
/// the image says otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lint {
    /// The name a `[lints]` table uses, kebab-case (`rt-unanalysable`).
    pub name: &'static str,
    /// The level when neither the image's `[lints]` table nor its integrity
    /// profile states one.
    pub default: Level,
}

/// How a finding is reported, as rustc's lint levels.
///
/// Ordered from the weakest: `Allow < Warn < Deny < Forbid`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Not reported.
    Allow,
    /// Reported; the build goes on.
    Warn,
    /// Reported as an error; the build stops.
    Deny,
    /// As `Deny`, and no later table may lower it.
    Forbid,
}

impl Level {
    /// The spelling a `[lints]` table uses.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Warn => "warn",
            Self::Deny => "deny",
            Self::Forbid => "forbid",
        }
    }

    /// Parse a `[lints]` table value. `None` for anything else.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "allow" => Some(Self::Allow),
            "warn" => Some(Self::Warn),
            "deny" => Some(Self::Deny),
            "forbid" => Some(Self::Forbid),
            _ => None,
        }
    }

    /// Whether a finding at this level stops the build.
    #[must_use]
    pub const fn is_error(self) -> bool {
        matches!(self, Self::Deny | Self::Forbid)
    }
}

// GitHub #6327 -- RFC-0151 D15: the analysable profile, as a lint group.

/// A named set of lints one `[lints]` row sets together, as rustc's lint
/// groups. A row naming a member outranks the group's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LintGroup {
    /// The name a `[lints]` table uses (`nros::analysable`).
    pub name: &'static str,
    /// The member lints, one per restriction the build checks.
    pub members: &'static [&'static str],
    /// Restrictions that hold by construction, each with what enforces it.
    pub met: &'static [(&'static str, &'static str)],
    /// Restrictions whose fact the build cannot see yet, each with the issue
    /// that will supply it. Listed, so none is silently treated as met.
    pub unseen: &'static [(&'static str, &'static str)],
}

/// The analysable profile (RFC-0151 D15): the restrictions under which the
/// response-time analysis applies, as Ravenscar's are for Ada tasking. A
/// safety image denies every member (Q8); other images warn.
pub const ANALYSABLE: LintGroup = LintGroup {
    name: "nros::analysable",
    members: &[
        "rt-profile-interrupts",
        "rt-profile-suspension",
        "rt-profile-lock-protocol",
        "rt-profile-pass-lock",
        // GitHub #7291: every fault reaction's hop bounded.
        "rt-profile-reaction",
        // GitHub #7061: each sched task on its own executor.
        "rt-profile-split-node",
    ],
    met: &[
        (
            "no mutually exclusive group split across levels without a protocol",
            "a callback group binds exactly one sched task, so it cannot span levels; a node \
             whose groups sit on different tasks is the split-node shape \
             `rt-profile-split-node` reports",
        ),
        (
            "no multi-threaded executor in an analysed image",
            "no surface offers one: `rclcpp::executors::MultiThreadedExecutor` does not compile \
             (`MultiThreadedExecutorRefused`), and the Rust and C executors are single-threaded",
        ),
    ],
    unseen: &[(
        "no entity, timer or subscription created after start",
        "GitHub #6819; until it lands a safety image records it as unchecked evidence (Q8 \
         ruling 2026-12-16)",
    )],
};

/// Every lint group.
pub const GROUPS: &[LintGroup] = &[ANALYSABLE];

/// The group named `name`, if any.
#[must_use]
pub fn group(name: &str) -> Option<&'static LintGroup> {
    GROUPS.iter().find(|g| g.name == name)
}

/// The level one finding has on one image (RFC-0151 D4), from, in order:
///
/// 1. the image's `[lints]` table (`table`, lint name to level);
/// 2. its integrity profile (`profile_deny`, the lints a safety image raises
///    to `deny`);
/// 3. the lint's default.
///
/// A code that is not a lint is a hard error, `Forbid`, which nothing lowers,
/// and neither does anything lower a lint whose default is `Forbid`.
#[must_use]
pub fn level(entry: &Entry, table: &[(&str, Level)], profile_deny: &[&str]) -> Level {
    let Some(lint) = entry.lint else {
        return Level::Forbid;
    };
    if lint.default == Level::Forbid {
        return Level::Forbid;
    }
    if let Some((_, l)) = table.iter().find(|(n, _)| *n == lint.name) {
        return *l;
    }
    if profile_deny.contains(&lint.name) {
        return Level::Deny.max(lint.default);
    }
    lint.default
}

impl Entry {
    /// Whether the code is still raised.
    #[must_use]
    pub const fn is_live(&self) -> bool {
        self.retired.is_none()
    }

    /// The code that replaced a retired one.
    #[must_use]
    pub fn successor(&self) -> Option<&'static Entry> {
        self.retired.and_then(by_number)
    }
}

/// The entry with this number, live or retired.
#[must_use]
pub fn by_number(number: u16) -> Option<&'static Entry> {
    ALL.iter().find(|e| e.number == number)
}

/// The number in a token spelled `NROS-NNNN` (exactly four digits), else
/// `None`. This is the test `nros explain` uses to tell a code from a path.
#[must_use]
pub fn parse_code(token: &str) -> Option<u16> {
    let digits = token.strip_prefix("NROS-")?;
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The entry a `NROS-NNNN` token names, live or retired.
#[must_use]
pub fn lookup(token: &str) -> Option<&'static Entry> {
    parse_code(token).and_then(by_number)
}

/// The (up to) three entries whose numbers are nearest `number`, nearest
/// first; on a tie, the lower number first.
#[must_use]
pub fn nearest(number: u16) -> [Option<&'static Entry>; 3] {
    let mut out: [Option<&'static Entry>; 3] = [None; 3];
    for e in ALL {
        let d = e.number.abs_diff(number);
        let mut slot = None;
        for (i, o) in out.iter().enumerate() {
            match o {
                None => {
                    slot = Some(i);
                    break;
                }
                Some(c) => {
                    let dc = c.number.abs_diff(number);
                    if d < dc || (d == dc && e.number < c.number) {
                        slot = Some(i);
                        break;
                    }
                }
            }
        }
        if let Some(i) = slot {
            for j in (i + 1..out.len()).rev() {
                out[j] = out[j - 1];
            }
            out[i] = Some(e);
        }
    }
    out
}

impl Diag {
    /// The code's number.
    #[must_use]
    pub const fn number(self) -> u16 {
        self as u16
    }

    /// The code's row of [`ALL`].
    #[must_use]
    pub fn entry(self) -> &'static Entry {
        by_number(self.number()).expect("every Diag variant has a row in ALL")
    }

    /// The code as printed, `NROS-NNNN`.
    #[must_use]
    pub fn code(self) -> &'static str {
        self.entry().code
    }

    /// A refusal of this diagnostic, with `detail` as the site's own words.
    /// Add a more specific remedy with [`Refusal::help`].
    #[must_use]
    pub fn refuse(self, detail: &dyn fmt::Display) -> Refusal<'_> {
        Refusal {
            diag: self,
            detail,
            at: None,
            note_at: None,
            fixable: false,
            help: None,
            note: None,
            verbose: false,
            warning: false,
        }
    }

    /// Stop a build script with this diagnostic: the rendered refusal, then a
    /// panic. For a more specific remedy or a verbose note, build the
    /// [`Refusal`] with [`Diag::refuse`] and call [`Refusal::panic`].
    #[track_caller]
    pub fn panic(self, detail: fmt::Arguments<'_>) -> ! {
        self.refuse(&detail).panic()
    }
}

// RFC-0129 D7.
/// Where in a file a refusal points: the file as the user
/// names it, the 1-based line and column, the span's length in characters,
/// and the whole line's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location<'a> {
    /// The file, as the refusal prints it.
    pub path: &'a str,
    /// The 1-based line.
    pub line: u32,
    /// The 1-based column, in characters.
    pub column: u32,
    /// How many characters the underline covers (at least one is drawn).
    pub len: u32,
    /// The line's text, without its line break.
    pub text: &'a str,
}

/// A refusal, ready to render: the site's detail, where it points, the
/// entry's remedy (or the site's own), and the line that explains it.
#[derive(Clone, Copy)]
pub struct Refusal<'a> {
    diag: Diag,
    detail: &'a dyn fmt::Display,
    at: Option<Location<'a>>,
    note_at: Option<(Location<'a>, &'a dyn fmt::Display)>,
    fixable: bool,
    help: Option<&'a dyn fmt::Display>,
    note: Option<&'a dyn fmt::Display>,
    verbose: bool,
    warning: bool,
}

impl<'a> Refusal<'a> {
    /// The place in a file the refusal is about, rendered under the head line
    /// the way rustc shows a span.
    #[must_use]
    pub fn at(mut self, at: Location<'a>) -> Self {
        self.at = Some(at);
        self
    }

    // RFC-0129 D7.
    /// A second place the refusal is about: the line that states the fact the
    /// user's line was compared with (a board definition's `frameworks`),
    /// rendered under the primary span as a `note:` with its own span block.
    #[must_use]
    pub fn note_at(mut self, at: Location<'a>, label: &'a dyn fmt::Display) -> Self {
        self.note_at = Some((at, label));
        self
    }

    /// The remedy is mechanical: `nros fix` applies it, and the refusal says
    /// so on a `fix:` line.
    #[must_use]
    pub fn fixable(mut self, fixable: bool) -> Self {
        self.fixable = fixable;
        self
    }

    /// Replace the entry's remedy with a more specific one.
    #[must_use]
    pub fn help(mut self, help: &'a dyn fmt::Display) -> Self {
        self.help = Some(help);
        self
    }

    /// A contributor's note, printed only under verbose output. Internal ids
    /// may go here, and nowhere else in the refusal.
    #[must_use]
    pub fn note(mut self, note: &'a dyn fmt::Display) -> Self {
        self.note = Some(note);
        self
    }

    /// Whether the note prints.
    #[must_use]
    pub fn verbose(mut self, verbose: bool) -> Self {
        self.verbose = verbose;
        self
    }

    /// Render as a warning rather than an error: a lint whose level for this
    /// image is `warn` (RFC-0151 D4). The level is the caller's to resolve;
    /// a code that is not a lint is always an error.
    #[must_use]
    pub fn warning(mut self, warning: bool) -> Self {
        self.warning = warning && self.diag.entry().lint.is_some();
        self
    }

    /// The diagnostic this refusal raises.
    #[must_use]
    pub fn diag(&self) -> Diag {
        self.diag
    }

    /// Panic with the rendered refusal: the build-script constructor. With the
    /// `std` feature, `NROS_VERBOSE=1` turns the note on.
    #[track_caller]
    pub fn panic(self) -> ! {
        #[cfg(feature = "std")]
        let this = if std::env::var_os("NROS_VERBOSE").is_some_and(|v| v == "1") {
            self.verbose(true)
        } else {
            self
        };
        #[cfg(not(feature = "std"))]
        let this = self;
        panic!("\n{this}")
    }
}

impl fmt::Display for Refusal<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let e = self.diag.entry();
        let head = if self.warning { "warning" } else { "error" };
        write!(f, "{head}[{}]: {}", e.code, self.detail)?;
        if let Some(at) = &self.at {
            write_location(f, at)?;
        }
        if let Some((at, label)) = &self.note_at {
            write!(f, "\n  note: {label}")?;
            write_location(f, at)?;
        }
        match self.help {
            Some(h) => write!(f, "\n  help: {h}")?,
            None => write!(f, "\n  help: {}", e.remedy)?,
        }
        if self.fixable {
            write!(
                f,
                "\n  fix: nros fix   (prints the change; --apply writes it)"
            )?;
        }
        if self.verbose
            && let Some(n) = self.note
        {
            write!(f, "\n  note: {n}")?;
        }
        if let Some(lint) = e.lint {
            write!(
                f,
                "\n  lint: {} (its level is set in system.toml's [lints] table)",
                lint.name
            )?;
        }
        write!(f, "\n  explain: nros code show {}", e.code)
    }
}

/// rustc's span block: the `-->` line, the source line with its number in a
/// gutter, and a caret underline below the span.
fn write_location(f: &mut fmt::Formatter<'_>, at: &Location<'_>) -> fmt::Result {
    let mut width = 1;
    let mut n = at.line / 10;
    while n > 0 {
        width += 1;
        n /= 10;
    }
    write!(
        f,
        "\n{:w$}--> {}:{}:{}",
        "",
        at.path,
        at.line,
        at.column,
        w = width + 1
    )?;
    write!(f, "\n{:w$} |", "", w = width + 1)?;
    write!(f, "\n {:>w$} | {}", at.line, at.text, w = width)?;
    write!(f, "\n{:w$} | ", "", w = width + 1)?;
    for _ in 1..at.column {
        f.write_str(" ")?;
    }
    for _ in 0..at.len.max(1) {
        f.write_str("^")?;
    }
    Ok(())
}

impl fmt::Debug for Refusal<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests;
