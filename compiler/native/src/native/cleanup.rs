//! Ownership retained at a modeled failure, before a result has been produced.
use super::*;
use std::ops::{Deref, DerefMut};

#[derive(Default)]
pub(super) struct FailureCleanup {
    pub values: HashMap<(usize, usize), Vec<ir::Value>>,
}

/// Keep the active instruction's cleanup with the builder so failures inside nested
/// lowering helpers use the same ownership boundary as direct calls and assertions.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum CleanupSource {
    Value(ClifValue),
    Home(StackSlot),
}

/// Translate a verified resource release without deciding whether it is owned.
pub(super) fn temporary_release(
    module: &mut PhysicalModule,
    value: ClifValue,
    kind: ResourceKind,
    objects: ObjectRuntime<'_>,
) -> Result<(CleanupSource, FuncId), FosterError> {
    let release = match kind {
        ResourceKind::UniqueBuffer(layout) => objects.destructors[&layout],
        ResourceKind::HostResponse => {
            let signature = signature(
                module,
                &ir::Signature {
                    parameters: vec![NativeType::Opaque],
                    result: NativeType::Unit,
                },
            );
            module
                .declare_function(abi::HOST_RELEASE, Linkage::Import, &signature)
                .map_err(|error| {
                    native_error(format!("cannot declare host response release: {error}"))
                })?
        }
        ResourceKind::Managed(_) => {
            return Err(native_error(
                "managed pattern owner used as a helper temporary",
            ));
        }
    };
    Ok((CleanupSource::Value(value), release))
}

pub(super) struct NativeBuilder<'a> {
    inner: cranelift_frontend::FunctionBuilder<'a>,
    cleanup: Vec<(CleanupSource, FuncId)>,
    /// Borrowed execution context: an incoming body parameter or a provisional
    /// entry acquisition. Only unshared acquisitions undergo cache selection.
    pub failure_state: Option<ClifValue>,
    /// Borrowed incoming argument, or an acquired handle forwarded to a callee.
    /// Such a handle cannot be removed by local status/poll cache selection.
    pub context_is_shared: bool,
    pub failure_reads: Vec<cranelift_codegen::ir::Inst>,
    pub failure_polls: Vec<cranelift_codegen::ir::Inst>,
    pub uncached_failure: Option<cranelift_codegen::ir::FuncRef>,
    pub uncached_poll: Option<cranelift_codegen::ir::FuncRef>,
    failure_returns: HashMap<Vec<(CleanupSource, FuncId)>, ClifBlock>,
    pub result_destination: Option<(ir::Value, ClifValue)>,
    pub inline_destinations: HashMap<ir::Value, ClifValue>,
    pub allocation_region: Option<ClifValue>,
    pub region_layouts: HashSet<LayoutId>,
    pub check_facts: super::check_elimination::FailureFacts,
    pub reference_facts: super::reference_cache::Facts,
    pub promoted_records: HashSet<ClifValue>,
    pub promote_constructor: bool,
    pub loop_headers: HashMap<ClifValue, (ClifValue, ClifValue)>,
    pub memory_effects: super::memory_effects::Facts,
}

impl<'a> NativeBuilder<'a> {
    /// Reuse only identical ordered physical actions. SSA sources keep exact
    /// value identity; homes are reloaded at the taken edge after any mutation.
    pub fn failure_return(&self, cleanup: &[(CleanupSource, FuncId)]) -> Option<ClifBlock> {
        self.failure_returns.get(cleanup).copied()
    }

    pub fn remember_failure_return(
        &mut self,
        cleanup: Vec<(CleanupSource, FuncId)>,
        block: ClifBlock,
    ) {
        self.failure_returns.insert(cleanup, block);
    }

    /// Bind an already verified instruction failure path to physical operands.
    /// Nested lowering never adds or removes owners from this path.
    pub fn set_cleanup(&mut self, cleanup: Vec<(CleanupSource, FuncId)>) {
        self.cleanup = cleanup;
    }

    pub fn cleanup(&self) -> &[(CleanupSource, FuncId)] {
        &self.cleanup
    }
    pub fn new(
        function: &'a mut cranelift_codegen::ir::Function,
        context: &'a mut FunctionBuilderContext,
    ) -> Self {
        Self {
            inner: cranelift_frontend::FunctionBuilder::new(function, context),
            cleanup: Vec::new(),
            failure_state: None,
            context_is_shared: false,
            failure_reads: Vec::new(),
            failure_polls: Vec::new(),
            uncached_failure: None,
            uncached_poll: None,
            failure_returns: HashMap::new(),
            result_destination: None,
            inline_destinations: HashMap::new(),
            allocation_region: None,
            region_layouts: HashSet::new(),
            check_facts: Default::default(),
            reference_facts: Default::default(),
            promoted_records: Default::default(),
            promote_constructor: false,
            loop_headers: Default::default(),
            memory_effects: Default::default(),
        }
    }

    pub fn finish(mut self, module: &mut PhysicalModule, id: FuncId) {
        self.reference_facts.disable_merges = module.disable_poll_registers;
        if self.context_is_shared {
            self.memory_effects.shared_state = self.failure_state;
        }
        let facts = self.finalize(module.target_config());
        assert!(module.analysis_facts.insert(id, facts).is_none());
    }

    pub fn finalize(
        mut self,
        config: cranelift_codegen::isa::TargetFrontendConfig,
    ) -> super::function_summaries::Facts {
        if let Some(state) = self.failure_state.filter(|_| !self.context_is_shared) {
            let cranelift_codegen::ir::ValueDef::Result(acquire, _) =
                self.inner.func.dfg.value_def(state)
            else {
                unreachable!("failure state is acquired by a call")
            };
            super::failure_cache::select(
                self.inner.func,
                acquire,
                &self.failure_reads,
                self.uncached_failure.expect("uncached status import"),
                &self.failure_polls,
                self.uncached_poll,
            );
        }
        super::reference_cache::run(
            self.inner.func,
            &mut self.reference_facts,
            &self.memory_effects,
        );
        super::check_elimination::failures(
            self.inner.func,
            &self.check_facts,
            &self.memory_effects,
        );
        self.inner.finalize(config);
        super::function_summaries::Facts {
            references: self.reference_facts,
            checks: self.check_facts,
            memory: self.memory_effects,
        }
    }
}

impl<'a> Deref for NativeBuilder<'a> {
    type Target = cranelift_frontend::FunctionBuilder<'a>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for NativeBuilder<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}
