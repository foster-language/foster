//! A successful signed division proves its reconstructed product and remainder
//! representable. Keep the division and all intervening effects in place.
use super::*;
use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::ir::{Function, InstructionData, Opcode, ValueDef};

#[cfg(test)]
thread_local! {
    static DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
#[path = "quotient_products_test.rs"]
mod tests;

#[cfg(test)]
pub(super) fn without<T>(action: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            DISABLED.set(self.0);
        }
    }
    let _reset = Reset(DISABLED.replace(true));
    action()
}

fn binary(function: &Function, value: ClifValue, op: Opcode) -> Option<[ClifValue; 2]> {
    let value = function.dfg.resolve_aliases(value);
    let ValueDef::Result(inst, 0) = function.dfg.value_def(value) else {
        return None;
    };
    match function.dfg.insts[inst] {
        InstructionData::Binary { opcode, args } if opcode == op => Some(args),
        _ => None,
    }
}

pub(super) fn run(function: &mut Function) {
    #[cfg(test)]
    if DISABLED.get() {
        return;
    }
    let instructions = function
        .layout
        .blocks()
        .flat_map(|b| function.layout.block_insts(b))
        .collect::<Vec<_>>();
    let same = |a, b| function.dfg.resolve_aliases(a) == function.dfg.resolve_aliases(b);
    let mut products = HashMap::new();
    for &inst in &instructions {
        let InstructionData::Binary {
            opcode: Opcode::SmulOverflow,
            args,
        } = function.dfg.insts[inst]
        else {
            continue;
        };
        let result = function.dfg.first_result(inst);
        if function.dfg.value_type(result) != types::I64 {
            continue;
        }
        for (quotient, divisor) in [(args[0], args[1]), (args[1], args[0])] {
            if let Some([dividend, divided_by]) = binary(function, quotient, Opcode::Sdiv)
                && same(divisor, divided_by)
            {
                // Truncation toward zero gives |q*d| <= |x| with x's sign.
                // The only unrepresentable quotient (MIN / -1), and zero
                // division, still fail at the original, dominating division.
                products.insert(result, dividend);
            }
        }
    }
    let mut proven = Vec::new();
    for inst in instructions {
        let InstructionData::Binary { opcode, args } = function.dfg.insts[inst] else {
            continue;
        };
        let result = function.dfg.first_result(inst);
        let safe = match opcode {
            Opcode::SmulOverflow => products.contains_key(&result),
            Opcode::SsubOverflow => products
                .get(&function.dfg.resolve_aliases(args[1]))
                .is_some_and(|x| same(*x, args[0])),
            _ => false,
        };
        if safe {
            proven.push((inst, opcode, args));
        }
    }
    for (inst, opcode, args) in proven {
        let results = function.dfg.inst_results(inst).to_vec();
        let mut cursor = FuncCursor::new(function).at_inst(inst);
        let value = if opcode == Opcode::SmulOverflow {
            cursor.ins().imul(args[0], args[1])
        } else {
            cursor.ins().isub(args[0], args[1])
        };
        let clear = cursor.ins().iconst(types::I8, 0);
        cursor.func.dfg.clear_results(inst);
        cursor.func.dfg.change_to_alias(results[0], value);
        cursor.func.dfg.change_to_alias(results[1], clear);
        cursor.func.layout.remove_inst(inst);
    }
}
