//! Block-local physical uniqueness, independent of source ownership or group names.
//! Only fresh records and successful owned COW results establish uniqueness.
//! Any unreviewed use forgets it; facts never flow across CFG edges.
use super::*;

#[derive(Default)]
pub(super) struct Plan {
    pub(super) copies: HashSet<(usize, usize)>,
}

pub(super) fn plan(
    prepared: &NativeFunction,
    layouts: &LayoutRegistry,
    transfers: &super::rc_elision::Plan,
) -> Plan {
    analyze(
        &prepared.ir,
        prepared.ownership(),
        &prepared.mutable_parameter_homes,
        layouts,
        transfers,
    )
}

fn analyze(
    function: &ir::Function,
    ownership: &[Vec<OwnershipEffects>],
    mutable_parameter_homes: &HashSet<u16>,
    layouts: &LayoutRegistry,
    transfers: &super::rc_elision::Plan,
) -> Plan {
    use ir::{Instruction as I, PortableInstruction as P};
    if !function
        .blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .any(|e| matches!(e.instruction, I::Portable(P::CopyOnWrite { .. })))
    {
        return Plan::default();
    }
    let addressable = super::optimization::addressable_homes(function);
    let eligible = |value: ir::Value| {
        matches!(function.value_type(value), NativeType::Object(layout)
            if matches!(layouts.get(layout).kind, LayoutKind::Record { .. }))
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
    let mut plan = Plan::default();
    for (bi, block) in function.blocks.iter().enumerate() {
        let mut unique = HashSet::new();
        for (ii, entry) in block.instructions.iter().enumerate() {
            let effects = &ownership[bi][ii];
            // Replacement can destroy a previous SSA owner sharing this home.
            for release in &effects.overwrites {
                if let OwnershipSource::Value(value) = release.source {
                    unique.remove(&value);
                }
            }
            match &entry.instruction {
                I::Portable(P::MakeRecord { destination, .. }) => {
                    // Storing an owner in another object publishes an alias.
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
                }) if eligible(*source) && eligible(*destination) && !effects.borrowed_result => {
                    if unique.remove(source) {
                        plan.copies.insert((bi, ii));
                    }
                    // The checked path either retains a count-one object or
                    // detaches into a new count-one record. Both replace source.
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
                I::Portable(P::LoadField {
                    destination,
                    by_reference: false,
                    ..
                }) if scalar(*destination) => {}
                I::Portable(P::StoreField { source, .. }) if scalar(*source) => {}
                _ => {
                    // Includes retained copies, calls, captures, borrows,
                    // managed field accesses and opaque representation changes.
                    for operand in entry.operands() {
                        unique.remove(&operand);
                    }
                }
            }
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(source: &str, minimum: usize) {
        let compilation = crate::compile(source).unwrap();
        let prepared =
            prepare_with_options(&compilation, CompileOptions { optimize: true }).unwrap();
        let mut count = 0;
        for function in &prepared.functions {
            let transfers = super::super::rc_elision::extended_plan(function);
            let plan = plan(function, &prepared.layouts, &transfers);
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
    fn uniqueness_is_not_assumed_across_a_loop_back_edge() {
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
        for function in &prepared.functions {
            let transfers = super::super::rc_elision::extended_plan(function);
            assert!(
                plan(function, &prepared.layouts, &transfers)
                    .copies
                    .is_empty()
            );
        }
    }
}
