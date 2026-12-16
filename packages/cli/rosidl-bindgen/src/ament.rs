//! Ament index integration for discovering ROS 2 packages and interface files.
//!
//! This module provides functionality to:
//! - Parse AMENT_PREFIX_PATH environment variable
//! - Discover ROS 2 packages in the ament index
//! - Locate interface files (.msg, .srv, .action) within packages

use eyre::{Result, WrapErr, eyre};
use std::{
    collections::{BTreeMap, HashMap, hash_map::Entry},
    path::{Path, PathBuf},
};

pub use rosidl_codegen::interface_files::{
    InterfaceFile, InterfaceFormat, InterfaceKind, has_interface_files, interface_files,
};

/// Represents a ROS 2 package discovered in the ament index
#[derive(Debug, Clone)]
pub struct Package {
    /// Package name (e.g., "std_msgs", "geometry_msgs")
    pub name: String,
    /// Package version from package.xml
    pub version: String,
    /// Path to the package's share directory
    pub share_dir: PathBuf,
    /// Interface files found in the package
    pub interfaces: InterfaceFiles,
    /// Where each interface file really is (#6218): a source package may keep
    /// `system/msg/Foo.msg` rather than `msg/Foo.msg`. A name absent here is
    /// looked up in the flat `share_dir/<kind>/` layout.
    pub paths: BTreeMap<(InterfaceKind, InterfaceFormat, String), PathBuf>,
}

/// Interface files discovered in a package, by type name. Each kind is found
/// in any folder of that name in the package (`msg/`, `system/msg/`, …).
#[derive(Debug, Clone, Default)]
pub struct InterfaceFiles {
    /// .msg files
    pub messages: Vec<String>,
    /// .srv files
    pub services: Vec<String>,
    /// .action files
    pub actions: Vec<String>,
    /// hand-written .idl files in a msg/ folder
    pub idl_messages: Vec<String>,
    /// hand-written .idl files in a srv/ folder
    pub idl_services: Vec<String>,
    /// hand-written .idl files in an action/ folder
    pub idl_actions: Vec<String>,
}

impl Package {
    /// Create a new package from a share directory path — an installed share
    /// dir or a source package dir; both layouts are read by the one rule in
    /// [`interface_files`] (#6218).
    pub fn from_share_dir(share_dir: PathBuf) -> Result<Self> {
        let name = share_dir
            .file_name()
            .ok_or_else(|| eyre!("Invalid share directory path"))?
            .to_string_lossy()
            .to_string();

        // Parse version from package.xml
        let version = parse_package_version(&share_dir);

        let mut interfaces = InterfaceFiles::default();
        let mut paths = BTreeMap::new();
        let found = interface_files(&share_dir).wrap_err_with(|| {
            format!("Failed to read interface files of {}", share_dir.display())
        })?;
        for file in found {
            let list = match (file.kind, file.format) {
                (InterfaceKind::Msg, InterfaceFormat::Native) => &mut interfaces.messages,
                (InterfaceKind::Srv, InterfaceFormat::Native) => &mut interfaces.services,
                (InterfaceKind::Action, InterfaceFormat::Native) => &mut interfaces.actions,
                (InterfaceKind::Msg, InterfaceFormat::Idl) => &mut interfaces.idl_messages,
                (InterfaceKind::Srv, InterfaceFormat::Idl) => &mut interfaces.idl_services,
                (InterfaceKind::Action, InterfaceFormat::Idl) => &mut interfaces.idl_actions,
            };
            list.push(file.name.clone());
            paths.insert((file.kind, file.format, file.name), file.path);
        }

        Ok(Package {
            name,
            version,
            share_dir,
            interfaces,
            paths,
        })
    }

    /// The real path of interface `name` of `kind` in `format`, falling back
    /// to the flat `share_dir/<kind>/<name>.<ext>` layout.
    pub fn interface_path(
        &self,
        kind: InterfaceKind,
        format: InterfaceFormat,
        name: &str,
    ) -> PathBuf {
        if let Some(p) = self.paths.get(&(kind, format, name.to_string())) {
            return p.clone();
        }
        let ext = match format {
            InterfaceFormat::Native => kind.dir_name(),
            InterfaceFormat::Idl => "idl",
        };
        self.share_dir
            .join(kind.dir_name())
            .join(format!("{name}.{ext}"))
    }

    /// Get the absolute path to a message file
    pub fn get_message_path(&self, name: &str) -> PathBuf {
        self.interface_path(InterfaceKind::Msg, InterfaceFormat::Native, name)
    }

    /// Get the absolute path to a service file
    pub fn get_service_path(&self, name: &str) -> PathBuf {
        self.interface_path(InterfaceKind::Srv, InterfaceFormat::Native, name)
    }

    /// Get the absolute path to an action file
    pub fn get_action_path(&self, name: &str) -> PathBuf {
        self.interface_path(InterfaceKind::Action, InterfaceFormat::Native, name)
    }

    /// Get the absolute path to an IDL message file
    pub fn get_idl_message_path(&self, name: &str) -> PathBuf {
        self.interface_path(InterfaceKind::Msg, InterfaceFormat::Idl, name)
    }

    /// Get the absolute path to an IDL service file
    pub fn get_idl_service_path(&self, name: &str) -> PathBuf {
        self.interface_path(InterfaceKind::Srv, InterfaceFormat::Idl, name)
    }

    /// Get the absolute path to an IDL action file
    pub fn get_idl_action_path(&self, name: &str) -> PathBuf {
        self.interface_path(InterfaceKind::Action, InterfaceFormat::Idl, name)
    }

    /// The path type `name` of `kind` is READ from: its native file when the
    /// package has one, else its hand-written `.idl` (RFC-0152: a package may
    /// ship a type only as `.idl`). Falls back to the native layout, so a
    /// missing type reports the path a person would look for.
    pub fn source_path(&self, kind: InterfaceKind, name: &str) -> PathBuf {
        let key = |format| (kind, format, name.to_string());
        if !self.paths.contains_key(&key(InterfaceFormat::Native))
            && self.paths.contains_key(&key(InterfaceFormat::Idl))
        {
            return self.interface_path(kind, InterfaceFormat::Idl, name);
        }
        self.interface_path(kind, InterfaceFormat::Native, name)
    }

    /// Message `name`, read from whichever file defines it.
    pub fn load_message(&self, name: &str) -> Result<rosidl_parser::Message> {
        Ok(rosidl_parser::load_message_file(
            &self.source_path(InterfaceKind::Msg, name),
        )?)
    }

    /// Service `name`, read from whichever file defines it.
    pub fn load_service(&self, name: &str) -> Result<rosidl_parser::Service> {
        Ok(rosidl_parser::load_service_file(
            &self.source_path(InterfaceKind::Srv, name),
        )?)
    }

    /// Action `name`, read from whichever file defines it.
    pub fn load_action(&self, name: &str) -> Result<rosidl_parser::Action> {
        Ok(rosidl_parser::load_action_file(
            &self.source_path(InterfaceKind::Action, name),
        )?)
    }

    /// Every message type the package defines, native or `.idl`-only, sorted.
    pub fn message_names(&self) -> Vec<String> {
        union(&self.interfaces.messages, &self.interfaces.idl_messages)
    }

    /// Every service type the package defines, native or `.idl`-only, sorted.
    pub fn service_names(&self) -> Vec<String> {
        union(&self.interfaces.services, &self.interfaces.idl_services)
    }

    /// Every action type the package defines, native or `.idl`-only, sorted.
    pub fn action_names(&self) -> Vec<String> {
        union(&self.interfaces.actions, &self.interfaces.idl_actions)
    }

    /// Check if package has any interface files
    pub fn has_interfaces(&self) -> bool {
        !self.interfaces.messages.is_empty()
            || !self.interfaces.services.is_empty()
            || !self.interfaces.actions.is_empty()
            || !self.interfaces.idl_messages.is_empty()
            || !self.interfaces.idl_services.is_empty()
            || !self.interfaces.idl_actions.is_empty()
    }
}

fn union(native: &[String], idl: &[String]) -> Vec<String> {
    let mut all: Vec<String> = native.iter().chain(idl).cloned().collect();
    all.sort();
    all.dedup();
    all
}

/// Parse package version from package.xml
///
/// Returns the version string from the <version> tag in package.xml.
/// If package.xml doesn't exist or version tag is not found, defaults to "0.0.0".
fn parse_package_version(share_dir: &Path) -> String {
    let package_xml_path = share_dir.join("package.xml");

    if !package_xml_path.exists() {
        return "0.0.0".to_string();
    }

    let xml_content = match std::fs::read_to_string(&package_xml_path) {
        Ok(content) => content,
        Err(_) => return "0.0.0".to_string(),
    };

    // Simple XML parsing for <version> tag
    for line in xml_content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("<version>") && trimmed.ends_with("</version>") {
            let version = trimmed
                .trim_start_matches("<version>")
                .trim_end_matches("</version>")
                .trim();
            return version.to_string();
        }
    }

    // Default to 0.0.0 if version tag not found
    "0.0.0".to_string()
}

/// A package directory an index load found and did not index, and why.
// GitHub #6336 -- RFC-0152 D6 reasons 2 and 3. The loaders used to drop these
// silently, so a package nano-ros could not read reported as "not found".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skipped {
    /// The package is there and lists no interface files.
    NoInterfaces(PathBuf),
    /// Its interface list could not be read; the message says why (its own
    /// CMake failed in the recording configure, or a file could not be read).
    Unreadable(PathBuf, String),
}

/// Ament index for discovering ROS 2 packages
pub struct AmentIndex {
    /// Map of package name to Package
    packages: HashMap<String, Package>,
    /// Each name that one search-path entry holds more than once, with every
    /// directory holding it. `packages` keeps the first; a reader that needs
    /// the package refuses ([`AmentIndex::refuse_ambiguous`]).
    ambiguous: HashMap<String, Vec<PathBuf>>,
    /// Each name a load found and did not index, with why; the first place
    /// in search order decides, as for `packages`.
    skipped: HashMap<String, Skipped>,
}

/// Index `package` from `dir`, or record why not.
fn index_or_skip(
    found: Result<Package>,
    dir: &Path,
    packages: &mut HashMap<String, Package>,
    skipped: &mut HashMap<String, Skipped>,
) -> Option<Package> {
    let named = |p: &Path| {
        nros_pkg_index::read_package_xml_name(&p.join("package.xml"))
            .ok()
            .or_else(|| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default()
    };
    match found {
        Ok(package) if package.has_interfaces() => Some(package),
        Ok(package) => {
            let name = named(dir);
            if !packages.contains_key(&name) {
                skipped
                    .entry(name)
                    .or_insert(Skipped::NoInterfaces(package.share_dir));
            }
            None
        }
        Err(e) => {
            let name = named(dir);
            if !packages.contains_key(&name) {
                skipped
                    .entry(name)
                    .or_insert_with(|| Skipped::Unreadable(dir.to_path_buf(), format!("{e:#}")));
            }
            None
        }
    }
}

impl AmentIndex {
    /// Create a new AmentIndex by parsing AMENT_PREFIX_PATH environment variable
    pub fn from_env() -> Result<Self> {
        let ament_prefix_path = std::env::var("AMENT_PREFIX_PATH")
            .wrap_err("AMENT_PREFIX_PATH environment variable not set")?;

        Self::from_path_string(&ament_prefix_path)
    }

    /// Create a new AmentIndex from a path string (colon-separated paths)
    pub fn from_path_string(path_string: &str) -> Result<Self> {
        let mut packages = HashMap::new();
        let mut skipped = HashMap::new();

        // Split by ':' (Unix) or ';' (Windows)
        let separator = if cfg!(windows) { ';' } else { ':' };
        let paths: Vec<&str> = path_string.split(separator).collect();

        for prefix_path in paths {
            if prefix_path.is_empty() {
                continue;
            }

            let prefix = PathBuf::from(prefix_path);
            if !prefix.exists() {
                eprintln!(
                    "Warning: AMENT_PREFIX_PATH entry does not exist: {}",
                    prefix.display()
                );
                continue;
            }

            // Look for packages in share/
            let share_root = prefix.join("share");
            if !share_root.exists() {
                continue;
            }

            // Scan for packages
            if let Ok(entries) = std::fs::read_dir(&share_root) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        // Only a package with interface files is indexed; one
                        // without, or one that cannot be read, is recorded
                        // with why (#6336). The FIRST prefix that has a
                        // package wins — ament's rule, and what makes a
                        // sourced overlay shadow its underlay. `insert` let
                        // the LAST win, so an overlay's interface package was
                        // silently replaced by `/opt/ros`'s (issue 1781).
                        let found = Package::from_share_dir(path.clone());
                        if let Some(package) =
                            index_or_skip(found, &path, &mut packages, &mut skipped)
                        {
                            skipped.remove(&package.name);
                            packages.entry(package.name.clone()).or_insert(package);
                        }
                    }
                }
            }
        }

        Ok(AmentIndex {
            packages,
            ambiguous: HashMap::new(),
            skipped,
        })
    }

    /// Create an AmentIndex from one interface search-path entry: every
    /// interface package under `dir`, at any depth, or `dir` itself when it is
    /// a package. Also used for the interfaces bundled with nros.
    ///
    /// Packages are found by the one walk ([`nros_pkg_index::package_dirs`]),
    /// so a grouped workspace (`src/<group>/<pkg>`) and an ignore marker mean
    /// here what they mean to every other lookup. A package is indexed by its
    /// `package.xml`'s `<name>`, which its directory need not repeat; the
    /// first in path order keeps a name that occurs twice, and
    /// [`AmentIndex::refuse_ambiguous`] refuses it to a reader that needs it.
    ///
    /// A child of `dir` with interface files and no `package.xml` (an install
    /// that strips it) is read by its directory's name.
    pub fn from_directory(dir: &Path) -> Result<Self> {
        let mut packages: HashMap<String, Package> = HashMap::new();
        let mut ambiguous: HashMap<String, Vec<PathBuf>> = HashMap::new();
        let mut skipped: HashMap<String, Skipped> = HashMap::new();

        if !dir.exists() {
            return Ok(AmentIndex {
                packages,
                ambiguous,
                skipped,
            });
        }

        for pkg_dir in nros_pkg_index::package_dirs(dir).dirs {
            let found = Package::from_share_dir(pkg_dir.clone());
            if let Some(mut package) = index_or_skip(found, &pkg_dir, &mut packages, &mut skipped) {
                if let Ok(name) =
                    nros_pkg_index::read_package_xml_name(&pkg_dir.join("package.xml"))
                {
                    package.name = name;
                }
                skipped.remove(&package.name);
                match packages.entry(package.name.clone()) {
                    Entry::Vacant(v) => {
                        v.insert(package);
                    }
                    Entry::Occupied(first) => ambiguous
                        .entry(package.name)
                        .or_insert_with(|| vec![first.get().share_dir.clone()])
                        .push(pkg_dir),
                }
            }
        }
        if dir.join("package.xml").is_file() {
            return Ok(AmentIndex {
                packages,
                ambiguous,
                skipped,
            });
        }
        for entry in std::fs::read_dir(dir)
            .wrap_err_with(|| format!("Failed to read directory: {}", dir.display()))?
        {
            let path = entry?.path();
            if path.is_dir()
                && !path.join("package.xml").is_file()
                && !nros_pkg_index::walk_prunes(&path)
                && let Ok(package) = Package::from_share_dir(path)
                && package.has_interfaces()
            {
                packages.entry(package.name.clone()).or_insert(package);
            }
        }

        Ok(AmentIndex {
            packages,
            ambiguous,
            skipped,
        })
    }

    /// Merge another AmentIndex into this one.
    ///
    /// Packages from `other` are added only if they don't already exist in `self`.
    /// This allows the ament index (from ROS 2 environment) to take precedence
    /// over bundled interfaces.
    pub fn merge(&mut self, other: AmentIndex) {
        for (name, copies) in other.ambiguous {
            if !self.packages.contains_key(&name) {
                self.ambiguous.insert(name, copies);
            }
        }
        for (name, package) in other.packages {
            self.skipped.remove(&name);
            self.packages.entry(name).or_insert(package);
        }
        for (name, why) in other.skipped {
            if !self.packages.contains_key(&name) {
                self.skipped.entry(name).or_insert(why);
            }
        }
    }

    /// Why `name` is not indexed though a load found it: it lists no
    /// interfaces, or its interface list could not be read. `None` for a name
    /// that is indexed or was found nowhere.
    pub fn skipped(&self, name: &str) -> Option<&Skipped> {
        self.skipped.get(name)
    }

    /// Refuse when the place that decides `name` holds it more than once,
    /// naming each copy. Asked for a package that is needed: an unrelated
    /// duplicate deep in an underlay stops nobody.
    ///
    /// # Errors
    ///
    /// `name` is in two places.
    pub fn refuse_ambiguous(&self, name: &str) -> Result<()> {
        match self.ambiguous.get(name) {
            Some(copies) => Err(eyre::eyre!(nros_pkg_index::in_two_places(name, copies))),
            None => Ok(()),
        }
    }

    /// Find a package by name
    pub fn find_package(&self, name: &str) -> Option<&Package> {
        self.packages.get(name)
    }

    /// Get all discovered packages
    #[allow(dead_code)] // Used by cargo-ros2 crate
    pub fn packages(&self) -> &HashMap<String, Package> {
        &self.packages
    }

    /// Get package count
    pub fn package_count(&self) -> usize {
        self.packages.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Helper to create a test ament prefix with packages
    fn create_test_prefix(temp_dir: &Path, prefix_name: &str) -> PathBuf {
        let prefix = temp_dir.join(prefix_name);
        fs::create_dir_all(&prefix).unwrap();
        prefix
    }

    /// Helper to create a test package with interface files
    fn create_test_package(
        prefix: &Path,
        package_name: &str,
        msgs: &[&str],
        srvs: &[&str],
        actions: &[&str],
    ) {
        let share_dir = prefix.join("share").join(package_name);

        // Create msg files
        if !msgs.is_empty() {
            let msg_dir = share_dir.join("msg");
            fs::create_dir_all(&msg_dir).unwrap();
            for msg in msgs {
                fs::write(msg_dir.join(format!("{}.msg", msg)), "# Test message\n").unwrap();
            }
        }

        // Create srv files
        if !srvs.is_empty() {
            let srv_dir = share_dir.join("srv");
            fs::create_dir_all(&srv_dir).unwrap();
            for srv in srvs {
                fs::write(
                    srv_dir.join(format!("{}.srv", srv)),
                    "# Test service\n---\n",
                )
                .unwrap();
            }
        }

        // Create action files
        if !actions.is_empty() {
            let action_dir = share_dir.join("action");
            fs::create_dir_all(&action_dir).unwrap();
            for action in actions {
                fs::write(
                    action_dir.join(format!("{}.action", action)),
                    "# Test action\n---\n---\n",
                )
                .unwrap();
            }
        }
    }

    #[test]
    fn test_parse_empty_path_string() {
        let index = AmentIndex::from_path_string("").unwrap();
        assert_eq!(index.package_count(), 0);
    }

    #[test]
    fn test_discover_package_with_messages() {
        let temp_dir = tempfile::tempdir().unwrap();
        let prefix = create_test_prefix(temp_dir.path(), "test_ws");
        create_test_package(&prefix, "test_msgs", &["Point", "Header"], &[], &[]);

        let path_string = prefix.to_str().unwrap();
        let index = AmentIndex::from_path_string(path_string).unwrap();

        assert_eq!(index.package_count(), 1);

        let pkg = index.find_package("test_msgs").unwrap();
        assert_eq!(pkg.name, "test_msgs");
        assert_eq!(pkg.interfaces.messages.len(), 2);
        assert!(pkg.interfaces.messages.contains(&"Header".to_string()));
        assert!(pkg.interfaces.messages.contains(&"Point".to_string()));
    }

    /// Issue 1781 — the FIRST prefix wins, as in ament: an overlay put ahead
    /// of its underlay on `AMENT_PREFIX_PATH` shadows the underlay's package.
    #[test]
    fn first_prefix_wins_so_an_overlay_shadows_its_underlay() {
        let temp_dir = tempfile::tempdir().unwrap();
        let overlay = create_test_prefix(temp_dir.path(), "overlay");
        let underlay = create_test_prefix(temp_dir.path(), "underlay");
        create_test_package(&overlay, "std_msgs", &["String", "OverlayOnly"], &[], &[]);
        create_test_package(&underlay, "std_msgs", &["String"], &[], &[]);

        let sep = if cfg!(windows) { ";" } else { ":" };
        let both = |a: &Path, b: &Path| format!("{}{sep}{}", a.display(), b.display());

        let index = AmentIndex::from_path_string(&both(&overlay, &underlay)).unwrap();
        let pkg = index.find_package("std_msgs").unwrap();
        assert!(
            pkg.interfaces.messages.contains(&"OverlayOnly".to_string()),
            "the overlay (first on the path) must win, got {:?}",
            pkg.interfaces.messages
        );

        // And the order is what decides it, not which prefix holds more.
        let index = AmentIndex::from_path_string(&both(&underlay, &overlay)).unwrap();
        let pkg = index.find_package("std_msgs").unwrap();
        assert!(!pkg.interfaces.messages.contains(&"OverlayOnly".to_string()));
    }

    #[test]
    fn test_discover_package_with_services() {
        let temp_dir = tempfile::tempdir().unwrap();
        let prefix = create_test_prefix(temp_dir.path(), "test_ws");
        create_test_package(&prefix, "test_srvs", &[], &["AddTwoInts", "SetBool"], &[]);

        let path_string = prefix.to_str().unwrap();
        let index = AmentIndex::from_path_string(path_string).unwrap();

        let pkg = index.find_package("test_srvs").unwrap();
        assert_eq!(pkg.interfaces.services.len(), 2);
        assert!(pkg.interfaces.services.contains(&"AddTwoInts".to_string()));
    }

    #[test]
    fn test_discover_package_with_actions() {
        let temp_dir = tempfile::tempdir().unwrap();
        let prefix = create_test_prefix(temp_dir.path(), "test_ws");
        create_test_package(
            &prefix,
            "test_actions",
            &[],
            &[],
            &["Fibonacci", "Navigate"],
        );

        let path_string = prefix.to_str().unwrap();
        let index = AmentIndex::from_path_string(path_string).unwrap();

        let pkg = index.find_package("test_actions").unwrap();
        assert_eq!(pkg.interfaces.actions.len(), 2);
        assert!(pkg.interfaces.actions.contains(&"Fibonacci".to_string()));
    }

    #[test]
    fn test_multiple_prefixes() {
        let temp_dir = tempfile::tempdir().unwrap();

        let prefix1 = create_test_prefix(temp_dir.path(), "ws1");
        create_test_package(&prefix1, "pkg1", &["Msg1"], &[], &[]);

        let prefix2 = create_test_prefix(temp_dir.path(), "ws2");
        create_test_package(&prefix2, "pkg2", &["Msg2"], &[], &[]);

        let path_string = format!(
            "{}:{}",
            prefix1.to_str().unwrap(),
            prefix2.to_str().unwrap()
        );
        let index = AmentIndex::from_path_string(&path_string).unwrap();

        assert_eq!(index.package_count(), 2);
        assert!(index.find_package("pkg1").is_some());
        assert!(index.find_package("pkg2").is_some());
    }

    #[test]
    fn test_parse_version_from_package_xml() {
        let temp_dir = tempfile::tempdir().unwrap();
        let share_dir = temp_dir.path().join("test_pkg");
        fs::create_dir_all(&share_dir).unwrap();

        // Create package.xml with version
        let package_xml = r#"<?xml version="1.0"?>
<package format="3">
  <name>test_pkg</name>
  <version>1.2.3</version>
  <description>Test package</description>
</package>
"#;
        fs::write(share_dir.join("package.xml"), package_xml).unwrap();

        let version = parse_package_version(&share_dir);
        assert_eq!(version, "1.2.3");
    }

    #[test]
    fn test_parse_version_missing_package_xml() {
        let temp_dir = tempfile::tempdir().unwrap();
        let share_dir = temp_dir.path().join("test_pkg");
        fs::create_dir_all(&share_dir).unwrap();

        // No package.xml created
        let version = parse_package_version(&share_dir);
        assert_eq!(version, "0.0.0");
    }

    #[test]
    fn test_parse_version_missing_version_tag() {
        let temp_dir = tempfile::tempdir().unwrap();
        let share_dir = temp_dir.path().join("test_pkg");
        fs::create_dir_all(&share_dir).unwrap();

        // Create package.xml without version tag
        let package_xml = r#"<?xml version="1.0"?>
<package format="3">
  <name>test_pkg</name>
  <description>Test package</description>
</package>
"#;
        fs::write(share_dir.join("package.xml"), package_xml).unwrap();

        let version = parse_package_version(&share_dir);
        assert_eq!(version, "0.0.0");
    }

    #[test]
    fn test_parse_version_various_formats() {
        let temp_dir = tempfile::tempdir().unwrap();

        // Test X.Y.Z format
        let share_dir1 = temp_dir.path().join("pkg1");
        fs::create_dir_all(&share_dir1).unwrap();
        fs::write(
            share_dir1.join("package.xml"),
            "<?xml version=\"1.0\"?>\n<package>\n  <version>2.3.4</version>\n</package>",
        )
        .unwrap();
        assert_eq!(parse_package_version(&share_dir1), "2.3.4");

        // Test X.Y format
        let share_dir2 = temp_dir.path().join("pkg2");
        fs::create_dir_all(&share_dir2).unwrap();
        fs::write(
            share_dir2.join("package.xml"),
            "<?xml version=\"1.0\"?>\n<package>\n  <version>5.6</version>\n</package>",
        )
        .unwrap();
        assert_eq!(parse_package_version(&share_dir2), "5.6");

        // Test X format
        let share_dir3 = temp_dir.path().join("pkg3");
        fs::create_dir_all(&share_dir3).unwrap();
        fs::write(
            share_dir3.join("package.xml"),
            "<?xml version=\"1.0\"?>\n<package>\n  <version>7</version>\n</package>",
        )
        .unwrap();
        assert_eq!(parse_package_version(&share_dir3), "7");
    }

    #[test]
    fn test_package_includes_version() {
        let temp_dir = tempfile::tempdir().unwrap();
        let share_dir = temp_dir.path().join("test_msgs");

        // Create package with version
        let msg_dir = share_dir.join("msg");
        fs::create_dir_all(&msg_dir).unwrap();
        fs::write(msg_dir.join("Point.msg"), "float64 x\nfloat64 y\n").unwrap();

        let package_xml = r#"<?xml version="1.0"?>
<package format="3">
  <name>test_msgs</name>
  <version>3.4.5</version>
  <description>Test messages</description>
</package>
"#;
        fs::write(share_dir.join("package.xml"), package_xml).unwrap();

        let package = Package::from_share_dir(share_dir).unwrap();
        assert_eq!(package.name, "test_msgs");
        assert_eq!(package.version, "3.4.5");
        assert_eq!(package.interfaces.messages.len(), 1);
    }

    /// #6218 — the issue's minimal repro: `rosidl_generate_interfaces(
    /// ${PROJECT_NAME} system/msg/Foo.msg)`. rosidl names it
    /// `grouped_msgs/msg/Foo`; the package must read as holding it, at its
    /// real path.
    fn grouped_msgs(root: &Path) -> PathBuf {
        let pkg = root.join("grouped_msgs");
        fs::create_dir_all(pkg.join("system/msg")).unwrap();
        fs::write(
            pkg.join("package.xml"),
            "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <name>grouped_msgs</name>\n  \
             <version>1.0.0</version>\n  \
             <member_of_group>rosidl_interface_packages</member_of_group>\n</package>\n",
        )
        .unwrap();
        fs::write(
            pkg.join("CMakeLists.txt"),
            "rosidl_generate_interfaces(${PROJECT_NAME} system/msg/Foo.msg)\n",
        )
        .unwrap();
        fs::write(pkg.join("system/msg/Foo.msg"), "uint8 state\n").unwrap();
        pkg
    }

    #[test]
    fn a_message_in_a_group_folder_is_found_at_its_real_path() {
        let t = tempfile::tempdir().unwrap();
        let pkg = grouped_msgs(t.path());
        let package = Package::from_share_dir(pkg.clone()).unwrap();
        assert_eq!(package.interfaces.messages, vec!["Foo".to_string()]);
        assert!(package.has_interfaces());
        assert_eq!(
            package.get_message_path("Foo"),
            pkg.join("system/msg/Foo.msg")
        );
        // ...and a source tree of such packages indexes it.
        let index = AmentIndex::from_directory(t.path()).unwrap();
        assert!(index.find_package("grouped_msgs").is_some());
    }

    /// A search-path entry's child carrying any ignore marker is not indexed;
    /// the entry itself carrying one still is, since somebody named it.
    #[test]
    fn an_ignored_package_is_not_indexed_but_a_named_root_is_read() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("clone");
        let mut ignored = Vec::new();
        for (i, marker) in nros_pkg_index::IGNORE_MARKERS.iter().enumerate() {
            let name = format!("ignored{i}_msgs");
            let pkg = root.join(&name);
            fs::create_dir_all(pkg.join("msg")).unwrap();
            fs::write(pkg.join("msg/Ping.msg"), "int32 seq\n").unwrap();
            fs::write(pkg.join(marker), "").unwrap();
            ignored.push(name);
        }
        let kept = root.join("kept_msgs");
        fs::create_dir_all(kept.join("msg")).unwrap();
        fs::write(kept.join("msg/Ping.msg"), "int32 seq\n").unwrap();

        let index = AmentIndex::from_directory(&root).unwrap();
        assert!(index.find_package("kept_msgs").is_some());
        for name in &ignored {
            assert!(index.find_package(name).is_none(), "{name} was indexed");
        }

        fs::write(root.join("COLCON_IGNORE"), "").unwrap();
        let index = AmentIndex::from_directory(&root).unwrap();
        assert!(index.find_package("kept_msgs").is_some());
    }

    /// With no declaration to read (the package is not in
    /// rosidl_interface_packages), the walk refuses one name in two folders.
    #[test]
    fn one_name_in_two_group_folders_is_refused_naming_both() {
        let t = tempfile::tempdir().unwrap();
        let pkg = grouped_msgs(t.path());
        fs::write(
            pkg.join("package.xml"),
            "<package format=\"3\"><name>grouped_msgs</name></package>",
        )
        .unwrap();
        fs::create_dir_all(pkg.join("operation/msg")).unwrap();
        fs::write(pkg.join("operation/msg/Foo.msg"), "uint8 other\n").unwrap();
        let err = format!("{:#}", Package::from_share_dir(pkg).unwrap_err());
        assert!(err.contains("system/msg/Foo.msg"), "{err}");
        assert!(err.contains("operation/msg/Foo.msg"), "{err}");
    }

    /// RFC-0152 D1: an interface package's list is what its
    /// rosidl_generate_interfaces call declares, so a file it does not list
    /// is not read, as colcon would not generate it.
    #[test]
    fn a_file_the_declaration_does_not_list_is_not_read() {
        let t = tempfile::tempdir().unwrap();
        let pkg = grouped_msgs(t.path());
        fs::create_dir_all(pkg.join("operation/msg")).unwrap();
        fs::write(pkg.join("operation/msg/Foo.msg"), "uint8 other\n").unwrap();
        fs::write(pkg.join("operation/msg/Unlisted.msg"), "uint8 x\n").unwrap();
        let package = Package::from_share_dir(pkg.clone()).unwrap();
        assert_eq!(package.interfaces.messages, vec!["Foo".to_string()]);
        assert_eq!(
            package.paths.values().next().unwrap(),
            &pkg.join("system/msg/Foo.msg")
        );
    }

    #[test]
    fn a_nested_package_is_not_read_as_part_of_its_parent() {
        let t = tempfile::tempdir().unwrap();
        let pkg = grouped_msgs(t.path());
        let inner = pkg.join("vendor/inner_msgs");
        fs::create_dir_all(inner.join("msg")).unwrap();
        fs::write(inner.join("package.xml"), "<package format=\"3\"/>").unwrap();
        fs::write(inner.join("msg/Bar.msg"), "uint8 a\n").unwrap();
        let package = Package::from_share_dir(pkg).unwrap();
        assert_eq!(package.interfaces.messages, vec!["Foo".to_string()]);
    }

    /// The flat layout keeps its old answer, including the path a getter
    /// gives for a name the scan never saw.
    #[test]
    fn a_flat_package_keeps_its_paths() {
        let t = tempfile::tempdir().unwrap();
        let share = t.path().join("flat_msgs");
        fs::create_dir_all(share.join("msg")).unwrap();
        fs::write(share.join("msg/Point.msg"), "float64 x\n").unwrap();
        let package = Package::from_share_dir(share.clone()).unwrap();
        assert_eq!(
            package.get_message_path("Point"),
            share.join("msg/Point.msg")
        );
        assert_eq!(package.get_service_path("Nope"), share.join("srv/Nope.srv"));
    }
}
