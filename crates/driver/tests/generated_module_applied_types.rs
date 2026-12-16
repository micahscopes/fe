use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, Severity, Span, cmp_complete_diagnostics},
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::analysis::{
    semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
    ty::ty_check::BodyOwner,
};
use url::Url;

const HK: &str = "pub struct Hk<F, U> where F: * -> * { pub val: F<U> }";
const HEADER: &str = "pub mod made with (Provider)";
const CALLER: &str = r#"
const fn convert(_ value: own made::Applied) -> Hk<Option, u8> { value }

const fn answer() -> u8 {
    let value: made::Applied = Hk { val: Option::Some(19 as u8) }
    match convert(value).val {
        Option::Some(n) => n,
        Option::None => 0,
    }
}
"#;

fn module_source(helpers: &str, apply: &str, consumer: &str) -> String {
    format!(
        r#"use core::meta::{{Code, Generate, Item, Ty, TyList, Type, type_of}}

{HK}
{helpers}

struct Provider {{}}
impl Generate for Provider {{
    const fn generate() -> Code<Item> {{
        let t = {apply}
        quote {{ pub type Applied = ${{t}} }}
    }}
}}
{HEADER}
{consumer}"#
    )
}

fn load(source: &str) -> (DriverDataBase, File) {
    let (_, parse_errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(parse_errors.is_empty(), "{parse_errors:?}\n{source}");
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///generated_module_applied_types.fe").unwrap(),
        source.into(),
    );
    (db, file)
}

fn check(source: &str, generated: bool) -> (DriverDataBase, File, Vec<CompleteDiagnostic>) {
    let (mut db, file) = load(source);
    let mut diagnostics: Vec<_> = match prepare_file(&mut db, file) {
        Ok(prepared) => {
            assert_eq!(prepared, generated, "{source}");
            let top = db.top_mod(file);
            let mut diagnostics: Vec<_> = hir::analysis::initialize_analysis_pass()
                .run_on_module(&db, top)
                .into_iter()
                .map(|diagnostic| db.complete_diagnostic(diagnostic.as_ref(), top.stage(&db)))
                .collect();
            if diagnostics
                .iter()
                .all(|diag| diag.severity != Severity::Error)
            {
                diagnostics.extend(db.mir_diagnostics_for_ingot(top.ingot(&db)));
            }
            diagnostics
        }
        Err(error) => {
            assert!(generated, "{}", error.located(&db));
            error
                .individual_errors()
                .flat_map(|failure| failure.complete_diagnostics(&db))
                .collect()
        }
    };
    diagnostics.retain(|diagnostic| diagnostic.severity == Severity::Error);
    diagnostics.sort_by(cmp_complete_diagnostics);
    diagnostics.dedup();
    (db, file, diagnostics)
}

fn assert_answer(source: &str, generated: bool) {
    let (db, file, diagnostics) = check(source, generated);
    assert!(
        diagnostics.is_empty(),
        "{}\n{source}",
        db.format_complete_diagnostics(&diagnostics)
    );
    let top = db.top_mod(file);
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
    let result = eval_body_owner_const_with_args(
        &db,
        owner,
        GenericSubst::for_body_owner(&db, owner, Vec::new()),
        Vec::new(),
    );
    let EvalOutcome::Ready(value) = result.outcome else {
        panic!(
            "failed to evaluate the authored caller: {:?}",
            result.outcome
        );
    };
    assert_eq!(value.pretty_print(&db), "19");
}

fn one_error(diagnostics: &[CompleteDiagnostic]) -> &CompleteDiagnostic {
    let [diagnostic] = diagnostics else {
        panic!("expected one error: {diagnostics:?}");
    };
    diagnostic
}

fn labeled_text<'a>(file: File, source: &'a str, span: &Span) -> &'a str {
    assert_eq!(span.file, file);
    &source[usize::from(span.range.start())..usize::from(span.range.end())]
}

fn assert_request(diagnostic: &CompleteDiagnostic, file: File, source: &str) {
    let labels: Vec<_> = diagnostic
        .sub_diagnostics
        .iter()
        .filter(|label| !label.is_primary() && label.message == "module requested here")
        .collect();
    let [label] = labels.as_slice() else {
        panic!("expected one module request label: {diagnostic:?}");
    };
    assert_eq!(
        labeled_text(file, source, label.span.as_ref().unwrap()),
        HEADER
    );
}

#[test]
fn applied_constructor_and_spread_publish_the_written_type() {
    let original =
        format!("{HK}\npub mod made {{ pub type Applied = ingot::Hk<Option, u8> }}\n{CALLER}");
    assert_answer(&original, false);

    for (written, call) in [
        ("Hk<F, u8>", "applied<Option>(empty_types())"),
        ("Hk<F, ${..ts}>", "applied<Option>(one_type())"),
    ] {
        let helpers = format!(
            r#"use core::meta::empty

const fn empty_types() -> Code<TyList> {{ empty<TyList>() }}
const fn one_type() -> Code<TyList> {{ quote type {{ u8 }} }}
const fn applied<F: * -> *>(_ ts: Code<TyList>) -> Code<Ty> {{
    quote type {{ {written} }}
}}"#
        );
        let source = module_source(&helpers, call, CALLER);
        assert_answer(&source, true);

        let wrong = "const fn wrong(_ value: own made::Applied) -> Hk<Option, u16> { value }";
        let wrong_caller = format!("{source}\n{wrong}");
        let wrong_twin = format!("{original}\n{wrong}");
        for (wrong, generated) in [(&wrong_caller, true), (&wrong_twin, false)] {
            let (_, file, diagnostics) = check(wrong, generated);
            let diagnostic = one_error(&diagnostics);
            assert_eq!(diagnostic.error_code.to_string(), "8-0000");
            assert_eq!(diagnostic.message, "type mismatch");
            assert_eq!(
                labeled_text(file, wrong, &diagnostic.first_span().unwrap()),
                "value"
            );
        }
    }
}

#[test]
fn constructor_slots_reject_star_values_in_scalar_and_spread_holes() {
    for (helpers, apply, cause) in [
        (
            "const fn applied(_ h: Type) -> Code<Ty> { quote type { Hk<${h}, u8> } }",
            "applied(type_of<u8>())",
            "expected `(* -> *)` kind, but `${h}` has `*` kind",
        ),
        (
            "const fn applied(_ ts: Code<TyList>) -> Code<Ty> { quote type { Hk<${..ts}> } }\n\
             const fn arguments() -> Code<TyList> { quote type { u8, u8 } }",
            "applied(arguments())",
            "expected `(* -> *)` kind, but element 1 of `${..ts}` has `*` kind",
        ),
    ] {
        let source = module_source(helpers, apply, "");
        let (db, file, diagnostics) = check(&source, true);
        let diagnostic = one_error(&diagnostics);
        assert_eq!(diagnostic.error_code.to_string(), "19-0000");
        let report = db.format_complete_diagnostics(&diagnostics);
        assert!(report.contains(cause), "{report}");
        assert_request(diagnostic, file, &source);
    }
    let twin = format!("{HK}\npub type Applied = Hk<u8, u8>\n");
    let (db, _, diagnostics) = check(&twin, false);
    assert_eq!(one_error(&diagnostics).error_code.to_string(), "3-0001");
    let report = db.format_complete_diagnostics(&diagnostics);
    assert!(
        report.contains("expected `(* -> *)` kind, but `u8` has `*` kind"),
        "{report}"
    );
}

#[test]
fn bad_second_type_argument_points_to_its_spread_element_writer() {
    const BOUND: &str = "trait Name { type S }\nimpl Name for u8 { type S = u16 }";
    let helpers = format!(
        r#"{BOUND}

const fn unused(_ h: Type) -> Code<TyList> {{
    quote type {{ <${{h}} as Name>::S }}
}}
const fn second(_ h: Type) -> Code<TyList> {{
    quote type {{ <${{h}} as Name>::S }}
}}
const fn applied<F: * -> *>(_ ts: Code<TyList>) -> Code<Ty> {{
    quote type {{ Hk<F, ${{..ts}}> }}
}}"#
    );
    let source = module_source(&helpers, "applied<Option>(second(type_of<bool>()))", "");
    let (db, file, diagnostics) = check(&source, true);
    let diagnostic = one_error(&diagnostics);
    let report = db.format_complete_diagnostics(&diagnostics);
    assert_eq!(diagnostic.error_code.to_string(), "6-0003", "{report}");
    assert!(
        report.contains("`bool` doesn't implement `Name`"),
        "{report}"
    );
    let primary = diagnostic.first_span().unwrap();
    assert_eq!(labeled_text(file, &source, &primary), "<${h} as Name>::S");
    assert_eq!(
        usize::from(primary.range.start()),
        source.rfind("<${h} as Name>::S").unwrap(),
        "{report}"
    );
    assert_request(diagnostic, file, &source);

    let twin = format!("{HK}\n{BOUND}\npub type Applied = Hk<Option, <bool as Name>::S>\n");
    let (db, file, diagnostics) = check(&twin, false);
    let expected = one_error(&diagnostics);
    assert_eq!(expected.error_code, diagnostic.error_code);
    assert_eq!(expected.message, diagnostic.message);
    assert!(
        db.format_complete_diagnostics(&diagnostics)
            .contains("`bool` doesn't implement `Name`")
    );
    assert_eq!(
        labeled_text(file, &twin, &expected.first_span().unwrap()),
        "<bool as Name>::S"
    );
}

#[test]
fn bare_constructor_fragments_remain_outside_current_admission() {
    for (marker, written) in [("Ty", "Option"), ("TyList", "Option, u8")] {
        let source = format!(
            "use core::meta::{{Code, {marker}}}\n\
             const fn arguments() -> Code<{marker}> {{ quote type {{ {written} }} }}\n"
        );
        let (db, file, diagnostics) = check(&source, false);
        let diagnostic = one_error(&diagnostics);
        assert_eq!(diagnostic.error_code.to_string(), "3-0001");
        let report = db.format_complete_diagnostics(&diagnostics);
        assert!(report.contains("`Option` has `(* -> *)` kind"), "{report}");
        assert_eq!(
            labeled_text(file, &source, &diagnostic.first_span().unwrap()),
            "Option"
        );
        assert!(
            diagnostic
                .sub_diagnostics
                .iter()
                .all(|label| !label.message.contains("requested"))
        );
    }
}
