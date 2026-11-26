use super::*;
use ir::{Instruction as I, PortableInstruction as P, Value};

// Follow only identity copies and block parameters. Every published address,
// mutable use and unknown call invalidates the read-only proof.
fn reads_only(f: &ir::Function, value: Value, calls: Option<&[NativeFunction]>) -> bool {
    let mut aliases = HashSet::from([value]);
    loop {
        let before = aliases.len();
        let mut edge = |target: ir::Block, args: &[Value]| {
            for (&from, &to) in args.iter().zip(&f.blocks[target.0 as usize].parameters) {
                if aliases.contains(&from) {
                    aliases.insert(to);
                }
            }
        };
        edge(f.entry, &f.entry_arguments);
        for b in &f.blocks {
            for (to, args) in super::optimization::edges(&b.terminator) {
                edge(to, args);
            }
        }
        for e in f.blocks.iter().flat_map(|b| &b.instructions) {
            if let I::Portable(P::Move {
                source,
                destination,
            }) = e.instruction
                && aliases.contains(&source)
                && f.value_type(source) == f.value_type(destination)
            {
                aliases.insert(destination);
            }
        }
        if aliases.len() == before {
            break;
        }
    }
    let addressable = super::optimization::addressable_homes(f);
    if aliases.iter().any(|v| {
        f.values
            .hint(v.index())
            .is_some_and(|h| addressable.contains(&h))
    }) {
        return false;
    }
    for b in &f.blocks {
        if matches!(b.terminator, ir::Terminator::Return(v) if aliases.contains(&v)) {
            return false;
        }
        for e in &b.instructions {
            if !e.operands().iter().any(|v| aliases.contains(v)) {
                continue;
            }
            match &e.instruction {
                I::Portable(P::Move {
                    source,
                    destination,
                }) if f.value_type(*source) == f.value_type(*destination) => {}
                I::Portable(P::Drop { .. } | P::Index { .. }) => {}
                I::Call {
                    function,
                    arguments,
                    ..
                } if calls.is_some_and(|fs| {
                    fs.iter()
                        .find(|c| c.instance.ir_function == *function)
                        .is_some_and(|c| {
                            c.ir.parameters.len() == arguments.len()
                                && arguments.iter().zip(&c.ir.parameters).all(|(a, p)| {
                                    !aliases.contains(a) || reads_only(&c.ir, *p, None)
                                })
                        })
                }) => {}
                _ => return false,
            }
        }
    }
    true
}

/// The frame owns one reference. Literal evaluations acquire ordinary owned
/// references, including when a loop evaluates the same literal repeatedly.
/// The backing words are immutable and need no frame-exit cleanup.
pub(super) fn local_tables(
    b: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    f: &ir::Function,
    backend: &NativeBackend<'_>,
) -> Result<HashMap<Value, (ClifValue, LayoutId)>, FosterError> {
    let mut tables = HashMap::new();
    if !backend.fixed_windows {
        return Ok(tables);
    }
    let instructions = || f.blocks.iter().flat_map(|block| &block.instructions);
    let constants: HashMap<_, _> = instructions()
        .filter_map(|e| match e.instruction {
            I::Constant {
                destination,
                value: ir::Constant::Integer(x),
            } => Some((destination, x)),
            _ => None,
        })
        .collect();
    let ptr = module.target_config().pointer_type();
    let mut budget = 2048;
    for entry in instructions() {
        let I::Portable(P::MakeList {
            destination,
            elements,
            ..
        }) = &entry.instruction
        else {
            continue;
        };
        let NativeType::Object(layout) = f.value_type(*destination) else {
            continue;
        };
        let physical = backend.objects.layouts.physical.get(layout);
        if elements.len() < 4
            || physical.size > budget
            || !matches!(physical.kind, PhysicalKind::Buffer {element, ..} if element.kind == ScalarKind::I64 && element.pointee.is_none())
        {
            continue;
        }
        let Some(words) = elements
            .iter()
            .map(|v| constants.get(v).copied())
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        if !reads_only(f, *destination, None) {
            continue;
        }
        let (data, length, capacity, _) =
            super::handles::native_buffer_layout(layout, backend.objects)?;
        let id = module.numeric_table(words.into_iter().flat_map(i64::to_ne_bytes).collect())?;
        let global = module.declare_data_in_func(id, b.func);
        let source = b.ins().symbol_value(ptr, global);
        let slot = b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            physical.size,
            physical.align.trailing_zeros() as u8,
        ));
        let address = b.ins().stack_addr(ptr, slot, 0);
        super::ownership::initialize_object(
            b,
            module,
            address,
            layout,
            backend.objects.layouts.physical,
            backend.objects.descriptors,
        );
        let n = b.ins().iconst(ptr, elements.len() as i64);
        let zero = b.ins().iconst(ptr, 0);
        store_physical_value(b, address, data, source);
        store_physical_value(b, address, length, n);
        store_physical_value(b, address, capacity, zero);
        tables.insert(*destination, (address, layout));
        budget -= physical.size;
    }
    Ok(tables)
}

pub(super) fn factory(
    b: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    caller: &ir::Function,
    dest: Value,
    target: FunctionId,
    backend: &NativeBackend<'_>,
) -> Result<Option<ClifValue>, FosterError> {
    let Some(c) = backend
        .prepared_functions
        .iter()
        .find(|f| f.instance.ir_function == target)
    else {
        return Ok(None);
    };
    let [block] = c.ir.blocks.as_slice() else {
        return Ok(None);
    };
    let ir::Terminator::Return(result) = block.terminator else {
        return Ok(None);
    };
    let [poll, constants @ .., make] = block.instructions.as_slice() else {
        return Ok(None);
    };
    let I::RuntimeCall {
        helper: abi::CANCELLATION_POINT,
        signature,
        ..
    } = &poll.instruction
    else {
        return Ok(None);
    };
    let I::Portable(P::MakeList {
        destination,
        elements,
        ..
    }) = &make.instruction
    else {
        return Ok(None);
    };
    let NativeType::Object(layout) = caller.value_type(dest) else {
        return Ok(None);
    };
    if *destination != result
        || c.ir.value_type(result) != NativeType::Object(layout)
        || elements.len() < 8
        || !matches!(backend.ir.physical_layouts.get(layout).kind, PhysicalKind::Buffer{element,..} if element.kind==ScalarKind::I64 && element.pointee.is_none())
        || !reads_only(caller, dest, Some(backend.prepared_functions))
    {
        return Ok(None);
    }
    let mut words = HashMap::new();
    for e in constants {
        let I::Constant {
            destination,
            value: ir::Constant::Integer(x),
        } = e.instruction
        else {
            return Ok(None);
        };
        words.insert(destination, x as u64);
    }
    let Some(data) = elements
        .iter()
        .map(|v| words.get(v).copied())
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(None);
    };
    runtime_call(b, module, abi::CANCELLATION_POINT, signature, &[])?;
    super::portable::pooled_table(b, module, layout, data, true, backend.objects).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_factory_preserves_private_storage_for_writes() {
        let source = r#"
import core.list.List
func table() -> List<Int> { [2,3,5,7,11,13,17,19] }
func lookup(values: List<Int>, index: Int) -> Int { values[index] }
func main() -> Int {
    let i = 0
    let sum = 0
    while i < 8 {
        let local = [2,3,5,7,11,13,17,19]
        sum = sum + local[i]
        i = i + 1
    }
    assert(sum == 77)
    let changed = table()
    let original = table()
    changed[3] = 31
    assert(lookup(table(),3) == 7)
    assert(original[3] == 7)
    changed[3]
}
"#;
        let compilation = crate::compile(source).unwrap();
        let tmp = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let exe = tmp
                .path
                .join(format!("table-{optimize}{}", std::env::consts::EXE_SUFFIX));
            build_executable(&compilation, &exe, CompileOptions { optimize }).unwrap();
            let output = Command::new(exe).output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "31");
        }
    }
}
