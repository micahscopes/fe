//! The marked list splice `${..xs}` and the `quote type { .. }` form.

use fe_parser::{
    RecoveryMode, SyntaxNode,
    ast::{
        QuoteExpr, QuoteHole, QuoteHoleArm, QuoteHoleExpr, QuoteHoleType, QuoteTypeList,
        prelude::AstNode,
    },
    parse_source_file,
};

fn parse(source: &str) -> (SyntaxNode, Vec<String>) {
    let (green, errors) = parse_source_file(source, RecoveryMode::Recover);
    let root = SyntaxNode::new_root(green);
    assert_eq!(
        root.to_string(),
        source,
        "the tree must keep the source text"
    );
    (root, errors.iter().map(|e| e.msg()).collect())
}

fn quote_wrapping(body: &str) -> String {
    format!("const fn provider() {{\n    let q = {body}\n}}")
}

#[test]
fn a_list_splice_parses_in_every_list_position() {
    for body in [
        // tuple type, generic arguments, tuple expression, call arguments
        "quote { type S = (u8, ${..ts}) }",
        "quote { type S = Pair<u8, ${..ts}> }",
        "quote { const V: u8 = (1, ${..vs}) }",
        "quote { fn f() { g(1, ${..vs}) } }",
        "quote { fn f() { h<${..ts}>(1) } }",
        // arms, items, where predicates
        "quote { match x { ${..arms} } }",
        "quote { fn f() {}\n ${..items} }",
        "quote { where ${..preds} }",
        // the type list of `quote type`
        "quote type { u8, ${..ts} }",
        "quote type { ${..ts} }",
        "quote type { }",
    ] {
        let (_, errors) = parse(&quote_wrapping(body));
        assert!(errors.is_empty(), "{body}: {errors:?}");
    }
}

#[test]
fn a_spread_is_marked_on_its_hole_node_and_an_ordinary_hole_is_not() {
    let (root, errors) = parse(&quote_wrapping(
        "quote { type S = (${a}, ${..b}) \n const V: u8 = (${c}, ${..d}) }",
    ));
    assert!(errors.is_empty(), "{errors:?}");
    let types: Vec<_> = root.descendants().filter_map(QuoteHoleType::cast).collect();
    assert_eq!(
        types
            .iter()
            .map(QuoteHoleType::is_spread)
            .collect::<Vec<_>>(),
        [false, true]
    );
    let exprs: Vec<_> = root.descendants().filter_map(QuoteHoleExpr::cast).collect();
    assert_eq!(
        exprs
            .iter()
            .map(QuoteHoleExpr::is_spread)
            .collect::<Vec<_>>(),
        [false, true]
    );
    assert_eq!(
        exprs[1].value().unwrap().syntax().to_string(),
        "d",
        "the operand excludes the marker"
    );
}

#[test]
fn arm_item_and_where_splices_keep_their_nodes() {
    let (root, errors) = parse(&quote_wrapping("quote { match x { ${a}, ${..b} } }"));
    assert!(errors.is_empty(), "{errors:?}");
    let arms: Vec<_> = root.descendants().filter_map(QuoteHoleArm::cast).collect();
    assert_eq!(
        arms.iter().map(QuoteHoleArm::is_spread).collect::<Vec<_>>(),
        [false, true]
    );

    let (root, errors) = parse(&quote_wrapping("quote { fn f() {}\n ${a}\n ${..b} }"));
    assert!(errors.is_empty(), "{errors:?}");
    let items: Vec<_> = root.descendants().filter_map(QuoteHole::cast).collect();
    assert_eq!(
        items.iter().map(QuoteHole::is_spread).collect::<Vec<_>>(),
        [false, true]
    );
}

#[test]
fn parentheses_around_a_spread_are_a_tuple_expression() {
    let (root, errors) = parse(&quote_wrapping("quote { (${..vs}) }"));
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        root.descendants()
            .any(|n| n.kind() == fe_parser::SyntaxKind::TupleExpr),
        "a parenthesized spread is a tuple"
    );
    let (root, _) = parse(&quote_wrapping("quote { (${v}) }"));
    assert!(
        root.descendants()
            .all(|n| n.kind() != fe_parser::SyntaxKind::TupleExpr),
        "an ordinary parenthesized hole is not a tuple"
    );
}

#[test]
fn quote_type_has_a_type_list_body() {
    let (root, errors) = parse(&quote_wrapping("quote type { u8, (u16, ${t}), ${..ts}, }"));
    assert!(errors.is_empty(), "{errors:?}");
    let quote = root.descendants().find_map(QuoteExpr::cast).unwrap();
    assert!(quote.is_type_quote());
    let list: QuoteTypeList = quote.type_list().unwrap();
    assert_eq!(list.into_iter().count(), 3);
    assert!(quote.body().is_none() && quote.item_list().is_none());

    let (root, _) = parse(&quote_wrapping("quote { type S = u8 }"));
    let quote = root.descendants().find_map(QuoteExpr::cast).unwrap();
    assert!(!quote.is_type_quote(), "an item quote is not a type quote");
}

#[test]
fn a_spread_outside_a_list_is_refused() {
    for body in [
        "quote { fn f(x: ${..t}) {} }",
        "quote { fn f() { ${..a} + 1 } }",
        "quote { fn f() { let x = ${..a} } }",
        "quote { fn f() { match x { ${..p} => 1 } } }",
        "quote { fn ${..name}() {} }",
    ] {
        let (_, errors) = parse(&quote_wrapping(body));
        assert!(
            errors
                .iter()
                .any(|e| e.contains("only allowed as an element of a list")
                    || e.contains("expected")),
            "{body}: {errors:?}"
        );
    }
}

#[test]
fn a_spread_in_an_array_literal_is_accepted() {
    for body in [
        "quote { fn f() { [${..a}] } }",
        "quote { fn f() { [1, ${..a}, 2] } }",
    ] {
        let (_, errors) = parse(&quote_wrapping(body));
        assert!(errors.is_empty(), "{body}: {errors:?}");
    }
}

#[test]
fn a_spread_cannot_supply_an_array_repeat_operand() {
    for body in [
        "quote { fn f() { [${..a}; 2] } }",
        "quote { fn f() { [0; ${..a}] } }",
    ] {
        let (_, errors) = parse(&quote_wrapping(body));
        assert!(!errors.is_empty(), "{body}: {errors:?}");
    }
}

#[test]
fn a_spread_outside_a_quotation_is_refused_as_before() {
    let (_, errors) = parse("fn f() { g(${..a}) }");
    assert!(
        errors
            .iter()
            .any(|e| e.contains("quotation holes are only allowed inside quote")),
        "{errors:?}"
    );
}

#[test]
fn an_ordinary_range_hole_and_other_programs_are_unchanged() {
    // `quote type` is not a quotation when `type` does not open a body.
    let (root, _) = parse("fn f() { let quote = 1\n quote }");
    assert_eq!(root.descendants().filter_map(QuoteExpr::cast).count(), 0);
    // a hole whose operand is a bounded range is still an expression hole
    let (root, errors) = parse(&quote_wrapping("quote { fn f() { ${0..n} } }"));
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        root.descendants()
            .filter_map(QuoteHoleExpr::cast)
            .all(|h| !h.is_spread())
    );
}

#[test]
fn declaration_quote_heads_share_their_destination_elements() {
    use fe_parser::ast::DeclListElement;

    fn element_order<T>(elements: impl Iterator<Item = DeclListElement<T>>) -> Vec<bool> {
        elements
            .map(|element| matches!(element, DeclListElement::Spread(_)))
            .collect()
    }

    for (head, literal, mixed) in [
        (
            "params",
            "_ ${name}: u8",
            "x: u8, ${..middle}, _ ${name}: u16,",
        ),
        (
            "fields",
            "pub ${name}: u8",
            "x: u8, ${..middle}, pub ${name}: u16,",
        ),
        (
            "variants",
            "${name}",
            "First, ${..middle}, ${name} { x: u16 },",
        ),
    ] {
        for (entries, expected) in [
            ("", &[][..]),
            (literal, &[false][..]),
            ("${..middle}", &[true][..]),
            (mixed, &[false, true, false][..]),
        ] {
            let source = quote_wrapping(&format!("quote {head} {{ {entries} }}"));
            let (root, errors) = parse(&source);
            assert!(errors.is_empty(), "{source}: {errors:?}");
            let quote = root.descendants().find_map(QuoteExpr::cast).unwrap();
            let actual = match head {
                "params" => element_order(quote.param_list().unwrap().elements()),
                "fields" => element_order(quote.field_list().unwrap().elements()),
                "variants" => element_order(quote.variant_list().unwrap().elements()),
                _ => unreachable!(),
            };
            assert_eq!(actual, expected, "{source}");
        }
    }
}

#[test]
fn declaration_spreads_are_complete_list_elements() {
    let source = quote_wrapping(
        r#"quote {
    struct Record { ${..fields}, ${name}: u8 }
    enum Choice { A, ${..variants}, ${name} { ${..fields} } }
    trait Tr {
        fn f(self, ${..params})
        ${members}
        ${..members}
    }
    impl Record {
        ${..members}
        fn g(self, _ ${name}: u8, ${..params}) {}
    }
    impl Tr for Record {
        ${..members}
    }
}"#,
    );
    let (root, errors) = parse(&source);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        root.descendants()
            .filter_map(QuoteHole::cast)
            .filter(QuoteHole::is_spread)
            .count(),
        8
    );

    for invalid in [
        "quote params { _ ${..name}: u8 }",
        "quote fields { pub ${..name}: u8 }",
        "quote variants { ${..variants}(u8) }",
        "quote { fn f(x: ${..ty}) {} }",
        "quote { fn f(${..params}: u8) {} }",
        "quote { struct S { ${..fields}: u8 } }",
        "quote { enum E { ${..variants} { f: u8 } } }",
    ] {
        let (_, errors) = parse(&quote_wrapping(invalid));
        assert!(!errors.is_empty(), "{invalid}");
    }

    let (_, errors) = parse("fn ordinary(${..params}) {}");
    assert!(!errors.is_empty());
    let (_, errors) = parse("fn ordinary(params: u8, fields: u8, variants: u8) { params }");
    assert!(errors.is_empty(), "{errors:?}");
}
