//! A generation-time selection must account for the still-opaque module.

use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, DiagnosticPass, GlobalErrorCode, Severity},
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{GenerationError, prepare_file},
};
use hir::analysis::{
    semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
    ty::ty_check::BodyOwner,
};
use url::Url;

const MADE: &str = "pub mod made with (Source)";
const OUTPUT: &str = "pub mod output with (Reader)";
const CONDITIONAL: &str = r#"
use core::meta::{Code, Generate, Item, type_of}

pub struct Host {}
pub struct Other {}
pub trait Flag {
    type Out
    const fn value() -> u256
}

impl Flag for Host where Host: made::Marker {
    type Out = u8
    const fn value() -> u256 { 6 }
}
impl Flag for Other {
    type Out = u16
    const fn value() -> u256 { 8 }
}

struct Source {}
impl Generate for Source {
    const fn generate() -> Code<Item> {
        quote {
            pub trait Marker {}
            impl Marker for Host {}
        }
    }
}
pub mod made with (Source)
"#;
const CLOSED_MARKER: &str = "pub mod made { pub trait Marker {}\n impl Marker for ingot::Host {} }";

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn load(db: &mut DriverDataBase, source: &str) -> File {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    db.workspace().update(
        db,
        Url::parse("file:///generated-module-selection.fe").unwrap(),
        source.into(),
    )
}

fn evaluate(db: &mut DriverDataBase, source: &str, expected: &str) {
    let file = load(db, source);
    assert!(prepare_file(db, file).unwrap_or_else(|error| panic!("{}", error.located(db))));
    let top = db.top_mod(file);
    let ingot = top.ingot(db);
    let hir = db.run_on_ingot(ingot);
    assert!(!hir.has_errors(db), "{}", hir.format_diags(db));
    let mir = db.mir_diagnostics_for_ingot(ingot);
    assert!(
        !mir.iter().any(|report| report.severity == Severity::Error),
        "{}",
        db.format_complete_diagnostics(&mir)
    );
    let answer = top
        .all_funcs(db)
        .iter()
        .copied()
        .find(|func| {
            func.name(db)
                .to_opt()
                .is_some_and(|name| name.data(db) == "answer")
        })
        .unwrap();
    let owner = BodyOwner::Func(answer, None);
    let outcome = eval_body_owner_const_with_args(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome;
    match outcome {
        EvalOutcome::Ready(value) => assert_eq!(value.pretty_print(db), expected),
        other => panic!("answer failed: {other:?}"),
    }
}

fn assert_secondary(
    diagnostic: &CompleteDiagnostic,
    file: File,
    source: &str,
    message: &str,
    syntax: &str,
) {
    let start = source.find(syntax).unwrap();
    assert!(
        diagnostic.sub_diagnostics.iter().any(|label| {
            !label.is_primary()
                && label.message == message
                && label.span.as_ref().is_some_and(|span| {
                    span.file == file
                        && usize::from(span.range.start()) == start
                        && usize::from(span.range.end()) == start + syntax.len()
                })
        }),
        "{diagnostic:?}"
    );
}

fn pending(
    db: &mut DriverDataBase,
    source: &str,
    demand: &str,
    required_token: &str,
    request: &str,
    import: Option<&str>,
) {
    let file = load(db, source);
    let error = prepare_file(db, file).unwrap_err();
    let reports: Vec<_> = GenerationError::merged_errors([&error])
        .iter()
        .flat_map(|error| error.complete_diagnostics(db))
        .filter(|report| report.severity == Severity::Error)
        .collect();
    let [report] = reports.as_slice() else {
        panic!("{}", error.located(db));
    };
    assert_eq!(
        report.error_code,
        GlobalErrorCode::new(DiagnosticPass::Derive, 0)
    );
    assert_eq!(report.message, "generation depends on pending module");
    let primary = report
        .sub_diagnostics
        .iter()
        .find(|label| label.is_primary())
        .and_then(|label| label.span.as_ref())
        .unwrap();
    assert_eq!(primary.file, file);
    let start = usize::from(primary.range.start());
    let end = usize::from(primary.range.end());
    let demand_start = source.find(demand).unwrap();
    let token_start = demand_start + demand.rfind(required_token).unwrap();
    assert!(
        demand_start <= start
            && start <= token_start
            && token_start + required_token.len() <= end
            && end <= demand_start + demand.len(),
        "expected the pending report at {demand}: {}",
        error.located(db)
    );
    assert_secondary(report, file, source, "this module request is pending", MADE);
    assert_secondary(report, file, source, "generation requested here", request);
    if let Some(import) = import {
        assert_secondary(
            report,
            file,
            source,
            "the pending name can reach this scope through this import",
            import,
        );
    }
    assert!(common::generation::plans_for(db, file, common::ingot::Stage::Prepared).is_none());
}

#[test]
fn generation_demand_preserves_conditional_implementation_selection() {
    let reader = r#"
struct Reader {}
impl Generate for Reader {
    const fn generate() -> Code<Item> {
        let n = <Host as Flag>::value()
        quote { pub const N: u256 = ${n} }
    }
}
pub mod output with (Reader)
const fn answer() -> u256 { output::N }
"#;
    let source = format!("{CONDITIONAL}\n{reader}");
    let mut db = new_db();
    pending(
        &mut db,
        &source,
        "<Host as Flag>::value()",
        "value",
        OUTPUT,
        None,
    );
    evaluate(
        &mut db,
        &source.replace("<Host as Flag>::value()", "<Other as Flag>::value()"),
        "8",
    );
    pending(
        &mut db,
        &source,
        "<Host as Flag>::value()",
        "value",
        OUTPUT,
        None,
    );
    evaluate(&mut db, &source.replace(MADE, CLOSED_MARKER), "6");
}

#[test]
fn generation_demand_preserves_conditional_associated_projection() {
    let reader = r#"
struct Reader {}
impl Generate for Reader {
    const fn generate() -> Code<Item> {
        let t = type_of<<Host as Flag>::Out>()
        quote { pub type Selected = ${t} }
    }
}
pub mod output with (Reader)
fn projected(_ n: u8) -> output::Selected { n }
const fn answer() -> u256 {
    let n: output::Selected = 6
    n as u256
}
"#;
    let source = format!("{CONDITIONAL}\n{reader}");
    let mut db = new_db();
    pending(
        &mut db,
        &source,
        "type_of<<Host as Flag>::Out>()",
        "Out",
        OUTPUT,
        None,
    );
    evaluate(&mut db, &source.replace(MADE, CLOSED_MARKER), "6");
    pending(
        &mut db,
        &source,
        "type_of<<Host as Flag>::Out>()",
        "Out",
        OUTPUT,
        None,
    );
}

#[test]
fn generation_demand_preserves_glob_extension_selection() {
    let source = r#"
use core::meta::{Code, Generate, Item}
pub struct Host {}
mod baseline {
    pub trait DefaultRead { const fn value(self) -> u256 }
    impl DefaultRead for ingot::Host {
        const fn value(self) -> u256 { 6 }
    }
}

struct Source {}
impl Generate for Source {
    const fn generate() -> Code<Item> {
        quote {
            pub trait ExtraRead { const fn value(self) -> u256 }
            impl ExtraRead for Host {
                const fn value(self) -> u256 { 8 }
            }
        }
    }
}
pub mod made with (Source)

const fn make_host() -> Host { Host {} }

const fn invoke() -> u256 {
    use ingot::baseline::*
    use ingot::made::*
    ingot::make_host().value()
}
struct Reader {}
impl Generate for Reader {
    const fn generate() -> Code<Item> {
        let n = invoke()
        quote { pub const N: u256 = ${n} }
    }
}
pub mod output with (Reader)
const fn answer() -> u256 { output::N }
"#;
    let mut db = new_db();
    pending(
        &mut db,
        source,
        "value()",
        "value",
        OUTPUT,
        Some("use ingot::made::*"),
    );
    evaluate(&mut db, &source.replace(MADE, "pub mod made {}"), "6");
    let settled_extra = source
        .replace(MADE, "pub mod made {\n pub trait ExtraRead { const fn value(self) -> u256 }\n impl ExtraRead for ingot::Host { const fn value(self) -> u256 { 8 } }\n}")
        .replace("    use ingot::baseline::*\n", "");
    evaluate(&mut db, &settled_extra, "8");
}

const DERIVE: &str = r#"
use core::derive::Derive
use core::meta::{Code, Generate, Item, Type}

pub struct Host {}
pub trait Flag { const fn value() -> u256 }
struct MakeFlag {}
impl Derive<trait Flag> for MakeFlag {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote { const fn value() -> u256 { made::N + 1 } }
    }
}
"#;

#[test]
fn same_ingot_generated_derive_subject_is_pending_at_admission() {
    let request = "impl Flag for made::Subject with (MakeFlag)";
    let derive = DERIVE.replace("made::N + 1", "7");
    let source = format!(
        r#"{derive}
struct Source {{}}
impl Generate for Source {{
    const fn generate() -> Code<Item> {{
        quote {{ pub struct Subject {{}} }}
    }}
}}
{MADE}
{request}
"#
    );
    let mut db = new_db();
    pending(&mut db, &source, "made::Subject", "Subject", request, None);
}

#[test]
fn derive_and_module_bodies_share_closed_declarations_in_both_orders() {
    let provider = r#"
struct Source {}
impl Generate for Source {
    const fn generate() -> Code<Item> {
        quote {
            pub const N: u256 = 6
            pub const fn read() -> u256 { <Host as Flag>::value() + N }
        }
    }
}
"#;
    let derive = "impl Flag for Host with (MakeFlag)";
    let mut db = new_db();
    for (first, second) in [(MADE, derive), (derive, MADE)] {
        let source = format!(
            "{DERIVE}\n{provider}\n{first}\n{second}\nconst fn answer() -> u256 {{ made::read() }}"
        );
        evaluate(&mut db, &source, "13");
    }
}
