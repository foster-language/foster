use iced_x86::{
    Decoder, DecoderOptions, FlowControl, InstructionInfoFactory, Mnemonic, OpAccess, Register,
};

// Only inspect spans emitted for checked integer arithmetic. A length-preserving
// edit keeps relocation, unwind and branch-target offsets unchanged.
pub(super) fn check_location() -> cranelift_codegen::ir::SourceLoc {
    cranelift_codegen::ir::SourceLoc::new(1)
}

fn dead_after(code: &[u8], mut pc: usize, reg: Register, mut flags: u32) -> bool {
    let mut reg_live = reg != Register::None;
    let mut info = InstructionInfoFactory::new();
    for _ in 0..24 {
        let Some(rest) = code.get(pc..) else {
            return false;
        };
        let i = Decoder::with_ip(64, rest, pc as u64, DecoderOptions::NONE).decode();
        if i.is_invalid() || i.rflags_read() & flags != 0 {
            return false;
        }
        // Variable-count shifts and rotates can preserve their incoming flags.
        // Count only unconditional writes when proving the old flags dead.
        if matches!(
            i.mnemonic(),
            Mnemonic::Add
                | Mnemonic::Sub
                | Mnemonic::Cmp
                | Mnemonic::Test
                | Mnemonic::Xor
                | Mnemonic::Or
                | Mnemonic::And
        ) {
            flags &= !i.rflags_modified();
        }
        if reg_live {
            for u in info.info(&i).used_registers() {
                if u.register().full_register() == reg.full_register() {
                    if u.access() != OpAccess::Write {
                        return false;
                    }
                    if u.register() == reg || u.register().size() >= 2 {
                        reg_live = false
                    }
                }
            }
        }
        if !reg_live && flags == 0 {
            return true;
        }
        pc = match i.flow_control() {
            FlowControl::Next => i.next_ip() as usize,
            FlowControl::UnconditionalBranch => i.near_branch_target() as usize,
            // x86-64 calling conventions do not pass or return arithmetic flags.
            FlowControl::Call | FlowControl::IndirectCall | FlowControl::Return => {
                return !reg_live;
            }
            _ => return false,
        };
    }
    false
}

pub(super) fn fold(code: &mut [u8], range: std::ops::Range<usize>, starts: &[u32]) {
    let mut pc = range.start;
    while pc < range.end {
        let mut d = Decoder::with_ip(64, &code[pc..range.end], pc as u64, DecoderOptions::NONE);
        let set = d.decode();
        pc = set.next_ip() as usize;
        if set.mnemonic() != Mnemonic::Seto || !set.op0_register().is_gpr8() {
            continue;
        }
        let test = d.decode();
        let branch = d.decode();
        if test.mnemonic() != Mnemonic::Test
            || test.op0_register() != set.op0_register()
            || test.op1_register() != set.op0_register()
            || !matches!(branch.mnemonic(), Mnemonic::Je | Mnemonic::Jne)
            || starts
                .iter()
                .any(|&s| s as u64 > set.ip() && (s as u64) < branch.next_ip())
        {
            continue;
        }
        let dest = branch.near_branch_target() as usize;
        let next = branch.next_ip() as usize;
        let dead = |reg| {
            [dest, next]
                .into_iter()
                .all(|ip| dead_after(code, ip, reg, test.rflags_modified()))
        };
        if !dead(Register::None) {
            continue;
        }
        let start = if dead(set.op0_register()) {
            set.ip()
        } else {
            test.ip()
        } as usize;
        let j = branch.ip() as usize;
        // Leave the displacement and branch address intact. One multi-byte NOP
        // replaces the now-dead flag materialization and/or test.
        let nop: &[u8] = match j - start {
            2 => &[0x66, 0x90],
            3 => &[0x0f, 0x1f, 0],
            5 => &[0x0f, 0x1f, 0x44, 0, 0],
            6 => &[0x66, 0x0f, 0x1f, 0x44, 0, 0],
            7 => &[0x0f, 0x1f, 0x80, 0, 0, 0, 0],
            _ => continue,
        };
        let sense = u8::from(branch.mnemonic() == Mnemonic::Je);
        match &mut code[j..next] {
            [op @ (0x74 | 0x75), _] => *op = 0x70 + sense,
            [0x0f, op @ (0x84 | 0x85), _, _, _, _] => *op = 0x80 + sense,
            _ => continue,
        }
        code[start..j].copy_from_slice(nop);
        pc = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Both successors overwrite AL and flags. JE tests the negation of overflow.
    const CHECKED: [u8; 13] = [
        0x0f, 0x90, 0xc0, 0x84, 0xc0, 0x74, 0x03, 0x31, 0xc0, 0xc3, 0x31, 0xc0, 0xc3,
    ];

    #[test]
    fn preserves_displacement_and_both_branch_polarities() {
        for (old, new) in [(0x74, 0x71), (0x75, 0x70)] {
            let mut bytes = CHECKED;
            bytes[5] = old;
            fold(&mut bytes, 0..7, &[0, 7, 10]);
            assert_eq!(&bytes[5..7], &[new, 3]);
            assert_eq!(&bytes[7..], &CHECKED[7..]);
        }
    }

    #[test]
    fn preserves_live_registers_flags_and_alternate_entries() {
        let mut bytes = CHECKED;
        bytes[7..9].copy_from_slice(&[0x89, 0xc1]); // mov ecx,eax
        fold(&mut bytes, 0..7, &[]);
        assert_eq!(&bytes[..3], &CHECKED[..3]);
        assert_eq!(bytes[5], 0x71);
        let mut bytes = CHECKED;
        bytes[7..9].copy_from_slice(&[0x11, 0xc0]); // adc eax,eax reads carry
        let expected = bytes;
        fold(&mut bytes, 0..7, &[]);
        assert_eq!(bytes, expected);
        let mut bytes = CHECKED;
        fold(&mut bytes, 0..7, &[3]);
        assert_eq!(bytes, CHECKED);
    }
}
