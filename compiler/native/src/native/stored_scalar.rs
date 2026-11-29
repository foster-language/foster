//! Reuse an immediately preceding scalar store to the exact same record field.
//! No fact survives another instruction, a call, or a control-flow edge.
use super::*;

pub(super) fn source(
    function: &NativeFunction,
    block: usize,
    index: usize,
    homes: &HashSet<u16>,
    backend: &NativeBackend<'_>,
) -> Option<ir::Value> {
    use ir::{Instruction as I, PortableInstruction as P};
    let body = &function.ir;
    let instructions = &body.blocks[block].instructions;
    let I::Portable(P::LoadField {
        destination,
        object,
        field,
        by_reference: false,
    }) = &instructions.get(index)?.instruction
    else {
        return None;
    };
    let I::Portable(P::StoreField {
        object: stored_object,
        field: stored_field,
        source,
    }) = &instructions.get(index.checked_sub(1)?)?.instruction
    else {
        return None;
    };
    if object != stored_object || field != stored_field {
        return None;
    }
    let NativeType::Object(layout) = body.value_type(*object) else {
        return None;
    };
    if backend.ir.contract_views.contains_key(&layout) {
        return None;
    }
    let LayoutKind::Record { record, fields, .. } = &backend.ir.layouts.get(layout).kind else {
        return None;
    };
    if backend.ir.program.metadata.records[record].interface {
        return None;
    }
    let slot = fields.iter().find(|slot| slot.name == *field)?;
    let physical = backend
        .ir
        .physical_layouts
        .record_field(layout, slot.index)?;
    // Physical I8 slots normally spell their load type as Byte. A Boolean's
    // semantic tag proves that its stored and loaded bits are already Bool.
    let ty = if physical.value.kind == ScalarKind::I8
        && physical.value.semantic == ValueSemantic::Bool
    {
        NativeType::Bool
    } else {
        super::dispatch::field_native_type(physical.value)
    };
    if physical.value.pointee.is_some()
        || !matches!(ty, NativeType::Int | NativeType::Float | NativeType::Bool)
        || body.value_type(*source) != ty
        || body.value_type(*destination) != ty
        || function.ownership()[block][index - 1].has_normal_actions()
        || function.ownership()[block][index].has_normal_actions()
        || body
            .values
            .hint(source.index())
            .is_some_and(|home| homes.contains(&home))
    {
        return None;
    }
    Some(*source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_scalar_store_removes_one_load_without_new_phis() {
        use super::super::program::prepare_with_options;
        for (ty, initial, update, result) in [
            ("Int", "40", "item.value + 1", "item.value + 1"),
            (
                "Bool",
                "false",
                "!item.value",
                "branch { item.value -> 42
else -> 0 }",
            ),
            (
                "Float",
                "40.0",
                "item.value + 1.0",
                "branch { item.value == 41.0 -> 42
else -> 0 }",
            ),
        ] {
            let source = format!(
                "type Item {{ value: {ty}, text: String }}\nfunc probe(item: Item) -> Int {{ item.value = {update}\n{result} }}\nfunc main() -> Int {{ probe(Item {{ value: {initial}, text: \"owned\" }}) }}"
            );
            let c = crate::compile(&source).unwrap();
            let options = CompileOptions { optimize: true };
            let p = prepare_with_options(&c, options).unwrap();
            let probe = p.functions.iter().find(|f| f.ir.name == "probe").unwrap();
            let name = format!(
                "foster_body_{}",
                probe.instance.ir_function.into_raw().into_u32()
            );
            let counts = |program: &PhysicalProgram| {
                let f = program
                    .functions
                    .iter()
                    .find(|f| {
                        program
                            .module
                            .declarations()
                            .get_function_decl(f.id)
                            .name
                            .as_deref()
                            == Some(name.as_str())
                    })
                    .unwrap();
                let loads = f
                    .body
                    .layout
                    .blocks()
                    .flat_map(|b| f.body.layout.block_insts(b))
                    .filter(|i| f.body.dfg.insts[*i].opcode().can_load())
                    .count();
                let parameters: usize = f
                    .body
                    .layout
                    .blocks()
                    .map(|b| f.body.dfg.block_params(b).len())
                    .sum();
                (loads, parameters)
            };
            let enabled = counts(&p.physical_ir().unwrap());
            let disabled =
                counts(&super::super::physical::without_uniqueness(&p, options).unwrap());
            assert_eq!(enabled.0 + 1, disabled.0, "{ty}");
            assert!(enabled.1 <= disabled.1, "{ty}");
        }
    }
}
