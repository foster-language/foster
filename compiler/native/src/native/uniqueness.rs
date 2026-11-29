//! Physical record uniqueness through verified owner transfers and CFG joins.
//! Incoming ownership alone is not uniqueness. Every reachable predecessor must
//! prove a fact; retained aliases, publication and address-taking invalidate it.
use super::*;

#[derive(Default)]
pub(super) struct Plan {
    pub(super) copies: HashSet<(usize, usize)>,
    pub(super) calls: HashSet<(usize, usize, usize)>,
    pub(super) records: HashMap<(usize, usize), HashSet<ir::Value>>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct ResultProof {
    fresh: bool,
    parameters: HashSet<usize>,
}
pub(super) type Summaries = HashMap<FunctionId, ResultProof>;

pub(super) fn summaries(functions: &[NativeFunction], layouts: &LayoutRegistry) -> Summaries {
    let candidates = functions
        .iter()
        .filter(|f| record(f.ir.signature.result, layouts) && bounded(&f.ir))
        .map(|f| (f, super::rc_elision::extended_plan(f)))
        .collect::<Vec<_>>();
    let mut summaries = Summaries::new();
    // Start unknown: recursion cannot manufacture a result proof. Each round
    // only adds independently established facts. The bound loses precision only.
    for _ in 0..8 {
        let mut changed = false;
        for (f, transfers) in &candidates {
            let mut proof = summaries
                .get(&f.instance.ir_function)
                .cloned()
                .unwrap_or_default();
            if !proof.fresh {
                proof.fresh = analyze_flow(
                    &f.ir,
                    f.ownership(),
                    &f.mutable_parameter_homes,
                    layouts,
                    transfers,
                    &summaries,
                    None,
                )
                .1;
            }
            if !proof.fresh {
                for (index, parameter) in f.ir.parameters.iter().enumerate().take(4) {
                    if !proof.parameters.contains(&index)
                        && record(f.ir.value_type(*parameter), layouts)
                        && analyze_flow(
                            &f.ir,
                            f.ownership(),
                            &f.mutable_parameter_homes,
                            layouts,
                            transfers,
                            &summaries,
                            Some(*parameter),
                        )
                        .1
                    {
                        proof.parameters.insert(index);
                    }
                }
            }
            if summaries.get(&f.instance.ir_function) != Some(&proof) {
                summaries.insert(f.instance.ir_function, proof);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    summaries
}

#[cfg(test)]
pub(super) fn plan(
    prepared: &NativeFunction,
    layouts: &LayoutRegistry,
    transfers: &super::rc_elision::Plan,
) -> Plan {
    plan_with_calls(prepared, layouts, transfers, &Summaries::new())
}

pub(super) fn plan_with_calls(
    prepared: &NativeFunction,
    layouts: &LayoutRegistry,
    transfers: &super::rc_elision::Plan,
    summaries: &Summaries,
) -> Plan {
    plan_with_entry(prepared, layouts, transfers, summaries, None)
}

pub(super) fn plan_with_entry(
    prepared: &NativeFunction,
    layouts: &LayoutRegistry,
    transfers: &super::rc_elision::Plan,
    summaries: &Summaries,
    parameter: Option<usize>,
) -> Plan {
    if !prepared
        .ir
        .blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .any(|i| {
            matches!(
                i.instruction,
                ir::Instruction::Portable(ir::PortableInstruction::CopyOnWrite { .. })
                    | ir::Instruction::Call { .. }
            )
        })
    {
        return Plan::default();
    }
    analyze_flow(
        &prepared.ir,
        prepared.ownership(),
        &prepared.mutable_parameter_homes,
        layouts,
        transfers,
        summaries,
        parameter.and_then(|index| prepared.ir.parameters.get(index).copied()),
    )
    .0
}

fn record(ty: NativeType, layouts: &LayoutRegistry) -> bool {
    matches!(ty, NativeType::Object(layout)
        if matches!(layouts.get(layout).kind, LayoutKind::Record { .. }))
}
fn bounded(f: &ir::Function) -> bool {
    f.blocks.len() <= 128 && f.blocks.iter().map(|b| b.instructions.len()).sum::<usize>() <= 2048
}
fn edges(t: &ir::Terminator) -> Vec<(usize, &[ir::Value])> {
    match t {
        ir::Terminator::Jump { target, arguments } => vec![(target.0 as usize, arguments)],
        ir::Terminator::Branch {
            then_target,
            then_arguments,
            else_target,
            else_arguments,
            ..
        } => vec![
            (then_target.0 as usize, then_arguments),
            (else_target.0 as usize, else_arguments),
        ],
        _ => Vec::new(),
    }
}

#[cfg(test)]
fn analyze(
    function: &ir::Function,
    ownership: &[Vec<OwnershipEffects>],
    mutable_parameter_homes: &HashSet<u16>,
    layouts: &LayoutRegistry,
    transfers: &super::rc_elision::Plan,
) -> Plan {
    analyze_flow(
        function,
        ownership,
        mutable_parameter_homes,
        layouts,
        transfers,
        &Summaries::new(),
        None,
    )
    .0
}

fn analyze_flow(
    function: &ir::Function,
    ownership: &[Vec<OwnershipEffects>],
    mutable_parameter_homes: &HashSet<u16>,
    layouts: &LayoutRegistry,
    transfers: &super::rc_elision::Plan,
    summaries: &Summaries,
    input: Option<ir::Value>,
) -> (Plan, bool) {
    use ir::{Instruction as I, PortableInstruction as P};
    let addressable = super::optimization::addressable_homes(function);
    let eligible = |value: ir::Value| {
        record(function.value_type(value), layouts)
            && !function
                .values
                .hint(value.index())
                .is_some_and(|h| addressable.contains(&h) || mutable_parameter_homes.contains(&h))
    };
    let scalar = |value: ir::Value| {
        matches!(
            function.value_type(value),
            NativeType::Unit
                | NativeType::Bool
                | NativeType::Int
                | NativeType::Float
                | NativeType::CodePoint
                | NativeType::Byte
        )
    };
    let flow = bounded(function);
    let n = function.blocks.len();
    let entry_block = function.entry.0 as usize;
    let mut reachable = HashSet::new();
    let mut pending = vec![entry_block];
    while let Some(b) = pending.pop() {
        if reachable.insert(b) {
            pending.extend(edges(&function.blocks[b].terminator).iter().map(|e| e.0));
        }
    }
    let mut predecessors = vec![Vec::new(); n];
    for &b in &reachable {
        for (target, args) in edges(&function.blocks[b].terminator) {
            predecessors[target].push((b, args));
        }
    }
    let universe = if flow {
        function
            .blocks
            .iter()
            .flat_map(|b| {
                b.parameters
                    .iter()
                    .copied()
                    .chain(b.instructions.iter().flat_map(|i| i.destinations()))
            })
            .chain(function.parameters.iter().copied())
            .filter(|v| eligible(*v))
            .collect::<HashSet<_>>()
    } else {
        HashSet::new()
    };
    let mut outgoing = vec![universe; n];
    let edge_state = |state: &HashSet<ir::Value>, target: usize, args: &[ir::Value]| {
        let parameters = &function.blocks[target].parameters;
        let mut next = state.clone();
        for p in parameters {
            next.remove(p);
        }
        for arg in args {
            next.remove(arg);
        }
        for (p, arg) in parameters.iter().zip(args) {
            if eligible(*p) && state.contains(arg) && args.iter().filter(|v| *v == arg).count() == 1
            {
                next.insert(*p);
            }
        }
        next
    };
    // Standard forward must-analysis: top is safe only for non-entry blocks.
    // The explicit entry edge is always included, even if the entry has a backedge.
    // Any unsupported size/convergence case falls back to block-local proofs.
    let mut converged = !flow;
    let mut final_plan = Plan::default();
    let mut result_unique = false;
    for _ in 0..if flow {
        n.saturating_mul(4).clamp(4, 512)
    } else {
        1
    } {
        let mut changed = false;
        let mut plan = Plan::default();
        let mut all_returns = true;
        let mut has_return = false;
        for (bi, block) in function.blocks.iter().enumerate() {
            if !reachable.contains(&bi) {
                continue;
            }
            let mut unique = if !flow {
                HashSet::new()
            } else {
                let mut incoming = predecessors[bi]
                    .iter()
                    .map(|(p, args)| edge_state(&outgoing[*p], bi, args));
                let mut state = if bi == entry_block {
                    let mut seed = HashSet::new();
                    if let Some(value) = input.filter(|v| eligible(*v)) {
                        seed.insert(value);
                    }
                    edge_state(&seed, bi, &function.entry_arguments)
                } else {
                    incoming.next().unwrap_or_default()
                };
                for other in incoming {
                    state.retain(|v| other.contains(v));
                }
                state
            };
            for (ii, entry) in block.instructions.iter().enumerate() {
                let effects = &ownership[bi][ii];
                for release in &effects.overwrites {
                    if let OwnershipSource::Value(value) = release.source {
                        unique.remove(&value);
                    }
                }
                if flow
                    && unique.len() <= 16
                    && !unique.is_empty()
                    && matches!(
                        &entry.instruction,
                        I::Portable(P::LoadField { .. } | P::StoreField { .. })
                            | I::Call { .. }
                            | I::RuntimeCall { .. }
                    )
                {
                    plan.records.insert((bi, ii), unique.clone());
                }
                match &entry.instruction {
                    I::Portable(P::MakeRecord { destination, .. }) => {
                        for operand in entry.operands() {
                            unique.remove(&operand);
                        }
                        if eligible(*destination) && !effects.borrowed_result {
                            unique.insert(*destination);
                        }
                    }
                    I::Portable(P::CopyOnWrite {
                        destination,
                        source,
                    }) if eligible(*source)
                        && eligible(*destination)
                        && !effects.borrowed_result =>
                    {
                        if unique.remove(source) {
                            plan.copies.insert((bi, ii));
                        }
                        unique.insert(*destination);
                    }
                    I::Portable(P::Move {
                        destination,
                        source,
                    }) if transfers.retain_elided(bi, ii) && eligible(*destination) => {
                        if unique.remove(source) {
                            unique.insert(*destination);
                        }
                    }
                    I::Portable(P::MoveOut {
                        destination,
                        source,
                        by_reference: false,
                    }) if eligible(*destination) => {
                        if unique.remove(source) {
                            unique.insert(*destination);
                        }
                    }
                    I::Call {
                        destination,
                        function: callee,
                        arguments,
                        ..
                    } => {
                        for (parameter, arg) in arguments.iter().enumerate().take(4) {
                            if unique.contains(arg)
                                && effects.transfers.contains(arg)
                                && arguments.iter().filter(|other| *other == arg).count() == 1
                            {
                                plan.calls.insert((bi, ii, parameter));
                            }
                        }
                        let proven = summaries.get(callee).is_some_and(|proof| {
                            proof.fresh
                                || proof.parameters.iter().any(|index| {
                                    arguments.get(*index).is_some_and(|arg| {
                                        unique.contains(arg) && effects.transfers.contains(arg)
                                    })
                                })
                        });
                        for operand in entry.operands() {
                            unique.remove(&operand);
                        }
                        if proven && eligible(*destination) && !effects.borrowed_result {
                            unique.insert(*destination);
                        }
                    }
                    I::Portable(P::LoadField {
                        destination,
                        by_reference: false,
                        ..
                    }) if scalar(*destination) => {}
                    I::Portable(P::StoreField { source, .. }) if scalar(*source) => {}
                    _ => {
                        for operand in entry.operands() {
                            unique.remove(&operand);
                        }
                    }
                }
            }
            if let ir::Terminator::Return(value) = block.terminator {
                has_return = true;
                all_returns &= unique.contains(&value);
            }
            if outgoing[bi] != unique {
                outgoing[bi] = unique;
                changed = true;
            }
        }
        final_plan = plan;
        result_unique = has_return && all_returns;
        if !changed || !flow {
            converged = true;
            break;
        }
    }
    if !converged {
        // A failed fixed point must authorize nothing, including summaries.
        return (Plan::default(), false);
    }
    (final_plan, result_unique)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_call_proof_is_invalidated_by_a_retained_physical_alias() {
        let c = crate::compile(
            r#"
type Item { value: Int, text: String }
func bump(item: Item) -> Item { item.value = 42
    move item }
func main() -> Int { let item = Item { value: 0, text: "owned" }
    let next = bump(move item)
    next.value }
"#,
        )
        .unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let f = p.functions.iter().find(|f| f.ir.name == "main").unwrap();
        let transfers = super::super::rc_elision::extended_plan(f);
        let summaries = summaries(&p.functions, &p.layouts);
        let original = plan_with_calls(f, &p.layouts, &transfers, &summaries);
        let &(block, index, parameter) = original.calls.iter().next().unwrap();
        let ir::Instruction::Call { arguments, .. } =
            &f.ir.blocks[block].instructions[index].instruction
        else {
            unreachable!()
        };
        let source = arguments[parameter];
        let NativeType::Object(layout) = f.ir.value_type(source) else {
            unreachable!()
        };
        let mut body = f.ir.clone();
        let mut values = body.values.clone().into_builder();
        let alias = values.allocate(body.value_type(source), None);
        body.values = values.finish();
        let mut entry = body.blocks[block].instructions[index].clone();
        entry.instruction = ir::Instruction::Portable(ir::PortableInstruction::Move {
            destination: alias,
            source,
        });
        body.blocks[block].instructions.insert(index, entry);
        let mut ownership = f.ownership().to_vec();
        ownership[block].insert(
            index,
            OwnershipEffects {
                retain_result: Some(layout),
                ..Default::default()
            },
        );
        let (plan, _) = analyze_flow(
            &body,
            &ownership,
            &f.mutable_parameter_homes,
            &p.layouts,
            &transfers,
            &summaries,
            None,
        );
        assert!(!plan.calls.contains(&(block, index + 1, parameter)));
    }

    fn check(source: &str, minimum: usize) {
        let compilation = crate::compile(source).unwrap();
        let prepared =
            prepare_with_options(&compilation, CompileOptions { optimize: true }).unwrap();
        let mut count = 0;
        let summaries = summaries(&prepared.functions, &prepared.layouts);
        for function in &prepared.functions {
            let transfers = super::super::rc_elision::extended_plan(function);
            let plan = plan_with_calls(function, &prepared.layouts, &transfers, &summaries);
            count += plan.copies.len();
            for &(bi, ii) in &plan.copies {
                assert!(matches!(
                    function.ir.blocks[bi].instructions[ii].instruction,
                    ir::Instruction::Portable(ir::PortableInstruction::CopyOnWrite { .. })
                ));
            }
        }
        assert!(
            count >= minimum,
            "expected at least {minimum} unique sites, got {count}\n{}",
            prepared.emit_ir()
        );
        assert_eq!(vm::run(&compilation).unwrap(), vm::Value::Integer(42));
    }

    #[test]
    fn fresh_managed_records_and_owned_transfers_skip_cow() {
        check(
            r#"
type Item { value: Int, text: String }
func main() -> Int {
    let item = Item { value: 20, text: "owned" }
    item.value = 21
    let next = move item
    next.value = 42
    next.value
}
"#,
            2,
        );
    }

    #[test]
    fn checked_cow_reestablishes_uniqueness_after_unknown_input() {
        check(
            r#"
type Item { value: Int, text: String }
func make() -> Item { Item { value: 20, text: "owned" } }
func main() -> Int {
    let item = make()
    item.value = 21
    item.value = 42
    item.value
}
"#,
            1,
        );
    }

    #[test]
    fn address_taken_records_keep_checks() {
        let compilation = crate::compile(
            r#"
type Item { value: Int, text: String }
func update(item: &Item) -> () { item.value = 42 }
func main() -> Int {
    let item = Item { value: 20, text: "owned" }
    update(item)
    item.value
}
"#,
        )
        .unwrap();
        let prepared =
            prepare_with_options(&compilation, CompileOptions { optimize: true }).unwrap();
        for function in &prepared.functions {
            let transfers = super::super::rc_elision::extended_plan(function);
            assert!(
                plan(function, &prepared.layouts, &transfers)
                    .copies
                    .is_empty(),
                "{}",
                prepared.emit_ir()
            );
        }
    }

    #[test]
    fn uniqueness_removes_physical_counter_checks() {
        let compilation = crate::compile(include_str!(
            "../../../../benchmarks/native_runtime/record_unique.fos"
        ))
        .unwrap();
        let options = CompileOptions { optimize: true };
        let prepared = prepare_with_options(&compilation, options).unwrap();
        let before = super::super::physical::without_uniqueness(&prepared, options).unwrap();
        let after = prepared.physical_ir().unwrap();
        let atomics = |program: &PhysicalProgram| {
            program
                .functions()
                .iter()
                .map(|f| {
                    f.ir()
                        .layout
                        .blocks()
                        .flat_map(|b| f.ir().layout.block_insts(b))
                        .filter(|&i| {
                            f.ir().dfg.insts[i].opcode()
                                == cranelift_codegen::ir::Opcode::AtomicLoad
                        })
                        .count()
                })
                .sum::<usize>()
        };
        assert!(
            atomics(&after) < atomics(&before),
            "before={} after={}",
            atomics(&before),
            atomics(&after)
        );
    }

    #[test]
    fn retained_alias_invalidates_a_previously_unique_record() {
        let compilation = crate::compile(include_str!(
            "../../../../benchmarks/native_runtime/record_unique.fos"
        ))
        .unwrap();
        let prepared =
            prepare_with_options(&compilation, CompileOptions { optimize: true }).unwrap();
        let function = prepared
            .functions
            .iter()
            .find(|f| f.ir.name == "main")
            .unwrap();
        let transfers = super::super::rc_elision::extended_plan(function);
        let original = plan(function, &prepared.layouts, &transfers);
        let &(bi, ii) = original.copies.iter().min().unwrap();
        let ir::Instruction::Portable(ir::PortableInstruction::CopyOnWrite { source, .. }) =
            function.ir.blocks[bi].instructions[ii].instruction
        else {
            unreachable!()
        };
        let mut ir = function.ir.clone();
        let mut values = ir.values.clone().into_builder();
        let alias = values.allocate(ir.value_type(source), None);
        ir.values = values.finish();
        let mut copy = ir.blocks[bi].instructions[ii].clone();
        copy.instruction = ir::Instruction::Portable(ir::PortableInstruction::Move {
            destination: alias,
            source,
        });
        ir.blocks[bi].instructions.insert(ii, copy);
        let mut ownership = function.ownership().to_vec();
        let NativeType::Object(layout) = ir.value_type(source) else {
            unreachable!()
        };
        ownership[bi].insert(
            ii,
            OwnershipEffects {
                retain_result: Some(layout),
                ..Default::default()
            },
        );
        let result = analyze(
            &ir,
            &ownership,
            &function.mutable_parameter_homes,
            &prepared.layouts,
            &transfers,
        );
        assert!(
            !result.copies.contains(&(bi, ii + 1)),
            "a retained physical alias requires detachment"
        );
    }

    #[test]
    fn uniqueness_follows_a_fresh_owner_through_a_loop_back_edge() {
        let compilation = crate::compile(
            r#"
type Item { value: Int, text: String }
func main() -> Int {
    let item = Item { value: 20, text: "owned" }
    let index = 0
    while index < 2 {
        item.value = 42
        index = index + 1
    }
    item.value
}
"#,
        )
        .unwrap();
        let prepared =
            prepare_with_options(&compilation, CompileOptions { optimize: true }).unwrap();
        let mut removed = 0;
        for function in &prepared.functions {
            let transfers = super::super::rc_elision::extended_plan(function);
            removed += plan(function, &prepared.layouts, &transfers).copies.len();
        }
        assert!(removed > 0, "{}", prepared.emit_ir());
    }
    #[test]
    fn uniqueness_crosses_branches_and_owned_identity_calls() {
        check(
            r#"
type Item { value: Int, text: String }
func forward(item: Item) -> Item { move item }
func main() -> Int {
    let item = Item { value: 20, text: "owned" }
    if item.value == 20 { item.value = 21 }
    item = forward(move item)
    item.value = 42
    item.value
}
"#,
            2,
        );
    }

    #[test]
    fn uniqueness_unknown_entry_is_not_proven_by_its_own_backedge() {
        let c = crate::compile(
            r#"
type Item { value: Int, text: String }
func update(item: Item) -> Item {
    let index = 0
    while index < 2 {
        item.value = item.value + 1
        index = index + 1
    }
    move item
}
func main() -> Int { let item = update(Item { value: 40, text: "owned" })
    item.value }
"#,
        )
        .unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let f = p.functions.iter().find(|f| f.ir.name == "update").unwrap();
        let transfers = super::super::rc_elision::extended_plan(f);
        assert!(
            plan(f, &p.layouts, &transfers).copies.is_empty(),
            "{}",
            p.emit_ir()
        );
        assert_eq!(vm::run(&c).unwrap(), vm::Value::Integer(42));
    }

    #[test]
    fn uniqueness_call_summaries_require_actual_ownership_transfers() {
        let c = crate::compile(
            r#"
type Item { value: Int, text: String }
func forward(item: Item) -> Item { move item }
func main() -> Int { let item = Item { value: 41, text: "owned" }
    item = forward(move item)
    item.value = 42
    item.value }
"#,
        )
        .unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let summaries = summaries(&p.functions, &p.layouts);
        let forward = p.functions.iter().find(|f| f.ir.name == "forward").unwrap();
        let proof = &summaries[&forward.instance.ir_function];
        assert!(
            !proof.fresh && proof.parameters.contains(&0),
            "{}",
            p.emit_ir()
        );
        let f = p.functions.iter().find(|f| f.ir.name == "main").unwrap();
        let transfers = super::super::rc_elision::extended_plan(f);
        let enabled = plan_with_calls(f, &p.layouts, &transfers, &summaries);
        let disabled = plan(f, &p.layouts, &transfers);
        assert!(
            enabled.copies.len() > disabled.copies.len(),
            "{}",
            p.emit_ir()
        );
        let mut ownership = f.ownership().to_vec();
        for block in &mut ownership {
            for site in block {
                site.transfers.clear();
            }
        }
        let rejected = analyze_flow(
            &f.ir,
            &ownership,
            &f.mutable_parameter_homes,
            &p.layouts,
            &transfers,
            &summaries,
            None,
        )
        .0;
        assert!(rejected.copies.len() < enabled.copies.len());
    }
    #[test]
    fn uniqueness_join_rejects_an_alias_on_only_one_incoming_path() {
        let c = crate::compile(
            r#"
type Item { value: Int, text: String }
func choose(flag: Bool) -> Int {
    let item = Item { value: 10, text: "owned" }
    let other = Item { value: 0, text: "other" }
    let alias = branch { flag -> & item else -> & other }
    item.value = 42
    assert(alias.value == branch { flag -> 42 else -> 0 })
    item.value
}
func main() -> Int { assert(choose(true) == 42)
    choose(false) }
"#,
        )
        .unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let f = p.functions.iter().find(|f| f.ir.name == "choose").unwrap();
        let transfers = super::super::rc_elision::extended_plan(f);
        assert!(
            plan(f, &p.layouts, &transfers).copies.is_empty(),
            "{}",
            p.emit_ir()
        );
        assert_eq!(vm::run(&c).unwrap(), vm::Value::Integer(42));
    }
    #[test]
    fn uniqueness_size_limit_keeps_the_block_local_fallback() {
        let c = crate::compile(
            r#"
type Item { value: Int, text: String }
func main() -> Int {
    let item = Item { value: 40, text: "owned" }
    let index = 0
    while index < 2 {
        item.value = item.value + 1
        index = index + 1
    }
    item.value
}
"#,
        )
        .unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let f = p.functions.iter().find(|f| f.ir.name == "main").unwrap();
        let transfers = super::super::rc_elision::extended_plan(f);
        assert!(!plan(f, &p.layouts, &transfers).copies.is_empty());
        let mut ir = f.ir.clone();
        let mut ownership = f.ownership().to_vec();
        while ir.blocks.len() <= 128 {
            ir.blocks.push(ir::BlockData {
                parameters: Vec::new(),
                instructions: Vec::new(),
                terminator: ir::Terminator::Unreachable,
                terminator_span: 0..0,
            });
            ownership.push(Vec::new());
        }
        let limited = analyze(
            &ir,
            &ownership,
            &f.mutable_parameter_homes,
            &p.layouts,
            &transfers,
        );
        assert!(limited.copies.is_empty());
    }
}
