//! Guard a straight-line group of strided Float accesses inside a loop iteration.
//! Keep the prefix (including polls and checked stride arithmetic) on both paths.
use super::*;
use ir::{Instruction as I, PortableInstruction as P, Value};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Index {
    base: Value,
    scale: i64,
}

struct Buffer {
    origin: Value,
    indirect: bool,
    data: i32,
    length: i32,
    indices: Vec<Index>,
    integer: bool,
}

pub(super) struct Plan {
    pub start: usize,
    buffers: Vec<Buffer>,
    sources: HashMap<Value, usize>,
    products: std::collections::BTreeMap<Value, Index>,
    previous: Option<(Value, Value)>,
}

pub(super) fn plan(
    f: &NativeFunction,
    block_index: usize,
    layouts: &PhysicalRegistry,
) -> Option<Plan> {
    let block = &f.ir.blocks[block_index];
    if !matches!(block.terminator, ir::Terminator::Jump { .. })
        || !(6..=192).contains(&block.instructions.len())
    {
        return None;
    }
    let start = block
        .instructions
        .iter()
        .position(|i| matches!(i.instruction, I::Portable(P::Index { .. })))?;
    if f.ownership()[block_index][start..]
        .iter()
        .any(|e| e.has_normal_actions())
    {
        return None;
    }
    let mut buffers: Vec<Buffer> = Vec::new();
    let mut sources = HashMap::new();
    let mut products = std::collections::BTreeMap::new();
    let mut constants = HashMap::new();
    let mut local = HashSet::new();
    let mut references = HashMap::new();
    // A reference load immediately before the first access is part of its proof.
    if let Some(I::RuntimeCall {
        helper: abi::REF_LOAD_PTR,
        arguments,
        destination,
        ..
    }) = start
        .checked_sub(1)
        .map(|i| &block.instructions[i].instruction)
        && let &[reference] = arguments.as_slice()
        && f.ir.parameters.contains(&reference)
    {
        references.insert(*destination, reference);
    }
    let mut previous = None;
    for entry in &block.instructions[start..] {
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
                if !f.ir.parameters.contains(&reference) {
                    return None;
                }
                references.insert(*destination, reference);
            }
            I::Portable(P::Move {
                destination,
                source,
            }) if references.contains_key(source)
                && f.ir.value_type(*destination) == f.ir.value_type(*source) =>
            {
                references.insert(*destination, references[source]);
            }
            I::Constant {
                destination,
                value: ir::Constant::Integer(k),
            } => {
                constants.insert(*destination, *k);
            }
            I::Binary {
                destination,
                operator: BinaryOp::Multiply,
                left,
                right,
            } if f.ir.value_type(*left) == NativeType::Int => {
                let scale = *constants.get(left)?;
                if !(2..=3).contains(&scale) || local.contains(right) {
                    return None;
                }
                products.insert(
                    *destination,
                    Index {
                        base: *right,
                        scale,
                    },
                );
            }
            I::Binary {
                operator: BinaryOp::Add | BinaryOp::Subtract | BinaryOp::Multiply,
                left,
                ..
            } if f.ir.value_type(*left) == NativeType::Float => {}
            I::Binary {
                operator: BinaryOp::Subtract,
                destination,
                left,
                right,
            } if f.ir.value_type(*left) == NativeType::Int => {
                // A neighboring i-1 access is safe after proving 0 < i < len.
                if previous.is_none() && !local.contains(left) && f.ir.blocks.iter()
                    .flat_map(|b| &b.instructions).any(|e| matches!(e.instruction,
                        I::Constant { destination, value: ir::Constant::Integer(1) } if destination == *right))
                {
                    previous = Some((*destination,*left));
                }
            }
            I::Portable(P::Index { object, index, .. } | P::StoreIndex { object, index, .. }) => {
                let term = if let Some((_, base)) = previous.filter(|(value, _)| value == index) {
                    Index { base, scale: 1 }
                } else if local.contains(index) {
                    *products.get(index)?
                } else {
                    Index {
                        base: *index,
                        scale: 1,
                    }
                };
                let indirect = references.contains_key(object);
                if local.contains(object) && !indirect {
                    return None;
                }
                let origin = references.get(object).copied().unwrap_or(*object);
                let NativeType::Object(layout) = f.ir.value_type(*object) else {
                    return None;
                };
                let PhysicalKind::Buffer {
                    data_offset,
                    length_offset,
                    element,
                    ..
                } = layouts.get(layout).kind
                else {
                    return None;
                };
                if !matches!(element.kind, ScalarKind::F64 | ScalarKind::I64)
                    || element.pointee.is_some()
                    || element.size != 8
                {
                    return None;
                }
                let slot = buffers
                    .iter()
                    .position(|b| {
                        b.origin == origin
                            && b.indirect == indirect
                            && b.data == data_offset as i32
                            && b.length == length_offset as i32
                    })
                    .unwrap_or_else(|| {
                        buffers.push(Buffer {
                            origin,
                            indirect,
                            data: data_offset as i32,
                            length: length_offset as i32,
                            indices: Vec::new(),
                            integer: element.kind == ScalarKind::I64,
                        });
                        buffers.len() - 1
                    });
                if !buffers[slot].indices.contains(&term) {
                    buffers[slot].indices.push(term);
                }
                sources.insert(*object, slot);
            }
            _ => return None,
        }
        local.extend(entry.destinations());
    }
    let adjacent = previous.is_some_and(|(offset, base)| {
        buffers.len() == 1
            && buffers[0].integer
            && buffers[0].indices == [Index { base, scale: 1 }]
            && block.instructions[start..].iter().any(
                |e| matches!(e.instruction,I::Portable(P::StoreIndex {index,..}) if index==offset),
            )
    });
    let radix = previous.is_none()
        && buffers.len() == 4
        && buffers.iter().filter(|b| b.indices.len() == 4).count() == 2
        && buffers.iter().filter(|b| b.indices.len() == 3).count() == 2;
    if !adjacent && !radix {
        return None;
    }
    Some(Plan {
        start,
        previous,
        buffers,
        sources,
        products,
    })
}

pub(super) struct Fast<'a> {
    plan: &'a Plan,
    checked: ClifBlock,
    data: Vec<ClifValue>,
    indices: HashMap<Index, ClifValue>,
}

impl Plan {
    pub fn adjacent(&self) -> bool {
        self.previous.is_some()
    }
    pub fn guard<'a>(
        &'a self,
        b: &mut FunctionBuilder<'_>,
        values: &HashMap<Value, ClifValue>,
    ) -> Fast<'a> {
        let flags = MemFlagsData::trusted();
        let mut valid = b.ins().iconst(types::I8, 1);
        if let Some((_, index)) = self.previous {
            valid = b.ins().icmp_imm_s(IntCC::NotEqual, values[&index], 0);
        }
        let mut indices = HashMap::new();
        // Guard every deferred product, even if its only use is a live-out.
        for term in self.products.values() {
            if indices.contains_key(term) {
                continue;
            }
            let base = values[&term.base];
            let fits =
                b.ins()
                    .icmp_imm_s(IntCC::UnsignedLessThanOrEqual, base, i64::MAX / term.scale);
            valid = b.ins().band(valid, fits);
            indices.insert(*term, b.ins().imul_imm_u(base, term.scale));
        }
        let mut objects = Vec::new();
        for buffer in &self.buffers {
            let origin = values[&buffer.origin];
            let object = if buffer.indirect {
                b.ins().load(types::I64, flags, origin, 0)
            } else {
                origin
            };
            objects.push(object);
            let len = b.ins().load(types::I64, flags, object, buffer.length);
            let max = buffer
                .indices
                .iter()
                .map(|t| indices.get(t).copied().unwrap_or(values[&t.base]))
                .reduce(|x, y| b.ins().umax(x, y))
                .unwrap();
            let fits = b.ins().icmp(IntCC::UnsignedLessThan, max, len);
            valid = b.ins().band(valid, fits);
        }
        let fast = b.create_block();
        let checked = b.create_block();
        b.set_cold_block(checked);
        b.ins().brif(valid, fast, &[], checked, &[]);
        b.switch_to_block(fast);
        let data = self
            .buffers
            .iter()
            .zip(objects)
            .map(|(buf, obj)| b.ins().load(types::I64, flags, obj, buf.data))
            .collect();
        Fast {
            plan: self,
            checked,
            data,
            indices,
        }
    }
}
impl Fast<'_> {
    pub fn lower(
        &self,
        b: &mut FunctionBuilder<'_>,
        i: &I,
        values: &HashMap<Value, ClifValue>,
    ) -> Option<Option<ClifValue>> {
        match i {
            I::Binary {
                destination, left, ..
            } if self.plan.previous == Some((*destination, *left)) => {
                Some(Some(b.ins().iadd_imm_s(values[left], -1)))
            }
            I::Binary { destination, .. } if self.plan.products.contains_key(destination) => {
                Some(Some(self.indices[&self.plan.products[destination]]))
            }
            I::Portable(P::Index { object, index, .. } | P::StoreIndex { object, index, .. }) => {
                let offset = b.ins().imul_imm_u(values[index], 8);
                let address = b.ins().iadd(self.data[self.plan.sources[object]], offset);
                Some(if let I::Portable(P::StoreIndex { source, .. }) = i {
                    store_physical_value(b, address, 0, values[source]);
                    None
                } else {
                    Some(b.ins().load(
                        if self.plan.buffers[self.plan.sources[object]].integer {
                            types::I64
                        } else {
                            types::F64
                        },
                        MemFlagsData::trusted(),
                        address,
                        0,
                    ))
                })
            }
            _ => None,
        }
    }
    pub fn begin_checked(
        self,
        b: &mut FunctionBuilder<'_>,
        suffix: &[ir::SpannedInstruction],
        values: &HashMap<Value, ClifValue>,
    ) -> Join {
        let block = b.create_block();
        let results: Vec<_> = suffix.iter().flat_map(|i| i.destinations()).collect();
        for v in &results {
            let ty = b.func.dfg.value_type(values[v]);
            b.append_block_param(block, ty);
        }
        let join = Join { block, results };
        join.jump(b, values);
        b.switch_to_block(self.checked);
        join
    }
}
pub(super) struct Join {
    block: ClifBlock,
    results: Vec<Value>,
}
impl Join {
    fn jump(&self, b: &mut FunctionBuilder<'_>, values: &HashMap<Value, ClifValue>) {
        let args = self
            .results
            .iter()
            .map(|v| values[v].into())
            .collect::<Vec<_>>();
        b.ins().jump(self.block, &args);
    }
    pub fn finish(
        self,
        b: &mut FunctionBuilder<'_>,
        values: &mut HashMap<Value, ClifValue>,
    ) -> ClifBlock {
        self.jump(b, values);
        b.switch_to_block(self.block);
        values.extend(
            self.results
                .into_iter()
                .zip(b.block_params(self.block).iter().copied()),
        );
        self.block
    }
}

/// Failure cleanup may consume SSA values implicitly. Inspect the finished CFG so
/// the version join only carries results actually used by either code or cleanup.
pub(super) fn prune_unused_results(b: &mut FunctionBuilder<'_>, joins: &[ClifBlock]) {
    if joins.is_empty() {
        return;
    }
    let f = &mut b.func;
    let dfg = &mut f.stencil.dfg;
    let mut used = HashSet::new();
    let mut incoming = HashMap::<ClifBlock, Vec<_>>::new();
    for block in f.stencil.layout.blocks() {
        for inst in f.stencil.layout.block_insts(block) {
            used.extend(dfg.inst_args(inst).iter().map(|v| dfg.resolve_aliases(*v)));
            for edge in dfg.insts[inst].branch_destination(&dfg.jump_tables, &dfg.exception_tables)
            {
                used.extend(
                    edge.args(&dfg.value_lists)
                        .filter_map(|a| a.as_value())
                        .map(|v| dfg.resolve_aliases(v)),
                );
                let target = edge.block(&dfg.value_lists);
                if joins.contains(&target) {
                    incoming.entry(target).or_default().push(inst);
                }
            }
        }
    }
    for join in joins {
        let params = dfg.block_params(*join).to_vec();
        for (i, p) in params.into_iter().enumerate().rev() {
            if used.contains(&p) {
                continue;
            }
            for inst in &incoming[join] {
                let cranelift_codegen::ir::InstructionData::Jump { destination, .. } =
                    &mut dfg.insts[*inst]
                else {
                    unreachable!("version join has only jump predecessors")
                };
                destination.remove(i, &mut dfg.value_lists);
            }
            dfg.remove_block_param(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = r#"
import core.list.List
func update(c: &List<Float>, s: &List<Float>, x: &List<Float>, y: &List<Float>, base: Int, stride: Int, phase_step: Int, repetitions: Int) {
    for k in 0.range(repetitions) {
        let a = base+k
        let b = a+stride
        let e = b+stride
        let d = e+stride
        let phase = k*phase_step
        let p = c[phase]+s[phase]
        let q = c[2*phase]+s[2*phase]
        let r = c[3*phase]+s[3*phase]
        x[a] = x[a]+p
        y[b] = y[a]+x[b]+q
        x[e] = y[b]+x[e]+r
        y[d] = x[d]+y[e]+y[d]
    }
}
func main() -> Int {
    let c = [1.0,2.0,3.0,4.0]
    let s = [2.0,3.0,4.0,5.0]
    let a = [0.0,1.0,2.0,3.0,4.0,5.0,6.0,7.0]
    update(c,s,a,a,0,2,1,2)
    assert(a[0] == 3.0 && a[1] == 6.0 && a[6] == 27.0 && a[7] == 44.0)
    42
}
"#;
    #[test]
    fn adjacent_integer_access_preserves_order_and_literal_isolation() {
        let source = r#"
import core.int
import core.list.List
const TABLE = [11,22,33,44,55,66,77,88]
func slide(v: &List<Int>, first: Int, end: Int) {
    for i in first.range(end) {
        let x = v[i]
        v[i-1] = x
    }
}
func main() -> Int {
    let v = TABLE
    slide(v,FIRST,END)
    assert(v[0] == 22 && TABLE[0] == 11)
    42
}
"#;
        for (first, end) in [(1, 8), (0, 1), (8, 9)] {
            let compilation = crate::compile(
                &source
                    .replace("FIRST", &first.to_string())
                    .replace("END", &end.to_string()),
            )
            .unwrap();
            let tmp = TemporaryDirectory::create().unwrap();
            let run = |optimize| {
                let options = CompileOptions { optimize };
                let prepared = prepare_with_options(&compilation, options).unwrap();
                if optimize {
                    let slide = prepared
                        .functions
                        .iter()
                        .find(|f| f.ir.name == "slide")
                        .unwrap();
                    assert!(
                        (0..slide.ir.blocks.len()).any(|i| plan(
                            slide,
                            i,
                            prepared.physical_layouts()
                        )
                        .is_some())
                    );
                }
                let exe = tmp.path.join(format!(
                    "adjacent-{optimize}{}",
                    std::env::consts::EXE_SUFFIX
                ));
                prepared.build_executable(&exe, options).unwrap();
                Command::new(exe).output().unwrap()
            };
            let checked = run(false);
            let fast = run(true);
            assert_eq!(
                fast.status.success(),
                first == 1,
                "{}",
                String::from_utf8_lossy(&fast.stderr)
            );
            assert_eq!(
                (fast.status, fast.stdout, fast.stderr),
                (checked.status, checked.stdout, checked.stderr)
            );
        }
    }
    #[test]
    fn strided_window_preserves_aliases_and_first_failure() {
        for (base, stride, phase) in [
            (0, 2, 1),
            (-1, 2, 1),
            (0, 3, 1),
            (0, 2, 2),
            (0, 2, i64::MAX),
            (i64::MAX, 2, 1),
        ] {
            let text = PROGRAM.replace("a,a,0,2,1,2)", &format!("a,a,{base},{stride},{phase},2)"));
            let compilation = crate::compile(&text).unwrap();
            let tmp = TemporaryDirectory::create().unwrap();
            let run = |optimize| {
                let options = CompileOptions { optimize };
                let prepared = prepare_with_options(&compilation, options).unwrap();
                if optimize {
                    let f = prepared
                        .functions
                        .iter()
                        .find(|f| f.ir.name == "update")
                        .unwrap();
                    assert!(
                        (0..f.ir.blocks.len())
                            .any(|i| plan(f, i, prepared.physical_layouts()).is_some())
                    );
                }
                let exe = tmp
                    .path
                    .join(format!("kernel-{optimize}{}", std::env::consts::EXE_SUFFIX));
                prepared.build_executable(&exe, options).unwrap();
                Command::new(exe).output().unwrap()
            };
            let checked = run(false);
            let optimized = run(true);
            let success = (base, stride, phase) == (0, 2, 1);
            assert_eq!(
                optimized.status.success(),
                success,
                "{}",
                String::from_utf8_lossy(&optimized.stderr)
            );
            assert_eq!(optimized.status, checked.status);
            assert_eq!(optimized.stdout, checked.stdout);
            assert_eq!(optimized.stderr, checked.stderr);
        }
    }
}
