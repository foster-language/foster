//! Transfer an existing owner through an adjacent copy/drop pair, rather than
//! incrementing and decrementing its count. No call, write, poll or destructor
//! can occur between the two sites, and the original SSA name dies at the drop.
use super::*;

#[derive(Default)]
pub(super) struct Plan {
    retain: HashSet<(usize, usize)>,
    release: HashSet<(usize, usize)>,
}

pub(super) fn plan(prepared: &NativeFunction) -> Plan {
    let function = &prepared.ir;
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
        for (index, pair) in block.instructions.windows(2).enumerate() {
            let ir::Instruction::Portable(Instruction::Move {
                destination,
                source,
            }) = pair[0].instruction
            else {
                continue;
            };
            let ir::Instruction::Portable(Instruction::Drop { value }) = pair[1].instruction else {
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
            let copy = &prepared.ownership()[block_index][index];
            let drop = &prepared.ownership()[block_index][index + 1];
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
                    result.release.insert((block_index, index + 1));
                }
            }
        }
    }
    result
}

impl Plan {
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
