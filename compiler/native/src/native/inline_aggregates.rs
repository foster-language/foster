//! Allocation-local embedding of unobservable, trivially cleaned nested records.
//! Logical layouts and their pointer slots remain unchanged. The nested storage
//! itself resides in the parent's contiguous region, at a stable final address.
use super::*;

pub(super) struct Cluster {
    pub size: u32,
    pub align: u16,
    pub objects: Vec<(ir::Value, u32)>,
}

#[derive(Default)]
pub(super) struct Plan {
    pub clusters: Vec<Cluster>,
    pub projections: HashMap<ir::Value, ir::Value>,
    values: HashSet<ir::Value>,
    homes: HashSet<u16>,
}

fn scalar(ty: &ExecutableType) -> bool {
    matches!(
        ty,
        ExecutableType::Unit
            | ExecutableType::Bool
            | ExecutableType::Integer
            | ExecutableType::Float
            | ExecutableType::CodePoint
            | ExecutableType::Byte
    )
}

fn plain(layout: LayoutId, layouts: NativeLayouts<'_>, scalar_only: bool) -> bool {
    let LayoutKind::Record { record, .. } = layouts.logical.get(layout).kind else {
        return false;
    };
    let record = &layouts.metadata.records[&record];
    !record.interface
        && record.parameters.is_empty()
        && !layouts.cleanup_plan(layout).requires_complete_item()
        && record.fields().iter().all(|f| {
            scalar(&f.ty) || (!scalar_only && matches!(f.ty, ExecutableType::Record { .. }))
        })
        && matches!(
            layouts.physical.get(layout).kind,
            PhysicalKind::Record { .. }
        )
}

impl Plan {
    pub fn analyze(function: &NativeFunction, layouts: NativeLayouts<'_>) -> Self {
        let body = &function.ir;
        let mut plan = Self::default();
        let mut total = 0;
        for (block_index, block) in body.blocks.iter().enumerate() {
            let mut constructors = HashMap::new();
            let mut moved = HashMap::new();
            for (index, entry) in block.instructions.iter().enumerate() {
                if let ir::Instruction::Portable(Instruction::MakeRecord {
                    destination,
                    fields,
                    ..
                }) = &entry.instruction
                    && let NativeType::Object(layout) = body.value_type(*destination)
                    && let PhysicalKind::Record {
                        fields: expected, ..
                    } = &layouts.physical.get(layout).kind
                    && fields.len() == expected.len()
                {
                    constructors.insert(*destination, (index, layout, fields));
                    moved.insert(*destination, *destination);
                }
            }
            loop {
                let count = moved.len();
                for entry in &block.instructions {
                    if let ir::Instruction::Portable(Instruction::Move {
                        destination,
                        source,
                    }) = entry.instruction
                        && let Some(origin) = moved.get(&source).copied()
                    {
                        moved.insert(destination, origin);
                    }
                }
                if moved.len() == count {
                    break;
                }
            }
            for (index, entry) in block.instructions.iter().enumerate() {
                let ir::Instruction::Portable(Instruction::MakeRecord {
                    destination: root,
                    fields,
                    ..
                }) = &entry.instruction
                else {
                    continue;
                };
                let Some((_, layout, _)) = constructors.get(root) else {
                    continue;
                };
                if !plain(*layout, layouts, false) {
                    continue;
                }
                let physical = layouts.physical.get(*layout);
                let PhysicalKind::Record { fields: slots, .. } = &physical.kind else {
                    unreachable!()
                };
                let mut children = HashMap::new();
                let mut objects = vec![(*root, 0)];
                let mut size = physical.size;
                let mut align = physical.align;
                let mut unique = HashSet::new();
                let mut valid = size <= 4096;
                for slot in slots {
                    let Some(child_layout) = slot.value.pointee else {
                        continue;
                    };
                    let source = fields
                        .iter()
                        .find(|(name, _)| *name == slot.name)
                        .map(|(_, v)| *v);
                    let child = source.and_then(|v| moved.get(&v)).copied();
                    let Some(child) = child else {
                        valid = false;
                        break;
                    };
                    let Some((child_index, actual, _)) = constructors.get(&child) else {
                        valid = false;
                        break;
                    };
                    if *child_index >= index
                        || *actual != child_layout
                        || !unique.insert(child)
                        || !plain(child_layout, layouts, true)
                    {
                        valid = false;
                        break;
                    }
                    let nested = layouts.physical.get(child_layout);
                    if nested.size > 4096 {
                        valid = false;
                        break;
                    }
                    size = (size + u32::from(nested.align) - 1) & !(u32::from(nested.align) - 1);
                    objects.push((child, size));
                    size += nested.size;
                    align = align.max(nested.align);
                    children.insert(slot.name.clone(), child);
                }
                size = (size + u32::from(align) - 1) & !(u32::from(align) - 1);
                if !valid || children.is_empty() || size > 4096 || total + size > 16384 {
                    continue;
                }
                let mut origins = objects
                    .iter()
                    .map(|(v, _)| (*v, *v))
                    .collect::<HashMap<_, _>>();
                loop {
                    let count = origins.len();
                    for entry in &block.instructions {
                        match &entry.instruction {
                            ir::Instruction::Portable(Instruction::Move {
                                destination,
                                source,
                            }) => {
                                if let Some(origin) = origins.get(source).copied() {
                                    origins.insert(*destination, origin);
                                }
                            }
                            ir::Instruction::Portable(Instruction::LoadField {
                                destination,
                                object,
                                field,
                                by_reference: false,
                            }) => {
                                if origins.get(object) == Some(root)
                                    && let Some(child) = children.get(field)
                                {
                                    origins.insert(*destination, *child);
                                }
                            }
                            ir::Instruction::Portable(Instruction::MakeFieldReference {
                                destination,
                                object,
                                field,
                                ..
                            }) => {
                                // A local projection remains a pointer to the original
                                // parent slot. Its users must pass the same read-only,
                                // nonescaping proof as the nested owner itself.
                                if origins.get(object) == Some(root)
                                    && let Some(child) = children.get(field)
                                {
                                    origins.insert(*destination, *child);
                                }
                            }
                            _ => {}
                        }
                    }
                    if origins.len() == count {
                        break;
                    }
                }
                let safe = body.blocks.iter().enumerate().all(|(other, b)| {
                    b.instructions.iter().all(|e| {
                        if !e.operands().iter().any(|v| origins.contains_key(v)) {
                            return true;
                        }
                        other == block_index
                            && match &e.instruction {
                                ir::Instruction::Portable(Instruction::Move {
                                    source,
                                    destination,
                                }) => origins.get(source) == origins.get(destination),
                                ir::Instruction::Portable(Instruction::Drop { .. }) => true,
                                ir::Instruction::Portable(Instruction::MakeFieldReference {
                                    destination,
                                    ..
                                }) => origins.contains_key(destination),
                                ir::Instruction::Portable(Instruction::LoadField {
                                    destination,
                                    by_reference: false,
                                    ..
                                }) => {
                                    origins.contains_key(destination)
                                        || matches!(
                                            body.value_type(*destination),
                                            NativeType::Unit
                                                | NativeType::Bool
                                                | NativeType::Int
                                                | NativeType::Float
                                                | NativeType::CodePoint
                                                | NativeType::Byte
                                        )
                                }
                                ir::Instruction::Portable(Instruction::MakeRecord {
                                    destination,
                                    ..
                                }) => destination == root,
                                _ => false,
                            }
                    }) && match &b.terminator {
                        ir::Terminator::Return(v) => !origins.contains_key(v),
                        ir::Terminator::Jump { arguments, .. } => {
                            !arguments.iter().any(|v| origins.contains_key(v))
                        }
                        ir::Terminator::Branch {
                            condition,
                            then_arguments,
                            else_arguments,
                            ..
                        } => {
                            !origins.contains_key(condition)
                                && !then_arguments
                                    .iter()
                                    .chain(else_arguments)
                                    .any(|v| origins.contains_key(v))
                        }
                        ir::Terminator::Unreachable => true,
                    }
                });
                if !safe || origins.keys().any(|v| plan.values.contains(v)) {
                    continue;
                }
                let homes = origins
                    .keys()
                    .filter_map(|v| body.values.hint(v.index()))
                    .collect::<HashSet<_>>();
                if body
                    .parameters
                    .iter()
                    .chain(body.blocks.iter().flat_map(|b| b.parameters.iter()))
                    .copied()
                    .chain(
                        body.blocks
                            .iter()
                            .flat_map(|b| b.instructions.iter().flat_map(|e| e.destinations())),
                    )
                    .any(|v| {
                        !origins.contains_key(&v)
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
                for entry in &block.instructions {
                    if let ir::Instruction::Portable(Instruction::LoadField { destination, .. }) =
                        entry.instruction
                        && let Some(origin) = origins.get(&destination)
                    {
                        plan.projections.insert(destination, *origin);
                    }
                }
                plan.values.extend(origins.into_keys());
                plan.homes.extend(homes);
                plan.clusters.push(Cluster {
                    size,
                    align,
                    objects,
                });
                total += size;
            }
        }
        plan
    }

    pub fn omit_trivial_storage(&self, effects: &OwnershipEffects) -> OwnershipEffects {
        super::result_storage::omit_trivial_storage(effects, &self.values, &self.homes)
    }

    pub fn is_stack(&self, value: ir::Value) -> bool {
        self.values.contains(&value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(source: &str, clusters: usize, objects: usize) {
        let compilation = crate::compile(source).unwrap();
        let prepared =
            prepare_with_options(&compilation, CompileOptions { optimize: false }).unwrap();
        let main = prepared
            .functions
            .iter()
            .find(|f| f.ir.name == "main")
            .unwrap();
        let layouts = NativeLayouts {
            metadata: &prepared.program.metadata,
            logical: &prepared.layouts,
            physical: &prepared.physical_layouts,
        };
        let plan = Plan::analyze(main, layouts);
        assert_eq!(
            plan.clusters.len(),
            clusters,
            "{source}\n{}",
            prepared.emit_ir()
        );
        assert_eq!(
            plan.clusters.iter().map(|c| c.objects.len()).sum::<usize>(),
            objects
        );
        for cluster in plan.clusters {
            let mut end = 0;
            for (value, offset) in cluster.objects {
                let NativeType::Object(layout) = main.ir.value_type(value) else {
                    unreachable!()
                };
                let physical = layouts.physical.get(layout);
                assert!(offset >= end);
                assert_eq!(offset % u32::from(physical.align), 0);
                end = offset + physical.size;
                assert!(end <= cluster.size);
            }
        }
    }

    #[test]
    fn inline_aggregates_keep_identity_and_loan_boundaries() {
        let prefix = "type Point { x: Int, y: Int }\ntype Frame { point: Point, tag: Int }\n";
        let make = "let frame = Frame { point: Point { x: 20, y: 21 }, tag: 1 }\n";
        for (tail, count) in [
            ("frame.point.x + frame.point.y + frame.tag", 1),
            ("let view = & frame.point\nview.x + view.y + frame.tag", 1),
            (
                "let view = & frame\nview.point.x + view.point.y + view.tag",
                0,
            ),
            ("let point = move frame.point\npoint.x + point.y + 1", 0),
            (
                "frame.point = Point { x: 20, y: 21 }\nframe.point.x + frame.point.y + 1",
                0,
            ),
            ("frame.point.x = 21\nframe.point.x + frame.point.y", 0),
            (
                "let index = 0\nwhile index < 1 { index = index + 1 }\nframe.point.x + frame.point.y + 1",
                0,
            ),
        ] {
            check(
                &format!("{prefix}func main() -> Int {{ {make}{tail} }}"),
                count,
                count * 2,
            );
        }
        check(
            &format!("{prefix}func main() -> Frame {{ {make}move frame }}"),
            0,
            0,
        );
        check(
            &format!(
                "{prefix}func view(frame: &Frame) -> &[frame] Point {{ & frame.point }}\nfunc main() -> Int {{ {make}view(frame).x + 22 }}"
            ),
            0,
            0,
        );
        check(
            &format!(
                "{prefix}impl Point {{ func deinit() -> () {{ assert(self.x == 20) }} }}\nfunc main() -> Int {{ {make}frame.point.x + 22 }}"
            ),
            0,
            0,
        );
        check(
            &format!(
                "{prefix}impl Frame {{ func deinit() -> () {{ assert(self.tag == 1) }} }}\nfunc main() -> Int {{ {make}frame.point.x + 22 }}"
            ),
            0,
            0,
        );
        check(
            "import core.string.String\ntype Point { x: Int, text: String }\ntype Frame { point: Point }\nfunc main() -> Int { let frame = Frame { point: Point { x: 42, text: \"owned\" } }\nframe.point.x }",
            0,
            0,
        );
        check(
            &format!(
                "{prefix}type Outer {{ frame: Frame }}\nfunc main() -> Int {{ let outer = Outer {{ frame: Frame {{ point: Point {{ x: 42, y: 0 }}, tag: 0 }} }}\nouter.frame.point.x }}"
            ),
            0,
            0,
        );
    }

    #[test]
    fn inline_aggregates_pack_multiple_children_with_mixed_scalar_alignment() {
        check(
            "type Leaf { flag: Bool, fraction: Float, value: Int }\ntype Pair { left: Leaf, right: Leaf }\nfunc main() -> Int { let pair = Pair { left: Leaf { flag: true, fraction: 1.0, value: 20 }, right: Leaf { flag: false, fraction: 2.0, value: 22 } }\nassert(pair.left.flag)\nassert(pair.right.fraction == 2.0)\npair.left.value + pair.right.value }",
            1,
            3,
        );
    }

    #[test]
    fn inline_aggregates_preserve_snapshot_evaluation_with_other_managed_owners() {
        check(
            include_str!(
                "../../../../tests/fixtures/programs/native_inline_aggregate_boundaries.fos"
            ),
            1,
            2,
        );
    }
}
