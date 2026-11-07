//! Ownership retained at a modeled failure, before a result has been produced.
use super::*;
use std::ops::{Deref, DerefMut};

#[derive(Default)]
pub(super) struct FailureCleanup {
    pub values: HashMap<(usize, usize), Vec<ir::Value>>,
}

/// Keep the active instruction's cleanup with the builder so failures inside nested
/// lowering helpers use the same ownership boundary as direct calls and assertions.
#[derive(Clone, Copy)]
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
    /// Provisional borrowed execution-context handle, initially defined in entry.
    /// Finalization removes it or chooses a dominating acquisition block.
    pub failure_state: Option<ClifValue>,
    pub failure_reads: Vec<cranelift_codegen::ir::Inst>,
    pub failure_polls: Vec<cranelift_codegen::ir::Inst>,
    pub uncached_failure: Option<cranelift_codegen::ir::FuncRef>,
    pub uncached_poll: Option<cranelift_codegen::ir::FuncRef>,
}

impl<'a> NativeBuilder<'a> {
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
            failure_reads: Vec::new(),
            failure_polls: Vec::new(),
            uncached_failure: None,
            uncached_poll: None,
        }
    }

    pub fn finalize(self, config: cranelift_codegen::isa::TargetFrontendConfig) {
        if let Some(state) = self.failure_state {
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
        self.inner.finalize(config);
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
