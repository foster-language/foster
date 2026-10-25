use super::*;

/// An instruction-local owner. Its identity never depends on a backend value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ResourceId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Managed(LayoutId),
    /// A newly cloned buffer has exactly one reference and can be destroyed directly.
    UniqueBuffer(LayoutId),
    HostResponse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    pub kind: ResourceKind,
    /// Source binding ordinal for a pattern, absent for helper temporaries.
    pub binding: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnershipOperation {
    /// Adopt an owner produced by the enclosing operation (no retain).
    Acquire(ResourceId),
    /// Acquire a new reference from a borrowed projection.
    Retain(ResourceId),
    Borrow(ResourceId),
    Release(ResourceId),
    Transfer(ResourceId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnershipTerminator {
    Jump(usize),
    Branch { success: usize, failure: usize },
    Return,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnershipBlock {
    pub operations: Vec<OwnershipOperation>,
    pub terminator: OwnershipTerminator,
}

/// Explicit success and failure paths for an owner created inside a native instruction.
/// The containing SSA instruction supplies the branch condition and resource value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnershipRegion {
    pub resources: Vec<Resource>,
    pub blocks: Vec<OwnershipBlock>,
}

impl OwnershipRegion {
    pub(super) fn reference_store(layout: LayoutId) -> Self {
        use OwnershipOperation::*;
        let owner = ResourceId(0);
        Self {
            resources: vec![Resource {
                kind: ResourceKind::Managed(layout),
                binding: None,
            }],
            blocks: vec![
                OwnershipBlock {
                    operations: vec![Retain(owner), Borrow(owner), Transfer(owner)],
                    terminator: OwnershipTerminator::Branch {
                        success: 1,
                        failure: 2,
                    },
                },
                OwnershipBlock {
                    operations: vec![],
                    terminator: OwnershipTerminator::Return,
                },
                OwnershipBlock {
                    operations: vec![],
                    terminator: OwnershipTerminator::Fail,
                },
            ],
        }
    }

    pub(super) fn buffer_append(layout: LayoutId) -> Self {
        Self::single(ResourceKind::UniqueBuffer(layout), true, true)
    }

    pub(super) fn host_response(builtin: crate::intrinsics::Builtin) -> Self {
        use crate::intrinsics::Builtin::*;
        let can_fail = matches!(
            builtin,
            IoExists
                | IoIsFile
                | IoIsDirectory
                | IoJoin
                | IoParent
                | IoFileName
                | IoExtension
                | TimeMonotonicNow
                | TimeWallNow
        );
        Self::single(ResourceKind::HostResponse, false, can_fail)
    }

    fn single(kind: ResourceKind, transfer: bool, can_fail: bool) -> Self {
        use OwnershipOperation::*;
        let owner = ResourceId(0);
        Self {
            resources: vec![Resource {
                kind,
                binding: None,
            }],
            blocks: vec![
                OwnershipBlock {
                    operations: vec![Acquire(owner), Borrow(owner)],
                    terminator: OwnershipTerminator::Branch {
                        success: 1,
                        failure: 2,
                    },
                },
                OwnershipBlock {
                    operations: vec![if transfer {
                        Transfer(owner)
                    } else {
                        Release(owner)
                    }],
                    terminator: OwnershipTerminator::Return,
                },
                OwnershipBlock {
                    operations: vec![Release(owner)],
                    terminator: if can_fail {
                        OwnershipTerminator::Fail
                    } else {
                        OwnershipTerminator::Return
                    },
                },
            ],
        }
    }

    /// Verify linear ownership on every path, including joins and cycles.
    pub fn verify(&self) -> Result<(), String> {
        if self.blocks.is_empty() {
            return Err("empty ownership region".into());
        }
        let mut incoming = vec![None; self.blocks.len()];
        incoming[0] = Some(BTreeSet::new());
        let mut work = std::collections::VecDeque::from([0]);
        while let Some(index) = work.pop_front() {
            let mut owned = incoming[index].clone().unwrap();
            let block = &self.blocks[index];
            for op in &block.operations {
                use OwnershipOperation::*;
                let id = match *op {
                    Acquire(id) | Retain(id) | Borrow(id) | Release(id) | Transfer(id) => id,
                };
                if id.0 >= self.resources.len() {
                    return Err("unknown ownership resource".into());
                }
                match op {
                    Acquire(_) | Retain(_) if !owned.insert(id) => {
                        return Err("owner acquired twice".into());
                    }
                    Borrow(_) if !owned.contains(&id) => {
                        return Err("borrow of unavailable owner".into());
                    }
                    Release(_) | Transfer(_) if !owned.remove(&id) => {
                        return Err("owner released or transferred twice".into());
                    }
                    _ => {}
                }
            }
            let successors = match block.terminator {
                OwnershipTerminator::Jump(target) => vec![target],
                OwnershipTerminator::Branch { success, failure } => vec![success, failure],
                OwnershipTerminator::Return | OwnershipTerminator::Fail => {
                    if !owned.is_empty() {
                        return Err("ownership region exits with live owners".into());
                    }
                    Vec::new()
                }
            };
            for target in successors {
                let Some(state) = incoming.get_mut(target) else {
                    return Err("invalid ownership successor".into());
                };
                match state {
                    Some(previous) if previous != &owned => {
                        return Err("ownership differs at CFG join".into());
                    }
                    Some(_) => {}
                    None => {
                        *state = Some(owned.clone());
                        work.push_back(target);
                    }
                }
            }
        }
        if incoming.iter().any(Option::is_none) {
            return Err("unreachable ownership block".into());
        }
        Ok(())
    }

    pub(in crate::native) fn failure_kind(&self) -> Option<ResourceKind> {
        self.blocks
            .iter()
            .find(|block| block.terminator == OwnershipTerminator::Fail)
            .and_then(|block| {
                block
                    .operations
                    .iter()
                    .find_map(|operation| match operation {
                        OwnershipOperation::Release(id) => Some(self.resources[id.0].kind),
                        _ => None,
                    })
            })
    }

    pub(in crate::native) fn success_release(&self) -> Option<ResourceKind> {
        self.blocks
            .iter()
            .find(|block| block.terminator == OwnershipTerminator::Return)
            .and_then(|block| {
                block
                    .operations
                    .iter()
                    .find_map(|operation| match operation {
                        OwnershipOperation::Release(id) => Some(self.resources[id.0].kind),
                        _ => None,
                    })
            })
    }
}
