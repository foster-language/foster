//! Protection-boundary checks before caller groups are collapsed/substituted.
//! These supplement coercion and MIR loans; they do not replace either check.
use super::*;

/// Corresponding reference origins in a representation-preserving type shell.
/// Interface fields are deliberately not structural: hidden storage remains in
/// the original item's ownership/provenance evidence, not an invented layout.
fn reference_pairs<'a>(expected: &'a Ty, actual: &'a Ty, out: &mut Vec<(&'a str, &'a str)>) {
    match (expected, actual) {
        (Ty::Reference(a, av), Ty::Reference(b, bv)) => {
            out.push((a, b));
            reference_pairs(av, bv, out);
        }
        (Ty::RawList(a), Ty::RawList(b))
        | (Ty::Sequence(a), Ty::Sequence(b))
        | (Ty::Remote(a), Ty::Remote(b))
        | (Ty::Future(a), Ty::Future(b)) => reference_pairs(a, b, out),
        (Ty::Record(a, aa), Ty::Record(b, ba)) if a == b => {
            for (a, b) in aa.iter().zip(ba) {
                reference_pairs(a, b, out);
            }
        }
        (Ty::Variant(a, aa), Ty::Variant(b, ba)) if a == b => {
            for (a, b) in aa.iter().zip(ba) {
                reference_pairs(a, b, out);
            }
        }
        _ => {}
    }
}

impl Checker<'_> {
    pub(super) fn check_callable_result_origins(
        &self,
        expected: &Ty,
        actual: &Ty,
        function: FunctionId,
    ) -> Result<(), FosterError> {
        // Borrowing a callable or putting it in a typed container must not
        // bypass the check before argument groups are instantiated at a call.
        let mut expected = expected;
        let mut actual = actual;
        while let Ty::Reference(_, value) = expected {
            expected = value;
        }
        while let Ty::Reference(_, value) = actual {
            actual = value;
        }
        fn result(ty: &Ty) -> Option<&Ty> {
            match ty {
                Ty::Callable { result, .. } | Ty::Function(_, result) => Some(result),
                _ => None,
            }
        }
        let (Some(expected_result), Some(actual_result)) = (result(expected), result(actual))
        else {
            match (expected, actual) {
                (Ty::RawList(a), Ty::RawList(b))
                | (Ty::Sequence(a), Ty::Sequence(b))
                | (Ty::Remote(a), Ty::Remote(b))
                | (Ty::Future(a), Ty::Future(b)) => {
                    self.check_callable_result_origins(a, b, function)?
                }
                (Ty::Record(a, aa), Ty::Record(b, ba)) if a == b => {
                    for (a, b) in aa.iter().zip(ba) {
                        self.check_callable_result_origins(a, b, function)?;
                    }
                }
                (Ty::Variant(a, aa), Ty::Variant(b, ba)) if a == b => {
                    for (a, b) in aa.iter().zip(ba) {
                        self.check_callable_result_origins(a, b, function)?;
                    }
                }
                _ => {}
            }
            return Ok(());
        };
        let mut returns = Vec::new();
        reference_pairs(expected_result, actual_result, &mut returns);
        let mut inputs = Vec::new();
        for (allowed, parameter) in expected.parameter_types().zip(actual.parameter_types()) {
            reference_pairs(allowed, parameter, &mut inputs);
        }
        for (expected_group, actual_group) in returns {
            if expected_group == "_" || expected_group == FRAME_GROUP {
                continue;
            }
            for (allowed, group) in &inputs {
                if (*group == actual_group
                    || *group == "_"
                    || actual_group == "_"
                    || *group == FRAME_GROUP
                    || actual_group == FRAME_GROUP)
                    && *allowed != "_"
                    && *allowed != FRAME_GROUP
                    && *allowed != expected_group
                {
                    return Err(self.error(function, "callable result provenance is incompatible: result may borrow an argument excluded by the expected reference group")
                        .with_note(format!("The result retains storage from argument group `{allowed}`, but the exposed result contract permits only `{expected_group}`. Abstraction cannot discard that origin dependency.")));
                }
            }
        }
        for (expected, actual) in expected.parameter_types().zip(actual.parameter_types()) {
            // A supplied callable must accept the callbacks its caller may pass.
            self.check_callable_result_origins(actual, expected, function)?;
        }
        self.check_callable_result_origins(expected_result, actual_result, function)
    }
}

#[cfg(test)]
mod tests;
