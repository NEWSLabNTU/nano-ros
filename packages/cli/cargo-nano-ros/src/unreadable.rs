//! The one diagnostic for an interface package nano-ros cannot read
//! (RFC-0152 D6, GitHub #6336): `NROS-0044 InterfacePackageUnreadable`.
//!
//! It names the package, the package that wanted it, the search list it used
//! (D2, each entry with the reason it is on the list) and one reason, and it
//! ends with a remedy. Every road prints this text: the cargo road through the
//! CLI, the cmake and west roads by printing what the CLI they run composed.
//! Nothing else composes a "package not found" message for an interface
//! package.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use nros_diagnostic_codes::Diag;

use crate::interface_paths::InterfacePath;

/// Why the package cannot be read.
// GitHub #6336 -- the other reasons of RFC-0152 D6 join this enum in the
// slices that detect them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// No entry of the search list holds a package of that name.
    NotFound,
    /// The package at this directory lists no interface files.
    NoInterfaces(PathBuf),
    /// The interface list of the package at this directory could not be read:
    /// its own CMake failed in the recording configure, with CMake's message,
    /// or a file could not be read.
    ListUnreadable(PathBuf, String),
    /// An interface file does not parse: the file, the line when known, and
    /// what the parser expected.
    BadFile {
        file: PathBuf,
        line: Option<usize>,
        what: String,
    },
    /// An interface file uses a construct outside the subset nano-ros
    /// generates code for.
    Unsupported { file: PathBuf, what: String },
    /// The package is on a cycle: each step's field names a type of the next
    /// package, and the last names one of the first.
    Cycle(Vec<crate::cycle::Step>),
}

impl Reason {
    /// The reason an index load recorded for a package it found and did not
    /// index.
    #[must_use]
    pub fn of_skipped(why: &rosidl_bindgen::ament::Skipped) -> Self {
        match why {
            rosidl_bindgen::ament::Skipped::NoInterfaces(dir) => Reason::NoInterfaces(dir.clone()),
            rosidl_bindgen::ament::Skipped::Unreadable(dir, said) => {
                Reason::ListUnreadable(dir.clone(), said.clone())
            }
        }
    }

    fn says(&self) -> String {
        match self {
            Reason::NotFound => "it is not on the search list".into(),
            Reason::NoInterfaces(dir) => {
                format!("it is at {}, and declares no interfaces", dir.display())
            }
            Reason::BadFile { file, line, what } => match line {
                Some(line) => format!("{}:{line} does not parse: {what}", file.display()),
                None => format!("{} does not parse: {what}", file.display()),
            },
            Reason::Cycle(steps) => {
                let mut s = String::from("it is on a dependency cycle:");
                for step in steps {
                    s.push_str(&format!("\n    {}", step.field));
                }
                s
            }
            Reason::Unsupported { file, what } => format!(
                "{} uses a construct nano-ros does not generate code for: {what}",
                file.display()
            ),
            Reason::ListUnreadable(dir, said) => format!(
                "it is at {}, and its interface list could not be read:\n    {}",
                dir.display(),
                said.trim_end().replace('\n', "\n    ")
            ),
        }
    }
}

/// One package that cannot be read, and what is known about why.
#[derive(Debug, Clone)]
pub struct Unreadable {
    /// The package that cannot be read.
    pub package: String,
    /// The package that wanted it, by name, and the `package.xml` that says so.
    pub wanted_by: Option<(String, PathBuf)>,
    pub reason: Reason,
    /// The list that was searched, in order.
    pub searched: Vec<InterfacePath>,
}

impl Unreadable {
    /// The diagnostic.
    #[must_use]
    pub fn render(&self) -> String {
        let detail = Detail(self);
        let help = Help(self);
        Diag::InterfacePackageUnreadable
            .refuse(&detail)
            .help(&help)
            .to_string()
    }
}

struct Detail<'a>(&'a Unreadable);

impl fmt::Display for Detail<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let u = self.0;
        write!(
            f,
            "interface package `{}` cannot be read: {}",
            u.package,
            u.reason.says()
        )?;
        if let Some((name, xml)) = &u.wanted_by {
            write!(f, "\n  wanted by: {name} ({})", xml.display())?;
        }
        write!(f, "\n  searched, in order:")?;
        if u.searched.is_empty() {
            write!(f, "\n    (nothing: the list is empty)")?;
        }
        for (i, p) in u.searched.iter().enumerate() {
            write!(
                f,
                "\n    {}. {}  ({})",
                i + 1,
                p.dir.display(),
                p.origin.reason()
            )?;
        }
        Ok(())
    }
}

struct Help<'a>(&'a Unreadable);

impl fmt::Display for Help<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0.reason {
            Reason::NoInterfaces(_) => write!(
                f,
                "list its interface files in `rosidl_generate_interfaces(...)` in its \
                 CMakeLists.txt, or depend on the package that provides the type"
            ),
            Reason::BadFile { .. } => write!(
                f,
                "fix the file at the line given; `ros2 interface show <pkg>/<kind>/<Type>` \
                 reads the same file with ROS's own parser"
            ),
            Reason::Cycle(_) => write!(
                f,
                "a package cannot nest a type from a package that nests one of its own: move \
                 the types they share into one of them, or into a third package both depend on"
            ),
            Reason::Unsupported { .. } => write!(
                f,
                "spell the member as a `.msg` type can (a sequence, a fixed array, a \
                 primitive or another message), or file an issue naming the construct"
            ),
            Reason::ListUnreadable(..) => write!(
                f,
                "fix what is quoted above in `{}`, then run the command again",
                self.0.package
            ),
            Reason::NotFound => write!(
                f,
                "source the underlay that provides `{}`, or add the directory that holds it \
                 to `[workspace] package_paths` in nros.toml; `nros ws interface-paths` prints \
                 this list",
                self.0.package
            ),
        }
    }
}

/// [`Unreadable`] for `package`, over the search list this process runs with
/// (`NROS_INTERFACE_SEARCH_PATH`, then ament, then the bundled packages),
/// rendered: what the CMake and Zephyr generators print.
#[must_use]
pub fn unreadable_here(package: &str, wanted_by: Option<&Path>, reason: Reason) -> String {
    // search-path-edge: the codegen subprocess's form, as `interface-packages`.
    let search_path = std::env::var("NROS_INTERFACE_SEARCH_PATH").ok();
    Unreadable {
        package: package.to_owned(),
        wanted_by: wanted_by.map(|xml| (wanting_package(xml), xml.to_path_buf())),
        reason,
        searched: crate::interface_paths::interface_paths_of(search_path.as_deref()),
    }
    .render()
}

/// [`Unreadable::render`] for a file of `package` that could not be read
/// while generating its bindings, as an error to return.
pub fn bad_file(package: &str, err: &rosidl_parser::InterfaceFileError) -> eyre::Report {
    // The parsers' own texts carry the position first ("line N, column M: "
    // for a .msg, "Parse error at N:M: " for an .idl); the reason states the
    // line once, after the file.
    let what = match err.why.split_once(": ") {
        Some((head, rest))
            if err.line.is_some()
                && (head.starts_with("line ") || head.starts_with("Parse error at ")) =>
        {
            rest
        }
        _ => err.why.as_str(),
    };
    let reason = if err.unsupported {
        Reason::Unsupported {
            file: err.path.clone(),
            what: what.to_owned(),
        }
    } else {
        Reason::BadFile {
            file: err.path.clone(),
            line: err.line,
            what: what.to_owned(),
        }
    };
    eyre::eyre!(unreadable_here(package, None, reason))
}

/// The refusal for a cycle [`crate::cycle::find`] returned, as an error:
/// NROS-0044 for its first package, wanted by its last, over `searched`.
pub fn cycle(
    steps: Vec<crate::cycle::Step>,
    xml_of: impl Fn(&str) -> Option<PathBuf>,
    searched: Vec<crate::interface_paths::InterfacePath>,
) -> eyre::Report {
    let package = steps.first().map(|s| s.package.clone()).unwrap_or_default();
    let wanted_by = steps
        .last()
        .and_then(|s| xml_of(&s.package).map(|xml| (s.package.clone(), xml)));
    eyre::eyre!(
        Unreadable {
            package,
            wanted_by,
            reason: Reason::Cycle(steps),
            searched,
        }
        .render()
    )
}

/// `report`, or when an interface file of `package` could not be read
/// somewhere below it, [`bad_file`] in its place: what a generator that
/// returns an eyre report (the Rust one) raises, said as NROS-0044.
pub fn explain(package: &str, report: eyre::Report) -> eyre::Report {
    let found = report
        .chain()
        .find_map(|c| c.downcast_ref::<rosidl_parser::InterfaceFileError>());
    match found {
        Some(err) => bad_file(package, err),
        None => report,
    }
}

/// The name a `package.xml` declares, or its directory's name when it cannot
/// be read: the package that wanted a dependency, for [`Unreadable::wanted_by`].
#[must_use]
pub fn wanting_package(package_xml: &Path) -> String {
    crate::package_xml::PackageXml::parse(package_xml)
        .map(|p| p.name)
        .unwrap_or_else(|_| {
            package_xml
                .parent()
                .and_then(Path::file_name)
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interface_paths::Origin;

    fn sample() -> Unreadable {
        Unreadable {
            package: "missing_msgs".into(),
            wanted_by: Some((
                "my_node".into(),
                PathBuf::from("/ws/src/my_node/package.xml"),
            )),
            reason: Reason::NotFound,
            searched: vec![
                InterfacePath {
                    dir: PathBuf::from("/ws/src"),
                    origin: Origin::SearchPath,
                },
                InterfacePath {
                    dir: PathBuf::from("/prefix/share"),
                    origin: Origin::Ament,
                },
            ],
        }
    }

    /// The one shape: code, package, wanting package, the list with each
    /// entry's reason, and the remedy naming the package.
    #[test]
    fn a_package_not_found_names_what_wanted_it_and_where_it_looked() {
        let t = sample().render();
        assert!(t.starts_with("error[NROS-0044]: "), "{t}");
        assert!(
            t.contains(
                "interface package `missing_msgs` cannot be read: it is not on the search list"
            ),
            "{t}"
        );
        assert!(
            t.contains("wanted by: my_node (/ws/src/my_node/package.xml)"),
            "{t}"
        );
        assert!(
            t.contains("1. /ws/src  (NROS_INTERFACE_SEARCH_PATH)"),
            "{t}"
        );
        assert!(t.contains("2. /prefix/share  (AMENT_PREFIX_PATH)"), "{t}");
        assert!(
            t.contains("help: source the underlay that provides `missing_msgs`"),
            "{t}"
        );
        assert!(t.contains("explain: nros code show NROS-0044"), "{t}");
    }
}
