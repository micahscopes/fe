use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, Severity, Span},
    file::File,
    generation::{RequestSite, plans_for},
    ingot::Stage,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{GenerationError, prepare_file},
};
use hir::{
    analysis::{
        semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
        ty::ty_check::BodyOwner,
    },
    hir_def::{ItemKind, Mod},
    span::LazySpan,
};
use parser::ast::{self, prelude::*};
use url::Url;

const OPENING_EXAMPLE: &str = include_str!("fixtures/generated_modules_opening.fe");

#[test]
fn module_publishes_once() {
    let (_, errors) = parser::parse_source_file(OPENING_EXAMPLE, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}");

    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///generated-module-test/opening.fe").unwrap(),
        OPENING_EXAMPLE.into(),
    );
    let prepared =
        prepare_file(&mut db, file).unwrap_or_else(|error| panic!("{}", error.located(&db)));
    assert!(prepared);

    for (stage, expected) in [
        (Stage::InterfaceInput, 0),
        (Stage::ClosedInterface, 1),
        (Stage::Prepared, 1),
    ] {
        let top = db.top_mod_in(file, stage);
        let functions = top.all_funcs(&db);
        let published = functions.iter().filter(|func| {
            func.name(&db)
                .to_opt()
                .is_some_and(|name| name.data(&db) == "twice")
        });
        assert_eq!(published.count(), expected, "{stage:?}");
    }

    let top = db.top_mod(file);
    let ingot = top.ingot(&db);
    let hir = db.run_on_ingot(ingot);
    assert!(!hir.has_errors(&db), "{}", hir.format_diags(&db));

    let semantic = db.mir_diagnostics_for_ingot(ingot);
    assert!(
        semantic
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{}",
        db.format_complete_diagnostics(&semantic),
    );

    let answer = top
        .all_funcs(&db)
        .iter()
        .copied()
        .find(|func| {
            func.name(&db)
                .to_opt()
                .is_some_and(|name| name.data(&db) == "answer")
        })
        .unwrap();
    let owner = BodyOwner::Func(answer, None);
    let outcome = eval_body_owner_const_with_args(
        &db,
        owner,
        GenericSubst::for_body_owner(&db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome;
    let EvalOutcome::Ready(value) = outcome else {
        panic!("failed to evaluate answer: {outcome:?}");
    };
    assert_eq!(value.pretty_print(&db), "14");
    module_publishes_once_variants();
}

const NUMBER_REQUEST: &str = "pub mod numbers with (Arithmetic)";
const SECOND_REQUEST: &str = "pub mod more with (Arithmetic)";

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn parse_errors(source: &str) -> Vec<parser::ParseError> {
    parser::parse_source_file(source, parser::RecoveryMode::Recover).1
}

fn load(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let errors = parse_errors(source);
    assert!(errors.is_empty(), "{name}: {errors:?}\n{source}");
    db.workspace().update(
        db,
        Url::parse(&format!("file:///generated-module-test/{name}.fe")).unwrap(),
        source.into(),
    )
}

fn module_case(items: &str, consumer: &str) -> String {
    module_expression(&format!("quote {{\n{items}\n}}"), "", consumer)
}

fn module_expression(expression: &str, support: &str, consumer: &str) -> String {
    format!(
        "use core::meta::{{Code, Generate, Item, empty}}\n\
         pub struct Arithmetic {{}}\n{support}\n\
         impl Generate for Arithmetic {{\n\
             const fn generate() -> Code<Item> {{\n{expression}\n}}\n\
         }}\n{NUMBER_REQUEST}\n{consumer}\n"
    )
}

fn eval_const(db: &DriverDataBase, file: File, name: &str) -> String {
    let func = db
        .top_mod(file)
        .all_funcs(db)
        .iter()
        .copied()
        .find(|func| {
            func.name(db)
                .to_opt()
                .is_some_and(|ident| ident.data(db) == name)
        })
        .unwrap_or_else(|| panic!("missing function {name}"));
    let owner = BodyOwner::Func(func, None);
    match eval_body_owner_const_with_args(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome
    {
        EvalOutcome::Ready(value) => value.pretty_print(db),
        outcome => panic!("failed to evaluate {name}: {outcome:?}"),
    }
}

fn hir_errors(db: &DriverDataBase, file: File) -> Vec<CompleteDiagnostic> {
    let ingot = db.top_mod(file).ingot(db);
    let mut pass = hir::analysis::initialize_analysis_pass();
    errors_only(
        pass.run_on_module_tree(db, hir::lower::module_tree(db, ingot))
            .into_iter()
            .map(|diagnostic| diagnostic.to_complete(db)),
    )
}

fn errors_only(
    diagnostics: impl IntoIterator<Item = CompleteDiagnostic>,
) -> Vec<CompleteDiagnostic> {
    let mut errors: Vec<_> = diagnostics
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect();
    errors.sort_by(common::diagnostics::cmp_complete_diagnostics);
    errors.dedup();
    errors
}

fn assert_checked(db: &DriverDataBase, file: File) {
    let hir = hir_errors(db, file);
    assert!(hir.is_empty(), "{}", db.format_complete_diagnostics(&hir));
    let ingot = db.top_mod(file).ingot(db);
    let mir = errors_only(db.mir_diagnostics_for_ingot(ingot));
    assert!(mir.is_empty(), "{}", db.format_complete_diagnostics(&mir));
}

fn assert_success(name: &str, source: &str, expected: &[(&str, &str)]) {
    let mut db = new_db();
    let file = load(&mut db, name, source);
    assert!(
        prepare_file(&mut db, file).unwrap_or_else(|err| panic!("{}", err.located(&db))),
        "{name}: expected a generation request"
    );
    assert_checked(&db, file);
    for &(func, value) in expected {
        assert_eq!(eval_const(&db, file, func), value, "{name}: {func}");
    }
}

fn span_source<'a>(file: File, source: &'a str, span: &Span) -> &'a str {
    assert_eq!(span.file, file);
    &source[usize::from(span.range.start())..usize::from(span.range.end())]
}

fn primary_span(diagnostic: &CompleteDiagnostic) -> &Span {
    diagnostic
        .sub_diagnostics
        .iter()
        .find(|label| label.is_primary())
        .and_then(|label| label.span.as_ref())
        .unwrap_or_else(|| panic!("missing primary label: {diagnostic:?}"))
}

fn primary_source<'a>(file: File, source: &'a str, diagnostic: &CompleteDiagnostic) -> &'a str {
    span_source(file, source, primary_span(diagnostic))
}

fn assert_request_labels(
    file: File,
    source: &str,
    diagnostic: &CompleteDiagnostic,
    expected: &[&str],
) {
    let mut actual: Vec<_> = diagnostic
        .sub_diagnostics
        .iter()
        .filter(|label| !label.is_primary())
        .filter_map(|label| label.span.as_ref())
        .map(|span| span_source(file, source, span))
        .filter(|syntax| syntax.contains(" with ("))
        .collect();
    actual.sort_unstable();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(actual, expected, "{diagnostic:?}");
}

fn assert_placement_error(
    name: &str,
    source: &str,
    expected_primary: &str,
    cause: &str,
    requests: &[&str],
) {
    let mut db = new_db();
    let file = load(&mut db, name, source);
    let failure = prepare_file(&mut db, file).expect_err("placement should fail");
    let diagnostics = generation_errors(&db, &failure);
    let report = failure.located(&db);
    assert_eq!(diagnostics.len(), 1, "{name}: {report}");
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.error_code.to_string(), "19-0000", "{report}");
    assert!(diagnostic.message.contains(cause), "{report}");
    assert_eq!(
        primary_source(file, source, diagnostic),
        expected_primary,
        "{report}"
    );
    assert_request_labels(file, source, diagnostic, requests);
}

fn assert_ordinary_error(
    name: &str,
    source: &str,
    handwritten: &str,
    required_primary: Option<(&str, &str)>,
) {
    let mut control_db = new_db();
    let control = load(&mut control_db, name, handwritten);
    assert!(!prepare_file(&mut control_db, control).unwrap());
    let expected = hir_errors(&control_db, control);
    assert!(
        !expected.is_empty(),
        "{name}: the written control must report an error"
    );

    let mut db = new_db();
    let file = load(&mut db, name, source);
    let actual = match prepare_file(&mut db, file) {
        Ok(prepared) => {
            assert!(prepared, "{name}: expected a generation request");
            hir_errors(&db, file)
        }
        Err(failure) => generation_errors(&db, &failure),
    };
    let mut actual_keys: Vec<_> = actual
        .iter()
        .map(|diag| ordinary_diagnostic_key(file, source, diag))
        .collect();
    let mut expected_keys: Vec<_> = expected
        .iter()
        .map(|diag| ordinary_diagnostic_key(control, handwritten, diag))
        .collect();
    actual_keys.sort();
    expected_keys.sort();
    assert_eq!(
        actual_keys,
        expected_keys,
        "{name}: generated diagnostics\n{}\nwritten diagnostics\n{}",
        db.format_complete_diagnostics(&actual),
        control_db.format_complete_diagnostics(&expected),
    );
    if let Some((code, syntax)) = required_primary {
        assert_eq!(
            actual
                .iter()
                .filter(|diag| {
                    diag.error_code.to_string() == code
                        && primary_source(file, source, diag) == syntax
                })
                .count(),
            1,
            "{name}: expected one {code} diagnostic at {syntax}",
        );
    }

    let (green, _) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    let root = parser::SyntaxNode::new_root(green);
    let quote_ranges: Vec<_> = root
        .descendants()
        .filter_map(ast::QuoteExpr::cast)
        .map(|quote| quote.syntax().text_range())
        .collect();
    for diagnostic in &actual {
        let primary = primary_span(diagnostic).range;
        let emitted = quote_ranges
            .iter()
            .any(|quote| quote.contains_range(primary));
        let requests: &[&str] = if emitted { &[NUMBER_REQUEST] } else { &[] };
        assert_request_labels(file, source, diagnostic, requests);
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct OrdinaryDiagnosticKey<'a> {
    code: String,
    headline: &'a str,
    offending_syntax: &'a str,
    labels: Vec<(bool, &'a str, Option<&'a str>)>,
    notes: &'a [String],
}

fn ordinary_diagnostic_key<'a>(
    file: File,
    source: &'a str,
    diagnostic: &'a CompleteDiagnostic,
) -> OrdinaryDiagnosticKey<'a> {
    OrdinaryDiagnosticKey {
        code: diagnostic.error_code.to_string(),
        headline: &diagnostic.message,
        offending_syntax: primary_source(file, source, diagnostic),
        labels: ordinary_labels(file, source, diagnostic),
        notes: &diagnostic.notes,
    }
}

fn ordinary_labels<'a>(
    file: File,
    source: &'a str,
    diagnostic: &'a CompleteDiagnostic,
) -> Vec<(bool, &'a str, Option<&'a str>)> {
    let mut labels: Vec<_> = diagnostic
        .sub_diagnostics
        .iter()
        .filter_map(|label| {
            let syntax = label
                .span
                .as_ref()
                .map(|span| span_source(file, source, span));
            if !label.is_primary()
                && (syntax.is_some_and(|syntax| syntax.contains(" with ("))
                    || label.message.contains("contributing quotation"))
            {
                return None;
            }
            Some((label.is_primary(), label.message.as_str(), syntax))
        })
        .collect();
    labels.sort_unstable();
    labels
}

fn module_publishes_once_variants() {
    let two = OPENING_EXAMPLE
        .replace(
            NUMBER_REQUEST,
            &format!("{NUMBER_REQUEST}\n{SECOND_REQUEST}"),
        )
        .replace(
            "numbers::twice(numbers::LIMIT)",
            "numbers::twice(numbers::LIMIT) + more::twice(more::LIMIT)",
        );
    let mut db = new_db();
    let file = load(&mut db, "two_placements", &two);
    assert!(prepare_file(&mut db, file).unwrap());
    assert_checked(&db, file);
    assert_eq!(eval_const(&db, file, "answer"), "28");
    for stage in [Stage::ClosedInterface, Stage::Prepared] {
        let top = db.top_mod_in(file, stage);
        let plans = plans_for(&db, file, stage).unwrap();
        assert_eq!(plans.members.len(), 2, "{stage:?}");
        for (name, header) in [("numbers", NUMBER_REQUEST), ("more", SECOND_REQUEST)] {
            let start = u32::try_from(two.find(header).unwrap()).unwrap();
            let end = start + u32::try_from(header.len()).unwrap();
            let site = RequestSite::Module(parser::TextRange::new(start.into(), end.into()));
            let plan = &plans.members[&site];
            assert_eq!(plan.site, site);
            assert_eq!(Some(plan.target_file.clone()), file.url(&db));
            assert!(plan.module_items().is_some());
            let placements: Vec<_> = top
                .all_mods(&db)
                .iter()
                .filter(|module| module.name(&db).to_opt().unwrap().data(&db) == name)
                .copied()
                .collect();
            assert_eq!(placements.len(), 1, "{stage:?}: {name}");
            for member in ["twice", "LIMIT"] {
                let members: Vec<_> = placements[0]
                    .children_non_nested(&db)
                    .filter(|item| {
                        item.name(&db)
                            .is_some_and(|ident| ident.data(&db) == member)
                    })
                    .collect();
                let [item] = members.as_slice() else {
                    panic!("expected one {stage:?}: {name}::{member}");
                };
                let span = item
                    .name_span()
                    .unwrap()
                    .resolve_for_diagnostic(&db)
                    .unwrap();
                assert_eq!(span.generation_request(), Some((file, site)));
                let writer = u32::try_from(two.find(member).unwrap()).unwrap();
                assert_eq!(u32::from(span.range.start()), writer);
                assert_eq!(span_source(file, &two, &span), member);
            }
        }
    }

    let unplaced = "use core::meta::{Code, Item}\n\
                    pub const ITEMS: Code<Item> = quote { fn foo() {} }\n\
                    pub fn call() { foo() }\n";
    let mut db = new_db();
    let file = load(&mut db, "unplaced", unplaced);
    assert!(!prepare_file(&mut db, file).unwrap());
    let errors = hir_errors(&db, file);
    assert_eq!(
        errors.len(),
        1,
        "{}",
        db.format_complete_diagnostics(&errors)
    );
    assert_eq!(errors[0].error_code.to_string(), "8-0012");
    assert!(errors[0].message.contains("undefined variable"));
    assert_eq!(primary_source(file, unplaced, &errors[0]), "foo");

    let mut db = new_db();
    let empty = module_expression("empty<Item>()", "", "pub use numbers as published");
    let file = load(&mut db, "empty", &empty);
    assert!(prepare_file(&mut db, file).unwrap());
    assert_checked(&db, file);
    let control = load(&mut db, "empty_written", "pub mod numbers {}");
    assert!(!prepare_file(&mut db, control).unwrap());
    assert_checked(&db, control);
    fn prelude_paths<'db>(db: &'db DriverDataBase, module: Mod<'db>) -> Vec<String> {
        let mut paths: Vec<_> = module
            .children_non_nested(db)
            .map(|item| match item {
                ItemKind::Use(import) if import.is_synthetic_use(db) => import
                    .path(db)
                    .to_opt()
                    .expect("synthetic import has a path")
                    .pretty_path(db),
                other => panic!("unexpected child of an empty module: {other:?}"),
            })
            .collect();
        paths.sort_unstable();
        paths
    }
    let numbers = |file| {
        db.top_mod(file)
            .all_mods(&db)
            .iter()
            .copied()
            .find(|module| module.name(&db).to_opt().unwrap().data(&db) == "numbers")
            .expect("empty placement should resolve as a module")
    };
    let ordinary_preludes = prelude_paths(&db, numbers(control));
    assert_eq!(ordinary_preludes, ["core::prelude::*", "std::prelude::*"]);
    assert_eq!(prelude_paths(&db, numbers(file)), ordinary_preludes);
    for (name, expression, written_members) in [
        ("missing_member", "empty<Item>()", ""),
        (
            "private_member",
            "quote { const LIMIT: u256 = 7 }",
            "const LIMIT: u256 = 7",
        ),
    ] {
        let consumer = "pub const fn answer() -> u256 { numbers::LIMIT }";
        assert_ordinary_error(
            name,
            &module_expression(expression, "", consumer),
            &format!("pub mod numbers {{ {written_members} }}\n{consumer}"),
            None,
        );
    }

    let public_member = "pub const LIMIT: u256 = 7";
    let private_module = module_case(public_member, "").replace(
        NUMBER_REQUEST,
        "pub mod enclosing {
mod numbers with (ingot::Arithmetic)
         pub const fn allowed() -> u256 { numbers::LIMIT }
}",
    );
    assert_success(
        "inside_private_module_boundary",
        &format!(
            "{private_module}\npub const fn enclosing_answer() -> u256 {{ enclosing::allowed() }}"
        ),
        &[("enclosing_answer", "7")],
    );

    let outside = "pub const fn outside() -> u256 { enclosing::numbers::LIMIT }";
    assert_ordinary_error(
        "private_module_boundary",
        &format!("{private_module}\n{outside}"),
        &format!("pub mod enclosing {{ mod numbers {{ {public_member} }} }}\n{outside}"),
        None,
    );

    let generic = r#"use core::meta::{Code, Generate, Item}
pub struct Via<T> { value: T }
impl<T> Generate for Via<T> {
    const fn generate() -> Code<Item> { quote { pub const N: u256 = 3 } }
}
pub mod numbers with (Via<u8>)
pub const fn answer() -> u256 { numbers::N }
"#;
    assert_success("generic_provider", generic, &[("answer", "3")]);
    let impostor = generic.replace(
        "use core::meta::{Code, Generate, Item}",
        "use core::meta::{Code, Item}\ntrait Generate { const fn generate() -> Code<Item> }",
    );
    assert_placement_error(
        "noncanonical_provider",
        &impostor,
        "Via<u8>",
        "core::meta::Generate",
        &["pub mod numbers with (Via<u8>)"],
    );

    for (source, start, end, cause) in [
        ("mod missing with ()", 18, 18, "path"),
        ("mod missing with (Arithmetic", 28, 28, "`)`"),
        ("mod missing with (Arithmetic) {}", 30, 32, "body"),
    ] {
        let errors = parse_errors(source);
        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
        let error = &errors[0];
        assert_eq!(
            usize::from(error.range().start()),
            start,
            "{source}: {errors:?}"
        );
        assert_eq!(
            usize::from(error.range().end()),
            end,
            "{source}: {errors:?}"
        );
        assert!(
            error.msg().contains(cause) || error.label().contains(cause),
            "{source}: {errors:?}"
        );
    }

    let mut db = new_db();
    let ordinary = load(&mut db, "ordinary_with", "mod with {}");
    assert!(!prepare_file(&mut db, ordinary).unwrap());
    assert_checked(&db, ordinary);

    let header = "mod missing with (Arithmetic)";
    let block_local =
        OPENING_EXAMPLE.replace(NUMBER_REQUEST, &format!("fn outer() {{\n{header}\n}}"));
    let block_local = block_local.split("pub const fn answer").next().unwrap();
    assert_placement_error("block_local", block_local, header, "module item list", &[]);

    for (name, source) in [
        (
            "disabled_request",
            "#[cfg(target = \"wasm\")]\npub mod numbers with (Unknown)\n",
        ),
        (
            "disabled_ancestor",
            "#[cfg(target = \"wasm\")]\npub mod inactive {\n    pub mod numbers with (Unknown)\n}\n",
        ),
    ] {
        let mut db = new_db();
        let disabled = load(&mut db, name, source);
        assert!(!prepare_file(&mut db, disabled).unwrap());
        assert_checked(&db, disabled);
        for stage in [
            Stage::InterfaceInput,
            Stage::ClosedInterface,
            Stage::Prepared,
        ] {
            assert!(db.top_mod_in(disabled, stage).all_mods(&db).is_empty());
            assert!(plans_for(&db, disabled, stage).is_none());
        }
    }

    let nested = "pub mod forbidden with (Never)";
    let support = r#"struct Never {}
impl Generate for Never {
    const fn generate() -> Code<Item> {
        assert(false)
        empty<Item>()
    }
}"#;
    for (name, expression, support) in [
        (
            "quoted_request",
            format!("quote {{ {nested} }}"),
            support.to_owned(),
        ),
        (
            "spliced_request",
            "let members = nested_items()\nquote { pub mod extra { ${members} } }".into(),
            format!("{support}\nconst fn nested_items() -> Code<Item> {{ quote {{ {nested} }} }}"),
        ),
    ] {
        assert_placement_error(
            name,
            &module_expression(&expression, &support, ""),
            nested,
            "a generation request must be authored",
            &[NUMBER_REQUEST],
        );
    }
}

const ALL_ITEMS: &[&str] = &[
    "pub const fn answer_inner() -> u256 {\n\
         let p = Pair { value: extra::seven() }\n\
         <Pair as Read>::read(p) + LIMIT\n}",
    "pub trait Read { const fn read(self) -> u256 }",
    "impl Read for Pair { const fn read(self) -> u256 { self.value } }",
    "pub struct Pair { pub value: Word }",
    "pub enum Tag { Empty, Data(u256) }",
    "pub type Word = u256",
    "pub const LIMIT: u256 = 7",
    "pub mod extra { pub const fn seven() -> u256 { 7 } }",
];

#[test]
fn all_item_kinds_and_forward_references() {
    let items = ALL_ITEMS.join("\n");
    let answer = r#"pub const fn answer() -> u256 { numbers::answer_inner() }
pub const fn enum_answer() -> u256 {
    match numbers::Tag::Data(9) {
        numbers::Tag::Empty => 0,
        numbers::Tag::Data(n) => n,
    }
}"#;
    let reversed = ALL_ITEMS
        .iter()
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    for (name, items) in [
        ("forward_declarations", &items),
        ("reversed_declarations", &reversed),
    ] {
        assert_success(
            name,
            &module_case(items, answer),
            &[("answer", "14"), ("enum_answer", "9")],
        );
    }

    let nominal_consumer = "pub fn distinct() -> more::Pair { numbers::Pair { value: 1 } }";
    assert_ordinary_error(
        "nominal_pair",
        &module_case(&items, &format!("{SECOND_REQUEST}\n{nominal_consumer}")),
        &format!(
            "pub mod numbers {{\n{items}\n}}\npub mod more {{\n{items}\n}}\n{nominal_consumer}"
        ),
        None,
    );
    let private_items = items.replace("pub value: Word", "value: Word");
    let private_consumer = "pub fn private_pair() -> numbers::Pair { numbers::Pair { value: 1 } }";
    assert_ordinary_error(
        "private_field",
        &module_case(&private_items, private_consumer),
        &format!("pub mod numbers {{\n{private_items}\n}}\n{private_consumer}"),
        None,
    );

    let row = "pub const N: usize = 2\npub struct Row { pub bytes: [u8; N] }";
    let two_bytes = "pub const fn row_answer() -> u8 {\n\
                         let row = numbers::Row { bytes: [1, 2] }\n\
                         row.bytes[1]\n}";
    let items_with_row = format!("{items}\n{row}");
    assert_success(
        "two_byte_row",
        &module_case(&items_with_row, two_bytes),
        &[("row_answer", "2")],
    );
    let three_bytes = two_bytes.replace("[1, 2]", "[1, 2, 3]");
    let cycle_items = items_with_row.replace("N: usize = 2", "N: usize = N");
    let broken_items = format!("{items}\npub fn broken() -> u256 {{ false }}");
    for (name, declarations, consumer, required_primary) in [
        (
            "three_byte_row",
            items_with_row.as_str(),
            three_bytes.as_str(),
            None,
        ),
        (
            "constant_cycle",
            cycle_items.as_str(),
            two_bytes,
            Some(("3-0037", "N")),
        ),
        ("unused_broken_function", broken_items.as_str(), "", None),
    ] {
        assert_ordinary_error(
            name,
            &module_case(declarations, consumer),
            &format!("pub mod numbers {{\n{declarations}\n}}\n{consumer}"),
            required_primary,
        );
    }

    let item = "pub const N: u256 = 1";
    let duplicate = format!("pub mod numbers {{\n{item}\n{item}\n}}");
    let mut db = new_db();
    let file = load(&mut db, "written_duplicate", &duplicate);
    assert!(!prepare_file(&mut db, file).unwrap());
    let expected = hir_errors(&db, file);
    assert_eq!(
        expected.len(),
        1,
        "{}",
        db.format_complete_diagnostics(&expected)
    );

    let helper = format!("const fn fragment() -> Code<Item> {{ quote {{ {item} }} }}");
    let repeated = format!("quote {{\n{item}\n{item}\n}}");
    let reused = format!("let items = quote {{ {item} }}\nappend(items, items)");
    let nested = format!("let members = fragment()\nquote {{\n{item}\n${{members}}\n}}");
    let computed =
        format!("let n = ident([78], 0, 1)\nquote {{\n{item}\npub const ${{n}}: u256 = 1\n}}");
    for (name, expression, support, second_name) in [
        ("duplicate_direct", repeated.as_str(), "", "N"),
        (
            "duplicate_reused",
            reused.as_str(),
            "use core::meta::append",
            "N",
        ),
        ("duplicate_spliced", nested.as_str(), helper.as_str(), "N"),
        (
            "duplicate_computed",
            computed.as_str(),
            "use core::meta::ident",
            "${n}",
        ),
    ] {
        let source = module_expression(expression, support, "");
        let mut db = new_db();
        let file = load(&mut db, name, &source);
        let diagnostics = match prepare_file(&mut db, file) {
            Ok(true) => hir_errors(&db, file),
            Ok(false) => panic!("{name}: expected a request"),
            Err(error) => generation_errors(&db, &error),
        };
        assert_eq!(
            diagnostics.len(),
            1,
            "{name}: {}",
            db.format_complete_diagnostics(&diagnostics)
        );
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.error_code, expected[0].error_code, "{name}");
        assert_eq!(diagnostic.message, expected[0].message, "{name}");
        assert!(
            diagnostic.message.contains("N")
                || diagnostic
                    .sub_diagnostics
                    .iter()
                    .any(|label| label.message.contains("N")),
            "{diagnostic:?}"
        );
        assert_request_labels(file, &source, diagnostic, &[NUMBER_REQUEST]);
        let actual: Vec<_> = diagnostic
            .sub_diagnostics
            .iter()
            .filter_map(|label| label.span.as_ref().map(|span| (label, span)))
            .map(|(label, span)| {
                (
                    usize::from(span.range.start()),
                    span_source(file, &source, span),
                    label.is_primary(),
                )
            })
            .filter(|(_, syntax, _)| *syntax == "N" || *syntax == second_name)
            .collect();
        assert_eq!(actual.iter().filter(|(_, _, primary)| *primary).count(), 1);
        let mut actual: Vec<_> = actual
            .into_iter()
            .map(|(start, syntax, _)| (start, syntax))
            .collect();
        actual.sort_unstable();
        let mut occurrences: Vec<_> = source
            .match_indices("const N")
            .map(|(start, _)| (start + "const ".len(), "N"))
            .collect();
        if second_name != "N" {
            occurrences.push((source.find(second_name).unwrap(), second_name));
        } else if name == "duplicate_reused" {
            assert_eq!(occurrences.len(), 1);
            occurrences.push(occurrences[0]);
        }
        occurrences.sort_unstable();
        assert_eq!(actual, occurrences, "{name}: {diagnostic:?}");
        assert_eq!(actual.len(), 2, "{name}");
    }
    assert_success(
        "same_name_different_placements",
        &module_case(
            item,
            &format!("{SECOND_REQUEST}\npub const fn sum() -> u256 {{ numbers::N + more::N }}"),
        ),
        &[("sum", "2")],
    );

    assert_derive_body_placement();
    assert_placement_error(
        "bodyless_function",
        &module_case("pub const fn signature() -> u256", ""),
        "pub const fn signature() -> u256",
        "body",
        &[NUMBER_REQUEST],
    );
    for (name, declaration, cause) in [
        (
            "free_shape",
            "shape Step = own u256",
            "an associated member belongs inside a trait or implementation",
        ),
        ("generated_use", "use ingot::Arithmetic", "import"),
        (
            "generated_reexport",
            "pub use ingot::Arithmetic as Host",
            "import",
        ),
        (
            "generated_extern",
            "extern { fn host() -> u256 }",
            "foreign linkage",
        ),
    ] {
        assert_placement_error(
            name,
            &module_case(declaration, ""),
            declaration,
            cause,
            &[NUMBER_REQUEST],
        );
    }

    assert_success(
        "authored_reexport_and_impl",
        &module_case(
            "pub trait HostBehavior { const fn value() -> u256 }\npub const N: u256 = 7",
            "pub use numbers::N as EXPORTED\n\
             pub struct Host {}\n\
             const fn host_value() -> u256 { EXPORTED }\n\
             impl numbers::HostBehavior for Host {\n\
                 const fn value() -> u256 { host_value() }\n\
             }\n\
             pub const fn answer() -> u256 { <Host as numbers::HostBehavior>::value() }",
        ),
        &[("answer", "7")],
    );
}

fn assert_derive_body_placement() {
    let members = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, field_count}

pub trait Pair2 {
    const fn first() -> usize
    const fn second() -> usize
}
pub struct Gen {}

const fn second_member(_ n: usize) -> Code<Item> {
    quote { const fn second() -> usize { ${n} + 1 } }
}

impl Derive<trait Pair2> for Gen {
    const fn derive(_ ty: Type) -> Code<Item> {
        let n = field_count(ty)
        let rest = second_member(n)
        quote {
            const fn first() -> usize { ${n} }
            ${rest}
        }
    }
}
pub struct Data { pub a: u256, pub b: u256 }
impl Pair2 for Data with (Gen)

#[test]
fn members_work() {
    assert(<Data as Pair2>::first() == 2)
    assert(<Data as Pair2>::second() == 3)
}
pub const fn from_first() -> usize { <Data as Pair2>::first() }
pub const fn from_second() -> usize { <Data as Pair2>::second() }
"#;
    assert_success(
        "derive_two_members",
        members,
        &[("from_first", "2"), ("from_second", "3")],
    );

    let struct_item = "struct Extra {}";
    let extra = members.replace("${rest}", &format!("${{rest}}\n            {struct_item}"));
    assert_derive_errors(
        "derive_struct",
        &extra,
        &[(
            struct_item,
            "a derive body quotation may only produce functions or constants",
            "impl Pair2 for Data with (Gen)",
        )],
    );

    let invalid = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Marker {
    const fn tag() -> u256
}
pub struct ImplGen {}
pub struct AliasGen {}

impl Derive<trait Marker> for ImplGen {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            const fn tag() -> u256 { 2 }
            impl Other { pub fn helper(self) -> u256 { 3 } }
        }
    }
}
impl Derive<trait Marker> for AliasGen {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            const fn tag() -> u256 { 2 }
            type Alias = u256
        }
    }
}
pub struct Data { pub a: u256 }
pub struct Other { pub a: u256 }

impl Marker for Other with (ImplGen)
impl Marker for Data with (AliasGen)
"#;
    assert_derive_errors(
        "derive_impl_and_alias",
        invalid,
        &[
            (
                "impl Other { pub fn helper(self) -> u256 { 3 } }",
                "`impl` declarations are not allowed inside generated code",
                "impl Marker for Other with (ImplGen)",
            ),
            (
                "type Alias = u256",
                "a derive body quotation may only produce functions or constants",
                "impl Marker for Data with (AliasGen)",
            ),
        ],
    );
}

fn assert_derive_errors(name: &str, source: &str, expected: &[(&str, &str, &str)]) {
    let mut db = new_db();
    let file = load(&mut db, name, source);
    let failure = prepare_file(&mut db, file).expect_err("invalid derive placement must fail");
    let report = failure.located(&db);
    let independent: Vec<_> = failure.individual_errors().collect();
    assert_eq!(independent.len(), expected.len(), "{report}");
    assert_eq!(
        generation_errors(&db, &failure).len(),
        expected.len(),
        "{report}"
    );
    for &(primary, cause, request) in expected {
        let error = independent
            .iter()
            .find(|error| {
                error.complete_diagnostics(&db).iter().any(|diagnostic| {
                    diagnostic.severity == Severity::Error
                        && primary_source(file, source, diagnostic) == primary
                })
            })
            .unwrap_or_else(|| panic!("missing error at {primary}: {report}"));
        let diagnostics = errors_only(error.complete_diagnostics(&db));
        assert_eq!(diagnostics.len(), 1, "{report}");
        assert_eq!(diagnostics[0].error_code.to_string(), "19-0000", "{report}");
        assert_eq!(diagnostics[0].message, cause, "{report}");
        let (url, range) = error.related_request().expect("derive request range");
        assert_eq!(db.workspace().get(&db, url), Some(file));
        assert_eq!(
            &source[usize::from(range.start())..usize::from(range.end())],
            request,
            "{report}"
        );
    }
}

fn generation_errors(db: &DriverDataBase, failure: &GenerationError) -> Vec<CompleteDiagnostic> {
    errors_only(
        GenerationError::merged_errors([failure])
            .iter()
            .flat_map(|failure| failure.complete_diagnostics(db)),
    )
}

#[test]
fn exhausted_module_provider_publishes_no_partial_plan() {
    use common::generation::plans_for;

    let support = r#"
use core::meta::append

pub struct Sibling {}
impl Generate for Sibling {
    const fn generate() -> Code<Item> { quote { pub const N: u256 = 3 } }
}
pub mod sibling with (Sibling)
"#;
    let consumer = "const fn answer() -> u256 { sibling::N + numbers::N }";
    let initial = module_expression("quote { pub const N: u256 = 4 }", support, consumer);
    let exhausted = module_expression(
        r#"
        var items: Code<Item> = quote { pub const N: u256 = 4 }
        var i: usize = 0
        while i < 20 {
            items = append(items, items)
            i += 1
        }
        items
        "#,
        support,
        consumer,
    );
    let restored = module_expression("quote { pub const N: u256 = 5 }", support, consumer);

    let mut db = new_db();
    let file = load(&mut db, "budget_plan", &initial);
    assert!(prepare_file(&mut db, file).unwrap());
    assert_checked(&db, file);
    assert_eq!(eval_const(&db, file, "answer"), "7");
    assert_eq!(
        plans_for(&db, file, Stage::Prepared).unwrap().members.len(),
        2
    );

    let file = load(&mut db, "budget_plan", &exhausted);
    let failure = prepare_file(&mut db, file).unwrap_err();
    let errors = generation_errors(&db, &failure);
    let [error] = errors.as_slice() else {
        panic!("{}", failure.located(&db));
    };
    assert_eq!(error.error_code.to_string(), "19-0000");
    assert_eq!(error.message, "existing CTFE step limit exceeded");
    assert!(error.sub_diagnostics.iter().any(|label| {
        !label.is_primary()
            && label
                .span
                .as_ref()
                .is_some_and(|span| span_source(file, &exhausted, span) == NUMBER_REQUEST)
    }));
    for stage in [Stage::ClosedInterface, Stage::Prepared] {
        assert!(plans_for(&db, file, stage).is_none(), "{stage:?}");
    }

    let file = load(&mut db, "budget_plan", &restored);
    assert!(prepare_file(&mut db, file).unwrap());
    assert_checked(&db, file);
    assert_eq!(eval_const(&db, file, "answer"), "8");
    assert_eq!(
        plans_for(&db, file, Stage::Prepared).unwrap().members.len(),
        2
    );
}

#[test]
fn declaration_lists() {
    let source = r#"
use core::meta::{Code, Fields, Generate, Item, Params, Variants, append, empty, ident_of}

type Word = u256

pub struct Writer {}
impl Generate for Writer {
    const fn generate() -> Code<Item> {
        let name = ident_of([120])
        let p: Code<Params> = quote params { _ ${name}: Word }
        let q: Code<Params> = quote params { _ y: bool, _ z: Word }
        let none = empty<Params>()
        let three = append(p, q)
        let signatures: Code<Item> = quote {
            const fn zero(self, ${..none}) -> Word
            const fn first(self, ${..p}) -> Word
        }
        let methods: Code<Item> = append(signatures, quote {
            const fn last(self, ${..three}) -> Word
        })
        let field: Code<Fields> = quote fields { pub x: Word }
        let tail: Code<Fields> = quote fields { pub y: bool, pub z: Word }
        let fields = append(field, tail)
        let no_fields = empty<Fields>()
        let variant: Code<Variants> = quote variants { First }
        let second: Code<Variants> = quote variants { Second(Word) }
        let variants: Code<Variants> = append(variant, quote variants {
            ${..second},
            Third { ${..field} },
        })
        let no_variants = empty<Variants>()
        let no_methods = empty<Item>()
        let only_method: Code<Item> = quote { const fn only(self) -> Word }
        quote {
            pub type Word = bool
            pub trait Service {
                ${..no_methods}
                ${..methods}
            }
            pub trait NoMembers { ${..no_methods} }
            pub trait OnlyMember { ${..only_method} }
            pub struct Empty { ${..no_fields} }
            pub struct Single { ${..field} }
            pub struct Pair { ${..field}, pub flag: bool }
            pub struct Record { ${..fields} }
            pub enum One { ${..no_variants}, ${..variant} }
            pub enum Choice { ${..variants} }
        }
    }
}

pub mod generated with (Writer)
use generated::Service
struct Device {}
impl Service for Device {
    const fn zero(self) -> u256 { 2 }
    const fn first(self, _ x: u256) -> u256 { x + 3 }
    const fn last(self, _ x: u256, _ y: bool, _ z: u256) -> u256 {
        if y { x + z } else { x }
    }
}

const fn result() -> u256 {
    let record = generated::Record { x: 7, y: true, z: 11 }
    let a = Device {}
    let b = Device {}
    let c = Device {}
    a.zero() + b.first(record.x) + c.last(record.x, record.y, record.z)
}
"#;
    let mut db = new_db();
    let file = load(&mut db, "declaration_lists", source);
    assert!(prepare_file(&mut db, file).unwrap_or_else(|error| panic!("{}", error.located(&db))));
    assert_checked(&db, file);
    assert_eq!(eval_const(&db, file, "result"), "30");

    use hir::span::LazySpan;
    let top = db.top_mod(file);
    let find_trait = |name| {
        top.all_traits(&db)
            .iter()
            .copied()
            .find(|trait_| trait_.name(&db).to_opt().unwrap().data(&db) == name)
            .unwrap_or_else(|| panic!("missing generated trait {name}"))
    };
    let method_names = |trait_: hir::hir_def::Trait<'_>| {
        trait_
            .methods(&db)
            .map(|method| {
                method
                    .name(&db)
                    .to_opt()
                    .unwrap()
                    .data(&db)
                    .as_str()
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };
    let service = find_trait("Service");
    assert_eq!(method_names(service), ["zero", "first", "last"]);
    assert!(method_names(find_trait("NoMembers")).is_empty());
    assert_eq!(method_names(find_trait("OnlyMember")), ["only"]);

    let methods: Vec<_> = service.methods(&db).collect();
    assert!(methods.iter().all(|method| method.body(&db).is_none()));
    assert_eq!(methods[0].params(&db).count(), 1);
    assert_eq!(methods[1].params(&db).count(), 2);
    let last = methods[2];
    let params: Vec<_> = last
        .params(&db)
        .map(|param| param.name(&db).unwrap().data(&db).to_string())
        .collect();
    assert_eq!(params, ["self", "x", "y", "z"]);
    let name = last.span().params().param(1).name().resolve(&db).unwrap();
    assert_eq!(span_source(file, source, &name), "${name}");

    let find_record = |name| {
        top.all_structs(&db)
            .iter()
            .copied()
            .find(|record| record.name(&db).to_opt().unwrap().data(&db) == name)
            .unwrap_or_else(|| panic!("missing generated record {name}"))
    };
    let record = find_record("Record");
    for (name, expected) in [
        ("Empty", &[][..]),
        ("Single", &["x"][..]),
        ("Pair", &["x", "flag"][..]),
        ("Record", &["x", "y", "z"][..]),
    ] {
        let fields: Vec<_> = hir::hir_def::FieldParent::Struct(find_record(name))
            .fields(&db)
            .map(|field| field.name(&db).unwrap().data(&db).as_str())
            .collect();
        assert_eq!(fields, expected, "{name}");
    }
    let field_name = record.span().fields().field(2).name().resolve(&db).unwrap();
    assert_eq!(span_source(file, source, &field_name), "z");

    let find_enum = |name| {
        top.all_enums(&db)
            .iter()
            .copied()
            .find(|enum_| enum_.name(&db).to_opt().unwrap().data(&db) == name)
            .unwrap_or_else(|| panic!("missing generated enum {name}"))
    };
    let choice = find_enum("Choice");
    for (enum_, expected) in [
        (find_enum("One"), &["First"][..]),
        (choice, &["First", "Second", "Third"][..]),
    ] {
        let variants: Vec<_> = enum_
            .variants(&db)
            .map(|variant| variant.name(&db).unwrap().data(&db).as_str())
            .collect();
        assert_eq!(variants, expected);
    }
    let variant_name = choice.variant_span(2).name().resolve(&db).unwrap();
    assert_eq!(span_source(file, source, &variant_name), "Third");
    let payload = choice
        .variant_span(2)
        .fields()
        .field(0)
        .name()
        .resolve(&db)
        .unwrap();
    assert_eq!(span_source(file, source, &payload), "x");
}

#[test]
fn declaration_list_mismatches_point_at_the_operand() {
    for (name, parameter, quote, message) in [
        (
            "fields_in_params",
            "Code<Fields>",
            "quote { fn f(${..operand}) {} }",
            "parameter list splice requires a `Code<Params>` splice",
        ),
        (
            "variants_in_fields",
            "Code<Variants>",
            "quote { struct R { ${..operand} } }",
            "field list splice requires a `Code<Fields>` splice",
        ),
        (
            "params_in_variants",
            "Code<Params>",
            "quote { enum E { ${..operand} } }",
            "variant list splice requires a `Code<Variants>` splice",
        ),
        (
            "variants_in_record_variant_fields",
            "Code<Variants>",
            "quote { enum E { Named { ${..operand} } } }",
            "field list splice requires a `Code<Fields>` splice",
        ),
        (
            "fields_in_trait_members",
            "Code<Fields>",
            "quote { trait T { ${..operand} } }",
            "item quotation hole requires `Code<Item>` splice",
        ),
        (
            "fields_in_inherent_impl_members",
            "Code<Fields>",
            "quote { impl Subject { ${..operand} } }",
            "item quotation hole requires `Code<Item>` splice",
        ),
        (
            "fields_in_trait_impl_members",
            "Code<Fields>",
            "quote { impl Marker for Subject { ${..operand} } }",
            "item quotation hole requires `Code<Item>` splice",
        ),
        (
            "expression_in_method_name",
            "Code<Expr>",
            "quote { fn ${operand}() {} }",
            "field or member quotation hole requires a `core::meta::Field` or `core::meta::Ident` splice",
        ),
    ] {
        let source = format!(
            "use core::meta::{{Code, Expr, Fields, Item, Params, Variants}}\n\
             struct Subject {{}}\ntrait Marker {{}}\n\
             const fn unused(_ operand: {parameter}) -> Code<Item> {{ {quote} }}\n"
        );
        let mut db = new_db();
        let file = load(&mut db, name, &source);
        let diagnostics = hir_errors(&db, file);
        assert_eq!(
            diagnostics.len(),
            1,
            "{}",
            db.format_complete_diagnostics(&diagnostics)
        );
        assert!(diagnostics[0].message.contains(message), "{diagnostics:?}");
        assert_eq!(primary_source(file, &source, &diagnostics[0]), "operand");
    }
}

#[test]
fn signature_fragment_requires_a_trait_destination() {
    let source = module_expression(
        "let required: Code<Item> = quote { fn missing() }\nquote { ${required} }",
        "",
        "",
    );
    assert_placement_error(
        "signature_at_module_scope",
        &source,
        "fn missing()",
        "a generated module function requires a body",
        &[NUMBER_REQUEST],
    );
}

#[test]
fn generated_recv_shorthand_uses_its_message_path() {
    let decoy = r#"pub msg CounterMsg {
    #[selector = 1]
    Inc { other: u256 } -> u256,
    #[selector = 3]
    Missing { x: u256 } -> u256,
}"#;
    let declarations = r#"pub msg CounterMsg {
    #[selector = 2]
    Inc { x: u256 } -> u256,
}
pub contract Counter {
    mut count: u256,
    recv CounterMsg {
        Inc { x } -> u256 uses (mut count) {
            count += x
            count
        }
    }
}"#;
    let generated = |items| module_expression(&format!("quote {{\n{items}\n}}"), decoy, "");
    let authored = |items| format!("{decoy}\npub mod numbers {{\n{items}\n}}");
    let qualified = declarations.replace("Inc { x }", "CounterMsg::Inc { x }");
    for (case, source, generated) in [
        ("recv_shorthand_written", authored(declarations), false),
        ("recv_shorthand_quoted", generated(declarations), true),
        ("recv_qualified_quoted", generated(qualified.as_str()), true),
    ] {
        let mut db = new_db();
        let file = load(&mut db, case, &source);
        assert_eq!(prepare_file(&mut db, file).unwrap(), generated);
        assert_checked(&db, file);

        let top = db.top_mod(file);
        let contracts = top.all_contracts(&db);
        let [contract] = contracts.as_slice() else {
            panic!("{case}: expected one contract");
        };
        let message = top
            .all_mods(&db)
            .into_iter()
            .find(|module| module.name(&db).to_opt().unwrap().data(&db) == "numbers")
            .unwrap()
            .children_non_nested(&db)
            .find_map(|item| match item {
                ItemKind::Mod(module)
                    if module.name(&db).to_opt().unwrap().data(&db) == "CounterMsg" =>
                {
                    Some(module)
                }
                _ => None,
            })
            .unwrap();
        let recv = contract.recv(&db, 0).unwrap();
        let mut arms = recv.arms(&db);
        let arm = arms.next().unwrap();
        assert!(arms.next().is_none(), "{case}");
        let variant = arm.resolution(&db).variant.unwrap().variant_struct;
        assert_eq!(variant.name(&db).to_opt().unwrap().data(&db), "Inc");
        assert_eq!(variant.scope().parent(&db), Some(message.scope()));
    }

    let missing = declarations.replace("Inc { x }", "Missing { x }");
    assert_ordinary_error(
        "recv_missing_shorthand_variant",
        &generated(missing.as_str()),
        &authored(missing.as_str()),
        Some(("8-0042", "Missing { x }")),
    );

    let hidden = r#"pub mod vault {
    msg Hidden {
        #[selector = 2]
        Inc { x: u256 } -> u256,
    }
}"#;
    let hidden_contract = declarations
        .split_once("pub contract")
        .unwrap()
        .1
        .replace("recv CounterMsg", "recv ingot::vault::Hidden");
    let hidden_contract = format!("pub contract{hidden_contract}");
    assert_ordinary_error(
        "recv_shorthand_private_message",
        &module_expression(&format!("quote {{ {hidden_contract} }}"), hidden, ""),
        &format!("{hidden}\npub mod numbers {{ {hidden_contract} }}"),
        Some(("2-0003", "Hidden")),
    );
}
