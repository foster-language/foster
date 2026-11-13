//! Availability, reference assignment, branch evidence, and state joins.
use super::types::{merge_types, require_type};
use super::{Body, StoragePolicy};
use crate::codegen::{ir::Value, types::ExecutableType};
use crate::error::FosterError;
use crate::hir::VariantId;
use std::collections::{HashMap, HashSet};
// SSA numbering can include many block arguments. Share unchanged chunks between
// program points instead of cloning a dense type array for every instruction.
const BINDING_CHUNK: usize = 64;
const BINDING_PAGE: usize = 64;
type BindingChunk = std::sync::Arc<Vec<Option<ExecutableType>>>;

// Share the chunk index as well as its leaves. Large SSA graphs can have many
// block arguments: cloning a flat chunk index at every instruction is quadratic
// even when almost all type chunks are unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BindingChunks {
    pages: Vec<std::sync::Arc<Vec<BindingChunk>>>,
    len: usize,
}
impl BindingChunks {
    fn empty(len: usize, empty: &BindingChunk) -> Self {
        let mut pages = Vec::with_capacity(len.div_ceil(BINDING_PAGE));
        if len >= BINDING_PAGE {
            let page = std::sync::Arc::new(vec![empty.clone(); BINDING_PAGE]);
            pages.resize(len / BINDING_PAGE, page);
        }
        let remainder = len % BINDING_PAGE;
        if remainder != 0 {
            pages.push(std::sync::Arc::new(vec![empty.clone(); remainder]));
        }
        Self { pages, len }
    }
    fn len(&self) -> usize {
        self.len
    }
    fn iter(&self) -> impl Iterator<Item = &BindingChunk> {
        self.pages
            .iter()
            .flat_map(|page| page.iter())
            .take(self.len)
    }
}
impl std::ops::Index<usize> for BindingChunks {
    type Output = BindingChunk;
    fn index(&self, index: usize) -> &Self::Output {
        assert!(index < self.len);
        &self.pages[index / BINDING_PAGE][index % BINDING_PAGE]
    }
}
impl std::ops::IndexMut<usize> for BindingChunks {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        assert!(index < self.len);
        &mut std::sync::Arc::make_mut(&mut self.pages[index / BINDING_PAGE])[index % BINDING_PAGE]
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowBindings {
    chunks: BindingChunks,
    empty: std::sync::Arc<Vec<Option<ExecutableType>>>,
    len: usize,
}
impl FlowBindings {
    pub fn empty(len: usize) -> Self {
        let empty = std::sync::Arc::new(vec![None; BINDING_CHUNK]);
        Self {
            chunks: BindingChunks::empty(len.div_ceil(BINDING_CHUNK), &empty),
            empty,
            len,
        }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn present(&self) -> impl Iterator<Item = (usize, &ExecutableType)> {
        self.chunks
            .iter()
            .enumerate()
            .filter(|(_, chunk)| !std::sync::Arc::ptr_eq(chunk, &self.empty))
            .flat_map(|(chunk, values)| {
                values.iter().enumerate().filter_map(move |(offset, ty)| {
                    ty.as_ref().map(|ty| (chunk * BINDING_CHUNK + offset, ty))
                })
            })
    }
    pub fn iter(&self) -> FlowBindingsIter<'_> {
        FlowBindingsIter {
            bindings: self,
            index: 0,
        }
    }
}
impl From<Vec<Option<ExecutableType>>> for FlowBindings {
    fn from(values: Vec<Option<ExecutableType>>) -> Self {
        let mut bindings = Self::empty(values.len());
        for (index, value) in values.into_iter().enumerate() {
            if value.is_some() {
                bindings[index] = value;
            }
        }
        bindings
    }
}
impl std::ops::Index<usize> for FlowBindings {
    type Output = Option<ExecutableType>;
    fn index(&self, index: usize) -> &Self::Output {
        assert!(index < self.len);
        &self.chunks[index / BINDING_CHUNK][index % BINDING_CHUNK]
    }
}
impl std::ops::IndexMut<usize> for FlowBindings {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        assert!(index < self.len);
        &mut std::sync::Arc::make_mut(&mut self.chunks[index / BINDING_CHUNK])
            [index % BINDING_CHUNK]
    }
}
pub struct FlowBindingsIter<'a> {
    bindings: &'a FlowBindings,
    index: usize,
}
impl<'a> Iterator for FlowBindingsIter<'a> {
    type Item = &'a Option<ExecutableType>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.index == self.bindings.len {
            return None;
        }
        let index = self.index;
        self.index += 1;
        Some(&self.bindings[index])
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.bindings.len - self.index;
        (remaining, Some(remaining))
    }
}
impl ExactSizeIterator for FlowBindingsIter<'_> {}
impl<'a> IntoIterator for &'a FlowBindings {
    type Item = &'a Option<ExecutableType>;
    type IntoIter = FlowBindingsIter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowState {
    pub bindings: FlowBindings,
    pub(super) boolean_constants: HashMap<Value, bool>,
    pub(super) pending_pattern: Option<PendingPattern>,
    pub(super) excluded_variants: HashMap<Value, HashSet<VariantId>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PendingPattern {
    pub(super) conditions: Vec<Value>,
    pub(super) bindings: Vec<(Value, ExecutableType)>,
    pub(super) irrefutable: bool,
    pub(super) covered_variant: Option<(Vec<Value>, VariantId)>,
    pub(super) refined_subject: Option<(Vec<Value>, ExecutableType)>,
}

pub(super) fn bound_type(
    function: &Body,
    index: usize,
    state: &FlowState,
    register: Value,
) -> Result<ExecutableType, FosterError> {
    state.bindings[register.index()].clone().ok_or_else(|| {
        FosterError::runtime(format!(
            "bytecode function `{}` instruction {index} reads unavailable r{} in {:?}",
            function.name, register.0, function.instructions[index]
        ))
    })
}

pub(super) fn read_type(
    function: &Body,
    index: usize,
    state: &FlowState,
    register: Value,
) -> Result<ExecutableType, FosterError> {
    readable_type(
        function,
        index,
        bound_type(function, index, state, register)?,
    )
}

pub(super) fn readable_type(
    function: &Body,
    index: usize,
    ty: ExecutableType,
) -> Result<ExecutableType, FosterError> {
    match ty {
        ExecutableType::Reference(value) => Ok(*value),
        ExecutableType::Alternatives(members) => {
            let mut members = members.into_iter();
            let Some(first) = members.next() else {
                return Ok(ExecutableType::Unknown);
            };
            let mut result = readable_type(function, index, first)?;
            for member in members {
                result = merge_types(
                    function,
                    index,
                    &result,
                    &readable_type(function, index, member)?,
                )?;
            }
            Ok(result)
        }
        value => Ok(value),
    }
}

pub(super) fn take_type(
    function: &Body,
    index: usize,
    state: &mut FlowState,
    register: Value,
) -> Result<ExecutableType, FosterError> {
    if function.storage_policy == StoragePolicy::ImmutableValues {
        return bound_type(function, index, state, register);
    }
    state.boolean_constants.remove(&register);
    state.excluded_variants.remove(&register);
    state.bindings[register.index()].take().ok_or_else(|| {
        FosterError::runtime(format!(
            "bytecode function `{}` instruction {index} consumes unavailable r{} in {:?}",
            function.name, register.0, function.instructions[index]
        ))
    })
}

pub(super) fn assignment_binding<'a>(
    function: &Body,
    state: &'a FlowState,
    destination: Value,
) -> Option<&'a ExecutableType> {
    let previous = if function.storage_policy == StoragePolicy::ImmutableValues {
        *function.write_bindings.get(&destination)?
    } else {
        destination
    };
    state.bindings[previous.index()].as_ref()
}

pub(super) fn write_type(
    function: &Body,
    index: usize,
    state: &mut FlowState,
    register: Value,
    value: ExecutableType,
) -> Result<(), FosterError> {
    state.boolean_constants.remove(&register);
    state.excluded_variants.remove(&register);
    let previous = assignment_binding(function, state, register).cloned();
    if let Some(ExecutableType::Reference(target)) = previous {
        state.boolean_constants.clear();
        require_type(function, index, &value, &target, "reference assignment")?;
        state.bindings[register.index()] = Some(ExecutableType::Reference(target));
    } else {
        state.bindings[register.index()] = Some(value);
    }
    Ok(())
}

pub(super) fn merge_state(
    function: &Body,
    index: usize,
    current: &mut FlowState,
    incoming: &FlowState,
) -> Result<bool, FosterError> {
    let mut changed = false;
    for chunk in 0..current.bindings.chunks.len() {
        // None joined with any incoming state stays unavailable. Identical
        // shared chunks also need no element-by-element merge.
        if std::sync::Arc::ptr_eq(&current.bindings.chunks[chunk], &current.bindings.empty)
            || std::sync::Arc::ptr_eq(
                &current.bindings.chunks[chunk],
                &incoming.bindings.chunks[chunk],
            )
        {
            continue;
        }
        let start = chunk * BINDING_CHUNK;
        let end = (start + BINDING_CHUNK).min(current.bindings.len());
        for position in start..end {
            let left = &current.bindings[position];
            let right = &incoming.bindings[position];
            if left == right {
                continue;
            }
            let merged = match (left, right) {
                (Some(left_type), Some(right_type)) => {
                    // Value coloring can reuse one physical register for unrelated values on
                    // disjoint predecessors. An incompatible join becomes unavailable; any later
                    // read is then rejected by definite-initialization checking.
                    merge_types(function, index, left_type, right_type).ok()
                }
                _ => None,
            };
            if *left != merged {
                current.bindings[position] = merged;
                changed = true;
            }
        }
    }
    let pending = (current.pending_pattern == incoming.pending_pattern)
        .then(|| current.pending_pattern.clone())
        .flatten();
    if current.pending_pattern != pending {
        current.pending_pattern = pending;
        changed = true;
    }
    let keys = current
        .excluded_variants
        .keys()
        .copied()
        .collect::<Vec<_>>();
    for register in keys {
        let Some(incoming) = incoming.excluded_variants.get(&register) else {
            current.excluded_variants.remove(&register);
            changed = true;
            continue;
        };
        let (before, after) = {
            let excluded = current.excluded_variants.get_mut(&register).unwrap();
            let before = excluded.len();
            excluded.retain(|variant| incoming.contains(variant));
            (before, excluded.len())
        };
        if after == 0 {
            current.excluded_variants.remove(&register);
        }
        if after != before {
            changed = true;
        }
    }
    let before = current.boolean_constants.len();
    current
        .boolean_constants
        .retain(|value, literal| incoming.boolean_constants.get(value) == Some(literal));
    changed |= before != current.boolean_constants.len();
    Ok(changed)
}

#[cfg(test)]
mod binding_tests {
    use super::*;
    #[test]
    fn flow_snapshots_share_index_pages_and_isolate_boundary_writes() {
        let boundary = BINDING_CHUNK * BINDING_PAGE;
        let mut original = FlowBindings::empty(boundary * 3 + 1);
        original[0] = Some(ExecutableType::Integer);
        original[boundary] = Some(ExecutableType::Bool);
        let mut branch = original.clone();
        assert!(std::sync::Arc::ptr_eq(
            &original.chunks.pages[0],
            &branch.chunks.pages[0]
        ));
        branch[boundary] = None;
        branch[boundary * 3] = Some(ExecutableType::Byte);
        assert_eq!(original[boundary], Some(ExecutableType::Bool));
        assert_eq!(original[boundary * 3], None);
        assert!(std::sync::Arc::ptr_eq(
            &original.chunks.pages[0],
            &branch.chunks.pages[0]
        ));
        assert!(!std::sync::Arc::ptr_eq(
            &original.chunks.pages[1],
            &branch.chunks.pages[1]
        ));
        assert_eq!(
            branch.present().map(|(index, _)| index).collect::<Vec<_>>(),
            vec![0, boundary * 3]
        );
        assert_eq!(branch.iter().count(), boundary * 3 + 1);
        assert!(FlowBindings::empty(0).present().next().is_none());
    }
    #[test]
    fn flow_snapshots_isolate_writes_across_chunk_boundaries() {
        let mut original = FlowBindings::empty(BINDING_CHUNK * 3 + 1);
        original[0] = Some(ExecutableType::Integer);
        original[BINDING_CHUNK] = Some(ExecutableType::Bool);
        let mut branch = original.clone();
        branch[BINDING_CHUNK] = None;
        branch[BINDING_CHUNK * 3] = Some(ExecutableType::Byte);
        assert_eq!(original[BINDING_CHUNK], Some(ExecutableType::Bool));
        assert_eq!(original[BINDING_CHUNK * 3], None);
        assert_eq!(branch[0], Some(ExecutableType::Integer));
        assert!(std::sync::Arc::ptr_eq(
            &original.chunks[0],
            &branch.chunks[0]
        ));
        assert!(!std::sync::Arc::ptr_eq(
            &original.chunks[1],
            &branch.chunks[1]
        ));
        assert_eq!(branch.iter().count(), BINDING_CHUNK * 3 + 1);
        assert_eq!(
            branch.present().map(|(index, _)| index).collect::<Vec<_>>(),
            vec![0, BINDING_CHUNK * 3]
        );
        let from_values: FlowBindings = vec![Some(ExecutableType::Integer), None].into();
        let mut padded = FlowBindings::empty(2);
        padded[0] = Some(ExecutableType::Integer);
        assert_eq!(from_values, padded);
    }
}
