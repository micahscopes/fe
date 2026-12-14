use fe_parser::{
    RecoveryMode, SyntaxNode,
    ast::{self, prelude::*},
};

#[test]
fn derive_protocol_retains_its_static_const_method() {
    let source = include_str!("../../../ingots/core/src/derive.fe");
    let (green, errors) = fe_parser::parse_source_file(source, RecoveryMode::Recover);
    let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
    assert!(errors.is_empty(), "{errors:?}\n{:#?}", root.syntax());
    let definition = root
        .syntax()
        .descendants()
        .find_map(ast::Trait::cast)
        .unwrap();
    let methods = definition
        .item_list()
        .unwrap()
        .into_iter()
        .filter_map(|item| match item.kind() {
            ast::TraitItemKind::Func(function) => {
                function.sig().name().map(|name| name.text().to_string())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(methods, ["requires", "interface", "derive"]);
}

#[test]
fn native_declared_multiline_headers_keep_provider_paths() {
    let source =
        "impl Score for Pair with (\n Fields\n)\nimpl Score for Pair with (mod_ :: Provider)\n";
    let (green, errors) = fe_parser::parse_source_file(source, RecoveryMode::Recover);
    let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    let headers = root
        .syntax()
        .descendants()
        .filter_map(ast::ImplTrait::cast)
        .collect::<Vec<_>>();
    assert_eq!(headers.len(), 2);
    assert!(
        headers
            .iter()
            .all(|header| header.derive_provider().is_some())
    );
}

#[test]
fn native_derive_missing_opening_parenthesis_reports_errors() {
    for source in [
        "impl Score for Pair with",
        "impl Score for Pair with Provider",
        "impl Score for Pair with Provider)",
        "impl Score for Pair with [Provider]",
    ] {
        for mode in [RecoveryMode::Recover, RecoveryMode::NoRecover] {
            let (_, errors) = fe_parser::parse_source_file(source, mode);
            assert!(!errors.is_empty(), "expected parse errors for {source:?}");
        }
    }
}

#[test]
fn native_derive_missing_closing_parenthesis_reports_errors() {
    for source in [
        "impl Score for Pair with (Provider",
        "impl Score for Pair with (mod_::Provider<u256>",
        "impl Score for Pair with (Provider]",
        "impl Score for Pair with (Provider, Other)",
    ] {
        for mode in [RecoveryMode::Recover, RecoveryMode::NoRecover] {
            let (_, errors) = fe_parser::parse_source_file(source, mode);
            assert!(!errors.is_empty(), "expected parse errors for {source:?}");
        }
    }
}

#[test]
fn native_derive_malformed_provider_clause_preserves_following_items() {
    for clause in [
        "with",
        "with Provider",
        "with Provider)",
        "with [Provider]",
        "with (",
        "with ()",
        "with (Provider",
        "with (Provider]",
        "with (mod_::)",
        "with (Provider, Other)",
    ] {
        let source = format!(
            "impl Score for Pair {clause}\nfn after() {{}}\nimpl Score for Pair with (mod_::Provider<u256>)\n"
        );
        let (green, errors) = fe_parser::parse_source_file(&source, RecoveryMode::Recover);
        let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
        assert!(!errors.is_empty(), "expected parse errors for {source:?}");
        assert_eq!(root.syntax().text().to_string(), source);
        let items = root.items().unwrap().into_iter().collect::<Vec<_>>();
        assert_eq!(items.len(), 3, "{source}\n{:#?}", root.syntax());
        let Some(ast::ItemKind::Func(function)) = items[1].kind() else {
            panic!(
                "following function was lost: {source}\n{:#?}",
                root.syntax()
            );
        };
        assert_eq!(function.sig().name().unwrap().text(), "after");
        assert!(function.body().is_some());
        let Some(ast::ItemKind::ImplTrait(header)) = items[2].kind() else {
            panic!("following impl was lost: {source}\n{:#?}", root.syntax());
        };
        assert_eq!(
            header
                .derive_provider()
                .unwrap()
                .syntax()
                .text()
                .to_string(),
            "mod_::Provider<u256>"
        );
    }
}

#[test]
fn native_derive_missing_delimiters_preserve_enclosing_module() {
    for clause in ["with Provider", "with (Provider", "with ("] {
        let source = format!("mod inner {{\nimpl Score for Pair {clause}\n}}\nfn outside() {{}}\n");
        let (green, errors) = fe_parser::parse_source_file(&source, RecoveryMode::Recover);
        let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
        assert!(!errors.is_empty(), "expected parse errors for {source:?}");
        assert_eq!(root.syntax().text().to_string(), source);
        let items = root.items().unwrap().into_iter().collect::<Vec<_>>();
        assert_eq!(items.len(), 2, "{source}\n{:#?}", root.syntax());
        let Some(ast::ItemKind::Mod(module)) = items[0].kind() else {
            panic!("enclosing module was lost: {source}\n{:#?}", root.syntax());
        };
        assert_eq!(module.items().unwrap().into_iter().count(), 1);
        let Some(ast::ItemKind::Func(function)) = items[1].kind() else {
            panic!(
                "following function was lost: {source}\n{:#?}",
                root.syntax()
            );
        };
        assert_eq!(function.sig().name().unwrap().text(), "outside");
    }
}

#[test]
fn native_derive_valid_provider_paths_parse_without_recovery() {
    for source in [
        "impl Score for Pair with (Provider)\n",
        "impl Score for Pair with (\n // provider\n mod_::Provider<u256>\n)\n",
        "impl<T> Score for Box2<T> with (Within) where T: Ord\n",
    ] {
        let (green, errors) = fe_parser::parse_source_file(source, RecoveryMode::NoRecover);
        let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
        assert!(errors.is_empty(), "{source}\n{errors:?}");
        assert_eq!(root.syntax().text().to_string(), source);
        let header = root
            .syntax()
            .descendants()
            .find_map(ast::ImplTrait::cast)
            .unwrap();
        assert!(header.derive_provider().is_some());
        assert!(header.item_list().is_none());
    }
}

#[test]
fn an_inherent_impl_cannot_name_a_derive_provider() {
    let source = "impl Packet with (InspectAbi)\n";
    for mode in [RecoveryMode::Recover, RecoveryMode::NoRecover] {
        let (_, errors) = fe_parser::parse_source_file(source, mode);
        assert!(!errors.is_empty(), "{source}");
    }
}

#[test]
fn with_remains_an_identifier_in_ordinary_impl_headers() {
    let source = "impl with {}\nimpl with for Pair {}\nimpl Score for with {}\n";
    for mode in [RecoveryMode::Recover, RecoveryMode::NoRecover] {
        let (green, errors) = fe_parser::parse_source_file(source, mode);
        assert!(errors.is_empty(), "{errors:?}");
        let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
        let items = root.items().unwrap().into_iter().collect::<Vec<_>>();
        assert_eq!(items.len(), 3);
        assert!(matches!(items[0].kind(), Some(ast::ItemKind::Impl(_))));
        for item in &items[1..] {
            let Some(ast::ItemKind::ImplTrait(header)) = item.kind() else {
                panic!("expected a trait implementation: {item:?}");
            };
            assert!(header.derive_provider().is_none());
        }
    }
}

#[test]
fn impl_header_recovery_keeps_provider_and_ordinary_headers_distinct() {
    for (invalid, trait_impl) in [
        ("impl Score with (Provider) for Pair {}", false),
        ("impl Score extra for Pair {}", true),
        ("impl Score with for Pair {}", true),
    ] {
        let source = format!("{invalid}\nimpl Score for Pair with (Provider)\n");
        let (green, errors) = fe_parser::parse_source_file(&source, RecoveryMode::Recover);
        assert!(!errors.is_empty(), "{source}");
        let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
        let items = root.items().unwrap().into_iter().collect::<Vec<_>>();
        assert_eq!(items.len(), 2, "{source}\n{:#?}", root.syntax());
        assert_eq!(
            matches!(items[0].kind(), Some(ast::ItemKind::ImplTrait(_))),
            trait_impl,
            "{source}\n{:#?}",
            root.syntax()
        );
        let Some(ast::ItemKind::ImplTrait(header)) = items[1].kind() else {
            panic!("following derive header was lost: {source}");
        };
        assert!(header.derive_provider().is_some(), "{source}");
    }
}

#[test]
fn constraint_kind_and_trait_bound_parse_distinctly() {
    let source = "
trait Constraint {}
trait Foo<T: Constraint, G: (Constraint), P: * -> Constraint> {}
";
    let (green, errors) = fe_parser::parse_source_file(source, RecoveryMode::NoRecover);
    let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
    assert!(errors.is_empty(), "{errors:?}\n{:#?}", root.syntax());
    let mut bounds = root.syntax().descendants().filter_map(ast::TypeBound::cast);
    let ordinary = bounds.next().unwrap();
    let goal = bounds.next().unwrap();
    let family = bounds.next().unwrap();
    assert!(bounds.next().is_none());

    assert!(ordinary.trait_bound().is_some());
    assert!(goal.kind_bound().unwrap().mono().unwrap().is_constraint());

    let family = family.kind_bound().unwrap().abs().unwrap();
    assert!(!family.lhs().unwrap().mono().unwrap().is_constraint());
    assert!(family.rhs().unwrap().mono().unwrap().is_constraint());
}

#[test]
fn where_clause_of_a_written_derive_header_keeps_the_next_trait_item_out() {
    // The header has no body, so the next line starts a new item. The trait
    // must not be read as another predicate of the clause.
    for source in [
        "impl Eq for Foo with (Derive) where T: Eq\ntrait Next {}",
        "impl Eq for Foo with (Derive) where T: Eq,\ntrait Next: Parent {}",
    ] {
        let (green, errors) = fe_parser::parse_source_file(source, RecoveryMode::Recover);
        assert!(errors.is_empty(), "{source}\n{errors:?}");
        let root = ast::Root::cast(SyntaxNode::new_root(green)).unwrap();
        let header = root
            .syntax()
            .descendants()
            .find_map(ast::ImplTrait::cast)
            .unwrap();
        assert!(header.derive_provider().is_some(), "{source}");
        let predicates = header.where_clause().unwrap().into_iter().count();
        assert_eq!(predicates, 1, "{source}");
        assert_eq!(
            root.syntax()
                .descendants()
                .filter(|node| node.kind() == fe_parser::SyntaxKind::Trait)
                .count(),
            1,
            "{source}"
        );
    }
}
