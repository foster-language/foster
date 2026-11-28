//! Keep stable buffer headers across checked iterations between scheduler visits.
//! Normal lowering still emits every element check, store, and failure cleanup.
use super::*;
use ir::{Instruction as I, PortableInstruction as P, Value};

pub(super) struct Loop {
    pub bindings: HashMap<Value, ClifValue>,
    body: ClifBlock,
    next: Vec<Value>,
    index: Value,
    end: Value,
    state: ClifValue,
}

pub(super) fn enter(
    b: &mut FunctionBuilder<'_>,
    f: &NativeFunction,
    bi: usize,
    values: &mut HashMap<Value, ClifValue>,
    backend: &NativeBackend<'_>,
) -> Option<Loop> {
    let state = b.failure_state.filter(|_| b.context_is_shared)?;
    let body = &f.ir.blocks[bi];
    if !body
        .instructions
        .iter()
        .any(|e| matches!(e.instruction, I::Portable(P::MakeReference { .. })))
    {
        return None;
    }
    let ir::Terminator::Jump {
        target,
        arguments: back,
    } = &body.terminator
    else {
        return None;
    };
    let hi = target.0 as usize;
    let header = &f.ir.blocks[hi];
    let ir::Terminator::Branch {
        condition,
        then_target,
        then_arguments,
        ..
    } = &header.terminator
    else {
        return None;
    };
    let [poll, compare] = header.instructions.as_slice() else {
        return None;
    };
    let is_poll = |i: &ir::SpannedInstruction| {
        matches!(
            i.instruction,
            I::RuntimeCall {
                helper: abi::CANCELLATION_POINT,
                ..
            }
        )
    };
    let I::Binary {
        operator: BinaryOp::Less,
        left,
        right,
        destination,
    } = compare.instruction
    else {
        return None;
    };
    if then_target.0 as usize != bi
        || then_arguments != &header.parameters
        || header.parameters.len() != body.parameters.len()
        || condition != &destination
        || !is_poll(poll)
        || !is_poll(body.instructions.first()?)
        || f.ir.value_type(left) != NativeType::Int
        || f.ownership()[hi]
            .iter()
            .chain(&f.ownership()[bi])
            .any(|e| e.has_normal_actions())
    {
        return None;
    }
    let pos = |v| header.parameters.iter().position(|&p| p == v);
    let index = back[pos(left)?];
    let end = back[pos(right)?];
    if end != body.parameters[pos(right)?] {
        return None;
    }
    let mut carried = Vec::new();
    for (&p, &next) in body.parameters.iter().zip(back) {
        if p != next {
            if f.ir.value_type(p) != NativeType::Int {
                return None;
            }
            carried.push((p, next));
        }
    }
    let mut owners = HashMap::new();
    let mut records = HashMap::new();
    let mut buffers = std::collections::BTreeMap::new();
    // A direct use of an SSA definition from the skipped header could otherwise
    // observe the previous iteration. Only carry the body's explicit arguments.
    let mut available: HashSet<_> = body
        .parameters
        .iter()
        .chain(&f.ir.parameters)
        .copied()
        .collect();
    for e in &body.instructions[1..] {
        if e.operands().iter().any(|v| !available.contains(v)) {
            return None;
        }
        match &e.instruction {
            I::Binary {
                operator: BinaryOp::Add | BinaryOp::Subtract | BinaryOp::Multiply,
                left,
                ..
            } if matches!(f.ir.value_type(*left), NativeType::Int | NativeType::Float) => {}
            I::RuntimeCall {
                helper: abi::REF_LOAD_PTR,
                arguments,
                destination,
                ..
            } if arguments.len() == 1 && f.ir.parameters.contains(&arguments[0]) => {
                owners.insert(*destination, arguments[0]);
            }
            I::Portable(P::Move {
                source,
                destination,
            }) if f.ir.value_type(*source) == f.ir.value_type(*destination) => {
                if let Some(&layout) = records.get(source) {
                    records.insert(*destination, layout);
                } else if let Some(&root) = owners.get(source) {
                    owners.insert(*destination, root);
                } else {
                    return None;
                }
            }
            I::Portable(P::Drop { value }) if records.contains_key(value) => {}
            I::Portable(P::LoadField {
                object,
                destination,
                field,
                by_reference: false,
            }) => {
                let layout = *records.get(object)?;
                let LayoutKind::Record { fields, .. } = &backend.ir.layouts.get(layout).kind else {
                    return None;
                };
                let slot = fields.iter().find(|s| s.name == *field)?;
                let stored = backend
                    .ir
                    .physical_layouts
                    .record_field(layout, slot.index)?
                    .value;
                if backend.ir.contract_views.contains_key(&layout)
                    || stored.pointee.is_some()
                    || !matches!(stored.kind, ScalarKind::I64 | ScalarKind::F64)
                    || super::dispatch::field_native_type(stored) != f.ir.value_type(*destination)
                {
                    return None;
                }
            }
            I::Portable(
                op @ (P::MakeReference { object, .. }
                | P::StoreIndex { object, .. }
                | P::Index { object, .. }),
            ) => {
                let NativeType::Object(layout) = f.ir.value_type(*object) else {
                    return None;
                };
                let PhysicalKind::Buffer {
                    element,
                    data_offset,
                    length_offset,
                    ..
                } = backend.ir.physical_layouts.get(layout).kind
                else {
                    return None;
                };
                if let P::MakeReference { destination, .. } = op {
                    let record = element.pointee?;
                    if element.kind != ScalarKind::Pointer
                        || !matches!(
                            backend.ir.layouts.get(record).kind,
                            LayoutKind::Record { .. }
                        )
                    {
                        return None;
                    }
                    records.insert(*destination, record);
                } else if element.kind != ScalarKind::F64 || element.pointee.is_some() {
                    return None;
                }
                let indirect = owners.get(object).copied();
                let root = indirect.unwrap_or(*object);
                if !values.contains_key(&root) || carried.iter().any(|&(p, _)| p == root) {
                    return None;
                }
                buffers.insert((root, indirect.is_some()), (data_offset, length_offset));
            }
            _ => return None,
        }
        available.extend(e.destinations());
    }
    if back.iter().any(|v| !available.contains(v)) || records.is_empty() || buffers.len() < 2 {
        return None;
    }
    let flags = MemFlagsData::trusted();
    let mut bindings = HashMap::new();
    for ((root, indirect), (data, length)) in buffers {
        let obj = if indirect {
            b.ins().load(types::I64, flags, values[&root], 0)
        } else {
            values[&root]
        };
        let data = b.ins().load(types::I64, flags, obj, data as i32);
        let length = b.ins().load(types::I64, flags, obj, length as i32);
        b.loop_headers.insert(obj, (data, length));
        if indirect {
            for (&v, &owner) in &owners {
                if owner == root {
                    bindings.insert(v, obj);
                }
            }
        }
    }
    let fast = b.create_block();
    let args = carried
        .iter()
        .map(|(p, _)| values[p].into())
        .collect::<Vec<_>>();
    for (p, _) in &carried {
        values.insert(*p, b.append_block_param(fast, types::I64));
    }
    b.ins().jump(fast, &args);
    b.switch_to_block(fast);
    Some(Loop {
        bindings,
        body: fast,
        next: carried.into_iter().map(|(_, n)| n).collect(),
        index,
        end,
        state,
    })
}
impl Loop {
    pub fn finish(self, b: &mut FunctionBuilder<'_>, values: &HashMap<Value, ClifValue>) {
        b.loop_headers.clear();
        let more = b.ins().icmp(
            IntCC::SignedLessThan,
            values[&self.index],
            values[&self.end],
        );
        let flags = b.ins().load(
            types::I16,
            MemFlagsData::trusted(),
            self.state,
            abi::poll_state::POLL_FLAGS_OFFSET,
        );
        let clear = b.ins().icmp_imm_s(IntCC::Equal, flags, 0);
        let again = b.ins().band(more, clear);
        let resume = b.create_block();
        let args = self
            .next
            .iter()
            .map(|v| values[v].into())
            .collect::<Vec<_>>();
        b.ins().brif(again, self.body, &args, resume, &[]);
        b.switch_to_block(resume);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_scatter_preserves_aliases_and_first_failure() {
        let src = r#"
import core.list.List
type Entry { destination: Int, factor: Float }
func scatter(plan: &List<Entry>, input: &List<Float>, output: &List<Float>, count: Int, step: Int) {
    let source = 0
    for i in 0.range(count) {
        let entry = &plan[i]
        output[entry.destination] = input[source]*entry.factor
        source = source+step
    }
}
func main() -> Int {
    let p = [Entry {destination:1,factor:2.0},Entry {destination:2,factor:3.0},Entry {destination:0,factor:4.0}]
    let a = [1.0,0.0,0.0]
    scatter(p,a,a,COUNT,STEP)
    assert(a[0] == EXPECT)
    0
}
"#;
        let temp = TemporaryDirectory::create().unwrap();
        for (count, step, expect, success) in [
            (3, 1, "24.0", true),
            (0, -1, "1.0", true),
            (4, 1, "0.0", false),
            (3, -1, "0.0", false),
        ] {
            let c = crate::compile(
                &src.replace("COUNT", &count.to_string())
                    .replace("STEP", &step.to_string())
                    .replace("EXPECT", expect),
            )
            .unwrap();
            let run = |optimize| {
                let exe = temp.path.join(format!(
                    "scatter-{optimize}{}",
                    std::env::consts::EXE_SUFFIX
                ));
                build_executable(&c, &exe, CompileOptions { optimize }).unwrap();
                Command::new(exe).output().unwrap()
            };
            let baseline = run(false);
            let optimized = run(true);
            assert_eq!(optimized.status.success(), success);
            assert_eq!(optimized.status, baseline.status);
            assert_eq!(optimized.stdout, baseline.stdout);
            assert_eq!(optimized.stderr, baseline.stderr);
        }
    }
}
