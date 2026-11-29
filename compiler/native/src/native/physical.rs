//! Expand specialized SSA into complete, verified physical native CFGs.
use super::*;

/// A complete target-level SSA function. Ownership actions are ordinary loads,
/// stores and calls; modeled failures are ordinary branches to cleanup blocks.
pub struct PhysicalFunction {
    pub(super) id: FuncId,
    pub(super) body: cranelift_codegen::ir::Function,
    pub(super) summary: FunctionSummary,
}

impl PhysicalFunction {
    pub fn summary(&self) -> FunctionSummary {
        self.summary
    }
    pub fn id(&self) -> FuncId {
        self.id
    }
    pub fn ir(&self) -> &cranelift_codegen::ir::Function {
        &self.body
    }
}

/// Verified physical native IR plus its declarations and read-only data.
/// This artifact owns everything needed for emission; it has no compiler,
/// ownership planner, source metadata or live-value bookkeeping.
pub struct PhysicalProgram {
    pub(super) module: cranelift_object::ObjectModule,
    pub(super) functions: Vec<PhysicalFunction>,
    pub(super) result: NativeType,
    pub(super) accepts_arguments: bool,
    pub(super) runtime_strings: Vec<String>,
    pub(super) releases_result: bool,
}

impl PhysicalProgram {
    pub fn functions(&self) -> &[PhysicalFunction] {
        &self.functions
    }

    pub fn emit_ir(&self) -> String {
        use std::fmt::Write;
        let mut output = String::from("foster-physical-native-ir 1\n\n");
        for function in &self.functions {
            writeln!(
                output,
                "; function {}\n{}",
                function.id.as_u32(),
                function.body.display()
            )
            .unwrap();
        }
        output
    }
}

/// Declarations and IR construction only. Deliberately does not implement
/// `Module`: helpers cannot accidentally compile while still planning ownership.
pub(super) struct PhysicalModule {
    pub(super) inner: cranelift_object::ObjectModule,
    pub(super) functions: Vec<PhysicalFunction>,
    pub(super) analysis_facts: HashMap<FuncId, super::function_summaries::Facts>,
    pub(super) destructor_functions: HashSet<FuncId>,
    pub(super) callable_cleanup: super::callable_cleanup::Provenance,
    pub(super) disable_poll_registers: bool,
    pub(super) prune_cfg: bool,
    planned: HashSet<FuncId>,
    numeric_tables: HashMap<Vec<u8>, DataId>,
}

impl std::ops::Deref for PhysicalModule {
    type Target = cranelift_object::ObjectModule;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl PhysicalModule {
    pub(super) fn new(builder: ObjectBuilder) -> Self {
        Self {
            inner: cranelift_object::ObjectModule::new(builder),
            functions: Vec::new(),
            planned: HashSet::new(),
            numeric_tables: HashMap::new(),
            analysis_facts: HashMap::new(),
            destructor_functions: HashSet::new(),
            callable_cleanup: Default::default(),
            disable_poll_registers: false,
            prune_cfg: true,
        }
    }

    pub(super) fn numeric_table(&mut self, bytes: Vec<u8>) -> Result<DataId, FosterError> {
        if let Some(&id) = self.numeric_tables.get(&bytes) {
            return Ok(id);
        }
        let id = self
            .inner
            .declare_anonymous_data(false, false)
            .map_err(|e| native_error(e.to_string()))?;
        let mut description = DataDescription::new();
        description.define(bytes.clone().into_boxed_slice());
        description.set_align(8);
        self.define_data(id, &description)
            .map_err(|e| native_error(e.to_string()))?;
        self.numeric_tables.insert(bytes, id);
        Ok(id)
    }

    pub(super) fn declare_function(
        &mut self,
        name: &str,
        linkage: Linkage,
        signature: &ClifSignature,
    ) -> cranelift_module::ModuleResult<FuncId> {
        self.inner.declare_function(name, linkage, signature)
    }
    pub(super) fn declare_func_in_func(
        &mut self,
        id: FuncId,
        function: &mut cranelift_codegen::ir::Function,
    ) -> cranelift_codegen::ir::FuncRef {
        self.inner.declare_func_in_func(id, function)
    }
    pub(super) fn declare_data(
        &mut self,
        name: &str,
        linkage: Linkage,
        writable: bool,
        tls: bool,
    ) -> cranelift_module::ModuleResult<DataId> {
        self.inner.declare_data(name, linkage, writable, tls)
    }
    pub(super) fn define_data(
        &mut self,
        id: DataId,
        data: &DataDescription,
    ) -> cranelift_module::ModuleResult<()> {
        self.inner.define_data(id, data)
    }

    pub(super) fn plan_function(
        &mut self,
        id: FuncId,
        context: &mut cranelift_codegen::Context,
    ) -> Result<(), FosterError> {
        super::quotient_products::run(&mut context.func);
        super::check_elimination::ranges(&mut context.func);
        if self.prune_cfg {
            super::physical_cfg::run(context, self.inner.isa())?;
            if let Some(facts) = self.analysis_facts.get_mut(&id) {
                facts.retain_live_cfg(&context.func);
            }
        }
        context.verify(self.inner.isa()).map_err(|error| {
            native_error(format!(
                "invalid physical native IR for {}: {error}",
                id.as_u32()
            ))
        })?;
        if !self.planned.insert(id) {
            return Err(native_error("duplicate physical native function"));
        }
        self.functions.push(PhysicalFunction {
            id,
            summary: FunctionSummary::UNKNOWN,
            body: std::mem::replace(&mut context.func, cranelift_codegen::ir::Function::new()),
        });
        Ok(())
    }
}

/// Keep helper definitions stable despite randomized lookup-table iteration.
pub(super) fn ordered_entries<K: Copy + Ord, V: Copy>(map: &HashMap<K, V>) -> Vec<(K, V)> {
    let mut entries: Vec<_> = map.iter().map(|(&key, &value)| (key, value)).collect();
    entries.sort_unstable_by_key(|&(key, _)| key);
    entries
}

pub(super) fn lower(
    prepared: &NativeProgram<'_>,
    options: CompileOptions,
) -> Result<PhysicalProgram, FosterError> {
    lower_impl(prepared, options, true, true, true, true, true, true, true)
}

#[cfg(test)]
pub(super) fn without_managed_results(
    prepared: &NativeProgram<'_>,
    options: CompileOptions,
) -> Result<PhysicalProgram, FosterError> {
    lower_impl(
        prepared, options, false, true, true, false, true, true, true,
    )
}

#[cfg(test)]
pub(super) fn without_scope_arenas(
    prepared: &NativeProgram<'_>,
    options: CompileOptions,
) -> Result<PhysicalProgram, FosterError> {
    lower_impl(
        prepared, options, true, false, true, false, true, true, true,
    )
}

#[cfg(test)]
pub(super) fn without_callable_specialization(
    prepared: &NativeProgram<'_>,
    options: CompileOptions,
) -> Result<PhysicalProgram, FosterError> {
    lower_impl(
        prepared, options, true, true, false, false, true, true, true,
    )
}

#[cfg(test)]
pub(super) fn without_call_regions(
    prepared: &NativeProgram<'_>,
    options: CompileOptions,
) -> Result<PhysicalProgram, FosterError> {
    lower_impl(prepared, options, true, true, true, false, true, true, true)
}

#[cfg(test)]
pub(super) fn without_bulk_copies(
    prepared: &NativeProgram<'_>,
    options: CompileOptions,
) -> Result<PhysicalProgram, FosterError> {
    lower_impl(prepared, options, true, true, true, true, false, true, true)
}

#[cfg(test)]
pub(super) fn without_poll_registers(
    prepared: &NativeProgram<'_>,
    options: CompileOptions,
) -> Result<PhysicalProgram, FosterError> {
    lower_impl(prepared, options, true, true, true, true, true, false, true)
}

#[cfg(test)]
pub(super) fn without_uniqueness(
    prepared: &NativeProgram<'_>,
    options: CompileOptions,
) -> Result<PhysicalProgram, FosterError> {
    lower_impl(prepared, options, true, true, true, true, true, true, false)
}

fn lower_impl(
    prepared: &NativeProgram<'_>,
    options: CompileOptions,
    managed_results: bool,
    arenas: bool,
    callables: bool,
    regions: bool,
    bulk_copies: bool,
    poll_registers: bool,
    ownership_optimization: bool,
) -> Result<PhysicalProgram, FosterError> {
    let compilation = prepared.compilation;
    let program = &prepared.program;
    let layouts = &prepared.layouts;
    let physical_layouts = &prepared.physical_layouts;
    let main = prepared.main;
    let instances = &prepared.instances;
    let instance_ids = &prepared.instance_ids;
    let function_types = &prepared.function_types;
    let main_instance = instances
        .iter()
        .find(|instance| instance.key.function == main && instance.key.substitutions.is_empty())
        .expect("main specialization is reachable");
    let mut flag_builder = settings::builder();
    if options.optimize && cfg!(target_arch = "x86_64") {
        flag_builder
            .enable("machine_code_cfg_info")
            .map_err(|e| native_error(e.to_string()))?;
    }
    flag_builder
        .set("is_pic", "true")
        .map_err(|error| native_error(format!("cannot configure Cranelift PIC: {error}")))?;
    flag_builder
        .set("opt_level", if options.optimize { "speed" } else { "none" })
        .map_err(|error| {
            native_error(format!("cannot configure Cranelift optimization: {error}"))
        })?;
    // Addressable homes and cleanup storage can make generated frames larger
    // than a guard page. Touch each page before moving the stack pointer past
    // it, including on Windows where jumping over the guard leaves it uncommitted.
    for (setting, value) in [
        ("enable_probestack", "true"),
        ("probestack_strategy", "inline"),
    ] {
        flag_builder.set(setting, value).map_err(|error| {
            native_error(format!("cannot configure native stack probes: {error}"))
        })?;
    }
    // Keep entry-point fetch alignment stable as cold cleanup tails change size.
    flag_builder
        .set("log2_min_function_alignment", "4")
        .map_err(|error| native_error(format!("cannot align native functions: {error}")))?;
    let isa_builder = cranelift_native::builder()
        .map_err(|error| native_error(format!("host architecture is not supported: {error}")))?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|error| native_error(format!("cannot create the native target: {error}")))?;
    let object_builder = ObjectBuilder::new(isa, "foster", default_libcall_names())
        .map_err(|error| native_error(format!("cannot create a native object: {error}")))?;
    let mut module = PhysicalModule::new(object_builder);
    module.callable_cleanup = super::callable_cleanup::Provenance::new(physical_layouts);
    module.disable_poll_registers = !poll_registers;
    module.prune_cfg = options.optimize;
    let pointer_size = u8::try_from(module.target_config().pointer_type().bytes())
        .map_err(|_| native_error("native target pointer size does not fit in u8"))?;
    let target_layout = TargetLayout::host();
    if target_layout.pointer_size() != pointer_size {
        return Err(native_error(
            "Cranelift host target disagrees with the compiler process pointer size",
        ));
    }
    let layout_descriptors = emit_layout_descriptors(&mut module, physical_layouts)?;
    let call_regions = if options.optimize && regions {
        super::call_regions::Analysis::analyze(prepared)
    } else {
        super::call_regions::Analysis::default()
    };
    let mut region_ids = HashMap::new();

    let mut native_ids = HashMap::new();
    let mut context_ids = HashMap::new();
    for instance in instances {
        let bytecode = &program.functions[&instance.key.function];
        let signature = signature(&mut module, &function_types[&instance.ir_function]);
        let linkage = if instance.key.function == main && instance.key.substitutions.is_empty() {
            Linkage::Export
        } else {
            Linkage::Local
        };
        let symbol = if instance.key.function == main && instance.key.substitutions.is_empty() {
            "foster_native_entry".to_owned()
        } else {
            format!("foster_fn_{}", instance.ir_function.into_raw().into_u32())
        };
        let id = module
            .declare_function(&symbol, linkage, &signature)
            .map_err(|error| {
                native_error(format!("cannot declare `{}`: {error}", bytecode.name))
            })?;
        native_ids.insert(instance.ir_function, id);
        let body_signature =
            super::machine::context_signature(&mut module, &function_types[&instance.ir_function]);
        let body_id = module
            .declare_function(
                &format!("foster_body_{}", instance.ir_function.into_raw().into_u32()),
                Linkage::Local,
                &body_signature,
            )
            .map_err(|error| {
                native_error(format!(
                    "cannot declare body for `{}`: {error}",
                    bytecode.name
                ))
            })?;
        context_ids.insert(instance.ir_function, body_id);
        if call_regions.used.contains(&instance.ir_function) {
            let mut region_signature = super::machine::context_signature(
                &mut module,
                &function_types[&instance.ir_function],
            );
            region_signature
                .params
                .push(AbiParam::new(module.target_config().pointer_type()));
            let id = module
                .declare_function(
                    &format!(
                        "foster_region_{}",
                        instance.ir_function.into_raw().into_u32()
                    ),
                    Linkage::Local,
                    &region_signature,
                )
                .map_err(|e| native_error(format!("cannot declare regional body: {e}")))?;
            region_ids.insert(instance.ir_function, id);
        }
    }

    let native_layouts = NativeLayouts {
        metadata: &program.metadata,
        logical: layouts,
        physical: physical_layouts,
    };
    let fresh_results = if options.optimize {
        prepared
            .functions
            .iter()
            .filter_map(|f| {
                super::result_storage::fresh(f, native_layouts)
                    .filter(|result| managed_results || !result.managed_contents)
                    .map(|result| (f.instance.ir_function, result))
            })
            .collect::<HashMap<_, _>>()
    } else {
        HashMap::new()
    };
    // Declare a placement body only when at least one verified call site can
    // supply storage. Context-free, erased and escaping calls retain their ABI.
    let result_placements = prepared
        .functions
        .iter()
        .map(|f| {
            (
                f.instance.ir_function,
                super::result_storage::Placement::analyze(f, &fresh_results),
            )
        })
        .collect::<HashMap<_, _>>();
    let used_results = prepared
        .functions
        .iter()
        .flat_map(|f| {
            result_placements[&f.instance.ir_function]
                .calls
                .values()
                .copied()
        })
        .collect::<HashSet<_>>();
    let inline_aggregates = prepared
        .functions
        .iter()
        .map(|f| {
            (
                f.instance.ir_function,
                if options.optimize {
                    super::inline_aggregates::Plan::analyze(f, native_layouts)
                } else {
                    super::inline_aggregates::Plan::default()
                },
            )
        })
        .collect::<HashMap<_, _>>();
    let mut result_ids = HashMap::new();
    let scope_arenas = prepared
        .functions
        .iter()
        .map(|f| {
            let id = f.instance.ir_function;
            (
                id,
                if options.optimize && arenas {
                    super::scope_arenas::Plan::analyze(f, native_layouts, &inline_aggregates[&id])
                } else {
                    super::scope_arenas::Plan::default()
                },
            )
        })
        .collect::<HashMap<_, _>>();
    for function in &prepared.functions {
        let target = function.instance.ir_function;
        if !used_results.contains(&target) {
            continue;
        }
        let mut signature =
            super::machine::context_signature(&mut module, &function_types[&target]);
        signature
            .params
            .push(AbiParam::new(module.target_config().pointer_type()));
        let id = module
            .declare_function(
                &format!("foster_result_{}", target.into_raw().into_u32()),
                Linkage::Local,
                &signature,
            )
            .map_err(|e| native_error(format!("cannot declare result storage body: {e}")))?;
        result_ids.insert(target, id);
    }
    let mut managed_result_layouts = used_results
        .iter()
        .filter_map(|id| {
            let result = &fresh_results[id];
            result.managed_contents.then_some(result.layout)
        })
        .collect::<HashSet<_>>();
    managed_result_layouts.extend(
        scope_arenas
            .values()
            .flat_map(|p| p.slots.iter().map(|s| s.layout)),
    );
    let drop_ids = declare_layout_destructors(&mut module, physical_layouts, None)?;
    let in_place_drop_ids =
        declare_layout_destructors(&mut module, physical_layouts, Some(&managed_result_layouts))?;
    let callable_thunks =
        declare_callable_thunks(&mut module, native_layouts, instance_ids, function_types)?;
    let method_receivers = compilation
        .hir
        .functions
        .iter()
        .filter_map(|(function, declaration)| declaration.receiver.is_some().then_some(function))
        .collect::<HashSet<_>>();
    let remote_thunks = declare_remote_thunks(&mut module, instances, &method_receivers)?;
    let main_result = function_types[&main_instance.ir_function].result;
    let exported_result_layout = native_layouts.managed_layout(main_result);
    let release_thunks =
        declare_release_thunks(&mut module, native_layouts, exported_result_layout, None)?;
    let in_place_release_thunks = declare_release_thunks(
        &mut module,
        native_layouts,
        None,
        Some(&managed_result_layouts),
    )?;
    define_layout_destructors(
        &mut module,
        native_layouts,
        &drop_ids,
        &in_place_drop_ids,
        prepared.environment(),
        &native_ids,
        &layout_descriptors,
        &call_regions.layouts,
    )?;
    define_release_thunks(&mut module, native_layouts, &drop_ids, &release_thunks)?;
    define_release_thunks(
        &mut module,
        native_layouts,
        &in_place_drop_ids,
        &in_place_release_thunks,
    )?;

    let uniqueness_summaries = if options.optimize && ownership_optimization {
        super::uniqueness::summaries(&prepared.functions, prepared.environment().layouts)
    } else {
        Default::default()
    };
    let owned_forwarders = if options.optimize && ownership_optimization {
        super::owned_forwarding::analyze(&prepared.functions, prepared.environment().layouts)
    } else {
        Default::default()
    };
    let unique_analysis = if options.optimize && ownership_optimization {
        super::unique_callees::analyze(
            &prepared.functions,
            prepared.environment().layouts,
            &uniqueness_summaries,
        )
    } else {
        Default::default()
    };
    let mut unique_callees = HashMap::new();
    {
        for &(function, parameter) in &unique_analysis.selected {
            let signature =
                super::machine::context_signature(&mut module, &function_types[&function]);
            let id = module
                .declare_function(
                    &format!(
                        "foster_unique_{}_{}",
                        function.into_raw().into_u32(),
                        parameter
                    ),
                    Linkage::Local,
                    &signature,
                )
                .map_err(|e| native_error(format!("cannot declare unique body: {e}")))?;
            let regional = if region_ids.contains_key(&function) {
                let mut signature =
                    super::machine::context_signature(&mut module, &function_types[&function]);
                signature
                    .params
                    .push(AbiParam::new(module.target_config().pointer_type()));
                Some(
                    module
                        .declare_function(
                            &format!(
                                "foster_unique_region_{}_{}",
                                function.into_raw().into_u32(),
                                parameter
                            ),
                            Linkage::Local,
                            &signature,
                        )
                        .map_err(|e| {
                            native_error(format!("cannot declare unique regional body: {e}"))
                        })?,
                )
            } else {
                None
            };
            unique_callees.insert(
                function,
                super::unique_callees::Variant {
                    parameter,
                    body: id,
                    regional,
                },
            );
        }
    }
    let mut borrowed_analysis = if options.optimize && ownership_optimization {
        super::borrowed_callees::analyze(&prepared.functions, prepared.environment())
    } else {
        Default::default()
    };
    borrowed_analysis.omit_placed(&result_placements, &inline_aggregates, &scope_arenas);
    let mut borrowed_variants = HashMap::new();
    // Stable source order, independent of randomized hash iteration.
    for f in &prepared.functions {
        let function = f.instance.ir_function;
        if let Some(view) = borrowed_analysis.bodies.get(&function) {
            let signature =
                super::machine::context_signature(&mut module, &function_types[&function]);
            let body = module
                .declare_function(
                    &format!(
                        "foster_borrow_{}_{}",
                        function.into_raw().into_u32(),
                        view.parameter
                    ),
                    Linkage::Local,
                    &signature,
                )
                .map_err(|e| native_error(format!("cannot declare borrowed body: {e}")))?;
            borrowed_variants.insert(
                function,
                super::unique_callees::Variant {
                    parameter: view.parameter,
                    body,
                    regional: None,
                },
            );
        }
    }
    let backend = NativeBackend {
        borrowed_analysis: &borrowed_analysis,
        borrowed_variants: &borrowed_variants,
        borrowed_entry: None,
        unique_callees: &unique_callees,
        unique_entry: None,
        uniqueness_plans: &unique_analysis.plans,
        owned_forwarders: &owned_forwarders,
        uniqueness_summaries: &uniqueness_summaries,
        ownership_optimization: options.optimize && ownership_optimization,
        fixed_windows: options.optimize,
        bulk_copies: options.optimize && bulk_copies,
        call_regions: &call_regions,
        region_functions: &region_ids,
        callable_specialization: options.optimize && callables,
        prepared_functions: &prepared.functions,
        ir: prepared.environment(),
        functions: &native_ids,
        context_functions: &context_ids,
        result_functions: &result_ids,
        fresh_results: &fresh_results,
        result_placements: &result_placements,
        inline_aggregates: &inline_aggregates,
        scope_arenas: &scope_arenas,
        callable_thunks: &callable_thunks,
        remote_thunks: &remote_thunks,
        release_thunks: &release_thunks,
        in_place_release_thunks: &in_place_release_thunks,
        in_place_destructors: &in_place_drop_ids,
        objects: ObjectRuntime {
            layouts: native_layouts,
            descriptors: &layout_descriptors,
            destructors: &drop_ids,
        },
    };

    for function in &prepared.functions {
        define_function(
            &mut module,
            function,
            context_ids[&function.instance.ir_function],
            &backend,
            None,
        )?;
        super::thunks::define_context_entry(
            &mut module,
            function,
            native_ids[&function.instance.ir_function],
            &backend,
        )?;
    }
    // Append placement variants after the ordinary bodies instead of inserting
    // new copies between existing functions and perturbing their code placement.
    for function in &prepared.functions {
        if let Some(id) = region_ids.get(&function.instance.ir_function) {
            define_function(&mut module, function, *id, &backend, None)?;
        }
        if let Some(id) = result_ids.get(&function.instance.ir_function) {
            define_function(
                &mut module,
                function,
                *id,
                &backend,
                Some(fresh_results[&function.instance.ir_function].constructor),
            )?;
        }
    }
    // Keep ordinary function placement stable; unique bodies are private copies
    // with the same context ABI, polls, ownership plan and failure cleanup.
    for function in &prepared.functions {
        if let Some(&variant) = unique_callees.get(&function.instance.ir_function) {
            let unique_backend = NativeBackend {
                unique_entry: Some((function.instance.ir_function, variant.parameter)),
                ..backend
            };
            for id in std::iter::once(variant.body).chain(variant.regional) {
                define_function(&mut module, function, id, &unique_backend, None)?;
            }
        }
    }
    for function in &prepared.functions {
        if let Some(variant) = borrowed_variants.get(&function.instance.ir_function) {
            let borrowed_backend = NativeBackend {
                borrowed_entry: Some(function.instance.ir_function),
                ..backend
            };
            define_function(&mut module, function, variant.body, &borrowed_backend, None)?;
        }
    }
    define_callable_thunks(&mut module, &backend)?;
    define_remote_thunks(&mut module, &backend)?;
    text_boundary::define(&mut module, &backend)?;

    super::function_summaries::run(&mut module)?;

    Ok(PhysicalProgram {
        module: module.inner,
        functions: module.functions,
        result: main_result,
        accepts_arguments: program.metadata.main_arguments,
        runtime_strings: prepared.runtime_strings.clone(),
        releases_result: exported_result_layout.is_some(),
    })
}

/// Emit deterministic read-only metadata for every physical object layout.
///
/// The records are intentionally versioned and contain no process addresses. Allocation lowering
/// can reference these symbols as object-header descriptors without making portable bytecode
/// target-dependent.
fn emit_layout_descriptors(
    module: &mut PhysicalModule,
    layouts: &PhysicalRegistry,
) -> Result<HashMap<LayoutId, DataId>, FosterError> {
    let mut descriptors = HashMap::new();
    for layout in layouts
        .layouts()
        .iter()
        .filter(|layout| layout.materialized)
    {
        let symbol = format!("foster_layout_{}", layout.id.0);
        let data_id = module
            .declare_data(&symbol, Linkage::Local, false, false)
            .map_err(|error| native_error(format!("cannot declare `{symbol}`: {error}")))?;
        let mut description = DataDescription::new();
        description.define(layout.descriptor_bytes().into_boxed_slice());
        description.set_align(u64::from(layouts.target().pointer_align()));
        description.set_used(true);
        module
            .define_data(data_id, &description)
            .map_err(|error| native_error(format!("cannot define `{symbol}`: {error}")))?;
        descriptors.insert(layout.id, data_id);
    }
    Ok(descriptors)
}
