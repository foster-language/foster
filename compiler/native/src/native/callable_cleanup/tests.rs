use super::*;

#[test]
fn callable_cleanup_tracks_captures_not_invocation_effects() {
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/native_callable_cleanup.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let prepared = prepare_with_options(&compilation, options).unwrap();
        let physical = super::super::physical::lower(&prepared, options).unwrap();
        let mut pure = 0;
        let mut effectful = 0;
        for layout in prepared.layouts.layouts() {
            let LayoutKind::Builtin {
                ty: ExecutableType::Function { result, .. },
            } = &layout.kind
            else {
                continue;
            };
            let name = format!("foster_drop_l{}", layout.id.0);
            let Some(function) = physical.functions().iter().find(|f| {
                physical
                    .module
                    .declarations()
                    .get_function_decl(f.id())
                    .name
                    .as_deref()
                    == Some(&name)
            }) else {
                continue;
            };
            if **result == ExecutableType::Integer {
                assert!(
                    function.summary().only_reclaims_memory(),
                    "{name}: {:?}",
                    function.summary()
                );
                assert!(
                    function.summary().reference_barrier(),
                    "freed storage must remain a reference barrier"
                );
                assert!(!function.summary().failure_barrier());
                pure += 1;
            } else if **result == ExecutableType::Bool {
                assert_eq!(
                    function.summary(),
                    FunctionSummary::UNKNOWN,
                    "owned capture cleanup cannot lose its effects"
                );
                effectful += 1;
            }
        }
        assert!(pure > 0 && effectful > 0);
    }
}

#[test]
fn unknown_producers_poison_nested_callable_storage_and_missing_evidence_stays_unknown() {
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/native_callable_cleanup.fos"
    ))
    .unwrap();
    let prepared = prepare(&compilation).unwrap();
    let mut provenance = Provenance::new(&prepared.physical_layouts);
    let callables = prepared
        .physical_layouts
        .layouts()
        .iter()
        .filter(|l| matches!(l.kind, PhysicalKind::Callable { .. }))
        .map(|l| l.id)
        .collect::<Vec<_>>();
    assert!(callables.len() >= 2);
    let containers = provenance
        .contained
        .iter()
        .filter(|(_, children)| !children.is_empty())
        .map(|(&id, children)| (id, children.clone()))
        .collect::<Vec<_>>();
    for (container, children) in containers {
        provenance.unknown = false;
        provenance.unknown_result(NativeType::Object(container));
        assert!(!children.is_empty() && provenance.unknown);
    }
    // Missing constructors do not turn an empty set into a proof of no effects.
    let isa = cranelift_native::builder()
        .unwrap()
        .finish(settings::Flags::new(settings::builder()))
        .unwrap();
    let mut module = PhysicalModule::new(
        ObjectBuilder::new(isa, "unknown-cleanup", default_libcall_names()).unwrap(),
    );
    assert!(provenance.targets(&module).is_empty());
    let layout = callables[0];
    let mut facts = super::super::function_summaries::Facts::default();
    let first = FuncId::from_u32(1);
    let second = FuncId::from_u32(2);
    for (index, release) in [first, second].into_iter().enumerate() {
        facts.memory.callable_constructors.insert(
            cranelift_codegen::ir::Inst::from_u32(index as u32),
            (layout, release),
        );
    }
    module.analysis_facts.insert(FuncId::from_u32(0), facts);
    provenance.unknown = false;
    assert_eq!(
        provenance.targets(&module)[&layout],
        HashSet::from([first, second])
    );
    provenance.unknown_result(NativeType::Object(layout));
    assert!(
        provenance.targets(&module).is_empty(),
        "an open producer must invalidate even known constructor targets"
    );
    assert!(Provenance::default().targets(&module).is_empty());
}
