//! Unsigned index containment from immutable SSA and dominating branch edges.
//! Calls preserve scalar SSA values; collection validity is proved separately.
use super::*;
use cranelift_codegen::ir::{Opcode, condcodes::CondCode};

#[cfg(test)]
thread_local! { static ENABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(true) }; }

pub(super) fn enabled() -> bool {
    #[cfg(test)]
    {
        ENABLED.get()
    }
    #[cfg(not(test))]
    {
        true
    }
}

#[cfg(test)]
pub(super) fn without<T>(action: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            ENABLED.set(self.0);
        }
    }
    let _restore = Restore(ENABLED.replace(false));
    action()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Term {
    Value(ClifValue),
    Constant(i64),
}

fn root(function: &Function, value: ClifValue, roots: &HashMap<ClifValue, ClifValue>) -> ClifValue {
    let value = function.dfg.resolve_aliases(value);
    roots.get(&value).copied().unwrap_or(value)
}

fn term(function: &Function, value: ClifValue, roots: &HashMap<ClifValue, ClifValue>) -> Term {
    let value = root(function, value, roots);
    if let ValueDef::Result(inst, _) = function.dfg.value_def(value)
        && let InstructionData::UnaryImm {
            opcode: Opcode::Iconst,
            imm,
        } = function.dfg.insts[inst]
    {
        Term::Constant(imm.bits())
    } else {
        Term::Value(value)
    }
}

fn trivially_le(a: Term, b: Term) -> bool {
    a == b
        || a == Term::Constant(0)
        || matches!((a,b), (Term::Constant(a),Term::Constant(b)) if (a as u64) <= (b as u64))
}

fn comparison(
    function: &Function,
    mut value: ClifValue,
    mut truth: bool,
    roots: &HashMap<ClifValue, ClifValue>,
) -> Option<(IntCC, Term, Term)> {
    for _ in 0..8 {
        let ValueDef::Result(inst, _) = function.dfg.value_def(root(function, value, roots)) else {
            return None;
        };
        let InstructionData::IntCompare { cond, args, .. } = function.dfg.insts[inst] else {
            return None;
        };
        if function.dfg.value_type(args[0]) == types::I64 {
            return Some((
                if truth { cond } else { cond.complement() },
                term(function, args[0], roots),
                term(function, args[1], roots),
            ));
        }
        if function.dfg.value_type(args[0]) != types::I8
            || !matches!(cond, IntCC::Equal | IntCC::NotEqual)
        {
            return None;
        }
        value = if term(function, args[1], roots) == Term::Constant(0) {
            args[0]
        } else if term(function, args[0], roots) == Term::Constant(0) {
            args[1]
        } else {
            return None;
        };
        if cond == IntCC::Equal {
            truth = !truth;
        }
    }
    None
}

#[derive(Default)]
pub(super) struct Proofs {
    edges: Vec<(Term, Term, bool)>,
    nonnegative: HashSet<Term>,
}

impl Proofs {
    pub(super) fn new(
        function: &Function,
        dom: &DominatorTree,
        at: Inst,
        roots: &HashMap<ClifValue, ClifValue>,
    ) -> Self {
        let mut result = Self::default();
        if function.layout.blocks().count() > 128
            || function
                .layout
                .blocks()
                .flat_map(|b| function.layout.block_insts(b))
                .take(4097)
                .count()
                > 4096
        {
            return result;
        }
        let mut incoming = HashMap::<ClifBlock, usize>::new();
        for block in function.layout.blocks() {
            for inst in function.layout.block_insts(block) {
                for edge in function.dfg.insts[inst]
                    .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables)
                {
                    *incoming
                        .entry(edge.block(&function.dfg.value_lists))
                        .or_default() += 1;
                }
            }
        }
        for block in function.layout.blocks() {
            let Some(branch) = function.layout.last_inst(block) else {
                continue;
            };
            let InstructionData::Brif { arg, blocks, .. } = function.dfg.insts[branch] else {
                continue;
            };
            if !dom.dominates(branch, at, &function.layout) {
                continue;
            }
            for (edge, truth) in blocks.into_iter().zip([true, false]) {
                let target = edge.block(&function.dfg.value_lists);
                // Entry also has an implicit incoming edge from the caller.
                if Some(target) == function.layout.entry_block() {
                    continue;
                }
                // Block dominance alone is insufficient at a merged successor.
                if incoming.get(&target) != Some(&1) || !dom.dominates(target, at, &function.layout)
                {
                    continue;
                }
                let Some((cond, a, b)) = comparison(function, arg, truth, roots) else {
                    continue;
                };
                match cond {
                    IntCC::Equal => {
                        result.edges.push((a, b, false));
                        result.edges.push((b, a, false));
                    }
                    IntCC::UnsignedLessThan | IntCC::UnsignedLessThanOrEqual => {
                        result.edges.push((a, b, false))
                    }
                    IntCC::UnsignedGreaterThan | IntCC::UnsignedGreaterThanOrEqual => {
                        result.edges.push((b, a, false))
                    }
                    IntCC::SignedLessThan | IntCC::SignedLessThanOrEqual => {
                        result.edges.push((a, b, true))
                    }
                    IntCC::SignedGreaterThan | IntCC::SignedGreaterThanOrEqual => {
                        result.edges.push((b, a, true))
                    }
                    _ => {}
                }
                if result.edges.len() > 64 {
                    return Self::default();
                }
            }
        }
        for _ in 0..64 {
            let mut changed = false;
            for &(a, b, signed) in &result.edges {
                if signed && result.nonnegative(a) {
                    changed |= result.nonnegative.insert(b);
                }
            }
            if !changed {
                break;
            }
        }
        result
    }

    fn nonnegative(&self, term: Term) -> bool {
        matches!(term, Term::Constant(value) if value >= 0) || self.nonnegative.contains(&term)
    }

    pub(super) fn contains(
        &self,
        function: &Function,
        lower: ClifValue,
        upper: ClifValue,
        roots: &HashMap<ClifValue, ClifValue>,
    ) -> bool {
        if function.dfg.value_type(lower) != types::I64
            || function.dfg.value_type(upper) != types::I64
        {
            return false;
        }
        let upper = term(function, upper, roots);
        let mut pending = vec![term(function, lower, roots)];
        let mut seen = HashSet::new();
        while let Some(value) = pending.pop() {
            if !seen.insert(value) {
                continue;
            }
            if seen.len() > 64 {
                return false;
            }
            if trivially_le(value, upper) {
                return true;
            }
            for &(a, b, signed) in &self.edges {
                if trivially_le(value, a) && (!signed || self.nonnegative(a)) {
                    pending.push(b);
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_range_entry_backedge_is_not_a_proven_incoming_guard() {
        let isa = cranelift_native::builder()
            .unwrap()
            .finish(cranelift_codegen::settings::Flags::new(
                cranelift_codegen::settings::builder(),
            ))
            .unwrap();
        let mut function = Function::new();
        function
            .signature
            .params
            .extend([AbiParam::new(types::I64); 2]);
        function.signature.returns.push(AbiParam::new(types::I64));
        let mut context = cranelift_frontend::FunctionBuilderContext::new();
        let mut b = cranelift_frontend::FunctionBuilder::new(&mut function, &mut context);
        let entry = b.create_block();
        let body = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let p = b.block_params(entry).to_vec();
        let condition = b.ins().icmp(IntCC::UnsignedLessThanOrEqual, p[0], p[1]);
        let arguments = p
            .iter()
            .copied()
            .map(cranelift_codegen::ir::BlockArg::from)
            .collect::<Vec<_>>();
        b.ins().brif(condition, entry, &arguments, body, &[]);
        b.switch_to_block(body);
        let sum = b.ins().iadd(p[0], p[1]);
        let ValueDef::Result(at, _) = b.func.dfg.value_def(sum) else {
            unreachable!()
        };
        b.ins().return_(&[sum]);
        b.seal_all_blocks();
        b.finalize(isa.frontend_config());
        let cfg = ControlFlowGraph::with_function(&function);
        let dom = DominatorTree::with_function(&function, &cfg);
        let proof = Proofs::new(&function, &dom, at, &HashMap::new());
        assert!(!proof.contains(&function, p[0], p[1], &HashMap::new()));
    }

    #[test]
    fn index_range_signed_guards_require_nonnegative_and_a_dominating_edge() {
        let isa = cranelift_native::builder()
            .unwrap()
            .finish(cranelift_codegen::settings::Flags::new(
                cranelift_codegen::settings::builder(),
            ))
            .unwrap();
        for (signed, nonnegative, merged, expected) in [
            (false, false, false, true),
            (true, false, false, false),
            (true, true, false, true),
            (false, false, true, false),
        ] {
            let mut function = Function::new();
            function
                .signature
                .params
                .extend([AbiParam::new(types::I64); 3]);
            function.signature.returns.push(AbiParam::new(types::I64));
            let mut context = cranelift_frontend::FunctionBuilderContext::new();
            let mut b = cranelift_frontend::FunctionBuilder::new(&mut function, &mut context);
            let entry = b.create_block();
            let guard = b.create_block();
            let body = b.create_block();
            let failure = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.switch_to_block(entry);
            let p = b.block_params(entry).to_vec();
            let zero = b.ins().iconst(types::I64, 0);
            let negative = b.ins().iconst(types::I64, -1);
            if nonnegative {
                let condition = b.ins().icmp(IntCC::SignedLessThan, p[0], zero);
                b.ins().brif(condition, failure, &[], guard, &[]);
            } else {
                b.ins().jump(guard, &[]);
            }
            b.switch_to_block(guard);
            let condition = b.ins().icmp(
                if signed {
                    IntCC::SignedLessThanOrEqual
                } else {
                    IntCC::UnsignedLessThanOrEqual
                },
                p[0],
                p[1],
            );
            b.ins().brif(
                condition,
                body,
                &[],
                if merged { body } else { failure },
                &[],
            );
            b.switch_to_block(body);
            let sum = b.ins().iadd(p[0], p[1]);
            let ValueDef::Result(at, _) = b.func.dfg.value_def(sum) else {
                unreachable!()
            };
            b.ins().return_(&[sum]);
            b.switch_to_block(failure);
            b.ins().return_(&[zero]);
            b.seal_all_blocks();
            b.finalize(isa.frontend_config());
            let cfg = ControlFlowGraph::with_function(&function);
            let dom = DominatorTree::with_function(&function, &cfg);
            let proof = Proofs::new(&function, &dom, at, &HashMap::new());
            assert_eq!(
                proof.contains(&function, p[0], p[1], &HashMap::new()),
                expected,
                "signed={signed}, nonnegative={nonnegative}, merged={merged}"
            );
            assert!(
                !proof.contains(&function, p[2], p[1], &HashMap::new()),
                "an unrelated reloaded index has no proof"
            );
            assert!(!proof.contains(&function, negative, p[1], &HashMap::new()));
            assert!(proof.contains(&function, zero, p[1], &HashMap::new()));
        }
    }
}
