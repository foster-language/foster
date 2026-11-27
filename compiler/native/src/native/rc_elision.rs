//! Transfer an existing owner through a copy/drop pair rather than adjusting its
//! count. Optimized lowering can cross a bounded run of non-failing scalar work.
//! Calls, memory accesses, polls and destructors remain barriers.
use super::*;

#[derive(Default)]
pub(super) struct Plan {
    retain: HashSet<(usize, usize)>,
    release: HashSet<(usize, usize)>,
}

pub(super) fn plan(prepared: &NativeFunction) -> Plan {
    plan_impl(prepared, false)
}

pub(super) fn extended_plan(prepared: &NativeFunction) -> Plan {
    plan_impl(prepared, true)
}

// These instructions neither observe ownership nor fail. In particular, checked
// arithmetic, memory accesses, writes, polls and even unrelated drops are barriers.
fn transparent(
    entry: &ir::SpannedInstruction,
    function: &ir::Function,
    addressable: &HashSet<u16>,
) -> bool {
    let scalar = |v: ir::Value| {
        matches!(
            function.value_type(v),
            NativeType::Unit
                | NativeType::Bool
                | NativeType::Int
                | NativeType::Float
                | NativeType::Byte
                | NativeType::CodePoint
        )
    };
    entry
        .operands()
        .into_iter()
        .chain(entry.destinations())
        .all(|v| {
            scalar(v)
                && !function
                    .values
                    .hint(v.index())
                    .is_some_and(|h| addressable.contains(&h))
        })
        && matches!(
            entry.instruction,
            ir::Instruction::Constant { .. }
                | ir::Instruction::Portable(Instruction::Move { .. })
                | ir::Instruction::Unary {
                    operator: UnaryOp::Not,
                    ..
                }
                | ir::Instruction::Binary {
                    operator: BinaryOp::Equal
                        | BinaryOp::NotEqual
                        | BinaryOp::Less
                        | BinaryOp::LessEqual
                        | BinaryOp::Greater
                        | BinaryOp::GreaterEqual,
                    ..
                }
        )
}

fn plan_impl(prepared: &NativeFunction, extended: bool) -> Plan {
    analyze(&prepared.ir, prepared.ownership(), extended)
}

fn analyze(function: &ir::Function, ownership: &[Vec<OwnershipEffects>], extended: bool) -> Plan {
    let addressable = super::optimization::addressable_homes(function);
    let mut uses = HashMap::<ir::Value, usize>::new();
    for block in &function.blocks {
        for entry in &block.instructions {
            for value in entry.operands() {
                *uses.entry(value).or_default() += 1;
            }
        }
        block.terminator.clone().rewrite_values(|value| {
            *uses.entry(value).or_default() += 1;
            value
        });
    }
    let mut result = Plan::default();
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (index, entry) in block.instructions.iter().enumerate() {
            let ir::Instruction::Portable(Instruction::Move {
                destination,
                source,
            }) = entry.instruction
            else {
                continue;
            };
            let copy = &ownership[block_index][index];
            if copy.retain_result.is_none()
                || copy.borrowed_result
                || copy.store.is_some()
                || copy.replacement.is_some()
                || !copy.overwrites.is_empty()
                || copy.retain_source.is_some()
                || copy.release.is_some()
                || !copy.transfers.is_empty()
            {
                continue;
            }
            let limit = if extended { 32 } else { 1 };
            let Some(drop_index) = (index + 1..block.instructions.len().min(index + 1 + limit))
                .find(|&site| {
                    ownership[block_index][site].has_normal_actions()
                        || !transparent(&block.instructions[site], function, &addressable)
                })
            else {
                continue;
            };
            let ir::Instruction::Portable(Instruction::Drop { value }) =
                block.instructions[drop_index].instruction
            else {
                continue;
            };
            if source != value
                || source == destination
                || uses.get(&source) != Some(&2)
                || function.value_type(source) != function.value_type(destination)
                || [source, destination].iter().any(|v| {
                    function
                        .values
                        .hint(v.index())
                        .is_some_and(|h| addressable.contains(&h))
                })
            {
                continue;
            }
            let drop = &ownership[block_index][drop_index];
            if let Some(release) = drop.release {
                if release.source == OwnershipSource::Value(source)
                    && Some(release.layout) == copy.retain_result
                    && !drop
                        .failure
                        .releases
                        .iter()
                        .any(|r| r.source == OwnershipSource::Value(source))
                {
                    result.retain.insert((block_index, index));
                    result.release.insert((block_index, drop_index));
                }
            }
        }
    }
    result
}

impl Plan {
    pub(super) fn retain_elided(&self, block: usize, index: usize) -> bool {
        self.retain.contains(&(block, index))
    }
    pub(super) fn release_elided(&self, block: usize, index: usize) -> bool {
        self.release.contains(&(block, index))
    }
    pub(super) fn apply(&self, block: usize, index: usize, effects: &mut OwnershipEffects) {
        if self.retain.contains(&(block, index)) {
            effects.retain_result = None;
        }
        if self.release.contains(&(block, index)) {
            effects.release = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separated_pairs_cross_scalar_constants_but_not_drops_or_polls() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/byte_span_copy.fos"
        ))
        .unwrap();
        let prepared =
            prepare_with_options(&compilation, CompileOptions { optimize: true }).unwrap();
        let function = prepared
            .functions
            .iter()
            .find(|f| !plan(f).retain.is_empty())
            .unwrap();
        let (bi, ii) = *plan(function).retain.iter().next().unwrap();
        let mut ir = function.ir.clone();
        let mut ownership = function.ownership().to_vec();
        let mut values = ir.values.clone().into_builder();
        let scalar = values.allocate(NativeType::Int, None);
        ir.values = values.finish();
        let mut constant = ir.blocks[bi].instructions[ii].clone();
        constant.instruction = ir::Instruction::Constant {
            destination: scalar,
            value: ir::Constant::Integer(7),
        };
        ir.blocks[bi].instructions.insert(ii + 1, constant.clone());
        ownership[bi].insert(ii + 1, OwnershipEffects::default());
        let extended = analyze(&ir, &ownership, true);
        assert!(extended.retain.contains(&(bi, ii)));
        assert!(extended.release.contains(&(bi, ii + 2)));
        assert!(!analyze(&ir, &ownership, false).retain.contains(&(bi, ii)));

        // Scalar definitions can still replace managed homes and run cleanup.
        ownership[bi][ii + 1]
            .overwrites
            .push(function.ownership()[bi][ii + 1].release.unwrap());
        assert!(!analyze(&ir, &ownership, true).retain.contains(&(bi, ii)));
        ownership[bi][ii + 1].overwrites.clear();

        constant.instruction = ir::Instruction::Portable(Instruction::Drop { value: scalar });
        ir.blocks[bi].instructions.insert(ii + 2, constant);
        ownership[bi].insert(ii + 2, OwnershipEffects::default());
        assert!(!analyze(&ir, &ownership, true).retain.contains(&(bi, ii)));
        let mut values = ir.values.clone().into_builder();
        let sum = values.allocate(NativeType::Int, None);
        ir.values = values.finish();
        ir.blocks[bi].instructions[ii + 2].instruction = ir::Instruction::Binary {
            destination: sum,
            operator: BinaryOp::Add,
            left: scalar,
            right: scalar,
        };
        assert!(
            !analyze(&ir, &ownership, true).retain.contains(&(bi, ii)),
            "checked arithmetic must retain failure cleanup for both owners"
        );
        let poll = function
            .ir
            .blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .find(|e| {
                matches!(
                    e.instruction,
                    ir::Instruction::RuntimeCall {
                        helper: abi::CANCELLATION_POINT,
                        ..
                    }
                )
            })
            .unwrap()
            .clone();
        ir.blocks[bi].instructions[ii + 2] = poll;
        assert!(!analyze(&ir, &ownership, true).retain.contains(&(bi, ii)));
    }

    #[test]
    fn adjacent_owned_copy_drop_pairs_transfer_tokens_without_crossing_effects() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/byte_span_copy.fos"
        ))
        .unwrap();
        let prepared =
            prepare_with_options(&compilation, CompileOptions { optimize: true }).unwrap();
        let mut count = 0;
        for function in &prepared.functions {
            let plan = plan(function);
            for (block, index) in &plan.retain {
                assert!(plan.release.contains(&(*block, index + 1)));
                let source = match function.ir.blocks[*block].instructions[*index].instruction {
                    ir::Instruction::Portable(Instruction::Move { source, .. }) => source,
                    _ => panic!("elision must start at an identity copy"),
                };
                assert!(
                    matches!(function.ir.blocks[*block].instructions[index+1].instruction,
                    ir::Instruction::Portable(Instruction::Drop {value}) if value==source)
                );
                count += 1;
            }
        }
        assert!(
            count > 0,
            "fixture must exercise balanced ownership transfers"
        );
    }
}
