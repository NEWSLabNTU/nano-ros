//! A cycle of interface packages: the types of one nest a type of the next,
//! and the last nests one of the first.
//!
//! A generated package depends on every package its fields name, so a cycle
//! is a set of packages no build can order. Left alone it surfaces far from
//! its cause, as cargo's `cyclic package dependency` or as an incomplete type
//! in a C header; ROS's own tools refuse it too.
// GitHub #6336 -- RFC-0152 D6 reason 6.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use rosidl_bindgen::ament::Package;
use rosidl_parser::{FieldType, Interface, Message};

/// The messages of one interface, each with the name a field of it is
/// reported under: `<pkg>/msg/<Name>`, `<pkg>/srv/<Name>_Request`, ...
#[must_use]
pub fn interface_messages(pkg: &str, name: &str, interface: Interface) -> Vec<(String, Message)> {
    match interface {
        Interface::Message(m) => vec![(format!("{pkg}/msg/{name}"), m)],
        Interface::Service(s) => vec![
            (format!("{pkg}/srv/{name}_Request"), s.request),
            (format!("{pkg}/srv/{name}_Response"), s.response),
        ],
        Interface::Action(a) => vec![
            (format!("{pkg}/action/{name}_Goal"), a.spec.goal),
            (format!("{pkg}/action/{name}_Result"), a.spec.result),
            (format!("{pkg}/action/{name}_Feedback"), a.spec.feedback),
        ],
    }
}

/// Every message of `package` that reads. A file that does not is reported by
/// generation, with its line; it names no package here.
#[must_use]
pub fn package_messages(pkg: &str, package: &Package) -> Vec<(String, Message)> {
    let mut out = Vec::new();
    for name in package.message_names() {
        if let Ok(m) = package.load_message(&name) {
            out.extend(interface_messages(pkg, &name, Interface::Message(m)));
        }
    }
    for name in package.service_names() {
        if let Ok(s) = package.load_service(&name) {
            out.extend(interface_messages(pkg, &name, Interface::Service(s)));
        }
    }
    for name in package.action_names() {
        if let Ok(a) = package.load_action(&name) {
            out.extend(interface_messages(pkg, &name, Interface::Action(a)));
        }
    }
    out
}

/// The package a field type names, with the type, for a nested type of
/// another package (through arrays and sequences).
fn package_of(ft: &FieldType) -> Option<(&str, &str)> {
    match ft {
        FieldType::NamespacedType {
            package: Some(p),
            name,
        } => Some((p.as_str(), name.as_str())),
        FieldType::Array { element_type, .. }
        | FieldType::Sequence { element_type }
        | FieldType::BoundedSequence { element_type, .. } => package_of(element_type),
        _ => None,
    }
}

/// Each package other than `own` that `messages` name, with the first field
/// naming it, as `<pkg>/msg/<Name>.<field>: <dep>/<Type>`.
#[must_use]
pub fn uses(own: &str, messages: &[(String, Message)]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (what, msg) in messages {
        for f in &msg.fields {
            if let Some((dep, ty)) = package_of(&f.field_type)
                && dep != own
            {
                out.entry(dep.to_owned())
                    .or_insert_with(|| format!("{what}.{}: {dep}/{ty}", f.name));
            }
        }
    }
    out
}

/// One step of a cycle: `package`'s field `field` names the next package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub package: String,
    pub field: String,
}

/// A cycle reachable from `roots` over `uses_of` (a package's [`uses`];
/// `None` for one with no types to read), or `None`. Deterministic: packages
/// and their uses are walked in name order. The cycle starts at the first root
/// on it, else at its smallest name.
pub fn find(
    roots: &[String],
    mut uses_of: impl FnMut(&str) -> Option<BTreeMap<String, String>>,
) -> Option<Vec<Step>> {
    let mut done = BTreeSet::new();
    let mut memo: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for root in roots {
        let mut path: Vec<Step> = Vec::new();
        if let Some(cycle) = walk(root, &mut path, &mut done, &mut memo, &mut uses_of) {
            let start = roots
                .iter()
                .find_map(|r| cycle.iter().position(|s| &s.package == r))
                .unwrap_or_else(|| {
                    (0..cycle.len())
                        .min_by(|a, b| cycle[*a].package.cmp(&cycle[*b].package))
                        .unwrap_or(0)
                });
            let mut cycle = cycle;
            cycle.rotate_left(start);
            return Some(cycle);
        }
    }
    None
}

fn walk(
    pkg: &str,
    path: &mut Vec<Step>,
    done: &mut BTreeSet<String>,
    memo: &mut BTreeMap<String, BTreeMap<String, String>>,
    uses_of: &mut impl FnMut(&str) -> Option<BTreeMap<String, String>>,
) -> Option<Vec<Step>> {
    if let Some(at) = path.iter().position(|s| s.package == pkg) {
        return Some(path[at..].to_vec());
    }
    if done.contains(pkg) {
        return None;
    }
    if !memo.contains_key(pkg) {
        let found = uses_of(pkg).unwrap_or_default();
        memo.insert(pkg.to_owned(), found);
    }
    let next: Vec<(String, String)> = memo[pkg]
        .iter()
        .map(|(d, f)| (d.clone(), f.clone()))
        .collect();
    for (dep, field) in next {
        path.push(Step {
            package: pkg.to_owned(),
            field,
        });
        let found = walk(&dep, path, done, memo, uses_of);
        path.pop();
        if found.is_some() {
            return found;
        }
    }
    done.insert(pkg.to_owned());
    None
}

/// The `package.xml` at or above `file`'s folder: the package a file of an
/// args file belongs to.
#[must_use]
pub fn package_xml_above(file: &Path) -> Option<PathBuf> {
    file.ancestors()
        .skip(1)
        .map(|d| d.join("package.xml"))
        .find(|x| x.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(edges: &[(&str, &str)]) -> impl FnMut(&str) -> Option<BTreeMap<String, String>> {
        let mut g: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        for (a, b) in edges {
            g.entry((*a).to_owned())
                .or_default()
                .insert((*b).to_owned(), format!("{a}/msg/X.{b}: {b}/X"));
        }
        move |p| g.get(p).cloned()
    }

    #[test]
    fn a_cycle_is_found_and_starts_at_the_root_on_it() {
        let c = find(
            &["b".into()],
            graph(&[("a", "b"), ("b", "c"), ("c", "a"), ("c", "d")]),
        )
        .expect("a -> b -> c -> a");
        let names: Vec<&str> = c.iter().map(|s| s.package.as_str()).collect();
        assert_eq!(names, ["b", "c", "a"]);
        assert_eq!(c[0].field, "b/msg/X.c: c/X");
    }

    #[test]
    fn a_cycle_below_the_root_starts_at_its_smallest_name() {
        let c = find(&["r".into()], graph(&[("r", "y"), ("y", "x"), ("x", "y")])).expect("x <-> y");
        let names: Vec<&str> = c.iter().map(|s| s.package.as_str()).collect();
        assert_eq!(names, ["x", "y"]);
    }

    #[test]
    fn a_diamond_is_no_cycle() {
        assert_eq!(
            find(
                &["a".into()],
                graph(&[("a", "b"), ("a", "c"), ("b", "d"), ("c", "d")]),
            ),
            None
        );
    }
}
