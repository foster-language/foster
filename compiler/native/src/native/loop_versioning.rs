//! Entry-dispatched loop versions. Proofs use SSA identity and the callable
//! contract; storage hints only exclude address-taken or replaceable bindings.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct KnownPredicate<'a> {
    pub aliases: &'a HashSet<ir::Value>,
    pub layout: LayoutId,
    pub environment: ClifValue,
}

pub(super) struct Version {
    pub parameter: ir::Value,
    pub aliases: HashSet<ir::Value>,
    pub layout: LayoutId,
    thunk: FuncId,
}

fn edges(term: &ir::Terminator) -> Vec<(ir::Block, &[ir::Value])> {
    match term {
        ir::Terminator::Jump { target, arguments } => vec![(*target, arguments)],
        ir::Terminator::Branch {
            then_target,
            then_arguments,
            else_target,
            else_arguments,
            ..
        } => vec![
            (*then_target, then_arguments),
            (*else_target, else_arguments),
        ],
        _ => vec![],
    }
}

/// None is unresolved, Some(None) is an unrelated or mutable value, and
/// Some(Some(parameter)) is one original incoming value on every CFG path.
fn origins(prepared: &NativeFunction) -> Vec<Option<Option<ir::Value>>> {
    let body = &prepared.ir;
    let addressable = super::optimization::addressable_homes(body);
    let stable = |value: ir::Value| {
        !body.values.hint(value.index()).is_some_and(|home| {
            addressable.contains(&home) || prepared.mutable_parameter_homes.contains(&home)
        })
    };
    let mut dependencies = HashMap::<ir::Value, Vec<ir::Value>>::new();
    for block in &body.blocks {
        for value in &block.parameters {
            dependencies.entry(*value).or_default();
        }
        for entry in &block.instructions {
            if let ir::Instruction::Portable(Instruction::Move {
                destination,
                source,
            }) = entry.instruction
            {
                if body.value_type(destination) == body.value_type(source) {
                    dependencies.insert(destination, vec![source]);
                }
            }
        }
    }
    for (target, inputs) in std::iter::once((body.entry, body.entry_arguments.as_slice())).chain(
        body.blocks
            .iter()
            .flat_map(|block| edges(&block.terminator)),
    ) {
        for (parameter, source) in body.blocks[target.0 as usize].parameters.iter().zip(inputs) {
            dependencies.entry(*parameter).or_default().push(*source);
        }
    }
    let mut result = vec![Some(None); body.values.len()];
    for value in dependencies.keys() {
        result[value.index()] = None;
    }
    for value in &body.parameters {
        result[value.index()] = Some(stable(*value).then_some(*value));
    }
    loop {
        let mut changed = false;
        for (value, sources) in &dependencies {
            let next = if !stable(*value) {
                Some(None)
            } else {
                sources
                    .iter()
                    .filter_map(|source| result[source.index()])
                    .reduce(|left, right| if left == right { left } else { None })
            };
            if next != result[value.index()] {
                result[value.index()] = next;
                changed = true;
            }
        }
        if !changed {
            return result;
        }
    }
}

fn plan(prepared: &NativeFunction, backend: &NativeBackend<'_>) -> Vec<Version> {
    let body = &prepared.ir;
    if body.blocks.len() > 96
        || body
            .blocks
            .iter()
            .map(|b| b.instructions.len())
            .sum::<usize>()
            > 512
    {
        return vec![];
    }
    let origins = origins(prepared);
    let mut parameters = HashSet::new();
    for (index, block) in body.blocks.iter().enumerate() {
        let mut work = edges(&block.terminator)
            .into_iter()
            .map(|(b, _)| b.0 as usize)
            .collect::<Vec<_>>();
        let mut visited = HashSet::new();
        let mut cyclic = false;
        while let Some(next) = work.pop() {
            if next == index {
                cyclic = true;
                break;
            }
            if visited.insert(next) {
                work.extend(
                    edges(&body.blocks[next].terminator)
                        .into_iter()
                        .map(|(b, _)| b.0 as usize),
                );
            }
        }
        if !cyclic {
            continue;
        }
        for entry in &block.instructions {
            if let ir::Instruction::Portable(Instruction::CallValue { callee, .. }) =
                entry.instruction
            {
                if let Some(Some(parameter)) = origins[callee.index()] {
                    parameters.insert(parameter);
                }
            }
        }
    }
    for parameter in &body.parameters {
        if !parameters.contains(parameter) {
            continue;
        }
        let NativeType::Object(callable) = body.value_type(*parameter) else {
            continue;
        };
        let LayoutKind::Builtin {
            ty: ExecutableType::Function { parameters, result },
        } = &backend.ir.layouts.get(callable).kind
        else {
            continue;
        };
        // Anonymous scalar borrowing has value-snapshot semantics. Reference
        // contracts, mutable bindings, managed arguments and borrowed outputs
        // are deliberately outside this first bounded versioning pass.
        if parameters.len() != 1
            || parameters[0].mode != ParameterMode::Borrow
            || parameters[0].ty != ExecutableType::CodePoint
            || **result != ExecutableType::Bool
        {
            continue;
        }
        let aliases = origins
            .iter()
            .enumerate()
            .filter_map(|(index, origin)| {
                (*origin == Some(Some(*parameter))).then(|| body.values.value(index).unwrap())
            })
            .collect::<HashSet<_>>();
        let mut versions = Vec::new();
        for ((layout, adapter), thunk) in ordered_entries(backend.callable_thunks) {
            if adapter != Some(callable) {
                continue;
            }
            let LayoutKind::Closure {
                function,
                specialization,
                captures,
            } = &backend.ir.layouts.get(layout).kind
            else {
                continue;
            };
            let target = backend.ir.instances[&SpecializationKey {
                function: *function,
                substitutions: specialization.clone(),
            }];
            let signature = &backend.ir.function_types[&target];
            if signature.parameters[captures.len()..] != [NativeType::CodePoint]
                || signature.result != NativeType::Bool
            {
                continue;
            }
            let target = backend
                .prepared_functions
                .iter()
                .find(|p| p.instance.ir_function == target)
                .unwrap();
            if !super::callable_specialization::inlineable(target) {
                continue;
            }
            versions.push(Version {
                parameter: *parameter,
                aliases: aliases.clone(),
                layout,
                thunk,
            });
            if versions.len() == 2 {
                break;
            }
        }
        if !versions.is_empty() {
            return versions;
        }
    }
    vec![]
}

pub(super) fn define(
    module: &mut PhysicalModule,
    prepared: &NativeFunction,
    native_id: FuncId,
    backend: &NativeBackend<'_>,
    regional: bool,
) -> Result<bool, FosterError> {
    let versions = plan(prepared, backend);
    if versions.is_empty() {
        return Ok(false);
    }
    let mut abi = super::machine::context_signature(module, &prepared.ir.signature);
    let word = module.target_config().pointer_type();
    if regional {
        abi.params.push(AbiParam::new(word));
    }
    let name = format!("foster_loop_{}_generic", native_id.as_u32());
    let generic = module
        .declare_function(&name, Linkage::Local, &abi)
        .map_err(|e| native_error(e.to_string()))?;
    let mut ids = Vec::new();
    for version in &versions {
        let name = format!("foster_loop_{}_l{}", native_id.as_u32(), version.layout.0);
        ids.push(
            module
                .declare_function(&name, Linkage::Local, &abi)
                .map_err(|e| native_error(e.to_string()))?,
        );
    }
    let mut context = module.make_context();
    context.func.signature = abi;
    let mut frontend = FunctionBuilderContext::new();
    {
        let mut builder =
            cranelift_frontend::FunctionBuilder::new(&mut context.func, &mut frontend);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        let inputs = builder.block_params(entry).to_vec();
        let parameter = versions[0].parameter;
        let index = prepared
            .ir
            .parameters
            .iter()
            .position(|value| *value == parameter)
            .unwrap();
        let NativeType::Object(callable) = prepared.ir.value_type(parameter) else {
            unreachable!()
        };
        let PhysicalKind::Callable {
            code_offset,
            environment_offset,
            ..
        } = backend.objects.layouts.physical.get(callable).kind
        else {
            unreachable!()
        };
        let code = builder.ins().load(
            word,
            MemFlagsData::trusted(),
            inputs[index],
            code_offset as i32,
        );
        let environment = builder.ins().load(
            word,
            MemFlagsData::trusted(),
            inputs[index],
            environment_offset as i32,
        );
        for (version, id) in versions.iter().zip(&ids) {
            let next = builder.create_block();
            let check = builder.create_block();
            let selected = builder.create_block();
            let thunk = module.declare_func_in_func(version.thunk, builder.func);
            let expected = builder.ins().func_addr(word, thunk);
            let equal = builder.ins().icmp(IntCC::Equal, code, expected);
            builder.ins().brif(equal, check, &[], next, &[]);
            builder.switch_to_block(check);
            let descriptor = builder.ins().load(
                word,
                MemFlagsData::trusted(),
                environment,
                backend.objects.layouts.physical.header().descriptor_offset as i32,
            );
            let data = module
                .declare_data_in_func(backend.objects.descriptors[&version.layout], builder.func);
            let expected = builder.ins().symbol_value(word, data);
            let equal = builder.ins().icmp(IntCC::Equal, descriptor, expected);
            builder.ins().brif(equal, selected, &[], next, &[]);
            builder.switch_to_block(selected);
            let target = module.declare_func_in_func(*id, builder.func);
            let call = builder.ins().call(target, &inputs);
            let outputs = builder.inst_results(call).to_vec();
            builder.ins().return_(&outputs);
            builder.switch_to_block(next);
        }
        let target = module.declare_func_in_func(generic, builder.func);
        let call = builder.ins().call(target, &inputs);
        let outputs = builder.inst_results(call).to_vec();
        builder.ins().return_(&outputs);
        builder.seal_all_blocks();
        builder.finalize(module.target_config());
    }
    module.plan_function(native_id, &mut context)?;
    module.clear_context(&mut context);
    super::thunks::define_function_body(module, prepared, generic, backend, None, regional, None)?;
    for (version, id) in versions.iter().zip(ids) {
        super::thunks::define_function_body(
            module,
            prepared,
            id,
            backend,
            None,
            regional,
            Some(version),
        )?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predicate_identity_rejects_changed_loop_values_and_mutable_homes() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/native_callable_adapters.fos"
        ))
        .unwrap();
        let mut prepared =
            prepare_with_options(&compilation, CompileOptions { optimize: true }).unwrap();
        let changing = prepared
            .functions
            .iter()
            .find(|f| f.ir.name == "changing_predicates")
            .unwrap();
        let identity = origins(changing);
        let callees = changing
            .ir
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .filter_map(|entry| {
                if let ir::Instruction::Portable(Instruction::CallValue { callee, .. }) =
                    entry.instruction
                {
                    Some(callee)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert!(!callees.is_empty());
        assert!(
            callees
                .iter()
                .all(|value| identity[value.index()] != Some(Some(changing.ir.parameters[0]))),
            "changed predicate was mistaken for the original incoming value"
        );
        let stable = prepared
            .functions
            .iter_mut()
            .find(|f| f.ir.name == "count_characters")
            .unwrap();
        let parameter = stable.ir.parameters[0];
        assert_eq!(origins(stable)[parameter.index()], Some(Some(parameter)));
        let home = stable.ir.values.hint(parameter.index()).unwrap();
        stable.mutable_parameter_homes.insert(home);
        assert_eq!(origins(stable)[parameter.index()], Some(None));
    }
}
