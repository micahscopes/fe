use common::{
    InputDb,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::{
    analysis::{
        semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
        ty::ty_check::BodyOwner,
    },
    hir_def::{BindingMarker, IdentId, Partial, Pat},
};
use url::Url;

const SUPPORT: &str = r#"
use core::meta::{Code, Expr, Generate, Item, Stmts, append, bind_local, bind_locals, ident_of}
pub struct Generator {}
const fn double(_ place: Code<Expr>) -> Code<Stmts> {
    quote stmts {
        while ${place} < 8 {
            ${place} *= 2
        }
    }
}
"#;

fn setup(body: &str) -> (DriverDataBase, File) {
    let source = format!(
        "{SUPPORT}\nimpl Generate for Generator {{\nconst fn generate() -> Code<Item> {{\n{body}\n}}\n}}\npub mod result with (Generator)"
    );
    source_file(source)
}

fn source_file(source: String) -> (DriverDataBase, File) {
    let (_, errors) = parser::parse_source_file(&source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///scoped-locals.fe").unwrap(),
        source,
    );
    (db, file)
}

#[test]
fn scoped_local_loop_and_nested_same_label_survive_repeated_placement() {
    let (mut db, file) = setup(
        r#"
let label = ident_of([120])
let body = bind_local(label, |outer| {
    let start = quote stmts { var ${outer.pattern()}: u256 = 1 }
    let rest = bind_local(label, |inner| {
        let step = double(outer.value())
        quote stmts {
            let ${inner.pattern()}: u256 = 3
            ${..step}
            if ${outer.value()} == 8 && ${inner.value()} == 3 { return 12 }
            return 0
        }
    })
    append(start, rest)
})
quote {
    pub const fn left() -> u256 { ${..body} }
    pub const fn right() -> u256 { ${..body} }
}
"#,
    );
    assert!(prepare_file(&mut db, file).unwrap_or_else(|err| panic!("{}", err.located(&db))));
    let top = db.top_mod(file);
    let hir = db.run_on_ingot(top.ingot(&db));
    assert!(!hir.has_errors(&db), "{}", hir.format_diags(&db));
    let functions = top.all_funcs(&db);
    let mut bindings = std::collections::HashSet::new();
    for expected in ["left", "right"] {
        let function = functions
            .iter()
            .copied()
            .find(|func| func.name(&db).unwrap().data(&db) == expected)
            .unwrap();
        let body = function.body(&db).unwrap();
        let ids: Vec<_> = body
            .pats(&db)
            .values()
            .filter_map(|pat| match pat {
                Partial::Present(Pat::Path(Partial::Present(path), marker)) => {
                    path.as_ident(&db).map(|ident| (ident, *marker))
                }
                _ => None,
            })
            .collect();
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0].1, BindingMarker::Var);
        assert_eq!(ids[1].1, BindingMarker::Plain);
        for (ident, _) in ids {
            assert_eq!(ident.data(&db), "x");
            assert_ne!(ident, IdentId::new(&db, "x".to_string()));
            assert!(bindings.insert(ident));
        }
        let owner = BodyOwner::Func(function, None);
        let outcome = eval_body_owner_const_with_args(
            &db,
            owner,
            GenericSubst::for_body_owner(&db, owner, Vec::new()),
            Vec::new(),
        )
        .outcome;
        match outcome {
            EvalOutcome::Ready(value) => assert_eq!(value.pretty_print(&db), "12"),
            outcome => panic!("expected {expected} to evaluate to 12, got {outcome:?}"),
        }
    }
}

fn assert_refused(statements: &str, message: &str) {
    let body = format!(
        "let body = bind_local(ident_of([120]), |x| quote stmts {{\n{statements}\n}})\n\
         quote {{ pub fn attempt() {{ ${{..body}} }} }}"
    );
    let (mut db, file) = setup(&body);
    let error = prepare_file(&mut db, file).expect_err("invalid local must prevent publication");
    let report = error.located(&db);
    assert!(report.contains(message), "{report}");
}

#[test]
fn scoped_local_rejects_its_own_initializer() {
    assert_refused(
        "var ${x.pattern()}: u256 = ${x.value()}",
        "local binding is not in scope in this initializer or sibling block",
    );
}

#[test]
fn scoped_local_rejects_a_sibling_block_use() {
    assert_refused(
        r#"
if true { let ${x.pattern()}: u256 = 1 }
if true { let broken: u256 = ${x.value()} }
"#,
        "local binding is not in scope in this initializer or sibling block",
    );
}

#[test]
fn scoped_local_rejects_escape_without_a_declaration() {
    assert_refused(
        "let escaped: u256 = ${x.value()}",
        "exactly one declaring local pattern",
    );
}

#[test]
fn local_group_reuses_one_label_without_capture() {
    let (mut db, file) = setup(
        r#"
let body = bind_locals([ident_of([120]); 32], |xs| {
    var declarations = core::meta::empty<Stmts>()
    var sum: Code<Expr> = quote { 0 }
    var i: usize = 0
    while i < 32 {
        let x = xs[i]
        let next = if i == 0 { quote { 1 } } else { quote { ${xs[i-1].value()} + 1 } }
        declarations = append(declarations, quote stmts { let ${x.pattern()}: u256 = ${next} })
        sum = quote { ${sum} + ${x.value()} }
        i += 1
    }
    quote stmts {
        ${..declarations}
        return ${sum}
    }
})
quote {
    pub const fn left() -> u256 { ${..body} }
    pub const fn right() -> u256 { ${..body} }
}
"#,
    );
    assert!(prepare_file(&mut db, file).unwrap_or_else(|err| panic!("{}", err.located(&db))));
    let top = db.top_mod(file);
    let hir = db.run_on_ingot(top.ingot(&db));
    assert!(!hir.has_errors(&db), "{}", hir.format_diags(&db));
    for name in ["left", "right"] {
        let function = top
            .all_funcs(&db)
            .iter()
            .copied()
            .find(|func| func.name(&db).unwrap().data(&db) == name)
            .unwrap();
        let owner = BodyOwner::Func(function, None);
        let outcome = eval_body_owner_const_with_args(
            &db,
            owner,
            GenericSubst::for_body_owner(&db, owner, Vec::new()),
            Vec::new(),
        )
        .outcome;
        match outcome {
            EvalOutcome::Ready(value) => assert_eq!(value.pretty_print(&db), "528"),
            outcome => panic!("expected {name} to evaluate to 528, got {outcome:?}"),
        }
    }
}

#[test]
fn local_group_checks_each_declaration_and_its_visibility() {
    for (statements, expected) in [
        (
            "let ${xs[0].pattern()}: u256 = 1",
            "exactly one declaring local pattern",
        ),
        (
            "let ${xs[0].pattern()}: u256 = ${xs[1].value()}\nlet ${xs[1].pattern()}: u256 = 1",
            "local binding must be declared once before it is used",
        ),
    ] {
        let source = format!(
            "let body = bind_locals([ident_of([120]); 2], |xs| quote stmts {{\n{statements}\n}})\n\
             quote {{ pub fn attempt() {{ ${{..body}} }} }}"
        );
        let (mut db, file) = setup(&source);
        let error = prepare_file(&mut db, file).expect_err("invalid group was published");
        let report = error.located(&db);
        assert!(report.contains(expected), "{report}");
    }
}

#[test]
fn scoped_local_callback_preserves_only_declared_const_requirements() {
    let source = r#"
use core::meta::{Code, Generate, Item, Stmts}
const fn first<const N: usize>(_ xs: [u32; N]) -> u32 where N > 0 { xs[0] }
const fn scoped<F: Fn() -> Code<Stmts>>(_ body: F) -> Code<Stmts> uses F::E { body() }
const fn forward<const M: usize>(_ xs: [u32; M]) -> Code<Stmts> where M > 0 {
    assert(first<M>(xs) == 3)
    scoped(|| quote stmts { return })
}
struct Probe {}
impl Generate for Probe {
    const fn generate() -> Code<Item> {
        let body = forward<2>([3,7])
        quote { pub fn check() { ${..body} } }
    }
}
pub mod result with (Probe)
"#;
    let (mut db, file) = source_file(source.to_owned());
    assert!(prepare_file(&mut db, file).unwrap_or_else(|err| panic!("{}", err.located(&db))));
    for bound in ["", "where M >= 0"] {
        let (mut db, file) = source_file(source.replace("where M > 0", bound));
        let error = prepare_file(&mut db, file).expect_err("missing premise was accepted");
        let report = error.located(&db);
        assert!(report.contains("no matching const requirement"), "{report}");
    }
}

#[test]
fn local_group_rejects_zero_at_the_call_site() {
    let (mut db, file) = setup(
        r#"
let body = bind_locals([ident_of([120]); 0], |xs| quote stmts { return })
quote { pub fn attempt() { ${..body} } }
"#,
    );
    let error = prepare_file(&mut db, file).expect_err("empty group was published");
    let report = error.located(&db);
    assert!(
        report.contains("condition evaluated to `false`"),
        "{report}"
    );
}
