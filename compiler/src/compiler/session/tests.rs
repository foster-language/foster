use super::*;

fn package(session: &mut CompilerSession, path: &Utf8Path, source: &str) -> Package {
    let program = session.sources_mut().parse_source(path, source).unwrap();
    let mut package =
        Package::from_program_with_core_cached("main", program, session.sources_mut()).unwrap();
    package.root = path.to_owned();
    let module = package.modules.get_mut("main").unwrap();
    module.source = Some(source.to_owned());
    module.source_path = Some(path.to_owned());
    package
}

#[test]
fn session_reuses_parses_and_bodies_but_keeps_strict_checks_fresh() {
    let path = Utf8Path::new("session/main.fos");
    let source = "func answer() -> Int { 42 }\nfunc main() -> Int { answer() }";
    let mut session = CompilerSession::new();
    let first = package(&mut session, path, source);
    session.check_recovering(first).unwrap();
    let reused = session.bodies[path]
        .borrow()
        .stats
        .reused
        .values()
        .sum::<usize>();
    let second = package(&mut session, path, source);
    session.check_recovering(second).unwrap();
    assert_eq!(session.sources().source_parse_count(path), 1);
    assert!(
        session.bodies[path]
            .borrow()
            .stats
            .reused
            .values()
            .sum::<usize>()
            > reused
    );

    let invalid = package(&mut session, path, &source.replace("{ 42 }", "{ false }"));
    let recovered = session.check_recovering(invalid.clone()).unwrap();
    assert!(!recovered.diagnostics.is_empty());
    assert!(session.check(invalid).is_err());
    assert!(session.check(recovered.package.clone()).is_err());
    let repaired = package(&mut session, path, source);
    let checked = session.check(repaired).unwrap();
    assert_eq!(
        crate::vm::run(&checked).unwrap(),
        crate::vm::Value::Integer(42)
    );
}

#[test]
fn ast_only_packages_do_not_reuse_unknown_source_bodies() {
    let mut session = CompilerSession::new();
    for (body, errors) in [("42", false), ("false", true)] {
        let package = Package::from_program_with_core(
            "main",
            crate::parse(&format!("func main() -> Int {{ {body} }}")).unwrap(),
        )
        .unwrap();
        let recovered = session.check_recovering(package).unwrap();
        assert_eq!(!recovered.diagnostics.is_empty(), errors);
        assert!(session.bodies.is_empty());
    }
}

#[test]
fn session_invalidates_dependencies_and_releases_evicted_state() {
    let root = std::env::current_dir().unwrap();
    let first = Utf8PathBuf::from_path_buf(root.join("session/first.fos")).unwrap();
    let second = Utf8PathBuf::from_path_buf(root.join("session/second.fos")).unwrap();
    let other = Utf8PathBuf::from_path_buf(root.join("session/other.fos")).unwrap();
    let dependency = root.join("session/dependency");
    let source = "func main() -> Int { 42 }";
    let mut session = CompilerSession::new();
    for path in [&first, &second, &other] {
        let package = package(&mut session, path, source);
        session.check_recovering(package).unwrap();
    }
    for path in [&first, &second] {
        session
            .sources_mut()
            .package_inputs
            .insert(path.clone(), vec![dependency.clone()]);
    }
    let released = std::rc::Rc::downgrade(&session.bodies[&first]);
    let retained = std::rc::Rc::downgrade(&session.bodies[&other]);
    session.invalidate_paths(&[dependency.join("new.fos")], &HashSet::new());
    assert!(released.upgrade().is_none());
    assert!(!session.bodies.contains_key(&second));
    assert!(retained.upgrade().is_some());

    session.retain(
        &HashSet::from([other.clone()]),
        &HashSet::from([other.clone()]),
    );
    assert!(!session.sources().package_inputs.contains_key(&first));
    session.sources_mut().parse_source(&first, source).unwrap();
    session.sources_mut().parse_source(&other, source).unwrap();
    assert_eq!(session.sources().source_parse_count(&first), 2);
    assert_eq!(session.sources().source_parse_count(&other), 1);
    session.invalidate_paths(&[], &HashSet::from([other]));
    assert!(retained.upgrade().is_none());
}

#[test]
fn a_cancelled_session_can_be_checked_again() {
    let mut session = CompilerSession::new();
    let input = package(
        &mut session,
        Utf8Path::new("session/cancelled.fos"),
        "func main() -> Int { 42 }",
    );
    let error =
        super::super::cancellation::scope(|| true, || session.check_recovering(input.clone()))
            .unwrap_err();
    assert!(super::super::cancellation::is_cancellation(&error));
    assert!(
        session
            .check_recovering(input)
            .unwrap()
            .diagnostics
            .is_empty()
    );
}
