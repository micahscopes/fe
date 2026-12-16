// Formatting tests are in tests/fixtures/*.fe with snapshot tests.
// See tests/format_snapshots.rs for the test harness.

#[test]
fn test_pretty_group_behavior() {
    use pretty::RcDoc;

    // Simulate: struct Point { x: i32, y: i32 }
    let sep: RcDoc<()> = RcDoc::text(",").append(RcDoc::line());
    let inner: RcDoc<()> = RcDoc::text("x: i32")
        .append(sep)
        .append(RcDoc::text("y: i32"));

    let fields: RcDoc<()> = RcDoc::text("{")
        .append(RcDoc::line().append(inner).nest(4))
        .append(RcDoc::line())
        .append(RcDoc::text("}"))
        .group();

    let doc: RcDoc<()> = RcDoc::text("struct Point ").append(fields);

    let mut output = Vec::new();
    doc.render(100, &mut output).unwrap();
    let result = String::from_utf8(output).unwrap();
    assert_eq!(result, "struct Point { x: i32, y: i32 }");
}

#[test]
fn test_struct_one_line() {
    let source = "struct Point{x:i32,y:i32}";
    let config = crate::Config::default();
    let result = crate::format_str(source, &config).unwrap();
    assert_eq!(result, "struct Point { x: i32, y: i32 }");
}

#[test]
fn test_struct_with_comments_and_blank_lines() {
    let source = "// before

struct Point{x:i32,y:i32}

// after
";
    let config = crate::Config::default();
    let result = crate::format_str(source, &config).unwrap();
    assert!(result.contains("struct Point { x: i32, y: i32 }"));
    // Should preserve blank lines
    assert!(result.contains("\n\nstruct Point"));
    assert!(result.contains("}\n\n// after"));
}

#[test]
fn test_takes_array_single_param() {
    let source = "fn takes_array(arr:Array<i32,10>) {}";
    let config = crate::Config::default();
    let result = crate::format_str(source, &config).unwrap();
    assert_eq!(result, "fn takes_array(arr: Array<i32, 10>) {}");
}

#[test]
fn test_with_shorthand_preserves_content() {
    // Regression: `with (expr)` shorthand (no `Key = value`) was silently
    // deleted because WithParam::to_doc only looked for a Path child.
    let source = "fn test() {\n    with (counter) {\n        bump_twice()\n    }\n}\n";
    let config = crate::Config::default();
    let result = crate::format_str(source, &config).unwrap();
    assert!(
        result.contains("counter"),
        "formatter deleted with-param content! got:\n{result}"
    );
}
#[test]
fn quotation_splice_documents_format_values_without_losing_categories() {
    use crate::ast::ToDoc;
    use parser::{RecoveryMode, SyntaxNode, ast, ast::prelude::AstNode, parse_source_file};

    let source = r#"const fn make() {
    quote {
        impl Eq for ${type_for(1,2)} where ${bounds_for(1,2)} {
            fn eq(self) -> bool { match self { ${pattern_for(1,2)} => true } }
        }
    }
}"#;
    let (green, errors) = parse_source_file(source, RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:#?}");
    let root = SyntaxNode::new_root(green);
    let config = crate::Config::default();
    let ctx = crate::RewriteContext {
        source,
        config: &config,
        alloc: pretty::RcAllocator,
    };
    let render = |doc: crate::ast::types::Doc<'_>| {
        let mut output = Vec::new();
        doc.render(100, &mut output).unwrap();
        String::from_utf8(output).unwrap()
    };
    let ty = root
        .descendants()
        .filter_map(ast::Type::cast)
        .find(|ty| matches!(ty.kind(), ast::TypeKind::QuoteHole(_)))
        .expect("type splice");
    assert_eq!(render(ty.to_doc(&ctx)), "${type_for(1, 2)}");
    let pat = root
        .descendants()
        .filter_map(ast::Pat::cast)
        .find(|pat| matches!(pat.kind(), ast::PatKind::QuoteHole(_)))
        .expect("pattern splice");
    assert_eq!(render(pat.to_doc(&ctx)), "${pattern_for(1, 2)}");
    let clause = root
        .descendants()
        .find_map(ast::WhereClause::cast)
        .expect("where clause with predicate splice");
    assert_eq!(render(clause.to_doc(&ctx)), "where ${bounds_for(1, 2)}");
}

#[test]
fn quotation_open_binders_and_splice_comments_survive_formatting() {
    let source = r#"const fn make() { quote(other) {
    impl Eq for $// type
{record} where ${bounds} {
        fn eq(self) -> bool { match self { ${pattern} => other.${field} == ${value} } }
    }
} }"#;
    let config = crate::Config::default();
    let formatted = crate::format_str(source, &config).expect("format valid quotation");
    for fragment in [
        "quote(other)",
        "// type",
        "where ${bounds}",
        "${pattern} => other.${field} == ${value}",
    ] {
        assert!(formatted.contains(fragment), "{formatted}");
    }
    let (_, errors) = parser::parse_source_file(&formatted, parser::RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:#?}\n{formatted}");
    assert_eq!(
        crate::format_str(&formatted, &config).expect("format again"),
        formatted
    );
}

#[test]
fn explicit_derive_headers_keep_their_provider_and_requirements() {
    // Regression: the header printer had no case for `with (P)`, so an
    // explicit derive request formatted as an empty handwritten impl.
    let config = crate::Config::default();
    for source in [
        "impl Score for Pair with (FieldCount)\n",
        "impl<T: Bits> Report for Envelope<T> with (providers::FirstField)\n",
        "impl Report for Plain with (Scaled<10>)\n",
        "impl<T> Report for Envelope<T> with (FirstField) where T: Bits\n",
    ] {
        let result = crate::format_str(source, &config).unwrap();
        assert_eq!(result.trim_end(), source.trim_end());
    }
    let trait_header = crate::format_str("impl Score for Pair with(FieldCount)", &config).unwrap();
    assert_eq!(
        trait_header.trim_end(),
        "impl Score for Pair with (FieldCount)"
    );
}

#[test]
fn module_provider_headers_roundtrip_with_paths_and_comments() {
    use parser::{NodeOrToken, RecoveryMode, SyntaxKind, SyntaxNode, parse_source_file};

    let source = r#"pub mod numbers with(ingot::providers::Scaled<10>)
mod with // ordinary body
{ fn ordinary() {} }
mod with with( // provider follows
    Family<u8>::Provider
) // request ends here
// separate from the request
fn after() {}
mod outer {
mod nested with (Provider) // nested request
fn inside() {}
}
mod last with (Provider) // final request
"#;
    let syntax_shape = |source: &str| {
        let (green, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        SyntaxNode::new_root(green)
            .descendants_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Node(node) => Some((node.kind(), node.ancestors().count(), None)),
                NodeOrToken::Token(token)
                    if !token.kind().is_trivia() && token.kind() != SyntaxKind::Newline =>
                {
                    Some((
                        token.kind(),
                        token.parent_ancestors().count() + 1,
                        Some(token.text().to_owned()),
                    ))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let config = crate::Config::default();
    let formatted = crate::format_str(source, &config).expect("format module requests");
    for fragment in [
        "pub mod numbers with (ingot::providers::Scaled<10>)",
        "mod with // ordinary body",
        "mod with with ( // provider follows",
        "\n    Family<u8>::Provider\n) // request ends here\n// separate from the request",
        "fn ordinary() {}",
        "fn after() {}",
        "\n    mod nested with (Provider) // nested request\n    fn inside() {}",
        "\nmod last with (Provider) // final request\n",
    ] {
        assert!(formatted.contains(fragment), "{fragment:?}\n{formatted}");
    }
    assert_eq!(syntax_shape(source), syntax_shape(&formatted));
    assert_eq!(crate::format_str(&formatted, &config).unwrap(), formatted);
}

#[test]
fn explicit_quote_bang_and_quote_named_records_roundtrip() {
    let config = crate::Config::default();
    for source in [
        "struct quote {\n    x: u256,\n}\n\nfn mk() -> quote {\n    quote { x: 42 }\n}\n",
        "const fn p() {\n    quote! {}\n}\n",
        "const fn p(_ x: u256) {\n    quote! { x }\n}\n",
        "const fn p() {\n    quote!(x) { x }\n}\n",
    ] {
        let formatted = crate::format_str(source, &config).expect("format source");
        let (_, errors) = parser::parse_source_file(&formatted, parser::RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{formatted}: {errors:#?}");
        assert_eq!(
            crate::format_str(&formatted, &config).expect("format again"),
            formatted
        );
    }
}

#[test]
fn quotation_declaration_identifier_holes_roundtrip_with_comments() {
    let source = r#"const fn provider() {
let declarations = quote {
    pub struct ${choose(1,2)} { pub ${field}: u256 }
    pub enum ${choice} { ${variant}, Named { ${field}: u256 } }
    pub type ${alias} = ${record}
    pub mod ${child} {
        pub fn make(_ ${param}: u256) -> super::${record} {
            super::${record} { ${field}: ${param} }
        }
    }
    pub trait ${interface} {
        type ${assoc}
        shape ${args}
        // additional members
        ${members}
        const fn ${method}(self, _ ${// displayed name
            param}: ${ty}) -> ${ret}
    }
    impl ${record} {
        fn call(self, ${param}: u256) {
            let ${choice}::${variant} = input
            invoke(${label}: ${param})
        }
    }
}
let required = quote {
    fn ${another}(self, _ ${param}: u256)
    type ${required_type}: Bound
    uses ${required_effect}
    fn with_bounds(self) where ${record}: Bound
    ${// next member
        members}
    fn on_next_line()
        -> u256
    { 1 }
}
}"#;
    let syntax = |source: &str| {
        use parser::{NodeOrToken, RecoveryMode, SyntaxKind, SyntaxNode, parse_source_file};

        let (green, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{errors:#?}\n{source}");
        SyntaxNode::new_root(green)
            .descendants_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Node(node) => Some((node.kind(), None)),
                NodeOrToken::Token(token)
                    if !matches!(
                        token.kind(),
                        SyntaxKind::WhiteSpace | SyntaxKind::Newline | SyntaxKind::Comma
                    ) =>
                {
                    Some((token.kind(), Some(token.text().trim_end().to_owned())))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let config = crate::Config::default();
    let formatted = crate::format_str(source, &config).expect("format item quotes");
    assert_eq!(syntax(source), syntax(&formatted), "{formatted}");
    assert!(
        formatted.contains("pub struct ${choose(1, 2)}"),
        "{formatted}"
    );
    assert!(formatted.contains("-> super::${record}"), "{formatted}");
    assert!(
        formatted.contains("invoke(${label}: ${param})"),
        "{formatted}"
    );
    assert_eq!(crate::format_str(&formatted, &config).unwrap(), formatted);
}

#[test]
fn list_splices_and_type_quotes_keep_their_marker_and_roundtrip() {
    use crate::ast::ToDoc;
    use parser::{RecoveryMode, SyntaxNode, ast, ast::prelude::AstNode, parse_source_file};

    let source = r#"const fn make() {
    quote type { u8, ${..ts} }
    quote {
        type S = (${..ts})
        const fn f() -> u8 { g(${..vs}) + (${..vs}).0 }
        fn h(y: u8) -> u8 { match y { ${..arms} } }
    }
}"#;
    let (green, errors) = parse_source_file(source, RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:#?}");
    let root = SyntaxNode::new_root(green);
    let config = crate::Config::default();
    let ctx = crate::RewriteContext {
        source,
        config: &config,
        alloc: pretty::RcAllocator,
    };
    let ty = root
        .descendants()
        .filter_map(ast::Type::cast)
        .find(|ty| matches!(ty.kind(), ast::TypeKind::QuoteHole(hole) if hole.is_spread()))
        .expect("spread type splice");
    let mut output = Vec::new();
    ty.to_doc(&ctx).render(100, &mut output).unwrap();
    assert_eq!(String::from_utf8(output).unwrap(), "${..ts}");

    let formatted = crate::format_str(source, &config).expect("format list splices");
    for fragment in [
        "quote type { u8, ${..ts} }",
        "(${..ts})",
        "g(${..vs})",
        "(${..vs}).0",
        "match y { ${..arms} }",
    ] {
        assert!(formatted.contains(fragment), "{formatted}");
    }
    let (_, errors) = parser::parse_source_file(&formatted, parser::RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:#?}\n{formatted}");
    assert_eq!(
        crate::format_str(&formatted, &config).expect("format again"),
        formatted
    );
}

#[test]
fn declaration_list_quotes_and_spreads_roundtrip() {
    let source = r#"const fn provider() {
        quote params {}
        quote params { _ ${name}:u8, ${..params} }
        quote fields { pub ${name}:u8, ${..fields} }
        quote variants { ${name}, Pair { x:u8, ${..fields} }, ${..variants} }
        quote {
            struct Record { ${..fields}, name:u8 }
            enum Choice { ${..variants}, Item { ${..fields} } }
            trait Tr {
                fn f(self,${..params})
                ${members}
                ${..members}
            }
            impl Record {
                ${..members}
            }
        }
    }"#;
    let config = crate::Config::default();
    let formatted = crate::format_str(source, &config).expect("format declaration list quotes");
    for text in [
        "quote params {}",
        "_ ${name}: u8",
        "pub ${name}: u8",
        "x: u8",
        "self, ${..params}",
        "${members}",
        "${..members}",
    ] {
        assert!(formatted.contains(text), "{formatted}");
    }
    for marker in [
        "${..params}",
        "${..fields}",
        "${..variants}",
        "${..members}",
    ] {
        assert_eq!(
            formatted.matches(marker).count(),
            source.matches(marker).count(),
            "{formatted}"
        );
    }
    let (_, errors) = parser::parse_source_file(&formatted, parser::RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:#?}\n{formatted}");
    assert_eq!(crate::format_str(&formatted, &config).unwrap(), formatted);
}

#[test]
fn message_variant_and_receiver_arm_quotations_roundtrip() {
    let source = r#"const fn make() {
    quote msg_variants {}
    quote recv_arms {}
    quote msg_variants {
        #[selector=1]
        ${variant}{${field}:u256,${..fields}}->u256,
        // Additional variants
        ${..variants},
        #[selector = 2]
        Last,
    }
    quote recv_arms {
        #[payable]
        CounterMsg::Inc{x}->u256 { x }
        // Additional arms
        ${..arms}
        _ { () }
    }
    quote {
        pub msg ${message} {
            #[selector=1]
            ${variant}{${field}:u256,${..fields}}->u256,
            ${..variants}
        }
        pub contract Counter {
            ${..storage}
            recv {
                CounterMsg::Inc { x } -> u256 { x }
                ${..arms}
            }
        }
    }
}"#;
    let config = crate::Config::default();
    let formatted = crate::format_str(source, &config).expect("format entry quotations");
    for fragment in [
        "quote msg_variants {}",
        "quote recv_arms {}",
        "#[selector = 1]",
        "#[selector = 2]",
        "${variant} { ${field}: u256, ${..fields} } -> u256",
        "${..variants},",
        "CounterMsg::Inc { x } -> u256",
        "pub msg ${message}",
        "${..storage}",
        "recv {",
        "#[payable]",
        "// Additional variants",
        "// Additional arms",
    ] {
        assert!(formatted.contains(fragment), "{fragment:?}\n{formatted}");
    }
    assert_eq!(formatted.matches("${..arms}").count(), 2, "{formatted}");
    let (_, errors) = parser::parse_source_file(&formatted, parser::RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:?}\n{formatted}");
    assert_eq!(
        crate::format_str(&formatted, &config).expect("format entry quotations again"),
        formatted
    );
}

#[test]
fn generated_uses_statements_and_pattern_fields_roundtrip() {
    let source = r#"const fn make() {
    quote uses {}
    quote stmts {}
    quote pat_fields {}
    quote uses{mut ${key},${..uses_list}}
    quote pat_fields{${label}:${pat},${..fields}}
    quote stmts{
        var tmp=1
        ${..steps} // statements from another quote
        tmp+=2
    }
    quote {
        fn generated() uses (${..uses_list}) {
            ${..steps}
            match x { Row { ${..fields}, .. } => 1, _ => 0 }
        }
        contract Receiver {
            recv Api {
                Read { ${..fields}, amount: ${bound.pattern()} } -> u256
                    uses (mut ${key}, ${..uses_list}) {
                    ${..steps}
                    1
                }
            }
        }
    }
}
fn ordinary() uses (mut Key) {}
"#;
    let config = crate::Config::default();
    let formatted = crate::format_str(source, &config).expect("format quotation lists");
    for text in [
        "quote uses {}",
        "quote stmts {}",
        "quote pat_fields {}",
        "quote uses { mut ${key}, ${..uses_list} }",
        "quote pat_fields { ${label}: ${pat}, ${..fields} }",
        "var tmp = 1",
        "${..steps} // statements from another quote",
        "tmp += 2",
        "Row { ${..fields}, .. }",
        "Read { ${..fields}, amount: ${bound.pattern()} }",
        "uses (mut ${key}, ${..uses_list})",
        "fn ordinary() uses (mut Key) {}",
    ] {
        assert!(formatted.contains(text), "{text:?}\n{formatted}");
    }
    for marker in ["${..uses_list}", "${..steps}", "${..fields}"] {
        assert_eq!(formatted.matches(marker).count(), 3, "{formatted}");
    }
    let (_, errors) = parser::parse_source_file(&formatted, parser::RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:?}\n{formatted}");
    assert_eq!(crate::format_str(&formatted, &config).unwrap(), formatted);
}

#[test]
fn scoped_var_pattern_quote_roundtrips() {
    let source = r#"const fn fragment() {
    quote { var ${bound.pattern()} = 1 }
    quote stmts { var ${bound.pattern()}=1 }
}"#;
    let config = crate::Config::default();
    let formatted = crate::format_str(source, &config).expect("format a scoped variable");
    assert!(formatted.contains("quote { var ${bound.pattern()} = 1 }"));
    assert!(formatted.contains("quote stmts { var ${bound.pattern()} = 1 }"));
    let (_, errors) = parser::parse_source_file(&formatted, parser::RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:?}\n{formatted}");
    assert_eq!(crate::format_str(&formatted, &config).unwrap(), formatted);
}
