//! Logical cleanup obligations, independent of source contracts and physical layouts.
use super::{metadata::ProgramMetadata, types::ExecutableType};
use crate::{
    hir::FunctionId,
    types::{DEINIT_SLOT, NominalTypeId},
};

/// Every owned value has a plan. `Original` is a caller/descriptor supplied plan,
/// never evidence that a contract view has trivial cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CleanupPlan {
    Trivial,
    Contents,
    Complete(FunctionId),
    Original,
}

impl CleanupPlan {
    pub fn callback(self) -> Option<FunctionId> {
        match self {
            Self::Complete(function) => Some(function),
            _ => None,
        }
    }

    pub fn requires_complete_item(self) -> bool {
        matches!(self, Self::Complete(_))
    }
}

impl ProgramMetadata {
    /// An allocation's actual descriptor supplies this plan, not its access contract.
    pub fn cleanup_plan(&self, item: NominalTypeId) -> CleanupPlan {
        self.dispatch
            .get(&(item, DEINIT_SLOT))
            .copied()
            .map_or(CleanupPlan::Contents, CleanupPlan::Complete)
    }
}

/// Only scalars and borrowed handles prove trivial ownership cleanup from their
/// logical type alone. Records, generics and erased views retain their original plan.
pub fn value_plan(ty: &ExecutableType) -> CleanupPlan {
    use ExecutableType as E;
    match ty {
        E::Never
        | E::Unit
        | E::Bool
        | E::Integer
        | E::Float
        | E::CodePoint
        | E::Byte
        | E::Reference(_) => CleanupPlan::Trivial,
        _ => CleanupPlan::Original,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contracts_and_generics_do_not_prove_trivial_cleanup() {
        for ty in [
            ExecutableType::Erased,
            ExecutableType::Unknown,
            ExecutableType::Generic("T".into()),
        ] {
            assert_eq!(value_plan(&ty), CleanupPlan::Original);
        }
        assert_eq!(value_plan(&ExecutableType::Integer), CleanupPlan::Trivial);
        assert_eq!(
            value_plan(&ExecutableType::Reference(Box::new(ExecutableType::Erased))),
            CleanupPlan::Trivial
        );
    }
}
