//! Inline a verified owned identity's transfer and original entry poll. The
//! transferred owner's failure release precedes the caller's cleanup, exactly
//! as it does when the callee returns a failed placeholder through its ABI.
use super::*;

pub(super) const MAX_SITES: usize = 4;

pub(super) fn analyze(
    functions: &[NativeFunction],
    layouts: &LayoutRegistry,
) -> HashMap<FunctionId, LayoutId> {
    functions
        .iter()
        .filter_map(|f| candidate(f, layouts).map(|layout| (f.instance.ir_function, layout)))
        .collect()
}

fn candidate(f: &NativeFunction, layouts: &LayoutRegistry) -> Option<LayoutId> {
    use ir::{Instruction as I, PortableInstruction as P};
    let body = &f.ir;
    if body.parameters.len() != 1
        || !body.captures.is_empty()
        || body.blocks.len() != 1
        || body.blocks[0].parameters.len() != 1
        || body.entry_arguments != body.parameters
        || !f.mutable_parameter_homes.is_empty()
        || f.logical_signature().parameters.first()?.mode != crate::ast::ParameterMode::Consume
        || body.signature.result != body.signature.parameters[0]
        || body.blocks[0].instructions.len() > 16
    {
        return None;
    }
    let NativeType::Object(layout) = body.signature.result else {
        return None;
    };
    if !matches!(layouts.get(layout).kind, LayoutKind::Record { .. }) {
        return None;
    }
    let mut owner = body.blocks[0].parameters[0];
    let transfers = super::rc_elision::extended_plan(f);
    let mut polls = 0;
    for (index, entry) in body.blocks[0].instructions.iter().enumerate() {
        let mut effects = f.ownership()[0][index].clone();
        transfers.apply(0, index, &mut effects);
        // MoveOut explicitly transfers the callee's owner to its result. This
        // bookkeeping is the identity we inline, not an extra normal action.
        if matches!(entry.instruction, I::Portable(P::MoveOut { source, destination, by_reference: false })
            if source == owner && body.value_type(destination) == body.signature.result)
        {
            if effects.transfers.as_slice() != [owner] {
                return None;
            }
            effects.transfers.clear();
        }
        if effects.has_normal_actions() {
            return None;
        }
        match &entry.instruction {
            I::RuntimeCall {
                helper,
                signature,
                arguments,
                ..
            } if *helper == abi::CANCELLATION_POINT
                && arguments.is_empty()
                && signature.parameters.is_empty()
                && signature.result == NativeType::Bool =>
            {
                // Verify the callee's exact owner at its failure boundary. No
                // borrowed/home release or second hidden owner can be folded.
                if effects.failure.releases.as_slice()
                    != [Release {
                        source: OwnershipSource::Value(owner),
                        layout,
                    }]
                {
                    return None;
                }
                polls += 1;
            }
            I::Constant { destination, .. }
                if body.value_type(*destination) == NativeType::Unit => {}
            I::Portable(P::Drop { .. }) => {}
            I::Portable(P::MoveOut {
                destination,
                source,
                by_reference: false,
            }) if *source == owner && body.value_type(*destination) == body.signature.result => {
                owner = *destination;
            }
            I::Portable(P::Move {
                destination,
                source,
            }) if *source == owner
                && transfers.retain_elided(0, index)
                && body.value_type(*destination) == body.signature.result =>
            {
                owner = *destination;
            }
            _ => return None,
        }
    }
    (polls == 1
        && matches!(body.blocks[0].terminator, ir::Terminator::Return(value) if value == owner))
    .then_some(layout)
}

pub(super) fn inline(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    value: ClifValue,
    layout: LayoutId,
    backend: &NativeBackend<'_>,
) -> Result<ClifValue, FosterError> {
    let release = backend.release_thunks[&layout];
    super::operations::runtime_call_with_cleanup(
        builder,
        module,
        abi::CANCELLATION_POINT,
        &ir::Signature {
            parameters: Vec::new(),
            result: NativeType::Bool,
        },
        &[],
        &[(super::cleanup::CleanupSource::Value(value), release)],
    )?;
    // Keep the ordinary call-completion boundary. The existing failure pass
    // can reuse the successful poll's clear-state fact without removing polls.
    propagate_native_failure(builder, module)?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_forwarding_requires_an_exact_owned_identity() {
        for (definition, call, expected) in [
            (
                "func forward(item: Item) -> Item { move item }",
                "forward(move item)",
                true,
            ),
            (
                "func forward(item: Item) -> Item { item.value = 42\n move item }",
                "forward(move item)",
                false,
            ),
            (
                "func forward(item: Item) -> Item { println(item.value)\n move item }",
                "forward(move item)",
                false,
            ),
            (
                "func forward(item: Item) -> Item { Item { value: 42, text: \"new\" } }",
                "forward(move item)",
                false,
            ),
            (
                "func forward(item: Item, extra: Item) -> Item { move item }",
                "forward(move item, Item { value: 0, text: \"extra\" })",
                false,
            ),
            (
                "func forward(item: &Item) -> &[item] Item { & item }",
                "forward(item)",
                false,
            ),
        ] {
            let source = format!(
                "type Item {{ value: Int, text: String }}\n{definition}\nfunc main() -> Int {{ let item = Item {{ value: 42, text: \"owned\" }}\n let next = {call}\n next.value }}"
            );
            let c = crate::compile(&source).unwrap();
            let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
            let f = p.functions.iter().find(|f| f.ir.name == "forward").unwrap();
            assert_eq!(
                analyze(&p.functions, &p.layouts).contains_key(&f.instance.ir_function),
                expected,
                "{definition}\n{}",
                p.emit_ir()
            );
        }
    }

    #[test]
    fn owned_forwarding_selects_the_inline_path_and_bounds_code_growth() {
        let source = r#"
type Item { value: Int, text: String }
func forward(item: Item) -> Item { move item }
func main() -> Int {
    let item = Item { value: 42, text: "owned" }
    item = forward(move item)
    item = forward(move item)
    item = forward(move item)
    item = forward(move item)
    item = forward(move item)
    item.value
}
"#;
        let c = crate::compile(source).unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let id = |name: &str| {
            p.functions
                .iter()
                .find(|f| f.ir.name == name)
                .unwrap()
                .instance
                .ir_function
                .into_raw()
                .into_u32()
        };
        let main = format!("foster_body_{}", id("main"));
        let target_names = ["foster_body_", "foster_region_", "foster_fn_"]
            .map(|prefix| format!("{prefix}{}", id("forward")));
        let calls = |program: &PhysicalProgram| {
            let f = program
                .functions
                .iter()
                .find(|f| {
                    program
                        .module
                        .declarations()
                        .get_function_decl(f.id)
                        .name
                        .as_deref()
                        == Some(main.as_str())
                })
                .unwrap();
            f.body
                .layout
                .blocks()
                .flat_map(|b| f.body.layout.block_insts(b))
                .filter(|i| {
                    super::super::function_summaries::target(&f.body, *i).is_some_and(|target| {
                        program
                            .module
                            .declarations()
                            .get_function_decl(target)
                            .name
                            .as_ref()
                            .is_some_and(|name| target_names.contains(name))
                    })
                })
                .count()
        };
        let enabled = p.physical_ir().unwrap();
        let disabled =
            super::super::physical::without_uniqueness(&p, CompileOptions { optimize: true })
                .unwrap();
        assert_eq!(calls(&disabled), 5);
        assert_eq!(calls(&enabled), 5 - MAX_SITES);
    }
}
