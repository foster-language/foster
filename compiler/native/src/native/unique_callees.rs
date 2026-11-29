//! Bounded private bodies whose owned parameter has a caller-proven unique token.
use super::*;

const MAX_VARIANTS: usize = 16;
const MAX_INSTRUCTIONS: usize = 256;

#[derive(Clone, Copy)]
pub(super) struct Variant {
    pub(super) parameter: usize,
    pub(super) body: FuncId,
    pub(super) regional: Option<FuncId>,
}

#[derive(Default)]
pub(super) struct Analysis {
    pub(super) plans: HashMap<FunctionId, super::uniqueness::Plan>,
    pub(super) selected: Vec<(FunctionId, usize)>,
}

pub(super) fn analyze(
    functions: &[NativeFunction],
    layouts: &LayoutRegistry,
    summaries: &super::uniqueness::Summaries,
) -> Analysis {
    let plans = functions
        .iter()
        .map(|f| {
            let rc = super::rc_elision::extended_plan(f);
            (
                f.instance.ir_function,
                super::uniqueness::plan_with_calls(f, layouts, &rc, summaries),
            )
        })
        .collect::<HashMap<_, _>>();
    let mut demands = HashSet::new();
    for f in functions {
        for &(block, index, parameter) in &plans[&f.instance.ir_function].calls {
            if let ir::Instruction::Call { function, .. } =
                f.ir.blocks[block].instructions[index].instruction
            {
                demands.insert((function, parameter));
            }
        }
    }
    let mut selected = Vec::new();
    for f in functions {
        if selected.len() == MAX_VARIANTS {
            break;
        }
        if !f.ir.captures.is_empty()
            || !(0..4).any(|index| demands.contains(&(f.instance.ir_function, index)))
            || f.ir.blocks.len() > 16
            || f.ir
                .blocks
                .iter()
                .map(|b| b.instructions.len())
                .sum::<usize>()
                > MAX_INSTRUCTIONS
        {
            continue;
        }
        let rc = super::rc_elision::extended_plan(f);
        let ordinary = &plans[&f.instance.ir_function];
        for (index, parameter) in f.ir.parameters.iter().enumerate().take(4) {
            if !demands.contains(&(f.instance.ir_function, index))
                || f.logical_signature()
                    .parameters
                    .get(index)
                    .is_none_or(|p| p.mode != crate::ast::ParameterMode::Consume)
                || !matches!(f.ir.value_type(*parameter), NativeType::Object(layout)
                    if matches!(layouts.get(layout).kind, LayoutKind::Record { .. }))
            {
                continue;
            }
            let specialized =
                super::uniqueness::plan_with_entry(f, layouts, &rc, summaries, Some(index));
            if specialized
                .copies
                .difference(&ordinary.copies)
                .next()
                .is_some()
            {
                selected.push((f.instance.ir_function, index));
                break;
            }
        }
    }
    Analysis { plans, selected }
}

#[cfg(test)]
pub(super) fn select(
    functions: &[NativeFunction],
    layouts: &LayoutRegistry,
    summaries: &super::uniqueness::Summaries,
) -> Vec<(FunctionId, usize)> {
    analyze(functions, layouts, summaries).selected
}

pub(super) fn call(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    variant: Variant,
    mut arguments: Vec<ClifValue>,
) -> Result<ClifValue, FosterError> {
    arguments.push(super::operations::context_argument(builder, module)?);
    let target = if let Some(region) = builder.allocation_region
        && let Some(target) = variant.regional
    {
        arguments.push(region);
        target
    } else {
        variant.body
    };
    let target = module.declare_func_in_func(target, builder.func);
    let call = builder.ins().call(target, &arguments);
    propagate_native_failure(builder, module)?;
    Ok(builder.inst_results(call)[0])
}

#[cfg(test)]
mod tests {
    use super::super::program::prepare_with_options;
    use super::*;

    #[test]
    fn unique_callees_select_only_proven_consuming_calls_and_remove_checks() {
        let source = r#"
type Item { value: Int, text: String }
func bump(item: Item) -> Item { item.value = item.value + 1
    move item }
func main() -> Int {
    let item = Item { value: 41, text: "owned" }
    let next = bump(move item)
    next.value
}
"#;
        let c = crate::compile(source).unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let bump = p.functions.iter().find(|f| f.ir.name == "bump").unwrap();
        let id = bump.instance.ir_function;
        let summaries = super::super::uniqueness::summaries(&p.functions, &p.layouts);
        assert_eq!(select(&p.functions, &p.layouts, &summaries), vec![(id, 0)]);
        let physical = p.physical_ir().unwrap();
        let ordinary_name = format!("foster_body_{}", id.into_raw().into_u32());
        let unique_name = format!("foster_unique_{}_0", id.into_raw().into_u32());
        let body = |name: &str| {
            physical
                .functions
                .iter()
                .find(|f| {
                    physical
                        .module
                        .declarations()
                        .get_function_decl(f.id)
                        .name
                        .as_deref()
                        == Some(name)
                })
                .unwrap()
        };
        let ordinary = body(&ordinary_name);
        let unique = body(&unique_name);
        let loads = |f: &cranelift_codegen::ir::Function| {
            f.layout
                .blocks()
                .flat_map(|b| f.layout.block_insts(b))
                .filter(|i| f.dfg.insts[*i].opcode().can_load())
                .count()
        };
        assert!(loads(&unique.body) < loads(&ordinary.body));
        let regional_name = format!("foster_unique_region_{}_0", id.into_raw().into_u32());
        let targets = physical
            .functions
            .iter()
            .filter(|f| {
                physical
                    .module
                    .declarations()
                    .get_function_decl(f.id)
                    .name
                    .as_deref()
                    .is_some_and(|name| name == unique_name || name == regional_name)
            })
            .map(|f| f.id)
            .collect::<HashSet<_>>();
        assert!(
            !physical.functions.iter().any(|f| {
                f.body
                    .layout
                    .blocks()
                    .flat_map(|b| f.body.layout.block_insts(b))
                    .any(|i| {
                        super::super::function_summaries::target(&f.body, i)
                            .is_some_and(|id| targets.contains(&id))
                    })
            }),
            "the proven bounded update should be inlined"
        );
        assert_eq!(vm::run(&c).unwrap(), vm::Value::Integer(42));
    }

    #[test]
    fn unique_callees_reject_borrowed_and_aliased_entry_arguments() {
        for source in [
            r#"type Item { value: Int, text: String }
func bump(item: &Item) -> () { item.value = 42 }
func main() -> Int { let item = Item { value: 0, text: "owned" }
    bump(item)
    item.value }"#,
            r#"type Item { value: Int, text: String }
func bump(item: Item) -> Item {
    let alias = & item
    item.value = 42
    assert(alias.value == 42)
    move item
}
func main() -> Int { let item = Item { value: 41, text: "owned" }
    let next = bump(move item)
    next.value }"#,
        ] {
            let c = crate::compile(source).unwrap();
            let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
            let summaries = super::super::uniqueness::summaries(&p.functions, &p.layouts);
            assert!(select(&p.functions, &p.layouts, &summaries).is_empty());
        }
    }

    #[test]
    fn unique_callees_bound_variants_and_support_a_nonfirst_owned_parameter() {
        let mut source = String::from("type Item { value: Int, text: String }\n");
        for index in 0..20 {
            source.push_str(&format!("func bump{index}(extra: Int, item: Item) -> Item {{ item.value = item.value + 1\nmove item }}\n"));
        }
        source.push_str("func main() -> Int { let item = Item { value: 22, text: \"owned\" }\n");
        for index in 0..20 {
            source.push_str(&format!("item = bump{index}(0, move item)\n"));
        }
        source.push_str("item.value }\n");
        let c = crate::compile(&source).unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let summaries = super::super::uniqueness::summaries(&p.functions, &p.layouts);
        let selected = select(&p.functions, &p.layouts, &summaries);
        assert_eq!(selected.len(), MAX_VARIANTS);
        assert!(selected.iter().all(|(_, parameter)| *parameter == 1));
        let physical = p.physical_ir().unwrap();
        assert_eq!(
            physical
                .functions
                .iter()
                .filter(|f| physical
                    .module
                    .declarations()
                    .get_function_decl(f.id)
                    .name
                    .as_deref()
                    .is_some_and(|name| name.starts_with("foster_unique_")
                        && !name.starts_with("foster_unique_region_")))
                .count(),
            MAX_VARIANTS
        );
        assert_eq!(vm::run(&c).unwrap(), vm::Value::Integer(42));
    }
}
