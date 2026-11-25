//! Version small straight-line Float buffer kernels after their entry poll.
//! The checked body is also the deoptimization path: no work is replayed.
use super::*;

type Value = ir::Value;
enum Step {
    Load(Value, Value, i32),
    Store(Value, i32, Value),
    Float(Value, f64),
    Binary(Value, BinaryOp, Value, Value),
}

pub(super) struct Plan {
    base: Value,
    buffers: Vec<(Value, u32, u32)>,
    steps: Vec<Step>,
}

pub(super) fn plan(
    prepared: &NativeFunction,
    block_index: usize,
    layouts: &PhysicalRegistry,
) -> Option<Plan> {
    let f = &prepared.ir;
    let block = &f.blocks[block_index];
    let ir::Terminator::Return(result) = block.terminator else {
        return None;
    };
    if f.blocks.len() != 2
        || !(16..=192).contains(&block.instructions.len())
        || !matches!(
            block.instructions[0].instruction,
            ir::Instruction::RuntimeCall {
                helper: abi::CANCELLATION_POINT,
                ..
            }
        )
        || !matches!(block.instructions.last()?.instruction, ir::Instruction::Constant { destination, value: ir::Constant::Unit } if destination == result)
        || prepared.ownership()[block_index][1..]
            .iter()
            .any(|e| e.has_normal_actions())
    {
        return None;
    }

    let mut constants = HashMap::new();
    let mut offsets = HashMap::new();
    let mut sources = HashMap::new();
    let mut buffers = Vec::new();
    let mut steps = Vec::new();
    let mut base = None;
    let mut accesses = HashMap::<Value, u8>::new();
    for entry in &block.instructions[1..] {
        use ir::{Instruction as I, PortableInstruction as P};
        match &entry.instruction {
            I::RuntimeCall {
                helper: abi::REF_LOAD_PTR,
                destination,
                arguments,
                ..
            } => {
                let &[reference] = arguments.as_slice() else {
                    return None;
                };
                if !f.parameters.contains(&reference) {
                    return None;
                }
                let NativeType::Object(layout) = f.value_type(*destination) else {
                    return None;
                };
                let PhysicalKind::Buffer {
                    data_offset: data,
                    length_offset: length,
                    element,
                    ..
                } = layouts.get(layout).kind
                else {
                    return None;
                };
                if element.kind != ScalarKind::F64 || element.pointee.is_some() || element.size != 8
                {
                    return None;
                }
                if !buffers.contains(&(reference, data, length)) {
                    buffers.push((reference, data, length));
                }
                sources.insert(*destination, reference);
            }
            I::Portable(P::Move {
                source,
                destination,
            }) => {
                sources.insert(*destination, *sources.get(source)?);
            }
            I::Constant {
                destination,
                value: ir::Constant::Integer(k),
            } => {
                constants.insert(*destination, *k);
            }
            I::Binary {
                destination,
                operator: BinaryOp::Add,
                left,
                right,
            } if f.value_type(*left) == NativeType::Int => {
                let offset = *constants.get(right)?;
                if !(0..=4).contains(&offset)
                    || !block.parameters.contains(left)
                    || *base.get_or_insert(*left) != *left
                {
                    return None;
                }
                offsets.insert(*destination, offset as i32);
            }
            I::Portable(P::Index { object, index, .. } | P::StoreIndex { object, index, .. }) => {
                let reference = *sources.get(object)?;
                let offset =
                    if block.parameters.contains(index) && *base.get_or_insert(*index) == *index {
                        0
                    } else {
                        *offsets.get(index)?
                    };
                *accesses.entry(reference).or_default() |= 1 << offset;
                steps.push(match &entry.instruction {
                    I::Portable(P::Index { destination, .. }) => {
                        Step::Load(*destination, reference, offset * 8)
                    }
                    I::Portable(P::StoreIndex { source, .. }) => {
                        Step::Store(reference, offset * 8, *source)
                    }
                    _ => unreachable!(),
                });
            }
            I::Constant {
                destination,
                value: ir::Constant::Float(x),
            } => steps.push(Step::Float(*destination, *x)),
            I::Binary {
                destination,
                operator,
                left,
                right,
            } if f.value_type(*left) == NativeType::Float
                && matches!(
                    operator,
                    BinaryOp::Add | BinaryOp::Subtract | BinaryOp::Multiply
                ) =>
            {
                steps.push(Step::Binary(*destination, *operator, *left, *right))
            }
            I::Constant {
                value: ir::Constant::Unit,
                ..
            } => {}
            // Calls, reference replacements and size changes invalidate the proof.
            _ => return None,
        }
    }
    if buffers.len() != 2 || accesses.len() != 2 || accesses.values().any(|mask| *mask != 0b11111) {
        return None;
    }
    Some(Plan {
        base: base?,
        buffers,
        steps,
    })
}

impl Plan {
    pub(super) fn emit(
        &self,
        builder: &mut FunctionBuilder<'_>,
        module: &mut PhysicalModule,
        inputs: &HashMap<Value, ClifValue>,
        layouts: &LayoutRegistry,
    ) -> Result<(), FosterError> {
        let word = module.target_config().pointer_type();
        let base = inputs[&self.base];
        // With a nonnegative base, base+4 cannot wrap unsigned. Signed overflow
        // lands above every valid list length and takes the original checked path.
        let mut valid = builder
            .ins()
            .icmp_imm_s(IntCC::SignedGreaterThanOrEqual, base, 0);
        let last = builder.ins().iadd_imm_s(base, 4);
        let mut objects = Vec::new();
        for &(reference, data, length) in &self.buffers {
            let object = builder
                .ins()
                .load(word, MemFlagsData::trusted(), inputs[&reference], 0);
            let len = builder
                .ins()
                .load(word, MemFlagsData::trusted(), object, length as i32);
            let inside = builder.ins().icmp(IntCC::UnsignedLessThan, last, len);
            valid = builder.ins().band(valid, inside);
            objects.push((reference, object, data));
        }
        let fast = builder.create_block();
        let checked = builder.create_block();
        builder.set_cold_block(checked);
        builder.ins().brif(valid, fast, &[], checked, &[]);
        builder.switch_to_block(fast);
        let offset = builder.ins().imul_imm_u(base, 8);
        let mut windows = HashMap::new();
        for (reference, object, data) in objects {
            let data = builder
                .ins()
                .load(word, MemFlagsData::trusted(), object, data as i32);
            windows.insert(reference, builder.ins().iadd(data, offset));
        }
        let mut values = inputs.clone();
        let get = |v: &Value, values: &HashMap<Value, ClifValue>| {
            values
                .get(v)
                .or_else(|| inputs.get(v))
                .copied()
                .expect("verified float operand")
        };
        let mut definitions = HashMap::new();
        let mut stores = Vec::new();
        let mut packed = HashMap::new();
        let all_reads_first = self
            .steps
            .iter()
            .skip_while(|s| !matches!(s, Step::Store(..)))
            .all(|s| !matches!(s, Step::Load(..)));
        for step in &self.steps {
            match *step {
                Step::Load(v, r, k) => {
                    values.insert(
                        v,
                        builder
                            .ins()
                            .load(types::F64, MemFlagsData::trusted(), windows[&r], k),
                    );
                }
                Step::Store(r, k, v) => {
                    if all_reads_first {
                        stores.push((windows[&r], k, v));
                    } else {
                        store_physical_value(builder, windows[&r], k as u32, get(&v, &values));
                    }
                }
                Step::Float(v, x) => {
                    values.insert(v, builder.ins().f64const(x));
                }
                Step::Binary(v, op, l, r) => {
                    definitions.insert(v, (op, l, r));
                    let value = lower_binary(
                        builder,
                        module,
                        op,
                        NativeType::Float,
                        get(&l, &values),
                        get(&r, &values),
                        layouts,
                    )?;
                    values.insert(v, value);
                }
            }
        }
        for pair in stores.chunks(2) {
            if let &[(p, k, x), (q, j, y)] = pair
                && let (Some(&(op, a, b)), Some(&(other, c, d))) =
                    (definitions.get(&x), definitions.get(&y))
            {
                let left = pack(builder, a, c, &values, &definitions, &mut packed);
                let right = pack(builder, b, d, &values, &definitions, &mut packed);
                for (lane, ptr, offset, operator) in [(0, p, k, op), (1, q, j, other)] {
                    let v = packed_binary(builder, operator, left, right);
                    let scalar = builder.ins().extractlane(v, lane);
                    store_physical_value(builder, ptr, offset as u32, scalar);
                }
            } else {
                for &(ptr, k, v) in pair {
                    store_physical_value(builder, ptr, k as u32, get(&v, &values));
                }
            }
        }
        let unit = builder.ins().iconst(types::I8, 0);
        builder.ins().return_(&[unit]);
        builder.switch_to_block(checked);
        Ok(())
    }
}

// Build two independent expression trees together. Original scalar definitions
// stay available for unmatched uses; Cranelift removes dead scalar work.
fn pack(
    b: &mut FunctionBuilder<'_>,
    x: Value,
    y: Value,
    scalar: &HashMap<Value, ClifValue>,
    defs: &HashMap<Value, (BinaryOp, Value, Value)>,
    cache: &mut HashMap<(Value, Value), ClifValue>,
) -> ClifValue {
    if let Some(&v) = cache.get(&(x, y)) {
        return v;
    }
    let v = if x == y {
        b.ins().splat(types::F64X2, scalar[&x])
    } else if let (Some(&(op, a, c)), Some(&(other, d, e))) = (defs.get(&x), defs.get(&y))
        && op == other
    {
        let left = pack(b, a, d, scalar, defs, cache);
        let right = pack(b, c, e, scalar, defs, cache);
        packed_binary(b, op, left, right)
    } else {
        let v = b.ins().scalar_to_vector(types::F64X2, scalar[&x]);
        b.ins().insertlane(v, scalar[&y], 1)
    };
    cache.insert((x, y), v);
    v
}

fn packed_binary(
    b: &mut FunctionBuilder<'_>,
    op: BinaryOp,
    x: ClifValue,
    y: ClifValue,
) -> ClifValue {
    match op {
        BinaryOp::Add => b.ins().fadd(x, y),
        BinaryOp::Subtract => b.ins().fsub(x, y),
        BinaryOp::Multiply => b.ins().fmul(x, y),
        _ => unreachable!("validated floating kernel"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"
import core.list.List
func window(a: &List<Float>, b: &List<Float>, i: Int) {
    let high = a[i+4]
    a[i] = high+b[i]
    b[i+1] = a[i]+a[i+1]
    b[i+2] = a[i+2]+b[i+1]
    b[i+3] = a[i+3]+b[i+2]
    b[i+4] = high+b[i+3]
}
func main() -> Int {
    let a = [1.0,2.0,3.0,4.0,5.0,6.0]
    let b = [2.0,2.0,2.0,2.0,2.0,2.0]
    window(a,b,1)
    assert(a[1] == 8.0 && b[5] == 26.0)
    window(a,a,0)
    assert(a[0] == 6.0 && a[4] == 26.0)
    42
}
"#;

    #[test]
    fn fixed_window_preserves_aliases_and_checked_failures() {
        for call in [
            None,
            Some("window(a,b,-1)"),
            Some("window(a,b,9223372036854775807)"),
            Some("window(b,[1.0,2.0],0)"),
            Some("window([1.0],b,0)"),
        ] {
            let text = match call {
                Some(call) => SOURCE.replace("window(a,b,1)", call),
                None => SOURCE.to_owned(),
            };
            let compilation = crate::compile(&text).unwrap();
            let options = CompileOptions { optimize: true };
            let prepared = prepare_with_options(&compilation, options).unwrap();
            let function = prepared
                .functions
                .iter()
                .find(|f| f.ir.name == "window")
                .unwrap();
            assert!(
                (0..function.ir.blocks.len()).any(|b| plan(
                    function,
                    b,
                    prepared.physical_layouts()
                )
                .is_some())
            );
            let tmp = TemporaryDirectory::create().unwrap();
            let exe = tmp
                .path
                .join(format!("window{}", std::env::consts::EXE_SUFFIX));
            prepared.build_executable(&exe, options).unwrap();
            let run = Command::new(exe).output().unwrap();
            let stderr = String::from_utf8_lossy(&run.stderr);
            if call.is_some() {
                let control = tmp
                    .path
                    .join(format!("checked{}", std::env::consts::EXE_SUFFIX));
                build_executable(&compilation, &control, CompileOptions { optimize: false })
                    .unwrap();
                let checked = Command::new(control).output().unwrap();
                assert!(
                    !run.status.success() && !checked.status.success(),
                    "{stderr}"
                );
                assert!(
                    stderr.contains("index") || stderr.contains("overflow"),
                    "{stderr}"
                );
                assert_eq!(run.stderr, checked.stderr);
            } else {
                assert!(run.status.success(), "{stderr}");
                assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "42");
            }
        }
    }
}
