//! Bounded invocation-scope arenas for fixed-size records. Eligibility follows
//! verified storage roots and their moves/projections, never physical pointer
//! resemblance. All uses must remain within one block; no region is exposed to
//! a call or CFG edge. Cleanup changes only the backing storage deallocation.
use super::*;

const MAX_RECORD_BYTES: u32 = 4096;
const MAX_ARENA_BYTES: u32 = 16384;

pub(super) struct Slot {
    pub constructor: ir::Value,
    pub layout: LayoutId,
    pub offset: u32,
}

#[derive(Default)]
pub(super) struct Plan {
    pub size: u32,
    pub align: u16,
    pub slots: Vec<Slot>,
    values: HashSet<ir::Value>,
    homes: HashSet<u16>,
}

impl Plan {
    pub fn analyze(
        function: &NativeFunction,
        layouts: NativeLayouts<'_>,
        inline: &super::inline_aggregates::Plan,
    ) -> Self {
        let body = &function.ir;
        let places = &function.storage_places;
        let mut plan = Self::default();
        for (block_index, block) in body.blocks.iter().enumerate() {
            for (index, entry) in block.instructions.iter().enumerate() {
                let ir::Instruction::Portable(Instruction::MakeRecord {
                    destination: root,
                    fields: initialized,
                    ..
                }) = &entry.instruction
                else {
                    continue;
                };
                let NativeType::Object(layout) = body.value_type(*root) else {
                    continue;
                };
                let Some(place) = places.place(*root) else {
                    continue;
                };
                // Incoming groups and ABI-created temporaries do not establish
                // invocation-local ownership. Physical hints must still agree
                // with the verified source identity after legalization.
                if places.borrowed().contains(&place)
                    || places.references().contains_key(&place)
                    || body.values.hint(root.index()) != Some(place.storage_hint())
                    || inline.is_stack(*root)
                    || layouts.cleanup_plan(layout).requires_complete_item()
                    || !function.ownership()[block_index][index]
                        .overwrites
                        .is_empty()
                {
                    continue;
                }
                let physical = layouts.physical.get(layout);
                let PhysicalKind::Record { fields, .. } = &physical.kind else {
                    continue;
                };
                let LayoutKind::Record { record, .. } = layouts.logical.get(layout).kind else {
                    continue;
                };
                if layouts.metadata.records[&record].interface
                    || physical.size > MAX_RECORD_BYTES
                    || initialized.len() != fields.len()
                    || !initialized.iter().all(|(name, value)| {
                        fields.iter().find(|f| f.name == *name).is_some_and(|f| {
                            body.value_type(*value) == dispatch::field_native_type(f.value)
                                || matches!(
                                    (
                                        body.value_type(*value),
                                        dispatch::field_native_type(f.value)
                                    ),
                                    (NativeType::Bool | NativeType::Unit, NativeType::Byte)
                                )
                        })
                    })
                {
                    continue;
                }

                // Owned aliases retain the same allocation. Projected borrows
                // depend on it but never own it; keep those sets distinct so a
                // child release cannot accidentally use the root's drop policy.
                let mut owners = HashSet::from([*root]);
                let mut borrows = HashSet::new();
                loop {
                    let count = owners.len() + borrows.len();
                    for e in &block.instructions {
                        match &e.instruction {
                            ir::Instruction::Portable(
                                Instruction::Move {
                                    destination,
                                    source,
                                }
                                | Instruction::MoveOut {
                                    destination,
                                    source,
                                    by_reference: false,
                                },
                            ) => {
                                if owners.contains(source) {
                                    owners.insert(*destination);
                                }
                                if borrows.contains(source) {
                                    borrows.insert(*destination);
                                }
                            }
                            ir::Instruction::Portable(
                                Instruction::MakeFieldReference {
                                    destination,
                                    object,
                                    ..
                                }
                                | Instruction::LoadField {
                                    destination,
                                    object,
                                    by_reference: true,
                                    ..
                                },
                            ) if owners.contains(object) || borrows.contains(object) => {
                                borrows.insert(*destination);
                            }
                            _ => {}
                        }
                    }
                    if count == owners.len() + borrows.len() {
                        break;
                    }
                }
                let local = |v: &ir::Value| owners.contains(v) || borrows.contains(v);
                let homes = owners
                    .iter()
                    .filter_map(|v| body.values.hint(v.index()))
                    .collect::<HashSet<_>>();
                let owns = |source| match source {
                    OwnershipSource::Value(v) => owners.contains(&v),
                    OwnershipSource::Home(h) => homes.contains(&h),
                };
                let safe = body.blocks.iter().enumerate().all(|(other, b)| {
                    // Failure-only owners are live uses too, even when there
                    // is no ordinary SSA operand in the successor block.
                    (other == block_index
                        || function.ownership()[other].iter().all(|effects| {
                            effects
                                .failure
                                .releases
                                .iter()
                                .chain(&effects.failure_after_result.releases)
                                .chain(&effects.dispatch_failure.releases)
                                .chain(&effects.overwrites)
                                .chain(effects.release.iter())
                                .all(|release| !owns(release.source))
                                && effects
                                    .retain_source
                                    .is_none_or(|(v, _)| !owners.contains(&v))
                                && !effects.transfers.iter().any(|v| owners.contains(v))
                        }))
                        && b.instructions.iter().all(|e| {
                            if !e.operands().iter().any(&local) {
                                return true;
                            }
                            other == block_index
                                && match &e.instruction {
                                    ir::Instruction::Portable(
                                        Instruction::Move {
                                            destination,
                                            source,
                                        }
                                        | Instruction::MoveOut {
                                            destination,
                                            source,
                                            by_reference: false,
                                        },
                                    ) => {
                                        (owners.contains(source) && owners.contains(destination))
                                            || (borrows.contains(source)
                                                && borrows.contains(destination))
                                    }
                                    ir::Instruction::Portable(
                                        Instruction::LoadField { object, .. }
                                        | Instruction::MakeFieldReference { object, .. },
                                    ) => local(object),
                                    ir::Instruction::Portable(Instruction::MoveOut {
                                        source,
                                        destination,
                                        by_reference: true,
                                    }) => {
                                        borrows.contains(source)
                                            && matches!(
                                                body.value_type(*destination),
                                                NativeType::Unit
                                                    | NativeType::Bool
                                                    | NativeType::Int
                                                    | NativeType::Float
                                                    | NativeType::Byte
                                                    | NativeType::CodePoint
                                            )
                                    }
                                    ir::Instruction::Portable(Instruction::Drop { .. }) => true,
                                    ir::Instruction::RuntimeCall {
                                        helper, arguments, ..
                                    } => {
                                        matches!(
                                            *helper,
                                            abi::REF_LOAD_I8
                                                | abi::REF_LOAD_I32
                                                | abi::REF_LOAD_I64
                                                | abi::REF_LOAD_F64
                                        ) && arguments.len() == 1
                                            && borrows.contains(&arguments[0])
                                    }
                                    _ => false,
                                }
                        })
                        && match &b.terminator {
                            ir::Terminator::Return(v) => !local(v),
                            ir::Terminator::Jump { arguments, .. } => !arguments.iter().any(&local),
                            ir::Terminator::Branch {
                                condition,
                                then_arguments,
                                else_arguments,
                                ..
                            } => {
                                !local(condition)
                                    && !then_arguments.iter().chain(else_arguments).any(&local)
                            }
                            ir::Terminator::Unreachable => true,
                        }
                });
                if !safe {
                    continue;
                }
                // A reused binding can otherwise route a heap owner through an
                // arena release, including on failure. Require exclusive roots.
                if body
                    .parameters
                    .iter()
                    .chain(body.blocks.iter().flat_map(|b| &b.parameters))
                    .copied()
                    .chain(
                        body.blocks
                            .iter()
                            .flat_map(|b| b.instructions.iter().flat_map(|e| e.destinations())),
                    )
                    .any(|v| {
                        !owners.contains(&v)
                            && matches!(
                                body.value_type(v),
                                NativeType::Object(_) | NativeType::String
                            )
                            && body
                                .values
                                .hint(v.index())
                                .is_some_and(|h| homes.contains(&h))
                    })
                {
                    continue;
                }
                let align = u32::from(physical.align);
                let offset = (plan.size + align - 1) & !(align - 1);
                let size = offset + physical.size;
                if size > MAX_ARENA_BYTES {
                    continue;
                }
                plan.size = size;
                plan.align = plan.align.max(physical.align);
                plan.slots.push(Slot {
                    constructor: *root,
                    layout,
                    offset,
                });
                plan.values.extend(owners);
                plan.homes.extend(homes);
            }
        }
        plan
    }

    pub fn cleanup_in_place(&self, source: OwnershipSource) -> bool {
        match source {
            OwnershipSource::Value(v) => self.values.contains(&v),
            OwnershipSource::Home(h) => self.homes.contains(&h),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(source: &str, expected: usize) {
        let compilation = crate::compile(source).unwrap_or_else(|e| panic!("{source}\n{e:?}"));
        let prepared =
            prepare_with_options(&compilation, CompileOptions { optimize: false }).unwrap();
        let function = prepared
            .functions
            .iter()
            .find(|f| f.ir.name == "main")
            .unwrap();
        let layouts = NativeLayouts {
            metadata: &prepared.program.metadata,
            logical: &prepared.layouts,
            physical: &prepared.physical_layouts,
        };
        let plan = Plan::analyze(
            function,
            layouts,
            &super::super::inline_aggregates::Plan::default(),
        );
        assert_eq!(
            plan.slots.len(),
            expected,
            "{source}\n{}",
            prepared.emit_ir()
        );
        let mut end = 0;
        for slot in &plan.slots {
            let physical = layouts.physical.get(slot.layout);
            assert!(slot.offset >= end);
            assert_eq!(slot.offset % u32::from(physical.align), 0);
            end = slot.offset + physical.size;
            assert!(plan.cleanup_in_place(OwnershipSource::Value(slot.constructor)));
        }
        assert_eq!(end, plan.size);
        assert!(end <= MAX_ARENA_BYTES);
        for entry in function.ir.blocks.iter().flat_map(|b| &b.instructions) {
            if let ir::Instruction::Portable(Instruction::MakeFieldReference {
                destination, ..
            }) = entry.instruction
            {
                assert!(
                    !plan.cleanup_in_place(OwnershipSource::Value(destination)),
                    "a dependent field borrow does not own the arena record"
                );
            }
        }
    }

    #[test]
    fn scope_arenas_prove_local_storage_groups_and_pack_aligned_records() {
        let prefix = "type Item { value: Int }\n";
        for tail in [
            "let item = Item { value: 42 }\nitem.value",
            "let item = Item { value: 42 }\nlet alias = move item\nalias.value",
            "let item = Item { value: 42 }\nlet view = & item.value\nview",
            "let result = :local { let item = Item { value: 42 }\nitem.value }\nresult",
        ] {
            check(&format!("{prefix}func main() -> Int {{ {tail} }}"), 1);
        }
        check(
            "type Small { value: Bool }\ntype Wide { value: Float, tag: Int }\nfunc main() -> Int { let small = Small { value: true }\nlet wide = Wide { value: 2.0, tag: 42 }\nassert(small.value)\nassert(wide.value == 2.0)\nwide.tag }",
            2,
        );
        check(
            "type Child { value: Int }\nimpl Child { func deinit() -> () { assert(self.value == 42) } }\ntype Holder { child: Child }\nfunc main() -> Int { let holder = Holder { child: Child { value: 42 } }\nholder.child.value }",
            1,
        );
    }

    #[test]
    fn scope_arenas_reject_escaping_or_ambiguous_groups() {
        for source in [
            "func main() -> Int { let item = :local { Item { value: 42 } }\nitem.value }",
            "func main() -> Item { Item { value: 42 } }",
            "func take(item: Item) -> Int { item.value }\nfunc main() -> Int { let item = Item { value: 42 }\ntake(move item) }",
            "func inspect_item(item: &Item) -> Int { item.value }\nfunc main() -> Int { let item = Item { value: 42 }\ninspect_item(item) }",
            "func main() -> Int { let item = Item { value: 42 }\nlet view = & item\nview.value }",
            "func main() -> Int { let item = Item { value: 41 }\nitem = Item { value: 42 }\nitem.value }",
            "func main() -> Int { let item = Item { value: 42 }\nlet index = 0\nwhile index < 1 { index = index + 1 }\nitem.value }",
            "impl Item { func deinit() -> () { assert(self.value == 42) } }\nfunc main() -> Int { let item = Item { value: 42 }\nitem.value }",
            "func main() -> Int { let item = Item { value: ?? }\nitem.value = 42\nitem.value }",
            "func main() -> Int { let item = Item { value: 42 }\nlet callback = [move item] () -> item.value\ncallback() }",
            "func main() -> Int { let items = [Item { value: 42 }]\nitems[0].value }",
        ] {
            check(&format!("type Item {{ value: Int }}\n{source}"), 0);
        }
        // Failure cleanup still owns an otherwise unused holder in the loop.
        check(
            "type Child { value: Int }\nimpl Child { func deinit() -> () { println(self.value) } }\ntype Holder { child: Child }\nfunc main() -> Int { let holder = Holder { child: Child { value: 42 } }\nloop {} }",
            0,
        );
    }

    #[test]
    fn scope_arenas_bound_total_storage() {
        let mut source = String::from("type Item { value: Int }\nfunc main() -> Int {\n");
        for index in 0..600 {
            source.push_str(&format!("let item{index} = Item {{ value: {index} }}\nassert(item{index}.value == {index})\n"));
        }
        source.push_str("42\n}");
        let compilation = crate::compile(&source).unwrap();
        let prepared =
            prepare_with_options(&compilation, CompileOptions { optimize: false }).unwrap();
        let function = prepared
            .functions
            .iter()
            .find(|f| f.ir.name == "main")
            .unwrap();
        let layouts = NativeLayouts {
            metadata: &prepared.program.metadata,
            logical: &prepared.layouts,
            physical: &prepared.physical_layouts,
        };
        let plan = Plan::analyze(
            function,
            layouts,
            &super::super::inline_aggregates::Plan::default(),
        );
        assert!(plan.size <= MAX_ARENA_BYTES);
        assert!(!plan.slots.is_empty());
        assert!(plan.slots.len() < 600);
    }
}
