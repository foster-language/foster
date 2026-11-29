//! Private read-only bodies whose record snapshot is kept alive by the caller.
//! The public body retains its ordinary ownership ABI. No proof crosses an
//! indirect call, address-taken home, managed field read, or mutation.
use super::*;

#[derive(Default)]
pub(super) struct Analysis {
    pub(super) bodies: HashMap<FunctionId, View>,
    pub(super) callers: HashMap<FunctionId, Calls>,
}

#[derive(Default)]
pub(super) struct Calls {
    pub(super) retains: HashSet<(usize, usize)>,
    pub(super) targets: HashMap<(usize, usize), (FunctionId, usize)>,
    pub(super) sources: HashMap<(usize, usize), (ir::Value, ir::Value)>,
}

pub(super) struct View {
    pub(super) parameter: usize,
    aliases: HashSet<ir::Value>,
}

fn scalar(ty: NativeType) -> bool {
    matches!(
        ty,
        NativeType::Unit
            | NativeType::Bool
            | NativeType::Int
            | NativeType::Float
            | NativeType::Byte
            | NativeType::CodePoint
    )
}

// The argument token is transferred into the call, but this independent owner
// remains in the caller's failure cleanup and keeps every view alive until the
// call has returned or fully unwound. Removing the view's releases cannot run a
// final destructor earlier or move the caller's final release.
fn live_owner(
    effects: &OwnershipEffects,
    source: ir::Value,
    destination: ir::Value,
    layout: LayoutId,
) -> bool {
    effects.transfers == [destination]
        && effects
            .failure
            .releases
            .iter()
            .any(|r| r.source == OwnershipSource::Value(source) && r.layout == layout)
        && !effects
            .failure
            .releases
            .iter()
            .any(|r| r.source == OwnershipSource::Value(destination))
}

fn edges(body: &ir::Function) -> Vec<(ir::Block, &[ir::Value])> {
    let mut result = vec![(body.entry, body.entry_arguments.as_slice())];
    for block in &body.blocks {
        match &block.terminator {
            ir::Terminator::Jump { target, arguments } => result.push((*target, arguments)),
            ir::Terminator::Branch {
                then_target,
                then_arguments,
                else_target,
                else_arguments,
                ..
            } => {
                result.push((*then_target, then_arguments));
                result.push((*else_target, else_arguments));
            }
            _ => {}
        }
    }
    result
}

fn scalar_instruction(
    entry: &ir::SpannedInstruction,
    body: &ir::Function,
    callees: &HashSet<FunctionId>,
) -> bool {
    use ir::{Instruction as I, PortableInstruction as P};
    entry
        .operands()
        .into_iter()
        .chain(entry.destinations())
        .all(|v| scalar(body.value_type(v)))
        && match &entry.instruction {
            I::Constant { .. } | I::Unary { .. } | I::Binary { .. } | I::IntegerExtend { .. } => {
                true
            }
            I::Portable(P::Move { .. } | P::MoveOut { .. } | P::Drop { .. }) => true,
            I::RuntimeCall { helper, .. } => *helper == abi::CANCELLATION_POINT,
            I::Call { function, .. } => callees.contains(function),
            _ => false,
        }
}

fn readonly(
    f: &NativeFunction,
    env: &NativeIrEnvironment<'_>,
    scalar_callees: &HashSet<FunctionId>,
) -> Option<View> {
    use ir::{Instruction as I, PortableInstruction as P};
    let body = &f.ir;
    if !body.captures.is_empty()
        // Implicit receivers and ABI adapters need their own parameter mapping.
        || body.parameters.len() != f.logical_signature().parameters.len()
        || !scalar(body.signature.result)
        || body.blocks.len() > 16
        || body
            .blocks
            .iter()
            .map(|b| b.instructions.len())
            .sum::<usize>()
            > 256
        || !f.mutable_parameter_homes.is_empty()
    {
        return None;
    }
    let managed = body
        .parameters
        .iter()
        .enumerate()
        .filter(|(_, v)| !scalar(body.value_type(**v)))
        .collect::<Vec<_>>();
    let [(parameter, root)] = managed.as_slice() else {
        return None;
    };
    if f.logical_signature().parameters.get(*parameter)?.mode == crate::ast::ParameterMode::Consume
    {
        return None;
    }
    let NativeType::Object(layout) = body.value_type(**root) else {
        return None;
    };
    let LayoutKind::Record { record, .. } = &env.layouts.get(layout).kind else {
        return None;
    };
    if env.contract_views.contains_key(&layout) || env.program.metadata.records[record].interface {
        return None;
    }
    let mut aliases = HashSet::from([**root]);
    let edges = edges(body);
    for _ in 0..32 {
        let before = aliases.len();
        for (target, args) in &edges {
            for (arg, param) in args.iter().zip(&body.blocks[target.0 as usize].parameters) {
                if aliases.contains(arg) {
                    aliases.insert(*param);
                }
            }
        }
        for block in &body.blocks {
            for entry in &block.instructions {
                if let I::Portable(
                    P::Move {
                        source,
                        destination,
                    }
                    | P::MoveOut {
                        source,
                        destination,
                        by_reference: false,
                    },
                ) = entry.instruction
                    && aliases.contains(&source)
                {
                    aliases.insert(destination);
                }
            }
        }
        if before == aliases.len() {
            break;
        }
    }
    // Every incoming value must be a view of this same parameter. Mixed joins
    // and cyclic fabrication cannot establish a borrowed owner.
    for (target, args) in &edges {
        for (arg, param) in args.iter().zip(&body.blocks[target.0 as usize].parameters) {
            if aliases.contains(arg) != aliases.contains(param) {
                return None;
            }
        }
    }
    let homes = super::optimization::addressable_homes(body);
    if aliases.iter().any(|v| {
        body.value_type(*v) != NativeType::Object(layout)
            || body
                .values
                .hint(v.index())
                .is_some_and(|h| homes.contains(&h))
    }) {
        return None;
    }
    for (bi, block) in body.blocks.iter().enumerate() {
        for (ii, entry) in block.instructions.iter().enumerate() {
            let effects = &f.ownership()[bi][ii];
            if !effects.overwrites.is_empty()
                || effects.store.is_some()
                || effects.replacement.is_some()
                || effects.retain_source.is_some()
                || effects.borrowed_result
            {
                return None;
            }
            let alias_op = match &entry.instruction {
                I::Portable(
                    P::Move {
                        source,
                        destination,
                    }
                    | P::MoveOut {
                        source,
                        destination,
                        by_reference: false,
                    },
                ) => aliases.contains(source) && aliases.contains(destination),
                I::Portable(P::Drop { value }) => aliases.contains(value),
                _ => false,
            };
            let load = matches!(&entry.instruction,
                I::Portable(P::LoadField { object, destination, by_reference: false, .. })
                if aliases.contains(object) && scalar(body.value_type(*destination)));
            let phantom_drop = matches!(entry.instruction, I::Portable(P::Drop { .. }))
                && !effects.has_normal_actions();
            if !alias_op
                && !load
                && !phantom_drop
                && !scalar_instruction(entry, body, scalar_callees)
            {
                return None;
            }
            if !alias_op && effects.has_normal_actions() {
                return None;
            }
            if effects.release.is_some_and(
                |r| !matches!(r.source, OwnershipSource::Value(v) if aliases.contains(&v)),
            ) || effects.transfers.iter().any(|v| !aliases.contains(v))
            {
                return None;
            }
        }
        let mut invalid = false;
        block.terminator.clone().rewrite_values(|v| {
            if !scalar(body.value_type(v)) && !aliases.contains(&v) {
                // Empty ownership placeholders can cross joins, but cannot be
                // observed or returned (the result type above is scalar).
                if !matches!(body.value_type(v), NativeType::Opaque) {
                    invalid = true;
                }
            }
            v
        });
        if invalid {
            return None;
        }
    }
    Some(View {
        parameter: *parameter,
        aliases,
    })
}

pub(super) fn analyze(functions: &[NativeFunction], env: NativeIrEnvironment<'_>) -> Analysis {
    let mut scalar_callees = HashSet::new();
    for _ in 0..8 {
        let before = scalar_callees.len();
        for f in functions {
            if f.ir.captures.is_empty()
                && f.mutable_parameter_homes.is_empty()
                && f.ir.values.iter().copied().all(scalar)
                && f.ir
                    .blocks
                    .iter()
                    .map(|b| b.instructions.len())
                    .sum::<usize>()
                    <= 256
                && f.ir.blocks.iter().enumerate().all(|(bi, b)| {
                    b.instructions.iter().enumerate().all(|(ii, e)| {
                        !f.ownership()[bi][ii].has_normal_actions()
                            && scalar_instruction(e, &f.ir, &scalar_callees)
                    })
                })
            {
                scalar_callees.insert(f.instance.ir_function);
            }
        }
        if scalar_callees.len() == before {
            break;
        }
    }
    let mut candidates = HashMap::new();
    for f in functions {
        if let Some(view) = readonly(f, &env, &scalar_callees) {
            candidates.insert(f.instance.ir_function, view);
        }
    }
    let mut result = Analysis::default();
    for f in functions {
        let mut calls = Calls::default();
        let mut homes = super::optimization::addressable_homes(&f.ir);
        homes.extend(&f.mutable_parameter_homes);
        for (bi, block) in f.ir.blocks.iter().enumerate() {
            for (ii, entry) in block.instructions.iter().enumerate() {
                let ir::Instruction::Portable(Instruction::Move {
                    destination,
                    source,
                }) = entry.instruction
                else {
                    continue;
                };
                let effects = &f.ownership()[bi][ii];
                let Some(layout) = effects.retain_result else {
                    continue;
                };
                if effects.borrowed_result
                    || effects.store.is_some()
                    || effects.replacement.is_some()
                    || !effects.overwrites.is_empty()
                    || effects.retain_source.is_some()
                    || effects.release.is_some()
                    || !effects.transfers.is_empty()
                    || source == destination
                    || f.ir.value_type(source) != f.ir.value_type(destination)
                    || [source, destination].iter().any(|v| {
                        f.ir.values
                            .hint(v.index())
                            .is_some_and(|h| homes.contains(&h))
                    })
                {
                    continue;
                }
                // Arguments are fully evaluated before their snapshot is taken.
                // Accept only non-failing constants between the retain and call;
                // therefore no duplicate failure cleanup needs rewriting here.
                for ci in ii + 1..block.instructions.len().min(ii + 17) {
                    let call = &block.instructions[ci];
                    if let ir::Instruction::Call {
                        function: target,
                        arguments,
                        ..
                    } = &call.instruction
                    {
                        if let Some(view) = candidates.get(target) {
                            let effect = &f.ownership()[bi][ci];
                            if arguments.get(view.parameter) == Some(&destination)
                                && arguments.iter().filter(|v| **v == destination).count() == 1
                                && live_owner(effect, source, destination, layout)
                                && (result.bodies.contains_key(target) || result.bodies.len() < 16)
                            {
                                result.bodies.entry(*target).or_insert_with(|| View {
                                    parameter: view.parameter,
                                    aliases: view.aliases.clone(),
                                });
                                calls.retains.insert((bi, ii));
                                calls.targets.insert((bi, ci), (*target, ii));
                                calls.sources.insert((bi, ii), (source, destination));
                            }
                        }
                        break;
                    }
                    if f.ownership()[bi][ci].has_normal_actions()
                        || !matches!(call.instruction, ir::Instruction::Constant { .. })
                        || call.operands().contains(&destination)
                    {
                        break;
                    }
                }
            }
        }
        result.callers.insert(f.instance.ir_function, calls);
    }
    result
}

impl Analysis {
    pub(super) fn omit_placed(
        &mut self,
        placements: &HashMap<FunctionId, super::result_storage::Placement>,
        inline: &HashMap<FunctionId, super::inline_aggregates::Plan>,
        arenas: &HashMap<FunctionId, super::scope_arenas::Plan>,
    ) {
        let mut used = HashSet::new();
        for (id, calls) in &mut self.callers {
            calls.sources.retain(|_, (source, destination)| {
                [*source, *destination].iter().all(|v| {
                    !placements[id].is_trivial_stack(*v)
                        && !placements[id].stack_cleanup(OwnershipSource::Value(*v))
                        && !inline[id].is_stack(*v)
                        && !arenas[id].cleanup_in_place(OwnershipSource::Value(*v))
                })
            });
            calls
                .retains
                .retain(|site| calls.sources.contains_key(site));
            calls.targets.retain(|(block, _), (target, copy)| {
                let keep = calls.retains.contains(&(*block, *copy));
                if keep {
                    used.insert(*target);
                }
                keep
            });
        }
        self.bodies.retain(|id, _| used.contains(id));
    }
}

impl View {
    pub(super) fn release_elided(&self, effects: &OwnershipEffects) -> bool {
        effects.release.is_some_and(
            |r| matches!(r.source, OwnershipSource::Value(v) if self.aliases.contains(&v)),
        )
    }
    pub(super) fn apply(&self, effects: &mut OwnershipEffects) {
        let alias = |r: &Release| matches!(r.source, OwnershipSource::Value(v) if self.aliases.contains(&v));
        effects.retain_result = None;
        effects.release = None;
        effects.failure.releases.retain(|r| !alias(r));
        effects.dispatch_failure.releases.retain(|r| !alias(r));
        effects.failure_after_result.releases.retain(|r| !alias(r));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"
type Item { value: Int, text: String }
func scalar(value: Int) -> Int { value + 1 }
func observe(item: &Item, flag: Bool) -> Int {
    let value = branch { flag -> scalar(item.value) else -> item.value }
    item.value + value
}
func worker(item: Item) -> Int {
    let index = 0
    let total = 0
    while index < 2 {
        total = total + observe(item, index == 0)
        index = index + 1
    }
    total + item.value
}
func main() -> Int { worker(Item { value: 10, text: "owned" }) - 9 }
"#;

    #[test]
    fn borrowed_callees_elide_branch_releases_and_select_live_caller_owner() {
        let c = crate::compile(SOURCE).unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let analysis = analyze(&p.functions, p.environment());
        let observe = p.functions.iter().find(|f| f.ir.name == "observe").unwrap();
        let worker = p.functions.iter().find(|f| f.ir.name == "worker").unwrap();
        let view = &analysis.bodies[&observe.instance.ir_function];
        assert_eq!(view.parameter, 0);
        assert_eq!(
            analysis.callers[&worker.instance.ir_function].retains.len(),
            1
        );
        let mut removed = 0;
        let mut failures = 0;
        for effects in observe.ownership().iter().flatten() {
            removed += usize::from(view.release_elided(effects));
            let mut new = effects.clone();
            failures += new.failure.releases.len();
            view.apply(&mut new);
            assert!(new.failure.releases.is_empty());
        }
        assert!(removed > 0 && failures > 0);
        let physical = p.physical_ir().unwrap();
        let name = format!(
            "foster_borrow_{}_0",
            observe.instance.ir_function.into_raw().into_u32()
        );
        let borrowed = physical
            .functions
            .iter()
            .find(|f| {
                physical
                    .module
                    .declarations()
                    .get_function_decl(f.id)
                    .name
                    .as_deref()
                    == Some(&name)
            })
            .unwrap();
        let ordinary_name = format!(
            "foster_body_{}",
            observe.instance.ir_function.into_raw().into_u32()
        );
        let ordinary = physical
            .functions
            .iter()
            .find(|f| {
                physical
                    .module
                    .declarations()
                    .get_function_decl(f.id)
                    .name
                    .as_deref()
                    == Some(&ordinary_name)
            })
            .unwrap();
        let atomics = |f: &cranelift_codegen::ir::Function| {
            f.layout
                .blocks()
                .flat_map(|b| f.layout.block_insts(b))
                .filter(|i| f.dfg.insts[*i].opcode() == cranelift_codegen::ir::Opcode::AtomicRmw)
                .count()
        };
        assert!(atomics(&ordinary.body) > 0);
        assert_eq!(atomics(&borrowed.body), 0);
        assert!(super::super::callable_specialization::borrowed_inlineable(
            observe
        ));
        assert!(
            !physical.functions.iter().any(|f| {
                f.body
                    .layout
                    .blocks()
                    .flat_map(|b| f.body.layout.block_insts(b))
                    .any(|i| {
                        super::super::function_summaries::target(&f.body, i) == Some(borrowed.id)
                    })
            }),
            "proven bounded views should have no remaining private call"
        );
        assert_eq!(vm::run(&c).unwrap(), vm::Value::Integer(42));
    }

    #[test]
    fn borrowed_inlining_keeps_loop_and_growth_fallbacks() {
        for body in [
            "let index = 0\nlet total = 0\nwhile index < 2 {\ntotal = total + item.value\nindex = index + 1\n}\ntotal".to_string(),
            format!("let total = item.value\n{}\ntotal", "total = total + 1\n".repeat(40)),
        ] {
            let source = format!("type Item {{ value: Int, text: String }}\nfunc observe(item: &Item) -> Int {{ {body} }}\nfunc worker(item: Item) -> Int {{ let result = observe(item)\nresult + item.value - 21 }}\nfunc main() -> Int {{ worker(Item {{ value: 21, text: \"owned\" }}) }}");
            let c = crate::compile(&source).unwrap();
            let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
            let observe = p.functions.iter().find(|f| f.ir.name == "observe").unwrap();
            assert!(!super::super::callable_specialization::borrowed_inlineable(observe));
            let analysis = analyze(&p.functions, p.environment());
            assert!(analysis.bodies.contains_key(&observe.instance.ir_function));
            let physical = p.physical_ir().unwrap();
            let name = format!("foster_borrow_{}_0", observe.instance.ir_function.into_raw().into_u32());
            let id = physical.functions.iter().find(|f| physical.module.declarations()
                .get_function_decl(f.id).name.as_deref() == Some(&name)).unwrap().id;
            assert!(physical.functions.iter().any(|f| f.body.layout.blocks()
                .flat_map(|b| f.body.layout.block_insts(b))
                .any(|i| super::super::function_summaries::target(&f.body, i) == Some(id))));
        }
    }

    #[test]
    fn borrowed_callees_require_an_owner_beyond_the_argument_transfer() {
        let c = crate::compile(
            r#"
type Item { value: Int, text: String }
func observe(item: &Item) -> Int { item.value }
func main() -> Int {
    let item = Item { value: 42, text: "owned" }
    observe(item)
}
"#,
        )
        .unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let analysis = analyze(&p.functions, p.environment());
        let main = p.functions.iter().find(|f| f.ir.name == "main").unwrap();
        let calls = &analysis.callers[&main.instance.ir_function];
        let (&(block, index), &(_, copy)) = calls.targets.iter().next().unwrap();
        let (source, destination) = calls.sources[&(block, copy)];
        let layout = main.ownership()[block][copy].retain_result.unwrap();
        let mut effects = main.ownership()[block][index].clone();
        assert!(live_owner(&effects, source, destination, layout));
        effects
            .failure
            .releases
            .retain(|r| r.source != OwnershipSource::Value(source));
        assert!(!live_owner(&effects, source, destination, layout));
        assert_eq!(vm::run(&c).unwrap(), vm::Value::Integer(42));

        let c = crate::compile(
            r#"
type Item { value: Int, text: String }
func observe(item: &Item) -> String { item.text }
func main() -> String {
    let item = Item { value: 42, text: "owned" }
    let text = observe(item)
    assert(item.value == 42)
    text
}
"#,
        )
        .unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        assert!(analyze(&p.functions, p.environment()).bodies.is_empty());
    }

    #[test]
    fn borrowed_callees_reject_mutation_callbacks_and_managed_results() {
        for (signature, body, call) in [
            (
                "item: &Item",
                "item.value = 42\nitem.value",
                "observe(item)",
            ),
            (
                "item: &Item, action: &func() -> () [mut $captures]",
                "action()\nitem.value",
                "observe(item, action)",
            ),
        ] {
            let source = format!(
                "type Item {{ value: Int, text: String }}\nfunc observe({signature}) -> Int {{ {body} }}\nfunc main() -> Int {{ let item = Item {{ value: 42, text: \"owned\" }}\nlet action = () -> {{}}\nlet result = {call}\nresult + item.value - 42 }}"
            );
            let c = crate::compile(&source).unwrap();
            let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
            let analysis = analyze(&p.functions, p.environment());
            let f = p.functions.iter().find(|f| f.ir.name == "observe").unwrap();
            assert!(!analysis.bodies.contains_key(&f.instance.ir_function));
        }
        // Capturing the caller's binding makes its home externally replaceable.
        let c = crate::compile(
            r#"
type Item { value: Int, text: String }
func observe(item: &Item) -> Int { item.value }
func main() -> Int {
    let item = Item { value: 41, text: "owned" }
    let action = [& item] () -> { item.value = item.value + 1 }
    let before = observe(item)
    action()
    before + item.value - 41
}
"#,
        )
        .unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let analysis = analyze(&p.functions, p.environment());
        let main = p.functions.iter().find(|f| f.ir.name == "main").unwrap();
        assert!(
            analysis.callers[&main.instance.ir_function]
                .targets
                .is_empty()
        );
        assert_eq!(vm::run(&c).unwrap(), vm::Value::Integer(42));
    }
}
