//! Machine-code emission consumes fully expanded physical native IR.
use super::*;

impl PhysicalProgram {
    /// Consume verified CFGs without consulting ownership or source-level facts.
    pub fn emit_object(mut self) -> Result<ObjectArtifact, FosterError> {
        let mut patches = Vec::new();
        for function in self.functions {
            let mut context = self.module.make_context();
            context.func = function.body;
            self.module
                .define_function(function.id, &mut context)
                .map_err(|error| {
                    native_error(format!(
                        "cannot compile physical native function {}: {error}",
                        function.id.as_u32()
                    ))
                })?;
            let compiled = context.compiled_code().unwrap();
            if self.module.isa().triple().architecture.to_string() == "x86_64"
                && !compiled.bb_starts.is_empty()
            {
                let ranges: Vec<_> = compiled
                    .buffer
                    .get_srclocs_sorted()
                    .iter()
                    .filter(|r| r.loc == super::overflow_branch::check_location())
                    .map(|r| r.start as usize..r.end as usize)
                    .collect();
                if !ranges.is_empty() {
                    patches.push((function.id, ranges, compiled.bb_starts.clone()));
                }
            }
        }
        let mut product = self.module.finish();
        for (id, ranges, starts) in patches {
            let symbol = product.object.symbol(product.function_symbol(id));
            let offset = symbol.value as usize;
            let end = offset + symbol.size as usize;
            let section = symbol.section.id().unwrap();
            let code = &mut product.object.section_mut(section).data_mut()[offset..end];
            for range in ranges {
                super::overflow_branch::fold(code, range, &starts);
            }
        }
        let bytes = product
            .emit()
            .map_err(|error| native_error(format!("cannot encode the native object: {error}")))?;
        Ok(ObjectArtifact {
            bytes,
            result: self.result,
            accepts_arguments: self.accepts_arguments,
            runtime_strings: self.runtime_strings,
            releases_result: self.releases_result,
        })
    }
}
