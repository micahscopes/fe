use fe_parser::{
    RecoveryMode, SyntaxKind, SyntaxNode,
    ast::{self, prelude::*},
};

#[test]
fn module_request() {
    let source = "pub mod generated with (lib::P<u8>)\nmod plain {}\nmod child with (\n P\n)\nimpl A for B with (P)\nfn after() {}\n";
    for mode in [RecoveryMode::Recover, RecoveryMode::NoRecover] {
        let (green, errors) = fe_parser::parse_source_file(source, mode);
        assert!(errors.is_empty(), "{errors:?}");
        let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
        assert_eq!(root.items().unwrap().into_iter().count(), 5);
        let modules: Vec<_> = root
            .syntax()
            .descendants()
            .filter_map(ast::Mod::cast)
            .collect();
        assert_eq!(modules.len(), 3);
        for (module, expected) in modules.iter().zip([Some("lib::P<u8>"), None, Some("P")]) {
            let path = module
                .generate_provider()
                .map(|p| p.syntax().text().to_string());
            assert_eq!(path.as_deref().map(str::trim), expected);
            assert_eq!(module.items().is_none(), expected.is_some());
        }
        assert!(
            root.syntax()
                .descendants()
                .find_map(ast::ImplTrait::cast)
                .unwrap()
                .derive_provider()
                .is_some()
        );
    }
    for clause in ["with", "with ()", "with (P", "with P", "with (P, Q)"] {
        let input = format!("mod bad {clause}\nfn after() {{}}\n");
        for mode in [RecoveryMode::Recover, RecoveryMode::NoRecover] {
            let (_, errors) = fe_parser::parse_source_file(&input, mode);
            assert!(!errors.is_empty(), "{input}");
        }
        let (green, _) = fe_parser::parse_source_file(&input, RecoveryMode::Recover);
        let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
        assert_eq!(root.syntax().text().to_string(), input);
        assert!(
            root.syntax()
                .descendants()
                .filter_map(ast::Func::cast)
                .any(|f| f.sig().name().is_some_and(|n| n.text() == "after")),
            "{input}"
        );
    }

    let header = "mod missing with (Arithmetic)";
    for (gap, body, following) in [
        (" ", "{}", ""),
        (" ", "{}", "\nfn after() {}\n"),
        ("\n", "{\n    fn rejected() {}\n}", "\nfn after() {}\n"),
        (" ", "{\n    fn rejected() {}", ""),
    ] {
        let input = format!("{header}{gap}{body}{following}");
        let start = header.len() + gap.len();
        for mode in [RecoveryMode::Recover, RecoveryMode::NoRecover] {
            let (green, errors) = fe_parser::parse_source_file(&input, mode);
            assert_eq!(errors.len(), 1, "{input}: {errors:?}");
            let error = &errors[0];
            let range = error.range();
            assert_eq!(usize::from(range.start()), start);
            assert_eq!(usize::from(range.end()), start + body.len());
            assert_eq!(
                error.msg(),
                "a module generation request cannot have a body"
            );

            let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
            assert_eq!(root.syntax().text().to_string(), input);
            let module = root
                .syntax()
                .descendants()
                .find_map(ast::Mod::cast)
                .unwrap();
            assert!(module.generate_provider().is_some());
            assert!(module.items().is_none());
            let rejected = module
                .syntax()
                .children()
                .find(|node| node.kind() == SyntaxKind::Error)
                .unwrap();
            assert_eq!(rejected.text().to_string(), body);
            let functions: Vec<_> = root
                .syntax()
                .descendants()
                .filter_map(ast::Func::cast)
                .collect();
            assert_eq!(functions.len(), usize::from(!following.is_empty()));
            if let Some(function) = functions.first() {
                assert_eq!(function.sig().name().unwrap().text(), "after");
            }
        }
    }
}
