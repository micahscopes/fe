#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::path::{Path, PathBuf};

use fe_parser::{RecoveryMode, parse_source_file};
use tree_sitter::Parser;

const MAX_ERRORS_PER_FILE: usize = 5;

// Files that are intentionally broken or contain fragments (not valid top-level Fe).
const EXCLUDED_FILES: &[&str] = &[
    "parse_error.fe", // cli_output: intentional parse error
];

fn new_parser() -> Parser {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_fe::LANGUAGE.into())
        .expect("failed to load Fe grammar");
    parser
}

fn collect_fe_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_fe_files_recursive(dir, &mut files);
    files.sort();
    files
}

fn collect_fe_files_recursive(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_fe_files_recursive(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "fe") {
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && EXCLUDED_FILES.contains(&name)
            {
                continue;
            }
            files.push(path);
        }
    }
}

fn collect_errors(node: tree_sitter::Node, source: &str, errors: &mut Vec<String>) {
    if errors.len() >= MAX_ERRORS_PER_FILE {
        return;
    }
    if node.is_error() {
        let start = node.start_position();
        let snippet: String = source[node.byte_range()].chars().take(40).collect();
        errors.push(format!(
            "    ERROR at {}:{}: {:?}",
            start.row + 1,
            start.column + 1,
            snippet,
        ));
    } else if node.is_missing() {
        let start = node.start_position();
        errors.push(format!(
            "    MISSING {} at {}:{}",
            node.kind(),
            start.row + 1,
            start.column + 1,
        ));
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_errors(child, source, errors);
    }
}

fn parse_errors(parser: &mut Parser, source: &str) -> Vec<String> {
    let tree = parser.parse(source, None).expect("parser returned None");
    let mut errors = Vec::new();
    collect_errors(tree.root_node(), source, &mut errors);
    errors
}

fn body_expression_kinds(parser: &mut Parser, source: &str) -> Vec<String> {
    let tree = parser.parse(source, None).expect("parser returned None");
    let mut errors = Vec::new();
    collect_errors(tree.root_node(), source, &mut errors);
    assert!(
        errors.is_empty(),
        "unexpected parse errors:\n{}",
        errors.join("\n"),
    );

    let function = tree
        .root_node()
        .named_child(0)
        .expect("source should contain a function");
    let body = function
        .child_by_field_name("body")
        .expect("function should contain a body");
    (0..body.named_child_count())
        .filter_map(|index| body.named_child(index))
        .filter(|statement| statement.kind() == "expression_statement")
        .map(|statement| {
            statement
                .named_child(0)
                .expect("expression statement should contain an expression")
                .kind()
                .to_string()
        })
        .collect()
}

struct SuiteResult {
    label: String,
    total: usize,
    failures: Vec<String>,
}

fn run_suite(label: &str, dir: &Path, parser: &mut Parser) -> SuiteResult {
    let files = collect_fe_files(dir);
    assert!(!files.is_empty(), "no .fe files found in {}", dir.display());

    let mut failures = Vec::new();

    for (i, path) in files.iter().enumerate() {
        let relative = path.strip_prefix(dir).unwrap_or(path);
        eprintln!("    [{}/{}] {}", i + 1, files.len(), relative.display());
        let source = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let tree = parser.parse(&source, None).expect("parser returned None");

        let mut errors = Vec::new();
        collect_errors(tree.root_node(), &source, &mut errors);

        if !errors.is_empty() {
            let truncated = if errors.len() >= MAX_ERRORS_PER_FILE {
                " ..."
            } else {
                ""
            };
            failures.push(format!(
                "  {}:\n{}{}",
                relative.display(),
                errors.join("\n"),
                truncated,
            ));
        }
    }

    SuiteResult {
        label: label.to_string(),
        total: files.len(),
        failures,
    }
}

fn format_report(results: &[SuiteResult]) -> String {
    let total_files: usize = results.iter().map(|r| r.total).sum();
    let total_failures: usize = results.iter().map(|r| r.failures.len()).sum();
    let total_passed = total_files - total_failures;

    let mut report = format!(
        "\ntree-sitter: {total_passed}/{total_files} passed ({:.1}%)\n",
        100.0 * total_passed as f64 / total_files as f64,
    );
    for result in results {
        if !result.failures.is_empty() {
            report.push_str(&format!(
                "\n[{}] ({}/{} failed):\n{}\n",
                result.label,
                result.failures.len(),
                result.total,
                result.failures.join("\n"),
            ));
        }
    }
    report
}

#[test]
fn tree_sitter_parse_newline_lt_continuations() {
    let mut parser = new_parser();
    let cases = [
        (
            "bare_newline_lt",
            "fn f(x: i32, y: i32) {\n    let a = x\n        < y\n}\n",
            true,
        ),
        (
            "bare_newline_lshift",
            "fn f(x: i32, y: i32) {\n    let a = x\n        << y\n}\n",
            true,
        ),
        (
            "delimited_newline_lt",
            "fn f(x: i32, y: i32) {\n    let a = (\n        x\n        < y\n    )\n}\n",
            false,
        ),
        (
            "delimited_newline_lshift",
            "fn f(x: i32, y: i32) {\n    let a = (\n        x\n        << y\n    )\n}\n",
            false,
        ),
        (
            "newline_lte",
            "fn f(x: i32, y: i32) {\n    let a = x\n        <= y\n}\n",
            false,
        ),
        (
            "newline_lshift_assign",
            "fn f(x: i32, y: i32) {\n    var a = x\n    a\n        <<= y\n}\n",
            false,
        ),
        (
            "newline_nested_qualified_path",
            "trait Foo { fn assoc() {} }\ntrait Bar { fn baz() {} }\nstruct T {}\n\nfn f(x: i32) {\n    x\n    <<T as Foo>::Assoc as Bar>::baz()\n}\n",
            false,
        ),
    ];

    for (name, source, should_error) in cases {
        let errors = parse_errors(&mut parser, source);
        if should_error {
            assert!(
                !errors.is_empty(),
                "expected parse error for {name}, but parse succeeded",
            );
        } else {
            assert!(
                errors.is_empty(),
                "unexpected parse errors for {name}:\n{}",
                errors.join("\n"),
            );
        }
    }
}

/// The compiler reads a `<<` as generic arguments when a qualified path follows,
/// in expression position as well as in type position, so the grammar has to
/// agree or editors flag valid code. A `<<` with anything else after it is still
/// a shift.
#[test]
fn tree_sitter_parse_qualified_first_generic_arg_in_expressions() {
    let mut parser = new_parser();

    const PRELUDE: &str =
        "trait Model {\n    type Point\n}\nstruct Wrapped<T> {\n    value: T,\n}\nstruct M {}\n";

    let accepted = [
        (
            "associated_function_call",
            "fn f(p: u256) -> Wrapped<<M as Model>::Point> {\n    Wrapped<<M as Model>::Point>::new(p)\n}\n",
        ),
        (
            "record_literal",
            "fn f(p: u256) -> Wrapped<<M as Model>::Point> {\n    Wrapped<<M as Model>::Point> { value: p }\n}\n",
        ),
        (
            "method_call",
            "fn f(w: Wrapped<u256>, p: u256) -> u256 {\n    w.pick<<M as Model>::Point>(p)\n}\n",
        ),
    ];

    for (name, body) in accepted {
        let source = format!("{PRELUDE}{body}");
        let errors = parse_errors(&mut parser, &source);
        assert!(
            errors.is_empty(),
            "unexpected parse errors for {name}:\n{}",
            errors.join("\n"),
        );
    }

    // `<<` followed by an operand rather than a qualified path is a shift, and a
    // qualified operand whose `>` is a comparison rather than `>::` still is.
    assert_eq!(
        body_expression_kinds(
            &mut parser,
            "fn shift(value: u256, bits: u8) -> u256 {\n    value << bits as u256 >> 1\n}\n",
        ),
        ["binary_expression"],
    );
    assert_eq!(
        body_expression_kinds(
            &mut parser,
            "fn compare(value: u8, limit: u8) -> bool {\n    value << <M as Model>::BITS > limit\n}\n",
        ),
        ["binary_expression"],
    );

    // Deciding a `<<` means looking ahead for `>::`, and the lookahead runs on to
    // the end of the enclosing block before giving up. Text inside a string or a
    // comment is not code, so a `>::` there leaves an ordinary shift alone.
    let shift_then_text = [
        (
            "string_holding_gt_colon2",
            "fn f(x: u256, y: u256) -> u256 {\n    let a = x << y\n    let s = \"a>::b\"\n    a\n}\n",
        ),
        (
            "byte_string_holding_gt_colon2",
            "fn f(x: u256, y: u256) -> u256 {\n    let a = x << y\n    let s = b\"a>::b\"\n    a\n}\n",
        ),
        (
            "line_comment_holding_gt_colon2",
            "fn f(x: u256, y: u256) -> u256 {\n    let a = x << y\n    // note a>::b\n    a\n}\n",
        ),
        (
            "block_comment_holding_gt_colon2",
            "fn f(x: u256, y: u256) -> u256 {\n    let a = x << y\n    /* note a>::b */\n    a\n}\n",
        ),
        (
            "shift_assign_then_string",
            "fn f(x: u256, y: u256) -> u256 {\n    var a = x\n    a <<= y\n    let s = \"a>::b\"\n    a\n}\n",
        ),
    ];
    for (name, source) in shift_then_text {
        let errors = parse_errors(&mut parser, source);
        assert!(
            errors.is_empty(),
            "unexpected parse errors for {name}:\n{}",
            errors.join("\n"),
        );
    }
}

#[test]
fn tree_sitter_matches_line_start_star_policy() {
    let mut parser = new_parser();

    assert_eq!(
        body_expression_kinds(
            &mut parser,
            "fn choose(value: u256, pointer: *u256) -> u256 {\n    value\n    *pointer\n}\n",
        ),
        ["identifier", "unary_expression"],
    );
    assert_eq!(
        body_expression_kinds(
            &mut parser,
            "fn multiply(value: u256, rhs: u256) -> u256 {\n    value *\n        rhs\n}\n",
        ),
        ["binary_expression"],
    );
    assert_eq!(
        body_expression_kinds(
            &mut parser,
            "fn update(mut value: u256, rhs: u256) {\n    value\n        *= rhs\n}\n",
        ),
        ["augmented_assignment_expression"],
    );
    assert_eq!(
        body_expression_kinds(
            &mut parser,
            "fn power(value: u256, rhs: u256) -> u256 {\n    value\n        ** rhs\n}\n",
        ),
        ["binary_expression"],
    );
}

#[test]
fn tree_sitter_parse_condition_or_chains() {
    let mut parser = new_parser();
    let cases = [
        (
            "chained_or",
            "fn f(a: bool, b: bool, c: bool) {\n    if a || b || c {}\n}\n",
            false,
        ),
        (
            "let_then_or",
            "fn f(opt: Option<bool>, ready: bool) {\n    if let Some(value) = opt || ready {}\n}\n",
            true,
        ),
        (
            "or_then_let",
            "fn f(opt: Option<bool>, ready: bool) {\n    if ready || let Some(value) = opt {}\n}\n",
            true,
        ),
    ];

    for (name, source, should_error) in cases {
        let errors = parse_errors(&mut parser, source);
        assert_eq!(
            !errors.is_empty(),
            should_error,
            "unexpected parse result for {name}: {}",
            errors.join("\n"),
        );
    }
}

/// Strict test: these suites must parse with zero errors.
/// Covers syntax_node fixtures, formatter fixtures, and the core/std ingots.
#[test]
fn tree_sitter_parse_strict() {
    let mut parser = new_parser();
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));

    let suites: &[(&str, PathBuf)] = &[
        ("items", manifest.join("test_files/syntax_node/items")),
        ("structs", manifest.join("test_files/syntax_node/structs")),
        ("stmts", manifest.join("test_files/syntax_node/stmts")),
        ("exprs", manifest.join("test_files/syntax_node/exprs")),
        // pats/ excluded: standalone patterns aren't valid top-level Fe.
        ("fmt", manifest.join("../fmt/tests/fixtures")),
        ("core", manifest.join("../../ingots/core/src")),
        ("std", manifest.join("../../ingots/std/src")),
    ];

    let mut results = Vec::new();
    for (label, dir) in suites {
        results.push(run_suite(label, dir, &mut parser));
    }

    let total_failures: usize = results.iter().map(|r| r.failures.len()).sum();
    if total_failures > 0 {
        panic!("{}", format_report(&results));
    }
}

/// Broader coverage test: parses all Fe fixtures across the repo.
/// Tracks progress and prevents regressions — the grammar must parse at
/// least MINIMUM_PASS_RATE percent of files. As the grammar improves,
/// ratchet this number up.
#[test]
fn tree_sitter_parse_coverage() {
    const MINIMUM_PASS_RATE: f64 = 83.0;

    let mut parser = new_parser();
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));

    let suites: &[(&str, PathBuf)] = &[
        // fe crate integration tests
        ("fe_test", manifest.join("../fe/tests/fixtures/fe_test")),
        (
            "fe_test_runner",
            manifest.join("../fe/tests/fixtures/fe_test_runner"),
        ),
        (
            "cli_output",
            manifest.join("../fe/tests/fixtures/cli_output"),
        ),
        // uitest fixtures (excluding parser/ which has intentional errors)
        (
            "uitest_names",
            manifest.join("../uitest/fixtures/name_resolution"),
        ),
        ("uitest_ty", manifest.join("../uitest/fixtures/ty")),
        ("uitest_tyck", manifest.join("../uitest/fixtures/ty_check")),
    ];

    let mut results = Vec::new();
    for (label, dir) in suites {
        if dir.exists() {
            results.push(run_suite(label, dir, &mut parser));
        } else {
            eprintln!("  skipping {label}: {} not found", dir.display());
        }
    }

    let total_files: usize = results.iter().map(|r| r.total).sum();
    let total_failures: usize = results.iter().map(|r| r.failures.len()).sum();
    let total_passed = total_files - total_failures;
    let pass_rate = 100.0 * total_passed as f64 / total_files as f64;

    let report = format_report(&results);
    eprintln!("{report}");

    assert!(
        pass_rate >= MINIMUM_PASS_RATE,
        "tree-sitter coverage regressed: {pass_rate:.1}% < {MINIMUM_PASS_RATE}%\n{report}",
    );
}

#[test]
fn tree_sitter_matches_string_escape_policy() {
    let mut parser = new_parser();
    for (literal, valid) in [
        (r#""\"\\\n\r\t""#, true),
        (r#""\\n""#, true),
        (r#""tail\\""#, true),
        (r#""'é🦀""#, true),
        ("\"first\nsecond\"", true),
        (r#""""#, true),
        (r#""\'""#, false),
        (r#""\0""#, false),
        (r#""\x41""#, false),
        (r#""\u{41}""#, false),
        (r#""\q""#, false),
        (r#""\é""#, false),
    ] {
        let source = format!("fn literal() {{ let text = {literal} }}");
        let (_, errors) = parse_source_file(&source, RecoveryMode::Recover);
        assert_eq!(errors.is_empty(), valid, "{source}: {errors:?}");
        let errors = parse_errors(&mut parser, &source);
        assert_eq!(errors.is_empty(), valid, "{source}: {errors:?}");
    }
}

#[test]
fn tree_sitter_matches_byte_string_policy() {
    let mut parser = new_parser();
    for (literal, valid) in [
        (r#"b"""#, true),
        (r#"b"\"\\\n\r\t\0\'\x00\x7f\xff\xaB""#, true),
        (r#"b"\\n""#, true),
        (r#"b"tail\\""#, true),
        ("b\"first\nsecond\"", true),
        ("b\"é\"", false),
        ("b\"a🦀b\"", false),
        (r#"b"\u{41}""#, false),
        (r#"b"\q""#, false),
        (r#"b"\x4""#, false),
        (r#"b"\xg0""#, false),
        (r#"b"\é""#, false),
        ("b\"a\\\nb\"", false),
    ] {
        let source = format!("fn literal() {{ let bytes = {literal} }}");
        let (_, errors) = parse_source_file(&source, RecoveryMode::Recover);
        assert_eq!(errors.is_empty(), valid, "{source}: {errors:?}");
        let errors = parse_errors(&mut parser, &source);
        assert_eq!(errors.is_empty(), valid, "{source}: {errors:?}");
    }

    let pattern_source = "fn f(_ x: [u8; 3]) -> u8 {\n    match x {\n        b\"abc\" => 1\n        _ => 2\n    }\n}\n";
    let (_, parser_errs) = parse_source_file(pattern_source, RecoveryMode::Recover);
    assert!(
        !parser_errs.is_empty(),
        "parser should reject byte string pattern"
    );
    let ts_errs = parse_errors(&mut parser, pattern_source);
    assert!(
        !ts_errs.is_empty(),
        "tree-sitter should reject byte string pattern"
    );
}

/// An item with a `where` clause as a parser reads it: its kind, whether a
/// function has a body, and the kind of each of its `where` predicates, in
/// order.
#[derive(Debug, PartialEq, Eq)]
struct ItemShape {
    kind: &'static str,
    /// Whether the item has a body, for functions only.
    body: Option<bool>,
    predicates: Vec<&'static str>,
}

fn parser_item_shapes(source: &str) -> Vec<ItemShape> {
    use fe_parser::{SyntaxKind, SyntaxNode};
    let (green, _) = parse_source_file(source, RecoveryMode::NoRecover);
    SyntaxNode::new_root(green)
        .descendants()
        .filter_map(|item| {
            let kind = match item.kind() {
                SyntaxKind::Func => "function",
                SyntaxKind::Struct => "struct",
                SyntaxKind::Enum => "enum",
                SyntaxKind::Impl => "impl",
                SyntaxKind::ImplTrait => "impl trait",
                SyntaxKind::Trait => "trait",
                _ => return None,
            };
            // A function's `where` clause is part of its signature.
            let clauses = item
                .children()
                .flat_map(|child| {
                    if child.kind() == SyntaxKind::FuncSignature {
                        child.children().collect()
                    } else {
                        vec![child]
                    }
                })
                .filter(|child| child.kind() == SyntaxKind::WhereClause);
            Some(ItemShape {
                kind,
                body: (kind == "function").then(|| {
                    item.children()
                        .any(|child| child.kind() == SyntaxKind::BlockExpr)
                }),
                predicates: clauses
                    .flat_map(|clause| clause.children())
                    .filter_map(|predicate| match predicate.kind() {
                        SyntaxKind::WherePredicate => Some("type bound"),
                        SyntaxKind::WhereConstPredicate => Some("condition"),
                        _ => None,
                    })
                    .collect(),
            })
        })
        .collect()
}

fn tree_sitter_item_shapes(parser: &mut Parser, source: &str) -> Vec<ItemShape> {
    fn walk(node: tree_sitter::Node, shapes: &mut Vec<ItemShape>) {
        let kind = match node.kind() {
            "function_definition" => Some("function"),
            "struct_definition" => Some("struct"),
            "enum_definition" => Some("enum"),
            "impl_block" => Some("impl"),
            "impl_trait" => Some("impl trait"),
            "trait_definition" => Some("trait"),
            _ => None,
        };
        if let Some(kind) = kind {
            let mut cursor = node.walk();
            let predicates = node
                .named_children(&mut cursor)
                .filter(|child| child.kind() == "where_clause")
                .flat_map(|clause| {
                    let mut cursor = clause.walk();
                    clause
                        .named_children(&mut cursor)
                        .filter_map(|predicate| match predicate.kind() {
                            "where_predicate" => Some("type bound"),
                            "where_const_predicate" => Some("condition"),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            shapes.push(ItemShape {
                kind,
                body: (kind == "function").then(|| node.child_by_field_name("body").is_some()),
                predicates,
            });
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            walk(child, shapes);
        }
    }
    let tree = parser.parse(source, None).expect("parser returned None");
    let mut shapes = Vec::new();
    walk(tree.root_node(), &mut shapes);
    shapes
}

/// Files in the agreement corpus that the tree-sitter grammar cannot read for
/// reasons unrelated to `where` clauses, as on master: a block in a generic
/// parameter's default, and generic arguments on a pattern or record path.
const TREE_SITTER_UNREADABLE: &[&str] = &[
    "anonymous_constants_report_requirements_once_at_their_position/positions.fe",
    "type_parameter_defaults_check_every_written_constant/dropped_by_an_alias.fe",
    "types_written_before_a_path_separator_are_checked/expression_paths.fe",
    "written_types_report_their_conditions_once/const_parameter_defaults.fe",
];

/// The tree-sitter grammar and the compiler's parser read the `where` clause
/// of each function, struct, enum, impl and trait the same way, and each
/// function's body: which block is the body and which is a braced
/// condition, and where one predicate ends and the next starts.
#[test]
fn tree_sitter_agrees_on_where_clauses_and_function_bodies() {
    let mut parser = new_parser();
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let const_where_fixtures = manifest.join("../uitest/fixtures/ty_check/const_where");
    let malformed_condition =
        const_where_fixtures.join("unparsable_condition_reports_only_the_parse_error.fe");
    let mut checked_malformed_condition = false;
    let dirs = [
        manifest.join("test_files/syntax_node/items"),
        manifest.join("../fmt/tests/fixtures"),
        const_where_fixtures,
        manifest.join("../../ingots/core/src"),
        manifest.join("../../ingots/std/src"),
    ];
    let mut disagreements = Vec::new();
    // The item kinds seen with at least one predicate, so that no kind
    // agrees only because neither parser found its `where` clause.
    let mut compared = std::collections::BTreeSet::new();
    for dir in &dirs {
        for path in collect_fe_files(dir) {
            if TREE_SITTER_UNREADABLE
                .iter()
                .any(|unreadable| path.ends_with(unreadable))
            {
                continue;
            }
            let source = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
                .replace("\r\n", "\n");
            if path == malformed_condition {
                let (_, native_errors) = parse_source_file(&source, RecoveryMode::NoRecover);
                let tree_sitter_errors = parse_errors(&mut parser, &source);
                assert!(!native_errors.is_empty(), "native parser accepted {source}");
                assert!(
                    !tree_sitter_errors.is_empty(),
                    "tree-sitter accepted {source}"
                );
                checked_malformed_condition = true;
                continue;
            }
            let expected = parser_item_shapes(&source);
            let found = tree_sitter_item_shapes(&mut parser, &source);
            compared.extend(
                expected
                    .iter()
                    .filter(|shape| !shape.predicates.is_empty())
                    .map(|shape| shape.kind),
            );
            if expected != found {
                disagreements.push(format!(
                    "{}:\n  parser:      {expected:?}\n  tree-sitter: {found:?}",
                    path.display()
                ));
            }
        }
    }
    assert!(
        checked_malformed_condition,
        "missing malformed condition fixture"
    );
    assert!(disagreements.is_empty(), "{}", disagreements.join("\n"));
    assert_eq!(
        compared.into_iter().collect::<Vec<_>>(),
        ["enum", "function", "impl", "impl trait", "struct", "trait"],
    );
}

#[test]
fn recursive_type_functions_parse_alike_in_both_frontends() {
    let mut parser = new_parser();
    for source in [
        "recursive type fn Choose<const N: usize>() -> (*) { match N { 0 => u256\n _ => bool } }",
        "pub recursive type fn Fixed<const N: usize>() -> * { match N { 0 => u256, _ => Fixed<{N - 1}> } }",
        "recursive type fn Nest<T, const N: usize>() -> (*) where T: Marker {\n    match N {\n        0 => T\n        _ => (Nest<T, {N - 1}>, bool)\n    }\n}",
        "recursive type fn Lift<F: * -> *, const N: usize>() -> * -> * { match N { 0 => F, _ => Lift<F, {N / 2}> } }",
        "fn recursive(recursive: u8) -> u8 {\n    recursive\n}",
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::Recover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let errors = parse_errors(&mut parser, source);
        assert!(errors.is_empty(), "{source}: {errors:?}");
    }
    for source in [
        "type fn Identity<T>() -> (*) { T }",
        "recursive type fn Bad<const N: usize>() -> (*) { match N { true => u256 } }",
        "recursive type fn Identity<T>() -> (*) { T }",
        "recursive type fn NoKind<const N: usize>() { match N { _ => u256 } }",
        "recursive type fn Params<const N: usize>(x: u8) -> (*) { match N { _ => u256 } }",
        "recursive fn Missing<const N: usize>() -> (*) { match N { _ => u256 } }",
        "recursive type fn Missing<const N: usize>() -> (*) { match N { 0 => u256",
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::Recover);
        assert!(!errors.is_empty(), "native parser accepted {source}");
        assert!(
            !parse_errors(&mut parser, source).is_empty(),
            "tree-sitter accepted {source}"
        );
    }
}

#[test]
fn tree_sitter_agrees_on_bounded_native_derive_surface() {
    let mut parser = new_parser();
    for source in [
        include_str!("../../../ingots/core/src/derive.fe"),
        "impl Score for Pair with (Fields)\nimpl Score for Pair with (mod_::Provider)\n",
        "impl Score for Pair with (Provider<u256>)\n",
        "trait Constraint {}\ntrait Holder<T: Constraint> {}\n",
        "impl Score for Pair where true { fn score() -> usize { 7 } }\n",
    ] {
        let (_, compiler_errors) = parse_source_file(source, RecoveryMode::Recover);
        assert!(compiler_errors.is_empty(), "{compiler_errors:?}\n{source}");
        assert!(parse_errors(&mut parser, source).is_empty(), "{source}");
    }
    for source in [
        "impl Score for Pair with ()\n",
        "impl Score for Pair with (Provider) where true {}\n",
    ] {
        let (_, compiler_errors) = parse_source_file(source, RecoveryMode::Recover);
        assert!(!compiler_errors.is_empty(), "{source}");
        assert!(!parse_errors(&mut parser, source).is_empty(), "{source}");
    }
}

#[test]
fn tree_sitter_agrees_on_basic_quotation_and_contextual_quote_names() {
    use fe_parser::{SyntaxKind, SyntaxNode};
    let mut parser = new_parser();
    for (source, expected_quotes) in [
        (
            "const fn make() { let n = 2\n quote { const fn count() -> usize { ${n} } } }",
            1,
        ),
        ("const fn make() { quote   { fn f() {} } }", 1),
        ("fn ordinary() { let quote = 41\n quote + 1 }", 0),
        ("fn ordinary() { quote(1, 2) }", 0),
        ("fn ordinary() { let quote = 8\n quote / { 2 } }", 0),
        ("fn ordinary() { quote(1) / { 2 } }", 0),
        ("fn ordinary() { quote\n {} }", 0),
    ] {
        let (green, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let count = SyntaxNode::new_root(green)
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::QuoteExpr)
            .count();
        assert_eq!(count, expected_quotes, "{source}");
        let errors = parse_errors(&mut parser, source);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let tree = parser.parse(source, None).unwrap();
        let mut pending = vec![tree.root_node()];
        let mut count = 0;
        while let Some(node) = pending.pop() {
            count += usize::from(node.kind() == "quote_expression");
            if node.kind() == "quote" {
                assert_eq!(
                    node.utf8_text(source.as_bytes()).unwrap(),
                    "quote",
                    "{source}"
                );
            }
            let mut cursor = node.walk();
            pending.extend(node.children(&mut cursor));
        }
        assert_eq!(count, expected_quotes, "{source}");
    }
}

#[test]
fn tree_sitter_agrees_on_composed_quotation_and_enum_reflection_examples() {
    let mut parser = new_parser();
    for source in [
        include_str!("../test_files/quotation/generic_struct_within_with_field_type_splice.fe"),
        "const fn make() { quote(other) { impl ${record} { fn test(self) { ${body} } } } }",
        "const fn make() { quote { fn f() -> Wrapper<$ {ty}> { make() } } }",
        "const fn make() { quote { fn f() -> Wrapper<$\n{ty}> { make() } } }",
        "const fn make() { quote { fn f() -> Wrapper<$// comment\n{ty}> { make() } } }",
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{errors:?}\n{source}");
        let errors = parse_errors(&mut parser, source);
        assert!(errors.is_empty(), "{errors:?}\n{source}");
        let tree = parser.parse(source, None).unwrap();
        let mut pending = vec![tree.root_node()];
        while let Some(node) = pending.pop() {
            if matches!(node.kind(), "quote" | "<") {
                assert_eq!(
                    node.utf8_text(source.as_bytes()).unwrap(),
                    node.kind(),
                    "{source}"
                );
            }
            let mut cursor = node.walk();
            pending.extend(node.children(&mut cursor));
        }
    }
}

#[test]
fn tree_sitter_highlight_query_accepts_pattern_paths() {
    tree_sitter::Query::new(
        &tree_sitter_fe::LANGUAGE.into(),
        include_str!("../../tree-sitter-fe/queries/highlights.scm"),
    )
    .expect("highlight query must match the generated editor node structure");
}

#[test]
fn tree_sitter_agrees_on_pattern_only_quotation_bodies() {
    let mut parser = new_parser();
    for pattern in ["_", "mut x", "mut? x", "ref x", "var x", ".."] {
        let source = format!("const fn make() {{ let p = quote {{ {pattern} }} }}");
        let (_, errors) = parse_source_file(&source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let errors = parse_errors(&mut parser, &source);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let tree = parser.parse(&source, None).unwrap();
        if matches!(pattern, "_" | "..") {
            assert!(
                tree.root_node().to_sexp().contains("quote_pattern"),
                "{source}: {}",
                tree.root_node().to_sexp()
            );
        }
    }
    let source = "const fn make() { let p = quote { _ => 7 } }";
    let (_, errors) = parse_source_file(source, RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(parse_errors(&mut parser, source).is_empty());
    let tree = parser.parse(source, None).unwrap();
    assert!(tree.root_node().to_sexp().contains("match_arm_list"));
}

#[test]
fn tree_sitter_agrees_on_compound_pattern_quotation_bodies() {
    use fe_parser::{SyntaxKind, SyntaxNode};
    let mut parser = new_parser();
    // A body is a pattern in both parsers when it holds a wildcard, a rest
    // pattern or a nested `var` binding, and a block when it also reads as an
    // expression.
    for (body, is_pattern) in [
        ("(_, mut y)", true),
        ("Pair { value: mut a, .. }", true),
        ("core::option::Option::Some((_, v))", true),
        ("(.., x)", true),
        ("(var a, b)", true),
        ("Some(_) | None", true),
        ("Pair { ${f}: w, .. }", true),
        ("Some(v)", false),
        ("(a, b)", false),
        ("true | false", false),
        ("|_| 1", false),
        ("0..n", false),
        ("match x { _ => 1 }", false),
        ("var x = 1\n x", false),
        ("decode_field<Sol, ${ty}, _, _>(mut d, input)", false),
        ("pick<u256, _>(7, false)", false),
    ] {
        let source = format!("const fn make() {{ let p = quote {{ {body} }} }}");
        let (green, errors) = parse_source_file(&source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let parser_pattern = SyntaxNode::new_root(green)
            .descendants()
            .any(|node| node.kind() == SyntaxKind::QuotePat);
        let errors = parse_errors(&mut parser, &source);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let tree = parser.parse(&source, None).unwrap();
        let sexp = tree.root_node().to_sexp();
        let tree_pattern = sexp.contains("quote_pattern");
        assert_eq!(
            (parser_pattern, tree_pattern),
            (is_pattern, is_pattern),
            "{source}: {sexp}"
        );
    }
}

#[test]
fn tree_sitter_agrees_on_reflected_declaration_names_and_trait_member_splices() {
    let mut parser = new_parser();
    for source in [
        "const fn make() { quote { fn ${name}() -> u256 { 7 } } }",
        "const fn make() { quote { const ${name}: u256 = 3\n impl Pair { const ${name}: u256 = 9 } } }",
        "const fn make() { quote { fn generated() { trait Local { ${declaration} }\n impl Local for Pair { ${definition} } } } }",
        "const fn make() { quote { fn generated() { trait Local { const ${name}: u256 }\n impl Local for Pair { const ${name}: u256 = 5 } } } }",
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let errors = parse_errors(&mut parser, source);
        assert!(errors.is_empty(), "{source}: {errors:?}");
    }
}

#[test]
fn tree_sitter_agrees_on_module_provider_headers() {
    use fe_parser::{SyntaxNode, ast, ast::prelude::AstNode};

    let mut parser = new_parser();
    for (source, expected) in [
        ("mod numbers with (Arithmetic)", Some("Arithmetic")),
        (
            "pub mod numbers with (\n // provider\n ingot::providers::Scaled<10>\n)\nfn after() {}",
            Some("ingot::providers::Scaled<10>"),
        ),
        (
            "mod numbers with (Family<u8>::Provider)",
            Some("Family<u8>::Provider"),
        ),
        (
            "mod numbers with (<Record as Family>::Provider)",
            Some("<Record as Family>::Provider"),
        ),
        ("mod with with (with)", Some("with")),
        ("mod with { fn ordinary() {} }", None),
        (
            "mod outer { mod numbers with (Arithmetic) }",
            Some("Arithmetic"),
        ),
    ] {
        let (green, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let module = SyntaxNode::new_root(green)
            .descendants()
            .filter_map(ast::Mod::cast)
            .last()
            .unwrap();
        let provider = module
            .generate_provider()
            .map(|path| path.syntax().text().to_string());
        assert_eq!(provider.as_deref().map(str::trim), expected, "{source}");
        assert_eq!(module.items().is_none(), expected.is_some(), "{source}");

        let tree = parser.parse(source, None).unwrap();
        let root = tree.root_node();
        assert!(!root.has_error(), "{source}: {}", root.to_sexp());
        let mut cursor = root.walk();
        let mut module_node = root
            .named_children(&mut cursor)
            .find(|node| node.kind() == "mod_definition")
            .unwrap();
        if source.starts_with("mod outer") {
            let mut cursor = module_node.walk();
            module_node = module_node
                .named_children(&mut cursor)
                .find(|node| node.kind() == "mod_definition")
                .unwrap();
        }
        let provider = module_node
            .child_by_field_name("generate_provider")
            .map(|node| &source[node.byte_range()]);
        assert_eq!(provider, expected, "{source}");
        assert_eq!(
            module_node
                .children(&mut module_node.walk())
                .any(|node| node.kind() == "{"),
            expected.is_none(),
            "{source}"
        );
    }

    for source in [
        "mod numbers with Arithmetic",
        "mod numbers with ()",
        "mod numbers with (Arithmetic",
        "mod numbers with (Arithmetic, Other)",
        "mod numbers with (Arithmetic);",
        "mod numbers with (Arithmetic) {}",
        "mod numbers with (Arithmetic)\n{}",
        "mod numbers with (Arithmetic) where T: Ord",
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(!errors.is_empty(), "compiler accepted {source:?}");
        assert!(
            !parse_errors(&mut parser, source).is_empty(),
            "editor accepted {source:?}"
        );
    }
}

#[test]
fn tree_sitter_agrees_on_trait_provider_headers() {
    let mut parser = new_parser();
    for valid in [
        "impl Score for Packet with (InspectAbi)",
        "impl<T> Score for Box2<T> with (pkg::Within<T>) where T: Ord",
        "impl Score for Packet with (InspectAbi)\nimpl Other for Packet {}\nfn run() { for x in xs {} }",
    ] {
        let (_, errors) = parse_source_file(valid, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{valid}: {errors:?}");
        let ts_errors = parse_errors(&mut parser, valid);
        assert!(ts_errors.is_empty(), "{valid}: {ts_errors:?}");
        let tree = parser.parse(valid, None).unwrap();
        assert_eq!(
            tree_sitter_item_shapes(&mut parser, valid),
            parser_item_shapes(valid),
            "{valid}: {}",
            tree.root_node().to_sexp()
        );
    }

    for invalid in [
        "impl Packet with (InspectAbi)",
        "impl Packet with",
        "impl Packet with InspectAbi",
        "impl Packet with (InspectAbi",
        "impl Packet with (InspectAbi, Other)",
        "impl Packet with (InspectAbi) {}",
        "impl Packet with (InspectAbi) where T: Ord {}",
        "impl Score for Packet with (InspectAbi) {}",
        "impl Score for Packet with (InspectAbi) where T: Ord {}",
        "pub impl Packet with (InspectAbi)",
        "unsafe impl Packet with (InspectAbi)",
    ] {
        let (_, errors) = parse_source_file(invalid, RecoveryMode::NoRecover);
        assert!(
            !errors.is_empty(),
            "expected Rust parser error on {invalid:?}"
        );
        let ts_errors = parse_errors(&mut parser, invalid);
        assert!(
            !ts_errors.is_empty(),
            "expected tree-sitter error on {invalid:?}"
        );
    }
}

/// A provider header ends where its line ends. The compiler's parser refuses
/// a `;` after it, as after any item, and the editor grammar refuses it too.
#[test]
fn tree_sitter_and_the_parser_refuse_a_semicolon_after_a_provider_header() {
    let mut parser = new_parser();
    for invalid in [
        "impl Score for Packet with (InspectAbi);",
        "impl Score for Packet with (InspectAbi);\nfn run() {}",
    ] {
        let (_, errors) = parse_source_file(invalid, RecoveryMode::NoRecover);
        assert!(
            !errors.is_empty(),
            "expected Rust parser error on {invalid:?}"
        );
        let ts_errors = parse_errors(&mut parser, invalid);
        assert!(
            !ts_errors.is_empty(),
            "expected tree-sitter error on {invalid:?}"
        );
    }
}

#[test]
fn tree_sitter_agrees_on_a_quoted_const_predicate_that_starts_with_a_splice() {
    let mut parser = new_parser();
    for body in [
        "where ${n} > 0",
        "where ${n} > 0, ${t}: Copy",
        "where ${w}",
        "where ${t}: Copy",
    ] {
        let source = format!("const fn pred() {{ quote {{ {body} }} }}");
        let (_, errors) = parse_source_file(&source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let errors = parse_errors(&mut parser, &source);
        assert!(errors.is_empty(), "{source}: {errors:?}");
    }
}

#[test]
fn tree_sitter_parses_an_associated_shape_in_a_quotation() {
    let mut parser = new_parser();
    let source = "const fn members() -> u256 {\n    let code = quote {\n        shape Step = (own usize, D::Step)\n        fn at(self) -> u256 { 0 }\n    }\n    0\n}\n";
    assert_eq!(parse_errors(&mut parser, source), Vec::<String>::new());
}

#[test]
fn tree_sitter_agrees_on_quote_named_records_and_explicit_quote_bang() {
    let mut parser = new_parser();
    for source in [
        "struct quote { x: u256 }\nfn mk() -> quote { quote { x: 42 } }\n",
        "struct quote {}\nfn mk() -> quote { quote {} }\n",
        "struct quote { x: u256 }\nfn mk(_ x: u256) -> quote { quote { x } }\n",
        "struct quote { x: u256, y: u256 }\nfn mk(_ x: u256) -> quote { quote { x, y: 1 } }\n",
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        assert_eq!(
            parse_errors(&mut parser, source),
            Vec::<String>::new(),
            "{source}"
        );
        let sexp = parser.parse(source, None).unwrap().root_node().to_sexp();
        assert!(sexp.contains("record_expression"), "{source}: {sexp}");
        assert!(!sexp.contains("quote_expression"), "{source}: {sexp}");
    }
    for source in [
        "const fn p() { quote! {} }\n",
        "const fn p(_ x: u256) { quote! { x } }\n",
        "const fn p() { quote!(x) { x } }\n",
        "const fn p(_ x: u256) { quote() { x } }\n",
        "const fn p() { quote { Foo::bar } }\n",
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        assert_eq!(
            parse_errors(&mut parser, source),
            Vec::<String>::new(),
            "{source}"
        );
        let sexp = parser.parse(source, None).unwrap().root_node().to_sexp();
        assert!(sexp.contains("quote_expression"), "{source}: {sexp}");
    }
}

#[test]
fn tree_sitter_keeps_splices_inside_quotation_bodies() {
    let mut parser = new_parser();
    for invalid in [
        "fn f() { let x = ${value} }",
        "fn f(_ value: ${ty}) {}",
        "fn f(_ x: u256) { let ${bound} = x }",
        "struct S {}\nimpl S { ${member} }",
        "const fn f() {\n let _q = quote { ${value} + 1 }\n let _x = ${value}\n}",
    ] {
        let (_, errors) = parse_source_file(invalid, RecoveryMode::NoRecover);
        assert!(!errors.is_empty(), "{invalid}");
        assert!(!parse_errors(&mut parser, invalid).is_empty(), "{invalid}");
    }

    for valid in [
        "const fn f() { quote { ${value} + 1 } }",
        "const fn f() { quote { type Value = ${ty} } }",
        "const fn f() { quote { (mut x, ${value}) } }",
        "const fn f() { quote { ${members} } }",
        "const fn f() { quote(quote { ${value} + 1 }) }",
        "struct quote { x: u256 }\nfn f(_ n: u256) -> quote { quote { x: n } }",
    ] {
        let (_, errors) = parse_source_file(valid, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{valid}: {errors:?}");
        let errors = parse_errors(&mut parser, valid);
        assert!(errors.is_empty(), "{valid}: {errors:?}");
    }

    let nested = "const fn f() { quote { quote { ${inner} + 1 } + ${outer} } }";
    let sexp = parser.parse(nested, None).unwrap().root_node().to_sexp();
    assert!(!sexp.contains("ERROR"), "{sexp}");
    assert_eq!(sexp.matches("quote_splice").count(), 2, "{sexp}");

    let recovering = r#"
const fn example() {
    let value: u256 = 7
    let _a = quote {
        let _broken = @
        ${value} + 1
    }
    let _escaped = ${value}
    let _b = quote { ${value} + 2 }
}
fn recovered() -> u256 { 7 }
"#;
    let tree = parser.parse(recovering, None).unwrap();
    let root = tree.root_node();
    let sexp = root.to_sexp();
    assert!(root.has_error(), "{sexp}");
    assert_eq!(sexp.matches("quote_expression").count(), 2, "{sexp}");
    assert_eq!(sexp.matches("quote_splice").count(), 1, "{sexp}");
}

#[test]
fn tree_sitter_agrees_on_quoted_declarations_and_identifier_holes() {
    let source = r#"const fn provider() {
    let declarations = quote {
        pub struct ${record} { pub ${field}: u256 }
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
            ${members}
            const fn ${method}(self, _ ${param}: ${ty}) -> ${ret}
        }
        impl ${record} {
            fn call(self, ${param}: u256) {
                let ${choice}::${variant} = input
                match input { ${choice}::${variant} => () }
                invoke(${label}: ${param})
            }
        }
        use m::n
        extern { fn external() }
    }
    let required = quote {
        fn ${another}(self, _ ${param}: u256)
        type ${required_type}: Bound
        uses ${required_effect}
        fn with_bounds(self) where ${record}: Bound
        ${members}
        fn on_next_line()
            -> u256
        { 1 }
    }
}"#;

    let (_, errors) = parse_source_file(source, RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:?}");
    let mut parser = new_parser();
    let errors = parse_errors(&mut parser, source);
    assert!(errors.is_empty(), "{errors:#?}");
    let tree = parser.parse(source, None).unwrap();
    let sexp = tree.root_node().to_sexp();
    assert_eq!(
        sexp.matches("quote_splice").count(),
        source.matches("${").count(),
        "{sexp}"
    );
    for shape in [
        " (quote_members ",
        "name: (quote_splice",
        "(path_segment (quote_splice",
        "label: (quote_splice",
    ] {
        assert!(sexp.contains(shape), "{shape}\n{sexp}");
    }

    for invalid in [
        "fn authored()",
        "struct ${name} {}",
        "fn authored(_ ${name}: u256) {}",
        "fn authored() -> super::${name} {}",
        "fn provider() { quote { mod nested { fn no_body() } } }",
        "fn provider() { quote { let n = 1\n fn no_body() } }",
    ] {
        let (_, errors) = parse_source_file(invalid, RecoveryMode::NoRecover);
        assert!(!errors.is_empty(), "{invalid}");
        assert!(!parse_errors(&mut parser, invalid).is_empty(), "{invalid}");
    }
}

#[test]
fn tree_sitter_agrees_on_list_splices_and_type_quotations() {
    use fe_parser::{SyntaxKind, SyntaxNode};
    let mut parser = new_parser();
    for (source, quotes, spreads) in [
        ("const fn m() { quote type { u8, ${..ts} } }", 1, 1),
        ("const fn m() { quote type { } }", 1, 0),
        ("const fn m() { quote type { ${t} } }", 1, 0),
        ("const fn m() { quote { type S = (u8, ${..ts}) } }", 1, 1),
        ("const fn m() { quote { type S = Pair<${..ts}> } }", 1, 1),
        (
            "const fn m() { quote { const fn f() { (${..vs}) } } }",
            1,
            1,
        ),
        (
            "const fn m() { quote { const fn f() { g(1, ${..vs}) } } }",
            1,
            1,
        ),
        (
            "const fn m() { quote { fn f(y: u8) -> u8 { match y { ${..arms} } } } }",
            1,
            1,
        ),
        ("const fn m() { quote { fn f() {}\n ${..items} } }", 1, 1),
        ("const fn m() { quote { where ${..preds} } }", 1, 1),
        ("fn ordinary() { let quote = 1\n quote }", 0, 0),
    ] {
        let (green, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let root = SyntaxNode::new_root(green);
        let compiler_quotes = root
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::QuoteExpr)
            .count();
        let compiler_spreads = root
            .descendants_with_tokens()
            .filter(|element| element.kind() == SyntaxKind::Dot2)
            .count();
        assert_eq!(
            (compiler_quotes, compiler_spreads),
            (quotes, spreads),
            "{source}"
        );

        let errors = parse_errors(&mut parser, source);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let tree = parser.parse(source, None).unwrap();
        let mut pending = vec![tree.root_node()];
        let (mut found_quotes, mut found_spreads) = (0, 0);
        while let Some(node) = pending.pop() {
            found_quotes += usize::from(node.kind() == "quote_expression");
            found_spreads += usize::from(
                node.kind() == "quote_splice" && node.child_by_field_name("spread").is_some(),
            );
            let mut cursor = node.walk();
            pending.extend(node.children(&mut cursor));
        }
        assert_eq!((found_quotes, found_spreads), (quotes, spreads), "{source}");
    }
}

#[test]
fn quotation_and_recursive_type_function_parse_alike_in_both_frontends() {
    let mut parser = new_parser();
    for source in [
        "fn quote(recursive: u8) -> u8 {\n    recursive\n}",
        "pub recursive type fn Fixed<const N: usize>() -> (*) { match N { 0 => u256, _ => Fixed<{N - 1}> } }",
        "const fn splice_named_recursive() {\n    let recursive: u256 = 1\n    let _q = quote { ${recursive} + 1 }\n}",
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::Recover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let errors = parse_errors(&mut parser, source);
        assert!(errors.is_empty(), "{source}: {errors:?}");
    }
    // A type function is not a quotable item. The native parser refuses it.
    // KNOWN DIFFERENCE: the tree-sitter grammar accepts it today; the two
    // frontends should agree once the grammar refuses a quoted type function.
    let source = "const fn quoted_type_fn() {\n    let _q = quote { recursive type fn Bad<const N: usize>() -> (*) { match N { _ => u8 } } }\n}";
    let (_, errors) = parse_source_file(source, RecoveryMode::Recover);
    assert!(!errors.is_empty(), "native parser accepted {source}");
    assert!(
        parse_errors(&mut parser, source).is_empty(),
        "tree-sitter now refuses {source}; make the frontends agree and drop this note"
    );
}

#[test]
fn tree_sitter_agrees_on_declaration_list_quotations() {
    let mut parser = new_parser();
    for (source, spreads) in [
        ("const fn m() { quote params {} }", 0),
        ("const fn m() { quote fields { pub ${name}: u8 } }", 0),
        ("const fn m() { quote variants { ${name} } }", 0),
        (
            "const fn m() { quote params { _ ${name}: u8, ${..ps} } }",
            1,
        ),
        ("const fn m() { quote fields { ${..fs}, pub x: u8 } }", 1),
        ("const fn m() { quote variants { A, ${..vs}, B } }", 1),
        (
            "const fn m() { quote { trait T { fn f(self, ${..ps})\n ${..ms} } } }",
            2,
        ),
        ("const fn m() { quote { impl T { ${..ms} } } }", 1),
        (
            "const fn m() { quote { enum E { A { ${..fs} }, ${..vs} } } }",
            2,
        ),
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let errors = parse_errors(&mut parser, source);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let tree = parser.parse(source, None).unwrap();
        let sexp = tree.root_node().to_sexp();
        assert!(sexp.contains("quote_expression"), "{source}: {sexp}");
        let mut pending = vec![tree.root_node()];
        let mut found_spreads = 0;
        while let Some(node) = pending.pop() {
            found_spreads += usize::from(
                node.kind() == "quote_splice" && node.child_by_field_name("spread").is_some(),
            );
            let mut cursor = node.walk();
            pending.extend(node.children(&mut cursor));
        }
        assert_eq!(found_spreads, spreads, "{source}: {sexp}");
    }

    for source in [
        "const fn m() { quote params { _ ${..name}: u8 } }",
        "const fn m() { quote fields { pub ${..name}: u8 } }",
        "const fn m() { quote variants { ${..vs}(u8) } }",
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(!errors.is_empty(), "{source}");
        assert!(!parse_errors(&mut parser, source).is_empty(), "{source}");
    }
}

/// The positions that the compiler's parser accepts a list splice in, each
/// named by the tree-sitter node that holds the splice.
fn parser_splice_positions(source: &str) -> Vec<&'static str> {
    use fe_parser::{SyntaxKind, SyntaxNode};
    let (green, errors) = parse_source_file(source, RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{source}: {errors:?}");
    SyntaxNode::new_root(green)
        .descendants()
        .filter(|node| {
            matches!(
                node.kind(),
                SyntaxKind::QuoteHoleExpr
                    | SyntaxKind::QuoteHoleType
                    | SyntaxKind::QuoteHole
                    | SyntaxKind::QuoteHoleArm
            ) && node
                .children_with_tokens()
                .any(|element| element.kind() == SyntaxKind::Dot2)
        })
        .map(|node| match node.parent().as_ref().map(SyntaxNode::kind) {
            Some(SyntaxKind::TupleType) => "tuple_type",
            Some(SyntaxKind::TypeGenericArg) => "generic_arg_list",
            Some(SyntaxKind::TupleExpr) => "tuple_expression",
            Some(SyntaxKind::CallArg) => "call_arg",
            Some(SyntaxKind::MatchArmList) => "match_arm_list",
            Some(SyntaxKind::WhereClause) => "where_clause",
            Some(SyntaxKind::QuoteItemList) => "quote_items",
            Some(SyntaxKind::QuoteTypeList) => "quote_type_list",
            Some(SyntaxKind::UsesParamList) => {
                if node
                    .ancestors()
                    .nth(2)
                    .is_some_and(|node| node.kind() == SyntaxKind::QuoteExpr)
                {
                    "quote_uses_list"
                } else {
                    "uses_param_list"
                }
            }
            Some(SyntaxKind::QuoteStmtList) => "quote_statement_list",
            Some(SyntaxKind::BlockExpr) => "block",
            Some(SyntaxKind::RecordPatFieldList) => {
                match node.ancestors().nth(2).map(|node| node.kind()) {
                    Some(SyntaxKind::QuoteExpr) => "quote_pattern_field_list",
                    Some(SyntaxKind::RecordPat)
                        if node
                            .ancestors()
                            .nth(3)
                            .is_some_and(|node| node.kind() == SyntaxKind::RecvArm) =>
                    {
                        "recv_arm_pattern"
                    }
                    _ => "record_pattern",
                }
            }
            other => panic!("{source}: a list splice in {other:?}"),
        })
        .collect()
}

/// The same positions as tree-sitter reads them, in source order. A list
/// splice among quoted items is an expression statement of the item list.
fn tree_sitter_splice_positions(parser: &mut Parser, source: &str) -> Vec<String> {
    fn visit(node: tree_sitter::Node, positions: &mut Vec<String>) {
        if node.kind() == "quote_splice" && node.child_by_field_name("spread").is_some() {
            let parent = node.parent().expect("a splice has a parent");
            let holder = if parent.kind() == "expression_statement" {
                parent.parent().expect("a statement has a parent")
            } else {
                parent
            };
            positions.push(holder.kind().to_string());
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            visit(child, positions);
        }
    }
    let errors = parse_errors(parser, source);
    assert!(errors.is_empty(), "{source}: {errors:?}");
    let tree = parser.parse(source, None).unwrap();
    let mut positions = Vec::new();
    visit(tree.root_node(), &mut positions);
    positions
}

#[test]
fn tree_sitter_holds_a_list_splice_in_the_positions_the_parser_accepts() {
    let mut parser = new_parser();
    for (source, expected) in [
        (
            "const fn m() { quote { type S = (u8, ${..ts}) } }",
            vec!["tuple_type"],
        ),
        (
            "const fn m() { quote { type S = Pair<${..ts}> } }",
            vec!["generic_arg_list"],
        ),
        (
            "const fn m() { quote { fn f() { h<${..ts}>(1) } } }",
            vec!["generic_arg_list"],
        ),
        (
            "const fn m() { quote { fn f<T: Tr<${..ts}>>() {} } }",
            vec!["generic_arg_list"],
        ),
        (
            "const fn m() { quote { fn f<F: Fn(${..ts}) -> u8>() {} } }",
            vec!["tuple_type"],
        ),
        (
            "const fn m() { quote { const fn f() { (${..vs}) } } }",
            vec!["tuple_expression"],
        ),
        (
            "const fn m() { quote { const fn f() { (${..a}, 1, ${..b},) } } }",
            vec!["tuple_expression", "tuple_expression"],
        ),
        (
            "const fn m() { quote { const fn f() { g(1, ${..vs}) } } }",
            vec!["call_arg"],
        ),
        (
            "const fn m() { quote { const fn f() { x.g(${..vs}) } } }",
            vec!["call_arg"],
        ),
        (
            "const fn m() { quote { fn f() { match x { ${..arms} } } } }",
            vec!["match_arm_list"],
        ),
        (
            "const fn m() { quote { ${..arms}\n _ => 1 } }",
            vec!["match_arm_list"],
        ),
        (
            "const fn m() { quote { fn f() where ${..preds} {} } }",
            vec!["where_clause"],
        ),
        (
            "const fn m() { quote { where ${..preds} } }",
            vec!["where_clause"],
        ),
        (
            "const fn m() { quote { fn f() {}\n ${..items} } }",
            vec!["quote_items"],
        ),
        (
            "const fn m() { quote { ${a}\n fn f() {}\n ${..items}\n ${b} } }",
            vec!["quote_items"],
        ),
        (
            "const fn m() { quote! { ${..items}\n fn f() { ${..steps} } } }",
            vec!["quote_items", "block"],
        ),
        (
            "const fn m() { quote { const fn f() { ${..steps} } } }",
            vec!["block"],
        ),
        (
            "const fn m() { quote { const fn f() { let y = 1\n ${..steps}\n y } } }",
            vec!["block"],
        ),
        (
            "const fn m() { quote { if true { ${..steps} } } }",
            vec!["block"],
        ),
        (
            "const fn m() { quote stmts { ${..steps} } }",
            vec!["quote_statement_list"],
        ),
        (
            "const fn m() { quote type { u8, ${..ts} } }",
            vec!["quote_type_list"],
        ),
        (
            "const fn m() { quote type { ${..ts} } }",
            vec!["quote_type_list"],
        ),
    ] {
        assert_eq!(parser_splice_positions(source), expected, "{source}");
        assert_eq!(
            tree_sitter_splice_positions(&mut parser, source),
            expected,
            "{source}"
        );
    }
}

#[test]
fn tree_sitter_reads_parentheses_around_a_list_splice_as_a_tuple() {
    use fe_parser::{SyntaxKind, SyntaxNode};
    fn tree_sitter_counts(parser: &mut Parser, source: &str) -> (usize, usize) {
        let tree = parser.parse(source, None).unwrap();
        let mut pending = vec![tree.root_node()];
        let (mut tuples, mut parens) = (0, 0);
        while let Some(node) = pending.pop() {
            tuples += usize::from(node.kind() == "tuple_expression");
            parens += usize::from(node.kind() == "paren_expression");
            let mut cursor = node.walk();
            pending.extend(node.children(&mut cursor));
        }
        (tuples, parens)
    }

    let mut parser = new_parser();
    for (expression, tuples, parens) in [
        // a list splice alone makes a tuple, as with one element and a comma
        ("(${..xs})", 1, 0),
        ("(${..xs},)", 1, 0),
        ("(${..a}, ${..b})", 1, 0),
        ("(1, ${..xs})", 1, 0),
        ("((${..xs}))", 1, 1),
        // an ordinary splice and an ordinary operand stay parenthesized
        ("(${x})", 0, 1),
        ("(${x}, 1)", 1, 0),
        ("(1)", 0, 1),
        ("((${x}))", 0, 2),
    ] {
        let source = format!("const fn f() {{ quote {{ const fn g() {{ {expression} }} }} }}");
        let (green, errors) = parse_source_file(&source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let root = SyntaxNode::new_root(green);
        let count = |kind| {
            root.descendants()
                .filter(|node| node.kind() == kind)
                .count()
        };
        assert_eq!(
            (count(SyntaxKind::TupleExpr), count(SyntaxKind::ParenExpr)),
            (tuples, parens),
            "{source}"
        );
        assert!(
            parse_errors(&mut parser, &source).is_empty(),
            "{source}: tree-sitter refuses it"
        );
        assert_eq!(
            tree_sitter_counts(&mut parser, &source),
            (tuples, parens),
            "{source}"
        );
    }
}

#[test]
fn tree_sitter_and_the_parser_refuse_a_list_splice_outside_a_list() {
    let mut parser = new_parser();
    for invalid in [
        // an array repeat operand takes an expression, not a spread
        "const fn m() { quote { const fn f() { [${..x}; 2] } } }",
        "const fn m() { quote { const fn f() { [0; ${..x}] } } }",
        // a type alone, a pointer, an array type, a parameter type, an
        // associated type argument
        "const fn m() { quote { type S = ${..ts} } }",
        "const fn m() { quote { type S = *${..t} } }",
        "const fn m() { quote { type S = [${..t}; 2] } }",
        "const fn m() { quote { fn f(_ x: ${..t}) {} } }",
        "const fn m() { quote { type S = Pair<A = ${..ts}> } }",
        // a labeled call argument, an operand, an index, a field receiver,
        // an initializer, a record field value or a return value
        "const fn m() { quote { const fn f() -> u8 { g(a: ${..xs}) } } }",
        "const fn m() { quote { const fn f() { ${..a} + 1 } } }",
        "const fn m() { quote { const fn f() { x[${..i}] } } }",
        "const fn m() { quote { const fn f() { ${..a}.x } } }",
        "const fn m() { quote { const fn f() { let y = ${..xs} } } }",
        "const fn m() { quote { const fn f() { S { x: ${..v} } } } }",
        "const fn m() { quote { const fn f() { return ${..xs} } } }",
        // a pattern
        "const fn m() { quote { (_, ${..p}) } }",
        // outside any quotation
        "fn f() { g(${..xs}) }",
    ] {
        let (_, errors) = parse_source_file(invalid, RecoveryMode::NoRecover);
        assert!(!errors.is_empty(), "the parser accepted {invalid}");
        assert!(
            !parse_errors(&mut parser, invalid).is_empty(),
            "tree-sitter accepted {invalid}"
        );
    }

    // The same sources with an ordinary splice are accepted by both, so that
    // the refusal comes from the marker. The last one is outside a quotation,
    // where no splice is accepted.
    for valid in [
        "const fn m() { quote { const fn f() -> [u8; 2] { [${xs}] } } }",
        "const fn m() { quote { type S = ${ts} } }",
        "const fn m() { quote { type S = *${t} } }",
        "const fn m() { quote { type S = Pair<A = ${ts}> } }",
        "const fn m() { quote { const fn f() -> u8 { g(a: ${xs}) } } }",
        "const fn m() { quote { const fn f() { ${a} + 1 } } }",
        "const fn m() { quote { const fn f() { S { x: ${v} } } } }",
        "const fn m() { quote { const fn f() { return ${xs} } } }",
        "const fn m() { quote { const fn f() { let y = 1\n ${xs} } } }",
        "const fn m() { quote { (_, ${p}) } }",
        "const fn m() { quote { impl S { ${ms} } } }",
    ] {
        let (_, errors) = parse_source_file(valid, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{valid}: {errors:?}");
        let errors = parse_errors(&mut parser, valid);
        assert!(errors.is_empty(), "{valid}: {errors:?}");
    }
}

#[test]
fn tree_sitter_and_the_parser_accept_list_splices_in_array_literals() {
    let mut parser = new_parser();
    for valid in [
        "const fn m() { quote { const fn f() -> [u8; 2] { [${..xs}] } } }",
        "const fn m() { quote { const fn f() { [1, ${..xs}, 2] } } }",
    ] {
        let (_, errors) = parse_source_file(valid, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{valid}: {errors:?}");
        let errors = parse_errors(&mut parser, valid);
        assert!(errors.is_empty(), "{valid}: {errors:?}");
    }
}

#[test]
fn tree_sitter_and_the_parser_refuse_a_quotation_of_only_marked_splices() {
    let mut parser = new_parser();
    let ordinary = "const fn m() { quote { ${x} } }";
    let (_, errors) = parse_source_file(ordinary, RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{ordinary}: {errors:?}");
    assert!(parse_errors(&mut parser, ordinary).is_empty(), "{ordinary}");

    for marked in [
        "const fn m() { quote { ${..xs} } }",
        "const fn m() { quote! { ${..xs}\n ${..ys} } }",
        "const fn m() { quote(v) { ${..xs} } }",
        "const fn m() { quote { ${..xs}\n v } }",
        "const fn m() { quote { let v = 1\n ${..xs} } }",
    ] {
        let (_, errors) = parse_source_file(marked, RecoveryMode::NoRecover);
        assert!(!errors.is_empty(), "the parser accepted {marked}");
        assert!(
            !parse_errors(&mut parser, marked).is_empty(),
            "tree-sitter accepted {marked}"
        );
    }
}

#[test]
fn tree_sitter_distinguishes_quoted_aliases_from_associated_types() {
    use fe_parser::{SyntaxKind, SyntaxNode};

    let mut parser = new_parser();
    for (source, native_kind, tree_sitter_kind) in [
        (
            "const fn make() { quote { type S = u8 } }",
            SyntaxKind::TypeAlias,
            "type_alias",
        ),
        (
            "const fn make() { quote { type A\n fn member(self) } }",
            SyntaxKind::TraitTypeItem,
            "trait_type_item",
        ),
        (
            "impl T for Receiver { type A = u8 }",
            SyntaxKind::TraitTypeItem,
            "trait_type_item",
        ),
        ("pub type S = u8", SyntaxKind::TypeAlias, "type_alias"),
    ] {
        let (green, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let native_types: Vec<_> = SyntaxNode::new_root(green)
            .descendants()
            .map(|node| node.kind())
            .filter(|kind| matches!(kind, SyntaxKind::TypeAlias | SyntaxKind::TraitTypeItem))
            .collect();
        assert_eq!(native_types, [native_kind], "{source}");

        let tree = parser.parse(source, None).unwrap();
        let mut errors = Vec::new();
        collect_errors(tree.root_node(), source, &mut errors);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let mut types = Vec::new();
        let mut pending = vec![tree.root_node()];
        while let Some(node) = pending.pop() {
            if matches!(node.kind(), "type_alias" | "trait_type_item") {
                types.push(node.kind());
            }
            let mut cursor = node.walk();
            pending.extend(node.children(&mut cursor));
        }
        assert_eq!(types, [tree_sitter_kind], "{source}");
    }
}

/// A record initializer's `{` has to follow the path on the same line, in the
/// compiler's parser and in the grammar alike. On a later line the braces are
/// a block, with or without a comment in between.
#[test]
fn tree_sitter_agrees_on_record_initializer_brace_line() {
    fn parser_records(source: &str) -> usize {
        use fe_parser::{SyntaxKind, SyntaxNode};
        let (green, _) = parse_source_file(source, RecoveryMode::NoRecover);
        SyntaxNode::new_root(green)
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::RecordInitExpr)
            .count()
    }

    fn tree_sitter_records(parser: &mut Parser, source: &str) -> usize {
        fn walk(node: tree_sitter::Node) -> usize {
            let mut cursor = node.walk();
            usize::from(node.kind() == "record_expression")
                + node.children(&mut cursor).map(walk).sum::<usize>()
        }
        let tree = parser.parse(source, None).expect("parser returned None");
        walk(tree.root_node())
    }

    let mut parser = new_parser();
    let cases = [
        (
            "brace_on_next_line",
            "fn f() {\n    let p = Point\n    { x: 1, y: 2 }\n}\n",
            0,
        ),
        (
            "comment_then_brace_on_next_line",
            "fn f() {\n    let p = Point // note\n    { x: 1 }\n}\n",
            0,
        ),
        (
            "block_statement_after_a_path",
            "fn f() {\n    var s = a\n    { s = s + 1 }\n}\n",
            0,
        ),
        (
            "brace_on_the_paths_line",
            "fn f() {\n    let p = Point {\n        x: 1,\n        y: 2,\n    }\n}\n",
            1,
        ),
    ];
    for (name, source, expected) in cases {
        assert_eq!(parser_records(source), expected, "parser: {name}");
        assert_eq!(
            tree_sitter_records(&mut parser, source),
            expected,
            "tree-sitter: {name}",
        );
    }
}

#[test]
fn tree_sitter_agrees_on_message_variant_and_receiver_arm_quotations() {
    use fe_parser::{SyntaxKind, SyntaxNode};

    let mut parser = new_parser();
    let cases = [
        (
            "const fn make() { quote recv_arms { Ping { x: y } } }",
            &["recv_arm_list"][..],
            0,
        ),
        (
            "const fn make() { quote msg_variants { Ping { #[example]\nx: u256 } } }",
            &["msg_variant_list"][..],
            0,
        ),
        (
            "const fn make() { quote msg_variants {} }",
            &["msg_variant_list"][..],
            0,
        ),
        (
            "const fn make() { quote recv_arms {} }",
            &["recv_arm_list"][..],
            0,
        ),
        (
            r#"const fn make() {
    quote msg_variants {
        #[selector = 1]
        ${variant} { ${field}: u256 } -> u256,
        // Additional variants
        ${..variants},
        #[selector = 2]
        Last,
    }
    quote recv_arms {
        #[payable]
        CounterMsg::Inc { x } -> u256 { x }
        // Additional arms
        ${..arms}
        _ { () }
    }
}"#,
            &["msg_variant_list", "recv_arm_list"][..],
            2,
        ),
        (
            r#"const fn make() {
    quote {
        pub msg ${message} {
            #[selector = 1]
            ${variant} { ${field}: u256, ${..fields} } -> u256,
            ${..variants},
            #[selector = 2]
            Last,
        }
        pub contract Counter {
            ${..storage}
            recv {
                CounterMsg::Inc { x } -> u256 { x }
                ${..arms}
                _ { () }
            }
        }
    }
}"#,
            &[][..],
            4,
        ),
        (
            r#"msg CounterMsg {
    #[selector = 1]
    Inc { x: u256 } -> u256,
}
contract Counter {
    recv {
        CounterMsg::Inc { x } -> u256 { x }
    }
}
fn msg_variants() {}
fn recv_arms() {}"#,
            &[][..],
            0,
        ),
    ];

    for (source, bodies, spread_count) in cases {
        let (green, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let root = SyntaxNode::new_root(green);
        let native_bodies: Vec<_> = root
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::QuoteExpr)
            .flat_map(|node| node.children())
            .filter_map(|node| match node.kind() {
                SyntaxKind::MsgVariantList => Some("msg_variant_list"),
                SyntaxKind::RecvArmList => Some("recv_arm_list"),
                _ => None,
            })
            .collect();
        assert_eq!(native_bodies, bodies, "{source}");
        let native_spreads = root
            .descendants_with_tokens()
            .filter(|element| element.kind() == SyntaxKind::Dot2)
            .count();
        assert_eq!(native_spreads, spread_count, "{source}");

        let tree = parser.parse(source, None).unwrap();
        let mut errors = Vec::new();
        collect_errors(tree.root_node(), source, &mut errors);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let mut found_bodies = Vec::new();
        let mut found_spreads = 0;
        let mut pending = vec![tree.root_node()];
        while let Some(node) = pending.pop() {
            if source.contains("Ping { x: y }") && node.kind() == "recv_arm" {
                assert!(node.child_by_field_name("body").is_none(), "{source}");
            }
            if node.kind() == "quote_expression"
                && let Some(body) = node.child_by_field_name("body")
                && matches!(body.kind(), "msg_variant_list" | "recv_arm_list")
            {
                found_bodies.push(body.kind());
            }
            if node.kind() == "quote_splice" && node.child_by_field_name("spread").is_some() {
                found_spreads += 1;
            }
            let mut cursor = node.walk();
            pending.extend(node.children(&mut cursor));
        }
        found_bodies.sort_unstable();
        assert_eq!(found_bodies, bodies, "{source}");
        assert_eq!(found_spreads, spread_count, "{source}");
    }

    for source in [
        "msg CounterMsg { ${..variants} }",
        "contract Counter { recv { ${..arms} } }",
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(!errors.is_empty(), "native parser accepted {source}");
        assert!(
            !parse_errors(&mut parser, source).is_empty(),
            "tree-sitter accepted {source}"
        );
    }
}

#[test]
fn tree_sitter_agrees_on_uses_statement_and_pattern_field_lists() {
    let mut parser = new_parser();
    let cases: [(&str, &[&str]); 9] = [
        ("const fn make() { quote uses {} }", &[]),
        ("const fn make() { quote stmts {} }", &[]),
        ("const fn make() { quote pat_fields {} }", &[]),
        (
            "const fn make() { quote uses { mut ${key}, ${..requirements}, } }",
            &["quote_uses_list"],
        ),
        (
            "const fn make() { quote stmts { let local = 1\n ${..steps}\n return local } }",
            &["quote_statement_list"],
        ),
        (
            "const fn make() { quote pat_fields { ${label}: ${pat}, ${..fields}, } }",
            &["quote_pattern_field_list"],
        ),
        (
            "const fn make() { quote { fn f() uses (${..requirements}) { ${..steps}\n match x { Row { ${..fields}, .. } => 1 } } } }",
            &["uses_param_list", "block", "record_pattern"],
        ),
        (
            "const fn make() { quote recv_arms { Api::Read { ${..fields}, amount: ${bound.pattern()} } -> u256 uses (mut ${key}, ${..requirements}) { ${..steps} } } }",
            &["recv_arm_pattern", "uses_param_list", "block"],
        ),
        (
            "fn stmts() uses (mut Key) { quote(pat_fields) }\ncontract A { recv Api { Read { amount: value, .. } -> u256 { value } } }",
            &[],
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(parser_splice_positions(source), expected);
        assert_eq!(tree_sitter_splice_positions(&mut parser, source), expected);
        let tree = parser.parse(source, None).unwrap();
        for (head, body) in [
            ("quote uses ", "quote_uses_list"),
            ("quote stmts ", "quote_statement_list"),
            ("quote pat_fields ", "quote_pattern_field_list"),
        ] {
            if source.contains(head) {
                assert!(tree.root_node().to_sexp().contains(body), "{source}");
            }
        }
    }
    for source in [
        "const fn make() { quote { fn f() uses ${..requirements} {} } }",
        "const fn make() { quote uses { mut ${..requirements} } }",
        "const fn make() { quote uses { name: own u256 } }",
        "const fn make() { quote stmts { fn generated() {} } }",
        "const fn make() { quote pat_fields { ${..fields}: _ } }",
        "fn f() uses (${..requirements}) {}",
        "fn f() { ${..steps} }",
        "contract A { recv Api { Read { ${..fields} } { () } } }",
    ] {
        let (_, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(!errors.is_empty(), "native parser accepted {source}");
        assert!(
            !parse_errors(&mut parser, source).is_empty(),
            "tree-sitter accepted {source}"
        );
    }
}

#[test]
fn tree_sitter_agrees_on_scoped_var_pattern_quotes() {
    let mut parser = new_parser();
    for source in [
        "const fn make() { quote { var ${bound.pattern()} = 1 } }",
        "const fn make() { quote stmts { var ${bound.pattern()} = 1 } }",
    ] {
        use fe_parser::{SyntaxKind, SyntaxNode};
        let (green, errors) = parse_source_file(source, RecoveryMode::NoRecover);
        assert!(errors.is_empty(), "{source}: {errors:?}");
        let root = SyntaxNode::new_root(green);
        assert!(root.descendants().any(|node| {
            node.kind() == SyntaxKind::LetStmt
                && node
                    .children()
                    .any(|child| child.kind() == SyntaxKind::QuoteHolePat)
        }));
        let tree = parser.parse(source, None).unwrap();
        let root = tree.root_node();
        assert!(!root.has_error(), "{source}: {}", root.to_sexp());
        assert!(
            root.to_sexp()
                .contains("(let_statement name: (quote_splice")
        );
    }
}

/// What a parser made of a source: a rejection, or the number of record
/// initializers in an accepted tree.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Rejected,
    Records(usize),
}

fn parser_outcome(source: &str) -> Outcome {
    use fe_parser::{SyntaxKind, SyntaxNode};
    let (green, errors) = parse_source_file(source, RecoveryMode::Recover);
    if !errors.is_empty() {
        return Outcome::Rejected;
    }
    Outcome::Records(
        SyntaxNode::new_root(green)
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::RecordInitExpr)
            .count(),
    )
}

/// The number of record expressions in the tree, errors or not.
fn tree_sitter_record_nodes(parser: &mut Parser, source: &str) -> (usize, bool) {
    fn walk(node: tree_sitter::Node) -> usize {
        let mut cursor = node.walk();
        usize::from(node.kind() == "record_expression")
            + node.children(&mut cursor).map(walk).sum::<usize>()
    }
    let tree = parser.parse(source, None).expect("parser returned None");
    (walk(tree.root_node()), tree.root_node().has_error())
}

fn tree_sitter_outcome(parser: &mut Parser, source: &str) -> Outcome {
    match tree_sitter_record_nodes(parser, source) {
        (_, true) => Outcome::Rejected,
        (records, false) => Outcome::Records(records),
    }
}

/// The same-line rule for a record initializer's `{` holds inside delimiters
/// and operators as well, where the grammar's automatic semicolon cannot
/// separate the path from the braces. Each context is written with the brace
/// on the path's line, and with something between the path and the brace that
/// the compiler's parser does not read through: a line break, a line comment,
/// a block comment (which it does not have: `/` and `*` are operators there),
/// and combinations, including a line break hidden inside a block comment.
/// Both parsers reject all of those sources: none is read as a record
/// initializer in either of them.
#[test]
fn tree_sitter_agrees_on_record_initializer_brace_line_in_nested_contexts() {
    // `@` marks the spot between a path and its brace. The last column is
    // what both parsers make of the source when the brace is on the path's
    // line: `None` where a record initializer is not allowed (a condition or
    // a scrutinee).
    const CONTEXTS: &[(&str, &str, Option<usize>)] = &[
        ("argument", "consume(Point@{ x: 1 })", Some(1)),
        ("named_argument", "consume(p: Point@{ x: 1 })", Some(1)),
        ("parentheses", "let a = (Point@{ x: 1 })", Some(1)),
        ("array", "let a = [Point@{ x: 1 }]", Some(1)),
        ("tuple", "let a = (Point@{ x: 1 }, 2)", Some(1)),
        ("index", "let a = b[Point@{ x: 1 }]", Some(1)),
        ("match_scrutinee", "match Point@{ x: 1 } { _ => 0 }", None),
        ("if_condition", "if Point@{ x: 1 } { 0 }", None),
        ("return_operand", "return Point@{ x: 1 }", Some(1)),
        ("binary_right_side", "let a = b + Point@{ x: 1 }", Some(1)),
        (
            "field_value",
            "let a = Outer@{ inner: Point@{ x: 1 } }",
            Some(2),
        ),
        (
            "generic_path_argument",
            "consume(Point<u8>@{ x: 1 })",
            Some(1),
        ),
        (
            "generic_path_statement",
            "let a = Point<u8>@{ x: 1 }",
            Some(1),
        ),
    ];
    const NOT_ON_THE_PATHS_LINE: &[(&str, &str)] = &[
        ("next_line", "\n    "),
        ("comment_then_next_line", " // note\n    "),
        ("block_comment_on_next_line", "\n    /* note */ "),
        ("line_then_block_comment", " // note\n    /* note */ "),
        ("block_comment_with_a_line_break", " /* note\n    */ "),
        ("block_comment_then_next_line", " /* note */\n    "),
        ("block_comment_on_the_same_line", " /* note */ "),
    ];

    let mut parser = new_parser();
    let mut rows = Vec::new();
    let mut failures = Vec::new();
    for (context, template, same_line_records) in CONTEXTS {
        let mut layouts = vec![(
            "same_line",
            " ",
            same_line_records.map_or(Outcome::Rejected, Outcome::Records),
        )];
        layouts.extend(
            NOT_ON_THE_PATHS_LINE
                .iter()
                .map(|(layout, separator)| (*layout, *separator, Outcome::Rejected)),
        );
        for (layout, separator, expected) in layouts {
            // Not compared: the compiler's parser never reads a record
            // initializer as the right operand of a binary operator, whatever
            // the layout, while the grammar does. Unrelated to the brace line.
            if *context == "binary_right_side" && layout == "same_line" {
                continue;
            }
            let source = format!("fn f() {{\n    {}\n}}\n", template.replace('@', separator));
            let from_parser = parser_outcome(&source);
            let from_grammar = tree_sitter_outcome(&mut parser, &source);
            let ok = from_parser == expected && from_grammar == expected;
            rows.push(format!(
                "{} {context}/{layout}: parser {from_parser:?}, tree-sitter {from_grammar:?}, expected {expected:?}",
                if ok { "ok      " } else { "MISMATCH" },
            ));
            if !ok {
                failures.push(format!("{context}/{layout}"));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", rows.join("\n"));
}

/// A block after an operator is that operator's operand, never a record
/// body: the scanner that looks for a brace after a path may have consumed
/// the operator's first character when it decides. Every operator that can
/// stand between a path and a block on the same line, in a statement and
/// inside delimiters, is read the same way by both parsers, and in neither
/// is the block a record initializer.
#[test]
fn tree_sitter_agrees_that_a_block_after_an_operator_is_not_a_record_body() {
    const OPERATORS: &[&str] = &[
        "+", "-", "*", "/", "%", "&", "|", "^", "<<", ">>", "==", "!=", "<", ">", "<=", ">=", "&&",
        "||", "=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>=", "**", "..", "..=",
        "as", ".",
    ];
    let mut parser = new_parser();
    let mut rows = Vec::new();
    let mut failures = Vec::new();
    for operator in OPERATORS {
        for template in [
            "let x = a @ { 2 }",
            "consume(a @ { 2 })",
            "let x = [a @ { 2 }]",
            "x = a @ { 2 }",
        ] {
            let source = format!("fn f() {{\n    {}\n}}\n", template.replace('@', operator));
            let from_parser = parser_outcome(&source);
            let from_grammar = tree_sitter_outcome(&mut parser, &source);
            let (records, _) = tree_sitter_record_nodes(&mut parser, &source);
            let ok = from_parser == from_grammar && records == 0;
            rows.push(format!(
                "{} `{}`: parser {from_parser:?}, tree-sitter {from_grammar:?}, {records} record expressions",
                if ok { "ok      " } else { "MISMATCH" },
                source.lines().nth(1).unwrap_or_default().trim(),
            ));
            if !ok {
                failures.push(source);
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", rows.join("\n"));
}

/// Inside the head of an `if`, `while`, `match` or `for`, a `{` after a path
/// opens the body, not a record initializer, and the compiler's parser reads
/// no record initializer there. It does read one where an assignment's right
/// side starts, even in a condition or a scrutinee, because that operand is
/// parsed as a full expression. The grammar reads both the same way, and a
/// block after a condition on a later line stays a block.
#[test]
fn tree_sitter_agrees_on_record_initializers_in_conditions() {
    let cases: &[(&str, Outcome)] = &[
        // An assignment operand may be a record initializer.
        (
            "fn f() { match a = Point { x: 1 } { _ => 0 } }",
            Outcome::Records(1),
        ),
        ("fn f() { if a = Point { x: 1 } { } }", Outcome::Records(1)),
        (
            "fn f() { while a = Point { x: 1 } { } }",
            Outcome::Records(1),
        ),
        (
            "fn f() { if a = (Point { x: 1 }) { } }",
            Outcome::Records(1),
        ),
        // Elsewhere in a condition the braces are the body.
        // (Not compared: a record initializer after a unary operator or after a
        // compound assignment in a condition, which the compiler's parser refuses
        // and the grammar still reads, as it did before.)
        ("fn f() { if Point { x: 1 } { } }", Outcome::Rejected),
        ("fn f() { if a == Point { x: 1 } { } }", Outcome::Rejected),
        (
            "fn f() { if let p = Point { x: 1 } { } }",
            Outcome::Rejected,
        ),
        ("fn f() { for x in Point { x: 1 } { } }", Outcome::Rejected),
        (
            "fn f() { match Point { x: 1 } { _ => 0 } }",
            Outcome::Rejected,
        ),
        // Plain conditions keep their blocks, also on the next line.
        ("fn f() { if a || b || c { } }", Outcome::Records(0)),
        ("fn f() { if c\n    { } }", Outcome::Records(0)),
        ("fn f() { while c // note\n    { } }", Outcome::Records(0)),
        ("fn f() { for x in xs { } }", Outcome::Records(0)),
        ("fn f() { match x { _ => 0 } }", Outcome::Records(0)),
        ("struct S where FLAG { value: u256 }", Outcome::Records(0)),
    ];
    let mut parser = new_parser();
    let mut rows = Vec::new();
    let mut failures = 0;
    for (source, expected) in cases {
        let from_parser = parser_outcome(source);
        let from_grammar = tree_sitter_outcome(&mut parser, source);
        let ok = from_parser == *expected && from_grammar == *expected;
        failures += usize::from(!ok);
        rows.push(format!(
            "{} {source:?}: parser {from_parser:?}, tree-sitter {from_grammar:?}, expected {expected:?}",
            if ok { "ok      " } else { "MISMATCH" },
        ));
    }
    assert_eq!(failures, 0, "\n{}", rows.join("\n"));
}
