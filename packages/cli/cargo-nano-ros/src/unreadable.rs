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
