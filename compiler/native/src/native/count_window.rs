//! Version a counted adjacent-access loop. On scheduler activity the original
//! header receives the exact live state, before any further buffer access.
use super::*;
use ir::{Instruction as I, PortableInstruction as P};

pub(super) fn emit(
    b: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    f: &NativeFunction,
    bi: usize,
    blocks: &[ClifBlock],
    values: &HashMap<ir::Value, ClifValue>,
    backend: &NativeBackend<'_>,
) -> Result<(), FosterError> {
    let body = &f.ir.blocks[bi];
    let ir::Terminator::Jump {
        target,
        arguments: back,
    } = &body.terminator
    else {
        return Ok(());
    };
    let header = &f.ir.blocks[target.0 as usize];
    let ir::Terminator::Branch {
        condition,
        then_target,
        then_arguments: inputs,
        ..
    } = &header.terminator
    else {
        return Ok(());
    };
    let [hp, compare] = header.instructions.as_slice() else {
        return Ok(());
    };
    let poll = |i: &ir::SpannedInstruction| {
        matches!(
            i.instruction,
            I::RuntimeCall {
                helper: abi::CANCELLATION_POINT,
                ..
            }
        )
    };
    if then_target.0 as usize != bi
        || !poll(hp)
        || !body.instructions.first().is_some_and(poll)
        || !b.context_is_shared
        || body.parameters.len() != inputs.len()
        || f.ownership()[bi]
            .iter()
            .chain(&f.ownership()[target.0 as usize])
            .any(|e| e.has_normal_actions() || !e.failure.releases.is_empty())
    {
        return Ok(());
    }
    let I::Binary {
        destination,
        operator: BinaryOp::Less,
        left,
        right,
    } = compare.instruction
    else {
        return Ok(());
    };
    if destination != *condition {
        return Ok(());
    }
    let pos = |v| header.parameters.iter().position(|&p| p == v);
    let body_arg = |v| {
        inputs
            .iter()
            .position(|&p| p == v)
            .map(|i| body.parameters[i])
    };
    let (Some(ip), Some(ep), Some(iv), Some(end)) =
        (pos(left), pos(right), body_arg(left), body_arg(right))
    else {
        return Ok(());
    };
    if !inputs.iter().all(|x| pos(*x).is_some()) || back[ep] != end {
        return Ok(());
    }
    let mut buffer = None;
    let mut loaded = HashSet::new();
    let mut previous = None;
    let mut step = None;
    for e in &body.instructions[1..] {
        match &e.instruction {
            I::RuntimeCall {
                helper: abi::REF_LOAD_PTR,
                destination,
                arguments,
                ..
            } if arguments.len() == 1 && f.ir.parameters.contains(&arguments[0]) => {
                if buffer.is_some_and(|v| v != arguments[0]) {
                    return Ok(());
                }
                buffer = Some(arguments[0]);
                loaded.insert(*destination);
            }
            I::Portable(P::Move {
                source,
                destination,
            }) if loaded.contains(source)
                && f.ir.value_type(*source) == f.ir.value_type(*destination) =>
            {
                loaded.insert(*destination);
            }
            I::Binary {
                destination,
                operator: BinaryOp::Add,
                left,
                right,
            } if *destination == back[ip] && *left == iv => {
                step = Some(*right);
            }
            I::Binary {
                destination,
                operator: BinaryOp::Subtract,
                left,
                right,
            } if *left == iv && previous.is_none() => {
                previous = Some((*destination, *right));
            }
            I::Binary {
                operator: BinaryOp::Subtract,
                left,
                ..
            } if f.ir.value_type(*left) == NativeType::Int => {}
            I::Portable(P::Index { object, index, .. } | P::StoreIndex { object, index, .. })
                if loaded.contains(object)
                    && (*index == iv || previous.is_some_and(|(v, _)| v == *index)) => {}
            _ => return Ok(()),
        }
    }
    let (Some(reference), Some(step), Some((prev, one))) = (buffer, step, previous) else {
        return Ok(());
    };
    // Both unit increments must be invariant on the back edge.
    let stable = |v: ir::Value| {
        if let Some(k) = body.parameters.iter().position(|&p| p == v) {
            pos(inputs[k]).is_some_and(|p| back[p] == v)
        } else {
            !body
                .instructions
                .iter()
                .any(|e| e.destinations().contains(&v))
                && values.contains_key(&v)
        }
    };
    if !stable(one) || !stable(step) || !values.contains_key(&reference) {
        return Ok(());
    }
    let Some(object) = loaded.iter().next() else {
        return Ok(());
    };
    let NativeType::Object(layout) = f.ir.value_type(*object) else {
        return Ok(());
    };
    let PhysicalKind::Buffer {
        data_offset,
        length_offset,
        element,
        ..
    } = backend.ir.physical_layouts.get(layout).kind
    else {
        return Ok(());
    };
    if element.kind != ScalarKind::I64 || element.pointee.is_some() {
        return Ok(());
    }
    let Some(state) = b.failure_state else {
        return Ok(());
    };
    let flags = MemFlagsData::trusted();
    let poll_flags = |b: &mut FunctionBuilder<'_>| {
        b.ins()
            .load(types::I16, flags, state, abi::poll_state::POLL_FLAGS_OFFSET)
    };
    let slow = b.create_block();
    let guard = b.create_block();
    let pending = poll_flags(b);
    b.ins().brif(pending, slow, &[], guard, &[]);
    b.switch_to_block(guard);
    let obj = b.ins().load(types::I64, flags, values[&reference], 0);
    let len = b.ins().load(types::I64, flags, obj, length_offset as i32);
    let mut ok = b
        .ins()
        .icmp(IntCC::UnsignedLessThanOrEqual, values[&end], len);
    for (op, v, k) in [
        (IntCC::SignedGreaterThan, iv, 0),
        (IntCC::Equal, step, 1),
        (IntCC::Equal, one, 1),
    ] {
        let test = b.ins().icmp_imm_s(op, values[&v], k);
        ok = b.ins().band(ok, test);
    }
    let nonempty = b
        .ins()
        .icmp(IntCC::SignedLessThan, values[&iv], values[&end]);
    ok = b.ins().band(ok, nonempty);
    let fast = b.create_block();
    let data = b.ins().load(types::I64, flags, obj, data_offset as i32);
    // An unchanged parameter is dominated by its entry value. A changing
    // parameter is needed only if this iteration reads it, including on exit.
    let mut read: HashSet<_> = back.iter().copied().collect();
    for inst in &body.instructions {
        read.extend(inst.operands());
    }
    read.extend([iv, end]);
    let carried: Vec<_> = body
        .parameters
        .iter()
        .copied()
        .zip(inputs)
        .filter_map(|(p, input)| {
            let incoming = back[pos(*input)?];
            (incoming != p && read.contains(&p)).then_some((p, incoming))
        })
        .collect();
    let args = carried
        .iter()
        .map(|(p, _)| {
            let ty = b.func.dfg.value_type(values[p]);
            b.append_block_param(fast, ty);
            values[p].into()
        })
        .collect::<Vec<_>>();
    b.ins().brif(ok, fast, &args, slow, &[]);
    b.switch_to_block(fast);
    b.set_cleanup(Vec::new());
    let mut v = values.clone();
    for ((p, _), &param) in carried.iter().zip(b.block_params(fast)) {
        v.insert(*p, param);
    }
    for e in &body.instructions[1..] {
        match e.instruction {
            I::RuntimeCall { destination, .. } | I::Portable(P::Move { destination, .. }) => {
                v.insert(destination, obj);
            }
            I::Binary {
                destination,
                operator,
                left,
                right,
            } => {
                let n = if destination == back[ip] {
                    b.ins().iadd_imm_s(v[&iv], 1)
                } else if destination == prev {
                    b.ins().iadd_imm_s(v[&iv], -1)
                } else {
                    lower_binary(
                        b,
                        module,
                        operator,
                        NativeType::Int,
                        v[&left],
                        v[&right],
                        backend.ir.layouts,
                    )?
                };
                v.insert(destination, n);
            }
            I::Portable(P::Index { index, .. } | P::StoreIndex { index, .. }) => {
                let off = b.ins().imul_imm_u(v[&index], 8);
                let ptr = b.ins().iadd(data, off);
                if let I::Portable(P::Index { destination, .. }) = e.instruction {
                    let x = b.ins().load(types::I64, flags, ptr, 0);
                    v.insert(destination, x);
                }
                if let I::Portable(P::StoreIndex { source, .. }) = e.instruction {
                    store_physical_value(b, ptr, 0, v[&source]);
                }
            }
            _ => unreachable!(),
        }
    }
    let next = carried
        .iter()
        .map(|(_, incoming)| v[incoming].into())
        .collect::<Vec<_>>();
    let head = back.iter().map(|x| v[x].into()).collect::<Vec<_>>();
    let more = b.ins().icmp(IntCC::SignedLessThan, v[&back[ip]], v[&end]);
    let pending = poll_flags(b);
    let clear = b.ins().icmp_imm_s(IntCC::Equal, pending, 0);
    let repeat = b.ins().band(more, clear);
    let resume = b.create_block();
    b.ins().brif(repeat, fast, &next, resume, &[]);
    b.switch_to_block(resume);
    b.ins().jump(blocks[target.0 as usize], &head);
    b.switch_to_block(slow);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counted_recurrence_preserves_live_values_and_first_overflow() {
        let source = r#"
import core.list.List
func row(v: &List<Int>, end: Int) -> Int {
    let old = v[0]
    let previous = 0
    for i in 1.range(end) {
        let current = v[i]
        v[i-1] = previous
        previous = current-old-previous
        old = current
    }
    previous
}
func main() -> Int {
    let v = [0,3,9,LAST]
    let last = row(v,4)
    assert(v[0] == 0 && v[1] == 3 && v[2] == 3)
    last
}
"#;
        let tmp = TemporaryDirectory::create().unwrap();
        for (last, success) in [("18", true), ("(-9223372036854775807 - 1)", false)] {
            let c = crate::compile(&source.replace("LAST", last)).unwrap();
            let run = |optimize| {
                let exe = tmp
                    .path
                    .join(format!("row-{optimize}{}", std::env::consts::EXE_SUFFIX));
                build_executable(&c, &exe, CompileOptions { optimize }).unwrap();
                Command::new(exe).output().unwrap()
            };
            let baseline = run(false);
            let optimized = run(true);
            assert_eq!(optimized.status.success(), success);
            assert_eq!(optimized.status, baseline.status);
            assert_eq!(optimized.stdout, baseline.stdout);
            assert_eq!(optimized.stderr, baseline.stderr);
            if success {
                assert_eq!(String::from_utf8_lossy(&optimized.stdout).trim(), "6");
            } else {
                assert!(String::from_utf8_lossy(&optimized.stderr).contains("overflow"));
            }
        }
    }
}
