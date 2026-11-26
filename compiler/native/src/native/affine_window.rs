//! Version straight-line float-buffer loops with affine integer subscripts.
//! Each arithmetic intermediate is affine, so testing *both endpoints*
//! proves signed overflow and buffer bounds for every intervening iteration.
use super::*;
use ir::{Instruction as I, PortableInstruction as P, Value};

fn arithmetic(
    b: &mut FunctionBuilder<'_>,
    op: BinaryOp,
    x: ClifValue,
    y: ClifValue,
    checked: bool,
) -> (ClifValue, Option<ClifValue>) {
    if checked {
        let (v, overflow) = match op {
            BinaryOp::Add => b.ins().sadd_overflow(x, y),
            BinaryOp::Subtract => b.ins().ssub_overflow(x, y),
            BinaryOp::Multiply => b.ins().smul_overflow(x, y),
            _ => unreachable!(),
        };
        (v, Some(overflow))
    } else {
        (
            match op {
                BinaryOp::Add => b.ins().iadd(x, y),
                BinaryOp::Subtract => b.ins().isub(x, y),
                BinaryOp::Multiply => b.ins().imul(x, y),
                _ => unreachable!(),
            },
            None,
        )
    }
}

mod paired;
use paired::PairedMap;

pub(super) fn emit(
    b: &mut FunctionBuilder<'_>,
    f: &NativeFunction,
    bi: usize,
    blocks: &[ClifBlock],
    values: &HashMap<Value, ClifValue>,
    backend: &NativeBackend<'_>,
) {
    let body = &f.ir.blocks[bi];
    let ir::Terminator::Jump {
        target,
        arguments: back,
    } = &body.terminator
    else {
        return;
    };
    let h = &f.ir.blocks[target.0 as usize];
    let ir::Terminator::Branch {
        condition,
        then_target,
        then_arguments: inputs,
        ..
    } = &h.terminator
    else {
        return;
    };
    let [hp, cmp] = h.instructions.as_slice() else {
        return;
    };
    let poll = |e: &ir::SpannedInstruction| {
        matches!(
            e.instruction,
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
        || inputs != &h.parameters
        || body.parameters.len() != inputs.len()
        || f.ownership()[bi]
            .iter()
            .chain(&f.ownership()[target.0 as usize])
            .any(|e| e.has_normal_actions())
    {
        return;
    }
    let I::Binary {
        operator: BinaryOp::Less,
        destination,
        left,
        right,
    } = cmp.instruction
    else {
        return;
    };
    if destination != *condition {
        return;
    }
    let pos = |v| h.parameters.iter().position(|&p| p == v);
    let (Some(ip), Some(ep)) = (pos(left), pos(right)) else {
        return;
    };
    let iv = body.parameters[ip];
    let end = body.parameters[ep];
    if back[ep] != end {
        return;
    }
    let stable = |v: Value| {
        body.parameters
            .iter()
            .position(|&p| p == v)
            .map_or_else(|| values.contains_key(&v), |j| back[j] == v)
    };
    // Restrict to loops with no carried dependence other than the induction
    // variable. The original back-edge values are reconstructed at the poll.
    let mut local = HashSet::new();
    let mut varying = HashSet::from([iv]);
    let mut owners = HashMap::new();
    let mut buffers = Vec::new();
    let mut step = None;
    for e in &body.instructions[1..] {
        if e.operands()
            .iter()
            .any(|&v| v != iv && !local.contains(&v) && !stable(v))
        {
            return;
        }
        match &e.instruction {
            I::Constant {
                value: ir::Constant::Integer(_),
                ..
            } => {}
            I::Binary {
                destination,
                operator: op @ (BinaryOp::Add | BinaryOp::Subtract | BinaryOp::Multiply),
                left,
                right,
            } => {
                if f.ir.value_type(*left) == NativeType::Int {
                    let (x, y) = (varying.contains(left), varying.contains(right));
                    if *op == BinaryOp::Multiply && x && y {
                        return;
                    }
                    if x || y {
                        varying.insert(*destination);
                    }
                    if *destination == back[ip]
                        && *op == BinaryOp::Add
                        && *left == iv
                        && stable(*right)
                    {
                        step = Some(*right);
                    }
                } else if f.ir.value_type(*left) != NativeType::Float {
                    return;
                }
            }
            I::RuntimeCall {
                helper: abi::REF_LOAD_PTR,
                destination,
                arguments,
                ..
            } if arguments.len() == 1 && f.ir.parameters.contains(&arguments[0]) => {
                owners.insert(*destination, (arguments[0], true));
            }
            I::Portable(P::Move {
                source,
                destination,
            }) if owners.contains_key(source)
                && f.ir.value_type(*source) == f.ir.value_type(*destination) =>
            {
                owners.insert(*destination, owners[source]);
            }
            I::Portable(P::Index { object, .. } | P::StoreIndex { object, .. }) => {
                let NativeType::Object(layout) = f.ir.value_type(*object) else {
                    return;
                };
                let PhysicalKind::Buffer {
                    element,
                    data_offset,
                    length_offset,
                    ..
                } = backend.ir.physical_layouts.get(layout).kind
                else {
                    return;
                };
                if element.kind != ScalarKind::F64 || element.pointee.is_some() {
                    return;
                }
                let key = owners.get(object).copied().unwrap_or((*object, false));
                if !stable(key.0) || !values.contains_key(&key.0) {
                    return;
                }
                if !buffers.iter().any(|&(k, _, _)| k == key) {
                    buffers.push((key, data_offset, length_offset));
                }
            }
            _ => return,
        }
        local.extend(e.destinations());
    }
    let (Some(step), Some(state)) = (step, b.failure_state) else {
        return;
    };
    // A repeated invariant read can move across the loop's stores only if
    // every written interval excludes its address. Index ranges also cover
    // disjoint subranges of a single list.
    let mut reads = Vec::new();
    let mut writes = Vec::new();
    for e in &body.instructions[1..] {
        match e.instruction {
            I::Portable(P::Index {
                object,
                index,
                destination,
                ..
            }) if !varying.contains(&index) => {
                reads.push((object, index, destination));
            }
            I::Portable(P::StoreIndex { object, index, .. }) => writes.push((object, index)),
            _ => {}
        }
    }
    if (buffers.len() < 2 && (reads.is_empty() || writes.is_empty()))
        || back
            .iter()
            .any(|&v| !local.contains(&v) && v != iv && !stable(v))
    {
        return;
    }
    let flags = MemFlagsData::trusted();
    let slow = b.create_block();
    let guard = b.create_block();
    let fast = b.create_block();
    let pending = b
        .ins()
        .load(types::I16, flags, state, abi::poll_state::POLL_FLAGS_OFFSET);
    b.ins().brif(pending, slow, &[], guard, &[]);
    b.switch_to_block(guard);
    let mut ok = b
        .ins()
        .icmp(IntCC::SignedLessThan, values[&iv], values[&end]);
    let unit = b.ins().icmp_imm_s(IntCC::Equal, values[&step], 1);
    ok = b.ins().band(ok, unit);
    let last = b.ins().iadd_imm_s(values[&end], -1);
    let mut ranges = HashMap::from([(iv, (values[&iv], last))]);
    let mut storage = HashMap::new();
    for (key, data_offset, length_offset) in buffers {
        let obj = if key.1 {
            b.ins().load(types::I64, flags, values[&key.0], 0)
        } else {
            values[&key.0]
        };
        let data = b.ins().load(types::I64, flags, obj, data_offset as i32);
        let len = b.ins().load(types::I64, flags, obj, length_offset as i32);
        storage.insert(key, (obj, data, len));
    }
    let endpoints = |m: &HashMap<Value, (ClifValue, ClifValue)>, v: Value| {
        m.get(&v)
            .copied()
            .unwrap_or_else(|| (values[&v], values[&v]))
    };
    for e in &body.instructions[1..] {
        match e.instruction {
            I::Constant {
                destination,
                value: ir::Constant::Integer(x),
            } => {
                let x = b.ins().iconst(types::I64, x);
                ranges.insert(destination, (x, x));
            }
            I::Binary {
                destination,
                operator,
                left,
                right,
            } if f.ir.value_type(left) == NativeType::Int => {
                let (x, y) = endpoints(&ranges, left);
                let (u, v) = endpoints(&ranges, right);
                let mut eval = |x, y| {
                    let (n, overflow) = arithmetic(b, operator, x, y, true);
                    let valid = b.ins().icmp_imm_s(IntCC::Equal, overflow.unwrap(), 0);
                    ok = b.ins().band(ok, valid);
                    n
                };
                let low = eval(x, u);
                let high = if (x, u) == (y, v) { low } else { eval(y, v) };
                ranges.insert(destination, (low, high));
            }
            I::Portable(P::Index { object, index, .. } | P::StoreIndex { object, index, .. }) => {
                let len = storage[&owners.get(&object).copied().unwrap_or((object, false))].2;
                let (a, z) = endpoints(&ranges, index);
                for i in [a, z] {
                    let valid = b.ins().icmp(IntCC::UnsignedLessThan, i, len);
                    ok = b.ins().band(ok, valid);
                }
            }
            _ => {}
        }
    }
    let index = b.append_block_param(fast, types::I64);
    let mut hoisted = HashMap::new();
    if !reads.is_empty() && !writes.is_empty() {
        let address = |b: &mut FunctionBuilder<'_>, object, i| {
            let key = owners.get(&object).copied().unwrap_or((object, false));
            let offset = b.ins().imul_imm_u(i, 8);
            b.ins().iadd(storage[&key].1, offset)
        };
        let mut addresses = Vec::new();
        for (object, i, destination) in reads {
            let ptr = address(b, object, endpoints(&ranges, i).0);
            for &(out, j) in &writes {
                // The header already proves iv < end. A read at the split
                // point belongs to the upper range on the same backing list.
                let root = |v| owners.get(&v).copied().unwrap_or((v, false));
                if root(object) == root(out) && i == end && j == iv {
                    continue;
                }
                let (a, z) = endpoints(&ranges, j);
                let first = address(b, out, a);
                let last = address(b, out, z);
                // Within valid f64 storage, element addresses are aligned
                // and ordered. Either stride direction is possible.
                let lo = b.ins().umin(first, last);
                let hi = b.ins().umax(first, last);
                let below = b.ins().icmp(IntCC::UnsignedLessThan, ptr, lo);
                let above = b.ins().icmp(IntCC::UnsignedGreaterThan, ptr, hi);
                let disjoint = b.ins().bor(below, above);
                ok = b.ins().band(ok, disjoint);
            }
            addresses.push((destination, ptr));
        }
        let preload = b.create_block();
        b.ins().brif(ok, preload, &[], slow, &[]);
        b.switch_to_block(preload);
        for (destination, ptr) in addresses {
            hoisted.insert(destination, b.ins().load(types::F64, flags, ptr, 0));
        }
        b.ins().jump(fast, &[values[&iv].into()]);
    } else if let Some(map) = PairedMap::recognize(f, &body.instructions[1..], iv)
        && back
            .iter()
            .enumerate()
            .all(|(j, v)| j == ip || (!local.contains(v) && *v != iv && stable(*v)))
        && owners
            .get(&map.stores[0].1)
            .copied()
            .unwrap_or((map.stores[0].1, false))
            == owners
                .get(&map.stores[1].1)
                .copied()
                .unwrap_or((map.stores[1].1, false))
    {
        let check = b.create_block();
        b.ins().brif(ok, check, &[], slow, &[]);
        b.switch_to_block(check);
        let address_range = |b: &mut FunctionBuilder<'_>, obj, i| {
            let data = storage[&owners.get(&obj).copied().unwrap_or((obj, false))].1;
            let (a, z) = ranges[&i];
            let mut address = |index| {
                let bytes = b.ins().imul_imm_u(index, 8);
                b.ins().iadd(data, bytes)
            };
            (address(a), address(z))
        };
        let input_ranges = map
            .loads
            .iter()
            .map(|&(_, obj, i)| address_range(b, obj, i))
            .collect::<Vec<_>>();
        let outputs = [0, 1].map(|j| {
            let (_, obj, i, _) = map.stores[j];
            address_range(b, obj, i)
        });
        let next = map.emit(
            b,
            &input_ranges,
            outputs,
            (values[&iv], values[&end]),
            state,
            fast,
        );
        let args = back
            .iter()
            .enumerate()
            .map(|(j, p)| {
                if j == ip {
                    next.into()
                } else {
                    values[p].into()
                }
            })
            .collect::<Vec<_>>();
        b.ins().jump(blocks[target.0 as usize], &args);
    } else {
        b.ins().brif(ok, fast, &[values[&iv].into()], slow, &[]);
    }
    b.switch_to_block(fast);
    let mut v = values.clone();
    v.insert(iv, index);
    for e in &body.instructions[1..] {
        if let I::Portable(P::Index { destination, .. }) = e.instruction
            && let Some(&value) = hoisted.get(&destination)
        {
            v.insert(destination, value);
            continue;
        }
        match e.instruction {
            I::Constant { destination, .. } => {
                v.insert(destination, ranges[&destination].0);
            }
            I::Binary {
                destination,
                operator,
                left,
                right,
            } => {
                let x = v[&left];
                let y = v[&right];
                let n = if f.ir.value_type(left) == NativeType::Int {
                    if varying.contains(&destination) {
                        arithmetic(b, operator, x, y, false).0
                    } else {
                        ranges[&destination].0
                    }
                } else {
                    match operator {
                        BinaryOp::Add => b.ins().fadd(x, y),
                        BinaryOp::Subtract => b.ins().fsub(x, y),
                        BinaryOp::Multiply => b.ins().fmul(x, y),
                        _ => unreachable!(),
                    }
                };
                v.insert(destination, n);
            }
            I::RuntimeCall { destination, .. } | I::Portable(P::Move { destination, .. }) => {
                let key = owners[&destination];
                let obj = storage
                    .get(&key)
                    .map(|entry| entry.0)
                    .unwrap_or_else(|| b.ins().load(types::I64, flags, values[&key.0], 0));
                v.insert(destination, obj);
            }
            I::Portable(P::Index { object, index, .. } | P::StoreIndex { object, index, .. }) => {
                let data = storage[&owners.get(&object).copied().unwrap_or((object, false))].1;
                let off = b.ins().imul_imm_u(v[&index], 8);
                let ptr = b.ins().iadd(data, off);
                if let I::Portable(P::Index { destination, .. }) = e.instruction {
                    let x = b.ins().load(types::F64, flags, ptr, 0);
                    v.insert(destination, x);
                }
                if let I::Portable(P::StoreIndex { source, .. }) = e.instruction {
                    b.ins().store(flags, v[&source], ptr, 0);
                }
            }
            _ => unreachable!(),
        }
    }
    let next = v[&back[ip]];
    let more = b.ins().icmp(IntCC::SignedLessThan, next, v[&end]);
    let pending = b
        .ins()
        .load(types::I16, flags, state, abi::poll_state::POLL_FLAGS_OFFSET);
    let clear = b.ins().icmp_imm_s(IntCC::Equal, pending, 0);
    let again = b.ins().band(more, clear);
    let resume = b.create_block();
    b.ins().brif(again, fast, &[next.into()], resume, &[]);
    b.switch_to_block(resume);
    let args = back.iter().map(|p| v[p].into()).collect::<Vec<_>>();
    b.ins().jump(blocks[target.0 as usize], &args);
    b.switch_to_block(slow);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invariant_read_tracks_overlapping_writes_in_either_direction() {
        let src = r#"
import core.list.List
func fill(input: &List<Float>, output: &List<Float>, start: Int, stride: Int) {
    for i in 0.range(3) {
        output[start+i*stride] = input[0]+input[0]
    }
}
func fill_lower(a: &List<Float>, split: Int) {
    for i in 0.range(split) {
        a[i] = a[split]+a[split]
    }
}
func main() -> Int {
    let a = [1.0,0.0,0.0,0.0]
    fill(a,a,3,-1)
    assert(a[0] == 1.0 && a[1] == 2.0 && a[3] == 2.0)
    fill(a,a,0,1)
    assert(a[0] == 2.0 && a[1] == 4.0 && a[2] == 4.0)
    let b = [5.0]
    fill(b,a,2,-1)
    assert(a[0] == 10.0 && a[1] == 10.0 && a[2] == 10.0)
    fill_lower(a,3)
    assert(a[0] == 4.0 && a[2] == 4.0 && a[3] == 2.0)
    0
}
"#;
        let c = crate::compile(src).unwrap();
        let tmp = TemporaryDirectory::create().unwrap();
        let exe = tmp
            .path
            .join(format!("disjoint{}", std::env::consts::EXE_SUFFIX));
        build_executable(&c, &exe, CompileOptions { optimize: true }).unwrap();
        let output = Command::new(exe).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn affine_stores_preserve_alias_order_and_checked_failures() {
        let src = r#"
import core.list.List
func copy(a: &List<Float>, b: &List<Float>, n: Int, offset: Int) {
    for i in 0.range(n) {
        b[i+1] = a[offset+i-offset]+a[0]
    }
}
func main() -> Int {
    let a = [1.0,0.0,0.0,0.0]
    copy(a,a,N,OFFSET)
    assert(a[3] == EXPECT)
    0
}
"#;
        let tmp = TemporaryDirectory::create().unwrap();
        for (n, offset, expect, success) in [
            ("3", "0", "4.0", true),
            ("0", "9223372036854775807", "0.0", true),
            ("3", "9223372036854775807", "0.0", false),
            ("4", "0", "0.0", false),
        ] {
            let c = crate::compile(
                &src.replace("OFFSET", offset)
                    .replace("EXPECT", expect)
                    .replace(",N,", &format!(",{n},")),
            )
            .unwrap();
            let run = |optimize| {
                let exe = tmp
                    .path
                    .join(format!("affine-{optimize}{}", std::env::consts::EXE_SUFFIX));
                build_executable(&c, &exe, CompileOptions { optimize }).unwrap();
                Command::new(exe).output().unwrap()
            };
            let a = run(false);
            let b = run(true);
            assert_eq!(b.status.success(), success);
            assert_eq!(a.status, b.status);
            assert_eq!(a.stdout, b.stdout);
            assert_eq!(a.stderr, b.stderr);
        }
    }
}
