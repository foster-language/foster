//! Inline bounded, straight-line borrowed record methods without introducing storage.
use super::SharedProgram;
use crate::codegen::{
    flow::{self, Site, ValueFact},
    ir::{self, Instruction as I, PortableInstruction as P},
    optimizer,
    types::ExecutableType as E,
};
use crate::{error::FosterError, hir::FunctionId};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

fn scalar(ty: &E) -> bool {
    matches!(
        ty,
        E::Unit | E::Bool | E::Integer | E::Float | E::CodePoint | E::Byte
    )
}

fn record(ty: &E) -> &E {
    match ty {
        E::Reference(item) => record(item),
        item => item,
    }
}

fn eligible(shared: &SharedProgram, id: FunctionId) -> bool {
    let declaration = &shared.program.functions[&id];
    let body = &shared.program.bodies[&id];
    let Some(receiver) = declaration.parameters.first() else {
        return false;
    };
    if !matches!(record(&receiver.ty), E::Record { arguments, .. } if arguments.is_empty())
        || receiver.mode != crate::ast::ParameterMode::Borrow
        || declaration.intrinsic_stub
        || declaration.returns_reference
        || declaration.parameters.iter().any(|p| p.mutable)
        || !declaration.parameters.iter().skip(1).all(|p| scalar(&p.ty))
        || !scalar(&declaration.result_type)
        || !body.captures.is_empty()
        || body.blocks.len() != 1
        || body.entry_seeds.iter().any(|seed| {
            matches!(
                body.value_type(*seed),
                ir::Type::Object(_) | ir::Type::String | ir::Type::Opaque
            )
        })
        || body.blocks[0].instructions.len() > 24
        || !matches!(body.blocks[0].terminator, ir::Terminator::Return(_))
        || shared.write_bindings[&id].iter().any(|(value, previous)| {
            [*value, *previous].into_iter().any(|v| {
                matches!(
                    body.value_type(v),
                    ir::Type::Object(_) | ir::Type::String | ir::Type::Opaque
                )
            })
        })
    {
        return false;
    }
    let mut receivers = HashSet::from([body.parameters[0]]);
    for (parameter, argument) in body.blocks[0].parameters.iter().zip(&body.entry_arguments) {
        if receivers.contains(argument) {
            receivers.insert(*parameter);
        }
    }
    body.blocks[0]
        .instructions
        .iter()
        .all(|entry| match &entry.instruction {
            I::Portable(P::LoadField {
                destination,
                object,
                by_reference: false,
                ..
            }) => {
                receivers.contains(object)
                    && shared
                        .facts(id)
                        .value_types(*destination)
                        .iter()
                        .all(scalar)
                    && !shared.facts(id).value_types(*destination).is_empty()
            }
            I::Portable(P::Drop { value }) if receivers.contains(value) => true,
            I::Portable(P::Drop { .. } | P::Assert { .. }) => entry.operands().iter().all(|v| {
                shared.facts(id).value_types(*v).iter().all(scalar)
                    && !shared.facts(id).value_types(*v).is_empty()
            }),
            instruction if optimizer::scalar_instruction(instruction) => entry
                .destinations()
                .into_iter()
                .chain(entry.operands())
                .all(|v| {
                    !shared.facts(id).value_types(v).is_empty()
                        && shared.facts(id).value_types(v).iter().all(scalar)
                }),
            _ => false,
        })
}

/// The expansion keeps every caller SSA identity and control-flow edge. Its only
/// new values are scalar temporaries; the receiver remains the caller's place.
pub(super) fn run(mut shared: SharedProgram) -> Result<SharedProgram, FosterError> {
    let candidates = shared
        .program
        .bodies
        .keys()
        .copied()
        .filter(|id| eligible(&shared, *id))
        .collect::<HashSet<_>>();
    if candidates.is_empty() {
        return Ok(shared);
    }
    let before = shared.clone();
    let mut changed = Vec::new();
    let mut ids = shared.program.bodies.keys().copied().collect::<Vec<_>>();
    ids.sort();
    for id in ids {
        let original = &before.program.bodies[&id];
        if !original.blocks.iter().flat_map(|b| &b.instructions).any(|entry|
            matches!(&entry.instruction, I::Portable(P::CallMethod { function, .. }) if candidates.contains(function))) {
            continue;
        }
        let mut body = original.clone();
        let mut values = body.values.clone().into_builder();
        let mut growth = 0;
        for (block_index, block) in body.blocks.iter_mut().enumerate() {
            let mut expanded = Vec::new();
            for (index, entry) in std::mem::take(&mut block.instructions)
                .into_iter()
                .enumerate()
            {
                let I::Portable(P::CallMethod {
                    destination,
                    receiver,
                    function,
                    specialization,
                    arguments,
                }) = &entry.instruction
                else {
                    expanded.push(entry);
                    continue;
                };
                let site = Site {
                    block: ir::Block(block_index as u32),
                    instruction: index,
                };
                if !candidates.contains(function) {
                    expanded.push(entry);
                    continue;
                }
                let callee = &before.program.bodies[function];
                let declaration = &before.program.functions[function];
                if !specialization.is_empty()
                    || growth + callee.blocks[0].instructions.len() > 96
                    || arguments.len() + 1 != callee.parameters.len()
                    || !matches!(before.facts(id).at(site, *receiver), ValueFact::Known(ty)
                        if record(ty) == record(&declaration.parameters[0].ty))
                    || original.value_type(*destination) != callee.signature.result
                    || arguments
                        .iter()
                        .zip(&callee.signature.parameters[1..])
                        .any(|(value, ty)| original.value_type(*value) != *ty)
                {
                    expanded.push(entry);
                    continue;
                }
                let mut map = callee
                    .parameters
                    .iter()
                    .copied()
                    .zip(std::iter::once(*receiver).chain(arguments.iter().copied()))
                    .collect::<HashMap<_, _>>();
                for seed in &callee.entry_seeds {
                    // A seed's initial Unit is only bookkeeping for an uninitialized
                    // construction slot. Do not introduce a new managed slot.
                    let fresh = values.allocate(callee.value_type(*seed), None);
                    map.insert(*seed, fresh);
                    body.entry_seeds.push(fresh);
                }
                for (parameter, argument) in callee.blocks[0]
                    .parameters
                    .iter()
                    .zip(&callee.entry_arguments)
                {
                    map.insert(*parameter, map[argument]);
                }
                let mut replacement = Vec::new();
                for instruction in &callee.blocks[0].instructions {
                    if matches!(instruction.instruction, I::Portable(P::Drop { .. })) {
                        continue;
                    }
                    for destination in instruction.destinations() {
                        map.insert(
                            destination,
                            values.allocate(callee.value_type(destination), None),
                        );
                    }
                    let mut instruction = instruction.instruction.clone();
                    instruction.rewrite_values(|v| map[&v]);
                    replacement.push(instruction.with_span(entry.span.clone()));
                }
                let ir::Terminator::Return(result) = callee.blocks[0].terminator else {
                    unreachable!()
                };
                replacement.push(
                    I::Portable(P::Move {
                        destination: *destination,
                        source: map[&result],
                    })
                    .with_span(entry.span),
                );
                growth += callee.blocks[0].instructions.len();
                expanded.extend(replacement);
            }
            block.instructions = expanded;
        }
        if growth == 0 {
            continue;
        }
        body.values = values.finish();
        body.verify(&shared.signatures).map_err(|e| {
            FosterError::runtime(format!("invalid method inlining in {}: {e}", body.name))
        })?;
        let facts = flow::analyze(
            &shared.program.metadata,
            &shared.schemas,
            &shared.schemas[&id],
            &body,
            &shared.write_bindings[&id],
        )?;
        for index in original.values.len()..body.values.len() {
            if body.values.hint(index).is_some() || !facts.values[index].iter().all(scalar) {
                return Err(FosterError::runtime(format!(
                    "method inlining introduced non-scalar storage in {}",
                    body.name
                )));
            }
        }
        Arc::make_mut(&mut shared.program).bodies.insert(id, body);
        shared.facts.insert(id, Arc::new(facts));
        changed.push(id);
    }
    if changed.is_empty() {
        return Ok(before);
    }
    shared.preserve_storage()?;
    for id in changed {
        // The caller's existing owners, references, shapes, and cleanup bindings
        // must survive the expansion exactly; only scalar temporaries were added.
        let old = &before.program.bodies[&id];
        if before.places(id).references() != shared.places(id).references()
            || before.places(id).borrowed() != shared.places(id).borrowed()
            || before.write_bindings(id) != shared.write_bindings(id)
        {
            return Err(FosterError::runtime(format!(
                "method inlining changed original reference bindings in {}",
                old.name
            )));
        }
        for index in 0..old.values.len() {
            let value = old.values.value(index).unwrap();
            // An inlined assertion can make formerly opaque failure paths
            // unreachable. Retained facts may narrow, but never gain a shape.
            if shared
                .facts(id)
                .value_types(value)
                .iter()
                .any(|ty| !before.facts(id).value_types(value).contains(ty))
                || before.places(id).place(value) != shared.places(id).place(value)
            {
                return Err(FosterError::runtime(format!(
                    "method inlining changed original storage in {}",
                    old.name
                )));
            }
        }
    }
    Ok(shared)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calls(shared: &SharedProgram, name: &str) -> usize {
        let main = &shared.functions()[&shared.metadata().main.unwrap()];
        main.blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .filter(|entry| {
                matches!(&entry.instruction, I::Portable(P::CallMethod { function, .. })
                if shared.program.functions[function].name.ends_with(name))
            })
            .count()
    }

    #[test]
    fn borrowed_record_methods_inline_at_the_call_site() {
        let compilation = crate::compile(
            r#"
type Pair { left: Int, right: Int }
impl Pair {
    func sum() -> Int { self.left + self.right }
    func scaled(scale: Int) -> Int { self.left * scale }
}
func borrowed(pair: &Pair) -> Int { pair.sum() }
func next(counter: &Int) -> Int { counter = counter + 1
    counter }
func main() -> Int {
    let pair = Pair { left: 7, right: 3 }
    let before = pair.sum()
    pair.left = 8
    assert(pair.sum() == 11)
    assert(borrowed(pair) == 11)
    let counter = 3
    let scaled = pair.scaled(next(counter))
    assert(counter == 4)
    before + scaled
}
"#,
        )
        .unwrap();
        let before = compilation.shared_program(false).unwrap();
        let after = compilation.shared_program(true).unwrap();
        assert_eq!(calls(&before, ".sum"), 2);
        assert_eq!(calls(&after, ".sum"), 0);
        assert_eq!(calls(&after, ".scaled"), 0);
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
        // The shared baseline is immutable across optimization.
        assert_eq!(calls(&before, ".sum"), 2);
    }

    #[test]
    fn borrowed_record_method_failures_remain_checked() {
        for value in ["0", "-1"] {
            let source = format!(
                "type Item {{ value: Int }}\nimpl Item {{ func divide(divisor: Int) -> Int {{ self.value / divisor }} }}\nfunc main() -> Int {{ let item = Item {{ value: -9223372036854775808 }}\nitem.divide({value}) }}"
            );
            let compilation = crate::compile(&source).unwrap();
            assert_eq!(
                calls(&compilation.shared_program(true).unwrap(), ".divide"),
                0
            );
            for optimize in [false, true] {
                assert!(
                    crate::vm::run_with_options(
                        &compilation,
                        crate::vm::CompileOptions { optimize }
                    )
                    .is_err()
                );
            }
        }
        let compilation = crate::compile("type Item { value: Int }\nimpl Item { func checked(flag: Bool) -> Int { assert(flag)\nself.value } }\nfunc main() -> Int { let item = Item { value: 42 }\nitem.checked(false) }").unwrap();
        assert_eq!(
            calls(&compilation.shared_program(true).unwrap(), ".checked"),
            0
        );
        for optimize in [false, true] {
            assert!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .is_err()
            );
        }
    }

    #[test]
    fn mutation_and_managed_results_keep_their_calls() {
        let compilation = crate::compile(
            r#"
type Item { value: Int, text: String }
impl Item {
    func set(value: Int) -> () { self.value = value }
    func view_text() -> &[self] String { & self.text }
    func choose(flag: Bool) -> Int { branch flag { true -> self.value
        false -> 0 } }
}
func main() -> Int {
    let item = Item { value: 1, text: "kept" }
    item.set(42)
    let text = item.view_text()
    assert(text.length == 4)
    item.choose(true)
}
"#,
        )
        .unwrap();
        let after = compilation.shared_program(true).unwrap();
        for method in [".set", ".view_text", ".choose"] {
            assert_eq!(calls(&after, method), 1);
        }
        assert_eq!(
            crate::vm::run(&compilation).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }
}
