//! Version the descending search `while items[row+i] > limit { i -= 1 }`.
//! Enter after a successful checked iteration. On a poll or a match, return
//! the current cursor to the original header, including its failure cleanup.
use super::*;
use ir::{Instruction as I, PortableInstruction as P};

pub(super) fn emit(
    b: &mut FunctionBuilder<'_>,
    f: &NativeFunction,
    index: usize,
    blocks: &[ClifBlock],
    values: &HashMap<ir::Value, ClifValue>,
    backend: &NativeBackend<'_>,
) -> bool {
    let body = &f.ir.blocks[index];
    let ir::Terminator::Jump {
        target,
        arguments: back,
    } = &body.terminator
    else {
        return false;
    };
    let h = &f.ir.blocks[target.0 as usize];
    let ir::Terminator::Branch {
        condition,
        else_target,
        else_arguments: incoming,
        ..
    } = &h.terminator
    else {
        return false;
    };
    let is_poll = |e: &ir::SpannedInstruction| {
        matches!(
            e.instruction,
            I::RuntimeCall {
                helper: abi::CANCELLATION_POINT,
                ..
            }
        )
    };
    if !b.context_is_shared {
        return false;
    }
    // Poll placement can split the false edge with an identity forwarding block.
    let bridge = else_target.0 as usize;
    let via_bridge = bridge != index;
    let expected_parent = if via_bridge {
        bridge
    } else {
        target.0 as usize
    };
    if via_bridge {
        let block = &f.ir.blocks[bridge];
        if !matches!(&block.terminator, ir::Terminator::Jump{target,arguments}
            if target.0 as usize==index && arguments==&block.parameters)
            || !block.instructions.iter().all(is_poll)
            || f.ownership()[bridge].iter().any(|e| e.has_normal_actions())
        {
            return false;
        }
    }
    let mut body_ins = body.instructions.as_slice();
    if body_ins.first().is_some_and(is_poll) {
        body_ins = &body_ins[1..]
    }
    let (unit, sub) = match body_ins {
        [one, sub] => {
            let I::Constant {
                destination,
                value: ir::Constant::Integer(1),
            } = one.instruction
            else {
                return false;
            };
            (Some(destination), sub)
        }
        [sub] => (None, sub),
        _ => return false,
    };
    let (hp, add, reference, load, cmp, not) = match h.instructions.as_slice() {
        [hp, add, load, cmp, not] => (hp, add, None, load, cmp, not),
        [hp, add, reference, load, cmp, not] => (hp, add, Some(reference), load, cmp, not),
        _ => return false,
    };
    if !is_poll(hp)
        || f.ownership()[index]
            .iter()
            .chain(&f.ownership()[target.0 as usize])
            .any(|e| e.has_normal_actions())
    {
        return false;
    }
    let I::Binary {
        destination: next,
        operator: BinaryOp::Subtract,
        left: current,
        right,
    } = sub.instruction
    else {
        return false;
    };
    let I::Binary {
        destination: offset,
        operator: BinaryOp::Add,
        left: row,
        right: cursor,
    } = add.instruction
    else {
        return false;
    };
    let I::Portable(P::Index {
        destination: sample,
        object,
        index: subscript,
    }) = load.instruction
    else {
        return false;
    };
    let I::Binary {
        destination: above,
        operator: BinaryOp::Greater,
        left: tested,
        right: limit,
    } = cmp.instruction
    else {
        return false;
    };
    let I::Unary {
        destination: done,
        operator: UnaryOp::Not,
        operand,
    } = not.instruction
    else {
        return false;
    };
    if unit.is_some_and(|v| v != right)
        || offset != subscript
        || tested != sample
        || operand != above
        || *condition != done
    {
        return false;
    }
    // All body arguments used below must have arrived on this predicate's
    // false edge, including invariant SSA temporaries forwarded on the back edge.
    if f.ir.entry.0 as usize == index
        || (via_bridge && f.ir.entry.0 as usize == bridge)
        || f.ir.blocks.iter().enumerate().any(|(j, block)| {
            super::optimization::edges(&block.terminator)
                .into_iter()
                .enumerate()
                .any(|(edge, (dest, _))| {
                    (dest.0 as usize == index
                        && (j != expected_parent || edge != usize::from(!via_bridge)))
                        || (via_bridge
                            && dest.0 as usize == bridge
                            && (j != target.0 as usize || edge != 1))
                })
        })
    {
        return false;
    }
    let header_pos = |v| h.parameters.iter().position(|&x| x == v);
    let origin = |v| {
        body.parameters
            .iter()
            .position(|&x| x == v)
            .map(|i| incoming[i])
    };
    let (Some(r), Some(i), Some(t)) = (header_pos(row), header_pos(cursor), header_pos(limit))
    else {
        return false;
    };
    let stable = |k: usize| origin(back[k]) == Some(h.parameters[k]);
    if origin(current) != Some(cursor) || back[i] != next || !stable(r) || !stable(t) {
        return false;
    }
    let (owner, indirect) = if let Some(inst) = reference {
        let I::RuntimeCall {
            helper: abi::REF_LOAD_PTR,
            destination,
            ref arguments,
            ..
        } = inst.instruction
        else {
            return false;
        };
        if destination != object || arguments.len() != 1 || !f.ir.parameters.contains(&arguments[0])
        {
            return false;
        }
        (values[&arguments[0]], true)
    } else {
        let Some(o) = header_pos(object) else {
            return false;
        };
        if !stable(o) {
            return false;
        }
        (values[&back[o]], false)
    };
    // A skipped iteration must reproduce every other SSA argument on the
    // back edge. Accept identity, invariant values and the known comparison.
    let defined = |v| {
        h.instructions
            .iter()
            .chain(&body.instructions)
            .any(|e| e.destinations().contains(&v))
    };
    for (k, &v) in back.iter().enumerate() {
        if k == i {
            continue;
        }
        let source = origin(v).unwrap_or(v);
        if h.parameters.contains(&source) {
            if source != h.parameters[k] {
                return false;
            }
        } else if defined(source) && source != above && source != done && Some(source) != unit {
            return false;
        }
    }
    let NativeType::Object(layout) = f.ir.value_type(object) else {
        return false;
    };
    let PhysicalKind::Buffer {
        element,
        data_offset,
        length_offset,
        ..
    } = backend.ir.physical_layouts.get(layout).kind
    else {
        return false;
    };
    if element.kind != ScalarKind::I64
        || element.pointee.is_some()
        || f.ir.value_type(sample) != NativeType::Int
    {
        return false;
    }
    let Some(state) = b.failure_state else {
        return false;
    };
    let flags = MemFlagsData::trusted();
    // A hoisted decrement operand must remain one on every accelerated trip.
    if unit.is_none()
        && (h.parameters.contains(&right) || body.parameters.contains(&right) || defined(right))
    {
        return false;
    }
    let obj = if indirect {
        b.ins().load(types::I64, flags, owner, 0)
    } else {
        owner
    };
    let base = values[&back[r]];
    let initial = values[&next];
    let threshold = values[&back[t]];
    let sentinel = b.create_block();
    let scan = b.create_block();
    let probe = b.create_block();
    let resume = b.create_block();
    let idx = b.append_block_param(scan, types::I64);
    let resumed = b.append_block_param(resume, types::I64);
    // Nonnegative signed operands sum without unsigned wrap. If the sum is
    // below length, every offset down to base is a valid element.
    let len = b.ins().load(types::I64, flags, obj, length_offset as i32);
    let sum = b.ins().iadd(base, initial);
    let fits = b.ins().icmp(IntCC::UnsignedLessThan, sum, len);
    let signs = b.ins().bor(base, initial);
    let positive = b
        .ins()
        .icmp_imm_s(IntCC::SignedGreaterThanOrEqual, signs, 0);
    let mut valid = b.ins().band(fits, positive);
    if unit.is_none() {
        let single = b.ins().icmp_imm_s(IntCC::Equal, values[&right], 1);
        valid = b.ins().band(valid, single);
    }
    b.ins()
        .brif(valid, sentinel, &[], resume, &[initial.into()]);
    b.switch_to_block(sentinel);
    let data = b.ins().load(types::I64, flags, obj, data_offset as i32);
    let start = b.ins().imul_imm_u(base, 8);
    let ptr = b.ins().iadd(data, start);
    let first = b.ins().load(types::I64, flags, ptr, 0);
    let stops = b.ins().icmp(IntCC::SignedLessThanOrEqual, first, threshold);
    b.ins()
        .brif(stops, scan, &[initial.into()], resume, &[initial.into()]);
    b.switch_to_block(scan);
    let pending = b
        .ins()
        .load(types::I16, flags, state, abi::poll_state::POLL_FLAGS_OFFSET);
    b.ins().brif(pending, resume, &[idx.into()], probe, &[]);
    b.switch_to_block(probe);
    let off = b.ins().imul_imm_u(idx, 8);
    let address = b.ins().iadd(ptr, off);
    let x = b.ins().load(types::I64, flags, address, 0);
    let more = b.ins().icmp(IntCC::SignedGreaterThan, x, threshold);
    let dec = b.ins().iadd_imm_s(idx, -1);
    b.ins()
        .brif(more, scan, &[dec.into()], resume, &[idx.into()]);
    b.switch_to_block(resume);
    let args = back
        .iter()
        .enumerate()
        .map(|(k, v)| {
            if k == i {
                resumed.into()
            } else {
                values[v].into()
            }
        })
        .collect::<Vec<_>>();
    b.ins().jump(blocks[target.0 as usize], &args);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descending_search_preserves_matches_and_checked_failures() {
        let source = r#"
import core.list.List
func search(items: &List<Int>, row: Int, initial: Int, limit: Int) -> Int {
    let i = initial
    while items[row+i] > limit { i = i-1 }
    i
}
func main() -> Int {
    let a = [0,5,7,9,12,17]
    CALL
}
"#;
        let tmp = TemporaryDirectory::create().unwrap();
        for (call, expected) in [
            ("search(a,1,4,7)", Some("1")),
            ("search(a,1,4,0)", Some("-1")), // The match precedes the proposed row.
            ("search(a,-1,5,7)", Some("3")),
            ("search(a,0,5,-1)", None),
            ("search(a,1,9223372036854775807,0)", None),
        ] {
            let c = crate::compile(&source.replace("CALL", call)).unwrap();
            let run = |optimize| {
                let path = tmp
                    .path
                    .join(format!("search-{optimize}{}", std::env::consts::EXE_SUFFIX));
                build_executable(&c, &path, CompileOptions { optimize }).unwrap();
                Command::new(path).output().unwrap()
            };
            let checked = run(false);
            let optimized = run(true);
            assert_eq!(optimized.status.success(), expected.is_some());
            assert_eq!(optimized.status, checked.status);
            assert_eq!(optimized.stdout, checked.stdout);
            assert_eq!(optimized.stderr, checked.stderr);
            if let Some(answer) = expected {
                assert_eq!(String::from_utf8_lossy(&optimized.stdout).trim(), answer);
            }
        }
    }
}
