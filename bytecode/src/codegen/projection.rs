//! Logical projection meanings shared by flow, SSA sealing, and backend specialization.
use super::{
    ir::{PortableInstruction as Op, Value},
    metadata::ProgramMetadata,
    types::ExecutableType as E,
};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Access {
    Read,
    Borrow,
    Write,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Selector {
    Field(String),
    Index(Value),
}

/// SSA identities keep this key stable when native specialization prunes CFG blocks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProjectionKey {
    pub base: Value,
    pub selector: Selector,
    pub access: Access,
    pub value: Value,
}

impl ProjectionKey {
    pub fn of(op: &Op) -> Option<Self> {
        let (base, selector, access, value) = match op {
            Op::LoadField {
                destination,
                object,
                field,
                by_reference,
            } => (
                *object,
                Selector::Field(field.clone()),
                if *by_reference {
                    Access::Borrow
                } else {
                    Access::Read
                },
                *destination,
            ),
            Op::MakeFieldReference {
                destination,
                object,
                field,
                ..
            } => (
                *object,
                Selector::Field(field.clone()),
                Access::Borrow,
                *destination,
            ),
            Op::StoreField {
                object,
                field,
                source,
            } => (
                *object,
                Selector::Field(field.clone()),
                Access::Write,
                *source,
            ),
            Op::Index {
                destination,
                object,
                index,
            } => (*object, Selector::Index(*index), Access::Read, *destination),
            Op::MakeReference {
                destination,
                object,
                index,
                ..
            } => (
                *object,
                Selector::Index(*index),
                Access::Borrow,
                *destination,
            ),
            Op::StoreIndex {
                object,
                index,
                source,
            } => (*object, Selector::Index(*index), Access::Write, *source),
            _ => return None,
        };
        Some(Self {
            base,
            selector,
            access,
            value,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Property {
    Empty,
    Length,
    Head,
    Rest,
    Capacity,
    ByteInteger,
    CodePointWhitespace,
    CodePointString,
    StringBytes,
    StringWhitespace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elements {
    List,
    Bytes,
    ByteBuffer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Meaning {
    StoredField,
    Property(Property),
    Elements(Elements),
    /// A checked generic/erased receiver. Specialization uses logical substitutions,
    /// while portable execution selects its runtime descriptor.
    Dynamic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionType {
    pub meaning: Meaning,
    pub item: E,
}

pub fn field(metadata: &ProgramMetadata, receiver: &E, name: &str) -> Option<ProjectionType> {
    use Property as P;
    let property = |p, item| {
        Some(ProjectionType {
            meaning: Meaning::Property(p),
            item,
        })
    };
    match receiver {
        E::Reference(value) => field(metadata, value, name),
        E::Record { record, arguments } => {
            // A real stored field takes precedence over any builtin property spelling.
            if let Some(record) = metadata.records.get(record)
                && let Some(slot) = record.fields().iter().find(|slot| slot.name == name)
            {
                let substitutions = record
                    .parameters
                    .iter()
                    .cloned()
                    .zip(arguments.iter().cloned())
                    .collect::<HashMap<_, _>>();
                return Some(ProjectionType {
                    meaning: Meaning::StoredField,
                    item: slot.ty.substitute(&substitutions),
                });
            }
            if Some(*record) == metadata.string_record {
                match name {
                    "empty?" => property(P::Empty, E::Bool),
                    "length" => property(P::Length, E::Integer),
                    "head" | "rest" => property(
                        if name == "head" { P::Head } else { P::Rest },
                        receiver.clone(),
                    ),
                    "bytes" => property(P::StringBytes, E::Bytes),
                    "whitespace?" => property(P::StringWhitespace, E::Bool),
                    _ => None,
                }
            } else {
                None
            }
        }
        E::List(item) => match name {
            "empty?" => property(P::Empty, E::Bool),
            "length" => property(P::Length, E::Integer),
            "head" => property(P::Head, (**item).clone()),
            "rest" => property(P::Rest, receiver.clone()),
            _ => None,
        },
        E::Bytes | E::ByteBuffer => match name {
            "empty?" => property(P::Empty, E::Bool),
            "length" => property(P::Length, E::Integer),
            "capacity" if matches!(receiver, E::ByteBuffer) => property(P::Capacity, E::Integer),
            "head" if matches!(receiver, E::Bytes) => property(P::Head, E::Byte),
            "rest" if matches!(receiver, E::Bytes) => property(P::Rest, receiver.clone()),
            _ => None,
        },
        E::Byte if name == "int" => property(P::ByteInteger, E::Integer),
        E::CodePoint if name == "whitespace?" => property(P::CodePointWhitespace, E::Bool),
        E::CodePoint if name == "string" => property(
            P::CodePointString,
            metadata
                .string_record
                .map(|record| E::Record {
                    record,
                    arguments: vec![],
                })
                .unwrap_or(E::Unknown),
        ),
        E::Erased => Some(ProjectionType {
            meaning: Meaning::Dynamic,
            item: E::Erased,
        }),
        E::Unknown | E::Generic(_) => Some(ProjectionType {
            meaning: Meaning::Dynamic,
            item: E::Unknown,
        }),
        E::Alternatives(members) => combine(
            members
                .iter()
                .map(|receiver| field(metadata, receiver, name)),
        ),
        _ => None,
    }
}

pub fn index(metadata: &ProgramMetadata, receiver: &E) -> Option<ProjectionType> {
    let (kind, item) = match receiver {
        E::Reference(value) => return index(metadata, value),
        E::List(item) => (Elements::List, (**item).clone()),
        E::Bytes => (Elements::Bytes, E::Byte),
        E::ByteBuffer => (Elements::ByteBuffer, E::Byte),
        E::Record { record, .. } if Some(*record) == metadata.byte_buffer_record => {
            (Elements::ByteBuffer, E::Byte)
        }
        E::Erased => {
            return Some(ProjectionType {
                meaning: Meaning::Dynamic,
                item: E::Erased,
            });
        }
        E::Unknown | E::Generic(_) => {
            return Some(ProjectionType {
                meaning: Meaning::Dynamic,
                item: E::Unknown,
            });
        }
        E::Alternatives(members) => {
            return combine(members.iter().map(|receiver| index(metadata, receiver)));
        }
        _ => return None,
    };
    Some(ProjectionType {
        meaning: Meaning::Elements(kind),
        item,
    })
}

fn combine(values: impl Iterator<Item = Option<ProjectionType>>) -> Option<ProjectionType> {
    let values = values.collect::<Option<Vec<_>>>()?;
    let first = values.first()?;
    let meaning = if values.iter().all(|value| value.meaning == first.meaning) {
        first.meaning.clone()
    } else {
        Meaning::Dynamic
    };
    Some(ProjectionType {
        meaning,
        item: E::alternatives(values.into_iter().map(|value| value.item).collect()),
    })
}

pub fn resolve(
    metadata: &ProgramMetadata,
    receiver: &E,
    selector: &Selector,
    access: Access,
) -> Result<ProjectionType, String> {
    let projection = match selector {
        Selector::Field(name) => field(metadata, receiver, name),
        Selector::Index(_) => index(metadata, receiver),
    }
    .ok_or_else(|| format!("invalid projection {selector:?} on {receiver:?}"))?;
    if access != Access::Read && matches!(projection.meaning, Meaning::Property(_)) {
        return Err("computed properties cannot be stored through or borrowed as fields".into());
    }
    Ok(projection)
}
