//! Read one interface file, whatever its format, into the `.msg` AST.
//!
//! The one reader every generator calls, so a `.msg` / `.srv` / `.action` and
//! a hand-written `.idl` reach code generation the same way. A native file's
//! kind is its extension; an `.idl` file's kind is the folder it sits in
//! (`msg/`, `srv/`, `action/`), the rule the package file lister classifies by.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use crate::{
    ast::{Action, Message, Service},
    idl::{lower_action, lower_message, lower_service, parse_idl_file},
    parse_action, parse_message, parse_service,
};

/// One interface, read.
#[derive(Debug, Clone, PartialEq)]
pub enum Interface {
    Message(Message),
    Service(Service),
    Action(Action),
}

/// Why an interface file could not be read.
#[derive(Debug)]
pub struct InterfaceFileError {
    pub path: PathBuf,
    pub why: String,
    /// The 1-based line the parser stopped at, when it got that far.
    // GitHub #6336 -- RFC-0152 D6 names a parse error by file and line.
    pub line: Option<usize>,
    /// The file parsed, and uses a construct outside the subset nano-ros
    /// generates code for (an IDL member with no `.msg` spelling).
    pub unsupported: bool,
}

impl fmt::Display for InterfaceFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.why)
    }
}

impl std::error::Error for InterfaceFileError {}

/// The interface kind a file holds: its extension, or for an `.idl` file the
/// folder it is in. `None` for a file that is no interface.
pub fn interface_kind(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()? {
        "msg" => Some("msg"),
        "srv" => Some("srv"),
        "action" => Some("action"),
        "idl" => match path.parent()?.file_name()?.to_str()? {
            "msg" => Some("msg"),
            "srv" => Some("srv"),
            "action" => Some("action"),
            _ => None,
        },
        _ => None,
    }
}

/// Read the interface at `path`: its type name (the file stem) and its AST.
pub fn load_interface_file(path: &Path) -> Result<(String, Interface), InterfaceFileError> {
    let err = |why: String| InterfaceFileError {
        path: path.to_path_buf(),
        why,
        line: None,
        unsupported: false,
    };
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| err("the file name is not a type name".into()))?
        .to_string();
    let kind = interface_kind(path).ok_or_else(|| {
        err(
            "not an interface file: a .msg, .srv or .action, or an .idl in a msg/, srv/ or \
             action/ folder"
                .into(),
        )
    })?;
    let text = std::fs::read_to_string(path).map_err(|e| err(format!("cannot be read: {e}")))?;
    let interface = if path.extension().is_some_and(|e| e == "idl") {
        let file = parse_idl_file(&text).map_err(|e| InterfaceFileError {
            line: Some(e.line),
            ..err(e.to_string())
        })?;
        match kind {
            "msg" => lower_message(&file, &name).map(Interface::Message),
            "srv" => lower_service(&file, &name).map(Interface::Service),
            _ => lower_action(&file, &name).map(Interface::Action),
        }
        .map_err(|e| InterfaceFileError {
            unsupported: matches!(e, crate::idl::LowerError::Unsupported { .. }),
            ..err(e.to_string())
        })?
    } else {
        match kind {
            "msg" => parse_message(&text).map(Interface::Message),
            "srv" => parse_service(&text).map(Interface::Service),
            _ => parse_action(&text).map(Interface::Action),
        }
        .map_err(|e| InterfaceFileError {
            line: e.position().map(|(line, _)| line),
            ..err(e.to_string())
        })?
    };
    Ok((name, interface))
}

fn expect<T>(
    path: &Path,
    wanted: &str,
    pick: impl FnOnce(Interface) -> Option<T>,
) -> Result<T, InterfaceFileError> {
    let (_, interface) = load_interface_file(path)?;
    pick(interface).ok_or_else(|| InterfaceFileError {
        path: path.to_path_buf(),
        why: format!("is not a {wanted}"),
        line: None,
        unsupported: false,
    })
}

/// [`load_interface_file`] for a file the caller knows is a message.
pub fn load_message_file(path: &Path) -> Result<Message, InterfaceFileError> {
    expect(path, "message", |i| match i {
        Interface::Message(m) => Some(m),
        _ => None,
    })
}

/// [`load_interface_file`] for a file the caller knows is a service.
pub fn load_service_file(path: &Path) -> Result<Service, InterfaceFileError> {
    expect(path, "service", |i| match i {
        Interface::Service(s) => Some(s),
        _ => None,
    })
}

/// [`load_interface_file`] for a file the caller knows is an action.
pub fn load_action_file(path: &Path) -> Result<Action, InterfaceFileError> {
    expect(path, "action", |i| match i {
        Interface::Action(a) => Some(a),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idl_files_kind_is_its_folder() {
        assert_eq!(interface_kind(Path::new("p/msg/A.idl")), Some("msg"));
        assert_eq!(interface_kind(Path::new("p/srv/A.idl")), Some("srv"));
        assert_eq!(interface_kind(Path::new("p/action/A.idl")), Some("action"));
        assert_eq!(interface_kind(Path::new("p/other/A.idl")), None);
        assert_eq!(interface_kind(Path::new("p/x/A.srv")), Some("srv"));
        assert_eq!(interface_kind(Path::new("p/msg/A.txt")), None);
    }
}
