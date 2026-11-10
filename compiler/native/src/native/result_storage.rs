//! Conservative placement evidence for fresh owned results. No language-level
//! ownership decision is changed. Managed contents retain their cleanup; only
//! the proven local result's backing allocation is removed.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct FreshResult {
    pub layout: LayoutId,
    pub constructor: ir::Value,
    size: u32,
    pub managed_contents: bool,
}

pub(super) fn fresh(function: &NativeFunction, layouts: NativeLayouts<'_>) -> Option<FreshResult> {
    let NativeType::Object(layout) = function.ir.signature.result else {
        return None;
    };
    if !matches!(
        function.logical_signature().result,
        ExecutableType::Record { .. }
    ) || layouts.cleanup_plan(layout).requires_complete_item()
    {
        return None;
    }
    let physical = layouts.physical.get(layout);
    let PhysicalKind::Record { fields, .. } = &physical.kind else {
        return None;
    };
    let LayoutKind::Record { record, .. } = layouts.logical.get(layout).kind else {
        return None;
    };
    if layouts.metadata.records[&record].interface {
        return None;
    }
    if physical.size > 4096 {
        return None;
    }
    let mut returns = function
        .ir
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(index, b)| {
            if let ir::Terminator::Return(v) = b.terminator {
                Some((index, b, v))
            } else {
                None
            }
        });
    let (block_index, block, returned) = returns.next()?;
    if returns.next().is_some() {
        return None;
    }
    let index = block.instructions.iter().position(|e| {
        matches!(&e.instruction,
        ir::Instruction::Portable(Instruction::MakeRecord { destination, fields: initialized, .. })
            if *destination == returned && initialized.len() == fields.len())
    })?;
    // Supplied-result cleanup is keyed by this fresh SSA identity. An exposed
    // home or an implicit overwrite could instead refer to earlier storage and
    // introduce fallible cleanup at the constructor itself; keep that ABI on
    // the heap rather than conflating the two ownership phases.
    if !function.ownership()[block_index][index]
        .overwrites
        .is_empty()
        || function
            .ir
            .values
            .hint(returned.index())
            .is_some_and(|home| optimization::addressable_homes(&function.ir).contains(&home))
    {
        return None;
    }
    let ir::Instruction::Portable(Instruction::MakeRecord {
        fields: initialized,
        ..
    }) = &block.instructions[index].instruction
    else {
        unreachable!()
    };
    // Adapting a field can allocate, call user code, or fail. Until construction
    // has a partial-initialization ABI, require exact representations so the
    // caller's slot is either untouched or fully initialized on return.
    if !initialized.iter().all(|(name, value)| {
        fields
            .iter()
            .find(|f| f.name == *name)
            .is_some_and(|f| function.ir.value_type(*value) == dispatch::field_native_type(f.value))
    }) {
        return None;
    }
    // Construction must be the last operation that can fail. No borrowed view,
    // incoming identity, deferred field, or post-construction user code is accepted.
    // A field-source release is safe here: MakeRecord has retained that exact
    // representation in the result, so releasing the temporary cannot run its
    // final destructor. Unrelated managed releases retain the heap fallback.
    if block.instructions[index + 1..].iter().any(|e| {
        !matches!(e.instruction,
        ir::Instruction::Portable(Instruction::Drop { value })
            if !matches!(function.ir.value_type(value), NativeType::Object(_) | NativeType::String)
                || initialized.iter().any(|(_, field)| *field == value))
    }) {
        return None;
    }
    Some(FreshResult {
        layout,
        constructor: returned,
        size: physical.size,
        managed_contents: fields
            .iter()
            .any(|f| f.value.pointee.is_some_and(|p| layouts.is_managed(p))),
    })
}

#[derive(Default)]
pub(super) struct Placement {
    pub calls: HashMap<ir::Value, FunctionId>,
    values: HashSet<ir::Value>,
    homes: HashSet<u16>,
    managed_values: HashSet<ir::Value>,
    managed_homes: HashSet<u16>,
}

impl Placement {
    pub fn analyze(function: &NativeFunction, fresh: &HashMap<FunctionId, FreshResult>) -> Self {
        let mut result = Self::default();
        let mut storage_bytes = 0u32;
        for block in &function.ir.blocks {
            for entry in &block.instructions {
                let ir::Instruction::Call {
                    destination,
                    function: target,
                    ..
                } = entry.instruction
                else {
                    continue;
                };
                if !fresh.contains_key(&target) {
                    continue;
                }
                if storage_bytes + fresh[&target].size > 16384 {
                    continue;
                }
                let mut aliases = HashSet::from([destination]);
                loop {
                    let size = aliases.len();
                    for e in &block.instructions {
                        if let ir::Instruction::Portable(
                            Instruction::Move {
                                destination,
                                source,
                            }
                            | Instruction::MoveOut {
                                destination,
                                source,
                                by_reference: false,
                            },
                        ) = e.instruction
                            && aliases.contains(&source)
                        {
                            aliases.insert(destination);
                        }
                    }
                    if size == aliases.len() {
                        break;
                    }
                }
                // Field addresses stay local too. They are not root identities
                // for cleanup: moving a field out still produces an ordinary
                // independently owned child, while its old slot becomes empty.
                let mut projections = HashSet::new();
                loop {
                    let size = projections.len();
                    for e in &block.instructions {
                        match e.instruction {
                            ir::Instruction::Portable(Instruction::MakeFieldReference {
                                destination,
                                object,
                                ..
                            })
                            | ir::Instruction::Portable(Instruction::LoadField {
                                destination,
                                object,
                                by_reference: true,
                                ..
                            }) if aliases.contains(&object) || projections.contains(&object) => {
                                projections.insert(destination);
                            }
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
                            ) if projections.contains(&source) => {
                                projections.insert(destination);
                            }
                            _ => {}
                        }
                    }
                    if size == projections.len() {
                        break;
                    }
                }
                let local = |v: &ir::Value| aliases.contains(v) || projections.contains(v);
                // Every use stays in this block. Calls, whole-root references,
                // captures, comparisons, field stores and CFG edges cannot
                // expose either the root or an address into its storage.
                let safe = function.ir.blocks.iter().all(|b| {
                    b.instructions.iter().all(|e| {
                        if !e.operands().iter().any(&local) {
                            return true;
                        }
                        std::ptr::eq(b, block)
                            && match &e.instruction {
                                ir::Instruction::Portable(Instruction::Move { source, .. }) => {
                                    local(source)
                                }
                                ir::Instruction::Portable(Instruction::MoveOut {
                                    source,
                                    by_reference: false,
                                    ..
                                }) => local(source),
                                ir::Instruction::Portable(Instruction::LoadField {
                                    object,
                                    ..
                                })
                                | ir::Instruction::Portable(Instruction::MakeFieldReference {
                                    object,
                                    ..
                                }) => local(object),
                                ir::Instruction::Portable(Instruction::MoveOut {
                                    source,
                                    by_reference: true,
                                    ..
                                }) => projections.contains(source),
                                ir::Instruction::Portable(Instruction::Drop { value }) => {
                                    local(value)
                                }
                                _ => false,
                            }
                    }) && match &b.terminator {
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
                let homes = aliases
                    .iter()
                    .filter_map(|v| function.ir.values.hint(v.index()))
                    .collect::<HashSet<_>>();
                // A home must never contain a different managed identity. Null
                // entry seeds are harmless; all real managed definitions count.
                if function
                    .ir
                    .parameters
                    .iter()
                    .chain(function.ir.blocks.iter().flat_map(|b| b.parameters.iter()))
                    .copied()
                    .chain(
                        function
                            .ir
                            .blocks
                            .iter()
                            .flat_map(|b| b.instructions.iter().flat_map(|e| e.destinations())),
                    )
                    .any(|v| {
                        !aliases.contains(&v)
                            && matches!(
                                function.ir.value_type(v),
                                NativeType::Object(_) | NativeType::String
                            )
                            && function
                                .ir
                                .values
                                .hint(v.index())
                                .is_some_and(|h| homes.contains(&h))
                    })
                {
                    continue;
                }
                result.calls.insert(destination, target);
                if fresh[&target].managed_contents {
                    result.managed_values.extend(aliases);
                    result.managed_homes.extend(homes);
                } else {
                    result.values.extend(aliases);
                    result.homes.extend(homes);
                }
                // Each site has a distinct fixed slot, including in loops.
                storage_bytes += fresh[&target].size;
            }
        }
        result
    }

    pub fn omit_trivial_storage(&self, effects: &OwnershipEffects) -> OwnershipEffects {
        omit_trivial_storage(effects, &self.values, &self.homes)
    }

    pub fn is_trivial_stack(&self, value: ir::Value) -> bool {
        self.values.contains(&value)
    }

    pub fn stack_cleanup(&self, source: OwnershipSource) -> bool {
        match source {
            OwnershipSource::Value(v) => self.managed_values.contains(&v),
            OwnershipSource::Home(h) => self.managed_homes.contains(&h),
        }
    }
}

/// Shared physical elision mechanics; each placement analysis supplies its own
/// proof that these identities have no observable cleanup or escaped storage.
pub(super) fn omit_trivial_storage(
    effects: &OwnershipEffects,
    values: &HashSet<ir::Value>,
    homes: &HashSet<u16>,
) -> OwnershipEffects {
    let mut effects = effects.clone();
    let retained = |r: &Release| !match r.source {
        OwnershipSource::Value(v) => values.contains(&v),
        OwnershipSource::Home(h) => homes.contains(&h),
    };
    effects.failure.releases.retain(retained);
    effects.failure_after_result.releases.retain(retained);
    effects.overwrites.retain(retained);
    effects.release = effects.release.filter(retained);
    if effects
        .retain_source
        .is_some_and(|(v, _)| values.contains(&v))
    {
        effects.retain_source = None;
    }
    effects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_result_storage_places_string_list_and_variant_fixture() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/native_managed_result_fields.fos"
        ))
        .unwrap();
        let prepared = prepare(&compilation).unwrap();
        let layouts = NativeLayouts {
            metadata: &prepared.program.metadata,
            logical: &prepared.layouts,
            physical: &prepared.physical_layouts,
        };
        let fresh = prepared
            .functions
            .iter()
            .filter_map(|f| super::fresh(f, layouts).map(|r| (f.instance.ir_function, r)))
            .collect::<HashMap<_, _>>();
        let main = prepared
            .functions
            .iter()
            .find(|f| f.ir.name == "read_packet")
            .unwrap();
        let plan = Placement::analyze(main, &fresh);
        assert_eq!(plan.calls.len(), 1, "{}", prepared.emit_ir());
        assert!(plan.calls.values().all(|f| fresh[f].managed_contents));
    }

    #[test]
    fn result_storage_rejects_observable_and_escaping_storage() {
        let prefix = "type Pair { left: Int, right: Int }\nfunc make(value: Int) -> Pair { Pair { left: value, right: value + 1 } }\n";
        for (name, source, expected) in [
            (
                "read",
                "func main() -> Int { let pair = make(20)\npair.left + pair.right + 1 }",
                1,
            ),
            (
                "borrow",
                "func main() -> Int { let pair = make(20)\nlet view = & pair\nview.left + view.right + 1 }",
                0,
            ),
            ("return", "func main() -> Pair { make(20) }", 0),
            (
                "argument",
                "func take(pair: Pair) -> Int { pair.left + pair.right + 1 }\nfunc main() -> Int { take(make(20)) }",
                0,
            ),
            (
                "nested",
                "type Outer { pair: Pair }\nfunc main() -> Int { let outer = Outer { pair: make(20) }\nouter.pair.left + outer.pair.right + 1 }",
                0,
            ),
            (
                "edge",
                "func main() -> Int { let pair = make(20)\nlet index = 0\nwhile index < 1 { index = index + 1 }\npair.left + pair.right + 1 }",
                0,
            ),
            (
                "replacement",
                "func main() -> Int { let pair = make(20)\npair = make(21)\npair.left + pair.right - 1 }",
                0,
            ),
        ] {
            let compilation = crate::compile(&format!("{prefix}{source}")).unwrap();
            let prepared =
                prepare_with_options(&compilation, CompileOptions { optimize: false }).unwrap();
            let layouts = NativeLayouts {
                metadata: &prepared.program.metadata,
                logical: &prepared.layouts,
                physical: &prepared.physical_layouts,
            };
            let fresh = prepared
                .functions
                .iter()
                .filter_map(|f| super::fresh(f, layouts).map(|p| (f.instance.ir_function, p)))
                .collect();
            let main = prepared
                .functions
                .iter()
                .find(|f| f.ir.name == "main")
                .unwrap();
            assert_eq!(
                Placement::analyze(main, &fresh).calls.len(),
                expected,
                "{name}: {}",
                prepared.emit_ir()
            );
        }
    }

    #[test]
    fn fresh_result_proof_excludes_original_items_custom_root_cleanup_and_partial_initialization() {
        for source in [
            "type Item { value: Int }\nfunc make(item: Item) -> Item { move item }\nfunc main() -> Int { make(Item { value: 42 }).value }",
            "type Item { value: Int }\nfunc make(item: &Item) -> &[item] Item { & item }\nfunc main() -> Int { let item = Item { value: 42 }\nmake(item).value }",
            "type Item { value: Int }\nimpl Item { func deinit() -> () { assert(self.value == 42) } }\nfunc make() -> Item { Item { value: 42 } }\nfunc main() -> Int { make().value }",
            "type Item { value: Int }\nfunc make() -> Item { let item = Item { value: ?? }\nitem.value = 42\nmove item }\nfunc main() -> Int { make().value }",
            "type Child { value: Int }\nimpl Child { func deinit() -> () { assert(self.value == 42) } }\ntype Bundle { child: Child }\nfunc make() -> Bundle { let unrelated = Child { value: 42 }\nBundle { child: Child { value: 42 } } }\nfunc main() -> Int { make().child.value }",
        ] {
            let compilation = crate::compile(source).unwrap();
            let prepared =
                prepare_with_options(&compilation, CompileOptions { optimize: false }).unwrap();
            let layouts = NativeLayouts {
                metadata: &prepared.program.metadata,
                logical: &prepared.layouts,
                physical: &prepared.physical_layouts,
            };
            let make = prepared
                .functions
                .iter()
                .find(|f| f.ir.name == "make")
                .unwrap();
            assert!(
                super::fresh(make, layouts).is_none(),
                "{}",
                prepared.emit_ir()
            );
        }
    }

    #[test]
    fn managed_result_storage_preserves_cleanup_and_rejects_escaping_roots() {
        let prefix = "type Child { value: Int }\nimpl Child { func deinit() -> () { assert(self.value == 20) } }\ntype Bundle { child: Child, tag: Int }\nfunc make() -> Bundle { Bundle { child: Child { value: 20 }, tag: 22 } }\n";
        for (tail, expected) in [
            (
                "func main() -> Int { let bundle = make()\nbundle.child.value + bundle.tag }",
                1,
            ),
            (
                "func main() -> Int { let bundle = make()\nlet alias = move bundle\nalias.child.value + alias.tag }",
                1,
            ),
            ("func main() -> Bundle { make() }", 0),
            (
                "func main() -> Int { let bundle = make()\nlet view = & bundle.child\nview.value + bundle.tag }",
                1,
            ),
            (
                "func take(child: &Child) -> Int { child.value }\nfunc main() -> Int { let bundle = make()\ntake(bundle.child) + bundle.tag }",
                1,
            ),
            (
                "func take(value: &Int) -> Int { value = value + 1\nvalue }\nfunc main() -> Int { let bundle = make()\ntake(bundle.tag) + bundle.child.value }",
                0,
            ),
            (
                "func take(bundle: Bundle) -> Int { bundle.child.value + bundle.tag }\nfunc main() -> Int { take(make()) }",
                0,
            ),
            (
                "func main() -> Int { let bundle = make()\nlet view = & bundle\nview.child.value + view.tag }",
                0,
            ),
            (
                "type Outer { bundle: Bundle }\nfunc main() -> Int { let outer = Outer { bundle: make() }\nouter.bundle.tag + outer.bundle.child.value }",
                0,
            ),
        ] {
            let compilation = crate::compile(&format!("{prefix}{tail}")).unwrap();
            let prepared =
                prepare_with_options(&compilation, CompileOptions { optimize: false }).unwrap();
            let layouts = NativeLayouts {
                metadata: &prepared.program.metadata,
                logical: &prepared.layouts,
                physical: &prepared.physical_layouts,
            };
            let fresh = prepared
                .functions
                .iter()
                .filter_map(|f| super::fresh(f, layouts).map(|r| (f.instance.ir_function, r)))
                .collect::<HashMap<_, _>>();
            let make = prepared
                .functions
                .iter()
                .find(|f| f.ir.name == "make")
                .unwrap();
            assert!(
                fresh[&make.instance.ir_function].managed_contents,
                "{}",
                prepared.emit_ir()
            );
            let main = prepared
                .functions
                .iter()
                .find(|f| f.ir.name == "main")
                .unwrap();
            let plan = Placement::analyze(main, &fresh);
            assert_eq!(plan.calls.len(), expected, "{tail}\n{}", prepared.emit_ir());
        }
    }
}
