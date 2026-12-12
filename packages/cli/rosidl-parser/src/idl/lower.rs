//! Lower a parsed `.idl` file to the `.msg` AST ([`crate::ast`]).
//!
//! Code generation reads one shape, the one the `.msg` / `.srv` / `.action`
//! parser produces. A package whose interfaces exist only as `.idl` reaches the
//! same generators through this module, so an `.idl` type and the `.msg` type
//! rosidl would derive it from generate the same code.
//!
//! What the lowering undoes is what `rosidl_adapter` does when it turns a `.msg`
//! into `.idl`:
//!
//! - type names: `boolean` is `bool`, `octet` is `byte`, `float` / `double`
//!   are `float32` / `float64`, the IDL integer spellings are the fixed-width
//!   ones. (A `.msg` `char` arrives as IDL `uint8`; nothing in the `.idl` says
//!   it was a `char`, and the two are the same on the wire.)
//! - defaults: `@default (value=...)` on the member. A scalar default is an IDL
//!   literal; an array default is a STRING holding a Python tuple literal,
//!   `"(False, True)"`, `"('a', 'b')"`, which is parsed here.
//! - constants: the module `<Name>_Constants` beside the struct.
//! - the placeholder: an empty `.msg` becomes a struct with the single member
//!   `structure_needs_at_least_one_member`, which is dropped again.
//! - services and actions: `<Name>_Request` / `<Name>_Response`, and
//!   `<Name>_Goal` / `<Name>_Result` / `<Name>_Feedback`.
//!
//! What has no `.msg` spelling is refused by name: a multi-dimensional array,
//! `char`, `wchar`, `long double`. (IDL `char` is not the `.msg` `char`: ROS
//! hashes it as a type of its own.)

use std::fmt;

use super::{
    ast::{AnnotationValue, ConstantValue as IdlValue, IdlFile, IdlStruct, StructMember},
    types::{IdlPrimitiveType, IdlType},
};
use crate::ast::{
    Action, ActionSpec, Constant, ConstantValue, Field, FieldType, Message, PrimitiveType, Service,
};

/// The member rosidl gives an otherwise empty struct.
const PLACEHOLDER_MEMBER: &str = "structure_needs_at_least_one_member";

/// Why an `.idl` type cannot be lowered to the `.msg` AST.
#[derive(Debug, Clone, PartialEq)]
pub enum LowerError {
    /// The file declares no struct of this name.
    MissingStruct(String),
    /// A member's type has no `.msg` spelling.
    Unsupported { member: String, what: String },
    /// A `@default` value does not read as a value of the member's type.
    BadDefault { member: String, why: String },
}

impl fmt::Display for LowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LowerError::MissingStruct(name) => write!(f, "the file declares no struct `{name}`"),
            LowerError::Unsupported { member, what } => {
                write!(f, "member `{member}`: {what} has no .msg equivalent")
            }
            LowerError::BadDefault { member, why } => {
                write!(f, "member `{member}`: its @default {why}")
            }
        }
    }
}

impl std::error::Error for LowerError {}

/// The message `name` (the file stem) of a `msg/` `.idl` file.
pub fn lower_message(file: &IdlFile, name: &str) -> Result<Message, LowerError> {
    lower_struct(file, name)
}

/// The service `name` of a `srv/` `.idl` file.
pub fn lower_service(file: &IdlFile, name: &str) -> Result<Service, LowerError> {
    Ok(Service {
        request: lower_struct(file, &format!("{name}_Request"))?,
        response: lower_struct(file, &format!("{name}_Response"))?,
    })
}

/// The action `name` of an `action/` `.idl` file.
pub fn lower_action(file: &IdlFile, name: &str) -> Result<Action, LowerError> {
    Ok(Action {
        spec: ActionSpec {
            goal: lower_struct(file, &format!("{name}_Goal"))?,
            result: lower_struct(file, &format!("{name}_Result"))?,
            feedback: lower_struct(file, &format!("{name}_Feedback"))?,
        },
    })
}

fn lower_struct(file: &IdlFile, name: &str) -> Result<Message, LowerError> {
    let def: &IdlStruct = file
        .find_struct(name)
        .ok_or_else(|| LowerError::MissingStruct(name.to_string()))?;
    let placeholder_only = def.members.len() == 1 && def.members[0].name == PLACEHOLDER_MEMBER;
    let fields = if placeholder_only {
        Vec::new()
    } else {
        def.members
            .iter()
            .map(lower_member)
            .collect::<Result<_, _>>()?
    };
    let constants = match file.find_constant_module(&format!("{name}_Constants")) {
        Some(module) => module
            .constants
            .iter()
            .map(|c| {
                let constant_type = lower_type(&c.const_type, &c.name)?;
                Ok(Constant {
                    constant_type,
                    name: c.name.clone(),
                    value: lower_constant_value(&c.value),
                })
            })
            .collect::<Result<_, LowerError>>()?,
        None => Vec::new(),
    };
    Ok(Message { fields, constants })
}

fn lower_member(member: &StructMember) -> Result<Field, LowerError> {
    let field_type = lower_type(&member.member_type, &member.name)?;
    let default_value = member
        .annotations
        .iter()
        .find(|a| a.is_named("default"))
        .and_then(|a| a.get_param("value"))
        .map(|v| lower_default(&field_type, v, &member.name))
        .transpose()?;
    Ok(Field {
        field_type,
        name: member.name.clone(),
        default_value,
    })
}

fn lower_type(ty: &IdlType, member: &str) -> Result<FieldType, LowerError> {
    let unsupported = |what: &str| LowerError::Unsupported {
        member: member.to_string(),
        what: what.to_string(),
    };
    Ok(match ty {
        IdlType::Primitive(p) => FieldType::Primitive(
            lower_primitive(p).ok_or_else(|| unsupported(&format!("the IDL type `{p}`")))?,
        ),
        IdlType::String(None) => FieldType::String,
        IdlType::String(Some(n)) => FieldType::BoundedString(*n),
        IdlType::WString(None) => FieldType::WString,
        IdlType::WString(Some(n)) => FieldType::BoundedWString(*n),
        IdlType::Sequence(element, None) => FieldType::Sequence {
            element_type: Box::new(lower_type(element, member)?),
        },
        IdlType::Sequence(element, Some(n)) => FieldType::BoundedSequence {
            element_type: Box::new(lower_type(element, member)?),
            max_size: *n,
        },
        IdlType::Array(element, dims) => match dims.as_slice() {
            [size] => FieldType::Array {
                element_type: Box::new(lower_type(element, member)?),
                size: *size,
            },
            _ => return Err(unsupported("a multi-dimensional array")),
        },
        IdlType::UserDefined(name) => FieldType::NamespacedType {
            package: None,
            name: name.clone(),
        },
        // `pkg::msg::Name` (or `pkg::Name`): the package is the first segment
        // and the type the last, as a `.msg` writes `pkg/Name`.
        IdlType::Scoped(parts) => match parts.as_slice() {
            [] => return Err(unsupported("an empty scoped name")),
            [name] => FieldType::NamespacedType {
                package: None,
                name: name.clone(),
            },
            [package, .., name] => FieldType::NamespacedType {
                package: Some(package.clone()),
                name: name.clone(),
            },
        },
    })
}

fn lower_primitive(p: &IdlPrimitiveType) -> Option<PrimitiveType> {
    use IdlPrimitiveType as I;
    Some(match p {
        I::Boolean => PrimitiveType::Bool,
        I::Octet => PrimitiveType::Byte,
        I::Int8 => PrimitiveType::Int8,
        I::Uint8 => PrimitiveType::UInt8,
        I::Short | I::Int16 => PrimitiveType::Int16,
        I::UnsignedShort | I::Uint16 => PrimitiveType::UInt16,
        I::Long | I::Int32 => PrimitiveType::Int32,
        I::UnsignedLong | I::Uint32 => PrimitiveType::UInt32,
        I::LongLong | I::Int64 => PrimitiveType::Int64,
        I::UnsignedLongLong | I::Uint64 => PrimitiveType::UInt64,
        I::Float => PrimitiveType::Float32,
        I::Double => PrimitiveType::Float64,
        // IDL `char` is its own type to ROS (type id 13 in a type
        // description); a `.msg` `char` is `uint8` (rosidl writes it as IDL
        // `uint8`), so nothing in the `.msg` AST hashes as IDL `char` does.
        I::Char | I::Wchar | I::LongDouble => return None,
    })
}

fn lower_constant_value(v: &IdlValue) -> ConstantValue {
    match v {
        IdlValue::Integer(i) => ConstantValue::Integer(*i),
        IdlValue::Float(f) => ConstantValue::Float(*f),
        IdlValue::Boolean(b) => ConstantValue::Bool(*b),
        IdlValue::String(s) | IdlValue::WString(s) => ConstantValue::String(s.clone()),
    }
}

fn is_collection(ty: &FieldType) -> bool {
    matches!(
        ty,
        FieldType::Array { .. } | FieldType::Sequence { .. } | FieldType::BoundedSequence { .. }
    )
}

fn lower_default(
    ty: &FieldType,
    value: &AnnotationValue,
    member: &str,
) -> Result<ConstantValue, LowerError> {
    let bad = |why: String| LowerError::BadDefault {
        member: member.to_string(),
        why,
    };
    if is_collection(ty) {
        let AnnotationValue::String(text) = value else {
            return Err(bad(format!(
                "for a sequence or array must be a tuple literal in a string, got {value:?}"
            )));
        };
        return parse_python_tuple(text)
            .map(ConstantValue::Array)
            .map_err(|why| bad(format!("`{text}` is not a tuple literal: {why}")));
    }
    Ok(match value {
        AnnotationValue::Integer(i) => ConstantValue::Integer(*i),
        AnnotationValue::Float(f) => ConstantValue::Float(*f),
        AnnotationValue::Boolean(b) => ConstantValue::Bool(*b),
        AnnotationValue::String(s) => ConstantValue::String(s.clone()),
        AnnotationValue::Identifier(id) => match id.as_str() {
            "TRUE" | "true" | "True" => ConstantValue::Bool(true),
            "FALSE" | "false" | "False" => ConstantValue::Bool(false),
            _ => return Err(bad(format!("`{id}` is not a value"))),
        },
    })
}

/// The Python tuple literal `rosidl_adapter` writes for an array default:
/// `(False, True)`, `(0, 1.5, -2)`, `('a', "b\"c")`, `()`. A one-element tuple
/// may carry a trailing comma.
fn parse_python_tuple(text: &str) -> Result<Vec<ConstantValue>, String> {
    let inner = text
        .trim()
        .strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
        .ok_or("it is not parenthesised")?;
    let mut out = Vec::new();
    let mut chars = inner.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let Some(&c) = chars.peek() else { break };
        if c == '\'' || c == '"' {
            chars.next();
            let mut s = String::new();
            loop {
                match chars.next() {
                    None => return Err("a string is not closed".into()),
                    Some('\\') => match chars.next() {
                        Some('n') => s.push('\n'),
                        Some('t') => s.push('\t'),
                        Some(other) => s.push(other),
                        None => return Err("a string ends in a backslash".into()),
                    },
                    Some(q) if q == c => break,
                    Some(other) => s.push(other),
                }
            }
            out.push(ConstantValue::String(s));
        } else {
            let mut token = String::new();
            while chars.peek().is_some_and(|&c| c != ',') {
                token.push(chars.next().unwrap());
            }
            let token = token.trim();
            out.push(match token {
                "True" => ConstantValue::Bool(true),
                "False" => ConstantValue::Bool(false),
                _ if token.contains(['.', 'e', 'E']) || token.contains("inf") => token
                    .parse::<f64>()
                    .map(ConstantValue::Float)
                    .map_err(|_| format!("`{token}` is not a number"))?,
                _ => match token.parse::<i64>() {
                    Ok(i) => ConstantValue::Integer(i),
                    Err(_) => token
                        .parse::<u64>()
                        .map(ConstantValue::UInteger)
                        .map_err(|_| format!("`{token}` is not a number"))?,
                },
            });
        }
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        match chars.next() {
            None => break,
            Some(',') => continue,
            Some(other) => return Err(format!("unexpected `{other}` after an element")),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tuple_literal_reads_every_element_kind() {
        assert_eq!(
            parse_python_tuple("(False, True, False)").unwrap(),
            vec![
                ConstantValue::Bool(false),
                ConstantValue::Bool(true),
                ConstantValue::Bool(false)
            ]
        );
        assert_eq!(
            parse_python_tuple("(1.125, 0.0, -1.125)").unwrap(),
            vec![
                ConstantValue::Float(1.125),
                ConstantValue::Float(0.0),
                ConstantValue::Float(-1.125)
            ]
        );
        assert_eq!(
            parse_python_tuple("(0, -128, 18446744073709551615)").unwrap(),
            vec![
                ConstantValue::Integer(0),
                ConstantValue::Integer(-128),
                ConstantValue::UInteger(u64::MAX)
            ]
        );
        assert_eq!(
            parse_python_tuple(r#"('', 'max value', "it's \"q\"")"#).unwrap(),
            vec![
                ConstantValue::String(String::new()),
                ConstantValue::String("max value".into()),
                ConstantValue::String("it's \"q\"".into())
            ]
        );
        assert_eq!(parse_python_tuple("()").unwrap(), vec![]);
        assert_eq!(
            parse_python_tuple("(7,)").unwrap(),
            vec![ConstantValue::Integer(7)]
        );
        assert!(parse_python_tuple("[1, 2]").is_err());
        assert!(parse_python_tuple("('open)").is_err());
    }
}
