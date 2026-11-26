use super::*;

// Recognize a two-lane map with four contiguous inputs and opposing stride-two
// stores. Keep the vector schedule independent of source names and field order.
#[derive(Default)]
pub(super) struct PairedMap {
    pub(super) loads: Vec<(Value, Value, Value)>,
    math: Vec<(Value, BinaryOp, Value, Value)>,
    pub(super) stores: Vec<(Value, Value, Value, i64)>,
}

impl PairedMap {
    pub(super) fn recognize(
        f: &NativeFunction,
        body: &[ir::SpannedInstruction],
        iv: Value,
    ) -> Option<Self> {
        let mut map = Self::default();
        let mut stride = HashMap::from([(iv, 1i64)]);
        let mut constants = HashMap::new();
        let mut packed = HashSet::new();
        for e in body {
            match e.instruction {
                I::Constant {
                    destination,
                    value: ir::Constant::Integer(n),
                } => {
                    constants.insert(destination, n);
                }
                I::Binary {
                    destination,
                    operator,
                    left,
                    right,
                } if f.ir.value_type(left) == NativeType::Int => {
                    let a = stride.get(&left).copied().unwrap_or(0);
                    let b = stride.get(&right).copied().unwrap_or(0);
                    let n = match operator {
                        BinaryOp::Add => a.checked_add(b)?,
                        BinaryOp::Subtract => a.checked_sub(b)?,
                        BinaryOp::Multiply if a == 0 && b == 0 => 0,
                        BinaryOp::Multiply if a == 0 => b.checked_mul(*constants.get(&left)?)?,
                        BinaryOp::Multiply if b == 0 => a.checked_mul(*constants.get(&right)?)?,
                        _ => return None,
                    };
                    stride.insert(destination, n);
                }
                I::Portable(P::Index {
                    destination,
                    object,
                    index,
                }) => {
                    if stride.get(&index) != Some(&1) {
                        return None;
                    }
                    packed.insert(destination);
                    map.loads.push((destination, object, index));
                }
                I::Binary {
                    destination,
                    operator,
                    left,
                    right,
                } => {
                    if !packed.contains(&left) || !packed.contains(&right) {
                        return None;
                    }
                    packed.insert(destination);
                    map.math.push((destination, operator, left, right));
                }
                I::Portable(P::StoreIndex {
                    object,
                    index,
                    source,
                }) => {
                    if !packed.contains(&source) {
                        return None;
                    }
                    map.stores
                        .push((source, object, index, *stride.get(&index)?));
                }
                _ => {} // The enclosing affine proof has already validated these instructions.
            }
        }
        (map.loads.len() == 4
            && map.stores.len() == 2
            && map.stores[0].3 == 2
            && map.stores[1].3 == -2)
            .then_some(map)
    }

    /// Return the first uncommitted iteration on a poll or a short scalar tail.
    pub(super) fn emit(
        self,
        b: &mut FunctionBuilder<'_>,
        input_ranges: &[(ClifValue, ClifValue)],
        outputs: [(ClifValue, ClifValue); 2],
        (initial, end): (ClifValue, ClifValue),
        state: ClifValue,
        fast: ClifBlock,
    ) -> ClifValue {
        let flags = MemFlagsData::trusted();
        // Opposite parity gives the two output streams distinct elements even
        // where their enclosing intervals overlap.
        let parity = b.ins().bxor(outputs[0].0, outputs[1].0);
        let parity = b.ins().band_imm_s(parity, 8);
        let mut exclusive = b.ins().icmp_imm_s(IntCC::NotEqual, parity, 0);
        let lo = b.ins().umin(outputs[0].0, outputs[1].1);
        let hi = b.ins().umax(outputs[0].1, outputs[1].0);
        let mut inputs = Vec::new();
        for &(first, last) in input_ranges {
            let before = b.ins().icmp(IntCC::UnsignedLessThan, last, lo);
            let after = b.ins().icmp(IntCC::UnsignedGreaterThan, first, hi);
            let separate = b.ins().bor(before, after);
            exclusive = b.ins().band(exclusive, separate);
            inputs.push(first);
        }
        let count = b.ins().isub(end, initial);
        let enough = b
            .ins()
            .icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, count, 2);
        let ready = b.ins().band(exclusive, enough);
        let pair = b.create_block();
        let second = b.create_block();
        let resume = b.create_block();
        let offset = b.append_block_param(pair, types::I64);
        let restart = b.append_block_param(resume, types::I64);
        let zero = b.ins().iconst(types::I64, 0);
        b.ins()
            .brif(ready, pair, &[zero.into()], fast, &[initial.into()]);
        b.switch_to_block(pair);
        let bytes = b.ins().imul_imm_u(offset, 8);
        let mut packed = HashMap::new();
        for (&(dst, _, _), base) in self.loads.iter().zip(inputs) {
            let ptr = b.ins().iadd(base, bytes);
            // The scalar layout guarantees eight-byte alignment only.
            packed.insert(dst, b.ins().load(types::F64X2, MemFlagsData::new(), ptr, 0));
        }
        for (dst, op, x, y) in self.math {
            let (x, y) = (packed[&x], packed[&y]);
            let v = match op {
                BinaryOp::Add => b.ins().fadd(x, y),
                BinaryOp::Subtract => b.ins().fsub(x, y),
                BinaryOp::Multiply => b.ins().fmul(x, y),
                _ => unreachable!(),
            };
            packed.insert(dst, v);
        }
        let spread = b.ins().iadd(bytes, bytes);
        let low = b.ins().iadd(outputs[0].0, spread);
        let high = b.ins().isub(outputs[1].0, spread);
        let write_lane = |b: &mut FunctionBuilder<'_>, lane: u8| {
            let front = b.ins().extractlane(packed[&self.stores[0].0], lane);
            let back = b.ins().extractlane(packed[&self.stores[1].0], lane);
            b.ins().store(flags, front, low, 16 * i32::from(lane));
            b.ins().store(flags, back, high, -16 * i32::from(lane));
        };
        let next = b.ins().iadd_imm_s(offset, 1);
        write_lane(b, 0);
        let poll = |b: &mut FunctionBuilder<'_>| {
            b.ins()
                .load(types::I16, flags, state, abi::poll_state::POLL_FLAGS_OFFSET)
        };
        let pending = poll(b);
        b.ins().brif(pending, resume, &[next.into()], second, &[]);
        b.switch_to_block(second);
        write_lane(b, 1);
        let next = b.ins().iadd_imm_s(next, 1);
        let remaining = b.ins().isub(count, next);
        let enough = b
            .ins()
            .icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, remaining, 2);
        let pending = poll(b);
        let clear = b.ins().icmp_imm_s(IntCC::Equal, pending, 0);
        let repeat = b.ins().band(enough, clear);
        b.ins()
            .brif(repeat, pair, &[next.into()], resume, &[next.into()]);
        b.switch_to_block(resume);
        b.ins().iadd(initial, restart)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_map_matches_scalar_for_aliases_collisions_and_odd_tails() {
        let source = r#"
import core.list.List
func rotate(a: &List<Float>, b: &List<Float>, re: &List<Float>, im: &List<Float>, out: &List<Float>, n: Int, reverse: Int) {
    for i in 0.range(n) {
        let c = a[i]
        let s = b[i]
        let x = im[i]
        let y = re[i]
        out[1+2*i] = x*c+y*s
        out[reverse-2*i] = x*s-y*c
    }
}
func main() -> Int {
    let a = [1.0,2.0,3.0,4.0,5.0,6.0,7.0,8.0,9.0,10.0]
    let b = [2.0,4.0,6.0,8.0,10.0]
    let out = [0.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0]
    for n in [0,1,2,3,4,5] {
        rotate(a,b,b,a,out,n,8)
        for v in out { println(v) }
    }
    rotate(a,b,b,a,out,5,9)
    for v in out { println(v) }
    rotate(a,b,b,a,a,5,8)
    for v in a { println(v) }
    0
}
"#;
        let c = crate::compile(source).unwrap();
        let tmp = TemporaryDirectory::create().unwrap();
        let run = |optimize| {
            let options = CompileOptions { optimize };
            let prepared = prepare_with_options(&c, options).unwrap();
            if optimize {
                let code = prepared.physical_ir().unwrap().emit_ir();
                assert!(
                    code.contains("fmul.f64x2") || code.contains("load.f64x2"),
                    "missing paired body"
                );
            }
            let exe = tmp
                .path
                .join(format!("paired-{optimize}{}", std::env::consts::EXE_SUFFIX));
            prepared.build_executable(&exe, options).unwrap();
            let output = Command::new(exe).output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            output.stdout
        };
        assert_eq!(run(true), run(false));
    }
}
